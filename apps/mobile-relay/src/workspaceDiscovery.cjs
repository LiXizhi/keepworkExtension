'use strict';

const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const { WORKSPACE_ID_RE, defaultMcpHome } = require('./config.cjs');

const BLOCKED_UNIX_ROOTS = new Set([
    '/',
    '/bin',
    '/sbin',
    '/usr',
    '/etc',
    '/var',
    '/tmp',
    '/private',
    '/private/etc',
    '/private/var',
    '/private/tmp',
    '/System',
    '/Library',
    '/Volumes',
    '/dev',
    '/proc',
    '/sys',
]);

const SENSITIVE_HOME_DOTDIRS = new Set([
    '.ssh',
    '.gnupg',
    '.aws',
    '.kube',
    '.docker',
    '.codex',
    '.claude',
    '.dsh',
    '.keepwork-mcp',
    '.npm',
    '.cargo',
    '.rustup',
    '.Trash',
    'Library',
]);

function canonicalExistingDir(dirPath) {
    if (typeof dirPath !== 'string' || !dirPath.trim()) return null;
    try {
        const trimmed = dirPath.trim();
        if (!path.isAbsolute(trimmed)) return null;
        const stat = fs.statSync(trimmed);
        if (!stat.isDirectory()) return null;
        return fs.realpathSync(trimmed);
    } catch {
        return null;
    }
}

function isSafeWorkspacePath(realPath, homeDir = os.homedir()) {
    if (!realPath || typeof realPath !== 'string') return false;
    const normalized = canonicalExistingDir(realPath) || path.resolve(realPath);
    if (BLOCKED_UNIX_ROOTS.has(normalized)) return false;
    if (normalized === path.parse(normalized).root) return false;
    // Skip internal temporary model-discovery workspaces.
    if (/[\\/]agent-workspaces[\\/]model-discovery(?:$|[\\/])/.test(normalized)) return false;
    if (homeDir) {
        const resolvedHome = canonicalExistingDir(homeDir) || path.resolve(homeDir);
        if (normalized === resolvedHome) return false;
        const rel = path.relative(resolvedHome, normalized);
        if (rel && !rel.startsWith('..') && !path.isAbsolute(rel)) {
            const firstSeg = rel.split(path.sep)[0];
            if (SENSITIVE_HOME_DOTDIRS.has(firstSeg)) return false;
        }
    }
    return true;
}

function stableWorkspaceId(canonicalPath, name) {
    const hash = crypto.createHash('sha256').update(canonicalPath).digest('hex').slice(0, 8);
    const slug = String(name || path.basename(canonicalPath) || 'ws')
        .toLowerCase()
        .replace(/[^a-z0-9]+/g, '-')
        .replace(/^-+|-+$/g, '')
        .slice(0, 24);
    const candidate = slug ? `ws-${slug}-${hash}` : `ws-${hash}`;
    return WORKSPACE_ID_RE.test(candidate) ? candidate : `ws-${hash}`;
}

function displayNameForPath(canonicalPath, preferredName) {
    const clean = typeof preferredName === 'string'
        ? preferredName.replace(/[\r\n]+/g, ' ').trim().slice(0, 80)
        : '';
    if (clean && clean !== 'CLI temporary runtime') return clean;
    const base = path.basename(canonicalPath);
    return base || canonicalPath;
}

function parseCodexTrustedProjects(tomlText) {
    const out = [];
    if (typeof tomlText !== 'string' || !tomlText) return out;
    const lines = tomlText.split(/\r?\n/);
    let currentProject = null;
    let currentTrusted = false;

    const flush = () => {
        if (currentProject && currentTrusted) {
            out.push(currentProject);
        }
        currentProject = null;
        currentTrusted = false;
    };

    for (const rawLine of lines) {
        const line = rawLine.trim();
        if (!line || line.startsWith('#')) continue;
        if (line.startsWith('[')) {
            flush();
            const match = line.match(/^\[projects\."([^"]+)"\]$/) || line.match(/^\[projects\.'([^']+)'\]$/);
            if (match && match[1]) {
                currentProject = match[1].replace(/\\"/g, '"').replace(/\\\\/g, '\\');
                currentTrusted = false;
            }
            continue;
        }
        if (currentProject) {
            const m = line.match(/^trust_level\s*=\s*["']([^"']+)["']/);
            if (m && m[1] === 'trusted') {
                currentTrusted = true;
            }
        }
    }
    flush();
    return out;
}

/**
 * Reconstructs a real filesystem directory from Claude/DSH hyphen-encoded folder names
 * such as `-Users-mark-Projects-Keepwork-keepworkExtension` or `--Users-mark-Projects-Feiyu--`.
 * Walks real directory entries greedily so hyphenated directory names stay intact.
 */
function decodeEncodedProjectDir(encodedName) {
    const stripped = String(encodedName || '').replace(/^-+/, '').replace(/-+$/, '');
    if (!stripped) return null;
    const tokens = stripped.split('-').filter(Boolean);
    if (tokens.length === 0) return null;

    function walk(currentDir, index) {
        if (index >= tokens.length) {
            return canonicalExistingDir(currentDir);
        }
        let entries;
        try {
            entries = fs.readdirSync(currentDir);
        } catch {
            return null;
        }
        // Try longest hyphen-joined segment first (e.g. `deepseek-harness` before `deepseek`).
        const maxSpan = Math.min(tokens.length - index, 6);
        for (let span = maxSpan; span >= 1; span -= 1) {
            const candidateName = tokens.slice(index, index + span).join('-');
            const exact = entries.find((entry) => entry === candidateName);
            const matched = exact || entries.find((entry) => entry.replace(/[\s._]+/g, '-') === candidateName);
            if (!matched) continue;
            const nextPath = path.join(currentDir, matched);
            try {
                if (!fs.statSync(nextPath).isDirectory()) continue;
            } catch {
                continue;
            }
            const resolved = walk(nextPath, index + span);
            if (resolved) return resolved;
        }
        return null;
    }

    return walk(path.sep, 0);
}

function readDesktopFolderGrants(grantFiles) {
    const out = [];
    for (const filePath of grantFiles) {
        if (!filePath || !fs.existsSync(filePath)) continue;
        try {
            const parsed = JSON.parse(fs.readFileSync(filePath, 'utf8'));
            const entries = Array.isArray(parsed)
                ? parsed
                : (parsed && typeof parsed === 'object' ? Object.values(parsed) : []);
            for (const entry of entries) {
                if (typeof entry === 'string') {
                    out.push({ path: entry, name: '', source: 'desktop' });
                } else if (entry && typeof entry === 'object') {
                    const p = entry.path || entry.root || entry.canonicalPath || '';
                    if (typeof p === 'string' && p) {
                        out.push({ path: p, name: entry.name || entry.label || '', source: 'desktop' });
                    }
                }
            }
        } catch {
            // Ignore malformed or unreadable grants file.
        }
    }
    return out;
}

function readPersistedAgentSessionRoots(mcpHome) {
    const out = [];
    const registryPath = path.join(mcpHome, 'agent-sessions-v1.json');
    if (!fs.existsSync(registryPath)) return out;
    try {
        const rows = JSON.parse(fs.readFileSync(registryPath, 'utf8'));
        if (!Array.isArray(rows)) return out;
        for (const row of rows) {
            if (!row || row.removed === true) continue;
            const roots = Array.isArray(row.roots) ? row.roots : [];
            const names = Array.isArray(row.rootNames) ? row.rootNames : [];
            for (let i = 0; i < roots.length; i += 1) {
                if (typeof roots[i] === 'string' && roots[i]) {
                    out.push({ path: roots[i], name: names[i] || '', source: 'mcp' });
                }
            }
        }
    } catch {
        // Ignore unreadable registry.
    }
    return out;
}

function isDefaultUserConfig(config) {
    if (!config || !config.configPath) return false;
    try {
        const cfgDir = path.resolve(path.dirname(config.configPath));
        const mcpHome = path.resolve(defaultMcpHome());
        return cfgDir === mcpHome;
    } catch {
        return false;
    }
}

/**
 * Merges static config allowlist with MCP-authorized workspaces and local coding-agent
 * trusted workspaces (Codex, Claude Code, DeepSeek Harness, Desktop folder grants).
 * Every returned workspace has an opaque ID; raw paths are never accepted from mobile clients.
 */
function discoverWorkspaces({
    config,
    health = null,
    mcpSessions = [],
    nativeSessions = [],
    options = {},
} = {}) {
    const homeDir = options.homeDir || os.homedir();
    const mcpHome = options.mcpHome || (config && config.configPath ? path.dirname(config.configPath) : defaultMcpHome());
    const enableHostDiscovery = options.autoDiscoverWorkspaces !== undefined
        ? Boolean(options.autoDiscoverWorkspaces)
        : (config && config.autoDiscoverWorkspaces !== undefined
            ? Boolean(config.autoDiscoverWorkspaces)
            : isDefaultUserConfig(config));

    const byCanonical = new Map();
    const results = [];

    const addWorkspace = ({ id, name, rawPath, source, allowMissing = false }) => {
        const canonical = canonicalExistingDir(rawPath);
        if (!canonical) {
            if (allowMissing && id && WORKSPACE_ID_RE.test(id)) {
                results.push({
                    id,
                    name: name || id,
                    path: rawPath,
                    canonicalPath: null,
                    exists: false,
                    source: source || 'allowlist',
                });
            }
            return;
        }
        if (source !== 'allowlist' && !isSafeWorkspacePath(canonical, homeDir)) {
            return;
        }
        if (byCanonical.has(canonical)) {
            return;
        }
        const displayName = displayNameForPath(canonical, name);
        const resolvedId = (id && WORKSPACE_ID_RE.test(id)) ? id : stableWorkspaceId(canonical, displayName);
        const entry = {
            id: resolvedId,
            name: displayName,
            path: canonical,
            canonicalPath: canonical,
            exists: true,
            source: source || 'mcp',
        };
        byCanonical.set(canonical, entry);
        results.push(entry);
    };

    // 1. Explicit allowlist from mobile-relay.json (highest priority, keeps exact IDs).
    for (const ws of (config && Array.isArray(config.workspaces) ? config.workspaces : [])) {
        addWorkspace({
            id: ws.id,
            name: ws.name,
            rawPath: ws.path,
            source: 'allowlist',
            allowMissing: true,
        });
    }

    // 2. Live keepwork-mcp /health workspaceRoot.
    const healthRoot = health && health.online && health.data
        ? (health.data.workspaceRoot || health.data.root || '')
        : '';
    if (typeof healthRoot === 'string' && healthRoot) {
        addWorkspace({ rawPath: healthRoot, name: '', source: 'mcp' });
    }

    // 3. Active/persisted MCP sessions returned by keepwork-mcp /agents/sessions.
    for (const sess of (Array.isArray(mcpSessions) ? mcpSessions : [])) {
        if (!sess || sess.removed === true) continue;
        const roots = Array.isArray(sess.roots) ? sess.roots : [];
        const names = Array.isArray(sess.rootNames) ? sess.rootNames : [];
        for (let i = 0; i < roots.length; i += 1) {
            addWorkspace({ rawPath: roots[i], name: names[i] || '', source: 'mcp' });
        }
    }

    // 4. Native Codex / Agent sessions from keepwork-mcp /agents/native-sessions/*.
    for (const nativeSess of (Array.isArray(nativeSessions) ? nativeSessions : [])) {
        if (!nativeSess) continue;
        const cwd = nativeSess.cwd || (Array.isArray(nativeSess.roots) ? nativeSess.roots[0] : '');
        if (cwd) {
            addWorkspace({ rawPath: cwd, name: '', source: nativeSess.backend || 'codex' });
        }
    }

    // 5. Host-local authorized workspaces (Desktop folder-grants, Codex trusted projects, Claude, DSH).
    if (enableHostDiscovery) {
        const grantFiles = options.folderGrantFiles || [
            path.join(mcpHome, 'folder-grants.json'),
            path.join(homeDir, 'Library', 'Application Support', 'Baifan', 'folder-grants.json'),
            path.join(homeDir, 'Library', 'Application Support', 'com.baifan.desktop', 'folder-grants.json'),
            path.join(homeDir, 'Library', 'Application Support', 'Keepwork', 'folder-grants.json'),
            path.join(homeDir, 'Library', 'Application Support', 'aichat-desktop', 'folder-grants.json'),
        ];
        for (const item of readDesktopFolderGrants(grantFiles)) {
            addWorkspace({ rawPath: item.path, name: item.name, source: item.source });
        }

        for (const item of readPersistedAgentSessionRoots(mcpHome)) {
            addWorkspace({ rawPath: item.path, name: item.name, source: item.source });
        }

        // Codex trusted projects (~/.codex/config.toml)
        const codexConfigPath = options.codexConfigPath || path.join(homeDir, '.codex', 'config.toml');
        if (fs.existsSync(codexConfigPath)) {
            try {
                const toml = fs.readFileSync(codexConfigPath, 'utf8');
                for (const projectPath of parseCodexTrustedProjects(toml)) {
                    addWorkspace({ rawPath: projectPath, name: '', source: 'codex' });
                }
            } catch {
                // Ignore unreadable codex config.
            }
        }

        // Claude Code project directories (~/.claude/projects/*)
        const claudeProjectsDir = options.claudeProjectsDir || path.join(homeDir, '.claude', 'projects');
        if (fs.existsSync(claudeProjectsDir)) {
            try {
                for (const name of fs.readdirSync(claudeProjectsDir).slice(0, 64)) {
                    const decoded = decodeEncodedProjectDir(name);
                    if (decoded) {
                        addWorkspace({ rawPath: decoded, name: '', source: 'claude' });
                    }
                }
            } catch {
                // Ignore unreadable claude dir.
            }
        }

        // DeepSeek Harness session workspaces (~/.dsh/sessions/*)
        const dshSessionsDir = options.dshSessionsDir || path.join(homeDir, '.dsh', 'sessions');
        if (fs.existsSync(dshSessionsDir)) {
            try {
                for (const name of fs.readdirSync(dshSessionsDir).slice(0, 64)) {
                    const decoded = decodeEncodedProjectDir(name);
                    if (decoded) {
                        addWorkspace({ rawPath: decoded, name: '', source: 'deepseek' });
                    }
                }
            } catch {
                // Ignore unreadable dsh dir.
            }
        }
    }

    // Ensure unique display names when two different paths share the same basename.
    const nameCounts = new Map();
    for (const ws of results) {
        nameCounts.set(ws.name, (nameCounts.get(ws.name) || 0) + 1);
    }
    for (const ws of results) {
        if ((nameCounts.get(ws.name) || 0) > 1 && ws.canonicalPath) {
            const parent = path.basename(path.dirname(ws.canonicalPath));
            if (parent) {
                ws.name = `${ws.name} (${parent})`;
            }
        }
    }

    return results;
}

function findWorkspaceByCanonicalPath(workspaces, rootPath) {
    const target = canonicalExistingDir(rootPath);
    if (!target || !Array.isArray(workspaces)) return null;
    for (const ws of workspaces) {
        if (ws && ws.canonicalPath === target) {
            return ws;
        }
    }
    return null;
}

module.exports = {
    isSafeWorkspacePath,
    stableWorkspaceId,
    parseCodexTrustedProjects,
    decodeEncodedProjectDir,
    discoverWorkspaces,
    findWorkspaceByCanonicalPath,
};

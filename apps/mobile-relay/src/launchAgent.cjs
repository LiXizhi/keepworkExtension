'use strict';

const cp = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { defaultMcpHome } = require('./config.cjs');
const { loadBrandConfig } = require('../../../scripts/lib/brand-config.cjs');

const BRAND = loadBrandConfig();
const RELAY_LABEL = BRAND.local.relayLaunchdLabel;
const MCP_LABEL = BRAND.local.mcpLaunchdLabel;

function xmlEscape(value) {
    return String(value || '')
        .replace(/&/g, '&amp;')
        .replace(/</g, '&lt;')
        .replace(/>/g, '&gt;')
        .replace(/"/g, '&quot;')
        .replace(/'/g, '&apos;');
}

function launchAgentsDir(homeDir = os.homedir()) {
    return path.join(homeDir, 'Library', 'LaunchAgents');
}

function buildEnvPath(homeDir = os.homedir()) {
    const parts = [
        path.join(homeDir, '.local', 'bin'),
        path.join(homeDir, '.cargo', 'bin'),
        '/opt/homebrew/bin',
        '/usr/local/bin',
        '/usr/bin',
        '/bin',
        '/usr/sbin',
        '/sbin',
    ];
    const extra = String(process.env.PATH || '').split(':').filter(Boolean);
    for (const entry of extra) {
        if (!parts.includes(entry)) parts.push(entry);
    }
    return parts.join(':');
}

function renderPlist({ label, programArguments, workingDirectory, stdoutPath, stderrPath, envPath, keepAliveMode = 'always' }) {
    const argsXml = programArguments
        .map((arg) => `        <string>${xmlEscape(arg)}</string>`)
        .join('\n');
    const keepAliveXml = keepAliveMode === 'onCrash'
        ? [
            '    <key>KeepAlive</key>',
            '    <dict>',
            '        <key>SuccessfulExit</key>',
            '        <false/>',
            '    </dict>',
        ].join('\n')
        : '    <key>KeepAlive</key>\n    <true/>';

    return [
        '<?xml version="1.0" encoding="UTF-8"?>',
        '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">',
        '<plist version="1.0">',
        '<dict>',
        `    <key>Label</key>`,
        `    <string>${xmlEscape(label)}</string>`,
        '    <key>ProgramArguments</key>',
        '    <array>',
        argsXml,
        '    </array>',
        `    <key>WorkingDirectory</key>`,
        `    <string>${xmlEscape(workingDirectory)}</string>`,
        '    <key>RunAtLoad</key>',
        '    <true/>',
        keepAliveXml,
        '    <key>ThrottleInterval</key>',
        '    <integer>5</integer>',
        '    <key>EnvironmentVariables</key>',
        '    <dict>',
        '        <key>PATH</key>',
        `        <string>${xmlEscape(envPath)}</string>`,
        '    </dict>',
        `    <key>StandardOutPath</key>`,
        `    <string>${xmlEscape(stdoutPath)}</string>`,
        `    <key>StandardErrorPath</key>`,
        `    <string>${xmlEscape(stderrPath)}</string>`,
        '</dict>',
        '</plist>',
        '',
    ].join('\n');
}

function buildRelayPlist({ nodePath = process.execPath, cliPath, configPath, repoRoot, logDir = defaultMcpHome(), homeDir = os.homedir() }) {
    const args = [nodePath, cliPath, 'start', '--lan-tls'];
    if (configPath) args.push('--config', configPath);
    return renderPlist({
        label: RELAY_LABEL,
        programArguments: args,
        workingDirectory: repoRoot,
        stdoutPath: path.join(logDir, 'mobile-relay.log'),
        stderrPath: path.join(logDir, 'mobile-relay.err.log'),
        envPath: buildEnvPath(homeDir),
        keepAliveMode: 'always',
    });
}

function resolveMcpBinaryPath(repoRoot) {
    if (!repoRoot) return '';
    const archDir = process.arch === 'arm64' ? 'arm64' : 'x64';
    const candidates = [
        path.join(repoRoot, 'apps', 'mcp-rust', 'target', 'release', 'keepwork-mcp'),
        path.join(repoRoot, 'apps', 'aichat-rust', 'src-tauri', 'resources', 'mcp-runtime', archDir, 'bin', 'keepwork-mcp'),
        path.join(repoRoot, 'apps', 'aichat-rust', 'src-tauri', 'resources', 'mcp-runtime', 'arm64', 'bin', 'keepwork-mcp'),
    ];
    for (const candidate of candidates) {
        try {
            const st = fs.statSync(candidate);
            if (st.isFile() && (st.mode & 0o111) !== 0) return candidate;
        } catch {
            // Try next candidate.
        }
    }
    return '';
}

function buildMcpPlist({ nodePath = process.execPath, mcpBinaryPath = '', mcpCliPath, repoRoot, port = BRAND.local.mcpPort, logDir = defaultMcpHome(), homeDir = os.homedir() }) {
    const programArguments = mcpBinaryPath
        ? [mcpBinaryPath, '--port', String(port), '--root', repoRoot]
        : [nodePath, mcpCliPath, '--port', String(port), '--root', repoRoot];
    return renderPlist({
        label: MCP_LABEL,
        programArguments,
        workingDirectory: repoRoot,
        stdoutPath: path.join(logDir, `${BRAND.local.mcpServiceName}-launchd.log`),
        stderrPath: path.join(logDir, `${BRAND.local.mcpServiceName}-launchd.err.log`),
        envPath: buildEnvPath(homeDir),
        // Daemon exits 0 when another instance (e.g., Desktop) already owns the MCP port.
        keepAliveMode: 'onCrash',
    });
}

function runLaunchctl(args) {
    return cp.spawnSync('/bin/launchctl', args, { encoding: 'utf8' });
}

function guiDomain() {
    const uid = typeof process.getuid === 'function' ? process.getuid() : 501;
    return `gui/${uid}`;
}

function isAgentLoaded(label) {
    if (process.platform !== 'darwin') return false;
    const res = runLaunchctl(['print', `${guiDomain()}/${label}`]);
    return res.status === 0;
}

function installLaunchAgents({
    repoRoot,
    cliPath,
    mcpBinaryPath,
    mcpCliPath,
    configPath,
    includeMcp = true,
    loadNow = true,
    homeDir = os.homedir(),
    logDir = defaultMcpHome(),
}) {
    if (process.platform !== 'darwin') {
        throw new Error('LaunchAgent autostart is only supported on macOS');
    }
    const agentsDir = launchAgentsDir(homeDir);
    fs.mkdirSync(agentsDir, { recursive: true, mode: 0o755 });
    fs.mkdirSync(logDir, { recursive: true, mode: 0o700 });

    const installed = [];
    const domain = guiDomain();

    const resolvedBinary = mcpBinaryPath || resolveMcpBinaryPath(repoRoot);
    const hasMcpTarget = Boolean((resolvedBinary && fs.existsSync(resolvedBinary)) || (mcpCliPath && fs.existsSync(mcpCliPath)));
    if (includeMcp && hasMcpTarget) {
        const mcpPlistPath = path.join(agentsDir, `${MCP_LABEL}.plist`);
        const xml = buildMcpPlist({
            mcpBinaryPath: resolvedBinary && fs.existsSync(resolvedBinary) ? resolvedBinary : '',
            mcpCliPath,
            repoRoot,
            logDir,
            homeDir,
        });
        fs.writeFileSync(mcpPlistPath, xml, { encoding: 'utf8', mode: 0o644 });
        if (loadNow) {
            runLaunchctl(['bootout', `${domain}/${MCP_LABEL}`]);
            const boot = runLaunchctl(['bootstrap', domain, mcpPlistPath]);
            if (boot.status !== 0) {
                throw new Error(`launchctl bootstrap ${MCP_LABEL} failed: ${(boot.stderr || boot.stdout || '').trim()}`);
            }
        }
        installed.push({
            label: MCP_LABEL,
            plistPath: mcpPlistPath,
            engine: resolvedBinary && fs.existsSync(resolvedBinary) ? 'rust' : 'node',
            loaded: loadNow ? isAgentLoaded(MCP_LABEL) : false,
        });
    }

    const relayPlistPath = path.join(agentsDir, `${RELAY_LABEL}.plist`);
    const relayXml = buildRelayPlist({ cliPath, configPath, repoRoot, logDir, homeDir });
    fs.writeFileSync(relayPlistPath, relayXml, { encoding: 'utf8', mode: 0o644 });
    if (loadNow) {
        runLaunchctl(['bootout', `${domain}/${RELAY_LABEL}`]);
        const boot = runLaunchctl(['bootstrap', domain, relayPlistPath]);
        if (boot.status !== 0) {
            throw new Error(`launchctl bootstrap ${RELAY_LABEL} failed: ${(boot.stderr || boot.stdout || '').trim()}`);
        }
    }
    installed.push({ label: RELAY_LABEL, plistPath: relayPlistPath, loaded: loadNow ? isAgentLoaded(RELAY_LABEL) : false });

    return installed;
}

function uninstallLaunchAgents({ homeDir = os.homedir(), unloadNow = true } = {}) {
    const agentsDir = launchAgentsDir(homeDir);
    const domain = guiDomain();
    const removed = [];
    for (const label of [RELAY_LABEL, MCP_LABEL]) {
        const plistPath = path.join(agentsDir, `${label}.plist`);
        if (unloadNow && process.platform === 'darwin') {
            runLaunchctl(['bootout', `${domain}/${label}`]);
        }
        if (fs.existsSync(plistPath)) {
            fs.unlinkSync(plistPath);
            removed.push({ label, plistPath });
        }
    }
    return removed;
}

function launchAgentsStatus({ homeDir = os.homedir() } = {}) {
    const agentsDir = launchAgentsDir(homeDir);
    return [MCP_LABEL, RELAY_LABEL].map((label) => {
        const plistPath = path.join(agentsDir, `${label}.plist`);
        return {
            label,
            plistPath,
            installed: fs.existsSync(plistPath),
            loaded: isAgentLoaded(label),
        };
    });
}

module.exports = {
    RELAY_LABEL,
    MCP_LABEL,
    xmlEscape,
    launchAgentsDir,
    resolveMcpBinaryPath,
    buildRelayPlist,
    buildMcpPlist,
    installLaunchAgents,
    uninstallLaunchAgents,
    launchAgentsStatus,
};

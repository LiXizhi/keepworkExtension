import * as fs from 'node:fs';
import * as path from 'node:path';
import * as os from 'node:os';

// GUI-launched daemons inherit a minimal PATH (/usr/bin:/bin:/usr/sbin:/sbin).
// CLIs installed through a Node version manager or a per-user prefix are never
// on it, so channel setup reported "CLI unavailable" even when the binary was
// on the user's shell PATH. These helpers list the usual install locations.
function isDirectory(dir: string): boolean {
    try { return fs.statSync(dir).isDirectory(); } catch { return false; }
}

function npmPrefix(): string {
    return process.env.npm_config_prefix || process.env.NPM_CONFIG_PREFIX || '';
}

function versionPrefixes(): string[] {
    const home = os.homedir();
    const roots: Array<[string, string]> = [
        [path.join(home, '.nvm', 'versions', 'node'), ''],
        [path.join(home, '.local', 'share', 'fnm', 'node-versions'), 'installation'],
        [path.join(home, '.nodenv', 'versions'), ''],
    ];
    const prefixes: string[] = [];
    for (const [root, suffix] of roots) {
        let versions: string[] = [];
        try { versions = fs.readdirSync(root); } catch { continue; }
        for (const version of versions) prefixes.push(path.join(root, version, suffix));
    }
    return prefixes;
}

// npm's global prefix holds the `dws`/`lark-cli` shims and the `node_modules`
// tree beside them. `%APPDATA%\npm` is the Windows default; a Node runtime from
// nodejs.org or nvm-windows keeps that layout next to `node.exe` instead, which
// is where `npm prefix -g` points on a Windows nvm install.
function npmGlobalPrefixes(): string[] {
    const prefixes: string[] = [];
    if (process.env.APPDATA) prefixes.push(path.join(process.env.APPDATA, 'npm'));
    const custom = npmPrefix();
    if (custom && path.isAbsolute(custom)) prefixes.push(custom);
    const nvmHome = process.env.NVM_HOME;
    for (const dir of [process.env.NVM_SYMLINK, process.env.ProgramFiles]) {
        if (!dir) continue;
        prefixes.push(dir, path.join(dir, 'nodejs'));
    }
    if (process.env.LOCALAPPDATA) prefixes.push(path.join(process.env.LOCALAPPDATA, 'nvm', 'nodejs'));
    if (nvmHome) {
        prefixes.push(path.join(nvmHome, 'nodejs'));
        let versions: string[] = [];
        try { versions = fs.readdirSync(nvmHome); } catch { /* nvm home may be absent */ }
        for (const version of versions) prefixes.push(path.join(nvmHome, version));
    }
    prefixes.push(path.join(os.homedir(), '.npm-global'));
    return prefixes;
}

/** Directories that may hold globally installed executables. */
export function cliSearchDirs(): string[] {
    const home = os.homedir();
    const prefix = npmPrefix();
    const dirs = [
        process.env.KEEPWORK_CLI_BIN || '',
        path.join(home, '.local', 'bin'),
        path.join(home, '.npm-global', 'bin'),
        path.join(home, '.volta', 'bin'),
        path.join(home, '.bun', 'bin'),
        path.join(home, 'Library', 'pnpm'),
        path.join(home, '.local', 'share', 'pnpm'),
        ...(process.env.APPDATA ? [path.join(process.env.APPDATA, 'npm')] : []),
        '/opt/homebrew/bin',
        '/usr/local/bin',
        ...versionPrefixes().map(prefix => path.join(prefix, 'bin')),
        ...(process.platform === 'win32' ? npmGlobalPrefixes() : []),
        ...(prefix && process.platform !== 'win32' ? [path.join(prefix, 'bin')] : []),
    ];
    return dirs.filter(dir => dir && isDirectory(dir));
}

/** `node_modules` parents of global installs (npm prefixes and version managers). */
export function globalModuleDirs(): string[] {
    const home = os.homedir();
    const prefix = npmPrefix();
    const dirs = [
        ...(process.env.APPDATA ? [path.join(process.env.APPDATA, 'npm')] : []),
        path.join(home, '.npm-global', 'lib'),
        '/usr/local/lib',
        '/opt/homebrew/lib',
        ...versionPrefixes().map(prefix => path.join(prefix, 'lib')),
        ...(process.platform === 'win32' ? npmGlobalPrefixes() : []),
        ...(prefix ? [prefix, path.join(prefix, 'lib')] : []),
    ];
    // Windows npm puts node_modules beside its PATH shims; POSIX npm puts it
    // in ../lib relative to the bin directory. Never execute a .cmd/.ps1 shim:
    // the channel resolves the package's native binary beneath these roots.
    for (const dir of [...(process.env.PATH || process.env.Path || '').split(path.delimiter), ...cliSearchDirs()]) {
        if (!path.isAbsolute(dir)) continue;
        dirs.push(dir, path.join(path.dirname(dir), 'lib'));
    }
    return [...new Set(dirs)].filter(dir => path.isAbsolute(dir) && isDirectory(dir));
}

// npm installs CLIs as `#!/usr/bin/env node` shims. A GUI-launched daemon has
// no Node on PATH, so prepend the runtime's own bin directory (and the usual
// install prefixes) for child processes.
export function cliChildEnv(): NodeJS.ProcessEnv {
    const key = process.platform === 'win32' ? 'Path' : 'PATH';
    const current = process.env[key] || process.env.PATH || '';
    const dirs = [path.dirname(process.execPath), ...cliSearchDirs(), ...String(current).split(path.delimiter)];
    return { ...process.env, [key]: [...new Set(dirs.filter(Boolean))].join(path.delimiter) };
}

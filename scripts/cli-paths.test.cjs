const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const Module = require('node:module');
const ts = require('typescript');

function load(name) {
    const file = path.resolve(__dirname, '../src/core', name + '.ts');
    const m = new Module(file, module);
    m.filename = file; m.paths = module.paths;
    m.require = id => {
        if (id.startsWith('./')) {
            const base = path.basename(id).replace(/\.ts$/, '');
            const target = path.resolve(__dirname, '../src/core', base + '.ts');
            if (fs.existsSync(target)) return load(base);
        }
        return require(id);
    };
    m._compile(ts.transpileModule(fs.readFileSync(file, 'utf8'), {
        compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
    }).outputText, file);
    return m.exports;
}

function withHome(t, setup) {
    const home = fs.mkdtempSync(path.join(os.tmpdir(), 'keepwork-cli-'));
    // `os.homedir()` reads USERPROFILE on Windows and HOME elsewhere, so both
    // move. The npm and version-manager variables move with them: this host has
    // real CLIs in the user profile and an nvm prefix, and a lookup test must
    // see only what it created.
    const keys = ['HOME', 'USERPROFILE', 'PATH', 'APPDATA', 'LOCALAPPDATA', 'ProgramFiles',
        'NVM_HOME', 'NVM_SYMLINK', 'KEEPWORK_DWS_PATH', 'KEEPWORK_LARK_PATH', 'npm_config_prefix'];
    const saved = Object.fromEntries(keys.map(key => [key, process.env[key]]));
    process.env.HOME = home;
    process.env.USERPROFILE = home;
    process.env.APPDATA = path.join(home, 'AppData/Roaming');
    process.env.LOCALAPPDATA = path.join(home, 'AppData/Local');
    process.env.PATH = '/usr/bin:/bin';
    for (const key of ['ProgramFiles', 'NVM_HOME', 'NVM_SYMLINK', 'KEEPWORK_DWS_PATH', 'KEEPWORK_LARK_PATH', 'npm_config_prefix']) delete process.env[key];
    t.after(() => {
        for (const [key, value] of Object.entries(saved)) value === undefined ? delete process.env[key] : process.env[key] = value;
        fs.rmSync(home, { recursive: true, force: true });
    });
    setup(home);
    return home;
}

function touchExecutable(file) {
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, '#!/bin/sh\n');
    fs.chmodSync(file, 0o755);
}

// The resolvers look for `dws.exe`/`lark-cli.exe` on Windows.
const cliFile = (name, ext = '') => process.platform === 'win32' ? name + (ext || '.exe') : name;

test('resolveDws finds a version-manager global bin when the daemon PATH is minimal', t => {
    withHome(t, home => touchExecutable(path.join(home, '.nvm/versions/node/v22.23.2/bin', cliFile('dws'))));
    assert.match(load('messagingDingtalk').resolveDws(), /\.nvm[\\/]versions[\\/]node[\\/]v22\.23\.2[\\/]bin[\\/]dws(\.exe)?$/);
});

test('resolveDws falls back to an npm global package vendor binary', t => {
    withHome(t, home => touchExecutable(path.join(home, '.npm-global/lib/node_modules/dingtalk-workspace-cli/vendor', cliFile('dws'))));
    assert.match(load('messagingDingtalk').resolveDws(), /dingtalk-workspace-cli[\\/]vendor[\\/]dws(\.exe)?$/);
});

test('resolveLark finds a version-manager global bin when the daemon PATH is minimal', t => {
    withHome(t, home => touchExecutable(path.join(home, '.nvm/versions/node/v22.23.2/bin', cliFile('lark-cli'))));
    assert.match(load('messagingFeishu').resolveLark(), /\.nvm[\\/]versions[\\/]node[\\/]v22\.23\.2[\\/]bin[\\/]lark-cli(\.exe)?$/);
});

test('resolveLark falls back to a global node_modules package bin', t => {
    withHome(t, home => touchExecutable(path.join(home, '.npm-global/lib/node_modules/@larksuite/cli/bin', cliFile('lark-cli'))));
    assert.match(load('messagingFeishu').resolveLark(), /@larksuite[\\/]cli[\\/]bin[\\/]lark-cli(\.exe)?$/);
});

test('explains how to fix a missing CLI when no install exists', t => {
    withHome(t, () => {});
    assert.throws(() => load('messagingDingtalk').resolveDws(), /KEEPWORK_DWS_PATH/);
    assert.throws(() => load('messagingFeishu').resolveLark(), /@larksuite\/cli/);
});

test('resolveDws finds an npm install inside the node runtime prefix', t => {
    const home = withHome(t, () => {});
    const prefix = path.join(home, 'nodejs');
    process.env.NVM_SYMLINK = prefix;
    touchExecutable(path.join(prefix, 'node_modules/dingtalk-workspace-cli/vendor', cliFile('dws')));
    touchExecutable(path.join(prefix, cliFile('dws')));
    const resolved = load('messagingDingtalk').resolveDws();
    assert.equal(resolved, path.join(prefix, cliFile('dws')), 'an npm shim resolves before the vendored binary');
    assert.ok(load('cliPaths').cliSearchDirs().includes(prefix), 'child PATH carries the npm shim directory');
    assert.ok(load('cliPaths').globalModuleDirs().includes(prefix), 'global module lookup carries the npm prefix');
});

test('resolveDws honours an explicit npm prefix', t => {
    const home = withHome(t, () => {});
    const prefix = path.join(home, 'custom-npm');
    process.env.npm_config_prefix = prefix;
    touchExecutable(path.join(prefix, 'node_modules/dingtalk-workspace-cli/vendor', cliFile('dws')));
    assert.match(load('messagingDingtalk').resolveDws(), /custom-npm[\\/]node_modules[\\/]dingtalk-workspace-cli[\\/]vendor[\\/]dws(\.exe)?$/);
});

test('child processes get the runtime node dir and global bins on PATH', t => {
    withHome(t, home => touchExecutable(path.join(home, '.nvm/versions/node/v22.23.2/bin', cliFile('dws'))));
    const env = load('cliPaths').cliChildEnv();
    const key = process.platform === 'win32' ? 'Path' : 'PATH';
    const dirs = env[key].split(path.delimiter);
    assert.equal(dirs[0], path.dirname(process.execPath), 'npm CLI shims need a node on PATH');
    assert.ok(dirs.includes(path.join(os.homedir(), '.nvm/versions/node/v22.23.2/bin')));
});

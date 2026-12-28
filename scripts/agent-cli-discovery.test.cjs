const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const os = require('node:os');
const ts = require('typescript');
require.extensions['.ts'] = (mod, file) => mod._compile(ts.transpileModule(fs.readFileSync(file, 'utf8'), { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2020 } }).outputText, file);
const { AGENT_CLI, AGENT_BACKENDS } = require('../src/core/agentCliBackends.ts');
const { resolveAgentCli, cliCommand } = require('../src/core/agentCliProcess.ts');

test('Windows official Cursor PowerShell wrapper resolves the newest complete bundled Node package without a shell', t => {
    const { home, options, put } = fixture(t, 'win32');
    options.env.LOCALAPPDATA = path.join(home, 'Local');
    const wrapper = put('Local/cursor-agent/cursor-agent.ps1', '# official wrapper; never execute during discovery');
    const cmd = put('Local/cursor-agent/agent.cmd', 'powershell -File cursor-agent.ps1 %*');
    put('Local/cursor-agent/versions/2026.9.30-abc/node.exe');
    put('Local/cursor-agent/versions/2026.9.30-abc/index.js');
    const node = put('Local/cursor-agent/versions/2026.10.1-10-12-30-def/node.exe');
    const entry = put('Local/cursor-agent/versions/2026.10.1-10-12-30-def/index.js');
    put('Local/cursor-agent/versions/2026.10.2-aaa/index.js');
    put('Local/cursor-agent/versions/untrusted/index.js');
    const args = ['acp', 'text $() & spaces'];
    assert.deepEqual(resolveAgentCli('cursor', args, undefined, options), { executable: node, args: [entry, ...args], path: entry, source: 'common' });
    for (const configured of [wrapper, cmd]) assert.deepEqual(resolveAgentCli('cursor', args, configured, options), { executable: node, args: [entry, ...args], path: entry, source: 'configured' });
    options.pathDirs = [path.dirname(cmd)];
    assert.equal(resolveAgentCli('cursor', args, undefined, options).source, 'PATH');
    fs.unlinkSync(entry);
    assert.match(resolveAgentCli('cursor', args, undefined, options).path, /2026\.9\.30-abc/);
});
function fixture(t, platform) {
    const home = fs.mkdtempSync(path.join(os.tmpdir(), 'cli discovery '));
    t.after(() => fs.rmSync(home, { recursive: true, force: true }));
    const options = { home, platform, env: {}, systemDirs: [], applicationDirs: [path.join(home, 'Applications')] };
    const put = (rel, content = '') => { const target = path.join(home, rel); fs.mkdirSync(path.dirname(target), { recursive: true }); fs.writeFileSync(target, content, { mode: 0o755 }); return target; };
    return { home, options, put };
}
test('npm CLIs in the managed user prefix use the portable Node runtime when system PATH is stale', t => {
    const mac = fixture(t, 'darwin');
    const macEntry = mac.put('.npm-global/bin/qwen', '#!/usr/bin/env node\n');
    const macNode = mac.put('.local/share/keepwork/node-v24.24.0/bin/node');
    const macArgs = ['--acp'];
    assert.deepEqual(resolveAgentCli('qwen', macArgs, undefined, mac.options),
        { executable: macNode, args: [macEntry, ...macArgs], path: macEntry, source: 'common' });
    const custom = mac.put('custom/qwen', '#!/usr/bin/env node\n');
    assert.equal(resolveAgentCli('qwen', macArgs, custom, mac.options).executable, process.execPath);

    const win = fixture(t, 'win32');
    win.options.env.APPDATA = path.join(win.home, 'Roaming');
    win.options.env.LOCALAPPDATA = path.join(win.home, 'Local');
    win.put('Roaming/npm/qwen.cmd', '"%dp0%\\node_modules\\@qwen-code\\qwen-code\\bin\\qwen.js" %*');
    const entry = win.put('Roaming/npm/node_modules/@qwen-code/qwen-code/bin/qwen.js');
    const node = win.put('Local/Keepwork/node-v24.24.0/node.exe');
    assert.deepEqual(resolveAgentCli('qwen', macArgs, undefined, win.options),
        { executable: node, args: [entry, ...macArgs], path: entry, source: 'common' });
    fs.unlinkSync(node);
    assert.equal(resolveAgentCli('qwen', macArgs, undefined, win.options).executable, process.execPath);
});
test('千问办公 selects the newest complete Windows bundle independently of Qwen Code and PATH', t => {
    const { home, options, put } = fixture(t, 'win32');
    options.env.LOCALAPPDATA = path.join(home, 'Local');
    delete options.applicationDirs;
    const spec = AGENT_CLI.qwenwork;
    assert.deepEqual(spec.commands, ['qoderclicn']);
    assert.deepEqual(spec.args, ['--acp']);
    assert.equal(spec.login, '');
    assert.equal(spec.installUrl, 'https://qwenwork.cn/download');
    assert.equal(spec.npm, undefined);
    const bundle = version => 'Local/Programs/QwenWorkCN/' + version + '/resources/bin/';
    const legacy = put('path/qwen.exe');
    options.pathDirs = [path.dirname(legacy)];
    put(bundle('2.11.0-26120703') + 'qwenwork.exe');
    put(bundle('2.11.0-26120703') + 'qoderclicn-legacy.exe');
    put(bundle('not-a-version') + 'qoderclicn.exe');
    const resolve = () => resolveAgentCli('qwenwork', spec.args, undefined, options);
    assert.throws(resolve, /CLI not found/);
    const fallback = put('path/qoderclicn.exe');
    assert.equal(resolve().path, fallback);
    const previous = put(bundle('2.9.7-26113001') + 'qoderclicn.exe');
    const latest = put(bundle('2.10.0-26120702') + 'qoderclicn.exe');
    assert.deepEqual(resolve(), { executable: latest, args: ['--acp'], path: latest, source: 'desktop' });
    assert.equal(resolveAgentCli('qwen', ['--acp'], undefined, options).path, legacy);
    fs.unlinkSync(latest);
    assert.equal(resolve().path, previous);
    options.env.KEEPWORK_QWENWORK_PATH = fallback;
    assert.equal(resolve().path, fallback);
});
test('千问办公 discovers its macOS application bundle before PATH', t => {
    const { options, put } = fixture(t, 'darwin');
    const bundled = put('Applications/千问办公.app/Contents/Resources/bin/qoderclicn');
    options.pathDirs = [path.dirname(put('path/qoderclicn'))];
    const launch = resolveAgentCli('qwenwork', [], undefined, options);
    assert.deepEqual(launch, { executable: bundled, args: [], path: bundled, source: 'desktop' });
});
test('Cursor discovery rejects another provider named agent, including aliases in common directories', t => {
    const { home, options, put } = fixture(t, 'darwin');
    const other = put('.grok/downloads/grok-macos', '#!/bin/sh\nexit 0\n');
    fs.mkdirSync(path.join(home, '.grok/bin'), { recursive: true });
    fs.symlinkSync(other, path.join(home, '.grok/bin/agent'));
    fs.mkdirSync(path.join(home, '.local/bin'), { recursive: true });
    fs.symlinkSync(path.join(home, '.grok/bin/agent'), path.join(home, '.local/bin/agent'));
    options.pathDirs = [path.join(home, '.grok/bin'), path.join(home, '.local/bin')];
    assert.throws(() => resolveAgentCli('cursor', ['acp'], undefined, options), /CLI not found/);
    const cursor = put('later/cursor-agent');
    options.pathDirs.push(path.dirname(cursor));
    assert.equal(resolveAgentCli('cursor', ['acp'], undefined, options).path, cursor);
});
test('Cursor official alias-only install is discovered without PATH and explicit custom aliases remain supported', t => {
    const { home, options, put } = fixture(t, 'darwin');
    const official = put('.local/share/cursor-agent/versions/2026.11.1-abc/cursor-agent');
    fs.mkdirSync(path.join(home, '.local/bin'), { recursive: true });
    const alias = path.join(home, '.local/bin/agent');
    fs.symlinkSync(official, alias);
    assert.equal(resolveAgentCli('cursor', ['acp'], undefined, options).path, alias);
    const custom = put('custom/agent');
    assert.equal(resolveAgentCli('cursor', ['acp'], custom, options).path, custom);
    options.pathDirs = [path.dirname(custom)];
    options.env.KEEPWORK_CURSOR_PATH = 'agent';
    assert.equal(resolveAgentCli('cursor', ['acp'], undefined, options).path, custom);
});
for (const platform of ['win32', 'darwin']) {
    for (const backend of AGENT_BACKENDS) test(`${platform}: ${backend} discovery preserves PATH priority and explicit configuration`, t => {
        const { home, options, put } = fixture(t, platform);
        const name = AGENT_CLI[backend].commands[0], suffix = platform === 'win32' ? '.exe' : '';
        const common = put(`.local/bin/${name}${suffix}`), first = put(`first/${name}${suffix}`), second = put(`second/${name}${suffix}`);
        const args = ['--acp', 'text $() & spaces'];
        assert.equal(resolveAgentCli(backend, args, undefined, options).path, common);
        options.pathDirs = [path.join(home, 'first'), path.join(home, 'second')];
        assert.deepEqual(resolveAgentCli(backend, args, undefined, options), { executable: first, args, path: first, source: 'PATH' });
        options.env[`KEEPWORK_${backend === 'gemini' ? 'ANTIGRAVITY' : backend.toUpperCase()}_PATH`] = second;
        assert.equal(resolveAgentCli(backend, args, undefined, options).path, second);
        assert.equal(resolveAgentCli(backend, args, first, options).path, first);
        assert.throws(() => resolveAgentCli(backend, args, path.join(home, 'absent'), options), /Configured.*not found/);
    });
}
test('Windows discovers extensionless npm CodeBuddy shim with shell-free Node arguments', t => {
    const { home, options, put } = fixture(t, 'win32');
    const prefix = path.join(home, 'Roaming', 'npm'); options.env.APPDATA = path.join(home, 'Roaming');
    const script = put('Roaming/npm/node_modules/@tencent-ai/codebuddy-code/bin/codebuddy', '#!/usr/bin/env node\n');
    put('Roaming/npm/node.exe');
    put('Roaming/npm/codebuddy.cmd', 'IF EXIST "%dp0%\\node.exe" (\nSET "_prog=%dp0%\\node.exe"\n)\n"%_prog%" "%dp0%\\node_modules\\@tencent-ai\\codebuddy-code\\bin\\codebuddy" %*');
    const args = ['--acp', '& never execute'];
    const command = resolveAgentCli('workbuddy', args, undefined, options);
    assert.equal(command.source, 'common'); assert.equal(command.path, script);
    assert.deepEqual(command.args, [script, ...args]); assert.equal(command.executable, process.execPath);
    put('Roaming/npm/workbuddy.cmd', 'node "%~dp0workbuddy-cli.cjs" %*');
    const wrapper = put('Roaming/npm/workbuddy-cli.cjs', '// wrapper');
    assert.deepEqual(cliCommand(path.join(prefix, 'workbuddy.cmd'), args, 'win32'), { executable: process.execPath, args: [wrapper, ...args] });
    put('Roaming/npm/copilot.cmd', '"%dp0%\\..\\outside.js" %*'); put('Roaming/outside.js');
    assert.throws(() => cliCommand(path.join(prefix, 'copilot.cmd'), args, 'win32'), /not a shell launcher/);
});
test('npm packages without PATH shims and extensionless desktop WorkBuddy entries use Node', t => {
    const { options, put } = fixture(t, 'darwin');
    const script = put('.npm-global/lib/node_modules/@tencent-ai/codebuddy-code/bin/codebuddy', '#!/usr/bin/env node\n');
    assert.equal(resolveAgentCli('workbuddy', ['--acp'], undefined, options).path, script);
    fs.unlinkSync(script);
    const desktop = put('Applications/WorkBuddy.app/Contents/Resources/app.asar.unpacked/cli/bin/codebuddy', '#!/usr/bin/env node\n');
    const launch = resolveAgentCli('workbuddy', ['--acp'], undefined, options);
    assert.equal(launch.source, 'desktop'); assert.equal(launch.executable, process.execPath); assert.deepEqual(launch.args, [desktop, '--acp']);
});
test('npm package declared Copilot entry works without a shim and stays inside its package', t => {
    const { options, put } = fixture(t, 'darwin');
    put('.npm-global/lib/node_modules/@github/copilot/package.json', JSON.stringify({ bin: { copilot: './index.js' } }));
    const entry = put('.npm-global/lib/node_modules/@github/copilot/index.js');
    assert.equal(resolveAgentCli('copilot', [], undefined, options).path, entry);
    put('.npm-global/lib/node_modules/@github/copilot/package.json', JSON.stringify({ bin: { copilot: '../outside.js' } }));
    put('.npm-global/lib/node_modules/@github/outside.js');
    assert.throws(() => resolveAgentCli('copilot', [], undefined, options), /CLI not found/);
});
test('Windows desktop Codex selects newest installed version; WorkBuddy desktop is a fallback', t => {
    const { home, options, put } = fixture(t, 'win32');
    options.env.LOCALAPPDATA = path.join(home, 'Local');
    const old = put('Local/OpenAI/Codex/bin/old/codex.exe'), recent = put('Local/OpenAI/Codex/bin/new/codex.exe');
    fs.utimesSync(old, new Date(1000), new Date(1000));
    assert.equal(resolveAgentCli('codex', [], undefined, options).path, recent);
    const desktop = put('Applications/WorkBuddy/resources/app.asar.unpacked/cli/bin/codebuddy', '#!/usr/bin/env node\n');
    assert.equal(resolveAgentCli('workbuddy', [], undefined, options).path, desktop);
    const official = put('.local/bin/codebuddy.exe');
    assert.equal(resolveAgentCli('workbuddy', [], undefined, options).path, official);
});
test('macOS discovers Homebrew, NVM and desktop Codex despite a GUI app PATH', t => {
    const { home, options, put } = fixture(t, 'darwin');
    const brew = put('homebrew/bin/copilot'); options.systemDirs = [path.join(home, 'homebrew/bin')];
    assert.equal(resolveAgentCli('copilot', [], undefined, options).path, brew);
    const nvm = put('.nvm/versions/node/v24.1.0/bin/codebuddy', '#!/usr/bin/env node\n');
    assert.equal(resolveAgentCli('workbuddy', [], undefined, options).path, nvm);
    const desktop = put('Applications/Codex.app/Contents/Resources/codex');
    assert.equal(resolveAgentCli('codex', [], undefined, options).path, desktop);
});
test('missing CLIs produce actionable errors and directories are not treated as executables', t => {
    const { home, options } = fixture(t, 'darwin');
    fs.mkdirSync(path.join(home, '.local/bin/copilot'), { recursive: true });
    assert.throws(() => resolveAgentCli('copilot', [], undefined, options), /CLI not found.*KEEPWORK_COPILOT_PATH/);
});

test('Windows official Cursor installation directory works without PATH', t => {
    const { home, options, put } = fixture(t, 'win32');
    options.env.LOCALAPPDATA = path.join(home, 'Local');
    const cursor = put('Local/cursor-agent/cursor-agent.exe');
    assert.equal(resolveAgentCli('cursor', ['acp'], undefined, options).path, cursor);
});
for (const platform of ['win32', 'darwin', 'linux']) test(`${platform}: open-source Trae Agent discovery ignores enterprise TraeCode CLI names`, t => {
    const { home, options, put } = fixture(t, platform);
    options.env.LOCALAPPDATA = path.join(home, 'Local');
    options.env.TRAECLI_INSTALL_DIR = path.join(home, 'enterprise');
    const suffix = platform === 'win32' ? '.exe' : '';
    for (const directory of ['legacy-path', 'enterprise', 'Local/Programs/TraeCLI/bin', 'Local/Programs/TraeX/bin', 'Local/trae-cli/bin']) {
        put(`${directory}/traecli${suffix}`); put(`${directory}/traex${suffix}`);
    }
    options.pathDirs = [path.join(home, 'legacy-path')];
    assert.throws(() => resolveAgentCli('trae', [], undefined, options), /CLI not found.*KEEPWORK_TRAE_PATH/);
    const entry = put(`.local/bin/trae-cli${suffix}`);
    const args = ['run', 'text $() & 中文'];
    assert.deepEqual(resolveAgentCli('trae', args, undefined, options), { executable: entry, args, path: entry, source: 'common' });
    const configured = put(`custom/trae-cli${suffix}`);
    options.env.KEEPWORK_TRAE_PATH = configured;
    assert.deepEqual(resolveAgentCli('trae', args, undefined, options), { executable: configured, args, path: configured, source: 'configured' });
});
test('Windows native wrapper resolution rejects extra commands without invoking a shell', t => {
    const { home, put } = fixture(t, 'win32');
    const native = put('native/tool.exe');
    const shim = put('native/tool.cmd', '@echo off\r\n"%~dp0tool.exe" %*\r\n');
    assert.deepEqual(cliCommand(shim, ['text $() & spaces'], 'win32'), { executable: native, args: ['text $() & spaces'] });
    put('native/unsafe.cmd', '@echo off\r\n"%~dp0tool.exe" %*\r\necho extra');
    assert.throws(() => cliCommand(path.join(path.dirname(shim), 'unsafe.cmd'), [], 'win32'), /not a shell launcher/);
});
test('a missing CLI can be discovered on a later connection without caching failure or replaying prompts', async t => {
    const { home, put } = fixture(t, process.platform);
    const { AcpHarness } = require('../src/core/acpHarness.ts');
    const target = path.join(home, 'installed-later.cjs');
    const adapter = new AcpHarness('workbuddy', path.join(home, 'cache'), target); t.after(() => adapter.close());
    await assert.rejects(adapter.call('account/read'), /Configured.*not found/);
    put('installed-later.cjs', `require(${JSON.stringify(path.join(__dirname, 'fixtures/fake-acp.cjs'))});`);
    const account = await adapter.call('account/read'); assert.equal(account.authUnknown, true);
    assert.deepEqual(adapter.cliInfo(), { path: target, source: 'configured' });
});

test('ACP startup failure identifies the CLI and exit code without leaking stderr or relaunching', async t => {
    const { home, put } = fixture(t, process.platform);
    const { AcpHarness } = require('../src/core/acpHarness.ts');
    const launches = path.join(home, 'launches');
    const entry = put('broken-cli.cjs', `require('node:fs').appendFileSync(${JSON.stringify(launches)}, 'launch\\n');process.stderr.write('token=fixture-private-token\\n');process.exit(17);`);
    const adapter = new AcpHarness('workbuddy', path.join(home, 'cache'), entry); t.after(() => adapter.close());
    await assert.rejects(adapter.call('account/read'), error => {
        assert.match(error.message, /workbuddy/i);
        assert.ok(error.message.includes(entry));
        assert.match(error.message, /17/);
        assert.match(error.message, /before ACP initialization/);
        assert.ok(!error.message.includes('fixture-private-token'));
        return true;
    });
    await new Promise(resolve => setTimeout(resolve, 75));
    assert.equal(fs.readFileSync(launches, 'utf8'), 'launch\n');
});

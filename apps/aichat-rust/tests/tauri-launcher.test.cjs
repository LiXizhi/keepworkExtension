const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { launch, runtimeTarget } = require('../scripts/tauri.cjs');

function fixture(env = {}) {
  const calls = [];
  const nodeRoot = path.resolve('fixture-node-runtime'), rustRoot = path.resolve('fixture-rust-runtime');
  const options = {
    env, appRoot: path.resolve(__dirname, '..'),
    prepareDesktopDependencies: () => 'fixture-tauri.cjs',
    maintainDebugCache: () => {},
    prepareNodeRuntime: () => { calls.push({ action: 'prepare-node' }); return nodeRoot; },
    prepareRustRuntime: () => { calls.push({ action: 'prepare-rust' }); return rustRoot; },
    validateNodeRuntime: () => { calls.push({ action: 'validate-node' }); },
    validateRustRuntime: () => { calls.push({ action: 'validate-rust' }); },
    runTauri: async (_entry, args, launchEnv) => { calls.push({ action: 'tauri', args, env: launchEnv }); return 0; },
  };
  return { calls, options, nodeRoot, rustRoot };
}

test('ordinary desktop development prepares Rust MCP before starting Tauri', async () => {
  const f = fixture({ PATH: '/test/path', AICHAT_DESKTOP_LOCAL_SOURCE: '1' });
  let checks = 0;
  f.options.maintainDebugCache = () => { checks++; };
  assert.equal(await launch(['dev', '--no-watch'], f.options), 0);
  assert.equal(checks, 1);
  assert.equal(f.calls[0].action, 'prepare-rust');
  assert.equal(f.calls.some(call => call.action === 'prepare-node'), false);
  const started = f.calls.at(-1);
  assert.equal(started.action, 'tauri');
  assert.deepEqual(started.args, ['dev', '--no-watch']);
  assert.equal(started.env.AICHAT_MCP_BUNDLED_DIR, f.rustRoot);
  assert.equal(started.env.AICHAT_MCP_ENGINE, 'rust');
  assert.equal(started.env.PATH, '/test/path');
  assert.equal(started.env.AICHAT_DESKTOP_LOCAL_SOURCE, '1');
  assert.equal(f.options.env.AICHAT_MCP_BUNDLED_DIR, undefined, 'caller environment must not be mutated');
  assert.equal(f.options.env.AICHAT_MCP_ENGINE, undefined);
});

test('dev launches across releases share the Cargo target and leave all four versions untouched', async t => {
  const appRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'aichat-dev-version-'));
  t.after(() => fs.rmSync(appRoot, { recursive: true, force: true }));
  const root = path.join(appRoot, 'src-tauri');
  const target = path.join(root, 'target');
  const debug = path.join(target, 'debug');
  fs.mkdirSync(debug, { recursive: true });
  const f = fixture();
  f.options.appRoot = appRoot;
  const roots = [];
  f.options.maintainDebugCache = options => roots.push(options.root);
  for (const version of ['0.2.613', '0.2.614']) {
    const manifests = {
      'package.json': JSON.stringify({ version }),
      'src-tauri/tauri.conf.json': JSON.stringify({ version }),
      'src-tauri/Cargo.toml': '[package]\nname = "aichat-rust"\nversion = "' + version + '"\n',
      'src-tauri/Cargo.lock': '[[package]]\nname = "aichat-rust"\nversion = "' + version + '"\n',
    };
    for (const [file, content] of Object.entries(manifests)) fs.writeFileSync(path.join(appRoot, file), content);
    for (let i = 0; i < 2; i++) {
      assert.equal(await launch(['dev'], f.options), 0);
      const { args, env } = f.calls.at(-1);
      assert.deepEqual(args, ['dev']);
      assert.equal(path.resolve(root, env.CARGO_TARGET_DIR || 'target'), target);
      assert.equal(path.resolve(root, env.CARGO_BUILD_BUILD_DIR || 'target'), target);
      assert.equal(env.AICHAT_KEEP_DEBUG_CACHE, undefined);
      for (const [file, content] of Object.entries(manifests)) {
        assert.equal(fs.readFileSync(path.join(appRoot, file), 'utf8'), content);
      }
    }
  }
  assert.deepEqual(roots, [root, root, root, root]);
  assert.deepEqual(fs.readdirSync(target), ['debug']);
});

for (const args of [['--help'], ['dev', '--help'], ['dev', '-h'], ['dev', '-V'], ['build', '--target', 'aarch64-apple-darwin'], ['info']]) {
  test(`Tauri ${args.join(' ')} passes through without staging or selecting a runtime`, async () => {
    const f = fixture({ EXISTING: 'preserved' });
    f.options.maintainDebugCache = () => assert.fail('unexpected cache maintenance');
    assert.equal(await launch(args, f.options), 0);
    assert.equal(f.calls.length, 1);
    assert.deepEqual(f.calls[0], { action: 'tauri', args, env: { EXISTING: 'preserved' } });
  });
}

for (const engine of ['rust', 'node']) {
  for (const mode of ['flag', 'environment']) {
    test(`explicit ${engine} development by ${mode} selects only that runtime`, async () => {
      const f = fixture(mode === 'environment' ? { AICHAT_MCP_ENGINE: engine } : {});
      await launch(mode === 'flag' ? [`--mcp-${engine}`, 'dev'] : ['dev'], f.options);
      assert.equal(f.calls[0].action, `prepare-${engine}`);
      assert.equal(f.calls.some(call => call.action === `prepare-${engine === 'rust' ? 'node' : 'rust'}`), false);
      assert.deepEqual(f.calls.at(-1).args, ['dev']);
      assert.equal(f.calls.at(-1).env.AICHAT_MCP_BUNDLED_DIR, engine === 'rust' ? f.rustRoot : f.nodeRoot);
      assert.equal(f.calls.at(-1).env.AICHAT_MCP_ENGINE, engine);
    });
  }
  test(`explicit ${engine} flag overrides an inherited opposite engine`, async () => {
    const f = fixture({ AICHAT_MCP_ENGINE: engine === 'rust' ? 'node' : 'rust' });
    await launch([`--mcp-${engine}`, 'dev'], f.options);
    assert.equal(f.calls[0].action, `prepare-${engine}`);
    assert.equal(f.calls.at(-1).env.AICHAT_MCP_ENGINE, engine);
  });
  for (const key of ['AICHAT_MCP_BUNDLED_DIR', 'AICHAT_MCP_RUNTIME_DIR']) {
    test(`a caller-selected ${engine} runtime via ${key} is validated and preserved`, async () => {
      const runtime = path.resolve('caller-selected-runtime');
      const f = fixture({ [key]: runtime, AICHAT_MCP_ENGINE: engine });
      await launch(['dev'], f.options);
      assert.equal(f.calls.some(call => call.action.startsWith('prepare-')), false);
      assert.equal(f.calls[0].action, `validate-${engine}`);
      assert.equal(f.calls.at(-1).env.AICHAT_MCP_BUNDLED_DIR, runtime);
      assert.equal(f.calls.at(-1).env.AICHAT_MCP_ENGINE, engine);
    });
  }
  test(`an invalid caller-selected ${engine} runtime prevents Tauri launch`, async () => {
    const f = fixture({ AICHAT_MCP_BUNDLED_DIR: path.resolve('invalid-runtime'), AICHAT_MCP_ENGINE: engine });
    f.options[engine === 'rust' ? 'validateRustRuntime' : 'validateNodeRuntime'] = () => { throw new Error(`invalid ${engine} runtime`); };
    await assert.rejects(launch(['dev'], f.options), new RegExp(`invalid ${engine} runtime`));
    assert.equal(f.calls.some(call => call.action === 'tauri' || call.action.startsWith('prepare-')), false);
  });
  test(`${engine} preparation failure prevents Tauri launch without switching engines`, async () => {
    const f = fixture({ AICHAT_MCP_ENGINE: engine });
    f.options[engine === 'rust' ? 'prepareRustRuntime' : 'prepareNodeRuntime'] = () => { throw new Error('runtime staging failed'); };
    await assert.rejects(launch(['dev'], f.options), /runtime staging failed/);
    assert.deepEqual(f.calls, []);
  });
}

test('bundled-directory override takes precedence over the generic runtime directory', async () => {
  const selected = path.resolve('preferred-runtime');
  const f = fixture({ AICHAT_MCP_BUNDLED_DIR: selected, AICHAT_MCP_RUNTIME_DIR: path.resolve('other-runtime') });
  await launch(['dev'], f.options);
  assert.equal(f.calls[0].action, 'validate-rust');
  assert.equal(f.calls.at(-1).env.AICHAT_MCP_BUNDLED_DIR, selected);
});

function rustRuntime(t, changes = {}) {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'aichat-rust-launcher-'));
  t.after(() => fs.rmSync(directory, { recursive: true, force: true }));
  const target = runtimeTarget();
  const entry = target.platform === 'windows' ? 'bin/keepwork-mcp.exe' : 'bin/keepwork-mcp';
  fs.mkdirSync(path.join(directory, 'bin'));
  fs.writeFileSync(path.join(directory, entry), '#!/bin/sh\n');
  fs.chmodSync(path.join(directory, entry), 0o755);
  const manifest = { schemaVersion: 2, id: 'keepwork-mcp', product: 'keepwork-mcp-runtime', engine: 'rust', version: '0.1.0', commit: 'a'.repeat(40), ...target, entry, ...changes };
  fs.writeFileSync(path.join(directory, 'runtime.json'), JSON.stringify(manifest));
  const f = fixture({ AICHAT_MCP_BUNDLED_DIR: directory });
  delete f.options.validateRustRuntime;
  return { directory, manifest, ...f };
}

test('default development accepts a complete caller-selected Rust manifest', async t => {
  const f = rustRuntime(t);
  await launch(['dev'], f.options);
  assert.equal(f.calls.length, 1);
  assert.equal(f.calls[0].action, 'tauri');
  assert.equal(f.calls[0].env.AICHAT_MCP_ENGINE, 'rust');
  assert.equal(f.calls[0].env.AICHAT_MCP_BUNDLED_DIR, f.directory);
});

for (const [name, changes] of [
  ['Node manifest', { schemaVersion: 1, product: 'keepwork-mcp-node-runtime', engine: 'node' }],
  ['legacy Node manifest without engine', { schemaVersion: 1, product: 'keepwork-mcp-node-runtime', engine: undefined }],
  ['unknown product', { product: 'unrelated-runtime' }],
  ['wrong platform', { platform: process.platform === 'win32' ? 'macos' : 'windows' }],
  ['wrong architecture', { arch: process.arch === 'arm64' ? 'x64' : 'arm64' }],
  ['missing source commit', { commit: undefined }],
  ['invalid source commit', { commit: 'not-a-commit' }],
  ['missing executable', { entry: 'bin/missing-runtime' }],
  ['escaping executable', { entry: '../outside-runtime' }],
]) {
  test(`default development rejects ${name} without silently starting Node`, async t => {
    const f = rustRuntime(t, changes);
    await assert.rejects(launch(['dev'], f.options));
    assert.deepEqual(f.calls, [], 'invalid overrides must not stage an alternative runtime or start Tauri');
  });
}

test('a Rust executable symlink cannot escape a caller-selected runtime', async t => {
  const f = rustRuntime(t);
  const outside = path.join(f.directory, '..', `${path.basename(f.directory)}-outside`);
  fs.writeFileSync(outside, '#!/bin/sh\n');
  fs.chmodSync(outside, 0o755);
  t.after(() => fs.rmSync(outside, { force: true }));
  fs.rmSync(path.join(f.directory, f.manifest.entry));
  try {
    fs.symlinkSync(outside, path.join(f.directory, f.manifest.entry));
  } catch (error) {
    if (error.code === 'EPERM' || error.code === 'EACCES') return t.skip('symlinks are unavailable in this environment');
    throw error;
  }
  await assert.rejects(launch(['dev'], f.options));
  assert.deepEqual(f.calls, []);
});

test('Tauri exit status and literal argument boundaries reach the caller unchanged', async () => {
  const f = fixture(); const args = ['dev', '--config', 'config with spaces/$(not-a-shell).json'];
  f.options.runTauri = async (_entry, received) => { assert.deepEqual(received, args); return 17; };
  assert.equal(await launch(args, f.options), 17);
});

for (const args of [['--verbose', 'dev'], ['-vv', 'dev'], ['dev', '--', '--help']]) {
  test(`Rust development startup remains selected with ${args.join(' ')}`, async () => {
    const f = fixture();
    await launch(args, f.options);
    assert.equal(f.calls[0].action, 'prepare-rust');
    assert.deepEqual(f.calls.at(-1).args, args);
    assert.equal(f.calls.at(-1).env.AICHAT_MCP_BUNDLED_DIR, f.rustRoot);
  });
}

function dependencyFixture(t, installStatus = '0') {
  const appRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'aichat desktop deps '));
  t.after(() => fs.rmSync(appRoot, { recursive: true, force: true }));
  fs.writeFileSync(path.join(appRoot, 'package.json'), JSON.stringify({
    dependencies: { 'markdown-it': '^14.3.3' },
    devDependencies: { '@tauri-apps/cli': '^2', vite: '^5.4.0' },
  }));
  const bin = path.join(appRoot, 'bin');
  fs.mkdirSync(bin);
  const installer = path.join(bin, 'install.cjs');
  const installLog = path.join(appRoot, 'install.jsonl');
  fs.writeFileSync(installer, `
    const fs = require('node:fs');
    fs.appendFileSync(process.env.KEEPWORK_TEST_INSTALL_LOG, JSON.stringify({ cwd: process.cwd(), args: process.argv.slice(2) }) + '\\n');
    if (process.env.KEEPWORK_TEST_INSTALL_STATUS !== '0') process.exit(Number(process.env.KEEPWORK_TEST_INSTALL_STATUS));
    fs.mkdirSync('node_modules/@tauri-apps/cli', { recursive: true });
    fs.writeFileSync('node_modules/@tauri-apps/cli/package.json', '{"bin":{"tauri":"tauri.cjs"}}');
    fs.writeFileSync('node_modules/@tauri-apps/cli/tauri.cjs', '');
    fs.mkdirSync('node_modules/vite', { recursive: true });
    fs.writeFileSync('node_modules/vite/package.json', '{}');
    fs.mkdirSync('node_modules/markdown-it', { recursive: true });
    fs.writeFileSync('node_modules/markdown-it/package.json', '{}');
  `);
  const windows = process.platform === 'win32';
  fs.writeFileSync(path.join(bin, windows ? 'pnpm.cmd' : 'pnpm'), windows
    ? '@echo off\r\n"%KEEPWORK_TEST_NODE%" "%KEEPWORK_TEST_INSTALLER%" %*\r\n'
    : '#!/bin/sh\nexec "$KEEPWORK_TEST_NODE" "$KEEPWORK_TEST_INSTALLER" "$@"\n', { mode: 0o755 });
  const pathKey = Object.keys(process.env).find(key => key.toUpperCase() === 'PATH') || 'PATH';
  const f = fixture({
    ...process.env,
    [pathKey]: bin + path.delimiter + (process.env[pathKey] || ''),
    KEEPWORK_TEST_NODE: process.execPath,
    KEEPWORK_TEST_INSTALLER: installer,
    KEEPWORK_TEST_INSTALL_LOG: installLog,
    KEEPWORK_TEST_INSTALL_STATUS: installStatus,
  });
  f.options.appRoot = appRoot;
  delete f.options.env.AICHAT_MCP_BUNDLED_DIR;
  delete f.options.env.AICHAT_MCP_RUNTIME_DIR;
  delete f.options.env.AICHAT_MCP_ENGINE;
  delete f.options.prepareDesktopDependencies;
  const entry = path.join(appRoot, 'node_modules', '@tauri-apps', 'cli', 'tauri.cjs');
  const vite = path.join(appRoot, 'node_modules', 'vite', 'package.json');
  const markdown = path.join(appRoot, 'node_modules', 'markdown-it', 'package.json');
  return { ...f, appRoot, entry, vite, markdown, installLog };
}

test('development installs missing app dependencies before preparing Rust and reuses them on restart', async t => {
  const f = dependencyFixture(t);
  const args = ['dev', '--no-watch'];
  const expectedInstall = { cwd: fs.realpathSync(f.appRoot), args: ['install', '--frozen-lockfile', '--prod=false'] };
  const readInstalls = () => fs.readFileSync(f.installLog, 'utf8').trim().split('\n').map(line => JSON.parse(line));
  f.options.prepareRustRuntime = () => {
    assert.ok(fs.existsSync(f.entry) && fs.existsSync(f.vite) && fs.existsSync(f.markdown));
    f.calls.push('rust');
    return f.rustRoot;
  };
  f.options.runTauri = (entry, received, env, cwd) => {
    assert.equal(entry, f.entry);
    assert.deepEqual(received, args);
    assert.equal(env.AICHAT_MCP_ENGINE, 'rust');
    assert.equal(cwd, f.appRoot);
    f.calls.push('tauri');
    return 0;
  };

  assert.equal(await launch(args, f.options), 0);
  assert.deepEqual(readInstalls(), [expectedInstall]);
  assert.equal(await launch(args, f.options), 0);
  assert.deepEqual(readInstalls(), [expectedInstall]);

  fs.unlinkSync(f.vite);
  assert.equal(await launch(args, f.options), 0);
  assert.deepEqual(readInstalls(), [expectedInstall, expectedInstall]);

  fs.unlinkSync(f.markdown);
  assert.equal(await launch(args, f.options), 0);
  assert.deepEqual(readInstalls(), [expectedInstall, expectedInstall, expectedInstall]);
  assert.deepEqual(f.calls, ['rust', 'tauri', 'rust', 'tauri', 'rust', 'tauri', 'rust', 'tauri']);
});

test('a dependency install failure reports the remedy before preparing the runtime', async t => {
  const f = dependencyFixture(t, '19');
  await assert.rejects(launch(['dev'], f.options), /Desktop dependency installation failed:.*pnpm install --frozen-lockfile --prod=false/);
  assert.ok(fs.existsSync(f.installLog));
  assert.deepEqual(f.calls, []);
});

test('informational Tauri commands report missing dependencies without installing them', async t => {
  const f = dependencyFixture(t);
  await assert.rejects(launch(['dev', '--help'], f.options), /Missing the desktop Tauri CLI/);
  assert.equal(fs.existsSync(f.installLog), false);
  assert.deepEqual(f.calls, []);
});

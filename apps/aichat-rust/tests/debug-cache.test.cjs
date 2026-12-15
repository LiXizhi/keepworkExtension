const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { checkCache } = require('../scripts/debug-cache.cjs');

function fixture(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'aichat-cache-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const target = path.join(root, 'target');
  const outputs = path.join(target, 'debug/build/aichat-rust/1234/out');
  fs.mkdirSync(outputs, { recursive: true });
  fs.writeFileSync(path.join(outputs, 'app.rlib'), '1234');
  const meta = { workspace_root: root, target_directory: target, build_directory: target,
    packages: [{ name: 'aichat-rust' }] };
  const calls = [];
  const options = { root, budget: 4, env: {}, cargo(command, args, opts) {
    assert.equal(command, 'cargo');
    assert.equal(opts.cwd, root);
    calls.push(args);
    return JSON.stringify(meta);
  } };
  return { target, outputs, meta, options, calls };
}

test('only AIChat dev output counts, and Cargo cleans only this dev package at the threshold', t => {
  const { options, target, calls } = fixture(t);
  for (const dir of ['release', 'dev-mcp-runtime', 'debug/build/other']) {
    fs.mkdirSync(path.join(target, dir), { recursive: true });
    fs.writeFileSync(path.join(target, dir, 'preserve'), '12345678');
  }
  checkCache({ ...options, budget: 5 });
  assert.deepEqual(calls, []);
  checkCache(options);
  assert.deepEqual(calls, [
    ['metadata', '--frozen', '--format-version', '1', '--no-deps'],
    ['clean', '--frozen', '--profile', 'dev', '--package', 'aichat-rust', '--target-dir', target],
  ]);
});

test('a version change refreshes only the requested profile, same-version builds stay warm', t => {
  const { options, outputs, meta, calls, target } = fixture(t);
  options.budget = 4096;
  meta.packages[0].version = '0.2.590';
  const record = (dir, v) => {
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(path.join(dir, 'aichat_rust_lib-0123.d'), '# env-dep:CARGO_PKG_VERSION=' + v + '\r\n');
  };
  record(outputs, '0.2.590');
  checkCache(options);
  assert.deepEqual(calls.map(args => args[0]), ['metadata']);
  record(path.join(outputs, '../../1235/out'), '0.2.589');
  checkCache(options);
  assert.deepEqual(calls.at(-1).slice(0, 6), ['clean', '--frozen', '--profile', 'dev', '--package', 'aichat-rust']);
  const triple = 'x86_64-pc-windows-msvc';
  record(path.join(target, triple, 'release/build/aichat-rust/1234/out'), '0.2.589');
  checkCache({ ...options, release: true, triple });
  assert.deepEqual(calls.at(-1), ['clean', '--frozen', '--profile', 'release', '--package', 'aichat-rust',
    '--target-dir', target, '--target', triple]);
  assert.throws(() => checkCache({ ...options, triple: '../elsewhere' }), /Invalid build target/);
});

test('opt-out, shared targets, and redirects never issue a clean', t => {
  const { options, meta, calls } = fixture(t);
  for (const env of [{ AICHAT_KEEP_DEBUG_CACHE: '1' }, { CARGO_TARGET_DIR: 'shared' },
    { CARGO_BUILD_BUILD_DIR: 'external' }]) checkCache({ ...options, env });
  assert.deepEqual(calls, []);
  for (const field of ['target_directory', 'workspace_root', 'build_directory']) {
    const saved = meta[field];
    meta[field] = 'external';
    checkCache(options);
    meta[field] = saved;
  }
  meta.packages.push({ name: 'other' });
  checkCache(options);
  assert.deepEqual(calls.map(args => args[0]), Array(4).fill('metadata'));
});

test('a link inside the output tree prevents cleaning', t => {
  const { options, outputs, target, calls } = fixture(t);
  fs.mkdirSync(path.join(target, 'release'));
  fs.symlinkSync(path.join(target, 'release'), path.join(outputs, 'link'), 'junction');
  assert.throws(() => checkCache(options), /Linked cache entry/);
  assert.deepEqual(calls, []);
});

test('a redirected incremental cache prevents cleaning', t => {
  const { options, target, calls } = fixture(t);
  fs.mkdirSync(path.join(target, 'release'));
  fs.symlinkSync(path.join(target, 'release'), path.join(target, 'debug/incremental'), 'junction');
  assert.throws(() => checkCache(options), /redirected incremental cache/);
  assert.deepEqual(calls, []);
});

test('Universal builds refresh stale Mac slices independently and keep debug outputs', t => {
  const { maintainMacReleaseCache } = require('../../../.github/skills/rust-release/scripts/build-macos.cjs');
  const { options, target, meta, calls, outputs } = fixture(t);
  meta.packages[0].version = '0.2.615';
  const triples = ['aarch64-apple-darwin', 'x86_64-apple-darwin'];
  for (const triple of triples) {
    const dir = path.join(target, triple, 'release/build/aichat-rust/1234/out');
    fs.mkdirSync(dir, { recursive: true });
    const version = triple === triples[0] ? '0.2.615' : '0.2.543';
    fs.writeFileSync(path.join(dir, 'aichat_rust_lib.d'), '# env-dep:CARGO_PKG_VERSION=' + version);
  }
  maintainMacReleaseCache({ ...options, budget: Infinity });
  assert.equal(calls.filter(args => args[0] === 'metadata').length, 2);
  assert.deepEqual(calls.filter(args => args[0] === 'clean'), [
    ['clean', '--frozen', '--profile', 'release', '--package', 'aichat-rust', '--target-dir', target, '--target', triples[1]],
  ]);
  assert.ok(fs.existsSync(outputs));
});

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

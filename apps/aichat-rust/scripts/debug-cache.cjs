// Only count AIChat's regenerable outputs in Cargo 1.100's build layout.
// Cargo owns the clean operation, including its build locks and fingerprints.
const fs = require('node:fs');
const path = require('node:path');
const { execFileSync } = require('node:child_process');

const GiB = 1024 ** 3;

// The library already embeds env!("CARGO_PKG_VERSION"). Cargo records that
// value in its dep-info, even after a rebuild by an existing Tauri watcher.
function bytes(directory, versions) {
  let size = 0;
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    const file = path.join(directory, entry.name);
    if (entry.isSymbolicLink()) throw new Error('Linked cache entry: ' + file);
    if (entry.isDirectory()) size += bytes(file, versions);
    if (entry.isFile()) {
      size += fs.lstatSync(file).size;
      if (versions && /^aichat_rust_lib(?:-[a-f0-9]+)?\.d$/.test(entry.name)) {
        const version = fs.readFileSync(file, 'utf8').match(/^# env-dep:CARGO_PKG_VERSION=(\S+)$/m);
        if (version) versions.add(version[1]);
      }
    }
  }
  return size;
}

function checkCache({
  root = path.resolve(__dirname, '../src-tauri'),
  release = false,
  triple = '',
  budget = release ? Infinity : 12 * GiB,
  env = process.env,
  cargo = execFileSync,
} = {}) {
  if (env.AICHAT_KEEP_DEBUG_CACHE === '1' || env.CARGO_TARGET_DIR || env.CARGO_BUILD_BUILD_DIR) return;
  const target = path.join(root, 'target');
  if (triple && !/^[a-z0-9_]+-(?:pc-windows-msvc|apple-darwin|unknown-linux-gnu)$/.test(triple)) {
    throw new Error('Invalid build target');
  }
  const configuration = release ? 'release' : 'debug';
  const profile = path.join(target, triple, configuration);
  const outputs = path.join(profile, 'build', 'aichat-rust');
  if (!fs.existsSync(outputs)) return;
  if (fs.realpathSync(outputs) !== path.join(fs.realpathSync(root), 'target', triple, configuration, 'build', 'aichat-rust')) {
    throw new Error('Refusing to clean a redirected build directory');
  }
  const versions = new Set();
  let size = bytes(outputs, versions);
  const incremental = path.join(profile, 'incremental');
  if (fs.lstatSync(incremental, { throwIfNoEntry: false })?.isSymbolicLink()) {
    throw new Error('Refusing to clean a redirected incremental cache');
  }

  if (!release && fs.existsSync(incremental)) {
    for (const item of fs.readdirSync(incremental, { withFileTypes: true })) {
      if (!/^(aichat_rust_lib|Keepwork|build_script_build|[a-z_]+_smoke)-[a-z0-9]+$/.test(item.name)) continue;
      if (item.isSymbolicLink()) throw new Error('Linked cache entry: ' + item.name);
      if (item.isDirectory()) size += bytes(path.join(incremental, item.name));
    }
  }
  if (size < budget && !versions.size) return;

  // A .cargo/config.toml may redirect builds to a shared target directory.
  const options = { cwd: root, env, encoding: 'utf8' };
  const meta = JSON.parse(cargo('cargo', ['metadata', '--frozen', '--format-version', '1', '--no-deps'], options));
  if (meta.workspace_root !== root || meta.target_directory !== target ||
      meta.build_directory !== target || meta.packages.length !== 1 ||
      meta.packages[0].name !== 'aichat-rust') return;
  const version = meta.packages[0].version;
  const stale = version && [...versions].some(v => v !== version);
  if (size < budget && !stale) return;
  console.log('[aichat-rust] Refreshing ' + configuration + ' package cache (' +
    (stale ? 'package version changed to ' + version : 'size limit') + ').');
  cargo('cargo', ['clean', '--frozen', '--profile', release ? 'release' : 'dev',
    '--package', 'aichat-rust', '--target-dir', target, ...(triple ? ['--target', triple] : [])],
    { ...options, stdio: 'inherit' });
}

function maintainDebugCache(options) {
  try {
    checkCache(options);
  } catch (error) {
    // Another build or a running debug executable can hold these files open.
    console.warn('[aichat-rust] Cache maintenance skipped:', error.message);
  }
}

if (require.main === module) {
  if (process.argv[2] === '--release') {
    const target = process.argv[3] || '';
    const triples = target === 'universal-apple-darwin'
      ? ['aarch64-apple-darwin', 'x86_64-apple-darwin'] : [target];
    for (const triple of triples) maintainDebugCache({ release: true, triple });
  } else maintainDebugCache();
}
module.exports = { checkCache, maintainDebugCache };

// Only count AIChat's regenerable outputs in Cargo 1.100's build layout.
// Cargo owns the clean operation, including its build locks and fingerprints.
const fs = require('node:fs');
const path = require('node:path');
const { execFileSync } = require('node:child_process');

const GiB = 1024 ** 3;

function bytes(directory) {
  let size = 0;
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    const file = path.join(directory, entry.name);
    if (entry.isSymbolicLink()) throw new Error('Linked cache entry: ' + file);
    if (entry.isDirectory()) size += bytes(file);
    if (entry.isFile()) size += fs.lstatSync(file).size;
  }
  return size;
}

function checkCache({
  root = path.resolve(__dirname, '../src-tauri'),
  budget = 12 * GiB,
  env = process.env,
  cargo = execFileSync,
} = {}) {
  if (env.AICHAT_KEEP_DEBUG_CACHE === '1' || env.CARGO_TARGET_DIR || env.CARGO_BUILD_BUILD_DIR) return;
  const target = path.join(root, 'target');
  const outputs = path.join(target, 'debug', 'build', 'aichat-rust');
  if (!fs.existsSync(outputs)) return;
  if (fs.realpathSync(outputs) !== path.join(fs.realpathSync(root), 'target', 'debug', 'build', 'aichat-rust')) {
    throw new Error('Refusing to clean a redirected build directory');
  }
  const size = bytes(outputs);
  if (size < budget) return;
  const incremental = path.join(target, 'debug', 'incremental');
  if (fs.lstatSync(incremental, { throwIfNoEntry: false })?.isSymbolicLink()) {
    throw new Error('Refusing to clean a redirected incremental cache');
  }

  // A .cargo/config.toml may redirect builds to a shared target directory.
  const options = { cwd: root, env, encoding: 'utf8' };
  const meta = JSON.parse(cargo('cargo', ['metadata', '--frozen', '--format-version', '1', '--no-deps'], options));
  if (meta.workspace_root !== root || meta.target_directory !== target ||
      meta.build_directory !== target || meta.packages.length !== 1 ||
      meta.packages[0].name !== 'aichat-rust') return;
  console.log('[aichat-rust] Debug output reached ' + (size / GiB).toFixed(1) + ' GiB. Cleaning this package’s dev artifacts.');
  cargo('cargo', ['clean', '--frozen', '--profile', 'dev', '--package', 'aichat-rust', '--target-dir', target],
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

if (require.main === module) maintainDebugCache();
module.exports = { checkCache, maintainDebugCache };

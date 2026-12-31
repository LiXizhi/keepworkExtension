// Shared build-time identity checks. No application imports another application.
const fs = require('node:fs');
const path = require('node:path');
const crypto = require('node:crypto');
const windowsOcrDirectory = 'wechat-ocr';
const windowsOcrFiles = {
  'ch_PP-OCRv4_rec_winml.onnx': '81f1d266b266b64f31462a62a975f611fa1d1c9332c24344f8e50cfe39cef188',
  'LICENSE.txt': '3840c5c0c61c294264d2dd77b8777be6ddd90121ef4e0e64abcd22edea581d6e',
  'NOTICE.txt': '04e5820f86fc94831d6512567524d2a6f44d113b3b818161da96f428791c4b00',
};

function readWindowsOcrFiles(read) {
  return Object.entries(windowsOcrFiles).map(([name, expected]) => {
    const bytes = read(name);
    if (!bytes || crypto.createHash('sha256').update(bytes).digest('hex') !== expected) {
      throw new Error('Missing or invalid Windows WeChat OCR asset: ' + name);
    }
    return [name, bytes];
  });
}

function stageWindowsOcr(binaryDirectory, rustRoot = path.resolve(__dirname, '../../apps/mcp-rust')) {
  const source = path.join(rustRoot, 'crates/keepwork-mcp/src/personas/ocr');
  const files = readWindowsOcrFiles(name => {
    const bytes = fs.readFileSync(path.join(source, name));
    // Windows Git checkouts may use CRLF. Publish canonical license text bytes.
    return name.endsWith('.txt') ? Buffer.from(bytes.toString('utf8').replace(/\r\n/g, '\n')) : bytes;
  });
  const output = path.join(binaryDirectory, windowsOcrDirectory);
  fs.mkdirSync(output, { recursive: true });
  for (const [name, bytes] of files) fs.writeFileSync(path.join(output, name), bytes);
}

function verifyWindowsOcr(read) {
  readWindowsOcrFiles(name => read(`bin/${windowsOcrDirectory}/${name}`));
}

function sourceFingerprint(root) {
  const crate = path.join(root, 'crates/keepwork-mcp');
  const entries = [];
  const walk = directory => {
    for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
      const file = path.join(directory, entry.name);
      if (entry.isDirectory()) walk(file);
      else if (entry.isFile() && /\.(rs|m|ps1|onnx|txt)$/.test(entry.name)) {
        entries.push(['crate/' + path.relative(crate, file).split(path.sep).join('/'), file]);
      }
    }
  };
  walk(path.join(crate, 'src'));
  for (const name of ['Cargo.toml', 'build.rs']) entries.push(['crate/' + name, path.join(crate, name)]);
  for (const name of ['Cargo.toml', 'Cargo.lock']) entries.push(['workspace/' + name, path.join(root, name)]);
  for (const relative of ['src/mcp/dashboardCli.ts', 'src/core/wechatWindowScript.ts', 'src/core/wechatWindowSend.ts', 'src/core/wechatWindowNative.ts', 'src/core/wechatWindowDirectory.ts', 'src/core/wechatWindowHistory.ts']) {
    entries.push(['shared/' + relative, path.resolve(root, '../..', relative)]);
  }
  const hash = crypto.createHash('sha256');
  for (const [name, file] of entries.sort((a, b) => a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0)) {
    const content = fs.readFileSync(file);
    hash.update(name); hash.update(Buffer.from([0]));
    hash.update(String(content.length)); hash.update(Buffer.from([0])); hash.update(content);
  }
  return hash.digest('hex');
}

function buildTimestamp(info) {
  // Old binaries never embedded a timestamp. Missing is unknown, not the
  // packaging clock, file mtime, Git commit time or process startup time.
  if (info.builtAtUnix === undefined) return undefined;
  if (!Number.isSafeInteger(info.builtAtUnix) || info.builtAtUnix < 0 || info.builtAtUnix > 253402300799) {
    throw new Error('Invalid compiled Rust build timestamp');
  }
  if (!['compile-clock', 'source-date-epoch'].includes(info.builtAtSource)) {
    throw new Error('Invalid compiled Rust build timestamp source');
  }
  return new Date(info.builtAtUnix * 1000).toISOString().replace('.000Z', 'Z');
}

function readBuildInfo(binary) {
  const content = fs.readFileSync(binary);
  const start = content.indexOf(Buffer.from('{"marker":"keepwork-mcp-build-v1",'));
  const ending = Buffer.from('"endMarker":"keepwork-mcp-build-end"}');
  const end = start < 0 ? -1 : content.indexOf(ending, start);
  if (start < 0 || end < 0 || end - start > 16384) throw new Error('Rust binary has no valid embedded build identity');
  const info = JSON.parse(content.subarray(start, end + ending.length).toString('utf8'));
  const builtAt = buildTimestamp(info);
  if (builtAt !== undefined) info.builtAt = builtAt;
  else delete info.builtAt;
  return info;
}

function validateBinary(binary, target, expected) {
  try {
    const info = readBuildInfo(binary);
    if (info.product !== 'keepwork-mcp-runtime' || info.engine !== 'rust' || info.target !== target.triple) throw new Error('Rust binary product or target mismatch');
    for (const key of ['version', 'commit', 'sourceHash']) {
      if (info[key] !== expected[key]) throw new Error('Rust binary ' + key + ' is stale or mismatched');
    }
    for (const capability of ['agentSessionApi', 'agentInventoryApi', 'agentContextApi', 'agentModeApi']) {
      if (info.capabilities?.[capability] !== 'v1') throw new Error('Rust binary is missing capability ' + capability);
    }
    return info;
  } catch (error) {
    throw new Error(error.message + '. Rebuild with: cargo build --release --manifest-path apps/mcp-rust/Cargo.toml --target ' + target.triple);
  }
}

module.exports = { sourceFingerprint, readBuildInfo, validateBinary, buildTimestamp, stageWindowsOcr, verifyWindowsOcr };

#!/usr/bin/env node
'use strict';

/**
 * Transcodes AI Chibi core 7-pose animations (ainiang) and 6-second work scenes
 * into compact content-addressed Animated WebP files + signed manifest.v2.json.
 *
 * Usage:
 *   node scripts/prepare-cloud-pet-animations.cjs --core-only --out .tmp/cloud-pet-cdn
 *   node scripts/prepare-cloud-pet-animations.cjs --all --fps 8 --out .tmp/cloud-pet-cdn
 *   node scripts/prepare-cloud-pet-animations.cjs --roles gpt,claude --actions coding,debugging --sign-key key.pem
 */

const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const zlib = require('node:zlib');
const crypto = require('node:crypto');
const { execFileSync } = require('node:child_process');

const REPO_ROOT = path.resolve(__dirname, '..');
const DEFAULT_ASSETS_ROOT = path.join(REPO_ROOT, 'apps/aichat-rust/assets');
const DEFAULT_OUT_DIR = path.join(REPO_ROOT, '.tmp/cloud-pet-anim-v2');
const LEGACY_MANIFEST_PATH = path.join(__dirname, 'pet-scene-cloud.json');
const CATALOG_PATH = path.join(DEFAULT_ASSETS_ROOT, 'work-catalog.json');

const CORE_POSES = ['idle', 'listening', 'thinking', 'speaking', 'happy', 'sleeping', 'error'];

const ROLE_NAMES = {
  claude: '圣女果 · Claude',
  gpt: '小龙女 · GPT',
  gemini: '哈基米 · Gemini',
  grok: '大小姐 · Grok',
  qwen: '千金金 · Qwen',
  kimi: '小狐狸 · Kimi',
  glm: '嘎拉吗 · GLM',
  minimax: '小田螺 · MiniMax',
  deepseek: '大肥鱼 · DeepSeek',
};

const ROLE_HOT_ACTIONS = {
  claude: ['coding', 'writing', 'editing', 'review', 'debugging', 'research', 'testing', 'copywriting'],
  gpt: ['coding', 'debugging', 'research', 'writing', 'testing', 'review', 'architecture', 'planning'],
  gemini: ['design', 'interface-prototype', 'coding', 'painting', 'research', 'slides', 'infographic', 'video'],
  grok: ['research', 'analysis', 'coding', 'debugging', 'math', 'fact-checking', 'writing', 'testing'],
  qwen: ['coding', 'spreadsheet', 'analysis', 'writing', 'copywriting', 'planning', 'design', 'localization'],
  kimi: ['research', 'summarizing', 'writing', 'reading-bibliography', 'citation', 'editing', 'translation', 'coding'],
  glm: ['mind-mapping', 'architecture', 'research', 'coding', 'analysis', 'planning', 'database-query', 'writing'],
  minimax: ['composing', 'audio-mixing', 'video', 'scriptwriting', 'storyboard', 'coding', 'writing', 'design'],
  deepseek: ['coding', 'debugging', 'math', 'analysis', 'profiling', 'testing', 'architecture', 'optimization-frontier'],
};

const CRC_TABLE = (() => {
  const t = new Uint32Array(256);
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) {
      c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1);
    }
    t[n] = c >>> 0;
  }
  return t;
})();

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i += 1) {
    c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  }
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const typeBuf = Buffer.from(type, 'ascii');
  const len = Buffer.allocUnsafe(4);
  len.writeUInt32BE(data.length, 0);
  const body = Buffer.concat([typeBuf, data]);
  const crc = Buffer.allocUnsafe(4);
  crc.writeUInt32BE(crc32(body), 0);
  return Buffer.concat([len, body, crc]);
}

/** Fast minimal RGBA PNG encoder for temporary frames piped to img2webp. */
function encodeRgbaPng(rgba, width, height) {
  const stride = width * 4;
  const raw = Buffer.allocUnsafe((stride + 1) * height);
  for (let y = 0; y < height; y += 1) {
    raw[y * (stride + 1)] = 0; // filter type 0 (None)
    rgba.copy(raw, y * (stride + 1) + 1, y * stride, (y + 1) * stride);
  }
  const ihdr = Buffer.allocUnsafe(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  const compressed = zlib.deflateSync(raw, { level: 1 });
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    pngChunk('IHDR', ihdr),
    pngChunk('IDAT', compressed),
    pngChunk('IEND', Buffer.alloc(0)),
  ]);
}

function sha256Hex(buffer) {
  return crypto.createHash('sha256').update(buffer).digest('hex');
}

function canonicalJson(value) {
  if (value === null || typeof value !== 'object') {
    return JSON.stringify(value);
  }
  if (Array.isArray(value)) {
    return '[' + value.map(canonicalJson).join(',') + ']';
  }
  const keys = Object.keys(value).sort();
  return '{' + keys.map((k) => JSON.stringify(k) + ':' + canonicalJson(value[k])).join(',') + '}';
}

function inspectWebpHeader(buf) {
  if (!Buffer.isBuffer(buf) || buf.length < 30) {
    return { valid: false, animated: false, width: 0, height: 0 };
  }
  if (buf.toString('ascii', 0, 4) !== 'RIFF' || buf.toString('ascii', 8, 12) !== 'WEBP') {
    return { valid: false, animated: false, width: 0, height: 0 };
  }
  const chunk = buf.toString('ascii', 12, 16);
  if (chunk === 'VP8X') {
    const flags = buf[20];
    const animated = (flags & 0x02) !== 0;
    const width = buf.readUIntLE(24, 3) + 1;
    const height = buf.readUIntLE(27, 3) + 1;
    return { valid: true, animated, width, height };
  }
  return { valid: true, animated: false, width: 0, height: 0 };
}

function decodeRgbaScaled(inputPath, width, height) {
  const expected = width * height * 4;
  const out = execFileSync(
    'ffmpeg',
    [
      '-v', 'error',
      '-i', inputPath,
      '-vf', `scale=${width}:${height}:flags=lanczos`,
      '-f', 'rawvideo',
      '-pix_fmt', 'rgba',
      'pipe:1',
    ],
    { maxBuffer: expected + 1024 * 1024 },
  );
  if (out.length !== expected) {
    throw new Error(`Unexpected RGBA byte length for ${inputPath}: got ${out.length}, expected ${expected}`);
  }
  return out;
}

function extractTileRgba(sheetRgba, sheetW, tileX, tileY, tileW, tileH, outSize) {
  const dst = Buffer.alloc(outSize * outSize * 4); // zero-initialized transparent
  const offsetX = Math.floor((outSize - tileW) / 2);
  const offsetY = Math.floor((outSize - tileH) / 2);
  for (let row = 0; row < tileH; row += 1) {
    const srcStart = ((tileY + row) * sheetW + tileX) * 4;
    const dstStart = ((offsetY + row) * outSize + offsetX) * 4;
    sheetRgba.copy(dst, dstStart, srcStart, srcStart + tileW * 4);
  }
  return dst;
}

/**
 * Transcodes a spritesheet (ainiang pose or 12x8 work scene) into Animated WebP.
 */
function transcodeSpriteToAnimatedWebp({
  sourcePath,
  columns,
  rows,
  frameCount,
  srcCellWidth,
  srcCellHeight,
  targetSize,
  frameStep = 1,
  frameDurationsMs,
  quality = 80,
  method = 4,
  outputPath,
}) {
  const scale = Math.min(targetSize / srcCellWidth, targetSize / srcCellHeight);
  const scaledCellW = Math.max(1, Math.round(srcCellWidth * scale));
  const scaledCellH = Math.max(1, Math.round(srcCellHeight * scale));
  const sheetW = scaledCellW * columns;
  const sheetH = scaledCellH * rows;

  const rgba = decodeRgbaScaled(sourcePath, sheetW, sheetH);
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-anim-'));
  try {
    const args = ['-loop', '0', '-min_size', '-lossy', '-q', String(quality), '-m', String(method)];
    let emitted = 0;
    for (let idx = 0; idx < frameCount; idx += frameStep) {
      const col = idx % columns;
      const row = Math.floor(idx / columns);
      const tile = extractTileRgba(rgba, sheetW, col * scaledCellW, row * scaledCellH, scaledCellW, scaledCellH, targetSize);
      const pngPath = path.join(tmpDir, `f${String(emitted).padStart(3, '0')}.png`);
      fs.writeFileSync(pngPath, encodeRgbaPng(tile, targetSize, targetSize));
      const dur = typeof frameDurationsMs === 'function' ? frameDurationsMs(emitted) : frameDurationsMs;
      args.push('-d', String(dur), pngPath);
      emitted += 1;
    }
    const tmpOut = path.join(tmpDir, 'out.webp');
    args.push('-o', tmpOut);
    execFileSync('img2webp', args, { stdio: 'pipe' });

    const bytes = fs.readFileSync(tmpOut);
    const info = inspectWebpHeader(bytes);
    if (!info.valid || !info.animated || info.width !== targetSize || info.height !== targetSize) {
      throw new Error(`Generated WebP failed validation for ${sourcePath}: ${JSON.stringify(info)}`);
    }
    const hash = sha256Hex(bytes);
    if (outputPath) {
      fs.mkdirSync(path.dirname(outputPath), { recursive: true });
      const staged = `${outputPath}.${crypto.randomUUID()}.tmp`;
      fs.writeFileSync(staged, bytes);
      fs.renameSync(staged, outputPath);
    }
    return {
      bytes,
      size: bytes.length,
      sha256: hash,
      width: info.width,
      height: info.height,
      frames: emitted,
    };
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

function transcodeCorePose(assetsRoot, roleId, poseName, options = {}) {
  const targetSize = options.poseSize || 160;
  const quality = options.poseQuality || 80;
  const method = options.method || 4;
  const roleDir = path.join(assetsRoot, 'ainiang', roleId);
  const manifestPath = path.join(roleDir, 'manifest.json');
  const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
  const pose = manifest.poses && manifest.poses[poseName];
  if (!pose || !pose.file || !pose.file.path) {
    throw new Error(`Missing pose ${roleId}/${poseName}`);
  }
  const sourcePath = path.join(roleDir, pose.file.path);
  const frameCount = Number(pose.frameCount || 16);
  const frameDurationMs = Number(pose.frameDurationMs || 250);
  const columns = Number(pose.columns || frameCount);
  const rows = Math.ceil(frameCount / columns);
  const srcCellWidth = Number(manifest.width || 192);
  const srcCellHeight = Number(manifest.height || 192);

  const res = transcodeSpriteToAnimatedWebp({
    sourcePath,
    columns,
    rows,
    frameCount,
    srcCellWidth,
    srcCellHeight,
    targetSize,
    frameStep: 1,
    frameDurationsMs: frameDurationMs,
    quality,
    method,
    outputPath: options.outputPath,
  });
  return {
    ...res,
    durationMs: res.frames * frameDurationMs,
    format: 'webp_anim',
    tier: 'core',
  };
}

function transcodeWorkScene(assetsRoot, roleId, actionId, options = {}) {
  const targetSize = options.sceneSize || 128;
  const fps = options.fps === 16 ? 16 : 8;
  const frameStep = fps === 16 ? 1 : 2;
  const quality = options.sceneQuality || 78;
  const method = options.method || 4;
  const sourcePath = path.join(assetsRoot, 'work-scenes', roleId, `${actionId}.webp`);
  if (!fs.existsSync(sourcePath)) {
    throw new Error(`Missing work scene ${roleId}/${actionId}`);
  }
  const res = transcodeSpriteToAnimatedWebp({
    sourcePath,
    columns: 12,
    rows: 8,
    frameCount: 96,
    srcCellWidth: 256,
    srcCellHeight: 256,
    targetSize,
    frameStep,
    frameDurationsMs: fps === 16 ? ((i) => (i % 2 === 0 ? 62 : 63)) : 125,
    quality,
    method,
    outputPath: options.outputPath,
  });
  return {
    ...res,
    durationMs: 6000,
    format: 'webp_anim',
    tier: (ROLE_HOT_ACTIONS[roleId] || []).includes(actionId) ? 'hot' : 'on_demand',
  };
}

function generateSigningKeyPair() {
  const { publicKey, privateKey } = crypto.generateKeyPairSync('ec', { namedCurve: 'prime256v1' });
  return {
    publicKeyPem: publicKey.export({ type: 'spki', format: 'pem' }),
    publicKeySpkiBase64: publicKey.export({ type: 'spki', format: 'der' }).toString('base64'),
    privateKeyPem: privateKey.export({ type: 'pkcs8', format: 'pem' }),
  };
}

function signManifestV2(manifestObj, privateKeyPem, keyId = 'kp-pet-v2') {
  const payloadJson = canonicalJson(manifestObj);
  const signature = crypto
    .sign('sha256', Buffer.from(payloadJson, 'utf8'), privateKeyPem)
    .toString('base64');
  return {
    schemaVersion: 2,
    signatureAlg: 'ecdsa-p256-sha256',
    keyId,
    payloadJson,
    signature,
  };
}

function verifySignedManifestV2(envelope, publicKeyPemOrSpkiBase64) {
  if (!envelope || typeof envelope !== 'object') return null;
  if (envelope.signatureAlg !== 'ecdsa-p256-sha256') return null;
  if (typeof envelope.payloadJson !== 'string' || typeof envelope.signature !== 'string') return null;
  let keyObj;
  if (publicKeyPemOrSpkiBase64.includes('BEGIN PUBLIC KEY')) {
    keyObj = crypto.createPublicKey(publicKeyPemOrSpkiBase64);
  } else {
    keyObj = crypto.createPublicKey({
      key: Buffer.from(publicKeyPemOrSpkiBase64, 'base64'),
      format: 'der',
      type: 'spki',
    });
  }
  const ok = crypto.verify(
    'sha256',
    Buffer.from(envelope.payloadJson, 'utf8'),
    keyObj,
    Buffer.from(envelope.signature, 'base64'),
  );
  if (!ok) return null;
  return JSON.parse(envelope.payloadJson);
}

function buildBaselineManifestV2({
  legacyManifest,
  catalog,
  baseUrls = [],
  fallbackBaseUrls = [],
  version = '2026.12.09.1',
} = {}) {
  const cat = catalog || JSON.parse(fs.readFileSync(CATALOG_PATH, 'utf8'));
  const legacy = legacyManifest || JSON.parse(fs.readFileSync(LEGACY_MANIFEST_PATH, 'utf8'));
  const roles = {};
  const scenes = {};

  for (const [roleId, roleData] of Object.entries(cat.roles)) {
    const specificTop = (roleData.actions || []).slice(0, 2).map((a) => a.id);
    const hot = Array.from(new Set([...(ROLE_HOT_ACTIONS[roleId] || []), ...specificTop])).slice(0, 10);
    roles[roleId] = {
      name: ROLE_NAMES[roleId] || roleId,
      hotActions: hot,
      poses: {},
    };
    const allActions = [...cat.base, ...cat.common, ...roleData.actions];
    for (const action of allActions) {
      const key = `${roleId}/${action.id}`;
      const item = legacy[key];
      if (!item) continue;
      scenes[key] = {
        sha256: item.sha256,
        format: 'webp_atlas',
        width: 128,
        height: 128,
        frames: 96,
        durationMs: 6000,
        tier: hot.includes(action.id) ? 'hot' : 'on_demand',
        legacySha256: item.sha256,
        legacyUrl: item.url,
      };
    }
  }

  return {
    schemaVersion: 2,
    version,
    generatedAt: new Date().toISOString(),
    baseUrls,
    fallbackBaseUrls,
    roles,
    scenes,
  };
}

function writeContentAddressed(outDir, hash, bytes) {
  const filePath = path.join(outDir, 'sha256', hash.slice(0, 2), `${hash}.webp`);
  if (!fs.existsSync(filePath)) {
    fs.mkdirSync(path.dirname(filePath), { recursive: true });
    const staged = `${filePath}.${crypto.randomUUID()}.tmp`;
    fs.writeFileSync(staged, bytes);
    fs.renameSync(staged, filePath);
  }
  return filePath;
}

function parseCli(argv) {
  const opts = {
    outDir: DEFAULT_OUT_DIR,
    assetsRoot: DEFAULT_ASSETS_ROOT,
    coreOnly: false,
    all: false,
    roles: null,
    actions: null,
    fps: 8,
    baseUrls: ['https://cdn.keepwork.com/pet/v2/sha256/'],
    signKeyPath: '',
    keyId: 'kp-pet-v2',
    version: `2026.12.09.${Math.floor(Date.now() / 1000) % 10000}`,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--core-only') opts.coreOnly = true;
    else if (arg === '--all') opts.all = true;
    else if (arg === '--out' && argv[i + 1]) opts.outDir = path.resolve(argv[++i]);
    else if (arg === '--assets' && argv[i + 1]) opts.assetsRoot = path.resolve(argv[++i]);
    else if (arg === '--roles' && argv[i + 1]) opts.roles = argv[++i].split(',').map((s) => s.trim()).filter(Boolean);
    else if (arg === '--actions' && argv[i + 1]) opts.actions = argv[++i].split(',').map((s) => s.trim()).filter(Boolean);
    else if (arg === '--fps' && argv[i + 1]) opts.fps = Number(argv[++i]) === 16 ? 16 : 8;
    else if (arg === '--base-url' && argv[i + 1]) opts.baseUrls = [argv[++i]];
    else if (arg === '--sign-key' && argv[i + 1]) opts.signKeyPath = path.resolve(argv[++i]);
    else if (arg === '--key-id' && argv[i + 1]) opts.keyId = argv[++i];
    else if (arg === '--version' && argv[i + 1]) opts.version = argv[++i];
  }
  return opts;
}

function runCli(argv) {
  const opts = parseCli(argv);
  const catalog = JSON.parse(fs.readFileSync(CATALOG_PATH, 'utf8'));
  const legacy = JSON.parse(fs.readFileSync(LEGACY_MANIFEST_PATH, 'utf8'));
  const manifest = buildBaselineManifestV2({
    legacyManifest: legacy,
    catalog,
    baseUrls: opts.baseUrls,
    version: opts.version,
  });

  const targetRoles = opts.roles || Object.keys(catalog.roles);
  let poseCount = 0;
  let poseBytes = 0;
  let sceneCount = 0;
  let sceneBytes = 0;

  for (const roleId of targetRoles) {
    if (!manifest.roles[roleId]) continue;
    for (const poseName of CORE_POSES) {
      const res = transcodeCorePose(opts.assetsRoot, roleId, poseName);
      writeContentAddressed(opts.outDir, res.sha256, res.bytes);
      manifest.roles[roleId].poses[poseName] = {
        sha256: res.sha256,
        bytes: res.size,
        format: res.format,
        width: res.width,
        height: res.height,
        frames: res.frames,
        durationMs: res.durationMs,
        tier: 'core',
      };
      poseCount += 1;
      poseBytes += res.size;
    }

    if (!opts.coreOnly) {
      const roleObj = catalog.roles[roleId];
      const allActions = [...catalog.base, ...catalog.common, ...roleObj.actions].map((a) => a.id);
      const selected = opts.all
        ? allActions
        : (opts.actions || manifest.roles[roleId].hotActions);
      for (const actionId of selected) {
        if (!allActions.includes(actionId)) continue;
        const key = `${roleId}/${actionId}`;
        const res = transcodeWorkScene(opts.assetsRoot, roleId, actionId, { fps: opts.fps });
        writeContentAddressed(opts.outDir, res.sha256, res.bytes);
        const legacyItem = legacy[key];
        manifest.scenes[key] = {
          sha256: res.sha256,
          bytes: res.size,
          format: res.format,
          width: res.width,
          height: res.height,
          frames: res.frames,
          durationMs: res.durationMs,
          tier: res.tier,
          ...(legacyItem ? { legacySha256: legacyItem.sha256, legacyUrl: legacyItem.url } : {}),
        };
        sceneCount += 1;
        sceneBytes += res.size;
      }
    }
  }

  fs.mkdirSync(opts.outDir, { recursive: true });
  const manifestPath = path.join(opts.outDir, 'manifest.v2.json');
  fs.writeFileSync(manifestPath, JSON.stringify(manifest, null, 2));

  if (opts.signKeyPath) {
    const privateKeyPem = fs.readFileSync(opts.signKeyPath, 'utf8');
    const signed = signManifestV2(manifest, privateKeyPem, opts.keyId);
    fs.writeFileSync(path.join(opts.outDir, 'manifest.v2.signed.json'), JSON.stringify(signed, null, 2));
  }

  console.log(JSON.stringify({
    outDir: opts.outDir,
    roles: targetRoles.length,
    poses: poseCount,
    poseTotalKB: +(poseBytes / 1024).toFixed(1),
    scenes: sceneCount,
    sceneTotalKB: +(sceneBytes / 1024).toFixed(1),
    fps: opts.fps,
    manifestPath,
  }, null, 2));
}

module.exports = {
  CORE_POSES,
  ROLE_NAMES,
  ROLE_HOT_ACTIONS,
  encodeRgbaPng,
  canonicalJson,
  inspectWebpHeader,
  transcodeCorePose,
  transcodeWorkScene,
  generateSigningKeyPair,
  signManifestV2,
  verifySignedManifestV2,
  buildBaselineManifestV2,
};

if (require.main === module) {
  runCli(process.argv.slice(2));
}

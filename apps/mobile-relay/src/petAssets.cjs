'use strict';

const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const zlib = require('node:zlib');
const crypto = require('node:crypto');
const { execFile } = require('node:child_process');
const { promisify } = require('node:util');

const execFileAsync = promisify(execFile);

const CORE_POSES = Object.freeze(['idle', 'listening', 'thinking', 'speaking', 'happy', 'sleeping', 'error']);

const ROLE_NAMES = Object.freeze({
    claude: '圣女果 · Claude',
    gpt: '小龙女 · GPT',
    gemini: '哈基米 · Gemini',
    grok: '大小姐 · Grok',
    qwen: '千金金 · Qwen',
    kimi: '小狐狸 · Kimi',
    glm: '嘎拉吗 · GLM',
    minimax: '小田螺 · MiniMax',
    deepseek: '大肥鱼 · DeepSeek',
});

const ROLE_HOT_ACTIONS = Object.freeze({
    claude: ['coding', 'writing', 'editing', 'review', 'debugging', 'research', 'testing', 'copywriting'],
    gpt: ['coding', 'debugging', 'research', 'writing', 'testing', 'review', 'architecture', 'planning'],
    gemini: ['design', 'interface-prototype', 'coding', 'painting', 'research', 'slides', 'infographic', 'video'],
    grok: ['research', 'analysis', 'coding', 'debugging', 'math', 'fact-checking', 'writing', 'testing'],
    qwen: ['coding', 'spreadsheet', 'analysis', 'writing', 'copywriting', 'planning', 'design', 'localization'],
    kimi: ['research', 'summarizing', 'writing', 'reading-bibliography', 'citation', 'editing', 'translation', 'coding'],
    glm: ['mind-mapping', 'architecture', 'research', 'coding', 'analysis', 'planning', 'database-query', 'writing'],
    minimax: ['composing', 'audio-mixing', 'video', 'scriptwriting', 'storyboard', 'coding', 'writing', 'design'],
    deepseek: ['coding', 'debugging', 'math', 'analysis', 'profiling', 'testing', 'architecture', 'optimization-frontier'],
});

const HASH_RE = /^[a-f0-9]{64}$/;
const SLUG_RE = /^[a-z0-9][a-z0-9-]{0,63}$/;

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

function encodeRgbaPng(rgba, width, height) {
    const stride = width * 4;
    const raw = Buffer.allocUnsafe((stride + 1) * height);
    for (let y = 0; y < height; y += 1) {
        raw[y * (stride + 1)] = 0;
        rgba.copy(raw, y * (stride + 1) + 1, y * stride, (y + 1) * stride);
    }
    const ihdr = Buffer.allocUnsafe(13);
    ihdr.writeUInt32BE(width, 0);
    ihdr.writeUInt32BE(height, 4);
    ihdr[8] = 8;
    ihdr[9] = 6;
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

function sha256Hex(buf) {
    return crypto.createHash('sha256').update(buf).digest('hex');
}

function inspectWebp(buf) {
    if (!Buffer.isBuffer(buf) || buf.length < 30) return { valid: false, animated: false, width: 0, height: 0 };
    if (buf.toString('ascii', 0, 4) !== 'RIFF' || buf.toString('ascii', 8, 12) !== 'WEBP') {
        return { valid: false, animated: false, width: 0, height: 0 };
    }
    if (buf.toString('ascii', 12, 16) === 'VP8X') {
        return {
            valid: true,
            animated: (buf[20] & 0x02) !== 0,
            width: buf.readUIntLE(24, 3) + 1,
            height: buf.readUIntLE(27, 3) + 1,
        };
    }
    return { valid: true, animated: false, width: 0, height: 0 };
}

function extractTileRgba(sheetRgba, sheetW, tileX, tileY, tileW, tileH, outSize) {
    const dst = Buffer.alloc(outSize * outSize * 4);
    const offsetX = Math.floor((outSize - tileW) / 2);
    const offsetY = Math.floor((outSize - tileH) / 2);
    for (let row = 0; row < tileH; row += 1) {
        const srcStart = ((tileY + row) * sheetW + tileX) * 4;
        const dstStart = ((offsetY + row) * outSize + offsetX) * 4;
        sheetRgba.copy(dst, dstStart, srcStart, srcStart + tileW * 4);
    }
    return dst;
}

function defaultRepoRoot() {
    return path.resolve(__dirname, '../../..');
}

function createPetAssetStore(options = {}) {
    const repoRoot = options.repoRoot || defaultRepoRoot();
    const assetsRoot = options.assetsRoot !== undefined
        ? options.assetsRoot
        : path.join(repoRoot, 'apps/aichat-rust/assets');
    const legacyManifestPath = options.legacyManifestPath !== undefined
        ? options.legacyManifestPath
        : path.join(repoRoot, 'scripts/pet-scene-cloud.json');
    const mobileAtlasCacheRoot = options.mobileAtlasCacheRoot !== undefined
        ? options.mobileAtlasCacheRoot
        : path.join(repoRoot, '.tmp/mobile-pet-scenes');
    const { defaultMcpHome } = require('./config.cjs');
    const cacheDir = options.cacheDir || path.join(defaultMcpHome(), 'pet-asset-cache');
    const sceneFps = options.sceneFps === 16 ? 16 : 8;
    const ffmpegBin = options.ffmpegBin || 'ffmpeg';
    const img2webpBin = options.img2webpBin || 'img2webp';
    const cwebpBin = options.cwebpBin || 'cwebp';

    const catalogPath = assetsRoot ? path.join(assetsRoot, 'work-catalog.json') : '';
    const hasCatalog = Boolean(catalogPath && fs.existsSync(catalogPath));
    const catalog = hasCatalog ? JSON.parse(fs.readFileSync(catalogPath, 'utf8')) : null;
    const legacyManifest = (legacyManifestPath && fs.existsSync(legacyManifestPath))
        ? JSON.parse(fs.readFileSync(legacyManifestPath, 'utf8'))
        : {};

    const roleActions = new Map(); // roleId -> Set(actionId)
    const legacyHashToKey = new Map(); // legacySha256 -> { roleId, actionId, url }
    if (catalog && catalog.roles) {
        for (const [roleId, roleData] of Object.entries(catalog.roles)) {
            const set = new Set();
            for (const a of [...(catalog.base || []), ...(catalog.common || []), ...(roleData.actions || [])]) {
                set.add(a.id);
                const key = `${roleId}/${a.id}`;
                const leg = legacyManifest[key];
                if (leg && HASH_RE.test(leg.sha256)) {
                    legacyHashToKey.set(leg.sha256, { roleId, actionId: a.id, url: leg.url });
                }
            }
            roleActions.set(roleId, set);
        }
    }

    const indexPath = path.join(cacheDir, 'index.v2.json');
    let index = { version: 2, poses: {}, scenes: {}, hashToPath: {} };
    if (fs.existsSync(indexPath)) {
        try {
            const loaded = JSON.parse(fs.readFileSync(indexPath, 'utf8'));
            if (loaded && loaded.version === 2) {
                index = {
                    version: 2,
                    poses: loaded.poses && typeof loaded.poses === 'object' ? loaded.poses : {},
                    scenes: loaded.scenes && typeof loaded.scenes === 'object' ? loaded.scenes : {},
                    hashToPath: loaded.hashToPath && typeof loaded.hashToPath === 'object' ? loaded.hashToPath : {},
                };
            }
        } catch {
            // Rebuild index cleanly if corrupt.
        }
    }

    const inFlight = new Map();
    const maxConcurrentTranscodes = Math.max(1, Number(options.maxConcurrentTranscodes || 2));
    let activeTranscodes = 0;
    const transcodeQueue = [];
    let manifestVersionCounter = 1;

    function runTranscodeJob(fn) {
        return new Promise((resolve, reject) => {
            const start = () => {
                activeTranscodes += 1;
                Promise.resolve()
                    .then(fn)
                    .then(resolve, reject)
                    .finally(() => {
                        activeTranscodes -= 1;
                        const next = transcodeQueue.shift();
                        if (next) next();
                    });
            };
            if (activeTranscodes < maxConcurrentTranscodes) {
                start();
            } else {
                transcodeQueue.push(start);
            }
        });
    }

    function isAvailable() {
        return Boolean(catalog && assetsRoot && fs.existsSync(path.join(assetsRoot, 'ainiang')));
    }

    function persistIndex() {
        fs.mkdirSync(cacheDir, { recursive: true, mode: 0o700 });
        const tmp = `${indexPath}.${crypto.randomUUID()}.tmp`;
        fs.writeFileSync(tmp, JSON.stringify(index, null, 2), { mode: 0o600 });
        fs.renameSync(tmp, indexPath);
    }

    function cacheFilePathForHash(hash) {
        return path.join(cacheDir, 'sha256', hash.slice(0, 2), `${hash}.webp`);
    }

    function writeCachedWebp(hash, bytes) {
        const dest = cacheFilePathForHash(hash);
        if (!fs.existsSync(dest)) {
            fs.mkdirSync(path.dirname(dest), { recursive: true, mode: 0o700 });
            const tmp = `${dest}.${crypto.randomUUID()}.tmp`;
            fs.writeFileSync(tmp, bytes, { mode: 0o600 });
            fs.renameSync(tmp, dest);
        }
        return dest;
    }

    async function transcodeSprite({ sourcePath, columns, rows, frameCount, srcW, srcH, targetSize, frameStep, durationFn, quality }) {
        return runTranscodeJob(async () => {
            const scale = Math.min(targetSize / srcW, targetSize / srcH);
            const scaledW = Math.max(1, Math.round(srcW * scale));
            const scaledH = Math.max(1, Math.round(srcH * scale));
            const sheetW = scaledW * columns;
            const sheetH = scaledH * rows;
            const expected = sheetW * sheetH * 4;

            const { stdout: rgba } = await execFileAsync(
                ffmpegBin,
                ['-v', 'error', '-i', sourcePath, '-vf', `scale=${sheetW}:${sheetH}:flags=lanczos`, '-f', 'rawvideo', '-pix_fmt', 'rgba', 'pipe:1'],
                { encoding: 'buffer', maxBuffer: expected + 1024 * 1024 },
            );
            if (rgba.length !== expected) {
                throw new Error(`Unexpected decoded RGBA length (${rgba.length} != ${expected})`);
            }

            const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-relay-anim-'));
            try {
                const args = ['-loop', '0', '-min_size', '-lossy', '-q', String(quality), '-m', '4'];
                let emitted = 0;
                for (let idx = 0; idx < frameCount; idx += frameStep) {
                    const col = idx % columns;
                    const row = Math.floor(idx / columns);
                    const tile = extractTileRgba(rgba, sheetW, col * scaledW, row * scaledH, scaledW, scaledH, targetSize);
                    const pngPath = path.join(tmpDir, `f${String(emitted).padStart(3, '0')}.png`);
                    fs.writeFileSync(pngPath, encodeRgbaPng(tile, targetSize, targetSize));
                    args.push('-d', String(durationFn(emitted)), pngPath);
                    emitted += 1;
                    if (emitted % 4 === 0) {
                        await new Promise((resolve) => setImmediate(resolve));
                    }
                }
                const outPath = path.join(tmpDir, 'out.webp');
                args.push('-o', outPath);
                await execFileAsync(img2webpBin, args, { maxBuffer: 4 * 1024 * 1024 });

                const bytes = fs.readFileSync(outPath);
                const info = inspectWebp(bytes);
                if (!info.valid || !info.animated || info.width !== targetSize || info.height !== targetSize) {
                    throw new Error(`Invalid animated WebP output for ${sourcePath}`);
                }
                const hash = sha256Hex(bytes);
                const filePath = writeCachedWebp(hash, bytes);
                return { hash, bytes, size: bytes.length, width: info.width, height: info.height, frames: emitted, filePath };
            } finally {
                fs.rmSync(tmpDir, { recursive: true, force: true });
            }
        });
    }

    function singleFlight(key, fn) {
        if (inFlight.has(key)) return inFlight.get(key);
        const promise = Promise.resolve().then(fn).finally(() => {
            inFlight.delete(key);
        });
        inFlight.set(key, promise);
        return promise;
    }

    async function ensureCorePose(roleId, poseName) {
        if (!isAvailable() || !roleActions.has(roleId) || !CORE_POSES.includes(poseName)) return null;
        const key = `${roleId}/${poseName}`;
        const existing = index.poses[key];
        if (existing && HASH_RE.test(existing.sha256)) {
            const fp = cacheFilePathForHash(existing.sha256);
            if (fs.existsSync(fp)) return { ...existing, filePath: fp };
        }

        return singleFlight(`pose:${key}`, async () => {
            const recheck = index.poses[key];
            if (recheck && HASH_RE.test(recheck.sha256)) {
                const fp = cacheFilePathForHash(recheck.sha256);
                if (fs.existsSync(fp)) return { ...recheck, filePath: fp };
            }
            const roleDir = path.join(assetsRoot, 'ainiang', roleId);
            const manifestPath = path.join(roleDir, 'manifest.json');
            if (!fs.existsSync(manifestPath)) return null;
            const roleManifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
            const pose = roleManifest.poses && roleManifest.poses[poseName];
            if (!pose || !pose.file || !pose.file.path) return null;
            const sourcePath = path.join(roleDir, pose.file.path);
            if (!fs.existsSync(sourcePath)) return null;

            const frameCount = Number(pose.frameCount || 16);
            const frameDurationMs = Number(pose.frameDurationMs || 250);
            const columns = Number(pose.columns || frameCount);
            const rows = Math.ceil(frameCount / columns);
            const res = await transcodeSprite({
                sourcePath,
                columns,
                rows,
                frameCount,
                srcW: Number(roleManifest.width || 192),
                srcH: Number(roleManifest.height || 192),
                targetSize: 160,
                frameStep: 1,
                durationFn: () => frameDurationMs,
                quality: 80,
            });
            const entry = {
                sha256: res.hash,
                bytes: res.size,
                format: 'webp_anim',
                width: res.width,
                height: res.height,
                frames: res.frames,
                durationMs: res.frames * frameDurationMs,
                tier: 'core',
            };
            index.poses[key] = entry;
            index.hashToPath[res.hash] = { format: 'webp_anim', key, kind: 'pose' };
            manifestVersionCounter += 1;
            persistIndex();
            return { ...entry, filePath: res.filePath };
        });
    }

    async function ensureWorkScene(roleId, actionId) {
        if (!isAvailable() || !roleActions.has(roleId) || !roleActions.get(roleId).has(actionId)) return null;
        const key = `${roleId}/${actionId}`;
        const existing = index.scenes[key];
        if (existing && HASH_RE.test(existing.sha256)) {
            const fp = cacheFilePathForHash(existing.sha256);
            if (fs.existsSync(fp)) return { ...existing, filePath: fp };
        }

        return singleFlight(`scene:${key}`, async () => {
            const recheck = index.scenes[key];
            if (recheck && HASH_RE.test(recheck.sha256)) {
                const fp = cacheFilePathForHash(recheck.sha256);
                if (fs.existsSync(fp)) return { ...recheck, filePath: fp };
            }
            const sourcePath = path.join(assetsRoot, 'work-scenes', roleId, `${actionId}.webp`);
            if (!fs.existsSync(sourcePath)) return null;

            const frameStep = sceneFps === 16 ? 1 : 2;
            const res = await transcodeSprite({
                sourcePath,
                columns: 12,
                rows: 8,
                frameCount: 96,
                srcW: 256,
                srcH: 256,
                targetSize: 128,
                frameStep,
                durationFn: sceneFps === 16 ? ((i) => (i % 2 === 0 ? 62 : 63)) : (() => 125),
                quality: 78,
            });
            const hot = (ROLE_HOT_ACTIONS[roleId] || []).includes(actionId);
            const entry = {
                sha256: res.hash,
                bytes: res.size,
                format: 'webp_anim',
                width: res.width,
                height: res.height,
                frames: res.frames,
                durationMs: 6000,
                tier: hot ? 'hot' : 'on_demand',
            };
            index.scenes[key] = entry;
            index.hashToPath[res.hash] = { format: 'webp_anim', key, kind: 'scene' };
            manifestVersionCounter += 1;
            persistIndex();
            return { ...entry, filePath: res.filePath };
        });
    }

    async function ensureLegacyAtlasByHash(legacyHash) {
        if (!HASH_RE.test(legacyHash)) return null;
        const info = legacyHashToKey.get(legacyHash);
        if (!info) return null;

        // 1. Check already cached copy under relay cache dir.
        const cached = cacheFilePathForHash(legacyHash);
        if (fs.existsSync(cached)) {
            return { sha256: legacyHash, format: 'webp_atlas', filePath: cached, bytes: fs.statSync(cached).size };
        }

        // 2. Check existing .tmp/mobile-pet-scenes pre-converted cache if present.
        if (mobileAtlasCacheRoot && fs.existsSync(mobileAtlasCacheRoot)) {
            for (const sub of fs.readdirSync(mobileAtlasCacheRoot)) {
                const candidate = path.join(mobileAtlasCacheRoot, sub, `${legacyHash}.webp`);
                if (fs.existsSync(candidate)) {
                    const bytes = fs.readFileSync(candidate);
                    if (sha256Hex(bytes) === legacyHash) {
                        const fp = writeCachedWebp(legacyHash, bytes);
                        return { sha256: legacyHash, format: 'webp_atlas', filePath: fp, bytes: bytes.length };
                    }
                }
            }
        }

        // 3. Re-encode on demand with cwebp only if output matches exact pinned digest.
        if (!assetsRoot) return null;
        const sourcePath = path.join(assetsRoot, 'work-scenes', info.roleId, `${info.actionId}.webp`);
        if (!fs.existsSync(sourcePath)) return null;
        return singleFlight(`legacy:${legacyHash}`, () => runTranscodeJob(async () => {
            const tmp = path.join(os.tmpdir(), `kw-legacy-${crypto.randomUUID()}.webp`);
            try {
                await execFileAsync(cwebpBin, ['-quiet', '-q', '88', '-alpha_q', '95', '-m', '4', '-resize', '1536', '1024', sourcePath, '-o', tmp]);
                const bytes = fs.readFileSync(tmp);
                if (sha256Hex(bytes) !== legacyHash) return null;
                const fp = writeCachedWebp(legacyHash, bytes);
                return { sha256: legacyHash, format: 'webp_atlas', filePath: fp, bytes: bytes.length };
            } finally {
                fs.rmSync(tmp, { force: true });
            }
        }));
    }

    async function ensureAssetByHash(hash) {
        if (!HASH_RE.test(hash)) return null;
        const mapped = index.hashToPath[hash];
        if (mapped) {
            const fp = cacheFilePathForHash(hash);
            if (fs.existsSync(fp)) {
                return { sha256: hash, format: mapped.format || 'webp_anim', filePath: fp, bytes: fs.statSync(fp).size };
            }
        }
        if (legacyHashToKey.has(hash)) {
            return ensureLegacyAtlasByHash(hash);
        }
        return null;
    }

    async function getManifest(optionsArg = {}) {
        if (!isAvailable()) return null;
        const focusRole = typeof optionsArg.role === 'string' && roleActions.has(optionsArg.role) ? optionsArg.role : '';
        if (focusRole) {
            // Warm the 7 core poses for the requested role (~1s once, <2ms thereafter).
            await Promise.all(CORE_POSES.map((p) => ensureCorePose(focusRole, p).catch(() => null)));
        }

        const roles = {};
        const scenes = {};
        for (const [roleId, roleData] of Object.entries(catalog.roles)) {
            const specificTop = (roleData.actions || []).slice(0, 2).map((a) => a.id);
            const hot = Array.from(new Set([...(ROLE_HOT_ACTIONS[roleId] || []), ...specificTop])).slice(0, 10);
            const poses = {};
            for (const poseName of CORE_POSES) {
                const cachedPose = index.poses[`${roleId}/${poseName}`];
                if (cachedPose && HASH_RE.test(cachedPose.sha256)) {
                    poses[poseName] = {
                        ...cachedPose,
                        relayPath: `/v1/pet-assets/sha256/${cachedPose.sha256}`,
                    };
                } else {
                    poses[poseName] = {
                        format: 'webp_anim',
                        width: 160,
                        height: 160,
                        frames: 16,
                        durationMs: 4000,
                        tier: 'core',
                        relayPath: `/v1/pet-assets/pose/${roleId}/${poseName}`,
                    };
                }
            }
            roles[roleId] = {
                name: ROLE_NAMES[roleId] || roleId,
                hotActions: hot,
                poses,
            };

            const allActions = [...(catalog.base || []), ...(catalog.common || []), ...(roleData.actions || [])];
            for (const a of allActions) {
                const key = `${roleId}/${a.id}`;
                const cachedScene = index.scenes[key];
                const leg = legacyManifest[key];
                if (cachedScene && HASH_RE.test(cachedScene.sha256)) {
                    scenes[key] = {
                        ...cachedScene,
                        relayPath: `/v1/pet-assets/sha256/${cachedScene.sha256}`,
                        ...(leg ? { legacySha256: leg.sha256, legacyUrl: leg.url } : {}),
                    };
                } else {
                    scenes[key] = {
                        format: 'webp_anim',
                        width: 128,
                        height: 128,
                        frames: sceneFps === 16 ? 96 : 48,
                        durationMs: 6000,
                        tier: hot.includes(a.id) ? 'hot' : 'on_demand',
                        relayPath: `/v1/pet-assets/scene/${roleId}/${a.id}`,
                        ...(leg ? { sha256: leg.sha256, legacySha256: leg.sha256, legacyUrl: leg.url } : {}),
                    };
                }
            }
        }

        const manifest = {
            schemaVersion: 2,
            version: `relay-v2.${manifestVersionCounter}`,
            source: 'mobile-relay',
            baseUrls: [],
            fallbackBaseUrls: [],
            roles,
            scenes,
        };
        const raw = JSON.stringify(manifest);
        const etag = `"${sha256Hex(Buffer.from(raw, 'utf8')).slice(0, 24)}"`;
        return { manifest, raw, etag };
    }

    return {
        isAvailable,
        getManifest,
        ensureCorePose,
        ensureWorkScene,
        ensureAssetByHash,
        isValidRole: (r) => typeof r === 'string' && roleActions.has(r),
        isValidPose: (p) => typeof p === 'string' && CORE_POSES.includes(p),
        isValidAction: (r, a) => typeof r === 'string' && typeof a === 'string' && SLUG_RE.test(a) && roleActions.has(r) && roleActions.get(r).has(a),
    };
}

module.exports = {
    CORE_POSES,
    ROLE_NAMES,
    ROLE_HOT_ACTIONS,
    createPetAssetStore,
};

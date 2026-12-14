'use strict';

const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const zlib = require('node:zlib');
const crypto = require('node:crypto');
const https = require('node:https');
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

const ROLE_TO_AINIANG_SLUG = Object.freeze({
    claude: 'shengnvguo',
    gpt: 'xiaolongnv',
    gemini: 'hajimi',
    grok: 'daxiaojie',
    qwen: 'qianjinjin',
    kimi: 'xiaohuli',
    glm: 'galama',
    minimax: 'xiaotianluo',
    deepseek: null,
});

const DEFAULT_AINIANG_API_BASE = 'https://ainiangassets.fly.dev';
const AINIANG_CATALOG_TTL_MS = 24 * 60 * 60 * 1000;
const MAX_WEBM_BYTES = 10 * 1024 * 1024;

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
const SLUG_RE = /^[a-z0-9][a-z0-9_-]{0,63}$/;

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

function httpsGetBuffer(rawUrl, { timeoutMs = 8000, maxBytes = MAX_WEBM_BYTES } = {}) {
    return new Promise((resolve, reject) => {
        let parsed;
        try {
            parsed = new URL(rawUrl);
        } catch {
            reject(new Error('Invalid HTTPS URL'));
            return;
        }
        if (parsed.protocol !== 'https:' || parsed.username || parsed.password) {
            reject(new Error('Only plain HTTPS URLs are allowed'));
            return;
        }
        const req = https.get(parsed, { headers: { 'User-Agent': 'baifan-mobile-relay/1' } }, (res) => {
            const code = res.statusCode || 0;
            if (code >= 300 && code < 400 && res.headers.location) {
                res.resume();
                const nextUrl = new URL(res.headers.location, parsed).toString();
                if (nextUrl === rawUrl) {
                    reject(new Error('Redirect loop'));
                    return;
                }
                httpsGetBuffer(nextUrl, { timeoutMs, maxBytes }).then(resolve, reject);
                return;
            }
            if (code !== 200) {
                res.resume();
                reject(new Error(`HTTPS ${code}`));
                return;
            }
            const chunks = [];
            let total = 0;
            res.on('data', (chunk) => {
                total += chunk.length;
                if (total > maxBytes) {
                    req.destroy(new Error('Remote asset exceeds size limit'));
                    return;
                }
                chunks.push(chunk);
            });
            res.on('end', () => resolve(Buffer.concat(chunks)));
        });
        req.setTimeout(timeoutMs, () => req.destroy(new Error('HTTPS request timed out')));
        req.on('error', reject);
    });
}

function loadExpandedActionsMeta(tsvPath) {
    const labels = new Map();
    const categories = new Map();
    if (!tsvPath || !fs.existsSync(tsvPath)) return { labels, categories };
    try {
        const lines = fs.readFileSync(tsvPath, 'utf8').split(/\r?\n/);
        let currentCat = 'daily';
        for (const raw of lines) {
            const line = raw.trim();
            if (!line) continue;
            if (line.startsWith('#')) {
                currentCat = line.slice(1).trim().toLowerCase() || 'daily';
                continue;
            }
            const parts = line.split('|');
            const slug = (parts[0] || '').trim();
            const label = (parts[1] || '').trim();
            if (slug && SLUG_RE.test(slug)) {
                if (label) labels.set(slug, label);
                categories.set(slug, currentCat);
            }
        }
    } catch {
        // Non-fatal optional enrichment.
    }
    return { labels, categories };
}

function pickAvailable(availableSet, preferred) {
    const out = [];
    for (const item of preferred) {
        if (availableSet.has(item) && !out.includes(item)) out.push(item);
    }
    return out;
}

/**
 * Builds dsh-pet-inspired contextual rotation pools from all available actions
 * (AINiangAssets 200 actions + work-scenes) so mobile clients rotate smoothly
 * across idle / click / drag / workStatus / dialogue / keyword pools without repetition.
 */
function buildDshConfigForRole(actionIds, categoryMap) {
    const all = Array.from(new Set(actionIds));
    const set = new Set(all);

    const idle = pickAvailable(set, [
        'idle', 'idle_breath', 'idle_look', 'breathe_relax', 'stretch_arms', 'yawn_sleepy',
        'look_around', 'sip_tea', 'tea_sip', 'coffee_sip', 'daydream', 'ear_wiggle',
        'curious', 'blink_cute', 'sway_gentle', 'coding', 'reading',
    ]);

    const clicks = pickAvailable(set, [
        'finger_heart', 'hand_heart', 'blow_kiss', 'high_five', 'wave_hi', 'salute',
        'nod_agree', 'wink_smile', 'giggle', 'shy_blush', 'bow_thanks', 'beckon',
        'promise_pinky', 'air_quote', 'celebrate', 'talk_cheerful', 'talk_smug', 'happy',
    ]);

    const drag = pickAvailable(set, [
        'sidestep', 'backstep', 'shock', 'react_sweat', 'balance_scale', 'tiptoe_peek',
        'ankle_rotate', 'hop_jump', 'spin_twirl', 'float_step', 'panic_wave',
    ]);

    const thinking = pickAvailable(set, [
        'inspect', 'anticipation', 'chin_rest', 'abacus', 'binoculars', 'magnifying_glass',
        'balance_scale', 'count_three', 'think', 'scratch_head', 'planning', 'research',
        'architecture', 'analysis', 'mind-mapping', 'reading-bibliography',
    ]);

    const working = pickAvailable(set, [
        'coding', 'debugging', 'testing', 'writing', 'editing', 'review', 'backup_drive',
        'abacus', 'type_keyboard', 'write_notes', 'blueprint', 'spreadsheet', 'database-query',
        'profiling', 'deployment', 'version-control', 'design', 'interface-prototype',
        'challenge', 'inspect',
    ]);

    const result = pickAvailable(set, [
        'present_palms', 'point_up', 'air_quote', 'count_three', 'talk_cheerful', 'talk_smug',
        'slides', 'summarizing', 'api-documentation', 'infographic',
    ]);

    const waiting = pickAvailable(set, [
        'beckon', 'shush', 'anticipation', 'binoculars', 'react_sweat', 'check_watch',
        'peek_curious', 'planning', 'scheduling',
    ]);

    const success = pickAvailable(set, [
        'celebrate', 'high_five', 'bow_thanks', 'finger_heart', 'hand_heart', 'salute',
        'birthday_candle', 'ballet_plie', 'ball_juggle', 'talk_excited', 'nod_agree',
    ]);

    const error = pickAvailable(set, [
        'apologize', 'react_sweat', 'shake_no', 'angry', 'shock', 'thumb_down',
        'backstep', 'debugging',
    ]);

    const whisper = pickAvailable(set, [
        'talk_cheerful', 'talk_excited', 'talk_smug', 'nod_agree', 'present_palms',
        'air_quote', 'point_up', 'count_three', 'finger_heart', 'beckon', 'shush',
    ]);

    const listening = pickAvailable(set, [
        'nod_agree', 'beckon', 'inspect', 'anticipation', 'curious', 'idle',
        'promise_pinky', 'shush',
    ]);

    // Classify ALL remaining ~200 actions into 4 dsh-pet weighted ambient categories so every single action rotates!
    const catSmall = [];
    const catDaily = [];
    const catEmotion = [];
    const catTalentWork = [];

    for (const slug of all) {
        const c = (categoryMap.get(slug) || '').toLowerCase();
        if (c === 'gesture' || c === 'locomotion' || /^(nod|shake|beckon|shush|point|air_quote|count|side|back|turn|look|blink|stretch|yawn|idle)/.test(slug)) {
            catSmall.push(slug);
        } else if (c === 'food' || c === 'chores' || c === 'occasion' || /(tea|coffee|cookie|eat|drink|bite|cake|cook|clean|sweep|broom|sleep|nap|umbrella|candle|gift|umbrella|water|plant)/.test(slug)) {
            catDaily.push(slug);
        } else if (c === 'emotion' || /(heart|kiss|smile|laugh|giggle|cry|shy|angry|shock|sweat|apolog|celebrat|cheer|happy|sad|blush|hug|thank|bow|talk_|thumb|salute|high_five|promise)/.test(slug)) {
            catEmotion.push(slug);
        } else {
            catTalentWork.push(slug);
        }
    }

    const categories = [];
    if (catSmall.length) categories.push({ id: '小动作', weight: 30, actions: catSmall });
    if (catDaily.length) categories.push({ id: '日常', weight: 32, actions: catDaily });
    if (catEmotion.length) categories.push({ id: '情绪互动', weight: 20, actions: catEmotion });
    if (catTalentWork.length) categories.push({ id: '才艺工作', weight: 18, actions: catTalentWork });

    const keywordPools = {
        coding: pickAvailable(set, ['coding', 'backup_drive', 'version-control', 'deployment', 'architecture', 'challenge', 'abacus']),
        debugging: pickAvailable(set, ['debugging', 'inspect', 'binoculars', 'react_sweat', 'profiling', 'review', 'testing']),
        testing: pickAvailable(set, ['testing', 'count_three', 'inspect', 'review', 'balance_scale', 'challenge']),
        research: pickAvailable(set, ['research', 'binoculars', 'inspect', 'reading-bibliography', 'analysis', 'summarizing', 'fact-checking']),
        writing: pickAvailable(set, ['writing', 'editing', 'copywriting', 'api-documentation', 'scriptwriting', 'air_quote', 'present_palms']),
        design: pickAvailable(set, ['design', 'interface-prototype', 'painting', 'storyboard', 'slides', 'infographic', 'retouching']),
        math: pickAvailable(set, ['abacus', 'math', 'balance_scale', 'count_three', 'analysis', 'spreadsheet', 'database-query']),
        music: pickAvailable(set, ['beatbox_pose', 'ballet_plie', 'composing', 'audio-mixing', 'ball_juggle', 'video']),
        food: all.filter((s) => /(cookie|tea|coffee|eat|drink|bite|cake|snack|ramen|rice|soup|cook|apple|ice_cream)/.test(s)).slice(0, 12),
        exercise: all.filter((s) => /(stretch|squat|jump|jog|run|yoga|pushup|ankle|ballet|kick|punch|dance|juggle)/.test(s)).slice(0, 12),
        thanks: pickAvailable(set, ['bow_thanks', 'finger_heart', 'hand_heart', 'blow_kiss', 'celebrate', 'high_five', 'salute']),
        sorry: pickAvailable(set, ['apologize', 'react_sweat', 'bow_thanks', 'shake_no', 'backstep']),
        greet: pickAvailable(set, ['salute', 'beckon', 'high_five', 'finger_heart', 'talk_cheerful', 'nod_agree']),
        celebrate: pickAvailable(set, ['celebrate', 'birthday_candle', 'high_five', 'finger_heart', 'hand_heart', 'talk_excited', 'ball_juggle']),
    };

    return {
        idle: idle.length ? idle : all.slice(0, 8),
        clicks: clicks.length ? clicks : all.slice(0, 8),
        drag: drag.length ? drag : all.slice(0, 6),
        categories,
        events: {
            workStatus: {
                thinking: thinking.length ? thinking : all.slice(0, 8),
                working: working.length ? working : all.slice(0, 10),
                result: result.length ? result : all.slice(0, 6),
                waiting: waiting.length ? waiting : all.slice(0, 6),
                success: success.length ? success : all.slice(0, 8),
                error: error.length ? error : all.slice(0, 6),
            },
            whisper: whisper.length ? whisper : all.slice(0, 8),
            listening: listening.length ? listening : all.slice(0, 6),
        },
        keywordPools,
    };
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
    const ainiangApiBase = options.ainiangApiBase !== undefined
        ? String(options.ainiangApiBase || '').replace(/\/+$/, '')
        : DEFAULT_AINIANG_API_BASE;
    const ainiangEnabled = options.ainiangEnabled !== undefined
        ? Boolean(options.ainiangEnabled)
        : Boolean(ainiangApiBase);

    const expandedTsvCandidates = [
        options.expandedActionsTsvPath,
        path.join(repoRoot, '../Feiyu/productions/ai-pets-200/shared/expanded-actions.tsv'),
        path.join(os.homedir(), 'Projects/Feiyu/productions/ai-pets-200/shared/expanded-actions.tsv'),
    ].filter(Boolean);
    const expandedMeta = loadExpandedActionsMeta(expandedTsvCandidates.find((p) => fs.existsSync(p)));

    const catalogPath = assetsRoot ? path.join(assetsRoot, 'work-catalog.json') : '';
    const hasCatalog = Boolean(catalogPath && fs.existsSync(catalogPath));
    const catalog = hasCatalog ? JSON.parse(fs.readFileSync(catalogPath, 'utf8')) : null;
    const legacyManifest = (legacyManifestPath && fs.existsSync(legacyManifestPath))
        ? JSON.parse(fs.readFileSync(legacyManifestPath, 'utf8'))
        : {};

    const roleActions = new Map(); // roleId -> Set(actionId)
    const actionLabels = new Map(); // actionId -> zh label
    const legacyHashToKey = new Map(); // legacySha256 -> { roleId, actionId, url }
    const ainiangActionsByRole = new Map(); // roleId -> Map(actionId -> webmUrl)
    const ainiangLoadedAt = new Map(); // roleId -> timestamp ms

    for (const [k, v] of expandedMeta.labels.entries()) {
        actionLabels.set(k, v);
    }

    if (catalog && catalog.roles) {
        for (const [roleId, roleData] of Object.entries(catalog.roles)) {
            const set = new Set();
            for (const a of [...(catalog.base || []), ...(catalog.common || []), ...(roleData.actions || [])]) {
                set.add(a.id);
                if (a.label && !actionLabels.has(a.id)) actionLabels.set(a.id, a.label);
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

    function absorbAiniangPayload(roleId, parsed) {
        if (!parsed || typeof parsed !== 'object') return;
        const map = ainiangActionsByRole.get(roleId) || new Map();
        const roleSet = roleActions.get(roleId) || new Set();
        const collect = (obj) => {
            if (!obj || typeof obj !== 'object') return;
            for (const [slug, url] of Object.entries(obj)) {
                if (typeof slug === 'string' && SLUG_RE.test(slug) && typeof url === 'string' && url.startsWith('https://')) {
                    map.set(slug, url);
                    roleSet.add(slug);
                }
            }
        };
        collect(parsed.actions);
        collect(parsed.studio_actions);
        ainiangActionsByRole.set(roleId, map);
        roleActions.set(roleId, roleSet);
    }

    async function ensureAiniangCatalog(roleId) {
        if (!ainiangEnabled || !ainiangApiBase) return;
        const slug = ROLE_TO_AINIANG_SLUG[roleId];
        if (!slug) return;
        const last = ainiangLoadedAt.get(roleId) || 0;
        if (Date.now() - last < AINIANG_CATALOG_TTL_MS && ainiangActionsByRole.has(roleId)) {
            return;
        }
        return singleFlight(`ainiang-cat:${roleId}`, async () => {
            const catCacheFile = path.join(cacheDir, 'ainiang-catalog', `${slug}.json`);
            // Try fresh disk cache first (<24h).
            try {
                if (fs.existsSync(catCacheFile)) {
                    const st = fs.statSync(catCacheFile);
                    const loaded = JSON.parse(fs.readFileSync(catCacheFile, 'utf8'));
                    absorbAiniangPayload(roleId, loaded);
                    if (Date.now() - st.mtimeMs < AINIANG_CATALOG_TTL_MS) {
                        ainiangLoadedAt.set(roleId, Date.now());
                        return;
                    }
                }
            } catch {
                // Fall through to remote fetch.
            }
            try {
                const buf = await httpsGetBuffer(`${ainiangApiBase}/api/v1/characters/${encodeURIComponent(slug)}`, {
                    timeoutMs: 6000,
                    maxBytes: 2 * 1024 * 1024,
                });
                const parsed = JSON.parse(buf.toString('utf8'));
                absorbAiniangPayload(roleId, parsed);
                ainiangLoadedAt.set(roleId, Date.now());
                fs.mkdirSync(path.dirname(catCacheFile), { recursive: true, mode: 0o700 });
                fs.writeFileSync(catCacheFile, JSON.stringify(parsed), { mode: 0o600 });
            } catch {
                // Offline or unreachable: keep any previously cached catalog without failing manifest.
                ainiangLoadedAt.set(roleId, Date.now() - AINIANG_CATALOG_TTL_MS + 60_000);
            }
        });
    }

    async function transcodeWebmToAnimatedWebp(webmUrl, { targetSize = 192, fps = 12, quality = 72 } = {}) {
        return runTranscodeJob(async () => {
            const urlHash = sha256Hex(Buffer.from(webmUrl, 'utf8')).slice(0, 24);
            const webmCachePath = path.join(cacheDir, 'webm', `${urlHash}.webm`);
            if (!fs.existsSync(webmCachePath)) {
                const bytes = await httpsGetBuffer(webmUrl, { timeoutMs: 18000, maxBytes: MAX_WEBM_BYTES });
                fs.mkdirSync(path.dirname(webmCachePath), { recursive: true, mode: 0o700 });
                const tmpWebm = `${webmCachePath}.${crypto.randomUUID()}.tmp`;
                fs.writeFileSync(tmpWebm, bytes, { mode: 0o600 });
                fs.renameSync(tmpWebm, webmCachePath);
            }

            const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-ain-webp-'));
            try {
                const vf = `crop=min(iw\\,ih):min(iw\\,ih):(iw-min(iw\\,ih))/2:0,fps=${fps},scale=${targetSize}:${targetSize}:flags=lanczos,format=rgba`;
                await execFileAsync(
                    ffmpegBin,
                    ['-v', 'error', '-c:v', 'libvpx-vp9', '-i', webmCachePath, '-vf', vf, path.join(tmpDir, 'f_%03d.png')],
                    { maxBuffer: 4 * 1024 * 1024 }
                );
                const frames = fs.readdirSync(tmpDir)
                    .filter((f) => f.endsWith('.png'))
                    .sort()
                    .slice(0, 96);
                if (frames.length === 0) {
                    throw new Error(`No frames decoded from ${webmUrl}`);
                }
                const frameDurationMs = Math.max(40, Math.round(1000 / fps));
                const args = ['-loop', '0', '-min_size', '-lossy', '-q', String(quality), '-m', '4'];
                for (const frame of frames) {
                    args.push('-d', String(frameDurationMs), path.join(tmpDir, frame));
                }
                const outPath = path.join(tmpDir, 'out.webp');
                args.push('-o', outPath);
                await execFileAsync(img2webpBin, args, { maxBuffer: 4 * 1024 * 1024 });

                const bytes = fs.readFileSync(outPath);
                const info = inspectWebp(bytes);
                if (!info.valid || !info.animated) {
                    throw new Error(`Invalid animated WebP output for ${webmUrl}`);
                }
                const hash = sha256Hex(bytes);
                const filePath = writeCachedWebp(hash, bytes);
                return {
                    hash,
                    bytes,
                    size: bytes.length,
                    width: info.width || targetSize,
                    height: info.height || targetSize,
                    frames: frames.length,
                    durationMs: frames.length * frameDurationMs,
                    filePath,
                };
            } finally {
                fs.rmSync(tmpDir, { recursive: true, force: true });
            }
        });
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
        if (!isAvailable() || !roleActions.has(roleId)) return null;
        if (!roleActions.get(roleId).has(actionId)) {
            await ensureAiniangCatalog(roleId);
        }
        if (!roleActions.get(roleId).has(actionId)) return null;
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

            // 1. Prefer AINiangAssets 200-action transparent VP9 WebM -> Animated WebP when available.
            const ainiangMap = ainiangActionsByRole.get(roleId);
            const webmUrl = ainiangMap ? ainiangMap.get(actionId) : null;
            if (webmUrl) {
                const res = await transcodeWebmToAnimatedWebp(webmUrl, {
                    targetSize: 192,
                    fps: 12,
                    quality: 72,
                });
                const entry = {
                    sha256: res.hash,
                    bytes: res.size,
                    format: 'webp_anim',
                    source: 'ainiang200',
                    width: res.width,
                    height: res.height,
                    frames: res.frames,
                    durationMs: res.durationMs,
                    tier: 'ainiang',
                };
                index.scenes[key] = entry;
                index.hashToPath[res.hash] = { format: 'webp_anim', key, kind: 'scene' };
                manifestVersionCounter += 1;
                persistIndex();
                return { ...entry, filePath: res.filePath };
            }

            // 2. Fallback to local work-scenes 12x8 sprite sheet transcode.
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

        const cached = cacheFilePathForHash(legacyHash);
        if (fs.existsSync(cached)) {
            return { sha256: legacyHash, format: 'webp_atlas', filePath: cached, bytes: fs.statSync(cached).size };
        }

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
            await Promise.all([
                ensureAiniangCatalog(focusRole).catch(() => null),
                ...CORE_POSES.map((p) => ensureCorePose(focusRole, p).catch(() => null)),
            ]);
        }

        const roles = {};
        const scenes = {};
        for (const [roleId, roleData] of Object.entries(catalog.roles)) {
            const ainiangMap = ainiangActionsByRole.get(roleId);
            const ainiangIds = ainiangMap ? Array.from(ainiangMap.keys()) : [];
            const localActions = [...(catalog.base || []), ...(catalog.common || []), ...(roleData.actions || [])];
            const allActionIds = Array.from(new Set([...ainiangIds, ...localActions.map((a) => a.id)]));

            const specificTop = (roleData.actions || []).slice(0, 2).map((a) => a.id);
            const hotPool = ainiangIds.length > 0
                ? [...pickAvailable(new Set(ainiangIds), ['talk_cheerful', 'inspect', 'celebrate', 'finger_heart', 'nod_agree', 'abacus', 'binoculars', 'present_palms']), ...(ROLE_HOT_ACTIONS[roleId] || [])]
                : [...(ROLE_HOT_ACTIONS[roleId] || []), ...specificTop];
            const hot = Array.from(new Set(hotPool)).slice(0, 14);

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

            const roleLabels = {};
            for (const aid of allActionIds) {
                const lbl = actionLabels.get(aid);
                if (lbl) roleLabels[aid] = lbl;
            }

            roles[roleId] = {
                name: ROLE_NAMES[roleId] || roleId,
                ainiangSlug: ROLE_TO_AINIANG_SLUG[roleId] || null,
                ainiangActionCount: ainiangIds.length,
                totalActionCount: allActionIds.length,
                hotActions: hot,
                allActions: allActionIds,
                actionLabels: roleLabels,
                dshConfig: buildDshConfigForRole(allActionIds, expandedMeta.categories),
                poses,
            };

            for (const aid of allActionIds) {
                const key = `${roleId}/${aid}`;
                const cachedScene = index.scenes[key];
                const leg = legacyManifest[key];
                const isAiniang = Boolean(ainiangMap && ainiangMap.has(aid));
                if (cachedScene && HASH_RE.test(cachedScene.sha256)) {
                    scenes[key] = {
                        ...cachedScene,
                        relayPath: `/v1/pet-assets/sha256/${cachedScene.sha256}`,
                        ...(leg ? { legacySha256: leg.sha256, legacyUrl: leg.url } : {}),
                    };
                } else {
                    scenes[key] = {
                        format: 'webp_anim',
                        ...(isAiniang ? { source: 'ainiang200' } : {}),
                        width: isAiniang ? 192 : 128,
                        height: isAiniang ? 192 : 128,
                        frames: isAiniang ? 60 : (sceneFps === 16 ? 96 : 48),
                        durationMs: isAiniang ? 5000 : 6000,
                        tier: isAiniang ? 'ainiang' : (hot.includes(aid) ? 'hot' : 'on_demand'),
                        relayPath: `/v1/pet-assets/scene/${roleId}/${aid}`,
                        ...(leg ? { sha256: leg.sha256, legacySha256: leg.sha256, legacyUrl: leg.url } : {}),
                    };
                }
            }
        }

        const manifest = {
            schemaVersion: 2,
            version: `relay-v2.ainiang.${manifestVersionCounter}`,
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

    async function isValidActionAsync(roleId, actionId) {
        if (typeof roleId !== 'string' || typeof actionId !== 'string' || !SLUG_RE.test(actionId)) return false;
        if (!roleActions.has(roleId)) return false;
        if (roleActions.get(roleId).has(actionId)) return true;
        await ensureAiniangCatalog(roleId);
        return roleActions.get(roleId).has(actionId);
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
        isValidActionAsync,
    };
}

module.exports = {
    CORE_POSES,
    ROLE_NAMES,
    ROLE_TO_AINIANG_SLUG,
    ROLE_HOT_ACTIONS,
    buildDshConfigForRole,
    createPetAssetStore,
};

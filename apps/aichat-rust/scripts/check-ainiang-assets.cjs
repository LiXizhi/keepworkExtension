'use strict';
const fs = require('node:fs');
const path = require('node:path');
const { createHash } = require('node:crypto');
const evidence = require('./ainiang-approval.cjs');
const { verifyAssetBundle, ASSET_PROFILES } = require('../../../contracts/ai-pet/asset-verifier.cjs');
const defaultRoot = path.resolve(__dirname, '../assets/ainiang');
const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const insist = (ok, reason) => { if (!ok) throw new Error(`ainiang:${reason}`); };

function readFile(root, relative, limit) {
  insist(!path.isAbsolute(relative) && !relative.includes('\\') && relative.split('/').every(p => p && p !== '.' && p !== '..'), 'path');
  let current = root;
  for (const part of relative.split('/')) {
    current = path.join(current, part);
    insist(!fs.lstatSync(current).isSymbolicLink(), 'symlink');
  }
  const stat = fs.statSync(current);
  insist(stat.isFile() && stat.size <= limit, 'file-size');
  return fs.readFileSync(current);
}

function verifyAiniangAssets(root = defaultRoot, { nowMs = Date.now() } = {}) {
  root = fs.realpathSync(root);
  const rawCatalog = readFile(root, 'catalog.json', 65536);
  insist(hash(rawCatalog) === evidence.catalogSha256, 'catalog-binding');
  const catalog = JSON.parse(rawCatalog);
  const bundledNotice = fs.readFileSync(path.resolve(__dirname, '../src-tauri/resources/ainiang-attribution.txt'), 'utf8');
  insist(bundledNotice.includes(readFile(root, 'deepseek/DEEPSEEK-LICENSE.txt', 65536).toString('utf8')), 'bundled-license-notice');
  const config = JSON.parse(fs.readFileSync(path.resolve(__dirname, '../src-tauri/tauri.conf.json'), 'utf8'));
  insist(config.bundle.resources.includes('resources/ainiang-attribution.txt'), 'license-packaging');
  const ids = Object.keys(evidence.characters);
  insist(catalog.experimentOnly === true && catalog.commit === evidence.sourceCommit, 'experiment-source');
  insist(JSON.stringify(catalog.characters.map(c => c.id)) === JSON.stringify(ids), 'catalog-ids');
  insist(fs.readdirSync(root).sort().join('|') === ['catalog.json', ...ids].sort().join('|'), 'unexpected-assets');
  let bytes = 0;
  for (const character of catalog.characters) {
    const id = character.id;
    const pin = evidence.characters[id];
    const appearanceVersion = pin.appearanceVersion ?? '1';
    const profile = pin.assetProfile ?? 'standard';
    insist(Object.hasOwn(ASSET_PROFILES, profile), 'host-profile');
    insist(character.manifest === `${id}/manifest.json`, 'manifest-path');
    const manifest = JSON.parse(readFile(root, character.manifest, 65536));
    insist(manifest.characterId === id && manifest.appearanceId === `ainiang-${id}` && manifest.characterVersion === '1' && manifest.appearanceVersion === appearanceVersion, 'identity');
    insist(manifest.mouthMode === 'prerecorded', 'experimental-mouth-mode');
    insist(hash(readFile(root, `${id}/sources.json`, 65536)) === pin.sourcesSha256, 'source-evidence-binding');
    const files = [manifest.poster, ...Object.values(manifest.poses).map(pose => pose.file)];
    const resources = new Map();
    for (const file of files) {
      insist(/^[a-z]+\.png$/.test(file.path), 'resource-path');
      resources.set(file.path, readFile(root, `${id}/${file.path}`, ASSET_PROFILES[profile].fileBytes));
    }
    const notices = id === 'deepseek' ? ['DEEPSEEK-LICENSE.txt'] : [];
    if (notices.length) insist(hash(readFile(root, `${id}/${notices[0]}`, 65536)) === pin.licenseSha256, 'license-binding');
    insist(fs.readdirSync(path.join(root, id)).sort().join('|') === ['manifest.json', 'sources.json', ...notices, ...resources.keys()].sort().join('|'), 'unexpected-character-files');
    const approval = {
      usage: evidence.usage, status: 'approved',
      identity: { appearanceId: `ainiang-${id}`, appearanceVersion, characterId: id, characterVersion: '1' },
      assetProfile: profile,
      provenance: { sourceRef: `ainiangassets:${evidence.sourceCommit}:${id}`, licenseRef: id === 'deepseek' ? 'dsh-pet-mit-video-experiment' : 'experiment-user-attested-seedance-video-only', rightsEvidenceRef: evidence.evidenceRef },
      manifestSha256: pin.manifestSha256, validUntilMs: Date.parse(evidence.reviewBefore),
    };
    const admitted = verifyAssetBundle(manifest, { approval, resources, nowMs, profile });
    for (const buffer of admitted.resources.values()) bytes += buffer.length;
  }
  return { characters: ids, bytes, usage: evidence.usage, sourceCommit: evidence.sourceCommit };
}


// Generated work sheets have separate provenance from the video-derived poses.
// Bind both filenames and bytes so Vite includes exactly the inspected sheets.
function verifyWorkActions(root = path.resolve(__dirname, '../assets/work-actions')) {
  const entries = [];
  const catalog = JSON.parse(readFile(path.dirname(root), 'work-catalog.json', 512 * 1024));
  const ids = Object.keys(evidence.characters).sort();
  const pngActions = new Set(catalog.base.map(entry => entry.id));
  const matches = (a, b) => JSON.stringify(a.slice().sort()) === JSON.stringify(b.slice().sort());
  insist(matches(Object.keys(catalog.roles), ids) && matches(fs.readdirSync(root), ids), 'work-characters');
  insist(catalog.base.length === 20 && catalog.common.length === 60, 'work-common-count');
  for (const id of ids) {
    const directory = path.join(root, id);
    insist(fs.lstatSync(directory).isDirectory(), 'work-directory');
    const personal = catalog.roles[id].actions;
    const actions = [...catalog.base, ...catalog.common, ...personal].map(entry => entry.id);
    insist(personal.length === 20 && new Set(actions).size === 100, 'work-action-count');
    insist(actions.every(action => /^[a-z][a-z0-9-]*$/.test(action)), 'work-action-id');
    const files = fs.readdirSync(directory).sort();
    insist(matches(files, actions.map(action => action + (pngActions.has(action) ? '.png' : '.webp'))), 'work-filenames');
    for (const file of files) {
      const relative = id + '/' + file;
      entries.push(relative + ' ' + hash(readFile(root, relative, 2 * 1024 * 1024)) + '\n');
    }
  }
  const sha256 = hash(entries.join(''));
  insist(sha256 === '5dcb3ea4bdf2e47392a94a6916f58bb4543045866a17c1d6977788539ecabc9e', 'work-sheet-binding');
  return { characters: ids.length, strips: entries.length, sha256 };
}

// The production atlas is a fixed 12 × 8 grid of 256 px poses. Its approved
// bytes and catalogue key are verified before a desktop or mobile build.
function verifyWorkScenes() {
  const root = path.resolve(__dirname, '../assets/work-scenes');
  const catalog = require('../assets/work-catalog.json');
  const pins = require('./work-scene-digests.json');
  const scenes = [];
  if (fs.existsSync(root)) {
    insist(!fs.lstatSync(root).isSymbolicLink(), 'work-scenes-directory');
    for (const entry of fs.readdirSync(root, { withFileTypes: true })) {
      insist(entry.isDirectory() && Object.hasOwn(catalog.roles, entry.name), 'work-scenes-character');
    }
  }
  for (const [id, role] of Object.entries(catalog.roles)) {
    const actions = new Set([...catalog.base, ...catalog.common, ...role.actions].map(a => a.id));
    const dir = path.join(root, id);
    if (!fs.existsSync(dir)) continue;
    for (const name of fs.readdirSync(dir).filter(file => file.endsWith('.webp'))) {
      const key = id + '/' + name;
      insist(actions.has(name.slice(0, -5)) && Object.hasOwn(pins, key), 'work-scene-id:' + key);
      insist(hash(readFile(root, key, 32 * 1024 * 1024)) === pins[key], 'work-scene-binding:' + key);
      scenes.push(key);
    }
  }
  insist(scenes.length === Object.keys(pins).length, 'missing-work-scenes');
  return scenes.sort();
}

module.exports = { verifyAiniangAssets, verifyWorkActions, verifyWorkScenes };
if (require.main === module) {
  try {
    const args = process.argv.slice(2);
    insist(args.length === 0 || (args.length === 2 && args[0] === '--root'), 'arguments');
    const result = verifyAiniangAssets(args[1]);
    if (!args.length) result.workActions = verifyWorkActions();
    console.log(JSON.stringify(result, null, 2));
  } catch (error) { console.error(error.message); process.exitCode = 1; }
}

'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const {
  CORE_POSES,
  transcodeCorePose,
  transcodeWorkScene,
  inspectWebpHeader,
  generateSigningKeyPair,
  signManifestV2,
  verifySignedManifestV2,
  buildBaselineManifestV2,
} = require('./prepare-cloud-pet-animations.cjs');
const { prepare } = require('./prepare-cloud-pet-gallery.cjs');

const ASSETS_ROOT = path.resolve(__dirname, '../apps/aichat-rust/assets');

test('transcodes 16x1 strip (gpt) and 4x4 grid (claude) core poses into compact Animated WebP', () => {
  const gptIdle = transcodeCorePose(ASSETS_ROOT, 'gpt', 'idle');
  assert.equal(gptIdle.width, 160);
  assert.equal(gptIdle.height, 160);
  assert.equal(gptIdle.frames, 16);
  assert.equal(gptIdle.durationMs, 4000);
  assert.equal(gptIdle.format, 'webp_anim');
  assert.match(gptIdle.sha256, /^[a-f0-9]{64}$/);
  assert.ok(gptIdle.size > 1024 && gptIdle.size < 140 * 1024, `Unexpected gpt/idle size: ${gptIdle.size}`);
  assert.equal(inspectWebpHeader(gptIdle.bytes).animated, true);

  const claudeIdle = transcodeCorePose(ASSETS_ROOT, 'claude', 'idle');
  assert.equal(claudeIdle.width, 160);
  assert.equal(claudeIdle.height, 160);
  assert.equal(claudeIdle.frames, 16);
  assert.match(claudeIdle.sha256, /^[a-f0-9]{64}$/);
  assert.ok(claudeIdle.size > 1024 && claudeIdle.size < 140 * 1024, `Unexpected claude/idle size: ${claudeIdle.size}`);
  assert.equal(inspectWebpHeader(claudeIdle.bytes).animated, true);
});

test('transcodes 12x8 work scene into compact 8fps Animated WebP quickly with fast slice pipeline', () => {
  const t0 = Date.now();
  const scene = transcodeWorkScene(ASSETS_ROOT, 'gpt', 'coding', { fps: 8 });
  const elapsedMs = Date.now() - t0;
  assert.equal(scene.width, 128);
  assert.equal(scene.height, 128);
  assert.equal(scene.frames, 48);
  assert.equal(scene.durationMs, 6000);
  assert.equal(scene.format, 'webp_anim');
  assert.equal(scene.tier, 'hot');
  assert.match(scene.sha256, /^[a-f0-9]{64}$/);
  assert.ok(scene.size < 450 * 1024, `Expected <450KB animated scene, got ${scene.size}`);
  assert.equal(inspectWebpHeader(scene.bytes).animated, true);
  assert.ok(elapsedMs < 8000, `Expected fast transcode (<8s), took ${elapsedMs}ms`);
});

test('ECDSA P-256 manifest v2 signing validates intact payload and rejects tampering', () => {
  const keys = generateSigningKeyPair();
  const manifest = buildBaselineManifestV2({
    baseUrls: ['https://cdn.keepwork.com/pet/v2/sha256/'],
    version: '2026.12.09.test',
  });
  const signed = signManifestV2(manifest, keys.privateKeyPem, 'test-key');
  const verifiedFromPem = verifySignedManifestV2(signed, keys.publicKeyPem);
  assert.ok(verifiedFromPem);
  assert.equal(verifiedFromPem.version, '2026.12.09.test');

  const verifiedFromSpki = verifySignedManifestV2(signed, keys.publicKeySpkiBase64);
  assert.ok(verifiedFromSpki);
  assert.equal(Object.keys(verifiedFromSpki.scenes).length, 900);

  // Tamper with payloadJson -> must reject
  const tampered = { ...signed, payloadJson: signed.payloadJson.replace('2026.12.09.test', '2026.12.09.evil') };
  assert.equal(verifySignedManifestV2(tampered, keys.publicKeySpkiBase64), null);

  // Wrong key -> must reject
  const otherKeys = generateSigningKeyPair();
  assert.equal(verifySignedManifestV2(signed, otherKeys.publicKeySpkiBase64), null);
});

test('prepare-cloud-pet-gallery emits pet-manifest-v2.json for android while preserving legacy files and ios isolation', () => {
  const legacy = require('./pet-scene-cloud.json');
  const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-gallery-v2-'));
  try {
    const androidOut = path.join(tmpRoot, 'android');
    prepare(androidOut, 'android', legacy);
    // Re-running on same dir must succeed (incremental Gradle build)
    prepare(androidOut, 'android', legacy);
    assert.ok(fs.existsSync(path.join(androidOut, 'docs/scene-cloud.json')));
    assert.ok(fs.existsSync(path.join(androidOut, 'docs/work-actions.html')));
    const v2Path = path.join(androidOut, 'docs/pet-manifest-v2.json');
    assert.ok(fs.existsSync(v2Path));
    const v2 = JSON.parse(fs.readFileSync(v2Path, 'utf8'));
    assert.equal(v2.schemaVersion, 2);
    assert.equal(Object.keys(v2.roles).length, 9);
    assert.equal(Object.keys(v2.scenes).length, 900);
    assert.ok(v2.roles.gpt.hotActions.length >= 8);
    assert.equal(CORE_POSES.length, 7);

    const iosOut = path.join(tmpRoot, 'ios');
    prepare(iosOut, 'ios', legacy);
    assert.ok(fs.existsSync(path.join(iosOut, 'docs/scene-cloud.json')));
    assert.ok(fs.existsSync(path.join(iosOut, 'docs/work-actions.html')));
    assert.ok(!fs.existsSync(path.join(iosOut, 'docs/pet-manifest-v2.json')));
  } finally {
    fs.rmSync(tmpRoot, { recursive: true, force: true });
  }
});

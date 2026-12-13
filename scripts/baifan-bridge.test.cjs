'use strict';

const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const http = require('node:http');
const test = require('node:test');
const {
  verifySignedManifestV2,
  fetchSignedBaifanManifestV2,
} = require('../apps/mobile-relay/src/baifanUpstream.cjs');

test('mobile-relay baifanUpstream verifies ECDSA P-256 signed manifest.v2.json and rejects tampering', async () => {
  const { privateKey, publicKey } = crypto.generateKeyPairSync('ec', { namedCurve: 'prime256v1' });
  const pubSpki = publicKey.export({ type: 'spki', format: 'der' }).toString('base64');
  const payload = {
    schemaVersion: 2,
    version: '2026.12.13',
    baseUrls: ['https://cdn.baifan.app/baifan/pet-assets/sha256/'],
    roles: { deepseek: { name: '大肥鱼 · DeepSeek', hotActions: ['coding'], poses: {} } },
    scenes: {},
  };
  const payloadJson = JSON.stringify(payload);
  const signer = crypto.createSign('SHA256');
  signer.update(payloadJson, 'utf8');
  signer.end();
  const envelope = {
    signatureAlg: 'ecdsa-p256-sha256',
    keyId: 'test-key',
    payloadJson,
    signature: signer.sign(privateKey).toString('base64'),
  };

  assert.equal(verifySignedManifestV2(envelope, pubSpki).valid, true);
  assert.equal(
    verifySignedManifestV2({ ...envelope, payloadJson: payloadJson + ' ' }, pubSpki).valid,
    false,
  );

  // Live loopback HTTP fetch test
  const server = http.createServer((req, res) => {
    res.writeHead(200, {
      'Content-Type': 'application/json',
      'X-Baifan-Asset-PublicKey-Spki': pubSpki,
    });
    res.end(JSON.stringify(envelope));
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const addr = server.address();
  try {
    const fetched = await fetchSignedBaifanManifestV2({
      controlPlaneUrl: `http://127.0.0.1:${addr.port}`,
      channel: 'community_nc',
      publicKeySpkiBase64: pubSpki,
    });
    assert.equal(fetched.manifest.schemaVersion, 2);
    assert.equal(fetched.manifest.roles.deepseek.name, '大肥鱼 · DeepSeek');
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
});

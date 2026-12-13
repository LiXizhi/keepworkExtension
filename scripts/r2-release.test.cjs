'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const http = require('node:http');
const {
  sha256Hex,
  signAwsV4,
  uploadObject,
  verifyPublicObject,
  purgeCloudflareCache,
  signManifestEnvelope,
  verifyManifestEnvelope,
} = require('./lib/r2-release.cjs');

function listen(server) {
  return new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => resolve(server.address().port));
  });
}

function close(server) {
  server.closeAllConnections?.();
  return new Promise((resolve) => server.close(resolve));
}

test('signAwsV4 produces deterministic AWS4-HMAC-SHA256 authorization headers', () => {
  const signed = signAwsV4({
    method: 'PUT',
    url: 'https://acc123.r2.cloudflarestorage.com/baifan-releases/baifan/desktop/latest-client.json',
    region: 'auto',
    service: 's3',
    accessKeyId: 'AKIA_TEST_KEY',
    secretAccessKey: 'SECRET_TEST_KEY',
    headers: { 'Content-Type': 'application/json', 'Cache-Control': 'public, max-age=60' },
    payloadHash: sha256Hex('{"version":"1.0.0"}'),
    now: new Date('2026-12-12T00:00:00.000Z'),
  });
  assert.equal(signed.amzDate, '20261212T000000Z');
  assert.match(
    signed.authorization,
    /^AWS4-HMAC-SHA256 Credential=AKIA_TEST_KEY\/20261212\/auto\/s3\/aws4_request, SignedHeaders=cache-control;content-type;host;x-amz-content-sha256;x-amz-date, Signature=[a-f0-9]{64}$/,
  );
});

test('uploadObject, verifyPublicObject, and purgeCloudflareCache work end-to-end against loopback mocks', async (t) => {
  const objects = new Map();
  const requests = [];
  const purgeCalls = [];

  const mockServer = http.createServer(async (req, res) => {
    const chunks = [];
    for await (const c of req) chunks.push(c);
    const body = Buffer.concat(chunks);
    requests.push({ method: req.method, url: req.url, headers: req.headers });

    if (req.method === 'PUT' && req.url.startsWith('/baifan-bucket/')) {
      assert.match(req.headers.authorization || '', /^AWS4-HMAC-SHA256 Credential=test-ak\//);
      const key = req.url.slice('/baifan-bucket/'.length);
      objects.set(key, { body, contentType: req.headers['content-type'] });
      res.writeHead(200, { ETag: `"${sha256Hex(body).slice(0, 16)}"` });
      res.end();
      return;
    }
    if (req.method === 'GET' && req.url.startsWith('/cdn/')) {
      const key = req.url.slice('/cdn/'.length);
      const entry = objects.get(key);
      if (!entry) {
        res.writeHead(404);
        res.end('not found');
        return;
      }
      res.writeHead(200, { 'Content-Type': entry.contentType || 'application/octet-stream' });
      res.end(entry.body);
      return;
    }
    if (req.method === 'POST' && req.url === '/cf/zones/zone-1/purge_cache') {
      assert.equal(req.headers.authorization, 'Bearer cf-token-1');
      purgeCalls.push(JSON.parse(body.toString('utf8')));
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ success: true }));
      return;
    }
    res.writeHead(404);
    res.end();
  });

  const port = await listen(mockServer);
  t.after(() => close(mockServer));

  const payload = Buffer.from(JSON.stringify({ version: '0.2.200', product: 'baifan-desktop' }));
  const uploaded = await uploadObject({
    endpoint: `http://127.0.0.1:${port}`,
    bucket: 'baifan-bucket',
    key: 'baifan/desktop/latest-client.json',
    body: payload,
    contentType: 'application/json',
    cacheControl: 'public, max-age=60',
    accessKeyId: 'test-ak',
    secretAccessKey: 'test-sk',
    publicBaseUrl: `http://127.0.0.1:${port}/cdn`,
  });

  assert.equal(uploaded.size, payload.length);
  assert.equal(uploaded.sha256, sha256Hex(payload));
  assert.equal(uploaded.publicUrl, `http://127.0.0.1:${port}/cdn/baifan/desktop/latest-client.json`);

  const verified = await verifyPublicObject({
    publicBaseUrl: `http://127.0.0.1:${port}/cdn`,
    key: 'baifan/desktop/latest-client.json',
    expectedSha256: uploaded.sha256,
    expectedSize: uploaded.size,
  });
  assert.equal(verified.sha256, uploaded.sha256);

  await assert.rejects(
    () => verifyPublicObject({
      publicBaseUrl: `http://127.0.0.1:${port}/cdn`,
      key: 'baifan/desktop/latest-client.json',
      expectedSha256: '0'.repeat(64),
    }),
    /sha256 mismatch/,
  );

  const purgeRes = await purgeCloudflareCache({
    zoneId: 'zone-1',
    apiToken: 'cf-token-1',
    urls: [uploaded.publicUrl],
    apiBase: `http://127.0.0.1:${port}/cf`,
  });
  assert.equal(purgeRes.skipped, false);
  assert.deepEqual(purgeCalls, [{ files: [uploaded.publicUrl] }]);
});

test('signManifestEnvelope and verifyManifestEnvelope enforce ECDSA P-256 integrity', () => {
  const { privateKey, publicKey } = crypto.generateKeyPairSync('ec', { namedCurve: 'prime256v1' });
  const privatePem = privateKey.export({ type: 'pkcs8', format: 'pem' });
  const publicSpkiB64 = publicKey.export({ type: 'spki', format: 'der' }).toString('base64');

  const manifest = { schemaVersion: 2, version: '2026.12.12', baseUrls: ['https://cdn.baifan.app/baifan/pet-assets'] };
  const envelope = signManifestEnvelope(manifest, privatePem);
  assert.equal(envelope.signatureAlg, 'ecdsa-p256-sha256');

  const verified = verifyManifestEnvelope(envelope, publicSpkiB64);
  assert.deepEqual(verified, manifest);

  const tampered = { ...envelope, payloadJson: JSON.stringify({ ...manifest, version: 'tampered' }) };
  assert.equal(verifyManifestEnvelope(tampered, publicSpkiB64), null);
});

'use strict';

/**
 * Zero-dependency Cloudflare R2 (S3-compatible AWS SigV4) release publisher,
 * Cloudflare CDN cache purge helper, and ECDSA P-256 signed manifest helper.
 *
 * Environment variables (when not passed explicitly):
 * - R2_ACCOUNT_ID
 * - R2_BUCKET
 * - R2_ACCESS_KEY_ID
 * - R2_SECRET_ACCESS_KEY
 * - R2_PUBLIC_BASE_URL (defaults to brand.config.json cdn.origin)
 * - CF_ZONE_ID (optional, for cache purge)
 * - CF_API_TOKEN (optional, for cache purge)
 */

const crypto = require('node:crypto');
const fs = require('node:fs');
const { loadBrandConfig } = require('./brand-config.cjs');

function sha256Hex(data) {
  return crypto.createHash('sha256').update(data).digest('hex');
}

function hmacSha256(key, data) {
  return crypto.createHmac('sha256', key).update(data).digest();
}

function encodeRfc3986(str) {
  return encodeURIComponent(str).replace(/[!'()*]/g, (c) =>
    '%' + c.charCodeAt(0).toString(16).toUpperCase()
  );
}

function canonicalUri(pathname) {
  return pathname
    .split('/')
    .map((segment) => encodeRfc3986(decodeURIComponent(segment)))
    .join('/') || '/';
}

function canonicalQuery(searchParams) {
  const pairs = [];
  for (const [k, v] of searchParams.entries()) {
    pairs.push([encodeRfc3986(k), encodeRfc3986(v)]);
  }
  pairs.sort((a, b) => (a[0] === b[0] ? (a[1] < b[1] ? -1 : a[1] > b[1] ? 1 : 0) : (a[0] < b[0] ? -1 : 1)));
  return pairs.map(([k, v]) => `${k}=${v}`).join('&');
}

function formatAmzDate(date = new Date()) {
  const iso = date.toISOString().replace(/[:-]|\.\d{3}/g, '');
  return {
    amzDate: iso,
    dateStamp: iso.slice(0, 8),
  };
}

function signAwsV4({
  method,
  url,
  region = 'auto',
  service = 's3',
  accessKeyId,
  secretAccessKey,
  headers = {},
  payloadHash,
  now = new Date(),
}) {
  if (!accessKeyId || !secretAccessKey) {
    throw new Error('R2 accessKeyId and secretAccessKey are required');
  }
  const parsed = typeof url === 'string' ? new URL(url) : url;
  const { amzDate, dateStamp } = formatAmzDate(now);
  const contentHash = payloadHash || sha256Hex('');

  const lowerHeaders = {};
  for (const [k, v] of Object.entries(headers)) {
    if (v === undefined || v === null) continue;
    lowerHeaders[k.toLowerCase().trim()] = String(v).trim().replace(/\s+/g, ' ');
  }
  lowerHeaders.host = parsed.host;
  lowerHeaders['x-amz-date'] = amzDate;
  lowerHeaders['x-amz-content-sha256'] = contentHash;

  const headerKeys = Object.keys(lowerHeaders).sort();
  const canonicalHeaders = headerKeys.map((k) => `${k}:${lowerHeaders[k]}\n`).join('');
  const signedHeaders = headerKeys.join(';');

  const canonicalRequest = [
    method.toUpperCase(),
    canonicalUri(parsed.pathname),
    canonicalQuery(parsed.searchParams),
    canonicalHeaders,
    signedHeaders,
    contentHash,
  ].join('\n');

  const credentialScope = `${dateStamp}/${region}/${service}/aws4_request`;
  const stringToSign = [
    'AWS4-HMAC-SHA256',
    amzDate,
    credentialScope,
    sha256Hex(canonicalRequest),
  ].join('\n');

  const kDate = hmacSha256(`AWS4${secretAccessKey}`, dateStamp);
  const kRegion = hmacSha256(kDate, region);
  const kService = hmacSha256(kRegion, service);
  const kSigning = hmacSha256(kService, 'aws4_request');
  const signature = crypto.createHmac('sha256', kSigning).update(stringToSign).digest('hex');

  const authorization =
    `AWS4-HMAC-SHA256 Credential=${accessKeyId}/${credentialScope}, ` +
    `SignedHeaders=${signedHeaders}, Signature=${signature}`;

  return {
    authorization,
    amzDate,
    dateStamp,
    payloadHash: contentHash,
    signedHeaders,
    signature,
    headers: {
      ...lowerHeaders,
      authorization,
    },
  };
}

function normalizeObjectKey(key) {
  const clean = String(key || '').replace(/^\/+/, '');
  if (!clean || clean.includes('..') || /[\r\n]/.test(clean)) {
    throw new Error(`Invalid R2 object key: ${key}`);
  }
  return clean;
}

function resolveR2Config(options = {}) {
  const brand = loadBrandConfig();
  const accountId = options.accountId || process.env.R2_ACCOUNT_ID || '';
  const bucket = options.bucket || process.env.R2_BUCKET || '';
  const accessKeyId = options.accessKeyId || process.env.R2_ACCESS_KEY_ID || '';
  const secretAccessKey = options.secretAccessKey || process.env.R2_SECRET_ACCESS_KEY || '';
  const publicBaseUrl = (options.publicBaseUrl || process.env.R2_PUBLIC_BASE_URL || brand.cdn.origin).replace(/\/+$/, '');
  const endpoint = (
    options.endpoint ||
    process.env.R2_ENDPOINT ||
    (accountId ? `https://${accountId}.r2.cloudflarestorage.com` : '')
  ).replace(/\/+$/, '');
  return { accountId, bucket, accessKeyId, secretAccessKey, publicBaseUrl, endpoint };
}

async function uploadObject(options) {
  const cfg = resolveR2Config(options);
  if (!cfg.endpoint) throw new Error('R2 accountId or endpoint is required');
  if (!cfg.bucket) throw new Error('R2 bucket is required');
  const key = normalizeObjectKey(options.key);
  const body = Buffer.isBuffer(options.body)
    ? options.body
    : typeof options.filePath === 'string'
      ? fs.readFileSync(options.filePath)
      : Buffer.from(String(options.body ?? ''), 'utf8');

  const sha256 = sha256Hex(body);
  const url = `${cfg.endpoint}/${encodeURIComponent(cfg.bucket)}/${key.split('/').map(encodeRfc3986).join('/')}`;
  const extraHeaders = {
    'content-type': options.contentType || 'application/octet-stream',
    'content-length': String(body.length),
  };
  if (options.cacheControl) {
    extraHeaders['cache-control'] = options.cacheControl;
  }

  const signed = signAwsV4({
    method: 'PUT',
    url,
    region: options.region || 'auto',
    service: 's3',
    accessKeyId: cfg.accessKeyId,
    secretAccessKey: cfg.secretAccessKey,
    headers: extraHeaders,
    payloadHash: sha256,
  });

  const fetchHeaders = { ...signed.headers };
  delete fetchHeaders.host; // Node fetch sets Host from URL.
  const res = await fetch(url, {
    method: 'PUT',
    headers: fetchHeaders,
    body,
  });
  if (!res.ok) {
    const errText = (await res.text().catch(() => '')).slice(0, 300);
    throw new Error(`R2 upload failed for ${key}: HTTP ${res.status}${errText ? ` (${errText})` : ''}`);
  }
  return {
    key,
    bucket: cfg.bucket,
    size: body.length,
    sha256,
    etag: res.headers.get('etag') || '',
    publicUrl: `${cfg.publicBaseUrl}/${key}`,
    status: res.status,
  };
}

async function verifyPublicObject({ publicBaseUrl, key, expectedSha256, expectedSize }) {
  const cleanKey = normalizeObjectKey(key);
  const base = (publicBaseUrl || loadBrandConfig().cdn.origin).replace(/\/+$/, '');
  const url = `${base}/${cleanKey}`;
  const res = await fetch(url, { method: 'GET', redirect: 'error' });
  if (!res.ok) {
    throw new Error(`CDN verification failed for ${url}: HTTP ${res.status}`);
  }
  const buf = Buffer.from(await res.arrayBuffer());
  const actualSha256 = sha256Hex(buf);
  if (expectedSize !== undefined && buf.length !== expectedSize) {
    throw new Error(`CDN size mismatch for ${url}: expected ${expectedSize}, got ${buf.length}`);
  }
  if (expectedSha256 && actualSha256 !== expectedSha256.toLowerCase()) {
    throw new Error(`CDN sha256 mismatch for ${url}: expected ${expectedSha256}, got ${actualSha256}`);
  }
  return { url, size: buf.length, sha256: actualSha256 };
}

async function purgeCloudflareCache({
  zoneId = process.env.CF_ZONE_ID,
  apiToken = process.env.CF_API_TOKEN,
  urls = [],
  apiBase = 'https://api.cloudflare.com/client/v4',
}) {
  if (!zoneId || !apiToken) {
    return { skipped: true, reason: 'CF_ZONE_ID or CF_API_TOKEN not configured' };
  }
  const cleanUrls = urls.filter((u) => typeof u === 'string' && /^https?:\/\//.test(u));
  if (cleanUrls.length === 0) {
    return { skipped: true, reason: 'no URLs to purge' };
  }
  const base = apiBase.replace(/\/+$/, '');
  const purged = [];
  for (let i = 0; i < cleanUrls.length; i += 30) {
    const batch = cleanUrls.slice(i, i + 30);
    const res = await fetch(`${base}/zones/${encodeURIComponent(zoneId)}/purge_cache`, {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${apiToken}`,
        'Content-Type': 'application/json',
      },
      body: JSON.stringify({ files: batch }),
    });
    const data = await res.json().catch(() => null);
    if (!res.ok || !data || data.success !== true) {
      throw new Error(`Cloudflare cache purge failed: HTTP ${res.status}`);
    }
    purged.push(...batch);
  }
  return { skipped: false, purged };
}

/**
 * Signs a pet-assets manifest JSON object with ECDSA P-256 (SHA256withECDSA DER),
 * matching Android `PetManifestStore.verifySignedEnvelope` and iOS verification.
 */
function signManifestEnvelope(payloadObj, privateKeyPem) {
  const payloadJson = typeof payloadObj === 'string' ? payloadObj : JSON.stringify(payloadObj);
  const sig = crypto.sign('sha256', Buffer.from(payloadJson, 'utf8'), {
    key: privateKeyPem,
    dsaEncoding: 'der',
  });
  return {
    signatureAlg: 'ecdsa-p256-sha256',
    payloadJson,
    signature: sig.toString('base64'),
  };
}

function verifyManifestEnvelope(envelope, publicKeySpkiBase64) {
  if (!envelope || envelope.signatureAlg !== 'ecdsa-p256-sha256') return null;
  if (typeof envelope.payloadJson !== 'string' || typeof envelope.signature !== 'string') return null;
  const derKey = Buffer.from(String(publicKeySpkiBase64 || '').trim(), 'base64');
  const keyObj = crypto.createPublicKey({ key: derKey, format: 'der', type: 'spki' });
  const valid = crypto.verify(
    'sha256',
    Buffer.from(envelope.payloadJson, 'utf8'),
    { key: keyObj, dsaEncoding: 'der' },
    Buffer.from(envelope.signature, 'base64'),
  );
  return valid ? JSON.parse(envelope.payloadJson) : null;
}

module.exports = {
  sha256Hex,
  signAwsV4,
  normalizeObjectKey,
  resolveR2Config,
  uploadObject,
  verifyPublicObject,
  purgeCloudflareCache,
  signManifestEnvelope,
  verifyManifestEnvelope,
};

'use strict';

const crypto = require('node:crypto');

/**
 * Upstream client for mobile-relay to fetch ECDSA P-256 signed manifest.v2.json
 * and proactive triggers from the unified Baifan (fan) control plane.
 */
function verifySignedManifestV2(envelope, publicKeySpkiBase64) {
    if (!envelope || envelope.signatureAlg !== 'ecdsa-p256-sha256') {
        return { valid: false, reason: 'UNSUPPORTED_ALG' };
    }
    if (typeof envelope.payloadJson !== 'string' || typeof envelope.signature !== 'string') {
        return { valid: false, reason: 'MALFORMED_ENVELOPE' };
    }
    let key;
    try {
        key = crypto.createPublicKey({
            key: Buffer.from(String(publicKeySpkiBase64 || '').trim(), 'base64'),
            format: 'der',
            type: 'spki',
        });
    } catch {
        return { valid: false, reason: 'INVALID_PUBLIC_KEY' };
    }
    const verifier = crypto.createVerify('SHA256');
    verifier.update(envelope.payloadJson, 'utf8');
    verifier.end();
    const ok = verifier.verify(key, Buffer.from(envelope.signature, 'base64'));
    if (!ok) {
        return { valid: false, reason: 'SIGNATURE_MISMATCH' };
    }
    try {
        const manifest = JSON.parse(envelope.payloadJson);
        if (manifest.schemaVersion !== 2) {
            return { valid: false, reason: 'UNEXPECTED_SCHEMA_VERSION' };
        }
        return { valid: true, manifest };
    } catch {
        return { valid: false, reason: 'INVALID_JSON' };
    }
}

async function fetchSignedBaifanManifestV2({
    controlPlaneUrl,
    channel = 'community_nc',
    publicKeySpkiBase64,
    fetchImpl = globalThis.fetch,
}) {
    const base = String(controlPlaneUrl || '').replace(/\/+$/, '');
    const url = `${base}/v1/assets/manifest?channel=${encodeURIComponent(channel)}&format=v2`;
    const res = await fetchImpl(url, { signal: AbortSignal.timeout(8000) });
    if (!res.ok) {
        throw new Error(`Control-plane manifest fetch failed (${res.status})`);
    }
    const headerKey = res.headers.get('x-baifan-asset-publickey-spki') || '';
    const pubKey = publicKeySpkiBase64 || headerKey;
    const envelope = await res.json();
    const checked = verifySignedManifestV2(envelope, pubKey);
    if (!checked.valid) {
        throw new Error(`Signed manifest verification failed: ${checked.reason}`);
    }
    return {
        envelope,
        manifest: checked.manifest,
        publicKeySpkiBase64: pubKey,
    };
}

module.exports = {
    verifySignedManifestV2,
    fetchSignedBaifanManifestV2,
};

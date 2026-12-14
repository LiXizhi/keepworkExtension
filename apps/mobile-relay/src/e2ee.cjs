'use strict';

const crypto = require('node:crypto');

const INFO_TUNNEL_AUTH = Buffer.from('baifan-cloud-tunnel-auth-v1', 'utf8');
const INFO_TUNNEL_E2EE = Buffer.from('baifan-cloud-tunnel-e2ee-v1', 'utf8');

/**
 * RFC 5869 HKDF-SHA256 32-byte key derivation — bit-identical to
 * `apps/ai-pet-mobile-rust/src/e2ee.rs::hkdf_sha256_32`.
 */
function hkdfSha256_32(ikm, salt, info) {
    const ikmBuf = Buffer.isBuffer(ikm) ? ikm : Buffer.from(String(ikm), 'utf8');
    const saltBuf = Buffer.isBuffer(salt) ? salt : Buffer.from(String(salt), 'utf8');
    const infoBuf = Buffer.isBuffer(info) ? info : Buffer.from(String(info), 'utf8');
    const actualSalt = saltBuf.length === 0 ? Buffer.alloc(32, 0) : saltBuf;
    return Buffer.from(crypto.hkdfSync('sha256', ikmBuf, actualSalt, infoBuf, 32));
}

function deriveTunnelKeys(pairingToken, deviceId) {
    const token = String(pairingToken || '').trim();
    const dev = String(deviceId || '').trim();
    if (token.length < 24 || !dev) {
        throw new Error('deriveTunnelKeys requires pairingToken (>=24 chars) and deviceId');
    }
    const authKey = hkdfSha256_32(token, dev, INFO_TUNNEL_AUTH);
    const e2eeKey = hkdfSha256_32(token, dev, INFO_TUNNEL_E2EE);
    return {
        authKey,
        authKeyHex: authKey.toString('hex'),
        e2eeKey,
        e2eeKeyHex: e2eeKey.toString('hex'),
    };
}

function encryptEnvelope(plainValue, e2eeKey) {
    if (!Buffer.isBuffer(e2eeKey) || e2eeKey.length !== 32) {
        throw new Error('e2eeKey must be a 32-byte Buffer');
    }
    const plainBytes = Buffer.isBuffer(plainValue)
        ? plainValue
        : Buffer.from(JSON.stringify(plainValue), 'utf8');
    const nonce = crypto.randomBytes(12);
    const cipher = crypto.createCipheriv('aes-256-gcm', e2eeKey, nonce);
    const ciphertext = Buffer.concat([cipher.update(plainBytes), cipher.final()]);
    const tag = cipher.getAuthTag();
    return {
        v: 1,
        nonce: nonce.toString('base64'),
        ciphertext: ciphertext.toString('base64'),
        tag: tag.toString('base64'),
    };
}

function decryptEnvelope(envelope, e2eeKey) {
    if (!Buffer.isBuffer(e2eeKey) || e2eeKey.length !== 32) {
        throw new Error('e2eeKey must be a 32-byte Buffer');
    }
    if (!envelope || typeof envelope !== 'object' || envelope.v !== 1) {
        throw new Error('Unsupported E2EE envelope version');
    }
    const nonce = Buffer.from(String(envelope.nonce || ''), 'base64');
    const ciphertext = Buffer.from(String(envelope.ciphertext || ''), 'base64');
    const tag = Buffer.from(String(envelope.tag || ''), 'base64');
    if (nonce.length !== 12 || tag.length !== 16) {
        throw new Error('Invalid AES-256-GCM nonce or auth tag length');
    }
    const decipher = crypto.createDecipheriv('aes-256-gcm', e2eeKey, nonce);
    decipher.setAuthTag(tag);
    const plain = Buffer.concat([decipher.update(ciphertext), decipher.final()]);
    return JSON.parse(plain.toString('utf8'));
}

module.exports = {
    INFO_TUNNEL_AUTH,
    INFO_TUNNEL_E2EE,
    hkdfSha256_32,
    deriveTunnelKeys,
    encryptEnvelope,
    decryptEnvelope,
};

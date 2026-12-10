'use strict';

const cp = require('node:child_process');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

function isPrivateLanIpv4(ip) {
    if (typeof ip !== 'string') return false;
    const parts = ip.split('.').map(Number);
    if (parts.length !== 4 || parts.some((n) => !Number.isInteger(n) || n < 0 || n > 255)) return false;
    const [a, b] = parts;
    if (a === 10) return true;
    if (a === 172 && b >= 16 && b <= 31) return true;
    if (a === 192 && b === 168) return true;
    return false;
}

function listPrivateLanIps() {
    const interfaces = os.networkInterfaces();
    const candidates = [];
    for (const [name, addrs] of Object.entries(interfaces)) {
        if (!Array.isArray(addrs)) continue;
        for (const addr of addrs) {
            if (!addr || addr.family !== 'IPv4' || addr.internal) continue;
            if (!isPrivateLanIpv4(addr.address)) continue;
            const preferred = /^(en0|en1|wlan0|wifi|wi-fi)/i.test(name) ? 0 : 1;
            candidates.push({ name, address: addr.address, preferred });
        }
    }
    candidates.sort((a, b) => a.preferred - b.preferred || a.name.localeCompare(b.name));
    const unique = [];
    for (const item of candidates) {
        if (!unique.includes(item.address)) unique.push(item.address);
    }
    return unique;
}

function resolveLanBindHost(configuredHost) {
    const raw = String(configuredHost || 'auto').trim();
    if (!raw || raw.toLowerCase() === 'auto') {
        const ips = listPrivateLanIps();
        return ips[0] || null;
    }
    if (raw === '127.0.0.1' || raw === 'localhost' || isPrivateLanIpv4(raw)) {
        return raw;
    }
    throw new Error(`Refusing non-private LAN bind host: ${raw}`);
}

function fingerprintFromCertPem(certPem) {
    const x509 = new crypto.X509Certificate(certPem);
    return x509.fingerprint256.replace(/:/g, '').toLowerCase();
}

function certValidFor(certPem, minDaysRemaining = 30) {
    try {
        const x509 = new crypto.X509Certificate(certPem);
        const expiresAt = Date.parse(x509.validTo);
        if (!Number.isFinite(expiresAt)) return false;
        return expiresAt - Date.now() > minDaysRemaining * 24 * 60 * 60 * 1000;
    } catch {
        return false;
    }
}

function ensureLanCertificate({ certDir, hostName, sanIps = [] }) {
    fs.mkdirSync(certDir, { recursive: true, mode: 0o700 });
    const certPath = path.join(certDir, 'mobile-relay-lan.crt');
    const keyPath = path.join(certDir, 'mobile-relay-lan.key');

    if (fs.existsSync(certPath) && fs.existsSync(keyPath)) {
        try {
            const certPem = fs.readFileSync(certPath, 'utf8');
            const keyPem = fs.readFileSync(keyPath, 'utf8');
            if (certValidFor(certPem, 30) && keyPem.includes('PRIVATE KEY')) {
                return {
                    certPath,
                    keyPath,
                    certPem,
                    keyPem,
                    certSha256: fingerprintFromCertPem(certPem),
                };
            }
        } catch {
            // Regenerate below if corrupted.
        }
    }

    const cleanHost = String(hostName || os.hostname() || 'keepwork-host')
        .replace(/[^a-zA-Z0-9.-]/g, '-')
        .slice(0, 60) || 'keepwork-host';
    const sanEntries = ['DNS:localhost', `DNS:${cleanHost}`, 'IP:127.0.0.1'];
    if (!cleanHost.endsWith('.local')) sanEntries.push(`DNS:${cleanHost}.local`);
    for (const ip of sanIps) {
        if (isPrivateLanIpv4(ip) && !sanEntries.includes(`IP:${ip}`)) {
            sanEntries.push(`IP:${ip}`);
        }
    }

    const tmpKey = `${keyPath}.${process.pid}.tmp`;
    const tmpCert = `${certPath}.${process.pid}.tmp`;
    try {
        cp.execFileSync('openssl', [
            'req', '-x509', '-newkey', 'ec',
            '-pkeyopt', 'ec_paramgen_curve:prime256v1',
            '-nodes',
            '-keyout', tmpKey,
            '-out', tmpCert,
            '-days', '825',
            '-subj', `/CN=${cleanHost}`,
            '-addext', `subjectAltName=${sanEntries.join(',')}`,
            '-addext', 'basicConstraints=critical,CA:FALSE',
            '-addext', 'keyUsage=critical,digitalSignature,keyEncipherment',
            '-addext', 'extendedKeyUsage=serverAuth',
        ], { stdio: ['ignore', 'ignore', 'pipe'], timeout: 15000 });

        fs.chmodSync(tmpKey, 0o600);
        fs.chmodSync(tmpCert, 0o600);
        fs.renameSync(tmpKey, keyPath);
        fs.renameSync(tmpCert, certPath);
    } catch (err) {
        try { fs.unlinkSync(tmpKey); } catch { /* ignore */ }
        try { fs.unlinkSync(tmpCert); } catch { /* ignore */ }
        const stderr = err && err.stderr ? String(err.stderr).trim() : '';
        throw new Error(`Failed to generate LAN TLS certificate via openssl: ${stderr || err.message}`);
    }

    const certPem = fs.readFileSync(certPath, 'utf8');
    const keyPem = fs.readFileSync(keyPath, 'utf8');
    return {
        certPath,
        keyPath,
        certPem,
        keyPem,
        certSha256: fingerprintFromCertPem(certPem),
    };
}

module.exports = {
    isPrivateLanIpv4,
    listPrivateLanIps,
    resolveLanBindHost,
    fingerprintFromCertPem,
    ensureLanCertificate,
};

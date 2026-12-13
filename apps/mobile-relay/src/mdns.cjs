'use strict';

const cp = require('node:child_process');
const fs = require('node:fs');
const { loadBrandConfig } = require('../../../scripts/lib/brand-config.cjs');

const BRAND = loadBrandConfig();
const SERVICE_TYPE = BRAND.local.mdnsServiceType;

/**
 * Advertises the LAN TLS relay over Bonjour / mDNS (zero npm dependencies on macOS via /usr/bin/dns-sd).
 * TXT records only publish public discovery metadata (deviceId, hostName, certSha256) - never tokens or codes.
 */
function startMdnsAdvertisement({ serviceName, port, deviceId, hostName, certSha256 }) {
    if (process.platform !== 'darwin' || !fs.existsSync('/usr/bin/dns-sd')) {
        return {
            active: false,
            reason: 'mDNS auto-advertisement is only built-in on macOS (/usr/bin/dns-sd)',
            stop() {},
        };
    }

    const cleanName = String(serviceName || hostName || 'Baifan-Mac')
        .replace(/\.local$/i, '')
        .replace(/[^\w .-]/g, '')
        .trim()
        .slice(0, 48) || 'Baifan-Mac';
    const cleanHost = String(hostName || cleanName).replace(/[\r\n]/g, '').slice(0, 64);
    const args = [
        '-R',
        cleanName,
        SERVICE_TYPE,
        'local',
        String(port),
        'v=1',
        `id=${String(deviceId || '')}`,
        `host=${cleanHost}`,
        `cert=${String(certSha256 || '').toLowerCase()}`,
    ];

    let child;
    try {
        child = cp.spawn('/usr/bin/dns-sd', args, {
            stdio: ['ignore', 'ignore', 'ignore'],
        });
    } catch (err) {
        return { active: false, reason: err.message, stop() {} };
    }

    let stopped = false;
    child.on('error', () => { /* non-fatal */ });

    return {
        active: true,
        serviceType: SERVICE_TYPE,
        serviceName: cleanName,
        stop() {
            if (stopped) return;
            stopped = true;
            try {
                child.kill('SIGTERM');
            } catch {
                // ignore
            }
        },
    };
}

module.exports = {
    SERVICE_TYPE,
    startMdnsAdvertisement,
};

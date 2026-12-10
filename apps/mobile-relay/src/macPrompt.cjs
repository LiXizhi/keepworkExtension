'use strict';

const cp = require('node:child_process');
const fs = require('node:fs');

const APPLESCRIPT_DIALOG = [
    'on run argv',
    '    set dlgTitle to item 1 of argv',
    '    set dlgBody to item 2 of argv',
    '    set denyLabel to item 3 of argv',
    '    set allowLabel to item 4 of argv',
    '    set timeoutSec to (item 5 of argv) as integer',
    '    try',
    '        tell me to activate',
    '        set res to display dialog dlgBody with title dlgTitle buttons {denyLabel, allowLabel} default button allowLabel cancel button denyLabel giving up after timeoutSec with icon note',
    '        if gave up of res then',
    '            return "EXPIRED"',
    '        else if button returned of res is allowLabel then',
    '            return "APPROVED"',
    '        else',
    '            return "DENIED"',
    '        end if',
    '    on error number -128',
    '        return "DENIED"',
    '    end try',
    'end run',
].join('\n');

function isInteractivePromptSupported() {
    return process.platform === 'darwin' && fs.existsSync('/usr/bin/osascript');
}

function sanitizeClientName(raw) {
    const cleaned = String(raw || '')
        .replace(/[\r\n\t\x00-\x1f\x7f]/g, ' ')
        .replace(/\s+/g, ' ')
        .trim()
        .slice(0, 48);
    return cleaned || 'Android 手机';
}

function formatVerifyCode(code) {
    const clean = String(code || '').replace(/\D/g, '').slice(0, 6);
    if (clean.length === 6) return `${clean.slice(0, 3)} ${clean.slice(3)}`;
    return clean;
}

/**
 * Shows a native macOS AirDrop-style pairing confirmation dialog.
 * All dynamic text is passed via osascript argv (never string-interpolated into script source).
 *
 * Returns { promise: Promise<{ outcome: 'approved'|'denied'|'expired'|'error', error?: string }>, cancel: () => void }.
 */
function promptPairingApproval({ clientName, clientIp, verifyCode, hostName, timeoutSeconds = 60 }) {
    if (!isInteractivePromptSupported()) {
        return {
            promise: Promise.resolve({ outcome: 'error', error: 'Interactive approval dialog is only supported on macOS' }),
            cancel() {},
        };
    }

    const safeClient = sanitizeClientName(clientName);
    const safeIp = String(clientIp || '').replace(/[^0-9a-fA-F.:]/g, '').slice(0, 45) || '局域网设备';
    const safeHost = sanitizeClientName(hostName || '本机 Mac');
    const spacedCode = formatVerifyCode(verifyCode);
    const clampedTimeout = Math.max(5, Math.min(180, Math.round(Number(timeoutSeconds) || 60)));

    const title = 'Keepwork 手机桌宠请求配对';
    const body = [
        `设备：${safeClient}（${safeIp}）`,
        `目标：${safeHost}`,
        '',
        `核对码：${spacedCode}`,
        '',
        '请确认手机屏幕上显示相同的 6 位核对码。',
        '允许后该手机将通过 Wi-Fi 固定证书 HTTPS 直连本机 Agent。',
    ].join('\n');

    let child;
    let settled = false;
    let canceled = false;

    const promise = new Promise((resolve) => {
        const done = (result) => {
            if (settled) return;
            settled = true;
            resolve(result);
        };

        try {
            child = cp.spawn('/usr/bin/osascript', [
                '-e', APPLESCRIPT_DIALOG,
                '--',
                title,
                body,
                '拒绝',
                '允许连接',
                String(clampedTimeout),
            ], {
                stdio: ['ignore', 'pipe', 'pipe'],
            });
        } catch (err) {
            done({ outcome: 'error', error: err.message || 'Failed to spawn osascript' });
            return;
        }

        let stdout = '';
        let stderr = '';
        child.stdout.setEncoding('utf8');
        child.stderr.setEncoding('utf8');
        child.stdout.on('data', (chunk) => { stdout += chunk; });
        child.stderr.on('data', (chunk) => { stderr += chunk; });

        const hardTimer = setTimeout(() => {
            try { child.kill('SIGTERM'); } catch { /* ignore */ }
            done({ outcome: 'expired' });
        }, (clampedTimeout + 5) * 1000);
        hardTimer.unref();

        child.on('error', (err) => {
            clearTimeout(hardTimer);
            done({ outcome: 'error', error: err.message });
        });

        child.on('close', (code) => {
            clearTimeout(hardTimer);
            if (canceled) {
                done({ outcome: 'denied', error: 'Canceled by client' });
                return;
            }
            const out = stdout.trim();
            if (out === 'APPROVED') return done({ outcome: 'approved' });
            if (out === 'EXPIRED') return done({ outcome: 'expired' });
            if (out === 'DENIED') return done({ outcome: 'denied' });
            if (code !== 0) {
                return done({ outcome: 'error', error: stderr.trim() || `osascript exited with code ${code}` });
            }
            return done({ outcome: 'denied' });
        });
    });

    return {
        promise,
        cancel() {
            canceled = true;
            if (child && !child.killed) {
                try { child.kill('SIGTERM'); } catch { /* ignore */ }
            }
        },
    };
}

module.exports = {
    APPLESCRIPT_DIALOG,
    isInteractivePromptSupported,
    sanitizeClientName,
    formatVerifyCode,
    promptPairingApproval,
};

// Run from the repository root with KEEPWORK_MCP_TEST_BIN pointing at the
// local Windows Rust helper. No desktop access unless --live is explicit.
// Use the same persona routes as Keepwork, never the user's active binding.
const fs = require('node:fs');
const path = require('node:path');
const { randomBytes } = require('node:crypto');
const { setTimeout: wait } = require('node:timers/promises');
const { startRust } = require('./contract/harness.cjs');

async function main() {
    const live = process.argv.includes('--live');
    if (process.platform !== 'win32' || !process.env.KEEPWORK_MCP_TEST_BIN) {
        throw Error('Point KEEPWORK_MCP_TEST_BIN at a Windows build of the Rust helper.');
    }
    const daemon = await startRust({ requireAuth: true, env: { KEEPWORK_WECHAT_UIA_ONLY: '1' } });
    try {
        const token = fs.readFileSync(path.join(daemon.home, '.keepwork-mcp', 'token'), 'utf8').trim();
        const headers = { origin: daemon.base, 'x-agent-owner': randomBytes(16).toString('hex'),
            authorization: 'Bearer ' + token, 'content-type': 'application/json' };
        const call = async (route, body) => {
            const r = await fetch(daemon.base + '/agents/personas' + route, {
                method: body ? 'POST' : 'GET', headers, body: JSON.stringify(body),
                signal: AbortSignal.timeout(140000),
            });
            // Never print response bodies, session names, keys, or account data.
            if (!r.ok) throw Error('Request failed: ' + r.status);
            return r.json();
        };
        const id = 'uia-check';
        await call('', { id, name: 'UIA 只读诊断', executor: 'auto' });
        const route = '/' + id + '/wechat';
        const initial = await call(route);
        if (initial.windowsConnectVersion !== 1 || initial.windowsDirectoryVersion !== 1 ||
            initial.windowsSendGrantVersion != null || initial.windowsOcrInboxVersion != null ||
            initial.windowsTargetDraftVersion != null || initial.status !== '未绑定') {
            throw Error('Expected an isolated, unbound UIA-only Windows helper.');
        }
        console.log('UIA only, isolated helper ready.');
        if (!live) return;
        // Session list only. No sending, opening conversations, history, or image requests.
        for (let n = 0; n < 12; n++) {
            if (n) await wait(4000);
            const start = Date.now();
            const view = await call(route, {
                action: n ? 'check-windows' : 'connect-windows', directoryVersion: 1,
            });
            if (view.windowsOcrInboxGranted || view.windowsSendVersion ||
                view.windowsChatReadGranted || view.status === '仅可预览会话') {
                throw Error('Unexpected capability or OCR fallback.');
            }
            const result = view.status === '已连接' ? (view.rows?.length ? 'connected' : 'empty-view')
                : view.windowsNotice?.includes('UIA 只读诊断') ? 'list-unavailable'
                : view.status?.includes('已关闭或更换') ? 'expired' : 'unavailable';
            console.log(JSON.stringify({ sample: n + 1, result, elapsedMs: Date.now() - start,
                visible: Array.isArray(view.rows) ? view.rows.length : null }));
            if (result === 'expired') break;
        }
    } finally {
        await daemon.stop();
    }
}

main().catch(error => {
    console.error('UIA check stopped.', error.message);
    process.exitCode = 1;
});

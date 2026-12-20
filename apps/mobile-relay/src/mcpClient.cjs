'use strict';

const http = require('node:http');
const { readMcpToken } = require('./config.cjs');
const { loadBrandConfig } = require('../../../scripts/lib/brand-config.cjs');

const BRAND = loadBrandConfig();
const TRUSTED_ORIGIN = new URL(BRAND.web.chatEntryUrl).origin;
const MCP_SERVICE_NAME = BRAND.local.mcpServiceName;

class McpUpstreamError extends Error {
    constructor(message, { status = 502, code = 'UPSTREAM_ERROR', acceptanceUnknown = false } = {}) {
        super(message);
        this.name = 'McpUpstreamError';
        this.status = status;
        this.code = code;
        this.acceptanceUnknown = Boolean(acceptanceUnknown);
    }
}

class McpClient {
    constructor(config) {
        this.config = config;
        this.baseUrl = new URL(config.mcpUrl);
    }

    _headers(extra = {}) {
        const headers = {
            Origin: TRUSTED_ORIGIN,
            'X-Agent-Owner': this.config.agentOwnerKey,
            ...extra,
        };
        const token = readMcpToken(this.config);
        if (token) {
            headers.Authorization = `Bearer ${token}`;
        }
        return headers;
    }

    requestJson(method, reqPath, body = undefined, timeoutMs = 30000) {
        return new Promise((resolve, reject) => {
            const payload = body !== undefined ? Buffer.from(JSON.stringify(body), 'utf8') : null;
            const headers = this._headers(
                payload
                    ? { 'Content-Type': 'application/json', 'Content-Length': String(payload.length) }
                    : {}
            );
            const req = http.request(
                {
                    protocol: this.baseUrl.protocol,
                    hostname: this.baseUrl.hostname,
                    port: this.baseUrl.port,
                    method,
                    path: reqPath,
                    headers,
                },
                (res) => {
                    const chunks = [];
                    let total = 0;
                    res.on('error', () => reject(new McpUpstreamError('Incomplete MCP response', {
                        status: 502,
                        code: 'INCOMPLETE_RESPONSE',
                        acceptanceUnknown: method === 'POST',
                    })));
                    res.on('data', (chunk) => {
                        total += chunk.length;
                        if (total > 8 * 1024 * 1024) {
                            req.destroy(new Error('Upstream response exceeded 8 MiB'));
                            return;
                        }
                        chunks.push(chunk);
                    });
                    res.on('end', () => {
                        const raw = Buffer.concat(chunks).toString('utf8');
                        let parsed = null;
                        if (raw) {
                            try {
                                parsed = JSON.parse(raw);
                            } catch {
                                parsed = null;
                            }
                        }
                        const status = res.statusCode || 502;
                        if (status >= 200 && status < 300) {
                            resolve(parsed ?? {});
                            return;
                        }
                        const msg = (parsed && parsed.error) || `Upstream HTTP ${status}`;
                        const code = (parsed && parsed.code) || (status === 401 || status === 403 ? 'MCP_AUTH_ERROR' : 'UPSTREAM_ERROR');
                        reject(new McpUpstreamError(String(msg), {
                            status,
                            code: String(code),
                            acceptanceUnknown: Boolean(parsed && parsed.acceptanceUnknown),
                        }));
                    });
                }
            );
            req.setTimeout(timeoutMs, () => {
                req.destroy(new McpUpstreamError(`${MCP_SERVICE_NAME} request timed out`, {
                    status: 504,
                    code: 'UPSTREAM_TIMEOUT',
                    acceptanceUnknown: method === 'POST',
                }));
            });
            req.on('error', (err) => {
                if (err instanceof McpUpstreamError) {
                    reject(err);
                    return;
                }
                const offline = err && (err.code === 'ECONNREFUSED' || err.code === 'ECONNRESET' || err.code === 'ENOENT');
                reject(new McpUpstreamError(
                    offline ? `${MCP_SERVICE_NAME} daemon is offline on 127.0.0.1` : (err.message || 'Upstream connection failed'),
                    {
                        status: offline ? 503 : 502,
                        code: offline ? 'DAEMON_OFFLINE' : 'UPSTREAM_ERROR',
                        // A reset may occur after the daemon consumed the POST.
                        acceptanceUnknown: method === 'POST' && !['ECONNREFUSED', 'ENOENT'].includes(err?.code),
                    }
                ));
            });
            if (payload) req.write(payload);
            req.end();
        });
    }

    async health({ timeoutMs = 5000, retries = 1 } = {}) {
        let lastErr = null;
        for (let attempt = 0; attempt <= retries; attempt += 1) {
            try {
                const data = await this.requestJson('GET', '/health', undefined, timeoutMs);
                return { online: true, data };
            } catch (err) {
                lastErr = err;
                const retryable = err && (err.code === 'UPSTREAM_TIMEOUT' || err.code === 'UPSTREAM_ERROR');
                if (!retryable || attempt >= retries) break;
                await new Promise((resolve) => setTimeout(resolve, 250));
            }
        }
        return {
            online: false,
            error: lastErr ? lastErr.message : `${MCP_SERVICE_NAME} daemon is offline on 127.0.0.1`,
            code: (lastErr && lastErr.code) || 'DAEMON_OFFLINE',
        };
    }

    backends({ probe = 'executable', backend = '', refresh = false } = {}) {
        const params = new URLSearchParams();
        if (probe && !backend) params.set('probe', probe);
        if (backend) params.set('backend', backend);
        if (refresh) params.set('refresh', '1');
        const qs = params.toString();
        return this.requestJson('GET', `/agents/backends${qs ? `?${qs}` : ''}`, undefined, backend ? 35000 : 10000);
    }

    listSessions(cursor = 0) {
        return this.requestJson('GET', `/agents/sessions?cursor=${encodeURIComponent(String(cursor))}`);
    }

    listAgentAccounts() {
        return this.requestJson('GET', '/agents/codex/accounts', undefined, 10000);
    }

    listNativeSessions(backend = 'codex', { limit = 40 } = {}) {
        const qs = new URLSearchParams({ limit: String(limit) }).toString();
        return this.requestJson('GET', `/agents/native-sessions/${encodeURIComponent(backend)}?${qs}`, undefined, 15000);
    }

    openNativeSession(backend, threadId) {
        return this.requestJson(
            'GET',
            `/agents/native-sessions/${encodeURIComponent(backend)}/${encodeURIComponent(threadId)}`,
            undefined,
            25000
        );
    }

    createSession(payload, { useAccountRoute = false, useApprovalRoute = false } = {}) {
        const reqPath = useAccountRoute && useApprovalRoute
            ? '/agents/account-approval-sessions'
            : (useAccountRoute
                ? '/agents/account-sessions'
                : (useApprovalRoute ? '/agents/approval-sessions' : '/agents/sessions'));
        return this.requestJson('POST', reqPath, payload, 35000);
    }

    getSession(id, { useAccountRoute = false } = {}) {
        const prefix = useAccountRoute ? '/agents/account-sessions' : '/agents/sessions';
        return this.requestJson('GET', `${prefix}/${encodeURIComponent(id)}`);
    }

    syncSession(id, { useAccountRoute = false } = {}) {
        const prefix = useAccountRoute ? '/agents/account-sessions' : '/agents/sessions';
        return this.requestJson('POST', `${prefix}/${encodeURIComponent(id)}/sync`, {}, 35000);
    }

    sendTurn(id, payload, { useAccountRoute = false, useApprovalRoute = false } = {}) {
        const prefix = useAccountRoute ? '/agents/account-sessions' : '/agents/sessions';
        const suffix = useApprovalRoute ? 'approval-turns' : 'turns';
        return this.requestJson('POST', `${prefix}/${encodeURIComponent(id)}/${suffix}`, payload, 35000);
    }

    interruptSession(id, { useAccountRoute = false } = {}) {
        const prefix = useAccountRoute ? '/agents/account-sessions' : '/agents/sessions';
        return this.requestJson('POST', `${prefix}/${encodeURIComponent(id)}/interrupt`, {}, 15000);
    }

    respondSession(id, payload, { useAccountRoute = false } = {}) {
        const prefix = useAccountRoute ? '/agents/account-sessions' : '/agents/sessions';
        return this.requestJson('POST', `${prefix}/${encodeURIComponent(id)}/respond`, payload, 15000);
    }

    macStatus() {
        return this.requestJson('GET', '/mac/status', undefined, 10000);
    }

    macApps() {
        return this.requestJson('GET', '/mac/apps', undefined, 10000);
    }

    macScreenshot(payload = {}) {
        return this.requestJson('POST', '/mac/screenshot', payload, 20000);
    }

    macAction(payload) {
        return this.requestJson('POST', '/mac/actions', payload, 30000);
    }

    macRespondApproval(id, payload) {
        return this.requestJson('POST', `/mac/approvals/${encodeURIComponent(id)}/respond`, payload, 30000);
    }

    macStop(payload = {}) {
        return this.requestJson('POST', '/mac/stop', payload, 10000);
    }

    macResume() {
        return this.requestJson('POST', '/mac/resume', {}, 10000);
    }

    macSetScreenshotPermission(payload) {
        return this.requestJson('POST', '/admin/screenshot-permission', payload, 10000);
    }

    openMacEventStream({ onEvent, onHeartbeat, onError, onClose }) {
        const req = http.request(
            {
                protocol: this.baseUrl.protocol,
                hostname: this.baseUrl.hostname,
                port: this.baseUrl.port,
                method: 'GET',
                path: '/mac/events',
                headers: this._headers({ Accept: 'application/x-ndjson' }),
            },
            (res) => {
                const status = res.statusCode || 502;
                if (status < 200 || status >= 300) {
                    const chunks = [];
                    res.on('data', (c) => chunks.push(c));
                    res.on('end', () => {
                        let msg = `Upstream Mac event stream HTTP ${status}`;
                        try {
                            const parsed = JSON.parse(Buffer.concat(chunks).toString('utf8'));
                            if (parsed && parsed.error) msg = String(parsed.error);
                        } catch { /* ignore */ }
                        onError?.(new McpUpstreamError(msg, { status }));
                    });
                    return;
                }
                let buffer = '';
                res.setEncoding('utf8');
                res.on('data', (chunk) => {
                    buffer += chunk;
                    if (buffer.length > 8 * 1024 * 1024) {
                        req.destroy(new Error('Upstream Mac event line too large'));
                        return;
                    }
                    let idx;
                    while ((idx = buffer.indexOf('\n')) !== -1) {
                        const line = buffer.slice(0, idx).trim();
                        buffer = buffer.slice(idx + 1);
                        if (!line) {
                            onHeartbeat?.();
                            continue;
                        }
                        try {
                            const packet = JSON.parse(line);
                            onEvent?.(packet);
                        } catch {
                            // Ignore malformed frame.
                        }
                    }
                });
                res.on('end', () => onClose?.());
                res.on('error', (err) => onError?.(err));
            }
        );
        req.on('error', (err) => {
            const offline = err && (err.code === 'ECONNREFUSED' || err.code === 'ENOENT');
            onError?.(new McpUpstreamError(
                offline ? `${MCP_SERVICE_NAME} daemon is offline on 127.0.0.1` : (err.message || 'Mac stream error'),
                { status: offline ? 503 : 502, code: offline ? 'DAEMON_OFFLINE' : 'UPSTREAM_ERROR' }
            ));
        });
        req.end();
        return () => {
            try {
                req.destroy();
            } catch { /* ignore */ }
        };
    }

    openEventStream(id, { onSnapshot, onHeartbeat, onError, onClose }, { useAccountRoute = false } = {}) {
        const prefix = useAccountRoute ? '/agents/account-sessions' : '/agents/sessions';
        const req = http.request(
            {
                protocol: this.baseUrl.protocol,
                hostname: this.baseUrl.hostname,
                port: this.baseUrl.port,
                method: 'GET',
                path: `${prefix}/${encodeURIComponent(id)}/events`,
                headers: this._headers({ Accept: 'application/x-ndjson' }),
            },
            (res) => {
                const status = res.statusCode || 502;
                if (status < 200 || status >= 300) {
                    const chunks = [];
                    res.on('data', (c) => chunks.push(c));
                    res.on('end', () => {
                        let msg = `Upstream stream HTTP ${status}`;
                        try {
                            const parsed = JSON.parse(Buffer.concat(chunks).toString('utf8'));
                            if (parsed && parsed.error) msg = String(parsed.error);
                        } catch { /* ignore */ }
                        onError?.(new McpUpstreamError(msg, { status }));
                    });
                    return;
                }
                let buffer = '';
                res.setEncoding('utf8');
                res.on('data', (chunk) => {
                    buffer += chunk;
                    if (buffer.length > 8 * 1024 * 1024) {
                        req.destroy(new Error('Upstream event line too large'));
                        return;
                    }
                    let idx;
                    while ((idx = buffer.indexOf('\n')) !== -1) {
                        const line = buffer.slice(0, idx).trim();
                        buffer = buffer.slice(idx + 1);
                        if (!line) {
                            onHeartbeat?.();
                            continue;
                        }
                        try {
                            const packet = JSON.parse(line);
                            onSnapshot?.(packet);
                        } catch {
                            // Ignore malformed upstream frame rather than crashing stream.
                        }
                    }
                });
                res.on('end', () => onClose?.());
                res.on('error', (err) => onError?.(err));
            }
        );
        req.on('error', (err) => {
            const offline = err && (err.code === 'ECONNREFUSED' || err.code === 'ENOENT');
            onError?.(new McpUpstreamError(
                offline ? `${MCP_SERVICE_NAME} daemon is offline on 127.0.0.1` : (err.message || 'Stream error'),
                { status: offline ? 503 : 502, code: offline ? 'DAEMON_OFFLINE' : 'UPSTREAM_ERROR' }
            ));
        });
        req.end();
        return () => {
            try {
                req.destroy();
            } catch { /* ignore */ }
        };
    }
}

module.exports = {
    TRUSTED_ORIGIN,
    McpUpstreamError,
    McpClient,
};

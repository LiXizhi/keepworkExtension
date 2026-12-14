#!/usr/bin/env node
'use strict';

const cp = require('node:child_process');
const fs = require('node:fs');
const http = require('node:http');
const path = require('node:path');
const {
    defaultConfigPath,
    initConfig,
    loadConfig,
    resolveWorkspaceById,
} = require('./config.cjs');
const { McpClient } = require('./mcpClient.cjs');
const { createRelayServer } = require('./server.cjs');
const { ensureLanCertificate, listPrivateLanIps, resolveLanBindHost } = require('./lanTls.cjs');
const {
    installLaunchAgents,
    uninstallLaunchAgents,
    launchAgentsStatus,
} = require('./launchAgent.cjs');

function parseArgs(argv) {
    const command = argv[0] && !argv[0].startsWith('-') ? argv[0] : 'start';
    const args = command === argv[0] ? argv.slice(1) : argv;
    const opts = { workspaces: [], positionals: [] };
    for (let i = 0; i < args.length; i += 1) {
        const arg = args[i];
        const next = () => {
            if (i + 1 >= args.length) throw new Error(`Missing value for ${arg}`);
            i += 1;
            return args[i];
        };
        if (arg === '--config') opts.configPath = next();
        else if (arg === '--port') opts.listenPort = Number(next());
        else if (arg === '--host') opts.listenHost = next();
        else if (arg === '--mcp-url') opts.mcpUrl = next();
        else if (arg === '--force-token') opts.forceToken = true;
        else if (arg === '--lan-tls') opts.lanTlsEnabled = true;
        else if (arg === '--no-lan-tls') opts.lanTlsEnabled = false;
        else if (arg === '--lan-port') opts.lanPort = Number(next());
        else if (arg === '--lan-host') opts.lanBindHost = next();
        else if (arg === '--cloud-tunnel') opts.cloudTunnelUrl = next();
        else if (arg === '--relay-only') opts.relayOnly = true;
        else if (arg === '--no-load') opts.noLoad = true;
        else if (arg === '--workspace' || arg === '-w') {
            const spec = next();
            const sep = spec.indexOf(':');
            if (sep <= 0) throw new Error(`Expected --workspace <id>:<absolute-path>, got: ${spec}`);
            const id = spec.slice(0, sep).trim();
            const wsPath = path.resolve(spec.slice(sep + 1).trim());
            opts.workspaces.push({ id, name: path.basename(wsPath) || id, path: wsPath });
        } else if (arg === '--help' || arg === '-h') {
            opts.help = true;
        } else if (!arg.startsWith('-')) {
            opts.positionals.push(arg);
        } else {
            throw new Error(`Unknown option: ${arg}`);
        }
    }
    return { command, opts };
}

function printHelp() {
    console.log([
        'Baifan Mobile Relay (baifan-mobile-relay/v1)',
        '',
        'Usage:',
        '  node apps/mobile-relay/src/cli.cjs init [--workspace id:/abs/path ...] [--lan-tls] [--lan-port 8444] [--port 8091] [--force-token]',
        '  node apps/mobile-relay/src/cli.cjs start [--lan-tls] [--lan-port 8444] [--config /path/to/mobile-relay.json] [--port 8091]',
        '  node apps/mobile-relay/src/cli.cjs pair [--config /path/to/mobile-relay.json]     # Optional fallback: 6-digit pairing code',
        '  node apps/mobile-relay/src/cli.cjs autostart [install|uninstall|status] [--relay-only]',
        '  node apps/mobile-relay/src/cli.cjs status [--config /path/to/mobile-relay.json]',
        '  node apps/mobile-relay/src/cli.cjs token [--config /path/to/mobile-relay.json]',
    ].join('\n'));
}

function probeTailscaleDns() {
    const candidates = [
        'tailscale',
        '/Applications/Tailscale.app/Contents/MacOS/Tailscale',
    ];
    for (const bin of candidates) {
        try {
            const out = cp.execFileSync(bin, ['status', '--json'], { encoding: 'utf8', timeout: 2500, stdio: ['ignore', 'pipe', 'ignore'] });
            const json = JSON.parse(out);
            const dns = String(json && json.Self && json.Self.DNSName || '').replace(/\.$/, '');
            if (dns) return { bin, dns, certDomains: json.CertDomains || [] };
        } catch {
            // Try next candidate.
        }
    }
    return null;
}

function loopbackPost(config, reqPath, body = {}) {
    return new Promise((resolve, reject) => {
        const payload = Buffer.from(JSON.stringify(body), 'utf8');
        const req = http.request({
            hostname: config.listenHost,
            port: config.listenPort,
            path: reqPath,
            method: 'POST',
            headers: {
                Authorization: `Bearer ${config.pairingToken}`,
                'Content-Type': 'application/json',
                'Content-Length': String(payload.length),
            },
            timeout: 5000,
        }, (res) => {
            const chunks = [];
            res.on('data', (c) => chunks.push(c));
            res.on('end', () => {
                const raw = Buffer.concat(chunks).toString('utf8');
                let parsed = null;
                try { parsed = raw ? JSON.parse(raw) : {}; } catch { parsed = null; }
                resolve({ status: res.statusCode || 500, json: parsed });
            });
        });
        req.on('error', (err) => reject(err));
        req.on('timeout', () => req.destroy(new Error('Request timed out')));
        req.write(payload);
        req.end();
    });
}

async function main() {
    const { command, opts } = parseArgs(process.argv.slice(2));
    if (opts.help) {
        printHelp();
        return;
    }

    if (command === 'init') {
        const configPath = opts.configPath || defaultConfigPath();
        const existingExists = fs.existsSync(configPath);
        const workspaces = opts.workspaces.length > 0 ? opts.workspaces : (existingExists ? undefined : [
            { id: 'workspace', name: path.basename(process.cwd()), path: process.cwd() },
        ]);
        const ts = probeTailscaleDns();
        const lanTls = {};
        if (opts.lanTlsEnabled !== undefined) lanTls.enabled = opts.lanTlsEnabled;
        if (opts.lanPort !== undefined) lanTls.port = opts.lanPort;
        if (opts.lanBindHost !== undefined) lanTls.bindHost = opts.lanBindHost;

        const result = initConfig({
            configPath,
            listenHost: opts.listenHost,
            listenPort: opts.listenPort,
            mcpUrl: opts.mcpUrl,
            forceToken: opts.forceToken,
            workspaces,
            lanTls: Object.keys(lanTls).length ? lanTls : undefined,
            tailscaleUrl: ts ? `https://${ts.dns}:8443` : undefined,
            ...(opts.cloudTunnelUrl !== undefined ? { cloudTunnelUrl: opts.cloudTunnelUrl } : {}),
        });
        console.log(`Initialized mobile relay config: ${result.configPath} (mode 0600)`);
        console.log(`Device ID     : ${result.config.deviceId}`);
        console.log(`Loopback bind : http://${result.config.listenHost}:${result.config.listenPort}`);
        console.log(`Upstream MCP  : ${result.config.mcpUrl}`);
        console.log(`Workspaces    : ${result.config.workspaces.map((w) => `${w.id}=${w.path}`).join(', ') || '(none)'}`);
        console.log(`Pairing token : ${result.config.pairingToken}`);
        if (result.config.lanTls && result.config.lanTls.enabled) {
            const bindHost = resolveLanBindHost(result.config.lanTls.bindHost);
            const cert = ensureLanCertificate({
                certDir: path.dirname(result.configPath),
                hostName: result.config.hostName,
                sanIps: listPrivateLanIps(),
            });
            console.log(`LAN TLS       : enabled (${bindHost ? `https://${bindHost}:${result.config.lanTls.port}` : 'no active LAN IPv4'})`);
            console.log(`LAN Cert Pin  : ${cert.certSha256}`);
        }
        if (ts) {
            console.log('');
            console.log('Expose privately to your Tailnet with trusted HTTPS:');
            console.log(`  ${ts.bin} serve --bg --https=8443 http://${result.config.listenHost}:${result.config.listenPort}`);
            console.log(`Android Relay URL: https://${ts.dns}:8443`);
        }
        return;
    }

    const config = loadConfig(opts.configPath);
    if (opts.listenPort !== undefined) config.listenPort = opts.listenPort;
    if (opts.listenHost) config.listenHost = opts.listenHost;
    if (opts.lanTlsEnabled !== undefined) config.lanTls.enabled = opts.lanTlsEnabled;
    if (opts.lanPort !== undefined) config.lanTls.port = opts.lanPort;
    if (opts.lanBindHost !== undefined) config.lanTls.bindHost = opts.lanBindHost;
    if (opts.cloudTunnelUrl !== undefined) config.cloudTunnelUrl = opts.cloudTunnelUrl;

    if (command === 'token') {
        console.log(config.pairingToken);
        return;
    }

    if (command === 'pair') {
        try {
            const res = await loopbackPost(config, '/v1/pair/create', {});
            if (res.status !== 200 || !res.json || !res.json.code) {
                throw new Error((res.json && res.json.error) || `HTTP ${res.status}`);
            }
            const c = res.json;
            const spaced = `${c.code.slice(0, 3)} ${c.code.slice(3)}`;
            console.log('');
            console.log('======================================================');
            console.log(`  Wi-Fi 6 位一次性配对码 :  ${spaced}`);
            console.log(`  有效期                 :  ${c.expiresInSeconds} 秒（最多试错 5 次，用完即失效）`);
            console.log(`  主机名称               :  ${c.hostName} (${c.deviceId})`);
            if (c.lanUrl) {
                console.log(`  局域网 HTTPS           :  ${c.lanUrl}`);
                console.log(`  证书 SHA-256 指纹      :  ${c.certSha256.slice(0, 16)}…${c.certSha256.slice(-8)}`);
            } else {
                console.log('  提示                   :  当前 relay 未开启 --lan-tls，请用 start --lan-tls 重启');
            }
            console.log('======================================================');
            console.log('请在 Android「远程电脑」点选自动发现的 Mac，输入以上 6 位数字即可直连。');
            console.log('');
        } catch (err) {
            throw new Error(`无法连接本机 mobile-relay (${config.listenHost}:${config.listenPort})：${err.message}。请先启动 mobile-relay start --lan-tls`);
        }
        return;
    }

    if (command === 'status') {
        const mcp = new McpClient(config);
        const health = await mcp.health();
        const ts = probeTailscaleDns();
        const lanIps = listPrivateLanIps();
        console.log(`Config        : ${config.configPath}`);
        console.log(`Device ID     : ${config.deviceId}`);
        console.log(`Listen        : http://${config.listenHost}:${config.listenPort}`);
        console.log(`LAN TLS       : ${config.lanTls.enabled ? `enabled (port ${config.lanTls.port}, Wi-Fi IPs: ${lanIps.join(', ') || 'none'})` : 'disabled (pass --lan-tls to enable)'}`);
        console.log(`Upstream MCP  : ${config.mcpUrl} (${health.online ? `online, ${health.data.runtimeEngine || 'node'} ${health.data.runtimeVersion || health.data.version || ''}` : `OFFLINE: ${health.error}`})`);
        console.log('Workspaces    :');
        for (const ws of config.workspaces) {
            const checked = resolveWorkspaceById(config, ws.id);
            console.log(`  - ${ws.id} (${ws.name}): ${ws.path} [${checked && checked.exists ? 'OK' : 'MISSING'}]`);
        }
        if (health.online) {
            try {
                const backends = await mcp.backends({ probe: 'executable' });
                console.log('CLI Backends  :');
                for (const [id, info] of Object.entries(backends)) {
                    console.log(`  - ${id}: ${info.available ? 'available' : 'missing'}${info.cli && info.cli.path ? ` (${info.cli.path})` : ''}`);
                }
            } catch (err) {
                console.log(`CLI Backends  : probe failed (${err.message})`);
            }
        }
        if (ts) {
            console.log(`Tailscale DNS : https://${ts.dns}:8443 (CertDomains: ${ts.certDomains.join(', ') || 'none'})`);
        }
        return;
    }

    if (command === 'autostart') {
        const sub = (opts.positionals[0] || 'status').toLowerCase();
        const repoRoot = path.resolve(__dirname, '..', '..', '..');
        const cliPath = path.resolve(__dirname, 'cli.cjs');
        const mcpCliPath = path.join(repoRoot, 'apps', 'vscode-extension', 'dist', 'cli.js');
        if (sub === 'install') {
            const cfgPath = opts.configPath || defaultConfigPath();
            if (!fs.existsSync(cfgPath)) {
                throw new Error(`Relay config not found at ${cfgPath}. Run "node apps/mobile-relay/src/cli.cjs init --lan-tls" first.`);
            }
            const cfg = loadConfig(cfgPath);
            if (!cfg.lanTls.enabled) {
                initConfig({ configPath: cfgPath, lanTls: { enabled: true } });
            }
            const installed = installLaunchAgents({
                repoRoot,
                cliPath,
                mcpCliPath,
                configPath: opts.configPath ? path.resolve(opts.configPath) : undefined,
                includeMcp: !opts.relayOnly,
                loadNow: !opts.noLoad,
            });
            console.log('已安装 macOS 开机自启 LaunchAgent：');
            for (const item of installed) {
                console.log(`  - ${item.label}: ${item.plistPath} [${item.loaded ? 'LOADED' : 'WRITTEN'}]`);
            }
            const { loadBrandConfig } = require('../../../scripts/lib/brand-config.cjs');
            const brand = loadBrandConfig();
            console.log(`提示：重启 Mac 后会自动拉起 ${brand.local.mcpServiceName} (127.0.0.1:${brand.local.mcpPort}) 与 mobile-relay (--lan-tls)，手机打开即可自动发现并弹窗配对。`);
            return;
        }
        if (sub === 'uninstall') {
            const removed = uninstallLaunchAgents();
            if (removed.length === 0) {
                console.log('未发现已安装的 mobile-relay LaunchAgent。');
            } else {
                console.log('已卸载 macOS 开机自启 LaunchAgent：');
                for (const item of removed) {
                    console.log(`  - ${item.label}: ${item.plistPath}`);
                }
            }
            return;
        }
        if (sub === 'status') {
            const rows = launchAgentsStatus();
            console.log('macOS 开机自启状态：');
            for (const row of rows) {
                console.log(`  - ${row.label}: installed=${row.installed ? 'yes' : 'no'}, loaded=${row.loaded ? 'yes' : 'no'} (${row.plistPath})`);
            }
            return;
        }
        throw new Error(`Unknown autostart action: ${sub} (expected install, uninstall, or status)`);
    }

    if (command === 'start') {
        const relay = createRelayServer(config);
        const addr = await relay.listen();
        console.log(`[mobile-relay] loopback listening on http://${addr.host}:${addr.port} -> ${config.mcpUrl}`);
        if (addr.lanTls && addr.lanTls.enabled) {
            console.log(`[mobile-relay] LAN TLS listening on ${addr.lanTls.url} (pin=${addr.lanTls.certSha256.slice(0, 16)}…, mDNS=${addr.lanTls.mdnsActive ? 'active' : 'off'})`);
            console.log('[mobile-relay] Phone on the same Wi-Fi can tap this Mac to trigger a native approval popup (or run "pair" for a 6-digit fallback code).');
        }
        console.log(`[mobile-relay] allowlisted workspaces: ${config.workspaces.map((w) => w.id).join(', ') || '(none)'}`);
        console.log('[mobile-relay] pairing token is loaded from config (not logged).');

        const stop = async () => {
            await relay.close();
            process.exit(0);
        };
        process.on('SIGINT', stop);
        process.on('SIGTERM', stop);
        return;
    }

    throw new Error(`Unknown command: ${command}`);
}

main().catch((err) => {
    console.error(`[mobile-relay] ${err.message}`);
    process.exit(1);
});

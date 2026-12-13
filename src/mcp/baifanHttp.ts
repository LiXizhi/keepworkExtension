import * as http from 'node:http';
import {
    BaifanProactiveSubscriber,
    callLocalOpenAiEndpoint,
    defaultBaifanVaultsRoot,
    listLocalCharacterVaults,
    loadLocalCharacterVaultContext,
    recordDshBridgeEventToVault,
    resolveCharacterVaultDir,
    synthesizeLocalCompanionVoice,
} from '../core/baifanBridge';

export const BAIFAN_BRIDGE_API = 'v1';

const sharedSubscriber = new BaifanProactiveSubscriber();

function sendJson(res: http.ServerResponse, status: number, body: unknown): void {
    res.writeHead(status, { 'Content-Type': 'application/json; charset=utf-8' });
    res.end(JSON.stringify(body));
}

function readJson(req: http.IncomingMessage): Promise<Record<string, unknown>> {
    return new Promise((resolve, reject) => {
        const chunks: Buffer[] = [];
        let size = 0;
        req.on('data', (chunk: Buffer) => {
            size += chunk.length;
            if (size > 512 * 1024) {
                reject(new Error('Body too large'));
                req.destroy();
                return;
            }
            chunks.push(chunk);
        });
        req.on('end', () => {
            try {
                const raw = Buffer.concat(chunks).toString('utf8').trim();
                resolve(raw ? (JSON.parse(raw) as Record<string, unknown>) : {});
            } catch {
                reject(new Error('Invalid JSON body'));
            }
        });
        req.on('error', reject);
    });
}

export async function handleBaifanHttp(
    req: http.IncomingMessage,
    res: http.ServerResponse,
    url: URL,
): Promise<boolean> {
    const pathname = url.pathname.replace(/\/+$/, '') || '/';
    if (!pathname.startsWith('/baifan/')) return false;

    try {
        if (pathname === '/baifan/status' && req.method === 'GET') {
            const vaults = listLocalCharacterVaults();
            sendJson(res, 200, {
                ok: true,
                apiVersion: BAIFAN_BRIDGE_API,
                controlPlaneUrl: process.env.BAIFAN_CONTROL_PLANE_URL || null,
                vaultsRoot: defaultBaifanVaultsRoot(),
                vaults,
                proactiveStreamConnected: sharedSubscriber.isConnected(),
                lastProactiveTrigger: sharedSubscriber.getLastTrigger(),
            });
            return true;
        }

        if (pathname === '/baifan/vault/context' && req.method === 'GET') {
            const userId = url.searchParams.get('userId') || '';
            const characterId = url.searchParams.get('characterId') || '';
            if (!userId || !characterId) {
                sendJson(res, 400, { error: 'userId and characterId query params required' });
                return true;
            }
            const vaultDir = resolveCharacterVaultDir(userId, characterId);
            const context = loadLocalCharacterVaultContext(vaultDir);
            sendJson(res, 200, { ok: true, context });
            return true;
        }

        if (pathname === '/baifan/dsh-event' && req.method === 'POST') {
            const body = await readJson(req);
            const summary = typeof body.summary === 'string' ? body.summary.trim() : '';
            if (!summary) {
                sendJson(res, 400, { error: 'summary is required' });
                return true;
            }
            const userId = typeof body.userId === 'string' ? body.userId : 'usr_mark';
            const characterId =
                typeof body.characterId === 'string' ? body.characterId : 'chr_deepseek_feiyu';
            const vaultDir =
                typeof body.vaultDir === 'string' && body.vaultDir.trim()
                    ? body.vaultDir.trim()
                    : resolveCharacterVaultDir(userId, characterId);
            const receipt = recordDshBridgeEventToVault({
                vaultDir,
                sourceApp: typeof body.sourceApp === 'string' ? body.sourceApp : 'dsh-bridge',
                title: typeof body.title === 'string' ? body.title : undefined,
                summary,
                poseHint: typeof body.poseHint === 'string' ? body.poseHint : 'happy',
            });
            sendJson(res, 201, { ok: true, ...receipt });
            return true;
        }

        if (pathname === '/baifan/local-llm/chat' && req.method === 'POST') {
            const body = await readJson(req);
            const model = typeof body.model === 'string' ? body.model : '';
            const messages = Array.isArray(body.messages)
                ? (body.messages as Array<{ role: string; content: string }>)
                : [];
            if (!model || messages.length === 0) {
                sendJson(res, 400, { error: 'model and non-empty messages are required' });
                return true;
            }
            const reply = await callLocalOpenAiEndpoint({
                baseUrl: typeof body.baseUrl === 'string' ? body.baseUrl : undefined,
                model,
                messages,
            });
            sendJson(res, 200, { ok: true, ...reply });
            return true;
        }

        if (pathname === '/baifan/tts/speak' && req.method === 'POST') {
            const body = await readJson(req);
            const text = typeof body.text === 'string' ? body.text : '';
            if (!text.trim()) {
                sendJson(res, 400, { error: 'text is required' });
                return true;
            }
            const result = await synthesizeLocalCompanionVoice({
                text,
                voiceProfileId:
                    typeof body.voiceProfileId === 'string' ? body.voiceProfileId : undefined,
            });
            res.writeHead(200, {
                'Content-Type': result.contentType,
                'X-Baifan-Tts-Engine': result.engine,
            });
            res.end(result.audio);
            return true;
        }

        sendJson(res, 404, { error: 'Unknown /baifan route' });
        return true;
    } catch (err) {
        sendJson(res, 500, { error: err instanceof Error ? err.message : String(err) });
        return true;
    }
}

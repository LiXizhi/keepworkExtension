'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const http = require('node:http');
const os = require('node:os');
const path = require('node:path');
const { spawn, execFile } = require('node:child_process');
const h = require('./harness.cjs');

const owner = 'oss-models-contract-'.padEnd(40, 'm');

async function startNodeDaemon(env, home, port) {
  const child = spawn(process.execPath, [path.join(h.repoRoot, 'apps/mcp-runtime/dist/cli.cjs'), '--port', String(port)], {
    cwd: h.repoRoot,
    env: { ...process.env, HOME: home, USERPROFILE: home, ...env, KEEPWORK_MCP_PORT: String(port) },
    stdio: ['ignore', 'pipe', 'pipe'],
    detached: process.platform !== 'win32',
    windowsHide: true,
  });
  let output = '';
  child.stdout.on('data', chunk => { output += chunk; });
  child.stderr.on('data', chunk => { output += chunk; });
  const base = `http://127.0.0.1:${port}`;
  const deadline = Date.now() + 15_000;
  let ready = false;
  while (Date.now() < deadline && child.exitCode === null) {
    try {
      const res = await fetch(`${base}/health`, { signal: AbortSignal.timeout(500) });
      if (res.ok) { ready = true; break; }
    } catch { /* waiting */ }
    await new Promise(resolve => setTimeout(resolve, 60));
  }
  assert.ok(ready, `Node daemon failed to start:\n${output}`);
  const stop = async () => {
    try {
      const token = fs.readFileSync(path.join(home, '.keepwork-mcp/token'), 'utf8').trim();
      await fetch(`${base}/admin/stop`, { method: 'POST', headers: { authorization: `Bearer ${token}` }, signal: AbortSignal.timeout(2000) });
    } catch { /* fallback kill */ }
    if (child.exitCode === null) {
      if (process.platform === 'win32') {
        await new Promise(resolve => execFile('taskkill.exe', ['/PID', String(child.pid), '/T', '/F'], { windowsHide: true, timeout: 5000 }, resolve));
      } else {
        try { process.kill(-child.pid, 'SIGKILL'); } catch { /* exited */ }
      }
    }
  };
  return { base, stop };
}

for (const engine of ['node', 'rust']) {
  test(`${engine}: open-source AI model MCP discovery, family classification, SSRF guard and key-free local OpenCode binding`, async t => {
    const dir = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), `kp-oss-models-${engine}-`)));
    const root = path.join(dir, 'workspace');
    fs.mkdirSync(root);

    // Mock Ollama server (/api/tags + /v1/models)
    const ollamaServer = http.createServer((req, res) => {
      if (req.url === '/api/tags') {
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({
          models: [
            { name: 'deepseek-r1:14b', model: 'deepseek-r1:14b', details: { family: 'deepseek2', parameter_size: '14.8B', quantization_level: 'Q4_K_M' } },
            { name: 'qwen2.5-coder:32b', model: 'qwen2.5-coder:32b', details: { family: 'qwen2', parameter_size: '32.8B', quantization_level: 'Q4_K_M' } },
          ],
        }));
        return;
      }
      if (req.url === '/v1/models') {
        // Verify local no-auth requests never send a bogus Bearer token
        if (req.headers.authorization) {
          res.writeHead(400, { 'Content-Type': 'application/json' });
          res.end(JSON.stringify({ error: 'unexpected authorization header on local no-auth probe' }));
          return;
        }
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({
          object: 'list',
          data: [
            { id: 'deepseek-r1:14b', object: 'model' },
            { id: 'qwen2.5-coder:32b', object: 'model' },
          ],
        }));
        return;
      }
      res.writeHead(404);
      res.end();
    });
    await new Promise(resolve => ollamaServer.listen(0, '127.0.0.1', resolve));
    const ollamaPort = ollamaServer.address().port;

    // Mock custom local vLLM/LM Studio OpenAI-compatible server
    const customServer = http.createServer((req, res) => {
      if (req.url === '/v1/models') {
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({
          object: 'list',
          data: [
            { id: 'Qwen/Qwen2.5-VL-72B-Instruct', name: 'Qwen2.5 VL 72B' },
            { id: 'meta-llama/Llama-4-Maverick' },
            { id: 'mistralai/devstral-small' },
            { id: 'glm-4.5' },
          ],
        }));
        return;
      }
      res.writeHead(404);
      res.end();
    });
    await new Promise(resolve => customServer.listen(0, '127.0.0.1', resolve));
    const customPort = customServer.address().port;

    const env = {
      KEEPWORK_MCP_ROOT: root,
      KEEPWORK_MCP_HOST_KIND: 'standalone',
      KEEPWORK_MCP_REQUIRE_AUTH: '1',
      OLLAMA_HOST: `http://127.0.0.1:${ollamaPort}`,
      KEEPWORK_LOCAL_MODEL_ENDPOINTS: `local-vllm=http://127.0.0.1:${customPort}/v1,blocked-lan=http://192.168.1.99:8000/v1,blocked-https=https://127.0.0.1:${customPort}/v1`,
    };
    const port = await h.freePort();
    const daemon = engine === 'node'
      ? await startNodeDaemon(env, dir, port)
      : await h.startRust({ env, home: dir, port, requireAuth: true });
    t.after(async () => {
      await daemon.stop();
      await new Promise(resolve => ollamaServer.close(resolve));
      await new Promise(resolve => customServer.close(resolve));
      fs.rmSync(dir, { recursive: true, force: true });
    });

    const token = fs.readFileSync(path.join(dir, '.keepwork-mcp/token'), 'utf8').trim();
    const request = async (route, method = 'GET', body, extraHeaders = {}) => {
      const headers = {
        origin: daemon.base,
        'x-agent-owner': owner,
        authorization: `Bearer ${token}`,
        ...(body !== undefined ? { 'content-type': 'application/json' } : {}),
        ...extraHeaders,
      };
      for (const [k, v] of Object.entries(headers)) if (v === undefined) delete headers[k];
      const response = await fetch(`${daemon.base}${route}`, {
        method,
        headers,
        body: body !== undefined ? JSON.stringify(body) : undefined,
        signal: AbortSignal.timeout(10_000),
      });
      return { status: response.status, body: await response.json() };
    };

    // 1. /health advertises additive openSourceModelsApi: v1
    const health = await (await fetch(`${daemon.base}/health`)).json();
    assert.equal(health.openSourceModelsApi, 'v1');

    // 2. Origin / owner / auth enforcement
    assert.equal((await request('/agents/open-source/models', 'GET', undefined, { origin: 'https://untrusted.example' })).status, 403);
    assert.equal((await request('/agents/open-source/models', 'GET', undefined, { authorization: undefined })).status, 401);
    assert.equal((await request('/agents/open-source/models', 'GET', undefined, { 'x-agent-owner': undefined })).status, 400);

    // 3. Discovery finds Ollama + custom loopback runtime, skips non-loopback SSRF entries
    const discovered = await request('/agents/open-source/models?refresh=1');
    assert.equal(discovered.status, 200);
    assert.equal(discovered.body.version, 1);
    const ollama = discovered.body.runtimes.find(r => r.id === 'ollama');
    assert.ok(ollama && ollama.available && ollama.status === 'ok');
    assert.equal(ollama.baseUrl, `http://127.0.0.1:${ollamaPort}/v1`);
    assert.equal(ollama.requiresApiKey, false);
    const dsR1 = ollama.models.find(m => m.id === 'deepseek-r1:14b');
    assert.equal(dsR1.family, 'deepseek');
    assert.deepEqual(dsR1.capabilities, ['reasoning']);
    assert.equal(dsR1.parameterSize, '14.8B');
    assert.equal(dsR1.quantization, 'Q4_K_M');

    const qwenCoder = ollama.models.find(m => m.id === 'qwen2.5-coder:32b');
    assert.equal(qwenCoder.family, 'qwen');
    assert.deepEqual(qwenCoder.capabilities, ['coding']);

    const custom = discovered.body.runtimes.find(r => r.id === 'local-vllm');
    assert.ok(custom && custom.available && custom.status === 'ok');
    assert.equal(custom.models.find(m => m.id === 'Qwen/Qwen2.5-VL-72B-Instruct').capabilities.includes('vision'), true);
    assert.equal(custom.models.find(m => m.id === 'meta-llama/Llama-4-Maverick').family, 'llama');
    assert.equal(custom.models.find(m => m.id === 'mistralai/devstral-small').family, 'mistral');
    assert.equal(custom.models.find(m => m.id === 'glm-4.5').family, 'glm');

    // SSRF entries ignored
    assert.equal(discovered.body.runtimes.find(r => r.id === 'blocked-lan'), undefined);
    assert.equal(discovered.body.runtimes.find(r => r.id === 'blocked-https'), undefined);

    // Curated cloud presets present
    for (const presetId of ['deepseek', 'qwen-dashscope', 'zhipu-glm', 'moonshot-kimi', 'minimax', 'siliconflow', 'openrouter']) {
      assert.ok(discovered.body.presets.some(p => p.id === presetId), `missing preset ${presetId}`);
    }

    // 4. OpenCode loopback key-free discovery & save with allowLocalNoAuth: true
    const defaultNoKey = await request('/agents/opencode/models', 'POST', { baseUrl: `http://127.0.0.1:${ollamaPort}/v1` });
    assert.equal(defaultNoKey.status, 400);
    assert.equal(defaultNoKey.body.code, 'AUTH_REQUIRED');

    const remoteNoAuth = await request('/agents/opencode/models', 'POST', { baseUrl: 'https://api.deepseek.com/v1', allowLocalNoAuth: true });
    assert.equal(remoteNoAuth.status, 400);

    const localDiscover = await request('/agents/opencode/models', 'POST', { baseUrl: `http://127.0.0.1:${ollamaPort}/v1`, allowLocalNoAuth: true });
    assert.equal(localDiscover.status, 200);
    assert.equal(localDiscover.body.status, 'ok');
    assert.deepEqual(localDiscover.body.models.map(m => m.id), ['deepseek-r1:14b', 'qwen2.5-coder:32b']);

    const remoteSaveNoAuth = await request('/agents/opencode/config', 'PATCH', {
      name: 'Remote', baseUrl: 'https://api.deepseek.com/v1', models: ['deepseek-chat'], allowLocalNoAuth: true,
    });
    assert.equal(remoteSaveNoAuth.status, 400);

    const localSave = await request('/agents/opencode/config', 'PATCH', {
      name: 'Local Ollama',
      baseUrl: `http://127.0.0.1:${ollamaPort}/v1`,
      models: ['deepseek-r1:14b', 'qwen2.5-coder:32b'],
      allowLocalNoAuth: true,
    });
    assert.equal(localSave.status, 200);
    assert.equal(localSave.body.provider.name, 'Local Ollama');
    assert.deepEqual(localSave.body.provider.models, ['deepseek-r1:14b', 'qwen2.5-coder:32b']);
  });
}

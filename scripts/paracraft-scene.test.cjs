const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const ts = require('typescript');
require.extensions['.ts'] = (mod, filename) => mod._compile(ts.transpileModule(fs.readFileSync(filename, 'utf8'), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2020 },
}).outputText, filename);
const hub = require('../src/core/paracraftClients.ts');
const http = require('node:http');

test('an old native client can report a missing registry while other CLI actions still work', async t => {
    const clientId = 'legacy-native';
    let emptyReply = false;
    const actions = [];
    const server = http.createServer(async (req, res) => {
        if (req.method === 'GET') return res.end(JSON.stringify({ ok: true, clientId, service: 'paracraft-cli' }));
        const chunks = [];
        for await (const chunk of req) chunks.push(chunk);
        const { action } = JSON.parse(Buffer.concat(chunks).toString());
        actions.push(action);
        if (action === 'command_catalog') return res.end(JSON.stringify({ ok: true, result: { commands: [] } }));
        if (emptyReply) return res.writeHead(204).end();
        res.end(JSON.stringify({ ok: false, action, error: `unknown action: ${action}` }));
    });
    await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
    t.after(() => new Promise(resolve => server.close(resolve)));
    await hub.registerClient({ clientId, nplPort: server.address().port });
    t.after(() => hub.unregisterClient(clientId));
    for (const action of ['api_catalog', 'capability_catalog']) {
        const response = await hub.dispatchAction(clientId, action, { query: 'follow' });
        assert.equal(response.status, 400);
        assert.equal(response.body.code, 'unsupported_capability');
        emptyReply = true;
    }
    assert.equal((await hub.dispatchAction(clientId, 'command_catalog', {})).status, 200);
    assert.deepEqual(actions, ['api_catalog', 'capability_catalog', 'command_catalog']);
});

test('scene actions preserve parameters, pages and errors through poll transport', async () => {
    const clientId = 'scene-test';
    await hub.registerClient({ clientId, kpProjectId: 1 });
    try {
        for (const [action, params, result] of [
            ['read_official_wiki', { path: 'index.md' }, { ok: true, path: 'index.md', content: 'official index', readOnly: true, source: 'bundled' }],
            ['read_official_wiki', { path: '../secret' }, { ok: false, error: 'unregistered official wiki page' }],
            ['world_files', { operation: 'read', path: '_codeblocks_/test_block(-1,2,-3)', expectedIdentity: { clientId, worldPath: 'world/', sessionId: 1 } }, { ok: true, content: 'print(1)' }],
            ['get_scene_info', { anchor: 'pet' }, { ok: true, chunks: [{ chunkX: -1, chunkZ: 0 }] }],
            ['query_scene', { chunkX: -1, chunkZ: 0, cursor: 'scene-1:201' }, { ok: true, lines: ['/setblock -16 3 0 (15 0 15) 2:0'], hasMore: false }],
            ['api_catalog', { id: 'codeblock:moveForward' }, { ok: true, apis: [{ id: 'codeblock:moveForward', syntax: 'moveForward(dist, duration)' }] }],
            ['capability_catalog', { query: 'blocks' }, { ok: true, capabilities: [{ id: 'scene.query_blocks', access: 'read' }] }],
            ['capability_call', { id: 'model.sample_follower', args: { entityId: 41, seconds: 2 },
                expectedIdentity: { clientId, worldPath: 'world/', sessionId: 1 }, expectedAccess: 'read' },
                { ok: true, entityId: 41, followingPlayer: true, trace: [{ ms: 0, horizontalDistance: 2 }] }],
            ['read_scene_object', { ref: { worldSession: 'old', kind: 'entity', id: '1' } }, { ok: false, error: 'stale object reference' }],
        ]) {
            const pending = hub.dispatchAction(clientId, action, params);
            const [job] = await hub.pollJobs(clientId, 500);
            assert.equal(job.request.action, action);
            assert.deepEqual(job.request.params, params);
            const reply = { v: 1, ok: result.ok, action, result };
            hub.completeJob(clientId, job.jobId, reply);
            assert.deepEqual((await pending).body, reply);
        }
        assert.equal((await hub.dispatchAction(clientId, 'http_request', {})).status, 400);
        const unsupported = hub.dispatchAction(clientId, 'capability_catalog', {});
        const [job] = await hub.pollJobs(clientId, 500);
        hub.completeJob(clientId, job.jobId, { ok:false, error:'unknown action: capability_catalog' });
        const response = await unsupported;
        assert.equal(response.status, 400);
        assert.equal(response.body.code, 'unsupported_capability');
    } finally {
        hub.unregisterClient(clientId);
    }
});

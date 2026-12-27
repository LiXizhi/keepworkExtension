// Exercise both daemons through the same client requests. The CLI is a private
// native fixture, and the empty owner session prevents live provider requests.
const { test, before, after } = require('node:test');
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');
const { setTimeout: sleep } = require('node:timers/promises');
const h = require('./harness.cjs');

const owner = 'a'.repeat(32);
const agents = '/agents/personas';
const persona = agents + '/default-persona';
const png = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=';
const image = 'data:image/png;base64,' + png;
const filename = process.platform === 'win32' ? 'dws.exe' : 'dws';
let fixture;
const clean = dir => fs.promises.rm(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });

before(() => {
  fixture = fs.realpathSync.native(h.isolatedHome());
  execFileSync('rustc', [
    path.join(__dirname, 'fixtures', 'messaging-cli.rs'),
    '--crate-name', 'inbox_image_fixture', '--edition=2021', '-o', path.join(fixture, filename),
  ], { cwd: fixture, timeout: 60_000 });
});
after(async () => { if (fixture) await clean(fixture); });

async function client(t, engine) {
  const home = fs.realpathSync.native(h.isolatedHome());
  const bin = path.join(home, 'bin');
  const root = path.join(home, 'brain');
  fs.mkdirSync(bin);
  fs.mkdirSync(root);
  // Only this test HOME can start a listener without a running desktop app.
  fs.mkdirSync(path.join(home, '.keepwork-mcp'));
  fs.writeFileSync(path.join(home, '.keepwork-mcp', 'config.json'), JSON.stringify({ autoFollowImClients: false }));
  const dws = path.join(bin, filename);
  fs.copyFileSync(path.join(fixture, filename), dws);
  fs.writeFileSync(path.join(root, '.dws-multi'), '1');
  const env = {
    KEEPWORK_DWS_PATH: dws, KEEPWORK_CLI_BIN: '', PATH: bin, Path: bin,
    APPDATA: path.join(home, 'appdata'), npm_config_prefix: '', NPM_CONFIG_PREFIX: '',
  };
  let server;
  t.after(async () => { await server?.stop(); await clean(home); });
  server = await (engine === 'rust' ? h.startRust : h.startNode)({ home, env });
  async function request(route, body, denied = false, key = owner) {
    const response = await fetch(server.base + route, {
      method: body ? 'POST' : 'GET',
      headers: { origin: server.base, 'x-agent-owner': key, 'content-type': 'application/json' },
      body: body ? JSON.stringify(body) : undefined, signal: AbortSignal.timeout(12_000),
    });
    const result = await response.json();
    if (denied) {
      assert.ok(response.status >= 400 && response.status < 500, route + ' expected rejection, got ' + response.status);
      assert.doesNotMatch(JSON.stringify(result), /iVBOR|fixture\.png|image\/png/);
    } else {
      assert.equal(response.status, 200, route + ': ' + result.error);
    }
    return result;
  }
  const view = await request(agents, { id: 'default-persona', name: 'Fixture', root, executor: 'auto' });
  return { request, view, root, bin, home };
}

async function eventually(read, matches) {
  const deadline = Date.now() + 10_000;
  do {
    const value = await read();
    if (matches(value)) return value;
    await sleep(75);
  } while (Date.now() < deadline);
  assert.fail('Expected isolated daemon state was not reached');
}

function imageLedger(bin, data, senderId, text, resourceId) {
  const row = {
    messageId: data.messageId, senderId, conversationId: data.conversation, text,
    msgType: 'richText', messageType: 'richText',
    resourceRefs: [{ type: 'mediaId', resourceId, download: {
      ready: true, missing: [], shortcut: 'chat +messages-resource-download',
      arguments: { type: 'mediaId', 'resource-id': resourceId, 'message-id': data.messageId, 'open-conversation-id': data.conversation },
    } }],
  };
  const download = {
    localPath: 'images/fixture.png', resourceType: 'mediaId', resourceId,
    messageId: data.messageId, sizeBytes: Buffer.from(png, 'base64').length,
  };
  const ledger = {
    complete: true, hasMore: false, contractVersion: 'im.message-list.v1', failedCount: 0, failures: [],
    requestedCount: 1, foundCount: 1, notFoundCount: 0, notFoundMessageIds: [], messages: [row],
    resourceDownloads: { ok: true, partial: false, failedCount: 0, failures: [], discoveredCount: 1,
      requestedCount: 1, downloadedCount: 1, deduplicatedCount: 0, downloads: [download] },
  };
  const write = result => fs.writeFileSync(path.join(bin, 'ledger.json'), JSON.stringify(result));
  fs.writeFileSync(path.join(bin, 'fixture.png'), Buffer.from(png, 'base64'));
  return { row, download, ledger, write };
}

for (const engine of ['rust', 'node']) {
  const options = { timeout: 45_000, ...(engine === 'node' ? h.nodeReferenceTestOptions() : {}) };

  test(engine + ': an isolated model override is validated before acceptance and expires with its task', options, async t => {
    const { request, root } = await client(t, engine);
    const saved = 'keepwork-pro';
    await request(agents, { id: 'default-persona', name: 'Fixture', root, executor: 'keepwork', model: saved });
    const summary = (await request(agents)).agents.find(row => row.id === 'default-persona');
    for (const view of [summary, await request(persona)]) {
      assert.equal(view.taskContextVersion, 1);
      assert.equal(view.taskModelVersion, 1);
      assert.equal(view.model, saved);
    }

    const route = persona + '/messages';
    const base = { requestId: 'model-0', text: 'describe' };
    for (const taskModel of ['', null, 1, ['keepwork-pro'], 'keepwork-pro ', 'keepwork-unknown', 'codex']) {
      await request(route, { ...base, contextMode: 'isolated', taskModel }, true);
    }
    await request(route, { ...base, taskModel: saved }, true);
    await request(route, { ...base, contextMode: 'conversation', taskModel: saved }, true);
    await request(route, { ...base, contextMode: 'isolated', taskModel: 'other', images: [image] }, true);
    const untouched = await request(persona);
    assert.equal(untouched.job, undefined);
    assert.deepEqual(untouched.messages, []);

    // Reuse the rejected request ID to prove validation consumed no request.
    // Signed-out tasks stop before contacting the provider on both engines.
    const models = ['keepwork-pro', 'keepwork-flash', 'keepwork-max', 'keepwork-lite', 'keepwork-auto'];
    const cases = models.map((taskModel, index) => ({
      contextMode: 'isolated', taskModel, ...(index % 2 ? { images: [image] } : {}),
    }));
    cases.push({ contextMode: 'isolated', images: [image] }, { contextMode: 'isolated' }, {});
    for (const [index, fields] of cases.entries()) {
      const requestId = 'model-' + index;
      const accepted = await request(route, { requestId, text: base.text, ...fields });
      const detail = await eventually(() => request(persona),
        state => state.job?.id === requestId && !['queued', 'running', 'waiting'].includes(state.job.state));
      for (const view of [accepted, detail]) {
        assert.equal(view.job.id, requestId);
        assert.equal(view.job.taskModel, fields.taskModel);
        assert.equal(view.job.imageCount, fields.images?.length);
        assert.equal(view.model, saved);
      }
      assert.equal(detail.job.state, 'needs-login');
      assert.equal(detail.messages.filter(m => m.id === requestId).length, 1);
    }
  });

  test(engine + ': isolated image tasks retain only count and legacy requests stay text-only', options, async t => {
    const { request, view, home } = await client(t, engine);
    assert.equal(view.taskContextVersion, 1);
    assert.equal(view.taskImageVersion, 1);
    const submit = body => request(persona + '/messages', body);
    const rejected = { text: 'describe', requestId: 'invalid-images', contextMode: 'isolated' };
    for (const images of [[], [image, image, image, image, image], ['https://invalid.example/image'],
      ['file:///private.png'], ['data:image/svg+xml;base64,YQ=='], ['data:image/png;base64,%%']]) {
      await request(persona + '/messages', { ...rejected, images }, true);
    }
    await request(persona + '/messages', { ...rejected, contextMode: 'conversation', images: [image] }, true);
    const oversized = { ...rejected, other: 'x'.repeat(131072) };
    await request(persona + '/messages', oversized, true);
    await request(persona + '/messages', { ...oversized, images: [image] }, true);
    assert.equal((await request(persona)).messages.length, 0);

    // No login or LLM is needed for the wire contract. The unit-level provider
    // fixtures inspect the actual outbound image parts without a network call.
    const completed = id => eventually(() => request(persona),
      state => state.job.id === id && !['queued', 'running', 'waiting'].includes(state.job.state));
    const legacy = { requestId: 'ordinary', text: 'hello' };
    await submit(legacy);
    const old = await completed(legacy.requestId);
    assert.equal(old.job.imageCount, undefined);
    assert.equal(old.messages[0].text, legacy.text);

    const task = { requestId: 'vision-1', text: 'describe', contextMode: 'isolated', images: [image] };
    const queued = await submit(task);
    assert.equal(queued.job.imageCount, 1);
    assert.equal(queued.job.contextMode, 'isolated');
    const final = await completed(task.requestId);
    assert.equal(final.job.imageCount, 1);
    assert.equal(final.job.state, 'needs-login');
    const replay = await submit(task);
    assert.equal(replay.job.id, task.requestId);
    const detail = await request(persona);
    assert.equal(detail.messages.filter(m => m.id === task.requestId).length, 1);
    assert.doesNotMatch(JSON.stringify([queued, final, replay]), /iVBOR|data:image/);
    const dir = path.join(home, '.keepwork-mcp', 'personas-v1');
    const saved = fs.readdirSync(dir).filter(file => /^[a-f0-9]{64}\.json$/.test(file));
    assert.equal(saved.length, 1);
    assert.doesNotMatch(fs.readFileSync(path.join(dir, saved[0]), 'utf8'), /iVBOR|data:image/);
  });

  test(engine + ': DingTalk conversation refresh recovers a sent image once without sending or marking read', options, async t => {
    const { request, root, bin } = await client(t, engine);
    const page = path.join(root, '.dws-thread-page.json');
    const called = path.join(root, '.dws-thread-called');
    const connection = await request(persona + '/channel-connect', { root, channel: 'dingtalk' });
    assert.equal(connection.status, 'listening');
    const binding = (await request(persona)).channels.find(row => row.id === connection.id);
    assert.equal(binding.inboxConversationRefreshVersion, 1);
    assert.equal(binding.inboxRefreshVersion, 1);
    const seed = {
      type: 'user_im_message_receive_group', sender_open_dingtalk_id: 'peer', corp_id: 'corp1',
      create_time: Date.now(), conversation_id: 'cid1', message_id: 'seed-1',
      content: 'Existing message', msg_type: 'text',
    };
    const target = { binding: binding.id, conversation: seed.conversation_id };
    const input = path.join(root, '.dws-events-1');
    fs.writeFileSync(input + '.tmp', JSON.stringify(seed) + '\n');
    fs.renameSync(input + '.tmp', input);
    const inbox = () => request(persona + '/inbox?binding=' + binding.id + '&conversation=cid1');
    const conversations = async () => (await request(persona + '/inbox?binding=' + binding.id)).conversations;
    const before = await eventually(inbox, box => box.messages.some(row => row.id === seed.message_id));
    const unread = (await conversations()).find(row => row.id === target.conversation).unread;
    assert.ok(unread > 0);

    const route = persona + '/inbox-conversation-refresh';
    const data = { ...target, messageId: 'image-1' };
    const resource = '@fixture_media_1';
    const text = '[图片消息](mediaId=' + resource + ')Sent from DingTalk';
    const { row, ledger, write } = imageLedger(bin, data, 'oid-1', text, resource);
    const messages = [
      { ...row, createTime: Date.now() },
      { messageId: seed.message_id, senderId: 'peer', text: seed.content, conversationId: seed.conversation_id,
        messageType: 'text', createTime: seed.create_time },
    ];
    const writePage = (hasMore, changes) => fs.writeFileSync(page, JSON.stringify({
      contractVersion: 'im.message-list.v1', complete: !hasMore, hasMore, paginationKnown: true,
      partial: false, truncated: false, stopReason: hasMore ? 'single_page' : 'range_start',
      messages, count: messages.length, failedCount: 0, failures: [], ...changes,
    }));
    writePage(true, { messages: [messages[0], { ...messages[1], conversationId: 'cid-other' }] });
    await request(route, target, true, 'b'.repeat(32));
    await request(route, { ...target, conversation: 'cid-other' }, true);
    await request(route, { binding: binding.id }, true);
    assert.equal(fs.existsSync(called), false, 'ownership and known conversation are required before calling DWS');
    await request(route, target, true);
    assert.deepEqual((await inbox()).messages.map(m => m.id), [seed.message_id], 'reject mixed conversations atomically');
    for (const imported of [1, 0]) {
      writePage(imported === 1);
      const result = await request(route, target);
      assert.equal(result.conversation, target.conversation);
      assert.equal(result.status, 'current');
      assert.equal(result.imported, imported);
    }
    writePage(true, { truncated: true });
    assert.equal((await request(route, target)).status, 'partial');
    assert.equal(fs.existsSync(called), true);
    const after = await inbox();
    assert.deepEqual(after.messages.map(m => [m.id, m.direction, m.text]),
      [[seed.message_id, 'in', seed.content], [data.messageId, 'out', text]]);
    assert.equal(after.paused, before.paused);
    const summary = (await conversations()).find(r => r.id === target.conversation);
    assert.equal(summary.unread, unread);
    assert.equal(summary.last.id, data.messageId);
    assert.equal(fs.existsSync(path.join(bin, 'download-cwd')), false, 'history read does not eagerly download files');
    write({ ...ledger, messages: [{ ...row, senderId: 'peer' }] });
    await request(persona + '/inbox-images', data, true);
    write(ledger);
    const downloaded = await request(persona + '/inbox-images', data);
    assert.deepEqual(downloaded.images, [{ mimeType: 'image/png', data: png }]);
    // The original account-level refresh still works with only a binding.
    const legacy = await request(persona + '/inbox-refresh', { binding: binding.id });
    assert.equal(legacy.status, 'current');
    assert.equal(legacy.imported, 0);
    assert.deepEqual((await inbox()).messages.map(row => row.id), [seed.message_id, data.messageId]);
    assert.equal(fs.existsSync(path.join(root, '.dws-unexpected-write')), false);
  });

  test(engine + ': a native DingTalk image requires the owned inbox row and matching download ledger', options, async t => {
    const { request, root, bin } = await client(t, engine);
    const connection = await request(persona + '/channel-connect', { root, channel: 'dingtalk' });
    assert.equal(connection.status, 'listening');
    const binding = (await request(persona)).channels.find(row => row.id === connection.id);
    assert.equal(binding.profile, 'corp1:user1');
    assert.equal(binding.inboxImageVersion, 1);
    const resourceId = '@fixture_media_1';
    const text = '[图片消息](mediaId=' + resourceId + ')电梯';
    const data = { binding: binding.id, conversation: 'cid1', messageId: 'image-1' };
    const event = {
      type: 'user_im_message_receive_group', sender_open_dingtalk_id: 'peer', corp_id: 'corp1',
      create_time: Date.now(), conversation_id: data.conversation, message_id: data.messageId,
      content: text, msg_type: 'richText',
    };
    const input = path.join(root, '.dws-events-1');
    fs.writeFileSync(input + '.tmp', JSON.stringify(event) + '\n');
    fs.renameSync(input + '.tmp', input);
    const inbox = () => request(persona + '/inbox?binding=' + binding.id + '&conversation=cid1');
    await eventually(inbox, value => value.messages.some(row => row.id === data.messageId && row.text === text));

    const route = persona + '/inbox-images';
    const cwd = path.join(bin, 'download-cwd');
    await request(route, data, true, 'b'.repeat(32));
    await request(route, { ...data, conversation: 'other' }, true);
    await request(route, { ...data, messageId: 'missing' }, true);
    assert.equal(fs.existsSync(cwd), false, 'ownership and row resolution precede the CLI');
    const { row, download, ledger, write } = imageLedger(bin, data, 'peer', text, resourceId);
    write({ ...ledger, messages: [{ ...row, conversationId: 'other' }] });
    await request(route, data, true);
    write({ ...ledger, resourceDownloads: { ...ledger.resourceDownloads,
      downloads: [{ ...download, resourceId: '@unrelated' }] } });
    await request(route, data, true);
    write({ ...ledger, resourceDownloads: { ...ledger.resourceDownloads,
      downloads: [{ ...download, localPath: path.join(bin, 'fixture.png') }] } });
    await request(route, data, true);
    write(ledger);
    const result = await request(route, data);
    assert.equal(result.messageId, data.messageId);
    assert.deepEqual(result.images, [{ mimeType: 'image/png', data: png }]);
    const temp = fs.readFileSync(cwd, 'utf8');
    assert.notEqual(temp, root);
    await eventually(() => fs.existsSync(temp), exists => !exists);
    assert.doesNotMatch(JSON.stringify(await inbox()), /iVBOR|data:image/);
    assert.equal(fs.existsSync(path.join(root, '.dws-unexpected-write')), false);
  });
}

const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const crypto = require('node:crypto');
const { downloadArtifacts, githubEnvironment, directEnvironment, verifyReceipt, PROXY } =
  require('../.github/skills/rust-release/scripts/download-artifacts.cjs');
const { publishLocal } = require('../.github/skills/rust-release/scripts/publish-local.cjs');
const desktopPublisher = require('../apps/aichat-rust/scripts/publish-release.cjs');

const commit = 'a'.repeat(40);
const names = {
  desktop: ['aichat-rust-release-packages'],
  mcp: ['mcp-rust-validation-windows-x64', 'mcp-rust-validation-windows-arm64', 'mcp-rust-validation-macos-universal'],
};
const workflows = {
  desktop: '.github/workflows/aichat-rust-windows-release.yml',
  mcp: '.github/workflows/mcp-rust.yml',
};

function fixture(t, product = 'desktop', options = {}) {
  const temporary = fs.mkdtempSync(path.join(os.tmpdir(), 'keepwork-local-release-'));
  t.after(() => fs.rmSync(temporary, { recursive: true, force: true }));
  const output = path.join(temporary, 'download');
  const calls = [];
  const env = {
    PATH: '/fixture/path', GH_TOKEN: 'fixture-authentication',
    HTTPS_PROXY: 'http://wrong-proxy:8000', http_proxy: 'http://wrong-proxy:9000',
    NO_PROXY: '*', no_proxy: 'github.com',
  };
  const exec = (file, args, settings) => {
    calls.push({ file, args, settings });
    assert.equal(file, 'gh');
    if (args[0] === 'api') {
      if (args.some(arg => String(arg).includes('/artifacts'))) {
        return JSON.stringify([{ artifacts: options.artifacts || names[product].map((name, index) => ({
          id: index + 1, name, expired: false, size_in_bytes: 123,
          ...options.artifact,
        })) }]);
      }
      return JSON.stringify({
        id: 123, path: workflows[product], status: 'completed', conclusion: 'success',
        head_sha: commit, event: 'workflow_dispatch', ...options.run,
      });
    }
    assert.deepEqual(args.slice(0, 3), ['run', 'download', '123']);
    const directory = args[args.indexOf('--dir') + 1];
    fs.mkdirSync(directory, { recursive: true });
    fs.writeFileSync(path.join(directory, 'fixture.txt'), `fixture bytes for ${args[args.indexOf('--name') + 1]}`);
    options.populate?.(directory, args[args.indexOf('--name') + 1]);
    if (options.downloadFailure) throw new Error('fixture proxy unavailable');
    return '';
  };
  return { output, calls, env, exec, request: { product, runId: '123', commit, output, repository: 'fixture/repository' } };
}

test('GitHub downloads override inherited bypasses and proxy settings without mutating the caller environment', () => {
  const original = { HTTPS_PROXY: 'http://inherited', no_proxy: '*', GH_TOKEN: 'fixture-secret', PATH: '/fixture/path',
    KP_QINIU_ACCESS_KEY: 'fixture-access', KP_QINIU_SECRET_KEY: 'fixture-secret' };
  const snapshot = { ...original };
  const github = githubEnvironment(original);
  assert.equal(PROXY, 'http://127.0.0.1:7890');
  for (const key of ['HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY', 'http_proxy', 'https_proxy', 'all_proxy']) {
    assert.equal(github[key], PROXY, key);
  }
  for (const key of ['NO_PROXY', 'no_proxy']) assert.ok(!github[key], key);
  assert.equal(github.KP_QINIU_ACCESS_KEY, undefined, 'Qiniu access keys do not enter the GitHub download process');
  assert.equal(github.KP_QINIU_SECRET_KEY, undefined);
  assert.equal(directEnvironment(original).KP_QINIU_SECRET_KEY, original.KP_QINIU_SECRET_KEY);
  const direct = directEnvironment(github);
  for (const key of ['HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY', 'http_proxy', 'https_proxy', 'all_proxy']) {
    assert.ok(!direct[key], `Qiniu publication must not inherit ${key}`);
  }
  assert.equal(direct.GH_TOKEN, original.GH_TOKEN);
  assert.equal(direct.PATH, original.PATH);
  assert.deepEqual(original, snapshot);
});

for (const product of ['desktop', 'mcp']) {
  test(`downloads only the ${product} artifacts from the successful fixed source run through the local proxy`, t => {
    const f = fixture(t, product);
    downloadArtifacts(f.request, f);
    const downloads = f.calls.filter(call => call.args[0] === 'run');
    assert.deepEqual(downloads.map(call => call.args[call.args.indexOf('--name') + 1]), names[product]);
    for (const { settings, args } of f.calls) {
      assert.equal(settings.env.HTTPS_PROXY, PROXY);
      assert.equal(settings.env.http_proxy, PROXY);
      assert.ok(!settings.env.NO_PROXY);
      assert.ok(!settings.env.no_proxy);
      assert.equal(settings.env.GH_TOKEN, 'fixture-authentication');
      assert.equal(args.some(arg => String(arg).includes('fixture-authentication')), false);
    }
    assert.ok(verifyReceipt(f.output, { product, commit }));
    for (const name of names[product]) assert.ok(fs.existsSync(path.join(f.output, name, 'fixture.txt')));
    fs.appendFileSync(path.join(f.output, names[product][0], 'fixture.txt'), 'tampered bytes');
    assert.throws(() => verifyReceipt(f.output, { product, commit }), /size|hash|checksum|bytes|SHA-256/i);
  });
}

for (const [label, run] of [
  ['a different source commit', { head_sha: 'b'.repeat(40) }],
  ['a different workflow', { path: '.github/workflows/untrusted.yml' }],
  ['a different workflow run ID', { id: 456 }],
  ['an unfinished run', { status: 'in_progress', conclusion: null }],
  ['a failed run', { conclusion: 'failure' }],
  ['a pull request build', { event: 'pull_request' }],
]) {
  test(`refuses ${label} before downloading or producing a usable receipt`, t => {
    const f = fixture(t, 'desktop', { run });
    assert.throws(() => downloadArtifacts(f.request, f));
    assert.equal(f.calls.some(call => call.args[0] === 'run'), false);
    assert.throws(() => verifyReceipt(f.output, { product: 'desktop', commit }));
  });
}

test('expired artifacts are rejected before any download starts', t => {
  const f = fixture(t, 'desktop', { artifact: { expired: true } });
  assert.throws(() => downloadArtifacts(f.request, f));
  assert.equal(f.calls.some(call => call.args[0] === 'run'), false);
});

for (const [label, artifacts] of [
  ['missing', []],
  ['duplicate', [{ name: names.desktop[0], expired: false }, { name: names.desktop[0], expired: false }]],
]) {
  test(`${label} named artifacts are rejected before any download starts`, t => {
    const f = fixture(t, 'desktop', { artifacts });
    assert.throws(() => downloadArtifacts(f.request, f));
    assert.equal(f.calls.some(call => call.args[0] === 'run'), false);
  });
}

test('a failed download cannot leave a receipt that authorizes a partial publication', t => {
  const f = fixture(t, 'mcp', { downloadFailure: true });
  assert.throws(() => downloadArtifacts(f.request, f), /proxy unavailable/);
  assert.throws(() => verifyReceipt(f.output, { product: 'mcp', commit }));
});

test('an existing output directory cannot silently mix old files into a new run', t => {
  const f = fixture(t);
  fs.mkdirSync(f.output);
  fs.writeFileSync(path.join(f.output, 'keep.txt'), 'existing download');
  assert.throws(() => downloadArtifacts(f.request, f));
  assert.equal(fs.readFileSync(path.join(f.output, 'keep.txt'), 'utf8'), 'existing download');
  assert.equal(f.calls.some(call => call.args[0] === 'run'), false);
});

test('receipt identities cannot be reused for another product or source commit', t => {
  const f = fixture(t);
  downloadArtifacts(f.request, f);
  assert.throws(() => verifyReceipt(f.output, { product: 'mcp', commit }));
  assert.throws(() => verifyReceipt(f.output, { product: 'desktop', commit: 'b'.repeat(40) }));
});

test('receipt verification rejects files added after download and symbolic links', t => {
  const f = fixture(t);
  downloadArtifacts(f.request, f);
  const extra = path.join(f.output, names.desktop[0], 'extra.exe');
  fs.writeFileSync(extra, 'unverified installer');
  assert.throws(() => verifyReceipt(f.output, { product: 'desktop', commit }));
  fs.unlinkSync(extra);
  if (process.platform === 'win32') return; // Symlink creation requires extra Windows privileges.
  fs.symlinkSync(path.join(f.output, names.desktop[0], 'fixture.txt'), extra);
  assert.throws(() => verifyReceipt(f.output, { product: 'desktop', commit }), /symbolic link/i);
});

const version = '1.2.3';
const digest = bytes => crypto.createHash('sha256').update(bytes).digest('hex');
const credentials = { KP_QINIU_ACCESS_KEY: 'fixture-access', KP_QINIU_SECRET_KEY: 'fixture-secret' };
const dmgName = `Keepwork_${version}_universal.dmg`;
const signedDmg = Buffer.from('fixture local Developer ID signed, notarized and stapled DMG');

function desktopFixture(t, options = {}) {
  const f = fixture(t, 'desktop', {
    populate(directory) {
      const suffixes = ['x64-setup.exe', 'arm64-setup.exe'];
      if (!options.windowsOnly) suffixes.push('universal.dmg');
      for (const suffix of suffixes) {
        fs.writeFileSync(path.join(directory, `Keepwork_${version}_${suffix}`), `fixture ${suffix}`);
      }
      const entries = desktopPublisher.collectReleaseFiles(directory, version, options.windowsOnly ? 'windows' : 'all');
      const files = entries.map(entry => entry.name);
      for (const arch of ['x64', 'arm64']) {
        const name = `release-manifest-${version}-${arch}.json`;
        const installer = entries.find(entry => entry.name === `Keepwork_${version}_${arch}-setup.exe`);
        fs.writeFileSync(path.join(directory, name), JSON.stringify({
          desktopVersion: version, commit, platform: 'windows', arch, engine: 'rust',
          installer: { name: installer.name, size: installer.size, sha256: installer.sha256 },
          ...options.manifest,
        }));
        files.push(name);
      }
      const checksums = files.sort().map(name => `${digest(fs.readFileSync(path.join(directory, name)))}  ${name}`).join('\n');
      fs.writeFileSync(path.join(directory, `SHA256SUMS-${version}.txt`), checksums + '\n');
      if (options.ciFeeds) desktopPublisher.collectUpdateFeeds(entries, version, '2020-01-01T00:00:00.000Z');
    },
  });
  downloadArtifacts(f.request, f);
  const request = { product: 'desktop', artifacts: f.output, version, commit, tag: `v${version}` };
  const signedDirectory = path.join(path.dirname(f.output), 'signed');
  fs.mkdirSync(signedDirectory);
  const dmgPath = path.join(signedDirectory, dmgName);
  const macosReceipt = path.join(signedDirectory, 'macos-receipt.json');
  const receipt = {
    schemaVersion: 1, tag: request.tag, version, commit,
    notarizationId: 'c52475f7-5162-4245-a52f-ad012cbca55e',
    fileName: dmgName, size: signedDmg.length, sha256: digest(signedDmg),
  };
  fs.writeFileSync(dmgPath, signedDmg);
  fs.writeFileSync(macosReceipt, JSON.stringify(receipt));
  return {
    ...f, request, signedRequest: { ...request, macosReceipt }, dmgPath, macosReceipt, receipt,
    verifyMacDmg(file, { version: expectedVersion, commit: expectedCommit }) {
      assert.equal(expectedVersion, version);
      assert.equal(expectedCommit, commit);
      assert.deepEqual(fs.readFileSync(file), signedDmg);
    },
  };
}

test('local desktop publication defaults to a verified plan without credentials or GitHub mutations', async t => {
  const f = desktopFixture(t);
  const calls = [];
  const result = await publishLocal(f.request, { env: {}, exec: (...args) => calls.push(args) });
  assert.match(result.publication, /dry-run/);
  assert.deepEqual(calls, []);
});

test('missing local Qiniu credentials fail before creating a GitHub draft', async t => {
  const f = desktopFixture(t);
  const calls = [];
  await assert.rejects(publishLocal({ ...f.signedRequest, publish: true }, {
    env: {}, exec: (...args) => calls.push(args), verifyMacDmg: f.verifyMacDmg,
  }), /KP_QINIU/);
  assert.deepEqual(calls, []);
});

test('CI-only desktop evidence cannot authorize live publication', async t => {
  const f = desktopFixture(t);
  const calls = [];
  await assert.rejects(publishLocal({ ...f.request, publish: true }, {
    env: credentials, exec: (...args) => calls.push(args),
  }), /DMG|macOS|macos.receipt/i);
  assert.deepEqual(calls, []);
});

test('local signed DMG can be checked in a dry-run before any GitHub or CDN operation', async t => {
  const f = desktopFixture(t);
  const calls = [];
  const result = await publishLocal(f.signedRequest, {
    env: {}, exec: (...args) => calls.push(args),
    verifyMacDmg(file, expected) {
      calls.push('native verifier');
      f.verifyMacDmg(file, expected);
    },
  });
  assert.match(result.publication, /dry-run/);
  assert.deepEqual(calls, ['native verifier']);
  assert.ok(verifyReceipt(f.output, { product: 'desktop', commit }));
});

for (const [label, update] of [
  ['a different tag', f => ({ ...f.receipt, tag: 'v1.2.4' })],
  ['a different version', f => ({ ...f.receipt, version: '1.2.4' })],
  ['a different source commit', f => ({ ...f.receipt, commit: 'b'.repeat(40) })],
  ['an invalid notarization ID', f => ({ ...f.receipt, notarizationId: 'invalid-id' })],
  ['a mismatched name', f => ({ ...f.receipt, fileName: '../' + dmgName })],
  ['a mismatched size', f => ({ ...f.receipt, size: signedDmg.length - 1 })],
  ['a mismatched checksum', f => ({ ...f.receipt, sha256: 'b'.repeat(64) })],
]) {
  test(`desktop publication rejects a local DMG receipt with ${label}`, async t => {
    const f = desktopFixture(t);
    const calls = [];
    fs.writeFileSync(f.macosReceipt, JSON.stringify(update(f)));
    await assert.rejects(publishLocal({ ...f.signedRequest, publish: true }, {
      env: credentials, exec: (...args) => calls.push(args),
      verifyMacDmg: (...args) => calls.push(args),
    }));
    assert.deepEqual(calls, []);
  });
}

test('desktop publication fails before remote writes if native DMG verification fails', async t => {
  const f = desktopFixture(t);
  const calls = [];
  await assert.rejects(publishLocal({ ...f.signedRequest, publish: true }, {
    env: credentials, exec: (...args) => calls.push(args),
    verifyMacDmg() { throw Error('fixture missing notarization ticket'); },
  }), /missing notarization ticket/);
  assert.deepEqual(calls, []);
});

for (const field of ['macosReceipt', 'dmgPath']) {
  test(`desktop publication rejects a symbolic link for ${field}`, { skip: process.platform === 'win32' }, async t => {
    const f = desktopFixture(t);
    const calls = [];
    const file = f[field];
    fs.renameSync(file, file + '.original');
    fs.symlinkSync(file + '.original', file);
    await assert.rejects(publishLocal({ ...f.signedRequest, publish: true }, {
      env: credentials, exec: (...args) => calls.push(args),
      verifyMacDmg: (...args) => calls.push(args),
    }), /regular .* file|symbolic link|symlink/i);
    assert.deepEqual(calls, []);
  });
}

test('a Windows manifest from another source cannot be published even with valid file checksums', async t => {
  const f = desktopFixture(t, { manifest: { commit: 'b'.repeat(40) } });
  const calls = [];
  await assert.rejects(publishLocal({ ...f.request, publish: true }, {
    env: credentials, exec: (...args) => calls.push(args),
  }), /manifest identity/i);
  assert.deepEqual(calls, []);
});

test('failed desktop CDN verification leaves the draft unpublished and never replaces GitHub assets', async t => {
  const f = desktopFixture(t);
  const calls = [];
  const exec = (_file, args, settings) => {
    calls.push(args);
    assert.equal(settings.env.HTTPS_PROXY, PROXY);
    assert.equal(settings.env.KP_QINIU_ACCESS_KEY, undefined);
    assert.equal(settings.env.KP_QINIU_SECRET_KEY, undefined);
    if (args[0] === 'api') return commit;
    if (args[1] === 'view') throw Object.assign(new Error('Not Found'), { stderr: 'HTTP 404: Not Found' });
    assert.deepEqual(args.slice(0, 2), ['release', 'create']);
    return '';
  };
  await assert.rejects(publishLocal({ ...f.signedRequest, publish: true }, {
    env: { ...credentials, HTTPS_PROXY: PROXY }, exec,
    verifyMacDmg: f.verifyMacDmg,
    desktopPublisher: { ...desktopPublisher, async publishRelease() { throw Error('CDN checksum mismatch'); } },
  }), /CDN checksum mismatch/);
  assert.equal(calls.some(args => args[1] === 'create'), true);
  assert.equal(calls.some(args => args[1] === 'upload' || args.includes('--draft=false')), false);
});

test('successful local desktop publication verifies CDN before attachments, public state and Latest', async t => {
  for (const isDraft of [true, false]) await t.test(isDraft ? 'a new draft becomes Latest after verification' : 'an existing public release retains its Latest state', async t => {
    const f = desktopFixture(t);
    const events = [];
    const before = { ...process.env };
    const exec = (_file, args, settings) => {
      assert.equal(settings.env.HTTPS_PROXY, PROXY);
      assert.equal(settings.env.http_proxy, PROXY);
      assert.ok(!settings.env.NO_PROXY);
      assert.equal(settings.env.KP_QINIU_ACCESS_KEY, undefined);
      assert.equal(settings.env.KP_QINIU_SECRET_KEY, undefined);
      if (args[0] === 'api') return commit;
      if (args[1] === 'view') return JSON.stringify({ isDraft, body: 'existing notes' });
      if (args.includes('--draft=false')) assert.equal(args.includes('--latest'), isDraft,
        'retrying an already public release must not replace the latest newer release');
      events.push(args[1] === 'upload' ? 'assets' : args.includes('--draft=false') ? 'public' : 'notes');
      return '';
    };
    const result = await publishLocal({ ...f.signedRequest, publish: true }, {
      exec, env: { ...credentials, HTTPS_PROXY: PROXY, http_proxy: PROXY, NO_PROXY: '*' },
      verifyMacDmg: f.verifyMacDmg,
      desktopPublisher: {
        ...desktopPublisher,
        async publishRelease(_entries, config, { github }) {
          assert.equal(config.accessKey, credentials.KP_QINIU_ACCESS_KEY);
          assert.ok(!process.env.HTTPS_PROXY);
          assert.ok(!process.env.http_proxy);
          assert.equal(await github.readBody(), 'existing notes');
          events.push('CDN-verified');
          await github.writeBody('existing notes and verified CDN links');
          return [];
        },
      },
    });
    assert.deepEqual(events, ['CDN-verified', 'notes', 'assets', 'public']);
    assert.match(result.publication, /published/);
    assert.deepEqual({ ...process.env }, before, 'temporary direct publication settings are restored');
  });
});

function desktopPublication(t, options = {}) {
  const f = desktopFixture(t, options);
  const remote = new Map();
  const uploads = [];
  const githubWrites = [];
  let body = 'original release notes';
  let isDraft = true;
  let interruptFeed = options.interruptFeed;
  const ciFiles = options.ciFeeds ? ['win32-x64', 'win32-arm64', 'darwin-universal'].map(target => {
    const file = path.join(f.output, names.desktop[0], 'update-feeds', target, 'latest-client.json');
    return { file, bytes: fs.readFileSync(file) };
  }) : [];
  const exec = (_file, args) => {
    if (args[0] === 'api') return commit;
    if (args[1] === 'view') return JSON.stringify({ isDraft, body });
    githubWrites.push(args);
    if (args[1] === 'upload' && options.windows) {
      assert.ok(!args.some(arg => arg.endsWith('.dmg')));
      const sums = args.find(arg => path.basename(arg) === `SHA256SUMS-Windows-${version}.txt`);
      const rows = fs.readFileSync(sums, 'utf8').trim().split('\n');
      assert.equal(rows.length, 4);
      for (const row of rows) {
        const [, hash, name] = row.match(/^([0-9a-f]{64})  (.+)$/);
        const asset = args.find(arg => path.basename(arg) === name);
        assert.match(name, /(?:-setup\.exe|-x64\.json|-arm64\.json)$/);
        assert.equal(digest(fs.readFileSync(asset)), hash);
      }
    } else if (args[1] === 'upload') {
      const attachment = args.find(arg => path.basename(arg) === dmgName);
      const sums = args.find(arg => path.basename(arg) === `SHA256SUMS-${version}.txt`);
      assert.deepEqual(fs.readFileSync(attachment), signedDmg);
      assert.ok(fs.readFileSync(sums, 'utf8').split(/\r?\n/).includes(`${digest(signedDmg)}  ${dmgName}`));
    }
    if (args.includes('--notes-file')) body = fs.readFileSync(args[args.indexOf('--notes-file') + 1], 'utf8');
    if (args.includes('--draft=false')) isDraft = false;
    return '';
  };
  const transport = {
    async uploadEntry(config, entry) {
      const feed = entry.name.endsWith('latest-client.json');
      assert.equal(config.insertOnly, !feed);
      if (feed && entry.name === interruptFeed) {
        interruptFeed = undefined;
        throw Error('fixture interrupted feed upload');
      }
      if (!feed) assert.equal(remote.has(entry.url), false, 'retries must reuse existing immutable installers');
      remote.set(entry.url, fs.readFileSync(entry.filePath));
      uploads.push(entry.name);
    },
    async refreshUrls() {},
    async verifyEntriesWithRetry(entries) {
      for (const entry of entries) {
        const bytes = remote.get(entry.url);
        assert.ok(bytes, 'verification requires uploaded CDN bytes: ' + entry.name);
        assert.equal(bytes.length, entry.size);
        assert.equal(digest(bytes), entry.sha256);
      }
    },
  };
  const dependencies = {
    env: credentials, exec, verifyMacDmg: f.verifyMacDmg,
    desktopPublisher: {
      ...desktopPublisher,
      async publishRelease(entries, config, settings) {
        return desktopPublisher.publishRelease(entries, config, {
          ...settings, transport, publishedAt: '2026-01-01T00:00:00.000Z',
          async fetchImpl(url) {
            const parsed = new URL(url);
            if (options.windows) assert.doesNotMatch(parsed.pathname, /darwin|\.dmg/);
            const bytes = remote.get(parsed.origin + parsed.pathname);
            return bytes ? new Response(bytes) : new Response('', { status: 404 });
          },
        });
      },
    },
  };
  const request = options.windows ? { ...f.request, platform: 'windows', publish: true }
    : { ...f.signedRequest, publish: true };
  return {
    ...f, uploads, githubWrites, publish: () => publishLocal(request, dependencies),
    verifyOriginal() {
      assert.ok(verifyReceipt(f.output, { product: 'desktop', commit }));
      for (const { file, bytes } of ciFiles) assert.deepEqual(fs.readFileSync(file), bytes,
        'the original CI-generated feed bytes must remain unchanged');
    },
    verifyPublishedDmg() {
      const feedUrl = 'https://cdn.keepwork.com/keepwork/aichat-rust/darwin-universal/latest-client.json';
      const { installer } = JSON.parse(remote.get(feedUrl));
      assert.equal(installer.size, signedDmg.length);
      assert.equal(installer.sha256, digest(signedDmg));
      assert.deepEqual(remote.get(installer.url), signedDmg);
    },
  };
}

test('real desktop publication preserves downloaded evidence and permits an identical successful retry', async t => {
  for (const ciFeeds of [false, true]) await t.test(ciFeeds ? 'with original CI feeds' : 'without original CI feeds', async t => {
    const f = desktopPublication(t, { ciFeeds });
    assert.match((await f.publish()).publication, /published/);
    f.verifyPublishedDmg();
    f.verifyOriginal();
    assert.match((await f.publish()).publication, /published/);
    f.verifyOriginal();
    assert.equal(f.uploads.filter(name => !name.endsWith('latest-client.json')).length, 3,
      'a successful retry does not replace any installer');
    assert.equal(f.uploads.filter(name => name.endsWith('latest-client.json')).length, 6);
  });
});

test('Windows desktop publication verifies both installers and only promotes Windows feeds and assets', async t => {
  const f = desktopPublication(t, { windows: true, ciFeeds: true });
  await f.publish();
  assert.deepEqual(f.uploads.sort(), [`Keepwork_${version}_x64-setup.exe`, `Keepwork_${version}_arm64-setup.exe`,
    'win32-arm64/latest-client.json', 'win32-x64/latest-client.json'].sort());
  f.verifyOriginal();
  await assert.rejects(publishLocal({ ...f.signedRequest, platform: 'windows' }, { env: {} }), /macOS receipt/);
});

test('a Windows-only CI bundle publishes through the Windows path and fails the all-platform preflight', async t => {
  const f = desktopPublication(t, { windows: true, windowsOnly: true });
  await assert.rejects(publishLocal(f.request, { env: {} }), /universal\.dmg/);
  await f.publish();
  assert.deepEqual(f.uploads.sort(), [`Keepwork_${version}_x64-setup.exe`, `Keepwork_${version}_arm64-setup.exe`,
    'win32-arm64/latest-client.json', 'win32-x64/latest-client.json'].sort());
  f.verifyOriginal();
});

test('an interrupted real desktop feed upload preserves evidence and permits the same publication to resume', async t => {
  for (const ciFeeds of [false, true]) await t.test(ciFeeds ? 'with original CI feeds' : 'without original CI feeds', async t => {
    const f = desktopPublication(t, { ciFeeds, interruptFeed: 'win32-arm64/latest-client.json' });
    await assert.rejects(f.publish(), /interrupted feed upload/);
    assert.equal(f.githubWrites.length, 0, 'a partially promoted feed must not publish GitHub notes or assets');
    assert.ok(f.uploads.includes('win32-x64/latest-client.json'), 'failure follows a completed feed upload');
    f.verifyOriginal();
    assert.match((await f.publish()).publication, /published/);
    f.verifyOriginal();
    assert.equal(f.uploads.filter(name => !name.endsWith('latest-client.json')).length, 3,
      'resume reuses all previously uploaded immutable installer bytes');
    assert.equal(f.uploads.filter(name => name.endsWith('latest-client.json')).length, 4);
  });
});

function mcpFixture(t) {
  const f = fixture(t, 'mcp', {
    populate(directory, artifact) {
      const targets = artifact.endsWith('macos-universal') ? ['macos-arm64', 'macos-x64'] : [artifact.replace('mcp-rust-validation-', '')];
      fs.mkdirSync(path.join(directory, 'package'));
      for (const target of targets) {
        fs.writeFileSync(path.join(directory, 'package', `${target}.zip`), `fixture ${target}`);
        fs.writeFileSync(path.join(directory, `report-${target}.json`), '{}');
      }
    },
  });
  downloadArtifacts(f.request, f);
  const events = [];
  const publisher = {
    collectRelease(directory, identity) {
      events.push(`collect:${identity.target}`);
      const filePath = path.join(directory, `${identity.target}.zip`);
      return { target: identity.target, metadata: identity, archive: {
        filePath, name: `${identity.target}.zip`, remoteKey: `${identity.target}.zip`,
        url: `https://cdn.keepwork.com/fixture/${identity.target}.zip`, size: fs.statSync(filePath).size,
        sha256: digest(fs.readFileSync(filePath)),
      } };
    },
    async verifyAcceptance(reportFile, release, { acceptance }) {
      assert.equal(path.basename(reportFile), `report-${release.target}.json`);
      assert.equal(acceptance, 'deferred');
      events.push(`verify:${release.target}`);
    },
    async publishRelease(release, config, { acceptance }) {
      assert.equal(config.secretKey, credentials.KP_QINIU_SECRET_KEY);
      assert.equal(acceptance, 'deferred');
      events.push(`publish:${release.target}`);
      return { deferredGates: [], feed: { ...release.archive, name: `${release.target}.json` } };
    },
  };
  return { ...f, events, publisher,
    request: { product: 'mcp', artifacts: f.output, version, commit, acceptance: 'deferred', publish: true } };
}

test('all four MCP targets must pass acceptance before the first upload or feed promotion', async t => {
  const f = mcpFixture(t);
  const result = await publishLocal(f.request, { env: credentials, mcpPublisher: f.publisher });
  assert.match(result.publication, /published/);
  const targets = ['windows-x64', 'windows-arm64', 'macos-arm64', 'macos-x64'];
  const firstWrite = f.events.findIndex(event => event.startsWith('publish:'));
  for (const target of targets) assert.ok(f.events.indexOf(`verify:${target}`) < firstWrite);
  assert.deepEqual(f.events.filter(event => event.startsWith('publish:')), targets.map(target => `publish:${target}`));
});

test('Windows MCP publication checks both targets before promoting only their channels', async t => {
  const f = mcpFixture(t);
  await publishLocal({ ...f.request, platform: 'windows' }, { env: credentials, mcpPublisher: f.publisher });
  assert.deepEqual(f.events, ['collect:windows-x64', 'verify:windows-x64', 'collect:windows-arm64',
    'verify:windows-arm64', 'publish:windows-x64', 'publish:windows-arm64']);
});

test('a rejected final MCP target prevents every platform upload', async t => {
  const f = mcpFixture(t);
  const verify = f.publisher.verifyAcceptance;
  f.publisher.verifyAcceptance = async (...args) => {
    await verify(...args);
    if (args[1].target === 'macos-x64') throw Error('last platform evidence mismatch');
  };
  await assert.rejects(publishLocal(f.request, { env: credentials, mcpPublisher: f.publisher }), /last platform/);
  assert.equal(f.events.some(event => event.startsWith('publish:')), false);
});

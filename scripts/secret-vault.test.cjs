const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const ts = require('typescript');

function loadTsModule(relPath, extraMocks = {}) {
    const absPath = path.join(__dirname, '..', relPath);
    const cache = new Map();
    function compile(file) {
        const key = path.resolve(file);
        if (cache.has(key)) return cache.get(key).exports;
        const mod = { exports: {} };
        cache.set(key, mod);
        const source = fs.readFileSync(key, 'utf8');
        const transpiled = ts.transpileModule(source, {
            compilerOptions: {
                module: ts.ModuleKind.CommonJS,
                target: ts.ScriptTarget.ES2022,
                esModuleInterop: true,
            },
        }).outputText;
        const localRequire = (spec) => {
            if (Object.prototype.hasOwnProperty.call(extraMocks, spec)) {
                return extraMocks[spec];
            }
            if (spec.startsWith('.')) {
                const base = path.resolve(path.dirname(key), spec);
                for (const candidate of [base + '.ts', path.join(base, 'index.ts')]) {
                    if (fs.existsSync(candidate)) return compile(candidate);
                }
            }
            return require(spec);
        };
        const fn = new Function('require', 'module', 'exports', '__filename', '__dirname', transpiled);
        fn(localRequire, mod, mod.exports, key, path.dirname(key));
        return mod.exports;
    }
    return compile(absPath);
}

const vaultMod = loadTsModule('src/core/secretVault.ts');
const claudeMod = loadTsModule('src/core/claudeProfiles.ts');
const opencodeMod = loadTsModule('src/core/opencodeConfig.ts');
const baifanMod = loadTsModule('src/core/baifanBridge.ts');

function createKeyringFixture(platform) {
    const keys = new Map();
    const calls = [];
    let locked = false;
    const ok = (stdout = '') => ({ status: 0, stdout });
    const failure = () => ({ status: 1, stdout: '' });

    function mockSpawn(program, args, options) {
        calls.push({ program, args });
        if (locked) return failure();
        if (platform === 'darwin') {
            assert.equal(program, '/usr/bin/security');
            if (args[0] === '-i') {
                const match = /^add-generic-password -s (\S+) -a ([a-f0-9]{64}) -w ([a-f0-9]{64})\s*$/.exec(options.input);
                assert.ok(match, 'macOS keychain write must arrive through stdin');
                keys.set(match[2], match[3]);
                return ok();
            }
            assert.equal(args[0], 'find-generic-password');
            const idx = args.indexOf('-a');
            const value = idx === -1 ? keys.values().next().value : keys.get(args[idx + 1]);
            return value ? ok(value) : failure();
        }
        assert.equal(program, '/usr/bin/secret-tool');
        if (args[0] === 'store') {
            assert.match(options.input, /^[a-f0-9]{64}$/);
            keys.set(args[args.indexOf('account') + 1], options.input);
            return ok();
        }
        assert.equal(args[0], 'lookup');
        const idx = args.indexOf('account');
        const value = idx === -1 ? keys.values().next().value : keys.get(args[idx + 1]);
        return value ? ok(value) : failure();
    }

    return {
        keys,
        calls,
        lock: () => { locked = true; },
        makeVault: (extra = {}) => vaultMod.createSecretVault({
            service: 'com.test.vault.v1',
            platform,
            spawnSync: mockSpawn,
            ...extra,
        }),
    };
}

test('defaultVaultServiceName derives from brand.config.json', () => {
    const brand = JSON.parse(fs.readFileSync(path.join(__dirname, '../brand.config.json'), 'utf8'));
    assert.equal(vaultMod.defaultVaultServiceName(), `com.${brand.local.mcpServiceName}.vault.v1`);
});

test('sealGcmWithKey / openGcmWithKey match canonical Rust cross-engine vector bit-for-bit', () => {
    const key = Buffer.alloc(32, 0x11);
    const iv = Buffer.alloc(12, 0x22);
    const scope = 'opencode-provider:http://127.0.0.1:11434/v1';
    const secret = 'sk-test-cross-engine-interop-42';
    const canonical = 'gcm1:02d449a31fbb267c8f352e9968a79e3e5fc95c1bbeaa502fd6454ebde5a4bedc:IiIiIiIiIiIiIiIiA51BkTGf4KMz7iJ5EqtpsGScKj2lvOtyhk2xTzuLjLt4+qOHR+jCPzc9ZZgk1Vc=';

    assert.equal(vaultMod.sealGcmWithKey(key, iv, scope, secret), canonical);
    assert.equal(vaultMod.openGcmWithKey(key, scope, canonical), secret);
    assert.throws(() => vaultMod.openGcmWithKey(key, 'wrong-scope', canonical), /安全凭据库不可用/);
});

for (const platform of ['darwin', 'linux']) {
    test(`${platform} SecretVault envelopes survive restart, hide keys from argv, and fail closed`, () => {
        const fixture = createKeyringFixture(platform);
        const scope = 'baifan:usr_mark:control_plane';
        const secret = 'bf_live_secret_token_' + 'a'.repeat(48);

        const sealed = fixture.makeVault().seal(scope, secret);
        assert.equal(fixture.keys.size, 1);
        assert.match(sealed, /^gcm1:[a-f0-9]{64}:[A-Za-z0-9+/]+=*$/);
        assert.equal(sealed.includes(secret), false);
        assert.equal(vaultMod.isSealedSecret(sealed), true);

        // Fresh vault instance (restart) opens cleanly
        assert.equal(fixture.makeVault().open(scope, sealed), secret);
        assert.equal(fixture.makeVault().openOrPlaintext(scope, sealed), secret);
        assert.equal(fixture.makeVault().openOrPlaintext(scope, 'legacy-plaintext-key'), 'legacy-plaintext-key');

        // AAD scope mismatch rejected
        assert.throws(() => fixture.makeVault().open('baifan:usr_other:control_plane', sealed), /安全凭据库不可用/);

        // Ciphertext tamper rejected
        const [prefix, id, b64] = sealed.split(':');
        const bytes = Buffer.from(b64, 'base64');
        bytes[bytes.length - 1] ^= 0x01;
        assert.throws(() => fixture.makeVault().open(scope, `${prefix}:${id}:${bytes.toString('base64')}`), /安全凭据库不可用/);

        // Broken gcm1: fails closed even in openOrPlaintext
        assert.throws(() => fixture.makeVault().openOrPlaintext(scope, 'gcm1:corrupted'), /安全凭据库不可用/);

        // Never leak secret or key hex in process argv
        const argvText = JSON.stringify(fixture.calls);
        assert.equal(argvText.includes(secret), false);
        for (const hexKey of fixture.keys.values()) {
            assert.equal(argvText.includes(hexKey), false);
        }

        // Missing key never replaces existing key slot
        fixture.keys.clear();
        assert.throws(() => fixture.makeVault().open(scope, sealed), /安全凭据库不可用/);
        assert.equal(fixture.keys.size, 0);

        // Locked keyring rejects sealing with sanitized message
        fixture.lock();
        assert.throws(() => fixture.makeVault().seal(scope, secret), (err) => {
            assert.equal(err.message, vaultMod.SECRET_VAULT_UNAVAILABLE);
            assert.equal(err.message.includes(secret), false);
            return true;
        });
    });
}

test('Windows DPAPI protects and unprotects credentials with scope binding', {
    skip: process.platform !== 'win32',
}, () => {
    const scope = 'baifan:win:dpapi';
    const secret = 'bf_win_dpapi_' + 'b'.repeat(40);
    const sealed = vaultMod.createSecretVault({ platform: 'win32', spawnSync }).seal(scope, secret);
    assert.match(sealed, /^dpapi1:/);
    assert.equal(sealed.includes(secret), false);
    assert.equal(vaultMod.createSecretVault({ platform: 'win32', spawnSync }).open(scope, sealed), secret);
    assert.throws(() => vaultMod.createSecretVault({ platform: 'win32', spawnSync }).open('other-scope', sealed));
});

test('ClaudeProfiles & OpenCodeConfig seal at rest when opted in and transparently read legacy plaintext', () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-vault-test-'));
    try {
        const fixture = createKeyringFixture('darwin');
        const vault = fixture.makeVault();

        // 1. ClaudeProfiles sealed round-trip
        const claudeFile = path.join(tmp, 'claude-profiles.json');
        const cp = new claudeMod.ClaudeProfiles(claudeFile, { vault, sealAtRest: true });
        const snap = cp.create({
            name: 'Anthropic Proxy',
            baseUrl: 'https://proxy.example.com',
            authType: 'apiKey',
            secret: 'sk-ant-top-secret-999',
            model: 'claude-sonnet-4-5',
        });
        const profId = snap.profiles[0].id;
        cp.activate(profId);

        const rawClaude = fs.readFileSync(claudeFile, 'utf8');
        assert.equal(rawClaude.includes('sk-ant-top-secret-999'), false, 'plaintext secret must not hit disk');
        assert.match(rawClaude, /"secret":"gcm1:[a-f0-9]{64}:/);

        // Reload in new instance using same keyring
        const cp2 = new claudeMod.ClaudeProfiles(claudeFile, { vault: fixture.makeVault(), sealAtRest: true });
        assert.equal(cp2.key, cp.key, 'in-memory profile key digest stays stable across sealed reload');
        assert.equal(cp2.environment({}).ANTHROPIC_API_KEY, 'sk-ant-top-secret-999');

        // 2. OpenCodeConfig sealed round-trip (v1 + v2 multi-model)
        const ocFile = path.join(tmp, 'opencode-provider.json');
        const oc = new opencodeMod.OpenCodeConfig(ocFile, { vault, sealAtRest: true });
        oc.call('PATCH', {
            name: 'DeepSeek Cloud',
            baseUrl: 'https://api.deepseek.com/v1',
            models: ['deepseek-chat', 'deepseek-reasoner'],
            apiKey: 'sk-deepseek-secret-777',
        });
        const rawV1 = fs.readFileSync(ocFile, 'utf8');
        const rawV2 = fs.readFileSync(path.join(tmp, 'opencode-provider-v2.json'), 'utf8');
        assert.equal(rawV1.includes('sk-deepseek-secret-777'), false);
        assert.equal(rawV2.includes('sk-deepseek-secret-777'), false);
        assert.match(rawV1, /"apiKey":"gcm1:[a-f0-9]{64}:/);

        const oc2 = new opencodeMod.OpenCodeConfig(ocFile, { vault: fixture.makeVault(), sealAtRest: true });
        const ocSnap = oc2.call('GET', {});
        assert.deepEqual(ocSnap.provider.models, ['deepseek-chat', 'deepseek-reasoner']);
        assert.equal(oc2.launch().environment().KEEPWORK_OPENCODE_API_KEY, 'sk-deepseek-secret-777');

        // 3. BaifanCredentialStore seals Control-Plane token & BYOK keys at rest
        const credFile = path.join(tmp, 'credentials.json');
        const store = new baifanMod.BaifanCredentialStore({ filePath: credFile, vault });
        store.set('usr_mark', 'control_plane_token', 'bf_jwt_secret_12345');
        const rawCred = fs.readFileSync(credFile, 'utf8');
        assert.equal(rawCred.includes('bf_jwt_secret_12345'), false);
        assert.match(rawCred, /gcm1:[a-f0-9]{64}:/);
        const store2 = new baifanMod.BaifanCredentialStore({ filePath: credFile, vault: fixture.makeVault() });
        assert.equal(store2.get('usr_mark', 'control_plane_token'), 'bf_jwt_secret_12345');
        assert.deepEqual(store2.listScopes(), ['baifan:usr_mark:control_plane_token']);
        assert.equal(store2.remove('usr_mark', 'control_plane_token'), true);
        assert.equal(store2.get('usr_mark', 'control_plane_token'), null);
    } finally {
        fs.rmSync(tmp, { recursive: true, force: true });
    }
});

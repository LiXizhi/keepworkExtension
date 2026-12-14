import { spawnSync as nodeSpawnSync, type SpawnSyncOptionsWithStringEncoding, type SpawnSyncReturns } from 'node:child_process';
import { createCipheriv, createDecipheriv, createHash, randomBytes as nodeRandomBytes } from 'node:crypto';
import * as fs from 'node:fs';
import * as path from 'node:path';

export interface SecretVault {
    seal(scope: string, secret: string): string;
    open(scope: string, sealed: string): string;
    openOrPlaintext(scope: string, value: string): string;
}

export type VaultSpawnFn = (
    program: string,
    args: string[],
    options: SpawnSyncOptionsWithStringEncoding,
) => Pick<SpawnSyncReturns<string>, 'status' | 'stdout' | 'error'>;

export interface SecretVaultOptions {
    /** OS keyring service identifier (defaults to `com.<brand.local.mcpServiceName>.vault.v1`). */
    service?: string;
    /** Human-readable label for Linux Secret Service entries. */
    label?: string;
    /** Platform override for deterministic offline testing. */
    platform?: NodeJS.Platform;
    /** Child-process runner override for deterministic offline testing. */
    spawnSync?: VaultSpawnFn;
    /** Random-bytes override for deterministic vector testing. */
    randomBytes?: (size: number) => Buffer;
}

export const SECRET_VAULT_UNAVAILABLE = '安全凭据库不可用，请解锁系统凭据库后重试';

const MAX_SEALED_LENGTH = 8192;
const MAX_SCOPE_BYTES = 512;
const HELPER_TIMEOUT_MS = 10_000;
const HELPER_MAX_BUFFER = 16_384;
const SAFE_SERVICE_RE = /^[A-Za-z0-9._-]{1,128}$/;
const HEX_64_RE = /^[a-f0-9]{64}$/;
const GCM1_RE = /^gcm1:([a-f0-9]{64}):([A-Za-z0-9+/]+=*)$/;
const DPAPI1_RE = /^dpapi1:([A-Za-z0-9+/]+=*)$/;

const unavailable = () => new Error(SECRET_VAULT_UNAVAILABLE);
const sha256Hex = (value: Buffer) => createHash('sha256').update(value).digest('hex');

let cachedDefaultService: string | undefined;

export function defaultVaultServiceName(): string {
    if (cachedDefaultService) return cachedDefaultService;
    let serviceName = 'keepwork-mcp';
    try {
        const brandPath = path.resolve(__dirname, '../../brand.config.json');
        if (fs.existsSync(brandPath)) {
            const parsed = JSON.parse(fs.readFileSync(brandPath, 'utf8'));
            const candidate = parsed?.local?.mcpServiceName;
            if (typeof candidate === 'string' && /^[A-Za-z0-9._-]{1,64}$/.test(candidate)) {
                serviceName = candidate;
            }
        }
    } catch {
        // Fallback to default service name when running outside the repository root.
    }
    cachedDefaultService = `com.${serviceName}.vault.v1`;
    return cachedDefaultService;
}

export function shouldSealSecretsAtRest(env: NodeJS.ProcessEnv = process.env): boolean {
    return env.KEEPWORK_SECRET_VAULT === '1' || env.BAIFAN_SECRET_VAULT === '1';
}

export function isSealedSecret(value: unknown): value is string {
    return typeof value === 'string' && (value.startsWith('gcm1:') || value.startsWith('dpapi1:'));
}

function validateScope(scope: string): string {
    if (
        typeof scope !== 'string'
        || !scope.trim()
        || Buffer.byteLength(scope, 'utf8') > MAX_SCOPE_BYTES
        || /[\u0000-\u001f\u007f]/.test(scope)
    ) {
        throw unavailable();
    }
    return scope;
}

/**
 * Pure AES-256-GCM envelope sealer matching Rust `secret_vault::seal_gcm_with_key`
 * and upstream `personaCredentials.ts`:
 *   `gcm1:<sha256_hex(key)>:<base64(iv_12 || tag_16 || ciphertext)>`
 * with `AAD = scope` (UTF-8 bytes).
 */
export function sealGcmWithKey(key: Buffer, iv: Buffer, scope: string, secret: string): string {
    if (key.length !== 32 || iv.length !== 12 || typeof secret !== 'string') {
        throw unavailable();
    }
    const cleanScope = validateScope(scope);
    const cipher = createCipheriv('aes-256-gcm', key, iv);
    cipher.setAAD(Buffer.from(cleanScope, 'utf8'));
    const encrypted = Buffer.concat([cipher.update(secret, 'utf8'), cipher.final()]);
    const blob = Buffer.concat([iv, cipher.getAuthTag(), encrypted]);
    const sealed = `gcm1:${sha256Hex(key)}:${blob.toString('base64')}`;
    if (sealed.length > MAX_SEALED_LENGTH) {
        throw unavailable();
    }
    return sealed;
}

/**
 * Pure AES-256-GCM envelope opener matching Rust `secret_vault::open_gcm_with_key`.
 */
export function openGcmWithKey(key: Buffer, scope: string, sealed: string): string {
    try {
        if (key.length !== 32 || typeof sealed !== 'string' || sealed.length > MAX_SEALED_LENGTH) {
            throw unavailable();
        }
        const cleanScope = validateScope(scope);
        const parts = GCM1_RE.exec(sealed);
        if (!parts || sha256Hex(key) !== parts[1]) {
            throw unavailable();
        }
        const data = Buffer.from(parts[2], 'base64');
        if (data.length < 28) {
            throw unavailable();
        }
        const iv = data.subarray(0, 12);
        const authTag = data.subarray(12, 28);
        const ciphertext = data.subarray(28);
        const decipher = createDecipheriv('aes-256-gcm', key, iv);
        decipher.setAAD(Buffer.from(cleanScope, 'utf8'));
        decipher.setAuthTag(authTag);
        return Buffer.concat([decipher.update(ciphertext), decipher.final()]).toString('utf8');
    } catch {
        throw unavailable();
    }
}

export function createSecretVault(options: SecretVaultOptions = {}): SecretVault {
    const service = options.service || defaultVaultServiceName();
    if (!SAFE_SERVICE_RE.test(service)) {
        throw unavailable();
    }
    const label = (options.label || 'MCP Secret Vault').replace(/[\u0000-\u001f\u007f]/g, '').trim() || 'MCP Secret Vault';
    const platform = options.platform || process.platform;
    const spawnFn: VaultSpawnFn = options.spawnSync || nodeSpawnSync;
    const rng = options.randomBytes || nodeRandomBytes;

    // Secrets travel through anonymous pipes. Never propagate a helper's output or command error.
    function run(program: string, args: string[], input = ''): string {
        const result = spawnFn(program, args, {
            input,
            encoding: 'utf8',
            windowsHide: true,
            timeout: HELPER_TIMEOUT_MS,
            maxBuffer: HELPER_MAX_BUFFER,
            stdio: ['pipe', 'pipe', 'ignore'],
        });
        if (result.error || result.status !== 0) {
            throw unavailable();
        }
        return String(result.stdout || '').trim();
    }

    function dpapi(operation: 'Protect' | 'Unprotect', scope: string, dataB64: string): string {
        const exe = path.join(
            process.env.SystemRoot || 'C:\\Windows',
            'System32',
            'WindowsPowerShell',
            'v1.0',
            'powershell.exe',
        );
        const script = [
            "$ErrorActionPreference='Stop'",
            'Add-Type -AssemblyName System.Security',
            '$entropy=[Convert]::FromBase64String([Console]::ReadLine())',
            '$data=[Convert]::FromBase64String([Console]::ReadLine())',
            `$result=[Security.Cryptography.ProtectedData]::${operation}($data,$entropy,[Security.Cryptography.DataProtectionScope]::CurrentUser)`,
            '[Console]::Write([Convert]::ToBase64String($result))',
        ].join(';');
        return run(
            exe,
            ['-NoLogo', '-NonInteractive', '-NoProfile', '-Command', script],
            `${Buffer.from(scope, 'utf8').toString('base64')}\n${dataB64}\n`,
        );
    }

    function lookupKey(id?: string): string {
        if (platform === 'darwin') {
            return run('/usr/bin/security', [
                'find-generic-password',
                '-s',
                service,
                ...(id ? ['-a', id] : []),
                '-w',
            ]);
        }
        if (platform === 'linux') {
            return run('/usr/bin/secret-tool', [
                'lookup',
                'service',
                service,
                ...(id ? ['account', id] : []),
            ]);
        }
        throw unavailable();
    }

    function registerKey(): Buffer {
        const key = rng(32);
        if (key.length !== 32) throw unavailable();
        const id = sha256Hex(key);
        const hex = key.toString('hex');
        // Each key has an immutable account. Concurrent first starts can safely create two keys.
        if (platform === 'darwin') {
            run('/usr/bin/security', ['-i'], `add-generic-password -s ${service} -a ${id} -w ${hex}\n`);
        } else if (platform === 'linux') {
            run('/usr/bin/secret-tool', ['store', `--label=${label}`, 'service', service, 'account', id], hex);
        } else {
            throw unavailable();
        }
        if (lookupKey(id) !== hex) {
            throw unavailable();
        }
        return key;
    }

    let currentKey: Buffer | undefined;

    function keyFor(id?: string): Buffer {
        if (currentKey && (!id || sha256Hex(currentKey) === id)) {
            return currentKey;
        }
        let hex: string;
        try {
            hex = lookupKey(id);
        } catch {
            // A missing decryption key must never be replaced so locked keyrings stay recoverable.
            if (id) throw unavailable();
            currentKey = registerKey();
            return currentKey;
        }
        if (!HEX_64_RE.test(hex)) {
            throw unavailable();
        }
        const key = Buffer.from(hex, 'hex');
        if (id && sha256Hex(key) !== id) {
            throw unavailable();
        }
        currentKey = key;
        return key;
    }

    const vault: SecretVault = {
        seal(scope: string, secret: string): string {
            if (typeof secret !== 'string') throw unavailable();
            const cleanScope = validateScope(scope);
            if (platform === 'win32') {
                const sealed = 'dpapi1:' + dpapi('Protect', cleanScope, Buffer.from(secret, 'utf8').toString('base64'));
                if (sealed.length > MAX_SEALED_LENGTH) throw unavailable();
                return sealed;
            }
            const key = keyFor();
            const iv = rng(12);
            return sealGcmWithKey(key, iv, cleanScope, secret);
        },
        open(scope: string, sealed: string): string {
            try {
                if (typeof sealed !== 'string' || sealed.length > MAX_SEALED_LENGTH) {
                    throw unavailable();
                }
                const cleanScope = validateScope(scope);
                if (platform === 'win32') {
                    const dpapiParts = DPAPI1_RE.exec(sealed);
                    if (!dpapiParts) throw unavailable();
                    return Buffer.from(dpapi('Unprotect', cleanScope, dpapiParts[1]), 'base64').toString('utf8');
                }
                const gcmParts = GCM1_RE.exec(sealed);
                if (!gcmParts) throw unavailable();
                const key = keyFor(gcmParts[1]);
                return openGcmWithKey(key, cleanScope, sealed);
            } catch {
                throw unavailable();
            }
        },
        openOrPlaintext(scope: string, value: string): string {
            if (isSealedSecret(value)) {
                return vault.open(scope, value);
            }
            return value;
        },
    };

    return vault;
}

let sharedVault: SecretVault | undefined;

export function getSharedSecretVault(): SecretVault {
    if (!sharedVault) {
        sharedVault = createSecretVault();
    }
    return sharedVault;
}

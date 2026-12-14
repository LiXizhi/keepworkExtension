//! Cross-platform OS-backed secret vault for sealing local credentials at rest.
//!
//! Wire format is bit-for-bit interoperable with `src/core/secretVault.ts` (and
//! upstream `personaCredentials.ts`):
//! - macOS / Linux: `gcm1:<sha256_hex(key)>:<base64(iv_12 || tag_16 || ciphertext)>`
//!   with AES-256-GCM and `AAD = scope.as_bytes()`. Master keys live in macOS
//!   Keychain (`/usr/bin/security`) or Linux Secret Service (`/usr/bin/secret-tool`).
//! - Windows: `dpapi1:<base64>` using `CurrentUser` DPAPI with `entropy = scope`.
//!
//! Security invariants:
//! - Secrets and keyring master keys travel strictly through anonymous pipes;
//!   they never enter process argv.
//! - Helper stderr and OS error details are never surfaced to callers.
//! - Looking up a missing decryption key by hash never registers a replacement key.

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use rand::RngCore;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const SECRET_VAULT_UNAVAILABLE: &str = "安全凭据库不可用，请解锁系统凭据库后重试";

const MAX_SEALED_LEN: usize = 8192;
const MAX_SCOPE_BYTES: usize = 512;
const HELPER_TIMEOUT: Duration = Duration::from_secs(10);
const HELPER_MAX_OUTPUT: usize = 16_384;

pub fn default_vault_service_name() -> String {
    format!("com.{}.vault.v1", crate::brand::mcp_service_name())
}

pub fn should_seal_secrets_at_rest() -> bool {
    std::env::var("KEEPWORK_SECRET_VAULT").ok().as_deref() == Some("1")
        || std::env::var("BAIFAN_SECRET_VAULT").ok().as_deref() == Some("1")
}

pub fn is_sealed_secret(value: &str) -> bool {
    value.starts_with("gcm1:") || value.starts_with("dpapi1:")
}

fn unavailable() -> String {
    SECRET_VAULT_UNAVAILABLE.to_string()
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn is_lower_hex_64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn decode_hex_32(hex: &str) -> Result<[u8; 32], String> {
    if !is_lower_hex_64(hex) {
        return Err(unavailable());
    }
    let mut out = [0u8; 32];
    let bytes = hex.as_bytes();
    for i in 0..32 {
        let hi = hex_nibble(bytes[i * 2]).ok_or_else(unavailable)?;
        let lo = hex_nibble(bytes[i * 2 + 1]).ok_or_else(unavailable)?;
        out[i] = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn valid_service(service: &str) -> bool {
    !service.is_empty()
        && service.len() <= 128
        && service
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn validate_scope(scope: &str) -> Result<&str, String> {
    if scope.trim().is_empty()
        || scope.len() > MAX_SCOPE_BYTES
        || scope.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return Err(unavailable());
    }
    Ok(scope)
}

fn valid_base64_chars(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let trimmed = s.trim_end_matches('=');
    let pad = s.len() - trimmed.len();
    pad <= 2
        && !trimmed.is_empty()
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
}

/// Pure AES-256-GCM envelope sealer bit-for-bit compatible with Node `sealGcmWithKey`.
pub fn seal_gcm_with_key(
    key: &[u8; 32],
    iv: &[u8; 12],
    scope: &str,
    secret: &str,
) -> Result<String, String> {
    let clean_scope = validate_scope(scope)?;
    let unbound = UnboundKey::new(&AES_256_GCM, key).map_err(|_| unavailable())?;
    let aead_key = LessSafeKey::new(unbound);
    let nonce = Nonce::assume_unique_for_key(*iv);
    let mut ciphertext = secret.as_bytes().to_vec();
    let tag = aead_key
        .seal_in_place_separate_tag(nonce, Aad::from(clean_scope.as_bytes()), &mut ciphertext)
        .map_err(|_| unavailable())?;
    let mut blob = Vec::with_capacity(12 + 16 + ciphertext.len());
    blob.extend_from_slice(iv);
    blob.extend_from_slice(tag.as_ref());
    blob.extend_from_slice(&ciphertext);
    let sealed = format!("gcm1:{}:{}", sha256_hex(key), BASE64.encode(blob));
    if sealed.len() > MAX_SEALED_LEN {
        return Err(unavailable());
    }
    Ok(sealed)
}

/// Pure AES-256-GCM envelope opener bit-for-bit compatible with Node `openGcmWithKey`.
pub fn open_gcm_with_key(key: &[u8; 32], scope: &str, sealed: &str) -> Result<String, String> {
    if sealed.len() > MAX_SEALED_LEN {
        return Err(unavailable());
    }
    let clean_scope = validate_scope(scope)?;
    let (key_id, payload_b64) = parse_gcm1(sealed)?;
    if sha256_hex(key) != key_id {
        return Err(unavailable());
    }
    let blob = BASE64.decode(payload_b64).map_err(|_| unavailable())?;
    if blob.len() < 28 {
        return Err(unavailable());
    }
    let mut iv = [0u8; 12];
    iv.copy_from_slice(&blob[0..12]);
    let tag = &blob[12..28];
    let ciphertext = &blob[28..];
    let mut ct_and_tag = Vec::with_capacity(ciphertext.len() + 16);
    ct_and_tag.extend_from_slice(ciphertext);
    ct_and_tag.extend_from_slice(tag);

    let unbound = UnboundKey::new(&AES_256_GCM, key).map_err(|_| unavailable())?;
    let aead_key = LessSafeKey::new(unbound);
    let plaintext = aead_key
        .open_in_place(
            Nonce::assume_unique_for_key(iv),
            Aad::from(clean_scope.as_bytes()),
            &mut ct_and_tag,
        )
        .map_err(|_| unavailable())?;
    String::from_utf8(plaintext.to_vec()).map_err(|_| unavailable())
}

fn parse_gcm1(sealed: &str) -> Result<(&str, &str), String> {
    let rest = sealed.strip_prefix("gcm1:").ok_or_else(unavailable)?;
    let (key_id, payload) = rest.split_once(':').ok_or_else(unavailable)?;
    if !is_lower_hex_64(key_id) || !valid_base64_chars(payload) {
        return Err(unavailable());
    }
    Ok((key_id, payload))
}

fn parse_dpapi1(sealed: &str) -> Result<&str, String> {
    let payload = sealed.strip_prefix("dpapi1:").ok_or_else(unavailable)?;
    if !valid_base64_chars(payload) {
        return Err(unavailable());
    }
    Ok(payload)
}

pub trait KeyringBackend: Send + Sync {
    fn is_windows_dpapi(&self) -> bool {
        false
    }
    fn lookup_key(&self, service: &str, id: Option<&str>) -> Result<String, String>;
    fn store_key(&self, service: &str, label: &str, id: &str, hex_key: &str) -> Result<(), String>;
    fn dpapi_protect(&self, _scope: &str, _data_b64: &str) -> Result<String, String> {
        Err(unavailable())
    }
    fn dpapi_unprotect(&self, _scope: &str, _data_b64: &str) -> Result<String, String> {
        Err(unavailable())
    }
}

/// Runs a keyring helper with anonymous pipes, discarded stderr, bounded output, and timeout.
fn run_helper(program: &str, args: &[&str], input: &str) -> Result<String, String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|_| unavailable())?;
    if let Some(mut stdin) = child.stdin.take() {
        if !input.is_empty() && stdin.write_all(input.as_bytes()).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(unavailable());
        }
    }
    let stdout = child.stdout.take().ok_or_else(unavailable)?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut limited = stdout.take((HELPER_MAX_OUTPUT + 1) as u64);
        let _ = limited.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + HELPER_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(unavailable());
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(unavailable());
            }
        }
    };
    let output = reader.join().map_err(|_| unavailable())?;
    if !status.success() || output.len() > HELPER_MAX_OUTPUT {
        return Err(unavailable());
    }
    String::from_utf8(output)
        .map(|s| s.trim().to_string())
        .map_err(|_| unavailable())
}

#[cfg(windows)]
fn run_dpapi(operation: &str, scope: &str, data_b64: &str) -> Result<String, String> {
    let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    let exe = format!("{system_root}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe");
    let script = format!(
        "$ErrorActionPreference='Stop';\
         Add-Type -AssemblyName System.Security;\
         $entropy=[Convert]::FromBase64String([Console]::ReadLine());\
         $data=[Convert]::FromBase64String([Console]::ReadLine());\
         $result=[Security.Cryptography.ProtectedData]::{operation}($data,$entropy,[Security.Cryptography.DataProtectionScope]::CurrentUser);\
         [Console]::Write([Convert]::ToBase64String($result))"
    );
    let stdin = format!("{}\n{}\n", BASE64.encode(scope.as_bytes()), data_b64);
    run_helper(
        &exe,
        &[
            "-NoLogo",
            "-NonInteractive",
            "-NoProfile",
            "-Command",
            &script,
        ],
        &stdin,
    )
}

pub struct OsKeyringBackend;

impl KeyringBackend for OsKeyringBackend {
    fn is_windows_dpapi(&self) -> bool {
        cfg!(windows)
    }

    fn lookup_key(&self, service: &str, id: Option<&str>) -> Result<String, String> {
        #[cfg(target_os = "macos")]
        {
            let mut args = vec!["find-generic-password", "-s", service];
            if let Some(account) = id {
                args.push("-a");
                args.push(account);
            }
            args.push("-w");
            run_helper("/usr/bin/security", &args, "")
        }
        #[cfg(target_os = "linux")]
        {
            let mut args = vec!["lookup", "service", service];
            if let Some(account) = id {
                args.push("account");
                args.push(account);
            }
            run_helper("/usr/bin/secret-tool", &args, "")
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let _ = (service, id);
            Err(unavailable())
        }
    }

    fn store_key(&self, service: &str, label: &str, id: &str, hex_key: &str) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        {
            let _ = label;
            let command = format!("add-generic-password -s {service} -a {id} -w {hex_key}\n");
            run_helper("/usr/bin/security", &["-i"], &command)?;
            Ok(())
        }
        #[cfg(target_os = "linux")]
        {
            let label_arg = format!("--label={label}");
            run_helper(
                "/usr/bin/secret-tool",
                &["store", &label_arg, "service", service, "account", id],
                hex_key,
            )?;
            Ok(())
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let _ = (service, label, id, hex_key);
            Err(unavailable())
        }
    }

    #[cfg(windows)]
    fn dpapi_protect(&self, scope: &str, data_b64: &str) -> Result<String, String> {
        run_dpapi("Protect", scope, data_b64)
    }

    #[cfg(windows)]
    fn dpapi_unprotect(&self, scope: &str, data_b64: &str) -> Result<String, String> {
        run_dpapi("Unprotect", scope, data_b64)
    }
}

pub struct SecretVault {
    service: String,
    label: String,
    backend: Box<dyn KeyringBackend>,
    current_key: Mutex<Option<[u8; 32]>>,
}

impl SecretVault {
    pub fn system() -> Self {
        Self::with_backend(
            default_vault_service_name(),
            "MCP Secret Vault",
            Box::new(OsKeyringBackend),
        )
    }

    pub fn with_backend(
        service: impl Into<String>,
        label: impl Into<String>,
        backend: Box<dyn KeyringBackend>,
    ) -> Self {
        let label = label
            .into()
            .chars()
            .filter(|c| !c.is_control())
            .collect::<String>()
            .trim()
            .to_string();
        Self {
            service: service.into(),
            label: if label.is_empty() {
                "MCP Secret Vault".to_string()
            } else {
                label
            },
            backend,
            current_key: Mutex::new(None),
        }
    }

    fn key_for(&self, id: Option<&str>) -> Result<[u8; 32], String> {
        if !valid_service(&self.service) {
            return Err(unavailable());
        }
        let mut guard = self.current_key.lock().map_err(|_| unavailable())?;
        if let Some(cached) = *guard {
            if id.is_none_or(|expected| sha256_hex(&cached) == expected) {
                return Ok(cached);
            }
        }
        match self.backend.lookup_key(&self.service, id) {
            Ok(hex) => {
                let key = decode_hex_32(hex.trim())?;
                if id.is_some_and(|expected| sha256_hex(&key) != expected) {
                    return Err(unavailable());
                }
                *guard = Some(key);
                Ok(key)
            }
            Err(_) => {
                // Never overwrite/register when opening an existing envelope with a missing key.
                if id.is_some() {
                    return Err(unavailable());
                }
                let mut key = [0u8; 32];
                rand::rng().fill_bytes(&mut key);
                let key_id = sha256_hex(&key);
                let hex = encode_hex(&key);
                self.backend
                    .store_key(&self.service, &self.label, &key_id, &hex)
                    .map_err(|_| unavailable())?;
                let verify = self
                    .backend
                    .lookup_key(&self.service, Some(&key_id))
                    .map_err(|_| unavailable())?;
                if verify.trim() != hex {
                    return Err(unavailable());
                }
                *guard = Some(key);
                Ok(key)
            }
        }
    }

    pub fn seal(&self, scope: &str, secret: &str) -> Result<String, String> {
        let clean_scope = validate_scope(scope)?;
        if self.backend.is_windows_dpapi() {
            let protected = self
                .backend
                .dpapi_protect(clean_scope, &BASE64.encode(secret.as_bytes()))
                .map_err(|_| unavailable())?;
            let sealed = format!("dpapi1:{protected}");
            if sealed.len() > MAX_SEALED_LEN {
                return Err(unavailable());
            }
            return Ok(sealed);
        }
        let key = self.key_for(None)?;
        let mut iv = [0u8; 12];
        rand::rng().fill_bytes(&mut iv);
        seal_gcm_with_key(&key, &iv, clean_scope, secret)
    }

    pub fn open(&self, scope: &str, sealed: &str) -> Result<String, String> {
        if sealed.len() > MAX_SEALED_LEN {
            return Err(unavailable());
        }
        let clean_scope = validate_scope(scope)?;
        if self.backend.is_windows_dpapi() {
            let payload = parse_dpapi1(sealed)?;
            let plain_b64 = self
                .backend
                .dpapi_unprotect(clean_scope, payload)
                .map_err(|_| unavailable())?;
            let bytes = BASE64.decode(plain_b64).map_err(|_| unavailable())?;
            return String::from_utf8(bytes).map_err(|_| unavailable());
        }
        let (key_id, _) = parse_gcm1(sealed)?;
        let key = self.key_for(Some(key_id))?;
        open_gcm_with_key(&key, clean_scope, sealed)
    }

    pub fn open_or_plaintext(&self, scope: &str, value: &str) -> Result<String, String> {
        if is_sealed_secret(value) {
            self.open(scope, value)
        } else {
            Ok(value.to_string())
        }
    }
}

pub fn shared_secret_vault() -> &'static SecretVault {
    static SHARED: OnceLock<SecretVault> = OnceLock::new();
    SHARED.get_or_init(SecretVault::system)
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    #[derive(Default)]
    pub(crate) struct MemoryKeyring {
        keys: Mutex<BTreeMap<String, String>>,
        locked: Mutex<bool>,
    }

    impl MemoryKeyring {
        pub(crate) fn lock(&self) {
            *self.locked.lock().unwrap() = true;
        }
        pub(crate) fn clear(&self) {
            self.keys.lock().unwrap().clear();
        }
        pub(crate) fn len(&self) -> usize {
            self.keys.lock().unwrap().len()
        }
        pub(crate) fn vault(self: &Arc<Self>) -> Arc<SecretVault> {
            Arc::new(SecretVault::with_backend(
                "com.test.vault.v1",
                "Test Vault",
                Box::new(SharedMemoryBackend(self.clone())),
            ))
        }
    }

    struct SharedMemoryBackend(Arc<MemoryKeyring>);

    impl KeyringBackend for SharedMemoryBackend {
        fn lookup_key(&self, _service: &str, id: Option<&str>) -> Result<String, String> {
            if *self.0.locked.lock().unwrap() {
                return Err("locked".into());
            }
            let keys = self.0.keys.lock().unwrap();
            let value = match id {
                Some(account) => keys.get(account),
                None => keys.values().next(),
            };
            value.cloned().ok_or_else(|| "missing".into())
        }

        fn store_key(
            &self,
            _service: &str,
            _label: &str,
            id: &str,
            hex_key: &str,
        ) -> Result<(), String> {
            if *self.0.locked.lock().unwrap() {
                return Err("locked".into());
            }
            self.0
                .keys
                .lock()
                .unwrap()
                .insert(id.to_string(), hex_key.to_string());
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::MemoryKeyring;
    use super::*;

    #[test]
    fn vault_round_trip_scope_tamper_and_missing_key_recovery() {
        let store = std::sync::Arc::new(MemoryKeyring::default());
        let vault1 = store.vault();
        let scope = "claude-profile:prof-1";
        let secret = "sk-ant-secret-token-123456";
        let sealed = vault1.seal(scope, secret).unwrap();
        assert!(sealed.starts_with("gcm1:"));
        assert!(!sealed.contains(secret));
        assert_eq!(store.len(), 1);

        // New vault instance (simulating restart) opens seamlessly.
        let vault2 = store.vault();
        assert_eq!(vault2.open(scope, &sealed).unwrap(), secret);
        assert_eq!(vault2.open_or_plaintext(scope, &sealed).unwrap(), secret);
        assert_eq!(
            vault2.open_or_plaintext(scope, "legacy-plaintext").unwrap(),
            "legacy-plaintext"
        );

        // Wrong AAD scope must be rejected.
        assert_eq!(
            vault2.open("claude-profile:prof-2", &sealed).unwrap_err(),
            SECRET_VAULT_UNAVAILABLE
        );

        // Ciphertext tampering must be rejected.
        let mut parts = sealed.splitn(3, ':');
        let prefix = parts.next().unwrap();
        let key_id = parts.next().unwrap();
        let mut bytes = BASE64.decode(parts.next().unwrap()).unwrap();
        *bytes.last_mut().unwrap() ^= 0x01;
        let tampered = format!("{prefix}:{key_id}:{}", BASE64.encode(bytes));
        assert_eq!(
            vault2.open(scope, &tampered).unwrap_err(),
            SECRET_VAULT_UNAVAILABLE
        );

        // Truncated/malformed gcm1: value must fail closed even via open_or_plaintext.
        assert!(vault2.open_or_plaintext(scope, "gcm1:broken").is_err());

        // Missing key must NOT register a replacement key.
        store.clear();
        let vault3 = store.vault();
        assert!(vault3.open(scope, &sealed).is_err());
        assert_eq!(store.len(), 0);

        // Locked keyring rejects sealing with sanitized error.
        store.lock();
        assert_eq!(
            vault3.seal(scope, secret).unwrap_err(),
            SECRET_VAULT_UNAVAILABLE
        );
    }

    #[test]
    fn gcm_wire_format_is_bit_exact_with_node_secret_vault() {
        // Fixed deterministic test vector verified identically in scripts/secret-vault.test.cjs.
        let key = [0x11u8; 32];
        let iv = [0x22u8; 12];
        let scope = "opencode-provider:http://127.0.0.1:11434/v1";
        let secret = "sk-test-cross-engine-interop-42";
        let sealed = seal_gcm_with_key(&key, &iv, scope, secret).unwrap();
        assert_eq!(
            sealed,
            "gcm1:02d449a31fbb267c8f352e9968a79e3e5fc95c1bbeaa502fd6454ebde5a4bedc:IiIiIiIiIiIiIiIiA51BkTGf4KMz7iJ5EqtpsGScKj2lvOtyhk2xTzuLjLt4+qOHR+jCPzc9ZZgk1Vc="
        );
        let opened = open_gcm_with_key(&key, scope, &sealed).unwrap();
        assert_eq!(opened, secret);
    }
}

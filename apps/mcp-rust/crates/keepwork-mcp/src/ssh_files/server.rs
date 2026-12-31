use super::{error, CHUNK, COMMAND};
#[cfg(unix)]
use super::{identifier, now, FRAME, MAX_FILE, TTL};
use base64::Engine;
#[cfg(unix)]
use serde::Deserialize;
use serde_json::{json, Value};
#[cfg(unix)]
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::collections::BTreeMap;
#[cfg(unix)]
use std::io::{BufRead, Read, Write};
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;

#[cfg(unix)]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Policy {
    version: u32,
    expires_at: i64,
    roots: Vec<Grant>,
}
#[cfg(unix)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    id: String,
    name: String,
    path: PathBuf,
}
#[cfg(unix)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: String,
    method: String,
    #[serde(default)]
    params: Value,
}

#[cfg(unix)]
struct Service {
    policy: PathBuf,
    digest: Vec<u8>,
    roots: BTreeMap<String, (Grant, super::confined::Root)>,
    snapshots: BTreeMap<String, (String, Vec<u8>, i64)>,
}

// Local folders and the restricted SSH command accept the same read-only operations.
#[cfg(any(unix, windows))]
pub(super) fn validate_params(method: &str, params: &Value) -> Result<(), String> {
    let params = params.as_object().ok_or_else(error)?;
    let fields: &[&str] = match method {
        "hello" | "roots" => &[],
        "list" => &["rootId", "path", "offset"],
        "open" => &["rootId", "path"],
        "read" => &["handle", "offset"],
        "close" => &["handle"],
        _ => return Err("unsupported-operation".into()),
    };
    if params.keys().any(|key| !fields.contains(&key.as_str())) {
        return Err(error());
    }
    Ok(())
}

#[cfg(any(unix, windows))]
pub(super) fn list(root: &super::confined::Root, params: &Value) -> Result<Value, String> {
    let offset = params
        .get("offset")
        .map(|v| v.as_u64().ok_or_else(error))
        .transpose()?
        .unwrap_or(0);
    if offset > 4096 {
        return Err(error());
    }
    let offset = offset as usize;
    let (items, limited) = root.list(params["path"].as_str().unwrap_or(""))?;
    Ok(json!({
        "items": items.iter().skip(offset).take(12).collect::<Vec<_>>(),
        "next": (offset + 12 < items.len()).then_some(offset + 12),
        "limited": limited,
    }))
}

#[cfg(any(unix, windows))]
pub(super) fn chunk(bytes: &[u8], params: &Value) -> Result<Value, String> {
    let offset = params["offset"]
        .as_u64()
        .filter(|n| *n <= bytes.len() as u64)
        .ok_or_else(error)? as usize;
    let end = (offset + CHUNK).min(bytes.len());
    Ok(json!({
        "data": base64::engine::general_purpose::STANDARD.encode(&bytes[offset..end]),
        "next": (end < bytes.len()).then_some(end),
    }))
}

#[cfg(unix)]
impl Service {
    fn load(&mut self) -> Result<(), String> {
        use std::io::Read;
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&self.policy)
            .map_err(|_| error())?;
        let meta = file.metadata().map_err(|_| error())?;
        if !meta.is_file()
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.mode() & 0o077 != 0
            || meta.nlink() != 1
            || meta.len() > 16_384
        {
            return Err(error());
        }
        let mut bytes = Vec::new();
        file.take(16_385)
            .read_to_end(&mut bytes)
            .map_err(|_| error())?;
        let policy: Policy = serde_json::from_slice(&bytes).map_err(|_| error())?;
        if policy.version != 1
            || policy.expires_at <= now()
            || policy.roots.is_empty()
            || policy.roots.len() > 16
        {
            return Err(error());
        }
        let digest = Sha256::digest(&bytes).to_vec();
        if digest == self.digest {
            return Ok(());
        }
        self.snapshots.clear();
        let mut roots = BTreeMap::new();
        let policy_path = self.policy.canonicalize().map_err(|_| error())?;
        for grant in policy.roots {
            if !identifier(&grant.id)
                || grant.name.is_empty()
                || grant.name.len() > 120
                || roots.contains_key(&grant.id)
                || policy_path.starts_with(&grant.path)
            {
                return Err(error());
            }
            let root = super::confined::Root::open(&grant.path)?;
            roots.insert(grant.id.clone(), (grant, root));
        }
        self.roots = roots;
        self.digest = digest;
        Ok(())
    }
    fn execute(&mut self, request: &Request) -> Result<Value, String> {
        self.load()?;
        self.snapshots.retain(|_, (_, _, at)| now() - *at < TTL);
        let params = &request.params;
        validate_params(&request.method, params)?;
        if request.method == "hello" {
            return Ok(json!({"sshFilesVersion":1,"maxFile":MAX_FILE,"chunkSize":CHUNK}));
        }
        if request.method == "roots" {
            return Ok(
                json!({"roots":self.roots.values().filter(|(grant,root)| root.same(&grant.path)).map(|(grant,_)| json!({"id":grant.id,"name":grant.name})).collect::<Vec<_>>()}),
            );
        }
        if request.method == "list" || request.method == "open" {
            let id = params
                .get("rootId")
                .and_then(Value::as_str)
                .ok_or_else(error)?;
            let path = params.get("path").and_then(Value::as_str).unwrap_or("");
            let (grant, root) = self.roots.get(id).ok_or_else(error)?;
            if !root.same(&grant.path) {
                return Err(error());
            }
            if request.method == "list" {
                return list(root, params);
            }
            if self.snapshots.len() >= 4 {
                return Err("transfer-limit".into());
            }
            let bytes = root.read(path)?;
            if !root.same(&grant.path) {
                return Err(error());
            }
            let handle = uuid::Uuid::new_v4().to_string();
            let size = bytes.len();
            self.snapshots
                .insert(handle.clone(), (id.to_owned(), bytes, now()));
            return Ok(json!({"handle":handle,"size":size}));
        }
        let handle = params
            .get("handle")
            .and_then(Value::as_str)
            .ok_or_else(error)?;
        let (root_id, _, _) = self.snapshots.get(handle).ok_or_else(error)?;
        let (grant, root) = self.roots.get(root_id).ok_or_else(error)?;
        if !root.same(&grant.path) {
            return Err(error());
        }
        if request.method == "close" {
            self.snapshots.remove(handle);
            return Ok(json!({}));
        }
        let (_, bytes, at) = self.snapshots.get_mut(handle).ok_or_else(error)?;
        let result = chunk(bytes, params)?;
        *at = now();
        Ok(result)
    }
}

pub fn serve_stdio(policy: &Path) -> i32 {
    if std::env::var("SSH_ORIGINAL_COMMAND").is_ok_and(|value| value != COMMAND) {
        return 2;
    }
    #[cfg(not(unix))]
    {
        let _ = policy;
        eprintln!("Restricted SSH file server requires POSIX descriptor-relative access");
        2
    }
    #[cfg(unix)]
    {
        let mut service = Service {
            policy: policy.to_path_buf(),
            digest: vec![],
            roots: BTreeMap::new(),
            snapshots: BTreeMap::new(),
        };
        if service.load().is_err() {
            eprintln!("Invalid or expired private SSH file policy");
            return 2;
        }
        let stdin = std::io::stdin();
        let mut input = stdin.lock();
        let stdout = std::io::stdout();
        let mut output = stdout.lock();
        loop {
            let mut bytes = Vec::new();
            let length = match (&mut input)
                .take((FRAME + 1) as u64)
                .read_until(b'\n', &mut bytes)
            {
                Ok(length) => length,
                Err(_) => return 1,
            };
            if length == 0 {
                return 0;
            }
            if length > FRAME || bytes.last() != Some(&b'\n') {
                return 2;
            }
            let request: Request = match serde_json::from_slice(&bytes) {
                Ok(request) => request,
                Err(_) => return 2,
            };
            if !identifier(&request.id) {
                return 2;
            }
            let mut result = service.execute(&request);
            // Re-read policy immediately before delivery, including buffered snapshots.
            let digest = service.digest.clone();
            if service.load().is_err()
                || service.digest != digest
                || service
                    .roots
                    .values()
                    .any(|(grant, root)| !root.same(&grant.path))
            {
                result = Err(error());
            }
            let reply = match result {
                Ok(value) => json!({"id":request.id,"ok":true,"value":value}),
                Err(reason) => json!({"id":request.id,"ok":false,"error":reason}),
            };
            let line = match serde_json::to_vec(&reply) {
                Ok(line) if line.len() < FRAME => line,
                _ => return 2,
            };
            if output
                .write_all(&line)
                .and_then(|_| output.write_all(b"\n"))
                .and_then(|_| output.flush())
                .is_err()
            {
                return 1;
            }
        }
    }
}

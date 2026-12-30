//! Creates a separate OpenSSH identity for each access request, in the local daemon only.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::{self, Metadata, OpenOptions};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use uuid::Uuid;

const STORE: &str = ".identities";
const PRIVATE_KEY: &str = "identity.key";
const PUBLIC_KEY: &str = "identity.key.pub";
const KEYGEN: &str = "/usr/bin/ssh-keygen";
const MAX_IDENTITIES: usize = 128;
const UNAVAILABLE: &str = "ssh-identity-unavailable";
const MISSING: &str = "ssh-identity-missing";

pub(super) fn available() -> bool {
    super::client::available() && Path::new(KEYGEN).is_file()
}

fn owner_prefix(owner: &str) -> String {
    format!("{:x}-", Sha256::digest(owner.as_bytes()))
}

fn request_id(value: &str) -> Option<Uuid> {
    Uuid::parse_str(value)
        .ok()
        .filter(|id| id.to_string() == value)
}

fn owned(meta: &Metadata) -> bool {
    meta.uid() == unsafe { libc::geteuid() }
}

fn directory(path: &Path, create: bool) -> Result<(), &'static str> {
    if create {
        if let Err(error) = fs::DirBuilder::new().mode(0o700).create(path) {
            if error.kind() != ErrorKind::AlreadyExists {
                return Err(UNAVAILABLE);
            }
        }
    }
    let meta = path
        .symlink_metadata()
        .map_err(|error| match error.kind() {
            ErrorKind::NotFound => MISSING,
            _ => UNAVAILABLE,
        })?;
    if !meta.is_dir() || !owned(&meta) || meta.mode() & 0o077 != 0 {
        return Err(UNAVAILABLE);
    }
    Ok(())
}

fn existing(path: &Path) -> Result<Value, &'static str> {
    directory(path, false)?;
    let identity = path.join(PRIVATE_KEY);
    let private = identity.symlink_metadata().map_err(|_| MISSING)?;
    if !private.is_file() || !owned(&private) || private.nlink() != 1 || private.mode() & 0o077 != 0
    {
        return Err(UNAVAILABLE);
    }
    let public = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path.join(PUBLIC_KEY))
        .map_err(|error| match error.kind() {
            ErrorKind::NotFound => MISSING,
            _ => UNAVAILABLE,
        })?;
    let meta = public.metadata().map_err(|_| UNAVAILABLE)?;
    if !meta.is_file() || !owned(&meta) || meta.nlink() != 1 || meta.len() > 512 {
        return Err(UNAVAILABLE);
    }
    let mut text = String::new();
    public
        .take(513)
        .read_to_string(&mut text)
        .map_err(|_| UNAVAILABLE)?;
    let key = super::exports::public_key(text.trim()).map_err(|_| UNAVAILABLE)?;
    let identity_file = identity
        .to_str()
        .filter(|s| !s.chars().any(char::is_control))
        .ok_or(UNAVAILABLE)?;
    Ok(json!({"publicKey": key, "identityFile": identity_file}))
}

pub(super) fn validate_reference(
    home: &Path,
    owner: &str,
    path: &Path,
) -> Result<(), &'static str> {
    if path.as_os_str().is_empty() {
        return Ok(());
    }
    let Some(home) = home.canonicalize().ok() else {
        return Ok(());
    };
    let store = home.join(STORE);
    let actual = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if !path.starts_with(&store) && !actual.starts_with(&store) {
        return Ok(());
    }
    let relative = actual.strip_prefix(&store).map_err(|_| UNAVAILABLE)?;
    let dir = relative
        .parent()
        .and_then(Path::to_str)
        .ok_or(UNAVAILABLE)?;
    if path != actual
        || relative.file_name().and_then(|name| name.to_str()) != Some(PRIVATE_KEY)
        || dir
            .strip_prefix(&owner_prefix(owner))
            .and_then(request_id)
            .is_none()
    {
        return Err(UNAVAILABLE);
    }
    directory(&store, false)?;
    existing(&store.join(dir))?;
    Ok(())
}

struct Staging(PathBuf);

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) async fn prepare(home: &Path, owner: &str, body: &Value) -> Result<Value, String> {
    if !available() {
        return Err("ssh-identity-unsupported".into());
    }
    let id = body["requestId"]
        .as_str()
        .and_then(request_id)
        .ok_or(UNAVAILABLE)?;
    let create = match body.get("existingOnly") {
        None => true,
        Some(value) => !value.as_bool().ok_or(UNAVAILABLE)?,
    };
    directory(home, create)?;
    let store = home.canonicalize().map_err(|_| UNAVAILABLE)?.join(STORE);
    directory(&store, create)?;
    let destination = store.join(format!("{}{id}", owner_prefix(owner)));
    match destination.symlink_metadata() {
        Ok(_) => return Ok(existing(&destination)?),
        Err(error) if error.kind() == ErrorKind::NotFound && !create => return Err(MISSING.into()),
        Err(error) if error.kind() == ErrorKind::NotFound => (),
        Err(_) => return Err(UNAVAILABLE.into()),
    }
    if fs::read_dir(&store)
        .map_err(|_| UNAVAILABLE)?
        .take(MAX_IDENTITIES)
        .count()
        == MAX_IDENTITIES
    {
        return Err("ssh-identity-limit".into());
    }
    let staging = store.join(format!(".pending-{}", Uuid::new_v4()));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&staging)
        .map_err(|_| UNAVAILABLE)?;
    let staging = Staging(staging);
    let mut command = tokio::process::Command::new(KEYGEN);
    command
        .args([
            "-q",
            "-t",
            "ed25519",
            "-N",
            "",
            "-C",
            "Keepwork SSH files",
            "-f",
            PRIVATE_KEY,
        ])
        .current_dir(&staging.0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let status = tokio::time::timeout(Duration::from_secs(5), command.status())
        .await
        .map_err(|_| UNAVAILABLE)?
        .map_err(|_| UNAVAILABLE)?;
    if !status.success() {
        return Err(UNAVAILABLE.into());
    }
    existing(&staging.0)?;
    fs::rename(&staging.0, &destination).map_err(|_| UNAVAILABLE)?;
    Ok(existing(&destination)?)
}

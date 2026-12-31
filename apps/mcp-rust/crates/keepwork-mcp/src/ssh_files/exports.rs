//! Owner-created, per-key OpenSSH forced-command policies. No sshd configuration
//! or authorized_keys is modified automatically.
use super::error;
#[cfg(unix)]
use super::{identifier, now};
#[cfg(any(unix, test))]
use base64::Engine;
#[cfg(unix)]
use serde::Deserialize;
use serde::Serialize;
#[cfg(unix)]
use serde_json::json;
use serde_json::Value;
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;

#[cfg(unix)]
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Export {
    id: String,
    owner: String,
    name: String,
    root: PathBuf,
    root_id: String,
    expires_at: i64,
    public_key: String,
}
#[cfg(any(unix, test))]
fn quote(raw: &str) -> String {
    format!("'{}'", raw.replace('\'', "'\"'\"'"))
}
#[cfg(any(unix, test))]
pub(super) fn public_key(raw: &str) -> Result<String, String> {
    if raw.len() > 512 || raw.chars().any(char::is_control) {
        return Err(error());
    }
    let parts: Vec<_> = raw.split_whitespace().collect();
    if parts.len() < 2 || parts[0] != "ssh-ed25519" {
        return Err("ssh-ed25519-public-key-required".into());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(parts[1])
        .map_err(|_| error())?;
    if bytes.len() != 51 || &bytes[..19] != b"\0\0\0\x0bssh-ed25519\0\0\0\x20" {
        return Err(error());
    }
    Ok(format!("ssh-ed25519 {}", parts[1]))
}
pub(super) fn write(home: &Path, path: &Path, value: &impl Serialize) -> Result<(), String> {
    use std::io::Write;
    let bytes = serde_json::to_vec(value).map_err(|_| error())?;
    if bytes.len() > 262144 {
        return Err(error());
    }
    std::fs::create_dir_all(home).map_err(|_| error())?;
    if std::fs::symlink_metadata(home)
        .map_err(|_| error())?
        .file_type()
        .is_symlink()
    {
        return Err(error());
    }
    let temporary = home.join(format!("{}.tmp", uuid::Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        std::fs::set_permissions(home, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| error())?;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary).map_err(|_| error())?;
    if file
        .write_all(&bytes)
        .and_then(|_| file.sync_all())
        .and_then(|_| super::replace_file(&temporary, path))
        .is_err()
    {
        let _ = std::fs::remove_file(temporary);
        return Err(error());
    }
    Ok(())
}
#[cfg(unix)]
fn metadata_path(home: &Path, id: &str) -> Result<PathBuf, String> {
    uuid::Uuid::parse_str(id).map_err(|_| error())?;
    Ok(home.join(format!("export-{id}.meta.json")))
}
#[cfg(unix)]
fn load(home: &Path, id: &str, owner: &str) -> Result<Export, String> {
    let path = metadata_path(home, id)?;
    let info = std::fs::symlink_metadata(&path).map_err(|_| error())?;
    if !info.is_file() || info.file_type().is_symlink() || info.len() > 8192 {
        return Err(error());
    }
    let export: Export =
        serde_json::from_slice(&std::fs::read(path).map_err(|_| error())?).map_err(|_| error())?;
    if export.owner != owner || export.id != id {
        return Err(error());
    }
    Ok(export)
}
#[cfg(unix)]
fn view(home: &Path, export: &Export) -> Result<Value, String> {
    let binary = std::env::current_exe().map_err(|_| error())?;
    let policy = home.join(format!("export-{}.json", export.id));
    let command = format!(
        "{} --ssh-files-policy {}",
        quote(binary.to_str().ok_or_else(error)?),
        quote(policy.to_str().ok_or_else(error)?)
    );
    let command = command.replace('\\', "\\\\").replace('"', "\\\"");
    Ok(
        json!({"id":export.id,"name":export.name,"root":export.root,"rootId":export.root_id,"expiresAt":export.expires_at,
        "authorizedKey":format!("restrict,command=\"{command}\" {}",export.public_key)}),
    )
}
pub(super) fn execute(home: &Path, owner: &str, body: &Value) -> Result<Value, String> {
    #[cfg(not(unix))]
    {
        let _ = (home, owner, body);
        Err("ssh-file-export-requires-posix".into())
    }
    #[cfg(unix)]
    {
        let action = body["action"].as_str().unwrap_or("");
        if action == "export-list" {
            let mut exports = Vec::new();
            if let Ok(entries) = std::fs::read_dir(home) {
                for entry in entries.flatten().take(128) {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if let Some(id) = name
                        .strip_prefix("export-")
                        .and_then(|s| s.strip_suffix(".meta.json"))
                    {
                        if let Ok(export) = load(home, id, owner) {
                            exports.push(view(home, &export)?);
                        }
                    }
                }
            }
            return Ok(json!({"exports":exports}));
        }
        if action == "export-revoke" {
            let id = body["id"].as_str().ok_or_else(error)?;
            let export = load(home, id, owner)?;
            write(
                home,
                &home.join(format!("export-{id}.json")),
                &json!({"version":1,"expiresAt":0,"roots":[]}),
            )?;
            std::fs::remove_file(metadata_path(home, &export.id)?).map_err(|_| error())?;
            return Ok(json!({}));
        }
        if action != "export-create" {
            return Err("unsupported-operation".into());
        }
        let root = PathBuf::from(body["root"].as_str().ok_or_else(error)?);
        super::confined::Root::open(&root)?;
        let name = body["name"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 120 && !s.chars().any(char::is_control))
            .ok_or_else(error)?;
        let root_id = body["rootId"]
            .as_str()
            .filter(|s| identifier(s))
            .ok_or_else(error)?;
        let expires = body["expiresAt"]
            .as_i64()
            .filter(|t| *t > now() && *t <= now() + 7 * 24 * 60 * 60 * 1000)
            .ok_or_else(error)?;
        let key = public_key(body["publicKey"].as_str().ok_or_else(error)?)?;
        let export = Export {
            id: uuid::Uuid::new_v4().to_string(),
            owner: owner.into(),
            name: name.into(),
            root,
            root_id: root_id.into(),
            expires_at: expires,
            public_key: key,
        };
        let policy = home.join(format!("export-{}.json", export.id));
        if policy.starts_with(&export.root) {
            return Err(error());
        }
        write(
            home,
            &policy,
            &json!({"version":1,"expiresAt":export.expires_at,"roots":[{"id":export.root_id,"name":export.name,"path":export.root}]}),
        )?;
        write(home, &metadata_path(home, &export.id)?, &export)?;
        view(home, &export)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn key_options_and_private_material_cannot_enter_generated_forced_commands() {
        assert!(public_key("command=\"evil\" ssh-ed25519 AAAA").is_err());
        assert!(public_key("-----BEGIN OPENSSH PRIVATE KEY-----").is_err());
        assert!(public_key("ssh-ed25519 AAAA\ncommand=evil").is_err());
        assert_eq!(quote("/tmp/owner's binary"), "'/tmp/owner'\"'\"'s binary'");
    }
    #[cfg(unix)]
    #[test]
    fn export_is_private_owner_scoped_and_revokes_the_live_policy() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(uuid::Uuid::new_v4().to_string());
        let root = base.join("shared");
        let home = base.join("policies");
        std::fs::create_dir_all(&root).unwrap();
        let mut bytes = b"\0\0\0\x0bssh-ed25519\0\0\0\x20".to_vec();
        bytes.extend([7; 32]);
        let key = format!(
            "ssh-ed25519 {} fixture",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        );
        let result = execute(&home, "alice", &json!({"action":"export-create","name":"Docs","rootId":"docs","root":root,"expiresAt":now()+60000,"publicKey":key})).unwrap();
        let id = result["id"].as_str().unwrap();
        assert!(result["authorizedKey"]
            .as_str()
            .unwrap()
            .starts_with("restrict,command=\""));
        let policy = home.join(format!("export-{id}.json"));
        assert_eq!(
            std::fs::metadata(&policy).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            execute(&home, "bob", &json!({"action":"export-list"})).unwrap()["exports"],
            json!([])
        );
        assert!(execute(&home, "bob", &json!({"action":"export-revoke","id":id})).is_err());
        execute(&home, "alice", &json!({"action":"export-revoke","id":id})).unwrap();
        let tombstone: Value = serde_json::from_slice(&std::fs::read(&policy).unwrap()).unwrap();
        assert_eq!(tombstone["expiresAt"], 0);
        assert_eq!(
            execute(&home, "alice", &json!({"action":"export-list"})).unwrap()["exports"],
            json!([])
        );
        std::fs::remove_dir_all(base).unwrap();
    }
}

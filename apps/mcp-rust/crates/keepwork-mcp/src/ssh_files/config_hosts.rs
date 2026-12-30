//! Import suggestions for the local owner, never SSH execution settings.
//! In particular, even ssh -G could run a Match exec in a user's config.
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

const MAX_CONFIG: u64 = 256 * 1024;
const MAX_HOSTS: usize = 128;

pub(super) fn discover() -> Result<Value, String> {
    let home = crate::config::home_dir()
        .filter(|path| path.is_absolute())
        .ok_or("ssh-config-unavailable")?;
    match read_config(&home) {
        Ok(config) => Ok(parse(&home, &config)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(json!({"hosts":[]})),
        Err(_) => Err("ssh-config-unavailable".into()),
    }
}

fn read_config(home: &Path) -> io::Result<String> {
    let dir = home.join(".ssh");
    let path = dir.join("config");
    let folder = fs::symlink_metadata(&dir)?;
    let meta = fs::symlink_metadata(&path)?;
    if !folder.is_dir() || !meta.is_file() || meta.len() > MAX_CONFIG {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let opened = file.metadata()?;
    if !opened.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        for item in [&folder, &opened] {
            if item.uid() != unsafe { libc::getuid() } || item.mode() & 0o022 != 0 {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
        }
        if opened.nlink() != 1 {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    let mut text = String::new();
    file.take(MAX_CONFIG + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_CONFIG {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(text)
}

fn literal(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && s.len() <= 253
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b))
}

fn key_path(home: &Path, value: &str) -> Option<PathBuf> {
    if value.len() > 1024
        || value.contains(['%', '$', '"', '\''])
        || value.chars().any(char::is_control)
    {
        return None;
    }
    let path = match value.strip_prefix("~/") {
        Some(relative) => home.join(relative),
        None => PathBuf::from(value),
    };
    #[cfg(windows)]
    if !matches!(path.components().next(), Some(std::path::Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
    {
        return None;
    }
    path.is_absolute().then_some(path)
}

// Deliberately import only fields written inside a simple literal Host block.
// Never expand patterns, evaluate Match, follow Include, or read a key file.
#[derive(Default)]
struct Block<'a> {
    names: Vec<&'a str>,
    host: Option<&'a str>,
    user: Option<&'a str>,
    port: Option<u16>,
    key: Option<PathBuf>,
    skip: bool,
}

fn parse(home: &Path, text: &str) -> Value {
    let mut hosts = Vec::new();
    let mut seen = HashSet::new();
    let mut block = Block::default();
    let mut partial = false;
    for raw in text.lines().chain(["Host"]) {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let end = line.find([' ', '\t', '=']).unwrap_or(line.len());
        let keyword = line[..end].to_ascii_lowercase();
        let rest = line[end..].trim_start();
        let rest = rest.strip_prefix('=').unwrap_or(rest).trim_start();
        let value = rest
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(rest);
        if keyword == "host" || keyword == "match" {
            for alias in block.names {
                let host = block.host.unwrap_or(alias);
                if block.skip
                    || !literal(host)
                    || hosts.len() == MAX_HOSTS
                    || !seen.insert(alias.to_ascii_lowercase())
                {
                    partial = true;
                    continue;
                }
                hosts.push(json!({"name":alias, "host":host, "port":block.port.unwrap_or(22),
                    "user":block.user.unwrap_or(""), "identityFile":block.key.as_deref().unwrap_or(Path::new(""))}));
            }
            block = Block::default();
            if keyword == "match" || value.split_ascii_whitespace().any(|s| s.starts_with('!')) {
                partial = true;
                continue;
            }
            for alias in value.split_ascii_whitespace() {
                if alias.len() <= 120
                    && (literal(alias)
                        || super::identifier(alias)
                            && !alias.contains('@')
                            && !alias.starts_with('-'))
                {
                    block.names.push(alias);
                } else {
                    partial = true;
                }
            }
            continue;
        }
        if block.names.is_empty() {
            partial = true;
            continue;
        }
        match keyword.as_str() {
            "hostname" if block.host.is_none() => block.host = Some(value),
            "user"
                if block.user.is_none()
                    && value.len() <= 64
                    && super::identifier(value)
                    && !value.starts_with('-')
                    && !value.contains('@') =>
            {
                block.user = Some(value)
            }
            "port" if block.port.is_none() => {
                block.port = value.parse().ok().filter(|port| *port > 0);
                block.skip |= block.port.is_none();
            }
            "identityfile" if block.key.is_none() => {
                block.key = key_path(home, value);
                block.skip |= block.key.is_none();
            }
            "user" | "port" | "hostname" | "identityfile" | "include" | "proxycommand"
            | "proxyjump" | "hostkeyalias" | "userknownhostsfile" | "remotecommand"
            | "localcommand" => block.skip = true,
            _ => partial = true,
        }
    }
    json!({"hosts":hosts, "partial":partial})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_concrete_direct_hosts_and_explicit_fields_are_returned() {
        let home = std::env::temp_dir();
        let result = parse(
            &home,
            r#"
            Include other
            Host dev_box alias
              HostName = DEV.example # note
              User reader
              Port=2222
              IdentityFile "~/.ssh/dev key"
              SetEnv SECRET=no
            Host *
              ProxyCommand do-not-run
            Match exec "do-not-run"
              User other
            Host example.org
            Host jump
              ProxyJump bastion
            Host bad
              Port 65536
            Host dynamic
              IdentityFile ~/.ssh/%h
            Host dev_box
              HostName duplicate
            Host -option *.example.org
            Host v6
              HostName ::1
              User bob
        "#,
        );
        let hosts = result["hosts"].as_array().unwrap();
        assert_eq!(hosts.len(), 4);
        assert_eq!(
            hosts[0],
            json!({"name":"dev_box","host":"DEV.example","user":"reader","port":2222,"identityFile":home.join(".ssh/dev key")})
        );
        assert_eq!(hosts[1]["name"], "alias");
        assert_eq!(
            hosts[2],
            json!({"name":"example.org","host":"example.org","user":"","port":22,"identityFile":""})
        );
        assert_eq!(hosts[3]["host"], "::1");
        assert_eq!(result["partial"], true);
        assert!(!result.to_string().contains("SECRET"));
    }

    #[test]
    fn config_only_reads_a_bounded_regular_file_under_ssh() {
        let home = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let path = home.join(".ssh/config");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "Host dev").unwrap();
        assert_eq!(read_config(&home).unwrap(), "Host dev");
        fs::write(&path, vec![b'a'; MAX_CONFIG as usize + 1]).unwrap();
        assert!(read_config(&home).is_err());
        #[cfg(unix)]
        {
            fs::remove_file(&path).unwrap();
            fs::write(home.join("outside"), "Host private").unwrap();
            std::os::unix::fs::symlink(home.join("outside"), &path).unwrap();
            assert!(read_config(&home).is_err());
        }
        fs::remove_dir_all(home).unwrap();
    }
}

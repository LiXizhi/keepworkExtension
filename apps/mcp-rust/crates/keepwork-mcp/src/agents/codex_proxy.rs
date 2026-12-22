use serde_json::{json, Value};
use std::{ffi::OsString, io::Write, path::Path};
use tokio::process::Command;

pub(crate) const API: &str = "proxy-v1";
const BAD_URL: &str = "Invalid Codex proxy URL";
const READ_ERROR: &str = "Could not read Codex proxy settings";
const SAVE_ERROR: &str = "Could not save Codex proxy settings";
const MAX_URL: usize = 2048;

fn normalize(value: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(String::new());
    }
    let url = url::Url::parse(value).map_err(|_| BAD_URL)?;
    if value.len() > MAX_URL
        || value.chars().any(|c| c.is_whitespace() || c.is_control())
        || value.contains(['?', '#', '\\', '@'])
        || !matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h")
        || !value.split_once("://").is_some_and(|(_, authority)| {
            let host = authority.strip_suffix('/').unwrap_or(authority);
            !host.is_empty() && !host.contains('/')
        })
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || !matches!(url.path(), "" | "/")
    {
        return Err(BAD_URL.into());
    }
    let normalized = url.as_str().trim_end_matches('/');
    if normalized.len() > MAX_URL {
        return Err(BAD_URL.into());
    }
    Ok(normalized.to_owned())
}

pub(super) fn read(file: &Path) -> Result<String, String> {
    match file.metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Ok(meta) if meta.is_file() && meta.len() <= 16_384 => {}
        _ => return Err(READ_ERROR.into()),
    }
    let data: Value = serde_json::from_slice(&std::fs::read(file).map_err(|_| READ_ERROR)?)
        .map_err(|_| READ_ERROR)?;
    if data["version"] != 1 {
        return Err(READ_ERROR.into());
    }
    normalize(data["url"].as_str().ok_or(READ_ERROR)?).map_err(|_| READ_ERROR.into())
}

pub(super) fn snapshot(url: &str) -> Value {
    json!({"version": 1, "url": url})
}

pub(super) fn save(file: &Path, input: &Value) -> Result<Value, String> {
    if !input.as_object().is_some_and(|object| object.len() == 1) {
        return Err(BAD_URL.into());
    }
    let url = normalize(input["url"].as_str().ok_or(BAD_URL)?)?;
    let value = snapshot(&url);
    let parent = file.parent().ok_or(SAVE_ERROR)?;
    std::fs::create_dir_all(parent).map_err(|_| SAVE_ERROR)?;
    let temporary = parent.join(format!("codex-proxy-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| -> std::io::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut handle = options.open(&temporary)?;
        handle.write_all(&serde_json::to_vec(&value)?)?;
        handle.sync_all()?;
        drop(handle);
        std::fs::rename(&temporary, file)
    })();
    let _ = std::fs::remove_file(&temporary);
    result.map_err(|_| SAVE_ERROR)?;
    Ok(value)
}

pub(super) fn apply(command: &mut Command, proxy: &str) {
    if proxy.is_empty() {
        return;
    }
    for name in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ] {
        command.env(name, proxy);
    }
    // The OAuth callback and AIChat's MCP tools both use loopback addresses.
    // Keep the existing exclusions and ensure local traffic stays local.
    for (name, fallback) in [("NO_PROXY", "no_proxy"), ("no_proxy", "NO_PROXY")] {
        let mut bypass = std::env::var_os(name)
            .or_else(|| std::env::var_os(fallback))
            .unwrap_or_else(OsString::new);
        if !bypass.is_empty() {
            bypass.push(",");
        }
        bypass.push("localhost,127.0.0.1,::1");
        command.env(name, bypass);
    }
}

//! Install the official native binary in private helper storage. Do not run
//! npm lifecycle scripts, modify PATH or overwrite a global CLI installation.
use super::*;
use flate2::read::GzDecoder;
use sha2::Sha512;
use std::io::{Read, Write};

const VERSION: &str = "1.3.6";
const NAME: &str = if cfg!(windows) {
    "wecom-cli.exe"
} else {
    "wecom-cli"
};
const LIMIT: u64 = 24 * 1024 * 1024;
static LOCK: AsyncMutex<()> = AsyncMutex::const_new(());

// The native optional dependencies and dist.integrity values of @wecom/cli.
// Update these together with VERSION and run the ignored install smoke test.
fn package() -> Option<(&'static str, &'static str)> {
    Some(match (std::env::consts::OS,std::env::consts::ARCH){
        ("windows","x86_64")=>("win32-x64","QsSpK03NGYSn3tksmVH/0FOv42aJJ3t1VVn3qvrUI5Uyvd7ac5i0fTPUmRFMOP7ZbJ4TWDvZoXxJTzMRZ08yHQ=="),
        ("macos","aarch64")=>("darwin-arm64","fy5vx9bAld21h5k0DUldWmqqpwiWX5k1wWrBPWAgHAoky9xYsGaSbWRbPmSotSckrwC/oRcmgC0qdlBxgiNpVQ=="),
        ("macos","x86_64")=>("darwin-x64","z6tp3dppyvWA1nrBlPZTLxui93tJyEYqQq+tJwBDFACuvpmNqXNMT0enUqW8Qv6kS588g+MV6pvS4xeAl8B23A=="),
        ("linux","x86_64")=>("linux-x64","we4fXu8qqxTGRi8EZTfK5fCuYozBuhpsEDwcMzm40GjLOO9Ay3tlR3EnUvllcuM1mbwC26bchfoIfG6TvgKhXA=="),
        ("linux","aarch64")=>("linux-arm64","AJZVqdCLtIP23e4cRKXyBW4TblmYijw7Yz4YvGRzAdw7AOfixLWwYUAZBRJx0ep2mq4H8RFZrvNEGbGBNXKPeg=="),
        _=>return None,
    })
}
pub(super) fn supported() -> bool {
    package().is_some()
}

fn destination(root: &Path) -> PathBuf {
    root.join("wecom-cli")
        .join("tools")
        .join(VERSION)
        .join(NAME)
}
pub(super) fn find(root: &Path) -> Option<PathBuf> {
    let binary = destination(root);
    binary.is_file().then_some(binary)
}

fn download_error() -> PersonaError {
    PersonaError::custom(
        502,
        json!({"error":"无法下载企业微信 CLI，请检查网络后重试。"}),
    )
}
fn install_error() -> PersonaError {
    PersonaError::custom(
        500,
        json!({"error":"企业微信 CLI 安装失败，请检查磁盘空间和本机应用目录的写入权限。"}),
    )
}
fn verify_error() -> PersonaError {
    PersonaError::custom(
        502,
        json!({"error":"企业微信 CLI 校验未通过，已停止安装。"}),
    )
}

async fn download(platform: &str) -> Result<Vec<u8>, PersonaError> {
    let url =
        format!("https://registry.npmjs.org/@wecom/cli-{platform}/-/cli-{platform}-{VERSION}.tgz");
    let mut response = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(75))
        .build()
        .map_err(|_| download_error())?
        .get(url)
        .send()
        .await
        .map_err(|_| download_error())?;
    if !response.status().is_success() {
        return Err(download_error());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| download_error())? {
        if bytes.len() + chunk.len() > LIMIT as usize {
            return Err(verify_error());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn extract(bytes: &[u8], digest: &str, staging: &Path) -> Result<(), PersonaError> {
    if STANDARD.encode(Sha512::digest(bytes)) != digest {
        return Err(verify_error());
    }
    let mut archive = tar::Archive::new(GzDecoder::new(bytes).take(LIMIT));
    let mut found = false;
    for entry in archive.entries().map_err(|_| verify_error())? {
        let mut entry = entry.map_err(|_| verify_error())?;
        let filename = match entry.path_bytes().as_ref() {
            b"package/LICENSE" => "LICENSE",
            b"package/bin/wecom-cli" if NAME == "wecom-cli" => NAME,
            b"package/bin/wecom-cli.exe" if NAME == "wecom-cli.exe" => NAME,
            _ => continue,
        };
        if !entry.header().entry_type().is_file() || entry.size() > LIMIT {
            return Err(verify_error());
        }
        let mut file =
            std::fs::File::create_new(staging.join(filename)).map_err(|_| install_error())?;
        let len = std::io::copy(&mut entry, &mut file).map_err(|_| install_error())?;
        if len == 0 || len != entry.size() {
            return Err(verify_error());
        }
        file.flush().map_err(|_| install_error())?;
        if filename == NAME {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(std::fs::Permissions::from_mode(0o700))
                    .map_err(|_| install_error())?;
            }
            found = true;
        }
    }
    if !found {
        return Err(verify_error());
    }
    Ok(())
}

struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        for file in [NAME, "LICENSE"] {
            let _ = std::fs::remove_file(self.0.join(file));
        }
        let _ = std::fs::remove_dir(&self.0);
    }
}

pub(super) async fn ensure(root: &Path) -> Result<(), PersonaError> {
    let _lock = LOCK.lock().await;
    if find(root).is_some() {
        return Ok(());
    }
    let (platform, digest) = package().ok_or_else(unsupported)?;
    let bytes = download(platform).await?;
    let to = destination(root);
    let folder = to.parent().ok_or_else(install_error)?;
    let parent = folder.parent().ok_or_else(install_error)?;
    std::fs::create_dir_all(parent).map_err(|_| install_error())?;
    let path = parent.join(token());
    std::fs::create_dir(&path).map_err(|_| install_error())?;
    let stage = Stage(path.clone());
    tokio::task::spawn_blocking(move || extract(&bytes, digest, &path))
        .await
        .map_err(|_| install_error())??;
    let mut cmd = Command::new(stage.0.join(NAME));
    cmd.arg("--version")
        .current_dir(&stage.0)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let (ok, version) = capture(cmd).await.map_err(|_| verify_error())?;
    if !ok || !String::from_utf8_lossy(&version).starts_with(&format!("wecom-cli {VERSION} ")) {
        return Err(verify_error());
    }
    std::fs::rename(&stage.0, folder).map_err(|_| install_error())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_wrong_digest_before_writing() {
        let path = std::env::temp_dir().join(token());
        assert!(extract(b"wrong", "no", &path)
            .unwrap_err()
            .message
            .contains("校验"));
        assert!(!path.exists());
    }
    #[tokio::test]
    #[ignore = "downloads pinned official WeCom CLI into an isolated empty directory"]
    async fn installs_and_reuses_native_cli() {
        let dir = std::env::temp_dir().join(token());
        assert!(find(&dir).is_none());
        ensure(&dir).await.unwrap();
        let path = find(&dir).unwrap();
        let first = std::fs::metadata(&path).unwrap().modified().unwrap();
        ensure(&dir).await.unwrap();
        assert_eq!(first, std::fs::metadata(&path).unwrap().modified().unwrap());
        let session = Session::new(dir.clone());
        let mut status = session.command(&path);
        status.args(["auth", "show", "--status"]);
        let (ok, output) = capture(status).await.unwrap();
        assert!(ok);
        assert_eq!(String::from_utf8_lossy(&output).trim(), "unauthorized");
        drop(Stage(path.parent().unwrap().to_owned()));
        for sub in ["wecom-cli/tools", "wecom-cli", "profile", ""] {
            let _ = std::fs::remove_dir(dir.join(sub));
        }
    }
}

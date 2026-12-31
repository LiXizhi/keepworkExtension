//! Windows ML runs the bundled text recognition model locally. The OS OCR
//! language packs and the desktop's screen capture API are not involved.
use super::PersonaError;
use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

const MODEL: &[u8] = include_bytes!("ch_PP-OCRv4_rec_winml.onnx");
pub(super) const SCRIPT: &str = include_str!("recognize.ps1");
const FAILED: &str = "本机微信文字识别组件初始化失败，请检查客户端安装和本机存储权限";

pub(super) fn available() -> bool {
    let Some(system) = std::env::var_os("SystemRoot").map(PathBuf::from) else {
        return false;
    };
    system.is_absolute()
        && system
            .join("System32/Windows.AI.MachineLearning.dll")
            .is_file()
}

fn check_path(meta: &fs::Metadata) -> io::Result<()> {
    if meta.file_attributes() & 0x400 != 0 {
        // FILE_ATTRIBUTE_REPARSE_POINT includes junctions and symbolic links.
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

// WinML requires a path. Install only built-in bytes, without a network or
// external program. An interrupted write cannot leave a partial model.
fn install(path: &Path, bytes: &[u8]) -> io::Result<()> {
    match path.symlink_metadata() {
        Ok(meta) => {
            check_path(&meta)?;
            if meta.is_file() && meta.len() == bytes.len() as u64 && fs::read(path)? == bytes {
                return Ok(());
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let temp = path.with_extension(uuid::Uuid::new_v4().to_string());
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temp)?;
    let result = file.write_all(bytes);
    drop(file);
    if let Err(err) = result.and_then(|_| fs::rename(&temp, path)) {
        let _ = fs::remove_file(temp);
        return Err(err);
    }
    Ok(())
}

pub(super) fn resources(base: &Path) -> io::Result<PathBuf> {
    let dir = base.join("ocr-v4-81f1d266");
    fs::create_dir_all(base)?;
    check_path(&base.symlink_metadata()?)?;
    fs::create_dir_all(&dir)?;
    check_path(&dir.symlink_metadata()?)?;
    install(&dir.join("LICENSE.txt"), include_bytes!("LICENSE.txt"))?;
    install(&dir.join("NOTICE.txt"), include_bytes!("NOTICE.txt"))?;
    let path = dir.join("ch_PP-OCRv4_rec_winml.onnx");
    install(&path, MODEL)?;
    Ok(path)
}

pub(super) async fn packet() -> Result<Value, PersonaError> {
    // Cache only the location. PowerShell verifies the digest under a
    // read-only file lock every time before it hands the path to Windows ML.
    static PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let path = tokio::task::spawn_blocking(|| {
        if let Some(path) = PATH.get().filter(|p| p.is_file()) {
            return Ok(path.clone());
        }
        let home = crate::config::os_home_dir()
            .filter(|p| p.is_absolute())
            .ok_or(io::ErrorKind::NotFound)?;
        let path = resources(&home.join("AppData/LocalLow/keepwork-mcp"))?;
        let _ = PATH.set(path.clone());
        Ok::<_, io::Error>(path)
    })
    .await
    .map_err(|_| PersonaError::bad(FAILED))?
    .map_err(|_| PersonaError::bad(FAILED))?;
    Ok(json!({"script": SCRIPT, "path": path}))
}

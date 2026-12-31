//! Windows ML runs the bundled text recognition model locally. The OS OCR
//! language packs and the desktop's screen capture API are not involved.
use super::PersonaError;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

const MODEL: &str = "ch_PP-OCRv4_rec_winml.onnx";
const MODEL_SIZE: u64 = 10_852_826;
const MODEL_SHA256: &str = "81f1d266b266b64f31462a62a975f611fa1d1c9332c24344f8e50cfe39cef188";
pub(super) const SCRIPT: &str = include_str!("recognize.ps1");
const FAILED: &str = "本机微信文字识别组件初始化失败，请检查客户端安装和本机存储权限";

pub(super) fn available() -> bool {
    let Some(system) = std::env::var_os("SystemRoot").map(PathBuf::from) else {
        return false;
    };
    static VERIFIED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    system.is_absolute()
        && system
            .join("System32/Windows.AI.MachineLearning.dll")
            .is_file()
        && *VERIFIED.get_or_init(|| read_model().is_ok())
}

fn check_path(meta: &fs::Metadata) -> io::Result<()> {
    if meta.file_attributes() & 0x400 != 0 {
        // FILE_ATTRIBUTE_REPARSE_POINT includes junctions and symbolic links.
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

fn model_path() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let path = exe.with_file_name("wechat-ocr").join(MODEL);
    #[cfg(any(test, debug_assertions))]
    if path
        .symlink_metadata()
        .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    {
        return Ok(Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/personas/ocr")
            .join(MODEL));
    }
    Ok(path)
}

fn read_model() -> io::Result<Vec<u8>> {
    let path = model_path()?;
    let meta = path.symlink_metadata()?;
    check_path(&meta)?;
    if let Some(parent) = path.parent() {
        check_path(&parent.symlink_metadata()?)?;
    }
    if !meta.is_file() || meta.len() != MODEL_SIZE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::with_capacity(MODEL_SIZE as usize);
    fs::File::open(path)?
        .take(MODEL_SIZE + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 != MODEL_SIZE || format!("{:x}", Sha256::digest(&bytes)) != MODEL_SHA256 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

// WinML requires a path. Install only verified bytes, without a network or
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
    let model = read_model()?;
    let dir = base.join("ocr-v4-81f1d266");
    fs::create_dir_all(base)?;
    check_path(&base.symlink_metadata()?)?;
    fs::create_dir_all(&dir)?;
    check_path(&dir.symlink_metadata()?)?;
    install(&dir.join("LICENSE.txt"), include_bytes!("LICENSE.txt"))?;
    install(&dir.join("NOTICE.txt"), include_bytes!("NOTICE.txt"))?;
    let path = dir.join(MODEL);
    install(&path, &model)?;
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

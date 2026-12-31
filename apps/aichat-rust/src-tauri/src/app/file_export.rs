use super::sender::verify_main_sender;
use super::state::AppCore;
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use std::{fs, io::Write, path::Path, sync::Arc};
use tauri::ipc::{InvokeBody, Request};
use tauri::{AppHandle, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_VIDEO_BYTES: usize = 64 * 1024 * 1024;

#[tauri::command]
pub(super) async fn desktop_save_markdown_export(
    app: AppHandle,
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    file_name: String,
    data: String,
) -> Result<bool, String> {
    verify_main_sender(&window, &state)?;
    let extension = markdown_extension(&file_name)?;
    let bytes = decode_export(&data, extension)?;
    save_export(&app, &window, &file_name, extension, &bytes)
}

// Keep the MP4 as a raw IPC body. Only the UTF-8 suggested name needs encoding.
#[tauri::command]
pub(super) async fn desktop_save_video(
    app: AppHandle,
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    request: Request<'_>,
) -> Result<bool, String> {
    verify_main_sender(&window, &state)?;
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err("无效的视频数据".into());
    };
    let header = |key: &str| request.headers().get(key).and_then(|h| h.to_str().ok());
    let size = header("x-video-size").and_then(|s| s.parse().ok());
    let name = video_name(header("x-video-name").unwrap_or_default())?;
    validate_video(bytes, size)?;
    save_export(&app, &window, &name, "mp4", bytes)
}

fn video_name(encoded: &str) -> Result<String, String> {
    let invalid = || "无效的视频文件名".to_owned();
    if encoded.len() > 255_usize.div_ceil(3) * 4 {
        return Err(invalid());
    }
    let name = String::from_utf8(STANDARD.decode(encoded).map_err(|_| invalid())?)
        .map_err(|_| invalid())?;
    if !export_extension(&name)?.eq_ignore_ascii_case("mp4") {
        return Err(invalid());
    }
    Ok(name)
}

fn validate_video(bytes: &[u8], expected: Option<usize>) -> Result<(), String> {
    if bytes.len() > MAX_VIDEO_BYTES {
        return Err("视频超过 64 MiB".into());
    }
    if expected != Some(bytes.len()) || bytes.len() < 16 || &bytes[4..8] != b"ftyp" {
        return Err("视频数据不完整或格式无效".into());
    }
    let size = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
    if !(16..=bytes.len()).contains(&size) || size % 4 != 0 {
        return Err("无效的 MP4 文件头".into());
    }
    Ok(())
}

fn save_export(
    app: &AppHandle,
    window: &WebviewWindow,
    file_name: &str,
    extension: &str,
    bytes: &[u8],
) -> Result<bool, String> {
    let (title, format) = match extension {
        "mp4" => ("保存视频", "MP4"),
        "md" => ("导出 Markdown", "Markdown"),
        "zip" => ("导出 Markdown", "ZIP"),
        _ => return Err("不支持的导出格式".into()),
    };
    let dialog = app
        .dialog()
        .file()
        .set_parent(window)
        .set_title(title)
        .set_file_name(file_name)
        .add_filter(format, &[extension]);
    let Some(destination) = dialog.blocking_save_file() else {
        return Ok(false);
    };
    let path = destination.into_path().map_err(|e| e.to_string())?;
    if !path.is_absolute()
        || !path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
    {
        return Err(format!("请选择以 .{extension} 结尾的文件名"));
    }
    write_export(&path, bytes).map_err(|e| format!("无法保存文件：{e}"))?;
    Ok(true)
}

fn export_extension(name: &str) -> Result<&str, String> {
    let invalid = || "无效的导出文件名".to_owned();
    let (stem, extension) = name.rsplit_once('.').ok_or_else(invalid)?;
    if name.len() > 255
        || stem.trim().is_empty()
        || matches!(stem, "." | "..")
        || name
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
    {
        return Err(invalid());
    }
    Ok(extension)
}

fn markdown_extension(name: &str) -> Result<&str, String> {
    match export_extension(name)? {
        ext @ ("md" | "zip") => Ok(ext),
        _ => Err("无效的 Markdown 导出文件名".into()),
    }
}

fn decode_export(data: &str, extension: &str) -> Result<Vec<u8>, String> {
    let too_large = || "Markdown 导出文件超过 32 MiB".to_owned();
    if data.len() > MAX_BYTES.div_ceil(3) * 4 {
        return Err(too_large());
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(data)
        .map_err(|_| "无效的 Markdown 导出数据")?;
    if bytes.len() > MAX_BYTES {
        return Err(too_large());
    }
    if (extension == "md" && std::str::from_utf8(&bytes).is_err())
        || (extension == "zip" && !bytes.starts_with(b"PK\x03\x04"))
    {
        return Err("无效的 Markdown 导出数据".to_owned());
    }
    Ok(bytes)
}

fn write_export(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temporary = path.with_file_name(format!(".keepwork-{}.tmp", uuid::Uuid::new_v4()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    let written = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = written.and_then(|_| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_export_name_and_payload() {
        assert_eq!(markdown_extension("对话.md").unwrap(), "md");
        assert_eq!(markdown_extension("会话树.zip").unwrap(), "zip");
        for name in [
            "../chat.md",
            "C:\\chat.md",
            "chat\n.md",
            ".md",
            "x.exe",
            "x.mp4",
        ] {
            assert!(markdown_extension(name).is_err(), "{name:?}");
        }
        let markdown = "# 你好 🌱\n".as_bytes();
        assert_eq!(
            decode_export(&URL_SAFE_NO_PAD.encode(markdown), "md").unwrap(),
            markdown
        );
        assert!(decode_export(&URL_SAFE_NO_PAD.encode(markdown), "zip").is_err());
        assert!(decode_export("_w", "md").is_err());
    }

    #[test]
    fn video_save_requires_a_leaf_name_and_complete_bounded_mp4() {
        let name = "演示 + 1.MP4";
        assert_eq!(video_name(&STANDARD.encode(name)).unwrap(), name);
        for bad in [
            "../a.mp4",
            "C:\\a.mp4",
            "a\n.mp4",
            ".mp4",
            "x.mp4.exe",
            "x.md",
        ] {
            assert!(video_name(&STANDARD.encode(bad)).is_err());
        }
        assert!(video_name(&STANDARD.encode("太".repeat(90) + ".mp4")).is_err());
        assert!(video_name("!").is_err());
        let mp4 = b"\0\0\0\x18ftypisom\0\0\0\0isommp42\0\0\0\x08free";
        validate_video(mp4, Some(mp4.len())).unwrap();
        assert!(validate_video(mp4, None).is_err());
        assert!(validate_video(mp4, Some(mp4.len() + 1)).is_err());
        assert!(validate_video(&mp4[..16], Some(16)).is_err());
        assert!(validate_video(&[0; 32], Some(32)).is_err());
        let mut large = mp4.to_vec();
        large.resize(MAX_VIDEO_BYTES, 0);
        validate_video(&large, Some(large.len())).unwrap();
        large.push(1);
        assert!(validate_video(&large, Some(large.len())).is_err());
    }

    #[test]
    fn writes_exact_bytes_and_cleans_up_when_replace_fails() {
        let root = std::env::temp_dir().join(format!("keepwork-export-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let path = root.join("test.md");
        write_export(&path, b"# Original\n").unwrap();
        write_export(&path, b"# Replacement\n").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"# Replacement\n");
        let video = root.join("演示.MP4");
        let bytes = b"\0\0\0\x10ftypisom\0\0\0\0\xff\x01";
        write_export(&video, bytes).unwrap();
        assert_eq!(fs::read(video).unwrap(), bytes);
        let directory = root.join("existing.md");
        fs::create_dir(&directory).unwrap();
        assert!(write_export(&directory, b"failure").is_err());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 3);
        fs::remove_dir_all(&root).unwrap();
    }
}

//! A private read-only picture picker. No path crosses the main-document bridge,
//! and a selection never becomes a workspace root or a folder-selected event.
use super::{launch::trusted_main_document_origin, state::AppCore};
use crate::{files::atomic_json_write, runtime::sha256_hex};
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{ImageFormat, ImageReader};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    fs::{self, File, OpenOptions},
    io::{Cursor, ErrorKind, Read},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, PathBuf, Prefix},
    sync::{Arc, Mutex},
};
use tauri::{AppHandle, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use uuid::Uuid;
use windows_sys::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, GetFileType, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TYPE_DISK,
};

const MAX_ENTRIES: usize = 500;
const MAX_FILES: usize = 160;
const MAX_BYTES: u64 = 8 * 1024 * 1024;
const SCAN_BYTES: u64 = 128 * 1024 * 1024;
const INVALID: &str = "微信大图文件夹请求无效";
const UNAVAILABLE: &str = "微信大图文件夹不可用，请重新选择或移除";
const STALE: &str = "微信大图文件夹授权已变更，请重新加载";
const CHANGED: &str = "图片已变更或不可用，请刷新后重试";
const STORAGE: &str = "无法更新微信大图文件夹授权";

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Args {
    scope: String,
    id: Option<String>,
    file_id: Option<String>,
}

impl Args {
    fn parse(op: &str, args: Value) -> Result<Self, String> {
        let args: Self = serde_json::from_value(args).map_err(|_| INVALID)?;
        if args.scope.trim().is_empty()
            || args.scope.len() > 1024
            || args.scope.chars().any(char::is_control)
            || !matches!(
                (op, &args.id, &args.file_id),
                ("pick" | "get", None, None)
                    | ("remove" | "list", Some(_), None)
                    | ("read", Some(_), Some(_))
            )
            || args
                .id
                .as_ref()
                .is_some_and(|s| Uuid::parse_str(s).is_err())
            || args
                .file_id
                .as_ref()
                .is_some_and(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(INVALID.into());
        }
        Ok(args)
    }
}

#[tauri::command]
pub(super) async fn desktop_wechat_picture_folder(
    app: AppHandle,
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    document: String,
    token: String,
    op: String,
    args: Value,
) -> Result<Value, String> {
    let origin = trusted_main_document_origin(&window, &state)?;
    {
        let mut intents = state.launch_intents.lock().map_err(|_| INVALID)?;
        intents.authenticate(&token)?;
        intents.bind_document(&document, &origin)?;
    }
    let args = Args::parse(&op, args)?;
    let current = || -> Result<(), String> {
        if trusted_main_document_origin(&window, &state)? != origin
            || !state
                .launch_intents
                .lock()
                .map_err(|_| INVALID)?
                .current_document(&document, &origin)
        {
            return Err(INVALID.into());
        }
        Ok(())
    };
    let selection = if op == "pick" {
        if !window.is_focused().unwrap_or(false) {
            return Err("请在主窗口点击选择微信大图文件夹".into());
        }
        let picked = app
            .dialog()
            .file()
            .set_parent(&window)
            .set_title("选择微信大图文件夹（仅读取本层 JPG 和 PNG 图片）")
            .blocking_pick_folder();
        current()?;
        picked
            .map(|file| file.into_path().map_err(|_| UNAVAILABLE))
            .transpose()?
    } else {
        None
    };
    let store = grant_path(&state.profile_dir, &origin, &args.scope);
    let response =
        tauri::async_runtime::spawn_blocking(move || execute(&store, &op, args, selection))
            .await
            .map_err(|_| UNAVAILABLE)??;
    current()?;
    Ok(response)
}

fn grant_path(profile: &Path, origin: &str, scope: &str) -> PathBuf {
    let key = sha256_hex(format!("{origin}\0{scope}").as_bytes());
    profile.join(format!("wechat-picture-folder-{key}.json"))
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Identity {
    volume: u32,
    index: u64,
    created: u64,
}

#[derive(Serialize, Deserialize)]
struct Grant {
    id: String,
    path: PathBuf,
    identity: Identity,
}

impl Grant {
    fn display(&self) -> Value {
        json!({"id": self.id, "name": self.path.file_name().unwrap_or_default().to_string_lossy()})
    }

    fn load(store: &Path) -> Result<Option<Self>, String> {
        match fs::read(store) {
            Ok(data) => serde_json::from_slice(&data)
                .map(Some)
                .map_err(|_| STORAGE.into()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(_) => Err(STORAGE.into()),
        }
    }
}

// File tokens cover the exact listed objects and bytes. Keep only a bounded
// number of in-memory indexes. Opening the folder again rebuilds its index.
struct Listing {
    grant: String,
    files: HashMap<String, PathBuf>,
}

// The app is single-instance per profile. Serialize grant changes with scans
// and reads on blocking workers, so a revoked grant cannot repopulate its index.
static LISTINGS: Mutex<VecDeque<Listing>> = Mutex::new(VecDeque::new());

fn execute(
    store: &Path,
    op: &str,
    args: Args,
    selection: Option<PathBuf>,
) -> Result<Value, String> {
    let mut listings = LISTINGS.lock().map_err(|_| STORAGE)?;
    if op == "pick" {
        let Some(path) = selection else {
            return Ok(Value::Null);
        };
        let (_guards, identity) = open_folder(&path)?;
        let grant = Grant {
            id: Uuid::new_v4().to_string(),
            path,
            identity,
        };
        let previous = Grant::load(store).ok().flatten();
        atomic_json_write(store, &grant).map_err(|_| STORAGE)?;
        if let Some(old) = previous {
            listings.retain(|l| l.grant != old.id);
        }
        return Ok(grant.display());
    }
    let saved = Grant::load(store)?;
    if op == "get" {
        // A moved or deleted folder must remain removable without reopening it.
        return Ok(saved.map_or(Value::Null, |grant| grant.display()));
    }
    let grant = saved
        .filter(|g| Some(&g.id) == args.id.as_ref())
        .ok_or(STALE)?;
    if op == "remove" {
        fs::remove_file(store).map_err(|_| STORAGE)?;
        listings.retain(|l| l.grant != grant.id);
        return Ok(Value::Bool(true));
    }
    let (_guards, identity) = open_folder(&grant.path)?;
    if identity != grant.identity {
        return Err(UNAVAILABLE.into());
    }
    match op {
        "list" => {
            let (files, result) = list(&grant)?;
            listings.retain(|l| l.grant != grant.id);
            listings.push_front(Listing {
                grant: grant.id,
                files,
            });
            listings.truncate(16);
            Ok(result)
        }
        "read" => {
            let token = args.file_id.as_ref().ok_or(INVALID)?;
            let name = listings
                .iter()
                .find(|l| l.grant == grant.id)
                .and_then(|l| l.files.get(token))
                .ok_or(CHANGED)?;
            let mut budget = MAX_BYTES;
            let picture = picture(&grant, name, &mut budget)
                .filter(|p| p.id == *token)
                .ok_or(CHANGED)?;
            Ok(Value::String(STANDARD.encode(picture.bytes)))
        }
        _ => Err(INVALID.into()),
    }
}

fn identity(file: &File, directory: bool) -> Option<Identity> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the File owns this live handle and info is writable for this call.
    unsafe {
        if GetFileType(file.as_raw_handle()) != FILE_TYPE_DISK
            || GetFileInformationByHandle(file.as_raw_handle(), &mut info) == 0
        {
            return None;
        }
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
        || (!directory && info.nNumberOfLinks != 1)
    {
        return None;
    }
    Some(Identity {
        volume: info.dwVolumeSerialNumber,
        index: (info.nFileIndexHigh as u64) << 32 | info.nFileIndexLow as u64,
        created: (info.ftCreationTime.dwHighDateTime as u64) << 32
            | info.ftCreationTime.dwLowDateTime as u64,
    })
}

// Pin each ancestor without FILE_SHARE_DELETE for the entire operation.
// OPEN_REPARSE_POINT lets us reject junctions and symlinks without following them.
fn open_folder(path: &Path) -> Result<(Vec<File>, Identity), String> {
    let mut components = path.components();
    if !matches!(components.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        || components.next() != Some(Component::RootDir)
        || path.file_name().is_none()
        || !components.all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(UNAVAILABLE.into());
    }
    let mut guards = Vec::new();
    let mut folder = None;
    for ancestor in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let handle = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(ancestor)
            .map_err(|_| UNAVAILABLE)?;
        folder = Some(identity(&handle, true).ok_or(UNAVAILABLE)?);
        guards.push(handle);
    }
    Ok((guards, folder.ok_or(UNAVAILABLE)?))
}

fn list(grant: &Grant) -> Result<(HashMap<String, PathBuf>, Value), String> {
    let mut files = HashMap::new();
    let mut result = Vec::new();
    let mut budget = SCAN_BYTES;
    for entry in fs::read_dir(&grant.path)
        .map_err(|_| UNAVAILABLE)?
        .take(MAX_ENTRIES)
        .flatten()
    {
        let name = PathBuf::from(entry.file_name());
        if let Some(picture) = picture(grant, &name, &mut budget) {
            result
                .push(json!({"id": picture.id, "type": picture.mime, "size": picture.bytes.len()}));
            files.insert(picture.id, name);
        }
        if files.len() >= MAX_FILES || budget == 0 {
            break;
        }
    }
    Ok((files, Value::Array(result)))
}

struct Picture {
    id: String,
    mime: &'static str,
    bytes: Vec<u8>,
}

fn picture(grant: &Grant, name: &Path, budget: &mut u64) -> Option<Picture> {
    if name.file_name()? != name.as_os_str() || name.to_str()?.contains(':') {
        return None;
    }
    let (format, mime) = match name.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => (ImageFormat::Jpeg, "image/jpeg"),
        "png" => (ImageFormat::Png, "image/png"),
        _ => return None,
    };
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(grant.path.join(name))
        .ok()?;
    let info = identity(&file, false)?;
    let size = file.metadata().ok()?.len();
    if size == 0 || size > MAX_BYTES || size > *budget {
        return None;
    }
    *budget -= size;
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(size).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 != size || image::guess_format(&bytes).ok()? != format {
        return None;
    }
    // Parse genuine JPEG/PNG headers without allocating a decoded bitmap.
    let (width, height) = ImageReader::with_format(Cursor::new(&bytes), format)
        .into_dimensions()
        .ok()?;
    if width == 0 || height == 0 || width as u64 * height as u64 > 32_000_000 {
        return None;
    }
    // Use the native digest implementation for up to 128 MiB of picture data.
    let digest = ring::digest::digest(&ring::digest::SHA256, &bytes);
    let token = serde_json::to_vec(&(&grant.id, name, info, digest.as_ref())).ok()?;
    Some(Picture {
        id: sha256_hex(&token),
        mime,
        bytes,
    })
}

#[cfg(test)]
mod tests;

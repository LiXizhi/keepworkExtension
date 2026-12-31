//! A private picture picker. Only a distinct native selection grants saving.
//! No path crosses the main-document bridge,
//! and a selection never becomes a workspace root or a folder-selected event.
use super::{launch::trusted_main_document_origin, state::AppCore};
use crate::{files::atomic_json_write, runtime::sha256_hex};
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{codecs::jpeg::JpegEncoder, ExtendedColorType, ImageFormat, ImageReader, Limits};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    fs::{self, File, OpenOptions},
    io::{Cursor, ErrorKind, Read, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, PathBuf, Prefix},
    sync::{Arc, Mutex},
};
use tauri::{AppHandle, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use uuid::Uuid;
use windows_sys::Win32::Storage::FileSystem::{
    FileDispositionInfo, GetFileInformationByHandle, GetFileType, SetFileInformationByHandle,
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TYPE_DISK,
};

const MAX_ENTRIES: usize = 500;
const MAX_FILES: usize = 160;
const MAX_BYTES: u64 = 8 * 1024 * 1024;
const SCAN_BYTES: u64 = 128 * 1024 * 1024;
const MAX_URL: usize = 1_500_000;
const MAX_COPY: usize = (MAX_URL - "data:image/jpeg;base64,".len()) / 4 * 3;
const READ_ONLY: &str = "当前大图文件夹只允许读取，请重新选择并允许保存";
const SAVE_FAILED: &str = "无法保存微信大图，请检查位置、同名文件和写入权限";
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
    image_key: Option<String>,
    data_url: Option<String>,
}

impl Args {
    fn parse(op: &str, args: Value) -> Result<Self, String> {
        let args: Self = serde_json::from_value(args).map_err(|_| INVALID)?;
        if args.scope.trim().is_empty()
            || args.scope.len() > 1024
            || args.scope.chars().any(char::is_control)
            || !matches!(
                (op, &args.id, &args.file_id, &args.image_key, &args.data_url),
                ("pick" | "pick-save" | "get", None, None, None, None)
                    | ("remove" | "list", Some(_), None, None, None)
                    | ("read", Some(_), Some(_), None, None)
                    | ("lookup", Some(_), None, Some(_), None)
                    | ("save", Some(_), None, Some(_), Some(_))
            )
            || args.image_key.as_ref().is_some_and(|s| {
                s.len() != 44 || !matches!(STANDARD.decode(s), Ok(key) if key.len() == 32)
            })
            || args.data_url.as_ref().is_some_and(|s| s.len() > MAX_URL)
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
    let store = grant_path(&state.profile_dir, &origin, &args.scope);
    let state = Arc::clone(state.inner());
    let sender = window.clone();
    let current = move || -> Result<(), String> {
        if trusted_main_document_origin(&sender, &state)? != origin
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
    let selection = if matches!(op.as_str(), "pick" | "pick-save") {
        if !window.is_focused().unwrap_or(false) {
            return Err("请在主窗口点击选择微信大图文件夹".into());
        }
        let picked = app
            .dialog()
            .file()
            .set_parent(&window)
            .set_title(if op == "pick-save" {
                "选择文件夹，允许 Keepwork 自动保存微信聊天大图并读取本层 JPG 和 PNG 图片"
            } else {
                "选择微信大图文件夹（仅读取本层 JPG 和 PNG 图片）"
            })
            .blocking_pick_folder();
        current()?;
        picked
            .map(|file| file.into_path().map_err(|_| UNAVAILABLE))
            .transpose()?
    } else {
        None
    };
    tauri::async_runtime::spawn_blocking(move || {
        let response = execute(&store, &op, args, selection, &current)?;
        current()?;
        Ok(response)
    })
    .await
    .map_err(|_| UNAVAILABLE)?
}

fn grant_path(profile: &Path, origin: &str, scope: &str) -> PathBuf {
    let key = sha256_hex(format!("{origin}\0{scope}").as_bytes());
    profile.join(format!("wechat-picture-folder-{key}.json"))
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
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
    // Absent on all legacy and read-only grants. Keep only opaque names and
    // checksums in the profile. An unrelated file with that name is not a hit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    saved: Option<HashMap<String, String>>,
    // Only on a video source. Reselecting either folder invalidates this pair.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    auto_save_to: Option<String>,
}

impl Grant {
    fn display(&self) -> Value {
        let mut view = json!({"id": self.id, "name": self.path.file_name().unwrap_or_default().to_string_lossy()});
        if self.saved.is_some() {
            view["writable"] = json!(true);
        }
        view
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
    current: impl Fn() -> Result<(), String>,
) -> Result<Value, String> {
    let mut listings = LISTINGS.lock().map_err(|_| STORAGE)?;
    if matches!(op, "pick" | "pick-save") {
        let Some(path) = selection else {
            return Ok(Value::Null);
        };
        let (_guards, identity) = open_folder(&path)?;
        let previous = Grant::load(store).ok().flatten();
        let saved = (op == "pick-save").then(|| {
            previous
                .as_ref()
                .filter(|g| g.identity == identity)
                .and_then(|g| g.saved.clone())
                .unwrap_or_default()
        });
        let grant = Grant {
            id: Uuid::new_v4().to_string(),
            path,
            identity,
            saved,
            auto_save_to: None,
        };
        current()?;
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
    let mut grant = saved
        .filter(|g| Some(&g.id) == args.id.as_ref())
        .ok_or(STALE)?;
    if op == "remove" {
        current()?;
        fs::remove_file(store).map_err(|_| STORAGE)?;
        listings.retain(|l| l.grant != grant.id);
        return Ok(Value::Bool(true));
    }
    let (_guards, identity) = open_folder(&grant.path)?;
    if identity != grant.identity {
        return Err(UNAVAILABLE.into());
    }
    match op {
        "save" | "lookup" => {
            let key = args.image_key.as_deref().ok_or(INVALID)?;
            let scope = store.file_name().and_then(|s| s.to_str()).ok_or(INVALID)?;
            let mut stem = format!(
                "WeChat-{}",
                sha256_hex(format!("{scope}\0{key}").as_bytes())
            );
            // A reselected folder may already have a different, unindexed
            // copy. Only the current grant can select the alternate slot.
            let alternate = format!("{stem}-2");
            if indexed(&grant, &alternate) {
                stem = alternate;
            }
            if op == "lookup" {
                return Ok(match lookup(&grant, &stem)? {
                    Some(p) => Value::String(format!(
                        "data:{};base64,{}",
                        p.mime,
                        STANDARD.encode(p.bytes)
                    )),
                    None => Value::Null,
                });
            }
            if grant.saved.is_none() {
                return Err(READ_ONLY.into());
            }
            let (extension, bytes) = viewer_copy(args.data_url.as_deref().ok_or(INVALID)?)?;
            if let Some(previous) = lookup(&grant, &stem)? {
                if previous.bytes != bytes {
                    return Err(CHANGED.into());
                }
            } else {
                current()?;
                save_picture(store, &mut grant, &stem, extension, &bytes)?;
            }
            Ok(Value::Bool(true))
        }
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

// The Windows viewer exports a crop of at most 10 MP, at least 1.45 times
// a 32 px thumbnail on each axis. Decode, then emit only the rendered pixels:
// metadata, extra frames and arbitrary bytes after the picture stay off disk.
fn viewer_copy(url: &str) -> Result<(&'static str, Vec<u8>), String> {
    let (format, payload) = if let Some(p) = url.strip_prefix("data:image/png;base64,") {
        (ImageFormat::Png, p)
    } else if let Some(p) = url.strip_prefix("data:image/jpeg;base64,") {
        (ImageFormat::Jpeg, p)
    } else {
        return Err(INVALID.into());
    };
    let bytes = STANDARD.decode(payload).map_err(|_| INVALID)?;
    if bytes.len() > MAX_COPY || image::guess_format(&bytes).ok() != Some(format) {
        return Err(INVALID.into());
    }
    let reader = || {
        let mut reader = ImageReader::with_format(Cursor::new(&bytes), format);
        let mut limits = Limits::default();
        limits.max_image_width = Some(10_000);
        limits.max_image_height = Some(10_000);
        limits.max_alloc = Some(80 * 1024 * 1024);
        reader.limits(limits);
        reader
    };
    let (w, h) = reader().into_dimensions().map_err(|_| INVALID)?;
    if w.min(h) < 46 || u64::from(w) * u64::from(h) > 10_000_000 {
        return Err(INVALID.into());
    }
    let rgb = reader().decode().map_err(|_| INVALID)?.into_rgb8();
    if rgb.dimensions() != (w, h) {
        return Err(INVALID.into());
    }
    let mut output = Vec::new();
    if format == ImageFormat::Png {
        use image::{
            codecs::png::{CompressionType, FilterType, PngEncoder},
            ImageEncoder,
        };
        PngEncoder::new_with_quality(&mut output, CompressionType::Default, FilterType::Adaptive)
            .write_image(&rgb, w, h, ExtendedColorType::Rgb8)
            .map_err(|_| INVALID)?;
        if output.len() <= MAX_COPY {
            return Ok(("png", output));
        }
    }
    for quality in [90, 75, 60] {
        output.clear();
        JpegEncoder::new_with_quality(&mut output, quality)
            .encode(&rgb, w, h, ExtendedColorType::Rgb8)
            .map_err(|_| INVALID)?;
        if output.len() <= MAX_COPY {
            return Ok(("jpg", output));
        }
    }
    Err(INVALID.into())
}

fn lookup(grant: &Grant, stem: &str) -> Result<Option<Picture>, String> {
    let index = grant.saved.as_ref().ok_or(READ_ONLY)?;
    for extension in ["jpg", "png"] {
        let name = format!("{stem}.{extension}");
        let Some(expected) = index.get(&name) else {
            continue;
        };
        let mut budget = MAX_COPY as u64;
        if let Some(p) = picture(grant, Path::new(&name), &mut budget) {
            if sha256_hex(&p.bytes) == *expected {
                return Ok(Some(p));
            }
        }
    }
    Ok(None)
}

fn indexed(grant: &Grant, stem: &str) -> bool {
    grant.saved.as_ref().is_some_and(|index| {
        ["jpg", "png"]
            .iter()
            .any(|ext| index.contains_key(&format!("{stem}.{ext}")))
    })
}

fn save_picture(
    store: &Path,
    grant: &mut Grant,
    stem: &str,
    extension: &str,
    bytes: &[u8],
) -> Result<(), String> {
    // Switching folders discards the old index. Never infer a hit from a
    // filename alone. Only a freshly verified, byte-identical viewer copy
    // can restore an entry. Changed *indexed* files remain protected.
    if indexed(grant, stem) {
        return save_copy(store, grant, stem, extension, bytes);
    }
    for slot in [stem.to_owned(), format!("{stem}-2")] {
        let mut occupied = false;
        for ext in ["jpg", "png"] {
            let name = format!("{slot}.{ext}");
            match fs::symlink_metadata(grant.path.join(&name)) {
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(_) => return Err(SAVE_FAILED.into()),
                Ok(_) => occupied = true,
            }
            let mut budget = MAX_COPY as u64;
            let previous = picture(grant, Path::new(&name), &mut budget).ok_or(SAVE_FAILED)?;
            if previous.bytes == bytes {
                grant
                    .saved
                    .as_mut()
                    .ok_or(READ_ONLY)?
                    .insert(name, sha256_hex(bytes));
                return atomic_json_write(store, grant).map_err(|_| STORAGE.into());
            }
        }
        if !occupied {
            return save_copy(store, grant, &slot, extension, bytes);
        }
        // A different verified render can result from changed viewer size.
        // Preserve the original and allow at most one alternate, never overwrite.
    }
    Err(SAVE_FAILED.into())
}

fn save_copy(
    store: &Path,
    grant: &mut Grant,
    stem: &str,
    extension: &str,
    bytes: &[u8],
) -> Result<(), String> {
    // Refuse collisions across formats, including unreadable or broken links.
    // CREATE_NEW with no sharing also protects against a racing creator.
    for ext in ["jpg", "png"] {
        if !matches!(fs::symlink_metadata(grant.path.join(format!("{stem}.{ext}"))),
            Err(e) if e.kind() == ErrorKind::NotFound)
        {
            return Err(SAVE_FAILED.into());
        }
    }
    let name = format!("{stem}.{extension}");
    let mut file = OpenOptions::new()
        .access_mode(FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES | DELETE)
        .write(true)
        .create_new(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(grant.path.join(&name))
        .map_err(|_| SAVE_FAILED)?;
    let result = (|| -> Result<(), String> {
        identity(&file, false).ok_or(SAVE_FAILED)?;
        file.write_all(bytes)
            .and_then(|_| file.sync_all())
            .map_err(|_| SAVE_FAILED)?;
        grant
            .saved
            .as_mut()
            .ok_or(READ_ONLY)?
            .insert(name, sha256_hex(bytes));
        atomic_json_write(store, grant).map_err(|_| STORAGE.into())
    })();
    if result.is_err() {
        // Roll back only the exact file we created, never a path replacement.
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: file is still open exclusively and disposition is valid for the call.
        unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileDispositionInfo,
                (&disposition as *const FILE_DISPOSITION_INFO).cast(),
                std::mem::size_of_val(&disposition) as u32,
            );
        }
    }
    result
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

pub(super) mod video;

#[cfg(test)]
mod tests;

//! Read-only WeChat 4 MP4s. The video picker is a separate grant from the
//! picture folder. A page supplies a bubble poster, never a path or filename.
use super::*;
use image::{imageops, RgbImage};
use tauri_plugin_dialog::MessageDialogButtons;
mod auto;
mod compat;

const MAX_VIDEO: u64 = 128 * 1024 * 1024;
const MAX_POSTER: u64 = 512 * 1024;
const NOT_FOUND: &str = "未找到匹配的视频，请先在微信中播放或下载，再点重试。";
const UNCERTAIN: &str = "无法唯一确认这条视频，请选择本机视频。";
const PICK: &str = "请选择本人的微信 msg\\video 文件夹或其中的月份目录。";
const CANCEL: &str = "已取消选择视频目录。";

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct VideoArgs {
    scope: String,
    poster: Option<String>,
    duration: Option<String>,
    folder_id: Option<String>,
    playback_id: Option<String>,
    digest: Option<String>,
    ticket: Option<String>,
}

// Keep at most one playback copy, only when the dialog offers saving.
// Encoding the same HEVC source twice need not produce byte-identical files.
struct Playback {
    id: String,
    stem: String,
    source_id: String,
    folder_id: String,
    bytes: Vec<u8>,
}

static PLAYBACK: Mutex<Option<Playback>> = Mutex::new(None);

fn release(id: &str) {
    if let Ok(mut p) = PLAYBACK.lock() {
        if p.as_ref().is_some_and(|p| p.id == id) {
            *p = None;
        }
    }
}

impl Playback {
    fn verified(&self, args: &VideoArgs, stem: &str, grant: &Grant) -> Result<&[u8], String> {
        if args.playback_id.as_ref() != Some(&self.id)
            || args.folder_id.as_ref() != Some(&self.folder_id)
            || self.stem != stem
            || self.source_id != grant.id
            || args.digest.as_deref() != Some(sha256_hex(&self.bytes).as_str())
        {
            return Err(CHANGED.into());
        }
        Ok(&self.bytes)
    }
}

fn month(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 7
        && b[4] == b'-'
        && b[..4].iter().all(u8::is_ascii_digit)
        && matches!(s[5..].parse::<u8>(), Ok(1..=12))
        && b[5..].iter().all(u8::is_ascii_digit)
}

// Only use configuration to suggest a starting directory for the OS picker.
// Never infer consent, and never traverse a network share or a junction.
fn suggested_video_dir() -> Option<PathBuf> {
    let mut roots = Vec::new();
    if let Some(config) = dirs::data_dir().map(|d| d.join("Tencent/xwechat/config")) {
        if let Ok((_pinned, _)) = open_folder(&config) {
            for e in fs::read_dir(config).ok()?.take(24).flatten() {
                if e.path().extension().is_none_or(|ext| ext != "ini") {
                    continue;
                }
                if let Some(bytes) = regular(&e.path(), 2048) {
                    if let Ok(base) = std::str::from_utf8(&bytes) {
                        roots.push(PathBuf::from(base.trim()).join("xwechat_files"));
                    }
                }
            }
        }
    }
    if let Some(home) = dirs::document_dir() {
        roots.push(home.join("xwechat_files"));
    }
    let mut choices = Vec::new();
    for root in roots {
        let Ok((_pinned, _)) = open_folder(&root) else {
            continue;
        };
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.take(40).flatten() {
            let path = entry.path().join("msg/video");
            let Ok((_guards, _)) = open_folder(&path) else {
                continue;
            };
            if let Some(latest) = fs::read_dir(&path).ok().and_then(|es| {
                es.take(100)
                    .flatten()
                    .filter(|e| month(&e.file_name().to_string_lossy()))
                    .map(|e| e.file_name())
                    .max()
            }) {
                choices.push((latest, path));
            }
        }
    }
    choices.into_iter().max().map(|(_, p)| p)
}

fn regular(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let f = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    identity(&f, false)?;
    let size = f.metadata().ok()?.len();
    if size == 0 || size > limit {
        return None;
    }
    let mut buf = Vec::with_capacity(size as usize);
    f.take(size).read_to_end(&mut buf).ok()?;
    (buf.len() as u64 == size).then_some(buf)
}

fn read_mp4(path: &Path) -> Option<Vec<u8>> {
    let data = regular(path, MAX_VIDEO)?;
    if data.len() < 24 || &data[4..8] != b"ftyp" {
        return None;
    }
    Some(data)
}

fn jpeg(bytes: &[u8], side: u32) -> Option<RgbImage> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Jpeg);
    let mut limits = Limits::default();
    limits.max_image_width = Some(side);
    limits.max_image_height = Some(side);
    limits.max_alloc = Some(24 * 1024 * 1024);
    reader.limits(limits);
    let rgb = reader.decode().ok()?.into_rgb8();
    (rgb.width().min(rgb.height()) >= 36).then_some(rgb)
}

fn similar(a: &RgbImage, b: &RgbImage) -> bool {
    let aspect = |i: &RgbImage| i.width() as f64 / i.height() as f64;
    if (aspect(a) / aspect(b) - 1.0).abs() > 0.04 {
        return false;
    }
    // Discard the rounded corners, play glyph and bottom duration strip.
    let scale = |i: &RgbImage| imageops::resize(i, 32, 32, imageops::FilterType::Triangle);
    let (a, b) = (scale(a), scale(b));
    let (mut x, mut y, mut xx, mut yy, mut xy, mut err, mut n) = (0., 0., 0., 0., 0., 0., 0.);
    for j in 2..27 {
        for i in 2..30 {
            if (10..22).contains(&i) && (10..22).contains(&j) {
                continue;
            }
            let p = a.get_pixel(i, j).0.map(f64::from);
            let q = b.get_pixel(i, j).0.map(f64::from);
            let luma = |c: [f64; 3]| (c[0] + 2. * c[1] + c[2]) / 4.;
            let (u, v) = (luma(p), luma(q));
            x += u;
            y += v;
            xx += u * u;
            yy += v * v;
            xy += u * v;
            n += 1.;
            for k in 0..3 {
                err += (p[k] - q[k]).abs()
            }
        }
    }
    let (vx, vy) = (xx - x * x / n, yy - y * y / n);
    vx > 24. * n && vy > 24. * n && err < 36. * n && xy - x * y / n > 0.96 * (vx * vy).sqrt()
}

fn match_video(grant: &Grant, poster: &RgbImage) -> Result<Vec<u8>, String> {
    let (_pinned, id) = open_folder(&grant.path)?;
    if id != grant.identity {
        return Err(PICK.into());
    }
    let mut folders = vec![grant.path.clone()];
    if grant.path.ends_with("video") {
        let entries = fs::read_dir(&grant.path).map_err(|_| PICK)?;
        for e in entries.take(128).flatten() {
            if month(&e.file_name().to_string_lossy()) {
                folders.push(e.path())
            }
        }
        folders.sort_unstable_by(|a, b| b.cmp(a));
    }
    let mut found = None;
    let mut budget = 32 * 1024 * 1024;
    let mut count = 0;
    for dir in folders.iter().take(12) {
        let Ok((_guards, directory_id)) = open_folder(dir) else {
            continue;
        };
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for (index, e) in entries.enumerate() {
            if index >= 4096 {
                return Err(UNCERTAIN.into());
            }
            let Ok(e) = e else { continue };
            let name = e.file_name();
            let Some(stem) = name.to_str().and_then(|s| s.strip_suffix(".mp4")) else {
                continue;
            };
            if stem.len() != 32 || !stem.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            count += 1;
            if count > 400 {
                return Err(UNCERTAIN.into());
            }
            let Some(bytes) = regular(&dir.join(format!("{stem}_thumb.jpg")), MAX_POSTER)
                .or_else(|| regular(&dir.join(format!("{stem}.jpg")), MAX_POSTER))
            else {
                continue;
            };
            budget -= bytes.len() as i64;
            if budget < 0 {
                return Err(UNCERTAIN.into());
            }
            let Some(thumb) = jpeg(&bytes, 2048) else {
                continue;
            };
            if !similar(poster, &thumb) {
                continue;
            }
            if found.is_some() {
                return Err(UNCERTAIN.into());
            }
            found = Some((e.path(), directory_id.clone()));
        }
    }
    let (path, folder) = found.ok_or(NOT_FOUND)?;
    let (_pins, verified) = open_folder(path.parent().ok_or(PICK)?)?;
    if verified != folder {
        return Err(UNCERTAIN.into());
    }
    read_mp4(&path).ok_or_else(|| "视频不可用或超过 128 MB，请选择本机视频。".into())
}

fn poster_key(store: &Path, args: &VideoArgs) -> Result<(String, RgbImage), String> {
    let duration = args.duration.as_deref().ok_or(INVALID)?;
    if duration.len() > 9 || !duration.bytes().all(|b| b.is_ascii_digit() || b == b':') {
        return Err(INVALID.into());
    }
    let encoded = args
        .poster
        .as_deref()
        .and_then(|v| v.strip_prefix("data:image/jpeg;base64,"))
        .ok_or(INVALID)?;
    if encoded.len() > 200 * 1024 {
        return Err(INVALID.into());
    }
    let data = STANDARD.decode(encoded).map_err(|_| INVALID)?;
    let poster = jpeg(&data, 320).ok_or(INVALID)?;
    let scope = store.file_name().and_then(|s| s.to_str()).ok_or(INVALID)?;
    Ok((
        format!(
            "WeChat-video-{}",
            sha256_hex(format!("{scope}\0{duration}\0{encoded}").as_bytes())
        ),
        poster,
    ))
}

fn saved_folder(store: &Path, args: &VideoArgs) -> Result<Option<Grant>, String> {
    let Some(id) = args.folder_id.as_ref() else {
        return Ok(None);
    };
    Grant::load(store)?
        .filter(|g| g.id == *id && g.saved.is_some())
        .map(Some)
        .ok_or_else(|| STALE.into())
}

fn cached_video(store: &Path, args: &VideoArgs, stem: &str) -> Option<Vec<u8>> {
    let grant = saved_folder(store, args).ok()??;
    let name = format!("{stem}.mp4");
    let digest = grant.saved.as_ref()?.get(&name)?;
    let (_guards, id) = open_folder(&grant.path).ok()?;
    if id != grant.identity {
        return None;
    }
    let bytes = read_mp4(&grant.path.join(name))?;
    (sha256_hex(&bytes) == *digest).then_some(bytes)
}

fn save_video(store: &Path, args: &VideoArgs, stem: &str, data: &[u8]) -> Result<(), String> {
    if args.digest.as_deref() != Some(sha256_hex(data).as_str()) {
        return Err(CHANGED.into());
    }
    let mut grant = saved_folder(store, args)?.ok_or(READ_ONLY)?;
    let (_pins, id) = open_folder(&grant.path)?;
    if id != grant.identity {
        return Err(STALE.into());
    }
    if cached_video(store, args, stem).as_deref() == Some(data) {
        return Ok(());
    }
    save_copy(store, &mut grant, stem, "mp4", data)
}

fn pick_source(app: &AppHandle, window: &WebviewWindow, title: &str) -> Result<Grant, String> {
    let mut picker = app.dialog().file().set_parent(window).set_title(title);
    if let Some(path) = suggested_video_dir() {
        picker = picker.set_directory(path)
    }
    let path = picker
        .blocking_pick_folder()
        .ok_or(CANCEL)?
        .into_path()
        .map_err(|_| PICK)?;
    if !path.ends_with("video")
        && !path
            .file_name()
            .is_some_and(|s| month(&s.to_string_lossy()))
    {
        return Err(PICK.into());
    }
    let (_guards, identity) = open_folder(&path)?;
    Ok(Grant {
        id: Uuid::new_v4().to_string(),
        path,
        identity,
        saved: None,
        auto_save_to: None,
    })
}

#[tauri::command]
pub(crate) async fn desktop_wechat_video(
    app: AppHandle,
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    document: String,
    token: String,
    op: String,
    args: Value,
) -> Result<tauri::ipc::Response, String> {
    let origin = trusted_main_document_origin(&window, &state)?;
    {
        let mut intents = state.launch_intents.lock().map_err(|_| INVALID)?;
        intents.authenticate(&token)?;
        intents.bind_document(&document, &origin)?;
    }
    let args: VideoArgs = serde_json::from_value(args).map_err(|_| INVALID)?;
    if args.scope.trim().is_empty()
        || args.scope.len() > 1024
        || args.scope.chars().any(char::is_control)
        || !matches!(
            op.as_str(),
            "play" | "save" | "forget" | "choose" | "release" | "prepare" | "auto-save" | "finish"
        )
        || matches!(op.as_str(), "auto-save" | "finish") != args.ticket.is_some()
        || args
            .ticket
            .as_ref()
            .is_some_and(|id| Uuid::parse_str(id).is_err())
        || args
            .playback_id
            .as_ref()
            .is_some_and(|id| Uuid::parse_str(id).is_err())
        || (op == "save") != args.digest.is_some()
        || args
            .digest
            .as_ref()
            .is_some_and(|d| d.len() != 64 || !d.bytes().all(|b| b.is_ascii_hexdigit()))
        || args
            .folder_id
            .as_ref()
            .is_some_and(|id| Uuid::parse_str(id).is_err())
        || (!matches!(op.as_str(), "release" | "auto-save" | "finish")
            && !window.is_focused().unwrap_or(false))
    {
        return Err(INVALID.into());
    }
    if op == "release" {
        release(args.playback_id.as_deref().ok_or(INVALID)?);
        return Ok(tauri::ipc::Response::new(Vec::<u8>::new()));
    }
    let store = grant_path(&state.profile_dir, &origin, &args.scope);
    if op == "finish" {
        auto::end(&store, args.ticket.as_deref());
        return Ok(tauri::ipc::Response::new("true".to_string()));
    }
    let owner = document.clone();
    let access = store.with_extension("video.json");
    let sender = window.clone();
    let core = Arc::clone(state.inner());
    let current = move || -> Result<(), String> {
        if trusted_main_document_origin(&sender, &core)? != origin
            || !core
                .launch_intents
                .lock()
                .map_err(|_| INVALID)?
                .current_document(&document, &origin)
        {
            return Err(INVALID.into());
        }
        Ok(())
    };
    if matches!(op.as_str(), "prepare" | "auto-save") {
        let response = tauri::async_runtime::spawn_blocking(move || -> Result<String, String> {
            current()?;
            if op == "prepare" {
                return auto::prepare(&owner, &store);
            }
            auto::save(&owner, &store, &args, &current, |source, target| {
                auto::authorize(&app, &window, source, target)
            })
            .map(str::to_owned)
        })
        .await
        .map_err(|_| UNAVAILABLE)??;
        return Ok(tauri::ipc::Response::new(json!(response).to_string()));
    }
    let data = tauri::async_runtime::spawn_blocking(move || -> Result<Vec<u8>, String> {
        current()?;
        if op == "forget" {
            let _guard = LISTINGS.lock().map_err(|_| INVALID)?;
            auto::end(&store, None);
            *PLAYBACK.lock().map_err(|_| INVALID)? = None;
            if access.exists() {
                fs::remove_file(access).map_err(|_| STORAGE)?
            }
            return Ok(vec![]);
        }
        let (stem, poster) = poster_key(&store, &args)?;
        if op == "play" || op == "save" {
            let _guard = LISTINGS.lock().map_err(|_| INVALID)?;
            if let Some(data) = cached_video(&store, &args, &stem) {
                current()?;
                if op == "save" {
                    return if args.digest.as_deref() == Some(sha256_hex(&data).as_str()) {
                        Ok(vec![])
                    } else {
                        Err(CHANGED.into())
                    };
                }
                return Ok(data);
            }
        }
        let previous = Grant::load(&access)?;
        let grant = if op == "choose" || (op == "play" && previous.is_none()) {
            let grant = pick_source(
                &app,
                &window,
                "选择本人微信的 msg\\video 目录，允许 Keepwork 按封面读取匹配的 MP4",
            )?;
            current()?;
            let _lock = LISTINGS.lock().map_err(|_| INVALID)?;
            if Grant::load(&access)?.map(|g| g.id) != previous.map(|g| g.id) {
                return Err(STALE.into());
            }
            atomic_json_write(&access, &grant).map_err(|_| STORAGE)?;
            grant
        } else {
            previous.ok_or(PICK)?
        };
        current()?;
        if op == "save" {
            let target = saved_folder(&store, &args)?.ok_or(READ_ONLY)?;
            PLAYBACK
                .lock()
                .map_err(|_| INVALID)?
                .as_ref()
                .ok_or(CHANGED)?
                .verified(&args, &stem, &grant)?;
            if !app
                .dialog()
                .message(format!(
                    "保存正在播放的 MP4 到大图文件夹「{}」？",
                    target
                        .path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                ))
                .title("保存微信视频")
                .buttons(MessageDialogButtons::OkCancelCustom(
                    "保存".into(),
                    "取消".into(),
                ))
                .blocking_show()
            {
                return Err("已取消保存。".into());
            }
            let _lock = LISTINGS.lock().map_err(|_| INVALID)?;
            current()?;
            if !Grant::load(&access)?.is_some_and(|g| g.id == grant.id) {
                return Err(STALE.into());
            }
            let mut playback = PLAYBACK.lock().map_err(|_| INVALID)?;
            let bytes = playback
                .as_ref()
                .ok_or(CHANGED)?
                .verified(&args, &stem, &grant)?;
            save_video(&store, &args, &stem, bytes)?;
            *playback = None;
            return Ok(vec![]);
        }
        let bytes = compat::playable(match_video(&grant, &poster)?);
        let _lock = LISTINGS.lock().map_err(|_| INVALID)?;
        current()?;
        if !Grant::load(&access)?.is_some_and(|g| g.id == grant.id) {
            return Err(STALE.into());
        }
        if let (Some(id), Some(folder)) = (
            args.playback_id.as_ref(),
            saved_folder(&store, &args).ok().flatten(),
        ) {
            *PLAYBACK.lock().map_err(|_| INVALID)? = Some(Playback {
                id: id.clone(),
                stem,
                source_id: grant.id,
                folder_id: folder.id,
                bytes: bytes.clone(),
            });
            // A webview crash or a navigation may prevent normal dialog cleanup.
            let key = id.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(20 * 60)).await;
                release(&key);
            });
        }
        Ok(bytes)
    })
    .await
    .map_err(|_| UNAVAILABLE)??;
    Ok(tauri::ipc::Response::new(data))
}

#[cfg(test)]
mod tests {
    use super::super::tests::Temp;
    use super::*;

    fn sample() -> RgbImage {
        RgbImage::from_fn(128, 208, |x, y| {
            image::Rgb([(x * 2) as u8, y as u8, ((x + y) / 32 * 40) as u8])
        })
    }

    fn source(path: PathBuf) -> Grant {
        let (_, identity) = open_folder(&path).unwrap();
        Grant {
            path,
            identity,
            id: Uuid::new_v4().to_string(),
            saved: None,
            auto_save_to: None,
        }
    }

    const MP4: &[u8] = b"\0\0\0\x18ftypisom\0\0\0\0isomiso2";

    #[test]
    fn matches_only_one_paired_video_and_rejects_swapped_or_linked_files() {
        let t = Temp::new();
        let root = t.0.join("video");
        let month = root.join("2026-12");
        fs::create_dir_all(&month).unwrap();
        let grant = source(root);
        let path = month.join(format!("{}.mp4", "a".repeat(32)));
        let jpg = month.join(format!("{}_thumb.jpg", "a".repeat(32)));
        sample().save(&jpg).unwrap();
        let mut poster = sample();
        for y in 84..122 {
            for x in 48..80 {
                poster.put_pixel(x, y, image::Rgb([255; 3]))
            }
        }
        fs::write(&path, MP4).unwrap();
        assert_eq!(match_video(&grant, &poster).unwrap(), MP4);
        assert!(match_video(&grant, &RgbImage::new(128, 208)).is_err());
        let other = month.join(format!("{}.mp4", "b".repeat(32)));
        sample().save(other.with_extension("jpg")).unwrap();
        fs::write(&other, MP4).unwrap();
        assert_eq!(match_video(&grant, &poster).unwrap_err(), UNCERTAIN);
        fs::remove_file(other).unwrap();
        fs::write(&path, b"not a movie").unwrap();
        assert!(match_video(&grant, &poster).is_err());
        fs::write(&path, MP4).unwrap();
        fs::hard_link(&path, t.0.join("outside.mp4")).unwrap();
        assert!(match_video(&grant, &poster).is_err());
    }

    #[test]
    fn saves_only_verified_bytes_to_the_writable_grant_and_never_overwrites() {
        let t = Temp::new();
        let store = t.store();
        let mut encoded = vec![];
        JpegEncoder::new(&mut encoded)
            .encode_image(&sample())
            .unwrap();
        let mut args: VideoArgs = serde_json::from_value(json!({"scope":"a","duration":"0:20",
            "poster":format!("data:image/jpeg;base64,{}",STANDARD.encode(encoded)),
            "folderId":t.select("pick")["id"],"digest":sha256_hex(MP4)}))
        .unwrap();
        let (stem, _) = poster_key(&store, &args).unwrap();
        assert!(save_video(&store, &args, &stem, MP4).is_err());
        args.folder_id = Some(t.select("pick-save")["id"].as_str().unwrap().into());
        let grant = source(t.folder());
        let id = Uuid::new_v4().to_string();
        let playback = Playback {
            id: id.clone(),
            stem: stem.clone(),
            source_id: grant.id.clone(),
            folder_id: args.folder_id.clone().unwrap(),
            bytes: MP4.to_vec(),
        };
        assert!(playback.verified(&args, &stem, &grant).is_err());
        args.playback_id = Some(id);
        assert!(playback.verified(&args, "other", &grant).is_err());
        assert!(playback
            .verified(&args, &stem, &source(t.folder()))
            .is_err());
        assert_eq!(playback.verified(&args, &stem, &grant).unwrap(), MP4);
        assert!(save_video(&store, &args, &stem, b"replaced").is_err());
        save_video(&store, &args, &stem, MP4).unwrap();
        assert_eq!(cached_video(&store, &args, &stem).unwrap(), MP4);
        save_video(&store, &args, &stem, MP4).unwrap();
        let file = t.folder().join(format!("{stem}.mp4"));
        fs::write(&file, b"unrelated").unwrap();
        assert!(cached_video(&store, &args, &stem).is_none());
        assert!(save_video(&store, &args, &stem, MP4).is_err());
        assert_eq!(fs::read(file).unwrap(), b"unrelated");
        assert!(
            serde_json::from_value::<VideoArgs>(json!({"scope":"a","path":"elsewhere"})).is_err()
        );
    }

    #[test]
    fn refresh_saves_once_only_with_matching_duration_current_document_and_writable_grants() {
        fn atom(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
            [&((data.len() + 8) as u32).to_be_bytes()[..], kind, data].concat()
        }
        let t = Temp::new();
        let store = t.store();
        let root = t.0.join("video");
        fs::create_dir(&root).unwrap();
        let f = root.join(format!("{}.mp4", "c".repeat(32)));
        let mut mvhd = vec![0; 12];
        mvhd.extend_from_slice(&1000_u32.to_be_bytes());
        mvhd.extend_from_slice(&20526_u32.to_be_bytes());
        let mut data = atom(b"mvhd", &mvhd);
        let handler = atom(b"hdlr", b"\0\0\0\0\0\0\0\0vide");
        data.extend(atom(b"trak", &atom(b"mdia", &handler)));
        let clip = [MP4, &atom(b"moov", &data)].concat();
        assert!(compat::matches_duration(&clip, 20));
        assert!(!compat::matches_duration(&clip, 16));
        assert!(!compat::matches_duration(
            &atom(b"moov", &atom(b"mvhd", &mvhd)),
            20
        ));
        fs::write(&f, &clip).unwrap();
        let poster = sample();
        poster.save(f.with_extension("jpg")).unwrap();
        let mut jpeg = vec![];
        JpegEncoder::new(&mut jpeg).encode_image(&poster).unwrap();
        t.select("pick");
        assert!(auto::prepare("doc", &store).is_err());
        let target = t.select("pick-save");
        let access = store.with_extension("video.json");
        let ticket = auto::prepare("doc", &store).unwrap();
        let mut args: VideoArgs = serde_json::from_value(
            json!({"scope":"a","poster":format!("data:image/jpeg;base64,{}",STANDARD.encode(jpeg)),
            "duration":"0:15","ticket":ticket,"folderId":target["id"]}),
        )
        .unwrap();
        let unexpected =
            |_: Option<Grant>, _: &Grant| -> Result<Grant, String> { panic!("repeated consent") };
        assert!(auto::save("other", &store, &args, || Ok(()), unexpected).is_err());
        assert_eq!(
            auto::save("doc", &store, &args, || Ok(()), |_, _| Err(CANCEL.into())).unwrap(),
            "cancelled"
        );
        assert!(!access.exists());
        assert!(auto::save("doc", &store, &args, || Ok(()), unexpected).is_err());
        args.ticket = Some(auto::prepare("doc", &store).unwrap());
        let ticket = args.ticket.clone().unwrap();
        assert_eq!(
            auto::save(
                "doc",
                &store,
                &args,
                || Ok(()),
                |old, _| {
                    assert!(old.is_none());
                    Ok(source(root.clone()))
                }
            )
            .unwrap(),
            "mismatch"
        );
        assert_eq!(fs::read_dir(t.folder()).unwrap().count(), 0);
        args.duration = Some("0:20".into());
        let calls = std::cell::Cell::new(0);
        assert!(auto::save(
            "doc",
            &store,
            &args,
            || {
                calls.set(calls.get() + 1);
                if calls.get() == 2 {
                    return Err(STALE.into());
                }
                Ok(())
            },
            unexpected
        )
        .is_err());
        assert_eq!(fs::read_dir(t.folder()).unwrap().count(), 0);
        assert_eq!(
            auto::save("doc", &store, &args, || Ok(()), unexpected).unwrap(),
            "saved"
        );
        let (stem, _) = poster_key(&store, &args).unwrap();
        assert_eq!(cached_video(&store, &args, &stem).unwrap(), clip);
        fs::remove_file(f).unwrap();
        // A new click must reuse the grant without asking again, even if
        // WeChat has already purged the original.
        auto::end(&store, Some(&ticket));
        args.ticket = Some(auto::prepare("doc", &store).unwrap());
        assert_eq!(
            auto::save("doc", &store, &args, || Ok(()), unexpected).unwrap(),
            "exists"
        );
        assert_eq!(fs::read_dir(t.folder()).unwrap().count(), 1);
        auto::end(&store, args.ticket.as_deref());
        assert!(auto::save("doc", &store, &args, || Ok(()), unexpected).is_err());
        args.ticket = Some(auto::prepare("doc", &store).unwrap());
        fs::remove_file(access).unwrap();
        assert!(auto::save("doc", &store, &args, || Ok(()), unexpected).is_err());
        t.select("pick");
        assert!(auto::save("doc", &store, &args, || Ok(()), unexpected).is_err());
        auto::end(&store, None);
    }

    #[test]
    #[ignore = "requires a user-provided poster and a local Windows WeChat cache"]
    fn verify_local_video_poster() {
        let mut args = VideoArgs {
            scope: "local-test".into(),
            duration: Some(String::new()),
            poster: Some(std::env::var("KEEPWORK_TEST_VIDEO_POSTER").expect("fixture poster")),
            playback_id: None,
            ticket: None,
            digest: None,
            folder_id: None,
        };
        let (_, poster) = poster_key(Path::new("fixture.json"), &args).unwrap();
        let grant = source(suggested_video_dir().expect("no local video directory"));
        let bytes = match_video(&grant, &poster).expect("no unique local MP4");
        eprintln!("Verified local MP4, {} bytes", bytes.len());
        if std::env::var_os("KEEPWORK_TEST_VIDEO_CONVERT").is_some() {
            let result = if let Ok(seconds) = std::env::var("KEEPWORK_TEST_VIDEO_SECONDS") {
                let seconds: u32 = seconds.parse().unwrap();
                assert!(compat::matches_duration(&bytes, seconds));
                // Exercise actual saving only in a unique temporary fixture.
                // Never use an existing grant, profile, or output directory.
                let scratch =
                    std::env::temp_dir().join(format!("keepwork-test-video-{}", Uuid::new_v4()));
                fs::create_dir(&scratch).unwrap();
                let t = Temp(scratch);
                fs::create_dir(t.folder()).unwrap();
                let store = t.store();
                args.duration = Some(format!("{}:{:02}", seconds / 60, seconds % 60));
                args.folder_id = Some(t.select("pick-save")["id"].as_str().unwrap().to_owned());
                args.ticket = Some(auto::prepare("test", &store).unwrap());
                assert_eq!(
                    auto::save("test", &store, &args, || Ok(()), |_, _| Ok(grant)).unwrap(),
                    "saved"
                );
                args.ticket = Some(auto::prepare("test", &store).unwrap());
                assert_eq!(
                    auto::save(
                        "test",
                        &store,
                        &args,
                        || Ok(()),
                        |_, _| panic!("unexpected picker")
                    )
                    .unwrap(),
                    "exists"
                );
                auto::end(&store, None);
                assert_eq!(fs::read_dir(t.folder()).unwrap().count(), 1);
                let (stem, _) = poster_key(&store, &args).unwrap();
                let saved = cached_video(&store, &args, &stem).unwrap();
                assert!(compat::matches_duration(&saved, seconds));
                eprintln!("Verified automatic save, deduplication and playback lookup");
                saved
            } else {
                compat::playable(bytes.clone())
            };
            assert_ne!(
                sha256_hex(&bytes),
                sha256_hex(&result),
                "expected HEVC conversion"
            );
            assert!(result.windows(4).any(|b| b == b"avcC"));
            eprintln!("Verified H.264 conversion, {} bytes", result.len());
        }
    }
}

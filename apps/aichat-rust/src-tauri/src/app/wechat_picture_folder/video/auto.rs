//! A trusted, manual history refresh may save matched MP4s, never return
//! their bytes. Scope the short-lived ticket to the document and both grants.
use super::*;
use std::time::{Duration, Instant};

struct Refresh {
    id: String,
    document: String,
    store: PathBuf,
    folder: String,
    source: Option<String>,
    started: Instant,
    remaining: usize,
}
static ACTIVE: Mutex<Option<Refresh>> = Mutex::new(None);

impl Refresh {
    fn check(&self, document: &str, store: &Path, args: &VideoArgs) -> Result<(), String> {
        if self.document != document
            || self.store != store
            || args.ticket.as_ref() != Some(&self.id)
            || args.folder_id.as_ref() != Some(&self.folder)
            || self.started.elapsed() > Duration::from_secs(600)
        {
            return Err(STALE.into());
        }
        Ok(())
    }
}

pub(super) fn prepare(document: &str, store: &Path) -> Result<String, String> {
    let _guard = LISTINGS.lock().map_err(|_| INVALID)?;
    let target = Grant::load(store)?
        .filter(|g| g.saved.is_some())
        .ok_or(READ_ONLY)?;
    let source = Grant::load(&store.with_extension("video.json"))?;
    let id = Uuid::new_v4().to_string();
    *ACTIVE.lock().map_err(|_| INVALID)? = Some(Refresh {
        id: id.clone(),
        document: document.to_owned(),
        store: store.to_owned(),
        folder: target.id,
        source: source.map(|g| g.id),
        started: Instant::now(),
        remaining: 100,
    });
    Ok(id)
}

pub(super) fn end(store: &Path, ticket: Option<&str>) {
    if let Ok(mut active) = ACTIVE.lock() {
        if active
            .as_ref()
            .is_some_and(|r| r.store == store && ticket.is_none_or(|id| id == r.id))
        {
            *active = None;
        }
    }
}

pub(super) fn authorize(
    app: &AppHandle,
    window: &WebviewWindow,
    source: Option<Grant>,
    target: &Grant,
) -> Result<Grant, String> {
    let name = target
        .path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let Some(grant) = source else {
        return pick_source(
            app,
            window,
            &format!("选择本人微信 msg\\video 目录，允许刷新时自动保存匹配的视频到「{name}」"),
        );
    };
    let prompt=format!("以后手动刷新微信消息时，将已下载且匹配的视频自动保存到大图文件夹「{name}」？可在微信渠道设置中取消视频目录授权。");
    if !app
        .dialog()
        .message(prompt)
        .parent(window)
        .title("自动保存微信视频")
        .buttons(MessageDialogButtons::OkCancelCustom(
            "允许自动保存".into(),
            "取消".into(),
        ))
        .blocking_show()
    {
        return Err(CANCEL.into());
    }
    Ok(grant)
}

pub(super) fn save(
    document: &str,
    store: &Path,
    args: &VideoArgs,
    current: impl Fn() -> Result<(), String>,
    authorize: impl FnOnce(Option<Grant>, &Grant) -> Result<Grant, String>,
) -> Result<&'static str, String> {
    let (stem, poster) = poster_key(store, args)?;
    let Some(duration) = seconds(args.duration.as_deref().unwrap_or_default()) else {
        return Ok("mismatch");
    };
    let access = store.with_extension("video.json");
    let (previous, target) = {
        let _guard = LISTINGS.lock().map_err(|_| INVALID)?;
        current()?;
        let mut active = ACTIVE.lock().map_err(|_| INVALID)?;
        let r = active.as_mut().ok_or(STALE)?;
        r.check(document, store, args)?;
        r.remaining = r.remaining.checked_sub(1).ok_or(INVALID)?;
        let target = saved_folder(store, args)?.ok_or(READ_ONLY)?;
        let previous = Grant::load(&access)?;
        if previous.as_ref().map(|g| &g.id) != r.source.as_ref() {
            return Err(STALE.into());
        }
        if cached_video(store, args, &stem).is_some() {
            return Ok("exists");
        }
        (previous, target)
    };
    let source = if previous.as_ref().and_then(|g| g.auto_save_to.as_ref()) == Some(&target.id) {
        previous.ok_or(STALE)?
    } else {
        // Never hold a listing or refresh lock across a native dialog.
        let mut grant = match authorize(previous, &target) {
            Ok(g) => g,
            Err(e) if e == CANCEL => {
                end(store, args.ticket.as_deref());
                return Ok("cancelled");
            }
            Err(e) => return Err(e),
        };
        let _guard = LISTINGS.lock().map_err(|_| INVALID)?;
        current()?;
        let mut active = ACTIVE.lock().map_err(|_| INVALID)?;
        let r = active.as_mut().ok_or(STALE)?;
        r.check(document, store, args)?;
        saved_folder(store, args)?.ok_or(READ_ONLY)?;
        if Grant::load(&access)?.map(|g| g.id) != r.source {
            return Err(STALE.into());
        }
        grant.auto_save_to = Some(target.id);
        atomic_json_write(&access, &grant).map_err(|_| STORAGE)?;
        r.source = Some(grant.id.clone());
        grant
    };
    let bytes = match match_video(&source, &poster) {
        Ok(data) => data,
        Err(e) if e == NOT_FOUND => return Ok("unavailable"),
        Err(e) if e == UNCERTAIN => return Ok("mismatch"),
        Err(e) if e == PICK => return Err(e),
        Err(_) => return Ok("failed"),
    };
    // Unlike manual playback there is no HTML video element to verify timing.
    if !compat::matches_duration(&bytes, duration) {
        return Ok("mismatch");
    }
    let bytes = compat::playable(bytes);
    if !compat::matches_duration(&bytes, duration) {
        return Ok("failed");
    }
    let _guard = LISTINGS.lock().map_err(|_| INVALID)?;
    current()?;
    let active = ACTIVE.lock().map_err(|_| INVALID)?;
    let r = active.as_ref().ok_or(STALE)?;
    r.check(document, store, args)?;
    let mut folder = saved_folder(store, args)?.ok_or(READ_ONLY)?;
    let latest = Grant::load(&access)?.ok_or(STALE)?;
    if latest.id != source.id || latest.auto_save_to.as_ref() != Some(&folder.id) {
        return Err(STALE.into());
    }
    let (_src, src) = open_folder(&source.path)?;
    let (_dest, dest) = open_folder(&folder.path)?;
    if src != source.identity || dest != folder.identity {
        return Err(STALE.into());
    }
    if cached_video(store, args, &stem).is_some() {
        return Ok("exists");
    }
    match save_copy(store, &mut folder, &stem, "mp4", &bytes) {
        Ok(()) => Ok("saved"),
        Err(_) => Ok("failed"),
    }
}

fn seconds(value: &str) -> Option<u32> {
    let mut parts = value.split(':');
    let head = parts.next()?;
    if head.is_empty() || head.len() > 3 {
        return None;
    }
    let mut n = head.parse::<u32>().ok()?;
    let mut count = 0;
    for part in parts {
        let num = part.parse::<u32>().ok()?;
        if part.len() != 2 || num >= 60 {
            return None;
        }
        n = n * 60 + num;
        count += 1;
    }
    (n > 0 && matches!(count, 1 | 2)).then_some(n)
}

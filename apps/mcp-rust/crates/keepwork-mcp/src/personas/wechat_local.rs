//! A viewing grant is independent of both the live window and OCR collection.
//! Only explicitly published versions of the directory and histories are shown.
use super::super::util::sha256_hex;
use super::*;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;
fn disk(_: impl std::fmt::Display) -> PersonaError {
    PersonaError::bad("无法读写本机微信记录，请检查磁盘空间和目录权限")
}
fn changed() -> PersonaError {
    PersonaError::bad("本机记录或授权已变化，请重新打开微信面板")
}
pub(super) fn scope(owner: &str, id: &str, account: &str) -> String {
    sha256_hex(&[
        owner.as_bytes(),
        b"\0",
        id.as_bytes(),
        b"\0",
        account.as_bytes(),
    ])
}
// Qt runtime IDs change after a scroll. Use the provider digest and exact
// name for storage only. This never suffices to authorize a native operation.
fn chat(key: &str, name: &str) -> String {
    let stable = key
        .rsplit_once('#')
        .map(|(_, d)| d)
        .filter(|d| d.len() == 64 && d.bytes().all(|c| c.is_ascii_hexdigit()))
        .unwrap_or(key);
    sha256_hex(&[stable.as_bytes(), b"\0", name.as_bytes()])
}
pub(super) fn init(db: &Connection) -> Result<(), PersonaError> {
    // Older helpers use positional INSERTs and return local_view_page.data
    // verbatim. Keep media separate and invalidate it even on a legacy write.
    db.execute_batch("
    CREATE TABLE IF NOT EXISTS local_view_grant(
      owner TEXT NOT NULL,persona TEXT NOT NULL,scope TEXT NOT NULL,token TEXT NOT NULL,PRIMARY KEY(owner,persona));
    CREATE TABLE IF NOT EXISTS local_view_directory(
      scope TEXT PRIMARY KEY,saved INTEGER NOT NULL,complete INTEGER NOT NULL,rows_json TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS local_view_page(
      scope TEXT NOT NULL,chat TEXT NOT NULL,saved INTEGER NOT NULL,state TEXT NOT NULL,data TEXT NOT NULL,PRIMARY KEY(scope,chat));
    CREATE TABLE IF NOT EXISTS local_view_preview_grant(scope TEXT PRIMARY KEY,token TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS local_view_previews(
      scope TEXT NOT NULL,chat TEXT NOT NULL,data TEXT NOT NULL,PRIMARY KEY(scope,chat));
    CREATE TRIGGER IF NOT EXISTS local_view_replace_previews AFTER INSERT ON local_view_page BEGIN
      DELETE FROM local_view_previews WHERE scope=NEW.scope AND chat=NEW.chat;
    END;
    CREATE TRIGGER IF NOT EXISTS local_view_delete_previews AFTER DELETE ON local_view_page BEGIN
      DELETE FROM local_view_previews WHERE scope=OLD.scope AND chat=OLD.chat;
    END;").map_err(disk)
}
pub(super) fn revoke(db: &Connection, owner: &str, id: &str) -> Result<(), PersonaError> {
    db.execute(
        "DELETE FROM local_view_grant WHERE owner=? AND persona=?",
        params![owner, id],
    )
    .map_err(disk)?;
    Ok(())
}
pub(super) fn authorize(
    db: &Connection,
    owner: &str,
    id: &str,
    account: Option<&str>,
) -> Result<(), PersonaError> {
    let Some(account) =
        account.filter(|a| !a.trim().is_empty() && !a.chars().any(char::is_control))
    else {
        return revoke(db, owner, id);
    };
    db.execute(
        "INSERT OR REPLACE INTO local_view_grant VALUES(?,?,?,?)",
        params![
            owner,
            id,
            scope(owner, id, account),
            uuid::Uuid::new_v4().to_string()
        ],
    )
    .map_err(disk)?;
    Ok(())
}
fn grant(db: &Connection, owner: &str, id: &str) -> Result<Option<(String, String)>, PersonaError> {
    db.query_row(
        "SELECT scope,token FROM local_view_grant WHERE owner=? AND persona=?",
        params![owner, id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(disk)
}
fn enabled(db: &Connection, scope: &str) -> Result<bool, PersonaError> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_view_grant WHERE scope=?)",
        [scope],
        |r| r.get(0),
    )
    .map_err(disk)
}
// A reconnect rotates the local token, including on older helpers and OCR.
// Only a UIA connection with both grants may enable previews for that token.
fn preview_granted(db: &Connection, scope: &str) -> Result<bool, PersonaError> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_view_grant JOIN local_view_preview_grant
         USING(scope,token) WHERE scope=?)",
        [scope],
        |r| r.get(0),
    )
    .map_err(disk)
}
#[derive(Default)]
struct Directory {
    saved: i64,
    complete: bool,
    rows: Vec<Value>,
}
fn directory(db: &Connection, scope: &str) -> Result<Option<Directory>, PersonaError> {
    let entry = db
        .query_row(
            "SELECT saved,complete,rows_json FROM local_view_directory WHERE scope=?",
            [scope],
            |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)),
        )
        .optional()
        .map_err(disk)?;
    entry
        .map(|(saved, complete, data)| {
            Ok(Directory {
                saved,
                complete,
                rows: serde_json::from_str(&data).map_err(disk)?,
            })
        })
        .transpose()
}
pub(super) fn has_directory(db: &Connection, scope: &str) -> bool {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_view_directory WHERE scope=?)",
        [scope],
        |r| r.get(0),
    )
    .unwrap_or(false)
}
fn save_rows(
    db: &Connection,
    scope: &str,
    rows: &[Value],
    saved: i64,
    complete: bool,
) -> Result<(), PersonaError> {
    db.execute(
        "INSERT OR REPLACE INTO local_view_directory VALUES(?,?,?,?)",
        params![
            scope,
            saved,
            complete,
            serde_json::to_string(rows).map_err(disk)?
        ],
    )
    .map_err(disk)?;
    Ok(())
}

// True when the last complete scan has been retained.
pub(super) fn save_directory(
    db: &Connection,
    scope: &str,
    rows: &[Value],
    complete: bool,
) -> Result<bool, PersonaError> {
    if !enabled(db, scope)? {
        return Ok(false);
    }
    if !complete && directory(db, scope)?.is_some_and(|d| d.complete) {
        return Ok(true);
    }
    let saved = rows
        .first()
        .and_then(|r| r["localSavedAt"].as_i64())
        .unwrap_or_else(now_ms);
    let mut output = Vec::with_capacity(rows.len());
    for row in rows {
        let mut copy = json!({});
        for field in [
            "name",
            "key",
            "time",
            "preview",
            "pinned",
            "isGroup",
            "ambiguous",
            "historyCleared",
            "lastSeq",
            "unread",
            "mentioned",
        ] {
            if let Some(v) = row.get(field) {
                copy[field] = v.clone();
            }
        }
        if let Some(avatar) = row["avatarPreview"]
            .as_str()
            .filter(|u| u.len() <= 10000 && u.starts_with("data:image/png;base64,"))
        {
            copy["avatarPreview"] = json!(avatar);
        }
        output.push(copy);
    }
    save_rows(db, scope, &output, saved, complete)?;
    Ok(false)
}
pub(super) fn add_search_rows(
    db: &Connection,
    scope: &str,
    results: &[Value],
) -> Result<(), PersonaError> {
    if results.is_empty() || !enabled(db, scope)? {
        return Ok(());
    }
    let mut dir = directory(db, scope)?.unwrap_or_default();
    for row in results {
        if !dir.rows.iter().any(|r| r["key"] == row["key"]) {
            dir.rows.push(row.clone());
        }
    }
    save_rows(db, scope, &dir.rows, dir.saved, dir.complete)
}

const PREVIEW_BUDGET: usize = 1024 * 1024;

fn valid_preview(message: &Value, url: &str, remaining: usize) -> bool {
    use base64::{engine::general_purpose::STANDARD, Engine};
    if url.len() > remaining.min(144 * 1024)
        || !matches!(message["direction"].as_str(), Some("incoming" | "outgoing"))
        || !matches!(message["text"].as_str(), Some("[图片]" | "[动画表情]"))
    {
        return false;
    }
    let Some((kind, data)) = url.split_once(',') else {
        return false;
    };
    let allowed = match kind {
        "data:image/jpeg;base64" => data.starts_with("/9j/") && data.len() > 4,
        "data:image/gif;base64" => {
            message["text"] == "[动画表情]" && data.starts_with("R0lGODlh") && data.len() > 8
        }
        _ => false,
    };
    allowed && STANDARD.decode(data).is_ok()
}

fn page(db: &Connection, scope: &str, chat: &str) -> Result<Option<Value>, PersonaError> {
    let data = db
        .query_row(
            "SELECT p.data,i.data FROM local_view_page p LEFT JOIN local_view_previews i
             ON i.scope=p.scope AND i.chat=p.chat AND EXISTS(
                 SELECT 1 FROM local_view_grant JOIN local_view_preview_grant USING(scope,token) WHERE scope=?1)
             WHERE p.scope=?1 AND p.chat=?2",
            params![scope, chat],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
        )
        .optional()
        .map_err(disk)?;
    let Some((data, images)) = data else {
        return Ok(None);
    };
    let mut page: Value = serde_json::from_str(&data).map_err(disk)?;
    // A damaged preview cache must never prevent text from opening.
    if let Some(images) = images.and_then(|s| serde_json::from_str::<Vec<(usize, String)>>(&s).ok())
    {
        let mut remaining = PREVIEW_BUDGET;
        for (index, url) in images {
            let message = &page["messages"][index];
            if valid_preview(message, &url, remaining) {
                remaining -= url.len();
                page["messages"][index]["imagePreview"] = Value::String(url);
            }
        }
    }
    Ok(Some(page))
}
fn store_page(
    db: &Connection,
    scope: &str,
    chat: &str,
    mut page: Value,
) -> Result<(), PersonaError> {
    // Store only bounded display copies, newest first. Rebuild the indexes
    // alongside the page in this transaction on append, eviction or deletion.
    let mut previews = Vec::new();
    let mut remaining = PREVIEW_BUDGET;
    for (index, message) in page["messages"]
        .as_array_mut()
        .ok_or_else(changed)?
        .iter_mut()
        .enumerate()
        .rev()
    {
        if let Some(Value::String(url)) = message
            .as_object_mut()
            .and_then(|m| m.remove("imagePreview"))
        {
            if valid_preview(message, &url, remaining) {
                remaining -= url.len();
                previews.push((index, url));
            }
        }
    }
    db.execute(
        "INSERT OR REPLACE INTO local_view_page VALUES(?,?,?,?,?)",
        params![
            scope,
            chat,
            page["localSavedAt"].as_i64().unwrap_or(0),
            page["localState"].as_str().ok_or_else(changed)?,
            serde_json::to_string(&page).map_err(disk)?
        ],
    )
    .map_err(disk)?;
    if !previews.is_empty() && preview_granted(db, scope)? {
        db.execute(
            "INSERT INTO local_view_previews VALUES(?,?,?)",
            params![scope, chat, serde_json::to_string(&previews).map_err(disk)?],
        )
        .map_err(disk)?;
    }
    Ok(())
}
fn cached(name: &str, state: &str, saved: i64, messages: Vec<Value>) -> Value {
    let reason = if state == "partial" {
        "interrupted"
    } else if messages.len() == 100 {
        "limit"
    } else {
        "start"
    };
    json!({"verified":true,"recipient":name,"localState":state,"localSavedAt":saved,"messages":messages,
        "history":{"version":2,"maxMessages":100,"reason":reason,"visibleCount":0,"restored":true}})
}
pub(super) fn save_page(
    db: &Connection,
    scope: &str,
    key: &str,
    name: &str,
    result: &mut Value,
    complete: bool,
) -> Result<(), PersonaError> {
    if !enabled(db, scope)? {
        return Ok(());
    }
    if key.is_empty()
        || name.is_empty()
        || result["verified"] != true
        || result["recipient"] != name
    {
        return Err(changed());
    }
    let chat = chat(key, name);
    let messages = result["messages"]
        .as_array()
        .filter(|m| m.len() <= 100 && m.iter().all(|v| v["text"].is_string()))
        .ok_or_else(changed)?;
    if !complete {
        if let Some(mut old) = page(db, scope, &chat)?.filter(|p| {
            p["localState"] != "partial"
                || p["messages"]
                    .as_array()
                    .is_some_and(|m| m.len() >= messages.len())
        }) {
            // A repeat of exactly the same partial history may have fresh
            // thumbnails. Keep the stored text and timestamp untouched. Never
            // reattach a new locator to a different or longer saved transcript.
            if old["localState"] == "partial"
                && result["history"]["verifiedImageRange"] == true
                && old["messages"].as_array().is_some_and(|prior| {
                    prior.len() == messages.len()
                        && prior.iter().zip(messages).all(|(a, b)| {
                            [
                                "text",
                                "videoDuration",
                                "direction",
                                "sender",
                                "time",
                                "seq",
                            ]
                            .iter()
                            .all(|&k| a[k] == b[k])
                        })
                })
            {
                for (prior, fresh) in old["messages"]
                    .as_array_mut()
                    .ok_or_else(changed)?
                    .iter_mut()
                    .zip(messages)
                {
                    if let Some(url) = fresh["imagePreview"]
                        .as_str()
                        .filter(|url| valid_preview(fresh, url, PREVIEW_BUDGET))
                    {
                        // This is a thumbnail-only update of the retained page.
                        // A paused WeChat window can yield a still for a sticker
                        // whose animation was already captured on that page.
                        if url.starts_with("data:image/jpeg;")
                            && prior["imagePreview"]
                                .as_str()
                                .is_some_and(|old| old.starts_with("data:image/gif;"))
                        {
                            continue;
                        }
                        prior["imagePreview"] = json!(url);
                    }
                }
                result["localState"] = json!("partial");
                result["localSavedAt"] = old["localSavedAt"].clone();
                store_page(db, scope, &chat, old)?;
                return Ok(());
            }
            old["localRetained"] = json!(true);
            old["notice"] = json!("同步未完成，已保留上次的本机记录。请刷新消息重试。");
            *result = old;
            return Ok(());
        }
        if messages.is_empty() {
            return Ok(());
        }
    }
    store_verified_page(db, scope, &chat, name, result, complete)
}

fn store_verified_page(
    db: &Connection,
    scope: &str,
    chat: &str,
    name: &str,
    result: &mut Value,
    complete: bool,
) -> Result<(), PersonaError> {
    let messages = result["messages"].as_array().ok_or_else(changed)?;
    let saved = result["localSavedAt"].as_i64().unwrap_or_else(now_ms);
    let state = if !complete {
        "partial"
    } else if messages.is_empty() {
        if result["historyCleared"] == true {
            "cleared"
        } else {
            "empty"
        }
    } else {
        "saved"
    };
    // Never persist native image locators, window handles or draft context.
    let bubbles = messages
        .iter()
        .map(|m| {
            let mut item = json!({});
            for field in [
                "text",
                "videoDuration",
                "direction",
                "sender",
                "time",
                "seq",
                "avatarIndex",
                "imagePreview",
                "gapBefore",
            ] {
                if let Some(v) = m.get(field) {
                    item[field] = v.clone();
                }
            }
            item
        })
        .collect();
    let mut record = cached(name, state, saved, bubbles);
    for field in ["lastSeq", "historyCleared", "isGroup", "avatarPreviews"] {
        if let Some(v) = result.get(field) {
            record[field] = v.clone()
        }
    }
    store_page(db, scope, chat, record)?;
    result["localState"] = json!(state);
    result["localSavedAt"] = json!(saved);
    Ok(())
}

fn media_placeholder(message: &Value) -> bool {
    matches!(
        message["text"].as_str(),
        Some("[图片]" | "[动画表情]" | "[视频]")
    )
}

// Only a continuous, unambiguous overlap can extend a history. A Qt runtime
// id, a sidebar preview or an image placeholder alone is not a message id.
pub(super) fn new_bubbles<'a>(old: &[Value], visible: &'a [Value], fits: bool) -> &'a [Value] {
    if old.is_empty() {
        return if fits { visible } else { &[] };
    }
    let same = |a: &Value, b: &Value| {
        a["text"] == b["text"]
            && ["direction", "time", "videoDuration"].iter().all(|&field| {
                !a[field].is_string() || !b[field].is_string() || a[field] == b[field]
            })
    };
    for n in (1..=old.len().min(visible.len())).rev() {
        let tail = &old[old.len() - n..];
        if tail.iter().all(media_placeholder) {
            break;
        }
        let mut matches = visible
            .windows(n)
            .enumerate()
            .filter(|(_, block)| tail.iter().zip(*block).all(|(a, b)| same(a, b)));
        if let Some((i, _)) = matches.next() {
            // Don't interpret a scroll back to an older duplicate as an arrival.
            if matches.next().is_some()
                || old[..old.len() - 1]
                    .windows(n)
                    .any(|block| tail.iter().zip(block).all(|(a, b)| same(a, b)))
            {
                break;
            }
            return &visible[i + n..];
        }
    }
    &[]
}

// If a whole screen arrived between polls, the old tail can be offscreen.
// Only the native reader can attest that this is the latest viewport. Keep
// the discontinuity visible until a full read repairs it.
pub(super) fn screen_updates(
    old: &[Value],
    visible: &[Value],
    input: &Value,
    source: &Value,
) -> Vec<Value> {
    let added = new_bubbles(old, visible, source["fits"] == true);
    if !added.is_empty()
        || visible.is_empty()
        || input["includeLatestPage"] != true
        || source["latestVerified"] != true
        || old.windows(visible.len()).any(|block| {
            block
                .iter()
                .zip(visible)
                .all(|(a, b)| a["text"] == b["text"])
        })
    {
        return added.to_vec();
    }
    // A repeated media label proves neither continuity nor that the entire
    // verified screen is old. Show only the unseen suffix after the ambiguity.
    let mut latest = visible;
    if let Some(tail) = old.last() {
        if let Some(i) = visible.iter().rposition(|m| m["text"] == tail["text"]) {
            if !media_placeholder(tail) {
                return vec![];
            }
            latest = &visible[i + 1..];
            if latest.is_empty()
                || latest.iter().all(media_placeholder)
                || latest
                    .iter()
                    .any(|m| old.iter().any(|v| v["text"] == m["text"]))
            {
                return vec![];
            }
        }
    }
    let mut latest = latest.to_vec();
    latest[0]["gapBefore"] = json!(true);
    latest
}

// Directory timestamps can be newer than the last visible time separator.
// Keep the bubble time unchanged so it still matches the next viewport.
pub(super) fn latest_time(source: &Value) -> Option<&str> {
    source["latestTime"]
        .as_str()
        .filter(|_| source["latestVerified"] == true)
}

// Publish only the new suffix of this exact saved page. An OCR poll has
// sequence numbers. A UIA poll has just the verified, stationary viewport.
pub(super) fn refresh(
    db: &Connection,
    scope: &str,
    input: &Value,
    source: &Value,
    ocr: bool,
) -> Result<Value, PersonaError> {
    let key = input["rowKey"].as_str().ok_or_else(changed)?;
    let name = input["recipient"].as_str().ok_or_else(changed)?;
    let target = chat(key, name);
    // The five-second poll usually finds nothing. Compare just the text and
    // metadata first, then load the media only if we must rewrite this page.
    let data: String = db
        .query_row(
            "SELECT data FROM local_view_page WHERE scope=? AND chat=?",
            params![scope, &target],
            |r| r.get(0),
        )
        .optional()
        .map_err(disk)?
        .ok_or_else(changed)?;
    let mut record: Value = serde_json::from_str(&data).map_err(disk)?;
    if record["recipient"] != name
        || record["localSavedAt"] != input["localSavedAt"]
        || !matches!(
            record["localState"].as_str(),
            Some("saved" | "empty" | "partial")
        )
    {
        return Err(changed());
    }
    let old = record["messages"].as_array().ok_or_else(changed)?;
    let visible = source["messages"].as_array().ok_or_else(changed)?;
    let added = if ocr {
        let seq = record["lastSeq"].as_u64().ok_or_else(changed)?;
        let offset = visible.partition_point(|m| m["seq"].as_u64().is_some_and(|v| v <= seq));
        visible[offset..].to_vec()
    } else if record["tailRemoved"] == true {
        vec![]
    } else {
        screen_updates(old, visible, input, source)
    };
    let mut result = json!({"verified":true,"recipient":name,"messages":added});
    let Some(last) = added.last() else {
        return Ok(result);
    };
    if !ocr && preview_granted(db, scope)? {
        record = page(db, scope, &target)?.ok_or_else(changed)?;
    }
    let messages = record["messages"].as_array_mut().ok_or_else(changed)?;
    messages.extend_from_slice(&added);
    messages.drain(..messages.len().saturating_sub(100));
    let previous = input["localSavedAt"].as_i64().ok_or_else(changed)?;
    record["localSavedAt"] = json!(now_ms().max(previous.saturating_add(1)));
    if ocr {
        record["lastSeq"] = last["seq"].clone();
        result["lastSeq"] = last["seq"].clone();
    }
    let complete = record["localState"] != "partial" && added[0]["gapBefore"] != true;
    // A verified suffix can advance a 100-row partial page without claiming
    // the older gap has been filled. Never promote it to a complete history.
    store_verified_page(db, scope, &target, name, &mut record, complete)?;
    result["localSavedAt"] = record["localSavedAt"].clone();
    result["localState"] = record["localState"].clone();
    if let Some(mut dir) = directory(db, scope)? {
        if let Some(row) = dir
            .rows
            .iter_mut()
            .find(|r| r["key"] == key && r["name"] == name)
        {
            row["preview"] = json!(last["text"]
                .as_str()
                .ok_or_else(changed)?
                .chars()
                .take(160)
                .collect::<String>());
            let verified_time = if ocr { None } else { latest_time(source) };
            if let Some(time) = verified_time.or_else(|| last["time"].as_str()) {
                row["time"] = json!(time);
            }
            save_rows(db, scope, &dir.rows, dir.saved, dir.complete)?;
        }
    }
    Ok(result)
}

fn snapshot(
    db: &Connection,
    owner: &str,
    id: &str,
    view: &Value,
) -> Result<Option<Value>, PersonaError> {
    let Some((scope, token)) = grant(db, owner, id)? else {
        return Ok(None);
    };
    let saved = directory(db, &scope)?;
    let has_directory = saved.is_some();
    let mut data = saved.unwrap_or_default();
    let live = view["directoryRows"].as_array();
    if !has_directory {
        data.rows = live.cloned().unwrap_or_default();
    }
    let live: HashMap<_, _> = live
        .into_iter()
        .flatten()
        .filter_map(|r| Some((r["key"].as_str()?, r)))
        .collect();
    let mut query = db
        .prepare("SELECT chat,state,saved FROM local_view_page WHERE scope=?")
        .map_err(disk)?;
    let states = query
        .query_map([&scope], |r| {
            Ok((
                r.get::<_, String>(0)?,
                (r.get::<_, String>(1)?, r.get::<_, i64>(2)?),
            ))
        })
        .map_err(disk)?
        .collect::<Result<HashMap<_, _>, _>>()
        .map_err(disk)?;
    for row in &mut data.rows {
        let (Some(key), Some(name)) = (row["key"].as_str(), row["name"].as_str()) else {
            continue;
        };
        let target = chat(key, name);
        if let Some(current) = live.get(key).filter(|r| r["name"] == name) {
            for field in [
                "unread",
                "mentioned",
                "lastSeq",
                "pending",
                "gap",
                "ambiguous",
                "isGroup",
            ] {
                if let Some(v) = current.get(field) {
                    row[field] = v.clone()
                }
            }
        }
        if let Some((state, saved)) = states.get(&target) {
            row["localState"] = json!(state);
            row["localSavedAt"] = json!(saved);
            row["historyCleared"] = json!(state == "cleared");
            if state == "cleared" {
                row["preview"] = json!("");
            }
        } else {
            row["localState"] = json!(if row["historyCleared"] == true {
                "cleared"
            } else {
                "missing"
            });
        }
    }
    let mut local = json!({"id":token,"rows":data.rows,"savedAt":data.saved,"complete":data.complete,"hasDirectory":has_directory});
    if preview_granted(db, &scope)? {
        local["imagePreviewVersion"] = json!(1);
    }
    Ok(Some(local))
}

pub(super) fn decorate(db: &Connection, owner: &str, id: &str, view: &mut Value) {
    view["windowsLocalHistoryVersion"] = json!(1);
    match snapshot(db, owner, id, view) {
        Ok(Some(local)) => {
            if view["directoryId"].is_string() && view["status"] == "已连接" {
                view["directoryRows"] = local["rows"].clone();
                if local["hasDirectory"] == true {
                    view["directoryComplete"] = local["complete"].clone();
                }
            }
            view["localHistory"] = local;
        }
        Ok(None) => {}
        Err(e) => view["localHistoryNotice"] = json!(e.message),
    }
}

// Caller owns the transaction, so cleared previews cannot survive a crash.
pub(super) fn clear(
    db: &Connection,
    scope: &str,
    key: Option<&str>,
    seq: Option<u64>,
) -> Result<(), PersonaError> {
    if key.is_none() {
        db.execute("DELETE FROM local_view_page WHERE scope=?", [scope])
            .map_err(disk)?;
    }
    let Some(mut dir) = directory(db, scope)? else {
        return Ok(());
    };
    for row in dir
        .rows
        .iter_mut()
        .filter(|r| key.is_none_or(|key| r["key"] == key))
    {
        let name = row["name"].as_str().ok_or_else(changed)?;
        let target = chat(row["key"].as_str().ok_or_else(changed)?, name);
        if let Some(seq) = seq {
            let Some(mut current) = page(db, scope, &target)? else {
                continue;
            };
            let messages = current["messages"].as_array_mut().ok_or_else(changed)?;
            let Some(index) = messages.iter().position(|m| m["seq"] == seq) else {
                continue;
            };
            let was_last = index + 1 == messages.len();
            messages.remove(index);
            if messages.is_empty() {
                current["localState"] = json!("cleared");
            }
            current["lastSeq"] = current["messages"]
                .as_array()
                .and_then(|m| m.last())
                .map(|m| m["seq"].clone())
                .unwrap_or(json!(0));
            store_page(db, scope, &target, current)?;
            if !was_last {
                continue;
            }
        } else {
            let mut empty = cached(name, "cleared", 0, vec![]);
            empty["historyCleared"] = json!(true);
            store_page(db, scope, &target, empty)?;
            row["historyCleared"] = json!(true);
            row["unread"] = json!(0);
            row["mentioned"] = json!(false);
        }
        row["preview"] = json!("");
    }
    save_rows(db, scope, &dir.rows, dir.saved, dir.complete)
}

pub(super) fn sent(
    db: &Connection,
    scope: &str,
    key: &str,
    text: &str,
    seq: Option<u64>,
) -> Result<(), PersonaError> {
    if !enabled(db, scope)? {
        return Ok(());
    }
    let Some(mut dir) = directory(db, scope)? else {
        return Ok(());
    };
    let Some(index) = dir.rows.iter().position(|r| r["key"] == key) else {
        return Ok(());
    };
    // Match the UI's ordering for a confirmed send. Do not import any
    // unrelated changes from the background roster into the saved list.
    let mut row = dir.rows.remove(index);
    let target = chat(key, row["name"].as_str().ok_or_else(changed)?);
    row["preview"] = json!(text.chars().take(160).collect::<String>());
    row["time"] = json!(chrono::Local::now().format("%H:%M").to_string());
    row["historyCleared"] = json!(false);
    let pos = if row["pinned"] == true {
        0
    } else {
        dir.rows.iter().take_while(|r| r["pinned"] == true).count()
    };
    dir.rows.insert(pos, row);
    save_rows(db, scope, &dir.rows, dir.saved, dir.complete)?;
    let Some(mut record) = page(db, scope, &target)? else {
        return Ok(());
    };
    let mut item = json!({"direction":"outgoing","text":text});
    if let Some(seq) = seq {
        item["seq"] = json!(seq);
        record["lastSeq"] = json!(seq);
    }
    let messages = record["messages"].as_array_mut().ok_or_else(changed)?;
    messages.push(item);
    if messages.len() > 100 {
        messages.remove(0);
    }
    if record["localState"] != "partial" {
        record["localState"] = json!("saved");
    }
    record["historyCleared"] = json!(false);
    store_page(db, scope, &target, record)
}

impl PersonaWechat {
    pub(super) fn history_store(&self, create: bool) -> Result<Option<inbox::Store>, PersonaError> {
        let dir = self.legacy.parent().ok_or_else(changed)?;
        if !create && !dir.join(inbox::FILE).try_exists().map_err(disk)? {
            return Ok(None);
        }
        inbox::Store::open(dir).map(Some)
    }
    pub(super) fn forget_history_access(&self, owner: &str, id: &str) -> Result<(), PersonaError> {
        if let Some(store) = self.history_store(false)? {
            revoke(store.connection(), owner, id)?;
        }
        Ok(())
    }
    pub(super) fn offer_local(
        &self,
        owner: &str,
        id: &str,
        packet: &mut Value,
    ) -> Result<(), PersonaError> {
        packet["offerLocalHistory"] = json!(true);
        packet["inboxOwner"] = json!(owner);
        if let Some(store) = self.history_store(false)? {
            if let Some((scope, _)) = grant(store.connection(), owner, id)? {
                packet["savedInboxScope"] = json!(scope);
            }
        }
        Ok(())
    }
    pub(super) fn local_view(&self, owner: &str, id: &str, view: &mut Value) {
        if self.mac
            || wechat_native::uia_only()
            || view["status"] == LEGACY
            || view["status"] == OTHER
        {
            return;
        }
        if cfg!(test) || wechat_native::ocr_available() {
            view["windowsLocalHistoryVersion"] = json!(1);
        }
        match self.history_store(false) {
            Ok(Some(store)) => decorate(store.connection(), owner, id, view),
            Err(e) => view["localHistoryNotice"] = json!(e.message),
            _ => {}
        }
    }
    pub(super) fn checked_local(
        &self,
        owner: &str,
        id: &str,
        input: &Value,
    ) -> Result<(inbox::Store, String), PersonaError> {
        let store = self.history_store(false)?.ok_or_else(changed)?;
        let (scope, _) = grant(store.connection(), owner, id)?
            .filter(|(_, token)| {
                input["windowsLocalHistoryVersion"] == 1 && input["localHistoryId"] == *token
            })
            .ok_or_else(changed)?;
        Ok((store, scope))
    }

    // A confirmed full scan or verified send may originate from an older
    // panel attached to the same live window. Never grant it offline reads.
    pub(super) fn live_history(
        &self,
        b: &Binding,
        input: &Value,
    ) -> Result<(inbox::Store, String), PersonaError> {
        if input.get("localHistoryId").is_some()
            || input.get("windowsLocalHistoryVersion").is_some()
        {
            return self.checked_local(&b.owner, &b.id, input);
        }
        let account = b
            .window
            .local_history_account
            .as_deref()
            .ok_or_else(changed)?;
        let store = self.history_store(false)?.ok_or_else(changed)?;
        let expected = scope(&b.owner, &b.id, account);
        if !enabled(store.connection(), &expected)? {
            return Err(changed());
        }
        Ok((store, expected))
    }

    pub(super) fn local_request(
        &self,
        owner: &str,
        id: &str,
        input: &Value,
    ) -> Result<Value, PersonaError> {
        let mut state = self.lock();
        if self.mac
            || wechat_native::uia_only()
            || self.legacy_binding(&mut state)
            || state
                .binding
                .as_ref()
                .is_some_and(|b| !b.belongs_to(owner, id))
            || state
                .inbox
                .as_ref()
                .is_some_and(|b| !b.belongs_to(owner, id))
        {
            return Err(changed());
        }
        let (store, scope) = self.checked_local(owner, id, input)?;
        if input["action"] == "revoke-local-history" {
            if input["confirmed"] != true {
                return Err(changed());
            }
            revoke(store.connection(), owner, id)?;
            if let Some(b) = state.binding.as_mut() {
                b.window.local_history_account = None;
                b.directory.local_display = false;
                if b.directory.restored_only {
                    b.directory = Default::default();
                }
            }
            return Ok(self.view_locked(&mut state, owner, id));
        }
        let name = input["recipient"].as_str().ok_or_else(changed)?;
        let key = input["rowKey"].as_str().ok_or_else(changed)?;
        // A caller cannot enumerate previous directory keys or use an expired grant.
        let view = self.view_locked(&mut state, owner, id);
        let local = &view["localHistory"];
        if local["id"] != input["localHistoryId"] {
            return Err(changed());
        }
        let rows = local["rows"].as_array().ok_or_else(changed)?;
        let row = rows
            .iter()
            .find(|r| r["key"] == key && r["name"] == name && r["ambiguous"] != true)
            .ok_or_else(changed)?;
        if key.is_empty()
            || rows
                .iter()
                .filter(|r| r["name"] == name && r["isGroup"] == row["isGroup"])
                .count()
                != 1
        {
            return Err(PersonaError::bad("存在重名会话，无法核对本机记录"));
        }
        let mut record = page(store.connection(), &scope, &chat(key, name))?.unwrap_or_else(|| {
            cached(
                name,
                if row["historyCleared"] == true {
                    "cleared"
                } else {
                    "missing"
                },
                0,
                vec![],
            )
        });
        if record["recipient"] != name {
            return Err(changed());
        }
        if let Some(revision) = view.get("wechatCacheRevision") {
            record["wechatCacheRevision"] = revision.clone();
        }
        Ok(record)
    }

    pub(super) fn bind_local(
        &self,
        owner: &str,
        id: &str,
        window: &Window,
    ) -> Result<directory::Directory, PersonaError> {
        let mut restored = directory::Directory::default();
        let account = window.local_history_account.as_deref();
        restored.local_display = account.is_some();
        let Some(store) = self.history_store(account.is_some())? else {
            return Ok(restored);
        };
        store.transaction(|db| {
            authorize(db, owner, id, account)?;
            if let Some(account) = account {
                if window.image_preview {
                    db.execute(
                        "INSERT OR REPLACE INTO local_view_preview_grant
                         SELECT scope,token FROM local_view_grant WHERE owner=? AND persona=?",
                        params![owner, id],
                    )
                    .map_err(disk)?;
                }
                if let Some(data) = directory(db, &scope(owner, id, account))? {
                    restored.restore(&data.rows, data.complete)?;
                }
            }
            Ok(())
        })?;
        Ok(restored)
    }
}

pub(super) fn clear_message(
    db: &Connection,
    scope: &str,
    key: &str,
    name: &str,
    index: usize,
    saved: i64,
    clear_preview: bool,
) -> Result<(), PersonaError> {
    let target = chat(key, name);
    let mut current = page(db, scope, &target)?.ok_or_else(changed)?;
    if current["localSavedAt"] != saved {
        return Err(changed());
    }
    let messages = current["messages"].as_array_mut().ok_or_else(changed)?;
    if index >= messages.len() {
        return Err(changed());
    }
    let removed = messages.remove(index);
    if removed["gapBefore"] == true && index < messages.len() {
        messages[index]["gapBefore"] = json!(true);
    }
    if messages.is_empty() {
        current["localState"] = json!("cleared");
    } else if index == messages.len() {
        current["tailRemoved"] = json!(true);
    }
    store_page(db, scope, &target, current)?;
    if clear_preview {
        if let Some(mut dir) = directory(db, scope)? {
            for r in dir
                .rows
                .iter_mut()
                .filter(|r| r["key"] == key && r["name"] == name)
            {
                r["preview"] = json!("");
            }
            save_rows(db, scope, &dir.rows, dir.saved, dir.complete)?;
        }
    }
    Ok(())
}

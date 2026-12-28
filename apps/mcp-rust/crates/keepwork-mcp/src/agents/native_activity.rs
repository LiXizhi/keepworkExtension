//! Activity for Codex turns running in a separate process on macOS.
use serde::Deserialize;
use serde_json::Value;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

const MAX_HEADER: u64 = 128 * 1024;
const MAX_TAIL: u64 = 8 * 1024 * 1024;

#[derive(Deserialize)]
struct RolloutRecord {
    #[serde(rename = "type")]
    kind: String,
    payload: RolloutPayload,
}

#[derive(Deserialize)]
struct RolloutPayload {
    #[serde(rename = "type")]
    kind: Option<String>,
    id: Option<String>,
}

fn verified_rollout(home: &Path, path: &Path, thread_id: &str) -> Option<PathBuf> {
    if !home.is_absolute() || !path.is_absolute() {
        return None;
    }
    let home = home.canonicalize().ok()?;
    let sessions = home.join("sessions").canonicalize().ok()?;
    let path = path.canonicalize().ok()?;
    let name = path.file_name()?.to_str()?;
    if !sessions.starts_with(home)
        || !path.starts_with(&sessions)
        || !name.starts_with("rollout-")
        || !name.ends_with(&format!("-{thread_id}.jsonl"))
        || !fs::metadata(&path).ok()?.is_file()
    {
        return None;
    }
    let mut file = BufReader::new(File::open(&path).ok()?);
    let mut header = Vec::new();
    file.by_ref()
        .take(MAX_HEADER)
        .read_until(b'\n', &mut header)
        .ok()?;
    let meta: RolloutRecord = serde_json::from_slice(&header).ok()?;
    if meta.kind != "session_meta" || meta.payload.id.as_deref() != Some(thread_id) {
        return None;
    }
    unfinished_turn(&mut file).ok()?.then_some(path)
}

fn unfinished_turn(file: &mut BufReader<File>) -> std::io::Result<bool> {
    let end = file.get_ref().metadata()?.len();
    let start = end.saturating_sub(MAX_TAIL);
    file.seek(SeekFrom::Start(start))?;
    let mut tail = Vec::new();
    file.take(end - start).read_to_end(&mut tail)?;
    // Ignore a partial first record and an append that has not written its newline yet.
    let Some(last) = tail.iter().rposition(|&byte| byte == b'\n') else {
        return Ok(false);
    };
    let tail = &tail[..last];
    let first = if start == 0 {
        0
    } else if let Some(newline) = tail.iter().position(|&byte| byte == b'\n') {
        newline + 1
    } else {
        return Ok(false);
    };
    for line in tail[first..].rsplit(|&byte| byte == b'\n') {
        let Ok(record) = serde_json::from_slice::<RolloutRecord>(line) else {
            continue;
        };
        if record.kind != "event_msg" {
            continue;
        }
        match record.payload.kind.as_deref() {
            Some("task_started") => return Ok(true),
            Some("task_complete" | "turn_aborted") => return Ok(false),
            _ => {}
        }
    }
    Ok(false)
}

pub(super) async fn is_running(home: PathBuf, thread: &Value) -> bool {
    let (Some(thread_id), Some(path)) = (thread["id"].as_str(), thread["path"].as_str()) else {
        return false;
    };
    let (thread_id, path) = (thread_id.to_owned(), PathBuf::from(path));
    let Ok(Some(path)) =
        tokio::task::spawn_blocking(move || verified_rollout(&home, &path, &thread_id)).await
    else {
        return false;
    };

    // Detached thread/read can label an unfinished rollout interrupted. An
    // unfinished rollout alone also survives a crash. Require a live Codex
    // writer on the same file, and never resume the thread just to check it.
    let mut command = tokio::process::Command::new("/usr/sbin/lsof");
    command
        .args(["-nP", "-w", "-a", "-c", "codex", "-Fa", "--"])
        .arg(path)
        .kill_on_drop(true);
    let Ok(Ok(result)) = tokio::time::timeout(Duration::from_secs(1), command.output()).await
    else {
        return false;
    };
    result.status.success()
        && result
            .stdout
            .split(|&byte| byte == b'\n')
            .any(|line| matches!(line, b"aw" | b"au"))
}

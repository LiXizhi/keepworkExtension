//! A short-lived, read-only RC003 subscription. No physical connection, voice
//! text, raw key report, or motion write enters the Web classroom.
use super::{membership, AppHandle, Instant, BUSY, EXPIRED};
use crate::remote_voice::buttons::directions::{DirectionReader, Directions};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::sync::{broadcast, Mutex};
use uuid::Uuid;

const HEARTBEAT: Duration = Duration::from_millis(150);
const IDLE: Duration = Duration::from_secs(1);
static ACTIVE: Mutex<Option<Subscription>> = Mutex::const_new(None);

struct Subscription {
    origin: String,
    id: String,
    updated: Instant,
    reader: DirectionReader,
    edges: broadcast::Receiver<(Instant, Directions)>,
    state: Directions,
}

fn action(previous: &Directions, next: &Directions) -> Option<&'static str> {
    if next.keys == ["ok"] && previous.keys.is_empty() {
        // Same order as bumi-workspace.ts. Do not expose custom device actions.
        Some(match previous.menu_index() {
            Some(0) => "dance",
            Some(1) => "wave",
            Some(2) => "handshake",
            Some(3) => "cheer",
            _ => "stop",
        })
    } else if next.keys == ["menu"] || next.keys == ["back"] {
        Some("stop")
    } else {
        None
    }
}

impl Subscription {
    async fn sample(&mut self) -> Result<Value, &'static str> {
        // Short taps have two distinct edges. Also wake for the deferred turn
        // and end of a double-press strafe, even if no further HID report arrives.
        let now = Instant::now();
        let wait = self
            .state
            .next_motion_deadline(now)
            .map_or(HEARTBEAT, |at| (at - now).min(HEARTBEAT));
        let mut event = None;
        if let Ok(edge) = tokio::time::timeout(wait, self.edges.recv()).await {
            let (at, next) = edge.map_err(|_| EXPIRED)?;
            if at.elapsed() > Duration::from_millis(350) {
                return Err(EXPIRED);
            }
            event = action(&self.state, &next);
            self.state = next;
        }
        self.reader.state().map_err(|_| "unavailable")?;
        self.updated = Instant::now();
        Ok(json!({"status":"remote", "session":self.id,
            "motion":self.state.motion_at(self.updated),
            "menu":self.state.menu_index(), "action":event}))
    }
}

pub(super) async fn poll(
    app: &AppHandle,
    origin: String,
    session: Option<String>,
) -> Result<Value, &'static str> {
    if !super::wifi_classroom(&origin) {
        return Err("denied");
    }
    let mut active = ACTIVE.lock().await;
    if let Some(id) = session {
        let sub = active
            .as_mut()
            .filter(|s| s.origin == origin && s.id == id && s.updated.elapsed() < IDLE)
            .ok_or(EXPIRED)?;
        let result = sub.sample().await;
        if result.is_err() {
            *active = None;
        }
        return result;
    }
    membership::require(app).map_err(|_| "membership")?;
    if active
        .as_ref()
        .is_some_and(|s| s.origin != origin && s.updated.elapsed() < IDLE)
    {
        return Err(BUSY);
    }
    let (reader, edges, state) = DirectionReader::observe()?;
    let id = Uuid::new_v4().to_string();
    *active = Some(Subscription {
        origin,
        id: id.clone(),
        updated: Instant::now(),
        reader,
        edges,
        state,
    });
    let expiry = id.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(IDLE).await;
            let mut slot = ACTIVE.lock().await;
            let Some(current) = slot.as_ref().filter(|s| s.id == expiry) else {
                break;
            };
            if current.updated.elapsed() >= IDLE {
                *slot = None;
                break;
            }
        }
    });
    Ok(json!({"status":"remote","session":id}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote_voice::buttons::directions::Motion;

    #[test]
    fn remote_gestures_and_stop_are_single_edges() {
        let mut state = Directions::for_capture(false, true, true, false);
        let now = Instant::now();
        let mut press = |key: &str| {
            let prev = state.clone();
            let keys = if key.is_empty() {
                vec![]
            } else {
                vec![key.to_owned()]
            };
            state.update_at(&keys, now);
            (state.motion_at(now), action(&prev, &state))
        };
        assert_eq!(press("up"), (Some(Motion::Forward), None));
        assert_eq!(press(""), (None, None));
        assert_eq!(press("ok"), (None, Some("stop")));
        assert_eq!(press("ok"), (None, None));
        press("");
        for (index, name) in ["dance", "wave", "handshake", "cheer"].iter().enumerate() {
            assert_eq!(press("menu"), (None, Some("stop")));
            press("");
            for _ in 0..index {
                assert_eq!(press("down"), (None, None));
                press("");
            }
            assert_eq!(press("ok"), (None, Some(*name)));
            press("");
        }
    }
}

//! The trusted desktop publishes speech *phases*, never vectors or durations.
//! One worker follows one physical link. Manual input revokes the whole turn.
use super::{
    classroom, remote_input, AppCore, ClassroomAction as Action, Command, Control, Request, LABEL,
};
use crate::remote_voice::buttons::directions::{active_bumi_connection, BumiConnection, BumiLink};
use serde_json::Value;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::{
    sync::watch,
    time::{sleep, Instant},
};

#[derive(Default, PartialEq, Debug)]
struct Speech {
    context: String,
    owner: String,
    user: bool,
    active: bool,
    listening: bool,
    paused: bool,
    dictating: bool,
}

fn speech(s: &Value) -> Speech {
    if s["ready"] != true {
        return Speech::default();
    }
    let mut event = Speech {
        context: s["context"].as_str().unwrap_or_default().to_owned(),
        ..Default::default()
    };
    let remote = &s["remoteDialogue"];
    let phase = remote["state"]
        .as_str()
        .or(s["phoneState"].as_str())
        .or_else(|| {
            (s["voice"]["active"] == true)
                .then(|| s["voice"]["state"].as_str())
                .flatten()
        });
    if let Some(phase) = phase {
        event.owner = format!("call:{}", remote["id"].as_str().unwrap_or_default());
        event.user = remote["caption"]["role"] == "user" || s["phoneCaption"]["role"] == "user";
        event.listening = matches!(phase, "starting" | "listening");
        event.paused = phase == "paused";
        event.active = matches!(phase, "thinking" | "speaking" | "starting")
            || (event.user && phase == "listening");
    } else if s["dictating"] == true {
        event.owner = "dictation".into();
        event.dictating = true;
        event.active = true;
    } else if let Some(id) = s["petSpeech"]["requestId"].as_str().filter(|_| {
        matches!(
            s["petSpeech"]["state"].as_str(),
            Some("waiting" | "speaking" | "paused")
        )
    }) {
        event.owner = format!("pet:{id}");
        event.paused = s["petSpeech"]["state"] == "paused";
        event.active = !event.paused;
    } else if let Some(id) = s["remoteNarrationToken"].as_str() {
        event.owner = format!("read:{id}");
        event.paused = s["remoteNarrationPaused"] == true;
        event.active = !event.paused;
    }
    event
}

#[derive(Default, Clone, Copy, PartialEq, Debug)]
struct Run {
    turn: u64,
    level: u8,
    active: bool,
    manual: bool,
    brief: bool,
    paused: bool,
    cancellation: u64,
    #[cfg(windows)]
    manual_revision: u64,
}

#[derive(Default)]
struct Turn {
    speech: Speech,
    audio: Option<watch::Receiver<()>>,
    run: Run,
    // A released microphone can be followed by a delayed ASR / reply.
    dictation_until: Option<Instant>,
    last_box_end: Option<Instant>,
    press: Option<u64>,
    answered: bool,
}

impl Turn {
    fn next(&mut self) {
        self.run.turn = self.run.turn.wrapping_add(1);
        self.run.manual = false;
        self.answered = false;
        self.dictation_until = None;
    }

    fn observe(&mut self, next: Speech, now: Instant) {
        let old = &self.speech;
        if *old == next {
            return;
        }
        if old.dictating && !next.dictating {
            self.dictation_until = Some(now + Duration::from_secs(15));
        }
        let following_dictation = !next.dictating && self.dictation_until.is_some_and(|t| t > now);
        let new_input = self.answered && next.listening && next.user && !old.user;
        let new_answer = self.answered && old.listening && !next.listening && next.active;
        if next.context != old.context
            || next.dictating
            || (!following_dictation
                && (new_input
                    || new_answer
                    || (!next.owner.is_empty() && old.owner != next.owner && self.audio.is_none())))
        {
            self.next();
        }
        if next.active {
            self.dictation_until = None;
            if !next.listening && !next.dictating {
                self.answered = true;
                self.press = None;
            }
        }
        self.speech = next;
    }

    fn state(&self, level: u8) -> Run {
        let active = if self.press.is_some() {
            true
        } else if self.speech.owner.is_empty() {
            self.audio.is_some()
        } else {
            self.speech.active && !self.speech.paused
        };
        Run {
            active: active && !self.run.manual && level != 0,
            level,
            paused: self.speech.paused,
            #[cfg(windows)]
            manual_revision: crate::remote_voice::teacher_keys::manual_revision(),
            brief: self.press.is_some() || self.speech.listening || self.speech.dictating,
            ..self.run
        }
    }
}

pub(super) struct Session {
    turn: Mutex<Turn>,
    changes: watch::Sender<Run>,
    level: Mutex<Option<u8>>,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            turn: Mutex::default(),
            changes: watch::channel(Run::default()).0,
            level: Mutex::new(None),
        }
    }
}

fn path(app: &AppHandle) -> PathBuf {
    app.state::<Arc<AppCore>>()
        .settings_path
        .with_file_name("bumi-conversation-motion.json")
}

fn load(path: &std::path::Path) -> u8 {
    match std::fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 50,
        Ok(data) => serde_json::from_slice::<u8>(&data)
            .ok()
            .filter(|n| *n <= 100)
            .unwrap_or(0),
        _ => 0,
    }
}

impl Session {
    pub(super) fn level(&self, app: &AppHandle) -> u8 {
        *self
            .level
            .lock()
            .unwrap()
            .get_or_insert_with(|| load(&path(app)))
    }

    pub(super) fn configure(&self, app: &AppHandle, level: u8) -> Result<u8, String> {
        if level > 100 {
            return Err("对话动作范围为 0 到 100。".into());
        }
        if level == 0 {
            self.interrupt();
        }
        let mut value = self.level.lock().unwrap();
        let saved = crate::files::atomic_json_write(&path(app), &level);
        if saved.is_ok() || level == 0 {
            *value = Some(level);
        }
        drop(value);
        self.update(|_| {});
        saved.map(|_| level)
    }

    fn update(&self, change: impl FnOnce(&mut Turn)) -> bool {
        let mut turn = self.turn.lock().unwrap();
        change(&mut turn);
        let next = turn.state(self.level.lock().unwrap().unwrap_or(0));
        let mut active = false;
        self.changes.send_if_modified(|old| {
            active = old.active;
            let changed = *old != next;
            *old = next;
            changed
        });
        active
    }

    fn recording(&self, press: u64, started: bool) {
        self.update(|t| {
            if started && t.press != Some(press) {
                t.next();
                t.press = Some(press);
                t.dictation_until = Some(Instant::now() + Duration::from_secs(15));
            } else if !started && t.press == Some(press) {
                t.press = None;
                t.dictation_until = Some(Instant::now() + Duration::from_secs(15));
            }
        });
    }

    pub(super) fn interrupt(&self) -> bool {
        self.update(|t| {
            t.run.cancellation = t.run.cancellation.wrapping_add(1);
            if t.press.is_some()
                || t.speech.active
                || t.speech.paused
                || t.speech.listening
                || t.audio.is_some()
                || t.dictation_until
                    .is_some_and(|until| until > Instant::now())
            {
                t.run.manual = true;
            }
        })
    }

    pub(super) fn invalidate(&self) {
        self.update(|t| *t = Turn::default());
    }

    pub(super) fn permits_legacy(&self) -> bool {
        let run = *self.changes.borrow();
        run.level == 100 && !run.manual
    }
}

pub(in crate::app) fn recording_phase(
    core: &Control,
    press: u64,
    phase: &crate::remote_voice::RecordingPhase,
) {
    use crate::remote_voice::RecordingPhase;
    match phase {
        RecordingPhase::Recording => core.conversation.recording(press, true),
        RecordingPhase::NoAudio | RecordingPhase::End => core.conversation.recording(press, false),
        _ => {}
    }
}

pub(in crate::app) fn observe(app: &AppHandle, snapshot: &Value) {
    let Some(core) = app.try_state::<Arc<Control>>() else {
        return;
    };
    let event = speech(snapshot);
    core.conversation
        .update(|t| t.observe(event, Instant::now()));
}

pub(super) fn box_started(core: &Arc<Control>, mut audio: watch::Receiver<()>) {
    let now = Instant::now();
    core.conversation.update(|t| {
        // Multiple PCM sentences can belong to a single answer.
        if t.speech.owner.is_empty()
            && t.audio.is_none()
            && t.last_box_end
                .is_none_or(|at| now.duration_since(at) > Duration::from_secs(4))
            && t.dictation_until.is_none_or(|at| now > at)
        {
            t.next();
        }
        t.audio = Some(audio.clone());
    });
    let core = core.clone();
    tauri::async_runtime::spawn(async move {
        let _ = audio.changed().await;
        core.conversation.update(|t| {
            if t.audio
                .as_ref()
                .is_some_and(|current| current.same_channel(&audio))
            {
                t.audio = None;
                t.last_box_end = Some(Instant::now());
            }
        });
    });
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Plan {
    Turn(bool),
    Step,
    Wave,
}

fn plan(level: u8, roll: u8, left: bool, stepped: bool) -> Plan {
    if level == 100 && roll < 10 {
        Plan::Wave
    } else if level >= 70 && !stepped && roll < 25 {
        Plan::Step
    } else {
        Plan::Turn(left)
    }
}

impl Plan {
    fn actions(self) -> (Action, Option<Action>) {
        match self {
            Self::Step => (Action::Forward, Some(Action::Backward)),
            Self::Turn(true) => (Action::Left, Some(Action::Right)),
            Self::Turn(false) => (Action::Right, Some(Action::Left)),
            Self::Wave => (Action::Wave, None),
        }
    }
}

// Finish an already-started pair on natural end of speech. A new turn,
// pause, stop, changed level, disconnect or manual takeover wins immediately.
fn can_finish(start: Run, current: Run) -> bool {
    start.active && start.level != 0 && start.turn == current.turn
        && current.cancellation == start.cancellation && start.level == current.level
        && !current.manual && !current.paused
}

async fn return_due(events: &watch::Receiver<Run>, start: Run) -> bool {
    let mut changes = events.clone();
    let deadline = Instant::now() + Duration::from_millis(600);
    loop {
        if !can_finish(start, *changes.borrow_and_update()) { return false; }
        tokio::select! {
            biased;
            result = changes.changed() => if result.is_err() { return false; },
            _ = tokio::time::sleep_until(deadline) => return true,
        }
    }
}

#[cfg(windows)]
pub(in crate::app) fn manual_override(app: &AppHandle) {
    app.state::<Arc<Control>>().conversation.interrupt();
}

// An accepted "explain" selection is a single-use greeting, never a
// renderer-supplied motor command. Do not queue it behind other activity.
#[cfg(windows)]
pub(in crate::app) fn lesson_greeting(app: &AppHandle, ticket: u64) {
    use crate::remote_voice::{buttons::directions, teacher_keys};
    let Some(link) = directions::live_bumi_link() else { return };
    let core = app.state::<Arc<Control>>().inner().clone();
    let events = core.conversation.changes.subscribe();
    let state = *events.borrow();
    if !teacher_keys::Shortcut::greeting(ticket) || state.level == 0 || state.manual
        || state.paused || state.brief || !teacher_keys::stop_ready() { return; }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        perform(&app, &core, &link, &events, state, Action::Wave).await;
    });
}

fn interval(level: u8, jitter: u8) -> Duration {
    Duration::from_millis(15_000 - 100 * u64::from(level) + u64::from(jitter) * 12)
}

fn report(app: &AppHandle, link: &BumiLink, kind: &str) {
    if link.is_live() {
        let _ = app.emit_to(
            LABEL,
            "bumi:conversation-motion",
            serde_json::json!({"connectionId":link.id,"kind":kind}),
        );
    }
}

pub(super) fn connected(app: &AppHandle, link: BumiLink) {
    let core = app.state::<Arc<Control>>().inner().clone();
    core.conversation.level(app);
    // A reconnect never inherits an unfinished answer or a queued return step.
    core.conversation.interrupt();
    let events = core.conversation.changes.subscribe();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        run(&app, core, link, events).await;
    });
}

async fn run(
    app: &AppHandle,
    core: Arc<Control>,
    link: BumiLink,
    mut events: watch::Receiver<Run>,
) {
    let mut disconnect = link.disconnected.clone();
    let mut closed = link.window.clone();
    let mut turn = None;
    let mut stepped = false;
    let mut previous = None;
    let mut earliest = Instant::now();
    while link.is_live() {
        tokio::select! {
            biased;
            _ = disconnect.changed() => break,
            _ = closed.changed() => break,
            _ = events.changed() => {}
        }
        let state = *events.borrow_and_update();
        if !state.active {
            report(app, &link, if state.manual { "manual" } else { "idle" });
            continue;
        }
        if turn != Some(state.turn) {
            turn = Some(state.turn);
            stepped = false;
        }
        report(app, &link, "active");
        let start = Instant::now();
        let mut due =
            earliest.max(start + Duration::from_millis(450 + (100 - state.level as u64) * 12));
        // No indefinite motion on a lost renderer or a stale "listening" state.
        while !events.has_changed().unwrap_or(true) && link.is_live() {
            let mut changed = events.clone();
            tokio::select! {
                biased;
                _ = disconnect.changed() => return,
                _ = closed.changed() => return,
                _ = changed.changed() => break,
                _ = tokio::time::sleep_until(due) => {}
            }
            if start.elapsed() > Duration::from_secs(120) {
                break;
            }
            let random = *uuid::Uuid::new_v4().as_bytes();
            let left = previous.map_or(random[0] & 1 == 0, |last: bool| !last);
            // Keep initial listening cues in place, before a request is understood.
            let choice = if state.brief {
                Plan::Turn(left)
            } else {
                plan(state.level, random[1] % 100, left, stepped)
            };
            match choice {
                Plan::Step => stepped = true,
                Plan::Turn(side) => previous = Some(side),
                Plan::Wave => {}
            }
            let (first, back) = choice.actions();
            earliest = Instant::now() + Duration::from_secs(4);
            if !perform(app, &core, &link, &events, state, first).await {
                break;
            }
            if let Some(back) = back {
                if !return_due(&events, state).await || !perform(app, &core, &link, &events, state, back).await {
                    break;
                }
            }
            if state.brief {
                break;
            }
            due = Instant::now() + interval(state.level, random[2]);
        }
    }
}

fn allowed(
    app: &AppHandle,
    core: &Control,
    link: &BumiLink,
    events: &watch::Receiver<Run>,
    start: Run,
    paired: bool,
) -> bool {
    #[cfg(windows)]
    if !crate::remote_voice::teacher_keys::stop_ready()
        || crate::remote_voice::teacher_keys::menu_open()
        || start.manual_revision != crate::remote_voice::teacher_keys::manual_revision() {
        return false;
    }
    link.is_live()
        && matches!(active_bumi_connection(), Some(BumiConnection::Bluetooth(current)) if current.id == link.id)
        && (if paired { can_finish(start, *events.borrow()) } else { !events.has_changed().unwrap_or(true) })
        && super::super::membership::require(app).is_ok()
        && !classroom::active(core)
        && !super::pet_route::pending(core)
        && remote_input::conversation_idle(core)
}

async fn perform(
    app: &AppHandle,
    core: &Control,
    link: &BumiLink,
    events: &watch::Receiver<Run>,
    start: Run,
    action: Action,
) -> bool {
    let paired = !matches!(action, Action::Wave);
    let mut bluetooth = if paired {
        // A short battery/status read between the two halves must not
        // silently discard the return. Revalidate ownership after waiting.
        let Ok(lock) = tokio::time::timeout(Duration::from_millis(300), core.bluetooth.lock()).await
            else { return false };
        lock
    } else {
        let Ok(lock) = core.bluetooth.try_lock() else { return false };
        lock
    };
    let s = bluetooth.snapshot();
    if !bluetooth.owned_by(&link.window)
        || s.connection_id.as_deref() != Some(&link.id)
        || s.gait_confirmed != Some(true)
        || s.locomotion_mode.is_none()
        || s.moving
        || s.teach_recording
        || !allowed(app, core, link, events, start, paired)
    {
        return false;
    }
    let verify = || {
        allowed(app, core, link, events, start, paired)
            .then_some(())
            .ok_or_else(|| "对话动作已取消。".to_string())
    };
    if matches!(action, Action::Wave) {
        let result = bluetooth
            .request(
                app,
                Request::Send {
                    command: Command::Wave,
                    connection_id: Some(link.id.clone()),
                    remote_capture_id: None,
                    voice_id: None,
                },
                link.window.clone(),
                link.window.clone(),
                None,
                verify,
            )
            .await;
        // A firmware gesture invalidates the previous gait, even on uncertain writes.
        if result.is_ok() || bluetooth.snapshot().gait_confirmed != Some(true) {
            report(app, link, "wave");
            #[cfg(windows)]
            if result.is_ok() {
                let revision = crate::remote_voice::teacher_keys::stop_revision();
                super::teacher::refresh_after_gesture(app, link, revision, bluetooth.mark_gesture(), 450);
            }
        }
        return false;
    }
    let mut cancel = events.clone();
    let guard = async {
        loop {
            tokio::select! {
                result = cancel.changed() => if result.is_err() || verify().is_err() { break; },
                _ = sleep(Duration::from_millis(35)) => if verify().is_err() { break; }
            }
        }
    };
    let result =
        classroom::conversation_pulse(&mut bluetooth, app, link, action, verify, guard).await;
    if result.is_err() && bluetooth.snapshot().moving {
        report(app, link, "failed");
    }
    result.is_ok() && verify().is_ok()
}

#[cfg(test)]
mod tests;

//! Opening the menu requests a stop. A fresh confirmation can select one
//! action. Outside the menu OK always cancels outstanding work and stops.
use super::bluetooth::{GesturePoll, GESTURE_START_WINDOW};
use super::{classroom, pet_route, remote_input, Command, Control, Request, LABEL};
use crate::remote_voice::teacher_keys::{MenuAction, Shortcut};
use crate::remote_voice::{buttons::directions::BumiLink, teacher_keys};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

const MENU_RETRY_DELAY: Duration = Duration::from_secs(1);

pub(in crate::app) fn teacher_gait(app: &AppHandle) -> Option<(Option<i8>, bool, bool)> {
    let control = app.state::<Arc<Control>>();
    let bluetooth = control.bluetooth.try_lock().ok()?;
    let twin = control.twin.lock().unwrap();
    let latest = twin.as_ref().filter(|source| source.link.is_live())
        .and_then(|source| source.readings.borrow().status());
    Some(bluetooth.teacher_gait(latest))
}

fn report(app: &AppHandle, link: &BumiLink, revision: u64, kind: &str, note: &str) {
    if !link.is_live() || teacher_keys::stop_revision() != revision {
        return;
    }
    let _ = app.emit_to(
        LABEL,
        "bumi:teacher-control",
        serde_json::json!({
            "connectionId": link.id,
            "revision": revision,
            "kind": kind,
            "note": note,
        }),
    );
}

pub(super) fn refresh_after_gesture(
    app: &AppHandle, link: &BumiLink, revision: u64, gesture: Option<std::time::Instant>, first_read_ms: u64,
) {
    let Some(stamp) = gesture else { return };
    let link = link.clone();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let core = app.state::<Arc<Control>>();
        // Read frequently during the usual transition, then back off for long actions.
        for delay in [first_read_ms, 180, 180, 200, 200, 250, 250, 300, 350, 500, 750, 1000, 1500, 2000, 3000] {
            tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            if !link.is_live() || teacher_keys::stop_revision() != revision
                || super::super::membership::require(&app).is_err() { return; }
            let mut bluetooth = core.bluetooth.lock().await;
            let result = bluetooth.refresh_gesture(&link, stamp, revision, Some(&app)).await;
            if matches!(result, GesturePoll::Superseded) { return; }
            #[cfg(debug_assertions)]
            if matches!(result, GesturePoll::Status(_)) {
                let (status, confirmed, _) = bluetooth.teacher_gait(None);
                eprintln!("[bumi] gait +{}ms status={status:?} confirmed={confirmed}", stamp.elapsed().as_millis());
            }
            if bluetooth.pending_gesture().is_none() { break; }
        }
        report(&app, &link, revision, "gait", "");
    });
}

#[derive(Default)]
pub(super) struct MenuObservation {
    pub(super) status: Option<i8>,
    recovered: bool,
}

impl MenuObservation {
    pub(super) fn matches(&self, command: &Command) -> bool {
        self.status.is_some_and(|code| command.matches_gesture_status(code))
    }
}

fn reported_since(core: &Control, link: &BumiLink, stamp: Instant) -> Option<i8> {
    let twin = core.twin.lock().unwrap();
    let source = twin.as_ref().filter(|s| s.link.id == link.id && s.link.is_live())?;
    let code = source.readings.borrow().non_ready_since(stamp);
    code
}

// Capture the reply and the pending gesture together under the transport
// lock. A later battery query must not discard an already observed start.
async fn observe_menu_start(
    core: &Control, app: Option<&AppHandle>, link: &BumiLink, stamp: Instant,
    revision: u64, current: impl Fn() -> bool, window: Duration,
) -> MenuObservation {
    let mut last = MenuObservation::default();
    let observation = async {
        for delay in [120, 180, 200, 250, 340] {
            tokio::time::sleep(Duration::from_millis(delay)).await;
            if !current() { break; }
            let mut radio = core.bluetooth.lock().await;
            if !current() { break; }
            if radio.pending_gesture() == Some(stamp) {
                if let Some(code) = reported_since(core, link, stamp) {
                    last.status = Some(code);
                    break;
                }
            }
            match radio.refresh_gesture(link, stamp, revision, app).await {
                GesturePoll::Superseded => {
                    last.recovered = radio.pending_gesture().is_none();
                    break;
                }
                GesturePoll::NoReply => continue,
                GesturePoll::Status(status) => {
                    last.status = Some(status);
                    last.recovered = radio.pending_gesture().is_none();
                    #[cfg(debug_assertions)]
                    eprintln!("[bumi] menu +{}ms status={status}", stamp.elapsed().as_millis());
                    if !matches!(status, 1..=3) || last.recovered { break; }
                }
            }
        }
    };
    let _ = tokio::time::timeout_at((stamp + window).into(), observation).await;
    last
}

// The first successful write starts the one-second confirmation window.
// Never retry a failed write, a different selection, or an unverified pose.
pub(super) async fn confirm_menu_action(
    core: &Control, app: Option<&AppHandle>, link: &BumiLink, stamp: Instant,
    revision: u64, command: &Command, verify: impl Fn() -> Result<(), String>,
) -> Result<(Instant, MenuObservation), String> {
    let current = || verify().is_ok();
    // Leave the existing gait recovery window intact. After it elapses,
    // wait for late notifications without issuing another gait query until
    // we can decide on the retry under the transport lock.
    let mut first = observe_menu_start(core, app, link, stamp, revision, current, GESTURE_START_WINDOW).await;
    if first.recovered || !matches!(first.status, None | Some(1..=3)) {
        return Ok((stamp, first));
    }
    verify()?;
    tokio::time::sleep_until((stamp + MENU_RETRY_DELAY).into()).await;
    verify()?;
    let retry = {
        let mut radio = tokio::time::timeout(Duration::from_millis(750), core.bluetooth.lock())
            .await.map_err(|_| "小布米正在处理其他指令，已取消重试。")?;
        verify()?;
        if radio.pending_gesture() != Some(stamp) {
            first.recovered = radio.pending_gesture().is_none();
            return Ok((stamp, first));
        }
        if let Some(code) = reported_since(core, link, stamp) {
            first.status = Some(code);
            return Ok((stamp, first));
        }
        // Hold the same lock through the last query and write. A fresh 2/3
        // can clear pending_gesture here, but no other action can take over.
        let poll = radio.refresh_gesture(link, stamp, revision, app).await;
        first.recovered = radio.pending_gesture().is_none();
        match poll {
            GesturePoll::Status(code) => first.status = Some(code),
            GesturePoll::NoReply => first.status = None,
            GesturePoll::Superseded => return Ok((stamp, first)),
        }
        if matches!(first.status, Some(1..=3)) {
            radio.wait_menu_tick(&verify).await?;
        }
        if let Some(code) = reported_since(core, link, stamp) {
            first.status = Some(code);
        }
        if !matches!(first.status, Some(1..=3)) {
            return Ok((stamp, first));
        }
        radio.write_menu_gesture(app, link, command.clone(), &verify).await?
    };
    if let Some(app) = app {
        report(app, link, revision, "action", "首次未确认动作，已重试一次。");
    }
    let observed = observe_menu_start(core, app, link, retry, revision, current, Duration::from_millis(1400)).await;
    Ok((retry, observed))
}

fn posture(action: &MenuAction) -> Option<(Command, &str)> {
    Some(match action {
        MenuAction::Lesson(_) => return None,
        MenuAction::Wave => (Command::Wave, "挥手"),
        MenuAction::Handshake => (Command::Handshake, "握手"),
        MenuAction::Cheer => (Command::Cheer, "欢呼"),
        MenuAction::Dance => (Command::Dance, "跳舞"),
        MenuAction::Teach(item) => (Command::PlayTeach { id: item.id }, &item.name),
    })
}

fn verify_action(core: &Control, choice: &Shortcut, link: &BumiLink, revision: u64) -> Result<(), String> {
    if !choice.current() || !link.is_live() || teacher_keys::stop_revision() != revision {
        return Err("已取消本次动作。".into());
    }
    if !teacher_keys::stop_ready() {
        return Err("停步尚未确认，请确认小布米已停稳。".into());
    }
    if classroom::active(core) || pet_route::pending(core) || !remote_input::conversation_idle(core) {
        return Err("请先松开方向键并结束当前控制任务。".into());
    }
    Ok(())
}

// The control panel also invalidates the previous gait after a successful write.
pub(super) fn console_gesture(request: &Request) -> Option<(BumiLink, u64)> {
    let Request::Send { command, .. } = request else { return None };
    let delay = match command {
        Command::Wave => 350,
        Command::Dance | Command::Cheer | Command::Handshake | Command::PlayTeach { .. } => 450,
        _ => return None,
    };
    crate::remote_voice::buttons::directions::live_bumi_link().map(|link| (link, delay))
}

pub(in crate::app) async fn teacher_action(
    app: &AppHandle, choice: &Shortcut,
) -> Result<String, String> {
    let (command, name) = posture(&choice.action).ok_or("未识别的机器人动作。")?;
    let link = crate::remote_voice::buttons::directions::live_bumi_link().ok_or("小布米已断开。")?;
    let core = app.state::<Arc<Control>>();
    let revision = teacher_keys::stop_revision();
    let verify = || -> Result<(), String> {
        verify_action(&core, choice, &link, revision)?;
        super::super::membership::require(app)?;
        if let MenuAction::Teach(item) = &choice.action {
            if !link.teach_actions.borrow().contains(item) {
                return Err("动作库已更新，请重新选择。".into());
            }
        }
        Ok(())
    };
    // A quick confirmation can beat the stop write or the last key-up sample.
    // Only the original, still current selection may wait for these to drain.
    let deadline = Instant::now() + Duration::from_millis(700);
    while (!teacher_keys::stop_ready() || !remote_input::conversation_idle(&core))
        && choice.current() && link.is_live() && Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    verify()?;
    core.conversation.interrupt();
    let sound = command.action_sound();
    let stamp = core.menu_posture(Some(app), &link, command.clone(), verify).await?;
    report(app, &link, revision, "action", &format!("已发送「{name}」，正在检查动作状态。"));
    let current = || choice.current() && link.is_live() && super::super::membership::require(app).is_ok();
    let (last, observed) = match confirm_menu_action(&core, Some(app), &link, stamp, revision, &command, verify).await {
        Ok(result) => result,
        Err(error) => {
            refresh_after_gesture(app, &link, revision, Some(stamp), 350);
            return Err(error);
        }
    };
    if !link.is_live() || teacher_keys::stop_revision() != revision {
        return Err("本次动作已中断。".into());
    }
    if !observed.recovered {
        refresh_after_gesture(app, &link, revision, Some(last), 350);
    }
    let attempt = if last == stamp { "已发送" } else { "已重试一次" };
    let note = match observed.status {
        Some(code) if observed.matches(&command) && current() => {
            if let Some(clip) = sound { clip.request(app, &core); }
            format!("{attempt}，小布米已回报「{name}」状态（{code}）。")
        }
        Some(code) => format!("「{name}」{attempt}，未确认动作开始（状态 {code}）。请现场核对。"),
        None if last == stamp => format!("「{name}」已发送，复查时未收到状态，已取消重试。请现场核对。"),
        None => format!("「{name}」已重试一次，未收到动作状态，请现场核对。"),
    };
    if current() { report(app, &link, revision, "feedback", &note); }
    if observed.recovered { report(app, &link, revision, "gait", ""); }
    Ok(note)
}

pub(in crate::app) async fn teacher_stop(app: &AppHandle, link: BumiLink, revision: u64) {
    let core = app.state::<Arc<Control>>();
    if !link.is_live() || teacher_keys::stop_revision() != revision {
        teacher_keys::stop_completed(revision, false);
        return;
    }
    // Invalidate owners *before* waiting for the serialized write. A queued
    // step or late ASR result must not restart a previously stopped task.
    core.conversation.interrupt();
    let capture = core.remote.lock().unwrap().interrupt_teacher(&link);
    if let Some(capture) = capture {
        core.guide.lock().unwrap().interrupt(capture);
    }
    core.chat
        .lock()
        .unwrap()
        .cancel_unclaimed_movement(&link.id);
    classroom::interrupt_pet_step(&core);
    classroom::end_window(&core, &link.window);
    let mut bluetooth = core.bluetooth.lock().await;
    if teacher_keys::stop_revision() != revision {
        return;
    }
    let written = matches!(
        bluetooth.stop_for_menu(&link.window, &link, app).await,
        Ok(true)
    ) && link.is_live();
    let gesture = bluetooth.pending_gesture();
    drop(bluetooth);
    teacher_keys::stop_completed(revision, written);
    // The grant was revoked above. The WebView notification may block, so
    // defer it until the stop has gone out over the physical transport.
    report(app, &link, revision, "stop", "正在停止机器人…");
    pet_route::stop_connection(app, &core, &link.id, "已取消小布米导航。");
    if written {
        refresh_after_gesture(app, &link, revision, gesture, 0);
        report(
            app,
            &link,
            revision,
            "written",
            "停止指令已写入，请确认机器人已停稳。",
        );
    } else {
        report(
            app,
            &link,
            revision,
            "failed",
            "停止未获确认，请立即现场核对。",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_audio_needs_the_selected_gesture_not_an_idle_or_different_mode() {
        for (action, modes) in [
            (Command::Wave, &[8][..]), (Command::Handshake, &[9][..]),
            (Command::Cheer, &[10][..]), (Command::Dance, &[5, 31, 32][..]),
            (Command::PlayTeach { id: 8 }, &[23][..]),
        ] {
            for code in -1..=40 {
                assert_eq!(action.matches_gesture_status(code), modes.contains(&code));
            }
        }
    }

    #[test]
    fn classroom_prompts_never_map_to_movement_and_gestures_use_the_selected_command() {
        assert!(posture(&MenuAction::Lesson(0)).is_none());
        assert!(posture(&MenuAction::Lesson(1)).is_none());
        assert!(matches!(posture(&MenuAction::Wave), Some((Command::Wave, "挥手"))));
        assert!(matches!(posture(&MenuAction::Handshake), Some((Command::Handshake, "握手"))));
        assert!(matches!(posture(&MenuAction::Cheer), Some((Command::Cheer, "欢呼"))));
        assert!(matches!(posture(&MenuAction::Dance), Some((Command::Dance, "跳舞"))));
        let custom = MenuAction::Teach(super::super::TeachAction {
            id: 17, name: "示范".into(), duration: None, time: None,
        });
        assert!(matches!(posture(&custom), Some((Command::PlayTeach { id: 17 }, "示范"))));
    }
}

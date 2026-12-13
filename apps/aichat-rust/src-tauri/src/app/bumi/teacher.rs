//! Opening the menu requests a stop. A fresh confirmation can select one
//! action. Outside the menu OK always cancels outstanding work and stops.
use super::{classroom, pet_route, remote_input, Command, Control, Request, LABEL};
use crate::remote_voice::teacher_keys::{MenuAction, Shortcut};
use crate::remote_voice::{buttons::directions::BumiLink, teacher_keys};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use tauri::{AppHandle, Emitter, Manager};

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
            let done = bluetooth.refresh_gesture(&link, stamp, revision).await;
            #[cfg(debug_assertions)]
            if done.is_some() {
                let (status, confirmed, _) = bluetooth.teacher_gait(None);
                eprintln!("[bumi] gait +{}ms status={status:?} confirmed={confirmed}", stamp.elapsed().as_millis());
            }
            drop(bluetooth);
            match done {
                None => return,
                Some(true) => break,
                Some(false) => continue,
            }
        }
        report(&app, &link, revision, "gait", "");
    });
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

// A menu confirmation may authorize exactly one action-library write on its
// original connection. The WebView releases the automatic capture first.
pub(super) struct MenuWave {
    choice: Shortcut,
    pub(super) link: BumiLink,
    revision: u64,
    expires: Instant,
    pub(super) done: oneshot::Sender<Result<(), String>>,
}

impl MenuWave {
    pub(super) fn verify(&self, core: &Control) -> Result<(), String> {
        if Instant::now() >= self.expires || self.done.is_closed() {
            return Err("本次挥手已过期。".into());
        }
        verify_action(core, &self.choice, &self.link, self.revision)
    }
}

fn wave_target(request: &Request) -> Option<&str> {
    match request {
        Request::Send { command: Command::Wave, connection_id: Some(id), remote_capture_id: None, voice_id: None } => Some(id),
        _ => None,
    }
}

pub(super) fn claim_wave(core: &Control, ticket: u64, request: &Request) -> Result<MenuWave, String> {
    let wave = core.menu_wave.lock().unwrap().take_if(|wave| {
        wave.choice.ticket == ticket && wave_target(request) == Some(wave.link.id.as_str())
    }).ok_or("本次挥手已取消。")?;
    wave.verify(core)?;
    Ok(wave)
}

async fn console_wave(app: &AppHandle, core: &Control, link: BumiLink, choice: &Shortcut, revision: u64) -> Result<(), String> {
    let (done, result) = oneshot::channel();
    let ticket = choice.ticket;
    let payload = serde_json::json!({
        "kind":"menu-wave", "ticket":ticket, "connectionId":link.id, "revision":revision, "note":""
    });
    *core.menu_wave.lock().unwrap() = Some(MenuWave {
        choice: choice.clone(), link, revision, expires: Instant::now() + Duration::from_secs(2), done,
    });
    let outcome = if app.emit_to(LABEL, "bumi:teacher-control", payload).is_err() {
        Err("无法联系小布米动作库。".to_owned())
    } else {
        match tokio::time::timeout(Duration::from_secs(3), result).await {
            Ok(Ok(write)) => write,
            Ok(Err(_)) => Err("挥手已中断，请检查小布米状态。".into()),
            Err(_) => Err("未收到动作库的挥手结果，请检查小布米状态。".into()),
        }
    };
    core.menu_wave.lock().unwrap().take_if(|wave| wave.choice.ticket == ticket);
    #[cfg(debug_assertions)]
    eprintln!("[bumi] menu wave #{ticket} written={}", outcome.is_ok());
    outcome
}

// Both the settings buttons and menu wave invalidate the previous gait.
// Refresh only after a successful write, without issuing any gait command.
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
    // The release edge and the native stop can finish a few samples after
    // confirmation. Never queue an action across a new input or stop.
    if matches!(command, Command::Wave) {
        let deadline = Instant::now() + Duration::from_millis(200);
        while (!teacher_keys::stop_ready() || !remote_input::conversation_idle(&core))
            && choice.current() && link.is_live() && Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }
    verify()?;
    core.conversation.interrupt();
    let mut bluetooth = tokio::time::timeout(std::time::Duration::from_millis(350), core.bluetooth.lock())
        .await.map_err(|_| "小布米正在处理其他指令，请稍后再试。")?;
    verify()?;
    if matches!(command, Command::Wave) {
        let remaining = bluetooth.wave_settle_remaining(&link)?;
        #[cfg(debug_assertions)]
        eprintln!("[bumi] menu wave #{} settling={}ms", choice.ticket, remaining.as_millis());
        if !remaining.is_zero() {
            drop(bluetooth);
            tokio::time::sleep(remaining).await;
            verify()?;
            bluetooth = tokio::time::timeout(Duration::from_millis(350), core.bluetooth.lock())
                .await.map_err(|_| "小布米正在处理其他指令，请稍后再试。")?;
            verify()?;
            if !bluetooth.wave_settle_remaining(&link)?.is_zero() {
                return Err("机器人刚刚移动，已取消本次挥手。".into());
            }
        }
        bluetooth.menu_posture(app, &link, None, &verify).await?;
        verify()?;
        // Releasing the remote also takes the transport lock. Never hold it
        // while waiting for the action library, and never retry on timeout.
        drop(bluetooth);
        console_wave(app, &core, link, choice, revision).await?;
        return Ok(format!("已发送「{name}」指令。"));
    }
    bluetooth.menu_posture(app, &link, Some(command), verify).await?;
    let gesture = bluetooth.mark_gesture();
    drop(bluetooth);
    let note = format!("已发送「{name}」指令。");
    report(app, &link, revision, "action", &note);
    refresh_after_gesture(app, &link, revision, gesture, 450);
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
    fn menu_wave_only_accepts_an_unscoped_wave_for_the_selected_connection() {
        let request = |value| serde_json::from_value::<Request>(value).unwrap();
        let mut body = serde_json::json!({"operation":"send","command":{"action":"wave"}});
        assert_eq!(wave_target(&request(body.clone())), None);
        body["connectionId"] = "robot".into();
        assert_eq!(wave_target(&request(body.clone())), Some("robot"));
        body["command"]["action"] = "cheer".into();
        assert_eq!(wave_target(&request(body.clone())), None);
        body["command"]["action"] = "wave".into();
        body["remoteCaptureId"] = 12.into();
        assert_eq!(wave_target(&request(body)), None);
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

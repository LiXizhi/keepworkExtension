//! Opening the menu requests a stop. A fresh confirmation can select one
//! action. Outside the menu OK always cancels outstanding work and stops.
use super::{classroom, pet_route, remote_input, Command, Control, LABEL};
use crate::remote_voice::teacher_keys::{MenuAction, Shortcut};
use crate::remote_voice::{buttons::directions::BumiLink, teacher_keys};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};

pub(in crate::app) fn teacher_gait(app: &AppHandle) -> Option<(Option<i8>, bool)> {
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
        for delay in [first_read_ms, 350, 500, 700, 1000, 1500, 2000, 3000, 4000] {
            tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            if !link.is_live() || teacher_keys::stop_revision() != revision
                || super::super::membership::require(&app).is_err() { return; }
            let mut bluetooth = core.bluetooth.lock().await;
            let done = bluetooth.refresh_gesture(&link, stamp, revision).await;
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

pub(in crate::app) async fn teacher_action(
    app: &AppHandle, choice: &Shortcut,
) -> Result<String, String> {
    let (command, name) = posture(&choice.action).ok_or("未识别的机器人动作。")?;
    let link = crate::remote_voice::buttons::directions::live_bumi_link().ok_or("小布米已断开。")?;
    let core = app.state::<Arc<Control>>();
    let revision = teacher_keys::stop_revision();
    let verify = || -> Result<(), String> {
        if !choice.current() || !link.is_live() || teacher_keys::stop_revision() != revision {
            return Err("已取消本次动作。".into());
        }
        super::super::membership::require(app)?;
        if !teacher_keys::stop_ready() {
            return Err("停步尚未确认，请确认小布米已停稳。".into());
        }
        if classroom::active(&core) || pet_route::pending(&core) || !remote_input::conversation_idle(&core) {
            return Err("请先松开方向键并结束当前控制任务。".into());
        }
        if let MenuAction::Teach(item) = &choice.action {
            if !link.teach_actions.borrow().contains(item) {
                return Err("动作库已更新，请重新选择。".into());
            }
        }
        Ok(())
    };
    verify()?;
    core.conversation.interrupt();
    let mut bluetooth = tokio::time::timeout(std::time::Duration::from_millis(350), core.bluetooth.lock())
        .await.map_err(|_| "小布米正在处理其他指令，请稍后再试。")?;
    verify()?;
    // Keep the routine gait probe out of the wave onset. Explicit OK
    // always supersedes this delay and sends STOP immediately.
    let first_read_ms = if matches!(command, Command::Wave) { 1800 } else { 450 };
    bluetooth.menu_posture(app, &link, command, verify).await?;
    let gesture = bluetooth.mark_gesture();
    drop(bluetooth);
    let note = format!("已发送「{name}」指令。");
    report(app, &link, revision, "action", &note);
    refresh_after_gesture(app, &link, revision, gesture, first_read_ms);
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

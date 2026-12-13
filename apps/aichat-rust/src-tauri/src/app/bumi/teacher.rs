//! A physical OK first stops the original connection. A *selected* menu
//! action is a distinct, single-use operation bound to that same press.
use super::{classroom, pet_route, Command, Control, LABEL};
use crate::remote_voice::{
    buttons::directions::{BumiLink, DirectionReader, Directions},
    teacher_keys,
};
use std::{sync::Arc, time::Duration};
use tauri::{AppHandle, Emitter, Manager};

pub(in crate::app) fn teacher_gait_ready(app: &AppHandle) -> Option<bool> {
    let control = app.state::<Arc<Control>>();
    let bluetooth = control.bluetooth.try_lock().ok()?;
    Some(bluetooth.teacher_gait_ready())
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
    report(app, &link, revision, "stop", "正在停止机器人…");
    let mut bluetooth = core.bluetooth.lock().await;
    if teacher_keys::stop_revision() != revision {
        return;
    }
    let written = matches!(
        bluetooth.stop_for_menu(&link.window, &link, app).await,
        Ok(true)
    ) && link.is_live();
    drop(bluetooth);
    teacher_keys::stop_completed(revision, written);
    // The grant was revoked above. The WebView notification may block, so
    // defer it until the stop has gone out over the physical transport.
    pet_route::stop_connection(app, &core, &link.id, "已取消小布米导航。");
    if written {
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

fn menu_command(state: &Directions) -> Option<Command> {
    Some(match state.menu_index()? {
        0 => Command::Dance,
        1 => Command::Wave,
        2 => Command::Handshake,
        3 => Command::Cheer,
        i => Command::PlayTeach {
            id: state.menu_teach_actions()?.get(i - 4)?.id,
        },
    })
}

fn same_press(state: &Directions, press: u64, stop: u64) -> bool {
    state.teacher_epoch == stop
        && ((state.revision == press && state.keys == ["ok"])
            || (state.revision == press + 1 && state.keys.is_empty()))
}

pub(super) fn confirm_selection(
    app: &AppHandle,
    link: &BumiLink,
    capture: u64,
    prior: &Directions,
    next: &Directions,
    reader: Arc<DirectionReader>,
) {
    let Some(command) = menu_command(prior) else {
        return;
    };
    // Navigation chords, repeats and a bare OK cannot initiate a posture.
    if !prior.keys.is_empty()
        || next.keys != ["ok"]
        || next.menu_index().is_some()
        || next.teacher_epoch <= prior.teacher_epoch
    {
        return;
    }
    let library = prior.menu_teach_actions().cloned();
    let press = next.revision;
    let revision = next.teacher_epoch;
    let app = app.clone();
    let link = link.clone();
    tauri::async_runtime::spawn(async move {
        let core = app.state::<Arc<Control>>();
        let current = || -> Result<(), String> {
            super::super::membership::require(&app)?;
            let owns = core.remote.lock().unwrap().teacher_owns(capture, &link);
            if !teacher_keys::drive_allowed()
                || teacher_keys::stop_revision() != revision
                || !link.is_live()
                || classroom::active(&core)
                || library
                    .as_ref()
                    .is_some_and(|actions| *actions != *link.teach_actions.borrow())
                || !owns
                || !same_press(&reader.state()?, press, revision)
            {
                return Err("按键或连接已改变，动作已取消。".into());
            }
            Ok(())
        };
        // Only the stop for this press can authorize this action. Never queue
        // an unconfirmed menu action for delivery after a reconnect.
        for _ in 0..50 {
            if current().is_err() {
                return;
            }
            if teacher_keys::stop_ready() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        if !teacher_keys::stop_ready() {
            report(
                &app,
                &link,
                revision,
                "cancelled",
                "未及时确认停步，本次未执行动作。",
            );
            return;
        }
        // Match the console handshake's settle interval. Do not hold the
        // transport lock during the wait. A second OK cancels this operation.
        tokio::time::sleep(Duration::from_millis(700)).await;
        if current().is_err() {
            return;
        }
        let Ok(mut bluetooth) = core.bluetooth.try_lock() else {
            report(
                &app,
                &link,
                revision,
                "cancelled",
                "机器人正忙，本次未执行动作。",
            );
            return;
        };
        let result = bluetooth
            .teacher_action(&app, &link, command, current)
            .await;
        drop(bluetooth);
        match result {
            Ok(()) => report(
                &app,
                &link,
                revision,
                "action",
                "动作指令已写入，请确认实际动作。",
            ),
            Err(reason) => report(&app, &link, revision, "cancelled", &reason),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn menu_requires_selection_and_one_live_press() {
        let mut state = Directions::for_capture(false, false, true, true);
        assert!(menu_command(&state).is_none());
        for key in ["menu", "", "down", ""] {
            let keys = if key.is_empty() {
                vec![]
            } else {
                vec![key.to_owned()]
            };
            state.update_at(&keys, Instant::now());
        }
        assert!(matches!(menu_command(&state), Some(Command::Wave)));
        state.teacher_epoch = 3;
        state.update_at(&["ok".into()], Instant::now());
        let press = state.revision;
        assert!(same_press(&state, press, 3));
        assert!(menu_command(&state).is_none());
        state.update_at(&[], Instant::now());
        assert!(same_press(&state, press, 3));
        assert!(!same_press(&state, press, 4));
        state.update_at(&["up".into()], Instant::now());
        state.update_at(&[], Instant::now());
        assert!(!same_press(&state, press, 3));
    }
}

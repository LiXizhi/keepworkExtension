use super::{classroom, local_page, remote_feedback, trusted_page, AppCore, Control, LABEL};
use crate::remote_voice::buttons::directions::{live_bumi_link, BumiLink};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};
use tokio::sync::oneshot;

pub(super) type VoiceGuard = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;
const LOST: &str = "桌宠会话或机器人连接已改变，本次导航已取消。";
const EXPIRED: &str = "本次桌宠导航已结束，请重新发送目的地。";
// Bound authorization to one visual plan and its movement pulses.
const ROUTE_LIFETIME: Duration = Duration::from_secs(120);

enum Phase {
    Pending(oneshot::Sender<()>),
    Received,
    Active(String),
}

#[derive(Default)]
pub(super) struct Grants {
    current: Option<(Arc<Grant>, Phase)>,
}

pub(super) fn pending(core: &Control) -> bool {
    core.pet_routes.lock().unwrap().current.as_ref().is_some_and(|(grant, _)| {
        !grant.revoked.load(Ordering::Acquire) && grant.until > Instant::now() && grant.link.is_live()
    })
}

pub(super) struct Grant {
    pub(super) id: String,
    context: String,
    pub(super) forward_steps: Option<u64>,
    link: BumiLink,
    voice: Option<VoiceGuard>,
    revoked: AtomicBool,
    until: Instant,
}

impl Grant {
    pub(super) fn verify_camera(&self, core: &Control) -> Result<(), String> {
        if !core.robot_camera.lock().unwrap().control_connected(&self.link.id) {
            return Err("Bumi 机载摄像头已断开，本次导航已取消。".into());
        }
        Ok(())
    }

    pub(super) fn verify(&self, app: &AppHandle) -> Result<(), String> {
        super::super::membership::require(app)?;
        if Instant::now() >= self.until {
            return Err(EXPIRED.into());
        }
        if self.revoked.load(Ordering::Acquire) || !self.link.is_live() {
            return Err(LOST.into());
        }
        verify_pet_context(app, &self.context)?;
        if let Some(check) = &self.voice {
            check()?;
        }
        Ok(())
    }
}

pub(super) fn verify_pet_context(app: &AppHandle, context: &str) -> Result<(), String> {
    let pet = app.get_webview_window("pet").ok_or(LOST)?;
    let state = app.state::<Arc<AppCore>>();
    let snapshot = state.pet.snapshot();
    if state.quitting.load(Ordering::Acquire)
        || snapshot["context"].as_str() != Some(context)
        || !snapshot["permission"].is_null()
        || !snapshot["exitPrompt"].is_null()
        || !super::super::pet_host::pet_is_active(&pet).unwrap_or(false)
        || !pet
            .url()
            .is_ok_and(|url| url.path() == "/pet.html" && local_page(&url))
    {
        return Err(LOST.into());
    }
    Ok(())
}

impl Phase {
    fn acknowledge(&mut self) -> Result<(), String> {
        if !matches!(self, Self::Pending(_)) {
            return Err(EXPIRED.into());
        }
        let Self::Pending(ack) = std::mem::replace(self, Self::Received) else {
            unreachable!()
        };
        ack.send(()).map_err(|_| EXPIRED.into())
    }

    fn claim(&mut self, task: &str) -> Result<(), String> {
        if !matches!(self, Self::Received) {
            return Err(EXPIRED.into());
        }
        *self = Self::Active(task.to_owned());
        Ok(())
    }
}

impl Grants {
    fn find(&mut self, id: &str) -> Result<&mut (Arc<Grant>, Phase), String> {
        self.current
            .as_mut()
            .filter(|(grant, _)| grant.id == id)
            .ok_or_else(|| EXPIRED.into())
    }
}

pub(super) async fn handoff_for_voice(app: &AppHandle, target: Option<&str>, forward_steps: Option<u64>, voice: VoiceGuard) {
    let mut issued = false;
    if let Err(reason) = dispatch(app, target, forward_steps, None, Some(voice), &mut issued).await {
        if !issued {
            remote_feedback::pet_route_status(app, "", &reason, true);
        }
    }
}

pub(super) async fn handoff(app: &AppHandle, target: Option<&str>, forward_steps: Option<u64>, context: &str) -> Result<(), String> {
    let mut issued = false;
    dispatch(app, target, forward_steps, Some(context), None, &mut issued).await
}

async fn dispatch(
    app: &AppHandle,
    target: Option<&str>,
    forward_steps: Option<u64>,
    expected_context: Option<&str>,
    voice: Option<VoiceGuard>,
    issued: &mut bool,
) -> Result<(), String> {
    let target = target.map(str::trim);
    if !match (target, forward_steps) {
        (Some(target), None) => !target.is_empty() && target.chars().count() <= 64 && !target.chars().any(char::is_control),
        (None, Some(count)) => (2..=10).contains(&count),
        _ => false,
    } {
        return Err("请输入明确的 Bumi 导航目标。".into());
    }
    let core = app.state::<Arc<Control>>().inner().clone();
    let link = live_bumi_link().ok_or("请先连接 Bumi 机器人。")?;
    let window = app.get_webview_window(LABEL).ok_or(EXPIRED)?;
    if !window
        .url()
        .is_ok_and(|url| trusted_page(window.label(), &url))
    {
        return Err(EXPIRED.into());
    }
    core.conversation.interrupt();
    let context = app.state::<Arc<AppCore>>().pet.snapshot()["context"]
        .as_str()
        .ok_or(LOST)?
        .to_owned();
    if expected_context.is_some_and(|expected| expected != context) {
        return Err(LOST.into());
    }
    let grant = Arc::new(Grant {
        id: uuid::Uuid::new_v4().to_string(),
        link,
        context,
        forward_steps,
        voice,
        revoked: AtomicBool::new(false),
        until: Instant::now() + ROUTE_LIFETIME,
    });
    grant.verify(app)?;
    let (ack, received) = oneshot::channel();
    {
        let mut grants = core.pet_routes.lock().unwrap();
        if grants.current.is_some() {
            return Err("桌宠正在导航，请先停止或等待完成。".into());
        }
        grants.current = Some((Arc::clone(&grant), Phase::Pending(ack)));
        *issued = true;
    }
    remote_feedback::pet_route_status(app, &grant.id, "正在准备 Bumi 机载摄像头…", false);
    let detail = serde_json::json!({ "target": target, "forwardSteps": forward_steps, "connection": grant.link.id, "petRouteId": grant.id });
    let dispatched = window.eval(format!(
        "window.dispatchEvent(new CustomEvent('bumi:pet-route', {{detail: {detail}}}))"
    ));
    if dispatched.is_err()
        || !matches!(
            tokio::time::timeout(Duration::from_secs(5), received).await,
            Ok(Ok(()))
        )
    {
        let reason = "Bumi 后台控制尚未接收导航口令，请重新发送。";
        finish(app, &core, &grant.id, reason, true);
        return Err(reason.into());
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(200)).await;
            if core.pet_routes.lock().unwrap().find(&grant.id).is_err() {
                return;
            }
            if let Err(reason) = grant.verify(&app) {
                finish(&app, &core, &grant.id, &reason, true);
                return;
            }
        }
    });
    Ok(())
}

pub(super) fn acknowledge(app: &AppHandle, core: &Control, id: &str) -> Result<(), String> {
    let grant = Arc::clone(&core.pet_routes.lock().unwrap().find(id)?.0);
    grant.verify(app)?;
    core.pet_routes.lock().unwrap().find(id)?.1.acknowledge()
}

pub(super) fn claim(
    app: &AppHandle,
    core: &Control,
    id: &str,
    connection: &str,
    task: &str,
) -> Result<Arc<Grant>, String> {
    let grant = Arc::clone(&core.pet_routes.lock().unwrap().find(id)?.0);
    if grant.link.id != connection {
        return Err(LOST.into());
    }
    grant.verify(app)?;
    grant.verify_camera(core)?;
    core.pet_routes.lock().unwrap().find(id)?.1.claim(task)?;
    Ok(grant)
}

pub(super) fn active(core: &Control, id: &str, task: &str) -> Result<(), String> {
    match &core.pet_routes.lock().unwrap().find(id)?.1 {
        Phase::Active(owner) if owner == task => Ok(()),
        _ => Err(EXPIRED.into()),
    }
}

pub(super) fn permits_step(
    owner: Option<&str>,
    presented: Option<&str>,
    sequence: u32,
    action: super::ClassroomAction,
    gait: Option<bool>,
) -> bool {
    match (owner, presented) {
        (None, None) => true,
        (Some(owner), Some(id)) => {
            owner == id
                && gait == Some(true)
                && (1..=10).contains(&sequence)
                && matches!(
                    action,
                    super::ClassroomAction::Forward
                        | super::ClassroomAction::Left
                        | super::ClassroomAction::Right
                )
        }
        _ => false,
    }
}

pub(super) fn status(
    app: &AppHandle,
    core: &Control,
    id: &str,
    message: &str,
    done: bool,
) -> Result<(), String> {
    let message = message.trim();
    if message.is_empty() || message.chars().count() > 500 {
        return Err("无效的导航状态。".into());
    }
    let grant = Arc::clone(&core.pet_routes.lock().unwrap().find(id)?.0);
    if let Err(reason) = grant.verify(app) {
        finish(app, core, id, &reason, true);
        return Err(reason);
    }
    if done {
        finish(app, core, id, message, false);
    } else {
        remote_feedback::pet_route_status(app, id, message, false);
    }
    Ok(())
}

fn finish(app: &AppHandle, core: &Control, id: &str, message: &str, cancel_renderer: bool) {
    let mut grants = core.pet_routes.lock().unwrap();
    if grants.find(id).is_err() {
        return;
    }
    if let Some((grant, _)) = grants.current.take() {
        grant.revoked.store(true, Ordering::Release);
    }
    drop(grants);
    classroom::end_pet_route(core, id);
    if cancel_renderer {
        if let Some(window) = app
            .get_webview_window(LABEL)
            .filter(|w| w.url().is_ok_and(|url| trusted_page(w.label(), &url)))
        {
            let detail = serde_json::json!({ "stop": true, "petRouteId": id });
            let _ = window.eval(format!(
                "window.dispatchEvent(new CustomEvent('bumi:pet-route', {{detail: {detail}}}))"
            ));
        }
    }
    remote_feedback::pet_route_status(app, id, message, true);
}

pub(super) fn stop(app: &AppHandle, core: &Control, message: &str) -> bool {
    let id = core
        .pet_routes
        .lock()
        .unwrap()
        .current
        .as_ref()
        .map(|(grant, _)| grant.id.clone());
    if let Some(id) = id {
        finish(app, core, &id, message, true);
        true
    } else {
        false
    }
}

// A takeover can arrive during camera setup, before a classroom task exists.
// The watchdog reports the cancellation even if the hidden renderer is stalled.
pub(super) fn revoke(core: &Control) {
    if let Some((grant, _)) = &core.pet_routes.lock().unwrap().current {
        grant.revoked.store(true, Ordering::Release);
    }
}

pub(super) fn stop_connection(app: &AppHandle, core: &Control, connection: &str, message: &str) {
    let id = core
        .pet_routes
        .lock()
        .unwrap()
        .current
        .as_ref()
        .filter(|(grant, _)| grant.link.id == connection)
        .map(|(grant, _)| grant.id.clone());
    if let Some(id) = id {
        finish(app, core, &id, message, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pet_route_can_bind_exactly_one_task_after_delivery() {
        let (ack, mut rx) = oneshot::channel();
        let mut phase = Phase::Pending(ack);
        assert!(phase.claim("first").is_err());
        phase.acknowledge().unwrap();
        assert!(rx.try_recv().is_ok());
        assert!(phase.acknowledge().is_err());
        phase.claim("first").unwrap();
        assert!(phase.claim("first").is_err());
        assert!(phase.claim("different").is_err());
        assert!(matches!(phase, Phase::Active(ref id) if id == "first"));
    }

    #[test]
    fn pet_route_pulses_require_the_original_grant_gait_and_bounded_directions() {
        use super::super::ClassroomAction::{Backward, Forward, Left, Right, Wave};
        for action in [Forward, Left, Right] {
            assert!(permits_step(
                Some("pet-a"),
                Some("pet-a"),
                10,
                action,
                Some(true)
            ));
        }
        for (owner, supplied, seq, action, gait) in [
            (Some("pet-a"), None, 1, Forward, Some(true)),
            (None, Some("pet-a"), 1, Forward, Some(true)),
            (Some("pet-a"), Some("pet-b"), 1, Forward, Some(true)),
            (Some("pet-a"), Some("pet-a"), 1, Forward, None),
            (Some("pet-a"), Some("pet-a"), 11, Forward, Some(true)),
            (Some("pet-a"), Some("pet-a"), 1, Backward, Some(true)),
            (Some("pet-a"), Some("pet-a"), 1, Wave, Some(true)),
        ] {
            assert!(!permits_step(owner, supplied, seq, action, gait));
        }
        assert!(permits_step(None, None, 1, Wave, None));
    }
}

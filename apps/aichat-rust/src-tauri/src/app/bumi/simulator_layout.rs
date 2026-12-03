//! Bounded cloud-layout IPC between the classroom and the trusted AIChat document.
use super::super::{
    launch::trusted_main_document_origin, membership, sender::verify_main_sender, state::AppCore,
};
use super::Control;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{Manager, WebviewWindow};
use tokio::sync::oneshot;
use uuid::Uuid;

const OPERATION_TIMEOUT: Duration = Duration::from_secs(90);
const MAX_RESULT_BYTES: usize = 256 * 1024;

#[derive(Default)]
pub(super) struct Requests {
    pending: Mutex<HashMap<String, Pending>>,
}

struct Pending {
    generation: u64,
    token: String,
    document: url::Url,
    created: Instant,
    reply: oneshot::Sender<Value>,
}

fn id(value: &Value) -> Result<Uuid, String> {
    Uuid::parse_str(value.as_str().unwrap_or_default()).map_err(|_| "布局请求 ID 无效。".into())
}

fn validate_request(request: &Value) -> Result<Value, String> {
    let operation = request["operation"].as_str().unwrap_or_default();
    if !matches!(operation, "list" | "load" | "save") {
        return Err("云布局操作无效。".into());
    }
    if request.get("requestId").is_some() {
        id(&request["requestId"])?;
    }
    let mut checked = json!({"operation": operation});
    if operation == "load" || (operation == "save" && request.get("id").is_some()) {
        checked["id"] = json!(id(&request["id"])?.to_string());
    }
    if operation == "save" {
        let name = request["name"].as_str().ok_or("请输入布局名称。")?.trim();
        if name.is_empty() || name.chars().count() > 48 || name.chars().any(char::is_control) {
            return Err("布局名称需为 1–48 个字符。".into());
        }
        let layout = request["layout"].as_str().ok_or("布局内容为空。")?;
        if layout.is_empty() || layout.len() > 8192 || !request["layout"].is_string() {
            return Err("布局内容为空或超过大小限制。".into());
        }
        let geometry: Value = serde_json::from_str(layout).map_err(|_| "布局 JSON 无效。")?;
        if !geometry.is_object() {
            return Err("布局 JSON 必须是对象。".into());
        }
        checked["name"] = json!(name);
        checked["layout"] = json!(layout);
    }
    Ok(checked)
}

fn trusted_classroom(window: &WebviewWindow) -> bool {
    window
        .url()
        .is_ok_and(|url| super::trusted_page(window.label(), &url))
}

#[tauri::command]
pub(in crate::app) async fn bumi_simulator_layout(
    window: WebviewWindow,
    request: Value,
) -> Result<Value, String> {
    if !trusted_classroom(&window) {
        return Err("只能在虚拟教室管理云布局。".into());
    }
    let mut request = validate_request(&request)?;
    let app = window.app_handle().clone();
    membership::require(&app)?;
    let token = membership::current_login(&app).await?;
    membership::require(&app)?;
    let core = app.state::<Arc<AppCore>>();
    let main = app
        .get_webview_window("main")
        .ok_or("请先打开 AIChat 主窗口。")?;
    trusted_main_document_origin(&main, &core)?;
    let document = main.url().map_err(|_| "无法确认 AIChat 页面。")?;
    let control = app.state::<Arc<Control>>();
    let generation = control
        .simulator
        .lock()
        .unwrap()
        .as_ref()
        .map(|session| session.id)
        .ok_or("虚拟教室已关闭。")?;
    let request_id = Uuid::new_v4().to_string();
    request["requestId"] = json!(request_id);
    let (reply, result) = oneshot::channel();
    control.layout_requests.pending.lock().unwrap().insert(
        request_id.clone(),
        Pending {
            generation,
            token: token.clone(),
            document: document.clone(),
            created: Instant::now(),
            reply,
        },
    );
    let expected = json!(document.as_str());
    let detail = json!(request);
    let script = format!(
        r#"(() => {{
            if (window !== window.top || window.location.href !== {expected}) return {{ accepted: false }};
            const request = {detail};
            const event = new CustomEvent('aichat:classroom-layout-request', {{ detail: request }});
            window.dispatchEvent(event);
            return {{ accepted: event.detail.reply?.classroomLayoutVersion === 1 }};
        }})()"#
    );
    let (acknowledged, acknowledgement) = oneshot::channel();
    let acknowledged = Mutex::new(Some(acknowledged));
    if let Err(error) = main.eval_with_callback(script, move |value| {
        let accepted = serde_json::from_str::<Value>(&value)
            .ok()
            .and_then(|value| value["accepted"].as_bool())
            .unwrap_or(false);
        if let Some(reply) = acknowledged.lock().unwrap().take() {
            let _ = reply.send(accepted);
        }
    }) {
        remove_request(&control, &request_id);
        return Err(format!("无法连接 AIChat 云布局服务：{error}"));
    }
    match tokio::time::timeout(Duration::from_millis(1500), acknowledgement).await {
        Ok(Ok(true)) => {}
        _ => {
            remove_request(&control, &request_id);
            return Err("当前 AIChat 页面未提供云布局功能。请刷新主窗口后重试。".into());
        }
    }
    let pending = control
        .layout_requests
        .pending
        .lock()
        .unwrap()
        .contains_key(&request_id);
    if !pending {
        return Err("云布局请求已取消。".into());
    }
    let result = tokio::time::timeout(OPERATION_TIMEOUT, result).await;
    remove_request(&control, &request_id);
    let result = match result {
        Ok(Ok(result)) => result,
        _ => return Err("云布局操作超时，请检查网络后重试。".into()),
    };
    if result["ok"].as_bool() != Some(true) {
        return Err(result["error"]
            .as_str()
            .unwrap_or("云布局操作失败。")
            .chars()
            .take(1000)
            .collect());
    }
    if !trusted_classroom(&window) || main.url().ok().as_ref() != Some(&document) {
        return Err("教室或 AIChat 页面已变化，请刷新布局列表。".into());
    }
    membership::require(&app)?;
    if membership::current_login(&app).await? != token {
        return Err("登录账号已变化，请刷新布局列表。".into());
    }
    membership::require(&app)?;
    Ok(result["result"].clone())
}

fn remove_request(control: &Control, id: &str) {
    control.layout_requests.pending.lock().unwrap().remove(id);
}

#[tauri::command]
pub(in crate::app) async fn bumi_classroom_layout_result(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<AppCore>>,
    result: Value,
) -> Result<bool, String> {
    verify_main_sender(&window, &state)?;
    trusted_main_document_origin(&window, &state)?;
    if serde_json::to_vec(&result).map_or(true, |bytes| bytes.len() > MAX_RESULT_BYTES) {
        return Err("云布局返回内容过大。".into());
    }
    let request_id = id(&result["requestId"])?.to_string();
    if result["ok"].as_bool() != Some(true)
        && result["error"]
            .as_str()
            .map_or(true, |error| error.len() > 1000)
    {
        return Err("云布局返回格式无效。".into());
    }
    let app = window.app_handle().clone();
    let control = app.state::<Arc<Control>>();
    let current_generation = control
        .simulator
        .lock()
        .unwrap()
        .as_ref()
        .map(|session| session.id);
    let owner = control
        .layout_requests
        .pending
        .lock()
        .unwrap()
        .get(&request_id)
        .filter(|pending| {
            pending.created.elapsed() <= OPERATION_TIMEOUT
                && window.url().ok().as_ref() == Some(&pending.document)
                && Some(pending.generation) == current_generation
        })
        .map(|pending| (pending.token.clone(), pending.document.clone()));
    let Some((token, document)) = owner else {
        remove_request(&control, &request_id);
        return Ok(false);
    };
    // Do not deliver a result from a different account, document or classroom.
    if membership::current_login(&app).await? != token {
        remove_request(&control, &request_id);
        return Ok(false);
    }
    membership::require(&app)?;
    let classroom = app
        .get_webview_window(super::simulator::LABEL)
        .filter(trusted_classroom);
    // Await the account check before taking the final session and request snapshots.
    let generation = control
        .simulator
        .lock()
        .unwrap()
        .as_ref()
        .map(|session| session.id);
    if window.url().ok().as_ref() != Some(&document)
        || classroom.is_none()
        || generation != current_generation
    {
        remove_request(&control, &request_id);
        return Ok(false);
    }
    let pending = control
        .layout_requests
        .pending
        .lock()
        .unwrap()
        .remove(&request_id);
    Ok(pending
        .filter(|pending| pending.document == document && Some(pending.generation) == generation)
        .and_then(|pending| pending.reply.send(result).ok())
        .is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classroom_layout_requests_are_bounded_and_do_not_forward_other_paths() {
        assert_eq!(
            validate_request(&json!({"operation": "list"})).unwrap(),
            json!({"operation":"list"})
        );
        assert!(validate_request(&json!({"operation": "load", "id": "not-a-uuid"})).is_err());
        assert!(
            validate_request(&json!({"operation": "save", "name": "x", "layout": "[]"})).is_err()
        );
        assert!(validate_request(
            &json!({"operation": "save", "name": "x", "layout": "x".repeat(8193)})
        )
        .is_err());
        assert!(
            validate_request(&json!({"operation": "delete", "path": "../index.json"})).is_err()
        );
        assert_eq!(
            validate_request(
                &json!({"operation":"load", "id": "123E4567-E89B-42D3-A456-426614174000"})
            )
            .unwrap()["id"],
            "123e4567-e89b-42d3-a456-426614174000"
        );
    }
}

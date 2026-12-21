//! NOETIX Run 3.2.2 account binding is independent of BLE and TCP control.
use super::Control;
use reqwest::{header, Client, RequestBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use tokio::sync::oneshot;

const API: &str = "https://api.noetixrobotics.com/robot/api/v1";
const EXPIRED: &str = "验证已失效，请重新登录 NOETIX 账号。";
const UNKNOWN: &str = "未能确认解绑结果。请在 NOETIX Run 中核对绑定状态，系统不会自动重试。";
const VERIFY: &str = "bumi-sms-verify";
const TTL: Duration = Duration::from_secs(300);

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase")]
pub(in crate::app) enum Request {
    SendCode {
        account: String,
    },
    Login {
        account: String,
        code: String,
    },
    Confirm {
        ticket: String,
        #[serde(rename = "robotId")]
        robot_id: String,
    },
    Clear,
}

#[derive(Serialize, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
struct Robot {
    robot_id: String,
    model: String,
    share_count: Option<u64>,
}

#[derive(Serialize, Default)]
pub(in crate::app) struct Reply {
    ticket: Option<String>,
    robots: Vec<Robot>,
}

struct Grant {
    ticket: String,
    issued: Instant,
    token: header::HeaderValue,
    robots: Vec<Robot>,
}

#[derive(Default)]
struct State {
    generation: u64,
    last_sent: Option<Instant>,
    grant: Option<Grant>,
}

#[derive(Default)]
pub(super) struct Account {
    state: Mutex<State>,
    busy: tokio::sync::Mutex<()>,
}

impl Account {
    pub(super) fn clear(&self) {
        let mut state = self.state.lock().unwrap();
        state.generation += 1;
        state.grant = None;
    }

    fn check(&self, generation: u64) -> Result<(), String> {
        if self.state.lock().unwrap().generation != generation {
            return Err(EXPIRED.into());
        }
        Ok(())
    }

    fn take(&self, ticket: &str, id: &str) -> Result<(header::HeaderValue, Robot), String> {
        let grant = self.state.lock().unwrap().grant.take().ok_or(EXPIRED)?;
        if grant.ticket != ticket || grant.issued.elapsed() >= TTL {
            return Err(EXPIRED.into());
        }
        let robot = grant
            .robots
            .into_iter()
            .find(|r| r.robot_id == id)
            .ok_or(EXPIRED)?;
        Ok((grant.token, robot))
    }
}

fn is_mobile(account: &str) -> Result<bool, String> {
    if account.len() == 11
        && account.starts_with('1')
        && account.bytes().all(|c| c.is_ascii_digit())
    {
        return Ok(true);
    }
    if account.len() <= 254
        && !account.chars().any(|c| c.is_control() || c.is_whitespace())
        && account.split_once('@').is_some_and(|(user, host)| {
            !user.is_empty() && host.contains('.') && !host.contains('@')
        })
    {
        return Ok(false);
    }
    Err("请输入 NOETIX 账号绑定的 11 位手机号或邮箱。".into())
}

fn owned_robots(user: &Value) -> Result<Vec<Robot>, String> {
    let rows = user["robots"]
        .as_array()
        .ok_or("无法读取绑定列表，请在 NOETIX Run 中核对。")?;
    let mut counts = std::collections::HashMap::new();
    for id in rows.iter().filter_map(|r| r["robotId"].as_str()) {
        *counts.entry(id).or_insert(0usize) += 1;
    }
    let mut robots = Vec::new();
    for row in rows {
        let Some(id) = row["robotId"].as_str() else {
            continue;
        };
        let model = row["productModel"].as_str().unwrap_or_default();
        // Shared users (roleType 1) get a different Delete action in Run.
        if row["roleType"].as_i64() != Some(0)
            || id.is_empty()
            || id.len() > 128
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            || !(id.to_ascii_uppercase().starts_with("NTXB")
                || model.to_ascii_lowercase().starts_with("bumi"))
        {
            continue;
        }
        if counts.get(id) != Some(&1) {
            continue;
        }
        robots.push(Robot {
            robot_id: id.into(),
            model: model.chars().take(64).collect(),
            share_count: row["shareCount"].as_u64(),
        });
    }
    Ok(robots)
}

// Never surface raw response bodies, headers, login tokens or codes to the renderer.
async fn call(request: RequestBuilder, rejected: &str, uncertain: &str) -> Result<Value, String> {
    let mut response = request
        .header(header::ACCEPT, "application/json")
        .header("x-lang", "zh")
        .send()
        .await
        .map_err(|_| uncertain)?;
    if !response.status().is_success() {
        return Err(uncertain.into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| uncertain)? {
        if bytes.len() + chunk.len() > 512 * 1024 {
            return Err(uncertain.into());
        }
        bytes.extend_from_slice(&chunk);
    }
    parse_reply(&bytes, rejected, uncertain)
}

fn parse_reply(bytes: &[u8], rejected: &str, uncertain: &str) -> Result<Value, String> {
    let mut value: Value = serde_json::from_slice(bytes).map_err(|_| uncertain)?;
    match value["code"].as_i64() {
        Some(0) => Ok(value.get_mut("data").map(Value::take).unwrap_or_default()),
        Some(_) => Err(rejected.into()),
        None => Err(uncertain.into()),
    }
}

async fn list(client: &Client, token: &header::HeaderValue) -> Result<Vec<Robot>, String> {
    let request = client
        .get(format!("{API}/auth/currentUser"))
        .header(header::AUTHORIZATION, token.clone());
    owned_robots(
        &call(
            request,
            EXPIRED,
            "读取 NOETIX 绑定列表失败，请检查网络后重新登录。",
        )
        .await?,
    )
}

// The verification window has no Tauri permissions. The sandboxed challenge never
// receives the phone number or login session. Intercept its result before navigation.
async fn captcha(window: &WebviewWindow) -> Result<String, String> {
    let (tx, rx) = oneshot::channel();
    let sender = Arc::new(Mutex::new(Some(tx)));
    let nav = sender.clone();
    let popup = WebviewWindowBuilder::new(
        window.app_handle(),
        VERIFY,
        WebviewUrl::App("bumi-verify.html".into()),
    )
    .title("NOETIX · 短信安全验证")
    .inner_size(400., 420.)
    .center()
    .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
    .on_navigation(move |url| {
        if url.as_str() == "about:srcdoc"
            || (super::local_page(url) && url.path() == "/bumi-verify.html")
        {
            return true;
        }
        if url.as_str().starts_with("https://bumi-verify.invalid/#") {
            let result = url::form_urlencoded::parse(url.fragment().unwrap_or_default().as_bytes())
                .find(|(key, _)| key == "result")
                .map(|(_, value)| value.into_owned());
            if let Some(tx) = nav.lock().unwrap().take() {
                let _ = tx.send(result);
            }
        }
        false
    })
    .build()
    .map_err(|_| "无法打开短信安全验证，请关闭已有验证窗口后重试。")?;
    popup.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) {
            sender.lock().unwrap().take();
        }
    });
    let result = tokio::time::timeout(Duration::from_secs(120), rx).await;
    let _ = popup.destroy();
    result
        .ok()
        .and_then(Result::ok)
        .flatten()
        .filter(|s| !s.is_empty() && s.len() <= 8192)
        .ok_or_else(|| "未完成安全验证，未发送短信。请重试或使用已绑定的邮箱。".into())
}

#[tauri::command]
pub(in crate::app) async fn bumi_unbind(
    window: WebviewWindow,
    control: tauri::State<'_, Arc<Control>>,
    request: Request,
) -> Result<Reply, String> {
    if !window
        .url()
        .is_ok_and(|url| super::trusted_page(window.label(), &url))
    {
        return Err("只能在 Bumi 控制窗口管理绑定。".into());
    }
    let app = window.app_handle();
    let account = &control.unbind;
    if matches!(request, Request::Clear) {
        account.clear();
        if let Some(popup) = app.get_webview_window(VERIFY) {
            let _ = popup.destroy();
        }
        return Ok(Reply::default());
    }
    crate::app::membership::require(app)?;
    let _busy = account
        .busy
        .try_lock()
        .map_err(|_| "正在处理账号请求，请稍候。")?;
    let generation = account.state.lock().unwrap().generation;
    let client = Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|_| "无法连接 NOETIX 服务。")?;
    match request {
        Request::SendCode { account: address } => {
            let mobile = is_mobile(&address)?;
            {
                let mut state = account.state.lock().unwrap();
                state.grant = None;
                if state.last_sent.is_some_and(|t| t.elapsed().as_secs() < 60) {
                    return Err("请在上次发送 60 秒后重新获取验证码。".into());
                }
            }
            let (path, body) = if mobile {
                (
                    "sendCode",
                    json!({"mobile": address, "captchaVerifyParam": captcha(&window).await?}),
                )
            } else {
                ("sendEmailCode", json!({"email": address}))
            };
            account.check(generation)?;
            account.state.lock().unwrap().last_sent = Some(Instant::now());
            call(
                client.post(format!("{API}/auth/login/{path}")).json(&body),
                "NOETIX 未允许发送验证码，请核对账号或稍后重试。",
                "未确认验证码是否发送，请稍后检查短信或邮箱。",
            )
            .await?;
        }
        Request::Login {
            account: address,
            code,
        } => {
            account.state.lock().unwrap().grant = None;
            if !(4..=8).contains(&code.len()) || !code.bytes().all(|b| b.is_ascii_digit()) {
                return Err("请输入收到的数字验证码。".into());
            }
            let mut body = if is_mobile(&address)? {
                json!({"type":"sms", "mobile":address})
            } else {
                json!({"type":"email", "email":address})
            };
            body["code"] = json!(code);
            body["anonymousId"] = json!(uuid::Uuid::new_v4().to_string());
            let data = call(
                client.post(format!("{API}/auth/login")).json(&body),
                "登录失败，请核对账号和验证码。",
                "无法确认登录结果，请检查网络。",
            )
            .await?;
            let mut token = header::HeaderValue::from_str(
                data["token"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or(EXPIRED)?,
            )
            .map_err(|_| EXPIRED)?;
            token.set_sensitive(true);
            let robots = list(&client, &token).await?;
            if !robots.is_empty() {
                let ticket = uuid::Uuid::new_v4().to_string();
                let mut state = account.state.lock().unwrap();
                if generation != state.generation {
                    return Err(EXPIRED.into());
                }
                state.grant = Some(Grant {
                    ticket: ticket.clone(),
                    issued: Instant::now(),
                    token,
                    robots: robots.clone(),
                });
                let owner = Arc::downgrade(control.inner());
                let expiry = ticket.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(TTL).await;
                    if let Some(owner) = owner.upgrade() {
                        let mut state = owner.unbind.state.lock().unwrap();
                        if state.grant.as_ref().is_some_and(|g| g.ticket == expiry) {
                            state.grant = None;
                        }
                    }
                });
                return Ok(Reply {
                    ticket: Some(ticket),
                    robots,
                });
            }
        }
        Request::Confirm { ticket, robot_id } => {
            let (token, robot) = account.take(&ticket, &robot_id)?;
            if !list(&client, &token).await?.contains(&robot) {
                return Err("机器人绑定或共享信息已变化，请重新登录核对。".into());
            }
            #[cfg(any(windows, target_os = "macos"))]
            let mut bluetooth = control
                .bluetooth
                .try_lock()
                .map_err(|_| "机器人正忙，未提交解绑。")?;
            #[cfg(any(windows, target_os = "macos"))]
            if bluetooth.has_robot_link() {
                return Err("请先断开机器人连接，再重新验证账号。".into());
            }
            account.check(generation)?;
            crate::app::membership::require(app)?;
            call(
                client
                    .post(format!("{API}/robot/unbind"))
                    .header(header::AUTHORIZATION, token)
                    .json(&json!({"robotId": robot.robot_id})),
                "NOETIX 拒绝解绑，请核对设备归属和账号权限。",
                UNKNOWN,
            )
            .await?;
            #[cfg(any(windows, target_os = "macos"))]
            bluetooth.forget_unbound_robot(app, &robot.robot_id);
        }
        Request::Clear => unreachable!(),
    }
    Ok(Reply::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn devices() -> Vec<Robot> {
        owned_robots(&json!({"robots":[
            {"robotId":"NTXB001","productModel":"Bumi_Pro","roleType":0,"shareCount":2,"encrySN":"private"},
            {"robotId":"NTXB002","roleType":1},
            {"robotId":"NTXB003"},
            {"robotId":"NTXB004","roleType":7},
            {"robotId":"NTXB005","roleType":0},
            {"robotId":"NTXB005","roleType":1},
            {"robotId":"NTXA006","productModel":"N2","roleType":0}
        ]})).unwrap()
    }

    #[test]
    fn only_identifiable_owned_bumi_and_no_private_data() {
        let robots = devices();
        assert_eq!(
            serde_json::to_value(&robots).unwrap(),
            json!([
                {"robotId":"NTXB001","model":"Bumi_Pro","shareCount":2}
            ])
        );
        assert!(owned_robots(&json!({})).is_err());
        let mut changed = robots[0].clone();
        changed.share_count = Some(3);
        assert!(!robots.contains(&changed));
        assert!(is_mobile("13800000000").unwrap());
        assert!(!is_mobile("demo@example.org").unwrap());
        assert!(is_mobile("invalid").is_err());
    }

    #[test]
    fn single_use_grant_bound_to_window_ticket_and_device() {
        let account = Account::default();
        let issue = |age| {
            account.state.lock().unwrap().grant = Some(Grant {
                ticket: "ticket".into(),
                issued: Instant::now() - age,
                token: header::HeaderValue::from_static("test"),
                robots: devices(),
            })
        };
        issue(Duration::ZERO);
        assert!(account.take("ticket", "NTXB002").is_err());
        issue(Duration::ZERO);
        assert!(account.take("other", "NTXB001").is_err());
        issue(TTL);
        assert!(account.take("ticket", "NTXB001").is_err());
        issue(Duration::ZERO);
        account.clear();
        assert!(account.check(0).is_err());
        assert!(account.take("ticket", "NTXB001").is_err());
        issue(Duration::ZERO);
        assert!(account.take("ticket", "NTXB001").is_ok());
        assert!(account.take("ticket", "NTXB001").is_err());
    }

    #[test]
    fn requires_explicit_success_and_redacts_errors() {
        let parse = |bytes: &[u8]| parse_reply(bytes, "rejected", UNKNOWN);
        assert_eq!(parse(br#"{"code":0}"#).unwrap(), Value::Null);
        assert_eq!(
            parse(br#"{"code":401,"message":"sensitive"}"#).unwrap_err(),
            "rejected"
        );
        for body in [r#"{"code":"0"}"#, r#"{"success":true}"#, "timeout", "null"] {
            assert_eq!(parse(body.as_bytes()).unwrap_err(), UNKNOWN);
        }
    }
}

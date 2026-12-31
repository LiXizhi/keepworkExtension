//! Windows adapter for the same fixed, isolated-world actions as WKWebView.
//! No debugging port, caller-supplied scripts, page IPC or access to other tabs.
use super::{owner_key, read_text, SURFACES};
use serde_json::{json, Value};
use std::cell::Cell;
use tauri::WebviewWindow;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
use tokio::sync::oneshot;
use uuid::Uuid;
use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler, Microsoft::Web::WebView2::Win32::ICoreWebView2,
};
use windows::core::HSTRING;

const ACTION: &str = include_str!("wechat_action.js");
const BACKGROUND: &str = include_str!("wechat_background.js");
const READ: &str = include_str!("wechat_web.js");
const LOGIN: &str = concat!(
    include_str!("wechat_page.js"),
    "\nreturn globalThis.kwPageState?.()==='online'?'online':'offline';"
);
const CANCEL: &str = "globalThis.kwBackground?.dispose();globalThis.kwTarget?.observer?.disconnect();delete globalThis.kwTarget;delete globalThis.kwManual;void 0";
const CLOSED: &str = "微信会话已关闭或页面发生变化，请重新打开。";
const FAILED: &str = "未能确认微信操作结果，请在微信中核对。";

#[derive(Default)]
pub(super) struct Session {
    world: Cell<Option<i64>>,
    generation: Cell<Uuid>,
    watching: Cell<bool>,
}

impl Session {
    pub(super) fn reset(&self) {
        self.generation.set(Uuid::new_v4());
        self.world.set(None);
        self.watching.set(false);
    }

    pub(super) fn cancel(&self, view: &ICoreWebView2, hide: bool) {
        if hide && self.watching.get() {
            return;
        }
        self.generation.set(Uuid::new_v4());
        self.watching.set(false);
        if let Some(id) = self.world.get() {
            let _ = protocol(
                view,
                "Runtime.evaluate",
                json!({"contextId":id,"expression":CANCEL}),
            );
        }
    }
}

fn trusted(raw: &str) -> bool {
    url::Url::parse(raw).is_ok_and(|url| {
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none()
            && matches!(
                url.host_str(),
                Some("wx.qq.com" | "wx2.qq.com" | "web.wechat.com" | "web2.wechat.com")
            )
    })
}

type Reply = Result<Value, String>;
fn protocol(
    view: &ICoreWebView2,
    method: &str,
    args: Value,
) -> Result<oneshot::Receiver<Reply>, String> {
    let (tx, rx) = oneshot::channel();
    let mut tx = Some(tx);
    let handler =
        CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |status, data| {
            if let Some(tx) = tx.take() {
                let result = if status.is_ok() && data.len() <= 2_000_000 {
                    serde_json::from_str(&data).map_err(|_| FAILED.to_owned())
                } else {
                    Err(FAILED.to_owned())
                };
                let _ = tx.send(result);
            }
            Ok(())
        }));
    unsafe {
        view.CallDevToolsProtocolMethod(
            &HSTRING::from(method),
            &HSTRING::from(args.to_string()),
            &handler,
        )
    }
    .map_err(|_| FAILED)?;
    Ok(rx)
}

// Resolve the owner and document again after every asynchronous step. Only
// ordinary data and oneshot receivers cross the UI thread boundary.
struct Task<'a> {
    window: &'a WebviewWindow,
    id: &'a str,
    generation: Option<Uuid>,
    hidden_ok: bool,
}
impl Task<'_> {
    async fn with<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Session, &ICoreWebView2) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let (tx, rx) = oneshot::channel();
        let id = self.id.to_owned();
        let generation = self.generation;
        let hidden_ok = self.hidden_ok;
        self.window
            .with_webview(move |owner| {
                let result = (|| {
                    let key = (owner_key(&owner.controller()), id);
                    let surface = SURFACES
                        .with(|s| s.borrow().get(&key).cloned())
                        .ok_or(CLOSED)?;
                    let session = surface.wechat.as_ref().ok_or(CLOSED)?;
                    if generation.is_some_and(|g| g != session.generation.get())
                        || (!hidden_ok && !surface.visible.get())
                    {
                        return Err(CLOSED.into());
                    }
                    let view = unsafe { surface.controller().ok_or(CLOSED)?.CoreWebView2() }
                        .map_err(|_| CLOSED)?;
                    if !trusted(&read_text(|p| unsafe { view.Source(p) })) {
                        return Err(CLOSED.into());
                    }
                    f(session, &view)
                })();
                let _ = tx.send(result);
            })
            .map_err(|_| CLOSED)?;
        rx.await.map_err(|_| CLOSED)?
    }
    async fn call(&self, method: &'static str, args: Value) -> Reply {
        self.with(move |_, view| protocol(view, method, args))
            .await?
            .await
            .map_err(|_| CLOSED)?
    }
    async fn context(&self) -> Result<i64, String> {
        if let Some(id) = self.with(|s, _| Ok(s.world.get())).await? {
            return Ok(id);
        }
        let tree = self.call("Page.getFrameTree", json!({})).await?;
        let frame = &tree["frameTree"]["frame"];
        if !trusted(frame["url"].as_str().unwrap_or_default()) {
            return Err(CLOSED.into());
        }
        let result = self
            .call(
                "Page.createIsolatedWorld",
                json!({"frameId":frame["id"].as_str().ok_or(CLOSED)?,"worldName":"KeepworkWechat"}),
            )
            .await?;
        let id = result["executionContextId"]
            .as_i64()
            .filter(|id| *id > 0)
            .ok_or(FAILED)?;
        self.with(move |s, _| {
            s.world.set(Some(id));
            Ok(id)
        })
        .await
    }
    async fn evaluate(&self, world: i64, script: &str, args: &Value) -> Result<String, String> {
        let result = self
            .call("Runtime.evaluate", evaluation(world, script, args))
            .await?;
        self.with(|_, _| Ok(())).await?;
        result["result"]["value"]
            .as_str()
            .filter(|v| v.len() <= 420_000)
            .map(str::to_owned)
            .ok_or_else(|| FAILED.into())
    }
}

fn evaluation(world: i64, script: &str, args: &Value) -> Value {
    let expression =
        format!("(async ({{op,text,ticket,recipient,allowlist}})=>{{\n{script}\n}})({args})");
    json!({"contextId":world,"expression":expression,"awaitPromise":true,"returnByValue":true})
}

pub(crate) async fn run(window: &WebviewWindow, id: &str, args: Value) -> Result<String, String> {
    let op = args["op"].as_str().ok_or(CLOSED)?;
    let continuing = matches!(
        op,
        "background-next" | "background-wait" | "background-deliver" | "background-skip"
    );
    let mut task = Task {
        window,
        id,
        generation: None,
        hidden_ok: continuing || matches!(op, "stop" | "login-state"),
    };
    if op == "login-state" {
        // A sign-in check must never invalidate a pending send or background wait.
        task.generation = Some(task.with(|s, _| Ok(s.generation.get())).await?);
        let world = task.context().await?;
        return task.evaluate(world, LOGIN, &args).await;
    }
    if op == "stop" {
        task.with(|s, view| {
            s.cancel(view, false);
            Ok(())
        })
        .await?;
        return Ok("stopped".into());
    }
    let starting = op == "allowlist";
    let generation = task
        .with(move |s, _| {
            if s.watching.get() != continuing {
                return Err(CLOSED.into());
            }
            let next = Uuid::new_v4();
            s.generation.set(next);
            Ok(next)
        })
        .await?;
    task.generation = Some(generation);
    let world = task.context().await?;
    let text = args["text"].as_str().unwrap_or_default();
    let notice = match op {
        "allowlist" => {
            let names = args["allowlist"]
                .as_array()
                .ok_or(CLOSED)?
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n");
            Some(format!("仅自动回复以下会话，请核对名称\n{names}\n\n每次授权最多发送 5 条，间隔至少 15 秒。离开微信页面后仍会运行，可能清除未读标记。新消息及最近最多 8 条文字将交给所选分身和模型，生成后自动发送。点击停止或退出即结束。\n{text}"))
        }
        "test" | "send-to" => Some(format!(
            "切换到「{}」并发送以下原文？\n{text}",
            args["recipient"].as_str().ok_or(CLOSED)?
        )),
        "read-all" => Some("逐个打开最多 15 个会话并在本机预览文字？可能清除未读标记。".to_owned()),
        "read" | "send" | "review-send" | "compose" => {
            let probe = if op == "review-send" {
                json!({"op":"review-target","ticket":args["ticket"]})
            } else {
                json!({"op":"probe"})
            };
            let title = task.evaluate(world, ACTION, &probe).await?;
            if title.is_empty() {
                return Ok(if op == "review-send" {
                    "changed"
                } else {
                    "closed"
                }
                .into());
            }
            if title
                .chars()
                .any(|c| c.is_control() || matches!(c as u32,0x2028..=0x202e|0x2066..=0x2069))
            {
                return Ok("ambiguous".into());
            }
            let hint = match op {
                "read" => "读取最多 20 条可见文字，仅供本机预览？",
                "compose" => "将最近最多 8 条文字交给所选分身和模型，生成并直接发送一条回复？",
                _ => "确认发送以下原文？",
            };
            Some(format!("微信会话「{title}」\n{hint}\n{text}"))
        }
        "discuss" | "deliver" | "current-chat" | "open-chat" => None,
        _ if continuing => None,
        _ => return Ok("unsupported".into()),
    };
    if let Some(notice) = notice {
        if !window.is_focused().unwrap_or(false) {
            return Ok("cancel".into());
        }
        let (tx, rx) = oneshot::channel();
        window
            .dialog()
            .message(notice)
            .title("Keepwork · 微信网页版")
            .parent(window)
            .buttons(MessageDialogButtons::OkCancel)
            .show(move |ok| {
                let _ = tx.send(ok);
            });
        if !rx.await.unwrap_or(false) {
            return Ok("cancel".into());
        }
    }
    let reading;
    let script = if op == "read" {
        reading=format!("const ready=await(async()=>{{\n{ACTION}\n}})();if(ready!=='ready')return 'changed';const value={READ};return value?'preview:'+value:'empty';");
        &reading
    } else if starting
        || continuing
        || matches!(
            op,
            "current-chat" | "open-chat" | "read-all" | "test" | "send-to"
        )
    {
        BACKGROUND
    } else {
        ACTION
    };
    let result = task.evaluate(world, script, &args).await?;
    if starting && result == "watching" {
        task.with(|s, _| {
            s.watching.set(true);
            Ok(())
        })
        .await?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_wechat_https_origins() {
        assert!(trusted("https://wx.qq.com/"));
        assert!(trusted("https://web2.wechat.com/chat"));
        for url in [
            "https://wx.qq.com.example.org",
            "http://wx.qq.com",
            "https://someone@wx.qq.com",
            "https://wx.qq.com:3000",
            "about:blank",
        ] {
            assert!(!trusted(url));
        }
    }
}

// Exercise the real WebView2 isolated world on the local smoke page only.
// No production origin check is relaxed and no remote page is opened.
#[cfg(feature = "dev-bins")]
pub fn verify_fixture(view: &ICoreWebView2, pump: fn(std::time::Duration)) -> Result<(), String> {
    let call = |method: &str, args: Value| -> Reply {
        let mut rx = protocol(view, method, args)?;
        for _ in 0..500 {
            if let Ok(result) = rx.try_recv() {
                return result;
            }
            pump(std::time::Duration::from_millis(10));
        }
        Err(format!("fixture timed out at {method}"))
    };
    let tree = call("Page.getFrameTree", json!({}))?;
    let frame = &tree["frameTree"]["frame"];
    let url = url::Url::parse(frame["url"].as_str().ok_or(CLOSED)?).map_err(|_| CLOSED)?;
    assert_eq!(url.host_str(), Some("127.0.0.1"));
    assert_eq!(url.path(), "/deny");
    assert!(!trusted(url.as_str()));
    let world = call(
        "Page.createIsolatedWorld",
        json!({"frameId":frame["id"],"worldName":"KeepworkWechat"}),
    )?["executionContextId"]
        .as_i64()
        .ok_or(FAILED)?;
    let eval = |script: &str, args: Value| -> Reply {
        let result = call("Runtime.evaluate", evaluation(world, script, &args))?;
        assert!(result["exceptionDetails"].is_null(), "{result}");
        Ok(result["result"]["value"].clone())
    };
    assert_eq!(eval(BACKGROUND, json!({"op":"current-chat"}))?, "blocked");
    let local = |s: &str| s.replace("https://wx.qq.com", &url.origin().ascii_serialization());
    let background = local(BACKGROUND);
    let action = local(ACTION);
    let login = local(LOGIN);
    assert_eq!(eval(&login, json!({}))?, "offline");
    eval(
        r#"const box=document.createElement("section");
    box.id="synthetic";
    box.innerHTML='<div class="header"><div class="nickname"><span class="display_name">Owner</span></div></div><div class="chat_list"><div class="chat_item active"><span class="nickname">Example</span><span class="msg">First</span></div></div><div class="box_hd"><span class="title_name">Example</span></div><div class="chat_bd scroll-content"><div class="message"><div class="bubble left"><span class="plain">First</span></div></div></div><div class="box_ft"><div id="editArea" style="height:20px" contenteditable="true"></div><button class="btn_send">Send</button></div>';
    document.body.prepend(box);return true;"#,
        json!({}),
    )?;
    assert_eq!(eval(&login, json!({}))?, "online");
    let contact = eval(&background, json!({"op":"current-chat"}))?;
    assert!(
        contact
            .as_str()
            .is_some_and(|s| s.starts_with("contact:") && s.contains("Example")),
        "{contact}"
    );
    assert_eq!(eval(&action, json!({"op":"probe"}))?, "Example");
    let discussion = eval(&action, json!({"op":"discuss"}))?;
    assert_eq!(eval(&login, json!({}))?, "online");
    assert!(
        discussion
            .as_str()
            .is_some_and(|s| s.starts_with("messages:") && s.contains("First")),
        "{discussion}"
    );
    assert_eq!(
        eval(
            &action,
            json!({"op":"review-send","ticket":"stale","text":"invalid"})
        )?,
        "changed"
    );
    assert_eq!(
        eval(
            &background,
            json!({"op":"allowlist","allowlist":["Example"]})
        )?,
        "watching"
    );
    assert_eq!(eval(&background, json!({"op":"background-next"}))?, "idle");
    eval("document.querySelector('.msg').innerText='Second';document.querySelector('.chat_bd').insertAdjacentHTML('beforeend','<div class=\"message\"><div class=\"bubble left\"><span class=\"plain\">Second</span></div></div>');return true;",json!({}))?;
    let incoming = eval(&background, json!({"op":"background-wait"}))?;
    assert!(
        incoming
            .as_str()
            .is_some_and(|s| s.starts_with("messages:") && s.contains("Second")),
        "{incoming}"
    );
    assert_eq!(
        call(
            "Runtime.evaluate",
            json!({"expression":"typeof globalThis.kwBackground"})
        )?["result"]["value"],
        "undefined"
    );
    eval(
        &format!("{CANCEL};document.getElementById('synthetic').remove();return true;"),
        json!({}),
    )?;
    assert_eq!(
        eval(&background, json!({"op":"background-next"}))?,
        "closed"
    );
    Ok(())
}

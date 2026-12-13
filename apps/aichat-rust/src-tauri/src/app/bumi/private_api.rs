use super::{dispatch, unavailable, ClassroomRequest, Control, Operation, LABEL};
use crate::app::{bumi, state::AppCore};
use ring::hmac;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};
use tauri::{AppHandle, Manager};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Semaphore,
};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Request {
    Control { request: ClassroomRequest },
    Vision { prompt: String },
}

pub(in crate::app) fn start_private_listener(app: &AppHandle) {
    let config = std::env::var("KEEPWORK_BUMI_HOST_KEY").ok().zip(
        std::env::var("KEEPWORK_BUMI_HOST_PORT")
            .ok()
            .and_then(|port| port.parse::<u16>().ok()),
    );
    let Some((key, port)) = config.filter(|(key, port)| {
        key.len() == 64 && key.bytes().all(|byte| byte.is_ascii_hexdigit()) && *port != 0
    }) else {
        return;
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Ok(listener) = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await else {
            eprintln!("Could not bind the private Bumi bridge port.");
            return;
        };
        let key: Arc<str> = key.into();
        let connections = Arc::new(Semaphore::new(16));
        let vision = Arc::new(Semaphore::new(1));
        while let Ok((socket, _)) = listener.accept().await {
            let Ok(slot) = Arc::clone(&connections).try_acquire_owned() else {
                continue;
            };
            let app = app.clone();
            let key = Arc::clone(&key);
            let vision = Arc::clone(&vision);
            tauri::async_runtime::spawn(async move {
                let _slot = slot;
                let _ = serve(socket, &app, &key, &vision).await;
            });
        }
    });
}

fn verify(expected: hmac::Tag, supplied: &[u8; 32]) -> bool {
    supplied
        .iter()
        .zip(expected.as_ref())
        .fold(0, |diff, (a, b)| diff | (a ^ b))
        == 0
}

fn auth(key: &str, label: &[u8], client: &[u8; 16], host: &[u8; 16], body: &[u8]) -> hmac::Tag {
    let mut context = hmac::Context::with_key(&hmac::Key::new(hmac::HMAC_SHA256, key.as_bytes()));
    context.update(b"keepwork-bumi-v1");
    context.update(label);
    context.update(client);
    context.update(host);
    context.update(body);
    context.sign()
}

pub(in crate::app::bumi) async fn read_request<T: serde::de::DeserializeOwned>(
    socket: &mut TcpStream, key: &str,
) -> Option<(T, [u8; 16], [u8; 16])> {
    let mut client = [0; 16];
    socket.read_exact(&mut client).await.ok()?;
    let host = *uuid::Uuid::new_v4().as_bytes();
    socket.write_all(&host).await.ok()?;
    socket
        .write_all(auth(key, b"hello", &client, &host, b"").as_ref())
        .await
        .ok()?;
    let size = socket.read_u32().await.ok()? as usize;
    if size > 16 * 1024 {
        return None;
    }
    let mut data = vec![0; size];
    socket.read_exact(&mut data).await.ok()?;
    let mut tag = [0; 32];
    socket.read_exact(&mut tag).await.ok()?;
    if !verify(auth(key, b"request", &client, &host, &data), &tag) {
        return None;
    }
    Some((serde_json::from_slice(&data).ok()?, client, host))
}

async fn serve(
    mut socket: TcpStream,
    app: &AppHandle,
    key: &str,
    vision: &Semaphore,
) -> Option<()> {
    let (request, client, host) =
        tokio::time::timeout(Duration::from_secs(2), read_request(&mut socket, key))
            .await
            .ok()??;
    let mut closed = [0; 1];
    let result = tokio::select! {
        biased;
        _ = socket.read(&mut closed) => return None,
        result = run(app, request, vision) => result.unwrap_or_else(|message| json!({"status":"failed","message":message})),
    };
    write_response(&mut socket, key, client, host, result).await
}

pub(in crate::app::bumi) async fn write_response(
    socket: &mut TcpStream, key: &str, client: [u8; 16], host: [u8; 16], result: Value,
) -> Option<()> {
    let bytes = serde_json::to_vec(&result).ok()?;
    tokio::time::timeout(Duration::from_secs(2), async {
        socket.write_u32(bytes.len() as u32).await?;
        socket.write_all(&bytes).await?;
        socket
            .write_all(auth(key, b"response", &client, &host, &bytes).as_ref())
            .await
    })
    .await
    .ok()?
    .ok()
}

async fn run(app: &AppHandle, input: Request, vision: &Semaphore) -> Result<Value, String> {
    let control = app.state::<Arc<Control>>();
    let state = app.state::<Arc<AppCore>>();
    let (request, prompt) = match input {
        Request::Control { request }
            if request.valid() && request.operation != Operation::Observe =>
        {
            (request, None)
        }
        Request::Control { .. } => return Err("Bumi 控制参数无效。".into()),
        Request::Vision { prompt }
            if !prompt.trim().is_empty() && prompt.chars().count() <= 2000 =>
        {
            (
                ClassroomRequest {
                    operation: Operation::Observe,
                    task_id: None,
                    after_task_id: None,
                    command: None,
                    global: None,
                },
                Some(prompt),
            )
        }
        Request::Vision { .. } => return Err("视觉提示词须为 1 至 2000 字。".into()),
    };
    let _vision_slot = if prompt.is_some() {
        Some(
            vision
                .try_acquire()
                .map_err(|_| "Bumi 正在处理另一条视觉请求。")?,
        )
    } else {
        None
    };
    let grant = control.chat.lock().unwrap().grant;
    let Some(grant) = grant else {
        return Ok(unavailable("请在 Bumi 控制窗口授权本次机器人连接。"));
    };
    if request.operation != Operation::Stop {
        tokio::time::timeout(
            Duration::from_secs(5),
            state.membership.refresh(app, &state),
        )
        .await
        .map_err(|_| "Keepwork 登录验证超时。")?
        .require()?;
    }
    let result = dispatch(
        app,
        &control,
        None,
        format!("leio:{grant}"),
        Some(grant),
        request,
    )
    .await?;
    let Some(prompt) = prompt else {
        return Ok(
            json!({"status":result["status"], "message":result["message"], "taskId":result["taskId"]}),
        );
    };
    if result["status"] != "completed" {
        return Ok(json!({"status":result["status"], "message":result["message"]}));
    }
    let image = result["imageDataUrl"]
        .as_str()
        .ok_or("Bumi 摄像头未返回画面。")?;
    bumi::vision::validate_image_data_url(image)?;
    if control.chat.lock().unwrap().grant != Some(grant) {
        return Ok(unavailable("本次 Bumi 控制授权已结束。"));
    }
    let token = bumi::model::current_login(app).await?;
    let (text, _) = bumi::vision::request_frame_markers(
        image,
        None,
        &prompt,
        &token,
        bumi::model::CHAT_URL,
        Duration::from_secs(20),
        2048,
    )
    .await?;
    if control.chat.lock().unwrap().grant != Some(grant)
        || !app
            .get_webview_window(LABEL)
            .is_some_and(|window| window.is_focused().unwrap_or(false))
    {
        return Ok(unavailable("本次 Bumi 控制授权或摄像头会话已结束。"));
    }
    Ok(json!({"text":text}))
}

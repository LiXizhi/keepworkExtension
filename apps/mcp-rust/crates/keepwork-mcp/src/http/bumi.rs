use super::{json_response, origin_allowed};
use axum::{
    extract::Request,
    http::{header, StatusCode},
    response::Response,
};
use ring::hmac;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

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

fn error(status: StatusCode, message: &str) -> Response {
    json_response(status, &json!({"error":message}))
}

fn valid_key(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) async fn forward(req: Request, vision: bool) -> Response {
    let config = || {
        let origin = std::env::var("KEEPWORK_BUMI_BROWSER_ORIGIN").ok()?;
        let browser_key = std::env::var("KEEPWORK_BUMI_BROWSER_KEY").ok()?;
        let host_key = std::env::var("KEEPWORK_BUMI_HOST_KEY").ok()?;
        let port = std::env::var("KEEPWORK_BUMI_HOST_PORT")
            .ok()?
            .parse::<u16>()
            .ok()?;
        let url = url::Url::parse(&origin).ok()?;
        let secure_origin = url.scheme() == "https"
            || (url.scheme() == "http"
                && matches!(url.host_str(), Some("localhost" | "127.0.0.1")));
        (secure_origin
            && url.origin().ascii_serialization() == origin
            && origin_allowed(&origin)
            && valid_key(&browser_key)
            && valid_key(&host_key)
            && browser_key != host_key
            && port != 0)
            .then_some((origin, browser_key, host_key, port))
    };
    let Some((origin, browser_key, host_key, port)) = config() else {
        return error(StatusCode::NOT_FOUND, "Bumi API is disabled");
    };
    forward_configured(req, vision, &origin, &browser_key, &host_key, port).await
}

async fn forward_configured(
    req: Request,
    vision: bool,
    origin: &str,
    browser_key: &str,
    host_key: &str,
    port: u16,
) -> Response {
    let headers = req.headers();
    if headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        != Some(origin)
    {
        return error(StatusCode::FORBIDDEN, "Origin not allowed");
    }
    let Some(key) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|key| valid_key(key))
    else {
        return error(StatusCode::UNAUTHORIZED, "Bumi pairing key required");
    };
    if key
        .bytes()
        .zip(browser_key.bytes())
        .fold(0, |diff, (a, b)| diff | (a ^ b))
        != 0
    {
        return error(StatusCode::UNAUTHORIZED, "Invalid Bumi pairing key");
    }
    let Ok(body) = axum::body::to_bytes(req.into_body(), 8 * 1024).await else {
        return error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Invalid Bumi request body size",
        );
    };
    let Ok(Value::Object(mut body)) = serde_json::from_slice::<Value>(&body) else {
        return error(StatusCode::BAD_REQUEST, "Expected a JSON object");
    };
    let request = if vision {
        let Some(Value::String(prompt)) = body.remove("prompt") else {
            return error(StatusCode::BAD_REQUEST, "Expected a vision prompt");
        };
        if !body.is_empty() || prompt.trim().is_empty() || prompt.chars().count() > 2000 {
            return error(
                StatusCode::BAD_REQUEST,
                "Expected only a prompt of 1 to 2000 characters",
            );
        }
        json!({"kind":"vision", "prompt":prompt})
    } else {
        if !matches!(
            body.get("operation").and_then(Value::as_str),
            Some("start" | "status" | "clarify" | "stop")
        ) || body.keys().any(|key| {
            !matches!(
                key.as_str(),
                "operation" | "taskId" | "command" | "afterTaskId" | "global"
            )
        }) {
            return error(
                StatusCode::BAD_REQUEST,
                "Expected a Bumi classroom control request",
            );
        }
        json!({"kind":"control", "request":body})
    };
    let payload = request.to_string();
    let result = match exchange(port, host_key, &payload, Duration::from_secs(45)).await {
        Ok(value) => value,
        Err(response) => return *response,
    };
    // Only the public result fields cross the desktop boundary.
    let output = if vision && result["text"].is_string() {
        json!({"text":result["text"]})
    } else {
        let Some(status) = result["status"].as_str() else {
            return error(StatusCode::BAD_GATEWAY, "Invalid Bumi desktop response");
        };
        let mut output = json!({"status": status});
        if let Some(message) = result["message"].as_str() {
            output["message"] = json!(message);
        }
        if !vision {
            if let Some(task_id) = result["taskId"].as_str() {
                output["taskId"] = json!(task_id);
            }
        }
        output
    };
    let mut response = json_response(StatusCode::OK, &output);
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

pub(super) async fn exchange(
    port: u16,
    host_key: &str,
    payload: &str,
    deadline: Duration,
) -> Result<Value, Box<Response>> {
    let mut socket = match tokio::time::timeout(
        Duration::from_secs(2),
        TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)),
    )
    .await
    {
        Ok(Ok(socket)) => socket,
        _ => {
            return Err(Box::new(error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Bumi desktop bridge unavailable",
            )))
        }
    };
    let _ = socket.set_nodelay(true);
    let response = tokio::time::timeout(deadline, async {
        let client = *uuid::Uuid::new_v4().as_bytes();
        let mut host = [0; 16];
        let mut tag = [0; 32];
        let handshake = async {
            socket.write_all(&client).await.ok()?;
            socket.read_exact(&mut host).await.ok()?;
            socket.read_exact(&mut tag).await.ok()?;
            verify(auth(host_key, b"hello", &client, &host, b""), &tag).then_some(())
        };
        tokio::time::timeout(Duration::from_secs(2), handshake)
            .await
            .ok()??;
        socket.write_u32(payload.len() as u32).await.ok()?;
        socket.write_all(payload.as_bytes()).await.ok()?;
        socket
            .write_all(auth(host_key, b"request", &client, &host, payload.as_bytes()).as_ref())
            .await
            .ok()?;
        let len = socket.read_u32().await.ok()? as usize;
        if len > 256 * 1024 {
            return None;
        }
        let mut data = vec![0; len];
        socket.read_exact(&mut data).await.ok()?;
        socket.read_exact(&mut tag).await.ok()?;
        if !verify(auth(host_key, b"response", &client, &host, &data), &tag) {
            return None;
        }
        serde_json::from_slice::<Value>(&data).ok()
    })
    .await;
    match response {
        Ok(Some(result)) => Ok(result),
        Ok(None) => Err(Box::new(error(
            StatusCode::BAD_GATEWAY,
            "No Bumi reply. Query the original task ID before retrying a command.",
        ))),
        Err(_) => Err(Box::new(error(
            StatusCode::GATEWAY_TIMEOUT,
            "Bumi timed out. Query the original task ID before retrying a command.",
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn private_vision_requires_pairing_and_returns_only_model_text() {
        let origin = "https://leio.keepwork.com";
        let browser_key = "a".repeat(64);
        let host_key = "b".repeat(64);
        let request = |origin: &str, key: &str, body: Value| {
            Request::builder()
                .method("POST")
                .header(header::ORIGIN, origin)
                .header(header::AUTHORIZATION, format!("Bearer {key}"))
                .body(Body::from(body.to_string()))
                .unwrap()
        };
        let response = forward_configured(
            request(
                "https://other.keepwork.com",
                &browser_key,
                json!({"prompt":"test"}),
            ),
            true,
            origin,
            &browser_key,
            &host_key,
            0,
        )
        .await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let response = forward_configured(
            request(origin, &host_key, json!({"prompt":"test"})),
            true,
            origin,
            &browser_key,
            &host_key,
            0,
        )
        .await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let response = forward_configured(
            request(
                origin,
                &browser_key,
                json!({"prompt":"test", "imageDataUrl":"image"}),
            ),
            true,
            origin,
            &browser_key,
            &host_key,
            0,
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let fixture_key = host_key.clone();
        let fixture = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut client = [0; 16];
            socket.read_exact(&mut client).await.unwrap();
            let host = [1; 16];
            socket.write_all(&host).await.unwrap();
            socket
                .write_all(auth(&fixture_key, b"hello", &client, &host, b"").as_ref())
                .await
                .unwrap();
            let mut data = vec![0; socket.read_u32().await.unwrap() as usize];
            socket.read_exact(&mut data).await.unwrap();
            let mut tag = [0; 32];
            socket.read_exact(&mut tag).await.unwrap();
            assert!(verify(
                auth(&fixture_key, b"request", &client, &host, &data),
                &tag
            ));
            assert_eq!(
                serde_json::from_slice::<Value>(&data).unwrap(),
                json!({"kind":"vision", "prompt":"test"})
            );
            let reply = br#"{"text":"two","imageDataUrl":"fixture"}"#;
            socket.write_u32(reply.len() as u32).await.unwrap();
            socket.write_all(reply).await.unwrap();
            socket
                .write_all(auth(&fixture_key, b"response", &client, &host, reply).as_ref())
                .await
                .unwrap();
        });
        let response = forward_configured(
            request(origin, &browser_key, json!({"prompt":"test"})),
            true,
            origin,
            &browser_key,
            &host_key,
            port,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({"text":"two"})
        );
        fixture.await.unwrap();
    }
}

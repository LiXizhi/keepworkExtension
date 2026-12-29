use super::Manager;
use axum::extract::Request;
use axum::http::{header, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};

pub async fn route(manager: &Manager, req: Request) -> Response {
    let response = if req.method() != "POST" {
        Err((405, "method-not-allowed".to_string()))
    } else if req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_none_or(|s| s.split(';').next().unwrap_or("").trim() != "application/json")
    {
        Err((415, "json-required".into()))
    } else {
        match axum::body::to_bytes(req.into_body(), 32768).await {
            Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                Ok(body) => manager.execute(body).await.map_err(|reason| (400, reason)),
                Err(_) => Err((400, "invalid-request".into())),
            },
            Err(_) => Err((413, "payload-too-large".into())),
        }
    };
    let (status, value) = match response {
        Ok(value) => (StatusCode::OK, value),
        Err((status, reason)) => (
            StatusCode::from_u16(status).unwrap(),
            json!({"ok":false,"error":reason}),
        ),
    };
    let mut response = crate::http::json_response(status, &value);
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response
}

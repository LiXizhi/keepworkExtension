//! Vision input is ephemeral. Only the isolated task's text, image count and
//! answer may be persisted. No tool loop or external URL can consume these bytes.
use super::{model::call_model_turn, store::ModelRequest, *};
use base64::{engine::general_purpose::STANDARD, Engine};

pub(super) const MAX_BODY_WITH_IMAGES: usize = 12 * 1024 * 1024;
const MAX_IMAGE: usize = 5 * 1024 * 1024;

pub(super) fn parse(input: &Value) -> Result<Vec<String>, PersonaError> {
    let Some(raw) = input.get("images") else {
        return Ok(Vec::new());
    };
    if input["contextMode"] != "isolated" {
        return Err(PersonaError::unsupported("图片仅支持独立分身任务"));
    }
    let urls = raw
        .as_array()
        .filter(|v| (1..=4).contains(&v.len()))
        .ok_or_else(|| PersonaError::bad("请选择 1 至 4 张图片"))?;
    let mut total = 0;
    let invalid = || {
        PersonaError::bad(
            "请使用有效的 PNG、JPEG、GIF 或 WebP 图片，单张最大 5 MiB，合计最大 8 MiB",
        )
    };
    urls.iter()
        .map(|value| {
            let url = value.as_str().ok_or_else(invalid)?;
            let (mime, data) = url
                .strip_prefix("data:")
                .and_then(|s| s.split_once(";base64,"))
                .filter(|(_, data)| data.len() <= MAX_IMAGE.div_ceil(3) * 4)
                .ok_or_else(invalid)?;
            let bytes = STANDARD.decode(data).map_err(|_| invalid())?;
            total += bytes.len();
            if bytes.len() > MAX_IMAGE
                || total > 8 * 1024 * 1024
                || crate::messaging::raster_type(&bytes) != Some(mime)
            {
                return Err(invalid());
            }
            Ok(url.to_owned())
        })
        .collect()
}

pub(super) async fn answer(
    client: AichatClient,
    prepared: ModelRequest,
    images: Vec<String>,
    cancel: &mut tokio::sync::watch::Receiver<bool>,
) -> Result<String, String> {
    let mut parts = vec![json!({"type":"text","text":prepared.text})];
    parts.extend(
        images
            .into_iter()
            .map(|url| json!({"type":"image_url","image_url":{"url":url}})),
    );
    let messages = vec![
        json!({"role":"system","content":prepared.system}),
        json!({"role":"user","content":parts}),
    ];
    let turn = call_model_turn(client, prepared.model, messages, None, cancel, None).await?;
    if turn.tool_stop || !turn.tool_calls.is_empty() || turn.content.trim().is_empty() {
        return Err("看图任务未返回可用的回复".into());
    }
    Ok(turn.content)
}

#[cfg(test)]
mod tests {
    use super::*;
    const PNG:&str="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    #[tokio::test]
    async fn isolated_images_reach_model_without_tools_or_prior_history() {
        assert!(parse(&json!({"images":[PNG]})).is_err());
        for invalid in [
            json!([]),
            json!(vec![PNG; 5]),
            json!(["https://example.org/"]),
            json!(["data:image/png;base64,YQ=="]),
        ] {
            assert!(parse(&json!({"contextMode":"isolated","images":invalid})).is_err());
        }
        let images = parse(&json!({"contextMode":"isolated","images":[PNG]})).unwrap();
        let client: AichatClient =
            serde_json::from_value(json!({"url":"","token":"fixture","baseURL":"","seenAt":0}))
                .unwrap();
        let prepared = ModelRequest {
            brain_root: None,
            system: "system".into(),
            history: vec![("user".into(), "old".into())],
            text: "caption".into(),
            model: "vision".into(),
        };
        let (_tx, mut cancel) = tokio::sync::watch::channel(false);
        let response = MODEL_FIXTURE.scope(|payload|{
            assert!(payload.get("localTools").is_none());
            assert_eq!(payload["messages"].as_array().unwrap().len(),2);
            assert_eq!(payload["messages"][1]["content"],json!([{"type":"text","text":"caption"},{"type":"image_url","image_url":{"url":PNG}}]));
            json!({"result":"image answer"})
        },answer(client,prepared,images,&mut cancel)).await.unwrap();
        assert_eq!(response, "image answer");
    }
}

//! Loopback-only discovery of local open-source AI model runtimes (Ollama,
//! LM Studio, vLLM, llama.cpp, SGLang, Jan, and explicit loopback overrides),
//! open-source model family classification, and static OpenAI-compatible cloud
//! provider presets.

use futures_util::future::join_all;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const OPEN_SOURCE_MODELS_API: &str = "v1";

const PROBE_TIMEOUT: Duration = Duration::from_millis(900);
const PROBE_BODY_LIMIT: usize = 1_000_000;
const MAX_RUNTIME_MODELS: usize = 200;
const CACHE_TTL: Duration = Duration::from_secs(15);

#[derive(Clone)]
struct ProbeSpec {
    id: String,
    name: String,
    base_url: String,
    ollama_origin: Option<String>,
}

struct Cached {
    at: Instant,
    key: String,
    snapshot: Value,
}

static CACHE: Mutex<Option<Cached>> = Mutex::new(None);

pub(super) fn is_loopback_http_url(raw: &str) -> bool {
    if raw.trim().is_empty()
        || raw
            .bytes()
            .any(|b| b < 32 || matches!(b, 127 | b'{' | b'}'))
        || raw.contains(['?', '#', '\\'])
    {
        return false;
    }
    let Ok(parsed) = url::Url::parse(raw) else {
        return false;
    };
    if parsed.scheme() != "http" || !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    matches!(
        parsed.host_str().map(str::to_ascii_lowercase).as_deref(),
        Some("127.0.0.1" | "localhost" | "::1" | "[::1]")
    )
}

fn normalize_loopback_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if trimmed.to_ascii_lowercase().starts_with("http://")
        || trimmed.to_ascii_lowercase().starts_with("https://")
    {
        trimmed.to_owned()
    } else {
        format!("http://{trimmed}")
    };
    if !is_loopback_http_url(&candidate) {
        return None;
    }
    let parsed = url::Url::parse(&candidate).ok()?;
    Some(parsed.as_str().trim_end_matches('/').to_owned())
}

fn valid_model_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 200
        && (bytes[0].is_ascii_alphanumeric() || b"@._~+-".contains(&bytes[0]))
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"@._:/~+=-".contains(b))
        && !matches!(id, "constructor" | "prototype" | "__proto__")
}

fn clean_text(value: Option<&Value>, max_len: usize) -> Option<String> {
    let text = value?
        .as_str()?
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '{' | '}'))
        .collect::<String>();
    let trimmed = text.trim();
    (!trimmed.is_empty() && trimmed.len() <= max_len).then(|| trimmed.to_owned())
}

pub(super) fn classify_open_source_model(
    id: &str,
    hint_family: Option<&str>,
) -> (&'static str, Vec<&'static str>) {
    let lower = format!("{} {}", id, hint_family.unwrap_or("")).to_ascii_lowercase();
    let family = if lower.contains("deepseek") {
        "deepseek"
    } else if lower.contains("qwen") || lower.contains("qwq") {
        "qwen"
    } else if lower.contains("llama") {
        "llama"
    } else if lower.contains("gemma") {
        "gemma"
    } else if lower.contains("mistral")
        || lower.contains("mixtral")
        || lower.contains("codestral")
        || lower.contains("devstral")
        || lower.contains("pixtral")
    {
        "mistral"
    } else if lower.contains("glm") || lower.contains("chatglm") {
        "glm"
    } else if lower.contains("kimi") || lower.contains("moonshot") {
        "kimi"
    } else if lower.contains("minimax") {
        "minimax"
    } else if lower.starts_with("phi")
        || lower.contains("/phi")
        || lower.contains("-phi")
        || lower.contains(" phi")
    {
        "phi"
    } else if lower.starts_with("yi-")
        || lower.starts_with("yi_")
        || lower.contains("/yi-")
        || lower.contains(" yi-")
    {
        "yi"
    } else if lower.contains("internlm") {
        "internlm"
    } else if lower.contains("baichuan") {
        "baichuan"
    } else if lower.contains("starcoder") {
        "starcoder"
    } else if lower.contains("gpt-oss") {
        "gpt-oss"
    } else {
        "other"
    };

    let id_lower = id.to_ascii_lowercase();
    let tokens: Vec<&str> = id_lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    let mut capabilities = Vec::new();
    if tokens
        .iter()
        .any(|t| matches!(*t, "r1" | "qwq" | "reasoner" | "thinking"))
        || id_lower.contains("-r1")
    {
        capabilities.push("reasoning");
    }
    if id_lower.contains("coder")
        || id_lower.contains("codestral")
        || id_lower.contains("devstral")
        || id_lower.contains("starcoder")
        || tokens.contains(&"code")
    {
        capabilities.push("coding");
    }
    if tokens
        .iter()
        .any(|t| matches!(*t, "vl" | "vision" | "llava" | "pixtral"))
        || id_lower.contains("minicpm-v")
        || id_lower.contains("qwen2.5vl")
        || id_lower.contains("qwen3-vl")
    {
        capabilities.push("vision");
    }
    (family, capabilities)
}

fn cloud_presets() -> Value {
    json!([
        {
            "id": "deepseek",
            "name": "DeepSeek",
            "baseUrl": "https://api.deepseek.com/v1",
            "family": "deepseek",
            "requiresApiKey": true,
            "sampleModels": ["deepseek-chat", "deepseek-reasoner"]
        },
        {
            "id": "qwen-dashscope",
            "name": "Qwen (DashScope)",
            "baseUrl": "https://dashscope.aliyuncs.com/compatible-mode/v1",
            "family": "qwen",
            "requiresApiKey": true,
            "sampleModels": ["qwen3-coder-plus", "qwen-max", "qwq-plus"]
        },
        {
            "id": "zhipu-glm",
            "name": "Zhipu GLM",
            "baseUrl": "https://open.bigmodel.cn/api/paas/v4",
            "family": "glm",
            "requiresApiKey": true,
            "sampleModels": ["glm-4.5", "glm-4-plus"]
        },
        {
            "id": "moonshot-kimi",
            "name": "Moonshot Kimi",
            "baseUrl": "https://api.moonshot.cn/v1",
            "family": "kimi",
            "requiresApiKey": true,
            "sampleModels": ["kimi-k2-0711-preview"]
        },
        {
            "id": "minimax",
            "name": "MiniMax",
            "baseUrl": "https://api.minimaxi.com/v1",
            "family": "minimax",
            "requiresApiKey": true,
            "sampleModels": ["MiniMax-M1"]
        },
        {
            "id": "siliconflow",
            "name": "SiliconFlow",
            "baseUrl": "https://api.siliconflow.cn/v1",
            "family": "multi",
            "requiresApiKey": true,
            "sampleModels": ["deepseek-ai/DeepSeek-V3", "deepseek-ai/DeepSeek-R1", "Qwen/Qwen3-235B-A22B"]
        },
        {
            "id": "openrouter",
            "name": "OpenRouter",
            "baseUrl": "https://openrouter.ai/api/v1",
            "family": "multi",
            "requiresApiKey": true,
            "sampleModels": ["deepseek/deepseek-chat", "meta-llama/llama-4-maverick", "google/gemma-3-27b-it", "mistralai/devstral-small"]
        },
        {
            "id": "groq",
            "name": "Groq",
            "baseUrl": "https://api.groq.com/openai/v1",
            "family": "multi",
            "requiresApiKey": true,
            "sampleModels": ["llama-3.3-70b-versatile", "qwen-qwq-32b"]
        },
        {
            "id": "together",
            "name": "Together AI",
            "baseUrl": "https://api.together.xyz/v1",
            "family": "multi",
            "requiresApiKey": true,
            "sampleModels": ["deepseek-ai/DeepSeek-V3", "meta-llama/Llama-3.3-70B-Instruct-Turbo"]
        }
    ])
}

fn default_probes() -> Vec<ProbeSpec> {
    let ollama_origin = std::env::var("OLLAMA_HOST")
        .ok()
        .and_then(|raw| normalize_loopback_url(&raw))
        .map(|u| {
            u.strip_suffix("/v1")
                .or_else(|| u.strip_suffix("/V1"))
                .unwrap_or(&u)
                .to_owned()
        })
        .unwrap_or_else(|| "http://127.0.0.1:11434".to_owned());

    let mut specs = vec![
        ProbeSpec {
            id: "ollama".into(),
            name: "Ollama".into(),
            base_url: format!("{ollama_origin}/v1"),
            ollama_origin: Some(ollama_origin),
        },
        ProbeSpec {
            id: "lmstudio".into(),
            name: "LM Studio".into(),
            base_url: "http://127.0.0.1:1234/v1".into(),
            ollama_origin: None,
        },
        ProbeSpec {
            id: "vllm".into(),
            name: "vLLM".into(),
            base_url: "http://127.0.0.1:8000/v1".into(),
            ollama_origin: None,
        },
        ProbeSpec {
            id: "llamacpp".into(),
            name: "llama.cpp".into(),
            base_url: "http://127.0.0.1:8080/v1".into(),
            ollama_origin: None,
        },
        ProbeSpec {
            id: "sglang".into(),
            name: "SGLang".into(),
            base_url: "http://127.0.0.1:30000/v1".into(),
            ollama_origin: None,
        },
        ProbeSpec {
            id: "jan".into(),
            name: "Jan".into(),
            base_url: "http://127.0.0.1:1337/v1".into(),
            ollama_origin: None,
        },
    ];

    let mut seen: HashSet<String> = specs
        .iter()
        .map(|s| s.base_url.to_ascii_lowercase())
        .collect();
    let mut add_custom = |raw_id: &str, raw_name: &str, raw_url: &str| {
        let Some(normalized) = normalize_loopback_url(raw_url) else {
            return;
        };
        let lower = normalized.to_ascii_lowercase();
        if !seen.insert(lower) {
            return;
        }
        let cleaned_id: String = raw_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            .take(40)
            .collect();
        let id = if cleaned_id.is_empty() {
            format!("custom-{}", specs.len() + 1)
        } else {
            cleaned_id
        };
        let name: String = raw_name.trim().chars().take(60).collect();
        specs.push(ProbeSpec {
            id: id.clone(),
            name: if name.is_empty() { id } else { name },
            base_url: normalized,
            ollama_origin: None,
        });
    };

    if let Ok(raw) = std::env::var("BAIFAN_LOCAL_OPENAI_URL") {
        add_custom("local-openai", "Local OpenAI", &raw);
    }
    if let Ok(raw) = std::env::var("KEEPWORK_LOCAL_MODEL_ENDPOINTS") {
        for (i, entry) in raw
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .take(8)
            .enumerate()
        {
            if let Some((label, url)) = entry.split_once('=') {
                if !label.contains("://") {
                    add_custom(&label.trim().to_ascii_lowercase(), label.trim(), url);
                    continue;
                }
            }
            add_custom(
                &format!("custom-{}", i + 1),
                &format!("Local Runtime {}", i + 1),
                entry,
            );
        }
    }
    specs
}

enum FetchResult {
    Ok(Value),
    Timeout,
    Unreachable,
    HttpError(u16),
}

async fn fetch_json_bounded(client: &reqwest::Client, url: &str) -> FetchResult {
    let mut response = match client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(err) => {
            return if err.is_timeout() {
                FetchResult::Timeout
            } else {
                FetchResult::Unreachable
            };
        }
    };
    let status = response.status();
    if !status.is_success() {
        return FetchResult::HttpError(status.as_u16());
    }
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if body.len() + chunk.len() > PROBE_BODY_LIMIT {
                    return FetchResult::HttpError(413);
                }
                body.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(_) => return FetchResult::HttpError(502),
        }
    }
    match serde_json::from_slice::<Value>(&body) {
        Ok(value) => FetchResult::Ok(value),
        Err(_) => FetchResult::HttpError(502),
    }
}

fn parse_models(payload: &Value, spec: &ProbeSpec) -> Vec<Value> {
    let rows = payload
        .as_array()
        .or_else(|| payload.get("data").and_then(Value::as_array))
        .or_else(|| payload.get("models").and_then(Value::as_array));
    let Some(rows) = rows else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for row in rows {
        let id = row
            .as_str()
            .or_else(|| row.get("id").and_then(Value::as_str))
            .or_else(|| row.get("model").and_then(Value::as_str))
            .or_else(|| row.get("name").and_then(Value::as_str));
        let Some(id) = id.filter(|s| valid_model_id(s)) else {
            continue;
        };
        if !seen.insert(id.to_owned()) {
            continue;
        }
        let name = clean_text(
            row.get("name")
                .or_else(|| row.get("display_name"))
                .or_else(|| row.get("displayName")),
            200,
        )
        .unwrap_or_else(|| id.to_owned());
        let hint_family = clean_text(row.get("details").and_then(|d| d.get("family")), 80);
        let (family, capabilities) = classify_open_source_model(id, hint_family.as_deref());
        let mut entry = json!({
            "id": id,
            "name": name,
            "family": family,
            "capabilities": capabilities,
            "runtimeId": spec.id,
            "runtimeName": spec.name,
            "baseUrl": spec.base_url,
        });
        if let Some(size) = clean_text(row.get("details").and_then(|d| d.get("parameter_size")), 40)
        {
            entry["parameterSize"] = json!(size);
        }
        if let Some(quant) = clean_text(
            row.get("details").and_then(|d| d.get("quantization_level")),
            40,
        ) {
            entry["quantization"] = json!(quant);
        }
        out.push(entry);
        if out.len() >= MAX_RUNTIME_MODELS {
            break;
        }
    }
    out
}

async fn probe_runtime(client: &reqwest::Client, spec: ProbeSpec) -> (Value, Vec<Value>) {
    if let Some(origin) = &spec.ollama_origin {
        if let FetchResult::Ok(payload) =
            fetch_json_bounded(client, &format!("{origin}/api/tags")).await
        {
            if payload.get("models").is_some_and(Value::is_array) {
                let models = parse_models(&payload, &spec);
                let status = if models.is_empty() { "empty" } else { "ok" };
                let runtime = json!({
                    "id": spec.id,
                    "name": spec.name,
                    "baseUrl": spec.base_url,
                    "available": true,
                    "status": status,
                    "requiresApiKey": false,
                    "models": models,
                });
                return (runtime, models);
            }
        }
    }
    match fetch_json_bounded(client, &format!("{}/models", spec.base_url)).await {
        FetchResult::Ok(payload) => {
            let models = parse_models(&payload, &spec);
            let status = if models.is_empty() { "empty" } else { "ok" };
            let runtime = json!({
                "id": spec.id,
                "name": spec.name,
                "baseUrl": spec.base_url,
                "available": true,
                "status": status,
                "requiresApiKey": false,
                "models": models,
            });
            (runtime, models)
        }
        FetchResult::Timeout => (
            json!({
                "id": spec.id,
                "name": spec.name,
                "baseUrl": spec.base_url,
                "available": false,
                "status": "timeout",
                "requiresApiKey": false,
                "models": [],
            }),
            Vec::new(),
        ),
        FetchResult::Unreachable => (
            json!({
                "id": spec.id,
                "name": spec.name,
                "baseUrl": spec.base_url,
                "available": false,
                "status": "unreachable",
                "requiresApiKey": false,
                "models": [],
            }),
            Vec::new(),
        ),
        FetchResult::HttpError(code) => (
            json!({
                "id": spec.id,
                "name": spec.name,
                "baseUrl": spec.base_url,
                "available": false,
                "status": "error",
                "requiresApiKey": false,
                "models": [],
                "message": format!("HTTP {code}"),
            }),
            Vec::new(),
        ),
    }
}

fn env_cache_key() -> String {
    format!(
        "{}|{}|{}",
        std::env::var("OLLAMA_HOST").unwrap_or_default(),
        std::env::var("BAIFAN_LOCAL_OPENAI_URL").unwrap_or_default(),
        std::env::var("KEEPWORK_LOCAL_MODEL_ENDPOINTS").unwrap_or_default()
    )
}

pub(super) async fn discover(refresh: bool) -> Result<Value, String> {
    let key = env_cache_key();
    if !refresh {
        if let Ok(guard) = CACHE.lock() {
            if let Some(entry) = guard.as_ref() {
                if entry.key == key && entry.at.elapsed() < CACHE_TTL {
                    return Ok(entry.snapshot.clone());
                }
            }
        }
    }
    let client = reqwest::Client::builder()
        .timeout(PROBE_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "Could not initialize local model discovery client".to_string())?;
    let specs = default_probes();
    let results = join_all(specs.into_iter().map(|spec| probe_runtime(&client, spec))).await;
    let mut runtimes = Vec::with_capacity(results.len());
    let mut models = Vec::new();
    for (runtime, runtime_models) in results {
        runtimes.push(runtime);
        models.extend(runtime_models);
    }
    let snapshot = json!({
        "version": 1,
        "runtimes": runtimes,
        "models": models,
        "presets": cloud_presets(),
    });
    if let Ok(mut guard) = CACHE.lock() {
        *guard = Some(Cached {
            at: Instant::now(),
            key,
            snapshot: snapshot.clone(),
        });
    }
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_validation_blocks_remote_and_credentialed_urls() {
        assert!(is_loopback_http_url("http://127.0.0.1:11434/v1"));
        assert!(is_loopback_http_url("http://localhost:1234/v1"));
        assert!(is_loopback_http_url("http://[::1]:8000/v1"));
        assert!(!is_loopback_http_url("https://api.deepseek.com/v1"));
        assert!(!is_loopback_http_url("http://192.168.1.5:11434/v1"));
        assert!(!is_loopback_http_url("http://user:pass@127.0.0.1:11434/v1"));
        assert!(!is_loopback_http_url("http://127.0.0.1:11434/v1?x=1"));
    }

    #[test]
    fn model_classifier_identifies_open_source_families_and_capabilities() {
        assert_eq!(
            classify_open_source_model("deepseek-r1:14b", None),
            ("deepseek", vec!["reasoning"])
        );
        assert_eq!(
            classify_open_source_model("qwen2.5-coder:32b", None),
            ("qwen", vec!["coding"])
        );
        assert_eq!(
            classify_open_source_model("Qwen/Qwen2.5-VL-72B-Instruct", None),
            ("qwen", vec!["vision"])
        );
        assert_eq!(
            classify_open_source_model("meta-llama/Llama-4-Maverick", None),
            ("llama", vec![])
        );
        assert_eq!(
            classify_open_source_model("mistralai/devstral-small", None),
            ("mistral", vec!["coding"])
        );
        assert_eq!(classify_open_source_model("glm-4.5", None), ("glm", vec![]));
    }
}

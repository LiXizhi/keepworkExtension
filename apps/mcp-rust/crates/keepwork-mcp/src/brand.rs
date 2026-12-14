//! Compile-time brand & endpoint configuration loaded from the repository root
//! `brand.config.json`, with strictly validated runtime environment overrides.

use serde::Deserialize;
use std::sync::OnceLock;
use url::Url;

include!(concat!(env!("OUT_DIR"), "/brand_consts.rs"));

const RAW_BRAND_CONFIG: &str = include_str!("../../../../../brand.config.json");

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrandConfig {
    pub brand: BrandSection,
    pub web: WebSection,
    pub api: ApiSection,
    pub cdn: CdnSection,
    pub local: LocalSection,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrandSection {
    pub id: String,
    pub display_name: String,
    pub url_scheme: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSection {
    pub chat_entry_url: String,
    pub allowed_origins: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiSection {
    pub default_base_url: String,
    pub allowed_origins: Vec<String>,
    pub default_model: String,
    pub model_protocol: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CdnSection {
    pub origin: String,
    pub xterm_base_url: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSection {
    pub mcp_port: u16,
    pub local_model_port: u16,
    pub mcp_home_dir_name: String,
    pub mcp_service_name: String,
    pub mcp_runtime_product: String,
}

static CONFIG: OnceLock<BrandConfig> = OnceLock::new();

pub fn config() -> &'static BrandConfig {
    CONFIG.get_or_init(|| {
        serde_json::from_str(RAW_BRAND_CONFIG).expect("brand.config.json must be valid JSON")
    })
}

pub fn mcp_port() -> u16 {
    config().local.mcp_port
}

pub fn mcp_home_dir_name() -> &'static str {
    &config().local.mcp_home_dir_name
}

pub fn mcp_service_name() -> &'static str {
    &config().local.mcp_service_name
}

pub fn mcp_runtime_product() -> &'static str {
    &config().local.mcp_runtime_product
}

pub fn chat_entry_url() -> &'static str {
    &config().web.chat_entry_url
}

pub fn chat_origin() -> String {
    Url::parse(chat_entry_url())
        .map(|u| u.origin().ascii_serialization())
        .unwrap_or_default()
}

pub fn default_api_base_url() -> &'static str {
    &config().api.default_base_url
}

pub fn default_model() -> &'static str {
    &config().api.default_model
}

pub fn model_protocol() -> &'static str {
    &config().api.model_protocol
}

pub fn xterm_base_url() -> &'static str {
    &config().cdn.xterm_base_url
}

fn env_origins(key: &str) -> Vec<String> {
    std::env::var(key)
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter_map(|raw| {
            let parsed = Url::parse(raw).ok()?;
            if !parsed.username().is_empty() || parsed.password().is_some() {
                return None;
            }
            match parsed.scheme() {
                "https" => Some(parsed.origin().ascii_serialization()),
                "http" if matches!(parsed.host_str(), Some("localhost" | "127.0.0.1")) => {
                    Some(parsed.origin().ascii_serialization())
                }
                _ => None,
            }
        })
        .collect()
}

fn canonical_origin(raw: &str) -> Option<(Url, String)> {
    let parsed = Url::parse(raw).ok()?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let origin = parsed.origin().ascii_serialization();
    if origin != raw {
        return None;
    }
    Some((parsed, origin))
}

/// Exact origin allowlist for CORS and presence checks. Never allows wildcards.
pub fn web_origin_allowed(origin: &str) -> bool {
    let Some((parsed, canonical)) = canonical_origin(origin) else {
        return false;
    };
    if parsed.scheme() == "http" && matches!(parsed.host_str(), Some("localhost" | "127.0.0.1")) {
        return true;
    }
    if parsed.scheme() == "https" && matches!(parsed.host_str(), Some("localhost" | "127.0.0.1")) {
        return true;
    }
    if parsed.scheme() != "https" {
        return false;
    }
    let cfg = config();
    if cfg.web.allowed_origins.iter().any(|o| o == &canonical) || cfg.cdn.origin == canonical {
        return true;
    }
    env_origins("BAIFAN_ALLOWED_ORIGINS")
        .iter()
        .any(|o| o == &canonical)
}

/// Strict presence origin check: only HTTPS configured web/CDN origins or HTTP loopback.
pub fn presence_origin_allowed(origin: &str) -> bool {
    let Some((parsed, canonical)) = canonical_origin(origin) else {
        return false;
    };
    if parsed.scheme() == "http" && matches!(parsed.host_str(), Some("localhost" | "127.0.0.1")) {
        return true;
    }
    if parsed.scheme() != "https" {
        return false;
    }
    let cfg = config();
    if cfg.web.allowed_origins.iter().any(|o| o == &canonical) || cfg.cdn.origin == canonical {
        return true;
    }
    env_origins("BAIFAN_ALLOWED_ORIGINS")
        .iter()
        .any(|o| o == &canonical)
}

/// Validates an API base URL against `brand.config.json` (`api.allowedOrigins`)
/// plus optional `BAIFAN_API_ORIGINS` overrides.
pub fn api_origin_allowed(url: &Url) -> bool {
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    let canonical = url.origin().ascii_serialization();
    if url.scheme() == "https" {
        let cfg = config();
        if cfg.api.allowed_origins.iter().any(|o| o == &canonical) {
            return true;
        }
    }
    env_origins("BAIFAN_API_ORIGINS")
        .iter()
        .any(|o| o == &canonical)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brand_config_isolates_port_home_and_origins() {
        let cfg = config();
        assert_eq!(cfg.brand.id, "baifan");
        assert_eq!(mcp_port(), DEFAULT_PORT);
        assert_eq!(mcp_service_name(), SERVER_NAME);
        assert_eq!(mcp_runtime_product(), RUNTIME_PRODUCT);
        assert!(!mcp_home_dir_name().is_empty());
        assert!(web_origin_allowed(&chat_origin()));
        assert!(web_origin_allowed(&cfg.cdn.origin));
        assert!(web_origin_allowed("http://127.0.0.1:3000"));
        assert!(web_origin_allowed("http://localhost:5173"));
        assert!(!web_origin_allowed("https://evil.example"));
        if !cfg
            .web
            .allowed_origins
            .iter()
            .any(|o| o == "https://keepwork.com")
        {
            assert!(!web_origin_allowed("https://keepwork.com"));
        }
        assert!(!presence_origin_allowed("https://evil.example"));
        assert!(api_origin_allowed(
            &Url::parse(default_api_base_url()).unwrap()
        ));
        assert!(!api_origin_allowed(
            &Url::parse("https://evil.example/v1").unwrap()
        ));
    }
}

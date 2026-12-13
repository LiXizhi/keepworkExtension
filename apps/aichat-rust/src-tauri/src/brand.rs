//! Shared compile-time brand & endpoint configuration loaded from the
//! repository root `brand.config.json`.
//!
//! Uses only `std`, `serde_json::Value`, and `url` so it compiles identically
//! inside both `apps/aichat-rust` and `apps/ai-pet-mobile-rust` without extra
//! proc-macro dependencies.

use serde_json::Value;
use std::sync::OnceLock;
use url::Url;

include!(concat!(env!("OUT_DIR"), "/brand_consts.rs"));

const RAW_BRAND_CONFIG: &str = include_str!("../../../../brand.config.json");

#[derive(Debug)]
pub struct BrandConfig {
    pub brand_id: String,
    pub display_name: String,
    pub display_name_en: String,
    pub tray_title: String,
    pub hide_origin_in_ui: bool,
    pub desktop_identifier: String,
    pub url_scheme: String,
    pub desktop_profile_dir: String,
    pub desktop_profile_dir_dev: String,
    pub chat_entry_url: String,
    pub web_allowed_origins: Vec<String>,
    pub auth_popup_paths: Vec<String>,
    pub auth_popup_hosts: Vec<String>,
    pub cdn_origin: String,
    pub cdn_host: String,
    pub desktop_feed_base: String,
    pub mcp_rust_feed_base: String,
    pub mcp_node_feed_base: String,
    pub app_icon_config_url: String,
    pub desktop_auto_update_enabled: bool,
    pub desktop_manual_download_url: String,
    pub speech_endpoint: String,
    pub mcp_port: u16,
    pub local_model_port: u16,
    pub mcp_home_dir_name: String,
    pub mcp_service_name: String,
    pub mcp_runtime_product: String,
    pub desktop_client_product: String,
    pub local_model_service_name: String,
}

fn req_str(root: &Value, pointer: &str) -> String {
    root.pointer(pointer)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| panic!("brand.config.json missing string at {pointer}"))
        .to_string()
}

fn req_str_vec(root: &Value, pointer: &str) -> Vec<String> {
    root.pointer(pointer)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_else(|| panic!("brand.config.json missing array at {pointer}"))
}

fn opt_str(root: &Value, pointer: &str, fallback: &str) -> String {
    root.pointer(pointer)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

fn opt_str_allow_empty(root: &Value, pointer: &str) -> String {
    root.pointer(pointer)
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string()
}

fn opt_bool(root: &Value, pointer: &str, fallback: bool) -> bool {
    root.pointer(pointer)
        .and_then(Value::as_bool)
        .unwrap_or(fallback)
}

fn req_u16(root: &Value, pointer: &str) -> u16 {
    root.pointer(pointer)
        .and_then(Value::as_u64)
        .and_then(|n| u16::try_from(n).ok())
        .filter(|n| *n >= 1024)
        .unwrap_or_else(|| panic!("brand.config.json missing valid port at {pointer}"))
}

static CONFIG: OnceLock<BrandConfig> = OnceLock::new();

pub fn config() -> &'static BrandConfig {
    CONFIG.get_or_init(|| {
        let root: Value =
            serde_json::from_str(RAW_BRAND_CONFIG).expect("brand.config.json must be valid JSON");
        let cdn_origin = req_str(&root, "/cdn/origin");
        let cdn_host = Url::parse(&cdn_origin)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .expect("brand.config.json cdn.origin must have host");
        BrandConfig {
            brand_id: req_str(&root, "/brand/id"),
            display_name: req_str(&root, "/brand/displayName"),
            display_name_en: opt_str(&root, "/brand/displayNameEn", "Baifan"),
            tray_title: req_str(&root, "/brand/trayTitle"),
            hide_origin_in_ui: opt_bool(&root, "/brand/hideOriginInUi", true),
            desktop_identifier: req_str(&root, "/brand/desktopIdentifier"),
            url_scheme: req_str(&root, "/brand/urlScheme"),
            desktop_profile_dir: req_str(&root, "/brand/desktopProfileDir"),
            desktop_profile_dir_dev: req_str(&root, "/brand/desktopProfileDirDev"),
            chat_entry_url: req_str(&root, "/web/chatEntryUrl"),
            web_allowed_origins: req_str_vec(&root, "/web/allowedOrigins"),
            auth_popup_paths: req_str_vec(&root, "/web/authPopupPaths"),
            auth_popup_hosts: req_str_vec(&root, "/web/authPopupHosts"),
            cdn_origin,
            cdn_host,
            desktop_feed_base: req_str(&root, "/cdn/desktopFeedBase"),
            mcp_rust_feed_base: req_str(&root, "/cdn/mcpRustFeedBase"),
            mcp_node_feed_base: req_str(&root, "/cdn/mcpNodeFeedBase"),
            app_icon_config_url: req_str(&root, "/cdn/appIconConfigUrl"),
            desktop_auto_update_enabled: opt_bool(
                &root,
                "/updates/desktopAutoUpdateEnabled",
                false,
            ),
            desktop_manual_download_url: opt_str_allow_empty(
                &root,
                "/updates/desktopManualDownloadUrl",
            ),
            speech_endpoint: req_str(&root, "/speech/endpoint"),
            mcp_port: req_u16(&root, "/local/mcpPort"),
            local_model_port: req_u16(&root, "/local/localModelPort"),
            mcp_home_dir_name: req_str(&root, "/local/mcpHomeDirName"),
            mcp_service_name: req_str(&root, "/local/mcpServiceName"),
            mcp_runtime_product: req_str(&root, "/local/mcpRuntimeProduct"),
            desktop_client_product: req_str(&root, "/local/desktopClientProduct"),
            local_model_service_name: req_str(&root, "/local/localModelServiceName"),
        }
    })
}

pub fn display_name() -> &'static str {
    &config().display_name
}

pub fn display_name_en() -> &'static str {
    &config().display_name_en
}

pub fn hide_origin_in_ui() -> bool {
    config().hide_origin_in_ui
}

pub fn desktop_auto_update_enabled() -> bool {
    config().desktop_auto_update_enabled
}

pub fn desktop_manual_download_url() -> &'static str {
    &config().desktop_manual_download_url
}

pub fn chat_entry_url() -> &'static str {
    &config().chat_entry_url
}

pub fn cdn_host() -> &'static str {
    &config().cdn_host
}

pub fn mcp_port() -> u16 {
    config().mcp_port
}

pub fn local_model_port() -> u16 {
    config().local_model_port
}

pub fn mcp_home_dir_name() -> &'static str {
    &config().mcp_home_dir_name
}

pub fn mcp_service_name() -> &'static str {
    &config().mcp_service_name
}

pub fn mcp_runtime_product() -> &'static str {
    &config().mcp_runtime_product
}

pub fn desktop_client_product() -> &'static str {
    &config().desktop_client_product
}

pub fn local_model_service_name() -> &'static str {
    &config().local_model_service_name
}

pub fn url_scheme() -> &'static str {
    &config().url_scheme
}

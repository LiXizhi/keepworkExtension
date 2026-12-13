//! Zero-dependency code generator that converts repository-root `brand.config.json`
//! into compile-time Rust constants in `OUT_DIR/brand_consts.rs`.

use std::fs;
use std::path::Path;

#[allow(dead_code)]
pub struct GeneratedBrand {
    pub mcp_port: u16,
    pub chat_entry_url: String,
}

fn extract_str(raw: &str, key: &str) -> String {
    let needle = format!("\"{key}\"");
    let start = raw
        .find(&needle)
        .unwrap_or_else(|| panic!("brand.config.json missing key \"{key}\""))
        + needle.len();
    let rest = raw[start..]
        .trim_start()
        .strip_prefix(':')
        .unwrap_or_else(|| panic!("brand.config.json missing ':' after \"{key}\""))
        .trim_start()
        .strip_prefix('"')
        .unwrap_or_else(|| panic!("brand.config.json expected string for \"{key}\""));
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => return out,
            '\\' => {
                if let Some(esc) = chars.next() {
                    out.push(esc);
                }
            }
            _ => out.push(ch),
        }
    }
    panic!("brand.config.json unterminated string for \"{key}\"")
}

fn extract_u16(raw: &str, key: &str) -> u16 {
    let needle = format!("\"{key}\"");
    let start = raw
        .find(&needle)
        .unwrap_or_else(|| panic!("brand.config.json missing key \"{key}\""))
        + needle.len();
    let rest = raw[start..]
        .trim_start()
        .strip_prefix(':')
        .unwrap_or_else(|| panic!("brand.config.json missing ':' after \"{key}\""))
        .trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits
        .parse::<u16>()
        .unwrap_or_else(|_| panic!("brand.config.json expected u16 for \"{key}\""))
}

pub fn generate(brand_json_path: &Path, out_dir: &Path) -> GeneratedBrand {
    println!("cargo:rerun-if-changed={}", brand_json_path.display());
    let raw = fs::read_to_string(brand_json_path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", brand_json_path.display()));
    let chat_entry_url = extract_str(&raw, "chatEntryUrl");
    let cdn_origin = extract_str(&raw, "origin");
    let desktop_feed_base = extract_str(&raw, "desktopFeedBase");
    let mcp_rust_feed_base = extract_str(&raw, "mcpRustFeedBase");
    let app_icon_config_url = extract_str(&raw, "appIconConfigUrl");
    let speech_endpoint = extract_str(&raw, "endpoint");
    let mcp_port = extract_u16(&raw, "mcpPort");
    let local_model_port = extract_u16(&raw, "localModelPort");
    let mcp_home_dir_name = extract_str(&raw, "mcpHomeDirName");
    let mcp_service_name = extract_str(&raw, "mcpServiceName");
    let mcp_runtime_product = extract_str(&raw, "mcpRuntimeProduct");
    let desktop_client_product = extract_str(&raw, "desktopClientProduct");
    let local_model_service_name = extract_str(&raw, "localModelServiceName");
    let url_scheme = extract_str(&raw, "urlScheme");
    let display_name = extract_str(&raw, "displayName");
    let tray_title = extract_str(&raw, "trayTitle");
    let desktop_profile_dir = extract_str(&raw, "desktopProfileDir");
    let desktop_profile_dir_dev = extract_str(&raw, "desktopProfileDirDev");

    let code = format!(
        "// Auto-generated from brand.config.json — do not hand-edit.\n\
         pub const CHAT_ENTRY_URL: &str = {chat_entry_url:?};\n\
         pub const CDN_ORIGIN: &str = {cdn_origin:?};\n\
         pub const DESKTOP_FEED_BASE: &str = {desktop_feed_base:?};\n\
         pub const MCP_RUST_FEED_BASE: &str = {mcp_rust_feed_base:?};\n\
         pub const APP_ICON_CONFIG_URL: &str = {app_icon_config_url:?};\n\
         pub const SPEECH_ENDPOINT: &str = {speech_endpoint:?};\n\
         pub const MCP_PORT: u16 = {mcp_port};\n\
         pub const LOCAL_MODEL_PORT: u16 = {local_model_port};\n\
         pub const MCP_HOME_DIR_NAME: &str = {mcp_home_dir_name:?};\n\
         pub const MCP_SERVICE_NAME: &str = {mcp_service_name:?};\n\
         pub const MCP_RUNTIME_PRODUCT: &str = {mcp_runtime_product:?};\n\
         pub const DESKTOP_CLIENT_PRODUCT: &str = {desktop_client_product:?};\n\
         pub const LOCAL_MODEL_SERVICE_NAME: &str = {local_model_service_name:?};\n\
         pub const URL_SCHEME: &str = {url_scheme:?};\n\
         pub const DISPLAY_NAME: &str = {display_name:?};\n\
         pub const TRAY_TITLE: &str = {tray_title:?};\n\
         pub const DESKTOP_PROFILE_DIR: &str = {desktop_profile_dir:?};\n\
         pub const DESKTOP_PROFILE_DIR_DEV: &str = {desktop_profile_dir_dev:?};\n"
    );
    fs::write(out_dir.join("brand_consts.rs"), code).expect("write OUT_DIR/brand_consts.rs");
    GeneratedBrand {
        mcp_port,
        chat_entry_url,
    }
}

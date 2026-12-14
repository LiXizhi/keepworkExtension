//! Native mobile host for the embedded KeepWork MCP session. The native shell
//! supplies its private documents directory; web requests cannot choose a root.
use std::ffi::{c_char, CStr, CString};
use std::path::Path;
pub use keepwork_mobile_core::{
    kw_chat_navigation_allowed, kw_realtime_create, kw_realtime_destroy,
    kw_realtime_feed_local_event, kw_realtime_feed_server_json, kw_realtime_should_send_uplink,
    kw_scene_verify, kw_tunnel_derive_keys,
};

/// # Safety
/// Both arguments must be null or valid NUL-terminated strings. The caller owns
/// the returned string and must release it using kw_extension_free.
#[no_mangle]
pub unsafe extern "C" fn kw_extension_rpc(root: *const c_char, request: *const c_char) -> *mut c_char {
    let invoke = || {
        if root.is_null() || request.is_null() { return None; }
        let root = Path::new(CStr::from_ptr(root).to_str().ok()?);
        if !root.is_absolute() { return None; }
        let request = CStr::from_ptr(request).to_str().ok()?;
        if request.len() > 8 * 1024 * 1024 { return None; }
        Some(keepwork_mcp_mobile::dispatch(root, request))
    };
    let response = invoke().unwrap_or_else(|| r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Invalid mobile workspace request"}}"#.into());
    CString::new(response).map_or(std::ptr::null_mut(), CString::into_raw)
}

/// # Safety
/// The pointer must be null or an unfreed value returned by kw_extension_rpc.
#[no_mangle]
pub unsafe extern "C" fn kw_extension_free(value: *mut c_char) {
    if !value.is_null() { drop(CString::from_raw(value)); }
}

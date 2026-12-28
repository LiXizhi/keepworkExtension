//! Mac window access runs off the Tokio worker threads. A canceled operation
//! can finish its OCR, but must not issue input after revocation.
use super::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
unsafe extern "C" {
    fn kw_wechat_available() -> bool;
    fn kw_wechat_request(
        input: *const u8,
        len: usize,
        out: *mut u8,
        cap: usize,
        active: extern "C" fn(*const AtomicBool) -> bool,
        flag: *const AtomicBool,
    ) -> usize;
}
pub(super) fn available() -> bool {
    unsafe { kw_wechat_available() }
}
extern "C" fn active(flag: *const AtomicBool) -> bool {
    // The blocking closure owns the Arc for the full synchronous call.
    unsafe { (*flag).load(Ordering::Acquire) }
}
struct Grant(Arc<AtomicBool>);
impl Drop for Grant {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release)
    }
}

pub(super) async fn request(packet: Value) -> Result<Value, PersonaError> {
    static GATE: Mutex<()> = Mutex::new(());
    let error = || PersonaError::bad("无法确认 Mac 微信操作，请核对微信窗口和系统权限");
    let bytes = serde_json::to_vec(&packet).map_err(|_| error())?;
    let grant = Grant(Arc::new(AtomicBool::new(true)));
    let token = grant.0.clone();
    let job = tokio::task::spawn_blocking(move || {
        let _lock = GATE.lock().ok()?;
        if !token.load(Ordering::Acquire) {
            return None;
        }
        let mut out = vec![0u8; 512 * 1024];
        let n = unsafe {
            kw_wechat_request(
                bytes.as_ptr(),
                bytes.len(),
                out.as_mut_ptr(),
                out.len(),
                active,
                Arc::as_ptr(&token),
            )
        };
        serde_json::from_slice::<Value>(out.get(..n)?).ok()
    });
    let value = tokio::time::timeout(std::time::Duration::from_secs(35), job)
        .await
        .map_err(|_| error())?
        .map_err(|_| error())?
        .ok_or_else(error)?;
    if let Some(reason) = value["error"].as_str().filter(|_| value["state"].is_null()) {
        return Err(PersonaError::bad(reason));
    }
    Ok(value)
}

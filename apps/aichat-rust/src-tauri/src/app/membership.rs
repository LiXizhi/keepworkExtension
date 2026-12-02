//! Account authorization for the desktop classroom and its two device tools.
use super::state::AppCore;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};
use tokio::sync::oneshot;

const PROFILE_URL: &str = "https://api.keepwork.com/core/v0/users/profile";
const LOGIN_REQUIRED: &str = "请先在 AIChat 主窗口登录 Keepwork。";
const SVIP_REQUIRED: &str = "此功能仅限 Keepwork SVIP 会员使用。";
const UNAVAILABLE: &str = "暂时无法验证 SVIP 会员资格，请稍后重试。";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Access {
    #[default]
    Checking,
    Granted,
    SignInRequired,
    SvipRequired,
    Unavailable,
}

impl Access {
    pub(super) fn require(self) -> Result<(), String> {
        match self {
            Self::Granted => Ok(()),
            Self::SignInRequired => Err(LOGIN_REQUIRED.into()),
            Self::SvipRequired => Err(SVIP_REQUIRED.into()),
            Self::Unavailable | Self::Checking => Err(UNAVAILABLE.into()),
        }
    }
}

pub(super) fn is_membership_error(error: &str) -> bool {
    matches!(error, LOGIN_REQUIRED | SVIP_REQUIRED | UNAVAILABLE)
}

pub(in crate::app) fn require(app: &AppHandle) -> Result<(), String> {
    app.state::<Arc<AppCore>>().membership.access().require()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Profile {
    vip: serde_json::Value,
    vip_deadline: Option<String>,
}

impl Profile {
    fn access(&self, now: DateTime<Utc>) -> Access {
        if self.vip != true && self.vip.as_u64() != Some(1) {
            return Access::SvipRequired;
        }
        match self
            .vip_deadline
            .as_deref()
            .map(DateTime::parse_from_rfc3339)
        {
            None => Access::Granted,
            Some(Ok(deadline)) if now < deadline => Access::Granted,
            Some(Ok(_)) => Access::SvipRequired,
            Some(Err(_)) => Access::Unavailable,
        }
    }
}

struct CheckedProfile {
    token: [u8; 32],
    checked_at: Instant,
    profile: Result<Profile, Access>,
}

impl CheckedProfile {
    fn access(&self) -> Access {
        match &self.profile {
            Ok(profile) => profile.access(Utc::now()),
            Err(access) => *access,
        }
    }

    fn needs_refresh(&self) -> bool {
        let max_age = match self.access() {
            Access::Granted => 30,
            Access::SvipRequired => 10,
            _ => 5,
        };
        self.checked_at.elapsed() >= Duration::from_secs(max_age)
    }
}

#[derive(Default)]
struct State {
    profile: Option<CheckedProfile>,
    access: Access,
}

#[derive(Default)]
pub(super) struct Membership {
    state: Mutex<State>,
    checking: tokio::sync::Mutex<()>,
}

impl Membership {
    pub(super) fn access(&self) -> Access {
        let state = self.state.lock().unwrap();
        state.profile.as_ref().map_or_else(
            || match state.access {
                Access::Granted => Access::Checking,
                access => access,
            },
            CheckedProfile::access,
        )
    }

    fn publish(&self, app: &AppHandle, core: &AppCore, access: Access) {
        let previous = {
            let mut state = self.state.lock().unwrap();
            std::mem::replace(&mut state.access, access)
        };
        if access == previous {
            return;
        }
        core.remote_voice
            .set_membership_allowed(access == Access::Granted);
        if previous == Access::Granted {
            core.remote_demo.stop(&core.remote_voice);
            core.remote_voice.dialogue.exit("membership");
            for label in [
                "remote-voice",
                "bumi-control",
                super::bumi::simulator::LABEL,
            ] {
                if let Some(window) = app.get_webview_window(label) {
                    let _ = window.destroy();
                }
            }
        }
    }

    pub(super) async fn refresh(&self, app: &AppHandle, core: &AppCore) -> Access {
        let _checking = self.checking.lock().await;
        let Ok(token) = current_login(app).await else {
            self.state.lock().unwrap().profile = None;
            self.publish(app, core, Access::SignInRequired);
            return Access::SignInRequired;
        };
        let fingerprint = Sha256::digest(token.as_bytes()).into();
        let (cached, account_changed) = {
            let mut state = self.state.lock().unwrap();
            let account_changed = state
                .profile
                .as_ref()
                .is_some_and(|p| p.token != fingerprint);
            if account_changed {
                state.profile = None;
            }
            let cached = state
                .profile
                .as_ref()
                .map(|profile| (profile.access(), profile.needs_refresh()));
            (cached, account_changed)
        };
        if account_changed {
            self.publish(app, core, Access::Checking);
        }
        if let Some((access, needs_refresh)) = cached {
            self.publish(app, core, access);
            if !needs_refresh {
                return access;
            }
        }

        let profile = fetch_profile(&token).await;
        // A profile reply belongs to the login that was active when it was requested.
        if current_login(app).await.ok().as_deref() != Some(token.as_str()) {
            self.state.lock().unwrap().profile = None;
            self.publish(app, core, Access::SignInRequired);
            return Access::SignInRequired;
        }
        let checked = CheckedProfile {
            token: fingerprint,
            checked_at: Instant::now(),
            profile,
        };
        let access = checked.access();
        self.state.lock().unwrap().profile = Some(checked);
        self.publish(app, core, access);
        access
    }
}

pub(super) fn monitor(app: AppHandle, core: Arc<AppCore>) {
    tauri::async_runtime::spawn(async move {
        while !core.quitting.load(Ordering::Relaxed) {
            core.membership.refresh(&app, &core).await;
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    });
}

async fn fetch_profile(token: &str) -> Result<Profile, Access> {
    static CLIENT: tokio::sync::OnceCell<reqwest::Client> = tokio::sync::OnceCell::const_new();
    let client = CLIENT
        .get_or_try_init(|| async {
            reqwest::Client::builder()
                .timeout(Duration::from_secs(5))
                .redirect(reqwest::redirect::Policy::none())
                .build()
        })
        .await
        .map_err(|_| Access::Unavailable)?;
    let mut response = client
        .get(PROFILE_URL)
        .header(reqwest::header::CACHE_CONTROL, "no-cache")
        .bearer_auth(token)
        .send()
        .await
        .map_err(|_| Access::Unavailable)?;
    match response.status() {
        reqwest::StatusCode::UNAUTHORIZED => return Err(Access::SignInRequired),
        reqwest::StatusCode::FORBIDDEN => return Err(Access::SvipRequired),
        reqwest::StatusCode::OK => {}
        _ => return Err(Access::Unavailable),
    }

    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Access::Unavailable)? {
        if body.len() + chunk.len() > 256 * 1024 {
            return Err(Access::Unavailable);
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| Access::Unavailable)
}

pub(in crate::app) async fn current_login(app: &AppHandle) -> Result<String, String> {
    let main = app.get_webview_window("main").ok_or(LOGIN_REQUIRED)?;
    let core = app.state::<Arc<AppCore>>();
    let document = main.url().map_err(|_| LOGIN_REQUIRED)?;
    if !matches!(document.scheme(), "http" | "https")
        || !crate::security::trusted_page(document.as_str(), core.current_dev_url().as_deref())
    {
        return Err(LOGIN_REQUIRED.into());
    }
    // Check the committed top-level origin and path again inside the evaluated
    // document. Do not embed URL queries, hashes or credentials in the script.
    let origin = serde_json::json!(document.origin().ascii_serialization());
    let path = serde_json::json!(document.path());
    let script = format!(
        r#"(() => {{
        if (window !== window.top || location.origin !== {origin} || location.pathname !== {path})
            return null;
        const sdk = window.keepwork;
        if (!sdk || typeof sdk.token !== "string" || !sdk.token || sdk.token.length > 8192)
            return null;
        const realm = new URL(sdk.baseURL, location.href).href.replace(/\/$/, "");
        if (realm !== "https://api.keepwork.com/core/v0" && realm !== "https://keepwork.com/core/v0")
            return null;
        return sdk.token;
    }})()"#
    );
    let (reply, result) = oneshot::channel();
    let reply = Mutex::new(Some(reply));
    main.eval_with_callback(script, move |value| {
        if let Some(reply) = reply.lock().unwrap().take() {
            let _ = reply.send(value);
        }
    })
    .map_err(|_| LOGIN_REQUIRED)?;
    let raw = tokio::time::timeout(Duration::from_secs(2), result)
        .await
        .map_err(|_| LOGIN_REQUIRED)?
        .map_err(|_| LOGIN_REQUIRED)?;
    if main.url().ok().as_ref() != Some(&document) {
        return Err(LOGIN_REQUIRED.into());
    }
    serde_json::from_str::<String>(&raw)
        .ok()
        .filter(|token| {
            !token.is_empty() && token.len() <= 8192 && token.bytes().all(|b| b.is_ascii_graphic())
        })
        .ok_or_else(|| LOGIN_REQUIRED.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_active_svip_passes_the_keepwork_profile_check() {
        let now = DateTime::parse_from_rfc3339("2026-11-30T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        for (profile, expected) in [
            (r#"{"vip":0,"commonVip":0}"#, Access::SvipRequired),
            (r#"{"vip":0,"commonVip":1}"#, Access::SvipRequired),
            (r#"{"vip":1,"vipDeadline":null}"#, Access::Granted),
            (
                r#"{"vip":true,"vipDeadline":"2026-12-01T00:00:00Z"}"#,
                Access::Granted,
            ),
            (
                r#"{"vip":1,"vipDeadline":"2026-11-30T00:00:00Z"}"#,
                Access::SvipRequired,
            ),
            (r#"{"vip":"true"}"#, Access::SvipRequired),
            (r#"{"vip":1,"vipDeadline":"invalid"}"#, Access::Unavailable),
        ] {
            assert_eq!(
                serde_json::from_str::<Profile>(profile)
                    .unwrap()
                    .access(now),
                expected
            );
        }
        assert!(serde_json::from_str::<Profile>(r#"{"commonVip":1}"#).is_err());
    }
}

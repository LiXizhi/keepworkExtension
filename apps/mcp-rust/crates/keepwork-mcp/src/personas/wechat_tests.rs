use super::*;
use std::sync::Arc;
use tokio::sync::oneshot::{Receiver, Sender};

#[cfg(all(windows, not(target_vendor = "win7")))]
#[path = "wechat_tests/local_history.rs"]
mod local_history;

#[cfg(all(windows, not(target_vendor = "win7")))]
#[path = "wechat_group_alias_tests.rs"]
mod group_aliases;

#[cfg(all(windows, not(target_vendor = "win7")))]
#[path = "wechat_typing_tests.rs"]
mod keyboard;

// All cases stay in the original test module; shared fixtures and test names
// remain stable while native grants, directory reads and reply flows live apart.
include!("wechat_tests/support.rs");
include!("wechat_tests/model_tools.rs");
include!("wechat_tests/visual_grants.rs");
include!("wechat_tests/authorization.rs");
include!("wechat_tests/directory.rs");
include!("wechat_tests/autoreply.rs");
include!("wechat_tests/group_background.rs");
include!("wechat_tests/notifications.rs");
include!("wechat_tests/private_reply.rs");
include!("wechat_tests/group_quotes.rs");

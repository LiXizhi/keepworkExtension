//! Message flow: incoming decisions, job queue, reply execution, inbox views and actions.

use super::*;
use super::{dingtalk::*, feishu::*, lifecycle::*, policy::*, service::*};
use crate::personas::{auto_reply, wechat_weather, CircleReply};

// These responsibility files share this module's existing private types and
// entry points; no protocol or visibility boundary changes during this split.
include!("inbox/routing.rs");
include!("inbox/receive.rs");
include!("inbox/jobs.rs");
include!("inbox/views.rs");
include!("inbox/actions.rs");
include!("inbox/options.rs");
include!("inbox/metadata.rs");

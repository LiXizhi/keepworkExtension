//! Channel CLI plumbing: `dws` / `lark-cli` resolution, one-shot invocation and error classification.

use super::policy::*;
use super::*;

#[derive(Debug, Clone)]
pub struct DwsError {
    // Write-only in this crate; kept `pub` for parity with the pre-split
    // module surface, where the field sat in the public `messaging` module.
    #[allow(dead_code)]
    pub uncertain: bool,
    pub message: String,
}

impl DwsError {
    pub(crate) fn uncertain(reason: impl Into<String>) -> Self {
        Self {
            uncertain: true,
            message: format!("DWS result unknown; not retried ({})", reason.into()),
        }
    }

    pub(crate) fn rejected(reason: impl Into<String>) -> Self {
        Self {
            uncertain: false,
            message: format!("DWS rejected the operation ({})", reason.into()),
        }
    }
}

pub(crate) fn is_directory(dir: &Path) -> bool {
    std::fs::metadata(dir).map(|m| m.is_dir()).unwrap_or(false)
}

fn npm_prefix() -> Option<PathBuf> {
    ["npm_config_prefix", "NPM_CONFIG_PREFIX"]
        .into_iter()
        .filter_map(std::env::var_os)
        .find(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// npm's global prefix: where `npm install -g` puts its shims, and the parent of
/// the `node_modules` tree. `%APPDATA%\npm` is the Windows default; a Node
/// runtime installed from nodejs.org or through nvm-windows keeps the same
/// layout beside `node.exe`, so its root is a valid prefix too.
fn npm_global_prefixes(home: &Path) -> Vec<PathBuf> {
    npm_global_prefixes_from(home, &|key| std::env::var_os(key))
}

/// Reads the prefix sources through `variable` so a test can supply a fixture
/// environment without mutating the process environment.
fn npm_global_prefixes_from(
    home: &Path,
    variable: &dyn Fn(&str) -> Option<std::ffi::OsString>,
) -> Vec<PathBuf> {
    let mut prefixes = Vec::new();
    if let Some(appdata) = variable("APPDATA") {
        prefixes.push(PathBuf::from(appdata).join("npm"));
    }
    for name in ["npm_config_prefix", "NPM_CONFIG_PREFIX"] {
        if let Some(custom) = variable(name).map(PathBuf::from) {
            if custom.is_absolute() {
                prefixes.push(custom);
            }
        }
    }
    let nvm_home = variable("NVM_HOME").map(PathBuf::from);
    for name in ["NVM_SYMLINK", "ProgramFiles"] {
        if let Some(dir) = variable(name).map(PathBuf::from) {
            prefixes.push(dir.clone());
            prefixes.push(dir.join("nodejs"));
        }
    }
    if let Some(local) = variable("LOCALAPPDATA").map(PathBuf::from) {
        prefixes.push(local.join("nvm").join("nodejs"));
    }
    if let Some(nvm_home) = nvm_home {
        prefixes.push(nvm_home.join("nodejs"));
        if let Ok(versions) = std::fs::read_dir(&nvm_home) {
            for version in versions.flatten() {
                prefixes.push(version.path());
            }
        }
    }
    prefixes.push(home.join(".npm-global"));
    prefixes
}

// Match the service's effective home, including isolated profiles. Looking
// under the OS login instead can select another profile's real DingTalk CLI.
pub(crate) fn version_prefixes() -> Vec<PathBuf> {
    let home = crate::config::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    let roots: [(PathBuf, &str); 3] = [
        (home.join(".nvm/versions/node"), ""),
        (home.join(".local/share/fnm/node-versions"), "installation"),
        (home.join(".nodenv/versions"), ""),
    ];
    let mut prefixes = Vec::new();
    for (root, suffix) in roots {
        let Ok(versions) = std::fs::read_dir(&root) else {
            continue;
        };
        for version in versions.flatten() {
            let mut path = version.path();
            if !suffix.is_empty() {
                path = path.join(suffix);
            }
            prefixes.push(path);
        }
    }
    prefixes
}

pub(crate) fn cli_search_dirs() -> Vec<PathBuf> {
    let home = crate::config::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    let mut dirs = vec![
        home.join(".local/bin"),
        home.join(".npm-global/bin"),
        home.join(".volta/bin"),
        home.join(".bun/bin"),
        home.join("Library/pnpm"),
        home.join(".local/share/pnpm"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ];
    if let Some(appdata) = std::env::var_os("APPDATA") {
        dirs.insert(0, PathBuf::from(appdata).join("npm"));
    }
    for prefix in version_prefixes() {
        dirs.push(prefix.join("bin"));
    }
    if cfg!(windows) {
        // Shims and vendored executables land directly in the npm prefix.
        dirs.extend(npm_global_prefixes(&home));
    } else if let Some(prefix) = npm_prefix() {
        dirs.push(prefix.join("bin"));
    }
    if let Some(custom) = std::env::var_os("KEEPWORK_CLI_BIN") {
        dirs.insert(0, PathBuf::from(custom));
    }
    dirs.into_iter().filter(|dir| is_directory(dir)).collect()
}

/// Environment key for PATH; Windows spells it `Path`.
pub(crate) fn path_env_key() -> &'static str {
    if cfg!(windows) {
        "Path"
    } else {
        "PATH"
    }
}

fn inherited_path() -> std::ffi::OsString {
    std::env::var_os(path_env_key())
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default()
}

/// `first` followed by the inherited PATH, keeping existing directories and
/// dropping duplicates. Falls back to the inherited value when nothing is left.
fn merged_path(first: Vec<PathBuf>, inherited: &std::ffi::OsStr) -> String {
    let mut dirs = first;
    dirs.extend(std::env::split_paths(inherited));
    let mut unique = Vec::<PathBuf>::new();
    for dir in dirs {
        if !dir.as_os_str().is_empty() && is_directory(&dir) && !unique.contains(&dir) {
            unique.push(dir);
        }
    }
    match std::env::join_paths(unique) {
        Ok(path) if !path.is_empty() => path.to_string_lossy().into_owned(),
        _ => inherited.to_string_lossy().into_owned(),
    }
}

/// PATH for DWS/Lark children. npm installs CLIs as `#!/usr/bin/env node`
/// shims, and a GUI-launched daemon inherits a minimal PATH, so the install
/// prefixes must come first even when the caller's PATH lacks Node.
pub(crate) fn cli_child_path(program: Option<&Path>) -> String {
    let mut first: Vec<PathBuf> = Vec::new();
    if let Some(program) = program.and_then(Path::parent) {
        first.push(program.to_path_buf());
    }
    for variable in ["KEEPWORK_DWS_PATH", "KEEPWORK_LARK_PATH"] {
        if let Some(parent) = std::env::var_os(variable)
            .map(PathBuf::from)
            .and_then(|path| path.parent().map(Path::to_path_buf))
        {
            first.push(parent);
        }
    }
    if let Some(parent) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    {
        first.push(parent);
    }
    first.extend(cli_search_dirs());
    merged_path(first, &inherited_path())
}

/// PATH for `run_terminal` children. The caller's own PATH keeps precedence so
/// existing commands resolve as before; the install prefixes are appended as a
/// fallback for `dws` / `lark-cli` when the daemon has only a minimal PATH.
pub(crate) fn shell_child_path() -> String {
    let inherited = inherited_path();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&inherited).collect();
    dirs.extend(cli_search_dirs());
    merged_path(dirs, &inherited)
}

pub(crate) fn global_module_dirs() -> Vec<PathBuf> {
    let home = crate::config::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    let mut dirs = vec![
        home.join(".npm-global/lib"),
        PathBuf::from("/usr/local/lib"),
        PathBuf::from("/opt/homebrew/lib"),
    ];
    for prefix in version_prefixes() {
        dirs.push(prefix.join("lib"));
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        dirs.insert(0, PathBuf::from(appdata).join("npm"));
    }
    if cfg!(windows) {
        dirs.extend(npm_global_prefixes(&home));
    }
    if let Some(prefix) = npm_prefix() {
        dirs.push(prefix.clone());
        dirs.push(prefix.join("lib"));
    }
    dirs.extend(npm_module_dirs(
        std::env::split_paths(&inherited_path()).chain(cli_search_dirs()),
    ));
    let mut unique = Vec::new();
    for dir in dirs {
        if dir.is_absolute() && is_directory(&dir) && !unique.contains(&dir) {
            unique.push(dir);
        }
    }
    unique
}

/// Windows npm stores node_modules beside PATH shims; POSIX npm stores it in
/// ../lib relative to bin. Resolve only package native binaries, never a shell shim.
fn npm_module_dirs(bin_dirs: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for dir in bin_dirs {
        if !dir.is_absolute() {
            continue;
        }
        dirs.push(dir.clone());
        if let Some(parent) = dir.parent() {
            dirs.push(parent.join("lib"));
        }
    }
    dirs
}

pub(crate) fn resolve_cli(
    env_var: &str,
    binary: &str,
    module_subdir: &str,
    unavailable: &str,
) -> Result<PathBuf, DwsError> {
    if let Ok(custom) = std::env::var(env_var) {
        let path = PathBuf::from(custom);
        if path.is_absolute() && path.is_file() {
            return Ok(path);
        }
    }
    let mut candidates = Vec::new();
    // The caller's PATH wins over install prefixes, matching `resolveDws` in
    // `src/core/messagingDingtalk.ts`.
    for dir in std::env::split_paths(&inherited_path()) {
        candidates.push(dir.join(binary));
    }
    for dir in cli_search_dirs() {
        candidates.push(dir.join(binary));
    }
    for dir in global_module_dirs() {
        candidates.push(dir.join("node_modules").join(module_subdir).join(binary));
    }
    for path in candidates {
        if path.is_absolute() && path.is_file() {
            return Ok(path);
        }
    }
    Err(DwsError {
        uncertain: false,
        message: unavailable.to_string(),
    })
}

pub(crate) fn resolve_dws() -> Result<PathBuf, DwsError> {
    let binary = if cfg!(windows) { "dws.exe" } else { "dws" };
    resolve_cli(
        "KEEPWORK_DWS_PATH",
        binary,
        "dingtalk-workspace-cli/vendor",
        "DWS CLI unavailable; install dingtalk-workspace-cli or set KEEPWORK_DWS_PATH to its native executable",
    )
}

pub(crate) fn resolve_lark() -> Result<PathBuf, DwsError> {
    let binary = if cfg!(windows) {
        "lark-cli.exe"
    } else {
        "lark-cli"
    };
    resolve_cli(
        "KEEPWORK_LARK_PATH",
        binary,
        "@larksuite/cli/bin",
        "Lark CLI unavailable; install @larksuite/cli",
    )
}

/// Structured DWS errors may follow lifecycle logs. Never return the CLI text.
pub(crate) fn dws_setup_failure(diagnostics: &str) -> Option<&'static str> {
    let json = diagnostics
        .rfind("\n{")
        .map_or(diagnostics, |start| &diagnostics[start + 1..]);
    let parsed = serde_json::from_str::<Value>(json).ok();
    let detail = parsed.as_ref().and_then(|value| value.get("error"));
    let field = |key: &str| detail.and_then(|value| value[key].as_str());
    let message = field("message").unwrap_or(diagnostics);
    if field("category") == Some("permission")
        || field("reason") == Some("permission_denied")
        || regex_is_match(
            r"(?i)permission.denied|forbidden|insufficient.scope|\b403\b",
            message,
        )
    {
        Some("DingTalk permission denied")
    } else if field("category") == Some("auth")
        || field("reason") == Some("auth_refresh_failed")
        || regex_is_match(
            r"(?i)invalid.?grant|token.*expired|expired.*token|unauthorized|auth login|未登录|请.*登录|load access token: organization .* not found|\b401\b",
            message,
        )
    {
        Some("DingTalk login required")
    } else if regex_is_match(
        r"(?i)unknown.{0,30}(event|rule)|unsupported event|not supported on windows|invalid.{0,10}event",
        message,
    ) {
        Some("DWS CLI update required for message subscriptions")
    } else if detail.is_some_and(|e| e["retryable"] == false) {
        Some("DWS setup requires attention")
    } else {
        None
    }
}

pub(crate) const REPLY_UNSUPPORTED: &str = "DWS does not support native message replies";
pub(crate) const REPLY_LOOKUP_BUSY: &str = "钉钉查询引用原消息时限流，未发送";
pub(super) const AI_TAG_UNSUPPORTED: &str = "当前钉钉 CLI 不支持关闭 AI 发送标记，请更新钉钉 CLI";

// Only the CLI's structured failure of the read *before* dispatch qualifies.
// A rate limit on the send itself or on a status poll is never replayable.
pub(super) fn retryable_lookup_limit(output: &str, diagnostics: &str) -> bool {
    let raw = match (output.trim(), diagnostics.trim()) {
        ("", raw) | (raw, "") => raw,
        _ => return false,
    };
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return false;
    };
    let error = &value["error"];
    let details = &error["details"];
    let lookup = "list_messages_by_ids";
    error["category"] == "api"
        && error["retryable"] == true
        && (error["server_error_code"] == "430104" || error["server_error_code"] == 430104)
        && (error["tool"] == lookup || details["tool"] == lookup)
        && [error, details].iter().all(|row| {
            row.get("tool").is_none_or(|tool| tool == lookup)
                && row.get("next_retry_at").is_none()
                && row
                    .get("retry_after_seconds")
                    .is_none_or(|v| v.as_u64().is_some_and(|n| n <= 3))
        })
        && [&value, error, details].iter().all(|row| {
            [
                "result",
                "data",
                "openTaskId",
                "messageId",
                "openMessageId",
                "sendStatus",
                "deliveryStatus",
                "dispatched",
                "executed",
            ]
            .iter()
            .all(|name| row.get(name).is_none())
                && row["success"] != true
        })
}

pub(super) fn unsupported_reply_syntax(output: &str, diagnostics: &str) -> bool {
    parser_rejected(output, diagnostics, |s| {
        regex_is_match(
            r#"(?i)^(?:error:\s*)?(?:unknown command ["'](?:\+messages-reply|message)["'] for ["']dws chat["']|unknown command ["']reply["'] for ["']dws chat message["']|unknown flag: --(?:message-id|ref-msg-id|ref-sender|uuid|wait-delivery))$"#,
            s.trim(),
        )
    })
}

fn parser_rejected(output: &str, diagnostics: &str, syntax: impl Fn(&str) -> bool) -> bool {
    let raw = if output.trim().is_empty() {
        diagnostics
    } else {
        output
    };
    if syntax(raw) {
        return true;
    }
    serde_json::from_str::<Value>(raw).ok().is_some_and(|v| {
        v["error"]["message"].as_str().is_some_and(syntax)
            && v["error"]
                .get("category")
                .is_none_or(|category| category == "validation")
            && [
                "result",
                "data",
                "deliveryStatus",
                "sendStatus",
                "openMessageId",
                "messageId",
                "openTaskId",
            ]
            .iter()
            .all(|field| v.get(field).is_none())
    })
}

const CROSS_ORG_DENIED: &str = "当前企业无权访问此跨组织会话（CrossOrgPermissionDenied）";
const DINGTALK_DENIED: &str = "DWS rejected the operation (DingTalk permission denied)";
pub(super) const FEISHU_RATE_LIMIT: &str = "飞书接口已限流，请稍后重试";
pub(super) const FEISHU_MONTH_LIMIT: &str = "飞书本月 API 额度已用尽，请在额度恢复后重新开启收件";
pub(super) const FEISHU_NOT_CONFIGURED: &str =
    "本机尚未配置飞书应用。请先完成应用配置，再授权个人账号。";

pub(super) fn message_permission_denied(reason: &str) -> bool {
    matches!(reason, CROSS_ORG_DENIED | DINGTALK_DENIED)
}

pub(crate) fn classify_cli_error(output: &str, diagnostics: &str, feishu: bool) -> DwsError {
    // Lark CLI can put its JSON error on stderr. Never forward the raw hint
    // or infer a missing app from an arbitrary network or login failure.
    if feishu {
        for raw in [output, diagnostics] {
            let Ok(value) = serde_json::from_str::<Value>(raw.trim()) else {
                continue;
            };
            let error = &value["error"];
            for code in [
                &error["code"],
                &value["code"],
                &error["api_code"],
                &error["details"]["code"],
            ] {
                let number = code.as_u64().or_else(|| code.as_str()?.parse().ok());
                let message = match number {
                    Some(99991403) => FEISHU_MONTH_LIMIT,
                    Some(99991400 | 1000004 | 1000005 | 429) => FEISHU_RATE_LIMIT,
                    _ => continue,
                };
                return DwsError {
                    uncertain: true,
                    message: message.into(),
                };
            }
            if value["ok"] != false {
                continue;
            }
            let message = if error["type"] == "config" && error["message"] == "not configured" {
                FEISHU_NOT_CONFIGURED
            } else if error["code"] == 230027 || error["code"] == "230027" {
                // This can occur with both sending grants enabled. The CLI's
                // hint includes the word "scope" even for policy denials.
                "Feishu permission denied (230027)"
            } else {
                continue;
            };
            return DwsError {
                uncertain: false,
                message: message.into(),
            };
        }
    }
    let error_text = format!("{output} {diagnostics}");
    if !feishu
        && regex_is_match(r"(?i)proxy", diagnostics)
        && regex_is_match(r"(?i)connection|connect|dial", diagnostics)
    {
        return DwsError::uncertain("proxy connection failed; check daemon proxy settings");
    }
    if regex_is_match(r"(?i)scope|permission|9999167[29]|forbidden", &error_text) {
        if !feishu {
            return DwsError {
                uncertain: false,
                message: if error_text.contains("CrossOrgPermissionDenied") {
                    CROSS_ORG_DENIED
                } else {
                    DINGTALK_DENIED
                }
                .into(),
            };
        }
        return DwsError {
            uncertain: false,
            message: "Feishu permission denied; authorize personal messaging scopes: contact:user.basic_profile:readonly offline_access search:message im:chat:read im:message:readonly im:message.reactions:read im:message.group_msg:get_as_user im:message.p2p_msg:get_as_user im:message.send_as_user im:message".to_string(),
        };
    }
    if regex_is_match(r"(?i)token|auth login|unauthorized|未登录", &error_text) {
        return DwsError {
            uncertain: false,
            message: if feishu {
                "Feishu login required"
            } else {
                "DingTalk login required"
            }
            .into(),
        };
    }
    if feishu {
        return DwsError {
            uncertain: false,
            message: "Feishu CLI request failed".into(),
        };
    }
    DwsError::uncertain(format!(
        "exit code nonzero, invalid JSON, {} characters",
        output.len()
    ))
}

pub(crate) async fn drain_stream<S: tokio::io::AsyncRead + Unpin>(
    mut stream: S,
    cap: usize,
) -> String {
    let mut text = String::new();
    // Keep both pipe buffers off the Tokio worker stack. Nested group
    // lookups poll both streams inside the persona request future.
    let mut buffer = vec![0u8; 8192];
    loop {
        match stream.read(&mut buffer).await {
            Ok(0) => break,
            Ok(size) => {
                text.push_str(&String::from_utf8_lossy(&buffer[..size]));
                if text.len() > cap {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    text
}

/// Joins two futures into one, polling both so neither pipe stalls the other.
pub(crate) async fn join2<A: std::future::Future, B: std::future::Future>(
    a: A,
    b: B,
) -> (A::Output, B::Output) {
    let mut a = std::pin::pin!(a);
    let mut b = std::pin::pin!(b);
    let mut va: Option<A::Output> = None;
    let mut vb: Option<B::Output> = None;
    std::future::poll_fn(|cx| {
        if va.is_none() {
            if let std::task::Poll::Ready(v) = a.as_mut().poll(cx) {
                va = Some(v);
            }
        }
        if vb.is_none() {
            if let std::task::Poll::Ready(v) = b.as_mut().poll(cx) {
                vb = Some(v);
            }
        }
        match (va.take(), vb.take()) {
            (Some(x), Some(y)) => std::task::Poll::Ready((x, y)),
            (x, y) => {
                va = x;
                vb = y;
                std::task::Poll::Pending
            }
        }
    })
    .await
}

/// One bounded one-shot JSON CLI call, mirroring `dws()` / `lark()` in Node:
/// unknown outcomes are never retried automatically.
pub(crate) async fn cli_call(
    program: &Path,
    args: &[String],
    cwd: &str,
    feishu: bool,
) -> Result<Value, DwsError> {
    let cap = if feishu { 4_000_000 } else { 2_000_000 };
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(if cwd.is_empty() { "." } else { cwd })
        .env(path_env_key(), cli_child_path(Some(program)))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000); // CREATE_NO_WINDOW for background channel calls.
    let mut child = command
        .spawn()
        .map_err(|_| DwsError::rejected("CLI could not start"))?;
    let out = child
        .stdout
        .take()
        .ok_or_else(|| DwsError::rejected("CLI could not start"))?;
    let err = child
        .stderr
        .take()
        .ok_or_else(|| DwsError::rejected("CLI could not start"))?;
    let (output, diagnostics): (String, String) = match tokio::time::timeout(
        std::time::Duration::from_millis(CLI_TIMEOUT_MS),
        join2(drain_stream(out, cap), drain_stream(err, 8000)),
    )
    .await
    {
        Ok(result) => result,
        Err(_) => {
            let _ = child.kill().await;
            return Err(DwsError::uncertain("CLI timed out"));
        }
    };
    let code = child
        .wait()
        .await
        .map(|status| status.code())
        .unwrap_or(None);
    if code.is_none() {
        return Err(DwsError::uncertain("CLI exited without a status code"));
    }
    let reply = !feishu
        && matches!(args, [chat, action, rest @ ..] if chat=="chat" &&
        (action=="+messages-reply" || (action=="message" && rest.first().is_some_and(|s|s=="reply"))));
    // A Windows launcher can return zero with only a structured stderr failure.
    if reply
        && (code != Some(0) || output.trim().is_empty())
        && retryable_lookup_limit(&output, &diagnostics)
    {
        return Err(DwsError {
            uncertain: false,
            message: REPLY_LOOKUP_BUSY.into(),
        });
    }
    // Windows launchers can mask a validation failure with exit code 0.
    // Accept only an explicit parser rejection with no delivery evidence.
    if reply
        && (code != Some(0) || output.trim_start().starts_with('{'))
        && unsupported_reply_syntax(&output, &diagnostics)
    {
        return Err(DwsError {
            uncertain: false,
            message: REPLY_UNSUPPORTED.into(),
        });
    }
    if !feishu
        && args.get(1).is_some_and(|arg| arg == "+messages-send")
        && args.last().is_some_and(|arg| arg == "--ai-tag=false")
        && parser_rejected(&output, &diagnostics, |message| {
            let line = message.trim().lines().next().unwrap_or("");
            matches!(
                line,
                "unknown flag: --ai-tag" | "Error: unknown flag: --ai-tag"
            )
        })
    {
        return Err(DwsError {
            uncertain: false,
            message: AI_TAG_UNSUPPORTED.into(),
        });
    }
    let setup_read = !feishu
        && matches!(args, [command, action, ..] if
        (command == "event" && action == "status") || (command == "profile" && action == "list"));
    if setup_read && code != Some(0) {
        if let Some(reason) = dws_setup_failure(&diagnostics).or_else(|| dws_setup_failure(&output))
        {
            return Err(DwsError::rejected(reason));
        }
    }
    let value: Value = serde_json::from_str(&output)
        .map_err(|_| classify_cli_error(&output, &diagnostics, feishu))?;
    let dws_error = value.get("error").is_some_and(|error| !error.is_null());
    if code != Some(0) || dws_error {
        return Err(classify_cli_error(&output, &diagnostics, feishu));
    }
    Ok(value)
}

#[cfg(test)]
tokio::task_local! {
    pub(super) static DWS_FIXTURE: fn(&[String]) -> Value;
}

pub(crate) async fn dws_call(args: &[String], cwd: &str) -> Result<Value, DwsError> {
    #[cfg(test)]
    if let Ok(response) = DWS_FIXTURE.try_with(|fake| fake(args)) {
        return Ok(response);
    }
    let program = resolve_dws()?;
    cli_call(&program, args, cwd, false).await
}

#[cfg(test)]
tokio::task_local! {
    pub(super) static LARK_FIXTURE: fn(&[String]) -> Value;
}

pub(crate) async fn lark_call(args: &[String], cwd: &str) -> Result<Value, DwsError> {
    #[cfg(test)]
    if let Ok(response) = LARK_FIXTURE.try_with(|fake| fake(args)) {
        return Ok(response);
    }
    let program = resolve_lark()?;
    cli_call(&program, args, cwd, true).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kp-cli-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn merged_path_keeps_first_wins_and_drops_missing_dirs() {
        let first = scratch("first");
        let second = scratch("second");
        let inherited = std::env::join_paths([
            second.clone(),
            first.clone(),
            PathBuf::from("/definitely/missing/kp-cli"),
        ])
        .unwrap();
        let merged = merged_path(vec![first.clone()], &inherited);
        assert_eq!(
            std::env::split_paths(&merged).collect::<Vec<_>>(),
            vec![first.clone(), second.clone()]
        );
        std::fs::remove_dir_all(first).ok();
        std::fs::remove_dir_all(second).ok();
    }

    #[test]
    fn merged_path_falls_back_to_the_inherited_value() {
        let inherited = std::ffi::OsString::from("/definitely/missing/kp-cli");
        let merged = merged_path(vec![PathBuf::from("/also/missing")], &inherited);
        assert_eq!(merged, "/definitely/missing/kp-cli");
    }

    #[test]
    fn npm_prefixes_cover_the_node_runtime_and_the_custom_prefix() {
        let base = scratch("npm-prefixes");
        let home = base.join("home");
        let nvm = base.join("nvm");
        let custom = scratch("npm-custom");
        let env: std::collections::HashMap<&str, std::ffi::OsString> = [
            ("NVM_HOME", nvm.clone()),
            ("NVM_SYMLINK", nvm.join("nodejs")),
            ("npm_config_prefix", custom.clone()),
        ]
        .into_iter()
        .map(|(key, value)| (key, value.into_os_string()))
        .collect();
        let prefixes = npm_global_prefixes_from(&home, &|key| env.get(key).cloned());
        for expected in [nvm.join("nodejs"), custom.clone(), home.join(".npm-global")] {
            assert!(
                prefixes.contains(&expected),
                "npm prefix lookup is missing {}: {prefixes:?}",
                expected.display()
            );
        }
        std::fs::remove_dir_all(base).ok();
        std::fs::remove_dir_all(custom).ok();
    }

    #[test]
    fn npm_prefixes_ignore_a_relative_custom_prefix() {
        let home = PathBuf::from("/fixture/home");
        let prefixes = npm_global_prefixes_from(&home, &|key| {
            (key == "npm_config_prefix").then(|| std::ffi::OsString::from("relative/prefix"))
        });
        assert_eq!(prefixes, vec![home.join(".npm-global")]);
    }
}

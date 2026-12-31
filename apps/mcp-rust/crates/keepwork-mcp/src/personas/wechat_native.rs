//! Transport for the same Windows picker, UI Automation checks and send receipt as the Node helper.
use super::PersonaError;
use serde_json::Value;

// The native reader and its pending directory operation share one transient
// screen. Other tasks, including concurrent window checks, cannot publish it.
#[cfg(windows)]
tokio::task_local! {
    pub(super) static HISTORY_PREVIEW: std::sync::Arc<std::sync::OnceLock<Value>>;
}

#[cfg(all(windows, not(target_vendor = "win7"), not(feature = "win7-compat")))]
#[path = "ocr/mod.rs"]
mod ocr;

// Process-local control for comparing WeChat accessibility across window states.
// Never let an HTTP caller downgrade an OCR grant to a UIA window grant.
pub(super) fn uia_only() -> bool {
    cfg!(windows) && std::env::var("KEEPWORK_WECHAT_UIA_ONLY").as_deref() == Ok("1")
}

pub(super) fn ocr_available() -> bool {
    #[cfg(all(windows, not(target_vendor = "win7"), not(feature = "win7-compat")))]
    {
        !uia_only() && available() && ocr::available()
    }
    #[cfg(not(all(windows, not(target_vendor = "win7"), not(feature = "win7-compat"))))]
    {
        false
    }
}

pub(super) fn available() -> bool {
    #[cfg(windows)]
    {
        static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *AVAILABLE.get_or_init(windows::probe)
    }
    #[cfg(target_os = "macos")]
    {
        mac::available()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        false
    }
}

fn uses_ocr(input: &Value) -> bool {
    input["window"]["ocrInboxVersion"] == 1
        || input["offerOcrInbox"] == true
        || (input["action"] == "select" && input["offerLocalHistory"] == true)
        || matches!(
            input["action"].as_str(),
            Some("ocr-identify" | "ocr-search" | "ocr-fallback")
        )
}

pub(super) async fn request(input: Value) -> Result<Value, PersonaError> {
    if uses_ocr(&input) && !ocr_available() {
        return Err(PersonaError::unsupported("当前系统不支持内置微信文字识别"));
    }
    #[cfg(windows)]
    if available() {
        return windows::request(input).await;
    }
    #[cfg(target_os = "macos")]
    if available() {
        return mac::request(input).await;
    }
    Err(PersonaError::unsupported(
        "本机未提供可用的 Windows PowerShell 5.1 和微信窗口组件",
    ))
}

#[cfg(target_os = "macos")]
#[path = "wechat_macos.rs"]
mod mac;

#[cfg(all(windows, not(target_vendor = "win7")))]
#[path = "wechat_observe.rs"]
mod observe;

#[cfg(all(test, windows, not(target_vendor = "win7")))]
pub(super) use observe::group_notice_with_aliases;

#[cfg(windows)]
mod windows {
    use super::*;
    use serde_json::json;
    use std::io;
    use std::path::PathBuf;
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    fn window_script() -> &'static str {
        use std::io::Read;
        static SCRIPT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        SCRIPT.get_or_init(|| {
            let compressed = include_bytes!(concat!(env!("OUT_DIR"), "/wechat-window.ps1.gz"));
            let mut script = String::new();
            flate2::read::GzDecoder::new(compressed.as_slice())
                .read_to_string(&mut script)
                .expect("decode bundled WeChat script");
            script
        })
    }
    // Local yes/no dialog, default No. Timeout and close are denials.
    const CONFIRM_UNBIND: &str = r#"
$ErrorActionPreference='Stop'
$dialog=New-Object -ComObject WScript.Shell
$answer=$dialog.Popup('是否解除此电脑上原分身的微信连接？原分身将停止读取微信和自动回复。新分身仍需重新连接。若非本人操作，请选“否”。',90,'Keepwork · 解除本机微信绑定',0x10124)
@{ok=$true;value=@{approved=($answer -eq 6)}} | ConvertTo-Json -Compress
"#;
    const BOOTSTRAP: &str = concat!(
        "[Console]::InputEncoding=[Text.UTF8Encoding]::new($false);",
        "[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false);",
        "$packet=[Console]::In.ReadToEnd()|ConvertFrom-Json;",
        "if ($packet.ocr) { . ([ScriptBlock]::Create($packet.ocr.script)) $packet.ocr.path };",
        "& ([ScriptBlock]::Create($packet.script)) $packet.request"
    );
    const PROBE: &str = r#"
$ErrorActionPreference='Stop'
try {
    if ($PSVersionTable.PSEdition -ne 'Desktop' -or $PSVersionTable.PSVersion -lt [version]'5.1' -or
        $ExecutionContext.SessionState.LanguageMode -ne 'FullLanguage' -or ![Environment]::UserInteractive) { exit 1 }
    Import-Module (Join-Path $PSHOME 'Modules/Microsoft.PowerShell.Security/Microsoft.PowerShell.Security.psd1')
    $null=Get-Command Get-AuthenticodeSignature -ErrorAction Stop
    Add-Type -AssemblyName System.Windows.Forms, UIAutomationClient, UIAutomationTypes
    exit 0
} catch { exit 1 }
"#;
    const UNKNOWN_SEND: &str = "无法确认微信发送结果，请先查看会话，避免重复发送";
    const WINDOW_FAILED: &str = "无法访问本机微信窗口，请打开微信主窗口并重试";
    const MAX_OUTPUT: u64 = 256 * 1024;

    fn command(script: &str) -> std::process::Command {
        let root = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .filter(|root| root.is_absolute())
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let mut command = std::process::Command::new(
            root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
        );
        let helper_temp = crate::config::os_home_dir()
            .unwrap_or_else(|| PathBuf::from(r"C:\"))
            .join("AppData")
            .join("LocalLow")
            .join("keepwork-mcp");
        let _ = std::fs::create_dir_all(&helper_temp);
        command
            .args(["-NoProfile", "-STA", "-Command", script])
            // A hidden console hides the first WinForms dialog. Keep a normal
            // window station so the authorization window can be shown.
            // LocalLow is writable by both normal and low-integrity helpers.
            .env("TEMP", &helper_temp)
            .env("TMP", &helper_temp)
            .stderr(Stdio::null());
        command
    }

    pub(super) fn probe() -> bool {
        let Ok(mut child) = command(PROBE)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
        else {
            return false;
        };
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return status.success(),
                Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(25)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
            }
        }
    }

    async fn read_response(
        stdout: impl tokio::io::AsyncRead + Unpin,
        limit: u64,
    ) -> io::Result<Vec<u8>> {
        let mut reader = BufReader::new(stdout);
        let mut bytes = Vec::new();
        if let Ok(slot) = HISTORY_PREVIEW.try_with(Clone::clone) {
            // A short chat or a failed seek may return just the legacy result.
            (&mut reader)
                .take(limit + 1)
                .read_until(b'\n', &mut bytes)
                .await?;
            if let Some(frame) = bytes.strip_prefix(b"WX-PREVIEW ") {
                if frame.len() <= 512 * 1024 + 2 && frame.ends_with(b"\n") {
                    if let Ok(page) = serde_json::from_slice(frame) {
                        let _ = slot.set(page);
                    }
                }
                bytes.clear();
            }
        }
        reader
            .take((limit + 1).saturating_sub(bytes.len() as u64))
            .read_to_end(&mut bytes)
            .await?;
        if bytes.len() > limit as usize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "WeChat response too large",
            ));
        }
        Ok(bytes)
    }

    async fn exchange(packet: Vec<u8>, limit: u64) -> io::Result<Vec<u8>> {
        let mut command = tokio::process::Command::from(command(BOOTSTRAP));
        let mut child = command
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let write = async move {
            stdin.write_all(&packet).await?;
            stdin.shutdown().await
        };
        let read = read_response(stdout, limit);
        let read_err = async move {
            let mut bytes = Vec::new();
            stderr.take(8 * 1024).read_to_end(&mut bytes).await?;
            Ok(bytes)
        };
        let (_, bytes, err_bytes, status) = tokio::try_join!(write, read, read_err, child.wait())?;
        if !status.success() && serde_json::from_slice::<Value>(&bytes).is_err() {
            let detail = String::from_utf8_lossy(&err_bytes);
            let detail = detail.trim();
            if detail.is_empty() {
                return Err(io::Error::other("WeChat window helper exited"));
            }
            return Err(io::Error::other(detail.to_string()));
        }
        Ok(bytes)
    }

    fn uia_read_allowed(input: &Value) -> bool {
        !uses_ocr(input)
            && matches!(
                input["action"].as_str(),
                Some("select" | "read" | "directory" | "read-chat" | "observe-window")
            )
    }

    pub(super) async fn request(mut input: Value) -> Result<Value, PersonaError> {
        input["uiaOnly"] = json!(uia_only());
        // Only fallback needs the verified ID to match a previously selected
        // account. Ordinary UIA operations must not transport profile data.
        if input["action"] != "ocr-fallback" {
            if let Some(window) = input.get_mut("window").and_then(Value::as_object_mut) {
                window.remove("localHistoryAccount");
            }
        }
        if input["uiaOnly"] == true {
            if !uia_read_allowed(&input) {
                return Err(PersonaError::unsupported(
                    "微信 UIA 只读诊断中，未执行此操作",
                ));
            }
            if input["action"] == "select" {
                for key in ["offerSessionSend", "offerTargetDraft", "offerImagePreview"] {
                    input[key] = json!(false);
                }
            }
        }
        if uses_ocr(&input) {
            // Never fall through to the UIA snapshot / notification shortcuts
            // when the grant requires visual identity and recipient checks.
            return request_script(&input).await;
        }
        // The shared script opens a uniquely matched session row by exact name.
        if input["action"] == "open-private-chat" {
            input["action"] = json!("open-group-chat");
        }
        #[cfg(not(target_vendor = "win7"))]
        if matches!(
            input["action"].as_str(),
            Some("observe-chat" | "observe-group-notice" | "observe-private-state")
        ) {
            let check = json!({"action":"observe-window","window":input["window"]});
            let before = request_script(&check).await?;
            if before["windowHidden"] == true {
                // In the background every path that can open a chat must first pass
                // the same notification gate, even if a minimized session tree is readable.
                if input["background"] == true {
                    return verify_hidden_group_alerts(&input, &check, before).await;
                }
                // The session tree is often missing while minimized. Try it once
                // without showing the window; a miss returns the cheap probe.
                let hidden_input = input.clone();
                let snapshot =
                    tokio::task::spawn_blocking(move || super::observe::snapshot(&hidden_input))
                        .await;
                if let Ok(Ok(value)) = snapshot {
                    if value["verified"] == true
                        && (input["action"] != "observe-private-state"
                            || value["snapshot"].is_object()
                            || value["rows"].as_object().is_some_and(|r| !r.is_empty()))
                    {
                        return Ok(value);
                    }
                }
                return Ok(before);
            }
            if before["verified"] != true {
                return Err(PersonaError::bad(WINDOW_FAILED));
            }
            let snapshot =
                match tokio::task::spawn_blocking(move || super::observe::snapshot(&input)).await {
                    Ok(Ok(value)) => value,
                    Ok(Err(error)) => return Err(error),
                    Err(_) => return Err(PersonaError::bad(WINDOW_FAILED)),
                };
            let after = request_script(&check).await;
            if after
                .as_ref()
                .ok()
                .is_none_or(|value| value["verified"] != true)
            {
                return Err(PersonaError::bad(WINDOW_FAILED));
            }
            return Ok(snapshot);
        }
        request_script(&input).await
    }

    #[cfg(not(target_vendor = "win7"))]
    async fn verify_hidden_group_alerts(
        input: &Value,
        check: &Value,
        before: Value,
    ) -> Result<Value, PersonaError> {
        let (Some(notices), Some(groups)) = (
            before["notifications"].as_array(),
            input["configuredGroups"].as_array(),
        ) else {
            return Ok(before);
        };
        let candidates: Vec<_> = notices
            .iter()
            .filter(|n| {
                n["kind"] == "group"
                    && n["mention"] == "unknown"
                    && n["requiresAttention"] != true
                    && n["previewHash"].as_str().is_some_and(|s| s.len() == 44)
                    && n["key"].is_string()
                    && groups.contains(&n["conversation"])
                    && notices
                        .iter()
                        .filter(|other| other["conversation"] == n["conversation"])
                        .count()
                        == 1
            })
            .take(8)
            .cloned()
            .collect();
        if candidates.is_empty() {
            return Ok(before);
        }
        let window = input["window"].clone();
        let aliases = input["groupAliases"].clone();
        let confirmed = tokio::task::spawn_blocking(move || {
            candidates
                .into_iter()
                .filter(|n| {
                    let probe = json!({"action":"verify-group-preview","window":window,
                    "recipient":n["conversation"],"previewHash":n["previewHash"],"groupAliases":aliases});
                    super::observe::snapshot(&probe)
                        .is_ok_and(|snapshot| snapshot["ordinaryGroupNotice"] == true)
                })
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();
        if confirmed.is_empty() {
            return Ok(before);
        }
        // Re-resolve the signed window grant and recheck each individual
        // balloon. An expired or replaced toast cannot clear a newer alert.
        let mut after = request_script(check).await?;
        if after["windowHidden"] != true {
            return Ok(before);
        }
        if let Some(notices) = after["notifications"].as_array_mut() {
            for n in notices.iter_mut() {
                if confirmed.contains(n) {
                    n["mention"] = json!("none");
                }
            }
        }
        Ok(after)
    }

    async fn request_script(input: &Value) -> Result<Value, PersonaError> {
        let action = input["action"].as_str().unwrap_or("");
        let bundled = uses_ocr(input);
        let seconds = match action {
            "confirm-local-unbind" => 100,
            "select" | "ocr-fallback" if bundled => 240,
            "ocr-identify" | "read" if bundled => 45,
            "ocr-search" => 60,
            "select" => 125,
            "discover" => 10,
            "peek-chat" => 8,
            "fill-draft" => 75,
            "fill-target-draft" | "submit-target-text" | "read-visual-chat" => 30,
            "open-image" if input["seekImage"] == true => 105,
            "fetch-images" => 110,
            "read" | "verify-row" | "open-image" => 18,
            "directory" if input["window"]["unified"] == true => 165,
            "directory" => 125,
            "read-chat"
                if bundled && input["includeHistory"] == true && input["background"] != true =>
            {
                200
            }
            "read-chat" if bundled || input["rowKey"].is_string() => 125,
            "read-chat" => 25,
            "observe-window" | "wake-window" | "open-group-chat" | "restore-group-chat"
            | "park-wechat-window" => 25,
            "send" => 150,
            _ => return Err(PersonaError::bad("未知的微信窗口操作")),
        };
        let failure = if action == "confirm-local-unbind" {
            "未能完成本机解绑确认，请重新检查微信连接"
        } else if matches!(action, "send" | "submit-target-text") {
            UNKNOWN_SEND
        } else if matches!(action, "fill-draft" | "fill-target-draft") {
            "请在微信中核对草稿，未执行发送"
        } else {
            WINDOW_FAILED
        };
        let script = if action == "confirm-local-unbind" {
            CONFIRM_UNBIND
        } else {
            window_script()
        };
        let ocr = if bundled {
            // Only the helper chooses the script and model; never deserialize
            // either from a request field supplied by the client.
            #[cfg(not(any(target_vendor = "win7", feature = "win7-compat")))]
            {
                super::ocr::packet().await?
            }
            #[cfg(any(target_vendor = "win7", feature = "win7-compat"))]
            return Err(PersonaError::unsupported("当前系统不支持内置微信文字识别"));
        } else {
            Value::Null
        };
        let packet = serde_json::to_vec(&json!({"script":script,"request":input,"ocr":ocr}))
            .map_err(|_| PersonaError::bad(failure))?;
        let limit = if matches!(action, "directory" | "fetch-images") {
            8 * 1024 * 1024
        } else if action == "read-chat" && input["includeImageCache"] == true {
            4 * 1024 * 1024
        } else if action == "read-chat" && (bundled || input["includeHistory"] == true) {
            2 * 1024 * 1024
        } else {
            MAX_OUTPUT
        };
        let bytes = tokio::time::timeout(Duration::from_secs(seconds), exchange(packet, limit))
            .await
            .map_err(|_| {
                PersonaError::bad(if action == "select" {
                    "本机微信窗口授权超时，请重新点击连接"
                } else {
                    failure
                })
            })?
            .map_err(|error| {
                let detail = error.to_string();
                if bundled || detail.is_empty() || detail == "WeChat window helper exited" {
                    PersonaError::bad(failure)
                } else {
                    PersonaError::bad(detail)
                }
            })?;
        let mut response: Value =
            serde_json::from_slice(&bytes).map_err(|_| PersonaError::bad(failure))?;
        if response["ok"] != true {
            let mut error = PersonaError::bad(response["error"].as_str().unwrap_or(failure));
            if bundled {
                error.code = match response["code"].as_str() {
                    Some("ocr-account") => Some("ocr-account"),
                    Some("ocr-window") => Some("ocr-window"),
                    Some("ocr-model") => Some("ocr-model"),
                    _ => None,
                };
            }
            return Err(error);
        }
        // The binding owner validates the grant, read snapshot or exact send receipt.
        response
            .get_mut("value")
            .filter(|v| v.is_object())
            .map(Value::take)
            .ok_or_else(|| PersonaError::bad(failure))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[tokio::test]
        async fn history_preview_precedes_eof_and_preserves_the_final_json() {
            let (mut writer, reader) = tokio::io::duplex(512);
            let slot = std::sync::Arc::new(std::sync::OnceLock::new());
            let read =
                tokio::spawn(HISTORY_PREVIEW.scope(slot.clone(), read_response(reader, 128)));
            writer
                .write_all(b"WX-PREVIEW {\"verified\":true}\r\n")
                .await
                .unwrap();
            tokio::time::timeout(Duration::from_secs(2), async {
                while slot.get().is_none() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            assert_eq!(slot.get().unwrap()["verified"], true);
            assert!(!read.is_finished());
            writer.write_all(b"{\"ok\":true}\r\n").await.unwrap();
            drop(writer);
            assert_eq!(read.await.unwrap().unwrap(), b"{\"ok\":true}\r\n");
            let single = b"{\"error\":true}\r\n";
            let legacy = HISTORY_PREVIEW
                .scope(Default::default(), read_response(&single[..], 128))
                .await
                .unwrap();
            assert_eq!(legacy, single);
            assert!(read_response(&single[..], 4).await.is_err());
        }

        #[test]
        fn compressed_script_preserves_the_generated_windows_source() {
            assert_eq!(
                window_script(),
                include_str!(concat!(env!("OUT_DIR"), "/wechat-window.ps1"))
            );
        }

        #[test]
        fn uia_diagnostic_never_downgrades_an_ocr_grant_or_dispatches_a_write() {
            for action in ["select", "read", "directory", "read-chat"] {
                assert!(uia_read_allowed(&json!({"action":action})));
                assert!(!uia_read_allowed(
                    &json!({"action":action,"window":{"ocrInboxVersion":1}})
                ));
            }
            for action in [
                "send",
                "fill-draft",
                "submit-target-text",
                "read-visual-chat",
                "ocr-identify",
                "other",
            ] {
                assert!(!uia_read_allowed(&json!({"action":action})));
            }
            assert!(!uia_read_allowed(
                &json!({"action":"select","offerOcrInbox":true})
            ));
            assert!(!uia_read_allowed(
                &json!({"action":"select","offerLocalHistory":true})
            ));
        }

        #[test]
        fn routes_ocr_by_grant_or_explicit_action_only() {
            for input in [
                json!({"action":"ocr-identify"}),
                json!({"action":"ocr-search"}),
                json!({"action":"select","offerOcrInbox":true}),
                json!({"action":"select","offerLocalHistory":true}),
                json!({"action":"send","window":{"ocrInboxVersion":1}}),
                json!({"action":"observe-chat","window":{"ocrInboxVersion":1}}),
            ] {
                assert!(uses_ocr(&input));
            }
            assert!(!uses_ocr(
                &json!({"action":"read-chat","window":{"chatReadVersion":1}})
            ));
            assert!(!uses_ocr(&json!({"action":"select","offerOcrInbox":false})));
            assert!(!uses_ocr(
                &json!({"action":"select","offerLocalHistory":false})
            ));
            assert!(!uses_ocr(
                &json!({"action":"read","window":{"localHistoryAccount":"fixture"}})
            ));
        }

        #[cfg(not(any(target_vendor = "win7", feature = "win7-compat")))]
        #[tokio::test]
        #[ignore = "requires Windows ML, PowerShell 5.1 and Microsoft YaHei, no WeChat"]
        async fn bundled_ocr_recognizes_synthetic_chat() {
            let base = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
            let path = ocr::resources(&base).unwrap();
            assert!(path.with_file_name("LICENSE.txt").is_file());
            assert!(path.with_file_name("NOTICE.txt").is_file());
            let script = r#"
param($request)
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Drawing
$bitmap=[Drawing.Bitmap]::new(760,230)
$g=[Drawing.Graphics]::FromImage($bitmap)
$font=[Drawing.Font]::new("Microsoft YaHei",28,0,2)
$green=[Drawing.SolidBrush]::new([Drawing.Color]::FromArgb(7,193,96))
try {
    $g.TextRenderingHint='AntiAliasGridFit'
    $g.Clear([Drawing.Color]::White)
    $g.DrawString('小明',$font,[Drawing.Brushes]::Black,16,12)
    $g.DrawString('10:36',$font,[Drawing.Brushes]::Gray,530,12)
    $g.DrawString('明天上午9点开会',$font,[Drawing.Brushes]::Black,16,60)
    $g.FillRectangle([Drawing.Brushes]::Black,0,111,760,50)
    $g.DrawString('科技研发群',$font,[Drawing.Brushes]::White,16,114)
    $g.FillRectangle($green,0,161,760,69)
    $g.DrawString('微信消息',$font,[Drawing.Brushes]::White,16,176)
} finally { $g.Dispose(); $font.Dispose(); $green.Dispose() }
try {
    $lines=@(Read-BundledVisualWords $bitmap $true)
    $words=@(Read-BundledVisualWords $bitmap $false)
    @{lines=$lines; firstX=$words[0].BoundingRect.X; clockX=$words[2].BoundingRect.X;
      lastY=$words[-1].BoundingRect.Y; certainty=$words[-1].Confidence} | ConvertTo-Json -Compress
} finally { $bitmap.Dispose() }
"#;
            let packet =
                json!({"script":script,"request":{},"ocr":{"script":ocr::SCRIPT,"path":path}});
            let result = exchange(serde_json::to_vec(&packet).unwrap(), MAX_OUTPUT).await;
            std::fs::remove_dir_all(&base).unwrap();
            let response: Value = serde_json::from_slice(&result.unwrap()).unwrap();
            assert_eq!(
                response["lines"],
                json!(["小明 10:36", "明天上午9点开会", "科技研发群", "微信消息"])
            );
            assert!(response["firstX"].as_f64().unwrap() < 30.0);
            assert!(response["clockX"].as_f64().unwrap() > 520.0);
            assert!(response["lastY"].as_f64().unwrap() > 170.0);
            assert!(response["certainty"].as_f64().unwrap() > 0.8);
        }

        #[tokio::test]
        async fn local_unbind_dialog_only_accepts_the_native_yes_result() {
            // Replace the interactive COM dialog, keeping the real PowerShell transport.
            for answer in [6, 7, -1] {
                let script = CONFIRM_UNBIND
                    .lines()
                    .map(|line| {
                        if line.starts_with("$answer=") {
                            format!("$answer={answer}")
                        } else {
                            line.to_owned()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                assert!(!script.contains(".Popup("));
                let packet = json!({"script":script,"request":{"approved":true}});
                let output = exchange(serde_json::to_vec(&packet).unwrap(), MAX_OUTPUT)
                    .await
                    .unwrap();
                let response: Value = serde_json::from_slice(&output).unwrap();
                assert_eq!(response["value"]["approved"], answer == 6);
            }
        }

        // Requires a logged-in official WeChat with exactly one visible main window.
        // Exercise the shipped timer and selection controls; close before consent.
        #[tokio::test]
        #[ignore = "requires interactive Windows desktop with one visible WeChat window"]
        async fn visible_wechat_is_preselected_before_consent() {
            let dialog = r#"
                $tick = $scanTimer.GetType().GetMethod('OnTick', [Reflection.BindingFlags]'Instance,NonPublic')
                $tick.Invoke($scanTimer, @([EventArgs]::Empty))
                $selected = $box.SelectedIndex -eq 0 -and $box.Items.Count -eq 1 -and $allow.Enabled
                if (!$selected) { throw 'picker-regression' }
                throw 'verified-before-consent'
            "#;
            let script = window_script()
                .replace("$response = $form.ShowDialog()", dialog)
                .replace(
                "'no-window' {",
                "'verified-before-consent' { 'verified-before-consent' }\n        'no-window' {",
            );
            let packet = json!({"script":script,"request":{"action":"select","offerSessionSend":true,"offerChatRead":true}});
            let output = tokio::time::timeout(
                Duration::from_secs(20),
                exchange(serde_json::to_vec(&packet).unwrap(), MAX_OUTPUT),
            )
            .await
            .unwrap()
            .unwrap();
            let response: Value = serde_json::from_slice(&output).unwrap();
            assert_eq!(response["error"], "verified-before-consent");
            assert_eq!(response["ok"], false);
        }

        #[cfg(not(target_vendor = "win7"))]
        #[tokio::test]
        #[ignore = "requires a real WeChat window already displaying the selected test chat"]
        async fn observes_the_open_test_chat_without_switching() {
            let recipient = std::env::var("KEEPWORK_WECHAT_TEST_CHAT").unwrap();
            let script = window_script().replace(
                "if ($request.action -eq 'select') {",
                "if ($request.action -eq 'candidate') {
                    $candidates=@(Get-Candidates)
                    if ($candidates.Count -ne 1) { throw 'no-window' }
                    $value=$candidates[0]
                } elseif ($request.action -eq 'select') {",
            );
            let packet = json!({"script":script,"request":{"action":"candidate"}});
            let output = exchange(serde_json::to_vec(&packet).unwrap(), MAX_OUTPUT)
                .await
                .unwrap();
            let mut response: Value = serde_json::from_slice(&output).unwrap();
            assert_eq!(response["ok"], true, "{}", response["error"]);
            let mut window = response["value"].take();
            window["chatReadVersion"] = json!(1);
            let input = json!({"action":"observe-chat","window":window,"recipient":recipient});
            let first = request(input.clone()).await.unwrap();
            let second = request(input).await.unwrap();
            assert_eq!(first, second);
            assert_eq!(first["recipient"], recipient);
            assert!(first["bubbleIds"]
                .as_array()
                .is_some_and(|ids| !ids.is_empty()));
            assert!(first["messages"].is_null());
        }

        #[tokio::test]
        async fn system_helper_reads_only_a_valid_window() {
            if !super::super::available() {
                return;
            }
            // A nonexistent process cannot own a WeChat window. This needs no real grant or GUI.
            let value = request(json!({
                "action": "read", "window": {"pid": i32::MAX, "hwnd": "1", "started": "1"}
            }))
            .await
            .unwrap();
            assert_eq!(value["expired"], true);
            assert!(value["rows"].is_null());
        }
    }
}

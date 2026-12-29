//! Transport for the same Windows picker, UI Automation checks and send receipt as the Node helper.
use super::PersonaError;
use serde_json::Value;

pub(super) fn available() -> bool {
    #[cfg(windows)]
    {
        static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *AVAILABLE.get_or_init(windows::probe)
    }
    #[cfg(target_os="macos")]
    { mac::available() }
    #[cfg(not(any(windows,target_os="macos")))]
    {
        false
    }
}

pub(super) async fn request(input: Value) -> Result<Value, PersonaError> {
    #[cfg(windows)]
    if available() {
        return windows::request(input).await;
    }
    #[cfg(target_os="macos")]
    if available() { return mac::request(input).await; }
    #[cfg(not(any(windows,target_os="macos")))]
    let _ = input;
    Err(PersonaError::unsupported(
        "本机未提供可用的 Windows PowerShell 5.1 和微信窗口组件",
    ))
}

#[cfg(target_os="macos")]
#[path="wechat_macos.rs"]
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
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const SCRIPT: &str = include_str!(concat!(env!("OUT_DIR"), "/wechat-window.ps1"));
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
        let read = async move {
            let mut bytes = Vec::new();
            stdout.take(limit + 1).read_to_end(&mut bytes).await?;
            if bytes.len() > limit as usize {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "WeChat response too large",
                ));
            }
            Ok(bytes)
        };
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

    pub(super) async fn request(mut input: Value) -> Result<Value, PersonaError> {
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
        let seconds = match action {
            "confirm-local-unbind" => 100,
            "select" => 125,
            "discover" => 10,
            "fill-draft" => 75,
            "fill-target-draft" | "submit-target-text" | "read-visual-chat" => 30,
            "read" | "verify-row" => 18,
            "directory" => 125,
            "read-chat" if input["rowKey"].is_string() => 125,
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
        let script = if action == "confirm-local-unbind" { CONFIRM_UNBIND } else { SCRIPT };
        let packet = serde_json::to_vec(&json!({"script":script,"request":input}))
            .map_err(|_| PersonaError::bad(failure))?;
        let limit = if action == "directory" {
            8 * 1024 * 1024
        } else if action == "read-chat" && input["includeHistory"] == true {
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
                if detail.is_empty() || detail == "WeChat window helper exited" {
                    PersonaError::bad(failure)
                } else {
                    PersonaError::bad(detail)
                }
            })?;
        let mut response: Value =
            serde_json::from_slice(&bytes).map_err(|_| PersonaError::bad(failure))?;
        if response["ok"] != true {
            return Err(PersonaError::bad(
                response["error"].as_str().unwrap_or(failure),
            ));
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
        async fn local_unbind_dialog_only_accepts_the_native_yes_result() {
            // Replace the interactive COM dialog, keeping the real PowerShell transport.
            for answer in [6, 7, -1] {
                let script = CONFIRM_UNBIND.lines().map(|line| {
                    if line.starts_with("$answer=") { format!("$answer={answer}") }
                    else { line.to_owned() }
                }).collect::<Vec<_>>().join("\n");
                assert!(!script.contains(".Popup("));
                let packet = json!({"script":script,"request":{"approved":true}});
                let output = exchange(serde_json::to_vec(&packet).unwrap(), MAX_OUTPUT).await.unwrap();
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
            let script = SCRIPT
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
            let script = SCRIPT.replace(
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

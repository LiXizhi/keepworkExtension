use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};
use uuid::Uuid;

const LOST: &str = "ssh-chat-disconnected";
const UNKNOWN: &str = "outcome-unknown";
const UNSUPPORTED: &str = "ssh-chat-unavailable";
const OUTPUT_LIMIT: u64 = 2 * 1024 * 1024;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Harness {
    Codebuddy,
    Workbuddy,
    Claude,
    Codex,
}

pub(super) struct Target {
    pub harness: Harness,
    pub thread_id: String,
    pub cwd: String,
}

impl Target {
    pub fn validate(&self) -> Result<(), String> {
        if !Uuid::parse_str(&self.thread_id)
            .is_ok_and(|id| id.hyphenated().to_string() == self.thread_id)
            || !self.cwd.starts_with('/')
            || self.cwd.len() > 4096
            || self.cwd.chars().any(char::is_control)
        {
            return Err("invalid-request".into());
        }
        Ok(())
    }

    pub fn command(&self) -> String {
        let (candidates, args) = match self.harness {
            Harness::Codebuddy | Harness::Workbuddy => (
                if self.harness == Harness::Workbuddy {
                    "workbuddy codebuddy cbc codebuddy-code"
                } else {
                    "codebuddy cbc codebuddy-code workbuddy"
                },
                r#"-p --resume "$thread" --output-format json --permission-mode default --tools "" --strict-mcp-config"#,
            ),
            Harness::Claude => (
                "claude",
                r#"-p --resume "$thread" --output-format json --permission-mode default --tools "" --strict-mcp-config"#,
            ),
            Harness::Codex => (
                "codex",
                r#"-a never -c "mcp_servers={}" exec --sandbox read-only --skip-git-repo-check --json resume "$thread" -"#,
            ),
        };
        // Only fixed provider arguments enter the remote shell command. The
        // path, session ID and prompt travel separately through stdin.
        format!(
            r#"sh -c 'printf "KPW-SSH-CHAT-1\n"
IFS= read -r cwd && IFS= read -r thread || exit 1
PATH="$PATH:$HOME/.local/bin"
for binary in {candidates}; do
    executable=$(command -v "$binary") || continue
    case "$executable" in /*) ;; *) continue ;; esac
    [ -f "$executable" ] && [ -x "$executable" ] || continue
    CDPATH= cd "$cwd" >/dev/null 2>&1 || {{ printf "cwd\n"; exit 1; }}
    printf "ready\n"
    IFS= read -r action && [ "$action" = send ] || exit 1
    exec "$executable" {args}
done
printf "missing\n"'"#
        )
    }
}

pub(super) struct Chat {
    target: Target,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Chat {
    pub async fn connect(
        target: Target,
        mut input: ChildStdin,
        output: ChildStdout,
    ) -> Result<Self, String> {
        let mut output = BufReader::new(output);
        let mut banner = [0; b"KPW-SSH-CHAT-1\n".len()];
        output.read_exact(&mut banner).await.map_err(|_| LOST)?;
        if &banner != b"KPW-SSH-CHAT-1\n" {
            return Err(UNSUPPORTED.into());
        }
        let identity = format!("{}\n{}\n", target.cwd, target.thread_id);
        input
            .write_all(identity.as_bytes())
            .await
            .map_err(|_| LOST)?;
        let mut status = [0; 1];
        output.read_exact(&mut status).await.map_err(|_| LOST)?;
        match status[0] {
            b'r' => {
                let mut rest = [0; 5];
                output.read_exact(&mut rest).await.map_err(|_| LOST)?;
                if &rest != b"eady\n" {
                    return Err(UNSUPPORTED.into());
                }
            }
            b'c' => return Err("ssh-chat-workspace-unavailable".into()),
            _ => return Err(UNSUPPORTED.into()),
        }
        Ok(Self {
            target,
            input,
            output,
        })
    }

    pub async fn send(self, child: &mut Child, text: String) -> Result<Value, String> {
        if text.trim().is_empty() || text.len() > 16000 || text.contains('\0') {
            return Err("invalid-request".into());
        }
        let Self {
            target,
            mut input,
            output,
        } = self;
        input.write_all(b"send\n").await.map_err(|_| UNKNOWN)?;
        input
            .write_all(text.as_bytes())
            .await
            .map_err(|_| UNKNOWN)?;
        drop(input);
        let mut bytes = Vec::new();
        output
            .take(OUTPUT_LIMIT + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| UNKNOWN)?;
        if bytes.len() as u64 > OUTPUT_LIMIT {
            return Err(UNKNOWN.into());
        }
        let status = child.wait().await.map_err(|_| UNKNOWN)?;
        let reply = response(&target, &bytes)?;
        if !status.success() {
            return Err(UNKNOWN.into());
        }
        Ok(json!({"reply":reply}))
    }
}

fn response(target: &Target, bytes: &[u8]) -> Result<String, String> {
    if target.harness != Harness::Codex {
        let value: Value = serde_json::from_slice(bytes).map_err(|_| UNKNOWN)?;
        if value["session_id"].as_str() != Some(target.thread_id.as_str()) {
            return Err(UNKNOWN.into());
        }
        if value["is_error"] == true || value["subtype"] != "success" {
            return Err("ssh-chat-cli-error".into());
        }
        return value["result"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .ok_or_else(|| UNKNOWN.into());
    }
    let mut matched = false;
    let mut complete = false;
    let mut replies = Vec::new();
    for line in bytes.split(|b| *b == b'\n').filter(|line| !line.is_empty()) {
        let event: Value = serde_json::from_slice(line).map_err(|_| UNKNOWN)?;
        match event["type"].as_str() {
            Some("thread.started") => {
                if event["thread_id"].as_str() != Some(target.thread_id.as_str()) {
                    return Err(UNKNOWN.into());
                }
                matched = true;
            }
            Some("item.completed") if event["item"]["type"] == "agent_message" => {
                if let Some(text) = event["item"]["text"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                {
                    replies.push(text.to_owned());
                }
            }
            Some("turn.completed") => complete = true,
            Some("turn.failed") if matched => return Err("ssh-chat-cli-error".into()),
            _ => {}
        }
    }
    if !matched || !complete || replies.is_empty() {
        return Err(UNKNOWN.into());
    }
    Ok(replies.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "4126cbe8-656e-4a94-89de-4967fb3ef8be";

    fn target(harness: Harness) -> Target {
        Target {
            harness,
            thread_id: ID.into(),
            cwd: "/a workspace".into(),
        }
    }

    #[test]
    fn native_reply_must_confirm_the_requested_session_and_completion() {
        let codebuddy = target(Harness::Codebuddy);
        let bytes = |id| {
            serde_json::to_vec(&json!({"session_id":id,"subtype":"success","result":"reply"}))
                .unwrap()
        };
        assert_eq!(response(&codebuddy, &bytes(ID)).unwrap(), "reply");
        assert_eq!(
            response(&codebuddy, &bytes("another")).unwrap_err(),
            UNKNOWN
        );
        let codex = target(Harness::Codex);
        let events = format!(
            "{}\n{}\n",
            json!({"type":"thread.started","thread_id":ID}),
            json!({"type":"item.completed","item":{"type":"agent_message","text":"reply"}})
        );
        assert_eq!(response(&codex, events.as_bytes()).unwrap_err(), UNKNOWN);
        assert_eq!(
            response(
                &codex,
                format!("{events}{{\"type\":\"turn.completed\"}}\n").as_bytes()
            )
            .unwrap(),
            "reply"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn workspace_and_multiline_prompt_reach_the_fixed_ssh_command_as_data() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Stdio;
        use tokio::process::Command;

        struct TestDirectory(std::path::PathBuf);
        impl Drop for TestDirectory {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let directory = TestDirectory(
            std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(Uuid::new_v4().to_string()),
        );
        std::fs::create_dir(&directory.0).unwrap();
        let workspace = directory.0.join("space ' $data");
        std::fs::create_dir(&workspace).unwrap();
        let binary = directory.0.join("codebuddy");
        std::fs::write(&binary, r#"#!/bin/sh
[ "$*" = "-p --resume $EXPECTED_ID --output-format json --permission-mode default --tools  --strict-mcp-config" ] || exit 10
[ "$PWD" = "$EXPECTED_CWD" ] || exit 11
[ "$(cat)" = "$EXPECTED_PROMPT" ] || exit 12
printf '{"session_id":"%s","subtype":"success","result":"same thread"}\n' "$EXPECTED_ID"
"#).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let target = Target {
            cwd: workspace.to_str().unwrap().into(),
            ..target(Harness::Codebuddy)
        };
        target.validate().unwrap();
        let prompt = "多行文字\n$just-text ' \"";
        let mut child = Command::new("/bin/sh")
            .args(["-c", &target.command()])
            .env("PATH", format!("{}:/bin:/usr/bin", directory.0.display()))
            .env("EXPECTED_CWD", &workspace)
            .env("EXPECTED_ID", ID)
            .env("EXPECTED_PROMPT", prompt)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let channel = Chat::connect(target, input, output).await.unwrap();
        assert_eq!(
            channel.send(&mut child, prompt.into()).await.unwrap(),
            json!({"reply":"same thread"})
        );
    }
}

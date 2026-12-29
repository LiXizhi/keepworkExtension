//! Single-message actions. Only local receipt data can select a remote target.
use super::service::{Binding, InboxStore, Inner};
use super::*;

fn key(chat: &str, id: &str) -> String {
    policy::sha256_hex(&[json!([chat, id]).to_string().as_bytes()])
}

pub(super) fn invalid() -> MessageError {
    MessageError::bad("消息不存在或状态已变化，请刷新会话。")
}

pub(super) fn checked(id: &str) -> bool {
    !id.starts_with('-') && dingtalk_quote::valid_id(id)
}

pub(super) fn remote_id<'a>(channel: &str, row: &'a Value) -> Option<&'a str> {
    if row["direction"] != "out"
        || row["sentAs"] == "bot"
        || matches!(
            row["state"].as_str(),
            Some("sending" | "pending" | "failed" | "unknown")
        )
    {
        return None;
    }
    let id = if row["remoteEvent"] == true
        || matches!(
            row["state"].as_str(),
            Some("synced" | "recovered" | "recovery-claimed")
        ) {
        row["id"].as_str()?
    } else if row["state"] == "sent" {
        row["remoteMessageId"].as_str()?
    } else {
        return None;
    };
    (checked(id) && (channel == "dingtalk" || (channel == "feishu" && id.starts_with("om_"))))
        .then_some(id)
}

pub(super) fn remote_chat(row: &Value) -> &str {
    row["remoteConversationId"]
        .as_str()
        .or_else(|| row["conversation"].as_str())
        .unwrap_or("")
}

/// The same owned local row selects every single-message remote operation.
pub(super) fn locate_message(
    inner: &Inner,
    groups: &[Value],
    agent: &str,
    input: &Value,
) -> Result<(Binding, Value), MessageError> {
    let field = |name: &str| {
        input[name]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(invalid)
    };
    let (id, chat, mid) = (
        field("binding")?,
        field("conversation")?,
        field("messageId")?,
    );
    if !checked(chat) || !checked(mid) || input["time"].as_i64().is_none() {
        return Err(invalid());
    }
    let binding = &inner.runs.get(id).ok_or_else(invalid)?.binding;
    if inner.closed
        || !matches!(binding.channel.as_str(), "feishu" | "dingtalk")
        || input["channel"] != binding.channel
    {
        return Err(invalid());
    }
    let store = inner.inbox.get(id).ok_or_else(invalid)?;
    let mut matches = store
        .messages
        .iter()
        .filter(|r| r["id"] == mid && r["conversation"] == chat);
    let row = matches.next().ok_or_else(invalid)?;
    if matches.next().is_some()
        || row["time"] != input["time"]
        || row["direction"] != input["direction"]
        || matches!(row["state"].as_str(), Some("sending" | "pending"))
        || (agent != "default-persona"
            && (row["kind"] == "direct"
                || !groups.iter().any(|g| {
                    g["id"] == chat
                        && g["channel"] == binding.channel
                        && g["account"] == binding.profile
                })))
    {
        return Err(invalid());
    }
    Ok((binding.clone(), row.clone()))
}

impl InboxStore {
    pub(super) fn removed(&self, chat: &str, id: &str) -> bool {
        !self.message_actions.is_empty()
            && self
                .message_actions
                .get(&key(chat, id))
                .is_some_and(|v| v == "removed")
    }

    pub(super) fn removed_row(&self, row: &Value) -> bool {
        let Some(id) = row["id"].as_str() else {
            return false;
        };
        self.removed(row["conversation"].as_str().unwrap_or(""), id)
            || self.removed(remote_chat(row), id)
    }

    pub(super) fn decorate_message_action(&self, channel: &str, row: &mut Value) {
        if super::read_receipts::read_status_target(channel, row).is_some() {
            row["canReadStatus"] = json!(true);
        }
        if let Some(id) = remote_id(channel, row) {
            let claimed = self
                .message_actions
                .contains_key(&key(remote_chat(row), id));
            if claimed {
                row["recallUnknown"] = json!(true);
            } else {
                row["canRecall"] = json!(true);
            }
        }
    }
}

fn persist(inner: &mut Inner, id: &str, next: InboxStore) -> Result<(), MessageError> {
    let mut snapshot: serde_json::Map<String, Value> = inner
        .inbox
        .iter()
        .filter(|(other, _)| other.as_str() != id)
        .map(|(other, b)| (other.clone(), b.to_json()))
        .collect();
    snapshot.insert(id.to_string(), next.to_json());
    refresh::atomic_json(&inner.home.join("inbox.json"), &Value::Object(snapshot))
        .map_err(|_| MessageError::bad("无法保存消息状态，请检查本机存储。"))?;
    inner.inbox.insert(id.to_string(), next);
    Ok(())
}

fn accepted(channel: &str, value: &Value, id: &str) -> bool {
    if !value.is_object() || value["dry_run"] == true || value["dryRun"] == true {
        return false;
    }
    for item in [value, &value["result"], &value["data"]] {
        if item == false
            || !item["error"].is_null()
            || item["success"] == false
            || item["ok"] == false
            || item["recalled"] == false
            || ["state", "status"].iter().any(|name| {
                item[*name].as_str().is_some_and(|s| {
                    !matches!(
                        s.to_ascii_lowercase().as_str(),
                        "success" | "ok" | "recalled" | "done"
                    )
                })
            })
            || item
                .get("code")
                .is_some_and(|code| code != 0 && code != "0")
            || ["messageId", "message_id", "openMessageId"]
                .iter()
                .any(|k| item.get(*k).is_some_and(|v| v != id))
        {
            return false;
        }
    }
    if channel == "feishu" {
        value.get("identity").is_none_or(|v| v == "user")
            && (value["code"] == 0 || (value["ok"] == true && value["data"].is_object()))
    } else {
        value["success"] == true
            || value["ok"] == true
            || value["result"] == true
            || value["result"]["success"] == true
            || value["result"]["recalled"] == true
            || value["recalled"] == true
    }
}

async fn verify_account(binding: &Binding) -> Result<(), MessageError> {
    if binding.channel == "feishu" {
        feishu_identity_checked(&binding.root, &binding.profile).await?;
    } else {
        let status = dingtalk::dingtalk_status(&binding.root, &binding.profile).await?;
        if !dingtalk::dingtalk_identity_matches(&status, &binding.profile) {
            return Err(MessageError::bad("钉钉账号已变化，未撤回。"));
        }
    }
    Ok(())
}

async fn recall(binding: &Binding, row: &Value, id: &str) -> bool {
    let reply = if binding.channel == "feishu" {
        let app = binding.profile.split(':').next().unwrap_or("");
        let args = [
            "im",
            "messages",
            "delete",
            "--message-id",
            id,
            "--as",
            "user",
            "--profile",
            app,
            "--format",
            "json",
            "--yes",
        ]
        .map(str::to_owned);
        lark_call(&args, &binding.root).await
    } else {
        let mut args = vec![
            "chat",
            "+messages-recall",
            "--msg-id",
            id,
            "--profile",
            &binding.profile,
            "--format",
            "json",
            "--yes",
        ];
        // A peer's ID is not an openConversationId. Let DWS resolve direct chats.
        if row["kind"] != "direct" {
            args.extend(["--conversation-id", remote_chat(row)]);
        }
        dws_call(
            &args.into_iter().map(str::to_owned).collect::<Vec<_>>(),
            &binding.root,
        )
        .await
    };
    reply.is_ok_and(|v| accepted(&binding.channel, &v, id))
}

impl MessagingService {
    pub(crate) async fn inbox_message_action(
        &self,
        owner: &str,
        agent: &str,
        input: &Value,
    ) -> Result<Value, MessageError> {
        let field = |name: &str| {
            input[name]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(invalid)
        };
        let (id, chat, mid) = (
            field("binding")?,
            field("conversation")?,
            field("messageId")?,
        );
        let action = field("action")?;
        if !matches!(action, "delete" | "recall")
            || input["confirmed"] != true
            || !checked(chat)
            || !checked(mid)
            || input["time"].as_i64().is_none()
        {
            return Err(invalid());
        }
        self.assert_agent_binding(owner, agent, id)?;
        let groups = self.personas.persona_messaging_groups(owner, agent);
        let (binding, row) = locate_message(&self.lock(), &groups, agent, input)?;
        let remote = remote_id(&binding.channel, &row);
        let remote_key = remote.map(|native| key(remote_chat(&row), native));
        if action == "recall" {
            let native = remote.ok_or_else(invalid)?;
            if !checked(remote_chat(&row))
                || self.lock().inbox.get(id).is_none_or(|store| {
                    store
                        .message_actions
                        .contains_key(&key(remote_chat(&row), native))
                })
            {
                return Err(invalid());
            }
            verify_account(&binding).await?;
            self.assert_agent_binding(owner, agent, id)?;
            let groups = self.personas.persona_messaging_groups(owner, agent);
            {
                let mut inner = self.lock();
                let (live, current) = locate_message(&inner, &groups, agent, input)?;
                if live.profile != binding.profile || live.root != binding.root || current != row {
                    return Err(invalid());
                }
                let mut next = inner.inbox[id].clone();
                let claim = remote_key.clone().ok_or_else(invalid)?;
                if next
                    .message_actions
                    .insert(claim, "unknown".into())
                    .is_some()
                {
                    return Err(MessageError::bad("已请求撤回，请在原会话核实。"));
                }
                // Reserve before dispatch. A lost response or restart must never replay it.
                persist(&mut inner, id, next)?;
            }
            if !recall(&binding, &row, native).await {
                self.bump_events();
                return Ok(json!({"state":"unknown","messageId":mid}));
            }
        }
        let owners = {
            let mut inner = self.lock();
            let live = &inner.runs.get(id).ok_or_else(invalid)?.binding;
            if live.profile != binding.profile
                || live.root != binding.root
                || live.channel != binding.channel
            {
                return Err(invalid());
            }
            let mut next = inner.inbox.get(id).ok_or_else(invalid)?.clone();
            if action == "delete" && !next.messages.iter().any(|r| r == &row) {
                return Err(invalid());
            }
            next.message_actions
                .insert(key(chat, mid), "removed".into());
            if let (Some(native), Some(claim)) = (remote, remote_key) {
                next.message_actions.insert(claim, "removed".into());
                next.message_actions
                    .insert(key(chat, native), "removed".into());
            }
            next.messages.retain(|r| {
                !(r["conversation"] == chat && r["id"] == mid
                    || remote.is_some()
                        && remote_chat(r) == remote_chat(&row)
                        && remote_id(&binding.channel, r) == remote)
            });
            persist(&mut inner, id, next)?;
            lifecycle::binding_owners(&inner, id)
        };
        self.bump_owners(owners);
        self.bump_events();
        Ok(json!({"state":if action == "recall" {"recalled"} else {"deleted"}, "messageId":mid}))
    }
}

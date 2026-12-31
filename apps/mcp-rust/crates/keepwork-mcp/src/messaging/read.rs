//! Explicit DingTalk conversation red points and verified native read positions.

use super::dingtalk::{dingtalk_call_checked, dingtalk_identity_matches, dingtalk_status};
use super::policy::now_ms;
use super::*;

fn failed(value: &Value) -> bool {
    value.get("error").is_some_and(|error| !error.is_null())
        || value["isError"].as_bool() == Some(true)
        || value["success"].as_bool() == Some(false)
        || value.as_bool() == Some(false)
        || value["partial"].as_bool() == Some(true)
        || value["failedCount"].as_u64().is_some_and(|count| count > 0)
        || value["failures"]
            .as_array()
            .is_some_and(|failures| !failures.is_empty())
}

impl MessagingService {
    #[allow(
        clippy::too_many_arguments,
        reason = "Preserve the existing inbox request API"
    )]
    pub async fn inbox_action_request(
        &self,
        owner: &str,
        agent_id: &str,
        id: &str,
        conversation: &str,
        action: &str,
        sync_remote: bool,
        read_position: Option<&Value>,
    ) -> Result<Value, MessageError> {
        if let Some(position) = read_position {
            if !sync_remote || action != "read" {
                return Err(MessageError::bad("Invalid readPosition"));
            }
            return self
                .inbox_read_position(owner, agent_id, id, conversation, position)
                .await;
        }
        if !sync_remote && action == "read" {
            return self.inbox_read_local(owner, agent_id, id, conversation);
        }
        if !sync_remote {
            return self.inbox_action(owner, agent_id, id, conversation, action);
        }
        if action != "read"
            || conversation.is_empty()
            || conversation.len() > 4096
            || conversation.contains('\0')
        {
            return Err(MessageError::bad("Invalid remote read request"));
        }
        self.assert_agent_binding(owner, agent_id, id)?;
        let (binding, now, future, peer) = {
            let inner = self.lock();
            let run = inner
                .runs
                .get(id)
                .ok_or_else(|| MessageError::bad("Messaging configuration not found"))?;
            if run.binding.channel != "dingtalk" {
                return Err(MessageError::unsupported("当前渠道不支持同步钉钉红点"));
            }
            let rows = &inner
                .inbox
                .get(id)
                .ok_or_else(|| MessageError::bad("请选择已有会话"))?
                .messages;
            let target = rows
                .iter()
                .rev()
                .find(|row| row["conversation"].as_str() == Some(conversation))
                .ok_or_else(|| MessageError::bad("请选择已有会话"))?;
            let peer = if target["kind"].as_str() == Some("direct") {
                rows.iter()
                    .rev()
                    .find(|row| {
                        row["conversation"].as_str() == Some(conversation)
                            && row["direction"].as_str() == Some("in")
                            && row["kind"].as_str() == Some("direct")
                    })
                    .and_then(|row| row["sender"].as_str())
                    .filter(|peer| !peer.is_empty())
                    .ok_or_else(|| MessageError::bad("无法确认钉钉单聊对象，请同步对方消息后重试"))?
                    .to_string()
            } else {
                String::new()
            };
            let now = now_ms();
            let future: Vec<String> = rows
                .iter()
                .filter(|row| {
                    row["conversation"].as_str() == Some(conversation)
                        && row["direction"].as_str() == Some("in")
                        && row["time"].as_i64().is_some_and(|time| time > now)
                })
                .filter_map(|row| row["id"].as_str().map(str::to_string))
                .collect();
            (run.binding.clone(), now, future, peer)
        };
        let check = || -> Result<(), MessageError> {
            self.assert_agent_binding(owner, agent_id, id)?;
            // Persona access is read outside the messaging lock, matching inbox views.
            let groups = self.personas.persona_messaging_groups(owner, agent_id);
            let inner = self.lock();
            let run = inner
                .runs
                .get(id)
                .ok_or_else(|| MessageError::bad("Messaging configuration not found"))?;
            if inner.closed
                || run.binding.root != binding.root
                || run.binding.profile != binding.profile
                || run.binding.channel != binding.channel
            {
                return Err(MessageError::bad("渠道已切换，请重新打开此会话"));
            }
            if agent_id != "default-persona"
                && !groups.iter().any(|group| {
                    group["channel"] == "dingtalk"
                        && group["account"].as_str() == Some(binding.profile.as_str())
                        && group["id"].as_str() == Some(conversation)
                })
            {
                return Err(MessageError::bad("群聊未分配给此智能体"));
            }
            Ok(())
        };
        check()?;
        let status = dingtalk_status(&binding.root, &binding.profile).await?;
        if failed(&status) || !dingtalk_identity_matches(&status, &binding.profile) {
            return Err(MessageError::bad(
                "DWS identity does not match configured profile",
            ));
        }
        check()?;
        let remote = if peer.is_empty() {
            conversation.to_string()
        } else {
            let result = dingtalk_call_checked(
                &binding.root,
                &[
                    "chat".into(),
                    "+conversation-info".into(),
                    "--open-dingtalk-id".into(),
                    peer.clone(),
                    "--profile".into(),
                    binding.profile.clone(),
                    "-f".into(),
                    "json".into(),
                ],
            )
            .await?;
            let data = result
                .get("result")
                .or_else(|| result.get("data"))
                .unwrap_or(&result);
            let info = &data["conversationInfo"];
            let remote = info["openConversationId"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or_else(|| MessageError::bad("无法确认钉钉单聊会话，请重新同步消息后重试"))?;
            if failed(&result)
                || failed(data)
                || info["singleChat"].as_bool() != Some(true)
                || (conversation != peer && remote != conversation)
            {
                return Err(MessageError::bad(
                    "无法确认钉钉单聊会话，请重新同步消息后重试",
                ));
            }
            remote.to_string()
        };
        check()?;
        let result = dingtalk_call_checked(
            &binding.root,
            &[
                "chat".into(),
                "clear-red-point".into(),
                "--conversation-id".into(),
                remote,
                "--profile".into(),
                binding.profile.clone(),
                "-f".into(),
                "json".into(),
            ],
        )
        .await?;
        let data = result
            .get("result")
            .or_else(|| result.get("data"))
            .unwrap_or(&result);
        if failed(&result)
            || failed(data)
            || !(result["success"].as_bool() == Some(true)
                || data["success"].as_bool() == Some(true)
                || data.as_bool() == Some(true))
        {
            return Err(MessageError::bad("钉钉红点同步结果未确认，请重试"));
        }
        check()?;
        let mut inner = self.lock();
        let box_ = inner.inbox.entry(id.to_string()).or_default();
        let read = box_.read.entry(conversation.to_string()).or_default();
        *read = (*read).max(now);
        let ids = box_
            .read_future
            .entry(conversation.to_string())
            .or_default();
        for id in future {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        self.save_inbox(&inner);
        if let Some(run) = inner.runs.get(id) {
            self.persist_run(run);
        }
        let owners = super::lifecycle::binding_owners(&inner, id);
        drop(inner);
        self.bump_owners(owners);
        Ok(json!({"ok":true,"remoteSynced":true}))
    }
}

impl MessagingService {
    // Commit the local cursor independently. A storage failure must be visible
    // before the browser is allowed to issue a remote acknowledgement.
    fn inbox_read_local(
        &self,
        owner: &str,
        agent: &str,
        binding_id: &str,
        conversation: &str,
    ) -> Result<Value, MessageError> {
        self.assert_agent_binding(owner, agent, binding_id)?;
        let mut inner = self.lock();
        if inner.closed || !inner.runs.contains_key(binding_id) {
            return Err(MessageError::bad("Messaging configuration not found"));
        }
        let mut next = inner.inbox.get(binding_id).cloned().unwrap_or_default();
        let read = next
            .read
            .get(conversation)
            .copied()
            .unwrap_or(0)
            .max(now_ms());
        next.read.insert(conversation.into(), read);
        let future = next
            .messages
            .iter()
            .filter(|message| {
                message["conversation"] == conversation
                    && message["direction"] == "in"
                    && message["time"].as_i64().is_some_and(|time| time > read)
            })
            .filter_map(|message| message["id"].as_str().map(str::to_owned))
            .collect();
        next.read_future.insert(conversation.into(), future);
        let mut snapshot: serde_json::Map<String, Value> = inner
            .inbox
            .iter()
            .filter(|(other, _)| other.as_str() != binding_id)
            .map(|(other, store)| (other.clone(), store.to_json()))
            .collect();
        snapshot.insert(binding_id.into(), next.to_json());
        super::refresh::atomic_json(&self.home.join("inbox.json"), &Value::Object(snapshot))
            .map_err(|_| MessageError::bad("无法保存本机已读状态，请检查本机存储后重试。"))?;
        inner.inbox.insert(binding_id.into(), next);
        let owners = super::lifecycle::binding_owners(&inner, binding_id);
        drop(inner);
        self.bump_owners(owners);
        self.bump_events();
        Ok(json!({"ok":true}))
    }

    async fn inbox_read_position(
        &self,
        owner: &str,
        agent: &str,
        id: &str,
        conversation: &str,
        position: &Value,
    ) -> Result<Value, MessageError> {
        use super::message_actions::{checked, invalid, locate_message, remote_chat};
        if !position.is_object()
            || position["direction"] != "in"
            || position["channel"] != "dingtalk"
        {
            return Err(invalid());
        }
        // Native IDs only come from the original owned inbound row. Browser
        // provided remoteConversationId/remoteMessageId fields never select it.
        let input = json!({"binding":id,"conversation":conversation,
            "messageId":position["messageId"],"time":position["time"],
            "direction":"in","channel":"dingtalk"});
        self.assert_agent_binding(owner, agent, id)?;
        let groups = self.personas.persona_messaging_groups(owner, agent);
        let (binding, row, generation) = {
            let inner = self.lock();
            let (binding, row) = locate_message(&inner, &groups, agent, &input)?;
            let generation = inner.runs.get(id).ok_or_else(invalid)?.generation;
            (binding, row, generation)
        };
        if binding.channel != "dingtalk"
            || !matches!(row["kind"].as_str(), Some("group" | "mention" | "direct"))
            || matches!(
                row["state"].as_str(),
                Some("failed" | "unknown" | "pending" | "sending")
            )
            || row["localTextReply"] == true
            || row["time"].as_i64().is_none_or(|time| time <= 0)
            || !checked(remote_chat(&row))
        {
            return Err(invalid());
        }
        let native_message_id = row["id"].as_str().ok_or_else(invalid)?;
        let context = || {
            self.assert_agent_binding(owner, agent, id)?;
            let groups = self.personas.persona_messaging_groups(owner, agent);
            let inner = self.lock();
            let (live, current) = locate_message(&inner, &groups, agent, &input)?;
            if live.profile != binding.profile
                || live.root != binding.root
                || live.channel != binding.channel
                || live.agent_owner != binding.agent_owner
                || live.agent_id != binding.agent_id
                || live.peers != binding.peers
                || inner.switching.contains("dingtalk")
                || inner
                    .runs
                    .get(id)
                    .is_none_or(|run| run.generation != generation)
                || current != row
            {
                return Err(invalid());
            }
            Ok(())
        };
        context()?;
        let verify_account = || async {
            let status = dingtalk_status(&binding.root, &binding.profile).await?;
            if failed(&status) || !dingtalk_identity_matches(&status, &binding.profile) {
                return Err(MessageError::bad("钉钉账号已变化，请重新连接后同步已读。"));
            }
            Ok(())
        };
        verify_account().await?;
        context()?;
        let mut native_conversation = remote_chat(&row).to_owned();
        if row["kind"] == "direct" {
            let peer = row["sender"]
                .as_str()
                .filter(|peer| checked(peer))
                .ok_or_else(invalid)?;
            let result = dingtalk_call_checked(
                &binding.root,
                &[
                    "chat".into(),
                    "+conversation-info".into(),
                    "--open-dingtalk-id".into(),
                    peer.into(),
                    "--profile".into(),
                    binding.profile.clone(),
                    "--format".into(),
                    "json".into(),
                ],
            )
            .await?;
            context()?;
            let data = result
                .get("result")
                .or_else(|| result.get("data"))
                .unwrap_or(&result);
            let info = &data["conversationInfo"];
            let native = info["openConversationId"]
                .as_str()
                .filter(|id| checked(id))
                .ok_or_else(invalid)?;
            if failed(&result)
                || failed(data)
                || info["singleChat"] != true
                || (row.get("remoteConversationId").is_some() && native != native_conversation)
                || (conversation != peer && conversation != native)
            {
                return Err(invalid());
            }
            native_conversation = native.into();
        }
        context()?;
        let result = dingtalk_call_checked(
            &binding.root,
            &[
                "chat".into(),
                "mark-read".into(),
                "--conversation-id".into(),
                native_conversation.clone(),
                "--message-id".into(),
                native_message_id.into(),
                "--profile".into(),
                binding.profile.clone(),
                "--format".into(),
                "json".into(),
            ],
        )
        .await?;
        context()?;
        verify_account().await?;
        context()?;
        let data = result
            .get("result")
            .or_else(|| result.get("data"))
            .unwrap_or(&result);
        if failed(&result)
            || failed(data)
            || result["dry_run"] == true
            || result["dryRun"] == true
            || [&result, data].iter().any(|part| {
                part["ok"] == false
                    || part
                        .get("errorMsg")
                        .is_some_and(|message| !message.is_null() && message != "")
                    || part["uncertain"] == true
                    || part["dry_run"] == true
                    || part["dryRun"] == true
                    || ["state", "status"].iter().any(|name| {
                        part[*name].as_str().is_some_and(|status| {
                            !matches!(
                                status.to_ascii_lowercase().as_str(),
                                "success" | "ok" | "done" | "read"
                            )
                        })
                    })
                    || part
                        .get("code")
                        .is_some_and(|code| !code.is_null() && code != 0 && code != "0")
                    || part
                        .get("errorCode")
                        .is_some_and(|code| !code.is_null() && code != 0 && code != "0")
                    || part
                        .get("messageId")
                        .is_some_and(|value| value != native_message_id)
                    || part
                        .get("conversationId")
                        .is_some_and(|value| value != native_conversation.as_str())
            })
            || !(result["success"] == true || data["success"] == true || data == &json!(true))
        {
            return Err(MessageError::bad("钉钉已读同步结果未确认，请重试"));
        }
        // Remote completion never advances (or restores) the independent local
        // cursor, including on retry and when a new message arrived meanwhile.
        Ok(
            json!({"ok":true,"remoteSynced":true,"readPositionSynced":true,
            "messageId":native_message_id,"time":row["time"],"conversation":conversation}),
        )
    }
}

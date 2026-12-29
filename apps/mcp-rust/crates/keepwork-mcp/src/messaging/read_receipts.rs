//! Read-only native DingTalk receipts. Recipient lists are never persisted.
use super::message_actions::{checked, invalid, locate_message, remote_chat, remote_id};
use super::service::Binding;
use super::*;

/// Direct-chat local conversation IDs may be peer IDs, so only groups are exposed.
pub(super) fn read_status_target<'a>(channel: &str, row: &'a Value) -> Option<(&'a str, &'a str)> {
    if channel != "dingtalk" || row["kind"] != "group" || !checked(remote_chat(row)) {
        return None;
    }
    Some((remote_chat(row), remote_id(channel, row)?))
}

fn unavailable(message: &str) -> MessageError {
    MessageError {
        status: 502,
        message: message.into(),
        code: Some("READ_STATUS_UNAVAILABLE"),
        conflict: None,
    }
}

async fn verify_account(binding: &Binding) -> Result<(), MessageError> {
    let status = dingtalk::dingtalk_status(&binding.root, &binding.profile).await?;
    if !dingtalk::dingtalk_identity_matches(&status, &binding.profile) {
        return Err(MessageError::bad(
            "钉钉账号已变化，请重新连接后查询阅读状态。",
        ));
    }
    Ok(())
}

fn normalize(value: &Value, message_id: &str, conversation: &str) -> Result<Value, MessageError> {
    let malformed = || unavailable("钉钉未返回有效的消息阅读状态，请稍后重试。");
    if value["success"] != true
        || value
            .get("errorCode")
            .is_some_and(|v| !v.is_null() && v != 0 && v != "0")
        || value.get("error").is_some_and(|v| !v.is_null())
        || value
            .get("errorMsg")
            .is_some_and(|v| !v.is_null() && v != "")
        || value["result"]["messageStatus"] != "SUCCESS"
    {
        return Err(malformed());
    }
    let rows = value["result"]["memberReadStatusList"]
        .as_array()
        .ok_or_else(malformed)?;
    let mut members: Vec<Value> = Vec::new();
    let mut indices: HashMap<String, usize> = HashMap::new();
    let mut conflicts = HashSet::new();
    for row in rows {
        let id = row["openDingTalkId"]
            .as_str()
            .filter(|id| checked(id))
            .ok_or_else(malformed)?;
        let status = match row["readStatus"].as_str() {
            Some("READ") => "read",
            Some("UNREAD") => "unread",
            _ => "unknown",
        };
        let name = dingtalk::ding_display_name(&row["userNick"], id).unwrap_or_default();
        let mut member = json!({"id":id,"name":name,"status":status});
        if status == "read" {
            if let Some(time) = row["readTime"]
                .as_str()
                .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
            {
                member["readAt"] = json!(time);
            }
        }
        if let Some(index) = indices.get(id).copied() {
            let previous = &mut members[index];
            if previous["status"] != status || conflicts.contains(id) {
                conflicts.insert(id.to_owned());
                previous["status"] = json!("unknown");
                previous.as_object_mut().unwrap().remove("readAt");
            } else if previous["readAt"].is_null() && !member["readAt"].is_null() {
                previous["readAt"] = member["readAt"].clone();
            }
            if previous["name"] == "" {
                previous["name"] = member["name"].clone();
            }
        } else {
            indices.insert(id.to_owned(), members.len());
            members.push(member);
        }
    }
    let read = members.iter().filter(|row| row["status"] == "read").count();
    let unread = members
        .iter()
        .filter(|row| row["status"] == "unread")
        .count();
    let unknown = members.len() - read - unread;
    let incomplete = [value, &value["result"]].iter().any(|part| {
        part["complete"] == false || part["partial"] == true || part["hasMore"] == true
    });
    Ok(json!({
        "messageId":message_id,"conversation":conversation,
        "unreadCount":unread,"readCount":read,"unknownCount":unknown,
        "complete":!members.is_empty() && unknown == 0 && !incomplete,
        "members":members,"queriedAt":policy::now_ms(),
    }))
}

impl MessagingService {
    pub(crate) async fn inbox_message_read_status(
        &self,
        owner: &str,
        agent: &str,
        input: &Value,
    ) -> Result<Value, MessageError> {
        let id = input["binding"].as_str().ok_or_else(invalid)?;
        self.assert_agent_binding(owner, agent, id)?;
        let groups = self.personas.persona_messaging_groups(owner, agent);
        let (binding, row) = locate_message(&self.lock(), &groups, agent, input)?;
        let (chat, mid) = read_status_target(&binding.channel, &row).ok_or_else(invalid)?;
        // Recheck both ownership and the complete local row across every native await.
        let context = || {
            self.assert_agent_binding(owner, agent, id)?;
            let groups = self.personas.persona_messaging_groups(owner, agent);
            let (live, current) = locate_message(&self.lock(), &groups, agent, input)?;
            if live.profile != binding.profile
                || live.root != binding.root
                || live.channel != binding.channel
                || current != row
            {
                return Err(invalid());
            }
            Ok(())
        };
        verify_account(&binding).await?;
        context()?;
        let args = [
            "chat",
            "+messages-read-status",
            "--conversation-id",
            chat,
            "--message-id",
            mid,
            "--profile",
            &binding.profile,
            "--format",
            "json",
        ]
        .map(str::to_owned);
        let result = dws_call(&args, &binding.root).await.map_err(|_| {
            unavailable("无法查询钉钉消息阅读状态，请检查登录、权限和 CLI 版本后重试。")
        })?;
        context()?;
        verify_account(&binding).await?;
        context()?;
        normalize(
            &result,
            row["id"].as_str().ok_or_else(invalid)?,
            row["conversation"].as_str().ok_or_else(invalid)?,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(members: Value) -> Value {
        json!({"success":true,"errorCode":null,"errorMsg":null,
            "result":{"messageStatus":"SUCCESS","memberReadStatusList":members}})
    }

    #[test]
    fn read_receipts_normalize_exact_native_status_without_inference() {
        let value = normalize(&reply(json!([
            {"openDingTalkId":"u1","userNick":"小明","readStatus":"READ","readTime":"2026-12-29 12:33:36"},
            {"openDingTalkId":"u2","userNick":"小红","readStatus":"UNREAD"},
            {"openDingTalkId":"u3","readStatus":"PENDING"},
            {"openDingTalkId":"u4"}
        ])), "local", "group").unwrap();
        assert_eq!(value["readCount"], 1);
        assert_eq!(value["unreadCount"], 1);
        assert_eq!(value["unknownCount"], 2);
        assert_eq!(value["complete"], false);
        assert_eq!(value["messageId"], "local");
        assert_eq!(value["conversation"], "group");
        assert_eq!(value["members"][0]["readAt"], "2026-12-29 12:33:36");
        assert_eq!(value["members"][3]["name"], "");
        assert!(value["queriedAt"].as_i64().is_some());
    }

    #[test]
    fn read_receipts_deduplicate_members_and_keep_conflicting_status_unknown() {
        let value = normalize(
            &reply(json!([
                {"openDingTalkId":"u1","readStatus":"READ"},
                {"openDingTalkId":"u1","userNick":"小明","readStatus":"READ","readTime":"time"},
                {"openDingTalkId":"u2","readStatus":"UNREAD"},
                {"openDingTalkId":"u2","readStatus":"READ","readTime":"time"},
                {"openDingTalkId":"u2","readStatus":"READ"}
            ])),
            "local",
            "group",
        )
        .unwrap();
        assert_eq!(value["members"].as_array().unwrap().len(), 2);
        assert_eq!(value["readCount"], 1);
        assert_eq!(value["unreadCount"], 0);
        assert_eq!(value["unknownCount"], 1);
        assert_eq!(value["members"][0]["name"], "小明");
        assert_eq!(value["members"][0]["readAt"], "time");
        assert!(value["members"][1].get("readAt").is_none());
        assert_eq!(value["complete"], false);
    }

    #[test]
    fn read_receipts_empty_list_is_incomplete_and_explicit_members_can_be_complete() {
        let empty = normalize(&reply(json!([])), "local", "group").unwrap();
        assert_eq!(empty["complete"], false);
        assert_eq!(empty["readCount"], 0);
        assert_eq!(empty["unreadCount"], 0);
        let full = normalize(
            &reply(json!([
                {"openDingTalkId":"u1","readStatus":"READ"},
                {"openDingTalkId":"u2","readStatus":"UNREAD"}
            ])),
            "local",
            "group",
        )
        .unwrap();
        assert_eq!(full["complete"], true);
    }

    #[test]
    fn read_receipts_respect_explicit_incomplete_markers_at_either_envelope_level() {
        let good = reply(json!([{"openDingTalkId":"u1","readStatus":"UNREAD"}]));
        for target in ["", "/result"] {
            for (key, marker) in [("complete", false), ("partial", true), ("hasMore", true)] {
                let mut partial = good.clone();
                partial.pointer_mut(target).unwrap()[key] = json!(marker);
                let value = normalize(&partial, "local", "group").unwrap();
                assert_eq!(value["complete"], false);
                assert_eq!(value["unreadCount"], 1);
                assert_eq!(value["unknownCount"], 0);
            }
        }
    }

    #[test]
    fn read_receipts_reject_business_failure_missing_lists_and_unidentifiable_members() {
        let good = reply(json!([{"openDingTalkId":"u1","readStatus":"READ"}]));
        let mut cases = vec![
            json!({}),
            json!({"success":true}),
            reply(json!(null)),
            reply(json!([{}])),
            reply(json!([{"openDingTalkId":"--option"}])),
        ];
        for (path, value) in [
            ("/success", json!(false)),
            ("/errorCode", json!("DENIED")),
            ("/errorMsg", json!("private diagnostic")),
            ("/result/messageStatus", json!("PENDING")),
            ("/result/memberReadStatusList", json!({})),
        ] {
            let mut bad = good.clone();
            *bad.pointer_mut(path).unwrap() = value;
            cases.push(bad);
        }
        for value in cases {
            let error = normalize(&value, "local", "group").unwrap_err();
            assert_eq!(error.code, Some("READ_STATUS_UNAVAILABLE"));
            assert!(!error.message.contains("DENIED"));
        }
    }
}

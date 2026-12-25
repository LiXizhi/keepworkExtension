//! Voluntary sender choice for one verified group. No group, app or permission
//! is ever created by checking membership or changing local delivery.
use super::*;
use crate::messaging::{feishu::feishu_page, refresh::atomic_json, service::FeishuBotMention};

fn member(list: &Value, group: &str) -> Result<bool, MessageError> {
    let rows = list["chats"]
        .as_array()
        .ok_or_else(|| MessageError::bad("暂时无法核对机器人所在的群。"))?;
    Ok(rows.iter().any(|row| {
        row["chat_id"] == group && row["chat_mode"] != "p2p" && row["chat_status"] != "dissolved"
    }))
}

fn display_name(value: &Value) -> &str {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.chars().count() <= 80
                && !s.chars().any(char::is_control)
                && !s.contains(['【', '】', '<', '>'])
                && !regex_is_match(r"(?:cli|ou|oc|om|on|od)_\w+", s)
        })
        .unwrap_or_default()
}

async fn inspect_group(b: &Binding, group: &str) -> Result<Value, MessageError> {
    let status = feishu_status(&b.root, Some(&b.profile))
        .await
        .map_err(|e| MessageError::bad(e.message))?;
    parse_feishu_identity(&status, Some(&b.profile)).map_err(|e| MessageError::bad(e.message))?;
    let profile = b.profile.split(':').next().unwrap_or_default();
    let bot = &status["identities"]["bot"];
    let user_name = display_name(&status["identities"]["user"]["userName"]);
    let bot_name = display_name(&bot["appName"]);
    let details = lark_call(
        &[
            "im".into(),
            "chats".into(),
            "get".into(),
            "--chat-id".into(),
            group.into(),
            "--as".into(),
            "user".into(),
            "--profile".into(),
            profile.into(),
            "--format".into(),
            "json".into(),
        ],
        &b.root,
    )
    .await
    .map_err(|_| MessageError::bad("无法核对群聊，请确认你仍在该群中。"))?;
    let chat = feishu_page(&details);
    if !chat["external"].is_boolean()
        || chat["chat_mode"] != "group"
        || chat["chat_status"] != "normal"
        || chat.get("chat_id").is_some_and(|v| v != group)
    {
        return Err(MessageError::bad("仅支持已加入且可核实的正常群聊。"));
    }
    let ready = bot["available"] == true
        && bot["verified"] == true
        && bot["status"] == "ready"
        && !user_name.is_empty()
        && !bot_name.is_empty();
    let joined = if ready {
        let list = lark_call(
            &[
                "im".into(),
                "+chat-list".into(),
                "--types".into(),
                "group".into(),
                "--as".into(),
                "bot".into(),
                "--profile".into(),
                profile.into(),
                "--page-size".into(),
                "100".into(),
                "--page-all".into(),
                "--page-limit".into(),
                "10".into(),
                "--format".into(),
                "json".into(),
            ],
            &b.root,
        )
        .await
        .map_err(|_| {
            MessageError::bad("无法获取机器人所在的群，请检查应用的机器人和群信息权限。")
        })?;
        member(&feishu_page(&list), group)?
    } else {
        false
    };
    let mut info = json!({"accountName":user_name,"botName":bot_name,"ready":ready,"joined":joined,"external":chat["external"]});
    if joined
        && bot["openId"]
            .as_str()
            .is_some_and(|id| regex_is_match(r"^ou_[A-Za-z0-9_-]{1,128}$", id))
        && bot["openId"] != status["identities"]["user"]["openId"]
    {
        info["botOpenId"] = bot["openId"].clone();
    }
    Ok(info)
}

impl MessagingService {
    pub(super) async fn feishu_group_delivery(
        &self,
        owner: &str,
        agent: &str,
        id: &str,
        input: &Value,
    ) -> Result<Value, MessageError> {
        let group = input["group"]
            .as_str()
            .filter(|s| regex_is_match(r"^oc_[A-Za-z0-9_-]{1,128}$", s))
            .ok_or_else(|| MessageError::bad("请从群列表选择群聊。"))?;
        let mutation = input["action"] == "group-sender";
        let enable = input["sender"] == "bot";
        if mutation && (input["confirmed"] != true || (!enable && input["sender"] != "user")) {
            return Err(MessageError::bad("请先确认该群的回复身份。"));
        }
        let selected = |b: &Binding| b.feishu_bot_reply_groups.iter().any(|s| s == group);
        let original = self.with_feishu_binding(owner, agent, id, |_, b, _| {
            if input["profile"] != b.profile
                || input["root"] != b.root
                || (mutation && (input["expectedBot"] != selected(b) || selected(b) == enable))
            {
                return Err(MessageError::bad(CHANGED));
            }
            Ok(b.clone())
        })?;
        // Revocation must work even if the app has been removed or logged out.
        let mut info = if !mutation || enable {
            inspect_group(&original, group).await?
        } else {
            json!({})
        };
        if mutation
            && enable
            && (info["joined"] != true
                || info["ready"] != true
                || input["botName"] != info["botName"]
                || input["accountName"] != info["accountName"])
        {
            return Err(MessageError::bad(
                "机器人或账号已变化，请重新检查入群状态。",
            ));
        }
        // Older clients confirm only @user in an external group.
        let mention = input.get("mentionBotId");
        if mutation
            && enable
            && (mention.is_some() || info["external"] != true)
            && (mention.and_then(Value::as_str).is_none() || mention != info.get("botOpenId"))
        {
            return Err(MessageError::bad(
                "请重新核对该群机器人，并确认是否回复 @ 机器人的消息。",
            ));
        }
        let owners = self.with_feishu_binding(owner, agent, id, |inner, b, _| {
            if b.root != original.root
                || b.profile != original.profile
                || selected(b) != selected(&original)
            {
                return Err(MessageError::bad(CHANGED));
            }
            info["enabled"] = json!(selected(b));
            if !mutation {
                return Ok(Vec::new());
            }
            let run = &inner.runs[id];
            if run.active.contains_key(group)
                || run.queues.get(group).is_some_and(|q| !q.is_empty())
            {
                return Err(MessageError::bad("该群正在代答，请稍后再切换身份。"));
            }
            let mut next = b.clone();
            if enable {
                next.feishu_bot_reply_groups.push(group.into());
                if let Some(id) = mention.and_then(Value::as_str) {
                    next.feishu_bot_mentions.insert(
                        group.into(),
                        FeishuBotMention {
                            open_id: id.into(),
                            since: now_ms(),
                        },
                    );
                }
            } else {
                next.feishu_bot_reply_groups.retain(|g| g != group);
                next.feishu_bot_mentions.remove(group);
            }
            let rows: Vec<_> = inner
                .runs
                .iter()
                .map(|(key, run)| {
                    if key == id {
                        next.to_json()
                    } else {
                        run.binding.to_json()
                    }
                })
                .collect();
            atomic_json(&self.home.join("bindings.json"), &json!(rows))
                .map_err(|_| MessageError::bad("无法保存该群的回复身份，原设置未变。"))?;
            inner.runs.get_mut(id).unwrap().binding = next;
            info["enabled"] = json!(enable);
            info["mentionsBot"] = json!(enable && mention.is_some());
            self.bump_events();
            Ok(binding_owners(inner, id))
        })?;
        self.bump_owners(owners);
        Ok(info)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn membership_requires_the_same_active_group_not_a_matching_name() {
        let rows = json!({"chats":[{"chat_id":"oc_a","name":"项目群"},{"chat_id":"oc_b","name":"项目群","chat_status":"dissolved"}]});
        assert!(member(&rows, "oc_a").unwrap());
        assert!(!member(&rows, "oc_b").unwrap());
        assert!(!member(&rows, "oc_c").unwrap());
        assert!(member(&json!({}), "oc_a").is_err());
        assert_eq!(display_name(&json!("cli_bad")), "");
    }
}

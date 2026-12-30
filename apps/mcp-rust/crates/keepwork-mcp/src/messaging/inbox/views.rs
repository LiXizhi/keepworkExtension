impl MessagingService {
    // -----------------------------------------------------------------------
    // Inbox, options and persona-facing routes
    // -----------------------------------------------------------------------

    /// Cached live group name, then the agent's configured group display name,
    /// then the raw conversation ID — Node `inboxName` fallback order.
    /// Inbox display name for a conversation: runtime cache first, then the
    /// persona's configured messaging groups. `groups` is prefetched by the
    /// caller before the messaging lock is taken (the personas lock sits above).
    pub(crate) fn inbox_name(
        inner: &Inner,
        groups: &[Value],
        binding_id: &str,
        conversation: &str,
    ) -> String {
        let key = format!("{binding_id}\0{conversation}");
        if let Some((name, _)) = inner.group_names.get(&key) {
            if !name.is_empty() {
                return name.clone();
            }
        }
        let run = inner.runs.get(binding_id);
        let channel = run
            .map(|run| run.binding.channel.clone())
            .unwrap_or_else(|| "dingtalk".to_string());
        let profile = run
            .map(|run| run.binding.profile.clone())
            .unwrap_or_default();
        for group in groups {
            if group["id"].as_str() == Some(conversation)
                && group["account"].as_str() == Some(profile.as_str())
                && group["channel"].as_str().unwrap_or("dingtalk") == channel
            {
                if let Some(name) = group["name"].as_str().filter(|name| !name.is_empty()) {
                    return name.to_string();
                }
            }
        }
        conversation.to_string()
    }

    /// Return complete cached history immediately. Optional display-name reads
    /// run in a deduplicated, bounded background queue and never delay the view.
    pub async fn named_inbox_view(
        self: &Arc<Self>,
        owner: &str,
        agent_id: &str,
        id: &str,
        conversation: &str,
        before: i64,
    ) -> Result<Value, MessageError> {
        let view = self
            .inbox_view(owner, agent_id, id, conversation, before)
            .await?;
        let (channel, root, profile, closed) = {
            let inner = self.lock();
            let run = inner
                .runs
                .get(id)
                .ok_or_else(|| MessageError::bad("Messaging configuration not found"))?;
            (
                run.binding.channel.clone(),
                run.binding.root.clone(),
                run.binding.profile.clone(),
                inner.closed,
            )
        };

        // Group targets: the focused conversation, else every conversation whose
        // latest row is a group message, capped at 100 like Node.
        let mut group_targets: Vec<String> = if !conversation.is_empty() {
            let rows = view["messages"].as_array();
            let legacy_denial = channel == "feishu" && rows.is_some_and(|rows| {
                rows.iter().any(unclassified_denial)
            });
            if !legacy_denial && rows.is_some_and(|rows| {
                rows.last().is_some_and(|row| row["kind"] == "direct")
                    || rows
                        .iter()
                        .any(|row| row["chatName"].as_str().is_some_and(|s| !s.is_empty()))
            }) {
                Vec::new()
            } else {
                vec![conversation.to_string()]
            }
        } else {
            view["conversations"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .filter(|row| {
                            row.get("last").and_then(|last| last["kind"].as_str()) != Some("direct")
                                && row["last"]["chatName"].as_str().is_none_or(str::is_empty)
                        })
                        .take(100)
                        .filter_map(|row| row["id"].as_str())
                        .filter(|key| !key.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()
        };

        // Sender targets: every inbound row in the focused window, else each
        // conversation's latest inbound row, deduplicated by the cache key.
        let mut sender_rows: Vec<Value> = if !conversation.is_empty() {
            view["messages"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .rev()
                        .filter(|row| row["direction"].as_str() == Some("in"))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        } else {
            view["conversations"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .filter_map(|row| row.get("last"))
                        .filter(|last| last["direction"].as_str() == Some("in"))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        };
        // When we spoke last, the contact is still the last inbound sender.
        if conversation.is_empty() && matches!(channel.as_str(), "dingtalk" | "feishu") {
            let mut missing: HashSet<&str> = view["conversations"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|row| {
                    row["last"]["kind"] == "direct"
                        && row["last"]["direction"] == "out"
                        && row["name"] == row["id"]
                })
                .filter_map(|row| row["id"].as_str())
                .collect();
            if !missing.is_empty() {
                if let Some(inbox) = self.lock().inbox.get(id) {
                    for row in inbox.messages.iter().rev() {
                        if row["direction"] == "in"
                            && row["kind"] == "direct"
                            && missing.remove(row["conversation"].as_str().unwrap_or(""))
                        {
                            sender_rows.push(row.clone());
                        }
                        if missing.is_empty() {
                            break;
                        }
                    }
                }
            }
        }
        let mut sender_targets: Vec<(String, Value)> = Vec::new();
        let mut seen = HashSet::new();
        for row in sender_rows {
            let sender = row["sender"].as_str().unwrap_or("");
            if sender.is_empty() || row["senderName"].as_str().is_some_and(|s| !s.is_empty()) {
                continue;
            }
            let key = format!(
                "{id}\0{channel}\0{profile}\0{root}\0{}\0{sender}",
                row["conversation"].as_str().unwrap_or("")
            );
            if seen.insert(key.clone()) {
                sender_targets.push((key, row));
            }
        }

        {
            let mut inner = self.lock();
            group_targets.retain(|group| {
                let key = format!("{id}\0{group}");
                let fresh = inner.group_names.get(&key).is_some_and(|(name, time)| {
                    now_ms() - *time < if name.is_empty() { 30_000 } else { 300_000 }
                });
                !closed
                    && !fresh
                    && inner.metadata_reads.len() < 512
                    && inner.metadata_reads.insert(format!("group\0{key}"))
            });
            sender_targets.retain(|(key, _)| {
                let fresh = inner
                    .sender_names
                    .get(key)
                    .is_some_and(|(name, time)| !name.is_empty() || now_ms() - *time < 30_000);
                !closed
                    && !fresh
                    && inner.metadata_reads.len() < 512
                    && inner.metadata_reads.insert(format!("sender\0{key}"))
            });
        }
        if channel == "dingtalk" && conversation.is_empty() && !closed {
            self.warm_dingtalk_avatars(id, &root, &profile, &view);
        }
        let warm_groups = (!group_targets.is_empty()).then(|| {
            tokio::spawn(warm_group_names(
                Arc::clone(self),
                id.to_string(),
                channel.clone(),
                root.clone(),
                profile.clone(),
                group_targets,
            ))
        });
        let warm_senders = (!sender_targets.is_empty()).then(|| {
            tokio::spawn(warm_sender_names(
                Arc::clone(self),
                channel,
                root,
                profile,
                sender_targets,
            ))
        });
        // Dropping JoinHandles detaches these bounded readers. Repeated view
        // requests share the in-flight keys rather than spawning more CLI calls.
        drop((warm_groups, warm_senders));
        Ok(view)
    }

    pub fn inbox_message_avatars(
        self: &Arc<Self>,
        owner: &str,
        agent_id: &str,
        id: &str,
        conversation: &str,
        before: i64,
        before_id: Option<&str>,
    ) -> Result<Value, MessageError> {
        self.assert_agent_binding(owner, agent_id, id)?;
        let Some((root, profile)) = self.dingtalk_avatar_scope(id) else {
            return Ok(json!({}));
        };
        if conversation.is_empty() || before_id.is_some_and(|id| id.is_empty() || id.len() > 4096) {
            return Err(MessageError::bad("无效的会话消息位置"));
        }
        let view = self.inbox_window(owner, agent_id, id, conversation, before, before_id)?;
        Ok(Value::Object(self.dingtalk_message_avatars(
            id,
            &root,
            &profile,
            conversation,
            &view,
        )))
    }

    pub async fn inbox_view(
        &self,
        owner: &str,
        agent_id: &str,
        id: &str,
        conversation: &str,
        before: i64,
    ) -> Result<Value, MessageError> {
        self.inbox_window(owner, agent_id, id, conversation, before, None)
    }
    pub(super) fn inbox_window(
        &self,
        owner: &str,
        agent_id: &str,
        id: &str,
        conversation: &str,
        before: i64,
        before_id: Option<&str>,
    ) -> Result<Value, MessageError> {
        // Prefetch before the lock: personas owns the outer lock.
        let groups = self.personas.persona_messaging_groups(owner, agent_id);
        self.assert_agent_binding(owner, agent_id, id)?;
        let inner = self.lock();
        let (channel, profile, root) = {
            let run = inner
                .runs
                .get(id)
                .ok_or_else(|| MessageError::bad("Messaging configuration not found"))?;
            (
                run.binding.channel.clone(),
                run.binding.profile.clone(),
                run.binding.root.clone(),
            )
        };
        let inbox_store = inner.inbox.get(id);
        let messages = inbox_store.map(|inbox_store| inbox_store.messages.as_slice()).unwrap_or(&[]);
        let sender_name = |row: &Value| {
            if let Some(name) = row["senderName"].as_str().filter(|name| !name.is_empty()) {
                return name.to_owned();
            }
            let key = format!(
                "{id}\0{channel}\0{profile}\0{root}\0{}\0{}",
                row["conversation"].as_str().unwrap_or(""),
                row["sender"].as_str().unwrap_or("")
            );
            inner
                .sender_names
                .get(&key)
                .map(|(name, _)| name.clone())
                .unwrap_or_default()
        };
        let decorate = |row: &Value| {
            let mut value = row.clone();
            if let Some(keys) = value
                .as_object_mut()
                .and_then(|o| o.remove("feishuImageKeys"))
            {
                value["feishuImageCount"] = json!(keys.as_array().map_or(0, Vec::len));
            }
            value["senderName"] = json!(sender_name(row));
            if let Some(store) = inbox_store {
                store.decorate_message_action(&channel, &mut value);
            }
            value
        };
        let mut chat_names = HashMap::new();
        if channel == "feishu" {
            for row in messages {
                if let (Some(key), Some(name)) =
                    (row["conversation"].as_str(), row["chatName"].as_str())
                {
                    chat_names.insert(key, name);
                }
            }
        }
        let name_for = |key: &str, peer: Option<&Value>| {
            if let Some(name) = peer.map(sender_name).filter(|s| !s.is_empty()) {
                return name;
            }
            let name = Self::inbox_name(&inner, &groups, id, key);
            if name == key {
                if let Some(label) = chat_names.get(key) {
                    return (*label).to_owned();
                }
            }
            name
        };
        let direct_in = |row: &Value| row["kind"] == "direct" && row["direction"] == "in";
        let paused: HashSet<&str> = inbox_store
            .map(|inbox_store| inbox_store.paused.iter().map(String::as_str).collect())
            .unwrap_or_default();
        if !conversation.is_empty() {
            // Select the requested page before cloning or decorating message bodies.
            let messages = if let Some(anchor) = before_id {
                let end = messages
                    .iter()
                    .rposition(|row| row["conversation"] == conversation && row["id"] == anchor)
                    .ok_or_else(|| MessageError::bad("消息位置已变化，请重新打开会话"))?;
                &messages[..end]
            } else {
                messages
            };
            let mut rows: Vec<Value> = messages
                .iter()
                .rev()
                .filter(|row| {
                    row["conversation"].as_str() == Some(conversation)
                        && row["time"]
                            .as_i64()
                            .map(|time| time < before)
                            .unwrap_or(true)
                })
                .take(50)
                .map(decorate)
                .collect();
            // A provider may return fewer than 50 messages while another
            // page is available. Don't jump across that gap into older cache.
            let boundary = rows.iter().position(|m| {
                m["id"].as_str().is_some_and(|key| {
                    inner
                        .older_pages
                        .get(&(id.into(), conversation.into(), key.into()))
                        .is_some_and(|next| !next.is_empty() && next != "-")
                })
            });
            if let Some(index) = boundary {
                rows.truncate(index + 1);
            }
            rows.reverse();
            let mut result = json!({
                "name": name_for(conversation, messages.iter().rev().find(|row| row["conversation"] == conversation && direct_in(row))),
                "messages": rows,
                "before": if rows.len() == 50 || boundary.is_some() { rows.first().and_then(|row| row["time"].as_i64()) } else { None },
                "paused": paused.contains(conversation),
            });
            if channel == "dingtalk" {
                result["replyImage"] = super::image_reply::capability();
                result["dingtalkInboxAiTagVersion"] = json!(1);
            }
            return Ok(result);
        }
        // Preserve first-seen conversation order while aggregating in one pass.
        // Keep references until the result is built: only each last body is cloned.
        let mut positions: HashMap<&str, usize> = HashMap::new();
        let mut peers = HashMap::new();
        let mut summaries: Vec<(&str, &Value, usize)> = Vec::new();
        for row in messages {
            let key = row["conversation"].as_str().unwrap_or("");
            if key.is_empty() {
                continue;
            }
            let index = if let Some(index) = positions.get(key) {
                *index
            } else {
                let index = summaries.len();
                positions.insert(key, index);
                summaries.push((key, row, 0));
                index
            };
            if direct_in(row) {
                peers.insert(key, row);
            }
            summaries[index].1 = row;
            summaries[index].2 += usize::from(inbox_unread(inbox_store, key, row));
        }
        let conversations: Vec<Value> = summaries
            .into_iter()
            .map(|(key, last, unread)| {
                let peer = peers.get(key).copied();
                let mut summary = json!({
                    "id": key,
                    "name": name_for(key, peer),
                    "last": decorate(last),
                    "unread": unread,
                    "paused": paused.contains(key),
                });
                if channel == "dingtalk" {
                    let cache_key = if last["kind"] == "direct" {
                        peer.and_then(|row| row["sender"].as_str())
                            .map(|peer| avatar_key(id, &root, &profile, peer))
                    } else {
                        Some(group_avatar_key(id, &root, &profile, key))
                    };
                    if let Some(url) = cache_key
                        .as_ref()
                        .and_then(|key| inner.dingtalk_avatars.get(key))
                        .and_then(|(url, _)| url.as_ref())
                    {
                        summary["avatarUrl"] = json!(url);
                    }
                }
                summary
            })
            .collect();
        Ok(json!({ "conversations": conversations }))
    }

}

/// Node keeps per-owner read cursors; this slice stores them per conversation
/// because multi-agent scope routing is out of slice.
pub(crate) fn inbox_unread(inbox_store: Option<&InboxStore>, conversation: &str, row: &Value) -> bool {
    let Some(inbox_store) = inbox_store else { return false };
    let key = conversation;
    let direction_in = row["direction"].as_str() == Some("in");
    let automated = row["automated"].as_bool() == Some(true);
    let time = row["time"].as_i64().unwrap_or(0);
    let id = row["id"].as_str().unwrap_or("");
    let read = inbox_store.read.get(key).copied().unwrap_or(0);
    let claimed = inbox_store
        .read_future
        .get(key)
        .map(|rows| rows.iter().any(|claimed| claimed == id))
        .unwrap_or(false);
    direction_in && !automated && !claimed && time > read
}

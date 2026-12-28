//! User-scoped Feishu reads. Never feed history into the live listener, its
//! checkpoints, circle routing or the automatic reply queue.
use super::*;
use crate::messaging::{
    feishu::{feishu_identity_checked, iso_ms},
    lifecycle::binding_owners,
};

fn invalid() -> MessageError {
    MessageError::bad("飞书历史消息不完整或会话不匹配，请刷新后重试")
}

fn chat_id(id: &str) -> bool {
    id.starts_with("oc_")
        && id.len() > 3
        && id.len() <= 256
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

struct HistoryRead<'a> {
    binding: &'a Binding,
    user: &'a str,
    window: Window,
    focus: Option<(&'a str, &'a str)>,
    older: Option<&'a Older>,
    next: Option<String>,
}

impl HistoryRead<'_> {
    async fn fetch(
        &mut self,
        check: &impl Fn() -> Result<(), MessageError>,
    ) -> Result<(Vec<Value>, bool), MessageError> {
        let window = &mut self.window;
        let mut args = vec!["im".to_owned()];
        if let Some((chat, _)) = self.focus {
            args.extend(
                ["+chat-messages-list", "--chat-id", chat, "--order", "desc"].map(str::to_owned),
            );
            if let Some(page) = self.older {
                if page.cursor.is_empty() {
                    // The CLI renders creation times to the minute. Overlap the
                    // boundary minute and deduplicate by message ID.
                    args.extend(["--end".into(), iso_ms(page.time.saturating_add(60_000))]);
                } else {
                    args.extend(["--page-token".into(), page.cursor.clone()]);
                }
            }
        } else {
            args.extend(
                [
                    "+messages-search",
                    "--start",
                    &iso_ms(window.start),
                    "--end",
                    &iso_ms(window.end),
                ]
                .map(str::to_owned),
            );
        }
        args.extend(
            [
                "--page-size",
                "50",
                "--no-reactions",
                "--as",
                "user",
                "--profile",
                self.binding.profile.split(':').next().unwrap_or(""),
                "--format",
                "json",
            ]
            .map(str::to_owned),
        );
        let mut rows = vec![];
        // One account-wide search covers direct and group chats. Keep the
        // original bounds for page tokens and resume dense windows on disk.
        let base = args.len();
        for _ in 0..3 {
            check()?;
            args.truncate(base);
            if window.cursor != "0" {
                if window.cursor.starts_with('-') || window.cursor.contains('\0') {
                    return Err(invalid());
                }
                args.extend(["--page-token".into(), window.cursor.clone()]);
            }
            let result = lark_call(&args, &self.binding.root)
                .await
                .map_err(|e| MessageError::bad(e.message))?;
            let data = result.get("data").unwrap_or(&result);
            let messages = data["messages"].as_array().ok_or_else(invalid)?;
            if messages.len() > 50
                || [data, &result]
                    .iter()
                    .any(|v| v["partial"] == true || v["ok"] == false || !v["error"].is_null())
            {
                return Err(invalid());
            }
            if self
                .focus
                .is_some_and(|(chat, _)| data.get("chat_id").is_some_and(|id| id != chat))
            {
                return Err(invalid());
            }
            for row in messages {
                let chat = row["chat_id"]
                    .as_str()
                    .or(self.focus.map(|(chat, _)| chat))
                    .ok_or_else(invalid)?;
                let mode = row["chat_type"]
                    .as_str()
                    .or(self.focus.map(|(_, mode)| mode))
                    .ok_or_else(invalid)?;
                if !chat_id(chat)
                    || !matches!(mode, "group" | "p2p")
                    || self.focus.is_some_and(|expected| expected != (chat, mode))
                    || row.get("chat_type").is_some_and(|v| v != mode)
                    || row.get("chat_id").is_some_and(|v| v != chat)
                {
                    return Err(invalid());
                }
                if row["deleted"] == true {
                    continue;
                }
                let Some(item) =
                    crate::messaging::feishu_media::inbox_row(row, chat, mode, self.user)
                else {
                    continue;
                };
                if self.focus.is_none()
                    && !(window.start..=window.end)
                        .contains(&item["time"].as_i64().ok_or_else(invalid)?)
                {
                    continue;
                }
                rows.push(item);
            }
            if data["truncated"] == true || data.get("has_more").is_some_and(|v| !v.is_boolean()) {
                return Err(invalid());
            }
            if self.focus.is_some() {
                self.next = if data["has_more"] == true {
                    let token = data["page_token"]
                        .as_str()
                        .filter(|s| {
                            !s.is_empty()
                                && s.len() <= 16384
                                && !s.starts_with('-')
                                && !s.contains('\0')
                                && self.older.is_none_or(|p| p.cursor != *s)
                        })
                        .ok_or_else(invalid)?;
                    Some(token.to_owned())
                } else {
                    Some(String::new())
                };
                return Ok((rows, false));
            }
            if data["has_more"] != true {
                return Ok((rows, false));
            }
            let next = data["page_token"]
                .as_str()
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 16384
                        && !s.starts_with('-')
                        && *s != window.cursor
                        && !window.visited.iter().any(|prev| prev == *s)
                })
                .ok_or_else(invalid)?;
            window
                .visited
                .push(std::mem::replace(&mut window.cursor, next.to_owned()));
        }
        Ok((rows, true))
    }
}

impl MessagingService {
    pub(super) async fn refresh_feishu(
        &self,
        owner: &str,
        agent_id: &str,
        binding: &Binding,
        generation: u64,
        conversation: Option<&str>,
        older: Option<&Older>,
    ) -> Result<Value, MessageError> {
        let id = &binding.id;
        if agent_id != "default-persona" {
            return Err(MessageError::unsupported("请在我的分身中同步飞书消息"));
        }
        let check = || {
            self.assert_agent_binding(owner, agent_id, id)?;
            let inner = self.lock();
            if !still_current(&inner, binding, generation) {
                return Err(MessageError::bad("飞书账号已切换，请重新刷新"));
            }
            Ok(())
        };
        check()?;
        let mode = if let Some(chat) = conversation {
            if !chat_id(chat) {
                return Err(invalid());
            }
            let inner = self.lock();
            let rows = &inner.inbox.get(id).ok_or_else(invalid)?.messages;
            let target =
                scope(rows, &binding.profile, agent_id, &[], chat).map_err(|_| invalid())?;
            Some(if target.direct { "p2p" } else { "group" })
        } else {
            None
        };
        let now = now_ms() / 1000 * 1000;
        let path = self.home.join(format!("{id}.feishu-refresh-cursor.json"));
        let mut state = if conversation.is_none() {
            checkpoint(&path, now - DAY + OVERLAP)?
        } else {
            Checkpoint {
                since: now,
                pending: None,
            }
        };
        let start = (state.since - OVERLAP).max(1);
        let window = state.pending.take().unwrap_or_else(|| Window {
            start,
            end: now.min(start.saturating_add(DAY)),
            cursor: "0".into(),
            visited: vec![],
        });
        if window.start >= window.end || window.end > now {
            return Err(invalid());
        }
        let (_, user) = feishu_identity_checked(&binding.root, &binding.profile).await?;
        let mut read = HistoryRead {
            binding,
            user: &user,
            window,
            focus: conversation.zip(mode),
            older,
            next: None,
        };
        let (rows, partial) = Box::pin(read.fetch(&check)).await?;
        check()?;
        feishu_identity_checked(&binding.root, &binding.profile).await?;
        check()?;
        let (imported, owners) = {
            let mut inner = self.lock();
            if !still_current(&inner, binding, generation) {
                return Err(MessageError::bad("飞书同步已取消"));
            }
            if let Some(chat) = conversation {
                let rows = &inner.inbox.get(id).ok_or_else(invalid)?.messages;
                let current =
                    scope(rows, &binding.profile, agent_id, &[], chat).map_err(|_| invalid())?;
                if current.direct != (mode == Some("p2p")) {
                    return Err(invalid());
                }
            }
            let first = oldest_id(&rows);
            let imported = self.store_history(&mut inner, id, rows, false)?;
            if let Some(chat) = conversation {
                remember_page(&mut inner, id, chat, older, first, read.next);
            }
            if conversation.is_none() {
                if partial {
                    state.pending = Some(read.window);
                } else {
                    state.since = read.window.end;
                }
                atomic_json(&path, &serde_json::to_value(&state).unwrap())?;
            }
            (imported, binding_owners(&inner, id))
        };
        if imported > 0 {
            self.bump_events();
            self.bump_owners(owners);
        }
        let mut result = json!({"status":if partial || state.since < now-60_000 {"syncing"} else {"current"},"imported":imported,"since":state.since});
        if let Some(chat) = conversation {
            result["conversation"] = json!(chat);
        }
        Ok(result)
    }
}

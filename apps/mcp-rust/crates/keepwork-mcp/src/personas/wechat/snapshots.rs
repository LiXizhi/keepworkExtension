#[cfg(all(windows, not(target_vendor = "win7")))]
pub(super) fn contains_alias(body: &str, aliases: &[impl AsRef<str>]) -> bool {
    aliases.iter().any(|alias| {
        let name = alias.as_ref();
        !name.is_empty() && body.contains(name)
    })
}

#[cfg(all(windows, not(target_vendor = "win7")))]
pub(super) fn mentions_nickname(body: &str, nickname: &str) -> bool {
    !nickname.is_empty()
        && body.match_indices(['@', '＠']).any(|(index, marker)| {
            // Exclude email/user identifiers and longer nicknames with a common prefix.
            let embedded = body[..index]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            !embedded
                && body[index + marker.len()..]
                    .strip_prefix(nickname)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
        })
}

#[cfg(all(windows, not(target_vendor = "win7")))]
pub(super) struct GroupMessage<'a> {
    pub(super) body: &'a str,
    pub(super) quote: Option<(&'a str, &'a str)>,
}

#[cfg(all(windows, not(target_vendor = "win7")))]
impl<'a> GroupMessage<'a> {
    // WeChat 4.2 omits the native reference from the session preview.
    // Never scan it for mentions or use it as the new question.
    pub(super) fn parse(raw: &'a str) -> Option<Self> {
        let Some((body, reference)) = raw.split_once("\n引用 ") else {
            return Some(Self {
                body: raw,
                quote: None,
            });
        };
        let body = body.strip_suffix('\r').unwrap_or(body);
        let (author, text) = reference.split_once(" 的消息 : ")?;
        if body.trim().is_empty()
            || text.trim().is_empty()
            || author.is_empty()
            || author.trim() != author
            || author.chars().any(char::is_control)
            || author.encode_utf16().count() > 100
        {
            return None;
        }
        Some(Self {
            body,
            quote: Some((author, text)),
        })
    }

    fn matches_alias(&self, aliases: &[String]) -> bool {
        contains_alias(self.body, aliases)
    }

    fn addressed_to(&self, nickname: Option<&str>, badge: usize) -> bool {
        match nickname {
            Some(name) => {
                mentions_nickname(self.body, name)
                    || self.quote.is_some_and(|(author, _)| author == name)
            }
            // A conversation badge alone cannot identify one of several messages.
            None => badge == 1 && (self.quote.is_none() || self.body.contains(['@', '＠'])),
        }
    }
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReplySnapshot {
    transcript_id: Vec<i32>,
    bubble_ids: Vec<Vec<i32>>,
    directions: Vec<Option<String>>,
    questions: Vec<Option<String>>,
    #[serde(default)]
    latest_sender: Option<String>,
    // Bound locally after comparing consecutive observations. Never take an
    // earlier target from an untrusted snapshot or advance a truncated cursor.
    #[serde(skip)]
    earlier_alias: Option<usize>,
    #[serde(default)]
    group_mention_badge: Option<u32>,
    #[serde(default)]
    is_group: bool,
}

#[cfg(all(windows, not(target_vendor = "win7")))]
impl ReplySnapshot {
    fn latest_seen_in(&self, previous: Option<&Self>) -> bool {
        previous.is_some_and(|old| {
            old.transcript_id == self.transcript_id
                && self
                    .bubble_ids
                    .last()
                    .is_some_and(|id| old.bubble_ids.contains(id))
        })
    }

    fn latest_group_message(&self) -> Option<GroupMessage<'_>> {
        self.group_message_at(self.questions.len().checked_sub(1)?)
    }

    fn group_message_at(&self, index: usize) -> Option<GroupMessage<'_>> {
        if !self.is_group || self.directions.get(index)?.as_deref()? != "incoming" {
            return None;
        }
        GroupMessage::parse(self.questions.get(index)?.as_deref()?)
    }

    fn earlier_alias_candidate(
        &self,
        previous: Option<&Self>,
        aliases: &[String],
    ) -> Option<usize> {
        if aliases.is_empty() || !self.is_group {
            return None;
        }
        let old = previous.filter(|old| old.is_group && old.transcript_id == self.transcript_id)?;
        let start = self
            .bubble_ids
            .iter()
            .position(|id| Some(id) == old.bubble_ids.last())?
            + 1;
        // Only a contiguous, newly appended suffix is eligible. Never scan
        // back across our own reply or recover an old question after a rebuild.
        if !old.bubble_ids.ends_with(&self.bubble_ids[..start]) {
            return None;
        }
        self.alias_before_tail(start, Some(old), aliases)
    }

    fn alias_before_tail(
        &self,
        start: usize,
        old: Option<&Self>,
        aliases: &[String],
    ) -> Option<usize> {
        let tail = self.bubble_ids.len().checked_sub(1)?;
        for i in (start..=tail).rev() {
            if self.directions[i].as_deref() == Some("outgoing")
                || old.is_some_and(|previous| previous.bubble_ids.contains(&self.bubble_ids[i]))
            {
                break;
            }
            if i < tail
                && self.questions[i]
                    .as_deref()
                    .and_then(GroupMessage::parse)
                    .is_some_and(|m| m.matches_alias(aliases))
            {
                return Some(i);
            }
        }
        None
    }

    fn group_reply_target(&self, question: &str) -> Option<GroupReplyTarget> {
        let index = self
            .earlier_alias
            .unwrap_or(self.bubble_ids.len().checked_sub(1)?);
        if self.group_message_at(index)?.body != question {
            return None;
        }
        Some(GroupReplyTarget {
            transcript_id: self.transcript_id.clone(),
            bubble_id: self.bubble_ids[index].clone(),
            raw_bubble_text: self.questions[index].clone()?,
            // WeChat's session row identifies only the tail. The sender of
            // an earlier bubble is learned from its verified native quote.
            sender: self
                .latest_sender
                .clone()
                .filter(|name| self.earlier_alias.is_none() && !name.trim().is_empty()),
        })
    }

    // Qt recycles the list when a long reply moves the old bubbles off screen.
    // Earlier, partially visible avatars must not veto a new tail.
    // Without overlap require independent new row evidence.
    fn fresh_group_tail(
        &self,
        previous: Option<&Self>,
        old: Option<&GroupNoticeBaseline>,
        current: &GroupNoticeBaseline,
    ) -> bool {
        if self.latest_seen_in(previous) || self.bubble_ids.is_empty() {
            return false;
        }
        if previous.is_some_and(|p| {
            p.transcript_id == self.transcript_id
                && p.bubble_ids
                    .last()
                    .is_some_and(|id| self.bubble_ids.contains(id))
        }) {
            return true;
        }
        let changed =
            old.is_some_and(|o| o.key != current.key && (o.key.is_some() || previous.is_some()));
        changed
            && current.pending.as_ref().is_some_and(|row| {
                row.matches_text(self) && self.latest_sender.as_ref() == Some(&row.sender)
            })
            && !previous.is_some_and(|p| {
                p.questions.last() == self.questions.last() && p.latest_sender == self.latest_sender
            })
    }

    fn new_incoming(&self, previous: Option<&Self>) -> Option<Vec<usize>> {
        let Some(previous) = previous.filter(|old| old.transcript_id == self.transcript_id) else {
            return Some(Vec::new());
        };
        let overlap = (1..=previous.bubble_ids.len().min(self.bubble_ids.len()))
            .rev()
            .find(|&length| previous.bubble_ids.ends_with(&self.bubble_ids[..length]));
        let Some(overlap) = overlap else {
            return Some(Vec::new());
        };
        let new_directions = &self.directions[overlap..];
        if new_directions.iter().any(Option::is_none) {
            return None;
        }
        Some(
            self.bubble_ids[overlap..]
                .iter()
                .zip(&self.directions[overlap..])
                .enumerate()
                .filter_map(|(index, (id, direction))| {
                    (direction.as_deref() == Some("incoming") && !previous.bubble_ids.contains(id))
                        .then_some(overlap + index)
                })
                .collect(),
        )
    }

    fn is_consistent(&self) -> bool {
        !self.transcript_id.is_empty()
            && self.bubble_ids.len() == self.directions.len()
            && self.bubble_ids.len() == self.questions.len()
            && self.bubble_ids.len() <= 100
            && self.bubble_ids.iter().all(|id| !id.is_empty())
            && self
                .bubble_ids
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len()
                == self.bubble_ids.len()
    }
}

#[cfg(all(windows, not(target_vendor = "win7")))]
const OWNER_NEEDED_REPLY: &str = "【分身代答】这条我暂时没有足够的公开资料，请主人处理。";

// WeChat can render the space after an @ as U+2005 in the bubble and ASCII in the list.
#[cfg(all(windows, not(target_vendor = "win7")))]
pub(super) fn group_preview_matches(preview: &str, question: &str) -> bool {
    let spaces = |ch| if ch == '\u{2005}' { ' ' } else { ch };
    preview
        .trim()
        .chars()
        .map(spaces)
        .eq(question.trim().chars().map(spaces))
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[derive(Clone, Deserialize, PartialEq)]
struct GroupPreview {
    sender: String,
    text: String,
}

#[cfg(all(windows, not(target_vendor = "win7")))]
impl GroupPreview {
    fn matches(&self, snapshot: &ReplySnapshot) -> bool {
        snapshot.directions.last().and_then(Option::as_deref) == Some("incoming")
            && self.matches_text(snapshot)
    }

    fn matches_text(&self, snapshot: &ReplySnapshot) -> bool {
        snapshot
            .questions
            .last()
            .and_then(Option::as_deref)
            .and_then(GroupMessage::parse)
            .is_some_and(|message| group_preview_matches(&self.text, message.body))
            && snapshot
                .latest_sender
                .as_ref()
                .is_none_or(|sender| sender == &self.sender)
    }
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[derive(Default)]
struct GroupNoticeBaseline {
    key: Option<String>,
    unread: bool,
    count: Option<u64>,
    // Opening the group clears the unread count. Keep the evidence if the bubble
    // is not readable until the next poll.
    pending: Option<GroupPreview>,
    // Never keep raising WeChat if a covered avatar stays unreadable.
    focus_attempt: Option<Vec<i32>>,
}

#[cfg(all(windows, not(target_vendor = "win7")))]
impl GroupNoticeBaseline {
    fn from_notice(notice: &Value) -> Self {
        let pending: Option<GroupPreview> =
            serde_json::from_value(notice["nicknameMention"].clone())
                .ok()
                .or_else(|| serde_json::from_value(notice["quoteCandidate"].clone()).ok());
        let key = pending
            .as_ref()
            .map(|m| format!("{}\n{}", m.sender, m.text))
            .or_else(|| {
                notice["noticeKey"]
                    .as_str()
                    .or_else(|| notice["mentionPreview"].as_str())
                    .map(str::to_owned)
            });
        Self {
            key,
            focus_attempt: None,
            count: notice["rowUnreadCount"].as_u64(),
            unread: notice["rowUnread"] == true
                || notice["groupMentionBadge"].as_u64().is_some_and(|n| n > 0),
            pending,
        }
    }
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[derive(Debug, PartialEq)]
struct GroupReplyTarget {
    transcript_id: Vec<i32>,
    bubble_id: Vec<i32>,
    raw_bubble_text: String,
    sender: Option<String>,
}

#[cfg(all(windows, not(target_vendor = "win7")))]
#[derive(Debug, PartialEq)]
pub(super) struct DraftInputs {
    pub(super) question: String,
    pub(super) quoted_context: Option<Value>,
    pub(super) history: Vec<Value>,
    pub(super) forecast: Option<super::wechat_weather::Forecast>,
    pub(super) knowledge: Vec<String>,
    pub(super) knowledge_mode: String,
    group: Option<GroupReplyTarget>,
}


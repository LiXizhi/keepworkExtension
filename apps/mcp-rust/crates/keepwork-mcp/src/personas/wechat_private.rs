use super::*;
use std::collections::HashMap;

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Row {
    preview: String,
    unread: bool,
    /// The row is among the first visible session cells. WeChat moves a new
    /// private message there; a red dot is not written into the cell name.
    #[serde(default)]
    near_top: bool,
}
impl Row {
    fn fresh(&self, previous: Option<&Self>, scanned: bool) -> bool {
        match previous {
            Some(old) => old.preview != self.preview || (!old.unread && self.unread),
            // A first scan must not replay history. After that, a configured
            // contact newly bumped to the top is a message, even without [N条].
            None => self.unread || (scanned && self.near_top),
        }
    }
}

pub(super) fn preview_matches(preview: &str, bubble: &str) -> bool {
    let norm = |text: &str| {
        text.trim()
            .chars()
            .map(|ch| if ch == '\u{2005}' { ' ' } else { ch })
            .collect::<String>()
    };
    let preview = norm(preview);
    let bubble = norm(bubble);
    if preview.is_empty() || bubble.is_empty() {
        return false;
    }
    if preview == bubble {
        return true;
    }
    let cut = preview.trim_end_matches(['…', '.']);
    cut.chars().count() >= 4 && bubble.starts_with(cut)
}

fn row(state: &Value, name: &str) -> Option<Row> {
    serde_json::from_value::<Row>(state["rows"].get(name)?.clone())
        .ok()
        .filter(|r| !r.preview.trim().is_empty())
}
fn snapshot(value: &Value, name: &str) -> Option<ReplySnapshot> {
    if value["verified"] != true || value["recipient"] != name {
        return None;
    }
    serde_json::from_value::<ReplySnapshot>(value.clone())
        .ok()
        .filter(|s| !s.is_group && s.is_consistent())
}
pub(super) fn seed(
    state: &Value,
    contacts: &[String],
    rows: &mut HashMap<String, Row>,
    snapshots: &mut HashMap<String, ReplySnapshot>,
) {
    if state["verified"] != true {
        return;
    }
    for name in contacts {
        if let Some(r) = row(state, name).filter(|r| !r.unread) {
            rows.insert(name.clone(), r);
        }
        if state["opened"] == name.as_str() {
            if let Some(s) = snapshot(&state["snapshot"], name) {
                snapshots.insert(name.clone(), s);
            }
        }
    }
}

impl PersonaWechat {
    pub(super) async fn capture_private_question(
        &self,
        owner: &str,
        id: &str,
        name: &str,
    ) -> Result<bool, PersonaError> {
        let (mut op, window) = {
            let mut state = self.lock();
            let b = self.connected_window(&mut state, owner, id)?;
            if !(b.auto_reply.enabled
                && b.auto_reply.background_drafts
                && b.window.chat_read_version == Some(1)
                && b.auto_reply.contacts.iter().any(|n| n == name))
            {
                return Ok(false);
            }
            let w = b.window.clone();
            (self.begin(&mut state, owner, id, true), w)
        };
        let probe = json!({"action":"observe-private-state","window":window,"contacts":[name],"recipient":name,"background":true});
        let mut v = op.call(probe.clone(), CHANGED).await?;
        if v["windowHidden"] == true {
            if !self.consume_hidden_wake(owner, id, name, &v)
                || op
                    .automatic_open(json!({"action":"wake-window","window":window}))
                    .await?["verified"]
                    != true
            {
                return Ok(false);
            }
            v = op.call(probe, CHANGED).await?;
        } else if v["verified"] == true {
            self.observed_visible(owner, id);
        }
        if v["verified"] != true {
            return Ok(false);
        }
        let scanned = self
            .lock()
            .binding
            .as_ref()
            .filter(|b| b.belongs_to(owner, id))
            .is_some_and(|b| b.private_scanned);
        if let Some(b) = self
            .lock()
            .binding
            .as_mut()
            .filter(|b| b.belongs_to(owner, id))
        {
            b.private_scanned = true;
        }
        let opened = v["opened"] == name;
        if opened {
            self.remember_recipient(owner, id, name);
        }
        let r = row(&v, name);
        let fresh = {
            let state = self.lock();
            let Some(b) = state.binding.as_ref().filter(|b| b.belongs_to(owner, id)) else {
                return Ok(false);
            };
            r.as_ref()
                .is_some_and(|r| r.fresh(b.private_rows.get(name), scanned))
        };
        let raw = if opened {
            v["snapshot"].clone()
        } else {
            let Some(ref r) = r else { return Ok(false) };
            if !fresh
                || (r.preview.starts_with("【分身代答】") || r.preview.starts_with("【AI 代答】"))
            {
                if let Some(b) = self
                    .lock()
                    .binding
                    .as_mut()
                    .filter(|b| b.belongs_to(owner, id))
                {
                    b.private_rows.insert(name.to_owned(), r.clone());
                    b.private_pending.remove(name);
                }
                return Ok(false);
            }
            let reply = op
                .automatic_open(
                    json!({"action":"open-private-chat","window":window,"recipient":name,"background":true}),
                )
                .await?;
            if reply["verified"] != true || reply["recipient"] != name {
                return Ok(false);
            }
            if let Some(b) = self
                .lock()
                .binding
                .as_mut()
                .filter(|b| b.belongs_to(owner, id))
            {
                b.private_pending.insert(name.into(), r.preview.clone());
                b.private_rows.insert(name.into(), r.clone());
            }
            op.call(
                json!({"action":"observe-chat","window":window,"recipient":name}),
                CHANGED,
            )
            .await?
        };
        let Some(s) = snapshot(&raw, name) else {
            return Ok(false);
        };
        let mut state = self.lock();
        let Some(b) = state.binding.as_mut().filter(|b| {
            b.belongs_to(owner, id)
                && b.auto_reply.enabled
                && b.auto_reply.contacts.iter().any(|n| n == name)
        }) else {
            return Ok(false);
        };
        let previous = b.auto_reply_snapshots.get(name);
        let Some(i) = s.bubble_ids.len().checked_sub(1) else {
            return Ok(false);
        };
        let already_seen = previous.is_some_and(|old| {
            old.transcript_id == s.transcript_id && old.bubble_ids.contains(&s.bubble_ids[i])
        });
        let latest_text = s.questions[i]
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty());
        let own_reply = latest_text.is_some_and(|text| {
            text.starts_with("【分身代答】") || text.starts_with("【AI 代答】")
        });
        let direction = s.directions[i].as_deref();
        // Reopening a conversation can give every existing bubble a new
        // runtime id. Do not answer the same private tail again on a click.
        let reopened_tail = b.directory.focused_private.as_deref() == Some(name)
            && !fresh
            && previous.is_some_and(|old| {
                old.transcript_id != s.transcript_id && old.questions.last() == s.questions.last()
            });
        // The list control can be rebuilt while this chat stays open, so a new
        // incoming line is not always reported as new_incoming. Answer it anyway.
        let open_followup = opened
            && previous.is_some()
            && !reopened_tail
            && !already_seen
            && !own_reply
            && latest_text.is_some()
            && direction != Some("outgoing");
        if direction.is_none() && !open_followup {
            return Ok(false);
        }
        // If another inbound arrived while the conversation was opening, its
        // current, changed row preview supersedes the earlier pending preview.
        let expected = r
            .as_ref()
            .filter(|_| fresh)
            .map(|r| r.preview.as_str())
            .or_else(|| b.private_pending.get(name).map(String::as_str));
        let matches_notice =
            expected.is_some_and(|p| latest_text.is_some_and(|text| preview_matches(p, text)));
        let ordinary_incoming = !b.private_pending.contains_key(name)
            && s.new_incoming(previous).is_some_and(|ids| ids.contains(&i));
        let question = latest_text
            .filter(|_| {
                !already_seen
                    && !own_reply
                    && (open_followup
                        || ((ordinary_incoming || matches_notice) && direction == Some("incoming")))
            })
            .map(str::to_owned);
        // A newly opened transcript may still be loading. Preserve evidence until
        // its preview matches. Never turn a mismatched historical line into a reply.
        if b.private_pending.contains_key(name)
            && !open_followup
            && s.directions[i].as_deref() == Some("incoming")
            && !matches_notice
        {
            return Ok(false);
        }
        b.private_pending.remove(name);
        if let Some(r) = r {
            b.private_rows.insert(name.into(), r);
        }
        b.auto_reply_snapshots.insert(name.into(), s);
        if let Some(q) = question {
            b.reply_questions.insert(name.into(), q);
            return Ok(true);
        }
        Ok(false)
    }
}

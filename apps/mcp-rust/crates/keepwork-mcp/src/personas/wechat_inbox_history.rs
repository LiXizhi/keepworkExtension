//! OCR has no server message ids. Reconcile *ordered* overlapping windows,
//! never a set of texts. Keep only fingerprints at a local deletion boundary.
use super::*;

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Roster {
    pub rows: Vec<Entry>,
    pub synced: i64,
    pub complete: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Entry {
    pub key: String,
    pub name: String,
    pub preview: String,
    pub time: String,
    pub pinned: bool,
    pub is_group: Option<bool>,
    pub ambiguous: bool,
    pub unread: u64,
    pub mentioned: bool,
    pub history_cleared: bool,
    pub last_seq: u64,
    pub pending: bool,
    pub gap: bool,
    pub search_result: bool,
    #[serde(skip_serializing)]
    legacy_date_keys: Vec<String>,
    cleared_hint: Option<String>,
    // Internal evidence for subsequent scans, never returned to the caller.
    badge: u64,
    credit: u64,
    hint: String,
    mention_badge: bool,
    suppress_preview: bool,
    read_seq: u64,
}

impl Entry {
    pub fn view(&self) -> Value {
        json!({"key":self.key,"name":self.name,"preview":self.preview,"time":self.time,
            "pinned":self.pinned,"isGroup":self.is_group,"ambiguous":self.ambiguous,
            "unread":self.unread,"mentioned":self.mentioned,"historyCleared":self.history_cleared,
            "lastSeq":self.last_seq,"pending":self.pending,"gap":self.gap})
    }

    fn observe(&mut self, row: Self, first: bool) {
        let hint = hash(&[&row.preview, &row.time]);
        let changed = !first && hint != self.hint && !row.preview.is_empty();
        let additional = row.unread.saturating_sub(self.badge);
        if !self.suppress_preview {
            self.preview = row.preview;
        }
        self.time = row.time;
        self.pinned = row.pinned;
        self.ambiguous = row.ambiguous;
        self.is_group = row.is_group.or(self.is_group);
        if row.mentioned && (!self.mention_badge || changed) {
            self.mentioned = true;
        }
        self.mention_badge = row.mentioned;
        self.badge = row.unread;
        self.hint = hint;
        self.unread = self.unread.saturating_add(additional);
        self.credit = self.credit.saturating_add(additional);
        self.pending |= changed || additional > 0 || self.mentioned && self.last_seq == 0;
    }

    pub fn mark(&mut self, history: &History, through: u64) -> Result<(), PersonaError> {
        if through == 0 || through > self.last_seq || self.gap || self.pending {
            return Err(PersonaError::bad("消息仍待补读，已保留未读提醒"));
        }
        if through <= self.read_seq {
            return Ok(());
        }
        if through == self.last_seq {
            self.unread = 0;
            self.mentioned = false;
        } else {
            let remaining = history
                .0
                .iter()
                .filter(|b| b.seq > through && b.value["direction"] == "incoming")
                .count();
            self.unread = self.unread.min(remaining as u64);
        }
        self.read_seq = through;
        Ok(())
    }

    pub fn clear(&mut self, history: &mut History, seq: Option<u64>) -> Result<(), PersonaError> {
        if let Some(seq) = seq {
            let bubble = history
                .0
                .iter_mut()
                .find(|b| b.seq == seq && !b.value.is_null())
                .ok_or_else(|| PersonaError::bad(CHANGED))?;
            bubble.value = Value::Null;
            if seq == self.last_seq {
                self.preview.clear();
                self.suppress_preview = true;
            }
        } else {
            if history.0.is_empty() && !self.preview.trim().is_empty() {
                self.cleared_hint = Some(hash(&[self.preview.trim()]));
            }
            for bubble in &mut history.0 {
                bubble.value = Value::Null;
            }
            self.preview.clear();
            self.unread = 0;
            self.credit = 0;
            self.mentioned = false;
            self.read_seq = self.last_seq;
            self.suppress_preview = true;
            self.pending = false;
            self.gap = false;
        }
        self.history_cleared = true;
        Ok(())
    }
}

impl Roster {
    pub fn observe(&mut self, raw: &Value, search: bool) -> Result<Vec<Value>, PersonaError> {
        let invalid = || PersonaError::bad("微信列表未能核实，请打开聊天列表后重试");
        let rows: Vec<Entry> =
            serde_json::from_value(raw["rows"].clone()).map_err(|_| invalid())?;
        if !search && rows.is_empty() && raw["emptyVerified"] != true {
            return Err(invalid());
        }
        if !search {
            // Remove only obsolete preview-only rows with a matching avatar,
            // exact old date suffix and preview. Keep actual conversations,
            // clear markers, unread state, and all rows with saved history.
            for row in rows.iter().filter(|r| !r.legacy_date_keys.is_empty()) {
                self.rows.retain(|old| {
                    !row.legacy_date_keys.contains(&old.key)
                        || old.preview != row.preview
                        || !old.name.starts_with(&format!("{} ", row.name))
                        || old.last_seq != 0
                        || old.history_cleared
                        || old.unread != 0
                        || old.mentioned
                        || old.pending
                        || old.search_result
                        || rows.iter().any(|current| current.key == old.key)
                });
            }
        }
        let mut seen = std::collections::HashSet::new();
        let mut ordered = Vec::new();
        for row in rows {
            if row.key.is_empty() || row.name.trim().is_empty() || !seen.insert(row.key.clone()) {
                return Err(invalid());
            }
            let existing = self.rows.iter().position(|e| e.key == row.key);
            let mut entry = if let Some(pos) = existing {
                if self.rows[pos].name != row.name {
                    return Err(invalid());
                }
                self.rows.remove(pos)
            } else {
                Entry {
                    key: row.key.clone(),
                    name: row.name.clone(),
                    ..Default::default()
                }
            };
            entry.search_result = search;
            if search {
                entry.ambiguous = row.ambiguous;
                entry.is_group = row.is_group.or(entry.is_group);
            } else {
                entry.observe(row, existing.is_none());
            }
            ordered.push(entry);
        }
        let result = ordered.iter().map(Entry::view).collect();
        if search {
            self.rows.extend(ordered);
        } else {
            // Only a verified round trip can retire stale, uncertain previews.
            // Never discard a history boundary, a reminder or a search result.
            if raw["complete"] == true && raw["restored"] == true && raw["incremental"] != true {
                self.rows.retain(|r| {
                    !r.ambiguous
                        || r.last_seq != 0
                        || r.history_cleared
                        || r.unread != 0
                        || r.mentioned
                        || r.pending
                        || r.gap
                        || r.search_result
                });
            }
            ordered.append(&mut self.rows);
            self.rows = ordered;
            self.synced = now_ms() / 1000;
            if let Some(complete) = raw["complete"].as_bool() {
                self.complete = complete;
            }
        }
        Ok(result)
    }
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct History(Vec<Bubble>);

#[derive(Serialize, Deserialize)]
struct Bubble {
    fingerprint: String,
    seq: u64,
    value: Value,
}

fn fingerprint(m: &Value) -> String {
    hash(&[
        m["direction"].as_str().unwrap_or("unknown"),
        m["sender"].as_str().unwrap_or(""),
        m["text"].as_str().unwrap_or(""),
    ])
}

impl History {
    pub fn aged_out(&self, seq: u64) -> bool {
        self.0.first().is_some_and(|first| seq < first.seq)
    }

    pub fn append_sent(&mut self, row: &mut Entry, message: Value) {
        row.last_seq = row.last_seq.max(100) + 1;
        row.suppress_preview = false;
        row.preview = message["text"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(160)
            .collect();
        self.0.push(Bubble {
            seq: row.last_seq,
            fingerprint: fingerprint(&message),
            value: message,
        });
        if self.0.len() > 100 {
            self.0.remove(0);
        }
    }

    pub fn page(&self, limit: usize) -> Vec<Value> {
        let mut page: Vec<_> = self
            .0
            .iter()
            .rev()
            .filter(|b| !b.value.is_null())
            .take(limit)
            .map(|b| {
                let mut v = b.value.clone();
                v["seq"] = json!(b.seq);
                v["id"] = json!(format!("ocr-{}", b.seq));
                v
            })
            .collect();
        page.reverse();
        page
    }

    // Match the longest suffix ending at the previous newest bubble. This
    // allows both prepended history and multiple identical consecutive texts.
    fn overlap(&self, keys: &[String]) -> Option<(usize, usize)> {
        for n in (1..=keys.len().min(self.0.len())).rev() {
            let old = &self.0[self.0.len() - n..];
            let mut offsets = keys
                .windows(n)
                .enumerate()
                .filter(|(_, w)| old.iter().map(|b| &b.fingerprint).eq(w.iter()));
            if let Some((start, _)) = offsets.next() {
                if offsets.next().is_some() {
                    return None;
                }
                return Some((start, n));
            }
        }
        None
    }

    pub fn merge(
        &mut self,
        row: &mut Entry,
        messages: &[Value],
        restore: bool,
        partial: bool,
    ) -> Result<(), PersonaError> {
        if messages.len() > 100
            || messages
                .iter()
                .any(|m| m["text"].as_str().is_none_or(|t| t.is_empty()))
        {
            return Err(PersonaError::bad("微信消息识别结果无效"));
        }
        if messages.is_empty() {
            if !self.0.is_empty() || row.unread > 0 || partial {
                return Err(PersonaError::bad("未读到微信消息，请检查窗口后重试"));
            }
            if restore {
                row.history_cleared = false;
                row.suppress_preview = false;
            }
            return Ok(());
        }
        let keys: Vec<_> = messages.iter().map(fingerprint).collect();
        let mut anchor = self.overlap(&keys);
        // Clearing a preview before the first full read still leaves a
        // usable boundary if that exact text occurs once in the new page.
        if self.0.is_empty() && row.history_cleared && !restore {
            if let Some(hint) = &row.cleared_hint {
                let mut indices = messages.iter().enumerate().filter(|(_, m)| {
                    let text = m["text"].as_str().unwrap_or_default().trim();
                    hash(&[text]) == *hint
                });
                if let Some((i, _)) = indices.next() {
                    if indices.next().is_none() {
                        row.last_seq = 100;
                        self.0.push(Bubble {
                            seq: 100,
                            fingerprint: keys[i].clone(),
                            value: Value::Null,
                        });
                        anchor = Some((i, 1));
                    }
                }
            }
        }
        if row.history_cleared && !restore && anchor.is_none() {
            return Err(PersonaError::bad(
                "无法核对清空时的消息分界，未恢复旧记录。请在微信核对或主动重新同步历史",
            ));
        }
        let gap = anchor.is_none() && !self.0.is_empty() && !restore;
        let (start, n) = anchor.unwrap_or((0, 0));
        let tail = start + n;
        let base = if anchor.is_some() {
            row.last_seq + 1 - tail as u64
        } else {
            row.last_seq.max(100) + 1
        };
        let first = self.0.is_empty();
        if restore || !row.history_cleared && start > 0 {
            self.0.clear();
        }
        let from = if self.0.is_empty() { 0 } else { tail };
        let mut incoming = 0;
        for i in from..messages.len() {
            let m = &messages[i];
            if i >= tail && !first && !gap && anchor.is_some() && m["direction"] == "incoming" {
                incoming += 1u64;
                if m["mentioned"] == true {
                    row.mentioned = true;
                }
            }
            self.0.push(Bubble {
                seq: base + i as u64,
                fingerprint: keys[i].clone(),
                value: m.clone(),
            });
        }
        if self.0.len() > 100 {
            self.0.drain(..self.0.len() - 100);
        }
        row.last_seq = self.0.last().unwrap().seq;
        if restore {
            row.history_cleared = false;
            row.cleared_hint = None;
        }
        if restore || tail < messages.len() {
            row.suppress_preview = false;
            row.preview = messages.last().unwrap()["text"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(160)
                .collect();
        }
        row.unread = row
            .unread
            .saturating_add(incoming.saturating_sub(row.credit));
        row.credit = 0;
        row.pending = false;
        row.gap = partial || gap;
        Ok(())
    }
}

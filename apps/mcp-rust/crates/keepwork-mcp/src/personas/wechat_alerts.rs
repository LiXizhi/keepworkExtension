use super::{attention::Monitor, AutoReplySettings, Window};
use serde_json::Value;
use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct HiddenAlerts {
    monitor: Option<Monitor>,
    last_attention: u64,
    visible_popups: HashSet<String>,
    popup_before_flash: Option<Instant>,
    flash_before_popup: Option<Instant>,
    pub(super) next_targets: VecDeque<String>,
}

impl HiddenAlerts {
    pub(super) fn configure(&mut self, window: &Window, settings: &AutoReplySettings) {
        if !settings.enabled
            || !settings.background_drafts
            || window.chat_read_version != Some(1)
            || (settings.contacts.is_empty() && settings.groups.is_empty())
        {
            *self = Self::default();
        } else if self.monitor.is_none() {
            self.monitor = Monitor::start(&window.hwnd, window.pid);
        }
        self.next_targets.clear();
    }

    fn latest_id(&self) -> u64 {
        self.monitor.as_ref().map_or(0, Monitor::latest_id)
    }

    pub(super) fn pending(&self) -> bool {
        self.latest_id() > self.last_attention || !self.next_targets.is_empty()
    }

    pub(super) fn mark_visible(&mut self) {
        self.last_attention = self.last_attention.max(self.latest_id());
    }

    pub(super) fn consume(
        &mut self,
        probe: &Value,
        settings: &AutoReplySettings,
        recipient: &str,
    ) -> bool {
        let epoch = probe["attentionId"]
            .as_u64()
            .unwrap_or(0)
            .max(self.latest_id());
        let flash = epoch > self.last_attention;
        self.last_attention = self.last_attention.max(epoch);
        let mut keys = HashSet::new();
        let mut targets = Vec::new();
        let mut hover_targets = Vec::new();
        let mut unknown = false;
        let mut fresh_popup = false;
        for item in probe["notifications"].as_array().into_iter().flatten() {
            // A hovered unread list can contain yesterday's messages and omit
            // the latest one. Use it only to prioritize a target after a flash.
            if item["requiresAttention"] == true {
                if flash {
                    if let Some(name) = item["conversation"].as_str() {
                        if settings
                            .contacts
                            .iter()
                            .chain(&settings.groups)
                            .any(|n| n == name)
                        {
                            hover_targets.push(name.to_owned());
                        }
                    }
                }
                continue;
            }
            let key = item["key"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| item.to_string());
            let new = !self.visible_popups.contains(&key);
            if !keys.insert(key) || !new {
                continue;
            }
            fresh_popup = true;
            let Some(name) = item["conversation"].as_str().filter(|s| !s.is_empty()) else {
                unknown = true;
                continue;
            };
            let kind = item["kind"].as_str().unwrap_or("unknown");
            let private = kind != "group" && settings.contacts.iter().any(|n| n == name);
            let group = kind != "private"
                && settings.groups.iter().any(|n| n == name)
                && item["mention"] != "none";
            if private || group {
                targets.push(name.to_owned());
            }
        }
        self.visible_popups = keys;
        if !flash && !fresh_popup {
            return false;
        }
        // A toast can become visible just before its icon starts flashing.
        // Coalesce observations after an actual wake. An unrelated popup alone
        // must not mask an independent anonymous flash a moment later.
        let paired_popup = flash
            && self
                .popup_before_flash
                .take()
                .is_some_and(|at| at.elapsed() <= Duration::from_secs(4));
        if fresh_popup
            && !flash
            && self
                .flash_before_popup
                .take()
                .is_some_and(|at| at.elapsed() <= Duration::from_secs(4))
        {
            return false;
        }
        if !fresh_popup {
            unknown = flash && !paired_popup;
            if unknown {
                self.flash_before_popup = Some(Instant::now());
            }
        }
        if !unknown && targets.is_empty() {
            return false;
        }
        if fresh_popup && !flash {
            self.popup_before_flash = Some(Instant::now());
        }
        if unknown {
            targets.extend(hover_targets);
            targets.extend(settings.contacts.iter().chain(&settings.groups).cloned());
        }
        for target in targets {
            if target != recipient && !self.next_targets.contains(&target) {
                self.next_targets.push_back(target);
            }
        }
        true
    }
}

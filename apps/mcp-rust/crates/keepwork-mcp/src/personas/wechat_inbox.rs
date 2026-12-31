//! Windows OCR is a distinct grant. Never infer it from draft access or
//! accept a caller-provided account, HWND, permission flag or native action.
use super::super::util::sha256_hex;
use super::*;
use uuid::Uuid;
#[path = "wechat_inbox_db.rs"]
mod db;
#[path = "wechat_inbox_history.rs"]
mod history;
pub(super) use db::Store;
use history::{Entry, History, Roster};

#[cfg(test)]
#[path = "wechat_inbox_tests.rs"]
mod tests;

pub(super) const FILE: &str = "wechat-inbox-v1.sqlite3";
const IDENTITY: &str = "微信账号尚未核实，已暂停收发。请重新连接并确认本人微信号";
const GAP: &str = "部分消息未能连续核实，请在微信核对或重新同步历史";

fn hash(fields: &[&str]) -> String {
    sha256_hex(&[fields.join("\0").as_bytes()])
}
fn token() -> String {
    Uuid::new_v4().to_string()
}
fn unknown() -> Value {
    json!({"state":"unknown","outcome":"unknown","error":UNKNOWN_SEND})
}
fn changed() -> PersonaError {
    PersonaError::bad(CHANGED)
}

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct Grant {
    owner: String,
    id: String,
    scope: String,
    avatar: String,
    send: bool,
}

pub(super) struct Inbox {
    db: Store,
    grant: Grant,
    pub(super) session: String,
    revision: String,
    roster: Roster,
    window: Option<Value>,
    notice: String,
    retry: bool,
    stamp: Value,
    polls: usize,
    cursor: usize,
    recent: Option<String>,
    // Only a complete interactive refresh can acknowledge a new reminder.
    // This evidence intentionally expires when the helper restarts.
    displayed: Option<(String, u64)>,
}

impl Inbox {
    pub(super) fn load(dir: &Path) -> Option<Self> {
        if !dir.join(FILE).is_file() {
            return None;
        }
        let db = Store::open(dir).ok()?;
        let grant = db.grant().ok()??;
        Some(Self::new(db, grant))
    }

    fn new(db: Store, grant: Grant) -> Self {
        Self {
            db,
            grant,
            session: token(),
            revision: token(),
            roster: Default::default(),
            window: None,
            notice: IDENTITY.into(),
            retry: true,
            stamp: Value::Null,
            polls: 0,
            cursor: 0,
            recent: None,
            displayed: None,
        }
    }

    pub(super) fn belongs_to(&self, owner: &str, id: &str) -> bool {
        self.grant.owner == owner && self.grant.id == id
    }
    pub(super) fn saved_scope(&self) -> &str {
        &self.grant.scope
    }
    pub(super) fn owner(&self) -> &str {
        &self.grant.owner
    }
    pub(super) fn recent(&self, owner: &str, id: &str) -> Option<String> {
        if self.window.is_some() && self.belongs_to(owner, id) {
            self.recent.clone()
        } else {
            None
        }
    }
    pub(super) fn revoke(&self) -> Result<(), PersonaError> {
        self.db.revoke()
    }

    pub(super) fn revoke_local_access(&self) -> Result<(), PersonaError> {
        local::revoke(self.db.connection(), &self.grant.owner, &self.grant.id)
    }

    fn pause(&mut self, retry: bool) {
        if !retry {
            // An identity mismatch invalidates the offline grant as well.
            // A missing window by itself must leave that grant untouched.
            let _ = self.revoke_local_access();
        }
        self.window = None;
        self.roster = Roster::default();
        self.session = token();
        self.notice = IDENTITY.into();
        self.retry = retry;
        self.recent = None;
        self.displayed = None;
        self.stamp = Value::Null;
    }

    fn failure(&mut self, err: &PersonaError) {
        let msg = err.message.as_str();
        if err.code == Some("ocr-account") || msg == IDENTITY {
            self.pause(false);
        } else if err.code == Some("ocr-window") {
            self.pause(true);
            self.notice = msg.to_owned();
        } else {
            self.notice = msg.to_owned();
        }
    }

    fn verify(
        dir: &Path,
        owner: &str,
        id: &str,
        native: &Value,
        previous: Option<&Grant>,
    ) -> Result<Self, PersonaError> {
        let v = native.get("window").unwrap_or(native);
        let unverified = || PersonaError::bad(IDENTITY);
        let window = Window::from_selection(v.clone(), true, true)?;
        let account = v["ocrAccount"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(unverified)?;
        let avatar = v["ocrAvatar"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(unverified)?;
        if v["ocrInboxVersion"] != 1 || window.chat_read_version != Some(1) || !window.history {
            return Err(unverified());
        }
        let scope = local::scope(owner, id, account);
        let send = window.send_mode.as_deref() == Some("session");
        let grant = Grant {
            owner: owner.into(),
            id: id.into(),
            scope,
            avatar: hash(&[avatar]),
            send,
        };
        let db = Store::open(dir)?;
        if let Some(saved) = previous {
            if saved.scope != grant.scope
                || saved.avatar != grant.avatar
                || saved.send != send
                || !db.grant()?.is_some_and(|g| {
                    g.scope == saved.scope && g.avatar == saved.avatar && g.send == saved.send
                })
            {
                return Err(unverified());
            }
        }
        let roster = db.read_directory(&grant.scope)?;
        if previous.is_none() {
            let local_account = v["localHistoryAccount"].as_str().filter(|a| *a == account);
            db.transaction(|tx| {
                db.authorize(&grant)?;
                local::authorize(tx, owner, id, local_account)?;
                if local_account.is_some() && !local::has_directory(tx, &grant.scope) {
                    Self::import_existing(&db, &grant.scope, &roster)?;
                }
                Ok(())
            })?;
        }
        let mut result = Self::new(db, grant);
        result.roster = roster;
        let mut packet = json!(window);
        packet["ocrInboxVersion"] = json!(1);
        packet["ocrAccount"] = json!(account);
        packet["ocrAvatar"] = json!(avatar);
        packet["ocrProfile"] = v["ocrProfile"].clone();
        result.window = Some(packet);
        result.notice = "正在核对微信会话列表".into();
        Ok(result)
    }

    // Import only once, on an explicit native grant. Legacy OCR databases
    // have a directory timestamp but do not timestamp individual reads.
    fn import_existing(db: &Store, scope: &str, roster: &Roster) -> Result<(), PersonaError> {
        if roster.rows.is_empty() && roster.synced == 0 {
            return Ok(());
        }
        let mut rows: Vec<_> = roster.rows.iter().map(Entry::view).collect();
        for row in &mut rows {
            row["localSavedAt"] = json!(roster.synced.saturating_mul(1000));
        }
        local::save_directory(db.connection(), scope, &rows, roster.complete)?;
        for row in &roster.rows {
            if row.ambiguous {
                continue;
            }
            // A successful empty read and a never-opened contact both have
            // last_seq == 0. Only the former has a history record.
            let Some(history) = db.saved_history(scope, &row.key)? else {
                continue;
            };
            let messages = history.page(100);
            let mut page = json!({"verified":true,"recipient":row.name,"isGroup":row.is_group,
                "historyCleared":row.history_cleared,"lastSeq":row.last_seq,
                "messages":messages,"localSavedAt":0});
            local::save_page(
                db.connection(),
                scope,
                &row.key,
                &row.name,
                &mut page,
                !row.gap,
            )?;
        }
        Ok(())
    }

    pub(super) fn view(&self, owner: &str, id: &str, mut view: Value) -> Value {
        if !self.belongs_to(owner, id) {
            view["status"] = json!(OTHER);
            view["localUnbindVersion"] = json!(1);
            return view;
        }
        let ready = self.window.is_some();
        view["connectionMode"] = json!("windows");
        view["windowsOcrInboxVersion"] = json!(1);
        view["windowsUnifiedConnectVersion"] = json!(1);
        view["windowsReadMethod"] = json!("ocr");
        view["windowsImagePreviewVersion"] = json!(1);
        view["windowsTargetDraftVersion"] = json!(1);
        view["windowsOcrInboxGranted"] = json!(true);
        view["windowsDirectoryVersion"] = json!(1);
        view["windowsConnectVersion"] = json!(1);
        view["windowsSendGrantVersion"] = json!(1);
        view["windowsChatReadVersion"] = json!(1);
        view["windowsHistoryVersion"] = json!(2);
        view["ocrAccountPending"] = json!(!ready);
        view["ocrSyncNotice"] = json!(self.notice);
        view["windowsNotice"] = json!(self.notice);
        view["status"] = json!(if ready {
            "已连接"
        } else {
            "待确认微信账号"
        });
        if !ready {
            if self.retry {
                // The native window can be offline while a separate read-only
                // grant is still valid. A rejected identity is never offline.
                local::decorate(self.db.connection(), owner, id, &mut view);
            }
            return view;
        }
        let rows: Vec<_> = self.roster.rows.iter().map(Entry::view).collect();
        view["windowsChatReadGranted"] = json!(true);
        view["windowsHistoryGranted"] = json!(true);
        view["windowsChatRefreshVersion"] = json!(1);
        view["windowsSendMode"] = json!(if self.grant.send {
            "session"
        } else {
            "confirm"
        });
        if self.grant.send {
            view["windowsSendVersion"] = json!(1);
        }
        view["wechatCacheVersion"] = json!(1);
        view["wechatCacheRevision"] = json!(self.revision);
        view["draftSession"] = json!(self.session);
        view["directoryId"] = json!(self.session);
        view["directoryComplete"] = json!(self.roster.complete);
        view["directoryNotice"] = json!(self.notice);
        view["ocrLastSync"] = json!(self.roster.synced);
        view["last"] = json!(self.roster.synced * 1000);
        view["wechatUnread"] = json!(self
            .roster
            .rows
            .iter()
            .fold(0u64, |n, r| n.saturating_add(r.unread)));
        view["rows"] = json!(rows);
        view["directoryRows"] = Value::Array(rows);
        local::decorate(self.db.connection(), owner, id, &mut view);
        view
    }

    fn commit<T>(
        &mut self,
        roster: Roster,
        updates: &[(String, History)],
        publish: impl FnOnce(&rusqlite::Connection, &str) -> Result<T, PersonaError>,
    ) -> Result<T, PersonaError> {
        let result = self.db.save(&self.grant.scope, &roster, updates, publish)?;
        if let Some((key, seq)) = &self.displayed {
            if !roster.rows.iter().any(|r| {
                r.key == *key && r.last_seq == *seq && !r.pending && !r.gap && !r.ambiguous
            }) {
                self.displayed = None;
            }
        }
        self.roster = roster;
        self.revision = token();
        Ok(result)
    }

    fn observe(
        &mut self,
        v: &Value,
        search: bool,
        publish: bool,
    ) -> Result<(Vec<Value>, bool), PersonaError> {
        if !search && v["deferred"] == true {
            self.notice = v["notice"]
                .as_str()
                .unwrap_or("等待微信窗口可用")
                .to_owned();
            return Ok((Vec::new(), false));
        }
        let mut roster = self.roster.clone();
        if !search
            && v["unchanged"] == true
            && self.stamp.is_string()
            && v["windowStamp"] == self.stamp
        {
            if self.roster.complete {
                self.roster.synced = now_ms() / 1000;
                self.notice.clear();
            }
            return Ok((Vec::new(), false));
        }
        let results = roster.observe(v, search)?;
        let retained = self.commit(roster, &[], |db, scope| {
            if !publish {
                return Ok(false);
            }
            if search {
                // Include explicit search matches without promoting the background roster.
                local::add_search_rows(db, scope, &results)?;
                return Ok(false);
            }
            let complete =
                v["complete"] == true && v["restored"] == true && v["incremental"] != true;
            // The collection also retains search hits and older reminders.
            // Only rows verified in this scan belong to the displayed list.
            local::save_directory(db, scope, &results, complete)
        })?;
        if !search {
            self.stamp = v["windowStamp"].clone();
        }
        self.notice = v["notice"].as_str().unwrap_or_default().to_owned();
        Ok((results, retained))
    }

    fn index(&self, input: &Value) -> Result<usize, PersonaError> {
        self.roster
            .rows
            .iter()
            .position(|r| input["rowKey"] == r.key && input["recipient"] == r.name && !r.ambiguous)
            .ok_or_else(|| PersonaError::bad("无法唯一核对微信会话，请重新搜索并选择"))
    }

    fn clear(&mut self, input: &Value) -> Result<Value, PersonaError> {
        if input["wechatCacheVersion"] != 1
            || input["draftSession"] != self.session
            || input["wechatCacheRevision"] != self.revision
            || input["confirmed"] != true
            || input.get("background").is_some()
        {
            return Err(changed());
        }
        let mut roster = self.roster.clone();
        let seq = if input["scope"] == "message" {
            Some(input["messageSeq"].as_u64().ok_or_else(changed)?)
        } else {
            None
        };
        let range = match input["scope"].as_str() {
            Some("all")
                if !input["recipient"].is_string()
                    && input.get("rowIndex").is_none()
                    && input.get("rowKey").is_none() =>
            {
                0..roster.rows.len()
            }
            Some("conversation" | "message") => {
                let i = self.index(input)?;
                // A background scan can reorder the collection independently
                // of the list the user saw when confirming this operation.
                let shown = self.view(&self.grant.owner, &self.grant.id, json!({}));
                let position = input["rowIndex"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or_else(changed)?;
                let row = &shown["directoryRows"][position];
                if row["key"] != input["rowKey"] || row["name"] != input["recipient"] {
                    return Err(changed());
                }
                i..i + 1
            }
            _ => return Err(changed()),
        };
        let mut updates = Vec::new();
        for row in &mut roster.rows[range] {
            let mut history = self.db.history(&self.grant.scope, &row.key)?;
            // A validated, displayed message can already have aged out of
            // the background collection. Keep its newer 100 messages intact.
            if input["windowsLocalHistoryVersion"] == 1 && seq.is_some_and(|n| history.aged_out(n))
            {
                continue;
            }
            row.clear(&mut history, seq)?;
            updates.push((row.key.clone(), history));
        }
        let previous = self.revision.clone();
        let key = input["rowKey"].as_str();
        self.commit(roster, &updates, |db, scope| {
            local::clear(db, scope, key, seq)
        })?;
        self.displayed = None;
        Ok(
            json!({"cleared":true,"wechatCacheVersion":1,"draftSession":self.session,
            "previousRevision":previous,"wechatCacheRevision":self.revision}),
        )
    }

    fn mark(&mut self, input: &Value) -> Result<Value, PersonaError> {
        let i = self.index(input)?;
        let mut roster = self.roster.clone();
        let row = &mut roster.rows[i];
        let through = input["lastSeq"].as_u64().ok_or_else(changed)?;
        if input["windowsLocalHistoryVersion"] == 1
            && (through != row.last_seq
                || !self
                    .displayed
                    .as_ref()
                    .is_some_and(|(key, seq)| *key == row.key && *seq == through))
        {
            return Err(PersonaError::bad("尚未显示最新消息，已保留未读提醒"));
        }
        let history = self.db.history(&self.grant.scope, &row.key)?;
        row.mark(&history, through)?;
        let mut result = json!({"marked":true,"unread":row.unread,"mentioned":row.mentioned});
        self.commit(roster, &[], |_, _| Ok(()))?;
        result["wechatUnread"] = json!(self
            .roster
            .rows
            .iter()
            .fold(0u64, |sum, r| sum.saturating_add(r.unread)));
        result["wechatCacheRevision"] = json!(self.revision);
        Ok(result)
    }

    fn refresh_saved_chat(&mut self, input: &Value) -> Result<Value, PersonaError> {
        let index = self.index(input)?;
        let row = &self.roster.rows[index];
        if input["windowsChatRefreshVersion"] != 1
            || input["windowsLocalHistoryVersion"] != 1
            || !input["localHistoryId"].is_string()
            || input["lastSeq"] != row.last_seq
            || row.pending
            || row.gap
            || row.history_cleared
        {
            return Err(changed());
        }
        let page = self.page(index, 100)?;
        let mut result = self
            .db
            .transaction(|db| local::refresh(db, &self.grant.scope, input, &page, true))?;
        if result["lastSeq"] == row.last_seq {
            self.displayed = Some((row.key.clone(), row.last_seq));
            result["wechatCacheRevision"] = json!(self.revision);
        }
        Ok(result)
    }

    fn page(&self, index: usize, limit: usize) -> Result<Value, PersonaError> {
        let row = &self.roster.rows[index];
        let history = self.db.history(&self.grant.scope, &row.key)?;
        let mut page = Self::history_page(row, &history, limit);
        page["wechatCacheRevision"] = json!(self.revision);
        Ok(page)
    }

    fn history_page(row: &Entry, history: &History, limit: usize) -> Value {
        json!({"verified":true,"recipient":row.name,"messages":history.page(limit),
            "historyCleared":row.history_cleared,"lastSeq":row.last_seq,"isGroup":row.is_group,
            "truncated":row.gap,"notice":if row.gap {GAP}else{""}})
    }

    fn read(
        &mut self,
        input: &Value,
        raw: &Value,
        background: bool,
    ) -> Result<Value, PersonaError> {
        let i = self.index(input)?;
        if raw["recipient"] != input["recipient"] || raw["verified"] != true {
            return Err(changed());
        }
        let messages = raw["messages"].as_array().ok_or_else(changed)?;
        let limit = limit(input)?;
        let publish = !background && input["windowsLocalHistoryVersion"] == 1 && limit == 100;
        let mut roster = self.roster.clone();
        let row = &mut roster.rows[i];
        row.is_group = raw["isGroup"].as_bool().or(row.is_group);
        let fallback = raw["visibleOnly"] == true && input["visibleOnly"] != true;
        if input["visibleOnly"] == true || fallback {
            // An arbitrary viewport is not the newest page. Never replace
            // the timeline, advance unread or reveal a deleted message here.
            if row.history_cleared || fallback && (background || input["restoreHistory"] == true) {
                return Err(PersonaError::bad(
                    "本地已清空，请使用最近消息或重新同步历史",
                ));
            }
            if fallback && publish {
                return Err(PersonaError::bad("微信未接受滚动，同步未完成，请重试。"));
            }
            let mut v = raw.clone();
            if fallback {
                v["notice"] = json!("微信未接受滚动，仅显示当前可见消息，未更新本机历史。");
            }
            v["wechatCacheRevision"] = json!(self.revision);
            return Ok(v);
        }
        let mut history = self.db.history(&self.grant.scope, &row.key)?;
        let reason = raw["history"]["reason"].as_str();
        let partial = if publish {
            // OCR can hit the 100-bubble cap while processing the last frame
            // of an interrupted scan, leaving reason=limit alongside a gap.
            match reason {
                _ if raw["history"]["unverifiedReason"].is_string() => true,
                Some("start") => raw["truncated"] == true,
                Some("limit") => messages.len() != limit,
                _ => true,
            }
        } else {
            matches!(reason, Some("unverified" | "timeout"))
        };
        if publish && partial && input["restoreHistory"] == true && row.history_cleared {
            return Err(PersonaError::bad("同步未完成，未恢复已清空的历史记录。"));
        }
        history.merge(row, messages, input["restoreHistory"] == true, partial)?;
        let key = row.key.clone();
        let name = row.name.clone();
        let complete = !partial && !row.gap;
        let mut page = Self::history_page(row, &history, limit.min(messages.len()));
        let selected_row = publish.then(|| row.view());
        page["history"] = raw["history"].clone();
        if let Some(screens) = raw["history"]["screens"].as_u64() {
            let reason = match raw["history"]["reason"].as_str() {
                Some("limit") => "已达到请求条数。",
                Some("start") => "已到可加载的最早消息。",
                Some("timeout") => "读取超时。",
                _ if raw["history"]["unverifiedReason"] == "gap" => "未能核实相邻画面的重叠。",
                _ => "本次读取中断。",
            };
            let restore = if raw["history"]["restored"] == false {
                "未能确认已回到最新消息。"
            } else {
                ""
            };
            let gap = if row.gap { GAP } else { "" };
            page["notice"] = json!(format!("检查了 {screens} 屏，{reason}{restore}{gap}"));
        }
        self.commit(roster, &[(key.clone(), history)], |db, scope| {
            if let Some(selected_row) = selected_row {
                if !local::has_directory(db, scope) {
                    local::save_directory(db, scope, &[selected_row], false)?;
                }
                local::save_page(db, scope, &key, &name, &mut page, complete)?;
            }
            Ok(())
        })?;
        page["wechatCacheRevision"] = json!(self.revision);
        if !background {
            self.recent = Some(name);
        }
        if publish && complete && page["localRetained"] != true {
            if let Some(seq) = page["messages"]
                .as_array()
                .and_then(|messages| messages.last())
                .and_then(|m| m["seq"].as_u64())
                .filter(|&seq| seq == self.roster.rows[i].last_seq)
            {
                self.displayed = Some((key, seq));
            }
        }
        if self.roster.rows[i].gap {
            self.notice = GAP.into();
        } else if self.notice == GAP {
            self.notice.clear();
        }
        Ok(page)
    }
}

// Only the owner's own instruction can request history. Model output cannot
// silently turn a request for the current screen into a scroll.
pub(super) fn read_count(instruction: &str) -> Result<Option<usize>, PersonaError> {
    if ["本屏", "当前屏幕", "当前可见", "可见消息"]
        .iter()
        .any(|s| instruction.contains(s))
    {
        return Ok(None);
    }
    static COUNT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let count =
        COUNT.get_or_init(|| regex::Regex::new(r"(?:最近|最后|最新|近)\s*([0-9]+)\s*条").unwrap());
    if let Some(n) = count.captures(instruction) {
        return n[1]
            .parse::<usize>()
            .ok()
            .filter(|v| (1..=100).contains(v))
            .map(Some)
            .ok_or_else(|| PersonaError::bad("请指定最近 1 到 100 条消息"));
    }
    Ok(Some(100))
}

fn limit(input: &Value) -> Result<usize, PersonaError> {
    match input.get("limit") {
        None => Ok(100),
        Some(n) => n
            .as_u64()
            .filter(|v| (1..=100).contains(v))
            .map(|v| v as usize)
            .ok_or_else(|| PersonaError::bad("请指定最近 1 到 100 条消息")),
    }
}

// All native calls take the same exclusive reservation as the legacy picker.
// Local clear and revocation deliberately do not queue behind a scroll.
impl PersonaWechat {
    pub(in super::super) fn inbox_target(&self) -> Option<(String, String)> {
        let state = self.lock();
        let b = state.inbox.as_ref()?;
        if state.pending.is_some() || (b.window.is_none() && !b.retry) {
            return None;
        }
        Some((b.grant.owner.clone(), b.grant.id.clone()))
    }

    pub(in super::super) async fn poll_inbox(&self, owner: &str, id: &str) -> bool {
        let (action, before) = {
            let mut state = self.lock();
            let Some(b) = state.inbox.as_mut().filter(|b| b.belongs_to(owner, id)) else {
                return false;
            };
            b.polls = b.polls.wrapping_add(1);
            let action = if b.window.is_none() {
                if !b.retry {
                    return false;
                }
                "restore"
            } else if b.polls % 5 == 0 {
                "directory-sync"
            } else {
                "check-windows"
            };
            (
                json!({"action":action,"directoryId":b.session}),
                (b.revision.clone(), b.notice.clone()),
            )
        };
        let result = self.dispatch_inbox(owner, id, &action, true, || true).await;
        if result.as_ref().is_ok_and(|v| v["deferred"] != true) {
            let read = {
                let mut state = self.lock();
                let Some(b) = state.inbox.as_mut().filter(|b| b.belongs_to(owner, id)) else {
                    return false;
                };
                let n = b.roster.rows.len();
                (0..n).map(|i|(i+b.cursor)%n).find(|&i|{
                    let r=&b.roster.rows[i];
                    r.pending && !r.ambiguous
                }).map(|i|{
                    b.cursor=i+1;
                    let row=&b.roster.rows[i];
                    json!({"action":"directory-read","directoryId":b.session,"recipient":row.name,"rowKey":row.key,"limit":100})
                })
            };
            if let Some(read) = read {
                let _ = self.dispatch_inbox(owner, id, &read, true, || true).await;
            }
        }
        self.lock()
            .inbox
            .as_ref()
            .is_some_and(|b| b.revision != before.0 || b.notice != before.1)
    }

    pub(super) async fn inbox_request(
        &self,
        owner: &str,
        id: &str,
        input: &Value,
        still_exists: impl FnOnce() -> bool + Send,
    ) -> Result<Value, PersonaError> {
        let action = input["action"].as_str().unwrap_or_default();
        if input.get("background").is_some() || action == "restore" {
            return Err(changed());
        }
        if !matches!(
            action,
            "connect-windows"
                | "directory-stop"
                | "login-status"
                | "stop"
                | "check-windows"
                | "unbind"
                | "revoke-windows-send"
                | "clear-wechat-cache"
                | "directory-mark-read"
                | "directory-sync"
                | "directory-read"
                | "directory-refresh"
                | "directory-search"
                | "directory-send"
        ) {
            return Err(PersonaError::unsupported("本机微信 OCR 连接不支持此操作"));
        }
        if matches!(
            action,
            "directory-stop"
                | "login-status"
                | "stop"
                | "unbind"
                | "revoke-windows-send"
                | "clear-wechat-cache"
                | "directory-mark-read"
                | "directory-refresh"
        ) || (action == "directory-read" && input["cachedOnly"] == true)
        {
            if !still_exists() {
                return Err(changed());
            }
            if action == "clear-wechat-cache"
                && input["scope"] == "message"
                && input["windowsLocalHistoryVersion"] == 1
            {
                // Match the sequence against the exact screen the user saw,
                // not the same index in a newer background collection. The
                // revision is checked again under the lock in Inbox::clear.
                let mut lookup = input.clone();
                lookup["action"] = json!("read-local-history");
                let saved = self.local_request(owner, id, &lookup)?;
                let i = input["messageIndex"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or_else(changed)?;
                if saved["localSavedAt"] != input["localSavedAt"]
                    || saved["messages"][i]["seq"] != input["messageSeq"]
                    || saved["wechatCacheRevision"] != input["wechatCacheRevision"]
                {
                    return Err(changed());
                }
            }
            let mut state = self.lock();
            if action == "directory-refresh" {
                let (_, scope) = self.checked_local(owner, id, input)?;
                if !state
                    .inbox
                    .as_ref()
                    .is_some_and(|b| b.saved_scope() == scope)
                {
                    return Err(changed());
                }
            }
            let b = state
                .inbox
                .as_mut()
                .filter(|b| b.belongs_to(owner, id))
                .ok_or_else(changed)?;
            match action {
                "unbind" => {
                    b.db.transaction(|tx| {
                        b.revoke()?;
                        local::revoke(tx, owner, id)
                    })?;
                    state.inbox = None;
                    state.cancel(owner, id, false);
                }
                "revoke-windows-send" => {
                    let mut grant = b.grant.clone();
                    grant.send = false;
                    b.db.authorize(&grant)?;
                    b.grant = grant;
                    if let Some(w) = &mut b.window {
                        w["sendMode"] = json!("confirm");
                    }
                    state.cancel(owner, id, true);
                }
                "login-status" | "stop" => {}
                _ if b.window.is_none() => return Err(PersonaError::bad(IDENTITY)),
                "clear-wechat-cache" => return b.clear(input),
                _ if input["directoryId"] != b.session => return Err(changed()),
                "directory-mark-read" => return b.mark(input),
                "directory-refresh" => return b.refresh_saved_chat(input),
                "directory-read" => return b.page(b.index(input)?, limit(input)?),
                "directory-stop" => {
                    if state.pending.as_ref().is_some_and(|p| p.directory_scan) {
                        state.cancel(owner, id, false);
                    }
                    return Ok(json!({"stopped":true}));
                }
                _ => return Err(changed()),
            }
            return Ok(self.view_locked(&mut state, owner, id));
        }
        self.dispatch_inbox(owner, id, input, false, still_exists)
            .await
    }

    async fn dispatch_inbox(
        &self,
        owner: &str,
        id: &str,
        input: &Value,
        background: bool,
        still_exists: impl FnOnce() -> bool + Send,
    ) -> Result<Value, PersonaError> {
        let action = input["action"].as_str().unwrap_or_default();
        let request_id = input["requestId"].as_str().unwrap_or_default();
        // Queue one native step at a time. An interactive request waiting on
        // a poll takes priority over its follow-up read. Never queue behind
        // another foreground send, or interrupt native focus restoration.
        let (_poll, _manual) = if background {
            let Ok(guard) = self.inbox_gate.try_write() else {
                return Ok(json!({"deferred":true}));
            };
            (Some(guard), None)
        } else {
            if self.lock().pending.as_ref().is_some_and(|p| !p.inbox_poll) {
                return Err(PersonaError::bad("微信正在处理其他请求，请稍后重试"));
            }
            (None, Some(self.inbox_gate.read().await))
        };
        let (mut op, packet, revision) = {
            let mut state = self.lock();
            self.ensure_native(&mut state)?;
            state.check_idle()?;
            if state
                .binding
                .as_ref()
                .is_some_and(|b| !b.belongs_to(owner, id))
                || state
                    .inbox
                    .as_ref()
                    .is_some_and(|b| !b.belongs_to(owner, id))
            {
                return Err(PersonaError::bad(OTHER));
            }
            let mut packet = json!({"background":background});
            if action == "connect-windows" {
                if input["windowsOcrInboxVersion"] != 1
                    || (!cfg!(test) && !wechat_native::ocr_available())
                {
                    return Err(PersonaError::bad(
                        "此连接需要支持本地 OCR 的 Windows 微信组件",
                    ));
                }
                packet = json!({"action":"select","persona":id,"offerOcrInbox":true,
                    "offerChatRead":true,"offerHistory":true,"offerSessionSend":input["sendGrantVersion"]==1});
                if input["windowsLocalHistoryVersion"] == 1 {
                    self.offer_local(owner, id, &mut packet)?;
                }
                // The native selector compares a fresh profile with the last
                // authorized scope. Never take comparison data from the client.
                if let Some(current) = state.inbox.as_ref() {
                    packet["savedInboxScope"] = json!(current.grant.scope);
                    packet["inboxOwner"] = json!(owner);
                }
            } else {
                let b = state.inbox.as_ref().ok_or_else(changed)?;
                if action.starts_with("directory-") && input["directoryId"] != b.session {
                    return Err(changed());
                }
                if action == "restore" && background && b.retry && b.window.is_none() {
                    packet = json!({"action":"ocr-identify","sendEnabled":b.grant.send,"background":true});
                } else {
                    packet["window"] = b
                        .window
                        .clone()
                        .ok_or_else(|| PersonaError::bad(IDENTITY))?;
                    match action {
                        "check-windows" => {
                            packet["action"] = json!("read");
                            if background {
                                packet["windowStamp"] = b.stamp.clone();
                            }
                        }
                        "directory-sync" => {
                            packet["action"] = json!("directory");
                            // An interrupted bootstrap must get another full sweep.
                            // Two pages from the top can never reach older rows.
                            packet["incremental"] = json!(background && b.roster.complete);
                            packet["verifyIdentity"] = json!(background && b.polls % 25 == 0);
                        }
                        "directory-search" => {
                            let query = input["query"]
                                .as_str()
                                .map(str::trim)
                                .filter(|s| {
                                    !s.is_empty()
                                        && s.encode_utf16().count() <= 100
                                        && !s.chars().any(char::is_control)
                                })
                                .ok_or_else(|| {
                                    PersonaError::bad("请输入有效的微信好友或群聊名称")
                                })?;
                            packet["action"] = json!("ocr-search");
                            packet["query"] = json!(query);
                        }
                        "directory-read" | "directory-send" => {
                            let row = &b.roster.rows[b.index(input)?];
                            packet["recipient"] = json!(row.name);
                            packet["rowKey"] = json!(row.key);
                            packet["searchResult"] = json!(row.search_result);
                            if action == "directory-read" {
                                packet["action"] = json!("read-chat");
                                let visible = input["visibleOnly"] == true;
                                if input["restoreHistory"] == true && (visible || background) {
                                    return Err(changed());
                                }
                                packet["includeHistory"] = json!(!visible);
                                let requested = limit(input)?;
                                packet["limit"] = json!(if !visible
                                    && (row.history_cleared || input["restoreHistory"] == true)
                                {
                                    100
                                } else {
                                    requested
                                });
                            } else {
                                if !b.grant.send || background {
                                    return Err(PersonaError::bad("尚未授权本机微信发送，未发送"));
                                }
                                let text = input["text"]
                                    .as_str()
                                    .filter(|s| {
                                        !s.trim().is_empty()
                                            && s.encode_utf16().count() <= 12000
                                            && !s.chars().any(|c| {
                                                c.is_control() && !matches!(c, '\t' | '\r' | '\n')
                                            })
                                    })
                                    .ok_or_else(|| PersonaError::bad("请填写有效的微信消息正文"))?;
                                if Uuid::parse_str(request_id).is_err() {
                                    return Err(PersonaError::bad("缺少有效的发送标识"));
                                }
                                if let Some(receipt) = b.db.reserve(
                                    &b.grant.scope,
                                    request_id,
                                    &hash(&[&row.key, text]),
                                )? {
                                    return Ok(receipt);
                                }
                                packet["action"] = json!("send");
                                packet["text"] = json!(text);
                            }
                        }
                        _ => return Err(changed()),
                    }
                }
            }
            if action == "directory-read" && !background && input["windowsLocalHistoryVersion"] == 1
            {
                state.inbox.as_mut().ok_or_else(changed)?.displayed = None;
            }
            let revision = state.inbox.as_ref().map(|b| b.revision.clone());
            let op = self.begin(
                &mut state,
                owner,
                id,
                matches!(action, "directory-send" | "connect-windows" | "restore"),
            );
            let pending = state.pending.as_mut().unwrap();
            pending.directory_scan = action == "directory-sync";
            pending.inbox_poll = background;
            (op, packet, revision)
        };
        if !still_exists() {
            return Err(changed());
        }
        let send = action == "directory-send";
        let result = op
            .call(packet, if send { UNKNOWN_SEND } else { CHANGED })
            .await;
        let mut state = self.lock();
        if !state.pending.as_ref().is_some_and(|p| p.cancel.is_some()) {
            return if send { Ok(unknown()) } else { Err(changed()) };
        }
        self.ensure_native(&mut state)?;
        if matches!(action, "connect-windows" | "restore") {
            let previous = if action == "restore" {
                Some(&state.inbox.as_ref().ok_or_else(changed)?.grant)
            } else {
                None
            };
            let verified = result.and_then(|v| self.verify_inbox(owner, id, &v, previous));
            match verified {
                Ok(b) => {
                    state.binding = None;
                    state.connect_challenge = None;
                    state.inbox = Some(b);
                }
                Err(e) => {
                    if let Some(b) = &mut state.inbox {
                        if action == "restore" && e.code != Some("ocr-window") {
                            b.pause(false)
                        } else {
                            b.failure(&e)
                        }
                    }
                    return Err(e);
                }
            }
            return Ok(self.view_locked(&mut state, owner, id));
        }
        let b = state
            .inbox
            .as_mut()
            .filter(|b| b.belongs_to(owner, id))
            .ok_or_else(changed)?;
        if send {
            return b.receipt(input, result, Some(&b.revision) == revision.as_ref());
        }
        // A manual clear/read acknowledgement can race an in-flight scroll.
        if Some(&b.revision) != revision.as_ref() {
            return Err(changed());
        }
        let result = result.and_then(|v| {
            if action == "directory-read" {
                return b.read(input, &v, background);
            }
            let search = action == "directory-search";
            let publish = (action == "directory-sync" || search)
                && !background
                && input["windowsLocalHistoryVersion"] == 1;
            let (rows, retained) = b.observe(&v, search, publish)?;
            if background {
                return Ok(json!({"deferred":v["deferred"]==true}));
            }
            let mut view = b.view(
                owner,
                id,
                json!({"enabled":false,"machine":gethostname::gethostname().to_string_lossy()}),
            );
            if search {
                view["searchRows"] = Value::Array(rows);
            }
            if retained {
                view["localRetained"] = json!(true);
                view["directoryNotice"] = json!("同步未完成，已保留上次完整会话列表。请重试。");
            }
            Ok(view)
        });
        if let Err(e) = &result {
            b.failure(e);
        }
        result
    }

    pub(super) fn verify_inbox(
        &self,
        owner: &str,
        id: &str,
        v: &Value,
        previous: Option<&Grant>,
    ) -> Result<Inbox, PersonaError> {
        Inbox::verify(
            self.legacy.parent().ok_or_else(changed)?,
            owner,
            id,
            v,
            previous,
        )
    }

    pub(super) async fn inbox_command(
        &self,
        owner: &str,
        id: &str,
        recipient: &str,
        text: Option<&str>,
        count: Option<usize>,
    ) -> Result<String, PersonaError> {
        let session = {
            let state = self.lock();
            let b = state
                .inbox
                .as_ref()
                .filter(|b| b.belongs_to(owner, id) && b.window.is_some())
                .ok_or_else(changed)?;
            if text.is_some() && !b.grant.send {
                return Err(PersonaError::bad("请先授权本机微信发送，未发送"));
            }
            b.session.clone()
        };
        // Resolve a name against WeChat itself, including contacts outside
        // the cached viewport. Never guess between namesakes for an AI turn.
        let results = self
            .inbox_request(
                owner,
                id,
                &json!({"action":"directory-search","directoryId":session,"query":recipient}),
                || true,
            )
            .await?;
        let rows = results["searchRows"].as_array().ok_or_else(changed)?;
        let mut matches = rows.iter().filter(|r| r["name"] == recipient);
        let first = matches
            .next()
            .ok_or_else(|| PersonaError::bad("未找到可核实的同名微信会话，请从微信面板选择"))?;
        if matches.next().is_some() || first["ambiguous"] == true {
            return Err(PersonaError::bad(
                "有同名微信会话，请在微信面板中选择并核对",
            ));
        }
        let request = json!({"action":if text.is_some(){"directory-send"}else{"directory-read"},
            "recipient":recipient,"directoryId":session,"rowKey":first["key"],"text":text,
            "requestId":token(),"limit":count.unwrap_or(100),"visibleOnly":count.is_none()});
        let v = self.inbox_request(owner, id, &request, || true).await?;
        if let Some(text) = text {
            return match v["outcome"].as_str() {
                Some("verified") => {
                    Ok(format!("微信「{recipient}」中已核实本次发出的消息：{text}"))
                }
                Some("not_sent") => Err(PersonaError::bad(v["error"].as_str().unwrap_or("未发送"))),
                _ => Err(PersonaError::bad(UNKNOWN_SEND)),
            };
        }
        let scope = if count.is_some() {
            "最近消息"
        } else {
            "本屏消息"
        };
        let mut lines = vec![format!("微信「{recipient}」{scope}（按时间顺序）")];
        for m in v["messages"].as_array().ok_or_else(changed)? {
            let sender = m["sender"]
                .as_str()
                .unwrap_or(match m["direction"].as_str() {
                    Some("outgoing") => "我",
                    Some("incoming") => "对方",
                    _ => "发送方未标明",
                });
            lines.push(format!(
                "{}：{}",
                sender,
                m["text"].as_str().unwrap_or_default()
            ));
        }
        if count.is_some() && v["truncated"] == true {
            lines.push(GAP.into());
        }
        Ok(lines.join("\n"))
    }
}

impl Inbox {
    fn receipt(
        &mut self,
        input: &Value,
        result: Result<Value, PersonaError>,
        update_history: bool,
    ) -> Result<Value, PersonaError> {
        let mut receipt = match result {
            Ok(v)
                if v["state"] == "verified"
                    && v["verified"] == true
                    && v["recipient"] == input["recipient"]
                    && v["text"] == input["text"] =>
            {
                self.recent = input["recipient"].as_str().map(str::to_owned);
                self.stamp = Value::Null;
                if update_history {
                    // A failed local cache write must not turn a verified
                    // send into a retryable error for the caller.
                    if let Err(e) = self.record_sent(input, &v["message"]) {
                        self.notice = e.message;
                    }
                }
                json!({"state":"sent","outcome":"verified"})
            }
            Ok(v) if v["state"] == "not_sent" => {
                let msg = v["message"]
                    .as_str()
                    .unwrap_or("未点击微信发送，请核对会话和草稿");
                if msg.contains("ocr-account") || msg.contains("微信账号") {
                    self.pause(false)
                }
                json!({"state":"failed","outcome":"not_sent","error":msg})
            }
            Err(e) => {
                self.failure(&e);
                unknown()
            }
            _ => unknown(),
        };
        if let Err(e) = self.db.finish(
            &self.grant.scope,
            input["requestId"].as_str().unwrap_or_default(),
            &receipt,
        ) {
            self.notice = e.message;
        }
        receipt["wechatCacheRevision"] = json!(self.revision);
        Ok(receipt)
    }

    fn record_sent(&mut self, input: &Value, bubble: &Value) -> Result<(), PersonaError> {
        let i = self.index(input)?;
        let mut roster = self.roster.clone();
        let mut row = roster.rows.remove(i);
        let key = row.key.clone();
        let mut history = self.db.history(&self.grant.scope, &key)?;
        let message = if bubble["direction"] == "outgoing" && bubble["text"].is_string() {
            bubble.clone()
        } else {
            json!({"direction":"outgoing","text":input["text"]})
        };
        history.append_sent(&mut row, message);
        let seq = row.last_seq;
        row.time = chrono::Local::now().format("%H:%M").to_string();
        let pos = if row.pinned {
            0
        } else {
            roster.rows.iter().take_while(|e| e.pinned).count()
        };
        roster.rows.insert(pos, row);
        self.commit(roster, &[(key.clone(), history)], |db, scope| {
            local::sent(
                db,
                scope,
                &key,
                input["text"].as_str().unwrap_or_default(),
                Some(seq),
            )
        })
    }
}

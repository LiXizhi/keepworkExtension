//! Codex progress repair can only inspect the exact owned turn. An active
//! execution never shares a transport with the larger history read.
use super::*;

const GAP: &str = "_progressGap";
pub(super) const HISTORY_LIMIT: usize = 256;

#[derive(Default)]
pub(super) struct Repair {
    scheduled: Option<(String, bool)>,
    reading: Arc<AsyncMutex<()>>,
}

fn sync_state(data: &mut Value, state: &str) {
    data["progressSync"] = json!({
        "state":state, "reason":"EVENT_BACKLOG", "recoverable":data["turnId"].is_string()
    });
}

pub(super) fn clear_progress(data: &mut Value) {
    if let Some(fields) = data.as_object_mut() {
        fields.remove(GAP);
        fields.remove("progressSync");
    }
}

/// An unknown item or a large number of affected items requires checking
/// the entire current turn. Never accumulate an unbounded list of dropped IDs.
pub(super) fn mark_gap(data: &mut Value, params: &Value) {
    if (params["threadId"].is_string() && data["threadId"] != params["threadId"])
        || (params["turnId"].is_string()
            && data["turnId"].is_string()
            && data["turnId"] != params["turnId"])
    {
        return;
    }
    if !data[GAP]["items"].is_array() {
        data[GAP] = json!({"id":id(), "items":[], "all":false});
    }
    let gap = &mut data[GAP];
    if !gap["controls"].is_array() {
        gap["controls"] = json!([]);
    }
    let control = params["control"] == true;
    let key = if control { "controls" } else { "items" };
    let mut overflow = params["overflow"] == true;
    for id in std::iter::once(&params["itemId"])
        .chain(params["otherItemIds"].as_array().into_iter().flatten())
    {
        if !id
            .as_str()
            .is_some_and(|id| !id.is_empty() && id.len() <= 256)
        {
            gap["all"] = json!(true);
            overflow |= !control;
            continue;
        }
        let ids = gap[key].as_array_mut().unwrap();
        if !ids.contains(id) {
            if ids.len() < HISTORY_LIMIT {
                ids.push(id.clone());
            } else {
                overflow = true;
            }
        }
    }
    if overflow {
        gap["all"] = json!(true);
        gap["overflow"] = json!(true);
    }
    if control && gap["all"] == true && ACTIVE.contains(&data["status"].as_str().unwrap_or("")) {
        data["status"] = json!("uncertain");
    }
    sync_state(data, "delayed");
}

fn contains_text(value: &Value) -> bool {
    value.as_str().is_some_and(|t| !t.is_empty())
        || value.as_array().is_some_and(|parts| {
            parts.iter().any(|part| {
                part.as_str()
                    .or_else(|| part["text"].as_str())
                    .is_some_and(|t| !t.is_empty())
            })
        })
}

fn authoritative(item: &Value) -> bool {
    match item["type"].as_str() {
        Some("agentMessage" | "plan") => contains_text(&item["text"]),
        Some("commandExecution") => contains_text(&item["aggregatedOutput"]),
        Some("reasoning") => contains_text(&item["summary"]) || contains_text(&item["content"]),
        _ => false,
    }
}

/// Check the *incoming* completion, not its projection after merge_item, which
/// also contains partial text retained when the provider sent an empty shell.
pub(super) fn observe_completion(data: &mut Value, item: &Value) {
    if !data[GAP].is_object() {
        return;
    }
    let gap = &mut data[GAP];
    let has_text = authoritative(item);
    let mut empty = true;
    for key in ["items", "controls"] {
        if let Some(ids) = gap[key].as_array_mut() {
            if has_text || (key == "controls" && final_tool(item)) {
                ids.retain(|i| *i != item["id"]);
            }
            empty &= ids.is_empty();
        }
    }
    if empty && gap["all"] != true {
        clear_progress(data);
    }
}

fn final_tool(item: &Value) -> bool {
    matches!(
        item["status"].as_str(),
        Some("completed" | "failed" | "interrupted" | "unknown")
    )
}

fn historical(data: &Value) -> bool {
    data["status"] == "interrupted"
        && data["error"]
            .as_str()
            .is_some_and(|e| e.starts_with("Native CLI event limit exceeded"))
}

struct Target {
    request: Value,
    cursor: u64,
    generation: Option<String>,
    thread: String,
    turn: String,
    account: Option<String>,
}

impl Target {
    fn new(session: &Session) -> Self {
        let data = &session.data;
        Self {
            request: data["lastRequestId"].clone(),
            cursor: data["cursor"].as_u64().unwrap_or_default(),
            generation: session.harness.as_ref().map(|h| h.generation().to_owned()),
            thread: data["threadId"].as_str().unwrap_or_default().to_owned(),
            turn: data["turnId"].as_str().unwrap_or_default().to_owned(),
            account: data["accountId"].as_str().map(str::to_owned),
        }
    }

    fn matches(&self, session: &Session, owner: &str) -> bool {
        let data = &session.data;
        data["removed"] != true
            && data["owner"] == owner
            && data["backend"] == "codex"
            && data["threadId"] == self.thread
            && data["turnId"].as_str().unwrap_or_default() == self.turn
            && data["lastRequestId"] == self.request
            && data["accountId"].as_str() == self.account.as_deref()
            && self.generation.as_deref() == session.harness.as_ref().map(|h| h.generation())
    }
}

struct Turn {
    items: Vec<Value>,
    status: String,
    error: Value,
}

fn extract_turn(thread: &Value, target: &Target) -> Option<Turn> {
    if thread["id"] != target.thread || target.turn.is_empty() {
        return None;
    }
    let mut turns = thread["turns"]
        .as_array()?
        .iter()
        .filter(|t| t["id"] == target.turn);
    let turn = turns.next()?;
    if turns.next().is_some() || !turn["items"].is_array() {
        return None;
    }
    let status = turn["status"].as_str()?;
    if !matches!(status, "completed" | "failed" | "interrupted") {
        // Live output can still arrive. Filling an earlier delta now would
        // append the same bytes twice when the next native fragment arrives.
        return None;
    }
    let filtered = json!({"id":target.thread,"turns":[turn]});
    let items = native::thread_items(&filtered, &target.thread).ok()?;
    Some(Turn {
        items,
        status: status.into(),
        error: scrub(&turn["error"]["message"], 0, &mut 4096),
    })
}

fn merge_turn(session: &mut Session, turn: Turn) {
    let data = &mut session.data;
    let all = data[GAP]["all"] == true;
    let mut controls = data[GAP]["controls"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut missing = data[GAP]["items"].as_array().cloned().unwrap_or_default();
    let items = data["items"].as_array_mut().expect("session items");
    // Walk backwards so a missing item goes before its next known neighbour.
    let mut next = items.len();
    let mut found = false;
    for mut item in turn.items.into_iter().rev() {
        if !item["id"].is_string() || !item["type"].is_string() || item["type"] == "userMessage" {
            continue;
        }
        let existing = items.iter().position(|old| old["id"] == item["id"]);
        if let Some(index) = existing {
            next = index;
        }
        let targeted = missing.contains(&item["id"]);
        if !targeted && !controls.contains(&item["id"]) && !all {
            continue;
        }
        if let Some(index) = existing {
            let old = &items[index];
            if old["type"] != item["type"] {
                continue;
            }
            if matches!(
                old["status"].as_str(),
                Some("completed" | "failed" | "interrupted")
            ) {
                // Preserve confirmed outcomes even when the text was truncated.
                if (targeted || !contains_text(&old["aggregatedOutput"]))
                    && contains_text(&item["aggregatedOutput"])
                {
                    items[index]["aggregatedOutput"] = item["aggregatedOutput"].take();
                    missing.retain(|id| *id != item["id"]);
                }
                if item["status"] == items[index]["status"] {
                    controls.retain(|id| *id != item["id"]);
                    found = true;
                }
                continue;
            }
        }
        // An exit code supplied by aborted command cleanup is not a test verdict.
        if item["type"] == "commandExecution"
            && turn.status == "interrupted"
            && item["exitCode"] == -1
        {
            item["status"] = json!("unknown");
        }
        let has_text = authoritative(&item);
        if has_text {
            missing.retain(|id| *id != item["id"]);
        }
        if has_text || final_tool(&item) {
            controls.retain(|id| *id != item["id"]);
            found = true;
        }
        if let Some(index) = existing {
            item_stream::merge_item(&mut items[index], item);
        } else {
            items.insert(next, item);
        }
    }
    if ACTIVE.contains(&data["status"].as_str().unwrap_or("")) {
        data["status"] = json!(turn.status);
        data["error"] = json!(turn.error.as_str().unwrap_or(""));
        data["pending"] = json!([]);
        session.pending.clear();
    }
    if missing.is_empty() && controls.is_empty() && data[GAP]["overflow"] != true && (!all || found)
    {
        clear_progress(data);
    } else {
        data[GAP]["items"] = json!(missing);
        data[GAP]["controls"] = json!(controls);
        sync_state(data, "partial");
    }
}

impl AgentManager {
    pub(super) fn schedule_repair(self: &Arc<Self>, session_id: &str) {
        let (owner, token, uncertain) = {
            let sessions = self.sessions.lock().unwrap();
            let Some(s) = sessions.get(session_id) else {
                return;
            };
            let data = &s.data;
            let Some(token) = data[GAP]["id"].as_str() else {
                return;
            };
            // A live stream normally repairs itself via item/completed. Wait
            // for a terminal turn before spending the three query attempts.
            if data["backend"] != "codex"
                || data["removed"] == true
                || matches!(
                    data["status"].as_str(),
                    Some("starting" | "running" | "waiting")
                )
            {
                return;
            }
            (
                data["owner"].as_str().unwrap_or_default().to_owned(),
                token.to_owned(),
                data["status"] == "uncertain",
            )
        };
        let delays: &'static [u64] = {
            let mut repairs = self.repairs.lock().unwrap();
            let repair = repairs.entry(session_id.to_owned()).or_default();
            // Reserve one of the three reads for a terminal notification
            // that may arrive long after the initial uncertainty.
            let delays: &[u64] = match &repair.scheduled {
                Some((old, true)) if old == &token && !uncertain => &[2],
                Some((old, _)) if old == &token => return,
                _ if uncertain => &[2, 5],
                _ => &[2, 5, 15],
            };
            repair.scheduled = Some((token.clone(), uncertain));
            delays
        };
        let weak = Arc::downgrade(self);
        let session_id = session_id.to_owned();
        tokio::spawn(async move {
            for &delay in delays {
                tokio::time::sleep(Duration::from_secs(delay)).await;
                let Some(manager) = weak.upgrade() else {
                    break;
                };
                if manager.closing.load(Ordering::Acquire)
                    || manager
                        .sessions
                        .lock()
                        .unwrap()
                        .get(&session_id)
                        .is_none_or(|s| {
                            s.data[GAP]["id"] != token
                                || (uncertain && s.data["status"] != "uncertain")
                        })
                {
                    break;
                }
                let _ = manager
                    .repair_progress(&session_id, &owner, Some(&token))
                    .await;
            }
        });
    }

    pub(super) async fn sync_progress(
        self: &Arc<Self>,
        session_id: &str,
        owner: &str,
    ) -> Result<Value, String> {
        self.repair_progress(session_id, owner, None).await
    }

    async fn repair_progress(
        self: &Arc<Self>,
        session_id: &str,
        owner: &str,
        token: Option<&str>,
    ) -> Result<Value, String> {
        let current = self.view(session_id, owner)?;
        if current["backend"] != "codex"
            || (!current["progressSync"].is_object() && !historical(&current))
        {
            return Ok(current);
        }
        let gate = self
            .repairs
            .lock()
            .unwrap()
            .entry(session_id.to_owned())
            .or_default()
            .reading
            .clone();
        let Ok(guard) = gate.clone().try_lock_owned() else {
            // Share an in-flight read instead of queuing another RPC.
            let _done = gate.lock().await;
            return self.view(session_id, owner);
        };
        let mut target = None;
        self.edit(session_id, |s| {
            if s.data["owner"] != owner || s.data["removed"] == true {
                return Err("Agent session not found".into());
            }
            if token.is_some_and(|id| s.data[GAP]["id"] != id)
                || (!s.data[GAP].is_object() && !historical(&s.data))
            {
                return Err("Session state changed during sync".into());
            }
            if !s.data[GAP].is_object() {
                // Legacy interrupted rows have no marker, but their pending
                // commands identify exactly which results must be confirmed.
                let pending: Vec<_> = s.data["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .rev()
                    .take_while(|item| item["type"] != "userMessage")
                    .filter(|item| {
                        matches!(item["status"].as_str(), Some("inProgress" | "running"))
                    })
                    .filter_map(|item| item["id"].as_str().filter(|id| id.len() <= 256))
                    .take(HISTORY_LIMIT)
                    .map(str::to_owned)
                    .collect();
                mark_gap(&mut s.data, &json!({"control":true}));
                s.data[GAP]["controls"] = json!(pending);
            }
            sync_state(&mut s.data, "recovering");
            if let Some(harness) = &s.harness {
                harness.record_recovery();
            }
            target = Some(Target::new(s));
            Ok(())
        })?;
        let mut target = target.expect("started progress read");
        // Account for the write of the recovering marker itself.
        target.cursor += 1;
        // The phone may disconnect after the recovering snapshot. Keep the
        // single read alive, so the session can still leave that state.
        let manager = self.clone();
        let owner = owner.to_owned();
        let session_id = session_id.to_owned();
        tokio::spawn(async move {
            let _guard = guard;
            let turn = manager.read_progress(&target, &owner).await;
            if manager.closing.load(Ordering::Acquire) {
                return Err("Agent service is stopping".into());
            }
            manager
                .edit_native(&session_id, None, |s| {
                    if !target.matches(s, &owner) || !s.data[GAP].is_object() {
                        return Err("Session state changed during sync".into());
                    }
                    if let Some(turn) = turn.filter(|_| s.data["cursor"] == target.cursor) {
                        merge_turn(s, turn);
                    } else {
                        sync_state(&mut s.data, "partial");
                    }
                    Ok(())
                })
                .or_else(|_| manager.view(&session_id, &owner))
        })
        .await
        .map_err(|_| "Progress synchronization failed".to_string())?
    }

    async fn read_progress(self: &Arc<Self>, target: &Target, owner: &str) -> Option<Turn> {
        if target.turn.is_empty() || self.closing.load(Ordering::Acquire) {
            return None;
        }
        let cwd = self.file.parent()?.join("agent-workspaces/model-discovery");
        std::fs::create_dir_all(&cwd).ok()?;
        let cwd = canonical_root(&cwd.to_string_lossy()).ok()?;
        let home = target
            .account
            .as_deref()
            .map(|id| self.codex_home(owner, id))
            .transpose()
            .ok()?;
        let reader = self
            .harness_for("codex", &cwd, true, home.as_deref())
            .await
            .ok()?;
        let response = reader
            .call(
                "thread/read",
                json!({"threadId":target.thread,"includeTurns":true}),
                Duration::from_secs(10),
            )
            .await
            .ok()?;
        extract_turn(&response["thread"], target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row() -> Value {
        json!({
            "id":"session","conversationId":"chat","owner":"a".repeat(64),
            "backend":"codex","roots":[std::env::temp_dir()],"turnId":"turn",
            "threadId":"thread","status":"completed","cursor":1,"pending":[],
            "lastRequestId":"req","submissions":{"req":{"state":"accepted","turnId":"turn"}},
            "items":[{"id":"reply","type":"agentMessage","text":"part"},
                     {"id":"cmd","type":"commandExecution","status":"inProgress"}]
        })
    }

    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn open(data: Value) -> (Arc<AgentManager>, Fixture) {
        let temp = Fixture(std::env::temp_dir().join(format!("kw-progress-{}", id())));
        std::fs::create_dir_all(&temp.0).unwrap();
        let file = temp.0.join("registry.json");
        std::fs::write(&file, serde_json::to_vec(&vec![data]).unwrap()).unwrap();
        (AgentManager::open(file, 0), temp)
    }

    #[test]
    fn gap_requires_matching_nonempty_completed_item() {
        let mut data = row();
        mark_gap(&mut data, &json!({"threadId":"other","itemId":"reply"}));
        mark_gap(&mut data, &json!({"turnId":"older","itemId":"reply"}));
        assert!(data.get(GAP).is_none());
        for _ in 0..2 {
            mark_gap(&mut data, &json!({"itemId":"reply"}));
        }
        assert_eq!(data[GAP]["items"], json!(["reply"]));
        assert!(snapshot(&data).get(GAP).is_none());
        observe_completion(
            &mut data,
            &json!({"id":"other","type":"agentMessage","text":"done"}),
        );
        observe_completion(
            &mut data,
            &json!({"id":"reply","type":"agentMessage","text":""}),
        );
        assert_eq!(data["progressSync"]["state"], "delayed");
        observe_completion(
            &mut data,
            &json!({"id":"reply","type":"agentMessage","text":"完成🙂"}),
        );
        assert!(data.get("progressSync").is_none());
        data["status"] = json!("running");
        mark_gap(&mut data, &json!({"control":true,"itemId":"cmd"}));
        assert_eq!(data["status"], "running");
        observe_completion(
            &mut data,
            &json!({"id":"cmd","type":"commandExecution","status":"completed","aggregatedOutput":""}),
        );
        assert!(data.get(GAP).is_none());
        mark_gap(&mut data, &json!({"control":true}));
        assert_eq!(data["status"], "uncertain");
        for i in 0..1000 {
            mark_gap(&mut data, &json!({"itemId":format!("{i}")}));
        }
        assert_eq!(data[GAP]["items"].as_array().unwrap().len(), HISTORY_LIMIT);
        assert_eq!(data[GAP]["all"], true);
    }

    #[test]
    fn repair_is_fenced_by_turn_owner_request_account_and_data_revision() {
        let (manager, _tmp) = open(row());
        let mut sessions = manager.sessions.lock().unwrap();
        let session = sessions.get_mut("session").unwrap();
        let owner = "a".repeat(64);
        let target = Target::new(session);
        assert!(target.matches(session, &owner));
        assert!(!target.matches(session, &"b".repeat(64)));
        for key in ["threadId", "turnId", "accountId", "lastRequestId"] {
            let old = session.data[key].clone();
            session.data[key] = json!("other");
            assert!(!target.matches(session, &owner));
            session.data[key] = old;
        }
        for response in [
            json!({"id":"other","turns":[{"id":"turn","status":"completed","items":[]}]}),
            json!({"id":"thread","turns":[{"id":"old","status":"completed","items":[]}]}),
            json!({"id":"thread","turns":[{"id":"turn","status":"inProgress","items":[]}]}),
        ] {
            assert!(extract_turn(&response, &target).is_none());
        }
        let mut response = json!({"id":"thread","turns":[
            {"id":"other","status":"completed","items":[{"id":"reply","type":"agentMessage","text":"other"}]},
            {"id":"turn","status":"completed","items":[
                {"id":"reply","type":"agentMessage","text":"recovered","secret":"omit"},
                {"id":"cmd","type":"commandExecution","status":"completed"}
            ]}
        ]});
        session.data["status"] = json!("running");
        mark_gap(&mut session.data, &json!({"control":true,"itemId":"reply"}));
        merge_turn(session, extract_turn(&response, &target).unwrap());
        assert_eq!(session.data["items"][0]["text"], "recovered");
        assert!(session.data["items"][0].get("secret").is_none());
        assert_eq!(session.data["items"][1]["status"], "inProgress");
        assert_eq!(session.data["status"], "completed");
        assert!(session.data.get(GAP).is_none());
        response["turns"][1]["items"][0]["text"] = json!("");
        mark_gap(&mut session.data, &json!({"itemId":"reply"}));
        merge_turn(session, extract_turn(&response, &target).unwrap());
        assert_eq!(session.data["progressSync"]["state"], "partial");
        assert_eq!(session.data["items"][0]["text"], "recovered");
    }

    #[test]
    fn each_missing_delta_needs_its_own_authoritative_content() {
        let (manager, _tmp) = open(row());
        let mut sessions = manager.sessions.lock().unwrap();
        let s = sessions.get_mut("session").unwrap();
        let history = |items| Turn {
            items,
            status: "completed".into(),
            error: Value::Null,
        };
        mark_gap(
            &mut s.data,
            &json!({"itemId":"reply","otherItemIds":["cmd"]}),
        );
        mark_gap(&mut s.data, &json!({"itemId":"cmd","control":true}));
        let empty = json!({"id":"cmd","type":"commandExecution","status":"completed","aggregatedOutput":""});
        observe_completion(&mut s.data, &empty);
        merge_turn(
            s,
            history(vec![
                json!({"id":"reply","type":"agentMessage","text":""}),
                empty.clone(),
            ]),
        );
        assert_eq!(s.data[GAP]["items"], json!(["reply", "cmd"]));
        assert_eq!(s.data["progressSync"]["state"], "partial");
        merge_turn(
            s,
            history(vec![
                json!({"id":"reply","type":"agentMessage","text":"done"}),
            ]),
        );
        assert_eq!(s.data[GAP]["items"], json!(["cmd"]));
        merge_turn(s, history(vec![empty]));
        assert_eq!(s.data["progressSync"]["state"], "partial");
        let cmd = json!({"id":"cmd","type":"commandExecution","status":"completed","aggregatedOutput":"ok"});
        merge_turn(s, history(vec![cmd.clone()]));
        assert!(s.data.get(GAP).is_none());
        mark_gap(&mut s.data, &json!({"itemId":"cmd","overflow":true}));
        merge_turn(s, history(vec![cmd]));
        assert_eq!(s.data["progressSync"]["state"], "partial");
    }

    #[tokio::test]
    async fn missing_account_retains_partial_result_and_never_uses_default_identity() {
        let mut data = row();
        data["accountId"] = json!(id());
        mark_gap(&mut data, &json!({"itemId":"reply"}));
        let (manager, _tmp) = open(data);
        let owner = "a".repeat(64);
        let mut events = manager.sessions.lock().unwrap()["session"]
            .events
            .subscribe();
        manager.schedule_repair("session");
        manager.schedule_repair("session");
        tokio::time::timeout(
            Duration::from_secs(10),
            events.wait_for(|event| event["session"]["progressSync"]["state"] == "partial"),
        )
        .await
        .unwrap()
        .unwrap();
        let result = manager.view("session", &owner).unwrap();
        assert_eq!(result["cursor"], 3, "one recovering and one partial commit");
        assert_eq!(result["progressSync"]["state"], "partial");
        assert_eq!(result["items"][0]["text"], "part");
        assert_eq!(result["status"], "completed");
        assert!(manager.harnesses.lock().await.is_empty());
        let reloaded = AgentManager::open(manager.file.clone(), 0);
        assert_eq!(reloaded.view("session", &owner).unwrap(), result);
    }

    #[tokio::test]
    async fn historic_interruption_uses_one_read_and_never_replays_or_infers_test_failure() {
        let mut data = row();
        data["status"] = json!("interrupted");
        data["error"] = json!("Native CLI event limit exceeded; inspect state before retrying");
        let (manager, tmp) = open(data);
        let owner = "a".repeat(64);
        let (reader, _file) = harness::fixture(r#"
const calls = [];
const send = x => process.stdout.write(JSON.stringify(x)+'\n');
require('node:readline').createInterface({input:process.stdin}).on('line',s=>{
    const {id,method,params}=JSON.parse(s);
    if (method==='initialize') return send({id,result:{userAgent:'fixture'}});
    if (method==='initialized') return;
    if (method==='fixture/log') return send({id,result:{calls}});
    calls.push({method,params});
    setTimeout(()=>send({id,result:{thread:{id:'thread',turns:[{
        id:'turn',status:'interrupted',items:[
            {id:'cmd',type:'commandExecution',status:'failed',exitCode:-1,aggregatedOutput:'7 tests'}
        ]
    }]}}}),60);
});
"#, Protocol::Codex).await;
        let cwd = tmp.0.join("agent-workspaces/model-discovery");
        std::fs::create_dir_all(&cwd).unwrap();
        let cwd = canonical_root(&cwd.to_string_lossy()).unwrap();
        manager.harnesses.lock().await.insert(
            format!("metadata\0codex\0{}", cwd.display()),
            reader.clone(),
        );
        assert!(manager
            .sync_progress("session", &"b".repeat(64))
            .await
            .is_err());
        let (first, second) = tokio::join!(
            manager.sync_progress("session", &owner),
            manager.sync_progress("session", &owner),
        );
        let result = first.unwrap();
        assert_eq!(result, second.unwrap());
        assert_eq!(result["status"], "interrupted");
        assert_eq!(result["items"][1]["status"], "unknown");
        assert_eq!(result["items"][1]["aggregatedOutput"], "7 tests");
        assert_eq!(result["lastSubmission"]["requestId"], "req");
        assert_eq!(result["lastSubmission"]["state"], "accepted");
        let log = reader
            .call("fixture/log", json!({}), Duration::from_secs(3))
            .await
            .unwrap();
        assert_eq!(
            log["calls"],
            json!([{"method":"thread/read","params":{"threadId":"thread","includeTurns":true}}])
        );
        let (refreshed, ()) = tokio::join!(
            biased;
            manager.sync_progress("session", &owner),
            async {
                manager.edit("session", |s| {
                    s.data["items"][1]["aggregatedOutput"] = json!("newer");
                    Ok(())
                }).unwrap();
            }
        );
        let refreshed = refreshed.unwrap();
        assert_eq!(refreshed["items"][1]["aggregatedOutput"], "newer");
        assert_eq!(refreshed["progressSync"]["state"], "partial");
        reader.shutdown().await;
    }
}

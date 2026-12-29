//! Synthetic native packets only. Exercise the production grant, SQLite and
//! operation paths without opening WeChat, reading a real chat or clicking Send.
use super::*;
use std::sync::Arc;

fn row(key: &str, name: &str, unread: u32) -> Value {
    json!({"name":name,"key":key,"preview":"最近消息","time":"10:30","pinned":false,"unread":unread,"mentioned":unread>0})
}
fn bubbles(texts: &[&str]) -> Value {
    json!({"verified":true,"recipient":"测试群","isGroup":true,
        "messages":texts.iter().map(|t|json!({"direction":"incoming","text":t})).collect::<Vec<_>>(),
        "history":{"version":2,"reason":"start","maxMessages":100}})
}
fn auth(account: &str) -> Value {
    json!({"hwnd":"123","pid":45,"started":"678","sendMode":"session","chatReadVersion":1,"history":true,
        "ocrInboxVersion":1,"ocrAccount":account,"ocrAvatar":"fixture"})
}

struct Fixture {
    path: PathBuf,
    packets: Arc<Mutex<Vec<Value>>>,
    replies: Arc<Mutex<std::collections::VecDeque<Value>>>,
}
impl Fixture {
    fn new() -> Self {
        Self {
            path: std::env::temp_dir().join(format!("ocr-test-{}", token())),
            packets: Default::default(),
            replies: Default::default(),
        }
    }
    fn service(&self) -> PersonaWechat {
        let mut svc = PersonaWechat::new(&self.path);
        svc.available = || true;
        let calls = self.packets.clone();
        let queue = self.replies.clone();
        svc.native = Box::new(move |packet| {
            calls.lock().unwrap().push(packet);
            let v = queue
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected native action");
            Box::pin(async move { Ok(v) })
        });
        svc
    }
    fn reply(&self, v: Value) {
        self.replies.lock().unwrap().push_back(v);
    }
    async fn connect(&self) -> (PersonaWechat, Value) {
        let svc = self.service();
        self.reply(auth("wx_test"));
        let view=call(&svc,json!({"action":"connect-windows","windowsOcrInboxVersion":1,"sendGrantVersion":1,"window":{"pid":999}})).await;
        assert_eq!(view["windowsOcrInboxGranted"], true);
        assert!(self.packets.lock().unwrap()[0]["window"].is_null());
        self.reply(
            json!({"rows":[row("key","测试群",0),row("second","测试好友",0)],"complete":true}),
        );
        let view = call(
            &svc,
            json!({"action":"directory-sync","directoryId":view["directoryId"]}),
        )
        .await;
        let fields = json!({"directoryId":view["directoryId"],"recipient":"测试群","rowKey":"key","action":"directory-read"});
        (svc, fields)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.path.join(FILE));
        let _ = std::fs::remove_dir(&self.path);
    }
}
async fn call(svc: &PersonaWechat, input: Value) -> Value {
    svc.request("owner", "persona", &input, || true)
        .await
        .unwrap()
}
fn unified() -> Value {
    json!({"action":"connect-windows","windowsUnifiedConnectVersion":1,"sendGrantVersion":1,
        "chatReadVersion":1,"historyVersion":2,"directoryVersion":1,"windowsTargetDraftVersion":1,"imagePreviewVersion":1})
}
fn picked() -> Value {
    json!({"hwnd":"123","pid":45,"started":"678","sendMode":"confirm","chatReadVersion":1,
        "history":true,"imagePreview":true,"targetDraftVersion":1,"ocrFallback":true})
}
fn no_list() -> Value {
    json!({"status":"未能读取会话列表","uiaUnavailable":true})
}

#[tokio::test]
async fn unified_uses_one_selector_and_retries_native_on_ocr_reconnect() {
    let f = Fixture::new();
    let (svc, _) = f.connect().await;
    f.reply(picked());
    f.reply(json!({"status":"已连接","rows":[]}));
    let view = call(&svc, unified()).await;
    assert_eq!(view["windowsReadMethod"], "uia");
    assert_eq!(view["windowsOcrFallbackAllowed"], true);
    assert_eq!(view["windowsSendMode"], "confirm");
    assert_eq!(view["windowsHistoryGranted"], true);
    assert!(view["windowsOcrInboxGranted"].is_null());
    assert!(Inbox::load(&f.path).is_none());
    let packets = f.packets.lock().unwrap();
    let end = &packets[packets.len()-2..];
    assert_eq!(end[0]["offerUnified"], true);
    assert_eq!(end[0]["offerOcrFallback"], true);
    assert_eq!(end[0]["action"], "select");
    assert_eq!(end[1]["action"], "read");
}

#[tokio::test]
async fn unified_misses_list_after_recovery_preserves_unchecked_send_and_window() {
    let f = Fixture::new();
    let svc = f.service();
    f.reply(picked());
    f.reply(json!({"status":"已连接","rows":[]}));
    call(&svc, unified()).await;
    f.reply(no_list());
    f.reply(auth("wx_test"));
    let view = call(&svc, json!({"action":"check-windows","directoryVersion":1})).await;
    assert_eq!(view["windowsReadMethod"], "ocr");
    assert_eq!(view["windowsSendMode"], "confirm");
    assert_eq!(view["windowsOcrInboxGranted"], true);
    let packets = f.packets.lock().unwrap();
    assert_eq!(packets.len(),4);
    assert_eq!(packets[3]["action"], "ocr-fallback");
    assert_eq!(packets[3]["window"]["hwnd"], "123");
}

#[tokio::test]
async fn unified_directory_recovers_without_replaying_the_old_recipient() {
    let f = Fixture::new();
    let svc = f.service();
    f.reply(picked());
    f.reply(json!({"status":"已连接","rows":[]}));
    let view = call(&svc, unified()).await;
    f.reply(json!({"uiaUnavailable":true}));
    f.reply(auth("wx_test"));
    let switched = call(&svc, json!({"action":"directory-sync","confirmed":true,
        "windowsUnifiedConnectVersion":1,"directoryId":view["directoryId"]})).await;
    assert_eq!(switched["windowsReadMethodChanged"],true);
    assert_eq!(switched["windowsReadMethod"],"ocr");
    assert_ne!(view["directoryId"],switched["directoryId"]);
    assert_eq!(f.packets.lock().unwrap().len(),4);
    assert!(svc.request("owner","persona",&json!({"action":"directory-read",
        "directoryId":view["directoryId"],"recipient":"测试群","rowKey":"old"}),||true).await.is_err());
    assert_eq!(f.packets.lock().unwrap().len(),4);
}

#[tokio::test]
async fn unified_never_escalates_missing_consent_expiry_or_a_different_window() {
    for key in ["ocrFallback","history","chatReadVersion","expired","unclassified"] {
        let f = Fixture::new();
        let svc = f.service();
        let mut grant = picked();
        let mut result = no_list();
        match key {
            "expired" => result["expired"] = json!(true),
            "unclassified" => result["uiaUnavailable"] = json!(false),
            _ => { grant.as_object_mut().unwrap().remove(key); }
        }
        f.reply(grant);
        f.reply(result);
        let mut request = unified();
        request["ocrFallback"] = json!(true);
        let view = call(&svc,request).await;
        assert!(view["windowsOcrInboxGranted"].is_null());
        assert_eq!(f.packets.lock().unwrap().len(),2);
    }
    let f = Fixture::new();
    let svc = f.service();
    f.reply(picked());
    f.reply(no_list());
    let mut different = auth("wx_test");
    different["pid"] = json!(99);
    f.reply(different);
    assert!(svc.request("owner","persona",&unified(),||true).await.is_err());
    assert!(Inbox::load(&f.path).is_none());
}

fn clear(svc: &PersonaWechat) -> Value {
    let view = svc.view("owner", "persona");
    json!({"action":"clear-wechat-cache","scope":"conversation","confirmed":true,"rowIndex":0,
        "recipient":"测试群","rowKey":"key","wechatCacheVersion":1,"wechatCacheRevision":view["wechatCacheRevision"],"draftSession":view["draftSession"]})
}

#[tokio::test]
async fn reconnect_compares_only_the_local_grant_and_reports_verified_screen_count() {
    let f = Fixture::new();
    let (svc, fields) = f.connect().await;
    let mut sample = bubbles(&["测试"]);
    sample["history"]["screens"] = json!(7);
    sample["history"]["restored"] = json!(false);
    f.reply(sample);
    let page = call(&svc, fields).await;
    let notice = page["notice"].as_str().unwrap();
    assert!(notice.contains("7 屏") && notice.contains("未能确认已回到最新消息"));
    f.reply(auth("wx_test"));
    let view = call(
        &svc,
        json!({"action":"connect-windows","windowsOcrInboxVersion":1,
            "inboxOwner":"client","savedInboxScope":"client"}),
    )
    .await;
    let packets = f.packets.lock().unwrap();
    let select = packets.last().unwrap();
    assert_eq!(select["inboxOwner"], "owner");
    assert_eq!(select["savedInboxScope"], hash(&["owner", "persona", "wx_test"]));
    assert!(view.get("savedInboxScope").is_none());
}

#[tokio::test]
async fn restore_never_leaks_a_previous_account_or_its_permission() {
    let f = Fixture::new();
    let (svc, fields) = f.connect().await;
    f.reply(bubbles(&["保密测试"]));
    call(&svc, fields.clone()).await;
    assert!(svc.view("different", "persona")["directoryRows"].is_null());
    assert!(svc
        .request("different", "persona", &fields, || true)
        .await
        .is_err());
    drop(svc);
    let svc = f.service();
    let view = svc.view("owner", "persona");
    assert_eq!(view["ocrAccountPending"], true);
    assert!(view["directoryRows"].is_null());
    f.reply(json!({"window":auth("wx_other")}));
    svc.poll_inbox("owner", "persona").await;
    assert!(svc.inbox_target().is_none());
    assert!(svc.view("owner", "persona")["directoryRows"].is_null());
    f.reply(auth("wx_other"));
    let new = call(
        &svc,
        json!({"action":"connect-windows","windowsOcrInboxVersion":1,"sendGrantVersion":1}),
    )
    .await;
    assert_eq!(new["directoryRows"], json!([]));
    assert!(svc
        .request("owner", "persona", &fields, || true)
        .await
        .is_err());
    call(&svc, json!({"action":"unbind"})).await;
    drop(svc);
    assert!(f.service().inbox_target().is_none());
}

#[tokio::test]
async fn clear_survives_restart_and_preserves_new_identical_bubbles_until_explicit_restore() {
    let f = Fixture::new();
    let (svc, mut fields) = f.connect().await;
    f.reply(bubbles(&["旧一", "旧二"]));
    call(&svc, fields.clone()).await;
    call(&svc, clear(&svc)).await;
    drop(svc);
    let svc = f.service();
    f.reply(json!({"window":auth("wx_test")}));
    svc.poll_inbox("owner", "persona").await;
    let view = svc.view("owner", "persona");
    fields["directoryId"] = view["directoryId"].clone();
    assert_eq!(view["directoryRows"][0]["preview"], "");
    f.reply(bubbles(&["旧一", "旧二", "收到", "收到"]));
    let page = call(&svc, fields.clone()).await;
    assert_eq!(page["messages"].as_array().unwrap().len(), 2);
    assert_ne!(page["messages"][0]["seq"], page["messages"][1]["seq"]);
    f.reply(bubbles(&["完全不同的旧消息"]));
    assert!(svc
        .request("owner", "persona", &fields, || true)
        .await
        .is_err());
    fields["cachedOnly"] = json!(true);
    assert_eq!(
        call(&svc, fields.clone()).await["messages"],
        page["messages"]
    );
    fields["cachedOnly"] = json!(false);
    fields["restoreHistory"] = json!(true);
    f.reply(bubbles(&["旧一", "旧二", "收到", "收到"]));
    assert_eq!(
        call(&svc, fields).await["messages"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert_eq!(svc.view("owner", "persona")["wechatUnread"], 2);
}

#[tokio::test]
async fn background_captures_native_badge_before_read_and_only_panel_acknowledges() {
    let f = Fixture::new();
    let (svc, mut fields) = f.connect().await;
    f.reply(bubbles(&["之前"]));
    call(&svc, fields.clone()).await;
    f.reply(json!({"rows":[row("key","测试群",5)]}));
    f.reply(bubbles(&["之前", "一", "@我", "三", "重复", "重复"]));
    assert!(svc.poll_inbox("owner", "persona").await);
    let view = svc.view("owner", "persona");
    assert_eq!(view["wechatUnread"], 5);
    assert_eq!(view["directoryRows"][0]["mentioned"], true);
    f.reply(json!({"rows":[row("key","测试群",0)]}));
    svc.poll_inbox("owner", "persona").await;
    f.reply(bubbles(&["之前", "一", "@我", "三", "重复", "重复"]));
    let page = call(&svc, fields.clone()).await;
    assert_eq!(svc.view("owner", "persona")["wechatUnread"], 5);
    fields["action"] = json!("directory-mark-read");
    fields["lastSeq"] = page["lastSeq"].clone();
    assert_eq!(call(&svc, fields).await["unread"], 0);
    let view = svc.view("owner", "persona");
    assert_eq!(view["directoryRows"][0]["mentioned"], false);
    assert_eq!(view["wechatUnread"], 0);
}

#[tokio::test]
async fn late_read_cannot_undo_clear() {
    let f = Fixture::new();
    let (mut svc, fields) = f.connect().await;
    f.reply(bubbles(&["旧记录"]));
    call(&svc, fields.clone()).await;
    let gate = Arc::new(tokio::sync::Notify::new());
    let waiter = gate.clone();
    svc.native = Box::new(move |_| {
        let waiter = waiter.clone();
        Box::pin(async move {
            waiter.notified().await;
            Ok(bubbles(&["旧记录", "读取中"]))
        })
    });
    let svc = Arc::new(svc);
    let other = svc.clone();
    let handle =
        tokio::spawn(async move { other.request("owner", "persona", &fields, || true).await });
    while svc.lock().pending.is_none() {
        tokio::task::yield_now().await;
    }
    call(&svc, clear(&svc)).await;
    gate.notify_one();
    assert!(handle.await.unwrap().is_err());
    assert_eq!(
        svc.view("owner", "persona")["directoryRows"][0]["preview"],
        ""
    );
}

#[tokio::test]
async fn unknown_send_is_reserved_once_even_across_restart_and_revocation() {
    let f = Fixture::new();
    let (svc, mut input) = f.connect().await;
    input["action"] = json!("directory-send");
    input["text"] = json!("确认");
    input["requestId"] = json!(token());
    f.reply(json!({"state":"unknown"}));
    assert_eq!(call(&svc, input.clone()).await["state"], "unknown");
    drop(svc);
    let svc = f.service();
    f.reply(json!({"window":auth("wx_test")}));
    svc.poll_inbox("owner", "persona").await;
    input["directoryId"] = svc.view("owner", "persona")["directoryId"].clone();
    assert_eq!(call(&svc, input.clone()).await["outcome"], "unknown");
    assert_eq!(
        f.packets
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p["action"] == "send")
            .count(),
        1
    );
    input["text"] = json!("不一样");
    assert!(svc
        .request("owner", "persona", &input, || true)
        .await
        .is_err());
    call(&svc, json!({"action":"revoke-windows-send"})).await;
    assert!(svc
        .request("owner", "persona", &input, || true)
        .await
        .is_err());
    drop(svc);
    let svc = f.service();
    assert!(!svc.lock().inbox.as_ref().unwrap().grant.send);
}

#[tokio::test]
async fn ai_requires_exact_search_and_checks_the_final_receipt() {
    let f = Fixture::new();
    let (svc, _) = f.connect().await;
    f.reply(json!({"rows":[row("one","测试群",0),row("two","测试群",0)]}));
    assert!(svc
        .send("owner", "persona", "测试群", "确认", true)
        .await
        .is_err());
    f.reply(json!({"rows":[row("one","测试群",0)]}));
    f.reply(json!({"state":"verified","verified":true,"recipient":"测试群","text":"确认"}));
    assert!(svc
        .send("owner", "persona", "测试群", "确认", true)
        .await
        .is_ok());
    assert_eq!(
        svc.recent_recipient("owner", "persona").as_deref(),
        Some("测试群")
    );
    let calls = f.packets.lock().unwrap();
    assert_eq!(calls.iter().filter(|p| p["action"] == "send").count(), 1);
    assert_eq!(calls.last().unwrap()["rowKey"], "one");
}

#[tokio::test]
async fn caps_per_chat_and_keeps_unread_separate_from_retention() {
    let f = Fixture::new();
    let (svc, mut fields) = f.connect().await;
    let texts: Vec<_> = (1..=101).map(|n| n.to_string()).collect();
    let refs: Vec<_> = texts.iter().map(String::as_str).collect();
    f.reply(bubbles(&refs[..100]));
    call(&svc, fields.clone()).await;
    f.reply(bubbles(&refs[1..]));
    let page = call(&svc, fields.clone()).await;
    assert_eq!(page["messages"][0]["text"], "2");
    assert_eq!(page["messages"][99]["text"], "101");
    assert_eq!(svc.view("owner", "persona")["wechatUnread"], 1);
    fields["cachedOnly"] = json!(true);
    for n in [0, 101] {
        fields["limit"] = json!(n);
        assert!(svc
            .request("owner", "persona", &fields, || true)
            .await
            .is_err());
    }
    fields["limit"] = json!(1);
    assert_eq!(
        call(&svc, fields.clone()).await["messages"][0]["text"],
        "101"
    );
    fields["rowKey"] = json!("second");
    fields["recipient"] = json!("测试好友");
    assert_eq!(call(&svc, fields).await["messages"], json!([]));
}

#[tokio::test]
async fn ai_honors_counts_and_never_clears_panel_reminders() {
    let f = Fixture::new();
    let (svc, _) = f.connect().await;
    let name = "测试群";
    assert!(svc
        .read_for_turn("owner", "persona", name, "最近101条")
        .await
        .is_err());
    for (request, n, history) in [("请读最近 2 条", 2, true), ("当前可见消息", 100, false)]
    {
        f.reply(json!({"rows":[row("key",name,0)]}));
        f.reply(bubbles(&["一", "二"]));
        let response = svc
            .read_for_turn("owner", "persona", name, request)
            .await
            .unwrap();
        assert!(response.ends_with("对方：二"));
        let calls = f.packets.lock().unwrap();
        let last = calls.last().unwrap();
        assert_eq!(last["includeHistory"], history);
        assert_eq!(last["limit"], n);
        assert_eq!(last["searchResult"], true);
    }
}

#[tokio::test]
async fn changing_avatar_requires_manual_reverification_even_when_account_text_matches() {
    let f = Fixture::new();
    let (svc, _) = f.connect().await;
    drop(svc);
    let svc = f.service();
    let mut window = auth("wx_test");
    window["ocrAvatar"] = json!("new");
    f.reply(json!({"window":window}));
    svc.poll_inbox("owner", "persona").await;
    assert!(svc.inbox_target().is_none());
    assert!(svc.view("owner", "persona")["directoryRows"].is_null());
}

#[tokio::test]
async fn clear_before_first_read_uses_the_preview_as_a_one_way_boundary() {
    let f = Fixture::new();
    let (svc, fields) = f.connect().await;
    call(&svc, clear(&svc)).await;
    f.reply(bubbles(&["一", "最近消息", "最近消息"]));
    assert!(svc
        .request("owner", "persona", &fields, || true)
        .await
        .is_err());
    f.reply(bubbles(&["一", "最近消息", "新消息"]));
    let page = call(&svc, fields).await;
    assert_eq!(page["messages"].as_array().unwrap().len(), 1);
    assert_eq!(page["messages"][0]["text"], "新消息");
}

#[tokio::test]
async fn sending_appends_only_a_verified_bubble_and_never_marks_read() {
    let f = Fixture::new();
    let (svc, mut fields) = f.connect().await;
    f.reply(bubbles(&["一"]));
    call(&svc, fields.clone()).await;
    f.reply(bubbles(&["一", "二"]));
    call(&svc, fields.clone()).await;
    let mut input = fields.clone();
    input["action"] = json!("directory-send");
    input["text"] = json!("收到");
    input["requestId"] = json!(token());
    f.reply(json!({"state":"not_sent","message":"已有草稿"}));
    assert_eq!(call(&svc, input.clone()).await["outcome"], "not_sent");
    input["requestId"] = json!(token());
    f.reply(json!({"state":"verified","verified":true,"recipient":"测试群","text":"收到"}));
    assert_eq!(call(&svc, input).await["state"], "sent");
    fields["cachedOnly"] = json!(true);
    let page = call(&svc, fields).await;
    assert_eq!(page["messages"].as_array().unwrap().len(), 3);
    assert_eq!(page["messages"][2]["direction"], "outgoing");
    assert_eq!(svc.view("owner", "persona")["wechatUnread"], 1);
}

#[tokio::test]
async fn manual_read_precedes_a_background_follow_up_after_poll() {
    let f = Fixture::new();
    let (svc, fields) = f.connect().await;
    let gate = svc.inbox_gate.write().await;
    let mut manual = Box::pin(call(&svc, fields.clone()));
    assert!(tokio::time::timeout(std::time::Duration::from_millis(20), &mut manual)
        .await
        .is_err());
    drop(gate);
    let background = svc.dispatch_inbox("owner", "persona", &fields, true, || true).await.unwrap();
    assert_eq!(background["deferred"], true);
    f.reply(bubbles(&["手动读取"]));
    assert_eq!(manual.await["messages"][0]["text"], "手动读取");
}

#[tokio::test]
async fn rejected_wheel_does_not_replace_cache_or_resurrect_cleared_messages() {
    let f = Fixture::new();
    let (svc, fields) = f.connect().await;
    f.reply(bubbles(&["已核实"]));
    call(&svc, fields.clone()).await;
    let mut visible = bubbles(&["可见快照"]);
    visible["visibleOnly"] = json!(true);
    f.reply(visible.clone());
    let snapshot = call(&svc, fields.clone()).await;
    assert_eq!(snapshot["visibleOnly"], true);
    let mut cached = fields.clone();
    cached["cachedOnly"] = json!(true);
    assert_eq!(call(&svc, cached).await["messages"][0]["text"], "已核实");
    call(&svc, clear(&svc)).await;
    f.reply(visible);
    assert!(svc.request("owner", "persona", &fields, || true).await.is_err());
}

#[test]
fn full_directory_retires_only_abandoned_uncertain_previews() {
    let mut roster = Roster::default();
    let raw = json!({"rows":[row("ghost","旧预览",0),row("saved","已保存",0),
        row("unread","未读",1),row("clear","已清空",0),row("known","可信",0)]});
    roster.observe(&raw, false).unwrap();
    for r in &mut roster.rows[..4] {
        r.ambiguous = true;
    }
    roster.rows[1].last_seq = 101;
    roster.rows[3].history_cleared = true;
    let mut round = json!({"rows":[row("new","新预览",0)],"restored":true,"complete":false});
    roster.observe(&round, false).unwrap();
    assert_eq!(roster.rows.len(), 6);
    round["complete"] = json!(true);
    roster.observe(&round, false).unwrap();
    let keys: Vec<_> = roster.rows.iter().map(|r| r.key.as_str()).collect();
    assert_eq!(keys, ["new", "saved", "unread", "clear", "known"]);
}

#[test]
fn legacy_date_suffix_migration_keeps_unread_saved_and_unrelated_rows() {
    let mut roster = Roster::default();
    let raw = json!({"rows":[row("old","助手 昨天",0),row("saved","助手 昨天05:57",0),
        row("unread","助手 昨天",1),row("unrelated","助手 昨天",0)]});
    roster.observe(&raw, false).unwrap();
    roster.rows[1].last_seq = 110;
    let mut current = row("correct", "助手", 0);
    current["legacyDateKeys"] = json!(["old", "saved", "unread"]);
    roster.observe(&json!({"rows":[current]}), false).unwrap();
    let keys: Vec<_> = roster.rows.iter().map(|r| r.key.as_str()).collect();
    assert_eq!(keys, ["correct", "saved", "unread", "unrelated"]);
}

#[tokio::test]
async fn partial_directory_retries_full_sweep_and_only_then_switches_to_incremental() {
    let f = Fixture::new();
    let (svc, fields) = f.connect().await;
    f.reply(json!({"rows":[row("key","测试群",0)],"complete":false,"notice":"已打断"}));
    call(&svc, json!({"action":"directory-sync","directoryId":fields["directoryId"]})).await;
    let rows: Vec<_> = (0..23).map(|i| row(&format!("k{i}"), &format!("测试{i}"), 0)).collect();
    for n in 1..=10 {
        match n {
            5 => f.reply(json!({"rows":rows,"complete":true})),
            10 => f.reply(json!({"rows":[rows[0]], "incremental":true})),
            _ => f.reply(json!({"rows":[row("key","测试群",0)],"windowStamp":"same"})),
        }
        svc.poll_inbox("owner", "persona").await;
        if n % 5 == 0 {
            let packets = f.packets.lock().unwrap();
            let packet = packets.last().unwrap();
            assert_eq!(packet["action"], "directory");
            assert_eq!(packet["incremental"], n == 10);
        }
    }
    let view = svc.view("owner", "persona");
    assert_eq!(view["directoryComplete"], true);
    assert_eq!(view["directoryRows"].as_array().unwrap().len(), 25);
}

#[tokio::test]
async fn minimized_probe_preserves_previous_list_and_does_not_claim_a_sync() {
    let f = Fixture::new();
    let (svc, _) = f.connect().await;
    let before = svc.view("owner", "persona");
    f.reply(json!({"deferred":true,"notice":"等待窗口"}));
    svc.poll_inbox("owner", "persona").await;
    let after = svc.view("owner", "persona");
    assert_eq!(after["ocrLastSync"], before["ocrLastSync"]);
    assert_eq!(after["directoryRows"], before["directoryRows"]);
    assert_eq!(after["ocrSyncNotice"], "等待窗口");
}

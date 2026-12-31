use super::*;

const STICKER_GIF: &str = "data:image/gif;base64,R0lGODlhAQABAIAAAP8AAAAA/yH/C05FVFNDQVBFMi4wAwEAAAAh+QQEDAAAACwAAAAAAQABAAACAkQBACH5BAQMAAAALAAAAAABAAEAAAICTAEAOw==";

fn native_connect() -> Value {
    json!({"action":"connect-windows","directoryVersion":1,"chatReadVersion":1,
        "historyVersion":2,"imagePreviewVersion":1,"windowsUnifiedConnectVersion":1,"windowsLocalHistoryVersion":1})
}
fn user_action(view: &Value, action: &str) -> Value {
    json!({"action":action,"directoryId":view["directoryId"],"windowsLocalHistoryVersion":1,
        "localHistoryId":view["localHistory"]["id"],"recipient":"会话1","rowKey":"key1","historyVersion":2})
}
fn roster(count: usize, complete: bool) -> Value {
    let mut rows: Vec<_> = (1..=count)
        .map(|n| {
            json!({"name":format!("会话{n}"),"key":format!("key{n}"),"pinned":false,
        "time":"10:01","preview":"上次同步"})
        })
        .collect();
    rows[0]["avatarPreview"] = json!("data:image/png;base64,iVBORw0KGgoAQ==");
    json!({"status":"已连接","complete":complete,"restored":true,"rows":rows})
}
fn bubbles(start: usize, count: usize, reason: &str) -> Value {
    let messages:Vec<_>=(start..start+count).map(|n|json!({"text":format!("消息{n}"),"direction":"incoming","time":"10:02","imageKey":"never-cache"})).collect();
    json!({"verified":true,"recipient":"会话1","truncated":reason!="start","messages":messages,
        "history":{"version":2,"maxMessages":100,"visibleCount":3,"reason":reason,"restored":true}})
}
fn selected(f: &Fixture) {
    let mut m = f.mock.lock().unwrap();
    m.selection["chatReadVersion"] = json!(1);
    m.selection["history"] = json!(true);
    m.selection["imagePreview"] = json!(true);
    m.selection["localHistoryAccount"] = json!("synthetic_account");
    m.snapshot = roster(2, false);
}
async fn synced(f: &Fixture) -> Value {
    selected(f);
    let initial = f.action(native_connect()).await.unwrap();
    assert!(initial["localHistory"]["id"].is_string());
    assert_eq!(initial["localHistory"]["hasDirectory"], false);
    assert!(!initial.to_string().contains("synthetic_account"));
    assert_eq!(f.mock.lock().unwrap().calls[0]["offerLocalHistory"], true);
    assert!(f.mock.lock().unwrap().calls[0]["savedInboxScope"].is_null());
    assert!(f.mock.lock().unwrap().calls[1]["window"]["localHistoryAccount"].is_null());
    f.mock.lock().unwrap().snapshot = roster(65, true);
    let mut scan = user_action(&initial, "directory-sync");
    scan["confirmed"] = json!(true);
    scan["windowsAutoMediaVersion"] = json!(1);
    let view = f.action(scan).await.unwrap();
    assert_eq!(view["localHistory"]["rows"].as_array().unwrap().len(), 65);
    assert_eq!(view["localHistory"]["complete"], true);
    view
}
fn restart(f: &Fixture) -> Fixture {
    let mut next = Fixture::new();
    Arc::get_mut(&mut next.service).unwrap().legacy = f.service.legacy.clone();
    next
}

#[tokio::test]
async fn history_preview_is_bound_to_one_active_read_and_never_saved_as_history() {
    let f = Fixture::new();
    let view = synced(&f).await;
    assert_eq!(view["windowsHistoryPreviewVersion"], 1);
    let mut read = user_action(&view, "directory-read");
    read["windowsHistoryPreviewVersion"] = json!(1);
    read["historyPreviewId"] = json!(uuid::Uuid::new_v4().to_string());
    let mut probe = read.clone();
    probe["action"] = json!("directory-history-preview");
    assert_eq!(f.action(probe.clone()).await.unwrap()["pending"], true);
    f.mock.lock().unwrap().receipt = Some(bubbles(1, 100, "limit"));
    let (entered, release) = f.gate("read-chat");
    let check = async {
        entered.await.unwrap();
        assert_eq!(
            f.mock.lock().unwrap().calls.last().unwrap()["includeHistoryPreview"],
            true
        );
        let page = f.action(probe.clone()).await.unwrap();
        assert_eq!(page["messages"][0]["text"], "消息100");
        let mut stale = probe.clone();
        stale["historyPreviewId"] = json!("stale");
        assert!(f.action(stale).await.unwrap()["messages"].is_null());
        let mut other = probe.clone();
        other["rowKey"] = json!("key2");
        other["recipient"] = json!("会话2");
        assert!(f.action(other).await.unwrap()["messages"].is_null());
        assert!(f
            .service
            .history_preview("other", "persona", &probe)
            .is_err());
        assert_eq!(
            f.service.view("owner", "persona")["localHistory"]["rows"][0]["localState"],
            "missing"
        );
        release.send(()).unwrap();
    };
    let (result, ()) = tokio::join!(f.action(read), check);
    assert_eq!(result.unwrap()["messages"].as_array().unwrap().len(), 100);
    assert!(f.action(probe).await.unwrap()["messages"].is_null());
}

#[tokio::test]
async fn busy_preflight_connects_only_a_readable_window_without_offline_access() {
    let f = Fixture::new();
    selected(&f);
    {
        let mut m = f.mock.lock().unwrap();
        m.selection["localHistoryAccount"] = Value::Null;
        m.selection["localHistoryDeferred"] = json!(true);
        m.selection["ocrFallback"] = json!(true);
        m.snapshot["rows"][1]["avatarPreview"] = json!("https://invalid.example/avatar");
    }
    let view = f.action(native_connect()).await.unwrap();
    assert_eq!(view["status"], "已连接");
    assert_eq!(view["directoryRows"].as_array().unwrap().len(), 2);
    assert_eq!(
        view["directoryRows"][0]["avatarPreview"],
        roster(2, false)["rows"][0]["avatarPreview"]
    );
    assert!(view["directoryRows"][1]["avatarPreview"].is_null());
    assert!(view["rows"][0]["avatarPreview"].is_null());
    assert_eq!(view["directoryComplete"], false);
    assert!(view["localHistory"].is_null());
    assert!(view["localHistoryNotice"]
        .as_str()
        .unwrap()
        .contains("未开启离线查看"));
    assert!(restart(&f).service.view("owner", "persona")["localHistory"].is_null());
    {
        let mut m = f.mock.lock().unwrap();
        assert_eq!(m.calls[0]["allowVisibleOnly"], true);
        assert_eq!(m.calls[1]["visibleOnly"], true);
        assert_eq!(m.calls[1]["includeDirectoryAvatars"], true);
        assert_eq!(m.calls.len(), 2);
        assert!(m.calls[1]["window"]["localHistoryDeferred"].is_null());
        m.snapshot = json!({"status":"未能读取会话列表","uiaUnavailable":true});
    }
    assert!(f.action(native_connect()).await.is_err());
    assert_eq!(f.mock.lock().unwrap().calls.len(), 4); // no automatic OCR
    assert_eq!(
        f.service.view("owner", "persona")["directoryId"],
        view["directoryId"]
    );
}

#[tokio::test]
async fn visible_connection_needs_both_image_support_and_native_consent_for_avatars() {
    for (offered, granted) in [(true, false), (false, true)] {
        let f = Fixture::new();
        selected(&f);
        {
            let mut m = f.mock.lock().unwrap();
            m.selection["localHistoryAccount"] = Value::Null;
            m.selection["localHistoryDeferred"] = json!(true);
            m.selection["imagePreview"] = json!(granted);
        }
        let mut request = native_connect();
        if !offered {
            request["imagePreviewVersion"] = Value::Null;
        }
        request["includeDirectoryAvatars"] = json!(true);
        let view = f.action(request).await.unwrap();
        assert_eq!(view["status"], "已连接");
        assert!(f.mock.lock().unwrap().calls[1]["includeDirectoryAvatars"].is_null());
        assert!(view["directoryRows"][0]["avatarPreview"].is_null());
        assert!(view["rows"][0]["avatarPreview"].is_null());
    }
}

#[tokio::test]
async fn busy_preflight_cannot_replace_saved_history_or_be_requested_by_the_browser() {
    let f = Fixture::new();
    selected(&f);
    let mut request = native_connect();
    request["localHistoryDeferred"] = json!(true);
    let view = f.action(request).await.unwrap();
    assert!(view["localHistory"]["id"].is_string());
    {
        let mut m = f.mock.lock().unwrap();
        assert!(m.calls[1]["visibleOnly"].is_null());
        m.selection["localHistoryAccount"] = Value::Null;
        m.selection["localHistoryDeferred"] = json!(true);
    }
    assert!(f.action(native_connect()).await.is_err());
    assert!(f.mock.lock().unwrap().calls[2]["allowVisibleOnly"].is_null());
    assert_eq!(
        f.service.view("owner", "persona")["localHistory"]["id"],
        view["localHistory"]["id"]
    );
}

#[tokio::test]
async fn active_chat_refresh_appends_once_without_scrolling_or_replacing_the_snapshot() {
    let f = Fixture::new();
    let view = synced(&f).await;
    assert_eq!(view["windowsChatRefreshVersion"], 1);
    f.mock.lock().unwrap().receipt = Some(bubbles(1, 100, "limit"));
    let saved = f
        .action(user_action(&view, "directory-read"))
        .await
        .unwrap();
    let mut poll = user_action(&view, "directory-refresh");
    poll["localSavedAt"] = saved["localSavedAt"].clone();
    let count = f.mock.lock().unwrap().calls.len();
    assert!(f.action(poll.clone()).await.is_err());
    poll["windowsChatRefreshVersion"] = json!(1);
    poll["rowKey"] = json!("key2");
    assert!(f.action(poll.clone()).await.is_err());
    assert_eq!(f.mock.lock().unwrap().calls.len(), count);
    poll["rowKey"] = json!("key1");
    let mut screen = json!({"recipient":"会话1","verified":true,"messages":[
        {"text":"消息100","direction":"incoming"},
        {"text":"自己从微信发送","direction":"outgoing","time":"10:08"},
        {"text":"对方新消息","direction":"incoming"}]});
    f.mock.lock().unwrap().receipt = Some(screen.clone());
    let delta = f.action(poll.clone()).await.unwrap();
    assert_eq!(delta["messages"].as_array().unwrap().len(), 2);
    assert_ne!(delta["localSavedAt"], saved["localSavedAt"]);
    let packet = f.mock.lock().unwrap().calls.last().unwrap().clone();
    assert_eq!(packet["action"], "peek-chat");
    assert_eq!(packet["background"], true);
    assert!(packet.get("includeHistory").is_none());
    assert!(packet.get("includeImageCache").is_none());
    assert!(f.action(poll.clone()).await.is_err());
    poll["localSavedAt"] = delta["localSavedAt"].clone();
    assert_eq!(f.action(poll.clone()).await.unwrap()["messages"], json!([]));
    screen["recipient"] = json!("会话2");
    f.mock.lock().unwrap().receipt = Some(screen);
    assert!(f.action(poll).await.is_err());
    let page = f
        .action(user_action(&view, "read-local-history"))
        .await
        .unwrap();
    assert_eq!(page["messages"].as_array().unwrap().len(), 100);
    assert_eq!(page["messages"][0]["text"], "消息3");
    assert_eq!(page["messages"][98]["direction"], "outgoing");
    assert_eq!(page["messages"][99]["text"], "对方新消息");
    assert_eq!(page["localSavedAt"], delta["localSavedAt"]);
}

#[test]
fn chat_refresh_rejects_ambiguous_or_disjoint_history() {
    let old = [
        json!({"text":"之前"}),
        json!({"text":"好","direction":"incoming"}),
    ];
    for screen in [
        json!([{"text":"早先的消息"},{"text":"另一个时间段"}]),
        json!([{"text":"好"},{"text":"好"},{"text":"后续"}]),
        json!([{"text":"好","direction":"outgoing"},{"text":"后续"}]),
    ] {
        assert!(local::new_bubbles(&old, screen.as_array().unwrap(), false).is_empty());
    }
    let image = json!({"text":"[图片]"});
    let sticker = json!({"text":"[动画表情]", "direction":"outgoing"});
    let mixed = [image.clone(), sticker.clone(), json!({"text":"后续"})];
    assert!(local::new_bubbles(&mixed[..2], &mixed, false).is_empty());
    let anchor = json!({"text":"前文"});
    let mut screen = [anchor, sticker];
    screen[1]["imagePreview"] = json!("frame1");
    assert_eq!(
        local::new_bubbles(&screen[..1], &screen, false),
        &screen[1..]
    );
    let prior = screen.clone();
    screen[1]["imagePreview"] = json!("frame2");
    assert!(local::new_bubbles(&prior, &screen, false).is_empty());
    let later = [image.clone(), json!({"text":"后续"})];
    assert!(local::new_bubbles(std::slice::from_ref(&image), &later, false).is_empty());
}

#[tokio::test]
async fn video_refresh_keeps_duration_offline_but_never_uses_a_poster_as_an_anchor() {
    let f = Fixture::new();
    let view = synced(&f).await;
    f.mock.lock().unwrap().receipt = Some(bubbles(1, 3, "start"));
    let saved = f
        .action(user_action(&view, "directory-read"))
        .await
        .unwrap();
    let mut poll = user_action(&view, "directory-refresh");
    poll["windowsChatRefreshVersion"] = json!(1);
    poll["localSavedAt"] = saved["localSavedAt"].clone();
    let video =
        json!({"text":"[视频]","direction":"incoming","videoDuration":"0:20","time":"04:59"});
    let mut screen = json!({"recipient":"会话1","verified":true,"messages":[
        {"text":"消息3","direction":"incoming"}, video, {"text":"后续","direction":"outgoing"}]});
    screen["messages"][1]["imagePreview"] = json!("cover");
    f.mock.lock().unwrap().receipt = Some(screen.clone());
    let delta = f.action(poll.clone()).await.unwrap();
    assert_eq!(
        delta["messages"],
        json!([screen["messages"][1], screen["messages"][2]])
    );
    poll["localSavedAt"] = delta["localSavedAt"].clone();
    assert_eq!(f.action(poll).await.unwrap()["messages"], json!([]));
    let page = f
        .action(user_action(&view, "read-local-history"))
        .await
        .unwrap();
    assert_eq!(page["messages"][3], video);
    let visible = screen["messages"].as_array().unwrap();
    assert!(local::new_bubbles(&visible[1..2], &visible[1..], false).is_empty());
    let mut old = visible[..2].to_vec();
    old[1]["videoDuration"] = json!("0:21");
    assert!(local::new_bubbles(&old, visible, false).is_empty());
}

#[tokio::test]
async fn passive_sticker_frames_are_display_only_and_do_not_duplicate_the_bubble() {
    let f = Fixture::new();
    let view = synced(&f).await;
    f.mock.lock().unwrap().receipt = Some(bubbles(1, 3, "start"));
    let saved = f
        .action(user_action(&view, "directory-read"))
        .await
        .unwrap();
    let mut poll = user_action(&view, "directory-refresh");
    for key in [
        "windowsChatRefreshVersion",
        "imagePreviewVersion",
        "windowsChatMediaVersion",
        "windowsAutoMediaVersion",
    ] {
        poll[key] = json!(1);
    }
    poll["localSavedAt"] = saved["localSavedAt"].clone();
    let mark = "x".repeat(44);
    let mut screen = json!({"recipient":"会话1","verified":true,"stickerView":mark,"messages":[
        {"text":"消息3","direction":"incoming"},
        {"text":"[动画表情]","direction":"outgoing","imagePreview":"data:image/gif;base64,R0lGODlhAAAA"}]});
    f.mock.lock().unwrap().receipt = Some(screen.clone());
    let delta = f.action(poll.clone()).await.unwrap();
    assert_eq!(delta["messages"], json!([screen["messages"][1]]));
    assert!(delta.get("stickerView").is_none());
    poll["localSavedAt"] = delta["localSavedAt"].clone();
    screen["messages"][1]["imagePreview"] = json!("another frame");
    f.mock.lock().unwrap().receipt = Some(screen);
    assert_eq!(f.action(poll.clone()).await.unwrap()["messages"], json!([]));
    assert_eq!(
        f.mock.lock().unwrap().calls.last().unwrap()["previousStickerView"],
        mark
    );
    poll["imagePreviewVersion"] = json!(0);
    f.action(poll).await.unwrap();
    assert!(f
        .mock
        .lock()
        .unwrap()
        .calls
        .last()
        .unwrap()
        .get("previousStickerView")
        .is_none());
    let page = f
        .action(user_action(&view, "read-local-history"))
        .await
        .unwrap();
    assert_eq!(page["messages"][3], delta["messages"][0]);
    assert!(!page.to_string().contains(&mark));
}

#[tokio::test]
async fn verified_reply_after_an_image_tail_survives_a_rescan_and_appends_once() {
    let f = Fixture::new();
    let view = synced(&f).await;
    let mut history = bubbles(1, 100, "limit");
    history["messages"][99]["text"] = json!("[图片]");
    f.mock.lock().unwrap().receipt = Some(history);
    let saved = f
        .action(user_action(&view, "directory-read"))
        .await
        .unwrap();
    let mut scan = user_action(&view, "directory-sync");
    scan["confirmed"] = json!(true);
    let mut rows = roster(65, true);
    rows["rows"][0]["preview"] = json!("成员: 收到");
    rows["rows"][0]["time"] = json!("10:05");
    f.mock.lock().unwrap().snapshot = rows;
    let view = f.action(scan).await.unwrap();
    let reply = "收到\n引用 成员 的消息 : 原文";
    let mut screen = json!({"recipient":"会话1","verified":true,"messages":[
        {"text":"[图片]","direction":"incoming"},
        {"text":reply,"direction":"incoming","time":"10:03"}]});
    f.mock.lock().unwrap().receipt = Some(screen.clone());
    f.action(follow(&view)).await.unwrap();
    let mut poll = user_action(&view, "directory-refresh");
    poll["windowsChatRefreshVersion"] = json!(1);
    poll["localSavedAt"] = saved["localSavedAt"].clone();
    poll["includeLatestPage"] = json!(true);
    assert_eq!(f.action(poll.clone()).await.unwrap()["messages"], json!([]));
    screen["latestVerified"] = json!(true);
    screen["latestTime"] = json!("10:05");
    f.mock.lock().unwrap().receipt = Some(screen);
    let delta = f.action(poll.clone()).await.unwrap();
    assert_eq!(delta["latestTime"], "10:05");
    assert_eq!(delta["messages"][0]["time"], "10:03");
    let updated = f.service.view("owner", "persona");
    assert_eq!(updated["directoryRows"][0]["time"], "10:05");
    assert_eq!(updated["localHistory"]["rows"][0]["time"], "10:05");
    assert_eq!(delta["messages"].as_array().unwrap().len(), 1);
    assert_eq!(delta["messages"][0]["text"], reply);
    assert_eq!(delta["messages"][0]["gapBefore"], true);
    assert_eq!(delta["localState"], "partial");
    poll["localSavedAt"] = delta["localSavedAt"].clone();
    assert_eq!(f.action(poll).await.unwrap()["messages"], json!([]));
    let page = f
        .action(user_action(&view, "read-local-history"))
        .await
        .unwrap();
    assert_eq!(page["messages"].as_array().unwrap().len(), 100);
    assert_eq!(page["messages"][98]["text"], "[图片]");
    assert_eq!(page["messages"][99]["text"], reply);
}

#[test]
fn latest_screen_never_treats_repeated_media_as_proof_of_a_new_message() {
    let request = json!({"includeLatestPage":true});
    let verified = json!({"latestVerified":true});
    for label in ["[图片]", "[动画表情]", "[视频]"] {
        let media = json!({"text":label});
        let old = [json!({"text":"重复"}), media.clone()];
        for text in [label, "[图片]", "重复"] {
            let visible = [media.clone(), json!({"text":text})];
            assert!(local::screen_updates(&old, &visible, &request, &verified).is_empty());
        }
        let visible = [media, json!({"text":"新消息"})];
        assert!(local::screen_updates(&old, &visible, &json!({}), &verified).is_empty());
        assert!(local::screen_updates(&old, &visible, &request, &json!({})).is_empty());
        assert_eq!(
            local::screen_updates(&old, &visible, &request, &verified),
            vec![json!({"text":"新消息","gapBefore":true})]
        );
    }
}

#[tokio::test]
async fn passive_refresh_shows_a_verified_latest_screen_after_a_gap_and_repairs_it_on_sync() {
    let f = Fixture::new();
    let view = synced(&f).await;
    f.mock.lock().unwrap().receipt = Some(bubbles(1, 100, "limit"));
    let saved = f
        .action(user_action(&view, "directory-read"))
        .await
        .unwrap();
    let mut poll = user_action(&view, "directory-refresh");
    poll["windowsChatRefreshVersion"] = json!(1);
    poll["localSavedAt"] = saved["localSavedAt"].clone();
    let mut screen = bubbles(109, 6, "limit");
    screen["messages"][5]["direction"] = json!("outgoing");
    screen["messages"][5]["time"] = json!("21:54");
    f.mock.lock().unwrap().receipt = Some(screen.clone());
    poll["includeLatestPage"] = json!(true);
    assert_eq!(f.action(poll.clone()).await.unwrap()["messages"], json!([]));
    screen["latestVerified"] = json!(true);
    f.mock.lock().unwrap().receipt = Some(screen);
    let delta = f.action(poll.clone()).await.unwrap();
    assert_eq!(delta["messages"].as_array().unwrap().len(), 6);
    assert_eq!(delta["messages"][0]["gapBefore"], true);
    assert_eq!(delta["localState"], "partial");
    poll["localSavedAt"] = delta["localSavedAt"].clone();
    assert_eq!(f.action(poll.clone()).await.unwrap()["messages"], json!([]));
    let mut next = bubbles(114, 2, "limit");
    next["messages"][0]["direction"] = json!("outgoing");
    next["messages"][0]["time"] = json!("21:54");
    f.mock.lock().unwrap().receipt = Some(next);
    assert_eq!(
        f.action(poll).await.unwrap()["messages"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let page = f
        .action(user_action(&view, "read-local-history"))
        .await
        .unwrap();
    assert_eq!(page["messages"][92]["text"], "消息100");
    assert_eq!(page["messages"][93]["gapBefore"], true);
    assert_eq!(page["messages"][99]["text"], "消息115");
    assert_eq!(page["localState"], "partial");
    assert!(!page.to_string().contains("never-cache"));
    f.mock.lock().unwrap().receipt = Some(bubbles(16, 100, "limit"));
    f.action(user_action(&view, "directory-read"))
        .await
        .unwrap();
    let repaired = f
        .action(user_action(&view, "read-local-history"))
        .await
        .unwrap();
    assert_eq!(repaired["localState"], "saved");
    assert!(!repaired.to_string().contains("gapBefore"));
}

#[tokio::test]
async fn chat_refresh_requires_history_and_keeps_nonpersistent_comparisons_out_of_native_calls() {
    let f = Fixture::new();
    selected(&f);
    let mut connect = native_connect();
    connect
        .as_object_mut()
        .unwrap()
        .remove("windowsLocalHistoryVersion");
    f.mock
        .lock()
        .unwrap()
        .selection
        .as_object_mut()
        .unwrap()
        .remove("localHistoryAccount");
    let view = f.action(connect.clone()).await.unwrap();
    let mut poll = json!({"action":"directory-refresh","directoryId":view["directoryId"],
        "windowsChatRefreshVersion":1,"recipient":"会话1","rowKey":"key1","tail":[{"text":"已有消息"}]});
    f.mock.lock().unwrap().receipt = Some(json!({"recipient":"会话1","verified":true,
        "messages":[{"text":"已有消息"},{"text":"新消息"}]}));
    assert_eq!(
        f.action(poll.clone()).await.unwrap()["messages"],
        json!([{"text":"新消息"}])
    );
    assert!(f
        .mock
        .lock()
        .unwrap()
        .calls
        .last()
        .unwrap()
        .get("tail")
        .is_none());
    f.mock.lock().unwrap().selection["history"] = json!(false);
    let restricted = f.action(connect).await.unwrap();
    assert!(restricted.get("windowsChatRefreshVersion").is_none());
    assert!(restricted.get("windowsChatFollowVersion").is_none());
    poll["directoryId"] = restricted["directoryId"].clone();
    assert!(f.action(poll).await.is_err());
}

fn follow(view: &Value) -> Value {
    let mut click = user_action(view, "directory-follow");
    click["windowsChatFollowVersion"] = json!(1);
    click["draftSession"] = view["draftSession"].clone();
    click
}

#[tokio::test]
async fn cached_selection_opens_once_without_overwriting_history_or_changing_reply_rules() {
    let f = Fixture::new();
    let view = synced(&f).await;
    assert_eq!(view["windowsChatFollowVersion"], 1);
    f.mock.lock().unwrap().receipt = Some(bubbles(1, 100, "limit"));
    let saved = f
        .action(user_action(&view, "directory-read"))
        .await
        .unwrap();
    let click = follow(&view);
    let count = f.mock.lock().unwrap().calls.len();
    for (key, bad) in [
        ("background", json!(true)),
        ("draftSession", json!("stale")),
        ("rowKey", json!("key2")),
        ("windowsChatFollowVersion", json!(2)),
    ] {
        let mut invalid = click.clone();
        invalid[key] = bad;
        assert!(f.action(invalid).await.is_err());
    }
    assert_eq!(f.mock.lock().unwrap().calls.len(), count);
    f.mock.lock().unwrap().receipt =
        Some(json!({"verified":true,"recipient":"会话1","messages":[{"text":"屏幕"}]}));
    let result = f.action(click).await.unwrap();
    assert_eq!(result, json!({"verified":true,"recipient":"会话1"}));
    let last = f.mock.lock().unwrap().calls.last().unwrap().clone();
    assert_eq!(last["action"], "read-chat");
    assert!(last.get("includeHistory").is_none() && last.get("includeImagePreviews").is_none());
    assert!(!f.service.paused("owner", "persona", "会话1"));
    let after = f
        .action(user_action(&view, "read-local-history"))
        .await
        .unwrap();
    assert_eq!(after["localSavedAt"], saved["localSavedAt"]);
    assert_eq!(after["messages"].as_array().unwrap().len(), 100);
}

#[tokio::test]
async fn private_reply_after_a_click_waits_for_refresh_and_never_replays_the_old_tail() {
    let f = Fixture::new();
    selected(&f);
    let mut connect = native_connect();
    connect["sendGrantVersion"] = json!(1);
    let view = f.action(connect).await.unwrap();
    let snapshot = |id: i32, text: &str, side: &str| {
        json!({"verified":true,"recipient":"会话1",
        "transcriptId":[id],"bubbleIds":[[id]],"directions":[side],"questions":[text]})
    };
    let screen = |s: &Value| {
        json!({"verified":true,"opened":"会话1","rows":{"会话1":{
        "preview":s["questions"][0],"unread":false}},"snapshot":s})
    };
    f.mock.lock().unwrap().private_state = Some(screen(&snapshot(1, "旧问题", "incoming")));
    f.action(json!({"action":"set-auto-reply","settings":{"enabled":true,"contacts":["会话1"],"groups":[],
        "knowledge":["public"],"backgroundDrafts":true,"backgroundSend":true}})).await.unwrap();
    f.mock.lock().unwrap().receipt =
        Some(json!({"verified":true,"recipient":"会话1","messages":[]}));
    f.action(follow(&view)).await.unwrap();
    assert_eq!(
        f.service.focused_private("owner", "persona").as_deref(),
        Some("会话1")
    );
    let never =
        |_| async { panic!("a switch, duplicate or outgoing message cannot trigger a reply") };
    f.mock.lock().unwrap().private_state = Some(screen(&snapshot(2, "旧问题", "incoming")));
    assert!(
        !f.service
            .background_tick("owner", "persona", "会话1", || true, never)
            .await
    );
    f.mock.lock().unwrap().receipt = Some(bubbles(1, 100, "limit"));
    let saved = f
        .action(user_action(&view, "directory-read"))
        .await
        .unwrap();
    let mut poll = user_action(&view, "directory-refresh");
    poll["localSavedAt"] = saved["localSavedAt"].clone();
    poll["windowsChatRefreshVersion"] = json!(1);
    let live = snapshot(3, "新问题", "incoming");
    f.mock.lock().unwrap().private_state = Some(screen(&live));
    f.mock.lock().unwrap().receipt = Some(json!({"verified":true,"recipient":"会话1","messages":[
        {"text":"消息100"},{"text":"新问题","direction":"incoming"}]}));
    let (entered, release) = f.gate("peek-chat");
    let (begin, ready) = tokio::sync::oneshot::channel();
    let (finish, sent) = tokio::sync::oneshot::channel();
    let service = &f.service;
    let tick = service.background_tick(
        "owner",
        "persona",
        "会话1",
        || true,
        |question| async move {
            assert_eq!(question, "新问题");
            begin.send(()).unwrap();
            entered.await.unwrap();
            assert!(service
                .draft_inputs("owner", "persona", "会话1", true)
                .is_ok());
            finish.send(()).unwrap();
            Ok(json!({"status":"draft","text":"答复"}))
        },
    );
    let refresh = async {
        ready.await.unwrap();
        f.action(poll).await.unwrap()
    };
    let unlock = async {
        sent.await.unwrap();
        let mut m = f.mock.lock().unwrap();
        m.receipt = Some(live);
        m.send_receipt = Some(json!({"verified":true,"recipient":"会话1","text":"答复"}));
        release.send(()).unwrap();
    };
    let (handled, delta, _) = tokio::time::timeout(std::time::Duration::from_secs(8), async {
        tokio::join!(tick, refresh, unlock)
    })
    .await
    .unwrap();
    assert!(handled);
    assert_eq!(delta["messages"][0]["text"], "新问题");
    assert_eq!(
        f.service.view("owner", "persona")["backgroundDrafts"]["会话1"]["status"],
        "sent"
    );
    assert!(
        !f.service
            .background_tick("owner", "persona", "会话1", || true, never)
            .await
    );
    f.mock.lock().unwrap().private_state = Some(screen(&snapshot(4, "本人发送", "outgoing")));
    assert!(
        !f.service
            .background_tick("owner", "persona", "会话1", || true, never)
            .await
    );
    assert_eq!(
        f.mock
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|p| p["action"] == "send")
            .count(),
        1
    );
}

#[tokio::test]
async fn followed_group_is_checked_for_new_mentions_without_an_unread_badge() {
    let f = Fixture::new();
    selected(&f);
    let mut connect = native_connect();
    connect["sendGrantVersion"] = json!(1);
    let view = f.action(connect).await.unwrap();
    f.action(json!({"action":"set-auto-reply","settings":{"enabled":true,"contacts":[],"groups":["会话1"],
        "groupNicknames":{"会话1":"我的昵称"},"backgroundDrafts":true,"backgroundSend":true,"knowledge":["public"]}})).await.unwrap();
    f.mock.lock().unwrap().receipt =
        Some(json!({"verified":true,"recipient":"会话1","messages":[]}));
    f.action(follow(&view)).await.unwrap();
    assert_eq!(
        f.service.focused_group("owner", "persona").as_deref(),
        Some("会话1")
    );
    let never = |_| async { panic!("ordinary or already handled group message") };
    let mut chat = json!({"verified":true,"recipient":"会话1","isGroup":true,"transcriptId":[8],
        "latestSender":"小林","bubbleIds":[[1]],"directions":["incoming"],"questions":["普通群聊"]});
    f.mock.lock().unwrap().group_notice =
        Some(json!({"verified":true,"recipient":"会话1","groupOpen":true}));
    f.mock.lock().unwrap().receipt = Some(chat.clone());
    assert!(
        !f.service
            .background_tick("owner", "persona", "会话1", || true, never)
            .await
    );
    let question = "@我的昵称\u{2005}新问题";
    chat["bubbleIds"] = json!([[1], [2]]);
    chat["directions"] = json!(["incoming", "incoming"]);
    chat["questions"] = json!(["普通群聊", question]);
    f.mock.lock().unwrap().receipt = Some(chat);
    f.mock.lock().unwrap().send_receipt =
        Some(json!({"verified":true,"recipient":"会话1","text":"@小林 答复"}));
    assert!(
        f.service
            .background_tick(
                "owner",
                "persona",
                "会话1",
                || true,
                |q| async move {
                    assert_eq!(q, question);
                    Ok(json!({"status":"draft","text":"答复"}))
                }
            )
            .await
    );
    assert_eq!(
        f.service.view("owner", "persona")["backgroundDrafts"]["会话1"]["status"],
        "sent"
    );
    assert!(
        !f.service
            .background_tick("owner", "persona", "会话1", || true, never)
            .await
    );
    assert_eq!(
        f.mock
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|p| p["action"] == "send")
            .count(),
        1
    );
}

#[tokio::test]
async fn restored_offscreen_image_uses_only_the_verified_live_row_for_that_click() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use ring::signature::{Ed25519KeyPair, KeyPair};
    let mut f = Fixture::new();
    let signing = Ed25519KeyPair::from_seed_unchecked(&[9; 32]).unwrap();
    Arc::get_mut(&mut f.service).unwrap().click_key = Some(signing.public_key().as_ref().to_vec());
    selected(&f);
    let initial = f.action(native_connect()).await.unwrap();
    let provider = "A".repeat(64);
    let original = format!("2.5#{provider}");
    let current = format!("9.3#{provider}");
    let mut directory = roster(65, true);
    directory["rows"][32]["key"] = json!(original);
    f.mock.lock().unwrap().snapshot = directory;
    let mut scan = user_action(&initial, "directory-sync");
    scan["confirmed"] = json!(true);
    f.action(scan).await.unwrap();
    selected(&f);
    let restored = f.action(native_connect()).await.unwrap();
    let image = STANDARD.encode([21; 32]);
    let session = restored["draftSession"].as_str().unwrap();
    let mut read = user_action(&restored, "directory-read");
    read["recipient"] = json!("会话33");
    read["rowKey"] = json!(original);
    read["windowsAutoMediaVersion"] = json!(1);
    read["windowsChatMediaVersion"] = json!(1);
    read["imagePreviewVersion"] = json!(1);
    let mut open = read.clone();
    open["action"] = json!("directory-open-image");
    open["windowsImageOpenVersion"] = json!(1);
    open["draftSession"] = json!(session);
    open["imageKey"] = json!(image);
    let time = now_ms();
    let signed =
        format!("wechat-open-image-v1\n{session}\n{time}\nowner\npersona\n会话33\n{image}");
    open["click"] =
        json!({"time":time,"signature":STANDARD.encode(signing.sign(signed.as_bytes()).as_ref())});
    assert!(f.action(open.clone()).await.is_err());
    f.mock.lock().unwrap().receipt = Some(
        json!({"recipient":"会话33","verified":true,"verifiedRowKey":current,
        "history":{"version":2,"maxMessages":100,"reason":"start","restored":true},
        "messages":[{"text":"[图片]","imagePreview":"data:image/jpeg;base64,/9j/AAAA","imageKey":image}]}),
    );
    let page = f.action(read.clone()).await.unwrap();
    assert!(page.get("verifiedRowKey").is_none());
    let mut send = read.clone();
    send["action"] = json!("directory-send");
    send["text"] = json!("不发送");
    send["requestId"] = json!(uuid::Uuid::new_v4().to_string());
    assert!(f.action(send).await.is_err());
    open["verifiedRowKey"] = json!("untrusted");
    assert_eq!(f.action(open.clone()).await.unwrap()["requested"], true);
    assert!(f.action(open).await.is_err());
    let calls = &f.mock.lock().unwrap().calls;
    let packet = calls.last().unwrap();
    assert_eq!(packet["action"], "open-image");
    assert_eq!(packet["rowKey"], current);
    assert_eq!(packet["seekImage"], true);
    assert!(packet.get("switchConversation").is_none());
    assert!(calls.iter().all(|p| p["action"] != "send"));
}

#[tokio::test]
async fn gap_allows_only_fresh_verified_photos_without_replacing_better_history() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use ring::signature::{Ed25519KeyPair, KeyPair};
    let mut f = Fixture::new();
    let signing = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
    Arc::get_mut(&mut f.service).unwrap().click_key = Some(signing.public_key().as_ref().to_vec());
    f.mock.lock().unwrap().selection["imagePreview"] = json!(true);
    let view = synced(&f).await;
    let session = view["draftSession"].as_str().unwrap();
    let mut read = user_action(&view, "directory-read");
    for flag in [
        "imagePreviewVersion",
        "windowsChatMediaVersion",
        "windowsAutoMediaVersion",
        "windowsImageCacheVersion",
        "windowsImageFetchVersion",
    ] {
        read[flag] = json!(1);
    }
    read["draftSession"] = json!(session);
    let stamp = now_ms();
    let click = |n: i64| {
        let time = stamp + n;
        let payload = format!(
            "wechat-fetch-images-v1\n{session}\n{time}\nowner\npersona\n会话1\nkey1\nrefresh"
        );
        json!({"time":time,"signature":STANDARD.encode(signing.sign(payload.as_bytes()).as_ref())})
    };
    let mut live = bubbles(1, 86, "unverified");
    live["history"]["unverifiedReason"] = json!("gap");
    live["history"]["verifiedImageRange"] = json!(true);
    let animation = STICKER_GIF;
    let still = "data:image/jpeg;base64,/9j/AAAA";
    live["messages"][83] =
        json!({"text":"[动画表情]","direction":"outgoing","imagePreview":animation});
    live["messages"][84] = json!({"text":"[动画表情]","direction":"incoming","imagePreview":still});
    live["messages"][85] = json!({"text":"[图片]","direction":"incoming",
        "imagePreview":"data:image/jpeg;base64,/9j/AAAA","imageKey":STANDARD.encode([21; 32])});
    f.mock.lock().unwrap().receipt = Some(live.clone());
    for n in 0..2 {
        if n == 1 {
            live["messages"][83]["imagePreview"] = json!(still);
            live["messages"][84]["imagePreview"] = json!(animation);
            live["messages"][85]["imagePreview"] = json!("data:image/jpeg;base64,/9j/BBBB");
            f.mock.lock().unwrap().receipt = Some(live.clone());
        }
        read["imageFetchClick"] = click(n);
        let page = f.action(read.clone()).await.unwrap();
        assert_eq!(page["localState"], "partial");
        assert_eq!(page["messages"].as_array().unwrap().len(), 86);
        assert!(page["imageFetchTicket"].is_string());
        assert_eq!(page["history"]["unverifiedReason"], "gap");
    }
    let cached = f
        .action(user_action(&view, "read-local-history"))
        .await
        .unwrap();
    assert!(cached["imageFetchTicket"].is_null() && !cached.to_string().contains("imageKey"));
    assert_eq!(cached["messages"][83]["imagePreview"], animation);
    assert_eq!(cached["messages"][84]["imagePreview"], animation);
    assert_eq!(
        cached["messages"][85]["imagePreview"],
        live["messages"][85]["imagePreview"]
    );
    for (n, (field, value)) in [
        ("reason", json!("interrupted")),
        ("reason", json!("timeout")),
        ("unverifiedReason", json!("bottom")),
        ("verifiedImageRange", json!(false)),
    ]
    .into_iter()
    .enumerate()
    {
        let mut unsafe_page = live.clone();
        unsafe_page["history"][field] = value;
        f.mock.lock().unwrap().receipt = Some(unsafe_page);
        read["imageFetchClick"] = click(2 + n as i64);
        assert!(f.action(read.clone()).await.unwrap()["imageFetchTicket"].is_null());
    }
    f.mock.lock().unwrap().receipt = Some(bubbles(1, 100, "limit"));
    f.action(read.clone()).await.unwrap();
    f.mock.lock().unwrap().receipt = Some(live);
    read["imageFetchClick"] = click(8);
    let retained = f.action(read).await.unwrap();
    assert_eq!(retained["localRetained"], true);
    assert_eq!(retained["messages"].as_array().unwrap().len(), 100);
    assert!(retained["imageFetchTicket"].is_null());
}

#[tokio::test]
async fn native_local_previews_survive_restart_only_under_the_image_and_view_grants() {
    let f = Fixture::new();
    let view = synced(&f).await;
    let mut read = user_action(&view, "directory-read");
    for key in [
        "imagePreviewVersion",
        "windowsChatMediaVersion",
        "windowsAutoMediaVersion",
    ] {
        read[key] = json!(1);
    }
    let jpeg = "data:image/jpeg;base64,/9j/AAAA";
    let gif = STICKER_GIF;
    let mut data = bubbles(1, 9, "start");
    data["messages"][0] = json!({"text":"[图片]","direction":"incoming","imagePreview":jpeg,"imageKey":"never-cache"});
    data["messages"][1] = json!({"text":"[动画表情]","direction":"outgoing","imagePreview":gif});
    data["messages"][2] = json!({"text":"[动画表情]","direction":"incoming","imagePreview":jpeg});
    data["messages"][3]["imagePreview"] = json!(jpeg);
    data["messages"][4] = json!({"text":"[图片]","direction":"unknown","imagePreview":jpeg});
    data["messages"][5] = json!({"text":"[图片]","direction":"incoming","imagePreview":gif});
    data["messages"][6] = json!({"text":"[动画表情]","direction":"incoming","imagePreview":"https://example.invalid/a.gif"});
    data["messages"][7] = json!({"text":"[图片]","direction":"incoming","imagePreview":"data:image/jpeg;base64,/9j/%%%"});
    f.mock.lock().unwrap().receipt = Some(data);
    f.action(read.clone()).await.unwrap();
    let mut poll = user_action(&view, "directory-refresh");
    let cached = user_action(&view, "read-local-history");
    poll["localSavedAt"] = f.action(cached.clone()).await.unwrap()["localSavedAt"].clone();
    poll["windowsChatRefreshVersion"] = json!(1);
    f.mock.lock().unwrap().receipt = Some(json!({"recipient":"会话1","verified":true,"messages":[
        {"text":"消息9","direction":"incoming"},{"text":"更新","direction":"outgoing"}]}));
    f.action(poll).await.unwrap();
    f.mock.lock().unwrap().receipt = Some(bubbles(1, 2, "interrupted"));
    let retained = f.action(read).await.unwrap();
    assert_eq!(retained["localRetained"], true);
    assert_eq!(retained["messages"][1]["imagePreview"], gif);
    let next = restart(&f);
    drop(f);
    let offline = next.service.view("owner", "persona");
    assert_eq!(offline["localHistory"]["imagePreviewVersion"], 1);
    let restored = next.action(cached.clone()).await.unwrap();
    assert_eq!(restored["messages"][0]["imagePreview"], jpeg);
    assert_eq!(restored["messages"][1]["imagePreview"], gif);
    assert_eq!(restored["messages"][2]["imagePreview"], jpeg);
    assert!(restored["messages"].as_array().unwrap()[3..]
        .iter()
        .all(|m| m.get("imagePreview").is_none()));
    assert_eq!(restored["messages"][9]["text"], "更新");
    assert!(!restored.to_string().contains("imageKey"));
    assert_eq!(restored["history"]["visibleCount"], 0);
    assert!(next.mock.lock().unwrap().calls.is_empty());

    selected(&next);
    next.mock.lock().unwrap().selection["imagePreview"] = json!(false);
    let denied = next.action(native_connect()).await.unwrap();
    assert!(next.action(cached).await.is_err());
    assert!(denied["localHistory"]["imagePreviewVersion"].is_null());
    let locked = restart(&next)
        .action(user_action(&denied, "read-local-history"))
        .await
        .unwrap();
    assert_eq!(locked["messages"][1]["text"], "[动画表情]");
    assert!(!locked.to_string().contains("imagePreview"));
}

#[tokio::test]
async fn native_preview_budget_and_positions_follow_the_saved_page() {
    let f = Fixture::new();
    let view = synced(&f).await;
    let mut read = user_action(&view, "directory-read");
    read["imagePreviewVersion"] = json!(1);
    read["windowsChatMediaVersion"] = json!(1);
    read["windowsAutoMediaVersion"] = json!(1);
    let mut data = bubbles(1, 100, "limit");
    let url = |i: usize| {
        format!(
            "data:image/jpeg;base64,/9j/{i:04}{}",
            "A".repeat(128 * 1024)
        )
    };
    for i in 90..99 {
        data["messages"][i] = json!({"text":"[图片]","direction":"incoming","imagePreview":url(i)});
    }
    f.mock.lock().unwrap().receipt = Some(data);
    let saved = f.action(read).await.unwrap();
    let cached = user_action(&view, "read-local-history");
    let page = f.action(cached.clone()).await.unwrap();
    // Only seven previews fit. Keep all 100 bubbles and prefer newer images.
    assert_eq!(page["messages"][91]["text"], "[图片]");
    assert!(page["messages"][91]["imagePreview"].is_null());
    assert_eq!(
        page["messages"][92]["imagePreview"].as_str().map(str::len),
        Some(url(92).len())
    );
    let store = f.service.history_store(false).unwrap().unwrap();
    let scope = local::scope("owner", "persona", "synthetic_account");
    store
        .transaction(|db| {
            local::sent(db, &scope, "key1", "已发送", None)?;
            local::clear_message(
                db,
                &scope,
                "key1",
                "会话1",
                92,
                saved["localSavedAt"].as_i64().unwrap(),
                false,
            )
        })
        .unwrap();
    let page = restart(&f).action(cached.clone()).await.unwrap();
    assert_eq!(page["messages"].as_array().unwrap().len(), 99);
    assert!(page["messages"][91]["imagePreview"] == url(92));
    assert!(page["messages"][92]["imagePreview"] == url(94));
    assert!(page["messages"][96]["imagePreview"] == url(98));
    assert_eq!(page["messages"][98]["text"], "已发送");

    // Legacy helpers see plain text and replace the page via positional INSERT.
    let db = store.connection();
    let legacy: String = db
        .query_row("SELECT data FROM local_view_page", [], |r| r.get(0))
        .unwrap();
    assert!(!legacy.contains("imagePreview"));
    db.execute(
        "INSERT OR REPLACE INTO local_view_page SELECT * FROM local_view_page",
        [],
    )
    .unwrap();
    let after = f.action(cached).await.unwrap();
    assert_eq!(after["messages"][92]["text"], "[图片]");
    assert!(after["messages"][92]["imagePreview"].is_null());
    let remaining: i64 = db
        .query_row("SELECT count(*) FROM local_view_previews", [], |r| r.get(0))
        .unwrap();
    assert_eq!(remaining, 0);
}

#[tokio::test]
async fn native_local_history_restart_and_explicit_refresh() {
    let f = Fixture::new();
    let view = synced(&f).await;
    let cached = user_action(&view, "read-local-history");
    assert_eq!(
        f.action(cached.clone()).await.unwrap()["localState"],
        "missing"
    );
    let read = user_action(&view, "directory-read");
    f.mock.lock().unwrap().receipt = Some(bubbles(1, 100, "limit"));
    let saved = f.action(read.clone()).await.unwrap();
    assert_eq!(saved["localState"], "saved");
    let mut scan = user_action(&view, "directory-sync");
    scan["confirmed"] = json!(true);
    let mut partial = roster(20, false);
    partial["notice"] = json!("无法继续滚动，请检查微信会话列表后重试。");
    f.mock.lock().unwrap().snapshot = partial;
    let retained = f.action(scan).await.unwrap();
    assert_eq!(retained["localRetained"], true);
    let notice = retained["directoryNotice"].as_str().unwrap();
    assert!(notice.contains("无法继续滚动") && notice.contains("已保留"));
    assert_eq!(
        f.mock.lock().unwrap().calls.last().unwrap()["action"],
        "directory"
    );
    assert_eq!(retained["directoryRows"].as_array().unwrap().len(), 65);
    assert_eq!(
        retained["localHistory"]["savedAt"],
        view["localHistory"]["savedAt"]
    );
    f.mock.lock().unwrap().receipt = Some(bubbles(2, 100, "interrupted"));
    let stale = f.action(read.clone()).await.unwrap();
    assert_eq!(stale["localRetained"], true);
    assert_eq!(stale["localSavedAt"], saved["localSavedAt"]);
    assert_eq!(stale["messages"][0]["text"], "消息1");

    let next = restart(&f);
    drop(f);
    let offline = next.service.view("owner", "persona");
    assert_eq!(offline["status"], "未绑定");
    assert_eq!(
        offline["localHistory"]["rows"].as_array().unwrap().len(),
        65
    );
    assert!(offline["localHistory"]["rows"][0]["avatarPreview"].is_string());
    assert_eq!(offline["localHistory"]["rows"][0]["localState"], "saved");
    let page = next.action(cached.clone()).await.unwrap();
    assert_eq!(page["messages"].as_array().unwrap().len(), 100);
    assert_eq!(page["messages"][99]["text"], "消息100");
    assert_eq!(page["history"]["visibleCount"], 0);
    assert!(!page.to_string().contains("never-cache"));
    assert!(next.action(read).await.is_err());
    assert!(next.mock.lock().unwrap().calls.is_empty());
    assert!(next.service.view("other", "persona")["localHistory"].is_null());
    assert!(next.service.view("owner", "other")["localHistory"].is_null());
    assert!(next
        .service
        .request("other", "persona", &cached, || true)
        .await
        .is_err());
    selected(&next);
    let restored = next.action(native_connect()).await.unwrap();
    assert!(next.mock.lock().unwrap().calls[0]["savedInboxScope"].is_string());
    assert_eq!(restored["directoryRows"].as_array().unwrap().len(), 65);
    assert!(next.action(cached).await.is_err()); // authorization rotated
    next.mock.lock().unwrap().receipt = Some(bubbles(2, 100, "limit"));
    next.action(user_action(&restored, "directory-read"))
        .await
        .unwrap();
    let newest = next
        .action(user_action(&restored, "read-local-history"))
        .await
        .unwrap();
    assert_eq!(newest["messages"][99]["text"], "消息101");
}

#[tokio::test]
async fn native_local_partial_empty_clear_and_revocation() {
    let f = Fixture::new();
    let v = synced(&f).await;
    let read = user_action(&v, "directory-read");
    let cached = user_action(&v, "read-local-history");
    f.mock.lock().unwrap().receipt = Some(bubbles(5, 8, "interrupted"));
    assert_eq!(
        f.action(read.clone()).await.unwrap()["localState"],
        "partial"
    );
    assert_eq!(
        f.action(cached.clone()).await.unwrap()["messages"]
            .as_array()
            .unwrap()
            .len(),
        8
    );
    f.mock.lock().unwrap().receipt = Some(bubbles(1, 0, "start"));
    assert_eq!(f.action(read.clone()).await.unwrap()["localState"], "empty");
    f.mock.lock().unwrap().receipt = Some(bubbles(1, 3, "start"));
    let page = f.action(read.clone()).await.unwrap();
    let mut clear = user_action(&v, "clear-wechat-cache");
    clear["wechatCacheVersion"] = json!(1);
    clear["wechatCacheRevision"] = page["wechatCacheRevision"].clone();
    clear["draftSession"] = v["draftSession"].clone();
    clear["confirmed"] = json!(true);
    clear["rowIndex"] = json!(0);
    clear["scope"] = json!("message");
    clear["messageIndex"] = json!(1);
    clear["clearPreview"] = json!(false);
    clear["localSavedAt"] = json!(0);
    assert!(f.action(clear.clone()).await.is_err());
    clear["localSavedAt"] = page["localSavedAt"].clone();
    let revision = f.action(clear.clone()).await.unwrap();
    assert!(f.action(clear.clone()).await.is_err());
    let page = f.action(cached.clone()).await.unwrap();
    assert_eq!(page["messages"][1]["text"], "消息3");
    clear.as_object_mut().unwrap().remove("clearPreview");
    clear.as_object_mut().unwrap().remove("messageIndex");
    clear["scope"] = json!("conversation");
    clear["wechatCacheRevision"] = revision["wechatCacheRevision"].clone();
    f.action(clear).await.unwrap();
    let next = restart(&f);
    assert_eq!(
        next.action(cached.clone()).await.unwrap()["localState"],
        "cleared"
    );
    f.action(read).await.unwrap();
    let state = f.service.view("owner", "persona");
    let all = json!({"action":"clear-wechat-cache","scope":"all","confirmed":true,
        "wechatCacheVersion":1,"draftSession":state["draftSession"],"wechatCacheRevision":state["wechatCacheRevision"],
        "windowsLocalHistoryVersion":1,"localHistoryId":state["localHistory"]["id"]});
    assert_eq!(f.action(all).await.unwrap()["cleared"], true);
    assert_eq!(
        next.action(cached.clone()).await.unwrap()["messages"],
        json!([])
    );
    let mut revoke = user_action(&v, "revoke-local-history");
    assert!(next.action(revoke.clone()).await.is_err());
    revoke["confirmed"] = json!(true);
    next.action(revoke).await.unwrap();
    assert!(next.action(cached).await.is_err());
    assert!(next.service.view("owner", "persona")["localHistory"].is_null());
}

#[tokio::test]
async fn native_local_open_before_scan_and_verified_send_survive_restart() {
    let f = Fixture::new();
    selected(&f);
    let first = f.action(native_connect()).await.unwrap();
    let mut read = user_action(&first, "directory-read");
    read["recipient"] = json!("会话2");
    read["rowKey"] = json!("key2");
    let mut page = bubbles(1, 100, "limit");
    page["recipient"] = read["recipient"].clone();
    f.mock.lock().unwrap().receipt = Some(page);
    f.action(read.clone()).await.unwrap();
    let next = restart(&f);
    let offline = next.service.view("owner", "persona");
    assert_eq!(offline["localHistory"]["complete"], false);
    assert_eq!(offline["localHistory"]["rows"][1]["localState"], "saved");
    let mut send = read.clone();
    send["action"] = json!("directory-send");
    send["requestId"] = json!(uuid::Uuid::new_v4().to_string());
    send["text"] = json!("合成回执");
    assert!(next.action(send.clone()).await.is_err());
    assert!(next.mock.lock().unwrap().calls.is_empty());
    f.mock.lock().unwrap().receipt = None;
    assert_eq!(f.action(send.clone()).await.unwrap()["state"], "sent");
    assert_eq!(f.action(send).await.unwrap()["state"], "sent");
    let rows = next.service.view("owner", "persona")["localHistory"]["rows"].clone();
    assert_eq!(rows[0]["key"], "key2");
    assert_eq!(rows[0]["preview"], "合成回执");
    read["action"] = json!("read-local-history");
    let saved = next.action(read).await.unwrap();
    assert_eq!(saved["messages"].as_array().unwrap().len(), 100);
    assert_eq!(saved["messages"][0]["text"], "消息2");
    assert_eq!(saved["messages"][99]["text"], "合成回执");
}

#[tokio::test]
async fn native_local_only_picker_consent_and_same_account_restore() {
    let f = Fixture::new();
    let first = synced(&f).await;
    f.mock.lock().unwrap().receipt = Some(bubbles(1, 5, "start"));
    f.action(user_action(&first, "directory-read"))
        .await
        .unwrap();
    f.mock.lock().unwrap().selection["localHistoryAccount"] = json!("another_account");
    let other = f.action(native_connect()).await.unwrap();
    assert_eq!(other["localHistory"]["hasDirectory"], false);
    assert_eq!(
        f.action(user_action(&other, "read-local-history"))
            .await
            .unwrap()["localState"],
        "missing"
    );
    selected(&f);
    let restored = f.action(native_connect()).await.unwrap();
    assert_eq!(restored["localHistory"]["rows"][0]["localState"], "saved");
    let mut legacy = native_connect();
    legacy
        .as_object_mut()
        .unwrap()
        .remove("windowsLocalHistoryVersion");
    legacy["localHistoryAccount"] = json!("synthetic_account");
    assert!(f.action(legacy).await.unwrap()["localHistory"].is_null());
    f.mock
        .lock()
        .unwrap()
        .selection
        .as_object_mut()
        .unwrap()
        .remove("localHistoryAccount");
    let mut forged = native_connect();
    forged["localHistoryAccount"] = json!("synthetic_account");
    assert!(f.action(forged).await.unwrap()["localHistory"].is_null());
    selected(&f);
    f.action(native_connect()).await.unwrap();
    f.action(json!({"action":"unbind"})).await.unwrap();
    assert!(restart(&f).service.view("owner", "persona")["localHistory"].is_null());
    f.action(native_connect()).await.unwrap();
    f.service.remove("owner", "persona").unwrap();
    assert!(restart(&f).service.view("owner", "persona")["localHistory"].is_null());
}

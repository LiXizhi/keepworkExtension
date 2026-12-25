use super::*;
use std::time::Duration;
use tokio::time::timeout;

fn signal(f: &Fixture) -> Arc<typing::Signal> {
    f.service
        .lock()
        .binding
        .as_ref()
        .unwrap()
        .typing
        .as_ref()
        .unwrap()
        .signal
        .clone()
}

fn count(f: &Fixture, action: &str) -> usize {
    f.mock
        .lock()
        .unwrap()
        .calls
        .iter()
        .filter(|call| call["action"] == action)
        .count()
}

async fn reply(f: &Fixture) {
    assert!(
        f.service
            .background_tick(
                "owner",
                "persona",
                "测试群",
                || true,
                |_| async {
                    Ok(json!({"status":"draft","text":"【分身代答】谢谢夸奖！😊"}))
                }
            )
            .await
    );
}

#[tokio::test]
async fn typing_during_generation_defers_and_revalidates_even_after_switching_contacts() {
    for switched in [false, true] {
        let f = open_group_after_long_answer().await;
        let activity = signal(&f);
        let (generated, ready) = oneshot::channel();
        let tick = f.service.background_tick(
            "owner",
            "persona",
            "测试群",
            || true,
            |_| async {
                activity.set(true);
                generated.send(()).unwrap();
                Ok(json!({"status":"draft","text":"【分身代答】谢谢夸奖！😊"}))
            },
        );
        let resume = async {
            ready.await.unwrap();
            assert!(f.service.typing_active());
            assert_eq!(count(&f, "send"), 0);
            if switched {
                f.mock.lock().unwrap().receipt.as_mut().unwrap()["recipient"] = json!("另一联系人");
            }
            activity.set(false);
        };
        let (processed, ()) = tokio::join!(tick, resume);
        assert!(processed);
        assert_eq!(count(&f, "send"), usize::from(!switched));
        if !switched {
            let mock = f.mock.lock().unwrap();
            let sent = mock.calls.iter().find(|p| p["action"] == "send").unwrap();
            assert_eq!(sent["typingEvent"], activity.name);
            assert_eq!(sent["quote"]["bubbleId"], json!([3]));
        }
    }
}

#[tokio::test]
async fn keyboard_interrupt_retries_only_before_side_effects_and_checks_bubbles_again() {
    for outcome in ["clean", "changed", "preview", "unknown"] {
        let f = open_group_after_long_answer().await;
        let (entered, release) = f.gate("send");
        let mut first = json!({"typingDeferred":true,"notSent":true});
        if outcome == "preview" {
            first["manualReview"] = json!(true);
        }
        if outcome == "unknown" {
            first["notSent"] = json!(false);
        }
        let success = f.mock.lock().unwrap().send_receipt.replace(first);
        let interrupted = async {
            entered.await.unwrap();
            let mut mock = f.mock.lock().unwrap();
            mock.send_receipt = success;
            if outcome == "changed" {
                mock.receipt.as_mut().unwrap()["bubbleIds"] = json!([[2], [9]]);
            }
            release.send(()).unwrap();
        };
        timeout(Duration::from_secs(3), async {
            tokio::join!(reply(&f), interrupted)
        })
        .await
        .unwrap();
        assert_eq!(count(&f, "send"), if outcome == "clean" { 2 } else { 1 });
        assert_eq!(
            f.service.view("owner", "persona")["backgroundDrafts"]["测试群"]["status"],
            match outcome {
                "clean" => "sent",
                "unknown" => "send-unverified",
                _ => "draft-not-sent",
            }
        );
    }
}

#[tokio::test]
async fn revoke_during_typing_cancels_pending_reply() {
    let f = open_group_after_long_answer().await;
    let activity = signal(&f);
    let (generated, ready) = oneshot::channel();
    let tick = f.service.background_tick(
        "owner",
        "persona",
        "测试群",
        || true,
        |_| async {
            activity.set(true);
            generated.send(()).unwrap();
            Ok(json!({"status":"draft","text":"不能发送"}))
        },
    );
    let revoke = async {
        ready.await.unwrap();
        f.action(json!({"action":"revoke-windows-send"}))
            .await
            .unwrap();
    };
    timeout(Duration::from_secs(3), async { tokio::join!(tick, revoke) })
        .await
        .unwrap();
    assert_eq!(count(&f, "send"), 0);
    assert!(f.service.lock().pending.is_none());
}

#[tokio::test]
async fn manual_send_and_unbind_are_independent_of_keyboard_guard() {
    let f = Fixture::hidden_poll_fixture().await;
    let activity = signal(&f);
    activity.set(true);
    f.send(true).await.unwrap();
    assert!(f
        .mock
        .lock()
        .unwrap()
        .calls
        .iter()
        .all(|p| p.get("typingEvent").is_none()));
    f.action(json!({"action":"unbind"})).await.unwrap();
    assert!(!f.service.typing_active());
}

#[tokio::test]
async fn disable_while_waiting_to_wake_drops_the_notification_without_activating_wechat() {
    let f = Fixture::hidden_poll_fixture().await;
    let activity = signal(&f);
    activity.set(true);
    let wait = f.poll_hidden_without_question("测试联系人", json!({"attentionId":1}));
    let disable = async {
        while !f
            .service
            .lock()
            .pending
            .as_ref()
            .is_some_and(|p| p.waiting_for_keyboard)
        {
            tokio::task::yield_now().await;
        }
        f.action(json!({"action":"set-auto-reply","settings":{
            "enabled":false,"contacts":["测试联系人"],"groups":["测试群"]
        }}))
        .await
        .unwrap();
    };
    let (wakes, ()) = timeout(Duration::from_secs(3), async {
        tokio::join!(wait, disable)
    })
    .await
    .unwrap();
    assert_eq!(wakes, 0);
    assert!(!f.service.typing_active());
    assert!(f.service.background_targets().is_none());
}

#[tokio::test]
async fn typing_after_alert_defers_wake_and_preserves_its_single_use() {
    let f = Fixture::hidden_poll_fixture().await;
    let activity = signal(&f);
    let (entered, release) = f.gate("observe-private-state");
    let wait = f.poll_hidden_without_question("测试联系人", json!({"attentionId":1}));
    let keyboard = async {
        entered.await.unwrap();
        activity.set(true);
        release.send(()).unwrap();
        while !f
            .service
            .lock()
            .pending
            .as_ref()
            .is_some_and(|p| p.waiting_for_keyboard)
        {
            tokio::task::yield_now().await;
        }
        assert_eq!(count(&f, "wake-window"), 0);
        activity.set(false);
    };
    let (wakes, ()) = timeout(Duration::from_secs(3), async {
        tokio::join!(wait, keyboard)
    })
    .await
    .unwrap();
    assert_eq!(wakes, 1);
    assert!(f
        .mock
        .lock()
        .unwrap()
        .calls
        .iter()
        .any(|p| p["action"] == "wake-window" && p["typingEvent"] == activity.name));
    // The fixture counts every wake in its call log, not just this poll.
    f.mock.lock().unwrap().calls.clear();
    assert_eq!(
        f.poll_hidden_without_question("测试联系人", json!({"attentionId":1}))
            .await,
        0
    );
}

#[tokio::test]
async fn native_script_observes_named_keyboard_event_before_resolving_any_window() {
    // This is deliberately an invalid grant, not an interactive WeChat test.
    if !wechat_native::available() {
        return;
    }
    let m = typing::Monitor::simulated().unwrap();
    m.signal.set(true);
    let value = wechat_native::request(json!({"action":"wake-window","window":{},
        "typingEvent":m.signal.name}))
    .await
    .unwrap();
    assert!(typing::deferred(&value));
    assert_ne!(value["manualReview"], true);
}

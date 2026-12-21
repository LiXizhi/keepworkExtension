use super::{prepare_locomotion_mode, supported_name, Command, LocomotionMode};

#[test]
fn wifi_reconnect_matches_exact_name_or_ip_only_when_name_is_unknown() {
    use super::{wifi_reconnect_matches, SavedWifiRobot, WifiRobotDevice};
    let device = |name: &str, ip: &str| WifiRobotDevice {
        name: name.into(),
        host: ip.into(),
        perception_ip: ip.into(),
        motion_ip: None,
    };
    let named = SavedWifiRobot {
        name: Some("NTX-Target".into()),
        ip: "192.168.1.50".into(),
    };
    assert!(wifi_reconnect_matches(&named, &device("ntx-target", "192.168.1.77")));
    assert!(!wifi_reconnect_matches(&named, &device("NTX-Other", "192.168.1.50")));
    assert!(!wifi_reconnect_matches(&named, &device("NTX-Target-Backup", "192.168.1.50")));

    let unnamed = SavedWifiRobot {
        name: None,
        ip: "192.168.1.50".into(),
    };
    assert!(wifi_reconnect_matches(&unnamed, &device("NTX-Renamed", "192.168.1.50")));
    assert!(!wifi_reconnect_matches(&unnamed, &device("NTX-Renamed", "192.168.1.51")));
}

#[test]
fn only_the_session_that_sent_the_posture_can_use_a_fresh_ready_status() {
    use super::{ensure_ready_for_posture, needs_voice_status};
    let (_first, first) = tokio::sync::watch::channel(false);
    let (_new, new) = tokio::sync::watch::channel(false);
    assert_eq!(
        needs_voice_status(false, true, false, None, &first),
        Ok(false)
    );
    assert_eq!(
        needs_voice_status(false, false, false, Some(&first), &first),
        Ok(true)
    );
    assert!(needs_voice_status(true, true, false, Some(&first), &first).is_err());
    assert!(needs_voice_status(false, false, false, None, &first).is_err());
    assert!(needs_voice_status(false, false, false, Some(&first), &new).is_err());
    for code in [1, 2, 3] {
        assert!(ensure_ready_for_posture(Some(code)).is_ok());
    }
    for status in [None, Some(0), Some(26), Some(30), Some(99)] {
        assert!(ensure_ready_for_posture(status).is_err());
    }
}

#[test]
fn first_spoken_gait_requires_fresh_ready_status_and_no_motion() {
    use super::needs_voice_status;
    let (_tx, session) = tokio::sync::watch::channel(false);
    assert_eq!(
        needs_voice_status(false, false, true, None, &session),
        Ok(true)
    );
    assert!(needs_voice_status(true, false, true, None, &session).is_err());
}

#[test]
fn gait_status_rechecks_transitions_and_failed_reads_without_confirming_cached_status() {
    use super::{confirm_gait, retry_gait_status, CLOSED, PERMISSION, TIMED_OUT};

    // A timeout can leave an old Walk status visible in the snapshot.
    assert!(retry_gait_status(&Err(TIMED_OUT.into()), Some(2), false));
    assert!(!retry_gait_status(&Ok(()), Some(1), false));
    assert!(retry_gait_status(&Ok(()), Some(1), true));
    for code in [0, 2, 3, 26, 30, -1] {
        assert!(!retry_gait_status(&Ok(()), Some(code), true));
    }
    assert!(!retry_gait_status(&Ok(()), None, true));
    for error in [CLOSED, PERMISSION] {
        assert!(!retry_gait_status(&Err(error.into()), Some(1), true));
    }
    let mut mode = Some(LocomotionMode::Walk);
    let mut confirmed = false;
    assert!(confirm_gait(&mut mode, &mut confirmed, Err(TIMED_OUT.into())).is_err());
    assert_eq!(mode, None);
    assert!(!confirmed);
}

#[test]
fn unconfirmed_spoken_gait_allows_another_utterance_but_never_a_step() {
    use super::{confirm_gait, needs_voice_status};
    let (_tx, session) = tokio::sync::watch::channel(false);
    for (matched, status) in [
        (false, Ok(())),
        (false, Err("读取超时".to_owned())),
        (true, Err("会话已失效".to_owned())),
    ] {
        let mut mode = Some(LocomotionMode::Run);
        let mut confirmed = matched;
        assert!(confirm_gait(&mut mode, &mut confirmed, status).is_err());
        assert!(!confirmed);
        assert_eq!(mode, None);
        assert!(prepare_locomotion_mode(
            &mut mode,
            &Command::Move {
                vx: 40,
                vy: 0,
                vyaw: 0
            }
        )
        .is_err());
        assert_eq!(
            needs_voice_status(false, confirmed, false, Some(&session), &session),
            Ok(true)
        );
    }
    let mut mode = Some(LocomotionMode::Walk);
    let mut confirmed = true;
    assert!(confirm_gait(&mut mode, &mut confirmed, Ok(())).is_ok());
    assert_eq!(mode, Some(LocomotionMode::Walk));
    assert!(confirmed);
}

async fn test_wifi_connection(port: u16, lifetime: &mut super::watch::Receiver<()>) -> super::Connection {
    use super::{twin, watch, wifi, Connection, Device, LinkTransport};
    use std::{net::Ipv4Addr, sync::Arc, time::Duration};

    let tcp = wifi::TcpLink::connect_with_options(
        Ipv4Addr::LOCALHOST,
        port,
        Duration::from_secs(10),
        Duration::from_secs(30),
        1,
        Duration::ZERO,
        lifetime,
        watch::Sender::new(twin::Readings::default()),
        None,
        Arc::default(),
        || {},
    )
    .await
    .unwrap();
    Connection {
        device: Device {
            id: "test".into(),
            name: "Bumi".into(),
            rssi: None,
        },
        id: "test-connection".into(),
        attempt_id: None,
        link_lost: Arc::clone(&tcp.link_lost),
        cancel_link_monitor: watch::Sender::new(()),
        transport: LinkTransport::Wifi { tcp },
        last_motion_write: None,
        last_walk_end: None,
        drive_estimate: Default::default(),
        battery: None,
        status: None,
        moving: false,
        motion_owner: None,
        locomotion_mode: None,
        gait_confirmed: false,
        pending_gesture: None,
        voice_posture_owner: None,
        teach_recording: false,
        teach_actions: watch::Sender::new(Arc::from([])),
        teach_saved_at: None,
        audio_files: Vec::new(),
        robot_voice_enabled: None,
    }
}

#[tokio::test]
async fn firmware_wifi_verifies_the_offer_and_power_then_sends_one_update() {
    use super::super::firmware::Phase;
    use super::super::wifi_protocol::{encode_tcp_json, read_tcp_frame};
    use super::{watch, LinkTransport};
    use serde_json::{json, Value};
    use tokio::{io::AsyncWriteExt, net::TcpListener, time::timeout};
    use std::time::Duration;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (finish, done) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let offer = json!({"cmd":"hello","data":{"ota":{
            "current_version":"3.1","server_version":"3.2","has_update":true
        }}});
        for (cmd, reply) in [
            ("hello", offer.clone()),
            ("hello", offer.clone()),
            ("get_status", json!({"cmd":"status","data":{"status":2}})),
            ("get_battery", json!({"cmd":"battery","data":{"battery_percent":12}})),
            ("hello", offer),
            ("get_status", json!({"cmd":"status","data":{"status":2}})),
            ("get_battery", json!({"cmd":"battery","data":{"battery_percent":75}})),
            ("ota_update", json!({"cmd":"ota_report","data":{"status":3,"progress":100}})),
        ] {
            let frame = read_tcp_frame(&mut socket).await.unwrap();
            assert_eq!(serde_json::from_slice::<Value>(&frame.payload).unwrap(), json!({"cmd":cmd}));
            socket.write_all(&encode_tcp_json(&reply).unwrap().0).await.unwrap();
        }
        done.await.unwrap();
        let success = json!({"cmd":"ota_report","data":{"status":4}});
        socket.write_all(&encode_tcp_json(&success).unwrap().0).await.unwrap();
        assert!(read_tcp_frame(&mut socket).await.is_err());
    });
    let (_owner, mut lifetime) = watch::channel(());
    let mut connection = test_wifi_connection(port, &mut lifetime).await;
    let LinkTransport::Wifi { tcp } = &connection.transport else { unreachable!() };
    let mut state = tcp.firmware.subscribe();
    let wait = Duration::from_secs(3);
    timeout(wait, state.wait_for(|s| s.has_update == Some(true))).await.unwrap().unwrap();
    let versions = Some(("3.1", "3.2"));
    let id = "test-connection";
    assert!(connection.firmware_action("old", versions, &mut lifetime, None).await.is_err());
    connection.moving = true;
    assert!(connection.firmware_action(id, versions, &mut lifetime, None).await.is_err());
    connection.moving = false;
    assert!(connection.firmware_action(id, versions, &mut lifetime, None).await.unwrap_err().contains("30%"));
    connection.firmware_action(id, versions, &mut lifetime, None).await.unwrap();
    timeout(wait, state.wait_for(|s| s.phase == Phase::Installing)).await.unwrap().unwrap();
    assert!(connection.firmware_action(id, versions, &mut lifetime, None).await.is_err());
    assert!(connection.send(Command::Walk, &mut lifetime, None, None).await.is_err());
    finish.send(()).unwrap();
    timeout(wait, state.wait_for(|s| s.phase == Phase::Succeeded)).await.unwrap().unwrap();
    let LinkTransport::Wifi { tcp } = connection.transport else { unreachable!() };
    tcp.close().await;
    timeout(wait, server).await.unwrap().unwrap();
}

#[tokio::test]
async fn robot_voice_wifi_writes_once_before_reading_even_when_status_is_unknown() {
    use super::super::wifi_protocol::{encode_tcp_json, read_tcp_frame, TCP_MSG_TYPE_TXT};
    use super::{watch, LinkTransport};
    use serde_json::{json, Value};
    use std::time::Duration;
    use tokio::{io::AsyncWriteExt, net::TcpListener, time::timeout};

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        for (expected, reply) in [
            (json!({"cmd":"hello"}), None),
            (json!({"cmd":"set_bumi_voice_enabled","data":{"internal_capture_audio_data_to_agent_enable":false}}), None),
            // As on the live robot, ordinary status traffic does not confirm the voice setting.
            (json!({"cmd":"get_bumi_voice_enabled"}), Some(json!({"cmd":"status","data":{"status":2}}))),
            // A subsequent manual read must not repeat SET.
            (json!({"cmd":"get_bumi_voice_enabled"}), Some(json!({
                "cmd":"bumi_voice_enabled","data":{"internal_capture_audio_data_to_agent_enable":false}
            }))),
        ] {
            let frame = read_tcp_frame(&mut socket).await.unwrap();
            assert_eq!(frame.msg_type, TCP_MSG_TYPE_TXT);
            assert_eq!(serde_json::from_slice::<Value>(&frame.payload).unwrap(), expected);
            if let Some(reply) = reply {
                socket.write_all(&encode_tcp_json(&reply).unwrap().0).await.unwrap();
            }
        }
        assert!(read_tcp_frame(&mut socket).await.is_err());
    });
    let (_owner, mut lifetime) = watch::channel(());
    let mut connection = test_wifi_connection(port, &mut lifetime).await;
    connection.update_robot_voice(Some(false), &mut lifetime, None).await.unwrap();
    assert_eq!(connection.robot_voice_enabled, None);
    connection.update_robot_voice(None, &mut lifetime, None).await.unwrap();
    assert_eq!(connection.robot_voice_enabled, Some(false));
    let LinkTransport::Wifi { tcp } = connection.transport else { unreachable!() };
    tcp.close().await;
    timeout(Duration::from_secs(2), server).await.unwrap().unwrap();
}

#[tokio::test]
async fn default_walk_waits_for_ready_and_confirms_the_new_gait_without_motion() {
    use super::super::wifi_protocol::{encode_tcp_json, read_tcp_frame};
    use super::{twin, watch, LinkTransport};
    use serde_json::{json, Value};
    use std::{net::Ipv4Addr, time::Duration};
    use tokio::{io::AsyncWriteExt, net::TcpListener, time::timeout};

    for (initial, after_walk, confirmed) in [
        (&[0, 0, 1][..], &[1, 1, 2][..], true),
        (&[3][..], &[3, 1, 2][..], true),
        (&[2][..], &[][..], true),
        (&[0, 26][..], &[][..], false),
        (&[30][..], &[][..], false),
        (&[99][..], &[][..], false),
        (&[0, 0, 0, 0][..], &[][..], false),
        (&[1][..], &[26][..], false),
        (&[1][..], &[1, 1, 1, 1, 1][..], false),
    ] {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let steps = [("hello", None)]
            .into_iter()
            .chain(initial.iter().map(|&status| ("get_status", Some(status))))
            .chain((!after_walk.is_empty()).then_some(("walk", None)))
            .chain(
                after_walk
                    .iter()
                    .map(|&status| ("get_status", Some(status))),
            )
            .collect::<Vec<_>>();
        let mut steps = steps;
        let gestures = initial == [2];
        if gestures {
            // Forward -> release -> menu zero -> one wave on the first selection.
            steps.extend([("move", None), ("move", None), ("move", None), ("get_status", Some(2))]);
            // Console wave, then a menu wave that is cancelled before writing.
            steps.extend([("motion", None), ("get_status", Some(2))]);
            for code in [2, 3, 0] {
                steps.push(("get_status", Some(2)));
                steps.extend([("motion", None), ("move", None), ("get_status", Some(1)), ("get_status", Some(code))]);
            }
            // One native menu write per confirmation. Only the status query
            // should reach the wire for a protected robot.
            steps.push(("get_status", Some(26)));
            steps.extend([("get_status", Some(2)), ("hand_shake", None)]);
            // A stale gait reply, then the real handshake mode.
            steps.extend([("get_status", Some(2)), ("get_status", Some(9))]);
            // Recovery, settling, recheck, one cheer.
            steps.extend([("get_status", Some(2)), ("get_status", Some(2)), ("cheer", None)]);
            // A second selection during recovery may only read, never write.
            steps.extend([("get_status", Some(1)); 5]);
            steps.extend([("get_status", Some(2)), ("get_status", Some(2)), ("wave_hand", None)]);
            steps.push(("get_status", Some(8)));
            steps.extend([("get_status", Some(2)), ("get_status", Some(2)), ("dance", None)]);
            steps.push(("get_status", Some(26)));
            // No confirmation for one second. Recheck the gait, write the
            // same wave once, then receive its start on the second attempt.
            steps.extend([("get_status", Some(2)), ("wave_hand", None)]);
            steps.extend([("get_status", Some(2)); 5]);
            steps.extend([("wave_hand", None), ("get_status", Some(8))]);
            // A late handshake at the final check must prevent the retry.
            steps.extend([("get_status", Some(2)), ("get_status", Some(2)), ("hand_shake", None)]);
            steps.extend([("get_status", Some(1)); 4]);
            steps.push(("get_status", Some(9)));
            // No third write even if both attempts only see ready.
            steps.extend([("get_status", Some(2)), ("get_status", Some(2)), ("cheer", None)]);
            steps.extend([("get_status", Some(1)); 5]);
            steps.push(("cheer", None));
            steps.extend([("get_status", Some(1)); 5]);
            // The last query reaches a robot that has gone silent. No
            // second dance is allowed without rechecking the current pose.
            steps.extend([("get_status", Some(2)), ("get_status", Some(2)), ("dance", None)]);
            steps.extend([("get_status", Some(3)); 4]);
            steps.push(("get_status", None));
        }
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut console_wave = None;
            let mut first_move = true;
            for (command, status) in steps {
                let frame = read_tcp_frame(&mut socket).await.unwrap();
                let request: Value = serde_json::from_slice(&frame.payload).unwrap();
                if matches!(command, "hand_shake" | "cheer" | "wave_hand") {
                    assert_eq!(request, json!({"cmd":"motion","data":{"motion_id":command}}));
                    continue;
                }
                assert_eq!(request["cmd"], command);
                if command == "motion" {
                    assert_eq!(request["data"]["motion_id"], "wave_hand");
                    if let Some(ref expected) = console_wave {
                        assert_eq!(&request, expected);
                    } else {
                        console_wave = Some(request.clone());
                    }
                }
                if command == "move" {
                    for axis in ["vx", "vy", "vyaw"] {
                        let value = request["data"][axis].as_f64().unwrap();
                        if first_move && axis == "vx" { assert!(value > 0.0); } else { assert_eq!(value, 0.0); }
                    }
                    first_move = false;
                }
                if let Some(status) = status {
                    let (packet, _) =
                        encode_tcp_json(&json!({"cmd": "status", "data": {"status": status}}))
                            .unwrap();
                    socket.write_all(&packet).await.unwrap();
                }
            }
            assert!(read_tcp_frame(&mut socket).await.is_err());
        });
        let (_owner, mut lifetime) = watch::channel(());
        let mut connection = test_wifi_connection(port, &mut lifetime).await;

        let result = connection.select_default_walk(&mut lifetime).await;
        assert_eq!(result.is_ok(), confirmed, "{initial:?} -> {after_walk:?}");
        assert_eq!(connection.gait_confirmed, confirmed);
        assert_eq!(
            connection.locomotion_mode,
            confirmed.then_some(LocomotionMode::Walk)
        );
        assert!(!connection.moving);
        if gestures {
            connection.send(Command::Move { vx: 64, vy: 0, vyaw: 0 }, &mut lifetime, None, Some(1)).await.unwrap();
            connection.send(Command::STOP, &mut lifetime, None, None).await.unwrap();
            let stopped = connection.last_walk_end.unwrap();
            connection.send(Command::STOP, &mut lifetime, None, None).await.unwrap();
            assert_eq!(connection.last_walk_end, Some(stopped));
            connection.check_menu_status(&mut lifetime, None, || Ok(())).await.unwrap();
            let button: Command = serde_json::from_value(json!({"action":"wave"})).unwrap();
            connection.send_operator_command(button, &mut lifetime, None, None, || Ok(())).await.unwrap();
            connection.check_menu_status(&mut lifetime, None, || Ok(())).await.unwrap();
            let cancelled = connection.send_operator_command(Command::Wave, &mut lifetime, None, None, || Err("stop".into())).await;
            assert_eq!(cancelled, Err("stop".to_owned()));
            for mode in [Some(LocomotionMode::Walk), Some(LocomotionMode::Run), None] {
                connection.check_menu_status(&mut lifetime, None, || Ok(())).await.unwrap();
                connection.send_operator_command(Command::Wave, &mut lifetime, None, None, || Ok(())).await.unwrap();
                connection.pending_gesture = Some(std::time::Instant::now());
                connection.send(Command::STOP, &mut lifetime, None, None).await.unwrap();
                // The stale pre-wave status and the zero write cannot authorize movement.
                assert!(!connection.gait_confirmed);
                assert_eq!(connection.locomotion_mode, None);
                connection.send(Command::Status, &mut lifetime, None, None).await.unwrap();
                assert_eq!(connection.status, Some(1));
                assert!(!connection.gait_confirmed);
                connection.pending_gesture = Some(std::time::Instant::now() - Duration::from_secs(1));
                connection.send(Command::Status, &mut lifetime, None, None).await.unwrap();
                assert_eq!(connection.gait_confirmed, mode.is_some());
                assert_eq!(connection.locomotion_mode, mode);
                assert!(connection.pending_gesture.is_none());
                assert!(!connection.moving);
            }
            let link = super::BumiLink {
                id: connection.id.clone(),
                device_name: connection.device.name.clone(),
                window: lifetime.clone(),
                disconnected: connection.cancel_link_monitor.subscribe(),
                lost: connection.link_lost.clone(),
                teach_actions: connection.teach_actions.subscribe(),
            };
            let core = super::Control::default();
            {
                let mut radio = core.bluetooth.lock().await;
                radio.owner = Some(lifetime.clone());
                radio.connection = Some(connection);
            }
            // New input during lock contention must cancel before even a status query.
            let held = core.bluetooth.lock().await;
            let cancelled = std::cell::Cell::new(false);
            let pending = core.menu_posture(None, &link, Command::Cheer, || {
                if cancelled.get() { Err("cancelled".into()) } else { Ok(()) }
            });
            let interrupt = async {
                tokio::task::yield_now().await;
                cancelled.set(true);
                drop(held);
            };
            let (result, _) = tokio::join!(pending, interrupt);
            assert_eq!(result.unwrap_err(), "cancelled");
            let protected = core.menu_posture(None, &link, Command::Wave, || Ok(())).await;
            assert!(protected.unwrap_err().contains("26"));
            let stopped = std::time::Instant::now();
            let mut radio = core.bluetooth.lock().await;
            radio.connection.as_mut().unwrap().last_walk_end = Some(stopped);
            // Simulate the previous gait refresh holding the transport beyond
            // the old 350 ms timeout. It must be free during the settling wait.
            let release = async {
                tokio::time::sleep(Duration::from_millis(450)).await;
                drop(radio);
                tokio::time::sleep(Duration::from_millis(40)).await;
                assert!(core.bluetooth.try_lock().is_ok());
            };
            let handshake = core.menu_posture(None, &link, Command::Handshake, || Ok(()));
            let (_, sent) = tokio::join!(release, handshake);
            let stamp = sent.unwrap();
            assert!(stamp.duration_since(stopped) >= Duration::from_millis(700));
            use super::super::teacher::confirm_menu_action;
            let rev = crate::remote_voice::teacher_keys::stop_revision();
            let (last, observed) = confirm_menu_action(&core, None, &link, stamp, rev, &Command::Handshake, || Ok(())).await.unwrap();
            assert_eq!(last, stamp);
            assert!(observed.matches(&Command::Handshake));
            assert!(!observed.matches(&Command::Wave));
            {
                let mut radio = core.bluetooth.lock().await;
                let connection = radio.connection.as_mut().unwrap();
                assert_eq!(connection.pending_gesture, Some(stamp));
                assert!(!connection.gait_confirmed);
                connection.pending_gesture = Some(stamp - Duration::from_secs(1));
            }
            let before_cheer = std::time::Instant::now();
            let cheer = core.menu_posture(None, &link, Command::Cheer, || Ok(())).await.unwrap();
            assert!(cheer.duration_since(before_cheer) >= Duration::from_millis(700));
            let blocked = core.menu_posture(None, &link, Command::Wave, || Ok(())).await;
            assert!(blocked.unwrap_err().contains("上一动作"));
            assert_eq!(core.bluetooth.lock().await.pending_gesture(), Some(cheer));
            let wave = core.menu_posture(None, &link, Command::Wave, || Ok(())).await.unwrap();
            assert!(confirm_menu_action(&core, None, &link, wave, rev, &Command::Wave, || Err("stop".into())).await.is_err());
            let (last, observed) = confirm_menu_action(&core, None, &link, wave, rev, &Command::Wave, || Ok(())).await.unwrap();
            assert_eq!(last, wave);
            assert!(observed.matches(&Command::Wave));
            core.bluetooth.lock().await.connection.as_mut().unwrap().pending_gesture = Some(wave - Duration::from_secs(1));
            let dance = core.menu_posture(None, &link, Command::Dance, || Ok(())).await.unwrap();
            let (last, protected) = confirm_menu_action(&core, None, &link, dance, rev, &Command::Dance, || Ok(())).await.unwrap();
            assert_eq!(last, dance);
            assert_eq!(protected.status, Some(26));
            assert!(!protected.matches(&Command::Dance));
            assert!(core.bluetooth.lock().await.pending_gesture().is_none());
            for (command, retry, confirmed) in [
                (Command::Wave, true, true),
                (Command::Handshake, false, true),
                (Command::Cheer, true, false),
                (Command::Dance, false, false),
            ] {
                let stamp = core.menu_posture(None, &link, command.clone(), || Ok(())).await.unwrap();
                let (last, observed) = confirm_menu_action(&core, None, &link, stamp, rev, &command, || Ok(())).await.unwrap();
                assert_eq!(last != stamp, retry);
                if retry { assert!(last.duration_since(stamp) >= Duration::from_secs(1)); }
                assert_eq!(observed.matches(&command), confirmed);
                if matches!(command, Command::Dance) { assert_eq!(observed.status, None); }
                let mut radio = core.bluetooth.lock().await;
                assert_eq!(radio.pending_gesture(), Some(last));
                radio.connection.as_mut().unwrap().pending_gesture = Some(last - Duration::from_secs(1));
            }
            // Both a manual override during the wait and a passive start
            // notification between queries must leave the wire untouched.
            let stamp = core.bluetooth.lock().await.mark_gesture().unwrap();
            let cancelled = std::cell::Cell::new(false);
            let check = confirm_menu_action(&core, None, &link, stamp, rev, &Command::Wave, || {
                if cancelled.get() { Err("stop".into()) } else { Ok(()) }
            });
            let interrupt = async {
                tokio::task::yield_now().await;
                cancelled.set(true);
            };
            let (result, _) = tokio::join!(check, interrupt);
            assert!(matches!(result, Err(reason) if reason == "stop"));
            let (notifications, readings) = watch::channel(twin::Readings::default());
            *core.twin.lock().unwrap() = Some(twin::Source {
                link: link.clone(), readings, drive: Default::default(),
            });
            notifications.send_modify(|state| {
                state.set_status(8);
                state.set_status(2);
            });
            let (last, observed) = confirm_menu_action(&core, None, &link, stamp, rev, &Command::Wave, || Ok(())).await.unwrap();
            assert_eq!(last, stamp);
            assert!(observed.matches(&Command::Wave));
            connection = core.bluetooth.lock().await.connection.take().unwrap();
        }
        let LinkTransport::Wifi { tcp } = connection.transport else {
            unreachable!()
        };
        assert!(tcp.is_live());
        tcp.close().await;
        timeout(Duration::from_secs(2), server)
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn battery_query_distinguishes_silence_other_notifications_and_invalid_readings() {
    use super::{query_reading, Reading, ValueNotification, NOTIFY, SERVICE};
    use futures_util::{stream, StreamExt};

    let status = vec![0x55, 0xaa, 6, 0x51, 2, 6];
    let invalid = vec![0x55, 0xaa, 6, 0x26, 255, 6];
    let extended = vec![0x55, 0xaa, 7, 0x26, 83, 42, 7];
    let (_owner, mut lifetime) = tokio::sync::watch::channel(());
    for (frames, expected) in [
        (vec![], Err("未收到 Bumi 的蓝牙通知")),
        (vec![status.clone()], Err("已收到蓝牙通知")),
        (vec![invalid.clone(), status.clone()], Err("255 超出")),
        (vec![status, invalid, extended], Ok(Reading::Battery(83))),
    ] {
        let notifications = stream::iter(frames.into_iter().map(|value| ValueNotification {
            uuid: NOTIFY,
            service_uuid: SERVICE,
            value,
        }))
        .chain(stream::pending());
        let result = query_reading(notifications, &Command::Battery, &mut lifetime).await;
        match expected {
            Ok(reading) => assert_eq!(result, Ok(reading)),
            Err(message) => assert!(result.unwrap_err().contains(message)),
        }
    }
}

#[tokio::test]
async fn cancel_interrupts_a_pending_bluetooth_operation() {
    use super::super::ConnectionAttempts;
    use futures_util::FutureExt;

    let mut attempts = ConnectionAttempts::default();
    let mut lifetime = attempts.start("scanning").unwrap();
    let work = super::during(
        &mut lifetime,
        20,
        std::future::pending::<Result<(), String>>(),
    );
    tokio::pin!(work);
    assert!(work.as_mut().now_or_never().is_none());
    attempts.cancel("scanning");
    assert!(work.await.is_err());
}

#[tokio::test]
async fn disconnect_latches_for_the_selected_robot_even_if_it_reconnects() {
    use super::{wait_for_link_loss, CentralEvent, PeripheralId};
    use futures_util::{stream, FutureExt, StreamExt};
    #[cfg(target_os = "macos")]
    fn id(value: u8) -> PeripheralId {
        uuid::Uuid::from_bytes([value; 16]).into()
    }
    #[cfg(windows)]
    fn id(value: u8) -> PeripheralId {
        btleplug::api::BDAddr::from([value; 6]).into()
    }
    let selected = id(1);
    let (cancel, rx) = tokio::sync::watch::channel(());
    let other = stream::iter([CentralEvent::DeviceDisconnected(id(2))]).chain(stream::pending());
    assert!(wait_for_link_loss(other, rx.clone(), selected.clone())
        .now_or_never()
        .is_none());
    let reconnected = [
        CentralEvent::DeviceDisconnected(selected.clone()),
        CentralEvent::DeviceConnected(selected.clone()),
    ];
    let same_robot = stream::iter(reconnected).chain(stream::pending());
    assert_eq!(
        wait_for_link_loss(same_robot, rx.clone(), selected.clone()).now_or_never(),
        Some(true)
    );
    assert!(wait_for_link_loss(stream::empty(), rx.clone(), selected.clone()).await);
    drop(cancel);
    assert!(!wait_for_link_loss(stream::empty(), rx, selected).await);
}

#[test]
fn movement_requires_a_successfully_written_gait_and_stop_is_always_available() {
    let mut mode = None;
    let forward = Command::Move {
        vx: 40,
        vyaw: 0,
        vy: 0,
    };
    let left = Command::Move {
        vx: 0,
        vyaw: 0,
        vy: 40,
    };
    let right = Command::Move {
        vx: 0,
        vyaw: 0,
        vy: -40,
    };
    let stop = Command::STOP;
    assert!(prepare_locomotion_mode(&mut mode, &forward).is_err());
    assert!(prepare_locomotion_mode(&mut mode, &left).is_err());
    assert!(prepare_locomotion_mode(&mut mode, &right).is_err());
    assert_eq!(prepare_locomotion_mode(&mut mode, &stop), Ok(None));

    for (command, gait) in [
        (Command::Walk, LocomotionMode::Walk),
        (Command::Run, LocomotionMode::Run),
        (Command::Walk, LocomotionMode::Walk),
    ] {
        let selected = prepare_locomotion_mode(&mut mode, &command).unwrap();
        assert_eq!(mode, None);
        assert!(prepare_locomotion_mode(&mut mode, &forward).is_err());
        mode = selected;
        assert_eq!(mode, Some(gait));
        for command in [&forward, &left, &right, &stop, &Command::Status] {
            assert_eq!(prepare_locomotion_mode(&mut mode, command), Ok(Some(gait)));
            assert_eq!(mode, Some(gait));
        }
    }
    for action in [
        Command::Dance,
        Command::Wave,
        Command::Handshake,
        Command::Cheer,
        Command::StandUp,
        Command::StandToFall,
        Command::StartTeach,
        Command::StopTeach,
        Command::SaveTeach {
            name: "挥臂".into(),
        },
        Command::PlayTeach { id: 1 },
    ] {
        mode = Some(LocomotionMode::Run);
        assert_eq!(prepare_locomotion_mode(&mut mode, &action), Ok(None));
        assert_eq!(mode, None);
        assert!(prepare_locomotion_mode(&mut mode, &forward).is_err());
    }
    mode = Some(LocomotionMode::Walk);
    assert_eq!(
        prepare_locomotion_mode(&mut mode, &Command::TeachList),
        Ok(Some(LocomotionMode::Walk))
    );
    assert_eq!(
        prepare_locomotion_mode(&mut mode, &Command::DeleteTeach { id: 1 }),
        Ok(Some(LocomotionMode::Walk))
    );
    for audio in [
        Command::Speak { text: "你好".into() },
        Command::StopSpeak,
        Command::Volume { percent: 50 },
        Command::AudioList,
        Command::PlayAudio {
            filename: "a.wav".into(),
        },
        Command::StopAudio,
        Command::DeleteAudio {
            filename: "a.wav".into(),
        },
        Command::XmlyPause,
        Command::XmlyStop,
        Command::XmlyNext,
        Command::XmlyPrev,
    ] {
        assert_eq!(
            prepare_locomotion_mode(&mut mode, &audio),
            Ok(Some(LocomotionMode::Walk))
        );
    }
}

#[test]
fn teach_recording_blocks_motion_and_actions_until_stopped() {
    use super::check_teach_recording;

    assert!(check_teach_recording(true, &Command::StopTeach).is_ok());
    assert!(check_teach_recording(
        true,
        &Command::SaveTeach {
            name: "摆臂".into(),
        }
    )
    .is_ok());
    assert!(check_teach_recording(true, &Command::STOP).is_ok());
    assert!(check_teach_recording(true, &Command::Battery).is_ok());
    for blocked in [
        Command::Walk,
        Command::Run,
        Command::Wave,
        Command::StartTeach,
        Command::TeachList,
        Command::PlayTeach { id: 1 },
        Command::DeleteTeach { id: 1 },
        Command::Move {
            vx: 40,
            vyaw: 0,
            vy: 0,
        },
    ] {
        assert!(check_teach_recording(true, &blocked).is_err());
        assert!(check_teach_recording(false, &blocked).is_ok());
    }
}

#[tokio::test(start_paused = true)]
async fn teach_list_query_reassembles_fragments_and_reports_timeouts() {
    use super::{query_teach_list, TeachAction, ValueNotification, NOTIFY, SERVICE};
    use futures_util::{stream, StreamExt};

    fn frame(index: u8, total: u8, chunk: &[u8]) -> ValueNotification {
        let len = (chunk.len() + 7) as u8;
        let mut value = vec![0x55, 0xaa, len, 0x23, index, total];
        value.extend_from_slice(chunk);
        value.push(len);
        ValueNotification {
            uuid: NOTIFY,
            service_uuid: SERVICE,
            value,
        }
    }

    let payload = r#"{"cmd":"teach_list","data":{"1":{"teach_id":1,"teach_name":"招手","teach_duration":6}}}"#.as_bytes();
    let split = payload.len() / 2;
    let (_owner, mut lifetime) = tokio::sync::watch::channel(());
    let good = stream::iter([
        ValueNotification {
            uuid: NOTIFY,
            service_uuid: SERVICE,
            value: vec![0x55, 0xaa, 6, 0x51, 1, 6],
        },
        frame(0, 2, &payload[..split]),
        frame(1, 2, &payload[split..]),
    ])
    .chain(stream::pending());
    assert_eq!(
        query_teach_list(good, &mut lifetime).await.unwrap(),
        vec![TeachAction {
            id: 1,
            name: "招手".into(),
            duration: Some(6),
            time: None,
        }]
    );

    let partial = stream::iter([frame(0, 2, &payload[..split])]).chain(stream::pending());
    assert!(query_teach_list(partial, &mut lifetime)
        .await
        .unwrap_err()
        .contains("部分示教动作列表分片"));

    let silent = stream::pending::<ValueNotification>();
    assert!(query_teach_list(silent, &mut lifetime)
        .await
        .unwrap_err()
        .contains("未收到 Bumi 的蓝牙通知"));
}

#[tokio::test(start_paused = true)]
async fn adapter_initialization_can_outlast_eight_seconds_and_recover_from_an_os_error() {
    use super::*;

    let (_owner, mut lifetime) = watch::channel(());
    let mut bluetooth = Bluetooth::default();
    bluetooth.adapters = Some(
        async {
            sleep(Duration::from_secs(12)).await;
            Err("initialization failed".to_owned())
        }
        .boxed()
        .shared(),
    );
    assert_eq!(
        bluetooth.adapter(&mut lifetime).await.unwrap_err(),
        "initialization failed"
    );
    assert!(bluetooth.adapters.is_none());
}

#[tokio::test]
#[ignore = "requires exactly one nearby Bumi robot and system Bluetooth access"]
async fn live_bumi_first_connection() {
    use super::*;

    let (_owner, mut lifetime) = watch::channel(());
    let mut bluetooth = Bluetooth::default();
    let adapter = bluetooth.adapter(&mut lifetime).await.unwrap();
    let devices = scan(adapter, &mut lifetime).await.unwrap();
    assert_eq!(devices.len(), 1, "expected exactly one Bumi");
    let (device, peripheral, _) = devices.into_iter().next().unwrap();
    if let Ok(name) = std::env::var("BUMI_TEST_NAME") {
        assert_eq!(device.name, name, "refusing to connect to a different Bumi");
    }
    // Confirm a working GATT session without selecting a gait or moving the robot.
    let result: Result<(), String> = async {
        let (tx, write_type, _observer) = open_gatt(&peripheral, &mut lifetime).await?;
        for command in [Command::Battery, Command::Status] {
            let notifications = peripheral.notifications().await.map_err(ble_error)?;
            let frame = protocol::frame(command.clone())?;
            during(
                &mut lifetime,
                3,
                peripheral.write(&tx, &frame, write_type).map(map_error),
            )
            .await?;
            let reading = query_reading(notifications, &command, &mut lifetime).await?;
            println!("{}: {reading:?}", device.name);
        }
        #[cfg(not(windows))]
        if std::env::var_os("BUMI_TEST_VOICE_STATUS").is_some() {
            let notifications = peripheral.notifications().await.map_err(ble_error)?.inspect(|value| {
                if value.uuid == NOTIFY {
                    println!("voice probe rx: {}", hex(&value.value));
                }
            });
            let frame = protocol::frame(Command::GetRobotVoice)?;
            during(
                &mut lifetime,
                3,
                peripheral.write(&tx, &frame, write_type).map(map_error),
            )
            .await?;
            let enabled = query_robot_voice(notifications, &mut lifetime).await?;
            println!("{}: voice enabled = {enabled}", device.name);
        }
        Ok(())
    }
    .await;
    disconnect(&peripheral).await;
    result.unwrap();
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "requires a Bumi connected to Windows over classic Bluetooth with BLE unavailable"]
async fn live_bumi_classic_only_reports_missing_control_link() {
    use super::*;

    let (_owner, mut lifetime) = watch::channel(());
    let mut bluetooth = Bluetooth::default();
    let adapter = bluetooth.adapter(&mut lifetime).await.unwrap();
    match scan(adapter, &mut lifetime).await {
        Err(error) => assert_eq!(error, windows_discovery::CLASSIC_ONLY),
        Ok(devices) => panic!(
            "expected classic-only error, got {} BLE devices",
            devices.len()
        ),
    }
}

/// Diagnose Windows notification delivery without moving the robot: report
/// the current CCCD value, then compare replies to `Status` (0x31)
/// with btleplug's subscription and with an explicit Notify CCCD.
#[cfg(windows)]
#[tokio::test]
#[ignore = "requires exactly one nearby Bumi robot and Windows BLE access; sends Status only"]
async fn live_bumi_windows_cccd_probe() {
    use super::*;
    use windows_discovery::{ControlLink, Subscription};

    let (_owner, mut lifetime) = watch::channel(());
    let mut bluetooth = Bluetooth::default();
    let adapter = bluetooth.adapter(&mut lifetime).await.unwrap();
    let devices = scan(adapter, &mut lifetime).await.unwrap();
    assert_eq!(devices.len(), 1, "expected exactly one Bumi");
    let (device, peripheral, _) = devices.into_iter().next().unwrap();
    println!("probe: device {} ({})", device.name, device.id);
    let address: u64 = peripheral.address().into();
    // btleplug only scans here. The WinRT link owns the GATT session so the
    // probe controls exactly which CCCD value Bumi sees.
    drop(peripheral);

    async fn window(winrt: &mut tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>) -> usize {
        let mut count = 0;
        let deadline = sleep(Duration::from_secs(4));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                _ = &mut deadline => break,
                Some(value) = winrt.recv() => {
                    count += 1;
                    println!("probe:   rx {}", hex(&value));
                }
            }
        }
        count
    }

    let mut link = ControlLink::open(address, SERVICE, NOTIFY).await.unwrap();
    let result: Result<(), String> = async {
        let (notify, indicate) = link.properties()?;
        println!("probe: 061e8f01 properties notify={notify} indicate={indicate}");
        println!("probe: initial CCCD = {:?}", link.read_cccd().await);
        let (sink, mut winrt) = tokio::sync::mpsc::unbounded_channel();
        link.on_value(move |value| {
            let _ = sink.send(value);
        })?;
        let status = protocol::frame(Command::Status)?;
        for subscription in [Subscription::Indicate, Subscription::Notify] {
            if (subscription == Subscription::Indicate && !indicate)
                || (subscription == Subscription::Notify && !notify)
            {
                println!("probe: [{subscription:?}] not offered, skipped");
                continue;
            }
            let written = link.write_cccd(Some(subscription)).await;
            println!(
                "probe: [{subscription:?}] CCCD write {written:?}, read back {:?}",
                link.read_cccd().await
            );
            link.write_without_response(WRITE, &status).await?;
            let count = window(&mut winrt).await;
            println!("probe: [{subscription:?}] Status replies = {count}");
        }
        let _ = link.write_cccd(None).await;
        Ok(())
    }
    .await;
    drop(link);
    result.unwrap();
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "requires a nearby Bumi robot plus BUMI_WIFI_SSID and BUMI_WIFI_PWD env vars"]
async fn live_bumi_wifi_ble_provision_and_control() {
    use super::*;

    let ssid = std::env::var("BUMI_WIFI_SSID")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| wifi::current_wifi_info().ssid)
        .expect("set BUMI_WIFI_SSID or connect Windows to Wi-Fi");
    let password = std::env::var("BUMI_WIFI_PWD").unwrap_or_default();
    let explicit_psk = std::env::var("BUMI_WIFI_PSK").ok();

    let (_owner, mut lifetime) = watch::channel(());
    let mut bluetooth = Bluetooth::default();
    let adapter = bluetooth.adapter(&mut lifetime).await.unwrap();
    let devices = scan(adapter, &mut lifetime).await.unwrap();
    assert!(!devices.is_empty(), "expected at least one Bumi robot");
    let (device, peripheral, _) = devices.into_iter().next().unwrap();
    let psk = explicit_psk.as_deref().or(Some(device.name.as_str()));
    println!("Provisioning {} onto Wi-Fi SSID={ssid:?}", device.name);
    let (ip, udp_name) =
        provision_wifi_over_ble(&device, &peripheral, &ssid, &password, psk, None, &mut lifetime)
            .await
            .unwrap();
    println!("Resolved Bumi IP={ip}, udp_name={udp_name:?}; connecting TCP 8888...");

    let (readings_tx, _readings_rx) = watch::channel(twin::Readings::default());
    let tcp = wifi::TcpLink::connect(
        ip,
        &mut lifetime,
        readings_tx,
        None,
        Arc::new(AtomicBool::new(false)),
        || {},
    )
    .await
    .unwrap();
    let rx = tcp.subscribe();
    tcp.send_command(&Command::Battery, &mut lifetime, None)
        .await
        .unwrap();
    let battery = wifi::TcpLink::query_reading(rx, &Command::Battery, &mut lifetime)
        .await
        .unwrap();
    let rx = tcp.subscribe();
    tcp.send_command(&Command::Status, &mut lifetime, None)
        .await
        .unwrap();
    let status = wifi::TcpLink::query_reading(rx, &Command::Status, &mut lifetime)
        .await
        .unwrap();
    tcp.close().await;
    println!("Live Wi-Fi TCP 8888 verified: battery={battery:?}, status={status:?}");
}

#[test]
fn retryable_ble_connect_errors_cover_transient_unreachable_failures() {
    use super::is_retryable_connect_error;
    assert!(is_retryable_connect_error(&btleplug::Error::NotConnected));
    assert!(is_retryable_connect_error(&btleplug::Error::DeviceNotFound));
    assert!(is_retryable_connect_error(&btleplug::Error::TimedOut(
        std::time::Duration::from_secs(5),
    )));
    assert!(!is_retryable_connect_error(
        &btleplug::Error::PermissionDenied
    ));
}

#[test]
fn matches_the_ntx_prefix_case_insensitively() {
    for name in ["NTX", "ntxa12", "NTXB12CBM2656CB01A0039", "  NtXb01  "] {
        assert!(supported_name(name), "{name}");
    }
    for name in ["Bumi_Pro", "my-NTX-robot", "NT", "小布米", ""] {
        assert!(!supported_name(name), "{name}");
    }
}

#[test]
fn scan_combines_names_by_id_and_retains_either_matching_name() {
    use super::{remember_scan_name, BTreeMap};

    let mut seen = BTreeMap::new();
    remember_scan_name(seen.entry("first").or_default(), Some("NTX"), Some("Robot"));
    assert_eq!(seen["first"].as_deref(), Some("NTX"));
    remember_scan_name(
        seen.entry("first").or_default(),
        Some("Robot"),
        Some("NTXB01"),
    );
    remember_scan_name(seen.entry("first").or_default(), Some("NTX"), None);
    remember_scan_name(seen.entry("first").or_default(), Some("Other"), None);
    assert_eq!(seen["first"].as_deref(), Some("NTXB01"));
    assert_eq!(seen.len(), 1);

    remember_scan_name(
        seen.entry("second").or_default(),
        Some("NTX"),
        Some("NTXB01"),
    );
    assert_eq!(seen["second"].as_deref(), Some("NTXB01"));
    assert_eq!(seen.len(), 2);
}

#[test]
fn robot_voice_readback_depends_on_platform_and_transport() {
    use super::{robot_voice_write_only, TransportKind};
    assert!(!robot_voice_write_only(TransportKind::Wifi));
    assert_eq!(robot_voice_write_only(TransportKind::Ble), cfg!(windows));
}

//! Native fake DWS/Lark CLI for the wire tests, including Windows CreateProcess.
use std::{env, ffi::OsStr, fs, io::Write, path::Path, thread, time::Duration};

// Opt-in only. Login remembers a second enterprise without switching the CLI
// default. Per-consumer files let the test deliver events to the real child
// process that the daemon chose for a particular --profile.
fn multi_enterprise(args: &[String], command: &str, subcommand: &str) {
    let profile = args
        .windows(2)
        .find(|args| args[0] == "--profile")
        .map(|args| args[1].as_str());
    if (command, subcommand) == ("auth", "login") {
        fs::write(".dws-last-login", profile.unwrap_or("new")).unwrap();
        if Path::new(".dws-cancel").exists() {
            eprintln!("private-fixture-detail");
            std::process::exit(1);
        }
        if profile.is_none() {
            fs::write(".dws-second", "authorized").unwrap();
        }
        println!("private-fixture-detail");
        return;
    }
    let has_second = Path::new(".dws-second").exists();
    if (command, subcommand) == ("profile", "list") {
        let second = if has_second {
            r#",{"corpId":"corp2","userId":"user2","corpName":"Beta","userName":"Tester","isCurrent":false}"#
        } else {
            ""
        };
        println!(r#"{{"currentProfile":"corp1:user1","profiles":[{{"corpId":"corp1","userId":"user1","corpName":"Acme","userName":"Tester","isCurrent":true}}{second}]}}"#);
        return;
    }
    let n = match profile {
        Some("corp1:user1") => 1,
        Some("corp2:user2") if has_second => 2,
        _ => panic!("missing or unknown --profile"),
    };
    match (command, subcommand) {
        ("event", "status") if n == 2 && Path::new(".dws-stale").exists() => {
            println!(
                r#"{{"identity":{{"corpId":"corp2","userId":"user2","openDingTalkId":"oid-2"}},"bus":{{"live":{{"consumers":[]}}}},"subscriptions":[{{"subscribe_id":"stale-2","event_key":"user_im_message_receive_at","status":"active"}}]}}"#
            );
        }
        ("event", "stop") if n == 2 && args[2] == "stale-2" => {
            fs::remove_file(".dws-stale").unwrap();
            println!("{{}}");
        }
        ("event", "status") if Path::new(".dws-thread-page.json").exists() => {
            println!(r#"{{"identity":{{"corpId":"corp{n}","userId":"user{n}","openDingTalkId":"oid-{n}","corp_id":"corp{n}","user_id":"user{n}","open_dingtalk_id":"oid-{n}"}},"bus":{{"live":{{"consumers":[]}}}},"subscriptions":[]}}"#);
        }
        ("chat", "+chat-messages") if Path::new(".dws-thread-page.json").exists() => {
            fs::write(".dws-thread-called", "1").unwrap();
            assert_eq!(n, 1);
            let arg = |flag: &str| args.windows(2).find(|p| p[0] == flag).map(|p| p[1].as_str());
            assert_eq!(
                arg("--group").or(arg("--conversation-id")).or(arg("--open-conversation-id")),
                Some("cid1")
            );
            assert_eq!(arg("--limit"), Some("50"));
            assert!(args.iter().any(|a| a == "--no-reactions"));
            assert!(!args.iter().any(|a| a == "--page-all" || a == "--download-resources"));
            println!("{}", fs::read_to_string(".dws-thread-page.json").unwrap());
        }
        ("chat", "message") if Path::new(".dws-thread-page.json").exists() => {
            assert_eq!(args[2], "list-all");
            println!(r#"{{"success":true,"result":{{"conversationMessagesList":[],"hasMore":false}}}}"#);
        }
        ("event", "status") => {
            println!(r#"{{"identity":{{"corpId":"corp{n}","userId":"user{n}","openDingTalkId":"oid-{n}"}},"bus":{{"live":{{"consumers":[]}}}},"subscriptions":[]}}"#);
        }
        ("chat", "+chat-search") => {
            println!(r#"[{{"openConversationId":"cid{n}","name":"Group {n}"}}]"#);
        }
        ("event", "consume") => {
            let primary = args.iter().any(|a| a == "user_im_message_receive_at");
            if primary {
                fs::write(format!(".dws-pid-{n}"), std::process::id().to_string()).unwrap();
            }
            let input = format!(".dws-events-{n}");
            eprintln!("[event] ready");
            let mut out = std::io::stdout().lock();
            while out.write_all(b"\n").and_then(|_| out.flush()).is_ok() {
                if primary {
                    if let Ok(bytes) = fs::read(&input) {
                        fs::remove_file(&input).unwrap();
                        if out.write_all(&bytes).and_then(|_| out.flush()).is_err() {
                            break;
                        }
                    }
                }
                thread::sleep(Duration::from_millis(40));
            }
        }
        ("event", "stop") | ("chat", "+messages-send" | "+messages-reply") => {
            fs::write(".dws-unexpected-write", subcommand).unwrap();
            std::process::exit(2);
        }
        _ => println!("{{}}"),
    }
}

fn main() {
    #[cfg(windows)]
    if env::var_os("KEEPWORK_FIXTURE_REQUIRE_NO_CONSOLE").is_some() {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetConsoleWindow() -> *mut std::ffi::c_void;
        }
        assert!(
            unsafe { GetConsoleWindow() }.is_null(),
            "background channel CLI must not allocate a console window"
        );
    }
    let executable = env::current_exe().expect("fixture executable path");
    let args: Vec<String> = env::args().skip(1).collect();
    let command = args.first().map(String::as_str).unwrap_or_default();
    let subcommand = args.get(1).map(String::as_str).unwrap_or_default();
    // Inbound images are resolved in a fresh private cwd, not the brain root.
    // The fixture ledger and bytes live next to this isolated test binary.
    if (command, subcommand) == ("chat", "+messages-mget")
        && args.iter().any(|arg| arg == "--download-resources")
    {
        let dir = executable.parent().unwrap();
        let arg = |key: &str| {
            args.windows(2)
                .find(|pair| pair[0] == key)
                .map(|pair| pair[1].as_str())
        };
        assert_eq!(arg("--profile"), Some("corp1:user1"));
        assert_eq!(arg("--msg-ids"), Some("image-1"));
        assert_eq!(arg("--output-dir"), Some("images"));
        assert!(args.iter().any(|arg| arg == "--no-reactions"));
        assert!(!args.iter().any(|arg| arg == "--no-threads"));
        fs::write(
            dir.join("download-cwd"),
            env::current_dir().unwrap().to_string_lossy().as_bytes(),
        )
        .unwrap();
        fs::create_dir_all("images").unwrap();
        fs::copy(dir.join("fixture.png"), "images/fixture.png").unwrap();
        println!("{}", fs::read_to_string(dir.join("ledger.json")).unwrap());
        return;
    }
    if executable.file_stem() == Some(OsStr::new("lark-cli")) {
        if Path::new(".feishu-auth-not-ready").exists() {
            println!(
                "{}",
                r#"{"appId":"cli_fixture","identities":{"user":{"status":"not_authenticated","available":false,"verified":false}}}"#
            );
            return;
        }
        if !Path::new(".feishu-ready").exists() {
            eprintln!("未登录: run lark auth login first");
            std::process::exit(1);
        }
        let response = match (command, subcommand) {
            ("auth", "status") => {
                r#"{"appId":"cli_fixture","identities":{"user":{"status":"ready","available":true,"verified":true,"openId":"ou_fixture"}}}"#
            }
            ("im", "+messages-search") => r#"{"data":{"messages":[],"has_more":false}}"#,
            _ => {
                eprintln!("unsupported fixture command");
                std::process::exit(2);
            }
        };
        println!("{response}");
        return;
    }

    if Path::new(".dws-multi").exists() {
        return multi_enterprise(&args, command, subcommand);
    }
    if command == "event" && matches!(subcommand, "status" | "consume") {
        if let Ok(error) = std::fs::read_to_string(format!(".dws-{subcommand}-error")) {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
    let response = match (command, subcommand) {
        ("profile", "list") => {
            r#"{"currentProfile":"corp1:user1","profiles":[{"corpId":"corp1","userId":"user1","corpName":"Acme","userName":"Tester","isCurrent":true}]}"#
        }
        ("event", "status") => {
            r#"{"identity":{"corpId":"corp1","userId":"user1","openDingTalkId":"oid-1"},"bus":{"live":{"consumers":[]}},"subscriptions":[]}"#
        }
        ("chat", "+my-groups") => {
            let mut rows: Vec<_> = (1..=50)
                .map(|i| format!(r#"{{"conversationId":"cid{i}","name":"Group {i}"}}"#))
                .collect();
            if args.iter().any(|arg| arg == "--page-all") {
                rows.push(r#"{"conversationId":"cidNew","name":"\"A-朋友圈\"","type":"INTERNAL_GROUP"}"#.into());
                rows.push(r#"{"conversationId":"cidNew","name":"duplicate"}"#.into());
            }
            println!(r#"{{"groups":[{}],"complete":true,"hasMore":false}}"#, rows.join(","));
            return;
        }
        ("chat", "+chat-search") => {
            r#"[{"openConversationId":"cidG1","name":"研发群"},{"openConversationId":"cidG2","name":"客服群"}]"#
        }
        ("event", "consume") => {
            eprintln!("[event] ready");
            // Blank lines are ignored by the daemon. A closed stdout pipe lets
            // us exit even when Windows kills the daemon without running Drop.
            let mut stdout = std::io::stdout().lock();
            while stdout
                .write_all(b"\n")
                .and_then(|()| stdout.flush())
                .is_ok()
            {
                thread::sleep(Duration::from_millis(100));
            }
            return;
        }
        ("auth", "login") => return,
        _ => "{}",
    };
    println!("{response}");
}

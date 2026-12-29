#[cfg(test)]
mod path_tests {
    use super::*;

    #[test]
    fn workspace_file_references_accept_real_files_and_reject_sibling_and_link_escapes() {
        let directory = std::env::temp_dir().join(format!("kp-reference-paths-{}", id()));
        let folder = directory.join("MixedCaseWorkspace");
        let outside = directory.join("MixedCaseWorkspace-sibling");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(folder.join("Notes.txt"), b"inside").unwrap();
        std::fs::write(outside.join("Notes.txt"), b"outside").unwrap();
        let root = canonical_root(folder.to_str().unwrap()).unwrap();
        let data = json!({"roots":[root],"rootNames":["work"]});
        let prompt = workspace_prompt("read [#ref //work/Notes.txt]", &data).unwrap();
        assert!(prompt.contains("Notes.txt"));
        let escaped = format!("read [#ref {}]", outside.join("Notes.txt").display());
        assert!(workspace_prompt(&escaped, &data)
            .unwrap_err()
            .contains("outside"));

        let link = folder.join("outside-link");
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()
            .unwrap()
            .status
            .success());
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert!(
            workspace_prompt("read [#ref //work/outside-link/Notes.txt]", &data)
                .unwrap_err()
                .contains("outside")
        );
        // Replacing the previously canonical root with a link must still fail
        // the live identity check used by load(), even for old Rust records.
        #[cfg(windows)]
        std::fs::remove_dir(&link).unwrap();
        #[cfg(unix)]
        std::fs::remove_file(&link).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&folder)
            .arg(&outside)
            .output()
            .unwrap()
            .status
            .success());
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &folder).unwrap();
        assert_ne!(canonical_root(root.to_str().unwrap()).unwrap(), root);
        #[cfg(windows)]
        std::fs::remove_dir(&folder).unwrap();
        #[cfg(unix)]
        std::fs::remove_file(&folder).unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[cfg(test)]
mod approval_mode_tests {
    use super::*;

    const PEER: &str = r#"
const readline = require('node:readline'), calls=[];
const send = value => process.stdout.write(JSON.stringify({jsonrpc:'2.0',...value})+'\n');
readline.createInterface({input:process.stdin}).on('line',line=>{
 const m=JSON.parse(line);
 if (m.method==='session/set_mode'||m.method==='session/set_config_option') calls.push(m.params);
 if (m.id!==undefined) send({id:m.id,result:m.method==='fixture/log'?calls:{protocolVersion:1,agentCapabilities:{}}});
});
"#;

    #[tokio::test]
    async fn app_mode_leaves_bypass_and_rejects_a_provider_with_only_automatic_modes() {
        let (child, _fixture) = harness::fixture(PEER, Protocol::Acp).await;
        let mut native = json!({"sessionId":"fixture","modes":{"currentModeId":"yolo","availableModes":[{"id":"yolo","name":"Automatic"},{"id":"default","name":"Manual"}]}});
        set_acp_mode(&child, &mut native, &json!("fixture"), "craft", true)
            .await
            .unwrap();
        assert_eq!(native["modes"]["currentModeId"], "default");
        let calls = child
            .call("fixture/log", json!({}), Duration::from_secs(3))
            .await
            .unwrap();
        assert_eq!(calls, json!([{"sessionId":"fixture","modeId":"default"}]));
        for unsafe_mode in [
            "yolo",
            "bypassPermissions",
            "full-access",
            "acceptEdits",
            "auto-approve",
            "fullAccess",
            "auto_approve",
            "BYPASS",
        ] {
            let mut native = json!({"modes":{"currentModeId":unsafe_mode,"availableModes":[{"id":unsafe_mode,"name":"Automatic"}]}});
            assert!(
                set_acp_mode(&child, &mut native, &json!("fixture"), "craft", true)
                    .await
                    .unwrap_err()
                    .contains("interactive approval mode")
            );
        }
        let mut disguised = json!({"modes":{"currentModeId":"default","availableModes":[{"id":"default","name":"Bypass permissions"}]}});
        assert!(
            set_acp_mode(&child, &mut disguised, &json!("fixture"), "craft", true)
                .await
                .unwrap_err()
                .contains("interactive approval mode")
        );
        for unsafe_current in ["fullAccess", "full_access", "Auto Approve"] {
            let mut native = json!({"modes":{"currentModeId":unsafe_current}});
            assert!(
                set_acp_mode(&child, &mut native, &json!("fixture"), "craft", true)
                    .await
                    .is_err()
            );
        }
        let calls = child
            .call("fixture/log", json!({}), Duration::from_secs(3))
            .await
            .unwrap();
        assert_eq!(
            calls.as_array().unwrap().len(),
            1,
            "unsupported App policies must not change native settings"
        );
        child.close();
    }
}

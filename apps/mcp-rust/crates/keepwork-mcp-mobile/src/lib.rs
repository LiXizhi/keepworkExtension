//! Synchronous, in-process MCP transport for Keepwork's mobile app sandbox.
use keepwork_mcp_protocol::{initialize_result, text_result};
use serde_json::{json, Value};
use std::path::Path;
#[cfg(unix)]
mod workspace;

fn tools() -> Value {
    let path = json!({"type":"string","description":"Workspace-relative path"});
    let schema = |name, description, properties: Value, required: Vec<&str>| {
        json!({
            "name":name,"description":description,"inputSchema":{"type":"object","properties":properties,"required":required}
        })
    };
    json!({"tools":[
        schema("mcp_status","Report the mobile MCP runtime and workspace capabilities",json!({}),vec![]),
        schema("grep_files","Search UTF-8 workspace files with a regular expression",json!({"pattern":{"type":"string"},"path":path,"glob":{"type":"string"},"maxMatches":{"type":"integer","minimum":1,"maximum":200},"maxResults":{"type":"integer","minimum":1,"maximum":200}}),vec!["pattern"]),
        schema("workspace_list","List entries in a workspace directory",json!({"path":path}),vec![]),
        schema("read_file","Read a UTF-8 workspace file",json!({"path":path}),vec!["path"]),
        schema("write_file","Atomically save UTF-8 text. Use either createOnly for new files or expectedSha256 for edits. Omitting both permits overwrite.",json!({
            "path":path,
            "content":{"type":"string"},
            "createOnly":{"type":"boolean","enum":[true],"description":"Fail if the path already exists."},
            "expectedSha256":{"type":"string","pattern":"^[0-9a-f]{64}$","description":"SHA-256 of the original UTF-8 bytes, including line endings. Requires an existing file."}
        }),vec!["path","content"])
    ]})
}

fn error(id: &Value, code: i32, message: &str) -> String {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}).to_string()
}

/// Notifications have no response (empty string). The host supplies a trusted,
/// existing, private root, never a path supplied by a request.
pub fn dispatch(root: &Path, request: &str) -> String {
    let Ok(req) = serde_json::from_str::<Value>(request) else {
        return error(&Value::Null, -32700, "Parse error");
    };
    let Some(method) = req["method"].as_str().filter(|_| req["jsonrpc"] == "2.0") else {
        return error(&Value::Null, -32600, "Invalid request");
    };
    let Some(id) = req.get("id") else {
        return String::new();
    };
    if !(id.is_string() || id.is_i64() || id.is_u64()) {
        return error(&Value::Null, -32600, "Invalid request id");
    }
    let params = &req["params"];
    if !params.is_null() && !params.is_object() {
        return error(id, -32602, "Expected object params");
    }
    let result = match method {
        "initialize" => initialize_result(
            Some(params),
            "keepwork-mcp-mobile",
            env!("CARGO_PKG_VERSION"),
            json!({"tools":{}}),
        ),
        "ping" => json!({}),
        "tools/list" => tools(),
        "tools/call" => {
            let Some(name) = params["name"].as_str() else {
                return error(id, -32602, "Missing tool name");
            };
            let args = &params["arguments"];
            if !args.is_null() && !args.is_object() {
                return error(id, -32602, "Expected tool arguments object");
            }
            #[cfg(unix)]
            let result = workspace::call(root, name, args);
            #[cfg(not(unix))]
            let result: std::io::Result<String> = {
                let _ = (root, name, args);
                Err(std::io::Error::other("Unsupported host"))
            };
            match result {
                Ok(s) => text_result(&s, false),
                Err(e) => text_result(&e.to_string(), true),
            }
        }
        _ => return error(id, -32601, "Method not found"),
    };
    json!({"jsonrpc":"2.0","id":id,"result":result}).to_string()
}

#[cfg(all(test, unix))]
mod guarded_write_tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::fs;
    use std::os::unix::fs::{symlink, MetadataExt};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Barrier;

    struct Sandbox(PathBuf);
    impl Sandbox {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("kw-guard-{}-{id}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn write(&self, path: &str, text: &str, mut args: Value) -> bool {
            args["path"] = json!(path);
            args["content"] = json!(text);
            let req = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                "params":{"name":"write_file","arguments":args}});
            let reply: Value = serde_json::from_str(&dispatch(&self.0, &req.to_string())).unwrap();
            !reply["result"]["isError"].as_bool().unwrap()
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn expect(bytes: &[u8]) -> Value {
        json!({"expectedSha256":format!("{:x}", Sha256::digest(bytes))})
    }

    #[test]
    fn advertises_optional_conditions_and_keeps_legacy_writes() {
        let list = tools();
        let write = list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "write_file")
            .unwrap();
        let schema = &write["inputSchema"];
        assert_eq!(schema["required"], json!(["path", "content"]));
        assert_eq!(schema["properties"]["createOnly"]["enum"], json!([true]));
        assert_eq!(
            schema["properties"]["expectedSha256"]["pattern"],
            "^[0-9a-f]{64}$"
        );
        let dir = Sandbox::new();
        assert!(dir.write("file", "first", json!({})));
        assert!(dir.write("file", "second", json!({})));
        assert_eq!(fs::read(dir.0.join("file")).unwrap(), b"second");
    }

    #[test]
    fn create_then_edit_requires_the_exact_original_bytes_and_cleans_temps() {
        let dir = Sandbox::new();
        let path = dir.0.join("file");
        assert!(dir.write("/workspace/file", "", json!({"createOnly":true})));
        assert_eq!(fs::metadata(&path).unwrap().nlink(), 1);
        assert!(!dir.write("file", "overwrite", json!({"createOnly":true})));
        let text = "\u{feff}世界\r\n";
        assert!(dir.write("file", text, json!({"expectedSha256":"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"})));
        assert!(!dir.write("file", "lost update", expect(b"")));
        assert!(!dir.write("file", "normalized", expect("世界\n".as_bytes())));
        assert_eq!(fs::read(&path).unwrap(), text.as_bytes());
        assert!(dir.write("file", "saved", expect(text.as_bytes())));
        fs::write(&path, "other").unwrap();
        assert!(!dir.write("file", "overwrite", expect(b"saved")));
        assert_eq!(fs::read(&path).unwrap(), b"other");
        fs::remove_file(&path).unwrap();
        assert!(!dir.write("file", "recreate", expect(b"other")));
        assert!(!dir.write("gone/file", "recreate", expect(b"")));
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    }

    #[test]
    fn malformed_conditions_do_not_fall_back_to_overwrite() {
        let dir = Sandbox::new();
        let path = dir.0.join("file");
        fs::write(&path, "old").unwrap();
        for args in [
            json!({"createOnly":true,"expectedSha256":expect(b"old")["expectedSha256"]}),
            json!({"createOnly":false}),
            json!({"createOnly":null}),
            json!({"createOnly":"true"}),
            json!({"expectedSha256":null}),
            json!({"expectedSha256":42}),
            json!({"expectedSha256":"a".repeat(63)}),
            json!({"expectedSha256":"a".repeat(65)}),
            json!({"expectedSha256":"A".repeat(64)}),
            json!({"expectedSha256":"g".repeat(64)}),
        ] {
            assert!(!dir.write("file", "overwrite", args.clone()));
            assert!(!dir.write("new", "create", args));
        }
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    #[test]
    fn rejects_unsafe_or_unreadable_targets_even_with_the_right_hash() {
        let dir = Sandbox::new();
        let path = dir.0.join("file");
        for bytes in [vec![0xff], vec![b'x'; 1024 * 1024 + 1]] {
            fs::write(&path, &bytes).unwrap();
            assert!(!dir.write("file", "new", expect(&bytes)));
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
        fs::write(&path, "old").unwrap();
        fs::hard_link(&path, dir.0.join("hard")).unwrap();
        symlink(&path, dir.0.join("soft")).unwrap();
        fs::create_dir(dir.0.join("folder")).unwrap();
        for name in ["hard", "soft", "folder"] {
            assert!(!dir.write(name, "new", expect(b"old")));
            assert!(!dir.write(name, "new", json!({"createOnly":true})));
        }
        assert_eq!(fs::metadata(&path).unwrap().nlink(), 2);
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 4);
    }

    #[test]
    fn concurrent_create_and_edit_each_have_one_winner() {
        let dir = Sandbox::new();
        for condition in [json!({"createOnly":true}), expect(b"original")] {
            if condition.get("expectedSha256").is_some() {
                fs::write(dir.0.join("file"), "original").unwrap();
            }
            let barrier = Barrier::new(2);
            let save = |text| {
                barrier.wait();
                dir.write("file", text, condition.clone())
            };
            std::thread::scope(|scope| {
                let first = scope.spawn(|| save("first"));
                let second = save("second");
                assert_ne!(first.join().unwrap(), second);
                assert_eq!(
                    fs::read_to_string(dir.0.join("file")).unwrap(),
                    if second { "second" } else { "first" }
                );
            });
            assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
        }
    }
}

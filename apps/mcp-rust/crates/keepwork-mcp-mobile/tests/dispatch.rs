#![cfg(unix)]
use keepwork_mcp_mobile::dispatch;
use serde_json::{json, Value};
use std::os::unix::fs::symlink;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

struct Sandbox(PathBuf);
impl Sandbox {
    fn new() -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let unique = format!(
            "kw-mcp-test-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(unique);
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn rpc(root: &Path, method: &str, params: Value) -> Value {
    let raw = dispatch(
        root,
        &json!({"jsonrpc":"2.0","id":"abc","method":method,"params":params}).to_string(),
    );
    let reply: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(reply["id"], "abc");
    reply
}
fn call(root: &Path, name: &str, args: Value) -> Value {
    rpc(root, "tools/call", json!({"name":name,"arguments":args}))["result"].clone()
}
#[test]
fn lifecycle_and_file_roundtrip() {
    let dir = Sandbox::new();
    let root = &dir.0;
    assert_eq!(
        rpc(root, "initialize", json!({"protocolVersion":"2025-03-26"}))["result"]
            ["protocolVersion"],
        "2025-03-26"
    );
    let tools = rpc(root, "tools/list", json!({}));
    assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 5);
    assert!(call(root, "mcp_status", json!({}))["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("in-process"));
    for value in ["first", "世界"] {
        assert_eq!(
            call(
                root,
                "write_file",
                json!({"path":"draft/文.txt","content":value})
            )["isError"],
            false
        );
        assert_eq!(
            call(root, "read_file", json!({"path":"draft/文.txt"}))["content"][0]["text"],
            value
        );
    }
    assert_eq!(
        call(root, "workspace_list", json!({}))["content"][0]["text"],
        r#"["draft/"]"#
    );
    assert_eq!(
        call(root, "workspace_list", json!({"path":"draft"}))["content"][0]["text"],
        r#"["文.txt"]"#
    );
}
#[test]
fn refuses_escape_via_path_or_link() {
    let dir = Sandbox::new();
    let outside = Sandbox::new();
    let root = &dir.0;
    fs::write(outside.0.join("secret"), "outside").unwrap();
    symlink(&outside.0, root.join("link")).unwrap();
    symlink(outside.0.join("secret"), root.join("filelink")).unwrap();
    for path in ["../secret", "/secret", "link/secret", "filelink"] {
        assert_eq!(
            call(root, "read_file", json!({"path":path}))["isError"],
            true
        );
        assert_eq!(
            call(root, "write_file", json!({"path":path,"content":"oops"}))["isError"],
            true
        );
    }
    assert_eq!(
        call(root, "workspace_list", json!({"path":"link"}))["isError"],
        true
    );
    assert_eq!(
        fs::read_to_string(outside.0.join("secret")).unwrap(),
        "outside"
    );
}
#[test]
fn protocol_errors_and_notifications() {
    let dir = Sandbox::new();
    let root = &dir.0;
    for (payload, code) in [("{", -32700), (r#"{"method":"ping","id":1}"#, -32600)] {
        let reply: Value = serde_json::from_str(&dispatch(root, payload)).unwrap();
        assert_eq!(reply["error"]["code"], code);
    }
    assert_eq!(
        rpc(root, "does-not-exist", json!({}))["error"]["code"],
        -32601
    );
    assert_eq!(
        rpc(root, "tools/call", json!({"name":5}))["error"]["code"],
        -32602
    );
    assert_eq!(
        dispatch(
            root,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
        ),
        ""
    );
    assert_eq!(call(root, "run_terminal", json!({}))["isError"], true);
}
#[test]
fn searches_sandbox_with_virtual_root() {
    let dir = Sandbox::new();
    let root = &dir.0;
    call(
        root,
        "write_file",
        json!({"path":"docs/a.md","content":"heading\n一 123"}),
    );
    call(
        root,
        "write_file",
        json!({"path":"drop.txt","content":"skip 123"}),
    );
    let args = json!({"path":"/workspace", "pattern":"[0-9]+","glob":"**/*.md","maxResults":2});
    assert_eq!(
        call(root, "grep_files", args)["content"][0]["text"],
        "docs/a.md:2:一 123"
    );
    assert_eq!(
        call(
            root,
            "grep_files",
            json!({"path":"/workspace/../private","pattern":"."})
        )["isError"],
        true
    );
    assert!(call(root, "mcp_status", json!({}))["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("workspaceRoot: /workspace"));
}

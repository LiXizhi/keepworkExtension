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
        schema("write_file","Atomically save a UTF-8 workspace file",json!({"path":path,"content":{"type":"string"}}),vec!["path","content"])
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

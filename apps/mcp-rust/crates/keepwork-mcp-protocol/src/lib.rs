//! Transport-independent response shapes shared by Keepwork MCP hosts.
use serde_json::{json, Value};

pub fn initialize_result(
    params: Option<&Value>,
    name: &str,
    version: &str,
    capabilities: Value,
) -> Value {
    let protocol = params
        .and_then(|params| params.get("protocolVersion"))
        .and_then(Value::as_str)
        .unwrap_or("2025-03-26");
    json!({"protocolVersion": protocol, "capabilities": capabilities, "serverInfo": {"name": name,"version": version}})
}

pub fn text_result(text: &str, is_error: bool) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": is_error,
    })
}

/// Match portable MCP grep glob filters.
pub fn glob_to_regex(glob: &str) -> Option<regex::Regex> {
    let trimmed = glob.trim();
    if trimmed.is_empty() || trimmed == "**/*" || trimmed == "*" {
        return None;
    }
    let mut out = String::from("^");
    let mut chars = trimmed.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '*' => {
                if chars.peek() == Some(&'*') {
                    chars.next();
                    out.push_str(".*");
                } else {
                    out.push_str("[^/\\\\]*");
                }
            }
            '.' | '+' | '^' | '$' | '{' | '}' | '(' | ')' | '[' | ']' | '\\' | '|' => {
                out.push('\\');
                out.push(ch);
            }
            other => out.push(other),
        }
    }
    out.push('$');
    regex::RegexBuilder::new(&out)
        .case_insensitive(true)
        .build()
        .ok()
}

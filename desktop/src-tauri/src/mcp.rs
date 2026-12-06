//! Minimal MCP (Model Context Protocol) server over stdio, with no dependency beyond `serde_json`.
//!
//! Generic on purpose: nothing in here knows about this app. The app hands over its name, version and a
//! [`Toolbox`]; this module speaks the protocol (newline-delimited JSON-RPC 2.0 on stdin/stdout, as the MCP
//! stdio transport requires). Started by the client (Claude Code, Codex...) as a child process: no window,
//! no network port, and stdout carries protocol messages ONLY (every diagnostic goes to stderr).

use serde_json::{json, Value};
use std::io::{BufRead, Write};

/// Protocol revisions this server understands, newest first. The client's revision is echoed back when
/// known; otherwise the newest one is offered, and the client decides whether it can go on.
const PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// One tool as listed to the client.
pub struct ToolDef {
    pub name: &'static str,
    pub description: String,
    /// JSON Schema of the arguments (`{"type":"object",...}`).
    pub input_schema: Value,
    /// The tool only reads (MCP `readOnlyHint`): clients may run it without asking the user each time.
    pub read_only: bool,
}

/// What the app plugs into the server.
pub trait Toolbox {
    /// Tools offered right now.
    fn tools(&self) -> Vec<ToolDef>;
    /// Runs a tool. `Ok(text)` is the result shown to the model; `Err(text)` is a tool error (reported with
    /// `isError: true`, so the model reads why and can tell the user what to do).
    fn call(&self, name: &str, args: &Value) -> Result<String, String>;
    /// Optional guidance for the model, sent once in the `initialize` result.
    fn instructions(&self) -> Option<String> {
        None
    }
    /// The client's `clientInfo` from `initialize` (who is asking: shown to the user, written in logs).
    fn on_initialize(&self, _client_info: &Value) {}
}

/// Serves until stdin closes (the client ended the session). Returns the process exit code.
pub fn serve(name: &str, version: &str, toolbox: &dyn Toolbox) -> i32 {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(line) {
            Err(e) => Some(error(Value::Null, -32700, &format!("parse error: {e}"))),
            // Batches were dropped from the protocol in 2025-06-18, but older clients may still send one.
            Ok(Value::Array(items)) => {
                let replies: Vec<Value> = items.iter().filter_map(|m| handle(m, name, version, toolbox)).collect();
                (!replies.is_empty()).then(|| Value::Array(replies))
            }
            Ok(msg) => handle(&msg, name, version, toolbox),
        };
        if let Some(reply) = reply {
            // One message per line: serde_json never emits a raw newline inside a value.
            if writeln!(out, "{reply}").and_then(|_| out.flush()).is_err() {
                break;
            }
        }
    }
    0
}

/// Answers one message; `None` for notifications (no `id`), which get no reply.
fn handle(msg: &Value, name: &str, version: &str, toolbox: &dyn Toolbox) -> Option<Value> {
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let Some(id) = msg.get("id").cloned() else {
        return None; // notifications/initialized, notifications/cancelled...
    };
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    Some(match method {
        "initialize" => {
            toolbox.on_initialize(params.get("clientInfo").unwrap_or(&Value::Null));
            let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
            let chosen = PROTOCOL_VERSIONS.iter().find(|v| **v == asked).copied().unwrap_or(PROTOCOL_VERSIONS[0]);
            let mut result = json!({
                "protocolVersion": chosen,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": name, "version": version },
            });
            if let Some(text) = toolbox.instructions() {
                result["instructions"] = Value::String(text);
            }
            ok(id, result)
        }
        "ping" => ok(id, json!({})),
        "tools/list" => {
            let tools: Vec<Value> = toolbox
                .tools()
                .into_iter()
                .map(|t| {
                    json!({
                        "name": t.name,
                        "description": t.description,
                        "inputSchema": t.input_schema,
                        "annotations": { "readOnlyHint": t.read_only, "destructiveHint": false, "openWorldHint": !t.read_only },
                    })
                })
                .collect();
            ok(id, json!({ "tools": tools }))
        }
        "tools/call" => {
            let tool = params.get("name").and_then(Value::as_str).unwrap_or("");
            if !toolbox.tools().iter().any(|t| t.name == tool) {
                return Some(error(id, -32602, &format!("unknown tool: {tool}")));
            }
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let (text, is_error) = match toolbox.call(tool, &args) {
                Ok(t) => (t, false),
                Err(t) => (t, true),
            };
            ok(id, json!({ "content": [{ "type": "text", "text": text }], "isError": is_error }))
        }
        // Capabilities this server does not declare: an empty list is friendlier than an error for clients
        // that probe them anyway.
        "resources/list" => ok(id, json!({ "resources": [] })),
        "prompts/list" => ok(id, json!({ "prompts": [] })),
        _ => error(id, -32601, &format!("method not found: {method}")),
    })
}

fn ok(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Echo;
    impl Toolbox for Echo {
        fn tools(&self) -> Vec<ToolDef> {
            vec![ToolDef { name: "echo", description: "echo".into(), input_schema: json!({"type":"object"}), read_only: true }]
        }
        fn call(&self, _name: &str, args: &Value) -> Result<String, String> {
            match args.get("fail") {
                Some(_) => Err("failed".into()),
                None => Ok(args.to_string()),
            }
        }
    }

    fn call(msg: Value) -> Option<Value> {
        handle(&msg, "app", "1.0.0", &Echo)
    }

    #[test]
    fn initialize_echoes_a_known_version_and_offers_the_newest_otherwise() {
        let r = call(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}})).unwrap();
        assert_eq!(r["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(r["result"]["serverInfo"]["name"], "app");
        let r = call(json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"1999-01-01"}})).unwrap();
        assert_eq!(r["result"]["protocolVersion"], PROTOCOL_VERSIONS[0]);
    }

    #[test]
    fn notifications_get_no_reply() {
        assert!(call(json!({"jsonrpc":"2.0","method":"notifications/initialized"})).is_none());
    }

    #[test]
    fn tools_are_listed_and_called_with_tool_errors_flagged() {
        let r = call(json!({"jsonrpc":"2.0","id":3,"method":"tools/list"})).unwrap();
        assert_eq!(r["result"]["tools"][0]["name"], "echo");
        let r = call(json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"echo","arguments":{"a":1}}})).unwrap();
        assert_eq!(r["result"]["isError"], false);
        let r = call(json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"echo","arguments":{"fail":1}}})).unwrap();
        assert_eq!(r["result"]["isError"], true);
        let r = call(json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"nope"}})).unwrap();
        assert_eq!(r["error"]["code"], -32602);
    }

    #[test]
    fn unknown_methods_are_an_error() {
        let r = call(json!({"jsonrpc":"2.0","id":7,"method":"sampling/whatever"})).unwrap();
        assert_eq!(r["error"]["code"], -32601);
    }
}

//! Model Context Protocol server logic (stdio transport, JSON-RPC 2.0), independent of I/O so
//! it can be tested. Tool definitions and calls are delegated to a backend (the app).

use crate::{framing, IpcError, Result, VERSION};
use serde_json::{json, Map, Value};

pub const SUPPORTED_PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

pub const SERVER_INSTRUCTIONS: &str = "Baboon.sh manages \"pods\": one git worktree per repository for a task or a Linear or Jira ticket, \
laid out as <root>/<repo>.worktrees/<repo>.<slug> (older pods may use <root>/<repo>.worktrees/<slug>). Before working on a ticket, call get_pod with the \
ticket id; if it does not exist, call create_pod. Do your work inside the returned worktree \
paths (never in the primary checkouts), and use open_pod to bring the pod up in Cursor.";

pub struct Bridge<B: FnMut(&str, Value) -> Result<Value>> {
    backend: B,
    tools_cache: Option<Value>,
}

impl<B: FnMut(&str, Value) -> Result<Value>> Bridge<B> {
    pub fn new(backend: B) -> Self {
        Bridge { backend, tools_cache: None }
    }

    /// Handles one incoming JSON-RPC message. `None` for notifications (no reply).
    pub fn handle(&mut self, message: &Map<String, Value>) -> Option<Value> {
        let id = message.get("id").cloned();
        // A response or malformed message: nothing to send back.
        let method = message.get("method")?.as_str()?;
        let empty = Map::new();
        let params = message.get("params").and_then(Value::as_object).unwrap_or(&empty);

        // Notifications never get a response, even on error.
        if method.starts_with("notifications/") {
            return None;
        }
        let id = id?;

        let result = match method {
            "initialize" => {
                let requested = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
                let version = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) { requested } else { "2025-03-26" };
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": "baboon-sh", "version": VERSION },
                    "instructions": SERVER_INSTRUCTIONS,
                })
            }
            "ping" => json!({}),
            "tools/list" => match self.tools() {
                Ok(tools) => json!({ "tools": tools }),
                Err(error) => return Some(Self::error(id, -32000, &error.0)),
            },
            "tools/call" => {
                let Some(name) = params.get("name").and_then(Value::as_str) else {
                    return Some(Self::error(id, -32602, "tools/call requires a name"));
                };
                let arguments = params.get("arguments").filter(|v| v.is_object()).cloned().unwrap_or_else(|| json!({}));
                match (self.backend)("mcp.call", json!({ "name": name, "arguments": arguments })) {
                    Ok(value) => json!({ "content": [{ "type": "text", "text": framing::pretty(&value) }], "isError": false }),
                    // Tool failures are reported inside the result so the model can react.
                    Err(error) => json!({ "content": [{ "type": "text", "text": error.0 }], "isError": true }),
                }
            }
            other => return Some(Self::error(id, -32601, &format!("method not found: {other}"))),
        };
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }

    fn tools(&mut self) -> Result<Value> {
        if let Some(cached) = &self.tools_cache {
            return Ok(cached.clone());
        }
        let list = (self.backend)("mcp.tools", json!({}))?;
        if !list.is_array() {
            return Err(IpcError::new("app returned no tool definitions"));
        }
        self.tools_cache = Some(list.clone());
        Ok(list)
    }

    fn error(id: Value, code: i64, message: &str) -> Value {
        json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn initialize_negotiates_the_version() {
        let mut bridge = Bridge::new(|_, _| Ok(json!([])));
        let reply = bridge
            .handle(&message(json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2024-11-05" } })))
            .unwrap();
        assert_eq!(reply["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(reply["result"]["serverInfo"]["name"], "baboon-sh");
        let reply = bridge
            .handle(&message(json!({ "jsonrpc": "2.0", "id": 2, "method": "initialize", "params": { "protocolVersion": "1999" } })))
            .unwrap();
        assert_eq!(reply["result"]["protocolVersion"], "2025-03-26");
    }

    #[test]
    fn notifications_and_responses_get_no_reply() {
        let mut bridge = Bridge::new(|_, _| Ok(json!([])));
        assert!(bridge.handle(&message(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))).is_none());
        assert!(bridge.handle(&message(json!({ "jsonrpc": "2.0", "id": 1, "result": {} }))).is_none());
        assert!(bridge.handle(&message(json!({ "jsonrpc": "2.0", "method": "tools/list" }))).is_none());
    }

    #[test]
    fn tool_failures_stay_inside_the_result() {
        let mut bridge = Bridge::new(|method, _| match method {
            "mcp.tools" => Ok(json!([{ "name": "x" }])),
            _ => Err(IpcError::new("no pod matching x")),
        });
        let list = bridge.handle(&message(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))).unwrap();
        assert_eq!(list["result"]["tools"][0]["name"], "x");
        let call =
            bridge.handle(&message(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "get_pod" } }))).unwrap();
        assert_eq!(call["result"]["isError"], true);
        assert_eq!(call["result"]["content"][0]["text"], "no pod matching x");
        let unknown = bridge.handle(&message(json!({ "jsonrpc": "2.0", "id": 3, "method": "nope" }))).unwrap();
        assert_eq!(unknown["error"]["code"], -32601);
    }
}

//! A Crush session as the conversation view draws it: the rows of its `messages` table (see
//! `crush`) turned into the same entries every other harness's log becomes.
//!
//! A Crush session has no file of its own — every session of a project is in one database — so
//! it is addressed by the database and the session's id.
//!
//! A reply is one row rewritten as it streams, so there is no offset to read on from: each read
//! builds the whole snapshot again, with ids made from the row and the part's place in it
//! (`C<rowid>.<index>`), so an entry keeps its identity from one read to the next and the view
//! updates in place.

use crate::conversation::{ToolDetail, ToolOutcome};
use crate::crush::{self, Message, Parts};
use crate::transcript::{entry, pretty, tool_summary, Entry, Kind, Snapshot};
use serde_json::{Map, Value};
use std::path::Path;

type Object = Map<String, Value>;

/// The whole session as it stands, or `None` when the database cannot be read right now (a
/// follower then keeps what it has).
pub fn read(database: &Path, session_id: &str) -> Option<Snapshot> {
    crush::messages(database, session_id).map(|messages| snapshot(&messages))
}

pub fn snapshot(messages: &[Message]) -> Snapshot {
    let mut snapshot = Snapshot::default();
    let text_of =
        |data: &Object, key: &str| data.get(key).and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty()).map(str::to_string);
    for message in messages {
        let parts = Parts::new(&message.parts);
        let stamp = Some(message.created_at);
        let base = format!("C{}", message.row_id);
        match message.role.as_str() {
            "user" => {
                if let Some(text) = parts.user_text() {
                    snapshot.entries.push(entry(base.clone(), Kind::User, &text, stamp));
                    snapshot.last_prompt = Some(text);
                    snapshot.turns += 1;
                }
                for (index, (kind, data)) in parts.items.iter().enumerate() {
                    let id = format!("{base}.{index}");
                    match kind.as_str() {
                        "binary" | "image_url" => {
                            let path = data.get("Path").or_else(|| data.get("path")).and_then(Value::as_str);
                            let name = path.map(|path| path.trim_end_matches('/').rsplit('/').next().unwrap_or(path));
                            let text = name.map_or("Attached an image".to_string(), |name| format!("Attached {name}"));
                            snapshot.entries.push(entry(id, Kind::System, &text, stamp));
                        }
                        "shell_command" => push_shell(data, id, stamp, &mut snapshot),
                        _ => {}
                    }
                }
            }
            "assistant" => {
                if let Some(model) = &message.model {
                    snapshot.model = Some(model.clone());
                }
                if message.is_summary {
                    snapshot.entries.push(entry(base, Kind::System, "Context compacted", stamp));
                    continue;
                }
                for (index, (kind, data)) in parts.items.iter().enumerate() {
                    let id = format!("{base}.{index}");
                    match kind.as_str() {
                        "reasoning" => {
                            snapshot.entries.extend(text_of(data, "thinking").map(|text| entry(id, Kind::Thinking, &text, stamp)))
                        }
                        "text" => snapshot.entries.extend(text_of(data, "text").map(|text| entry(id, Kind::Assistant, &text, stamp))),
                        "tool_call" => snapshot.entries.push(tool_call(data, id, stamp)),
                        "finish" => snapshot.entries.extend(finish_note(data).map(|note| entry(id, Kind::System, &note, stamp))),
                        _ => {}
                    }
                }
            }
            "tool" => {
                for (index, (_, data)) in parts.items.iter().enumerate().filter(|(_, (kind, _))| kind == "tool_result") {
                    snapshot.entries.push(tool_result(data, format!("{base}.{index}"), stamp));
                }
            }
            _ => {}
        }
    }
    if let Some(last) = messages.last() {
        snapshot.turn_in_progress = crush::turn_in_progress(&last.role, &Parts::new(&last.parts));
    }
    snapshot
}

fn first_line(text: &str) -> String {
    text.split('\n').find(|line| !line.is_empty()).unwrap_or(text).chars().take(200).collect()
}

/// A `!command` typed into Crush: run by Crush for the user, kept as its own part.
fn push_shell(data: &Object, id: String, stamp: Option<f64>, snapshot: &mut Snapshot) {
    let Some(command) = data.get("command").and_then(Value::as_str).map(str::trim).filter(|command| !command.is_empty()) else { return };
    let mut call = entry(format!("{id}.call"), Kind::ToolCall { name: "bash".into(), summary: first_line(command) }, command, stamp);
    call.tool_id = Some(id.clone());
    call.tool = Some(ToolDetail::command(command));
    snapshot.entries.push(call);
    let code = data.get("exit_code").and_then(|code| code.as_i64().or_else(|| code.as_f64().map(|code| code as i64)));
    let output = data.get("output").and_then(Value::as_str).unwrap_or("");
    let mut result = entry(format!("{id}.result"), Kind::ToolResult { is_error: code.unwrap_or(0) != 0 }, output, stamp);
    result.tool_id = Some(id);
    result.outcome = Some(ToolOutcome { exit_code: code, wall_time: None });
    snapshot.entries.push(result);
}

fn tool_call(data: &Object, id: String, stamp: Option<f64>) -> Entry {
    let name = data.get("name").and_then(Value::as_str).unwrap_or("tool");
    let raw = data.get("input").and_then(Value::as_str).unwrap_or("");
    let input = serde_json::from_str::<Value>(raw).ok().and_then(|value| value.as_object().cloned()).unwrap_or_default();
    let text = if input.is_empty() { raw.to_string() } else { pretty(&input) };
    let mut made = entry(id, Kind::ToolCall { name: name.to_string(), summary: tool_summary(name, &input) }, &text, stamp);
    made.tool_id = data.get("id").and_then(Value::as_str).map(str::to_string);
    made.tool = ToolDetail::from(name, &input);
    made
}

fn tool_result(data: &Object, id: String, stamp: Option<f64>) -> Entry {
    let text = |key: &str| data.get(key).and_then(Value::as_str);
    let is_error = data.get("is_error").and_then(Value::as_bool).unwrap_or(false);
    let (outcome, body) = ToolOutcome::crush(text("content").unwrap_or(""), text("name"), text("metadata"));
    let failed = is_error || outcome.and_then(|outcome| outcome.exit_code).unwrap_or(0) != 0;
    let mut made = entry(id, Kind::ToolResult { is_error: failed }, &body, stamp);
    made.tool_id = text("tool_call_id").map(str::to_string);
    made.outcome = outcome;
    made
}

/// What the end of a reply says when it is not the ordinary end of a turn.
fn finish_note(data: &Object) -> Option<String> {
    let text = |key: &str| data.get(key).and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty());
    let detail: Vec<&str> = [text("message"), text("details")].into_iter().flatten().collect();
    match data.get("reason").and_then(Value::as_str)? {
        "canceled" => Some("Turn interrupted".into()),
        "error" => Some(if detail.is_empty() { "The turn ended in an error".into() } else { detail.join(": ") }),
        "max_tokens" => Some("The reply stopped at the model's output limit".into()),
        "content_filter" => Some("The provider refused to answer".into()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changes::LineKind;
    use crate::conversation::fold;

    const FINISHED: &str = "8474d852-1d0b-428f-b127-8f4bbe8460cf";

    #[test]
    fn the_session_is_read_into_entries() {
        let folder = std::env::temp_dir().join(format!("baboon-crush-talk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let database = folder.join(".crush").join(crush::FILE_NAME);
        assert!(crush::write_fixture(&database));

        let snapshot = read(&database, FINISHED).unwrap();
        let count = |kind: &Kind| snapshot.entries.iter().filter(|entry| &entry.kind == kind).count();
        assert_eq!(count(&Kind::User), 2, "the hidden continuation is left out");
        assert!(count(&Kind::Thinking) > 0);
        let notes: Vec<&str> =
            snapshot.entries.iter().filter(|entry| entry.kind == Kind::System).map(|entry| entry.text.as_str()).collect();
        assert_eq!(notes, ["Context compacted"]);
        assert_eq!(
            (snapshot.last_prompt.as_deref(), snapshot.turns, snapshot.turn_in_progress),
            (Some("Now run the tests again"), 2, false)
        );
        assert_eq!(snapshot.model.as_deref(), Some("claude-fable-5-1"));

        let of = |call: &str, result: bool| {
            snapshot
                .entries
                .iter()
                .find(|entry| entry.tool_id.as_deref() == Some(call) && matches!(entry.kind, Kind::ToolResult { .. }) == result)
                .unwrap()
        };
        let Some(ToolDetail::Command { command, description }) = &of("call_1", false).tool else { panic!("a bash call is a command") };
        assert!(command.starts_with("git worktree add"));
        assert_eq!(description.as_deref(), Some("Test in a worktree"));
        let result = of("call_1", true);
        assert_eq!(result.kind, Kind::ToolResult { is_error: true });
        assert_eq!(
            result.outcome,
            Some(ToolOutcome { exit_code: Some(1), wall_time: Some(2.5) }),
            "the exit code off the output's last line, the wall time from the metadata"
        );
        assert_eq!(result.text, "--- FAIL: TestRedirect");
        let Some(ToolDetail::Edit { path, diff, .. }) = &of("call_2", false).tool else { panic!("an edit call is an edit") };
        assert_eq!(path, "/tmp/auth.go");
        assert!(diff.iter().any(|line| line.kind == LineKind::Added && line.text.contains("return next")));
        assert!(matches!(&of("call_3", false).tool, Some(ToolDetail::Agent { prompt, .. }) if prompt == "Find every caller of redirect()"));

        // Ids come from the row and the part, so a second read keeps every entry's identity.
        let again = read(&database, FINISHED).unwrap();
        assert_eq!(again.entries.iter().map(|e| &e.id).collect::<Vec<_>>(), snapshot.entries.iter().map(|e| &e.id).collect::<Vec<_>>());
        assert!(snapshot.entries.iter().all(|entry| entry.id.starts_with('C')));
        assert_eq!(fold(&snapshot.entries, snapshot.turn_in_progress).len(), 2);
        assert!(read(&folder.join("nowhere.db"), FINISHED).is_none());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn what_the_user_ran_attached_and_how_a_reply_ended_have_entries() {
        let message = |row_id: i64, role: &str, parts: Value| Message {
            row_id,
            id: format!("m{row_id}"),
            session_id: "s".into(),
            role: role.into(),
            parts: parts.to_string(),
            model: None,
            provider: None,
            created_at: 100.0 + row_id as f64,
            updated_at: 0.0,
            finished_at: None,
            is_summary: false,
        };
        let part = |kind: &str, data: Value| serde_json::json!({ "type": kind, "data": data });
        let messages = [
            message(
                1,
                "user",
                serde_json::json!([
                    part("text", serde_json::json!({ "text": "Look at this" })),
                    part("binary", serde_json::json!({ "Path": "/tmp/shots/screen.png" })),
                    part("image_url", serde_json::json!({})),
                    part("shell_command", serde_json::json!({ "command": "make test\n", "output": "FAIL", "exit_code": 2 })),
                ]),
            ),
            message(
                2,
                "assistant",
                serde_json::json!([
                    part("text", serde_json::json!({ "text": " On it. " })),
                    part("finish", serde_json::json!({ "reason": "error", "message": "Overloaded", "details": "try again" }))
                ]),
            ),
            message(3, "assistant", serde_json::json!([part("finish", serde_json::json!({ "reason": "canceled" }))])),
            message(
                4,
                "assistant",
                serde_json::json!([
                    part("tool_call", serde_json::json!({ "id": "t1", "name": "view", "input": "not json" })),
                    part("finish", serde_json::json!({ "reason": "tool_use" }))
                ]),
            ),
        ];
        let snapshot = snapshot(&messages);
        let seen: Vec<(&str, &str)> = snapshot.entries.iter().map(|entry| (entry.id.as_str(), entry.text.as_str())).collect();
        assert_eq!(
            seen,
            [
                ("C1", "Look at this"),
                ("C1.1", "Attached screen.png"),
                ("C1.2", "Attached an image"),
                ("C1.3.call", "make test"),
                ("C1.3.result", "FAIL"),
                ("C2.0", "On it."),
                ("C2.1", "Overloaded: try again"),
                ("C3.0", "Turn interrupted"),
                ("C4.0", "not json"),
            ]
        );
        let shell = &snapshot.entries[3];
        assert_eq!((shell.tool.clone(), shell.tool_id.as_deref()), (Some(ToolDetail::command("make test")), Some("C1.3")));
        assert_eq!(snapshot.entries[4].kind, Kind::ToolResult { is_error: true });
        assert_eq!(snapshot.entries[4].outcome, Some(ToolOutcome { exit_code: Some(2), wall_time: None }));
        assert_eq!((snapshot.entries[8].tool.clone(), snapshot.entries[8].tool_id.as_deref()), (None, Some("t1")));
        assert!(snapshot.turn_in_progress, "the last reply ended asking for a tool");
        assert_eq!((snapshot.turns, snapshot.entries[0].timestamp), (1, Some(101.0)));

        // Crush's tools are typed like everyone else's.
        let detail = |name: &str, input: Value| ToolDetail::from(name, input.as_object().unwrap());
        assert_eq!(
            detail("view", serde_json::json!({ "file_path": "/a.swift", "offset": 10, "limit": 20 })),
            Some(ToolDetail::Read { path: "/a.swift".into(), offset: Some(10), limit: Some(20) })
        );
        assert_eq!(detail("ls", serde_json::json!({ "path": "/src" })), Some(ToolDetail::List { path: "/src".into() }));
        assert!(
            matches!(detail("write", serde_json::json!({ "file_path": "/b", "content": "x" })), Some(ToolDetail::Write { path, .. }) if path == "/b")
        );
        assert!(matches!(
            detail("multiedit", serde_json::json!({ "file_path": "/c", "edits": [{ "old_string": "a", "new_string": "b" }] })),
            Some(ToolDetail::Edit { .. })
        ));
        let todos = serde_json::json!({ "todos": [{ "content": "Write tests", "status": "in_progress", "active_form": "Writing tests" }] });
        assert!(matches!(detail("todos", todos.clone()), Some(ToolDetail::Plan(steps)) if steps[0].status == "in_progress"));
        assert_eq!(tool_summary("todos", todos.as_object().unwrap()), "Writing tests");
    }
}

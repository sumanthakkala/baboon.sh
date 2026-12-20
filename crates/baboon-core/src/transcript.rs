//! Reading an agent's own log: the head (where it ran, its first prompt), the tail (title, last
//! prompt, whether a turn is in progress), and the entries of a conversation.
//!
//! One record per line, each harness in its own shape:
//!
//!  - **Claude Code**: `user` / `assistant` records with content blocks, `ai-title`,
//!    `last-prompt`, `summary`, `system` (turn_duration, away_summary, compact_boundary),
//!    `queue-operation` and `attachment` for a message typed while the agent worked, and a
//!    `cost-state` record as the CLI's last word on its way out.
//!  - **Codex**: `session_meta`, `turn_context`, `compacted`, `event_msg` (task_started,
//!    task_complete, turn_aborted) and `response_item` (message, reasoning, function calls and
//!    their outputs).
//!  - **Droid**: `session_start`, `agent_turn_outcome`, `message`.
//!  - **Crush** keeps a database, not a log; nothing here reads it.
//!
//! Not yet here (the conversation page's, stage 4): the typed detail of a tool call and the
//! framed outcome of its result. An entry carries the call's name, one-line summary and input.

use crate::conversation::{self, ToolDetail, ToolOutcome};
use crate::process::Provider;
use crate::time::parse_iso;
use serde_json::{Map, Value};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

type Object = Map<String, Value>;

/// An entry's text is clipped to this many bytes.
pub const TEXT_LIMIT: usize = 6_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    User,
    Assistant,
    Thinking,
    ToolCall { name: String, summary: String },
    ToolResult { is_error: bool },
    System,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// `L<file offset>` or `L<file offset>.<block>`: stable across reads of a growing file.
    pub id: String,
    pub kind: Kind,
    pub text: String,
    /// Seconds since 1970.
    pub timestamp: Option<f64>,
    /// The call a tool entry belongs to, which pairs a result with its call.
    pub tool_id: Option<String>,
    /// Typed while the agent worked and not yet delivered.
    pub queued: bool,
    pub truncated: bool,
    /// What a tool call was, typed from its input as the log was parsed.
    pub tool: Option<ToolDetail>,
    /// How a tool call went, read from the framing around its result.
    pub outcome: Option<ToolOutcome>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub entries: Vec<Entry>,
    /// Bytes consumed: the end of the last complete line.
    pub offset: usize,
    pub title: Option<String>,
    pub last_prompt: Option<String>,
    pub model: Option<String>,
    pub turn_in_progress: bool,
    pub turns: i64,
    /// The CLI signed off (Claude Code's cost summary was the last record).
    pub exited: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Head {
    pub cwd: Option<String>,
    pub first_prompt: Option<String>,
    /// Seconds since 1970.
    pub started_at: Option<f64>,
}

// MARK: Small readers

/// A string that is something once trimmed, trimmed.
fn filled(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn string<'a>(object: &'a Object, key: &str) -> Option<&'a str> {
    object.get(key).and_then(Value::as_str)
}

fn object<'a>(object: &'a Object, key: &str) -> Option<&'a Object> {
    object.get(key).and_then(Value::as_object)
}

fn is_true(object: &Object, key: &str) -> bool {
    object.get(key).and_then(Value::as_bool) == Some(true)
}

fn stamp(record: &Object) -> Option<f64> {
    string(record, "timestamp").and_then(parse_iso)
}

fn decode(line: &[u8]) -> Option<Object> {
    match serde_json::from_slice::<Value>(line).ok()? {
        Value::Object(object) => Some(object),
        _ => None,
    }
}

/// The blocks of a content list that are objects (a list holding anything else is no list of blocks).
fn blocks(value: Option<&Value>) -> Option<Vec<&Object>> {
    value?.as_array()?.iter().map(Value::as_object).collect()
}

/// A content value as text: the string itself, or its text blocks joined, an image as `[image]`.
pub fn block_text(content: Option<&Value>) -> String {
    if let Some(text) = content.and_then(Value::as_str) {
        return text.to_string();
    }
    let Some(blocks) = blocks(content) else { return String::new() };
    let parts: Vec<&str> = blocks
        .iter()
        .filter_map(|block| string(block, "text").or_else(|| (string(block, "type") == Some("image")).then_some("[image]")))
        .collect();
    parts.join("\n")
}

fn codex_text(content: Option<&Value>) -> Option<String> {
    let text = block_text(content);
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn user_text(message: Option<&Object>) -> Option<String> {
    let message = message?;
    if message.get("content").is_some_and(Value::is_string) {
        return filled(message.get("content"));
    }
    for block in blocks(message.get("content"))? {
        if string(block, "type") != Some("text") {
            continue;
        }
        if let Some(text) = filled(block.get("text")).filter(|text| !is_injected(text)) {
            return Some(text);
        }
    }
    None
}

/// Text a harness put into the conversation on its own behalf: not something the user asked.
pub fn is_injected(text: &str) -> bool {
    const PREFIXES: [&str; 11] = [
        "<system-reminder>",
        "<environment_context>",
        "<skills_instructions>",
        "<multi_agent",
        "<local-command-caveat>",
        "<task-notification>",
        "<permissions",
        "<user_instructions>",
        "<apps_instructions>",
        "[Request interrupted",
        "# AGENTS.md instructions",
    ];
    PREFIXES.iter().any(|prefix| text.starts_with(prefix))
}

fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let from = text.find(open)? + open.len();
    let length = text[from..].find(close)?;
    Some(&text[from..from + length])
}

/// `ESC [ digits-and-semicolons m` removed: the colours a command's output carried.
fn without_colours(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == 0x1B && bytes.get(index + 1) == Some(&b'[') {
            let mut end = index + 2;
            while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b';') {
                end += 1;
            }
            if bytes.get(end) == Some(&b'm') {
                index = end + 1;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What the user typed, as it should read: nothing for an injected block, `/name args` for a
/// slash command, a local command's output without its wrapper.
pub fn clean_user_text(text: &str) -> String {
    if is_injected(text) {
        return String::new();
    }
    if text.contains("<command-name>") {
        let name = between(text, "<command-name>", "</command-name>").unwrap_or("");
        let args = between(text, "<command-args>", "</command-args>").unwrap_or("");
        return format!("{name} {args}").trim().to_string();
    }
    if text.starts_with("<local-command-stdout>") {
        let inner = between(text, "<local-command-stdout>", "</local-command-stdout>").unwrap_or(text);
        return without_colours(inner).trim().to_string();
    }
    text.trim().to_string()
}

/// A session's title when it has none of its own: the first line of its first prompt.
pub fn title_from_prompt(prompt: Option<&str>) -> String {
    let Some(prompt) = prompt.map(str::trim).filter(|p| !p.is_empty()) else { return "Untitled session".into() };
    let line = prompt.split(['\n', '\r', '\u{0B}', '\u{0C}', '\u{85}', '\u{2028}', '\u{2029}']).find(|l| !l.is_empty()).unwrap_or(prompt);
    if line.chars().count() > 72 {
        let cut: String = line.chars().take(70).collect();
        format!("{}…", cut.trim_matches(|c: char| c.is_whitespace() && c != '\n' && c != '\r'))
    } else {
        line.to_string()
    }
}

fn first_line(text: &str) -> &str {
    text.split('\n').find(|line| !line.is_empty()).unwrap_or(text)
}

fn prefix(text: &str, characters: usize) -> String {
    text.chars().take(characters).collect()
}

/// JSON the way Foundation writes it compactly with sorted keys: `/` escaped.
fn compact_json(object: &Object) -> String {
    crate::json::to_string(object).unwrap_or_default().replace('/', "\\/")
}

/// One line that says what a tool call is about: the command, the file, the pattern.
pub fn tool_summary(name: &str, input: &Object) -> String {
    let first = |keys: &[&str]| -> Option<String> {
        for key in keys {
            if let Some(text) = filled(input.get(*key)) {
                return Some(text);
            }
            if let Some(list) = input.get(*key).and_then(Value::as_array).filter(|list| !list.is_empty()) {
                if let Some(words) = list.iter().map(Value::as_str).collect::<Option<Vec<&str>>>() {
                    return Some(words.join(" "));
                }
            }
        }
        None
    };
    let picked = match name {
        "Bash" | "bash" | "shell" | "exec_command" | "local_shell" | "container.exec" | "shell_command" => {
            first(&["command", "cmd", "description"])
        }
        "Read" | "Edit" | "Write" | "MultiEdit" | "NotebookEdit" | "read_file" | "write_file" | "edit_file" | "apply_patch" | "view"
        | "edit" | "write" | "multiedit" | "ls" => first(&["file_path", "path", "notebook_path", "input"]),
        "Grep" | "Glob" | "grep" | "glob" | "search" | "WebSearch" | "web_search" => first(&["pattern", "query", "path"]),
        "Agent" | "agent" | "Task" | "spawn_agent" => first(&["description", "task_name", "prompt"]),
        "js" => first(&["title", "code"]),
        "update_plan" => first(&["explanation"]),
        "todos" => {
            let todos = blocks(input.get("todos")).unwrap_or_default();
            let current = todos.iter().find(|todo| string(todo, "status") == Some("in_progress"));
            current
                .and_then(|todo| filled(todo.get("active_form")).or_else(|| filled(todo.get("content"))))
                .or_else(|| (!todos.is_empty()).then(|| format!("{} to-do{}", todos.len(), if todos.len() == 1 { "" } else { "s" })))
        }
        _ => first(&["command", "cmd", "description", "file_path", "path", "pattern", "query", "url", "prompt", "text", "message"]),
    };
    let summary = picked.unwrap_or_else(|| if input.is_empty() { String::new() } else { compact_json(input) });
    prefix(first_line(&summary), 200)
}

pub(crate) fn entry(id: String, kind: Kind, text: &str, stamp: Option<f64>) -> Entry {
    if text.len() > TEXT_LIMIT {
        let cut = String::from_utf8_lossy(&text.as_bytes()[..TEXT_LIMIT]).into_owned();
        return Entry {
            id,
            kind,
            text: format!("{cut}\n…"),
            timestamp: stamp,
            tool_id: None,
            queued: false,
            truncated: true,
            tool: None,
            outcome: None,
        };
    }
    Entry { id, kind, text: text.to_string(), timestamp: stamp, tool_id: None, queued: false, truncated: false, tool: None, outcome: None }
}

pub(crate) fn pretty(object: &Object) -> String {
    if object.is_empty() {
        return String::new();
    }
    crate::json::to_string_pretty(object).unwrap_or_default()
}

fn tool_call(id: String, block: &Object, stamp: Option<f64>) -> Entry {
    let name = string(block, "name").unwrap_or("tool");
    let empty = Object::new();
    let input = object(block, "input").unwrap_or(&empty);
    let mut made = entry(id, Kind::ToolCall { name: name.to_string(), summary: tool_summary(name, input) }, &pretty(input), stamp);
    made.tool_id = string(block, "id").map(str::to_string);
    made.tool = ToolDetail::from(name, input);
    made
}

/// One line for a Codex custom tool whose input is a string: the command inside an `exec`
/// cell, the first file of a patch, else the input's first line.
fn codex_cell_summary(name: &str, raw: &str) -> String {
    if name == "exec" {
        if let Some(command) = conversation::command_inside_cell(raw) {
            return prefix(command.split('\n').find(|line| !line.is_empty()).unwrap_or(&command), 200);
        }
    }
    if name == "apply_patch" || (name == "exec" && raw.contains("apply_patch(")) {
        let patch = if name == "exec" { conversation::patch_inside_cell(raw).unwrap_or_default() } else { raw.to_string() };
        let files = conversation::patch_files(&patch);
        if let Some(first) = files.first() {
            let file = first.path.rsplit('/').next().unwrap_or(&first.path);
            return if files.len() == 1 { file.to_string() } else { format!("{file} and {} more", files.len() - 1) };
        }
    }
    prefix(raw.split('\n').find(|line| !line.is_empty()).unwrap_or(""), 160)
}

fn append_user(raw: &str, id: String, stamp: Option<f64>, snapshot: &mut Snapshot) {
    let text = clean_user_text(raw);
    if text.is_empty() {
        return;
    }
    snapshot.entries.push(entry(id, Kind::User, &text, stamp));
    snapshot.last_prompt = Some(text);
    snapshot.turns += 1;
    snapshot.turn_in_progress = true;
}

fn remove_queued(snapshot: &mut Snapshot, text: &str) {
    if let Some(index) = snapshot.entries.iter().rposition(|entry| entry.queued && entry.text == text) {
        snapshot.entries.remove(index);
    }
}

fn tool_result(id: String, block: &Object, stamp: Option<f64>) -> Entry {
    let is_error = block.get("is_error").and_then(Value::as_bool).unwrap_or(false);
    let text = block_text(block.get("content"));
    let mut made = entry(id, Kind::ToolResult { is_error }, &text, stamp);
    made.tool_id = string(block, "tool_use_id").map(str::to_string);
    made.outcome = ToolOutcome::claude(&text, is_error);
    made
}

// MARK: Claude Code

fn parse_claude(record: &Object, line_offset: usize, snapshot: &mut Snapshot) {
    let kind = string(record, "type").unwrap_or("");
    let stamp = stamp(record);
    let line = format!("L{line_offset}");
    // The CLI's last word on its way out is a cost summary; anything after it is a resume.
    snapshot.exited = kind == "cost-state";
    match kind {
        "ai-title" => {
            if let Some(title) = filled(record.get("aiTitle")) {
                snapshot.title = Some(title);
            }
        }
        "last-prompt" => {
            if let Some(prompt) = filled(record.get("lastPrompt")) {
                snapshot.last_prompt = Some(prompt);
            }
        }
        "summary" => {
            if let Some(summary) = filled(record.get("summary")) {
                snapshot.entries.push(entry(line, Kind::System, &format!("Context compacted: {summary}"), stamp));
            }
        }
        "system" => match string(record, "subtype") {
            Some("turn_duration") => snapshot.turn_in_progress = false,
            Some("away_summary" | "compact_boundary") => {
                if let Some(content) = filled(record.get("content")) {
                    snapshot.entries.push(entry(line, Kind::System, &content, stamp));
                }
            }
            _ => {}
        },
        "queue-operation" => {
            // A message typed while the agent worked: Claude Code holds it and logs the queue.
            // `enqueue` shows it as queued; `remove` (absorbed into the turn, made the next
            // prompt, or cancelled) takes the queued copy away — the delivered copy follows as a
            // `queued_command` attachment or an ordinary user record.
            let Some(content) = filled(record.get("content")) else { return };
            match string(record, "operation") {
                Some("enqueue") => {
                    let text = clean_user_text(&content);
                    if text.is_empty() {
                        return;
                    }
                    let mut made = entry(line, Kind::User, &text, stamp);
                    made.queued = true;
                    snapshot.entries.push(made);
                }
                Some("remove" | "dequeue" | "pop" | "shift") => remove_queued(snapshot, &clean_user_text(&content)),
                _ => {}
            }
        }
        "attachment" => {
            // The queued message, at the moment the CLI folded it into the running turn.
            let Some(attachment) = object(record, "attachment").filter(|a| string(a, "type") == Some("queued_command")) else { return };
            let Some(prompt) = filled(attachment.get("prompt")) else { return };
            remove_queued(snapshot, &clean_user_text(&prompt));
            append_user(&prompt, line, stamp, snapshot);
        }
        "user" => {
            if is_true(record, "isSidechain") {
                return;
            }
            let Some(message) = object(record, "message") else { return };
            if let Some(text) = string(message, "content") {
                if !is_true(record, "isMeta") {
                    append_user(text, line, stamp, snapshot);
                }
                return;
            }
            let Some(blocks) = blocks(message.get("content")) else { return };
            for (index, block) in blocks.into_iter().enumerate() {
                let id = format!("L{line_offset}.{index}");
                match string(block, "type") {
                    Some("tool_result") => {
                        snapshot.entries.push(tool_result(id, block, stamp));
                        snapshot.turn_in_progress = true;
                    }
                    Some("text") => {
                        if is_true(record, "isMeta") {
                            continue;
                        }
                        if let Some(text) = filled(block.get("text")) {
                            append_user(&text, id, stamp, snapshot);
                        }
                    }
                    _ => {}
                }
            }
        }
        "assistant" => {
            if is_true(record, "isSidechain") {
                return;
            }
            let Some(message) = object(record, "message") else { return };
            if let Some(model) = filled(message.get("model")).filter(|model| model != "<synthetic>") {
                snapshot.model = Some(model);
            }
            let Some(blocks) = blocks(message.get("content")) else { return };
            for (index, block) in blocks.into_iter().enumerate() {
                let id = format!("L{line_offset}.{index}");
                match string(block, "type") {
                    Some("text") => {
                        if let Some(text) = filled(block.get("text")) {
                            snapshot.entries.push(entry(id, Kind::Assistant, &text, stamp));
                        }
                    }
                    Some("thinking") => {
                        if let Some(text) = filled(block.get("thinking")) {
                            snapshot.entries.push(entry(id, Kind::Thinking, &text, stamp));
                        }
                    }
                    Some("tool_use") => snapshot.entries.push(tool_call(id, block, stamp)),
                    _ => {}
                }
            }
            snapshot.turn_in_progress = string(message, "stop_reason") != Some("end_turn");
        }
        _ => {}
    }
}

// MARK: Codex

fn parse_codex(record: &Object, line_offset: usize, snapshot: &mut Snapshot) {
    let stamp = stamp(record);
    let Some(payload) = object(record, "payload") else { return };
    let id = format!("L{line_offset}");
    match string(record, "type") {
        Some("turn_context") => {
            if let Some(model) = filled(payload.get("model")) {
                snapshot.model = Some(model);
            }
        }
        Some("compacted") => snapshot.entries.push(entry(id, Kind::System, "Context compacted", stamp)),
        Some("event_msg") => match string(payload, "type") {
            Some("task_started") => snapshot.turn_in_progress = true,
            Some("task_complete") => snapshot.turn_in_progress = false,
            Some("turn_aborted") => {
                snapshot.turn_in_progress = false;
                snapshot.entries.push(entry(id, Kind::System, "Turn interrupted", stamp));
            }
            _ => {}
        },
        Some("response_item") => match string(payload, "type") {
            Some("message") => {
                let Some(text) = codex_text(payload.get("content")) else { return };
                match string(payload, "role") {
                    Some("user") => {
                        if !is_injected(&text) {
                            append_user(&text, id, stamp, snapshot);
                        }
                    }
                    Some("assistant") => snapshot.entries.push(entry(id, Kind::Assistant, &text, stamp)),
                    _ => {}
                }
            }
            Some("reasoning") => {
                let parts: Vec<&str> =
                    blocks(payload.get("summary")).unwrap_or_default().iter().filter_map(|part| string(part, "text")).collect();
                let text = parts.join("\n\n");
                if !text.is_empty() {
                    snapshot.entries.push(entry(id, Kind::Thinking, &text, stamp));
                }
            }
            Some("function_call" | "custom_tool_call") => {
                let name = string(payload, "name").unwrap_or("tool");
                let raw = string(payload, "arguments").or_else(|| string(payload, "input")).unwrap_or("");
                let input = decode(raw.as_bytes());
                let summary = input.as_ref().map(|input| tool_summary(name, input)).unwrap_or_else(|| codex_cell_summary(name, raw));
                let text = input.as_ref().map(pretty).unwrap_or_else(|| raw.to_string());
                let mut made = entry(id, Kind::ToolCall { name: name.to_string(), summary }, &text, stamp);
                made.tool_id = string(payload, "call_id").map(str::to_string);
                // A custom tool's input is one string (a patch, a cell of code): typed from that.
                made.tool = match &input {
                    Some(input) => ToolDetail::from(name, input),
                    None => ToolDetail::from(name, &Object::from_iter([("input".to_string(), Value::String(raw.to_string()))])),
                };
                snapshot.entries.push(made);
                snapshot.turn_in_progress = true;
            }
            Some("function_call_output" | "custom_tool_call_output") => {
                let (outcome, text) = ToolOutcome::codex(&block_text(payload.get("output")));
                let mut made = entry(id, Kind::ToolResult { is_error: false }, &text, stamp);
                made.tool_id = string(payload, "call_id").map(str::to_string);
                made.outcome = outcome;
                snapshot.entries.push(made);
            }
            _ => {}
        },
        _ => {}
    }
}

// MARK: Droid

fn parse_droid(record: &Object, line_offset: usize, snapshot: &mut Snapshot) {
    let stamp = stamp(record);
    match string(record, "type") {
        Some("session_start") => {
            if let Some(title) = filled(record.get("title")).filter(|title| title != "New Session") {
                snapshot.title = Some(title);
            }
        }
        Some("agent_turn_outcome") => snapshot.turn_in_progress = false,
        Some("message") => {
            let Some(message) = object(record, "message") else { return };
            let role = string(message, "role");
            let model = if record.get("model").is_some_and(Value::is_string) { record.get("model") } else { message.get("model") };
            if let Some(model) = filled(model) {
                snapshot.model = Some(model);
            }
            if let Some(text) = string(message, "content") {
                let id = format!("L{line_offset}");
                match role {
                    Some("user") => {
                        if !is_injected(text) {
                            append_user(text, id, stamp, snapshot);
                        }
                    }
                    Some("assistant") => snapshot.entries.push(entry(id, Kind::Assistant, text, stamp)),
                    _ => {}
                }
                return;
            }
            let Some(blocks) = blocks(message.get("content")) else { return };
            for (index, block) in blocks.into_iter().enumerate() {
                let id = format!("L{line_offset}.{index}");
                match string(block, "type") {
                    Some("text") => {
                        let Some(text) = filled(block.get("text")) else { continue };
                        if role == Some("user") {
                            if !is_injected(&text) {
                                append_user(&text, id, stamp, snapshot);
                            }
                        } else {
                            snapshot.entries.push(entry(id, Kind::Assistant, &text, stamp));
                        }
                    }
                    Some("thinking") => {
                        if let Some(text) = filled(block.get("thinking")) {
                            snapshot.entries.push(entry(id, Kind::Thinking, &text, stamp));
                        }
                    }
                    Some("tool_use") => {
                        snapshot.entries.push(tool_call(id, block, stamp));
                        snapshot.turn_in_progress = true;
                    }
                    Some("tool_result") => snapshot.entries.push(tool_result(id, block, stamp)),
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

// MARK: Reading

/// Parses the complete lines of `data`, whose first byte is at `base` in the file, and returns
/// how many bytes they were. A trailing partial line waits for the rest.
pub(crate) fn parse_lines(provider: Provider, data: &[u8], base: usize, snapshot: &mut Snapshot) -> usize {
    let mut offset = 0;
    while offset < data.len() {
        let Some(length) = data[offset..].iter().position(|byte| *byte == b'\n') else { break };
        if length > 1 {
            if let Some(record) = decode(&data[offset..offset + length]) {
                match provider {
                    Provider::ClaudeCode => parse_claude(&record, base + offset, snapshot),
                    Provider::Codex => parse_codex(&record, base + offset, snapshot),
                    Provider::Droid => parse_droid(&record, base + offset, snapshot),
                    Provider::Crush => {}
                }
            }
        }
        offset += length + 1;
    }
    offset
}

/// Brings `snapshot` up to date with what was appended to `file` since its `offset`.
pub fn read(provider: Provider, file: &Path, snapshot: &mut Snapshot) {
    let Ok(mut handle) = std::fs::File::open(file) else { return };
    let Ok(size) = handle.seek(SeekFrom::End(0)) else { return };
    // A file that shrank was rewritten: start over rather than read on from the middle of
    // something else.
    if size < snapshot.offset as u64 {
        *snapshot = Snapshot::default();
    }
    if size <= snapshot.offset as u64 || handle.seek(SeekFrom::Start(snapshot.offset as u64)).is_err() {
        return;
    }
    let mut data = Vec::new();
    if handle.read_to_end(&mut data).is_err() {
        return;
    }
    let base = snapshot.offset;
    snapshot.offset = base + parse_lines(provider, &data, base, snapshot);
}

/// What the end of a log says: its last `bytes`, from the first whole line in them.
///
/// A window that ends inside one very long record holds no whole record at all — Codex writes a
/// tool's output as one line, two megabytes at times — and would say nothing about the turn.
/// Such a window is widened until it holds a whole line, or the file.
pub fn tail(provider: Provider, file: &Path, bytes: u64) -> Snapshot {
    let Ok(mut handle) = std::fs::File::open(file) else { return Snapshot::default() };
    let Ok(size) = handle.seek(SeekFrom::End(0)) else { return Snapshot::default() };
    let mut window = bytes;
    loop {
        let mut snapshot = Snapshot::default();
        let from = size.saturating_sub(window);
        let mut data = Vec::new();
        if handle.seek(SeekFrom::Start(from)).is_err() || handle.read_to_end(&mut data).is_err() {
            return snapshot;
        }
        let mut start = 0;
        if from > 0 {
            start = data.iter().position(|byte| *byte == b'\n').map_or(data.len(), |newline| newline + 1);
            if data[start..].iter().all(|byte| matches!(byte, b'\n' | b' ')) {
                window *= 8;
                continue;
            }
        }
        // Entry ids are file offsets, as in a full read.
        let used = parse_lines(provider, &data[start..], from as usize + start, &mut snapshot);
        snapshot.offset = used;
        return snapshot;
    }
}

/// The default window of `tail`.
pub const TAIL_BYTES: u64 = 48 * 1024;
/// The default window of `head`.
pub const HEAD_BYTES: usize = 768 * 1024;

/// What the start of a log says: where the session ran, when it began, the first thing asked.
pub fn head(provider: Provider, file: &Path, bytes: usize) -> Head {
    let mut head = Head::default();
    let Ok(handle) = std::fs::File::open(file) else { return head };
    let mut data = Vec::new();
    if handle.take(bytes as u64).read_to_end(&mut data).is_err() {
        return head;
    }
    let mut offset = 0;
    while offset < data.len() && (head.first_prompt.is_none() || head.cwd.is_none()) {
        let Some(length) = data[offset..].iter().position(|byte| *byte == b'\n') else { break };
        let line = &data[offset..offset + length];
        offset += length + 1;
        if length <= 1 {
            continue;
        }
        let Some(record) = decode(line) else { continue };
        match provider {
            Provider::ClaudeCode => {
                if head.cwd.is_none() {
                    head.cwd = string(&record, "cwd").map(str::to_string);
                }
                if head.started_at.is_none() {
                    head.started_at = stamp(&record);
                }
                if head.first_prompt.is_none() && string(&record, "type") == Some("user") && !is_true(&record, "isMeta") {
                    head.first_prompt = user_text(object(&record, "message"));
                }
            }
            Provider::Codex => {
                if string(&record, "type") == Some("session_meta") {
                    if let Some(payload) = object(&record, "payload") {
                        head.cwd = string(payload, "cwd").map(str::to_string);
                        if let Some(date) = string(payload, "timestamp") {
                            head.started_at = parse_iso(date);
                        }
                    }
                }
                if head.first_prompt.is_none() && string(&record, "type") == Some("response_item") {
                    if let Some(payload) = object(&record, "payload") {
                        if string(payload, "type") == Some("message") && string(payload, "role") == Some("user") {
                            head.first_prompt = codex_text(payload.get("content")).filter(|text| !is_injected(text));
                        }
                    }
                }
            }
            Provider::Droid => {
                if string(&record, "type") == Some("session_start") {
                    head.cwd = string(&record, "cwd").map(str::to_string);
                }
                if head.started_at.is_none() {
                    head.started_at = stamp(&record);
                }
                if head.first_prompt.is_none() && string(&record, "type") == Some("message") {
                    if let Some(message) = object(&record, "message").filter(|m| string(m, "role") == Some("user")) {
                        head.first_prompt = user_text(Some(message)).filter(|text| !is_injected(text));
                    }
                }
            }
            // A database, not a log.
            Provider::Crush => return head,
        }
    }
    head
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(provider: Provider, lines: &[&str]) -> Snapshot {
        let mut data = lines.join("\n");
        data.push('\n');
        let mut snapshot = Snapshot::default();
        snapshot.offset = parse_lines(provider, data.as_bytes(), 0, &mut snapshot);
        snapshot
    }

    fn kinds(snapshot: &Snapshot) -> Vec<&str> {
        snapshot
            .entries
            .iter()
            .map(|entry| match entry.kind {
                Kind::User => "user",
                Kind::Assistant => "assistant",
                Kind::Thinking => "thinking",
                Kind::ToolCall { .. } => "call",
                Kind::ToolResult { .. } => "result",
                Kind::System => "system",
            })
            .collect()
    }

    #[test]
    fn a_claude_turn_is_read_block_by_block() {
        let read = snapshot(
            Provider::ClaudeCode,
            &[
                r#"{"type":"user","message":{"content":"<system-reminder>ignore</system-reminder>"}}"#,
                r#"{"type":"user","isMeta":true,"message":{"content":"meta"}}"#,
                r#"{"type":"user","timestamp":"2026-09-28T02:41:52Z","message":{"content":"  fix the tests  "}}"#,
                r#"{"type":"assistant","message":{"model":"claude-opus-5","stop_reason":"tool_use","content":[{"type":"thinking","thinking":"hm"},{"type":"text","text":"Looking."},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"cargo test\nsecond line"}}]}}"#,
                r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":[{"type":"text","text":"failed"},{"type":"image"}]}]}}"#,
                r#"{"type":"assistant","isSidechain":true,"message":{"model":"claude-haiku-4-5","content":[{"type":"text","text":"a subagent"}]}}"#,
                r#"{"type":"assistant","message":{"model":"<synthetic>","stop_reason":"end_turn","content":[{"type":"text","text":"Done."}]}}"#,
                r#"{"type":"ai-title","aiTitle":"Fix the tests"}"#,
            ],
        );
        assert_eq!(kinds(&read), ["user", "thinking", "assistant", "call", "result", "assistant"]);
        assert_eq!(read.entries[0].text, "fix the tests");
        assert_eq!(read.entries[0].timestamp, Some(1_790_563_312.0));
        assert_eq!(read.entries[3].kind, Kind::ToolCall { name: "Bash".into(), summary: "cargo test".into() });
        assert_eq!(read.entries[3].tool_id.as_deref(), Some("t1"));
        assert_eq!(read.entries[4].kind, Kind::ToolResult { is_error: true });
        assert_eq!(read.entries[4].text, "failed\n[image]");
        assert_eq!((read.turns, read.turn_in_progress, read.exited), (1, false, false));
        assert_eq!(read.model.as_deref(), Some("claude-opus-5"));
        assert_eq!(read.title.as_deref(), Some("Fix the tests"));
        assert_eq!(read.last_prompt.as_deref(), Some("fix the tests"));
        // Ids are file offsets: the first record starts at 0, a block carries its index.
        assert_eq!(read.entries[1].id, format!("{}.0", read.entries[2].id.trim_end_matches(".1")));
    }

    #[test]
    fn a_queued_message_shows_until_it_is_delivered_and_a_sign_off_is_only_the_last_word() {
        let queued = snapshot(Provider::ClaudeCode, &[r#"{"type":"queue-operation","operation":"enqueue","content":"and the docs"}"#]);
        assert!(queued.entries[0].queued);
        assert_eq!(queued.turns, 0);
        let delivered = snapshot(
            Provider::ClaudeCode,
            &[
                r#"{"type":"queue-operation","operation":"enqueue","content":"and the docs"}"#,
                r#"{"type":"attachment","attachment":{"type":"queued_command","prompt":"and the docs"}}"#,
                r#"{"type":"cost-state"}"#,
            ],
        );
        assert_eq!(delivered.entries.len(), 1);
        assert!(!delivered.entries[0].queued);
        assert_eq!(delivered.turns, 1);
        assert!(delivered.exited);
        let resumed = snapshot(Provider::ClaudeCode, &[r#"{"type":"cost-state"}"#, r#"{"type":"system","subtype":"turn_duration"}"#]);
        assert!(!resumed.exited);
    }

    #[test]
    fn user_text_reads_as_typed() {
        assert_eq!(clean_user_text("<command-name>/review</command-name><command-args>the diff</command-args>"), "/review the diff");
        assert_eq!(clean_user_text("<local-command-stdout>\u{1B}[1;32mok\u{1B}[0m\n</local-command-stdout>"), "ok");
        assert_eq!(clean_user_text("[Request interrupted by user]"), "");
        assert_eq!(title_from_prompt(Some("\n\nfirst line\nsecond")), "first line");
        assert_eq!(title_from_prompt(Some("   ")), "Untitled session");
        let long = "word ".repeat(20);
        let title = title_from_prompt(Some(&long));
        assert_eq!(title.chars().count(), 70);
        assert!(title.ends_with("word…"));
        let mut input = Object::new();
        input.insert("file_path".into(), Value::String("/a/b.rs".into()));
        assert_eq!(tool_summary("Read", &input), "/a/b.rs");
        assert_eq!(tool_summary("Unknown", &Object::new()), "");
        let mut odd = Object::new();
        odd.insert("n".into(), Value::String("a/b".into()));
        assert_eq!(tool_summary("Unknown", &odd), r#"{"n":"a\/b"}"#);
    }

    /// The field that says what a tool call did: a command's first line, the file, the pattern;
    /// for a tool nobody knows, its input as it came.
    #[test]
    fn tool_summaries_pick_the_telling_field() {
        let input = |json: serde_json::Value| json.as_object().cloned().unwrap();
        assert_eq!(
            tool_summary("Bash", &input(serde_json::json!({"command": "git status\ngit diff", "description": "Look"}))),
            "git status"
        );
        assert_eq!(tool_summary("Edit", &input(serde_json::json!({"file_path": "/a/b.swift", "old_string": "x"}))), "/a/b.swift");
        assert_eq!(tool_summary("Grep", &input(serde_json::json!({"pattern": "TODO", "path": "/a"}))), "TODO");
        assert_eq!(tool_summary("Weird", &input(serde_json::json!({"zzz": 1}))), r#"{"zzz":1}"#);
    }

    #[test]
    fn codex_and_droid_turns() {
        let codex = snapshot(
            Provider::Codex,
            &[
                r#"{"type":"turn_context","payload":{"model":"gpt-5.5"}}"#,
                r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>x</environment_context>"}]}}"#,
                r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"add a flag"}]}}"#,
                r#"{"type":"event_msg","payload":{"type":"task_started"}}"#,
                r#"{"type":"response_item","payload":{"type":"reasoning","summary":[{"text":"one"},{"text":"two"}]}}"#,
                r#"{"type":"response_item","payload":{"type":"function_call","name":"shell","call_id":"c1","arguments":"{\"command\":[\"ls\",\"-la\"]}"}}"#,
                r#"{"type":"response_item","payload":{"type":"custom_tool_call","name":"apply_patch","call_id":"c2","input":"*** Begin Patch\n*** Update File: a.rs"}}"#,
                r#"{"type":"response_item","payload":{"type":"function_call_output","call_id":"c1","output":"total 0"}}"#,
                r#"{"type":"event_msg","payload":{"type":"turn_aborted"}}"#,
            ],
        );
        assert_eq!(kinds(&codex), ["user", "thinking", "call", "call", "result", "system"]);
        assert_eq!(codex.entries[1].text, "one\n\ntwo");
        assert_eq!(codex.entries[2].kind, Kind::ToolCall { name: "shell".into(), summary: "ls -la".into() });
        assert_eq!(codex.entries[3].kind, Kind::ToolCall { name: "apply_patch".into(), summary: "a.rs".into() });
        assert_eq!((codex.turns, codex.turn_in_progress, codex.model.as_deref()), (1, false, Some("gpt-5.5")));

        let droid = snapshot(
            Provider::Droid,
            &[
                r#"{"type":"session_start","title":"New Session","cwd":"/w"}"#,
                r#"{"type":"message","model":"claude-opus-5","message":{"role":"user","content":[{"type":"text","text":"hello"}]}}"#,
                r#"{"type":"message","message":{"role":"assistant","content":[{"type":"text","text":"hi"},{"type":"tool_use","id":"t","name":"ls","input":{"path":"."}}]}}"#,
                r#"{"type":"agent_turn_outcome"}"#,
            ],
        );
        assert_eq!(kinds(&droid), ["user", "assistant", "call"]);
        assert_eq!((droid.title.as_deref(), droid.turns, droid.turn_in_progress), (None, 1, false));
    }

    /// A two-megabyte record written sixty-four kilobytes at a time arrives once, whole, and a
    /// log that was rewritten shorter is read again from its start.
    #[test]
    fn a_long_record_written_in_pieces_arrives_whole_and_a_shrunk_log_starts_over() {
        let path = std::env::temp_dir().join(format!("baboon-transcript-pieces-{}.jsonl", std::process::id()));
        let long = "y".repeat(2 * 1024 * 1024);
        let whole = [
            r#"{"type":"user","message":{"content":"the first prompt"}}"#.to_string(),
            format!(r#"{{"type":"assistant","message":{{"stop_reason":"end_turn","content":[{{"type":"text","text":"{long}"}}]}}}}"#),
            r#"{"type":"user","message":{"content":"the last prompt"}}"#.to_string(),
        ]
        .join("\n")
            + "\n";
        std::fs::write(&path, &whole).unwrap();
        let mut reference = Snapshot::default();
        read(Provider::ClaudeCode, &path, &mut reference);
        assert_eq!(reference.entries.len(), 3);

        std::fs::write(&path, b"").unwrap();
        let mut followed = Snapshot::default();
        for piece in whole.as_bytes().chunks(64 * 1024) {
            std::fs::OpenOptions::new().append(true).open(&path).and_then(|mut f| std::io::Write::write_all(&mut f, piece)).unwrap();
            read(Provider::ClaudeCode, &path, &mut followed);
        }
        assert_eq!(followed.entries.len(), reference.entries.len(), "every record written arrived, once");
        assert_eq!(followed.offset, whole.len());
        assert_eq!(followed.turns, reference.turns);

        // Rewritten shorter: what was read is let go, and the new file is read from its start.
        std::fs::write(&path, "{\"type\":\"user\",\"message\":{\"content\":\"a new start\"}}\n").unwrap();
        read(Provider::ClaudeCode, &path, &mut followed);
        assert_eq!(followed.entries.len(), 1);
        assert_eq!(followed.entries[0].text, "a new start");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_head_and_the_tail_of_a_file() {
        let path = std::env::temp_dir().join(format!("baboon-transcript-{}.jsonl", std::process::id()));
        let long = "x".repeat(TEXT_LIMIT + 50);
        let lines = [
            r#"{"type":"mode","cwd":"/work/tree","timestamp":"2026-09-28T02:41:52Z"}"#.to_string(),
            r#"{"type":"user","message":{"content":[{"type":"text","text":"<system-reminder>no</system-reminder>"},{"type":"text","text":"the first prompt"}]}}"#.to_string(),
            format!(r#"{{"type":"assistant","message":{{"stop_reason":"end_turn","content":[{{"type":"text","text":"{long}"}}]}}}}"#),
            r#"{"type":"user","message":{"content":"the last prompt"}}"#.to_string(),
        ];
        std::fs::write(&path, lines.join("\n") + "\n{\"type\":\"partial").unwrap();
        let head = head(Provider::ClaudeCode, &path, HEAD_BYTES);
        assert_eq!(
            head,
            Head { cwd: Some("/work/tree".into()), first_prompt: Some("the first prompt".into()), started_at: Some(1_790_563_312.0) }
        );

        // A small window lands inside the long record: it is dropped, and what follows is read.
        let end = tail(Provider::ClaudeCode, &path, 200);
        assert_eq!(end.last_prompt.as_deref(), Some("the last prompt"));
        assert_eq!((end.turns, end.turn_in_progress), (1, true));
        // A window holding no whole line at all is widened until it does.
        let ended = std::env::temp_dir().join(format!("baboon-transcript-ended-{}.jsonl", std::process::id()));
        std::fs::write(&ended, lines.join("\n") + "\n").unwrap();
        let widened = tail(Provider::ClaudeCode, &ended, 5);
        assert_eq!(widened.last_prompt.as_deref(), Some("the last prompt"));
        let _ = std::fs::remove_file(&ended);

        // A full read clips the long entry and waits for the partial line.
        let mut whole = Snapshot::default();
        read(Provider::ClaudeCode, &path, &mut whole);
        assert_eq!(whole.turns, 2);
        assert!(whole.entries[1].truncated && whole.entries[1].text.ends_with("\n…"));
        let before = whole.offset;
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .and_then(|mut f| std::io::Write::write_all(&mut f, b"\"}\n{\"type\":\"cost-state\"}\n"))
            .unwrap();
        read(Provider::ClaudeCode, &path, &mut whole);
        assert!(whole.offset > before && whole.exited);
        assert_eq!(whole.entries.len(), 3);
        let _ = std::fs::remove_file(&path);
    }
}

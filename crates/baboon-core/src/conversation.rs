//! The conversation in blocks.
//!
//! **What a tool call is** (`ToolDetail`): typed from its input as the log is parsed, so a step
//! can be drawn as the thing it is — a command with its output, an edit as a diff, a file read
//! as a link into the file — and no view ever opens the input's JSON to find out. Every
//! harness's tools fold into the same few kinds (Claude Code's `Bash`, Codex's `exec_command`
//! and Droid's shell are all a command); a tool with no kind of its own keeps its name and
//! shows its input as it is.
//!
//! **How it went** (`ToolOutcome`): read from the framing the harness puts around the output —
//! Codex writes the exit code and the wall time above every command's output, Claude Code
//! writes `Exit code N` at the head of a failed one — and taken off it, so the output reads as
//! the program wrote it and the numbers sit in the step's header.
//!
//! **Turns and steps** (`fold`): a turn is what one prompt set in motion — the prompt, the
//! steps the agent took, what it thought along the way and what it said at the end — and a step
//! is one tool call paired with its result, so a command and its output are one thing on
//! screen, an edit is one diff, and a call whose result has not come reads as running. Folded
//! from the transcript's entries off the window's thread, every time the log grows; ids are the
//! entries' own, so a block keeps its state across folds.

use crate::changes::{FileDiff, Hunk, Line, LineKind};
use crate::markdown::{self, Chunk};
use crate::transcript::{Entry, Kind, TEXT_LIMIT};
use serde_json::{Map, Value};
use std::collections::HashMap;

type Object = Map<String, Value>;

// MARK: What a tool call is

#[derive(Debug, Clone, PartialEq)]
pub enum ToolDetail {
    /// A shell command.
    Command { command: String, description: Option<String> },
    /// A script the harness ran for the agent (Codex's `js`, its `exec` cells): code, not a line.
    Script { code: String, title: Option<String> },
    /// A file read, with the lines asked for when only some were.
    Read { path: String, offset: Option<i64>, limit: Option<i64> },
    /// A folder listed.
    List { path: String },
    /// A replacement in one file, as a diff of the lines that changed.
    Edit { path: String, diff: Vec<Line>, truncated: bool },
    /// A whole file written, its lines all new.
    Write { path: String, lines: Vec<Line>, truncated: bool },
    /// A patch over one or more files (Codex's `apply_patch`), each as a diff.
    Patch(Vec<PatchFile>),
    /// A search for a pattern in a place (Grep, Glob, and their kin).
    Search { pattern: String, path: Option<String>, glob: Option<String> },
    /// A page fetched or a query put to the web.
    Web(String),
    /// A sub-agent set to work: what it was asked, in short and in full.
    Agent { description: String, prompt: String },
    /// The agent's plan: each step with where it stands.
    Plan(Vec<PlanStep>),
    /// Questions put to the user.
    Question(Vec<String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchChange {
    Add,
    Update,
    Delete,
}

/// One file of a patch: what happened to it and the lines that changed.
#[derive(Debug, Clone, PartialEq)]
pub struct PatchFile {
    pub id: usize,
    pub path: String,
    pub change: PatchChange,
    /// Where an updated file was moved to, when the patch moved it.
    pub moved_to: Option<String>,
    pub diff: FileDiff,
}

/// One step of a plan the agent keeps, with where it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanStep {
    pub text: String,
    /// `pending`, `in_progress` or `completed`, as the harness spells it.
    pub status: String,
}

/// Most lines a diff keeps.
pub const LINE_LIMIT: usize = 400;

fn filled(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Longest text kept in a detail's strings; the rest stays in the log.
pub fn clip(text: &str) -> String {
    if text.len() > TEXT_LIMIT {
        format!("{}\n…", String::from_utf8_lossy(&text.as_bytes()[..TEXT_LIMIT]))
    } else {
        text.to_string()
    }
}

impl ToolDetail {
    pub fn command(command: &str) -> ToolDetail {
        ToolDetail::Command { command: command.to_string(), description: None }
    }

    /// A short word for the kind, for a tally and a tooltip.
    pub fn noun(&self) -> &'static str {
        match self {
            ToolDetail::Command { .. } => "command",
            ToolDetail::Script { .. } => "script",
            ToolDetail::Read { .. } => "read",
            ToolDetail::List { .. } => "listing",
            ToolDetail::Edit { .. } => "edit",
            ToolDetail::Write { .. } => "file written",
            ToolDetail::Patch(_) => "patch",
            ToolDetail::Search { .. } => "search",
            ToolDetail::Web(_) => "web",
            ToolDetail::Agent { .. } => "sub-agent",
            ToolDetail::Plan(_) => "plan",
            ToolDetail::Question(_) => "question",
        }
    }

    /// The file a step is about, when it is about one.
    pub fn path(&self) -> Option<&str> {
        match self {
            ToolDetail::Read { path, .. } | ToolDetail::List { path } | ToolDetail::Edit { path, .. } | ToolDetail::Write { path, .. } => {
                Some(path)
            }
            ToolDetail::Patch(files) => files.first().map(|file| file.path.as_str()),
            _ => None,
        }
    }

    /// The files a step changed, in order.
    pub fn changed_paths(&self) -> Vec<&str> {
        match self {
            ToolDetail::Edit { path, .. } | ToolDetail::Write { path, .. } => vec![path],
            ToolDetail::Patch(files) => files.iter().map(|file| file.path.as_str()).collect(),
            _ => Vec::new(),
        }
    }

    /// The kind of a call, from the tool's name and input, for any harness. `None` for a tool
    /// that has no kind here; its name and input still show.
    pub fn from(name: &str, input: &Object) -> Option<ToolDetail> {
        let string = |keys: &[&str]| -> Option<String> {
            keys.iter().find_map(|key| match input.get(*key)? {
                Value::String(text) => filled(text),
                Value::Array(list) if !list.is_empty() => {
                    list.iter().map(Value::as_str).collect::<Option<Vec<_>>>().map(|parts| parts.join(" "))
                }
                _ => None,
            })
        };
        let int = |key: &str| -> Option<i64> {
            match input.get(key)? {
                Value::Number(number) => number.as_i64().or_else(|| number.as_f64().map(|value| value as i64)),
                Value::String(text) => text.parse().ok(),
                _ => None,
            }
        };
        let raw = |keys: &[&str]| -> &str { keys.iter().find_map(|key| input.get(*key).and_then(Value::as_str)).unwrap_or("") };
        let objects = |key: &str| -> Option<Vec<&Object>> { input.get(key)?.as_array()?.iter().map(Value::as_object).collect() };
        let steps = |list: Vec<&Object>, key: &str| -> Option<ToolDetail> {
            let steps: Vec<PlanStep> = list
                .iter()
                .filter_map(|step| {
                    let text = filled(step.get(key)?.as_str()?)?;
                    Some(PlanStep { text, status: step.get("status").and_then(Value::as_str).unwrap_or("pending").to_string() })
                })
                .collect();
            (!steps.is_empty()).then_some(ToolDetail::Plan(steps))
        };
        match name {
            "Bash" | "bash" | "shell" | "shell_command" | "local_shell" | "container.exec" | "Monitor" | "run_terminal_cmd"
            | "execute_command" => {
                Some(ToolDetail::Command { command: clip(&string(&["command", "cmd"])?), description: string(&["description"]) })
            }
            "exec_command" => Some(ToolDetail::Command { command: clip(&string(&["cmd", "command"])?), description: None }),
            "exec" => {
                // A Codex cell: JavaScript that calls `tools.exec_command({cmd: "…"})`, or hands
                // a patch to `tools.apply_patch(…)`. The command or the patch is what the reader
                // wants; the cell itself is there when they want that too.
                let code = string(&["input", "code"])?;
                if let Some(command) = command_inside_cell(&code) {
                    return Some(ToolDetail::Command { command: clip(&command), description: None });
                }
                if let Some(files) = patch_inside_cell(&code).map(|patch| patch_files(&patch)).filter(|files| !files.is_empty()) {
                    return Some(ToolDetail::Patch(files));
                }
                Some(ToolDetail::Script { code: clip(&code), title: None })
            }
            "js" => Some(ToolDetail::Script { code: clip(&string(&["code"])?), title: string(&["title"]) }),
            "Read" | "read_file" | "view_file" | "open_file" | "view" => Some(ToolDetail::Read {
                path: string(&["file_path", "path", "target_file"])?,
                offset: int("offset").or_else(|| int("start_line")),
                limit: int("limit").or_else(|| int("end_line")),
            }),
            "LS" | "ls" | "list_dir" | "list_directory" => {
                Some(ToolDetail::List { path: string(&["directory_path", "path", "directory"])? })
            }
            "Edit" | "edit" | "edit_file" | "str_replace_editor" | "str_replace_based_edit_tool" => {
                let path = string(&["file_path", "path"])?;
                let (diff, truncated) = edit_lines(raw(&["old_string", "old_str"]), raw(&["new_string", "new_str"]), 0);
                Some(ToolDetail::Edit { path, diff, truncated })
            }
            "MultiEdit" | "multiedit" => {
                let path = string(&["file_path"])?;
                let edits = objects("edits")?;
                let (mut lines, mut truncated): (Vec<Line>, bool) = (Vec::new(), false);
                for (index, edit) in edits.iter().enumerate() {
                    let text = |key: &str| edit.get(key).and_then(Value::as_str).unwrap_or("");
                    let (part, cut) = edit_lines(text("old_string"), text("new_string"), lines.len() + index);
                    if index > 0 {
                        lines.push(Line {
                            id: lines.len() + index,
                            kind: LineKind::HunkHeader,
                            text: "…".into(),
                            old_number: None,
                            new_number: None,
                        });
                    }
                    lines.extend(part);
                    truncated = truncated || cut;
                    if lines.len() > LINE_LIMIT {
                        truncated = true;
                        break;
                    }
                }
                lines.truncate(LINE_LIMIT);
                Some(ToolDetail::Edit { path, diff: lines, truncated })
            }
            "Write" | "write" | "write_file" | "create_file" => {
                let path = string(&["file_path", "path", "target_file"])?;
                let (lines, truncated) = edit_lines("", raw(&["content", "contents"]), 0);
                Some(ToolDetail::Write { path, lines, truncated })
            }
            "NotebookEdit" => {
                let path = string(&["notebook_path"])?;
                let (diff, truncated) = edit_lines("", raw(&["new_source"]), 0);
                Some(ToolDetail::Edit { path, diff, truncated })
            }
            "apply_patch" => Some(patch_files(&string(&["input", "patch"])?)).filter(|files| !files.is_empty()).map(ToolDetail::Patch),
            "Grep" | "grep" | "rg" | "Glob" | "glob" | "search" | "codebase_search" | "grep_search" | "file_search" | "search_files"
            | "sourcegraph" => Some(ToolDetail::Search {
                pattern: string(&["pattern", "query", "regex"])?,
                path: string(&["path", "target_directory", "directory"]),
                glob: string(&["glob", "include", "type"]),
            }),
            "WebFetch" | "web_fetch" | "fetch" | "download" => string(&["url"]).map(ToolDetail::Web),
            "WebSearch" | "web_search" => string(&["query"]).map(ToolDetail::Web),
            "Agent" | "agent" | "Task" | "spawn_agent" | "send_message" => {
                let description = string(&["description", "task_name", "name", "target"]).unwrap_or_else(|| "Sub-agent".to_string());
                let prompt = string(&["prompt", "message"]).unwrap_or_default();
                // Codex's messages between agents are sealed; a sealed one says nothing on screen.
                Some(ToolDetail::Agent { description, prompt: if prompt.starts_with("gAAAA") { String::new() } else { clip(&prompt) } })
            }
            // Crush's to-do list, rewritten whole at each call: the plan as it now stands.
            "todos" => steps(objects("todos")?, "content"),
            "update_plan" => steps(objects("plan")?, "step"),
            "AskUserQuestion" | "question" | "request_user_input" | "request_user_input_async" => {
                let titles: Vec<String> = objects("questions")?
                    .iter()
                    .filter_map(|q| q.get("question").or_else(|| q.get("title")).and_then(Value::as_str).and_then(filled))
                    .collect();
                (!titles.is_empty()).then_some(ToolDetail::Question(titles))
            }
            _ => None,
        }
    }
}

/// The commands a Codex cell runs — the `cmd` of every `exec_command` call in it, one per line
/// — whatever quotes and spacing the agent wrote them with. `None` when the cell's commands are
/// not literal (built from variables), when it reads as code instead.
pub fn command_inside_cell(code: &str) -> Option<String> {
    let mut commands: Vec<String> = Vec::new();
    let mut from = 0;
    while let Some(call) = code[from..].find("exec_command(") {
        from += call + "exec_command(".len();
        let Some(key) = code[from..].find("cmd") else { break };
        // Past the key's own closing quote when it has one, the colon and any space.
        let mut index = from + key + 3;
        let at = |index: usize| code[index..].chars().next();
        if matches!(at(index), Some('"' | '\'')) {
            index += 1;
        }
        while let Some(c) = at(index).filter(|c| *c == ':' || c.is_whitespace()) {
            index += c.len_utf8();
        }
        if let Some(literal) = js_string_literal(code, index).as_deref().and_then(filled) {
            commands.push(literal);
        }
        from = index;
    }
    (!commands.is_empty()).then(|| commands.join("\n"))
}

/// The patch a Codex cell applies: the literal handed to `apply_patch(`.
pub fn patch_inside_cell(code: &str) -> Option<String> {
    let call = code.find("apply_patch(")? + "apply_patch(".len();
    let space: usize = code[call..].chars().take_while(|c| c.is_whitespace()).map(char::len_utf8).sum();
    js_string_literal(code, call + space).filter(|literal| literal.contains("*** Begin Patch"))
}

/// The JavaScript string literal starting at byte `start` — double, single or back quoted, its
/// escapes resolved — or `None` when what is there is not a literal.
pub fn js_string_literal(code: &str, start: usize) -> Option<String> {
    let mut chars = code.get(start..)?.chars();
    let quote = chars.next().filter(|c| matches!(c, '"' | '\'' | '`'))?;
    let mut out = String::new();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                other => out.push(other),
            }
        } else if c == quote {
            return Some(out);
        } else {
            out.push(c);
        }
    }
    None
}

// MARK: Diffs from an edit

/// Texts longer than this many lines are not aligned line by line.
pub const ALIGN_LIMIT: usize = 300;

fn split_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<&str> = text.split('\n').collect();
    // A trailing newline is not an empty last line.
    if lines.last() == Some(&"") {
        lines.pop();
    }
    lines
}

/// The lines that changed between two texts, as a diff reads: a shortest edit script over
/// lines, so a replacement that touched two lines of twenty shows the two, not the twenty
/// twice. The texts an edit carries are small; a big one is compared roughly (every old line
/// removed, every new line added) rather than at a cost that grows with both lengths.
pub fn edit_lines(old: &str, new: &str, first_id: usize) -> (Vec<Line>, bool) {
    let (a, b) = (split_lines(old), split_lines(new));
    let mut out: Vec<Line> = Vec::new();
    let mut truncated = false;
    let mut add = |kind: LineKind, text: &str| {
        if out.len() >= LINE_LIMIT {
            truncated = true;
        } else {
            out.push(Line { id: first_id + out.len(), kind, text: text.to_string(), old_number: None, new_number: None });
        }
    };
    if a.len() > ALIGN_LIMIT || b.len() > ALIGN_LIMIT {
        a.iter().for_each(|line| add(LineKind::Removed, line));
        b.iter().for_each(|line| add(LineKind::Added, line));
        return (out, truncated);
    }
    // Longest common subsequence over lines, walked back into removed / added / kept.
    let (n, m) = (a.len(), b.len());
    let mut table = vec![0usize; (n + 1) * (m + 1)];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let index = i * (m + 1) + j;
            table[index] = if a[i] == b[j] { table[index + m + 2] + 1 } else { table[index + m + 1].max(table[index + 1]) };
        }
    }
    let (mut i, mut j) = (0, 0);
    let (mut removed, mut added): (Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new());
    while i < n && j < m {
        if a[i] == b[j] {
            removed.drain(..).for_each(|line| add(LineKind::Removed, line));
            added.drain(..).for_each(|line| add(LineKind::Added, line));
            add(LineKind::Context, a[i]);
            i += 1;
            j += 1;
        } else if table[i * (m + 1) + j + 1] >= table[(i + 1) * (m + 1) + j] {
            added.push(b[j]);
            j += 1;
        } else {
            removed.push(a[i]);
            i += 1;
        }
    }
    removed.extend(&a[i..]);
    added.extend(&b[j..]);
    removed.iter().for_each(|line| add(LineKind::Removed, line));
    added.iter().for_each(|line| add(LineKind::Added, line));
    (out, truncated)
}

/// Codex's patch format, read into files and diffs: `*** Begin Patch`, then for each file
/// `*** Add File:`, `*** Update File:` (with an optional `*** Move to:`) or `*** Delete File:`,
/// hunks opening with `@@`, lines marked ` `, `+`, `-`, and `*** End Patch`.
pub fn patch_files(text: &str) -> Vec<PatchFile> {
    struct Open {
        path: String,
        change: PatchChange,
        moved_to: Option<String>,
        hunks: Vec<Hunk>,
        lines: Vec<Line>,
        header: String,
    }
    fn close_hunk(open: &mut Open) {
        if !open.lines.is_empty() {
            let hunk = Hunk { id: open.hunks.len(), header: std::mem::take(&mut open.header), lines: std::mem::take(&mut open.lines) };
            open.hunks.push(hunk);
        }
    }
    fn close_file(current: &mut Option<Open>, files: &mut Vec<PatchFile>) {
        if let Some(mut open) = current.take() {
            close_hunk(&mut open);
            let diff = FileDiff { path: open.path.clone(), hunks: open.hunks, is_binary: false };
            files.push(PatchFile { id: files.len(), path: open.path, change: open.change, moved_to: open.moved_to, diff });
        }
    }
    let mut files: Vec<PatchFile> = Vec::new();
    let mut current: Option<Open> = None;
    let mut line_id = 0;
    let begin = |path: &str, change| {
        Some(Open { path: path.to_string(), change, moved_to: None, hunks: Vec::new(), lines: Vec::new(), header: String::new() })
    };
    for line in text.split('\n') {
        if line.starts_with("*** Begin Patch") || line.starts_with("*** End Patch") {
            close_file(&mut current, &mut files);
        } else if let Some(path) = line.strip_prefix("*** Add File: ") {
            close_file(&mut current, &mut files);
            current = begin(path, PatchChange::Add);
        } else if let Some(path) = line.strip_prefix("*** Update File: ") {
            close_file(&mut current, &mut files);
            current = begin(path, PatchChange::Update);
        } else if let Some(path) = line.strip_prefix("*** Delete File: ") {
            close_file(&mut current, &mut files);
            current = begin(path, PatchChange::Delete);
            close_file(&mut current, &mut files);
        } else if let Some(path) = line.strip_prefix("*** Move to: ") {
            if let Some(open) = current.as_mut() {
                open.moved_to = Some(path.to_string());
            }
        } else if let Some(open) = current.as_mut() {
            if let Some(header) = line.strip_prefix("@@") {
                close_hunk(open);
                open.header = header.trim().to_string();
                continue;
            }
            if open.lines.len() >= LINE_LIMIT {
                continue;
            }
            let (kind, body) = match line.chars().next() {
                Some('+') => (LineKind::Added, &line[1..]),
                Some('-') => (LineKind::Removed, &line[1..]),
                Some(' ') => (LineKind::Context, &line[1..]),
                None => (LineKind::Context, ""),
                Some(_) => continue,
            };
            open.lines.push(Line { id: line_id, kind, text: body.to_string(), old_number: None, new_number: None });
            line_id += 1;
        }
    }
    close_file(&mut current, &mut files);
    files
}

// MARK: How a call went

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ToolOutcome {
    pub exit_code: Option<i64>,
    /// Seconds.
    pub wall_time: Option<f64>,
}

impl ToolOutcome {
    /// Reads Codex's framing off a tool output, in its three shapes: the `Chunk ID` header of
    /// `exec_command`, the `Script completed` / `Script failed` header of an `exec` cell, and
    /// the JSON envelope its earlier `shell` tool wrote. Anything else is left as it is.
    pub fn codex(text: &str) -> (Option<ToolOutcome>, String) {
        let (completed, failed) = (text.starts_with("Script completed"), text.starts_with("Script failed"));
        if text.starts_with("Chunk ID:") || completed || failed {
            let mut outcome = ToolOutcome::default();
            let mut body = text;
            if let Some(marker) = text.find("\nOutput:\n") {
                body = &text[marker + "\nOutput:\n".len()..];
                for line in text[..marker].split('\n').filter(|line| !line.is_empty()) {
                    if let Some(code) = line.find("Process exited with code ") {
                        outcome.exit_code = line[code + "Process exited with code ".len()..].trim_matches(' ').parse().ok();
                    } else if let Some(rest) = line.strip_prefix("Wall time") {
                        outcome.wall_time =
                            rest.trim_matches([':', ' ']).split(' ').find(|part| !part.is_empty()).and_then(|number| number.parse().ok());
                    }
                }
                if outcome.exit_code.is_none() && (completed || failed) {
                    outcome.exit_code = Some(i64::from(failed));
                }
            } else if failed {
                outcome.exit_code = Some(1);
            }
            return (Some(outcome), body.to_string());
        }
        if text.starts_with("{\"output\"") && text.len() < 1_000_000 {
            if let Ok(Value::Object(object)) = serde_json::from_str::<Value>(text) {
                if let Some(output) = object.get("output").and_then(Value::as_str) {
                    let metadata = object.get("metadata").and_then(Value::as_object);
                    let outcome = ToolOutcome {
                        exit_code: metadata.and_then(|m| m.get("exit_code")).and_then(Value::as_i64),
                        wall_time: metadata.and_then(|m| m.get("duration_seconds")).and_then(Value::as_f64),
                    };
                    return (Some(outcome), output.to_string());
                }
            }
        }
        (None, text.to_string())
    }

    /// Crush's: its `bash` tool puts `Exit code N` (or `Command was aborted before completion`)
    /// on the last line of a failed command's output, and records the command's start and end,
    /// in milliseconds, in the result's metadata. The line is taken off and the two become numbers.
    pub fn crush(text: &str, name: Option<&str>, metadata: Option<&str>) -> (Option<ToolOutcome>, String) {
        if !matches!(name, Some("bash" | "job_output")) {
            return (None, text.to_string());
        }
        let mut outcome = ToolOutcome::default();
        let times = metadata
            .filter(|m| m.len() < 1_000_000)
            .and_then(|m| serde_json::from_str::<Value>(m).ok())
            .and_then(|object| Some((object.get("start_time")?.as_f64()?, object.get("end_time")?.as_f64()?)));
        if let Some((start, end)) = times.filter(|(start, end)| *start > 0.0 && end >= start) {
            outcome.wall_time = Some((end - start) / 1000.0);
        }
        let trimmed = text.trim();
        let last_line = trimmed.rsplit('\n').next().unwrap_or(trimmed);
        let mut body = text.to_string();
        let code = last_line.strip_prefix("Exit code ").and_then(|rest| {
            let digits: String = rest.chars().take_while(|c| c.is_numeric() || *c == '-').collect();
            digits.parse::<i64>().ok()
        });
        if let Some(code) = code {
            outcome.exit_code = Some(code);
            body = trimmed[..trimmed.len() - last_line.len()].trim_matches(['\n', '\r']).to_string();
        } else if last_line == "Command was aborted before completion" {
            outcome.exit_code = Some(130);
        } else {
            outcome.exit_code = Some(0);
        }
        (Some(outcome), body)
    }

    /// Claude Code's: a failed command's result starts with its exit code.
    pub fn claude(text: &str, is_error: bool) -> Option<ToolOutcome> {
        if !is_error {
            return None;
        }
        let code =
            text.strip_prefix("Exit code ").and_then(|rest| rest.chars().take_while(|c| c.is_numeric()).collect::<String>().parse().ok());
        Some(ToolOutcome { exit_code: code, wall_time: None })
    }
}

// MARK: Turns and steps

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepStatus {
    /// Called; no result yet, and the turn is still going.
    Running,
    Done,
    /// The tool said so: an error result, or a command that exited with a code.
    Failed,
    /// No result came and the turn ended: the call was interrupted.
    Interrupted,
}

/// A tool call and what came back, as one block.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub id: String,
    pub call: Entry,
    pub result: Option<Entry>,
    pub status: StepStatus,
    /// The result's time less the call's, or the wall time the harness reported.
    pub duration: Option<f64>,
}

impl Step {
    pub fn name(&self) -> &str {
        match &self.call.kind {
            Kind::ToolCall { name, .. } => name,
            _ => "tool",
        }
    }

    pub fn summary(&self) -> &str {
        match &self.call.kind {
            Kind::ToolCall { summary, .. } => summary,
            _ => "",
        }
    }

    pub fn detail(&self) -> Option<&ToolDetail> {
        self.call.tool.as_ref()
    }

    pub fn exit_code(&self) -> Option<i64> {
        self.result.as_ref()?.outcome?.exit_code
    }

    /// The file a step is about, when it is about one.
    pub fn path(&self) -> Option<&str> {
        self.detail()?.path()
    }
}

/// One thing inside a turn, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Step(Box<Step>),
    Thinking(Entry),
    Reply(Entry),
    Note(Entry),
    Queued(Entry),
}

impl Item {
    pub fn id(&self) -> &str {
        match self {
            Item::Step(step) => &step.id,
            Item::Thinking(entry) | Item::Reply(entry) | Item::Note(entry) | Item::Queued(entry) => &entry.id,
        }
    }

    pub fn timestamp(&self) -> Option<f64> {
        match self {
            Item::Step(step) => step.result.as_ref().and_then(|result| result.timestamp).or(step.call.timestamp),
            Item::Thinking(entry) | Item::Reply(entry) | Item::Note(entry) | Item::Queued(entry) => entry.timestamp,
        }
    }

    pub fn is_step(&self) -> bool {
        matches!(self, Item::Step(_))
    }
}

/// An item by id and position, and nothing else: what a lazy list walks every frame to place
/// its rows. It walks every block's list, on screen or not; an element that is the item itself
/// — its text, its diff — is a copy per string in it, thousands of times a frame. A ref is a
/// small string and an integer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowRef {
    pub id: String,
    pub index: usize,
    /// For a reply cut into runs: which run, and how many there are.
    pub part: usize,
    pub parts: usize,
}

/// What a turn added up to, for its header line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tally {
    pub steps: usize,
    pub commands: usize,
    pub edits: usize,
    pub reads: usize,
    pub searches: usize,
    pub agents: usize,
    pub failures: usize,
    pub replies: usize,
    /// The files the turn changed, each once, in order.
    pub changed_files: Vec<String>,
}

impl Tally {
    /// `3 commands · 2 files edited`, or `None` when nothing happened.
    pub fn summary(&self) -> Option<String> {
        let plural = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let other = self.steps.saturating_sub(self.commands + self.edits + self.reads + self.searches + self.agents);
        let parts: Vec<String> = [
            (self.commands, "command", "commands"),
            (self.changed_files.len(), "file edited", "files edited"),
            (self.reads, "read", "reads"),
            (self.searches, "search", "searches"),
            (self.agents, "sub-agent", "sub-agents"),
            (other, "other tool", "other tools"),
        ]
        .into_iter()
        .filter(|(count, _, _)| *count > 0)
        .map(|(count, one, many)| plural(count, one, many))
        .collect();
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Turn {
    /// The prompt's entry id; the first turn of a log that opens without a prompt is `HEAD`.
    pub id: String,
    /// What was asked. `None` for entries before any prompt (a resumed log's summary, say).
    pub prompt: Option<Entry>,
    pub items: Vec<Item>,
    pub started_at: Option<f64>,
    pub ended_at: Option<f64>,
    /// Still in progress: the last turn, while the log says the agent is working.
    pub open: bool,
    pub tally: Tally,
    pub rows: Vec<RowRef>,
    /// The last step's id and state, kept rather than found again on every layout pass.
    pub last_step: Option<(String, StepStatus)>,
    /// A reply's text in runs, by the reply's entry id: a long answer is laid out a run at a
    /// time as it comes on screen, not whole.
    pub reply_runs: HashMap<String, Vec<Chunk>>,
}

impl Turn {
    pub const HEAD: &'static str = "head";
    /// Lines per run of a reply, about; a reply up to twice that long is one run.
    pub const REPLY_RUN_LINES: usize = 10;

    fn new(id: &str, prompt: Option<Entry>) -> Turn {
        Turn {
            id: id.to_string(),
            started_at: prompt.as_ref().and_then(|prompt| prompt.timestamp),
            prompt,
            items: Vec::new(),
            ended_at: None,
            open: false,
            tally: Tally::default(),
            rows: Vec::new(),
            last_step: None,
            reply_runs: HashMap::new(),
        }
    }

    /// How long the turn took, when both ends are known.
    pub fn duration(&self) -> Option<f64> {
        Some((self.ended_at? - self.started_at?).max(0.0))
    }

    /// The steps, in order.
    pub fn steps(&self) -> Vec<&Step> {
        self.items.iter().filter_map(|item| if let Item::Step(step) = item { Some(step.as_ref()) } else { None }).collect()
    }

    /// The agent's last word in the turn, when it said one.
    pub fn last_reply(&self) -> Option<&Entry> {
        self.items.iter().rev().find_map(|item| if let Item::Reply(entry) = item { Some(entry) } else { None })
    }
}

/// Folds a transcript's entries into turns.
pub fn fold(entries: &[Entry], in_progress: bool) -> Vec<Turn> {
    struct Folding {
        turns: Vec<Turn>,
        current: Option<Turn>,
        /// Calls still waiting for a result: tool id → index into the turn's items.
        pending_by_id: HashMap<String, usize>,
        /// Step ids still waiting, oldest first.
        pending_order: Vec<String>,
    }
    impl Folding {
        fn close(&mut self, open: bool) {
            let Some(mut turn) = self.current.take() else { return };
            turn.open = open;
            for id in self.pending_order.drain(..) {
                if let Some(Item::Step(step)) = turn.items.iter_mut().find(|item| item.id() == id) {
                    step.status = if open { StepStatus::Running } else { StepStatus::Interrupted };
                }
            }
            self.pending_by_id.clear();
            if turn.started_at.is_none() {
                turn.started_at = turn.items.first().and_then(Item::timestamp);
            }
            if !open {
                turn.ended_at = turn.items.last().and_then(Item::timestamp).or(turn.prompt.as_ref().and_then(|prompt| prompt.timestamp));
            }
            for (index, item) in turn.items.iter().enumerate() {
                if let Item::Reply(entry) = item {
                    let cut = markdown::chunks(&entry.text, Turn::REPLY_RUN_LINES, true);
                    if cut.len() > 1 {
                        let parts = cut.len();
                        turn.rows.extend((0..parts).map(|part| RowRef { id: format!("{}#{part}", entry.id), index, part, parts }));
                        turn.reply_runs.insert(entry.id.clone(), cut);
                        continue;
                    }
                }
                turn.rows.push(RowRef { id: item.id().to_string(), index, part: 0, parts: 1 });
            }
            turn.last_step = turn.steps().last().map(|step| (step.id.clone(), step.status));
            self.turns.push(turn);
        }

        fn turn(&mut self) -> &mut Turn {
            self.current.get_or_insert_with(|| Turn::new(Turn::HEAD, None))
        }
    }

    let mut folding = Folding { turns: Vec::new(), current: None, pending_by_id: HashMap::new(), pending_order: Vec::new() };
    for entry in entries {
        match &entry.kind {
            Kind::User if !entry.queued => {
                folding.close(false);
                folding.current = Some(Turn::new(&entry.id, Some(entry.clone())));
            }
            Kind::User => folding.turn().items.push(Item::Queued(entry.clone())),
            Kind::ToolCall { .. } => {
                let turn = folding.turn();
                turn.items.push(Item::Step(Box::new(Step {
                    id: entry.id.clone(),
                    call: entry.clone(),
                    result: None,
                    status: StepStatus::Running,
                    duration: None,
                })));
                let index = turn.items.len() - 1;
                let tally = &mut turn.tally;
                tally.steps += 1;
                match &entry.tool {
                    Some(ToolDetail::Command { .. } | ToolDetail::Script { .. }) => tally.commands += 1,
                    Some(tool @ (ToolDetail::Edit { .. } | ToolDetail::Write { .. } | ToolDetail::Patch(_))) => {
                        tally.edits += 1;
                        for path in tool.changed_paths() {
                            if !tally.changed_files.iter().any(|known| known == path) {
                                tally.changed_files.push(path.to_string());
                            }
                        }
                    }
                    Some(ToolDetail::Read { .. } | ToolDetail::List { .. }) => tally.reads += 1,
                    Some(ToolDetail::Search { .. }) => tally.searches += 1,
                    Some(ToolDetail::Agent { .. }) => tally.agents += 1,
                    _ => {}
                }
                if let Some(tool_id) = &entry.tool_id {
                    folding.pending_by_id.insert(tool_id.clone(), index);
                }
                folding.pending_order.push(entry.id.clone());
            }
            Kind::ToolResult { is_error } => {
                // The call this answers: by id, else the oldest still waiting.
                let by_id = entry.tool_id.as_ref().and_then(|id| folding.pending_by_id.get(id).copied());
                let oldest = folding.pending_order.first().cloned();
                let turn = folding.turn();
                let index = by_id.or_else(|| oldest.and_then(|oldest| turn.items.iter().position(|item| item.id() == oldest)));
                let Some(Item::Step(step)) = index.and_then(|index| turn.items.get_mut(index)) else {
                    turn.items.push(Item::Note(entry.clone()));
                    continue;
                };
                let failed = *is_error || entry.outcome.and_then(|outcome| outcome.exit_code).unwrap_or(0) != 0;
                step.status = if failed { StepStatus::Failed } else { StepStatus::Done };
                step.duration = match (entry.outcome.and_then(|outcome| outcome.wall_time), step.call.timestamp, entry.timestamp) {
                    (Some(wall), _, _) => Some(wall),
                    (None, Some(called), Some(answered)) => Some((answered - called).max(0.0)),
                    _ => step.duration,
                };
                step.result = Some(entry.clone());
                let (step_id, call_id) = (step.id.clone(), step.call.tool_id.clone());
                if failed {
                    turn.tally.failures += 1;
                }
                if let Some(call_id) = call_id {
                    folding.pending_by_id.remove(&call_id);
                }
                folding.pending_order.retain(|id| *id != step_id);
            }
            Kind::Thinking => folding.turn().items.push(Item::Thinking(entry.clone())),
            Kind::Assistant => {
                let turn = folding.turn();
                turn.items.push(Item::Reply(entry.clone()));
                turn.tally.replies += 1;
            }
            Kind::System => folding.turn().items.push(Item::Note(entry.clone())),
        }
    }
    folding.close(in_progress);
    folding.turns
}

mod words;
pub use words::{diff_text, SMALL_DIFF};

/// What has happened in a conversation since its context was last folded, or in all of it
/// when it never was: whether a compaction came before, and the sentence that counts the
/// prompts, the replies, the thinking and the tool calls, with the four tools used most.
pub fn counts_since_compaction(turns: &[Turn]) -> Option<(bool, String)> {
    if turns.iter().all(|turn| turn.prompt.is_none() && turn.items.is_empty()) {
        return None;
    }
    let (mut after, mut prompts, mut replies, mut thinking) = (false, 0usize, 0usize, 0usize);
    let mut tools: HashMap<&str, usize> = HashMap::new();
    for turn in turns {
        if turn.prompt.is_some() {
            prompts += 1;
        }
        for item in &turn.items {
            match item {
                Item::Note(entry) if entry.text.starts_with("Context compacted") => {
                    after = true;
                    (prompts, replies, thinking) = (0, 0, 0);
                    tools.clear();
                }
                Item::Reply(_) => replies += 1,
                Item::Thinking(_) => thinking += 1,
                Item::Step(step) => *tools.entry(step.name()).or_default() += 1,
                Item::Note(_) | Item::Queued(_) => {}
            }
        }
    }
    let calls: usize = tools.values().sum();
    let mut most: Vec<(&str, usize)> = tools.into_iter().collect();
    most.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let top = most.iter().take(4).map(|(name, count)| format!("{name} {count}")).collect::<Vec<_>>().join(", ");
    let mut sentence =
        format!("{prompts} prompt{}, {replies} repl{}", if prompts == 1 { "" } else { "s" }, if replies == 1 { "y" } else { "ies" });
    if thinking > 0 {
        sentence += &format!(", {thinking} thinking");
    }
    sentence += &format!(", {calls} tool call{}", if calls == 1 { "" } else { "s" });
    if calls > 0 {
        sentence += &format!(" ({top})");
    }
    Some((after, sentence + "."))
}

#[cfg(test)]
mod tests;

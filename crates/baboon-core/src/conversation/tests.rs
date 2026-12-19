//! Calls paired with their results into steps, steps and replies gathered under the prompt that
//! set them going, and every harness's tools typed the same way.

use super::*;
use crate::process::Provider;
use crate::transcript::{parse_lines, Snapshot};
use serde_json::json;

fn entry(id: &str, kind: Kind, text: &str, at: i64) -> Entry {
    Entry {
        id: id.into(),
        kind,
        text: text.into(),
        timestamp: Some(1_000_000.0 + at as f64),
        tool_id: None,
        queued: false,
        truncated: false,
        tool: None,
        outcome: None,
    }
}

fn user(id: &str, text: &str, at: i64) -> Entry {
    entry(id, Kind::User, text, at)
}

fn call(id: &str, name: &str, summary: &str, at: i64, tool_id: Option<&str>, tool: Option<ToolDetail>) -> Entry {
    Entry { tool_id: tool_id.map(str::to_string), tool, ..entry(id, Kind::ToolCall { name: name.into(), summary: summary.into() }, "", at) }
}

fn result(id: &str, is_error: bool, text: &str, at: i64, tool_id: Option<&str>, outcome: Option<ToolOutcome>) -> Entry {
    Entry { tool_id: tool_id.map(str::to_string), outcome, ..entry(id, Kind::ToolResult { is_error }, text, at) }
}

fn ids(turn: &Turn) -> Vec<&str> {
    turn.items.iter().map(Item::id).collect()
}

fn detail(name: &str, input: serde_json::Value) -> Option<ToolDetail> {
    ToolDetail::from(name, input.as_object().unwrap())
}

fn read(path: &str) -> Option<ToolDetail> {
    Some(ToolDetail::Read { path: path.into(), offset: None, limit: None })
}

// MARK: Folding

#[test]
fn a_prompt_its_steps_and_its_reply_make_one_turn() {
    let entries = [
        user("u1", "Fix it", 0),
        entry("t1", Kind::Thinking, "hmm", 1),
        call(
            "c1",
            "Bash",
            "npm test",
            2,
            Some("a"),
            Some(ToolDetail::Command { command: "npm test".into(), description: Some("Run tests".into()) }),
        ),
        result("r1", false, "ok", 5, Some("a"), None),
        entry("m1", Kind::Assistant, "Done.", 6),
    ];
    let turns = fold(&entries, false);
    assert_eq!(turns.len(), 1);
    let turn = &turns[0];
    assert_eq!((turn.id.as_str(), turn.prompt.as_ref().map(|p| p.text.as_str())), ("u1", Some("Fix it")));
    assert_eq!(ids(turn), ["t1", "c1", "m1"], "the result is folded into its call's step");
    let step = turn.steps()[0];
    assert_eq!((step.status, step.duration, step.result.as_ref().map(|r| r.text.as_str())), (StepStatus::Done, Some(3.0), Some("ok")));
    assert_eq!((step.name(), step.summary(), step.exit_code(), step.path()), ("Bash", "npm test", None, None));
    assert_eq!((turn.tally.commands, turn.tally.summary().as_deref()), (1, Some("1 command")));
    assert_eq!((turn.duration(), turn.open, turn.last_reply().map(|r| r.text.as_str())), (Some(6.0), false, Some("Done.")));
    assert_eq!(
        turn.rows.iter().map(|row| (row.id.as_str(), row.index, row.parts)).collect::<Vec<_>>(),
        [("t1", 0, 1), ("c1", 1, 1), ("m1", 2, 1)]
    );
    assert_eq!(turn.last_step, Some(("c1".to_string(), StepStatus::Done)));
    assert!(turn.items[1].is_step() && !turn.items[0].is_step());
    assert!(fold(&[], true).is_empty());
}

#[test]
fn results_pair_by_id_else_with_the_oldest_waiting_call() {
    let entries = [
        user("u1", "Go", 0),
        call("c1", "Read", "a", 1, Some("a"), read("/w/a")),
        call("c2", "Read", "b", 1, Some("b"), read("/w/b")),
        result("r2", false, "B", 2, Some("b"), None),
        result("r1", true, "A", 3, Some("a"), None),
    ];
    let turn = &fold(&entries, false)[0];
    let steps = turn.steps();
    assert_eq!(steps.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["c1", "c2"]);
    assert_eq!((steps[0].result.as_ref().unwrap().text.as_str(), steps[0].status), ("A", StepStatus::Failed));
    assert_eq!((steps[1].result.as_ref().unwrap().text.as_str(), steps[1].status), ("B", StepStatus::Done));
    assert_eq!((turn.tally.reads, turn.tally.failures, steps[0].path()), (2, 1, Some("/w/a")));

    // A result without an id answers the oldest waiting call.
    let entries = [
        user("u1", "Go", 0),
        call("c1", "shell", "ls", 1, None, None),
        call("c2", "shell", "pwd", 1, None, None),
        result("r1", false, "files", 2, None, None),
    ];
    let turns = fold(&entries, true);
    let steps = turns[0].steps();
    assert_eq!(steps[0].result.as_ref().unwrap().text, "files");
    assert_eq!(steps[1].status, StepStatus::Running, "still waiting, and the turn is open");
    assert_eq!(turns[0].tally.summary().as_deref(), Some("2 other tools"));

    // A result with no call waiting is a note.
    let stray = fold(&[user("u1", "Go", 0), result("r9", false, "late", 1, Some("zz"), None)], false);
    assert!(matches!(&stray[0].items[0], Item::Note(note) if note.id == "r9"));
}

#[test]
fn a_call_left_without_a_result_is_running_while_the_turn_is_open_and_interrupted_once_it_is_not() {
    let entries = vec![user("u1", "Go", 0), call("c1", "Bash", "sleep 100", 1, Some("a"), None)];
    assert_eq!(fold(&entries, true)[0].steps()[0].status, StepStatus::Running);
    assert_eq!(fold(&entries, false)[0].steps()[0].status, StepStatus::Interrupted);
    assert_eq!((fold(&entries, true)[0].ended_at, fold(&entries, false)[0].ended_at), (None, Some(1_000_001.0)));
    let mut next = entries;
    next.push(user("u2", "Again", 5));
    let turns = fold(&next, true);
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[0].steps()[0].status, StepStatus::Interrupted, "the next prompt closed the turn");
    assert!(turns[1].open && !turns[0].open);
    assert_eq!(turns[1].ended_at, None);
}

#[test]
fn exit_codes_and_errors_make_a_step_failed() {
    let entries = [
        user("u1", "Go", 0),
        call("c1", "exec_command", "false", 1, Some("a"), Some(ToolDetail::command("false"))),
        result("r1", false, "", 2, Some("a"), Some(ToolOutcome { exit_code: Some(1), wall_time: Some(0.5) })),
        call("c2", "exec_command", "true", 3, Some("b"), Some(ToolDetail::command("true"))),
        result("r2", false, "", 9, Some("b"), Some(ToolOutcome { exit_code: Some(0), wall_time: Some(0.1) })),
    ];
    let turns = fold(&entries, false);
    let steps = turns[0].steps();
    assert_eq!((steps[0].status, steps[0].duration), (StepStatus::Failed, Some(0.5)), "the harness's wall time over the log's stamps");
    assert_eq!((steps[1].status, steps[1].exit_code()), (StepStatus::Done, Some(0)));
}

#[test]
fn entries_before_any_prompt_queued_messages_and_changed_files_have_a_place() {
    let queued = Entry { queued: true, ..user("q1", "also run the tests", 3) };
    let entries =
        [entry("s0", Kind::System, "Context compacted", 0), user("u1", "Go", 1), call("c1", "Bash", "make", 2, Some("a"), None), queued];
    let turns = fold(&entries, true);
    assert_eq!(turns.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), [Turn::HEAD, "u1"]);
    assert!(turns[0].prompt.is_none());
    assert_eq!(turns[0].started_at, Some(1_000_000.0), "a turn with no prompt starts at its first entry");
    assert_eq!(ids(&turns[1]), ["c1", "q1"]);
    assert!(matches!(&turns[1].items[1], Item::Queued(q) if q.queued));

    // Changed files are counted once each.
    let edit = || Some(ToolDetail::Edit { path: "/w/a.swift".into(), diff: vec![], truncated: false });
    let entries = [
        user("u1", "Go", 0),
        call("c1", "Edit", "a", 1, Some("a"), edit()),
        result("r1", false, "", 2, Some("a"), None),
        call("c2", "Edit", "a", 3, Some("b"), edit()),
        result("r2", false, "", 4, Some("b"), None),
        call("c3", "Write", "b", 5, Some("c"), Some(ToolDetail::Write { path: "/w/b.swift".into(), lines: vec![], truncated: false })),
        result("r3", false, "", 6, Some("c"), None),
    ];
    let tally = fold(&entries, false)[0].tally.clone();
    assert_eq!(tally.changed_files, ["/w/a.swift", "/w/b.swift"]);
    assert_eq!((tally.edits, tally.summary().as_deref()), (3, Some("2 files edited")));
    assert_eq!(Tally::default().summary(), None);
    let mixed =
        Tally { steps: 9, commands: 3, edits: 1, reads: 1, searches: 2, agents: 1, changed_files: vec!["a".into()], ..Tally::default() };
    assert_eq!(mixed.summary().as_deref(), Some("3 commands · 1 file edited · 1 read · 2 searches · 1 sub-agent · 1 other tool"));

    // A long reply is laid out in runs, each a row of its own.
    let long: String = (0..40).map(|n| format!("Paragraph {n}.\n\n")).collect();
    let turns = fold(&[user("u1", "Go", 0), entry("m1", Kind::Assistant, &long, 1), entry("m2", Kind::Assistant, "Short.", 2)], false);
    let runs = &turns[0].reply_runs["m1"];
    assert!(runs.len() > 1 && !turns[0].reply_runs.contains_key("m2"));
    assert_eq!(turns[0].rows.len(), runs.len() + 1);
    assert_eq!(
        (turns[0].rows[1].id.as_str(), turns[0].rows[1].part, turns[0].rows[1].parts, turns[0].rows[1].index),
        ("m1#1", 1, runs.len(), 0)
    );
    assert_eq!(turns[0].rows.last().map(|row| (row.id.as_str(), row.index)), Some(("m2", 1)));
}

// MARK: Typing calls

#[test]
fn every_harnesses_tools_type_the_same_way() {
    let some = |text: &str| Some(text.to_string());
    assert_eq!(
        detail("Bash", json!({ "command": "ls -la", "description": "List" })),
        Some(ToolDetail::Command { command: "ls -la".into(), description: some("List") })
    );
    assert_eq!(detail("exec_command", json!({ "cmd": "rg foo", "workdir": "/w" })), Some(ToolDetail::command("rg foo")));
    assert_eq!(detail("shell", json!({ "command": ["ls", "-la"] })), Some(ToolDetail::command("ls -la")), "a command given as its words");
    assert_eq!(
        detail("Read", json!({ "file_path": "/w/a.swift", "offset": 10, "limit": 40 })),
        Some(ToolDetail::Read { path: "/w/a.swift".into(), offset: Some(10), limit: Some(40) })
    );
    assert_eq!(
        detail("read_file", json!({ "path": "/w/a", "start_line": "3", "end_line": 9.0 })),
        Some(ToolDetail::Read { path: "/w/a".into(), offset: Some(3), limit: Some(9) })
    );
    assert_eq!(detail("LS", json!({ "directory_path": "/w" })), Some(ToolDetail::List { path: "/w".into() }));
    assert_eq!(
        detail("Grep", json!({ "pattern": "TODO", "path": "/w", "glob": "*.swift" })),
        Some(ToolDetail::Search { pattern: "TODO".into(), path: some("/w"), glob: some("*.swift") })
    );
    assert_eq!(
        detail("Glob", json!({ "pattern": "**/*.md" })),
        Some(ToolDetail::Search { pattern: "**/*.md".into(), path: None, glob: None })
    );
    assert_eq!(detail("WebFetch", json!({ "url": "https://x.y", "prompt": "p" })), Some(ToolDetail::Web("https://x.y".into())));
    assert_eq!(detail("WebSearch", json!({ "query": "swift lcs" })), Some(ToolDetail::Web("swift lcs".into())));
    assert_eq!(
        detail("Agent", json!({ "description": "Study", "prompt": "Look at x", "subagent_type": "Explore" })),
        Some(ToolDetail::Agent { description: "Study".into(), prompt: "Look at x".into() })
    );
    assert_eq!(
        detail("spawn_agent", json!({ "task_name": "backend", "message": "gAAAAsealed" })),
        Some(ToolDetail::Agent { description: "backend".into(), prompt: String::new() })
    );
    assert_eq!(detail("Task", json!({})), Some(ToolDetail::Agent { description: "Sub-agent".into(), prompt: String::new() }));
    assert_eq!(
        detail("js", json!({ "code": "await x()", "title": "Open tab" })),
        Some(ToolDetail::Script { code: "await x()".into(), title: some("Open tab") })
    );
    let plan = ToolDetail::Plan(vec![
        PlanStep { text: "Read".into(), status: "completed".into() },
        PlanStep { text: "Fix".into(), status: "in_progress".into() },
    ]);
    assert_eq!(
        detail("update_plan", json!({ "plan": [{ "step": "Read", "status": "completed" }, { "step": "Fix", "status": "in_progress" }] })),
        Some(plan)
    );
    assert_eq!(
        detail("todos", json!({ "todos": [{ "content": "Ship" }, { "content": " " }] })),
        Some(ToolDetail::Plan(vec![PlanStep { text: "Ship".into(), status: "pending".into() }]))
    );
    assert_eq!(
        detail("AskUserQuestion", json!({ "questions": [{ "question": "Which?" }] })),
        Some(ToolDetail::Question(vec!["Which?".into()]))
    );
    assert_eq!(
        detail("request_user_input_async", json!({ "questions": [{ "title": "Key?" }] })),
        Some(ToolDetail::Question(vec!["Key?".into()]))
    );
    assert_eq!(detail("mcp__linear__get_issue", json!({ "id": "DEMO-1" })), None);
    assert_eq!(detail("Bash", json!({})), None, "no command, no kind");
    assert_eq!(detail("update_plan", json!({ "plan": [] })), None);

    let nouns: Vec<&str> = [
        detail("Bash", json!({ "command": "x" })),
        detail("js", json!({ "code": "x" })),
        detail("Read", json!({ "path": "x" })),
        detail("LS", json!({ "path": "x" })),
        detail("Edit", json!({ "path": "x" })),
        detail("Write", json!({ "path": "x" })),
        detail("apply_patch", json!({ "input": "*** Begin Patch\n*** Delete File: x\n*** End Patch" })),
        detail("Grep", json!({ "pattern": "x" })),
        detail("fetch", json!({ "url": "x" })),
        detail("Agent", json!({})),
        detail("update_plan", json!({ "plan": [{ "step": "x" }] })),
        detail("question", json!({ "questions": [{ "question": "x" }] })),
    ]
    .iter()
    .map(|detail| detail.as_ref().unwrap().noun())
    .collect();
    assert_eq!(
        nouns,
        ["command", "script", "read", "listing", "edit", "file written", "patch", "search", "web", "sub-agent", "plan", "question"]
    );

    let long = "x".repeat(TEXT_LIMIT + 10);
    let Some(ToolDetail::Command { command, .. }) = detail("Bash", json!({ "command": long })) else { panic!("a command") };
    assert!(command.ends_with("\n…") && command.len() == TEXT_LIMIT + "\n…".len(), "a long command is cut; the rest stays in the log");
}

#[test]
fn an_edit_types_as_the_lines_that_changed() {
    let made = detail(
        "Edit",
        json!({ "file_path": "/w/a.swift", "old_string": "let a = 1\nlet b = 2\nlet c = 3", "new_string": "let a = 1\nlet b = 20\nlet c = 3", "replace_all": false }),
    );
    let Some(ToolDetail::Edit { path, diff, truncated }) = made else { panic!("an edit") };
    assert_eq!((path.as_str(), truncated), ("/w/a.swift", false));
    assert_eq!(diff.iter().map(|l| l.kind).collect::<Vec<_>>(), [LineKind::Context, LineKind::Removed, LineKind::Added, LineKind::Context]);
    assert_eq!(diff.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["let a = 1", "let b = 2", "let b = 20", "let c = 3"]);
    assert_eq!(diff.iter().map(|l| l.id).collect::<Vec<_>>(), [0, 1, 2, 3]);

    let Some(ToolDetail::Write { lines, .. }) = detail("Write", json!({ "file_path": "/w/n.md", "content": "# T\n\nbody\n" })) else {
        panic!("a write")
    };
    assert!(lines.iter().all(|l| l.kind == LineKind::Added));
    assert_eq!(
        lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(),
        ["# T", "", "body"],
        "a trailing newline is not an empty last line"
    );

    // Several edits to one file: each one's lines, a mark between them.
    let multi = detail(
        "MultiEdit",
        json!({ "file_path": "/w/a", "edits": [{ "old_string": "a", "new_string": "b" }, { "old_string": "c", "new_string": "d" }] }),
    );
    let Some(ToolDetail::Edit { diff, .. }) = multi else { panic!("an edit") };
    assert_eq!(
        diff.iter().map(|l| (l.kind, l.text.as_str())).collect::<Vec<_>>(),
        [(LineKind::Removed, "a"), (LineKind::Added, "b"), (LineKind::HunkHeader, "…"), (LineKind::Removed, "c"), (LineKind::Added, "d")]
    );
    let changed = detail("NotebookEdit", json!({ "notebook_path": "/w/n.ipynb", "new_source": "x = 1" })).unwrap();
    assert_eq!((changed.path(), changed.changed_paths()), (Some("/w/n.ipynb"), vec!["/w/n.ipynb"]));

    // Line diffs align, and big ones are not aligned at any cost.
    let (lines, _) = edit_lines("a\nb\nc\nd", "a\nc\nd\ne", 0);
    assert_eq!(
        lines.iter().map(|l| (l.kind, l.text.as_str())).collect::<Vec<_>>(),
        [(LineKind::Context, "a"), (LineKind::Removed, "b"), (LineKind::Context, "c"), (LineKind::Context, "d"), (LineKind::Added, "e")]
    );
    assert!(edit_lines("", "", 0).0.is_empty());
    let big = (0..=ALIGN_LIMIT).map(|n| n.to_string()).collect::<Vec<_>>().join("\n");
    let (rough, truncated) = edit_lines(&big, &format!("{big}\nx"), 0);
    assert!(rough.iter().all(|l| l.kind != LineKind::Context), "past the limit, old lines removed and new lines added, no alignment");
    assert!(truncated && rough.len() == LINE_LIMIT, "and cut at the line limit");
}

#[test]
fn the_command_inside_a_codex_cell_is_found() {
    let cell = "const r = await tools.exec_command({\n  cmd: \"git status --short && git diff --stat\",\n  workdir: p,\n  yield_time_ms: 10000\n});\ntext(r.output);";
    assert_eq!(command_inside_cell(cell).as_deref(), Some("git status --short && git diff --stat"));
    assert_eq!(command_inside_cell("await tools.exec_command({cmd: 'echo \"hi\"'})").as_deref(), Some("echo \"hi\""));
    assert_eq!(command_inside_cell("tools.exec_command({ cmd: `ls\\n-la` })").as_deref(), Some("ls\n-la"));
    assert_eq!(command_inside_cell("text('no command here')"), None);
    assert_eq!(command_inside_cell("tools.exec_command({cmd: c, workdir: p})"), None, "a variable is not a literal");
    assert_eq!(
        command_inside_cell(r#"const r = await tools.exec_command({"cmd":"pwd && rg --files","workdir":"/w"});"#).as_deref(),
        Some("pwd && rg --files"),
        "a quoted key"
    );
    assert_eq!(
        command_inside_cell(r#"await Promise.all([tools.exec_command({cmd:"a"}), tools.exec_command({cmd:"b"})])"#).as_deref(),
        Some("a\nb"),
        "every command in the cell"
    );
    assert_eq!(command_inside_cell("tools.exec_command({cmd: \"é — ü\"})").as_deref(), Some("é — ü"));
    assert_eq!(js_string_literal("'open", 0), None);

    let patch_cell = r#"text(await tools.apply_patch("*** Begin Patch\n*** Add File: docs/x.md\n+# X\n*** End Patch\n"));"#;
    let Some(ToolDetail::Patch(files)) = detail("exec", json!({ "input": patch_cell })) else {
        panic!("a patch handed to apply_patch inside a cell")
    };
    assert_eq!(files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["docs/x.md"]);
    assert_eq!(files[0].diff.hunks[0].lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["# X"]);
    assert_eq!(detail("exec", json!({ "input": cell })), Some(ToolDetail::command("git status --short && git diff --stat")));
    assert_eq!(detail("exec", json!({ "input": "text('x')" })), Some(ToolDetail::Script { code: "text('x')".into(), title: None }));
}

#[test]
fn a_codex_patch_types_as_files_with_diffs() {
    let patch = "*** Begin Patch\n*** Add File: src/new.ts\n+export const a = 1;\n+export const b = 2;\n*** Update File: src/old.ts\n*** Move to: src/older.ts\n@@ function f\n-  return 1;\n+  return 2;\n@@\n const x = 0;\n-const y = 1;\n*** Delete File: src/gone.ts\n*** End Patch";
    let Some(ToolDetail::Patch(files)) = detail("apply_patch", json!({ "input": patch })) else { panic!("a patch") };
    assert_eq!(files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["src/new.ts", "src/old.ts", "src/gone.ts"]);
    assert_eq!(files.iter().map(|f| f.change).collect::<Vec<_>>(), [PatchChange::Add, PatchChange::Update, PatchChange::Delete]);
    assert_eq!(files[1].moved_to.as_deref(), Some("src/older.ts"));
    assert_eq!(files[0].diff.hunks.len(), 1);
    assert!(files[0].diff.hunks[0].lines.iter().all(|l| l.kind == LineKind::Added));
    assert_eq!(files[1].diff.hunks.len(), 2);
    assert_eq!(files[1].diff.hunks[0].header, "function f");
    assert_eq!(files[1].diff.hunks[0].lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["  return 1;", "  return 2;"]);
    assert_eq!(files[1].diff.hunks[1].lines.iter().map(|l| l.kind).collect::<Vec<_>>(), [LineKind::Context, LineKind::Removed]);
    assert_eq!((files[1].diff.added(), files[1].diff.removed()), (1, 2));
    assert!(files[2].diff.hunks.is_empty());
    let whole = ToolDetail::Patch(files);
    assert_eq!((whole.changed_paths(), whole.path()), (vec!["src/new.ts", "src/old.ts", "src/gone.ts"], Some("src/new.ts")));
    assert!(patch_files("no patch here").is_empty());
}

// MARK: Outcomes

#[test]
fn the_harnesses_framing_is_read_and_taken_off_the_output() {
    let (outcome, text) = ToolOutcome::codex(
        "Chunk ID: 74c00e\nWall time: 0.0636 seconds\nProcess exited with code 1\nOriginal token count: 0\nOutput:\nsed: no such file\n",
    );
    assert_eq!((outcome, text.as_str()), (Some(ToolOutcome { exit_code: Some(1), wall_time: Some(0.0636) }), "sed: no such file\n"));
    let (outcome, text) = ToolOutcome::codex("Script completed\nWall time 0.5 seconds\nOutput:\n/w\n# rules\n");
    assert_eq!((outcome, text.as_str()), (Some(ToolOutcome { exit_code: Some(0), wall_time: Some(0.5) }), "/w\n# rules\n"));
    let (outcome, text) =
        ToolOutcome::codex("Script failed\nWall time 0.0 seconds\nOutput:\nScript error:\napply_patch verification failed");
    assert_eq!((outcome.unwrap().exit_code, text.as_str()), (Some(1), "Script error:\napply_patch verification failed"));
    assert_eq!(ToolOutcome::codex("Script failed").0.unwrap().exit_code, Some(1));
    let (outcome, text) = ToolOutcome::codex(r#"{"output":"hi\n","metadata":{"exit_code":2,"duration_seconds":0.25}}"#);
    assert_eq!((outcome, text.as_str()), (Some(ToolOutcome { exit_code: Some(2), wall_time: Some(0.25) }), "hi\n"));
    assert_eq!(ToolOutcome::codex("plain output"), (None, "plain output".to_string()));
    assert_eq!(ToolOutcome::codex(r#"{"output" is not json"#).0, None);

    // Claude Code's failures carry their exit code.
    assert_eq!(ToolOutcome::claude("Exit code 127\ncommand not found", true).unwrap().exit_code, Some(127));
    assert_eq!(ToolOutcome::claude("File does not exist.", true), Some(ToolOutcome::default()), "an error is an outcome, code or no code");
    assert_eq!(ToolOutcome::claude("fine", false), None);

    // Crush's: the last line of a failed command, and the times in the result's metadata.
    let times = r#"{"start_time":1000,"end_time":3500}"#;
    let (outcome, text) = ToolOutcome::crush("building\nfailed\n\nExit code 2\n", Some("bash"), Some(times));
    assert_eq!((outcome, text.as_str()), (Some(ToolOutcome { exit_code: Some(2), wall_time: Some(2.5) }), "building\nfailed"));
    let (outcome, text) = ToolOutcome::crush("all good\n", Some("bash"), None);
    assert_eq!((outcome, text.as_str()), (Some(ToolOutcome { exit_code: Some(0), wall_time: None }), "all good\n"));
    assert_eq!(
        ToolOutcome::crush("partial\nCommand was aborted before completion", Some("job_output"), Some("not json")).0.unwrap().exit_code,
        Some(130)
    );
    assert_eq!(ToolOutcome::crush("Exit code 2", Some("view"), None), (None, "Exit code 2".to_string()), "only a command has an exit code");
}

// MARK: Through the parser

fn parsed(provider: Provider, lines: &[&str]) -> Snapshot {
    let mut snapshot = Snapshot::default();
    let data = format!("{}\n", lines.join("\n"));
    snapshot.offset = parse_lines(provider, data.as_bytes(), 0, &mut snapshot);
    snapshot
}

#[test]
fn the_parser_pairs_calls_and_results_for_every_harness() {
    let claude = parsed(
        Provider::ClaudeCode,
        &[
            r#"{"type":"user","message":{"role":"user","content":"Go"},"timestamp":"2026-09-08T10:00:01.000Z"}"#,
            r#"{"type":"assistant","message":{"model":"m","role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"Edit","input":{"file_path":"/w/a.swift","old_string":"a","new_string":"b"}}],"stop_reason":"tool_use"},"timestamp":"2026-09-08T10:00:02.000Z"}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_1","type":"tool_result","content":"Exit code 1\nnope","is_error":true}]},"timestamp":"2026-09-08T10:00:03.000Z"}"#,
        ],
    );
    assert_eq!((claude.entries[1].tool_id.as_deref(), claude.entries[2].tool_id.as_deref()), (Some("toolu_1"), Some("toolu_1")));
    assert_eq!(claude.entries[2].outcome.unwrap().exit_code, Some(1));
    let Some(ToolDetail::Edit { path, diff, .. }) = &claude.entries[1].tool else { panic!("typed") };
    assert_eq!((path.as_str(), diff.iter().map(|l| l.kind).collect::<Vec<_>>()), ("/w/a.swift", vec![LineKind::Removed, LineKind::Added]));
    let turn = &fold(&claude.entries, claude.turn_in_progress)[0];
    assert_eq!((turn.steps()[0].status, turn.steps()[0].duration), (StepStatus::Failed, Some(1.0)));

    let codex = parsed(
        Provider::Codex,
        &[
            r#"{"timestamp":"2026-09-08T01:30:25.304Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Go"}]}}"#,
            r#"{"timestamp":"2026-09-08T01:30:29.000Z","type":"response_item","payload":{"type":"function_call","name":"exec_command","arguments":"{\"cmd\":\"ls src\",\"workdir\":\"/w\"}","call_id":"c1"}}"#,
            r#"{"timestamp":"2026-09-08T01:30:30.000Z","type":"response_item","payload":{"type":"function_call_output","call_id":"c1","output":"Chunk ID: 1\nWall time: 0.2 seconds\nProcess exited with code 0\nOriginal token count: 3\nOutput:\napp.ts\n"}}"#,
            r#"{"timestamp":"2026-09-08T01:30:31.000Z","type":"response_item","payload":{"type":"custom_tool_call","name":"apply_patch","call_id":"c2","input":"*** Begin Patch\n*** Update File: src/app.ts\n@@\n-a\n+b\n*** End Patch\n"}}"#,
            r#"{"timestamp":"2026-09-08T01:30:32.000Z","type":"response_item","payload":{"type":"custom_tool_call_output","call_id":"c2","output":"Success. Updated the following files:\nM src/app.ts\n"}}"#,
            r#"{"timestamp":"2026-09-08T01:30:33.000Z","type":"response_item","payload":{"type":"custom_tool_call","name":"exec","call_id":"c3","input":"const r = await tools.exec_command({cmd: \"pwd\"});\ntext(r.output);"}}"#,
        ],
    );
    assert_eq!(codex.entries[1].tool, Some(ToolDetail::command("ls src")));
    assert_eq!(codex.entries[2].text, "app.ts\n", "the framing is off the output");
    assert_eq!(codex.entries[2].outcome, Some(ToolOutcome { exit_code: Some(0), wall_time: Some(0.2) }));
    assert_eq!(codex.entries[3].kind, Kind::ToolCall { name: "apply_patch".into(), summary: "app.ts".into() });
    assert!(matches!(&codex.entries[3].tool, Some(ToolDetail::Patch(files)) if files[0].path == "src/app.ts"));
    assert_eq!(codex.entries[5].kind, Kind::ToolCall { name: "exec".into(), summary: "pwd".into() });
    assert_eq!(codex.entries[5].tool, Some(ToolDetail::command("pwd")));
    let turn = &fold(&codex.entries, codex.turn_in_progress)[0];
    assert_eq!(turn.steps().iter().map(|s| s.status).collect::<Vec<_>>(), [StepStatus::Done, StepStatus::Done, StepStatus::Running]);
    assert_eq!(turn.tally.changed_files, ["src/app.ts"]);
}

// MARK: Copying, finding, opening

#[test]
fn a_turn_copies_as_markdown_and_is_found_by_what_a_reader_sees() {
    let entries = [
        user("u1", "Fix the retry loop", 0),
        entry("t1", Kind::Thinking, "private musing about backoff", 1),
        call("c1", "Bash", "npm test", 2, Some("a"), Some(ToolDetail::command("npm test\n# second line"))),
        result("r1", true, "1 failing: Timeout", 3, Some("a"), Some(ToolOutcome { exit_code: Some(1), ..Default::default() })),
        call("c2", "Read", "src/retry.ts", 4, Some("b"), read("/p/src/retry.ts")),
        result("r2", false, "export function retry() {}", 5, Some("b"), None),
        entry("a1", Kind::Assistant, "The loop never stopped; it stops after three tries now.", 6),
    ];
    let turns = fold(&entries, false);
    let turn = &turns[0];
    assert_eq!(
        turn.markdown(),
        "**You:** Fix the retry loop\n- `npm test` — failed (exit 1)\n- Read `/p/src/retry.ts`\n\nThe loop never stopped; it stops after three tries now.\n"
    );
    // The prompt, a reply, a step's line, its path, its output; thinking too. Case is not minded.
    for query in ["RETRY LOOP", "three tries", "npm", "retry.ts", "timeout", "backoff", ""] {
        assert!(turn.matches(query), "{query}");
    }
    assert!(!turn.matches("kubernetes"));
}

#[test]
fn a_failure_a_small_diff_a_plan_and_the_step_at_work_open_unasked() {
    let step = |status: StepStatus, tool: Option<ToolDetail>| Step {
        id: "s".into(),
        call: call("c", "Tool", "", 0, None, tool),
        result: None,
        status,
        duration: None,
    };
    let lines = |count: usize| edit_lines("", &"x\n".repeat(count), 0).0;
    assert!(step(StepStatus::Failed, None).opens_unasked(false));
    assert!(step(StepStatus::Running, None).opens_unasked(true), "the one running now");
    assert!(!step(StepStatus::Running, None).opens_unasked(false), "a running step of a turn no longer at work");
    assert!(!step(StepStatus::Interrupted, None).opens_unasked(true));
    assert!(!step(StepStatus::Done, Some(ToolDetail::command("ls"))).opens_unasked(false));
    assert!(step(StepStatus::Done, Some(ToolDetail::Plan(Vec::new()))).opens_unasked(false));
    assert!(step(StepStatus::Done, Some(ToolDetail::Question(vec!["Which?".into()]))).opens_unasked(false));
    let small = step(StepStatus::Done, Some(ToolDetail::Edit { path: "/p/a".into(), diff: lines(3), truncated: false }));
    assert!(small.opens_unasked(false));
    assert_eq!(small.diff_text().as_deref(), Some("+x\n+x\n+x"));
    let large = step(StepStatus::Done, Some(ToolDetail::Write { path: "/p/a".into(), lines: lines(SMALL_DIFF + 1), truncated: false }));
    assert!(!large.opens_unasked(false));
    assert_eq!(step(StepStatus::Done, read("/p/a")).diff_text(), None);
}

#[test]
fn the_counts_start_again_after_a_compaction() {
    assert_eq!(counts_since_compaction(&[]), None);
    let mut entries = vec![
        user("u1", "First", 0),
        call("c1", "Bash", "ls", 1, Some("t1"), None),
        result("r1", false, "a", 2, Some("t1"), None),
        entry("a1", Kind::Assistant, "Done.", 3),
    ];
    let whole = counts_since_compaction(&fold(&entries, false)).unwrap();
    assert_eq!(whole, (false, "1 prompt, 1 reply, 1 tool call (Bash 1).".to_string()));
    entries.extend([
        entry("s1", Kind::System, "Context compacted: the summary", 4),
        user("u2", "Second", 5),
        entry("t2", Kind::Thinking, "hm", 6),
        call("c2", "Read", "a", 7, Some("t2"), None),
        call("c3", "Edit", "a", 8, Some("t3"), None),
        call("c4", "Read", "b", 9, Some("t4"), None),
        entry("a2", Kind::Assistant, "One.", 10),
        user("u3", "Third", 11),
        entry("a3", Kind::Assistant, "Two.", 12),
    ]);
    let since = counts_since_compaction(&fold(&entries, false)).unwrap();
    assert_eq!(since, (true, "2 prompts, 2 replies, 1 thinking, 3 tool calls (Read 2, Edit 1).".to_string()));
}

//! Crush's own record of its sessions: a SQLite database per project, read and never written.
//!
//! Crush (Charm's coding agent) keeps no log files. Each project has `<project>/.crush/crush.db`
//! with a `sessions` table (id, parent for a sub-agent's, title, the last call's prompt and
//! completion tokens, the running cost in dollars) and a `messages` table whose `parts` column
//! is a JSON array of typed blocks. The global data folder — `~/.local/share/crush` unless
//! `CRUSH_GLOBAL_DATA` or `XDG_DATA_HOME` says otherwise — holds `projects.json`, the list of
//! every project Crush has been run in, and the model catalog Crush compacts against.
//!
//! The database is opened read-only with a short busy timeout: Crush keeps it in WAL mode and
//! writes while a turn runs, and a reader must neither block it nor checkpoint for it. A WAL
//! database can only be opened read-only while its `-wal`/`-shm` files exist; once Crush has
//! closed cleanly they are gone, and the file is opened `immutable` instead — nobody is writing
//! then.
//!
//! What it records and what it does not: the money, exactly; never a per-call token count. A
//! session's spend is its cost with the tokens blank (`SpendShare::tokens_unrecorded`). A
//! session is deleted by `crush session delete`, never by a write from here.

use serde_json::{Map, Value};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = "crush.db";
pub const DATA_FOLDER_NAME: &str = ".crush";

// MARK: Where the databases are

/// Crush's global data folder, the way Crush resolves it.
pub fn global_data_directory(home: &Path, crush_global_data: Option<&str>, xdg_data_home: Option<&str>) -> PathBuf {
    let filled = |value: Option<&str>| value.map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    if let Some(custom) = filled(crush_global_data) {
        return PathBuf::from(custom);
    }
    if let Some(xdg) = filled(xdg_data_home) {
        return Path::new(&xdg).join("crush");
    }
    home.join(".local/share/crush")
}

/// A project Crush knows: the folder it was run in and where its data is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub path: String,
    pub data_directory: String,
}

impl Project {
    pub fn database(&self) -> PathBuf {
        Path::new(&self.data_directory).join(FILE_NAME)
    }
}

/// Every project in Crush's registry. A project's data usually sits in `<project>/.crush`, but
/// `options.data_directory` can put it anywhere, which is why the registry is asked.
pub fn registered_projects(global: &Path) -> Vec<Project> {
    let Some(json) = std::fs::read(global.join("projects.json")).ok().and_then(|data| serde_json::from_slice::<Value>(&data).ok()) else {
        return Vec::new();
    };
    let Some(list) = json.get("projects").and_then(Value::as_array) else { return Vec::new() };
    let filled =
        |entry: &Value, key: &str| entry.get(key).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    list.iter()
        .filter_map(|entry| {
            let path = filled(entry, "path")?;
            let data_directory =
                filled(entry, "data_dir").unwrap_or_else(|| Path::new(&path).join(DATA_FOLDER_NAME).to_string_lossy().into_owned());
            Some(Project { path, data_directory })
        })
        .collect()
}

// MARK: Whether anything changed

pub use crate::files::FileStamp;

/// The database's stamp and its write-ahead log's: Crush appends to the WAL while it works, so
/// the main file alone can sit still through a whole turn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stamp {
    pub database: FileStamp,
    pub wal: Option<FileStamp>,
}

fn wal_path(database: &Path) -> PathBuf {
    PathBuf::from(format!("{}-wal", database.to_string_lossy()))
}

pub fn stamp(database: &Path) -> Option<Stamp> {
    Some(Stamp { database: FileStamp::of(database)?, wal: FileStamp::of(&wal_path(database)) })
}

// MARK: Rows

#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub id: String,
    /// Set for a sub-agent's session, and for the hidden one that writes a title.
    pub parent_id: Option<String>,
    pub title: String,
    pub message_count: i64,
    /// The latest call's prompt tokens, cached part included — Crush overwrites, never adds.
    pub prompt_tokens: i64,
    /// The latest call's completion tokens.
    pub completion_tokens: i64,
    /// Dollars spent so far, with its sub-agents' included once each finishes.
    pub cost: f64,
    pub summary_message_id: Option<String>,
    /// Seconds since 1970, as every date here.
    pub created_at: f64,
    pub updated_at: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub row_id: i64,
    pub id: String,
    pub session_id: String,
    /// `user`, `assistant`, `tool`, `system`.
    pub role: String,
    /// The JSON array of parts, as stored.
    pub parts: String,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub created_at: f64,
    pub updated_at: f64,
    pub finished_at: Option<f64>,
    pub is_summary: bool,
}

/// What the scanner needs of a session, in a handful of reads for the whole database.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionFacts {
    pub session: Session,
    pub first_prompt: Option<String>,
    pub last_prompt: Option<String>,
    pub turns: i64,
    pub turn_in_progress: bool,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub compactions: i64,
    pub last_compaction: Option<f64>,
    pub last_activity: f64,
    /// The session's own assistant messages: each one is a call to a model.
    pub replies: i64,
    /// Its sub-agents' share of `session.cost`, and the calls they made.
    pub subagent_cost: f64,
    pub subagent_replies: i64,
    pub subagent_sessions: i64,
}

/// Every top-level session with at least one message, with its facts. `None` when the database
/// cannot be read right now (busy, or mid-migration); the caller keeps what it had.
pub fn facts(database: &Path) -> Option<Vec<SessionFacts>> {
    let connection = Connection::open(database)?;
    let sessions = connection.sessions()?;
    let mut children: HashMap<&str, Vec<&Session>> = HashMap::new();
    for session in &sessions {
        if let Some(parent) = &session.parent_id {
            children.entry(parent.as_str()).or_default().push(session);
        }
    }
    let roots: Vec<&Session> = sessions.iter().filter(|s| s.parent_id.is_none() && s.message_count > 0).collect();
    if roots.is_empty() {
        return Some(Vec::new());
    }

    struct Counts {
        users: i64,
        replies: i64,
        summaries: i64,
        last_summary: Option<f64>,
        last: Option<f64>,
    }
    let mut counts: HashMap<String, Counts> = HashMap::new();
    connection.each(
        "SELECT session_id, SUM(role = 'user' AND instr(parts, '\"hidden\":true') = 0), SUM(role = 'assistant'), SUM(is_summary_message),
                MAX(CASE WHEN is_summary_message = 1 THEN created_at END), MAX(updated_at)
         FROM messages GROUP BY session_id",
        &[],
        |row| {
            if let Some(id) = row.text(0) {
                counts.insert(
                    id,
                    Counts { users: row.int(1), replies: row.int(2), summaries: row.int(3), last_summary: row.date(4), last: row.date(5) },
                );
            }
        },
    );

    let mut out: HashMap<String, SessionFacts> = HashMap::new();
    for session in roots {
        let mut facts = SessionFacts {
            session: session.clone(),
            first_prompt: None,
            last_prompt: None,
            turns: 0,
            turn_in_progress: false,
            model: None,
            provider: None,
            compactions: 0,
            last_compaction: None,
            last_activity: session.updated_at,
            replies: 0,
            subagent_cost: 0.0,
            subagent_replies: 0,
            subagent_sessions: 0,
        };
        if let Some(own) = counts.get(&session.id) {
            facts.turns = own.users;
            facts.replies = own.replies;
            facts.compactions = own.summaries;
            facts.last_compaction = own.last_summary;
            if let Some(last) = own.last {
                facts.last_activity = facts.last_activity.max(last);
            }
        }
        // A sub-agent's children are its own sub-agents: all of it is this session's share.
        let mut stack: Vec<&Session> = children.get(session.id.as_str()).cloned().unwrap_or_default();
        while let Some(child) = stack.pop() {
            facts.subagent_cost += child.cost;
            facts.subagent_sessions += 1;
            if let Some(theirs) = counts.get(&child.id) {
                facts.subagent_replies += theirs.replies;
                if let Some(last) = theirs.last {
                    facts.last_activity = facts.last_activity.max(last);
                }
            }
            stack.extend(children.get(child.id.as_str()).cloned().unwrap_or_default());
        }
        // Crush adds a finished child's cost into its parent; a running one is not added yet.
        facts.subagent_cost = facts.subagent_cost.min(session.cost);
        out.insert(session.id.clone(), facts);
    }

    // The last message of each session says whether a turn is in progress.
    connection.each(
        "SELECT session_id, role, parts FROM messages WHERE rowid IN (SELECT MAX(rowid) FROM messages GROUP BY session_id)",
        &[],
        |row| {
            let Some(facts) = row.text(0).and_then(|id| out.get_mut(&id)) else { return };
            facts.turn_in_progress =
                turn_in_progress(&row.text(1).unwrap_or_default(), &Parts::new(&row.text(2).unwrap_or_else(|| "[]".into())));
        },
    );
    // The first and the last prompt: the user's own words, never a hidden continuation.
    connection.each(
        "SELECT session_id, parts, rowid FROM messages
         WHERE role = 'user' AND rowid IN (
             SELECT MIN(rowid) FROM messages WHERE role = 'user' GROUP BY session_id
             UNION SELECT MAX(rowid) FROM messages WHERE role = 'user' GROUP BY session_id)
         ORDER BY rowid",
        &[],
        |row| {
            let Some(facts) = row.text(0).and_then(|id| out.get_mut(&id)) else { return };
            let Some(text) = Parts::new(&row.text(1).unwrap_or_else(|| "[]".into())).user_text() else { return };
            if facts.first_prompt.is_none() {
                facts.first_prompt = Some(text.clone());
            }
            facts.last_prompt = Some(text);
        },
    );
    connection.each(
        "SELECT session_id, model, provider FROM messages
         WHERE rowid IN (SELECT MAX(rowid) FROM messages WHERE role = 'assistant' AND model IS NOT NULL AND model != '' GROUP BY session_id)",
        &[],
        |row| {
            let Some(facts) = row.text(0).and_then(|id| out.get_mut(&id)) else { return };
            facts.model = row.text(1);
            facts.provider = row.text(2);
        },
    );
    Some(out.into_values().collect())
}

/// One session's messages, oldest first.
pub fn messages(database: &Path, session_id: &str) -> Option<Vec<Message>> {
    Connection::open(database)?.messages(session_id)
}

/// Every assistant message written since `since`, across the database, as (session, model,
/// when): the turns Silicon Burn counts, with the sessions to hang them on. Sub-agents' messages
/// are included — they are calls on the same bill.
#[allow(clippy::type_complexity)]
pub fn assistant_messages(database: &Path, since: f64) -> Option<(Vec<Session>, Vec<(String, Option<String>, f64)>)> {
    let connection = Connection::open(database)?;
    let sessions = connection.sessions()?;
    let mut messages = Vec::new();
    connection.each(
        "SELECT session_id, model, provider, created_at FROM messages WHERE role = 'assistant' AND created_at >= ? ORDER BY created_at, rowid",
        &[&(since as i64).to_string()],
        |row| {
            if let (Some(id), Some(at)) = (row.text(0), row.date(3)) {
                messages.push((id, row.text(1), at));
            }
        },
    );
    Some((sessions, messages))
}

/// The shell commands a session's replies ran that contain `needle` — the `command` of each
/// `bash` tool call — for finding the worktrees an agent made (`spinoffs`). The byte match is
/// SQLite's, on the row, so only replies that mention it are decoded at all.
pub fn commands(database: &Path, session_id: &str, needle: &str) -> Option<Vec<String>> {
    let connection = Connection::open(database)?;
    let mut out = Vec::new();
    let ok = connection.each(
        "SELECT parts FROM messages WHERE session_id = ? AND role = 'assistant' AND instr(parts, ?) > 0",
        &[session_id, needle],
        |row| {
            for (kind, data) in Parts::new(&row.text(0).unwrap_or_else(|| "[]".into())).items {
                if kind != "tool_call" || data.get("name").and_then(Value::as_str) != Some("bash") {
                    continue;
                }
                let input = data.get("input").and_then(Value::as_str).and_then(|raw| serde_json::from_str::<Value>(raw).ok());
                if let Some(command) =
                    input.as_ref().and_then(|input| input.get("command")).and_then(Value::as_str).filter(|c| c.contains(needle))
                {
                    out.push(command.to_string());
                }
            }
        },
    );
    ok.then_some(out)
}

/// What deleting one session takes: its sub-agents' sessions (Crush's own delete leaves them
/// behind, orphaned) and what its messages occupy in the database. `None` when the database
/// cannot be read or has no such session.
pub fn footprint(database: &Path, session_id: &str) -> Option<(Vec<String>, u64)> {
    let connection = Connection::open(database)?;
    let sessions = connection.sessions()?;
    if !sessions.iter().any(|session| session.id == session_id) {
        return None;
    }
    let mut subagents: Vec<String> = Vec::new();
    let mut stack: Vec<&Session> = sessions.iter().filter(|s| s.parent_id.as_deref() == Some(session_id)).collect();
    while let Some(child) = stack.pop() {
        subagents.push(child.id.clone());
        stack.extend(sessions.iter().filter(|s| s.parent_id.as_deref() == Some(child.id.as_str())));
    }
    let mut bytes: u64 = 0;
    for id in std::iter::once(session_id).chain(subagents.iter().map(String::as_str)) {
        connection.each("SELECT COALESCE(SUM(LENGTH(parts)), 0) FROM messages WHERE session_id = ?", &[id], |row| {
            bytes += row.int(0).max(0) as u64
        });
    }
    Some((subagents, bytes))
}

/// Deletes sessions the way Crush does itself — `crush session delete <id>`, in a transaction
/// of its own, with its messages and file history — so the app never writes into a database
/// another program owns. Returns what could not be deleted, in words.
pub fn delete(session_ids: &[&str], database: &Path, program: Option<&Path>, home: &Path) -> Vec<String> {
    if !database.exists() {
        return Vec::new(); // gone with its folder
    }
    let found = match program {
        Some(given) => crate::shell::is_executable(given).then(|| given.to_path_buf()),
        None => crate::shell::find_executable("crush", home),
    };
    let Some(crush) = found else {
        return vec![format!(
            "Crush is not installed on this Mac, so its session could not be deleted from {}",
            database.to_string_lossy()
        )];
    };
    let data_directory = database.parent().unwrap_or(Path::new("/"));
    let project = data_directory.parent().unwrap_or(Path::new("/")).to_string_lossy().into_owned();
    let mut failures = Vec::new();
    for id in session_ids {
        let short: String = id.chars().take(12).collect();
        let arguments = ["session", "delete", id, "--data-dir", &data_directory.to_string_lossy()];
        match crate::shell::run(&crush.to_string_lossy(), &arguments, Some(&project), std::time::Duration::from_secs(30)) {
            Ok(result) if result.ok() => {}
            Ok(result) => {
                let reason = [result.stderr.trim(), result.stdout.trim()]
                    .into_iter()
                    .find(|text| !text.is_empty())
                    .unwrap_or("crush session delete failed");
                failures.push(format!("Crush session {short}: {}", reason.chars().take(300).collect::<String>()));
            }
            Err(error) => failures.push(format!("Crush session {short}: {error}")),
        }
    }
    failures
}

/// Whether the model still owes the turn something, from the last message.
pub fn turn_in_progress(role: &str, parts: &Parts) -> bool {
    match role {
        "user" | "tool" => true,
        "assistant" => parts.finish_reason().is_none_or(|finish| finish == "tool_use"),
        _ => false,
    }
}

/// A session's title when it is one: Crush's placeholders are not.
pub fn title(raw: &str) -> Option<String> {
    let title = raw.trim();
    (!title.is_empty() && title != "Untitled Session" && title != "New Session").then(|| title.to_string())
}

// MARK: Parts

/// A message's `parts`: `[{"type": "text", "data": {...}}, ...]`.
pub struct Parts {
    pub items: Vec<(String, Map<String, Value>)>,
}

impl Parts {
    pub fn new(json: &str) -> Parts {
        let decoded = serde_json::from_str::<Value>(json).ok().and_then(|value| value.as_array().cloned()).unwrap_or_default();
        // A list holding anything but objects is no list of parts.
        if !decoded.iter().all(Value::is_object) {
            return Parts { items: Vec::new() };
        }
        let items = decoded
            .iter()
            .filter_map(|part| {
                let kind = part.get("type")?.as_str()?.to_string();
                Some((kind, part.get("data").and_then(Value::as_object).cloned().unwrap_or_default()))
            })
            .collect();
        Parts { items }
    }

    pub fn finish_reason(&self) -> Option<&str> {
        self.items.iter().rev().find(|(kind, _)| kind == "finish")?.1.get("reason")?.as_str()
    }

    /// What the user typed: the text parts that are not hidden continuations, joined.
    pub fn user_text(&self) -> Option<String> {
        let texts: Vec<&str> = self
            .items
            .iter()
            .filter(|(kind, data)| kind == "text" && data.get("hidden").and_then(Value::as_bool) != Some(true))
            .filter_map(|(_, data)| data.get("text")?.as_str().map(str::trim).filter(|text| !text.is_empty()))
            .collect();
        (!texts.is_empty()).then(|| texts.join("\n\n"))
    }
}

// MARK: Model catalog

/// The context windows Crush compacts against, from the model catalog it keeps in its global
/// data folder (`providers.json`, and `hyper.json` for Charm's own gateway). Read again when
/// one of those files changes.
pub struct Catalog {
    directory: PathBuf,
    stamps: Vec<(PathBuf, FileStamp)>,
    windows: HashMap<String, i64>,
}

impl Catalog {
    pub fn new(directory: PathBuf) -> Catalog {
        Catalog { directory, stamps: Vec::new(), windows: HashMap::new() }
    }

    pub fn context_window(&mut self, provider: Option<&str>, model: Option<&str>) -> Option<i64> {
        let model = model.map(str::trim).filter(|m| !m.is_empty())?;
        self.reload_if_changed();
        if let Some(window) = provider.and_then(|provider| self.windows.get(&format!("{provider}/{model}"))) {
            return Some(*window);
        }
        self.windows.get(model).copied()
    }

    fn reload_if_changed(&mut self) {
        let files: Vec<PathBuf> = ["providers.json", "hyper.json"].iter().map(|name| self.directory.join(name)).collect();
        let now: Vec<(PathBuf, FileStamp)> =
            files.iter().filter_map(|path| FileStamp::of(path).map(|stamp| (path.clone(), stamp))).collect();
        if now == self.stamps {
            return;
        }
        self.stamps = now;
        let mut found: HashMap<String, i64> = HashMap::new();
        for path in files {
            let Some(json) = std::fs::read(&path).ok().and_then(|data| serde_json::from_slice::<Value>(&data).ok()) else { continue };
            let providers: Vec<Value> = match json {
                Value::Array(list) => list,
                object @ Value::Object(_) => vec![object],
                _ => Vec::new(),
            };
            for provider in providers {
                let provider_id = provider.get("id").and_then(Value::as_str).unwrap_or("");
                for model in provider.get("models").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
                    let window = model.get("context_window").and_then(|w| w.as_i64().or_else(|| w.as_f64().map(|f| f as i64)));
                    let (Some(id), Some(window)) = (model.get("id").and_then(Value::as_str), window.filter(|w| *w > 0)) else { continue };
                    found.insert(format!("{provider_id}/{id}"), window);
                    // A model id alone answers for the first provider that lists it.
                    found.entry(id.to_string()).or_insert(window);
                }
            }
        }
        self.windows = found;
    }
}

// MARK: SQLite

#[link(name = "sqlite3")]
extern "C" {
    fn sqlite3_open_v2(filename: *const c_char, db: *mut *mut c_void, flags: c_int, vfs: *const c_char) -> c_int;
    fn sqlite3_close_v2(db: *mut c_void) -> c_int;
    fn sqlite3_busy_timeout(db: *mut c_void, milliseconds: c_int) -> c_int;
    fn sqlite3_exec(db: *mut c_void, sql: *const c_char, callback: *const c_void, argument: *mut c_void, error: *mut *mut c_char) -> c_int;
    fn sqlite3_prepare_v2(
        db: *mut c_void,
        sql: *const c_char,
        bytes: c_int,
        statement: *mut *mut c_void,
        tail: *mut *const c_char,
    ) -> c_int;
    fn sqlite3_step(statement: *mut c_void) -> c_int;
    fn sqlite3_finalize(statement: *mut c_void) -> c_int;
    fn sqlite3_bind_text(statement: *mut c_void, index: c_int, text: *const c_char, bytes: c_int, destructor: isize) -> c_int;
    fn sqlite3_column_type(statement: *mut c_void, column: c_int) -> c_int;
    fn sqlite3_column_text(statement: *mut c_void, column: c_int) -> *const c_char;
    fn sqlite3_column_int64(statement: *mut c_void, column: c_int) -> i64;
    fn sqlite3_column_double(statement: *mut c_void, column: c_int) -> f64;
}

const SQLITE_OK: c_int = 0;
const SQLITE_ERROR: c_int = 1;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
const SQLITE_NULL: c_int = 5;
const SQLITE_OPEN_READONLY: c_int = 0x1;
const SQLITE_OPEN_READWRITE: c_int = 0x2;
const SQLITE_OPEN_CREATE: c_int = 0x4;
const SQLITE_OPEN_URI: c_int = 0x40;
const SQLITE_OPEN_NOMUTEX: c_int = 0x8000;
/// "Copy the text before returning": the bound string need not outlive the call.
const SQLITE_TRANSIENT: isize = -1;

/// A read-only connection. One per read, closed when dropped.
pub struct Connection {
    handle: *mut c_void,
}

pub struct Row {
    statement: *mut c_void,
}

impl Row {
    pub fn text(&self, column: c_int) -> Option<String> {
        unsafe {
            if sqlite3_column_type(self.statement, column) == SQLITE_NULL {
                return None;
            }
            let raw = sqlite3_column_text(self.statement, column);
            (!raw.is_null()).then(|| CStr::from_ptr(raw).to_string_lossy().into_owned())
        }
    }

    pub fn int(&self, column: c_int) -> i64 {
        unsafe { sqlite3_column_int64(self.statement, column) }
    }

    pub fn double(&self, column: c_int) -> f64 {
        unsafe { sqlite3_column_double(self.statement, column) }
    }

    /// Whole seconds since 1970, as Crush stores every date.
    pub fn date(&self, column: c_int) -> Option<f64> {
        unsafe { (sqlite3_column_type(self.statement, column) != SQLITE_NULL).then(|| sqlite3_column_int64(self.statement, column) as f64) }
    }
}

/// A path as the path of a `file:` URI: everything but the unreserved characters and `/` escaped.
fn uri_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

impl Connection {
    fn open_raw(name: &str, flags: c_int) -> Option<*mut c_void> {
        let name = CString::new(name).ok()?;
        let mut db: *mut c_void = std::ptr::null_mut();
        let result = unsafe { sqlite3_open_v2(name.as_ptr(), &mut db, flags | SQLITE_OPEN_NOMUTEX, std::ptr::null()) };
        if result != SQLITE_OK || db.is_null() {
            if !db.is_null() {
                unsafe { sqlite3_close_v2(db) };
            }
            return None;
        }
        Some(db)
    }

    /// Whether the connection can actually read: a WAL database opened read-only with no `-shm`
    /// opens fine and fails at the first statement. Closes the handle when it cannot.
    fn readable(db: *mut c_void) -> bool {
        let sql = c"SELECT 1 FROM sqlite_master LIMIT 1";
        let mut statement: *mut c_void = std::ptr::null_mut();
        let ok = unsafe {
            sqlite3_prepare_v2(db, sql.as_ptr(), -1, &mut statement, std::ptr::null_mut()) == SQLITE_OK
                && sqlite3_step(statement) != SQLITE_ERROR
        };
        unsafe {
            sqlite3_finalize(statement);
            if !ok {
                sqlite3_close_v2(db);
            }
        }
        ok
    }

    /// Opens the database for reading only, or `None` when it cannot be read.
    ///
    /// While Crush has it open there is a `-wal`, and a plain read-only open sees the latest
    /// commit through it. With no `-wal` Crush has checkpointed and closed: a read-only open of
    /// a WAL database would then fail, and `immutable` reads the file as it stands.
    pub fn open(database: &Path) -> Option<Connection> {
        if !database.exists() {
            return None;
        }
        let path = database.to_string_lossy();
        let live =
            wal_path(database).exists().then(|| Self::open_raw(&path, SQLITE_OPEN_READONLY)).flatten().filter(|db| Self::readable(*db));
        let handle = match live {
            Some(handle) => handle,
            None => Self::open_raw(&format!("file:{}?immutable=1", uri_path(&path)), SQLITE_OPEN_READONLY | SQLITE_OPEN_URI)
                .filter(|db| Self::readable(*db))?,
        };
        // Crush holds its write lock for the length of one statement; a read that meets it waits
        // briefly rather than failing the scan.
        unsafe {
            sqlite3_busy_timeout(handle, 250);
            sqlite3_exec(handle, c"PRAGMA query_only = 1".as_ptr(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut());
        }
        Some(Connection { handle })
    }

    /// Runs `sql` and hands each row over. False when the statement could not be run to its end.
    pub fn each(&self, sql: &str, bind: &[&str], mut row: impl FnMut(&Row)) -> bool {
        let Ok(sql) = CString::new(sql) else { return false };
        let mut statement: *mut c_void = std::ptr::null_mut();
        unsafe {
            if sqlite3_prepare_v2(self.handle, sql.as_ptr(), -1, &mut statement, std::ptr::null_mut()) != SQLITE_OK || statement.is_null() {
                sqlite3_finalize(statement);
                return false;
            }
            for (index, value) in bind.iter().enumerate() {
                let Ok(value) = CString::new(*value) else { continue };
                sqlite3_bind_text(statement, index as c_int + 1, value.as_ptr(), -1, SQLITE_TRANSIENT);
            }
            let done = loop {
                match sqlite3_step(statement) {
                    SQLITE_ROW => row(&Row { statement }),
                    step => break step == SQLITE_DONE,
                }
            };
            sqlite3_finalize(statement);
            done
        }
    }

    pub fn sessions(&self) -> Option<Vec<Session>> {
        let filled = |text: Option<String>| text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        let mut out = Vec::new();
        let ok = self.each(
            "SELECT id, parent_session_id, title, message_count, prompt_tokens, completion_tokens, cost, summary_message_id, created_at, updated_at FROM sessions",
            &[],
            |row| {
                let Some(id) = row.text(0) else { return };
                out.push(Session {
                    id,
                    parent_id: filled(row.text(1)),
                    title: row.text(2).unwrap_or_default(),
                    message_count: row.int(3),
                    prompt_tokens: row.int(4),
                    completion_tokens: row.int(5),
                    cost: row.double(6),
                    summary_message_id: filled(row.text(7)),
                    created_at: row.date(8).unwrap_or(f64::MIN),
                    updated_at: row.date(9).unwrap_or(f64::MIN),
                });
            },
        );
        ok.then_some(out)
    }

    pub fn messages(&self, session_id: &str) -> Option<Vec<Message>> {
        let filled = |text: Option<String>| text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        let mut out = Vec::new();
        let ok = self.each(
            "SELECT rowid, id, session_id, role, parts, model, provider, created_at, updated_at, finished_at, is_summary_message
             FROM messages WHERE session_id = ? ORDER BY created_at, rowid",
            &[session_id],
            |row| {
                let Some(id) = row.text(1) else { return };
                out.push(Message {
                    row_id: row.int(0),
                    id,
                    session_id: row.text(2).unwrap_or_else(|| session_id.to_string()),
                    role: row.text(3).unwrap_or_default(),
                    parts: row.text(4).unwrap_or_else(|| "[]".into()),
                    model: filled(row.text(5)),
                    provider: filled(row.text(6)),
                    created_at: row.date(7).unwrap_or(f64::MIN),
                    updated_at: row.date(8).unwrap_or(f64::MIN),
                    finished_at: row.date(9),
                    is_summary: row.int(10) != 0,
                });
            },
        );
        ok.then_some(out)
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        unsafe { sqlite3_close_v2(self.handle) };
    }
}

/// For tests and fixtures only: a database that can be written, as Crush itself would hold it.
/// Nothing in the app opens a Crush database this way.
pub struct Writer {
    handle: *mut c_void,
}

impl Writer {
    pub fn open(database: &Path) -> Option<Writer> {
        Connection::open_raw(&database.to_string_lossy(), SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE).map(|handle| Writer { handle })
    }

    pub fn exec(&self, sql: &str) -> bool {
        let Ok(sql) = CString::new(sql) else { return false };
        unsafe { sqlite3_exec(self.handle, sql.as_ptr(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut()) == SQLITE_OK }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        unsafe { sqlite3_close_v2(self.handle) };
    }
}

/// A database as Crush leaves it — in WAL mode and, closed cleanly, with no `-wal` beside it —
/// holding a fixture: a finished session with a sub-agent, a
/// compaction and a hidden continuation; one with a prompt and no reply; one never used.
pub fn write_fixture(database: &Path) -> bool {
    if let Some(folder) = database.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    let Some(writer) = Writer::open(database) else { return false };
    writer.exec(include_str!("fixtures/crush.sql")) && writer.exec("PRAGMA journal_mode = WAL")
}

#[cfg(test)]
mod tests {
    use super::*;

    const FINISHED: &str = "8474d852-1d0b-428f-b127-8f4bbe8460cf";
    const WORKING: &str = "f236970e-f378-413a-95d6-e9eb9f0c6a1f";

    fn fixture(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("baboon-crush-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let database = folder.join(".crush").join(FILE_NAME);
        assert!(write_fixture(&database));
        assert!(!wal_path(&database).exists(), "closed cleanly, there is no log beside it");
        database
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn facts_read_every_top_level_session_with_something_in_it() {
        let database = fixture("facts");
        let facts = facts(&database).unwrap();
        let mut ids: Vec<&str> = facts.iter().map(|f| f.session.id.as_str()).collect();
        ids.sort();
        assert_eq!(ids, [FINISHED, WORKING], "the unused session and the sub-agent are not listed");

        let done = facts.iter().find(|f| f.session.id == FINISHED).unwrap();
        assert_eq!(done.first_prompt.as_deref(), Some("Fix the login redirect in auth.go"));
        assert_eq!(done.last_prompt.as_deref(), Some("Now run the tests again"), "a hidden continuation is not a prompt");
        assert_eq!((done.turns, done.replies, done.compactions), (2, 4, 1));
        assert!(done.last_compaction.is_some() && !done.turn_in_progress);
        assert_eq!((done.model.as_deref(), done.provider.as_deref()), (Some("claude-fable-5-1"), Some("anthropic")));
        assert_eq!((done.subagent_sessions, done.subagent_replies), (1, 1));
        assert!(close(done.subagent_cost, 0.05) && close(done.session.cost, 0.47));
        assert_eq!((done.session.prompt_tokens, done.session.completion_tokens), (41_000, 1_200));

        let open = facts.iter().find(|f| f.session.id == WORKING).unwrap();
        assert!(open.turn_in_progress, "a prompt with no reply is a turn under way");
        assert_eq!(title(&open.session.title), None, "Crush's placeholder title is not a title");
        assert_eq!(messages(&database, FINISHED).unwrap().len(), 9);
        let _ = std::fs::remove_dir_all(database.parent().unwrap().parent().unwrap());
    }

    /// While Crush has the database open, its newest writes are in the WAL only; the reader goes
    /// through it, and the stamp moves with it.
    #[test]
    fn writes_still_in_the_write_ahead_log_are_read() {
        let database = fixture("wal");
        let before = stamp(&database).unwrap();
        let writer = Writer::open(&database).unwrap();
        writer.exec("PRAGMA wal_autocheckpoint = 0");
        assert!(writer.exec(
            "INSERT INTO sessions (id, title, message_count, prompt_tokens, completion_tokens, cost, updated_at, created_at)
             VALUES ('wal-only', 'Written a moment ago', 1, 0, 0, 0, strftime('%s','now'), strftime('%s','now'));
             INSERT INTO messages (id, session_id, role, parts, created_at, updated_at)
             VALUES ('m-wal', 'wal-only', 'user', '[{\"type\":\"text\",\"data\":{\"text\":\"Still in the log\"}}]', strftime('%s','now'), strftime('%s','now'));"
        ));
        assert!(wal_path(&database).exists());
        assert_ne!(stamp(&database).unwrap(), before, "a write to the log moves the stamp");
        let facts = facts(&database).unwrap();
        assert_eq!(facts.iter().find(|f| f.session.id == "wal-only").unwrap().last_prompt.as_deref(), Some("Still in the log"));
        drop(writer);
        let _ = std::fs::remove_dir_all(database.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn an_unreadable_database_says_so_and_the_catalog_answers_by_provider_then_model() {
        let missing = std::env::temp_dir().join("baboon-crush-missing/crush.db");
        assert!(facts(&missing).is_none() && stamp(&missing).is_none());

        let folder = std::env::temp_dir().join(format!("baboon-crush-{}-catalog", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("providers.json"),
            r#"[{"id":"anthropic","models":[{"id":"claude-fable-5-1","context_window":1000000}]},{"id":"other","models":[{"id":"claude-fable-5-1","context_window":200000},{"id":"none","context_window":0}]}]"#,
        )
        .unwrap();
        std::fs::write(
            folder.join("projects.json"),
            r#"{"projects":[{"path":"/a/b","data_dir":""},{"path":"/c","data_dir":"/elsewhere/.crush"},{"path":" "}]}"#,
        )
        .unwrap();
        let mut catalog = Catalog::new(folder.clone());
        assert_eq!(catalog.context_window(Some("other"), Some("claude-fable-5-1")), Some(200_000));
        assert_eq!(catalog.context_window(None, Some("claude-fable-5-1")), Some(1_000_000), "the first provider that lists it");
        assert_eq!(catalog.context_window(Some("anthropic"), Some("none")), None);
        assert_eq!(catalog.context_window(Some("anthropic"), None), None);
        let projects = registered_projects(&folder);
        assert_eq!(projects.len(), 2);
        assert_eq!(projects[0].database(), PathBuf::from("/a/b/.crush/crush.db"));
        assert_eq!(projects[1].database(), PathBuf::from("/elsewhere/.crush/crush.db"));
        assert_eq!(global_data_directory(Path::new("/h"), Some(" "), Some("/x")), PathBuf::from("/x/crush"));
        assert_eq!(global_data_directory(Path::new("/h"), None, None), PathBuf::from("/h/.local/share/crush"));
        assert_eq!(uri_path("/a b/é#?.db"), "/a%20b/%C3%A9%23%3F.db");
        let _ = std::fs::remove_dir_all(&folder);
    }
}

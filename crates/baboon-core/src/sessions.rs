//! Finds every coding-agent session that belongs to a worktree, from the logs the CLIs keep, and
//! tells which ones are running right now from the process table.
//!
//! Nothing here starts or drives an agent: the app only reads what `claude`, `codex`, `droid` and
//! `crush` write for themselves, wherever they were launched. A session's state is the CLI's own process
//! plus the end of its log.
//!
//! Reads are bounded: a session's head (its first prompt and folder) is read once and cached by
//! path; its tail (title, last prompt, whether a turn is in progress) is re-read only when the
//! file has changed; what its log says as a whole is brought up to date from what was appended
//! (`logreader`). A few hundred sessions cost a few milliseconds per scan.
//!
//! Every cache here is owned by the `Scanner`, keyed by the log's path, and dropped by
//! `forget_file` when the log is deleted. None holds a log's bytes: heads and tails keep a few
//! strings, tallies a few numbers.
//!
//! Crush keeps no log: its sessions are rows of a SQLite database per project (`crush`), read
//! again only when the database's stamp — the file and its write-ahead log — moves.

#[path = "sessionlogs.rs"]
mod logs;
pub use logs::{claude_sidecars, crush_item, short_byte_count, LogItem, SessionLogDeletion, SessionLogSet};

use crate::crush;
use crate::logreader::{self, Tally};
use crate::process::{self, Provider, WorktreeActivity, WorktreeProcess};
use crate::spend::{CompactionRecord, ContextUsage, SessionContext, SessionSpend, SpendShare};
use crate::time::{now_seconds, seconds_of};
use crate::transcript::{self, Head};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// A process is alive and the transcript says a turn is in progress: the agent is working.
    Working,
    /// A process is alive and the last turn ended: the agent is waiting for a prompt.
    Waiting,
    /// No process: the session can be resumed.
    Ended,
}

impl State {
    pub fn raw(self) -> &'static str {
        match self {
            State::Working => "working",
            State::Waiting => "waiting",
            State::Ended => "ended",
        }
    }

    pub fn is_live(self) -> bool {
        self != State::Ended
    }

    pub fn title(self) -> &'static str {
        match self {
            State::Working => "Working",
            State::Waiting => "Waiting",
            State::Ended => "Ended",
        }
    }
}

/// Where a live session's process runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Host {
    /// In a terminal the app hosts.
    Baboon { terminal_id: String, pid: i32 },
    /// Anywhere else: a terminal window, an editor's panel.
    External { pid: i32 },
}

/// The sessions of `before` that `after` lists under another id: each old id with the id its
/// process goes by now. A session still listed, and one whose process is gone, follow nothing.
pub fn followed(before: &HashMap<String, Vec<Session>>, after: &HashMap<String, Vec<Session>>) -> Vec<(String, String)> {
    let listed: std::collections::HashSet<String> = after.values().flatten().map(Session::id).collect();
    let mut moved: Vec<(String, String)> = before
        .values()
        .flatten()
        .filter(|old| !listed.contains(&old.id()))
        .filter_map(|old| Some((old.id(), old.successor(after.values().flatten())?.id())))
        .collect();
    moved.sort();
    moved.dedup();
    moved
}

/// A terminal the app hosts: its id and the pid of the shell (or agent) it runs, so a session
/// found under that pid is known to be typed-into from the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedProcess {
    pub terminal_id: String,
    pub pid: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub provider: Provider,
    pub session_id: String,
    /// The worktree it belongs to, canonical.
    pub cwd: String,
    pub title: String,
    pub transcript: Option<PathBuf>,
    /// Seconds since 1970, as every date here.
    pub started_at: Option<f64>,
    pub last_activity: f64,
    pub state: State,
    pub host: Option<Host>,
    pub last_prompt: Option<String>,
    pub model: Option<String>,
    pub turns: i64,
    /// What the end of the log says, whether or not a process is alive.
    pub turn_in_progress: bool,
    /// The CLI signed off: the log's last record is its exit summary.
    pub exited: bool,
    pub effort: Option<String>,
    pub compactions: i64,
    pub last_compaction: Option<f64>,
    pub last_compaction_record: Option<CompactionRecord>,
    pub context: Option<SessionContext>,
    pub spend: SessionSpend,
}

impl Session {
    /// A session with nothing known of it but whose it is and where: what a caller fills in.
    pub fn bare(provider: Provider, session_id: &str, cwd: &str) -> Session {
        Session {
            provider,
            session_id: session_id.to_string(),
            cwd: cwd.to_string(),
            title: String::new(),
            transcript: None,
            started_at: None,
            last_activity: 0.0,
            state: State::Ended,
            host: None,
            last_prompt: None,
            model: None,
            turns: 0,
            turn_in_progress: false,
            exited: false,
            effort: None,
            compactions: 0,
            last_compaction: None,
            last_compaction_record: None,
            context: None,
            spend: SessionSpend::default(),
        }
    }

    pub fn key(provider: Provider, session_id: &str) -> String {
        format!("{}:{session_id}", provider.raw())
    }

    /// Unique across providers.
    pub fn id(&self) -> String {
        Session::key(self.provider, &self.session_id)
    }

    pub fn pid(&self) -> Option<i32> {
        match &self.host {
            Some(Host::Baboon { pid, .. } | Host::External { pid }) => Some(*pid),
            None => None,
        }
    }

    /// The hosted terminal this session runs in, when it runs in one.
    pub fn hosted_terminal(&self) -> Option<&str> {
        match &self.host {
            Some(Host::Baboon { terminal_id, .. }) => Some(terminal_id),
            _ => None,
        }
    }

    /// The session a later scan lists for the very process `self` was running in, when `self`
    /// is listed no more: the same provider and pid (and, hosted, the same terminal) under
    /// another id. A hosted Codex or Droid has no log until its first prompt, so the scan first
    /// lists it under its pid and then, the log written and tied, under the log's id; the
    /// process — and the session — is the same, and anything pointing at the old id follows it.
    pub fn successor<'a>(&self, among: impl IntoIterator<Item = &'a Session>) -> Option<&'a Session> {
        let pid = self.pid()?;
        let (id, terminal) = (self.id(), self.hosted_terminal());
        among.into_iter().find(|other| {
            other.id() != id
                && other.provider == self.provider
                && other.pid() == Some(pid)
                && (terminal.is_none() || other.hosted_terminal() == terminal)
        })
    }

    /// What to type to pick the session up again.
    pub fn resume_command(&self) -> String {
        match self.provider {
            Provider::ClaudeCode => format!("claude --resume {}", self.session_id),
            Provider::Codex => format!("codex resume {}", self.session_id),
            Provider::Droid => format!("droid --resume {}", self.session_id),
            Provider::Crush => format!("crush --session {}", self.session_id),
        }
    }
}

/// Which process writes which log — remembered across scans and launches, for every provider
/// alike. A log tied to a live process is that process's and no other's; a log whose writer has
/// died is a past session until something names it again — a `--resume` on a command line, or
/// the log being written afresh well after the death. Without this, an agent that died with the
/// app was pinned, at the next launch, onto whichever unrelated agent happened to be alive in
/// the same folder.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tie {
    pub pid: i32,
    pub process_start: f64,
    /// The last scan that saw the process; a death is dated by it.
    pub last_seen_alive: f64,
    /// Named by the process itself (its command line, or the id it hands its commands), not inferred.
    pub exact: bool,
}

/// A log written this long after a writer that had *named* it was last seen alive is being
/// written by someone else (`claude --continue`), and is open to matching again. A writer that
/// was only inferred releases its log the moment it is written after the last sighting.
pub const DEATH_SLACK: f64 = 60.0;
/// A log this big is first read off the scan, so a scan never waits on a long history.
pub const INLINE_TALLY_LIMIT: u64 = 2 << 20;
/// Foundation's reference date (2001-01-01), which the ties file's dates are counted from.
const REFERENCE_DATE: f64 = 978_307_200.0;

/// What the end of a log said, without the entries read on the way.
#[derive(Debug, Clone, Default)]
struct TailFacts {
    size: u64,
    modified: f64,
    title: Option<String>,
    last_prompt: Option<String>,
    model: Option<String>,
    turn_in_progress: bool,
    turns: i64,
    exited: bool,
}

#[derive(Debug, Clone)]
struct CodexMeta {
    id: String,
    cwd: String,
    started: Option<f64>,
}

pub struct Scanner {
    pub home: PathBuf,
    /// `CLAUDE_CONFIG_DIR` and `CODEX_HOME` as the process was started with; tests set their own.
    pub claude_config: Option<String>,
    pub codex_home: Option<String>,
    /// Crush's global data folder: `CRUSH_GLOBAL_DATA`, else `XDG_DATA_HOME/crush`, else the home's.
    pub crush_global: PathBuf,
    /// The `crush` to delete a session with, when not the one found on this Mac (tests).
    pub crush_program: Option<PathBuf>,
    /// Crush's databases, read again only once one's stamp moves: the sessions each held at
    /// that read. Keyed by the database's path; one no root asks for any more is dropped at the
    /// next scan.
    crush_reads: HashMap<String, (crush::Stamp, Vec<crush::SessionFacts>)>,
    /// Crush's `projects.json`, re-read when it changes.
    crush_registry: (Option<crush::FileStamp>, Vec<crush::Project>),
    /// The model catalog Crush compacts against, for a session's context window.
    crush_catalog: Option<crush::Catalog>,
    heads: HashMap<String, Head>,
    /// Files read for a first prompt that had none yet, by size: re-read only once they grow.
    promptless: HashMap<String, u64>,
    /// Codex rollout files whose first line named no cwd, by size.
    cwdless: HashMap<String, u64>,
    tails: HashMap<String, TailFacts>,
    tallies: HashMap<String, Tally>,
    /// Logs whose first sight is being read on a thread of its own, and what those have finished.
    tallying: HashSet<String>,
    finished: Arc<Mutex<Vec<(String, Tally)>>>,
    /// The subagent logs of a Claude Code session — `<session>/subagents/*.jsonl` — listed once
    /// per change to that folder.
    subagent_listings: HashMap<String, (f64, Vec<PathBuf>)>,
    codex_meta: HashMap<String, CodexMeta>,
    codex_titles: HashMap<String, String>,
    codex_titles_read: Option<Instant>,
    /// The rollout files of each day folder, kept until the folder's modification date moves.
    codex_day_listings: HashMap<String, (f64, Vec<PathBuf>)>,
    /// Session ids learned from an agent's children, by process (pid and start second): a
    /// process never changes session, so one sighting is enough.
    announced: HashMap<String, String>,
    announcements_this_scan: Option<HashMap<i32, String>>,
    records_this_scan: Option<HashMap<i32, (String, f64)>>,
    /// By session key.
    ties: HashMap<String, Tie>,
    ties_path: Option<PathBuf>,
    ties_changed: bool,
    ties_reshaped: bool,
    ties_saved_at: f64,
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// A path as the app names it: symlinks resolved, and the temp and var trees without `/private`.
pub fn canonical(path: &str) -> String {
    process::normalized(&crate::canonical_path(path))
}

fn size_and_date(path: &Path) -> Option<(u64, f64)> {
    let info = std::fs::metadata(path).ok().filter(|info| info.is_file())?;
    Some((info.len(), info.modified().map(seconds_of).unwrap_or(0.0)))
}

fn directory_modified(path: &Path) -> Option<f64> {
    let info = std::fs::metadata(path).ok().filter(|info| info.is_dir())?;
    Some(info.modified().map(seconds_of).unwrap_or(0.0))
}

/// The entries of a folder that are not hidden.
fn listing(directory: &Path) -> Option<Vec<PathBuf>> {
    let entries = std::fs::read_dir(directory).ok()?;
    Some(
        entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| !path.file_name().is_some_and(|name| name.to_string_lossy().starts_with('.')))
            .collect(),
    )
}

fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension().is_some_and(|e| e == extension)
}

fn stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Claude Code keeps one folder per working directory, named by the path with every character
/// that is not an ASCII letter or digit turned into a dash.
pub fn claude_project_folder(path: &str) -> String {
    path.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// The id a Claude Code was started with (`claude --session-id <uuid>`): the name of the log it
/// will write, known before the log exists.
pub fn command_line_session_id(arguments: &[String]) -> Option<String> {
    let index = arguments.iter().position(|a| a == "--session-id")?;
    let id = arguments.get(index + 1)?;
    (id.len() == 36 && uuid::Uuid::parse_str(id).is_ok()).then(|| id.to_lowercase())
}

/// The canonical root a folder belongs to: itself, or the longest root it is inside — a session
/// started in a subfolder of a worktree (packages/api) belongs to the worktree.
pub fn match_root(cwd: &str, roots: &HashMap<String, String>) -> Option<String> {
    let canonical = canonical(cwd);
    if roots.contains_key(&canonical) {
        return Some(canonical);
    }
    roots.keys().filter(|root| canonical.starts_with(&format!("{root}/"))).max_by_key(|root| root.chars().count()).cloned()
}

impl Scanner {
    /// `ties_path`: where the process-to-log ties are kept between launches, if anywhere.
    pub fn new(home: PathBuf, ties_path: Option<PathBuf>) -> Scanner {
        let variable = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        let crush_global =
            crush::global_data_directory(&home, variable("CRUSH_GLOBAL_DATA").as_deref(), variable("XDG_DATA_HOME").as_deref());
        Scanner {
            home,
            claude_config: variable("CLAUDE_CONFIG_DIR"),
            codex_home: variable("CODEX_HOME"),
            crush_global,
            crush_program: None,
            crush_reads: HashMap::new(),
            crush_registry: (None, Vec::new()),
            crush_catalog: None,
            heads: HashMap::new(),
            promptless: HashMap::new(),
            cwdless: HashMap::new(),
            tails: HashMap::new(),
            tallies: HashMap::new(),
            tallying: HashSet::new(),
            finished: Arc::new(Mutex::new(Vec::new())),
            subagent_listings: HashMap::new(),
            codex_meta: HashMap::new(),
            codex_titles: HashMap::new(),
            codex_titles_read: None,
            codex_day_listings: HashMap::new(),
            announced: HashMap::new(),
            announcements_this_scan: None,
            records_this_scan: None,
            ties: load_ties(ties_path.as_deref()),
            ties_path,
            ties_changed: false,
            ties_reshaped: false,
            ties_saved_at: 0.0,
        }
    }

    pub fn tie_for(&self, session_key: &str) -> Option<Tie> {
        self.ties.get(session_key).copied()
    }

    // MARK: Entry point

    /// Sessions per worktree root (the roots as given), live ones first, then newest activity.
    pub fn scan(
        &mut self,
        roots: &[String],
        activity: &HashMap<String, WorktreeActivity>,
        hosted: &[HostedProcess],
        providers: &[Provider],
    ) -> HashMap<String, Vec<Session>> {
        let mut out = HashMap::new();
        // Canonical root to the root as given; the first given wins.
        let mut canonical_roots: HashMap<String, String> = HashMap::new();
        for root in roots {
            canonical_roots.entry(canonical(root)).or_insert_with(|| root.clone());
        }
        if canonical_roots.is_empty() {
            return out;
        }
        self.collect_finished_tallies();
        self.announcements_this_scan = None;
        self.records_this_scan = None;

        let mut found: Vec<Session> = Vec::new();
        if providers.contains(&Provider::ClaudeCode) {
            found.extend(self.claude_sessions(&canonical_roots));
        }
        if providers.contains(&Provider::Codex) {
            found.extend(self.codex_sessions(&canonical_roots));
        }
        if providers.contains(&Provider::Droid) {
            found.extend(self.droid_sessions(&canonical_roots));
        }
        if providers.contains(&Provider::Crush) {
            found.extend(self.crush_sessions(&canonical_roots));
        }
        let mut by_root: HashMap<String, Vec<Session>> = HashMap::new();
        for session in found {
            by_root.entry(session.cwd.clone()).or_default().push(session);
        }

        // Which sessions are alive: match each agent process in a root to the session it writes.
        // Two agents in one worktree each get their own; a process with no log yet is listed on
        // its own so it is not missed.
        let now = now_seconds();
        let mut standing: HashMap<String, bool> = HashMap::new();
        let nothing = WorktreeActivity::default();
        for (canonical_root, original) in &canonical_roots {
            let mut sessions = by_root.remove(canonical_root).unwrap_or_default();
            let live = activity.get(original).unwrap_or(&nothing);
            let mut processes: Vec<&WorktreeProcess> = live.processes.iter().filter(|p| p.agent_provider().is_some()).collect();
            processes.sort_by(|a, b| b.started_at.total_cmp(&a.started_at));
            let mut claimed: HashSet<String> = HashSet::new();
            for process in &processes {
                let Some(provider) = process.agent_provider() else { continue };
                let host = host_for(process, &live.processes, hosted);
                let known = if provider == Provider::ClaudeCode {
                    self.recorded_session_id(process)
                        .or_else(|| self.announced_session_id(process))
                        .or_else(|| command_line_session_id(&process.arguments))
                } else {
                    None
                };
                let lone_crush =
                    provider == Provider::Crush && processes.iter().filter(|p| p.agent_provider() == Some(Provider::Crush)).count() == 1;
                let (index, exact) = self.session_of(
                    process,
                    provider,
                    known.as_deref(),
                    &sessions,
                    &claimed,
                    processes.len() == 1,
                    lone_crush,
                    &mut standing,
                );
                if let Some(index) = index {
                    let session = &mut sessions[index];
                    claimed.insert(session.id());
                    session.host = Some(host);
                    session.state = if session.turn_in_progress { State::Working } else { State::Waiting };
                    let key = session.id();
                    self.tie(&key, process, exact, now);
                } else if now - process.started_at >= 5.0 {
                    // Known by id but without a log yet (no prompt so far), or not known at all.
                    let title = provider.title();
                    let placeholder = Session {
                        provider,
                        session_id: known.clone().unwrap_or_else(|| format!("pid-{}", process.pid)),
                        cwd: canonical_root.clone(),
                        title: if known.is_some() {
                            format!("{title} session · nothing asked yet")
                        } else {
                            format!("{title} session (pid {})", process.pid)
                        },
                        transcript: None,
                        started_at: Some(process.started_at),
                        last_activity: process.started_at,
                        state: State::Waiting,
                        host: Some(host),
                        last_prompt: Some(
                            if known.is_some() {
                                "Running; its transcript starts with the first prompt"
                            } else {
                                "Running; its transcript has not been found yet"
                            }
                            .to_string(),
                        ),
                        model: None,
                        turns: 0,
                        turn_in_progress: false,
                        exited: false,
                        effort: None,
                        compactions: 0,
                        last_compaction: None,
                        last_compaction_record: None,
                        context: None,
                        spend: SessionSpend::default(),
                    };
                    // The next process must not take it over.
                    claimed.insert(placeholder.id());
                    sessions.push(placeholder);
                }
            }
            sessions.sort_by(|a, b| b.state.is_live().cmp(&a.state.is_live()).then(b.last_activity.total_cmp(&a.last_activity)));
            if !sessions.is_empty() {
                out.insert(original.clone(), sessions);
            }
        }
        self.save_ties_if_due(now);
        out
    }

    /// Which log is this process writing? Best of all, the process's own word: the record Claude
    /// Code keeps per process, or the id it hands to the commands it runs — final, even when
    /// that log has no prompt yet. Else a resumed session's id on the command line; else the log
    /// tied to it on an earlier scan (or launch). Only then a guess: a fresh one wrote its log
    /// after the process started, so a log that began earlier cannot be it — that rule keeps a
    /// session merely touched by an earlier resume from being pinned on an unrelated process in
    /// the folder. Returns the session's index and whether the process named it itself.
    #[allow(clippy::too_many_arguments)]
    fn session_of(
        &self,
        process: &WorktreeProcess,
        provider: Provider,
        known: Option<&str>,
        sessions: &[Session],
        claimed: &HashSet<String>,
        only_agent: bool,
        lone_crush: bool,
        standing: &mut HashMap<String, bool>,
    ) -> (Option<usize>, bool) {
        let named = |i: usize| sessions[i].provider == provider && !claimed.contains(&sessions[i].id());
        let tied_here = |i: usize| {
            self.ties
                .get(&sessions[i].id())
                .is_some_and(|tie| tie.pid == process.pid && (tie.process_start - process.started_at).abs() < 2.0)
        };
        // Open to a guess: not exited, and no tie, or tied to this very process, or tied to a
        // process that has died — and written again well after the death, so someone else has
        // it. A log whose writer signed off, or that another live process writes, or that fell
        // silent with its writer, is not: only its own name can give it away.
        let mut open = |i: usize| -> bool {
            if !named(i) || sessions[i].exited {
                return false;
            }
            let Some(tie) = self.ties.get(&sessions[i].id()) else { return true };
            if tied_here(i) {
                return true;
            }
            if stands(tie, standing) {
                return false;
            }
            sessions[i].last_activity > tie.last_seen_alive + if tie.exact { DEATH_SLACK } else { 0.0 }
        };
        let hottest = |candidates: Vec<usize>| {
            candidates.into_iter().reduce(|best, i| if sessions[i].last_activity > sessions[best].last_activity { i } else { best })
        };
        let indices = 0..sessions.len();
        let since_start = |i: usize| sessions[i].last_activity >= process.started_at;

        if let Some(known) = known {
            let index = indices.clone().find(|i| named(*i) && sessions[*i].session_id == known);
            return (index, index.is_some());
        }
        if let Some(index) = indices.clone().find(|i| named(*i) && process.arguments.iter().skip(1).any(|a| *a == sessions[*i].session_id))
        {
            return (Some(index), true);
        }
        if lone_crush {
            // One Crush in the folder, and it can change session under its own roof without a
            // word on any command line: the session written most recently since it started is
            // the one on its screen — ahead of the one it was tied to before it switched.
            if let Some(index) = hottest(indices.clone().filter(|i| open(*i) && since_start(*i)).collect()) {
                return (Some(index), false);
            }
        }
        if let Some(index) = indices.clone().find(|i| {
            named(*i) && tied_here(*i) && (self.ties.get(&sessions[*i].id()).is_some_and(|tie| tie.exact) || !sessions[*i].exited)
        }) {
            return (Some(index), false);
        }
        if only_agent {
            // The worktree's only live agent: only a live process writes a log, so the log
            // written most recently since it started is its — whether that log began after the
            // process (a fresh session) or before it (`claude --continue`).
            if let Some(index) = hottest(indices.clone().filter(|i| open(*i) && since_start(*i)).collect()) {
                return (Some(index), false);
            }
        }
        // Codex's app-server (the desktop app's engine) is a daemon that serves threads older
        // than itself, so for it any log written since it started will do.
        let daemon = process.arguments.iter().any(|a| a == "app-server");
        let slack = process.started_at - 5.0;
        let fresh: Vec<usize> = indices
            .clone()
            .filter(|i| {
                open(*i)
                    && (daemon || sessions[*i].started_at.unwrap_or(sessions[*i].last_activity) >= slack)
                    && sessions[*i].last_activity >= slack
            })
            .collect();
        // `claude --continue` names no session on its command line and keeps writing a log that
        // began before it started. When no fresh log fits, the newest one written since this
        // process started — and claimed by no newer process — is its.
        let index = hottest(fresh).or_else(|| hottest(indices.filter(|i| open(*i) && since_start(*i)).collect()));
        (index, false)
    }

    // MARK: Ties

    fn tie(&mut self, session_key: &str, process: &WorktreeProcess, exact: bool, now: f64) {
        self.ties_changed = true;
        if let Some(tie) = self.ties.get_mut(session_key) {
            if tie.pid == process.pid && (tie.process_start - process.started_at).abs() < 2.0 {
                tie.last_seen_alive = now;
                tie.exact = tie.exact || exact;
                return;
            }
        }
        self.ties.insert(session_key.to_string(), Tie { pid: process.pid, process_start: process.started_at, last_seen_alive: now, exact });
        self.ties_reshaped = true;
    }

    fn save_ties_if_due(&mut self, now: f64) {
        let Some(path) = &self.ties_path else { return };
        if !self.ties_changed || !(self.ties_reshaped || now - self.ties_saved_at > 5.0) {
            return;
        }
        let mut file = Map::new();
        for (key, tie) in &self.ties {
            file.insert(
                key.clone(),
                json!({ "pid": tie.pid, "processStart": tie.process_start - REFERENCE_DATE, "lastSeenAlive": tie.last_seen_alive - REFERENCE_DATE, "exact": tie.exact }),
            );
        }
        // Written beside and moved into place, so a reader never sees half a file.
        let beside = path.with_extension("json.tmp");
        if std::fs::write(&beside, Value::Object(file).to_string()).is_ok() {
            let _ = std::fs::rename(&beside, path);
        }
        self.ties_changed = false;
        self.ties_reshaped = false;
        self.ties_saved_at = now;
    }

    pub fn forget_tie(&mut self, provider: Provider, session_id: &str) {
        if self.ties.remove(&Session::key(provider, session_id)).is_some() {
            self.ties_changed = true;
            self.ties_reshaped = true;
        }
    }

    // MARK: Claude Code

    /// Where Claude Code keeps its projects: each of `CLAUDE_CONFIG_DIR`'s folders, then the home's.
    pub fn claude_roots(&self) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = Vec::new();
        if let Some(configured) = &self.claude_config {
            roots.extend(
                configured.split(',').filter(|part| !part.is_empty()).map(|part| Path::new(part.trim_matches(' ')).join("projects")),
            );
        }
        roots.push(self.home.join(".claude/projects"));
        roots
    }

    fn claude_sessions(&mut self, canonical_roots: &HashMap<String, String>) -> Vec<Session> {
        let mut out = Vec::new();
        for (canonical_root, original) in canonical_roots {
            // The folder is named after the path as the CLI saw it: the symlink-free one (with
            // or without `/private`), or the one the user typed. Look for each.
            let mut names = vec![claude_project_folder(canonical_root)];
            for other in [claude_project_folder(original), claude_project_folder(&crate::canonical_path(original))] {
                if !names.contains(&other) {
                    names.push(other);
                }
            }
            for base in self.claude_roots() {
                for name in &names {
                    let directory = base.join(name);
                    let Some(items) = listing(&directory) else { continue };
                    // A session with subagents has a folder of its own beside its log; the
                    // listing just made says which, so no session costs a look of its own.
                    let folders: HashSet<String> = items
                        .iter()
                        .filter(|item| item.is_dir())
                        .filter_map(|item| item.file_name())
                        .map(|n| n.to_string_lossy().into_owned())
                        .collect();
                    for file in items.iter().filter(|item| has_extension(item, "jsonl")) {
                        let Some((size, modified)) = size_and_date(file).filter(|(size, _)| *size > 200) else { continue };
                        let head = self.head(file, Provider::ClaudeCode, size);
                        // A session that never got a prompt (the CLI opened and closed) is noise.
                        if head.first_prompt.is_none() {
                            continue;
                        }
                        let tail = self.tail(file, Provider::ClaudeCode, size, modified);
                        let log = self.tally(file, Provider::ClaudeCode, size);
                        let id = stem(file);
                        let mut spend = logreader::spend_of(&log, Provider::ClaudeCode);
                        if folders.contains(&id) {
                            spend.subagents += self.subagent_spend(&directory.join(&id));
                        }
                        out.push(Session {
                            provider: Provider::ClaudeCode,
                            session_id: id,
                            cwd: canonical_root.clone(),
                            title: tail.title.clone().unwrap_or_else(|| transcript::title_from_prompt(head.first_prompt.as_deref())),
                            transcript: Some(file.clone()),
                            started_at: head.started_at,
                            last_activity: modified,
                            state: State::Ended,
                            host: None,
                            last_prompt: tail.last_prompt.clone().or(head.first_prompt),
                            model: log.model.clone().or(tail.model.clone()),
                            turns: tail.turns,
                            turn_in_progress: tail.turn_in_progress,
                            exited: tail.exited,
                            effort: log.effort.clone(),
                            compactions: log.compactions,
                            last_compaction: log.last_compaction,
                            last_compaction_record: log.last_compaction_record.clone(),
                            context: logreader::context_of(&log, Provider::ClaudeCode),
                            spend,
                        });
                    }
                }
            }
        }
        out
    }

    /// The session a Claude Code process says it is running, from the record the CLI keeps per
    /// process (`sessions/<pid>.json`): the process's own word, kept current across `/clear`
    /// and `/resume`. The record's start must match the process's, since pids come round again.
    fn recorded_session_id(&mut self, process: &WorktreeProcess) -> Option<String> {
        if self.records_this_scan.is_none() {
            let mut records = HashMap::new();
            for base in self.claude_roots() {
                let Some(directory) = base.parent().map(|parent| parent.join("sessions")) else { continue };
                for file in listing(&directory).unwrap_or_default() {
                    if !has_extension(&file, "json") || stem(&file).parse::<i32>().is_err() {
                        continue;
                    }
                    let Some(record) = std::fs::read(&file).ok().and_then(|data| serde_json::from_slice::<Value>(&data).ok()) else {
                        continue;
                    };
                    let pid = record.get("pid").and_then(Value::as_i64);
                    let id = record.get("sessionId").and_then(Value::as_str).map(str::trim).filter(|id| !id.is_empty());
                    let started = record.get("startedAt").and_then(Value::as_f64);
                    if let (Some(pid), Some(id), Some(started)) = (pid, id, started) {
                        records.insert(pid as i32, (id.to_string(), started / 1000.0));
                    }
                }
            }
            self.records_this_scan = Some(records);
        }
        let (id, started) = self.records_this_scan.as_ref()?.get(&process.pid)?;
        ((started - process.started_at).abs() < 120.0).then(|| id.clone())
    }

    /// The session id a Claude Code process has told the commands under it, learned once and
    /// kept. The process table is read once per scan, and only when some agent needs it.
    fn announced_session_id(&mut self, process: &WorktreeProcess) -> Option<String> {
        let key = format!("{}-{}", process.pid, process.started_at as i64);
        if let Some(known) = self.announced.get(&key) {
            return Some(known.clone());
        }
        let id = self.announcements_this_scan.get_or_insert_with(process::announced_claude_sessions).get(&process.pid)?.clone();
        if self.announced.len() >= 200 {
            self.announced.clear();
        }
        self.announced.insert(key, id.clone());
        Some(id)
    }

    // MARK: Codex

    pub fn codex_directory(&self) -> PathBuf {
        self.codex_home.as_ref().map(PathBuf::from).unwrap_or_else(|| self.home.join(".codex"))
    }

    fn codex_sessions(&mut self, canonical_roots: &HashMap<String, String>) -> Vec<Session> {
        self.read_codex_titles_if_stale();
        let mut out = Vec::new();
        for file in self.codex_rollout_files() {
            let path = text(&file);
            // The folder a rollout belongs to is in its first line, read once per file; only
            // files in a worktree of interest are looked at any further.
            if self.codex_meta.get(&path).is_some_and(|cached| match_root(&cached.cwd, canonical_roots).is_none()) {
                continue;
            }
            let Some((size, modified)) = size_and_date(&file).filter(|(size, _)| *size > 200) else { continue };
            let Some(meta) = self.codex_meta_of(&file, size) else { continue };
            let Some(canonical_root) = match_root(&meta.cwd, canonical_roots) else { continue };
            let head = self.head(&file, Provider::Codex, size);
            if head.first_prompt.is_none() {
                continue;
            }
            let tail = self.tail(&file, Provider::Codex, size, modified);
            let log = self.tally(&file, Provider::Codex, size);
            out.push(Session {
                provider: Provider::Codex,
                title: self
                    .codex_titles
                    .get(&meta.id)
                    .cloned()
                    .or(tail.title.clone())
                    .unwrap_or_else(|| transcript::title_from_prompt(head.first_prompt.as_deref())),
                session_id: meta.id,
                cwd: canonical_root,
                transcript: Some(file),
                started_at: meta.started.or(head.started_at),
                last_activity: modified,
                state: State::Ended,
                host: None,
                last_prompt: tail.last_prompt.clone().or(head.first_prompt),
                model: log.model.clone().or(tail.model.clone()),
                turns: tail.turns,
                turn_in_progress: tail.turn_in_progress,
                exited: false,
                effort: log.effort.clone(),
                compactions: log.compactions,
                last_compaction: log.last_compaction,
                last_compaction_record: None,
                context: logreader::context_of(&log, Provider::Codex),
                spend: logreader::spend_of(&log, Provider::Codex),
            });
        }
        out
    }

    /// Every rollout file: `sessions/<year>/<month>/<day>/*.jsonl`. A day's listing is kept
    /// until the folder's modification date moves (a new session), so a scan does not list
    /// hundreds of folders every two seconds.
    pub fn codex_rollout_files(&mut self) -> Vec<PathBuf> {
        let subdirectories = |directory: &Path| -> Vec<PathBuf> {
            listing(directory).unwrap_or_default().into_iter().filter(|path| path.is_dir()).collect()
        };
        let mut files = Vec::new();
        let mut seen = HashSet::new();
        for year in subdirectories(&self.codex_directory().join("sessions")) {
            for month in subdirectories(&year) {
                for day in subdirectories(&month) {
                    let key = text(&day);
                    seen.insert(key.clone());
                    let modified = directory_modified(&day).unwrap_or(f64::MIN);
                    if let Some((_, cached)) = self.codex_day_listings.get(&key).filter(|(at, _)| *at == modified) {
                        files.extend(cached.iter().cloned());
                        continue;
                    }
                    let listed: Vec<PathBuf> =
                        listing(&day).unwrap_or_default().into_iter().filter(|path| has_extension(path, "jsonl")).collect();
                    files.extend(listed.iter().cloned());
                    self.codex_day_listings.insert(key, (modified, listed));
                }
            }
        }
        self.codex_day_listings.retain(|day, _| seen.contains(day));
        files
    }

    fn codex_meta_of(&mut self, file: &Path, size: u64) -> Option<CodexMeta> {
        let path = text(file);
        if let Some(cached) = self.codex_meta.get(&path) {
            return Some(cached.clone());
        }
        if self.cwdless.get(&path) == Some(&size) {
            return None;
        }
        let head = transcript::head(Provider::Codex, file, 64 * 1024);
        let Some(cwd) = head.cwd else {
            self.cwdless.insert(path, size);
            return None;
        };
        // `rollout-<timestamp>-<uuid>.jsonl`: the id is the last 36 characters of the stem.
        let stem: Vec<char> = stem(file).chars().collect();
        let id: String = stem[stem.len().saturating_sub(36)..].iter().collect();
        let meta = CodexMeta { id, cwd, started: head.started_at };
        self.codex_meta.insert(path, meta.clone());
        Some(meta)
    }

    /// The names Codex gave its threads (`session_index.jsonl`), read at most every ten seconds.
    fn read_codex_titles_if_stale(&mut self) {
        if self.codex_titles_read.is_some_and(|read| read.elapsed().as_secs_f64() < 10.0) {
            return;
        }
        self.codex_titles_read = Some(Instant::now());
        let Ok(data) = std::fs::read(self.codex_directory().join("session_index.jsonl")) else { return };
        let mut titles = HashMap::new();
        for line in data.split(|byte| *byte == b'\n').filter(|line| line.len() > 1) {
            if crate::jsonbytes::search(line, b"thread_name").is_none() {
                continue;
            }
            let Ok(record) = serde_json::from_slice::<Value>(line) else { continue };
            let name = record.get("thread_name").and_then(Value::as_str).map(str::trim).filter(|name| !name.is_empty());
            if let (Some(id), Some(name)) = (record.get("id").and_then(Value::as_str), name) {
                titles.insert(id.to_string(), name.to_string());
            }
        }
        if !titles.is_empty() {
            self.codex_titles = titles;
        }
    }

    // MARK: Droid

    fn droid_sessions(&mut self, canonical_roots: &HashMap<String, String>) -> Vec<Session> {
        let root = self.home.join(".factory/sessions");
        let Some(index) =
            std::fs::read(self.home.join(".factory/sessions-index.json")).ok().and_then(|data| serde_json::from_slice::<Value>(&data).ok())
        else {
            return Vec::new();
        };
        let Some(entries) = index.get("entries").and_then(Value::as_array) else { return Vec::new() };
        let mut out = Vec::new();
        for entry in entries {
            let (Some(id), Some(cwd)) = (entry.get("sessionId").and_then(Value::as_str), entry.get("cwd").and_then(Value::as_str)) else {
                continue;
            };
            let Some(canonical_root) = match_root(cwd, canonical_roots) else { continue };
            let file = root.join(cwd.replace('/', "-")).join(format!("{id}.jsonl"));
            let Some((size, modified)) = size_and_date(&file).filter(|(size, _)| *size > 200) else { continue };
            let head = self.head(&file, Provider::Droid, size);
            let tail = self.tail(&file, Provider::Droid, size, modified);
            let title =
                entry.get("title").and_then(Value::as_str).map(str::trim).filter(|title| !title.is_empty() && *title != "New Session");
            out.push(Session {
                provider: Provider::Droid,
                session_id: id.to_string(),
                cwd: canonical_root,
                title: title
                    .map(str::to_string)
                    .or(tail.title.clone())
                    .unwrap_or_else(|| transcript::title_from_prompt(head.first_prompt.as_deref())),
                transcript: Some(file),
                started_at: head.started_at,
                last_activity: modified,
                state: State::Ended,
                host: None,
                last_prompt: tail.last_prompt.clone().or(head.first_prompt),
                model: tail.model.clone(),
                turns: tail.turns,
                turn_in_progress: tail.turn_in_progress,
                exited: false,
                effort: None,
                compactions: 0,
                last_compaction: None,
                last_compaction_record: None,
                context: None,
                spend: SessionSpend::default(),
            });
        }
        out
    }

    // MARK: Crush

    /// Crush keeps one SQLite database per project and no logs. Each is read when its stamp
    /// moves — the file or its write-ahead log — which is every prompt and every reply while a
    /// turn runs, and never while nothing does.
    fn crush_sessions(&mut self, canonical_roots: &HashMap<String, String>) -> Vec<Session> {
        let registry_stamp = crush::FileStamp::of(&self.crush_global.join("projects.json"));
        if registry_stamp != self.crush_registry.0 {
            self.crush_registry = (registry_stamp, crush::registered_projects(&self.crush_global));
        }
        // Each database once, with the worktree it belongs to: the registry's own entries (a
        // project may keep its data elsewhere, or have been started in a subfolder), then each
        // root's `.crush`. Keyed by the data folder's canonical path, so a registry entry
        // written through a symlink and the root's own `.crush` are one database.
        let key = |database: &Path| format!("{}/{}", canonical(&database.parent().map(text).unwrap_or_default()), crush::FILE_NAME);
        let mut databases: HashMap<String, (String, PathBuf)> = HashMap::new();
        for project in &self.crush_registry.1 {
            if let Some(root) = match_root(&project.path, canonical_roots) {
                databases.insert(key(&project.database()), (root, project.database()));
            }
        }
        for canonical_root in canonical_roots.keys() {
            let database = Path::new(canonical_root).join(crush::DATA_FOLDER_NAME).join(crush::FILE_NAME);
            databases.entry(key(&database)).or_insert((canonical_root.clone(), database));
        }

        let mut out = Vec::new();
        for (path, (root, database)) in &databases {
            let Some(stamp) = crush::stamp(database) else {
                self.crush_reads.remove(path);
                continue;
            };
            if !self.crush_reads.get(path).is_some_and(|(read_at, _)| *read_at == stamp) {
                // Busy for a moment: what it held at the last read stands until the next scan.
                if let Some(read) = crush::facts(database) {
                    self.crush_reads.insert(path.clone(), (stamp, read));
                }
            }
            let facts = self.crush_reads.get(path).map(|(_, facts)| facts.clone()).unwrap_or_default();
            for fact in &facts {
                out.push(self.crush_session(fact, path, root));
            }
        }
        // A database no root asks for any more is forgotten.
        self.crush_reads.retain(|path, _| databases.contains_key(path));
        out
    }

    fn crush_session(&mut self, fact: &crush::SessionFacts, database: &str, root: &str) -> Session {
        let session = &fact.session;
        // The latest call's prompt and reply, as Crush's own header adds them up against the
        // window; nothing until the first reply has been counted.
        let context = (session.prompt_tokens + session.completion_tokens > 0).then(|| {
            let catalog = self.crush_catalog.get_or_insert_with(|| crush::Catalog::new(self.crush_global.clone()));
            SessionContext {
                usage: ContextUsage {
                    used: session.prompt_tokens + session.completion_tokens,
                    input: session.prompt_tokens,
                    cached: 0,
                    cache_creation: 0,
                    output: session.completion_tokens,
                    thinking: 0,
                    at: Some(session.updated_at),
                },
                window: catalog.context_window(fact.provider.as_deref(), fact.model.as_deref()),
                window_reported: true,
                totals: None,
            }
        });
        // Crush records what a session cost and how many calls it made, never the tokens.
        let share = |requests: i64, cost_usd: f64| SpendShare { requests, cost_usd, tokens_unrecorded: true, ..SpendShare::default() };
        let spend = SessionSpend {
            own: share(fact.replies, (session.cost - fact.subagent_cost).max(0.0)),
            subagents: if fact.subagent_sessions > 0 { share(fact.subagent_replies, fact.subagent_cost) } else { SpendShare::default() },
            carried: SpendShare::default(),
        };
        Session {
            provider: Provider::Crush,
            session_id: session.id.clone(),
            cwd: root.to_string(),
            title: crush::title(&session.title).unwrap_or_else(|| transcript::title_from_prompt(fact.first_prompt.as_deref())),
            // Rows of the project's database, not a file of its own: the database is the address.
            transcript: Some(PathBuf::from(database)),
            started_at: Some(session.created_at),
            last_activity: fact.last_activity,
            state: State::Ended,
            host: None,
            last_prompt: fact.last_prompt.clone().or(fact.first_prompt.clone()),
            model: fact.model.clone(),
            turns: fact.turns,
            turn_in_progress: fact.turn_in_progress,
            exited: false,
            effort: None,
            compactions: fact.compactions,
            last_compaction: fact.last_compaction,
            last_compaction_record: None,
            context,
            spend,
        }
    }

    /// Crush's database changed by this app's own hand (a session deleted through `crush`): its
    /// cached read is dropped so the next scan reads it again whatever its stamp says.
    pub fn forget_crush_database(&mut self, database: &Path) {
        self.crush_reads.remove(&format!("{}/{}", canonical(&database.parent().map(text).unwrap_or_default()), crush::FILE_NAME));
    }

    // MARK: Cached reads

    /// A log's head, read once: where it ran, when it began, the first thing asked.
    pub fn head(&mut self, file: &Path, provider: Provider, size: u64) -> Head {
        let path = text(file);
        if let Some(cached) = self.heads.get(&path) {
            return cached.clone();
        }
        if self.promptless.get(&path) == Some(&size) {
            return Head::default();
        }
        let head = transcript::head(provider, file, transcript::HEAD_BYTES);
        // A log that has no prompt yet may get one, so its "none" is kept only until it grows.
        if head.first_prompt.is_some() {
            self.heads.insert(path, head.clone());
        } else {
            self.promptless.insert(path, size);
        }
        head
    }

    /// A log's tail, re-read only when its size or date has moved. One entry per file.
    fn tail(&mut self, file: &Path, provider: Provider, size: u64, modified: f64) -> TailFacts {
        let path = text(file);
        if let Some(cached) = self.tails.get(&path).filter(|cached| cached.size == size && cached.modified == modified) {
            return cached.clone();
        }
        let read = transcript::tail(provider, file, transcript::TAIL_BYTES);
        let facts = TailFacts {
            size,
            modified,
            title: read.title,
            last_prompt: read.last_prompt,
            model: read.model,
            turn_in_progress: read.turn_in_progress,
            turns: read.turns,
            exited: read.exited,
        };
        self.tails.insert(path, facts.clone());
        facts
    }

    /// The log's tally, brought up to date from what was appended.
    ///
    /// A log already tallied costs one `stat` when unchanged and a read of the new bytes when
    /// not. A log never seen before is read from its start — at once when it is small, and on a
    /// thread of its own when it is not, since a first sight of a long history is tens of
    /// megabytes to walk and the scan must not wait on it. Until that read lands the session
    /// simply has no figures yet, and the next scan finds them in the cache.
    fn tally(&mut self, file: &Path, provider: Provider, size: u64) -> Tally {
        let path = text(file);
        if let Some(previous) = self.tallies.get(&path) {
            let tally = logreader::tally(file, provider, Some(previous));
            self.tallies.insert(path, tally.clone());
            return tally;
        }
        if size <= INLINE_TALLY_LIMIT {
            let tally = logreader::tally(file, provider, None);
            self.tallies.insert(path, tally.clone());
            return tally;
        }
        if self.tallying.insert(path.clone()) {
            let (finished, file) = (Arc::clone(&self.finished), file.to_path_buf());
            std::thread::spawn(move || {
                let tally = logreader::tally(&file, provider, None);
                if let Ok(mut finished) = finished.lock() {
                    finished.push((path, tally));
                }
            });
        }
        Tally::default()
    }

    /// Takes in the first-sight reads that finished since the last scan.
    fn collect_finished_tallies(&mut self) {
        let done: Vec<(String, Tally)> = self.finished.lock().map(|mut finished| finished.drain(..).collect()).unwrap_or_default();
        for (path, tally) in done {
            // A log forgotten while it was being read stays forgotten.
            if self.tallying.remove(&path) {
                self.tallies.entry(path).or_insert(tally);
            }
        }
    }

    /// Whether a log's first read is still under way, so a caller can tell "nothing spent" from
    /// "not counted yet".
    pub fn is_tallying(&mut self, path: &str) -> bool {
        self.collect_finished_tallies();
        self.tallying.contains(path)
    }

    /// What a session's subagents spent: the sum over the logs in `<session>/subagents`.
    fn subagent_spend(&mut self, session: &Path) -> SpendShare {
        let folder = session.join("subagents");
        let Some(modified) = directory_modified(&folder) else { return SpendShare::default() };
        let key = text(&folder);
        let files = match self.subagent_listings.get(&key).filter(|(at, _)| *at == modified) {
            Some((_, cached)) => cached.clone(),
            None => {
                let listed: Vec<PathBuf> =
                    listing(&folder).unwrap_or_default().into_iter().filter(|path| has_extension(path, "jsonl")).collect();
                self.subagent_listings.insert(key, (modified, listed.clone()));
                listed
            }
        };
        let mut share = SpendShare::default();
        for file in files {
            let Some((size, _)) = size_and_date(&file).filter(|(size, _)| *size > 200) else { continue };
            let spend = logreader::spend_of(&self.tally(&file, Provider::ClaudeCode, size), Provider::ClaudeCode);
            // A subagent's own records are its side chain; a subagent that ran a subagent of its
            // own put those in a log of its own too. Both are this session's subagents.
            share += spend.own + spend.subagents;
        }
        share
    }

    // MARK: Forgetting a log that has gone

    /// Drops every cached read of a deleted log, so the next scan neither lists a session whose
    /// log has gone nor keeps anything of it.
    pub fn forget_file(&mut self, path: &str) {
        self.heads.remove(path);
        self.promptless.remove(path);
        self.cwdless.remove(path);
        self.codex_meta.remove(path);
        self.tallies.remove(path);
        self.tallying.remove(path);
        self.tails.remove(path);
        // A Claude Code session's subagent logs live in a folder named after it, and go with it.
        // The trailing separator is what keeps `<id>` from matching `<id>-2`.
        let session = format!("{}/", Path::new(path).with_extension("").to_string_lossy());
        self.subagent_listings.retain(|folder, _| !folder.starts_with(&session));
        self.tallies.retain(|log, _| !log.starts_with(&session));
        self.tallying.retain(|log| !log.starts_with(&session));
    }

    /// A day folder's listing is kept until the folder's date moves; a deleted rollout must not
    /// wait for that.
    pub fn forget_day_listing(&mut self, file: &Path) {
        if let Some(day) = file.parent() {
            self.codex_day_listings.remove(&text(day));
        }
    }
}

fn load_ties(path: Option<&Path>) -> HashMap<String, Tie> {
    let Some(decoded) = path.and_then(|path| std::fs::read(path).ok()).and_then(|data| serde_json::from_slice::<Value>(&data).ok()) else {
        return HashMap::new();
    };
    let Some(file) = decoded.as_object() else { return HashMap::new() };
    let cutoff = now_seconds() - 30.0 * 86_400.0;
    let mut ties = HashMap::new();
    for (key, value) in file {
        let number = |name: &str| value.get(name).and_then(Value::as_f64);
        let (Some(pid), Some(start), Some(seen), Some(exact)) =
            (number("pid"), number("processStart"), number("lastSeenAlive"), value.get("exact").and_then(Value::as_bool))
        else {
            continue;
        };
        let tie = Tie { pid: pid as i32, process_start: start + REFERENCE_DATE, last_seen_alive: seen + REFERENCE_DATE, exact };
        if tie.last_seen_alive > cutoff {
            ties.insert(key.clone(), tie);
        }
    }
    ties
}

/// Whether the process a tie names is still the one running under that pid.
fn stands(tie: &Tie, cache: &mut HashMap<String, bool>) -> bool {
    let key = format!("{}-{}", tie.pid, tie.process_start as i64);
    *cache.entry(key).or_insert_with(|| process::started_at(tie.pid).is_some_and(|start| (start - tie.process_start).abs() < 2.0))
}

/// A process under a hosted terminal's shell is hosted; anything else is elsewhere.
fn host_for(process: &WorktreeProcess, processes: &[WorktreeProcess], hosted: &[HostedProcess]) -> Host {
    let mut pid = process.pid;
    for _ in 0..8 {
        if let Some(terminal) = hosted.iter().find(|h| h.pid == pid) {
            return Host::Baboon { terminal_id: terminal.terminal_id.clone(), pid: process.pid };
        }
        let parent = processes
            .iter()
            .find(|p| p.pid == pid)
            .map(|p| p.parent_pid)
            .or_else(|| process::bsd_info(pid).map(|info| info.pbi_ppid as i32));
        match parent {
            Some(parent) if parent > 0 && parent != pid => pid = parent,
            _ => break,
        }
    }
    Host::External { pid: process.pid }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_successor_is_the_same_process_under_another_id() {
        let hosted = |provider, id: &str, terminal: &str, pid| {
            let mut session = Session::bare(provider, id, "/w");
            session.host = Some(Host::Baboon { terminal_id: terminal.to_string(), pid });
            session
        };
        let placeholder = hosted(Provider::Codex, "pid-4242", "T1", 4242);
        let real = hosted(Provider::Codex, "019a-thread", "T1", 4242);
        let other = hosted(Provider::Codex, "other", "T2", 4343);
        let claude = hosted(Provider::ClaudeCode, "c1", "T1", 4242);
        assert_eq!(placeholder.successor([&other, &claude, &real]).map(Session::id), Some(real.id()));
        assert!(placeholder.successor([&other, &claude]).is_none(), "another pid, or another provider, is another session");
        assert!(placeholder.successor([&placeholder]).is_none(), "itself is no successor");
        assert!(Session::bare(Provider::Codex, "ended", "/w").successor([&real]).is_none(), "a session with no process has no successor");
        // Between two scans: only what is listed no more follows anything.
        let before = HashMap::from([("/w".to_string(), vec![placeholder.clone(), claude.clone()])]);
        let after = HashMap::from([("/w".to_string(), vec![real.clone(), claude.clone()])]);
        assert_eq!(followed(&before, &after), vec![(placeholder.id(), real.id())]);
        assert!(followed(&after, &after).is_empty());
        assert!(followed(&before, &HashMap::new()).is_empty(), "a process that is gone was followed by nobody");
    }
    use std::time::{Duration, SystemTime};

    /// A throwaway home with a worktree in it, removed when dropped.
    struct World {
        home: PathBuf,
        root: String,
    }

    impl World {
        fn new(name: &str) -> World {
            let home = std::env::temp_dir().join(format!("baboon-sessions-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&home);
            std::fs::create_dir_all(home.join("work/tree")).unwrap();
            let root = canonical(&text(&home.join("work/tree")));
            World { home, root }
        }

        fn scanner(&self) -> Scanner {
            let mut scanner = Scanner::new(self.home.clone(), Some(self.home.join("ties.json")));
            scanner.claude_config = None;
            scanner.codex_home = None;
            scanner.crush_global = self.home.join(".local/share/crush");
            scanner
        }

        fn claude_folder(&self) -> PathBuf {
            let folder = self.home.join(".claude/projects").join(claude_project_folder(&self.root));
            std::fs::create_dir_all(&folder).unwrap();
            folder
        }

        /// A Claude Code log with one finished turn, last written `age` seconds ago.
        fn claude_log(&self, id: &str, prompt: &str, age: u64, extra: &[&str]) -> PathBuf {
            let file = self.claude_folder().join(format!("{id}.jsonl"));
            let mut lines = vec![
                format!(r#"{{"type":"user","cwd":"{}","timestamp":"2026-09-28T02:41:52Z","message":{{"content":"{prompt}"}}}}"#, self.root),
                format!(
                    r#"{{"type":"assistant","timestamp":"2099-01-01T00:00:00.000Z","requestId":"req_{id}","effort":"high","message":{{"model":"claude-opus-5","stop_reason":"end_turn","content":[{{"type":"text","text":"Done, and a little padding so the log is past the size a real one always is."}}],"usage":{{"input_tokens":10,"cache_creation_input_tokens":0,"cache_read_input_tokens":1000,"output_tokens":50}}}}}}"#
                ),
            ];
            lines.extend(extra.iter().map(|line| line.to_string()));
            std::fs::write(&file, lines.join("\n") + "\n").unwrap();
            touch(&file, age);
            file
        }

        fn scan(&self, scanner: &mut Scanner, processes: Vec<WorktreeProcess>) -> Vec<Session> {
            let mut activity = HashMap::new();
            activity.insert(self.root.clone(), WorktreeActivity { processes, servers: Vec::new() });
            scanner.scan(std::slice::from_ref(&self.root), &activity, &[], &Provider::ALL).remove(&self.root).unwrap_or_default()
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.home);
        }
    }

    fn touch(file: &Path, age: u64) {
        let at = SystemTime::now() - Duration::from_secs(age);
        std::fs::File::options().write(true).open(file).unwrap().set_modified(at).unwrap();
    }

    /// An agent process as the process scan would report it. The pid is this test's own, so a
    /// tie to it "stands" for as long as the test runs.
    fn agent(command: &str, arguments: &[&str], age: f64) -> WorktreeProcess {
        let pid = std::process::id() as i32;
        WorktreeProcess {
            pid,
            parent_pid: 1,
            name: command.into(),
            executable: format!("/usr/local/bin/{command}"),
            arguments: std::iter::once(command).chain(arguments.iter().copied()).map(str::to_string).collect(),
            cwd: String::new(),
            started_at: now_seconds() - age,
            listening_ports: Vec::new(),
        }
    }

    #[test]
    fn a_claude_session_is_found_with_its_figures_and_its_subagents() {
        let world = World::new("claude");
        let id = "0a0a0a0a-0000-4000-8000-000000000001";
        world.claude_log(id, "fix the build", 600, &[r#"{"type":"ai-title","aiTitle":"Fix the build"}"#]);
        // A log with no prompt is noise; a tiny file is nothing.
        std::fs::write(world.claude_folder().join("empty.jsonl"), format!("{}\n", r#"{"type":"mode","pad":"x"}"#.repeat(12))).unwrap();
        std::fs::write(world.claude_folder().join("tiny.jsonl"), "{}\n").unwrap();
        let subagents = world.claude_folder().join(id).join("subagents");
        std::fs::create_dir_all(&subagents).unwrap();
        std::fs::write(
            subagents.join("agent-1.jsonl"),
            format!(
                "{}\n",
                r#"{"type":"assistant","isSidechain":true,"timestamp":"2099-01-01T00:00:00.000Z","requestId":"sub_1","message":{"model":"claude-haiku-4-5","content":[{"type":"text","text":"a subagent's reply, padded out past the two hundred bytes a real log always has"}],"usage":{"input_tokens":7,"cache_creation_input_tokens":0,"cache_read_input_tokens":70,"output_tokens":3}}}"#
            ),
        )
        .unwrap();

        let mut scanner = world.scanner();
        let sessions = world.scan(&mut scanner, Vec::new());
        assert_eq!(sessions.len(), 1);
        let session = &sessions[0];
        assert_eq!((session.session_id.as_str(), session.title.as_str(), session.state), (id, "Fix the build", State::Ended));
        assert_eq!(session.cwd, world.root);
        assert_eq!((session.turns, session.turn_in_progress, session.exited), (1, false, false));
        assert_eq!((session.model.as_deref(), session.effort.as_deref()), (Some("claude-opus-5"), Some("high")));
        assert_eq!(session.last_prompt.as_deref(), Some("fix the build"));
        assert_eq!(session.started_at, Some(1_790_563_312.0));
        assert_eq!(session.spend.own.tokens.total(), 1_060);
        assert_eq!(session.spend.subagents.tokens.total(), 80);
        assert_eq!(session.context.unwrap().usage.used, 1_010);
        assert_eq!(session.resume_command(), format!("claude --resume {id}"));
        // Unchanged, a second scan says the same.
        assert_eq!(world.scan(&mut scanner, Vec::new()), sessions);
    }

    #[test]
    fn the_only_agent_in_a_folder_writes_the_log_written_since_it_started() {
        let world = World::new("only");
        world.claude_log("old", "an old session", 3_600, &[]);
        world.claude_log("current", "the current one", 5, &[r#"{"type":"user","message":{"content":"and another thing"}}"#]);
        let mut scanner = world.scanner();
        let sessions = world.scan(&mut scanner, vec![agent("claude", &[], 600.0)]);
        assert_eq!(
            sessions.iter().map(|s| (s.session_id.as_str(), s.state)).collect::<Vec<_>>(),
            [("current", State::Working), ("old", State::Ended)]
        );
        assert_eq!(sessions[0].host, Some(Host::External { pid: std::process::id() as i32 }));
        // The tie is remembered, inferred rather than named, and written down.
        let tie = scanner.tie_for("claudeCode:current").unwrap();
        assert!(!tie.exact);
        assert_eq!(load_ties(Some(&world.home.join("ties.json"))).len(), 1);

        // The agent has gone: the session is a past one again.
        let sessions = world.scan(&mut scanner, Vec::new());
        assert!(sessions.iter().all(|s| s.state == State::Ended && s.host.is_none()));
    }

    #[test]
    fn a_session_named_on_the_command_line_is_that_process_and_a_new_agent_gets_a_placeholder() {
        let world = World::new("named");
        let id = "0b0b0b0b-0000-4000-8000-000000000002";
        // Written long before the process started: only its name can give it away.
        world.claude_log(id, "resumed by name", 7_200, &[]);
        let mut scanner = world.scanner();
        let sessions = world.scan(&mut scanner, vec![agent("claude", &["--resume", id], 60.0)]);
        assert_eq!((sessions[0].session_id.as_str(), sessions[0].state), (id, State::Waiting));
        assert!(scanner.tie_for(&format!("claudeCode:{id}")).unwrap().exact);

        // Started with an id whose log does not exist yet: listed under that id from the start.
        let fresh = "0c0c0c0c-0000-4000-8000-00000000000C";
        let mut scanner = world.scanner();
        let sessions = world.scan(&mut scanner, vec![agent("claude", &["--session-id", fresh], 60.0)]);
        assert_eq!(sessions[0].session_id, fresh.to_lowercase());
        assert_eq!(sessions[0].title, "Claude Code session · nothing asked yet");
        assert_eq!(sessions[1].state, State::Ended, "the named log is not handed to a process that names another");

        // An agent nothing is known about, in its first seconds, is not listed; after five it is.
        let mut scanner = world.scanner();
        std::fs::remove_dir_all(world.home.join(".claude")).unwrap();
        assert!(world.scan(&mut scanner, vec![agent("codex", &[], 1.0)]).is_empty());
        let sessions = world.scan(&mut scanner, vec![agent("codex", &[], 30.0)]);
        assert_eq!(sessions[0].title, format!("Codex session (pid {})", std::process::id()));
        assert_eq!(sessions[0].session_id, format!("pid-{}", std::process::id()));
    }

    #[test]
    fn a_log_that_signed_off_or_belongs_to_a_dead_writer_is_not_pinned_on_a_new_agent() {
        let world = World::new("exited");
        world.claude_log("signed-off", "finished and quit", 5, &[r#"{"type":"cost-state"}"#]);
        let mut scanner = world.scanner();
        let sessions = world.scan(&mut scanner, vec![agent("claude", &[], 600.0)]);
        assert_eq!(sessions.len(), 2);
        assert!(sessions[0].session_id.starts_with("pid-"));
        assert_eq!((sessions[1].session_id.as_str(), sessions[1].state), ("signed-off", State::Ended));

        // A log tied by name to a process that has died, and silent since: a new agent in the
        // folder is not it, even though the log is the newest thing there.
        let world = World::new("dead");
        let file = world.claude_log("theirs", "an agent that died", 30, &[]);
        let dead = Tie { pid: 1, process_start: 12.0, last_seen_alive: now_seconds() - 20.0, exact: true };
        let mut scanner = world.scanner();
        scanner.ties.insert("claudeCode:theirs".into(), dead);
        let sessions = world.scan(&mut scanner, vec![agent("claude", &[], 10.0)]);
        assert_eq!(sessions.iter().find(|s| s.session_id == "theirs").unwrap().state, State::Ended);
        // Written again well after the death, someone else has it: `claude --continue`.
        scanner.ties.insert("claudeCode:theirs".into(), Tie { last_seen_alive: now_seconds() - 600.0, ..dead });
        touch(&file, 0);
        let sessions = world.scan(&mut scanner, vec![agent("claude", &[], 10.0)]);
        assert_eq!(sessions.iter().find(|s| s.session_id == "theirs").unwrap().state, State::Waiting);
    }

    #[test]
    fn codex_and_droid_sessions_are_found_by_the_folder_their_logs_name() {
        let world = World::new("others");
        let id = "0d0d0d0d-0000-4000-8000-000000000004";
        let day = world.home.join(".codex/sessions/2026/09/28");
        std::fs::create_dir_all(&day).unwrap();
        let rollout = |cwd: &str, id: &str| {
            format!(
                "{}\n{}\n{}\n{}\n",
                json!({ "type": "session_meta", "payload": { "cwd": cwd, "timestamp": "2026-09-28T02:41:52Z", "id": id } }),
                r#"{"type":"turn_context","payload":{"model":"gpt-5.5","effort":"high"}}"#,
                r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"add a flag to the command line"}]}}"#,
                r#"{"type":"event_msg","payload":{"type":"task_started"}}"#
            )
        };
        // In a subfolder of the worktree: it belongs to the worktree.
        std::fs::write(day.join(format!("rollout-2026-09-28T02-41-52-{id}.jsonl")), rollout(&format!("{}/packages/api", world.root), id))
            .unwrap();
        std::fs::create_dir_all(world.home.join("elsewhere")).unwrap();
        std::fs::write(
            day.join("rollout-2026-09-28T03-00-00-0e0e0e0e-0000-4000-8000-000000000005.jsonl"),
            rollout(&text(&world.home.join("elsewhere")), "x"),
        )
        .unwrap();
        std::fs::write(world.home.join(".codex/session_index.jsonl"), format!("{{\"id\":\"{id}\",\"thread_name\":\"Add a flag\"}}\n"))
            .unwrap();

        let droid = "0f0f0f0f-0000-4000-8000-000000000006";
        let folder = world.home.join(".factory/sessions").join(world.root.replace('/', "-"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join(format!("{droid}.jsonl")),
            format!(
                "{}\n{}\n{}\n",
                json!({ "type": "session_start", "title": "New Session", "cwd": world.root }),
                r#"{"type":"message","timestamp":"2026-09-28T02:41:52Z","model":"claude-opus-5","message":{"role":"user","content":[{"type":"text","text":"tidy the readme, please, and keep it short"}]}}"#,
                r#"{"type":"agent_turn_outcome"}"#
            ),
        )
        .unwrap();
        std::fs::write(
            world.home.join(".factory/sessions-index.json"),
            json!({ "entries": [{ "sessionId": droid, "cwd": world.root, "title": "New Session" }, { "sessionId": "gone", "cwd": world.root }] }).to_string(),
        )
        .unwrap();

        let mut scanner = world.scanner();
        let mut sessions = world.scan(&mut scanner, Vec::new());
        sessions.sort_by_key(|s| s.provider.order());
        assert_eq!(sessions.len(), 2);
        let codex = &sessions[0];
        assert_eq!((codex.provider, codex.session_id.as_str(), codex.title.as_str()), (Provider::Codex, id, "Add a flag"));
        assert_eq!(
            (codex.cwd.as_str(), codex.turn_in_progress, codex.model.as_deref(), codex.effort.as_deref()),
            (world.root.as_str(), true, Some("gpt-5.5"), Some("high"))
        );
        assert_eq!(codex.resume_command(), format!("codex resume {id}"));
        let droid_session = &sessions[1];
        assert_eq!((droid_session.provider, droid_session.session_id.as_str()), (Provider::Droid, droid));
        assert_eq!(droid_session.title, "tidy the readme, please, and keep it short");
        assert_eq!((droid_session.turns, droid_session.turn_in_progress), (1, false));

        // Asked for one provider only, the others are not read.
        let only = scanner.scan(std::slice::from_ref(&world.root), &HashMap::new(), &[], &[Provider::Droid]);
        assert_eq!(only[&world.root].len(), 1);
    }

    #[test]
    fn a_codex_session_follows_a_log_that_grows_between_scans() {
        let world = World::new("codex-grows");
        let id = "01a088ae-3124-7b62-ada2-1b8ea61aa40d";
        let day = world.home.join(".codex/sessions/2026/09/09");
        std::fs::create_dir_all(&day).unwrap();
        let file = day.join(format!("rollout-2026-09-09T20-18-32-{id}.jsonl"));
        let opening = [
            json!({ "timestamp": "2026-09-10T00:18:32.000Z", "type": "session_meta", "payload": { "id": id, "cwd": world.root, "timestamp": "2026-09-10T00:18:32.000Z" } }).to_string(),
            r#"{"timestamp":"2026-09-10T00:19:00.000Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"look at the service"}]}}"#.to_string(),
            r#"{"timestamp":"2026-09-10T00:19:00.100Z","type":"event_msg","payload":{"type":"task_started"}}"#.to_string(),
        ];
        std::fs::write(&file, opening.join("\n") + "\n").unwrap();
        touch(&file, 30);
        let mut scanner = world.scanner();
        let first = world.scan(&mut scanner, vec![agent("codex", &[], 120.0)]).remove(0);
        assert_eq!((first.provider, first.state), (Provider::Codex, State::Working), "mid-turn at the first scan");

        // The turn ends: the file grows, the folder it is in does not change.
        let ending = concat!(
            r#"{"timestamp":"2026-09-10T00:45:16.000Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Here is how the service talks to it."}]}}"#,
            "\n",
            r#"{"timestamp":"2026-09-10T00:45:16.900Z","type":"event_msg","payload":{"type":"task_complete"}}"#,
            "\n"
        );
        use std::io::Write;
        std::fs::File::options().append(true).open(&file).unwrap().write_all(ending.as_bytes()).unwrap();
        let second = world.scan(&mut scanner, vec![agent("codex", &[], 120.0)]).remove(0);
        assert_eq!(second.state, State::Waiting, "the end of the turn was read on the second scan");
        assert!(second.last_activity > first.last_activity, "last activity follows the file");
    }

    #[test]
    fn a_session_carries_its_compaction_count_and_follows_the_log() {
        let world = World::new("compactions");
        let file = world.claude_folder().join("11111111-2222-3333-4444-555555555555.jsonl");
        let boundary =
            r#"{"type":"system","subtype":"compact_boundary","content":"Conversation compacted","timestamp":"2026-09-16T10:00:00.000Z"}"#;
        let lines = [
            format!(r#"{{"type":"user","cwd":"{}","timestamp":"2026-09-16T09:00:00.000Z","message":{{"role":"user","content":"do the thing"}}}}"#, world.root),
            r#"{"type":"assistant","timestamp":"2026-09-16T09:01:00.000Z","effort":"xhigh","requestId":"req_1","message":{"role":"assistant","model":"claude-fable-5-1","usage":{"input_tokens":2,"cache_creation_input_tokens":301,"cache_read_input_tokens":319037,"output_tokens":118},"content":[{"type":"text","text":"Done."}],"stop_reason":"end_turn"}}"#.to_string(),
            boundary.to_string(),
            r#"{"type":"user","isCompactSummary":true,"timestamp":"2026-09-16T10:00:01.000Z","message":{"role":"user","content":"This session is being continued from an earlier one."}}"#.to_string(),
        ];
        std::fs::write(&file, lines.join("\n") + "\n").unwrap();
        let mut scanner = world.scanner();
        let first = world.scan(&mut scanner, Vec::new()).remove(0);
        assert_eq!(first.compactions, 1);
        assert_eq!(first.last_compaction, crate::time::parse_iso("2026-09-16T10:00:01.000Z"));
        assert_eq!((first.model.as_deref(), first.effort.as_deref()), (Some("claude-fable-5-1"), Some("xhigh")));
        let context = first.context.expect("the log records what the model was given");
        assert_eq!(context.usage.used, 319_340, "input plus the cache written and read");
        assert_eq!((context.window, context.window_reported), (Some(1_000_000), false), "assumed for the model");

        // Another compaction, appended: the second scan reads only the new line.
        use std::io::Write;
        let later = boundary.replace("10:00:00", "12:00:00") + "\n";
        std::fs::File::options().append(true).open(&file).unwrap().write_all(later.as_bytes()).unwrap();
        let second = world.scan(&mut scanner, Vec::new()).remove(0);
        assert_eq!(second.compactions, 2);
        assert_eq!(second.last_compaction, crate::time::parse_iso("2026-09-16T12:00:00.000Z"));
    }

    #[test]
    fn a_long_history_is_first_read_off_the_scan_and_a_deleted_log_is_forgotten() {
        let world = World::new("long");
        let padding =
            format!("{}\n", r#"{"type":"progress","data":"0123456789012345678901234567890123456789012345678901234567890123456789"}"#)
                .repeat(30_000);
        let file = world.claude_log("long", "a long session", 60, &[]);
        std::fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .and_then(|mut f| std::io::Write::write_all(&mut f, padding.as_bytes()))
            .unwrap();
        assert!(std::fs::metadata(&file).unwrap().len() > INLINE_TALLY_LIMIT);
        let mut scanner = world.scanner();
        let first = world.scan(&mut scanner, Vec::new());
        assert!(first[0].spend.is_empty(), "the first scan does not wait for the history");
        let path = text(&file);
        for _ in 0..200 {
            if !scanner.is_tallying(&path) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let second = world.scan(&mut scanner, Vec::new());
        assert_eq!(second[0].spend.own.tokens.total(), 1_060);

        std::fs::remove_file(&file).unwrap();
        scanner.forget_file(&path);
        assert!(world.scan(&mut scanner, Vec::new()).is_empty());
        assert!(scanner.tallies.is_empty() && scanner.heads.is_empty() && scanner.tails.is_empty());
    }

    #[test]
    fn crush_sessions_come_from_its_database_with_context_spend_and_compactions() {
        const FINISHED: &str = "8474d852-1d0b-428f-b127-8f4bbe8460cf";
        const WORKING: &str = "f236970e-f378-413a-95d6-e9eb9f0c6a1f";
        let world = World::new("crush");
        let database = Path::new(&world.root).join(".crush/crush.db");
        assert!(crush::write_fixture(&database));
        let global = world.home.join(".local/share/crush");
        std::fs::create_dir_all(&global).unwrap();
        std::fs::write(
            global.join("providers.json"),
            r#"[{"id":"anthropic","models":[{"id":"claude-fable-5-1","context_window":1000000}]}]"#,
        )
        .unwrap();

        let mut scanner = world.scanner();
        let sessions = world.scan(&mut scanner, Vec::new());
        assert_eq!(sessions.len(), 2);
        let done = sessions.iter().find(|s| s.session_id == FINISHED).unwrap();
        assert_eq!((done.provider, done.title.as_str(), done.compactions, done.turns), (Provider::Crush, "Fix the login redirect", 1, 2));
        assert_eq!(done.resume_command(), format!("crush --session {FINISHED}"));
        let context = done.context.unwrap();
        assert_eq!((context.usage.used, context.window), (42_200, Some(1_000_000)), "prompt and reply, against Crush's model catalog");
        assert!((context.fraction().unwrap() - 0.0422).abs() < 1e-9);
        assert!((done.spend.own.cost_usd - 0.42).abs() < 1e-9 && (done.spend.subagents.cost_usd - 0.05).abs() < 1e-9);
        assert_eq!(done.spend.total().requests, 5);
        assert!(done.spend.total().tokens.is_empty() && done.spend.total().tokens_unrecorded);
        assert_eq!(done.transcript.as_deref(), Some(database.as_path()));
        let open = sessions.iter().find(|s| s.session_id == WORKING).unwrap();
        assert_eq!(open.title, "Add a dark mode toggle", "an unnamed session is called by its first prompt");
        assert!(open.context.is_none(), "nothing is known of the context before the first reply");

        // A live `crush` in the worktree: the session it last wrote is its.
        let mut process = agent("crush", &[], 0.0);
        process.started_at = 0.0;
        let live = world.scan(&mut scanner, vec![process]);
        assert_eq!(live.iter().filter(|s| s.state.is_live()).count(), 1);
        assert_eq!(live[0].host, Some(Host::External { pid: std::process::id() as i32 }));

        // A database kept outside the worktree is found through Crush's registry.
        let elsewhere = world.home.join("elsewhere/.crush");
        std::fs::create_dir_all(elsewhere.parent().unwrap()).unwrap();
        std::fs::rename(database.parent().unwrap(), &elsewhere).unwrap();
        assert!(world.scan(&mut scanner, Vec::new()).is_empty(), "gone from the worktree, and nothing says where to");
        std::fs::write(global.join("projects.json"), json!({ "projects": [{ "path": world.root, "data_dir": elsewhere }] }).to_string())
            .unwrap();
        assert_eq!(world.scan(&mut scanner, Vec::new()).len(), 2);
    }

    #[test]
    fn a_worktrees_logs_are_found_by_what_they_record_and_deleted_with_their_sidecars_only() {
        let world = World::new("logs");
        let id = "0a0a0a0a-0000-4000-8000-00000000000a";
        let log = world.claude_log(id, "delete me", 600, &[]);
        let folder = world.claude_folder();
        let config = world.home.join(".claude");
        // What exists only for that session, and what does not.
        for sidecar in [folder.join(id).join("subagents"), config.join("file-history").join(id), config.join("session-env").join(id)] {
            std::fs::create_dir_all(&sidecar).unwrap();
            std::fs::write(sidecar.join("part"), "12345").unwrap();
        }
        std::fs::create_dir_all(folder.join("memory")).unwrap();
        std::fs::write(folder.join("memory/MEMORY.md"), "kept").unwrap();
        std::fs::create_dir_all(config.join("tasks").join("session-0a0a0a0a")).unwrap();
        // A sibling worktree whose name begins the same way: its folder matches by prefix, and
        // its log says it ran somewhere else.
        let sibling = PathBuf::from(format!("{}-2", folder.to_string_lossy()));
        std::fs::create_dir_all(&sibling).unwrap();
        let other = sibling.join("0b0b0b0b-0000-4000-8000-00000000000b.jsonl");
        std::fs::write(&other, format!(r#"{{"type":"user","cwd":"{}-2","timestamp":"2026-09-28T02:41:52Z","message":{{"content":"someone else's work, padded out past the size a real log always is, with room to spare for the reader"}}}}"#, world.root) + "\n").unwrap();
        // An agent started in a subfolder: another folder, the same worktree.
        let nested = PathBuf::from(format!("{}-src", folder.to_string_lossy()));
        std::fs::create_dir_all(&nested).unwrap();
        let inner = nested.join("0c0c0c0c-0000-4000-8000-00000000000c.jsonl");
        std::fs::write(
            &inner,
            format!(
                r#"{{"type":"user","cwd":"{}/src","timestamp":"2026-09-28T02:41:52Z","message":{{"content":"in a subfolder"}}}}"#,
                world.root
            ) + "\n",
        )
        .unwrap();

        // Codex, one in the day folders and one archived; Droid from its index.
        let day = world.home.join(".codex/sessions/2026/09/28");
        std::fs::create_dir_all(&day).unwrap();
        let rollout = day.join("rollout-2026-09-28T02-41-52-0d0d0d0d-0000-4000-8000-00000000000d.jsonl");
        let meta = |cwd: &str| {
            format!(r#"{{"timestamp":"2026-09-28T02:41:52Z","type":"session_meta","payload":{{"id":"x","cwd":"{cwd}"}}}}"#) + "\n"
        };
        std::fs::write(&rollout, meta(&world.root)).unwrap();
        let archive = world.home.join(".codex/archived_sessions");
        std::fs::create_dir_all(&archive).unwrap();
        let archived = archive.join("rollout-2026-09-01T00-00-00-0e0e0e0e-0000-4000-8000-00000000000e.jsonl");
        std::fs::write(&archived, meta(&world.root)).unwrap();
        let elsewhere = archive.join("rollout-2026-09-01T00-00-00-0f0f0f0f-0000-4000-8000-00000000000f.jsonl");
        std::fs::write(&elsewhere, meta("/somewhere/else")).unwrap();
        let droid_folder = world.home.join(".factory/sessions").join(world.root.replace('/', "-"));
        std::fs::create_dir_all(&droid_folder).unwrap();
        std::fs::write(droid_folder.join("d1.jsonl"), "{}\n").unwrap();
        std::fs::write(
            world.home.join(".factory/sessions-index.json"),
            json!({ "entries": [{ "sessionId": "d1", "cwd": world.root }] }).to_string(),
        )
        .unwrap();

        let mut scanner = world.scanner();
        assert!(world.scan(&mut scanner, Vec::new()).iter().any(|s| s.session_id == id));
        let set = scanner.session_logs(std::slice::from_ref(&world.root), &Provider::ALL);
        let mut found: Vec<(Provider, &str)> = set.items.iter().map(|item| (item.provider, item.session_id.as_str())).collect();
        found.sort_by_key(|(_, id)| id.to_string());
        assert_eq!(
            found,
            [
                (Provider::ClaudeCode, id),
                (Provider::ClaudeCode, "0c0c0c0c-0000-4000-8000-00000000000c"),
                (Provider::Codex, "0d0d0d0d-0000-4000-8000-00000000000d"),
                (Provider::Codex, "0e0e0e0e-0000-4000-8000-00000000000e"),
                (Provider::Droid, "d1"),
            ]
        );
        assert_eq!(set.providers(), [Provider::Codex, Provider::ClaudeCode, Provider::Droid]);
        let claude = set.items.iter().find(|item| item.session_id == id).unwrap();
        assert_eq!(claude.paths.len(), 4, "the transcript and its three sidecars");
        assert_eq!(claude.bytes, std::fs::metadata(&log).unwrap().len() + 15);
        assert!(scanner.session_logs(&[], &Provider::ALL).is_empty());
        assert!(scanner.session_logs(std::slice::from_ref(&world.root), &[Provider::Crush]).is_empty());

        // One session on its own names the same files.
        let listed = world.scan(&mut scanner, Vec::new());
        let one = scanner.session_log(listed.iter().find(|s| s.session_id == id).unwrap()).unwrap();
        assert_eq!((one.paths.len(), one.bytes), (claude.paths.len(), claude.bytes));
        // A session of Codex or Droid is its file alone: neither keeps anything beside it.
        for (provider, name) in [(Provider::Codex, "0d0d0d0d-0000-4000-8000-00000000000d"), (Provider::Droid, "d1")] {
            // Named as the scan names it: by its provider, its id and where its log is.
            let mut session = Session::bare(provider, name, &world.root);
            session.transcript = set.items.iter().find(|item| item.session_id == name).map(|item| item.paths[0].clone());
            let alone = scanner.session_log(&session).unwrap();
            assert_eq!((alone.provider, alone.paths.len()), (provider, 1), "{:?}", alone.paths);
            assert_eq!(alone.bytes, std::fs::metadata(&alone.paths[0]).unwrap().len());
        }
        // A session whose log has left the disk, or that never had one, has nothing to delete.
        let mut gone = listed.iter().find(|s| s.session_id == id).unwrap().clone();
        gone.transcript = Some(folder.join("not-there.jsonl"));
        assert!(scanner.session_log(&gone).is_none());
        gone.transcript = None;
        assert!(scanner.session_log(&gone).is_none());

        let done = scanner.delete_session_logs(&set);
        assert_eq!((done.removed, done.bytes, done.failures.len()), (5, set.bytes(), 0));
        assert!(!log.exists() && !folder.join(id).exists() && !config.join("file-history").join(id).exists() && !inner.exists());
        assert!(folder.join("memory/MEMORY.md").exists(), "memory is not a session's");
        assert!(folder.is_dir() && nested.is_dir(), "a project folder is never removed, even empty");
        assert!(config.join("tasks/session-0a0a0a0a").exists(), "eight characters are not an id");
        assert!(other.exists() && elsewhere.exists(), "another worktree's logs are left alone");
        assert!(!day.exists() && !droid_folder.exists(), "a day's folder and Droid's folder go once empty");
        assert!(archive.is_dir());
        assert!(world.scan(&mut scanner, Vec::new()).is_empty(), "nothing cached still lists them");
        assert_eq!(short_byte_count(999), "999 bytes");
        assert_eq!((short_byte_count(1_500).as_str(), short_byte_count(12_400_000).as_str()), ("1.5 KB", "12 MB"));
    }

    #[test]
    fn a_crush_session_is_deleted_by_crush_with_its_subagents_first() {
        const FINISHED: &str = "8474d852-1d0b-428f-b127-8f4bbe8460cf";
        let world = World::new("crushdelete");
        let database = Path::new(&world.root).join(".crush/crush.db");
        assert!(crush::write_fixture(&database));
        let mut scanner = world.scanner();
        let set = scanner.session_logs(std::slice::from_ref(&world.root), &[Provider::Crush]);
        assert_eq!(set.count(), 2);
        let item = set.items.iter().find(|item| item.session_id == FINISHED).unwrap();
        assert_eq!(item.crush_sessions.len(), 2, "the session and its sub-agent's");
        assert!(item.bytes > 1000);

        // No Crush on this Mac (as far as the scanner is told): said, and nothing is touched.
        scanner.crush_program = Some(world.home.join("no-such-crush"));
        let refused = scanner.delete_session_logs(&SessionLogSet { items: vec![item.clone()] });
        assert_eq!(refused.removed, 0);
        assert!(refused.failures[0].contains("Crush is not installed"), "{:?}", refused.failures);
        assert_eq!(world.scan(&mut scanner, Vec::new()).len(), 2);

        // A stand-in `crush` that records what it was asked and deletes the way Crush does.
        let program = world.home.join("crush");
        std::fs::write(
            &program,
            "#!/bin/sh\n[ \"$1 $2 $4\" = \"session delete --data-dir\" ] || exit 2\necho \"$3\" >> \"$5/asked\"\n/usr/bin/sqlite3 \"$5/crush.db\" \"DELETE FROM messages WHERE session_id = '$3'; DELETE FROM sessions WHERE id = '$3';\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        scanner.crush_program = Some(program);
        let done = scanner.delete_session_logs(&SessionLogSet { items: vec![item.clone()] });
        assert_eq!((done.removed, done.failures.len()), (1, 0), "{:?}", done.failures);
        let asked = std::fs::read_to_string(database.with_file_name("asked")).unwrap();
        assert_eq!(asked.lines().collect::<Vec<_>>(), [item.crush_sessions[1].as_str(), FINISHED], "the sub-agent's first");
        let left = world.scan(&mut scanner, Vec::new());
        assert_eq!(left.len(), 1);
        assert_ne!(left[0].session_id, FINISHED);
    }

    #[test]
    fn names_and_roots() {
        assert_eq!(claude_project_folder("/Users/me/my.repo_1/é"), "-Users-me-my-repo-1--");
        assert_eq!(
            command_line_session_id(&["claude".into(), "--session-id".into(), "0A0A0A0A-0000-4000-8000-000000000001".into()]).as_deref(),
            Some("0a0a0a0a-0000-4000-8000-000000000001")
        );
        assert_eq!(command_line_session_id(&["claude".into(), "--session-id".into(), "nope".into()]), None);
        let roots: HashMap<String, String> =
            [("/a/repo".to_string(), "/a/repo".to_string()), ("/a/repo/nested".to_string(), "x".to_string())].into();
        assert_eq!(match_root("/a/repo/nested/src", &roots).as_deref(), Some("/a/repo/nested"));
        assert_eq!(match_root("/a/repo-2", &roots), None);
    }
}

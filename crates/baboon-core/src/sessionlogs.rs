//! Deleting the transcripts agents wrote in a worktree, when the worktree itself is deleted,
//! and one session's on its own.
//!
//! A coding CLI keeps its sessions under the *path* it ran in, so a deleted pod leaves them
//! behind for good — a new pod with the same slug cannot even reuse them without `--resume`.
//!
//! Three things make this less simple than "remove the folder":
//!
//! - Discovery must happen **before** the worktrees go. A removed path canonicalizes
//!   differently, and Claude Code's folder name is that path.
//! - A log is identified by what it records (`cwd`), not by its folder's name: a dashed prefix
//!   match puts `repo.slug-2` inside `repo.slug`.
//! - Only session files are deleted. A CLI's home also holds memory, settings, credentials and
//!   history, and Claude keeps `memory/` in the very folder its transcripts are in.
//!
//! Crush's sessions are rows of a database another program owns: they are deleted by
//! `crush session delete`, never by a write from here.

use super::*;

/// The transcripts found for some worktrees: what would be deleted, and how much it is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionLogSet {
    pub items: Vec<LogItem>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LogItem {
    pub provider: Provider,
    pub session_id: String,
    /// The transcript first, then the files and folders that exist only for it. For Crush, the
    /// database alone: its rows are named by `crush_sessions`.
    pub paths: Vec<PathBuf>,
    pub bytes: u64,
    /// Crush only: the session and its sub-agents' sessions, which Crush's own delete would
    /// leave behind orphaned.
    pub crush_sessions: Vec<String>,
}

impl SessionLogSet {
    pub fn count(&self) -> usize {
        self.items.len()
    }

    pub fn bytes(&self) -> u64 {
        self.items.iter().map(|item| item.bytes).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn providers(&self) -> Vec<Provider> {
        Provider::ALL.into_iter().filter(|provider| self.items.iter().any(|item| item.provider == *provider)).collect()
    }

    /// Another set's sessions joined on, each session once.
    pub fn add(&mut self, other: SessionLogSet) {
        for item in other.items {
            if !self.items.iter().any(|mine| mine.provider == item.provider && mine.session_id == item.session_id) {
                self.items.push(item);
            }
        }
    }
}

/// "1.2 MB", in the decimal units Finder uses.
pub fn short_byte_count(bytes: u64) -> String {
    let units = ["bytes", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < units.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        return format!("{} bytes", value as u64);
    }
    if value < 10.0 {
        format!("{value:.1} {}", units[unit])
    } else {
        format!("{value:.0} {}", units[unit])
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionLogDeletion {
    pub removed: usize,
    pub bytes: u64,
    pub failures: Vec<String>,
}

fn is_uuid(id: &str) -> bool {
    id.len() == 36 && uuid::Uuid::parse_str(id).is_ok()
}

fn tree_size(path: &Path) -> u64 {
    let Ok(info) = std::fs::symlink_metadata(path) else { return 0 };
    if !info.is_dir() {
        return if info.is_file() { info.len() } else { 0 };
    }
    std::fs::read_dir(path).map(|entries| entries.flatten().map(|entry| tree_size(&entry.path())).sum()).unwrap_or(0)
}

/// What Claude Code keeps for one session besides its transcript: a folder beside it (subagent
/// transcripts and tool results) and its entries in two folders of the configuration directory.
/// Each is named with the session's whole id, which is what makes them its and nothing else's;
/// `tasks/session-<8 hex>` and `jobs/<8 hex>` are not listed — eight characters are not an id.
pub fn claude_sidecars(session_id: &str, folder: &Path, config: &Path) -> Vec<PathBuf> {
    if !is_uuid(session_id) {
        return Vec::new();
    }
    [folder.join(session_id), config.join("file-history").join(session_id), config.join("session-env").join(session_id)]
        .into_iter()
        .filter(|path| path.is_dir())
        .collect()
}

impl Scanner {
    // MARK: Finding a worktree's logs

    /// Every session log written in these worktrees. Call while the folders still exist.
    pub fn session_logs(&mut self, roots: &[String], providers: &[Provider]) -> SessionLogSet {
        let mut canonical_roots: HashMap<String, String> = HashMap::new();
        for root in roots {
            canonical_roots.insert(canonical(root), root.clone());
        }
        let mut set = SessionLogSet::default();
        if canonical_roots.is_empty() {
            return set;
        }
        if providers.contains(&Provider::ClaudeCode) {
            set.items.extend(self.claude_logs(&canonical_roots));
        }
        if providers.contains(&Provider::Codex) {
            set.items.extend(self.codex_logs(&canonical_roots));
        }
        if providers.contains(&Provider::Droid) {
            set.items.extend(self.droid_logs(&canonical_roots));
        }
        if providers.contains(&Provider::Crush) {
            set.items.extend(self.crush_logs(&canonical_roots));
        }
        set
    }

    /// Claude Code: the folder named for the worktree, and the folders of subfolders an agent
    /// was started in. A log says where it ran, and only one that ran inside this worktree is
    /// taken — a folder's name alone would also match a sibling worktree whose name begins the
    /// same way.
    fn claude_logs(&mut self, canonical_roots: &HashMap<String, String>) -> Vec<LogItem> {
        let mut out = Vec::new();
        for (canonical_root, original) in canonical_roots {
            let names: HashSet<String> = [claude_project_folder(canonical_root), claude_project_folder(original)].into_iter().collect();
            for base in self.claude_roots() {
                let Ok(folders) = std::fs::read_dir(&base) else { continue };
                for folder in folders.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()) {
                    let exact = names.contains(&folder);
                    if !exact && !names.iter().any(|name| folder.starts_with(&format!("{name}-"))) {
                        continue;
                    }
                    let directory = base.join(&folder);
                    let config = base.parent().map(Path::to_path_buf).unwrap_or_default();
                    for file in listing(&directory).unwrap_or_default().into_iter().filter(|path| has_extension(path, "jsonl")) {
                        let Some((size, _)) = size_and_date(&file) else { continue };
                        // Its own word on where it ran; a log too young to have said belongs to
                        // the folder it is in, and only an exact folder is that folder.
                        match self.head(&file, Provider::ClaudeCode, size).cwd {
                            Some(cwd) => {
                                let cwd = canonical(&cwd);
                                if cwd != *canonical_root && !cwd.starts_with(&format!("{canonical_root}/")) {
                                    continue;
                                }
                            }
                            None if !exact => continue,
                            None => {}
                        }
                        let id = stem(&file);
                        let mut bytes = size;
                        let mut paths = vec![file];
                        for sidecar in claude_sidecars(&id, &directory, &config) {
                            bytes += tree_size(&sidecar);
                            paths.push(sidecar);
                        }
                        out.push(LogItem { provider: Provider::ClaudeCode, session_id: id, paths, bytes, crush_sessions: Vec::new() });
                    }
                }
            }
        }
        out
    }

    /// Codex: every rollout whose recorded working directory is inside a worktree, archived
    /// ones included.
    fn codex_logs(&mut self, canonical_roots: &HashMap<String, String>) -> Vec<LogItem> {
        let archived = listing(&self.codex_directory().join("archived_sessions"))
            .unwrap_or_default()
            .into_iter()
            .filter(|path| has_extension(path, "jsonl"));
        let mut files = self.codex_rollout_files();
        files.extend(archived);
        let mut out = Vec::new();
        for file in files {
            let Some((size, _)) = size_and_date(&file) else { continue };
            let Some(meta) = self.codex_meta_of(&file, size) else { continue };
            if match_root(&meta.cwd, canonical_roots).is_none() {
                continue;
            }
            out.push(LogItem {
                provider: Provider::Codex,
                session_id: meta.id,
                paths: vec![file],
                bytes: size,
                crush_sessions: Vec::new(),
            });
        }
        out
    }

    /// Droid: the sessions its index lists for a worktree.
    fn droid_logs(&mut self, canonical_roots: &HashMap<String, String>) -> Vec<LogItem> {
        let root = self.home.join(".factory/sessions");
        let Some(index) =
            std::fs::read(self.home.join(".factory/sessions-index.json")).ok().and_then(|data| serde_json::from_slice::<Value>(&data).ok())
        else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for entry in index.get("entries").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
            let (Some(id), Some(cwd)) = (entry.get("sessionId").and_then(Value::as_str), entry.get("cwd").and_then(Value::as_str)) else {
                continue;
            };
            if match_root(cwd, canonical_roots).is_none() {
                continue;
            }
            let file = root.join(cwd.replace('/', "-")).join(format!("{id}.jsonl"));
            let Some((size, _)) = size_and_date(&file) else { continue };
            out.push(LogItem {
                provider: Provider::Droid,
                session_id: id.to_string(),
                paths: vec![file],
                bytes: size,
                crush_sessions: Vec::new(),
            });
        }
        out
    }

    /// Crush: the sessions of each worktree's database. They are rows, not files, so an item
    /// names the database and the session ids, and "bytes" is what the rows' text occupies.
    fn crush_logs(&mut self, canonical_roots: &HashMap<String, String>) -> Vec<LogItem> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let registered = crush::registered_projects(&self.crush_global);
        for canonical_root in canonical_roots.keys() {
            let mut databases: Vec<PathBuf> = registered
                .iter()
                .filter(|project| {
                    let path = canonical(&project.path);
                    path == *canonical_root || path.starts_with(&format!("{canonical_root}/"))
                })
                .map(crush::Project::database)
                .collect();
            databases.push(Path::new(canonical_root).join(crush::DATA_FOLDER_NAME).join(crush::FILE_NAME));
            for database in databases {
                if !seen.insert(format!("{}/{}", canonical(&database.parent().map(text).unwrap_or_default()), crush::FILE_NAME)) {
                    continue;
                }
                let Some(facts) = crush::facts(&database) else { continue };
                out.extend(facts.iter().filter_map(|fact| crush_item(&database, &fact.session.id)));
            }
        }
        out
    }

    /// The files of one session: its transcript, and for Claude Code the sidecars beside it.
    /// `None` when the transcript is not there to delete.
    pub fn session_log(&self, session: &Session) -> Option<LogItem> {
        let transcript = session.transcript.as_ref()?;
        if session.provider == Provider::Crush {
            return crush_item(transcript, &session.session_id);
        }
        let (size, _) = size_and_date(transcript)?;
        let mut paths = vec![transcript.clone()];
        let mut bytes = size;
        if session.provider == Provider::ClaudeCode {
            // `<config>/projects/<folder>/<id>.jsonl`, so the configuration directory is two up
            // from the folder the transcript is in — whichever of `CLAUDE_CONFIG_DIR`'s roots
            // this log turned out to be under.
            if let Some((folder, config)) = transcript.parent().and_then(|folder| Some((folder, folder.parent()?.parent()?))) {
                for sidecar in claude_sidecars(&session.session_id, folder, config) {
                    bytes += tree_size(&sidecar);
                    paths.push(sidecar);
                }
            }
        }
        Some(LogItem { provider: session.provider, session_id: session.session_id.clone(), paths, bytes, crush_sessions: Vec::new() })
    }

    // MARK: Taking them away

    /// Deletes the logs and drops every cached read of them, so the next scan neither lists a
    /// session whose log has gone nor keeps anything of it.
    pub fn delete_session_logs(&mut self, set: &SessionLogSet) -> SessionLogDeletion {
        let mut result = SessionLogDeletion::default();
        let mut parents: HashSet<PathBuf> = HashSet::new();
        for item in &set.items {
            if item.provider == Provider::Crush {
                // Rows in Crush's database, deleted by Crush — never a file removed from here.
                let Some(database) = item.paths.first() else { continue };
                // Sub-agents' sessions first, so a failure part-way leaves the parent listed
                // rather than orphaned children.
                let ids: Vec<&str> = item.crush_sessions.iter().rev().map(String::as_str).collect();
                let failures = crush::delete(&ids, database, self.crush_program.as_deref(), &self.home);
                self.forget_crush_database(database);
                self.forget_tie(Provider::Crush, &item.session_id);
                if failures.is_empty() {
                    result.removed += 1;
                    result.bytes += item.bytes;
                }
                result.failures.extend(failures);
                continue;
            }
            let mut failed = false;
            for path in &item.paths {
                let Ok(info) = std::fs::symlink_metadata(path) else { continue };
                let removal = if info.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
                if let Err(error) = removal {
                    failed = true;
                    result
                        .failures
                        .push(format!("{}: {error}", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
                }
            }
            for path in &item.paths {
                self.forget_file(&text(path));
                // Codex keys its day listings by folder; the listing that held this file is stale.
                self.forget_day_listing(path);
            }
            self.forget_tie(item.provider, &item.session_id);
            if !failed {
                result.removed += 1;
                result.bytes += item.bytes;
            }
            if let Some(parent) = item.paths.first().and_then(|transcript| transcript.parent()) {
                parents.insert(parent.to_path_buf());
            }
        }
        // A day's folder of rollouts, or a Droid folder for a worktree, with nothing left in it.
        // Never a Claude project folder: `memory/` lives there, and so may an empty one someone
        // means to keep.
        for parent in parents {
            let in_projects = parent.parent().and_then(Path::file_name).is_some_and(|name| name == "projects");
            if !in_projects && std::fs::read_dir(&parent).is_ok_and(|mut entries| entries.next().is_none()) {
                let _ = std::fs::remove_dir(&parent);
            }
        }
        result
    }
}

/// One Crush session as something to delete: the session and its sub-agents' sessions.
pub fn crush_item(database: &Path, session_id: &str) -> Option<LogItem> {
    let (subagents, bytes) = crush::footprint(database, session_id)?;
    let mut ids = vec![session_id.to_string()];
    ids.extend(subagents);
    Some(LogItem {
        provider: Provider::Crush,
        session_id: session_id.to_string(),
        paths: vec![database.to_path_buf()],
        bytes,
        crush_sessions: ids,
    })
}

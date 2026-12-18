//! The Grotto's half of the engine: the switch, the stash's lifetime, and personal spaces —
//! folders of your own opened as Workbench tabs, the way Cursor opens a folder.
//!
//! A space is a pod without a project: its folders are chosen rather than found by a scan, they
//! need not be git repositories, and nothing about one is derived from a branch. Everything the
//! Workbench does for a pod it does for a space, and what it does only for git (Changes, the
//! Commit Graph, pull requests) it does only for the folders git owns (`runs_git`).
//!
//! On by default (Pulse Deck is the one that is not). Switched off, no stash is read
//! (`Engine::stash` is `None`); the spaces themselves are kept for next time.

use crate::engine::Engine;
use crate::git;
use crate::models::{upper_uuid, Worktree};
use crate::skills::standardized;
use crate::stash::Stash;
use crate::time;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Section {
    #[default]
    Stash,
    Spaces,
}

impl Section {
    pub fn raw(self) -> &'static str {
        match self {
            Section::Stash => "stash",
            Section::Spaces => "spaces",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GrottoSettings {
    pub enabled: bool,
    /// Whether this settings file has been handed the Grotto's on-by-default. It was off in the
    /// first build that had it, and that `false` is written in the files of everyone who ran it,
    /// so the new default reaches them only by a hand-over: once, when the engine opens,
    /// recorded here. True on a fresh file; false when absent from an older one — the point.
    pub default_applied: bool,
    /// The page the Grotto was last left on.
    pub section: Section,
    /// The Grotto's sidebar width, as last dragged.
    pub sidebar_width: f64,
}

impl Default for GrottoSettings {
    fn default() -> GrottoSettings {
        GrottoSettings { enabled: true, default_applied: true, section: Section::Stash, sidebar_width: 260.0 }
    }
}

impl GrottoSettings {
    /// As written, never corrected here: done in a decoder the hand-over would switch the
    /// Grotto back on at every launch for someone who turned it off.
    pub fn from_json(json: &Value) -> GrottoSettings {
        GrottoSettings {
            enabled: json["enabled"].as_bool().unwrap_or(true),
            default_applied: json["defaultApplied"].as_bool().unwrap_or(false),
            section: if json["section"].as_str() == Some("spaces") { Section::Spaces } else { Section::Stash },
            sidebar_width: json["sidebarWidth"].as_f64().unwrap_or(260.0),
        }
    }

    fn write_into(&self, object: &mut Map<String, Value>) {
        object.insert("enabled".into(), json!(self.enabled));
        object.insert("defaultApplied".into(), json!(self.default_applied));
        object.insert("section".into(), json!(self.section.raw()));
        object.insert("sidebarWidth".into(), json!(self.sidebar_width));
    }
}

/// A personal space: a name and the folders it opens. Folders are absolute paths chosen by the
/// user, in the order added; nothing here is derived from git, and a folder need not be a
/// repository.
#[derive(Debug, Clone, PartialEq)]
pub struct Space {
    pub id: Uuid,
    pub name: String,
    pub folders: Vec<String>,
    pub created_at: f64,
    /// When its tab was last opened: the Spaces list is most recent first, as Cursor's recents are.
    pub opened_at: Option<f64>,
    pub pinned: bool,
    /// Keys this build does not know, kept as they were.
    extra: Map<String, Value>,
}

fn last_component(path: &str) -> String {
    Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

impl Space {
    pub fn new(name: &str, folders: Vec<String>, now: f64) -> Space {
        Space { id: Uuid::new_v4(), name: name.to_string(), folders, created_at: now, opened_at: None, pinned: false, extra: Map::new() }
    }

    /// A name from the folders: the first one's, as Cursor titles a window.
    pub fn default_name(folders: &[String]) -> String {
        match folders {
            [] => "Space".into(),
            [only] => last_component(only),
            [first, rest @ ..] => format!("{} +{}", last_component(first), rest.len()),
        }
    }

    /// Pinned first, then the most recently opened, then the newest.
    pub fn ordered(spaces: &[Space]) -> Vec<Space> {
        let mut out = spaces.to_vec();
        out.sort_by(|a, b| {
            let (ta, tb) = (a.opened_at.unwrap_or(a.created_at), b.opened_at.unwrap_or(b.created_at));
            b.pinned.cmp(&a.pinned).then(tb.total_cmp(&ta)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        out
    }

    fn from_json(json: &Value, now: f64) -> Option<Space> {
        let object = json.as_object()?;
        let folders: Vec<String> =
            json["folders"].as_array().map(|list| list.iter().filter_map(|f| f.as_str().map(str::to_string)).collect()).unwrap_or_default();
        let name = json["name"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| folders.first().map(|f| last_component(f)).unwrap_or_else(|| "Space".into()));
        let known = ["id", "name", "folders", "createdAt", "openedAt", "pinned"];
        Some(Space {
            id: json["id"].as_str().and_then(|id| Uuid::parse_str(id).ok()).unwrap_or_else(Uuid::new_v4),
            name,
            folders,
            created_at: json["createdAt"].as_str().and_then(time::parse_iso).unwrap_or(now),
            opened_at: json["openedAt"].as_str().and_then(time::parse_iso),
            pinned: json["pinned"].as_bool().unwrap_or(false),
            extra: object.iter().filter(|(key, _)| !known.contains(&key.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect(),
        })
    }

    fn to_json(&self) -> Value {
        let mut out = self.extra.clone();
        out.insert("id".into(), json!(upper_uuid::string(&self.id)));
        out.insert("name".into(), json!(self.name));
        out.insert("folders".into(), json!(self.folders));
        out.insert("createdAt".into(), json!(time::from_unix(self.created_at as i64)));
        if let Some(opened) = self.opened_at {
            out.insert("openedAt".into(), json!(time::from_unix(opened as i64)));
        }
        out.insert("pinned".into(), json!(self.pinned));
        Value::Object(out)
    }
}

/// What the app knows of a space's folder beyond its path: whether it is there, whether git
/// owns it, and its branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderInfo {
    pub exists: bool,
    pub is_repository: bool,
    pub branch: Option<String>,
}

/// Standardised, without duplicates, in the order given. A leading `~` is the home folder.
pub fn unique_folders(folders: &[String]) -> Vec<String> {
    let home = std::env::var("HOME").unwrap_or_default();
    let mut seen = HashSet::new();
    folders
        .iter()
        .map(|folder| match folder.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{home}{rest}"),
            _ => folder.clone(),
        })
        .filter(|folder| !folder.is_empty())
        .map(|folder| standardized(Path::new(&folder)))
        .filter(|folder| !folder.is_empty() && seen.insert(folder.clone()))
        .collect()
}

impl Engine {
    // MARK: The switch

    pub fn grotto_settings(&self) -> GrottoSettings {
        match self.state.extra.get("settings").and_then(|s| s.get("grotto")) {
            Some(written) if written.is_object() => GrottoSettings::from_json(written),
            // A file from before the Grotto, or a new one: its defaults, already handed over.
            _ => GrottoSettings::default(),
        }
    }

    /// Changes the Grotto's settings; nothing is written when nothing changed. Switching it on
    /// or off makes or lets go of the stash.
    pub fn update_grotto_settings(&mut self, change: impl FnOnce(&mut GrottoSettings)) {
        let before = self.grotto_settings();
        let mut after = before.clone();
        change(&mut after);
        if after == before {
            return;
        }
        let settings = self.state.extra.entry("settings".to_string()).or_insert_with(|| json!({}));
        let Some(settings) = settings.as_object_mut() else { return };
        let grotto = settings.entry("grotto".to_string()).or_insert_with(|| json!({}));
        if !grotto.is_object() {
            *grotto = json!({});
        }
        if let Some(grotto) = grotto.as_object_mut() {
            after.write_into(grotto);
        }
        self.save_quietly();
        if after.enabled != before.enabled {
            self.grotto_switched();
        }
    }

    /// The Grotto became on-by-default after its first build shipped it off: switched on once
    /// for every file that has not had the hand-over, then left to the user. True when this
    /// launch did it. A file with no Grotto settings at all needs none, and is not written.
    pub(crate) fn take_grotto_default(&mut self) -> bool {
        if self.grotto_settings().default_applied {
            return false;
        }
        self.update_grotto_settings(|grotto| {
            grotto.enabled = true;
            grotto.default_applied = true;
        });
        true
    }

    /// The setting changed: the stash exists only while the Grotto is on.
    pub(crate) fn grotto_switched(&mut self) {
        if !self.grotto_settings().enabled {
            self.stash = None;
        } else if self.stash.is_none() {
            self.stash = Some(Stash::new(&self.data_dir().join("Stash")));
        }
    }

    /// The Grotto's Refresh: the stash read back from disk and every space's folders looked at
    /// again.
    pub fn refresh_grotto(&mut self, now: f64) {
        if let Some(stash) = &mut self.stash {
            stash.reload(now);
        }
        self.refresh_space_folders();
    }

    // MARK: Spaces

    pub fn spaces(&self) -> Vec<Space> {
        let now = time::now_seconds();
        self.state
            .extra
            .get("spaces")
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(|s| Space::from_json(s, now)).collect())
            .unwrap_or_default()
    }

    fn set_spaces(&mut self, spaces: &[Space]) {
        self.state.extra.insert("spaces".into(), Value::Array(spaces.iter().map(Space::to_json).collect()));
        self.save_quietly();
    }

    /// Changes one space and saves; false when there is no such space or `change` says nothing changed.
    fn update_space(&mut self, id: &Uuid, change: impl FnOnce(&mut Space) -> bool) -> bool {
        let mut spaces = self.spaces();
        let Some(space) = spaces.iter_mut().find(|s| s.id == *id) else { return false };
        if !change(space) {
            return false;
        }
        self.set_spaces(&spaces);
        true
    }

    pub fn space(&self, id: &Uuid) -> Option<Space> {
        self.spaces().into_iter().find(|s| s.id == *id)
    }

    pub fn ordered_spaces(&self) -> Vec<Space> {
        Space::ordered(&self.spaces())
    }

    /// A space's folders as the Workbench lists them. What is known of each (`space_folders`)
    /// decides whether git is asked anything there; a folder not read yet is not git's.
    pub fn space_worktrees(&self, space: &Space) -> Vec<Worktree> {
        space
            .folders
            .iter()
            .map(|path| {
                let info = self.space_folders.get(path);
                Worktree {
                    repo_name: last_component(path),
                    path: path.clone(),
                    head: String::new(),
                    branch: info.and_then(|i| i.branch.clone()),
                    is_main: false,
                    is_locked: false,
                    is_prunable: false,
                    is_repository: info.is_some_and(|i| i.is_repository),
                }
            })
            .collect()
    }

    /// Whether git may be run in a folder: always, unless it is a space's folder git does not
    /// own (or one not looked at yet). Projects' worktrees are git's by construction.
    pub fn runs_git(&self, path: &str) -> bool {
        if !self.spaces().iter().any(|s| s.folders.iter().any(|f| f == path)) {
            return true;
        }
        self.space_folders.get(path).is_some_and(|info| info.is_repository)
    }

    /// The folders of the spaces open in a tab: what the activity scan adds to the projects'
    /// worktrees. A space closed costs no process or log reading.
    pub fn open_space_folder_paths(&self, open: &[Uuid]) -> HashSet<String> {
        if !self.grotto_settings().enabled {
            return HashSet::new();
        }
        self.spaces().into_iter().filter(|s| open.contains(&s.id)).flat_map(|s| s.folders).collect()
    }

    /// Looks at every space's folders — there or not, git's or not, which branch.
    pub fn refresh_space_folders(&mut self) {
        let paths: HashSet<String> = self.spaces().into_iter().flat_map(|s| s.folders).collect();
        let read: HashMap<String, FolderInfo> = std::thread::scope(|scope| {
            let reads: Vec<_> = paths
                .into_iter()
                .map(|path| {
                    scope.spawn(move || {
                        let exists = Path::new(&path).is_dir();
                        // `.git` is a folder in a clone and a file in a linked worktree; either is git's.
                        let is_repository = exists && Path::new(&path).join(".git").exists();
                        let branch = if is_repository { git::current_branch(&path).filter(|b| b != "HEAD") } else { None };
                        (path, FolderInfo { exists, is_repository, branch })
                    })
                })
                .collect();
            reads.into_iter().filter_map(|read| read.join().ok()).collect()
        });
        if read != self.space_folders {
            self.space_folders = read;
        }
    }

    /// Notes that a space's tab was opened, for the recents order. False while the Grotto is off.
    pub fn note_space_opened(&mut self, id: &Uuid, now: f64) -> bool {
        if !self.grotto_settings().enabled {
            return false;
        }
        let noted = self.update_space(id, |space| {
            space.opened_at = Some(now);
            true
        });
        self.refresh_space_folders();
        noted
    }

    /// Makes a space of the given folders and opens it — or opens the space that is exactly
    /// those folders already, as Cursor reopens a folder rather than making a second window of it.
    pub fn open_space(&mut self, folders: &[String], name: Option<&str>, now: f64) -> Option<Space> {
        let paths = unique_folders(folders);
        if paths.is_empty() {
            return None;
        }
        let mut spaces = self.spaces();
        let id = match spaces.iter().find(|s| name.is_none() && s.folders == paths) {
            Some(existing) => existing.id,
            None => {
                let chosen = name.filter(|n| !n.is_empty()).map(str::to_string).unwrap_or_else(|| Space::default_name(&paths));
                let space = Space::new(&chosen, paths, now);
                let id = space.id;
                spaces.push(space);
                self.set_spaces(&spaces);
                id
            }
        };
        self.note_space_opened(&id, now);
        self.space(&id)
    }

    pub fn rename_space(&mut self, id: &Uuid, name: &str) {
        self.update_space(id, |space| {
            let changed = !name.is_empty() && space.name != name;
            if changed {
                space.name = name.to_string();
            }
            changed
        });
    }

    pub fn set_space_pinned(&mut self, id: &Uuid, pinned: bool) {
        self.update_space(id, |space| {
            let changed = space.pinned != pinned;
            space.pinned = pinned;
            changed
        });
    }

    pub fn add_folders_to_space(&mut self, id: &Uuid, folders: &[String]) {
        let added = self.update_space(id, |space| {
            let new: Vec<String> = unique_folders(folders).into_iter().filter(|f| !space.folders.contains(f)).collect();
            let any = !new.is_empty();
            space.folders.extend(new);
            any
        });
        if added {
            self.refresh_space_folders();
        }
    }

    /// Takes a folder out of a space. The folder itself is not touched. The last folder cannot
    /// go: a space of nothing is removed instead. True when it went — pages on what lived there
    /// then go back to the Overview.
    pub fn remove_folder_from_space(&mut self, id: &Uuid, path: &str) -> bool {
        let removed = self.update_space(id, |space| {
            if space.folders.len() <= 1 || !space.folders.iter().any(|f| f == path) {
                return false;
            }
            space.folders.retain(|f| f != path);
            true
        });
        if removed {
            self.refresh_space_folders();
        }
        removed
    }

    /// Forgets a space: its folders stay where they are.
    pub fn remove_space(&mut self, id: &Uuid) {
        let mut spaces = self.spaces();
        let before = spaces.len();
        spaces.retain(|s| s.id != *id);
        if spaces.len() != before {
            self.set_spaces(&spaces);
            self.refresh_space_folders();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            // As a folder picker gives paths: standardised, which on macOS names /var without /private.
            let path = PathBuf::from(standardized(&std::env::temp_dir())).join(format!("baboon-spaces-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(path.join("home")).unwrap();
            Scratch(path)
        }

        fn engine(&self, state: &str) -> Engine {
            std::fs::write(self.0.join("home/state.json"), state).unwrap();
            Engine::open(&self.0.join("home")).unwrap()
        }

        fn saved(&self) -> Value {
            serde_json::from_slice(&std::fs::read(self.0.join("home/state.json")).unwrap()).unwrap()
        }

        fn folder(&self, name: &str, git: bool) -> String {
            let path = self.0.join(name);
            std::fs::create_dir_all(&path).unwrap();
            if git {
                std::fs::create_dir_all(path.join(".git")).unwrap();
            }
            path.to_string_lossy().into_owned()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const EMPTY: &str = r#"{"projects":[],"pods":[],"settings":{},"mainView":"pods"}"#;

    #[test]
    fn the_grotto_is_on_by_default_and_reads_nothing_while_off() {
        let scratch = Scratch::new("switch");
        let mut engine = scratch.engine(EMPTY);
        assert!(engine.grotto_settings().enabled && engine.stash.is_some(), "a file from before the Grotto gets it on");
        assert_eq!(std::fs::read_to_string(scratch.0.join("home/state.json")).unwrap(), EMPTY, "and the file is not written for it");
        assert!(!scratch.0.join("home/Stash").exists(), "nothing is made on disk until the stash is read");

        engine.update_grotto_settings(|g| g.enabled = false);
        assert!(engine.stash.is_none(), "switched off, nothing of it is read");
        assert_eq!(
            scratch.saved()["settings"]["grotto"],
            json!({ "enabled": false, "defaultApplied": true, "section": "stash", "sidebarWidth": 260.0 })
        );
        let reopened = Engine::open(&scratch.0.join("home")).unwrap();
        assert!(!reopened.grotto_settings().enabled && reopened.stash.is_none(), "turned off after the hand-over, it stays off");
        engine.update_grotto_settings(|g| {
            g.enabled = true;
            g.section = Section::Spaces;
        });
        assert!(engine.stash.is_some());
        assert_eq!(engine.grotto_settings().section, Section::Spaces);
    }

    #[test]
    fn the_on_by_default_is_handed_over_once_to_a_file_that_had_it_off() {
        let scratch = Scratch::new("handover");
        let from_the_first_build =
            r#"{"projects":[],"pods":[],"mainView":"grotto","settings":{"grotto":{"enabled":false,"section":"spaces","later":1}}}"#;
        assert!(!GrottoSettings::from_json(&json!({ "enabled": false })).enabled, "decoded as written");
        let mut engine = scratch.engine(from_the_first_build);
        let handed = engine.grotto_settings();
        assert!(handed.enabled && handed.default_applied && engine.stash.is_some());
        assert_eq!(handed.section, Section::Spaces);
        let saved = scratch.saved();
        assert_eq!(
            (
                saved["settings"]["grotto"]["defaultApplied"].as_bool(),
                saved["settings"]["grotto"]["later"].as_i64(),
                saved["mainView"].as_str()
            ),
            (Some(true), Some(1), Some("grotto"))
        );
        assert!(!engine.take_grotto_default(), "once");
    }

    #[test]
    fn opening_a_folder_makes_a_space_once_and_reopens_it() {
        let scratch = Scratch::new("open");
        let mut engine = scratch.engine(EMPTY);
        let notes = scratch.folder("notes", false);
        let space = engine.open_space(&[notes.clone(), format!("{notes}/"), format!("{notes}/../notes")], None, 100.0).unwrap();
        assert_eq!(
            (space.folders.clone(), space.name.as_str(), space.opened_at),
            (vec![notes.clone()], "notes", Some(100.0)),
            "the same folder twice is one folder"
        );
        let again = engine.open_space(std::slice::from_ref(&notes), None, 200.0).unwrap();
        assert_eq!((again.id, again.opened_at), (space.id, Some(200.0)), "opening the same folder again opens its space, as Cursor does");
        assert_eq!(engine.spaces().len(), 1);
        assert_eq!(engine.open_space(&[], None, 1.0), None);

        // A name asked for makes a space of its own; several folders name it for the first.
        let other = scratch.folder("other", false);
        let named = engine.open_space(std::slice::from_ref(&notes), Some("Mine"), 300.0).unwrap();
        assert_ne!(named.id, space.id);
        let both = engine.open_space(&[other.clone(), notes.clone()], None, 250.0).unwrap();
        assert_eq!(both.name, "other +1");
        assert_eq!(Space::default_name(&[]), "Space");
        let home = std::env::var("HOME").unwrap();
        assert_eq!(unique_folders(&["~/x".into(), "~".into(), "".into(), format!("{home}/x")]), [format!("{home}/x"), home]);

        // Pinned first, then the most recently opened.
        engine.set_space_pinned(&space.id, true);
        engine.rename_space(&both.id, "Both");
        engine.rename_space(&both.id, "");
        assert_eq!(engine.ordered_spaces().iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["notes", "Mine", "Both"]);

        // The file: dates as the state file writes them, ids upper-case, unknown keys kept.
        let saved = scratch.saved();
        let first = &saved["spaces"][0];
        assert_eq!(
            (first["createdAt"].as_str(), first["openedAt"].as_str(), first["pinned"].as_bool()),
            (Some("1970-01-01T00:01:40Z"), Some("1970-01-01T00:03:20Z"), Some(true))
        );
        assert_eq!(first["id"].as_str().unwrap(), space.id.hyphenated().to_string().to_uppercase());
        let reopened = Engine::open(&scratch.0.join("home")).unwrap();
        assert_eq!(reopened.spaces(), engine.spaces());
    }

    #[test]
    fn a_spaces_folders_are_the_workbench_and_git_is_asked_only_where_it_owns_one() {
        let scratch = Scratch::new("git");
        let mut engine = scratch.engine(r#"{"projects":[],"pods":[],"spaces":[{"folders":["/gone/away"],"future":true}]}"#);
        let old = engine.spaces()[0].clone();
        assert_eq!((old.name.as_str(), old.pinned, old.opened_at), ("away", false, None), "an older space reads with its defaults");
        engine.remove_space(&old.id);
        engine.remove_space(&Uuid::new_v4());

        let (plain, repo) = (scratch.folder("plain", false), scratch.folder("repo", true));
        engine.state.extra.insert(
            "spaces".into(),
            json!([{ "id": "0A0B0C0D-0000-4000-8000-000000000001", "name": "Mine", "folders": [plain, repo], "future": true }]),
        );
        let space = engine.spaces()[0].clone();
        assert!(!engine.runs_git(&repo), "a folder not looked at yet is not assumed to be git's");
        engine.refresh_space_folders();
        let worktrees = engine.space_worktrees(&space);
        assert_eq!(
            worktrees.iter().map(|w| (w.path.clone(), w.is_repository, w.repo_name.as_str())).collect::<Vec<_>>(),
            [(plain.clone(), false, "plain"), (repo.clone(), true, "repo")]
        );
        assert!(!engine.runs_git(&plain) && engine.runs_git(&repo));
        assert!(engine.runs_git("/somewhere/a/project/worktree"), "a project's worktree is git's by construction");
        assert_eq!(engine.space_folders[&plain], FolderInfo { exists: true, is_repository: false, branch: None });

        assert_eq!(
            engine.open_space_folder_paths(&[space.id]),
            HashSet::from([plain.clone(), repo.clone()]),
            "an open space's folders are watched for agents and shells"
        );
        assert!(engine.open_space_folder_paths(&[]).is_empty(), "a closed space costs nothing");

        let extra = scratch.folder("extra", false);
        engine.add_folders_to_space(&space.id, &[extra.clone(), plain.clone()]);
        assert_eq!(engine.space(&space.id).unwrap().folders, [plain.clone(), repo.clone(), extra.clone()]);
        assert!(engine.space_folders.contains_key(&extra));
        assert!(engine.remove_folder_from_space(&space.id, &repo) && engine.remove_folder_from_space(&space.id, &extra));
        assert!(!engine.remove_folder_from_space(&space.id, &plain), "the last folder stays; removing the space is how it goes");
        assert_eq!(engine.space(&space.id).unwrap().folders, std::slice::from_ref(&plain));
        assert_eq!(scratch.saved()["spaces"][0]["future"], true, "what this build does not know is kept");

        // Off: the spaces are kept for next time, and nothing of theirs is watched.
        engine.update_grotto_settings(|g| g.enabled = false);
        assert!(engine.open_space_folder_paths(&[space.id]).is_empty());
        assert!(!engine.note_space_opened(&space.id, 5.0));
        assert_eq!(engine.spaces().len(), 1);
        engine.update_grotto_settings(|g| g.enabled = true);

        engine.remove_space(&space.id);
        assert!(engine.spaces().is_empty() && engine.space_folders.is_empty());
        assert!(Path::new(&plain).exists(), "forgetting a space never touches its folders");
    }
}

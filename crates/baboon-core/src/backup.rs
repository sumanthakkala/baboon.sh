//! Back Up and Restore: one file that carries this Mac's Baboon to another.
//!
//! The file is one archive (`archive`): the agents' folders under their paths relative to the
//! home folder, and everything made for the backup — the manifest, Baboon's data, the
//! repositories' recipes, the database dumps — under `.baboon-backup/`. This module holds what a
//! backup is made of: the manifest and its parts, home paths moved to another home
//! (`PathRemap`), and which folders and files of the home folder each part takes (`homes`).

use crate::models::PersistedState;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

pub mod archive;
pub mod files;
pub mod postgres;
pub mod recipes;
pub mod run;
pub mod setup;
// macOS's own archiver makes the file (see `platform::BACKS_UP`).
#[cfg(all(test, target_os = "macos"))]
mod tests;

/// What a backup holds, chosen part by part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Section {
    Baboon,
    Secrets,
    Claude,
    Codex,
    Droid,
    Crush,
    Dotfiles,
    Repos,
    Postgres,
}

impl Section {
    pub const ALL: [Section; 9] = [
        Section::Baboon,
        Section::Secrets,
        Section::Claude,
        Section::Codex,
        Section::Droid,
        Section::Crush,
        Section::Dotfiles,
        Section::Repos,
        Section::Postgres,
    ];
    /// The parts that are the agents' own folders, restored by merging into the home folder.
    pub const AGENTS: [Section; 4] = [Section::Claude, Section::Codex, Section::Droid, Section::Crush];

    pub fn title(self) -> &'static str {
        match self {
            Section::Baboon => "Baboon",
            Section::Secrets => "Sign-ins and keys",
            Section::Claude => "Claude Code",
            Section::Codex => "Codex",
            Section::Droid => "Droid",
            Section::Crush => "Crush",
            Section::Dotfiles => "Shell and Git configuration",
            Section::Repos => "Repositories and worktrees",
            Section::Postgres => "Postgres databases",
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            Section::Baboon => "square.grid.2x2",
            Section::Secrets => "key",
            Section::Claude | Section::Codex | Section::Droid | Section::Crush => "text.bubble",
            Section::Dotfiles => "terminal",
            Section::Repos => "point.3.connected.trianglepath.dotted",
            Section::Postgres => "cylinder.split.1x2",
        }
    }
}

/// The two folders a backup reads from and a restore writes into: the home folder (the agents'
/// folders, the configuration files) and Baboon's data folder. Always handed in, so a test
/// points both at disposable folders and a restore never reaches the real ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Places {
    pub home: PathBuf,
    pub data: PathBuf,
}

/// The archive's table of contents, written as its first entry so a restore can say what is in
/// a file — and set up what it needs — before reading the rest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Manifest {
    /// Bumped when a restore from an older build could not read the file correctly.
    pub format: i64,
    pub created_at: String,
    pub app_version: String,
    pub machine: String,
    pub user_name: String,
    /// The home folder on the Mac that made it: every path in the backup is under it, and a
    /// restore under another home moves them there (`PathRemap`).
    pub home: String,
    pub sections: Vec<Section>,
    /// Agent folders and single files, relative to the home folder, as archived.
    pub home_entries: Vec<String>,
    /// SQLite databases inside those folders, copied with SQLite's own backup rather than as
    /// bytes a running app may be halfway through writing; home-relative.
    pub sqlite_snapshots: Vec<String>,
    pub repos: Vec<RepoRecipe>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub postgres: Option<PostgresRecord>,
    pub toolchain: Toolchain,
    /// Baboon's own keychain items, by account. Only in an encrypted backup.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secrets: Option<BTreeMap<String, String>>,
    /// Bytes chosen, before compression: for the restore's free-space check.
    pub uncompressed_bytes: i64,
}

impl Manifest {
    pub const CURRENT_FORMAT: i64 = 1;

    pub fn has_baboon(&self) -> bool {
        self.sections.contains(&Section::Baboon)
    }
}

impl Default for Manifest {
    fn default() -> Manifest {
        Manifest {
            format: Manifest::CURRENT_FORMAT,
            created_at: crate::time::now(),
            app_version: String::new(),
            machine: String::new(),
            user_name: String::new(),
            home: String::new(),
            sections: Vec::new(),
            home_entries: Vec::new(),
            sqlite_snapshots: Vec::new(),
            repos: Vec::new(),
            postgres: None,
            toolchain: Toolchain::default(),
            secrets: None,
            uncompressed_bytes: 0,
        }
    }
}

// MARK: Repositories

/// A repository as it can be rebuilt on another Mac: where it lives, where it comes from, every
/// branch and tag, and — packed into the backup — only what its remotes do not already have:
/// commits not pushed, stashes, and each worktree's uncommitted and untracked files. The rest
/// is fetched again; `node_modules` and build folders are made again by their tools.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RepoRecipe {
    /// Archive folder for this repository's files, under `.baboon-backup/repos/`.
    pub key: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The main checkout's absolute path on the Mac that made the backup.
    pub path: String,
    pub remotes: Vec<Remote>,
    pub branches: Vec<Ref>,
    pub tags: Vec<Ref>,
    pub stashes: Vec<Stash>,
    pub worktrees: Vec<WorktreeRecipe>,
    /// Whether a pack of local-only objects is in the archive (`<key>/objects.pack`).
    pub has_pack: bool,
    pub pack_bytes: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Remote {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Ref {
    pub name: String,
    pub sha: String,
    /// A branch's upstream: `origin` and `refs/heads/main`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_remote: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_merge: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stash {
    pub sha: String,
    pub message: String,
}

/// One worktree of a repository, the main checkout included.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WorktreeRecipe {
    pub path: String,
    pub is_main: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub head: String,
    pub is_locked: bool,
    /// Folder, under the repository's archive folder, holding this worktree's work.
    pub key: String,
    pub has_staged_patch: bool,
    pub has_unstaged_patch: bool,
    /// Untracked and git-ignored `.env*` files, relative to the worktree, copied under
    /// `<key>/files/`.
    pub files: Vec<String>,
    /// Untracked files left out for their size, relative to the worktree, said on restore.
    pub skipped: Vec<String>,
}

// MARK: Postgres

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostgresRecord {
    pub host: String,
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    pub server_version: String,
    pub server_major: i64,
    /// Which install served it — Postgres.app, Homebrew — so setup can offer the same.
    pub install_kind: PostgresInstallKind,
    /// Roles and their settings (`pg_dumpall --globals-only`), restored first.
    pub has_globals: bool,
    pub databases: Vec<PostgresDatabase>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PostgresDatabase {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub bytes: i64,
    /// `pg_dump -Fc` output under `.baboon-backup/postgres/`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PostgresInstallKind {
    PostgresApp,
    Homebrew,
    Other,
}

impl PostgresInstallKind {
    pub fn title(self) -> &'static str {
        match self {
            PostgresInstallKind::PostgresApp => "Postgres.app",
            PostgresInstallKind::Homebrew => "Homebrew",
            PostgresInstallKind::Other => "PostgreSQL",
        }
    }
}

// MARK: The tools a restore needs

/// What the Mac that made the backup worked with, so the one restoring it can be brought level
/// before anything is put back: the command-line tools and how each was installed, Homebrew's
/// packages, npm's global packages, the apps the settings point at, and the Git identity.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Toolchain {
    pub tools: Vec<Tool>,
    pub brew_taps: Vec<String>,
    pub brew_formulae: Vec<String>,
    pub brew_casks: Vec<String>,
    pub npm_globals: Vec<String>,
    /// Apps by bundle name (`Cursor.app`) that this Mac's settings refer to.
    pub apps: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_user_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_user_email: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tool {
    pub name: String,
    pub path: String,
    pub version: String,
}

impl Toolchain {
    pub fn tool(&self, name: &str) -> Option<&Tool> {
        self.tools.iter().find(|tool| tool.name == name)
    }
}

// MARK: Choosing

/// What the backup sheet found to offer: sizes and lists, read off the window's thread.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Catalog {
    pub homes: Vec<CatalogHome>,
    pub baboon_bytes: i64,
    pub dotfiles: Vec<String>,
    pub repos: Vec<RepoCandidate>,
    pub postgres: Option<postgres::Server>,
    pub postgres_problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogHome {
    pub section: Section,
    pub bytes: i64,
    pub files: usize,
    pub detail: String,
}

impl Catalog {
    pub fn home(&self, section: Section) -> Option<&CatalogHome> {
        self.homes.iter().find(|home| home.section == section)
    }
}

/// A repository the backup can take a recipe of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoCandidate {
    pub name: String,
    pub project: Option<String>,
    pub path: String,
    pub worktrees: usize,
}

/// The backup sheet's choices.
#[derive(Debug, Clone)]
pub struct BackupChoice {
    pub sections: HashSet<Section>,
    pub repos: HashSet<String>,
    pub databases: HashSet<String>,
    /// Empty for an unencrypted file.
    pub passphrase: String,
    pub destination: PathBuf,
}

/// The restore sheet's choices.
#[derive(Debug, Clone)]
pub struct RestoreChoice {
    pub sections: HashSet<Section>,
    pub repos: HashSet<String>,
    pub databases: HashSet<String>,
    pub existing_database: ExistingDatabase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExistingDatabase {
    #[default]
    Skip,
    Replace,
    Beside,
}

impl ExistingDatabase {
    pub const ALL: [ExistingDatabase; 3] = [ExistingDatabase::Skip, ExistingDatabase::Replace, ExistingDatabase::Beside];

    pub fn title(self) -> &'static str {
        match self {
            ExistingDatabase::Skip => "Leave it",
            ExistingDatabase::Replace => "Replace it",
            ExistingDatabase::Beside => "Restore beside it (name_restored)",
        }
    }
}

// MARK: Another home

/// Home-folder paths moved from the Mac that made a backup to this one. The same user name
/// gives the same home and nothing moves; another is a prefix swapped in every place a path is
/// written down — the app's state, the agents' settings, the folders Claude Code names after
/// paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathRemap {
    pub from: String,
    pub to: String,
}

impl PathRemap {
    pub fn new(from: &str, to: &str) -> Option<PathRemap> {
        let (from, to) = (from.strip_suffix('/').unwrap_or(from), to.strip_suffix('/').unwrap_or(to));
        (!from.is_empty() && !to.is_empty() && from != to).then(|| PathRemap { from: from.to_string(), to: to.to_string() })
    }

    /// A path under the old home, moved under the new one; any other path as it was.
    pub fn path(&self, path: &str) -> String {
        match path.strip_prefix(&self.from) {
            Some("") => self.to.clone(),
            Some(rest) if rest.starts_with('/') => format!("{}{rest}", self.to),
            _ => path.to_string(),
        }
    }

    /// Every mention of the old home in a text — JSON (slashes escaped or not) and TOML alike —
    /// moved. Only whole path prefixes: `/Users/ann` never matches inside `/Users/anna`.
    pub fn text(&self, text: &str) -> String {
        let mut out = text.to_string();
        let escaped = (self.from.replace('/', "\\/"), self.to.replace('/', "\\/"));
        for (from, to) in [(&self.from, &self.to), (&escaped.0, &escaped.1)] {
            for end in ["/", "\\/", "\"", "'", "\n"] {
                out = out.replace(&format!("{from}{end}"), &format!("{to}{end}"));
            }
        }
        out
    }

    /// A Claude Code project folder (`-Users-ann-Projects-x`, its working directory with every
    /// character other than a letter or digit made a dash) moved to the new home's spelling.
    pub fn claude_folder(&self, name: &str) -> String {
        let old = crate::sessions::claude_project_folder(&self.from);
        let Some(rest) = name.strip_prefix(&old).filter(|rest| rest.is_empty() || rest.starts_with('-')) else { return name.to_string() };
        let moved = format!("{}{rest}", crate::sessions::claude_project_folder(&self.to));
        // A name past the file system's 255 bytes cannot be made: the transcripts keep the old
        // name, where they are kept though not found for the new folder, rather than lost.
        if moved.len() > 255 {
            name.to_string()
        } else {
            moved
        }
    }
}

// MARK: The home folder's parts

/// The parts of a backup that are folders and files under the home folder — the agents' own
/// homes and the shell's and Git's configuration — what is in each and what is left out.
///
/// Left out on purpose: what each tool downloads or makes again by itself (Codex's 2 GB of
/// `packages`, caches, telemetry, temporary folders, a running CLI's pid files), and — unless
/// the backup is taking sign-ins — the files that hold a login. SQLite databases are never
/// copied as bytes: the app that owns one may be halfway through a write, so each is copied
/// with SQLite's own online backup into the staging folder (`snapshot_sqlite`), and the file
/// and its `-wal`/`-shm` are left out of the walk.
pub mod homes {
    use super::*;

    pub struct Part {
        pub section: Section,
        /// Home-relative folders and files.
        pub paths: &'static [&'static str],
        /// Home-relative paths never taken: rebuilt by the tool, or meaningless elsewhere.
        pub skip: &'static [&'static str],
        /// Home-relative paths taken only with sign-ins.
        pub secret: &'static [&'static str],
    }

    pub const PARTS: [Part; 5] = [
        Part {
            section: Section::Claude,
            paths: &[".claude", ".claude.json", ".config/claude"],
            skip: &[
                ".claude/cache",
                ".claude/telemetry",
                ".claude/statsig",
                ".claude/shell-snapshots",
                ".claude/paste-cache",
                ".claude/debug",
                ".claude/ide",
                ".claude/daemon",
                ".claude/sessions",
                ".claude/.DS_Store",
            ],
            secret: &[".claude/.credentials.json"],
        },
        Part {
            section: Section::Codex,
            paths: &[".codex"],
            skip: &[
                ".codex/packages",
                ".codex/.tmp",
                ".codex/tmp",
                ".codex/cache",
                ".codex/vendor_imports",
                ".codex/log",
                ".codex/logs_2.sqlite",
                ".codex/computer-use",
            ],
            secret: &[".codex/auth.json"],
        },
        Part {
            section: Section::Droid,
            paths: &[".factory"],
            skip: &[".factory/bin", ".factory/cache", ".factory/background-processes.json"],
            secret: &[".factory/auth.v2.loginkeychain", ".factory/auth.json", ".factory/auth.encrypted"],
        },
        Part { section: Section::Crush, paths: &[".local/share/crush", ".config/crush"], skip: &[], secret: &[] },
        Part {
            section: Section::Dotfiles,
            paths: &[
                ".gitconfig",
                ".gitignore_global",
                ".gitignore",
                ".config/git",
                ".zshrc",
                ".zprofile",
                ".zshenv",
                ".bashrc",
                ".bash_profile",
                ".profile",
                ".config/gh/config.yml",
                ".ssh",
                ".config/gh/hosts.yml",
                ".npmrc",
                ".netrc",
            ],
            skip: &[".ssh/agent", ".ssh/sockets"],
            secret: &[".ssh", ".config/gh/hosts.yml", ".npmrc", ".netrc"],
        },
    ];

    pub fn part(section: Section) -> Option<&'static Part> {
        PARTS.iter().find(|part| part.section == section)
    }

    pub const SQLITE_EXTENSIONS: [&str; 3] = ["sqlite", "sqlite3", "db"];
    const SQLITE_COMPANIONS: [&str; 3] = ["-wal", "-shm", "-journal"];

    pub(crate) fn under(relative: &str, prefix: &str) -> bool {
        relative.strip_prefix(prefix).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }

    /// Whether a home-relative path is left out of `part`: skipped, a sign-in without
    /// sign-ins, or a SQLite file taken by snapshot instead.
    pub fn excludes(relative: &str, part: &Part, secrets: bool, snapshots: &HashSet<String>) -> bool {
        if part.skip.iter().any(|prefix| under(relative, prefix)) {
            return true;
        }
        if !secrets && part.secret.iter().any(|prefix| under(relative, prefix)) {
            return true;
        }
        snapshots.contains(relative)
            || SQLITE_COMPANIONS.iter().any(|suffix| relative.strip_suffix(suffix).is_some_and(|database| snapshots.contains(database)))
    }

    /// Which part a home-relative path of a backup belongs to.
    pub fn section_of(relative: &str) -> Option<Section> {
        // Longest match first: `.config/gh/hosts.yml` before `.config`.
        PARTS
            .iter()
            .flat_map(|part| part.paths.iter().map(move |path| (part.section, *path)))
            .filter(|(_, path)| under(relative, path))
            .max_by_key(|(_, path)| path.len())
            .map(|(section, _)| section)
    }

    /// What a part holds on this Mac: bytes, files, and the SQLite databases in it
    /// (home-relative). Paths that do not exist are simply absent.
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct Measure {
        pub bytes: i64,
        pub files: usize,
        pub present: Vec<String>,
        pub sqlite: Vec<String>,
    }

    pub fn measure(part: &Part, home: &Path, secrets: bool) -> Measure {
        let none = HashSet::new();
        let mut result = Measure::default();
        for path in part.paths {
            let at = home.join(path);
            let Ok(info) = std::fs::metadata(&at) else { continue };
            if excludes(path, part, secrets, &none) {
                continue;
            }
            result.present.push(path.to_string());
            if !info.is_dir() {
                result.files += 1;
                result.bytes += info.len() as i64;
                continue;
            }
            walk(&at, path, &mut |relative, item, info| {
                if excludes(relative, part, secrets, &none) {
                    return false;
                }
                if info.is_file() {
                    result.files += 1;
                    result.bytes += info.len() as i64;
                    let extension = item.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                    if SQLITE_EXTENSIONS.contains(&extension.as_str()) && is_sqlite(item) {
                        result.sqlite.push(relative.to_string());
                    }
                }
                true
            });
        }
        result
    }

    /// Every entry under `folder`, links not followed, names in order; `visit` is given the
    /// path relative to where `prefix` starts and answers whether to go into a folder.
    pub(crate) fn walk(folder: &Path, prefix: &str, visit: &mut dyn FnMut(&str, &Path, &std::fs::Metadata) -> bool) {
        let Ok(items) = std::fs::read_dir(folder) else { return };
        let mut names: Vec<_> = items.flatten().map(|item| item.file_name()).collect();
        names.sort();
        for name in names {
            let item = folder.join(&name);
            let Ok(info) = std::fs::symlink_metadata(&item) else { continue };
            let relative = format!("{prefix}/{}", name.to_string_lossy());
            if visit(&relative, &item, &info) && info.is_dir() {
                walk(&item, &relative, visit);
            }
        }
    }

    /// The first sixteen bytes of every SQLite 3 database.
    pub fn is_sqlite(file: &Path) -> bool {
        use std::io::Read;
        let mut head = [0u8; 16];
        std::fs::File::open(file).and_then(|mut file| file.read_exact(&mut head)).is_ok() && &head == b"SQLite format 3\0"
    }

    /// A consistent copy of the database at `source`, made by SQLite while the owning app may be
    /// writing (`.backup` takes the database's own locks). Fails, and the caller says so, when
    /// the database cannot be read.
    pub fn snapshot_sqlite(source: &Path, destination: &Path) -> Result<(), String> {
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let _ = std::fs::remove_file(destination);
        let command = format!(".backup '{}'", destination.to_string_lossy().replace('\'', "''"));
        let result = crate::shell::run(
            "/usr/bin/sqlite3",
            &["-readonly", &source.to_string_lossy(), &command],
            None,
            std::time::Duration::from_secs(900),
        )
        .map_err(|e| e.to_string())?;
        if result.ok() {
            Ok(())
        } else {
            Err(format!("sqlite3 .backup: {}", result.output().trim()))
        }
    }

    /// The configuration files that are present, home-relative, for the sheet's list.
    pub fn present_dotfiles(home: &Path, secrets: bool) -> Vec<String> {
        part(Section::Dotfiles).map(|part| measure(part, home, secrets).present).unwrap_or_default()
    }

    /// Baboon's data folder as a backup carries it: the state as the app holds it now (not the
    /// file, which may be up to a save behind), the stash, the usage cache. Not the socket, the
    /// hang reports, the scratch folder, the process ties (process ids mean nothing on another
    /// Mac), or an earlier restore's leftovers.
    pub fn copy_baboon_data(source: &Path, target: &Path, state: &PersistedState) -> Result<usize, String> {
        use crate::persistence::{BEFORE_RESTORE_PREFIX, PENDING_RESTORE_NAME};
        std::fs::create_dir_all(target).map_err(|e| e.to_string())?;
        let left = ["baboon.sock", "hangs", "commit-message", "session-ties.json", "state.json", PENDING_RESTORE_NAME];
        let mut names: Vec<String> = std::fs::read_dir(source)
            .map(|items| items.flatten().map(|item| item.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        names.sort();
        let mut count = 0;
        for name in names {
            if left.contains(&name.as_str())
                || name.starts_with(BEFORE_RESTORE_PREFIX)
                || name.starts_with("state.json.")
                || name.starts_with('.')
            {
                continue;
            }
            copy_tree(&source.join(&name), &target.join(&name)).map_err(|e| format!("{name}: {e}"))?;
            count += 1;
        }
        crate::persistence::save(target, state)?;
        Ok(count + 1)
    }

    /// The restored data folder, made ready for the next launch
    /// (`persistence::apply_pending_restore`): paths moved under this Mac's home, and the state
    /// checked to decode — a file the app could not read would start it empty.
    pub fn stage_baboon_restore(source: &Path, pending: &Path, remap: Option<&PathRemap>) -> Result<(), String> {
        let state = source.join("state.json");
        let text = std::fs::read_to_string(&state).map_err(|_| archive::Failure::NotABackup.to_string())?;
        let text = remap.map(|remap| remap.text(&text)).unwrap_or(text);
        if serde_json::from_str::<PersistedState>(&text).is_err() {
            return Err("The backup's Baboon state could not be read by this version of Baboon.".into());
        }
        let _ = std::fs::remove_dir_all(pending);
        if let Some(parent) = pending.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        if std::fs::rename(source, pending).is_err() {
            copy_tree(source, pending).map_err(|e| e.to_string())?;
            let _ = std::fs::remove_dir_all(source);
        }
        std::fs::write(pending.join("state.json"), text).map_err(|e| e.to_string())
    }

    pub fn directory_size(folder: &Path) -> i64 {
        let mut total = 0;
        walk(folder, "", &mut |_, _, info| {
            if info.is_file() {
                total += info.len() as i64;
            }
            true
        });
        total
    }

    /// A file, a link or a whole folder copied; a link stays a link.
    pub(crate) fn copy_tree(source: &Path, target: &Path) -> std::io::Result<()> {
        let info = std::fs::symlink_metadata(source)?;
        if info.file_type().is_symlink() {
            std::os::unix::fs::symlink(std::fs::read_link(source)?, target)
        } else if info.is_dir() {
            std::fs::create_dir_all(target)?;
            for item in std::fs::read_dir(source)? {
                let item = item?;
                copy_tree(&item.path(), &target.join(item.file_name()))?;
            }
            Ok(())
        } else if info.is_file() {
            std::fs::copy(source, target).map(|_| ())
        } else {
            // A socket or a pipe is a live thing, not data.
            Ok(())
        }
    }
}

/// A size as the sheets say it: "1.2 GB", "340 MB", "12 bytes".
pub fn bytes_short(bytes: i64) -> String {
    let units = ["bytes", "KB", "MB", "GB", "TB"];
    let mut value = bytes.max(0) as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < units.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    match unit {
        0 => format!("{} bytes", value as i64),
        _ if value < 10.0 => format!("{value:.1} {}", units[unit]),
        _ => format!("{value:.0} {}", units[unit]),
    }
}

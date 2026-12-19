//! Backing up and restoring, step by step: every step logged, a stop honoured at each step and
//! inside the archive's own walk. Everything here blocks — files, git, the archive tools — so
//! the window runs it on a worker and is told of each change through the observer.
//!
//! A restore first sets nothing up by itself (`setup::checks` says what is missing), then puts
//! back the chosen parts. Baboon's own data cannot be written under the running app, which
//! saves its state again as it quits: it waits in `Pending Restore` for the next launch.

use super::archive::{self, Cancel, Source};
use super::postgres::{self, Problem, Server};
use super::{bytes_short, files, homes, recipes, setup};
use super::{
    BackupChoice, Catalog, CatalogHome, ExistingDatabase, Manifest, PathRemap, Places, PostgresRecord, RepoCandidate, RestoreChoice,
    Section, Toolchain,
};
use crate::engine::{Engine, Step, StepStatus};
use crate::secrets::{self, Secrets};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

/// What is asked of the Mac itself rather than of files: its tools and its Postgres. The app
/// asks the real ones; a test hands in what it wants found.
pub struct Machine<'a> {
    pub capture: Box<dyn Fn(Vec<String>) -> Toolchain + 'a>,
    pub postgres: Box<dyn Fn(u16) -> Result<Server, Problem> + 'a>,
}

impl<'a> Machine<'a> {
    pub fn real(home: &'a Path) -> Machine<'a> {
        Machine {
            capture: Box::new(move |apps| setup::capture(apps, home)),
            postgres: Box::new(|port| postgres::discover(postgres::DEFAULT_HOST, port)),
        }
    }

    /// A Mac with nothing recorded and no Postgres.
    pub fn bare() -> Machine<'static> {
        Machine { capture: Box::new(|apps| Toolchain { apps, ..Default::default() }), postgres: Box::new(|_| Err(Problem::NoTools)) }
    }
}

/// Told the steps each time one changes.
pub type Observer<'a> = &'a mut dyn FnMut(&[Step]);

/// What the sheet offers once an operation has ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finish {
    /// Reveal the backup file.
    ShowInFinder(PathBuf),
    /// Quit and reopen with the restored pods, tabs and settings.
    Relaunch,
}

/// An operation as it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub title: String,
    pub done_title: String,
    pub subject: String,
    pub steps: Vec<Step>,
    pub finish: Option<Finish>,
}

impl Report {
    pub fn has_failures(&self) -> bool {
        self.steps.iter().any(Step::is_failed)
    }

    /// Every step with its state and what it said, for a failure's message.
    pub fn transcript(&self) -> String {
        self.steps.iter().map(|step| format!("{}: {:?} {}", step.title, step.status, step.log.join(" | "))).collect::<Vec<_>>().join("\n")
    }
}

struct Log<'a> {
    steps: Vec<Step>,
    cancel: Cancel,
    observer: Option<Observer<'a>>,
}

impl<'a> Log<'a> {
    fn new(titles: Vec<String>, cancel: &Cancel, observer: Option<Observer<'a>>) -> Log<'a> {
        let mut log = Log { steps: titles.into_iter().map(Step::new).collect(), cancel: cancel.clone(), observer };
        log.tell();
        log
    }

    fn tell(&mut self) {
        if let Some(observer) = self.observer.as_mut() {
            observer(&self.steps);
        }
    }

    fn step(&mut self, index: usize, status: StepStatus) {
        if let StepStatus::Failed(message) = &status {
            self.steps[index].log.push(message.clone());
        }
        self.steps[index].status = status;
        self.tell();
    }

    fn done(&mut self, index: usize) {
        self.step(index, StepStatus::Done);
    }

    fn fail(&mut self, index: usize, message: impl Into<String>) {
        self.step(index, StepStatus::Failed(message.into()));
    }

    /// Done, or failed with what `problems` came to.
    fn settle(&mut self, index: usize, problems: usize, what: &str) {
        if self.cancel.is_set() {
            self.fail(index, "Aborted");
        } else if problems == 0 {
            self.done(index);
        } else {
            self.fail(index, format!("{problems} {what}"));
        }
    }

    fn say(&mut self, index: usize, line: impl Into<String>) {
        self.steps[index].log.push(line.into());
        self.tell();
    }

    fn index(&self, prefix: &str) -> Option<usize> {
        self.steps.iter().position(|step| step.title.starts_with(prefix))
    }

    /// The step to run now, unless the operation was stopped: then it is marked and skipped.
    fn begin(&mut self, prefix: &str) -> Option<usize> {
        let index = self.index(prefix)?;
        if self.cancel.is_set() {
            self.fail(index, "Aborted");
            return None;
        }
        self.step(index, StepStatus::Running);
        Some(index)
    }
}

/// A folder for the operation's own files beside `folder` — on its volume, so that what is
/// made there moves into place by a rename — removed when dropped.
struct Staging(PathBuf);

impl Staging {
    fn beside(folder: &Path, what: &str) -> Result<Staging, String> {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
        let unique = uuid::Uuid::new_v4().simple().to_string();
        let staging = folder.join(format!(".baboon-{what}-{}-{}", std::process::id(), &unique[..8]));
        std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
        Ok(Staging(staging))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

fn computer_name() -> String {
    crate::shell::run("/usr/sbin/scutil", &["--get", "ComputerName"], None, std::time::Duration::from_secs(5))
        .map(|answer| answer.stdout.trim().to_string())
        .unwrap_or_default()
}

impl Engine {
    // MARK: What there is to back up

    pub fn backup_catalog(&self, places: &Places, machine: &Machine) -> Catalog {
        let home = &places.home;
        let mut catalog = Catalog::default();
        for part in homes::PARTS.iter().filter(|part| part.section != Section::Dotfiles) {
            let measured = homes::measure(part, home, true);
            if measured.files == 0 {
                continue;
            }
            let detail = match part.section {
                Section::Claude => {
                    let folders = std::fs::read_dir(home.join(".claude/projects")).map(|items| items.count()).unwrap_or(0);
                    format!("Transcripts of {folders} folders, memory, settings, skills and plugins")
                }
                Section::Codex => "Sessions, settings, history and plugins".to_string(),
                _ => "Sessions and settings".to_string(),
            };
            catalog.homes.push(CatalogHome { section: part.section, bytes: measured.bytes, files: measured.files, detail });
        }
        catalog.dotfiles = homes::present_dotfiles(home, true);
        catalog.baboon_bytes = homes::directory_size(&places.data);
        for project in &self.state.projects {
            let root = Path::new(&project.root_path);
            for name in crate::git::discover_repos(root, &project.worktrees_suffix).unwrap_or_default() {
                let path = root.join(&name).to_string_lossy().into_owned();
                let worktrees = crate::git::list_worktrees(&path, &name).map(|worktrees| worktrees.len()).unwrap_or(1);
                catalog.repos.push(RepoCandidate { name, project: Some(project.name.clone()), path, worktrees });
            }
        }
        match (machine.postgres)(postgres::DEFAULT_PORT) {
            Ok(server) => catalog.postgres = Some(server),
            Err(problem) => catalog.postgres_problem = Some(problem.message()),
        }
        catalog
    }

    // MARK: Backing up

    #[allow(clippy::too_many_arguments)]
    pub fn run_backup(
        &mut self,
        choice: &BackupChoice,
        catalog: &Catalog,
        places: &Places,
        secrets: &dyn Secrets,
        machine: &Machine,
        cancel: &Cancel,
        observer: Option<Observer>,
    ) -> Report {
        let sections = &choice.sections;
        let home_sections: Vec<Section> =
            homes::PARTS.iter().map(|part| part.section).filter(|section| sections.contains(section)).collect();
        let destination_name = choice.destination.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let mut titles = vec!["Tools on this Mac".to_string()];
        if sections.contains(&Section::Baboon) {
            titles.push("Baboon — pods, tabs, settings and chats".into());
        }
        if !home_sections.is_empty() {
            titles.push("Agent sessions and configuration".into());
        }
        if sections.contains(&Section::Repos) && !choice.repos.is_empty() {
            titles.push("Repositories and worktrees".into());
        }
        if sections.contains(&Section::Postgres) && !choice.databases.is_empty() {
            titles.push("Postgres databases".into());
        }
        titles.push(format!("Writing {destination_name}"));
        let mut log = Log::new(titles, cancel, observer);
        let report = |log: Log, finish: Option<Finish>| Report {
            title: "Backing up".into(),
            done_title: "Backup written".into(),
            subject: choice.destination.to_string_lossy().into_owned(),
            steps: log.steps,
            finish,
        };

        let home = &places.home;
        let with_secrets = sections.contains(&Section::Secrets) && !choice.passphrase.is_empty();
        let staging = match Staging::beside(choice.destination.parent().unwrap_or(Path::new("/")), "backup") {
            Ok(staging) => staging,
            Err(error) => {
                log.fail(0, format!("No room to prepare the backup: {error}"));
                return report(log, None);
            }
        };
        let manifest_root = staging.0.join("manifest");
        let data_root = staging.0.join("data");
        let meta = data_root.join(".baboon-backup");
        let _ = std::fs::create_dir_all(manifest_root.join(".baboon-backup"));
        let _ = std::fs::create_dir_all(&meta);

        let mut manifest = Manifest {
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            machine: computer_name(),
            user_name: std::env::var("USER").unwrap_or_default(),
            home: home.to_string_lossy().into_owned(),
            ..Default::default()
        };

        // Tools: always, and small. What the restoring Mac checks itself against.
        if let Some(i) = log.begin("Tools") {
            let cursor = self
                .state
                .extra
                .get("settings")
                .and_then(|settings| settings["cursorAppPath"].as_str())
                .unwrap_or("/Applications/Cursor.app")
                .to_string();
            let mut apps: HashSet<String> = HashSet::from([file_name(&cursor)]);
            apps.extend(self.docked_apps_settings().apps.iter().map(|app| file_name(&app.path)));
            if sections.contains(&Section::Postgres)
                && catalog.postgres.as_ref().is_some_and(|server| server.install_kind == super::PostgresInstallKind::PostgresApp)
            {
                apps.insert("Postgres.app".into());
            }
            let mut apps: Vec<String> = apps.into_iter().filter(|app| !app.is_empty()).collect();
            apps.sort();
            manifest.toolchain = (machine.capture)(apps);
            let chain = &manifest.toolchain;
            log.say(i, chain.tools.iter().map(|tool| format!("{} {}", tool.name, tool.version)).collect::<Vec<_>>().join(" · "));
            if !chain.brew_formulae.is_empty() || !chain.brew_casks.is_empty() {
                log.say(i, format!("Homebrew: {} formulae, {} casks", chain.brew_formulae.len(), chain.brew_casks.len()));
            }
            if !chain.npm_globals.is_empty() {
                log.say(i, format!("npm globals: {}", chain.npm_globals.join(", ")));
            }
            log.done(i);
        }

        if let Some(i) = log.begin("Baboon") {
            match homes::copy_baboon_data(&places.data, &meta.join("baboon"), &self.state) {
                Ok(count) => {
                    manifest.sections.push(Section::Baboon);
                    log.say(i, format!("{} project(s), {} pod(s), {count} file(s)", self.state.projects.len(), self.state.pods.len()));
                    if with_secrets {
                        let found: BTreeMap<String, String> = [secrets::LINEAR_ACCOUNT, secrets::JIRA_ACCOUNT, secrets::GITHUB_ACCOUNT]
                            .iter()
                            .filter_map(|account| Some((account.to_string(), secrets.get(account)?)))
                            .collect();
                        let said = if found.is_empty() {
                            "No tokens saved in Settings".to_string()
                        } else {
                            format!("Tokens: {}", found.keys().cloned().collect::<Vec<_>>().join(", "))
                        };
                        manifest.secrets = Some(found);
                        manifest.sections.push(Section::Secrets);
                        log.say(i, said);
                    }
                    log.done(i);
                }
                Err(error) => log.fail(i, error),
            }
        }

        let mut sources = vec![Source::new(&manifest_root, ".baboon-backup"), Source::new(&data_root, ".baboon-backup")];
        if let Some(i) = log.begin("Agent") {
            let home_files = meta.join("home");
            for section in &home_sections {
                let Some(part) = homes::part(*section) else { continue };
                let measured = homes::measure(part, home, with_secrets);
                if measured.present.is_empty() {
                    continue;
                }
                let mut snapshots = HashSet::new();
                for database in &measured.sqlite {
                    match homes::snapshot_sqlite(&home.join(database), &home_files.join(database)) {
                        Ok(()) => drop(snapshots.insert(database.clone())),
                        Err(error) => log.say(i, format!("⚠︎ {database}: {error} — copied as it is")),
                    }
                }
                for path in &measured.present {
                    if home.join(path).is_dir() {
                        let taken = snapshots.clone();
                        sources.push(Source::excluding(home, path, move |relative| homes::excludes(relative, part, with_secrets, &taken)));
                    } else {
                        let target = home_files.join(path);
                        let _ = target.parent().map(std::fs::create_dir_all);
                        let _ = std::fs::copy(home.join(path), target);
                    }
                }
                manifest.home_entries.extend(measured.present.iter().cloned());
                let mut taken: Vec<String> = snapshots.iter().cloned().collect();
                taken.sort();
                manifest.sqlite_snapshots.extend(taken);
                manifest.sections.push(*section);
                manifest.uncompressed_bytes += measured.bytes;
                let databases = if snapshots.is_empty() { String::new() } else { format!(", {} database(s) snapshotted", snapshots.len()) };
                log.say(i, format!("{}: {} files, {}{databases}", section.title(), measured.files, bytes_short(measured.bytes)));
            }
            log.done(i);
        }

        if let Some(i) = log.begin("Repositories") {
            let folder = meta.join("repos");
            let mut problems = 0;
            for (n, candidate) in catalog.repos.iter().filter(|candidate| choice.repos.contains(&candidate.path)).enumerate() {
                if cancel.is_set() {
                    break;
                }
                let key = format!("{n:03}-{}", candidate.name.replace('/', "-"));
                let mut lines = Vec::new();
                let taken =
                    recipes::take(&candidate.name, candidate.project.as_deref(), &candidate.path, &key, &folder.join(&key), &mut |line| {
                        lines.push(line.to_string())
                    });
                for line in lines {
                    log.say(i, line);
                }
                match taken {
                    Ok(recipe) => {
                        let work = recipe
                            .worktrees
                            .iter()
                            .filter(|worktree| worktree.has_staged_patch || worktree.has_unstaged_patch || !worktree.files.is_empty())
                            .count();
                        let mut line =
                            format!("{}: {} branches, {} worktree(s)", candidate.name, recipe.branches.len(), recipe.worktrees.len());
                        if work > 0 {
                            line += &format!(", uncommitted work in {work}");
                        }
                        if !recipe.stashes.is_empty() {
                            line += &format!(", {} stash(es)", recipe.stashes.len());
                        }
                        if recipe.has_pack {
                            line += &format!(", {} not on any remote", bytes_short(recipe.pack_bytes));
                        }
                        log.say(i, line);
                        manifest.repos.push(recipe);
                    }
                    Err(error) => {
                        problems += 1;
                        log.say(i, format!("⚠︎ {}: {error}", candidate.name));
                    }
                }
            }
            if !manifest.repos.is_empty() {
                manifest.sections.push(Section::Repos);
            }
            log.settle(i, problems, "repository(ies) could not be read");
        }

        if let Some(i) = log.begin("Postgres") {
            match &catalog.postgres {
                None => log.fail(i, catalog.postgres_problem.clone().unwrap_or_else(|| "No Postgres server".into())),
                Some(server) => {
                    let folder = meta.join("postgres");
                    let _ = std::fs::create_dir_all(&folder);
                    let mut record = PostgresRecord {
                        host: server.host.clone(),
                        port: server.port,
                        user: server.user.clone(),
                        server_version: server.version.clone(),
                        server_major: server.major,
                        install_kind: server.install_kind,
                        has_globals: false,
                        databases: Vec::new(),
                    };
                    match postgres::dump_globals(server, &folder.join("globals.sql")) {
                        Ok(()) => record.has_globals = true,
                        Err(error) => log.say(i, format!("⚠︎ roles: {error}")),
                    }
                    let mut problems = 0;
                    for database in server.databases.iter().filter(|database| choice.databases.contains(&database.name)) {
                        if cancel.is_set() {
                            break;
                        }
                        log.say(i, format!("Dumping {} ({})…", database.name, bytes_short(database.bytes)));
                        let file = format!("{}.dump", database.name);
                        match postgres::dump(&database.name, server, &folder.join(&file)) {
                            Ok(()) => {
                                manifest.uncompressed_bytes += database.bytes;
                                record.databases.push(super::PostgresDatabase { file: Some(file), ..database.clone() });
                            }
                            Err(error) => {
                                problems += 1;
                                log.say(i, format!("⚠︎ {}: {error}", database.name));
                            }
                        }
                    }
                    log.say(
                        i,
                        format!(
                            "{} database(s) from PostgreSQL {}, dumped with {}/pg_dump",
                            record.databases.len(),
                            server.version,
                            server.bin_directory
                        ),
                    );
                    manifest.postgres = Some(record);
                    manifest.sections.push(Section::Postgres);
                    log.settle(i, problems, "database(s) could not be dumped");
                }
            }
        }

        let mut finish = None;
        if let Some(w) = log.begin("Writing") {
            let written = (|| -> Result<u64, String> {
                let text = crate::json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
                std::fs::write(manifest_root.join(archive::MANIFEST_PATH), text).map_err(|e| e.to_string())?;
                archive::write(&sources, &choice.destination, &choice.passphrase, cancel, |_| {}).map_err(|failure| failure.to_string())?;
                Ok(std::fs::metadata(&choice.destination).map(|info| info.len()).unwrap_or(0))
            })();
            log.say(
                w,
                if choice.passphrase.is_empty() { "Not encrypted" } else { "Encrypted with your passphrase (AES, key from PBKDF2-SHA256)" },
            );
            // Read back what a restore reads first: the file opens, and with this passphrase.
            let checked = written.and_then(|size| {
                archive::read_manifest(&choice.destination, &choice.passphrase).map(|_| size).map_err(|failure| failure.to_string())
            });
            match checked {
                Ok(size) => {
                    log.say(w, format!("{} written", bytes_short(size as i64)));
                    log.say(w, format!("Checked: the file opens and lists {} part(s)", manifest.sections.len()));
                    log.done(w);
                    finish = Some(Finish::ShowInFinder(choice.destination.clone()));
                }
                Err(error) => log.fail(w, error),
            }
        }
        report(log, finish)
    }
}

// MARK: Restoring

/// What a backup file holds, read before anything is unpacked.
pub fn read_backup(file: &Path, passphrase: &str) -> Result<Manifest, archive::Failure> {
    archive::read_manifest(file, passphrase)
}

/// Puts the chosen parts of a backup back. When Baboon's own data is among them the report
/// offers a relaunch; otherwise the caller rescans, as after any operation.
#[allow(clippy::too_many_arguments)]
pub fn run_restore(
    file: &Path,
    passphrase: &str,
    manifest: &Manifest,
    choice: &RestoreChoice,
    places: &Places,
    secrets: &dyn Secrets,
    machine: &Machine,
    cancel: &Cancel,
    observer: Option<Observer>,
) -> Report {
    let sections: HashSet<Section> = choice.sections.iter().copied().filter(|section| manifest.sections.contains(section)).collect();
    let agent_sections: Vec<Section> = Section::AGENTS.iter().copied().filter(|section| sections.contains(section)).collect();
    let repos: Vec<&super::RepoRecipe> = manifest.repos.iter().filter(|repo| choice.repos.contains(&repo.path)).collect();
    let databases: Vec<&super::PostgresDatabase> = manifest
        .postgres
        .iter()
        .flat_map(|record| &record.databases)
        .filter(|database| choice.databases.contains(&database.name))
        .collect();
    let mut titles = vec!["Unpacking".to_string()];
    if sections.contains(&Section::Dotfiles) {
        titles.push("Shell and Git configuration".into());
    }
    if !agent_sections.is_empty() {
        titles.push("Agent sessions and settings".into());
    }
    if sections.contains(&Section::Repos) && !repos.is_empty() {
        titles.push("Repositories and worktrees".into());
    }
    if sections.contains(&Section::Postgres) && !databases.is_empty() {
        titles.push("Postgres databases".into());
    }
    if sections.contains(&Section::Secrets) && manifest.secrets.as_ref().is_some_and(|secrets| !secrets.is_empty()) {
        titles.push("Sign-ins".into());
    }
    if sections.contains(&Section::Baboon) {
        titles.push("Baboon — pods, tabs, settings and chats".into());
    }
    let mut log = Log::new(titles, cancel, observer);
    let report = |log: Log, finish: Option<Finish>| Report {
        title: "Restoring".into(),
        done_title: "Restored".into(),
        subject: file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
        steps: log.steps,
        finish,
    };

    let home = &places.home;
    let home_text = home.to_string_lossy().into_owned();
    let remap = PathRemap::new(&manifest.home, &home_text);
    let remap = remap.as_ref();
    let staging = match Staging::beside(home, "restore") {
        Ok(staging) => staging,
        Err(error) => {
            log.fail(0, error);
            return report(log, None);
        }
    };
    let staged = &staging.0;

    // Unpack only the chosen parts.
    let mut roots = vec![archive::MANIFEST_PATH.to_string()];
    if sections.contains(&Section::Baboon) {
        roots.push(".baboon-backup/baboon".into());
    }
    roots.extend(repos.iter().map(|repo| format!(".baboon-backup/repos/{}", repo.key)));
    if !databases.is_empty() {
        roots.extend(databases.iter().filter_map(|database| database.file.as_ref().map(|file| format!(".baboon-backup/postgres/{file}"))));
        roots.push(".baboon-backup/postgres/globals.sql".into());
    }
    let home_chosen: Vec<String> = manifest
        .home_entries
        .iter()
        .filter(|entry| homes::section_of(entry).is_some_and(|section| sections.contains(&section)))
        .cloned()
        .collect();
    roots.extend(home_chosen.iter().cloned());
    roots.extend(home_chosen.iter().map(|entry| format!(".baboon-backup/home/{entry}")));
    // Without sign-ins, the login files inside the chosen folders stay in the archive.
    let mut left: Vec<String> = Vec::new();
    if !sections.contains(&Section::Secrets) {
        for secret in homes::PARTS.iter().flat_map(|part| part.secret) {
            left.push(secret.to_string());
            left.push(format!(".baboon-backup/home/{secret}"));
        }
    }
    if let Some(i) = log.begin("Unpacking") {
        if remap.is_some() {
            log.say(i, format!("Made under {}; restoring under {home_text}, with paths moved", manifest.home));
        }
        match archive::extract(file, passphrase, staged, cancel, &roots, &left) {
            Ok(count) => {
                log.say(i, format!("{count} entries"));
                log.done(i);
            }
            Err(failure) => {
                log.fail(i, failure.to_string());
                for later in 1..log.steps.len() {
                    log.fail(later, "Not restored: the backup could not be unpacked");
                }
                return report(log, None);
            }
        }
    }
    let meta = staged.join(".baboon-backup");
    let home_files = meta.join("home");
    let of = |section: Section, entries: &[String]| -> Vec<String> {
        entries.iter().filter(|entry| homes::section_of(entry) == Some(section)).cloned().collect()
    };
    // What was archived in place, then the single files and snapshots staged for the backup.
    let merge = |paths: &[String], configuration: bool| {
        let mut stats = files::merge(paths, staged, home, remap, configuration, cancel);
        stats.add(files::merge(paths, &home_files, home, remap, configuration, cancel));
        stats
    };

    if let Some(i) = log.begin("Shell") {
        let stats = merge(&of(Section::Dotfiles, &home_chosen), true);
        let beside = if stats.replaced > 0 { " (this Mac's copies kept beside them as .before-baboon-restore)" } else { "" };
        log.say(i, format!("{}{beside}", stats.summary()));
        for failure in stats.failed.iter().take(5) {
            log.say(i, format!("⚠︎ {failure}"));
        }
        if stats.failed.is_empty() {
            log.done(i)
        } else {
            log.fail(i, format!("{} file(s) not placed", stats.failed.len()))
        }
    }
    // The Git identity, when this Mac has none: commits made in the restored worktrees should
    // carry the same name.
    if sections.contains(&Section::Repos) || sections.contains(&Section::Dotfiles) {
        for (key, value) in [("user.name", &manifest.toolchain.git_user_name), ("user.email", &manifest.toolchain.git_user_email)] {
            if let (Some(value), None) = (value, setup::git_identity(key, home)) {
                let at = format!("HOME={home_text}");
                let _ = crate::shell::run(
                    "/usr/bin/env",
                    &[&at, "git", "config", "--global", key, value],
                    None,
                    std::time::Duration::from_secs(10),
                );
            }
        }
    }

    if let Some(i) = log.begin("Agent") {
        let mut problems = 0;
        for section in &agent_sections {
            // The databases first, each with its old write-ahead log removed, and out of the
            // way of the merge below, which would place one by date alone.
            let mut placed = 0;
            for database in of(*section, &manifest.sqlite_snapshots) {
                if files::place_sqlite(&home_files.join(&database), &database, home, remap) {
                    placed += 1;
                } else {
                    let _ = std::fs::remove_file(home_files.join(&database));
                }
            }
            let stats = merge(&of(*section, &home_chosen), false);
            let databases = if placed > 0 { format!(", {placed} database(s)") } else { String::new() };
            log.say(i, format!("{}: {}{databases}", section.title(), stats.summary()));
            for failure in stats.failed.iter().take(3) {
                log.say(i, format!("⚠︎ {failure}"));
            }
            problems += stats.failed.len();
        }
        if problems == 0 {
            log.done(i)
        } else {
            log.fail(i, format!("{problems} file(s) not placed"))
        }
    }

    if let Some(i) = log.begin("Repositories") {
        let mut problems = 0;
        for recipe in &repos {
            if cancel.is_set() {
                break;
            }
            let mut lines = Vec::new();
            let outcome = recipes::restore(recipe, &meta.join("repos").join(&recipe.key), remap, &mut |line| {
                lines.push(format!("{}: {line}", recipe.name))
            });
            for line in lines {
                log.say(i, line);
            }
            problems += usize::from(!outcome.problems.is_empty());
        }
        log.settle(i, problems, "repository(ies) restored with problems — see above");
    }

    if let (Some(record), Some(i)) = (&manifest.postgres, log.index("Postgres")) {
        if log.begin("Postgres").is_some() {
            match (machine.postgres)(record.port) {
                Err(problem) => log.fail(i, format!("Not restored: {}", problem.message())),
                Ok(server) if server.major < record.server_major => log.fail(
                    i,
                    format!("Not restored: this Mac runs PostgreSQL {} and the dumps are from {}", server.major, record.server_major),
                ),
                Ok(server) => {
                    let folder = meta.join("postgres");
                    if let Some(problem) =
                        record.has_globals.then(|| postgres::restore_globals(&folder.join("globals.sql"), &server)).flatten()
                    {
                        log.say(i, format!("⚠︎ roles: {problem}"));
                    }
                    let mut problems = 0;
                    for database in &databases {
                        if cancel.is_set() {
                            break;
                        }
                        let Some(file) = &database.file else { continue };
                        let mut name = database.name.clone();
                        let mut replacing = false;
                        if postgres::exists(&name, &server) {
                            match choice.existing_database {
                                ExistingDatabase::Skip => {
                                    log.say(i, format!("{name} is already here; left as it is"));
                                    continue;
                                }
                                ExistingDatabase::Replace => replacing = true,
                                ExistingDatabase::Beside => {
                                    name += "_restored";
                                    if postgres::exists(&name, &server) {
                                        log.say(i, format!("{name} is already here; left as it is"));
                                        continue;
                                    }
                                }
                            }
                        }
                        log.say(i, format!("Restoring {name}…"));
                        match postgres::restore(&folder.join(file), &name, database.owner.as_deref(), replacing, &server) {
                            Ok(warnings) => warnings.into_iter().for_each(|warning| log.say(i, format!("  {warning}"))),
                            Err(error) => {
                                problems += 1;
                                log.say(i, format!("⚠︎ {name}: {error}"));
                            }
                        }
                    }
                    log.settle(i, problems, "database(s) not restored");
                }
            }
        }
    }

    if let Some(i) = log.begin("Sign-ins") {
        let saved = manifest.secrets.clone().unwrap_or_default();
        let failed: Vec<&str> =
            saved.iter().filter(|(account, value)| secrets.set(value, account).is_err()).map(|(account, _)| account.as_str()).collect();
        log.say(i, format!("{} token(s) put in the keychain", saved.len() - failed.len()));
        if failed.is_empty() {
            log.done(i)
        } else {
            log.fail(i, format!("Not saved: {}", failed.join(", ")))
        }
    }

    let mut finish = None;
    if let Some(i) = log.begin("Baboon") {
        use crate::persistence::{BEFORE_RESTORE_PREFIX, PENDING_RESTORE_NAME};
        match homes::stage_baboon_restore(&meta.join("baboon"), &places.data.join(PENDING_RESTORE_NAME), remap) {
            Ok(()) => {
                log.say(i, format!("Ready: Baboon takes it up when it next opens. What is here now is kept in its data folder under “{BEFORE_RESTORE_PREFIX} …”."));
                log.done(i);
                finish = Some(Finish::Relaunch);
            }
            Err(error) => log.fail(i, error),
        }
    }
    report(log, finish)
}

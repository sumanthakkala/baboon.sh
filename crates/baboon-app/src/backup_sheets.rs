//! Back Up and Restore: one file holding the app's data, the agents' sessions and settings,
//! the repositories' unpushed work and the databases — and putting the chosen parts back.
//!
//! The sheets only gather a choice: the parts, the repositories and databases one by one, a
//! passphrase, the file. Back Up and Restore then close the sheet and run as an operation —
//! listed under Activity with its steps as they go, Abort stopping the archive mid-file — on
//! the engine's worker (`Api::run_backup_logged`, `Api::run_restore_logged`). Where a backup
//! reads from and a restore writes to is `Setup::places`: the app's are the real home and data
//! folders, a test's are disposable, and with none set the sheets do not open.

use crate::controls::pill_button;
use crate::icons::icon;
use crate::input::{InputEvent, TextInput};
use crate::sheets::{boxed, card, choice, foot, head, one_of, section as heading, Sheet};
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::backup::archive::MINIMUM_PASSPHRASE;
use baboon_core::backup::setup::{Check, Fix, Status};
use baboon_core::backup::{
    bytes_short, homes, BackupChoice, Catalog, ExistingDatabase, Manifest, PathRemap, Places, RestoreChoice, Section,
};
use baboon_core::operations::Progress;
use gpui::{div, prelude::*, AnyElement, Context, Div, Entity, FontWeight, SharedString, Subscription, Window};
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

/// Where the sheets read and write, and whether this Mac itself is asked about.
#[derive(Clone)]
pub struct Setup {
    pub places: Places,
    /// Asks the Mac for its tools and its Postgres, checks what a restore needs, and runs the
    /// fixes it offers (an install in Terminal, starting Postgres). Off under test.
    pub real_machine: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum BackupAct {
    OpenBackup,
    OpenRestore,
    Cancel,
    Section(Section),
    /// One repository in or out, by its path in the catalog or the backup.
    Repo(String),
    /// One database in or out, by its name.
    Database(String),
    /// Every repository in, or none when every one already is.
    AllRepos,
    AllDatabases,
    /// What a restore does with a database already on this Mac.
    Existing(ExistingDatabase),
    /// Runs the fix a restore's check offers, by the check's id.
    Fix(String),
    /// Checks this Mac against the backup again, after a fix ran in Terminal.
    CheckAgain,
    /// Asks where to save, or which file to restore.
    Choose,
    File(PathBuf),
    /// Reads what a backup file holds.
    Read,
    /// Whether the backup is written encrypted; unticking forgets what was typed.
    Protect,
    Run,
}

pub struct Backup {
    pub catalog: Option<Box<Catalog>>,
    pub sections: HashSet<Section>,
    pub repos: HashSet<String>,
    pub databases: HashSet<String>,
    pub destination: Option<PathBuf>,
    /// A passphrase is asked for, and none typed stops the backup.
    pub protect: bool,
}

pub struct Restore {
    pub file: Option<PathBuf>,
    /// Boxed: what a file holds is far larger than the rest of either sheet.
    pub manifest: Option<Box<Manifest>>,
    pub sections: HashSet<Section>,
    pub repos: HashSet<String>,
    pub databases: HashSet<String>,
    pub existing: ExistingDatabase,
    /// The backup's repositories already at their place here, read once it is open.
    pub present: HashSet<String>,
    pub checks: Vec<Check>,
    pub checking: bool,
    /// Why the last fix could not start.
    pub fix_problem: Option<String>,
}

impl Restore {
    fn of(file: Option<PathBuf>) -> Restore {
        Restore {
            file,
            manifest: None,
            sections: HashSet::new(),
            repos: HashSet::new(),
            databases: HashSet::new(),
            existing: ExistingDatabase::Skip,
            present: HashSet::new(),
            checks: Vec::new(),
            checking: false,
            fix_problem: None,
        }
    }

    /// The parts to put back: a part with nothing chosen in it is not one.
    pub fn chosen(&self) -> HashSet<Section> {
        let mut sections = self.sections.clone();
        if self.repos.is_empty() {
            sections.remove(&Section::Repos);
        }
        if self.databases.is_empty() {
            sections.remove(&Section::Postgres);
        }
        sections
    }
}

impl Backup {
    /// The parts to write: a part with nothing chosen in it is not one.
    pub fn chosen(&self) -> HashSet<Section> {
        let mut sections = self.sections.clone();
        if self.repos.is_empty() {
            sections.remove(&Section::Repos);
        }
        if self.databases.is_empty() || self.catalog.as_ref().is_some_and(|catalog| catalog.postgres.is_none()) {
            sections.remove(&Section::Postgres);
        }
        sections
    }

    /// About how much is read before compression, and how many recipes, for the foot.
    pub fn estimate(&self) -> String {
        let Some(catalog) = &self.catalog else { return String::new() };
        let chosen = self.chosen();
        let mut bytes = if chosen.contains(&Section::Baboon) { catalog.baboon_bytes } else { 0 };
        bytes += catalog.homes.iter().filter(|home| chosen.contains(&home.section)).map(|home| home.bytes).sum::<i64>();
        if chosen.contains(&Section::Postgres) {
            bytes += catalog
                .postgres
                .iter()
                .flat_map(|server| &server.databases)
                .filter(|database| self.databases.contains(&database.name))
                .map(|database| database.bytes)
                .sum::<i64>();
        }
        let mut text = format!("About {} before compression", bytes_short(bytes));
        if chosen.contains(&Section::Repos) {
            let count = self.repos.len();
            text += &format!(", plus {count} repository recipe{}", if count == 1 { "" } else { "s" });
        }
        text
    }
}

pub enum Kind {
    Backup(Backup),
    Restore(Restore),
}

pub struct BackupSheet {
    pub kind: Kind,
    pub passphrase: Entity<TextInput>,
    /// The passphrase again, for a backup: a mistyped one would lock the file for good.
    pub confirm: Entity<TextInput>,
    /// Reading a backup file's contents list.
    pub working: bool,
    pub problem: Option<String>,
    _subscriptions: Vec<Subscription>,
}

fn toggle<T: std::hash::Hash + Eq>(set: &mut HashSet<T>, item: T) {
    if !set.remove(&item) {
        set.insert(item);
    }
}

/// All of `every` in, or none when all of it already is.
fn all_or_none(set: &mut HashSet<String>, every: HashSet<String>) {
    *set = if *set == every { HashSet::new() } else { every };
}

impl Shell {
    fn backup_open(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let (hint, caret, selection) = (self.palette.tertiary(), self.palette.accent, self.palette.accent.opacity(0.3));
        let field = |placeholder: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut input = TextInput::new(placeholder, cx);
                input.colors(hint, caret, selection);
                input.masked = true;
                input
            })
        };
        let passphrase = field("Passphrase", cx);
        let confirm = field("Passphrase again", cx);
        let listen = |input: &Entity<TextInput>, window: &mut Window, cx: &mut Context<Self>| {
            cx.subscribe_in(input, window, |this: &mut Shell, _, event: &InputEvent, window, cx| match event {
                InputEvent::Changed(_) => {
                    if let Some(sheet) = &mut this.backup_sheet {
                        sheet.problem = None;
                    }
                    cx.notify();
                }
                // Return in a restore's passphrase opens the file.
                InputEvent::Submitted(_) => {
                    let unopened = matches!(
                        this.backup_sheet.as_ref().map(|sheet| &sheet.kind),
                        Some(Kind::Restore(restore)) if restore.manifest.is_none()
                    );
                    if unopened {
                        this.run(Act::Backup(BackupAct::Read), window, cx);
                    }
                }
                InputEvent::Cancelled => this.run(Act::Backup(BackupAct::Cancel), window, cx),
            })
        };
        let subscriptions = vec![listen(&passphrase, window, cx), listen(&confirm, window, cx)];
        self.backup_sheet = Some(BackupSheet { kind, passphrase, confirm, working: false, problem: None, _subscriptions: subscriptions });
    }

    pub fn backup_act(&mut self, act: BackupAct, window: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = self.backup_setup.clone() else { return };
        match act {
            BackupAct::OpenBackup => {
                // Everything but the keys is on to start with; the keys need a passphrase.
                let sections = Section::ALL.into_iter().filter(|section| *section != Section::Secrets).collect();
                let backup =
                    Backup { catalog: None, sections, repos: HashSet::new(), databases: HashSet::new(), destination: None, protect: false };
                self.backup_open(Kind::Backup(backup), window, cx);
                self.ask_then(
                    cx,
                    move |api| api.backup_catalog(&setup.places, setup.real_machine),
                    |shell, catalog, cx| {
                        if let Some(BackupSheet { kind: Kind::Backup(backup), .. }) = &mut shell.backup_sheet {
                            // What is not on this Mac cannot be chosen.
                            backup.sections.retain(|section| has(&catalog, *section));
                            backup.repos = catalog.repos.iter().map(|repo| repo.path.clone()).collect();
                            // Every database but the server's own maintenance one.
                            backup.databases = catalog
                                .postgres
                                .iter()
                                .flat_map(|server| &server.databases)
                                .map(|database| database.name.clone())
                                .filter(|name| name != "postgres")
                                .collect();
                            backup.catalog = Some(Box::new(catalog));
                            cx.notify();
                        }
                    },
                );
            }
            BackupAct::OpenRestore => self.backup_open(Kind::Restore(Restore::of(None)), window, cx),
            BackupAct::Cancel => self.backup_sheet = None,
            BackupAct::Choose => {
                let Some(sheet) = &self.backup_sheet else { return };
                match sheet.kind {
                    Kind::Backup(_) => {
                        let day: String = baboon_core::time::now().chars().take(10).collect();
                        let chosen = cx
                            .prompt_for_new_path(&setup.places.home.join("Documents"), Some(&format!("Baboon Backup {day}.baboonbackup")));
                        cx.spawn_in(window, async move |this, cx| {
                            if let Ok(Ok(Some(path))) = chosen.await {
                                let _ = this.update_in(cx, |shell: &mut Shell, window, cx| {
                                    shell.run(Act::Backup(BackupAct::File(path)), window, cx)
                                });
                            }
                        })
                        .detach();
                    }
                    Kind::Restore(_) => {
                        let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
                            files: true,
                            directories: false,
                            multiple: false,
                            prompt: Some("Choose".into()),
                        });
                        cx.spawn_in(window, async move |this, cx| {
                            if let Some(paths) = crate::choose::paths(chosen.await, &this, cx) {
                                if let Some(path) = paths.into_iter().next() {
                                    let _ = this.update_in(cx, |shell: &mut Shell, window, cx| {
                                        shell.run(Act::Backup(BackupAct::File(path)), window, cx)
                                    });
                                }
                            }
                        })
                        .detach();
                    }
                }
                return;
            }
            BackupAct::File(path) => {
                let Some(sheet) = &mut self.backup_sheet else { return };
                sheet.problem = None;
                match &mut sheet.kind {
                    Kind::Backup(backup) => backup.destination = Some(path),
                    Kind::Restore(restore) => {
                        *restore = Restore::of(Some(path));
                        // A file with no passphrase reads at once; one with a passphrase says so.
                        self.run(Act::Backup(BackupAct::Read), window, cx);
                        return;
                    }
                }
            }
            BackupAct::Section(section) => {
                let Some(sheet) = &mut self.backup_sheet else { return };
                sheet.problem = None;
                match &mut sheet.kind {
                    Kind::Backup(backup) => {
                        // Keys go only into an encrypted file, so choosing them asks for the passphrase.
                        backup.protect |= section == Section::Secrets && !backup.sections.contains(&section);
                        toggle(&mut backup.sections, section)
                    }
                    Kind::Restore(restore) => toggle(&mut restore.sections, section),
                }
            }
            BackupAct::Repo(path) => match self.backup_sheet.as_mut().map(|sheet| &mut sheet.kind) {
                Some(Kind::Backup(backup)) => toggle(&mut backup.repos, path),
                Some(Kind::Restore(restore)) => toggle(&mut restore.repos, path),
                None => return,
            },
            BackupAct::Database(name) => match self.backup_sheet.as_mut().map(|sheet| &mut sheet.kind) {
                Some(Kind::Backup(backup)) => toggle(&mut backup.databases, name),
                Some(Kind::Restore(restore)) => toggle(&mut restore.databases, name),
                None => return,
            },
            BackupAct::AllRepos => match self.backup_sheet.as_mut().map(|sheet| &mut sheet.kind) {
                Some(Kind::Backup(backup)) => {
                    let every = backup.catalog.iter().flat_map(|catalog| &catalog.repos).map(|repo| repo.path.clone()).collect();
                    all_or_none(&mut backup.repos, every)
                }
                Some(Kind::Restore(restore)) => {
                    let every = restore.manifest.iter().flat_map(|manifest| &manifest.repos).map(|repo| repo.path.clone()).collect();
                    all_or_none(&mut restore.repos, every)
                }
                None => return,
            },
            BackupAct::AllDatabases => match self.backup_sheet.as_mut().map(|sheet| &mut sheet.kind) {
                Some(Kind::Backup(backup)) => {
                    let every = backup.catalog.iter().flat_map(|catalog| &catalog.postgres).flat_map(|server| &server.databases);
                    all_or_none(&mut backup.databases, every.map(|database| database.name.clone()).collect())
                }
                Some(Kind::Restore(restore)) => {
                    let every = restore.manifest.iter().flat_map(|manifest| &manifest.postgres).flat_map(|record| &record.databases);
                    all_or_none(&mut restore.databases, every.map(|database| database.name.clone()).collect())
                }
                None => return,
            },
            BackupAct::Existing(existing) => {
                if let Some(BackupSheet { kind: Kind::Restore(restore), .. }) = &mut self.backup_sheet {
                    restore.existing = existing;
                }
            }
            BackupAct::Fix(id) => self.backup_fix(&id, &setup, cx),
            BackupAct::CheckAgain => self.backup_checks(&setup, cx),
            BackupAct::Read => self.backup_read(setup, cx),
            BackupAct::Protect => {
                let Some(sheet) = &mut self.backup_sheet else { return };
                let Kind::Backup(backup) = &mut sheet.kind else { return };
                backup.protect = !backup.protect;
                if !backup.protect {
                    for field in [&sheet.passphrase, &sheet.confirm] {
                        field.update(cx, |input, cx| input.set_text("", cx));
                    }
                }
                sheet.problem = None;
            }
            BackupAct::Run => self.backup_run(setup, cx),
        }
        cx.notify();
    }

    fn backup_read(&mut self, setup: Setup, cx: &mut Context<Self>) {
        let Some(sheet) = &mut self.backup_sheet else { return };
        let Kind::Restore(restore) = &sheet.kind else { return };
        let Some(file) = restore.file.clone() else { return };
        let passphrase = sheet.passphrase.read(cx).text().to_string();
        sheet.working = true;
        sheet.problem = None;
        cx.spawn(async move |this, cx| {
            // Reading a file's contents list is the archive's work, not the engine's.
            let read = cx
                .background_executor()
                .spawn(async move {
                    let manifest = baboon_core::backup::run::read_backup(&file, &passphrase).map_err(|failure| failure.to_string())?;
                    // Which of its repositories are already here, at the place a restore puts them.
                    let remap = PathRemap::new(&manifest.home, &setup.places.home.to_string_lossy());
                    let present: HashSet<String> = manifest
                        .repos
                        .iter()
                        .filter(|recipe| {
                            let target = remap.as_ref().map_or(recipe.path.clone(), |remap| remap.path(&recipe.path));
                            std::path::Path::new(&target).join(".git").exists()
                        })
                        .map(|recipe| recipe.path.clone())
                        .collect();
                    let sections: HashSet<Section> =
                        manifest.sections.iter().copied().filter(|section| *section != Section::Secrets).collect();
                    let checks = if setup.real_machine {
                        baboon_core::backup::setup::checks(&manifest, &sections, &setup.places)
                    } else {
                        Vec::new()
                    };
                    Ok::<_, String>((manifest, sections, present, checks))
                })
                .await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                let Some(sheet) = &mut shell.backup_sheet else { return };
                sheet.working = false;
                let Kind::Restore(restore) = &mut sheet.kind else { return };
                match read {
                    Ok((manifest, sections, present, checks)) => {
                        // Keys are put back only when asked for; every repository and database is.
                        restore.sections = sections;
                        restore.repos = manifest.repos.iter().map(|repo| repo.path.clone()).collect();
                        restore.databases =
                            manifest.postgres.iter().flat_map(|record| &record.databases).map(|database| database.name.clone()).collect();
                        restore.present = present;
                        restore.checks = checks;
                        restore.manifest = Some(Box::new(manifest));
                    }
                    Err(why) => sheet.problem = Some(why),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// This Mac checked against the backup for the parts chosen now, off the window's thread.
    fn backup_checks(&mut self, setup: &Setup, cx: &mut Context<Self>) {
        let Some(BackupSheet { kind: Kind::Restore(restore), .. }) = &mut self.backup_sheet else { return };
        let Some(manifest) = restore.manifest.clone() else { return };
        if !setup.real_machine || restore.checking {
            return;
        }
        restore.checking = true;
        let (sections, places) = (restore.chosen(), setup.places.clone());
        cx.spawn(async move |this, cx| {
            let checks =
                cx.background_executor().spawn(async move { baboon_core::backup::setup::checks(&manifest, &sections, &places) }).await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                if let Some(BackupSheet { kind: Kind::Restore(restore), .. }) = &mut shell.backup_sheet {
                    restore.checks = checks;
                    restore.checking = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// A check's fix: an install opens in Terminal, where it can ask for a password and the
    /// user comes back to Check Again; Postgres is started and the checks run once it has had
    /// a moment. Neither runs unless the sheet is about this Mac.
    fn backup_fix(&mut self, id: &str, setup: &Setup, cx: &mut Context<Self>) {
        let Some(BackupSheet { kind: Kind::Restore(restore), .. }) = &mut self.backup_sheet else { return };
        let Some(fix) = restore.checks.iter().find(|check| check.id == id).and_then(|check| check.fix.clone()) else { return };
        restore.fix_problem = None;
        if !setup.real_machine {
            return;
        }
        match fix {
            Fix::Terminal { title, command } => {
                if let Err(why) = baboon_core::backup::setup::run_in_terminal(&command, &title) {
                    restore.fix_problem = Some(why);
                }
            }
            Fix::StartPostgres(kind, major) => {
                let (home, setup) = (setup.places.home.clone(), setup.clone());
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .spawn(async move {
                            baboon_core::backup::setup::start_postgres(kind, major, &home);
                            std::thread::sleep(Duration::from_secs(3));
                        })
                        .await;
                    let _ = this.update(cx, |shell: &mut Shell, cx| shell.backup_checks(&setup, cx));
                })
                .detach();
            }
        }
    }

    fn backup_run(&mut self, setup: Setup, cx: &mut Context<Self>) {
        let Some(sheet) = &mut self.backup_sheet else { return };
        if sheet.working {
            return;
        }
        let passphrase = sheet.passphrase.read(cx).text().to_string();
        let confirm = sheet.confirm.read(cx).text().to_string();
        match &sheet.kind {
            Kind::Backup(backup) => {
                let (Some(catalog), Some(destination)) = (backup.catalog.clone(), backup.destination.clone()) else {
                    sheet.problem = Some("Choose where to save the backup.".into());
                    return;
                };
                let sections = backup.chosen();
                if let Some(problem) = passphrase_problem(&passphrase, &confirm, backup.protect, sections.contains(&Section::Secrets)) {
                    sheet.problem = Some(problem.into());
                    return;
                }
                if sections.is_empty() {
                    sheet.problem = Some("Choose something to back up.".into());
                    return;
                }
                let choice = BackupChoice {
                    sections,
                    repos: backup.repos.clone(),
                    databases: backup.databases.clone(),
                    passphrase,
                    destination: destination.clone(),
                };
                // The sheet gives way to the operation, which shows its steps as they go.
                self.backup_sheet = None;
                let subject = destination.to_string_lossy().into_owned();
                let log = self.operations.begin(Progress::titled("Backing up", "Backup written", &subject, &[]), true, true);
                self.sheet = Some(Sheet::Operation);
                self.ask(move |api| {
                    api.run_backup_logged(&choice, &catalog, &setup.places, setup.real_machine, &log);
                });
            }
            Kind::Restore(restore) => {
                let (Some(file), Some(manifest)) = (restore.file.clone(), restore.manifest.clone()) else { return };
                let choice = RestoreChoice {
                    sections: restore.chosen(),
                    repos: restore.repos.clone(),
                    databases: restore.databases.clone(),
                    existing_database: restore.existing,
                };
                if choice.sections.is_empty() {
                    sheet.problem = Some("Choose something to restore.".into());
                    return;
                }
                let name = file.file_name().map_or(String::new(), |name| name.to_string_lossy().into_owned());
                self.backup_sheet = None;
                let log = self.operations.begin(Progress::titled("Restoring", "Restored", &name, &[]), true, true);
                self.sheet = Some(Sheet::Operation);
                self.ask(move |api| {
                    api.run_restore_logged(&file, &passphrase, &manifest, &choice, &setup.places, setup.real_machine, &log);
                });
            }
        }
        self.watch_operations(cx);
    }
}

/// Why a backup's passphrase cannot be used, if it cannot: none means no encryption, and
/// then no keys; one is long enough and typed the same twice.
fn passphrase_problem(passphrase: &str, confirm: &str, protect: bool, keys: bool) -> Option<&'static str> {
    if passphrase.is_empty() {
        if keys {
            return Some("Sign-ins and keys are only written into a backup with a passphrase.");
        }
        // Asked for and never typed: the file would be written readable by anyone.
        return protect.then_some("Type the passphrase, or untick encrypting the file.");
    }
    if passphrase.chars().count() < MINIMUM_PASSPHRASE {
        return Some("The passphrase needs at least 8 characters.");
    }
    (passphrase != confirm).then_some("The passphrases differ.")
}

/// Whether there is anything of a section on this Mac to back up.
fn has(catalog: &Catalog, section: Section) -> bool {
    match section {
        Section::Baboon | Section::Secrets => true,
        Section::Dotfiles => !catalog.dotfiles.is_empty(),
        Section::Repos => !catalog.repos.is_empty(),
        Section::Postgres => catalog.postgres.as_ref().is_some_and(|server| !server.databases.is_empty()),
        agent => catalog.home(agent).is_some(),
    }
}

fn about(catalog: &Catalog, section: Section) -> String {
    match section {
        Section::Baboon => {
            format!("Projects, pods, tabs and layouts, settings, the Grotto's chats and files · {}", bytes_short(catalog.baboon_bytes))
        }
        Section::Secrets => {
            "Linear, Jira and GitHub tokens, the agents' logins, SSH keys, GitHub CLI's login; only with a passphrase".into()
        }
        Section::Dotfiles => catalog.dotfiles.join(", "),
        Section::Repos => "Each as a recipe: its remotes, branches and tags, plus what no remote has — commits not pushed, stashes, and \
                           every worktree's uncommitted changes, untracked files and .env files. The rest is fetched again on restore."
            .into(),
        Section::Postgres => match (&catalog.postgres, &catalog.postgres_problem) {
            (Some(server), _) => format!(
                "PostgreSQL {} at {}:{} ({}), dumped with {}/pg_dump",
                server.version,
                server.host,
                server.port,
                server.install_kind.title(),
                server.bin_directory
            ),
            (None, Some(problem)) => problem.clone(),
            (None, None) => "No Postgres server.".into(),
        },
        agent => catalog.home(agent).map_or("Nothing on this Mac".to_string(), |home| {
            format!("{} · {} files · {}", home.detail, home.files, bytes_short(home.bytes))
        }),
    }
}

fn restore_detail(manifest: &Manifest, section: Section) -> String {
    match section {
        Section::Baboon => {
            "Projects, pods, tabs, settings and chats — taken up when Baboon relaunches. What is here now is kept aside.".into()
        }
        Section::Secrets => "Linear, Jira and GitHub tokens into the keychain; the agents' and GitHub CLI's logins, SSH keys".into(),
        Section::Dotfiles => manifest
            .home_entries
            .iter()
            .filter(|entry| homes::section_of(entry) == Some(Section::Dotfiles))
            .cloned()
            .collect::<Vec<_>>()
            .join(", "),
        Section::Repos => "Fetched from their remotes, then the backup's local commits, stashes and uncommitted work put back".into(),
        Section::Postgres => manifest.postgres.as_ref().map_or(String::new(), |record| {
            format!("From PostgreSQL {} ({}), roles first", record.server_version, record.install_kind.title())
        }),
        _ => "Merged in: files this Mac lacks are added, newer ones on either side win".into(),
    }
}

// MARK: Drawing

type Clicked = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App)>;

fn act(cx: &mut Context<Shell>, act: BackupAct) -> Clicked {
    Box::new(cx.listener(move |this: &mut Shell, _: &gpui::ClickEvent, window, cx| this.run(Act::Backup(act.clone()), window, cx)))
}

fn section_row(palette: &Palette, section: Section, on: bool, enabled: bool, detail: &str, cx: &mut Context<Shell>) -> AnyElement {
    let row = choice(palette, &format!("backup-section-{}", section.title()), on, enabled, section.title(), detail);
    if enabled {
        row.on_click(act(cx, BackupAct::Section(section))).into_any_element()
    } else {
        row.into_any_element()
    }
}

/// One repository or database of a part, under it; dimmed and inert while the part is off.
struct Member<'a> {
    id: String,
    on: bool,
    enabled: bool,
    title: &'a str,
    detail: &'a str,
    then: BackupAct,
}

fn member_row(palette: &Palette, member: Member, cx: &mut Context<Shell>) -> AnyElement {
    let row = choice(palette, &member.id, member.on, member.enabled, member.title, member.detail).pl(pt(24.0));
    if member.enabled {
        row.on_click(act(cx, member.then)).into_any_element()
    } else {
        row.into_any_element()
    }
}

/// A part's row with All or None beside it, for the members listed under it.
fn part_with_members(row: AnyElement, all_on: bool, all: BackupAct, palette: &Palette, cx: &mut Context<Shell>) -> Div {
    div().flex().items_start().gap(pt(8.0)).child(div().flex_1().min_w_0().child(row)).child(
        div()
            .id(SharedString::from(format!("backup-all-{all:?}")))
            .flex_none()
            .pt(pt(1.0))
            .text_size(pt(11.5))
            .text_color(palette.accent)
            .cursor_pointer()
            .child(if all_on { "None" } else { "All" })
            .on_click(act(cx, all)),
    )
}

fn file_row(palette: &Palette, path: Option<&PathBuf>, empty: &str, button: &'static str, cx: &mut Context<Shell>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(pt(8.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(crate::terminal::FONT)
                .text_size(pt(11.5))
                .text_color(if path.is_some() { palette.text() } else { palette.secondary() })
                .child(path.map_or(empty.to_string(), |path| path.to_string_lossy().into_owned())),
        )
        .child(pill_button(palette, "backup-choose", None, button, false).on_click(act(cx, BackupAct::Choose)))
}

fn note(palette: &Palette, text: impl Into<SharedString>) -> Div {
    div().text_size(pt(11.0)).text_color(palette.secondary()).child(text.into())
}

fn backup_body(palette: &Palette, sheet: &BackupSheet, backup: &Backup, cx: &mut Context<Shell>) -> Div {
    let mut body = div().flex().flex_col().gap(pt(12.0));
    let Some(catalog) = &backup.catalog else {
        return body.child(
            div().text_size(pt(12.5)).text_color(palette.secondary()).child(baboon_core::say::said("Looking at what this Mac has…")),
        );
    };
    body = body.child(heading("Baboon and the agents"));
    for section in Section::ALL.into_iter().filter(|section| !matches!(section, Section::Repos | Section::Postgres)) {
        let detail = about(catalog, section);
        body = body.child(section_row(palette, section, backup.sections.contains(&section), has(catalog, section), &detail, cx));
    }

    body = body.child(heading("Repositories and worktrees"));
    if catalog.repos.is_empty() {
        body = body.child(note(palette, "No repositories in Baboon's projects."));
    } else {
        let on = backup.sections.contains(&Section::Repos);
        let every = catalog.repos.iter().all(|repo| backup.repos.contains(&repo.path));
        let row = section_row(palette, Section::Repos, on, true, &about(catalog, Section::Repos), cx);
        body = body.child(part_with_members(row, every, BackupAct::AllRepos, palette, cx));
        for repo in &catalog.repos {
            let worktrees = format!("{} worktree{}", repo.worktrees, if repo.worktrees == 1 { "" } else { "s" });
            let detail = repo.project.as_ref().map_or(worktrees.clone(), |project| format!("{project} · {worktrees}"));
            let member = Member {
                id: format!("backup-repo-{}", repo.path),
                on: backup.repos.contains(&repo.path),
                enabled: on,
                title: &repo.name,
                detail: &detail,
                then: BackupAct::Repo(repo.path.clone()),
            };
            body = body.child(member_row(palette, member, cx));
        }
    }

    body = body.child(heading("Postgres databases"));
    match catalog.postgres.as_ref().filter(|server| !server.databases.is_empty()) {
        None => body = body.child(note(palette, about(catalog, Section::Postgres))),
        Some(server) => {
            let on = backup.sections.contains(&Section::Postgres);
            let every = server.databases.iter().all(|database| backup.databases.contains(&database.name));
            let row = section_row(palette, Section::Postgres, on, true, &about(catalog, Section::Postgres), cx);
            body = body.child(part_with_members(row, every, BackupAct::AllDatabases, palette, cx));
            for database in &server.databases {
                let size = bytes_short(database.bytes);
                let detail = database.owner.as_ref().map_or(size.clone(), |owner| format!("Owner {owner} · {size}"));
                let member = Member {
                    id: format!("backup-database-{}", database.name),
                    on: backup.databases.contains(&database.name),
                    enabled: on,
                    title: &database.name,
                    detail: &detail,
                    then: BackupAct::Database(database.name.clone()),
                };
                body = body.child(member_row(palette, member, cx));
            }
        }
    }

    body = body.child(heading("Protection")).child(
        choice(
            palette,
            "backup-protect",
            backup.protect,
            true,
            "Encrypt with a passphrase",
            &format!(
                "At least {MINIMUM_PASSPHRASE} characters. Forget it and the file cannot be opened — by anyone, Baboon included. \
                 Sign-ins and keys are only written into an encrypted file."
            ),
        )
        .on_click(act(cx, BackupAct::Protect)),
    );
    if backup.protect {
        body = body
            .child(div().flex().gap(pt(8.0)).pl(pt(24.0)).child(boxed(palette, &sheet.passphrase)).child(boxed(palette, &sheet.confirm)));
    } else {
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(pt(6.0))
                .pl(pt(24.0))
                .text_size(pt(12.0))
                .text_color(palette.orange())
                .child(icon("warning").size(pt(13.0)).text_color(palette.orange()))
                .child("Anyone with the file can read it."),
        );
    }
    body.child(heading("Save as")).child(file_row(palette, backup.destination.as_ref(), "Not chosen yet", "Choose…", cx))
}

fn check_row(palette: &Palette, check: &Check, cx: &mut Context<Shell>) -> Div {
    let (glyph, tint) = match check.status {
        Status::Ok => ("check", palette.green()),
        Status::Warning => ("warning", palette.orange()),
        Status::Missing => ("x", palette.red()),
    };
    // Solid, so what is missing is found by looking down the column.
    let mark = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(pt(16.0))
        .rounded_full()
        .bg(tint)
        .child(icon(glyph).size(pt(11.0)).text_color(gpui::white()));
    let mut blocked: Vec<&str> = check.blocks.iter().map(|section| section.title()).collect();
    blocked.sort_unstable();
    div()
        .flex()
        .items_start()
        .gap(pt(8.0))
        .child(mark)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(pt(1.0))
                .child(div().text_size(pt(12.5)).font_weight(FontWeight::MEDIUM).child(check.title.clone()))
                .child(note(palette, check.detail.clone()))
                .children((check.status != Status::Ok && !blocked.is_empty()).then(|| {
                    div()
                        .text_size(pt(11.0))
                        .text_color(palette.orange())
                        .child(format!("Until then: {} will be skipped", blocked.join(", ")))
                })),
        )
        .children(check.fix.as_ref().filter(|_| check.status != Status::Ok).map(|fix| {
            let help = match fix {
                Fix::Terminal { command, .. } => format!("Runs in Terminal: {command}"),
                Fix::StartPostgres(baboon_core::backup::PostgresInstallKind::PostgresApp, _) => {
                    "Opens Postgres.app; start its server there if it asks".to_string()
                }
                Fix::StartPostgres(_, major) => format!("brew services start postgresql@{major}"),
            };
            pill_button(palette, SharedString::from(format!("backup-fix-{}", check.id)), None, fix.title().to_string(), false)
                .tip(palette, help)
                .on_click(act(cx, BackupAct::Fix(check.id.clone())))
        }))
}

fn restore_body(palette: &Palette, sheet: &BackupSheet, restore: &Restore, places: Option<&Places>, cx: &mut Context<Shell>) -> Div {
    let choose = if restore.file.is_some() { "Choose Another…" } else { "Choose…" };
    let mut body = div().flex().flex_col().gap(pt(12.0)).child(heading("Backup file")).child(file_row(
        palette,
        restore.file.as_ref(),
        "None chosen",
        choose,
        cx,
    ));
    if restore.file.is_some() && restore.manifest.is_none() {
        let open = pill_button(palette, "backup-read", None, if sheet.working { "Opening…" } else { "Open" }, false);
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(pt(8.0))
                .child(boxed(palette, &sheet.passphrase))
                .child(open.on_click(act(cx, BackupAct::Read))),
        );
    }
    let Some(manifest) = &restore.manifest else { return body };

    let machine = if manifest.machine.is_empty() { "another Mac" } else { &manifest.machine };
    body = body.child(div().text_size(pt(12.5)).child(format!(
        "Made on {machine} by {}, {} · Baboon {}",
        manifest.user_name,
        manifest.created_at.get(..10).unwrap_or(&manifest.created_at),
        manifest.app_version
    )));
    let remap = places.and_then(|places| PathRemap::new(&manifest.home, &places.home.to_string_lossy()));
    if let Some(remap) = &remap {
        body = body.child(div().text_size(pt(11.0)).text_color(palette.orange()).child(format!(
            "Its home folder was {}; here it is {}. Every path is moved to this home — repositories, sessions, the pods' folders.",
            remap.from, remap.to
        )));
    }

    // This Mac, checked against the backup.
    body = body.child(
        div().flex().items_center().child(div().flex_1().child(heading("Set up this Mac"))).child(
            div()
                .id("backup-check-again")
                .text_size(pt(11.5))
                .text_color(if restore.checking { palette.tertiary() } else { palette.accent })
                .cursor_pointer()
                .child(if restore.checking { "Checking…" } else { "Check Again" })
                .when(!restore.checking, |this| this.on_click(act(cx, BackupAct::CheckAgain))),
        ),
    );
    if restore.checks.is_empty() && !restore.checking {
        body = body.child(note(palette, "Nothing to check."));
    }
    for check in &restore.checks {
        body = body.child(check_row(palette, check, cx));
    }
    if let Some(problem) = &restore.fix_problem {
        body = body.child(div().text_size(pt(11.0)).text_color(palette.red()).child(problem.clone()));
    }
    if restore.checks.iter().any(|check| check.status != Status::Ok && matches!(check.fix, Some(Fix::Terminal { .. }))) {
        body = body.child(note(
            palette,
            "Installs run in Terminal, where they can ask for your password. Come back and click Check Again when one finishes.",
        ));
    }

    // What to put back.
    body = body.child(heading("Restore"));
    for section in manifest.sections.iter().copied().filter(|section| !matches!(section, Section::Repos | Section::Postgres)) {
        let detail = restore_detail(manifest, section);
        body = body.child(section_row(palette, section, restore.sections.contains(&section), true, &detail, cx));
    }
    if manifest.sections.contains(&Section::Repos) && !manifest.repos.is_empty() {
        let on = restore.sections.contains(&Section::Repos);
        let every = manifest.repos.iter().all(|repo| restore.repos.contains(&repo.path));
        let row = section_row(palette, Section::Repos, on, true, &restore_detail(manifest, Section::Repos), cx);
        body = body.child(part_with_members(row, every, BackupAct::AllRepos, palette, cx));
        for recipe in &manifest.repos {
            let target = remap.as_ref().map_or(recipe.path.clone(), |remap| remap.path(&recipe.path));
            let count = recipe.worktrees.len();
            let detail = format!(
                "{}{count} worktree{} · {target}",
                if restore.present.contains(&recipe.path) { "Already here — only what it lacks is added · " } else { "" },
                if count == 1 { "" } else { "s" }
            );
            let member = Member {
                id: format!("restore-repo-{}", recipe.path),
                on: restore.repos.contains(&recipe.path),
                enabled: on,
                title: &recipe.name,
                detail: &detail,
                then: BackupAct::Repo(recipe.path.clone()),
            };
            body = body.child(member_row(palette, member, cx));
        }
    }
    let databases =
        manifest.postgres.as_ref().filter(|record| !record.databases.is_empty() && manifest.sections.contains(&Section::Postgres));
    if let Some(record) = databases {
        let on = restore.sections.contains(&Section::Postgres);
        let every = record.databases.iter().all(|database| restore.databases.contains(&database.name));
        let row = section_row(palette, Section::Postgres, on, true, &restore_detail(manifest, Section::Postgres), cx);
        body = body.child(part_with_members(row, every, BackupAct::AllDatabases, palette, cx));
        for database in &record.databases {
            let size = bytes_short(database.bytes);
            let member = Member {
                id: format!("restore-database-{}", database.name),
                on: restore.databases.contains(&database.name),
                enabled: on,
                title: &database.name,
                detail: &size,
                then: BackupAct::Database(database.name.clone()),
            };
            body = body.child(member_row(palette, member, cx));
        }
        let mut existing = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(pt(6.0))
            .pl(pt(24.0))
            .when(!on, |this| this.opacity(0.5))
            .child(div().text_size(pt(12.0)).text_color(palette.secondary()).child("When a database is already here"));
        let choices = ExistingDatabase::ALL.into_iter().map(|choice| {
            let clicked: Clicked = if on { act(cx, BackupAct::Existing(choice)) } else { Box::new(|_, _, _| {}) };
            (format!("restore-existing-{choice:?}").into(), choice.title().into(), restore.existing == choice, clicked)
        });
        existing = existing.child(one_of(palette, choices.collect()));
        body = body.child(existing);
    }
    body
}

pub fn overlay(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let sheet = shell.backup_sheet.as_ref()?;
    let palette = &shell.palette;
    let places = shell.backup_setup.as_ref().map(|setup| &setup.places);
    let (title, summary, run, ready, foot_note, body) = match &sheet.kind {
        Kind::Backup(backup) => {
            let (passphrase, confirm) = (sheet.passphrase.read(cx).text(), sheet.confirm.read(cx).text());
            let differ = !passphrase.is_empty() && !confirm.is_empty() && passphrase != confirm;
            (
                "Back Up Baboon",
                "One file with everything needed to set this up on another Mac. Restore it there from Baboon → Restore from Backup.",
                "Back Up",
                backup.catalog.is_some() && backup.destination.is_some() && !backup.chosen().is_empty(),
                if differ { "The passphrases differ.".to_string() } else { backup.estimate() },
                backup_body(palette, sheet, backup, cx),
            )
        }
        Kind::Restore(restore) => {
            let note = restore.manifest.as_ref().map_or(String::new(), |manifest| {
                let size = bytes_short(manifest.uncompressed_bytes);
                match restore.checks.iter().filter(|check| check.status == Status::Missing).count() {
                    0 => format!("About {size} to unpack"),
                    missing => format!("{missing} thing{} still missing · about {size} to unpack", if missing == 1 { "" } else { "s" }),
                }
            });
            (
                "Restore from Backup",
                "Puts a backup made on another Mac back here: Baboon's pods and settings, the agents' sessions, the repositories and \
                 their work, the databases. Nothing already here is thrown away.",
                "Restore",
                restore.manifest.is_some() && !restore.chosen().is_empty(),
                note,
                restore_body(palette, sheet, restore, places, cx),
            )
        }
    };
    let body = body.px(pt(20.0)).py(pt(16.0));
    // Why Back Up or Restore did not start is said in the foot, beside the button pressed.
    let (foot_note, ink) = match &sheet.problem {
        Some(problem) => (problem.clone(), palette.red()),
        None => (foot_note, palette.secondary()),
    };
    let content = card(palette, "backup-sheet", 600.0)
        .child(head(palette, Some(("drive", palette.accent)), title, 15.0, Some(summary.to_string()), None))
        .child(div().id("backup-scroll").flex_1().min_h_0().overflow_y_scroll().child(body))
        .child(
            foot(palette)
                .child(div().flex_1().min_w_0().text_size(pt(11.5)).text_color(ink).child(foot_note))
                .child(pill_button(palette, "backup-cancel", None, "Cancel", false).on_click(act(cx, BackupAct::Cancel)))
                .child(
                    pill_button(palette, "backup-run", None, run, true)
                        .when(!ready, |this| this.opacity(0.5))
                        .when(ready, |this| this.on_click(act(cx, BackupAct::Run))),
                ),
        );
    Some(
        div()
            .id(SharedString::from("backup-backdrop"))
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::black().opacity(if palette.dark { 0.45 } else { 0.25 }))
            .child(content)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backup_said_to_be_encrypted_is_never_written_open() {
        assert_eq!(passphrase_problem("", "", false, false), None, "nothing asked for one");
        assert!(passphrase_problem("", "", true, false).is_some(), "asked for and not typed");
        assert!(passphrase_problem("", "", false, true).is_some(), "keys always need one");
        assert!(passphrase_problem("correct horse", "correct hose", true, false).is_some());
        assert_eq!(passphrase_problem("correct horse", "correct horse", true, true), None);
    }
}

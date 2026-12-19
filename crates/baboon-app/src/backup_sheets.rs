//! Back Up and Restore: one file holding the app's data, the agents' sessions and settings,
//! the repositories' unpushed work and the databases — and putting the chosen parts back.
//!
//! The sheets only gather a choice; `Api::run_backup` and `Api::run_restore` do the work on
//! the engine's worker and answer with the steps as they ended. Where a backup reads from and
//! a restore writes to is `Setup::places`: the app's are the real home and data folders, a
//! test's are disposable, and with none set the sheets do not open.

use crate::controls::pill_button;
use crate::icons::icon;
use crate::input::{InputEvent, TextInput};
use crate::sheets::{boxed, card, choice, foot, label};
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use baboon_core::backup::run::{Finish, Report};
use baboon_core::backup::setup::{Check, Status};
use baboon_core::backup::{bytes_short, BackupChoice, Catalog, ExistingDatabase, Manifest, Places, RestoreChoice, Section};
use baboon_core::engine::StepStatus;
use gpui::{div, prelude::*, AnyElement, Context, Div, Entity, FontWeight, SharedString, Subscription, Window};
use std::collections::HashSet;
use std::path::PathBuf;

/// Where the sheets read and write, and whether this Mac itself is asked about.
#[derive(Clone)]
pub struct Setup {
    pub places: Places,
    /// Asks the Mac for its tools and its Postgres, and checks what a restore needs.
    pub real_machine: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum BackupAct {
    OpenBackup,
    OpenRestore,
    Cancel,
    Section(Section),
    /// Asks where to save, or which file to restore.
    Choose,
    File(PathBuf),
    /// Reads what a backup file holds.
    Read,
    Run,
}

pub struct Backup {
    pub catalog: Option<Box<Catalog>>,
    pub sections: HashSet<Section>,
    pub destination: Option<PathBuf>,
}

pub struct Restore {
    pub file: Option<PathBuf>,
    /// Boxed: what a file holds is far larger than the rest of either sheet.
    pub manifest: Option<Box<Manifest>>,
    pub sections: HashSet<Section>,
    pub checks: Vec<Check>,
}

pub enum Kind {
    Backup(Backup),
    Restore(Restore),
}

pub struct BackupSheet {
    pub kind: Kind,
    pub passphrase: Entity<TextInput>,
    pub working: bool,
    pub problem: Option<String>,
    pub report: Option<Report>,
    _subscription: Subscription,
}

impl Shell {
    fn backup_open(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let (hint, caret, selection) = (self.palette.tertiary(), self.palette.accent, self.palette.accent.opacity(0.3));
        let passphrase = cx.new(|cx| {
            let mut input = TextInput::new("Passphrase", cx);
            input.colors(hint, caret, selection);
            input.masked = true;
            input
        });
        let subscription = cx.subscribe_in(&passphrase, window, |this: &mut Shell, _, event: &InputEvent, window, cx| match event {
            InputEvent::Changed(_) => {
                if let Some(sheet) = &mut this.backup_sheet {
                    sheet.problem = None;
                }
                cx.notify();
            }
            InputEvent::Submitted(_) => {}
            InputEvent::Cancelled => this.run(Act::Backup(BackupAct::Cancel), window, cx),
        });
        self.backup_sheet =
            Some(BackupSheet { kind, passphrase, working: false, problem: None, report: None, _subscription: subscription });
    }

    pub fn backup_act(&mut self, act: BackupAct, window: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = self.backup_setup.clone() else { return };
        match act {
            BackupAct::OpenBackup => {
                // Everything but the keys is on to start with; the keys need a passphrase.
                let sections = Section::ALL.into_iter().filter(|section| *section != Section::Secrets).collect();
                self.backup_open(Kind::Backup(Backup { catalog: None, sections, destination: None }), window, cx);
                self.ask_then(
                    cx,
                    move |api| api.backup_catalog(&setup.places, setup.real_machine),
                    |shell, catalog, cx| {
                        if let Some(BackupSheet { kind: Kind::Backup(backup), .. }) = &mut shell.backup_sheet {
                            // What is not on this Mac cannot be chosen.
                            backup.sections.retain(|section| has(&catalog, *section));
                            backup.catalog = Some(Box::new(catalog));
                            cx.notify();
                        }
                    },
                );
            }
            BackupAct::OpenRestore => self.backup_open(
                Kind::Restore(Restore { file: None, manifest: None, sections: HashSet::new(), checks: Vec::new() }),
                window,
                cx,
            ),
            BackupAct::Cancel => {
                if !self.backup_sheet.as_ref().is_some_and(|sheet| sheet.working) {
                    self.backup_sheet = None;
                }
            }
            BackupAct::Choose => {
                let Some(sheet) = &self.backup_sheet else { return };
                match sheet.kind {
                    Kind::Backup(_) => {
                        let day: String = baboon_core::time::now().chars().take(10).collect();
                        let chosen =
                            cx.prompt_for_new_path(&setup.places.home.join("Documents"), Some(&format!("Baboon {day}.baboonbackup")));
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
                            if let Ok(Ok(Some(paths))) = chosen.await {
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
                sheet.report = None;
                match &mut sheet.kind {
                    Kind::Backup(backup) => backup.destination = Some(path),
                    Kind::Restore(restore) => {
                        *restore = Restore { file: Some(path), manifest: None, sections: HashSet::new(), checks: Vec::new() };
                        // A file with no passphrase reads at once; one with a passphrase says so.
                        self.run(Act::Backup(BackupAct::Read), window, cx);
                        return;
                    }
                }
            }
            BackupAct::Section(section) => {
                let Some(sheet) = &mut self.backup_sheet else { return };
                sheet.problem = None;
                let sections = match &mut sheet.kind {
                    Kind::Backup(backup) => &mut backup.sections,
                    Kind::Restore(restore) => &mut restore.sections,
                };
                if !sections.remove(&section) {
                    sections.insert(section);
                }
            }
            BackupAct::Read => {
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
                            let manifest =
                                baboon_core::backup::run::read_backup(&file, &passphrase).map_err(|failure| failure.to_string())?;
                            let sections: HashSet<Section> = manifest.sections.iter().copied().collect();
                            let checks = if setup.real_machine {
                                baboon_core::backup::setup::checks(&manifest, &sections, &setup.places)
                            } else {
                                Vec::new()
                            };
                            Ok::<_, String>((manifest, checks))
                        })
                        .await;
                    let _ = this.update(cx, |shell: &mut Shell, cx| {
                        let Some(sheet) = &mut shell.backup_sheet else { return };
                        sheet.working = false;
                        let Kind::Restore(restore) = &mut sheet.kind else { return };
                        match read {
                            Ok((manifest, checks)) => {
                                // Keys are put back only when asked for.
                                restore.sections =
                                    manifest.sections.iter().copied().filter(|section| *section != Section::Secrets).collect();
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
            BackupAct::Run => self.backup_run(setup, cx),
        }
        cx.notify();
    }

    fn backup_run(&mut self, setup: Setup, cx: &mut Context<Self>) {
        let Some(sheet) = &mut self.backup_sheet else { return };
        if sheet.working {
            return;
        }
        let passphrase = sheet.passphrase.read(cx).text().to_string();
        let finished = |shell: &mut Shell, report: Report, cx: &mut Context<Shell>| {
            if let Some(sheet) = &mut shell.backup_sheet {
                sheet.working = false;
                sheet.report = Some(report);
            }
            cx.notify();
        };
        match &sheet.kind {
            Kind::Backup(backup) => {
                let (Some(catalog), Some(destination)) = (backup.catalog.clone(), backup.destination.clone()) else {
                    sheet.problem = Some("Choose where to save the backup.".into());
                    return;
                };
                if backup.sections.contains(&Section::Secrets) && passphrase.is_empty() {
                    sheet.problem = Some("Sign-ins and keys are only written into a backup with a passphrase.".into());
                    return;
                }
                let choice = BackupChoice {
                    sections: backup.sections.clone(),
                    repos: catalog.repos.iter().map(|repo| repo.path.clone()).collect(),
                    databases: catalog.postgres.iter().flat_map(|server| &server.databases).map(|database| database.name.clone()).collect(),
                    passphrase,
                    destination,
                };
                sheet.working = true;
                sheet.problem = None;
                sheet.report = None;
                self.ask_then(cx, move |api| api.run_backup(&choice, &catalog, &setup.places, setup.real_machine), finished);
            }
            Kind::Restore(restore) => {
                let (Some(file), Some(manifest)) = (restore.file.clone(), restore.manifest.clone()) else { return };
                let choice = RestoreChoice {
                    sections: restore.sections.clone(),
                    repos: manifest.repos.iter().map(|repo| repo.path.clone()).collect(),
                    databases: manifest
                        .postgres
                        .iter()
                        .flat_map(|record| &record.databases)
                        .map(|database| database.name.clone())
                        .collect(),
                    existing_database: ExistingDatabase::Skip,
                };
                sheet.working = true;
                sheet.problem = None;
                sheet.report = None;
                self.ask_then(
                    cx,
                    move |api| api.run_restore(&file, &passphrase, &manifest, &choice, &setup.places, setup.real_machine),
                    finished,
                );
            }
        }
    }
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
        Section::Baboon => format!("Pods, tabs, settings, the Stash and chats · {}", bytes_short(catalog.baboon_bytes)),
        Section::Secrets => "Tokens kept in the keychain; needs a passphrase".into(),
        Section::Dotfiles => catalog.dotfiles.join(", "),
        Section::Repos => {
            let worktrees: usize = catalog.repos.iter().map(|repo| repo.worktrees).sum();
            format!("{} repositories, {worktrees} worktrees: what is not on a remote, uncommitted work included", catalog.repos.len())
        }
        Section::Postgres => match (&catalog.postgres, &catalog.postgres_problem) {
            (Some(server), _) => format!("{} databases on Postgres {}", server.databases.len(), server.version),
            (None, Some(problem)) => problem.clone(),
            (None, None) => "No server found".into(),
        },
        agent => {
            catalog.home(agent).map_or("Nothing on this Mac".to_string(), |home| format!("{} · {}", home.detail, bytes_short(home.bytes)))
        }
    }
}

// MARK: Drawing

type Clicked = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App)>;

fn act(cx: &mut Context<Shell>, act: BackupAct) -> Clicked {
    Box::new(cx.listener(move |this: &mut Shell, _: &gpui::ClickEvent, window, cx| this.run(Act::Backup(act.clone()), window, cx)))
}

fn report(palette: &Palette, sheet: &BackupSheet) -> Option<Div> {
    if sheet.report.is_none() && sheet.problem.is_none() && !sheet.working {
        return None;
    }
    let mut list = div().flex().flex_col().gap(pt(4.0)).p(pt(10.0)).rounded(pt(8.0)).bg(palette.primary(0.04));
    if sheet.working {
        list = list.child(
            div().text_size(pt(12.0)).text_color(palette.secondary()).child("Working… this can take a while with large repositories."),
        );
    }
    for step in sheet.report.iter().flat_map(|report| &report.steps) {
        let (glyph, tint, error) = match &step.status {
            StepStatus::Done => ("check", palette.green(), None),
            StepStatus::Failed(why) => ("x", palette.red(), Some(why.clone())),
            _ => ("circle", palette.tertiary(), None),
        };
        list = list.child(
            div()
                .flex()
                .items_start()
                .gap(pt(7.0))
                .text_size(pt(12.0))
                .child(div().pt(pt(2.0)).child(icon(glyph).size(pt(11.0)).text_color(tint)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(step.title.clone())
                        .children(step.log.last().map(|line| div().text_size(pt(11.0)).text_color(palette.secondary()).child(line.clone())))
                        .children(error.map(|error| div().text_size(pt(11.0)).text_color(palette.red()).child(error))),
                ),
        );
    }
    if let Some(problem) = &sheet.problem {
        list = list.child(div().text_size(pt(12.0)).text_color(palette.red()).child(problem.clone()));
    }
    Some(list)
}

fn section_row(palette: &Palette, section: Section, on: bool, enabled: bool, detail: &str, cx: &mut Context<Shell>) -> AnyElement {
    let row = choice(palette, &format!("backup-section-{}", section.title()), on, enabled, section.title(), detail);
    if enabled {
        row.on_click(act(cx, BackupAct::Section(section))).into_any_element()
    } else {
        row.into_any_element()
    }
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
                .font_family("Menlo")
                .text_size(pt(11.5))
                .text_color(if path.is_some() { palette.text() } else { palette.secondary() })
                .child(path.map_or(empty.to_string(), |path| path.to_string_lossy().into_owned())),
        )
        .child(pill_button(palette, "backup-choose", None, button, false).on_click(act(cx, BackupAct::Choose)))
}

pub fn overlay(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let sheet = shell.backup_sheet.as_ref()?;
    let palette = &shell.palette;
    let done = sheet.report.as_ref().is_some_and(|report| !report.has_failures());
    let mut body = div().flex().flex_col().gap(pt(12.0)).px(pt(20.0)).py(pt(16.0));
    let (title, summary, run, ready) = match &sheet.kind {
        Kind::Backup(backup) => {
            match &backup.catalog {
                None => {
                    body =
                        body.child(div().text_size(pt(12.5)).text_color(palette.secondary()).child("Looking at what there is to back up…"))
                }
                Some(catalog) => {
                    for section in Section::ALL {
                        let there = has(catalog, section);
                        body = body.child(section_row(
                            palette,
                            section,
                            backup.sections.contains(&section),
                            there,
                            &about(catalog, section),
                            cx,
                        ));
                    }
                }
            }
            body = body
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(pt(5.0))
                        .child(label(palette, "Passphrase"))
                        .child(boxed(palette, &sheet.passphrase))
                        .child(
                            div().text_size(pt(11.0)).text_color(palette.secondary()).child(
                                "With a passphrase the file is encrypted. Without one it is not, and sign-ins and keys are left out.",
                            ),
                        ),
                )
                .child(div().flex().flex_col().gap(pt(5.0)).child(label(palette, "Save as")).child(file_row(
                    palette,
                    backup.destination.as_ref(),
                    "Not chosen yet",
                    "Choose…",
                    cx,
                )));
            (
                "Back Up Baboon",
                "Sessions, repositories, databases and settings, to one file.",
                "Back Up",
                backup.catalog.is_some() && backup.destination.is_some(),
            )
        }
        Kind::Restore(restore) => {
            body = body
                .child(div().flex().flex_col().gap(pt(5.0)).child(label(palette, "Backup file")).child(file_row(
                    palette,
                    restore.file.as_ref(),
                    "No file chosen",
                    "Choose…",
                    cx,
                )))
                .child(
                    div().flex().flex_col().gap(pt(5.0)).child(label(palette, "Passphrase")).child(
                        div().flex().items_center().gap(pt(8.0)).child(boxed(palette, &sheet.passphrase)).children(
                            (restore.file.is_some() && restore.manifest.is_none())
                                .then(|| pill_button(palette, "backup-read", None, "Open", false).on_click(act(cx, BackupAct::Read))),
                        ),
                    ),
                );
            if let Some(manifest) = &restore.manifest {
                body = body.child(div().text_size(pt(12.0)).text_color(palette.secondary()).child(format!(
                    "Made {} on {} by {} with Baboon.sh {}",
                    manifest.created_at.get(..10).unwrap_or(&manifest.created_at),
                    manifest.machine,
                    manifest.user_name,
                    manifest.app_version
                )));
                for section in manifest.sections.iter().copied() {
                    let detail = match section {
                        Section::Baboon => "Goes into place the next time the app starts; the folder there now is kept aside.".to_string(),
                        Section::Secrets => "Put back into the keychain.".into(),
                        Section::Repos => format!("{} repositories: one already here only gains what it lacks.", manifest.repos.len()),
                        Section::Postgres => "A database already here is left as it is.".into(),
                        _ => "Merged into the home folder; the newer file wins.".into(),
                    };
                    body = body.child(section_row(palette, section, restore.sections.contains(&section), true, &detail, cx));
                }
                for check in restore.checks.iter().filter(|check| check.status != Status::Ok) {
                    body = body.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(pt(2.0))
                            .p(pt(9.0))
                            .rounded(pt(8.0))
                            .bg(palette.orange().opacity(0.1))
                            .child(div().text_size(pt(12.5)).font_weight(FontWeight::MEDIUM).child(check.title.clone()))
                            .child(div().text_size(pt(11.5)).text_color(palette.secondary()).child(check.detail.clone())),
                    );
                }
            }
            (
                "Restore from a Backup",
                "Put back what a backup file holds; nothing already here is thrown away.",
                "Restore",
                restore.manifest.is_some() && !restore.sections.is_empty(),
            )
        }
    };
    body = body.children(report(palette, sheet));
    if let Some(finish) = sheet.report.as_ref().and_then(|report| report.finish.clone()) {
        body = body.child(match finish {
            Finish::ShowInFinder(path) => {
                let path = path.to_string_lossy().into_owned();
                div().child(
                    pill_button(palette, "backup-reveal", None, "Show in Finder", false)
                        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::RevealInFinder(path.clone()), window, cx))),
                )
            }
            Finish::Relaunch => div().text_size(pt(12.0)).child("Quit and reopen Baboon.sh to load the restored pods, tabs and settings."),
        });
    }
    let blocked = sheet.working || !ready;
    let content = card(palette, "backup-sheet", 580.0)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(pt(2.0))
                .px(pt(20.0))
                .pt(pt(16.0))
                .child(div().text_size(pt(15.0)).font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().text_size(pt(11.5)).text_color(palette.secondary()).child(summary)),
        )
        .child(div().id("backup-scroll").flex_1().min_h_0().overflow_y_scroll().child(body))
        .child(
            foot(palette)
                .child(div().flex_1())
                .child(
                    pill_button(palette, "backup-cancel", None, if done { "Done" } else { "Cancel" }, done)
                        .on_click(act(cx, BackupAct::Cancel)),
                )
                .children((!done).then(|| {
                    pill_button(palette, "backup-run", None, if sheet.working { "Working…" } else { run }, true)
                        .when(blocked, |this| this.opacity(0.5))
                        .when(!blocked, |this| this.on_click(act(cx, BackupAct::Run)))
                })),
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

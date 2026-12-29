//! Jump to Anything (⌘P): the palette's panel. What it lists is `baboon_core::palette` — the
//! commands as values, their sections, the matching — built here from what the window already
//! holds (the snapshot, the selection) plus the little it does not: the commands used lately,
//! the agents switched on and the terminal app, asked of the worker once as the panel opens.
//!
//! Return runs the selected command, or steps into it when it lists choices of its own; Esc
//! steps back out, then closes. Running a command is an `Act`, the same one a click would be.

use crate::controls::{selection, selection_edge};
use crate::icons::icon;
use crate::input::{InputEvent, TextInput};
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::workbench::sidebar::provider_mark;
use baboon_core::live::Origin;
use baboon_core::palette::{self, Action, Command, Icon, Section};
use baboon_core::panes::Target;
use baboon_core::pods_page::PodKind;
use baboon_core::process::Provider;
use baboon_core::window::MainView;
use baboon_server::api::PaletteExtras;
use gpui::{actions, div, prelude::*, AnyElement, App, Context, Div, Entity, FontWeight, SharedString, Subscription, Window};

actions!(jump, [Up, Down]);

const CONTEXT: &str = "Jump";

pub fn bind(cx: &mut App) {
    cx.bind_keys([crate::keys::on("up", Up, Some(CONTEXT)), crate::keys::on("down", Down, Some(CONTEXT))].into_iter().flatten());
}

#[derive(Clone, Debug, PartialEq)]
pub enum JumpAct {
    Toggle,
    Close,
    Move(i64),
    Hover(usize),
    RunSelected,
    Run(String),
    /// Esc: out of a step-in, else closes.
    Back,
}

pub struct Jump {
    pub input: Entity<TextInput>,
    pub commands: Vec<Command>,
    /// The step-ins entered, outermost first.
    pub path: Vec<Command>,
    pub selected: usize,
    pub extras: PaletteExtras,
    /// The list's scrolling, and whether the selection is to be brought into view at the next
    /// drawing: after the arrow keys, never after the pointer, which is already on its row.
    pub scroll: gpui::ScrollHandle,
    pub reveal: std::cell::Cell<bool>,
    _subscription: Subscription,
}

/// A worktree's colour: its place among the worktrees of the tab in front.
pub fn worktree_tint(shell: &Shell, path: &str) -> gpui::Hsla {
    let index = shell
        .selection
        .workbench
        .as_ref()
        .and_then(|target| crate::workbench::worktrees(&shell.snapshot, target).iter().position(|worktree| worktree.path == path))
        .unwrap_or(0);
    crate::theme::hex(baboon_core::overview::tint(index))
}

impl Jump {
    /// What is listed now: the last step-in's choices, else every command, cut to the query.
    pub fn listed<'a>(&'a self, query: &str) -> Vec<(Section, Vec<&'a Command>)> {
        let all = self.path.last().and_then(|parent| parent.children.as_deref()).unwrap_or(&self.commands);
        palette::listed(all, query)
    }
}

impl Shell {
    /// Everything the palette's commands are built from, as the window stands.
    pub fn jump_context(&self, extras: &PaletteExtras) -> palette::Context {
        let snapshot = &self.snapshot;
        let now = snapshot.minute as f64 * 60.0;
        let workbench = self.selection.workbench.clone();
        let worktrees = workbench.as_ref().map(|target| crate::workbench::worktrees(snapshot, target)).unwrap_or_default();
        let pod = match &workbench {
            Some(Target::Pod { project_id, slug }) => Some(palette::HerePod {
                project_id: *project_id,
                slug: slug.clone(),
                member_paths: worktrees.iter().map(|wt| wt.path.clone()).collect(),
                open_in_cursor: false,
            }),
            _ => None,
        };
        let mut running = Vec::new();
        let mut past = Vec::new();
        for wt in &worktrees {
            for item in snapshot.running.get(&wt.path).into_iter().flatten() {
                let Some(page) = item.faces().first().and_then(|face| item.page(*face)) else { continue };
                running.push(palette::Running {
                    id: item.id.clone(),
                    title: item.title(),
                    subtitle: item.subtitle(now),
                    repo_name: wt.repo_name.clone(),
                    hosted: item.origin == Origin::Baboon,
                    session: item.session.as_ref().map(|session| {
                        (session.provider.raw().to_string(), session.provider.title().to_string(), state_title(session.state).to_string())
                    }),
                    is_terminal: item.terminal.is_some() && item.session.is_none(),
                    ports: item.servers.iter().map(|server| server.port).collect(),
                    page,
                });
            }
            for session in snapshot.past.get(&wt.path).into_iter().flatten() {
                past.push(palette::Past {
                    id: session.id(),
                    title: session.title.clone(),
                    provider: session.provider.raw().to_string(),
                    provider_title: session.provider.title().to_string(),
                    last_activity: session.last_activity,
                    repo_name: wt.repo_name.clone(),
                });
            }
        }
        // Every project's pods, each saying whose it is: jumping is how one project is left for
        // another without selecting it first.
        let several = snapshot.every_group().count() > 1;
        let pods = snapshot
            .every_group()
            .flat_map(|group| group.pods.iter().map(move |pod| (group, pod)))
            .map(|(group, pod)| palette::PodEntry {
                project_id: pod.project_id,
                slug: pod.slug.clone(),
                name: pod.name(),
                issues: pod.record.iter().flat_map(|record| &record.issues).map(|issue| issue.identifier.clone()).collect(),
                repo_names: pod.members.iter().map(|member| member.worktree.repo_name.clone()).collect(),
                project_name: several.then(|| group.project.name.clone()),
            })
            .collect();
        let tabs = self
            .selection
            .open
            .iter()
            .map(|target| {
                let shown = crate::workbench::worktrees(snapshot, target);
                palette::Tab {
                    target: target.clone(),
                    title: self.tab_title(target),
                    is_main: matches!(target, Target::Worktree { .. }) && shown.first().is_some_and(|wt| wt.is_main),
                    issues: match target {
                        Target::Pod { project_id, slug } => self
                            .pod(*project_id, slug)
                            .and_then(|pod| pod.record.as_ref())
                            .map(|record| record.issues.iter().map(|issue| issue.identifier.clone()).collect())
                            .unwrap_or_default(),
                        _ => Vec::new(),
                    },
                }
            })
            .collect();
        let theme = baboon_core::themes::named(&snapshot.theme_id);
        let favourites: Vec<&str> =
            snapshot.favorite_themes.iter().map(String::as_str).filter(|id| baboon_core::themes::find(id).is_some()).collect();
        let next_favourite_theme = match favourites.iter().position(|id| *id == snapshot.theme_id) {
            None => favourites.first().copied(),
            Some(_) if favourites.len() < 2 => None,
            Some(index) => Some(favourites[(index + 1) % favourites.len()]),
        }
        .map(|id| baboon_core::themes::named(id).name.to_string());
        palette::Context {
            workbench,
            worktrees: worktrees
                .iter()
                .map(|wt| palette::Place {
                    path: wt.path.clone(),
                    repo_name: wt.repo_name.clone(),
                    folder_name: wt.folder_name(),
                    branch: wt.branch.clone(),
                })
                .collect(),
            pod,
            providers: extras.providers.clone(),
            terminal_name: extras.terminal_name.clone(),
            sidebar_fold: ("Unfold every section".into(), "arrow.up.left.and.arrow.down.right".into()),
            panes_split: self.selection.layout.is_split(),
            running,
            past,
            now,
            main_views: snapshot.available.clone(),
            docked_apps: if snapshot.available.contains(&MainView::DockedApps) {
                self.docked.settings.apps.iter().map(|app| (app.id().to_string(), app.name.clone())).collect()
            } else {
                Vec::new()
            },
            git_ops_repos: Vec::new(),
            tabs,
            pods,
            spaces: snapshot.available.contains(&MainView::Grotto).then(|| {
                snapshot
                    .spaces
                    .iter()
                    .map(|(space, folders)| (space.id, space.name.clone(), folders.iter().map(|folder| folder.path.clone()).collect()))
                    .collect()
            }),
            has_selected_project: snapshot.selected_project.is_some(),
            has_projects: !snapshot.projects.is_empty(),
            routines: self
                .routines
                .rows
                .iter()
                .filter(|row| row.unavailable.is_none())
                .map(|row| palette::RoutineEntry {
                    id: row.routine.id,
                    name: row.routine.name.clone(),
                    project: row.project.clone(),
                    what_it_runs: row.routine.what_it_runs(),
                    agent: row.routine.agent.clone(),
                    invocation: row.routine.invocation.clone(),
                })
                .collect(),
            side_views: Vec::new(),
            side_tabs: Vec::new(),
            focused_column: None,
            zoom: snapshot.zoom,
            theme_id: snapshot.theme_id.clone(),
            theme_name: theme.name.to_string(),
            themes: baboon_core::themes::ALL
                .iter()
                .map(|theme| palette::ThemeEntry {
                    id: theme.id.to_string(),
                    name: theme.name.to_string(),
                    tagline: baboon_core::say::said(theme.tagline),
                    light: theme.scheme == Some(baboon_core::themes::Scheme::Light),
                    favourite: snapshot.favorite_themes.iter().any(|id| id == theme.id),
                })
                .collect(),
            next_favourite_theme,
            pets: self.pets.settings.active().then(|| (self.pets.settings.any_backstage(), self.pets.settings.sounds)),
            recents: extras.recents.clone(),
        }
    }

    fn jump_rebuild(&mut self) {
        let Some(extras) = self.jump.as_ref().map(|jump| jump.extras.clone()) else { return };
        let commands = palette::commands(&self.jump_context(&extras));
        if let Some(jump) = &mut self.jump {
            jump.commands = commands;
            jump.selected = 0;
        }
    }

    fn jump_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (hint, caret, selection) = (self.palette.tertiary(), self.palette.accent, self.palette.accent.opacity(0.3));
        let input = cx.new(|cx| {
            let mut input = TextInput::new("Jump to a view, a pod, a tab, an action…", cx);
            input.colors(hint, caret, selection);
            input
        });
        let subscription = cx.subscribe_in(&input, window, |this: &mut Shell, _, event: &InputEvent, window, cx| match event {
            InputEvent::Changed(_) => {
                if let Some(jump) = &mut this.jump {
                    jump.selected = 0;
                }
                cx.notify();
            }
            InputEvent::Submitted(_) => this.run(Act::Jump(JumpAct::RunSelected), window, cx),
            InputEvent::Cancelled => this.run(Act::Jump(JumpAct::Back), window, cx),
        });
        window.focus(&gpui::Focusable::focus_handle(input.read(cx), cx), cx);
        self.jump = Some(Jump {
            input,
            commands: Vec::new(),
            path: Vec::new(),
            selected: 0,
            scroll: gpui::ScrollHandle::new(),
            reveal: std::cell::Cell::new(false),
            extras: PaletteExtras::default(),
            _subscription: subscription,
        });
        // At once with what the window holds; again when the worker has said the rest.
        self.jump_rebuild();
        self.ask_then(
            cx,
            |api| api.palette_extras(),
            |shell, extras, cx| {
                if let Some(jump) = &mut shell.jump {
                    jump.extras = extras;
                    let selected = jump.selected;
                    shell.jump_rebuild();
                    if let Some(jump) = &mut shell.jump {
                        jump.selected = selected;
                    }
                    cx.notify();
                }
            },
        );
    }

    fn jump_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.jump.take().is_some() {
            window.focus(&gpui::Focusable::focus_handle(self, cx), cx);
        }
    }

    pub fn jump_act(&mut self, act: JumpAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            JumpAct::Toggle => match self.jump {
                Some(_) => self.jump_close(window, cx),
                None => self.jump_open(window, cx),
            },
            JumpAct::Close => self.jump_close(window, cx),
            JumpAct::Back => {
                let Some(jump) = &mut self.jump else { return };
                if jump.path.pop().is_some() {
                    jump.selected = 0;
                    jump.input.update(cx, |input, cx| input.set_text("", cx));
                } else {
                    self.jump_close(window, cx);
                }
            }
            JumpAct::Move(by) => {
                let Some(jump) = &self.jump else { return };
                let query = jump.input.read(cx).text().to_string();
                let count = jump.listed(&query).iter().map(|(_, commands)| commands.len()).sum();
                jump.reveal.set(true);
                let selected = palette::moved(jump.selected, by, count);
                if let Some(jump) = &mut self.jump {
                    jump.selected = selected;
                }
            }
            JumpAct::Hover(index) => {
                if let Some(jump) = &mut self.jump {
                    jump.selected = index;
                }
            }
            JumpAct::RunSelected => {
                let Some(jump) = &self.jump else { return };
                let query = jump.input.read(cx).text().to_string();
                let found =
                    jump.listed(&query).into_iter().flat_map(|(_, commands)| commands).nth(jump.selected).map(|command| command.id.clone());
                if let Some(id) = found {
                    self.jump_act(JumpAct::Run(id), window, cx);
                }
                return;
            }
            JumpAct::Run(id) => {
                let Some(jump) = &mut self.jump else { return };
                let all = jump.path.last().and_then(|parent| parent.children.as_deref()).unwrap_or(&jump.commands);
                let Some(command) = all.iter().find(|command| command.id == id).cloned() else { return };
                if command.is_step_in() {
                    jump.path.push(command);
                    jump.selected = 0;
                    jump.input.update(cx, |input, cx| input.set_text("", cx));
                } else {
                    // Remembered under the id the top list knows it by, so it comes back as a recent.
                    let remembered = command.id.clone();
                    self.ask(move |api| api.engine.record_palette_use(&remembered));
                    self.jump_close(window, cx);
                    if let Some(action) = command.run {
                        self.jump_perform(action, window, cx);
                    }
                }
            }
        }
        cx.notify();
    }

    /// A command's action as the window's own acts: the same ones a click would be.
    fn jump_perform(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let go = |shell: &mut Shell, act: Act, window: &mut Window, cx: &mut Context<Shell>| shell.run(act, window, cx);
        match action {
            Action::StartAgent { provider, path } => {
                if let Some(provider) = Provider::from_raw(&provider) {
                    go(self, Act::StartAgent { path, provider }, window, cx);
                }
            }
            Action::HostedTerminal { path } => go(self, Act::NewTerminal { path }, window, cx),
            Action::OpenPodInCursor { project_id, slug } => {
                let paths: Vec<String> = self
                    .pod(project_id, &slug)
                    .map(|pod| pod.members.iter().map(|member| member.worktree.path.clone()).collect())
                    .unwrap_or_default();
                go(self, Act::OpenInCursor(paths), window, cx);
            }
            Action::OpenInCursor { path } => go(self, Act::OpenInCursor(vec![path]), window, cx),
            Action::BringCursorToFront { paths } => go(self, Act::OpenInCursor(paths), window, cx),
            Action::OpenTerminal { path } => go(self, Act::OpenInTerminal(vec![path]), window, cx),
            Action::RevealInFinder { path } => go(self, Act::RevealInFinder(path), window, cx),
            Action::Show(page) => go(self, Act::Open { page, beside: false }, window, cx),
            Action::RefreshWorkbench | Action::Refresh => go(self, Act::Refresh, window, cx),
            Action::CycleSidebarFold => {
                // Every head back to how it starts: unfolded.
                self.folds.clear();
            }
            Action::CloseTab => go(self, Act::CloseShowingTab, window, cx),
            Action::SplitPane(axis) => {
                let pane = self.selection.layout.focused;
                go(self, Act::SplitPane { pane, axis }, window, cx);
            }
            Action::ClosePane => {
                let pane = self.selection.layout.focused;
                go(self, Act::ClosePane(pane), window, cx);
            }
            Action::FocusPane(offset) => self.panes(|layout| layout.focus_offset(offset)),
            Action::ResumeInApp { session_id } => {
                let found = self
                    .snapshot
                    .past
                    .iter()
                    .find(|(_, sessions)| sessions.iter().any(|session| session.id() == session_id))
                    .map(|(path, _)| path.clone());
                if let Some(path) = found {
                    go(self, Act::Resume { path, session: session_id }, window, cx);
                }
            }
            Action::MainView(view) => go(self, Act::ShowMainView(view), window, cx),
            Action::DockApp { id } => {
                go(self, Act::ShowMainView(MainView::DockedApps), window, cx);
                go(self, Act::Docked(crate::docked::DockedAct::Pick(id)), window, cx);
            }
            Action::GitOpsPullRequests => {
                go(self, Act::ShowMainView(MainView::GitOps), window, cx);
                go(self, Act::Pulls(crate::pulls::PullsAct::Show { all: false }), window, cx);
            }
            Action::GitOpsDeploys { repo } => {
                go(self, Act::ShowMainView(MainView::GitOps), window, cx);
                go(self, Act::GitOps(crate::gitops::GitOpsAct::Show(repo)), window, cx);
            }
            Action::ActivateTab(target) => go(self, Act::SelectTab(target), window, cx),
            Action::SelectTab(offset) => go(self, Act::StepTab(offset), window, cx),
            Action::Settings { shortcuts } => {
                let tab = shortcuts.then_some(baboon_core::settings_catalog::Tab::Shortcuts);
                go(self, Act::Settings(crate::settings::SettingsAct::Open(tab)), window, cx);
            }
            Action::OpenWorkbench(target) => match target {
                Target::Pod { project_id, slug } => go(self, Act::OpenPod { project: project_id, slug }, window, cx),
                Target::Worktree { path } => go(self, Act::OpenWorktree { path }, window, cx),
                Target::Space { id } => go(self, Act::Grotto(crate::grotto::GrottoAct::OpenSpace(id)), window, cx),
            },
            Action::OpenFolderAsSpace => go(self, Act::Grotto(crate::grotto::GrottoAct::ChooseFolders), window, cx),
            Action::StashClipboard => {
                let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()).filter(|text| !text.trim().is_empty()) else {
                    return;
                };
                self.ask(move |api| {
                    if let Some(stash) = api.engine.stash.as_mut() {
                        // What is being written in the composer is put back after.
                        let draft = std::mem::replace(&mut stash.draft, text);
                        stash.send(baboon_core::time::now_seconds());
                        stash.draft = draft;
                    }
                });
            }
            Action::NewPod => go(self, Act::Sheet(crate::sheets::SheetAct::NewPod(None)), window, cx),
            Action::NewRepository => go(self, Act::Repo(crate::repo_sheets::RepoAct::New), window, cx),
            Action::ExploreGitHub => go(self, Act::Repo(crate::repo_sheets::RepoAct::Explore), window, cx),
            Action::RunRoutine(id) => go(self, Act::Routines(crate::routines::RoutinesAct::Run(id)), window, cx),
            Action::ShowRoutines | Action::NewRoutine => {
                go(self, Act::ShowMainView(MainView::Pods), window, cx);
                go(self, Act::SetKind(PodKind::Routines), window, cx);
                if action == Action::NewRoutine {
                    go(self, Act::Routines(crate::routines::RoutinesAct::New), window, cx);
                }
            }
            Action::BackUp => go(self, Act::Backup(crate::backup_sheets::BackupAct::OpenBackup), window, cx),
            Action::Restore => go(self, Act::Backup(crate::backup_sheets::BackupAct::OpenRestore), window, cx),
            Action::Zoom(steps) => go(self, Act::ZoomBy(steps), window, cx),
            Action::ZoomReset => go(self, Act::SetZoom(1.0), window, cx),
            Action::NextFavouriteTheme => go(self, Act::CycleTheme, window, cx),
            Action::SetTheme(id) => go(self, Act::SetTheme(id), window, cx),
            Action::NewProject => go(self, Act::Project(crate::project_sheet::ProjectAct::New), window, cx),
            Action::OpenToSide(content) => go(self, Act::Column(crate::columns::ColumnAct::OpenToSide(content)), window, cx),
            Action::CloseColumn(id) => go(self, Act::Column(crate::columns::ColumnAct::Close(id)), window, cx),
            Action::CloseOtherColumns => {
                if let Some(id) = self.selection.focused_column {
                    go(self, Act::Column(crate::columns::ColumnAct::CloseOthers(id)), window, cx)
                }
            }
            Action::TogglePetsStage => go(self, Act::Pets(crate::pets::PetAct::ToggleStage), window, cx),
            Action::TogglePetSounds => go(self, Act::Pets(crate::pets::PetAct::ToggleSounds), window, cx),
        }
        cx.notify();
    }
}

fn state_title(state: baboon_core::sessions::State) -> &'static str {
    match state {
        baboon_core::sessions::State::Working => "Working",
        baboon_core::sessions::State::Waiting => "Waiting",
        baboon_core::sessions::State::Ended => "Ended",
    }
}

// MARK: Drawing

/// The app's own glyph for a system symbol's name.
fn glyph(symbol: &str) -> &'static str {
    match symbol {
        "apple.terminal" | "terminal" => "terminal",
        "arrow.clockwise" | "arrow.clockwise.circle" => "refresh",
        "arrow.triangle.pull" => "pull-request",
        "clock.arrow.circlepath" => "clock",
        "folder" => "folder",
        "folder.badge.plus" | "plus.rectangle.on.folder" => "folder-plus",
        "gearshape" => "gear",
        "keyboard" => "command",
        "paintpalette" => "brush",
        "play.circle" => "play",
        "plus.circle" => "plus",
        "plus.magnifyingglass" => "zoom-in",
        "minus.magnifyingglass" => "zoom-out",
        "1.magnifyingglass" => "search",
        "point.3.connected.trianglepath.dotted" => "branch",
        "rectangle.split.2x1" => "split-right",
        "rectangle.split.1x2" => "split-down",
        "rectangle.badge.xmark" | "xmark.square" => "x",
        "shippingbox.fill" => "box",
        "square.grid.2x2" | "square.grid.2x2.fill" | "house.fill" => "grid",
        "mountain.2.fill" => "cave",
        "macwindow.on.rectangle" => "dock",
        "macwindow" | "macwindow.badge.plus" => "code",
        "network" => "globe",
        "externaldrive.badge.plus" | "externaldrive.badge.timemachine" | "square.and.arrow.down.on.square" => "arrow-down",
        "arrow.left.square" | "arrow.right.square" | "rectangle.righthalf.inset.filled.arrow.right" => "sidebar",
        "doc.on.clipboard" => "file-text",
        "arrow.up.left.and.arrow.down.right" | "arrow.down.right.and.arrow.up.left" => "chevron-updown",
        "circle" => "circle",
        "flame" | "flame.fill" => "flame",
        "waveform.path.ecg" => "pulse",
        "mountain.2" => "cave",
        "arrow.triangle.branch" => "graph",
        "building.columns" => "box",
        "flag.checkered" => "pull-request",
        "sun.max" => "sun",
        "pencil" | "pencil.line" | "plus.forwardslash.minus" => "brush",
        "chevron.left.forwardslash.chevron.right" | "curlybraces" => "code",
        "dock.rectangle" => "dock",
        "rectangle" => "grid",
        _ => "dot",
    }
}

fn mark(shell: &Shell, shown: &Icon) -> Div {
    let palette = &shell.palette;
    let slot = div().flex().flex_none().items_center().justify_center().size(pt(22.0));
    match shown {
        Icon::Symbol(name) => slot.child(icon(glyph(name)).size(pt(14.0)).text_color(palette.accent)),
        Icon::Provider(raw) => match Provider::from_raw(raw) {
            Some(provider) => slot.child(provider_mark(provider, 16.0)),
            None => slot.child(icon("bubble").size(pt(14.0)).text_color(palette.secondary())),
        },
        Icon::Tint(path) => slot.child(div().size(pt(10.0)).rounded_full().bg(worktree_tint(shell, path))),
    }
}

fn keycap(palette: &Palette, text: &str) -> Div {
    let text = &baboon_core::say::said(text);
    div()
        .flex_none()
        .px(pt(6.0))
        .py(pt(1.0))
        .rounded(pt(4.0))
        .bg(palette.primary(0.07))
        .border_1()
        .border_color(palette.primary(0.12))
        .text_size(pt(10.5))
        .text_color(palette.secondary())
        .child(text.to_string())
}

/// What a key does here, for the line at the foot.
fn hint(palette: &Palette, keys: &str, what: &'static str) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(5.0))
        .child(keycap(palette, keys))
        .child(div().text_size(pt(11.0)).text_color(palette.secondary()).child(what))
}

pub fn overlay(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let jump = shell.jump.as_ref()?;
    let palette = &shell.palette;
    let query = jump.input.read(cx).text().to_string();
    let sections = jump.listed(&query);
    let mut list =
        div().id("jump-list").flex().flex_col().flex_1().min_h_0().gap(pt(2.0)).p(pt(8.0)).track_scroll(&jump.scroll).overflow_y_scroll();
    let mut index = 0;
    // Where the selected row is among the list's children, the section heads counted.
    let (mut child, mut selected_child) = (0usize, None);
    let mut steps_in = false;
    for (section, commands) in &sections {
        child += 1;
        list = list.child(
            div()
                .px(pt(12.0))
                .pt(pt(10.0))
                .pb(pt(4.0))
                .text_size(pt(10.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.tertiary())
                .child(section.title().to_uppercase()),
        );
        for command in commands {
            let (at, id) = (index, command.id.clone());
            let selected = at == jump.selected;
            if selected {
                selected_child = Some(child);
                steps_in = command.is_step_in();
            }
            child += 1;
            index += 1;
            list = list.child(
                div()
                    .id(SharedString::from(format!("jump-{}-{}", section.title(), command.id)))
                    .flex()
                    .items_center()
                    .gap(pt(10.0))
                    .px(pt(10.0))
                    .flex_none()
                    .h(pt(42.0))
                    .rounded(pt(8.0))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .cursor_pointer()
                    .when(selected, |this| this.bg(selection(palette)).border_color(selection_edge(palette)))
                    .on_mouse_move(cx.listener(move |this, _, window, cx| {
                        if this.jump.as_ref().is_some_and(|jump| jump.selected != at) {
                            this.run(Act::Jump(JumpAct::Hover(at)), window, cx);
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Jump(JumpAct::Run(id.clone())), window, cx)))
                    .child(mark(shell, &command.icon))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(pt(12.0))
                                    .when(selected, |this| this.font_weight(FontWeight::SEMIBOLD))
                                    .child(command.title.clone()),
                            )
                            .children(command.subtitle.as_ref().map(|subtitle| {
                                div().truncate().text_size(pt(10.0)).text_color(palette.secondary()).child(subtitle.clone())
                            })),
                    )
                    .children(command.shortcut.as_ref().map(|shortcut| keycap(palette, shortcut)))
                    .children(command.is_step_in().then(|| icon("chevron-right").size(pt(11.0)).text_color(palette.tertiary()))),
            );
        }
    }
    let empty = index == 0;
    let panel = div()
        .id("jump-panel")
        .key_context(CONTEXT)
        .on_action(cx.listener(|this, _: &Up, window, cx| this.run(Act::Jump(JumpAct::Move(-1)), window, cx)))
        .on_action(cx.listener(|this, _: &Down, window, cx| this.run(Act::Jump(JumpAct::Move(1)), window, cx)))
        .on_click(|_, _, cx| cx.stop_propagation())
        .flex()
        .flex_col()
        .w(pt(640.0))
        .max_h(pt(520.0))
        .rounded(pt(14.0))
        .bg(crate::sheets::ground(palette))
        .border_1()
        .border_color(palette.primary(0.14))
        .shadow_lg()
        .overflow_hidden()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(10.0))
                .h(pt(54.0))
                .px(pt(16.0))
                .border_b_1()
                .border_color(palette.primary(0.1))
                .child(icon("search").size(pt(15.0)).text_color(palette.secondary()))
                .children(jump.path.last().map(|parent| {
                    div()
                        .flex_none()
                        .px(pt(8.0))
                        .py(pt(3.0))
                        .rounded_full()
                        .bg(palette.accent.opacity(0.16))
                        .text_size(pt(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(parent.title.clone())
                }))
                .child(div().flex().flex_1().min_w_0().text_size(pt(15.0)).line_height(pt(22.0)).child(jump.input.clone()))
                .child(keycap(palette, if jump.path.is_empty() { "esc" } else { "esc ‹" })),
        )
        .child(if empty {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(pt(6.0))
                .py(pt(28.0))
                .child(div().text_size(pt(13.0)).text_color(palette.secondary()).child(format!("Nothing matches “{query}”")))
                .child(
                    div()
                        .text_size(pt(11.0))
                        .text_color(palette.tertiary())
                        .child("Try a view, a pod's name or ticket, a repository, or an action"),
                )
                .into_any_element()
        } else {
            list.into_any_element()
        })
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(14.0))
                .h(pt(34.0))
                .px(pt(16.0))
                .border_t_1()
                .border_color(palette.primary(0.1))
                .child(hint(palette, "↑↓", "move"))
                .child(hint(palette, "↩", if steps_in { "open" } else { "run" }))
                .child(hint(palette, "esc", if jump.path.is_empty() { "close" } else { "back" }))
                .child(div().flex_1())
                .child(hint(palette, "⌘P", "this")),
        );
    if jump.reveal.take() {
        if let Some(child) = selected_child {
            jump.scroll.scroll_to_item(child);
        }
    }
    Some(
        div()
            .id("jump-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .flex()
            .items_start()
            .justify_center()
            .pt(pt(72.0))
            .bg(gpui::black().opacity(0.18))
            .on_click(cx.listener(|this, _, window, cx| this.run(Act::Jump(JumpAct::Close), window, cx)))
            .child(panel)
            .into_any_element(),
    )
}

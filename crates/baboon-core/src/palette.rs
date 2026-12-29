//! The palette (⌘P): one thing it can do is a title to read, words to find it by, a shortcut to
//! learn, and either something to run or a list to step into. Built fresh each time the palette
//! shows, from what is open right now.
//!
//! A command carries an `Action` — a value naming what to do — rather than
//! a closure: the window runs it against its own state. `Context` is everything the list is
//! built from, gathered by the window from snapshots it already has; building the list reads
//! nothing from disk.

use crate::panes::{Axis, Page, Target};
use crate::window::{ColumnContent, MainView};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq)]
pub enum Icon {
    Symbol(String),
    /// A provider's mark, by its raw id.
    Provider(String),
    /// A worktree's colour, as its chip and its sidebar section carry it.
    Tint(String),
}

fn symbol(name: &str) -> Icon {
    Icon::Symbol(name.to_string())
}

/// What a command does when run.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    StartAgent { provider: String, path: String },
    HostedTerminal { path: String },
    OpenPodInCursor { project_id: Uuid, slug: String },
    OpenInCursor { path: String },
    OpenTerminal { path: String },
    RevealInFinder { path: String },
    Show(Page),
    BringCursorToFront { paths: Vec<String> },
    RefreshWorkbench,
    CycleSidebarFold,
    CloseTab,
    SplitPane(Axis),
    ClosePane,
    FocusPane(i64),
    ResumeInApp { session_id: String },
    MainView(MainView),
    DockApp { id: String },
    GitOpsPullRequests,
    GitOpsDeploys { repo: String },
    ActivateTab(Target),
    SelectTab(i64),
    Settings { shortcuts: bool },
    OpenWorkbench(Target),
    OpenFolderAsSpace,
    StashClipboard,
    NewPod,
    NewRepository,
    ExploreGitHub,
    RunRoutine(Uuid),
    NewRoutine,
    ShowRoutines,
    NewProject,
    BackUp,
    Restore,
    Refresh,
    OpenToSide(ColumnContent),
    CloseColumn(Uuid),
    CloseOtherColumns,
    Zoom(i64),
    ZoomReset,
    NextFavouriteTheme,
    SetTheme(String),
    TogglePetsStage,
    TogglePetSounds,
}

/// The palette's groups, in the order they are listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Section {
    Recent,
    Here,
    Running,
    Past,
    Go,
    Pods,
    Actions,
}

impl Section {
    pub const ALL: [Section; 7] =
        [Section::Recent, Section::Here, Section::Running, Section::Past, Section::Go, Section::Pods, Section::Actions];

    pub fn title(self) -> &'static str {
        match self {
            Section::Recent => "Recent",
            Section::Here => "This pod",
            Section::Running => "Running in this pod",
            Section::Past => "Past sessions in this pod",
            Section::Go => "Go to",
            Section::Pods => "Pods",
            Section::Actions => "Actions",
        }
    }

    /// How many are listed while the field is empty; searching lists every match.
    pub fn resting_limit(self) -> usize {
        match self {
            Section::Recent => 5,
            // The common starts; the rest is a keystroke away.
            Section::Here => 8,
            Section::Past | Section::Pods => 6,
            _ => usize::MAX,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub icon: Icon,
    pub section: Section,
    pub keywords: Vec<String>,
    pub shortcut: Option<String>,
    /// Found by search only, never listed while the field is empty: the spelled-out forms of a
    /// step-in ("New Codex session in baboon") would otherwise crowd the list.
    pub search_only: bool,
    /// A step-in: Return shows these instead of running anything; Esc comes back.
    pub children: Option<Vec<Command>>,
    pub run: Option<Action>,
}

impl Command {
    fn new(id: impl Into<String>, title: impl Into<String>, icon: Icon, section: Section) -> Command {
        Command {
            id: id.into(),
            title: title.into(),
            subtitle: None,
            icon,
            section,
            keywords: Vec::new(),
            shortcut: None,
            search_only: false,
            children: None,
            run: None,
        }
    }

    fn subtitle(mut self, subtitle: impl Into<String>) -> Command {
        self.subtitle = Some(subtitle.into());
        self
    }

    fn keywords<S: AsRef<str>>(mut self, keywords: impl IntoIterator<Item = S>) -> Command {
        self.keywords.extend(keywords.into_iter().map(|word| word.as_ref().to_string()));
        self
    }

    fn shortcut(mut self, shortcut: &str) -> Command {
        self.shortcut = Some(crate::say::said(shortcut));
        self
    }

    fn search_only(mut self, only: bool) -> Command {
        self.search_only = only;
        self
    }

    fn runs(mut self, action: Action) -> Command {
        self.run = Some(action);
        self
    }

    fn steps_into(mut self, children: Vec<Command>) -> Command {
        self.children = Some(children);
        self
    }

    pub fn is_step_in(&self) -> bool {
        self.children.is_some()
    }
}

// MARK: Finding

/// Finding commands: every word of the query must begin some word of the command's title,
/// subtitle or keywords ("cod api" finds "New Codex session in acme-api"); failing that,
/// the whole query word somewhere in the title. Lower scores list first.
pub fn score(command: &Command, query: &str) -> Option<usize> {
    let query = query.to_lowercase();
    let tokens: Vec<&str> = query.split_whitespace().collect();
    if tokens.is_empty() {
        return (!command.search_only).then_some(0);
    }
    let title = command.title.to_lowercase();
    let all = format!("{title} {} {}", command.subtitle.as_deref().unwrap_or("").to_lowercase(), command.keywords.join(" ").to_lowercase());
    let words: Vec<&str> = all.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).collect();
    let mut score = 0;
    for token in tokens {
        score += match words.iter().position(|word| word.starts_with(token)) {
            Some(index) => index,
            None => 20 + title[..title.find(token)?].chars().count(),
        };
    }
    Some(score)
}

/// What the palette lists for a query: the matching commands in their sections, best first
/// while searching, each section cut to its resting length while the field is empty.
pub fn listed<'a>(commands: &'a [Command], query: &str) -> Vec<(Section, Vec<&'a Command>)> {
    let searching = !query.trim().is_empty();
    let mut grouped: HashMap<Section, Vec<(&Command, usize)>> = HashMap::new();
    for command in commands {
        if let Some(score) = score(command, query) {
            grouped.entry(command.section).or_default().push((command, score));
        }
    }
    Section::ALL
        .into_iter()
        .filter_map(|section| {
            let mut list = grouped.remove(&section)?;
            if searching {
                list.sort_by_key(|(_, score)| *score);
            }
            let limit = if searching { usize::MAX } else { section.resting_limit() };
            Some((section, list.into_iter().take(limit).map(|(command, _)| command).collect()))
        })
        .collect()
}

/// The selection after an arrow key, wrapping at either end.
pub fn moved(selected: usize, delta: i64, count: usize) -> usize {
    if count == 0 {
        return 0;
    }
    (selected as i64 + delta).rem_euclid(count as i64) as usize
}

/// The recents after a command was used: most recent first, eight kept.
pub fn recorded(recents: &[String], id: &str) -> Vec<String> {
    std::iter::once(id.to_string()).chain(recents.iter().filter(|recent| *recent != id).cloned()).take(8).collect()
}

/// "just now", "5m ago", "3h ago", "2d ago".
pub fn relative_short(then: f64, now: f64) -> String {
    let seconds = now - then;
    if seconds < 60.0 {
        return "just now".to_string();
    }
    let minutes = (seconds / 60.0) as i64;
    if minutes < 60 {
        return format!("{minutes}m ago");
    }
    let hours = minutes / 60;
    if hours < 24 {
        return format!("{hours}h ago");
    }
    format!("{}d ago", hours / 24)
}

// MARK: What the list is built from

/// A worktree the Workbench covers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Place {
    pub path: String,
    pub repo_name: String,
    pub folder_name: String,
    pub branch: Option<String>,
}

/// The pod whose Workbench is showing.
#[derive(Debug, Clone, PartialEq)]
pub struct HerePod {
    pub project_id: Uuid,
    pub slug: String,
    pub member_paths: Vec<String>,
    /// Whether its Cursor windows are open.
    pub open_in_cursor: bool,
}

/// Something running in one of the pod's worktrees, as the sidebar lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Running {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub repo_name: String,
    /// In a terminal the app hosts, rather than elsewhere on this Mac.
    pub hosted: bool,
    /// The session's provider (raw id, title) and its state's title, when it is an agent.
    pub session: Option<(String, String, String)>,
    pub is_terminal: bool,
    pub ports: Vec<u16>,
    /// The face a row click opens.
    pub page: Page,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Past {
    pub id: String,
    pub title: String,
    pub provider: String,
    pub provider_title: String,
    pub last_activity: f64,
    pub repo_name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tab {
    pub target: Target,
    pub title: String,
    /// The lone worktree it shows is a repository's main checkout.
    pub is_main: bool,
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PodEntry {
    pub project_id: Uuid,
    pub slug: String,
    pub name: String,
    pub issues: Vec<String>,
    pub repo_names: Vec<String>,
    /// Named when pods of several projects are listed together.
    pub project_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoutineEntry {
    pub id: Uuid,
    pub name: String,
    pub project: String,
    pub what_it_runs: String,
    pub agent: String,
    pub invocation: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ThemeEntry {
    pub id: String,
    pub name: String,
    pub tagline: String,
    pub light: bool,
    pub favourite: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Context {
    /// The tab in front, when a Workbench is showing, with its worktrees.
    pub workbench: Option<Target>,
    pub worktrees: Vec<Place>,
    pub pod: Option<HerePod>,
    /// The enabled providers: raw id and title.
    pub providers: Vec<(String, String)>,
    pub terminal_name: Option<String>,
    /// The sidebar fold button's next action: its title and icon.
    pub sidebar_fold: (String, String),
    pub panes_split: bool,
    pub running: Vec<Running>,
    pub past: Vec<Past>,
    pub now: f64,
    pub main_views: Vec<MainView>,
    /// The docked apps, when that tab is in the bar: id and name.
    pub docked_apps: Vec<(String, String)>,
    pub git_ops_repos: Vec<String>,
    pub tabs: Vec<Tab>,
    pub pods: Vec<PodEntry>,
    /// The Grotto's spaces (id, name, folders); `None` while the Grotto is off.
    pub spaces: Option<Vec<(Uuid, String, Vec<String>)>>,
    pub has_selected_project: bool,
    pub has_projects: bool,
    /// The routines that can run right now.
    pub routines: Vec<RoutineEntry>,
    /// What can open in a column of its own beside what is in front.
    pub side_views: Vec<MainView>,
    pub side_tabs: Vec<(Target, String)>,
    /// The focused column, while the window is split.
    pub focused_column: Option<Uuid>,
    pub zoom: f64,
    pub theme_id: String,
    pub theme_name: String,
    pub themes: Vec<ThemeEntry>,
    pub next_favourite_theme: Option<String>,
    /// While pets are about: whether any is backstage, and whether they are heard.
    pub pets: Option<(bool, bool)>,
    pub recents: Vec<String>,
}

fn last_component(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path)
}

/// Everything the palette offers right now. The order within a section is the order here;
/// "This pod" is empty unless a pod's Workbench is showing.
pub fn commands(context: &Context) -> Vec<Command> {
    let mut out = Vec::new();
    out.extend(here(context));
    out.extend(running(context));
    out.extend(past(context));
    out.extend(go(context));
    out.extend(pods(context));
    out.extend(actions(context));
    // Recent: the same commands again, under their own head, so the last few are one keystroke away.
    let mut recent: Vec<Command> = Vec::new();
    for id in &context.recents {
        if let Some(found) = out.iter().find(|command| &command.id == id) {
            recent.push(Command { section: Section::Recent, search_only: false, ..found.clone() });
        }
    }
    recent.extend(out);
    recent
}

/// One command per worktree when the pod has one; a step-in listing the worktrees when it has
/// several — plus, found by search alone, the spelled-out form for each.
fn per_worktree(
    id: &str,
    title: &str,
    icon: Icon,
    keywords: &[&str],
    worktrees: &[Place],
    step_in_subtitle: &str,
    action: impl Fn(&Place) -> Action,
) -> Vec<Command> {
    if let [only] = worktrees {
        return vec![Command::new(id, title, icon, Section::Here)
            .subtitle(&only.repo_name)
            .keywords(keywords)
            .keywords([&only.repo_name])
            .runs(action(only))];
    }
    let children = worktrees
        .iter()
        .map(|wt| {
            let branch = wt.branch.as_ref().map(|branch| format!(" · {branch}")).unwrap_or_default();
            Command::new(format!("{id}.{}", wt.path), &wt.repo_name, Icon::Tint(wt.path.clone()), Section::Here)
                .subtitle(format!("{}{branch}", wt.folder_name))
                .keywords([&wt.repo_name])
                .runs(action(wt))
        })
        .collect();
    let mut out =
        vec![Command::new(id, title, icon.clone(), Section::Here).subtitle(step_in_subtitle).keywords(keywords).steps_into(children)];
    out.extend(worktrees.iter().map(|wt| {
        Command::new(format!("{id}.{}.flat", wt.path), format!("{title} in {}", wt.repo_name), icon.clone(), Section::Here)
            .subtitle(&wt.folder_name)
            .keywords(keywords)
            .keywords([&wt.repo_name])
            .search_only(true)
            .runs(action(wt))
    }));
    out
}

fn here(context: &Context) -> Vec<Command> {
    let worktrees = &context.worktrees;
    if context.workbench.is_none() || worktrees.is_empty() {
        return Vec::new();
    }
    let here = Section::Here;
    let mut out = Vec::new();
    for (provider, title) in &context.providers {
        out.extend(per_worktree(
            &format!("agent.{provider}"),
            &format!("New {title} session"),
            Icon::Provider(provider.clone()),
            &["agent", "start", "chat", provider],
            worktrees,
            "a terminal inside Baboon.sh, in one of these repositories",
            |wt| Action::StartAgent { provider: provider.clone(), path: wt.path.clone() },
        ));
    }
    out.extend(per_worktree(
        "terminal.here",
        "New terminal here",
        symbol("terminal"),
        &["shell", "zsh", "hosted"],
        worktrees,
        "a shell inside Baboon.sh, in one of these repositories",
        |wt| Action::HostedTerminal { path: wt.path.clone() },
    ));

    // Cursor: the whole pod at once, or one repository.
    let editor = ["editor", "window"];
    match (&context.pod, worktrees.as_slice()) {
        (Some(pod), [_, _, ..]) => {
            let mut children = vec![Command::new("cursor.pod", "Every repository", symbol("macwindow.on.rectangle"), here)
                .subtitle(format!("{} windows, one per worktree", worktrees.len()))
                .runs(Action::OpenPodInCursor { project_id: pod.project_id, slug: pod.slug.clone() })];
            children.extend(worktrees.iter().map(|wt| {
                Command::new(format!("cursor.{}", wt.path), &wt.repo_name, Icon::Tint(wt.path.clone()), here)
                    .subtitle(&wt.folder_name)
                    .runs(Action::OpenInCursor { path: wt.path.clone() })
            }));
            out.push(
                Command::new("cursor", "Open in Cursor", symbol("macwindow"), here)
                    .subtitle("every repository, or one")
                    .keywords(editor)
                    .steps_into(children),
            );
            out.extend(worktrees.iter().map(|wt| {
                Command::new(
                    format!("cursor.{}.flat", wt.path),
                    format!("Open {} in Cursor", wt.repo_name),
                    Icon::Tint(wt.path.clone()),
                    here,
                )
                .subtitle(&wt.folder_name)
                .keywords(editor)
                .search_only(true)
                .runs(Action::OpenInCursor { path: wt.path.clone() })
            }));
        }
        (_, [first, ..]) => out.push(
            Command::new("cursor", "Open in Cursor", symbol("macwindow"), here)
                .subtitle(&first.repo_name)
                .keywords(editor)
                .runs(Action::OpenInCursor { path: first.path.clone() }),
        ),
        _ => {}
    }

    // The terminal app of the user's choosing, outside Baboon.sh.
    let terminal_name = context.terminal_name.as_deref().unwrap_or("your terminal app");
    out.extend(per_worktree(
        "terminal.app",
        &format!("Open in {terminal_name}"),
        symbol("apple.terminal"),
        &["terminal", "window", "iterm", "ghostty", "kitty", "wezterm"],
        worktrees,
        "a window at one of these repositories",
        |wt| Action::OpenTerminal { path: wt.path.clone() },
    ));
    // The Finder, the one way out of the app that is not an editor or a terminal.
    out.extend(per_worktree(
        "finder",
        &crate::say::said("Reveal in Finder"),
        symbol("folder"),
        &["finder", "folder", "show", "reveal", "open"],
        worktrees,
        &crate::say::said("one of these repositories' folders, in the Finder"),
        |wt| Action::RevealInFinder { path: wt.path.clone() },
    ));

    // Pages.
    out.push(
        Command::new("page.overview", "Overview", symbol("square.grid.2x2"), here)
            .subtitle("one card per repository")
            .keywords(["cards", "summary"])
            .runs(Action::Show(Page::Overview)),
    );
    out.extend(per_worktree(
        "page.graph",
        "Commit Graph",
        symbol("point.3.connected.trianglepath.dotted"),
        &["history", "log", "commits", "branches"],
        worktrees,
        "the history of one of these repositories",
        |wt| Action::Show(Page::graph(&wt.path)),
    ));
    out.extend(per_worktree(
        "page.changes",
        "Changes",
        symbol("plus.forwardslash.minus"),
        &["diff", "git", "status", "staged"],
        worktrees,
        "the working tree of one of these repositories",
        |wt| Action::Show(Page::changes(&wt.path)),
    ));

    if let Some(pod) = context.pod.as_ref().filter(|pod| pod.open_in_cursor) {
        out.push(
            Command::new("cursor.front", "Bring Cursor windows to front", symbol("macwindow.badge.plus"), here)
                .keywords(["raise", "show"])
                .runs(Action::BringCursorToFront { paths: pod.member_paths.clone() }),
        );
    }
    out.push(
        Command::new("pod.refresh", "Refresh this pod", symbol("arrow.clockwise"), here)
            .subtitle("changes, trees, history, what runs")
            .keywords(["reload", "rescan"])
            .runs(Action::RefreshWorkbench),
    );
    out.push(
        Command::new("sidebar.fold", &context.sidebar_fold.0, symbol(&context.sidebar_fold.1), here)
            .keywords(["sidebar", "fold", "collapse", "expand"])
            .runs(Action::CycleSidebarFold),
    );
    out.push(
        Command::new("tab.close", "Close this tab", symbol("xmark.square"), here)
            .subtitle("the pod stays")
            .keywords(["workbench"])
            .shortcut("⇧⌘W")
            .runs(Action::CloseTab),
    );
    // The panes: split the focused one, close it when there are others.
    out.push(
        Command::new("pane.split.right", "Split pane right", symbol("rectangle.split.2x1"), here)
            .subtitle("this page beside itself, for another next to it")
            .keywords(["panes", "side by side", "editor group"])
            .shortcut("⌘\\")
            .runs(Action::SplitPane(Axis::Horizontal)),
    );
    out.push(
        Command::new("pane.split.down", "Split pane down", symbol("rectangle.split.1x2"), here)
            .subtitle("this page above another")
            .keywords(["panes", "stacked", "editor group"])
            .shortcut("⌥⌘\\")
            .runs(Action::SplitPane(Axis::Vertical)),
    );
    if context.panes_split {
        out.push(
            Command::new("pane.close", "Close this pane", symbol("rectangle.badge.xmark"), here)
                .subtitle("what it shows keeps running")
                .keywords(["panes", "split"])
                .shortcut("⌃⌘W")
                .runs(Action::ClosePane),
        );
        out.push(
            Command::new("pane.next", "Next pane", symbol("rectangle.righthalf.inset.filled.arrow.right"), here)
                .keywords(["panes", "focus"])
                .shortcut("⌥⌘]")
                .runs(Action::FocusPane(1)),
        );
    }
    out
}

/// Everything running in the pod's worktrees, as the sidebar lists it — agents in terminals
/// the app hosts, agents and shells and servers running elsewhere on this Mac — each opening
/// on the face a row click opens.
fn running(context: &Context) -> Vec<Command> {
    if context.workbench.is_none() {
        return Vec::new();
    }
    context
        .running
        .iter()
        .map(|item| {
            let place = if item.hosted { "in Baboon.sh" } else { "elsewhere on this Mac" };
            let icon = match &item.session {
                Some((provider, _, _)) => Icon::Provider(provider.clone()),
                None if item.is_terminal => symbol("terminal"),
                None if !item.ports.is_empty() => symbol("network"),
                None => symbol("apple.terminal"),
            };
            let mut keywords = vec!["running".to_string(), "live".to_string(), item.repo_name.clone(), place.to_string()];
            if let Some((_, title, state)) = &item.session {
                keywords.extend(["session".to_string(), "agent".to_string(), title.clone(), state.clone()]);
            }
            if !item.ports.is_empty() {
                keywords.extend(["server".to_string(), "port".to_string()]);
                keywords.extend(item.ports.iter().map(u16::to_string));
            }
            let subtitle: Vec<&str> =
                [item.subtitle.as_str(), item.repo_name.as_str(), place].into_iter().filter(|part| !part.is_empty()).collect();
            Command::new(format!("running.{}", item.id), &item.title, icon, Section::Running)
                .subtitle(subtitle.join(" · "))
                .keywords(keywords)
                .runs(Action::Show(item.page.clone()))
        })
        .collect()
}

/// The pod's sessions that are not running, newest first: each opens to read; "Continue …
/// here" — found by typing — resumes it in a terminal inside the app.
fn past(context: &Context) -> Vec<Command> {
    if context.workbench.is_none() {
        return Vec::new();
    }
    let mut sessions: Vec<&Past> = context.past.iter().collect();
    sessions.sort_by(|a, b| b.last_activity.total_cmp(&a.last_activity));
    let mut out = Vec::new();
    for session in sessions {
        let keywords = ["past", "session", "history", "ended", &session.provider_title, &session.repo_name];
        out.push(
            Command::new(format!("past.{}", session.id), &session.title, Icon::Provider(session.provider.clone()), Section::Past)
                .subtitle(format!(
                    "{} · ended {} · {}",
                    session.provider_title,
                    relative_short(session.last_activity, context.now),
                    session.repo_name
                ))
                .keywords(keywords)
                .runs(Action::Show(Page::agent(&session.id))),
        );
        out.push(
            Command::new(
                format!("past.{}.continue", session.id),
                format!("Continue {} here", session.title),
                symbol("play.circle"),
                Section::Past,
            )
            .subtitle(format!("resumes in a terminal inside Baboon.sh · {}", session.repo_name))
            .keywords(keywords)
            .keywords(["continue", "resume"])
            .search_only(true)
            .runs(Action::ResumeInApp { session_id: session.id.clone() }),
        );
    }
    out
}

fn go(context: &Context) -> Vec<Command> {
    let go = Section::Go;
    let mut out = Vec::new();
    let views = [
        (MainView::Pods, "square.grid.2x2", "⌘1"),
        (MainView::Repos, "building.columns", "⌘2"),
        (MainView::GitOps, "flag.checkered", "⌘3"),
        (MainView::SiliconBurn, "flame", "⌘4"),
        (MainView::PulseDeck, "waveform.path.ecg", "⌘5"),
        (MainView::Grotto, "mountain.2", "⌘6"),
        (MainView::DockedApps, "macwindow.on.rectangle", "⌘7"),
    ];
    for (view, icon, shortcut) in views.into_iter().filter(|(view, _, _)| context.main_views.contains(view)) {
        out.push(
            Command::new(format!("view.{}", view.raw()), view.title(), symbol(icon), go)
                .subtitle("main view")
                .keywords(["view", "switch", "go"])
                .shortcut(shortcut)
                .runs(Action::MainView(view)),
        );
    }
    // Each docked app, straight to the tab with it showing.
    for (id, name) in &context.docked_apps {
        out.push(
            Command::new(format!("dock.{id}"), format!("Dock {name}"), symbol("macwindow.on.rectangle"), go)
                .subtitle("Docked Apps")
                .keywords(["dock", "docked", "app", "window", &name.to_lowercase()])
                .runs(Action::DockApp { id: id.clone() }),
        );
    }
    // Git Ops' two pages, each straight to the row that shows it: the pull requests of every
    // project, and the deploys of one repository.
    out.push(
        Command::new("gitops.pullRequests", "Pull Requests", symbol("arrow.triangle.pull"), go)
            .subtitle("every project · Git Ops")
            .keywords(["pr", "prs", "review", "github", "git ops", "merge"])
            .runs(Action::GitOpsPullRequests),
    );
    for repo in &context.git_ops_repos {
        out.push(
            Command::new(format!("gitops.deploys.{repo}"), format!("Deploys of {repo}"), symbol("shippingbox.fill"), go)
                .subtitle("Git Ops")
                .keywords(["deploy", "ship", "environment", "int", "prod", "git ops", repo])
                .runs(Action::GitOpsDeploys { repo: repo.clone() }),
        );
    }
    for tab in context.tabs.iter().filter(|tab| Some(&tab.target) != context.workbench.as_ref()) {
        let icon = match &tab.target {
            Target::Pod { .. } => "square.grid.2x2.fill",
            _ if tab.is_main => "house.fill",
            _ => "arrow.triangle.branch",
        };
        let subtitle = if tab.issues.is_empty() { "open tab".to_string() } else { format!("{} · open tab", tab.issues.join(", ")) };
        out.push(
            Command::new(format!("tab.{}", tab.title), format!("Switch to {}", tab.title), symbol(icon), go)
                .subtitle(subtitle)
                .keywords(["tab"])
                .keywords(&tab.issues)
                .runs(Action::ActivateTab(tab.target.clone())),
        );
    }
    if context.tabs.len() > 1 {
        out.push(Command::new("tab.next", "Next tab", symbol("arrow.right.square"), go).shortcut("⇧⌘]").runs(Action::SelectTab(1)));
        out.push(Command::new("tab.previous", "Previous tab", symbol("arrow.left.square"), go).shortcut("⇧⌘[").runs(Action::SelectTab(-1)));
    }
    out.push(
        Command::new("settings", "Settings…", symbol("gearshape"), go)
            .keywords(["preferences", "options"])
            .shortcut("⌘,")
            .runs(Action::Settings { shortcuts: false }),
    );
    out.push(
        Command::new("settings.shortcuts", "Keyboard shortcuts", symbol("keyboard"), go)
            .subtitle("every key the app answers to")
            .keywords(["keys", "hotkeys", "glossary", "help"])
            .shortcut("⌘/")
            .runs(Action::Settings { shortcuts: true }),
    );
    out
}

fn pods(context: &Context) -> Vec<Command> {
    let section = Section::Pods;
    let mut out = Vec::new();
    for pod in &context.pods {
        let repos = pod.repo_names.join(", ");
        let mut subtitle = if pod.issues.is_empty() { repos } else { format!("{} · {repos}", pod.issues.join(", ")) };
        if let Some(project) = &pod.project_name {
            subtitle = format!("{subtitle} · {project}");
        }
        let key = format!("{}.{}", pod.project_id.to_string().to_uppercase(), pod.slug);
        let target = Target::Pod { project_id: pod.project_id, slug: pod.slug.clone() };
        out.push(
            Command::new(format!("pod.{key}"), format!("Open {}", pod.name), symbol("square.grid.2x2.fill"), section)
                .subtitle(&subtitle)
                .keywords(["pod", "workbench", &pod.slug])
                .keywords(&pod.issues)
                .keywords(&pod.repo_names)
                .runs(Action::OpenWorkbench(target)),
        );
        out.push(
            Command::new(format!("pod.{key}.cursor"), format!("Open {} in Cursor", pod.name), symbol("macwindow"), section)
                .subtitle(&subtitle)
                .keywords(["pod", "editor", &pod.slug])
                .keywords(&pod.issues)
                .keywords(&pod.repo_names)
                .search_only(true)
                .runs(Action::OpenPodInCursor { project_id: pod.project_id, slug: pod.slug.clone() }),
        );
    }
    // The Grotto's spaces sit with the pods: each opens the same kind of tab.
    if let Some(spaces) = &context.spaces {
        for (id, name, folders) in spaces {
            let folders: Vec<&str> = folders.iter().map(|folder| last_component(folder)).collect();
            out.push(
                Command::new(
                    format!("space.{}", id.to_string().to_uppercase()),
                    format!("Open {name}"),
                    symbol("mountain.2.fill"),
                    section,
                )
                .subtitle(format!("space · {}", folders.join(", ")))
                .keywords(["space", "grotto", "personal", "folder"])
                .keywords(&folders)
                .runs(Action::OpenWorkbench(Target::Space { id: *id })),
            );
        }
        out.push(
            Command::new("space.openFolder", "Open Folder as a Space…", symbol("folder.badge.plus"), section)
                .subtitle("Grotto · any folder, as Cursor opens one")
                .keywords(["space", "grotto", "folder", "open", "workspace"])
                .shortcut("⌘⇧O")
                .runs(Action::OpenFolderAsSpace),
        );
        out.push(
            Command::new("stash.clipboard", "Stash the Clipboard", symbol("doc.on.clipboard"), section)
                .subtitle("Grotto · keep what is copied now")
                .keywords(["stash", "clipboard", "paste", "keep", "grotto"])
                .runs(Action::StashClipboard),
        );
    }
    out
}

fn actions(context: &Context) -> Vec<Command> {
    let section = Section::Actions;
    let split = ["column", "split", "side by side"];
    let mut out = Vec::new();
    if context.has_selected_project {
        out.push(
            Command::new("new.pod", "New Pod…", symbol("plus.circle"), section)
                .subtitle("worktrees for a task or a ticket")
                .keywords(["create", "worktree", "ticket"])
                .shortcut("⌘N")
                .runs(Action::NewPod),
        );
        out.push(
            Command::new("new.repo", "New Repository…", symbol("plus.rectangle.on.folder"), section)
                .keywords(["create", "github", "git init"])
                .shortcut("⌥⌘N")
                .runs(Action::NewRepository),
        );
        out.push(
            Command::new("explore.github", "Explore GitHub…", symbol("square.and.arrow.down.on.square"), section)
                .subtitle("clone a repository, then a pod in it")
                .keywords(["clone", "github", "repositories", "pull", "download"])
                .shortcut("⌥⌘O")
                .runs(Action::ExploreGitHub),
        );
    }
    // Routines: each one runs from here, and a new one is a keystroke away.
    for routine in &context.routines {
        let subtitle: Vec<&str> =
            [routine.project.as_str(), routine.what_it_runs.as_str()].into_iter().filter(|part| !part.is_empty()).collect();
        out.push(
            Command::new(
                format!("routine.{}", routine.id.to_string().to_uppercase()),
                format!("Run {}", routine.name),
                Icon::Provider(routine.agent.clone()),
                section,
            )
            .subtitle(subtitle.join(" · "))
            .keywords(["routine", "run", &routine.invocation, &routine.project])
            .runs(Action::RunRoutine(routine.id)),
        );
    }
    if context.has_projects {
        out.push(
            Command::new("new.routine", "New Routine…", symbol("clock.arrow.circlepath"), section)
                .subtitle("a skill an agent runs again and again, on a click or a schedule")
                .keywords(["create", "routine", "schedule", "standup", "skill", "activity"])
                .runs(Action::NewRoutine),
        );
        out.push(
            Command::new("show.routines", "Show Routines", symbol("clock.arrow.circlepath"), Section::Go)
                .keywords(["routine", "schedule", "standup", "activity"])
                .search_only(true)
                .runs(Action::ShowRoutines),
        );
    }
    out.push(
        Command::new("new.project", "New Project…", symbol("folder.badge.plus"), section)
            .subtitle("a folder of repositories")
            .keywords(["create", "root"])
            .shortcut("⇧⌘N")
            .runs(Action::NewProject),
    );
    if crate::platform::BACKS_UP {
        out.push(
            Command::new("backup", "Back Up Baboon…", symbol("externaldrive.badge.plus"), section)
                .subtitle("sessions, repositories, databases and settings, to one file")
                .keywords(["backup", "export", "migrate", "transfer", "new mac", "archive"])
                .runs(Action::BackUp),
        );
        out.push(
            Command::new("restore", "Restore from Backup…", symbol("externaldrive.badge.timemachine"), section)
                .subtitle("set this Mac up from a backup file")
                .keywords(["restore", "import", "migrate", "transfer", "new mac"])
                .runs(Action::Restore),
        );
    }
    out.push(
        Command::new("refresh", "Refresh", symbol("arrow.clockwise.circle"), section)
            .subtitle("re-read the page in front")
            .keywords(["reload", "rescan", "sync"])
            .shortcut("⌘R")
            .runs(Action::Refresh),
    );
    // The window's columns: anything open beside what is in front, searchable by name.
    for view in &context.side_views {
        out.push(
            Command::new(
                format!("column.main.{}", view.raw()),
                format!("Open {} to the Side", view.title()),
                symbol("rectangle.split.2x1"),
                section,
            )
            .subtitle("a column of its own beside this one")
            .keywords(split)
            .search_only(true)
            .runs(Action::OpenToSide(ColumnContent::Main(*view))),
        );
    }
    for (target, title) in &context.side_tabs {
        out.push(
            Command::new(format!("column.tab.{title}"), format!("Open {title} to the Side"), symbol("rectangle.split.2x1"), section)
                .subtitle("a column of its own beside this one")
                .keywords(split)
                .keywords(["pod"])
                .search_only(true)
                .runs(Action::OpenToSide(ColumnContent::Workbench(target.clone()))),
        );
    }
    if let Some(focused) = context.focused_column {
        out.push(
            Command::new("column.close", "Close this column", symbol("rectangle.badge.xmark"), section)
                .subtitle("what it shows stays open")
                .keywords(["column", "split"])
                .runs(Action::CloseColumn(focused)),
        );
        out.push(
            Command::new("column.others", "Close other columns", symbol("rectangle"), section)
                .subtitle("back to one")
                .keywords(["column", "split", "unsplit"])
                .runs(Action::CloseOtherColumns),
        );
    }
    out.push(
        Command::new("zoom.in", "Zoom In", symbol("plus.magnifyingglass"), section)
            .keywords(["bigger", "larger", "scale"])
            .shortcut("⌘+")
            .runs(Action::Zoom(1)),
    );
    out.push(
        Command::new("zoom.out", "Zoom Out", symbol("minus.magnifyingglass"), section)
            .keywords(["smaller", "scale"])
            .shortcut("⌘−")
            .runs(Action::Zoom(-1)),
    );
    if (context.zoom - 1.0).abs() > 0.001 {
        out.push(
            Command::new("zoom.reset", "Actual Size", symbol("1.magnifyingglass"), section)
                .subtitle("back to 100%")
                .keywords(["zoom", "reset"])
                .shortcut("⌘0")
                .runs(Action::ZoomReset),
        );
    }
    // Themes: the next favourite, each favourite by name, and — by search — any theme at all.
    if let Some(next) = &context.next_favourite_theme {
        out.push(
            Command::new("theme.next", "Next favourite theme", symbol("paintpalette"), section)
                .subtitle(format!("{} → {next}", context.theme_name))
                .keywords(["theme", "appearance", "dark", "light", "night", "day", "switch"])
                .shortcut("⌥⌘T")
                .runs(Action::NextFavouriteTheme),
        );
    }
    for theme in context.themes.iter().filter(|theme| theme.id != context.theme_id) {
        let mut keywords = vec!["theme", "appearance", if theme.light { "light day" } else { "dark night" }];
        if theme.favourite {
            keywords.push("favourite");
        }
        out.push(
            Command::new(
                format!("theme.{}", theme.id),
                format!("Theme: {}", theme.name),
                symbol(if theme.light { "sun.max" } else { "moon" }),
                section,
            )
            .subtitle(&theme.tagline)
            .keywords(keywords)
            .search_only(!theme.favourite)
            .runs(Action::SetTheme(theme.id.clone())),
        );
    }
    if let Some((backstage, heard)) = context.pets {
        out.push(
            Command::new("pets.stage", if backstage { "Let Everyone Out" } else { "Send Everyone Backstage" }, symbol("pawprint"), section)
                .keywords(["pets", "stage"])
                .shortcut("⇧⌘P")
                .runs(Action::TogglePetsStage),
        );
        out.push(
            Command::new(
                "pets.mute",
                if heard { "Mute Pets" } else { "Let Pets Be Heard" },
                symbol(if heard { "speaker.slash" } else { "speaker.wave.2" }),
                section,
            )
            .keywords(["pets", "sound", "quiet"])
            .shortcut("⇧⌘M")
            .runs(Action::TogglePetSounds),
        );
    }
    out
}

// MARK: Recents, in the settings

impl crate::engine::Engine {
    /// The commands used lately, most recent first.
    pub fn palette_recents(&self) -> Vec<String> {
        let stored =
            self.state.extra.get("settings").and_then(|settings| settings.get("paletteRecents")).and_then(|recents| recents.as_array());
        stored.map(|recents| recents.iter().filter_map(|id| id.as_str().map(str::to_string)).collect()).unwrap_or_default()
    }

    /// Remembers a command as recently used.
    pub fn record_palette_use(&mut self, id: &str) {
        let after = recorded(&self.palette_recents(), id);
        let settings = self.state.extra.entry("settings".to_string()).or_insert_with(|| serde_json::json!({}));
        if let Some(settings) = settings.as_object_mut() {
            settings.insert("paletteRecents".to_string(), serde_json::json!(after));
            self.save_quietly();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(repo: &str) -> Place {
        Place {
            path: format!("/w/{repo}.worktrees/{repo}.fix"),
            repo_name: repo.to_string(),
            folder_name: format!("{repo}.fix"),
            branch: Some("fix".into()),
        }
    }

    fn pod_context(repos: &[&str]) -> Context {
        let project_id = Uuid::from_u128(7);
        let target = Target::Pod { project_id, slug: "fix".into() };
        Context {
            workbench: Some(target.clone()),
            worktrees: repos.iter().map(|repo| place(repo)).collect(),
            pod: Some(HerePod {
                project_id,
                slug: "fix".into(),
                member_paths: repos.iter().map(|repo| place(repo).path).collect(),
                open_in_cursor: false,
            }),
            providers: vec![("claudeCode".into(), "Claude Code".into()), ("codex".into(), "Codex".into())],
            sidebar_fold: ("Fold every section".into(), "arrow.down.right.and.arrow.up.left".into()),
            main_views: vec![MainView::Pods, MainView::Repos, MainView::GitOps],
            tabs: vec![Tab { target, title: "Fix".into(), is_main: false, issues: vec!["DEMO-1".into()] }],
            zoom: 1.0,
            now: 10_000.0,
            ..Context::default()
        }
    }

    fn titles(found: &[(Section, Vec<&Command>)], section: Section) -> Vec<String> {
        found
            .iter()
            .find(|(s, _)| *s == section)
            .map(|(_, commands)| commands.iter().map(|c| c.title.clone()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn every_word_of_the_query_begins_a_word_of_the_command() {
        let command = Command::new("x", "New Codex session in acme-api", symbol("circle"), Section::Here)
            .subtitle("acme-api.fix")
            .keywords(["agent", "start"]);
        assert_eq!(score(&command, ""), Some(0));
        assert_eq!(score(&command, "cod api"), Some(1 + 5), "codex is the second word, api the sixth");
        assert_eq!(score(&command, "AGENT"), Some(9));
        assert_eq!(score(&command, "demo-1"), None, "a word is letters and digits: a dash parts them");
        assert_eq!(score(&command, "ession"), Some(20 + 11), "failing that, the query somewhere in the title");
        assert_eq!(score(&command, "cod zzz"), None);
        assert_eq!(score(&command.clone().search_only(true), "  "), None, "found by search only");
        assert!(score(&command.search_only(true), "cod").is_some());
    }

    #[test]
    fn a_pod_with_one_repository_lists_plain_commands_and_several_step_in() {
        let one = commands(&pod_context(&["api"]));
        let agent = one.iter().find(|command| command.id == "agent.codex").unwrap();
        assert_eq!((agent.title.as_str(), agent.subtitle.as_deref(), agent.is_step_in()), ("New Codex session", Some("api"), false));
        assert_eq!(agent.run, Some(Action::StartAgent { provider: "codex".into(), path: place("api").path }));
        assert!(one.iter().any(|command| command.id == "cursor" && command.run == Some(Action::OpenInCursor { path: place("api").path })));
        assert!(!one.iter().any(|command| command.id.ends_with(".flat")));

        let context = pod_context(&["api", "web"]);
        let two = commands(&context);
        let agent = two.iter().find(|command| command.id == "agent.codex").unwrap();
        let children = agent.children.as_ref().unwrap();
        assert_eq!(
            children.iter().map(|child| (child.title.as_str(), child.subtitle.as_deref())).collect::<Vec<_>>(),
            [("api", Some("api.fix · fix")), ("web", Some("web.fix · fix"))]
        );
        assert_eq!(children[1].icon, Icon::Tint(place("web").path));
        assert!(agent.run.is_none());
        let cursor = two.iter().find(|command| command.id == "cursor").unwrap();
        assert_eq!(
            cursor.children.as_ref().unwrap()[0].run,
            Some(Action::OpenPodInCursor { project_id: Uuid::from_u128(7), slug: "fix".into() })
        );

        // The spelled-out forms are found by typing, and never crowd the resting list.
        let resting = listed(&two, "");
        assert_eq!(titles(&resting, Section::Here).len(), Section::Here.resting_limit());
        assert!(!titles(&resting, Section::Here).iter().any(|title| title.contains(" in web")));
        let found = listed(&two, "cod web");
        assert_eq!(
            titles(&found, Section::Here),
            ["New Codex session in web", "New Claude Code session in web"],
            "best first: cod begins Code too"
        );
        assert_eq!(
            listed(&two, "split").iter().flat_map(|(_, commands)| commands.iter().map(|c| c.id.as_str())).collect::<Vec<_>>(),
            ["pane.split.right", "pane.split.down"]
        );
        assert!(!two.iter().any(|command| command.id == "pane.close"), "one pane has nothing to close");
        let split = commands(&Context { panes_split: true, ..context });
        assert!(split.iter().any(|command| command.id == "pane.close") && split.iter().any(|command| command.id == "pane.next"));
    }

    #[test]
    fn without_a_workbench_there_is_no_this_pod_and_the_rest_still_lists() {
        let project_id = Uuid::from_u128(9);
        let space = Uuid::from_u128(3);
        let context = Context {
            main_views: vec![MainView::Pods, MainView::GitOps, MainView::Grotto],
            pods: vec![PodEntry {
                project_id,
                slug: "demo-1".into(),
                name: "Fix login".into(),
                issues: vec!["DEMO-1".into()],
                repo_names: vec!["api".into(), "web".into()],
                project_name: Some("Acme".into()),
            }],
            spaces: Some(vec![(space, "Notes".into(), vec!["/Users/me/notes/".into()])]),
            git_ops_repos: vec!["api".into()],
            docked_apps: vec![("a1".into(), "Linear".into())],
            has_selected_project: true,
            has_projects: true,
            routines: vec![RoutineEntry {
                id: Uuid::from_u128(5),
                name: "Standup".into(),
                project: "Acme".into(),
                what_it_runs: "/standup".into(),
                agent: "claudeCode".into(),
                invocation: "/standup".into(),
            }],
            side_views: vec![MainView::GitOps],
            focused_column: Some(Uuid::from_u128(11)),
            zoom: 0.9,
            theme_id: "dusk".into(),
            theme_name: "Dusk".into(),
            themes: vec![
                ThemeEntry { id: "dusk".into(), name: "Dusk".into(), tagline: "evening".into(), light: false, favourite: true },
                ThemeEntry { id: "paper".into(), name: "Paper".into(), tagline: "day".into(), light: true, favourite: true },
                ThemeEntry { id: "ink".into(), name: "Ink".into(), tagline: "night".into(), light: false, favourite: false },
            ],
            next_favourite_theme: Some("Paper".into()),
            pets: Some((true, false)),
            recents: vec!["refresh".into(), "gone".into(), "pod.00000000-0000-0000-0000-000000000009.demo-1".into()],
            running: vec![Running {
                id: "r".into(),
                title: "x".into(),
                subtitle: String::new(),
                repo_name: "api".into(),
                hosted: true,
                session: None,
                is_terminal: true,
                ports: vec![],
                page: Page::Overview,
            }],
            ..Context::default()
        };
        let all = commands(&context);
        assert!(!all.iter().any(|command| matches!(command.section, Section::Here | Section::Running | Section::Past)));
        let resting = listed(&all, "");
        assert_eq!(titles(&resting, Section::Recent), ["Refresh", "Open Fix login"], "recents that still exist, under their own head");
        assert_eq!(
            titles(&resting, Section::Go),
            ["Pods", "Git Ops", "Grotto", "Dock Linear", "Pull Requests", "Deploys of api", "Settings…", "Keyboard shortcuts"]
        );
        assert_eq!(titles(&resting, Section::Pods), ["Open Fix login", "Open Notes", "Open Folder as a Space…", "Stash the Clipboard"]);
        let pod = all.iter().find(|command| command.section == Section::Pods && command.title == "Open Fix login").unwrap();
        assert_eq!(pod.subtitle.as_deref(), Some("DEMO-1 · api, web · Acme"));
        assert_eq!(all.iter().find(|command| command.title == "Open Notes").unwrap().subtitle.as_deref(), Some("space · notes"));
        let acts = titles(&resting, Section::Actions);
        assert_eq!(
            acts,
            [
                "New Pod…",
                "New Repository…",
                "Explore GitHub…",
                "Run Standup",
                "New Routine…",
                "New Project…",
                #[cfg(target_os = "macos")]
                "Back Up Baboon…",
                #[cfg(target_os = "macos")]
                "Restore from Backup…",
                "Refresh",
                "Close this column",
                "Close other columns",
                "Zoom In",
                "Zoom Out",
                "Actual Size",
                "Next favourite theme",
                "Theme: Paper",
                "Let Everyone Out",
                "Let Pets Be Heard"
            ]
        );
        // By search: any theme, a column, the routines page, a pod in Cursor.
        assert_eq!(titles(&listed(&all, "theme ink"), Section::Actions), ["Theme: Ink"]);
        assert_eq!(titles(&listed(&all, "side git"), Section::Actions), ["Open Git Ops to the Side"]);
        assert_eq!(titles(&listed(&all, "show routines"), Section::Go), ["Show Routines"]);
        assert!(titles(&listed(&all, "demo cursor"), Section::Pods).contains(&"Open Fix login in Cursor".to_string()));
        assert_eq!(all.iter().find(|command| command.id == "theme.next").unwrap().subtitle.as_deref(), Some("Dusk → Paper"));
    }

    #[test]
    fn what_runs_and_what_ran_in_the_pod_are_listed() {
        let mut context = pod_context(&["api"]);
        context.running = vec![
            Running {
                id: "s1".into(),
                title: "Fix the build".into(),
                subtitle: "working".into(),
                repo_name: "api".into(),
                hosted: true,
                session: Some(("codex".into(), "Codex".into(), "Working".into())),
                is_terminal: true,
                ports: vec![],
                page: Page::agent("s1"),
            },
            Running {
                id: "p9".into(),
                title: "vite".into(),
                subtitle: String::new(),
                repo_name: "api".into(),
                hosted: false,
                session: None,
                is_terminal: false,
                ports: vec![5173],
                page: Page::Overview,
            },
        ];
        context.past = vec![
            Past {
                id: "old".into(),
                title: "Older".into(),
                provider: "claudeCode".into(),
                provider_title: "Claude Code".into(),
                last_activity: 10_000.0 - 7200.0,
                repo_name: "api".into(),
            },
            Past {
                id: "new".into(),
                title: "Newer".into(),
                provider: "codex".into(),
                provider_title: "Codex".into(),
                last_activity: 10_000.0 - 300.0,
                repo_name: "api".into(),
            },
        ];
        context.tabs.push(Tab { target: Target::Worktree { path: "/w/api".into() }, title: "api".into(), is_main: true, issues: vec![] });
        let all = commands(&context);
        let live: Vec<&Command> = all.iter().filter(|command| command.section == Section::Running).collect();
        assert_eq!(live[0].subtitle.as_deref(), Some("working · api · in Baboon.sh"));
        assert_eq!((live[0].icon.clone(), live[1].icon.clone()), (Icon::Provider("codex".into()), symbol("network")));
        assert_eq!(live[1].subtitle.as_deref(), Some("api · elsewhere on this Mac"));
        assert_eq!(titles(&listed(&all, "5173"), Section::Running), ["vite"]);

        let resting = listed(&all, "");
        assert_eq!(titles(&resting, Section::Past), ["Newer", "Older"], "newest first, the continue forms by search");
        assert_eq!(
            all.iter().find(|command| command.id == "past.old").unwrap().subtitle.as_deref(),
            Some("Claude Code · ended 2h ago · api")
        );
        let resume = listed(&all, "continue newer");
        assert_eq!(titles(&resume, Section::Past), ["Continue Newer here"]);
        assert_eq!(resume[0].1[0].run, Some(Action::ResumeInApp { session_id: "new".into() }));

        // The tab in front is not somewhere to switch to; the other is, and so are next and previous.
        let go = titles(&resting, Section::Go);
        assert!(
            go.contains(&"Switch to api".to_string()) && !go.contains(&"Switch to Fix".to_string()) && go.contains(&"Next tab".to_string())
        );
        assert_eq!(all.iter().find(|command| command.title == "Switch to api").unwrap().icon, symbol("house.fill"));
    }

    #[test]
    fn selection_wraps_recents_keep_eight_and_time_reads_short() {
        assert_eq!((moved(0, -1, 4), moved(3, 1, 4), moved(2, 1, 4), moved(5, 1, 0)), (3, 0, 3, 0));
        let recents: Vec<String> = (0..8).map(|n| format!("c{n}")).collect();
        let after = recorded(&recents, "c5");
        assert_eq!(after[..3], ["c5", "c0", "c1"]);
        assert_eq!(after.len(), 8);
        assert_eq!(recorded(&recents, "new").last().map(String::as_str), Some("c6"));
        assert_eq!(
            [relative_short(100.0, 130.0), relative_short(0.0, 3599.0), relative_short(0.0, 7200.0), relative_short(0.0, 200_000.0)],
            ["just now", "59m ago", "2h ago", "2d ago"]
        );

        let (mut engine, _home) = crate::board::tests::engine("palette", false);
        assert!(engine.palette_recents().is_empty());
        engine.record_palette_use("refresh");
        engine.record_palette_use("new.pod");
        engine.record_palette_use("refresh");
        assert_eq!(engine.palette_recents(), ["refresh", "new.pod"]);
        let again = crate::engine::Engine::open(engine.data_dir()).unwrap();
        assert_eq!(again.palette_recents(), ["refresh", "new.pod"], "kept in the settings");
    }
}

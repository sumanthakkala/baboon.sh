//! The window's root: the backdrop, the top bar, the tab strip, and under them the page or
//! the Workbench the selection names. The selection lives here, so a click is acknowledged at
//! once; what it asks of the engine goes to the store and comes back as a snapshot.

use crate::input::{InputEvent, TextInput};
use crate::menu::{Menu, MenuItem};
use crate::store::{Snapshot, Store};
use crate::theme::{pt, Palette};
use crate::{backdrop, pods, tabstrip, topbar};
use baboon_core::changes::{ChangeScope, ChangedFile, DiffSide};
use baboon_core::models::Pod;
use baboon_core::panes::{Axis, Page, PaneAction, Target};
use baboon_core::pods_page::{PodKind, PodSort, ProjectScope};
use baboon_core::process::Provider;
use baboon_core::window::{self as selection, MainView};
use gpui::{actions, div, prelude::*, px, App, Context, Entity, FocusHandle, Focusable, Pixels, Point, Window};
use std::collections::HashSet;
use std::sync::Arc;
use uuid::Uuid;

actions!(
    shell,
    [
        ZoomIn,
        ShowSettings,
        CheckForUpdates,
        ZoomOut,
        ZoomReset,
        Find,
        FindInTalk,
        BlockUp,
        BlockDown,
        CopyBlock,
        PetsStage,
        PetsSound,
        PetsCallOver,
        PetsTreat,
        ManagePets,
        Reload,
        Jump,
        NextTab,
        PreviousTab,
        CloseCurrentTab,
        KeepAwake,
        SaveFile,
        NextTheme,
        Page1,
        Page2,
        Page3,
        Page4,
        Page5,
        Page6,
        Page7
    ]
);

const CONTEXT: &str = "Shell";

/// The window's own keys, bound once when the app starts.
pub fn bind(cx: &mut App) {
    crate::input::bind(cx);
    crate::textarea::bind(cx);
    crate::jump::bind(cx);
    crate::editor::bind(cx);
    crate::app_menu::bind(cx);
    cx.bind_keys(
        [
            crate::keys::on("cmd-=", ZoomIn, Some(CONTEXT)),
            crate::keys::on("cmd-+", ZoomIn, Some(CONTEXT)),
            crate::keys::on("cmd--", ZoomOut, Some(CONTEXT)),
            crate::keys::on("cmd-0", ZoomReset, Some(CONTEXT)),
            crate::keys::on("cmd-f", Find, Some(CONTEXT)),
            crate::keys::on("alt-cmd-f", FindInTalk, Some(CONTEXT)),
            crate::keys::on("cmd-up", BlockUp, Some(CONTEXT)),
            crate::keys::on("cmd-down", BlockDown, Some(CONTEXT)),
            crate::keys::on("cmd-shift-c", CopyBlock, Some(CONTEXT)),
            crate::keys::on("cmd-shift-p", PetsStage, Some(CONTEXT)),
            crate::keys::on("cmd-shift-m", PetsSound, Some(CONTEXT)),
            crate::keys::on("cmd-,", ShowSettings, Some(CONTEXT)),
            crate::keys::on("cmd-r", Reload, Some(CONTEXT)),
            crate::keys::on("cmd-p", Jump, Some(CONTEXT)),
            crate::keys::on("cmd-shift-]", NextTab, Some(CONTEXT)),
            crate::keys::on("cmd-shift-[", PreviousTab, Some(CONTEXT)),
            crate::keys::on("cmd-shift-w", CloseCurrentTab, Some(CONTEXT)),
            crate::keys::on("cmd-s", SaveFile, Some(CONTEXT)),
            #[cfg(target_os = "macos")]
            crate::keys::on("alt-cmd-k", KeepAwake, Some(CONTEXT)),
            crate::keys::on("cmd-1", Page1, Some(CONTEXT)),
            crate::keys::on("cmd-2", Page2, Some(CONTEXT)),
            crate::keys::on("cmd-3", Page3, Some(CONTEXT)),
            crate::keys::on("cmd-4", Page4, Some(CONTEXT)),
            crate::keys::on("cmd-5", Page5, Some(CONTEXT)),
            crate::keys::on("cmd-6", Page6, Some(CONTEXT)),
            crate::keys::on("cmd-7", Page7, Some(CONTEXT)),
        ]
        .into_iter()
        .flatten(),
    );
}

/// Everything a click, a key or a menu can ask of the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    ShowMainView(MainView),
    /// An item of the app's menus, by the menu and its place in it (`frame::menu_items`).
    AppMenu(usize, usize),
    ShowAll,
    OpenPod {
        project: Uuid,
        slug: String,
    },
    OpenWorktree {
        path: String,
    },
    /// The tab for a folder: the pod its worktree is in, else the space it is a folder of,
    /// else the worktree alone. What a repository's row and a pull request's worktree open.
    OpenAround {
        path: String,
    },
    /// Goes to what an agent did: its tab, its conversation. Seeing it clears the mark.
    OpenAttention(String),
    Session(crate::session_acts::SessionAct),
    SelectTab(Target),
    CloseTab(Target),
    CloseOtherTabs(Target),
    CloseAllTabs,
    SelectProject(Uuid),
    /// Several things one after the other: a project made current, then a sheet about it.
    Chain(Vec<Act>),
    SetScope(ProjectScope),
    SetKind(PodKind),
    SetSort(PodSort),
    SetZoom(f64),
    ZoomBy(i64),
    CycleTheme,
    /// The brush clicked: the next favourite arrives as a wash from where the brush is.
    CycleThemeFrom(gpui::Point<gpui::Pixels>),
    SetTheme(String),
    Refresh,
    ToggleFold(Uuid),
    TogglePin {
        project: Uuid,
        slug: String,
    },
    DismissMenu,
    FocusFilter,
    ClearFilter,
    StepTab(i64),
    CloseShowingTab,
    ShowPage(usize),
    /// Folds or unfolds a head in the Workbench's sidebar.
    ToggleFoldKey(String),
    /// Everything the sidebar shows of one repository, read again now: the head's re-read.
    RefreshWorktree(String),
    /// The worktree strip's menu for one worktree, at the pointer.
    WorktreeMenu(String),
    /// Shows a page in the panes of the tab showing.
    Open {
        page: Page,
        beside: bool,
    },
    FocusPane(Uuid),
    ActivateTab {
        pane: Uuid,
        page: Page,
    },
    KeepTab {
        pane: Uuid,
        page: Page,
    },
    ClosePaneTab {
        pane: Uuid,
        page: Page,
    },
    Pane {
        pane: Uuid,
        page: Page,
        action: PaneAction,
    },
    SplitPane {
        pane: Uuid,
        axis: Axis,
    },
    ClosePane(Uuid),
    ShowFace {
        pane: Uuid,
        page: Page,
        replacing: Page,
    },
    NewTerminal {
        path: String,
    },
    StartAgent {
        path: String,
        provider: Provider,
    },
    Resume {
        path: String,
        session: String,
    },
    CloseTerminal(String),
    /// Unfolds or folds a worktree's list of changes; unfolding shows the Changes page too.
    ToggleChanges {
        path: String,
    },
    SelectChange {
        path: String,
        file: ChangedFile,
        side: DiffSide,
        beside: bool,
    },
    SetChangeScope {
        path: String,
        scope: ChangeScope,
    },
    SetDiffSideBySide {
        path: String,
        side_by_side: bool,
    },
    ToggleChangeFolder {
        path: String,
        folder: String,
    },
    Stage {
        path: String,
        files: Vec<String>,
    },
    Unstage {
        path: String,
        files: Vec<String>,
    },
    /// Asks before a working-tree change is thrown away: it cannot be undone.
    AskDiscard {
        path: String,
        file: baboon_core::changes::ChangedFile,
    },
    /// Throws the change to one file away; an untracked file is deleted.
    Discard {
        path: String,
        file: baboon_core::changes::ChangedFile,
    },
    /// Reads a worktree's `package.json` files again.
    ReadScripts {
        path: String,
    },
    /// Runs a package's script in a hosted terminal, in the folder its `package.json` is in.
    RunScript {
        directory: String,
        command: String,
        title: String,
    },
    /// Asks an installed agent CLI to write the commit message from the diff.
    WriteCommitMessage {
        path: String,
    },
    StageAll {
        path: String,
    },
    UnstageAll {
        path: String,
    },
    Commit {
        path: String,
    },
    /// The Files head of a worktree: opens or folds its tree.
    ToggleFiles {
        path: String,
    },
    /// A link in a page was clicked: `base` is the folder of the document it is written in.
    OpenLink {
        link: String,
        base: Option<String>,
    },
    /// The whole sidebar's next fold: everything open, the lists shut, every repository shut.
    CycleSidebarFold,
    /// A file tree's next fold: shut, top-level folders, every folder.
    CycleTreeFold {
        path: String,
    },
    /// A worktree's changes as a tree of folders, or as a list.
    SetChangesAsTree(bool),
    ToggleFolder {
        worktree: String,
        folder: String,
    },
    /// Shows a file: in the preview tab on one click, kept on two.
    OpenFile {
        path: String,
        beside: bool,
        keep: bool,
    },
    /// Opens a file as a page and shows where it lives: the Files tree unfolds down to it and
    /// the sidebar scrolls to its row.
    RevealFile {
        path: String,
        beside: bool,
    },
    /// Settings → GitHub.
    GitHubPane(crate::github_pane::GitHubPaneAct),
    Setup(crate::setup_panes::SetupAct),
    Update(crate::updates_pane::UpdateAct),
    /// Settings → Linear & Jira.
    Tickets(crate::tickets_pane::TicketsAct),
    /// Settings → Pull Request Reviews.
    ReviewPane(crate::review_pane::ReviewPaneAct),
    /// A pod's menu: its windows, its folders, a repository to add, its name.
    Pod(crate::pod_menu::PodAct),
    /// The window's columns: open to the side, show, split, close.
    Column(crate::columns::ColumnAct),
    /// Starts naming a new file or folder in a folder of a tree.
    NewEntry {
        worktree: String,
        parent: String,
        directory: bool,
    },
    /// ⌘S and a page's Save: the file named, or the one the focused pane shows.
    SaveFile(Option<String>),
    /// The answer to a save that found the file changed on disk: write over it.
    SaveAnyway(String),
    DismissConflict,
    /// Throws away what was typed into a file and not saved.
    RevertFile(String),
    ShowMarkdownSource {
        path: String,
        source: bool,
    },
    RevealInFinder(String),
    CopyText(String),
    /// Checks the pod's branch out again in a worktree that was left on another.
    ReturnToPodBranch(String),
    /// Opens or shuts the Overview's "How this works".
    OverviewNote,
    /// A button of a Workbench tab's head.
    Header(crate::workbench::header::HeaderAct),
    Sheet(crate::sheets::SheetAct),
    Repos(crate::repos::ReposAct),
    Burn(crate::burn::BurnAct),
    GitOps(crate::gitops::GitOpsAct),
    Pulls(crate::pulls::PullsAct),
    Grotto(crate::grotto::GrottoAct),
    Routines(crate::routines::RoutinesAct),
    Pulse(crate::pulse::PulseAct),
    Pets(crate::pets::PetAct),
    Choose(crate::pods::ChooseAct),
    Settings(crate::settings::SettingsAct),
    Docked(crate::docked::DockedAct),
    Review(crate::reviews::ReviewAct),
    Skills(crate::review_skills::SkillsAct),
    Repo(crate::repo_sheets::RepoAct),
    Backup(crate::backup_sheets::BackupAct),
    Jump(crate::jump::JumpAct),
    Project(crate::project_sheet::ProjectAct),
    /// The top bar's projects: the list to pick from, and the sheet that manages them.
    Projects(crate::projects::ProjectsAct),
    /// Shows an account of a session's context or spend, or puts the one showing away.
    Popover(Option<crate::indicators::Popover>),
    /// Opens folders in Cursor, or brings their windows forward.
    OpenInCursor(Vec<String>),
    /// One file, in Cursor; what went wrong is said.
    OpenFileInCursor(String),
    /// A click on a pod or a worktree in the menu bar: what is open of it comes to the front;
    /// with nothing open, it opens in what the click setting names.
    Activate(Vec<String>),
    /// A window of the chosen terminal app in each folder.
    OpenInTerminal(Vec<String>),
    /// A page let go over a pane: a tab or a sidebar row dragged there.
    DropPage {
        dragged: Box<crate::pane_drag::Dragged>,
        pane: Uuid,
        zone: baboon_core::panes::DropZone,
    },
    /// What a copy just downloaded still needs: a place in Applications, git.
    Arrival(crate::arrival::ArrivalAct),
    /// Quitting, and the question about unsaved files.
    Quit(crate::app_menu::QuitAct),
    /// The menu bar panel: its page, the window brought forward, the app ended.
    MenuBar(crate::menubar::MenuBarAct),
    /// A key or a menu command for the panes of the tab in front.
    PaneKey(crate::app_menu::PaneKey),
    /// The terminal chooser and the top bar's terminal menu.
    Terminal(crate::terminal_chooser::TerminalAct),
    StopProcess {
        pid: i32,
        force: bool,
    },
    OpenUrl(String),
    /// The system's own Accessibility prompt, then its pane in System Settings.
    RequestAccessibility,
    /// Forgets the Accessibility grant macOS holds for an older build, then asks again.
    ResetAccessibility,
    SetGraphScope {
        path: String,
        scope: baboon_core::history::Scope,
    },
    /// Shows a commit's diff inline or side by side.
    SetGraphSideBySide {
        path: String,
        side_by_side: bool,
    },
    /// Picks a commit of the graph; picked again, lets go of it.
    SelectCommit {
        path: String,
        hash: String,
    },
    SelectCommitFile {
        path: String,
        file: ChangedFile,
    },
    /// The next page of the graph.
    MoreCommits {
        path: String,
    },
    /// Folds a turn of a conversation to its first line, or opens it.
    ToggleTurn {
        session: String,
        turn: String,
    },
    ToggleStep {
        session: String,
        step: String,
    },
    /// The agents' thinking shown in every conversation, or hidden again.
    ToggleThinking,
    /// The right-click of a block of a conversation.
    TurnMenu {
        session: String,
        turn: String,
    },
    /// The right-click of a step of a conversation.
    StepMenu {
        session: String,
        step: String,
    },
    ToggleSteps {
        session: String,
        turn: String,
    },
    /// An older block's steps, shown one by one instead of as one line.
    ShowSteps {
        session: String,
        turn: String,
    },
    /// A step's long output or change shown whole, or cut again.
    ToggleLines {
        session: String,
        step: String,
    },
    /// ⌘↑ and ⌘↓ in a conversation: the block selected, one up or one down.
    MoveBlock(isize),
    /// ⇧⌘C: the selected block, copied as Markdown.
    CopySelectedBlock,
    /// The few-second look at what changes on its own.
    Tick,
}

/// A drag of the divider between two panes. The layout itself changes only on release.
#[derive(Debug, Clone, PartialEq)]
pub struct DividerDrag {
    pub split: Uuid,
    pub index: usize,
    pub horizontal: bool,
    /// Where the pointer was pressed along the split's axis, in window pixels.
    pub start: f32,
    /// The split's shares when the drag began, and the room they divide, in points.
    pub from: Vec<f64>,
    pub room: f64,
    pub shares: Vec<f64>,
}

/// Registers the app as a login item (true) or takes it off (false).
pub type LoginItem = std::sync::Arc<dyn Fn(bool) -> Result<(), String> + Send + Sync>;

/// Puts the item in the menu bar (true) or takes it out (false), when the setting changes:
/// `menubar_native` in the app, a stand-in under test, nothing otherwise.
pub type StatusItem = std::rc::Rc<dyn Fn(bool, gpui::Entity<Shell>, &mut gpui::App)>;

/// Frames a view writes as it is painted, read by what measures from them.
pub type Drawn<T> = std::rc::Rc<std::cell::RefCell<Vec<T>>>;

pub struct Shell {
    pub snapshot: Arc<Snapshot>,
    /// The tab strip, the main page and the panes: what is showing.
    pub selection: selection::Window,
    /// The engine's selection count this window has taken on (`Snapshot::window`).
    window_seen: u64,
    /// The filter typed in the top bar.
    pub search: String,
    pub palette: Palette,
    pub(crate) system_dark: bool,
    pub store: Option<Store>,
    /// Projects whose pods are shown past two rows.
    pub unfolded: HashSet<Uuid>,
    /// What is folded or unfolded in the Workbench's sidebar, by a key per head.
    pub folds: HashSet<String>,
    /// GitHub's pictures of the people on the pull-request board.
    pub faces: crate::pulls::Faces,
    /// The explorer's icon theme, when the app was built with it.
    pub file_icons: Option<crate::files::FileIcons>,
    /// The sidebar's rows, scrolled by hand and, once, to a file that was just revealed.
    /// Each tab's sidebar list, by what the tab is open on.
    pub sidebar_lists: std::cell::RefCell<std::collections::HashMap<Target, crate::workbench::sidebar::SidebarList>>,
    /// The sidebar row the pointer is on, by its key, and the one shown whole because it rests there.
    pub sidebar_pointed: Option<String>,
    pub sidebar_whole: Option<String>,
    /// The file whose row the sidebar goes to the next time it is there to go to.
    pub sidebar_reveal: std::cell::RefCell<Option<String>>,
    /// A screen per hosted terminal, kept while the terminal lives.
    pub screens: std::collections::HashMap<String, gpui::Entity<crate::terminal::TerminalView>>,
    /// The disk's own word of what changed, once the app has asked to hear it.
    pub(crate) watching: Option<crate::watching::Watching>,
    /// The `package.json` scripts of each worktree a sidebar has shown, read off the window.
    pub scripts: std::collections::HashMap<String, Arc<Vec<baboon_core::scripts::Package>>>,
    /// The worktrees whose scripts are being read.
    scripts_reading: HashSet<String>,
    /// The agent CLIs installed on this Mac that can write a commit message. None until
    /// looked for, and never looked for under test: a test hands in a stand-in.
    pub commit_agents: Option<std::sync::Arc<baboon_core::commit_message::Agents>>,
    /// What is known about updates, and the check by the clock (the app's alone).
    pub updates: crate::updates_pane::UpdatesView,
    /// What a copy just downloaded still needs.
    pub arrival: crate::arrival::Arrival,
    /// Where releases come from, for the pane to say.
    pub updates_repo: String,
    /// The terminal whose page should take the keys at the next draw.
    pub focus_terminal: Option<String>,
    /// The sheet over the window, when there is one.
    pub sheet: Option<crate::sheets::Sheet>,
    /// The slow operations under way and finished: written by the engine's worker, read here.
    pub operations: baboon_core::operations::Operations,
    pub(crate) watching_operations: bool,
    /// The Repositories page shows only worktrees with uncommitted changes.
    pub repos_dirty_only: bool,
    /// Silicon Burn's last scan and what the page shows of it.
    pub burn: crate::burn::BurnView,
    /// Git Ops: the deploys of the project's GitHub repositories.
    pub gitops: crate::gitops::GitOpsView,
    /// Git Ops' pull requests and review requests.
    pub pulls: crate::pulls::PullsView,
    /// The Grotto: the stash and the spaces.
    pub grotto: crate::grotto::GrottoView,
    pub routines: crate::routines::RoutinesView,
    pub pulse: crate::pulse::PulseView,
    pub pets: crate::pets::PetsView,
    /// What moves in the window, and its clock.
    pub motion: crate::motion::Motion,
    /// Where launchers were drawn this frame: the only places a first click acts.
    pub launchers: crate::first_click::Launchers,
    /// A press on the top bar's empty part, waiting to see whether it becomes a window move.
    pub(crate) bar_pressed: bool,
    /// Pods being chosen on the Pods page, to delete together.
    pub pod_selection: baboon_core::pod_selection::PodSelection,
    /// The Overview's "How this works" is open: shut until asked, and shut again at launch.
    pub overview_note: bool,
    /// The terminal apps installed and the default among them, as last asked: what the top
    /// bar's terminal menu lists.
    pub terminals: Option<baboon_server::api::TerminalChoices>,
    /// The column (none: the unsplit window) and half a dragged strip tab is over.
    pub column_drop: Option<(Option<Uuid>, bool)>,
    /// A strip tab dragged along the strip: where it rides and where it would land.
    pub strip_drag: Option<crate::tabstrip::StripDrag>,
    /// Where each strip tab was drawn last, in the strip's order: what a drag measures from.
    pub strip_frames: std::rc::Rc<std::cell::RefCell<Vec<gpui::Bounds<Pixels>>>>,
    /// Where the last press on a strip tab was, across: how far a drag has come.
    pub strip_press: Option<Pixels>,
    /// Where each pane of the Workbench was drawn last, in the window.
    pub pane_frames: Drawn<(Uuid, gpui::Bounds<Pixels>)>,
    /// Set while a strip tab rides the pointer along the strip, which hides its label.
    pub strip_riding: std::rc::Rc<std::cell::Cell<bool>>,
    /// The pane and zone a dragged page is over.
    pub pane_drop: Option<(Uuid, baboon_core::panes::DropZone)>,
    /// The unsaved files the app is asking about before it quits.
    /// The filter has the keyboard, as of the frame being drawn.
    pub filter_open: bool,
    pub quit_prompt: Option<crate::app_menu::Leaving>,
    /// Quit Anyway was chosen: the window may close with files unsaved.
    pub quit_allowed: bool,
    /// Quitting is to be followed by opening the app again (Relaunch after a restore).
    pub relaunches: bool,
    /// Whether quitting ends the process: the app's window, not one drawn under test.
    pub quits: bool,
    /// Whether an alert is heard; only the app itself turns this on.
    pub sounds: bool,
    /// Whether the Pods page asks for Accessibility access while it is missing: only the app
    /// itself can be granted it.
    pub asks_accessibility: bool,
    /// The app's menu bar is this window's to rewrite (the Pets menu's titles). Only in the app.
    pub sets_menus: bool,
    pub menu_state: crate::app_menu::MenuState,
    /// What Reset & Grant Again runs, off the window's thread: the system's own reset for
    /// this app's identifier, then System Settings. Real only in the app.
    pub accessibility_reset: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    pub resetting_accessibility: bool,
    /// Registers the app as a login item, or takes it off; Launch at Login runs it off the
    /// window's thread and keeps the setting only once it has worked. `None` (under test, a
    /// bare binary) only keeps the setting.
    pub login_item: Option<LoginItem>,
    pub status_item: Option<StatusItem>,
    /// The alerts taken, the latest last: what a test reads back.
    pub heard: Vec<baboon_core::attention::Alert>,
    pub(crate) looking: crate::alerts::Looking,
    pub settings: crate::settings::SettingsView,
    /// Settings open in a window of their own, as in the app; under test they cover the main
    /// window's content unless a test asks for the window.
    pub settings_windowed: bool,
    /// The window the act being run came from: a menu it opens is drawn there.
    pub(crate) acting_window: Option<gpui::AnyWindowHandle>,
    pub docked: crate::docked::DockedView,
    pub review: Option<crate::reviews::ReviewSheet>,
    pub reviewer_question: Option<crate::reviews::ReviewerQuestion>,
    /// The Review Skills sheet, over everything while it is up.
    pub skills_sheet: Option<crate::review_skills::SkillsSheet>,
    pub repo_sheet: Option<crate::repo_sheets::RepoSheet>,
    pub backup_sheet: Option<crate::backup_sheets::BackupSheet>,
    /// Where a backup reads and a restore writes; none until the app, or a test, says.
    pub backup_setup: Option<crate::backup_sheets::Setup>,
    /// Jump to Anything, while it is open.
    pub jump: Option<crate::jump::Jump>,
    pub project_sheet: Option<crate::project_sheet::ProjectSheet>,
    pub projects: crate::projects::ProjectsView,
    pub popover: Option<crate::indicators::Popover>,
    /// How many answers have been asked of the worker, how many applied, and those that
    /// came back ahead of their turn (see `ask_then`).
    pub(crate) asked: std::cell::Cell<u64>,
    pub(crate) answered: u64,
    pub(crate) answers: std::collections::BTreeMap<u64, crate::sheets::Answer>,
    pub reviews_checked: f64,
    /// A divider between panes being dragged: the split's shares as they are under the pointer.
    pub divider_drag: Option<DividerDrag>,
    /// A sidebar's divider, while it is held.
    pub split_drag: Option<crate::splits::SplitDrag>,
    /// A conversation with a turn under way is counting its seconds: one look a second is
    /// asked for, and only one.
    pub talk_ticking: std::cell::Cell<bool>,
    /// A divider between two of the window's columns, held.
    pub column_drag: Option<crate::columns::ColumnDrag>,
    /// A pod being named again.
    pub rename: Option<crate::pod_menu::Rename>,
    /// The width of the column a main page is being drawn in, while it is drawn; none unsplit.
    pub page_width: std::cell::Cell<Option<f32>>,
    /// What the window holds about each worktree's changes, by the worktree's path.
    pub changes: std::collections::HashMap<String, crate::changes::Changes>,
    /// The file trees read so far and the files open in panes.
    pub files: crate::files::Files,
    /// The conversations read so far, by session.
    pub talks: std::collections::HashMap<String, crate::conversation::Talk>,
    /// Where system notifications go. Silent unless `main` installed the real one, or a test
    /// a recording one.
    pub notifier: std::rc::Rc<dyn crate::notify::Notifier>,
    /// Applications' icons, read once each and off the main thread.
    pub app_icons: crate::app_icons::AppIcons,
    /// Puts the look chosen on the app's tile in the Dock; only the running app has one.
    pub dock_icon: Option<crate::app_icon::DockIcon>,
    /// The commit graphs read so far, by worktree.
    pub graphs: std::collections::HashMap<String, crate::graph::Graph>,
    /// What processes started elsewhere print, by pid, while their page has a tab.
    pub outputs: std::collections::HashMap<i32, crate::process::Output>,
    pub menu: Option<Menu>,
    /// The panel under the menu bar's item.
    pub menu_bar: crate::menubar::MenuBar,
    /// The filter's field in the top bar.
    pub filter: Entity<TextInput>,
    /// The theme was changed by a click here: the fields take its colours at the next draw.
    theme_changed: bool,
    pub(crate) focus: FocusHandle,
    /// What had the keyboard in the last frame drawn.
    had_focus: Option<FocusHandle>,
}

impl Shell {
    pub fn new(
        snapshot: Snapshot,
        selection: selection::Window,
        store: Option<Store>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Shell {
        let system_dark = is_dark(window);
        let palette = Palette::of(baboon_core::themes::named(&snapshot.theme_id), system_dark);
        cx.observe_window_appearance(window, |this: &mut Shell, window, cx| {
            this.system_dark = is_dark(window);
            this.repaint();
            cx.notify();
        })
        .detach();
        let filter = cx.new(|cx| TextInput::new("Filter", cx));
        cx.subscribe_in(&filter, window, |this: &mut Shell, _, event: &InputEvent, window, cx| match event {
            InputEvent::Changed(text) => {
                this.search = text.clone();
                cx.notify();
            }
            // Return keeps the filter and gives the keys back to the page; Escape clears it too.
            InputEvent::Submitted(_) => window.focus(&this.focus, cx),
            InputEvent::Cancelled => this.run(Act::ClearFilter, window, cx),
        })
        .detach();
        let mut shell = Shell {
            pets: crate::pets::PetsView::new(&snapshot.pets, 7),
            motion: Default::default(),
            launchers: Default::default(),
            bar_pressed: false,
            pod_selection: Default::default(),
            overview_note: false,
            window_seen: snapshot.window.as_ref().map_or(0, |(revision, _)| *revision),
            snapshot: Arc::new(snapshot),
            selection,
            search: String::new(),
            palette,
            system_dark,
            store,
            unfolded: HashSet::new(),
            folds: HashSet::new(),
            screens: Default::default(),
            commit_agents: None,
            updates: crate::updates_pane::UpdatesView::default(),
            arrival: Default::default(),
            updates_repo: baboon_core::update::Updater::default().repo,
            watching: None,
            scripts: Default::default(),
            scripts_reading: Default::default(),
            focus_terminal: None,
            divider_drag: None,
            split_drag: None,
            talk_ticking: std::cell::Cell::new(false),
            column_drag: None,
            rename: None,
            page_width: std::cell::Cell::new(None),
            sheet: None,
            operations: Default::default(),
            watching_operations: false,
            repos_dirty_only: false,
            burn: crate::burn::BurnView::default(),
            gitops: crate::gitops::GitOpsView::default(),
            // Git Ops opens on the pull requests across every project.
            pulls: crate::pulls::PullsView { all: true, ..Default::default() },
            faces: crate::pulls::Faces::default(),
            file_icons: None,
            sidebar_lists: Default::default(),
            sidebar_pointed: None,
            sidebar_whole: None,
            sidebar_reveal: std::cell::RefCell::new(None),
            grotto: crate::grotto::GrottoView::default(),
            routines: crate::routines::RoutinesView::default(),
            pulse: crate::pulse::PulseView::default(),
            terminals: None,
            column_drop: None,
            strip_drag: None,
            strip_frames: Default::default(),
            strip_press: None,
            strip_riding: Default::default(),
            pane_frames: Default::default(),
            pane_drop: None,
            filter_open: false,
            quit_prompt: None,
            quit_allowed: false,
            relaunches: false,
            quits: false,
            sounds: false,
            asks_accessibility: false,
            sets_menus: false,
            menu_state: crate::app_menu::MenuState::default(),
            accessibility_reset: None,
            resetting_accessibility: false,
            login_item: None,
            status_item: None,
            heard: Vec::new(),
            looking: Default::default(),
            settings: crate::settings::SettingsView::default(),
            settings_windowed: false,
            acting_window: None,
            docked: crate::docked::DockedView::default(),
            review: None,
            reviewer_question: None,
            skills_sheet: None,
            repo_sheet: None,
            backup_sheet: None,
            backup_setup: None,
            jump: None,
            project_sheet: None,
            projects: Default::default(),
            popover: None,
            asked: std::cell::Cell::new(0),
            answered: 0,
            answers: std::collections::BTreeMap::new(),
            reviews_checked: 0.0,
            changes: Default::default(),
            files: Default::default(),
            talks: Default::default(),
            notifier: std::rc::Rc::new(crate::notify::Silent),
            app_icons: Default::default(),
            dock_icon: None,
            graphs: Default::default(),
            outputs: Default::default(),
            menu: None,
            menu_bar: crate::menubar::MenuBar::default(),
            filter,
            theme_changed: false,
            focus: cx.focus_handle(),
            had_focus: None,
        };
        shell.tint_fields(cx);
        // The menus and the shortcuts go to what has the focus: without any, they are dead. So the
        // window has it from the start, and again when what had it (a sheet, a terminal) is gone.
        window.focus(&shell.focus, cx);
        cx.on_focus_lost(window, |shell: &mut Shell, window, cx| {
            // A field may be given the focus a frame or more before it is drawn: that is not a loss.
            let awaited = window.focused(cx).is_some_and(|now| shell.had_focus.as_ref() != Some(&now));
            if !awaited {
                window.focus(&shell.focus, cx);
            }
        })
        .detach();
        shell
    }

    /// The fields take the theme's colours: they are entities of their own and are told.
    fn tint_fields(&mut self, cx: &mut Context<Self>) {
        let (placeholder, caret, selection) = (self.palette.tertiary(), self.palette.accent, self.palette.accent.opacity(0.3));
        self.filter.update(cx, |field, cx| {
            field.colors(placeholder, caret, selection);
            cx.notify();
        });
    }

    fn repaint(&mut self) {
        self.palette = Palette::of(baboon_core::themes::named(&self.snapshot.theme_id), self.system_dark);
    }

    /// A snapshot from the engine: what the window draws from now. The settings a click changed
    /// here first agree with it by the time it arrives.
    pub fn apply(&mut self, snapshot: Snapshot, cx: &mut Context<Self>) {
        if *self.snapshot == snapshot {
            return;
        }
        // The engine changed the selection (`baboon workbench`, an agent opening a pod, a
        // terminal that ended): the window shows what it says.
        if let Some((revision, selection)) = snapshot.window.as_ref().filter(|(revision, _)| *revision > self.window_seen) {
            self.window_seen = *revision;
            self.selection = selection.clone();
        }
        // A page switched off in Settings leaves the bar, and takes what only it could show.
        if self.selection.set_available(snapshot.available.clone()) {
            self.keep_selection();
        }
        // The tabs of pods deleted, worktrees removed and spaces gone since are closed.
        let gone: Vec<_> = snapshot.gone.iter().filter(|tab| self.selection.open.contains(tab)).cloned().collect();
        for tab in &gone {
            self.selection.close_tab(tab);
        }
        if !gone.is_empty() {
            self.keep_selection();
        }
        let worn = self.snapshot.app_icon;
        self.snapshot = Arc::new(snapshot);
        if self.snapshot.app_icon != worn {
            self.wear_icon();
        }
        self.sync_pets(cx);
        self.sync_watching();
        self.repaint();
        self.tint_fields(cx);
        cx.notify();
    }

    pub(crate) fn edit(&mut self, change: impl FnOnce(&mut Snapshot)) {
        change(Arc::make_mut(&mut self.snapshot));
    }

    /// Whether a real engine is behind this window; a window drawn from a fixed snapshot has none.
    pub(crate) fn has_engine(&self) -> bool {
        self.store.is_some()
    }

    /// A main page came to the front, or is still there at a tick: what it shows is brought up
    /// to date when it has gone old.
    pub(crate) fn page_shown(&mut self, view: MainView, window: &mut Window, cx: &mut Context<Self>) {
        if view == MainView::Grotto {
            self.show_grotto(window, cx);
        }
        self.pulse_visible(view == MainView::PulseDeck, cx);
        self.docked_visible(self.on_docked_page(), window, cx);
        if view == MainView::SiliconBurn && self.burn.is_old() {
            self.refresh_burn(false, cx);
        }
        if view == MainView::GitOps {
            self.refresh_gitops(false, cx);
            self.refresh_pulls(false, cx);
        }
    }

    pub fn ask(&self, job: impl FnOnce(&mut baboon_server::api::Api) + Send + 'static) {
        if let Some(store) = &self.store {
            store.perform(job);
        }
    }

    /// The toolbar's Refresh and ⌘R: whatever the page in front shows, re-read now, and only
    /// that. Pods and Repositories rescan the projects in scope (and ask GitHub again for the
    /// pull requests); Git Ops asks GitHub again for every pull request, the review queue and
    /// the deploys of the repository showing; Silicon Burn reads the agents' logs and the plan's
    /// limits again; the Grotto reads the stash from disk and every space's folders; Docked
    /// Apps looks for its apps again; a pod's tab re-reads that pod. What every page draws
    /// from still runs at its own pace, so nothing goes stale for not being in front.
    pub(crate) fn refresh_page(&mut self, cx: &mut Context<Self>) {
        // An app with no icon when it was first asked for may have one now.
        self.app_icons.forget_missing();
        if self.selection.workbench.is_some() {
            self.refresh_engine();
            // What runs, and what the agents in the open tabs made, looked at now rather
            // than at the clock's next turn.
            self.ask(|api| api.refresh_activity(true));
            for path in self.changes.keys().cloned().collect::<Vec<_>>() {
                self.load_changes(&path, cx);
            }
            for path in self.graphs.keys().cloned().collect::<Vec<_>>() {
                self.load_graph(&path, cx);
            }
            for path in self.open_trees() {
                self.read_tree(&path, cx);
            }
            for path in self.files_in_panes().0 {
                self.load_file(&path, cx);
            }
            self.refresh_pulls(false, cx);
            return;
        }
        match self.selection.main_view {
            MainView::Pods | MainView::Repos | MainView::PulseDeck => {
                self.refresh_engine();
                self.ask(|api| api.refresh_activity(true));
                self.refresh_pulls(true, cx);
            }
            MainView::GitOps => {
                self.refresh_pulls(true, cx);
                self.refresh_gitops(true, cx);
            }
            MainView::SiliconBurn => self.refresh_burn(true, cx),
            MainView::Grotto => self.grotto_change(cx, |api| {
                if let Some(stash) = api.engine.stash.as_mut() {
                    stash.reload(baboon_core::time::now_seconds());
                }
                api.engine.refresh_space_folders();
            }),
            MainView::DockedApps => {
                self.docked_icons(cx);
                self.docked_change(cx, |_| {});
                self.docked_later(cx, |shell, window, cx| shell.docked_refresh(window, cx));
            }
        }
    }

    /// Everything the sidebar shows of one repository, read again now: its status, its changes,
    /// its file tree and history when they are open, its scripts if never read, what runs.
    pub(crate) fn refresh_worktree(&mut self, path: &str, cx: &mut Context<Self>) {
        let at = path.to_string();
        self.ask(move |api| {
            api.engine.refresh_status(&at);
            api.refresh_activity(true);
        });
        self.load_changes(path, cx);
        if self.open_trees().iter().any(|open| open == path) {
            self.read_tree(path, cx);
        }
        if self.graphs.contains_key(path) {
            self.load_graph(path, cx);
        }
        if !self.scripts.contains_key(path) {
            self.read_scripts(path, cx);
        }
    }

    /// What Refresh re-reads on the page in front, for its tooltip.
    pub fn refresh_help(&self) -> &'static str {
        if self.selection.workbench.is_some() {
            return "Re-read this pod: changes, files, history, what runs, pull requests";
        }
        match self.selection.main_view {
            MainView::Pods | MainView::PulseDeck => "Re-scan the projects: worktrees, pods, newly cloned repositories, statuses",
            MainView::Repos => "Re-scan the projects' repositories and worktrees",
            MainView::GitOps => "Ask GitHub again for every pull request, the review queue and this repository's deploys",
            MainView::SiliconBurn => "Re-read every provider's logs and the plan's limits",
            MainView::Grotto => "Re-read the stash from disk and look at every space's folders again",
            MainView::DockedApps => "Look for the docked apps again and put their windows back in their places",
        }
    }

    pub(crate) fn refresh_engine(&self) {
        self.ask(|api| api.refresh());
    }

    /// The Changes pages on screen in the tab showing.
    fn showing_changes(&self) -> Vec<String> {
        if self.selection.workbench.is_none() {
            return Vec::new();
        }
        self.selection
            .layout_for(None)
            .panes()
            .iter()
            .filter_map(|pane| if let Page::Changes { path } = &pane.page { Some(path.clone()) } else { None })
            .collect()
    }

    /// What each repository of the tab showing can run, read once when its sidebar first shows:
    /// the Scripts head needs its count before anyone opens it. A lookup per worktree here; the
    /// walk itself is off the window.
    fn sync_scripts(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.selection.workbench.as_ref() else { return };
        let unread: Vec<String> = crate::workbench::worktrees(&self.snapshot, target)
            .into_iter()
            .map(|worktree| worktree.path)
            .filter(|path| !self.scripts.contains_key(path) && !self.scripts_reading.contains(path))
            .collect();
        for path in unread {
            self.read_scripts(&path, cx);
        }
    }

    /// Reads every `package.json` with scripts in a worktree; published only when it differs.
    pub fn read_scripts(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.scripts_reading.insert(path.to_string()) {
            return;
        }
        let at = path.to_string();
        cx.spawn(async move |this, cx| {
            let folder = at.clone();
            let found = cx.background_executor().spawn(async move { baboon_core::scripts::scan(&folder) }).await;
            let _ = this.update(cx, |shell, cx| {
                shell.scripts_reading.remove(&at);
                if shell.scripts.get(&at).map(|known| known.as_slice()) != Some(found.as_slice()) {
                    shell.scripts.insert(at, Arc::new(found));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The worktrees of the tab showing whose file tree is open.
    fn open_trees(&self) -> Vec<String> {
        let Some(target) = self.selection.workbench.as_ref() else { return Vec::new() };
        crate::workbench::worktrees(&self.snapshot, target)
            .into_iter()
            .map(|worktree| worktree.path)
            .filter(|path| self.folds.contains(&crate::workbench::sidebar::fold_key("files", path)))
            .collect()
    }

    /// The files the panes show, and every file that has a tab.
    pub(crate) fn files_in_panes(&self) -> (Vec<String>, std::collections::HashSet<String>) {
        if self.selection.workbench.is_none() {
            return Default::default();
        }
        let layout = self.selection.layout_for(None);
        let file = |page: &Page| if let Page::File { path } = page { Some(path.clone()) } else { None };
        (
            layout.panes().iter().filter_map(|pane| file(&pane.page)).collect(),
            layout.panes().iter().flat_map(|pane| pane.tabs.iter().filter_map(file)).collect(),
        )
    }

    /// Reads on in the conversations the panes show, and lets go of those with no tab left.
    fn read_talks(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.selection.workbench.clone() else { return };
        let layout = self.selection.layout_for(None);
        let agent = |page: &Page| if let Page::Agent { id } = page { Some(id.clone()) } else { None };
        let showing: Vec<String> = layout.panes().iter().filter_map(|pane| agent(&pane.page)).collect();
        let open: std::collections::HashSet<String> = layout.panes().iter().flat_map(|pane| pane.tabs.iter().filter_map(agent)).collect();
        self.talks.retain(|id, _| open.contains(id));
        let worktrees = crate::workbench::worktrees(&self.snapshot, &target);
        for id in showing {
            if let Some(session) = crate::conversation::session_for(self, &worktrees, &id).cloned() {
                self.load_talk(&session, cx);
            }
        }
    }

    /// Reads again the graphs the panes show, and lets go of those with no tab left.
    fn read_graphs(&mut self, cx: &mut Context<Self>) {
        if self.selection.workbench.is_none() {
            return;
        }
        let layout = self.selection.layout_for(None);
        let graph = |page: &Page| if let Page::Graph { path } = page { Some(path.clone()) } else { None };
        let showing: Vec<String> = layout.panes().iter().filter_map(|pane| graph(&pane.page)).collect();
        let open: std::collections::HashSet<String> = layout.panes().iter().flat_map(|pane| pane.tabs.iter().filter_map(graph)).collect();
        self.graphs.retain(|path, _| open.contains(path));
        for path in showing {
            if !self.graphs.get(&path).is_some_and(|graph| graph.loading) {
                self.load_graph(&path, cx);
            }
        }
    }

    /// What opens the links of a page drawn in this window; `base` is the folder a relative
    /// link starts from.
    pub fn link_opener(base: Option<String>, cx: &mut Context<Self>) -> crate::markdown::OpenLink {
        let weak = cx.entity().downgrade();
        std::rc::Rc::new(move |link, window, cx| {
            let act = Act::OpenLink { link: link.to_string(), base: base.clone() };
            let _ = weak.update(cx, |shell, cx| shell.run(act, window, cx));
        })
    }

    /// Follows a link written in a page. The web goes to the browser; a file in one of the
    /// tab's worktrees opens in the viewer here; any other file is the system's to open; a
    /// link that leads to nothing on this Mac says so.
    pub fn follow_link(&mut self, link: &str, base: Option<&str>, cx: &mut Context<Self>) {
        use baboon_core::terminal_links::Target as Leads;
        match baboon_core::terminal_links::document_target(link, base) {
            Some(Leads::File { path, line }) => {
                // The link's path is standardized (`/var/…`); a worktree's is as the kernel
                // names it (`/private/var/…`). The file opens under the worktree's spelling,
                // so the tree and the tab agree on which file it is.
                let roots = self.sidebar_paths();
                let inside = [path.clone(), format!("/private{path}")]
                    .into_iter()
                    .find(|spelled| roots.iter().any(|root| spelled.starts_with(&format!("{root}/"))));
                match inside {
                    Some(path) => self.open_link(Leads::File { path, line }, cx),
                    None => cx.open_url(&format!("file://{path}")),
                }
            }
            Some(target) => self.open_link(target, cx),
            None if link.trim_start().starts_with('#') => {}
            None => self.say(format!("Nothing to open at {link}"), cx),
        }
    }

    /// The pointer moved with a divider held: the two panes beside it share their room anew.
    pub fn drag_divider(&mut self, position: f32, cx: &mut Context<Self>) {
        let zoom = self.snapshot.zoom as f32;
        let Some(drag) = self.divider_drag.as_mut() else { return };
        let delta = f64::from((position - drag.start) / zoom.max(0.1));
        let shares =
            baboon_core::panes::split_math::dragged(&drag.from, drag.index, delta, drag.room, crate::workbench::panes::MINIMUM_PANE);
        if shares != drag.shares {
            drag.shares = shares;
            cx.notify();
        }
    }

    /// The divider was let go: the shares under the pointer become the layout's.
    pub fn drop_divider(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.divider_drag.take() else { return };
        if drag.shares != drag.from {
            self.panes(|layout| layout.set_shares(&drag.shares, drag.split));
            self.keep_selection();
        }
        cx.notify();
    }

    /// One of the main pages, wherever it is shown: the window's content, or a column.
    pub(crate) fn main_page(&self, view: MainView, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        match view {
            MainView::Pods => pods::page(self, window, cx).into_any_element(),
            MainView::Repos => crate::repos::page(self, window, cx).into_any_element(),
            MainView::SiliconBurn => crate::burn::page(self, cx).into_any_element(),
            MainView::GitOps => crate::gitops::page(self, cx).into_any_element(),
            MainView::Grotto => crate::grotto::page(self, window, cx).into_any_element(),
            MainView::PulseDeck => crate::pulse::page(self, cx).into_any_element(),
            MainView::DockedApps => crate::docked::page(self, cx).into_any_element(),
        }
    }

    pub(crate) fn keep_selection(&self) {
        let selection = self.selection.clone();
        self.ask(move |api| api.keep_window_from_view(selection));
    }

    /// Changes the panes of the tab showing, and keeps the window if they changed.
    pub(crate) fn panes(&mut self, change: impl FnOnce(&mut baboon_core::panes::Layout)) {
        if self.selection.change_layout(None, change) {
            self.keep_selection();
        }
    }

    /// Pages the engine asks to have shown: a terminal it just opened, a session resumed.
    /// Sessions a scan found under another id: a conversation open on the old one is the same
    /// conversation, so its page — showing, or remembered by another tab — goes to the new id
    /// rather than saying the session is not found.
    pub fn follow_sessions(&mut self, moved: Vec<(String, String)>, cx: &mut Context<Self>) {
        if moved.is_empty() {
            return;
        }
        self.selection.replace_pages(|page| match page {
            Page::Agent { id } => match moved.iter().find(|(old, _)| old == id) {
                Some((_, new)) => Page::Agent { id: new.clone() },
                None => page.clone(),
            },
            _ => page.clone(),
        });
        for (old, _) in &moved {
            // What was read under the old id is read again under the new one, from its log.
            self.talks.remove(old);
        }
        cx.notify();
    }

    pub fn show_pages(&mut self, pages: Vec<Page>, cx: &mut Context<Self>) {
        if pages.is_empty() || self.selection.workbench.is_none() {
            return;
        }
        baboon_core::trace::event(c"Workbench page selected");
        for page in pages {
            if let Page::Terminal { id } = &page {
                self.focus_terminal = Some(id.to_string().to_uppercase());
            }
            self.panes(|layout| layout.display(&page, false, false));
        }
        cx.notify();
    }

    fn ask_for_page(&self, job: impl FnOnce(&mut baboon_server::api::Api) -> Option<Page> + Send + 'static) {
        if let Some(store) = &self.store {
            store.perform_showing(job);
        }
    }

    pub fn pod(&self, project: Uuid, slug: &str) -> Option<&Pod> {
        self.snapshot.pod(project, slug)
    }

    /// The tab for a folder, from what is on screen: the pod one of whose worktrees it is, in
    /// any project; else, with the Grotto on, the space it is a folder of (or inside); else the
    /// worktree alone. Paths are matched as the scan wrote them: nothing here reads the disk.
    pub fn target_around(&self, path: &str) -> Target {
        let pod = self.snapshot.pod_holding(path);
        if let Some(pod) = pod {
            return Target::Pod { project_id: pod.project_id, slug: pod.slug.clone() };
        }
        let inside = |folder: &String| path == folder || path.starts_with(&format!("{folder}/"));
        if self.selection.available.contains(&baboon_core::window::MainView::Grotto) {
            if let Some((space, _)) = self.snapshot.spaces.iter().find(|(space, _)| space.folders.iter().any(inside)) {
                return Target::Space { id: space.id };
            }
        }
        Target::Worktree { path: path.to_string() }
    }

    /// What a tab says: the pod's name, or the folder's.
    pub fn tab_title(&self, target: &Target) -> String {
        match target {
            Target::Pod { project_id, slug } => self.pod(*project_id, slug).map(Pod::name).unwrap_or_else(|| slug.clone()),
            Target::Worktree { path } => {
                std::path::Path::new(path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| path.clone())
            }
            Target::Space { id } => {
                self.snapshot.spaces.iter().find(|(space, _)| space.id == *id).map_or("Space".to_string(), |(space, _)| space.name.clone())
            }
        }
    }

    pub fn open_menu(&mut self, position: Point<Pixels>, items: Vec<MenuItem>, cx: &mut Context<Self>) {
        self.menu = Some(Menu { position, items, open: None });
        self.menu_bar.menu_here = false;
        self.settings.menu_here =
            self.settings.window.is_some_and(|settings| Some(gpui::AnyWindowHandle::from(settings)) == self.acting_window);
        cx.notify();
    }

    pub fn run(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        // Asked for in the menu bar's panel, done in the app's window.
        if self.hand_to_window(&act, window, cx) {
            return;
        }
        // Going anywhere else in the window puts the settings away, unless they have a window.
        // The clock's beat is nobody's click: an open menu stays open through it.
        if !matches!(act, Act::Tick) {
            self.acting_window = Some(window.window_handle());
            self.menu = None;
            if !matches!(act, Act::Projects(_)) {
                self.projects.menu = false;
            }
        }
        if self.settings_cover()
            && matches!(
                act,
                Act::ShowMainView(_)
                    | Act::ShowAll
                    | Act::SelectTab(_)
                    | Act::OpenPod { .. }
                    | Act::OpenWorktree { .. }
                    | Act::OpenAround { .. }
                    | Act::OpenAttention(_)
                    | Act::ShowPage(_)
                    | Act::StepTab(_)
            )
        {
            self.settings.open = false;
        }
        match act {
            Act::DismissMenu => {}
            Act::FocusFilter => {
                // The filter is the page's: from a pod's tab, ⌘F goes back to the pages first.
                if self.selection.workbench.is_some() {
                    self.selection.show_all_pods();
                    self.keep_selection();
                }
                let handle = self.filter.focus_handle(cx);
                window.focus(&handle, cx);
            }
            Act::ClearFilter => {
                self.search.clear();
                self.filter.update(cx, |field, cx| field.set_text("", cx));
                window.focus(&self.focus, cx);
            }
            Act::StepTab(by) => {
                // All, then every open tab, round and round.
                let count = self.selection.open.len() as i64 + 1;
                let at = self
                    .selection
                    .workbench
                    .as_ref()
                    .and_then(|showing| self.selection.open.iter().position(|tab| tab == showing))
                    .map_or(0, |index| index as i64 + 1);
                match (at + by).rem_euclid(count) {
                    0 => self.selection.show_all_pods(),
                    index => {
                        let target = self.selection.open[index as usize - 1].clone();
                        self.selection.activate_workbench(&target);
                    }
                }
                self.keep_selection();
            }
            Act::CloseShowingTab => {
                if let Some(target) = self.selection.workbench.clone() {
                    self.selection.close_tab(&target);
                    self.keep_selection();
                }
            }
            Act::ToggleFoldKey(key) => {
                if !self.folds.remove(&key) {
                    self.folds.insert(key);
                }
            }
            Act::Open { page, beside } => {
                match &page {
                    // The changes opened are unfolded in the sidebar, as their head's own click
                    // would; nothing else is folded or unfolded by opening a page.
                    Page::Changes { path } => {
                        self.folds.insert(crate::workbench::sidebar::fold_key("changes", path));
                        self.load_changes(path, cx)
                    }
                    Page::File { path } => self.load_file(path, cx),
                    Page::Graph { path } => self.load_graph(path, cx),
                    _ => {}
                }
                self.panes(|layout| layout.display(&page, beside, false))
            }
            Act::ToggleChanges { path } => {
                let key = crate::workbench::sidebar::fold_key("changes", &path);
                if !self.folds.remove(&key) {
                    self.folds.insert(key);
                    self.load_changes(&path, cx);
                    let page = Page::changes(&path);
                    self.panes(|layout| layout.display(&page, false, false));
                }
            }
            Act::SelectChange { path, file, side, beside } => {
                self.select_change(&path, file, side, false, cx);
                let page = Page::changes(&path);
                self.panes(|layout| layout.display(&page, beside, false));
            }
            Act::SetChangeScope { path, scope } => {
                let state = self.changes_of(&path, cx);
                if state.scope != scope {
                    state.scope = scope;
                    state.list = None;
                    state.selected = None;
                    state.shown = None;
                    self.load_changes(&path, cx);
                }
            }
            Act::SetDiffSideBySide { path, side_by_side } => {
                let state = self.changes_of(&path, cx);
                state.side_by_side = Some(side_by_side);
                // The rows of one view are not the rows of the other.
                state.expanded.clear();
            }
            Act::ToggleChangeFolder { path, folder } => {
                let state = self.changes_of(&path, cx);
                if !state.collapsed.remove(&folder) {
                    state.collapsed.insert(folder);
                }
            }
            Act::Stage { path, files } => self.change_repository(
                &path,
                move |folder| baboon_core::changes::stage(&files.iter().map(String::as_str).collect::<Vec<_>>(), folder),
                |_, _| {},
                cx,
            ),
            Act::Unstage { path, files } => self.change_repository(
                &path,
                move |folder| baboon_core::changes::unstage(&files.iter().map(String::as_str).collect::<Vec<_>>(), folder),
                |_, _| {},
                cx,
            ),
            Act::AskDiscard { path, file } => {
                let untracked = file.status == baboon_core::changes::Status::Untracked;
                self.sheet = Some(crate::sheets::Sheet::Question(crate::sheets::Question {
                    title: format!("Discard changes to {}?", file.file_name()),
                    detail: if untracked {
                        format!("{} is untracked; discarding deletes it. This cannot be undone.", file.path)
                    } else {
                        format!("{} goes back to what is staged (or committed). This cannot be undone.", file.path)
                    },
                    confirm: if untracked { "Delete File".into() } else { "Discard Changes".into() },
                    destructive: true,
                    act: Some(Act::Discard { path, file }),
                }));
            }
            Act::Discard { path, file } => {
                self.change_repository(&path, move |folder| baboon_core::changes::discard(&file, folder), |_, _| {}, cx)
            }
            Act::StageAll { path } => {
                let files: Vec<String> = self
                    .changes
                    .get(&path)
                    .map(|state| state.unstaged().into_iter().map(|file| file.path.clone()).collect())
                    .unwrap_or_default();
                self.run(Act::Stage { path, files }, window, cx);
                return;
            }
            Act::UnstageAll { path } => {
                let files: Vec<String> = self
                    .changes
                    .get(&path)
                    .map(|state| state.staged().into_iter().map(|file| file.path.clone()).collect())
                    .unwrap_or_default();
                self.run(Act::Unstage { path, files }, window, cx);
                return;
            }
            Act::Commit { path } => self.commit(&path, cx),
            Act::WriteCommitMessage { path } => self.write_commit_message(&path, cx),
            Act::ReadScripts { path } => self.read_scripts(&path, cx),
            Act::RunScript { directory, command, title } => self.ask_for_page(move |api| {
                let terminal = api.hosting.open(&directory, Some(&command), Some(&title), None, None, false).ok()?;
                api.refresh_activity(true);
                Uuid::parse_str(&terminal.id).ok().map(|id| Page::Terminal { id })
            }),
            Act::ToggleFiles { path } => {
                let key = crate::workbench::sidebar::fold_key("files", &path);
                if !self.folds.remove(&key) {
                    self.folds.insert(key);
                    self.read_tree(&path, cx);
                    // The tree colours what has changed, so the list of changes is read with it.
                    if !self.changes.contains_key(&path) {
                        self.load_changes(&path, cx);
                    }
                }
            }
            Act::ToggleFolder { worktree, folder } => self.toggle_folder(&worktree, &folder, cx),
            Act::OpenLink { link, base } => self.follow_link(&link, base.as_deref(), cx),
            Act::CycleSidebarFold => {
                let next = self.sidebar_fold().next();
                self.set_sidebar_fold(next, cx);
            }
            Act::CycleTreeFold { path } => self.cycle_tree_fold(&path, cx),
            Act::SetChangesAsTree(tree) => {
                // Shown at once; the stored setting follows, and the next snapshot agrees.
                std::sync::Arc::make_mut(&mut self.snapshot).prefs.changes_as_tree = tree;
                self.ask(move |api| {
                    api.engine.set_setting(&["changesViewAsTree"], serde_json::json!(tree));
                });
            }
            Act::RevealFile { path, beside } => self.reveal_file(&path, beside, cx),
            Act::OpenFile { path, beside, keep } => {
                self.load_file(&path, cx);
                let page = Page::file(&path);
                self.panes(|layout| layout.display(&page, beside, !keep));
            }
            Act::GitHubPane(act) => {
                self.github_pane_act(act, cx);
                return;
            }
            Act::Update(act) => {
                self.update_act(act, window, cx);
                cx.notify();
                return;
            }
            Act::Tickets(act) => {
                self.tickets_act(act, cx);
                return;
            }
            Act::ReviewPane(act) => {
                self.review_pane_act(act, window, cx);
                return;
            }
            Act::Pod(act) => {
                self.pod_act(act, window, cx);
                return;
            }
            Act::Header(act) => {
                self.header_act(act, window, cx);
                return;
            }
            Act::Column(act) => {
                self.column_act(act, window, cx);
                return;
            }
            Act::NewEntry { worktree, parent, directory } => self.start_new_entry(&worktree, &parent, directory, window, cx),
            Act::SaveFile(path) => {
                if let Some(path) = path.or_else(|| self.focused_file()) {
                    self.save_file(&path, false, cx);
                }
            }
            Act::SaveAnyway(path) => self.save_file(&path, true, cx),
            Act::DismissConflict => self.files.conflict = None,
            Act::RevertFile(path) => self.revert_file(&path, cx),
            Act::ShowMarkdownSource { path, source } => {
                if source {
                    self.files.as_source.insert(path);
                } else {
                    self.files.as_source.remove(&path);
                }
            }
            Act::RevealInFinder(path) => {
                // Finder is asked off this thread; nothing waits on it.
                cx.background_executor()
                    .spawn(async move {
                        {
                            baboon_core::platform::reveal(&path);
                        }
                    })
                    .detach();
                return;
            }
            Act::CopyText(text) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                return;
            }
            Act::OverviewNote => self.overview_note = !self.overview_note,
            Act::ReturnToPodBranch(path) => {
                self.ask_then(
                    cx,
                    move |api| api.return_to_pod_branch(&path),
                    |shell, answer, cx| {
                        // Git's refusal is said; "not safe now" needs no words, the button says why.
                        if let Err(why) = answer {
                            shell.sheet = Some(crate::sheets::Sheet::Question(crate::sheets::Question {
                                title: "The branch could not be checked out".into(),
                                detail: why,
                                confirm: "OK".into(),
                                destructive: false,
                                act: None,
                            }));
                        }
                        cx.notify();
                    },
                );
            }
            Act::Popover(popover) => {
                // Asked for again, the account on show goes away.
                self.popover = match (&self.popover, popover) {
                    (Some(showing), Some(asked)) if showing.about == asked.about => None,
                    (_, asked) => asked,
                };
                cx.notify();
                return;
            }
            Act::Project(act) => {
                self.project_act(act, window, cx);
                return;
            }
            Act::Jump(act) => {
                self.jump_act(act, window, cx);
                return;
            }
            Act::Activate(paths) => {
                let open = paths.iter().any(|path| self.snapshot.windows.get(path).is_some_and(|state| state.is_open()));
                let (front, cursor, terminal) = self.snapshot.prefs.click_opens.plan(open);
                if front {
                    let what = baboon_server::api::WindowsMove::Front;
                    self.run(Act::Pod(crate::pod_menu::PodAct::Windows { paths: paths.clone(), what }), window, cx);
                }
                if cursor {
                    self.run(Act::OpenInCursor(paths.clone()), window, cx);
                }
                if terminal {
                    self.run(Act::OpenInTerminal(paths), window, cx);
                }
                return;
            }
            Act::OpenFileInCursor(file) => {
                self.ask_then(
                    cx,
                    move |api| api.open_file_in_cursor(&file),
                    |shell, opened, cx| {
                        if let Err(problem) = opened {
                            shell.say(problem, cx);
                        }
                    },
                );
            }
            Act::OpenInCursor(paths) => {
                if !paths.is_empty() {
                    self.ask_then(
                        cx,
                        move |api| api.open_in_cursor(&paths),
                        |shell, opened, cx| {
                            if let Err(problem) = opened {
                                shell.say(problem, cx);
                            }
                        },
                    );
                }
            }
            Act::OpenInTerminal(paths) => {
                self.terminal_act(crate::terminal_chooser::TerminalAct::OpenAt(paths), cx);
                return;
            }
            Act::MenuBar(act) => self.menu_bar_act(act, window, cx),
            Act::Arrival(act) => {
                self.arrival_act(act, cx);
                return;
            }
            Act::Quit(act) => {
                self.quit_act(act, cx);
                return;
            }
            Act::PaneKey(key) => self.pane_key(key),
            Act::DropPage { dragged, pane, zone } => self.drop_page(*dragged, pane, zone, cx),
            Act::Terminal(act) => {
                self.terminal_act(act, cx);
                return;
            }
            Act::Backup(act) => {
                self.backup_act(act, window, cx);
                return;
            }
            Act::Repo(act) => {
                self.repo_act(act, window, cx);
                return;
            }
            Act::Review(act) => {
                self.review_act(act, window, cx);
                return;
            }
            Act::Skills(act) => {
                self.skills_act(act, window, cx);
                return;
            }
            Act::Docked(act) => {
                self.docked_act(act, window, cx);
                return;
            }
            Act::Settings(act) => {
                self.settings_act(act, window, cx);
                return;
            }
            Act::Setup(act) => {
                self.setup_act(act, window, cx);
                return;
            }
            Act::Pulse(act) => {
                self.pulse_act(act, window, cx);
                return;
            }
            Act::Pets(act) => {
                self.pets_act(act, cx);
                return;
            }
            Act::Choose(act) => {
                self.choose_act(act, window, cx);
                return;
            }
            Act::Routines(act) => {
                self.routines_act(act, window, cx);
                return;
            }
            Act::Grotto(act) => {
                self.grotto_act(act, window, cx);
                return;
            }
            Act::Pulls(act) => {
                self.pulls_act(act, window, cx);
                return;
            }
            Act::GitOps(act) => {
                self.gitops_act(act, window, cx);
                return;
            }
            Act::Burn(act) => {
                self.burn_act(act, cx);
                return;
            }
            Act::Repos(act) => {
                self.repos_act(act, window, cx);
                return;
            }
            Act::Sheet(act) => {
                self.sheet_act(act, window, cx);
                return;
            }
            Act::StopProcess { pid, force } => {
                self.stop_process(pid, force, cx);
                return;
            }
            Act::RequestAccessibility => {
                // Only the app asks; a test never brings up the system's prompt.
                if self.asks_accessibility {
                    baboon_core::ax::ask_trust();
                }
                self.run(Act::OpenUrl("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility".into()), window, cx);
            }
            Act::OpenUrl(url) => {
                cx.open_url(&url);
                return;
            }
            Act::ResetAccessibility => {
                let Some(reset) = self.accessibility_reset.clone() else { return };
                if self.resetting_accessibility {
                    return;
                }
                self.resetting_accessibility = true;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().spawn(async move { reset() }).await;
                    let _ = this.update(cx, |shell: &mut Shell, cx| {
                        shell.resetting_accessibility = false;
                        // Whether the windows can be read now is the scan's to say.
                        shell.ask(|api| {
                            api.refresh_activity(true);
                        });
                        cx.notify();
                    });
                })
                .detach();
            }
            Act::SetGraphScope { path, scope } => {
                let graph = self.graphs.entry(path.clone()).or_default();
                if graph.scope != scope {
                    // Another history: what was picked in the old one is let go.
                    graph.rescope(scope);
                    self.load_graph(&path, cx);
                }
            }
            Act::SetGraphSideBySide { path, side_by_side } => {
                let graph = self.graphs.entry(path).or_default();
                graph.side_by_side = Some(side_by_side);
                // The rows of one view are not the rows of the other.
                graph.expanded.clear();
            }
            Act::SelectCommit { path, hash } => self.select_commit(&path, &hash, cx),
            Act::SelectCommitFile { path, file } => self.select_commit_file(&path, file, cx),
            Act::MoreCommits { path } => {
                if let Some(graph) = self.graphs.get_mut(&path) {
                    graph.limit += baboon_core::history::PAGE_SIZE;
                    self.load_graph(&path, cx);
                }
            }
            Act::ToggleTurn { session, turn } => self.toggle_turn(&session, &turn),
            Act::ToggleStep { session, step } => self.toggle_step(&session, &step),
            Act::ToggleSteps { session, turn } => self.toggle_steps(&session, &turn),
            Act::ToggleLines { session, step } => self.toggle_lines(&session, &step),
            Act::ShowSteps { session, turn } => self.show_steps(&session, &turn),
            Act::MoveBlock(by) => {
                self.move_block(by);
            }
            Act::CopySelectedBlock => {
                if let Some(text) = self.selected_block_markdown() {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                }
                return;
            }
            Act::ToggleThinking => self.toggle_thinking(),
            Act::TurnMenu { session, turn } => self.turn_menu(&session, &turn, window, cx),
            Act::StepMenu { session, step } => self.step_menu(&session, &step, window, cx),
            Act::Tick => {
                self.look_for_git(cx);
                self.take_note_clicks(window, cx);
                // The docked apps chosen for the top bar are listed whatever page shows.
                if self.selection.available.contains(&baboon_core::window::MainView::DockedApps) {
                    self.docked_load(cx);
                }
                self.sync_watching();
                self.look(window.is_window_active());
                self.read_talks(cx);
                self.read_graphs(cx);
                let on_routines = self.selection.workbench.is_none()
                    && self.selection.main_view == MainView::Pods
                    && self.snapshot.kind == PodKind::Routines;
                self.routines_tick(on_routines, cx);
                // The deck samples only while its page is the one on screen.
                let on_pulse = self.selection.workbench.is_none() && self.selection.main_view == MainView::PulseDeck;
                self.pulse_visible(on_pulse, cx);
                self.pulse_bar_tick(cx);
                if self.terminals.is_none() {
                    self.terminals = Some(Default::default());
                    self.terminal_act(crate::terminal_chooser::TerminalAct::Look, cx);
                }
                self.reviews_tick(cx);
                // Locked, a docked window another hand moved is put back at the next look.
                self.docked_visible(self.on_docked_page(), window, cx);
                if self.selection.workbench.is_none() {
                    self.page_shown(self.selection.main_view, window, cx);
                }
                // An output page that lost its tab stops being followed.
                let open: std::collections::HashSet<i32> = match self.selection.workbench {
                    Some(_) => self
                        .selection
                        .layout_for(None)
                        .panes()
                        .iter()
                        .flat_map(|pane| {
                            pane.tabs.iter().filter_map(|page| if let Page::Output { pid } = page { Some(*pid) } else { None })
                        })
                        .collect(),
                    None => Default::default(),
                };
                self.outputs.retain(|pid, _| open.contains(pid));
                // The trees open in the tab showing, and the files its panes show.
                for path in self.open_trees() {
                    self.read_tree(&path, cx);
                }
                let (showing, open) = self.files_in_panes();
                for path in showing {
                    self.load_file(&path, cx);
                }
                self.forget_closed_files(&open, cx);
                // What the pages on screen show is read again; nothing hidden is.
                for path in self.showing_changes() {
                    if !self.changes.get(&path).is_some_and(|state| state.loading || state.busy) {
                        self.load_changes(&path, cx);
                    }
                }
                return;
            }
            Act::FocusPane(pane) => self.panes(|layout| layout.focus(pane)),
            Act::ActivateTab { pane, page } => self.panes(|layout| layout.activate_tab(&page, pane)),
            Act::KeepTab { pane, page } => self.panes(|layout| {
                layout.activate_tab(&page, pane);
                layout.pin(&page, pane);
            }),
            Act::ClosePaneTab { pane, page } => self.panes(|layout| {
                layout.close_tab_in(&page, Some(pane));
            }),
            Act::Pane { pane, page, action } => self.panes(|layout| layout.perform(action, &page, pane)),
            Act::SplitPane { pane, axis } => self.panes(|layout| {
                baboon_core::trace::event(c"Workbench pane split");
                layout.split_pane(Some(pane), axis);
            }),
            Act::ClosePane(pane) => self.panes(|layout| {
                layout.close_pane(Some(pane));
            }),
            Act::ShowFace { pane, page, replacing } => self.panes(|layout| layout.show_face(&page, &replacing, Some(pane))),
            Act::NewTerminal { path } => self.ask_for_page(move |api| {
                let terminal = api.hosting.open(&path, None, None, None, None, false).ok()?;
                api.refresh_activity(true);
                Uuid::parse_str(&terminal.id).ok().map(|id| Page::Terminal { id })
            }),
            Act::StartAgent { path, provider } => self.ask_for_page(move |api| {
                let terminal = api.hosting.start_agent(provider, &path, None, None, false).ok()?;
                api.refresh_activity(true);
                Uuid::parse_str(&terminal.id).ok().map(|id| Page::Terminal { id })
            }),
            Act::Resume { path, session } => self.ask_for_page(move |api| {
                let found = api.sessions_at(&path).iter().find(|one| one.id() == session).cloned()?;
                let terminal = match api.hosting.resume(&found) {
                    baboon_core::hosting::Resume::Showing(id)
                    | baboon_core::hosting::Resume::Typed(id)
                    | baboon_core::hosting::Resume::Opened(id) => id,
                    baboon_core::hosting::Resume::Refused(_) => return None,
                };
                // The window shows it itself, here: nothing is left for another reader.
                api.hosting.take_shown();
                api.refresh_activity(true);
                Uuid::parse_str(&terminal).ok().map(|id| Page::Terminal { id })
            }),
            Act::CloseTerminal(id) => {
                if let Ok(parsed) = Uuid::parse_str(&id) {
                    let gone = Page::Terminal { id: parsed };
                    self.selection.replace_pages(|page| if *page == gone { Page::Overview } else { page.clone() });
                }
                self.ask(move |api| {
                    api.close_terminal(&id);
                    api.refresh_activity(true);
                });
            }
            Act::ShowPage(index) => {
                if let Some(view) = self.selection.available.get(index).copied() {
                    self.selection.show_main_view(view);
                    self.selection.show_all_pods();
                    self.keep_selection();
                    self.page_shown(view, window, cx);
                }
            }
            Act::AppMenu(menu, item) => self.app_menu_act(menu, item, window, cx),
            Act::ShowMainView(view) => {
                baboon_core::trace::event(c"Main view selected");
                self.selection.show_main_view(view);
                self.selection.show_all_pods();
                self.keep_selection();
                self.page_shown(view, window, cx);
            }
            Act::ShowAll => {
                self.selection.show_all_pods();
                self.keep_selection();
            }
            Act::OpenPod { project, slug } => {
                self.selection.activate_workbench(&Target::Pod { project_id: project, slug });
                self.keep_selection();
            }
            Act::OpenWorktree { path } => {
                self.selection.activate_workbench(&Target::Worktree { path });
                self.keep_selection();
            }
            Act::OpenAround { path } => {
                let target = self.target_around(&path);
                self.selection.activate_workbench(&target);
                self.keep_selection();
            }
            Act::OpenAttention(session) => self.open_attention(session, cx),
            Act::Session(act) => self.session_act(act, cx),
            Act::SelectTab(target) => {
                baboon_core::trace::event(c"Workbench selected");
                self.selection.activate_workbench(&target);
                self.keep_selection();
            }
            Act::CloseTab(target) => {
                self.selection.close_tab(&target);
                self.keep_selection();
            }
            Act::CloseOtherTabs(target) => {
                self.selection.close_other_tabs(&target);
                self.keep_selection();
            }
            Act::CloseAllTabs => {
                self.selection.close_all_tabs();
                self.keep_selection();
            }
            Act::Chain(acts) => {
                for act in acts {
                    self.run(act, window, cx);
                }
                return;
            }
            Act::SelectProject(id) => {
                self.edit(|snapshot| snapshot.selected_project = Some(id));
                self.selection.show_all_pods();
                self.keep_selection();
                self.ask(move |api| {
                    if api.engine.select_project(id) {
                        api.refresh();
                    }
                });
            }
            Act::Projects(act) => {
                self.projects_act(act, window, cx);
                return;
            }
            Act::SetScope(scope) => {
                self.edit(|snapshot| snapshot.scope = scope);
                self.ask(move |api| {
                    if api.engine.set_project_scope(scope) {
                        api.refresh();
                    }
                });
            }
            Act::SetKind(kind) => {
                self.edit(|snapshot| snapshot.kind = kind);
                self.ask(move |api| {
                    api.engine.set_pods_kind(kind);
                });
            }
            Act::SetSort(sort) => {
                self.edit(|snapshot| snapshot.sort = sort);
                self.ask(move |api| {
                    api.engine.set_pods_sort(sort);
                });
            }
            Act::SetZoom(zoom) => self.set_zoom(zoom),
            Act::ZoomBy(steps) => self.set_zoom(selection::zoom_stepped(self.snapshot.zoom, steps)),
            Act::CycleTheme => {
                if let Some(next) = self.next_favorite_theme() {
                    self.set_theme_now(next);
                }
            }
            Act::CycleThemeFrom(origin) => {
                self.motion.dipped = Some(self.motion.now());
                match self.next_favorite_theme() {
                    Some(next) => self.theme_with_splash(next, origin),
                    // Nothing to move to: the brush opens the favourites to choose some.
                    None => self.run(
                        Act::Settings(crate::settings::SettingsAct::Open(Some(baboon_core::settings_catalog::Tab::Appearance))),
                        window,
                        cx,
                    ),
                }
                cx.notify();
            }
            Act::SetTheme(id) => self.set_theme_now(id),
            Act::Refresh => self.refresh_page(cx),
            Act::RefreshWorktree(path) => self.refresh_worktree(&path, cx),
            Act::WorktreeMenu(path) => {
                let Some(target) = self.selection.workbench.clone() else { return };
                let Some(worktree) =
                    crate::workbench::worktrees(&self.snapshot, &target).into_iter().find(|worktree| worktree.path == path)
                else {
                    return;
                };
                if self.terminals.is_none() {
                    self.terminal_act(crate::terminal_chooser::TerminalAct::Look, cx);
                }
                let items = crate::workbench::header::worktree_strip(self, &worktree);
                self.open_menu(window.mouse_position(), items, cx);
            }
            Act::ToggleFold(project) => {
                if !self.unfolded.remove(&project) {
                    self.unfolded.insert(project);
                }
            }
            Act::TogglePin { project, slug } => {
                let pinned = !self.pod(project, &slug).is_some_and(Pod::is_pinned);
                self.ask(move |api| {
                    api.engine.set_pod_pinned(project, &slug, pinned);
                });
            }
        }
        cx.notify();
    }

    fn set_zoom(&mut self, zoom: f64) {
        self.edit(|snapshot| snapshot.zoom = zoom);
        self.ask(move |api| {
            api.engine.set_ui_zoom(zoom);
        });
    }

    /// The favourite the cycle moves to: the one after the current theme, wrapping; the first
    /// when the current theme is not a favourite; none when there is nothing else.
    pub(crate) fn next_favorite_theme(&self) -> Option<String> {
        let favorites: Vec<&str> =
            self.snapshot.favorite_themes.iter().map(String::as_str).filter(|id| baboon_core::themes::find(id).is_some()).collect();
        match favorites.iter().position(|id| *id == self.snapshot.theme_id) {
            None => favorites.first().map(|id| id.to_string()),
            Some(_) if favorites.len() < 2 => None,
            Some(index) => Some(favorites[(index + 1) % favorites.len()].to_string()),
        }
    }

    pub(crate) fn set_theme_now(&mut self, id: String) {
        if baboon_core::themes::find(&id).is_none() {
            return;
        }
        self.edit(|snapshot| snapshot.theme_id = id.clone());
        self.repaint();
        self.theme_changed = true;
        self.ask(move |api| {
            api.engine.set_theme(&id);
        });
    }
}

fn is_dark(window: &Window) -> bool {
    matches!(window.appearance(), gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark)
}

impl Focusable for Shell {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The zoom is the window's rem: every length is written in points through `pt`.
        window.set_rem_size(px(16.0 * self.snapshot.zoom as f32));
        if self.focus.contains_focused(window, cx) {
            self.had_focus = window.focused(cx);
        }
        cx.set_global(crate::tip::UnderMenu(self.menu.is_some() || self.projects.menu));
        self.filter_open = self.filter.focus_handle(cx).is_focused(window);
        self.launchers.clear();
        if std::mem::take(&mut self.theme_changed) {
            self.tint_fields(cx);
        }
        self.sync_scripts(cx);
        self.docked_frame(window, cx);
        if let Some(view) = self.focus_terminal.take().and_then(|id| self.screens.get(&id).cloned()) {
            let handle = view.read(cx).focus.clone();
            window.focus(&handle, cx);
        }
        if self.menu_bar.alone {
            let alone = crate::menubar::alone(self, false, window, cx);
            self.motion_frame(window, cx);
            return alone;
        }
        let palette = self.palette.clone();
        self.prepare_pets(window, cx);
        let plainly_asked = matches!(self.sheet, Some(crate::sheets::Sheet::Question(_)));
        // What the app has to say over its main pages: what a new copy needs, then a release
        // that waits. Never over another program's window.
        let over_page = if self.selection.workbench.is_none() && self.selection.main_view != MainView::DockedApps {
            let said: Vec<_> = crate::arrival::banners(self, cx).into_iter().chain(crate::updates_pane::banner(self, cx)).collect();
            (!said.is_empty()).then(|| div().flex().flex_col().flex_none().children(said))
        } else {
            None
        };
        let content = match &self.selection.workbench {
            // Settings take the window's content while they are open; the tabs wait behind.
            _ if self.settings_cover() => crate::settings::page(self, cx).into_any_element(),
            // Split, the window is its columns side by side: the selection is the focused one.
            _ if self.selection.is_split() => crate::columns::view(self, window, cx).into_any_element(),
            Some(target) => {
                let zoom = self.snapshot.zoom as f32;
                let viewport = window.viewport_size();
                let height = f32::from(viewport.height) / zoom - crate::topbar::HEIGHT - crate::tabstrip::HEIGHT;
                crate::workbench::page(self, target, f32::from(viewport.width) / zoom, height, window, cx).into_any_element()
            }
            None => match over_page {
                Some(banner) => div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .child(banner)
                    .child(div().flex_1().min_h_0().child(self.main_page(self.selection.main_view, window, cx)))
                    .into_any_element(),
                None => self.main_page(self.selection.main_view, window, cx),
            },
        };
        let root = div()
            .id("shell")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            // Locked, a click anywhere in the window leaves the docked windows over it.
            .capture_any_mouse_down(cx.listener(|this, _, window, cx| this.docked_tuck(window, cx)))
            .child(crate::first_click::guard(self));
        let tree = crate::app_menu::answer(root, cx)
            .on_action(cx.listener(|this, _: &ZoomIn, window, cx| this.run(Act::ZoomBy(1), window, cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, window, cx| this.run(Act::ZoomBy(-1), window, cx)))
            .on_action(cx.listener(|this, _: &ZoomReset, window, cx| this.run(Act::SetZoom(1.0), window, cx)))
            .on_action(cx.listener(|this, _: &Find, window, cx| this.run(Act::FocusFilter, window, cx)))
            .on_action(cx.listener(|this, _: &FindInTalk, window, cx| this.find_in_talk(window, cx)))
            // The pets' keys do something only while pets live here.
            .on_action(cx.listener(|this, _: &PetsStage, window, cx| match this.pets.settings.active() {
                true => this.run(Act::Pets(crate::pets::PetAct::ToggleStage), window, cx),
                false => cx.propagate(),
            }))
            .on_action(cx.listener(|this, _: &PetsSound, window, cx| match this.pets.settings.active() {
                true => this.run(Act::Pets(crate::pets::PetAct::ToggleSounds), window, cx),
                false => cx.propagate(),
            }))
            // Calling and treating are for pets that are out front.
            .on_action(cx.listener(|this, _: &PetsCallOver, window, cx| {
                if this.pets.settings.any_out_front() {
                    this.run(Act::Pets(crate::pets::PetAct::CallOver), window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &PetsTreat, window, cx| {
                if this.pets.settings.any_out_front() {
                    this.run(Act::Pets(crate::pets::PetAct::Treat), window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ManagePets, window, cx| {
                this.run(Act::Settings(crate::settings::SettingsAct::Open(Some(baboon_core::settings_catalog::Tab::Pets))), window, cx)
            }))
            // The block keys are a conversation's; anywhere else they are whoever's they were.
            .on_action(cx.listener(|this, _: &BlockUp, window, cx| match this.focused_talk() {
                Some(_) => this.run(Act::MoveBlock(-1), window, cx),
                None => cx.propagate(),
            }))
            .on_action(cx.listener(|this, _: &BlockDown, window, cx| match this.focused_talk() {
                Some(_) => this.run(Act::MoveBlock(1), window, cx),
                None => cx.propagate(),
            }))
            .on_action(cx.listener(|this, _: &CopyBlock, window, cx| match this.selected_block_markdown() {
                Some(_) => this.run(Act::CopySelectedBlock, window, cx),
                None => cx.propagate(),
            }))
            .on_action(cx.listener(|this, _: &Reload, window, cx| this.run(Act::Refresh, window, cx)))
            .on_action(cx.listener(|this, _: &Jump, window, cx| this.run(Act::Jump(crate::jump::JumpAct::Toggle), window, cx)))
            .on_action(
                cx.listener(|this, _: &CheckForUpdates, window, cx| {
                    this.run(Act::Update(crate::updates_pane::UpdateAct::Show), window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ShowSettings, window, cx| {
                this.run(Act::Settings(crate::settings::SettingsAct::Open(None)), window, cx)
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.run(Act::StepTab(1), window, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| this.run(Act::StepTab(-1), window, cx)))
            .on_action(cx.listener(|this, _: &CloseCurrentTab, window, cx| this.run(Act::CloseShowingTab, window, cx)))
            .on_action(cx.listener(|this, _: &SaveFile, window, cx| this.run(Act::SaveFile(None), window, cx)))
            .on_action(cx.listener(|this, _: &NextTheme, window, cx| this.run(Act::CycleTheme, window, cx)))
            .on_action(cx.listener(|this, _: &KeepAwake, window, cx| this.run(Act::Pulse(crate::pulse::PulseAct::ToggleAwake), window, cx)))
            .on_action(cx.listener(|this, _: &Page1, window, cx| this.run(Act::ShowPage(0), window, cx)))
            .on_action(cx.listener(|this, _: &Page2, window, cx| this.run(Act::ShowPage(1), window, cx)))
            .on_action(cx.listener(|this, _: &Page3, window, cx| this.run(Act::ShowPage(2), window, cx)))
            .on_action(cx.listener(|this, _: &Page4, window, cx| this.run(Act::ShowPage(3), window, cx)))
            // ⌘5, ⌘6 and ⌘7 are a page each, whichever of them are switched on: Pulse Deck,
            // the Grotto, Docked Apps.
            .on_action(cx.listener(|this, _: &Page5, window, cx| this.show_optional_page(MainView::PulseDeck, window, cx)))
            .on_action(cx.listener(|this, _: &Page6, window, cx| this.show_optional_page(MainView::Grotto, window, cx)))
            .on_action(cx.listener(|this, _: &Page7, window, cx| this.show_optional_page(MainView::DockedApps, window, cx)))
            // With a sheet up and no field holding the keys, Escape closes it and Return agrees.
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if this.quit_prompt.is_some() {
                    if event.keystroke.key == "escape" {
                        this.run(Act::Quit(crate::app_menu::QuitAct::Cancel), window, cx);
                    }
                    return;
                }
                if event.keystroke.key == "escape" && this.projects.shown() && this.project_sheet.is_none() {
                    this.run(Act::Projects(crate::projects::ProjectsAct::Back), window, cx);
                    return;
                }
                if this.sheet.is_none() {
                    // Escape lets a selected block of the conversation go, and stops choosing pods.
                    if event.keystroke.key == "escape" && (this.release_block() || this.pod_selection.end()) {
                        cx.notify();
                    }
                    return;
                }
                match event.keystroke.key.as_str() {
                    "escape" => this.run(Act::Sheet(crate::sheets::SheetAct::Dismiss), window, cx),
                    "enter" if matches!(this.sheet, Some(crate::sheets::Sheet::DeletePod(_))) => {}
                    "enter" if matches!(this.sheet, Some(crate::sheets::Sheet::NewPod(_))) => {
                        this.run(Act::Sheet(crate::sheets::SheetAct::Submit), window, cx)
                    }
                    _ => {}
                }
            }))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .text_color(palette.text())
            .text_size(pt(13.0))
            .child(backdrop::backdrop(&palette))
            // Backstage: behind the content, seen through its gaps.
            .children(crate::pets::stage(self, baboon_core::pets::engine::Layer::Backstage, cx))
            .child(topbar::bar(self, window, cx))
            .child(tabstrip::strip(self, cx))
            .child(
                crate::columns::hears_tab(div().id("window-page"), None, self.selection.is_split(), cx)
                    .on_drop(cx.listener(|this, dragged: &crate::columns::DraggedTab, window, cx| {
                        if let Some((beside, leading)) = this.column_drop.take() {
                            let target = dragged.target.clone();
                            this.run(Act::Column(crate::columns::ColumnAct::Drop { target, beside, leading }), window, cx);
                        }
                    }))
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(content)
                    .children(crate::columns::drop_highlight(self, None, cx)),
            )
            // Out front: over the content, taking only the presses that land on a pet.
            .children(crate::pets::stage(self, baboon_core::pets::engine::Layer::Front, cx))
            .children(crate::pets::dock(self, cx))
            .children(crate::splits::overlay(self, cx))
            .children(crate::docked::overlay(self, cx))
            .children(if plainly_asked { None } else { crate::sheets::overlay(self, cx) })
            .children(crate::reviews::overlay(self, cx))
            .children(crate::reviews::question_overlay(self, cx))
            .children(crate::pulse_clock::overlay(self, cx))
            .children(crate::review_skills::overlay(self, cx))
            .children(crate::repo_sheets::overlay(self, cx))
            .children(crate::grotto::overlay(self, cx))
            .children(crate::backup_sheets::overlay(self, cx))
            .children(crate::projects::manager(self, cx))
            .children(crate::project_sheet::overlay(self, cx))
            // A message or a question comes from what is up already: over it, not behind.
            .children(if plainly_asked { crate::sheets::overlay(self, cx) } else { None })
            .children(crate::jump::overlay(self, cx))
            .children(crate::indicators::overlay(self, cx))
            .children(crate::motion::splash_overlay(self))
            .children(crate::pod_menu::overlay(self, cx))
            .children(crate::app_menu::overlay(self, cx))
            .children(crate::projects::menu(self, cx))
            // A menu opened in the menu bar's panel is drawn there.
            .children(
                self.menu
                    .as_ref()
                    .filter(|_| !self.menu_bar.menu_here && !self.settings.menu_here)
                    .map(|menu| crate::menu::overlay(menu, &palette, cx)),
            )
            .children(crate::frame::edges(&palette, true, window))
            .into_any_element();
        // Looked at once the frame is built, so whatever it set moving is seen.
        self.motion_frame(window, cx);
        tree
    }
}

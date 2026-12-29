//! The Workbench's left column, laid out the way an editor's explorer is: rows of fixed height
//! with the whole row as the target, one leading and one trailing column for every level, and
//! one flat list: every head and every row is its own item.
//!
//! Each repository has a colour, the one its Overview card carries: its head is a band of it, and
//! a line of it runs down the left of everything that belongs to it. A list opened inside has a
//! second line, in its own head's colour. What a head can do is on it all the time, in the same
//! place on every head; what a row can do takes the place of its marker under the pointer.
//!
//! Per repository, in order: the rows that never unfold (Commit Graph), then Changes, Files,
//! Past Sessions (folded), and last, because it changes on its own, what runs there, under
//! heads that say where.

use crate::app_icons::{app_mark, OpensIn};
use crate::controls::glow;
use crate::icons::icon;
use crate::menu::MenuItem;
use crate::pane_drag::{Dragged, PaneDraggable};
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::changes::{ChangeScope, ChangedFile, DiffSide, TreeRow};
use baboon_core::explorer::{FileTreeFold, SidebarFold};
use baboon_core::live::{LiveItem, Origin};
use baboon_core::models::Worktree;
use baboon_core::panes::{Page, Target};
use baboon_core::process::Provider;
use baboon_core::sessions::{Session, State};
use gpui::{div, prelude::*, px, AnyElement, Context, Div, FontWeight, Hsla, MouseButton, SharedString, Stateful};

/// The measures every row is laid out on, so the rows of every level line up in one leading
/// and one trailing column and nothing moves under the pointer.
pub mod metrics {
    pub const TWO_LINE_ROW: f32 = 44.0;
    pub const ONE_LINE_ROW: f32 = 24.0;
    pub const SECTION_HEAD: f32 = 30.0;
    pub const HEADER_BLOCK: f32 = 62.0;
    pub const INDENT: f32 = 12.0;
    pub const GLYPH: f32 = 18.0;
    pub const GLYPH_GAP: f32 = 6.0;
    pub const ACTION: f32 = 24.0;
    /// What lights up of an action under the pointer: less than the shortest row it is in.
    pub const GLOW: f32 = 20.0;
    pub const TRAILING_GAP: f32 = 5.0;
    pub const EDGE: f32 = 4.0;
    pub const CORNER: f32 = 8.0;
    pub const CHEVRON: f32 = 13.0;
    /// The room under the lines of a row shown whole: one that fits as it is stays its height.
    pub const GROWN_PAD: f32 = 1.0;
    /// A port's chip with the gap after it, "+3" for those that do not fit, and what a running
    /// row spends on everything else: its edges, its lines, its glyph and its markers.
    pub const PORT: f32 = 62.0;
    pub const MORE_PORTS: f32 = 22.0;
    pub const BESIDE_PORTS: f32 = 150.0;
    /// What more of its name a list's head keeps beside its ports.
    pub const HEAD_TITLE: f32 = 60.0;
    /// A hierarchy line, the room before the repository's own and before the list's inside it,
    /// and the room after either.
    pub const GUIDE: f32 = 2.0;
    pub const GUIDE_BEFORE: f32 = 10.0;
    pub const INNER_GUIDE_BEFORE: f32 = 8.0;
    pub const GUIDE_AFTER: f32 = 4.0;
}
use metrics as m;

/// What the sidebar remembers being folded or unfolded, by a key per head.
pub fn fold_key(kind: &str, path: &str) -> String {
    format!("{kind}:{path}")
}

/// One row of the list.
// Built and consumed within one render: boxing the session would only add an allocation per row.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    SectionHead(Worktree),
    Graph(Worktree),
    /// A pull request opened from the worktree's branch.
    Pull(baboon_core::github::PullRequest),
    /// A pod an agent in the worktree made for itself: a row to reach it.
    Spinoff {
        project: uuid::Uuid,
        slug: String,
        name: String,
    },
    ChangesHead {
        worktree: Worktree,
        files: u64,
        open: bool,
    },
    /// "Staged", "Changes", "On this branch": a group of the list, with how many it holds.
    ChangeGroup {
        worktree: String,
        side: DiffSide,
        title: &'static str,
        count: usize,
    },
    ChangeFolder {
        worktree: Worktree,
        path: String,
        name: String,
        level: usize,
        open: bool,
    },
    ChangeFile {
        worktree: Worktree,
        file: ChangedFile,
        side: DiffSide,
        level: usize,
        /// Under its folder in a tree; off, in a list with its folder beside its name.
        tree: bool,
    },
    ChangeNote(String),
    FilesHead {
        worktree: Worktree,
        open: bool,
    },
    /// A folder or a file of the tree, with what git says of it.
    FileRow {
        worktree: Worktree,
        row: crate::files::TreeRow,
        status: Option<baboon_core::changes::Status>,
        holds_changes: bool,
    },
    FileNote(String),
    /// The row a new file or folder is being named in.
    NewEntry {
        level: usize,
        directory: bool,
    },
    /// What the repository can run: only when a scan found a `package.json` with scripts.
    ScriptsHead {
        worktree: Worktree,
        count: usize,
        /// The one runner of every package; none when they disagree, and each package says.
        runner: Option<baboon_core::scripts::Runner>,
        open: bool,
    },
    /// A package of a worktree that holds several.
    ScriptPackage {
        package: baboon_core::scripts::Package,
        open: bool,
    },
    Script {
        package: baboon_core::scripts::Package,
        script: baboon_core::scripts::Script,
        indented: bool,
    },
    PastHead {
        worktree: Worktree,
        count: usize,
        open: bool,
    },
    PastSession(Worktree, Session),
    PastMore {
        worktree: Worktree,
        remaining: usize,
        showing_all: bool,
    },
    RunningHead {
        worktree: Worktree,
        hosted: bool,
        count: usize,
        open: bool,
    },
    Live(Worktree, LiveItem),
}

/// What a row is, said so that the same row says it again on the next pass however its
/// contents moved: the list keeps the heights of rows off screen by these, and only a row
/// whose key is new is measured.
pub fn item_key(item: &Item) -> String {
    match item {
        Item::SectionHead(worktree) => format!("head:{}", worktree.path),
        Item::Graph(worktree) => format!("graph:{}", worktree.path),
        Item::Pull(pull) => format!("pull:{}", pull.url),
        Item::Spinoff { project, slug, .. } => format!("spinoff:{project}:{slug}"),
        Item::ChangesHead { worktree, .. } => format!("changes:{}", worktree.path),
        Item::ChangeGroup { worktree, side, .. } => format!("group:{worktree}:{side:?}"),
        Item::ChangeFolder { worktree, path, .. } => format!("change-folder:{}:{path}", worktree.path),
        Item::ChangeFile { worktree, file, side, tree, .. } => format!("change:{}:{side:?}:{tree}:{}", worktree.path, file.path),
        Item::ChangeNote(note) => format!("change-note:{note}"),
        Item::FilesHead { worktree, .. } => format!("files:{}", worktree.path),
        Item::FileRow { row, .. } => format!("file:{}", row.entry.path),
        Item::FileNote(note) => format!("file-note:{note}"),
        Item::NewEntry { level, directory } => format!("new-entry:{level}:{directory}"),
        Item::ScriptsHead { worktree, .. } => format!("scripts:{}", worktree.path),
        Item::ScriptPackage { package, .. } => format!("package:{}", package.directory),
        Item::Script { package, script, .. } => format!("script:{}:{}", package.directory, script.name),
        Item::PastHead { worktree, .. } => format!("past:{}", worktree.path),
        Item::PastSession(worktree, session) => format!("past-session:{}:{}", worktree.path, session.id()),
        Item::PastMore { worktree, .. } => format!("past-more:{}", worktree.path),
        Item::RunningHead { worktree, hosted, .. } => format!("running:{}:{hosted}", worktree.path),
        Item::Live(worktree, item) => format!("live:{}:{}", worktree.path, item.id),
    }
}

/// One sidebar's list: only the rows on screen are built and laid out, the rest kept as the
/// heights they had, so a tree of a thousand files open costs a frame what the thirty on show
/// do. Each tab's sidebar has its own, so two columns on two pods scroll apart.
pub struct SidebarList {
    pub state: gpui::ListState,
    keys: Vec<String>,
    rows: std::rc::Rc<Rows>,
}

/// What the rows on screen are built from, made once a pass.
struct Rows {
    items: Vec<Item>,
    /// Which repository each row belongs to, by its place in the pod: what colours it.
    repositories: Vec<usize>,
    showing: Page,
    now: f64,
}

impl SidebarList {
    fn new() -> SidebarList {
        SidebarList {
            state: gpui::ListState::new(0, gpui::ListAlignment::Top, px(400.0)),
            keys: Vec::new(),
            rows: std::rc::Rc::new(Rows { items: Vec::new(), repositories: Vec::new(), showing: Page::Overview, now: 0.0 }),
        }
    }

    /// Where the row with this key is in the list, as last drawn.
    pub fn position(&self, key: &str) -> Option<usize> {
        self.keys.iter().position(|one| one == key)
    }

    /// Puts this pass's rows in place of the last pass's, telling the list only where they
    /// differ. The last of the list is the room under the rows.
    fn set(&mut self, items: Vec<Item>, showing: Page, now: f64) {
        let mut keys: Vec<String> = items.iter().map(item_key).collect();
        keys.push("end".into());
        if let Some((range, count)) = crate::conversation::splice(&self.keys, &keys) {
            self.state.splice(range, count);
        }
        self.keys = keys;
        let repositories = repositories(&items);
        self.rows = std::rc::Rc::new(Rows { items, repositories, showing, now });
    }
}

/// The repository each row stands under, by its place in the pod: every row after a head is that
/// head's until the next.
pub fn repositories(items: &[Item]) -> Vec<usize> {
    let mut heads = 0usize;
    items
        .iter()
        .map(|item| {
            heads += usize::from(matches!(item, Item::SectionHead(_)));
            heads.saturating_sub(1)
        })
        .collect()
}

/// The hierarchy lines down a row's left: none beside a repository's head, the repository's
/// beside what it holds, and a second, in the colour of the head it was opened from, beside the
/// rows of a list.
pub fn guides(palette: &Palette, repository: usize, item: &Item) -> Vec<Hsla> {
    let own = repository_tint(repository);
    let inner = match item {
        Item::SectionHead(_) => return Vec::new(),
        Item::ChangeGroup { .. } | Item::ChangeFolder { .. } | Item::ChangeFile { .. } | Item::ChangeNote(_) => palette.orange(),
        Item::FileRow { .. } | Item::FileNote(_) | Item::NewEntry { .. } => palette.blue(),
        Item::ScriptPackage { .. } | Item::Script { .. } => palette.green(),
        Item::PastSession(..) | Item::PastMore { .. } => palette.secondary(),
        _ => return vec![own],
    };
    vec![own, inner]
}

/// The colour that stands for a repository of the pod, by its place in it.
pub fn repository_tint(index: usize) -> Hsla {
    crate::theme::hex(baboon_core::overview::tint(index))
}

/// The whole list, in order, from the snapshot and what is folded.
pub fn items(shell: &Shell, worktrees: &[Worktree]) -> Vec<Item> {
    let snapshot = &shell.snapshot;
    let mut out = Vec::new();
    for worktree in worktrees {
        let path = &worktree.path;
        out.push(Item::SectionHead(worktree.clone()));
        if shell.folds.contains(&fold_key("collapsed", path)) {
            continue;
        }
        // A folder git does not own has none of git's rows.
        if worktree.is_repository {
            out.push(Item::Graph(worktree.clone()));
            // The pull requests opened from this worktree's branch, under the graph they grew
            // out of: a link at hand from any page of the pod. They never fold, so nothing
            // above an accordion moves when one opens.
            for pr in snapshot.pulls.get(path).into_iter().flatten() {
                out.push(Item::Pull(pr.clone()));
            }
            // A worktree an agent here made for itself is a pod of its own: a row to reach it.
            for (project, slug, name) in snapshot.spinoffs.get(path).into_iter().flatten() {
                out.push(Item::Spinoff { project: *project, slug: slug.clone(), name: name.clone() });
            }
            let open = shell.folds.contains(&fold_key("changes", path));
            out.push(Item::ChangesHead {
                worktree: worktree.clone(),
                files: snapshot.statuses.get(path).map_or(0, |status| status.changed_files),
                open,
            });
            if open {
                changes_rows(shell, worktree, &mut out);
            }
        }
        let open = shell.folds.contains(&fold_key("files", path));
        out.push(Item::FilesHead { worktree: worktree.clone(), open });
        if open {
            file_rows(shell, worktree, &mut out);
        }
        // The scripts the repository already has: folded by default, and no row at all in a
        // worktree with no package.json.
        let packages = shell.scripts.get(path).map(|found| found.as_slice()).unwrap_or(&[]);
        let scripts: usize = packages.iter().map(|package| package.scripts.len()).sum();
        let open = shell.folds.contains(&fold_key("scripts", path));
        if scripts > 0 {
            let first = packages[0].runner;
            let runner = packages.iter().all(|package| package.runner == first).then_some(first);
            out.push(Item::ScriptsHead { worktree: worktree.clone(), count: scripts, runner, open });
            if open {
                for package in packages {
                    // One package: the head is that package, and its scripts sit straight under it.
                    if packages.len() == 1 {
                        out.extend(package.scripts.iter().map(|script| Item::Script {
                            package: package.clone(),
                            script: script.clone(),
                            indented: false,
                        }));
                        continue;
                    }
                    let unfolded = shell.folds.contains(&fold_key("script-package", &package.directory));
                    out.push(Item::ScriptPackage { package: package.clone(), open: unfolded });
                    if unfolded {
                        out.extend(package.scripts.iter().map(|script| Item::Script {
                            package: package.clone(),
                            script: script.clone(),
                            indented: true,
                        }));
                    }
                }
            }
        } else if open {
            // Opened, read again, nothing left: said once rather than a dead head.
            out.push(Item::ScriptsHead { worktree: worktree.clone(), count: 0, runner: None, open: true });
            out.push(Item::ChangeNote("No package.json with scripts in this worktree".into()));
        }
        // Past sessions, folded by default; no sessions, no row.
        if let Some(past) = snapshot.past.get(path).filter(|past| !past.is_empty()) {
            let open = shell.folds.contains(&fold_key("history", path));
            out.push(Item::PastHead { worktree: worktree.clone(), count: past.len(), open });
            if open {
                let showing_all = shell.folds.contains(&fold_key("past-all", path));
                let shown = if showing_all { past.len() } else { past.len().min(5) };
                out.extend(past[..shown].iter().map(|session| Item::PastSession(worktree.clone(), session.clone())));
                if past.len() > 5 {
                    out.push(Item::PastMore { worktree: worktree.clone(), remaining: past.len() - 5, showing_all });
                }
            }
        }
        // What runs, last, under heads that say where; nothing at all when nothing runs.
        let running = snapshot.running.get(path).map(Vec::as_slice).unwrap_or(&[]);
        let hosted: Vec<&LiveItem> = running.iter().filter(|item| item.origin == Origin::Baboon).collect();
        let elsewhere: Vec<&LiveItem> = running.iter().filter(|item| item.origin == Origin::Elsewhere).collect();
        if !hosted.is_empty() {
            let open = !shell.folds.contains(&fold_key("hosted-closed", path));
            out.push(Item::RunningHead { worktree: worktree.clone(), hosted: true, count: hosted.len(), open });
            if open {
                out.extend(hosted.into_iter().map(|item| Item::Live(worktree.clone(), item.clone())));
            }
        }
        if !elsewhere.is_empty() {
            let open = shell.folds.contains(&fold_key("elsewhere", path));
            out.push(Item::RunningHead { worktree: worktree.clone(), hosted: false, count: elsewhere.len(), open });
            if open {
                out.extend(elsewhere.into_iter().map(|item| Item::Live(worktree.clone(), item.clone())));
            }
        }
    }
    out
}

/// The rows under an open Files head: the tree as far as it is open, coloured by what changed.
fn file_rows(shell: &Shell, worktree: &Worktree, out: &mut Vec<Item>) {
    let Some(rows) = crate::files::tree_rows(&shell.files, &worktree.path) else {
        out.push(Item::FileNote("Reading…".into()));
        return;
    };
    // The row being named stands first inside its folder.
    let draft = shell.files.new_entry.as_ref().filter(|draft| draft.worktree == worktree.path);
    let naming = |level: usize, out: &mut Vec<Item>| {
        let Some(draft) = draft else { return };
        out.push(Item::NewEntry { level, directory: draft.directory });
        if let Some(problem) = &draft.problem {
            out.push(Item::FileNote(problem.clone()));
        }
    };
    if draft.is_some_and(|draft| draft.parent == worktree.path) {
        naming(0, out);
    } else if rows.is_empty() {
        out.push(Item::FileNote("Empty folder".into()));
        return;
    }
    // The working tree's changes, when they have been read.
    let working = shell.changes.get(&worktree.path).and_then(|state| state.list.as_ref()).filter(|list| list.scope == ChangeScope::Working);
    let (statuses, folders) = working.map(|list| baboon_core::explorer::Explorer::file_statuses(&list.files)).unwrap_or_default();
    for row in rows {
        let (status, holds_changes) = (statuses.get(&row.relative).copied(), folders.contains(&row.relative));
        let inside = draft.filter(|draft| draft.parent == row.entry.path).map(|_| row.level + 1);
        out.push(Item::FileRow { worktree: worktree.clone(), row, status, holds_changes });
        if let Some(level) = inside {
            naming(level, out);
        }
    }
}

/// The rows under an open Changes head: what is staged, then what is not, each as a tree.
fn changes_rows(shell: &Shell, worktree: &Worktree, out: &mut Vec<Item>) {
    let Some(list) = shell.changes.get(&worktree.path).and_then(|state| state.list.as_ref()) else {
        out.push(Item::ChangeNote("Reading…".into()));
        return;
    };
    let collapsed = &shell.changes[&worktree.path].collapsed;
    let as_tree = shell.snapshot.prefs.changes_as_tree;
    if let Some(error) = &list.error {
        out.push(Item::ChangeNote(error.clone()));
        return;
    }
    if list.files.is_empty() {
        out.push(Item::ChangeNote(match list.scope {
            ChangeScope::Working => "No changes".into(),
            ChangeScope::Branch => "Nothing on this branch yet".into(),
        }));
        return;
    }
    let mut group = |title: &'static str, files: Vec<ChangedFile>, side: DiffSide| {
        if files.is_empty() {
            return;
        }
        out.push(Item::ChangeGroup { worktree: worktree.path.clone(), side: side.clone(), title, count: files.len() });
        if !as_tree {
            out.extend(files.into_iter().map(|file| Item::ChangeFile {
                worktree: worktree.clone(),
                file,
                side: side.clone(),
                level: 0,
                tree: false,
            }));
            return;
        }
        for row in baboon_core::changes::tree_rows(&files, collapsed) {
            out.push(match row {
                TreeRow::Folder { path, name, level } => {
                    let open = !collapsed.contains(&path);
                    Item::ChangeFolder { worktree: worktree.clone(), path, name, level, open }
                }
                TreeRow::File { file, level } => {
                    Item::ChangeFile { worktree: worktree.clone(), file, side: side.clone(), level, tree: true }
                }
            });
        }
    };
    match list.scope {
        ChangeScope::Working => {
            group("Staged", list.files.iter().filter(|file| file.staged).cloned().collect(), DiffSide::Staged);
            group("Changes", list.files.iter().filter(|file| file.unstaged).cloned().collect(), DiffSide::Unstaged);
        }
        ChangeScope::Branch => group("On this branch", list.files.clone(), DiffSide::Branch { base: list.base.clone() }),
    }
}

pub fn provider_tint(provider: Provider) -> Hsla {
    crate::theme::hex(u32::from_str_radix(provider.accent(), 16).unwrap_or(0x888888))
}

/// A provider's mark in its colour, still: the starburst, the knot, the chip, the heart.
pub fn provider_mark(provider: Provider, size: f32) -> Div {
    crate::brand::mark(provider, size, false, None, provider_tint(provider))
}

/// A provider's mark that moves while its agent works, as the CLI's own spinner does.
pub fn provider_mark_live(provider: Provider, size: f32, working: bool, motion: &crate::motion::Motion) -> Div {
    crate::brand::mark(provider, size, working, Some(motion), provider_tint(provider))
}

pub fn state_tint(palette: &Palette, state: State) -> Hsla {
    match state {
        State::Working => palette.green(),
        State::Waiting => palette.orange(),
        State::Ended => palette.tertiary(),
    }
}

/// The leading glyph of something running: the agent's mark with its state dot, else the
/// terminal, network or shell symbol.
pub fn live_glyph(palette: &Palette, motion: &crate::motion::Motion, item: &LiveItem, size: f32) -> AnyElement {
    if let Some(session) = &item.session {
        return div()
            .relative()
            .flex_none()
            .child(provider_mark_live(session.provider, size + 3.0, item.is_working(), motion))
            .child(
                div()
                    .absolute()
                    .right(pt(-2.0))
                    .bottom(pt(-1.0))
                    .size(pt(7.0))
                    .rounded_full()
                    .border_1()
                    .border_color(palette.surface)
                    .bg(state_tint(palette, session.state)),
            )
            .into_any_element();
    }
    let (glyph, tint) = if item.terminal.is_some() {
        ("terminal", palette.accent)
    } else if !item.servers.is_empty() {
        ("globe", palette.green())
    } else if item.process.as_ref().is_some_and(|process| process.is_shell()) {
        ("terminal", palette.secondary())
    } else {
        ("gear", palette.secondary())
    };
    icon(glyph).size(pt(size)).text_color(tint).into_any_element()
}

fn pill(value: impl ToString, tint: Hsla) -> AnyElement {
    crate::controls::count_pill(value, tint).into_any_element()
}

/// A marker the width of an action, so letters, dots, rings and buttons stand in one column.
fn slot(marker: impl IntoElement) -> AnyElement {
    div().flex().flex_none().items_center().justify_center().w(pt(m::ACTION)).h_full().child(marker).into_any_element()
}

/// Whether a row is a head that is open, or a row lit for what runs: a quiet fill, enough to
/// mark it and never enough to look selected.
#[derive(Clone, Copy, PartialEq)]
enum Fill {
    None,
    Open,
    Running,
}

/// The fill of a head that opens a list: there while the list is.
fn opened(open: bool) -> Fill {
    if open {
        Fill::Open
    } else {
        Fill::None
    }
}

impl Fill {
    fn colour(self, palette: &Palette) -> Hsla {
        match self {
            Fill::None => gpui::transparent_black(),
            Fill::Open => palette.primary(0.06),
            Fill::Running => palette.accent.opacity(0.055),
        }
    }
}

/// The group a row makes with its actions, which show while the pointer is on the row.
fn action_group(id: &SharedString) -> SharedString {
    SharedString::from(format!("{id}-actions"))
}

/// A row's frame: the edge inset, the indent, the chevron slot, the glyph column, the body, and
/// whatever it carries at its trailing edge.
#[allow(clippy::too_many_arguments)]
fn frame(
    palette: &Palette,
    id: SharedString,
    height: f32,
    indent: usize,
    chevron: Option<bool>,
    glyph: AnyElement,
    body: AnyElement,
    trailing: Option<AnyElement>,
    selected: bool,
) -> Stateful<Div> {
    // Each column is as tall as the row is at rest: in one grown under the pointer the glyph and
    // the markers stay where they were.
    let column = || div().flex().flex_none().items_center().h(pt(height));
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_start()
        .w_full()
        .min_w_0()
        .h(pt(height))
        .pl(pt(m::EDGE + indent as f32 * m::INDENT))
        .pr(pt(m::EDGE))
        .gap(pt(m::GLYPH_GAP))
        .rounded(pt(if height > m::ONE_LINE_ROW { m::CORNER } else { 5.0 }))
        .cursor_pointer()
        .when(selected, |this| this.bg(crate::controls::selection(palette)))
        .child(column().justify_center().w(pt(m::CHEVRON)).children(
            chevron.map(|open| icon(if open { "chevron-down" } else { "chevron-right" }).size(pt(9.0)).text_color(palette.secondary())),
        ))
        .child(column().justify_center().w(pt(m::GLYPH)).child(glyph))
        .child(div().flex().flex_1().min_w_0().min_h(pt(height)).items_center().child(body))
        .children(
            trailing.map(|trailing| column().justify_end().gap(pt(m::TRAILING_GAP)).ml(pt(m::TRAILING_GAP - m::GLYPH_GAP)).child(trailing)),
        )
}

/// Lets a row be taller than it is at rest, for what it shows whole under the pointer.
fn growing(row: Stateful<Div>, height: f32) -> Stateful<Div> {
    row.h_auto().min_h(pt(height))
}

/// A row on the list's own ground, lit under the pointer.
#[allow(clippy::too_many_arguments)]
fn row(
    palette: &Palette,
    id: SharedString,
    height: f32,
    indent: usize,
    chevron: Option<bool>,
    glyph: AnyElement,
    body: AnyElement,
    trailing: Option<AnyElement>,
    selected: bool,
) -> Stateful<Div> {
    filled(frame(palette, id, height, indent, chevron, glyph, body, trailing, selected), palette, Fill::None, selected)
}

/// A row's ground: its quiet fill, a shade up under the pointer. The one showing keeps its own.
fn filled(frame: Stateful<Div>, palette: &Palette, fill: Fill, selected: bool) -> Stateful<Div> {
    if selected {
        return frame;
    }
    let hovered = if fill == Fill::Open { palette.primary(0.1) } else { palette.primary(0.07) };
    frame.bg(fill.colour(palette)).hover(move |style| style.bg(hovered))
}

/// What is behind a row under the pointer, as one solid colour: the ground its actions are drawn
/// on, so a long name ends at them and no patch shows round them.
fn ground(palette: &Palette, selected: bool, open: bool) -> Hsla {
    let window = palette.background.first().copied().unwrap_or(palette.surface);
    let over = if selected { crate::controls::selection(palette) } else { palette.primary(if open { 0.1 } else { 0.07 }) };
    window.blend(palette.surface.opacity(0.6)).blend(over)
}

/// A hover action: a 14-point glyph on a target the full height of its row and `ACTION` wide,
/// lit in the middle with room above and below. The act is told whether ⌥ was held.
fn row_action(
    palette: &Palette,
    id: String,
    glyph: &'static str,
    help: impl Into<SharedString>,
    enabled: bool,
    act: impl Fn(bool) -> Act + 'static,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let id = SharedString::from(id);
    div()
        .id(id.clone())
        .group(id.clone())
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(pt(m::ACTION))
        .h_full()
        .when(enabled, |this| this.child(glow(palette, id, m::GLOW)))
        .child(icon(glyph).size(pt(14.0)).text_color(if enabled { palette.secondary() } else { palette.tertiary().opacity(0.6) }))
        .tip(palette, help)
        // A hand that slips a little on the button is not dragging the row under it.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
            // The row under the action keeps its own click.
            cx.stop_propagation();
            if enabled {
                this.run(act(event.modifiers().alt), window, cx)
            }
        }))
        .into_any_element()
}

/// Puts a row's marker at its trailing edge, and its actions beside the marker while the pointer
/// is on the row. They lie over the end of a long name; the marker stays, and nothing moves.
fn with_actions(
    row: Stateful<Div>,
    id: &SharedString,
    ground: Hsla,
    actions: Vec<AnyElement>,
    trailing: Option<AnyElement>,
) -> Stateful<Div> {
    let marker = div().relative().flex().flex_none().items_center().h_full().ml(pt(m::TRAILING_GAP - m::GLYPH_GAP)).children(trailing);
    if actions.is_empty() {
        return row.child(marker);
    }
    let group = action_group(id);
    row.group(group.clone()).child(
        marker.child(
            div()
                .absolute()
                .top_0()
                .right(gpui::relative(1.0))
                .h_full()
                .flex()
                .items_center()
                .rounded(pt(5.0))
                .bg(ground)
                .opacity(0.0)
                .group_hover(group, |style| style.opacity(1.0))
                .children(actions),
        ),
    )
}

/// A button of the sidebar's head, beside Overview: a target as tall as the row it stands next to.
fn head_button(
    palette: &Palette,
    id: &'static str,
    glyph: &'static str,
    help: &'static str,
    act: Act,
    cx: &mut Context<Shell>,
) -> AnyElement {
    div()
        .id(id)
        .group(id)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(pt(m::TWO_LINE_ROW))
        .cursor_pointer()
        .child(glow(palette, id.into(), 28.0))
        .child(icon(glyph).size(pt(14.0)).text_color(palette.secondary()))
        .tip(palette, help)
        .on_click(cx.listener(move |this, _, window, cx| this.run(act.clone(), window, cx)))
        .into_any_element()
}

impl Shell {
    pub(crate) fn sidebar_paths(&self) -> Vec<String> {
        let Some(target) = &self.selection.workbench else { return Vec::new() };
        super::worktrees(&self.snapshot, target).into_iter().map(|worktree| worktree.path).collect()
    }

    /// How far the sidebar showing is unfolded: every repository folded, every list under them
    /// folded, or something open.
    pub fn sidebar_fold(&self) -> SidebarFold {
        let paths = self.sidebar_paths();
        if paths.is_empty() {
            return SidebarFold::Expanded;
        }
        let folded = paths.iter().all(|path| self.folds.contains(&fold_key("collapsed", path)));
        let open = paths.iter().any(|path| OPEN_LISTS.iter().any(|kind| self.folds.contains(&fold_key(kind, path))));
        SidebarFold::of(folded, open)
    }

    /// Unfolds everything, or folds the lists and keeps every repository open, or folds every
    /// repository. A list opened here is read, as one opened by its own head is.
    pub fn set_sidebar_fold(&mut self, fold: SidebarFold, cx: &mut Context<Self>) {
        for path in self.sidebar_paths() {
            match fold {
                SidebarFold::Expanded => {
                    self.folds.remove(&fold_key("collapsed", &path));
                    self.folds.remove(&fold_key("hosted-closed", &path));
                    let fresh: Vec<&str> = OPEN_LISTS.iter().copied().filter(|kind| self.folds.insert(fold_key(kind, &path))).collect();
                    if fresh.contains(&"files") {
                        self.read_tree(&path, cx);
                    }
                    if fresh.contains(&"changes") || (fresh.contains(&"files") && !self.changes.contains_key(&path)) {
                        self.load_changes(&path, cx);
                    }
                    if let Some(state) = self.changes.get_mut(&path) {
                        state.collapsed.clear();
                    }
                }
                SidebarFold::TreesFolded => {
                    self.folds.remove(&fold_key("collapsed", &path));
                    for kind in OPEN_LISTS.iter().chain(&["past-all"]) {
                        self.folds.remove(&fold_key(kind, &path));
                    }
                    self.folds.insert(fold_key("hosted-closed", &path));
                }
                SidebarFold::Collapsed => {
                    self.folds.insert(fold_key("collapsed", &path));
                }
            }
        }
        cx.notify();
    }

    /// The next of a file tree's three folds: shut, its top-level folders, every folder git
    /// does not ignore. The folders are listed off the window's thread, in one walk, and an
    /// answer a later click has overtaken is dropped.
    pub fn cycle_tree_fold(&mut self, worktree: &str, cx: &mut Context<Self>) {
        let fold = FileTreeFold::of(&self.files.expanded, worktree).next();
        let prefix = format!("{worktree}/");
        self.files.expanded.retain(|folder| !folder.starts_with(&prefix));
        let generation = self.files.generations.entry(format!("fold:{worktree}")).or_default();
        *generation += 1;
        let generation = *generation;
        cx.notify();
        if fold == FileTreeFold::Collapsed {
            return;
        }
        let (at, ignored) = (worktree.to_string(), self.files.ignored.get(worktree).cloned().unwrap_or_default());
        cx.spawn(async move |this, cx| {
            let root = at.clone();
            let (folders, listings) = cx
                .background_executor()
                .spawn(async move { fold.walk(&root, &ignored, baboon_core::explorer::Explorer::FILE_TREE_OPEN_LIMIT) })
                .await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                if shell.files.generations.get(&format!("fold:{at}")) != Some(&generation) {
                    return;
                }
                shell.files.expanded.extend(folders);
                for (directory, entries) in listings {
                    if shell.files.listings.get(&directory).is_none_or(|old| **old != entries) {
                        shell.files.listings.insert(directory, std::sync::Arc::new(entries));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// The lists under a repository that stay shut until opened.
const OPEN_LISTS: [&str; 4] = ["changes", "files", "history", "elsewhere"];

fn one_line(palette: &Palette, title: impl Into<SharedString>, selected: bool) -> AnyElement {
    div()
        .truncate()
        .text_color(palette.text())
        .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
        .child(title.into())
        .into_any_element()
}

/// The two lines of a session or of something running: its name, then the ports it serves on and
/// what it is doing. At rest each is one line, cut where the room ends, with the ports that fit
/// and how many more there are; `whole` is the row under the pointer, which shows all of it.
fn running_lines(
    palette: &Palette,
    title: String,
    detail: String,
    selected: bool,
    whole: bool,
    ports: Vec<AnyElement>,
    room: usize,
) -> AnyElement {
    let more = if whole { 0 } else { ports.len().saturating_sub(room) };
    let shown = ports.len() - more;
    let chips = ports.into_iter().take(shown);
    let line = |this: Div| if whole { this } else { this.truncate() };
    div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .gap(pt(1.0))
        // The first line stays where it was when the lines under it need more room.
        .when(whole, |this| this.pt(pt(1.0)).pb(pt(m::GROWN_PAD)))
        .child(line(div().w_full().min_w_0()).font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL }).child(title))
        .child(
            div()
                .flex()
                .items_center()
                .w_full()
                .min_w_0()
                .gap(pt(4.0))
                .when(whole, |this| this.flex_wrap())
                .children(chips)
                .children((more > 0).then(|| more_ports(palette, more)))
                // What was asked can be a page long; the tooltip and the session itself have it all.
                .child(
                    line(div().min_w_0().when(whole, |this| this.line_clamp(2).text_ellipsis()))
                        .text_size(pt(12.0))
                        .text_color(palette.secondary())
                        .child(detail),
                ),
        )
        .into_any_element()
}

/// "+3": how many ports there was no room for.
pub fn more_ports(palette: &Palette, more: usize) -> Div {
    div().flex_none().text_size(pt(11.0)).font_weight(FontWeight::SEMIBOLD).text_color(palette.green()).child(format!("+{more}"))
}

/// How many ports a running row has room for at rest in a sidebar this wide: always one.
pub fn ports_at_rest(width: f32, ports: usize) -> usize {
    let room = width - m::BESIDE_PORTS;
    if room >= ports as f32 * m::PORT {
        return ports;
    }
    (((room - m::MORE_PORTS) / m::PORT).floor().max(1.0) as usize).min(ports)
}

fn two_lines(palette: &Palette, title: String, detail: String, selected: bool) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(pt(1.0))
        .child(div().truncate().font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL }).child(title))
        .child(div().truncate().text_size(pt(12.0)).text_color(palette.secondary()).child(detail))
        .into_any_element()
}

pub fn sidebar(shell: &Shell, target: &Target, worktrees: &[Worktree], width: f32, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let layout = shell.selection.layout_for(Some(target));
    let showing = layout.focused_page();
    let now = shell.snapshot.minute as f64 * 60.0;
    let fold = shell.sidebar_fold();

    let overview = row(
        palette,
        "sidebar-overview".into(),
        m::TWO_LINE_ROW,
        0,
        None,
        icon("grid").size(pt(15.0)).text_color(palette.accent).into_any_element(),
        one_line(palette, "Overview", showing == Page::Overview),
        None,
        showing == Page::Overview,
    )
    .on_click(cx.listener(|this, _, window, cx| this.run(Act::Open { page: Page::Overview, beside: false }, window, cx)));

    let items = items(shell, worktrees);
    // A file just revealed: once its row is among the rows, the list goes to it, once.
    let wanted = shell.sidebar_reveal.borrow().clone();
    let revealed =
        wanted.and_then(|wanted| items.iter().position(|item| matches!(item, Item::FileRow { row, .. } if row.entry.path == wanted)));
    let state = {
        let mut lists = shell.sidebar_lists.borrow_mut();
        if lists.len() > 32 && !lists.contains_key(target) {
            lists.clear();
        }
        let sidebar = lists.entry(target.clone()).or_insert_with(SidebarList::new);
        sidebar.set(items, showing.clone(), now);
        sidebar.state.clone()
    };
    if let Some(index) = revealed {
        // A row already drawn inside the list stays where it is; any other is brought to a
        // few rows under the top. By index: rows just added have no height yet to scroll by.
        let viewport = state.viewport_bounds();
        let shown = state.bounds_for_item(index).is_some_and(|row| row.top() >= viewport.top() && row.bottom() <= viewport.bottom());
        if !shown {
            state.scroll_to(gpui::ListOffset { item_ix: index.saturating_sub(3), offset_in_item: px(0.0) });
        }
        shell.sidebar_reveal.borrow_mut().take();
    }
    let key = target.clone();
    let rows = gpui::list(
        state,
        cx.processor(move |shell: &mut Shell, index: usize, _window, cx| {
            let rows = shell.sidebar_lists.borrow().get(&key).map(|list| list.rows.clone());
            let Some(rows) = rows else { return div().into_any_element() };
            match rows.items.get(index) {
                Some(item) => {
                    let repository = rows.repositories.get(index).copied().unwrap_or(0);
                    let lines = guides(&shell.palette, repository, item);
                    let row = item_row(shell, &rows.showing, item.clone(), index, repository, rows.now, width, cx);
                    // Each row draws its own stretch of the lines, its whole height, so the
                    // stretches of consecutive rows join.
                    div()
                        .flex()
                        .w_full()
                        .px(pt(8.0))
                        .children(lines.into_iter().enumerate().map(|(depth, tint)| {
                            div()
                                .flex_none()
                                .w(pt(m::GUIDE))
                                .ml(pt(if depth == 0 { m::GUIDE_BEFORE } else { m::INNER_GUIDE_BEFORE }))
                                .mr(pt(m::GUIDE_AFTER))
                                .bg(tint.opacity(tint.a * 0.45))
                        }))
                        .child(div().flex_1().min_w_0().pb(px(1.0)).child(row))
                        .into_any_element()
                }
                None => div().h(pt(30.0)).into_any_element(),
            }
        }),
    )
    .size_full();
    let mut list = div().id("sidebar-rows").flex().flex_col().flex_1().min_h_0().child(rows);
    if worktrees.is_empty() {
        list = list.child(
            div()
                .p(pt(12.0))
                .text_size(pt(12.0))
                .text_color(palette.secondary())
                .child("Nothing here yet: this pod's worktrees were not found on disk."),
        );
    }

    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(pt(width))
        .h_full()
        .bg(palette.surface.opacity(0.6))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(6.0))
                .h(pt(m::HEADER_BLOCK))
                .px(pt(8.0))
                .child(div().flex_1().min_w_0().child(overview))
                .child(head_button(
                    palette,
                    "sidebar-refresh",
                    "refresh",
                    "Re-read everything here: changes, files, history, what runs, pull requests",
                    Act::Refresh,
                    cx,
                ))
                .child(head_button(palette, "sidebar-fold", fold.action_glyph(), fold.action_title(), Act::CycleSidebarFold, cx)),
        )
        .child(crate::controls::divider(palette))
        .child(list)
        // The commit box under the list of changed files, as in an editor's source-control
        // view: only while it is plain which repository a commit would land in.
        .children(crate::changes::commit_footer_path(shell, target, worktrees).and_then(|path| {
            let repo = worktrees.iter().find(|worktree| worktree.path == path).map_or_else(
                || std::path::Path::new(&path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
                |worktree| worktree.repo_name.clone(),
            );
            crate::changes::commit_footer(shell, &path, &repo, cx)
        }))
}

/// How a repository stands, in a few glyphs: what is uncommitted, what is not pushed or pulled,
/// or a tick when there is none of it.
fn standing(palette: &Palette, status: &baboon_core::models::WorktreeStatus) -> Div {
    let mut line = div().flex().flex_none().items_center().gap(pt(5.0)).text_size(pt(12.0)).text_color(palette.secondary());
    if status.changed_files > 0 {
        line = line
            .child(icon("pencil").size(pt(13.0)).text_color(palette.orange()))
            .child(div().text_color(palette.orange()).child(status.changed_files.to_string()));
    }
    if status.ahead > 0 {
        line = line.child(format!("↑{}", status.ahead));
    }
    if status.behind > 0 {
        line = line.child(format!("↓{}", status.behind));
    }
    if status.changed_files == 0 && status.ahead == 0 && status.behind == 0 && status.commits_on_branch == 0 {
        line = line.child(icon("check-circle").size(pt(13.0)).text_color(palette.green().opacity(0.8)));
    }
    line
}

type Click = Box<dyn Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App)>;

fn toggle(key: String, cx: &mut Context<Shell>) -> Click {
    Box::new(cx.listener(move |this, _, window, cx| this.run(Act::ToggleFoldKey(key.clone()), window, cx)))
}

fn open(page: Page, cx: &mut Context<Shell>) -> Click {
    Box::new(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
        // ⌥-click opens to the side, as in an editor.
        let beside = event.modifiers().alt;
        this.run(Act::Open { page: page.clone(), beside }, window, cx)
    }))
}

#[allow(clippy::too_many_arguments)]
fn item_row(
    shell: &Shell,
    showing: &Page,
    item: Item,
    index: usize,
    repository: usize,
    now: f64,
    width: f32,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let palette = &shell.palette;
    let id = SharedString::from(format!("sidebar-row-{index}"));
    let row_key = item_key(&item);
    let whole = shell.sidebar_whole.as_deref() == Some(row_key.as_str());
    match item {
        Item::SectionHead(worktree) => {
            let path = worktree.path.clone();
            let open = !shell.folds.contains(&fold_key("collapsed", &path));
            let tint = repository_tint(repository);
            // The ways in, as marks the height of the row: a new session of each agent the
            // settings enable, a shell here, Cursor here, then re-read and the menu. All of them
            // are there all the time, so they stand in the same columns on every head and none
            // arrives under the pointer. With many agents each gives a little for the name.
            let wide = if shell.snapshot.providers.len() > 2 { 20.0 } else { m::ACTION };
            let mark = |id: String, glyph: AnyElement, help: String, act: Act, cx: &mut Context<Shell>| {
                let id = SharedString::from(id);
                div()
                    .id(id.clone())
                    .group(id.clone())
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .w(pt(wide))
                    .h_full()
                    .child(glow(palette, id, m::GLOW))
                    .child(glyph)
                    .tip(palette, help)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.run(act.clone(), window, cx)
                    }))
            };
            let mut marks = div().flex().flex_none().items_center().h_full();
            for provider in shell.snapshot.providers.iter().copied() {
                marks = marks.child(mark(
                    format!("sidebar-start-{index}-{}", provider.raw()),
                    provider_mark(provider, 14.0).into_any_element(),
                    format!("New {} session in {}", provider.title(), worktree.repo_name),
                    Act::StartAgent { path: path.clone(), provider },
                    cx,
                ));
            }
            marks = marks.child(mark(
                format!("sidebar-shell-{index}"),
                icon("terminal").size(pt(14.0)).text_color(palette.secondary()).into_any_element(),
                format!("New terminal in {}\nInside Baboon.sh", worktree.repo_name),
                Act::NewTerminal { path: path.clone() },
                cx,
            ));
            let in_cursor = shell.snapshot.windows.get(&path).is_some_and(|state| state.open > 0);
            marks = marks.child(mark(
                format!("sidebar-cursor-{index}"),
                app_mark(shell, OpensIn::Cursor, 16.0, None),
                if in_cursor {
                    format!("Bring the Cursor window for {} to the front", worktree.repo_name)
                } else {
                    format!("Open {} in Cursor", worktree.repo_name)
                },
                Act::OpenInCursor(vec![path.clone()]),
                cx,
            ));
            marks = marks.child(mark(
                format!("sidebar-reread-{index}"),
                icon("refresh").size(pt(13.0)).text_color(palette.secondary()).into_any_element(),
                format!("Re-read {}: changes, files, history, what runs", worktree.repo_name),
                Act::RefreshWorktree(path.clone()),
                cx,
            ));
            let add = mark(
                format!("sidebar-add-{index}"),
                icon("plus").size(pt(14.0)).text_color(palette.text()).into_any_element(),
                format!(
                    "Start something in {}: an agent session or a terminal inside Baboon.sh, Cursor, a terminal window",
                    worktree.repo_name
                ),
                Act::WorktreeMenu(path.clone()),
                cx,
            )
            .w(pt(m::ACTION));
            // Folded, the head is all there is of the repository, so it says how it stands;
            // open, the rows under it say so and the name gets the room.
            let status = shell.snapshot.statuses.get(&path).filter(|_| !open);
            let live = shell.snapshot.live_summary(std::iter::once(path.as_str())).summary().filter(|_| !open);
            let body = div()
                .flex()
                .items_center()
                .w_full()
                .h_full()
                .min_w_0()
                .gap(pt(6.0))
                .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(worktree.repo_name.clone()))
                .when(worktree.is_main, |this| {
                    this.child(div().flex_none().text_size(pt(12.0)).text_color(palette.secondary()).child("main"))
                })
                .children(status.map(|status| standing(palette, status)))
                .children(live.map(|live| div().min_w_0().truncate().text_size(pt(12.0)).text_color(palette.accent).child(live)))
                .into_any_element();
            let menu_path = path.clone();
            let glyph = match (worktree.is_main, worktree.is_repository) {
                (true, _) => "home",
                (_, true) => "box",
                _ => "folder",
            };
            frame(
                palette,
                id,
                m::SECTION_HEAD,
                0,
                Some(open),
                icon(glyph).size(pt(13.0)).text_color(tint).into_any_element(),
                body,
                Some(marks.child(add).into_any_element()),
                false,
            )
            // A band of the repository's colour with a bar of it at the leading edge.
            .relative()
            .bg(tint.opacity(0.14))
            .hover(move |style| style.bg(tint.opacity(0.2)))
            .child(div().absolute().left_0().top(pt(6.0)).bottom(pt(6.0)).w(pt(3.0)).rounded(pt(1.5)).bg(tint))
            .mt(pt(6.0))
            .mb(pt(2.0))
            // The same list the "+" opens, so a right-click on the head reaches the Finder
            // without knowing which button carries the menu.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.run(Act::WorktreeMenu(menu_path.clone()), window, cx)
                }),
            )
            .on_click(toggle(fold_key("collapsed", &path), cx))
            .into_any_element()
        }
        Item::Graph(worktree) => {
            let page = Page::graph(&worktree.path);
            let selected = *showing == page;
            // The commits this branch has and its base does not: the work it is for.
            let ahead = shell.snapshot.statuses.get(&worktree.path).map(|status| status.commits_on_branch).filter(|count| *count > 0);
            row(
                palette,
                id,
                m::ONE_LINE_ROW,
                0,
                None,
                icon("graph").size(pt(13.0)).text_color(palette.purple()).into_any_element(),
                one_line(palette, "Commit Graph", selected),
                ahead.map(|count| pill(format!("+{count}"), palette.purple())),
                selected,
            )
            .pane_draggable(palette, Dragged::page(page.clone(), "Commit Graph"))
            .on_click(open(page, cx))
            .into_any_element()
        }
        Item::Pull(pr) => {
            let tint = crate::badges::pull_tint(palette, &pr);
            let body = div()
                .flex()
                .flex_col()
                .items_start()
                .w_full()
                .min_w_0()
                .gap(pt(3.0))
                .child(crate::badges::pull_pill(palette, &pr))
                .child(div().w_full().truncate().text_size(pt(11.5)).text_color(palette.secondary()).child(pr.title.clone()))
                .into_any_element();
            let (url, link) = (pr.url.clone(), pr.url.clone());
            let copy_id = SharedString::from(format!("sidebar-pull-link-{index}"));
            let copy = div()
                .id(copy_id.clone())
                .group(copy_id.clone())
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .size_full()
                .child(glow(palette, copy_id, m::GLOW))
                .child(icon("link").size(pt(13.0)).text_color(palette.secondary()))
                .tip(palette, "Copy the pull request's link")
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.run(Act::CopyText(link.clone()), window, cx)
                }))
                .into_any_element();
            row(
                palette,
                id,
                m::TWO_LINE_ROW,
                0,
                None,
                icon(crate::badges::pull_glyph(&pr)).size(pt(13.0)).text_color(tint).into_any_element(),
                body,
                Some(slot(copy)),
                false,
            )
            .tip(palette, format!("#{} {}\n{}\nClick to open on GitHub", pr.number, pr.title, pr.summary()))
            .on_click(cx.listener(move |this, _, window, cx| this.run(Act::OpenUrl(url.clone()), window, cx)))
            .into_any_element()
        }
        Item::Spinoff { project, slug, name } => {
            let pod = shell.pod(project, &slug).cloned();
            let paths: Vec<String> = pod.as_ref().map(|pod| pod.member_paths()).unwrap_or_default();
            let (go, title) = (slug.clone(), name.clone());
            row(
                palette,
                id,
                m::TWO_LINE_ROW,
                0,
                None,
                icon("arrow-down").size(pt(13.0)).text_color(palette.accent).into_any_element(),
                two_lines(palette, name.clone(), "Worktree an agent here made · open it".into(), false),
                None,
                false,
            )
            .tip(palette, format!("A session in this worktree ran `git worktree add` and made {name}; click to open that pod"))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    let reveal = if paths.len() == 1 {
                        "Reveal in Finder".to_string()
                    } else {
                        format!("Reveal {} Worktrees in Finder", paths.len())
                    };
                    let mut items = vec![
                        MenuItem::action(format!("Open {title}"), Act::OpenPod { project, slug: slug.clone() }),
                        MenuItem::action("Open in Cursor", Act::OpenInCursor(paths.clone())),
                        MenuItem::Separator,
                    ];
                    if let Some(first) = paths.first() {
                        items.push(MenuItem::action(reveal, Act::RevealInFinder(first.clone())));
                    }
                    items.push(MenuItem::action("Copy Path", Act::CopyText(paths.join("\n"))));
                    this.open_menu(window.mouse_position(), items, cx);
                    cx.stop_propagation();
                }),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.run(Act::OpenPod { project, slug: go.clone() }, window, cx)))
            .into_any_element()
        }
        Item::ChangesHead { worktree, files, open } => {
            let page = Page::changes(&worktree.path);
            let selected = *showing == page;
            // What is staged and what is not, each in its colour, once the list has been read;
            // until then the count there is.
            let list = shell.changes.get(&worktree.path).and_then(|state| state.list.as_ref());
            let working = list.filter(|list| list.scope == ChangeScope::Working && list.error.is_none());
            let trailing = (files > 0).then(|| {
                let (staged, unstaged) = working.map_or((0, 0), |list| {
                    (list.files.iter().filter(|file| file.staged).count(), list.files.iter().filter(|file| file.unstaged).count())
                });
                let counts = div().flex().items_center().gap(pt(4.0));
                if staged + unstaged == 0 {
                    counts.child(pill(files, palette.orange()))
                } else {
                    counts
                        .children((staged > 0).then(|| pill(staged, palette.green())))
                        .children((unstaged > 0).then(|| pill(unstaged, palette.orange())))
                }
                .into_any_element()
            });
            let path = worktree.path.clone();
            // View as a list or as a tree, the editor's toggle; here while the list shows.
            let as_tree = shell.snapshot.prefs.changes_as_tree;
            let actions = match open {
                true => vec![row_action(
                    palette,
                    format!("{id}-view"),
                    if as_tree { "list-bullet" } else { "list-indent" },
                    if as_tree {
                        "View as a list: every file with its folder beside it"
                    } else {
                        "View as a tree: files under their folders"
                    },
                    true,
                    move |_| Act::SetChangesAsTree(!as_tree),
                    cx,
                )],
                false => Vec::new(),
            };
            let built = frame(
                palette,
                id.clone(),
                m::ONE_LINE_ROW,
                0,
                Some(open),
                icon("diff").size(pt(13.0)).text_color(palette.orange()).into_any_element(),
                one_line(palette, "Changes", selected),
                None,
                selected,
            );
            with_actions(filled(built, palette, opened(open), selected), &id, ground(palette, selected, open), actions, trailing)
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::ToggleChanges { path: path.clone() }, window, cx)))
                .into_any_element()
        }
        Item::ChangeGroup { worktree, side, title, count: files } => {
            let (glyph, tint) = match side {
                DiffSide::Staged => ("inbox", palette.green()),
                DiffSide::Unstaged => ("pencil", palette.orange()),
                _ => ("branch", palette.purple()),
            };
            let actions = match side {
                DiffSide::Staged => {
                    vec![row_action(
                        palette,
                        format!("{id}-all"),
                        "minus",
                        "Unstage all",
                        true,
                        move |_| Act::UnstageAll { path: worktree.clone() },
                        cx,
                    )]
                }
                DiffSide::Unstaged => {
                    vec![row_action(
                        palette,
                        format!("{id}-all"),
                        "plus",
                        "Stage all",
                        true,
                        move |_| Act::StageAll { path: worktree.clone() },
                        cx,
                    )]
                }
                _ => Vec::new(),
            };
            let built = row(
                palette,
                id.clone(),
                m::ONE_LINE_ROW,
                0,
                None,
                icon(glyph).size(pt(12.0)).text_color(tint).into_any_element(),
                one_line(palette, title, false),
                None,
                false,
            );
            with_actions(built, &id, ground(palette, false, false), actions, Some(pill(files, tint))).cursor_default().into_any_element()
        }
        Item::ChangeNote(text) => row(
            palette,
            id,
            m::ONE_LINE_ROW,
            0,
            None,
            div().into_any_element(),
            div().truncate().text_size(pt(12.0)).text_color(palette.tertiary()).child(text).into_any_element(),
            None,
            false,
        )
        .cursor_default()
        .into_any_element(),
        Item::ChangeFolder { worktree, path, name, level, open } => {
            let at = worktree.path.clone();
            row(
                palette,
                id,
                m::ONE_LINE_ROW,
                level,
                Some(open),
                crate::files::entry_icon(shell, &name, true, open, 12.0, false),
                div().truncate().text_color(palette.secondary()).child(name).into_any_element(),
                None,
                false,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.run(Act::ToggleChangeFolder { path: at.clone(), folder: path.clone() }, window, cx)
            }))
            .into_any_element()
        }
        Item::ChangeFile { worktree, file, side, level, tree } => {
            let at = worktree.path.clone();
            let picked = *showing == Page::changes(&at)
                && shell
                    .changes
                    .get(&at)
                    .and_then(|state| state.selected.as_ref())
                    .is_some_and(|(one, shown)| one.path == file.path && *shown == side);
            let tint = crate::changes::status_tint(palette, file.status);
            // The status letter sits where another row's button would: one trailing column.
            let letter =
                div().text_size(pt(12.5)).font_weight(FontWeight::BOLD).text_color(tint).child(file.status.letter()).into_any_element();
            let deleted = file.status == baboon_core::changes::Status::Deleted;
            let name = div()
                .truncate()
                .text_color(if deleted { palette.secondary() } else { palette.text() })
                .when(deleted, |this| this.line_through())
                .font_weight(if picked { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                .child(file.file_name().to_string());
            // In a list, the folder stands beside the name, as an editor shows it.
            let name = match (tree, file.directory()) {
                (false, directory) if !directory.is_empty() => div()
                    .flex()
                    .items_center()
                    .w_full()
                    .min_w_0()
                    .gap(pt(6.0))
                    .child(name.flex_none().max_w(gpui::relative(0.7)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(pt(11.5))
                            .text_color(palette.secondary())
                            .child(directory.to_string()),
                    )
                    .into_any_element(),
                _ => name.into_any_element(),
            };
            // Under the pointer what can be done here stands beside the status letter.
            let whole = format!("{at}/{}", file.path);
            let mut actions = Vec::new();
            match side {
                DiffSide::Unstaged => {
                    let (to, asked) = (at.clone(), file.clone());
                    actions.push(row_action(
                        palette,
                        format!("{id}-discard"),
                        "undo",
                        if file.status == baboon_core::changes::Status::Untracked {
                            "Delete this untracked file…"
                        } else {
                            "Discard the changes to this file…"
                        },
                        true,
                        move |_| Act::AskDiscard { path: to.clone(), file: asked.clone() },
                        cx,
                    ));
                    let (to, one) = (at.clone(), file.path.clone());
                    actions.push(row_action(
                        palette,
                        format!("{id}-stage"),
                        "plus",
                        "Stage this file",
                        true,
                        move |_| Act::Stage { path: to.clone(), files: vec![one.clone()] },
                        cx,
                    ));
                }
                DiffSide::Staged => {
                    let (to, one) = (at.clone(), file.path.clone());
                    actions.push(row_action(
                        palette,
                        format!("{id}-unstage"),
                        "minus",
                        "Unstage this file",
                        true,
                        move |_| Act::Unstage { path: to.clone(), files: vec![one.clone()] },
                        cx,
                    ));
                }
                _ => {}
            }
            actions.push(row_action(
                palette,
                format!("{id}-open"),
                "file-text",
                "Open the whole file as it is now (⌥-click: beside the pane showing)",
                !deleted,
                move |beside| Act::OpenFile { path: whole.clone(), beside, keep: true },
                cx,
            ));
            let (click_at, click_file, click_side) = (at.clone(), file.clone(), side.clone());
            let (menu_at, menu_file, menu_side) = (at.clone(), file.clone(), side.clone());
            let built = row(
                palette,
                id.clone(),
                m::ONE_LINE_ROW,
                level,
                None,
                crate::files::entry_icon(shell, file.path.rsplit('/').next().unwrap_or(&file.path), false, false, 12.0, false),
                name,
                None,
                picked,
            );
            with_actions(built, &id, ground(palette, picked, false), actions, Some(slot(letter)))
                .pane_draggable(palette, Dragged::change(&at, file.clone(), side.clone()))
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    let beside = event.modifiers().alt;
                    this.run(
                        Act::SelectChange { path: click_at.clone(), file: click_file.clone(), side: click_side.clone(), beside },
                        window,
                        cx,
                    )
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, window, cx| {
                        let select = |beside: bool| Act::SelectChange {
                            path: menu_at.clone(),
                            file: menu_file.clone(),
                            side: menu_side.clone(),
                            beside,
                        };
                        let mut items = vec![
                            MenuItem::action("Open Changes", select(false)),
                            MenuItem::action("Open Changes to the Side", select(true)),
                            MenuItem::action(
                                "Open File",
                                Act::RevealFile { path: format!("{}/{}", menu_at, menu_file.path), beside: false },
                            ),
                        ];
                        match menu_side {
                            DiffSide::Staged => {
                                items.push(MenuItem::Separator);
                                items.push(MenuItem::action(
                                    "Unstage",
                                    Act::Unstage { path: menu_at.clone(), files: vec![menu_file.path.clone()] },
                                ));
                            }
                            DiffSide::Unstaged => {
                                items.push(MenuItem::Separator);
                                items.push(MenuItem::action(
                                    "Stage",
                                    Act::Stage { path: menu_at.clone(), files: vec![menu_file.path.clone()] },
                                ));
                                let untracked = menu_file.status == baboon_core::changes::Status::Untracked;
                                items.push(MenuItem::action(
                                    if untracked { "Delete File…" } else { "Discard Changes…" },
                                    Act::AskDiscard { path: menu_at.clone(), file: menu_file.clone() },
                                ));
                            }
                            _ => {}
                        }
                        let whole = format!("{}/{}", menu_at, menu_file.path);
                        items.push(MenuItem::Separator);
                        if menu_file.status != baboon_core::changes::Status::Deleted {
                            items.push(MenuItem::action("Reveal in Finder", Act::RevealInFinder(whole.clone())));
                        }
                        items.push(MenuItem::action("Copy Path", Act::CopyText(whole)));
                        items.push(MenuItem::action("Copy Relative Path", Act::CopyText(menu_file.path.clone())));
                        this.open_menu(window.mouse_position(), items, cx);
                    }),
                )
                .into_any_element()
        }
        Item::FilesHead { worktree, open } => {
            let (path, root) = (worktree.path.clone(), worktree.path.clone());
            let fold = FileTreeFold::of(&shell.files.expanded, &root);
            let (file_in, folder_in, fold_in) = (root.clone(), root.clone(), root.clone());
            let actions = vec![
                row_action(
                    palette,
                    format!("{id}-new-file"),
                    "file-plus",
                    format!("New file in {}", worktree.repo_name),
                    true,
                    move |_| Act::NewEntry { worktree: file_in.clone(), parent: file_in.clone(), directory: false },
                    cx,
                ),
                row_action(
                    palette,
                    format!("{id}-new-folder"),
                    "folder-plus",
                    format!("New folder in {}", worktree.repo_name),
                    true,
                    move |_| Act::NewEntry { worktree: folder_in.clone(), parent: folder_in.clone(), directory: true },
                    cx,
                ),
                row_action(
                    palette,
                    format!("{id}-fold"),
                    fold.action_glyph(),
                    format!("{} (click again to cycle)", fold.action_title()),
                    true,
                    move |_| Act::CycleTreeFold { path: fold_in.clone() },
                    cx,
                ),
            ];
            let built = frame(
                palette,
                id.clone(),
                m::ONE_LINE_ROW,
                0,
                Some(open),
                icon("folder").size(pt(13.0)).text_color(palette.blue()).into_any_element(),
                one_line(palette, "Files", false),
                None,
                false,
            );
            with_actions(filled(built, palette, opened(open), false), &id, ground(palette, false, open), actions, None)
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::ToggleFiles { path: path.clone() }, window, cx)))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, window, cx| {
                        let mut items: Vec<MenuItem> = [("New File…", false), ("New Folder…", true)]
                            .into_iter()
                            .map(|(title, directory)| {
                                MenuItem::action(title, Act::NewEntry { worktree: root.clone(), parent: root.clone(), directory })
                            })
                            .collect();
                        items.push(MenuItem::Separator);
                        items.push(MenuItem::action("Reveal in Finder", Act::RevealInFinder(root.clone())));
                        items.push(MenuItem::action("Copy Path", Act::CopyText(root.clone())));
                        this.open_menu(window.mouse_position(), items, cx);
                    }),
                )
                .into_any_element()
        }
        Item::FileNote(text) => row(
            palette,
            id,
            m::ONE_LINE_ROW,
            0,
            None,
            div().into_any_element(),
            div().truncate().text_size(pt(12.0)).text_color(palette.tertiary()).child(text).into_any_element(),
            None,
            false,
        )
        .cursor_default()
        .into_any_element(),
        Item::NewEntry { level, directory } => {
            // The icon follows the name as it is typed, as the tree will show it.
            let typed = shell.files.new_entry.as_ref().map(|draft| draft.input.read(cx).text().to_string()).unwrap_or_default();
            let standing = if directory { "new" } else { "file.txt" };
            let glyph = crate::files::entry_icon(shell, if typed.is_empty() { standing } else { &typed }, directory, false, 12.0, false);
            let field = shell.files.new_entry.as_ref().map(|draft| draft.input.clone());
            row(
                palette,
                id,
                m::ONE_LINE_ROW,
                level,
                None,
                glyph,
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h(pt(18.0))
                    .px(pt(4.0))
                    .items_center()
                    .rounded(pt(4.0))
                    .border_1()
                    .border_color(palette.accent.opacity(0.5))
                    .children(field)
                    .into_any_element(),
                None,
                false,
            )
            .bg(palette.accent.opacity(0.1))
            .cursor_default()
            .into_any_element()
        }
        Item::FileRow { worktree, row: file, status, holds_changes } => {
            let (at, path, relative) = (worktree.path.clone(), file.entry.path.clone(), file.relative.clone());
            let is_folder = file.entry.is_directory;
            let selected = !is_folder && *showing == Page::file(&path);
            // An ignored row is dimmed; a changed one takes its status's colour, as an editor shows it.
            let ink = match status {
                _ if file.ignored => palette.tertiary(),
                Some(status) => crate::changes::status_tint(palette, status),
                None => palette.text(),
            };
            let unfolded = is_folder && shell.files.expanded.contains(&file.entry.path);
            let glyph = crate::files::entry_icon(shell, &file.entry.name, is_folder, unfolded, 12.0, file.ignored);
            let name = div()
                .truncate()
                .text_color(ink)
                .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                .when(file.entry.is_symlink, |this| this.italic())
                .child(file.entry.name.clone())
                .into_any_element();
            // The trailing column: a file's status letter, a folder's changed dot.
            let trailing = match status {
                Some(status) => Some(
                    div()
                        .text_size(pt(12.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(crate::changes::status_tint(palette, status))
                        .child(status.letter())
                        .into_any_element(),
                ),
                None if holds_changes => Some(div().size(pt(6.0)).rounded_full().bg(palette.orange().opacity(0.85)).into_any_element()),
                None => None,
            };
            let (click_at, click_path) = (at.clone(), path.clone());
            let actions = match is_folder && !file.ignored {
                true => [("file-plus", "New file in", false), ("folder-plus", "New folder in", true)]
                    .into_iter()
                    .map(|(glyph, words, directory)| {
                        let (root, parent) = (at.clone(), path.clone());
                        row_action(
                            palette,
                            format!("{id}-new-{directory}"),
                            glyph,
                            format!("{words} {}", file.entry.name),
                            true,
                            move |_| Act::NewEntry { worktree: root.clone(), parent: parent.clone(), directory },
                            cx,
                        )
                    })
                    .collect(),
                false => Vec::new(),
            };
            let built = row(palette, id.clone(), m::ONE_LINE_ROW, file.level, file.open, glyph, name, None, selected);
            with_actions(built, &id, ground(palette, selected, false), actions, trailing.map(slot))
                .when(!is_folder, |this| this.pane_draggable(palette, Dragged::page(Page::file(&path), file.entry.name.clone())))
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    let act = if is_folder {
                        Act::ToggleFolder { worktree: click_at.clone(), folder: click_path.clone() }
                    } else {
                        // One click shows the file in the preview tab; a second keeps it.
                        Act::OpenFile { path: click_path.clone(), beside: event.modifiers().alt, keep: event.click_count() > 1 }
                    };
                    this.run(act, window, cx)
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, window, cx| {
                        let mut items = Vec::new();
                        if !is_folder {
                            items.push(MenuItem::action("Open", Act::OpenFile { path: path.clone(), beside: false, keep: true }));
                            items
                                .push(MenuItem::action("Open to the Side", Act::OpenFile { path: path.clone(), beside: true, keep: true }));
                            items.push(MenuItem::Separator);
                        }
                        // A new thing goes into the folder, or beside the file.
                        let parent = if is_folder {
                            path.clone()
                        } else {
                            path.rsplit_once('/').map_or(at.clone(), |(folder, _)| folder.to_string())
                        };
                        for (title, directory) in [("New File…", false), ("New Folder…", true)] {
                            items.push(MenuItem::action(title, Act::NewEntry { worktree: at.clone(), parent: parent.clone(), directory }));
                        }
                        items.push(MenuItem::Separator);
                        items.push(MenuItem::action("Reveal in Finder", Act::RevealInFinder(path.clone())));
                        items.push(MenuItem::action("Copy Path", Act::CopyText(path.clone())));
                        items.push(MenuItem::action("Copy Relative Path", Act::CopyText(relative.clone())));
                        this.open_menu(window.mouse_position(), items, cx);
                    }),
                )
                .into_any_element()
        }
        Item::ScriptsHead { worktree, count: scripts, runner, open } => {
            let path = worktree.path.clone();
            let help = if scripts > 0 {
                format!(
                    "{scripts} script{} from this worktree's package.json files — a click runs one in a terminal here",
                    if scripts == 1 { "" } else { "s" }
                )
            } else {
                "No package.json with scripts was found in this worktree".to_string()
            };
            let trailing = (scripts > 0).then(|| {
                div()
                    .flex()
                    .items_center()
                    .gap(pt(6.0))
                    .children(
                        runner.map(|runner| div().flex_none().text_size(pt(11.0)).text_color(palette.secondary()).child(runner.title())),
                    )
                    .child(pill(scripts, palette.green()))
                    .into_any_element()
            });
            let built = frame(
                palette,
                id,
                m::ONE_LINE_ROW,
                0,
                Some(open),
                icon("play").size(pt(12.0)).text_color(palette.green()).into_any_element(),
                one_line(palette, "Scripts", false),
                trailing,
                false,
            );
            filled(built, palette, opened(open), false)
                .tip(palette, help)
                .on_click(toggle(fold_key("scripts", &worktree.path), cx))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, window, cx| {
                        let items = vec![MenuItem::action("Read the package.json Files Again", Act::ReadScripts { path: path.clone() })];
                        this.open_menu(window.mouse_position(), items, cx);
                    }),
                )
                .into_any_element()
        }
        Item::ScriptPackage { package, open } => {
            let manifest = format!("{}/package.json", package.directory);
            let folder = package.directory.clone();
            let help = format!(
                "{}{}\n{} script{}, run with {}",
                package.name.as_ref().map(|name| format!("{name} — ")).unwrap_or_default(),
                package.directory,
                package.scripts.len(),
                if package.scripts.len() == 1 { "" } else { "s" },
                package.runner.title()
            );
            let body = div()
                .flex()
                .items_center()
                .gap(pt(6.0))
                .min_w_0()
                .child(one_line(palette, package.label().to_string(), false))
                .child(div().flex_none().text_size(pt(10.5)).text_color(palette.tertiary()).child(package.runner.title()))
                .into_any_element();
            row(
                palette,
                id,
                m::ONE_LINE_ROW,
                0,
                Some(open),
                icon("box").size(pt(13.0)).text_color(palette.secondary()).into_any_element(),
                body,
                Some(pill(package.scripts.len(), palette.secondary())),
                false,
            )
            .tip(palette, help)
            .on_click(toggle(fold_key("script-package", &package.directory), cx))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    let items = vec![
                        MenuItem::action("Reveal package.json in Finder", Act::RevealInFinder(manifest.clone())),
                        MenuItem::action("Reveal Folder in Finder", Act::RevealInFinder(folder.clone())),
                        MenuItem::action("Copy Path", Act::CopyText(folder.clone())),
                    ];
                    this.open_menu(window.mouse_position(), items, cx);
                }),
            )
            .into_any_element()
        }
        Item::Script { package, script, indented } => {
            // Exactly the line a developer would type, in the folder its package.json is in.
            let command = package.runner.command(&script.name);
            let run = Act::RunScript {
                directory: package.directory.clone(),
                command: command.clone(),
                title: format!("{} · {}", script.name, package.label()),
            };
            let help =
                format!("Run `{command}` in {} — it opens a terminal here, yours to read or stop\n\n{}", package.label(), script.body);
            let (menu_run, menu_command) = (run.clone(), command.clone());
            let (manifest, folder) = (format!("{}/package.json", package.directory), package.directory.clone());
            let body = div()
                .flex()
                .items_center()
                .gap(pt(7.0))
                .min_w_0()
                .child(div().flex_none().text_color(palette.text()).child(script.name.clone()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(crate::terminal::FONT)
                        .text_size(pt(11.0))
                        .text_color(palette.tertiary())
                        .child(script.body.clone()),
                )
                .into_any_element();
            row(
                palette,
                id,
                m::ONE_LINE_ROW,
                usize::from(indented),
                None,
                icon("play").size(pt(11.0)).text_color(palette.secondary()).into_any_element(),
                body,
                None,
                false,
            )
            .tip(palette, help)
            .on_click(cx.listener(move |this, _, window, cx| this.run(run.clone(), window, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    let items = vec![
                        MenuItem::action("Run in a Terminal Here", menu_run.clone()),
                        MenuItem::action(format!("Copy “{menu_command}”"), Act::CopyText(menu_command.clone())),
                        MenuItem::Separator,
                        MenuItem::action("Reveal package.json in Finder", Act::RevealInFinder(manifest.clone())),
                        MenuItem::action("Reveal Folder in Finder", Act::RevealInFinder(folder.clone())),
                        MenuItem::action("Copy Path", Act::CopyText(folder.clone())),
                    ];
                    this.open_menu(window.mouse_position(), items, cx);
                }),
            )
            .into_any_element()
        }
        Item::PastHead { worktree, count: sessions, open } => {
            let past = shell.snapshot.past.get(&worktree.path).map(Vec::as_slice).unwrap_or(&[]);
            // Whose they are, each agent once, and how long since the last of them.
            let mut agents: Vec<Provider> = Vec::new();
            for session in past {
                if !agents.contains(&session.provider) {
                    agents.push(session.provider);
                }
            }
            let trailing = div()
                .flex()
                .items_center()
                .gap(pt(5.0))
                .children(past.first().map(|session| {
                    div()
                        .flex_none()
                        .text_size(pt(11.0))
                        .text_color(palette.tertiary())
                        .child(baboon_core::live::relative(session.last_activity, now))
                }))
                .children(agents.into_iter().take(3).map(|provider| provider_mark(provider, 13.0)))
                .child(pill(sessions, palette.secondary()))
                .into_any_element();
            let built = frame(
                palette,
                id,
                m::ONE_LINE_ROW,
                0,
                Some(open),
                icon("clock").size(pt(13.0)).text_color(palette.secondary()).into_any_element(),
                one_line(palette, "Past Sessions", false),
                Some(trailing),
                false,
            );
            filled(built, palette, opened(open), false).on_click(toggle(fold_key("history", &worktree.path), cx)).into_any_element()
        }
        Item::PastSession(_, session) => {
            let page = Page::agent(&session.id());
            let selected = *showing == page;
            let mut detail = baboon_core::live::relative(session.last_activity, now);
            if let Some(prompt) = session.last_prompt.as_deref().map(baboon_core::live::one_line).filter(|prompt| !prompt.is_empty()) {
                detail = format!("{detail} · {prompt}");
            }
            let title = if session.title.is_empty() { "Untitled session".to_string() } else { session.title.clone() };
            let key = session.id();
            let menu_session = session.clone();
            let menu_page = page.clone();
            let marked = shell.snapshot.attention.iter().any(|event| event.session_id == key);
            // Picking it up again is what a past session is for, so the way in stays in sight.
            let resume = row_action(
                palette,
                format!("{id}-continue"),
                "play",
                "Continue this session in a terminal inside Baboon.sh",
                true,
                move |_| Act::Session(crate::session_acts::SessionAct::ContinueHere(key.clone())),
                cx,
            );
            let fraction = session.context.as_ref().and_then(|context| context.fraction());
            let trailing = div()
                .flex()
                .items_center()
                // The way in is as tall as the row, as the close of a running one is.
                .h_full()
                .child(
                    div()
                        .id(SharedString::from(format!("{id}-markers")))
                        .flex()
                        .items_center()
                        .h_full()
                        .gap(pt(4.0))
                        .children(crate::indicators::compaction_mark(&session, 12.0))
                        .children(fraction.map(|fraction| crate::indicators::ring(palette, fraction, 12.0)))
                        .tip(palette, crate::indicators::context_summary(&session, now)),
                )
                .child(resume)
                .into_any_element();
            row(
                palette,
                id,
                m::TWO_LINE_ROW,
                0,
                None,
                provider_mark(session.provider, 16.0).opacity(0.75).into_any_element(),
                running_lines(palette, title.clone(), detail, selected, whole, Vec::new(), 0),
                Some(trailing),
                selected,
            )
            .map(|this| growing(this, m::TWO_LINE_ROW))
            .on_hover(shows_whole(row_key, cx))
            .when(marked && !selected, |this| crate::motion::row_halo(this, shell, m::CORNER))
            .pane_draggable(palette, Dragged::page(page.clone(), title))
            .on_click(open(page, cx))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    // The same menu a session has anywhere, under the two ways to read it.
                    let mut items = vec![
                        MenuItem::action("Open Conversation", Act::Open { page: menu_page.clone(), beside: false }),
                        MenuItem::action("Open to the Side", Act::Open { page: menu_page.clone(), beside: true }),
                        MenuItem::Separator,
                    ];
                    items.extend(crate::session_acts::menu(&menu_session));
                    this.open_menu(window.mouse_position(), items, cx);
                }),
            )
            .into_any_element()
        }
        Item::PastMore { worktree, remaining, showing_all } => {
            let title = if showing_all { "Show fewer".to_string() } else { format!("Show {remaining} more") };
            row(
                palette,
                id,
                m::ONE_LINE_ROW,
                0,
                None,
                div().into_any_element(),
                div().truncate().text_size(pt(12.0)).text_color(palette.accent).child(title).into_any_element(),
                None,
                false,
            )
            .on_click(toggle(fold_key("past-all", &worktree.path), cx))
            .into_any_element()
        }
        Item::RunningHead { worktree, hosted, count: running, open } => {
            let (title, glyph, key) = if hosted {
                ("Running in Baboon.sh", "terminal", "hosted-closed")
            } else {
                ("Running elsewhere on this Mac", "window", "elsewhere")
            };
            // Folded, the list still says what is served in it.
            let origin = if hosted { Origin::Baboon } else { Origin::Elsewhere };
            let items = shell.snapshot.running.get(&worktree.path).filter(|_| !open).map(Vec::as_slice).unwrap_or(&[]);
            let mut servers: Vec<_> = items.iter().filter(|item| item.origin == origin).flat_map(|item| &item.servers).collect();
            servers.sort_by_key(|server| server.order());
            let room = ports_at_rest(width - m::HEAD_TITLE, servers.len());
            let more = servers.len() - room;
            let trailing = div()
                .flex()
                .items_center()
                .gap(pt(4.0))
                .children(servers.iter().take(room).map(|server| server_chip(palette, &format!("head-{id}"), server.port, cx)))
                .children((more > 0).then(|| more_ports(palette, more)))
                .child(pill(running, palette.accent))
                .into_any_element();
            let built = frame(
                palette,
                id,
                m::ONE_LINE_ROW,
                0,
                Some(open),
                icon(glyph).size(pt(12.0)).text_color(palette.accent).into_any_element(),
                div().truncate().text_color(palette.accent).child(baboon_core::say::said(title)).into_any_element(),
                Some(trailing),
                false,
            );
            filled(built, palette, Fill::Running, false).on_click(toggle(fold_key(key, &worktree.path), cx)).into_any_element()
        }
        Item::Live(_, item) => {
            let page = item.primary_page_preferring(shell.snapshot.prefs.terminal_first);
            let selected = item.face_for(showing).is_some();
            // How full the session's context is, once its log says; until then, its state.
            let ring = item.session.as_ref().map(|session| match session.context.as_ref().and_then(|context| context.fraction()) {
                // It finished, or stopped, and has not been looked at: that comes first.
                _ if shell.snapshot.attention.iter().any(|event| event.session_id == session.id()) => {
                    crate::motion::mark(shell).into_any_element()
                }
                Some(fraction) => crate::indicators::ring(palette, fraction, 12.0).into_any_element(),
                None => div().size(pt(8.0)).rounded_full().border_2().border_color(state_tint(palette, session.state)).into_any_element(),
            });
            let detail = item.subtitle(now);
            let group = action_group(&id);
            // Its place is kept, so nothing gives way for it when the pointer comes.
            let close = item.terminal.as_ref().map(|terminal| {
                let terminal = terminal.id.clone();
                let button = row_action(
                    palette,
                    format!("{id}-close"),
                    "x",
                    if item.session.is_some() {
                        "Close this terminal (ends the agent’s session here; it can be continued later)"
                    } else {
                        "Close this terminal"
                    },
                    true,
                    move |_| Act::CloseTerminal(terminal.clone()),
                    cx,
                );
                div().h_full().flex_none().opacity(0.0).group_hover(group.clone(), |style| style.opacity(1.0)).child(button)
            });
            let trailing = div()
                .flex()
                .items_center()
                .h_full()
                .children(close)
                .child(
                    div()
                        .id(SharedString::from(format!("{id}-markers")))
                        .flex()
                        .items_center()
                        .h_full()
                        .children(item.session.as_ref().and_then(|session| crate::indicators::compaction_mark(session, 12.0)))
                        .children(ring.map(slot))
                        .tip(
                            palette,
                            item.session.as_ref().map(|session| crate::indicators::context_summary(session, now)).unwrap_or_default(),
                        ),
                )
                .into_any_element();
            let ports: Vec<AnyElement> =
                item.servers.iter().map(|server| server_chip(palette, &format!("row-{id}"), server.port, cx).into_any_element()).collect();
            let room = ports_at_rest(width, ports.len());
            let title = match item.title() {
                title if title.is_empty() => "Untitled session".to_string(),
                title => title,
            };
            let terminal = item.terminal.as_ref().map(|terminal| terminal.id.clone());
            let menu_item = item.clone();
            let marked = item
                .session
                .as_ref()
                .and_then(|session| shell.snapshot.attention.iter().find(|event| event.session_id == session.id()))
                .map(|event| event.kind);
            // Said by the glyph, and what the markers count by the markers: a tip of the whole
            // row's would lie over the ports the pointer came for.
            let glyph = div()
                .id(SharedString::from(format!("{id}-glyph")))
                .flex()
                .items_center()
                .justify_center()
                .size_full()
                .child(live_glyph(palette, &shell.motion, &item, 13.0))
                .tip(palette, item.help(marked))
                .into_any_element();
            let built = frame(
                palette,
                id,
                m::TWO_LINE_ROW,
                0,
                None,
                glyph,
                running_lines(palette, title.clone(), detail, selected, whole, ports, room),
                Some(trailing),
                selected,
            )
            .map(|this| growing(this, m::TWO_LINE_ROW).group(group))
            .on_hover(shows_whole(row_key, cx))
            .map(|this| filled(this, palette, Fill::Running, selected))
            // A session that wants the user lights its whole row, not only the dot on it.
            .when(marked.is_some() && !selected, |this| crate::motion::row_halo(this, shell, m::CORNER))
            .map(|this| match page.clone() {
                Some(page) => this.pane_draggable(palette, Dragged::page(page, title)),
                None => this,
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    let mut items: Vec<MenuItem> = Vec::new();
                    for face in menu_item.faces() {
                        if let Some(page) = menu_item.page(face) {
                            items.push(MenuItem::action(format!("Open {}", face.title()), Act::Open { page: page.clone(), beside: false }));
                            items.push(MenuItem::action(format!("Open {} to the Side", face.title()), Act::Open { page, beside: true }));
                        }
                    }
                    if let Some(session) = &menu_item.session {
                        items.push(MenuItem::Separator);
                        items.extend(crate::session_acts::menu(session));
                    }
                    if let Some(id) = &terminal {
                        if menu_item.session.is_none() {
                            items.push(MenuItem::Separator);
                            items.push(MenuItem::action(
                                "Move to Terminal App",
                                Act::Session(crate::session_acts::SessionAct::PopOutTerminal(id.clone())),
                            ));
                        }
                        items.push(MenuItem::action("Close Terminal", Act::CloseTerminal(id.clone())));
                    }
                    if !items.is_empty() {
                        this.open_menu(window.mouse_position(), items, cx);
                    }
                }),
            );
            match page {
                Some(page) => built.on_click(open(page, cx)).into_any_element(),
                None => built.into_any_element(),
            }
        }
    }
}

/// How long the pointer rests on a row before it shows all it has, so that crossing the list
/// moves nothing in it.
const WHOLE_AFTER: std::time::Duration = std::time::Duration::from_millis(150);
/// How long before a port says what it opens: later than other tips, which would lie over the
/// ports beside it while the pointer is on its way to one of them.
const TIP_AFTER: std::time::Duration = std::time::Duration::from_millis(1000);

/// Shows a row whole while the pointer rests on it.
fn shows_whole(key: String, cx: &mut Context<Shell>) -> impl Fn(&bool, &mut gpui::Window, &mut gpui::App) + 'static + use<> {
    let shell = cx.weak_entity();
    move |over, _, cx| {
        let _ = shell.update(cx, |this, cx| if *over { this.point_at_row(&key, cx) } else { this.leave_row(&key, cx) });
    }
}

impl Shell {
    fn point_at_row(&mut self, key: &str, cx: &mut Context<Shell>) {
        self.sidebar_pointed = Some(key.to_string());
        let key = key.to_string();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(WHOLE_AFTER).await;
            let _ = this.update(cx, |this, cx| {
                if this.sidebar_pointed.as_ref() == Some(&key) && this.sidebar_whole.as_ref() != Some(&key) {
                    this.sidebar_whole = Some(key);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The row the pointer went to may have been told first, so only this one's word is taken back.
    fn leave_row(&mut self, key: &str, cx: &mut Context<Shell>) {
        if self.sidebar_pointed.as_deref() == Some(key) {
            self.sidebar_pointed = None;
        }
        if self.sidebar_whole.as_deref() == Some(key) {
            self.sidebar_whole = None;
            cx.notify();
        }
    }
}

/// The port a running thing serves on, which a click opens. `place` tells apart the chips of
/// one port shown in several places at once.
pub fn server_chip(palette: &Palette, place: &str, port: u16, cx: &mut Context<Shell>) -> gpui::Stateful<Div> {
    let tint = palette.green();
    div()
        .id(SharedString::from(format!("server-{place}-{port}")))
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(3.0))
        .px(pt(6.0))
        .py(px(1.0))
        .rounded_full()
        .bg(tint.opacity(0.16))
        .font_family(crate::terminal::FONT)
        .text_size(pt(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tint)
        .child(format!(":{port}"))
        .child(icon("open-out").size(pt(8.0)).text_color(tint))
        .cursor_pointer()
        .hover(move |style| style.bg(tint.opacity(0.28)))
        .tip(palette, format!("Open http://localhost:{port}"))
        .tooltip_show_delay(TIP_AFTER)
        // A hand that slips a little on it is not dragging the row under it.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |this, _, window, cx| {
            // The row under it opens its session; the chip is a way out of the app instead.
            cx.stop_propagation();
            this.run(Act::OpenUrl(format!("http://localhost:{port}")), window, cx)
        }))
}

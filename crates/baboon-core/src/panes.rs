//! The Workbench's detail area: **panes**, each an editor group of tabs, divided the way an
//! editor divides its groups — side by side, one above another, or both. A terminal on the left
//! and the file the agent is writing on the right, each staying put while the other is used.
//!
//! The layout is a tree: a leaf is a pane; a node is a row or a column of children, each with
//! its share of the space. Every pane and every split has an identity of its own, so whatever
//! draws the tree keeps its place — and a hosted terminal keeps its host — when a neighbour is
//! added or closed. The tree is a value: every change is made on a copy and compared with the
//! old before it is published (`Layout::change`), so an unchanged layout redraws nothing.
//!
//! **Where a click opens a page** (`Layout::display`). A page already on screen is focused,
//! never opened twice (a hosted terminal has one host, so it could not be). Otherwise the page
//! goes to the focused pane if that pane shows the same kind of thing — something running, or
//! something read — else to the pane last used for its kind, else to the focused pane. So with
//! a terminal on the left and a file on the right, another terminal changes the left, another
//! file changes the right, and neither takes the other away.
//!
//! The JSON's keys are part of the state file's format: every released build reads them.

use crate::changes::DiffSide;
use crate::windows::Rect;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

fn uuid_json(id: &Uuid) -> Value {
    json!(id.to_string().to_uppercase())
}

fn uuid_from(value: Option<&Value>) -> Option<Uuid> {
    Uuid::parse_str(value?.as_str()?).ok()
}

/// The one case of a tagged value's JSON (`{"file":{"path":"…"}}`): its name and its values.
fn case_of(value: &Value) -> Option<(&str, &Value)> {
    let object = value.as_object().filter(|o| o.len() == 1)?;
    object.iter().next().map(|(name, values)| (name.as_str(), values))
}

// MARK: What a tab is open on, and what a pane shows

/// What a Workbench tab is open on: a pod (every member worktree), one worktree on its own, or
/// a personal space's folders.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Target {
    Pod { project_id: Uuid, slug: String },
    Worktree { path: String },
    Space { id: Uuid },
}

impl Target {
    /// Whether a build from before spaces could read it back: a failed decode there loses the
    /// whole state file, so the old keys never carry one that could not.
    pub fn is_legacy_readable(&self) -> bool {
        !matches!(self, Target::Space { .. })
    }

    pub fn to_json(&self) -> Value {
        match self {
            Target::Pod { project_id, slug } => json!({ "pod": { "projectID": uuid_json(project_id), "slug": slug } }),
            Target::Worktree { path } => json!({ "worktree": { "path": path } }),
            Target::Space { id } => json!({ "space": { "id": uuid_json(id) } }),
        }
    }

    pub fn from_json(value: &Value) -> Option<Target> {
        let (name, values) = case_of(value)?;
        match name {
            "pod" => Some(Target::Pod { project_id: uuid_from(values.get("projectID"))?, slug: values.get("slug")?.as_str()?.to_string() }),
            "worktree" => Some(Target::Worktree { path: values.get("path")?.as_str()?.to_string() }),
            "space" => Some(Target::Space { id: uuid_from(values.get("id"))? }),
            _ => None,
        }
    }
}

/// What a pane shows. The sidebar's rows select one of these; which pane it opens in is
/// `Layout::display`'s decision.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Page {
    /// One card per worktree: agents, servers, shells, changes, windows, at a glance.
    Overview,
    /// A coding agent's session: its conversation, live while it runs, and a way to steer it.
    Agent { id: String },
    /// A terminal the app itself hosts (a shell, or an agent resumed in the app).
    Terminal { id: Uuid },
    /// The uncommitted and branch changes of one worktree.
    Changes { path: String },
    /// A file, opened from the file tree or the changes list.
    File { path: String },
    /// A shell or a server process found running in a worktree.
    Process { pid: i32 },
    /// What a process started elsewhere prints, streamed from the file it writes to.
    Output { pid: i32 },
    /// The commit graph of one worktree.
    Graph { path: String },
}

/// What a page is about, which decides where a click opens it: the things that run — a
/// conversation, a terminal, a process — and the things that are read — a file, a diff, a
/// history, the Overview. A pane showing something running is the terminal panel, wherever it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Family {
    Live,
    Document,
}

impl Page {
    pub fn file(path: &str) -> Page {
        Page::File { path: path.to_string() }
    }

    pub fn changes(path: &str) -> Page {
        Page::Changes { path: path.to_string() }
    }

    pub fn graph(path: &str) -> Page {
        Page::Graph { path: path.to_string() }
    }

    pub fn agent(id: &str) -> Page {
        Page::Agent { id: id.to_string() }
    }

    pub fn family(&self) -> Family {
        match self {
            Page::Agent { .. } | Page::Terminal { .. } | Page::Process { .. } | Page::Output { .. } => Family::Live,
            Page::Overview | Page::Changes { .. } | Page::File { .. } | Page::Graph { .. } => Family::Document,
        }
    }

    /// Whether the page names something that outlives the app: a file, a worktree's changes or
    /// history, the Overview. A hosted terminal, a process and a running agent do not, so a
    /// restored layout shows the Overview where they were.
    pub fn is_restorable(&self) -> bool {
        self.family() == Family::Document
    }

    /// The file or folder the page stands for by itself; a terminal's and a session's folder
    /// are the window's to look up.
    pub fn path(&self) -> Option<&str> {
        match self {
            Page::File { path } | Page::Changes { path } | Page::Graph { path } => Some(path),
            _ => None,
        }
    }

    /// What the page is called on its tab and while it is dragged. `named` answers for the
    /// pages whose name is something running — a session's title, a terminal's, a process's
    /// short command — and `None` leaves the plain word.
    pub fn title(&self, named: impl Fn(&Page) -> Option<String>) -> String {
        match self {
            Page::Overview => "Overview".to_string(),
            Page::Agent { .. } => named(self).unwrap_or_else(|| "Conversation".to_string()),
            Page::Terminal { .. } => named(self).unwrap_or_else(|| "Terminal".to_string()),
            Page::Changes { .. } => "Changes".to_string(),
            Page::Graph { .. } => "Commit Graph".to_string(),
            Page::File { path } => path.trim_end_matches('/').rsplit('/').next().unwrap_or(path).to_string(),
            Page::Process { .. } => named(self).unwrap_or_else(|| "Process".to_string()),
            Page::Output { .. } => named(self).map(|command| format!("Output · {command}")).unwrap_or_else(|| "Output".to_string()),
        }
    }

    /// The page in a line, as the socket API reports where the Workbench is.
    pub fn description(&self) -> String {
        match self {
            Page::Overview => "overview".to_string(),
            Page::Agent { id } => format!("agent(id: {id:?})"),
            Page::Terminal { id } => format!("terminal(id: {})", id.to_string().to_uppercase()),
            Page::Changes { path } => format!("changes(path: {path:?})"),
            Page::File { path } => format!("file(path: {path:?})"),
            Page::Process { pid } => format!("process(pid: {pid})"),
            Page::Output { pid } => format!("output(pid: {pid})"),
            Page::Graph { path } => format!("graph(path: {path:?})"),
        }
    }

    pub fn to_json(&self) -> Value {
        match self {
            Page::Overview => json!({ "overview": {} }),
            Page::Agent { id } => json!({ "agent": { "id": id } }),
            Page::Terminal { id } => json!({ "terminal": { "id": uuid_json(id) } }),
            Page::Changes { path } => json!({ "changes": { "path": path } }),
            Page::File { path } => json!({ "file": { "path": path } }),
            Page::Process { pid } => json!({ "process": { "pid": pid } }),
            Page::Output { pid } => json!({ "output": { "pid": pid } }),
            Page::Graph { path } => json!({ "graph": { "path": path } }),
        }
    }

    pub fn from_json(value: &Value) -> Option<Page> {
        let (name, values) = case_of(value)?;
        let text = |key: &str| values.get(key).and_then(Value::as_str).map(str::to_string);
        let pid = || values.get("pid").and_then(Value::as_i64).and_then(|pid| i32::try_from(pid).ok());
        match name {
            "overview" => Some(Page::Overview),
            "agent" => Some(Page::Agent { id: text("id")? }),
            "terminal" => Some(Page::Terminal { id: uuid_from(values.get("id"))? }),
            "changes" => Some(Page::Changes { path: text("path")? }),
            "file" => Some(Page::File { path: text("path")? }),
            "process" => Some(Page::Process { pid: pid()? }),
            "output" => Some(Page::Output { pid: pid()? }),
            "graph" => Some(Page::Graph { path: text("path")? }),
            _ => None,
        }
    }
}

// MARK: A pane

/// Which way a split divides its space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Axis {
    /// Children side by side, left to right.
    Horizontal,
    /// Children stacked, top to bottom.
    Vertical,
}

impl Axis {
    fn raw(self) -> &'static str {
        match self {
            Axis::Horizontal => "horizontal",
            Axis::Vertical => "vertical",
        }
    }

    fn from_raw(raw: &str) -> Option<Axis> {
        match raw {
            "horizontal" => Some(Axis::Horizontal),
            "vertical" => Some(Axis::Vertical),
            _ => None,
        }
    }
}

/// One pane: an editor group. It holds **tabs** — the pages opened in it, in the order its
/// strip shows them — and shows one of them. Opening a page adds a tab after the one showing
/// (or shows the tab it already has); closing a tab shows its neighbour. One tab may be a
/// **preview**: a file opened with a single click takes the preview's place rather than adding
/// a tab each time, and is kept for good once it is double-clicked, edited, or dragged.
///
/// A pane never has no tabs: its last one closing leaves the Overview (or, in a split, closes
/// the pane — `Layout::close_tab`). A page is at most once in a pane's strip.
#[derive(Debug, Clone, PartialEq)]
pub struct Pane {
    pub id: Uuid,
    /// The tab showing.
    pub page: Page,
    /// Every tab, in strip order; always holds `page`.
    pub tabs: Vec<Page>,
    /// The tab that the next preview replaces, if one is a preview.
    pub preview: Option<Page>,
}

impl Pane {
    pub fn new(page: Page) -> Pane {
        Pane { id: Uuid::new_v4(), tabs: vec![page.clone()], page, preview: None }
    }

    pub fn to_json(&self) -> Value {
        let mut out = json!({ "id": uuid_json(&self.id), "page": self.page.to_json(), "tabs": self.tabs.iter().map(Page::to_json).collect::<Vec<_>>() });
        if let (Some(preview), Some(object)) = (&self.preview, out.as_object_mut()) {
            object.insert("preview".into(), preview.to_json());
        }
        out
    }

    /// A page this build cannot read (a kind added later) becomes the Overview rather than
    /// failing the whole state file; a tab it cannot read is dropped. A pane written before
    /// tabs existed is one tab, its page.
    pub fn from_json(value: &Value) -> Option<Pane> {
        let mut pane = Pane {
            id: uuid_from(value.get("id"))?,
            page: value.get("page").and_then(Page::from_json).unwrap_or(Page::Overview),
            tabs: value
                .get("tabs")
                .and_then(Value::as_array)
                .map(|tabs| tabs.iter().filter_map(Page::from_json).collect())
                .unwrap_or_default(),
            preview: value.get("preview").and_then(Page::from_json),
        };
        pane.normalise();
        Some(pane)
    }

    /// Keeps the invariants: tabs unique and never empty, the page showing among them, the
    /// preview one of them.
    pub fn normalise(&mut self) {
        let mut seen = HashSet::new();
        self.tabs.retain(|tab| seen.insert(tab.clone()));
        if self.tabs.is_empty() {
            self.tabs = vec![self.page.clone()];
        }
        if !self.tabs.contains(&self.page) {
            self.tabs.push(self.page.clone());
        }
        if self.preview.as_ref().is_some_and(|preview| !self.tabs.contains(preview)) {
            self.preview = None;
        }
    }

    fn index_of(&self, page: &Page) -> Option<usize> {
        self.tabs.iter().position(|tab| tab == page)
    }

    /// Shows `page`: its tab if it has one, else a new tab after the one showing — or in the
    /// preview's place, when a preview is asked for and there is one to replace. A page opened
    /// for good that was the preview is kept.
    pub fn open(&mut self, page: Page, as_preview: bool, at: Option<usize>) {
        if self.tabs.contains(&page) {
            if !as_preview && self.preview.as_ref() == Some(&page) {
                self.preview = None;
            }
            if let Some(index) = at {
                self.move_tab(&page, index);
            }
            self.page = page;
            return;
        }
        let slot = self.preview.as_ref().filter(|_| as_preview).and_then(|old| self.index_of(old));
        if let Some(slot) = slot {
            self.tabs[slot] = page.clone();
            if let Some(index) = at {
                self.move_tab(&page, index);
            }
        } else {
            let after = self.index_of(&self.page).unwrap_or(self.tabs.len().saturating_sub(1)) + 1;
            self.tabs.insert(at.unwrap_or(after).min(self.tabs.len()), page.clone());
        }
        if as_preview {
            self.preview = Some(page.clone());
        }
        self.page = page;
    }

    /// Puts the tab for `page` at `index` in the strip, counted as if it were not there yet.
    pub fn move_tab(&mut self, page: &Page, index: usize) {
        let Some(from) = self.index_of(page) else { return };
        let tab = self.tabs.remove(from);
        let to = if index > from { index - 1 } else { index };
        self.tabs.insert(to.min(self.tabs.len()), tab);
    }

    /// Takes the tab for `page` out; the neighbour to its right shows if it was showing (to its
    /// left at the end). False when it was the last tab (then nothing changes).
    pub fn close(&mut self, page: &Page) -> bool {
        let Some(index) = self.index_of(page).filter(|_| self.tabs.len() > 1) else { return false };
        self.tabs.remove(index);
        if self.preview.as_ref() == Some(page) {
            self.preview = None;
        }
        if &self.page == page {
            self.page = self.tabs[index.min(self.tabs.len() - 1)].clone();
        }
        true
    }

    /// The preview is kept: it is a tab like any other from now on.
    pub fn pin(&mut self, page: &Page) {
        if self.preview.as_ref() == Some(page) {
            self.preview = None;
        }
    }
}

// MARK: The tree

/// How the detail area is divided.
#[derive(Debug, Clone, PartialEq)]
pub enum PaneLayout {
    Pane(Pane),
    /// Children along `axis`, each taking `shares[i]` of the space (the shares sum to one).
    Split {
        id: Uuid,
        axis: Axis,
        children: Vec<PaneLayout>,
        shares: Vec<f64>,
    },
}

impl PaneLayout {
    /// The pane's id, or the split's.
    pub fn id(&self) -> Uuid {
        match self {
            PaneLayout::Pane(pane) => pane.id,
            PaneLayout::Split { id, .. } => *id,
        }
    }

    /// Every pane in reading order: left to right, top to bottom.
    pub fn panes(&self) -> Vec<&Pane> {
        match self {
            PaneLayout::Pane(pane) => vec![pane],
            PaneLayout::Split { children, .. } => children.iter().flat_map(PaneLayout::panes).collect(),
        }
    }

    pub fn pane_count(&self) -> usize {
        match self {
            PaneLayout::Pane(_) => 1,
            PaneLayout::Split { children, .. } => children.iter().map(PaneLayout::pane_count).sum(),
        }
    }

    pub fn pane(&self, target: Uuid) -> Option<&Pane> {
        match self {
            PaneLayout::Pane(pane) => (pane.id == target).then_some(pane),
            PaneLayout::Split { children, .. } => children.iter().find_map(|child| child.pane(target)),
        }
    }

    pub fn contains(&self, target: Uuid) -> bool {
        self.pane(target).is_some()
    }

    pub fn to_json(&self) -> Value {
        match self {
            PaneLayout::Pane(pane) => json!({ "pane": { "_0": pane.to_json() } }),
            PaneLayout::Split { id, axis, children, shares } => json!({ "split": {
                "id": uuid_json(id), "axis": axis.raw(), "children": children.iter().map(PaneLayout::to_json).collect::<Vec<_>>(), "shares": shares,
            } }),
        }
    }

    pub fn from_json(value: &Value) -> Option<PaneLayout> {
        let (name, values) = case_of(value)?;
        match name {
            "pane" => Pane::from_json(values.get("_0")?).map(PaneLayout::Pane),
            "split" => {
                let children = values.get("children")?.as_array()?.iter().map(PaneLayout::from_json).collect::<Option<Vec<_>>>()?;
                let shares = values.get("shares")?.as_array()?.iter().map(Value::as_f64).collect::<Option<Vec<_>>>()?;
                // A split that could not be drawn (no children, or shares that are not theirs)
                // is not a tree this build can read.
                (!children.is_empty() && shares.len() == children.len()).then_some(PaneLayout::Split {
                    id: uuid_from(values.get("id"))?,
                    axis: Axis::from_raw(values.get("axis")?.as_str()?)?,
                    children,
                    shares,
                })
            }
            _ => None,
        }
    }

    /// The same tree with every tab put through `transform`. A tab that becomes the Overview
    /// (what a page whose subject has gone is replaced with) is taken out of its strip instead,
    /// unless it was the pane's last; one that becomes a page the strip already has merges with it.
    pub fn map_pages(&self, transform: &dyn Fn(&Page) -> Page) -> PaneLayout {
        match self {
            PaneLayout::Pane(pane) => {
                let mut pane = pane.clone();
                // None: the tab goes.
                let mapped: Vec<Option<Page>> = pane
                    .tabs
                    .iter()
                    .map(|tab| {
                        let next = transform(tab);
                        (next != Page::Overview || *tab == Page::Overview).then_some(next)
                    })
                    .collect();
                let showing = pane.index_of(&pane.page).unwrap_or(0);
                pane.page = match &mapped[showing] {
                    Some(own) => own.clone(),
                    // The tab showing went: its neighbour shows, as a closed tab's does.
                    None => mapped[showing + 1..]
                        .iter()
                        .flatten()
                        .next()
                        .or_else(|| mapped[..showing].iter().flatten().next_back())
                        .cloned()
                        .unwrap_or(Page::Overview),
                };
                pane.tabs = mapped.into_iter().flatten().collect();
                pane.preview = pane.preview.as_ref().map(transform);
                pane.normalise();
                PaneLayout::Pane(pane)
            }
            PaneLayout::Split { id, axis, children, shares } => PaneLayout::Split {
                id: *id,
                axis: *axis,
                children: children.iter().map(|child| child.map_pages(transform)).collect(),
                shares: shares.clone(),
            },
        }
    }

    /// The same tree with the pane `target` changed by `change`.
    pub fn updating_pane(&self, target: Uuid, change: &mut dyn FnMut(&mut Pane)) -> PaneLayout {
        match self {
            PaneLayout::Pane(pane) if pane.id == target => {
                let mut pane = pane.clone();
                change(&mut pane);
                pane.normalise();
                PaneLayout::Pane(pane)
            }
            PaneLayout::Pane(_) => self.clone(),
            PaneLayout::Split { id, axis, children, shares } => PaneLayout::Split {
                id: *id,
                axis: *axis,
                children: children.iter().map(|child| child.updating_pane(target, change)).collect(),
                shares: shares.clone(),
            },
        }
    }

    /// Divides the pane `target`, putting `pane` after it (to its right, or below it) — or
    /// before it. Inside a split that already runs the same way the new pane joins as a
    /// sibling, taking half of the space the pane had; otherwise the pane becomes a split of
    /// the two, halved.
    pub fn splitting(&self, target: Uuid, axis: Axis, pane: &Pane, before: bool) -> PaneLayout {
        match self {
            PaneLayout::Pane(existing) if existing.id == target => {
                let added = PaneLayout::Pane(pane.clone());
                let children = if before { vec![added, self.clone()] } else { vec![self.clone(), added] };
                PaneLayout::Split { id: Uuid::new_v4(), axis, children, shares: vec![0.5, 0.5] }
            }
            PaneLayout::Pane(_) => self.clone(),
            PaneLayout::Split { id, axis: node_axis, children, shares } => {
                let own =
                    children.iter().position(|child| matches!(child, PaneLayout::Pane(p) if p.id == target)).filter(|_| *node_axis == axis);
                if let Some(index) = own {
                    let (mut next, mut next_shares) = (children.clone(), shares.clone());
                    let half = next_shares[index] / 2.0;
                    next_shares[index] = half;
                    let at = if before { index } else { index + 1 };
                    next.insert(at, PaneLayout::Pane(pane.clone()));
                    next_shares.insert(at, half);
                    return PaneLayout::Split { id: *id, axis: *node_axis, children: next, shares: next_shares };
                }
                PaneLayout::Split {
                    id: *id,
                    axis: *node_axis,
                    children: children.iter().map(|child| child.splitting(target, axis, pane, before)).collect(),
                    shares: shares.clone(),
                }
            }
        }
    }

    /// The tree without the pane `target`; `None` when it was the only one. Its space goes to
    /// its siblings in proportion; a split left with one child gives way to that child, and a
    /// child that runs the same way as its parent is folded into it, so the tree stays as
    /// shallow as what it shows.
    pub fn removing(&self, target: Uuid) -> Option<PaneLayout> {
        match self {
            PaneLayout::Pane(pane) => (pane.id != target).then(|| self.clone()),
            PaneLayout::Split { id, axis, children, shares } => {
                let (mut kept, mut kept_shares) = (Vec::new(), Vec::new());
                for (child, share) in children.iter().zip(shares) {
                    match child.removing(target) {
                        None => {}
                        Some(PaneLayout::Split { axis: child_axis, children: grandchildren, shares: grand_shares, .. })
                            if child_axis == *axis =>
                        {
                            kept.extend(grandchildren);
                            kept_shares.extend(grand_shares.iter().map(|s| s * share));
                        }
                        Some(next) => {
                            kept.push(next);
                            kept_shares.push(*share);
                        }
                    }
                }
                match kept.len() {
                    0 => None,
                    1 => kept.pop(),
                    count => {
                        let total: f64 = kept_shares.iter().sum();
                        let shares = kept_shares.iter().map(|s| if total > 0.0 { s / total } else { 1.0 / count as f64 }).collect();
                        Some(PaneLayout::Split { id: *id, axis: *axis, children: kept, shares })
                    }
                }
            }
        }
    }

    /// The tree with the split `target` divided by `shares` (one per child, summing to one).
    pub fn setting_shares(&self, shares: &[f64], target: Uuid) -> PaneLayout {
        match self {
            PaneLayout::Pane(_) => self.clone(),
            PaneLayout::Split { id, axis, children, shares: old } => {
                if *id == target && shares.len() == children.len() {
                    return PaneLayout::Split { id: *id, axis: *axis, children: children.clone(), shares: shares.to_vec() };
                }
                PaneLayout::Split {
                    id: *id,
                    axis: *axis,
                    children: children.iter().map(|child| child.setting_shares(shares, target)).collect(),
                    shares: old.clone(),
                }
            }
        }
    }

    /// The pane to the right of `target`: the first pane of the next child in the nearest row
    /// `target` sits in that has one; `None` when nothing is to its right.
    pub fn pane_right_of(&self, target: Uuid) -> Option<Uuid> {
        let PaneLayout::Split { axis, children, .. } = self else { return None };
        let index = children.iter().position(|child| child.contains(target))?;
        // The row nearest the pane first: a row inside this one is closer to it.
        if let Some(inner) = children[index].pane_right_of(target) {
            return Some(inner);
        }
        (*axis == Axis::Horizontal).then(|| children.get(index + 1)).flatten().and_then(|next| next.panes().first().map(|pane| pane.id))
    }
}

// MARK: One tab's layout

/// One tab's detail area: its panes, and which of them a click in the sidebar opens in.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub root: PaneLayout,
    /// The pane the sidebar's clicks land in: the last one clicked into, or opened.
    pub focused: Uuid,
    /// Panes in the order they were last focused, most recent first — so a page can go to the
    /// pane last used for its kind of thing.
    pub recent: Vec<Uuid>,
}

impl Default for Layout {
    fn default() -> Layout {
        Layout::new(Page::Overview)
    }
}

impl Layout {
    pub fn new(page: Page) -> Layout {
        let pane = Pane::new(page);
        let id = pane.id;
        Layout { root: PaneLayout::Pane(pane), focused: id, recent: vec![id] }
    }

    pub fn to_json(&self) -> Value {
        json!({ "root": self.root.to_json(), "focused": uuid_json(&self.focused), "recent": self.recent.iter().map(uuid_json).collect::<Vec<_>>() })
    }

    /// A tree this build cannot read becomes one Overview pane; a focus that names no pane
    /// moves to the first.
    pub fn from_json(value: &Value) -> Layout {
        let fallback = Layout::default();
        let mut layout = Layout {
            root: value.get("root").and_then(PaneLayout::from_json).unwrap_or(fallback.root),
            focused: uuid_from(value.get("focused")).unwrap_or(fallback.focused),
            recent: value
                .get("recent")
                .and_then(Value::as_array)
                .map(|ids| ids.iter().filter_map(|id| uuid_from(Some(id))).collect())
                .unwrap_or_default(),
        };
        layout.normalise();
        layout
    }

    pub fn panes(&self) -> Vec<&Pane> {
        self.root.panes()
    }

    pub fn is_split(&self) -> bool {
        self.root.pane_count() > 1
    }

    /// The page the focused pane shows: what the sidebar marks as selected, and what the
    /// commands act on.
    pub fn focused_page(&self) -> Page {
        self.root.pane(self.focused).or_else(|| self.panes().first().copied()).map(|pane| pane.page.clone()).unwrap_or(Page::Overview)
    }

    /// Whether any pane shows a page for which `predicate` holds.
    pub fn is_showing(&self, predicate: impl Fn(&Page) -> bool) -> bool {
        self.panes().iter().any(|pane| predicate(&pane.page))
    }

    pub fn pane_showing(&self, page: &Page) -> Option<Uuid> {
        self.panes().iter().find(|pane| &pane.page == page).map(|pane| pane.id)
    }

    /// The pane with a tab for `page`: the one showing it, else the first holding it.
    pub fn pane_holding(&self, page: &Page) -> Option<Uuid> {
        self.pane_showing(page).or_else(|| self.panes().iter().find(|pane| pane.tabs.contains(page)).map(|pane| pane.id))
    }

    /// The pane last focused among those showing a page of `family`, if any.
    pub fn recent_pane(&self, family: Family) -> Option<Uuid> {
        self.recent
            .iter()
            .copied()
            .find(|id| self.root.pane(*id).is_some_and(|pane| pane.page.family() == family))
            .or_else(|| self.panes().iter().find(|pane| pane.page.family() == family).map(|pane| pane.id))
    }

    pub fn focus(&mut self, id: Uuid) {
        if !self.root.contains(id) {
            return;
        }
        self.focused = id;
        self.recent.retain(|other| *other != id);
        self.recent.insert(0, id);
    }

    fn update(&mut self, id: Uuid, mut change: impl FnMut(&mut Pane)) {
        self.root = self.root.updating_pane(id, &mut change);
    }

    /// Shows `page` in the pane `id` — its tab, or a new one (see `Pane::open`).
    pub fn open(&mut self, page: &Page, id: Uuid, preview: bool, at: Option<usize>) {
        self.update(id, |pane| pane.open(page.clone(), preview, at));
    }

    /// The pane `id` shows its tab for `page` (which it must hold).
    pub fn activate(&mut self, page: &Page, id: Uuid) {
        self.update(id, |pane| {
            if pane.tabs.contains(page) {
                pane.page = page.clone();
            }
        });
    }

    pub fn pin(&mut self, page: &Page, id: Uuid) {
        self.update(id, |pane| pane.pin(page));
    }

    /// Replaces the tab for `old` in the pane `id` with `page`, in its place — how a running
    /// thing's face (Agent · Terminal · Shell) changes without adding a tab of its own.
    pub fn replace(&mut self, old: &Page, page: &Page, id: Uuid) {
        self.update(id, |pane| {
            if pane.tabs.contains(page) && page != old {
                pane.close(old);
                pane.page = page.clone();
                return;
            }
            match pane.index_of(old) {
                Some(slot) => pane.tabs[slot] = page.clone(),
                None => pane.tabs.push(page.clone()),
            }
            if pane.preview.as_ref() == Some(old) {
                pane.preview = None;
            }
            pane.page = page.clone();
        });
    }

    /// Takes the tab for `page` out of the pane `id`. The pane's last tab closing closes the
    /// pane when there are others, and leaves the Overview when it is the only one. Returns
    /// whether the pane closed.
    pub fn close_tab(&mut self, page: &Page, id: Uuid) -> bool {
        let Some(count) = self.root.pane(id).filter(|pane| pane.tabs.contains(page)).map(|pane| pane.tabs.len()) else { return false };
        if count > 1 {
            self.update(id, |pane| {
                pane.close(page);
            });
            return false;
        }
        if self.is_split() && self.close(id) {
            return true;
        }
        self.update(id, |pane| {
            (pane.tabs, pane.page, pane.preview) = (vec![Page::Overview], Page::Overview, None);
        });
        false
    }

    /// Keeps only the tabs of pane `id` for which `keep` holds; what is closed goes as
    /// `close_tab` would take it.
    pub fn keep_tabs(&mut self, id: Uuid, keep: impl Fn(&Page) -> bool) {
        let Some(tabs) = self.root.pane(id).map(|pane| pane.tabs.clone()) else { return };
        for tab in tabs.iter().filter(|tab| !keep(tab)) {
            self.close_tab(tab, id);
        }
    }

    pub fn map_pages(&mut self, transform: impl Fn(&Page) -> Page) {
        self.root = self.root.map_pages(&transform);
    }

    /// Divides `id`, the new pane showing `page` after it (or before it), and focuses the new pane.
    pub fn split(&mut self, id: Uuid, axis: Axis, page: &Page, before: bool) -> Uuid {
        let pane = Pane::new(page.clone());
        self.root = self.root.splitting(id, axis, &pane, before);
        self.focus(pane.id);
        pane.id
    }

    /// Closes `id`; the focus, if it was there, goes to the pane used most recently before it.
    /// The last pane cannot close.
    pub fn close(&mut self, id: Uuid) -> bool {
        if !self.is_split() {
            return false;
        }
        let Some(next) = self.root.removing(id) else { return false };
        self.root = next;
        self.normalise();
        true
    }

    /// A divider was dragged: the split's children divide its space anew.
    pub fn set_shares(&mut self, shares: &[f64], split: Uuid) {
        self.root = self.root.setting_shares(shares, split);
    }

    /// Keeps `focused` and `recent` naming panes that exist.
    pub fn normalise(&mut self) {
        let ids: Vec<Uuid> = self.panes().iter().map(|pane| pane.id).collect();
        self.recent.retain(|id| ids.contains(id));
        if !ids.contains(&self.focused) {
            self.focused = self.recent.first().or(ids.first()).copied().unwrap_or(self.focused);
        }
        if !self.recent.contains(&self.focused) && ids.contains(&self.focused) {
            self.recent.insert(0, self.focused);
        }
    }

    /// The layout as a relaunch can show it: what does not outlive the app becomes the
    /// Overview, and a layout that would then be nothing but Overviews is one pane.
    pub fn restorable(&self) -> Layout {
        let mut next = self.clone();
        next.map_pages(|page| if page.is_restorable() { page.clone() } else { Page::Overview });
        if next.is_split() && next.panes().iter().all(|pane| pane.tabs == [Page::Overview]) {
            return Layout::default();
        }
        next.normalise();
        next
    }

    /// Applies `change` to a copy and keeps it only if it differs. True when it did: the
    /// caller publishes and saves then, and does neither otherwise — a click into the focused
    /// pane, or a page shown where it already shows, invalidates nothing.
    pub fn change(&mut self, change: impl FnOnce(&mut Layout)) -> bool {
        let mut next = self.clone();
        change(&mut next);
        if next == *self {
            return false;
        }
        *self = next;
        true
    }
}

// MARK: What the app does with a layout

/// One line of a tab's or a pane's menu.
#[derive(Debug, Clone, PartialEq)]
pub enum MenuLine {
    Item { title: &'static str, action: PaneAction, disabled: bool },
    Divider,
}

/// What a menu line does, for whoever shows the menu to carry out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PaneAction {
    CloseTab,
    CloseOtherTabs,
    CloseTabsToTheRight,
    CloseAllTabs,
    KeepOpen,
    SplitTab(Axis),
    SplitPane(Axis),
    ClosePane,
    CloseOtherPanes,
}

impl Layout {
    /// Puts `page` in a pane (see the module's note) and focuses that pane. The page gets a tab
    /// of its own there — after the one showing — unless the pane already has one for it; with
    /// `preview`, it takes the preview tab's place instead (a single click on a file), and the
    /// next preview replaces it in turn until it is kept. `beside` opens to the side: the pane
    /// to the right of the focused one, or a new one split off it.
    ///
    /// A running thing — a terminal, a conversation, a process — is in one pane at most.
    /// Opening it to the side moves it there.
    pub fn display(&mut self, page: &Page, beside: bool, preview: bool) {
        if beside {
            let elsewhere = (page.family() == Family::Live).then(|| self.pane_holding(page)).flatten();
            if let Some(next) = self.root.pane_right_of(self.focused) {
                if let Some(elsewhere) = elsewhere.filter(|pane| *pane != next) {
                    self.close_tab(page, elsewhere);
                }
                self.open(page, next, preview, None);
                self.focus(next);
            } else {
                let new = self.split(self.focused, Axis::Horizontal, page, false);
                if preview {
                    self.update(new, |pane| pane.preview = Some(page.clone()));
                }
                if let Some(elsewhere) = elsewhere {
                    self.close_tab(page, elsewhere);
                }
                self.focus(new);
            }
        } else if let Some(holder) = self.pane_holding(page) {
            self.activate(page, holder);
            if !preview {
                self.pin(page, holder);
            }
            self.focus(holder);
        } else {
            let target = if self.focused_page().family() == page.family() {
                self.focused
            } else {
                self.recent_pane(page.family()).unwrap_or(self.focused)
            };
            self.open(page, target, preview, None);
            self.focus(target);
        }
    }

    /// One face of a running thing (Agent · Terminal · Shell) in place of another, in the pane
    /// `pane`: the tab changes what it shows rather than a second tab opening beside it. Shown
    /// in another pane already, or with no pane to change, it goes there as a click would.
    pub fn show_face(&mut self, page: &Page, replacing: &Page, pane: Option<Uuid>) {
        let Some(pane) = pane.filter(|id| self.root.contains(*id) && page != replacing) else { return self.display(page, false, false) };
        if self.pane_holding(page).is_some_and(|holder| holder != pane) {
            return self.display(page, false, false);
        }
        self.replace(replacing, page, pane);
        self.focus(pane);
    }

    fn pane_or_focused(&self, id: Option<Uuid>) -> Uuid {
        id.filter(|id| self.root.contains(*id)).unwrap_or(self.focused)
    }

    /// Divides a pane (the focused one when `id` is `None`). The new pane shows the same
    /// document when the pane shows one; a terminal cannot show twice, so beside a live pane
    /// the new pane shows the document last looked at, else the Overview.
    pub fn split_pane(&mut self, id: Option<Uuid>, axis: Axis) -> Uuid {
        let target = self.pane_or_focused(id);
        let current = self.root.pane(target).map(|pane| pane.page.clone()).unwrap_or(Page::Overview);
        let page = if current.family() == Family::Document {
            current
        } else {
            self.recent_pane(Family::Document)
                .and_then(|recent| self.root.pane(recent))
                .map(|pane| pane.page.clone())
                .unwrap_or(Page::Overview)
        };
        self.split(target, axis, &page, false)
    }

    /// Closes a pane (the focused one when `id` is `None`); the last pane stays. What the pane
    /// showed is not stopped: a terminal keeps running and is a click away in the sidebar.
    pub fn close_pane(&mut self, id: Option<Uuid>) -> bool {
        self.close(id.unwrap_or(self.focused))
    }

    pub fn close_other_panes(&mut self, id: Option<Uuid>) {
        let keep = self.pane_or_focused(id);
        let others: Vec<Uuid> = self.panes().iter().map(|pane| pane.id).filter(|other| *other != keep).collect();
        for other in others {
            self.close(other);
        }
        self.focus(keep);
    }

    /// ⌥⌘] and ⌥⌘[: the next or previous pane in reading order, around the ends.
    pub fn focus_offset(&mut self, offset: i64) {
        let order: Vec<Uuid> = self.panes().iter().map(|pane| pane.id).collect();
        let Some(index) = order.iter().position(|id| *id == self.focused).filter(|_| order.len() > 1) else { return };
        self.focus(order[(index as i64 + offset).rem_euclid(order.len() as i64) as usize]);
    }

    /// A click on a tab: it shows, and its pane is focused.
    pub fn activate_tab(&mut self, page: &Page, pane: Uuid) {
        self.activate(page, pane);
        self.focus(pane);
    }

    /// The preview is kept wherever it is: typed into, a file is no longer a glance.
    pub fn pin_page(&mut self, page: &Page) {
        let holders: Vec<Uuid> = self.panes().iter().filter(|pane| pane.preview.as_ref() == Some(page)).map(|pane| pane.id).collect();
        for holder in holders {
            self.pin(page, holder);
        }
    }

    /// Closes a tab in `pane` (the focused pane when `None` or gone). What it showed is not
    /// stopped, and a pane whose last tab closes goes (the only pane shows the Overview).
    pub fn close_tab_in(&mut self, page: &Page, pane: Option<Uuid>) -> bool {
        self.close_tab(page, self.pane_or_focused(pane))
    }

    /// ⌘W: the focused pane's tab showing.
    pub fn close_focused_tab(&mut self) -> bool {
        self.close_tab(&self.focused_page(), self.focused)
    }

    pub fn close_other_tabs(&mut self, page: &Page, pane: Uuid) {
        self.keep_tabs(pane, |tab| tab == page);
        self.activate(page, pane);
        self.focus(pane);
    }

    pub fn close_tabs_to_the_right(&mut self, page: &Page, pane: Uuid) {
        let Some(tabs) = self.root.pane(pane).map(|p| p.tabs.clone()) else { return };
        let Some(index) = tabs.iter().position(|tab| tab == page) else { return };
        self.keep_tabs(pane, |tab| !tabs[index + 1..].contains(tab));
    }

    pub fn close_all_tabs(&mut self, pane: Uuid) {
        let Some(tabs) = self.root.pane(pane).map(|p| p.tabs.clone()) else { return };
        for tab in &tabs {
            self.close_tab(tab, pane);
        }
    }

    /// ⌥⌘→ and ⌥⌘←: the next or previous tab of the focused pane, around the ends.
    pub fn select_tab(&mut self, offset: i64) {
        let Some(pane) = self.root.pane(self.focused).filter(|pane| pane.tabs.len() > 1) else { return };
        let Some(index) = pane.index_of(&pane.page) else { return };
        let (next, id) = (pane.tabs[(index as i64 + offset).rem_euclid(pane.tabs.len() as i64) as usize].clone(), pane.id);
        self.activate_tab(&next, id);
    }

    /// A tab's Split Right / Split Down: the page in a new pane beside its own. A document
    /// shows in both, as an editor's split does; a running thing moves, since it can be in one
    /// place — and so cannot be split off when it is its pane's only tab.
    pub fn split_tab(&mut self, page: &Page, pane: Uuid, axis: Axis) {
        let Some(count) = self.root.pane(pane).map(|p| p.tabs.len()) else { return };
        let moves = page.family() == Family::Live;
        if moves && count <= 1 {
            return;
        }
        self.split(pane, axis, page, false);
        if moves {
            self.close_tab(page, pane);
        }
    }

    /// The menu behind a tab's right-click, less its Finder lines, which are the window's.
    /// Does what a line of a tab's menu says, for the tab `page` in `pane`.
    pub fn perform(&mut self, action: PaneAction, page: &Page, pane: Uuid) {
        match action {
            PaneAction::CloseTab => {
                self.close_tab_in(page, Some(pane));
            }
            PaneAction::CloseOtherTabs => self.close_other_tabs(page, pane),
            PaneAction::CloseTabsToTheRight => self.close_tabs_to_the_right(page, pane),
            PaneAction::CloseAllTabs => self.close_all_tabs(pane),
            PaneAction::KeepOpen => self.pin(page, pane),
            PaneAction::SplitTab(axis) => self.split_tab(page, pane, axis),
            PaneAction::SplitPane(axis) => {
                self.split_pane(Some(pane), axis);
            }
            PaneAction::ClosePane => {
                self.close_pane(Some(pane));
            }
            PaneAction::CloseOtherPanes => self.close_other_panes(Some(pane)),
        }
    }

    pub fn tab_menu(&self, page: &Page, pane: Uuid) -> Vec<MenuLine> {
        let Some(pane) = self.root.pane(pane) else { return Vec::new() };
        let index = pane.index_of(page).unwrap_or(0);
        let item = |title, action, disabled| MenuLine::Item { title, action, disabled };
        let mut out = vec![
            item("Close", PaneAction::CloseTab, false),
            item("Close Others", PaneAction::CloseOtherTabs, pane.tabs.len() < 2),
            item("Close to the Right", PaneAction::CloseTabsToTheRight, index + 1 >= pane.tabs.len()),
            item("Close All", PaneAction::CloseAllTabs, false),
        ];
        if pane.preview.as_ref() == Some(page) {
            out.extend([MenuLine::Divider, item("Keep Open", PaneAction::KeepOpen, false)]);
        }
        let movable = page.family() != Family::Live || pane.tabs.len() > 1;
        out.extend([
            MenuLine::Divider,
            item("Split Right", PaneAction::SplitTab(Axis::Horizontal), !movable),
            item("Split Down", PaneAction::SplitTab(Axis::Vertical), !movable),
        ]);
        out
    }

    /// The menu behind a pane's "…" at the end of its tab strip.
    pub fn pane_menu(&self) -> Vec<MenuLine> {
        let alone = !self.is_split();
        let item = |title, action, disabled| MenuLine::Item { title, action, disabled };
        vec![
            item("Split Right", PaneAction::SplitPane(Axis::Horizontal), false),
            item("Split Down", PaneAction::SplitPane(Axis::Vertical), false),
            MenuLine::Divider,
            item("Close All Tabs", PaneAction::CloseAllTabs, false),
            item("Close Pane", PaneAction::ClosePane, alone),
            item("Close Other Panes", PaneAction::CloseOtherPanes, alone),
        ]
    }

    /// The repository the sidebar's commit box is for: the focused pane's Changes page, else
    /// the one Changes page on screen — never a guess between two repositories. With no diff
    /// open, the one repository in `unfolded` — those whose changed files are unfolded and
    /// that have some — as an editor's source-control view keeps its commit box over its list.
    pub fn commit_footer_path(&self, unfolded: &[String]) -> Option<String> {
        if let Page::Changes { path } = self.focused_page() {
            return Some(path);
        }
        let showing: Vec<&str> = self
            .panes()
            .iter()
            .filter_map(|pane| if let Page::Changes { path } = &pane.page { Some(path.as_str()) } else { None })
            .collect();
        match showing.len() {
            1 => Some(showing[0].to_string()),
            0 => (unfolded.len() == 1).then(|| unfolded[0].clone()),
            _ => None,
        }
    }

    /// A drag let go over a pane. On its tab strip, the page becomes a tab there, where it was
    /// let go (a tab dragged along its own strip moves); on the middle of the pane, a tab of
    /// that pane; on an edge, the pane splits and the page takes the new half. A tab dragged
    /// from another pane leaves it (a pane left with no tabs closes), and a running thing
    /// dragged from the sidebar leaves the pane it was in — it can be in one place — while a
    /// document may be open in two. False when the drop does nothing.
    pub fn drop_page(&mut self, payload: &DragPayload, target: Uuid, zone: DropZone) -> bool {
        if !self.root.contains(target) {
            return false;
        }
        let page = &payload.page;
        let source = payload.source_pane.filter(|id| self.root.contains(*id));
        let alone = source.and_then(|id| self.root.pane(id)).is_some_and(|pane| pane.tabs.len() == 1);
        // A pane's only tab onto its own pane: there is nowhere for it to go.
        if source == Some(target) && (alone || zone == DropZone::Center) {
            return false;
        }
        let elsewhere = source.or_else(|| (page.family() == Family::Live).then(|| self.pane_holding(page)).flatten());
        match zone {
            DropZone::Tab(index) => {
                self.open(page, target, false, Some(index));
                if let Some(elsewhere) = elsewhere.filter(|pane| *pane != target) {
                    self.close_tab(page, elsewhere);
                }
                self.pin(page, target);
                self.focus(target);
            }
            DropZone::Center => {
                self.open(page, target, false, None);
                self.pin(page, target);
                if let Some(elsewhere) = elsewhere.filter(|pane| *pane != target) {
                    self.close_tab(page, elsewhere);
                }
                self.focus(target);
            }
            DropZone::Left | DropZone::Right | DropZone::Top | DropZone::Bottom => {
                let Some(axis) = zone.split_axis() else { return false };
                let new = self.split(target, axis, page, zone.before());
                if let Some(elsewhere) = elsewhere.filter(|pane| *pane != new) {
                    self.close_tab(page, elsewhere);
                }
                if self.root.contains(new) {
                    self.focus(new);
                }
            }
        }
        true
    }
}

// MARK: Dragging a page into a pane

/// A changed file's row, dragged: which file, which side, so the diff the row stands for is
/// the one that opens.
#[derive(Debug, Clone, PartialEq)]
pub struct ChangeRef {
    pub worktree_path: String,
    pub path: String,
    pub side: DiffSide,
}

/// What a drag carries: the page, the diff it stands for when it is a changed file's row, and
/// the pane it came from when a tab was dragged (then the drop is a move). The drag never
/// leaves the app, so this is a value handed across, not bytes on a pasteboard.
#[derive(Debug, Clone, PartialEq)]
pub struct DragPayload {
    pub page: Page,
    pub change: Option<ChangeRef>,
    pub source_pane: Option<Uuid>,
}

impl DragPayload {
    pub fn of(page: Page) -> DragPayload {
        DragPayload { page, change: None, source_pane: None }
    }

    pub fn from_pane(page: Page, pane: Uuid) -> DragPayload {
        DragPayload { page, change: None, source_pane: Some(pane) }
    }
}

/// Where in a pane a drag is: its middle (the page becomes a tab there) or one of its edges
/// (the pane splits, the page in the new half).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DropZone {
    Center,
    Left,
    Right,
    Top,
    Bottom,
    /// On the pane's tab strip, before the tab at this index (the strip's count: after the last).
    Tab(usize),
}

impl DropZone {
    /// The zone a point falls in: the outer quarter on each side is an edge, the rest the
    /// middle; in a corner, the nearer edge.
    pub fn at(x: f64, y: f64, width: f64, height: f64) -> DropZone {
        if width <= 0.0 || height <= 0.0 {
            return DropZone::Center;
        }
        let (x, y) = (x / width, y / height);
        let (to_side, to_end) = (x.min(1.0 - x), y.min(1.0 - y));
        if to_side >= 0.25 && to_end >= 0.25 {
            DropZone::Center
        } else if to_side <= to_end {
            if x < 0.5 {
                DropZone::Left
            } else {
                DropZone::Right
            }
        } else if y < 0.5 {
            DropZone::Top
        } else {
            DropZone::Bottom
        }
    }

    /// How the pane splits for a drop here; `None` for the middle and the strip.
    pub fn split_axis(self) -> Option<Axis> {
        match self {
            DropZone::Center | DropZone::Tab(_) => None,
            DropZone::Left | DropZone::Right => Some(Axis::Horizontal),
            DropZone::Top | DropZone::Bottom => Some(Axis::Vertical),
        }
    }

    /// Whether the new pane goes before the one dropped on.
    pub fn before(self) -> bool {
        matches!(self, DropZone::Left | DropZone::Top)
    }

    /// The part of the pane the drop would take, for the highlight while the drag is over it.
    pub fn rect(self, width: f64, height: f64) -> Rect {
        match self {
            DropZone::Center => Rect::new(6.0, 6.0, width - 12.0, height - 12.0),
            DropZone::Tab(_) => Rect::new(0.0, 0.0, 0.0, 0.0),
            DropZone::Left => Rect::new(0.0, 0.0, width / 2.0, height),
            DropZone::Right => Rect::new(width / 2.0, 0.0, width / 2.0, height),
            DropZone::Top => Rect::new(0.0, 0.0, width, height / 2.0),
            DropZone::Bottom => Rect::new(0.0, height / 2.0, width, height / 2.0),
        }
    }
}

// MARK: Dividing space

#[derive(Debug, Clone, PartialEq)]
pub struct PanePlacement {
    pub pane: Pane,
    pub rect: Rect,
    /// Set for the first pane placed: it is drawn under one identity across layouts
    /// (`Geometry::FIRST_PANE_KEY`), so the tab's first pane is never rebuilt by a split.
    pub is_first: bool,
}

impl PanePlacement {
    pub fn stable_key(&self) -> Uuid {
        if self.is_first {
            Geometry::FIRST_PANE_KEY
        } else {
            self.pane.id
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DividerPlacement {
    pub split: Uuid,
    /// Between the split's children `index` and `index + 1`.
    pub index: usize,
    pub axis: Axis,
    pub rect: Rect,
    /// The split's span along its axis less its dividers: what its shares divide.
    pub room: f64,
    /// The split's shares as kept, where a drag starts from.
    pub shares: Vec<f64>,
}

/// Where every pane and divider of a layout lies within a rect: the tree resolved to frames,
/// so the panes are drawn as one flat list keyed by pane id. A pane then keeps its view, its
/// scroll position and its terminal's host when a neighbour is split off or closed, because
/// only its frame changes — the tree is geometry, not view structure.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Geometry {
    pub panes: Vec<PanePlacement>,
    pub dividers: Vec<DividerPlacement>,
}

impl Geometry {
    pub const FIRST_PANE_KEY: Uuid = Uuid::from_u128(0xF157);

    /// `overrides` are the shares of splits being dragged, by split id, in place of the kept ones.
    pub fn resolve(node: &PaneLayout, rect: Rect, minimum: f64, divider_width: f64, overrides: &HashMap<Uuid, Vec<f64>>) -> Geometry {
        let mut out = Geometry::default();
        out.place(node, rect, minimum, divider_width, overrides);
        out
    }

    fn place(&mut self, node: &PaneLayout, rect: Rect, minimum: f64, divider_width: f64, overrides: &HashMap<Uuid, Vec<f64>>) {
        match node {
            PaneLayout::Pane(pane) => self.panes.push(PanePlacement { pane: pane.clone(), rect, is_first: self.panes.is_empty() }),
            PaneLayout::Split { id, axis, children, shares } => {
                let current = overrides.get(id).filter(|dragged| dragged.len() == shares.len()).unwrap_or(shares);
                let horizontal = *axis == Axis::Horizontal;
                let along = if horizontal { rect.width } else { rect.height };
                let room = (along - divider_width * children.len().saturating_sub(1) as f64).max(0.0);
                let sizes = split_math::sizes(current, room, minimum);
                let mut cursor = if horizontal { rect.x } else { rect.y };
                for (index, child) in children.iter().enumerate() {
                    let size = sizes[index];
                    let child_rect =
                        if horizontal { Rect::new(cursor, rect.y, size, rect.height) } else { Rect::new(rect.x, cursor, rect.width, size) };
                    self.place(child, child_rect, minimum, divider_width, overrides);
                    cursor += size;
                    if index + 1 < children.len() {
                        let divider = if horizontal {
                            Rect::new(cursor, rect.y, divider_width, rect.height)
                        } else {
                            Rect::new(rect.x, cursor, rect.width, divider_width)
                        };
                        self.dividers.push(DividerPlacement {
                            split: *id,
                            index,
                            axis: *axis,
                            rect: divider,
                            room,
                            shares: shares.clone(),
                        });
                        cursor += divider_width;
                    }
                }
            }
        }
    }
}

/// The arithmetic of a split: shares to sizes, and a divider's drag back to shares.
pub mod split_math {
    /// How much of `total` each child gets for its share, none under `minimum` while the total
    /// allows it; when it does not, the space is divided evenly.
    pub fn sizes(shares: &[f64], total: f64, minimum: f64) -> Vec<f64> {
        let count = shares.len();
        if count == 0 {
            return Vec::new();
        }
        if !total.is_finite() || total <= 0.0 {
            return vec![0.0; count];
        }
        if total < minimum * count as f64 {
            return vec![total / count as f64; count];
        }
        let sum: f64 = shares.iter().sum();
        let weights: Vec<f64> = if sum > 0.0 { shares.iter().map(|s| s.max(0.0) / sum).collect() } else { vec![1.0 / count as f64; count] };
        let mut sizes: Vec<f64> = weights.iter().map(|w| w * total).collect();
        let mut pinned = vec![false; count];
        // Lift what fell under the minimum and share what is left among the rest by weight;
        // that can push another under, so go round again — at most once per child.
        for _ in 0..count {
            let under: Vec<usize> = (0..count).filter(|i| !pinned[*i] && sizes[*i] < minimum).collect();
            if under.is_empty() {
                break;
            }
            under.iter().for_each(|i| pinned[*i] = true);
            let free: Vec<usize> = (0..count).filter(|i| !pinned[*i]).collect();
            let room = total - minimum * (count - free.len()) as f64;
            let free_weight: f64 = free.iter().map(|i| weights[*i]).sum();
            for i in 0..count {
                if pinned[i] {
                    sizes[i] = minimum;
                } else {
                    sizes[i] = if free_weight > 0.0 { weights[i] / free_weight * room } else { room / free.len() as f64 };
                }
            }
        }
        sizes
    }

    /// The shares after the divider between children `index` and `index + 1` moves `delta`
    /// points: what one gains the other loses, neither under `minimum`.
    pub fn dragged(shares: &[f64], index: usize, delta: f64, total: f64, minimum: f64) -> Vec<f64> {
        if index + 1 >= shares.len() || total <= 0.0 {
            return shares.to_vec();
        }
        let mut sizes = sizes(shares, total, minimum);
        let pair = sizes[index] + sizes[index + 1];
        let floor = minimum.min(pair / 2.0);
        let first = (sizes[index] + delta).max(floor).min(pair - floor);
        sizes[index] = first;
        sizes[index + 1] = pair - first;
        sizes.iter().map(|size| size / total).collect()
    }
}

// MARK: The tab strip in the state file

/// The Workbench tabs open across the top, the one showing, and each one's panes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tabs {
    pub open: Vec<Target>,
    /// `None`: the All tab.
    pub active: Option<Target>,
    pub layouts: Vec<(Target, Layout)>,
}

impl Tabs {
    fn records(value: Option<&Value>) -> Option<Vec<(Target, Layout)>> {
        Some(
            value?
                .as_array()?
                .iter()
                .filter_map(|record| Some((Target::from_json(record.get("target")?)?, Layout::from_json(record.get("layout")?))))
                .collect(),
        )
    }

    fn targets(value: Option<&Value>) -> Option<Vec<Target>> {
        Some(value?.as_array()?.iter().filter_map(Target::from_json).collect())
    }

    /// Out of the state file's top-level keys. The new keys (`tabs`, `activeTab`, `tabLayouts`)
    /// carry every kind of tab and win when present; a file from before spaces has only the
    /// old ones.
    pub fn from_state(extra: &serde_json::Map<String, Value>) -> Tabs {
        match Tabs::targets(extra.get("tabs")) {
            Some(open) => Tabs {
                open,
                active: extra.get("activeTab").and_then(Target::from_json),
                layouts: Tabs::records(extra.get("tabLayouts")).unwrap_or_default(),
            },
            None => Tabs {
                open: Tabs::targets(extra.get("openWorkbenches")).unwrap_or_default(),
                active: extra.get("activeWorkbench").and_then(Target::from_json),
                layouts: Tabs::records(extra.get("workbenchLayouts")).unwrap_or_default(),
            },
        }
    }

    /// Into the state file's keys. The old keys carry only what a build from before spaces can
    /// read: it cannot decode a space's tab, and a failed decode there is the whole file —
    /// projects and pods with it — so a downgrade must never meet one. The new keys carry
    /// everything. Only an open tab's layout is written.
    pub fn write_into(&self, extra: &mut serde_json::Map<String, Value>) {
        let records = |legacy: bool| -> Value {
            self.open
                .iter()
                .filter(|tab| !legacy || tab.is_legacy_readable())
                .filter_map(|tab| self.layouts.iter().find(|(target, _)| target == tab))
                .map(|(target, layout)| json!({ "target": target.to_json(), "layout": layout.to_json() }))
                .collect()
        };
        let mut put = |key: &str, value: Option<Value>| match value {
            Some(value) => extra.insert(key.to_string(), value),
            None => extra.remove(key),
        };
        put("openWorkbenches", Some(self.open.iter().filter(|tab| tab.is_legacy_readable()).map(Target::to_json).collect()));
        put("activeWorkbench", self.active.as_ref().filter(|tab| tab.is_legacy_readable()).map(Target::to_json));
        put("workbenchLayouts", Some(records(true)));
        put("tabs", Some(self.open.iter().map(Target::to_json).collect()));
        put("activeTab", self.active.as_ref().map(Target::to_json));
        put("tabLayouts", Some(records(false)));
    }

    /// The tabs as a relaunch shows them: each layout without what died with the app.
    pub fn restorable(&self) -> Tabs {
        Tabs {
            open: self.open.clone(),
            active: self.active.clone(),
            layouts: self.layouts.iter().map(|(target, layout)| (target.clone(), layout.restorable())).collect(),
        }
    }

    /// Replaces every page for which `transform` gives another in every tab's layout: a closed
    /// terminal's page goes, a session's page follows the session under its new id. True when
    /// any layout changed.
    pub fn replace_pages(&mut self, transform: impl Fn(&Page) -> Page) -> bool {
        let mut changed = false;
        for (_, layout) in &mut self.layouts {
            changed |= layout.change(|layout| layout.map_pages(&transform));
        }
        changed
    }
}

impl crate::Engine {
    /// The tab strip as the state file has it.
    pub fn tabs(&self) -> Tabs {
        Tabs::from_state(&self.state.extra)
    }

    /// Keeps the tab strip, saving only when it differs from what is kept.
    pub fn set_tabs(&mut self, tabs: &Tabs) -> bool {
        let mut next = self.state.extra.clone();
        tabs.write_into(&mut next);
        if next == self.state.extra {
            return false;
        }
        self.state.extra = next;
        self.save_quietly();
        true
    }
}

#[cfg(test)]
mod tests;

//! Docked apps: any app on the Mac, chosen in Settings → Docked Apps, sharing one tab with a
//! Dock-like row across the top.
//!
//! Docking is not embedding: macOS has no way to put another process's window inside this one.
//! What the tab does is keep the app's *own* window exactly over the tab's content area,
//! following every move and resize of this window. This module is the part of that with no
//! window in it: which apps are docked and which shows, how the area is divided among them (a
//! tree of splits), where each pane and divider lands, where a dragged icon would drop, and the
//! arithmetic that turns the area into the window server's coordinates. The controller that
//! moves the windows is the window stage's.

use crate::windows::Rect;
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use uuid::Uuid;

/// A desktop app docked into the window.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Entry {
    /// The app's bundle identifier, which is how it is found again: it survives a rename or a
    /// move (the Codex app is `ChatGPT.app` on disk on one Mac). `None` for the rare app
    /// without one, which is then known by its path alone.
    pub bundle_id: Option<String>,
    /// As it was called when chosen: the bundle's display name, else its file name.
    pub name: String,
    /// Where it was when chosen; what is tried first, and the fallback when the identifier
    /// finds nothing.
    pub path: String,
}

impl Entry {
    pub fn new(bundle_id: Option<&str>, name: &str, path: &str) -> Entry {
        Entry { bundle_id: bundle_id.map(str::to_string), name: name.to_string(), path: path.to_string() }
    }

    pub fn id(&self) -> &str {
        self.bundle_id.as_deref().unwrap_or(&self.path)
    }

    /// Reads a bundle on disk; `None` when the path holds no app. Disk work: never from a view.
    pub fn from_bundle(path: &str) -> Option<Entry> {
        let path = path.trim_end_matches('/');
        let file = path.rsplit('/').next()?;
        let stem = file.strip_suffix(".app")?;
        let info = std::fs::read(format!("{path}/Contents/Info.plist")).ok()?;
        let key = |name: &str| plist_string(&info, path, name).filter(|value| !value.is_empty());
        let name = key("CFBundleDisplayName").or_else(|| key("CFBundleName")).unwrap_or_else(|| stem.to_string());
        Some(Entry { bundle_id: key("CFBundleIdentifier"), name, path: path.to_string() })
    }

    pub fn to_json(&self) -> Value {
        let mut out = Map::new();
        if let Some(bundle_id) = &self.bundle_id {
            out.insert("bundleID".into(), json!(bundle_id));
        }
        out.insert("name".into(), json!(self.name));
        out.insert("path".into(), json!(self.path));
        Value::Object(out)
    }

    pub fn from_json(value: &Value) -> Option<Entry> {
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
        Some(Entry { bundle_id: text("bundleID"), name: text("name")?, path: text("path")? })
    }
}

/// One string of an `Info.plist`: read from the XML when the file is XML, else asked of
/// `plutil`, which reads the binary form (most apps ship that).
fn plist_string(data: &[u8], bundle: &str, key: &str) -> Option<String> {
    if data.starts_with(b"bplist") {
        let output = std::process::Command::new("/usr/bin/plutil")
            .args(["-extract", key, "raw", "-o", "-", &format!("{bundle}/Contents/Info.plist")])
            .output()
            .ok()?;
        return output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim_end_matches('\n').to_string());
    }
    let text = String::from_utf8_lossy(data);
    let after = &text[text.find(&format!("<key>{key}</key>"))? + key.len() + 11..];
    let start = after.find("<string>")? + 8;
    // The value must be the very next element, not some later key's.
    if !after[..start - 8].trim().is_empty() {
        return None;
    }
    let end = after[start..].find("</string>")?;
    Some(after[start..start + end].replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">"))
}

// MARK: The layout

/// Where a pane or a split is in the tree: the choices from the root, 0 the first part and 1
/// the second. Empty for the root.
pub type Path = Vec<usize>;

/// How the docked area is divided among the docked apps: one app, or a split — side by side or
/// stacked — of two layouts, each divided again if wanted. A leaf holds an app's id, or nothing
/// (an empty pane waiting for a drop).
#[derive(Debug, Clone, PartialEq)]
pub enum Layout {
    App(Option<String>),
    Split(Box<Split>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Split {
    /// Stacked (one above the other) rather than side by side.
    pub stacked: bool,
    /// The first part's share.
    pub ratio: f64,
    pub first: Layout,
    pub second: Layout,
}

/// Which edge of a pane an app was dropped on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

/// Where a dragged icon would land: the pane under it, and which edge — or its middle (`None`),
/// which replaces the pane's app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drop {
    pub path: Path,
    pub edge: Option<Edge>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pane {
    pub path: Path,
    pub app: Option<String>,
    pub rect: Rect,
}

/// A divider's rectangle: the hand that drags it lands in the gap between two panes, which is
/// this window's own and reachable under the docked windows.
#[derive(Debug, Clone, PartialEq)]
pub struct Divider {
    pub path: Path,
    pub stacked: bool,
    pub rect: Rect,
}

fn clamped(ratio: f64) -> f64 {
    ratio.clamp(0.15, 0.85)
}

impl Split {
    /// The two parts' rectangles and the seam between them, inside `rect`.
    fn parts(&self, rect: Rect, gap: f64) -> (Rect, Rect, Rect) {
        let ratio = clamped(self.ratio);
        let (mut first, mut second, mut divider) = (rect, rect, rect);
        if self.stacked {
            let height = ((rect.height - gap) * ratio).round();
            first.height = height.max(0.0);
            second.y = rect.y + height + gap;
            second.height = (rect.height - height - gap).max(0.0);
            divider.y = rect.y + height;
            divider.height = gap;
        } else {
            let width = ((rect.width - gap) * ratio).round();
            first.width = width.max(0.0);
            second.x = rect.x + width + gap;
            second.width = (rect.width - width - gap).max(0.0);
            divider.x = rect.x + width;
            divider.width = gap;
        }
        (first, second, divider)
    }
}

impl Layout {
    pub fn app(id: &str) -> Layout {
        Layout::App(Some(id.to_string()))
    }

    pub fn split(stacked: bool, ratio: f64, first: Layout, second: Layout) -> Layout {
        Layout::Split(Box::new(Split { stacked, ratio, first, second }))
    }

    /// Every pane's app in reading order (`None` for an empty pane).
    pub fn leaves(&self) -> Vec<Option<&str>> {
        match self {
            Layout::App(id) => vec![id.as_deref()],
            Layout::Split(split) => [split.first.leaves(), split.second.leaves()].concat(),
        }
    }

    /// The apps placed, in reading order.
    pub fn apps(&self) -> Vec<&str> {
        self.leaves().into_iter().flatten().collect()
    }

    pub fn is_split(&self) -> bool {
        matches!(self, Layout::Split(_))
    }

    /// Whether the outermost split is stacked (one pane above the other); false for one pane.
    pub fn top_level_stacked(&self) -> bool {
        matches!(self, Layout::Split(split) if split.stacked)
    }

    pub fn contains(&self, id: &str) -> bool {
        self.apps().contains(&id)
    }

    fn find(&self, wanted: &dyn Fn(&Option<String>) -> bool) -> Option<Path> {
        match self {
            Layout::App(leaf) => wanted(leaf).then(Vec::new),
            Layout::Split(split) => [&split.first, &split.second].into_iter().enumerate().find_map(|(step, part)| {
                let mut path = vec![step];
                path.extend(part.find(wanted)?);
                Some(path)
            }),
        }
    }

    /// The pane holding `id`, if any.
    pub fn path_of(&self, id: &str) -> Option<Path> {
        self.find(&|leaf| leaf.as_deref() == Some(id))
    }

    /// The first empty pane, if any.
    pub fn first_empty_path(&self) -> Option<Path> {
        self.find(&|leaf| leaf.is_none())
    }

    pub fn at(&self, path: &[usize]) -> Option<&Layout> {
        let Some((step, rest)) = path.split_first() else { return Some(self) };
        let Layout::Split(split) = self else { return None };
        (if *step == 0 { &split.first } else { &split.second }).at(rest)
    }

    /// The tree with the layout at `path` replaced.
    pub fn replacing(&self, path: &[usize], layout: Layout) -> Layout {
        let Some((step, rest)) = path.split_first() else { return layout };
        let Layout::Split(split) = self else { return self.clone() };
        let mut split = split.clone();
        if *step == 0 {
            split.first = split.first.replacing(rest, layout);
        } else {
            split.second = split.second.replacing(rest, layout);
        }
        Layout::Split(split)
    }

    /// Puts `id` into the pane at `path`, taking it out of any other pane first.
    pub fn placing(&self, id: &str, path: &[usize]) -> Layout {
        self.removing(id, false).replacing(path, Layout::app(id))
    }

    /// Splits the pane at `path`: the pane keeps its app on one side and `id` takes the other,
    /// on the `edge` it was dropped at, half each.
    pub fn splitting(&self, path: &[usize], id: &str, edge: Edge) -> Layout {
        let base = self.removing(id, false);
        let Some(pane) = base.at(path).cloned() else { return base };
        let newcomer = Layout::app(id);
        let split = match edge {
            Edge::Left => Layout::split(false, 0.5, newcomer, pane),
            Edge::Right => Layout::split(false, 0.5, pane, newcomer),
            Edge::Top => Layout::split(true, 0.5, newcomer, pane),
            Edge::Bottom => Layout::split(true, 0.5, pane, newcomer),
        };
        base.replacing(path, split)
    }

    /// Takes `id` out. Its pane is emptied — or, `collapsing`, closed, its sibling taking the room.
    pub fn removing(&self, id: &str, collapsing: bool) -> Layout {
        let holds = |part: &Layout| matches!(part, Layout::App(Some(leaf)) if leaf == id);
        match self {
            Layout::App(_) if holds(self) => Layout::App(None),
            Layout::App(_) => self.clone(),
            Layout::Split(split) if collapsing && holds(&split.first) => split.second.clone(),
            Layout::Split(split) if collapsing && holds(&split.second) => split.first.clone(),
            Layout::Split(split) => {
                Layout::split(split.stacked, split.ratio, split.first.removing(id, collapsing), split.second.removing(id, collapsing))
            }
        }
    }

    /// The split at `path` with a new share for its first part, kept between 0.15 and 0.85.
    pub fn with_ratio(&self, ratio: f64, path: &[usize]) -> Layout {
        let Some(Layout::Split(split)) = self.at(path) else { return self.clone() };
        self.replacing(path, Layout::split(split.stacked, clamped(ratio), split.first.clone(), split.second.clone()))
    }

    /// The empty pane at `path` closed, its sibling taking the room.
    pub fn removing_empty_pane(&self, path: &[usize]) -> Layout {
        let Some((last, parent)) = path.split_last() else { return self.clone() };
        let Some(Layout::Split(split)) = self.at(parent) else { return self.clone() };
        let sibling = if *last == 0 { split.second.clone() } else { split.first.clone() };
        self.replacing(parent, sibling)
    }

    /// Only the apps in `ids` stay; the rest are taken out, their panes closed.
    pub fn keeping(&self, ids: &HashSet<String>) -> Layout {
        let gone: Vec<String> = self.apps().into_iter().filter(|id| !ids.contains(*id)).map(str::to_string).collect();
        gone.iter().fold(self.clone(), |layout, id| layout.removing(id, true))
    }

    /// The panes and dividers of the tree laid into `rect`, a `gap` wide seam between any two panes.
    pub fn resolve(&self, rect: Rect, gap: f64) -> (Vec<Pane>, Vec<Divider>) {
        let (mut panes, mut dividers) = (Vec::new(), Vec::new());
        self.resolve_into(rect, gap, Vec::new(), &mut panes, &mut dividers);
        (panes, dividers)
    }

    fn resolve_into(&self, rect: Rect, gap: f64, path: Path, panes: &mut Vec<Pane>, dividers: &mut Vec<Divider>) {
        match self {
            Layout::App(id) => panes.push(Pane { path, app: id.clone(), rect }),
            Layout::Split(split) => {
                let (first, second, divider) = split.parts(rect, gap);
                dividers.push(Divider { path: path.clone(), stacked: split.stacked, rect: divider });
                // Panes in reading order; a split's own divider before those inside it.
                split.first.resolve_into(first, gap, [path.clone(), vec![0]].concat(), panes, dividers);
                split.second.resolve_into(second, gap, [path, vec![1]].concat(), panes, dividers);
            }
        }
    }

    /// The share a divider at `path` would have at `point`, dragged within `rect` — what the
    /// drag writes back with `with_ratio`.
    pub fn ratio_for_divider(&self, path: &[usize], point: (f64, f64), rect: Rect, gap: f64) -> Option<f64> {
        // The split's own rectangle: resolve down to it.
        let mut bounds = rect;
        let mut node = self;
        for step in path {
            let Layout::Split(split) = node else { return None };
            let (first, second, _) = split.parts(bounds, gap);
            // Unclamped at zero, as the drag's arithmetic is: the room is what is left.
            bounds = if *step == 0 { first } else { second };
            node = if *step == 0 { &split.first } else { &split.second };
        }
        let Layout::Split(split) = node else { return None };
        let span = if split.stacked { bounds.height - gap } else { bounds.width - gap };
        if span <= 0.0 {
            return None;
        }
        let along = if split.stacked { point.1 - bounds.y - gap / 2.0 } else { point.0 - bounds.x - gap / 2.0 };
        Some(clamped(along / span))
    }

    /// The stored form: `{"app":{"_0":"id"}}`, `{"app":{}}` for an empty pane,
    /// `{"split":{"_0":{…}}}`.
    pub fn to_json(&self) -> Value {
        match self {
            Layout::App(Some(id)) => json!({ "app": { "_0": id } }),
            Layout::App(None) => json!({ "app": {} }),
            Layout::Split(split) => {
                json!({ "split": { "_0": { "stacked": split.stacked, "ratio": split.ratio, "first": split.first.to_json(), "second": split.second.to_json() } } })
            }
        }
    }

    pub fn from_json(value: &Value) -> Option<Layout> {
        if let Some(app) = value.get("app") {
            return Some(Layout::App(app.get("_0").and_then(Value::as_str).map(str::to_string)));
        }
        let split = value.get("split")?.get("_0")?;
        Some(Layout::split(
            split.get("stacked")?.as_bool()?,
            split.get("ratio")?.as_f64()?,
            Layout::from_json(split.get("first")?)?,
            Layout::from_json(split.get("second")?)?,
        ))
    }
}

/// The zone a drag is over: the pane under the pointer and which part of it — its middle, which
/// replaces, or the nearest edge, which splits. The seam between panes is nobody's.
pub fn zone(point: (f64, f64), panes: &[(Path, Rect)]) -> Option<Drop> {
    let inside = |r: &Rect| point.0 >= r.x && point.0 < r.x + r.width && point.1 >= r.y && point.1 < r.y + r.height;
    let (path, r) = panes.iter().find(|(_, rect)| inside(rect))?;
    let fx = (point.0 - r.x) / r.width.max(1.0);
    let fy = (point.1 - r.y) / r.height.max(1.0);
    let middle = |f: f64| (0.3..=0.7).contains(&f);
    let edge = if middle(fx) && middle(fy) {
        None
    } else if (fx - 0.5).abs() >= (fy - 0.5).abs() {
        Some(if fx < 0.5 { Edge::Left } else { Edge::Right })
    } else {
        Some(if fy < 0.5 { Edge::Top } else { Edge::Bottom })
    };
    Some(Drop { path: path.clone(), edge })
}

/// The part of a pane of `size` a drop on `edge` would take, for the overlay to tint.
pub fn zone_rect(edge: Option<Edge>, size: (f64, f64)) -> Rect {
    let (width, height) = size;
    match edge {
        Some(Edge::Left) => Rect::new(0.0, 0.0, width / 2.0, height),
        Some(Edge::Right) => Rect::new(width / 2.0, 0.0, width / 2.0, height),
        Some(Edge::Top) => Rect::new(0.0, 0.0, width, height / 2.0),
        Some(Edge::Bottom) => Rect::new(0.0, height / 2.0, width, height / 2.0),
        None => Rect::new(0.0, 0.0, width, height),
    }
}

/// The slot a tile would take if let go at `pointer`, or `None` when the pointer is off the row.
/// The row is the band the tiles span, top to bottom, its whole width and beyond: let go over a
/// gap, the + or past either end, the tile goes to the nearest slot, as on the Dock. The slot
/// counts the other tiles whose middle is left of the pointer.
pub fn row_slot(id: &str, pointer: (f64, f64), tiles: &[(&str, Rect)]) -> Option<usize> {
    let top = tiles.iter().map(|(_, rect)| rect.y).reduce(f64::min)?;
    let bottom = tiles.iter().map(|(_, rect)| rect.y + rect.height).reduce(f64::max)?;
    if pointer.1 < top - 8.0 || pointer.1 > bottom + 8.0 {
        return None;
    }
    Some(tiles.iter().filter(|(tile, rect)| *tile != id && rect.x + rect.width / 2.0 < pointer.0).count())
}

/// A layout kept by name, to bring back.
#[derive(Debug, Clone, PartialEq)]
pub struct Preset {
    pub id: Uuid,
    pub name: String,
    pub layout: Layout,
}

// MARK: The settings

/// Which apps are docked, which one the tab is showing, and whether the tab is shown at all.
/// Nothing is docked until an app is chosen: a tab that opens another app is nothing to
/// surprise anyone with.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub apps: Vec<Entry>,
    /// The app the tab shows (`selected` resolves it; the first when none or a removed one).
    pub selected_id: Option<String>,
    /// The tab can be put away without forgetting the apps.
    pub show_tab: bool,
    /// Whether the docked apps' windows are held in the tab's area — following this window and
    /// put back when moved by another hand — or free to go where they are put.
    pub locked: bool,
    /// How the area is divided among the apps showing. A single pane holds the app picked; a
    /// split holds several at once, each in its own pane.
    pub layout: Layout,
    pub presets: Vec<Preset>,
    /// The apps also shown in the top bar, beside the Docked Apps tab — which then folds to its
    /// icon. A click on one there opens the tab on that app.
    pub top_bar: Vec<String>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            apps: Vec::new(),
            selected_id: None,
            show_tab: true,
            locked: true,
            layout: Layout::App(None),
            presets: Vec::new(),
            top_bar: Vec::new(),
        }
    }
}

impl Settings {
    fn knows(&self, id: &str) -> bool {
        self.apps.iter().any(|app| app.id() == id)
    }

    /// Whether the Docked Apps tab is in the bar. With no app yet the page says what it is for
    /// and docks the first one.
    pub fn available(&self) -> bool {
        self.show_tab && crate::platform::DRIVES_WINDOWS
    }

    pub fn selected(&self) -> Option<&Entry> {
        self.apps.iter().find(|app| Some(app.id()) == self.selected_id.as_deref()).or(self.apps.first())
    }

    /// The apps in the top bar, in the row's order; none while the tab is not in the bar.
    pub fn top_bar_apps(&self) -> Vec<&Entry> {
        self.apps.iter().filter(|app| self.available() && self.is_in_top_bar(app.id())).collect()
    }

    pub fn is_in_top_bar(&self, id: &str) -> bool {
        self.top_bar.iter().any(|shown| shown == id)
    }

    pub fn set_in_top_bar(&mut self, id: &str, on: bool) {
        self.top_bar.retain(|shown| shown != id);
        if on && self.knows(id) {
            self.top_bar.push(id.to_string());
        }
    }

    /// The apps showing in the area, in the layout's reading order: the pick alone for a single
    /// pane, the panes' apps for a split.
    pub fn showing(&self) -> Vec<&Entry> {
        let ids: Vec<&str> = if self.layout.is_split() { self.layout.apps() } else { self.selected().map(Entry::id).into_iter().collect() };
        ids.into_iter().filter_map(|id| self.apps.iter().find(|app| app.id() == id)).collect()
    }

    /// The layout as it is laid out: a single pane always holds the pick.
    pub fn effective_layout(&self) -> Layout {
        if self.layout.is_split() {
            return self.layout.clone();
        }
        Layout::App(self.selected().map(|app| app.id().to_string()))
    }

    /// Adds an app (once) and makes it the one showing: adding is asking for it.
    pub fn add(&mut self, entry: Entry) {
        let id = entry.id().to_string();
        if !self.knows(&id) {
            self.apps.push(entry);
        }
        self.select(&id);
    }

    pub fn remove(&mut self, id: &str) {
        self.apps.retain(|app| app.id() != id);
        self.top_bar.retain(|shown| shown != id);
        self.layout = self.layout.removing(id, true);
        if self.selected_id.as_deref() == Some(id) {
            self.selected_id = self.apps.first().map(|app| app.id().to_string());
        }
        self.reconcile();
    }

    /// Picks an app: the one showing in a single pane; in a split, the one in front — placed
    /// into the first empty pane, else into the pane of the app picked before, when it is not
    /// in one.
    pub fn select(&mut self, id: &str) {
        if !self.knows(id) {
            return;
        }
        if self.layout.is_split() && !self.layout.contains(id) {
            let previous = self.selected_id.as_deref().and_then(|previous| self.layout.path_of(previous));
            let path = self.layout.first_empty_path().or(previous).unwrap_or_else(|| vec![0]);
            self.layout = self.layout.placing(id, &path);
        }
        self.selected_id = Some(id.to_string());
    }

    /// Takes a layout on: its apps that are docked here stay in it, the rest are closed.
    pub fn apply(&mut self, layout: &Layout) {
        let known: HashSet<String> = self.apps.iter().map(|app| app.id().to_string()).collect();
        self.layout = layout.keeping(&known);
        self.reconcile();
    }

    /// Keeps the pick and the layout agreed: a single pane shows the app picked, and a split
    /// that holds the pick keeps it; one that does not holds its own apps and the pick is one
    /// of them.
    pub fn reconcile(&mut self) {
        if self.layout.is_split() {
            let first = self.layout.apps().first().map(|id| id.to_string());
            match (&first, &self.selected_id) {
                (None, _) => self.layout = Layout::App(None),
                (Some(_), Some(selected)) if self.layout.contains(selected) => {}
                _ => self.selected_id = first,
            }
        } else {
            self.layout = Layout::App(None);
        }
        if self.selected_id.as_deref().is_some_and(|id| !self.knows(id)) {
            self.selected_id = self.apps.first().map(|app| app.id().to_string());
        }
    }

    fn take(&mut self, id: &str) -> Option<Entry> {
        let index = self.apps.iter().position(|app| app.id() == id)?;
        Some(self.apps.remove(index))
    }

    /// Puts `id` beside `other` in the row — before it, or after it.
    pub fn move_beside(&mut self, id: &str, other: &str, after: bool) {
        if id == other {
            return;
        }
        let Some(moving) = self.take(id) else { return };
        match self.apps.iter().position(|app| app.id() == other) {
            Some(index) => self.apps.insert(if after { index + 1 } else { index }, moving),
            None => self.apps.push(moving),
        }
    }

    /// Puts `id` at `index` among the others — the row's drag, which knows the slot it was let
    /// go in rather than a neighbour.
    pub fn move_to(&mut self, id: &str, index: usize) {
        let Some(moving) = self.take(id) else { return };
        self.apps.insert(index.min(self.apps.len()), moving);
    }

    /// The row's order with `id` moved to `index` among the others, as a drag in progress shows it.
    pub fn order_moving(&self, id: &str, index: usize) -> Vec<String> {
        let mut ids: Vec<String> = self.apps.iter().map(|app| app.id().to_string()).filter(|other| other != id).collect();
        if ids.len() < self.apps.len() {
            ids.insert(index.min(ids.len()), id.to_string());
        }
        ids
    }

    /// A list's reordering: the rows at `source` moved to sit before the row now at `destination`.
    pub fn move_offsets(&mut self, source: &[usize], destination: usize) {
        let moving: Vec<Entry> = source.iter().filter_map(|index| self.apps.get(*index).cloned()).collect();
        let before = source.iter().filter(|index| **index < destination).count();
        let mut index = 0;
        self.apps.retain(|_| {
            index += 1;
            !source.contains(&(index - 1))
        });
        let at = (destination - before.min(destination)).min(self.apps.len());
        self.apps.splice(at..at, moving);
    }

    pub fn to_json(&self) -> Value {
        let mut out = Map::new();
        self.write_into(&mut out);
        Value::Object(out)
    }

    /// Writes its own keys, leaving any other key of the object alone.
    pub fn write_into(&self, out: &mut Map<String, Value>) {
        out.insert("apps".into(), Value::Array(self.apps.iter().map(Entry::to_json).collect()));
        match &self.selected_id {
            Some(id) => out.insert("selectedID".into(), json!(id)),
            None => out.remove("selectedID"),
        };
        out.insert("showTab".into(), json!(self.show_tab));
        out.insert("locked".into(), json!(self.locked));
        out.insert("layout".into(), self.layout.to_json());
        let presets = self
            .presets
            .iter()
            .map(|preset| json!({ "id": preset.id.to_string().to_uppercase(), "name": preset.name, "layout": preset.layout.to_json() }));
        out.insert("presets".into(), Value::Array(presets.collect()));
        out.insert("topBar".into(), json!(self.top_bar));
    }

    /// Every key optional, so an older state file keeps loading; a part that does not read is
    /// its default, never the whole pane lost.
    pub fn from_json(value: &Value) -> Settings {
        let list = |key: &str| value.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
        let flag = |key: &str| value.get(key).and_then(Value::as_bool).unwrap_or(true);
        let apps: Option<Vec<Entry>> = list("apps").iter().map(Entry::from_json).collect();
        let presets: Option<Vec<Preset>> = list("presets")
            .iter()
            .map(|preset| {
                let id = Uuid::parse_str(preset.get("id")?.as_str()?).ok()?;
                Some(Preset { id, name: preset.get("name")?.as_str()?.to_string(), layout: Layout::from_json(preset.get("layout")?)? })
            })
            .collect();
        let mut settings = Settings {
            apps: apps.unwrap_or_default(),
            selected_id: value.get("selectedID").and_then(Value::as_str).map(str::to_string),
            show_tab: flag("showTab"),
            locked: flag("locked"),
            layout: value.get("layout").and_then(Layout::from_json).unwrap_or(Layout::App(None)),
            presets: presets.unwrap_or_default(),
            top_bar: list("topBar").iter().filter_map(|id| id.as_str().map(str::to_string)).collect(),
        };
        settings.reconcile();
        settings
    }
}

// MARK: Where the docked window goes

/// What the docked window stays inside the area by, on every side; the bottom takes two more
/// for the shadow that falls there.
pub const EDGE_INSET: f64 = 4.0;
pub const BOTTOM_INSET: f64 = 6.0;
/// The seam between two panes of a split: a divider the pointer can take hold of lies in it, on
/// this window, where the docked windows do not reach — wide enough that the windows' own
/// resize edges on either side leave the grip clear.
pub const PANE_GAP: f64 = 16.0;

fn cut_to(area: Rect, screen: Option<Rect>) -> Rect {
    let Some(screen) = screen else { return area };
    let x = area.x.max(screen.x);
    let y = area.y.max(screen.y);
    let right = (area.x + area.width).min(screen.x + screen.width);
    let bottom = (area.y + area.height).min(screen.y + screen.height);
    if right - x > 0.0 && bottom - y > 0.0 {
        Rect::new(x, y, right - x, bottom - y)
    } else {
        area
    }
}

/// A window's frame inside its pane: `inset` on every side, `bottom_inset` at the bottom.
/// Rounded to whole points: a window placed on a fraction is drawn blurred.
pub fn inset(pane: Rect, inset: f64, bottom_inset: Option<f64>) -> Rect {
    let x = (pane.x + inset).round();
    let y = (pane.y + inset).round();
    let width = ((pane.x + pane.width - inset).floor() - x).max(0.0);
    let height = ((pane.y + pane.height - bottom_inset.unwrap_or(inset)).floor() - y).max(0.0);
    Rect::new(x, y, width, height)
}

/// What `slot` is told beyond the frames: where in the root the zoom is anchored (the top left
/// of the content, below the window's toolbar when the root reaches under it — the toolbar is
/// the window's own chrome and does not scale), the display the window is on, and the insets.
#[derive(Debug, Clone, Copy, Default)]
pub struct SlotOptions {
    pub anchor: (f64, f64),
    pub screen: Option<Rect>,
    pub inset: f64,
    pub bottom_inset: Option<f64>,
}

/// The docked area in Accessibility coordinates — the window server's: origin at the top left
/// of the primary display, y down — from its frame in the window's root space (in the unzoomed
/// points the window is laid out in), the window's root view on screen (y up, origin at the
/// primary display's bottom left) and that display's height.
///
/// The area is cut to the screen first, because a window hanging a few points off the bottom
/// of the screen would otherwise put the docked window's bottom off-screen, and an app that
/// keeps its windows on-screen then shoves it up. The inset then keeps the docked window that
/// far inside the area on every side, so a grab at this window's edge to resize it does not
/// land on the docked window's edge instead.
pub fn slot(frame_in_root: Rect, zoom: f64, root_on_screen: Rect, primary_height: f64, options: SlotOptions) -> Rect {
    let (ax, ay) = options.anchor;
    let area = Rect::new(
        root_on_screen.x + ax + (frame_in_root.x - ax) * zoom,
        (primary_height - (root_on_screen.y + root_on_screen.height)) + ay + (frame_in_root.y - ay) * zoom,
        frame_in_root.width * zoom,
        frame_in_root.height * zoom,
    );
    inset(cut_to(area, options.screen), options.inset, options.bottom_inset)
}

/// A display's frame in Accessibility coordinates (top left of the primary display, y down).
pub fn screen_frame(frame: Rect, primary_height: f64) -> Rect {
    Rect::new(frame.x, primary_height - (frame.y + frame.height), frame.width, frame.height)
}

/// The docked area in Accessibility coordinates from the area as it is actually drawn on
/// screen (y up — read from the area's own layer, which carries every scale and offset the
/// window's content is drawn with, zoom included), cut to the display. Panes are laid into
/// this; `inset` then keeps each window inside its pane.
pub fn area(area_on_screen: Rect, primary_height: f64, screen: Option<Rect>) -> Rect {
    cut_to(screen_frame(area_on_screen, primary_height), screen)
}

/// Both steps, for the one-pane case.
pub fn frame(area_on_screen: Rect, primary_height: f64, screen: Option<Rect>, edge: f64, bottom: Option<f64>) -> Rect {
    inset(area(area_on_screen, primary_height, screen), edge, bottom)
}

/// The docked area's frame in the window's root space from two measurements: the retained
/// page's frame there (`outer`), and the area's frame inside the page (`inner`, in the page's
/// own root — laid out at the same unzoomed scale, so the two add).
pub fn frame_in_root(outer: Rect, inner: Rect) -> Rect {
    Rect::new(outer.x + inner.x, outer.y + inner.y, inner.width, inner.height)
}

/// Each app of the layout with the frame its window takes, in Accessibility coordinates: the
/// tree resolved into `area` with the pane gap, each pane inset.
pub fn targets(layout: &Layout, area: Rect) -> Vec<(String, Rect)> {
    let (panes, _) = layout.resolve(area, PANE_GAP);
    panes.into_iter().filter_map(|pane| Some((pane.app?, inset(pane.rect, EDGE_INSET, Some(BOTTOM_INSET))))).collect()
}

// MARK: Finding an app on disk

/// `/Applications` first, then the user's, then anywhere else — but never a copy nested in
/// another app's support folder (Claude Code's own `claude.app` lives in Claude's), which
/// LaunchServices lists beside the real one.
pub fn preferred<'a>(paths: &[&'a str], home: &str) -> Option<&'a str> {
    let rank = |path: &str| {
        if path.starts_with("/Applications/") {
            0
        } else if path.starts_with(&format!("{home}/Applications/")) {
            1
        } else {
            2
        }
    };
    paths.iter().copied().filter(|path| !path.contains("/Library/Application Support/")).min_by_key(|path| (rank(path), *path))
}

/// The chosen copy while it is still there; else the preferred of the copies registered under
/// the identifier, which `registered` looks up (LaunchServices, through the window's side).
pub fn locate(entry: &Entry, home: &str, registered: impl FnOnce(&str) -> Vec<String>) -> Option<String> {
    if std::path::Path::new(&entry.path).exists() {
        return Some(entry.path.clone());
    }
    let copies = registered(entry.bundle_id.as_deref()?);
    let paths: Vec<&str> = copies.iter().map(String::as_str).collect();
    preferred(&paths, home).map(str::to_string)
}

// MARK: In the settings

impl crate::engine::Engine {
    pub fn docked_apps_settings(&self) -> Settings {
        match self.state.extra.get("settings").and_then(|settings| settings.get("dockedApps")) {
            Some(written) if written.is_object() => Settings::from_json(written),
            _ => Settings::default(),
        }
    }

    /// Changes the docked apps' settings; nothing is written when nothing changed.
    pub fn update_docked_apps_settings(&mut self, change: impl FnOnce(&mut Settings)) -> bool {
        let before = self.docked_apps_settings();
        let mut after = before.clone();
        change(&mut after);
        if after == before {
            return false;
        }
        let settings = self.state.extra.entry("settings".to_string()).or_insert_with(|| json!({}));
        let Some(settings) = settings.as_object_mut() else { return false };
        let docked = settings.entry("dockedApps".to_string()).or_insert_with(|| json!({}));
        if !docked.is_object() {
            *docked = json!({});
        }
        if let Some(docked) = docked.as_object_mut() {
            after.write_into(docked);
        }
        self.save_quietly();
        true
    }
}

pub mod control;

#[cfg(test)]
mod tests;

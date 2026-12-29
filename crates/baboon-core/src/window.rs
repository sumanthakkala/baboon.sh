//! What the window is showing: the strip of Workbench tabs across the top, the main page behind
//! them, each tab's panes, and — when the window is split — its side-by-side columns.
//!
//! The Workbench is a strip of tabs: **All** — the main pages, Pods, Repositories and the rest —
//! then one tab per pod, worktree or space opened. Opening one adds its tab (or switches to it);
//! a tab stays until it is closed, and each remembers its panes.
//!
//! There is **one selection** — `workbench` and `main_view`, the pane layout in `layout` — and
//! every action works on it. That selection is the *focused* column's content; each other column
//! keeps what it shows in `columns`, and a tab's panes in `layouts`, where switching tabs has
//! always put them. Focusing a column swaps its content in as the selection, so whatever a click
//! does happens in the column it landed in.
//!
//! A content shows in one column at most — a hosted terminal has one host, and a main page one
//! retained host — so asking for one that is showing elsewhere focuses that column. Fewer than
//! two columns is no split: `columns` is empty and the window is as it always was.
//!
//! The value is whole and comparable; `Engine::update_window` saves only a change. The JSON's
//! keys are part of the state file's format.

use crate::panes::{Layout, Tabs, Target};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use uuid::Uuid;

/// A main page: what the All tab shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MainView {
    Pods,
    Repos,
    GitOps,
    SiliconBurn,
    PulseDeck,
    Grotto,
    /// Any apps chosen in Settings → Docked Apps, one showing at a time.
    DockedApps,
}

impl MainView {
    pub const ALL: [MainView; 7] = [
        MainView::Pods,
        MainView::Repos,
        MainView::GitOps,
        MainView::SiliconBurn,
        MainView::PulseDeck,
        MainView::Grotto,
        MainView::DockedApps,
    ];

    pub fn raw(self) -> &'static str {
        match self {
            MainView::Pods => "pods",
            MainView::Repos => "repos",
            MainView::GitOps => "gitOps",
            MainView::SiliconBurn => "siliconBurn",
            MainView::PulseDeck => "pulseDeck",
            MainView::Grotto => "grotto",
            MainView::DockedApps => "dockedApps",
        }
    }

    pub fn from_raw(raw: &str) -> Option<MainView> {
        // Silicon Burn's tab was once called AI Spend: a state file from then still opens on it.
        if raw == "aiSpend" {
            return Some(MainView::SiliconBurn);
        }
        MainView::ALL.into_iter().find(|view| view.raw() == raw)
    }

    pub fn title(self) -> &'static str {
        match self {
            MainView::Pods => "Pods",
            MainView::Repos => "Repositories",
            MainView::GitOps => "Git Ops",
            MainView::SiliconBurn => "Silicon Burn",
            MainView::PulseDeck => "Pulse Deck",
            MainView::Grotto => "Grotto",
            MainView::DockedApps => "Docked Apps",
        }
    }

    /// Only Pods and Repositories have a text filter.
    pub fn has_filter(self) -> bool {
        matches!(self, MainView::Pods | MainView::Repos)
    }

    /// Whether the page is about a project's repositories. Pulse Deck, the Grotto and the docked
    /// apps are not, so they work before any project exists.
    pub fn needs_project(self) -> bool {
        !matches!(self, MainView::PulseDeck | MainView::Grotto | MainView::DockedApps)
    }
}

/// What one column of the window shows: a main page or a tab of the strip.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ColumnContent {
    Main(MainView),
    Workbench(Target),
}

impl ColumnContent {
    pub fn to_json(&self) -> Value {
        match self {
            ColumnContent::Main(view) => json!({ "main": { "_0": view.raw() } }),
            ColumnContent::Workbench(target) => json!({ "workbench": { "_0": target.to_json() } }),
        }
    }

    pub fn from_json(value: &Value) -> Option<ColumnContent> {
        if let Some(main) = value.get("main") {
            return MainView::from_raw(main.get("_0")?.as_str()?).map(ColumnContent::Main);
        }
        Target::from_json(value.get("workbench")?.get("_0")?).map(ColumnContent::Workbench)
    }
}

/// One of the window's side-by-side columns. `weight` is its share of the width.
#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    pub id: Uuid,
    pub content: ColumnContent,
    pub weight: f64,
}

impl Column {
    pub fn new(content: ColumnContent) -> Column {
        Column { id: Uuid::new_v4(), content, weight: 1.0 }
    }

    pub fn to_json(&self) -> Value {
        json!({ "id": self.id.to_string().to_uppercase(), "content": self.content.to_json(), "weight": self.weight })
    }

    pub fn from_json(value: &Value) -> Option<Column> {
        Some(Column {
            id: Uuid::parse_str(value.get("id")?.as_str()?).ok()?,
            content: ColumnContent::from_json(value.get("content")?)?,
            weight: value.get("weight").and_then(Value::as_f64).unwrap_or(1.0),
        })
    }
}

/// The window's selection and everything remembered around it.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    /// Every open tab, in the order opened (or dragged to), whichever project each belongs to.
    pub open: Vec<Target>,
    /// The tab showing; `None` is the All tab.
    pub workbench: Option<Target>,
    pub main_view: MainView,
    /// The panes of the tab showing.
    pub layout: Layout,
    /// The panes of the tabs not showing.
    pub layouts: HashMap<Target, Layout>,
    /// Empty unless the window is split.
    pub columns: Vec<Column>,
    pub focused_column: Option<Uuid>,
    /// The main pages in the bar now: Pulse Deck, the Grotto and Docked Apps come and go with
    /// their settings.
    pub available: Vec<MainView>,
    last_content: Option<ColumnContent>,
}

impl Default for Window {
    fn default() -> Window {
        Window::new(vec![MainView::Pods, MainView::Repos, MainView::GitOps, MainView::SiliconBurn])
    }
}

impl Window {
    pub fn new(available: Vec<MainView>) -> Window {
        let mut window = Window {
            open: Vec::new(),
            workbench: None,
            main_view: MainView::Pods,
            layout: Layout::default(),
            layouts: HashMap::new(),
            columns: Vec::new(),
            focused_column: None,
            available,
            last_content: None,
        };
        window.last_content = Some(window.current_content());
        window
    }

    // MARK: The selection

    fn set_workbench(&mut self, target: Option<Target>, applying: bool) {
        if self.workbench != target {
            self.workbench = target;
            self.selection_changed(applying);
        }
    }

    fn set_main_view(&mut self, view: MainView, applying: bool) {
        if self.main_view != view {
            self.main_view = view;
            self.selection_changed(applying);
        }
    }

    fn activate(&mut self, target: &Target, applying: bool) {
        if let Some(current) = self.workbench.clone().filter(|current| current != target) {
            self.layouts.insert(current, self.layout.clone());
        }
        if !self.open.contains(target) {
            self.open.push(target.clone());
        }
        if self.workbench.as_ref() != Some(target) {
            self.layout = self.layouts.get(target).cloned().unwrap_or_default();
        }
        self.set_workbench(Some(target.clone()), applying);
    }

    fn show_all(&mut self, applying: bool) {
        let Some(current) = self.workbench.clone() else { return };
        self.layouts.insert(current, self.layout.clone());
        self.set_workbench(None, applying);
    }

    /// Shows a tab, adding it to the strip when it is new.
    pub fn activate_workbench(&mut self, target: &Target) {
        self.activate(target, false);
    }

    /// Go to a main page from anywhere, a pod's tab included: clicking one means "show me that",
    /// which is the only thing it could reasonably mean.
    pub fn show_main_view(&mut self, view: MainView) {
        if !self.available.contains(&view) {
            return;
        }
        self.set_main_view(view, false);
        self.show_all(false);
    }

    /// The pages in the bar changed while the window was open (a tab switched off in Settings).
    /// A page that is gone is no longer the one showing, nor a column; and with the Grotto
    /// off, every space's tab closes — a space is the Grotto's. True when the selection changed.
    pub fn set_available(&mut self, available: Vec<MainView>) -> bool {
        if self.available == available {
            return false;
        }
        let before = (self.open.clone(), self.workbench.clone(), self.main_view, self.columns.len());
        self.available = available;
        if !self.available.contains(&MainView::Grotto) {
            for tab in self.open.clone() {
                if matches!(tab, Target::Space { .. }) {
                    self.close_tab(&tab);
                }
            }
        }
        let gone: Vec<Uuid> = self
            .columns
            .iter()
            .filter(|column| matches!(self.content_of(column), ColumnContent::Main(view) if !self.available.contains(&view)))
            .map(|column| column.id)
            .collect();
        for id in gone {
            self.close_column(id);
        }
        if !self.available.contains(&self.main_view) {
            self.main_view = MainView::Pods;
        }
        before != (self.open.clone(), self.workbench.clone(), self.main_view, self.columns.len())
    }

    /// The All tab: the main pages. The other tabs stay open.
    pub fn show_all_pods(&mut self) {
        self.show_all(false);
    }

    /// Closes one tab — its column with it, focusing a neighbour first when it was the focused
    /// one. Closing the one showing moves to the next tab, else the previous, else All.
    pub fn close_tab(&mut self, target: &Target) {
        let Some(index) = self.open.iter().position(|tab| tab == target) else { return };
        self.close_column_showing(target);
        self.open.remove(index);
        self.layouts.remove(target);
        if self.workbench.as_ref() == Some(target) {
            let next = self.open.get(index).or(self.open.last()).cloned();
            self.layout = next.as_ref().and_then(|next| self.layouts.get(next)).cloned().unwrap_or_default();
            self.set_workbench(next, false);
        }
    }

    /// Closes the tab showing, if one is.
    pub fn close_workbench(&mut self) {
        if let Some(current) = self.workbench.clone() {
            self.close_tab(&current);
        }
    }

    pub fn close_other_tabs(&mut self, target: &Target) {
        for tab in self.open.clone().iter().filter(|tab| *tab != target) {
            self.close_tab(tab);
        }
        self.activate_workbench(target);
    }

    pub fn close_all_tabs(&mut self) {
        for tab in self.open.clone() {
            self.close_tab(&tab);
        }
    }

    /// Moves a tab to `index` in the strip, counted among the other tabs — where a tab dragged
    /// along the strip was let go. The All tab is not in the list and stays first.
    pub fn move_tab(&mut self, target: &Target, index: usize) {
        let Some(from) = self.open.iter().position(|tab| tab == target) else { return };
        let tab = self.open.remove(from);
        self.open.insert(index.min(self.open.len()), tab);
    }

    /// ⌘⇧] and ⌘⇧[: the next or previous tab, All included, around the ends.
    pub fn select_tab(&mut self, offset: i64) {
        if self.open.is_empty() {
            return;
        }
        let count = self.open.len() as i64 + 1;
        let current =
            self.workbench.as_ref().and_then(|tab| self.open.iter().position(|open| open == tab)).map_or(0, |index| index as i64 + 1);
        match (current + offset).rem_euclid(count) {
            0 => self.show_all_pods(),
            next => self.activate_workbench(&self.open[next as usize - 1].clone()),
        }
    }

    /// The pane layout of a tab, wherever it is kept: the selection's in `layout`, the others'
    /// in `layouts`. `None` is the window's focused tab.
    pub fn layout_for(&self, target: Option<&Target>) -> Layout {
        match target {
            Some(target) if self.workbench.as_ref() != Some(target) => self.layouts.get(target).cloned().unwrap_or_default(),
            _ => self.layout.clone(),
        }
    }

    /// Changes a tab's panes where they are kept; true when they changed.
    pub fn change_layout(&mut self, target: Option<&Target>, change: impl FnOnce(&mut Layout)) -> bool {
        match target {
            Some(target) if self.workbench.as_ref() != Some(target) => self.layouts.entry(target.clone()).or_default().change(change),
            _ => self.layout.change(change),
        }
    }

    /// Replaces every page for which `transform` gives another, in every tab's panes: a closed
    /// terminal's page goes, a session's page follows the session under its new id. True when
    /// anything changed.
    pub fn replace_pages(&mut self, transform: impl Fn(&crate::panes::Page) -> crate::panes::Page) -> bool {
        let mut changed = self.layout.change(|layout| layout.map_pages(&transform));
        for layout in self.layouts.values_mut() {
            changed |= layout.change(|layout| layout.map_pages(&transform));
        }
        changed
    }

    /// Whether a Workbench view scoped to `target` is the focused one (no scope: it is).
    pub fn is_focused_scope(&self, target: Option<&Target>) -> bool {
        target.is_none() || target == self.workbench.as_ref()
    }

    // MARK: Columns

    pub fn is_split(&self) -> bool {
        self.columns.len() > 1
    }

    /// What the focused column shows: the selection.
    pub fn current_content(&self) -> ColumnContent {
        self.workbench.clone().map_or(ColumnContent::Main(self.main_view), ColumnContent::Workbench)
    }

    /// What a column shows: the selection for the focused one, its own content for the rest.
    pub fn content_of(&self, column: &Column) -> ColumnContent {
        if Some(column.id) == self.focused_column {
            self.current_content()
        } else {
            column.content.clone()
        }
    }

    /// Every column's content, left to right.
    pub fn contents(&self) -> Vec<ColumnContent> {
        self.columns.iter().map(|column| self.content_of(column)).collect()
    }

    /// Whether `content` can go in a column of its own: a page in the bar or a tab in the strip,
    /// and not the Docked Apps page, whose windows belong over the one area the window has.
    pub fn can_open_to_side(&self, content: &ColumnContent) -> bool {
        let there = match content {
            ColumnContent::Main(view) => *view != MainView::DockedApps && self.available.contains(view),
            ColumnContent::Workbench(target) => self.open.contains(target),
        };
        there && (self.is_split() || *content != self.current_content())
    }

    fn keep_focused_content(&mut self) {
        let content = self.current_content();
        if let Some(focused) = self.columns.iter_mut().find(|column| Some(column.id) == self.focused_column) {
            focused.content = content;
        }
    }

    /// Opens `content` in a new column beside `anchor` (the focused column by default), on its
    /// right unless `leading`, and focuses it. Already in a column: that column is focused.
    pub fn open_to_side(&mut self, content: &ColumnContent, anchor: Option<Uuid>, leading: bool) {
        if let ColumnContent::Workbench(target) = content {
            if !self.open.contains(target) {
                self.open.push(target.clone());
            }
        }
        if !self.can_open_to_side(content) {
            return;
        }
        if let Some(existing) = self.columns.iter().find(|column| self.content_of(column) == *content).map(|column| column.id) {
            return self.focus_column(existing);
        }
        if self.columns.is_empty() {
            let first = Column::new(self.current_content());
            self.focused_column = Some(first.id);
            self.columns = vec![first];
        }
        let anchor = anchor.or(self.focused_column);
        let index = self.columns.iter().position(|column| Some(column.id) == anchor).unwrap_or(self.columns.len() - 1);
        let column = Column::new(content.clone());
        let id = column.id;
        self.columns.insert(if leading { index } else { index + 1 }, column);
        self.focus_column(id);
    }

    /// Makes a column the focused one: what it shows becomes the selection.
    pub fn focus_column(&mut self, id: Uuid) {
        if Some(id) == self.focused_column {
            return;
        }
        let Some(content) = self.columns.iter().find(|column| column.id == id).map(|column| column.content.clone()) else { return };
        self.keep_focused_content();
        self.focused_column = Some(id);
        self.apply(&content);
    }

    /// Focuses the column showing `target`, if another one does — before a click in it is handled.
    pub fn focus_column_showing(&mut self, target: Option<&Target>) {
        let Some(target) = target.filter(|target| self.is_split() && Some(*target) != self.workbench.as_ref()) else { return };
        let showing = ColumnContent::Workbench(target.clone());
        if let Some(id) = self.columns.iter().find(|column| column.content == showing).map(|column| column.id) {
            self.focus_column(id);
        }
    }

    /// Closes a column. What it showed stays open — a pod's tab stays in the strip — and when
    /// one column is left the window is unsplit, showing it.
    pub fn close_column(&mut self, id: Uuid) {
        let Some(index) = self.columns.iter().position(|column| column.id == id) else { return };
        let was_focused = Some(id) == self.focused_column;
        self.keep_focused_content();
        self.columns.remove(index);
        if self.columns.len() < 2 {
            let remaining = self.columns.pop();
            self.focused_column = None;
            if let Some(remaining) = remaining.filter(|_| was_focused) {
                self.apply(&remaining.content);
            }
        } else if was_focused {
            let next = self.columns[index.min(self.columns.len() - 1)].clone();
            self.focused_column = Some(next.id);
            self.apply(&next.content);
        }
    }

    /// Back to one column, the focused one.
    pub fn close_other_columns(&mut self) {
        self.columns.clear();
        self.focused_column = None;
    }

    /// A tab closed from the strip takes its column with it.
    pub fn close_column_showing(&mut self, target: &Target) {
        if !self.is_split() {
            return;
        }
        let showing = ColumnContent::Workbench(target.clone());
        if let Some(id) = self.columns.iter().find(|column| self.content_of(column) == showing).map(|column| column.id) {
            self.close_column(id);
        }
    }

    /// A divider between columns was dragged: each column's share of the width.
    pub fn set_column_weights(&mut self, weights: &[f64]) {
        if weights.len() == self.columns.len() {
            self.columns.iter_mut().zip(weights).for_each(|(column, weight)| column.weight = *weight);
        }
    }

    /// Puts a column's content in place as the selection.
    fn apply(&mut self, content: &ColumnContent) {
        match content {
            ColumnContent::Main(view) => {
                self.show_all(true);
                self.set_main_view(*view, true);
            }
            ColumnContent::Workbench(target) => self.activate(target, true),
        }
        self.last_content = Some(self.current_content());
    }

    /// The selection changed by any other way — a tile clicked, the switcher, the palette: the
    /// focused column now shows it. Asked for something another column shows, the focus moves
    /// there instead and this column keeps what it had.
    fn selection_changed(&mut self, applying: bool) {
        let new = self.current_content();
        let old = self.last_content.replace(new.clone());
        let Some(old) = old.filter(|old| *old != new && self.is_split() && !applying) else { return };
        let Some(focused) = self.columns.iter().position(|column| Some(column.id) == self.focused_column) else { return };
        match self.columns.iter().find(|column| Some(column.id) != self.focused_column && column.content == new).map(|column| column.id) {
            Some(other) => {
                self.columns[focused].content = old;
                self.focused_column = Some(other);
            }
            None => self.columns[focused].content = new,
        }
    }

    /// The columns as they were left, checked against the tabs and pages there are now.
    fn restore_columns(&mut self, saved: Vec<Column>, focused: Option<Uuid>) {
        let mut saved = saved;
        let Some(focused) = focused.filter(|_| saved.len() > 1) else { return };
        let Some(index) = saved.iter().position(|column| column.id == focused) else { return };
        saved[index].content = self.current_content();
        let mut seen = Vec::new();
        saved.retain(|column| {
            let valid = match &column.content {
                ColumnContent::Main(view) => column.id == focused || (*view != MainView::DockedApps && self.available.contains(view)),
                ColumnContent::Workbench(target) => self.open.contains(target),
            };
            let fresh = valid && !seen.contains(&column.content);
            if fresh {
                seen.push(column.content.clone());
            }
            fresh
        });
        if saved.len() > 1 && saved.iter().any(|column| column.id == focused) {
            self.columns = saved;
            self.focused_column = Some(focused);
            self.last_content = Some(self.current_content());
        }
    }

    // MARK: The state file

    /// The tab strip as the state file's keys hold it.
    pub fn tabs(&self) -> Tabs {
        let mut layouts: Vec<(Target, Layout)> =
            self.open.iter().filter_map(|tab| self.layouts.get(tab).map(|layout| (tab.clone(), layout.clone()))).collect();
        if let Some(current) = self.workbench.clone() {
            layouts.retain(|(target, _)| *target != current);
            layouts.push((current, self.layout.clone()));
        }
        Tabs { open: self.open.clone(), active: self.workbench.clone(), layouts }
    }

    /// The window a launch brings back: the strip, without a space's tab when the Grotto is off
    /// or the space is gone; each layout without what died with the app; a main page that is
    /// still in the bar; the columns checked against all of that.
    pub fn from_state(extra: &Map<String, Value>, available: Vec<MainView>, spaces: &[Uuid]) -> Window {
        let mut window = Window::new(available);
        let kept = Tabs::from_state(extra);
        let grotto = window.available.contains(&MainView::Grotto);
        window.open =
            kept.open.into_iter().filter(|tab| !matches!(tab, Target::Space { id } if !(grotto && spaces.contains(id)))).collect();
        window.layouts = kept
            .layouts
            .into_iter()
            .filter(|(target, _)| window.open.contains(target))
            .map(|(target, layout)| (target, layout.restorable()))
            .collect();
        if let Some(active) = kept.active.filter(|active| window.open.contains(active)) {
            window.layout = window.layouts.remove(&active).unwrap_or_default();
            window.workbench = Some(active);
        }
        window.main_view = extra
            .get("mainView")
            .and_then(Value::as_str)
            .and_then(MainView::from_raw)
            .filter(|view| window.available.contains(view))
            .unwrap_or(MainView::Pods);
        window.last_content = Some(window.current_content());
        let columns = extra
            .get("windowColumns")
            .and_then(Value::as_array)
            .map(|columns| columns.iter().filter_map(Column::from_json).collect())
            .unwrap_or_default();
        window.restore_columns(columns, extra.get("focusedColumn").and_then(Value::as_str).and_then(|id| Uuid::parse_str(id).ok()));
        window
    }

    /// Into the state file's keys; the columns only while the window is split.
    pub fn write_into(&self, extra: &mut Map<String, Value>) {
        self.tabs().write_into(extra);
        extra.insert("mainView".into(), json!(self.main_view.raw()));
        if self.is_split() {
            let columns: Vec<Value> =
                self.columns.iter().map(|column| Column { content: self.content_of(column), ..column.clone() }.to_json()).collect();
            extra.insert("windowColumns".into(), Value::Array(columns));
            match self.focused_column {
                Some(id) => extra.insert("focusedColumn".into(), json!(id.to_string().to_uppercase())),
                None => extra.remove("focusedColumn"),
            };
        } else {
            extra.remove("windowColumns");
            extra.remove("focusedColumn");
        }
    }
}

impl crate::Engine {
    /// The main pages in the bar: every one, so what the app can do is seen from the first
    /// launch, less those switched off in Settings (Pulse Deck, the Grotto, Docked Apps).
    pub fn available_main_views(&self) -> Vec<MainView> {
        let settings = self.state.extra.get("settings");
        let flag = |pane: &str, key: &str, default: bool| {
            settings.and_then(|s| s.get(pane)).and_then(|pane| pane.get(key)).and_then(Value::as_bool).unwrap_or(default)
        };
        MainView::ALL
            .into_iter()
            .filter(|view| match view {
                MainView::PulseDeck => flag("pulseDeck", "enabled", true),
                MainView::Grotto => self.grotto_settings().enabled,
                MainView::DockedApps => self.docked_apps_settings().available(),
                _ => true,
            })
            .collect()
    }

    /// The window as a launch brings it back from the state file.
    pub fn window(&self) -> Window {
        let spaces: Vec<Uuid> = self.spaces().iter().map(|space| space.id).collect();
        Window::from_state(&self.state.extra, self.available_main_views(), &spaces)
    }

    /// Keeps the window, saving only when what would be written differs from what is kept.
    pub fn set_window(&mut self, window: &Window) -> bool {
        let mut next = self.state.extra.clone();
        window.write_into(&mut next);
        if next == self.state.extra {
            return false;
        }
        self.state.extra = next;
        self.save_quietly();
        true
    }
}

/// The sizes the window's zoom steps through.
pub const ZOOM_STEPS: [f64; 9] = [0.7, 0.8, 0.9, 1.0, 1.1, 1.25, 1.4, 1.6, 1.8];

/// The step `steps` away from the one nearest `current`, kept inside the range.
pub fn zoom_stepped(current: f64, steps: i64) -> f64 {
    let nearest = (0..ZOOM_STEPS.len())
        .min_by(|a, b| (ZOOM_STEPS[*a] - current).abs().total_cmp(&(ZOOM_STEPS[*b] - current).abs()))
        .unwrap_or(3) as i64;
    ZOOM_STEPS[(nearest + steps).clamp(0, ZOOM_STEPS.len() as i64 - 1) as usize]
}

/// "110%".
pub fn zoom_percent(zoom: f64) -> String {
    format!("{}%", (zoom * 100.0).round() as i64)
}

/// The settings the window reads on every draw, taken off the engine with each snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowPrefs {
    /// A click on a running agent's row opens its terminal; off, its conversation.
    pub terminal_first: bool,
    /// The lines a new hosted terminal keeps to scroll back through.
    pub scrollback: usize,
    /// The progress sheet goes away by itself once an operation ends well.
    pub auto_close_log: bool,
    /// What a click on a pod or a worktree in the menu bar opens when nothing of it is open.
    pub click_opens: ClickOpens,
    /// Updates are looked for when the app starts and every six hours.
    pub check_updates: bool,
    /// A worktree's changes are a tree of folders; off, a list with each file's folder beside it.
    pub changes_as_tree: bool,
    /// How wide each page's sidebar was last dragged, in points.
    pub workbench_sidebar: f32,
    pub git_ops_sidebar: f32,
    pub grotto_sidebar: f32,
    /// How wide the Commit Graph's list of commits was last dragged.
    pub graph_list: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClickOpens {
    #[default]
    Cursor,
    Terminal,
    Both,
}

impl ClickOpens {
    /// What a click does: (bring what is open to the front, open Cursor, open a terminal).
    /// With anything open nothing more is opened — which apps a pod is open in was chosen
    /// with the explicit buttons.
    pub fn plan(self, anything_open: bool) -> (bool, bool, bool) {
        if anything_open {
            return (true, false, false);
        }
        (false, self != ClickOpens::Terminal, self != ClickOpens::Cursor)
    }

    pub fn title(self) -> &'static str {
        match self {
            ClickOpens::Cursor => "Cursor",
            ClickOpens::Terminal => "a terminal",
            ClickOpens::Both => "Cursor and a terminal",
        }
    }
}

impl Default for WindowPrefs {
    fn default() -> WindowPrefs {
        WindowPrefs {
            terminal_first: true,
            scrollback: 10_000,
            auto_close_log: false,
            click_opens: ClickOpens::Cursor,
            check_updates: true,
            changes_as_tree: false,
            workbench_sidebar: 360.0,
            git_ops_sidebar: 300.0,
            grotto_sidebar: 260.0,
            graph_list: 520.0,
        }
    }
}

impl crate::engine::Engine {
    pub fn window_prefs(&self) -> WindowPrefs {
        let settings = self.state.extra.get("settings");
        let read = |key: &str| settings.and_then(|settings| settings.get(key));
        WindowPrefs {
            terminal_first: read("hostedRowOpens").and_then(Value::as_str) != Some("conversation"),
            scrollback: match read("terminalScrollback").and_then(Value::as_str) {
                Some("short") => 2_000,
                Some("huge") => 50_000,
                _ => 10_000,
            },
            auto_close_log: read("autoCloseOperationLog").and_then(Value::as_bool).unwrap_or(false),
            check_updates: read("checkForUpdatesOnLaunch").and_then(Value::as_bool).unwrap_or(true),
            changes_as_tree: read("changesViewAsTree").and_then(Value::as_bool).unwrap_or(false),
            workbench_sidebar: read("workbenchSidebarWidth").and_then(Value::as_f64).unwrap_or(360.0) as f32,
            git_ops_sidebar: read("gitOpsSidebarWidth").and_then(Value::as_f64).unwrap_or(300.0) as f32,
            grotto_sidebar: read("grotto").and_then(|grotto| grotto.get("sidebarWidth")).and_then(Value::as_f64).unwrap_or(260.0) as f32,
            graph_list: read("graphListWidth").and_then(Value::as_f64).unwrap_or(520.0) as f32,
            click_opens: match read("clickOpens").and_then(Value::as_str) {
                Some("terminal") => ClickOpens::Terminal,
                Some("both") => ClickOpens::Both,
                _ => ClickOpens::Cursor,
            },
        }
    }

    /// The window's zoom: 1 is actual size.
    pub fn ui_zoom(&self) -> f64 {
        self.state
            .extra
            .get("settings")
            .and_then(|settings| settings.get("uiZoom"))
            .and_then(Value::as_f64)
            .filter(|zoom| zoom.is_finite() && *zoom > 0.0)
            .unwrap_or(1.0)
    }

    pub fn set_ui_zoom(&mut self, zoom: f64) -> bool {
        let zoom = zoom.clamp(ZOOM_STEPS[0], ZOOM_STEPS[ZOOM_STEPS.len() - 1]);
        if (self.ui_zoom() - zoom).abs() < 0.001 {
            return false;
        }
        let settings = self.state.extra.entry("settings".to_string()).or_insert_with(|| json!({}));
        if let Some(settings) = settings.as_object_mut() {
            settings.insert("uiZoom".into(), json!(zoom));
        }
        self.save_quietly();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panes::{Axis, Page};

    fn a() -> Target {
        Target::Worktree { path: "/tmp/baboon-columns-a".into() }
    }

    fn b() -> Target {
        Target::Worktree { path: "/tmp/baboon-columns-b".into() }
    }

    fn main(view: MainView) -> ColumnContent {
        ColumnContent::Main(view)
    }

    fn tab(target: Target) -> ColumnContent {
        ColumnContent::Workbench(target)
    }

    #[test]
    fn the_strip_opens_closes_moves_and_walks() {
        let mut window = Window::default();
        window.activate_workbench(&a());
        window.change_layout(None, |layout| layout.display(&Page::file("/a/x"), false, false));
        window.activate_workbench(&b());
        assert_eq!((window.open.clone(), window.workbench.clone()), (vec![a(), b()], Some(b())));
        assert_eq!(window.layout, Layout::from_json(&window.layout.to_json()), "a new tab opens on the Overview");
        assert_eq!(window.layout.focused_page(), Page::Overview);
        assert_eq!(window.layout_for(Some(&a())).focused_page(), Page::file("/a/x"), "each tab remembers its panes");
        assert!(window.is_focused_scope(None) && window.is_focused_scope(Some(&b())) && !window.is_focused_scope(Some(&a())));
        assert!(
            window.change_layout(Some(&a()), |layout| layout.display(&Page::graph("/a"), false, false)),
            "a tab not showing changes where it is kept"
        );
        window.activate_workbench(&a());
        assert_eq!(window.layout.focused_page(), Page::graph("/a"));

        // A main page from a pod's tab means "show me that"; one not in the bar is not shown.
        window.show_main_view(MainView::SiliconBurn);
        assert_eq!((window.workbench.clone(), window.main_view), (None, MainView::SiliconBurn));
        window.show_main_view(MainView::PulseDeck);
        assert_eq!(window.main_view, MainView::SiliconBurn);
        assert_eq!(window.layout_for(Some(&a())).focused_page(), Page::graph("/a"), "the tab left keeps its panes");

        // Next and previous, All included, around the ends.
        window.select_tab(1);
        assert_eq!(window.workbench, Some(a()));
        window.select_tab(1);
        window.select_tab(1);
        assert_eq!(window.workbench, None);
        window.select_tab(-1);
        assert_eq!(window.workbench, Some(b()));

        let c = Target::Worktree { path: "/tmp/c".into() };
        window.activate_workbench(&c);
        window.move_tab(&c, 0);
        assert_eq!(window.open, [c.clone(), a(), b()]);
        window.move_tab(&c, 99);
        assert_eq!(window.open, [a(), b(), c.clone()]);

        // Closing the one showing moves to the next tab, else the previous, else All.
        window.activate_workbench(&b());
        window.close_tab(&b());
        assert_eq!((window.open.clone(), window.workbench.clone()), (vec![a(), c.clone()], Some(c.clone())));
        window.close_workbench();
        assert_eq!(window.workbench, Some(a()));
        assert_eq!(window.layout.focused_page(), Page::graph("/a"));
        window.activate_workbench(&b());
        window.close_other_tabs(&a());
        assert_eq!((window.open.clone(), window.workbench.clone()), (vec![a()], Some(a())));
        window.close_all_tabs();
        assert!(window.open.is_empty() && window.workbench.is_none() && window.layouts.is_empty());
        window.select_tab(1);
        assert_eq!(window.workbench, None, "nothing to walk");
    }

    #[test]
    fn opening_to_the_side_splits_and_focusing_swaps_the_selection() {
        let mut window = Window::default();
        window.activate_workbench(&a());
        window.show_main_view(MainView::GitOps);
        assert!(!window.is_split());
        assert!(!window.can_open_to_side(&main(MainView::GitOps)), "what is showing cannot go beside itself");
        assert!(!window.can_open_to_side(&main(MainView::DockedApps)) && !window.can_open_to_side(&tab(b())));

        window.open_to_side(&tab(a()), None, false);
        assert_eq!(window.contents(), [main(MainView::GitOps), tab(a())]);
        assert_eq!(window.workbench, Some(a()), "the new column is focused");

        // A pane split in a's column survives focusing the other column, where it is kept aside.
        window.change_layout(None, |layout| {
            layout.split_pane(None, Axis::Horizontal);
        });
        window.focus_column(window.columns[0].id);
        assert_eq!((window.workbench.clone(), window.main_view), (None, MainView::GitOps));
        assert_eq!(window.layout_for(Some(&a())).panes().len(), 2, "the side column still reads its panes");
        assert_eq!(window.content_of(&window.columns[1]), tab(a()));
        window.focus_column(window.columns[1].id);
        assert_eq!((window.workbench.clone(), window.layout.panes().len()), (Some(a()), 2));

        // A click in the other column's tab focuses that column first.
        window.focus_column(window.columns[0].id);
        window.focus_column_showing(Some(&a()));
        assert_eq!(window.focused_column, Some(window.columns[1].id));
        window.focus_column_showing(None);
        window.focus_column(Uuid::new_v4());
        assert_eq!(window.focused_column, Some(window.columns[1].id));

        // To the left of a column, and the widths a drag leaves.
        window.open_to_side(&main(MainView::Repos), Some(window.columns[0].id), true);
        assert_eq!(window.contents(), [main(MainView::Repos), main(MainView::GitOps), tab(a())]);
        window.set_column_weights(&[1.0, 2.0, 1.0]);
        window.set_column_weights(&[1.0]);
        assert_eq!(window.columns.iter().map(|column| column.weight).collect::<Vec<_>>(), [1.0, 2.0, 1.0]);
        window.close_other_columns();
        assert!(!window.is_split() && window.main_view == MainView::Repos && window.workbench.is_none());
    }

    #[test]
    fn asking_for_what_another_column_shows_focuses_it() {
        let mut window = Window::default();
        window.activate_workbench(&a());
        window.activate_workbench(&b());
        window.show_main_view(MainView::Pods);
        window.open_to_side(&tab(a()), None, false);
        window.open_to_side(&tab(b()), None, false);
        let shown = [main(MainView::Pods), tab(a()), tab(b())];
        assert_eq!(window.contents(), shown);

        // In b's column, a tile opens a — which a's column shows: the focus goes there, b stays.
        window.activate_workbench(&a());
        assert_eq!(window.focused_column, Some(window.columns[1].id));
        assert_eq!(window.contents(), shown);

        // In a's column, the switcher picks Repositories: a new content, so this column shows it.
        window.show_main_view(MainView::Repos);
        assert_eq!(window.contents(), [main(MainView::Pods), main(MainView::Repos), tab(b())]);
        assert!(window.open.contains(&a()), "a's tab stays open");

        // Opening to the side what a column shows just focuses it; a tab not yet in the strip
        // joins it on the way.
        window.open_to_side(&tab(b()), None, false);
        assert_eq!((window.columns.len(), window.workbench.clone()), (3, Some(b())));
        let c = Target::Worktree { path: "/tmp/c".into() };
        window.open_to_side(&tab(c.clone()), None, false);
        assert_eq!((window.columns.len(), window.open.contains(&c), window.workbench.clone()), (4, true, Some(c)));
    }

    #[test]
    fn closing_columns_and_tabs() {
        let mut window = Window::default();
        window.activate_workbench(&a());
        window.show_main_view(MainView::Pods);
        window.open_to_side(&tab(a()), None, false);
        window.open_to_side(&main(MainView::GitOps), None, false);
        assert_eq!(window.columns.len(), 3);

        // Closing a's tab from the strip takes its column.
        window.close_tab(&a());
        assert_eq!(window.contents(), [main(MainView::Pods), main(MainView::GitOps)]);

        // Closing the focused column focuses a neighbour; one left is no split.
        window.close_column(window.focused_column.unwrap());
        assert!(!window.is_split());
        assert_eq!((window.main_view, window.workbench.clone()), (MainView::Pods, None));

        // With three, closing the focused one focuses the column that takes its place; closing
        // another leaves the selection alone.
        window.activate_workbench(&a());
        window.activate_workbench(&b());
        window.show_main_view(MainView::Pods);
        window.open_to_side(&tab(a()), None, false);
        window.open_to_side(&tab(b()), None, false);
        window.focus_column(window.columns[1].id);
        window.close_column(window.columns[1].id);
        assert_eq!((window.contents(), window.workbench.clone()), (vec![main(MainView::Pods), tab(b())], Some(b())));
        window.close_column(window.columns[0].id);
        assert_eq!((window.is_split(), window.workbench.clone(), window.open.clone()), (false, Some(b()), vec![a(), b()]));
    }

    #[test]
    fn the_window_survives_a_relaunch() {
        let (mut engine, _home) = crate::board::tests::engine("window", false);
        let every = MainView::ALL.into_iter().filter(|view| crate::platform::DRIVES_WINDOWS || *view != MainView::DockedApps);
        assert_eq!(engine.available_main_views(), every.collect::<Vec<_>>());
        let fresh = engine.window();
        assert_eq!((fresh.open.len(), fresh.workbench.clone(), fresh.main_view, fresh.is_split()), (0, None, MainView::Pods, false));

        let mut window = fresh;
        window.activate_workbench(&a());
        window.change_layout(None, |layout| {
            layout.display(&Page::Terminal { id: Uuid::new_v4() }, false, false);
            layout.display(&Page::file("/tmp/baboon-columns-a/f"), true, false);
        });
        window.show_main_view(MainView::Repos);
        window.open_to_side(&tab(a()), None, false);
        window.focus_column(window.columns[0].id);
        assert!(engine.set_window(&window));
        assert!(!engine.set_window(&window), "the same window again saves nothing");
        assert_eq!(
            engine.state.extra["windowColumns"][1]["content"],
            json!({ "workbench": { "_0": { "worktree": { "path": "/tmp/baboon-columns-a" } } } })
        );
        assert_eq!(engine.state.extra["windowColumns"][0]["content"], json!({ "main": { "_0": "repos" } }));
        assert_eq!(engine.state.extra["windowColumns"][0]["weight"], 1.0);

        let restored = crate::Engine::open(engine.data_dir()).unwrap().window();
        assert_eq!(restored.contents(), [main(MainView::Repos), tab(a())]);
        assert_eq!((restored.focused_column, restored.workbench.clone()), (Some(restored.columns[0].id), None));
        let pages: Vec<Page> = restored.layout_for(Some(&a())).panes().iter().map(|pane| pane.page.clone()).collect();
        assert_eq!(
            pages,
            [Page::Overview, Page::file("/tmp/baboon-columns-a/f")],
            "the terminal died with the app; the file is still there"
        );

        // Unsplit, the column keys go; a main page no longer in the bar comes back as Pods, and a
        // space's tab does not come back once the space is gone.
        let mut window = restored;
        window.close_other_columns();
        window.show_main_view(MainView::Grotto);
        let space = Target::Space { id: Uuid::new_v4() };
        window.activate_workbench(&space);
        assert!(engine.set_window(&window));
        assert!(engine.state.extra.get("windowColumns").is_none() && engine.state.extra.get("focusedColumn").is_none());
        assert_eq!(engine.state.extra["mainView"], "grotto");
        assert_eq!(engine.state.extra["openWorkbenches"].as_array().unwrap().len(), 1, "an old build never meets a space's tab");
        let back = engine.window();
        assert_eq!((back.open.clone(), back.workbench.clone(), back.main_view), (vec![a()], None, MainView::Grotto));
        engine.update_grotto_settings(|grotto| grotto.enabled = false);
        assert_eq!(engine.window().main_view, MainView::Pods);
        assert_eq!(MainView::from_raw("aiSpend"), Some(MainView::SiliconBurn));

        // Switched off while the window is open: the page showing is Pods and the space's tab
        // closes, the pod's tab staying.
        let mut open = window.clone();
        assert_eq!((open.open.len(), open.workbench.clone(), open.main_view), (2, Some(space.clone()), MainView::Grotto));
        let without: Vec<MainView> = open.available.iter().copied().filter(|view| *view != MainView::Grotto).collect();
        assert!(open.set_available(without.clone()));
        assert_eq!((open.open.clone(), open.main_view), (vec![a()], MainView::Pods));
        assert_ne!(open.workbench, Some(space.clone()));
        assert!(!open.set_available(without), "asked again, nothing changes");

        // Columns that no longer stand: a tab that closed, a page shown twice, a focus that
        // names no column.
        let mut extra = Map::new();
        Tabs { open: vec![a()], active: None, layouts: vec![] }.write_into(&mut extra);
        let (one, two, three) = (Column::new(main(MainView::Pods)), Column::new(tab(b())), Column::new(main(MainView::Pods)));
        extra.insert("windowColumns".into(), json!([one.to_json(), two.to_json(), three.to_json()]));
        extra.insert("focusedColumn".into(), json!(one.id.to_string()));
        let available = Window::default().available;
        assert!(!Window::from_state(&extra, available.clone(), &[]).is_split(), "one column left is no split");
        extra.insert("windowColumns".into(), json!([one.to_json(), Column::new(tab(a())).to_json(), three.to_json()]));
        assert_eq!(Window::from_state(&extra, available.clone(), &[]).contents(), [main(MainView::Pods), tab(a())]);
        extra.insert("focusedColumn".into(), json!(Uuid::new_v4().to_string()));
        assert!(!Window::from_state(&extra, available, &[]).is_split());

        assert_eq!(
            MainView::ALL.map(MainView::title),
            ["Pods", "Repositories", "Git Ops", "Silicon Burn", "Pulse Deck", "Grotto", "Docked Apps"]
        );
        assert_eq!(MainView::ALL.iter().filter(|view| view.has_filter()).count(), 2);
        assert!(!MainView::SiliconBurn.has_filter(), "Silicon Burn has no filter field");
        assert_eq!(MainView::ALL.iter().filter(|view| view.needs_project()).count(), 4);
        assert_eq!(MainView::from_raw("hologram"), None);
    }
    /// A restored tab shows only when it is still open: an active tab missing from the strip is
    /// the All tab.
    #[test]
    fn a_restored_tab_only_shows_when_it_is_still_open() {
        let mut extra = Map::new();
        extra.insert("openWorkbenches".into(), json!([{ "worktree": { "path": "/tmp/p/a" } }]));
        extra.insert("activeWorkbench".into(), json!({ "worktree": { "path": "/tmp/p/gone" } }));
        let window = Window::from_state(&extra, MainView::ALL.to_vec(), &[]);
        assert_eq!(window.open, [Target::Worktree { path: "/tmp/p/a".into() }]);
        assert_eq!(window.workbench, None, "an active tab not in the strip is ignored");
    }

    #[test]
    fn the_zoom_steps_from_the_nearest_size_and_stays_in_range() {
        assert_eq!(zoom_stepped(1.0, 1), 1.1);
        assert_eq!(zoom_stepped(1.0, -1), 0.9);
        assert_eq!(zoom_stepped(1.2, 1), 1.4, "from the nearest step, 1.25");
        assert_eq!((zoom_stepped(1.8, 1), zoom_stepped(0.7, -3)), (1.8, 0.7));
        assert_eq!((zoom_percent(1.25).as_str(), zoom_percent(0.9).as_str()), ("125%", "90%"));
        let (mut engine, _home) = crate::board::tests::engine("zoom", false);
        // What the window reads as it draws: the defaults, then what was chosen.
        assert_eq!(engine.window_prefs(), WindowPrefs::default());
        for (key, value) in [("hostedRowOpens", "conversation"), ("terminalScrollback", "huge"), ("clickOpens", "both")] {
            engine.set_setting(&[key], Value::from(value));
        }
        engine.set_setting(&["autoCloseOperationLog"], Value::from(true));
        let prefs = engine.window_prefs();
        assert_eq!((prefs.terminal_first, prefs.scrollback, prefs.auto_close_log), (false, 50_000, true));
        assert_eq!(prefs.click_opens, ClickOpens::Both);
        assert_eq!((ClickOpens::Both.plan(false), ClickOpens::Both.plan(true)), ((false, true, true), (true, false, false)));
        assert_eq!((ClickOpens::Cursor.plan(false), ClickOpens::Terminal.plan(false)), ((false, true, false), (false, false, true)));
        assert_eq!(engine.ui_zoom(), 1.0);
        assert!(engine.set_ui_zoom(1.25) && !engine.set_ui_zoom(1.25));
        assert!(engine.set_ui_zoom(9.0));
        assert_eq!(engine.ui_zoom(), 1.8);
        assert_eq!(crate::engine::Engine::open(engine.data_dir()).unwrap().ui_zoom(), 1.8);
    }
}

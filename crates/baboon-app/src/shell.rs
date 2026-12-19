//! The window's root: the backdrop, the top bar, the tab strip, and under them the page or
//! the Workbench the selection names. The selection lives here, so a click is acknowledged at
//! once; what it asks of the engine goes to the store and comes back as a snapshot.

use crate::input::{InputEvent, TextInput};
use crate::menu::{Menu, MenuItem};
use crate::store::{Snapshot, Store};
use crate::theme::{pt, Palette};
use crate::{backdrop, pods, tabstrip, topbar};
use baboon_core::models::Pod;
use baboon_core::panes::Target;
use baboon_core::pods_page::{PodKind, PodSort, ProjectScope};
use baboon_core::window::{self as selection, MainView};
use gpui::{actions, div, prelude::*, px, App, Context, Entity, FocusHandle, Focusable, KeyBinding, Pixels, Point, Window};
use std::collections::HashSet;
use std::sync::Arc;
use uuid::Uuid;

actions!(
    shell,
    [
        ZoomIn,
        ZoomOut,
        ZoomReset,
        Find,
        Reload,
        NextTab,
        PreviousTab,
        CloseCurrentTab,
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
    cx.bind_keys([
        KeyBinding::new("cmd-=", ZoomIn, Some(CONTEXT)),
        KeyBinding::new("cmd-+", ZoomIn, Some(CONTEXT)),
        KeyBinding::new("cmd--", ZoomOut, Some(CONTEXT)),
        KeyBinding::new("cmd-0", ZoomReset, Some(CONTEXT)),
        KeyBinding::new("cmd-f", Find, Some(CONTEXT)),
        KeyBinding::new("cmd-r", Reload, Some(CONTEXT)),
        KeyBinding::new("cmd-shift-]", NextTab, Some(CONTEXT)),
        KeyBinding::new("cmd-shift-[", PreviousTab, Some(CONTEXT)),
        KeyBinding::new("cmd-shift-w", CloseCurrentTab, Some(CONTEXT)),
        KeyBinding::new("cmd-shift-t", NextTheme, Some(CONTEXT)),
        KeyBinding::new("cmd-1", Page1, Some(CONTEXT)),
        KeyBinding::new("cmd-2", Page2, Some(CONTEXT)),
        KeyBinding::new("cmd-3", Page3, Some(CONTEXT)),
        KeyBinding::new("cmd-4", Page4, Some(CONTEXT)),
        KeyBinding::new("cmd-5", Page5, Some(CONTEXT)),
        KeyBinding::new("cmd-6", Page6, Some(CONTEXT)),
        KeyBinding::new("cmd-7", Page7, Some(CONTEXT)),
    ]);
}

/// Everything a click, a key or a menu can ask of the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    ShowMainView(MainView),
    ShowAll,
    OpenPod { project: Uuid, slug: String },
    OpenWorktree { path: String },
    SelectTab(Target),
    CloseTab(Target),
    SelectProject(Uuid),
    SetScope(ProjectScope),
    SetKind(PodKind),
    SetSort(PodSort),
    SetZoom(f64),
    ZoomBy(i64),
    CycleTheme,
    SetTheme(String),
    Refresh,
    ToggleFold(Uuid),
    TogglePin { project: Uuid, slug: String },
    DismissMenu,
    FocusFilter,
    ClearFilter,
    StepTab(i64),
    CloseShowingTab,
    ShowPage(usize),
}

pub struct Shell {
    pub snapshot: Arc<Snapshot>,
    /// The tab strip, the main page and the panes: what is showing.
    pub selection: selection::Window,
    /// The filter typed in the top bar.
    pub search: String,
    pub palette: Palette,
    system_dark: bool,
    store: Option<Store>,
    /// Projects whose pods are shown past two rows.
    pub unfolded: HashSet<Uuid>,
    pub menu: Option<Menu>,
    /// The filter's field in the top bar.
    pub filter: Entity<TextInput>,
    /// The theme was changed by a click here: the fields take its colours at the next draw.
    theme_changed: bool,
    focus: FocusHandle,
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
            snapshot: Arc::new(snapshot),
            selection,
            search: String::new(),
            palette,
            system_dark,
            store,
            unfolded: HashSet::new(),
            menu: None,
            filter,
            theme_changed: false,
            focus: cx.focus_handle(),
        };
        shell.tint_fields(cx);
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
        self.selection.available = snapshot.available.clone();
        self.snapshot = Arc::new(snapshot);
        self.repaint();
        self.tint_fields(cx);
        cx.notify();
    }

    fn edit(&mut self, change: impl FnOnce(&mut Snapshot)) {
        change(Arc::make_mut(&mut self.snapshot));
    }

    fn ask(&self, job: impl FnOnce(&mut baboon_server::api::Api) + Send + 'static) {
        if let Some(store) = &self.store {
            store.perform(job);
        }
    }

    fn keep_selection(&self) {
        let selection = self.selection.clone();
        self.ask(move |api| api.keep_window(selection));
    }

    pub fn pod(&self, project: Uuid, slug: &str) -> Option<&Pod> {
        self.snapshot.groups.iter().filter(|group| group.project.id == project).flat_map(|group| &group.pods).find(|pod| pod.slug == slug)
    }

    /// What a tab says: the pod's name, or the folder's.
    pub fn tab_title(&self, target: &Target) -> String {
        match target {
            Target::Pod { project_id, slug } => self.pod(*project_id, slug).map(Pod::name).unwrap_or_else(|| slug.clone()),
            Target::Worktree { path } => {
                std::path::Path::new(path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| path.clone())
            }
            Target::Space { .. } => "Space".to_string(),
        }
    }

    pub fn open_menu(&mut self, position: Point<Pixels>, items: Vec<MenuItem>, cx: &mut Context<Self>) {
        self.menu = Some(Menu { position, items });
        cx.notify();
    }

    pub fn run(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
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
            Act::ShowPage(index) => {
                if let Some(view) = self.selection.available.get(index).copied() {
                    self.selection.show_main_view(view);
                    self.selection.show_all_pods();
                    self.keep_selection();
                }
            }
            Act::ShowMainView(view) => {
                self.selection.show_main_view(view);
                self.selection.show_all_pods();
                self.keep_selection();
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
            Act::SelectTab(target) => {
                self.selection.activate_workbench(&target);
                self.keep_selection();
            }
            Act::CloseTab(target) => {
                self.selection.close_tab(&target);
                self.keep_selection();
            }
            Act::SelectProject(id) => {
                self.edit(|snapshot| snapshot.selected_project = Some(id));
                self.selection.show_all_pods();
                self.keep_selection();
                self.ask(move |api| {
                    if api.engine.select_project(id) {
                        api.engine.refresh();
                    }
                });
            }
            Act::SetScope(scope) => {
                self.edit(|snapshot| snapshot.scope = scope);
                self.ask(move |api| {
                    if api.engine.set_project_scope(scope) {
                        api.engine.refresh();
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
                let favorites: Vec<&str> =
                    self.snapshot.favorite_themes.iter().map(String::as_str).filter(|id| baboon_core::themes::find(id).is_some()).collect();
                let next = match favorites.iter().position(|id| *id == self.snapshot.theme_id) {
                    None => favorites.first().copied(),
                    Some(_) if favorites.len() < 2 => None,
                    Some(index) => Some(favorites[(index + 1) % favorites.len()]),
                };
                if let Some(next) = next.map(str::to_string) {
                    self.set_theme(next);
                }
            }
            Act::SetTheme(id) => self.set_theme(id),
            Act::Refresh => self.ask(|api| api.engine.refresh()),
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

    fn set_theme(&mut self, id: String) {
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
        if std::mem::take(&mut self.theme_changed) {
            self.tint_fields(cx);
        }
        let palette = self.palette.clone();
        let content = match &self.selection.workbench {
            Some(target) => crate::workbench::page(self, target, window, cx).into_any_element(),
            None => match self.selection.main_view {
                MainView::Pods => pods::page(self, window, cx).into_any_element(),
                other => crate::controls::empty_state(&palette, "grid", other.title(), "This page is on its way in the Rust app.", None)
                    .into_any_element(),
            },
        };
        div()
            .id("shell")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &ZoomIn, window, cx| this.run(Act::ZoomBy(1), window, cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, window, cx| this.run(Act::ZoomBy(-1), window, cx)))
            .on_action(cx.listener(|this, _: &ZoomReset, window, cx| this.run(Act::SetZoom(1.0), window, cx)))
            .on_action(cx.listener(|this, _: &Find, window, cx| this.run(Act::FocusFilter, window, cx)))
            .on_action(cx.listener(|this, _: &Reload, window, cx| this.run(Act::Refresh, window, cx)))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.run(Act::StepTab(1), window, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| this.run(Act::StepTab(-1), window, cx)))
            .on_action(cx.listener(|this, _: &CloseCurrentTab, window, cx| this.run(Act::CloseShowingTab, window, cx)))
            .on_action(cx.listener(|this, _: &NextTheme, window, cx| this.run(Act::CycleTheme, window, cx)))
            .on_action(cx.listener(|this, _: &Page1, window, cx| this.run(Act::ShowPage(0), window, cx)))
            .on_action(cx.listener(|this, _: &Page2, window, cx| this.run(Act::ShowPage(1), window, cx)))
            .on_action(cx.listener(|this, _: &Page3, window, cx| this.run(Act::ShowPage(2), window, cx)))
            .on_action(cx.listener(|this, _: &Page4, window, cx| this.run(Act::ShowPage(3), window, cx)))
            .on_action(cx.listener(|this, _: &Page5, window, cx| this.run(Act::ShowPage(4), window, cx)))
            .on_action(cx.listener(|this, _: &Page6, window, cx| this.run(Act::ShowPage(5), window, cx)))
            .on_action(cx.listener(|this, _: &Page7, window, cx| this.run(Act::ShowPage(6), window, cx)))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .text_color(palette.text())
            .text_size(pt(13.0))
            .child(backdrop::backdrop(&palette))
            .child(topbar::bar(self, window, cx))
            .child(tabstrip::strip(self, cx))
            .child(div().relative().flex_1().min_h_0().w_full().child(content))
            .children(self.menu.as_ref().map(|menu| crate::menu::overlay(menu, &palette, cx)))
    }
}

//! The window's root: the backdrop, the top bar, the tab strip, and under them the page or
//! the Workbench the selection names. The selection lives here, so a click is acknowledged at
//! once; what it asks of the engine goes to the store and comes back as a snapshot.

use crate::menu::{Menu, MenuItem};
use crate::store::{Snapshot, Store};
use crate::theme::{pt, Palette};
use crate::{backdrop, pods, tabstrip, topbar};
use baboon_core::models::Pod;
use baboon_core::panes::Target;
use baboon_core::pods_page::{PodKind, PodSort, ProjectScope};
use baboon_core::window::{self as selection, MainView};
use gpui::{div, prelude::*, px, Context, FocusHandle, Focusable, Pixels, Point, Window};
use std::collections::HashSet;
use std::sync::Arc;
use uuid::Uuid;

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
        Shell {
            snapshot: Arc::new(snapshot),
            selection,
            search: String::new(),
            palette,
            system_dark,
            store,
            unfolded: HashSet::new(),
            menu: None,
            focus: cx.focus_handle(),
        }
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

    pub fn run(&mut self, act: Act, _window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        match act {
            Act::DismissMenu => {}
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
            .track_focus(&self.focus)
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

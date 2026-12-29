//! Docked Apps: any app on this Mac kept over the area under a Dock-like row.
//!
//! These are other processes' windows, not views: macOS cannot embed one, so the page keeps
//! each docked app's window over its pane of the area. The page resolves the layout tree in
//! its own space for the placeholders; `Desktop` puts the real windows there, off the
//! window's thread (an Accessibility call waits on the other app, and a stuck app must not
//! stall this one). Nothing is hidden or quit by this app except the row's own Quit.
//! Unlocked, nothing is placed: a pick only brings the app forward.

use crate::controls::{empty_state, icon_button, icon_button_tinted, pill_button, selection, selection_edge};
use crate::icons::icon;
use crate::input::{InputEvent, TextInput};
use crate::menu::MenuItem;
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::docked::{Drop, Edge, Entry, Layout, Path, Preset, Settings, PANE_GAP};
use baboon_core::windows::Rect;
use gpui::{
    canvas, div, prelude::*, px, AnyElement, Bounds, Context, Div, Entity, FontWeight, MouseButton, Pixels, SharedString, Subscription,
    Window,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

/// What the page asks of the Mac, off the window's thread. The app's is Accessibility, the window
/// server and LaunchServices; a test's writes down what it was asked and touches nothing.
pub trait Desktop: Send {
    /// The app's process, while it runs.
    fn pid(&mut self, entry: &Entry) -> Option<i32>;
    fn running(&mut self, entry: &Entry) -> bool {
        self.pid(entry).is_some()
    }
    /// The app at `path` launched if need be (bringing it forward or not) and unhidden; its process.
    fn show(&mut self, entry: &Entry, path: &str, activate: bool) -> Result<i32, String>;
    /// Whether the process has a window to dock now, and whether it still runs.
    fn look(&mut self, _pid: i32) -> (bool, bool) {
        (true, true)
    }
    /// Puts the app's window at a frame in screen coordinates; false when it has no window yet.
    fn place(&mut self, entry: &Entry, frame: Rect) -> bool;
    fn quit(&mut self, entry: &Entry, force: bool);
    /// Whether macOS lets this app move other apps' windows.
    fn trusted(&mut self) -> bool {
        true
    }
    /// Where the app is: where it was chosen while it is there, else where its bundle identifier
    /// is registered; nil when neither.
    fn locate(&mut self, entry: &Entry) -> Option<String> {
        Some(entry.path.clone())
    }
    /// The on-screen windows, frontmost first.
    fn windows(&mut self) -> Vec<baboon_core::docked::control::OnScreen> {
        Vec::new()
    }
    /// The frame of the window the process would dock.
    fn frame(&mut self, _pid: i32) -> Option<Rect> {
        None
    }
    /// Starts hearing what the process's windows do, in place of any earlier watch of it.
    fn watch(&mut self, _pid: i32) {}
    fn unwatch(&mut self, _pid: i32) {}
}

/// The Mac itself.
#[cfg(target_os = "macos")]
#[derive(Default)]
pub struct Mac {
    observers: HashMap<i32, baboon_core::ax::Observer>,
}

#[cfg(target_os = "macos")]
impl Mac {
    fn pids(entry: &Entry) -> Vec<i32> {
        entry.bundle_id.as_deref().map(baboon_core::ax::running_bundle).unwrap_or_else(|| baboon_core::ax::running_pids(&entry.path))
    }
}

#[cfg(target_os = "macos")]
impl Desktop for Mac {
    fn pid(&mut self, entry: &Entry) -> Option<i32> {
        Mac::pids(entry).into_iter().next()
    }

    fn show(&mut self, entry: &Entry, path: &str, activate: bool) -> Result<i32, String> {
        if let Some(pid) = self.pid(entry) {
            if baboon_core::ax::app_hidden(pid) {
                baboon_core::ax::unhide(pid);
            }
            return Ok(pid);
        }
        baboon_core::ax::open_app(path, activate)
    }

    fn look(&mut self, pid: i32) -> (bool, bool) {
        (baboon_core::ax::dock_window(pid).is_some(), baboon_core::ax::app_alive(pid))
    }

    fn place(&mut self, entry: &Entry, frame: Rect) -> bool {
        if !baboon_core::ax::is_trusted() {
            return false;
        }
        for pid in Mac::pids(entry) {
            if let Some(window) = baboon_core::ax::dock_window(pid) {
                if window.frame() != Some(frame) {
                    window.set_frame(frame);
                }
                return true;
            }
        }
        false
    }

    fn quit(&mut self, entry: &Entry, force: bool) {
        for pid in Mac::pids(entry) {
            let signal = if force { "-KILL" } else { "-TERM" };
            let _ = baboon_core::shell::run("/bin/kill", &[signal, &pid.to_string()], None, std::time::Duration::from_secs(5));
        }
    }

    fn trusted(&mut self) -> bool {
        baboon_core::ax::is_trusted()
    }

    fn locate(&mut self, entry: &Entry) -> Option<String> {
        let home = std::env::var("HOME").unwrap_or_default();
        baboon_core::docked::locate(entry, &home, |identifier| baboon_core::ax::app_path(identifier).into_iter().collect())
    }

    fn windows(&mut self) -> Vec<baboon_core::docked::control::OnScreen> {
        baboon_core::ax::window_list()
    }

    fn frame(&mut self, pid: i32) -> Option<Rect> {
        baboon_core::ax::dock_window(pid)?.frame()
    }

    fn watch(&mut self, pid: i32) {
        let window = baboon_core::ax::dock_window(pid);
        if let Some(observer) = baboon_core::ax::observe(pid, window.as_ref()) {
            self.observers.insert(pid, observer);
        }
    }

    fn unwatch(&mut self, pid: i32) {
        self.observers.remove(&pid);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum DockedAct {
    /// Asks for an application and docks it.
    Choose,
    Add(String),
    Pick(String),
    Remove(String),
    TopBar {
        id: String,
        on: bool,
    },
    Lock(bool),
    /// Shows an app beside the one picked, on that edge of its pane.
    Beside {
        id: String,
        edge: Edge,
    },
    /// Back to one app at a time.
    Single,
    Quit {
        id: String,
        force: bool,
    },
    Menu(String),
    /// From a launcher in the top bar: the tab, on this app.
    Open(String),
    BarMenu(String),
    /// The area divided between the app picked and the next in the row, side by side or stacked.
    Split {
        stacked: bool,
    },
    /// An app put into a pane: on an edge it splits the pane, in the middle it takes it over.
    Place {
        id: String,
        path: Path,
        edge: Option<Edge>,
    },
    /// The pane at a path closed, its neighbour taking the room.
    ClosePane(Path),
    PaneMenu(Path),
    /// A tile let go along the row, at this slot.
    Reorder {
        id: String,
        index: usize,
    },
    /// The presets menu: the layouts kept by name, save this one, forget one.
    Presets,
    ApplyPreset(Uuid),
    ForgetPreset(Uuid),
    /// Asks for a name to keep the layout under, and keeps it.
    NamePreset,
    SavePreset,
    CancelPreset,
    /// The page's button: open the app (again) — after it quit, hid, failed or closed its window.
    OpenApp(String),
    /// The page's button for an app not found: look for it again.
    LookAgain,
    /// Asks for the Accessibility permission and opens its settings.
    GrantAccess,
    Recheck,
}

/// A tile on its way somewhere: along the row to another slot, or into a pane of the area.
#[derive(Clone)]
pub struct DraggedApp {
    pub id: String,
    pub name: String,
}

/// A divider held: the path of its split, and the layout as the drag has it so far.
#[derive(Clone)]
pub struct Dividing {
    pub path: Path,
    pub layout: Layout,
}

#[derive(Default)]
pub struct DockedView {
    pub settings: Settings,
    pub loaded: bool,
    pub desktop: Option<Arc<Mutex<Box<dyn Desktop>>>>,
    /// Which docked apps are running, by id, as last looked.
    pub running: std::collections::HashSet<String>,
    /// Ordering this app's own window against the docked ones; none under test unless given.
    pub windowing: Option<crate::docked_control::SharedWindowing>,
    /// Where each app stands, for the page.
    pub statuses: HashMap<String, crate::docked_control::Status>,
    /// The apps whose windows this window keeps.
    pub(crate) apps: HashMap<String, crate::docked_control::Docked>,
    /// The app in front: the one picked, while the tab shows it.
    pub(crate) front: Option<String>,
    pub(crate) launching: std::collections::HashSet<String>,
    /// A launch per app: one that comes back after a newer one began is dropped.
    pub(crate) generations: HashMap<String, u64>,
    /// The latest move heard per app; the put-back waits on it.
    pub(crate) snaps: HashMap<String, u64>,
    /// Something of this app's is over the area: this window goes over the docked windows.
    pub obstructed: bool,
    pub(crate) looked: bool,
    pub(crate) trusted: bool,
    /// The settings the controller last took on, to see what changed.
    pub(crate) configured: Settings,
    /// The window the page is in, for work that finishes later.
    pub(crate) window: Option<gpui::WindowHandle<Shell>>,
    /// The window's place on screen and whether it is full screen, as last drawn.
    pub(crate) origin: Option<gpui::Point<Pixels>>,
    pub(crate) bounds_seen: Option<Bounds<Pixels>>,
    pub(crate) area_seen: Option<Bounds<Pixels>>,
    pub(crate) fullscreen: bool,
    /// The panel drawn over the docked windows while a tile is dragged.
    pub(crate) overlay: Option<gpui::WindowHandle<crate::docked_overlay::Overlay>>,
    pub(crate) overlay_opening: bool,
    pub(crate) overlay_closing: bool,
    /// The area under the row in the window's own coordinates, as last drawn.
    area: Arc<Mutex<Option<Bounds<Pixels>>>>,
    /// A placement is under way; a change during it keeps one more pass.
    pub(crate) placing: bool,
    pub(crate) again: bool,
    pub(crate) again_force: bool,
    pub(crate) showing: bool,
    /// Each tile's place in the window as last drawn, for a drag along the row to find its slot.
    tiles: Arc<Mutex<HashMap<String, Bounds<Pixels>>>>,
    /// The row's order while a tile is dragged along it: the tile already in the slot it would
    /// land in, the others moved aside, as the Dock does.
    pub row_preview: Option<Vec<String>>,
    /// Where a tile dragged over the area would land.
    pub drop_zone: Option<Drop>,
    /// A divider being dragged; the real windows follow it before it is written back.
    pub dividing: Option<Dividing>,
    /// The name being typed for a preset, while it is asked for.
    pub naming: Option<Entity<TextInput>>,
    naming_subscription: Option<Subscription>,
}

impl Shell {
    /// Asks for the icon of every docked app; each is read once.
    pub(crate) fn docked_icons(&mut self, cx: &mut Context<Self>) {
        let paths: Vec<String> = self.docked.settings.apps.iter().map(|app| app.path.clone()).collect();
        self.want_app_icons(paths, cx);
    }

    pub(crate) fn docked_change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Settings) + Send + 'static) {
        self.ask_then(
            cx,
            move |api| {
                api.engine.update_docked_apps_settings(change);
                api.engine.docked_apps_settings()
            },
            |shell, settings, cx| {
                shell.docked.settings = settings;
                shell.docked.loaded = true;
                shell.docked_icons(cx);
                shell.docked_later(cx, |shell, window, cx| shell.docked_configured(window, cx));
                cx.notify();
            },
        );
    }

    /// Takes on the settings as they are now, against those last taken on.
    pub(crate) fn docked_configured(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let before = std::mem::replace(&mut self.docked.configured, self.docked.settings.clone());
        self.docked_configure(before, window, cx);
    }

    /// The apps chosen, read once, for a list of them outside the page.
    pub(crate) fn docked_load(&mut self, cx: &mut Context<Self>) {
        if !self.docked.loaded && self.has_engine() {
            self.docked_change(cx, |_| {});
        }
    }

    /// Whether the page is what the window shows: no pod's tab open, no Settings over it.
    pub(crate) fn on_docked_page(&self) -> bool {
        self.selection.workbench.is_none()
            && !self.settings_cover()
            && self.selection.main_view == baboon_core::window::MainView::DockedApps
    }

    /// The page is on screen, or left it; at every tick while it shows, which apps run is
    /// looked at again (notifications carry the news first; this is the net under them).
    pub fn docked_visible(&mut self, visible: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.docked.window = window.window_handle().downcast::<Shell>();
        if visible && !self.docked.loaded && self.has_engine() {
            self.docked_change(cx, |_| {});
        }
        let fullscreen = window.is_fullscreen();
        if self.docked.showing != visible || self.docked.fullscreen != fullscreen {
            let picked = self.docked.showing != visible && visible;
            self.docked.showing = visible;
            self.docked.fullscreen = fullscreen;
            self.docked_evaluate(picked, window, cx);
        } else if visible {
            self.docked_look(cx);
        }
    }

    /// The window moved, resized or changed what is over the area: the windows follow, and
    /// this window goes over them or back under.
    pub(crate) fn docked_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // However the page was reached or left (a tab, a pod opened, a key, Settings), the docked
        // windows follow with the frame that shows it: the tick is seconds away, and does not
        // come at all while another app is active.
        if self.docked.showing != self.on_docked_page() {
            if let Some(handle) = window.window_handle().downcast::<Shell>() {
                self.docked.window = Some(handle);
                self.docked_later(cx, |shell, window, cx| {
                    let on_page = shell.on_docked_page();
                    if shell.docked.showing != on_page {
                        shell.docked_visible(on_page, window, cx);
                    }
                });
            }
        }
        let bounds = window.bounds();
        // Where the window is in the coordinates the docked windows are placed in: AppKit's
        // answer where there is one (GPUI's bounds are its display's, off on a second display).
        let frame = self.docked.windowing.as_ref().and_then(|windowing| windowing.screen_frame(window));
        self.docked.origin = Some(frame.map_or(bounds.origin, |frame| gpui::point(px(frame.x as f32), px(frame.y as f32))));
        let area = self.docked_area_bounds();
        if self.docked.bounds_seen != Some(bounds) || self.docked.area_seen != area {
            self.docked.bounds_seen = Some(bounds);
            self.docked.area_seen = area;
            if self.docked.showing {
                self.docked_place(false, cx);
            }
        }
        // A drag given up anywhere ends with no drop: the overlay goes with it.
        if (self.docked.overlay.is_some() || self.docked.overlay_opening) && !cx.has_active_drag() {
            self.docked_overlay_close(cx);
        }
        let obstructed = self.sheet.is_some()
            || self.jump.is_some()
            || self.menu.is_some()
            || self.docked.naming.is_some()
            || self.projects.shown()
            || self.project_sheet.is_some();
        if self.docked.showing || self.docked.obstructed {
            self.docked_obstruct(obstructed, cx);
        }
    }

    /// The area under the row, in screen coordinates.
    pub fn docked_area(&self) -> Option<Rect> {
        let area = (*self.docked.area.lock().ok()?)?;
        let origin = self.docked.origin?;
        Some(Rect::new(
            f64::from(f32::from(origin.x + area.origin.x)),
            f64::from(f32::from(origin.y + area.origin.y)),
            f64::from(f32::from(area.size.width)),
            f64::from(f32::from(area.size.height)),
        ))
    }

    /// A tile as last drawn, in the window's coordinates.
    pub fn docked_tile_bounds(&self, id: &str) -> Option<Bounds<Pixels>> {
        self.docked.tiles.lock().ok()?.get(id).copied()
    }

    /// The area under the row as last drawn, in the window's coordinates.
    pub fn docked_area_bounds(&self) -> Option<Bounds<Pixels>> {
        *self.docked.area.lock().ok()?
    }

    /// The layout as laid out now: a divider's drag before it is written back, else the settings'.
    pub fn docked_layout(&self) -> Layout {
        self.docked.current_layout()
    }

    /// The area as last drawn, in the window's coordinates.
    fn docked_area_in_window(&self) -> Option<Rect> {
        let area = (*self.docked.area.lock().ok()?)?;
        Some(Rect::new(
            f64::from(f32::from(area.origin.x)),
            f64::from(f32::from(area.origin.y)),
            f64::from(f32::from(area.size.width)),
            f64::from(f32::from(area.size.height)),
        ))
    }

    /// A divider's grip pressed: the drag begins from the layout as it is.
    pub fn docked_hold_divider(&mut self, path: Path, cx: &mut Context<Self>) {
        self.docked.dividing = Some(Dividing { path, layout: self.docked.settings.effective_layout() });
        cx.notify();
    }

    /// The held divider follows the pointer, and the windows with it.
    pub fn docked_drag_divider(&mut self, point: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let Some(area) = self.docked_area_in_window() else { return };
        let Some(dividing) = self.docked.dividing.as_mut() else { return };
        let at = (f64::from(f32::from(point.x)), f64::from(f32::from(point.y)));
        let Some(ratio) = dividing.layout.ratio_for_divider(&dividing.path, at, area, PANE_GAP) else { return };
        let next = dividing.layout.with_ratio(ratio, &dividing.path);
        if next != dividing.layout {
            dividing.layout = next;
            self.docked_place(true, cx);
            cx.notify();
        }
    }

    /// The divider let go: what it was dragged to is written back, once.
    pub fn docked_drop_divider(&mut self, cx: &mut Context<Self>) {
        let Some(dividing) = self.docked.dividing.take() else { return };
        if dividing.layout != self.docked.settings.effective_layout() {
            let layout = dividing.layout.clone();
            self.docked.settings.apply(&dividing.layout);
            self.docked_change(cx, move |settings| settings.apply(&layout));
        }
        cx.notify();
    }

    /// A tile dragged along the row: the slot it would take, shown before it is let go.
    pub fn docked_drag_in_row(&mut self, id: &str, point: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let slot = self.docked_slot(id, point);
        let next = slot.map(|slot| self.docked.settings.order_moving(id, slot));
        if self.docked.row_preview != next {
            self.docked.row_preview = next;
            cx.notify();
        }
    }

    /// The slot a tile let go at `point` takes, from where the tiles were last drawn.
    pub(crate) fn docked_slot(&self, id: &str, point: gpui::Point<Pixels>) -> Option<usize> {
        let tiles = self.docked.tiles.lock().ok()?;
        let rect = |bounds: &Bounds<Pixels>| {
            Rect::new(
                f64::from(f32::from(bounds.origin.x)),
                f64::from(f32::from(bounds.origin.y)),
                f64::from(f32::from(bounds.size.width)),
                f64::from(f32::from(bounds.size.height)),
            )
        };
        let known: Vec<(&str, Rect)> =
            self.docked.settings.apps.iter().filter_map(|app| tiles.get(app.id()).map(|bounds| (app.id(), rect(bounds)))).collect();
        baboon_core::docked::row_slot(id, (f64::from(f32::from(point.x)), f64::from(f32::from(point.y))), &known)
    }

    /// A tile dragged over the area: the pane under it and the part of it.
    pub fn docked_drag_in_area(&mut self, point: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let next = self.docked_area_in_window().and_then(|area| {
            let (panes, _) = self.docked.settings.effective_layout().resolve(area, PANE_GAP);
            let panes: Vec<(Path, Rect)> = panes.into_iter().map(|pane| (pane.path, pane.rect)).collect();
            baboon_core::docked::zone((f64::from(f32::from(point.x)), f64::from(f32::from(point.y))), &panes)
        });
        if self.docked.drop_zone != next {
            self.docked.drop_zone = next;
            cx.notify();
        }
    }

    fn docked_desktop(&self, cx: &mut Context<Self>, work: impl FnOnce(&mut dyn Desktop) + Send + 'static) {
        let Some(desktop) = self.docked.desktop.clone() else { return };
        cx.background_executor()
            .spawn(async move {
                let mut desktop = desktop.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                work(desktop.as_mut());
            })
            .detach();
    }

    pub fn docked_act(&mut self, act: DockedAct, window: &mut Window, cx: &mut Context<Self>) {
        let entry = |shell: &Shell, id: &str| shell.docked.settings.apps.iter().find(|app| app.id() == id).cloned();
        match act {
            DockedAct::Choose => {
                let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some("Dock".into()),
                });
                cx.spawn_in(window, async move |this, cx| {
                    if let Some(paths) = crate::choose::paths(chosen.await, &this, cx) {
                        if let Some(path) = paths.first().map(|path| path.to_string_lossy().into_owned()) {
                            let _ = this
                                .update_in(cx, |shell: &mut Shell, window, cx| shell.run(Act::Docked(DockedAct::Add(path)), window, cx));
                        }
                    }
                })
                .detach();
            }
            DockedAct::Add(path) => {
                // The bundle is read on the worker; an app docks at once and is brought forward.
                self.ask_then(
                    cx,
                    move |api| {
                        let entry = Entry::from_bundle(&path);
                        if let Some(entry) = entry.clone() {
                            api.engine.update_docked_apps_settings(|settings| settings.add(entry));
                        }
                        (entry, api.engine.docked_apps_settings())
                    },
                    |shell, (entry, settings), cx| {
                        shell.docked.settings = settings;
                        shell.docked.loaded = true;
                        shell.docked_icons(cx);
                        // Docked at once: launched and brought forward, its window kept from now on.
                        if let Some(entry) = entry {
                            shell.docked_show(entry, true, cx);
                        }
                        shell.docked_later(cx, |shell, window, cx| shell.docked_configured(window, cx));
                        cx.notify();
                    },
                );
            }
            DockedAct::Pick(id) => {
                // A pick is the one moment activation is handed to the docked app: the
                // controller sees the pick change and hands it over.
                if self.docked.settings.selected_id.as_deref() == Some(id.as_str()) {
                    // The one in front picked again: brought forward again.
                    if self.docked.showing {
                        self.docked_evaluate(true, window, cx);
                    } else if let Some(entry) = entry(self, &id) {
                        self.docked_show(entry, true, cx);
                    }
                    return;
                }
                if !self.docked.showing {
                    if let Some(entry) = entry(self, &id) {
                        self.docked_show(entry, true, cx);
                    }
                }
                self.docked.settings.select(&id);
                self.docked_change(cx, move |settings| settings.select(&id));
            }
            DockedAct::Remove(id) => self.docked_change(cx, move |settings| settings.remove(&id)),
            DockedAct::TopBar { id, on } => self.docked_change(cx, move |settings| settings.set_in_top_bar(&id, on)),
            DockedAct::Lock(locked) => {
                self.docked.settings.locked = locked;
                self.docked_change(cx, move |settings| settings.locked = locked);
            }
            DockedAct::Beside { id, edge } => {
                self.docked_change(cx, move |settings| {
                    let current = settings.effective_layout();
                    let anchor = settings.selected_id.clone().and_then(|selected| current.path_of(&selected)).unwrap_or_default();
                    let layout = current.removing(&id, true).splitting(&anchor, &id, edge);
                    settings.apply(&layout);
                });
            }
            DockedAct::Single => self.docked_change(cx, |settings| settings.apply(&Layout::App(None))),
            DockedAct::Quit { id, force } => {
                if let Some(entry) = entry(self, &id) {
                    self.docked_desktop(cx, move |desktop| desktop.quit(&entry, force));
                }
            }
            DockedAct::Open(id) => {
                self.run(Act::ShowAll, window, cx);
                self.run(Act::ShowMainView(baboon_core::window::MainView::DockedApps), window, cx);
                self.run(Act::Docked(DockedAct::Pick(id)), window, cx);
                return;
            }
            DockedAct::Split { stacked } => {
                let settings = &self.docked.settings;
                let Some(first) = settings.selected().map(|app| app.id().to_string()) else { return };
                let index = settings.apps.iter().position(|app| app.id() == first).unwrap_or(0);
                let second = settings
                    .apps
                    .iter()
                    .skip(index + 1)
                    .chain(settings.apps.iter())
                    .find(|app| app.id() != first)
                    .map(|app| app.id().to_string());
                let layout = Layout::split(stacked, 0.5, Layout::App(Some(first)), Layout::App(second));
                self.docked_change(cx, move |settings| settings.apply(&layout));
            }
            DockedAct::Place { id, path, edge } => {
                self.docked.row_preview = None;
                self.docked.drop_zone = None;
                self.docked_change(cx, move |settings| {
                    let current = settings.effective_layout();
                    // Either way the app leaves the pane it was in, so it is in one pane at most.
                    let next = match edge {
                        Some(edge) => current.splitting(&path, &id, edge),
                        None => current.placing(&id, &path),
                    };
                    settings.apply(&next);
                    settings.selected_id = Some(id.clone());
                    settings.reconcile();
                });
            }
            DockedAct::ClosePane(path) => self.docked_change(cx, move |settings| {
                let current = settings.effective_layout();
                let next = current.replacing(&path, Layout::App(None)).removing_empty_pane(&path);
                settings.apply(&next);
            }),
            DockedAct::PaneMenu(path) => {
                let layout = self.docked.settings.effective_layout();
                let app = match layout.at(&path) {
                    Some(Layout::App(Some(id))) => entry(self, id),
                    _ => None,
                };
                let mut items = Vec::new();
                match &app {
                    Some(app) => items.push(MenuItem::Header(app.name.clone())),
                    None => {
                        for each in &self.docked.settings.apps {
                            items.push(MenuItem::action(
                                format!("Fill with {}", each.name),
                                Act::Docked(DockedAct::Place { id: each.id().to_string(), path: path.clone(), edge: None }),
                            ));
                        }
                    }
                }
                if layout.is_split() {
                    if !items.is_empty() {
                        items.push(MenuItem::Separator);
                    }
                    items.push(MenuItem::action("Close This Pane", Act::Docked(DockedAct::ClosePane(path.clone()))));
                }
                if let Some(app) = app.filter(|app| self.docked.running.contains(app.id())) {
                    items.push(MenuItem::action(
                        format!("Quit {}", app.name),
                        Act::Docked(DockedAct::Quit { id: app.id().to_string(), force: false }),
                    ));
                }
                if !items.is_empty() {
                    self.open_menu(window.mouse_position(), items, cx);
                }
                return;
            }
            DockedAct::Reorder { id, index } => {
                self.docked.row_preview = None;
                self.docked.settings.move_to(&id, index);
                self.docked_change(cx, move |settings| settings.move_to(&id, index));
            }
            DockedAct::Presets => {
                let settings = &self.docked.settings;
                let mut items = Vec::new();
                if settings.presets.is_empty() {
                    items.push(MenuItem::Action {
                        title: "No Presets Yet".into(),
                        glyph: None,
                        checked: false,
                        enabled: false,
                        act: Act::Docked(DockedAct::Presets),
                    });
                }
                for preset in &settings.presets {
                    items.push(MenuItem::checked(
                        preset.name.clone(),
                        preset.layout == settings.layout,
                        Act::Docked(DockedAct::ApplyPreset(preset.id)),
                    ));
                }
                items.push(MenuItem::Separator);
                items.push(MenuItem::Action {
                    title: "Save Layout as Preset…".into(),
                    glyph: None,
                    checked: false,
                    enabled: settings.layout.is_split(),
                    act: Act::Docked(DockedAct::NamePreset),
                });
                if !settings.presets.is_empty() {
                    items.push(MenuItem::Submenu {
                        title: "Forget Preset".into(),
                        items: settings
                            .presets
                            .iter()
                            .map(|preset| MenuItem::action(preset.name.clone(), Act::Docked(DockedAct::ForgetPreset(preset.id))))
                            .collect(),
                    });
                }
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
            DockedAct::ApplyPreset(id) => {
                let Some(layout) = self.docked.settings.presets.iter().find(|preset| preset.id == id).map(|preset| preset.layout.clone())
                else {
                    return;
                };
                self.docked_change(cx, move |settings| settings.apply(&layout));
            }
            DockedAct::ForgetPreset(id) => self.docked_change(cx, move |settings| settings.presets.retain(|preset| preset.id != id)),
            DockedAct::NamePreset => {
                if !self.docked.settings.layout.is_split() {
                    return;
                }
                let (hint, caret, selection) = (self.palette.tertiary(), self.palette.accent, self.palette.accent.opacity(0.3));
                let field = cx.new(|cx| {
                    let mut input = TextInput::new("Name", cx);
                    input.colors(hint, caret, selection);
                    input
                });
                self.docked.naming_subscription =
                    Some(cx.subscribe_in(&field, window, |this: &mut Shell, _, event: &InputEvent, window, cx| match event {
                        InputEvent::Submitted(_) => this.run(Act::Docked(DockedAct::SavePreset), window, cx),
                        InputEvent::Cancelled => this.run(Act::Docked(DockedAct::CancelPreset), window, cx),
                        InputEvent::Changed(_) => cx.notify(),
                    }));
                window.focus(&gpui::Focusable::focus_handle(&field, cx), cx);
                self.docked.naming = Some(field);
            }
            DockedAct::SavePreset => {
                let Some(field) = &self.docked.naming else { return };
                let name = field.read(cx).text().trim().to_string();
                if name.is_empty() {
                    return;
                }
                self.docked.naming = None;
                self.docked.naming_subscription = None;
                // A preset is kept under its name: saving one again replaces it.
                self.docked_change(cx, move |settings| {
                    if !settings.layout.is_split() {
                        return;
                    }
                    let layout = settings.layout.clone();
                    settings.presets.retain(|preset| preset.name != name);
                    settings.presets.push(Preset { id: Uuid::new_v4(), name, layout });
                });
            }
            DockedAct::CancelPreset => {
                self.docked.naming = None;
                self.docked.naming_subscription = None;
            }
            DockedAct::OpenApp(id) => self.docked_open(&id, cx),
            DockedAct::LookAgain => self.docked_refresh(window, cx),
            DockedAct::GrantAccess => {
                // The system's own prompt, then its settings: only the app asks, never a test.
                self.run(Act::RequestAccessibility, window, cx);
                self.docked_recheck(cx);
            }
            DockedAct::Recheck => self.docked_recheck(cx),
            DockedAct::BarMenu(id) => {
                let Some(app) = entry(self, &id) else { return };
                let mut items = vec![MenuItem::action(format!("Open {}", app.name), Act::Docked(DockedAct::Open(id.clone())))];
                if self.docked.running.contains(&id) {
                    items.push(MenuItem::Separator);
                    items.push(MenuItem::action(
                        format!("Quit {}", app.name),
                        Act::Docked(DockedAct::Quit { id: id.clone(), force: false }),
                    ));
                    items.push(MenuItem::action(
                        format!("Force Quit {}", app.name),
                        Act::Docked(DockedAct::Quit { id: id.clone(), force: true }),
                    ));
                }
                items.push(MenuItem::Separator);
                items.push(MenuItem::action("Remove from Top Bar", Act::Docked(DockedAct::TopBar { id, on: false })));
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
            DockedAct::Menu(id) => {
                let settings = &self.docked.settings;
                let Some(app) = entry(self, &id) else { return };
                let running = self.docked.running.contains(&id);
                let on_bar = settings.is_in_top_bar(&id);
                let mut items =
                    vec![MenuItem::Header(app.name.clone()), MenuItem::action("Show", Act::Docked(DockedAct::Pick(id.clone())))];
                if settings.selected_id.as_deref() != Some(id.as_str()) && settings.selected_id.is_some() {
                    items.push(MenuItem::action(
                        "Show Beside, on the Right",
                        Act::Docked(DockedAct::Beside { id: id.clone(), edge: Edge::Right }),
                    ));
                    items.push(MenuItem::action(
                        "Show Beside, Below",
                        Act::Docked(DockedAct::Beside { id: id.clone(), edge: Edge::Bottom }),
                    ));
                }
                if settings.layout.is_split() {
                    items.push(MenuItem::action("One App at a Time", Act::Docked(DockedAct::Single)));
                }
                items.push(MenuItem::Separator);
                items.push(MenuItem::checked("In the Top Bar", on_bar, Act::Docked(DockedAct::TopBar { id: id.clone(), on: !on_bar })));
                items.push(MenuItem::action("Reveal in Finder", Act::RevealInFinder(app.path.clone())));
                items.push(MenuItem::action("Copy Path", Act::CopyText(app.path.clone())));
                if running {
                    items.push(MenuItem::Separator);
                    items.push(MenuItem::action("Quit", Act::Docked(DockedAct::Quit { id: id.clone(), force: false })));
                    items.push(MenuItem::action("Force Quit", Act::Docked(DockedAct::Quit { id: id.clone(), force: true })));
                }
                items.push(MenuItem::Separator);
                items.push(MenuItem::action("Remove from the Dock", Act::Docked(DockedAct::Remove(id))));
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
        }
        cx.notify();
    }
}

// MARK: Drawing

fn tile(shell: &Shell, app: &Entry, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let view = &shell.docked;
    let id = app.id().to_string();
    let showing = view.settings.showing().iter().any(|entry| entry.id() == id);
    let running = view.running.contains(&id);
    // Where the tile is drawn, for a drag along the row to count the tiles left of the pointer.
    let (tiles, probe_id) = (view.tiles.clone(), id.clone());
    let probe = canvas(
        move |bounds: Bounds<Pixels>, _, _| {
            if let Ok(mut tiles) = tiles.lock() {
                tiles.insert(probe_id.clone(), bounds);
            }
        },
        |_, _, _, _| (),
    )
    .absolute()
    .size_full();
    let make = crate::pane_drag::label(palette);
    let dragged = DraggedApp { id: id.clone(), name: app.name.clone() };
    let tip = match (running, showing) {
        (true, true) => format!("{} — running, docked", app.name),
        (true, false) => format!("{} — running", app.name),
        _ => app.name.clone(),
    };
    let (pick, menu) = (id.clone(), id.clone());
    // The icon in a ring of its own: the accent's while the app shows, a wash under the pointer.
    let face = div()
        .flex()
        .items_center()
        .justify_center()
        .size(pt(TILE_ICON + 14.0))
        .rounded_full()
        .border_1()
        .border_color(if showing { selection_edge(palette) } else { gpui::transparent_black() })
        .map(|this| {
            if showing {
                this.bg(selection(palette))
            } else {
                this.group_hover(SharedString::from(format!("docked-tile-{id}")), |style| style.bg(palette.primary(0.1)))
            }
        })
        .child(app_face(shell, app, TILE_ICON));
    let tile = div()
        .id(SharedString::from(format!("docked-tile-{id}")))
        .group(SharedString::from(format!("docked-tile-{id}")))
        .relative()
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(pt(2.0))
        .w(pt(70.0))
        // The row's whole height is the target.
        .h(pt(ROW))
        .cursor_pointer()
        .child(probe)
        .child(face)
        .child(div().size(pt(4.0)).rounded_full().bg(if running { palette.secondary() } else { gpui::transparent_black() }))
        .tip(palette, tip)
        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Docked(DockedAct::Pick(pick.clone())), window, cx)))
        // Dragged along the row it moves there; into the area, it takes a pane.
        .on_drag(dragged, move |dragged: &DraggedApp, _, _, cx| make(&dragged.name, "dock", cx))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, window, cx| this.run(Act::Docked(DockedAct::Menu(menu.clone())), window, cx)),
        );
    // The click that brings the app forward picks the tile, too.
    crate::first_click::launcher(shell, tile).into_any_element()
}

/// The apps' icons in the row: the Dock's size, since the icon is all there is to know one by.
const TILE_ICON: f32 = 40.0;
/// The row over the docked windows.
const ROW: f32 = 84.0;

/// An app's own icon, or its first letter until the icon has been read.
fn app_face(shell: &Shell, app: &Entry, size: f32) -> AnyElement {
    match shell.app_icons.image(&app.path) {
        Some(image) => gpui::img(image).flex_none().size(pt(size)).into_any_element(),
        // An icon has a margin of its own round its tile; the letter's tile keeps the same.
        None => letter_face(&shell.palette, &app.name, size * 0.82).into_any_element(),
    }
}

fn letter_face(palette: &crate::theme::Palette, name: &str, size: f32) -> Div {
    let letter: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(pt(size))
        .rounded(pt(size * 0.27))
        .bg(palette.primary(0.14))
        .text_size(pt(size * 0.47))
        .font_weight(FontWeight::BOLD)
        .text_color(palette.text())
        .child(letter)
}

/// Settings → Docked Apps: the apps, each with where it is and whether it is in the top bar.
pub fn settings_apps(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    use crate::forms::{footer, line, note, section};
    use baboon_core::docked::control::Phase;
    let palette = &shell.palette;
    let settings = &shell.docked.settings;
    let mut rows: Vec<AnyElement> = Vec::new();
    if settings.apps.is_empty() {
        rows.push(
            note(palette, "No apps yet. Add App… chooses one on this Mac — a browser, a mail app, a notebook — and docks it at once.")
                .into_any_element(),
        );
    }
    for app in &settings.apps {
        let id = app.id().to_string();
        let on_bar = settings.is_in_top_bar(&id);
        let missing = shell.docked.status(&id).phase == Phase::NotInstalled;
        let (bar, gone, path) = (id.clone(), id.clone(), app.path.clone());
        rows.push(
            line()
                .min_h(pt(46.0))
                .child(app_face(shell, app, 26.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(app.name.clone()))
                        .child(div().truncate().text_size(pt(11.0)).text_color(palette.secondary()).child(app.path.clone())),
                )
                .when(missing, |this| {
                    this.child(
                        div()
                            .id(SharedString::from(format!("docked-missing-{id}")))
                            .child(icon("warning").size(pt(13.0)).text_color(palette.orange()))
                            .tip(palette, "Not found on this Mac"),
                    )
                })
                .child(
                    div()
                        .id(SharedString::from(format!("docked-topbar-{id}")))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(pt(7.0))
                        .cursor_pointer()
                        .child(div().text_size(pt(12.0)).text_color(palette.secondary()).child("Top bar"))
                        .child(crate::settings::switch(palette, on_bar))
                        .tip(
                            palette,
                            format!("Also show {} in the top bar, beside the Docked Apps tab: one click there opens it", app.name),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run(Act::Docked(DockedAct::TopBar { id: bar.clone(), on: !on_bar }), window, cx)
                        })),
                )
                .child(
                    icon_button(palette, SharedString::from(format!("docked-reveal-{id}")), "folder", 13.0)
                        .tip(palette, "Reveal in Finder")
                        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::RevealInFinder(path.clone()), window, cx))),
                )
                .child(
                    icon_button(palette, SharedString::from(format!("docked-remove-{id}")), "minus-circle", 13.0)
                        .tip(palette, format!("Remove {} from the docked apps", app.name))
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.run(Act::Docked(DockedAct::Remove(gone.clone())), window, cx)),
                        ),
                )
                .into_any_element(),
        );
    }
    rows.push(
        line()
            .child(
                pill_button(palette, "docked-settings-add", Some("plus"), "Add App…", false)
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::Docked(DockedAct::Choose), window, cx))),
            )
            .into_any_element(),
    );
    section(palette, Some("Apps"), rows).child(footer(
        palette,
        "This is the order of the row on the tab: drag an icon along it to move it. An app is found again after it is renamed or moved. Top bar puts its icon beside the Docked Apps tab too.",
    ))
}

/// The docked apps chosen for the top bar, after the Docked Apps tab: each its icon, the
/// Dock's dot while it runs, a ring on the one showing. One click opens the tab on it.
pub fn bar_apps(shell: &Shell, cx: &mut Context<Shell>) -> Option<Div> {
    use baboon_core::window::MainView;
    if !shell.selection.available.contains(&MainView::DockedApps) {
        return None;
    }
    let palette = &shell.palette;
    let view = &shell.docked;
    let apps = view.settings.top_bar_apps();
    if apps.is_empty() {
        return None;
    }
    let on_page = shell.selection.workbench.is_none() && shell.selection.main_view == MainView::DockedApps;
    let mut row = div().flex().flex_none().items_center();
    let (lit, rim) = crate::controls::bar_hover(palette);
    let (shown, shown_rim) = crate::controls::bar_selection(palette);
    for app in apps {
        let id = app.id().to_string();
        let showing = on_page && view.settings.showing().iter().any(|entry| entry.id() == id);
        let running = view.running.contains(&id);
        let face = match shell.app_icons.image(&app.path) {
            Some(image) => gpui::img(image).flex_none().size(pt(21.0)).into_any_element(),
            None => letter_face(palette, &app.name, 21.0).into_any_element(),
        };
        let (open, menu) = (id.clone(), id.clone());
        row = row.child(crate::first_click::launcher(
            shell,
            div()
                .id(SharedString::from(format!("docked-bar-{id}")))
                .group(SharedString::from(format!("docked-bar-{id}")))
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(pt(baboon_core::toolbar::BAR_APP))
                .h(pt(crate::topbar::HEIGHT))
                .cursor_pointer()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(pt(crate::topbar::PILL))
                        .rounded_full()
                        .border_1()
                        .border_color(if showing { shown_rim } else { gpui::transparent_black() })
                        .when(showing, |this| this.bg(shown))
                        .when(!showing, |this| {
                            this.group_hover(SharedString::from(format!("docked-bar-{id}")), move |style| style.bg(lit).border_color(rim))
                        })
                        .child(face),
                )
                // The Dock's dot, under the ring: it marks, it takes no click of its own.
                .child(
                    div()
                        .absolute()
                        .bottom(pt(2.5))
                        .left(pt(baboon_core::toolbar::BAR_APP / 2.0 - 1.5))
                        .size(pt(3.0))
                        .rounded_full()
                        .bg(if running { palette.primary(0.6) } else { gpui::transparent_black() }),
                )
                .tip(
                    palette,
                    if running {
                        format!("{} — running. Click to open it in Docked Apps.", app.name)
                    } else {
                        format!("{} — click to open it in Docked Apps", app.name)
                    },
                )
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Docked(DockedAct::Open(open.clone())), window, cx)))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, window, cx| this.run(Act::Docked(DockedAct::BarMenu(menu.clone())), window, cx)),
                ),
        ));
    }
    Some(row)
}

/// One of the row's layout buttons: the layout's glyph, at full strength while it is in use.
fn layout_button(
    palette: &Palette,
    id: &'static str,
    glyph: &'static str,
    current: bool,
    tip: &'static str,
    act: DockedAct,
    cx: &mut Context<Shell>,
) -> AnyElement {
    icon_button_tinted(palette, id, glyph, 16.0, current.then(|| palette.text()))
        .when(current, |this| this.bg(palette.primary(0.1)))
        .tip(palette, tip)
        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Docked(act.clone()), window, cx)))
        .into_any_element()
}

/// The little card that asks for a preset's name, under the row's end.
fn naming_card(palette: &Palette, field: &Entity<TextInput>, cx: &mut Context<Shell>) -> Div {
    let typed = !field.read(cx).text().trim().is_empty();
    div()
        .absolute()
        .top(pt(ROW + 2.0))
        .right(pt(14.0))
        .w(pt(280.0))
        .flex()
        .flex_col()
        .gap(pt(8.0))
        .p(pt(12.0))
        .rounded(pt(10.0))
        .bg(palette.editor)
        .border_1()
        .border_color(palette.primary(0.16))
        .shadow_lg()
        .occlude()
        .child(div().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).child("Save this layout as a preset"))
        .child(
            div()
                .text_size(pt(11.5))
                .text_color(palette.secondary())
                .child("The panes and which app is in each. Presets are in the layouts menu at the row's end."),
        )
        .child(crate::sheets::boxed(palette, field))
        .child(
            div()
                .flex()
                .justify_end()
                .gap(pt(6.0))
                .child(
                    pill_button(palette, "docked-preset-cancel", None, "Cancel", false)
                        .on_click(cx.listener(|this, _, window, cx| this.run(Act::Docked(DockedAct::CancelPreset), window, cx))),
                )
                .child(
                    pill_button(palette, "docked-preset-save", None, "Save", true)
                        .when(!typed, |this| this.opacity(0.5))
                        .on_click(cx.listener(|this, _, window, cx| this.run(Act::Docked(DockedAct::SavePreset), window, cx))),
                ),
        )
}

/// What a pane says while its app's window is not over it — opening, gone, quit, hidden, the
/// permission missing — with the buttons that put it right; or that it is docked there.
fn pane_words(shell: &Shell, app: &Entry) -> (String, String, Vec<(String, Act)>) {
    use baboon_core::docked::control::Phase;
    let name = &app.name;
    let id = app.id().to_string();
    let open = |label: String| (label, Act::Docked(DockedAct::OpenApp(id.clone())));
    match shell.docked.status(&id).phase {
        Phase::Idle | Phase::Launching => (
            format!("Opening {name}…"),
            format!("{name}'s own window goes here, and follows this window when it moves or resizes."),
            Vec::new(),
        ),
        Phase::Docked if shell.docked.settings.locked => (
            format!("{name} is docked here"),
            "Its window sits over this area, locked to it, and follows this window wherever it goes. Unlock (the lock at the end of the row, or a double-click on the tab) to move it freely.".into(),
            Vec::new(),
        ),
        Phase::Docked => (
            format!("{name} is open, unlocked"),
            "Its window is wherever you put it. Lock (the lock at the end of the row, or a double-click on the tab) to bring every docked window back here.".into(),
            vec![("Lock".into(), Act::Docked(DockedAct::Lock(true)))],
        ),
        Phase::NotInstalled => (
            format!("{name} isn't on this Mac any more"),
            format!(
                "It was at {}{}. Put it back, then Refresh (⌘R), or remove it in Settings.",
                app.path,
                app.bundle_id.as_deref().map(|bundle| format!(" ({bundle})")).unwrap_or_default()
            ),
            vec![("Look Again".into(), Act::Docked(DockedAct::LookAgain)), ("Remove".into(), Act::Docked(DockedAct::Remove(id.clone())))],
        ),
        Phase::NeedsAccessibility => (
            "Baboon.sh needs Accessibility access".into(),
            format!("Placing {name}'s window here means moving another app's window, which macOS allows only with the Accessibility permission (System Settings → Privacy & Security → Accessibility). Nothing else is read or sent."),
            vec![
                ("Open Accessibility Settings".into(), Act::Docked(DockedAct::GrantAccess)),
                ("Re-check".into(), Act::Docked(DockedAct::Recheck)),
            ],
        ),
        Phase::NoWindow => (
            format!("{name} has no window open"),
            "The app is running without a window to dock — its window was closed.".into(),
            vec![open("Open a Window".into())],
        ),
        Phase::Quit => (format!("{name} quit"), "It was docked here and has exited.".into(), vec![open(format!("Open {name}"))]),
        Phase::HiddenByUser => (
            format!("{name} is hidden"),
            format!("It was hidden from inside {name} (⌘H). Showing it puts its window back here."),
            vec![open(format!("Show {name}"))],
        ),
        Phase::FullScreen => (
            format!("Leave full screen to dock {name}"),
            format!("A full-screen window has a Space of its own that another app's window cannot join. {name}'s window comes back here when this window leaves full screen."),
            Vec::new(),
        ),
        Phase::Failed(reason) => (format!("{name} could not be opened"), reason, vec![open("Try Again".into())]),
    }
}

/// A pane of the area: the app docked there and how it is, or an empty place to fill.
fn pane_placeholder(shell: &Shell, pane: &baboon_core::docked::Pane, split: bool, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.docked;
    let settings = &view.settings;
    let app = pane.app.as_deref().and_then(|id| settings.apps.iter().find(|app| app.id() == id));
    let menu_path = pane.path.clone();
    let mut card = div()
        .id(SharedString::from(format!("docked-pane-{:?}", pane.path)))
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(pt(10.0))
        .px(pt(24.0))
        .rounded(pt(10.0))
        .border_1()
        .border_color(palette.primary(if app.is_some() { 0.1 } else { 0.2 }))
        .when(app.is_none(), |this| this.border_dashed())
        .bg(palette.primary(0.03))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, window, cx| this.run(Act::Docked(DockedAct::PaneMenu(menu_path.clone())), window, cx)),
        );
    match app {
        Some(app) => {
            let (title, message, buttons) = pane_words(shell, app);
            card = card
                .child(app_face(shell, app, 48.0))
                .child(div().text_center().text_size(pt(15.0)).font_weight(FontWeight::SEMIBOLD).text_color(palette.text()).child(title))
                .child(div().max_w(pt(380.0)).text_center().text_size(pt(13.0)).text_color(palette.secondary()).child(message))
                .child(div().flex().gap(pt(8.0)).children(buttons.into_iter().enumerate().map(|(index, (label, act))| {
                    pill_button(palette, SharedString::from(format!("docked-pane-act-{}-{index}", app.id())), None, label, index == 0)
                        .on_click(cx.listener(move |this, _, window, cx| this.run(act.clone(), window, cx)))
                })));
        }
        None => {
            let (fill_path, close_path) = (pane.path.clone(), pane.path.clone());
            card = card
                .child(icon("plus").size(pt(24.0)).text_color(palette.tertiary()))
                .child(div().text_size(pt(12.5)).text_color(palette.secondary()).child(if split {
                    "Drop an app here"
                } else {
                    "Empty — pick an app in the row"
                }))
                .child(
                    div()
                        .flex()
                        .gap(pt(8.0))
                        .when(!settings.apps.is_empty() && split, |this| {
                            this.child(
                                pill_button(palette, SharedString::from(format!("docked-fill-{:?}", fill_path)), None, "Fill with…", false)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.run(Act::Docked(DockedAct::PaneMenu(fill_path.clone())), window, cx)
                                    })),
                            )
                        })
                        .when(split, |this| {
                            this.child(
                                pill_button(
                                    palette,
                                    SharedString::from(format!("docked-close-{:?}", close_path)),
                                    None,
                                    "Close Pane",
                                    false,
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.run(Act::Docked(DockedAct::ClosePane(close_path.clone())), window, cx)
                                })),
                            )
                        }),
                );
        }
    }
    // Where a tile dragged over this pane would land: its middle takes it over, an edge splits it.
    let zone = view.drop_zone.as_ref().filter(|zone| zone.path == pane.path && cx.has_active_drag());
    let tint = zone.map(|zone| {
        let part = baboon_core::docked::zone_rect(zone.edge, (1.0, 1.0));
        div()
            .absolute()
            .left(gpui::relative(part.x as f32))
            .top(gpui::relative(part.y as f32))
            .w(gpui::relative(part.width as f32))
            .h(gpui::relative(part.height as f32))
            .rounded(pt(10.0))
            .bg(palette.accent.opacity(0.22))
            .border_2()
            .border_color(palette.accent)
    });
    div().relative().size_full().child(card).children(tint)
}

pub fn page(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.docked;
    let settings = &view.settings;
    let dragging = cx.has_active_drag();
    // The row's order, or the order a drag along it would leave.
    let order: Vec<&Entry> = match view.row_preview.as_ref().filter(|_| dragging) {
        Some(ids) => ids.iter().filter_map(|id| settings.apps.iter().find(|app| app.id() == id)).collect(),
        None => settings.apps.iter().collect(),
    };
    let mut tiles = div().flex().items_center().gap(pt(6.0));
    for app in order {
        tiles = tiles.child(tile(shell, app, cx));
    }
    tiles = tiles.child(
        icon_button(palette, "docked-add", "plus", 22.0)
            .tip(palette, "Add an app: choose one on this Mac and it is docked here at once")
            .on_click(cx.listener(|this, _, window, cx| this.run(Act::Docked(DockedAct::Choose), window, cx))),
    );
    let locked = settings.locked;
    let split = settings.layout.is_split();
    let stacked = settings.layout.top_level_stacked();
    // The layout, one click each — one pane (also the reset), side by side, stacked — then the
    // presets and the lock.
    let controls = div()
        .absolute()
        .right(pt(14.0))
        .top_0()
        .bottom_0()
        .flex()
        .items_center()
        .gap(pt(2.0))
        .child(layout_button(palette, "docked-one", "window", !split, "One pane: the app picked alone. Resets the layout, closing every other pane.", DockedAct::Single, cx))
        .child(layout_button(
            palette,
            "docked-side",
            "split-right",
            split && !stacked,
            "Side by side: the app picked on the left, the next in the row on the right. Drag the grip between them to resize; drag icons from the row to place more.",
            DockedAct::Split { stacked: false },
            cx,
        ))
        .child(layout_button(palette, "docked-stacked", "split-down", split && stacked, "Stacked: the app picked above, the next in the row below.", DockedAct::Split { stacked: true }, cx))
        .child(
            icon_button_tinted(palette, "docked-presets", "bookmark", 16.0, (!settings.presets.is_empty()).then_some(palette.accent))
                .tip(palette, "Presets: keep the layout as it is now under a name, and bring a kept one back")
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::Docked(DockedAct::Presets), window, cx))),
        )
        .child(
            icon_button_tinted(
                palette,
                "docked-lock",
                if locked { "lock" } else { "unlock" },
                16.0,
                (!locked).then(|| palette.orange()),
            )
                .tip(
                    palette,
                    if locked {
                        "Locked: every docked window follows this window and is kept in place. Click to unlock them (a double-click on the Docked Apps tab does the same)."
                    } else {
                        "Unlocked: the docked windows stay wherever they are put, free to move. Click to lock them back into place (a double-click on the Docked Apps tab does the same)."
                    },
                )
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Docked(DockedAct::Lock(!locked)), window, cx))),
        );
    let row = div()
        .id("docked-row")
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w_full()
        .h(pt(ROW))
        .px(pt(14.0))
        .border_b_1()
        .border_color(palette.primary(0.08))
        .child(tiles)
        .child(controls)
        .on_drag_move::<DraggedApp>(cx.listener(|this, event: &gpui::DragMoveEvent<DraggedApp>, window, cx| {
            let dragged = event.drag(cx).clone();
            this.docked_drag_in_row(&dragged.id, event.event.position, cx);
            this.docked_overlay_follow(&dragged, event.event.position, window, cx);
        }))
        .on_drop::<DraggedApp>(cx.listener(|this, dragged: &DraggedApp, window, cx| {
            this.docked_overlay_close(cx);
            match this.docked_slot(&dragged.id, window.mouse_position()) {
                Some(index) => this.run(Act::Docked(DockedAct::Reorder { id: dragged.id.clone(), index }), window, cx),
                None => this.docked.row_preview = None,
            }
        }));

    // The area's place in the window is read where it is drawn, for the real windows.
    let cell = view.area.clone();
    let probe = canvas(
        move |bounds: Bounds<Pixels>, window, _| {
            if let Ok(mut area) = cell.lock() {
                // Moved or first drawn: one more frame, in which the windows follow it.
                if *area != Some(bounds) {
                    *area = Some(bounds);
                    window.refresh();
                }
            }
        },
        |_, _, _, _| (),
    )
    .absolute()
    .size_full();
    let mut area = div()
        .id("docked-area")
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(probe)
        .on_drag_move::<DraggedApp>(cx.listener(|this, event: &gpui::DragMoveEvent<DraggedApp>, window, cx| {
            this.docked_drag_in_area(event.event.position, cx);
            let dragged = event.drag(cx).clone();
            this.docked_overlay_follow(&dragged, event.event.position, window, cx);
        }))
        .on_drop::<DraggedApp>(cx.listener(|this, dragged: &DraggedApp, window, cx| {
            this.docked_overlay_close(cx);
            match this.docked.drop_zone.take() {
                Some(zone) => {
                    this.run(Act::Docked(DockedAct::Place { id: dragged.id.clone(), path: zone.path, edge: zone.edge }), window, cx)
                }
                None => cx.notify(),
            }
        }));
    if settings.apps.is_empty() {
        area = area.child(empty_state(
            palette,
            "dock",
            "Dock an app",
            "Any app on this Mac can sit in this tab: its window is kept over this area while the tab shows. Nothing is embedded, hidden or quit; the app stays its own.",
            Some(
                pill_button(palette, "docked-first", Some("plus"), "Add App…", true)
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::Docked(DockedAct::Choose), window, cx)))
                    .into_any_element(),
            ),
        ));
    } else {
        // The same tree the windows are placed by, with the same seam, resolved in the area's own
        // size as last drawn: the panes are where the windows go, the grips in the seams between,
        // which are this window's own and reachable between the docked windows.
        let size = view.area.lock().ok().and_then(|area| *area).map_or((1000.0, 700.0), |area| {
            (f64::from(f32::from(area.size.width)).max(1.0), f64::from(f32::from(area.size.height)).max(1.0))
        });
        let layout = shell.docked_layout();
        let split = layout.is_split();
        let (panes, dividers) = layout.resolve(Rect::new(0.0, 0.0, size.0, size.1), PANE_GAP);
        let place = |rect: &Rect| {
            div()
                .absolute()
                .left(gpui::relative((rect.x / size.0) as f32))
                .top(gpui::relative((rect.y / size.1) as f32))
                .w(gpui::relative((rect.width / size.0) as f32))
                .h(gpui::relative((rect.height / size.1) as f32))
        };
        // Each placeholder where its window goes: the pane inset as the window is.
        for pane in &panes {
            let frame = baboon_core::docked::inset(pane.rect, baboon_core::docked::EDGE_INSET, Some(baboon_core::docked::BOTTOM_INSET));
            area = area.child(place(&frame).child(pane_placeholder(shell, pane, split, cx)));
        }
        for divider in dividers {
            let held = view.dividing.as_ref().is_some_and(|dividing| dividing.path == divider.path);
            let path = divider.path.clone();
            let grip = div().rounded_full().bg(if held { palette.accent.opacity(0.9) } else { palette.primary(0.25) }).map(|this| {
                if divider.stacked {
                    this.w(pt(48.0)).h(pt(3.0))
                } else {
                    this.w(pt(3.0)).h(pt(48.0))
                }
            });
            area = area.child(
                place(&divider.rect).child(
                    div()
                        .id(SharedString::from(format!("docked-divider-{:?}", divider.path)))
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .map(|this| if divider.stacked { this.cursor_row_resize() } else { this.cursor_col_resize() })
                        .hover(|style| style.opacity(0.9))
                        .child(grip)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.docked_hold_divider(path.clone(), cx);
                                cx.stop_propagation();
                            }),
                        ),
                ),
            );
        }
    }
    let mut page = div().relative().flex().flex_col().size_full().child(row).child(area);
    if let Some(field) = &view.naming {
        page = page.child(naming_card(palette, field, cx));
    }
    page
}

/// While a divider is held the whole window follows the pointer, wherever it goes.
pub fn overlay(shell: &Shell, cx: &mut Context<Shell>) -> Option<Div> {
    let stacked = shell.docked.dividing.as_ref().and_then(|dividing| match shell.docked_layout().at(&dividing.path) {
        Some(Layout::Split(split)) => Some(split.stacked),
        _ => None,
    })?;
    Some(
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .map(|this| if stacked { this.cursor_row_resize() } else { this.cursor_col_resize() })
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if event.pressed_button != Some(MouseButton::Left) {
                    // Let go outside the window: the release never arrived.
                    this.docked_drop_divider(cx);
                    return;
                }
                this.docked_drag_divider(event.position, cx);
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.docked_drop_divider(cx))),
    )
}

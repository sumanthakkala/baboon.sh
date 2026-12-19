//! Docked Apps: any app on this Mac kept over the area under a Dock-like row.
//!
//! These are other processes' windows, not views: macOS cannot embed one, so the page keeps
//! each docked app's window over its pane of the area. The page resolves the layout tree in
//! its own space for the placeholders; `Desktop` puts the real windows there, off the
//! window's thread (an Accessibility call waits on the other app, and a stuck app must not
//! stall this one). Nothing is hidden or quit by this app except the row's own Quit.
//! Unlocked, nothing is placed: a pick only brings the app forward.

use crate::controls::{empty_state, icon_button, pill_button};
use crate::icons::icon;
use crate::menu::MenuItem;
use crate::shell::{Act, Shell};
use crate::theme::pt;
use crate::tip::Tipped;
use baboon_core::docked::{Edge, Entry, Layout, Settings};
use baboon_core::windows::Rect;
use gpui::{canvas, div, prelude::*, px, AnyElement, Bounds, Context, Div, FontWeight, MouseButton, Pixels, SharedString, Window};
use std::sync::{Arc, Mutex};

/// What the page asks of the Mac. The app's is Accessibility and LaunchServices; a test's
/// writes down what it was asked and touches nothing.
pub trait Desktop: Send {
    fn running(&mut self, entry: &Entry) -> bool;
    /// Launches the app if need be and brings it forward.
    fn show(&mut self, entry: &Entry);
    /// Puts the app's window at a frame in screen coordinates; false when it has no window yet.
    fn place(&mut self, entry: &Entry, frame: Rect) -> bool;
    fn quit(&mut self, entry: &Entry, force: bool);
}

/// The Mac itself.
pub struct Mac;

impl Mac {
    fn pids(entry: &Entry) -> Vec<i32> {
        entry.bundle_id.as_deref().map(baboon_core::ax::running_bundle).unwrap_or_default()
    }
}

impl Desktop for Mac {
    fn running(&mut self, entry: &Entry) -> bool {
        !Mac::pids(entry).is_empty()
    }

    fn show(&mut self, entry: &Entry) {
        let _ = baboon_core::shell::run("/usr/bin/open", &["-a", &entry.path], None, std::time::Duration::from_secs(10));
    }

    fn place(&mut self, entry: &Entry, frame: Rect) -> bool {
        if !baboon_core::ax::is_trusted() {
            return false;
        }
        for pid in Mac::pids(entry) {
            let Some(app) = baboon_core::ax::Element::application(pid) else { continue };
            let window = app.element("AXMainWindow").or_else(|| app.elements("AXWindows").into_iter().next());
            if let Some(window) = window {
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
}

/// The side of the square the page resolves the layout into for its placeholders: large
/// enough that a split's smallest pane, kept in points, does not swallow it.
const UNIT: f64 = 10_000.0;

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
}

#[derive(Default)]
pub struct DockedView {
    pub settings: Settings,
    pub loaded: bool,
    pub desktop: Option<Arc<Mutex<Box<dyn Desktop>>>>,
    /// Which docked apps are running, by id, as last looked.
    pub running: std::collections::HashSet<String>,
    /// Reads an application's icon as a picture's bytes, given its path: the system's in the
    /// running app. None under test unless the test hands one in, and then a tile is its letter.
    pub icon_reader: Option<IconReader>,
    /// The icons read, by app id: each read once, off the main thread, and never by a view.
    icons: std::collections::HashMap<String, Arc<gpui::Image>>,
    icons_asked: std::collections::HashSet<String>,
    /// The area under the row in the window's own coordinates, as last drawn.
    area: Arc<Mutex<Option<Bounds<Pixels>>>>,
    /// A placement is under way; a change during it keeps one more pass.
    placing: bool,
    again: bool,
    showing: bool,
}

pub type IconReader = Arc<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>;

impl DockedView {
    pub fn icon(&self, id: &str) -> Option<Arc<gpui::Image>> {
        self.icons.get(id).cloned()
    }
}

impl Shell {
    /// Reads the icon of every docked app not asked for yet. An app with no readable icon is
    /// not asked for again until the list is read anew by Refresh.
    pub(crate) fn docked_icons(&mut self, cx: &mut Context<Self>) {
        let Some(reader) = self.docked.icon_reader.clone() else { return };
        let ids: std::collections::HashSet<String> = self.docked.settings.apps.iter().map(|app| app.id().to_string()).collect();
        self.docked.icons.retain(|id, _| ids.contains(id));
        self.docked.icons_asked.retain(|id| ids.contains(id));
        let wanted: Vec<(String, String)> = self
            .docked
            .settings
            .apps
            .iter()
            .filter(|app| !self.docked.icons_asked.contains(app.id()))
            .map(|app| (app.id().to_string(), app.path.clone()))
            .collect();
        if wanted.is_empty() {
            return;
        }
        self.docked.icons_asked.extend(wanted.iter().map(|(id, _)| id.clone()));
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { wanted.into_iter().filter_map(|(id, path)| Some((id, reader(&path)?))).collect::<Vec<_>>() })
                .await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                for (id, bytes) in read {
                    if let Some(format) = crate::pulls::picture_format(&bytes) {
                        shell.docked.icons.insert(id, Arc::new(gpui::Image::from_bytes(format, bytes)));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn docked_change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Settings) + Send + 'static) {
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
                shell.docked_place(None, cx);
                cx.notify();
            },
        );
    }

    /// The apps chosen, read once, for a list of them outside the page.
    pub(crate) fn docked_load(&mut self, cx: &mut Context<Self>) {
        if !self.docked.loaded && self.has_engine() {
            self.docked_change(cx, |_| {});
        }
    }

    /// The page is on screen, or left it.
    pub fn docked_visible(&mut self, visible: bool, window: &Window, cx: &mut Context<Self>) {
        if visible && !self.docked.loaded && self.has_engine() {
            self.docked_change(cx, |_| {});
        }
        self.docked.showing = visible;
        if visible {
            self.docked_place(Some(window), cx);
        }
    }

    /// The area under the row, in screen coordinates.
    fn docked_area(&self, window: &Window) -> Option<Rect> {
        let area = (*self.docked.area.lock().ok()?)?;
        let origin = window.bounds().origin;
        Some(Rect::new(
            f64::from(f32::from(origin.x + area.origin.x)),
            f64::from(f32::from(origin.y + area.origin.y)),
            f64::from(f32::from(area.size.width)),
            f64::from(f32::from(area.size.height)),
        ))
    }

    /// Puts every showing app's window over its pane and looks at which apps run: one pass at
    /// a time on a background thread, with one trailing pass for a change that came during it.
    /// Unlocked, nothing is moved.
    pub fn docked_place(&mut self, window: Option<&Window>, cx: &mut Context<Self>) {
        let Some(desktop) = self.docked.desktop.clone() else { return };
        if self.docked.placing {
            self.docked.again = true;
            return;
        }
        let settings = &self.docked.settings;
        let area = window.and_then(|window| self.docked_area(window));
        let targets: Vec<(Entry, Rect)> = match area {
            Some(area) if self.docked.showing && settings.locked => baboon_core::docked::targets(&settings.effective_layout(), area)
                .into_iter()
                .filter_map(|(id, frame)| Some((settings.apps.iter().find(|app| app.id() == id)?.clone(), frame)))
                .collect(),
            _ => Vec::new(),
        };
        let apps = settings.apps.clone();
        self.docked.placing = true;
        cx.spawn(async move |this, cx| {
            let running = cx
                .background_executor()
                .spawn(async move {
                    let mut desktop = desktop.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    for (entry, frame) in &targets {
                        desktop.place(entry, *frame);
                    }
                    apps.iter().filter(|app| desktop.running(app)).map(|app| app.id().to_string()).collect::<std::collections::HashSet<_>>()
                })
                .await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                shell.docked.placing = false;
                if shell.docked.running != running {
                    shell.docked.running = running;
                    cx.notify();
                }
                if std::mem::take(&mut shell.docked.again) {
                    shell.docked_place(None, cx);
                }
            });
        })
        .detach();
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
                    if let Ok(Ok(Some(paths))) = chosen.await {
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
                        if let Some(entry) = entry {
                            shell.docked_desktop(cx, move |desktop| desktop.show(&entry));
                        }
                        shell.docked_place(None, cx);
                        cx.notify();
                    },
                );
            }
            DockedAct::Pick(id) => {
                // A pick is the one moment activation is handed to the docked app.
                if let Some(entry) = entry(self, &id) {
                    self.docked_desktop(cx, move |desktop| desktop.show(&entry));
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
                if let Some(entry) = entry(self, &id) {
                    self.docked_desktop(cx, move |desktop| desktop.show(&entry));
                }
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
        self.docked_place(Some(window), cx);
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
    let (pick, menu) = (id.clone(), id.clone());
    let face = match view.icon(&id) {
        // The app's own icon, with the accent around it while it shows.
        Some(image) => div()
            .flex()
            .items_center()
            .justify_center()
            .size(pt(34.0))
            .rounded(pt(9.0))
            .border_2()
            .border_color(if showing { palette.accent } else { gpui::transparent_black() })
            .hover(|style| style.opacity(0.85))
            .child(gpui::img(image).flex_none().size(pt(28.0))),
        None => letter_face(palette, &app.name, 30.0, showing),
    };
    div()
        .id(SharedString::from(format!("docked-tile-{id}")))
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .gap(pt(2.0))
        .px(pt(4.0))
        .cursor_pointer()
        .child(face)
        .child(div().size(pt(4.0)).rounded_full().bg(if running { palette.secondary() } else { gpui::transparent_black() }))
        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Docked(DockedAct::Pick(pick.clone())), window, cx)))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, window, cx| this.run(Act::Docked(DockedAct::Menu(menu.clone())), window, cx)),
        )
        .into_any_element()
}

/// An app drawn as its first letter: what a tile is until its icon has been read.
fn letter_face(palette: &crate::theme::Palette, name: &str, size: f32, showing: bool) -> Div {
    let letter: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(pt(size))
        .rounded(pt(size * 0.27))
        .bg(if showing { palette.accent.opacity(0.9) } else { palette.primary(0.12) })
        .text_size(pt(size * 0.47))
        .font_weight(FontWeight::BOLD)
        .text_color(if showing { palette.on_accent() } else { palette.text() })
        .hover(|style| style.opacity(0.85))
        .child(letter)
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
    let mut row = div().flex().flex_none().items_center().pl(pt(2.0));
    for app in apps {
        let id = app.id().to_string();
        let showing = on_page && view.settings.showing().iter().any(|entry| entry.id() == id);
        let running = view.running.contains(&id);
        let face = match view.icon(&id) {
            Some(image) => gpui::img(image).flex_none().size(pt(18.0)).into_any_element(),
            None => letter_face(palette, &app.name, 18.0, false).into_any_element(),
        };
        let (open, menu) = (id.clone(), id.clone());
        row = row.child(
            div()
                .id(SharedString::from(format!("docked-bar-{id}")))
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(pt(baboon_core::toolbar::BAR_APP))
                .h(pt(26.0))
                .cursor_pointer()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(pt(24.0))
                        .rounded_full()
                        .when(showing, |this| this.bg(palette.accent.opacity(if palette.dark { 0.3 } else { 0.2 })))
                        .when(!showing, |this| this.hover(|style| style.bg(palette.primary(0.08))))
                        .child(face),
                )
                // The Dock's dot, under the ring: it marks, it takes no click of its own.
                .child(
                    div()
                        .absolute()
                        .bottom(pt(-2.0))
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
        );
    }
    Some(row)
}

pub fn page(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.docked;
    let settings = &view.settings;
    let mut row = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(6.0))
        .w_full()
        .h(pt(52.0))
        .px(pt(14.0))
        .border_b_1()
        .border_color(palette.primary(0.08));
    for app in &settings.apps {
        row = row.child(tile(shell, app, cx));
    }
    let locked = settings.locked;
    row = row
        .child(
            icon_button(palette, "docked-add", "plus", 26.0)
                .tip(palette, "Dock an app…")
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::Docked(DockedAct::Choose), window, cx))),
        )
        .child(div().flex_1())
        .children(settings.selected().map(|app| div().text_size(pt(12.0)).text_color(palette.secondary()).child(app.name.clone())))
        .child(
            icon_button(palette, "docked-lock", if locked { "lock" } else { "circle" }, 26.0)
                .tip(
                    palette,
                    if locked {
                        "Locked: docked windows are kept in place\nClick to unlock"
                    } else {
                        "Unlocked: windows stay where you put them\nClick to lock them to the layout"
                    },
                )
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Docked(DockedAct::Lock(!locked)), window, cx))),
        );
    // The area's place in the window is read where it is drawn, for the real windows.
    let cell = view.area.clone();
    let probe = canvas(
        move |bounds: Bounds<Pixels>, _, _| {
            if let Ok(mut area) = cell.lock() {
                *area = Some(bounds);
            }
        },
        |_, _, _, _| (),
    )
    .absolute()
    .size_full();
    let mut area = div().relative().flex_1().min_h_0().w_full().child(probe);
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
        // The same tree the windows are placed by, resolved into a unit square for the placeholders.
        let (panes, _) = settings.effective_layout().resolve(Rect::new(0.0, 0.0, UNIT, UNIT), 0.0);
        for pane in panes {
            let app = pane.app.as_deref().and_then(|id| settings.apps.iter().find(|app| app.id() == id));
            let running = app.is_some_and(|app| view.running.contains(app.id()));
            let words = match (app, running, locked) {
                (None, _, _) => "Empty — pick an app in the row".to_string(),
                (Some(app), true, true) => format!("{} is docked here", app.name),
                (Some(app), true, false) => format!("{} is in front; unlocked, its window is where you left it", app.name),
                (Some(app), false, _) => format!("{} is not running — click it in the row to launch it", app.name),
            };
            area = area.child(
                div()
                    .absolute()
                    .left(gpui::relative((pane.rect.x / UNIT) as f32))
                    .top(gpui::relative((pane.rect.y / UNIT) as f32))
                    .w(gpui::relative((pane.rect.width / UNIT) as f32))
                    .h(gpui::relative((pane.rect.height / UNIT) as f32))
                    .p(px(4.0))
                    .child(
                        div()
                            .size_full()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(pt(6.0))
                            .rounded(pt(10.0))
                            .border_1()
                            .border_color(palette.primary(0.1))
                            .bg(palette.primary(0.03))
                            .child(icon("dock").size(pt(22.0)).text_color(palette.tertiary()))
                            .child(div().text_size(pt(12.5)).text_color(palette.secondary()).child(words)),
                    ),
            );
        }
    }
    div().flex().flex_col().size_full().child(row).child(area)
}

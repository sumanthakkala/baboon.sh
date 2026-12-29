//! The docked apps' controller: which apps are brought up, how this window is ordered against
//! theirs, and what is done when an app or the user moves, closes, hides or quits one.
//!
//! Every call that waits on another app goes through
//! `Desktop`, off the window's thread; ordering this app's own window goes through `Windowing`,
//! on it. The decisions read from the window server's list are in `baboon_core::docked::control`.
//!
//! - **Locked** (the default): every docked window is kept over its pane, and this window
//!   directly beneath the lowest of them, so all of them are over it. A frame another hand sets is
//!   put back once that hand has let go (our own placements' echo is ignored by time). A click in
//!   this window tucks it back beneath them.
//! - **Unlocked**: nothing is placed or put back; a pick only brings the app forward, and this
//!   app's own activation leaves it in front, as any app's would.
//! - Anything of this app's drawn over the area (a sheet, the palette, a menu, the preset card)
//!   orders this window over the docked windows until it goes.

use crate::docked::{Desktop, DockedView};
use crate::shell::Shell;
use baboon_core::ax::Order;
use baboon_core::docked::control::{self, Event, OnScreen, Phase};
use baboon_core::docked::{Entry, Layout, Settings, BOTTOM_INSET, EDGE_INSET, PANE_GAP};
use baboon_core::windows::Rect;
use gpui::{AsyncApp, Context, WeakEntity, Window, WindowHandle};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What this app's own window can be asked, on its thread. The app's is AppKit's; a test's writes
/// down what it was asked.
pub trait Windowing {
    /// This window's number with the window server.
    fn number(&self, window: &Window) -> Option<u32>;
    fn order(&self, window: &Window, order: Order);
    /// Whether this app is the active one.
    fn active(&self) -> bool;
    fn activate_self(&self);
    /// Hands the activation to a docked app that was picked.
    fn hand_activation(&self, pid: i32);
    /// Brings another app forward.
    fn activate(&self, pid: i32);
    fn app_active(&self, pid: i32) -> bool;
    /// The window's frame in Accessibility coordinates (the top left of the primary display),
    /// which the docked windows are placed in; none where only GPUI's own are known.
    fn screen_frame(&self, window: &Window) -> Option<Rect>;
    /// Makes a window draw over every app's and let every click through: the drag's overlay.
    fn pass_through(&self, window: &Window);
    /// Draws the system's title bar dark or light, as the theme under it is.
    fn darken(&self, _window: &Window, _dark: bool) {}
}

/// AppKit's answers for the window GPUI draws into.
#[cfg(target_os = "macos")]
pub struct NativeWindowing;

#[cfg(target_os = "macos")]
fn ns_view(window: &Window) -> Option<*mut std::ffi::c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::AppKit(handle) => Some(handle.ns_view.as_ptr()),
        _ => None,
    }
}

#[cfg(target_os = "macos")]
impl Windowing for NativeWindowing {
    fn darken(&self, window: &Window, dark: bool) {
        if let Some(view) = ns_view(window) {
            // SAFETY: the view is the window's own content view, alive while the window is.
            unsafe { baboon_core::ax::darken_view_window(view, dark) }
        }
    }

    fn number(&self, window: &Window) -> Option<u32> {
        // SAFETY: the view is the window's own content view, alive while the window is.
        ns_view(window).and_then(|view| unsafe { baboon_core::ax::view_window_number(view) })
    }

    fn order(&self, window: &Window, order: Order) {
        if let Some(view) = ns_view(window) {
            // SAFETY: as above.
            unsafe { baboon_core::ax::order_view_window(view, order) }
        }
    }

    fn active(&self) -> bool {
        baboon_core::ax::self_active()
    }

    fn activate_self(&self) {
        baboon_core::ax::activate_self();
    }

    fn hand_activation(&self, pid: i32) {
        baboon_core::ax::hand_activation(pid);
    }

    fn activate(&self, pid: i32) {
        let _ = baboon_core::ax::activate(pid);
    }

    fn app_active(&self, pid: i32) -> bool {
        baboon_core::ax::app_active(pid)
    }

    fn screen_frame(&self, window: &Window) -> Option<Rect> {
        // SAFETY: as above.
        ns_view(window).and_then(|view| unsafe { baboon_core::ax::view_window_screen_frame(view) })
    }

    fn pass_through(&self, window: &Window) {
        if let Some(view) = ns_view(window) {
            // SAFETY: as above.
            unsafe { baboon_core::ax::pass_through(view) }
        }
    }
}

/// Where each docked app stands, for the page and the row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub phase: Phase,
    pub pid: Option<i32>,
    /// Where the app was found; nil while it has not been looked for, or was not found.
    pub path: Option<String>,
    /// It has been looked for at least once.
    pub looked: bool,
}

/// An app this window keeps a window of: launched or found running, and its window known.
#[derive(Clone, Debug, Default)]
pub(crate) struct Docked {
    pub pid: i32,
    pub has_window: bool,
    pub number: Option<u32>,
    pub last_target: Option<Rect>,
    pub placed_at: Option<Instant>,
}

/// What the native side reports, gathered for the window to read on its thread.
#[cfg(target_os = "macos")]
static EVENTS: Mutex<Option<futures::channel::mpsc::UnboundedSender<Event>>> = Mutex::new(None);

#[cfg(target_os = "macos")]
extern "C" fn heard(kind: std::ffi::c_int, pid: std::ffi::c_int) {
    let Some(event) = Event::from_native(kind, pid) else { return };
    if let Ok(sender) = EVENTS.lock() {
        if let Some(sender) = sender.as_ref() {
            let _ = sender.unbounded_send(event);
        }
    }
}

/// The app's own: workspace notifications and every observed window's news, from now on.
#[cfg(target_os = "macos")]
pub fn native_events() -> futures::channel::mpsc::UnboundedReceiver<Event> {
    let (sender, receiver) = futures::channel::mpsc::unbounded();
    if let Ok(mut kept) = EVENTS.lock() {
        *kept = Some(sender);
    }
    baboon_core::ax::install_events(heard);
    receiver
}

type Shared = Arc<Mutex<Box<dyn Desktop>>>;

/// An app looked for: its id, where it was found, its process.
type Located = (String, Option<String>, Option<i32>);

fn lock(desktop: &Shared) -> std::sync::MutexGuard<'_, Box<dyn Desktop>> {
    desktop.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl DockedView {
    /// The app picked, while the tab is up: the one it wants shown.
    pub(crate) fn wanted(&self) -> Option<&Entry> {
        self.showing.then(|| self.settings.selected()).flatten()
    }

    /// The layout as laid out right now: the one a divider drag tries on, else Settings'; a
    /// single pane is the app in front.
    pub(crate) fn current_layout(&self) -> Layout {
        match &self.dividing {
            Some(dividing) => dividing.layout.clone(),
            None => self.settings.effective_layout(),
        }
    }

    /// Every app with a pane, and the one in front.
    fn showing_ids(&self) -> HashSet<String> {
        let mut ids: HashSet<String> = self.current_layout().apps().into_iter().map(str::to_string).collect();
        ids.extend(self.front.clone());
        ids
    }

    /// Whether this window keeps the app's window.
    pub fn is_docked(&self, id: &str) -> bool {
        self.apps.get(id).is_some_and(|docked| docked.has_window)
    }

    pub fn status(&self, id: &str) -> Status {
        self.statuses.get(id).cloned().unwrap_or_default()
    }

    fn set(&mut self, id: &str, phase: Phase) {
        let status = self.statuses.entry(id.to_string()).or_default();
        if status.phase != phase {
            status.phase = phase;
        }
    }

    /// Every app but those in `keep` goes back to rest; an app missing stays missing.
    fn rest_except(&mut self, keep: &HashSet<String>) {
        for (id, status) in self.statuses.iter_mut() {
            if !keep.contains(id) && status.phase != Phase::NotInstalled {
                status.phase = Phase::Idle;
            }
        }
    }

    fn own_pids(&self) -> HashSet<i32> {
        let mut own: HashSet<i32> = self.apps.values().map(|docked| docked.pid).collect();
        own.insert(std::process::id() as i32);
        own
    }

    /// Each docked app's frame: its pane of the layout, inset; an app docked but in no pane takes
    /// the whole area, behind this window, where it waits its pick.
    fn targets(&self, area: Rect) -> HashMap<String, Rect> {
        let whole = baboon_core::docked::inset(area, EDGE_INSET, Some(BOTTOM_INSET));
        let mut out: HashMap<String, Rect> = self.apps.keys().map(|id| (id.clone(), whole)).collect();
        let layout = self.current_layout();
        if layout.is_split() {
            let (panes, _) = layout.resolve(area, PANE_GAP);
            for pane in panes {
                if let Some(id) = pane.app.filter(|id| self.apps.contains_key(id)) {
                    out.insert(id, baboon_core::docked::inset(pane.rect, EDGE_INSET, Some(BOTTOM_INSET)));
                }
            }
        }
        out
    }
}

impl Shell {
    fn docked_handle(&self) -> Option<WindowHandle<Shell>> {
        self.docked.window
    }

    /// Runs `work` with the window, once the update under way is over.
    pub(crate) fn docked_later(&self, cx: &mut Context<Self>, work: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>) + 'static) {
        let Some(handle) = self.docked_handle() else { return };
        cx.spawn(async move |_, cx| {
            let _ = handle.update(cx, |shell, window, cx| work(shell, window, cx));
        })
        .detach();
    }

    /// The tab is up or left, or the app picked in it changed: shows what it wants (`picked`
    /// is a fresh pick by the user, which hands that app the activation).
    pub(crate) fn docked_evaluate(&mut self, picked: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.docked.wanted().cloned() else {
            self.docked.front = None;
            // A tab left is a tab at rest: what it waited on is asked again when it is next shown.
            self.docked.rest_except(&HashSet::new());
            self.docked_cover(window, cx);
            cx.notify();
            return;
        };
        let id = entry.id().to_string();
        if window.is_fullscreen() {
            self.docked.front = None;
            self.docked.rest_except(&HashSet::from([id.clone()]));
            self.docked.set(&id, Phase::FullScreen);
            self.docked_cover(window, cx);
            cx.notify();
            return;
        }
        self.docked.front = Some(id.clone());
        let showing = self.docked.showing_ids();
        self.docked.rest_except(&showing);
        let mut ids: Vec<String> = showing.into_iter().collect();
        ids.sort();
        for each in ids {
            let Some(app) = self.docked.settings.apps.iter().find(|app| app.id() == each).cloned() else { continue };
            if self.docked.apps.get(&each).is_some_and(|docked| docked.has_window) {
                if matches!(self.docked.status(&each).phase, Phase::FullScreen | Phase::Idle) {
                    self.docked.set(&each, Phase::Docked);
                }
            } else if !self.docked.launching.contains(&each) || self.docked.status(&each).phase != Phase::Launching {
                self.docked_show(app, picked && each == id, cx);
            }
        }
        if picked {
            if let (Some(docked), Some(windowing)) = (self.docked.apps.get(&id).filter(|docked| docked.has_window), &self.docked.windowing)
            {
                windowing.hand_activation(docked.pid);
            }
        }
        self.docked_place(false, cx);
        self.docked_reorder(None, window, cx);
        cx.notify();
    }

    /// Launches the app if need be, waits for its window, docks it.
    pub(crate) fn docked_show(&mut self, entry: Entry, activate: bool, cx: &mut Context<Self>) {
        let Some(desktop) = self.docked.desktop.clone() else { return };
        let id = entry.id().to_string();
        let generation = {
            let count = self.docked.generations.entry(id.clone()).or_default();
            *count += 1;
            *count
        };
        let status = self.docked.status(&id);
        let path = if status.looked { status.path.clone() } else { Some(entry.path.clone()) };
        let Some(path) = path else {
            self.docked.set(&id, Phase::NotInstalled);
            cx.notify();
            return;
        };
        self.docked.set(&id, Phase::Launching);
        self.docked.launching.insert(id.clone());
        cx.notify();
        enum Shown {
            Trust,
            Failed(String),
            Up { pid: i32, window: bool, alive: bool },
        }
        cx.spawn(async move |this, cx| {
            let started = cx.background_executor().now();
            let launch = {
                let (desktop, entry, path) = (desktop.clone(), entry.clone(), path.clone());
                cx.background_executor()
                    .spawn(async move {
                        let mut desktop = lock(&desktop);
                        if !desktop.trusted() {
                            return Err(None);
                        }
                        desktop.show(&entry, &path, activate).map_err(Some)
                    })
                    .await
            };
            let shown = match launch {
                Err(None) => Shown::Trust,
                Err(Some(reason)) => Shown::Failed(reason),
                Ok(pid) => {
                    // An app starting cold takes seconds to put up its window.
                    loop {
                        let desktop = desktop.clone();
                        let (window, alive) = cx.background_executor().spawn(async move { lock(&desktop).look(pid) }).await;
                        let waited = cx.background_executor().now().duration_since(started).as_secs_f64();
                        let current = this.update(cx, |shell, _| shell.docked.generations.get(&shell_id(&entry)).copied()).ok().flatten();
                        if window || !alive || waited > control::WINDOW_WAIT || current != Some(generation) {
                            break Shown::Up { pid, window, alive };
                        }
                        cx.background_executor().timer(Duration::from_secs_f64(control::WINDOW_POLL)).await;
                    }
                }
            };
            let placed =
                this.update(cx, |shell, cx| shell.docked_shown(&entry, generation, activate, shown_parts(&shown), cx)).unwrap_or(false);
            if placed {
                // An app just unhidden puts its windows back where they were a moment after.
                cx.background_executor().timer(Duration::from_secs_f64(control::SETTLE)).await;
                let _ = this.update(cx, |shell, cx| {
                    if shell.docked.generations.get(entry.id()) == Some(&generation) {
                        shell.docked_place(true, cx);
                    }
                });
            }
        })
        .detach();

        fn shell_id(entry: &Entry) -> String {
            entry.id().to_string()
        }
        fn shown_parts(shown: &Shown) -> Result<(i32, bool, bool), Option<String>> {
            match shown {
                Shown::Trust => Err(None),
                Shown::Failed(reason) => Err(Some(reason.clone())),
                Shown::Up { pid, window, alive } => Ok((*pid, *window, *alive)),
            }
        }
    }

    /// The launch came back; true when the window is docked and wants placing again shortly.
    fn docked_shown(
        &mut self,
        entry: &Entry,
        generation: u64,
        activate: bool,
        shown: Result<(i32, bool, bool), Option<String>>,
        cx: &mut Context<Self>,
    ) -> bool {
        let id = entry.id().to_string();
        // The tab was left, or the app removed, while it was starting: it is left as it came up.
        if self.docked.generations.get(&id) != Some(&generation) {
            return false;
        }
        self.docked.launching.remove(&id);
        cx.notify();
        let (pid, has_window, alive) = match shown {
            Err(None) => {
                self.docked.set(&id, Phase::NeedsAccessibility);
                return false;
            }
            Err(Some(reason)) => {
                self.docked.set(&id, Phase::Failed(reason));
                return false;
            }
            Ok(up) => up,
        };
        let status = self.docked.statuses.entry(id.clone()).or_default();
        status.pid = Some(pid);
        self.docked.running.insert(id.clone());
        // It takes the typing when it is the one picked: that is what picking it means. Not once
        // the tab was left while it was starting.
        if activate && self.docked.wanted().is_some_and(|wanted| wanted.id() == id) {
            if let Some(windowing) = &self.docked.windowing {
                windowing.hand_activation(pid);
            }
        }
        if self.docked.apps.get(&id).is_none_or(|docked| docked.pid != pid) {
            self.docked.apps.insert(id.clone(), Docked { pid, ..Docked::default() });
        }
        self.docked_watch(pid, cx);
        if !has_window {
            self.docked.set(&id, if alive { Phase::NoWindow } else { Phase::Quit });
            return false;
        }
        if let Some(docked) = self.docked.apps.get_mut(&id) {
            docked.has_window = true;
            docked.number = None;
            docked.last_target = None;
        }
        self.docked.set(&id, Phase::Docked);
        self.docked_place(true, cx);
        self.docked_later(cx, |shell, window, cx| match shell.docked.wanted() {
            Some(_) => shell.docked_reorder(None, window, cx),
            None => shell.docked_cover(window, cx),
        });
        true
    }

    fn docked_watch(&self, pid: i32, cx: &mut Context<Self>) {
        let Some(desktop) = self.docked.desktop.clone() else { return };
        cx.background_executor().spawn(async move { lock(&desktop).watch(pid) }).detach();
    }

    /// Lets go of one app's window entirely (removed, or its process gone): it stays where it is.
    fn docked_undock(&mut self, id: &str, cx: &mut Context<Self>) {
        *self.docked.generations.entry(id.to_string()).or_default() += 1;
        self.docked.launching.remove(id);
        if self.docked.front.as_deref() == Some(id) {
            self.docked.front = None;
        }
        if let Some(docked) = self.docked.apps.remove(id) {
            if let Some(desktop) = self.docked.desktop.clone() {
                cx.background_executor().spawn(async move { lock(&desktop).unwatch(docked.pid) }).detach();
            }
        }
    }

    /// Every docked window into the area — all of them, not only the one showing, so switching
    /// finds each where it belongs — and which apps run. One pass at a time; a change arriving
    /// during one is kept for a trailing pass. Nothing is moved while unlocked or off the tab.
    pub fn docked_place(&mut self, force: bool, cx: &mut Context<Self>) {
        self.docked_place_with(force, false, cx);
    }

    /// The look at every tick: which apps run, and a window placed only where its place moved or
    /// it was never placed — never one merely placed a while ago, which may be in a hand.
    pub(crate) fn docked_look(&mut self, cx: &mut Context<Self>) {
        self.docked_place_with(false, true, cx);
    }

    fn docked_place_with(&mut self, force: bool, moved_only: bool, cx: &mut Context<Self>) {
        let Some(desktop) = self.docked.desktop.clone() else { return };
        if self.docked.placing {
            self.docked.again = true;
            self.docked.again_force |= force;
            return;
        }
        let now = cx.background_executor().now();
        let mut moves: Vec<(Entry, Rect)> = Vec::new();
        if self.docked.settings.locked && self.docked.showing {
            if let Some(area) = self.docked_area() {
                for (id, target) in self.docked.targets(area) {
                    let Some(docked) = self.docked.apps.get_mut(&id).filter(|docked| docked.has_window) else { continue };
                    let since = docked.placed_at.map(|at| now.duration_since(at).as_secs_f64());
                    if control::skips(force, target, docked.last_target, since) || (moved_only && docked.last_target == Some(target)) {
                        continue;
                    }
                    docked.last_target = Some(target);
                    docked.placed_at = Some(now);
                    if let Some(entry) = self.docked.settings.apps.iter().find(|app| app.id() == id) {
                        moves.push((entry.clone(), target));
                    }
                }
            }
        }
        let apps = self.docked.settings.apps.clone();
        self.docked.placing = true;
        cx.spawn(async move |this, cx| {
            let (running, pids) = cx
                .background_executor()
                .spawn(async move {
                    let mut desktop = lock(&desktop);
                    for (entry, frame) in &moves {
                        desktop.place(entry, *frame);
                    }
                    let pids: HashMap<String, i32> =
                        apps.iter().filter_map(|app| Some((app.id().to_string(), desktop.pid(app)?))).collect();
                    (pids.keys().cloned().collect::<HashSet<_>>(), pids)
                })
                .await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                shell.docked.placing = false;
                let now = cx.background_executor().now();
                for docked in shell.docked.apps.values_mut() {
                    if docked.placed_at.is_some() && docked.last_target.is_some() {
                        docked.placed_at = docked.placed_at.map(|_| now);
                    }
                }
                for (id, pid) in pids {
                    let status = shell.docked.statuses.entry(id).or_default();
                    if status.pid.is_none() {
                        status.pid = Some(pid);
                    }
                }
                if shell.docked.running != running {
                    shell.docked.running = running;
                    cx.notify();
                }
                if std::mem::take(&mut shell.docked.again) {
                    let force = std::mem::take(&mut shell.docked.again_force);
                    shell.docked_place(force, cx);
                }
            });
        })
        .detach();
    }

    /// The numbers of the docked windows (those in `only`, or all), looked up where not yet
    /// known, and the window server's list, read on the desktop's thread.
    fn docked_numbers(&self, only: Option<&HashSet<String>>) -> Vec<(String, i32, Option<u32>, Option<Rect>)> {
        self.docked
            .apps
            .iter()
            .filter(|(id, docked)| docked.has_window && only.is_none_or(|only| only.contains(*id)))
            .map(|(id, docked)| (id.clone(), docked.pid, docked.number, docked.last_target))
            .collect()
    }

    /// Reads the list and fills in the numbers not known, then hands both to `then` with the
    /// window.
    fn docked_with_list(
        &self,
        only: Option<HashSet<String>>,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Shell, Vec<u32>, Vec<OnScreen>, &mut Window, &mut Context<Shell>) + 'static,
    ) {
        let (Some(desktop), Some(handle)) = (self.docked.desktop.clone(), self.docked_handle()) else { return };
        let wanted = self.docked_numbers(only.as_ref());
        cx.spawn(async move |_, cx| {
            let (found, list) = cx
                .background_executor()
                .spawn(async move {
                    let mut desktop = lock(&desktop);
                    let list = desktop.windows();
                    let found: Vec<(String, Option<u32>)> = wanted
                        .into_iter()
                        .map(|(id, pid, number, near)| {
                            // A window known before and gone since is looked for again.
                            let known = number.filter(|number| list.iter().any(|window| window.number == *number));
                            let number = known.or_else(|| {
                                let near = near.or_else(|| desktop.frame(pid))?;
                                control::number_near(&list, pid, near)
                            });
                            (id, number)
                        })
                        .collect();
                    (found, list)
                })
                .await;
            let _ = handle.update(cx, |shell, window, cx| {
                let mut numbers = Vec::new();
                for (id, number) in found {
                    if let (Some(docked), Some(number)) = (shell.docked.apps.get_mut(&id), number) {
                        docked.number = Some(number);
                        numbers.push(number);
                    }
                }
                then(shell, numbers, list, window, cx);
            });
        })
        .detach();
    }

    /// This window over every window of the docked apps, not only the one docked of each: ordered
    /// above the topmost of them.
    fn docked_cover(&self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.docked.windowing.is_none() {
            return;
        }
        self.docked_with_list(None, cx, |shell, _, list, window, _| {
            // The page is back since: beneath them is where this window belongs.
            if shell.docked.wanted().is_some() && !window.is_fullscreen() {
                return;
            }
            let pids: HashSet<i32> = shell.docked.apps.values().map(|docked| docked.pid).collect();
            if let (Some(top), Some(windowing)) = (control::topmost_of(&list, &pids), &shell.docked.windowing) {
                windowing.order(window, Order::Above(top));
            }
        });
    }

    /// Orders this window against the docked windows showing: directly beneath the lowest of
    /// them, so all of them are over it; or over the topmost, while something of this app's is
    /// up that must not be covered, or the tab is not showing. Only when some *other* app's
    /// window has come between is the docked app brought forward and the activation taken
    /// straight back. `activated`: a docked app the user went to by its own window, which this
    /// window comes up to sit beneath.
    pub(crate) fn docked_reorder(&self, activated: Option<String>, _window: &mut Window, cx: &mut Context<Self>) {
        if self.docked.windowing.is_none() {
            return;
        }
        let showing = self.docked.showing_ids();
        self.docked_with_list(Some(showing.clone()), cx, move |shell, numbers, list, window, cx| {
            let Some(windowing) = shell.docked.windowing.clone() else { return };
            let ordered = control::front_to_back(&list, &numbers);
            let Some(&top) = ordered.first() else { return };
            if shell.docked.wanted().is_none() || shell.docked.obstructed {
                windowing.order(window, Order::Above(top));
                return;
            }
            if windowing.active() {
                // Unlocked, this app taking the activation is this app in front.
                if !shell.docked.settings.locked && activated.is_none() {
                    return;
                }
                // Any showing window behind some other app's window is brought forward first.
                let mut took_back = false;
                let me = std::process::id() as i32;
                for id in &showing {
                    let Some(docked) = shell.docked.apps.get(id) else { continue };
                    let Some(number) = docked.number else { continue };
                    if control::has_foreign_window_above(&list, number, &HashSet::from([docked.pid, me])) {
                        windowing.activate(docked.pid);
                        took_back = true;
                    }
                }
                if took_back {
                    let (windowing, pause) = (windowing.clone(), Duration::from_secs_f64(control::ACTIVATION_PAUSE));
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(pause).await;
                        windowing.activate_self();
                        cx.background_executor().timer(pause).await;
                        let _ = this.update(cx, |shell, cx| {
                            shell.docked_later(cx, |shell, window, cx| shell.docked_beneath_lowest(window, cx));
                        });
                    })
                    .detach();
                    return;
                }
                if let Some(&lowest) = ordered.last() {
                    windowing.order(window, Order::Below(lowest));
                }
                return;
            }
            // Some docked app is in charge: the one the user went to, or the one in front.
            let Some(id) = activated.or_else(|| shell.docked.front.clone()) else { return };
            let Some(docked) = shell.docked.apps.get(&id).cloned() else { return };
            let Some(number) = docked.number.filter(|_| windowing.app_active(docked.pid)) else { return };
            let own = shell.docked.own_pids();
            let lowest = *ordered.last().unwrap_or(&number);
            let target = if control::has_foreign_window_above(&list, lowest, &own) { number } else { lowest };
            // An inactive app may order its window back but not forward: to the front regardless,
            // then straight back down beneath the docked window, in one turn.
            windowing.order(window, Order::FrontRegardless);
            windowing.order(window, Order::Below(target));
            let mine = windowing.number(window);
            let pause = Duration::from_secs_f64(control::ACTIVATION_PAUSE);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(pause).await;
                let _ = this.update(cx, |shell, cx| {
                    // Still covered — the window server did not take an inactive app's window
                    // forward — then this app takes the activation for a moment, orders its
                    // window down beneath the docked one, and hands the activation back.
                    shell.docked_with_list(None, cx, move |shell, _, list, window, _| {
                        let Some(windowing) = shell.docked.windowing.clone() else { return };
                        let Some(mine) = mine else { return };
                        if shell.docked.wanted().is_none() || shell.docked.obstructed {
                            return;
                        }
                        if control::has_foreign_window_above(&list, mine, &shell.docked.own_pids()) {
                            windowing.activate_self();
                            windowing.order(window, Order::Below(target));
                            windowing.activate(docked.pid);
                        }
                    });
                });
            })
            .detach();
        });
    }

    /// This window directly beneath the lowest docked window showing.
    fn docked_beneath_lowest(&self, _window: &mut Window, cx: &mut Context<Self>) {
        let showing = self.docked.showing_ids();
        self.docked_with_list(Some(showing), cx, |shell, numbers, list, window, _| {
            if shell.docked.wanted().is_none() || shell.docked.obstructed {
                return;
            }
            if let (Some(lowest), Some(windowing)) = (control::front_to_back(&list, &numbers).last(), &shell.docked.windowing) {
                windowing.order(window, Order::Below(*lowest));
            }
        });
    }

    /// After a click in this window, locked: this window back beneath the docked windows showing.
    /// Ordering one's own window back needs no activation, so this holds whether or not the click
    /// made this app the active one.
    pub(crate) fn docked_tuck(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.docked.settings.locked || self.docked.wanted().is_none() || self.docked.obstructed {
            return;
        }
        self.docked_beneath_lowest(window, cx);
    }

    /// Something of this app's over the area came or went: a sheet, the palette, a menu, the
    /// preset card. This window goes over the docked windows while one is up.
    pub(crate) fn docked_obstruct(&mut self, obstructed: bool, cx: &mut Context<Self>) {
        if self.docked.obstructed == obstructed {
            return;
        }
        self.docked.obstructed = obstructed;
        self.docked_later(cx, |shell, window, cx| shell.docked_reorder(None, window, cx));
    }

    /// What an app or the system did on its own.
    pub fn docked_event(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        let pid = event.pid();
        let docked_id = self.docked.apps.iter().find(|(_, docked)| docked.pid == pid).map(|(id, _)| id.clone());
        match event {
            Event::WindowDestroyed(_) => {
                let Some(id) = docked_id else { return };
                if let Some(docked) = self.docked.apps.get_mut(&id) {
                    docked.has_window = false;
                    docked.number = None;
                    docked.last_target = None;
                }
                if self.docked.front.as_deref() == Some(id.as_str()) {
                    self.docked.front = None;
                }
                if self.docked.wanted().is_some_and(|wanted| wanted.id() == id) {
                    self.docked.set(&id, Phase::NoWindow);
                }
            }
            Event::WindowCreated(_) => {
                let Some(id) = docked_id else { return };
                let wanted = self.docked.wanted().map(|wanted| wanted.id().to_string());
                let has_window = self.docked.apps.get(&id).is_some_and(|docked| docked.has_window);
                if !has_window && wanted.is_some() && (wanted.as_deref() == Some(id.as_str()) || self.docked.current_layout().contains(&id))
                {
                    if let Some(entry) = self.docked.settings.apps.iter().find(|app| app.id() == id).cloned() {
                        self.docked_show(entry, false, cx);
                    }
                }
            }
            Event::WindowMoved(_) | Event::WindowResized(_) => {
                // Our own placements arrive here too, a moment after each. A frame some other hand
                // put elsewhere, later than that, is put back once that hand has let go.
                let Some(id) = docked_id else { return };
                let Some(docked) = self.docked.apps.get(&id) else { return };
                let now = cx.background_executor().now();
                let since = docked.last_target.and(docked.placed_at).map(|at| now.duration_since(at).as_secs_f64());
                if !control::moved_by_hand(self.docked.settings.locked, docked.has_window, since) {
                    return;
                }
                let snap = {
                    let count = self.docked.snaps.entry(id.clone()).or_default();
                    *count += 1;
                    *count
                };
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_secs_f64(control::LET_GO)).await;
                    let _ = this.update(cx, |shell, cx| {
                        if shell.docked.snaps.get(&id) == Some(&snap) && shell.docked.apps.contains_key(&id) {
                            shell.docked_place(true, cx);
                        }
                    });
                })
                .detach();
            }
            Event::Terminated(_) => self.docked_ended(pid, cx),
            Event::Launched(_) => self.docked_place(false, cx),
            Event::Activated(_) => {
                // A docked app came to the front by the user's own hand: this window follows it
                // up, and the row's pick follows the app when it was not the one in front.
                if self.docked.wanted().is_none() {
                    return;
                }
                let Some(id) = docked_id.filter(|id| self.docked.apps.get(id).is_some_and(|docked| docked.has_window)) else { return };
                if self.docked.front.as_deref() != Some(id.as_str()) {
                    self.docked.front = Some(id.clone());
                    self.docked.settings.select(&id);
                    let pick = id.clone();
                    self.docked_change(cx, move |settings| settings.select(&pick));
                }
                self.docked_reorder(Some(id), window, cx);
            }
            Event::Hidden(_) => {
                if let Some(wanted) = self.docked.wanted().map(|wanted| wanted.id().to_string()) {
                    if docked_id.as_deref() == Some(wanted.as_str()) {
                        self.docked.set(&wanted, Phase::HiddenByUser);
                    }
                }
            }
            Event::Unhidden(_) => {
                let Some(wanted) = self.docked.wanted().map(|wanted| wanted.id().to_string()) else { return };
                if docked_id.as_deref() != Some(wanted.as_str()) || self.docked.status(&wanted).phase != Phase::HiddenByUser {
                    return;
                }
                let has_window = self.docked.apps.get(&wanted).is_some_and(|docked| docked.has_window);
                self.docked.set(&wanted, if has_window { Phase::Docked } else { Phase::NoWindow });
                self.docked_place(true, cx);
                self.docked_reorder(None, window, cx);
            }
        }
        cx.notify();
    }

    /// What an app did, heard now, with the page's window: for a test, which has no native side
    /// to hear it from.
    pub fn docked_event_now(&mut self, event: Event, cx: &mut Context<Self>) {
        self.docked_later(cx, move |shell, window, cx| shell.docked_event(event, window, cx));
    }

    /// A process is gone: the dot goes out, the window is forgotten, the page says so.
    fn docked_ended(&mut self, pid: i32, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.docked.settings.apps.iter().map(|app| app.id().to_string()).collect();
        let wanted = self.docked.wanted().map(|wanted| wanted.id().to_string());
        for id in ids {
            let gone =
                self.docked.apps.get(&id).map(|docked| docked.pid == pid).unwrap_or_else(|| self.docked.status(&id).pid == Some(pid));
            if !gone {
                continue;
            }
            self.docked_undock(&id, cx);
            if let Some(status) = self.docked.statuses.get_mut(&id) {
                status.pid = None;
            }
            self.docked.running.remove(&id);
            if wanted.as_deref() == Some(id.as_str()) {
                self.docked.set(&id, Phase::Quit);
            }
        }
    }

    /// The list, the layout or the lock changed in Settings: new apps are looked for, removed
    /// ones let go of, the layout taken on, the lock followed.
    pub(crate) fn docked_configure(&mut self, before: Settings, window: &mut Window, cx: &mut Context<Self>) {
        let ids: HashSet<String> = self.docked.settings.apps.iter().map(|app| app.id().to_string()).collect();
        self.docked.statuses.retain(|id, _| ids.contains(id));
        for id in &ids {
            self.docked.statuses.entry(id.clone()).or_default();
        }
        let gone: Vec<String> = self.docked.apps.keys().filter(|id| !ids.contains(*id)).cloned().collect();
        for id in gone {
            self.docked_undock(&id, cx);
        }
        let layout_changed = before.effective_layout() != self.docked.settings.effective_layout();
        if before.locked != self.docked.settings.locked {
            for docked in self.docked.apps.values_mut() {
                docked.last_target = None;
            }
            self.docked.snaps.clear();
        }
        if before.apps != self.docked.settings.apps || !self.docked.looked {
            self.docked_rescan(cx);
        }
        let picked = before.selected_id != self.docked.settings.selected_id;
        self.docked_evaluate(picked, window, cx);
        if layout_changed || (self.docked.settings.locked && !before.locked) {
            self.docked_place(true, cx);
        }
    }

    /// Looks for each app again, off the window's thread: where it is, whether it runs.
    pub(crate) fn docked_rescan(&mut self, cx: &mut Context<Self>) {
        let Some(desktop) = self.docked.desktop.clone() else { return };
        self.docked.looked = true;
        let apps = self.docked.settings.apps.clone();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    let mut desktop = lock(&desktop);
                    let trusted = desktop.trusted();
                    let found: Vec<Located> = apps
                        .iter()
                        .map(|app| {
                            let path = desktop.locate(app);
                            let pid = path.as_ref().and_then(|_| desktop.pid(app));
                            (app.id().to_string(), path, pid)
                        })
                        .collect();
                    (trusted, found)
                })
                .await;
            let _ = this.update(cx, |shell: &mut Shell, cx| shell.docked_located(found, cx));
        })
        .detach();
    }

    fn docked_located(&mut self, (trusted, found): (bool, Vec<Located>), cx: &mut Context<Self>) {
        self.docked.trusted = trusted;
        let wanted = self.docked.wanted().map(|wanted| wanted.id().to_string());
        let mut turned_up = false;
        for (id, path, pid) in found {
            let docked = self.docked.apps.get(&id).map(|docked| docked.pid);
            let status = self.docked.statuses.entry(id.clone()).or_default();
            let was_missing = status.looked && status.path.is_none();
            status.looked = true;
            status.path = path;
            status.pid = docked.or(pid);
            if status.path.is_none() && docked.is_none() {
                status.phase = Phase::NotInstalled;
            } else if status.phase == Phase::NotInstalled {
                status.phase = Phase::Idle;
            }
            if was_missing && status.path.is_some() && wanted.as_deref() == Some(id.as_str()) {
                turned_up = true;
            }
            match status.pid {
                Some(_) => self.docked.running.insert(id),
                None => self.docked.running.remove(&id),
            };
        }
        // Only an app that was missing and has turned up is shown from here: a lookup during a
        // launch must not start the launch over.
        if turned_up && wanted.as_ref().is_some_and(|id| !self.docked.apps.get(id).is_some_and(|docked| docked.has_window)) {
            self.docked_later(cx, |shell, window, cx| shell.docked_evaluate(true, window, cx));
        }
        self.docked_adopt(cx);
        cx.notify();
    }

    /// Takes in the windows an earlier run left in the area: a docked app running with its window
    /// mostly over the area is kept again without being picked, so it follows this window from the
    /// start. A window the user has elsewhere is left alone.
    fn docked_adopt(&mut self, cx: &mut Context<Self>) {
        let (Some(desktop), Some(area)) = (self.docked.desktop.clone(), self.docked_area()) else { return };
        if !self.docked.settings.locked {
            return;
        }
        let candidates: Vec<(String, i32)> = self
            .docked
            .settings
            .apps
            .iter()
            .filter(|app| !self.docked.apps.contains_key(app.id()))
            .filter_map(|app| Some((app.id().to_string(), self.docked.status(app.id()).pid?)))
            .collect();
        if candidates.is_empty() {
            return;
        }
        let slot = baboon_core::docked::inset(area, EDGE_INSET, Some(BOTTOM_INSET));
        cx.spawn(async move |this, cx| {
            let adopted: Vec<(String, i32)> = cx
                .background_executor()
                .spawn(async move {
                    let mut desktop = lock(&desktop);
                    candidates
                        .into_iter()
                        .filter(|(_, pid)| desktop.frame(*pid).is_some_and(|frame| control::overlap(frame, slot) >= control::ADOPT))
                        .collect()
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                let mut any = false;
                for (id, pid) in adopted {
                    if shell.docked.apps.contains_key(&id) {
                        continue;
                    }
                    shell.docked.apps.insert(id, Docked { pid, has_window: true, ..Docked::default() });
                    shell.docked_watch(pid, cx);
                    any = true;
                }
                if any {
                    shell.docked_place(true, cx);
                }
            });
        })
        .detach();
    }

    /// Reads the permission again; a tab waiting on it goes on.
    pub(crate) fn docked_recheck(&mut self, cx: &mut Context<Self>) {
        let Some(desktop) = self.docked.desktop.clone() else { return };
        cx.spawn(async move |this, cx| {
            let trusted = cx.background_executor().spawn(async move { lock(&desktop).trusted() }).await;
            let _ = this.update(cx, |shell, cx| {
                shell.docked.trusted = trusted;
                let waiting = shell.docked.statuses.values().any(|status| status.phase == Phase::NeedsAccessibility);
                if trusted && waiting && shell.docked.wanted().is_some() {
                    shell.docked_later(cx, |shell, window, cx| shell.docked_evaluate(true, window, cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Refresh on the tab, and the page's Look Again: look for the apps again, then put every
    /// docked window back where it goes — or open the one showing again if it quit or closed
    /// its window.
    pub(crate) fn docked_refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.docked_rescan(cx);
        let Some(wanted) = self.docked.wanted().cloned() else { return };
        if self.docked.apps.get(wanted.id()).is_some_and(|docked| docked.has_window) {
            self.docked_place(true, cx);
            self.docked_reorder(None, window, cx);
        } else {
            self.docked_show(wanted, true, cx);
        }
    }

    /// Opens the app (again): the page's button when it quit, hid, failed or closed its window.
    pub(crate) fn docked_open(&mut self, id: &str, cx: &mut Context<Self>) {
        let wanted = self.docked.wanted().map(|wanted| wanted.id().to_string());
        if wanted.is_none() || (wanted.as_deref() != Some(id) && !self.docked.current_layout().contains(id)) {
            return;
        }
        let Some(entry) = self.docked.settings.apps.iter().find(|app| app.id() == id).cloned() else { return };
        self.docked_show(entry, wanted.as_deref() == Some(id), cx);
    }

    /// Hears the app's own news from now on, for as long as the window lasts.
    pub fn docked_listen(&mut self, mut events: futures::channel::mpsc::UnboundedReceiver<Event>, cx: &mut Context<Self>) {
        use futures::StreamExt;
        cx.spawn(async move |this: WeakEntity<Shell>, cx: &mut AsyncApp| {
            while let Some(event) = events.next().await {
                let handle = this.update(cx, |shell, _| shell.docked.window).ok().flatten();
                let Some(handle) = handle else { continue };
                if handle.update(cx, |shell, window, cx| shell.docked_event(event, window, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }
}

/// A shared handle for a `Windowing`, as the shell keeps it.
pub type SharedWindowing = Rc<dyn Windowing>;

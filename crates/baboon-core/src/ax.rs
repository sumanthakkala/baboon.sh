//! The real desktop behind `windows::Desktop`: other applications' windows through the
//! Accessibility API (csrc/ax.m), launching through `shell`, the clipboard through `pbcopy`.
//!
//! Every call here can wait on another app — Cursor (Electron) can take seconds to answer — so
//! none of it belongs on a thread that draws.

use crate::windows::{target_frame, Desktop, RawWindow, Rect, Screen, WindowSize};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::time::Duration;

extern "C" {
    fn bbn_ax_trusted() -> c_int;
    fn bbn_ax_application(pid: c_int) -> *mut c_void;
    fn bbn_ax_retain(element: *mut c_void) -> *mut c_void;
    fn bbn_ax_release(element: *mut c_void);
    fn bbn_ax_equal(a: *mut c_void, b: *mut c_void) -> c_int;
    fn bbn_ax_elements(element: *mut c_void, attribute: *const c_char, out: *mut *mut c_void, max: c_int) -> c_int;
    fn bbn_ax_element(element: *mut c_void, attribute: *const c_char) -> *mut c_void;
    fn bbn_ax_string(element: *mut c_void, attribute: *const c_char) -> *mut c_char;
    fn bbn_ax_bool(element: *mut c_void, attribute: *const c_char) -> c_int;
    fn bbn_ax_set_bool(element: *mut c_void, attribute: *const c_char, value: c_int) -> c_int;
    fn bbn_ax_action(element: *mut c_void, action: *const c_char) -> c_int;
    fn bbn_ax_frame(element: *mut c_void, out: *mut f64) -> c_int;
    fn bbn_ax_set_frame(element: *mut c_void, x: f64, y: f64, width: f64, height: f64);
    fn bbn_screens(out: *mut f64, max: c_int) -> c_int;
    fn bbn_running_pids(bundle_path: *const c_char, out: *mut c_int, max: c_int) -> c_int;
    fn bbn_running_pids_of_bundle(identifier: *const c_char, out: *mut c_int, max: c_int) -> c_int;
    fn bbn_activate(pid: c_int) -> c_int;
    fn bbn_frontmost_pid() -> c_int;
    fn bbn_keystroke(pid: c_int, key: c_int, flags: u64);
    fn bbn_app_path(identifier: *const c_char) -> *mut c_char;
    fn bbn_window_list(numbers: *mut u32, pids: *mut c_int, layers: *mut c_int, bounds: *mut f64, max: c_int) -> c_int;
    fn bbn_events_install(callback: extern "C" fn(c_int, c_int));
    fn bbn_ax_observe(pid: c_int, window: *mut c_void) -> *mut c_void;
    fn bbn_ax_unobserve(observer: *mut c_void);
    fn bbn_open_app(path: *const c_char, activates: c_int, error: *mut *mut c_char) -> c_int;
    fn bbn_app_hidden(pid: c_int) -> c_int;
    fn bbn_app_unhide(pid: c_int) -> c_int;
    fn bbn_app_active(pid: c_int) -> c_int;
    fn bbn_app_alive(pid: c_int) -> c_int;
    fn bbn_self_active() -> c_int;
    fn bbn_activate_self();
    fn bbn_hand_activation(pid: c_int);
    fn bbn_view_window_number(view: *mut c_void) -> c_int;
    fn bbn_view_window_order(view: *mut c_void, mode: c_int, relative: c_int);
    fn bbn_ax_ask_trust() -> c_int;
    fn bbn_ax_dock_window(pid: c_int) -> *mut c_void;
    fn bbn_view_window_screen_frame(view: *mut c_void, out: *mut f64) -> c_int;
    fn bbn_view_window_pass_through(view: *mut c_void);
    fn bbn_view_window_dark(view: *mut c_void, dark: c_int);
}

/// One Accessibility element, kept alive for as long as this is.
pub struct Element(*mut c_void);

// An AXUIElementRef is a reference to something in another process; the calls on it are
// thread-safe, and nothing here shares mutable state through it.
unsafe impl Send for Element {}

impl Clone for Element {
    fn clone(&self) -> Element {
        Element(unsafe { bbn_ax_retain(self.0) })
    }
}

impl Drop for Element {
    fn drop(&mut self) {
        unsafe { bbn_ax_release(self.0) }
    }
}

impl PartialEq for Element {
    /// Two handles on one thing in the other app are equal, whenever they were made.
    fn eq(&self, other: &Element) -> bool {
        unsafe { bbn_ax_equal(self.0, other.0) == 1 }
    }
}

impl std::fmt::Debug for Element {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Element({:p})", self.0)
    }
}

fn name(text: &str) -> CString {
    CString::new(text).unwrap_or_default()
}

impl Element {
    pub fn application(pid: i32) -> Option<Element> {
        let raw = unsafe { bbn_ax_application(pid) };
        (!raw.is_null()).then_some(Element(raw))
    }

    pub fn string(&self, attribute: &str) -> String {
        let raw = unsafe { bbn_ax_string(self.0, name(attribute).as_ptr()) };
        if raw.is_null() {
            return String::new();
        }
        let text = unsafe { CStr::from_ptr(raw) }.to_string_lossy().into_owned();
        unsafe { libc::free(raw.cast()) };
        text
    }

    pub fn flag(&self, attribute: &str) -> bool {
        unsafe { bbn_ax_bool(self.0, name(attribute).as_ptr()) == 1 }
    }

    pub fn set_flag(&self, attribute: &str, value: bool) -> bool {
        unsafe { bbn_ax_set_bool(self.0, name(attribute).as_ptr(), value as c_int) == 1 }
    }

    pub fn perform(&self, action: &str) -> bool {
        unsafe { bbn_ax_action(self.0, name(action).as_ptr()) == 1 }
    }

    /// The elements of a list attribute (`AXWindows`, `AXChildren`).
    pub fn elements(&self, attribute: &str) -> Vec<Element> {
        const MAX: usize = 512;
        let mut out = vec![std::ptr::null_mut(); MAX];
        let count = unsafe { bbn_ax_elements(self.0, name(attribute).as_ptr(), out.as_mut_ptr(), MAX as c_int) };
        out.into_iter().take(count.max(0) as usize).map(Element).collect()
    }

    /// An attribute that is itself an element (`AXCloseButton`, `AXFocusedWindow`).
    pub fn element(&self, attribute: &str) -> Option<Element> {
        let raw = unsafe { bbn_ax_element(self.0, name(attribute).as_ptr()) };
        (!raw.is_null()).then_some(Element(raw))
    }

    /// Position and size, origin at the top-left of the primary display.
    pub fn frame(&self) -> Option<Rect> {
        let mut out = [0f64; 4];
        (unsafe { bbn_ax_frame(self.0, out.as_mut_ptr()) } == 1).then(|| Rect::new(out[0], out[1], out[2], out[3]))
    }

    pub fn set_frame(&self, frame: Rect) {
        unsafe { bbn_ax_set_frame(self.0, frame.x, frame.y, frame.width, frame.height) }
    }

    fn find(&self, role: &str, depth: usize) -> Option<Element> {
        for child in self.elements("AXChildren") {
            if child.string("AXRole") == role {
                return Some(child);
            }
            if depth > 1 {
                if let Some(found) = child.find(role, depth - 1) {
                    return Some(found);
                }
            }
        }
        None
    }

    /// The window's native tab group (Ghostty, Terminal).
    pub fn tab_group(&self) -> Option<Element> {
        self.find("AXTabGroup", 2)
    }

    /// A tab group's tabs: its radio buttons, each titled like the window would be when that
    /// tab is active.
    pub fn tabs(&self) -> Vec<(Element, String)> {
        self.elements("AXChildren")
            .into_iter()
            .filter(|child| child.string("AXRole") == "AXRadioButton")
            .filter_map(|child| {
                let title = child.string("AXTitle");
                (!title.is_empty()).then_some((child, title))
            })
            .collect()
    }
}

/// Every screen, the primary one first.
pub fn screens() -> Vec<Screen> {
    const MAX: usize = 16;
    let mut out = [0f64; MAX * 8];
    let count = unsafe { bbn_screens(out.as_mut_ptr(), MAX as c_int) }.max(0) as usize;
    out.chunks(8)
        .take(count)
        .map(|row| Screen { frame: Rect::new(row[0], row[1], row[2], row[3]), visible: Rect::new(row[4], row[5], row[6], row[7]) })
        .collect()
}

/// The processes of the app with this bundle identifier.
pub fn running_bundle(identifier: &str) -> Vec<i32> {
    let mut out = [0 as c_int; 64];
    let count = unsafe { bbn_running_pids_of_bundle(name(identifier).as_ptr(), out.as_mut_ptr(), 64) }.max(0) as usize;
    out[..count].to_vec()
}

/// Where the application with this bundle identifier is installed.
pub fn app_path(identifier: &str) -> Option<String> {
    let raw = unsafe { bbn_app_path(name(identifier).as_ptr()) };
    if raw.is_null() {
        return None;
    }
    let path = unsafe { CStr::from_ptr(raw) }.to_string_lossy().into_owned();
    unsafe { libc::free(raw.cast()) };
    Some(path)
}

/// The on-screen windows, frontmost first, as the window server lists them.
pub fn window_list() -> Vec<crate::docked::control::OnScreen> {
    const MAX: usize = 512;
    let (mut numbers, mut pids, mut layers) = (vec![0u32; MAX], vec![0 as c_int; MAX], vec![0 as c_int; MAX]);
    let mut bounds = vec![0f64; MAX * 4];
    let count = unsafe { bbn_window_list(numbers.as_mut_ptr(), pids.as_mut_ptr(), layers.as_mut_ptr(), bounds.as_mut_ptr(), MAX as c_int) }
        .max(0) as usize;
    (0..count)
        .map(|i| crate::docked::control::OnScreen {
            number: numbers[i],
            pid: pids[i],
            layer: layers[i],
            bounds: Rect::new(bounds[i * 4], bounds[i * 4 + 1], bounds[i * 4 + 2], bounds[i * 4 + 3]),
        })
        .collect()
}

/// Hands every workspace notification about another app (activated, terminated, launched,
/// hidden, unhidden) and every observed window's news to `callback`, on the main thread, as
/// `(kind, pid)` — see `docked::control::Event::from_native`. Installed once, by the app.
pub fn install_events(callback: extern "C" fn(c_int, c_int)) {
    unsafe { bbn_events_install(callback) }
}

/// Hears a process open a window, and its docked window close, move or resize, until dropped.
pub struct Observer(*mut c_void);

// SAFETY: an AXObserverRef is a CF object; its run-loop source is added to and removed from the
// main run loop, which CFRunLoop allows from any thread.
unsafe impl Send for Observer {}

impl Drop for Observer {
    fn drop(&mut self) {
        unsafe { bbn_ax_unobserve(self.0) }
    }
}

pub fn observe(pid: i32, window: Option<&Element>) -> Option<Observer> {
    let raw = unsafe { bbn_ax_observe(pid, window.map_or(std::ptr::null_mut(), |window| window.0)) };
    (!raw.is_null()).then_some(Observer(raw))
}

/// The window an app's docking takes: its main window, else its focused one, else its first
/// ordinary window that is not minimized.
pub fn dock_window(pid: i32) -> Option<Element> {
    let raw = unsafe { bbn_ax_dock_window(pid) };
    (!raw.is_null()).then_some(Element(raw))
}

/// Launches an app, bringing it forward or not; its process. Waits for the launch.
pub fn open_app(path: &str, activates: bool) -> Result<i32, String> {
    let mut error: *mut c_char = std::ptr::null_mut();
    let pid = unsafe { bbn_open_app(name(path).as_ptr(), c_int::from(activates), &mut error) };
    if pid > 0 {
        return Ok(pid);
    }
    let reason = if error.is_null() {
        "The app did not start.".to_string()
    } else {
        let text = unsafe { CStr::from_ptr(error) }.to_string_lossy().into_owned();
        unsafe { libc::free(error.cast()) };
        text
    };
    Err(reason)
}

pub fn app_hidden(pid: i32) -> bool {
    unsafe { bbn_app_hidden(pid) == 1 }
}

pub fn unhide(pid: i32) -> bool {
    unsafe { bbn_app_unhide(pid) == 1 }
}

pub fn app_active(pid: i32) -> bool {
    unsafe { bbn_app_active(pid) == 1 }
}

pub fn app_alive(pid: i32) -> bool {
    unsafe { bbn_app_alive(pid) == 1 }
}

/// The processes of the app at this bundle path.
pub fn running_pids(app_path: &str) -> Vec<i32> {
    let mut out = [0 as c_int; 64];
    let count = unsafe { bbn_running_pids(name(app_path).as_ptr(), out.as_mut_ptr(), 64) }.max(0) as usize;
    out[..count].to_vec()
}

/// Brings another app forward.
pub fn activate(pid: i32) -> bool {
    unsafe { bbn_activate(pid) == 1 }
}

/// Unhides another app and brings it forward. False when `pid` is no app (a server with no
/// window, a process that is gone).
pub fn bring_forward(pid: i32) -> bool {
    unsafe {
        bbn_app_unhide(pid);
        bbn_activate(pid) == 1
    }
}

/// Whether this app is the active one. Main thread.
pub fn self_active() -> bool {
    unsafe { bbn_self_active() == 1 }
}

/// Takes the activation for this app. Main thread.
pub fn activate_self() {
    unsafe { bbn_activate_self() }
}

/// Hands the activation to another app, from this one. Main thread.
pub fn hand_activation(pid: i32) {
    unsafe { bbn_hand_activation(pid) }
}

/// How this app's window is ordered against another app's window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Above(u32),
    Below(u32),
    FrontRegardless,
}

/// The window-server number of the window holding an AppKit view. Main thread.
///
/// # Safety
/// `view` is a live `NSView`.
pub unsafe fn view_window_number(view: *mut c_void) -> Option<u32> {
    u32::try_from(unsafe { bbn_view_window_number(view) }).ok()
}

/// Orders the window holding an AppKit view. Main thread.
///
/// # Safety
/// `view` is a live `NSView`.
pub unsafe fn order_view_window(view: *mut c_void, order: Order) {
    let (mode, relative) = match order {
        Order::Above(number) => (1, number as c_int),
        Order::Below(number) => (0, number as c_int),
        Order::FrontRegardless => (2, 0),
    };
    unsafe { bbn_view_window_order(view, mode, relative) }
}

/// The frame of the window holding an AppKit view, in Accessibility coordinates. Main thread.
///
/// # Safety
/// `view` is a live `NSView`.
pub unsafe fn view_window_screen_frame(view: *mut c_void) -> Option<Rect> {
    let mut out = [0f64; 4];
    (unsafe { bbn_view_window_screen_frame(view, out.as_mut_ptr()) } == 1).then(|| Rect::new(out[0], out[1], out[2], out[3]))
}

/// Draws the title bar of the window holding an AppKit view dark or light. Main thread.
///
/// # Safety
/// `view` is a live `NSView`.
pub unsafe fn darken_view_window(view: *mut c_void, dark: bool) {
    unsafe { bbn_view_window_dark(view, c_int::from(dark)) }
}

/// Makes the window holding an AppKit view draw over everything and let every click through.
/// Main thread.
///
/// # Safety
/// `view` is a live `NSView`.
pub unsafe fn pass_through(view: *mut c_void) {
    unsafe { bbn_view_window_pass_through(view) }
}

/// Asks for the Accessibility permission with the system's own prompt (once per launch at most,
/// macOS's rule); whether it is granted now. Never under `BABOON_NO_ACCESSIBILITY`.
pub fn ask_trust() -> bool {
    std::env::var_os("BABOON_NO_ACCESSIBILITY").is_none() && unsafe { bbn_ax_ask_trust() == 1 }
}

/// Whether macOS lets this process drive other apps' windows. `BABOON_NO_ACCESSIBILITY` answers
/// no whatever macOS says: a test, or a run that must leave the desktop alone, sets it.
pub fn is_trusted() -> bool {
    std::env::var_os("BABOON_NO_ACCESSIBILITY").is_none() && unsafe { bbn_ax_trusted() == 1 }
}

/// The desktop itself.
#[derive(Debug, Default, Clone, Copy)]
pub struct Ax;

impl Desktop for Ax {
    type Element = Element;

    fn trusted(&self) -> bool {
        is_trusted()
    }

    fn running(&self, app_path: &str) -> Vec<i32> {
        let mut out = [0 as c_int; 64];
        let count = unsafe { bbn_running_pids(name(app_path).as_ptr(), out.as_mut_ptr(), 64) }.max(0) as usize;
        out[..count].to_vec()
    }

    fn running_bundle(&self, identifier: &str) -> Vec<i32> {
        running_bundle(identifier)
    }

    /// Presses the first menu item with this title anywhere in the app's menu bar.
    fn press_menu_item(&self, pid: i32, title: &str) -> bool {
        let Some(bar) = Element::application(pid).and_then(|app| app.element("AXMenuBar")) else { return false };
        for top in bar.elements("AXChildren") {
            for menu in top.elements("AXChildren") {
                if let Some(item) = menu.elements("AXChildren").into_iter().find(|item| item.string("AXTitle") == title) {
                    return item.perform("AXPress");
                }
            }
        }
        false
    }

    fn windows(&self, pid: i32, tabs: bool) -> Vec<RawWindow<Element>> {
        let Some(app) = Element::application(pid) else { return Vec::new() };
        app.elements("AXWindows")
            .into_iter()
            .map(|element| RawWindow {
                title: element.string("AXTitle"),
                minimized: element.flag("AXMinimized"),
                frame: element.frame(),
                document: element.string("AXDocument"),
                tabs: if tabs { element.tab_group().map(|group| (group.clone(), group.tabs())) } else { None },
                element,
            })
            .collect()
    }

    fn set_minimized(&self, window: &Element, minimized: bool) {
        window.set_flag("AXMinimized", minimized);
    }

    fn raise(&self, window: &Element) {
        window.perform("AXRaise");
    }

    fn press(&self, element: &Element) {
        element.perform("AXPress");
    }

    fn press_close(&self, window: &Element) {
        if let Some(button) = window.element("AXCloseButton") {
            button.perform("AXPress");
        }
    }

    fn set_frame(&self, window: &Element, size: WindowSize) -> bool {
        let Some(current) = window.frame() else { return true };
        let Some(target) = target_frame(size, &screens(), (current.x, current.y)) else { return true };
        window.set_frame(target);
        // Terminals snap to their character grid, so allow a cell's worth of difference.
        window.frame().is_none_or(|got| (got.width - target.width).abs() <= 24.0 && (got.height - target.height).abs() <= 24.0)
    }

    fn activate(&self, pid: i32) {
        unsafe { bbn_activate(pid) };
    }

    fn frontmost(&self) -> Option<i32> {
        let pid = unsafe { bbn_frontmost_pid() };
        (pid > 0).then_some(pid)
    }

    fn focused_title(&self, pid: i32) -> Option<String> {
        Some(Element::application(pid)?.element("AXFocusedWindow")?.string("AXTitle"))
    }

    fn keystroke(&self, pid: i32, key: u16, flags: u64) {
        unsafe { bbn_keystroke(pid, key as c_int, flags) }
    }

    fn run(&self, program: &str, args: &[&str]) -> Result<bool, String> {
        crate::shell::run(program, args, None, Duration::from_secs(30)).map(|result| result.ok()).map_err(|error| error.to_string())
    }

    fn copy(&self, text: &str) {
        use std::io::Write;
        let Ok(mut child) = std::process::Command::new("/usr/bin/pbcopy").stdin(std::process::Stdio::piped()).spawn() else { return };
        if let Some(mut input) = child.stdin.take() {
            let _ = input.write_all(text.as_bytes());
        }
        let _ = child.wait();
    }

    fn pause(&self, milliseconds: u64) {
        std::thread::sleep(Duration::from_millis(milliseconds));
    }

    fn now(&self) -> f64 {
        crate::time::now_seconds()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads only: nothing on the desktop is moved, pressed or opened by a test.
    #[test]
    fn the_desktop_answers_without_being_touched() {
        let screens = screens();
        for screen in &screens {
            assert!(screen.frame.width > 0.0 && screen.visible.height <= screen.frame.height);
        }
        assert!(running_bundle("sh.baboon.no-such-app").is_empty());
        assert_eq!(app_path("sh.baboon.no-such-app"), None);
        assert!(app_path("com.apple.Terminal").is_some_and(|path| path.ends_with("Terminal.app")));
        assert!(Ax.running("/Applications/No Such App.app").is_empty());
        assert!(Element::application(std::process::id() as i32).is_some());
        std::env::set_var("BABOON_NO_ACCESSIBILITY", "1");
        assert!(!is_trusted());
    }
}

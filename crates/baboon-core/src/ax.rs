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

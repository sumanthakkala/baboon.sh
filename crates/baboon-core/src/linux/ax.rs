//! `crate::ax` on Linux: a desktop whose other windows cannot be driven.
//!
//! Wayland lets no program see or move another's windows, so nothing here tries: `is_trusted`
//! answers no, which is the path the app already takes on a Mac without the Accessibility
//! permission. Editors and terminals are opened, and left alone after that.

use crate::windows::{Desktop, RawWindow, Rect, WindowSize};
use std::ffi::c_int;
use std::time::Duration;

/// A window of another app. There is never one.
#[derive(Clone, Debug, PartialEq)]
pub enum Element {}

impl Element {
    pub fn frame(&self) -> Option<Rect> {
        match *self {}
    }
}

/// Hears what another app's windows do. There is never one.
pub enum Observer {}

/// How this app's window is ordered against another app's window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Above(u32),
    Below(u32),
    FrontRegardless,
}

pub fn running_bundle(identifier: &str) -> Vec<i32> {
    crate::platform::app_path(identifier).map(|path| running_pids(&path)).unwrap_or_default()
}

pub fn app_path(identifier: &str) -> Option<String> {
    crate::platform::app_path(identifier)
}

/// The processes of the program at this path, this user's only.
pub fn running_pids(app_path: &str) -> Vec<i32> {
    let wanted = crate::canonical_path(app_path);
    crate::process::all_pids().into_iter().filter(|pid| crate::process::executable_path(*pid) == wanted).collect()
}

pub fn window_list() -> Vec<crate::docked::control::OnScreen> {
    Vec::new()
}

pub fn install_events(_: extern "C" fn(c_int, c_int)) {}

pub fn observe(_: i32, _: Option<&Element>) -> Option<Observer> {
    None
}

pub fn dock_window(_: i32) -> Option<Element> {
    None
}

pub fn open_app(_: &str, _: bool) -> Result<i32, String> {
    Err("Docked apps are not available on Linux.".into())
}

pub fn app_hidden(_: i32) -> bool {
    false
}

pub fn unhide(_: i32) -> bool {
    false
}

pub fn app_active(_: i32) -> bool {
    false
}

pub fn app_alive(pid: i32) -> bool {
    crate::process::is_alive(pid)
}

pub fn activate(_: i32) -> bool {
    false
}

pub fn bring_forward(_: i32) -> bool {
    false
}

pub fn ask_trust() -> bool {
    false
}

pub fn is_trusted() -> bool {
    false
}

/// The desktop itself.
#[derive(Debug, Default, Clone, Copy)]
pub struct Ax;

impl Desktop for Ax {
    type Element = Element;

    fn trusted(&self) -> bool {
        false
    }

    fn running(&self, app_path: &str) -> Vec<i32> {
        running_pids(app_path)
    }

    fn running_bundle(&self, identifier: &str) -> Vec<i32> {
        running_bundle(identifier)
    }

    fn press_menu_item(&self, _: i32, _: &str) -> bool {
        false
    }

    fn windows(&self, _: i32, _: bool) -> Vec<RawWindow<Element>> {
        Vec::new()
    }

    fn set_minimized(&self, _: &Element, _: bool) {}

    fn raise(&self, _: &Element) {}

    fn press(&self, _: &Element) {}

    fn press_close(&self, _: &Element) {}

    fn set_frame(&self, _: &Element, _: WindowSize) -> bool {
        true
    }

    fn activate(&self, _: i32) {}

    fn frontmost(&self) -> Option<i32> {
        None
    }

    fn focused_title(&self, _: i32) -> Option<String> {
        None
    }

    fn keystroke(&self, _: i32, _: u16, _: u64) {}

    fn run(&self, program: &str, args: &[&str]) -> Result<bool, String> {
        crate::platform::launch(program, args)
    }

    fn copy(&self, text: &str) {
        crate::platform::copy(text);
    }

    fn pause(&self, milliseconds: u64) {
        std::thread::sleep(Duration::from_millis(milliseconds));
    }

    fn now(&self) -> f64 {
        crate::system::uptime()
    }
}

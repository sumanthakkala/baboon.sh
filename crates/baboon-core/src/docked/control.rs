//! What the controller decides about other apps' windows, from what the window server lists.
//!
//! The window server's on-screen list (front to back) is read once per decision and handed in;
//! everything here is arithmetic over it, so a test writes the list it wants.

use crate::windows::Rect;
use std::collections::HashSet;

/// A window on screen, as the window server lists it, frontmost first.
#[derive(Clone, Debug, PartialEq)]
pub struct OnScreen {
    pub number: u32,
    pub pid: i32,
    /// 0 is an ordinary window; menus, the Dock and the menu bar sit on higher layers.
    pub layer: i32,
    /// In Accessibility coordinates, as a docked window's frame is.
    pub bounds: Rect,
}

/// The given windows in the order they are drawn, frontmost first (those on screen).
pub fn front_to_back(list: &[OnScreen], numbers: &[u32]) -> Vec<u32> {
    list.iter().filter(|window| numbers.contains(&window.number)).map(|window| window.number).collect()
}

/// The frontmost ordinary window of any of these processes.
pub fn topmost_of(list: &[OnScreen], pids: &HashSet<i32>) -> Option<u32> {
    list.iter().find(|window| window.layer == 0 && pids.contains(&window.pid)).map(|window| window.number)
}

/// Whether `number` is drawn above `other` right now; false when either is not on screen.
pub fn is_above(list: &[OnScreen], number: u32, other: u32) -> bool {
    let at = |wanted: u32| list.iter().position(|window| window.number == wanted);
    matches!((at(number), at(other)), (Some(a), Some(b)) if a < b)
}

/// Whether some ordinary window of another process — none of `own` — is drawn above `number`:
/// the docked window is behind a third app, not merely behind this one.
pub fn has_foreign_window_above(list: &[OnScreen], number: u32, own: &HashSet<i32>) -> bool {
    let Some(at) = list.iter().position(|window| window.number == number) else { return false };
    list[..at].iter().any(|window| window.layer == 0 && !own.contains(&window.pid))
}

/// The window server's number for a process's window at (or nearest) a frame. Accessibility has
/// no public way to say which window of a process is which, so the list is matched by owner and
/// bounds, which are in the same coordinates.
pub fn number_near(list: &[OnScreen], pid: i32, frame: Rect) -> Option<u32> {
    let distance =
        |r: &Rect| (r.x - frame.x).abs() + (r.y - frame.y).abs() + (r.width - frame.width).abs() + (r.height - frame.height).abs();
    list.iter()
        .filter(|window| window.pid == pid && window.layer == 0)
        .min_by(|a, b| distance(&a.bounds).total_cmp(&distance(&b.bounds)))
        .map(|window| window.number)
}

/// How much of `frame` lies inside `area`, 0 to 1: an app left running from an earlier launch
/// with its window mostly over the area (`ADOPT` of it) is taken back in without being picked.
pub fn overlap(frame: Rect, area: Rect) -> f64 {
    let width = ((frame.x + frame.width).min(area.x + area.width) - frame.x.max(area.x)).max(0.0);
    let height = ((frame.y + frame.height).min(area.y + area.height) - frame.y.max(area.y)).max(0.0);
    let whole = frame.width * frame.height;
    if whole <= 0.0 {
        0.0
    } else {
        width * height / whole
    }
}

pub const ADOPT: f64 = 0.6;

/// Our own placements are reported back by the app a moment after each: a move or resize
/// heard later than this after the last one is another hand's.
pub const ECHO: f64 = 0.6;
/// Once another hand has moved a docked window, it is put back this long after the last move
/// heard — when that hand has let go.
pub const LET_GO: f64 = 0.25;
/// A placement to the same frame is not made again within this long, unless forced.
pub const SAME_AGAIN: f64 = 0.5;
/// How long an app starting cold is given to put up its window, and how often it is asked.
pub const WINDOW_WAIT: f64 = 25.0;
pub const WINDOW_POLL: f64 = 0.2;
/// An app just unhidden puts its windows back a moment after; the placement is made again then.
pub const SETTLE: f64 = 0.25;
/// What the window server needs between an activation and the next look at its list.
pub const ACTIVATION_PAUSE: f64 = 0.06;

/// Whether a move or resize the window reports is another hand's, to be put back: locked, the
/// window ours, placed by us, and longer ago than our own echo.
pub fn moved_by_hand(locked: bool, has_window: bool, since_placed: Option<f64>) -> bool {
    locked && has_window && since_placed.is_some_and(|since| since > ECHO)
}

/// Whether a placement can be skipped: the same frame was put there a moment ago.
pub fn skips(force: bool, target: Rect, last: Option<Rect>, since_placed: Option<f64>) -> bool {
    !force && last == Some(target) && since_placed.is_some_and(|since| since < SAME_AGAIN)
}

/// Where a docked app stands, as the page says it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// Nothing asked of it yet, or the tab is not showing.
    #[default]
    Idle,
    /// Neither where it was chosen nor anywhere under its bundle identifier.
    NotInstalled,
    /// Placing another app's window needs the Accessibility permission.
    NeedsAccessibility,
    Launching,
    /// Its window is over its pane.
    Docked,
    /// Running, with no window to dock: its window was closed.
    NoWindow,
    Quit,
    /// Hidden from inside the app (⌘H).
    HiddenByUser,
    /// This window is full screen: a Space another app's window cannot join.
    FullScreen,
    Failed(String),
}

/// What a docked app and the system report on their own, as they happen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The app came to the front, by the user's hand or ours.
    Activated(i32),
    Terminated(i32),
    Launched(i32),
    Hidden(i32),
    Unhidden(i32),
    /// The docked window closed.
    WindowDestroyed(i32),
    /// The app opened a window.
    WindowCreated(i32),
    WindowMoved(i32),
    WindowResized(i32),
}

impl Event {
    /// The kinds as the native side numbers them.
    pub fn from_native(kind: i32, pid: i32) -> Option<Event> {
        Some(match kind {
            0 => Event::Activated(pid),
            1 => Event::Terminated(pid),
            2 => Event::Launched(pid),
            3 => Event::Hidden(pid),
            4 => Event::Unhidden(pid),
            5 => Event::WindowDestroyed(pid),
            6 => Event::WindowCreated(pid),
            7 => Event::WindowMoved(pid),
            8 => Event::WindowResized(pid),
            _ => return None,
        })
    }

    pub fn pid(&self) -> i32 {
        match *self {
            Event::Activated(pid)
            | Event::Terminated(pid)
            | Event::Launched(pid)
            | Event::Hidden(pid)
            | Event::Unhidden(pid)
            | Event::WindowDestroyed(pid)
            | Event::WindowCreated(pid)
            | Event::WindowMoved(pid)
            | Event::WindowResized(pid) => pid,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(number: u32, pid: i32, layer: i32, x: f64) -> OnScreen {
        OnScreen { number, pid, layer, bounds: Rect::new(x, 100.0, 800.0, 600.0) }
    }

    #[test]
    fn the_list_says_what_is_drawn_over_what() {
        // Front to back: a menu (layer 25), a third app's window, the docked one, ours.
        let list = [window(9, 300, 25, 0.0), window(7, 200, 0, 0.0), window(5, 100, 0, 40.0), window(3, 1, 0, 0.0)];
        assert_eq!(front_to_back(&list, &[3, 5, 11]), [5, 3]);
        assert_eq!(topmost_of(&list, &[100, 300].into()), Some(5), "a menu on its own layer does not count");
        assert!(is_above(&list, 5, 3));
        assert!(!is_above(&list, 3, 5));
        assert!(!is_above(&list, 11, 3), "a window not on screen is above nothing");
        let own: HashSet<i32> = [100, 1].into();
        assert!(has_foreign_window_above(&list, 5, &own), "the third app's window is over the docked one");
        assert!(!has_foreign_window_above(&list, 7, &own), "a menu on its own layer does not count");
        let own: HashSet<i32> = [100, 1, 200].into();
        assert!(!has_foreign_window_above(&list, 3, &own));
    }

    #[test]
    fn a_window_is_known_by_its_owner_and_where_it_is() {
        let list = [window(5, 100, 0, 600.0), window(6, 100, 0, 44.0), window(7, 100, 3, 40.0), window(8, 200, 0, 40.0)];
        assert_eq!(number_near(&list, 100, Rect::new(40.0, 100.0, 800.0, 600.0)), Some(6));
        assert_eq!(number_near(&list, 300, Rect::new(40.0, 100.0, 800.0, 600.0)), None);
    }

    #[test]
    fn our_own_placements_are_not_taken_for_a_hand() {
        assert!(!moved_by_hand(true, true, Some(0.2)), "the echo of our own placement");
        assert!(moved_by_hand(true, true, Some(0.9)));
        assert!(!moved_by_hand(false, true, Some(0.9)), "unlocked, a window goes where it is put");
        assert!(!moved_by_hand(true, true, None), "never placed: nothing to put back");
        let frame = Rect::new(0.0, 0.0, 10.0, 10.0);
        assert!(skips(false, frame, Some(frame), Some(0.1)));
        assert!(!skips(true, frame, Some(frame), Some(0.1)));
        assert!(!skips(false, frame, Some(frame), Some(0.8)));
        assert!(!skips(false, frame, None, None));
    }

    #[test]
    fn a_window_mostly_over_the_area_is_taken_back() {
        let area = Rect::new(0.0, 0.0, 1000.0, 800.0);
        assert!(overlap(Rect::new(100.0, 100.0, 500.0, 500.0), area) >= ADOPT);
        assert!(overlap(Rect::new(900.0, 100.0, 500.0, 500.0), area) < ADOPT);
        assert_eq!(overlap(Rect::new(0.0, 0.0, 0.0, 0.0), area), 0.0);
    }

    #[test]
    fn events_come_numbered_from_the_native_side() {
        assert_eq!(Event::from_native(0, 42), Some(Event::Activated(42)));
        assert_eq!(Event::from_native(8, 42).map(|event| event.pid()), Some(42));
        assert_eq!(Event::from_native(9, 42), None);
    }
}

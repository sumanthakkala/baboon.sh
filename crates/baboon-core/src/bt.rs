//! The CoreBluetooth central that asks other makers' LE devices for their battery
//! (`csrc/bt.m`), behind plain functions. Main thread only.
//!
//! Making the central is what has macOS ask the user, and macOS ends a process whose bundle
//! does not say why it uses Bluetooth: `start` is called only by the app, when access is
//! already allowed or the user asked for it, and only when `usage_described`.

use crate::bluetooth::{Access, LiveReading};

#[cfg_attr(target_os = "macos", path = "macos/bt.rs")]
#[cfg_attr(target_os = "linux", path = "linux/bt.rs")]
mod native;

pub use native::{authorization, pause, readings, rescan, resume, start, usage_described};

/// What macOS has decided about this app and Bluetooth, before any central is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Authorization {
    NotDetermined,
    Denied,
    Allowed,
}

impl Authorization {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn from_raw(raw: i32) -> Authorization {
        match raw {
            0 => Authorization::NotDetermined,
            3 => Authorization::Allowed,
            _ => Authorization::Denied,
        }
    }
}

/// What a central's state means for the card; none for a state that says nothing yet
/// (unknown, resetting).
pub fn access_of_state(state: i32) -> Option<Access> {
    match state {
        5 => Some(Access::Allowed),
        4 => Some(Access::Off),
        3 => Some(Access::Denied),
        2 => Some(Access::Unavailable),
        _ => None,
    }
}

/// The central's readings as `bbn_bt_readings` writes them: the percent, a tab, the name.
pub fn parse_readings(text: &str) -> Vec<LiveReading> {
    text.lines()
        .filter_map(|line| {
            let (percent, name) = line.split_once('\t')?;
            Some(LiveReading { name: name.to_string(), percent: percent.trim().parse().ok()? })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_centrals_words_are_read_back() {
        let read = parse_readings("80\tTest Keyboard\n7\tMouse\twith a tab\nnot a line\n");
        assert_eq!(
            read,
            [LiveReading { name: "Test Keyboard".into(), percent: 80 }, LiveReading { name: "Mouse\twith a tab".into(), percent: 7 }]
        );
        assert_eq!(access_of_state(5), Some(Access::Allowed));
        assert_eq!(access_of_state(4), Some(Access::Off));
        assert_eq!(access_of_state(3), Some(Access::Denied));
        assert_eq!(access_of_state(1), None);
        assert_eq!(Authorization::from_raw(0), Authorization::NotDetermined);
        assert_eq!(Authorization::from_raw(2), Authorization::Denied);
        assert_eq!(Authorization::from_raw(3), Authorization::Allowed);
    }
}

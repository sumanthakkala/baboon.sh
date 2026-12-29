//! There is no central to make on Linux: BlueZ has every device's battery already, and
//! `bluetooth::system_profile` reads them all from it.

use super::Authorization;
use std::os::raw::c_int;

pub fn authorization() -> Authorization {
    Authorization::Denied
}

pub fn usage_described() -> bool {
    false
}

pub fn start(_: extern "C" fn(c_int), _: extern "C" fn()) {}
pub fn resume() {}
pub fn pause() {}
pub fn rescan() {}
pub fn readings() -> Vec<crate::bluetooth::LiveReading> {
    Vec::new()
}

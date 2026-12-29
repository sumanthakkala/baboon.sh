//! CoreBluetooth, through `csrc/bt.m`.

use super::{parse_readings, Authorization};
use crate::bluetooth::LiveReading;
use std::ffi::CStr;
use std::os::raw::{c_char, c_int};

unsafe extern "C" {
    fn bbn_bt_authorization() -> c_int;
    fn bbn_bt_usage_described() -> c_int;
    fn bbn_bt_start(on_state: extern "C" fn(c_int), on_change: extern "C" fn());
    fn bbn_bt_resume();
    fn bbn_bt_pause();
    fn bbn_bt_rescan();
    fn bbn_bt_readings() -> *mut c_char;
}

pub fn authorization() -> Authorization {
    // SAFETY: a class property read.
    Authorization::from_raw(unsafe { bbn_bt_authorization() })
}

pub fn usage_described() -> bool {
    // SAFETY: a read of the main bundle's Info.plist.
    unsafe { bbn_bt_usage_described() == 1 }
}

/// Makes the central once. Main thread.
pub fn start(on_state: extern "C" fn(c_int), on_change: extern "C" fn()) {
    if std::env::var_os("BABOON_NO_BLUETOOTH").is_some() {
        return;
    }
    // SAFETY: main thread, as the app's caller is; the callbacks live for the process.
    unsafe { bbn_bt_start(on_state, on_change) }
}

pub fn resume() {
    // SAFETY: a no-op without a central.
    unsafe { bbn_bt_resume() }
}

pub fn pause() {
    // SAFETY: as above.
    unsafe { bbn_bt_pause() }
}

pub fn rescan() {
    // SAFETY: as above.
    unsafe { bbn_bt_rescan() }
}

pub fn readings() -> Vec<LiveReading> {
    // SAFETY: a strdup'd string, freed here.
    let raw = unsafe { bbn_bt_readings() };
    if raw.is_null() {
        return Vec::new();
    }
    let text = unsafe { CStr::from_ptr(raw) }.to_string_lossy().into_owned();
    unsafe { libc::free(raw.cast()) };
    parse_readings(&text)
}

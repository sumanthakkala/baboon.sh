//! Signposts for Instruments: intervals around the slow reads, events at the moments a click
//! lands. The names are constants and carry no path, command or file contents. A signpost
//! nobody is recording costs a check of one flag; turn on the Points of Interest track (or the
//! `sh.baboon.app` / `Performance` category) when profiling a release build.

use std::ffi::CStr;
#[cfg(target_os = "macos")]
use std::ffi::{c_char, c_void};
#[cfg(target_os = "macos")]
use std::sync::OnceLock;

#[cfg(target_os = "macos")]
extern "C" {
    static __dso_handle: c_void;
    fn os_log_create(subsystem: *const c_char, category: *const c_char) -> *mut c_void;
    fn os_signpost_enabled(log: *mut c_void) -> bool;
    fn os_signpost_id_generate(log: *mut c_void) -> u64;
    fn _os_signpost_emit_with_name_impl(
        dso: *const c_void,
        log: *mut c_void,
        kind: u8,
        id: u64,
        name: *const c_char,
        format: *const c_char,
        buffer: *mut u8,
        size: u32,
    );
}

#[cfg(target_os = "macos")]
const EVENT: u8 = 0;
#[cfg(target_os = "macos")]
const BEGIN: u8 = 1;
#[cfg(target_os = "macos")]
const END: u8 = 2;

#[cfg(target_os = "macos")]
struct Log(*mut c_void);
// The log object is the system's and is made for use from any thread.
#[cfg(target_os = "macos")]
unsafe impl Send for Log {}
#[cfg(target_os = "macos")]
unsafe impl Sync for Log {}

#[cfg(target_os = "macos")]
fn log() -> *mut c_void {
    static LOG: OnceLock<Log> = OnceLock::new();
    LOG.get_or_init(|| Log(unsafe { os_log_create(c"sh.baboon.app".as_ptr(), c"Performance".as_ptr()) })).0
}

#[cfg(target_os = "macos")]
fn emit(kind: u8, id: u64, name: &'static CStr) {
    // An empty message: a summary byte and an argument count, both zero.
    let mut buffer = [0u8; 2];
    unsafe {
        _os_signpost_emit_with_name_impl(
            &__dso_handle,
            log(),
            kind,
            id,
            name.as_ptr(),
            c"".as_ptr(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
        )
    };
}

/// Whether anything is recording; what every call checks first.
pub fn enabled() -> bool {
    #[cfg(target_os = "macos")]
    {
        unsafe { os_signpost_enabled(log()) }
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// A moment: a selection made, a pane split.
pub fn event(name: &'static CStr) {
    #[cfg(target_os = "macos")]
    if enabled() {
        emit(EVENT, u64::MAX - 1, name);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = name;
}

/// An interval, ended when the value is dropped — at every way out of the work it is around.
#[must_use = "the interval ends when this is dropped"]
pub struct Span {
    name: &'static CStr,
    id: Option<u64>,
}

pub fn span(name: &'static CStr) -> Span {
    #[cfg(target_os = "macos")]
    {
        if !enabled() {
            return Span { name, id: None };
        }
        let id = unsafe { os_signpost_id_generate(log()) };
        emit(BEGIN, id, name);
        Span { name, id: Some(id) }
    }
    #[cfg(not(target_os = "macos"))]
    {
        Span { name, id: None }
    }
}

impl Span {
    /// Whether the interval is being recorded.
    pub fn recording(&self) -> bool {
        self.id.is_some()
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        if let Some(id) = self.id {
            emit(END, id, self.name);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = self.name;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With nothing recording the calls are the flag's check and no more; with a recorder
    /// attached they emit. Either way an interval opens and closes without a fault.
    #[test]
    fn signposts_open_and_close_whether_or_not_anything_records() {
        event(c"Workbench selected");
        let outer = span(c"Workspace refresh");
        {
            let _inner = span(c"Activity refresh");
        }
        assert_eq!(outer.recording(), enabled());
        drop(outer);
        let spans: Vec<Span> = (0..64).map(|_| span(c"File preview")).collect();
        drop(spans);
        // The system's own entry point, called as a recorder would have it called: the
        // arguments are in the shape it takes, recording or not.
        #[cfg(target_os = "macos")]
        {
            let id = unsafe { os_signpost_id_generate(log()) };
            assert!(id != 0);
            emit(BEGIN, id, c"Commit history");
            emit(EVENT, u64::MAX - 1, c"Workbench pane split");
            emit(END, id, c"Commit history");
        }
    }
}

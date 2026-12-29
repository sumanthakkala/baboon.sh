//! One worktree's file-system event stream on macOS (`csrc/watch.c`).

use super::{classify_in, normalized, Kinds};
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::mpsc::Sender;
use std::sync::Mutex;

#[repr(C)]
struct Handle {
    _private: [u8; 0],
}

type Callback = extern "C" fn(*mut c_void, usize, *const *const c_char, *const u32);

extern "C" {
    fn baboon_watch_start(paths: *const *const c_char, count: usize, callback: Callback, info: *mut c_void) -> *mut Handle;
    fn baboon_watch_stop(watch: *mut Handle);
}

/// What a stream's callback needs, owned by the stream for as long as it runs.
struct Context {
    root: String,
    repository_directories: Vec<String>,
    sender: Mutex<Sender<(String, Kinds)>>,
}

/// Must-scan-subdirectories, user dropped, kernel dropped.
const DROPPED: u32 = 0x1 | 0x2 | 0x4;

extern "C" fn noticed(info: *mut c_void, count: usize, paths: *const *const c_char, flags: *const u32) {
    // Safety: `info` is the `Context` handed to `baboon_watch_start`, freed only after
    // `baboon_watch_stop` has drained the queue this runs on; `paths` and `flags` hold `count`
    // entries for the length of this call.
    let context = unsafe { &*(info as *const Context) };
    let mut kinds = Kinds::default();
    for index in 0..count {
        if unsafe { *flags.add(index) } & DROPPED != 0 {
            kinds = Kinds::ALL;
            break;
        }
        let path = unsafe { CStr::from_ptr(*paths.add(index)) }.to_string_lossy();
        // The kernel names /tmp and /var as /private/…; the directories were named without.
        if let Some(kind) = classify_in(&normalized(&path), &context.repository_directories) {
            kinds = kinds.union(kind);
        }
        if kinds == Kinds::ALL {
            break;
        }
    }
    if !kinds.is_empty() {
        if let Ok(sender) = context.sender.lock() {
            let _ = sender.send((context.root.clone(), kinds));
        }
    }
}

pub(super) struct Stream {
    handle: *mut Handle,
    context: *mut Context,
}

// Safety: the handle and context are only passed back to the C side, which serializes on the
// stream's own queue.
unsafe impl Send for Stream {}

impl Stream {
    pub(super) fn start(root: &str, repository_directories: Vec<String>, sender: Sender<(String, Kinds)>) -> Option<Stream> {
        let paths: Vec<CString> = std::iter::once(root)
            .chain(repository_directories.iter().map(String::as_str))
            .filter_map(|path| CString::new(path).ok())
            .collect();
        let pointers: Vec<*const c_char> = paths.iter().map(|path| path.as_ptr()).collect();
        let context = Box::into_raw(Box::new(Context { root: root.to_string(), repository_directories, sender: Mutex::new(sender) }));
        let handle = unsafe { baboon_watch_start(pointers.as_ptr(), pointers.len(), noticed, context as *mut c_void) };
        if handle.is_null() {
            drop(unsafe { Box::from_raw(context) });
            return None;
        }
        Some(Stream { handle, context })
    }

    /// Off the caller's thread: stopping a stream waits on its queue, and a busy worktree (a
    /// build writing thousands of files) can have a queue's worth of events pending.
    pub(super) fn stop(self) {
        std::thread::spawn(move || {
            let stream = self;
            unsafe {
                baboon_watch_stop(stream.handle);
                drop(Box::from_raw(stream.context));
            }
        });
    }
}

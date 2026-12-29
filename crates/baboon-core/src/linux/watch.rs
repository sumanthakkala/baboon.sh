//! One worktree's file-system events on Linux: inotify, on a thread of the stream's own.
//!
//! inotify watches single folders, so every folder worth hearing of gets a watch, and one made
//! later is added as it appears. Folders whose events mean nothing (dependencies, build output,
//! git's objects) are not watched at all: they are most of a worktree, and each watch counts
//! against the user's limit. When the limit is reached the rest goes unheard, and the app's
//! paced read covers it.

use super::{classify_in, Kinds, REPOSITORY_NAMES};
use std::collections::HashMap;
use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

const MASK: u32 = libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO
    | libc::IN_CLOSE_WRITE
    | libc::IN_MODIFY
    | libc::IN_ONLYDIR
    | libc::IN_DONT_FOLLOW
    | libc::IN_EXCL_UNLINK;

pub(super) struct Stream {
    /// Closing this end is what ends the thread.
    _stop: OwnedFd,
}

struct Watched {
    inotify: OwnedFd,
    root: String,
    repository_directories: Vec<String>,
    folders: HashMap<i32, PathBuf>,
    full: bool,
}

impl Stream {
    pub(super) fn start(root: &str, repository_directories: Vec<String>, sender: Sender<(String, Kinds)>) -> Option<Stream> {
        // SAFETY: a new descriptor of this process's own, or -1.
        let inotify = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
        if inotify < 0 {
            return None;
        }
        // SAFETY: just made, and owned by nothing else.
        let inotify = unsafe { OwnedFd::from_raw_fd(inotify) };
        let mut ends = [0; 2];
        // SAFETY: the array holds the two descriptors.
        if unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return None;
        }
        // SAFETY: as above, each owned once.
        let (stopped, stop) = unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) };
        let mut watched = Watched { inotify, root: root.to_string(), repository_directories, folders: HashMap::new(), full: false };
        // The folders themselves at once, so what happens from now on is heard; what is under
        // them is walked on the thread, since a large tree takes a moment.
        let tops: Vec<PathBuf> =
            std::iter::once(watched.root.clone()).chain(watched.repository_directories.clone()).map(PathBuf::from).collect();
        if !watched.add(&tops[0]) {
            return None;
        }
        std::thread::Builder::new()
            .name("worktree-events".into())
            .spawn(move || {
                for top in &tops {
                    watched.add_tree(top, &stopped);
                }
                watched.listen(&stopped, &sender);
            })
            .ok()?;
        Some(Stream { _stop: stop })
    }

    pub(super) fn stop(self) {}
}

/// Whether the other end of the pipe is closed, or an event waits; `None` for neither yet.
fn wait(inotify: &OwnedFd, stopped: &OwnedFd, milliseconds: i32) -> (bool, bool) {
    let mut polled = [
        libc::pollfd { fd: stopped.as_raw_fd(), events: libc::POLLIN, revents: 0 },
        libc::pollfd { fd: inotify.as_raw_fd(), events: libc::POLLIN, revents: 0 },
    ];
    // SAFETY: two entries, as passed.
    unsafe { libc::poll(polled.as_mut_ptr(), 2, milliseconds) };
    (polled[0].revents != 0, polled[1].revents != 0)
}

impl Watched {
    fn add(&mut self, folder: &Path) -> bool {
        let Ok(path) = CString::new(folder.as_os_str().as_bytes()) else { return false };
        // SAFETY: the descriptor is open and the path NUL-terminated.
        let watch = unsafe { libc::inotify_add_watch(self.inotify.as_raw_fd(), path.as_ptr(), MASK) };
        if watch < 0 {
            self.full |= std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOSPC);
            return false;
        }
        self.folders.insert(watch, folder.to_path_buf());
        true
    }

    /// Whether anything under `folder` can mean something.
    fn worth(&self, folder: &Path) -> bool {
        let path = folder.to_string_lossy();
        for directory in &self.repository_directories {
            let Some(relative) = path.strip_prefix(directory.as_str()) else { continue };
            let first = relative.split('/').find(|part| !part.is_empty()).unwrap_or("");
            // Another worktree's own directory is that one's to hear.
            return first.is_empty() || first == "info" || REPOSITORY_NAMES.contains(&first);
        }
        // A build's own folder says so (cargo's `target`, and others that follow the convention).
        classify_in(&path, &self.repository_directories).is_some() && !folder.join("CACHEDIR.TAG").exists()
    }

    fn add_tree(&mut self, top: &Path, stopped: &OwnedFd) {
        let mut waiting = vec![top.to_path_buf()];
        while let Some(folder) = waiting.pop() {
            if self.full || !self.add(&folder) {
                continue;
            }
            if self.folders.len() % 256 == 0 && wait(&self.inotify, stopped, 0).0 {
                return;
            }
            let inside = std::fs::read_dir(&folder).into_iter().flatten().flatten();
            waiting.extend(
                inside
                    .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                    .map(|entry| entry.path())
                    .filter(|path| self.worth(path)),
            );
        }
    }

    fn listen(&mut self, stopped: &OwnedFd, sender: &Sender<(String, Kinds)>) {
        #[repr(align(8))]
        struct Buffer([u8; 16 * 1024]);
        let mut buffer = Buffer([0; 16 * 1024]);
        const HEAD: usize = std::mem::size_of::<libc::inotify_event>();
        loop {
            let (ended, ready) = wait(&self.inotify, stopped, -1);
            if ended {
                return;
            }
            if !ready {
                continue;
            }
            // SAFETY: the buffer is this frame's, of the length passed.
            let got = unsafe { libc::read(self.inotify.as_raw_fd(), buffer.0.as_mut_ptr().cast(), buffer.0.len()) };
            if got <= 0 {
                continue;
            }
            let (mut at, got, mut kinds) = (0, got as usize, Kinds::default());
            while at + HEAD <= got {
                // SAFETY: the kernel writes whole events, aligned, within what it said it wrote.
                let event = unsafe { &*buffer.0.as_ptr().add(at).cast::<libc::inotify_event>() };
                let name = &buffer.0[at + HEAD..(at + HEAD + event.len as usize).min(got)];
                at += HEAD + event.len as usize;
                if event.mask & libc::IN_Q_OVERFLOW != 0 {
                    kinds = Kinds::ALL;
                    continue;
                }
                if event.mask & libc::IN_IGNORED != 0 {
                    self.folders.remove(&event.wd);
                    continue;
                }
                let Some(folder) = self.folders.get(&event.wd) else { continue };
                let name = &name[..name.iter().position(|byte| *byte == 0).unwrap_or(name.len())];
                let path = folder.join(std::ffi::OsStr::from_bytes(name));
                if let Some(kind) = classify_in(&path.to_string_lossy(), &self.repository_directories) {
                    kinds = kinds.union(kind);
                }
                // A folder that has just appeared, by itself or moved here with all it holds.
                if event.mask & libc::IN_ISDIR != 0 && event.mask & (libc::IN_CREATE | libc::IN_MOVED_TO) != 0 && self.worth(&path) {
                    self.add_tree(&path, stopped);
                }
            }
            if !kinds.is_empty() && sender.send((self.root.clone(), kinds)).is_err() {
                return;
            }
        }
    }
}

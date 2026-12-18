//! Watches the worktrees of the open tabs and says which of them changed, so the app can
//! re-read on a change instead of on a timer.
//!
//! One file-system event stream per worktree root. A linked worktree's own git directory and
//! the repository's common directory are outside its root, so both are watched as well.
//! Events are classified on the stream's queue — the app is told only *which* worktree changed
//! and *what kind* of change it was — and coalesced over a short settle window, because a
//! checkout or a build produces thousands of events for one meaningful change.
//!
//! Dropped events (the kernel or the user-space buffer overflowing) are reported as every kind
//! at once: the reader must rescan. The watcher is not infallible; callers keep a paced
//! fallback read.

use crate::process::normalized;
use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::Path;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What a change touched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Kinds(u8);

impl Kinds {
    /// The working tree: file contents, new or removed files.
    pub const FILES: Kinds = Kinds(1);
    /// The index or HEAD or refs: staging, commits, branch switches.
    pub const REPOSITORY: Kinds = Kinds(2);
    /// The rules that decide which paths are ignored.
    pub const IGNORE: Kinds = Kinds(4);
    pub const ALL: Kinds = Kinds(7);

    pub fn union(self, other: Kinds) -> Kinds {
        Kinds(self.0 | other.0)
    }

    pub fn contains(self, other: Kinds) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// How long events are gathered before the app is told. Long enough to swallow a checkout or
/// a save-all, short enough that the list feels live.
pub const SETTLE: Duration = Duration::from_millis(450);

const REPOSITORY_NAMES: [&str; 9] =
    ["index", "HEAD", "ORIG_HEAD", "MERGE_HEAD", "FETCH_HEAD", "packed-refs", "refs", "rebase-merge", "rebase-apply"];
const NOISE: [&str; 10] = [
    "/node_modules/",
    "/.build/",
    "/build.noindex/",
    "/.next/",
    "/dist/",
    "/.turbo/",
    "/.cache/",
    "/DerivedData/",
    "/.venv/",
    "/__pycache__/",
];

/// The git directories that hold a worktree's state: its own and, for a linked worktree, the
/// repository's common one. Longest first, so a path under both is matched to the nearer.
pub fn repository_directories(root: &str) -> Vec<String> {
    let dot_git = Path::new(root).join(".git");
    let Ok(info) = std::fs::metadata(&dot_git) else { return Vec::new() };
    let git_dir = if info.is_dir() {
        dot_git
    } else {
        let Some(path) =
            std::fs::read_to_string(&dot_git).ok().and_then(|text| text.strip_prefix("gitdir: ").map(|path| path.trim().to_string()))
        else {
            return Vec::new();
        };
        Path::new(root).join(path)
    };
    let canonical = |path: &Path| normalized(&crate::canonical_path(&path.to_string_lossy()));
    let mut directories = vec![canonical(&git_dir)];
    if let Ok(common) = std::fs::read_to_string(git_dir.join("commondir")) {
        let directory = canonical(&git_dir.join(common.trim()));
        if !directories.contains(&directory) {
            directories.push(directory);
        }
    }
    directories.sort_by_key(|directory| std::cmp::Reverse(directory.chars().count()));
    directories
}

/// What an event at `path` means for a worktree whose git directories are known.
pub fn classify_in(path: &str, repository_directories: &[String]) -> Option<Kinds> {
    for directory in repository_directories {
        if path == directory {
            return Some(Kinds::REPOSITORY);
        }
        if let Some(relative) = path.strip_prefix(directory.as_str()).and_then(|rest| rest.strip_prefix('/')) {
            if relative == "info/exclude" {
                return Some(Kinds::FILES.union(Kinds::IGNORE));
            }
            let first = relative.split('/').find(|part| !part.is_empty()).unwrap_or("");
            return REPOSITORY_NAMES.contains(&first).then_some(Kinds::REPOSITORY);
        }
    }
    classify(path)
}

/// What an event at `path` means, or `None` when it means nothing: git's own object churn,
/// dependency and build output.
pub fn classify(path: &str) -> Option<Kinds> {
    if path.ends_with("/.gitignore") || path.ends_with("/.git/info/exclude") {
        return Some(Kinds::FILES.union(Kinds::IGNORE));
    }
    if let Some(at) = path.find("/.git/") {
        let first = path[at + 6..].split('/').find(|part| !part.is_empty()).unwrap_or("");
        return (REPOSITORY_NAMES.contains(&first) || first == "worktrees").then_some(Kinds::REPOSITORY);
    }
    if NOISE.iter().any(|noise| path.contains(noise) || path.ends_with(&noise[..noise.len() - 1])) || path.ends_with("/.DS_Store") {
        return None;
    }
    Some(Kinds::FILES)
}

// MARK: Streams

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

struct Stream {
    handle: *mut Handle,
    context: *mut Context,
}

// Safety: the handle and context are only passed back to the C side, which serializes on the
// stream's own queue.
unsafe impl Send for Stream {}

impl Stream {
    fn start(root: &str, repository_directories: Vec<String>, sender: Sender<(String, Kinds)>) -> Option<Stream> {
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
    fn stop(self) {
        std::thread::spawn(move || {
            let stream = self;
            unsafe {
                baboon_watch_stop(stream.handle);
                drop(Box::from_raw(stream.context));
            }
        });
    }
}

/// The watcher. `sync` says which worktrees to watch; `on_change` hears, on the watcher's own
/// thread, which of them changed and how, once per settle window.
pub struct Watcher {
    streams: HashMap<String, Stream>,
    desired: Arc<Mutex<HashSet<String>>>,
    sender: Sender<(String, Kinds)>,
}

impl Watcher {
    pub fn new(on_change: impl Fn(HashMap<String, Kinds>) + Send + 'static) -> Watcher {
        let (sender, receiver) = channel::<(String, Kinds)>();
        let desired: Arc<Mutex<HashSet<String>>> = Arc::default();
        let watched = desired.clone();
        std::thread::Builder::new()
            .name("worktree-watcher".into())
            .spawn(move || {
                // Ends when the watcher and every stream have let go of their senders.
                while let Ok((root, kinds)) = receiver.recv() {
                    let mut pending: HashMap<String, Kinds> = [(root, kinds)].into();
                    let deadline = Instant::now() + SETTLE;
                    while let Ok((root, kinds)) = receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                        let entry = pending.entry(root).or_default();
                        *entry = entry.union(kinds);
                    }
                    // A worktree no longer watched says nothing, even if its events were in flight.
                    if let Ok(watched) = watched.lock() {
                        pending.retain(|root, _| watched.contains(root));
                    }
                    if !pending.is_empty() {
                        on_change(pending);
                    }
                }
            })
            .expect("the watcher's thread");
        Watcher { streams: HashMap::new(), desired, sender }
    }

    /// Watches exactly `paths`. Streams for paths already watched are left alone, so calling
    /// this on every tab change costs nothing when the set is the same.
    pub fn sync(&mut self, paths: &HashSet<String>) {
        {
            let mut desired = self.desired.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if *desired == *paths {
                return;
            }
            *desired = paths.clone();
        }
        let gone: Vec<String> = self.streams.keys().filter(|path| !paths.contains(*path)).cloned().collect();
        for path in gone {
            if let Some(stream) = self.streams.remove(&path) {
                stream.stop();
            }
        }
        for path in paths {
            if !self.streams.contains_key(path) {
                if let Some(stream) = Stream::start(path, repository_directories(path), self.sender.clone()) {
                    self.streams.insert(path.clone(), stream);
                }
            }
        }
    }

    pub fn watched(&self) -> Vec<String> {
        let mut paths: Vec<String> = self.streams.keys().cloned().collect();
        paths.sort();
        paths
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        for (_, stream) in self.streams.drain() {
            stream.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(folder: &str, args: &[&str]) {
        let output = Command::new("git").args(args).current_dir(folder).output().unwrap();
        assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
    }

    fn repository(name: &str) -> (String, String) {
        let base = normalized(&crate::canonical_path(&std::env::temp_dir().to_string_lossy()));
        let folder = format!("{base}/baboon-watch-{}-{name}", std::process::id());
        let _ = std::fs::remove_dir_all(&folder);
        let main = format!("{folder}/main");
        std::fs::create_dir_all(&main).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        for (key, value) in [("user.name", "t"), ("user.email", "t@example.invalid"), ("commit.gpgsign", "false")] {
            git(&main, &["config", key, value]);
        }
        std::fs::write(format!("{main}/a.txt"), "a").unwrap();
        git(&main, &["add", "."]);
        git(&main, &["commit", "-q", "-m", "one"]);
        (folder, main)
    }

    #[test]
    fn a_linked_worktrees_own_and_common_git_directories_are_known_and_events_mean_what_they_touch() {
        let (folder, main) = repository("classify");
        let linked = format!("{folder}/linked");
        git(&main, &["worktree", "add", "-q", "-b", "task", &linked]);
        let directories = repository_directories(&linked);
        let (own, common) = (format!("{main}/.git/worktrees/linked"), format!("{main}/.git"));
        assert_eq!(directories, [own.clone(), common.clone()], "the nearer directory first");
        assert_eq!(repository_directories(&main), std::slice::from_ref(&common));
        assert!(repository_directories(&folder).is_empty(), "not a repository");

        assert_eq!(classify_in(&format!("{own}/index"), &directories), Some(Kinds::REPOSITORY));
        assert_eq!(classify_in(&own, &directories), Some(Kinds::REPOSITORY));
        assert_eq!(classify_in(&format!("{common}/refs/heads/task"), &directories), Some(Kinds::REPOSITORY));
        assert_eq!(classify_in(&format!("{common}/objects/ab/cdef"), &directories), None);
        assert_eq!(classify_in(&format!("{common}/info/exclude"), &directories), Some(Kinds::FILES.union(Kinds::IGNORE)));
        assert_eq!(classify(&format!("{linked}/node_modules")), None);
        assert_eq!(classify(&format!("{linked}/node_modules/react/index.js")), None);
        assert_eq!(classify(&format!("{linked}/.DS_Store")), None);
        assert_eq!(classify(&format!("{linked}/.gitignore")), Some(Kinds::FILES.union(Kinds::IGNORE)));
        assert_eq!(classify(&format!("{linked}/src/main.rs")), Some(Kinds::FILES));
        assert_eq!(classify("/r/.git/worktrees/x/HEAD"), Some(Kinds::REPOSITORY));
        assert_eq!(classify("/r/.git/objects/ab/cd"), None);
        assert!(Kinds::ALL.contains(Kinds::IGNORE) && !Kinds::FILES.contains(Kinds::REPOSITORY) && Kinds::default().is_empty());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_change_is_heard_once_settled_and_a_worktree_no_longer_watched_says_nothing() {
        let (folder, main) = repository("events");
        let heard: Arc<Mutex<Vec<HashMap<String, Kinds>>>> = Arc::default();
        let sink = heard.clone();
        let mut watcher = Watcher::new(move |changed| sink.lock().unwrap().push(changed));
        watcher.sync(&[main.clone()].into());
        assert_eq!(watcher.watched(), std::slice::from_ref(&main));
        type Heard = [HashMap<String, Kinds>];
        let wait = |until: &dyn Fn(&Heard) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(20);
            while Instant::now() < deadline {
                if until(&heard.lock().unwrap()) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            false
        };
        // A stream takes a moment to begin delivering; write until it is heard.
        let mut round = 0;
        let files =
            |all: &[HashMap<String, Kinds>]| all.iter().any(|changed| changed.get(&main).is_some_and(|kinds| kinds.contains(Kinds::FILES)));
        while !files(&heard.lock().unwrap()) && round < 40 {
            std::fs::write(format!("{main}/typed-{round}.txt"), "x").unwrap();
            std::thread::sleep(Duration::from_millis(250));
            round += 1;
        }
        assert!(wait(&files), "a file written in the worktree is heard");

        git(&main, &["add", "."]);
        git(&main, &["commit", "-q", "-m", "two"]);
        assert!(
            wait(&|all| all.iter().any(|changed| changed.get(&main).is_some_and(|kinds| kinds.contains(Kinds::REPOSITORY)))),
            "a commit is a repository change"
        );
        std::fs::write(format!("{main}/.gitignore"), "*.log\n").unwrap();
        assert!(
            wait(&|all| all.iter().any(|changed| changed.get(&main).is_some_and(|kinds| kinds.contains(Kinds::IGNORE)))),
            "the ignore rules changing is its own kind"
        );

        watcher.sync(&HashSet::new());
        assert!(watcher.watched().is_empty());
        std::thread::sleep(SETTLE * 2);
        let before = heard.lock().unwrap().len();
        std::fs::write(format!("{main}/after.txt"), "x").unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(heard.lock().unwrap().len(), before, "nothing is said about a worktree that is no longer watched");
        drop(watcher);
        let _ = std::fs::remove_dir_all(&folder);
    }
}

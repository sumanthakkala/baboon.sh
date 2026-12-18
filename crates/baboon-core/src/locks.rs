//! Worktree lock files: which agent is working in a worktree.
//!
//! An agent, or a script that starts one, can mark a worktree as taken by leaving a small text
//! file in its root. Baboon.sh never creates that file. It reads it to show who is there and to
//! hold back a deletion, and it removes one only when asked to and only once the owner is gone.
//!
//! **The file.** `.agent-ownership.pid.lock`, one `key: value` per line:
//!
//! | Key | Value |
//! | --- | --- |
//! | `session` | the agent session's identifier |
//! | `tool` | the agent's name |
//! | `pid` | the process that owns the worktree |
//! | `started` | when it took it, ISO 8601 |
//!
//! Every key is optional, the order is free, and keys not listed here are ignored. A value is
//! the rest of its line, colons included; when a key repeats, the first one counts.
//!
//! **What it means.** No file: unlocked. A `pid` that is no longer a process: stale. Anything
//! else is held, a file with no usable `pid` included: with nothing to check, the safe answer is
//! that somebody is there.

use crate::time;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = ".agent-ownership.pid.lock";

/// What a lock file says about its owner.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ownership {
    pub session: Option<String>,
    pub tool: Option<String>,
    pub pid: Option<i32>,
    /// Seconds since 1970.
    pub started: Option<i64>,
}

impl Ownership {
    fn from_text(text: &str) -> Ownership {
        let value = |wanted: &str| {
            text.lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(key, _)| key.trim() == wanted)
                .map(|(_, value)| value.trim())
                .filter(|value| !value.is_empty())
        };
        Ownership {
            session: value("session").map(String::from),
            tool: value("tool").map(String::from),
            // Zero and negative numbers name process groups, never one process.
            pid: value("pid").and_then(|digits| digits.parse().ok()).filter(|pid| *pid > 0),
            started: value("started").and_then(time::parse_iso).map(|seconds| seconds as i64),
        }
    }

    pub fn display_tool(&self) -> &str {
        self.tool.as_deref().unwrap_or("an unnamed agent")
    }
}

/// What a worktree's lock file amounts to right now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum LockState {
    #[default]
    Unlocked,
    /// The owner is running, or nothing says it is not.
    Held(Ownership),
    /// The owner's process has exited and left the file behind.
    Stale(Ownership),
}

impl LockState {
    pub fn is_held(&self) -> bool {
        matches!(self, LockState::Held(_))
    }
}

fn file_in(worktree: &str) -> PathBuf {
    Path::new(worktree).join(FILE_NAME)
}

/// Whether no process has this id. Only the system's "no such process" says so: a process of
/// another user's refuses the question, and is there.
fn has_exited(pid: i32) -> bool {
    // SAFETY: signal 0 is never delivered; the call only checks that the process exists.
    let answer = unsafe { libc::kill(pid, 0) };
    answer == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

/// The worktree's lock as it is on disk now.
pub fn read(worktree: &str) -> LockState {
    let owner = match std::fs::read(file_in(worktree)) {
        Ok(bytes) => Ownership::from_text(&String::from_utf8_lossy(&bytes)),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => return LockState::Unlocked,
        // There, and unreadable: somebody's, whoever it is.
        Err(_) => Ownership::default(),
    };
    if owner.pid.is_some_and(has_exited) {
        LockState::Stale(owner)
    } else {
        LockState::Held(owner)
    }
}

/// Removes the lock file an exited owner left. The file is read again first, so a lock taken
/// since the last scan is kept and reported. With no file there is nothing to do.
pub fn clear_stale(worktree: &str) -> Result<(), String> {
    match read(worktree) {
        LockState::Unlocked => Ok(()),
        LockState::Held(owner) => Err(format!("The worktree is still locked by {}.", owner.display_tool())),
        LockState::Stale(_) => match std::fs::remove_file(file_in(worktree)) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(format!("Could not remove {FILE_NAME}: {error}")),
            _ => Ok(()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty folder standing in for a worktree, removed when the test ends.
    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Folder {
            let path = std::env::temp_dir().join(format!("baboon-lock-file-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&path).unwrap();
            Folder(path)
        }

        fn path(&self) -> &str {
            self.0.to_str().unwrap()
        }

        fn holding(text: impl AsRef<[u8]>) -> Folder {
            let folder = Folder::new();
            std::fs::write(folder.0.join(FILE_NAME), text).unwrap();
            folder
        }

        fn has_file(&self) -> bool {
            self.0.join(FILE_NAME).exists()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The id of a process that has run and been waited for.
    fn exited() -> u32 {
        let mut child = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        child.wait().unwrap();
        child.id()
    }

    #[test]
    fn every_known_key_is_read_and_the_rest_ignored() {
        let owner = Ownership::from_text(
            "started: 1970-01-02T00:00:00Z\nhost: elsewhere\n  tool :  My Agent: nightly \nnot a pair\nsession: a:b\npid: 77\npid: 78\n",
        );
        let expected =
            Ownership { session: Some("a:b".into()), tool: Some("My Agent: nightly".into()), pid: Some(77), started: Some(86_400) };
        assert_eq!(owner, expected);
    }

    #[test]
    fn a_value_that_makes_no_sense_is_as_good_as_absent() {
        for text in ["", "session:\ntool:   \npid: soon\nstarted: yesterday", "pid: 0", "pid: -1", "pid: 99999999999999"] {
            assert_eq!(Ownership::from_text(text), Ownership::default(), "{text:?}");
        }
        assert_eq!(Ownership::default().display_tool(), "an unnamed agent");
    }

    #[test]
    fn no_file_or_no_folder_is_unlocked() {
        let folder = Folder::new();
        assert_eq!(read(folder.path()), LockState::Unlocked);
        assert_eq!(read(&format!("{}/gone", folder.path())), LockState::Unlocked);
        assert_eq!(clear_stale(folder.path()), Ok(()));
    }

    #[test]
    fn a_running_owner_keeps_its_lock() {
        let folder = Folder::holding(format!("tool: droid\npid: {}", std::process::id()));
        assert!(read(folder.path()).is_held());
        assert_eq!(clear_stale(folder.path()), Err("The worktree is still locked by droid.".into()));
        assert!(folder.has_file());
    }

    #[test]
    fn a_process_that_may_not_be_signalled_is_running() {
        // launchd: always there, and never this user's.
        assert!(!has_exited(1));
        assert!(read(Folder::holding("pid: 1").path()).is_held());
    }

    #[test]
    fn an_owner_that_exited_leaves_a_lock_that_can_be_cleared() {
        let folder = Folder::holding(format!("pid: {}\ntool: crush\n", exited()));
        assert!(matches!(read(folder.path()), LockState::Stale(owner) if owner.display_tool() == "crush"));
        assert_eq!(clear_stale(folder.path()), Ok(()));
        assert!(!folder.has_file());
        assert_eq!(read(folder.path()), LockState::Unlocked);
    }

    #[test]
    fn a_lock_that_cannot_be_checked_is_held() {
        for contents in [&b""[..], b"tool: claude-code\n", b"\xff\xfe\x00"] {
            let folder = Folder::holding(contents);
            assert!(read(folder.path()).is_held(), "{contents:?}");
            assert!(clear_stale(folder.path()).is_err() && folder.has_file());
        }
    }
}

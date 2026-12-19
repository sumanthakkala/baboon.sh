//! The state file: `state.json` in the data folder.
//!
//! A file that is not there is a fresh start. A file that is there and cannot be read is an
//! error, never a fresh start: saving after that would turn a damaged file into a lost one.
//! A save writes the whole file beside the old one and renames it into place, so a reader (or
//! a crash) sees the old state or the new, never half of one.

use crate::models::PersistedState;
use std::path::{Path, PathBuf};

pub fn state_path(dir: &Path) -> PathBuf {
    dir.join("state.json")
}

pub fn load(dir: &Path) -> Result<PersistedState, String> {
    let path = state_path(dir);
    let data = match std::fs::read(&path) {
        Ok(data) => data,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(PersistedState::default()),
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
    };
    serde_json::from_slice(&data)
        .map_err(|error| format!("{} is not a state file this build can read ({error}); it was left as it is.", path.display()))
}

pub fn save(dir: &Path, state: &PersistedState) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let path = state_path(dir);
    let temporary = dir.join(format!(".state.json.{}.tmp", std::process::id()));
    let data = crate::json::to_vec_pretty(state).map_err(|e| e.to_string())?;
    std::fs::write(&temporary, data).map_err(|e| format!("cannot write {}: {e}", temporary.display()))?;
    std::fs::rename(&temporary, &path).map_err(|e| {
        let _ = std::fs::remove_file(&temporary);
        format!("cannot replace {}: {e}", path.display())
    })
}

// MARK: A restore waiting for the next launch

pub const PENDING_RESTORE_NAME: &str = "Pending Restore";
pub const BEFORE_RESTORE_PREFIX: &str = "Before Restore";
/// The socket lives in the data folder and belongs to the running process, never to a restore.
const SOCKET_NAME: &str = "baboon.sock";

/// Puts a restored data folder in place. A restore cannot write `state.json` under a running
/// app — the app saves over it as it quits — so it leaves what it restored in `Pending
/// Restore`, and the next launch moves the old files aside and the restored ones in, before
/// anything is read. Returns the folder the old files went to, when there was a restore.
pub fn apply_pending_restore(dir: &Path) -> Option<PathBuf> {
    let pending = dir.join(PENDING_RESTORE_NAME);
    if !pending.join("state.json").exists() {
        return None;
    }
    let incoming = names_in(&pending)?;
    let aside = dir.join(format!("{BEFORE_RESTORE_PREFIX} {}", crate::time::now().replace(':', "-")));
    let _ = std::fs::create_dir_all(&aside);
    for item in names_in(dir).unwrap_or_default() {
        if item != PENDING_RESTORE_NAME && item != SOCKET_NAME && !item.starts_with(BEFORE_RESTORE_PREFIX) {
            let _ = std::fs::rename(dir.join(&item), aside.join(&item));
        }
    }
    for item in incoming {
        let _ = std::fs::rename(pending.join(&item), dir.join(&item));
    }
    let _ = std::fs::remove_dir_all(&pending);
    Some(aside)
}

fn names_in(dir: &Path) -> Option<Vec<String>> {
    Some(std::fs::read_dir(dir).ok()?.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect())
}

/// One-time move of data from a folder the app used under an earlier name. Only when the new
/// folder has no state yet; never over a file already there; the old folder goes when empty.
pub fn migrate_legacy_data(dir: &Path, base: &Path, legacy_names: &[&str]) {
    if state_path(dir).exists() {
        return;
    }
    for legacy in legacy_names {
        let old = base.join(legacy);
        let Some(items) = names_in(&old) else { continue };
        let _ = std::fs::create_dir_all(dir);
        for item in items {
            if !dir.join(&item).exists() {
                let _ = std::fs::rename(old.join(&item), dir.join(&item));
            }
        }
        if names_in(&old).is_some_and(|left| left.is_empty()) {
            let _ = std::fs::remove_dir(&old);
        }
        break;
    }
}

// MARK: Writing in order, off the caller's thread

enum Job {
    Save(Box<PersistedState>),
    Flush(Option<Box<PersistedState>>, std::sync::mpsc::Sender<Result<(), String>>),
}

/// Saves on one background thread, in the order they were asked for.
///
/// Independent saves on their own threads can finish out of order and put an older selection
/// back over a newer one. Here a save is a value snapshot handed to one serial writer; saves
/// that pile up behind a slow write collapse to the newest, and the flush at quit runs behind
/// whatever is still pending.
pub struct Writer {
    jobs: std::sync::mpsc::Sender<Job>,
    written: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl Writer {
    pub fn new(dir: &Path) -> Writer {
        let (jobs, queue) = std::sync::mpsc::channel::<Job>();
        let written = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (dir, count) = (dir.to_path_buf(), written.clone());
        let write = move |state: &PersistedState| {
            let result = save(&dir, state);
            if let Err(error) = &result {
                eprintln!("Baboon.sh: failed to save state: {error}");
            }
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            result
        };
        let spawned = std::thread::Builder::new().name("persistence".into()).spawn(move || {
            let mut next = queue.recv().ok();
            while let Some(job) = next.take() {
                match job {
                    Job::Save(mut state) => {
                        // Newer snapshots already waiting supersede this one.
                        loop {
                            match queue.try_recv() {
                                Ok(Job::Save(newer)) => state = newer,
                                Ok(other) => {
                                    next = Some(other);
                                    break;
                                }
                                Err(_) => break,
                            }
                        }
                        let _ = write(&state);
                    }
                    Job::Flush(state, done) => {
                        let _ = done.send(state.map(|state| write(&state)).unwrap_or(Ok(())));
                    }
                }
                if next.is_none() {
                    next = queue.recv().ok();
                }
            }
        });
        if let Err(error) = spawned {
            eprintln!("Baboon.sh: the persistence thread could not start: {error}");
        }
        Writer { jobs, written }
    }

    /// Queues a snapshot and returns at once.
    pub fn save(&self, state: &PersistedState) {
        let _ = self.jobs.send(Job::Save(Box::new(state.clone())));
    }

    /// Waits for everything queued, then writes `state` (when given) and returns its result.
    pub fn flush(&self, state: Option<&PersistedState>) -> Result<(), String> {
        let (done, wait) = std::sync::mpsc::channel();
        self.jobs
            .send(Job::Flush(state.map(|state| Box::new(state.clone())), done))
            .map_err(|_| "the persistence thread is gone".to_string())?;
        wait.recv().map_err(|_| "the persistence thread is gone".to_string())?
    }

    /// How many times the file has been written: fewer than the saves asked for when they
    /// arrived faster than the disk took them.
    pub fn writes(&self) -> usize {
        self.written.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Project;

    #[test]
    fn a_restore_waiting_goes_into_place_and_the_old_files_are_kept_aside() {
        let dir = scratch("restore");
        assert_eq!(apply_pending_restore(&dir), None, "nothing is waiting");
        std::fs::write(state_path(&dir), "old state").unwrap();
        std::fs::write(dir.join("stash.log"), "old stash").unwrap();
        std::fs::write(dir.join("baboon.sock"), "").unwrap();
        std::fs::create_dir_all(dir.join("Before Restore earlier")).unwrap();
        let pending = dir.join(PENDING_RESTORE_NAME);
        std::fs::create_dir_all(pending.join("attachments")).unwrap();
        std::fs::write(pending.join("attachments/a.png"), "png").unwrap();
        // Without a state file the folder is not a restore, and nothing is touched.
        assert_eq!(apply_pending_restore(&dir), None);
        assert_eq!(std::fs::read_to_string(state_path(&dir)).unwrap(), "old state");

        std::fs::write(pending.join("state.json"), "restored state").unwrap();
        let aside = apply_pending_restore(&dir).expect("the old files went somewhere");
        assert!(aside.file_name().unwrap().to_string_lossy().starts_with("Before Restore 2") && !aside.to_string_lossy().contains(':'));
        assert_eq!(std::fs::read_to_string(state_path(&dir)).unwrap(), "restored state");
        assert_eq!(std::fs::read_to_string(dir.join("attachments/a.png")).unwrap(), "png");
        assert_eq!(std::fs::read_to_string(aside.join("state.json")).unwrap(), "old state");
        assert_eq!(std::fs::read_to_string(aside.join("stash.log")).unwrap(), "old stash");
        assert!(dir.join("baboon.sock").exists(), "the running app's socket stays where it is");
        assert!(dir.join("Before Restore earlier").is_dir() && !pending.exists(), "an earlier set-aside is not nested into the new one");
        assert_eq!(apply_pending_restore(&dir), None, "and it happens once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn data_under_an_earlier_name_moves_once_and_never_over_what_is_there() {
        let base = scratch("legacy");
        let (old, dir) = (base.join("Earlier Name"), base.join("Baboon.sh"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("state.json"), "theirs").unwrap();
        std::fs::write(old.join("notes"), "old notes").unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("notes"), "new notes").unwrap();
        migrate_legacy_data(&dir, &base, &["Never There", "Earlier Name"]);
        assert_eq!(std::fs::read_to_string(dir.join("state.json")).unwrap(), "theirs");
        assert_eq!(std::fs::read_to_string(dir.join("notes")).unwrap(), "new notes", "a file already there is kept");
        assert!(old.join("notes").exists(), "and the old folder stays while it still holds something");
        std::fs::write(old.join("state.json"), "again").unwrap();
        migrate_legacy_data(&dir, &base, &["Earlier Name"]);
        assert_eq!(std::fs::read_to_string(dir.join("state.json")).unwrap(), "theirs", "a folder that has state is never migrated into");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn saves_are_written_in_order_and_a_flush_waits_for_them() {
        let dir = scratch("writer");
        let writer = Writer::new(&dir);
        let mut state = PersistedState::default();
        for index in 0..200 {
            state.projects = vec![Project::new(&format!("Project {index}"), "/p")];
            writer.save(&state);
        }
        writer.flush(None).unwrap();
        assert_eq!(load(&dir).unwrap().projects[0].name, "Project 199", "the newest snapshot is what is on disk");
        assert!((1..=200).contains(&writer.writes()));
        state.projects = vec![Project::new("Last", "/p")];
        writer.save(&PersistedState::default());
        writer.flush(Some(&state)).unwrap();
        assert_eq!(load(&dir).unwrap().projects[0].name, "Last", "the flush's own state lands after everything queued");
        assert!(Writer::new(Path::new("/dev/null/nowhere")).flush(Some(&state)).is_err(), "a write that fails says so");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("baboon-persist-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_missing_file_is_a_fresh_start_and_a_save_round_trips() {
        let dir = scratch("fresh");
        assert_eq!(load(&dir).unwrap(), PersistedState::default());
        let mut state = PersistedState::default();
        state.projects.push(Project::new("Demo", "/p"));
        state.selected_project_id = Some(state.projects[0].id);
        save(&dir, &state).unwrap();
        assert_eq!(load(&dir).unwrap(), state);
        assert!(std::fs::read_dir(&dir).unwrap().flatten().all(|e| e.file_name() == "state.json"), "no temporary file is left");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_file_is_an_error_and_is_left_alone() {
        let dir = scratch("damaged");
        std::fs::write(state_path(&dir), b"{ not json").unwrap();
        assert!(load(&dir).is_err());
        assert_eq!(std::fs::read(state_path(&dir)).unwrap(), b"{ not json");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

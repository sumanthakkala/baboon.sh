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
    let data = serde_json::to_vec_pretty(state).map_err(|e| e.to_string())?;
    std::fs::write(&temporary, data).map_err(|e| format!("cannot write {}: {e}", temporary.display()))?;
    std::fs::rename(&temporary, &path).map_err(|e| {
        let _ = std::fs::remove_file(&temporary);
        format!("cannot replace {}: {e}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Project;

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

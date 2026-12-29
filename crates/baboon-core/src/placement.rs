//! Where on the disk this copy of the app runs from, and moving it to the Applications folder.
//!
//! A copy opened from the disk image it was downloaded in, or from the Downloads folder, works
//! only half: macOS runs it from a read-only place under another path, so it cannot update
//! itself, and the login item and the `baboon` command agents are given point at a folder that
//! is gone after the next restart.

use crate::update;
use std::path::{Path, PathBuf};

/// Whether `bundle` is somewhere an app does not stay: a disk image, the read-only place macOS
/// runs a quarantined app from ("translocation"), or the Downloads folder.
pub fn unsettled(bundle: &Path, home: &Path) -> bool {
    bundle.to_string_lossy().contains("/AppTranslocation/")
        || bundle.starts_with(home.join("Downloads"))
        || (bundle.starts_with("/Volumes") && on_read_only_volume(bundle))
}

fn on_read_only_volume(path: &Path) -> bool {
    let Ok(path) = std::ffi::CString::new(path.to_string_lossy().as_bytes()) else { return false };
    // SAFETY: the path is a NUL-terminated string and the structure is this call's to fill.
    unsafe {
        let mut info: libc::statfs = std::mem::zeroed();
        libc::statfs(path.as_ptr(), &mut info) == 0 && read_only(&info)
    }
}

#[cfg(target_os = "macos")]
fn read_only(info: &libc::statfs) -> bool {
    info.f_flags & libc::MNT_RDONLY as u32 != 0
}

#[cfg(target_os = "linux")]
fn read_only(info: &libc::statfs) -> bool {
    // `statfs` leaves the flags out of what the crate names; its mount is not asked about here.
    let _ = info;
    false
}

/// Copies `bundle` into the first of `folders` this user can write to (one that is missing is
/// made) and returns where it is now. The copy it was made from is left alone. An older copy
/// already there goes to `dispose_old`; one that is as new or newer is kept, and is the answer;
/// another app of the same name is never replaced.
pub fn move_in(bundle: &Path, folders: &[PathBuf], dispose_old: impl FnOnce(&Path)) -> Result<PathBuf, String> {
    let folder = folders
        .iter()
        .find(|folder| (folder.is_dir() || std::fs::create_dir_all(folder).is_ok()) && update::is_writable(folder))
        .ok_or("There is no Applications folder this account can write to.")?;
    let target = folder.join(bundle.file_name().ok_or("This copy is not an app bundle.")?);
    if target.exists() {
        let (ours, theirs) = (update::info_dictionary(bundle), update::info_dictionary(&target));
        if ours["CFBundleIdentifier"] != theirs["CFBundleIdentifier"] {
            return Err(format!("{} is another app. Move it away first.", target.display()));
        }
        let version = |info: &serde_json::Value| info["CFBundleShortVersionString"].as_str().unwrap_or("0").to_string();
        if !update::is_newer(&version(&ours), &version(&theirs)) {
            return Ok(target);
        }
    }
    update::put_in_place(bundle, &target, dispose_old)?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    fn bundle(at: &Path, identifier: &str, version: &str) {
        std::fs::create_dir_all(at.join("Contents")).unwrap();
        let plist = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{identifier}</string><key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>"
        );
        std::fs::write(at.join("Contents/Info.plist"), plist).unwrap();
    }

    #[test]
    fn a_copy_that_will_not_stay_is_told_from_one_that_will() {
        let home = Path::new("/Users/sam");
        assert!(unsettled(Path::new("/private/var/folders/x/T/AppTranslocation/1-2/d/App.app"), home));
        assert!(unsettled(Path::new("/Users/sam/Downloads/App.app"), home));
        assert!(!unsettled(Path::new("/Applications/App.app"), home));
        assert!(!unsettled(Path::new("/Users/sam/Applications/App.app"), home));
        // An external disk people keep apps on can be written to; nothing is mounted at this one.
        assert!(!unsettled(Path::new("/Volumes/No Such Disk/App.app"), home));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn moving_in_replaces_an_older_copy_and_keeps_a_newer_one_or_another_app() {
        let root = std::env::temp_dir().join(format!("baboon-move-in-{}", uuid::Uuid::new_v4()));
        let (image, apps) = (root.join("image/App.app"), root.join("Applications"));
        bundle(&image, "a.b", "1.1.0");
        // The first folder cannot be made; the second is.
        let folders = [PathBuf::from("/System/No Such Folder"), apps.clone()];
        let target = move_in(&image, &folders, |_| panic!("nothing was there")).unwrap();
        assert_eq!((target.clone(), image.exists()), (apps.join("App.app"), true));
        let version = || update::info_dictionary(&target)["CFBundleShortVersionString"].clone();
        assert_eq!(version(), "1.1.0");
        assert_eq!(std::fs::read_dir(&apps).unwrap().count(), 1, "nothing is left beside it");

        bundle(&target, "a.b", "1.0.0");
        let mut old = None;
        move_in(&image, &folders, |path| old = Some(path.to_path_buf())).unwrap();
        assert_eq!((version(), old), ("1.1.0".into(), Some(apps.join("App 1.0.0.app"))));

        bundle(&target, "a.b", "1.2.0");
        assert_eq!(move_in(&image, &folders, |_| panic!("a newer copy stays")), Ok(target.clone()));
        assert_eq!(version(), "1.2.0");

        bundle(&target, "c.d", "0.1.0");
        assert!(move_in(&image, &folders, |_| panic!("another app stays")).unwrap_err().contains("is another app"));
        let _ = std::fs::remove_dir_all(&root);
    }
}

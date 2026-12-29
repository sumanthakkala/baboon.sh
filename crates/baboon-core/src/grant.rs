//! The Accessibility grant macOS keeps for this app, when it is an older build's.
//!
//! macOS holds the grant to the signature it was given to. Another build under the same name
//! (one signed ad-hoc, or with another certificate) is not trusted, while System Settings goes
//! on showing the switch as on. Only forgetting the old grant lets the new build ask for its own.

use crate::update;
use std::path::Path;

/// Has macOS forget the Accessibility grant kept for `identifier`. True when it did.
pub fn forget(identifier: &str) -> bool {
    crate::shell::run("/usr/bin/tccutil", &["reset", "Accessibility", identifier], None, std::time::Duration::from_secs(20))
        .is_ok_and(|result| result.ok())
}

/// The identifier in a bundle's own Info.plist: a test copy's is not the installed app's.
pub fn identifier(bundle: &Path) -> Option<String> {
    update::info_dictionary(bundle)["CFBundleIdentifier"].as_str().map(str::to_string)
}

/// Clears a grant left by an older build, however this one was installed. It is done once for
/// each signature, which `seen` remembers, so a switch turned off on purpose stays the user's;
/// and never while the grant works. True when it was cleared.
pub fn clear_stale(bundle: &Path, seen: &Path, trusted: bool, forget: impl FnOnce(&str) -> bool) -> bool {
    let Some(signature) = update::designated_requirement(bundle) else { return false };
    if std::fs::read_to_string(seen).is_ok_and(|last| last.trim() == signature) {
        return false;
    }
    let cleared = !trusted && identifier(bundle).is_some_and(|identifier| forget(&identifier));
    // One that could not be cleared is tried again at the next launch.
    if trusted || cleared {
        let _ = std::fs::write(seen, format!("{signature}\n"));
    }
    cleared
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    /// A bundle signed ad-hoc: its signature is of what is in it, as a build's is.
    fn build(bundle: &Path, contents: &str) {
        let _ = std::fs::remove_dir_all(bundle);
        std::fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
        std::fs::write(bundle.join("Contents/MacOS/app"), format!("#!/bin/sh\n# {contents}\n")).unwrap();
        let plist = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>test.acme.app</string><key>CFBundleExecutable</key><string>app</string></dict></plist>";
        std::fs::write(bundle.join("Contents/Info.plist"), plist).unwrap();
        let signed = std::process::Command::new("/usr/bin/codesign").args(["--force", "--sign", "-"]).arg(bundle).output().unwrap();
        assert!(signed.status.success(), "{}", String::from_utf8_lossy(&signed.stderr));
    }

    #[test]
    fn an_older_builds_grant_is_cleared_once_and_a_working_one_never() {
        let folder = std::env::temp_dir().join(format!("baboon-grant-{}", uuid::Uuid::new_v4()));
        let (bundle, seen) = (folder.join("Acme.app"), folder.join("seen.txt"));
        build(&bundle, "first");
        // Not trusted, and never seen: what macOS holds is for some other build.
        let mut asked = Vec::new();
        assert!(clear_stale(&bundle, &seen, false, |id| {
            asked.push(id.to_string());
            true
        }));
        assert_eq!(asked, ["test.acme.app"], "the bundle's own identifier");
        // Turned off, or not yet turned on: not this build's doing, so it is left alone.
        assert!(!clear_stale(&bundle, &seen, false, |_| unreachable!("cleared twice")));
        // Another build whose grant works.
        build(&bundle, "second");
        assert!(!clear_stale(&bundle, &seen, true, |_| unreachable!("a working grant")));
        assert!(!clear_stale(&bundle, &seen, false, |_| unreachable!("a build already seen")));
        // One that could not be cleared is tried again.
        build(&bundle, "third");
        assert!(!clear_stale(&bundle, &seen, false, |_| false));
        assert!(clear_stale(&bundle, &seen, false, |_| true));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}

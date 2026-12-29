//! What came back from the system's file chooser. A chooser that could not open is said: a
//! button that does nothing leaves nobody the wiser.

use std::path::PathBuf;

use gpui::{AsyncApp, WeakEntity};

use crate::shell::Shell;

/// The files or folders chosen; none when the chooser was closed, or could not open.
pub fn paths<Gone, Failed: std::fmt::Display>(
    answer: Result<Result<Option<Vec<PathBuf>>, Failed>, Gone>,
    shell: &WeakEntity<Shell>,
    cx: &mut AsyncApp,
) -> Option<Vec<PathBuf>> {
    match answer.ok()? {
        Ok(chosen) => chosen,
        Err(error) => {
            let _ = shell.update(cx, |shell, cx| shell.say(refused(&error.to_string()), cx));
            None
        }
    }
}

/// Why no chooser opened, and what to do about it.
fn refused(error: &str) -> String {
    if cfg!(target_os = "macos") {
        return format!("The file chooser did not open: {error}");
    }
    format!("The file chooser did not open. It comes from the desktop's portal: install xdg-desktop-portal-gtk, then log out and in again. ({error})")
}

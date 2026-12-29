//! The app's key bindings, written once in a Mac's keys and bound in the system's own
//! (`baboon_core::say`).

use gpui::{Action, KeyBinding};

/// `keys` doing `action` in `context`; none for keys this system leaves out.
pub fn on<A: Action>(keys: &str, action: A, context: Option<&str>) -> Option<KeyBinding> {
    let window_wide = matches!(context, None | Some("Shell"));
    let keys: String = match keys {
        // The conversation's blocks, not a document's two ends.
        "cmd-up" | "cmd-down" if window_wide && !cfg!(target_os = "macos") => keys.replace("cmd-", "ctrl-shift-"),
        // Where a terminal's own copy is Ctrl+Shift+C, and an editor's Replace is Ctrl+H.
        "alt-cmd-f" if !window_wide && !cfg!(target_os = "macos") => "ctrl-h".into(),
        _ => baboon_core::say::binding(keys)?,
    };
    // Bound once, when the app starts: as long-lived as the text it is written from.
    let keys: &'static str = keys.leak();
    let context = if window_wide && belongs_to_terminals(keys) {
        Some(context.map_or("!Terminal".to_string(), |context| format!("{context} && !Terminal")))
    } else {
        context.map(str::to_string)
    };
    Some(KeyBinding::new(keys, action, context.as_deref()))
}

/// Whether the key that is Command on a Mac, and Control elsewhere, is held.
pub fn command(modifiers: &gpui::Modifiers) -> bool {
    if cfg!(target_os = "macos") {
        modifiers.platform
    } else {
        modifiers.control
    }
}

/// Control with a letter, or one of the marks with a control code, is what a program in a
/// terminal is sent; and Ctrl+Shift+C copies there. A Mac's Command never is.
fn belongs_to_terminals(keys: &str) -> bool {
    if cfg!(target_os = "macos") {
        return false;
    }
    if keys == "ctrl-shift-c" {
        return true;
    }
    let Some(key) = keys.strip_prefix("ctrl-") else { return false };
    let mut characters = key.chars();
    matches!((characters.next(), characters.next()), (Some('a'..='z' | '/' | '\\' | '[' | ']'), None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_keeps_control_and_a_letter() {
        let linux = !cfg!(target_os = "macos");
        for (keys, terminals) in
            [("ctrl-w", true), ("ctrl-\\", true), ("ctrl-shift-c", true), ("ctrl-1", false), ("ctrl-shift-w", false), ("f3", false)]
        {
            assert_eq!(belongs_to_terminals(keys), terminals && linux, "{keys}");
        }
    }
}

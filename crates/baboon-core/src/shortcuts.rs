//! Every key the app answers to, in one place: Settings → Keyboard Shortcuts (⌘/) and the palette's
//! "Keyboard shortcuts". Kept by hand beside the key bindings: change one, change the other.

pub struct Shortcut {
    pub keys: &'static str,
    pub title: &'static str,
    pub detail: Option<&'static str>,
}

pub struct Group {
    pub title: &'static str,
    pub shortcuts: &'static [Shortcut],
}

pub const GROUPS: &[Group] = &[
    Group {
        title: "Anywhere",
        shortcuts: &[
            Shortcut { keys: "⌘P", title: "Jump to anything", detail: Some("Views, pods, tabs and actions from one field; ↑↓ move, ↩ runs or steps in, ⎋ steps back or closes") },
            Shortcut { keys: "⌘/", title: "Keyboard shortcuts", detail: Some("This list") },
            Shortcut { keys: "⌘,", title: "Settings", detail: None },
            Shortcut { keys: "⌘F", title: "Filter", detail: Some("The toolbar's filter, in the Pods and Repositories views") },
            Shortcut { keys: "⌘R", title: "Refresh", detail: Some("Rescans every project: repositories, pods, worktrees, windows") },
            #[cfg(target_os = "macos")]
            Shortcut { keys: "⌘Q", title: "Quit Baboon.sh", detail: Some("The menu bar item stays; ⌥⌘Q quits completely. Terminals hosted in the app end with it") },
            #[cfg(not(target_os = "macos"))]
            Shortcut { keys: "⌘Q", title: "Quit Baboon.sh", detail: Some("Terminals hosted in the app end with it, so it asks first while one is running") },
        ],
    },
    Group {
        title: "Views",
        shortcuts: &[
            Shortcut { keys: "⌘1", title: "Pods", detail: None },
            Shortcut { keys: "⌘2", title: "Repositories", detail: None },
            Shortcut { keys: "⌘3", title: "Git Ops", detail: None },
            Shortcut { keys: "⌘4", title: "Silicon Burn", detail: None },
            Shortcut { keys: "⌘5", title: "Pulse Deck", detail: Some("When enabled in Settings → Pulse Deck") },
            Shortcut { keys: "⌘6", title: "Grotto", detail: Some("When enabled in Settings → Grotto") },
            #[cfg(target_os = "macos")]
            Shortcut { keys: "⌘7", title: "Docked Apps", detail: Some("Your own apps' windows, docked; once an app is chosen in Settings → Docked Apps") },
            #[cfg(target_os = "macos")]
            Shortcut { keys: "⌥⌘K", title: "Keep Awake", detail: Some("Fill or empty the coffee cup") },
        ],
    },
    Group {
        title: "Creating",
        shortcuts: &[
            Shortcut { keys: "⌘N", title: "New Pod…", detail: Some("Worktrees for a task or a ticket, one per repository") },
            Shortcut { keys: "⌥⌘N", title: "New Repository…", detail: Some("In the project's folder, and on GitHub if wanted") },
            Shortcut { keys: "⇧⌘N", title: "New Project…", detail: Some("A folder of repositories") },
        ],
    },
    Group {
        title: "Tabs",
        shortcuts: &[
            Shortcut { keys: "⇧⌘]", title: "Next tab", detail: None },
            Shortcut { keys: "⇧⌘[", title: "Previous tab", detail: None },
            Shortcut { keys: "⇧⌘W", title: "Close tab", detail: Some("The pod stays; a middle click — the wheel — on a tab closes it too") },
        ],
    },
    Group {
        title: "Panes",
        shortcuts: &[
            Shortcut { keys: "⌘W", title: "Close editor tab", detail: Some("The focused pane's tab showing; a terminal in it keeps running and is in the sidebar. The ×, or the wheel on a tab, does the same") },
            Shortcut { keys: "⌥⌘→ ⌥⌘←", title: "Next and previous editor tab", detail: Some("In the focused pane. A file opened with one click is a preview (italic) until it is double-clicked or edited") },
            Shortcut { keys: "⌘\\", title: "Split pane right", detail: Some("A pod's detail area divided beside itself: a terminal on one side, a file on the other, each staying put. The split button at the end of every tab strip does the same") },
            Shortcut { keys: "⌥⌘\\", title: "Split pane down", detail: None },
            Shortcut { keys: "⌥ click", title: "Open to the side", detail: Some("Any row in the sidebar, or Open File on a diff: the page opens beside the focused pane (right-click for the same as a menu item)") },
            Shortcut { keys: "⌥⌘] ⌥⌘[", title: "Next and previous pane", detail: Some("A click anywhere in a pane focuses it too; the focused pane is where the sidebar's clicks open") },
            Shortcut { keys: "⌃⌘W", title: "Close pane", detail: Some("Also the … at the end of its tab strip, or closing its last tab. The last one stays; a terminal in a closed pane keeps running and is in the sidebar") },
            Shortcut { keys: "drag", title: "Move or open by dragging", detail: Some("Drag a tab or any sidebar row: onto a tab strip it lands where you let go, onto a pane's middle it becomes one of its tabs, onto an edge the pane splits and lights the half it would take") },
        ],
    },
    Group {
        title: "Zoom",
        shortcuts: &[
            Shortcut { keys: "⌘+", title: "Zoom in", detail: None },
            Shortcut { keys: "⌘−", title: "Zoom out", detail: None },
            Shortcut { keys: "⌘0", title: "Actual size", detail: Some("The toolbar's percentage pill lists every size") },
        ],
    },
    Group {
        title: "Theme",
        shortcuts: &[
            Shortcut { keys: "⌥⌘T", title: "Next favourite theme", detail: Some("Cycles the favourites starred in Settings → Appearance; the toolbar's theme dot does the same, and right-clicking it picks one") },
        ],
    },
    Group {
        title: "Conversation",
        shortcuts: &[
            Shortcut { keys: "↩", title: "Send", detail: Some("Typed into the hosted terminal the agent runs in; ⌘↩ sends too") },
            Shortcut { keys: "⇧↩", title: "New line", detail: None },
            Shortcut { keys: "⌘↑ ⌘↓", title: "Previous and next block", detail: Some("Each prompt and what it set going is one block; the selected one is lit, and ⌘↓ past the last lets go and follows the log again") },
            Shortcut { keys: "⇧⌘C", title: "Copy the selected block", detail: Some("As Markdown: the prompt, each step in one line, the reply") },
            Shortcut { keys: "⌥⌘F", title: "Find in the conversation", detail: Some("Blocks without the words fold to their prompt line; ⎋ closes the bar") },
        ],
    },
    #[cfg(target_os = "macos")]
    Group {
        title: "Terminal (hosted)",
        shortcuts: &[
            Shortcut { keys: "⌘C", title: "Copy the selection", detail: None },
            Shortcut { keys: "⌘V", title: "Paste", detail: Some("A picture on the clipboard is handed to the agent as an image") },
            Shortcut { keys: "⌃C", title: "Interrupt", detail: Some("Stops what runs; an agent's turn ends") },
            Shortcut { keys: "⌘⌫", title: "Kill the line", detail: None },
            Shortcut { keys: "⌘← ⌘→", title: "Start and end of the line", detail: None },
            Shortcut { keys: "⌥← ⌥→", title: "Back and forward a word", detail: None },
            Shortcut { keys: "⌥⌫", title: "Delete a word", detail: None },
        ],
    },
    // A terminal's Ctrl keys are the program's inside it, so the app's take Shift as well.
    #[cfg(not(target_os = "macos"))]
    Group {
        title: "Terminal (hosted)",
        shortcuts: &[
            Shortcut { keys: "Ctrl+Shift+C", title: "Copy the selection", detail: None },
            Shortcut { keys: "Ctrl+Shift+V", title: "Paste", detail: Some("Shift+Insert does too. A picture on the clipboard is handed to the agent as an image") },
            Shortcut { keys: "Ctrl+C", title: "Interrupt", detail: Some("Stops what runs; an agent's turn ends") },
            Shortcut { keys: "Ctrl+Shift+K", title: "Clear the scrollback", detail: None },
            Shortcut { keys: "Alt+← Alt+→", title: "Back and forward a word", detail: None },
            Shortcut { keys: "Alt+Backspace", title: "Delete a word", detail: None },
        ],
    },
    Group {
        title: "Pets",
        shortcuts: &[
            Shortcut { keys: "⇧⌘P", title: "Send everyone backstage / let everyone out", detail: None },
            Shortcut { keys: "⇧⌘M", title: "Mute pets / let pets be heard", detail: None },
        ],
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_group_has_keys_and_no_key_is_listed_twice_in_a_group() {
        let titles: Vec<&str> = GROUPS.iter().map(|group| group.title).collect();
        assert_eq!(
            titles,
            ["Anywhere", "Views", "Creating", "Tabs", "Panes", "Zoom", "Theme", "Conversation", "Terminal (hosted)", "Pets"]
        );
        for group in GROUPS {
            assert!(!group.shortcuts.is_empty(), "{}", group.title);
            let mut seen = std::collections::HashSet::new();
            for shortcut in group.shortcuts {
                assert!(!shortcut.keys.is_empty() && !shortcut.title.is_empty());
                assert!(seen.insert(shortcut.keys), "{} twice in {}", shortcut.keys, group.title);
            }
        }
        assert_eq!(GROUPS.iter().map(|group| group.shortcuts.len()).sum::<usize>(), if cfg!(target_os = "macos") { 46 } else { 43 });
    }
}

//! The settings' panes, each with the labels of what it holds, so a search finds a setting by
//! its name; and the engine's one way to read and write a setting by its key.
//!
//! A new setting goes in a pane's list here too, or search cannot find it.

use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tab {
    General,
    Appearance,
    Shortcuts,
    Notifications,
    Updates,
    Cursor,
    Terminals,
    Commits,
    Reviews,
    Headroom,
    Tickets,
    GitHub,
    Agents,
    Grotto,
    SiliconBurn,
    PulseDeck,
    DockedApps,
    KeepAwake,
    Pets,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    App,
    Work,
    Connections,
    Features,
}

impl Group {
    pub const ALL: [Group; 4] = [Group::App, Group::Work, Group::Connections, Group::Features];

    pub fn title(self) -> &'static str {
        match self {
            Group::App => "Baboon.sh",
            Group::Work => "Working",
            Group::Connections => "Connections",
            Group::Features => "Tabs & Extras",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pane {
    pub tab: Tab,
    pub group: Group,
    pub title: &'static str,
    /// One line under the pane's title: what the pane is for.
    pub summary: &'static str,
    pub settings: &'static [&'static str],
}

pub const PANES: [Pane; 19] = [
    Pane {
        tab: Tab::General,
        group: Group::App,
        title: "General",
        summary: "Where the app lives on your Mac, and its data.",
        settings: &["Show in the menu bar", "Launch at login", "Close the progress sheet by itself", "Reveal data folder", "Data folder"],
    },
    Pane {
        tab: Tab::Appearance,
        group: Group::App,
        title: "Appearance",
        summary: "The app's icon, themes, the favourites the brush cycles through, and zoom.",
        settings: &["App icon", "Dock icon", "Theme", "Favourites", "Next favourite", "Zoom", "Actual size", "Dark", "Light"],
    },
    Pane {
        tab: Tab::Shortcuts,
        group: Group::App,
        title: "Keyboard Shortcuts",
        summary: "Every key the app answers to.",
        settings: &["Shortcuts", "Keys", "Hotkeys"],
    },
    Pane {
        tab: Tab::Notifications,
        group: Group::App,
        title: "Notifications",
        summary: "What tells you an agent finished or stopped.",
        settings: &["Play a sound", "Sound", "Show a notification", "Send a test notification", "Agent finished", "Agent stopped", "Chime"],
    },
    Pane {
        tab: Tab::Updates,
        group: Group::App,
        title: "Updates",
        summary: "New releases of Baboon.sh.",
        settings: &["Check for updates", "Check when the app starts", "Release notes", "Install update", "Version"],
    },
    Pane {
        tab: Tab::Cursor,
        group: Group::Work,
        title: "Opening & Windows",
        summary: "What a click opens, in which apps, and at what size.",
        settings: &[
            "Opening a pod or worktree uses",
            "Terminal app",
            "Cursor application",
            "Open a new terminal in each Cursor window",
            "Cursor windows size",
            "Terminal windows size",
            "Window size",
            "Accessibility",
            "Cursor",
        ],
    },
    Pane {
        tab: Tab::Terminals,
        group: Group::Work,
        title: "Terminals & Agents",
        summary: "The terminals and agent sessions Baboon.sh hosts.",
        settings: &["Clicking a running agent opens", "Scroll back", "Scrollback", "Terminal or conversation"],
    },
    Pane {
        tab: Tab::Commits,
        group: Group::Work,
        title: "Commit Messages",
        summary: "Who writes a commit message for you, and what they are asked.",
        settings: &["Offer to write the message", "Ask", "Prompt", "Instruction", "Restore the default"],
    },
    Pane {
        tab: Tab::Reviews,
        group: Group::Work,
        title: "Pull Request Reviews",
        summary: "Whose review requests notify you, and the skills a review uses.",
        settings: &["Review requests", "Watch", "Teams", "People", "Count them on the Git Ops tab", "Notification", "Skills"],
    },
    Pane {
        tab: Tab::Headroom,
        group: Group::Work,
        title: "Headroom",
        summary: "How much of the Mac new pods and review loops leave alone.",
        settings: &[
            "Keep free on disk",
            "Disk space",
            "Storage",
            "Pause review loops when memory is",
            "Memory pressure",
            "Review loops",
            "New pods",
        ],
    },
    Pane {
        tab: Tab::Tickets,
        group: Group::Connections,
        title: "Linear & Jira",
        summary: "The ticket trackers a new pod can be made from.",
        settings: &["Linear", "Jira", "API key", "API token", "Personal access token", "Site", "Email", "Disconnect"],
    },
    Pane {
        tab: Tab::GitHub,
        group: Group::Connections,
        title: "GitHub",
        summary: "How the app reads pull requests, reviews and releases.",
        settings: &["GitHub token", "gh CLI", "Pull requests", "Access", "Remove token"],
    },
    Pane {
        tab: Tab::Agents,
        group: Group::Connections,
        title: "CLI & MCP",
        summary: "The baboon command and MCP server your agents talk to.",
        settings: &["Expose a local API", "Socket", "Claude Code", "Codex", "Crush", "Shell alias", "MCP", "baboon command"],
    },
    Pane {
        tab: Tab::Grotto,
        group: Group::Features,
        title: "Grotto",
        summary: "Your personal tab: the Stash and your own spaces.",
        settings: &["Show the Grotto tab", "Stash", "Spaces", "Clipboard", "Reveal the stash in Finder", "Personal"],
    },
    Pane {
        tab: Tab::SiliconBurn,
        group: Group::Features,
        title: "Silicon Burn",
        summary: "What the coding agents cost, read from their own logs.",
        settings: &["Providers", "History", "Claude limits", "Anthropic", "Usage", "Cost"],
    },
    Pane {
        tab: Tab::PulseDeck,
        group: Group::Features,
        title: "Pulse Deck",
        summary: "An optional dashboard of your Mac's load, clocks and weather.",
        settings: &[
            "Show the Pulse Deck tab",
            "Clock",
            "Seconds",
            "24-hour clock",
            "Weather",
            "Clocks in the top bar",
            "Refresh readings",
            "Top bar readouts",
            "Processor",
            "Memory",
            "Storage",
            "Temperature",
            "Graphics",
            "CPU",
            "Disk space",
            "Bluetooth batteries",
            "Keyboard",
            "Mouse",
            "AirPods",
            "Automatic cooling",
            "Fans",
            "Fan speed",
            "Full speed at",
            "Thermal",
        ],
    },
    Pane {
        tab: Tab::DockedApps,
        group: Group::Features,
        title: "Docked Apps",
        summary: "Any app on this Mac, docked into a tab of this window.",
        settings: &[
            "Show the Docked Apps tab",
            "Add App",
            "Choose Other",
            "Remove",
            "Apps",
            "Claude",
            "Codex",
            "ChatGPT",
            "Accessibility",
            "Dock",
            "Embed",
            "Window",
            "Application",
        ],
    },
    Pane {
        tab: Tab::KeepAwake,
        group: Group::Features,
        title: "Keep Awake",
        summary: "Keeps the Mac from sleeping while agents work.",
        settings: &[
            "Keep awake",
            "Keep the display awake",
            "Activate when Baboon launches",
            "Only while plugged in",
            "Stop on battery",
            "Default duration",
            "Coffee cup",
        ],
    },
    Pane {
        tab: Tab::Pets,
        group: Group::Features,
        title: "Pets",
        summary: "Small creatures that live in the window.",
        settings: &["Pets live in the window", "Size", "Notice the pointer", "Paw", "Sounds", "Volume", "Adopt"],
    },
];

pub fn pane(tab: Tab) -> &'static Pane {
    PANES.iter().find(|pane| pane.tab == tab).expect("every tab has a pane")
}

/// What a pane offers that only macOS has: neither listed nor found elsewhere.
const MAC_ONLY: [&str; 18] = [
    "Show in the menu bar",
    "Dock icon",
    "Accessibility",
    "Cursor windows size",
    "Terminal windows size",
    "Window size",
    "Automatic cooling",
    "Full speed at",
    "Install update",
    "Temperature",
    "Graphics",
    "Bluetooth batteries",
    "Keyboard",
    "Mouse",
    "AirPods",
    "Fans",
    "Fan speed",
    "Thermal",
];

/// The panes this system has.
pub fn shown() -> impl Iterator<Item = &'static Pane> {
    PANES.iter().filter(|pane| match pane.tab {
        Tab::DockedApps => crate::platform::DRIVES_WINDOWS,
        Tab::KeepAwake => crate::platform::KEEPS_AWAKE,
        _ => true,
    })
}

fn settings_of(pane: &'static Pane) -> impl Iterator<Item = &'static str> {
    pane.settings.iter().copied().filter(|setting| crate::platform::DRIVES_WINDOWS || !MAC_ONLY.contains(setting))
}

/// The panes a search finds, each with the setting that matched (`None` when the pane's own
/// name did). Every word typed must be found, in any order, so "term size" finds the terminal
/// windows' size.
pub fn search(query: &str) -> Vec<(&'static Pane, Option<&'static str>)> {
    let words: Vec<String> = query.to_lowercase().split_whitespace().map(str::to_string).collect();
    if words.is_empty() {
        return shown().map(|pane| (pane, None)).collect();
    }
    let hit = |text: &str| {
        let text = text.to_lowercase();
        words.iter().all(|word| text.contains(word.as_str()))
    };
    shown()
        .filter_map(|pane| {
            if hit(pane.title) || hit(pane.summary) {
                return Some((pane, None));
            }
            if let Some(setting) = settings_of(pane).find(|setting| hit(setting)) {
                return Some((pane, Some(setting)));
            }
            hit(&format!("{} {}", pane.title, settings_of(pane).collect::<Vec<_>>().join(" "))).then_some((pane, None))
        })
        .collect()
}

impl crate::Engine {
    /// A setting as the state file keeps it, by its keys from the settings' root.
    pub fn setting_at(&self, path: &[&str]) -> Option<&Value> {
        path.iter().try_fold(self.state.extra.get("settings")?, |value, key| value.get(*key))
    }

    /// Writes one setting and saves, when it differs from what is kept. Keys this build does
    /// not know beside it are left as they are. What follows from a switch (the stash made or
    /// let go with the Grotto) is done here, so no caller has to remember it.
    pub fn set_setting(&mut self, path: &[&str], value: Value) -> bool {
        let Some((last, parents)) = path.split_last() else { return false };
        if self.setting_at(path) == Some(&value) {
            return false;
        }
        let mut place = self.state.extra.entry("settings".to_string()).or_insert_with(|| json!({}));
        for key in parents {
            if !place.is_object() {
                *place = json!({});
            }
            place = place.as_object_mut().expect("just made an object").entry(key.to_string()).or_insert_with(|| json!({}));
        }
        if !place.is_object() {
            *place = json!({});
        }
        place.as_object_mut().expect("just made an object").insert(last.to_string(), value);
        if path.first() == Some(&"grotto") {
            self.grotto_switched();
        }
        self.save_quietly();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "Settings → X" anywhere in the app's own words is a pane that is there, by its title.
    #[test]
    fn a_message_that_points_at_a_setting_names_a_pane() {
        fn sources(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    sources(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    found.push(path);
                }
            }
        }
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
        let mut files = Vec::new();
        for name in ["baboon-app", "baboon-core", "baboon-server", "baboon-cli"] {
            sources(&crates.join(name).join("src"), &mut files);
        }
        let pointer = "Settings \u{2192} ";
        let (mut seen, mut wrong) = (0, Vec::new());
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            for line in text.lines().filter(|line| !line.trim_start().starts_with("//")) {
                for (at, _) in line.match_indices(pointer) {
                    // macOS's settings and another service's are not this catalog's.
                    if line[..at].ends_with("System ") || line[..at].ends_with("\u{2192} ") {
                        continue;
                    }
                    seen += 1;
                    let named = &line[at + pointer.len()..];
                    if !PANES.iter().any(|pane| named.starts_with(pane.title)) {
                        wrong.push(format!("{}: {}", file.display(), line.trim()));
                    }
                }
            }
        }
        assert!(seen > 10, "the sources were read: {seen}");
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn a_search_finds_a_pane_by_its_name_or_by_a_setting_in_it() {
        assert_eq!(search("").len(), shown().count());
        assert_eq!(search("  ").len(), shown().count());
        let found = search("zoom");
        assert_eq!(found.iter().map(|(pane, hit)| (pane.tab, *hit)).collect::<Vec<_>>(), vec![(Tab::Appearance, None)]);
        // A setting's own label is what matched, and is said.
        let found = search("launch at login");
        assert_eq!(found.iter().map(|(pane, hit)| (pane.tab, *hit)).collect::<Vec<_>>(), vec![(Tab::General, Some("Launch at login"))]);
        // Words in any order, across the pane's name and its settings.
        let found = search("size terminal");
        let sized = found.iter().any(|(pane, hit)| pane.tab == Tab::Cursor && *hit == Some("Terminal windows size"));
        assert_eq!(sized, crate::platform::DRIVES_WINDOWS, "found where windows can be sized");
        for (word, tab) in
            [("fan", Tab::PulseDeck), ("bluetooth", Tab::PulseDeck), ("temperature", Tab::PulseDeck), ("awake", Tab::KeepAwake)]
        {
            let found = search(word).iter().any(|(pane, _)| pane.tab == tab);
            assert_eq!(found, crate::platform::READS_SENSORS, "{word} is found only where it is offered");
        }
        assert!(search("no such thing anywhere").is_empty());
        // Every tab has exactly one pane.
        for pane in &PANES {
            assert_eq!(PANES.iter().filter(|other| other.tab == pane.tab).count(), 1);
            assert_eq!(super::pane(pane.tab).title, pane.title);
        }
    }

    #[test]
    fn a_setting_is_written_beside_keys_this_build_does_not_know() {
        let home = std::env::temp_dir().join(format!("baboon-settings-catalog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let state = json!({ "settings": { "themeID": "ember", "headroom": { "minimumFreeDiskGB": 10, "fromLater": "kept" }, "later": [1, 2] }, "projects": [], "pods": [] });
        std::fs::write(home.join("state.json"), serde_json::to_vec(&state).unwrap()).unwrap();
        let mut engine = crate::Engine::open(&home).unwrap();
        assert_eq!(engine.setting_at(&["headroom", "minimumFreeDiskGB"]), Some(&json!(10)));
        assert_eq!(engine.setting_at(&["headroom", "absent"]), None);
        assert!(engine.set_setting(&["headroom", "minimumFreeDiskGB"], json!(20)));
        assert!(!engine.set_setting(&["headroom", "minimumFreeDiskGB"], json!(20)), "the same value writes nothing");
        assert!(engine.set_setting(&["showInMenuBar"], json!(false)));
        assert!(engine.set_setting(&["pulseDeck", "cooling", "enabled"], json!(true)));
        assert_eq!(engine.headroom_limits().minimum_free_disk_gb, 20);
        assert!(engine.pulse_deck_settings().cooling.enabled);
        // Switching the Grotto off lets the stash go; on again makes it.
        assert!(engine.stash.is_some());
        engine.set_setting(&["grotto", "enabled"], json!(false));
        assert!(engine.stash.is_none());
        engine.set_setting(&["grotto", "enabled"], json!(true));
        assert!(engine.stash.is_some());
        let kept: Value = serde_json::from_slice(&std::fs::read(home.join("state.json")).unwrap()).unwrap();
        assert_eq!(kept["settings"]["headroom"], json!({ "minimumFreeDiskGB": 20, "fromLater": "kept" }));
        assert_eq!((kept["settings"]["later"].clone(), kept["settings"]["showInMenuBar"].clone()), (json!([1, 2]), json!(false)));
        let _ = std::fs::remove_dir_all(&home);
    }
}

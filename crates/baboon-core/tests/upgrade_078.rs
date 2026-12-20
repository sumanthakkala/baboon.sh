//! Updating from 0.7.8 loses nothing. The state file in `fixtures/state-078.json` was written by
//! the 0.7.8 build itself (names changed to stand-ins), with every
//! kind of thing set away from its default. This build reads all of it back, adds only what is
//! new, and writes a file 0.7.8 could still read.

use baboon_core::panes::Page;
use baboon_core::pods_page::{PodKind, PodSort, ProjectScope};
use baboon_core::usage::HistoryWindow;
use baboon_core::window::{ClickOpens, MainView};
use baboon_core::windows::WindowSize;
use baboon_core::Engine;
use serde_json::{json, Value};

const README: &str = "/Users/someone/Projects/Acme/baboon.worktrees/baboon.demo-50/README.md";

fn home(label: &str) -> std::path::PathBuf {
    let home = std::env::temp_dir().join(format!("baboon-upgrade-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("state.json"), include_str!("fixtures/state-078.json")).unwrap();
    home
}

#[test]
fn everything_a_078_file_held_is_still_there() {
    let home = home("read");
    let engine = Engine::open(&home).unwrap();
    let state = &engine.state;

    assert_eq!(state.projects.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Acme"]);
    let repos = &state.projects[0].repos;
    assert_eq!(repos.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["baboon", "acme-api"]);
    assert_eq!((repos[0].setup_command.as_str(), repos[0].pinned), ("npm install", true));
    assert_eq!(state.pods.iter().map(|p| p.slug.as_str()).collect::<Vec<_>>(), ["demo-50", "review-baboon-42"]);
    assert_eq!(state.pods[0].issues.iter().map(|i| i.identifier.as_str()).collect::<Vec<_>>(), ["DEMO-50"]);
    assert!(state.pods[0].pinned);
    assert_eq!(state.pods[1].extra["review"]["number"], json!(42));

    let at = |path: &[&str]| engine.setting_at(path).cloned().unwrap_or(Value::Null);
    assert_eq!(at(&["showInMenuBar"]), json!(false));
    assert_eq!(at(&["launchAtLogin"]), json!(true));
    assert_eq!(at(&["terminalBundleID"]), json!("com.mitchellh.ghostty"));
    let prefs = engine.window_prefs();
    assert_eq!(prefs.click_opens, ClickOpens::Both);
    assert!(!prefs.terminal_first, "hosted rows open the conversation");
    assert_eq!(prefs.scrollback, 50_000, "huge");
    assert!(prefs.auto_close_log);
    assert_eq!(engine.theme_id(), "nord");
    assert_eq!(engine.favorite_themes().iter().map(|t| t.id).collect::<Vec<_>>(), ["nord", "ember"]);
    assert!((engine.ui_zoom() - 1.1).abs() < 1e-4);
    let cursor = engine.cursor_settings();
    assert_eq!((cursor.window_size, cursor.terminal_window_size), (WindowSize::ExtraLarge, WindowSize::Medium));
    assert!(engine.pet_settings().enabled);
    let burn = engine.burn_settings();
    assert_eq!((burn.disabled.clone(), burn.window), (vec!["droid".to_string()], HistoryWindow::Quarter));
    let deck = engine.pulse_deck_settings();
    assert!(deck.enabled, "a user who had Pulse Deck on keeps it");
    assert_eq!(deck.world_time_zone_ids, ["Asia/Kolkata"]);
    assert_eq!(engine.project_scope(), ProjectScope::All);
    assert_eq!(engine.commit_message_settings().instruction, "Write it short.");
    let alerts = engine.alert_settings();
    assert!(!alerts.sound && !alerts.notify);
    assert_eq!(at(&["jira", "email"]), json!("someone@example.com"));
    let awake = engine.awake_settings();
    assert!(!awake.activate_on_launch, "the Keep Awake hand-over already happened in this file and is not redone");
    assert_eq!(awake.battery_floor, 20);

    // What is new arrives with its defaults.
    assert!(engine.grotto_settings().enabled, "the Grotto comes on for someone updating");
    assert!(engine.stash.is_some());
    assert_eq!((engine.pods_kind(), engine.pods_sort()), (PodKind::Work, PodSort::Newest));
    assert!(engine.spaces().is_empty());

    // Where they were: the tab showing, its layout, and the page behind it.
    let window = engine.window();
    assert_eq!(window.main_view, MainView::PulseDeck);
    assert_eq!(window.open.len(), 2);
    assert_eq!(window.workbench.as_ref(), window.open.first());
    assert_eq!(window.layout.panes().iter().map(|pane| pane.page.clone()).collect::<Vec<_>>(), [Page::file(README)]);
    let _ = std::fs::remove_dir_all(&home);
}

/// Saved again by this build, the file still holds what 0.7.8 reads, in the keys it reads it from.
#[test]
fn a_file_saved_by_this_build_is_still_one_078_reads() {
    let home = home("write");
    let mut engine = Engine::open(&home).unwrap();
    assert!(engine.set_ui_zoom(1.25));
    let saved: Value = serde_json::from_slice(&std::fs::read(home.join("state.json")).unwrap()).unwrap();
    let before: Value = serde_json::from_str(include_str!("fixtures/state-078.json")).unwrap();
    for key in ["projects", "pods", "selectedProjectID", "openWorkbenches", "activeWorkbench", "workbenchLayouts", "mainView"] {
        assert_eq!(saved[key], before[key], "{key} is written as 0.7.8 wrote it");
    }
    let (now, then) = (saved["settings"].as_object().unwrap(), before["settings"].as_object().unwrap());
    for (key, value) in then {
        if key != "uiZoom" {
            assert_eq!(now.get(key), Some(value), "settings.{key} is kept");
        }
    }
    assert_eq!(now["uiZoom"], json!(1.25));
    let _ = std::fs::remove_dir_all(&home);
}

/// Every Settings tab of 0.7.8 still has a pane in the new Settings.
#[test]
fn every_settings_tab_of_078_still_has_a_pane() {
    use baboon_core::settings_catalog::Tab;
    let then = [
        ("general", Tab::General),
        ("shortcuts", Tab::Shortcuts),
        ("appearance", Tab::Appearance),
        ("pets", Tab::Pets),
        ("tickets", Tab::Tickets),
        ("reviews", Tab::Reviews),
        ("cursor", Tab::Cursor),
        ("agents", Tab::Agents),
        ("commits", Tab::Commits),
        ("siliconBurn", Tab::SiliconBurn),
        ("updates", Tab::Updates),
    ];
    for (raw, tab) in then {
        assert!(baboon_core::settings_catalog::PANES.iter().any(|pane| pane.tab == tab), "{raw}");
    }
}

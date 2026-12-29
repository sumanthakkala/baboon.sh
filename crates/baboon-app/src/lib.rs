//! Baboon.sh's window, in GPUI.
//!
//! The engine (`baboon-core`) and its socket API (`baboon-server`) do the work; this crate
//! draws what they know and tells them what was clicked. `Store` is the boundary: the engine
//! runs on its own thread and the window draws from snapshots, so nothing here waits on git,
//! a scan or the network.

pub mod alerts;
pub mod app_icon;
#[cfg_attr(target_os = "linux", path = "linux/app_icon.rs")]
pub mod app_icon_native;
pub mod app_icons;
pub mod app_menu;
pub mod arrival;
pub mod awake_controls;
pub mod backdrop;
pub mod backup_sheets;
pub mod badges;
pub mod brand;
pub mod burn;
pub mod changes;
pub mod choose;
pub mod columns;
pub mod controls;
pub mod conversation;
#[cfg(target_os = "macos")]
pub mod dock_icon_native;
pub mod docked;
pub mod docked_control;
pub mod docked_overlay;
#[cfg(target_os = "macos")]
pub mod drag_native;
pub mod editor;
pub mod files;
pub mod first_click;
pub mod forms;
pub mod frame;
pub mod github_pane;
pub mod gitops;
pub mod glyphs;
pub mod graph;
pub mod grotto;
pub mod icons;
pub mod indicators;
pub mod input;
pub mod jump;
pub mod keys;
#[cfg_attr(target_os = "linux", path = "linux/login_item.rs")]
pub mod login_item_native;
pub mod markdown;
pub mod menu;
pub mod menubar;
#[cfg(target_os = "macos")]
pub mod menubar_native;
pub mod motion;
pub mod notify;
#[cfg_attr(target_os = "linux", path = "linux/notify.rs")]
pub mod notify_native;
pub mod page_type;
pub mod pane_drag;
#[cfg(target_os = "macos")]
pub mod pasteboard_native;
pub mod pets;
pub mod pod_menu;
pub mod pods;
pub mod process;
pub mod project_sheet;
pub mod projects;
pub mod pulls;
pub mod pulse;
pub mod pulse_bluetooth;
pub mod pulse_clock;
pub mod pulse_fans;
pub mod repo_sheets;
pub mod repos;
pub mod review_pane;
pub mod review_skills;
pub mod reviews;
pub mod routines;
pub mod session_acts;
pub mod settings;
pub mod settings_window;
pub mod setup_panes;
pub mod sheets;
pub mod shell;
pub mod splits;
pub mod stash_thumbs;
pub mod store;
pub mod tabstrip;
pub mod terminal;
pub mod terminal_chooser;
pub mod textarea;
pub mod theme;
pub mod tickets_pane;
pub mod tip;
pub mod topbar;
pub mod updates_pane;
pub mod watching;
pub mod window_place;
pub mod workbench;

pub use shell::{Act, Shell};
pub use store::{Snapshot, Store, Update};

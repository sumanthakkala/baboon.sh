//! The engine under Baboon: projects, repositories, pods and their git worktrees, and the
//! state file that remembers them. No window and no socket here; the server and the
//! app are built on this.

pub mod attention;
pub mod avatars;
pub mod ax;
pub mod backup;
pub mod bluetooth;
pub mod board;
pub mod branches;
pub mod bt;
pub mod changes;
pub mod claude_limits;
pub mod commit_message;
pub mod conversation;
pub mod crush;
pub mod crush_transcript;
pub mod deployments;
pub mod diff_fold;
pub mod diff_words;
pub mod display_paths;
pub mod docked;
pub mod documents;
pub mod engine;
pub mod explorer;
pub mod file_icons;
pub mod files;
pub mod find;
pub mod git;
pub mod github;
pub mod grant;
pub mod hang_watchdog;
pub mod headroom;
pub mod history;
pub mod hosted;
pub mod hosting;
pub mod http;
pub mod json;
pub mod jsonbytes;
pub mod legacy_folders;
pub mod live;
pub mod locks;
pub mod logreader;
pub mod markdown;
pub mod markdown_edit;
pub mod models;
pub mod naming;
pub mod operations;
pub mod overview;
pub mod palette;
pub mod panes;
pub mod persistence;
pub mod pets;
pub mod placement;
pub mod pod_selection;
pub mod pods_page;
pub mod pricing;
pub mod process;
pub mod process_output;
pub mod pulse;
pub mod repos_page;
pub mod review_checkout;
pub mod review_runs;
pub mod review_settings;
pub mod reviews;
pub mod routines;
pub mod scan;
pub mod scripts;
pub mod secrets;
pub mod sessions;
pub mod settings_catalog;
pub mod shell;
pub mod shortcuts;
pub mod skills;
pub mod spaces;
pub mod spend;
pub mod spinoffs;
pub mod stash;
pub mod stopping;
pub mod syntax;
pub mod system;
pub mod terminal_drop;
pub mod terminal_links;
pub mod terminals;
pub mod themes;
pub mod tickets;
pub mod time;
pub mod toolbar;
pub mod trace;
pub mod transcript;
pub mod update;
pub mod usage;
pub mod watcher;
pub mod weather;
pub mod window;
pub mod windows;
pub mod zones;

pub use engine::Engine;

/// A path with its symlinks resolved (`/tmp` is `/private/tmp` on macOS); the path itself when
/// it cannot be resolved, as for a folder that is not there yet.
pub fn canonical_path(path: &str) -> String {
    std::fs::canonicalize(path).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| path.to_string())
}

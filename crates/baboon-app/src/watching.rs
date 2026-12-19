//! The disk tells the window what changed.
//!
//! The worktrees of every open tab are watched (`baboon_core::watcher`): a save, a checkout or
//! a commit made anywhere — an agent, an editor, a terminal — re-reads what the window shows
//! of that worktree at once, instead of at the next paced tick. The tick stays: a watcher can
//! drop events, and a read already under way when an event lands is not started twice.
//!
//! The watcher lives on a thread of its own, because starting a stream reads the worktree's
//! git directories; the window only says which paths it wants and hears which changed.

use crate::shell::Shell;
use baboon_core::watcher::{Kinds, Watcher};
use futures::StreamExt;
use gpui::Context;
use std::collections::{HashMap, HashSet};

pub struct Watching {
    wanted: std::sync::mpsc::Sender<HashSet<String>>,
    /// What was last asked for, so the same set is not sent twice.
    watched: HashSet<String>,
}

impl Shell {
    /// Starts hearing the disk. Asked for by the app at launch; a window under test hears
    /// nothing unless its test starts this.
    pub fn start_watching(&mut self, cx: &mut Context<Self>) {
        if self.watching.is_some() {
            return;
        }
        let (changes, mut changed) = futures::channel::mpsc::unbounded::<HashMap<String, Kinds>>();
        let (wanted, wants) = std::sync::mpsc::channel::<HashSet<String>>();
        let started = std::thread::Builder::new().name("worktree-watching".into()).spawn(move || {
            let mut watcher = Watcher::new(move |found| {
                let _ = changes.unbounded_send(found);
            });
            // Ends, and the streams with it, when the window lets go of its sender.
            while let Ok(paths) = wants.recv() {
                watcher.sync(&paths);
            }
        });
        if started.is_err() {
            return;
        }
        cx.spawn(async move |this, cx| {
            while let Some(found) = changed.next().await {
                let heard = this.update(cx, |shell, cx| {
                    for (path, kinds) in found {
                        shell.worktree_changed(&path, kinds, cx);
                    }
                });
                if heard.is_err() {
                    break;
                }
            }
        })
        .detach();
        self.watching = Some(Watching { wanted, watched: HashSet::new() });
        self.sync_watching();
    }

    /// Watches the worktrees of the tabs that are open, and no others. A set compare when
    /// nothing moved.
    pub fn sync_watching(&mut self) {
        if self.watching.is_none() {
            return;
        }
        let paths: HashSet<String> = self
            .selection
            .open
            .iter()
            .flat_map(|target| crate::workbench::worktrees(&self.snapshot, target))
            .map(|worktree| worktree.path)
            .collect();
        let Some(watching) = self.watching.as_mut() else { return };
        if watching.watched != paths {
            watching.watched = paths.clone();
            let _ = watching.wanted.send(paths);
        }
    }

    /// A worktree changed on disk: what the window holds of it is read again, each thing only
    /// if it is held at all.
    pub fn worktree_changed(&mut self, path: &str, kinds: Kinds, cx: &mut Context<Self>) {
        let (files, repository, ignore) = (kinds.contains(Kinds::FILES), kinds.contains(Kinds::REPOSITORY), kinds.contains(Kinds::IGNORE));
        if files || repository {
            // A change being made from here reads the list itself when it is done.
            if self.changes.get(path).is_some_and(|state| !state.busy) {
                self.load_changes(path, cx);
            }
            // The sidebar's count and the cards read the engine's status of this one worktree.
            let at = path.to_string();
            // Nobody clicked for this: its commands wait behind the ones somebody did.
            self.ask(move |api| {
                baboon_core::shell::as_background(|| api.engine.refresh_status(&at));
            });
        }
        if files || ignore {
            if self.folds.contains(&crate::workbench::sidebar::fold_key("files", path)) {
                self.read_tree(path, cx);
            }
            let under = format!("{path}/");
            let showing: Vec<String> = self.files_in_panes().0.into_iter().filter(|file| file.starts_with(&under)).collect();
            for file in showing {
                self.load_file(&file, cx);
            }
        }
        if repository && self.graphs.contains_key(path) {
            self.load_graph(path, cx);
        }
    }
}

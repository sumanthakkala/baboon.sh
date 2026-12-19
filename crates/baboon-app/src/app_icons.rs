//! Applications' own icons, for a docked app's tile, its launcher in the top bar and a
//! terminal app's row.
//!
//! One store on the shell, keyed by the app's path. An icon is read once, off the main thread,
//! when something that lists apps asks (`Shell::want_app_icons`) — never by a view, which only
//! reads what has arrived and draws a stand-in until then. Entries are a few kilobytes each and
//! there is one per app the user docked or has installed as a terminal, so nothing is evicted;
//! Refresh forgets the paths that had no icon, so an app installed since is asked for again.
//! The reader is the system's in the running app (`app_icon_native::png`, set by `main`); under
//! test there is none unless the test hands one in.

use crate::shell::Shell;
use gpui::Context;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Reads the icon of the app at a path as a picture's bytes.
pub type IconReader = Arc<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>;

#[derive(Default)]
pub struct AppIcons {
    pub reader: Option<IconReader>,
    images: HashMap<String, Arc<gpui::Image>>,
    asked: HashSet<String>,
}

impl AppIcons {
    /// The icon of the app at `path`, when it has been read.
    pub fn image(&self, path: &str) -> Option<Arc<gpui::Image>> {
        self.images.get(path).cloned()
    }

    /// Lets the apps that had no icon be asked for again.
    pub fn forget_missing(&mut self) {
        let images = &self.images;
        self.asked.retain(|path| images.contains_key(path));
    }
}

impl Shell {
    /// Reads the icon of each of these apps that was not asked for before.
    pub(crate) fn want_app_icons(&mut self, paths: impl IntoIterator<Item = String>, cx: &mut Context<Self>) {
        let Some(reader) = self.app_icons.reader.clone() else { return };
        let wanted: Vec<String> = paths.into_iter().filter(|path| self.app_icons.asked.insert(path.clone())).collect();
        if wanted.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { wanted.into_iter().filter_map(|path| Some((reader(&path)?, path))).collect::<Vec<_>>() })
                .await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                for (bytes, path) in read {
                    if let Some(format) = crate::pulls::picture_format(&bytes) {
                        shell.app_icons.images.insert(path, Arc::new(gpui::Image::from_bytes(format, bytes)));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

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

use crate::icons::icon;
use crate::shell::{Act, Shell};
use crate::theme::pt;
use crate::tip::Tipped;
use gpui::{div, prelude::*, AnyElement, Context, Div, SharedString, Stateful};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Reads the icon of the app at a path as a picture's bytes.
pub type IconReader = Arc<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>;

#[derive(Default)]
pub struct AppIcons {
    pub reader: Option<IconReader>,
    images: HashMap<String, Arc<gpui::Image>>,
    asked: HashSet<String>,
    /// Where Cursor is, once the engine has said and it is there.
    pub cursor: Option<String>,
}

/// The two applications a worktree is opened in from the pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpensIn {
    Cursor,
    Terminal,
}

/// A button wearing the icon of the application it opens folders in: Cursor, or the terminal
/// chosen as the default. Until its icon has been read, or where there is none, the plain
/// glyph. A pod whose folders are gone has nothing to open, and its button says so by being faint.
pub fn open_button(
    shell: &Shell,
    id: impl Into<SharedString>,
    app: OpensIn,
    paths: Vec<String>,
    help: &'static str,
    side: f32,
    cx: &mut Context<Shell>,
) -> Stateful<Div> {
    let palette = &shell.palette;
    let able = !paths.is_empty();
    app_button(shell, id, app, side).tip(palette, help).when(!able, |this| this.opacity(0.35)).when(able, |this| {
        this.cursor_pointer().hover(|style| style.bg(palette.primary(0.1))).on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            let act = match app {
                OpensIn::Cursor => Act::OpenInCursor(paths.clone()),
                OpensIn::Terminal => Act::OpenInTerminal(paths.clone()),
            };
            this.run(act, window, cx)
        }))
    })
}

/// The face of a button that opens `app`, `side` points across: what a click does, and what the
/// button says of itself, are the caller's.
pub fn app_button(shell: &Shell, id: impl Into<SharedString>, app: OpensIn, side: f32) -> Stateful<Div> {
    let id: SharedString = id.into();
    let lit = SharedString::from(format!("{id}-lit"));
    div().id(id).group(lit.clone()).flex().flex_none().items_center().justify_center().size(pt(side)).rounded_full().child(app_mark(
        shell,
        app,
        (side - 10.0).clamp(15.0, 18.0),
        Some(lit),
    ))
}

/// The icon of the application folders are opened in, in a box `side` points across, or its plain
/// glyph while there is none. The glyph comes up when the group it is in is under the pointer.
pub fn app_mark(shell: &Shell, app: OpensIn, side: f32, lit: Option<SharedString>) -> AnyElement {
    let ink = shell.palette.text();
    match shell.opening_app_icon(app) {
        Some(image) => gpui::img(image).flex_none().size(pt(side)).into_any_element(),
        // An application's icon has a margin of its own; a glyph has none.
        None => icon(if app == OpensIn::Cursor { "code" } else { "terminal" })
            .size(pt(side - 2.0))
            .text_color(shell.palette.secondary())
            .when_some(lit, |this, lit| this.group_hover(lit, move |style| style.text_color(ink)))
            .into_any_element(),
    }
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
    /// The icon of the application a button opens folders in, when it has been read.
    pub(crate) fn opening_app_icon(&self, app: OpensIn) -> Option<Arc<gpui::Image>> {
        let path = match app {
            OpensIn::Cursor => self.app_icons.cursor.as_deref()?,
            OpensIn::Terminal => {
                let choices = self.terminals.as_ref()?;
                let default = choices.default.as_ref()?;
                &choices.apps.iter().find(|app| &app.bundle_id == default)?.path
            }
        };
        self.app_icons.image(path)
    }

    /// Asks once, at the start, where Cursor and the terminals are, and reads their icons. A
    /// Cursor that is not installed keeps the plain glyph: the system would hand back the
    /// generic picture of a missing file.
    pub fn look_for_opening_apps(&mut self, cx: &mut Context<Self>) {
        self.ask_then(
            cx,
            |api| Some(api.engine.cursor_settings().app_path).filter(|path| std::path::Path::new(path).exists()),
            |shell, cursor, cx| {
                shell.app_icons.cursor = cursor.clone();
                shell.want_app_icons(cursor, cx);
            },
        );
        self.terminal_act(crate::terminal_chooser::TerminalAct::Look, cx);
    }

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

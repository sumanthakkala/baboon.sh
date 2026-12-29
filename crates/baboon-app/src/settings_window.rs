//! Settings in a window of their own, as macOS apps have them: 880 by 640, titled
//! with the pane showing, brought forward when asked for again, put away with ⌘W or its close
//! button. The panes are the same ones the main window draws under test, drawn here through the
//! one `Shell`, so every listener acts on the app's own state.

use crate::shell::{Act, Shell};
use crate::theme::pt;
use gpui::{
    div, prelude::*, px, size, Bounds, Context, Entity, FocusHandle, TitlebarOptions, Window, WindowBounds, WindowHandle, WindowKind,
    WindowOptions,
};

pub const WIDTH: f32 = 880.0;
pub const HEIGHT: f32 = 640.0;

pub struct SettingsRoot {
    shell: Entity<Shell>,
    title: String,
    /// How the title bar was last drawn.
    dark: Option<bool>,
    focus: FocusHandle,
}

impl SettingsRoot {
    fn new(shell: Entity<Shell>, cx: &mut Context<Self>) -> SettingsRoot {
        cx.observe(&shell, |_, _, cx| cx.notify()).detach();
        SettingsRoot { shell, title: String::new(), dark: None, focus: cx.focus_handle() }
    }
}

impl Render for SettingsRoot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.shell.read(cx).settings_title();
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        let dark = self.shell.read(cx).palette.dark;
        if self.dark != Some(dark) {
            if let Some(windowing) = self.shell.read(cx).docked.windowing.clone() {
                windowing.darken(window, dark);
            }
            self.dark = Some(dark);
        }
        window.set_rem_size(px(16.0));
        let content = self.shell.update(cx, |shell, cx| content(shell, cx));
        let palette = self.shell.read(cx).palette.clone();
        let shell = self.shell.downgrade();
        let bar = crate::frame::title_bar(&palette, &self.title, window, move |window, cx| {
            let _ = shell.update(cx, |shell, cx| shell.run(Act::Settings(crate::settings::SettingsAct::Close), window, cx));
        });
        div()
            .size_full()
            .track_focus(&self.focus)
            .relative()
            .flex()
            .flex_col()
            .text_color(palette.text())
            .when(crate::frame::OWN, |this| this.child(crate::backdrop::backdrop(&palette)))
            .children(bar)
            .child(div().flex_1().min_h_0().w_full().child(content))
            .children(crate::frame::edges(&palette, false, window))
    }
}

/// The page, with the window's own keys and any menu a pane opened here.
fn content(shell: &Shell, cx: &mut Context<Shell>) -> gpui::AnyElement {
    let palette = shell.palette.clone();
    div()
        .id("settings-window")
        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
            let keystroke = &event.keystroke;
            if crate::keys::command(&keystroke.modifiers) && keystroke.key == "w" {
                cx.stop_propagation();
                this.run(Act::Settings(crate::settings::SettingsAct::Close), window, cx);
            }
        }))
        .relative()
        .size_full()
        .flex()
        .flex_col()
        .text_color(palette.text())
        .text_size(pt(13.0))
        .child(crate::backdrop::backdrop(&palette))
        .child(crate::settings::page(shell, cx).flex_1().min_h_0())
        .children(shell.menu.as_ref().filter(|_| shell.settings.menu_here).map(|menu| crate::menu::overlay(menu, &palette, cx)))
        .into_any_element()
}

impl Shell {
    /// What the settings window is titled: the pane showing.
    pub fn settings_title(&self) -> String {
        let tab = self.settings.tab.unwrap_or(baboon_core::settings_catalog::Tab::General);
        baboon_core::settings_catalog::pane(tab).title.to_string()
    }

    /// Whether the settings take the main window's content: only where they have no window.
    pub fn settings_cover(&self) -> bool {
        self.settings.open && !self.settings_windowed
    }

    /// The settings window, brought forward if it is open, made if not.
    pub(crate) fn settings_window_show(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.settings.window {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
            return;
        }
        if self.settings.window_opening {
            return;
        }
        self.settings.window_opening = true;
        let shell = cx.entity();
        let search = self.settings.search.clone();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx))),
            titlebar: Some(TitlebarOptions { title: Some(self.settings_title().into()), ..Default::default() }),
            focus: true,
            show: true,
            kind: WindowKind::Normal,
            is_resizable: false,
            is_minimizable: true,
            app_id: Some("sh.baboon.Baboon".into()),
            window_decorations: crate::frame::OWN.then_some(gpui::WindowDecorations::Client),
            ..Default::default()
        };
        let opened = cx.open_window(options, move |window, cx| {
            let root = cx.new(|cx| SettingsRoot::new(shell.clone(), cx));
            if let Some(search) = &search {
                let handle = gpui::Focusable::focus_handle(search.read(cx), cx);
                window.focus(&handle, cx);
            }
            // The close button: the settings are put away, as Done did.
            let closing = shell.clone();
            window.on_window_should_close(cx, move |_, cx| {
                closing.update(cx, |shell, cx| {
                    shell.settings.window = None;
                    shell.settings.open = false;
                    shell.settings.menu_here = false;
                    cx.notify();
                });
                true
            });
            root
        });
        cx.activate(true);
        cx.spawn(async move |this, cx| {
            let opened: Option<WindowHandle<SettingsRoot>> = opened.await.ok();
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                shell.settings.window_opening = false;
                match opened {
                    // Put away while it was opening: it goes at once.
                    Some(handle) if !shell.settings.open => {
                        let _ = handle.update(cx, |_, window, _| window.remove_window());
                    }
                    Some(handle) => shell.settings.window = Some(handle),
                    None => shell.settings.open = false,
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The settings window goes.
    pub(crate) fn settings_window_close(&mut self, cx: &mut Context<Self>) {
        self.settings.menu_here = false;
        if let Some(handle) = self.settings.window.take() {
            // Asked from the window itself, it is in use until this is over.
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
        }
    }

    /// The settings window, once open: for a test.
    pub fn settings_window(&self) -> Option<gpui::AnyWindowHandle> {
        self.settings.window.map(Into::into)
    }
}

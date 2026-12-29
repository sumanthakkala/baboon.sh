//! The window's own frame where the system draws none: on Linux the top bar is the title bar,
//! so the app's menus, the buttons that minimize, maximize and close, and the edges a window is
//! resized by are drawn here. On a Mac the system has all of them and this draws nothing.

use crate::icons::icon;
use crate::menu::MenuItem;
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use gpui::{div, prelude::*, px, App, Context, CursorStyle, Decorations, Div, MouseButton, ResizeEdge, Stateful, Window};

/// Whether the frame is this app's to draw at all.
pub const OWN: bool = cfg!(target_os = "linux");

/// How wide the strip along an edge is that resizes the window, in pixels.
const GRIP: f32 = 5.0;

fn draws_buttons(window: &Window) -> bool {
    OWN && matches!(window.window_decorations(), Decorations::Client { .. })
}

/// One of the frame's buttons, as tall as the bar so the corner of the screen is part of it.
fn button(palette: &Palette, id: &'static str, glyph: &'static str, height: f32) -> Stateful<Div> {
    let (lit, ink) = if id == "window-close" { (palette.red(), gpui::white()) } else { (palette.primary(0.10), palette.text()) };
    div()
        .id(id)
        .group(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(baboon_core::toolbar::WINDOW_BUTTON))
        .h(pt(height))
        .cursor_pointer()
        .hover(move |style| style.bg(lit))
        .child(icon(glyph).size(px(13.0)).text_color(palette.secondary()).group_hover(id, move |style| style.text_color(ink)))
}

/// Minimize, maximize and close, for the end of a bar `height` tall. `close` is what the last
/// one does.
pub fn buttons(
    palette: &Palette,
    height: f32,
    whole: bool,
    window: &Window,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> Option<Div> {
    if !draws_buttons(window) {
        return None;
    }
    let maximized = window.is_maximized();
    let supported = window.window_controls();
    Some(
        div()
            .occlude()
            .flex()
            .flex_none()
            .items_center()
            .when(whole && supported.minimize, |this| {
                this.child(
                    button(palette, "window-minimize", "minus", height)
                        .tip(palette, "Minimize")
                        .on_click(|_, window, _| window.minimize_window()),
                )
            })
            .when(whole && supported.maximize, |this| {
                let (glyph, says) = if maximized { ("window-restore", "Restore") } else { ("window-maximize", "Maximize") };
                this.child(button(palette, "window-zoom", glyph, height).tip(palette, says).on_click(|_, window, _| window.zoom_window()))
            })
            .child(button(palette, "window-close", "x", height).tip(palette, "Close").on_click(move |_, window, cx| close(window, cx))),
    )
}

/// The app's menus behind one button, where there is no menu bar to hold them.
pub fn menu_button(shell: &Shell, cx: &mut Context<Shell>) -> Option<Stateful<Div>> {
    let palette = &shell.palette;
    OWN.then(|| {
        // Its label would lie over the menu it opens; the menu hangs under the bar.
        crate::controls::icon_button(palette, "app-menu", "menu", 16.0)
            .when(shell.menu.is_none(), |button| button.tip(palette, "Menu"))
            .on_click(cx.listener(|this, _, window, cx| {
                let items = menu_items(this);
                let under = 40.0 * this.snapshot.zoom as f32;
                this.open_menu(gpui::point(gpui::px(10.0), gpui::px(under).max(window.mouse_position().y)), items, cx)
            }))
    })
}

/// The menu bar's menus as one menu: the app's own items, then each of the others beside it.
pub fn menu_items(shell: &Shell) -> Vec<MenuItem> {
    let rows = |menu: usize, items: &[gpui::MenuItem]| -> Vec<MenuItem> {
        let mut rows: Vec<MenuItem> = Vec::new();
        for (index, item) in items.iter().enumerate() {
            match item {
                gpui::MenuItem::Action { name, .. } => rows.push(MenuItem::action(name.to_string(), Act::AppMenu(menu, index))),
                gpui::MenuItem::Separator if !matches!(rows.last(), None | Some(MenuItem::Separator)) => rows.push(MenuItem::Separator),
                _ => {}
            }
        }
        rows
    };
    let menus = crate::app_menu::menus_with(shell.menu_state);
    let mut all: Vec<MenuItem> =
        menus.iter().enumerate().skip(1).map(|(index, menu)| MenuItem::submenu(menu.name.to_string(), rows(index, &menu.items))).collect();
    all.push(MenuItem::Separator);
    all.extend(menus.first().map(|own| rows(0, &own.items)).unwrap_or_default());
    all
}

impl Shell {
    /// One of the menus' items, by where it is in them.
    pub(crate) fn app_menu_act(&mut self, menu: usize, item: usize, window: &mut Window, cx: &mut Context<Self>) {
        let menus = crate::app_menu::menus_with(self.menu_state);
        if let Some(gpui::MenuItem::Action { action, .. }) = menus.get(menu).and_then(|menu| menu.items.get(item)) {
            window.focus(&self.focus.clone(), cx);
            window.dispatch_action(action.boxed_clone(), cx);
        }
    }
}

/// The edges and corners the window is resized by, and the line around it that tells it from
/// the window behind. Nothing while it fills the screen.
pub fn edges(palette: &Palette, resizable: bool, window: &Window) -> Vec<Stateful<Div>> {
    let Decorations::Client { tiling } = window.window_decorations() else { return Vec::new() };
    if !OWN || window.is_maximized() || window.is_fullscreen() {
        return Vec::new();
    }
    let mut all = vec![div().id("window-line").absolute().inset_0().border_1().border_color(palette.primary(0.18))];
    if !resizable {
        return all;
    }
    let (thin, corner) = (px(GRIP), px(GRIP * 2.0));
    let grip = |id: &'static str, edge: ResizeEdge, cursor: CursorStyle| {
        div().id(id).absolute().occlude().cursor(cursor).on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            window.start_window_resize(edge);
        })
    };
    use CursorStyle::{ResizeLeftRight, ResizeUpDown, ResizeUpLeftDownRight, ResizeUpRightDownLeft};
    if !tiling.top {
        all.push(grip("grip-top", ResizeEdge::Top, ResizeUpDown).top_0().left_0().right_0().h(thin));
    }
    if !tiling.bottom {
        all.push(grip("grip-bottom", ResizeEdge::Bottom, ResizeUpDown).bottom_0().left_0().right_0().h(thin));
    }
    if !tiling.left {
        all.push(grip("grip-left", ResizeEdge::Left, ResizeLeftRight).top_0().bottom_0().left_0().w(thin));
    }
    if !tiling.right {
        all.push(grip("grip-right", ResizeEdge::Right, ResizeLeftRight).top_0().bottom_0().right_0().w(thin));
    }
    if !(tiling.top || tiling.left) {
        all.push(grip("grip-top-left", ResizeEdge::TopLeft, ResizeUpLeftDownRight).top_0().left_0().size(corner));
    }
    if !(tiling.top || tiling.right) {
        all.push(grip("grip-top-right", ResizeEdge::TopRight, ResizeUpRightDownLeft).top_0().right_0().size(corner));
    }
    if !(tiling.bottom || tiling.left) {
        all.push(grip("grip-bottom-left", ResizeEdge::BottomLeft, ResizeUpRightDownLeft).bottom_0().left_0().size(corner));
    }
    if !(tiling.bottom || tiling.right) {
        all.push(grip("grip-bottom-right", ResizeEdge::BottomRight, ResizeUpLeftDownRight).bottom_0().right_0().size(corner));
    }
    all
}

/// A title bar for a window with nothing at its top: its title, its handle and its close button.
pub fn title_bar(palette: &Palette, title: &str, window: &Window, close: impl Fn(&mut Window, &mut App) + 'static) -> Option<Div> {
    const HEIGHT: f32 = 38.0;
    let buttons = buttons(palette, HEIGHT, false, window, close)?;
    Some(
        div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .w_full()
            .h(pt(HEIGHT))
            .border_b_1()
            .border_color(palette.primary(0.10))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(pt(13.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(title.to_string())
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()),
            )
            .child(div().flex_1())
            .child(buttons),
    )
}

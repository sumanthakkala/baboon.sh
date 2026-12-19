//! A menu that opens where it was asked for: a project list, the zoom's sizes, a tile's
//! right-click. Its items name what they do (`Act`); the window runs it.

use crate::icons::icon;
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use gpui::{anchored, deferred, div, prelude::*, AnyElement, Context, FontWeight, MouseButton, Pixels, Point, SharedString};

#[derive(Clone, Debug, PartialEq)]
pub enum MenuItem {
    Action { title: String, glyph: Option<&'static str>, checked: bool, enabled: bool, act: Act },
    Separator,
    Header(String),
}

impl MenuItem {
    pub fn action(title: impl Into<String>, act: Act) -> MenuItem {
        MenuItem::Action { title: title.into(), glyph: None, checked: false, enabled: true, act }
    }

    pub fn checked(title: impl Into<String>, checked: bool, act: Act) -> MenuItem {
        MenuItem::Action { title: title.into(), glyph: None, checked, enabled: true, act }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Menu {
    pub position: Point<Pixels>,
    pub items: Vec<MenuItem>,
}

pub fn overlay(menu: &Menu, palette: &Palette, cx: &mut Context<Shell>) -> AnyElement {
    let ground = if palette.dark { crate::theme::hex(0x262626) } else { crate::theme::hex(0xFDFDFD) };
    let mut list = div()
        .id("menu")
        .occlude()
        .flex()
        .flex_col()
        .min_w(pt(180.0))
        .max_w(pt(360.0))
        .p(pt(5.0))
        .rounded(pt(9.0))
        .bg(ground)
        .border_1()
        .border_color(palette.primary(0.14))
        .shadow_lg()
        .text_size(pt(13.0))
        .text_color(palette.text())
        .on_mouse_down_out(cx.listener(|this, _, window, cx| this.run(Act::DismissMenu, window, cx)));
    for (index, item) in menu.items.iter().enumerate() {
        list = match item {
            MenuItem::Separator => list.child(div().h(gpui::px(1.0)).my(pt(4.0)).mx(pt(6.0)).bg(palette.primary(0.1))),
            MenuItem::Header(title) => list.child(
                div()
                    .px(pt(8.0))
                    .pt(pt(4.0))
                    .pb(pt(2.0))
                    .text_size(pt(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.tertiary())
                    .child(title.clone()),
            ),
            MenuItem::Action { title, glyph, checked, enabled, act } => {
                let act = act.clone();
                let accent = palette.accent;
                let on_accent = palette.on_accent();
                let ink = if *enabled { palette.text() } else { palette.tertiary() };
                list.child(
                    div()
                        .id(SharedString::from(format!("menu-item-{index}")))
                        .flex()
                        .items_center()
                        .gap(pt(7.0))
                        .px(pt(8.0))
                        .h(pt(24.0))
                        .rounded(pt(5.0))
                        .text_color(ink)
                        .child(div().w(pt(12.0)).flex_none().children(checked.then(|| icon("check").size(pt(11.0)).text_color(ink))))
                        .children(glyph.map(|name| icon(name).size(pt(13.0)).text_color(ink)))
                        .child(div().flex_1().truncate().child(title.clone()))
                        .when(*enabled, |this| {
                            this.cursor_pointer()
                                .hover(move |style| style.bg(accent).text_color(on_accent))
                                .on_mouse_up(MouseButton::Left, cx.listener(move |this, _, window, cx| this.run(act.clone(), window, cx)))
                        }),
                )
            }
        };
    }
    deferred(anchored().position(menu.position).snap_to_window().child(list)).with_priority(10).into_any_element()
}

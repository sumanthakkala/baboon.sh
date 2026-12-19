//! A menu that opens where it was asked for: a project list, the zoom's sizes, a tile's
//! right-click. Its items name what they do (`Act`); the window runs it.

use crate::icons::icon;
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use gpui::{anchored, deferred, div, prelude::*, AnyElement, Context, FontWeight, MouseButton, Pixels, Point, SharedString};

#[derive(Clone, Debug, PartialEq)]
pub enum MenuItem {
    Action {
        title: String,
        glyph: Option<&'static str>,
        checked: bool,
        enabled: bool,
        act: Act,
    },
    Separator,
    Header(String),
    /// A row that opens a menu of its own beside it.
    Submenu {
        title: String,
        items: Vec<MenuItem>,
    },
}

impl MenuItem {
    pub fn action(title: impl Into<String>, act: Act) -> MenuItem {
        MenuItem::Action { title: title.into(), glyph: None, checked: false, enabled: true, act }
    }

    pub fn checked(title: impl Into<String>, checked: bool, act: Act) -> MenuItem {
        MenuItem::Action { title: title.into(), glyph: None, checked, enabled: true, act }
    }

    pub fn submenu(title: impl Into<String>, items: Vec<MenuItem>) -> MenuItem {
        MenuItem::Submenu { title: title.into(), items }
    }

    /// The same row, greyed and deaf when `enabled` is false.
    pub fn enabled(self, enabled: bool) -> MenuItem {
        match self {
            MenuItem::Action { title, glyph, checked, act, .. } => MenuItem::Action { title, glyph, checked, enabled, act },
            other => other,
        }
    }

    /// Whether the row answers a click: an action that is not greyed, or a submenu.
    pub fn is_enabled(&self) -> bool {
        match self {
            MenuItem::Action { enabled, .. } => *enabled,
            MenuItem::Submenu { .. } => true,
            MenuItem::Separator | MenuItem::Header(_) => false,
        }
    }

    /// What the row says; a separator says nothing.
    pub fn title(&self) -> &str {
        match self {
            MenuItem::Action { title, .. } | MenuItem::Header(title) | MenuItem::Submenu { title, .. } => title,
            MenuItem::Separator => "",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Menu {
    pub position: Point<Pixels>,
    pub items: Vec<MenuItem>,
    /// The row whose submenu is open.
    pub open: Option<usize>,
}

pub fn overlay(menu: &Menu, palette: &Palette, cx: &mut Context<Shell>) -> AnyElement {
    let list = list(&menu.items, menu.open, None, palette, cx)
        .on_mouse_down_out(cx.listener(|this, _, window, cx| this.run(Act::DismissMenu, window, cx)));
    deferred(anchored().position(menu.position).snap_to_window().child(list)).with_priority(10).into_any_element()
}

/// One list of rows: the menu itself (`parent` none), or the submenu of its row `parent`.
fn list(
    items: &[MenuItem],
    open: Option<usize>,
    parent: Option<usize>,
    palette: &Palette,
    cx: &mut Context<Shell>,
) -> gpui::Stateful<gpui::Div> {
    let ground = if palette.dark { crate::theme::hex(0x262626) } else { crate::theme::hex(0xFDFDFD) };
    let top = parent.is_none();
    let mut list = div()
        .id(SharedString::from(match parent {
            None => "menu".to_string(),
            Some(row) => format!("menu-sub-{row}"),
        }))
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
        .text_color(palette.text());
    for (index, item) in items.iter().enumerate() {
        let id = SharedString::from(match parent {
            None => format!("menu-item-{index}"),
            Some(row) => format!("menu-item-{row}-{index}"),
        });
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
                        .id(id)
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
                        .when(top, |this| this.on_hover(points(None, cx)))
                        .when(*enabled, |this| {
                            let this = this.cursor_pointer().hover(move |style| style.bg(accent).text_color(on_accent));
                            let run =
                                cx.listener(move |this: &mut Shell, _: &gpui::MouseUpEvent, window, cx| this.run(act.clone(), window, cx));
                            if top {
                                this.on_mouse_up(MouseButton::Left, run)
                            } else {
                                // A press in a submenu is a press outside the menu, which puts
                                // the menu away: its rows answer the press itself, not the release.
                                let act = match item {
                                    MenuItem::Action { act, .. } => act.clone(),
                                    _ => Act::DismissMenu,
                                };
                                this.on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, window, cx| this.run(act.clone(), window, cx)),
                                )
                            }
                        }),
                )
            }
            MenuItem::Submenu { title, items: inner } => {
                let accent = palette.accent;
                let on_accent = palette.on_accent();
                let shown = top && open == Some(index);
                list.child(
                    div()
                        .id(id)
                        .relative()
                        .flex()
                        .items_center()
                        .gap(pt(7.0))
                        .px(pt(8.0))
                        .h(pt(24.0))
                        .rounded(pt(5.0))
                        .cursor_pointer()
                        .when(shown, |this| this.bg(palette.primary(0.1)))
                        .hover(move |style| style.bg(accent).text_color(on_accent))
                        .child(div().w(pt(12.0)).flex_none())
                        .child(div().flex_1().truncate().child(title.clone()))
                        .child(icon("chevron-right").flex_none().size(pt(10.0)).text_color(palette.secondary()))
                        .on_hover(points(Some(index), cx))
                        // A press opens it too, for a pointer that never moved.
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(menu) = this.menu.as_mut() {
                                    menu.open = Some(index);
                                    cx.notify();
                                }
                            }),
                        )
                        .when(shown, |this| {
                            this.child(
                                div()
                                    .absolute()
                                    .left(gpui::relative(1.0))
                                    .top(pt(-5.0))
                                    .child(anchored().snap_to_window().child(list_of(inner, index, palette, cx))),
                            )
                        }),
                )
            }
        };
    }
    list
}

/// A submenu's rows. One level: a submenu inside a submenu is listed and does not open.
type Pointed = Box<dyn Fn(&bool, &mut gpui::Window, &mut gpui::App)>;

fn points(index: Option<usize>, cx: &mut Context<Shell>) -> Pointed {
    Box::new(cx.listener(move |this: &mut Shell, hovered: &bool, _, cx| {
        if let Some(menu) = this.menu.as_mut().filter(|menu| *hovered && menu.open != index) {
            menu.open = index;
            cx.notify();
        }
    }))
}

fn list_of(items: &[MenuItem], parent: usize, palette: &Palette, cx: &mut Context<Shell>) -> gpui::Stateful<gpui::Div> {
    list(items, None, Some(parent), palette, cx)
}

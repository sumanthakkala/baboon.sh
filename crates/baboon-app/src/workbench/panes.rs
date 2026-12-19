//! The detail area: a tree of panes resolved to frames and drawn as one flat list keyed by
//! pane, the dividers over them. Splitting or closing a pane changes its neighbours' frames
//! only. Each pane is an editor group: a strip of tabs, one showing.

use super::sidebar::live_glyph;
use super::{live_item, page_title};
use crate::controls::empty_state;
use crate::icons::icon;
use crate::menu::MenuItem;
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use baboon_core::live::Face;
use baboon_core::models::Worktree;
use baboon_core::panes::{Axis, Geometry, Layout, MenuLine, Page, Pane, Target};
use baboon_core::windows::Rect;
use gpui::{div, prelude::*, px, AnyElement, Context, Div, FontWeight, MouseButton, SharedString, Window};
use std::collections::HashMap;

/// A pane's tab strip, in points.
pub const STRIP_HEIGHT: f32 = 30.0;
const MINIMUM_PANE: f64 = 180.0;
const DIVIDER: f64 = 1.0;
/// The bar of faces across a running thing's page.
const FACE_BAR: f32 = 46.0;

pub fn page_glyph(page: &Page) -> &'static str {
    match page {
        Page::Overview => "grid",
        Page::Agent { .. } => "bubble",
        Page::Terminal { .. } | Page::Output { .. } => "terminal",
        Page::Changes { .. } => "brush",
        Page::File { .. } => "file",
        Page::Process { .. } => "gear",
        Page::Graph { .. } => "graph",
    }
}

pub fn tree(
    shell: &Shell,
    target: &Target,
    worktrees: &[Worktree],
    width: f32,
    height: f32,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> Div {
    let palette = &shell.palette;
    let layout = shell.selection.layout_for(Some(target));
    let geometry =
        Geometry::resolve(&layout.root, Rect::new(0.0, 0.0, width as f64, height as f64), MINIMUM_PANE, DIVIDER, &HashMap::new());
    let split = geometry.panes.len() > 1;
    let mut area = div().relative().size_full();
    for placement in &geometry.panes {
        let rect = &placement.rect;
        let focused = placement.pane.id == layout.focused;
        let id = placement.pane.id;
        area = area.child(
            div()
                .id(SharedString::from(format!("pane-{}", placement.stable_key())))
                .absolute()
                .left(pt(rect.x as f32))
                .top(pt(rect.y as f32))
                .w(pt(rect.width as f32))
                .h(pt(rect.height as f32))
                .flex()
                .flex_col()
                .overflow_hidden()
                // A press anywhere in a pane focuses it before the click is handled.
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| this.run(Act::FocusPane(id), window, cx)))
                .child(strip(shell, &layout, &placement.pane, worktrees, focused && split, cx))
                .child(div().relative().flex_1().min_h_0().w_full().child(content(
                    shell,
                    target,
                    worktrees,
                    &placement.pane,
                    rect.width as f32,
                    rect.height as f32 - STRIP_HEIGHT,
                    window,
                    cx,
                ))),
        );
    }
    for divider in &geometry.dividers {
        let rect = &divider.rect;
        area = area.child(
            div()
                .absolute()
                .left(pt(rect.x as f32))
                .top(pt(rect.y as f32))
                .w(pt(rect.width.max(1.0) as f32))
                .h(pt(rect.height.max(1.0) as f32))
                .bg(palette.primary(0.14)),
        );
    }
    area
}

/// A pane's tabs, drawn as a tab bar: a shallow well, the tab showing cut out of it.
fn strip(shell: &Shell, layout: &Layout, pane: &Pane, worktrees: &[Worktree], marked: bool, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let well = palette.primary(if palette.dark { 0.05 } else { 0.045 });
    let rule = palette.primary(0.12);
    let pane_id = pane.id;
    let mut row = div().flex().flex_none().w_full().h(pt(STRIP_HEIGHT));
    for (index, page) in pane.tabs.iter().enumerate() {
        let selected = *page == pane.page;
        let preview = pane.preview.as_ref() == Some(page);
        let ink = if selected { palette.text() } else { palette.secondary() };
        let title = page_title(&shell.snapshot, worktrees, page);
        let glyph: AnyElement = match live_item(&shell.snapshot, worktrees, page) {
            Some(item) if matches!(page, Page::Agent { .. }) => live_glyph(palette, item, 11.0),
            _ => icon(page_glyph(page)).size(pt(11.5)).text_color(if selected { palette.accent } else { ink }).into_any_element(),
        };
        let (select, close, middle, menu) = (page.clone(), page.clone(), page.clone(), page.clone());
        let lines = layout.tab_menu(page, pane_id);
        row = row.child(
            div()
                .id(SharedString::from(format!("pane-tab-{pane_id}-{index}")))
                .group("pane-tab")
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(6.0))
                .h_full()
                .pl(pt(10.0))
                .pr(pt(6.0))
                .max_w(pt(220.0))
                .text_size(pt(12.0))
                .text_color(ink)
                .font_weight(if selected { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                .when(preview, |this| this.italic())
                .cursor_pointer()
                .border_r_1()
                .border_color(rule)
                .when(selected, |this| {
                    this.child(div().absolute().top_0().left_0().right_0().h(px(2.0)).bg(if marked {
                        palette.accent
                    } else {
                        palette.primary(0.25)
                    }))
                })
                .when(!selected, |this| this.bg(well).border_b_1().hover(|style| style.bg(palette.primary(0.1))))
                .child(glyph)
                .child(div().truncate().child(title))
                .child(
                    div()
                        .id(SharedString::from(format!("pane-tab-close-{pane_id}-{index}")))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(pt(16.0))
                        .rounded(pt(4.0))
                        .hover(|style| style.bg(palette.primary(0.14)))
                        .child(icon("x").size(pt(8.5)).text_color(palette.secondary()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.run(Act::ClosePaneTab { pane: pane_id, page: close.clone() }, window, cx)
                        })),
                )
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    // A double click keeps a preview tab for good.
                    let act = if event.click_count() >= 2 {
                        Act::KeepTab { pane: pane_id, page: select.clone() }
                    } else {
                        Act::ActivateTab { pane: pane_id, page: select.clone() }
                    };
                    this.run(act, window, cx)
                }))
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, _, window, cx| this.run(Act::ClosePaneTab { pane: pane_id, page: middle.clone() }, window, cx)),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, window, cx| {
                        let items = lines
                            .iter()
                            .map(|line| match line {
                                MenuLine::Divider => MenuItem::Separator,
                                MenuLine::Item { title, action, disabled } => MenuItem::Action {
                                    title: title.to_string(),
                                    glyph: None,
                                    checked: false,
                                    enabled: !disabled,
                                    act: Act::Pane { pane: pane_id, page: menu.clone(), action: *action },
                                },
                            })
                            .collect();
                        this.open_menu(window.mouse_position(), items, cx);
                    }),
                ),
        );
    }
    let button = |id: String, glyph: &'static str| {
        div()
            .id(SharedString::from(id))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(pt(22.0))
            .rounded(pt(5.0))
            .cursor_pointer()
            .hover(|style| style.bg(palette.primary(0.12)))
            .child(icon(glyph).size(pt(12.0)).text_color(palette.secondary()))
    };
    row.child(
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_end()
            .gap(pt(2.0))
            .h_full()
            .px(pt(6.0))
            .bg(well)
            .border_b_1()
            .border_color(rule)
            .child(button(format!("pane-split-right-{pane_id}"), "split-right").on_click(
                cx.listener(move |this, _, window, cx| this.run(Act::SplitPane { pane: pane_id, axis: Axis::Horizontal }, window, cx)),
            ))
            .child(button(format!("pane-split-down-{pane_id}"), "split-down").on_click(
                cx.listener(move |this, _, window, cx| this.run(Act::SplitPane { pane: pane_id, axis: Axis::Vertical }, window, cx)),
            ))
            .when(layout.is_split(), |this| {
                this.child(
                    button(format!("pane-close-{pane_id}"), "x")
                        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::ClosePane(pane_id), window, cx))),
                )
            }),
    )
}

/// The bar across a running thing's page: its faces as big tabs, and where it runs.
fn face_bar(shell: &Shell, pane: &Pane, item: &baboon_core::live::LiveItem, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let pane_id = pane.id;
    let showing = pane.page.clone();
    let mut bar = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(6.0))
        .w_full()
        .h(pt(FACE_BAR))
        .px(pt(12.0))
        .bg(palette.surface.opacity(0.55))
        .border_b_1()
        .border_color(palette.primary(0.1));
    for face in Face::ALL {
        let page = item.page(face);
        let selected = page.as_ref() == Some(&showing);
        let glyph = match face {
            Face::Agent => "bubble",
            Face::Terminal => "terminal",
            Face::Process => "gear",
        };
        let ink = if selected {
            palette.on_accent()
        } else if page.is_some() {
            palette.text()
        } else {
            palette.tertiary()
        };
        let mut tab = div()
            .id(SharedString::from(format!("face-{pane_id}-{}", face.title())))
            .flex()
            .items_center()
            .gap(pt(6.0))
            .h(pt(28.0))
            .px(pt(12.0))
            .rounded(pt(8.0))
            .text_size(pt(13.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(ink)
            .bg(if selected { palette.accent } else { palette.primary(0.06) })
            .child(icon(glyph).size(pt(13.0)).text_color(ink))
            .child(face.title());
        if let Some(page) = page.filter(|_| !selected) {
            let replacing = showing.clone();
            tab = tab.cursor_pointer().hover(|style| style.bg(palette.primary(0.12))).on_click(cx.listener(move |this, _, window, cx| {
                this.run(Act::ShowFace { pane: pane_id, page: page.clone(), replacing: replacing.clone() }, window, cx)
            }));
        }
        bar = bar.child(tab);
    }
    bar.child(div().flex_1()).children(item.servers.iter().take(4).map(|server| super::sidebar::server_chip(palette, server.port))).child(
        div().text_size(pt(12.0)).text_color(palette.secondary()).child(if item.origin == baboon_core::live::Origin::Baboon {
            "In Baboon.sh"
        } else {
            "Elsewhere on this Mac"
        }),
    )
}

fn on_its_way(palette: &Palette, glyph: &'static str, title: &str, message: &str) -> AnyElement {
    empty_state(palette, glyph, title, message, None).size_full().into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn content(
    shell: &Shell,
    target: &Target,
    worktrees: &[Worktree],
    pane: &Pane,
    width: f32,
    height: f32,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let palette = &shell.palette;
    let page = &pane.page;
    if *page == Page::Overview {
        return super::overview::page(shell, target, worktrees, width, cx);
    }
    let title = page_title(&shell.snapshot, worktrees, page);
    let live = live_item(&shell.snapshot, worktrees, page);
    // A running thing's page wears the face bar; what is under it is that much shorter.
    let height = if live.is_some() { height - FACE_BAR } else { height };
    let body = match page {
        Page::Overview => unreachable!("handled above"),
        Page::Agent { .. } => on_its_way(palette, "bubble", &title, "The conversation page is on its way in the Rust app."),
        Page::Terminal { id } => crate::terminal::page(shell, &id.to_string(), width, height, window, cx),
        Page::Output { .. } => on_its_way(palette, "terminal", &title, "What this process prints is on its way in the Rust app."),
        Page::Process { .. } => on_its_way(palette, "gear", &title, "The process page is on its way in the Rust app."),
        Page::Changes { .. } => on_its_way(palette, "brush", "Changes", "The changes view is on its way in the Rust app."),
        Page::File { .. } => on_its_way(palette, "file", &title, "The file viewer is on its way in the Rust app."),
        Page::Graph { .. } => on_its_way(palette, "graph", "Commit Graph", "The commit graph is on its way in the Rust app."),
    };
    match live {
        Some(item) => div()
            .flex()
            .flex_col()
            .size_full()
            .child(face_bar(shell, pane, item, cx))
            .child(div().relative().flex_1().min_h_0().w_full().child(body))
            .into_any_element(),
        None => body,
    }
}

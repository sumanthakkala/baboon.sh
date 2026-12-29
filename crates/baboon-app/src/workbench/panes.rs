//! The detail area: a tree of panes resolved to frames and drawn as one flat list keyed by
//! pane, the dividers over them. Splitting or closing a pane changes its neighbours' frames
//! only. Each pane is an editor group: a strip of tabs, one showing.

use super::sidebar::{live_glyph, provider_mark_live};
use super::{live_item, page_title};
use crate::icons::icon;
use crate::menu::MenuItem;
use crate::pane_drag::{self, PaneDraggable, Part};
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::live::{Face, LiveItem};
use baboon_core::models::Worktree;
use baboon_core::panes::{Axis, Geometry, Layout, MenuLine, Page, Pane, Target};
use baboon_core::windows::Rect;
use gpui::{div, prelude::*, px, AnyElement, Context, Div, FontWeight, Hsla, MouseButton, ScrollHandle, SharedString, Window};
use std::collections::HashMap;

/// A pane's tab strip, in points.
pub const STRIP_HEIGHT: f32 = 34.0;
pub const MINIMUM_PANE: f64 = 180.0;
/// How far either side of a divider a press still takes hold of it.
const GRAB: f32 = 6.0;
const DIVIDER: f64 = 1.0;
/// The bar of faces across a running thing's page.
const FACE_BAR: f32 = crate::controls::HEAD;
/// Under this the faces are as wide as their words, and where the thing runs is left out.
const FACES_WIDE: f32 = 600.0;
/// Under this the faces are their glyphs.
const FACES_NARROW: f32 = 380.0;

pub fn page_glyph(page: &Page) -> &'static str {
    match page {
        Page::Overview => "grid",
        Page::Agent { .. } => "bubble",
        Page::Terminal { .. } | Page::Output { .. } => "terminal",
        Page::Changes { .. } => "diff",
        Page::File { .. } => "file",
        Page::Process { .. } => "gear",
        Page::Graph { .. } => "graph",
    }
}

/// How far in from the right a bar along a pane's foot ends. The pets' paw stands in the
/// window's corner over whatever is there, so a bar that reaches the corner stops short of it.
pub fn foot_inset(shell: &Shell, corner: bool) -> f32 {
    if corner && shell.pets.settings.show_dock {
        56.0
    } else {
        16.0
    }
}

/// The colour a kind of page goes by, on its tab and at its head, whether or not it is showing.
pub fn page_tint(palette: &Palette, page: &Page) -> Hsla {
    match page {
        Page::Overview => palette.accent,
        Page::Changes { .. } => palette.orange(),
        Page::Graph { .. } => palette.purple(),
        _ => palette.secondary(),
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
    // A divider being dragged shows its shares; the layout keeps its own until release.
    let dragging: HashMap<uuid::Uuid, Vec<f64>> = shell.divider_drag.iter().map(|drag| (drag.split, drag.shares.clone())).collect();
    let geometry = Geometry::resolve(&layout.root, Rect::new(0.0, 0.0, width as f64, height as f64), MINIMUM_PANE, DIVIDER, &dragging);
    let mut area = div().relative().size_full();
    for placement in &geometry.panes {
        let rect = &placement.rect;
        let focused = placement.pane.id == layout.focused;
        let id = placement.pane.id;
        let corner = rect.x + rect.width >= width as f64 - 1.0 && rect.y + rect.height >= height as f64 - 1.0;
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
                .map(|this| pane_drag::hears(this, id, Part::Whole, cx))
                .on_drop(cx.listener(move |this, dragged: &pane_drag::Dragged, _, cx| this.pane_dropped(dragged, id, cx)))
                .child(strip(shell, &layout, &placement.pane, worktrees, focused, window, cx))
                .child(
                    pane_drag::hears(div().relative().flex_1().min_h_0().w_full(), id, Part::Body, cx)
                        .child(content(
                            shell,
                            worktrees,
                            &placement.pane,
                            rect.width as f32,
                            rect.height as f32 - STRIP_HEIGHT,
                            corner,
                            window,
                            cx,
                        ))
                        .children(
                            pane_drag::over(shell, id, cx)
                                .and_then(|zone| pane_drag::highlight(palette, zone, rect.width as f32, rect.height as f32 - STRIP_HEIGHT)),
                        ),
                ),
        );
    }
    for divider in &geometry.dividers {
        let rect = &divider.rect;
        let horizontal = divider.axis == Axis::Horizontal;
        let held = shell.divider_drag.as_ref().is_some_and(|drag| drag.split == divider.split && drag.index == divider.index);
        // What is grabbed is wider than what is drawn.
        let (grab_x, grab_y, grab_w, grab_h) = if horizontal {
            (rect.x as f32 - GRAB / 2.0, rect.y as f32, rect.width as f32 + GRAB, rect.height as f32)
        } else {
            (rect.x as f32, rect.y as f32 - GRAB / 2.0, rect.width as f32, rect.height as f32 + GRAB)
        };
        let begin = crate::shell::DividerDrag {
            split: divider.split,
            index: divider.index,
            horizontal,
            start: 0.0,
            from: divider.shares.clone(),
            room: divider.room,
            shares: divider.shares.clone(),
        };
        area = area.child(
            div()
                .id(SharedString::from(format!("divider-{}-{}", divider.split, divider.index)))
                .group("pane-divider")
                .absolute()
                .left(pt(grab_x))
                .top(pt(grab_y))
                .w(pt(grab_w))
                .h(pt(grab_h))
                .map(|this| if horizontal { this.cursor_col_resize() } else { this.cursor_row_resize() })
                .child({
                    let lit = palette.accent.opacity(0.6);
                    div()
                        .absolute()
                        .map(|this| match horizontal {
                            true => this.left(pt(GRAB / 2.0)).top_0().w(pt(rect.width.max(1.0) as f32)).h_full(),
                            false => this.top(pt(GRAB / 2.0)).left_0().h(pt(rect.height.max(1.0) as f32)).w_full(),
                        })
                        .bg(if held { lit } else { palette.primary(0.14) })
                        .group_hover("pane-divider", move |style| style.bg(lit))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        let start = if horizontal { event.position.x } else { event.position.y };
                        this.divider_drag = Some(crate::shell::DividerDrag { start: start.into(), ..begin.clone() });
                        cx.stop_propagation();
                        cx.notify();
                    }),
                ),
        );
    }
    if let Some(drag) = &shell.divider_drag {
        // While a divider is held the whole area follows the pointer, wherever it goes.
        let horizontal = drag.horizontal;
        area = area.child(
            div()
                .absolute()
                .size_full()
                .map(|this| if horizontal { this.cursor_col_resize() } else { this.cursor_row_resize() })
                .on_mouse_move(cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                    if event.pressed_button != Some(MouseButton::Left) {
                        // Let go outside the window: the release never arrived.
                        this.drop_divider(cx);
                        return;
                    }
                    this.drag_divider(if horizontal { event.position.x } else { event.position.y }.into(), cx);
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.drop_divider(cx))),
        );
    }
    // Where each pane was drawn, in the window: the panes come first among the area's children.
    let ids: Vec<uuid::Uuid> = geometry.panes.iter().map(|placement| placement.pane.id).collect();
    let frames = shell.pane_frames.clone();
    area.on_children_prepainted(move |bounds, _, _| {
        *frames.borrow_mut() = ids.iter().copied().zip(bounds.iter().copied()).collect();
    })
}

/// A pane's tabs, drawn as a tab bar: more of them than fit scroll, and the buttons at the end
/// stay where they are.
fn strip(
    shell: &Shell,
    layout: &Layout,
    pane: &Pane,
    worktrees: &[Worktree],
    focused: bool,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> Div {
    let palette = &shell.palette;
    let rule = palette.primary(0.12);
    let pane_id = pane.id;
    let dropping = match pane_drag::over(shell, pane_id, cx) {
        Some(baboon_core::panes::DropZone::Tab(index)) => Some(index),
        _ => None,
    };
    // The tab showing is brought into view when it becomes the one showing, and then left alone.
    let scroll = window.use_keyed_state(SharedString::from(format!("pane-strip-{pane_id}")), cx, |_, _| (ScrollHandle::new(), None));
    let showing = pane.tabs.iter().position(|page| *page == pane.page);
    let scroll = scroll.update(cx, |(handle, seen), _| {
        if *seen != showing {
            *seen = showing;
            if let Some(index) = showing {
                handle.scroll_to_item(index);
            }
        }
        handle.clone()
    });
    let mut row = div()
        .id(SharedString::from(format!("pane-tabs-{pane_id}")))
        .flex()
        .flex_initial()
        .min_w_0()
        .h_full()
        .overflow_x_scroll()
        .track_scroll(&scroll);
    for (index, page) in pane.tabs.iter().enumerate() {
        let selected = *page == pane.page;
        let preview = pane.preview.as_ref() == Some(page);
        let ink = if selected { palette.text() } else { palette.secondary() };
        let title = page_title(&shell.snapshot, worktrees, page);
        let glyph: AnyElement = match live_item(&shell.snapshot, worktrees, page) {
            Some(item) if matches!(page, Page::Agent { .. }) => live_glyph(palette, &shell.motion, item, 11.5),
            // A file's tab wears the file's own icon when the theme has one.
            _ if matches!(page, Page::File { path } if shell.file_icons.as_ref().is_some_and(|icons| icons.picture(path.rsplit('/').next().unwrap_or(path), false, false).is_some())) =>
            {
                let Page::File { path } = page else { unreachable!() };
                crate::files::entry_icon(shell, path.rsplit('/').next().unwrap_or(path), false, false, 11.5, false)
            }
            _ => icon(page_glyph(page)).size(pt(13.0)).text_color(page_tint(palette, page)).into_any_element(),
        };
        let (select, close, middle, menu) = (page.clone(), page.clone(), page.clone(), page.clone());
        let lines = layout.tab_menu(page, pane_id);
        // The Finder's lines, under the layout's: where the tab's file or folder is, and its
        // path from the repository's root when it is inside one.
        let finder = super::tab_path(&shell.snapshot, worktrees, page).map(|path| {
            let root =
                super::tab_worktree(&shell.snapshot, worktrees, page).map(|worktree| worktree.path.clone()).filter(|root| *root != path);
            crate::pod_menu::finder(&path, root.as_deref())
        });
        let detail = super::tab_detail(&shell.snapshot, worktrees, page, &pane.tabs);
        let help = match super::tab_path(&shell.snapshot, worktrees, page) {
            Some(path) => format!("{title}\n{path}"),
            None => title.clone(),
        };
        // A file typed into and not saved wears the editor's dot, where its × comes up.
        let unsaved = matches!(page, Page::File { path } if shell.files.edits.is_dirty(path));
        row = row.child(
            div()
                .id(SharedString::from(format!("pane-tab-{pane_id}-{index}")))
                .pane_draggable(palette, pane_drag::Dragged::tab(page.clone(), pane_id, title.clone()))
                .map(|this| pane_drag::hears(this, pane_id, Part::Tab(index), cx))
                .when(dropping == Some(index), |this| this.child(pane_drag::insertion_bar(palette)))
                .group("pane-tab")
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(6.0))
                .h_full()
                .pl(pt(11.0))
                .pr(pt(5.0))
                .text_size(pt(12.5))
                .text_color(ink)
                .font_weight(if selected { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                .when(preview, |this| this.italic())
                .cursor_pointer()
                .border_r_1()
                .border_color(rule)
                .when(selected, |this| {
                    // The accent says which pane the keys go to; another pane's tab is only marked.
                    let (thick, tint) = if focused { (2.0, palette.accent) } else { (1.0, palette.primary(0.22)) };
                    this.bg(palette.primary(0.035)).child(div().absolute().top_0().left_0().right_0().h(px(thick)).bg(tint))
                })
                .border_b_1()
                .when(selected, |this| this.border_color(gpui::transparent_black()).border_r_1())
                .when(!selected, |this| {
                    // Lit inside its edges, clear of the strip's.
                    let lit = palette.primary(0.07);
                    this.child(
                        div()
                            .absolute()
                            .top(pt(4.0))
                            .bottom(pt(4.0))
                            .left(pt(4.0))
                            .right(pt(4.0))
                            .rounded(pt(6.0))
                            .group_hover("pane-tab", move |style| style.bg(lit)),
                    )
                })
                .child(glyph)
                .child(div().max_w(pt(200.0)).truncate().child(title))
                .children(detail.map(|detail| {
                    div().flex_none().max_w(pt(120.0)).truncate().text_size(pt(11.0)).text_color(palette.tertiary()).child(detail)
                }))
                .child(
                    div()
                        .id(SharedString::from(format!("pane-tab-close-{pane_id}-{index}")))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .relative()
                        .size(pt(18.0))
                        .rounded(pt(4.0))
                        .hover(|style| style.bg(palette.primary(0.14)))
                        .child(
                            icon("x")
                                .size(pt(9.0))
                                .text_color(palette.secondary())
                                .opacity(if selected && !unsaved { 1.0 } else { 0.0 })
                                .group_hover("pane-tab", |style| style.opacity(1.0)),
                        )
                        .when(unsaved, |this| {
                            this.child(
                                div()
                                    .absolute()
                                    .top(pt(5.5))
                                    .left(pt(5.5))
                                    .size(pt(7.0))
                                    .rounded_full()
                                    .bg(palette.accent)
                                    .group_hover("pane-tab", |style| style.opacity(0.0)),
                            )
                        })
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
                        let mut items: Vec<MenuItem> = lines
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
                        if let Some(finder) = &finder {
                            items.push(MenuItem::Separator);
                            items.extend(finder.iter().cloned());
                        }
                        this.open_menu(window.mouse_position(), items, cx);
                    }),
                )
                .tip(palette, help),
        );
    }
    let button = |id: String, glyph: &'static str, help: &'static str| {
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
            .tip(palette, help)
    };
    let count = pane.tabs.len();
    let bar = div().relative().flex().flex_none().w_full().h(pt(STRIP_HEIGHT)).when(dropping.is_some(), |this| {
        // The whole strip takes the drop; the bar in it says where among the tabs.
        this.bg(palette.accent.opacity(0.1))
    });
    bar.child(row).child(
        pane_drag::hears(div(), pane_id, Part::StripEnd(count), cx)
            .relative()
            .when(dropping == Some(count), |this| this.child(pane_drag::insertion_bar(palette)))
            .flex()
            .flex_grow_1()
            .flex_shrink_0()
            .items_center()
            .justify_end()
            .gap(pt(2.0))
            .h_full()
            .px(pt(6.0))
            .border_b_1()
            .border_color(rule)
            .child(button(format!("pane-split-right-{pane_id}"), "split-right", "Split this pane, side by side").on_click(
                cx.listener(move |this, _, window, cx| this.run(Act::SplitPane { pane: pane_id, axis: Axis::Horizontal }, window, cx)),
            ))
            .child(button(format!("pane-split-down-{pane_id}"), "split-down", "Split this pane, one above the other").on_click(
                cx.listener(move |this, _, window, cx| this.run(Act::SplitPane { pane: pane_id, axis: Axis::Vertical }, window, cx)),
            ))
            .when(layout.is_split(), |this| {
                this.child(
                    button(format!("pane-close-{pane_id}"), "x", "Close this pane and its tabs")
                        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::ClosePane(pane_id), window, cx))),
                )
            }),
    )
}

/// What a face is called on its tab. The process behind a terminal is the shell it runs.
pub fn face_title(item: &LiveItem, face: Face) -> &'static str {
    match face {
        Face::Agent => "Agent",
        Face::Terminal => "Terminal",
        Face::Process if item.terminal.is_some() || item.process.as_ref().is_some_and(|process| process.is_shell()) => "Shell",
        Face::Process => "Process",
    }
}

/// What a face shows, or why there is none to show.
fn face_help(item: &LiveItem, face: Face, there: bool) -> &'static str {
    match (face, there) {
        (Face::Agent, true) => "The conversation: what was asked, what the agent said and did, and a box to type to it",
        (Face::Agent, false) if item.terminal.is_some() => "No agent is running in this terminal",
        (Face::Agent, false) => "No agent session belongs to this process",
        (Face::Terminal, true) if item.terminal.is_none() => "What it prints, live, when its output goes to a file: read-only",
        (Face::Terminal, true) => "The terminal this runs in, inside Baboon.sh",
        (Face::Terminal, false) => "This runs in another window; only a terminal opened in Baboon.sh shows here",
        (Face::Process, true) => "The process: its command, folder, ports and what it started; stop it from here",
        (Face::Process, false) => "Its process is not in the worktree right now",
    }
}

/// The bar across a running thing's page: its faces as big tabs, and where it runs. A face it
/// does not have is dimmed, in its place.
fn face_bar(shell: &Shell, pane: &Pane, item: &LiveItem, width: f32, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let pane_id = pane.id;
    let showing = pane.page.clone();
    let mut bar = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(8.0))
        .w_full()
        .h(pt(FACE_BAR))
        .px(pt(12.0))
        .overflow_hidden()
        .bg(palette.surface.opacity(0.55))
        .border_b_1()
        .border_color(palette.primary(0.1));
    for face in Face::ALL {
        let page = item.page(face);
        let selected = page.as_ref() == Some(&showing);
        let there = page.is_some();
        let ink = if selected { palette.text() } else { palette.secondary() };
        let glyph: AnyElement = match (face, &item.session) {
            (Face::Agent, Some(session)) => provider_mark_live(session.provider, 14.0, item.is_working(), &shell.motion).into_any_element(),
            (Face::Agent, None) => icon("bubble").size(pt(13.0)).text_color(ink).into_any_element(),
            (Face::Terminal, _) => icon("terminal").size(pt(13.0)).text_color(ink).into_any_element(),
            (Face::Process, _) if face_title(item, face) == "Shell" => icon("gear").size(pt(13.0)).text_color(ink).into_any_element(),
            (Face::Process, _) => icon("gear").size(pt(13.0)).text_color(ink).into_any_element(),
        };
        let mut tab = div()
            .id(SharedString::from(format!("face-{pane_id}-{}", face.title())))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(pt(7.0))
            .h(pt(32.0))
            .px(pt(if width < FACES_NARROW { 10.0 } else { 16.0 }))
            .when(width >= FACES_WIDE, |this| this.min_w(pt(132.0)))
            .rounded(pt(9.0))
            .border_1()
            .text_size(pt(12.5))
            .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
            .text_color(ink)
            .map(|this| match selected {
                true => this.bg(crate::controls::selection(palette)).border_color(crate::controls::selection_edge(palette)),
                false => this.border_color(palette.primary(0.1)),
            })
            .when(!there, |this| this.opacity(0.45))
            .child(glyph)
            .when(width >= FACES_NARROW, |this| this.child(face_title(item, face)))
            .tip(palette, face_help(item, face, there));
        if let Some(page) = page.filter(|_| !selected) {
            let replacing = showing.clone();
            tab = tab.cursor_pointer().hover(|style| style.bg(palette.primary(0.07))).on_click(cx.listener(move |this, _, window, cx| {
                this.run(Act::ShowFace { pane: pane_id, page: page.clone(), replacing: replacing.clone() }, window, cx)
            }));
        }
        bar = bar.child(tab);
    }
    bar.child(div().flex_1())
        .children(
            item.servers.iter().take(4).map(|server| super::sidebar::server_chip(palette, &format!("pane-{pane_id}"), server.port, cx)),
        )
        .children((item.servers.len() > 4).then(|| super::sidebar::more_ports(palette, item.servers.len() - 4)))
        .when(width >= FACES_WIDE, |this| {
            this.child(div().flex_none().text_size(pt(12.0)).text_color(palette.secondary()).child(baboon_core::say::said(
                if item.origin == baboon_core::live::Origin::Baboon { "In Baboon.sh" } else { "Elsewhere on this Mac" },
            )))
        })
}

#[allow(clippy::too_many_arguments)]
fn content(
    shell: &Shell,
    worktrees: &[Worktree],
    pane: &Pane,
    width: f32,
    height: f32,
    corner: bool,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let page = &pane.page;
    if *page == Page::Overview {
        return super::overview::page(shell, worktrees, width, cx);
    }
    let live = live_item(&shell.snapshot, worktrees, page);
    // A running thing's page wears the face bar; what is under it is that much shorter.
    let height = if live.is_some() { height - FACE_BAR } else { height };
    let body = match page {
        Page::Overview => unreachable!("handled above"),
        Page::Agent { id } => crate::conversation::page(shell, id, worktrees, width, corner, cx),
        Page::Terminal { id } => crate::terminal::page(shell, &id.to_string(), worktrees, width, height, corner, window, cx),
        Page::Output { pid } => crate::process::output_page(shell, *pid, worktrees, width, height, window, cx),
        Page::Process { pid } => crate::process::page(shell, *pid, worktrees, cx),
        Page::Changes { path } => crate::changes::page(shell, path, worktrees, width, cx),
        Page::File { path } => crate::files::page(shell, path, worktrees, width, cx),
        Page::Graph { path } => crate::graph::page(shell, path, worktrees, width, height, cx),
    };
    match live {
        Some(item) => div()
            .flex()
            .flex_col()
            .size_full()
            .child(face_bar(shell, pane, item, width, cx))
            .child(div().relative().flex_1().min_h_0().w_full().child(body))
            .into_any_element(),
        None => body,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use baboon_core::live::Origin;
    use baboon_core::process::WorktreeProcess;

    fn running(name: &str) -> LiveItem {
        LiveItem {
            id: "p:1".into(),
            origin: Origin::Elsewhere,
            terminal: None,
            session: None,
            process: Some(WorktreeProcess {
                pid: 1,
                parent_pid: 0,
                name: name.into(),
                executable: String::new(),
                arguments: Vec::new(),
                cwd: "/w/api".into(),
                started_at: 0.0,
                listening_ports: Vec::new(),
            }),
            servers: Vec::new(),
            children: Vec::new(),
        }
    }

    #[test]
    fn a_process_that_is_a_shell_is_called_one() {
        assert_eq!(face_title(&running("zsh"), Face::Process), "Shell");
        assert_eq!(face_title(&running("node"), Face::Process), "Process");
    }

    #[test]
    fn a_kind_of_page_keeps_its_colour_and_no_two_with_one_share_it() {
        let palette = Palette::standard();
        let path = "/w/api".to_string();
        let tints = [Page::Overview, Page::Changes { path: path.clone() }, Page::Graph { path: path.clone() }, Page::File { path }]
            .map(|page| page_tint(&palette, &page));
        for (index, tint) in tints.iter().enumerate() {
            assert!(!tints[index + 1..].contains(tint), "{index}");
        }
    }
}

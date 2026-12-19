//! The strip under the top bar: **All** (the main pages), then a tab per pod or worktree
//! opened in the Workbench, from any project. It is drawn as a tab bar: a shallow well with a
//! rule along its foot, the tab showing cut out of it with the accent along its top.

use crate::columns::DraggedTab;
use crate::icons::icon;
use crate::shell::{Act, Shell};
use crate::theme::pt;
use baboon_core::panes::Target;
use gpui::{div, prelude::*, px, Context, Div, FontWeight, MouseButton, SharedString};

pub const HEIGHT: f32 = 32.0;

pub fn strip(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let well = palette.primary(if palette.dark { 0.05 } else { 0.045 });
    let rule = palette.primary(0.12);
    let active = shell.selection.workbench.clone();

    let tab = |id: SharedString, glyph: &'static str, title: String, selected: bool, dashed: bool| {
        let ink = if selected { palette.text() } else { palette.secondary() };
        div()
            .id(id)
            .group("tab")
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(6.0))
            .h_full()
            .pl(pt(12.0))
            .pr(pt(8.0))
            .max_w(pt(260.0))
            .text_size(pt(12.5))
            .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
            .text_color(ink)
            .cursor_pointer()
            .rounded_t(pt(7.0))
            .when(selected, |this| {
                // Cut out of the well: no ground of its own, a hairline round its shoulders, the
                // accent along its top, and the rule stops at its sides.
                this.border_l_1()
                    .border_r_1()
                    .border_color(rule)
                    .child(div().absolute().top_0().left_0().right_0().h(px(2.0)).rounded_t(pt(7.0)).bg(palette.accent))
            })
            .when(!selected, |this| this.bg(well).border_b_1().border_color(rule).hover(|style| style.bg(palette.primary(0.1))))
            .when(dashed, |this| this.border_dashed())
            .child(icon(glyph).size(pt(12.0)).text_color(if selected { palette.accent } else { ink }))
            .child(div().truncate().child(title))
    };

    let mut row = div().flex().flex_none().w_full().h(pt(HEIGHT)).child(div().w(pt(8.0)).h_full().bg(well).border_b_1().border_color(rule));
    row = row.child(
        tab("tab-all".into(), "grid", "All".into(), active.is_none(), false)
            .pr(pt(12.0))
            .on_click(cx.listener(|this, _, window, cx| this.run(Act::ShowAll, window, cx))),
    );
    let dropping = shell.tab_drop.filter(|_| cx.has_active_drag());
    let count = shell.selection.open.len();
    let label = std::rc::Rc::new(crate::pane_drag::label(palette));
    // A tab dragged along the strip: before a tab over its leading half, after it over the other.
    let hears = |element: gpui::Stateful<Div>, index: Option<usize>, cx: &mut Context<Shell>| {
        element
            .on_drag_move::<DraggedTab>(cx.listener(move |this, event: &gpui::DragMoveEvent<DraggedTab>, _, cx| {
                let next = match (crate::columns::half(event.bounds, event.event.position), index) {
                    (Some(leading), Some(index)) => Some(if leading { index } else { index + 1 }),
                    (Some(_), None) => Some(count),
                    // Each part of the strip speaks for itself; the well past the last tab is
                    // as tall as the strip, and clears the mark once the pointer is above or
                    // below it.
                    (None, None) if event.event.position.y < event.bounds.top() || event.event.position.y >= event.bounds.bottom() => None,
                    (None, _) => return,
                };
                if this.tab_drop != next {
                    this.tab_drop = next;
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|this, dragged: &DraggedTab, window, cx| {
                if let Some(slot) = this.tab_drop.take() {
                    let target = dragged.target.clone();
                    this.run(Act::Column(crate::columns::ColumnAct::MoveTab { target, slot }), window, cx);
                }
            }))
    };
    for (index, target) in shell.selection.open.iter().enumerate() {
        let selected = active.as_ref() == Some(target);
        let (glyph, dashed) = match target {
            Target::Pod { .. } => ("box", false),
            Target::Worktree { .. } => ("branch", true),
            Target::Space { .. } => ("cave", false),
        };
        let (select, close, middle, side) = (target.clone(), target.clone(), target.clone(), target.clone());
        let title = shell.tab_title(target);
        // A tab not in front says so when an agent in it wants the user.
        let marked = !selected
            && !shell.snapshot.attention.is_empty()
            && shell.wants_attention(crate::workbench::worktrees(&shell.snapshot, target).iter().map(|worktree| &worktree.path));
        let dragged = DraggedTab { target: target.clone(), title: title.clone(), glyph };
        let make = label.clone();
        row = row.child(
            hears(
                tab(SharedString::from(format!("tab-{index}")), glyph, title, selected, dashed)
                    .when(marked, |this| this.child(crate::alerts::mark(palette))),
                Some(index),
                cx,
            )
            .on_drag(dragged, move |dragged: &DraggedTab, _, _, cx| make(&dragged.title, dragged.glyph, cx))
            .when(dropping == Some(index), |this| this.child(crate::pane_drag::insertion_bar(palette)))
            .on_click(cx.listener(move |this, _, window, cx| this.run(Act::SelectTab(select.clone()), window, cx)))
            // A middle click closes a tab, as in a browser.
            .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, window, cx| this.run(Act::CloseTab(middle.clone()), window, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    let content = baboon_core::window::ColumnContent::Workbench(side.clone());
                    let mut items = Vec::new();
                    if this.selection.can_open_to_side(&content) || !this.selection.open.contains(&side) {
                        items.push(crate::menu::MenuItem::action(
                            "Open to the Side",
                            Act::Column(crate::columns::ColumnAct::OpenToSide(content)),
                        ));
                        items.push(crate::menu::MenuItem::Separator);
                    }
                    items.push(crate::menu::MenuItem::action("Close Tab", Act::CloseTab(side.clone())));
                    this.open_menu(window.mouse_position(), items, cx);
                }),
            )
            .child(
                div()
                    .id(SharedString::from(format!("tab-close-{index}")))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(pt(16.0))
                    .rounded(pt(4.0))
                    .hover(|style| style.bg(palette.primary(0.14)))
                    .child(icon("x").size(pt(9.0)).text_color(palette.secondary()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.run(Act::CloseTab(close.clone()), window, cx)
                    })),
            ),
        );
    }
    // The well runs on to the window's edge, so the rule along its foot is never cut short.
    row.child(
        hears(div().id("tab-strip-end"), None, cx)
            .relative()
            .flex_1()
            .h_full()
            .bg(well)
            .border_b_1()
            .border_color(rule)
            .when(dropping == Some(count), |this| this.child(crate::pane_drag::insertion_bar(palette))),
    )
}

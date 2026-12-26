//! The window split into columns side by side: each a main page or a tab of the strip, with a
//! slim head — what it shows, a menu to show something else there, split, close — and a
//! hairline between two columns that drags to share the width. The focused column's head
//! carries the accent; a press anywhere in another column focuses it before the press is
//! handled, so every action keeps acting on the one selection.
//!
//! The model is the core's (`baboon_core::window`): the focused column's content *is* the
//! selection, every other column's is in `columns`. Fewer than two columns is no split, and
//! the window is exactly as before.

use crate::icons::icon;
use crate::menu::MenuItem;
use crate::shell::{Act, Shell};
use crate::theme::pt;
use baboon_core::panes::Target;
use baboon_core::window::{ColumnContent, MainView};
use gpui::{div, prelude::*, px, AnyElement, Context, Div, FontWeight, MouseButton, SharedString, Window};
use uuid::Uuid;

/// A column's head, in points.
pub const HEAD: f32 = 28.0;
/// No column is dragged narrower than this.
pub const MINIMUM: f32 = 340.0;
const DIVIDER: f32 = 1.0;

#[derive(Clone, Debug, PartialEq)]
pub enum ColumnAct {
    /// Opens a page or a tab in a new column to the right of the focused one.
    OpenToSide(ColumnContent),
    Close(Uuid),
    /// Back to one column: this one.
    CloseOthers(Uuid),
    /// Shows something else in a column.
    Show {
        column: Uuid,
        content: ColumnContent,
    },
    /// The split button: the first page or tab not on screen, in a new column beside this one.
    Split(Uuid),
    /// A strip tab let go over the window: beside that column (or what the unsplit window
    /// shows), on the half it was over.
    Drop {
        target: Target,
        beside: Option<Uuid>,
        leading: bool,
    },
    /// A strip tab let go on the strip: it moves to that slot.
    MoveTab {
        target: Target,
        slot: usize,
    },
}

/// A tab of the strip, dragged: along the strip it moves, down into the window it opens beside
/// what is there.
#[derive(Clone, Debug, PartialEq)]
pub struct DraggedTab {
    pub target: Target,
    pub title: String,
    pub glyph: &'static str,
}

/// Where a tab ends up when let go at a slot of the strip (the count of tabs before the gap):
/// its index once it has been taken out of where it was.
pub fn slot_index(from: usize, slot: usize) -> usize {
    if from < slot {
        slot - 1
    } else {
        slot
    }
}

/// The half of an area a point is over: whether it is the leading one, or `None` outside.
pub fn half(bounds: gpui::Bounds<gpui::Pixels>, at: gpui::Point<gpui::Pixels>) -> Option<bool> {
    bounds.contains(&at).then(|| at.x < bounds.origin.x + bounds.size.width / 2.0)
}

/// Makes a column, or the unsplit window's page, hear a strip tab dragged over it.
pub fn hears_tab<E: gpui::InteractiveElement>(element: E, column: Option<Uuid>, split: bool, cx: &mut Context<Shell>) -> E {
    element.on_drag_move::<DraggedTab>(cx.listener(move |this, event: &gpui::DragMoveEvent<DraggedTab>, _, cx| {
        let target = event.drag(cx).target.clone();
        let over = half(event.bounds, event.event.position);
        let next = match over {
            // The window's page hears every move; split, its columns answer for themselves.
            Some(_) if column.is_none() && split => return,
            Some(leading) if this.selection.can_open_to_side(&ColumnContent::Workbench(target)) => Some((column, leading)),
            Some(_) => None,
            None if column.is_none() || this.column_drop.is_some_and(|(over, _)| over == column) => None,
            None => return,
        };
        if this.column_drop != next {
            this.column_drop = next;
            cx.notify();
        }
    }))
}

/// The half a dropped tab would take, in the accent.
pub fn drop_highlight(shell: &Shell, column: Option<Uuid>, cx: &gpui::App) -> Option<Div> {
    let (over, leading) = shell.column_drop.filter(|_| cx.has_active_drag())?;
    if over != column {
        return None;
    }
    let palette = &shell.palette;
    Some(
        div()
            .absolute()
            .top(pt(4.0))
            .bottom(pt(4.0))
            .map(|this| if leading { this.left(pt(4.0)).right(gpui::relative(0.5)) } else { this.left(gpui::relative(0.5)).right(pt(4.0)) })
            .rounded(pt(8.0))
            .bg(palette.accent.opacity(0.16))
            .border_1()
            .border_color(palette.accent.opacity(0.75)),
    )
}

/// A divider between two columns, held: the widths under the pointer, written on release.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnDrag {
    pub index: usize,
    /// Where the press was, in window pixels.
    pub start: f32,
    pub from: Vec<f32>,
    pub widths: Vec<f32>,
}

/// The columns' widths from their weights.
pub fn widths(weights: &[f64], total: f32) -> Vec<f32> {
    let sum = weights.iter().sum::<f64>().max(0.0001);
    weights.iter().map(|weight| (f64::from(total) * weight / sum).max(0.0) as f32).collect()
}

/// The widths with the divider after `index` moved by `by`: the two columns beside it share
/// what they had, neither below the minimum. `None` when there is no room to move at all.
pub fn dragged(base: &[f32], index: usize, by: f32) -> Option<Vec<f32>> {
    let pair = base.get(index)? + base.get(index + 1)?;
    if pair <= 2.0 * MINIMUM {
        return None;
    }
    let left = (base[index] + by).clamp(MINIMUM, pair - MINIMUM);
    let mut next = base.to_vec();
    next[index] = left;
    next[index + 1] = pair - left;
    Some(next)
}

impl Shell {
    /// The first page or tab not on screen, for the split button.
    fn next_column_content(&self) -> Option<ColumnContent> {
        let shown = self.selection.contents();
        let tabs = self.selection.open.iter().cloned().map(ColumnContent::Workbench);
        let pages = self.selection.available.iter().filter(|view| **view != MainView::DockedApps).copied().map(ColumnContent::Main);
        tabs.chain(pages).find(|content| !shown.contains(content))
    }

    pub fn column_act(&mut self, act: ColumnAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            ColumnAct::OpenToSide(content) => {
                self.selection.open_to_side(&content, None, false);
                self.keep_selection();
                self.column_shown(window, cx);
            }
            ColumnAct::Close(id) => {
                self.selection.close_column(id);
                self.keep_selection();
            }
            ColumnAct::CloseOthers(id) => {
                self.selection.focus_column(id);
                self.selection.close_other_columns();
                self.keep_selection();
            }
            ColumnAct::Show { column, content } => {
                self.selection.focus_column(column);
                match content {
                    ColumnContent::Main(view) => self.run(Act::ShowMainView(view), window, cx),
                    ColumnContent::Workbench(target) => self.run(Act::SelectTab(target), window, cx),
                }
            }
            ColumnAct::Drop { target, beside, leading } => {
                let content = ColumnContent::Workbench(target);
                if self.selection.can_open_to_side(&content) {
                    self.selection.open_to_side(&content, beside, leading);
                    self.keep_selection();
                    self.column_shown(window, cx);
                }
            }
            ColumnAct::MoveTab { target, slot } => {
                if let Some(from) = self.selection.open.iter().position(|tab| *tab == target) {
                    let index = slot_index(from, slot);
                    if index != from {
                        self.selection.move_tab(&target, index);
                        self.keep_selection();
                    }
                }
            }
            ColumnAct::Split(id) => {
                if let Some(content) = self.next_column_content() {
                    self.selection.focus_column(id);
                    self.selection.open_to_side(&content, Some(id), false);
                    self.keep_selection();
                    self.column_shown(window, cx);
                }
            }
        }
        cx.notify();
    }

    /// What a new column shows is read as it would be had it been picked in the bar.
    fn column_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selection.workbench.is_none() {
            self.page_shown(self.selection.main_view, window, cx);
        }
    }

    /// A press in a column that is not the focused one: it is, from now.
    pub fn focus_column(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if self.selection.focused_column != Some(id) && self.selection.columns.iter().any(|column| column.id == id) {
            self.selection.focus_column(id);
            self.keep_selection();
            cx.notify();
        }
    }

    pub fn drag_column(&mut self, position: f32, cx: &mut Context<Self>) {
        let zoom = (self.snapshot.zoom as f32).max(0.1);
        let Some(drag) = self.column_drag.as_mut() else { return };
        let Some(widths) = dragged(&drag.from, drag.index, (position - drag.start) / zoom) else { return };
        if widths != drag.widths {
            drag.widths = widths;
            cx.notify();
        }
    }

    /// The divider was let go: the widths under the pointer become the columns' weights —
    /// only their ratios count.
    pub fn drop_column(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.column_drag.take() else { return };
        if drag.widths != drag.from {
            let weights: Vec<f64> = drag.widths.iter().map(|width| f64::from(*width)).collect();
            self.selection.set_column_weights(&weights);
            self.keep_selection();
        }
        cx.notify();
    }
}

fn glyph(content: &ColumnContent) -> &'static str {
    match content {
        ColumnContent::Main(_) => "grid",
        ColumnContent::Workbench(Target::Pod { .. }) => "box",
        ColumnContent::Workbench(Target::Space { .. }) => "cave",
        ColumnContent::Workbench(Target::Worktree { .. }) => "branch",
    }
}

fn title(shell: &Shell, content: &ColumnContent) -> String {
    match content {
        ColumnContent::Main(view) => view.title().to_string(),
        ColumnContent::Workbench(target) => shell.tab_title(target),
    }
}

fn small_button(shell: &Shell, id: String, glyph: &'static str, size: f32, enabled: bool) -> gpui::Stateful<Div> {
    let palette = &shell.palette;
    div()
        .id(SharedString::from(id))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(pt(20.0))
        .rounded(pt(4.0))
        .when(enabled, |this| this.cursor_pointer().hover(|style| style.bg(palette.primary(0.12))))
        .child(icon(glyph).size(pt(size)).text_color(palette.secondary().opacity(if enabled { 1.0 } else { 0.4 })))
}

fn head(shell: &Shell, id: Uuid, content: &ColumnContent, focused: bool, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let can_split = shell.next_column_content().is_some();
    let showing = content.clone();
    div()
        .id(SharedString::from(format!("column-head-{id}")))
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(6.0))
        .w_full()
        .h(pt(HEAD))
        .pl(pt(12.0))
        .pr(pt(6.0))
        .bg(if focused { palette.accent.opacity(0.08) } else { palette.primary(0.03) })
        .border_b_1()
        .border_color(palette.primary(0.12))
        .when(focused, |this| this.child(div().absolute().top_0().left_0().right_0().h(px(2.0)).bg(palette.accent)))
        .child(icon(glyph(content)).flex_none().size(pt(13.0)).text_color(if focused { palette.accent } else { palette.secondary() }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(pt(12.5))
                .font_weight(if focused { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                .text_color(if focused { palette.text() } else { palette.secondary() })
                .child(title(shell, content)),
        )
        // Every page and tab, to show here; one shown in another column moves the focus there.
        .child(small_button(shell, format!("column-show-{id}"), "chevron-down", 9.0, true).on_click(cx.listener(
            move |this, _, window, cx| {
                cx.stop_propagation();
                let entry = |this: &Shell, content: ColumnContent| {
                    MenuItem::checked(title(this, &content), content == showing, Act::Column(ColumnAct::Show { column: id, content }))
                };
                let mut items: Vec<MenuItem> = this
                    .selection
                    .available
                    .iter()
                    .filter(|view| **view != MainView::DockedApps)
                    .map(|view| entry(this, ColumnContent::Main(*view)))
                    .collect();
                if !this.selection.open.is_empty() {
                    items.push(MenuItem::Separator);
                }
                items.extend(this.selection.open.iter().map(|target| entry(this, ColumnContent::Workbench(target.clone()))));
                this.open_menu(window.mouse_position(), items, cx);
            },
        )))
        .child(small_button(shell, format!("column-split-{id}"), "split-right", 11.0, can_split).on_click(cx.listener(
            move |this, _, window, cx| {
                cx.stop_propagation();
                this.run(Act::Column(ColumnAct::Split(id)), window, cx)
            },
        )))
        .child(small_button(shell, format!("column-close-{id}"), "x", 8.5, true).on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.run(Act::Column(ColumnAct::Close(id)), window, cx)
        })))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, window, cx| {
                let items = vec![
                    MenuItem::action("Close Column", Act::Column(ColumnAct::Close(id))),
                    MenuItem::action("Close Other Columns", Act::Column(ColumnAct::CloseOthers(id))),
                ];
                this.open_menu(window.mouse_position(), items, cx);
            }),
        )
        .into_any_element()
}

/// The columns, left to right, with the dividers between them.
pub fn view(shell: &Shell, window: &mut Window, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let zoom = (shell.snapshot.zoom as f32).max(0.1);
    let viewport = window.viewport_size();
    let columns = shell.selection.columns.clone();
    let total = f32::from(viewport.width) / zoom - DIVIDER * columns.len().saturating_sub(1) as f32;
    let height = f32::from(viewport.height) / zoom - crate::topbar::HEIGHT - crate::tabstrip::HEIGHT - HEAD - 1.0;
    let weights: Vec<f64> = columns.iter().map(|column| column.weight).collect();
    let resolved = widths(&weights, total);
    // A divider being dragged shows its widths; the columns keep their weights until release.
    let shown =
        shell.column_drag.as_ref().filter(|drag| drag.widths.len() == columns.len()).map_or(resolved.clone(), |drag| drag.widths.clone());
    let mut row = div().relative().flex().size_full().overflow_hidden();
    for (index, column) in columns.iter().enumerate() {
        let id = column.id;
        let content = shell.selection.content_of(column);
        let focused = Some(id) == shell.selection.focused_column;
        let width = shown[index];
        let body: AnyElement = match &content {
            ColumnContent::Main(view) => {
                shell.page_width.set(Some(width));
                let page = shell.main_page(*view, window, cx);
                shell.page_width.set(None);
                page
            }
            ColumnContent::Workbench(target) => crate::workbench::page(shell, target, width, height, window, cx).into_any_element(),
        };
        row = row.child(
            div()
                // Each column names its own elements: two tabs side by side draw the same rows.
                .id(SharedString::from(format!("column-{id}")))
                .flex()
                .flex_col()
                .flex_none()
                .w(pt(width))
                .h_full()
                .overflow_hidden()
                // A press anywhere in the column focuses it first, whatever the press is for.
                .capture_any_mouse_down(cx.listener(move |this, _, _, cx| this.focus_column(id, cx)))
                .map(|this| hears_tab(this, Some(id), true, cx))
                .relative()
                .child(head(shell, id, &content, focused, cx))
                .child(div().flex_1().min_h_0().w_full().overflow_hidden().child(body))
                .children(drop_highlight(shell, Some(id), cx)),
        );
        if index + 1 < columns.len() {
            let held = shell.column_drag.as_ref().is_some_and(|drag| drag.index == index);
            let from = shown.clone();
            row = row.child(
                div().relative().flex_none().w(pt(DIVIDER)).h_full().bg(palette.primary(if held { 0.35 } else { 0.15 })).child(
                    // A band around the hairline answers the pointer.
                    div()
                        .id(SharedString::from(format!("column-divider-{index}")))
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(pt(-4.0))
                        .w(pt(9.0))
                        .cursor_col_resize()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.column_drag =
                                    Some(ColumnDrag { index, start: event.position.x.into(), from: from.clone(), widths: from.clone() });
                                cx.notify();
                            }),
                        ),
                ),
            );
        }
    }
    if shell.column_drag.is_some() {
        // While a divider is held the whole window follows the pointer, wherever it goes.
        row = row.child(
            div()
                .absolute()
                .size_full()
                .cursor_col_resize()
                .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                    if event.pressed_button != Some(MouseButton::Left) {
                        // Let go outside the window: the release never arrived.
                        this.drop_column(cx);
                        return;
                    }
                    this.drag_column(event.position.x.into(), cx);
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.drop_column(cx))),
        );
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_follow_the_weights_and_a_drag_shares_two_columns_width() {
        assert_eq!(widths(&[1.0, 1.0, 2.0], 1200.0), [300.0, 300.0, 600.0]);
        // Widths are weights too: only their ratios count.
        assert_eq!(widths(&[500.0, 700.0], 600.0), [250.0, 350.0]);
        let base = [500.0, 700.0, 400.0];
        assert_eq!(dragged(&base, 0, 60.0), Some(vec![560.0, 640.0, 400.0]));
        // Neither side goes below the minimum, and the third column never moves.
        assert_eq!(dragged(&base, 0, -400.0), Some(vec![MINIMUM, 1200.0 - MINIMUM, 400.0]));
        assert_eq!(dragged(&base, 1, 900.0), Some(vec![500.0, 1100.0 - MINIMUM, MINIMUM]));
        // Two columns with no room between them do not move at all.
        assert_eq!(dragged(&[340.0, 300.0], 0, 20.0), None);
        assert_eq!(dragged(&base, 2, 20.0), None);
    }
}

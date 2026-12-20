//! Dragging a page into a pane: a tab from a pane's strip, or a row of the sidebar (a file,
//! a changed file, a session, a running thing, the commit graph).
//!
//! The drag never leaves the app, so what it carries is a value. A pane is the target: over
//! its strip the page becomes a tab where it is let go, over its middle a tab of that pane,
//! over an edge the pane splits. Each part of a pane hears the drag's moves with its own
//! bounds, so nothing about a pane's frame is kept between passes; the zone is published only
//! when it changes, and the layout changes only on the release.

use crate::icons::icon;
use crate::shell::Shell;
use crate::theme::{pt, Palette};
use baboon_core::changes::{ChangedFile, DiffSide};
use baboon_core::panes::{DragPayload, DropZone};
use gpui::{div, prelude::*, px, App, Bounds, Context, DragMoveEvent, Hsla, Pixels, Point, Render, SharedString, Stateful, Window};
use uuid::Uuid;

/// What a drag carries: the page (and the pane it came from), the changed file its row stood
/// for, and what the label under the pointer says.
#[derive(Clone, Debug, PartialEq)]
pub struct Dragged {
    pub payload: DragPayload,
    pub change: Option<(String, ChangedFile, DiffSide)>,
    pub title: String,
    pub glyph: &'static str,
}

impl Dragged {
    pub fn page(page: baboon_core::panes::Page, title: impl Into<String>) -> Dragged {
        let glyph = crate::workbench::panes::page_glyph(&page);
        Dragged { payload: DragPayload::of(page), change: None, title: title.into(), glyph }
    }

    pub fn tab(page: baboon_core::panes::Page, pane: Uuid, title: impl Into<String>) -> Dragged {
        let glyph = crate::workbench::panes::page_glyph(&page);
        Dragged { payload: DragPayload::from_pane(page, pane), change: None, title: title.into(), glyph }
    }

    pub fn change(worktree: &str, file: ChangedFile, side: DiffSide) -> Dragged {
        let title = file.file_name().to_string();
        let page = baboon_core::panes::Page::changes(worktree);
        Dragged { payload: DragPayload::of(page), change: Some((worktree.to_string(), file, side)), title, glyph: "file" }
    }
}

/// The small label that follows the pointer.
pub struct Label {
    title: SharedString,
    glyph: &'static str,
    at: Point<Pixels>,
    ink: Hsla,
    fill: Hsla,
    edge: Hsla,
    /// Set while what is dragged is drawn riding the pointer itself (a strip tab along the
    /// strip): the label would be a second copy of it.
    hidden: Option<std::rc::Rc<std::cell::Cell<bool>>>,
}

impl Render for Label {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if self.hidden.as_ref().is_some_and(|hidden| hidden.get()) {
            return div();
        }
        // Beside the pointer, not under it, so the zone it is over stays in view.
        div().pl(self.at.x + px(12.0)).pt(self.at.y + px(10.0)).child(
            div()
                .flex()
                .items_center()
                .gap(pt(6.0))
                .px(pt(8.0))
                .py(pt(4.0))
                .max_w(pt(260.0))
                .rounded(pt(6.0))
                .bg(self.fill)
                .border_1()
                .border_color(self.edge)
                .text_size(pt(12.0))
                .text_color(self.ink)
                .child(icon(self.glyph).size(pt(11.0)).text_color(self.ink))
                .child(div().truncate().child(self.title.clone())),
        )
    }
}

pub trait PaneDraggable {
    /// Makes a row or a tab something that can be dragged into a pane.
    fn pane_draggable(self, palette: &Palette, dragged: Dragged) -> Self;
}

impl PaneDraggable for Stateful<gpui::Div> {
    fn pane_draggable(self, palette: &Palette, dragged: Dragged) -> Self {
        let label = label(palette);
        self.on_drag(dragged, move |dragged: &Dragged, _, _, cx: &mut App| label(&dragged.title, dragged.glyph, cx))
    }
}

/// Makes the label that follows the pointer, in a theme's colours.
pub fn label(palette: &Palette) -> impl Fn(&str, &'static str, &mut App) -> gpui::Entity<Label> + 'static {
    let (ink, fill, edge) = (palette.text(), palette.editor, palette.primary(0.2));
    move |title: &str, glyph: &'static str, cx: &mut App| {
        let title = SharedString::from(title.to_string());
        cx.new(|_| Label { title, glyph, at: Point::default(), ink, fill, edge, hidden: None })
    }
}

/// The label for something that is drawn riding the pointer for part of its drag: it stands
/// aside while `hidden` is set.
pub fn label_unless(
    palette: &Palette,
    hidden: std::rc::Rc<std::cell::Cell<bool>>,
) -> impl Fn(&str, &'static str, &mut App) -> gpui::Entity<Label> + 'static {
    let (ink, fill, edge) = (palette.text(), palette.editor, palette.primary(0.2));
    move |title: &str, glyph: &'static str, cx: &mut App| {
        let title = SharedString::from(title.to_string());
        let hidden = Some(hidden.clone());
        cx.new(|_| Label { title, glyph, at: Point::default(), ink, fill, edge, hidden })
    }
}

/// Which part of a pane hears the drag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The page under the strip: its middle or an edge.
    Body,
    /// A tab of the strip: before it in its left half, after it in its right.
    Tab(usize),
    /// The strip past its last tab, with the count of tabs.
    StripEnd(usize),
    /// The whole pane, which only notices the pointer leaving.
    Whole,
}

/// The zone a point is in for one part of a pane, or `None` when the point is not in it.
pub fn zone(part: Part, bounds: Bounds<Pixels>, at: Point<Pixels>) -> Option<DropZone> {
    if !bounds.contains(&at) {
        return None;
    }
    let (x, y): (f64, f64) = ((at.x - bounds.origin.x).into(), (at.y - bounds.origin.y).into());
    let (width, height): (f64, f64) = (bounds.size.width.into(), bounds.size.height.into());
    match part {
        Part::Body => Some(DropZone::at(x, y, width, height)),
        Part::Tab(index) => Some(DropZone::Tab(if x < width / 2.0 { index } else { index + 1 })),
        Part::StripEnd(count) => Some(DropZone::Tab(count)),
        Part::Whole => None,
    }
}

impl Shell {
    /// A move of the drag, heard by one part of one pane.
    pub fn pane_drag_moved(&mut self, pane: Uuid, part: Part, bounds: Bounds<Pixels>, at: Point<Pixels>, cx: &mut Context<Self>) {
        let next = match part {
            Part::Whole if !bounds.contains(&at) && self.pane_drop.is_some_and(|(over, _)| over == pane) => None,
            Part::Whole => return,
            part => match zone(part, bounds, at) {
                Some(zone) => Some((pane, zone)),
                None => return,
            },
        };
        if self.pane_drop != next {
            self.pane_drop = next;
            cx.notify();
        }
    }

    /// The release over a pane.
    pub fn pane_dropped(&mut self, dragged: &Dragged, pane: Uuid, cx: &mut Context<Self>) {
        let zone = match self.pane_drop.take() {
            Some((over, zone)) if over == pane => zone,
            _ => DropZone::Center,
        };
        self.drop_page(dragged.clone(), pane, zone, cx);
        cx.notify();
    }

    pub fn drop_page(&mut self, dragged: Dragged, pane: Uuid, zone: DropZone, cx: &mut Context<Self>) {
        baboon_core::trace::event(c"Workbench page dropped");
        use baboon_core::panes::Page;
        // The diff a changed file's row stands for is the one that opens.
        if let Some((worktree, file, side)) = dragged.change {
            self.select_change(&worktree, file, side, false, cx);
        }
        match &dragged.payload.page {
            Page::Changes { path } => self.load_changes(path, cx),
            Page::File { path } => self.load_file(path, cx),
            Page::Graph { path } => self.load_graph(path, cx),
            _ => {}
        }
        let payload = dragged.payload;
        self.panes(|layout| {
            layout.drop_page(&payload, pane, zone);
        });
    }
}

/// Makes a part of a pane hear the drag's moves.
pub fn hears<E: InteractiveElement>(element: E, pane: Uuid, part: Part, cx: &mut Context<Shell>) -> E {
    element.on_drag_move::<Dragged>(cx.listener(move |this, event: &DragMoveEvent<Dragged>, _, cx| {
        this.pane_drag_moved(pane, part, event.bounds, event.event.position, cx)
    }))
}

/// The zone a drag is over in this pane, while one is in flight.
pub fn over(shell: &Shell, pane: Uuid, cx: &App) -> Option<DropZone> {
    if !cx.has_active_drag() {
        return None;
    }
    shell.pane_drop.filter(|(over, _)| *over == pane).map(|(_, zone)| zone)
}

/// The part of the pane's body a drop would take, tinted.
pub fn highlight(palette: &Palette, zone: DropZone, width: f32, height: f32) -> Option<gpui::Div> {
    if matches!(zone, DropZone::Tab(_)) {
        return None;
    }
    let rect = zone.rect(width as f64, height as f64);
    Some(
        div()
            .absolute()
            .left(pt(rect.x as f32))
            .top(pt(rect.y as f32))
            .w(pt(rect.width as f32))
            .h(pt(rect.height as f32))
            .rounded(pt(if zone == DropZone::Center { 8.0 } else { 0.0 }))
            .bg(palette.accent.opacity(0.16))
            .border_1()
            .border_color(palette.accent.opacity(0.6)),
    )
}

/// The mark in a strip where a dropped tab would go: a bar on a tab's leading edge.
pub fn insertion_bar(palette: &Palette) -> gpui::Div {
    div().absolute().top_0().bottom_0().left_0().w(px(2.0)).bg(palette.accent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, size};

    #[test]
    fn a_point_is_in_one_zone_of_the_part_it_is_over_and_in_none_outside() {
        let bounds = Bounds::new(point(px(100.0), px(50.0)), size(px(400.0), px(200.0)));
        assert_eq!(zone(Part::Body, bounds, point(px(300.0), px(150.0))), Some(DropZone::Center));
        assert_eq!(zone(Part::Body, bounds, point(px(110.0), px(150.0))), Some(DropZone::Left));
        assert_eq!(zone(Part::Body, bounds, point(px(490.0), px(150.0))), Some(DropZone::Right));
        assert_eq!(zone(Part::Body, bounds, point(px(300.0), px(60.0))), Some(DropZone::Top));
        assert_eq!(zone(Part::Body, bounds, point(px(300.0), px(240.0))), Some(DropZone::Bottom));
        assert_eq!(zone(Part::Body, bounds, point(px(90.0), px(150.0))), None);
        // A tab: before it in its leading half, after it in its trailing half.
        assert_eq!(zone(Part::Tab(2), bounds, point(px(150.0), px(60.0))), Some(DropZone::Tab(2)));
        assert_eq!(zone(Part::Tab(2), bounds, point(px(450.0), px(60.0))), Some(DropZone::Tab(3)));
        assert_eq!(zone(Part::StripEnd(4), bounds, point(px(450.0), px(60.0))), Some(DropZone::Tab(4)));
        assert_eq!(zone(Part::Whole, bounds, point(px(300.0), px(150.0))), None);
    }
}

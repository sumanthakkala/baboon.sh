//! The controls the pages share: the segmented switch, the icon button, chips and labels. One
//! look for each, so a page reaches for these rather than drawing its own.

use crate::icons::icon;
use crate::theme::{pt, Palette};
use gpui::{div, prelude::*, AnyElement, Div, FontWeight, Hsla, SharedString, Stateful};

/// One choice of a segmented switch.
pub struct Segment {
    pub id: SharedString,
    pub title: SharedString,
    pub icon: Option<&'static str>,
    pub selected: bool,
}

/// The ground under a selected row: the theme's accent turned well down, one strength in every
/// list, so a selection reads the same wherever it is.
pub fn selection(palette: &Palette) -> Hsla {
    palette.accent.opacity(0.22)
}

/// The capsule a segmented switch sits in; the caller adds each segment's click.
pub fn segmented_well(palette: &Palette) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(2.0))
        .p(pt(2.0))
        .rounded_full()
        .bg(palette.primary(0.06))
        .border_1()
        .border_color(palette.primary(0.1))
}

/// A segment: its glyph, its title (unless `icon_only`), and the accent behind it when chosen.
pub fn segment(palette: &Palette, segment: &Segment, icon_only: bool, height: f32) -> Stateful<Div> {
    segment_led(palette, segment, icon_only, height, None)
}

/// A segment whose glyph is drawn rather than named: `lead` goes where the glyph would.
pub fn segment_led(palette: &Palette, segment: &Segment, icon_only: bool, height: f32, lead: Option<gpui::AnyElement>) -> Stateful<Div> {
    let ink = if segment.selected { palette.text() } else { palette.secondary() };
    div()
        .id(segment.id.clone())
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(5.0))
        .h(pt(height))
        .px(pt(if icon_only { 8.0 } else { 11.0 }))
        .rounded_full()
        .text_size(pt(12.5))
        .font_weight(if segment.selected { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
        .text_color(ink)
        .cursor_pointer()
        .when(segment.selected, |this| {
            this.bg(palette.accent.opacity(if palette.dark { 0.3 } else { 0.2 })).border_1().border_color(palette.accent.opacity(0.55))
        })
        .when(!segment.selected, |this| {
            this.border_1().border_color(gpui::transparent_black()).hover(|style| style.bg(palette.primary(0.07)))
        })
        .when_some(segment.icon, |this, name| this.child(icon(name).size(pt(13.0)).text_color(ink)))
        .map(|this| {
            let titled = !icon_only || (segment.icon.is_none() && lead.is_none());
            this.children(lead.map(|lead| div().flex_none().child(lead))).when(titled, |this| this.child(segment.title.clone()))
        })
}

/// A glyph that is a button: a round hover behind it, the pointer a hand.
pub fn icon_button(palette: &Palette, id: impl Into<SharedString>, glyph: &'static str, size: f32) -> Stateful<Div> {
    let box_size = size + 12.0;
    div()
        .id(id.into())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(pt(box_size))
        .rounded_full()
        .cursor_pointer()
        .text_color(palette.secondary())
        .hover(|style| style.bg(palette.primary(0.1)).text_color(palette.text()))
        .child(icon(glyph).size(pt(size)).text_color(palette.secondary()))
}

/// A small tinted capsule: a ticket's identifier, a count, a state.
pub fn chip(text: impl Into<SharedString>, tint: Hsla) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .px(pt(7.0))
        .py(pt(1.5))
        .rounded_full()
        .bg(tint.opacity(0.16))
        .border_1()
        .border_color(tint.opacity(0.4))
        .text_size(pt(12.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tint)
        .child(text.into())
}

/// A capsule button with a title, the accent's when `prominent`.
pub fn pill_button(
    palette: &Palette,
    id: impl Into<SharedString>,
    glyph: Option<&'static str>,
    title: impl Into<SharedString>,
    prominent: bool,
) -> Stateful<Div> {
    let (ink, fill, edge) = if prominent {
        (palette.on_accent(), palette.accent, palette.accent)
    } else {
        (palette.text(), palette.primary(0.07), palette.primary(0.14))
    };
    div()
        .id(id.into())
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(5.0))
        .h(pt(26.0))
        .px(pt(11.0))
        .rounded_full()
        .bg(fill)
        .border_1()
        .border_color(edge)
        .text_size(pt(12.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(ink)
        .cursor_pointer()
        .hover(|style| style.opacity(0.85))
        .when_some(glyph, |this, name| this.child(icon(name).size(pt(12.0)).text_color(ink)))
        .child(title.into())
}

/// A card: the theme's surface, its border, rounded.
pub fn card(palette: &Palette, radius: f32) -> Div {
    div().bg(palette.surface).border_1().border_color(palette.border).rounded(pt(radius))
}

/// A hairline across.
pub fn divider(palette: &Palette) -> Div {
    div().flex_none().h(gpui::px(1.0)).w_full().bg(palette.primary(0.1))
}

/// The page that has nothing yet: a glyph, a title, a sentence, and what to do about it.
pub fn empty_state(palette: &Palette, glyph: &'static str, title: &str, message: &str, action: Option<AnyElement>) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(pt(10.0))
        .w_full()
        .min_h(pt(320.0))
        .child(icon(glyph).size(pt(40.0)).text_color(palette.tertiary()))
        .child(div().text_size(pt(17.0)).font_weight(FontWeight::SEMIBOLD).text_color(palette.text()).child(title.to_string()))
        .child(div().max_w(pt(460.0)).text_center().text_size(pt(13.0)).text_color(palette.secondary()).child(message.to_string()))
        .children(action)
}

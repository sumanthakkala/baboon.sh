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

/// The hairline round a selected control that stands alone: a segment, a tab, a tile.
pub fn selection_edge(palette: &Palette) -> Hsla {
    palette.accent.opacity(0.28)
}

/// The top bar's pill behind the page showing: the accent, stronger than on the page below since
/// nothing else marks it, with a rim a little brighter than itself.
pub fn bar_selection(palette: &Palette) -> (Hsla, Hsla) {
    let soft = palette.accent.blend(palette.primary(0.18));
    (soft.opacity(0.33), soft.opacity(0.42))
}

/// The pill under the pointer on the top bar: clear glass, with none of the accent.
pub fn bar_hover(palette: &Palette) -> (Hsla, Hsla) {
    (palette.primary(0.13), palette.primary(0.22))
}

/// The height of a page's head, and of a sidebar's, so the rules under them meet.
pub const HEAD: f32 = 62.0;

/// A page's head: one row, its actions pushed to the right by whoever fills it.
pub fn page_head(palette: &Palette) -> Div {
    div().flex().flex_none().items_center().gap(pt(11.0)).w_full().h(pt(HEAD)).px(pt(16.0)).border_b_1().border_color(palette.primary(0.1))
}

/// A head's two lines: what the page is, and what there is to say about it.
pub fn head_titles(palette: &Palette, title: impl Into<SharedString>, subtitle: Option<SharedString>) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(pt(1.0))
        .child(div().truncate().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(palette.text()).child(title.into()))
        .children(subtitle.map(|text| div().truncate().text_size(pt(12.0)).text_color(palette.secondary()).child(text)))
}

/// A repository's bar and name in its colour: whose page this is.
pub fn swatch(name: impl Into<SharedString>, tint: Hsla) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(6.0))
        .child(div().w(pt(4.0)).h(pt(18.0)).rounded(pt(2.0)).bg(tint))
        .child(div().text_size(pt(10.0)).font_weight(FontWeight::SEMIBOLD).text_color(tint).child(name.into()))
}

/// A number in its own colour: how many changes, how many sessions. One pill for all of them,
/// so a number never looks like a different kind of thing for the row it is on.
pub fn count_pill(value: impl ToString, tint: Hsla) -> Div {
    use crate::page_type::PageType;
    div()
        .flex_none()
        .px(pt(7.0))
        .py(pt(1.0))
        .rounded_full()
        .bg(tint.opacity(tint.a * 0.18))
        .text_size(pt(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .tabular()
        .text_color(tint)
        .child(value.to_string())
}

/// A word about a thing, quieter than a chip: "Local only", "fork", "paused".
pub fn tag(text: impl Into<SharedString>, tint: Hsla) -> Div {
    div()
        .flex_none()
        .px(pt(7.0))
        .py(pt(2.0))
        .rounded_full()
        .bg(tint.opacity(tint.a * 0.15))
        .text_size(pt(10.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(tint)
        .child(text.into())
}

/// A button in a colour of its own, for an action that belongs to a state: deploy, review.
pub fn tinted_button(
    id: impl Into<SharedString>,
    glyph: Option<&'static str>,
    title: impl Into<SharedString>,
    tint: Hsla,
) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(5.0))
        .px(pt(9.0))
        .py(pt(4.0))
        .rounded(pt(12.0))
        .bg(tint.opacity(0.15))
        .text_size(pt(12.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tint)
        .cursor_pointer()
        .hover(move |style| style.bg(tint.opacity(0.28)))
        .active(move |style| style.bg(tint.opacity(0.38)))
        .when_some(glyph, |this, name| this.child(icon(name).size(pt(13.0)).text_color(tint)))
        .child(title.into())
}

/// What is running somewhere, in the accent behind its dot: green while an agent works, orange
/// while one waits, a bolt when only servers and shells run. Nothing when nothing does.
pub fn live_label(shell: &crate::shell::Shell, live: &baboon_core::pods_page::LiveSummary, size: f32) -> Option<Div> {
    let palette = &shell.palette;
    let text = live.summary()?;
    Some(
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(pt(5.0))
            .text_size(pt(size))
            .text_color(palette.accent)
            .child(if live.agents() > 0 {
                crate::motion::agent_dot(shell, live.working_agents > 0, 7.0).into_any_element()
            } else {
                icon("bolt").size(pt(11.0)).text_color(palette.accent).into_any_element()
            })
            .child(div().truncate().child(text)),
    )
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
        .when(segment.selected, |this| this.bg(selection(palette)).border_1().border_color(selection_edge(palette)))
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
/// The light behind a glyph under the pointer: a small round-cornered square `side` points
/// across, in the middle of a target that may be as tall as its row. The target is `relative`
/// and names `group`, and takes this before its glyph.
pub fn glow(palette: &Palette, group: SharedString, side: f32) -> Div {
    let lit = palette.primary(0.12);
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .child(div().flex_none().size(pt(side)).rounded(pt(6.0)).group_hover(group, move |style| style.bg(lit)))
}

pub fn icon_button(palette: &Palette, id: impl Into<SharedString>, glyph: &'static str, size: f32) -> Stateful<Div> {
    icon_button_tinted(palette, id, glyph, size, None)
}

/// The same with a colour of its own, for one that says a state: pinned, on. Without one the
/// glyph is quiet and comes up under the pointer.
pub fn icon_button_tinted(
    palette: &Palette,
    id: impl Into<SharedString>,
    glyph: &'static str,
    size: f32,
    tint: Option<Hsla>,
) -> Stateful<Div> {
    let id: SharedString = id.into();
    let lit = SharedString::from(format!("{id}-lit"));
    let ink = tint.unwrap_or_else(|| palette.text());
    let box_size = size + 12.0;
    div()
        .id(id)
        .group(lit.clone())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(pt(box_size))
        .rounded_full()
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.1)))
        .child(
            icon(glyph)
                .size(pt(size))
                .text_color(tint.unwrap_or_else(|| palette.secondary()))
                .group_hover(lit, move |style| style.text_color(ink)),
        )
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
        .child(div().text_size(pt(17.0)).font_weight(FontWeight::SEMIBOLD).text_color(palette.text()).child(baboon_core::say::said(title)))
        .child(
            div().max_w(pt(460.0)).text_center().text_size(pt(13.0)).text_color(palette.secondary()).child(baboon_core::say::said(message)),
        )
        .children(action)
}

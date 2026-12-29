//! How every Settings pane is laid out: sections, each a title over a card of rows with a
//! hairline between them, and under the card the sentence that explains it. A pane reaches for
//! these, so its rows, its labels and its notes stand where every other pane's do.

use crate::controls::{card, divider};
use crate::input::TextInput;
use crate::theme::{pt, Palette};
use gpui::{div, prelude::*, AnyElement, Div, Entity, FontWeight, HighlightStyle, StyledText};
use std::ops::Range;

/// A pane's sections, one under the other.
pub fn form() -> Div {
    div().flex().flex_col().gap(pt(20.0)).w_full()
}

/// A section: its title, when it has one, over its rows. A `footer` may follow as a child.
pub fn section(palette: &Palette, title: Option<&str>, rows: Vec<AnyElement>) -> Div {
    let mut list = card(palette, 10.0).flex().flex_col().w_full().py(pt(2.0));
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            list = list.child(div().px(pt(14.0)).child(divider(palette)));
        }
        list = list.child(row);
    }
    div().flex().flex_col().gap(pt(7.0)).w_full().children(title.map(|title| heading(palette, title))).child(list)
}

pub fn heading(palette: &Palette, title: &str) -> Div {
    div().px(pt(4.0)).text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(palette.text()).child(baboon_core::say::said(title))
}

/// What a section means, under its card. A word in backticks is drawn as code.
pub fn footer(palette: &Palette, text: &str) -> Div {
    div().px(pt(4.0)).text_size(pt(11.5)).text_color(palette.secondary()).child(prose(palette, text))
}

/// The same inside a card, for a sentence that stands where the rows would.
pub fn note(palette: &Palette, text: &str) -> Div {
    div().px(pt(14.0)).py(pt(9.0)).text_size(pt(12.0)).text_color(palette.secondary()).child(prose(palette, text))
}

pub fn line() -> Div {
    div().flex().items_center().gap(pt(10.0)).w_full().min_h(pt(38.0)).px(pt(14.0)).py(pt(5.0)).text_size(pt(13.0))
}

/// A row's name on the left; what follows it is pushed to the right.
pub fn labelled(label: impl Into<gpui::SharedString>) -> Div {
    line().child(div().flex_none().child(baboon_core::say::said(&label.into()))).child(div().flex_1())
}

/// A field on the right of its label, every one of a pane beginning in the same place.
pub fn field(palette: &Palette, label: impl Into<gpui::SharedString>, input: &Option<Entity<TextInput>>) -> Div {
    line().child(div().flex_none().w(pt(96.0)).child(label.into())).children(input.as_ref().map(|input| field_box(palette, input)))
}

pub fn field_box(palette: &Palette, input: &Entity<TextInput>) -> Div {
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .h(pt(26.0))
        .px(pt(8.0))
        .rounded(pt(6.0))
        .bg(palette.primary(0.05))
        .border_1()
        .border_color(palette.primary(0.12))
        .child(input.clone())
}

/// A row's name over what it means, taking the room its control leaves.
pub fn titled(palette: &Palette, title: impl Into<gpui::SharedString>, detail: Option<&str>) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(pt(1.0))
        .child(baboon_core::say::said(&title.into()))
        .children(detail.map(|detail| div().text_size(pt(11.5)).text_color(palette.secondary()).child(baboon_core::say::said(detail))))
}

/// A text without its backticks, and where each word they held is now.
fn code_spans(text: &str) -> (String, Vec<Range<usize>>) {
    let (mut plain, mut spans) = (String::with_capacity(text.len()), Vec::new());
    let parts: Vec<&str> = text.split('`').collect();
    for (index, part) in parts.iter().enumerate() {
        let start = plain.len();
        // An odd part is between two backticks, unless the last one was never closed.
        if index % 2 == 1 && index + 1 < parts.len() {
            plain.push_str(part);
            spans.push(start..plain.len());
        } else {
            if index % 2 == 1 {
                plain.push('`');
            }
            plain.push_str(part);
        }
    }
    (plain, spans)
}

fn prose(palette: &Palette, text: &str) -> StyledText {
    let (plain, spans) = code_spans(&baboon_core::say::said(text));
    let style = HighlightStyle { color: Some(palette.text()), background_color: Some(palette.primary(0.09)), ..Default::default() };
    StyledText::new(plain).with_highlights(spans.into_iter().map(|span| (span, style)).collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_backticks_hold_is_marked_and_a_stray_one_is_kept() {
        let (text, spans) = code_spans("Run `gh auth login`, then `x`.");
        assert_eq!(text, "Run gh auth login, then x.");
        assert_eq!(spans.iter().map(|span| &text[span.clone()]).collect::<Vec<_>>(), ["gh auth login", "x"]);
        assert_eq!(code_spans("a ` b"), ("a ` b".to_string(), vec![]));
    }
}

//! Tooltips. Almost every mark in the window explains itself in one — what a button would do,
//! what a dot means, what a figure counts — so they answer quickly: a third of a second, not
//! the system's wait of over a second, which reads as nothing happening.

use crate::theme::{pt, Palette};
use gpui::{div, prelude::*, AnyView, App, Context, FontWeight, Hsla, SharedString, StatefulInteractiveElement, Window};
use std::time::Duration;

/// How long the pointer rests before a tooltip shows.
pub const DELAY: Duration = Duration::from_millis(350);

/// Whether a menu is open. A tooltip that comes up then would lie over it.
#[derive(Default)]
pub struct UnderMenu(pub bool);

impl gpui::Global for UnderMenu {}

/// The little card: its lines, and the colours of the theme it was made under.
pub struct Tip {
    text: SharedString,
    ground: Hsla,
    edge: Hsla,
    ink: Hsla,
    quiet: Hsla,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if cx.try_global::<UnderMenu>().is_some_and(|menu| menu.0) {
            return div();
        }
        // The first line says what the thing is; the lines after it are detail.
        let mut card = div()
            .flex()
            .flex_col()
            .gap(pt(1.0))
            .mt(pt(6.0))
            .px(pt(8.0))
            .py(pt(5.0))
            .rounded(pt(6.0))
            .bg(self.ground)
            .border_1()
            .border_color(self.edge)
            .shadow_md()
            .text_size(pt(11.5))
            .text_color(self.ink);
        for (index, line) in self.text.lines().enumerate() {
            card = card.child(
                // The bound is on the line, not the card: a card bounded from outside is as high
                // as its lines were before they wrapped.
                div()
                    .max_w(pt(362.0))
                    .when(index == 0, |this| this.font_weight(FontWeight::MEDIUM))
                    .when(index > 0, |this| this.text_color(self.quiet))
                    .child(line.to_string()),
            );
        }
        card
    }
}

/// What builds the tooltip when the pointer has rested.
pub fn builder(palette: &Palette, text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text: SharedString = baboon_core::say::said(&text.into()).into();
    let ground = if palette.dark { crate::theme::hex(0x2C2C30) } else { crate::theme::hex(0xFFFFFF) };
    let (edge, ink, quiet) = (palette.primary(0.16), palette.text(), palette.secondary());
    move |_, cx| cx.new(|_| Tip { text: text.clone(), ground, edge, ink, quiet }).into()
}

/// `.tip(palette, "What this does")` on anything with an id. An empty text is no tooltip.
pub trait Tipped: StatefulInteractiveElement + Sized {
    fn tip(self, palette: &Palette, text: impl Into<SharedString>) -> Self {
        let text: SharedString = text.into();
        if text.is_empty() {
            return self;
        }
        self.tooltip(builder(palette, text)).tooltip_show_delay(DELAY)
    }
}

impl<E: StatefulInteractiveElement + Sized> Tipped for E {}

#[cfg(test)]
mod wait_tests {
    use super::DELAY;

    #[test]
    fn the_wait_is_short_but_not_instant() {
        assert!(DELAY.as_secs_f64() < 0.4, "short enough to feel like an answer");
        assert!(DELAY.as_secs_f64() > 0.15, "long enough that crossing a row of icons flashes none of them");
    }
}

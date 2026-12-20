//! The type scale the main pages share.
//!
//! It was set on Silicon Burn and is what Pulse Deck reads in too, so the two pages say a
//! number, a number's name and a sentence about a number at the same sizes rather than each
//! inventing its own. Numbers are medium-weight; prose is the plain face. Reach for a role here
//! before writing a `text_size` in one of those pages: a page that picks its own sizes reads as
//! a different app, which is the whole reason this exists.

use crate::theme::pt;
use gpui::{FontWeight, Hsla, Styled};

/// The marquee counter: the biggest number on the page.
pub const HERO: f32 = 34.0;
/// A score tile's number.
pub const TILE: f32 = 29.0;
/// A record, a gauge's percentage, a provider's total.
pub const RECORD: f32 = 21.0;
/// A money column inside a table: its neighbours' size, a shade heavier.
pub const MONEY: f32 = 15.0;
/// A number inside a row of a table.
pub const CELL: f32 = 14.0;
/// What a number is: small capitals above or below it.
pub const LABEL: f32 = 10.5;
/// A sentence about a number, and every caption on these pages.
pub const NOTE: f32 = 12.5;
/// A card's own name, and a heading that names a stretch of the page.
pub const CARD_TITLE: f32 = 16.0;
/// A row's own text, and the label on a control.
pub const BODY: f32 = 14.0;

/// The roles, on anything that takes a text style.
pub trait PageType: Styled + Sized {
    /// Medium-weight numerals at any size the roles need.
    /// Its digits are of one width, as every number on these pages is.
    fn score(self, size: f32) -> Self {
        self.text_size(pt(size)).font_weight(FontWeight::MEDIUM).tabular()
    }
    fn hero(self) -> Self {
        self.score(HERO)
    }
    fn tile(self) -> Self {
        self.score(TILE)
    }
    fn record(self) -> Self {
        self.score(RECORD)
    }
    fn money(self) -> Self {
        self.text_size(pt(MONEY)).font_weight(FontWeight::SEMIBOLD).tabular()
    }
    fn cell(self) -> Self {
        self.score(CELL)
    }
    fn note(self) -> Self {
        self.text_size(pt(NOTE))
    }
    fn card_title(self) -> Self {
        self.text_size(pt(CARD_TITLE)).font_weight(FontWeight::SEMIBOLD)
    }
    fn body_text(self) -> Self {
        self.text_size(pt(BODY))
    }
    /// Digits of one width (OpenType `tnum`): a number that
    /// changes in place (a clock, a count, a reading) keeps its width, and numbers in a column
    /// line up.
    fn tabular(self) -> Self {
        self.font_features(tabular_figures())
    }
    /// A number's name, quiet: the text itself is written in capitals by `label`.
    fn tile_label(self, tint: Hsla) -> Self {
        self.text_size(pt(LABEL)).font_weight(FontWeight::SEMIBOLD).text_color(tint)
    }
}

impl<T: Styled> PageType for T {}

/// The font features for digits of one width, made once and shared.
pub fn tabular_figures() -> gpui::FontFeatures {
    thread_local! {
        static TNUM: gpui::FontFeatures = gpui::FontFeatures(std::sync::Arc::new(vec![("tnum".to_string(), 1)]));
    }
    TNUM.with(Clone::clone)
}

/// A number's name as it is shown: in capitals.
pub fn label(text: &str) -> String {
    text.to_uppercase()
}

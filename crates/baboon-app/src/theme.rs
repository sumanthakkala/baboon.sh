//! A theme of the catalog resolved into colours the window can paint with: the system's
//! colours given values for the appearance in force, text in three strengths, and the lengths
//! every view measures in, which scale with the window's zoom.

use baboon_core::themes::{Art, Color, Scheme, Theme};
use gpui::{rems, Hsla, Rems, Rgba};

/// A length in points at actual size. Every size in the window is written through this, so the
/// zoom (the window's rem size) scales all of it together.
pub fn pt(points: f32) -> Rems {
    rems(points / 16.0)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    pub id: &'static str,
    pub dark: bool,
    pub native: bool,
    /// The backdrop's gradient, top leading to bottom trailing.
    pub background: Vec<Hsla>,
    pub art: &'static [Art],
    pub surface: Hsla,
    pub glass: bool,
    pub border: Hsla,
    pub accent: Hsla,
    pub editor: Hsla,
}

fn rgba(red: f64, green: f64, blue: f64, alpha: f64) -> Hsla {
    Rgba { r: red as f32, g: green as f32, b: blue as f32, a: alpha as f32 }.into()
}

/// A colour taken towards black by a share, and made solid.
fn sunk(colour: Hsla, share: f32) -> Hsla {
    let colour: Rgba = colour.into();
    let keep = 1.0 - share;
    Rgba { r: colour.r * keep, g: colour.g * keep, b: colour.b * keep, a: 1.0 }.into()
}

pub fn hex(value: u32) -> Hsla {
    gpui::rgb(value).into()
}

impl Palette {
    /// `system_dark` is the appearance macOS is in, for the theme that follows it.
    pub fn of(theme: &Theme, system_dark: bool) -> Palette {
        let dark = match theme.scheme {
            Some(Scheme::Dark) => true,
            Some(Scheme::Light) => false,
            None => system_dark,
        };
        let resolve = |colour: Color| -> Hsla {
            match colour {
                Color::Hex(..) => {
                    let [r, g, b, a] = colour.rgba().unwrap_or([0.0, 0.0, 0.0, 1.0]);
                    rgba(r, g, b, a)
                }
                Color::WindowBackground => hex(if dark { 0x282828 } else { 0xECECEC }),
                Color::ControlBackground => hex(if dark { 0x1E1E1E } else { 0xFFFFFF }),
                Color::Primary(alpha) => {
                    if dark {
                        rgba(1.0, 1.0, 1.0, alpha)
                    } else {
                        rgba(0.0, 0.0, 0.0, alpha)
                    }
                }
                Color::SystemAccent => hex(if dark { 0x0A84FF } else { 0x007AFF }),
            }
        };
        let surface = resolve(theme.surface);
        Palette {
            id: theme.id,
            dark,
            native: theme.native,
            background: theme.background.iter().map(|colour| resolve(*colour)).collect(),
            art: theme.art,
            // A frosted card lets the art show through; with no blur behind it here, most of
            // the surface's own colour carries it.
            surface: if theme.glass { surface.opacity(0.72) } else { surface },
            glass: theme.glass,
            border: resolve(theme.surface_border),
            accent: resolve(theme.accent),
            // A theme that names no ground for its editor gets one from its cards, sunk a
            // little: the text then sits in a well, not on the card around it.
            editor: theme.editor_background.map(resolve).unwrap_or_else(|| sunk(surface, if dark { 0.35 } else { 0.04 })),
        }
    }

    pub fn standard() -> Palette {
        Palette::of(baboon_core::themes::named(baboon_core::themes::STANDARD), true)
    }

    /// The label colour at a strength: white on a dark theme, black on a light one.
    pub fn primary(&self, alpha: f32) -> Hsla {
        if self.dark {
            rgba(1.0, 1.0, 1.0, alpha as f64)
        } else {
            rgba(0.0, 0.0, 0.0, alpha as f64)
        }
    }

    pub fn text(&self) -> Hsla {
        self.primary(if self.dark { 0.92 } else { 0.88 })
    }

    pub fn secondary(&self) -> Hsla {
        self.primary(if self.dark { 0.6 } else { 0.56 })
    }

    pub fn tertiary(&self) -> Hsla {
        self.primary(if self.dark { 0.36 } else { 0.34 })
    }

    pub fn orange(&self) -> Hsla {
        hex(if self.dark { 0xFF9F0A } else { 0xE08600 })
    }

    pub fn green(&self) -> Hsla {
        hex(if self.dark { 0x32D74B } else { 0x28A745 })
    }

    pub fn red(&self) -> Hsla {
        hex(if self.dark { 0xFF453A } else { 0xD92D20 })
    }

    pub fn yellow(&self) -> Hsla {
        hex(if self.dark { 0xFFD60A } else { 0xC79A00 })
    }

    pub fn blue(&self) -> Hsla {
        hex(if self.dark { 0x0A84FF } else { 0x007AFF })
    }

    pub fn teal(&self) -> Hsla {
        hex(if self.dark { 0x40C8E0 } else { 0x1E8FA8 })
    }

    pub fn purple(&self) -> Hsla {
        hex(if self.dark { 0xBF5AF2 } else { 0x9B4DCA })
    }

    /// The ink that reads on the accent.
    pub fn on_accent(&self) -> Hsla {
        let accent: Rgba = self.accent.into();
        let luminance = 0.2126 * accent.r + 0.7152 * accent.g + 0.0722 * accent.b;
        if luminance > 0.6 {
            hex(0x101010)
        } else {
            hex(0xFFFFFF)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_resolves_and_the_system_one_follows_the_appearance() {
        for theme in &baboon_core::themes::ALL {
            let palette = Palette::of(theme, true);
            assert!(!palette.background.is_empty(), "{}", theme.id);
            assert_eq!(palette.native, theme.native);
        }
        let system = baboon_core::themes::named("system");
        assert!(Palette::of(system, true).dark && !Palette::of(system, false).dark);
        assert!(!Palette::of(baboon_core::themes::named("paper"), true).dark, "a light theme is light whatever macOS is in");
        let ember = Palette::of(baboon_core::themes::named("ember"), false);
        assert!(ember.dark && ember.glass && ember.surface.a < 1.0);
        // An editor's ground is never the card it sits on, unless the theme says so itself.
        for theme in baboon_core::themes::ALL.iter().filter(|theme| theme.editor_background.is_none()) {
            let palette = Palette::of(theme, true);
            assert!(palette.editor.l < palette.surface.l && palette.editor.a == 1.0, "{}", theme.id);
        }
        assert_eq!(Palette::standard().id, "cursor-dark");
        assert_eq!(pt(16.0), rems(1.0));
    }
}

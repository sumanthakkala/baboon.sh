//! The app's look: a background (gradient plus procedural art), card surfaces (flat or frosted
//! glass over the art), borders, accent, and which colour scheme the system controls follow.
//! Applied to the window, the menu bar popover and Settings alike.
//!
//! This is the catalog as values, the favourites (the few kept a click apart, which the
//! toolbar's theme button cycles through) and the one-time hand-over of the standard theme.
//! Drawing the backdrop is the window's.

use crate::engine::Engine;
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Group {
    Simple,
    Elegant,
    Wild,
}

impl Group {
    pub const ALL: [Group; 3] = [Group::Simple, Group::Elegant, Group::Wild];

    pub fn title(self) -> &'static str {
        match self {
            Group::Simple => "Simple",
            Group::Elegant => "Elegant",
            Group::Wild => "Wild",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scheme {
    Light,
    Dark,
}

/// A colour of the catalog: a hex value at some opacity, or one the system supplies.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Color {
    Hex(&'static str, f64),
    /// macOS's window background, in the appearance in force.
    WindowBackground,
    /// macOS's control background.
    ControlBackground,
    /// The primary label colour, at an opacity.
    Primary(f64),
    /// The accent colour chosen in System Settings.
    SystemAccent,
}

impl Color {
    /// Red, green, blue and alpha in 0…1, for a colour that is the catalog's own.
    pub fn rgba(self) -> Option<[f64; 4]> {
        let Color::Hex(hex, alpha) = self else { return None };
        let value = u32::from_str_radix(hex, 16).ok()?;
        Some([((value >> 16) & 0xFF) as f64 / 255.0, ((value >> 8) & 0xFF) as f64 / 255.0, (value & 0xFF) as f64 / 255.0, alpha])
    }
}

const fn hex(value: &'static str) -> Color {
    Color::Hex(value, 1.0)
}

const fn faded(value: &'static str, opacity: f64) -> Color {
    Color::Hex(value, opacity)
}

const fn white(opacity: f64) -> Color {
    Color::Hex("FFFFFF", opacity)
}

const fn black(opacity: f64) -> Color {
    Color::Hex("000000", opacity)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Blob {
    pub color: Color,
    /// Centre, as fractions of the view's width and height.
    pub x: f64,
    pub y: f64,
    pub size: f64,
}

const fn blob(color: Color, x: f64, y: f64, size: f64) -> Blob {
    Blob { color, x, y, size }
}

/// Procedural background art, drawn by the app: no images, scales to any size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Art {
    /// Soft, heavily blurred colour spots.
    Blobs(&'static [Blob]),
    /// Long blurred ribbons across the upper half.
    Aurora(&'static [Color]),
    /// A striped sun over a perspective grid.
    Synthwave,
    /// Fine horizontal lines.
    Scanlines(Color),
    /// A faint dot grid.
    Dots(Color),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    pub id: &'static str,
    pub name: &'static str,
    pub tagline: &'static str,
    pub group: Group,
    /// None follows the system appearance.
    pub scheme: Option<Scheme>,
    /// The background's gradient, top leading to bottom trailing.
    pub background: &'static [Color],
    pub art: &'static [Art],
    pub surface: Color,
    /// Frosted-glass cards, so the art shows through.
    pub glass: bool,
    pub surface_border: Color,
    pub accent: Color,
    /// The stock macOS look: keeps the standard title bar instead of running the backdrop under it.
    pub native: bool,
    /// The code editor's own ground, where a theme has one (an editor's theme); none derives it
    /// from the surface.
    pub editor_background: Option<Color>,
}

const fn native(id: &'static str, name: &'static str, tagline: &'static str, scheme: Option<Scheme>) -> Theme {
    Theme {
        id,
        name,
        tagline,
        group: Group::Simple,
        scheme,
        background: &[Color::WindowBackground],
        art: &[],
        surface: Color::ControlBackground,
        glass: false,
        surface_border: Color::Primary(0.1),
        accent: Color::SystemAccent,
        native: true,
        editor_background: None,
    }
}

#[allow(clippy::too_many_arguments)]
const fn theme(
    id: &'static str,
    name: &'static str,
    tagline: &'static str,
    group: Group,
    scheme: Scheme,
    background: &'static [Color],
    art: &'static [Art],
    surface: Color,
    glass: bool,
    surface_border: Color,
    accent: Color,
) -> Theme {
    Theme {
        id,
        name,
        tagline,
        group,
        scheme: Some(scheme),
        background,
        art,
        surface,
        glass,
        surface_border,
        accent,
        native: false,
        editor_background: None,
    }
}

const fn editor(base: Theme, ground: &'static str) -> Theme {
    Theme { editor_background: Some(hex(ground)), ..base }
}

use Group::{Elegant, Simple, Wild};
use Scheme::{Dark, Light};

/// The catalog, from restrained to wild.
pub const ALL: [Theme; 29] = [
    native("system", "System", "Follows macOS light or dark", None),
    native("light", "Light", "macOS light", Some(Light)),
    native("dark", "Dark", "macOS dark", Some(Dark)),
    theme(
        "paper",
        "Paper",
        "Clean white with a faint dot grid",
        Simple,
        Light,
        &[hex("FAFAF7"), hex("EEEDE7")],
        &[Art::Dots(black(0.07))],
        white(1.0),
        false,
        black(0.08),
        hex("3B82F6"),
    ),
    // A warm look: sand pages, white cards, warm ink, coral for what is active.
    theme(
        "baboon-classic",
        "Baboon Classic",
        "Sand, white cards and coral",
        Simple,
        Light,
        &[hex("F7F4EF"), hex("EFE9DF")],
        &[],
        hex("FCFAF6"),
        false,
        hex("E1D6C7"),
        hex("F04C3C"),
    ),
    theme(
        "graphite",
        "Graphite",
        "Neutral dark with a faint dot grid",
        Simple,
        Dark,
        &[hex("1C1C1F"), hex("111113")],
        &[Art::Dots(white(0.06))],
        hex("242428"),
        false,
        white(0.08),
        hex("8AB4F8"),
    ),
    theme(
        "midnight",
        "Midnight",
        "Pure black, for OLED",
        Simple,
        Dark,
        &[black(1.0)],
        &[],
        hex("141414"),
        false,
        white(0.1),
        hex("0A84FF"),
    ),
    // The editors' own defaults, from their shipped theme files. The window is the editor's
    // background into its side bar's; the border and accent are the editor's own. The dark two
    // keep to the editor's own two greys (the side bar's for the window, the editor's for the
    // cards) with nothing lighter: a card grey laid over the window at half strength lifted
    // #181818 to #242424, a grey veil over the text.
    editor(
        theme(
            "vscode-dark",
            "VS Code Dark",
            "Dark Modern, VS Code's default",
            Elegant,
            Dark,
            &[hex("181818"), hex("181818")],
            &[],
            hex("1F1F1F"),
            false,
            hex("2B2B2B"),
            hex("0078D4"),
        ),
        "1F1F1F",
    ),
    editor(
        theme(
            "vscode-light",
            "VS Code Light",
            "Light Modern, VS Code's light default",
            Elegant,
            Light,
            &[hex("FFFFFF"), hex("F8F8F8")],
            &[],
            hex("F8F8F8"),
            false,
            hex("E5E5E5"),
            hex("005FB8"),
        ),
        "FFFFFF",
    ),
    editor(
        theme(
            "cursor-dark",
            "Cursor Dark",
            "Cursor's default: near-black, frost blue",
            Elegant,
            Dark,
            &[hex("141414"), hex("141414")],
            &[],
            hex("181818"),
            false,
            faded("F0F0F0", 0.1),
            hex("81A1C1"),
        ),
        "181818",
    ),
    editor(
        theme(
            "cursor-light",
            "Cursor Light",
            "Cursor's light default",
            Elegant,
            Light,
            &[hex("FCFCFC"), hex("F3F3F3")],
            &[],
            hex("F3F3F3"),
            false,
            faded("141414", 0.08),
            hex("2778C1"),
        ),
        "FCFCFC",
    ),
    theme(
        "tokyo-night",
        "Tokyo Night",
        "Calm blue dark, one soft glow",
        Elegant,
        Dark,
        &[hex("1A1B26"), hex("16161E")],
        &[Art::Blobs(&[blob(faded("7AA2F7", 0.22), 0.85, 0.1, 520.0)])],
        hex("24283B"),
        true,
        hex("414868"),
        hex("7AA2F7"),
    ),
    theme(
        "nord",
        "Nord",
        "Arctic blue-grey with a quiet aurora",
        Elegant,
        Dark,
        &[hex("2E3440"), hex("242933")],
        &[Art::Aurora(&[faded("88C0D0", 0.35), faded("A3BE8C", 0.25), faded("B48EAD", 0.25)])],
        hex("3B4252"),
        true,
        hex("4C566A"),
        hex("88C0D0"),
    ),
    theme(
        "catppuccin",
        "Catppuccin Mocha",
        "Soft pastels",
        Elegant,
        Dark,
        &[hex("1E1E2E"), hex("181825")],
        &[Art::Blobs(&[blob(faded("CBA6F7", 0.2), 0.15, 0.2, 420.0), blob(faded("F5C2E7", 0.14), 0.8, 0.85, 460.0)])],
        hex("313244"),
        true,
        hex("45475A"),
        hex("CBA6F7"),
    ),
    theme(
        "dracula",
        "Dracula",
        "Purple and pastel",
        Elegant,
        Dark,
        &[hex("282A36"), hex("21222C")],
        &[Art::Blobs(&[blob(faded("BD93F9", 0.2), 0.9, 0.9, 500.0)])],
        hex("343746"),
        true,
        faded("6272A4", 0.5),
        hex("BD93F9"),
    ),
    theme(
        "gruvbox",
        "Gruvbox",
        "Warm retro dark",
        Elegant,
        Dark,
        &[hex("282828"), hex("1D2021")],
        &[Art::Blobs(&[blob(faded("FABD2F", 0.12), 0.1, 0.9, 520.0)])],
        hex("3C3836"),
        false,
        hex("504945"),
        hex("FABD2F"),
    ),
    theme(
        "one-dark",
        "One Dark",
        "The editor classic",
        Elegant,
        Dark,
        &[hex("282C34"), hex("21252B")],
        &[],
        hex("2C313A"),
        false,
        hex("3E4451"),
        hex("61AFEF"),
    ),
    theme(
        "monokai",
        "Monokai",
        "Bold on charcoal",
        Elegant,
        Dark,
        &[hex("272822"), hex("1E1F1C")],
        &[],
        hex("32332B"),
        false,
        hex("49483E"),
        hex("A6E22E"),
    ),
    theme(
        "rose-pine",
        "Rosé Pine",
        "Muted rose and pine",
        Elegant,
        Dark,
        &[hex("191724"), hex("1F1D2E")],
        &[Art::Blobs(&[blob(faded("EBBCBA", 0.14), 0.85, 0.15, 460.0), blob(faded("31748F", 0.2), 0.15, 0.9, 480.0)])],
        hex("26233A"),
        true,
        hex("403D52"),
        hex("EBBCBA"),
    ),
    theme(
        "solarized-dark",
        "Solarized Dark",
        "Deep teal",
        Elegant,
        Dark,
        &[hex("002B36"), hex("00212B")],
        &[],
        hex("073642"),
        false,
        faded("586E75", 0.6),
        hex("2AA198"),
    ),
    theme(
        "solarized-light",
        "Solarized Light",
        "Warm paper",
        Elegant,
        Light,
        &[hex("FDF6E3"), hex("F3EBD3")],
        &[],
        hex("EEE8D5"),
        false,
        faded("93A1A1", 0.5),
        hex("268BD2"),
    ),
    theme(
        "aurora",
        "Aurora",
        "Green and violet ribbons over a deep sea",
        Wild,
        Dark,
        &[hex("04122A"), hex("063B3F"), hex("0B4D3A")],
        &[Art::Aurora(&[faded("5EF2C3", 0.55), faded("7C6CF2", 0.45), faded("2BD9E8", 0.4)])],
        hex("0B2238"),
        true,
        faded("5EF2C3", 0.3),
        hex("5EF2C3"),
    ),
    theme(
        "ocean",
        "Ocean",
        "Deep water, light from above",
        Wild,
        Dark,
        &[hex("020B1E"), hex("06284D"), hex("0A4F7A")],
        &[Art::Aurora(&[faded("38BDF8", 0.45), faded("22D3EE", 0.35), faded("818CF8", 0.3)])],
        hex("0B2A47"),
        true,
        faded("38BDF8", 0.35),
        hex("38BDF8"),
    ),
    theme(
        "nebula",
        "Nebula",
        "Drifting colour clouds",
        Wild,
        Dark,
        &[hex("0D0B1E"), hex("1B1140")],
        &[Art::Blobs(&[
            blob(faded("FF3CAC", 0.5), 0.2, 0.25, 560.0),
            blob(faded("2B86C5", 0.5), 0.75, 0.35, 620.0),
            blob(faded("00E5C3", 0.4), 0.55, 0.95, 520.0),
        ])],
        hex("1A1338"),
        true,
        faded("FF3CAC", 0.3),
        hex("FF3CAC"),
    ),
    theme(
        "sunset",
        "Sunset",
        "Plum to ember, sun low",
        Wild,
        Dark,
        &[hex("2B0F2E"), hex("5A1F3A"), hex("B3452C")],
        &[Art::Blobs(&[blob(faded("FFB86C", 0.6), 0.5, 0.98, 620.0), blob(faded("FF6B6B", 0.3), 0.9, 0.2, 400.0)])],
        hex("3A1633"),
        true,
        faded("FFB86C", 0.35),
        hex("FFB86C"),
    ),
    theme(
        "ember",
        "Ember",
        "Black with fire underneath",
        Wild,
        Dark,
        &[hex("0A0505"), hex("1A0A08")],
        &[Art::Blobs(&[blob(faded("F97316", 0.55), 0.3, 1.05, 700.0), blob(faded("DC2626", 0.4), 0.85, 0.95, 560.0)])],
        hex("1C0E0B"),
        true,
        faded("F97316", 0.4),
        hex("FB923C"),
    ),
    theme(
        "phosphor",
        "Phosphor",
        "Green CRT terminal, scanlines",
        Wild,
        Dark,
        &[hex("020A05"), hex("06180C")],
        &[Art::Blobs(&[blob(faded("22C55E", 0.3), 0.5, 0.5, 900.0)]), Art::Scanlines(black(0.25))],
        hex("0A1F12"),
        true,
        faded("22C55E", 0.45),
        hex("4ADE80"),
    ),
    theme(
        "cyberpunk",
        "Cyberpunk",
        "Neon glow, scanlines, midnight",
        Wild,
        Dark,
        &[hex("0B0221"), hex("1C0B3F"), hex("2A0A4A")],
        &[
            Art::Blobs(&[blob(faded("00F0FF", 0.45), 0.1, 0.15, 520.0), blob(faded("FF2BD6", 0.45), 0.9, 0.85, 600.0)]),
            Art::Scanlines(black(0.18)),
        ],
        hex("160A33"),
        true,
        faded("FF2BD6", 0.45),
        hex("00F0FF"),
    ),
    theme(
        "synthwave",
        "Synthwave",
        "Sun on the horizon, grid to the edge",
        Wild,
        Dark,
        &[hex("1F0A3C"), hex("3B1560"), hex("7A2C7A")],
        &[Art::Synthwave],
        hex("2A1148"),
        true,
        faded("FF7EDB", 0.4),
        hex("FF7EDB"),
    ),
];

/// A fresh install's theme, and the one an unknown id falls back to.
pub const STANDARD: &str = "cursor-dark";

/// The favourites a fresh install starts with.
pub const DEFAULT_FAVORITES: [&str; 5] = ["cursor-dark", "baboon-classic", "ember", "midnight", "synthwave"];

pub fn find(id: &str) -> Option<&'static Theme> {
    ALL.iter().find(|theme| theme.id == id)
}

pub fn named(id: &str) -> &'static Theme {
    find(id).or_else(|| find(STANDARD)).expect("the standard theme is in the catalog")
}

pub fn in_group(group: Group) -> Vec<&'static Theme> {
    ALL.iter().filter(|theme| theme.group == group).collect()
}

impl Engine {
    fn theme_setting(&self, key: &str) -> Option<&Value> {
        self.state.extra.get("settings").and_then(|settings| settings.get(key))
    }

    fn write_theme_settings(&mut self, entries: Vec<(&str, Value)>) {
        let settings = self.state.extra.entry("settings".to_string()).or_insert_with(|| json!({}));
        if let Some(settings) = settings.as_object_mut() {
            for (key, value) in entries {
                settings.insert(key.to_string(), value);
            }
        }
        self.save_quietly();
    }

    /// The id the settings name, as written.
    pub fn theme_id(&self) -> String {
        self.theme_setting("themeID").and_then(Value::as_str).unwrap_or(STANDARD).to_string()
    }

    /// The theme in force: the one the settings name, or the standard one for an id the
    /// catalog no longer has.
    pub fn theme(&self) -> &'static Theme {
        named(&self.theme_id())
    }

    pub fn favorite_theme_ids(&self) -> Vec<String> {
        match self.theme_setting("favoriteThemes").and_then(Value::as_array) {
            Some(list) => list.iter().filter_map(Value::as_str).map(str::to_string).collect(),
            None => DEFAULT_FAVORITES.iter().map(|id| id.to_string()).collect(),
        }
    }

    /// The favourites in the order they cycle, without any id the catalog no longer has.
    pub fn favorite_themes(&self) -> Vec<&'static Theme> {
        self.favorite_theme_ids().iter().filter_map(|id| find(id)).collect()
    }

    pub fn is_favorite_theme(&self, id: &str) -> bool {
        self.favorite_theme_ids().iter().any(|each| each == id)
    }

    pub fn toggle_favorite_theme(&mut self, id: &str) {
        let mut favorites = self.favorite_theme_ids();
        match favorites.iter().position(|each| each == id) {
            Some(index) => {
                favorites.remove(index);
            }
            None => favorites.push(id.to_string()),
        }
        self.write_theme_settings(vec![("favoriteThemes", json!(favorites))]);
    }

    /// False for an id the catalog does not have, which changes nothing.
    pub fn set_theme(&mut self, id: &str) -> bool {
        if find(id).is_none() {
            return false;
        }
        if self.theme_setting("themeID").and_then(Value::as_str) != Some(id) {
            self.write_theme_settings(vec![("themeID", json!(id))]);
        }
        true
    }

    /// The favourite the cycle moves to from the current theme: the one after it, wrapping;
    /// the first, when the current theme is not a favourite. None when there is nothing else.
    pub fn next_favorite_theme(&self) -> Option<&'static Theme> {
        let favorites = self.favorite_themes();
        let current = self.theme_id();
        match favorites.iter().position(|theme| theme.id == current) {
            None => favorites.first().copied(),
            Some(_) if favorites.len() < 2 => None,
            Some(index) => Some(favorites[(index + 1) % favorites.len()]),
        }
    }

    /// Moves to the next favourite and answers it. None when there is none to move to (one
    /// favourite, or none) so the caller can open the settings instead. The window, which
    /// paints the change in from the brush, asks `next_favorite_theme` and sets the theme
    /// itself once its stroke has covered everything.
    pub fn cycle_favorite_theme(&mut self) -> Option<&'static Theme> {
        let next = self.next_favorite_theme()?;
        self.set_theme(next.id);
        Some(next)
    }

    /// The standard theme became Cursor Dark after another had been written into every state
    /// file in use, so it reaches nobody unless it is handed over: once per state file,
    /// recorded in the file itself, the theme put on and first among the favourites. Whoever
    /// then picks another theme is left alone at the next launch. True when this launch is the
    /// one that wrote it. A file with no settings at all, or one that could not be read and
    /// loaded fresh, already starts on the standard theme and is never written from here.
    pub fn hand_over_theme_default(&mut self) -> bool {
        let Some(settings) = self.state.extra.get("settings").filter(|settings| settings.is_object()) else { return false };
        if settings.get("cursorDarkDefaultApplied").and_then(Value::as_bool).unwrap_or(false) {
            return false;
        }
        let mut favorites = self.favorite_theme_ids();
        favorites.retain(|id| id != STANDARD);
        favorites.insert(0, STANDARD.to_string());
        self.write_theme_settings(vec![
            ("themeID", json!(STANDARD)),
            ("favoriteThemes", json!(favorites)),
            ("cursorDarkDefaultApplied", json!(true)),
        ]);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalog_is_consistent() {
        let ids: std::collections::HashSet<&str> = ALL.iter().map(|theme| theme.id).collect();
        assert_eq!(ids.len(), ALL.len(), "ids are unique");
        assert_eq!(named("nope").id, "cursor-dark", "unknown ids fall back to the standard theme, Cursor Dark");
        assert_eq!(named("cyberpunk").group, Group::Wild);
        for group in Group::ALL {
            assert!(!in_group(group).is_empty(), "{} has themes", group.title());
        }
        assert!(in_group(Group::Wild).iter().all(|theme| !theme.art.is_empty()), "wild themes have art");
        assert_eq!((named("system").scheme, named("paper").scheme), (None, Some(Scheme::Light)));
        assert!(DEFAULT_FAVORITES.iter().all(|id| find(id).is_some()));
        for theme in &ALL {
            assert!(!theme.background.is_empty() && !theme.name.is_empty() && !theme.tagline.is_empty());
            assert_eq!(theme.native, theme.accent == Color::SystemAccent, "{}", theme.id);
            let colours =
                theme.background.iter().chain([&theme.surface, &theme.surface_border, &theme.accent]).chain(theme.editor_background.iter());
            for colour in colours {
                if let Color::Hex(value, opacity) = colour {
                    assert!(value.len() == 6 && colour.rgba().is_some() && (0.0..=1.0).contains(opacity), "{} {value}", theme.id);
                }
            }
        }
        assert_eq!(named("ember").accent.rgba(), Some([251.0 / 255.0, 146.0 / 255.0, 60.0 / 255.0, 1.0]));
        assert_eq!(Color::SystemAccent.rgba(), None);
        assert_eq!(named("vscode-dark").editor_background, Some(Color::Hex("1F1F1F", 1.0)));
    }

    #[test]
    fn favourites_cycle_and_the_standard_theme_is_handed_over_once() {
        // The fixture's file names Ember and was written before the change.
        let (mut engine, home) = crate::board::tests::engine("themes", false);
        assert_eq!(engine.theme().id, "ember", "a file names what it names, as written");
        assert!(engine.hand_over_theme_default(), "this launch is the one that writes it back");
        assert_eq!(engine.theme_id(), "cursor-dark");
        assert_eq!(engine.favorite_theme_ids(), ["cursor-dark", "baboon-classic", "ember", "midnight", "synthwave"]);
        assert!(!engine.hand_over_theme_default(), "only the once");

        // The user then picks another theme: the next launch leaves it alone.
        assert!(engine.set_theme("nord"));
        assert!(!engine.set_theme("nope"));
        let reopened = Engine::open(engine.data_dir()).unwrap();
        drop(engine);
        let mut engine = reopened;
        assert_eq!(engine.theme_id(), "nord");
        assert!(!engine.hand_over_theme_default());
        assert_eq!(engine.theme_id(), "nord");

        // Not a favourite: the cycle starts at the first. Then round, wrapping.
        assert_eq!(engine.next_favorite_theme().map(|theme| theme.id), Some("cursor-dark"));
        let mut seen = Vec::new();
        for _ in 0..6 {
            seen.push(engine.cycle_favorite_theme().unwrap().id);
        }
        assert_eq!(seen, ["cursor-dark", "baboon-classic", "ember", "midnight", "synthwave", "cursor-dark"]);

        // Starring and unstarring; an id the catalog no longer has is skipped, not shown.
        engine.toggle_favorite_theme("nord");
        engine.toggle_favorite_theme("ember");
        engine.toggle_favorite_theme("retired-theme");
        assert!(engine.is_favorite_theme("nord") && !engine.is_favorite_theme("ember"));
        assert_eq!(
            engine.favorite_themes().iter().map(|theme| theme.id).collect::<Vec<_>>(),
            ["cursor-dark", "baboon-classic", "midnight", "synthwave", "nord"]
        );
        for id in ["baboon-classic", "midnight", "synthwave", "nord", "retired-theme"] {
            engine.toggle_favorite_theme(id);
        }
        assert_eq!(engine.next_favorite_theme(), None, "one favourite, and it is on: nothing to move to");
        engine.toggle_favorite_theme("cursor-dark");
        assert_eq!(engine.cycle_favorite_theme(), None, "none at all");
        let saved: Value = serde_json::from_slice(&std::fs::read(engine.data_dir().join("state.json")).unwrap()).unwrap();
        assert_eq!((&saved["settings"]["favoriteThemes"], &saved["settings"]["cursorDarkDefaultApplied"]), (&json!([]), &json!(true)));
        drop(home);
    }

    #[test]
    fn a_fresh_install_starts_on_cursor_dark_and_is_never_written_at_launch() {
        let dir = std::env::temp_dir().join(format!("baboon-theme-fresh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut engine = Engine::open(&dir).unwrap();
        assert_eq!((engine.theme().id, STANDARD), ("cursor-dark", "cursor-dark"));
        assert_eq!(engine.favorite_theme_ids(), DEFAULT_FAVORITES);
        assert!(!engine.hand_over_theme_default(), "a fresh file has nothing to be handed");
        assert!(!dir.join("state.json").exists(), "and a file that could not be read is never saved over at launch");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

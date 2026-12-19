//! Pets: small creatures that live in the window, never the menu bar. Each one is a drawing
//! and a temperament that the engine turns into behaviour: how it moves, how it feels about
//! the pointer, how much it naps, what it says. Three shelves, for the three things a pet can
//! be: cute, weird, unique.
//!
//! This is the catalog, the settings and the rules of adoption; `engine` is the simulation.
//! Drawing and voices belong to the window.

pub mod art;
pub mod engine;
pub mod voice;

use crate::engine::Engine;
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Group {
    Cute,
    Weird,
    Unique,
}

impl Group {
    pub const ALL: [Group; 3] = [Group::Cute, Group::Weird, Group::Unique];

    pub fn title(self) -> &'static str {
        match self {
            Group::Cute => "Cute",
            Group::Weird => "Weird",
            Group::Unique => "Unique",
        }
    }

    pub fn blurb(self) -> &'static str {
        match self {
            Group::Cute => "Soft, round, and pleased to see you.",
            Group::Weird => "Not sure what these are. They seem happy.",
            Group::Unique => "One of a kind, and they know it.",
        }
    }
}

/// How a pet gets around the stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Motion {
    /// Walks along the bottom edge.
    Floor,
    /// Drifts through the lower half, bobbing.
    Float,
    /// Hangs from the top edge, flies down now and then.
    Ceiling,
    /// Does not move. At all.
    Still,
}

/// How a pet takes being woken before its time. Everyone wakes on their own with a yawn and a
/// stretch (`Gentle`); this is what happens when it was you.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WakeStyle {
    Gentle,
    /// A frown, a slow shake of the head and, for the professionals, straight back to sleep.
    Grumpy,
    /// Bolt upright, eyes wide, then a shake to get the sleep off.
    Startled,
    /// Still half in the dream: heavy lids, a long yawn, the head lolling.
    Groggy,
}

/// Body, detail and accent, as hex colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Palette {
    pub body: &'static str,
    pub detail: &'static str,
    pub accent: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Species {
    pub id: &'static str,
    pub name: &'static str,
    pub tagline: &'static str,
    pub group: Group,
    pub motion: Motion,
    /// Points per second at the medium size.
    pub speed: f64,
    /// -1 keeps away from the pointer, +1 goes to have a look; 0 could not care less.
    pub curiosity: f64,
    /// Share of idle moments that turn into a nap.
    pub sleepiness: f64,
    /// How often it says something.
    pub chatter: f64,
    pub phrases: &'static [&'static str],
    /// What it says backstage, where it is lonely.
    pub lonely_phrases: &'static [&'static str],
    /// How it takes being woken by you, and what it says about it.
    pub wake_style: WakeStyle,
    pub wake_phrases: &'static [&'static str],
    /// Moves in hops rather than steps.
    pub hops: bool,
    pub palette: Palette,
}

macro_rules! species {
    ($id:literal, $name:literal, $tagline:literal, $group:ident, $motion:ident, $speed:literal, $curiosity:literal, $sleepiness:literal, $chatter:literal,
     $phrases:expr, $lonely:expr, $wake:ident, $wake_phrases:expr, $hops:literal, $body:literal, $detail:literal, $accent:literal) => {
        Species {
            id: $id,
            name: $name,
            tagline: $tagline,
            group: Group::$group,
            motion: Motion::$motion,
            speed: $speed,
            curiosity: $curiosity,
            sleepiness: $sleepiness,
            chatter: $chatter,
            phrases: &$phrases,
            lonely_phrases: &$lonely,
            wake_style: WakeStyle::$wake,
            wake_phrases: &$wake_phrases,
            hops: $hops,
            palette: Palette { body: $body, detail: $detail, accent: $accent },
        }
    };
}

pub const CATALOG: [Species; 12] = [
    // Cute
    species!(
        "cat",
        "Miso",
        "A loaf who naps professionally",
        Cute,
        Floor,
        34.0,
        0.15,
        0.7,
        0.25,
        ["mrp", "prrr", "…", "mew"],
        ["mrow?", "…", "hello?"],
        Grumpy,
        ["mrrp…?", "five more minutes", "hmph"],
        false,
        "F3D9A4",
        "D9B57A",
        "F5A3A3"
    ),
    species!(
        "duck",
        "Quackers",
        "Waddles with purpose",
        Cute,
        Floor,
        46.0,
        0.7,
        0.2,
        0.7,
        ["quack", "quack!", "quaaack"],
        ["quack?", "…", "let me out?"],
        Startled,
        ["WHA—", "quack?!", "who's there"],
        false,
        "FFD23F",
        "FF8C42",
        "FFF3B0"
    ),
    species!(
        "axolotl",
        "Axo",
        "Always smiling, never dry",
        Cute,
        Float,
        30.0,
        0.6,
        0.3,
        0.3,
        ["blub", "hi!", "^ ^"],
        ["blub…", "hello?", "…"],
        Groggy,
        ["…?", "mmh", "^ ^ …"],
        false,
        "F9A8D4",
        "EC4899",
        "FDE2F3"
    ),
    species!(
        "blob",
        "Gloop",
        "A jelly that wobbles at you",
        Cute,
        Floor,
        28.0,
        0.8,
        0.25,
        0.4,
        ["blorp", "glorp", "bloop"],
        ["blorp…", "…", "let me out?"],
        Groggy,
        ["blorp…?", "…", "wobbl…"],
        false,
        "5EE7C5",
        "2BBFA0",
        "C8FFF1"
    ),
    // Weird
    species!(
        "rock",
        "Pebble",
        "A rock. With eyes.",
        Weird,
        Still,
        0.0,
        0.0,
        0.0,
        0.08,
        ["…", "…", "."],
        ["…"],
        Gentle,
        [],
        false,
        "9A9A9A",
        "6F6F6F",
        "C4C4C4"
    ),
    species!(
        "toast",
        "Crumb",
        "A slice of toast with somewhere to be",
        Weird,
        Floor,
        44.0,
        0.5,
        0.15,
        0.35,
        ["pop!", "toasty", "crunch"],
        ["…", "getting cold", "let me out?"],
        Startled,
        ["pop?!", "…crumbs", "toasty?"],
        false,
        "E8B86D",
        "B97D3B",
        "FFE066"
    ),
    species!(
        "shroom",
        "Spore",
        "One eye, many questions",
        Weird,
        Floor,
        26.0,
        0.9,
        0.35,
        0.3,
        ["?", "!", "??"],
        ["?", "…?", "hello?"],
        Startled,
        ["?!", "??", "!"],
        true,
        "E63946",
        "F1E3C6",
        "FFFFFF"
    ),
    species!(
        "snail",
        "Turbo",
        "In no hurry whatsoever",
        Weird,
        Floor,
        7.0,
        0.2,
        0.4,
        0.15,
        ["…", "zoom", "…"],
        ["…", "…"],
        Groggy,
        ["…", "…zoom?", "…hm"],
        false,
        "C9A27E",
        "E07A5F",
        "F4E3D0"
    ),
    // Unique
    species!(
        "octo",
        "Inky",
        "The house octopus",
        Unique,
        Float,
        36.0,
        0.85,
        0.2,
        0.4,
        ["blub", "hi!", "8 arms, 0 plans"],
        ["blub…", "let me out?", "…"],
        Groggy,
        ["blub…?", "8 arms, 0 awake", "mmh"],
        false,
        "9B7BF5",
        "6D4FD6",
        "E4DBFF"
    ),
    species!(
        "ghost",
        "Boo",
        "Shy, and slightly see-through",
        Unique,
        Float,
        40.0,
        -0.8,
        0.1,
        0.3,
        ["boo", "…boo?", "ooo"],
        ["…", "boo…"],
        Startled,
        ["…boo?", "eep", "…"],
        false,
        "F5F5FA",
        "2B2B3A",
        "FFB6C1"
    ),
    species!(
        "frog",
        "Ribbit",
        "Hops, waits, hops",
        Unique,
        Floor,
        60.0,
        -0.3,
        0.3,
        0.45,
        ["ribbit", "ribbit!", "…"],
        ["ribbit?", "…"],
        Grumpy,
        ["…ribbit.", "hmph", "…"],
        true,
        "4ADE80",
        "15803D",
        "F9A8D4"
    ),
    species!(
        "bat",
        "Nocturne",
        "Hangs around, upside down",
        Unique,
        Ceiling,
        70.0,
        0.4,
        0.5,
        0.2,
        ["eek", "…", "eek!"],
        ["…", "eek?"],
        Grumpy,
        ["eek!", "it's daytime…", "hmph"],
        false,
        "5B21B6",
        "3B0F7A",
        "FACC15"
    ),
];

/// The pet adopted for you when pets are switched on with nobody chosen yet.
pub const DEFAULT_ADOPTION: &str = "octo";

/// What the crowd shouts once it has fallen in after a call. In Minion, naturally.
pub const CHEERS: [&str; 12] = [
    "ba-na-na!",
    "bello!",
    "papoy!",
    "tulaliloo!",
    "bee-do bee-do!",
    "hana dul sae!",
    "poopaye!",
    "kampai!",
    "para tu!",
    "la boda!",
    "ba-ba-ba-BAAA!",
    "yay!",
];

pub fn species(id: &str) -> Option<&'static Species> {
    CATALOG.iter().find(|species| species.id == id)
}

pub fn species_in(group: Group) -> Vec<&'static Species> {
    CATALOG.iter().filter(|species| species.group == group).collect()
}

/// How big the pets are drawn: the height of a pet's body in points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Size {
    Small,
    #[default]
    Medium,
    Large,
}

impl Size {
    pub const ALL: [Size; 3] = [Size::Small, Size::Medium, Size::Large];

    pub fn raw(self) -> &'static str {
        match self {
            Size::Small => "small",
            Size::Medium => "medium",
            Size::Large => "large",
        }
    }

    pub fn from_raw(raw: &str) -> Option<Size> {
        Size::ALL.into_iter().find(|size| size.raw() == raw)
    }

    pub fn title(self) -> &'static str {
        match self {
            Size::Small => "Small",
            Size::Medium => "Medium",
            Size::Large => "Large",
        }
    }

    pub fn points(self) -> f64 {
        match self {
            Size::Small => 34.0,
            Size::Medium => 44.0,
            Size::Large => 58.0,
        }
    }
}

/// The pets' part of the settings. Each key sits beside the others at the settings' top
/// level, and a state file from before pets has none of them.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    /// Ids of the adopted pets, in adoption order.
    pub adopted: Vec<String>,
    /// Adopted pets currently backstage, behind the content, rather than out front over it.
    pub backstage: Vec<String>,
    pub size: Size,
    /// Pets out front notice the pointer: they look at it, come over or shy away, and resting
    /// the pointer on one pets it.
    pub react_to_pointer: bool,
    /// The small dock in the window's corner with the pets' faces, which opens their room.
    pub show_dock: bool,
    /// Pets can be heard as well as seen. On by default: they only speak when spoken to.
    pub sounds: bool,
    /// How loud the pets are, 0…1.
    pub volume: f64,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            enabled: false,
            adopted: Vec::new(),
            backstage: Vec::new(),
            size: Size::Medium,
            react_to_pointer: true,
            show_dock: true,
            sounds: true,
            volume: 0.45,
        }
    }
}

impl Settings {
    pub fn from_settings(settings: &Value) -> Settings {
        let base = Settings::default();
        let flag = |key: &str, default: bool| settings.get(key).and_then(Value::as_bool).unwrap_or(default);
        let list = |key: &str| {
            settings
                .get(key)
                .and_then(Value::as_array)
                .map(|list| list.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default()
        };
        Settings {
            enabled: flag("petsEnabled", base.enabled),
            adopted: list("adoptedPets"),
            backstage: list("backstagePets"),
            size: settings.get("petSize").and_then(Value::as_str).and_then(Size::from_raw).unwrap_or_default(),
            react_to_pointer: flag("petsReactToPointer", base.react_to_pointer),
            show_dock: flag("showPetDock", base.show_dock),
            sounds: flag("petSoundsEnabled", base.sounds),
            volume: settings.get("petVolume").and_then(Value::as_f64).unwrap_or(base.volume),
        }
    }

    /// Each key and its value, for writing beside the settings' other keys.
    pub fn entries(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("petsEnabled", json!(self.enabled)),
            ("adoptedPets", json!(self.adopted)),
            ("backstagePets", json!(self.backstage)),
            ("petSize", json!(self.size.raw())),
            ("petsReactToPointer", json!(self.react_to_pointer)),
            ("showPetDock", json!(self.show_dock)),
            ("petSoundsEnabled", json!(self.sounds)),
            ("petVolume", json!(self.volume)),
        ]
    }

    /// Pets are on screen when they are switched on and at least one is adopted.
    pub fn active(&self) -> bool {
        self.enabled && !self.adopted.is_empty()
    }

    /// Pets that are here, switched on, and turned up.
    pub fn audible(&self) -> bool {
        self.active() && self.sounds && self.volume > 0.0
    }

    pub fn any_backstage(&self) -> bool {
        self.adopted.iter().any(|id| self.backstage.contains(id))
    }

    pub fn any_out_front(&self) -> bool {
        self.active() && self.adopted.iter().any(|id| !self.backstage.contains(id))
    }

    /// Switching pets on with nobody adopted adopts the house octopus, so the switch does something.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if enabled && self.adopted.is_empty() {
            self.adopted = vec![DEFAULT_ADOPTION.to_string()];
        }
    }

    /// Switching the sounds on turns the volume up off zero, so the toggle is never a switch
    /// that appears to do nothing.
    pub fn set_sounds(&mut self, on: bool) {
        self.sounds = on;
        if on && self.volume <= 0.0 {
            self.volume = 0.45;
        }
    }

    /// Adopting a pet also switches pets on; letting the last one go leaves the switch alone.
    pub fn adopt(&mut self, id: &str, adopted: bool) {
        if species(id).is_none() {
            return;
        }
        self.adopted.retain(|each| each != id);
        if adopted {
            self.adopted.push(id.to_string());
            self.enabled = true;
        } else {
            self.backstage.retain(|each| each != id);
        }
    }

    pub fn set_backstage(&mut self, id: &str, backstage: bool) {
        self.backstage.retain(|each| each != id);
        if backstage && self.adopted.iter().any(|each| each == id) {
            self.backstage.push(id.to_string());
        }
    }

    /// ⇧⌘P: everyone out when anyone is backstage, else everyone backstage.
    pub fn toggle_stage(&mut self) {
        if self.any_backstage() {
            self.backstage.clear();
        } else {
            self.backstage = self.adopted.clone();
        }
    }
}

impl Engine {
    pub fn pet_settings(&self) -> Settings {
        Settings::from_settings(self.state.extra.get("settings").unwrap_or(&Value::Null))
    }

    /// Changes the pets' settings, writing only the keys that changed. True when any did.
    pub fn update_pet_settings(&mut self, change: impl FnOnce(&mut Settings)) -> bool {
        let before = self.pet_settings();
        let mut after = before.clone();
        change(&mut after);
        after.volume = after.volume.clamp(0.0, 1.0);
        if after == before {
            return false;
        }
        let old: std::collections::HashMap<&str, Value> = before.entries().into_iter().collect();
        let settings = self.state.extra.entry("settings".to_string()).or_insert_with(|| json!({}));
        if let Some(settings) = settings.as_object_mut() {
            for (key, value) in after.entries() {
                if old.get(key) != Some(&value) {
                    settings.insert(key.to_string(), value);
                }
            }
        }
        self.save_quietly();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalog_is_consistent() {
        let ids: std::collections::HashSet<&str> = CATALOG.iter().map(|species| species.id).collect();
        assert_eq!(ids.len(), CATALOG.len(), "ids are unique");
        for group in Group::ALL {
            assert_eq!(species_in(group).len(), 4, "{} has pets", group.title());
            assert!(!group.blurb().is_empty());
        }
        for each in &CATALOG {
            assert_eq!(species(each.id).map(|found| found.name), Some(each.name));
            assert!(!each.phrases.is_empty(), "{} has something to say", each.name);
            assert!(!each.lonely_phrases.is_empty(), "{} has something to say backstage", each.name);
            for colour in [each.palette.body, each.palette.detail, each.palette.accent] {
                assert!(colour.len() == 6 && u32::from_str_radix(colour, 16).is_ok(), "{colour}");
            }
        }
        assert!(species(DEFAULT_ADOPTION).is_some());
        assert!(species("unicorn").is_none());
        assert_eq!(
            (Size::Small.points(), Size::Medium.points(), Size::Large.points(), Size::from_raw("large"), Size::from_raw("huge")),
            (34.0, 44.0, 58.0, Some(Size::Large), None)
        );
    }

    #[test]
    fn settings_load_without_pet_keys_and_adoption_has_its_rules() {
        let (mut engine, _home) = crate::board::tests::engine("pets", false);
        let mut pets = engine.pet_settings();
        assert_eq!(pets, Settings::default());
        assert!(!pets.active() && !pets.audible() && pets.sounds && pets.volume == 0.45);

        pets.set_enabled(true);
        assert_eq!(pets.adopted, [DEFAULT_ADOPTION], "the switch adopts the house pet when nobody is chosen");
        assert!(pets.active() && pets.audible());
        pets.set_enabled(false);
        assert!(!pets.active());
        pets.adopt("cat", true);
        assert!(pets.enabled, "adopting switches pets on");
        assert_eq!(pets.adopted, [DEFAULT_ADOPTION, "cat"]);
        pets.adopt("unicorn", true);
        assert_eq!(pets.adopted.len(), 2, "unknown pets are not adopted");

        pets.set_backstage("cat", true);
        pets.set_backstage("duck", true);
        assert_eq!(pets.backstage, ["cat"], "only an adopted pet goes backstage");
        assert!(pets.any_backstage() && pets.any_out_front());
        pets.toggle_stage();
        assert!(!pets.any_backstage(), "anyone backstage → everyone out");
        pets.toggle_stage();
        assert_eq!(pets.backstage, pets.adopted, "nobody backstage → everyone backstage");
        assert!(!pets.any_out_front());
        pets.adopt("cat", false);
        assert!(!pets.backstage.contains(&"cat".to_string()), "a pet let go leaves backstage too");
        assert_eq!(pets.adopted, [DEFAULT_ADOPTION]);

        pets.volume = 0.0;
        pets.set_sounds(false);
        assert!(!pets.audible());
        pets.set_sounds(true);
        assert_eq!(pets.volume, 0.45, "the toggle is never a switch that appears to do nothing");

        // Written beside the settings' other keys, which stay; an unchanged setting writes nothing.
        let wanted = pets.clone();
        assert!(engine.update_pet_settings(|settings| *settings = wanted.clone()));
        assert!(!engine.update_pet_settings(|settings| *settings = wanted.clone()));
        let saved: Value = serde_json::from_slice(&std::fs::read(engine.data_dir().join("state.json")).unwrap()).unwrap();
        assert_eq!(
            (&saved["settings"]["adoptedPets"], &saved["settings"]["petsEnabled"], &saved["settings"]["themeID"]),
            (&json!(["octo"]), &json!(true), &json!("ember"))
        );
        assert!(saved["settings"].get("petSize").is_none(), "what did not change is not written");
        assert_eq!(engine.pet_settings(), wanted);
        engine.update_pet_settings(|settings| settings.volume = 7.0);
        assert_eq!(engine.pet_settings().volume, 1.0);
    }
}

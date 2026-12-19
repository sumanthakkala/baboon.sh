//! The icons an editor's explorer gives files and folders: the Material Icon Theme, the set
//! most VS Code and Cursor users see, read from the bundle (`file-icons`, put there by the
//! build from `scripts/fetch-file-icons.sh`). A name is looked up the way the theme itself
//! does: the whole file name first, then every suffix from the first dot on
//! (`foo.test.ts` → `test.ts` → `ts`), then the plain file icon; a folder by its name, open or
//! closed. Without the bundle callers fall back to system symbols.
//!
//! Reading and rasterising a picture once and keeping it is the window's; this is which
//! picture, and where its file is.

use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Mapping {
    /// The icons the theme has a picture for.
    pub definitions: HashSet<String>,
    pub file_extensions: HashMap<String, String>,
    pub file_names: HashMap<String, String>,
    pub folder_names: HashMap<String, String>,
    pub folder_names_expanded: HashMap<String, String>,
    pub file: String,
    pub folder: String,
    pub folder_expanded: String,
}

impl Mapping {
    pub fn from_json(text: &[u8]) -> Option<Mapping> {
        let value: Value = serde_json::from_slice(text).ok()?;
        let object = value.as_object()?;
        let table = |key: &str| -> HashMap<String, String> {
            object
                .get(key)
                .and_then(Value::as_object)
                .map(|map| map.iter().filter_map(|(name, icon)| Some((name.clone(), icon.as_str()?.to_string()))).collect())
                .unwrap_or_default()
        };
        let name = |key: &str, default: &str| object.get(key).and_then(Value::as_str).unwrap_or(default).to_string();
        Some(Mapping {
            definitions: object
                .get("iconDefinitions")
                .and_then(Value::as_object)
                .map(|map| map.keys().cloned().collect())
                .unwrap_or_default(),
            file_extensions: table("fileExtensions"),
            file_names: table("fileNames"),
            folder_names: table("folderNames"),
            folder_names_expanded: table("folderNamesExpanded"),
            file: name("file", "file"),
            folder: name("folder", "folder"),
            folder_expanded: name("folderExpanded", "folder-open"),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    pub mapping: Mapping,
    /// Where the SVGs are; none when only the mapping is at hand (tests).
    pub icons_directory: Option<PathBuf>,
}

impl Theme {
    /// The theme in a `file-icons` folder; none when the app was built without it.
    pub fn at(root: &Path) -> Option<Theme> {
        let mapping = Mapping::from_json(&std::fs::read(root.join("material-icons.json")).ok()?)?;
        Some(Theme { mapping, icons_directory: Some(root.join("icons")) })
    }

    pub fn icon_name_for_file(&self, name: &str) -> &str {
        let lower = name.to_lowercase();
        let known = |hit: &String| self.mapping.definitions.contains(hit);
        if let Some(hit) = self.mapping.file_names.get(&lower).filter(|hit| known(hit)) {
            return hit;
        }
        let mut rest = lower.as_str();
        while let Some(dot) = rest.find('.') {
            rest = &rest[dot + 1..];
            if rest.is_empty() {
                break;
            }
            if let Some(hit) = self.mapping.file_extensions.get(rest).filter(|hit| known(hit)) {
                return hit;
            }
        }
        &self.mapping.file
    }

    pub fn icon_name_for_folder(&self, name: &str, open: bool) -> &str {
        let table = if open { &self.mapping.folder_names_expanded } else { &self.mapping.folder_names };
        match table.get(&name.to_lowercase()).filter(|hit| self.mapping.definitions.contains(*hit)) {
            Some(hit) => hit,
            None if open => &self.mapping.folder_expanded,
            None => &self.mapping.folder,
        }
    }

    /// The icon's SVG, when the pictures are at hand and this one is among them.
    pub fn picture(&self, icon: &str) -> Option<PathBuf> {
        let file = self.icons_directory.as_ref()?.join(format!("{icon}.svg"));
        file.is_file().then_some(file)
    }

    pub fn picture_for_file(&self, name: &str) -> Option<PathBuf> {
        self.picture(self.icon_name_for_file(name))
    }

    pub fn picture_for_folder(&self, name: &str, open: bool) -> Option<PathBuf> {
        self.picture(self.icon_name_for_folder(name, open))
    }
}

/// The side, in points, icons are rasterised at once (twice over, for a dense display): a
/// vector picture is drawn again on every draw, and a scrolling tree draws hundreds a second.
pub const RASTER_SIDE: f64 = 18.0;
pub const RASTER_SCALE: f64 = 2.0;

/// A system colour by name, as the fallback tints are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tint {
    Orange,
    Blue,
    Yellow,
    Purple,
    Green,
    Teal,
    Gray,
    Red,
    Secondary,
}

/// What stands in for the icon theme when it is not bundled: a system symbol and a colour by
/// kind of file, so the tree still reads at a glance.
pub fn fallback_for_file(name: &str) -> (&'static str, Tint) {
    let extension = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.contains('/') => extension.to_lowercase(),
        _ => String::new(),
    };
    match extension.as_str() {
        "swift" => ("swift", Tint::Orange),
        "ts" | "tsx" | "mts" | "cts" => ("curlybraces", Tint::Blue),
        "js" | "jsx" | "mjs" | "cjs" => ("curlybraces", Tint::Yellow),
        "json" | "jsonc" | "yml" | "yaml" | "toml" | "plist" => ("curlybraces.square", Tint::Yellow),
        "md" | "markdown" | "mdx" | "txt" | "rst" => ("doc.text", Tint::Blue),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "heic" | "svg" | "ico" | "bmp" | "tiff" => ("photo", Tint::Purple),
        "sh" | "zsh" | "bash" | "command" => ("terminal", Tint::Green),
        "py" => ("chevron.left.forwardslash.chevron.right", Tint::Teal),
        "html" | "htm" | "css" | "scss" | "less" => ("globe", Tint::Orange),
        "sql" => ("cylinder", Tint::Gray),
        "lock" => ("lock", Tint::Gray),
        "pdf" => ("doc.richtext", Tint::Red),
        _ => ("doc", Tint::Secondary),
    }
}

pub fn fallback_for_folder(open: bool) -> (&'static str, Tint) {
    (if open { "folder.fill" } else { "folder" }, Tint::Blue)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAPPING: &str = r#"
    {"iconDefinitions": {"typescript": {"iconPath": "x"}, "test-ts": {"iconPath": "x"}, "file": {"iconPath": "x"},
                         "folder": {"iconPath": "x"}, "folder-open": {"iconPath": "x"}, "folder-src": {"iconPath": "x"},
                         "folder-src-open": {"iconPath": "x"}, "readme": {"iconPath": "x"}},
     "fileExtensions": {"ts": "typescript", "test.ts": "test-ts", "gone": "no-picture"}, "fileNames": {"readme.md": "readme"},
     "folderNames": {"src": "folder-src"}, "folderNamesExpanded": {"src": "folder-src-open"},
     "file": "file", "folder": "folder", "folderExpanded": "folder-open"}"#;

    #[test]
    fn the_lookup_goes_whole_name_then_every_suffix_then_the_plain_icon() {
        let theme = Theme { mapping: Mapping::from_json(MAPPING.as_bytes()).unwrap(), icons_directory: None };
        assert_eq!(theme.icon_name_for_file("app.test.ts"), "test-ts", "the longest suffix wins");
        assert_eq!(theme.icon_name_for_file("app.ts"), "typescript");
        assert_eq!(theme.icon_name_for_file("README.md"), "readme", "names match whole, case aside");
        assert_eq!(theme.icon_name_for_file("notes.xyz"), "file");
        assert_eq!(theme.icon_name_for_file("old.gone"), "file", "an icon with no picture is not an answer");
        assert_eq!(theme.icon_name_for_file("Makefile"), "file");
        assert_eq!(theme.icon_name_for_file("trailing."), "file");
        assert_eq!(theme.icon_name_for_folder("src", false), "folder-src");
        assert_eq!(theme.icon_name_for_folder("SRC", true), "folder-src-open");
        assert_eq!(theme.icon_name_for_folder("lib", true), "folder-open");
        assert_eq!(theme.icon_name_for_folder("lib", false), "folder");
        assert_eq!(theme.picture_for_file("app.ts"), None, "only the mapping is at hand");
        assert_eq!(Mapping::from_json(b"[]"), None);
        assert_eq!(Mapping::from_json(b"{}").unwrap().folder_expanded, "folder-open");
    }

    #[test]
    fn a_bundled_theme_is_read_from_its_folder_with_its_pictures() {
        let root = std::env::temp_dir().join(format!("baboon-file-icons-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(Theme::at(&root), None, "built without it");
        std::fs::create_dir_all(root.join("icons")).unwrap();
        std::fs::write(root.join("material-icons.json"), MAPPING).unwrap();
        std::fs::write(root.join("icons/typescript.svg"), "<svg/>").unwrap();
        std::fs::write(root.join("icons/folder-src-open.svg"), "<svg/>").unwrap();
        let theme = Theme::at(&root).unwrap();
        assert_eq!(theme.picture_for_file("main.ts"), Some(root.join("icons/typescript.svg")));
        assert_eq!(theme.picture_for_file("README.md"), None, "a missing SVG is no picture");
        assert_eq!(theme.picture_for_folder("src", true), Some(root.join("icons/folder-src-open.svg")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn without_the_theme_a_symbol_and_a_colour_stand_in() {
        assert_eq!(fallback_for_file("main.swift"), ("swift", Tint::Orange));
        assert_eq!(fallback_for_file("index.TSX"), ("curlybraces", Tint::Blue));
        assert_eq!(fallback_for_file("package.json"), ("curlybraces.square", Tint::Yellow));
        assert_eq!(fallback_for_file("run.sh"), ("terminal", Tint::Green));
        assert_eq!(fallback_for_file("Cargo.lock"), ("lock", Tint::Gray));
        assert_eq!(fallback_for_file("Makefile"), ("doc", Tint::Secondary));
        assert_eq!(fallback_for_file(".gitignore"), ("doc", Tint::Secondary), "a dot file has no extension");
        assert_eq!((fallback_for_folder(true), fallback_for_folder(false)), (("folder.fill", Tint::Blue), ("folder", Tint::Blue)));
    }
}

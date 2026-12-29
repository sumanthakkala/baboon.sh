//! Cursor's windows, and a terminal's, for worktree folders: which window shows which folder,
//! and opening, minimizing, restoring, raising and closing them.
//!
//! Window ↔ worktree matching goes by the worktree's *path* wherever a window's folder can be
//! known — Cursor's own record of its windows (`workspace_state`), a terminal window's document,
//! a path in the title, or this app having opened the window — and only otherwise by the
//! folder's *name* in the title: Cursor's default title `${activeEditorShort} — ${rootName}`
//! carries the name as one ` — `-separated component, and terminals show it as the working
//! directory (`baboon.demo-50 — zsh — 80×24`, `~/…/baboon.demo-50`, `baboon.demo-50 (zsh)`).
//! Two repositories with one name in different places therefore each get their own windows,
//! rather than both claiming whichever is open (see `matches`).
//!
//! What is asked of the desktop — the Accessibility round-trips, launching, keystrokes — is
//! behind `Desktop`, so the rules here are tested against windows that are not there. `crate::ax`
//! is the real one.

use crate::engine::Engine;
use crate::models::Pod;
use crate::sessions::canonical;
use crate::skills::standardized;
use crate::terminals::TerminalApp;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Which application a tracked window belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowApp {
    Cursor,
    Terminal,
}

impl WindowApp {
    pub fn raw(self) -> &'static str {
        match self {
            WindowApp::Cursor => "cursor",
            WindowApp::Terminal => "terminal",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect { x, y, width, height }
    }

    fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }

    fn near(&self, other: &Rect) -> bool {
        const TOLERANCE: f64 = 24.0;
        (self.x - other.x).abs() <= TOLERANCE
            && (self.y - other.y).abs() <= TOLERANCE
            && (self.width - other.width).abs() <= TOLERANCE
            && (self.height - other.height).abs() <= TOLERANCE
    }
}

/// The frame a newly opened window is given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowSize {
    AppDefault,
    Small,
    Medium,
    Large,
    ExtraLarge,
    Fill,
}

impl WindowSize {
    pub const ALL: [WindowSize; 6] =
        [WindowSize::AppDefault, WindowSize::Small, WindowSize::Medium, WindowSize::Large, WindowSize::ExtraLarge, WindowSize::Fill];

    pub fn raw(self) -> &'static str {
        match self {
            WindowSize::AppDefault => "appDefault",
            WindowSize::Small => "small",
            WindowSize::Medium => "medium",
            WindowSize::Large => "large",
            WindowSize::ExtraLarge => "extraLarge",
            WindowSize::Fill => "fill",
        }
    }

    pub fn from_raw(raw: &str) -> Option<WindowSize> {
        WindowSize::ALL.into_iter().find(|size| size.raw() == raw)
    }

    pub fn title(self) -> &'static str {
        match self {
            WindowSize::AppDefault => "The app's own size",
            WindowSize::Small => "Small",
            WindowSize::Medium => "Medium",
            WindowSize::Large => "Large",
            WindowSize::ExtraLarge => "Extra large",
            WindowSize::Fill => "Fill the screen",
        }
    }

    /// The target frame inside a screen's visible area (menu bar and Dock excluded); `None`
    /// leaves the window alone.
    pub fn frame_in(self, visible: Rect) -> Option<Rect> {
        // (share of the visible height, share of the visible width, widest aspect ratio allowed)
        let (tall, wide, aspect) = match self {
            WindowSize::AppDefault => return None,
            WindowSize::Fill => return Some(visible),
            WindowSize::Small => (0.6, 0.5, 1.6),
            WindowSize::Medium => (0.75, 0.65, 1.7),
            WindowSize::Large => (0.9, 0.88, 1.9),
            WindowSize::ExtraLarge => (0.96, 0.96, 2.6),
        };
        let height = (visible.height * tall).round();
        let width = (visible.width * wide).round().min((height * aspect).round());
        let (mid_x, mid_y) = (visible.x + visible.width / 2.0, visible.y + visible.height / 2.0);
        Some(Rect::new((mid_x - width / 2.0).round(), (mid_y - height / 2.0).round(), width, height))
    }
}

/// A screen in AppKit's coordinates (origin at the bottom-left of the primary display).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    pub frame: Rect,
    pub visible: Rect,
}

/// Where a window at `position` (Accessibility's coordinates: origin at the top-left of the
/// primary display) should go to have `size` on the screen it is on, in the same coordinates.
/// `None` when there is nothing to do. The first screen is the primary one.
pub fn target_frame(size: WindowSize, screens: &[Screen], position: (f64, f64)) -> Option<Rect> {
    let primary_height = screens.first()?.frame.height;
    // The y axis is flipped between the two.
    let (x, y) = (position.0 + 1.0, primary_height - position.1 - 1.0);
    let screen = screens.iter().find(|screen| screen.frame.contains(x, y)).unwrap_or(&screens[0]);
    let target = size.frame_in(screen.visible)?;
    Some(Rect::new(target.x, primary_height - (target.y + target.height), target.width, target.height))
}

// MARK: Cursor's own record

/// One of Cursor's open windows as Cursor itself records it.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenWindow {
    pub path: String,
    /// Where the window was when the record was written (top-left origin, like Accessibility).
    pub frame: Option<Rect>,
}

/// Cursor's own record of its windows: `storage.json` → `windowsState.openedWindows`, one entry
/// per open window with the folder it shows and the frame it had. Cursor rewrites it every time
/// one of its windows loses focus, and on quit — which is to say before anyone can click
/// anything in this app — so it is current whenever it is read here. It is the one place the
/// folder's *path* is written down: a window's title carries the folder's name alone, and two
/// folders in different places can share a name.
pub mod workspace_state {
    use super::*;
    use serde_json::Value;

    pub fn default_storage() -> PathBuf {
        PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Library/Application Support/Cursor/User/globalStorage/storage.json")
    }

    /// Folder windows only: a multi-root workspace or an empty window names no folder.
    pub fn parse(json: &Value) -> Vec<OpenWindow> {
        let Some(opened) = json["windowsState"]["openedWindows"].as_array() else { return Vec::new() };
        opened
            .iter()
            .filter_map(|entry| {
                let path = file_url_path(entry["folder"].as_str()?)?;
                let ui = &entry["uiState"];
                let frame = match (ui["x"].as_f64(), ui["y"].as_f64(), ui["width"].as_f64(), ui["height"].as_f64()) {
                    (Some(x), Some(y), Some(width), Some(height)) => Some(Rect::new(x, y, width, height)),
                    _ => None,
                };
                Some(OpenWindow { path, frame })
            })
            .collect()
    }

    /// The record, re-read only when the file changed (it is ~100 KB and this runs every couple
    /// of seconds).
    #[derive(Debug, Default)]
    pub struct Reader {
        cache: Option<(std::time::SystemTime, u64, Vec<OpenWindow>)>,
    }

    impl Reader {
        pub fn open_windows(&mut self, storage: &Path) -> Vec<OpenWindow> {
            let Ok(meta) = std::fs::metadata(storage) else { return Vec::new() };
            let Ok(modified) = meta.modified() else { return Vec::new() };
            if let Some((at, size, windows)) = &self.cache {
                if *at == modified && *size == meta.len() {
                    return windows.clone();
                }
            }
            let Some(json) = std::fs::read(storage).ok().and_then(|data| serde_json::from_slice::<Value>(&data).ok()) else {
                return Vec::new();
            };
            let windows = parse(&json);
            self.cache = Some((modified, meta.len(), windows.clone()));
            windows
        }
    }
}

/// The path a `file://` URL names, percent-escapes undone and standardised; `None` for any
/// other kind of URL.
pub fn file_url_path(url: &str) -> Option<String> {
    let rest = url.strip_prefix("file://")?;
    // An authority (`file://localhost/…`) is skipped; the path starts at the next slash.
    let path = &rest[rest.find('/')?..];
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((high * 16 + low) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    let decoded = String::from_utf8(out).ok()?;
    let plain = standard(&decoded);
    (!plain.is_empty()).then_some(plain)
}

/// `.` and `..` worked out, nothing looked up — and, unlike `standardized`, `/private` kept: a
/// window's folder is compared through `same_folder`, which settles that.
fn standard(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    format!("/{}", parts.join("/"))
}

// MARK: Which folder a window shows

fn components(title: &str) -> Vec<String> {
    title.replace('●', "").replace(" - ", " — ").split(" — ").map(|part| part.trim_matches([' ', '\t']).to_string()).collect()
}

fn last_component(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path)
}

/// True when `slug` names the window's folder: a whole ` — ` / ` - ` separated component of the
/// title equals it (Cursor, Terminal), ends with `/slug` (a path, as Warp and Ghostty show), or
/// starts with `slug ` (`baboon.demo-50 (zsh)`, as iTerm2 shows).
pub fn title_matches(title: &str, slug: &str) -> bool {
    let slug = slug.to_lowercase();
    components(title).iter().any(|component| {
        let component = component.to_lowercase();
        component == slug || component.ends_with(&format!("/{slug}")) || component.starts_with(&format!("{slug} "))
    })
}

/// A whole folder path in a title (`~/Projects/x/baboon.demo-50 — zsh`), tilde expanded. An
/// abbreviated one (`~/…/baboon.demo-50`) names nothing usable and yields `None`.
pub fn path_in_title(title: &str) -> Option<String> {
    for component in components(title) {
        if !(component.starts_with('/') || component.starts_with("~/") || component == "~") {
            continue;
        }
        if component.contains('…') {
            return None;
        }
        let mut path = match component.strip_prefix('~') {
            Some(rest) => format!("{}{rest}", std::env::var("HOME").unwrap_or_default()),
            None => component,
        };
        while path.len() > 1 && path.ends_with('/') {
            path.pop();
        }
        return Some(path);
    }
    None
}

/// Symlinks resolved and case folded: `/var` and `/private/var` are one folder, and so are
/// `Baboon` and `baboon` on the default file system.
pub fn same_folder(a: &str, b: &str) -> bool {
    let normal = |path: &str| standardized(Path::new(&canonical(path))).to_lowercase();
    normal(a) == normal(b)
}

/// Which folder each Cursor window shows, from Cursor's own record of its windows.
///
/// A title names the folder; the record names the folder's path. When exactly one open folder
/// has that name and exactly one window names it, they are one and the same. When two open
/// folders share a name — the case all of this exists for — each window is the folder whose
/// recorded frame is where the window is. Anything else (a window the record has not caught up
/// with, a frame moved since it was written) stays unattributed and matches by name, as it
/// always did. A title carrying the folder's path outright (Cursor's `${rootPath}` title
/// setting) is taken at its word.
pub fn attribute(titles: &[String], frames: &[Option<Rect>], known: &[OpenWindow]) -> Vec<Option<String>> {
    let names: Vec<&str> = known.iter().map(|window| last_component(&window.path)).collect();
    let windows_naming: HashMap<String, usize> = names
        .iter()
        .map(|name| name.to_lowercase())
        .collect::<HashSet<_>>()
        .into_iter()
        .map(|name| {
            let count = titles.iter().filter(|title| title_matches(title, &name)).count();
            (name, count)
        })
        .collect();
    titles
        .iter()
        .enumerate()
        .map(|(i, title)| {
            if let Some(direct) = path_in_title(title).filter(|path| Path::new(path).is_dir()) {
                return Some(direct);
            }
            let candidates: Vec<usize> = (0..known.len()).filter(|k| title_matches(title, names[*k])).collect();
            if let [only] = candidates[..] {
                if windows_naming.get(&names[only].to_lowercase()) == Some(&1) {
                    return Some(known[only].path.clone());
                }
            }
            let frame = frames.get(i).copied().flatten()?;
            let placed: Vec<usize> =
                candidates.into_iter().filter(|k| known[*k].frame.is_some_and(|recorded| recorded.near(&frame))).collect();
            match placed[..] {
                [only] => Some(known[only].path.clone()),
                _ => None,
            }
        })
        .collect()
}

/// What is known of a window without a handle on it: enough to match it and to report it.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowInfo {
    pub app: WindowApp,
    pub pid: i32,
    pub title: String,
    pub is_minimized: bool,
    /// The folder the window shows, when it can be known. `None` means only the folder's *name*
    /// is known from the title, and matching falls back to it.
    pub path: Option<String>,
}

impl WindowInfo {
    /// Whether the window is `path`'s: by path when the window's folder is known, else by the
    /// folder's name in the title — the old rule, kept for terminals that show a name alone and
    /// for a Cursor window its record has not caught up with.
    pub fn matches(&self, path: &str) -> bool {
        match &self.path {
            Some(known) => same_folder(known, path),
            None => title_matches(&self.title, last_component(path)),
        }
    }
}

/// A window, or one native tab of a window: terminals open extra worktrees as tabs, and only the
/// active tab's title shows on the window, so each tab is tracked on its own.
#[derive(Debug, Clone, PartialEq)]
pub struct Window<E> {
    pub element: E,
    /// The tab (a radio button in the window's tab group) this entry stands for, if any.
    pub tab: Option<E>,
    pub info: WindowInfo,
}

/// A window as the desktop reports it, before anything is decided about it.
#[derive(Debug, Clone, PartialEq)]
pub struct RawWindow<E> {
    pub element: E,
    pub title: String,
    pub minimized: bool,
    pub frame: Option<Rect>,
    /// The window's document as a URL: Terminal sets it to the working directory.
    pub document: String,
    /// The window's native tab group and its tabs with their titles, when asked for.
    pub tabs: Option<(E, Vec<(E, String)>)>,
}

/// What the controller asks of the desktop.
pub trait Desktop {
    type Element: Clone + PartialEq;

    /// Whether macOS lets this process drive other apps' windows.
    fn trusted(&self) -> bool;
    /// The processes that are the app at this path.
    fn running(&self, app_path: &str) -> Vec<i32>;
    /// The processes of the app with this bundle identifier.
    fn running_bundle(&self, identifier: &str) -> Vec<i32>;
    /// Presses the first menu item with this title anywhere in the app's menu bar.
    fn press_menu_item(&self, pid: i32, title: &str) -> bool;
    /// A process's windows; `tabs` asks for each one's native tabs as well.
    fn windows(&self, pid: i32, tabs: bool) -> Vec<RawWindow<Self::Element>>;
    fn set_minimized(&self, window: &Self::Element, minimized: bool);
    fn raise(&self, window: &Self::Element);
    /// Presses a tab.
    fn press(&self, element: &Self::Element);
    /// Presses a window's close button.
    fn press_close(&self, window: &Self::Element);
    /// Moves and resizes a window to `size` on its screen; true once the window reports the
    /// target size (nothing to do counts as done).
    fn set_frame(&self, window: &Self::Element, size: WindowSize) -> bool;
    fn activate(&self, pid: i32);
    fn frontmost(&self) -> Option<i32>;
    /// The title of the app's focused window, if it has one.
    fn focused_title(&self, pid: i32) -> Option<String>;
    fn keystroke(&self, pid: i32, key: u16, flags: u64);
    /// Runs a program to its end; true when it succeeded.
    fn run(&self, program: &str, args: &[&str]) -> Result<bool, String>;
    /// Puts text on the clipboard.
    fn copy(&self, text: &str);
    fn pause(&self, milliseconds: u64);
    /// Seconds, for deadlines.
    fn now(&self) -> f64;
}

/// Key codes and modifier flags, as Core Graphics names them.
pub mod keys {
    pub const V: u16 = 0x09;
    pub const RETURN: u16 = 0x24;
    pub const N: u16 = 0x2D;
    pub const GRAVE: u16 = 0x32;
    pub const SHIFT: u64 = 0x0002_0000;
    pub const CONTROL: u64 = 0x0004_0000;
    pub const COMMAND: u64 = 0x0010_0000;
}

/// The windows of some processes of one app.
///
/// With native tabs every tab is itself a window, and the window list can name the same tab
/// group more than once; each group is walked a single time. Cursor's windows are attributed to
/// folders all together at the end: which folder a title names can only be settled with every
/// window in view (see `attribute`).
pub fn enumerate<D: Desktop>(
    desktop: &D,
    pids: &[i32],
    app: WindowApp,
    known: &[OpenWindow],
    registered: &[(D::Element, String)],
) -> Vec<Window<D::Element>> {
    let mut all = Vec::new();
    let mut seen_groups: Vec<D::Element> = Vec::new();
    let mut pending: Vec<(RawWindow<D::Element>, i32)> = Vec::new();
    for pid in pids {
        for raw in desktop.windows(*pid, app == WindowApp::Terminal) {
            if app == WindowApp::Cursor {
                pending.push((raw, *pid));
                continue;
            }
            let info = |title: &str, path: Option<String>| WindowInfo {
                app,
                pid: *pid,
                title: title.to_string(),
                is_minimized: raw.minimized,
                path,
            };
            if let Some((group, tabs)) = raw.tabs.as_ref().filter(|(_, tabs)| tabs.len() > 1) {
                if seen_groups.contains(group) {
                    continue;
                }
                seen_groups.push(group.clone());
                for (tab, title) in tabs {
                    // Only the active tab's directory is the window's document; a tab is known
                    // by its title alone.
                    all.push(Window { element: raw.element.clone(), tab: Some(tab.clone()), info: info(title, path_in_title(title)) });
                }
                continue;
            }
            let path = file_url_path(&raw.document).or_else(|| path_in_title(&raw.title));
            all.push(Window { element: raw.element.clone(), tab: None, info: info(&raw.title, path) });
        }
    }
    if !pending.is_empty() {
        let titles: Vec<String> = pending.iter().map(|(raw, _)| raw.title.clone()).collect();
        let frames: Vec<Option<Rect>> = pending.iter().map(|(raw, _)| raw.frame).collect();
        let attributed = attribute(&titles, &frames, known);
        for ((raw, pid), attributed) in pending.into_iter().zip(attributed) {
            let path = registered.iter().find(|(element, _)| *element == raw.element).map(|(_, path)| path.clone()).or(attributed);
            all.push(Window {
                element: raw.element,
                tab: None,
                info: WindowInfo { app: WindowApp::Cursor, pid, title: raw.title, is_minimized: raw.minimized, path },
            });
        }
    }
    all
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToggleOutcome {
    Opened,
    Minimized,
    Restored,
}

/// Launches Cursor for worktree folders and drives its windows, and the tracked terminals',
/// through the desktop.
pub struct Controller<D: Desktop> {
    pub desktop: D,
    pub app_path: String,
    /// The frame new Cursor windows get.
    pub window_size: WindowSize,
    /// The frame new terminal windows get.
    pub terminal_window_size: WindowSize,
    /// Bundle ids of the terminals whose windows are tracked alongside Cursor's: every installed
    /// one, since a worktree can be opened in any of them.
    pub terminal_bundle_ids: Vec<String>,
    /// Where Cursor keeps its record of its windows.
    pub storage: PathBuf,
    state: workspace_state::Reader,
    /// Windows this app opened, by folder, while Cursor's record has not caught up with them.
    registered: Vec<(D::Element, String)>,
}

impl<D: Desktop> Controller<D> {
    pub fn new(desktop: D, app_path: &str) -> Controller<D> {
        Controller {
            desktop,
            app_path: app_path.to_string(),
            window_size: WindowSize::Large,
            terminal_window_size: WindowSize::Large,
            terminal_bundle_ids: Vec::new(),
            storage: workspace_state::default_storage(),
            state: workspace_state::Reader::default(),
            registered: Vec::new(),
        }
    }

    pub fn is_installed(&self) -> bool {
        Path::new(&self.app_path).exists()
    }

    /// The `cursor` CLI shipped inside the app bundle (the script `/usr/local/bin/cursor` points at).
    pub fn cli_path(&self) -> Option<String> {
        // On Linux the app is its command.
        if !cfg!(target_os = "macos") {
            return Some(self.app_path.clone()).filter(|path| crate::shell::is_executable(Path::new(path)));
        }
        ["Contents/Resources/app/bin/cursor", "Contents/Resources/app/bin/code"]
            .iter()
            .map(|relative| Path::new(&self.app_path).join(relative))
            .find(|path| crate::shell::is_executable(path))
            .map(|path| path.to_string_lossy().into_owned())
    }

    // MARK: Windows

    /// All windows of Cursor and of the tracked terminals; none without Accessibility.
    pub fn windows(&mut self) -> Vec<Window<D::Element>> {
        if !self.desktop.trusted() {
            return Vec::new();
        }
        let known = self.state.open_windows(&self.storage);
        let mut found = enumerate(&self.desktop, &self.desktop.running(&self.app_path), WindowApp::Cursor, &known, &self.registered);
        // A registration outlives its window by nothing: once the window is gone, forget it.
        self.registered.retain(|(element, _)| found.iter().any(|w| w.element == *element));
        let terminals: Vec<i32> = self.terminal_bundle_ids.iter().flat_map(|id| self.desktop.running_bundle(id)).collect();
        found.extend(enumerate(&self.desktop, &terminals, WindowApp::Terminal, &[], &[]));
        found
    }

    /// Windows, of either app or one of them, that show any of the folders.
    pub fn windows_matching(&mut self, paths: &[String], app: Option<WindowApp>) -> Vec<Window<D::Element>> {
        if paths.is_empty() {
            return Vec::new();
        }
        self.windows()
            .into_iter()
            .filter(|w| app.is_none_or(|app| w.info.app == app) && paths.iter().any(|path| w.info.matches(path)))
            .collect()
    }

    // MARK: Opening

    pub fn open(&self, folder: &str) -> Result<(), String> {
        if !self.is_installed() {
            return Err(format!("Cursor was not found at {}. Set the path in Settings → Opening & Windows.", self.app_path));
        }
        if let Some(cli) = self.cli_path() {
            if self.desktop.run(&cli, &["--new-window", folder]).unwrap_or(false) {
                return Ok(());
            }
        }
        match self.open_with(&self.app_path, folder) {
            Ok(true) => Ok(()),
            Ok(false) => Err(format!("open -a Cursor failed for {folder}")),
            Err(error) => Err(error),
        }
    }

    fn open_with(&self, app: &str, target: &str) -> Result<bool, String> {
        let (program, args) = crate::platform::open_with_command(app, target);
        self.desktop.run(&program, &args.iter().map(String::as_str).collect::<Vec<_>>())
    }

    /// One file in Cursor, in whichever window Cursor gives it: the system's own way of opening
    /// a document with an app.
    pub fn open_file(&self, file: &str) -> Result<(), String> {
        if !self.is_installed() {
            return Err(format!("Cursor was not found at {}. Set the path in Settings → Opening & Windows.", self.app_path));
        }
        match self.open_with(&self.app_path, file) {
            Ok(true) => Ok(()),
            Ok(false) => Err(format!("Could not open the file in Cursor: {file}")),
            Err(error) => Err(error),
        }
    }

    /// Opens every folder in its own Cursor window, optionally spawning a terminal in each.
    /// Each window is recognised by its folder.
    pub fn open_all(&mut self, folders: &[String], open_terminal: bool) -> Result<(), String> {
        let trusted = self.desktop.trusted();
        for folder in folders {
            let one = std::slice::from_ref(folder);
            let existing = if trusted { self.windows_matching(one, Some(WindowApp::Cursor)) } else { Vec::new() };
            self.open(folder)?;
            if !trusted {
                self.desktop.pause(700);
                continue;
            }
            // Wait for the window so sequential opens land in separate windows, note which one it
            // is and give it the configured frame, then (optionally) ask Cursor for a fresh terminal.
            let appeared = self.wait_for_window(folder, existing.len(), 25.0);
            if appeared {
                self.note_new_window(folder, &existing);
            }
            if appeared && open_terminal {
                self.desktop.pause(1500);
                self.send_new_terminal_shortcut(last_component(folder));
            }
        }
        Ok(())
    }

    /// Open when nothing is open, minimize when visible, restore when everything is minimized.
    pub fn toggle(&mut self, folders: &[String], open_terminal: bool) -> Result<ToggleOutcome, String> {
        let existing = self.windows_matching(folders, None);
        if existing.is_empty() {
            self.open_all(folders, open_terminal)?;
            return Ok(ToggleOutcome::Opened);
        }
        if existing.iter().any(|w| !w.info.is_minimized) {
            for window in &existing {
                self.desktop.set_minimized(&window.element, true);
            }
            return Ok(ToggleOutcome::Minimized);
        }
        self.restore(&existing);
        Ok(ToggleOutcome::Restored)
    }

    pub fn minimize_all(&mut self, paths: &[String]) {
        for window in self.windows_matching(paths, None) {
            self.desktop.set_minimized(&window.element, true);
        }
    }

    /// Unminimizes and raises the matching windows and brings their apps forward.
    pub fn restore_all(&mut self, paths: &[String]) {
        let windows = self.windows_matching(paths, None);
        self.restore(&windows);
    }

    pub fn bring_to_front(&mut self, paths: &[String]) {
        self.restore_all(paths);
    }

    fn restore(&self, windows: &[Window<D::Element>]) {
        let mut pids = Vec::new();
        for window in windows {
            self.desktop.set_minimized(&window.element, false);
            self.desktop.raise(&window.element);
            if let Some(tab) = &window.tab {
                self.desktop.press(tab);
            }
            if !pids.contains(&window.info.pid) {
                pids.push(window.info.pid);
            }
        }
        for pid in pids {
            self.desktop.activate(pid);
        }
    }

    /// Closes every matching window and tab. A plain window gets its close button pressed
    /// (unminimized first, since a minimized window ignores the press); a tab is closed on its own.
    pub fn close_all(&mut self, paths: &[String]) {
        let matches = self.windows_matching(paths, None);
        for window in matches.iter().filter(|w| w.tab.is_some()) {
            self.close_tab(window);
        }
        for window in matches.iter().filter(|w| w.tab.is_none()) {
            if window.info.is_minimized {
                self.desktop.set_minimized(&window.element, false);
            }
            self.desktop.press_close(&window.element);
        }
    }

    /// Every window title and every tab title a process shows right now.
    fn all_titles(&self, pid: i32) -> Vec<String> {
        self.desktop
            .windows(pid, true)
            .into_iter()
            .flat_map(|raw| {
                let tabs = raw.tabs.map(|(_, tabs)| tabs.into_iter().map(|(_, title)| title).collect::<Vec<_>>()).unwrap_or_default();
                std::iter::once(raw.title).chain(tabs)
            })
            .collect()
    }

    /// Closes one native tab. Every native tab is its own window with its own close button, so
    /// pressing "the window's" close button closes whichever tab that window is, not the selected
    /// one: select the tab so its window is listed, find the window titled like the tab, and
    /// press that one's close button. Accessibility actions work while the terminal is not the
    /// active app (keystrokes, menu items and the tab bar's close button do not).
    pub fn close_tab(&self, window: &Window<D::Element>) {
        if window.info.is_minimized {
            self.desktop.set_minimized(&window.element, false);
        }
        let (pid, title) = (window.info.pid, &window.info.title);
        for _ in 0..3 {
            if let Some(tab) = &window.tab {
                self.desktop.press(tab);
            }
            self.desktop.pause(400);
            let Some(target) = self.desktop.windows(pid, false).into_iter().find(|raw| raw.title == *title) else {
                if self.all_titles(pid).contains(title) {
                    continue;
                }
                return; // nothing carries that title any more: closed
            };
            self.desktop.press_close(&target.element);
            self.desktop.pause(600);
            if !self.all_titles(pid).contains(title) {
                return;
            }
        }
    }

    fn wait_for_window(&mut self, path: &str, previous: usize, timeout: f64) -> bool {
        let deadline = self.desktop.now() + timeout;
        let one = [path.to_string()];
        while self.desktop.now() < deadline {
            if self.windows_matching(&one, Some(WindowApp::Cursor)).len() > previous {
                return true;
            }
            self.desktop.pause(250);
        }
        false
    }

    /// Notes which window a just-opened folder got — so a same-named folder elsewhere cannot
    /// claim it while Cursor's own record has not caught up (that record is written when the
    /// window loses focus, which a window opened a moment ago has not yet done) — and gives it
    /// the configured frame, on the screen it appeared on.
    fn note_new_window(&mut self, path: &str, existing: &[Window<D::Element>]) {
        // Electron settles the frame a moment after the window shows; resizing earlier gets undone.
        self.desktop.pause(400);
        let now = self.windows_matching(&[path.to_string()], Some(WindowApp::Cursor));
        let fresh: Vec<&Window<D::Element>> = now.iter().filter(|w| !existing.iter().any(|e| e.element == w.element)).collect();
        let Some(window) = fresh.first().copied().or(now.first()) else { return };
        if fresh.len() == 1 {
            self.registered.retain(|(element, _)| *element != window.element);
            self.registered.push((window.element.clone(), path.to_string()));
        }
        if self.window_size == WindowSize::AppDefault {
            return;
        }
        // Cursor drops the request while the window is still settling: set, check, try again.
        for _ in 0..8 {
            if self.desktop.set_frame(&window.element, self.window_size) {
                return;
            }
            self.desktop.pause(300);
        }
    }

    // MARK: Terminals

    /// Opens `folders` in `app`. Terminals that stack opened folders as tabs of their current
    /// window (Ghostty, Warp, …) first get a fresh window (⌘N) so one pod's terminals form their
    /// own tab group and another pod's minimize / close cannot touch them; the blank tab the new
    /// window starts with is closed afterwards. Other terminals just get one window per folder.
    pub fn open_terminal_group(&mut self, folders: &[String], app: &TerminalApp) {
        let trusted = self.desktop.trusted();
        let open = |desktop: &D, folder: &str| {
            let (program, args) = crate::platform::open_with_command(&app.path, folder);
            let _ = desktop.run(&program, &args.iter().map(String::as_str).collect::<Vec<_>>());
        };
        let process = self.desktop.running_bundle(&app.bundle_id).first().copied();
        let (true, true, Some(pid)) = (app.opens_as_tabs && !folders.is_empty(), trusted, process) else {
            // One window per folder (or the terminal's first launch): open each, wait for its
            // window, give it the configured frame.
            for folder in folders {
                let one = std::slice::from_ref(folder);
                let existing = if trusted { self.windows_matching(one, Some(WindowApp::Terminal)) } else { Vec::new() };
                open(&self.desktop, folder);
                if !trusted {
                    continue;
                }
                let mut fresh = Vec::new();
                let deadline = self.desktop.now() + 8.0;
                while self.desktop.now() < deadline {
                    fresh = self.windows_matching(one, Some(WindowApp::Terminal));
                    fresh.retain(|w| !existing.iter().any(|e| e.element == w.element));
                    if !fresh.is_empty() {
                        break;
                    }
                    self.desktop.pause(200);
                }
                for window in &fresh {
                    self.resize_terminal_window(&window.element);
                }
            }
            return;
        };
        let before = self.desktop.windows(pid, false).len();
        let titles_before: HashSet<String> = self.all_titles(pid).into_iter().collect();
        let mut got_new_window = before == 0; // a fresh launch makes its own window from the first folder
        if before > 0 {
            // Ask for a new window: the menu item first (no focus needed), then ⌘N after
            // activating the app (works when the request comes from the frontmost app).
            self.desktop.press_menu_item(pid, "New Window");
            got_new_window = self.wait_for_window_count(before, pid, 3.0);
            if !got_new_window {
                self.desktop.activate(pid);
                self.desktop.pause(400);
                if self.desktop.frontmost() == Some(pid) {
                    self.desktop.keystroke(pid, keys::N, keys::COMMAND);
                    got_new_window = self.wait_for_window_count(before, pid, 3.0);
                }
            }
        }
        for folder in folders {
            let name = last_component(folder);
            let naming = |titles: Vec<String>| titles.iter().filter(|title| title_matches(title, name)).count();
            let count = naming(self.all_titles(pid));
            open(&self.desktop, folder);
            // Wait until it shows up: opening the next folder too early has dropped one.
            let deadline = self.desktop.now() + 6.0;
            while self.desktop.now() < deadline {
                if naming(self.all_titles(pid)) > count {
                    break;
                }
                self.desktop.pause(200);
            }
            self.desktop.pause(400);
        }
        // Size the pod's window (the tabs share it), then close the blank tab the new window
        // started with. Only tabs that did not exist before this began are candidates, so nothing
        // of another pod can ever be touched, and nothing is closed at all when no new window was
        // obtained.
        self.desktop.pause(600);
        let entries = enumerate(&self.desktop, &[pid], WindowApp::Terminal, &[], &[]);
        let is_ours = |w: &Window<D::Element>| folders.iter().any(|folder| w.info.matches(folder));
        let Some(window) = entries.iter().find(|w| is_ours(w)).map(|w| w.element.clone()) else { return };
        self.resize_terminal_window(&window);
        if before == 0 || !got_new_window {
            return;
        }
        for stray in
            entries.iter().filter(|w| w.tab.is_some() && w.element == window && !titles_before.contains(&w.info.title) && !is_ours(w))
        {
            self.close_tab(stray);
        }
    }

    fn wait_for_window_count(&self, above: usize, pid: i32, seconds: f64) -> bool {
        let deadline = self.desktop.now() + seconds;
        while self.desktop.now() < deadline {
            if self.desktop.windows(pid, false).len() > above {
                return true;
            }
            self.desktop.pause(150);
        }
        false
    }

    fn resize_terminal_window(&self, window: &D::Element) {
        if self.terminal_window_size == WindowSize::AppDefault {
            return;
        }
        self.desktop.pause(300);
        for _ in 0..8 {
            if self.desktop.set_frame(window, self.terminal_window_size) {
                return;
            }
            self.desktop.pause(300);
        }
    }

    /// Sends Ctrl+Shift+` ("Terminal: Create New Terminal") to Cursor's focused window, but only
    /// if that window belongs to the folder just opened.
    fn send_new_terminal_shortcut(&self, slug: &str) {
        let Some(pid) = self.desktop.running(&self.app_path).first().copied() else { return };
        self.desktop.activate(pid);
        self.desktop.pause(400);
        if self.desktop.focused_title(pid).is_some_and(|title| !title_matches(&title, slug)) {
            return;
        }
        if self.desktop.frontmost() != Some(pid) {
            return;
        }
        self.desktop.keystroke(pid, keys::GRAVE, keys::CONTROL | keys::SHIFT);
    }

    /// Opens (or fronts) the folder in Cursor with a terminal panel, then types `command` into
    /// that panel: the clipboard carries the text, ⌘V pastes it and Return runs it. This is how
    /// an agent session is picked up inside Cursor — the same `claude --resume …` a terminal
    /// would run, typed for you. False when the keystrokes could not be sent (no Accessibility,
    /// or Cursor not running), in which case the command is left on the clipboard.
    pub fn open_with_command(&mut self, folder: &str, command: &str) -> Result<bool, String> {
        let one = [folder.to_string()];
        if self.windows_matching(&one, Some(WindowApp::Cursor)).is_empty() {
            self.open_all(&one, false)?;
            self.desktop.pause(1200);
        } else {
            self.bring_to_front(&one);
            self.desktop.pause(400);
        }
        self.desktop.copy(command);
        let Some(pid) = self.desktop.running(&self.app_path).first().copied().filter(|_| self.desktop.trusted()) else { return Ok(false) };
        self.send_new_terminal_shortcut(last_component(folder));
        // The panel's shell needs a moment to start and take focus before it can take a paste.
        self.desktop.pause(1600);
        self.desktop.keystroke(pid, keys::V, keys::COMMAND);
        self.desktop.pause(250);
        self.desktop.keystroke(pid, keys::RETURN, 0);
        Ok(true)
    }
}

// MARK: What the engine keeps

/// How many windows a worktree has, and how many of them are minimized.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WindowState {
    pub open: usize,
    pub minimized: usize,
}

impl WindowState {
    pub fn is_open(&self) -> bool {
        self.open > 0
    }

    pub fn all_minimized(&self) -> bool {
        self.open > 0 && self.minimized == self.open
    }
}

/// Cursor as Settings has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorSettings {
    pub app_path: String,
    pub open_terminal_on_launch: bool,
    pub window_size: WindowSize,
    pub terminal_window_size: WindowSize,
}

impl Engine {
    pub fn cursor_settings(&self) -> CursorSettings {
        let settings = self.state.extra.get("settings");
        let size = |key: &str| settings.and_then(|s| s[key].as_str()).and_then(WindowSize::from_raw).unwrap_or(WindowSize::Large);
        CursorSettings {
            app_path: settings
                .and_then(|s| s["cursorAppPath"].as_str())
                .map(str::to_string)
                .unwrap_or_else(crate::platform::default_editor),
            open_terminal_on_launch: settings.and_then(|s| s["openTerminalOnLaunch"].as_bool()).unwrap_or(true),
            window_size: size("cursorWindowSize"),
            terminal_window_size: size("terminalWindowSize"),
        }
    }

    /// Every worktree path a Cursor or terminal window could belong to: each scanned worktree,
    /// across every project that has been scanned. By path, not folder name: two repositories
    /// called the same in different places must never share a window.
    pub fn tracked_paths(&self) -> Vec<String> {
        let mut paths: Vec<String> =
            self.scans.values().flat_map(|scan| scan.worktrees.values().flatten()).map(|w| w.path.clone()).collect();
        paths.sort();
        paths.dedup();
        paths
    }

    /// Takes what the desktop shows now. Written only when it differs, so nothing watching the
    /// counts is told about a look that found the same windows. True when it changed.
    pub fn note_windows(&mut self, trusted: bool, windows: &[WindowInfo]) -> bool {
        let fresh: HashMap<String, WindowState> = if trusted {
            self.tracked_paths()
                .into_iter()
                .map(|path| {
                    let matching: Vec<&WindowInfo> = windows.iter().filter(|w| w.matches(&path)).collect();
                    let state = WindowState { open: matching.len(), minimized: matching.iter().filter(|w| w.is_minimized).count() };
                    (path, state)
                })
                .collect()
        } else {
            HashMap::new()
        };
        let changed = trusted != self.accessibility_trusted || fresh != self.window_states;
        self.accessibility_trusted = trusted;
        if fresh != self.window_states {
            self.window_states = fresh;
        }
        changed
    }

    /// A pod's windows, over its members; `None` when nothing is known of any of them.
    pub fn window_state_of(&self, pod: &Pod) -> Option<WindowState> {
        let known: Vec<&WindowState> = pod.member_paths().iter().filter_map(|path| self.window_states.get(path)).collect();
        (!known.is_empty())
            .then(|| WindowState { open: known.iter().map(|s| s.open).sum(), minimized: known.iter().map(|s| s.minimized).sum() })
    }

    /// How many of the pod's members have a window.
    pub fn open_member_count(&self, pod: &Pod) -> usize {
        pod.members.iter().filter(|m| self.window_states.get(&m.worktree.path).is_some_and(WindowState::is_open)).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;

    fn work() -> OpenWindow {
        OpenWindow { path: "/Users/me/Projects/Acme/baboon".into(), frame: Some(Rect::new(66.0, 103.0, 1526.0, 954.0)) }
    }

    fn personal() -> OpenWindow {
        OpenWindow { path: "/Users/me/personal/baboon".into(), frame: Some(Rect::new(432.0, 81.0, 1159.0, 918.0)) }
    }

    fn other() -> OpenWindow {
        OpenWindow { path: "/Users/me/personal/sketches".into(), frame: Some(Rect::new(10.0, 10.0, 800.0, 600.0)) }
    }

    fn titles(list: &[&str]) -> Vec<String> {
        list.iter().map(|t| t.to_string()).collect()
    }

    fn info(title: &str, app: WindowApp, path: Option<&str>) -> WindowInfo {
        WindowInfo { app, pid: 1, title: title.into(), is_minimized: false, path: path.map(str::to_string) }
    }

    #[test]
    fn cursors_record_of_its_windows_is_read_for_paths_and_frames() {
        let json = json!({ "windowsState": {
            "lastActiveWindow": { "folder": "file:///Users/me/Projects/Acme/baboon-sh" },
            "openedWindows": [
                { "folder": "file:///Users/me/Projects/Acme/baboon-sh", "uiState": { "mode": 1, "x": 66, "y": 103, "width": 1526, "height": 954 } },
                { "folder": "file:///Users/me/personal/with%20space/sketches", "uiState": { "mode": 0 } },
                { "folder": "vscode-remote://ssh/somewhere" },
                { "workspace": { "id": "abc", "configPath": "file:///Users/me/x.code-workspace" } },
                {},
            ],
        }});
        let windows = workspace_state::parse(&json);
        assert_eq!(
            windows.iter().map(|w| w.path.as_str()).collect::<Vec<_>>(),
            ["/Users/me/Projects/Acme/baboon-sh", "/Users/me/personal/with space/sketches"]
        );
        assert_eq!(windows[0].frame, Some(Rect::new(66.0, 103.0, 1526.0, 954.0)));
        assert_eq!(windows[1].frame, None, "a frame needs all four numbers");
        assert!(workspace_state::parse(&json!({})).is_empty());
        assert_eq!(file_url_path("file://localhost/a/./b/../c%2Fd/").as_deref(), Some("/a/c/d"));
        assert_eq!(file_url_path("file:///caf%C3%A9%"), Some("/café%".into()));
        assert_eq!(file_url_path("/plain/path"), None);

        // Re-read only when the file changes.
        let file = std::env::temp_dir().join(format!("baboon-cursor-storage-{}.json", std::process::id()));
        std::fs::write(&file, json.to_string()).unwrap();
        let mut reader = workspace_state::Reader::default();
        assert_eq!(reader.open_windows(&file).len(), 2);
        std::fs::write(&file, r#"{"windowsState":{"openedWindows":[{"folder":"file:///only/one"}]}}"#).unwrap();
        assert_eq!(reader.open_windows(&file).iter().map(|w| w.path.as_str()).collect::<Vec<_>>(), ["/only/one"]);
        std::fs::remove_file(&file).unwrap();
        assert!(reader.open_windows(&file).is_empty());
    }

    #[test]
    fn a_unique_name_is_attributed_outright() {
        let paths =
            attribute(&titles(&["main.swift — baboon", "node — sketches", "2.1.263 — baboon-sh"]), &[None, None, None], &[work(), other()]);
        assert_eq!(paths, [Some(work().path), Some(other().path), None]);
    }

    #[test]
    fn same_named_folders_are_told_apart_by_frame() {
        let both = titles(&["a.ts — baboon", "b.ts — baboon"]);
        let paths = attribute(
            &both,
            &[Some(Rect::new(433.0, 80.0, 1159.0, 918.0)), Some(Rect::new(66.0, 103.0, 1526.0, 954.0))],
            &[work(), personal()],
        );
        assert_eq!(paths, [Some(personal().path), Some(work().path)]);
        // A frame that matches neither record (moved since it was written) settles nothing.
        let moved = attribute(&both, &[Some(Rect::new(900.0, 900.0, 500.0, 500.0)), work().frame], &[work(), personal()]);
        assert_eq!(moved, [None, Some(work().path)]);
    }

    #[test]
    fn a_record_that_has_not_caught_up_leaves_the_new_window_unattributed() {
        // Two windows named baboon but the record knows one: the one at its frame is it; the
        // other is not simply assumed to be it as well.
        let two = titles(&["baboon", "baboon"]);
        assert_eq!(attribute(&two, &[work().frame, Some(Rect::new(500.0, 500.0, 900.0, 700.0))], &[work()]), [Some(work().path), None]);
        // With no frames to go on, neither can be told.
        assert_eq!(attribute(&two, &[None, None], &[work()]), [None, None]);
    }

    #[test]
    fn a_folder_path_in_the_title_wins() {
        let dir = std::env::temp_dir().join(format!("baboon-title-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().trim_end_matches('/').to_string();
        assert_eq!(attribute(&[format!("main.swift — {path}")], &[None], &[]), [Some(path.clone())]);
        // A file path (Cursor's ${activeEditorLong}) is not a folder and settles nothing.
        assert_eq!(attribute(&[format!("{path}/main.swift — baboon")], &[None], &[]), [None]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn matching_goes_by_path_when_known_and_by_name_otherwise() {
        let known = info("main.swift — baboon", WindowApp::Cursor, Some(&work().path));
        assert!(known.matches(&work().path));
        assert!(!known.matches(&personal().path), "the same name elsewhere is not this window");
        assert!(known.matches("/Users/me/Projects/Acme/Baboon/"), "case and a trailing slash do not matter");
        assert!(same_folder("/private/tmp/x", "/tmp/x"));

        let unknown = info("main.swift — baboon", WindowApp::Cursor, None);
        assert!(unknown.matches(&work().path));
        assert!(unknown.matches(&personal().path), "by name alone, as before, until the record catches up");
        assert!(!unknown.matches(&other().path));

        assert!(title_matches("● route.ts - Demo-50 - Cursor", "demo-50"));
        assert!(title_matches("~/…/baboon.demo-50", "baboon.demo-50") && title_matches("baboon.demo-50 (zsh)", "baboon.demo-50"));
        assert!(!title_matches("baboon.demo-505 — zsh", "baboon.demo-50") && !title_matches("xbaboon", "baboon"));
    }

    #[test]
    fn terminal_titles_yield_a_path_only_when_whole() {
        let home = std::env::var("HOME").unwrap();
        assert_eq!(
            path_in_title("~/Projects/Acme/baboon.worktrees/baboon.demo-1 — zsh"),
            Some(format!("{home}/Projects/Acme/baboon.worktrees/baboon.demo-1"))
        );
        assert_eq!(path_in_title("/tmp/x/ — -zsh — 80×24").as_deref(), Some("/tmp/x"));
        assert_eq!(path_in_title("~/…/baboon.demo-1"), None, "abbreviated: only the name is known");
        assert_eq!(path_in_title("baboon.demo-1 — -zsh — 80×24"), None);
        assert_eq!(path_in_title("route.ts — demo-50 — Cursor"), None);

        let terminal = info("baboon.demo-1 — -zsh — 80×24", WindowApp::Terminal, Some("/Users/me/personal/baboon.worktrees/baboon.demo-1"));
        assert!(!terminal.matches("/Users/me/Projects/Acme/baboon.worktrees/baboon.demo-1"));
        assert!(terminal.matches("/Users/me/personal/baboon.worktrees/baboon.demo-1"));
    }

    #[test]
    fn frames_grow_through_the_range_and_stay_centred() {
        let visible = Rect::new(0.0, 25.0, 1728.0, 1059.0); // a 16:10 laptop
        assert_eq!(WindowSize::AppDefault.frame_in(visible), None);
        assert_eq!(WindowSize::Fill.frame_in(visible), Some(visible));
        let mut previous = Rect::new(0.0, 0.0, 0.0, 0.0);
        for size in [WindowSize::Small, WindowSize::Medium, WindowSize::Large, WindowSize::ExtraLarge, WindowSize::Fill] {
            let frame = size.frame_in(visible).unwrap();
            assert!(
                frame.x >= visible.x && frame.y >= visible.y && frame.x + frame.width <= 1728.0 && frame.y + frame.height <= 1084.0,
                "{} fits the screen",
                size.title()
            );
            assert!(frame.width > previous.width && frame.height > previous.height, "{} is bigger than the size before", size.title());
            assert!(
                (frame.x + frame.width / 2.0 - 864.0).abs() <= 1.0 && (frame.y + frame.height / 2.0 - 554.5).abs() <= 1.0,
                "{} is centred",
                size.title()
            );
            previous = frame;
        }
        let large = WindowSize::Large.frame_in(visible).unwrap();
        assert_eq!((large.width, large.height), (1521.0, 953.0));

        // Big sizes keep an editor's shape on ultrawides.
        let ultrawide = Rect::new(0.0, 25.0, 5760.0, 1590.0);
        let large = WindowSize::Large.frame_in(ultrawide).unwrap();
        assert_eq!((large.width, large.height), (2719.0, 1431.0), "1.9 × height, not 88% of 5760");
        let small = WindowSize::Small.frame_in(ultrawide).unwrap();
        assert_eq!((small.width, small.height), (1526.0, 954.0));
        assert_eq!(WindowSize::from_raw("extraLarge"), Some(WindowSize::ExtraLarge));
        assert_eq!(WindowSize::from_raw("huge"), None);

        // On the screen the window is on, in Accessibility's flipped coordinates.
        let laptop = Screen { frame: Rect::new(0.0, 0.0, 1728.0, 1117.0), visible: Rect::new(0.0, 0.0, 1728.0, 1084.0) };
        let beside = Screen { frame: Rect::new(1728.0, 0.0, 1000.0, 1000.0), visible: Rect::new(1728.0, 0.0, 1000.0, 1000.0) };
        assert_eq!(
            target_frame(WindowSize::Fill, &[laptop, beside], (100.0, 100.0)),
            Some(Rect::new(0.0, 33.0, 1728.0, 1084.0)),
            "under the menu bar"
        );
        assert_eq!(target_frame(WindowSize::Fill, &[laptop, beside], (2000.0, 300.0)), Some(Rect::new(1728.0, 117.0, 1000.0, 1000.0)));
        assert_eq!(target_frame(WindowSize::AppDefault, &[laptop], (0.0, 0.0)), None);
        assert_eq!(target_frame(WindowSize::Fill, &[], (0.0, 0.0)), None);
    }

    // MARK: A desktop that is not there

    #[derive(Clone)]
    struct FakeWindow {
        id: u32,
        pid: i32,
        title: String,
        minimized: bool,
        frame: Rect,
        document: String,
        /// The native tab group the window belongs to.
        group: Option<u32>,
    }

    #[derive(Default)]
    struct World {
        trusted: bool,
        cursor: Vec<i32>,
        windows: Vec<FakeWindow>,
        /// Tab groups: their tabs as (id, title). Every window of a group lists the same tabs.
        groups: HashMap<u32, Vec<(u32, String)>>,
        /// Windows that appear once the clock passes a time: what `open` starts.
        arriving: Vec<(f64, FakeWindow)>,
        clock: f64,
        next: u32,
        frontmost: Option<i32>,
        log: Vec<String>,
        clipboard: String,
        /// How many frame requests a new window drops before taking one.
        frames_dropped: u32,
        /// Running terminals: (bundle id, pid).
        terminals: Vec<(String, i32)>,
        /// Whether a terminal's "New Window" menu item works.
        new_window_menu: bool,
    }

    #[derive(Default)]
    struct Fake(RefCell<World>);

    impl Fake {
        fn window(&self, pid: i32, title: &str) -> u32 {
            let mut world = self.0.borrow_mut();
            world.next += 1;
            let id = world.next;
            world.windows.push(FakeWindow {
                id,
                pid,
                title: title.into(),
                minimized: false,
                frame: Rect::new(0.0, 0.0, 800.0, 600.0),
                document: String::new(),
                group: None,
            });
            id
        }

        fn log(&self) -> Vec<String> {
            std::mem::take(&mut self.0.borrow_mut().log)
        }

        fn edit(&self, id: u32, change: impl FnOnce(&mut FakeWindow)) {
            change(self.0.borrow_mut().windows.iter_mut().find(|w| w.id == id).unwrap());
        }
    }

    impl Desktop for &Fake {
        type Element = u32;

        fn trusted(&self) -> bool {
            self.0.borrow().trusted
        }

        fn running(&self, _app_path: &str) -> Vec<i32> {
            self.0.borrow().cursor.clone()
        }

        fn running_bundle(&self, identifier: &str) -> Vec<i32> {
            self.0.borrow().terminals.iter().filter(|(id, _)| id == identifier).map(|(_, pid)| *pid).collect()
        }

        fn press_menu_item(&self, pid: i32, title: &str) -> bool {
            let mut world = self.0.borrow_mut();
            world.log.push(format!("menu {pid} {title}"));
            if !world.new_window_menu {
                return false;
            }
            // A new window of a tabbing terminal: its own tab group, one blank tab.
            world.next += 2;
            let (id, group) = (world.next, world.next + 1000);
            world.groups.insert(group, vec![(id - 1, "~".to_string())]);
            world.windows.push(FakeWindow {
                id,
                pid,
                title: "~".into(),
                minimized: false,
                frame: Rect::new(0.0, 0.0, 800.0, 600.0),
                document: String::new(),
                group: Some(group),
            });
            true
        }

        fn windows(&self, pid: i32, tabs: bool) -> Vec<RawWindow<u32>> {
            let world = self.0.borrow();
            world
                .windows
                .iter()
                .filter(|w| w.pid == pid)
                .map(|w| RawWindow {
                    element: w.id,
                    title: w.title.clone(),
                    minimized: w.minimized,
                    frame: Some(w.frame),
                    document: w.document.clone(),
                    tabs: if tabs { w.group.map(|group| (group, world.groups[&group].clone())) } else { None },
                })
                .collect()
        }

        fn set_minimized(&self, window: &u32, minimized: bool) {
            self.edit(*window, |w| w.minimized = minimized);
            self.0.borrow_mut().log.push(format!("{} {window}", if minimized { "minimize" } else { "unminimize" }));
        }

        fn raise(&self, window: &u32) {
            self.0.borrow_mut().log.push(format!("raise {window}"));
        }

        fn press(&self, element: &u32) {
            let mut world = self.0.borrow_mut();
            world.log.push(format!("press {element}"));
            // Selecting a tab makes its own window the one listed under the tab's title.
            let found = world
                .groups
                .iter()
                .find_map(|(group, tabs)| tabs.iter().find(|(id, _)| id == element).map(|(_, title)| (*group, title.clone())));
            if let Some((group, title)) = found {
                world.windows.iter_mut().find(|w| w.group == Some(group)).unwrap().title = title;
            }
        }

        fn press_close(&self, window: &u32) {
            let mut world = self.0.borrow_mut();
            world.log.push(format!("close {window}"));
            let Some(index) = world.windows.iter().position(|w| w.id == *window) else { return };
            // A window with tabs loses the tab showing; a plain one goes.
            let title = world.windows[index].title.clone();
            match world.windows[index].group.filter(|group| world.groups[group].len() > 1) {
                Some(group) => {
                    let tabs = world.groups.get_mut(&group).unwrap();
                    tabs.retain(|(_, tab)| *tab != title);
                    let next = tabs[0].1.clone();
                    world.windows[index].title = next;
                }
                None => {
                    world.windows.remove(index);
                }
            }
        }

        fn set_frame(&self, window: &u32, size: WindowSize) -> bool {
            let mut world = self.0.borrow_mut();
            world.log.push(format!("frame {window} {}", size.raw()));
            if world.frames_dropped > 0 {
                world.frames_dropped -= 1;
                return false;
            }
            true
        }

        fn activate(&self, pid: i32) {
            let mut world = self.0.borrow_mut();
            world.frontmost = Some(pid);
            world.log.push(format!("activate {pid}"));
        }

        fn frontmost(&self) -> Option<i32> {
            self.0.borrow().frontmost
        }

        fn focused_title(&self, pid: i32) -> Option<String> {
            self.0.borrow().windows.iter().rev().find(|w| w.pid == pid).map(|w| w.title.clone())
        }

        fn keystroke(&self, pid: i32, key: u16, flags: u64) {
            self.0.borrow_mut().log.push(format!("key {pid} {key:#x} {flags:#x}"));
        }

        fn run(&self, program: &str, args: &[&str]) -> Result<bool, String> {
            let mut world = self.0.borrow_mut();
            world.log.push(format!("run {} {}", last_component(program), args.join(" ")));
            if program.ends_with("/cursor") {
                return Ok(false); // the CLI fails: `open -a` is the fallback
            }
            let folder = args.last().unwrap();
            // A terminal: a tab in its newest window when it has tab groups, else a window whose
            // document is the folder.
            if let Some(pid) = world.terminals.iter().find(|(id, _)| args[1].contains(id.as_str())).map(|(_, pid)| *pid) {
                world.next += 1;
                let id = world.next;
                let group = world.windows.iter().rev().find(|w| w.pid == pid).and_then(|w| w.group);
                match group {
                    Some(group) => world.groups.get_mut(&group).unwrap().push((id, format!("~/…/{}", last_component(folder)))),
                    None => world.windows.push(FakeWindow {
                        id,
                        pid,
                        title: "zsh — 80×24".into(),
                        minimized: false,
                        frame: Rect::new(0.0, 0.0, 800.0, 600.0),
                        document: format!("file://{folder}/"),
                        group: None,
                    }),
                }
                return Ok(true);
            }
            // Cursor: the window shows up a second later, titled for the folder.
            world.next += 1;
            let (id, at, pid) = (world.next, world.clock + 1.0, world.cursor[0]);
            world.arriving.push((
                at,
                FakeWindow {
                    id,
                    pid,
                    title: format!("Welcome — {}", last_component(folder)),
                    minimized: false,
                    frame: Rect::new(5.0, 5.0, 900.0, 700.0),
                    document: String::new(),
                    group: None,
                },
            ));
            Ok(true)
        }

        fn copy(&self, text: &str) {
            self.0.borrow_mut().clipboard = text.to_string();
        }

        fn pause(&self, milliseconds: u64) {
            let mut world = self.0.borrow_mut();
            world.clock += milliseconds as f64 / 1000.0;
            let clock = world.clock;
            let (here, later): (Vec<_>, Vec<_>) = std::mem::take(&mut world.arriving).into_iter().partition(|(at, _)| *at <= clock);
            world.arriving = later;
            world.windows.extend(here.into_iter().map(|(_, window)| window));
        }

        fn now(&self) -> f64 {
            self.0.borrow().clock
        }
    }

    struct App(PathBuf);

    impl App {
        /// An app bundle on disk with the `cursor` CLI inside, so `open` finds it installed.
        fn new(name: &str) -> App {
            use std::os::unix::fs::PermissionsExt;
            let path = std::env::temp_dir().join(format!("baboon-windows-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            let bin = path.join("Cursor.app/Contents/Resources/app/bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join("cursor"), "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(bin.join("cursor"), std::fs::Permissions::from_mode(0o755)).unwrap();
            App(path)
        }

        fn controller<'a>(&self, fake: &'a Fake) -> Controller<&'a Fake> {
            let mut controller = Controller::new(fake, &self.0.join("Cursor.app").to_string_lossy());
            controller.storage = self.0.join("storage.json");
            controller
        }
    }

    impl Drop for App {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn trusted() -> Fake {
        let fake = Fake::default();
        fake.0.borrow_mut().trusted = true;
        fake.0.borrow_mut().cursor = vec![10];
        fake
    }

    #[test]
    fn windows_are_found_minimized_restored_and_closed_by_folder() {
        let (app, fake) = (App::new("basic"), trusted());
        let mut cursor = app.controller(&fake);
        let (api, web) = (fake.window(10, "main.rs — api.demo-1"), fake.window(10, "index.ts — web.demo-1"));
        fake.window(10, "notes — elsewhere");
        let folders = ["/p/api.worktrees/api.demo-1".to_string(), "/p/web.worktrees/web.demo-1".to_string()];
        assert_eq!(cursor.windows().len(), 3);
        assert_eq!(cursor.windows_matching(&folders, None).iter().map(|w| w.element).collect::<Vec<_>>(), [api, web]);
        assert!(cursor.windows_matching(&[], None).is_empty() && cursor.windows_matching(&folders, Some(WindowApp::Terminal)).is_empty());

        // Open → minimize → restore, as the pod's button cycles.
        assert_eq!(cursor.toggle(&folders, false), Ok(ToggleOutcome::Minimized));
        assert_eq!(fake.log(), [format!("minimize {api}"), format!("minimize {web}")]);
        assert_eq!(cursor.toggle(&folders, false), Ok(ToggleOutcome::Restored));
        assert_eq!(
            fake.log(),
            [
                format!("unminimize {api}"),
                format!("raise {api}"),
                format!("unminimize {web}"),
                format!("raise {web}"),
                "activate 10".to_string()
            ]
        );

        // A minimized window ignores its close button, so it is brought back first.
        fake.edit(web, |w| w.minimized = true);
        cursor.close_all(&folders);
        assert_eq!(fake.log(), [format!("close {api}"), format!("unminimize {web}"), format!("close {web}")]);
        assert_eq!(cursor.windows().iter().map(|w| w.info.title.as_str()).collect::<Vec<_>>(), ["notes — elsewhere"]);

        // Without Accessibility nothing is seen and nothing is done.
        fake.0.borrow_mut().trusted = false;
        assert!(cursor.windows().is_empty());
        cursor.minimize_all(&["/x/elsewhere".to_string()]);
        assert!(fake.log().is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn opening_waits_for_each_window_sizes_it_and_asks_for_a_terminal() {
        let (app, fake) = (App::new("open"), trusted());
        fake.0.borrow_mut().frames_dropped = 2;
        let mut cursor = app.controller(&fake);
        let folders = ["/p/api.worktrees/api.demo-2".to_string(), "/q/api.worktrees/api.demo-2".to_string()];
        assert_eq!(cursor.toggle(&folders[..1], true), Ok(ToggleOutcome::Opened));
        let log = fake.log();
        assert_eq!(
            log[..2],
            [
                "run cursor --new-window /p/api.worktrees/api.demo-2".to_string(),
                format!("run open -a {} /p/api.worktrees/api.demo-2", cursor.app_path)
            ]
        );
        assert_eq!(
            log[2..5],
            ["frame 1 large", "frame 1 large", "frame 1 large"],
            "Cursor drops the request while the window settles: asked until it takes"
        );
        assert_eq!(log[5..], ["activate 10", "key 10 0x32 0x60000"], "Ctrl+Shift+` for a fresh terminal");

        // The window this app opened is that folder's, though Cursor's record has not caught up
        // and a folder of the same name is elsewhere.
        let windows = cursor.windows();
        assert_eq!(windows[0].info.path.as_deref(), Some("/p/api.worktrees/api.demo-2"));
        assert!(!windows[0].info.matches(&folders[1]));
        assert_eq!(cursor.toggle(&folders[1..], false), Ok(ToggleOutcome::Opened), "so the same-named folder opens its own window");
        assert_eq!(cursor.windows().iter().map(|w| w.info.path.clone().unwrap()).collect::<Vec<_>>(), folders);
        fake.log();

        // The terminal shortcut is kept from a window that is not the folder's.
        fake.window(10, "something else");
        cursor.window_size = WindowSize::AppDefault;
        cursor.open_all(&["/p/web.worktrees/web.demo-2".to_string()], true).unwrap();
        // (the new window arrives after "something else", so it is the focused one: allowed)
        assert!(fake.log().iter().any(|l| l.starts_with("key ")));
        fake.window(10, "in front now");
        cursor.send_new_terminal_shortcut("web.demo-2");
        assert_eq!(fake.log(), ["activate 10"]);

        // Closed windows are forgotten, registration and all.
        cursor.close_all(&folders);
        assert!(cursor.windows_matching(&folders, None).is_empty());
        assert_eq!(
            cursor.registered.iter().map(|(_, path)| path.as_str()).collect::<Vec<_>>(),
            ["/p/web.worktrees/web.demo-2"],
            "only the window still open is remembered"
        );

        // Not installed: said, not attempted. Not trusted: opened without waiting on windows.
        let mut missing = Controller::new(&fake, "/Applications/No Such Cursor.app");
        assert_eq!(
            missing.open_all(&folders, false),
            Err("Cursor was not found at /Applications/No Such Cursor.app. Set the path in Settings → Opening & Windows.".to_string())
        );
        fake.0.borrow_mut().trusted = false;
        fake.log();
        cursor.open_all(&folders[..1], true).unwrap();
        assert_eq!(fake.log().len(), 2, "the two launch attempts and nothing else");
    }

    #[test]
    fn a_command_is_typed_into_cursors_terminal_or_left_on_the_clipboard() {
        let (app, fake) = (App::new("command"), trusted());
        let mut cursor = app.controller(&fake);
        let window = fake.window(10, "main.rs — api.demo-3");
        assert_eq!(cursor.open_with_command("/p/api.demo-3", "claude --resume abc"), Ok(true));
        assert_eq!(fake.0.borrow().clipboard, "claude --resume abc");
        assert_eq!(
            fake.log(),
            [
                format!("unminimize {window}"),
                format!("raise {window}"),
                "activate 10".into(),
                "activate 10".into(),
                "key 10 0x32 0x60000".into(),
                "key 10 0x9 0x100000".into(),
                "key 10 0x24 0x0".into()
            ]
        );
        // Without Accessibility the folder is opened and the command waits on the clipboard.
        fake.0.borrow_mut().trusted = false;
        assert_eq!(cursor.open_with_command("/p/api.demo-3", "codex resume x"), Ok(false));
        assert_eq!(fake.0.borrow().clipboard, "codex resume x");
        assert!(fake.log().iter().all(|line| line.starts_with("run ")));
    }

    #[test]
    fn a_terminals_tabs_are_windows_of_their_own() {
        let (app, fake) = (App::new("tabs"), trusted());
        let mut cursor = app.controller(&fake);
        cursor.terminal_bundle_ids = vec!["term".into()];
        fake.0.borrow_mut().terminals = vec![("term".into(), 20)];
        // One Ghostty window with three tabs — listed twice, as native tabs are — and a plain
        // Terminal window whose document is its working directory.
        let tabs =
            vec![(101, "~/p/api.worktrees/api.demo-4".to_string()), (102, "web.demo-4 (zsh)".to_string()), (103, "other".to_string())];
        fake.0.borrow_mut().groups.insert(100, tabs);
        let first = fake.window(20, "~/p/api.worktrees/api.demo-4");
        fake.edit(first, |w| w.group = Some(100));
        let twin = fake.window(20, "~/p/api.worktrees/api.demo-4");
        fake.edit(twin, |w| w.group = Some(100));
        let plain = fake.window(20, "zsh — 80×24");
        fake.edit(plain, |w| w.document = "file:///q/docs.demo-4/".into());

        let home = std::env::var("HOME").unwrap();
        let found = cursor.windows();
        assert_eq!(
            found.iter().map(|w| (w.element, w.tab, w.info.path.clone())).collect::<Vec<_>>(),
            [
                (first, Some(101), Some(format!("{home}/p/api.worktrees/api.demo-4"))),
                (first, Some(102), None),
                (first, Some(103), None),
                (plain, None, Some("/q/docs.demo-4".into()))
            ]
        );
        let web = cursor.windows_matching(&["/p/web.worktrees/web.demo-4".to_string()], Some(WindowApp::Terminal));
        assert_eq!(web.len(), 1);

        // Restoring a tab raises its window and selects it.
        cursor.restore_all(&["/p/web.worktrees/web.demo-4".to_string()]);
        assert_eq!(fake.log(), [format!("unminimize {first}"), format!("raise {first}"), "press 102".into(), "activate 20".into()]);

        // Closing one tab closes that tab alone: it is selected, and the window then titled
        // like it has its close button pressed.
        cursor.close_all(&["/p/web.worktrees/web.demo-4".to_string(), "/q/docs.demo-4".to_string()]);
        assert_eq!(fake.log(), ["press 102".to_string(), format!("close {first}"), format!("close {plain}")]);
        let left = cursor.windows();
        assert_eq!(
            left.iter().map(|w| w.info.title.as_str()).collect::<Vec<_>>(),
            ["~/p/api.worktrees/api.demo-4", "other"],
            "the other tabs are where they were"
        );
    }

    #[cfg(target_os = "macos")]
    fn terminal(tabs: bool) -> TerminalApp {
        TerminalApp { bundle_id: "term".into(), name: "Term".into(), path: "/Applications/term.app".into(), opens_as_tabs: tabs }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_pods_terminals_get_a_tab_group_of_their_own() {
        let (app, fake) = (App::new("group"), trusted());
        let mut cursor = app.controller(&fake);
        cursor.terminal_bundle_ids = vec!["term".into()];
        fake.0.borrow_mut().terminals = vec![("term".into(), 20)];
        fake.0.borrow_mut().new_window_menu = true;
        // Another pod's tabs are already there, in the terminal's one window.
        fake.0.borrow_mut().groups.insert(900, vec![(901, "~/…/api.other".to_string()), (902, "~/…/web.other".to_string())]);
        let theirs = fake.window(20, "~/…/api.other");
        fake.edit(theirs, |w| w.group = Some(900));

        let folders = ["/p/api.worktrees/api.demo-5".to_string(), "/p/web.worktrees/web.demo-5".to_string()];
        cursor.open_terminal_group(&folders, &terminal(true));
        let log = fake.log();
        assert_eq!(log[0], "menu 20 New Window", "a fresh window first, asked for without needing focus");
        assert_eq!(
            log[1..3],
            [
                "run open -a /Applications/term.app /p/api.worktrees/api.demo-5",
                "run open -a /Applications/term.app /p/web.worktrees/web.demo-5"
            ]
        );
        assert!(log[3].starts_with("frame ") && log[3].ends_with(" large"), "the pod's window is sized: {log:?}");
        assert!(
            log[4].starts_with("press ") && log[5].starts_with("close "),
            "and the blank tab the new window began with is closed: {log:?}"
        );
        assert_eq!(log.len(), 6);
        let titles: Vec<String> = cursor.windows().iter().map(|w| w.info.title.clone()).collect();
        assert_eq!(titles, ["~/…/api.other", "~/…/web.other", "~/…/api.demo-5", "~/…/web.demo-5"], "the other pod's tabs were not touched");

        // No new window to be had: the folders still open, and nothing at all is closed.
        fake.0.borrow_mut().new_window_menu = false;
        fake.0.borrow_mut().frontmost = None;
        cursor.open_terminal_group(&["/p/docs.worktrees/docs.demo-5".to_string()], &terminal(true));
        let log = fake.log();
        assert!(
            log.contains(&"activate 20".to_string()) && log.iter().any(|l| l.starts_with("key 20 0x2d")),
            "⌘N once the terminal is in front: {log:?}"
        );
        assert!(!log.iter().any(|l| l.starts_with("close ")), "{log:?}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_terminal_that_opens_windows_gets_one_per_folder() {
        let (app, fake) = (App::new("per-folder"), trusted());
        let mut cursor = app.controller(&fake);
        cursor.terminal_bundle_ids = vec!["term".into()];
        fake.0.borrow_mut().terminals = vec![("term".into(), 20)];
        let folders = ["/p/api.demo-6".to_string(), "/p/web.demo-6".to_string()];
        cursor.open_terminal_group(&folders, &terminal(false));
        let log = fake.log();
        assert_eq!(log.iter().filter(|l| l.starts_with("run open")).count(), 2);
        assert_eq!(log.iter().filter(|l| l.starts_with("frame ")).count(), 2, "each new window is sized: {log:?}");
        assert_eq!(cursor.windows_matching(&folders, Some(WindowApp::Terminal)).len(), 2);

        // The app's own size: left alone. Without Accessibility: opened, and nothing waited on.
        cursor.terminal_window_size = WindowSize::AppDefault;
        cursor.open_terminal_group(&["/p/docs.demo-6".to_string()], &terminal(false));
        assert_eq!(fake.log(), ["run open -a /Applications/term.app /p/docs.demo-6"]);
        fake.0.borrow_mut().trusted = false;
        cursor.open_terminal_group(&folders, &terminal(true));
        assert_eq!(fake.log().len(), 2);
    }

    #[test]
    fn the_engine_counts_each_worktrees_windows() {
        let (mut engine, _home) = crate::board::tests::engine("windows", false);
        let paths = engine.tracked_paths();
        assert!(paths.contains(&"/p/api".to_string()), "{paths:?}");
        let windows = [
            info("a.rs — api", WindowApp::Cursor, Some("/p/api")),
            WindowInfo { is_minimized: true, ..info("api — zsh", WindowApp::Terminal, None) },
            info("x — unrelated", WindowApp::Cursor, None),
        ];
        assert!(engine.note_windows(true, &windows));
        assert!(!engine.note_windows(true, &windows), "the same windows again change nothing");
        let state = engine.window_states["/p/api"];
        assert_eq!((state.open, state.minimized, state.is_open(), state.all_minimized()), (2, 1, true, false));
        assert!(engine.note_windows(false, &windows) && engine.window_states.is_empty(), "without Accessibility nothing is known");
        assert!(!engine.accessibility_trusted);

        let settings = engine.cursor_settings();
        assert_eq!(
            (settings.app_path.as_str(), settings.open_terminal_on_launch, settings.window_size, settings.terminal_window_size),
            (crate::platform::default_editor().as_str(), true, WindowSize::Large, WindowSize::Large)
        );
    }
}

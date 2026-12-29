//! Settings: the panes of `baboon_core::settings_catalog`, with a search that finds a setting
//! by its name.
//!
//! The page draws from a copy of the engine's settings object and writes one key at a time
//! through `Engine::set_setting`, on the worker; a change shows at once and the copy is what
//! the engine kept afterwards. Every key is the one the state file has always used.

use crate::app_icon::AppIcon;
use crate::controls::{icon_button_tinted, pill_button};
use crate::forms;
use crate::icons::icon;
use crate::input::{InputEvent, TextInput};
use crate::menu::MenuItem;
use crate::page_type::PageType;
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::settings_catalog::{self as catalog, Group, Tab};
use baboon_core::window::MainView;
use gpui::{div, prelude::*, AnyElement, Context, Div, Entity, FontWeight, SharedString, Stateful, Subscription, Window};
use serde_json::{json, Value};

#[derive(Clone, Debug, PartialEq)]
pub enum SettingsAct {
    Open(Option<Tab>),
    Close,
    Show(Tab),
    Set {
        path: Vec<String>,
        value: Value,
    },
    /// Opens the choices of a setting as a menu.
    Choose {
        path: Vec<String>,
    },
    FavoriteTheme(String),
    AppIcon(AppIcon),
    TestNotification,
}

#[derive(Default)]
pub struct SettingsView {
    pub open: bool,
    /// The window of their own, in the app (`Shell::settings_windowed`).
    pub window: Option<gpui::WindowHandle<crate::settings_window::SettingsRoot>>,
    pub(crate) window_opening: bool,
    /// The menu showing was opened from the settings window, and is drawn there.
    pub menu_here: bool,
    pub tab: Option<Tab>,
    /// The engine's settings object, as last kept.
    pub values: Value,
    /// Counts the changes made here: see `Shell::settings_answered`.
    changes: u64,
    pub data_folder: String,
    pub search: Option<Entity<TextInput>>,
    pub query: String,
    /// How far the list of panes is scrolled.
    pub panes: gpui::ScrollHandle,
    /// The Reviews pane's fields.
    pub review: crate::review_pane::ReviewPane,
    /// The GitHub pane: its token field and where the token in use comes from.
    pub github: crate::github_pane::GitHubPane,
    /// The Linear & Jira pane's fields and what is known of each connection.
    pub tickets: crate::tickets_pane::TicketsPane,
    /// The Commits and Agents panes: the prompt's field, the command and its socket.
    pub setup: crate::setup_panes::SetupPanes,
    subscriptions: Vec<Subscription>,
}

/// One line of a pane.
enum Row {
    Head(&'static str),
    Toggle {
        title: &'static str,
        path: &'static [&'static str],
        default: bool,
        note: Option<&'static str>,
    },
    Choice {
        title: &'static str,
        path: &'static [&'static str],
        options: Vec<(String, Value)>,
        default: Value,
    },
    Note(String),
    Button {
        title: &'static str,
        act: Act,
    },
    /// Something the app knows, said on the right of its name.
    Fact {
        title: &'static str,
        text: String,
    },
    /// A switch for one member of a list kept in a fixed order.
    Member {
        title: &'static str,
        path: &'static [&'static str],
        member: &'static str,
        order: &'static [&'static str],
    },
}

fn toggle(title: &'static str, path: &'static [&'static str], default: bool) -> Row {
    Row::Toggle { title, path, default, note: None }
}

fn choice<T: Into<Value> + Clone>(title: &'static str, path: &'static [&'static str], options: &[(&str, T)], default: T) -> Row {
    Row::Choice {
        title,
        path,
        options: options.iter().map(|(label, value)| (label.to_string(), value.clone().into())).collect(),
        default: default.into(),
    }
}

/// The top bar's readouts, in the order the bar shows them.
const READOUTS: [&str; 6] = ["cpu", "memory", "storage", "temperature", "gpu", "bluetooth"];

const SIZES: [(&str, &str); 6] = [
    ("The app's own size", "appDefault"),
    ("Small", "small"),
    ("Medium", "medium"),
    ("Large", "large"),
    ("Extra large", "extraLarge"),
    ("Fill the screen", "fill"),
];

/// What a pane holds. The catalog's labels name the same settings, for the search.
fn rows(tab: Tab, view: &SettingsView) -> Vec<Row> {
    let mut rows = pane_rows(tab, view);
    // A page's switch, when on, carries the way to it.
    let page = match tab {
        Tab::Grotto => Some((MainView::Grotto, &["grotto", "enabled"][..], true)),
        Tab::PulseDeck => Some((MainView::PulseDeck, &["pulseDeck", "enabled"][..], true)),
        Tab::DockedApps => Some((MainView::DockedApps, &["dockedApps", "showTab"][..], true)),
        _ => None,
    };
    if let Some((page, path, default)) = page {
        if at(&view.values, path).and_then(Value::as_bool).unwrap_or(default) {
            rows.insert(
                1,
                Row::Button {
                    title: "Go to the Tab",
                    act: Act::Chain(vec![Act::Settings(SettingsAct::Close), Act::ShowAll, Act::ShowMainView(page)]),
                },
            );
        }
    }
    rows
}

/// The titles of a pane's lines, as drawn: for a test, and anything that must read the pane.
/// What a terminal 200 columns wide holds in memory once its scrollback is full, in megabytes:
/// each line of history is a row of cells at the full width, whatever was written on it.
/// `tests/scrollback_cost.rs` measures a filled terminal against the same sum.
pub fn scrollback_megabytes(size: baboon_core::hosted::Scrollback) -> u64 {
    let cell = std::mem::size_of::<alacritty_terminal::term::cell::Cell>();
    ((size.lines() * 200 * cell) as f64 / 1e6).round() as u64
}

pub fn titles(shell: &Shell, tab: Tab) -> Vec<String> {
    rows(tab, &shell.settings)
        .into_iter()
        .map(|row| match row {
            Row::Head(title) => title.to_string(),
            Row::Toggle { title, .. } | Row::Choice { title, .. } | Row::Button { title, .. } | Row::Member { title, .. } => {
                title.to_string()
            }
            Row::Fact { title, .. } => title.to_string(),
            Row::Note(text) => text,
        })
        .collect()
}

fn pane_rows(tab: Tab, view: &SettingsView) -> Vec<Row> {
    match tab {
        Tab::General => {
            let mut rows = vec![
            toggle("Launch at login", &["launchAtLogin"], false),
            toggle("Close the progress sheet by itself once a pod operation is done", &["autoCloseOperationLog"], false),
            Row::Head("Data"),
            Row::Fact { title: "Data folder", text: view.data_folder.clone() },
            Row::Button { title: "Reveal Data Folder", act: Act::RevealInFinder(view.data_folder.clone()) },
            ];
            if cfg!(target_os = "macos") {
                rows.insert(0, toggle("Show Baboon.sh in the menu bar", &["showInMenuBar"], true));
            }
            if baboon_core::platform::BACKS_UP {
                rows.extend([
            Row::Head("Back up and restore"),
            Row::Button { title: "Back Up Baboon…", act: Act::Backup(crate::backup_sheets::BackupAct::OpenBackup) },
            Row::Button { title: "Restore from a Backup…", act: Act::Backup(crate::backup_sheets::BackupAct::OpenRestore) },
            Row::Note("One file with the app's data, the agents' sessions and settings, your repositories' unpushed work and your databases.".into()),
                ]);
            }
            rows
        }
        Tab::Notifications => {
            let mut rows = vec![
            Row::Head("When an agent finishes or stops"),
            toggle("Play a sound", &["agentAlertSound"], true),
            choice(
                "Sound",
                &["agentAlertSoundName"],
                &baboon_core::attention::SOUND_NAMES.map(|name| (name, name)),
                "Baboon chime",
            ),
            toggle("Show a notification", &["agentAlertNotify"], true),
            Row::Head("Try it"),
            Row::Button { title: "Send a Test Notification", act: Act::Settings(SettingsAct::TestNotification) },
            ];
            if cfg!(target_os = "macos") {
                rows.extend([
            Row::Button {
                title: "Open macOS Notification Settings",
                act: Act::OpenUrl("x-apple.systempreferences:com.apple.Notifications-Settings.extension".into()),
            },
            Row::Note("If nothing appears, allow notifications for Baboon.sh in macOS's settings, and check that no Focus is on.".into()),
                ]);
            } else {
                rows.push(Row::Note("If nothing appears, check that notifications are on for Baboon.sh in the system settings, and that Do Not Disturb is off.".into()));
            }
            rows
        }
        Tab::Updates => vec![toggle("Check when the app starts, and every 6 hours", &["checkForUpdatesOnLaunch"], true)],
        Tab::Cursor => {
            let mut rows = vec![
            choice("Opening a pod or worktree uses", &["clickOpens"], &[("Cursor", "cursor"), ("Terminal", "terminal"), ("Cursor and a terminal", "both")], "cursor"),
            Row::Head("Cursor"),
            toggle("Open a new terminal in each Cursor window (⌃⇧`)", &["openTerminalOnLaunch"], true),
            ];
            if baboon_core::platform::DRIVES_WINDOWS {
                rows.extend([
            choice("Cursor windows", &["cursorWindowSize"], &SIZES, "appDefault"),
            choice("Terminal windows", &["terminalWindowSize"], &SIZES, "appDefault"),
            Row::Note("Sizing a window needs Accessibility, which macOS asks for the first time.".into()),
                ]);
            }
            rows
        }
        Tab::Terminals => vec![
            choice("Clicking a running agent opens", &["hostedRowOpens"], &[("Terminal", "terminal"), ("Conversation", "conversation")], "terminal"),
            choice("Scroll back through", &["terminalScrollback"], &[("2,000 lines", "short"), ("10,000 lines", "long"), ("50,000 lines", "huge")], "long"),
            Row::Note({
                use baboon_core::hosted::Scrollback;
                let [short, long, longest] = [Scrollback::Short, Scrollback::Long, Scrollback::Longest].map(scrollback_megabytes);
                format!("More scrollback is more memory: about {short} MB, {long} MB or {longest} MB in a terminal 200 columns wide that fills it.")
            }),
        ],
        Tab::Commits => vec![
            toggle("Offer to write the message", &["commitMessageAI"], true),
            Row::Note("The message is written by the agent's own CLI from the staged diff; nothing is committed until you say so.".into()),
        ],
        Tab::Headroom => vec![
            choice(
                "Keep free on disk",
                &["headroom", "minimumFreeDiskGB"],
                &[("Don't check", 0), ("5 GB", 5), ("10 GB", 10), ("15 GB", 15), ("20 GB", 20), ("30 GB", 30), ("50 GB", 50)],
                10,
            ),
            Row::Note("A new pod or worktree is not made when it would leave less than this free.".into()),
            choice("Pause review loops when memory is", &["headroom", "pauseAt"], &[("Critical", "critical"), ("Elevated or worse", "elevated"), ("Never", "never")], "critical"),
        ],
        Tab::Agents => vec![
            toggle("Expose a local API", &["agentAPIEnabled"], true),
            Row::Note("The baboon command and its MCP server talk to the running app over a socket in the data folder; nothing listens on the network.".into()),
        ],
        Tab::Grotto => vec![
            toggle("Show the Grotto tab", &["grotto", "enabled"], true),
            Row::Note("Your personal tab: the Stash, a thread with yourself, and spaces — folders of your own opened like a pod. Switched off, nothing of it is read.".into()),
            Row::Button { title: "Reveal the Stash in Finder", act: Act::RevealInFinder(format!("{}/Stash", view.data_folder)) },
        ],
        Tab::PulseDeck => {
            let mut rows = vec![
            toggle("Show the Pulse Deck tab", &["pulseDeck", "enabled"], true),
            Row::Head("Clock"),
            toggle("Show clock and date", &["pulseDeck", "showClock"], true),
            toggle("Show seconds", &["pulseDeck", "showSeconds"], true),
            toggle("24-hour clock", &["pulseDeck", "use24HourClock"], true),
            toggle("Weather and daylight", &["pulseDeck", "showWeather"], true),
            toggle("Clocks in the top bar", &["pulseDeck", "showClocksInToolbar"], true),
            Row::Head("Top bar readouts"),
            Row::Member { title: "Processor", path: &["pulseDeck", "toolbarStats"], member: "cpu", order: &READOUTS },
            Row::Member { title: "Memory", path: &["pulseDeck", "toolbarStats"], member: "memory", order: &READOUTS },
            Row::Member { title: "Storage", path: &["pulseDeck", "toolbarStats"], member: "storage", order: &READOUTS },
            Row::Note("Shown beside the zoom while the tab is on, as many as the bar has room for; the rest wait behind +N. The Mac is sampled while any is chosen.".into()),
            Row::Head("Readings"),
            choice("Refresh readings", &["pulseDeck", "refreshSeconds"], &[("Every second", 1), ("Every 2 seconds", 2), ("Every 5 seconds", 5)], 2),
            ];
            if baboon_core::platform::READS_SENSORS {
                let after = rows.iter().rposition(|row| matches!(row, Row::Member { .. })).map_or(rows.len(), |last| last + 1);
                let member = |title, member| Row::Member { title, path: &["pulseDeck", "toolbarStats"], member, order: &READOUTS };
                rows.splice(
                    after..after,
                    [member("Temperature", "temperature"), member("Graphics", "gpu"), member("Bluetooth batteries", "bluetooth")],
                );
            }
            if baboon_core::platform::CONTROLS_FANS {
                rows.extend([
            Row::Head("Cooling"),
            Row::Toggle {
                title: "Automatic cooling",
                path: &["pulseDeck", "cooling", "enabled"],
                default: false,
                note: Some("Raises the fans as the chip warms, ahead of macOS; needs the fan helper."),
            },
                ]);
            }
            rows
        }
        Tab::KeepAwake => vec![
            toggle("Activate when Baboon launches", &["awake", "activateOnLaunch"], true),
            toggle("Keep the display awake too", &["awake", "keepDisplayAwake"], true),
            toggle("Only while plugged in", &["awake", "onlyOnPower"], false),
            choice("Stop on battery at", &["awake", "batteryFloor"], &[("Never", 0), ("10%", 10), ("20%", 20), ("30%", 30), ("40%", 40), ("50%", 50)], 20),
            choice(
                "Default duration",
                &["awake", "durationMinutes"],
                &[("Until I stop it", 0), ("1 hour", 60), ("2 hours", 120), ("4 hours", 240), ("8 hours", 480)],
                0,
            ),
        ],
        Tab::SiliconBurn => vec![Row::Note("Providers are switched on the Silicon Burn page itself, beside what each has cost.".into())],
        Tab::Appearance | Tab::Shortcuts => Vec::new(),
        Tab::Reviews => vec![Row::Note("Whose review requests notify you, and the skills a review uses, are set from Git Ops for now.".into())],
        Tab::DockedApps => vec![
            toggle("Show the Docked Apps tab", &["dockedApps", "showTab"], true),
            Row::Note("Any app on this Mac can sit in this tab: its own window is kept over it while the tab shows.".into()),
            Row::Toggle {
                title: "Keep docked windows in place",
                path: &["dockedApps", "locked"],
                default: true,
                note: Some("Locked, a docked window is put back over its area; unlocked, a pick only brings the app forward."),
            },
        ],
        Tab::Tickets | Tab::GitHub | Tab::Pets => Vec::new(),
    }
}

fn at<'a>(values: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter().try_fold(values, |value, key| value.get(*key))
}

fn owned(path: &[&str]) -> Vec<String> {
    path.iter().map(|key| key.to_string()).collect()
}

impl Shell {
    /// A setting was changed in this window. What it gives goes with the question to the engine.
    pub(crate) fn settings_changed(&mut self) -> u64 {
        self.settings.changes += 1;
        self.settings.changes
    }

    pub(crate) fn settings_changes(&self) -> u64 {
        self.settings.changes
    }

    /// The engine's copy, as it was after the change it was asked with. One from before a later
    /// change would undo that on screen; the later one's own answer is on its way.
    pub(crate) fn settings_answered(&mut self, asked_at: u64, values: Value) {
        if self.settings.changes == asked_at {
            self.settings.values = values;
        }
    }

    fn read_settings(&mut self, cx: &mut Context<Self>) {
        let asked_at = self.settings_changes();
        self.ask_then(
            cx,
            |api| {
                (
                    api.engine.state.extra.get("settings").cloned().unwrap_or_else(|| json!({})),
                    api.engine.data_dir().to_string_lossy().into_owned(),
                )
            },
            move |shell, (values, folder), cx| {
                shell.settings_answered(asked_at, values);
                shell.settings.data_folder = folder;
                if shell.settings.tab == Some(Tab::Reviews) {
                    shell.sync_review_pane(cx);
                }
                if shell.settings.tab == Some(Tab::Tickets) {
                    shell.sync_tickets_pane(cx);
                }
                if shell.settings.tab == Some(Tab::GitHub) {
                    shell.sync_github_pane(cx);
                }
                if shell.settings.tab == Some(Tab::Commits) {
                    shell.sync_commit_pane(cx);
                }
                if shell.settings.tab == Some(Tab::Agents) {
                    shell.sync_agents_pane(cx);
                }
                if shell.settings.tab == Some(Tab::DockedApps) {
                    shell.docked_load(cx);
                }
                cx.notify();
            },
        );
    }

    pub fn settings_act(&mut self, act: SettingsAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            SettingsAct::Open(tab) => {
                self.settings.open = true;
                if tab.is_some() || self.settings.tab.is_none() {
                    self.settings.tab = Some(tab.unwrap_or(Tab::General));
                }
                if self.settings.search.is_none() {
                    let (hint, caret, selection) = (self.palette.tertiary(), self.palette.accent, self.palette.accent.opacity(0.3));
                    let input = cx.new(|cx| {
                        let mut input = TextInput::new("Search settings", cx);
                        input.colors(hint, caret, selection);
                        input
                    });
                    let subscription = cx.subscribe_in(&input, window, |this: &mut Shell, _, event: &InputEvent, window, cx| match event {
                        InputEvent::Changed(text) => this.settings_search(text, cx),
                        // In a window of their own, Escape clears the search; over the main
                        // window, it puts the settings away.
                        InputEvent::Cancelled if this.settings_windowed => {
                            if let Some(search) = this.settings.search.clone() {
                                search.update(cx, |input, cx| input.set_text("", cx));
                            }
                            this.settings_search("", cx);
                        }
                        InputEvent::Cancelled => this.run(Act::Settings(SettingsAct::Close), window, cx),
                        // Return goes to the first thing found.
                        InputEvent::Submitted(text) if text.trim().is_empty() => {}
                        InputEvent::Submitted(text) => {
                            if let Some((pane, _)) = catalog::search(text).first() {
                                this.run(Act::Settings(SettingsAct::Show(pane.tab)), window, cx);
                            }
                        }
                    });
                    self.settings.subscriptions.push(subscription);
                    self.settings.search = Some(input);
                }
                self.read_settings(cx);
                if self.settings_windowed {
                    self.settings_window_show(cx);
                }
            }
            SettingsAct::Close => {
                self.settings.open = false;
                self.settings_window_close(cx);
            }
            SettingsAct::Show(tab) => {
                self.settings.tab = Some(tab);
                if tab == Tab::Reviews {
                    self.sync_review_pane(cx);
                }
                if tab == Tab::Tickets {
                    self.sync_tickets_pane(cx);
                }
                if tab == Tab::GitHub {
                    self.sync_github_pane(cx);
                }
                if tab == Tab::Updates {
                    self.sync_updates(cx);
                }
                if tab == Tab::Commits {
                    self.sync_commit_pane(cx);
                }
                if tab == Tab::Agents {
                    self.sync_agents_pane(cx);
                }
                if tab == Tab::DockedApps {
                    self.docked_load(cx);
                }
            }
            // The menu bar's item comes and goes with its setting, at once.
            SettingsAct::Set { path, value } if path == ["showInMenuBar"] && self.status_item.is_some() => {
                let on = value.as_bool().unwrap_or(true);
                let item = self.status_item.take();
                self.settings_act(SettingsAct::Set { path, value }, window, cx);
                self.status_item = item.clone();
                if let Some(item) = item {
                    let shell = cx.entity();
                    cx.defer(move |cx| item(on, shell, cx));
                }
            }
            SettingsAct::Set { path, value } if path == ["launchAtLogin"] && self.login_item.is_some() => {
                // The system first: the setting says what the system holds, so it is kept only
                // once the login item was registered (or taken off).
                let Some(item) = self.login_item.clone() else { return };
                let enabled = value.as_bool().unwrap_or(false);
                cx.spawn_in(window, async move |this, cx| {
                    let done = cx.background_executor().spawn(async move { item(enabled) }).await;
                    let _ = this.update_in(cx, |shell, window, cx| match done {
                        Ok(()) => {
                            let login_item = shell.login_item.take();
                            shell.settings_act(SettingsAct::Set { path, value }, window, cx);
                            shell.login_item = login_item;
                        }
                        Err(why) => shell.say(format!("Could not update login item: {why}"), cx),
                    });
                })
                .detach();
            }
            SettingsAct::Set { path, value } => {
                // Shown at once; the engine's copy follows.
                let mut place = &mut self.settings.values;
                for key in &path {
                    if !place.is_object() {
                        *place = json!({});
                    }
                    place = place.as_object_mut().expect("just made an object").entry(key.clone()).or_insert(Value::Null);
                }
                *place = value.clone();
                // The pages that draw from a copy of their own settings take the change too.
                if let Some(deck) = self.settings.values.get("pulseDeck") {
                    self.pulse.settings = baboon_core::pulse::Settings::from_json(deck);
                    // The clocks and their weather follow what was just set.
                    self.pulse_faces();
                    self.pulse_weather(cx);
                }
                if let Some(awake) = self.settings.values.get("awake") {
                    self.pulse.awake_settings = baboon_core::pulse::AwakeSettings::from_json(awake);
                }
                let asked_at = self.settings_changed();
                self.ask_then(
                    cx,
                    move |api| {
                        let keys: Vec<&str> = path.iter().map(String::as_str).collect();
                        api.engine.set_setting(&keys, value);
                        api.engine.state.extra.get("settings").cloned().unwrap_or_else(|| json!({}))
                    },
                    move |shell, values, cx| {
                        shell.settings_answered(asked_at, values);
                        cx.notify();
                    },
                );
            }
            SettingsAct::Choose { path } => {
                let Some(tab) = self.settings.tab else { return };
                let found = rows(tab, &self.settings).into_iter().find_map(|row| match row {
                    Row::Choice { path: keys, options, default, .. } if owned(keys) == path => Some((keys, options, default)),
                    _ => None,
                });
                let Some((keys, options, default)) = found else { return };
                let current = at(&self.settings.values, keys).cloned().unwrap_or(default);
                let items = options
                    .into_iter()
                    .map(|(label, value)| {
                        MenuItem::checked(label, value == current, Act::Settings(SettingsAct::Set { path: path.clone(), value }))
                    })
                    .collect();
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
            SettingsAct::AppIcon(icon) => self.choose_icon(icon),
            SettingsAct::TestNotification => self.notify_test(),
            SettingsAct::FavoriteTheme(id) => {
                self.ask(move |api| api.engine.toggle_favorite_theme(&id));
            }
        }
        cx.notify();
    }

    fn settings_search(&mut self, text: &str, cx: &mut Context<Self>) {
        self.settings.query = text.to_string();
        // The pane showing follows the search when it no longer matches.
        let found = catalog::search(text);
        if !found.iter().any(|(pane, _)| Some(pane.tab) == self.settings.tab) {
            if let Some((pane, _)) = found.first() {
                self.settings.tab = Some(pane.tab);
            }
        }
        cx.notify();
    }
}

// MARK: Drawing

/// A pane's glyph and the colour of its tile. No two panes share a glyph, so a pane is
/// found by its tile before its name is read.
fn face(tab: Tab) -> (&'static str, u32) {
    match tab {
        Tab::General => ("gear", 0x8E8E93),
        Tab::Appearance => ("brush", 0xFF375F),
        Tab::Shortcuts => ("keyboard", 0x5E5CE6),
        Tab::Notifications => ("bell", 0xFF453A),
        Tab::Updates => ("arrow-down", 0x0A84FF),
        Tab::Cursor => ("window", 0x2FA8BF),
        Tab::Terminals => ("terminal", 0x4D5261),
        Tab::Commits => ("check-circle", 0x30B552),
        Tab::Reviews => ("pull-request", 0xA550E0),
        Tab::Headroom => ("gauge", 0xF08A00),
        Tab::Tickets => ("ticket", 0xF08A00),
        Tab::GitHub => ("code", 0x333845),
        Tab::Agents => ("graph", 0x32A9D6),
        Tab::Grotto => ("cave", 0x3DBDB5),
        Tab::SiliconBurn => ("flame", 0xF0661E),
        Tab::PulseDeck => ("pulse", 0xE0AC00),
        Tab::DockedApps => ("dock", 0x0A84FF),
        Tab::KeepAwake => ("cup", 0xA2845E),
        Tab::Pets => ("paw", 0xFF375F),
    }
}

/// A pane's glyph in white on its tile, with a hairline so a dark tile keeps an edge.
fn tile(tab: Tab, size: f32) -> Div {
    let (glyph, colour) = face(tab);
    let colour = crate::theme::hex(colour);
    let lit = gpui::Hsla { l: (colour.l + 0.07).min(1.0), ..colour };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(pt(size))
        .rounded(pt(size * 0.24))
        .bg(gpui::linear_gradient(180.0, gpui::linear_color_stop(lit, 0.0), gpui::linear_color_stop(colour, 1.0)))
        .border(gpui::px(0.5))
        .border_color(gpui::white().opacity(0.18))
        .child(icon(glyph).size(pt(size * 0.6)).text_color(gpui::white()))
}

/// The panes by group, the search over them. The search stays while the panes scroll.
fn sidebar(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.settings;
    let found = catalog::search(&view.query);
    let search = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(6.0))
        .h(pt(30.0))
        .m(pt(10.0))
        .px(pt(8.0))
        .rounded(pt(7.0))
        .bg(palette.primary(0.06))
        .child(icon("search").size(pt(12.0)).text_color(palette.secondary()))
        .children(view.search.clone().map(|input| div().flex_1().min_w_0().text_size(pt(12.5)).child(input)))
        .when(!view.query.is_empty(), |this| {
            this.child(crate::controls::icon_button(palette, "settings-search-clear", "x-circle", 12.0).size(pt(18.0)).on_click(
                cx.listener(|this, _, _, cx| {
                    if let Some(search) = this.settings.search.clone() {
                        search.update(cx, |input, cx| input.set_text("", cx));
                    }
                    this.settings_search("", cx);
                }),
            ))
        });
    let mut list = div()
        .id("settings-panes")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap(pt(2.0))
        .px(pt(8.0))
        .pb(pt(10.0))
        .overflow_y_scroll()
        .track_scroll(&view.panes);
    if found.is_empty() {
        list = list.child(
            div()
                .px(pt(8.0))
                .py(pt(8.0))
                .text_size(pt(12.0))
                .text_color(palette.secondary())
                .child(format!("No setting matches “{}”", view.query.trim())),
        );
    }
    for group in Group::ALL {
        let panes: Vec<_> = found.iter().filter(|(pane, _)| pane.group == group).collect();
        if panes.is_empty() {
            continue;
        }
        list = list.child(
            div()
                .flex_none()
                .px(pt(8.0))
                .pt(pt(10.0))
                .pb(pt(2.0))
                .text_size(pt(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.secondary())
                .child(group.title()),
        );
        for (pane, hit) in panes {
            let tab = pane.tab;
            let selected = view.tab == Some(tab);
            let quiet = if selected { palette.on_accent().opacity(0.8) } else { palette.secondary() };
            list = list.child(
                div()
                    .id(SharedString::from(format!("settings-tab-{}", pane.title)))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(pt(9.0))
                    .w_full()
                    .min_h(pt(30.0))
                    .px(pt(6.0))
                    .py(pt(4.0))
                    .rounded(pt(6.0))
                    .cursor_pointer()
                    .when(selected, |this| this.bg(palette.accent).text_color(palette.on_accent()))
                    .when(!selected, |this| this.hover(|style| style.bg(palette.primary(0.07))))
                    .child(tile(tab, 22.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(div().truncate().child(pane.title))
                            .children(hit.map(|setting| div().truncate().text_size(pt(10.5)).text_color(quiet).child(setting))),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Settings(SettingsAct::Show(tab)), window, cx))),
            );
        }
    }
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(pt(232.0))
        .h_full()
        .bg(palette.primary(0.025))
        .border_r_1()
        .border_color(palette.primary(0.1))
        .child(search)
        .child(list)
}

pub(crate) fn switch(palette: &Palette, on: bool) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .w(pt(34.0))
        .h(pt(20.0))
        .px(pt(2.0))
        .rounded_full()
        .bg(if on { palette.accent } else { palette.primary(0.16) })
        .when(on, |this| this.justify_end())
        .child(div().size(pt(16.0)).rounded_full().bg(gpui::white()))
}

/// How strongly a setting that has nothing to act on is drawn.
const IDLE: f32 = 0.45;

/// Whether what a setting belongs to is switched off, so changing it would show nothing.
fn idle(values: &Value, path: &[&str]) -> bool {
    let on = |path: &[&str], default: bool| at(values, path).and_then(Value::as_bool).unwrap_or(default);
    match path {
        ["agentAlertSoundName"] => !on(&["agentAlertSound"], true),
        // The fans are looked after whether or not the deck has a tab.
        ["pulseDeck", "enabled"] | ["pulseDeck", "cooling", ..] => false,
        ["pulseDeck", "showSeconds" | "use24HourClock" | "showWeather"] => {
            !on(&["pulseDeck", "enabled"], true) || !on(&["pulseDeck", "showClock"], true)
        }
        ["pulseDeck", ..] => !on(&["pulseDeck", "enabled"], true),
        _ => false,
    }
}

/// A pane's rows as its sections. A title begins one, and so does a row after a note: a note
/// speaks of the rows above it and closes them.
fn sections(shell: &Shell, rows: Vec<Row>, cx: &mut Context<Shell>) -> Vec<Div> {
    let palette = &shell.palette;
    struct Part {
        title: Option<&'static str>,
        rows: Vec<AnyElement>,
        note: Option<String>,
    }
    let mut parts: Vec<Part> = Vec::new();
    for (index, each) in rows.into_iter().enumerate() {
        match each {
            Row::Head(title) => parts.push(Part { title: Some(title), rows: Vec::new(), note: None }),
            Row::Note(text) => match parts.last_mut() {
                Some(part) if part.note.is_none() => part.note = Some(text),
                _ => parts.push(Part { title: None, rows: Vec::new(), note: Some(text) }),
            },
            each => {
                if parts.last().is_none_or(|part| part.note.is_some()) {
                    parts.push(Part { title: None, rows: Vec::new(), note: None });
                }
                let drawn = row(shell, index, each, cx);
                parts.last_mut().expect("just made").rows.push(drawn);
            }
        }
    }
    parts
        .into_iter()
        .map(|part| match (part.rows.is_empty(), part.note) {
            (true, Some(note)) => forms::section(palette, part.title, vec![forms::note(palette, &note).into_any_element()]),
            (_, note) => forms::section(palette, part.title, part.rows).children(note.map(|note| forms::footer(palette, &note))),
        })
        .collect()
}

/// What the app can say now about a pane's subject, over its settings.
fn standing(shell: &Shell, tab: Tab, cx: &mut Context<Shell>) -> Option<Div> {
    let palette = &shell.palette;
    match tab {
        Tab::KeepAwake => {
            let awake = &shell.pulse.awake;
            let (dot, text) = match (awake.is_active, awake.requested) {
                (true, _) => (palette.green(), "This Mac is staying awake"),
                (false, true) => (palette.orange(), "Waiting: a limit below holds it off"),
                (false, false) => (palette.primary(0.3), "This Mac sleeps as usual"),
            };
            let row = status_line(dot, text).child(div().flex_1()).child(
                div()
                    .id("awake-now")
                    .cursor_pointer()
                    .child(switch(palette, awake.requested))
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::Pulse(crate::pulse::PulseAct::ToggleAwake), window, cx))),
            );
            // Why it is not what the switch asks for, when it is not.
            let refused = awake.message.as_ref().map(|message| forms::footer(palette, message));
            Some(forms::section(palette, Some("Right now"), vec![row.into_any_element()]).children(refused))
        }
        Tab::Headroom => {
            // Only what was measured: the Mac is not sampled for this pane.
            let snapshot = &shell.pulse.state.snapshot;
            let free = snapshot.value(baboon_core::pulse::Stat::Storage)?;
            let rows = vec![forms::labelled("Free on disk").child(div().text_color(palette.secondary()).child(free)).into_any_element()];
            Some(forms::section(palette, Some("Right now"), rows))
        }
        Tab::Cursor if baboon_core::platform::DRIVES_WINDOWS => {
            Some(accessibility(shell, "Window sizes, minimize and restore need it", cx))
        }
        _ => None,
    }
}

fn status_line(dot: gpui::Hsla, text: impl Into<SharedString>) -> Div {
    forms::line()
        .child(div().flex_none().size(pt(8.0)).rounded_full().bg(dot))
        .child(div().min_w_0().truncate().child(baboon_core::say::said(&text.into())))
}

/// Whether macOS lets the app see and move other apps' windows, and the way to allow it.
fn accessibility(shell: &Shell, what_for: &str, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let granted = shell.snapshot.windows_readable;
    let row = status_line(
        if granted { palette.green() } else { palette.orange() },
        if granted { "Accessibility access is granted" } else { "Accessibility access is not granted" },
    )
    .child(div().flex_1())
    .when(!granted, |this| {
        this.child(
            pill_button(palette, "settings-accessibility", None, "Request…", true)
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::RequestAccessibility, window, cx))),
        )
        .child(
            pill_button(
                palette,
                "settings-accessibility-reset",
                None,
                if shell.resetting_accessibility { "Resetting…" } else { "Reset & Grant Again" },
                false,
            )
            .when(shell.resetting_accessibility, |this| this.opacity(0.5))
            .on_click(cx.listener(|this, _, window, cx| this.run(Act::ResetAccessibility, window, cx))),
        )
    });
    let mut about = format!("{what_for}.");
    if !granted {
        about.push_str(
            " If System Settings already shows Baboon.sh switched on, that switch is for an older build: use Reset & Grant Again.",
        );
    }
    forms::section(palette, Some("Permission"), vec![row.into_any_element()]).child(forms::footer(palette, &about))
}

fn row(shell: &Shell, index: usize, row: Row, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let values = &shell.settings.values;
    let base = forms::line();
    match row {
        // These two are the section's, not a row of it (`sections`).
        Row::Head(_) | Row::Note(_) => gpui::Empty.into_any_element(),
        Row::Fact { title, text } => base
            .child(div().flex_none().child(title))
            .child(div().flex_1().min_w_0().truncate().text_right().text_color(palette.secondary()).child(text))
            .into_any_element(),
        Row::Toggle { title, path, default, note } => {
            let on = at(values, path).and_then(Value::as_bool).unwrap_or(default);
            let keys = owned(path);
            let idle = idle(values, path);
            base.id(SharedString::from(format!("setting-{index}")))
                .child(forms::titled(palette, title, note))
                .child(switch(palette, on))
                .when(idle, |this| this.opacity(IDLE))
                .when(!idle, |this| {
                    this.cursor_pointer().hover(|style| style.bg(palette.primary(0.04))).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.run(Act::Settings(SettingsAct::Set { path: keys.clone(), value: json!(!on) }), window, cx)
                        },
                    ))
                })
                .into_any_element()
        }
        Row::Member { title, path, member, order } => {
            let chosen: Vec<String> = at(values, path)
                .and_then(Value::as_array)
                .map(|all| all.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            let on = chosen.iter().any(|each| each == member);
            let keys = owned(path);
            let idle = idle(values, path);
            base.id(SharedString::from(format!("setting-{index}")))
                .child(div().flex_1().min_w_0().child(title))
                .child(switch(palette, on))
                .when(idle, |this| this.opacity(IDLE))
                .when(!idle, |this| {
                    this.cursor_pointer().hover(|style| style.bg(palette.primary(0.04))).on_click(cx.listener(
                        move |this, _, window, cx| {
                            let kept: Vec<&str> = order
                                .iter()
                                .copied()
                                .filter(|each| if *each == member { !on } else { chosen.iter().any(|one| one == each) })
                                .collect();
                            this.run(Act::Settings(SettingsAct::Set { path: keys.clone(), value: json!(kept) }), window, cx)
                        },
                    ))
                })
                .into_any_element()
        }
        Row::Choice { title, path, options, default } => {
            let current = at(values, path).cloned().unwrap_or(default);
            let label =
                options.iter().find(|(_, value)| *value == current).map(|(label, _)| label.clone()).unwrap_or_else(|| current.to_string());
            let keys = owned(path);
            let idle = idle(values, path);
            base.when(idle, |this| this.opacity(IDLE))
                .child(div().flex_1().min_w_0().child(title))
                .child(
                    div()
                        .id(SharedString::from(format!("setting-{index}")))
                        .flex()
                        .items_center()
                        .gap(pt(6.0))
                        .h(pt(26.0))
                        .px(pt(10.0))
                        .rounded(pt(6.0))
                        .border_1()
                        .border_color(palette.primary(0.14))
                        .bg(palette.primary(0.04))
                        .child(label)
                        .child(icon("chevron-updown").size(pt(10.0)).text_color(palette.secondary()))
                        .when(!idle, |this| {
                            this.cursor_pointer().hover(|style| style.bg(palette.primary(0.08))).on_click(cx.listener(
                                move |this, _, window, cx| this.run(Act::Settings(SettingsAct::Choose { path: keys.clone() }), window, cx),
                            ))
                        }),
                )
                .into_any_element()
        }
        Row::Button { title, act } => base
            .child(
                pill_button(palette, format!("setting-{index}"), None, title, false)
                    .on_click(cx.listener(move |this, _, window, cx| this.run(act.clone(), window, cx))),
            )
            .into_any_element(),
    }
}

/// A theme in a dot: its ground, ringed and centred in its accent.
pub fn theme_dot(theme: &baboon_core::themes::Theme, size: f32) -> Div {
    let colours = crate::theme::Palette::of(theme, true);
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(pt(size))
        .rounded_full()
        .bg(colours.background.first().copied().unwrap_or(colours.surface))
        .border(pt((size * 0.09).max(1.2)))
        .border_color(colours.accent)
        .child(div().size(pt(size * 0.36)).rounded_full().bg(colours.accent))
}

/// The favourites in the order the brush goes through them, the current one in bold.
fn favourites(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let snapshot = &shell.snapshot;
    let list: Vec<&baboon_core::themes::Theme> = snapshot.favorite_themes.iter().filter_map(|id| baboon_core::themes::find(id)).collect();
    let head = div()
        .flex()
        .items_center()
        .gap(pt(8.0))
        .child(icon("star-fill").size(pt(13.0)).text_color(palette.yellow()))
        .child(div().flex_1().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).child("Favourites"))
        .child(
            pill_button(palette, "next-favourite", None, "Next Favourite", false)
                .when(list.len() < 2, |this| this.opacity(0.45))
                .tip(palette, "What the toolbar's theme button does (⌥⌘T)")
                .when(list.len() >= 2, |this| this.on_click(cx.listener(|this, _, window, cx| this.run(Act::CycleTheme, window, cx)))),
        );
    let note = |text: &str| div().text_size(pt(11.0)).text_color(palette.secondary()).child(baboon_core::say::said(text));
    let mut section = div().flex().flex_col().gap(pt(8.0)).w_full().child(head);
    if list.is_empty() {
        return section.child(note("None yet. Star a theme below; the theme button in the toolbar cycles through the starred ones."));
    }
    let mut chain = div().flex().flex_wrap().items_center().gap(pt(6.0));
    for (index, theme) in list.iter().enumerate() {
        let current = theme.id == snapshot.theme_id;
        if index > 0 {
            chain = chain.child(icon("arrow-right").size(pt(12.0)).text_color(palette.tertiary()));
        }
        chain = chain.child(
            div()
                .flex()
                .items_center()
                .gap(pt(5.0))
                .px(pt(8.0))
                .py(pt(3.0))
                .rounded_full()
                .bg(palette.primary(if current { 0.12 } else { 0.06 }))
                .child(theme_dot(theme, 12.0))
                .child(
                    div()
                        .text_size(pt(12.0))
                        .font_weight(if current { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                        .child(theme.name),
                ),
        );
    }
    section = section.child(chain).child(note(
        "The theme button in the toolbar cycles through these, in this order (⌥⌘T); right-click it to pick one. Star and unstar themes below.",
    ));
    section
}

/// A theme as it looks: its ground and its art, with two of its cards and its accent on them.
fn theme_swatch(theme: &baboon_core::themes::Theme, system_dark: bool) -> Div {
    let colours = Palette::of(theme, system_dark);
    let card = || {
        div()
            .flex()
            .items_center()
            .h(pt(20.0))
            .w_full()
            .px(pt(6.0))
            .rounded(pt(5.0))
            .bg(colours.surface)
            .border_1()
            .border_color(colours.border)
    };
    div().relative().h(pt(78.0)).w_full().rounded(pt(8.0)).overflow_hidden().child(crate::backdrop::backdrop_in(&colours, pt(8.0))).child(
        div()
            .relative()
            .flex()
            .flex_col()
            .gap(pt(5.0))
            .p(pt(10.0))
            .child(card().child(div().w(pt(28.0)).h(pt(5.0)).rounded_full().bg(colours.accent)))
            .child(card()),
    )
}

fn theme_card(shell: &Shell, theme: &'static baboon_core::themes::Theme, cx: &mut Context<Shell>) -> Stateful<Div> {
    let palette = &shell.palette;
    let selected = shell.snapshot.theme_id == theme.id;
    let favorite = shell.snapshot.favorite_themes.iter().any(|id| id == theme.id);
    let edge = if selected { 2.0 } else { 1.0 };
    div()
        .id(SharedString::from(format!("theme-{}", theme.id)))
        .relative()
        .flex()
        .flex_col()
        .min_w_0()
        // The thicker edge takes its room from the padding: a card chosen does not move.
        .p(pt(9.0 - edge))
        .rounded(pt(10.0))
        .border(pt(edge))
        .border_color(if selected { palette.accent } else { palette.primary(0.1) })
        .when(selected, |this| this.bg(palette.accent.opacity(0.15)))
        .cursor_pointer()
        .hover(|style| if selected { style } else { style.bg(palette.primary(0.05)) })
        .child(theme_swatch(theme, shell.system_dark))
        .child(div().mt(pt(6.0)).truncate().text_size(pt(12.0)).font_weight(FontWeight::SEMIBOLD).child(theme.name))
        .child(div().truncate().text_size(pt(11.0)).text_color(palette.secondary()).child(baboon_core::say::said(theme.tagline)))
        .child(
            // On a ground of its own, so it is seen over a light swatch as over a dark one.
            div().absolute().top(pt(13.0)).right(pt(13.0)).rounded_full().bg(gpui::black().opacity(0.35)).child(
                icon_button_tinted(
                    palette,
                    SharedString::from(format!("theme-star-{}", theme.id)),
                    if favorite { "star-fill" } else { "star" },
                    11.0,
                    Some(if favorite { crate::theme::hex(0xFFD60A) } else { gpui::white().opacity(0.85) }),
                )
                .size(pt(20.0))
                .tip(palette, if favorite { "Take it out of the favourites" } else { "Add it to the favourites" })
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.run(Act::Settings(SettingsAct::FavoriteTheme(theme.id.to_string())), window, cx)
                })),
            ),
        )
        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::SetTheme(theme.id.to_string()), window, cx)))
}

/// The app's icon, as one of the looks it comes in.
fn icon_card(shell: &Shell, look: AppIcon, cx: &mut Context<Shell>) -> Stateful<Div> {
    let palette = &shell.palette;
    let selected = shell.snapshot.app_icon == look;
    let edge = if selected { 2.0 } else { 1.0 };
    div()
        .id(SharedString::from(format!("app-icon-{}", look.id())))
        .flex()
        .flex_col()
        .items_center()
        .gap(pt(4.0))
        .min_w_0()
        // The thicker edge takes its room from the padding: a card chosen does not move.
        .p(pt(9.0 - edge))
        .rounded(pt(10.0))
        .border(pt(edge))
        .border_color(if selected { palette.accent } else { palette.primary(0.1) })
        .when(selected, |this| this.bg(palette.accent.opacity(0.15)))
        .cursor_pointer()
        .hover(|style| if selected { style } else { style.bg(palette.primary(0.05)) })
        .child(gpui::img(look.small()).flex_none().size(pt(64.0)))
        .child(div().text_size(pt(12.0)).font_weight(FontWeight::SEMIBOLD).child(look.name()))
        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Settings(SettingsAct::AppIcon(look)), window, cx)))
}

fn icons(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let mut grid = div().grid().grid_cols(3).gap(pt(10.0)).w_full();
    for look in AppIcon::ALL {
        grid = grid.child(icon_card(shell, look, cx));
    }
    div().flex().flex_col().gap(pt(8.0)).w_full().child(forms::heading(palette, "App Icon")).child(grid).child(
        div().text_size(pt(11.0)).text_color(palette.secondary()).child(if cfg!(target_os = "macos") {
            format!(
                "Worn in the Dock while Baboon.sh is open. The Finder, and the Dock once it has quit, keep {}.",
                AppIcon::default().name()
            )
        } else {
            "Worn by the app's own window list. Your launcher follows after the next login on some desktops.".to_string()
        }),
    )
}

fn appearance(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let mut body = forms::form().child(icons(shell, cx)).child(favourites(shell, cx));
    for group in baboon_core::themes::Group::ALL {
        let mut grid = div().grid().grid_cols(3).gap(pt(10.0)).w_full();
        for theme in baboon_core::themes::ALL.iter().filter(|theme| theme.group == group) {
            grid = grid.child(theme_card(shell, theme, cx));
        }
        body = body.child(div().flex().flex_col().gap(pt(8.0)).w_full().child(forms::heading(palette, group.title())).child(grid));
    }
    let mut levels = div().flex().items_center().gap(pt(6.0));
    for level in [0.8, 0.9, 1.0, 1.1, 1.25, 1.5] {
        let on = (shell.snapshot.zoom - level).abs() < 0.005;
        levels = levels.child(
            pill_button(palette, format!("zoom-{level}"), None, format!("{:.0}%", level * 100.0), on)
                .tabular()
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::SetZoom(level), window, cx))),
        );
    }
    body.child(forms::section(palette, None, vec![forms::labelled("Zoom").child(levels).into_any_element()]))
}

/// Settings → Keyboard Shortcuts: the catalog as a list, keys on the left.
fn shortcuts(palette: &Palette) -> Div {
    let mut page = div().flex().flex_col().w_full().gap(pt(20.0)).child(
        div()
            .text_size(pt(12.5))
            .text_color(palette.secondary())
            .child(baboon_core::say::said("Every key the app answers to. The palette (⌘P) shows a command’s key beside it as well.")),
    );
    for group in baboon_core::shortcuts::GROUPS {
        let mut list = div()
            .flex()
            .flex_col()
            .w_full()
            .gap(pt(8.0))
            .child(div().text_size(pt(14.0)).font_weight(FontWeight::SEMIBOLD).child(group.title));
        for shortcut in group.shortcuts {
            list = list.child(
                div()
                    .flex()
                    .items_start()
                    .gap(pt(12.0))
                    .w_full()
                    .text_size(pt(13.0))
                    .child(
                        div().flex().flex_none().w(pt(96.0)).child(
                            div()
                                .px(pt(7.0))
                                .py(pt(2.0))
                                .rounded(pt(5.0))
                                .bg(palette.primary(0.08))
                                .font_family(crate::terminal::FONT)
                                .text_size(pt(12.0))
                                .child(baboon_core::say::said(shortcut.keys)),
                        ),
                    )
                    .child(
                        div().flex().flex_col().flex_1().min_w_0().gap(pt(2.0)).child(baboon_core::say::said(shortcut.title)).children(
                            shortcut.detail.map(|detail| {
                                div().text_size(pt(11.5)).text_color(palette.secondary()).child(baboon_core::say::said(detail))
                            }),
                        ),
                    ),
            );
        }
        page = page.child(list);
    }
    page
}

pub fn page(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.settings;
    let tab = view.tab.unwrap_or(Tab::General);
    let pane = catalog::pane(tab);
    // The head stays while the pane scrolls under it.
    let head = div().flex_none().w_full().border_b_1().border_color(palette.primary(0.1)).child(
        div()
            .flex()
            .items_center()
            .gap(pt(12.0))
            .w_full()
            .max_w(pt(WIDEST))
            .mx_auto()
            .px(pt(20.0))
            .py(pt(13.0))
            .child(tile(tab, 34.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_size(pt(17.0)).font_weight(FontWeight::SEMIBOLD).child(pane.title))
                    .child(
                        div().truncate().text_size(pt(12.0)).text_color(palette.secondary()).child(baboon_core::say::said(pane.summary)),
                    ),
            )
            // A window of their own is put away as any window is.
            .children((!shell.settings_windowed).then(|| {
                pill_button(palette, "settings-done", None, "Done", true)
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::Settings(SettingsAct::Close), window, cx)))
            })),
    );
    let detail = match tab {
        Tab::Appearance => appearance(shell, cx).into_any_element(),
        Tab::Shortcuts => shortcuts(palette).into_any_element(),
        Tab::Reviews => crate::review_pane::view(shell, cx).into_any_element(),
        Tab::SiliconBurn => crate::burn::settings_pane(shell, cx).into_any_element(),
        Tab::Tickets => crate::tickets_pane::view(shell, cx).into_any_element(),
        Tab::GitHub => crate::github_pane::view(shell, cx).into_any_element(),
        Tab::Commits => crate::setup_panes::commits(shell, cx),
        Tab::Agents => crate::setup_panes::agents(shell, cx),
        Tab::Pets => crate::pets::settings_pane(shell, cx).into_any_element(),
        Tab::Updates => crate::updates_pane::view(shell, cx).children(sections(shell, rows(tab, view), cx)).into_any_element(),
        Tab::DockedApps => {
            let mut parts = sections(shell, rows(tab, view), cx);
            let rest = parts.split_off(1.min(parts.len()));
            forms::form()
                .children(parts)
                .child(crate::docked::settings_apps(shell, cx))
                .children(rest)
                .child(accessibility(shell, "Docking moves another app’s window, which macOS allows only with Accessibility", cx))
                .into_any_element()
        }
        _ => {
            let now = standing(shell, tab, cx);
            forms::form().children(now).children(sections(shell, rows(tab, view), cx)).into_any_element()
        }
    };
    div().flex().size_full().child(sidebar(shell, cx)).child(
        div().flex().flex_col().flex_1().min_w_0().h_full().child(head).child(
            div()
                .id(SharedString::from(format!("settings-scroll-{}", pane.title)))
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .child(div().w_full().max_w(pt(WIDEST)).mx_auto().p(pt(20.0)).child(detail)),
        ),
    )
}

/// How wide a pane is let grow in a wide window.
const WIDEST: f32 = 820.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_is_idle_while_what_it_belongs_to_is_off() {
        let fresh = json!({});
        assert!(!idle(&fresh, &["agentAlertSoundName"]) && !idle(&fresh, &["launchAtLogin"]));
        assert!(idle(&json!({ "agentAlertSound": false }), &["agentAlertSoundName"]));
        // The deck is on until it is switched off; then its own switch and the fans still answer.
        assert!(!idle(&fresh, &["pulseDeck", "showClock"]) && !idle(&fresh, &["pulseDeck", "toolbarStats"]));
        let deckless = json!({ "pulseDeck": { "enabled": false } });
        assert!(idle(&deckless, &["pulseDeck", "showClock"]) && idle(&deckless, &["pulseDeck", "toolbarStats"]));
        assert!(!idle(&deckless, &["pulseDeck", "enabled"]) && !idle(&deckless, &["pulseDeck", "cooling", "enabled"]));
        let clockless = json!({ "pulseDeck": { "enabled": true, "showClock": false } });
        assert!(idle(&clockless, &["pulseDeck", "showSeconds"]) && !idle(&clockless, &["pulseDeck", "showClock"]));
    }

    #[test]
    fn neighbouring_panes_never_share_a_tile() {
        for pair in catalog::PANES.windows(2) {
            assert_ne!(face(pair[0].tab), face(pair[1].tab), "{} and {}", pair[0].title, pair[1].title);
        }
        let mut glyphs: Vec<_> = catalog::PANES.iter().map(|pane| face(pane.tab).0).collect();
        glyphs.sort_unstable();
        glyphs.dedup();
        assert_eq!(glyphs.len(), catalog::PANES.len(), "one glyph for each pane");
    }
}

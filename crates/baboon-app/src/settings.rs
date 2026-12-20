//! Settings: the panes of `baboon_core::settings_catalog`, with a search that finds a setting
//! by its name.
//!
//! The page draws from a copy of the engine's settings object and writes one key at a time
//! through `Engine::set_setting`, on the worker; a change shows at once and the copy is what
//! the engine kept afterwards. Every key is the one the state file has always used.

use crate::controls::{card, pill_button};
use crate::icons::icon;
use crate::input::{InputEvent, TextInput};
use crate::menu::MenuItem;
use crate::page_type::PageType;
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::settings_catalog::{self as catalog, Group, Tab};
use baboon_core::window::MainView;
use gpui::{div, prelude::*, AnyElement, Context, Div, Entity, FontWeight, SharedString, Subscription, Window};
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
    pub data_folder: String,
    pub search: Option<Entity<TextInput>>,
    pub query: String,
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
        Tab::PulseDeck => Some((MainView::PulseDeck, &["pulseDeck", "enabled"][..], false)),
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
            Row::Note(text) => text,
        })
        .collect()
}

fn pane_rows(tab: Tab, view: &SettingsView) -> Vec<Row> {
    match tab {
        Tab::General => vec![
            toggle("Show Baboon.sh in the menu bar", &["showInMenuBar"], true),
            toggle("Launch at login", &["launchAtLogin"], false),
            toggle("Close the progress sheet by itself once a pod operation is done", &["autoCloseOperationLog"], false),
            Row::Head("Data"),
            Row::Note(format!("Everything Baboon.sh keeps is in {}", view.data_folder)),
            Row::Button { title: "Reveal Data Folder", act: Act::RevealInFinder(view.data_folder.clone()) },
            Row::Head("Back up and restore"),
            Row::Note("One file with the app's data, the agents' sessions and settings, your repositories' unpushed work and your databases.".into()),
            Row::Button { title: "Back Up Baboon…", act: Act::Backup(crate::backup_sheets::BackupAct::OpenBackup) },
            Row::Button { title: "Restore from a Backup…", act: Act::Backup(crate::backup_sheets::BackupAct::OpenRestore) },
        ],
        Tab::Notifications => vec![
            Row::Head("When an agent finishes or stops"),
            toggle("Play a sound", &["agentAlertSound"], true),
            choice(
                "Sound",
                &["agentAlertSoundName"],
                &["Baboon chime", "Glass", "Ping", "Submarine", "Hero", "Purr", "Tink", "Sosumi", "Bottle"].map(|name| (name, name)),
                "Baboon chime",
            ),
            toggle("Show a notification", &["agentAlertNotify"], true),
        ],
        Tab::Updates => vec![toggle("Check when the app starts, and every 6 hours", &["checkForUpdatesOnLaunch"], true)],
        Tab::Cursor => vec![
            choice("Opening a pod or worktree uses", &["clickOpens"], &[("Cursor", "cursor"), ("Terminal", "terminal"), ("Cursor and a terminal", "both")], "cursor"),
            Row::Head("Cursor"),
            toggle("Open a new terminal in each Cursor window (⌃⇧`)", &["openTerminalOnLaunch"], true),
            choice("Cursor windows", &["cursorWindowSize"], &SIZES, "appDefault"),
            choice("Terminal windows", &["terminalWindowSize"], &SIZES, "appDefault"),
            Row::Note("Sizing a window needs Accessibility, which macOS asks for the first time.".into()),
        ],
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
        Tab::PulseDeck => vec![
            toggle("Show the Pulse Deck tab", &["pulseDeck", "enabled"], false),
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
            Row::Member { title: "Temperature", path: &["pulseDeck", "toolbarStats"], member: "temperature", order: &READOUTS },
            Row::Member { title: "Graphics", path: &["pulseDeck", "toolbarStats"], member: "gpu", order: &READOUTS },
            Row::Member { title: "Bluetooth batteries", path: &["pulseDeck", "toolbarStats"], member: "bluetooth", order: &READOUTS },
            Row::Note("Shown beside the zoom while the tab is on, as many as the bar has room for; the rest wait behind +N. The Mac is sampled while any is chosen.".into()),
            Row::Head("Readings"),
            choice("Refresh readings", &["pulseDeck", "refreshSeconds"], &[("Every second", 1), ("Every 2 seconds", 2), ("Every 5 seconds", 5)], 2),
            Row::Head("Cooling"),
            Row::Toggle {
                title: "Automatic cooling",
                path: &["pulseDeck", "cooling", "enabled"],
                default: false,
                note: Some("Raises the fans as the chip warms, ahead of macOS; needs the fan helper."),
            },
        ],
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
            Row::Toggle {
                title: "Keep docked windows in place",
                path: &["dockedApps", "locked"],
                default: true,
                note: Some("Locked, a docked window is put back over its area; unlocked, a pick only brings the app forward."),
            },
            Row::Note("Apps are added from the tab's own row, or here once one is docked: the tab appears when there is an app to show.".into()),
            Row::Button { title: "Add App…", act: Act::Docked(crate::docked::DockedAct::Choose) },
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
    fn read_settings(&mut self, cx: &mut Context<Self>) {
        self.ask_then(
            cx,
            |api| {
                (
                    api.engine.state.extra.get("settings").cloned().unwrap_or_else(|| json!({})),
                    api.engine.data_dir().to_string_lossy().into_owned(),
                )
            },
            |shell, (values, folder), cx| {
                shell.settings.values = values;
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
                        InputEvent::Submitted(_) => {}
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
                self.ask_then(
                    cx,
                    move |api| {
                        let keys: Vec<&str> = path.iter().map(String::as_str).collect();
                        api.engine.set_setting(&keys, value);
                        api.engine.state.extra.get("settings").cloned().unwrap_or_else(|| json!({}))
                    },
                    |shell, values, cx| {
                        shell.settings.values = values;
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

fn glyph(tab: Tab) -> &'static str {
    match tab {
        Tab::General => "gear",
        Tab::Appearance => "circle",
        Tab::Shortcuts => "code",
        Tab::Notifications => "bubble",
        Tab::Updates => "arrow-down",
        Tab::Cursor => "grid",
        Tab::Terminals => "terminal",
        Tab::Commits => "check",
        Tab::Reviews => "pull-request",
        Tab::Headroom => "pulse",
        Tab::Tickets => "pin",
        Tab::GitHub => "branch",
        Tab::Agents => "graph",
        Tab::Grotto => "cave",
        Tab::SiliconBurn => "flame",
        Tab::PulseDeck => "pulse",
        Tab::DockedApps => "dock",
        Tab::KeepAwake => "clock",
        Tab::Pets => "paw",
    }
}

fn sidebar(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.settings;
    let found = catalog::search(&view.query);
    let mut list = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(pt(2.0))
        .w(pt(250.0))
        .h_full()
        .p(pt(10.0))
        .border_r_1()
        .border_color(palette.primary(0.08))
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(6.0))
                .h(pt(30.0))
                .px(pt(8.0))
                .mb(pt(6.0))
                .rounded(pt(7.0))
                .bg(palette.primary(0.06))
                .child(icon("search").size(pt(12.0)).text_color(palette.tertiary()))
                .children(view.search.clone().map(|input| div().flex_1().min_w_0().text_size(pt(12.5)).child(input))),
        );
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
                .px(pt(8.0))
                .pt(pt(10.0))
                .pb(pt(3.0))
                .text_size(pt(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.tertiary())
                .child(group.title().to_uppercase()),
        );
        for (pane, hit) in panes {
            let tab = pane.tab;
            let selected = view.tab == Some(tab);
            list =
                list.child(
                    div()
                        .id(SharedString::from(format!("settings-tab-{}", pane.title)))
                        .flex()
                        .items_center()
                        .gap(pt(8.0))
                        .w_full()
                        .min_h(pt(30.0))
                        .px(pt(8.0))
                        .py(pt(3.0))
                        .rounded(pt(7.0))
                        .cursor_pointer()
                        .when(selected, |this| this.bg(palette.accent.opacity(0.16)))
                        .when(!selected, |this| this.hover(|style| style.bg(palette.primary(0.06))))
                        .child(icon(glyph(tab)).size(pt(13.0)).text_color(if selected { palette.accent } else { palette.secondary() }))
                        .child(div().flex().flex_col().min_w_0().child(div().truncate().child(pane.title)).children(
                            hit.map(|setting| div().truncate().text_size(pt(10.5)).text_color(palette.tertiary()).child(setting)),
                        ))
                        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Settings(SettingsAct::Show(tab)), window, cx))),
                );
        }
    }
    list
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

fn row(shell: &Shell, index: usize, row: Row, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let values = &shell.settings.values;
    let base = div().flex().items_center().gap(pt(12.0)).w_full().min_h(pt(38.0)).px(pt(14.0)).text_size(pt(13.0));
    match row {
        Row::Head(title) => div()
            .px(pt(14.0))
            .pt(pt(14.0))
            .pb(pt(4.0))
            .text_size(pt(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(palette.tertiary())
            .child(title.to_uppercase())
            .into_any_element(),
        Row::Note(text) => {
            div().px(pt(14.0)).py(pt(6.0)).text_size(pt(11.5)).text_color(palette.secondary()).child(text).into_any_element()
        }
        Row::Toggle { title, path, default, note } => {
            let on = at(values, path).and_then(Value::as_bool).unwrap_or(default);
            let keys = owned(path);
            base.id(SharedString::from(format!("setting-{index}")))
                .cursor_pointer()
                .hover(|style| style.bg(palette.primary(0.04)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(title)
                        .children(note.map(|note| div().text_size(pt(11.0)).text_color(palette.secondary()).child(note))),
                )
                .child(switch(palette, on))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run(Act::Settings(SettingsAct::Set { path: keys.clone(), value: json!(!on) }), window, cx)
                }))
                .into_any_element()
        }
        Row::Member { title, path, member, order } => {
            let chosen: Vec<String> = at(values, path)
                .and_then(Value::as_array)
                .map(|all| all.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            let on = chosen.iter().any(|each| each == member);
            let keys = owned(path);
            base.id(SharedString::from(format!("setting-{index}")))
                .cursor_pointer()
                .hover(|style| style.bg(palette.primary(0.04)))
                .child(div().flex_1().min_w_0().child(title))
                .child(switch(palette, on))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let kept: Vec<&str> = order
                        .iter()
                        .copied()
                        .filter(|each| if *each == member { !on } else { chosen.iter().any(|one| one == each) })
                        .collect();
                    this.run(Act::Settings(SettingsAct::Set { path: keys.clone(), value: json!(kept) }), window, cx)
                }))
                .into_any_element()
        }
        Row::Choice { title, path, options, default } => {
            let current = at(values, path).cloned().unwrap_or(default);
            let label =
                options.iter().find(|(_, value)| *value == current).map(|(label, _)| label.clone()).unwrap_or_else(|| current.to_string());
            let keys = owned(path);
            base.child(div().flex_1().min_w_0().child(title))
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
                        .cursor_pointer()
                        .hover(|style| style.bg(palette.primary(0.08)))
                        .child(label)
                        .child(icon("chevron-down").size(pt(10.0)).text_color(palette.tertiary()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run(Act::Settings(SettingsAct::Choose { path: keys.clone() }), window, cx)
                        })),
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
        .child(icon("star").size(pt(13.0)).text_color(palette.yellow()))
        .child(div().flex_1().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).child("Favourites"))
        .child(
            pill_button(palette, "next-favourite", None, "Next Favourite", false)
                .when(list.len() < 2, |this| this.opacity(0.45))
                .tip(palette, "What the toolbar's theme button does (⌥⌘T)")
                .when(list.len() >= 2, |this| this.on_click(cx.listener(|this, _, window, cx| this.run(Act::CycleTheme, window, cx)))),
        );
    let note = |text: &'static str| div().text_size(pt(11.0)).text_color(palette.secondary()).child(text);
    let mut section = div().flex().flex_col().gap(pt(8.0)).w_full().child(head);
    if list.is_empty() {
        return section.child(note("None yet. Pin a theme below; the theme button in the toolbar cycles through the pinned ones."));
    }
    let mut chain = div().flex().flex_wrap().items_center().gap(pt(6.0));
    for (index, theme) in list.iter().enumerate() {
        let current = theme.id == snapshot.theme_id;
        if index > 0 {
            chain = chain.child(icon("arrow-right").size(pt(10.0)).text_color(palette.tertiary()));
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
        "The theme button in the toolbar cycles through these, in this order (⌥⌘T); right-click it to pick one. Pin and unpin themes below.",
    ));
    section
}

fn appearance(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let snapshot = &shell.snapshot;
    let mut body = div().flex().flex_col().gap(pt(14.0)).w_full().child(favourites(shell, cx));
    for group in baboon_core::themes::Group::ALL {
        let mut grid = div().flex().flex_wrap().gap(pt(10.0));
        for theme in baboon_core::themes::ALL.iter().filter(|theme| theme.group == group) {
            let selected = snapshot.theme_id == theme.id;
            let favorite = snapshot.favorite_themes.iter().any(|id| id == theme.id);
            let (id, star) = (theme.id.to_string(), theme.id.to_string());
            let swatch = crate::theme::Palette::of(theme, true);
            grid = grid.child(
                card(palette, 10.0)
                    .id(SharedString::from(format!("theme-{}", theme.id)))
                    .flex()
                    .items_center()
                    .gap(pt(9.0))
                    .w(pt(232.0))
                    .p(pt(9.0))
                    .cursor_pointer()
                    .when(selected, |this| this.border_color(palette.accent))
                    .hover(|style| style.bg(palette.primary(0.05)))
                    .child(
                        div()
                            .flex_none()
                            .size(pt(28.0))
                            .rounded(pt(7.0))
                            .bg(swatch.surface)
                            .border_1()
                            .border_color(palette.primary(0.14))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(div().size(pt(10.0)).rounded_full().bg(swatch.accent)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_size(pt(12.5)).font_weight(FontWeight::MEDIUM).child(theme.name))
                            .child(div().truncate().text_size(pt(10.5)).text_color(palette.secondary()).child(theme.tagline)),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("theme-star-{}", theme.id)))
                            .cursor_pointer()
                            .child(icon("pin").size(pt(12.0)).text_color(if favorite { palette.orange() } else { palette.primary(0.25) }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.run(Act::Settings(SettingsAct::FavoriteTheme(star.clone())), window, cx)
                            })),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| this.run(Act::SetTheme(id.clone()), window, cx))),
            );
        }
        body = body
            .child(
                div()
                    .text_size(pt(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.tertiary())
                    .child(group.title().to_uppercase()),
            )
            .child(grid);
    }
    let mut zoom = div().flex().items_center().gap(pt(6.0)).child(div().mr(pt(8.0)).text_size(pt(13.0)).child("Zoom"));
    for level in [0.8, 0.9, 1.0, 1.1, 1.25, 1.5] {
        let on = (snapshot.zoom - level).abs() < 0.005;
        zoom = zoom.child(
            pill_button(palette, format!("zoom-{level}"), None, format!("{:.0}%", level * 100.0), on)
                .tabular()
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::SetZoom(level), window, cx))),
        );
    }
    body.child(
        div()
            .text_size(pt(11.5))
            .text_color(palette.secondary())
            .child("The pin marks a favourite: the brush in the top bar, and ⌥⌘T, cycle through them."),
    )
    .child(zoom)
}

/// Settings → Shortcuts: the catalog as a list, keys on the left.
fn shortcuts(palette: &Palette) -> Div {
    let mut page = div().flex().flex_col().w_full().gap(pt(20.0)).child(
        div()
            .text_size(pt(12.5))
            .text_color(palette.secondary())
            .child("Every key the app answers to. The palette (⌘P) shows a command’s key beside it as well."),
    );
    for group in baboon_core::shortcuts::GROUPS {
        let mut list = div()
            .flex()
            .flex_col()
            .w_full()
            .gap(pt(8.0))
            .child(div().text_size(pt(14.0)).font_weight(FontWeight::SEMIBOLD).child(group.title));
        for shortcut in group.shortcuts {
            list =
                list.child(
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
                                    .font_family("Menlo")
                                    .text_size(pt(12.0))
                                    .child(shortcut.keys),
                            ),
                        )
                        .child(div().flex().flex_col().flex_1().min_w_0().gap(pt(2.0)).child(shortcut.title).children(
                            shortcut.detail.map(|detail| div().text_size(pt(11.5)).text_color(palette.secondary()).child(detail)),
                        )),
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
    let mut detail = div().flex().flex_col().gap(pt(14.0)).w_full().max_w(pt(820.0)).mx_auto().px(pt(28.0)).py(pt(22.0)).child(
        div()
            .flex()
            .items_center()
            .gap(pt(12.0))
            .child(icon(glyph(tab)).size(pt(22.0)).text_color(palette.accent))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .child(div().text_size(pt(19.0)).font_weight(FontWeight::SEMIBOLD).child(pane.title))
                    .child(div().text_size(pt(12.5)).text_color(palette.secondary()).child(pane.summary)),
            )
            // A window of their own is put away as any window is.
            .children((!shell.settings_windowed).then(|| {
                pill_button(palette, "settings-done", None, "Done", true)
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::Settings(SettingsAct::Close), window, cx)))
            })),
    );
    detail = match tab {
        Tab::Appearance => detail.child(appearance(shell, cx)),
        Tab::Shortcuts => detail.child(shortcuts(palette)),
        Tab::Reviews => detail.child(crate::review_pane::view(shell, cx)),
        Tab::SiliconBurn => detail.child(crate::burn::settings_pane(shell, cx)),
        Tab::Tickets => detail.child(crate::tickets_pane::view(shell, cx)),
        Tab::GitHub => detail.child(crate::github_pane::view(shell, cx)),
        Tab::Commits => detail.child(crate::setup_panes::commits(shell, cx)),
        Tab::Agents => detail.child(crate::setup_panes::agents(shell, cx)),
        Tab::Pets => detail.child(crate::pets::settings_pane(shell, cx)),
        Tab::Updates => {
            let mut list = card(palette, 12.0).flex().flex_col().w_full().py(pt(4.0));
            for (index, each) in rows(tab, view).into_iter().enumerate() {
                list = list.child(row(shell, index, each, cx));
            }
            detail.child(crate::updates_pane::view(shell, cx)).child(list)
        }
        _ => {
            let mut list = card(palette, 12.0).flex().flex_col().w_full().py(pt(4.0));
            for (index, each) in rows(tab, view).into_iter().enumerate() {
                list = list.child(row(shell, index, each, cx));
            }
            detail.child(list)
        }
    };
    div()
        .flex()
        .size_full()
        .child(sidebar(shell, cx))
        .child(div().flex_1().min_w_0().h_full().child(div().id("settings-scroll").size_full().overflow_y_scroll().child(detail)))
}

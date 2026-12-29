//! The Pulse Deck: clocks, the Mac's readings with their recent history, thermals, fans, Keep
//! Awake, the network and what room is left.
//!
//! Nothing of it runs until it is looked at: the deck's reader thread is made when the page is
//! first shown. Readings are taken off the window's thread by the
//! deck (`baboon_core::pulse::deck::Deck`), only while the page is showing, and the page is
//! redrawn only when the deck's revision moves. Clock ticks and sensor values never go into
//! the engine's snapshot.

use crate::controls::{card, pill_button, segment, segmented_well, Segment};
use crate::icons::icon;
use crate::page_type::PageType;
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::pulse::deck::{Awake, Deck, DeckState, SpeedTest};
use baboon_core::pulse::thermal::Group;
use baboon_core::pulse::{AwakeSettings, ClockFace, Level, Settings, Stat};
use baboon_core::system::{AwakeDriving, Reading};
use gpui::{
    canvas, div, linear_color_stop, linear_gradient, point, prelude::*, px, AnyElement, Bounds, Context, Div, FontWeight, Hsla,
    PathBuilder, SharedString, Window,
};

const CONSUMER: &str = "page";
/// The top bar's readings: a second consumer of the same deck, which keeps it sampling while
/// the page itself is not the one on screen.
const BAR: &str = "bar";
/// The menu bar panel's three figures: a third, while its Pulse Deck page is the one open.
const PANEL: &str = "panel";

#[derive(Clone, Debug, PartialEq)]
pub enum PulseAct {
    ToggleThermals,
    ToggleAwake,
    /// Held awake from now for this many minutes (none: until it is turned off), this once:
    /// the default length in the settings stays.
    AwakeStart(i64),
    AwakeFor(i64),
    AwakeDisplay(bool),
    SpeedTest,
    CancelSpeedTest,
    DisplayMenu,
    Refresh(i64),
    ShowClock(bool),
    ShowSeconds(bool),
    TwentyFour(bool),
    AutoCooling(bool),
    /// Read the Bluetooth batteries again now rather than at the minute.
    ReadBatteries,
    /// Makes the Bluetooth central, which is what has macOS ask the user.
    AllowBluetooth,
    /// Opens the sheet that chooses the clocks, or puts it away.
    Zones(bool),
    /// The large clock's zone; none follows the Mac's own.
    MainZone(Option<String>),
    /// Pins a city beside the large clock, or takes it down.
    PinZone(String),
    /// The Fans card: the helper's setup, a speed by hand, automatic cooling's temperatures.
    Fans(crate::pulse_fans::FanAct),
}

/// What reads macOS's list of connected Bluetooth devices: a subprocess in the app, a list
/// made up under test.
pub type BatteryReader = std::sync::Arc<dyn Fn() -> Option<Vec<baboon_core::bluetooth::Entry>> + Send + Sync>;

#[derive(Default)]
pub struct PulseView {
    /// The reader thread; made when the page is first shown.
    pub deck: Option<Deck>,
    /// What makes a reader: the Mac's own in the app, a stand-in under test.
    pub reader: Option<Box<dyn Fn() -> Box<dyn Reading> + 'static>>,
    pub state: DeckState,
    pub settings: Settings,
    pub awake_settings: AwakeSettings,
    pub limits: baboon_core::headroom::Limits,
    pub awake: Awake,
    /// What holds the Mac awake; absent under test, where nothing is held.
    pub awake_driver: Option<Box<dyn AwakeDriving>>,
    pub speed: SpeedTest,
    pub thermals_open: bool,
    /// The Bluetooth batteries the card and the top bar show.
    pub bluetooth: baboon_core::bluetooth::Monitor,
    pub battery_reader: Option<BatteryReader>,
    /// What asks other makers' devices themselves, once allowed.
    pub central: crate::pulse_bluetooth::CentralState,
    pub showing: bool,
    /// The top bar has readings to show, and the deck has been told so.
    bar_on: bool,
    /// The menu bar's panel is showing its Pulse Deck page.
    panel_on: bool,
    /// The engine has been asked for the deck's settings.
    asked: bool,
    watching: bool,
    started: bool,
    /// The clock the page says the time by; a test fixes it.
    pub now: Option<f64>,
    /// The clocks the card and the top bar draw, made from the settings off the drawing path.
    pub faces: Vec<ClockFace>,
    pub(crate) faces_key: Option<crate::pulse_clock::FacesKey>,
    pub(crate) faces_at: f64,
    /// Each face's sky, while the page shows.
    pub weather: baboon_core::weather::Weather,
    /// What is asked for it; absent under test, where nothing leaves the Mac.
    pub weather_service: Option<crate::pulse_clock::Sky>,
    /// Whether this Mac reads Fahrenheit; asked once, or fixed by a test.
    pub fahrenheit: Option<bool>,
    pub(crate) asking_degrees: bool,
    /// The deck's settings have come from the engine: before that the clocks are a guess.
    pub(crate) settings_read: bool,
    pub(crate) weather_at: f64,
    /// The sheet that chooses the clocks, while it is up.
    pub zones: Option<crate::pulse_clock::ZonePicker>,
    /// The Fans card's own state, and the fans' owner thread when there is one.
    pub fan_card: crate::pulse_fans::FanCard,
    /// Where the four summary cards were laid out last, by pair: what a test reads to see them
    /// go four across, two and two, or one above the other.
    pub summary_cards: [std::rc::Rc<std::cell::RefCell<Vec<gpui::Bounds<gpui::Pixels>>>>; 2],
}

impl PulseView {
    /// How many summary cards share each row, top to bottom, as last drawn.
    pub fn summary_rows(&self) -> Vec<usize> {
        let mut tops: Vec<(i32, usize)> = Vec::new();
        for bounds in self.summary_cards.iter().flat_map(|pair| pair.borrow().clone()) {
            let top = f32::from(bounds.origin.y).round() as i32;
            match tops.iter_mut().find(|(at, _)| (*at - top).abs() <= 1) {
                Some((_, count)) => *count += 1,
                None => tops.push((top, 1)),
            }
        }
        tops.sort();
        tops.into_iter().map(|(_, count)| count).collect()
    }
}

impl PulseView {
    pub fn now(&self) -> f64 {
        self.now.unwrap_or_else(baboon_core::time::now_seconds)
    }

    fn interval(&self) -> i64 {
        if self.speed.running {
            1
        } else {
            self.settings.interval()
        }
    }

    pub(crate) fn load(&self) -> f64 {
        self.state.snapshot.cpu.map_or(0.0, |cpu| cpu / 100.0)
    }
}

impl Shell {
    /// The page is on screen, or left it: the deck samples only while it is.
    /// What the deck needs before anything of it is drawn: its settings, asked for once, and,
    /// when something is about to read from it, the reader thread.
    pub(crate) fn pulse_prepare(&mut self, reader: bool, cx: &mut Context<Self>) {
        if reader && self.pulse.deck.is_none() {
            if let Some(make) = &self.pulse.reader {
                self.pulse.deck = Some(Deck::new(make()));
            }
        }
        if !self.pulse.asked {
            self.pulse.asked = true;
            // The settings are the engine's; the page keeps the copy it draws from.
            self.ask_then(
                cx,
                |api| (api.engine.pulse_deck_settings(), api.engine.awake_settings(), api.engine.headroom_limits()),
                |shell, (settings, awake, limits), cx| {
                    shell.pulse.settings = settings;
                    shell.pulse.settings_read = true;
                    shell.pulse_faces();
                    shell.pulse_weather(cx);
                    shell.pulse.limits = limits;
                    shell.pulse.awake_settings = awake.clone();
                    if !shell.pulse.started {
                        shell.pulse.started = true;
                        let (now, load) = (shell.pulse.now(), shell.pulse.load());
                        let view = &mut shell.pulse;
                        if let Some(driver) = view.awake_driver.as_deref_mut() {
                            view.awake.start(&awake, driver, now, load);
                        }
                    }
                    shell.pulse_apply_visibility();
                    cx.notify();
                },
            );
        }
    }

    /// The top bar's share of the deck, looked at with the window's tick: with the tab on, the
    /// settings are there for the clocks, and the deck samples while the bar shows readings.
    pub fn pulse_bar_tick(&mut self, cx: &mut Context<Self>) {
        let enabled = self.snapshot.available.contains(&baboon_core::window::MainView::PulseDeck);
        // Keep Awake is the app's, with the tab on or off.
        self.awake_tick(cx);
        let wants = enabled && self.pulse.settings.toolbar_stats.iter().any(|stat| stat.offered());
        if wants {
            self.pulse_prepare(true, cx);
        }
        let panel = enabled && self.menu_bar.section == baboon_core::window::MainView::PulseDeck && self.menu_bar.on_screen();
        if panel {
            self.pulse_prepare(true, cx);
        }
        if (wants != self.pulse.bar_on || panel != self.pulse.panel_on) && self.pulse.deck.is_some() {
            self.pulse.bar_on = wants;
            self.pulse.panel_on = panel;
            self.pulse_apply_visibility();
        }
        let wants = wants || panel;
        // Automatic cooling is the one part of the deck that runs with its page hidden: with
        // the tab on, its settings are read so the fans' owner can be told of them.
        if enabled && self.pulse.fan_card.worker.is_some() {
            self.pulse_prepare(false, cx);
            let showing = self.pulse.showing;
            self.pulse_fans_tick(showing, cx);
        }
        self.pulse_batteries(cx);
        if enabled && self.pulse.asked {
            self.pulse_faces();
        }
        // The page's own loop takes the readings while it shows.
        if wants && !self.pulse.showing {
            if let Some(deck) = &self.pulse.deck {
                let state = deck.state();
                if state.revision != self.pulse.state.revision {
                    self.pulse.state = state;
                    cx.notify();
                }
            }
        }
    }

    /// The window came into use or left it. The deck reads only for a window in use with its
    /// page showing: one left behind another app's stops sampling, as one whose tab is hidden.
    pub fn window_activation(&mut self, active: bool, cx: &mut Context<Self>) {
        let on_pulse = self.selection.workbench.is_none() && self.selection.main_view == baboon_core::window::MainView::PulseDeck;
        self.pulse_visible(active && on_pulse, cx);
    }

    pub fn pulse_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if visible {
            self.pulse_prepare(true, cx);
            if self.pulse.deck.is_none() {
                return;
            }
        }
        if self.pulse.showing == visible {
            return;
        }
        self.pulse.showing = visible;
        if !visible {
            self.pulse.speed.cancel();
            self.pulse.zones = None;
        }
        // Weather stops with the page and starts with it.
        self.pulse_faces();
        self.pulse_weather(cx);
        self.pulse_apply_visibility();
        if visible && !self.pulse.watching {
            // One light loop while the page shows: the deck's revision is looked at, and the
            // page is redrawn when it moved or a clock's second passed.
            self.pulse.watching = true;
            cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                let going = this.update(cx, |shell: &mut Shell, cx| {
                    if !shell.pulse.showing {
                        shell.pulse.watching = false;
                        return false;
                    }
                    shell.pulse_read(cx);
                    true
                });
                if !matches!(going, Ok(true)) {
                    break;
                }
            })
            .detach();
        }
    }

    fn pulse_apply_visibility(&self) {
        let view = &self.pulse;
        if let Some(deck) = &view.deck {
            deck.set_visible(view.showing, CONSUMER, view.interval(), view.thermals_open);
            deck.set_visible(view.bar_on, BAR, view.settings.interval(), false);
            deck.set_visible(view.panel_on, PANEL, view.settings.interval().max(2), false);
        }
    }

    /// The Bluetooth batteries: read while the card or a chip of theirs is on screen, macOS's
    /// list once a minute, off the main thread, the answer taken only if nothing hid meanwhile.
    pub fn pulse_batteries(&mut self, cx: &mut Context<Self>) {
        let view = &mut self.pulse;
        let in_bar = view.bar_on && view.settings.toolbar_stats.contains(&Stat::Bluetooth);
        let was = view.bluetooth.is_active();
        view.bluetooth.set_visible(view.showing, CONSUMER);
        view.bluetooth.set_visible(in_bar, BAR);
        match (was, self.pulse.bluetooth.is_active()) {
            (false, true) => self.pulse_bluetooth_resume(),
            (true, false) => self.pulse_bluetooth_pause(),
            _ => {}
        }
        let view = &mut self.pulse;
        let now = baboon_core::time::now_seconds();
        if !view.bluetooth.due(now) {
            return;
        }
        let Some(reader) = view.battery_reader.clone() else { return };
        let ticket = view.bluetooth.begin(now);
        cx.spawn(async move |this, cx| {
            let profile = cx.background_executor().spawn(async move { reader() }).await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                shell.pulse.bluetooth.take(ticket, profile);
                shell.pulse_bluetooth_rescan();
                cx.notify();
            });
        })
        .detach();
    }

    /// Takes what the deck has read since the last look.
    pub fn pulse_read(&mut self, cx: &mut Context<Self>) {
        self.pulse_batteries(cx);
        self.pulse_faces();
        self.pulse_weather(cx);
        let Some(deck) = &self.pulse.deck else { return };
        let state = deck.state();
        if state.revision != self.pulse.state.revision || state.monitoring != self.pulse.state.monitoring {
            self.pulse.state = state;
        }
        let (now, load) = (self.pulse.now(), self.pulse.load());
        let view = &mut self.pulse;
        if let Some(driver) = view.awake_driver.as_deref_mut() {
            if view.awake.next_tick(now).is_some_and(|at| at <= now) {
                view.awake.tick(driver, now, load);
            }
        }
        cx.notify();
    }

    pub(crate) fn pulse_settings(&mut self, cx: &mut Context<Self>, change: impl Fn(&mut Settings) + Send + 'static) {
        change(&mut self.pulse.settings);
        self.pulse_faces();
        self.pulse_weather(cx);
        self.pulse_apply_visibility();
        self.ask(move |api| {
            api.engine.update_pulse_deck_settings(|settings| change(settings));
        });
        cx.notify();
    }

    fn pulse_awake_settings(&mut self, cx: &mut Context<Self>, change: impl Fn(&mut AwakeSettings) + Send + 'static) {
        change(&mut self.pulse.awake_settings);
        let (now, load) = (self.pulse.now(), self.pulse.load());
        let view = &mut self.pulse;
        if let Some(driver) = view.awake_driver.as_deref_mut() {
            view.awake.configure(&view.awake_settings, driver, now, load);
        }
        self.ask(move |api| {
            api.engine.update_awake_settings(|settings| change(settings));
        });
        cx.notify();
    }

    pub fn pulse_act(&mut self, act: PulseAct, window: &mut Window, cx: &mut Context<Self>) {
        let (now, load) = (self.pulse.now(), self.pulse.load());
        match act {
            PulseAct::ReadBatteries => {
                self.pulse.bluetooth.refresh();
                self.pulse_bluetooth_rescan();
                self.pulse_batteries(cx);
            }
            PulseAct::AllowBluetooth => self.pulse_bluetooth_allow(cx),
            PulseAct::ToggleThermals => {
                self.pulse.thermals_open = !self.pulse.thermals_open;
                self.pulse_apply_visibility();
            }
            PulseAct::ToggleAwake | PulseAct::AwakeStart(_) if !baboon_core::platform::KEEPS_AWAKE => {}
            PulseAct::ToggleAwake => {
                let view = &mut self.pulse;
                match view.awake_driver.as_deref_mut() {
                    Some(driver) => view.awake.toggle(driver, now, load),
                    None => view.awake.message = Some("Keep Awake is not available here.".into()),
                }
            }
            PulseAct::AwakeStart(minutes) => {
                let view = &mut self.pulse;
                match view.awake_driver.as_deref_mut() {
                    Some(driver) => view.awake.set_enabled(true, Some(minutes), driver, now, load),
                    None => view.awake.message = Some("Keep Awake is not available here.".into()),
                }
            }
            PulseAct::AwakeFor(minutes) => {
                self.pulse_awake_settings(cx, move |settings| settings.duration_minutes = minutes);
                let view = &mut self.pulse;
                if let Some(driver) = view.awake_driver.as_deref_mut().filter(|_| view.awake.requested) {
                    view.awake.set_enabled(true, Some(minutes), driver, now, load);
                }
            }
            PulseAct::AwakeDisplay(on) => self.pulse_awake_settings(cx, move |settings| settings.keep_display_awake = on),
            PulseAct::SpeedTest => {
                let Some(ticket) = self.pulse.speed.start() else { return };
                self.pulse_apply_visibility();
                cx.spawn(async move |this, cx| {
                    let outcome = cx.background_executor().spawn(async { SpeedTest::measure() }).await;
                    let _ = this.update(cx, |shell: &mut Shell, cx| {
                        shell.pulse.speed.finish(ticket, outcome);
                        shell.pulse_apply_visibility();
                        cx.notify();
                    });
                })
                .detach();
            }
            PulseAct::CancelSpeedTest => {
                self.pulse.speed.cancel();
                self.pulse_apply_visibility();
            }
            PulseAct::DisplayMenu => {
                use crate::menu::MenuItem;
                let settings = &self.pulse.settings;
                let mut items = vec![MenuItem::Header("Refresh every".into())];
                for (seconds, title) in [(1, "1 second"), (2, "2 seconds"), (5, "5 seconds")] {
                    items.push(MenuItem::checked(title, settings.refresh_seconds == seconds, Act::Pulse(PulseAct::Refresh(seconds))));
                }
                items.push(MenuItem::Separator);
                items.push(MenuItem::checked("Show the clock", settings.show_clock, Act::Pulse(PulseAct::ShowClock(!settings.show_clock))));
                items.push(MenuItem::checked(
                    "Show seconds",
                    settings.show_seconds,
                    Act::Pulse(PulseAct::ShowSeconds(!settings.show_seconds)),
                ));
                items.push(MenuItem::checked(
                    "24-hour clock",
                    settings.use_24_hour_clock,
                    Act::Pulse(PulseAct::TwentyFour(!settings.use_24_hour_clock)),
                ));
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
            PulseAct::Refresh(seconds) => self.pulse_settings(cx, move |settings| settings.refresh_seconds = seconds),
            PulseAct::ShowClock(on) => self.pulse_settings(cx, move |settings| settings.show_clock = on),
            PulseAct::ShowSeconds(on) => self.pulse_settings(cx, move |settings| settings.show_seconds = on),
            PulseAct::TwentyFour(on) => self.pulse_settings(cx, move |settings| settings.use_24_hour_clock = on),
            PulseAct::AutoCooling(on) => self.pulse_settings(cx, move |settings| settings.cooling.enabled = on),
            PulseAct::Fans(act) => self.fan_act(act, cx),
            PulseAct::Zones(open) => self.pulse_zones(open, cx),
            PulseAct::MainZone(id) => self.pulse_settings(cx, move |settings| settings.clock_time_zone_id = id.clone()),
            PulseAct::PinZone(id) => self.pulse_settings(cx, move |settings| settings.toggle_world_clock(&id)),
        }
        cx.notify();
    }
}

// MARK: The top bar

/// The room a clock takes in the top bar, in points: its time, its city, its padding.
pub fn bar_clock_width(face: &ClockFace, now: i64) -> f32 {
    baboon_core::toolbar::clock_width(&face.hour_minute(now), &face.city)
}

/// A reading as the More menu names it when the strip has no room for it: its title, its
/// figure, and a mark when it is high.
pub fn bar_reading_line(shell: &Shell, stat: Stat) -> String {
    if stat == Stat::Bluetooth {
        let devices = shell.pulse.bluetooth.reporting();
        let mark = if shell.pulse.bluetooth.worst_level() == Level::Alert { " ⚠︎" } else { "" };
        if devices.is_empty() {
            return "Bluetooth batteries: none reporting".to_string();
        }
        let each: Vec<String> = devices.iter().map(|device| format!("{} {}%", device.name, device.percent().unwrap_or(0))).collect();
        return format!("{}{mark}", each.join(" · "));
    }
    let snapshot = &shell.pulse.state.snapshot;
    let mark = if snapshot.level(stat, &shell.pulse.limits) == Level::Alert { " ⚠︎" } else { "" };
    format!("{}: {}{mark}", stat.title(), snapshot.value(stat).unwrap_or_else(|| "—".into()))
}

/// The room a reading takes in the top bar: its glyph, the widest value it can show, the gap.
pub fn bar_stat_width(shell: &Shell, stat: Stat) -> f32 {
    match stat {
        // A chip per device that reports, as the bar draws them.
        Stat::Bluetooth => baboon_core::toolbar::chips_width(stat.widest(), shell.pulse.bluetooth.reporting().len()),
        _ => baboon_core::toolbar::stat_width(stat.widest()),
    }
}

/// The clocks the top bar shows, when the deck's tab is on and the setting asks for them.
pub fn bar_faces(shell: &Shell) -> Vec<ClockFace> {
    let on = shell.snapshot.available.contains(&baboon_core::window::MainView::PulseDeck) && shell.pulse.asked;
    if on && shell.pulse.settings.show_clocks_in_toolbar {
        shell.pulse.faces.clone()
    } else {
        Vec::new()
    }
}

/// The readings the top bar shows, in the deck's own order.
pub fn bar_stats(shell: &Shell) -> Vec<Stat> {
    if shell.snapshot.available.contains(&baboon_core::window::MainView::PulseDeck) {
        shell.pulse.settings.toolbar_stats.iter().copied().filter(|stat| stat.offered()).collect()
    } else {
        Vec::new()
    }
}

fn bar_capsule(palette: &Palette, id: &'static str) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .tabular()
        .flex()
        .flex_none()
        .items_center()
        .h(pt(28.0))
        .rounded_full()
        .bg(palette.primary(0.06))
        .border_1()
        .border_color(palette.primary(0.12))
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.1)))
}

/// The clocks strip: the main clock in the accent, then the pinned cities; a click opens the deck.
pub fn bar_clocks(shell: &Shell, faces: &[ClockFace], cx: &mut Context<Shell>) -> gpui::Stateful<Div> {
    let palette = &shell.palette;
    let now = shell.pulse.now() as i64;
    let mut strip = bar_capsule(palette, "bar-clocks");
    for (index, face) in faces.iter().enumerate() {
        if index > 0 {
            strip = strip.child(div().flex_none().w(gpui::px(1.0)).h(pt(14.0)).bg(palette.primary(0.12)));
        }
        strip = strip.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(6.0))
                .px(pt(10.0))
                .child(
                    div()
                        .text_size(pt(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if index == 0 { palette.accent } else { palette.text() })
                        .child(face.hour_minute(now)),
                )
                .child(
                    div()
                        .max_w(pt(110.0))
                        .truncate()
                        .text_size(pt(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.secondary())
                        .child(face.city.clone()),
                ),
        );
    }
    let mut lines: Vec<String> = faces
        .iter()
        .map(|face| {
            format!("{}: {}, {} ({})", face.title, face.hour_minute(now), face.zone.civil(now).short_date(), face.zone.abbreviation(now))
        })
        .collect();
    lines.push("Click for the Pulse Deck".into());
    strip
        .tip(palette, lines.join("\n"))
        .on_click(cx.listener(|this, _, window, cx| this.run(Act::ShowMainView(baboon_core::window::MainView::PulseDeck), window, cx)))
}

/// What the readings strip says when pointed at: every reading chosen, shown or behind "+N",
/// with where it stands.
pub fn bar_readings_help(shell: &Shell, stats: &[Stat]) -> String {
    let snapshot = &shell.pulse.state.snapshot;
    let mut lines: Vec<String> = stats
        .iter()
        .map(|stat| {
            if *stat == Stat::Bluetooth {
                let devices = shell.pulse.bluetooth.reporting();
                if devices.is_empty() {
                    return "Bluetooth batteries: none reporting".to_string();
                }
                return devices
                    .iter()
                    .map(|device| format!("{} {}%", device.name, device.percent().unwrap_or(0)))
                    .collect::<Vec<_>>()
                    .join(" · ");
            }
            let word = match snapshot.level(*stat, &shell.pulse.limits) {
                Level::Alert => " — high",
                Level::Warn => " — worth a look",
                _ => "",
            };
            let detail = match stat {
                Stat::Memory => format!(" (pressure {})", snapshot.memory_pressure.to_lowercase()),
                Stat::Storage => " free".to_string(),
                _ => String::new(),
            };
            format!("{}: {}{detail}{word}", stat.title(), snapshot.value(*stat).unwrap_or_else(|| "no reading".into()))
        })
        .collect();
    lines.push("Click for the Pulse Deck".into());
    lines.join("\n")
}

fn bar_glyph(stat: Stat) -> &'static str {
    match stat {
        Stat::Cpu => "cpu",
        Stat::Memory => "memory",
        Stat::Storage => "drive",
        Stat::Temperature => "thermometer",
        Stat::Gpu => "layers",
        Stat::Bluetooth => "battery",
    }
}

/// The readings strip: the first `shown` as a glyph in the reading's colour and its value, the
/// rest behind "+N" in the colour of the worst of them; a click opens the deck.
pub fn bar_readings(shell: &Shell, stats: &[Stat], shown: usize, cx: &mut Context<Shell>) -> gpui::Stateful<Div> {
    let palette = &shell.palette;
    let snapshot = &shell.pulse.state.snapshot;
    let limits = &shell.pulse.limits;
    let mut strip = bar_capsule(palette, "bar-readings").gap(pt(8.0)).px(pt(8.0));
    let batteries = shell.pulse.bluetooth.reporting();
    let standing = |stat: Stat| if stat == Stat::Bluetooth { shell.pulse.bluetooth.worst_level() } else { snapshot.level(stat, limits) };
    for stat in stats.iter().take(shown) {
        // A chip per device that reports a level; a dash while there is none.
        if *stat == Stat::Bluetooth && !batteries.is_empty() {
            for device in &batteries {
                let level = device.level();
                strip = strip.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(pt(3.0))
                        .child(
                            icon(device_glyph(device.kind))
                                .size(pt(11.0))
                                .text_color(level_colour(palette, level).unwrap_or(palette.secondary())),
                        )
                        .child(
                            div()
                                .text_size(pt(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if level == Level::Alert { palette.red() } else { palette.text() })
                                .child(format!("{}%", device.percent().unwrap_or(0))),
                        ),
                );
            }
            continue;
        }
        let level = standing(*stat);
        strip = strip.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(3.0))
                .child(icon(bar_glyph(*stat)).size(pt(13.0)).text_color(level_colour(palette, level).unwrap_or(palette.secondary())))
                .child(
                    div()
                        .text_size(pt(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if level == Level::Alert { palette.red() } else { palette.text() })
                        .child(snapshot.value(*stat).unwrap_or_else(|| "—".into())),
                ),
        );
    }
    let left = stats.len().saturating_sub(shown);
    if left > 0 {
        let worst = stats.iter().skip(shown).map(|stat| standing(*stat)).max().unwrap_or(Level::Unknown);
        strip = strip.child(
            div()
                .flex_none()
                .text_size(pt(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if worst >= Level::Warn {
                    level_colour(palette, worst).unwrap_or(palette.secondary())
                } else {
                    palette.secondary()
                })
                .child(format!("+{left}")),
        );
    }
    strip
        .tip(palette, bar_readings_help(shell, stats))
        .on_click(cx.listener(|this, _, window, cx| this.run(Act::ShowMainView(baboon_core::window::MainView::PulseDeck), window, cx)))
}

// MARK: Drawing

fn device_glyph(kind: baboon_core::bluetooth::Kind) -> &'static str {
    use baboon_core::bluetooth::Kind;
    match kind {
        Kind::Mouse | Kind::Trackpad => "mouse",
        Kind::Keyboard => "keyboard",
        Kind::Headphones | Kind::Speaker => "headphones",
        Kind::Gamepad => "gamepad",
        Kind::Pencil | Kind::Other => "waves",
    }
}

/// "Juice left": every connected Bluetooth device, with its level as a figure and a bar, the
/// parts of a pair on a line of their own, and a device that reports nothing said to.
fn batteries_card(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    use baboon_core::bluetooth::Access;
    let palette = &shell.palette;
    let monitor = &shell.pulse.bluetooth;
    let mut body = deck_card(palette, "Juice left", "Bluetooth batteries", "battery");
    if monitor.devices.is_empty() {
        body = body.child(div().text_size(pt(13.0)).text_color(palette.secondary()).child(if monitor.has_read {
            "No Bluetooth device is connected."
        } else {
            "Looking for Bluetooth devices…"
        }));
    }
    for device in &monitor.devices {
        let level = device.level();
        let colour = level_colour(palette, level).unwrap_or(palette.secondary());
        let mut detail = div().flex().flex_col().flex_1().min_w_0().gap(pt(5.0)).child(
            div()
                .flex()
                .items_center()
                .gap(pt(6.0))
                .text_size(pt(13.0))
                .child(div().flex_1().min_w_0().truncate().child(device.name.clone()))
                .child(match device.percent() {
                    Some(percent) => div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(pt(5.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if level >= Level::Warn { colour } else { palette.text() })
                        .child(icon("battery").size(pt(13.0)).text_color(colour))
                        .child(format!("{percent}%")),
                    None => div().flex_none().text_size(pt(11.5)).text_color(palette.secondary()).child("No battery reading"),
                }),
        );
        if let Some(percent) = device.percent() {
            detail = detail.child(
                div()
                    .w_full()
                    .h(pt(6.0))
                    .rounded_full()
                    .bg(palette.primary(0.1))
                    .child(div().h_full().rounded_full().bg(colour).w(gpui::relative(percent.clamp(0, 100) as f32 / 100.0))),
            );
        }
        if let Some(parts) = device.parts_line() {
            detail = detail.child(note(palette, parts));
        }
        body = body.child(
            div()
                .id(SharedString::from(format!("battery-{}", device.id)))
                .flex()
                .items_start()
                .gap(pt(10.0))
                .tip(palette, device.help())
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(pt(30.0))
                        .rounded(pt(8.0))
                        .bg(colour.opacity(0.12))
                        .child(icon(device_glyph(device.kind)).size(pt(15.0)).text_color(colour)),
                )
                .child(detail),
        );
    }
    body = body.child(div().flex_1());
    match monitor.access {
        Access::NotAsked => {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(pt(8.0))
                    .child(note(palette, "Keyboards and mice from other makers tell their battery only when asked. Allow Bluetooth and Baboon asks them; macOS will check with you first."))
                    .child(
                        crate::controls::pill_button(palette, "pulse-bluetooth-allow", None, "Allow Bluetooth…", false)
                            .on_click(cx.listener(|this, _, window, cx| this.run(Act::Pulse(PulseAct::AllowBluetooth), window, cx))),
                    ),
            )
        }
        Access::Denied => {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(pt(8.0))
                    .child(note(palette, "Baboon may not use Bluetooth, so only the batteries macOS reports itself (AirPods, Apple's keyboards and mice, controllers) are shown."))
                    .child(crate::controls::pill_button(palette, "pulse-bluetooth-privacy", None, "Open Privacy Settings…", false).on_click(
                        cx.listener(|this, _, window, cx| {
                            this.run(Act::OpenUrl("x-apple.systempreferences:com.apple.preference.security?Privacy_Bluetooth".into()), window, cx)
                        }),
                    )),
            )
        }
        Access::Off => {
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(pt(5.0))
                    .child(icon("warning").size(pt(13.0)).text_color(palette.secondary()))
                    .child(note(palette, "Bluetooth is off.")),
            )
        }
        Access::Allowed | Access::Unavailable => {}
    }
    let failed = monitor.error.is_some();
    body.child(
        div()
            .flex()
            .items_center()
            .gap(pt(6.0))
            .child(
                div().flex_1().min_w_0().text_size(pt(11.5)).text_color(if failed { palette.orange() } else { palette.secondary() }).child(
                    monitor.error.clone().unwrap_or_else(|| {
                        "Read every minute while it is on screen; a device that sends its level shows it as it changes.".into()
                    }),
                ),
            )
            .child(
                crate::controls::icon_button(palette, "pulse-batteries-read", "refresh", 13.0)
                    .tip(palette, "Read the batteries again now")
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::Pulse(PulseAct::ReadBatteries), window, cx))),
            ),
    )
}

fn level_colour(palette: &Palette, level: Level) -> Option<Hsla> {
    match level {
        Level::Unknown => None,
        Level::Ok => Some(palette.green()),
        Level::Warn => Some(palette.orange()),
        Level::Alert => Some(palette.red()),
    }
}

/// Bytes as the Finder says them, in binary units.
pub fn bytes(value: Option<f64>) -> String {
    let Some(value) = value.filter(|value| value.is_finite() && *value >= 0.0) else { return "—".into() };
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    let mut scaled = value;
    let mut unit = 0;
    while scaled >= 1024.0 && unit < UNITS.len() - 1 {
        scaled /= 1024.0;
        unit += 1;
    }
    match unit {
        0 => format!("{scaled:.0} {}", UNITS[0]),
        1 | 2 => format!("{scaled:.0} {}", UNITS[unit]),
        _ => format!("{scaled:.2} {}", UNITS[unit]).replace(".00 ", " "),
    }
}

/// Room on a disk, counted in thousands as the system's own file browser and Settings count it.
fn disk(value: Option<f64>) -> String {
    value.filter(|value| value.is_finite() && *value >= 0.0).map_or("—".into(), |value| baboon_core::headroom::bytes(value as u64))
}

fn rate(value: Option<f64>) -> String {
    match value {
        None => "—".into(),
        Some(value) => format!("{}/s", bytes(Some(value))),
    }
}

/// How far up its box a share of the whole is drawn. The scale is the whole, always: a Mac
/// doing nothing draws a line along the floor, not a range of hills.
fn spark_height(percent: f64) -> f32 {
    (percent / 100.0).clamp(0.0, 1.0) as f32
}

fn sparkline(values: Vec<Option<f64>>, tint: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<gpui::Pixels>, _, window, _| {
            let known: Vec<(usize, f64)> =
                values.iter().enumerate().filter_map(|(index, value)| value.map(|value| (index, value))).collect();
            if known.len() < 2 {
                return;
            }
            let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let step = width / (values.len().max(2) - 1) as f32;
            let mut path = PathBuilder::stroke(px(1.7));
            for (order, (index, value)) in known.iter().enumerate() {
                let at = point(
                    bounds.origin.x + px(step * *index as f32),
                    bounds.origin.y + px(height - 1.0 - (height - 2.0) * spark_height(*value)),
                );
                if order == 0 {
                    path.move_to(at);
                } else {
                    path.line_to(at);
                }
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, tint);
            }
        },
    )
    .w_full()
    .h(pt(24.0))
}

/// The narrowest a summary card goes.
const METRIC_LEAST: f32 = 160.0;

#[allow(clippy::too_many_arguments)]
fn metric(
    palette: &Palette,
    title: &'static str,
    glyph: &'static str,
    number: Option<f64>,
    unit: &'static str,
    detail: String,
    tint: Hsla,
    points: Vec<Option<f64>>,
    level: Level,
) -> Div {
    let standing = level_colour(palette, level);
    let ink = if matches!(level, Level::Warn | Level::Alert) { standing.unwrap_or(palette.text()) } else { palette.text() };
    card(palette, 14.0)
        .flex()
        .flex_col()
        .flex_1()
        .min_w(pt(METRIC_LEAST))
        .gap(pt(10.0))
        .px(pt(14.0))
        .py(pt(12.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(6.0))
                .text_size(pt(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.tertiary())
                .child(icon(glyph).size(pt(13.0)).text_color(palette.tertiary()))
                .child(title)
                .child(div().flex_1())
                .children(standing.map(|colour| div().size(pt(7.0)).rounded_full().bg(colour))),
        )
        .child(
            div()
                .flex()
                .items_end()
                .gap(pt(3.0))
                .child(div().tile().text_color(ink).child(number.map_or("—".to_string(), |number| format!("{number:.0}"))))
                .child(div().pb(pt(5.0)).text_size(pt(12.0)).font_weight(FontWeight::SEMIBOLD).text_color(palette.tertiary()).child(unit)),
        )
        .child(if points.iter().flatten().count() > 1 {
            sparkline(points, tint).into_any_element()
        } else {
            div()
                .w_full()
                .h(pt(24.0))
                .flex()
                .items_center()
                .child(div().w_full().h(pt(3.0)).rounded_full().bg(tint.opacity(0.18)))
                .into_any_element()
        })
        .child(div().h(pt(32.0)).text_size(pt(11.5)).line_height(pt(16.0)).text_color(palette.secondary()).child(detail))
}

fn deck_card(palette: &Palette, title: &'static str, subtitle: &'static str, glyph: &'static str) -> Div {
    card(palette, 16.0).flex().flex_col().flex_1().min_w(pt(340.0)).min_h(pt(330.0)).gap(pt(18.0)).p(pt(16.0)).child(
        div()
            .flex()
            .items_center()
            .gap(pt(12.0))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(pt(36.0))
                    .rounded(pt(11.0))
                    .bg(palette.accent.opacity(0.09))
                    .child(icon(glyph).size(pt(18.0)).text_color(palette.accent)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(div().truncate().card_title().child(baboon_core::say::said(title)))
                    .child(div().truncate().note().text_color(palette.secondary()).child(baboon_core::say::said(subtitle))),
            ),
    )
}

/// A figure under its name: what the wide cards say first.
fn figure(palette: &Palette, title: impl Into<SharedString>, value: Div) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(pt(4.0))
        .child(div().truncate().note().text_color(palette.secondary()).child(title.into()))
        .child(value)
}

fn line(palette: &Palette, title: &'static str, value: String, level: Level) -> Div {
    let standing = level_colour(palette, level);
    let ink = if matches!(level, Level::Warn | Level::Alert) { standing.unwrap_or(palette.text()) } else { palette.text() };
    div()
        .flex()
        .items_center()
        .gap(pt(6.0))
        .text_size(pt(13.0))
        .child(div().text_color(palette.secondary()).child(title))
        .child(div().flex_1())
        .children(standing.map(|colour| div().size(pt(7.0)).rounded_full().bg(colour)))
        .child(div().text_color(ink).child(value))
}

fn note(palette: &Palette, text: impl Into<SharedString>) -> Div {
    div().text_size(pt(11.5)).text_color(palette.secondary()).child(baboon_core::say::said(&text.into()))
}

/// What the four readings at the head of the deck mean, in plain words.
pub const READINGS_GUIDE: [(&str, &str); 4] = [
    (
        "Processor · CPU",
        "The share of your Mac’s processing capacity in use across all cores. Higher is normal during builds and other demanding work; lower leaves more room for new work.",
    ),
    (
        "Memory · RAM",
        "How much physical memory your apps and macOS are using. A high percentage alone isn’t a problem. Memory comfort below reflects whether macOS is managing comfortably or working harder to make room.",
    ),
    (
        "Graphics · GPU",
        "The share of graphics capacity in use, for work such as drawing your screen, video and graphics calculations. If there are several graphics devices, this shows the busiest one.",
    ),
    (
        "Processor temperature",
        "A temperature sensor near the processor, in degrees Celsius. It is not necessarily the hottest sensor. The short cooling message comes from macOS’s overall heat assessment, so a warm reading can still mean cooling is keeping up.",
    ),
];

/// The deck's ⓘ: a quick read on the Mac.
pub fn readings_guide(palette: &Palette) -> Div {
    let mut body =
        div().flex().flex_col().gap(pt(16.0)).child(div().card_title().child(baboon_core::say::said("A quick read on your Mac")));
    // The first two are what every machine has.
    let told = if baboon_core::platform::READS_SENSORS { READINGS_GUIDE.len() } else { 2 };
    for (title, text) in READINGS_GUIDE.into_iter().take(told) {
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap(pt(5.0))
                .child(div().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).child(title))
                .child(note(palette, text)),
        );
    }
    body.child(note(
        palette,
        "The small lines show recent processor and memory use. A dash means Baboon is waiting for a reading or this Mac does not provide it.",
    ))
}

/// What a sensor group is, as the details head it.
fn thermal_group_title(group: Group) -> &'static str {
    match group {
        Group::Cpu => "Processor · performance cores handle demanding work; efficiency cores handle lighter work",
        Group::Gpu if cfg!(target_os = "macos") => "Graphics · integrated into the chip on Apple Silicon",
        Group::Gpu => "Graphics",
        Group::Battery => "Battery",
        Group::System if cfg!(target_os = "macos") => "Around your Mac",
        Group::System => "Around the computer",
    }
}

/// What the thermal details say when there are no sensors to list: paused while the page is
/// not in front, reading until the first answer, else that this Mac does not share them.
pub fn thermal_waiting(showing: bool, read: bool) -> &'static str {
    if !showing {
        "Readings are paused. Bring this window to the front to load temperatures."
    } else if !read {
        "Reading the available sensors…"
    } else {
        if cfg!(target_os = "macos") {
            "This Mac does not expose detailed temperature sensors to apps without extra privileges."
        } else {
            "This computer’s kernel lists no temperature sensors."
        }
    }
}

/// The note under the details: what the averages are, and which sensor the overview's figure is.
pub fn thermal_note(overview: Option<&str>) -> String {
    format!(
        "Averages use the available core sensors, not every sensor in the Mac. Core numbers follow the sensor labels; they are not app or process IDs. {}Details refresh every five seconds while expanded.",
        overview.map(|sensor| format!("The overview uses {}. ", sensor.to_lowercase())).unwrap_or_default()
    )
}

fn thermals(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.pulse;
    let snapshot = &view.state.snapshot;
    // The label, the space and the chevron are one target, as every accordion here.
    let mut panel = card(palette, 16.0).flex().flex_col().w_full().child(
        div()
            .id("pulse-thermals")
            .flex()
            .items_center()
            .gap(pt(10.0))
            .w_full()
            .p(pt(16.0))
            .cursor_pointer()
            .child(icon("thermometer").size(pt(16.0)).text_color(palette.orange()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(pt(3.0))
                    .child(div().card_title().child("Temperatures"))
                    .child(note(palette, "CPU cores, graphics & battery")),
            )
            .child(div().flex_1())
            .child(note(
                palette,
                match snapshot.thermal_state.as_str() {
                    "Unknown" => snapshot.cooling_description().to_string(),
                    state => format!("{state} thermals · {}", snapshot.cooling_description()),
                },
            ))
            .child(icon(if view.thermals_open { "chevron-down" } else { "chevron-right" }).size(pt(11.0)).text_color(palette.secondary()))
            .on_click(cx.listener(|this, _, window, cx| this.run(Act::Pulse(PulseAct::ToggleThermals), window, cx))),
    );
    if !view.thermals_open {
        return panel;
    }
    panel = panel.child(div().mx(pt(16.0)).h(px(1.0)).bg(palette.primary(0.08)));
    let mut body = div().flex().flex_col().gap(pt(20.0)).p(pt(16.0));
    let Some(readings) = snapshot.thermals.as_ref().filter(|readings| !readings.sensors.is_empty()) else {
        return panel.child(body.child(note(palette, thermal_waiting(view.showing, snapshot.thermals.is_some())).py(pt(8.0))));
    };
    // The three figures first: the averages, and the hottest sensor behind each.
    let tile = |label: &'static str, value: Option<f64>, peak: Option<&baboon_core::pulse::thermal::Sensor>| {
        let under = match peak {
            Some(peak) => format!("Hottest: {:.1}°C · {}", peak.celsius, peak.name),
            None if value.is_none() => "Not available".to_string(),
            None => "Across battery sensors".to_string(),
        };
        card(palette, 14.0)
            .flex()
            .flex_col()
            .flex_1()
            .min_w(pt(180.0))
            .gap(pt(7.0))
            .px(pt(14.0))
            .py(pt(12.0))
            .child(div().text_size(pt(11.0)).font_weight(FontWeight::SEMIBOLD).text_color(palette.secondary()).child(label.to_uppercase()))
            .child(div().record().child(value.map(|v| format!("{v:.1}°C")).unwrap_or("—".into())))
            .child(note(palette, under))
    };
    body = body.child(
        div()
            .flex()
            .flex_wrap()
            .gap(pt(14.0))
            .child(tile("Average CPU", readings.average(Group::Cpu), readings.hottest(Group::Cpu)))
            .child(tile("Average GPU", readings.average(Group::Gpu), readings.hottest(Group::Gpu)))
            .child(tile("Battery", readings.average(Group::Battery), None)),
    );
    for group in [Group::Cpu, Group::Gpu, Group::Battery, Group::System] {
        let sensors: Vec<_> = readings.sensors.iter().filter(|sensor| sensor.group == group).collect();
        if sensors.is_empty() {
            continue;
        }
        let mut grid = div().flex().flex_wrap().gap(pt(10.0));
        for sensor in sensors {
            let hot = sensor.celsius >= 90.0;
            grid = grid.child(
                div()
                    .flex()
                    .items_center()
                    .gap(pt(12.0))
                    .flex_1()
                    .min_w(pt(230.0))
                    .p(pt(12.0))
                    .rounded(pt(10.0))
                    .bg(palette.primary(0.035))
                    .child(
                        div().flex_1().min_w_0().truncate().text_size(pt(11.5)).text_color(palette.secondary()).child(sensor.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(pt(12.5))
                            .text_color(if hot { palette.red() } else { palette.text() })
                            .child(format!("{:.1}°C", sensor.celsius)),
                    ),
            );
        }
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap(pt(10.0))
                .child(div().text_size(pt(12.5)).font_weight(FontWeight::SEMIBOLD).child(thermal_group_title(group)))
                .child(grid),
        );
    }
    body = body.child(note(palette, thermal_note(snapshot.temperature_sensor.as_deref())));
    panel.child(body)
}

/// How the Mac stands, and until when: the Keep Awake card's two lines beside the cup.
fn awake_words(awake: &Awake) -> (&'static str, String) {
    if !awake.requested {
        return ("Taking it easy", "Normal sleep settings".into());
    }
    if !awake.is_active {
        return ("Waiting", "A limit holds it off for now".into());
    }
    let until = awake
        .expires_at
        .map_or("Until you turn it off".to_string(), |deadline| format!("Until {}", baboon_core::usage::format::time(deadline)));
    ("Wide awake", until)
}

fn fans_card(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    crate::pulse_fans::body(shell, deck_card(&shell.palette, "Fans", "Cooling speed & control", "fan"), cx)
}

fn awake_card(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.pulse;
    let awake = &view.awake;
    let now = view.now();
    let (standing, until) = awake_words(awake);
    let mut body = deck_card(palette, "Stay a little longer", "Your Mac, on your schedule", "sun").child(
        div()
            .flex()
            .items_center()
            .gap(pt(18.0))
            .child(crate::awake_controls::cup(shell.motion.cup_fill(awake.is_active) as f32, 56.0, palette.accent))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap(pt(4.0))
                    .child(div().record().child(standing))
                    .child(div().note().text_color(palette.secondary()).child(until)),
            ),
    );
    // The choice is between two cups rather than a button whose name changes under the pointer.
    let mut switch = segmented_well(palette).w_full();
    for (on, id, title, glyph) in [(false, "pulse-awake-off", "Let it sleep", "cup"), (true, "pulse-awake-on", "Keep awake", "cup-full")] {
        let one = Segment { id: id.into(), title: title.into(), icon: Some(glyph), selected: awake.requested == on };
        let changes = !one.selected;
        switch = switch.child(segment(palette, &one, false, 28.0).flex_1().justify_center().when(changes, |this| {
            this.on_click(cx.listener(|this, _, window, cx| this.run(Act::Pulse(PulseAct::ToggleAwake), window, cx)))
        }));
    }
    body = body.child(switch);
    body = match &awake.session {
        None => body.child(note(palette, "Nothing is being held awake. Your Mac sleeps on its usual schedule.")),
        Some(session) => {
            let mut lines = div().flex().flex_col().gap(pt(4.0)).child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(pt(6.0))
                    .child(note(palette, "Awake for"))
                    .child(div().record().child(baboon_core::pulse::duration(session.elapsed(now))))
                    .child(div().flex_1())
                    .children(session.load().map(|load| note(palette, format!("{:.0}% of its cores, on average", load * 100.0)))),
            );
            if let Some(rest) = baboon_core::pulse::rest_minutes(session.elapsed(now), session.load()) {
                lines = lines.child(note(palette, format!("A rest of about {rest} minutes would do it good")));
            }
            body.child(lines)
        }
    };
    let mut durations = segmented_well(palette);
    for (id, minutes, title) in [
        ("pulse-awake-0", 0, "Until I stop it"),
        ("pulse-awake-60", 60, "1 hour"),
        ("pulse-awake-240", 240, "4 hours"),
        ("pulse-awake-480", 480, "8 hours"),
    ] {
        let one = Segment { id: id.into(), title: title.into(), icon: None, selected: view.awake_settings.duration_minutes == minutes };
        durations = durations.child(
            segment(palette, &one, false, 22.0)
                .px(pt(8.0))
                .text_size(pt(11.5))
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Pulse(PulseAct::AwakeFor(minutes)), window, cx))),
        );
    }
    let display = view.awake_settings.keep_display_awake;
    body.child(div().flex().flex_col().gap(pt(6.0)).child(note(palette, "Each time, for")).child(div().flex().child(durations)))
        .child(
            div()
                .id("pulse-awake-display")
                .flex()
                .items_center()
                .gap(pt(8.0))
                .text_size(pt(13.0))
                .cursor_pointer()
                .child(div().flex_1().child("Keep the display awake too"))
                .child(crate::settings::switch(palette, display))
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Pulse(PulseAct::AwakeDisplay(!display)), window, cx))),
        )
        .children(awake.message.clone().map(|message| note(palette, message)))
}

fn network_card(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.pulse;
    let snapshot = &view.state.snapshot;
    let speed = &view.speed;
    let mut body = deck_card(palette, "Network", "What is moving, and how fast it could", "globe")
        .child(
            div()
                .flex()
                .gap(pt(12.0))
                .child(figure(palette, "↓ Receiving", div().truncate().record().child(rate(snapshot.download_bytes))))
                .child(figure(palette, "↑ Sending", div().truncate().record().child(rate(snapshot.upload_bytes))).items_end()),
        )
        .child(crate::controls::divider(palette));
    // While a test runs the dial stands where its last result would.
    if let Some(result) = speed.result.as_ref().filter(|_| !speed.running) {
        let measured = |value: f64| {
            div()
                .flex()
                .items_baseline()
                .gap(pt(5.0))
                .child(div().tile().child(format!("{value:.1}")))
                .child(div().note().text_color(palette.tertiary()).child("Mbps"))
        };
        body = body.child(
            div()
                .flex()
                .gap(pt(12.0))
                .child(figure(palette, "Download", measured(result.download_mbps)))
                .child(figure(palette, "Upload", measured(result.upload_mbps)).items_end()),
        );
        let mut extra = Vec::new();
        if let Some(latency) = result.idle_latency_ms {
            extra.push(format!("Idle {latency:.0} ms"));
        }
        if let Some(rpm) = result.responsiveness {
            extra.push(format!("{rpm:.0} round trips/min"));
        }
        if !extra.is_empty() {
            body = body.child(
                div()
                    .id("pulse-speed-quality")
                    .child(note(palette, extra.join(" · ")))
                    .tip(palette, "How quickly the connection answers while busy. More round trips a minute is better."),
            );
        }
    }
    if speed.running {
        // Real traffic drives the dial, from the first reading taken after the test began.
        let began = speed.started_at.is_some_and(|at| snapshot.uptime >= at);
        body = body.child(speed_meter(
            palette,
            began.then_some(snapshot.download_bytes).flatten(),
            began.then_some(snapshot.upload_bytes).flatten(),
        ));
    }
    let button = if speed.running {
        div().flex().items_center().gap(pt(8.0)).child(note(palette, "Measuring your connection…")).child(div().flex_1()).child(
            pill_button(palette, "pulse-speed-cancel", None, "Cancel test", false)
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::Pulse(PulseAct::CancelSpeedTest), window, cx))),
        )
    } else {
        div()
            .flex()
            .items_center()
            .gap(pt(8.0))
            .child(
                pill_button(palette, "pulse-speed", Some("play"), if speed.result.is_some() { "Test again" } else { "Test speed" }, false)
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::Pulse(PulseAct::SpeedTest), window, cx))),
            )
            .children(speed.cancelled.then(|| note(palette, "Cancelled")))
    };
    body.children(speed.error.clone().map(|error| div().text_size(pt(11.5)).text_color(palette.red()).child(error))).child(button).child(
        note(
            palette,
            if cfg!(target_os = "macos") {
                "Uses Apple’s network-quality servers. A test can transfer substantial data and temporarily use your full connection."
            } else {
                "Uses Cloudflare’s speed-test servers. A test can transfer substantial data and temporarily use your full connection."
            },
        ),
    )
}

/// Megabits a second from bytes a second.
pub fn megabits(bytes: Option<f64>) -> f64 {
    (bytes.unwrap_or(0.0) * 8.0 / 1_000_000.0).max(0.0)
}

/// The top of the dial: the next power of ten above what is moving, from 10 Mbps up.
pub fn dial_ceiling(down: f64, up: f64) -> f64 {
    match down.max(up) {
        most if most < 10.0 => 10.0,
        most if most < 100.0 => 100.0,
        most if most < 1_000.0 => 1_000.0,
        _ => 10_000.0,
    }
}

/// The half dial shown while a speed test runs: what this Mac is receiving against the dial's
/// top, and what it is sending under it. Actual traffic, never invented progress.
fn speed_meter(palette: &Palette, download: Option<f64>, upload: Option<f64>) -> Div {
    let (down, up) = (megabits(download), megabits(upload));
    let ceiling = dial_ceiling(down, up);
    let progress = (down / ceiling).min(1.0) as f32;
    let (track, tint) = (palette.primary(0.08), palette.accent);
    let dial = canvas(
        |_, _, _| (),
        move |bounds: Bounds<gpui::Pixels>, _, window: &mut Window, _| {
            let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let stroke = 7.0_f32;
            let radius = (width / 2.0).min(height) - stroke;
            let (mid, base) = (f32::from(bounds.origin.x) + width / 2.0, f32::from(bounds.origin.y) + height - stroke / 2.0);
            let arc = |to: f32, colour: gpui::Background, window: &mut Window| {
                let steps = ((48.0 * to).ceil() as usize).max(1);
                let mut path = PathBuilder::stroke(px(stroke));
                for step in 0..=steps {
                    let angle = std::f32::consts::PI * (1.0 - to * step as f32 / steps as f32);
                    let at = point(px(mid + radius * angle.cos()), px(base - radius * angle.sin()));
                    if step == 0 {
                        path.move_to(at);
                    } else {
                        path.line_to(at);
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, colour);
                }
            };
            arc(1.0, track.into(), window);
            if progress > 0.002 {
                let (from, to) = (linear_color_stop(tint.opacity(0.4), 0.0), linear_color_stop(tint, 1.0));
                arc(progress, linear_gradient(90.0, from, to), window);
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full();
    let reading = if download.is_some() { format!("{down:.1}") } else { "—".to_string() };
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(pt(5.0))
        .w_full()
        .child(
            div().relative().flex().flex_col().items_center().justify_end().w(pt(210.0)).h(pt(109.0)).child(dial).child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .pb(pt(3.0))
                    .child(div().hero().line_height(pt(38.0)).text_color(tint).child(reading))
                    .child(div().text_size(pt(10.5)).text_color(palette.secondary()).child("Mbps receiving")),
            ),
        )
        .child(
            div()
                .flex()
                .w(pt(220.0))
                .text_size(pt(10.5))
                .text_color(palette.tertiary())
                .child("0")
                .child(div().flex_1())
                .child(format!("{ceiling:.0} Mbps")),
        )
        .child(div().text_size(pt(12.0)).child(format!("↑ {up:.1} Mbps sending")))
        .child(note(palette, "Live connection traffic: everything on this Mac, other apps included"))
}

fn vitals_card(shell: &Shell) -> Div {
    let palette = &shell.palette;
    let view = &shell.pulse;
    let snapshot = &view.state.snapshot;
    let storage = snapshot.level(Stat::Storage, &view.limits);
    let memory = snapshot.level(Stat::Memory, &view.limits);
    let power = match snapshot.power.battery_percent {
        Some(percent) => format!("{percent}% · {}", snapshot.power.label()),
        None => snapshot.power.label().to_string(),
    };
    let sensors = baboon_core::platform::READS_SENSORS;
    let mut body =
        deck_card(palette, "Room to breathe", if sensors { "Power, storage & uptime" } else { "Storage, memory & uptime" }, "drive")
            .children(sensors.then(|| line(palette, "Power", power, Level::Unknown)))
            .child(line(palette, "Free right now", disk(snapshot.disk_free), storage));
    if let (Some(total), Some(free)) = (snapshot.disk_total.filter(|total| *total > 0.0), snapshot.disk_free.or(snapshot.disk_available)) {
        let used = ((total - free) / total).clamp(0.0, 1.0) as f32;
        body = body
            .child(
                div().w_full().h(pt(6.0)).rounded_full().bg(palette.primary(0.1)).child(
                    div().h_full().rounded_full().bg(level_colour(palette, storage).unwrap_or(palette.accent)).w(gpui::relative(used)),
                ),
            )
            .child(note(
                palette,
                // Only a Mac keeps files it can drop when room is wanted.
                if cfg!(target_os = "macos") {
                    format!("{} total · {} once macOS reclaims what it can", disk(Some(total)), disk(snapshot.disk_available))
                } else {
                    format!("{} total", disk(Some(total)))
                },
            ));
    }
    let uptime = snapshot.uptime as i64;
    body.child(line(palette, "Swap in use", bytes(snapshot.swap_used), Level::Unknown))
        .child(line(palette, "Memory comfort", snapshot.memory_comfort().to_string(), memory))
        .child(line(palette, "Uptime", format!("{}d {}h {}m", uptime / 86_400, uptime / 3_600 % 24, uptime / 60 % 60), Level::Unknown))
}

/// The Pulse Deck at the menu bar panel's width: the three loads, the thermals and the power,
/// and the way to the deck itself.
pub(crate) fn menu_bar_section(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    use crate::menubar::{click, MenuBarAct};
    let palette = &shell.palette;
    let snapshot = &shell.pulse.state.snapshot;
    let figure = |stat: Stat| {
        let tint = level_colour(palette, snapshot.level(stat, &shell.pulse.limits)).unwrap_or(palette.text());
        div().flex().flex_col().gap(pt(5.0)).child(div().text_size(pt(11.5)).text_color(palette.secondary()).child(stat.title())).child(
            div()
                .text_size(pt(20.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tint)
                .child(snapshot.value(stat).unwrap_or_else(|| "—".into())),
        )
    };
    let thermals = if snapshot.thermal_state.is_empty() { "Unknown".to_string() } else { snapshot.thermal_state.clone() };
    div()
        .flex()
        .flex_col()
        .gap(pt(14.0))
        .p(pt(18.0))
        .child(div().text_size(pt(15.0)).font_weight(FontWeight::SEMIBOLD).child("Pulse Deck"))
        .child(div().flex().justify_between().child(figure(Stat::Cpu)).child(figure(Stat::Memory)).child(figure(Stat::Gpu)))
        .child(div().text_size(pt(11.5)).text_color(palette.secondary()).child(format!("{thermals} thermals · {}", snapshot.power.label())))
        .child(
            div()
                .id("bar-pulse-open")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .h(pt(28.0))
                .rounded(pt(7.0))
                .bg(palette.primary(0.07))
                .text_size(pt(12.5))
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .hover(|style| style.bg(palette.primary(0.12)))
                .child("Open Pulse Deck")
                .on_click(click(Act::MenuBar(MenuBarAct::ShowInWindow(baboon_core::window::MainView::PulseDeck)), cx)),
        )
        .into_any_element()
}

pub fn page(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.pulse;
    let snapshot = &view.state.snapshot;
    let live = view.state.monitoring;
    let history = &view.state.history;
    // Every reading keeps its width as it changes.
    let mut body = div().flex().flex_col().gap(pt(18.0)).w_full().px(pt(20.0)).py(pt(16.0)).tabular();
    if view.settings.show_clock {
        body = body.child(crate::pulse_clock::clock_card(shell, cx));
    }
    body = body.child(
        div()
            // What the Mac is, then how the readings stand: the second half goes under the first
            // when they do not fit side by side.
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_x(pt(16.0))
            .gap_y(pt(8.0))
            .child(div().flex().items_center().gap(pt(6.0)).child(div().card_title().child(snapshot.chip.clone())).child(
                crate::controls::icon_button(palette, "pulse-guide", "info", 13.0).tip(palette, "What these readings mean").on_click(
                    cx.listener(|this, _, window, cx| {
                        let position = window.mouse_position();
                        this.run(
                            Act::Popover(Some(crate::indicators::Popover { position, about: crate::indicators::About::Readings })),
                            window,
                            cx,
                        )
                    }),
                ),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(pt(10.0))
                    .child(note(
                        palette,
                        if snapshot.memory_total > 0.0 {
                            // Rounded: Linux counts what the kernel kept for itself out of the total.
                            format!("{} GB memory", (snapshot.memory_total / 1_073_741_824.0).round() as i64)
                        } else {
                            "Reading memory…".to_string()
                        },
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(pt(5.0))
                            .text_size(pt(11.5))
                            .text_color(if live { palette.accent } else { palette.secondary() })
                            .child(div().size(pt(7.0)).rounded_full().bg(if live { palette.accent } else { palette.tertiary() }))
                            .child(if live { format!("Live · {}s", view.interval()) } else { "Paused".to_string() }),
                    )
                    .child(
                        pill_button(palette, "pulse-display", Some("sliders"), "Display", false)
                            .on_click(cx.listener(|this, _, window, cx| this.run(Act::Pulse(PulseAct::DisplayMenu), window, cx))),
                    ),
            ),
    );
    let memory_detail = match snapshot.memory_used {
        Some(used) => format!(
            "{} of {} in use · pressure {}",
            bytes(Some(used)),
            bytes(Some(snapshot.memory_total)),
            snapshot.memory_pressure.to_lowercase()
        ),
        None => "Waiting for a memory reading".to_string(),
    };
    // Four across, or two and two, or one above another; never three with the fourth alone on
    // a row of its own. The cards go in pairs that wrap whole, each pair as wide as two cards.
    let processor = metric(
        palette,
        "PROCESSOR",
        "cpu",
        snapshot.cpu,
        "%",
        "of processing capacity in use".into(),
        palette.accent,
        history.iter().map(|sample| sample.cpu).collect(),
        snapshot.level(Stat::Cpu, &view.limits),
    );
    let memory = metric(
        palette,
        "MEMORY",
        "memory",
        snapshot.memory_percent(),
        "%",
        memory_detail,
        palette.purple(),
        history.iter().map(|sample| sample.memory).collect(),
        snapshot.level(Stat::Memory, &view.limits),
    );
    let graphics = metric(
        palette,
        "GRAPHICS",
        "layers",
        snapshot.gpu,
        "%",
        if snapshot.gpu.is_none() {
            baboon_core::say::said("This Mac doesn’t share this reading")
        } else {
            "of graphics capacity in use".into()
        },
        palette.blue(),
        Vec::new(),
        snapshot.level(Stat::Gpu, &view.limits),
    );
    let temperature = metric(
        palette,
        "TEMPERATURE",
        "thermometer",
        snapshot.temperature,
        "°C",
        if snapshot.temperature.is_none() {
            "No processor temperature available".into()
        } else {
            format!("Processor · {}", snapshot.cooling_description())
        },
        palette.orange(),
        Vec::new(),
        snapshot.level(Stat::Temperature, &view.limits),
    );
    let pair = |slot: &std::rc::Rc<std::cell::RefCell<Vec<gpui::Bounds<gpui::Pixels>>>>, first: Div, second: Div| {
        let slot = slot.clone();
        div()
            .flex()
            .flex_wrap()
            .gap(pt(14.0))
            .flex_grow(1.0)
            .flex_basis(pt(2.0 * METRIC_LEAST + 14.0))
            .min_w(pt(METRIC_LEAST))
            .child(first)
            .child(second)
            .on_children_prepainted(move |bounds, _, _| *slot.borrow_mut() = bounds)
    };
    let sensors = baboon_core::platform::READS_SENSORS;
    body = body.child(
        div()
            .flex()
            .flex_wrap()
            .gap(pt(14.0))
            .w_full()
            .child(pair(&view.summary_cards[0], processor, memory))
            .children(sensors.then(|| pair(&view.summary_cards[1], graphics, temperature))),
    );
    body = body.children(sensors.then(|| thermals(shell, cx)));
    body = body.child(
        div()
            .flex()
            .flex_wrap()
            .gap(pt(16.0))
            .w_full()
            .children(baboon_core::platform::CONTROLS_FANS.then(|| fans_card(shell, cx)))
            .children(baboon_core::platform::KEEPS_AWAKE.then(|| awake_card(shell, cx)))
            .child(network_card(shell, cx))
            .child(vitals_card(shell))
            .children(sensors.then(|| batteries_card(shell, cx))),
    );
    body = body.child(div().flex().items_center().gap(pt(6.0)).child(icon("pulse").size(pt(13.0)).text_color(palette.secondary())).child(
        note(
            palette,
            if baboon_core::platform::CONTROLS_FANS {
                "Readings pause when this page is hidden. Manual fan control ends when Baboon.sh quits or your Mac sleeps."
            } else {
                "Readings pause when this page is hidden."
            },
        ),
    ));
    div().size_full().child(div().id("pulse-scroll").size_full().overflow_y_scroll().child(body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quiet_mac_draws_a_line_along_the_floor() {
        assert!(spark_height(3.0) < 0.05, "three percent is near the bottom, whatever the rest was");
        assert_eq!(spark_height(50.0), 0.5);
        assert_eq!((spark_height(-1.0), spark_height(140.0)), (0.0, 1.0), "a line never leaves its box");
    }

    #[test]
    fn the_cup_says_how_the_mac_stands_and_until_when() {
        let mut awake = Awake::default();
        assert_eq!(awake_words(&awake), ("Taking it easy", "Normal sleep settings".to_string()));
        awake.requested = true;
        assert_eq!(awake_words(&awake).0, "Waiting", "asked for, and held off");
        awake.is_active = true;
        assert_eq!(awake_words(&awake), ("Wide awake", "Until you turn it off".to_string()));
        awake.expires_at = Some(1_795_000_000.0);
        assert!(awake_words(&awake).1.starts_with("Until ") && !awake_words(&awake).1.contains("turn"));
    }
}

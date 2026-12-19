//! The Pulse Deck's clock card: the main clock with its day, the cities pinned beside it,
//! each place's sky, and the sheet that chooses them.
//!
//! Only the faces are kept (`PulseView::faces`), rebuilt when the clock's settings change or a
//! minute has passed — a zone file is read then, never while drawing. Weather follows the
//! faces on the page for as long as the page shows: what is asked is a place's coordinates
//! from the zone database, off the window's thread, a quarter of an hour apart. With no
//! service given (every test but the one that hands in a stand-in) nothing is asked at all.

use crate::controls::{card, pill_button};
use crate::icons::icon;
use crate::input::{InputEvent, TextInput};
use crate::pulse::PulseAct;
use crate::shell::{Act, Shell};
use crate::theme::{hex, pt, Palette};
use crate::tip::Tipped;
use baboon_core::pulse::{ClockFace, Settings};
use baboon_core::weather::{DayPhase, Fetching, Reading, FRESHNESS};
use baboon_core::zones;
use gpui::{div, prelude::*, AnyElement, Context, Div, Entity, FontWeight, Hsla, SharedString, Subscription};
use std::sync::{Arc, Mutex};

/// What answers for a place's sky: Open-Meteo in the app, a stand-in under test.
pub type Sky = Arc<Mutex<Box<dyn Fetching + Send>>>;

/// The most cities the sheet lists at once; a search narrows the rest in.
pub const LISTED: usize = 120;

pub struct ZonePicker {
    pub search: Entity<TextInput>,
    /// Every zone of the database, by city; empty until it has been read.
    pub catalog: Vec<String>,
    pub loaded: bool,
    _subscription: Subscription,
}

impl ZonePicker {
    /// The zones the search's words match, by name or by city.
    pub fn matches(&self, cx: &gpui::App) -> Vec<&String> {
        let query = self.search.read(cx).text().trim().to_lowercase();
        self.catalog
            .iter()
            .filter(|id| query.is_empty() || id.to_lowercase().contains(&query) || zones::city(id).to_lowercase().contains(&query))
            .collect()
    }
}

/// What the faces are made from: when it differs, they are made again.
pub type FacesKey = (Option<String>, Vec<String>, bool, bool);

fn key(settings: &Settings) -> FacesKey {
    (settings.clock_time_zone_id.clone(), settings.world_time_zone_ids.clone(), settings.use_24_hour_clock, settings.show_seconds)
}

impl Shell {
    /// The clock faces the card and the top bar draw, kept current with the settings and,
    /// once a minute, with the Mac's own zone.
    pub fn pulse_faces(&mut self) {
        let now = baboon_core::time::now_seconds();
        let view = &mut self.pulse;
        let wanted = key(&view.settings);
        if view.faces_key.as_ref() == Some(&wanted) && now - view.faces_at < 60.0 {
            return;
        }
        view.faces = ClockFace::faces(&view.settings);
        view.faces_key = Some(wanted);
        view.faces_at = now;
    }

    /// Weather for the faces on the page, while it shows.
    pub fn pulse_weather(&mut self, cx: &mut Context<Self>) {
        let view = &mut self.pulse;
        let Some(service) = view.weather_service.clone() else { return };
        // Until the settings are here the faces are the defaults: nobody's sky is asked for a guess.
        if !view.settings_read {
            return;
        }
        let wanted: Vec<String> = if view.settings.show_clock && view.settings.show_weather {
            view.faces.iter().map(|face| face.id().to_string()).collect()
        } else {
            Vec::new()
        };
        let Some(fahrenheit) = view.fahrenheit else {
            // Which degrees this Mac reads is its own setting, asked once and off this thread.
            if view.showing && !wanted.is_empty() && !view.asking_degrees {
                view.asking_degrees = true;
                cx.spawn(async move |this, cx| {
                    let reads = cx.background_executor().spawn(async { baboon_core::weather::mac_reads_fahrenheit() }).await;
                    let _ = this.update(cx, |shell: &mut Shell, _| shell.pulse.fahrenheit = Some(reads));
                })
                .detach();
            }
            return;
        };
        let now = view.now();
        let started = view.weather.update(&wanted, view.showing, fahrenheit);
        let due = view.weather.is_active() && !view.weather.refreshing && now - view.weather_at >= FRESHNESS;
        if !(started || due) {
            return;
        }
        let Some(plan) = view.weather.plan() else { return };
        view.weather_at = now;
        cx.spawn(async move |this, cx| {
            let asked = plan.clone();
            let results = cx
                .background_executor()
                .spawn(async move {
                    let mut service = service.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    asked.zones.iter().map(|zone| (zone.clone(), service.reading(zone, asked.fahrenheit))).collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                shell.pulse.weather.take(&plan, results);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn pulse_zones(&mut self, open: bool, cx: &mut Context<Self>) {
        if !open {
            self.pulse.zones = None;
            return;
        }
        let (hint, caret, selection) = (self.palette.tertiary(), self.palette.accent, self.palette.accent.opacity(0.3));
        let search = cx.new(|cx| {
            let mut input = TextInput::new("Search a city or region", cx);
            input.colors(hint, caret, selection);
            input
        });
        let subscription = cx.subscribe(&search, |this: &mut Shell, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Cancelled) {
                this.pulse.zones = None;
            }
            cx.notify();
        });
        self.pulse.zones = Some(ZonePicker { search, catalog: Vec::new(), loaded: false, _subscription: subscription });
        // The database's table is a file: read once per sheet, off this thread, and let go with it.
        cx.spawn(async move |this, cx| {
            let catalog = cx.background_executor().spawn(async { zones::catalog() }).await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                if let Some(picker) = &mut shell.pulse.zones {
                    picker.catalog = catalog;
                    picker.loaded = true;
                }
                cx.notify();
            });
        })
        .detach();
    }
}

// MARK: Drawing

fn phase_tint(palette: &Palette, phase: DayPhase) -> Hsla {
    match phase {
        DayPhase::Morning => palette.orange(),
        DayPhase::Afternoon => hex(0xEDB833),
        DayPhase::Evening => hex(0xFF5C8A),
        DayPhase::Night => hex(0x7C7AF0),
    }
}

/// The app's own glyph for one of the weather's symbol names.
pub fn sky_glyph(symbol: &str) -> &'static str {
    match symbol {
        "sunrise.fill" => "sunrise",
        "sunset.fill" => "sunset",
        "sun.max.fill" | "sun.max" | "sun.min" => "sun",
        "moon.stars.fill" | "moon.stars" | "moon" => "moon",
        "cloud.sun" | "cloud.moon" => "cloud-sun",
        "cloud" => "cloud",
        "cloud.fog" => "cloud-fog",
        "cloud.snow" => "cloud-snow",
        "snowflake" => "snowflake",
        "cloud.bolt.rain" | "cloud.bolt.rain.fill" => "cloud-bolt",
        "thermometer.medium" => "thermometer",
        _ => "cloud-rain",
    }
}

fn phase_of(face: &ClockFace, reading: Option<&Reading>, unix: i64) -> DayPhase {
    reading.map_or_else(|| DayPhase::at(unix, &face.zone, None, None), |reading| reading.phase(unix, &face.zone))
}

/// Where a place is in its day and what its sky is doing: one line.
fn sky_line(palette: &Palette, face: &ClockFace, reading: Option<&Reading>, unix: i64, full: bool) -> Div {
    let phase = phase_of(face, reading, unix);
    let tint = phase_tint(palette, phase);
    if !full {
        let mut line = div().flex().items_center().gap(pt(5.0)).text_size(pt(11.5)).child(
            icon(reading.map_or(sky_glyph(phase.symbol()), |reading| sky_glyph(reading.condition().symbol)))
                .size(pt(12.0))
                .text_color(if reading.is_some() { palette.secondary() } else { tint }),
        );
        if let Some(reading) = reading {
            line = line.child(div().font_weight(FontWeight::MEDIUM).child(reading.temperature_label()));
        }
        return line.child(div().text_color(palette.secondary()).child(phase.title()));
    }
    let mut line = div().flex().items_center().gap(pt(12.0)).w_full().text_size(pt(13.0)).child(
        div()
            .flex()
            .items_center()
            .gap(pt(6.0))
            .px(pt(10.0))
            .py(pt(5.0))
            .rounded_full()
            .bg(tint.opacity(0.13))
            .child(icon(sky_glyph(phase.symbol())).size(pt(14.0)).text_color(tint))
            .child(div().font_weight(FontWeight::MEDIUM).child(phase.title())),
    );
    if let Some(reading) = reading {
        let condition = reading.condition();
        line = line.child(
            div()
                .flex()
                .items_center()
                .gap(pt(6.0))
                .child(icon(sky_glyph(condition.symbol)).size(pt(14.0)).text_color(palette.secondary()))
                .child(div().font_weight(FontWeight::MEDIUM).child(reading.temperature_label()))
                .child(div().text_color(palette.secondary()).child(condition.title)),
        );
    }
    line = line.child(div().flex_1());
    if let Some((sunrise, sunset)) = reading.and_then(|reading| reading.sunrise.zip(reading.sunset)) {
        let sun = |glyph: &'static str, moment: i64| {
            div()
                .flex()
                .items_center()
                .gap(pt(4.0))
                .text_size(pt(11.5))
                .text_color(palette.tertiary())
                .child(icon(glyph).size(pt(12.0)).text_color(palette.tertiary()))
                .child(face.hour_minute(moment))
        };
        line = line.child(sun("sunrise", sunrise)).child(sun("sunset", sunset));
    }
    line
}

/// The card: the main clock and its day, its sky, and the pinned cities under a rule.
pub fn clock_card(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.pulse;
    let unix = view.now() as i64;
    let weather = view.settings.show_weather;
    let mut body = card(palette, 16.0).flex().flex_col().gap(pt(18.0)).w_full().p(pt(16.0)).child(
        div()
            .flex()
            .items_center()
            .gap(pt(6.0))
            .child(icon("globe").size(pt(13.0)).text_color(palette.secondary()))
            .child(
                div()
                    .text_size(pt(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.secondary())
                    .child(view.faces.first().map_or("Local time".to_string(), |face| face.title.clone())),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("pulse-zones")
                    .flex()
                    .items_center()
                    .gap(pt(4.0))
                    .text_size(pt(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.accent)
                    .cursor_pointer()
                    .child(icon("plus").size(pt(11.0)).text_color(palette.accent))
                    .child("Time zones")
                    .tip(palette, "Choose the large clock and the cities beside it")
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::Pulse(PulseAct::Zones(true)), window, cx))),
            ),
    );
    let Some(main) = view.faces.first() else { return body };
    let day = main.zone.civil(unix);
    body = body.child(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(pt(30.0))
            .gap_y(pt(12.0))
            .child(
                div()
                    .text_size(pt(52.0))
                    .line_height(pt(56.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.accent)
                    .child(main.time(unix)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(pt(4.0))
                    .child(div().text_size(pt(15.0)).font_weight(FontWeight::SEMIBOLD).child(day.weekday_name()))
                    .child(div().text_size(pt(13.0)).text_color(palette.secondary()).child(day.long_date()))
                    .child(div().text_size(pt(11.5)).text_color(palette.tertiary()).child(main.zone.abbreviation(unix))),
            ),
    );
    if weather {
        body = body.child(sky_line(palette, main, view.weather.readings.get(main.id()), unix, true));
    }
    if view.faces.len() > 1 {
        let mut grid = div().flex().flex_wrap().gap(pt(16.0)).w_full().pt(pt(16.0)).border_t_1().border_color(palette.accent.opacity(0.1));
        for face in view.faces.iter().skip(1) {
            let mut cell = div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(pt(150.0))
                .gap(pt(5.0))
                .child(
                    div()
                        .text_size(pt(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.secondary())
                        .child(face.city.to_uppercase()),
                )
                .child(div().text_size(pt(24.0)).line_height(pt(28.0)).font_weight(FontWeight::SEMIBOLD).child(face.time(unix)))
                .child(div().text_size(pt(11.5)).text_color(palette.secondary()).child(face.zone.civil(unix).short_date()));
            if weather {
                cell = cell.child(sky_line(palette, face, view.weather.readings.get(face.id()), unix, false));
            }
            grid = grid.child(cell);
        }
        body = body.child(grid);
    }
    body
}

/// The sheet that chooses the large clock and pins cities beside it.
pub fn overlay(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let picker = shell.pulse.zones.as_ref()?;
    let palette = &shell.palette;
    let settings = &shell.pulse.settings;
    let press = |act: PulseAct, cx: &mut Context<Shell>| -> crate::sheets::Clicked {
        Box::new(cx.listener(move |this, _, window, cx| this.run(Act::Pulse(act.clone()), window, cx)))
    };
    let follows = settings.clock_time_zone_id.is_none();
    let mut body = div()
        .flex()
        .flex_col()
        .gap(pt(14.0))
        .p(pt(24.0))
        .child(
            div()
                .flex()
                .items_center()
                .child(div().flex_1().text_size(pt(17.0)).font_weight(FontWeight::SEMIBOLD).child("Your time, everywhere"))
                .child(pill_button(palette, "zones-done", None, "Done", true).on_click(press(PulseAct::Zones(false), cx))),
        )
        .child(
            div()
                .text_size(pt(11.5))
                .text_color(palette.secondary())
                .child("Choose your large clock. Pin up to four more cities to keep alongside it."),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(8.0))
                .child(icon("location").size(pt(13.0)).text_color(palette.secondary()))
                .child(div().flex_1().child("Follow my Mac’s time zone"))
                .child(
                    pill_button(palette, "zones-follow", None, if follows { "Main clock" } else { "Use as main" }, false)
                        .when(follows, |this| this.opacity(0.45))
                        .when(!follows, |this| this.on_click(press(PulseAct::MainZone(None), cx))),
                ),
        );
    if !settings.world_time_zone_ids.is_empty() {
        let mut pinned = div().flex().flex_wrap().gap(pt(8.0));
        for (index, id) in settings.world_time_zone_ids.iter().enumerate() {
            let city = zones::city(id);
            pinned = pinned.child(
                div()
                    .id(SharedString::from(format!("zones-pinned-{index}")))
                    .flex()
                    .items_center()
                    .gap(pt(4.0))
                    .h(pt(22.0))
                    .px(pt(9.0))
                    .rounded(pt(6.0))
                    .border_1()
                    .border_color(palette.primary(0.14))
                    .text_size(pt(11.5))
                    .cursor_pointer()
                    .hover(|style| style.bg(palette.primary(0.06)))
                    .child(city.clone())
                    .child(icon("x").size(pt(8.0)).text_color(palette.secondary()))
                    .tip(palette, format!("Remove {city} clock"))
                    .on_click(press(PulseAct::PinZone(id.clone()), cx)),
            );
        }
        body = body.child(pinned);
    }
    body = body.child(
        div()
            .flex()
            .items_center()
            .h(pt(28.0))
            .px(pt(9.0))
            .rounded(pt(6.0))
            .bg(palette.primary(0.05))
            .border_1()
            .border_color(palette.primary(0.13))
            .child(picker.search.clone()),
    );
    let found = picker.matches(cx);
    let full = settings.world_time_zone_ids.len() >= Settings::MAXIMUM_WORLD_CLOCKS;
    let mut list = div().flex().flex_col().px(pt(4.0));
    if !picker.loaded {
        list = list.child(div().p(pt(14.0)).text_color(palette.secondary()).child("Reading the zones…"));
    } else if found.is_empty() {
        list = list.child(div().p(pt(14.0)).text_color(palette.secondary()).child("No matching cities"));
    }
    for (index, id) in found.iter().take(LISTED).enumerate() {
        let main = settings.clock_time_zone_id.as_deref() == Some(id.as_str());
        let pinned = settings.world_time_zone_ids.contains(id);
        let can_pin = pinned || !full;
        list = list.child(
            div()
                .flex()
                .items_center()
                .gap(pt(12.0))
                .py(pt(8.0))
                .border_b_1()
                .border_color(palette.primary(0.07))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(pt(2.0))
                        .child(div().font_weight(FontWeight::MEDIUM).child(zones::city(id)))
                        .child(div().text_size(pt(11.5)).text_color(palette.secondary()).child(zones::region(id))),
                )
                .child(
                    pill_button(
                        palette,
                        SharedString::from(format!("zones-main-{index}")),
                        None,
                        if main { "Main clock" } else { "Use as main" },
                        false,
                    )
                    .h(pt(22.0))
                    .text_size(pt(11.5))
                    .when(main, |this| this.opacity(0.45))
                    .when(!main, |this| this.on_click(press(PulseAct::MainZone(Some((*id).clone())), cx))),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("zones-pin-{index}")))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(pt(26.0))
                        .rounded(pt(6.0))
                        .when(can_pin, |this| this.cursor_pointer().hover(|style| style.bg(palette.primary(0.07))))
                        .when(!can_pin, |this| this.opacity(0.35))
                        .child(icon("pin").size(pt(13.0)).text_color(if pinned { palette.accent } else { palette.secondary() }))
                        .tip(palette, format!("{} {}", if pinned { "Unpin" } else { "Pin" }, zones::city(id)))
                        .when(can_pin, |this| this.on_click(press(PulseAct::PinZone((*id).clone()), cx))),
                ),
        );
    }
    if found.len() > LISTED {
        list = list.child(
            div()
                .py(pt(10.0))
                .text_size(pt(11.5))
                .text_color(palette.secondary())
                .child(format!("{} more — search to narrow them in.", found.len() - LISTED)),
        );
    }
    body = body.child(div().id("zones-scroll").h(pt(300.0)).overflow_y_scroll().child(list));
    Some(
        div()
            .id("zones-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::black().opacity(if palette.dark { 0.45 } else { 0.25 }))
            .child(crate::sheets::card(palette, "zones-sheet", 570.0).child(body))
            .into_any_element(),
    )
}

//! The Pulse Deck's Fans card: each fan's speed, automatic cooling with its two temperatures,
//! and — once the helper is enabled — a fan held at a speed by hand.
//!
//! Nothing here waits on the helper. A click goes to the fans' owner thread
//! (`baboon_core::pulse::fan_worker`), which marks itself busy before the click returns; the
//! card draws from the copy of its state taken with the window's tick. The owner exists only
//! in the app (`main` makes it): under test there is none, or one over a recording stand-in,
//! and no fan is ever written.

use crate::controls::{divider, icon_button, pill_button};
use crate::icons::icon;
use crate::page_type::PageType;
use crate::pulse::PulseAct;
use crate::shell::{Act, Shell};
use crate::theme::{hex, pt, Palette};
use crate::tip::Tipped;
use baboon_core::pulse::fan_worker::{Ask, FansState};
use baboon_core::pulse::fans::Availability;
use baboon_core::pulse::{CoolingSettings, Fan};
use gpui::{div, prelude::*, Context, Div, FontWeight, SharedString};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub enum FanAct {
    Enable,
    OpenApproval,
    /// Reconnect, Check again: the user asking whether the helper is there.
    Check,
    /// A fan's Auto / Manual switch.
    Manual {
        fan: i64,
        on: bool,
    },
    /// The speed the slider stands at, not yet asked for.
    Draft {
        fan: i64,
        rpm: i64,
    },
    Set(i64),
    Maximum(i64),
    AllAuto,
    /// The connected helper's small panel, with Remove in it.
    Panel(bool),
    Remove,
    /// Automatic cooling's temperatures, by a degree either way.
    Start(i64),
    Full(i64),
}

/// What the card keeps of its own.
#[derive(Default)]
pub struct FanCard {
    /// The fans' owner; none until `main` (or a test) hands one in.
    pub worker: Option<baboon_core::pulse::fan_worker::FanWorker>,
    pub state: FansState,
    /// Where each fan's slider stands.
    pub drafts: BTreeMap<i64, i64>,
    /// What was just asked of a fan's switch, shown until the helper answers.
    pub pending: BTreeMap<i64, bool>,
    pub panel: bool,
    /// The cooling settings the owner was last given.
    sent: Option<CoolingSettings>,
    probed: bool,
}

/// The slider's steps: speeds are asked for in fifties.
const STEP: i64 = 50;
/// How many places the slider's track can be clicked at.
const NOTCHES: i64 = 24;

fn clamped(fan: &Fan, rpm: f64) -> i64 {
    match fan.control_range() {
        Some((low, high)) => (rpm.clamp(low.ceil(), high.floor())) as i64,
        None => 0,
    }
}

impl Shell {
    /// Takes what the fans' owner has published, and keeps it told of the cooling settings.
    /// With the window's tick, page showing or not: automatic cooling runs either way.
    pub fn pulse_fans_tick(&mut self, showing: bool, cx: &mut Context<Self>) {
        let read = self.pulse.settings_read;
        let cooling = self.pulse.settings.cooling;
        let card = &mut self.pulse.fan_card;
        let Some(worker) = &card.worker else { return };
        if read && card.sent != Some(cooling) {
            card.sent = Some(cooling);
            worker.ask(Ask::Cooling(cooling));
        }
        // One look at the registration when the page is first shown; never per activation.
        if showing && !card.probed {
            card.probed = true;
            worker.ask(Ask::Refresh { force: false });
        }
        if worker.revision() != card.state.revision {
            card.state = worker.state();
            cx.notify();
        }
        // Whatever the helper decided is the truth from here. Its answer may have come with the
        // click itself, so this does not wait for another change.
        if !card.state.busy && !card.pending.is_empty() {
            card.pending.clear();
            cx.notify();
        }
    }

    pub fn fan_act(&mut self, act: FanAct, cx: &mut Context<Self>) {
        let fans = self.pulse.state.snapshot.fans.clone().unwrap_or_default();
        let find = |id: i64| fans.iter().find(|fan| fan.id == id).cloned();
        match act {
            FanAct::Start(by) | FanAct::Full(by) => {
                let start = matches!(act, FanAct::Start(_));
                self.pulse_settings(cx, move |settings| {
                    if start {
                        settings.cooling.start_celsius += by;
                    } else {
                        // Full speed is never closer than five degrees to the start.
                        settings.cooling.full_celsius = (settings.cooling.full_celsius + by).max(settings.cooling.start_celsius + 5);
                    }
                    settings.cooling.normalize();
                });
            }
            FanAct::Panel(open) => self.pulse.fan_card.panel = open,
            FanAct::Draft { fan, rpm } => {
                if let Some(found) = find(fan) {
                    self.pulse.fan_card.drafts.insert(fan, clamped(&found, rpm as f64));
                }
            }
            other => {
                let card = &mut self.pulse.fan_card;
                let Some(worker) = &card.worker else { return };
                let asked = match other {
                    FanAct::Enable => worker.ask(Ask::Enable),
                    FanAct::OpenApproval => worker.ask(Ask::OpenApproval),
                    FanAct::Check => worker.ask(Ask::Refresh { force: true }),
                    FanAct::AllAuto => worker.ask(Ask::Automatic(None)),
                    FanAct::Remove => {
                        card.panel = false;
                        worker.ask(Ask::Disable)
                    }
                    FanAct::Manual { fan, on } => {
                        let Some(found) = find(fan) else { return };
                        // The switch moves on the click; the helper's answer is the truth after.
                        card.pending.insert(fan, on);
                        if on {
                            let rpm = clamped(&found, found.rpm.or(found.minimum).unwrap_or(0.0));
                            card.drafts.insert(fan, rpm);
                            worker.ask(Ask::Apply(found, rpm))
                        } else {
                            worker.ask(Ask::Automatic(Some(fan)))
                        }
                    }
                    FanAct::Set(fan) => {
                        let Some(found) = find(fan) else { return };
                        let rpm = card.drafts.get(&fan).copied().unwrap_or_else(|| clamped(&found, found.rpm.unwrap_or(0.0)));
                        worker.ask(Ask::Apply(found, rpm))
                    }
                    FanAct::Maximum(fan) => {
                        let Some(found) = find(fan) else { return };
                        let rpm = clamped(&found, f64::INFINITY);
                        card.drafts.insert(fan, rpm);
                        worker.ask(Ask::Apply(found, rpm))
                    }
                    _ => return,
                };
                card.state = asked;
            }
        }
        cx.notify();
    }
}

// MARK: Drawing

fn note(palette: &Palette, text: impl Into<SharedString>) -> Div {
    div().text_size(pt(11.5)).text_color(palette.secondary()).child(baboon_core::say::said(&text.into()))
}

fn press(act: FanAct, cx: &mut Context<Shell>) -> crate::sheets::Clicked {
    Box::new(cx.listener(move |this, _, window, cx| this.run(Act::Pulse(PulseAct::Fans(act.clone())), window, cx)))
}

/// A small button, greyed and deaf when it cannot act.
fn button(
    palette: &Palette,
    id: impl Into<SharedString>,
    title: &'static str,
    enabled: bool,
    act: FanAct,
    cx: &mut Context<Shell>,
) -> gpui::AnyElement {
    let base = pill_button(palette, id, None, title, false).h(pt(22.0)).text_size(pt(11.5));
    if enabled {
        base.on_click(press(act, cx)).into_any_element()
    } else {
        base.opacity(0.45).into_any_element()
    }
}

/// What the helper needs before a speed can be chosen, with the one next step.
fn setup(shell: &Shell, cx: &mut Context<Shell>) -> Option<Div> {
    let palette = &shell.palette;
    let state = &shell.pulse.fan_card.state;
    let idle = !(state.busy || state.probing);
    let (words, buttons): (&str, Vec<gpui::AnyElement>) = match state.availability {
        Availability::Ready => return None,
        Availability::NotEnabled => (
            "Let macOS manage cooling, or enable manual control to choose each fan’s speed.",
            vec![button(palette, "fans-enable", "Enable fan control…", idle, FanAct::Enable, cx)],
        ),
        Availability::NeedsApproval => (
            "One step left: allow Baboon.sh under Allow in the Background in System Settings. Return here when it’s enabled.",
            vec![
                button(palette, "fans-approve", "Open System Settings", idle, FanAct::OpenApproval, cx),
                button(palette, "fans-check", "Check again", idle, FanAct::Check, cx),
            ],
        ),
        Availability::Unavailable => (
            "Fan control is disconnected — updating Baboon leaves its helper registered against the version it replaced. Reconnect installs it again; your fan readings are unaffected.",
            vec![
                button(palette, "fans-reconnect", "Reconnect", idle, FanAct::Check, cx),
                button(palette, "fans-settings", "System Settings", idle, FanAct::OpenApproval, cx),
            ],
        ),
        Availability::UnsupportedBuild => {
            ("This preview shows live readings. Manual fan control is available in the signed Baboon.sh app.", Vec::new())
        }
    };
    Some(div().flex().flex_col().gap(pt(8.0)).child(note(palette, words)).child(div().flex().gap(pt(8.0)).children(buttons)))
}

fn stepper(
    palette: &Palette,
    id: &'static str,
    title: &'static str,
    value: i64,
    enabled: bool,
    act: fn(i64) -> FanAct,
    cx: &mut Context<Shell>,
) -> Div {
    let mut step = |glyph: &'static str, by: i64| {
        let base = icon_button(palette, SharedString::from(format!("{id}-{glyph}")), glyph, 13.0);
        if enabled {
            base.on_click(press(act(by), cx)).into_any_element()
        } else {
            base.opacity(0.4).into_any_element()
        }
    };
    let (down, up) = (step("minus", -1), step("plus", 1));
    div()
        .flex()
        .items_center()
        .gap(pt(6.0))
        .text_size(pt(13.0))
        .when(!enabled, |this| this.text_color(palette.secondary()))
        .child(div().flex_1().child(title))
        .child(div().font_weight(FontWeight::MEDIUM).child(format!("{value} °C")))
        .child(down)
        .child(up)
}

/// Automatic cooling's switch and its two temperatures.
fn cooling_controls(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let cooling = shell.pulse.settings.cooling;
    div()
        .flex()
        .flex_col()
        .gap(pt(8.0))
        .child(
            div()
                .id("pulse-auto-cooling")
                .flex()
                .items_center()
                .gap(pt(8.0))
                .text_size(pt(13.0))
                .cursor_pointer()
                .child(div().flex_1().font_weight(FontWeight::MEDIUM).child("Automatic cooling"))
                .child(crate::settings::switch(palette, cooling.enabled))
                .tip(
                    palette,
                    "While Baboon runs, it reads the hottest processor or graphics sensor every few seconds and turns the fans up when macOS has not",
                )
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Pulse(PulseAct::AutoCooling(!cooling.enabled)), window, cx))),
        )
        .child(stepper(palette, "cooling-start", "Start turning fans up at", cooling.start_celsius, cooling.enabled, FanAct::Start, cx))
        .child(stepper(palette, "cooling-full", "Full speed at", cooling.full_celsius, cooling.enabled, FanAct::Full, cx))
        .child(note(
            palette,
            "From the first temperature the fans run faster than macOS had them, rising evenly to full speed at the second, and full speed at once whenever macOS reports thermal pressure. When the hottest sensor is 6 °C under the start, the fans are macOS’s again. Runs whether or not this page is showing; when Baboon quits, the fans go back to macOS within thirty seconds.",
        ))
}

/// What automatic cooling is doing right now.
fn cooling_status(shell: &Shell, fans: &[Fan]) -> Option<Div> {
    let palette = &shell.palette;
    let cooling = &shell.pulse.fan_card.state.cooling;
    let line = |glyph: &'static str, tint: gpui::Hsla, words: String| {
        div()
            .flex()
            .gap(pt(6.0))
            .text_size(pt(11.5))
            .text_color(tint)
            .child(icon(glyph).size(pt(12.0)).text_color(tint).flex_none())
            .child(words)
    };
    if let Some(blocked) = &cooling.blocked {
        return Some(line("warning", palette.orange(), blocked.clone()));
    }
    if !cooling.running {
        return None;
    }
    let hottest = cooling
        .hottest
        .as_ref()
        .map_or("Reading the sensors…".to_string(), |sensor| format!("{} {} °C", sensor.name, sensor.celsius.round() as i64));
    Some(if cooling.engaged {
        let held: Vec<String> =
            fans.iter().filter_map(|fan| cooling.targets.get(&fan.id).map(|rpm| format!("{} {rpm} RPM", fan.name))).collect();
        let pressure = if cooling.pressure { " at full speed — macOS reports thermal pressure" } else { "" };
        line("wind", hex(0x32ADE6), format!("Hottest: {hottest}. Baboon is cooling{pressure}: {}.", held.join(", ")))
    } else {
        line("thermometer", palette.secondary(), format!("Hottest: {hottest}. macOS is cooling; Baboon steps in at the start temperature."))
    })
}

fn fan_row(shell: &Shell, fan: &Fan, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let card = &shell.pulse.fan_card;
    let state = &card.state;
    let id = fan.id;
    let held = state.manual_targets.get(&id).copied();
    let cooling = state.cooling.running;
    let manual = card.pending.get(&id).copied().unwrap_or(held.is_some() && !cooling);
    let external = fan.manual == Some(true) && held.is_none() && !state.cooling.targets.contains_key(&id);
    let editable = state.availability == Availability::Ready && !external && !state.busy && !cooling;
    let changing = state.busy && (state.changing_fan == Some(id) || state.changing_fan.is_none());
    let share = fan.percentage().unwrap_or(0.0) as f32 / 100.0;
    let mut row = div()
        .flex()
        .flex_col()
        .gap(pt(10.0))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(pt(6.0))
                .child(div().flex_1().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).child(fan.name.clone()))
                .child(div().record().child(fan.rpm.map_or("—".to_string(), |rpm| format!("{}", rpm as i64))))
                .child(div().text_size(pt(10.0)).font_weight(FontWeight::SEMIBOLD).text_color(palette.secondary()).child("RPM")),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(12.0))
                .child(
                    div()
                        .flex_1()
                        .h(pt(6.0))
                        .rounded_full()
                        .bg(palette.primary(0.1))
                        .child(div().h_full().rounded_full().bg(hex(0x32ADE6)).w(gpui::relative(share))),
                )
                .child(note(palette, fan.percentage().map_or("Unavailable".to_string(), |share| format!("{}% of max", share as i64)))),
        );
    match fan.control_range() {
        None => row = row.child(note(palette, "This Mac does not provide a controllable speed range.")),
        Some((low, high)) => {
            let mut switch = crate::controls::segmented_well(palette);
            for (on, title, glyph) in [(false, "Auto", "sparkles"), (true, "Manual", "sliders")] {
                let selected = manual == on && !external;
                switch = switch.child(
                    div()
                        .id(SharedString::from(format!("fan-{id}-{title}")))
                        .flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap(pt(6.0))
                        .h(pt(26.0))
                        .rounded_full()
                        .text_size(pt(13.0))
                        .when(selected, |this| this.bg(palette.accent.opacity(0.22)).font_weight(FontWeight::MEDIUM))
                        .when(!selected, |this| this.text_color(palette.secondary()))
                        .when(!editable, |this| this.opacity(0.55))
                        .child(icon(glyph).size(pt(14.0)).text_color(if selected { palette.accent } else { palette.secondary() }))
                        .child(title)
                        .when(editable && manual != on, |this| this.cursor_pointer().on_click(press(FanAct::Manual { fan: id, on }, cx))),
                );
            }
            row = row.child(switch);
            if manual && !cooling {
                let target = card.drafts.get(&id).copied().or(held).unwrap_or_else(|| clamped(fan, fan.rpm.unwrap_or(low)));
                let (low, high) = (low.ceil() as i64, high.floor() as i64);
                let span = (high - low).max(1);
                let filled = (target - low) as f32 / span as f32;
                // The track is clicked at a place; the − and + are its fine steps.
                let mut track = div().flex().flex_1().h(pt(16.0)).items_center();
                for notch in 0..=NOTCHES {
                    let rpm = (low + span * notch / NOTCHES) / STEP * STEP;
                    let lit = notch as f32 / NOTCHES as f32 <= filled;
                    track = track.child(
                        div()
                            .id(SharedString::from(format!("fan-{id}-notch-{notch}")))
                            .flex()
                            .flex_1()
                            .h_full()
                            .items_center()
                            .when(editable, |this| this.cursor_pointer().on_click(press(FanAct::Draft { fan: id, rpm: rpm.max(low) }, cx)))
                            .child(div().w_full().h(pt(4.0)).bg(if lit { palette.accent } else { palette.primary(0.12) })),
                    );
                }
                let mut nudge = |glyph: &'static str, by: i64| {
                    let base = icon_button(palette, SharedString::from(format!("fan-{id}-{glyph}")), glyph, 13.0);
                    if editable {
                        base.on_click(press(FanAct::Draft { fan: id, rpm: target + by }, cx)).into_any_element()
                    } else {
                        base.opacity(0.4).into_any_element()
                    }
                };
                let (slower, faster) = (nudge("minus", -STEP), nudge("plus", STEP));
                row = row
                    .child(
                        div()
                            .flex()
                            .text_size(pt(11.5))
                            .child(div().flex_1().text_color(palette.secondary()).child("Target speed"))
                            .child(format!("{target} RPM")),
                    )
                    .child(div().flex().items_center().gap(pt(6.0)).child(slower).child(track).child(faster))
                    .child(
                        div()
                            .flex()
                            .text_size(pt(11.5))
                            .text_color(palette.secondary())
                            .child(div().flex_1().child(format!("{low} RPM")))
                            .child(format!("{high} RPM")),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(pt(8.0))
                            .child(button(
                                palette,
                                SharedString::from(format!("fan-{id}-set")),
                                "Set speed",
                                editable && Some(target) != held,
                                FanAct::Set(id),
                                cx,
                            ))
                            .child(button(
                                palette,
                                SharedString::from(format!("fan-{id}-max")),
                                "Maximum",
                                editable,
                                FanAct::Maximum(id),
                                cx,
                            )),
                    );
            }
        }
    }
    let status = if changing {
        "Confirming fan change…".to_string()
    } else if external {
        "Another app is controlling this fan. Switch it to Auto there to use Baboon.".into()
    } else if cooling {
        match state.cooling.targets.get(&id) {
            Some(rpm) => format!("Automatic cooling holds {rpm} RPM."),
            None => "Automatic cooling is on: macOS runs this fan until Baboon needs it faster. Turn automatic cooling off to set a speed by hand.".into(),
        }
    } else if !manual {
        "Auto · macOS adjusts this fan as your Mac warms up.".into()
    } else {
        match held {
            Some(rpm) => format!("Holding {rpm} RPM. The fan may take a few seconds to reach it."),
            None => "Asking macOS for manual control…".into(),
        }
    };
    row.child(note(palette, status))
}

/// The card's body, under its title.
pub fn body(shell: &Shell, mut body: Div, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let card = &shell.pulse.fan_card;
    let state = &card.state;
    let fans = match &shell.pulse.state.snapshot.fans {
        None => return body.child(note(palette, "Reading the fans…")),
        Some(fans) if fans.is_empty() => return body.child(note(palette, "This Mac has no fans. Cooling is handled passively.")),
        Some(fans) => fans,
    };
    // With no owner (a build with no helper to talk to) the card is the readings and the switch.
    if card.worker.is_some() {
        body = body.children(setup(shell, cx));
    }
    body = body.child(cooling_controls(shell, cx)).children(cooling_status(shell, fans)).child(divider(palette));
    for (index, fan) in fans.iter().enumerate() {
        if index > 0 {
            body = body.child(divider(palette));
        }
        body = body.child(fan_row(shell, fan, cx));
    }
    if let Some(error) = &state.error {
        body = body.child(
            div()
                .flex()
                .gap(pt(6.0))
                .text_size(pt(11.5))
                .text_color(palette.red())
                .child(icon("warning").size(pt(12.0)).text_color(palette.red()).flex_none())
                .child(error.clone()),
        );
    }
    let mut foot = div().flex().items_center().gap(pt(8.0));
    if !state.manual_targets.is_empty() && !state.cooling.running {
        foot = foot.child(button(palette, "fans-all-auto", "All fans to Auto", !state.busy, FanAct::AllAuto, cx));
    }
    foot = foot.child(div().flex_1());
    if state.availability == Availability::Ready {
        foot = foot.child(
            icon_button(palette, "fans-panel", "gear", 13.0)
                .tip(palette, "Fan control settings")
                .on_click(press(FanAct::Panel(!card.panel), cx)),
        );
    }
    body = body.child(foot);
    if card.panel && state.availability == Availability::Ready {
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap(pt(8.0))
                .p(pt(12.0))
                .rounded(pt(10.0))
                .bg(palette.primary(0.05))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(pt(6.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(icon("check").size(pt(13.0)).text_color(palette.green()))
                        .child("Fan control connected"),
                )
                .child(note(
                    palette,
                    "Removing fan control first returns Baboon’s fans to Auto. Temperature and speed readings stay available.",
                ))
                .child(div().flex().child(button(palette, "fans-remove", "Remove fan control", !state.busy, FanAct::Remove, cx))),
        );
    }
    body.child(note(palette, "RPM is turns per minute. The percentage is the current speed compared with that fan’s maximum."))
}

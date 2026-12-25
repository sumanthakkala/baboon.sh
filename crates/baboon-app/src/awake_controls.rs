//! Keep Awake outside its card: the cup in the top bar and in the menu bar's panel — empty
//! when the Mac sleeps as usual, full while it is held awake — and the menu behind its
//! right-click. The session itself is the deck's (`pulse::deck::Awake`); it belongs to the
//! app, not to the Pulse Deck tab, so it starts and is looked at whether or not that tab is on.

use crate::icons::icon;
use crate::menu::MenuItem;
use crate::pulse::PulseAct;
use crate::settings::SettingsAct;
use crate::shell::{Act, Shell};
use crate::theme::pt;
use crate::tip::Tipped;
use baboon_core::settings_catalog::Tab;
use gpui::{div, prelude::*, Context, Div, Hsla, MouseButton, SharedString, Stateful};

/// The lengths the menu offers, in minutes; none is until it is turned off.
pub const DURATIONS: [i64; 7] = [0, 15, 30, 60, 120, 240, 480];

pub fn duration_title(minutes: i64) -> String {
    match minutes {
        0 => "Until I turn it off".to_string(),
        60 => "1 hour".to_string(),
        minutes if minutes >= 60 => format!("{} hours", minutes / 60),
        minutes => format!("{minutes} minutes"),
    }
}

/// What the cup says under the pointer.
pub fn help(shell: &Shell) -> String {
    let awake = &shell.pulse.awake;
    match &awake.message {
        Some(message) => message.clone(),
        None if awake.is_active => "Mac is staying awake. Click to stop\n⌥⌘K".to_string(),
        None if awake.requested => "Keep Awake is waiting: a limit in its options holds it off\n⌥⌘K".to_string(),
        None => "Keep this Mac awake\n⌥⌘K · Right-click for options".to_string(),
    }
}

/// The cup's right-click, and the Duration menu of the card.
pub fn menu(shell: &Shell) -> Vec<MenuItem> {
    let on = shell.pulse.awake.requested;
    let mut items = vec![
        MenuItem::action(if on { "Stop Keeping Awake" } else { "Keep Awake" }, Act::Pulse(PulseAct::ToggleAwake)),
        MenuItem::Separator,
    ];
    items.extend(DURATIONS.iter().map(|minutes| MenuItem::action(duration_title(*minutes), Act::Pulse(PulseAct::AwakeStart(*minutes)))));
    items.push(MenuItem::Separator);
    items.push(MenuItem::action("Awake Options…", Act::Settings(SettingsAct::Open(Some(Tab::KeepAwake)))));
    items
}

/// The cup itself, `fill` of the way up: its solid silhouette rises from its foot.
pub(crate) fn cup(fill: f32, size: f32, tint: Hsla) -> Div {
    div().relative().flex_none().size(pt(size)).child(icon("cup").size(pt(size)).text_color(tint)).when(fill > 0.0, |this| {
        this.child(
            div()
                .absolute()
                .left_0()
                .bottom_0()
                .w(pt(size))
                // The glyph's ink runs from 7 to 22 of its 24: the fill rises over that.
                .h(pt(size * (2.0 + 15.0 * fill) / 24.0))
                .overflow_hidden()
                .child(div().absolute().left_0().bottom_0().child(icon("cup-full").size(pt(size)).text_color(tint))),
        )
    })
}

/// The cup: a click turns it on or off, a right-click opens the menu where it was asked.
pub fn button(shell: &Shell, id: impl Into<SharedString>, size: f32, in_panel: bool, cx: &mut Context<Shell>) -> Stateful<Div> {
    let palette = &shell.palette;
    let awake = &shell.pulse.awake;
    let tint = match (awake.is_active, awake.requested) {
        (true, _) => palette.accent,
        (false, true) => palette.orange(),
        (false, false) => palette.secondary(),
    };
    let cup = cup(shell.motion.cup_fill(awake.is_active) as f32, size, tint);
    div()
        .id(id.into())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(pt(size + 12.0))
        .rounded_full()
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.1)))
        .child(cup)
        .tip(palette, help(shell))
        .on_click(cx.listener(|this, _, window, cx| this.run(Act::Pulse(PulseAct::ToggleAwake), window, cx)))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, window, cx| {
                let items = menu(this);
                if in_panel {
                    this.open_panel_menu(window, items, cx);
                } else {
                    this.open_menu(window.mouse_position(), items, cx);
                }
            }),
        )
}

impl Shell {
    /// Keep Awake's share of a tick, taken whether or not the window is in use or the Pulse
    /// Deck is on: its settings are asked for once (which starts it, when it is set to start
    /// with the app), and a run that reached its end or its limit is looked at.
    pub fn awake_tick(&mut self, cx: &mut Context<Self>) {
        self.pulse_prepare(false, cx);
        let (now, load) = (self.pulse.now(), self.pulse.load());
        let view = &mut self.pulse;
        let Some(driver) = view.awake_driver.as_deref_mut() else { return };
        if view.awake.next_tick(now).is_some_and(|at| at <= now) {
            let before = (view.awake.is_active, view.awake.requested);
            view.awake.tick(driver, now, load);
            if before != (view.awake.is_active, view.awake.requested) {
                cx.notify();
            }
        }
        self.sync_menus(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_speed_dial_reads_megabits_against_the_next_power_of_ten() {
        use crate::pulse::{dial_ceiling, megabits};
        assert_eq!(megabits(None), 0.0);
        assert!((megabits(Some(1_800_000.0)) - 14.4).abs() < 1e-9);
        assert_eq!(dial_ceiling(0.0, 0.0), 10.0);
        assert_eq!(dial_ceiling(14.4, 0.8), 100.0);
        assert_eq!(dial_ceiling(80.0, 240.0), 1_000.0);
        assert_eq!(dial_ceiling(2_500.0, 0.0), 10_000.0);
    }

    #[test]
    fn the_lengths_are_said_the_way_the_menu_says_them() {
        let titles: Vec<String> = DURATIONS.iter().map(|minutes| duration_title(*minutes)).collect();
        assert_eq!(titles, ["Until I turn it off", "15 minutes", "30 minutes", "1 hour", "2 hours", "4 hours", "8 hours"]);
    }
}

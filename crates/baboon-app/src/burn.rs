//! Silicon Burn: what the agents on this Mac have used, read from the logs they keep.
//!
//! The scan runs off the interface's thread and off the engine's worker (a first scan of a
//! long history takes seconds), against the homes the engine's own scanner reads. The page
//! draws from the last scan, kept on disk beside the state, and says how old it is.

use crate::controls::{card, empty_state, icon_button, pill_button, segment, segmented_well, Segment};
use crate::icons::icon;
use crate::page_type::{self, label, PageType};
use crate::shell::{Act, Shell};
use crate::theme::{hex, pt, Palette};
use crate::tip::Tipped;
use crate::workbench::sidebar::provider_mark;
use baboon_core::process::Provider;
use baboon_core::usage::{
    self, format, Burn, BurnSettings, Calendar, DayUsage, HistoryWindow, ModelUsage, Page, ProviderUsage, TokenBillionaire, WindowTotals,
};
use gpui::{canvas, div, point, prelude::*, px, AnyElement, Bounds, Context, Div, FontWeight, Hsla, PathBuilder, SharedString};
use std::sync::{Arc, Mutex};

/// A scan younger than this is shown as it is; an older one is read again when the page opens.
const FRESH_FOR: f64 = 300.0;

#[derive(Clone, Debug, PartialEq)]
pub enum BurnAct {
    Show(Page),
    Window(HistoryWindow),
    Enable {
        provider: Provider,
        enabled: bool,
    },
    /// Whether Claude's plan limits are asked of Anthropic.
    Limits(bool),
    Rescan,
}

/// What the page draws from.
pub struct BurnView {
    /// Every provider switched on, scanned or not yet.
    pub providers: Vec<ProviderUsage>,
    pub settings: BurnSettings,
    pub generated_at: f64,
    pub scanning: bool,
    /// The clock and the calendar the figures are worked out against; a test fixes both.
    pub now: Option<f64>,
    pub calendar: Calendar,
    /// Where Claude's plan limits are asked for, with the sign-in Claude Code keeps: the one
    /// request this page makes off the Mac. `None` (a test, a fixed snapshot) never asks.
    pub limits_api: Option<String>,
    store: Arc<Mutex<Option<Burn>>>,
}

impl Default for BurnView {
    fn default() -> BurnView {
        BurnView {
            providers: Vec::new(),
            settings: BurnSettings::from_json(None),
            generated_at: usage::DISTANT_PAST,
            scanning: false,
            now: None,
            calendar: Calendar::Local,
            limits_api: None,
            store: Arc::new(Mutex::new(None)),
        }
    }
}

impl BurnView {
    pub fn now(&self) -> f64 {
        self.now.unwrap_or_else(baboon_core::time::now_seconds)
    }

    /// Whether the scan on screen is older than a page should show without reading again.
    pub fn is_old(&self) -> bool {
        self.now() - self.generated_at >= FRESH_FOR
    }

    pub fn combined_days(&self) -> Vec<DayUsage> {
        usage::merged(&self.providers.iter().map(|provider| provider.days.as_slice()).collect::<Vec<_>>())
    }

    pub fn provider(&self, id: Provider) -> ProviderUsage {
        self.providers.iter().find(|usage| usage.provider == id).cloned().unwrap_or_else(|| ProviderUsage::new(id))
    }

    fn totals(&self, days: &[DayUsage], last: i64) -> WindowTotals {
        usage::totals(days, last, self.now(), self.calendar)
    }

    fn trend(&self, days: &[DayUsage], metric: impl Fn(&DayUsage) -> f64) -> Option<f64> {
        usage::trend_today(days, 7, metric, self.now(), self.calendar)
    }
}

/// "Scanned 5m ago".
fn freshness(view: &BurnView) -> String {
    if view.scanning {
        return "Reading logs…".into();
    }
    if view.generated_at == usage::DISTANT_PAST {
        return "Not scanned yet".into();
    }
    match crate::graph::ago(view.now() as i64, view.generated_at as i64).as_str() {
        "now" => "Scanned just now".into(),
        ago => format!("Scanned {ago} ago"),
    }
}

impl Shell {
    /// Reads the logs again when the last scan is old, or at once when `force`.
    pub fn refresh_burn(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.burn.scanning || !self.has_engine() {
            return;
        }
        self.burn.scanning = true;
        let store = self.burn.store.clone();
        let limits_api = self.burn.limits_api.clone();
        self.ask_then(
            cx,
            |api| {
                let scanner = &api.scanner;
                (
                    api.engine.data_dir().to_path_buf(),
                    api.engine.burn_settings(),
                    (scanner.home.clone(), scanner.claude_config.clone(), scanner.codex_home.clone(), scanner.crush_global.clone()),
                )
            },
            move |shell, (dir, settings, homes), cx| {
                shell.burn.settings = settings.clone();
                let used = (settings.disabled.clone(), settings.window, settings.claude_limits);
                cx.notify();
                cx.spawn(async move |this, cx| {
                    let scanned = cx
                        .background_executor()
                        .spawn(async move {
                            let mut guard = store.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                            let burn = guard.get_or_insert_with(|| Burn::load(&dir));
                            let (home, claude_config, codex_home, crush_global) = homes;
                            let now = baboon_core::time::now_seconds();
                            let scanner = usage::Scanner {
                                claude_config,
                                codex_home,
                                crush_global,
                                ..usage::Scanner::new(&home, settings.window.days(), now)
                            };
                            let mut changed = burn.refresh(&settings, scanner, force, FRESH_FOR);
                            if !settings.claude_limits {
                                burn.clear_claude_limits();
                            } else if let Some(api) = limits_api.filter(|_| burn.wants_claude_limits(&settings, force, FRESH_FOR, now)) {
                                let token = baboon_core::claude_limits::credentials(&home, now, baboon_core::claude_limits::read_keychain);
                                burn.take_claude_limits(baboon_core::claude_limits::fetch(&api, token.as_ref()), now);
                                changed = true;
                            }
                            if changed {
                                let _ = burn.snapshot.save(&dir);
                            }
                            (burn.providers(&settings), burn.snapshot.generated_at)
                        })
                        .await;
                    let _ = this.update(cx, |shell: &mut Shell, cx| {
                        (shell.burn.providers, shell.burn.generated_at) = scanned;
                        shell.burn.scanning = false;
                        cx.notify();
                        // A setting changed while the logs were read: its own refresh was held
                        // off by the scan under way, so what was just read is for the old
                        // providers or window. Read again for the ones chosen now.
                        shell.ask_then(
                            cx,
                            |api| api.engine.burn_settings(),
                            move |shell, now, cx| {
                                if (now.disabled.clone(), now.window, now.claude_limits) != used {
                                    shell.refresh_burn(true, cx);
                                }
                            },
                        );
                    });
                })
                .detach();
            },
        );
        cx.notify();
    }

    pub fn burn_act(&mut self, act: BurnAct, cx: &mut Context<Self>) {
        match act {
            BurnAct::Show(page) => {
                self.burn.settings.page = page;
                self.ask(move |api| {
                    api.engine.update_burn_settings(|settings| settings.page = page);
                });
            }
            BurnAct::Window(window) => {
                let grew = window.days() > self.burn.settings.window.days();
                self.burn.settings.window = window;
                self.ask(move |api| {
                    api.engine.update_burn_settings(|settings| settings.window = window);
                });
                // A longer window reads files the shorter one skipped.
                if grew {
                    self.refresh_burn(true, cx);
                }
            }
            BurnAct::Enable { provider, enabled } => {
                self.burn.settings.set_enabled(provider, enabled);
                if !enabled {
                    self.burn.providers.retain(|usage| usage.provider != provider);
                    if self.burn.settings.page == Page::Provider(provider) {
                        self.burn.settings.page = Page::Overview;
                    }
                }
                self.ask(move |api| {
                    api.engine.set_ai_provider(provider, enabled);
                });
                if enabled {
                    self.refresh_burn(true, cx);
                }
            }
            BurnAct::Limits(on) => {
                self.burn.settings.claude_limits = on;
                self.ask(move |api| {
                    api.engine.update_burn_settings(|settings| settings.claude_limits = on);
                });
                // Switched off, the gauges go at the next read; switched on, they are asked for.
                self.refresh_burn(true, cx);
            }
            BurnAct::Rescan => self.refresh_burn(true, cx),
        }
        cx.notify();
    }
}

// MARK: Drawing

/// What a provider's row in Settings says under its name: where its logs are, how many were
/// in the window, the plan, and what its logs do not record.
pub fn provider_detail(usage: &ProviderUsage) -> String {
    let provider = usage.provider;
    let mut text = provider.log_location().to_string();
    if usage.detected {
        text += &if provider == Provider::Crush {
            format!(" · {} project databases in window", usage.file_count)
        } else {
            format!(" · {} files in window", usage.file_count)
        };
        if let Some(plan) = &usage.plan_name {
            text += &format!(" · {plan} plan");
        }
    }
    if !provider.tracks_tokens() {
        text += if provider.tracks_cost() { " · cost recorded, token counts not" } else { " · no token counts in these logs" };
    }
    text
}

/// Settings → Silicon Burn: the providers, how far back the history reaches, the one request
/// that leaves the Mac, and the last scan.
pub fn settings_pane(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.burn;
    let caption = |text: &'static str| div().text_size(pt(11.5)).text_color(palette.secondary()).child(text);
    let rule = || div().h(gpui::px(1.0)).w_full().bg(palette.primary(0.1));
    let mut providers = div().flex().flex_col().gap(pt(10.0));
    for provider in Provider::ALL {
        let usage = view.provider(provider);
        let enabled = view.settings.is_enabled(provider);
        providers =
            providers.child(
                div()
                    .id(SharedString::from(format!("burn-setting-{}", provider.raw())))
                    .flex()
                    .items_start()
                    .gap(pt(10.0))
                    .p(pt(10.0))
                    .rounded(pt(10.0))
                    .bg(palette.primary(0.04))
                    .cursor_pointer()
                    .when(!enabled, |this| this.opacity(0.55))
                    .child(div().flex().flex_none().justify_center().w(pt(22.0)).pt(pt(4.0)).child(provider_mark(provider, 15.0)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(pt(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(pt(6.0))
                                    .child(div().text_size(pt(13.0)).font_weight(FontWeight::MEDIUM).child(provider.title()))
                                    .child(div().text_size(pt(10.5)).text_color(palette.tertiary()).child(provider.vendor()))
                                    .child(if usage.detected {
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(pt(3.0))
                                            .text_size(pt(10.5))
                                            .text_color(palette.green())
                                            .child(icon("check").size(pt(9.0)).text_color(palette.green()))
                                            .child("detected")
                                    } else {
                                        div().text_size(pt(10.5)).text_color(palette.tertiary()).child("not installed")
                                    }),
                            )
                            .child(div().text_size(pt(11.5)).text_color(palette.secondary()).child(provider_detail(&usage))),
                    )
                    .child(crate::settings::switch(palette, enabled))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run(Act::Burn(BurnAct::Enable { provider, enabled: !enabled }), window, cx)
                    })),
            );
    }
    let mut history = segmented_well(palette);
    for choice in HistoryWindow::ALL {
        let one = Segment {
            id: SharedString::from(format!("burn-setting-window-{}", choice.days())),
            title: choice.title().into(),
            icon: None,
            selected: view.settings.window == choice,
        };
        history = history.child(
            segment(palette, &one, false, 22.0)
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Burn(BurnAct::Window(choice)), window, cx))),
        );
    }
    let limits = view.settings.claude_limits;
    let limits_error = view.provider(Provider::ClaudeCode).limits_error.filter(|_| limits);
    let scanned = if view.generated_at == usage::DISTANT_PAST {
        "never".to_string()
    } else {
        crate::graph::ago(view.now() as i64, view.generated_at as i64)
    };
    let scanning = view.scanning;
    card(palette, 12.0)
        .flex()
        .flex_col()
        .gap(pt(18.0))
        .w_full()
        .p(pt(20.0))
        .text_size(pt(13.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(pt(6.0))
                .child(div().text_size(pt(14.0)).font_weight(FontWeight::SEMIBOLD).child("Providers"))
                .child(caption("Silicon Burn reads the logs each CLI already writes under your home folder. A provider switched off is neither scanned nor counted anywhere in the tab.")),
        )
        .child(providers)
        .child(rule())
        .child(
            div()
                .flex()
                .flex_col()
                .gap(pt(8.0))
                .child(div().flex().items_center().gap(pt(12.0)).child(div().flex_1().child("History")).child(history))
                .child(caption("How far back the charts and totals reach. It also bounds the scan: log files last written before the window are never opened, which is what keeps a rescan quick.")),
        )
        .child(rule())
        .child(
            div()
                .flex()
                .flex_col()
                .gap(pt(8.0))
                .child(
                    div()
                        .id("burn-setting-limits")
                        .flex()
                        .items_center()
                        .gap(pt(12.0))
                        .cursor_pointer()
                        .child(div().flex_1().child("Read the Claude plan's limits from Anthropic"))
                        .child(crate::settings::switch(palette, limits))
                        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Burn(BurnAct::Limits(!limits)), window, cx))),
                )
                .child(caption("Claude Code's logs record tokens but never quota, so the session, weekly and Extra usage gauges come from one read-only request to api.anthropic.com — the same one Claude Code's own /usage makes, with the sign-in it already keeps. Off, nothing on this page leaves the Mac."))
                .children(limits_error.map(|error| {
                    div().flex().items_center().gap(pt(6.0)).text_size(pt(11.5)).text_color(palette.orange()).child(icon("warning").size(pt(11.0)).text_color(palette.orange())).child(error)
                })),
        )
        .child(rule())
        .child(
            div()
                .flex()
                .flex_col()
                .gap(pt(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(pt(12.0))
                        .child(div().flex_1().font_weight(FontWeight::MEDIUM).child("Last scan"))
                        .child(div().text_color(palette.secondary()).child(scanned))
                        .child(
                            pill_button(palette, "burn-setting-rescan", None, if scanning { "Scanning…" } else { "Rescan Now" }, false)
                                .when(scanning, |this| this.opacity(0.5))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if !scanning {
                                        this.run(Act::Burn(BurnAct::Rescan), window, cx)
                                    }
                                })),
                        ),
                )
                .child(caption("Costs are estimated from tokens at published API list rates. A model with no published price still has its tokens counted, and its cost is left out and marked.")),
        )
}

fn tint_of(provider: Provider) -> Hsla {
    hex(u32::from_str_radix(provider.accent(), 16).unwrap_or(0x888888))
}

struct Stat {
    label: String,
    value: String,
    detail: String,
    glyph: &'static str,
    tint: Hsla,
    trend: Option<f64>,
}

fn stat_card(palette: &Palette, stat: Stat) -> Div {
    card(palette, 14.0)
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(pt(6.0))
        .px(pt(14.0))
        .py(pt(12.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(7.0))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(pt(20.0))
                        .rounded(pt(6.0))
                        .bg(stat.tint.opacity(0.16))
                        .child(icon(stat.glyph).size(pt(12.0)).text_color(stat.tint)),
                )
                .child(div().flex_1().min_w_0().truncate().tile_label(palette.secondary()).child(label(&stat.label))),
        )
        .child(div().truncate().tile().child(stat.value))
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(6.0))
                .child(div().flex_1().min_w_0().truncate().note().text_color(palette.secondary()).child(stat.detail))
                .children(stat.trend.map(|trend| trend_chip(palette, trend))),
        )
}

/// Today against the average of the seven days before. More is not worse here, and less is not
/// better: ahead is lit, behind is quiet, and neither is a warning.
fn trend_look(palette: &Palette, trend: f64) -> (Hsla, String) {
    let ahead = trend >= 0.0;
    let share = (trend.abs() * 100.0).min(999.0);
    (if ahead { palette.accent } else { palette.secondary() }, format!("{}{share:.0}%", if ahead { "↑" } else { "↓" }))
}

fn trend_chip(palette: &Palette, trend: f64) -> Div {
    let (ink, text) = trend_look(palette, trend);
    div()
        .flex_none()
        .px(pt(6.0))
        .py(pt(1.0))
        .rounded_full()
        .bg(ink.opacity(0.14))
        .text_size(pt(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(ink)
        .child(text)
}

fn stat_row(palette: &Palette, stats: Vec<Stat>) -> Div {
    let mut row = div().flex().gap(pt(12.0)).w_full();
    for stat in stats {
        row = row.child(stat_card(palette, stat));
    }
    row
}

fn titled_card(palette: &Palette, title: &str, subtitle: &str, content: impl IntoElement) -> Div {
    card(palette, 16.0)
        .flex()
        .flex_col()
        .gap(pt(12.0))
        .w_full()
        .p(pt(16.0))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(pt(8.0))
                .child(div().card_title().child(title.to_string()))
                .child(div().note().text_color(palette.tertiary()).child(subtitle.to_string())),
        )
        .child(content)
}

fn bar(palette: &Palette, fraction: f64, tint: Hsla, height: f32) -> Div {
    div()
        .w_full()
        .h(pt(height))
        .rounded_full()
        .bg(palette.primary(0.09))
        .child(div().h_full().rounded_full().bg(tint).w(gpui::relative(fraction.clamp(0.0, 1.0) as f32)))
}

/// Which figure a day's bar stands for.
#[derive(Clone, Copy, PartialEq)]
enum Metric {
    Tokens,
    Requests,
}

/// The least a peak is for the billion line to be drawn over it: below this the line would
/// flatten every bar to make room for itself.
const LINE_FROM: f64 = 350_000_000.0;

/// The top of the chart, and whether the billion line is on it.
fn chart_scale(metric: Metric, peak: f64) -> (f64, bool) {
    let billion = TokenBillionaire::THRESHOLD as f64;
    if metric == Metric::Tokens && peak >= LINE_FROM {
        (peak.max(billion * 1.05), true)
    } else {
        (peak.max(1.0), false)
    }
}

/// A bar a day; one lights and says its figures under the pointer. A day with nothing in it
/// leaves a stub, so a gap reads as a quiet day.
fn chart(palette: &Palette, days: &[DayUsage], metric: Metric, tint: Hsla, view: &BurnView) -> Div {
    const TALL: f32 = 165.0;
    let value_of = |day: &DayUsage| match metric {
        Metric::Tokens => day.tokens.total() as f64,
        Metric::Requests => day.requests as f64,
    };
    let said = |value: f64| match metric {
        Metric::Tokens => format::tokens(value as i64),
        Metric::Requests => format!("{}", value as i64),
    };
    let peak = days.iter().map(value_of).fold(0.0_f64, f64::max);
    let (top, lined) = chart_scale(metric, peak);
    let named = |day: &DayUsage| format::day(day.day, view.now(), view.calendar);
    let mut bars = div().relative().flex().items_end().w_full().h(pt(TALL)).gap(pt(if days.len() > 45 { 1.0 } else { 3.0 }));
    if lined {
        let up = TALL * (TokenBillionaire::THRESHOLD as f64 / top) as f32;
        bars = bars.child(
            div()
                .absolute()
                .left_0()
                .bottom(pt(up))
                .w_full()
                .h(px(0.0))
                .border_t_1()
                .border_dashed()
                .border_color(palette.yellow().opacity(0.55))
                .child(div().absolute().right_0().top(pt(2.0)).tile_label(palette.yellow()).child("1B")),
        );
    }
    for (index, day) in days.iter().enumerate() {
        let value = value_of(day);
        let group = SharedString::from(format!("burn-day-{index}"));
        let mark = if value > 0.0 {
            div()
                .w_full()
                .h(pt((TALL * (value / top) as f32).max(2.0)))
                .rounded_t(pt(3.0))
                .bg(tint.opacity(0.72))
                .group_hover(group.clone(), |style| style.bg(tint))
        } else {
            div().w_full().h(pt(2.0)).rounded(pt(1.0)).bg(palette.primary(0.14))
        };
        let figures = match metric {
            Metric::Tokens => format!("{} tokens · {}", said(value), format::money(day.cost_usd, "USD")),
            Metric::Requests => format!("{} turns", said(value)),
        };
        bars = bars.child(
            div()
                .id(group.clone())
                .group(group)
                .flex()
                .flex_col()
                .justify_end()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(mark)
                .tip(palette, format!("{} — {figures}", named(day))),
        );
    }
    let highest = days.iter().rfind(|day| peak > 0.0 && value_of(day) == peak);
    div().flex().flex_col().gap(pt(8.0)).w_full().child(bars).child(
        div()
            .flex()
            .items_baseline()
            .tile_label(palette.tertiary())
            .child(div().flex_1().child(label(&days.first().map(named).unwrap_or_default())))
            .children(highest.map(|day| {
                div()
                    .flex()
                    .items_baseline()
                    .gap(pt(6.0))
                    .child(label("peak"))
                    .child(div().money().text_color(palette.text()).child(said(peak)))
                    .child(label(&named(day)))
            }))
            .child(div().flex_1().text_right().child(label("Today"))),
    )
}

fn record(palette: &Palette, label: &str, value: String) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w(pt(94.0))
        .gap(pt(2.0))
        .child(div().truncate().record().child(value))
        .child(div().truncate().tile_label(palette.tertiary()).child(page_type::label(label)))
}

/// The day so far as a ring, full at a billion.
fn ring(palette: &Palette, progress: f64, tint: Hsla) -> impl IntoElement {
    let (track, share) = (palette.primary(0.08), progress.clamp(0.0, 1.0) as f32);
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<gpui::Pixels>, _, window, _| {
            let across = f32::from(bounds.size.width);
            // The stroke is a twelfth of the ring at every zoom.
            let stroke = across / 12.0;
            let radius = (across - stroke) / 2.0;
            let (x, y) = (f32::from(bounds.origin.x) + across / 2.0, f32::from(bounds.origin.y) + across / 2.0);
            let mut arc = |to: f32, colour: Hsla| {
                let steps = ((120.0 * to).ceil() as usize).max(1);
                let mut path = PathBuilder::stroke(px(stroke));
                for step in 0..=steps {
                    let angle = std::f32::consts::TAU * to * step as f32 / steps as f32;
                    let at = point(px(x + radius * angle.sin()), px(y - radius * angle.cos()));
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
            arc(1.0, track);
            if share > 0.002 {
                arc(share, tint);
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Where the day is heading: when it crosses the line, or where it lands by midnight.
fn pace(stats: &TokenBillionaire) -> Option<String> {
    if let Some(arrival) = stats.projected_arrival {
        return Some(format!("At today's pace you cross the line around {}", format::time(arrival)));
    }
    (stats.projected_today > 0 && !stats.is_billionaire_today())
        .then(|| format!("On pace for {} by midnight", format::tokens(stats.projected_today)))
}

/// The marquee counter: a billion tokens inside one local day is the bar. The ring shows how
/// far today has come, and the row under it keeps the record book. A billion day is framed.
fn billionaire_card(palette: &Palette, stats: &TokenBillionaire, view: &BurnView) -> Div {
    let there = stats.is_billionaire_today();
    let tint = if there { palette.yellow() } else { palette.accent };
    let best = stats.best_day.as_ref();
    card(palette, 16.0)
        .when(there, |this| this.border_2().border_color(tint.opacity(0.5)))
        .flex()
        .items_center()
        .gap(pt(20.0))
        .w_full()
        .p(pt(18.0))
        .child(
            div().relative().flex_none().size(pt(132.0)).child(ring(palette, stats.progress, tint)).child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(div().tile_label(palette.tertiary()).child(label("today")))
                    .child(div().score(24.0).child(format::tokens(stats.today_tokens)))
                    .child(
                        div()
                            .text_size(pt(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tint)
                            .child(format::percent(stats.progress * 100.0)),
                    ),
            ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(pt(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(pt(8.0))
                        .child(icon("crown").flex_none().size(pt(18.0)).text_color(tint))
                        .child(div().score(21.0).child(stats.rank.title()))
                        .when(there, |this| this.child(crate::controls::tag("TODAY", tint))),
                )
                .child(div().body_text().text_color(palette.secondary()).child(stats.headline()))
                .children(pace(stats).map(|text| div().note().text_color(palette.secondary()).child(text)))
                .child(div().w_full().h(px(1.0)).my(pt(2.0)).bg(palette.primary(0.08)))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_x(pt(24.0))
                        .gap_y(pt(10.0))
                        .child(record(palette, "Billionaire days", stats.billionaire_days.to_string()))
                        .child(record(palette, "Day streak", stats.current_streak.to_string()))
                        .child(record(palette, "Longest streak", stats.longest_streak.to_string()))
                        .child(record(
                            palette,
                            &best.map_or("Best day".to_string(), |day| {
                                format!("{}, best day", format::day(day.day, view.now(), view.calendar))
                            }),
                            best.map_or("—".to_string(), |day| format::tokens(day.tokens.total())),
                        ))
                        .child(record(palette, &format!("Over {} days", stats.days_covered), format::tokens(stats.lifetime_tokens)))
                        .child(record(palette, "An active day", format::tokens(stats.average_per_active_day()))),
                ),
        )
}

/// The same counter with no ring, for one provider's page.
fn billionaire(palette: &Palette, stats: &TokenBillionaire, tint: Hsla) -> Div {
    let tint = if stats.is_billionaire_today() { palette.yellow() } else { tint };
    div()
        .flex()
        .flex_col()
        .gap(pt(10.0))
        .w_full()
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(8.0))
                .child(icon("crown").flex_none().size(pt(16.0)).text_color(tint))
                .child(div().score(18.0).child(stats.rank.title()))
                .child(div().flex_1())
                .child(div().record().child(format::tokens(stats.today_tokens)))
                .child(div().tile_label(palette.tertiary()).child(label("today"))),
        )
        .child(bar(palette, stats.progress, tint, 10.0))
        .child(div().note().text_color(palette.secondary()).child(stats.headline()))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(pt(24.0))
                .child(record(palette, "Billionaire days", stats.billionaire_days.to_string()))
                .child(record(palette, "Day streak", stats.current_streak.to_string()))
                .child(record(
                    palette,
                    "Best day",
                    stats.best_day.as_ref().map_or("—".to_string(), |day| format::tokens(day.tokens.total())),
                ))
                .child(record(palette, "Average day", format::tokens(stats.average_per_active_day()))),
        )
}

/// A number in a row of a table.
fn cell(text: String, width: f32) -> Div {
    div().flex_none().w(pt(width)).text_right().truncate().cell().child(text)
}

/// Money in a row of a table: its neighbours' size, a shade heavier.
fn money_cell(text: String, width: f32) -> Div {
    div().flex_none().w(pt(width)).text_right().truncate().money().child(text)
}

/// The name's column where a bar runs beside it.
const NAME: f32 = 200.0;

/// Column names over a table: the first one, room for the bars when there are any, then the
/// figures over their own columns.
fn table_head(palette: &Palette, first: &str, bars: bool, rest: &[(&str, f32)]) -> Div {
    let name = div().truncate().child(label(first));
    let mut row = div().flex().items_center().gap(pt(12.0)).w_full().h(pt(18.0)).tile_label(palette.tertiary()).child(if bars {
        name.flex_none().w(pt(NAME))
    } else {
        name.flex_1().min_w_0()
    });
    if bars {
        row = row.child(div().flex_1().min_w_0());
    }
    for (title, width) in rest {
        row = row.child(div().flex_none().w(pt(*width)).text_right().truncate().child(label(title)));
    }
    row
}

/// A row of a table, under a hairline.
fn table_row(palette: &Palette) -> Div {
    div().flex().items_center().gap(pt(12.0)).w_full().py(pt(8.0)).border_t_1().border_color(palette.primary(0.06))
}

fn models(palette: &Palette, models: &[ModelUsage], total: i64, show_cost: bool, by_requests: bool, tint: Hsla) -> Div {
    let mut columns: Vec<(&str, f32)> = vec![("Share", 54.0), (if by_requests { "Turns" } else { "Tokens" }, 76.0)];
    if !by_requests {
        columns.push(("Requests", 72.0));
    }
    if show_cost {
        columns.push(("Cost", 86.0));
    }
    let amount = |model: &ModelUsage| if by_requests { model.requests } else { model.tokens.total() };
    let mut table = div().flex().flex_col().w_full().body_text().child(table_head(palette, "Model", true, &columns));
    for (index, model) in models.iter().take(10).enumerate() {
        let share = if total > 0 { amount(model) as f64 / total as f64 } else { 0.0 };
        let mut row = table_row(palette)
            .child(div().flex_none().w(pt(NAME)).truncate().font_weight(FontWeight::MEDIUM).child(model.model.clone()))
            .child(div().flex_1().min_w_0().child(bar(palette, share, tint.opacity(0.75), 8.0)))
            .child(cell(format::percent(share * 100.0), 54.0).text_color(palette.secondary()))
            .child(cell(if by_requests { amount(model).to_string() } else { format::tokens(amount(model)) }, 76.0));
        if !by_requests {
            row = row.child(cell(model.requests.to_string(), 72.0).text_color(palette.secondary()));
        }
        if show_cost {
            let cost = money_cell(if model.unpriced { "—".into() } else { format::money(model.cost_usd, "USD") }, 86.0)
                .id(SharedString::from(format!("burn-model-cost-{index}")));
            row = row.child(if model.unpriced {
                cost.text_color(palette.tertiary())
                    .tip(palette, "No published price for this model: its tokens are counted and its cost is not")
                    .into_any_element()
            } else {
                cost.into_any_element()
            });
        }
        table = table.child(row);
    }
    table
}

/// What is left of a quota in its provider's colour while there is room, orange past three
/// quarters used, red at the edge: the three states that change what you would do about it.
fn limit_tint(palette: &Palette, used: f64, tint: Hsla) -> Hsla {
    if used >= 92.0 {
        palette.red()
    } else if used >= 75.0 {
        palette.orange()
    } else {
        tint
    }
}

fn limit_gauge(palette: &Palette, limit: &usage::LimitWindow, tint: Hsla, now: f64) -> Div {
    let left = limit.percent_left();
    let ink = limit_tint(palette, limit.percent_used, tint);
    div()
        .flex()
        .flex_col()
        .gap(pt(6.0))
        .w_full()
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(pt(8.0))
                .child(div().body_text().font_weight(FontWeight::MEDIUM).child(limit.label.clone()))
                .children(limit.detail.clone().map(|detail| div().note().text_color(palette.tertiary()).child(detail)))
                .child(div().flex_1())
                .child(div().record().text_color(ink).child(format::percent(left)))
                .child(div().tile_label(palette.tertiary()).child(label("left"))),
        )
        .child(bar(palette, left / 100.0, ink, 10.0))
        .child(
            div()
                .flex()
                .note()
                .text_color(palette.secondary())
                .child(format!("{} used", format::percent(limit.percent_used)))
                .child(div().flex_1())
                .children(limit.resets_at.map(|at| format::countdown(at, now))),
        )
}

/// Whether pay-as-you-go is on, as a quiet word beside its name.
fn on_off(palette: &Palette, on: bool) -> Div {
    div()
        .flex_none()
        .px(pt(6.0))
        .py(pt(1.0))
        .rounded_full()
        .bg(palette.primary(0.08))
        .text_size(pt(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.secondary())
        .child(if on { "on" } else { "off" })
}

fn extra_gauge(palette: &Palette, extra: &usage::ExtraUsage, tint: Hsla) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(pt(6.0))
        .w_full()
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(pt(8.0))
                .child(div().body_text().font_weight(FontWeight::MEDIUM).child("Extra usage"))
                .child(on_off(palette, extra.enabled))
                .child(div().flex_1())
                .child(div().record().child(format::money(extra.remaining(), &extra.currency)))
                .child(
                    div().tile_label(palette.tertiary()).child(label(&format!("left of {}", format::money(extra.limit, &extra.currency)))),
                ),
        )
        .child(bar(palette, 1.0 - extra.utilization(), tint, 8.0))
}

fn notice(palette: &Palette, glyph: &'static str, text: &str, tint: Hsla) -> Div {
    div()
        .flex()
        .items_start()
        .gap(pt(8.0))
        .w_full()
        .p(pt(12.0))
        .rounded(pt(8.0))
        .bg(tint.opacity(0.08))
        .note()
        .text_color(palette.secondary())
        .child(div().flex_none().pt(pt(3.0)).child(icon(glyph).size(pt(13.0)).text_color(tint)))
        .child(div().flex_1().min_w_0().child(text.to_string()))
}

fn disclaimer(palette: &Palette, unpriced: bool) -> Div {
    let mut text =
        "Spend is worked out from token counts at API list prices. A subscription is billed its flat rate whatever this says.".to_string();
    if unpriced {
        text.push_str(" Some models had no known price and count as nothing.");
    }
    notice(palette, "info", &text, palette.secondary())
}

fn header(shell: &Shell, title: &str, subtitle: String, trailing: Option<AnyElement>, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let mut windows = segmented_well(palette);
    for choice in HistoryWindow::ALL {
        let one = Segment {
            id: SharedString::from(format!("burn-window-{}", choice.days())),
            title: choice.title().into(),
            icon: None,
            selected: shell.burn.settings.window == choice,
        };
        windows = windows.child(
            segment(palette, &one, false, 22.0)
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Burn(BurnAct::Window(choice)), window, cx))),
        );
    }
    crate::controls::page_head(palette)
        .px(pt(20.0))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().truncate().text_size(pt(20.0)).line_height(pt(25.0)).font_weight(FontWeight::BOLD).child(title.to_string()))
                .child(div().truncate().text_size(pt(12.0)).line_height(pt(17.0)).text_color(palette.secondary()).child(subtitle)),
        )
        .children(trailing)
        .child(windows)
        .child(
            icon_button(palette, "burn-rescan", "refresh", 14.0)
                .when(shell.burn.scanning, |this| this.opacity(0.5))
                .tip(palette, "Re-read every provider's logs")
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::Burn(BurnAct::Rescan), window, cx))),
        )
}

/// What a provider's row in the sidebar says under its name.
fn provider_caption(provider: Provider, enabled: bool, detected: bool, today: &WindowTotals) -> String {
    if !enabled {
        return "Switched off".into();
    }
    if !detected {
        return "Not installed".into();
    }
    if !provider.tracks_tokens() {
        let turns = if today.requests == 0 { "No turns today".to_string() } else { format!("{} turns today", today.requests) };
        return if provider.tracks_cost() && today.cost_usd > 0.0 {
            format!("{} · {turns}", format::money(today.cost_usd, "USD"))
        } else {
            turns
        };
    }
    if today.tokens.total() == 0 && today.requests == 0 {
        return "Nothing today".into();
    }
    format!("{} · {} tokens", format::money(today.cost_usd, "USD"), format::tokens(today.tokens.total()))
}

fn sidebar(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.burn;
    let item = |id: String, glyph: AnyElement, title: &str, detail: String, selected: bool, dimmed: bool| {
        div()
            .id(SharedString::from(id))
            .flex()
            .items_center()
            .gap(pt(10.0))
            .w_full()
            .px(pt(10.0))
            .py(pt(8.0))
            .rounded(pt(9.0))
            .cursor_pointer()
            .when(selected, |this| this.bg(crate::controls::selection(palette)))
            .when(!selected, |this| this.hover(|style| style.bg(palette.primary(0.06))))
            .when(dimmed, |this| this.opacity(0.5))
            .child(div().flex().flex_none().justify_center().w(pt(20.0)).child(glyph))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(pt(13.5))
                            .line_height(pt(18.0))
                            .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                            .child(title.to_string()),
                    )
                    .child(div().truncate().text_size(pt(12.0)).line_height(pt(16.0)).text_color(palette.secondary()).child(detail)),
            )
    };
    let today = view.totals(&view.combined_days(), 1);
    let mut list = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(pt(4.0))
        .w(pt(244.0))
        .h_full()
        .p(pt(12.0))
        .bg(palette.surface.opacity(0.6))
        .border_r_1()
        .border_color(palette.primary(0.1))
        .child(
            item(
                "burn-overview".into(),
                icon("pie").size(pt(15.0)).text_color(palette.accent).into_any_element(),
                "Overview",
                if today.tokens.total() == 0 && today.requests == 0 {
                    "No activity today".to_string()
                } else {
                    format!("{} today", format::money(today.cost_usd, "USD"))
                },
                view.settings.page == Page::Overview,
                false,
            )
            .on_click(cx.listener(|this, _, window, cx| this.run(Act::Burn(BurnAct::Show(Page::Overview)), window, cx))),
        )
        .child(
            div()
                .px(pt(10.0))
                .pt(pt(10.0))
                .pb(pt(3.0))
                .text_size(pt(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.tertiary())
                .child("PROVIDERS"),
        );
    for provider in Provider::ALL {
        let enabled = view.settings.is_enabled(provider);
        let usage = view.provider(provider);
        let today = view.totals(&usage.days, 1);
        let detail = provider_caption(provider, enabled, usage.detected || view.generated_at == usage::DISTANT_PAST, &today);
        let dot = provider_mark(provider, 15.0).into_any_element();
        list = list.child(
            item(
                format!("burn-provider-{}", provider.raw()),
                dot,
                provider.title(),
                detail,
                view.settings.page == Page::Provider(provider),
                !enabled,
            )
            .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Burn(BurnAct::Show(Page::Provider(provider))), window, cx))),
        );
    }
    list
}

/// One figure on a provider's row, over its name.
fn score(palette: &Palette, value: String, named: &str, width: f32) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .items_end()
        .w(pt(width))
        .child(div().max_w_full().truncate().score(19.0).child(value))
        .child(div().max_w_full().truncate().tile_label(palette.tertiary()).child(label(named)))
}

/// One quota on the overview, on a line: its name, the bar, what is left, when it comes back.
fn limit_line(palette: &Palette, provider: Provider, limit: &usage::LimitWindow, now: f64) -> AnyElement {
    let ink = limit_tint(palette, limit.percent_used, tint_of(provider));
    let resets = limit.resets_at.map(|at| format::countdown(at, now));
    let named = limit.detail.as_ref().map_or(limit.label.clone(), |detail| format!("{} · {detail}", limit.label));
    let help = format!(
        "{}: {} used{}",
        limit.label,
        format::percent(limit.percent_used),
        resets.as_ref().map(|resets| format!(", {resets}")).unwrap_or_default()
    );
    div()
        .id(SharedString::from(format!("burn-limit-{}-{}", provider.raw(), limit.id)))
        .flex()
        .items_center()
        .gap(pt(10.0))
        .child(div().flex_none().w(pt(168.0)).truncate().note().child(named))
        .child(div().flex_1().min_w(pt(60.0)).child(bar(palette, limit.percent_left() / 100.0, ink, 7.0)))
        .child(
            div()
                .flex_none()
                .w(pt(54.0))
                .text_right()
                .text_size(pt(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ink)
                .child(format::percent(limit.percent_left())),
        )
        .child(div().flex_none().w(pt(34.0)).tile_label(palette.tertiary()).child(label("left")))
        .child(div().flex_none().w(pt(120.0)).text_right().truncate().note().text_color(palette.secondary()).children(resets))
        .tip(palette, help)
        .into_any_element()
}

/// The pay-as-you-go budget on the overview, on a line of the same columns.
fn extra_line(palette: &Palette, provider: Provider, extra: &usage::ExtraUsage) -> Div {
    div()
        .flex()
        .items_center()
        .gap(pt(10.0))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(5.0))
                .w(pt(168.0))
                .note()
                .child("Extra usage")
                .child(on_off(palette, extra.enabled)),
        )
        .child(div().flex_1().min_w(pt(60.0)).child(bar(palette, 1.0 - extra.utilization(), tint_of(provider), 7.0)))
        .child(
            div()
                .flex_none()
                .text_right()
                .text_size(pt(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(format::money(extra.remaining(), &extra.currency)),
        )
        .child(
            div()
                .flex_none()
                .tile_label(palette.tertiary())
                .child(label(&format!("left of {}", format::money(extra.limit, &extra.currency)))),
        )
}

fn provider_summary(shell: &Shell, usage: &ProviderUsage, window: i64, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let view = &shell.burn;
    let provider = usage.provider;
    let (today, full) = (view.totals(&usage.days, 1), view.totals(&usage.days, window));
    let tint = tint_of(provider);
    let detail = if !usage.detected {
        provider.log_location().to_string()
    } else if provider.tracks_tokens() {
        format!("{} over {window} days · {} requests", format::tokens(full.tokens.total()), full.requests)
    } else if provider.tracks_cost() {
        format!("{} turns over {window} days · cost as {} recorded it", full.requests, provider.title())
    } else {
        format!("{} turns over {window} days · tokens not logged", full.requests)
    };
    let money = |value: f64| format::money(value, "USD");
    let days = format!("{window} days");
    let mut scores = Vec::new();
    if usage.detected {
        if provider.tracks_cost() {
            scores.push(score(palette, money(today.cost_usd), "today", 86.0));
        }
        if provider.tracks_tokens() {
            scores.push(score(palette, format::tokens(today.tokens.total()), "tokens today", 96.0));
        } else {
            scores.push(score(palette, today.requests.to_string(), "turns today", 90.0));
        }
        scores.push(score(palette, if provider.tracks_cost() { money(full.cost_usd) } else { full.requests.to_string() }, &days, 94.0));
    }
    let mut row = div()
        .id(SharedString::from(format!("burn-summary-{}", provider.raw())))
        .flex()
        .flex_col()
        .gap(pt(10.0))
        .w_full()
        .px(pt(14.0))
        .py(pt(12.0))
        .rounded(pt(10.0))
        .border_1()
        .border_color(palette.border)
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.05)))
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(12.0))
                .child(div().flex().flex_none().justify_center().w(pt(28.0)).child(provider_mark(provider, 20.0)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(pt(2.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(pt(6.0))
                                .child(div().min_w_0().truncate().card_title().child(provider.title()))
                                .children(usage.plan_name.clone().map(|plan| crate::controls::tag(plan, tint)))
                                .when(!usage.detected, |this| {
                                    this.child(div().flex_none().note().text_color(palette.tertiary()).child("not installed"))
                                }),
                        )
                        .child(div().truncate().note().text_color(palette.secondary()).child(detail)),
                )
                .children(scores)
                .child(icon("chevron-right").flex_none().size(pt(12.0)).text_color(palette.tertiary())),
        );
    // Every window the plan has: a weekly one nearly gone matters even when the short one has
    // just come back.
    let extra = usage.extra.as_ref().filter(|extra| extra.limit > 0.0);
    if !usage.limits.is_empty() || extra.is_some() {
        row = row.child(div().w_full().h(px(1.0)).bg(palette.primary(0.06))).child(
            div()
                .flex()
                .flex_col()
                .gap(pt(7.0))
                .children(usage.limits.iter().map(|limit| limit_line(palette, provider, limit, view.now())))
                .children(extra.map(|extra| extra_line(palette, provider, extra))),
        );
    }
    row.on_click(cx.listener(move |this, _, window, cx| this.run(Act::Burn(BurnAct::Show(Page::Provider(provider))), window, cx)))
        .into_any_element()
}

fn overview(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.burn;
    let days = view.combined_days();
    let window = view.settings.window.days();
    let (today, seven, full) = (view.totals(&days, 1), view.totals(&days, 7), view.totals(&days, window));
    let mut body = div().flex().flex_col().gap(pt(18.0)).w_full().px(pt(20.0)).py(pt(16.0));
    if days.is_empty() && !view.scanning {
        body = body.child(empty_state(
            palette,
            "flame",
            "No agent activity found",
            "Silicon Burn reads the logs Codex, Claude Code and Droid keep under your home folder, and the databases Crush keeps in each project. Nothing was found in the window chosen.",
            Some(pill_button(palette, "burn-empty-rescan", Some("refresh"), "Rescan", true).on_click(cx.listener(|this, _, window, cx| this.run(Act::Burn(BurnAct::Rescan), window, cx))).into_any_element()),
        ));
    } else {
        body = body
            .child(stat_row(
                palette,
                vec![
                    Stat {
                        label: "Spend today".into(),
                        value: format::money(today.cost_usd, "USD"),
                        detail: format!("{} requests", today.requests),
                        glyph: "coin",
                        tint: palette.accent,
                        trend: view.trend(&days, |day| day.cost_usd),
                    },
                    Stat {
                        label: "Spend, 7 days".into(),
                        value: format::money(seven.cost_usd, "USD"),
                        detail: format!("{} a day", format::money(seven.cost_usd / 7.0, "USD")),
                        glyph: "clock",
                        tint: palette.orange(),
                        trend: None,
                    },
                    Stat {
                        label: format!("Spend, {window} days"),
                        value: format::money(full.cost_usd, "USD"),
                        detail: if full.has_unpriced_models { "some models unpriced".into() } else { "at API list rates".into() },
                        glyph: "graph",
                        tint: palette.purple(),
                        trend: None,
                    },
                    Stat {
                        label: "Tokens today".into(),
                        value: format::tokens(today.tokens.total()),
                        detail: format!("{} in {window} days", format::tokens(full.tokens.total())),
                        glyph: "hash",
                        tint: palette.teal(),
                        trend: view.trend(&days, |day| day.tokens.total() as f64),
                    },
                ],
            ))
            .child(billionaire_card(palette, &TokenBillionaire::compute(&days, view.now(), view.calendar), view))
            .child(titled_card(
                palette,
                "Tokens a day",
                &format!("Every provider, last {window} days"),
                chart(palette, &usage::series(&days, window, view.now(), view.calendar), Metric::Tokens, palette.accent, view),
            ));
        let mut providers = div().flex().flex_col().gap(pt(10.0)).w_full();
        for usage in &view.providers {
            providers = providers.child(provider_summary(shell, usage, window, cx));
        }
        body = body.child(titled_card(palette, "Providers", "Switch one off and it is neither scanned nor counted", providers));
        if !full.models.is_empty() {
            body = body.child(titled_card(
                palette,
                "Top models",
                &format!("By tokens over {window} days"),
                models(palette, &full.models, full.tokens.total(), true, false, palette.accent),
            ));
        }
        body = body.child(disclaimer(palette, full.has_unpriced_models));
    }
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .h_full()
        .child(header(shell, "Overview", freshness(view), None, cx))
        .child(div().id("burn-scroll").flex_1().min_h_0().w_full().overflow_y_scroll().child(body))
}

fn provider_page(shell: &Shell, provider: Provider, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.burn;
    let usage = view.provider(provider);
    let tint = tint_of(provider);
    let window = view.settings.window.days();
    let (today, full) = (view.totals(&usage.days, 1), view.totals(&usage.days, window));
    let enabled = view.settings.is_enabled(provider);
    let mut parts = vec![provider.vendor().to_string(), provider.log_location().to_string()];
    if let Some(plan) = &usage.plan_name {
        parts.push(format!("{plan} plan"));
    }
    if usage.detected {
        parts.push(if provider == Provider::Crush {
            format!("{} project database{} read", usage.file_count, if usage.file_count == 1 { "" } else { "s" })
        } else {
            format!("{} log files read", usage.file_count)
        });
    }
    let toggle = div()
        .id("burn-provider-toggle")
        .flex_none()
        .cursor_pointer()
        .child(crate::settings::switch(palette, enabled))
        .tip(palette, format!("Read {}'s logs", provider.title()))
        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Burn(BurnAct::Enable { provider, enabled: !enabled }), window, cx)))
        .into_any_element();
    let mut body = div().flex().flex_col().gap(pt(16.0)).w_full().px(pt(20.0)).py(pt(16.0));
    if !enabled {
        body =
            body.child(empty_state(
                palette,
                "power",
                &format!("{} is switched off", provider.title()),
                "Its logs are neither read nor counted. Switch it on to see what it has used.",
                Some(
                    pill_button(palette, "burn-provider-on", None, format!("Switch {} On", provider.title()), true)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run(Act::Burn(BurnAct::Enable { provider, enabled: true }), window, cx)
                        }))
                        .into_any_element(),
                ),
            ));
    } else if !usage.detected {
        body = body.child(empty_state(
            palette,
            "folder",
            &format!("{} has not run on this Mac", provider.title()),
            &format!(
                "Nothing was found at {}. Run {} once and rescan; there is nothing to configure here.",
                provider.log_location(),
                provider.title()
            ),
            Some(
                pill_button(palette, "burn-provider-rescan", Some("refresh"), "Rescan", true)
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::Burn(BurnAct::Rescan), window, cx)))
                    .into_any_element(),
            ),
        ));
    } else {
        if !usage.limits.is_empty() || usage.limits_error.is_some() {
            let mut limits = div().flex().flex_col().gap(pt(16.0)).w_full();
            if let Some(problem) = &usage.limits_error {
                limits = limits.child(notice(palette, "warning", problem, palette.orange()));
            }
            for limit in &usage.limits {
                limits = limits.child(limit_gauge(palette, limit, tint, view.now()));
            }
            if let Some(extra) = usage.extra.as_ref().filter(|extra| extra.limit > 0.0) {
                limits = limits.child(extra_gauge(palette, extra, tint));
            }
            let source = match provider {
                Provider::ClaudeCode => "From your Claude sign-in, read-only",
                Provider::Codex => "From the newest Codex session log",
                _ => "",
            };
            body = body.child(titled_card(palette, "Plan limits", source, limits));
        }
        let turns = |value: i64| value.to_string();
        let stats = if provider.tracks_tokens() {
            vec![
                Stat {
                    label: "Spend today".into(),
                    value: format::money(today.cost_usd, "USD"),
                    detail: format!("{} requests", today.requests),
                    glyph: "coin",
                    tint,
                    trend: view.trend(&usage.days, |day| day.cost_usd),
                },
                Stat {
                    label: format!("Spend, {window} days"),
                    value: format::money(full.cost_usd, "USD"),
                    detail: format!("{} requests", full.requests),
                    glyph: "graph",
                    tint: palette.purple(),
                    trend: None,
                },
                Stat {
                    label: "Tokens today".into(),
                    value: format::tokens(today.tokens.total()),
                    detail: format!("{} from cache", format::tokens(today.tokens.cache_read)),
                    glyph: "hash",
                    tint: palette.teal(),
                    trend: view.trend(&usage.days, |day| day.tokens.total() as f64),
                },
                Stat {
                    label: format!("Tokens, {window} days"),
                    value: format::tokens(full.tokens.total()),
                    detail: format!("{} out", format::tokens(full.tokens.output)),
                    glyph: "swap",
                    tint: palette.orange(),
                    trend: None,
                },
            ]
        } else if provider.tracks_cost() {
            vec![
                Stat {
                    label: "Spend today".into(),
                    value: format::money(today.cost_usd, "USD"),
                    detail: "sessions last active today".into(),
                    glyph: "coin",
                    tint,
                    trend: view.trend(&usage.days, |day| day.cost_usd),
                },
                Stat {
                    label: format!("Spend, {window} days"),
                    value: format::money(full.cost_usd, "USD"),
                    detail: format!("as {} recorded it", provider.title()),
                    glyph: "graph",
                    tint: palette.purple(),
                    trend: None,
                },
                Stat {
                    label: "Turns today".into(),
                    value: turns(today.requests),
                    detail: "assistant turns".into(),
                    glyph: "bubble",
                    tint: palette.teal(),
                    trend: view.trend(&usage.days, |day| day.requests as f64),
                },
                Stat {
                    label: format!("Turns, {window} days"),
                    value: turns(full.requests),
                    detail: format!("across {} projects", usage.projects.len()),
                    glyph: "box",
                    tint: palette.orange(),
                    trend: None,
                },
            ]
        } else {
            vec![
                Stat {
                    label: "Turns today".into(),
                    value: turns(today.requests),
                    detail: "assistant turns".into(),
                    glyph: "bubble",
                    tint,
                    trend: view.trend(&usage.days, |day| day.requests as f64),
                },
                Stat {
                    label: format!("Turns, {window} days"),
                    value: turns(full.requests),
                    detail: format!("across {} projects", usage.projects.len()),
                    glyph: "box",
                    tint: palette.purple(),
                    trend: None,
                },
                Stat {
                    label: "Sessions".into(),
                    value: usage.sessions.len().to_string(),
                    detail: "most recent kept".into(),
                    glyph: "clock",
                    tint: palette.teal(),
                    trend: None,
                },
                Stat {
                    label: "Models".into(),
                    value: full.models.len().to_string(),
                    detail: "seen in the window".into(),
                    glyph: "cpu",
                    tint: palette.orange(),
                    trend: None,
                },
            ]
        };
        body = body.child(stat_row(palette, stats));
        if let Some(note) = provider.missing_tokens_note() {
            body = body.child(notice(palette, "info", note, palette.secondary()));
        }
        let by_tokens = provider.tracks_tokens();
        body = body.child(titled_card(
            palette,
            if by_tokens { "Tokens a day" } else { "Turns a day" },
            &format!("Last {window} days"),
            chart(
                palette,
                &usage::series(&usage.days, window, view.now(), view.calendar),
                if by_tokens { Metric::Tokens } else { Metric::Requests },
                tint,
                view,
            ),
        ));
        if by_tokens {
            body = body.child(titled_card(
                palette,
                "Token Billionaire",
                &format!("{} alone", provider.title()),
                billionaire(palette, &TokenBillionaire::compute(&usage.days, view.now(), view.calendar), tint),
            ));
        }
        if !full.models.is_empty() {
            body = body.child(titled_card(
                palette,
                "Models",
                &format!("By {} over {window} days", if by_tokens { "tokens" } else { "turns" }),
                models(
                    palette,
                    &full.models,
                    if by_tokens { full.tokens.total() } else { full.requests },
                    provider.tracks_cost(),
                    !by_tokens,
                    tint,
                ),
            ));
        }
        if !usage.sessions.is_empty() {
            let mut columns: Vec<(&str, f32)> = vec![("Last active", 130.0), ("Requests", 72.0)];
            if by_tokens {
                columns.push(("Tokens", 76.0));
            }
            if provider.tracks_cost() {
                columns.push(("Cost", 86.0));
            }
            let mut table = div().flex().flex_col().w_full().body_text().child(table_head(palette, "Session", false, &columns));
            for session in usage.sessions.iter().take(12) {
                let mut row = table_row(palette).child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .child(session.title.clone().unwrap_or_else(|| session.id.clone())),
                        )
                        .child(div().truncate().text_size(pt(11.0)).text_color(palette.secondary()).child(format!(
                            "{} · {}",
                            session.project,
                            session.models.join(", ")
                        ))),
                );
                row = row
                    .child(
                        cell(
                            format!(
                                "{} {}",
                                format::day(session.last_activity, view.now(), view.calendar),
                                format::time(session.last_activity)
                            ),
                            130.0,
                        )
                        .text_color(palette.secondary()),
                    )
                    .child(cell(session.requests.to_string(), 72.0));
                if by_tokens {
                    row = row.child(cell(format::tokens(session.tokens.total()), 76.0));
                }
                if provider.tracks_cost() {
                    row = row.child(money_cell(format::money(session.cost_usd, "USD"), 86.0));
                }
                table = table.child(row);
            }
            body = body.child(titled_card(palette, "Recent sessions", "Newest first", table));
        }
        if !usage.projects.is_empty() {
            let mut columns: Vec<(&str, f32)> = vec![("Sessions", 66.0), ("Requests", 72.0)];
            if by_tokens {
                columns.push(("Tokens", 76.0));
            }
            if provider.tracks_cost() {
                columns.push(("Cost", 86.0));
            }
            let mut table = div().flex().flex_col().w_full().body_text().child(table_head(palette, "Project", true, &columns));
            // The busiest fills most of its bar, and the rest are read against it.
            let amount = |project: &usage::ProjectUsage| if by_tokens { project.tokens.total() } else { project.requests } as f64;
            let most = usage.projects.iter().map(amount).fold(1.0_f64, f64::max);
            for project in usage.projects.iter().take(10) {
                let mut row = table_row(palette)
                    .child(div().flex_none().w(pt(NAME)).truncate().font_weight(FontWeight::MEDIUM).child(project.name.clone()))
                    .child(div().flex_1().min_w_0().child(bar(palette, amount(project) / most, tint.opacity(0.6), 8.0)))
                    .child(cell(project.sessions.to_string(), 66.0).text_color(palette.secondary()))
                    .child(cell(project.requests.to_string(), 72.0).text_color(palette.secondary()));
                if by_tokens {
                    row = row.child(cell(format::tokens(project.tokens.total()), 76.0));
                }
                if provider.tracks_cost() {
                    row = row.child(money_cell(format::money(project.cost_usd, "USD"), 86.0));
                }
                table = table.child(row);
            }
            body = body.child(titled_card(palette, "Projects", "Where the work happened", table));
        }
        if by_tokens {
            body = body.child(disclaimer(palette, full.has_unpriced_models));
        }
    }
    div().flex().flex_col().flex_1().min_w_0().h_full().child(header(shell, provider.title(), parts.join(" · "), Some(toggle), cx)).child(
        div().id(SharedString::from(format!("burn-scroll-{}", provider.raw()))).flex_1().min_h_0().w_full().overflow_y_scroll().child(body),
    )
}

/// Silicon Burn at the menu bar panel's width: what today has cost across every agent, how far
/// the Token Billionaire counter has got, and the tightest quota window of each provider. The
/// charts, sessions and per-model breakdowns need room the panel does not have: a provider's
/// row opens its page in the window.
pub(crate) fn menu_bar_section(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    use crate::controls::divider;
    use crate::menubar::{click, list, section_label, MenuBarAct};
    let palette = &shell.palette;
    let view = &shell.burn;
    let days = view.combined_days();
    let today = view.totals(&days, 1);
    let window = view.settings.window.days();
    let full = view.totals(&days, window);
    let stats = TokenBillionaire::compute(&days, view.now(), view.calendar);
    let tint = if stats.is_billionaire_today() { palette.yellow() } else { palette.accent };

    let rescan = if view.scanning {
        div().flex_none().text_size(pt(11.0)).text_color(palette.tertiary()).child("Reading logs…").into_any_element()
    } else {
        icon_button(palette, "bar-burn-rescan", "refresh", 12.0)
            .tip(palette, "Re-read every provider's logs")
            .on_click(click(Act::Burn(BurnAct::Rescan), cx))
            .into_any_element()
    };
    let head = div()
        .flex()
        .items_center()
        .gap(pt(8.0))
        .px(pt(12.0))
        .py(pt(6.0))
        .child(div().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).child("Today"))
        .child(div().flex_1())
        .child(div().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).child(format::money(today.cost_usd, "USD")))
        .child(div().text_size(pt(11.5)).text_color(palette.secondary()).child(format::tokens(today.tokens.total())))
        .child(rescan);

    let mut records = div().flex().gap(pt(14.0)).text_size(pt(10.5)).text_color(palette.tertiary());
    records = records.child(format!("{} billionaire days", stats.billionaire_days));
    if stats.current_streak > 0 {
        records = records.child(format!("{}-day streak", stats.current_streak));
    }
    records = records.child(format!("{} over {window}d", format::money(full.cost_usd, "USD")));
    let counter = div()
        .flex()
        .flex_col()
        .gap(pt(5.0))
        .px(pt(8.0))
        .pb(pt(8.0))
        .child(bar(palette, stats.progress, tint, 7.0))
        .child(div().text_size(pt(11.5)).text_color(palette.secondary()).child(stats.headline()))
        .child(records);

    let mut rows = div();
    rows = rows.child(section_label(
        palette,
        "flame",
        stats.rank.title(),
        if stats.is_billionaire_today() { "a billion tokens today" } else { "" },
    ));
    rows = rows.child(counter);
    rows = rows.child(section_label(palette, "layers", "Providers", "today"));
    for usage in &view.providers {
        let provider = usage.provider;
        let today = view.totals(&usage.days, 1);
        let tightest = usage.limits.iter().min_by(|a, b| a.percent_left().total_cmp(&b.percent_left()));
        let detail = if let Some(limit) = tightest {
            let resets = limit.resets_at.map(|at| format!(" · {}", format::countdown(at, view.now()))).unwrap_or_default();
            Some(format!("{} {} left{resets}", limit.label, format::percent(limit.percent_left())))
        } else if !usage.detected {
            Some("not installed".to_string())
        } else if !provider.tracks_tokens() {
            let what = if provider.tracks_cost() { "cost as recorded" } else { "tokens not logged" };
            Some(format!("{} turns · {what}", today.requests))
        } else {
            None
        };
        let mut names = div().flex().flex_col().min_w_0().child(div().text_size(pt(13.0)).child(provider.title()));
        if let Some(detail) = detail {
            names = names.child(div().truncate().text_size(pt(10.5)).text_color(palette.tertiary()).child(detail));
        }
        let mut row = div()
            .id(SharedString::from(format!("bar-burn-{}", provider.raw())))
            .flex()
            .items_center()
            .gap(pt(8.0))
            .px(pt(8.0))
            .py(pt(6.0))
            .rounded(pt(7.0))
            .cursor_pointer()
            .hover(|style| style.bg(palette.primary(0.06)))
            .child(div().flex().flex_none().justify_center().w(pt(18.0)).child(provider_mark(provider, 14.0)))
            .child(names)
            .child(div().flex_1());
        if usage.detected && provider.tracks_tokens() {
            row = row.child(
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .flex_none()
                    .child(div().text_size(pt(13.0)).child(format::money(today.cost_usd, "USD")))
                    .child(div().text_size(pt(10.5)).text_color(palette.tertiary()).child(format::tokens(today.tokens.total()))),
            );
        } else if usage.detected && provider.tracks_cost() {
            row = row.child(div().flex_none().text_size(pt(13.0)).child(format::money(today.cost_usd, "USD")));
        }
        rows = rows.child(
            row.tip(palette, format!("Open {} in the window", provider.title()))
                .on_click(click(Act::MenuBar(MenuBarAct::ShowProvider(provider)), cx)),
        );
    }
    div().flex().flex_col().child(head).child(divider(palette)).child(list("bar-burn", rows)).into_any_element()
}

pub fn page(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let content = match shell.burn.settings.page {
        Page::Overview => overview(shell, cx),
        Page::Provider(provider) => provider_page(shell, provider, cx),
    };
    // Every figure on the page keeps its width as it changes.
    div().flex().size_full().tabular().child(sidebar(shell, cx)).child(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quota_changes_colour_at_three_quarters_and_at_the_edge() {
        let palette = Palette::standard();
        let tint = tint_of(Provider::ClaudeCode);
        assert_eq!(limit_tint(&palette, 74.9, tint), tint);
        assert_eq!(limit_tint(&palette, 75.0, tint), palette.orange());
        assert_eq!(limit_tint(&palette, 91.9, tint), palette.orange());
        assert_eq!(limit_tint(&palette, 92.0, tint), palette.red());
    }

    #[test]
    fn spending_more_than_usual_is_news_and_not_a_warning() {
        let palette = Palette::standard();
        assert_eq!(trend_look(&palette, 0.25), (palette.accent, "↑25%".to_string()));
        assert_eq!(trend_look(&palette, -0.4), (palette.secondary(), "↓40%".to_string()));
        assert_eq!(trend_look(&palette, 40.0).1, "↑999%");
    }

    #[test]
    fn the_billion_line_is_drawn_once_a_day_comes_near_it() {
        assert_eq!(chart_scale(Metric::Tokens, 100_000_000.0), (100_000_000.0, false));
        let (top, lined) = chart_scale(Metric::Tokens, 400_000_000.0);
        assert!(lined && top > 1_000_000_000.0, "the line fits under the top: {top}");
        assert_eq!(chart_scale(Metric::Tokens, 3_000_000_000.0), (3_000_000_000.0, true));
        assert_eq!(chart_scale(Metric::Requests, 400_000_000.0), (400_000_000.0, false), "turns have no billion");
        assert_eq!(chart_scale(Metric::Tokens, 0.0), (1.0, false));
    }

    #[test]
    fn a_providers_caption_says_what_today_was_or_why_there_is_nothing() {
        let quiet = WindowTotals::default();
        let caption = |provider, enabled, detected, today: &WindowTotals| provider_caption(provider, enabled, detected, today);
        assert_eq!(caption(Provider::Codex, false, true, &quiet), "Switched off");
        assert_eq!(caption(Provider::Codex, true, false, &quiet), "Not installed");
        assert_eq!(caption(Provider::Codex, true, true, &quiet), "Nothing today");
        assert_eq!(caption(Provider::Droid, true, true, &quiet), "No turns today");
        let mut busy = WindowTotals { requests: 12, cost_usd: 3.5, ..WindowTotals::default() };
        busy.tokens.input = 2_000_000;
        assert_eq!(caption(Provider::Codex, true, true, &busy), "$3.50 · 2M tokens");
        assert_eq!(caption(Provider::Crush, true, true, &busy), "$3.50 · 12 turns today");
        assert_eq!(caption(Provider::Droid, true, true, &busy), "12 turns today");
    }
}

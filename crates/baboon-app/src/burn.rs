//! Silicon Burn: what the agents on this Mac have used, read from the logs they keep.
//!
//! The scan runs off the interface's thread and off the engine's worker (a first scan of a
//! long history takes seconds), against the homes the engine's own scanner reads. The page
//! draws from the last scan, kept on disk beside the state, and says how old it is.

use crate::controls::{card, empty_state, pill_button, segment, segmented_well, Segment};
use crate::icons::icon;
use crate::shell::{Act, Shell};
use crate::theme::{hex, pt, Palette};
use baboon_core::process::Provider;
use baboon_core::usage::{
    self, format, Burn, BurnSettings, Calendar, DayUsage, HistoryWindow, ModelUsage, Page, ProviderUsage, TokenBillionaire, WindowTotals,
};
use gpui::{canvas, div, fill, point, prelude::*, px, size, AnyElement, Bounds, Context, Div, FontWeight, Hsla, SharedString};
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
    format!("Scanned {}", crate::graph::ago(view.now() as i64, view.generated_at as i64)).replace("Scanned now", "Scanned just now")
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
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .justify_center()
                            .w(pt(22.0))
                            .pt(pt(4.0))
                            .child(div().size(pt(10.0)).rounded_full().bg(tint_of(provider))),
                    )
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
    let mut head = div().flex().items_center().gap(pt(6.0)).child(icon(stat.glyph).size(pt(12.0)).text_color(stat.tint)).child(
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_size(pt(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(palette.secondary())
            .child(stat.label.to_uppercase()),
    );
    if let Some(trend) = stat.trend {
        // Against the average of the seven days before.
        let up = trend >= 0.0;
        let ink = if up { palette.orange() } else { palette.green() };
        head = head.child(
            div()
                .flex_none()
                .px(pt(5.0))
                .rounded_full()
                .bg(ink.opacity(0.14))
                .text_size(pt(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ink)
                .child(format!("{}{:.0}%", if up { "↑" } else { "↓" }, (trend.abs() * 100.0).min(999.0))),
        );
    }
    card(palette, 12.0)
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(pt(6.0))
        .p(pt(14.0))
        .child(head)
        .child(div().truncate().text_size(pt(24.0)).font_weight(FontWeight::SEMIBOLD).child(stat.value))
        .child(div().truncate().text_size(pt(11.5)).text_color(palette.secondary()).child(stat.detail))
}

fn stat_row(palette: &Palette, stats: Vec<Stat>) -> Div {
    let mut row = div().flex().gap(pt(12.0)).w_full();
    for stat in stats {
        row = row.child(stat_card(palette, stat));
    }
    row
}

fn titled_card(palette: &Palette, title: &str, subtitle: &str, content: impl IntoElement) -> Div {
    card(palette, 12.0)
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
                .child(div().text_size(pt(14.0)).font_weight(FontWeight::SEMIBOLD).child(title.to_string()))
                .child(div().text_size(pt(11.5)).text_color(palette.secondary()).child(subtitle.to_string())),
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

/// A bar a day, the tallest reaching the top; today's is the last and the brightest.
fn chart(palette: &Palette, days: &[DayUsage], metric: Metric, tint: Hsla, view: &BurnView) -> Div {
    let values: Vec<f64> = days
        .iter()
        .map(|day| match metric {
            Metric::Tokens => day.tokens.total() as f64,
            Metric::Requests => day.requests as f64,
        })
        .collect();
    let peak = values.iter().cloned().fold(0.0_f64, f64::max);
    let said = |value: f64| match metric {
        Metric::Tokens => format::tokens(value as i64),
        Metric::Requests => format!("{}", value as i64),
    };
    let line = palette.primary(0.07);
    let painted = values.clone();
    let first = days.first().map(|day| format::day(day.day, view.now(), view.calendar)).unwrap_or_default();
    div()
        .flex()
        .flex_col()
        .gap(pt(6.0))
        .w_full()
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(6.0))
                .text_size(pt(10.5))
                .text_color(palette.tertiary())
                .child(format!("peak {}", said(peak))),
        )
        .child(
            canvas(
                |_, _, _| (),
                move |bounds: Bounds<gpui::Pixels>, _, window, _| {
                    let count = painted.len().max(1) as f32;
                    let slot = bounds.size.width / count;
                    let gap = (slot * 0.22).min(px(6.0));
                    window.paint_quad(fill(
                        Bounds::new(
                            point(bounds.origin.x, bounds.origin.y + bounds.size.height - px(1.0)),
                            size(bounds.size.width, px(1.0)),
                        ),
                        line,
                    ));
                    for (index, value) in painted.iter().enumerate() {
                        if peak <= 0.0 || *value <= 0.0 {
                            continue;
                        }
                        let height = (bounds.size.height * (*value / peak) as f32).max(px(2.0));
                        let origin =
                            point(bounds.origin.x + slot * index as f32 + gap / 2.0, bounds.origin.y + bounds.size.height - height);
                        let last = index + 1 == painted.len();
                        let radius = ((slot - gap) / 2.0).min(px(3.0));
                        window.paint_quad(
                            fill(Bounds::new(origin, size(slot - gap, height)), if last { tint } else { tint.opacity(0.55) })
                                .corner_radii(radius),
                        );
                    }
                },
            )
            .w_full()
            .h(pt(120.0)),
        )
        .child(div().flex().text_size(pt(10.5)).text_color(palette.tertiary()).child(first).child(div().flex_1()).child("Today"))
}

fn record(palette: &Palette, label: &str, value: String) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(pt(2.0))
        .child(div().truncate().text_size(pt(15.0)).font_weight(FontWeight::SEMIBOLD).child(value))
        .child(
            div()
                .truncate()
                .text_size(pt(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.tertiary())
                .child(label.to_uppercase()),
        )
}

/// The marquee counter: a billion tokens inside one local day is the bar.
fn billionaire(palette: &Palette, stats: &TokenBillionaire, tint: Hsla, view: &BurnView, compact: bool) -> Div {
    let mut body = div().flex().flex_col().gap(pt(12.0)).w_full();
    body = body.child(
        div()
            .flex()
            .items_end()
            .gap(pt(10.0))
            .child(
                div()
                    .text_size(pt(if compact { 22.0 } else { 34.0 }))
                    .font_weight(FontWeight::BOLD)
                    .child(format::tokens(stats.today_tokens)),
            )
            .child(div().pb(pt(4.0)).text_size(pt(10.5)).font_weight(FontWeight::SEMIBOLD).text_color(palette.tertiary()).child("TODAY"))
            .child(div().flex_1())
            .child(div().pb(pt(3.0)).text_size(pt(12.0)).font_weight(FontWeight::SEMIBOLD).text_color(tint).child(stats.rank.title())),
    );
    body = body.child(bar(palette, stats.progress, tint, 8.0));
    body = body.child(div().text_size(pt(12.5)).text_color(palette.secondary()).child(stats.headline()));
    if compact {
        return body;
    }
    let best = stats.best_day.as_ref().map_or("—".to_string(), |day| {
        format!("{} · {}", format::tokens(day.tokens.total()), format::day(day.day, view.now(), view.calendar))
    });
    body.child(
        div()
            .flex()
            .gap(pt(12.0))
            .pt(pt(4.0))
            .child(record(palette, "Billionaire days", stats.billionaire_days.to_string()))
            .child(record(palette, "Streak", format!("{} / {} best", stats.current_streak, stats.longest_streak)))
            .child(record(palette, "Best day", best))
            .child(record(palette, "Lifetime", format::tokens(stats.lifetime_tokens)))
            .child(record(palette, "An active day", format::tokens(stats.average_per_active_day()))),
    )
}

fn cell(text: String, width: f32) -> Div {
    div().flex_none().w(pt(width)).text_right().truncate().child(text)
}

fn table_head(palette: &Palette, first: &str, rest: &[(&str, f32)]) -> Div {
    let mut row = div()
        .flex()
        .items_center()
        .gap(pt(10.0))
        .w_full()
        .pb(pt(4.0))
        .text_size(pt(10.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.tertiary())
        .child(div().flex_1().min_w_0().child(first.to_uppercase()));
    for (title, width) in rest {
        row = row.child(cell(title.to_uppercase(), *width));
    }
    row
}

fn models(palette: &Palette, models: &[ModelUsage], total: i64, show_cost: bool, by_requests: bool, tint: Hsla) -> Div {
    let mut columns: Vec<(&str, f32)> = vec![(if by_requests { "Turns" } else { "Tokens" }, 80.0)];
    if !by_requests {
        columns.push(("Requests", 70.0));
    }
    if show_cost {
        columns.push(("Cost", 70.0));
    }
    let mut table = div().flex().flex_col().gap(pt(7.0)).w_full().text_size(pt(12.5)).child(table_head(palette, "Model", &columns));
    for model in models.iter().take(8) {
        let amount = if by_requests { model.requests } else { model.tokens.total() };
        let share = if total > 0 { amount as f64 / total as f64 } else { 0.0 };
        let mut row = div().flex().items_center().gap(pt(10.0)).w_full().child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(pt(3.0))
                .child(div().truncate().font_weight(FontWeight::MEDIUM).child(model.model.clone()))
                .child(bar(palette, share, tint, 4.0)),
        );
        row = row.child(cell(if by_requests { amount.to_string() } else { format::tokens(amount) }, 80.0));
        if !by_requests {
            row = row.child(cell(model.requests.to_string(), 70.0).text_color(palette.secondary()));
        }
        if show_cost {
            row = row.child(
                cell(if model.unpriced { "unpriced".into() } else { format::money(model.cost_usd, "USD") }, 70.0)
                    .text_color(palette.secondary()),
            );
        }
        table = table.child(row);
    }
    table
}

fn limit_gauge(palette: &Palette, limit: &usage::LimitWindow, tint: Hsla, now: f64) -> Div {
    let left = limit.percent_left();
    let ink = if left < 10.0 {
        palette.red()
    } else if left < 25.0 {
        palette.orange()
    } else {
        tint
    };
    let resets = limit.resets_at.map(|at| format::countdown(at, now));
    div()
        .flex()
        .flex_col()
        .gap(pt(5.0))
        .w_full()
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(pt(8.0))
                .text_size(pt(12.5))
                .child(div().font_weight(FontWeight::MEDIUM).child(limit.label.clone()))
                .children(limit.detail.clone().map(|detail| div().text_size(pt(11.0)).text_color(palette.tertiary()).child(detail)))
                .child(div().flex_1())
                .children(resets.map(|text| div().text_size(pt(11.0)).text_color(palette.secondary()).child(text)))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(ink).child(format!("{} left", format::percent(left)))),
        )
        .child(bar(palette, left / 100.0, ink, 6.0))
}

fn notice(palette: &Palette, glyph: &'static str, text: &str, tint: Hsla) -> Div {
    div()
        .flex()
        .items_start()
        .gap(pt(7.0))
        .w_full()
        .text_size(pt(12.0))
        .text_color(palette.secondary())
        .child(div().pt(pt(2.0)).child(icon(glyph).size(pt(12.0)).text_color(tint)))
        .child(div().flex_1().child(text.to_string()))
}

fn disclaimer(palette: &Palette, unpriced: bool) -> Div {
    let mut text =
        "Spend is worked out from token counts at API list prices. A subscription is billed its flat rate whatever this says.".to_string();
    if unpriced {
        text.push_str(" Some models had no known price and count as nothing.");
    }
    div().text_size(pt(11.0)).text_color(palette.tertiary()).child(text)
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
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(10.0))
        .w_full()
        .h(pt(52.0))
        .px(pt(20.0))
        .border_b_1()
        .border_color(palette.primary(0.08))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().text_size(pt(15.0)).font_weight(FontWeight::SEMIBOLD).child(title.to_string()))
                .child(div().truncate().text_size(pt(11.0)).text_color(palette.secondary()).child(subtitle)),
        )
        .child(windows)
        .child(
            pill_button(palette, "burn-rescan", Some("refresh"), "Rescan", false)
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::Burn(BurnAct::Rescan), window, cx))),
        )
        .children(trailing)
}

fn sidebar(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.burn;
    let item = |id: String, glyph: AnyElement, title: &str, detail: String, selected: bool, dimmed: bool| {
        div()
            .id(SharedString::from(id))
            .flex()
            .items_center()
            .gap(pt(9.0))
            .w_full()
            .h(pt(40.0))
            .px(pt(9.0))
            .rounded(pt(8.0))
            .cursor_pointer()
            .when(selected, |this| this.bg(palette.accent.opacity(0.16)))
            .when(!selected, |this| this.hover(|style| style.bg(palette.primary(0.06))))
            .when(dimmed, |this| this.opacity(0.5))
            .child(glyph)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(title.to_string()))
                    .child(div().truncate().text_size(pt(11.0)).text_color(palette.secondary()).child(detail)),
            )
    };
    let today = view.totals(&view.combined_days(), 1);
    let mut list = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(pt(3.0))
        .w(pt(210.0))
        .h_full()
        .p(pt(10.0))
        .border_r_1()
        .border_color(palette.primary(0.08))
        .child(
            item(
                "burn-overview".into(),
                icon("flame").size(pt(15.0)).text_color(palette.accent).into_any_element(),
                "Overview",
                format!("{} today", format::money(today.cost_usd, "USD")),
                view.settings.page == Page::Overview,
                false,
            )
            .on_click(cx.listener(|this, _, window, cx| this.run(Act::Burn(BurnAct::Show(Page::Overview)), window, cx))),
        )
        .child(
            div()
                .px(pt(9.0))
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
        let detail = if !enabled {
            "off".to_string()
        } else if !usage.detected && view.generated_at != usage::DISTANT_PAST {
            "not installed".to_string()
        } else if provider.tracks_tokens() {
            format!("{} today", format::tokens(today.tokens.total()))
        } else {
            format!("{} turns today", today.requests)
        };
        let dot = div().flex_none().size(pt(10.0)).rounded_full().bg(tint_of(provider)).into_any_element();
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

fn provider_summary(shell: &Shell, usage: &ProviderUsage, window: i64, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let view = &shell.burn;
    let provider = usage.provider;
    let full = view.totals(&usage.days, window);
    let figure = if !usage.detected {
        "not installed".to_string()
    } else if provider.tracks_tokens() {
        format!("{} · {}", format::tokens(full.tokens.total()), format::money(full.cost_usd, "USD"))
    } else if provider.tracks_cost() {
        format!("{} turns · {}", full.requests, format::money(full.cost_usd, "USD"))
    } else {
        format!("{} turns", full.requests)
    };
    let mut row = div()
        .id(SharedString::from(format!("burn-summary-{}", provider.raw())))
        .flex()
        .flex_col()
        .gap(pt(6.0))
        .w_full()
        .p(pt(8.0))
        .rounded(pt(8.0))
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.05)))
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(8.0))
                .child(div().flex_none().size(pt(9.0)).rounded_full().bg(tint_of(provider)))
                .child(div().font_weight(FontWeight::MEDIUM).child(provider.title()))
                .children(
                    usage
                        .plan_name
                        .clone()
                        .map(|plan| div().text_size(pt(11.0)).text_color(palette.tertiary()).child(format!("{plan} plan"))),
                )
                .child(div().flex_1())
                .child(div().text_size(pt(12.0)).text_color(palette.secondary()).child(figure)),
        );
    for limit in usage.limits.iter().take(3) {
        row = row.child(
            div()
                .flex()
                .items_center()
                .gap(pt(8.0))
                .pl(pt(17.0))
                .text_size(pt(11.5))
                .child(div().flex_none().w(pt(120.0)).truncate().text_color(palette.secondary()).child(limit.label.clone()))
                .child(div().flex_1().child(bar(palette, limit.percent_left() / 100.0, tint_of(provider), 4.0)))
                .child(div().flex_none().w(pt(64.0)).text_right().child(format!("{} left", format::percent(limit.percent_left())))),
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
                        glyph: "flame",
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
                        glyph: "code",
                        tint: palette.blue(),
                        trend: view.trend(&days, |day| day.tokens.total() as f64),
                    },
                ],
            ))
            .child(titled_card(
                palette,
                "Token Billionaire",
                "A billion tokens in one day",
                billionaire(palette, &TokenBillionaire::compute(&days, view.now(), view.calendar), palette.accent, view, false),
            ))
            .child(titled_card(
                palette,
                "Tokens a day",
                &format!("Every provider, last {window} days"),
                chart(palette, &usage::series(&days, window, view.now(), view.calendar), Metric::Tokens, palette.accent, view),
            ));
        let mut providers = div().flex().flex_col().gap(pt(4.0)).w_full();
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
    let toggle = pill_button(
        palette,
        "burn-provider-toggle",
        Some(if enabled { "check" } else { "x" }),
        if enabled { "On" } else { "Off" },
        enabled,
    )
    .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Burn(BurnAct::Enable { provider, enabled: !enabled }), window, cx)))
    .into_any_element();
    let mut body = div().flex().flex_col().gap(pt(16.0)).w_full().px(pt(20.0)).py(pt(16.0));
    if !enabled {
        body = body.child(empty_state(
            palette,
            "x",
            &format!("{} is switched off", provider.title()),
            "Its logs are neither read nor counted. Switch it on to see what it has used.",
            None,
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
            let mut limits = div().flex().flex_col().gap(pt(12.0)).w_full();
            if let Some(problem) = &usage.limits_error {
                limits = limits.child(notice(palette, "warning", problem, palette.orange()));
            }
            for limit in &usage.limits {
                limits = limits.child(limit_gauge(palette, limit, tint, view.now()));
            }
            if let Some(extra) = usage.extra.as_ref().filter(|extra| extra.limit > 0.0) {
                limits = limits.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(pt(5.0))
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .text_size(pt(12.5))
                                .child(div().font_weight(FontWeight::MEDIUM).child("Extra usage"))
                                .child(div().flex_1())
                                .child(div().text_color(palette.secondary()).child(format!(
                                    "{} left of {}",
                                    format::money(extra.remaining(), &extra.currency),
                                    format::money(extra.limit, &extra.currency)
                                ))),
                        )
                        .child(bar(palette, 1.0 - extra.utilization(), tint, 6.0)),
                );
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
                    glyph: "flame",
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
                    glyph: "code",
                    tint: palette.blue(),
                    trend: view.trend(&usage.days, |day| day.tokens.total() as f64),
                },
                Stat {
                    label: format!("Tokens, {window} days"),
                    value: format::tokens(full.tokens.total()),
                    detail: format!("{} out", format::tokens(full.tokens.output)),
                    glyph: "arrow-up",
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
                    glyph: "flame",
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
                    tint: palette.blue(),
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
                    tint: palette.blue(),
                    trend: None,
                },
                Stat {
                    label: "Models".into(),
                    value: full.models.len().to_string(),
                    detail: "seen in the window".into(),
                    glyph: "code",
                    tint: palette.orange(),
                    trend: None,
                },
            ]
        };
        body = body.child(stat_row(palette, stats));
        if let Some(note) = provider.missing_tokens_note() {
            body = body.child(notice(palette, "circle", note, palette.secondary()));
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
                billionaire(palette, &TokenBillionaire::compute(&usage.days, view.now(), view.calendar), tint, view, true),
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
            let mut columns: Vec<(&str, f32)> = vec![("Last active", 110.0), ("Requests", 70.0)];
            if by_tokens {
                columns.push(("Tokens", 80.0));
            }
            if provider.tracks_cost() {
                columns.push(("Cost", 70.0));
            }
            let mut table =
                div().flex().flex_col().gap(pt(7.0)).w_full().text_size(pt(12.5)).child(table_head(palette, "Session", &columns));
            for session in usage.sessions.iter().take(12) {
                let mut row = div().flex().items_center().gap(pt(10.0)).w_full().child(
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
                            110.0,
                        )
                        .text_color(palette.secondary()),
                    )
                    .child(cell(session.requests.to_string(), 70.0));
                if by_tokens {
                    row = row.child(cell(format::tokens(session.tokens.total()), 80.0));
                }
                if provider.tracks_cost() {
                    row = row.child(cell(format::money(session.cost_usd, "USD"), 70.0).text_color(palette.secondary()));
                }
                table = table.child(row);
            }
            body = body.child(titled_card(palette, "Recent sessions", "Newest first", table));
        }
        if !usage.projects.is_empty() {
            let mut columns: Vec<(&str, f32)> = vec![("Sessions", 70.0), ("Requests", 70.0)];
            if by_tokens {
                columns.push(("Tokens", 80.0));
            }
            if provider.tracks_cost() {
                columns.push(("Cost", 70.0));
            }
            let mut table =
                div().flex().flex_col().gap(pt(7.0)).w_full().text_size(pt(12.5)).child(table_head(palette, "Project", &columns));
            for project in usage.projects.iter().take(10) {
                let mut row = div()
                    .flex()
                    .items_center()
                    .gap(pt(10.0))
                    .w_full()
                    .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(project.name.clone()))
                    .child(cell(project.sessions.to_string(), 70.0))
                    .child(cell(project.requests.to_string(), 70.0));
                if by_tokens {
                    row = row.child(cell(format::tokens(project.tokens.total()), 80.0));
                }
                if provider.tracks_cost() {
                    row = row.child(cell(format::money(project.cost_usd, "USD"), 70.0).text_color(palette.secondary()));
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
    use crate::controls::{divider, icon_button};
    use crate::menubar::{click, list, section_label, MenuBarAct};
    use crate::tip::Tipped;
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
            .child(div().flex_none().size(pt(9.0)).rounded_full().bg(tint_of(provider)))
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
    div().flex().size_full().child(sidebar(shell, cx)).child(content)
}

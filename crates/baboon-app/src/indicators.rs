//! What a session's log says about the session as a whole, as two figures that open their own
//! accounts: how full the context is *now* (a ring and a share) and what filling it has cost
//! since the session began (a figure in tokens, or in the money a harness recorded when it
//! keeps no tokens). A pod's figure is the sum over the sessions its worktrees have had.
//!
//! Nothing here reads a file or keeps a timer: the numbers arrive with the sessions from the
//! scan. The sentences are plain functions, so they are tested as text.

use crate::icons::{icon, RING_STEPS};
use crate::page_type::PageType;
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::workbench::sidebar::{provider_mark, provider_tint};
use baboon_core::live::relative;
use baboon_core::panes::Target;
use baboon_core::process::Provider;
use baboon_core::sessions::Session;
use baboon_core::spend::{PodSpend, SessionSpend};
use baboon_core::usage::format::{detailed, exact, money, short};
use baboon_core::usage::TokenRank;
use gpui::{anchored, deferred, div, prelude::*, AnyElement, Context, Div, FontWeight, Hsla, Pixels, Point, SharedString, Stateful};

/// The account on show, and where it was asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct Popover {
    pub position: Point<Pixels>,
    pub about: About,
}

#[derive(Clone, Debug, PartialEq)]
pub enum About {
    Context {
        session: String,
    },
    Spend {
        session: String,
    },
    /// Every session the tab's worktrees have had.
    PodSpend {
        target: Target,
    },
    /// Everything slow the app is doing or has just done, a row each.
    Activity,
    /// What the Pulse Deck's four readings mean.
    Readings,
}

// MARK: The sentences

fn plural(count: i64, one: &str, many: &str) -> String {
    format!("{} {}", exact(count), if count == 1 { one } else { many })
}

pub fn calls(count: i64) -> String {
    plural(count, "call", "calls")
}

pub fn sessions(count: i64) -> String {
    plural(count, "session", "sessions")
}

fn compactions(count: i64) -> String {
    plural(count, "compaction", "compactions")
}

/// The rank a figure holds, once it is worth naming: a billion tokens and up.
pub fn rank(tokens: i64) -> Option<TokenRank> {
    TokenRank::ALL.into_iter().rev().find(|rank| tokens >= rank.threshold()).filter(|rank| *rank >= TokenRank::Billionaire)
}

/// Recorded money with no tokens behind it (Crush): the figure when there are no tokens at all.
fn money_only(spend: &SessionSpend) -> bool {
    let total = spend.total();
    total.tokens.is_empty() && total.tokens_unrecorded
}

pub fn pod_tokens(pod: &PodSpend) -> i64 {
    pod.spend.total().tokens.total()
}

/// What the providers that keep no tokens recorded in money.
pub fn pod_unrecorded_cost(pod: &PodSpend) -> f64 {
    pod.providers.iter().map(|entry| entry.spend.total()).filter(|total| total.tokens_unrecorded).map(|total| total.cost_usd).sum()
}

/// One line about a session's spend.
pub fn spend_summary(session: &Session) -> String {
    let spend = &session.spend;
    let total = spend.total();
    let across = if session.compactions > 0 { format!(", across {}", compactions(session.compactions)) } else { String::new() };
    if money_only(spend) {
        let mut line = format!(
            "{} in {} since this session began, as {} recorded it{across}",
            money(total.cost_usd, "USD"),
            calls(total.requests),
            session.provider.title()
        );
        if spend.subagents.cost_usd > 0.0 {
            line += &format!("; {} of it in subagents", money(spend.subagents.cost_usd, "USD"));
        }
        return line;
    }
    let mut line = format!("{} tokens in {} since this session began{across}", detailed(total.tokens.total()), calls(total.requests));
    if !spend.subagents.is_empty() {
        line += &format!("; {} of it in subagents", short(spend.subagents.tokens.total()));
    }
    match rank(total.tokens.total()) {
        Some(rank) => format!("{}\n{line}", rank.title()),
        None => line,
    }
}

/// One line about a pod's spend: the same sentence its tile carries.
pub fn pod_summary(title: &str, pod: &PodSpend) -> String {
    let tokens = pod_tokens(pod);
    let unrecorded = pod_unrecorded_cost(pod);
    let agents: Vec<String> = pod
        .providers
        .iter()
        .filter(|entry| !entry.spend.is_empty())
        .map(|entry| {
            let total = entry.spend.total();
            let figure =
                if total.tokens.is_empty() && total.tokens_unrecorded { money(total.cost_usd, "USD") } else { short(total.tokens.total()) };
            format!("{} {figure}", entry.provider.title())
        })
        .collect();
    let figure = if tokens == 0 && unrecorded > 0.0 { money(unrecorded, "USD") } else { format!("{} tokens", exact(tokens)) };
    let mut line = format!("{figure} in {} across {} in {title}", calls(pod.spend.total().requests), sessions(pod.sessions));
    if !agents.is_empty() {
        line += &format!("\n{}", agents.join(" · "));
    }
    match rank(tokens) {
        Some(rank) => format!("{}\n{line}", rank.title()),
        None => line,
    }
}

/// "42%", or "≈42%" when the window is assumed from the model rather than reported.
pub fn percent(fraction: f64, assumed: bool) -> String {
    format!("{}{}%", if assumed { "≈" } else { "" }, (fraction * 100.0).round() as i64)
}

/// A part's share of a whole, never rounded down to nothing.
pub fn share(part: i64, whole: i64) -> String {
    if whole <= 0 || part <= 0 {
        return "0%".into();
    }
    let percent = part as f64 / whole as f64 * 100.0;
    if percent < 0.1 {
        "<0.1%".into()
    } else {
        baboon_core::usage::format::percent(percent)
    }
}

/// What the ring and the fold mark say, as lines.
pub fn context_summary(session: &Session, now: f64) -> String {
    let mut parts = Vec::new();
    if session.compactions > 0 {
        let times = if session.compactions == 1 { "once".to_string() } else { format!("{} times", session.compactions) };
        let last = session.last_compaction.map(|at| format!(", last {}", relative(at, now))).unwrap_or_default();
        parts.push(format!("Compacted {times}{last}"));
    }
    if let Some(context) = &session.context {
        match (context.fraction(), context.window) {
            (Some(fraction), Some(window)) => {
                let assumed =
                    if context.window_reported { "" } else { " (the window is assumed from the model; Claude Code does not record it)" };
                parts.push(format!(
                    "Context {} full: {} of {} tokens on the last call{assumed}",
                    percent(fraction, !context.window_reported),
                    short(context.usage.used),
                    short(window)
                ));
            }
            _ => parts.push(format!("Context: {} tokens on the last call", short(context.usage.used))),
        }
    }
    parts.join("\n")
}

/// What a tab's worktrees have spent: every session they have had, running or ended.
pub fn spend_in(shell: &Shell, paths: &[String]) -> PodSpend {
    let snapshot = &shell.snapshot;
    let live = paths.iter().flat_map(|path| snapshot.running.get(path).into_iter().flatten()).filter_map(|item| item.session.as_ref());
    let past = paths.iter().flat_map(|path| snapshot.past.get(path).into_iter().flatten());
    PodSpend::of(live.chain(past).map(|session| (session.provider, &session.spend)))
}

// MARK: The glances

/// How full the window is, as a ring.
pub fn ring(palette: &Palette, fraction: f64, size: f32) -> Div {
    ring_tinted(palette, fraction, size, palette.accent)
}

/// A ring drawn to a fraction in a colour of the caller's.
pub fn ring_tinted(palette: &Palette, fraction: f64, size: f32, tint: gpui::Hsla) -> Div {
    let step = ((fraction.clamp(0.0, 1.0) * RING_STEPS as f64).round() as i64).max(1);
    div()
        .relative()
        .flex_none()
        .size(pt(size))
        .child(icon("ring-track").absolute().top_0().left_0().size(pt(size)).text_color(palette.primary(0.22)))
        .child(icon(&format!("ring-{step}")).absolute().top_0().left_0().size(pt(size)).text_color(tint))
}

const COMPACTION: u32 = 0x30B0C7;

/// How many times a session was compacted, once it has been.
pub fn compaction_mark(session: &Session, size: f32) -> Option<Div> {
    let tint = crate::theme::hex(COMPACTION);
    (session.compactions > 0).then(|| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(2.0))
            .tabular()
            .text_color(tint)
            .child(icon("compact").size(pt(size * 0.8)).text_color(tint))
            .child(div().text_size(pt(size * 0.85)).font_weight(FontWeight::SEMIBOLD).child(session.compactions.to_string()))
    })
}

/// A session's context at a glance: how often it was compacted, and the ring.
pub fn context_glance(palette: &Palette, session: &Session, size: f32) -> Option<Div> {
    let fraction = session.context.as_ref().and_then(|context| context.fraction());
    if session.compactions == 0 && fraction.is_none() {
        return None;
    }
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(5.0))
            .tabular()
            .children(compaction_mark(session, size))
            .children(fraction.map(|fraction| ring(palette, fraction, size))),
    )
}

fn button(palette: &Palette, id: &str) -> Stateful<Div> {
    div()
        .id(SharedString::from(id.to_string()))
        .tabular()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(5.0))
        .h(pt(24.0))
        .px(pt(8.0))
        .rounded(pt(6.0))
        .border_1()
        .border_color(palette.primary(0.13))
        .bg(palette.primary(0.05))
        .hover(|style| style.bg(palette.primary(0.1)))
        .cursor_pointer()
        .text_size(pt(12.0))
        .font_weight(FontWeight::MEDIUM)
}

type Clicked = Box<dyn Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App)>;

fn opens(cx: &mut Context<Shell>, about: About) -> Clicked {
    Box::new(cx.listener(move |this: &mut Shell, _: &gpui::ClickEvent, window, cx| {
        cx.stop_propagation();
        this.run(Act::Popover(Some(Popover { position: window.mouse_position(), about: about.clone() })), window, cx)
    }))
}

/// The context's button at the head of a session's page; nothing while the log says nothing.
pub fn context_button(shell: &Shell, session: &Session, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let palette = &shell.palette;
    let glance = context_glance(palette, session, 13.0)?;
    let figure = match &session.context {
        Some(context) => match context.fraction() {
            Some(fraction) => Some(percent(fraction, !context.window_reported)),
            None => Some(short(context.usage.used)),
        },
        None => None,
    };
    Some(
        button(palette, "context-button")
            .child(glance)
            .children(figure)
            .on_click(opens(cx, About::Context { session: session.id() }))
            .into_any_element(),
    )
}

/// The glyph and the figure of a spend: a pie and a rung of tokens, a crown past a billion, a
/// coin and the money for a harness that keeps no tokens. Nothing when nothing was spent.
fn figure(tokens: i64, unrecorded: f64) -> Option<(&'static str, String)> {
    if tokens > 0 {
        Some((if tokens >= TokenRank::Billionaire.threshold() { "crown" } else { "pie" }, short(tokens)))
    } else if unrecorded > 0.0 {
        Some(("coin", money(unrecorded, "USD")))
    } else {
        None
    }
}

/// The spend's button at the head of a session's page.
pub fn spend_button(shell: &Shell, session: &Session, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let palette = &shell.palette;
    let total = session.spend.total();
    let (glyph, text) = figure(total.tokens.total(), if total.tokens_unrecorded { total.cost_usd } else { 0.0 })?;
    Some(
        button(palette, "spend-button")
            .text_color(palette.accent)
            .child(icon(glyph).size(pt(12.0)).text_color(palette.accent))
            .child(text)
            .on_click(opens(cx, About::Spend { session: session.id() }))
            .into_any_element(),
    )
}

/// A pod's spend in a line of facts: the glyph and the figure, no border.
pub fn spend_label(palette: &Palette, pod: &PodSpend, size: f32) -> Option<Div> {
    let (glyph, text) = figure(pod_tokens(pod), pod_unrecorded_cost(pod))?;
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(4.0))
            .text_size(pt(size))
            .tabular()
            .text_color(palette.accent)
            .child(icon(glyph).size(pt(size - 0.5)).text_color(palette.accent))
            .child(text),
    )
}

/// The same line, opening the pod's account on a click.
pub fn pod_spend_chip(shell: &Shell, target: &Target, pod: &PodSpend, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let label = spend_label(&shell.palette, pod, 12.5)?;
    Some(
        div()
            .id("pod-spend-chip")
            .cursor_pointer()
            .child(label)
            .on_click(opens(cx, About::PodSpend { target: target.clone() }))
            .into_any_element(),
    )
}

// MARK: The accounts

fn section(palette: &Palette, title: impl Into<String>) -> Div {
    div().text_size(pt(11.5)).font_weight(FontWeight::SEMIBOLD).text_color(palette.secondary()).child(title.into())
}

fn quiet(palette: &Palette, text: impl Into<String>) -> Div {
    div().text_size(pt(12.0)).text_color(palette.secondary()).child(text.into())
}

fn who(palette: &Palette, session: &Session, effort: bool) -> Div {
    let mut line = div()
        .flex()
        .items_center()
        .gap(pt(6.0))
        .text_size(pt(12.0))
        .text_color(palette.secondary())
        .child(provider_mark(session.provider, 13.0))
        .child(session.provider.title());
    if let Some(model) = &session.model {
        line = line.child("·").child(div().truncate().font_family(crate::terminal::FONT).child(model.clone()));
    }
    if let Some(level) = session.effort.as_ref().filter(|_| effort) {
        line = line.child("·").child(format!("effort {level}"));
    }
    line
}

/// A capsule filled to a part's share of a whole.
fn bar(palette: &Palette, part: i64, whole: i64, tint: Hsla) -> Div {
    let share = (part as f32 / whole.max(1) as f32).clamp(0.01, 1.0);
    div()
        .w_full()
        .h(pt(5.0))
        .rounded_full()
        .bg(palette.primary(0.12))
        .child(div().h_full().rounded_full().bg(tint).w(gpui::relative(share)))
}

fn spend_account(palette: &Palette, spend: &SessionSpend, session: Option<&Session>, pod: Option<(&str, &PodSpend)>) -> Div {
    let total = spend.total();
    let tokens = total.tokens.total();
    let only_money = money_only(spend);
    let teal = crate::theme::hex(COMPACTION);
    // Every figure in the account keeps its width as it changes.
    let mut out = div().flex().flex_col().gap(pt(14.0)).tabular();

    // Whose it is.
    let mut head = div().flex().flex_col().gap(pt(4.0)).child(div().text_size(pt(14.0)).font_weight(FontWeight::SEMIBOLD).child("Spent"));
    if let Some(session) = session {
        head = head.child(who(palette, session, false));
    }
    if let Some((title, pod)) = pod {
        head = head.child(quiet(palette, format!("{title} · {}", sessions(pod.sessions))));
    }
    out = out.child(head);

    // The figure.
    let since = match session {
        Some(session) if session.compactions > 0 => format!(
            " since the session began, across {} — what the context held before each one was paid for too",
            compactions(session.compactions)
        ),
        Some(_) => " since the session began".to_string(),
        None => ", every session these worktrees have ever had".to_string(),
    };
    let mut headline = div().flex().flex_col().gap(pt(3.0));
    headline = headline.child(if only_money {
        div().text_size(pt(17.0)).font_weight(FontWeight::SEMIBOLD).text_color(palette.accent).child(money(total.cost_usd, "USD"))
    } else {
        div()
            .flex()
            .items_baseline()
            .gap(pt(8.0))
            .child(
                div()
                    .text_size(pt(17.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.accent)
                    .child(format!("{} tokens", short(tokens))),
            )
            .child(quiet(palette, format!("({})", exact(tokens))))
    });
    if let Some(rank) = rank(tokens) {
        headline = headline.child(
            div()
                .flex()
                .items_center()
                .gap(pt(5.0))
                .text_size(pt(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.accent)
                .child(icon("crown").size(pt(13.0)).text_color(palette.accent))
                .child(rank.title()),
        );
    }
    out = out.child(headline.child(quiet(palette, format!("in {}{since}", calls(total.requests)))));

    // What they were.
    let mut made = div().flex().flex_col().gap(pt(7.0)).child(section(palette, "What they were"));
    if only_money {
        made = made.child(quiet(
            palette,
            "Not recorded. Crush keeps what each session cost, but the tokens of each call go only to its telemetry, never to its database.",
        ));
    } else {
        let parts = [
            ("Read from the cache", total.tokens.cache_read, palette.accent.opacity(0.45)),
            ("Written to the cache", total.tokens.cache_write, palette.accent.opacity(0.75)),
            ("Fresh input", total.tokens.input, palette.accent),
            ("Replies", total.tokens.output, teal),
        ];
        let mut stacked = div().flex().w_full().h(pt(7.0)).rounded_full().overflow_hidden().bg(palette.primary(0.12));
        for (_, part, tint) in parts.iter().filter(|(_, part, _)| *part > 0) {
            stacked = stacked.child(div().h_full().bg(*tint).w(gpui::relative((*part as f32 / tokens.max(1) as f32).max(0.004))));
        }
        made = made.child(stacked);
        for (title, part, tint) in parts.into_iter().filter(|(_, part, _)| *part > 0) {
            made = made.child(
                div()
                    .flex()
                    .items_center()
                    .gap(pt(6.0))
                    .text_size(pt(12.0))
                    .child(div().size(pt(7.0)).flex_none().rounded_full().bg(tint))
                    .child(title)
                    .child(div().flex_1())
                    .child(short(part))
                    .child(div().w(pt(52.0)).flex_none().flex().justify_end().text_color(palette.secondary()).child(share(part, tokens))),
            );
        }
        if total.tokens.reasoning > 0 {
            made = made.child(quiet(palette, format!("{} of the replies was thinking.", exact(total.tokens.reasoning))));
        }
    }
    out = out.child(made);

    // Which agent, for a pod.
    if let Some((_, pod)) = pod {
        let whole = pod_tokens(pod);
        let mut agents = div().flex().flex_col().gap(pt(7.0)).child(section(palette, "Which agent"));
        for entry in pod.providers.iter().filter(|entry| !entry.spend.is_empty()) {
            let spent = entry.spend.total();
            let figure =
                if spent.tokens.is_empty() && spent.tokens_unrecorded { money(spent.cost_usd, "USD") } else { short(spent.tokens.total()) };
            agents = agents.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(pt(3.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(pt(6.0))
                            .text_size(pt(12.0))
                            .child(provider_mark(entry.provider, 13.0))
                            .child(entry.provider.title())
                            .child(div().text_color(palette.tertiary()).child(format!("· {}", sessions(entry.sessions))))
                            .child(div().flex_1())
                            .child(div().text_color(palette.secondary()).child(figure)),
                    )
                    .child(bar(palette, spent.tokens.total(), whole, provider_tint(entry.provider))),
            );
        }
        for entry in pod.providers.iter().filter(|entry| entry.spend.is_empty()) {
            let why = if entry.provider.tracks_tokens() { "nothing recorded yet." } else { "no token counts in its logs." };
            agents = agents.child(quiet(palette, format!("{}: {}, {why}", entry.provider.title(), sessions(entry.sessions))));
        }
        out = out.child(agents);
    }

    // Beside the conversation, for a session.
    if session.is_some() && (!spend.subagents.is_empty() || !spend.carried.is_empty()) {
        let mut beside = div().flex().flex_col().gap(pt(4.0)).child(section(palette, "Beside the conversation"));
        if !spend.subagents.is_empty() {
            let spent = if spend.subagents.tokens.is_empty() && spend.subagents.tokens_unrecorded {
                money(spend.subagents.cost_usd, "USD")
            } else {
                format!("{} tokens", exact(spend.subagents.tokens.total()))
            };
            beside = beside.child(div().text_size(pt(12.0)).child(format!(
                "Subagents this session ran spent {spent} in {}, counted in the total above.",
                calls(spend.subagents.requests)
            )));
        }
        if !spend.carried.is_empty() {
            beside = beside.child(quiet(
                palette,
                format!(
                    "{} tokens came with the history this session was resumed from. They are not counted here: they were spent, and counted, under the session it continues.",
                    exact(spend.carried.tokens.total())
                ),
            ));
        }
        out = out.child(beside);
    }

    // What it would have cost.
    out.child(if only_money {
        div().flex().flex_col().gap(pt(4.0)).child(section(palette, "As Crush recorded it")).child(quiet(
            palette,
            "The cost Crush adds up as it goes, at the rates of its own model catalog, sub-agents included. A flat-rate plan's calls, and calls whose usage the provider did not report, add nothing to it.",
        ))
    } else {
        let mut note = if total.unpriced {
            "What the API would have charged for these tokens. A model in here has no published price, so the figure is a floor. On a subscription this work is covered by the plan.".to_string()
        } else {
            "What the API would have charged for these tokens. On a subscription this work is covered by the plan; the figure is for comparing one piece of work with another.".to_string()
        };
        if total.tokens_unrecorded {
            note += " It includes what Crush recorded for its sessions, whose tokens it does not keep.";
        }
        div()
            .flex()
            .flex_col()
            .gap(pt(4.0))
            .child(section(palette, "At list rates"))
            .child(div().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).child(if total.cost_usd > 0.0 {
                money(total.cost_usd, "USD")
            } else {
                "Not priced".to_string()
            }))
            .child(quiet(palette, note))
    })
}

fn context_account(palette: &Palette, session: &Session, turns: Option<&[baboon_core::conversation::Turn]>, now: f64) -> Div {
    let provider = session.provider;
    let mut out = div().flex().flex_col().gap(pt(14.0)).tabular().child(
        div()
            .flex()
            .flex_col()
            .gap(pt(4.0))
            .child(div().text_size(pt(14.0)).font_weight(FontWeight::SEMIBOLD).child("Context"))
            .child(who(palette, session, true)),
    );
    match &session.context {
        None => {
            out = out.child(quiet(
                palette,
                format!("{} has not reported the context yet: it is written with the first reply.", provider.title()),
            ));
        }
        Some(context) => {
            let usage = &context.usage;
            // The window.
            let mut facts = div().flex().flex_col().gap(pt(3.0)).min_w_0();
            match context.window {
                Some(window) => {
                    facts = facts
                        .child(
                            div()
                                .text_size(pt(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("{} of {} tokens", exact(usage.used), exact(window))),
                        )
                        .child(quiet(palette, format!("{} free", exact((window - usage.used).max(0)))))
                        .child(quiet(
                            palette,
                            if provider == Provider::Crush {
                                "The window from Crush's model catalog, the one it compacts against; the share is counted as Crush's own header counts it, the last call's prompt and its reply together.".to_string()
                            } else if context.window_reported {
                                format!("The window as {} reports it.", provider.title())
                            } else {
                                format!(
                                    "Claude Code does not record the window; {} is assumed for this model, so the share is approximate.",
                                    short(window)
                                )
                            },
                        ));
                }
                None => {
                    facts = facts
                        .child(
                            div()
                                .text_size(pt(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("{} tokens on the last call", exact(usage.used))),
                        )
                        .child(quiet(palette, "The window is not known for this model."));
                }
            }
            out = out.child(
                div()
                    .flex()
                    .items_center()
                    .gap(pt(14.0))
                    .children(context.fraction().map(|fraction| {
                        div()
                            .relative()
                            .flex_none()
                            .size(pt(52.0))
                            .child(div().absolute().top_0().left_0().child(ring(palette, fraction, 52.0)))
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .size_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(pt(12.0))
                                    .font_weight(FontWeight::BOLD)
                                    .child(percent(fraction, !context.window_reported)),
                            )
                    }))
                    .child(facts),
            );
            // The last call.
            let when = usage.at.map(|at| format!(" · {}", relative(at, now))).unwrap_or_default();
            let mut last = div().flex().flex_col().gap(pt(7.0)).child(section(palette, format!("The last call{when}")));
            let rows = [
                ("Read from the cache", usage.cached, palette.accent.opacity(0.5)),
                ("Written to the cache", usage.cache_creation, palette.accent.opacity(0.75)),
                (if provider == Provider::Crush { "Prompt" } else { "Fresh input" }, usage.input, palette.accent),
            ];
            for (title, part, tint) in rows.into_iter().filter(|(_, part, _)| *part > 0) {
                last = last.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(pt(3.0))
                        .child(
                            div()
                                .flex()
                                .text_size(pt(12.0))
                                .child(title)
                                .child(div().flex_1())
                                .child(div().text_color(palette.secondary()).child(exact(part))),
                        )
                        .child(bar(palette, part, usage.used, tint)),
                );
            }
            let thinking = if usage.thinking > 0 { format!(" · {} thinking", exact(usage.thinking)) } else { String::new() };
            last = last.child(
                div()
                    .flex()
                    .text_size(pt(12.0))
                    .child("Reply")
                    .child(div().flex_1())
                    .child(div().text_color(palette.secondary()).child(format!("{}{thinking}", exact(usage.output)))),
            );
            out = out.child(last);
            if let Some(totals) = &context.totals {
                let reasoning = if totals.reasoning > 0 { format!(" ({} reasoning)", exact(totals.reasoning)) } else { String::new() };
                out = out.child(div().flex().flex_col().gap(pt(4.0)).child(section(palette, "This session so far")).child(
                    div().text_size(pt(12.0)).child(format!(
                        "{} input ({} from the cache) · {} output{reasoning} · {} in all",
                        exact(totals.input),
                        exact(totals.cached),
                        exact(totals.output),
                        exact(totals.total)
                    )),
                ));
            }
        }
    }
    // Compactions.
    let mut folded = div().flex().flex_col().gap(pt(4.0)).child(section(palette, "Compactions"));
    if session.compactions == 0 {
        folded = folded.child(quiet(
            palette,
            if provider == Provider::Droid {
                "Droid does not record compactions in its log.".to_string()
            } else {
                format!(
                    "None yet. When the context nears the window, {} summarises the conversation and carries on from the summary.",
                    provider.title()
                )
            },
        ));
    } else {
        let tint = crate::theme::hex(COMPACTION);
        let times = if session.compactions == 1 { "Once".to_string() } else { format!("{} times", session.compactions) };
        let last = session.last_compaction.map(|at| format!(", last {}", relative(at, now))).unwrap_or_default();
        folded = folded.child(
            div()
                .flex()
                .items_center()
                .gap(pt(6.0))
                .text_size(pt(12.0))
                .child(icon("compact").size(pt(13.0)).text_color(tint))
                .child(format!("{times}{last}")),
        );
        if let Some(record) = &session.last_compaction_record {
            if let (Some(before), Some(after)) = (record.before, record.after) {
                let how = match record.trigger.as_deref() {
                    Some("auto") => ", automatic,",
                    Some("manual") => ", asked for,",
                    _ => "",
                };
                let dropped = record.dropped_so_far.map(|dropped| format!("; {} dropped in all", exact(dropped))).unwrap_or_default();
                folded = folded
                    .child(quiet(palette, format!("The last one{how} folded {} tokens into {}{dropped}.", exact(before), exact(after))));
            }
        }
    }
    out = out.child(folded);
    // What the conversation holds, when its page has been read: since the last compaction,
    // or in all of it.
    if let Some((after, sentence)) = turns.and_then(baboon_core::conversation::counts_since_compaction) {
        out = out.child(
            div()
                .flex()
                .flex_col()
                .gap(pt(4.0))
                .child(section(palette, if after { "Since the last compaction" } else { "In this conversation" }))
                .child(div().text_size(pt(12.0)).child(sentence)),
        );
    }
    out
}

/// What a row of the Activity list says under its bar: the step under way, or how it ended.
pub fn activity_detail(progress: &baboon_core::operations::Progress) -> String {
    let total = progress.steps.len();
    if progress.is_finished {
        let failed = progress.steps.iter().filter(|step| step.is_failed()).count();
        if progress.cancel_requested {
            return format!("Aborted · {} of {total} steps done", total - failed);
        }
        return if failed > 0 { format!("{failed} of {total} steps failed") } else { format!("All {total} steps done") };
    }
    match progress.current_step() {
        Some((index, step)) => format!("Step {} of {total} · {}", index + 1, step.title),
        None => "Starting…".to_string(),
    }
}

/// The Activity list: newest first, each operation with its bar, the step it is on, and
/// Show, then Abort while it runs or Clear once it is over. It scrolls past `tallest`.
pub(crate) fn activity_list(shell: &Shell, tallest: f32, cx: &mut Context<Shell>) -> Div {
    use crate::sheets::SheetAct;
    use crate::tip::Tipped;
    let palette = &shell.palette;
    let operations = shell.operations.list();
    let shown = shell.operations.shown_id();
    let mut head =
        div().flex().items_center().child(div().flex_1().text_size(pt(14.0)).font_weight(FontWeight::SEMIBOLD).child("Activity"));
    if operations.iter().any(|progress| progress.is_finished && Some(progress.id) != shown) {
        head = head.child(
            div()
                .id("activity-clear-finished")
                .cursor_pointer()
                .text_size(pt(12.0))
                .text_color(palette.accent)
                .child("Clear Finished")
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::Sheet(SheetAct::ClearFinished), window, cx))),
        );
    }
    let mut out = div().flex().flex_col().gap(pt(8.0)).tabular().child(head);
    if operations.is_empty() {
        return out.child(quiet(palette, "Nothing is running.".to_string()));
    }
    let mut rows = div().id("activity-rows").flex().flex_col().gap(pt(8.0)).max_h(pt(tallest)).overflow_y_scroll();
    for progress in operations.iter().rev() {
        let id = progress.id;
        let tint = if progress.cancel_requested {
            palette.orange()
        } else if progress.has_failures() {
            palette.red()
        } else if progress.is_finished {
            palette.green()
        } else {
            palette.accent
        };
        let glyph = if !progress.is_finished {
            ring_tinted(palette, progress.fraction(), 13.0, tint).into_any_element()
        } else {
            let name = if progress.cancel_requested {
                "minus-circle"
            } else if progress.has_failures() {
                "x-circle"
            } else {
                "check-circle"
            };
            icon(name).size(pt(14.0)).flex_none().text_color(tint).into_any_element()
        };
        let small = |key: &'static str, title: &'static str, enabled: bool| {
            div()
                .id(SharedString::from(format!("activity-{key}-{id}")))
                .flex_none()
                .px(pt(8.0))
                .h(pt(20.0))
                .flex()
                .items_center()
                .rounded(pt(5.0))
                .border_1()
                .border_color(palette.primary(0.16))
                .text_size(pt(11.0))
                .when(enabled, |this| this.cursor_pointer().hover(|style| style.bg(palette.primary(0.08))))
                .when(!enabled, |this| this.opacity(0.45))
                .child(title)
        };
        let mut buttons = div().flex().flex_none().items_center().gap(pt(6.0)).child(
            small("show", "Show", true).tip(palette, "Show the operation's steps and their logs").on_click(cx.listener(
                move |this, _, window, cx| {
                    this.run(Act::Popover(None), window, cx);
                    this.run(Act::Sheet(SheetAct::ShowOperation(id)), window, cx);
                },
            )),
        );
        buttons = buttons.child(if progress.is_finished {
            small("clear", "Clear", true)
                .tip(palette, "Remove it from this list")
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Sheet(SheetAct::Clear(id)), window, cx)))
        } else {
            let able = !progress.cancel_requested;
            small("abort", "Abort", able)
                .text_color(palette.red())
                .tip(palette, "Stop at the next step and cancel the command under way. What is already done stays done.")
                .on_click(cx.listener(move |this, _, window, cx| {
                    if able {
                        this.run(Act::Sheet(SheetAct::Abort(id)), window, cx);
                    }
                }))
        });
        rows = rows.child(
            div()
                .flex()
                .flex_col()
                .gap(pt(6.0))
                .p(pt(10.0))
                .rounded(pt(8.0))
                .bg(palette.primary(0.04))
                .border_1()
                .border_color(palette.primary(0.1))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(pt(8.0))
                        .child(glyph)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().truncate().text_size(pt(12.5)).font_weight(FontWeight::SEMIBOLD).child(progress.headline()))
                                .child(
                                    div().truncate().text_size(pt(11.0)).text_color(palette.secondary()).child(progress.subject.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(pt(10.5))
                                .text_color(palette.tertiary())
                                .child(baboon_core::time::local_short_time(progress.started)),
                        ),
                )
                .child(
                    div()
                        .h(pt(4.0))
                        .w_full()
                        .rounded_full()
                        .bg(palette.primary(0.12))
                        .child(div().h_full().rounded_full().bg(tint).w(gpui::relative(progress.fraction().clamp(0.0, 1.0) as f32))),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(pt(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(pt(11.0))
                                .text_color(palette.secondary())
                                .child(activity_detail(progress)),
                        )
                        .child(buttons),
                ),
        );
    }
    out = out.child(rows);
    out
}

/// A session by its id, wherever in the window's picture it is: running or ended.
fn session_named<'a>(shell: &'a Shell, id: &str) -> Option<&'a Session> {
    let snapshot = &shell.snapshot;
    snapshot
        .running
        .values()
        .flatten()
        .filter_map(|item| item.session.as_ref())
        .chain(snapshot.past.values().flatten())
        .find(|session| session.id() == id)
}

pub fn overlay(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let popover = shell.popover.as_ref()?;
    let palette = &shell.palette;
    let now = shell.snapshot.minute as f64 * 60.0;
    let body = match &popover.about {
        About::Activity => activity_list(shell, 360.0, cx),
        About::Readings => crate::pulse::readings_guide(palette),
        About::Context { session } => {
            let turns = shell.talks.get(session).map(|talk| talk.read.turns.as_slice());
            context_account(palette, session_named(shell, session)?, turns, now)
        }
        About::Spend { session } => {
            let session = session_named(shell, session)?;
            spend_account(palette, &session.spend, Some(session), None)
        }
        About::PodSpend { target } => {
            let paths: Vec<String> =
                crate::workbench::worktrees(&shell.snapshot, target).into_iter().map(|worktree| worktree.path).collect();
            let pod = spend_in(shell, &paths);
            let title = shell.tab_title(target);
            spend_account(palette, &pod.spend, None, Some((&title, &pod)))
        }
    };
    let ground = if palette.dark { crate::theme::hex(0x262626) } else { crate::theme::hex(0xFDFDFD) };
    let card = div()
        .id("popover")
        .occlude()
        .w(pt(380.0))
        .p(pt(18.0))
        .rounded(pt(11.0))
        .bg(ground)
        .border_1()
        .border_color(palette.primary(0.14))
        .shadow_lg()
        .text_size(pt(13.0))
        .text_color(palette.text())
        .on_mouse_down_out(cx.listener(|this, _, window, cx| this.run(Act::Popover(None), window, cx)))
        .child(body);
    Some(deferred(anchored().position(popover.position).snap_to_window().child(card)).with_priority(9).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    use baboon_core::pricing::Tokens;
    use baboon_core::spend::{ContextUsage, SessionContext, SpendShare};

    fn spent(tokens: i64, requests: i64) -> SpendShare {
        SpendShare { tokens: Tokens { input: tokens, ..Default::default() }, requests, cost_usd: 1.5, ..Default::default() }
    }

    #[test]
    fn a_sessions_spend_is_said_in_tokens_or_in_the_money_a_harness_recorded() {
        let mut session = Session::bare(Provider::ClaudeCode, "s1", "/p");
        session.spend.own = spent(319_000, 12);
        session.spend.subagents = spent(1_000, 1);
        session.compactions = 2;
        assert_eq!(
            spend_summary(&session),
            "320k (320,000) tokens in 13 calls since this session began, across 2 compactions; 1.0k of it in subagents"
        );
        // Past a billion the rank is named first.
        session.spend.own = spent(1_500_000_000, 1);
        assert!(spend_summary(&session).starts_with("Token Billionaire\n"));
        // Crush keeps money and no tokens.
        let mut crush = Session::bare(Provider::Crush, "s2", "/p");
        crush.spend.own = SpendShare { requests: 1, cost_usd: 0.42, tokens_unrecorded: true, ..Default::default() };
        assert_eq!(spend_summary(&crush), "$0.420 in 1 call since this session began, as Crush recorded it");
    }

    #[test]
    fn a_pods_spend_adds_its_sessions_and_names_each_agent() {
        let (a, b) = (
            SessionSpend { own: spent(2_000_000, 5), ..Default::default() },
            SessionSpend { own: spent(500_000, 2), ..Default::default() },
        );
        let crush = SessionSpend {
            own: SpendShare { requests: 3, cost_usd: 2.0, tokens_unrecorded: true, ..Default::default() },
            ..Default::default()
        };
        let pod = PodSpend::of([(Provider::ClaudeCode, &a), (Provider::Codex, &b), (Provider::Crush, &crush)]);
        assert_eq!(pod_tokens(&pod), 2_500_000);
        assert_eq!(pod_unrecorded_cost(&pod), 2.0);
        assert_eq!(
            pod_summary("Fix login", &pod),
            "2,500,000 tokens in 10 calls across 3 sessions in Fix login\nCodex 500k · Claude Code 2.0M · Crush $2.00"
        );
        assert_eq!(figure(pod_tokens(&pod), 2.0), Some(("pie", "2.5M".to_string())));
        assert_eq!(figure(0, 2.0), Some(("coin", "$2.00".to_string())));
        assert_eq!(figure(2_000_000_000, 0.0), Some(("crown", "2.0B".to_string())));
        assert_eq!(figure(0, 0.0), None);
    }

    #[test]
    fn the_context_says_how_full_and_whether_the_window_is_assumed() {
        let mut session = Session::bare(Provider::ClaudeCode, "s1", "/p");
        assert_eq!(context_summary(&session, 0.0), "");
        let usage = ContextUsage { used: 84_000, input: 4_000, cached: 80_000, cache_creation: 0, output: 900, thinking: 0, at: None };
        session.context = Some(SessionContext { usage, window: Some(200_000), window_reported: false, totals: None });
        session.compactions = 1;
        session.last_compaction = Some(1_000.0);
        assert_eq!(
            context_summary(&session, 1_000.0 + 300.0),
            "Compacted once, last 5m ago\nContext ≈42% full: 84k of 200k tokens on the last call (the window is assumed from the model; Claude Code does not record it)"
        );
        assert_eq!(percent(0.416, false), "42%");
        assert_eq!((share(1, 10_000), share(0, 5), share(1, 4)), ("<0.1%".into(), "0%".into(), "25%".into()));
    }

    #[test]
    fn a_rank_is_named_only_from_a_billion() {
        assert_eq!(rank(999_999_999), None);
        assert_eq!(rank(1_000_000_000), Some(TokenRank::Billionaire));
        assert_eq!(rank(25_000_000_000), Some(TokenRank::Decabillionaire));
    }
}

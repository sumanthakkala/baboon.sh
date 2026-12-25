//! The small marks a pod tile, a repository's row and a worktree's card share: the pull
//! request opened from its branch, the agent that has locked it, whether its windows are
//! open, and whether it is open as a tab of the strip.

use crate::icons::icon;
use crate::menu::MenuItem;
use crate::page_type::PageType;
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::github::{PullRequest, PullRequestState};
use baboon_core::locks::LockState;
use baboon_core::panes::Target;
use baboon_core::windows::WindowState;
use gpui::{div, prelude::*, Context, Div, FontWeight, Hsla, MouseButton, SharedString, Stateful};

/// The colour a pull request is shown in everywhere: the review outcome, never the checks.
pub fn pull_tint(palette: &Palette, pr: &PullRequest) -> Hsla {
    match pr.state {
        PullRequestState::Merged => palette.purple(),
        PullRequestState::Closed => palette.secondary(),
        PullRequestState::Open => match pr.review_decision.as_deref() {
            Some("APPROVED") => palette.green(),
            Some("CHANGES_REQUESTED") => palette.red(),
            Some("REVIEW_REQUIRED") if !pr.is_draft => palette.orange(),
            _ if pr.is_draft => palette.secondary(),
            _ => palette.blue(),
        },
    }
}

pub fn pull_glyph(pr: &PullRequest) -> &'static str {
    if pr.state == PullRequestState::Merged {
        "merge"
    } else {
        "pull-request"
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PullStyle {
    /// A line of its own under a row: as wide as there is room, cut short when there is not.
    Line,
    /// A chip beside a title.
    Chip,
    /// The number alone.
    Compact,
}

/// The number, the review outcome in words, then the details: draft, CI with its tick,
/// conflicts, comments. One run, in the badge's colour, the tick in its own.
fn pull_facts(palette: &Palette, pr: &PullRequest, compact: bool, small: bool) -> Div {
    let tint = pull_tint(palette, pr);
    let (text, detail) = if small { (11.0, 10.0) } else { (12.0, 10.0) };
    let mut row = div()
        .flex()
        .items_center()
        .gap(pt(6.0))
        .min_w_0()
        .text_size(pt(text))
        .text_color(tint)
        .font_weight(FontWeight::SEMIBOLD)
        .tabular()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(3.0))
                .child(icon(pull_glyph(pr)).size(pt(detail)).text_color(tint))
                .child(format!("#{}", pr.number)),
        );
    if compact {
        return row;
    }
    row = row.child(div().truncate().child(pr.headline()));
    if pr.shows_draft_tag() {
        row = row.child(div().flex_none().text_size(pt(detail)).font_weight(FontWeight::NORMAL).child("draft"));
    }
    if let Some(checks) = pr.checks.as_ref().filter(|checks| checks.total > 0) {
        let (glyph, tick) = if checks.failed > 0 {
            ("x", palette.red())
        } else if checks.pending > 0 {
            ("clock", palette.orange())
        } else {
            ("check", palette.green())
        };
        row = row.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(2.0))
                .text_size(pt(detail))
                .child("CI")
                .child(icon(glyph).size(pt(detail - 1.0)).text_color(tick))
                .child(div().font_weight(FontWeight::NORMAL).child(format!("{}/{}", checks.passed, checks.total))),
        );
    }
    if pr.has_conflicts() {
        row = row.child(icon("warning").flex_none().size(pt(detail)).text_color(palette.orange()));
    }
    if pr.comments > 0 {
        row = row.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(2.0))
                .text_size(pt(detail))
                .font_weight(FontWeight::NORMAL)
                .child(icon("bubble").size(pt(detail)).text_color(tint))
                .child(pr.comments.to_string()),
        );
    }
    row
}

fn pull_tip(pr: &PullRequest, action: &str) -> String {
    format!("#{} {}\n{}\n{action}", pr.number, pr.title, pr.summary())
}

/// A worktree's pull request as a button: a click opens it on GitHub, a right-click copies.
pub fn pull_badge(
    shell: &Shell,
    id: impl Into<SharedString>,
    pr: &PullRequest,
    style: PullStyle,
    cx: &mut Context<Shell>,
) -> Stateful<Div> {
    let palette = &shell.palette;
    let tint = pull_tint(palette, pr);
    let (url, menu) = (pr.url.clone(), pr.clone());
    div()
        .id(id.into())
        .flex()
        .items_center()
        .min_w_0()
        .overflow_hidden()
        // The number always shows; the words after it are what give way when room is short.
        .map(|this| match style {
            PullStyle::Line => this.max_w_full(),
            PullStyle::Chip => this,
            PullStyle::Compact => this.flex_none(),
        })
        .map(|this| match style {
            PullStyle::Line => this.px(pt(9.0)).py(pt(5.0)).rounded(pt(7.0)),
            PullStyle::Chip => this.px(pt(9.0)).py(pt(4.0)).rounded(pt(12.0)),
            PullStyle::Compact => this.px(pt(7.0)).py(pt(2.0)).rounded_full(),
        })
        .cursor_pointer()
        .bg(tint.opacity(0.15))
        .hover(move |hover| hover.bg(tint.opacity(0.28)))
        .active(move |pressed| pressed.bg(tint.opacity(0.38)))
        .child(pull_facts(palette, pr, style == PullStyle::Compact, style == PullStyle::Compact))
        .tip(palette, pull_tip(pr, "Click to open on GitHub · right-click to copy"))
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.run(Act::OpenUrl(url.clone()), window, cx)
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                let named = format!("#{} {}", menu.number, menu.title);
                let items = vec![
                    MenuItem::action("Copy Link", Act::CopyText(menu.url.clone())),
                    MenuItem::action(format!("Copy “{named}”"), Act::CopyText(named.clone())),
                    MenuItem::action("Copy Link as Markdown", Act::CopyText(format!("[{named}]({})", menu.url))),
                    MenuItem::Separator,
                    MenuItem::action("Open on GitHub", Act::OpenUrl(menu.url.clone())),
                ];
                this.open_menu(window.mouse_position(), items, cx);
            }),
        )
}

/// The same facts as a small capsule that is part of a row rather than a button of its own.
pub fn pull_pill(palette: &Palette, pr: &PullRequest) -> Div {
    let tint = pull_tint(palette, pr);
    div()
        .tabular()
        .flex()
        .items_center()
        .min_w_0()
        .max_w_full()
        .overflow_hidden()
        .px(pt(7.0))
        .py(pt(2.0))
        .rounded_full()
        .bg(tint.opacity(0.14))
        .child(pull_facts(palette, pr, false, true))
}

/// The tooltip of a worktree's lock; `None` where there is no lock.
pub fn ownership_words(lock: &LockState, now: f64) -> Option<String> {
    let (owner, verdict) = match lock {
        LockState::Unlocked => return None,
        LockState::Held(owner) => (owner, "Two agents writing in one worktree overwrite each other."),
        LockState::Stale(owner) => (owner, "That agent has exited, so the lock can be removed."),
    };
    let mut first = format!("Locked by {}", owner.display_tool());
    if let Some(started) = owner.started {
        first.push_str(&format!(" {}", baboon_core::live::relative(started as f64, now)));
    }
    Some(format!("{first}\n{verdict}"))
}

/// The padlock beside a worktree an agent has locked: orange while the agent runs, faint once
/// it has exited.
pub fn ownership(palette: &Palette, id: impl Into<SharedString>, lock: Option<&LockState>, now: f64) -> Option<Stateful<Div>> {
    let lock = lock?;
    let words = ownership_words(lock, now)?;
    let tint = if lock.is_held() { palette.orange() } else { palette.tertiary() };
    Some(div().id(id.into()).flex().flex_none().items_center().child(icon("lock").size(pt(10.5)).text_color(tint)).tip(palette, words))
}

/// A worktree's windows at a glance: a dot, green when one is up, orange when all are minimized.
pub fn window_dot(palette: &Palette, id: impl Into<SharedString>, state: Option<&WindowState>, readable: bool) -> Option<Stateful<Div>> {
    let state = state.filter(|state| readable && state.is_open())?;
    let (tint, words) = if state.all_minimized() { (palette.orange(), "Minimized") } else { (palette.green(), "Open") };
    Some(div().id(id.into()).flex_none().size(pt(6.0)).rounded_full().bg(tint).tip(palette, words))
}

/// The windows of several worktrees as one: a pod's.
pub fn windows_of<'a>(windows: &std::collections::HashMap<String, WindowState>, paths: impl IntoIterator<Item = &'a str>) -> WindowState {
    paths
        .into_iter()
        .filter_map(|path| windows.get(path))
        .fold(WindowState::default(), |all, one| WindowState { open: all.open + one.open, minimized: all.minimized + one.minimized })
}

/// The window dots' size and the room between them. A row that lines its buttons up keeps
/// `WINDOW_DOTS` for them whether they show or not.
const WINDOW_DOT: f32 = 30.0;
const WINDOW_DOT_GAP: f32 = 8.0;
pub const WINDOW_DOTS: f32 = WINDOW_DOT * 2.0 + WINDOW_DOT_GAP;

/// The words for the windows of a pod whose worktrees have these states: nothing with none
/// open, how many while only some are, else whether they are up or down.
pub fn windows_words(states: &[Option<&WindowState>]) -> Option<String> {
    let open: Vec<&WindowState> = states.iter().flatten().copied().filter(|state| state.is_open()).collect();
    if open.is_empty() {
        None
    } else if open.len() < states.len() {
        Some(format!("{} of {} open", open.len(), states.len()))
    } else if open.iter().all(|state| state.all_minimized()) {
        Some("Minimized".into())
    } else {
        Some("Open".into())
    }
}

/// A pod's windows at a glance, under its dots.
pub fn pod_windows(palette: &Palette, states: &[Option<&WindowState>], readable: bool) -> Option<Div> {
    let words = windows_words(states).filter(|_| readable)?;
    let down = states.iter().flatten().filter(|state| state.is_open()).all(|state| state.all_minimized());
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(5.0))
            .text_size(pt(10.0))
            .text_color(palette.secondary())
            .child(div().size(pt(8.0)).rounded_full().bg(if down { palette.orange() } else { palette.green() }))
            .child(words),
    )
}

/// Close / minimize or restore / open for the Cursor windows of `paths`, as the window's own
/// three dots: red closes, yellow minimizes (green restores when all are down), and with no
/// window a green dot opens one. With windows up the dots stay; with none the one dot shows
/// only under the pointer, over the element grouped as `group`.
pub fn window_controls(shell: &Shell, id: &str, group: SharedString, paths: &[String], state: WindowState, cx: &mut Context<Shell>) -> Div {
    use crate::pod_menu::PodAct;
    use baboon_server::api::WindowsMove;
    let palette = &shell.palette;
    let dot = |name: &str, tint: gpui::Hsla, glyph: &'static str, help: &'static str, act: Act, cx: &mut Context<Shell>| {
        div()
            .id(SharedString::from(format!("{id}-{name}")))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(pt(WINDOW_DOT))
            .rounded_full()
            .bg(tint.opacity(0.9))
            .border(gpui::px(0.5))
            .border_color(gpui::black().opacity(0.15))
            .cursor_pointer()
            .hover(move |style| style.bg(tint))
            .child(icon(glyph).size(pt(12.0)).text_color(gpui::black().opacity(0.65)))
            .tip(palette, help)
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.run(act.clone(), window, cx)
            }))
    };
    let (red, yellow, green) = (gpui::rgb(0xff5f57).into(), gpui::rgb(0xffbd2e).into(), gpui::rgb(0x29c740).into());
    let windows = |what| Act::Pod(PodAct::Windows { paths: paths.to_vec(), what });
    let row = div().flex().flex_none().items_center().gap(pt(WINDOW_DOT_GAP));
    if state.is_open() {
        row.child(dot("close", red, "x", "Close the Cursor windows", windows(WindowsMove::Close), cx)).child(if state.all_minimized() {
            dot("restore", green, "expand", "Restore windows", windows(WindowsMove::Restore), cx)
        } else {
            dot("minimize", yellow, "minus", "Minimize windows", windows(WindowsMove::Minimize), cx)
        })
    } else {
        row.opacity(0.0).group_hover(group, |style| style.opacity(1.0)).child(dot(
            "open",
            green,
            "play",
            "Open in Cursor",
            Act::OpenInCursor(paths.to_vec()),
            cx,
        ))
    }
}

/// The same, with the word beside the dot.
pub fn window_badge(palette: &Palette, state: Option<&WindowState>, readable: bool) -> Option<Div> {
    let state = state.filter(|state| readable && state.is_open())?;
    let (tint, words) = if state.all_minimized() { (palette.orange(), "Minimized") } else { (palette.green(), "Open") };
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(5.0))
            .text_size(pt(12.0))
            .text_color(palette.secondary())
            .child(div().size(pt(8.0)).rounded_full().bg(tint))
            .child(words),
    )
}

/// Says a pod or worktree is open as a tab in the strip across the top of the window: a place
/// to get back to with a click, which is what this badge is.
pub fn tab_badge(shell: &Shell, id: impl Into<SharedString>, target: &Target, cx: &mut Context<Shell>) -> Option<Stateful<Div>> {
    if !shell.selection.open.contains(target) {
        return None;
    }
    let palette = &shell.palette;
    let target = target.clone();
    Some(
        div()
            .id(id.into())
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(4.0))
            .px(pt(7.0))
            .py(pt(2.0))
            .rounded_full()
            .cursor_pointer()
            .bg(palette.accent.opacity(0.14))
            .border_1()
            .border_color(palette.accent.opacity(0.35))
            .text_size(pt(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(palette.accent)
            .child(icon("tab").size(pt(9.5)).text_color(palette.accent))
            .child("Tab")
            .tip(palette, "Open as a tab in the strip across the top\nClick to switch to it.")
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.run(Act::SelectTab(target.clone()), window, cx)
            })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use baboon_core::locks::Ownership;

    #[test]
    fn a_pods_windows_are_counted_until_every_worktree_has_one() {
        let up = WindowState { open: 1, minimized: 0 };
        let down = WindowState { open: 2, minimized: 2 };
        let none = WindowState::default();
        assert_eq!(windows_words(&[None, Some(&none)]), None);
        assert_eq!(windows_words(&[Some(&up), None]).as_deref(), Some("1 of 2 open"));
        assert_eq!(windows_words(&[Some(&up), Some(&down)]).as_deref(), Some("Open"));
        assert_eq!(windows_words(&[Some(&down), Some(&down)]).as_deref(), Some("Minimized"));
    }

    #[test]
    fn a_lock_names_its_agent_its_age_and_whether_it_still_counts() {
        let codex = Ownership { tool: Some("Codex".into()), started: Some(4_000), ..Ownership::default() };
        let words = |lock: LockState| ownership_words(&lock, 4_300.0);
        assert_eq!(words(LockState::Unlocked), None);
        assert_eq!(
            words(LockState::Held(codex.clone())).as_deref(),
            Some("Locked by Codex 5m ago\nTwo agents writing in one worktree overwrite each other.")
        );
        assert_eq!(
            words(LockState::Stale(codex)).as_deref(),
            Some("Locked by Codex 5m ago\nThat agent has exited, so the lock can be removed.")
        );
        // A file that names neither the agent nor a time.
        assert!(words(LockState::Held(Ownership::default())).unwrap().starts_with("Locked by an unnamed agent\n"));
    }
}

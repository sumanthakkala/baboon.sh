//! The Overview page: the pod at a glance, a card per repository with what is changed in it,
//! what runs there, and the buttons that start something.
//!
//! Every card in a row is as tall as the row's tallest (the grid stretches them), so each
//! card's action row sits on the bottom edge, in the same place across the row.

use super::sidebar::{live_glyph, provider_mark, server_chip};
use crate::app_icons::{app_button, OpensIn};
use crate::controls::{icon_button, pill_button};
use crate::icons::icon;
use crate::shell::{Act, Shell};
use crate::theme::{hex, pt, Palette};
use crate::tip::Tipped;
use baboon_core::changes::ChangeScope;
use baboon_core::live::{LiveItem, Origin};
use baboon_core::models::Worktree;
use baboon_core::panes::Page;
use gpui::{div, prelude::*, AnyElement, Context, Div, FontWeight, Hsla, MouseButton, SharedString, Stateful};

const CARD_MINIMUM: f64 = 430.0;
const SPACING: f64 = 16.0;
const CARD_MAXIMUM: f32 = 600.0;

const HOW_IT_WORKS: &str = "Agent sessions are read from the logs Claude Code, Codex and Droid keep, and from the database Crush keeps in each project, wherever they were started. A session that is not running can be continued in a terminal inside Baboon.sh, in your terminal app, or in Cursor — always the CLI’s own interactive program, so it bills to your subscription as usual. Closing a terminal here ends what runs in it; the session stays in Past Sessions to continue later. Shells and servers are read from the process table; output of shells opened elsewhere cannot be shown, but a shell opened here shows everything.";

/// A titled part of a card: a small head with a count, then its rows.
fn section(palette: &Palette, title: &str, glyph: &'static str, count: Option<usize>, rows: Vec<AnyElement>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(pt(4.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(5.0))
                .text_size(pt(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.secondary())
                .child(icon(glyph).size(pt(12.0)).text_color(palette.secondary()))
                .child(title.to_string())
                .children(count.filter(|count| *count > 0).map(|count| div().font_weight(FontWeight::MEDIUM).child(count.to_string()))),
        )
        .children(rows)
}

/// A row of a card that goes somewhere.
fn link(palette: &Palette, id: String, title: String, glyph: &'static str, tint: Hsla) -> Stateful<Div> {
    div()
        .id(SharedString::from(id))
        .flex()
        .items_center()
        .gap(pt(8.0))
        .h(pt(28.0))
        .px(pt(6.0))
        .rounded(pt(7.0))
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.07)))
        .child(div().flex().flex_none().items_center().justify_center().w(pt(18.0)).child(icon(glyph).size(pt(13.0)).text_color(tint)))
        .child(div().flex_1().min_w_0().truncate().child(title))
        .child(icon("chevron-right").size(pt(12.0)).text_color(palette.secondary()))
}

/// A button of a card's foot that starts something: whose it is first, then its name. Nothing
/// round it until the pointer is there, so a page of cards is not a page of boxes.
fn start(palette: &Palette, id: String, lead: AnyElement, title: &str) -> Stateful<Div> {
    div()
        .id(SharedString::from(id))
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(6.0))
        .h(pt(26.0))
        .px(pt(8.0))
        .rounded(pt(7.0))
        .text_size(pt(12.5))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.09)))
        .child(lead)
        .child(title.to_string())
}

/// A folder as it is said to a person: the home folder as a tilde.
fn abbreviated(path: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && path.starts_with(&home) => format!("~{}", &path[home.len()..]),
        _ => path.to_string(),
    }
}

fn running_row(shell: &Shell, id: String, item: &LiveItem, now: f64, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let title = match item.title() {
        title if title.is_empty() => "Untitled session".to_string(),
        title => title,
    };
    let mut line = div()
        .id(SharedString::from(id))
        .flex()
        .items_center()
        .gap(pt(8.0))
        .h(pt(38.0))
        .px(pt(6.0))
        .rounded(pt(7.0))
        .hover(|style| style.bg(palette.primary(0.07)))
        .child(div().flex().flex_none().items_center().justify_center().w(pt(18.0)).child(live_glyph(palette, &shell.motion, item, 13.0)))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().truncate().font_weight(FontWeight::MEDIUM).child(title))
                .child(div().truncate().text_size(pt(11.5)).text_color(palette.secondary()).child(item.subtitle(now))),
        )
        .children(item.session.as_ref().and_then(|session| crate::indicators::context_glance(palette, session, 13.0)))
        .children(item.servers.iter().take(3).map(|server| server_chip(palette, "overview", server.port, cx)))
        .children((item.servers.len() > 3).then(|| super::sidebar::more_ports(palette, item.servers.len() - 3)));
    if let Some(page) = item.primary_page_preferring(shell.snapshot.prefs.terminal_first) {
        line = line
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Open { page: page.clone(), beside: false }, window, cx)));
    }
    line.into_any_element()
}

fn card(shell: &Shell, index: usize, worktree: &Worktree, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let snapshot = &shell.snapshot;
    let now = snapshot.minute as f64 * 60.0;
    let tint = hex(baboon_core::overview::tint(index));
    let path = worktree.path.clone();
    let status = snapshot.statuses.get(&path);
    let running = snapshot.running.get(&path).map(Vec::as_slice).unwrap_or(&[]);
    let pulls = snapshot.pulls.get(&path).map(Vec::as_slice).unwrap_or(&[]);
    let (lock, windows) = (snapshot.locks.get(&path), snapshot.windows.get(&path));

    // Head band: the worktree's colour, its name, its badges.
    let glyph = if worktree.is_main {
        "home"
    } else if worktree.is_repository {
        "box"
    } else {
        "folder"
    };
    let head = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(8.0))
        .px(pt(14.0))
        .py(pt(10.0))
        // The card's own corners, less its border: a band does not clip to the card it is in.
        .rounded_t(pt(11.0))
        .bg(tint.opacity(0.16))
        .border_b_1()
        .border_color(palette.primary(0.1))
        .child(div().flex_none().w(pt(4.0)).h(pt(18.0)).rounded(pt(2.0)).bg(tint))
        .child(icon(glyph).size(pt(14.0)).text_color(tint))
        .child(
            // The name holds its place; a pull request's words give way first.
            div()
                .flex_none()
                .max_w(gpui::relative(0.5))
                .truncate()
                .text_size(pt(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(worktree.repo_name.clone()),
        )
        .when(worktree.is_main, |this| this.child(div().flex_none().text_color(palette.secondary()).child("main checkout")))
        .child(div().flex_1())
        .children(
            pulls.first().map(|pr| crate::badges::pull_badge(shell, format!("card-{index}-pull"), pr, crate::badges::PullStyle::Chip, cx)),
        )
        .children(pulls.first().map(|pr| {
            let url = pr.url.clone();
            icon_button(palette, SharedString::from(format!("card-{index}-pull-link")), "link", 13.0)
                .tip(palette, "Copy the pull request’s link")
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::CopyText(url.clone()), window, cx)))
        }))
        // A second pull request from the same branch, by number; rare.
        .children(pulls.iter().enumerate().skip(1).map(|(extra, pr)| {
            crate::badges::pull_badge(shell, format!("card-{index}-pull-{extra}"), pr, crate::badges::PullStyle::Compact, cx)
        }))
        .children(crate::badges::ownership(palette, format!("card-{index}-lock"), lock, now))
        .children(crate::badges::window_badge(palette, windows, snapshot.windows_readable));

    let mut body = div().flex().flex_col().gap(pt(12.0)).p(pt(14.0));

    // What this worktree is: its branch (or, for a folder git does not own, where it is),
    // then what every agent that ever worked here has spent, then its status.
    let what = if worktree.is_repository {
        worktree.branch.clone().unwrap_or_else(|| {
            if worktree.head.is_empty() {
                "no branch".to_string()
            } else {
                format!("detached @ {}", worktree.head.chars().take(8).collect::<String>())
            }
        })
    } else {
        abbreviated(&path)
    };
    body = body.child(
        div()
            .flex()
            .items_center()
            .gap(pt(8.0))
            .child(icon(if worktree.is_repository { "branch" } else { "folder" }).size(pt(13.0)).text_color(palette.secondary()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(crate::terminal::FONT)
                    .text_size(pt(11.5))
                    .text_color(palette.secondary())
                    .child(what),
            )
            .children(crate::indicators::spend_label(palette, &crate::indicators::spend_in(shell, std::slice::from_ref(&path)), 11.5))
            .child(status_line(shell, status)),
    );
    if let Some(line) = status.and_then(baboon_core::overview::commits_line) {
        let base = status.and_then(|status| status.base.clone()).unwrap_or_else(|| "the base".into());
        body = body.child(
            div()
                .id(SharedString::from(format!("card-{index}-commits")))
                .flex()
                .items_center()
                .gap(pt(5.0))
                .text_size(pt(11.5))
                .text_color(palette.purple())
                .child(icon("branch").size(pt(13.0)).text_color(palette.purple()))
                .child(line)
                .tip(palette, format!("Committed on this branch and not in {base} yet. The Commit Graph lists them.")),
        );
    }
    // Left on another branch than the pod's (an agent, or a checkout by hand): say so, and offer
    // the one switch that fits a pod — back to its own branch — only when nothing uncommitted
    // and no session at work would be caught by it.
    if let Some((branch, safe)) = snapshot.branch_away.get(&path) {
        let (at, safe) = (path.clone(), *safe);
        let help = if safe {
            format!("git checkout {branch} in this worktree")
        } else {
            "Only with a clean working tree and no agent at work here; commit or stash first, or let the session finish".to_string()
        };
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(pt(8.0))
                .p(pt(8.0))
                .rounded(pt(8.0))
                .bg(palette.orange().opacity(0.08))
                .child(icon("warning").size(pt(13.0)).text_color(palette.orange()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(pt(11.5))
                        .text_color(palette.secondary())
                        .child(format!("The pod’s branch is {branch}")),
                )
                .child(
                    pill_button(palette, SharedString::from(format!("card-{index}-back")), None, format!("Back to {branch}"), false)
                        .h(pt(22.0))
                        .text_size(pt(11.5))
                        .when(!safe, |this| this.opacity(0.45))
                        .when(safe, |this| {
                            this.on_click(cx.listener(move |this, _, window, cx| this.run(Act::ReturnToPodBranch(at.clone()), window, cx)))
                        })
                        .tip(palette, help),
                ),
        );
    }
    // A pod an agent here spun off: it is a pod of its own on the Pods page, and this is the
    // thread back to it.
    if let Some(made) = snapshot.spinoffs.get(&path) {
        let rows = made
            .iter()
            .enumerate()
            .map(|(row, (project, slug, name))| {
                let (project, slug) = (*project, slug.clone());
                link(palette, format!("card-{index}-spinoff-{row}"), name.clone(), "grid", palette.accent)
                    .on_click(cx.listener(move |this, _, window, cx| this.run(Act::OpenPod { project, slug: slug.clone() }, window, cx)))
                    .into_any_element()
            })
            .collect();
        body = body.child(section(palette, "Worktrees an agent here made", "arrow-down", Some(made.len()), rows));
    }
    if worktree.is_repository {
        let working: &[baboon_core::changes::ChangedFile] = shell
            .changes
            .get(&path)
            .and_then(|changes| changes.list.as_ref())
            .filter(|list| list.scope == ChangeScope::Working)
            .map(|list| list.files.as_slice())
            .unwrap_or(&[]);
        let (changes, graph) = (Page::changes(&path), Page::graph(&path));
        let rows = vec![
            link(palette, format!("card-{index}-changes"), baboon_core::overview::changes_line(status, working), "diff", palette.orange())
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Open { page: changes.clone(), beside: false }, window, cx)))
                .into_any_element(),
            link(palette, format!("card-{index}-graph"), "Commit graph".into(), "graph", palette.purple())
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Open { page: graph.clone(), beside: false }, window, cx)))
                .into_any_element(),
        ];
        body = body.child(section(palette, "Changes", "diff", status.map(|status| status.changed_files as usize), rows));
    }
    if running.is_empty() {
        let place = if worktree.is_repository { "in this worktree" } else { "here" };
        body = body.child(section(
            palette,
            "Running",
            "bolt",
            None,
            vec![div()
                .text_color(palette.secondary())
                .child(format!("Nothing running {place}. Start an agent or a shell below."))
                .into_any_element()],
        ));
    }
    for (origin, title, glyph) in
        [(Origin::Baboon, "Running in Baboon.sh", "terminal"), (Origin::Elsewhere, "Running elsewhere on this Mac", "window")]
    {
        // Rows are numbered across both lists, as the list itself is.
        let rows: Vec<AnyElement> = running
            .iter()
            .enumerate()
            .filter(|(_, item)| item.origin == origin)
            .map(|(row, item)| running_row(shell, format!("card-{index}-item-{row}"), item, now, cx))
            .collect();
        if !rows.is_empty() {
            body = body.child(section(palette, &baboon_core::say::said(title), glyph, Some(rows.len()), rows));
        }
    }

    // The ways in, the same on every card: start here, open elsewhere.
    let mut foot = div().flex().flex_none().flex_wrap().items_center().gap(pt(4.0)).px(pt(8.0)).pb(pt(10.0));
    // Each agent the settings enable, as its own button: nothing asks which one first.
    for provider in snapshot.providers.iter().copied() {
        let at = path.clone();
        foot = foot.child(
            start(
                palette,
                format!("card-{index}-start-{}", provider.raw()),
                provider_mark(provider, 15.0).into_any_element(),
                provider.title(),
            )
            .tip(palette, format!("Start a fresh {} session in {}\nIn a terminal inside Baboon.sh", provider.title(), worktree.repo_name))
            .on_click(cx.listener(move |this, _, window, cx| this.run(Act::StartAgent { path: at.clone(), provider }, window, cx))),
        );
    }
    let (at, in_cursor, in_terminal, in_finder) = (path.clone(), path.clone(), path.clone(), path.clone());
    foot = foot
        .child(
            start(
                palette,
                format!("card-{index}-terminal"),
                icon("terminal").size(pt(15.0)).text_color(palette.accent).into_any_element(),
                "Terminal",
            )
            .tip(palette, format!("Open a shell in {}, inside Baboon.sh", worktree.repo_name))
            .on_click(cx.listener(move |this, _, window, cx| this.run(Act::NewTerminal { path: at.clone() }, window, cx))),
        )
        .child(div().flex_1())
        .child(
            app_button(shell, format!("card-{index}-cursor"), OpensIn::Cursor, 27.0)
                .cursor_pointer()
                .hover(|style| style.bg(palette.primary(0.1)))
                .tip(palette, format!("Open {} in Cursor", worktree.repo_name))
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::OpenInCursor(vec![in_cursor.clone()]), window, cx))),
        )
        .child(
            app_button(shell, format!("card-{index}-terminal-app"), OpensIn::Terminal, 27.0)
                .cursor_pointer()
                .hover(|style| style.bg(palette.primary(0.1)))
                .tip(palette, format!("Open a terminal window in {}", worktree.repo_name))
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::OpenInTerminal(vec![in_terminal.clone()]), window, cx))),
        )
        .child(
            icon_button(palette, SharedString::from(format!("card-{index}-finder")), "folder", 15.0)
                .tip(palette, "Reveal in Finder")
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::RevealInFinder(in_finder.clone()), window, cx))),
        );

    // The same list the sidebar's repository head carries, so the card answers a right-click
    // the way its row does — the Finder included.
    let menu_of = worktree.clone();
    div()
        .id(SharedString::from(format!("card-{index}")))
        .flex()
        .flex_col()
        .min_h(pt(190.0))
        .overflow_hidden()
        .rounded(pt(12.0))
        .bg(palette.surface)
        .border_1()
        .border_color(tint.opacity(0.35))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, window, cx| {
                let items = crate::pod_menu::worktree(this, &menu_of);
                this.open_menu(window.mouse_position(), items, cx);
                cx.stop_propagation();
            }),
        )
        .child(head)
        .child(body)
        .child(div().flex_1())
        .child(foot)
        .into_any_element()
}

pub fn page(shell: &Shell, worktrees: &[Worktree], width: f32, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let columns = baboon_core::pods_page::columns(width as f64 - 40.0, CARD_MINIMUM, SPACING).min(worktrees.len().max(1));
    // Columns widen to fill the room, but only so far: a lone card is not a banner.
    let widest = columns as f32 * CARD_MAXIMUM + (columns as f32 - 1.0) * SPACING as f32;
    let mut grid = div().grid().grid_cols(columns as u16).gap(pt(SPACING as f32)).w_full().max_w(pt(widest));
    for (index, worktree) in worktrees.iter().enumerate() {
        grid = grid.child(card(shell, index, worktree, cx));
    }
    // Shut until asked: worth reading once, and worth nothing on the four hundredth visit.
    let open = shell.overview_note;
    let note = div()
        .flex()
        .flex_col()
        .gap(pt(4.0))
        .pt(pt(8.0))
        .child(
            div()
                .id("overview-how")
                .flex()
                .items_center()
                .gap(pt(5.0))
                .text_size(pt(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.secondary())
                .cursor_pointer()
                .child(icon("info").size(pt(13.0)).text_color(palette.secondary()))
                .child("How this works")
                .child(icon(if open { "chevron-down" } else { "chevron-right" }).size(pt(9.0)).text_color(palette.secondary()))
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::OverviewNote, window, cx))),
        )
        .when(open, |this| this.child(div().text_size(pt(11.5)).text_color(palette.tertiary()).child(HOW_IT_WORKS)));

    div()
        .id("overview-scroll")
        .size_full()
        .overflow_y_scroll()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(pt(16.0))
                .p(pt(20.0))
                .children(crate::pods::accessibility_banner(shell, cx))
                .child(grid)
                .when(worktrees.is_empty(), |this| {
                    this.child(crate::controls::empty_state(
                        palette,
                        "warning",
                        "Worktrees not found",
                        "This pod's folders are not on disk any more. Refresh looks again.",
                        None,
                    ))
                })
                .child(note),
        )
        .into_any_element()
}

fn status_line(shell: &Shell, status: Option<&baboon_core::models::WorktreeStatus>) -> Div {
    let palette = &shell.palette;
    let mut row = div().flex().flex_none().items_center().gap(pt(6.0)).text_size(pt(12.0));
    let Some(status) = status else { return row };
    if status.changed_files > 0 {
        row = row.child(
            div()
                .id("card-changed")
                .flex()
                .items_center()
                .gap(pt(4.0))
                .text_color(palette.orange())
                .child(icon("pencil").size(pt(13.0)).text_color(palette.orange()))
                .child(status.changed_files.to_string())
                .tip(palette, format!("{} uncommitted change{}", status.changed_files, if status.changed_files == 1 { "" } else { "s" })),
        );
    }
    if status.ahead > 0 {
        row = row.child(div().text_color(palette.secondary()).child(format!("↑{}", status.ahead)));
    }
    if status.behind > 0 {
        row = row.child(div().text_color(palette.secondary()).child(format!("↓{}", status.behind)));
    }
    if status.changed_files == 0 && status.ahead == 0 && status.behind == 0 && status.commits_on_branch == 0 {
        row = row.child(icon("check-circle").size(pt(13.0)).text_color(palette.green().opacity(0.8)));
    }
    row
}

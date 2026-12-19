//! The Overview page: the pod at a glance, a card per repository with what is changed in it,
//! what runs there, and the buttons that start something.

use super::sidebar::{live_glyph, provider_mark, server_chip};
use crate::controls::{card, pill_button};
use crate::icons::icon;
use crate::shell::{Act, Shell};
use crate::theme::pt;
use crate::tip::Tipped;
use baboon_core::models::Worktree;
use baboon_core::panes::{Page, Target};
use gpui::{div, prelude::*, AnyElement, Context, Div, FontWeight, SharedString};

const CARD_MINIMUM: f64 = 330.0;
const SPACING: f64 = 14.0;

pub fn page(shell: &Shell, target: &Target, worktrees: &[Worktree], width: f32, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let snapshot = &shell.snapshot;
    let now = snapshot.minute as f64 * 60.0;
    let live = snapshot.live_summary(worktrees.iter().map(|worktree| worktree.path.as_str()));
    let columns = baboon_core::pods_page::columns(width as f64 - 40.0, CARD_MINIMUM, SPACING).min(worktrees.len().max(1));

    // What every session these worktrees have had has spent, beside what runs now.
    let paths: Vec<String> = worktrees.iter().map(|worktree| worktree.path.clone()).collect();
    let spent = crate::indicators::spend_in(shell, &paths);
    let head = div()
        .flex()
        .flex_col()
        .gap(pt(4.0))
        .child(div().text_size(pt(20.0)).font_weight(FontWeight::BOLD).child(shell.tab_title(target)))
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(10.0))
                .child(div().text_size(pt(12.5)).text_color(palette.secondary()).child(live.summary().unwrap_or_else(|| {
                    {
                        // A space's folders need not be git's; say what they are.
                        let folders = worktrees.iter().any(|worktree| !worktree.is_repository);
                        let (one, many) = if folders { ("folder", "folders") } else { ("repository", "repositories") };
                        format!("{} {} · nothing running", worktrees.len(), if worktrees.len() == 1 { one } else { many })
                    }
                })))
                .children(crate::indicators::pod_spend_chip(shell, target, &spent, cx)),
        );

    let mut grid = div().grid().grid_cols(columns as u16).gap(pt(SPACING as f32)).w_full();
    for (index, worktree) in worktrees.iter().enumerate() {
        let path = worktree.path.clone();
        let status = snapshot.statuses.get(&path);
        let running = snapshot.running.get(&path).map(Vec::as_slice).unwrap_or(&[]);
        let pulls = snapshot.pulls.get(&path).map(Vec::as_slice).unwrap_or(&[]);
        let (lock, windows) = (snapshot.locks.get(&path), snapshot.windows.get(&path));

        let mut body = div().flex().flex_col().gap(pt(4.0));
        if running.is_empty() {
            body = body.child(div().text_size(pt(12.0)).text_color(palette.tertiary()).child("Nothing running here"));
        }
        for (row, item) in running.iter().enumerate() {
            let title = match item.title() {
                title if title.is_empty() => "Untitled session".to_string(),
                title => title,
            };
            let mut line = div()
                .id(SharedString::from(format!("card-{index}-item-{row}")))
                .flex()
                .items_center()
                .gap(pt(8.0))
                .h(pt(38.0))
                .px(pt(6.0))
                .rounded(pt(7.0))
                .hover(|style| style.bg(palette.primary(0.07)))
                .child(div().flex().flex_none().items_center().justify_center().w(pt(18.0)).child(live_glyph(palette, item, 13.0)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().font_weight(FontWeight::MEDIUM).child(title))
                        .child(div().truncate().text_size(pt(11.5)).text_color(palette.secondary()).child(item.subtitle(now))),
                )
                .children(item.servers.iter().take(3).map(|server| server_chip(palette, server.port)));
            if let Some(page) = item.primary_page() {
                line = line.cursor_pointer().on_click(
                    cx.listener(move |this, _, window, cx| this.run(Act::Open { page: page.clone(), beside: false }, window, cx)),
                );
            }
            body = body.child(line);
        }

        let changes = Page::changes(&path);
        let mut foot = div().flex().flex_wrap().items_center().gap(pt(6.0));
        // Each agent the settings enable, as its own button: nothing asks which one first.
        for provider in shell.snapshot.providers.iter().copied() {
            let at = path.clone();
            foot = foot.child(
                pill_button(palette, SharedString::from(format!("card-{index}-start-{}", provider.raw())), None, provider.title(), false)
                    .child(provider_mark(provider, 13.0))
                    .tip(
                        palette,
                        format!("Start a fresh {} session in {}\nIn a terminal inside Baboon.sh", provider.title(), worktree.repo_name),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| this.run(Act::StartAgent { path: at.clone(), provider }, window, cx))),
            );
        }
        let at = path.clone();
        foot = foot
            .child(
                pill_button(palette, SharedString::from(format!("card-{index}-terminal")), Some("terminal"), "Terminal", false)
                    .on_click(cx.listener(move |this, _, window, cx| this.run(Act::NewTerminal { path: at.clone() }, window, cx))),
            )
            .child(div().flex_1())
            .child(pill_button(palette, SharedString::from(format!("card-{index}-changes")), Some("brush"), "Changes", false).on_click(
                cx.listener(move |this, _, window, cx| this.run(Act::Open { page: changes.clone(), beside: false }, window, cx)),
            ));

        grid = grid.child(
            card(palette, 14.0)
                .flex()
                .flex_col()
                .gap(pt(10.0))
                .p(pt(14.0))
                .min_h(pt(190.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(pt(8.0))
                        .child(icon("box").size(pt(14.0)).text_color(palette.accent))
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
                        .child(div().flex_1())
                        .children(pulls.first().map(|pr| {
                            crate::badges::pull_badge(shell, format!("card-{index}-pull"), pr, crate::badges::PullStyle::Chip, cx)
                        }))
                        // A second pull request from the same branch, by number; rare.
                        .children(pulls.iter().enumerate().skip(1).map(|(extra, pr)| {
                            crate::badges::pull_badge(
                                shell,
                                format!("card-{index}-pull-{extra}"),
                                pr,
                                crate::badges::PullStyle::Compact,
                                cx,
                            )
                        }))
                        .children(crate::badges::ownership(palette, format!("card-{index}-lock"), lock, now))
                        .children(crate::badges::window_badge(palette, windows, snapshot.windows_readable))
                        .child(status_line(shell, status)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(pt(5.0))
                        .text_color(palette.secondary())
                        .child(icon("branch").size(pt(11.0)).text_color(palette.secondary()))
                        .child(
                            div().truncate().font_family("Menlo").text_size(pt(11.5)).child(
                                worktree
                                    .branch
                                    .clone()
                                    .unwrap_or_else(|| if worktree.is_repository { "detached HEAD" } else { "folder" }.into()),
                            ),
                        ),
                )
                .child(crate::controls::divider(palette))
                .child(body)
                .child(div().flex_1())
                .child(foot),
        );
    }

    div()
        .id("overview-scroll")
        .size_full()
        .overflow_y_scroll()
        .child(div().flex().flex_col().gap(pt(18.0)).p(pt(20.0)).child(head).child(grid).when(worktrees.is_empty(), |this| {
            this.child(crate::controls::empty_state(
                palette,
                "warning",
                "Worktrees not found",
                "This pod's folders are not on disk any more. Refresh looks again.",
                None,
            ))
        }))
        .into_any_element()
}

fn status_line(shell: &Shell, status: Option<&baboon_core::models::WorktreeStatus>) -> Div {
    let palette = &shell.palette;
    let mut row = div().flex().flex_none().items_center().gap(pt(6.0)).text_size(pt(12.0));
    let Some(status) = status else { return row };
    if status.changed_files > 0 {
        row = row.child(div().text_color(palette.orange()).child(format!("{} changed", status.changed_files)));
    }
    if status.commits_on_branch > 0 {
        row = row.child(div().text_color(palette.purple()).child(format!("{} on branch", status.commits_on_branch)));
    }
    if status.ahead > 0 {
        row = row.child(div().text_color(palette.secondary()).child(format!("↑{}", status.ahead)));
    }
    if status.behind > 0 {
        row = row.child(div().text_color(palette.secondary()).child(format!("↓{}", status.behind)));
    }
    if status.changed_files == 0 && status.ahead == 0 && status.behind == 0 && status.commits_on_branch == 0 {
        row = row.child(icon("check").size(pt(11.0)).text_color(palette.green().opacity(0.8)));
    }
    row
}

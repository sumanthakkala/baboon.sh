//! A pod's Workbench: on the left what the pod holds, repository by repository; on the right
//! the panes, each an editor group of tabs.

pub mod header;
pub mod overview;
pub mod panes;
pub mod sidebar;

use crate::shell::Shell;
use crate::store::Snapshot;
use crate::theme::pt;
use baboon_core::live::LiveItem;
use baboon_core::models::Worktree;
use baboon_core::panes::{Page, Target};
use gpui::{div, prelude::*, Context, Div, Window};

/// The worktrees a tab is about: a pod's members, or the one folder.
pub fn worktrees(snapshot: &Snapshot, target: &Target) -> Vec<Worktree> {
    match target {
        Target::Pod { project_id, slug } => snapshot
            .groups
            .iter()
            .filter(|group| group.project.id == *project_id)
            .flat_map(|group| &group.pods)
            .find(|pod| pod.slug == *slug)
            .map(|pod| pod.members.iter().map(|member| member.worktree.clone()).collect())
            .unwrap_or_default(),
        Target::Worktree { path } => snapshot.worktrees.get(path).cloned().into_iter().collect(),
        Target::Space { id } => {
            snapshot.spaces.iter().find(|(space, _)| space.id == *id).map(|(_, folders)| folders.clone()).unwrap_or_default()
        }
    }
}

/// The running thing a page is a face of, wherever in the tab it runs.
pub fn live_item<'a>(snapshot: &'a Snapshot, worktrees: &[Worktree], page: &Page) -> Option<&'a LiveItem> {
    // Document pages are most pages, and none of them is anything running.
    if !matches!(page, Page::Agent { .. } | Page::Terminal { .. } | Page::Process { .. } | Page::Output { .. }) {
        return None;
    }
    worktrees.iter().filter_map(|worktree| snapshot.running.get(&worktree.path)).flatten().find(|item| item.face_for(page).is_some())
}

/// What a page is called on its tab.
pub fn page_title(snapshot: &Snapshot, worktrees: &[Worktree], page: &Page) -> String {
    page.title(|page| match page {
        Page::Agent { id } => live_item(snapshot, worktrees, page).map(LiveItem::title).or_else(|| {
            worktrees
                .iter()
                .filter_map(|worktree| snapshot.past.get(&worktree.path))
                .flatten()
                .find(|session| session.id() == *id)
                .map(|session| session.title.clone())
        }),
        _ => live_item(snapshot, worktrees, page).map(LiveItem::title),
    })
}

/// A tab's page in an area `width` by `height` points: the whole window's content, or one of
/// its columns.
pub fn page(shell: &Shell, target: &Target, width: f32, height: f32, window: &mut Window, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let worktrees = worktrees(&shell.snapshot, target);
    let head = header::header(shell, target, &worktrees, width, cx);
    let total = width;
    let sidebar_width = shell.split_width(crate::splits::Split::Workbench, total);
    let width = width - sidebar_width - 1.0;
    let height = height - header::HEIGHT - 1.0;
    let body = div()
        .flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(sidebar::sidebar(shell, target, &worktrees, sidebar_width, cx))
        .child(crate::splits::divider(shell, crate::splits::Split::Workbench, total, cx))
        .child(div().relative().flex_1().min_w_0().h_full().child(panes::tree(
            shell,
            target,
            &worktrees,
            width.max(200.0),
            height.max(120.0),
            window,
            cx,
        )));
    div()
        .flex()
        .flex_col()
        .size_full()
        .child(head)
        .child(div().flex_none().h(gpui::px(1.0)).w_full().bg(palette.primary(0.12)))
        .child(body)
        .text_size(pt(13.0))
}

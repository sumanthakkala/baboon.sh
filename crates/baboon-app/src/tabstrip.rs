//! The strip under the top bar: **All** (the main pages), then a tab per pod or worktree
//! opened in the Workbench, from any project. It is drawn as a tab bar: a shallow well with a
//! rule along its foot, the tab showing cut out of it with the accent along its top.

use crate::columns::DraggedTab;
use crate::icons::icon;
use crate::menu::MenuItem;
use crate::shell::{Act, Shell};
use crate::theme::pt;
use crate::tip::Tipped;
use baboon_core::panes::Target;
use gpui::{div, prelude::*, px, Context, Div, FontWeight, MouseButton, SharedString};

pub const HEIGHT: f32 = 32.0;

pub fn strip(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let well = palette.primary(if palette.dark { 0.05 } else { 0.045 });
    let rule = palette.primary(0.12);
    let active = shell.selection.workbench.clone();

    let tab = |id: SharedString, glyph: &'static str, title: String, selected: bool, dashed: bool| {
        let ink = if selected { palette.text() } else { palette.secondary() };
        div()
            .id(id)
            .group("tab")
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(6.0))
            .h_full()
            .pl(pt(12.0))
            .pr(pt(8.0))
            .max_w(pt(260.0))
            .text_size(pt(12.5))
            .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
            .text_color(ink)
            .cursor_pointer()
            .rounded_t(pt(7.0))
            .when(selected, |this| {
                // Cut out of the well: no ground of its own, a hairline round its shoulders, the
                // accent along its top, and the rule stops at its sides.
                this.border_l_1()
                    .border_r_1()
                    .border_color(rule)
                    .child(div().absolute().top_0().left_0().right_0().h(px(2.0)).rounded_t(pt(7.0)).bg(palette.accent))
            })
            .when(!selected, |this| this.bg(well).border_b_1().border_color(rule).hover(|style| style.bg(palette.primary(0.1))))
            .when(dashed, |this| this.border_dashed())
            .child(icon(glyph).size(pt(12.0)).text_color(if selected { palette.accent } else { ink }))
            .child(div().truncate().child(title))
    };

    let mut row = div().flex().flex_none().w_full().h(pt(HEIGHT)).child(div().w(pt(8.0)).h_full().bg(well).border_b_1().border_color(rule));
    row = row.child(
        tab("tab-all".into(), "grid", "All".into(), active.is_none(), false)
            .pr(pt(12.0))
            .on_click(cx.listener(|this, _, window, cx| this.run(Act::ShowAll, window, cx))),
    );
    let dropping = shell.tab_drop.filter(|_| cx.has_active_drag());
    let count = shell.selection.open.len();
    let label = std::rc::Rc::new(crate::pane_drag::label(palette));
    // A tab dragged along the strip: before a tab over its leading half, after it over the other.
    let hears = |element: gpui::Stateful<Div>, index: Option<usize>, cx: &mut Context<Shell>| {
        element
            .on_drag_move::<DraggedTab>(cx.listener(move |this, event: &gpui::DragMoveEvent<DraggedTab>, _, cx| {
                let next = match (crate::columns::half(event.bounds, event.event.position), index) {
                    (Some(leading), Some(index)) => Some(if leading { index } else { index + 1 }),
                    (Some(_), None) => Some(count),
                    // Each part of the strip speaks for itself; the well past the last tab is
                    // as tall as the strip, and clears the mark once the pointer is above or
                    // below it.
                    (None, None) if event.event.position.y < event.bounds.top() || event.event.position.y >= event.bounds.bottom() => None,
                    (None, _) => return,
                };
                if this.tab_drop != next {
                    this.tab_drop = next;
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|this, dragged: &DraggedTab, window, cx| {
                if let Some(slot) = this.tab_drop.take() {
                    let target = dragged.target.clone();
                    this.run(Act::Column(crate::columns::ColumnAct::MoveTab { target, slot }), window, cx);
                }
            }))
    };
    for (index, target) in shell.selection.open.iter().enumerate() {
        let selected = active.as_ref() == Some(target);
        let (glyph, dashed) = match target {
            Target::Pod { .. } => ("box", false),
            Target::Worktree { .. } => ("branch", true),
            Target::Space { .. } => ("cave", false),
        };
        let (select, close, middle, side) = (target.clone(), target.clone(), target.clone(), target.clone());
        let title = shell.tab_title(target);
        // A tab not in front says so when an agent in it wants the user.
        let marked = !selected
            && !shell.snapshot.attention.is_empty()
            && shell.wants_attention(crate::workbench::worktrees(&shell.snapshot, target).iter().map(|worktree| &worktree.path));
        let dragged = DraggedTab { target: target.clone(), title: title.clone(), glyph };
        let make = label.clone();
        row = row.child(
            hears(
                tab(SharedString::from(format!("tab-{index}")), glyph, title, selected, dashed)
                    .when(marked, |this| crate::motion::tab_halo(this.child(crate::motion::mark(shell)), shell, 7.0)),
                Some(index),
                cx,
            )
            .on_drag(dragged, move |dragged: &DraggedTab, _, _, cx| make(&dragged.title, dragged.glyph, cx))
            .when(dropping == Some(index), |this| this.child(crate::pane_drag::insertion_bar(palette)))
            .on_click(cx.listener(move |this, _, window, cx| this.run(Act::SelectTab(select.clone()), window, cx)))
            // A middle click closes a tab, as in a browser.
            .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, window, cx| this.run(Act::CloseTab(middle.clone()), window, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    let items = menu(this, &side);
                    this.open_menu(window.mouse_position(), items, cx);
                }),
            )
            .tip(palette, help(shell, target, marked))
            .child(
                div()
                    .id(SharedString::from(format!("tab-close-{index}")))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(pt(16.0))
                    .rounded(pt(4.0))
                    .hover(|style| style.bg(palette.primary(0.14)))
                    .child(icon("x").size(pt(9.0)).text_color(palette.secondary()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.run(Act::CloseTab(close.clone()), window, cx)
                    })),
            ),
        );
    }
    // The well runs on to the window's edge, so the rule along its foot is never cut short.
    row.child(
        hears(div().id("tab-strip-end"), None, cx)
            .relative()
            .flex_1()
            .h_full()
            .bg(well)
            .border_b_1()
            .border_color(rule)
            .when(dropping == Some(count), |this| this.child(crate::pane_drag::insertion_bar(palette))),
    )
}

/// A tab's right-click: beside, its column, closing — this one, the others, all — where it is
/// listed among the main pages, and its folders in the Finder.
pub fn menu(shell: &Shell, target: &Target) -> Vec<MenuItem> {
    use baboon_core::window::{ColumnContent, MainView};
    let content = ColumnContent::Workbench(target.clone());
    let selection = &shell.selection;
    let mut items = vec![MenuItem::action("Open to the Side", Act::Column(crate::columns::ColumnAct::OpenToSide(content.clone())))
        .enabled(selection.can_open_to_side(&content))];
    if selection.is_split() {
        if let Some(column) = selection.columns.iter().find(|column| selection.content_of(column) == content) {
            items.push(MenuItem::action("Close Its Column", Act::Column(crate::columns::ColumnAct::Close(column.id))));
        }
    }
    items.extend([
        MenuItem::Separator,
        MenuItem::action("Close Tab", Act::CloseTab(target.clone())),
        MenuItem::action("Close Other Tabs", Act::CloseOtherTabs(target.clone())).enabled(selection.open.len() > 1),
        MenuItem::action("Close All Tabs", Act::CloseAllTabs),
        MenuItem::Separator,
    ]);
    items.push(match target {
        Target::Space { .. } => {
            MenuItem::action("Show in Grotto", Act::Grotto(crate::grotto::GrottoAct::Show(baboon_core::spaces::Section::Spaces)))
        }
        Target::Pod { .. } => MenuItem::action("Show in Pods", Act::ShowMainView(MainView::Pods)),
        Target::Worktree { .. } => MenuItem::action("Show in Repositories", Act::ShowMainView(MainView::Repos)),
    });
    // The folders the tab stands for: one for a repository, one per repository for a pod. A
    // tab that has lost its folders offers nothing to reveal.
    let paths: Vec<String> = crate::workbench::worktrees(&shell.snapshot, target).iter().map(|worktree| worktree.path.clone()).collect();
    if !paths.is_empty() {
        let noun = if matches!(target, Target::Space { .. }) { "Folders" } else { "Worktrees" };
        let title = if paths.len() == 1 { "Reveal in Finder".to_string() } else { format!("Reveal {} {noun} in Finder", paths.len()) };
        items.extend([MenuItem::Separator, MenuItem::action(title, Act::Pod(crate::pod_menu::PodAct::Reveal(paths)))]);
    }
    items
}

/// Nothing on a tab is decoration, and none of it is obvious: the tooltip says what the tab
/// is, whose it is, and what its marks mean.
pub fn help(shell: &Shell, target: &Target, attention: bool) -> String {
    let snapshot = &shell.snapshot;
    let worktrees = crate::workbench::worktrees(snapshot, target);
    let mut line = shell.tab_title(target);
    let mut project = None;
    match target {
        Target::Pod { project_id, slug } => {
            project = snapshot.project(*project_id).map(|project| project.name.clone());
            let issues: Vec<String> = shell
                .pod(*project_id, slug)
                .map(|pod| pod.issues().iter().map(|issue| issue.identifier.clone()).collect())
                .unwrap_or_default();
            if !issues.is_empty() {
                line = format!("{} — {line}", issues.join(", "));
            }
        }
        Target::Worktree { .. } => {
            if let Some(worktree) = worktrees.first() {
                line = if worktree.is_main {
                    format!("{} — the main checkout, not a pod", worktree.repo_name)
                } else {
                    format!("{} — a worktree outside any pod", worktree.folder_name())
                };
            }
        }
        Target::Space { .. } => {}
    }
    if let Some(project) = project {
        line = format!("{line} · {project}");
    }
    let mut lines = vec![line];
    match target {
        Target::Pod { .. } if !worktrees.is_empty() => {
            let repos: Vec<&str> = worktrees.iter().map(|worktree| worktree.repo_name.as_str()).collect();
            lines.push(format!("{}{}", if repos.len() == 1 { "Repository: " } else { "Repositories: " }, repos.join(", ")));
        }
        Target::Space { .. } => {
            let folders: Vec<String> = worktrees.iter().map(|worktree| worktree.folder_name()).collect();
            lines.push(format!("A space of your own (the Grotto): {}", folders.join(", ")));
        }
        _ => {}
    }
    let live = snapshot.live_summary(worktrees.iter().map(|worktree| worktree.path.as_str()));
    if attention {
        lines.push("The mark: an agent here has finished and you have not opened it yet.".into());
    }
    if let Some(live) = live.summary() {
        lines.push(live);
    }
    lines.join("\n")
}

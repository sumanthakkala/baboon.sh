//! The Repositories page: each repository of the projects in scope as a card, its worktrees
//! as rows. A row opens the worktree's Workbench; its buttons open a terminal there or remove
//! it, which is asked twice and shown as an operation.

use crate::controls::{empty_state, icon_button, icon_button_tinted, pill_button, tag};
use crate::icons::icon;
use crate::menu::MenuItem;
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::models::Worktree;
use baboon_core::operations::Progress;
use baboon_core::pods_page::ProjectScope;
use baboon_core::repos_page::{self, Entry, RepoGroup};
use gpui::{div, prelude::*, AnyElement, Context, Div, FontWeight, SharedString, Window};
use uuid::Uuid;

/// What the page's controls ask for.
#[derive(Clone, Debug, PartialEq)]
pub enum ReposAct {
    ToggleDirtyOnly,
    Pin {
        project: Uuid,
        name: String,
        pinned: bool,
    },
    /// Asks which way: the worktree alone, or its branch with it.
    AskDelete {
        path: String,
    },
    Delete {
        path: String,
        branch: bool,
    },
}

impl Shell {
    pub fn repos_act(&mut self, act: ReposAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            ReposAct::ToggleDirtyOnly => self.repos_dirty_only = !self.repos_dirty_only,
            ReposAct::Pin { project, name, pinned } => self.ask(move |api| {
                api.engine.set_repo_pinned(project, &name, pinned);
            }),
            ReposAct::AskDelete { path } => {
                let Some(worktree) = self.snapshot.worktrees.get(&path) else { return };
                let mut items = vec![
                    MenuItem::Header(format!("Remove {}? Uncommitted work in it is gone.", worktree.folder_name())),
                    MenuItem::action("Delete Worktree", Act::Repos(ReposAct::Delete { path: path.clone(), branch: false })),
                ];
                if let Some(branch) = &worktree.branch {
                    items.push(MenuItem::action(
                        format!("Delete Worktree and Branch {branch}"),
                        Act::Repos(ReposAct::Delete { path, branch: true }),
                    ));
                }
                // Asked where it was clicked: the window, or the menu bar's panel.
                self.open_panel_menu(window, items, cx);
                return;
            }
            ReposAct::Delete { path, branch } => {
                let Some(worktree) = self.snapshot.worktrees.get(&path).cloned() else { return };
                let project = self
                    .snapshot
                    .repos
                    .iter()
                    .find(|group| group.entries.iter().any(|entry| entry.worktrees.iter().any(|each| each.path == path)))
                    .map_or(String::new(), |group| group.project.name.clone());
                let steps = baboon_core::Engine::delete_worktree_steps(&worktree, &project);
                let titles: Vec<&str> = steps.iter().map(String::as_str).collect();
                let log = self.operations.begin(
                    Progress::titled("Removing worktree", "Worktree removed", &worktree.folder_name(), &titles),
                    true,
                    true,
                );
                self.sheet = Some(crate::sheets::Sheet::Operation);
                self.ask(move |api| {
                    let _ = api.delete_worktree(&worktree, branch, &log);
                    log.finish();
                });
                self.watch_operations(cx);
            }
        }
        cx.notify();
    }
}

fn scope_summary(groups: &[RepoGroup], projects: usize) -> String {
    let repos: usize = groups.iter().map(RepoGroup::repo_count).sum();
    format!("{projects} project{} · {repos} repositor{}", if projects == 1 { "" } else { "s" }, if repos == 1 { "y" } else { "ies" })
}

fn bar(shell: &Shell, dirty: usize, summary: Option<String>, narrow: bool, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let on = shell.repos_dirty_only;
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(10.0))
        .w_full()
        .px(pt(20.0))
        .py(pt(8.0))
        .border_b_1()
        .border_color(palette.primary(0.1))
        .child(crate::pods::scope_switch(shell, "repos-scope", narrow, cx))
        .children(summary.map(|text| div().min_w_0().truncate().text_size(pt(10.5)).text_color(palette.secondary()).child(text)))
        .child(
            pill_button(palette, "repos-dirty-only", Some("pencil"), if narrow { "Dirty only" } else { "Dirty worktrees only" }, on)
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::Repos(ReposAct::ToggleDirtyOnly), window, cx))),
        )
        .child(
            div()
                .flex_none()
                .text_size(pt(10.0))
                .text_color(if dirty > 0 { palette.orange() } else { palette.secondary() })
                .child(dirty_words(dirty)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(pt(10.0))
                .text_color(palette.tertiary())
                .when(!narrow, |this| this.child("Pinned repositories stay on top")),
        )
        .child(
            quiet_button(palette, "repos-explore", "arrow-down", "Clone from GitHub")
                .tip(palette, "Browse your GitHub repositories and clone one here")
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::Repo(crate::repo_sheets::RepoAct::Explore), window, cx))),
        )
        .child(
            quiet_button(palette, "repos-new", "plus", "New Repository")
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::Repo(crate::repo_sheets::RepoAct::New), window, cx))),
        )
}

fn dirty_words(count: usize) -> String {
    match count {
        0 => "all clean".into(),
        1 => "1 dirty worktree".into(),
        count => format!("{count} dirty worktrees"),
    }
}

/// An action in the accent with nothing behind it until the pointer is there.
fn quiet_button(palette: &Palette, id: impl Into<SharedString>, glyph: &'static str, title: &'static str) -> gpui::Stateful<Div> {
    div()
        .id(id.into())
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(4.0))
        .px(pt(8.0))
        .py(pt(3.0))
        .rounded_full()
        .text_size(pt(12.0))
        .text_color(palette.accent)
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.08)))
        .child(icon(glyph).size(pt(11.0)).text_color(palette.accent))
        .child(title)
}

/// A worktree's row; with `show_repo`, named after its repository too (a list across repositories).
pub(crate) fn worktree_row(shell: &Shell, worktree: &Worktree, show_repo: bool, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let snapshot = &shell.snapshot;
    let path = worktree.path.clone();
    let pod = snapshot.pod_holding(&path);
    let title = match (show_repo, worktree.is_main) {
        (false, true) => "main checkout".to_string(),
        (true, true) => format!("{} · main checkout", worktree.repo_name),
        (false, false) => worktree.folder_name(),
        (true, false) if worktree.folder_name() == worktree.repo_name => worktree.repo_name.clone(),
        (true, false) => format!("{} · {}", worktree.repo_name, worktree.folder_name()),
    };
    let branch = match &worktree.branch {
        Some(branch) => branch.clone(),
        // A folder no scan lists has no head to name.
        None if worktree.head.is_empty() => String::new(),
        None => format!("detached @ {}", worktree.head.chars().take(8).collect::<String>()),
    };
    let mut name = div().flex().items_center().gap(pt(8.0)).min_w_0().child(div().truncate().font_weight(FontWeight::MEDIUM).child(title));
    if let Some(pod) = pod {
        name = name.child(
            div()
                .flex_none()
                .max_w(pt(260.0))
                .truncate()
                .px(pt(6.0))
                .py(pt(2.0))
                .rounded_full()
                .bg(palette.accent.opacity(0.15))
                .text_size(pt(12.0))
                .text_color(palette.accent)
                .child(format!("pod · {}", pod.name())),
        );
    }
    if worktree.is_prunable {
        name = name.child(div().flex_none().text_size(pt(11.0)).text_color(palette.orange()).child("prunable"));
    }
    if worktree.is_locked {
        name = name.child(icon("lock").size(pt(10.0)).text_color(palette.secondary()));
    }
    let mut trailing = div().flex().flex_none().items_center().gap(pt(8.0));
    let live = snapshot.live_summary([path.as_str()]);
    trailing = trailing.children(crate::controls::live_label(shell, &live, 12.0));
    let now = snapshot.minute as f64 * 60.0;
    if let Some(pr) = snapshot.pulls.get(&path).and_then(|list| list.first()) {
        trailing = trailing.child(crate::badges::pull_badge(shell, format!("pull-{path}"), pr, crate::badges::PullStyle::Chip, cx));
    }
    trailing = trailing
        .children(crate::badges::ownership(palette, format!("lock-{path}"), snapshot.locks.get(&path), now))
        .child(crate::pods::status_summary(palette, snapshot.statuses.get(&path)))
        .children(crate::badges::window_badge(palette, snapshot.windows.get(&path), snapshot.windows_readable));
    if pod.is_none() {
        let target = baboon_core::panes::Target::Worktree { path: path.clone() };
        trailing = trailing.children(crate::badges::tab_badge(shell, format!("tab-badge-{path}"), &target, cx));
    }
    let (for_terminal, for_delete, for_more) = (path.clone(), path.clone(), path.clone());
    let group = SharedString::from(format!("worktree-row-{path}"));
    let red = palette.red();
    let slot = || div().flex().flex_none().justify_center().w(pt(32.0));
    let removable = !worktree.is_main && worktree.is_repository;
    // Fixed slots, so the buttons line up on every row: the main checkout keeps the one its
    // delete button would have, and the window dots, which come and go, keep theirs.
    let buttons = div()
        .flex()
        .flex_none()
        .items_center()
        .child(slot().when(removable, |this| {
            this.child(
                div()
                    .id(SharedString::from(format!("delete-{path}")))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(pt(25.0))
                    .rounded_full()
                    .cursor_pointer()
                    .hover(|style| style.bg(palette.primary(0.1)))
                    .child(
                        icon("trash")
                            .size(pt(13.0))
                            .text_color(palette.secondary())
                            .group_hover(group.clone(), move |style| style.text_color(red)),
                    )
                    .tip(palette, "Delete this worktree…")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.run(Act::Repos(ReposAct::AskDelete { path: for_delete.clone() }), window, cx)
                    })),
            )
        }))
        .child(slot().child(crate::app_icons::open_button(
            shell,
            format!("cursor-{path}"),
            crate::app_icons::OpensIn::Cursor,
            vec![path.clone()],
            "Open this worktree in Cursor",
            25.0,
            cx,
        )))
        .child(
            slot().child(
                icon_button(palette, SharedString::from(format!("terminal-{path}")), "terminal", 13.0)
                    .tip(palette, "Open a terminal here")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.run(Act::OpenWorktree { path: for_terminal.clone() }, window, cx);
                        this.run(Act::NewTerminal { path: for_terminal.clone() }, window, cx)
                    })),
            ),
        )
        // A folder no scan lists has no menu to open.
        .child(slot().when(snapshot.worktrees.contains_key(&path), |this| {
            this.child(
                icon_button(palette, SharedString::from(format!("more-{path}")), "more", 14.0)
                    .tip(palette, "More actions for this worktree")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        let Some(items) = this.snapshot.worktrees.get(&for_more).map(|one| crate::pod_menu::worktree(this, one)) else {
                            return;
                        };
                        this.open_menu(window.mouse_position(), items, cx);
                    })),
            )
        }))
        .child(div().flex().flex_none().ml(pt(6.0)).w(pt(crate::badges::WINDOW_DOTS)).when(snapshot.windows_readable, |this| {
            let state = snapshot.windows.get(&path).copied().unwrap_or_default();
            this.child(crate::badges::window_controls(
                shell,
                &format!("row-windows-{path}"),
                group.clone(),
                std::slice::from_ref(&path),
                state,
                cx,
            ))
        }));
    let (open, menu) = (path.clone(), path.clone());
    let row =
        div()
            .id(SharedString::from(format!("worktree-{path}")))
            .flex()
            .items_center()
            .gap(pt(10.0))
            .group(group)
            .w_full()
            .px(pt(6.0))
            .py(pt(4.0))
            .rounded(pt(8.0))
            .cursor_pointer()
            .hover(|style| style.bg(palette.primary(0.05)))
            .child(div().flex().flex_none().justify_center().w(pt(18.0)).child(
                icon(if worktree.is_main { "home" } else { "branch" }).size(pt(13.0)).text_color(if worktree.is_main {
                    palette.accent
                } else {
                    palette.secondary()
                }),
            ))
            .child(div().flex().flex_col().flex_1().min_w_0().gap(pt(2.0)).child(name).child(
                div().truncate().font_family(crate::terminal::FONT).text_size(pt(12.0)).text_color(palette.secondary()).child(branch),
            ))
            .child(trailing)
            .child(buttons)
            .on_click(cx.listener(move |this, _, window, cx| this.run(Act::OpenAround { path: open.clone() }, window, cx)))
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    let Some(items) = this.snapshot.worktrees.get(&menu).map(|worktree| crate::pod_menu::worktree(this, worktree)) else {
                        return;
                    };
                    this.open_menu(window.mouse_position(), items, cx);
                }),
            );
    // The row's light stops short of the card's edge.
    div().w_full().px(pt(8.0)).py(pt(4.0)).child(row).into_any_element()
}

fn card(shell: &Shell, group: &RepoGroup, entry: &Entry, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let (project, name, pinned) = (group.project.id, entry.repo.name.clone(), entry.repo.pinned);
    let count = entry.worktrees.len();
    let (pin_name, new_name) = (name.clone(), name.clone());
    let mut band = div()
        .flex()
        .items_center()
        .gap(pt(9.0))
        .w_full()
        .min_h(pt(44.0))
        .px(pt(14.0))
        .py(pt(6.0))
        // The card clips to its box, not its corners: the band rounds its own.
        .rounded_t(pt(11.0))
        .bg(palette.accent.opacity(0.14))
        .border_b_1()
        .border_color(palette.primary(0.08))
        .child(icon("box").size(pt(14.0)).text_color(palette.accent))
        .child(div().flex_none().text_size(pt(14.0)).font_weight(FontWeight::SEMIBOLD).child(name.clone()));
    // Where it is, beside its name.
    band = band.child(
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .font_family(crate::terminal::FONT)
            .text_size(pt(11.0))
            .text_color(palette.tertiary())
            .child(group.project.repo_path(&name)),
    );
    if group.local_only.contains(&name) {
        band = band.child(
            div()
                .id(SharedString::from(format!("local-only-{project}-{name}")))
                .flex_none()
                .child(tag("Local only", palette.secondary()))
                .tip(palette, "No remote: this repository is on this Mac only"),
        );
        // Nothing to publish before the first scan has found its checkout.
        if !entry.worktrees.is_empty() {
            let publish_name = name.clone();
            band = band.child(
                pill_button(palette, SharedString::from(format!("publish-{project}-{name}")), None, "Publish to GitHub…", false)
                    .tip(palette, format!("Make {name} on GitHub, point origin at it and push"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let act = crate::repo_sheets::RepoAct::PublishExisting { project, name: publish_name.clone() };
                        this.run(Act::Repo(act), window, cx)
                    })),
            );
        }
    }
    band = band
        .child(
            div()
                .flex_none()
                .text_size(pt(11.5))
                .text_color(palette.secondary())
                .child(format!("{count} worktree{}", if count == 1 { "" } else { "s" })),
        )
        .child(
            icon_button_tinted(
                palette,
                SharedString::from(format!("pin-{project}-{name}")),
                if pinned { "pin-fill" } else { "pin" },
                13.0,
                pinned.then_some(palette.accent),
            )
            .tip(palette, if pinned { "Unpin from the top" } else { "Pin to the top" })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.run(Act::Repos(ReposAct::Pin { project, name: pin_name.clone(), pinned: !pinned }), window, cx)
            })),
        )
        .child(
            quiet_button(palette, format!("new-worktree-{project}-{name}"), "plus", "New Worktree")
                .tip(palette, "New worktree of this repository…")
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run(Act::Sheet(crate::sheets::SheetAct::NewPodWith { project, repo: new_name.clone() }), window, cx)
                })),
        );
    let mut body = crate::controls::card(palette, 12.0).flex().flex_col().w_full().overflow_hidden().child(band);
    if entry.worktrees.is_empty() {
        body = body.child(div().p(pt(14.0)).text_color(palette.secondary()).child("Not scanned yet"));
    }
    for (index, worktree) in entry.worktrees.iter().enumerate() {
        if index > 0 {
            body = body.child(div().ml(pt(46.0)).h(gpui::px(1.0)).bg(palette.primary(0.07)));
        }
        body = body.child(worktree_row(shell, worktree, false, cx));
    }
    body
}

pub fn page(shell: &Shell, window: &Window, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let snapshot = &shell.snapshot;
    let all = snapshot.scope == ProjectScope::All;
    let Some(project) = snapshot.selected() else {
        return empty_state(
            palette,
            "box",
            "No project",
            "Add a project to see its repositories.",
            Some(crate::pods::create_project_button(palette, cx)),
        )
        .size_full();
    };
    if !all && snapshot.repos.iter().all(|group| group.entries.is_empty()) {
        return empty_state(
            palette,
            "box",
            "No repositories",
            &format!(
                "No git repositories were found directly inside {}. Create the first one here — locally, or on GitHub as well — or point the project at a different folder.",
                project.root_path
            ),
            Some({
                let id = project.id;
                div()
                    .flex()
                    .gap(pt(8.0))
                    .child(pill_button(palette, "empty-new-repo", Some("plus"), "New Repository…", true).on_click(cx.listener(
                        |this, _, window, cx| this.run(Act::Repo(crate::repo_sheets::RepoAct::New), window, cx),
                    )))
                    .child(pill_button(palette, "empty-clone-repo", Some("arrow-down"), "Clone from GitHub…", false).on_click(cx.listener(
                        |this, _, window, cx| this.run(Act::Repo(crate::repo_sheets::RepoAct::Explore), window, cx),
                    )))
                    .child(pill_button(palette, "empty-edit-project", None, "Edit Project…", false).on_click(cx.listener(
                        move |this, _, window, cx| this.run(Act::Project(crate::project_sheet::ProjectAct::Edit(id)), window, cx),
                    )))
                    .into_any_element()
            }),
        )
        .size_full();
    }
    let groups = repos_page::filtered(&snapshot.repos, &snapshot.statuses, shell.repos_dirty_only, &shell.search);
    let dirty: usize = snapshot.repos.iter().map(|group| group.dirty).sum();
    let width = shell.page_width.get().map_or(f64::from(f32::from(window.viewport_size().width)) / snapshot.zoom, f64::from);
    let head = bar(shell, dirty, all.then(|| scope_summary(&groups, snapshot.projects.len())), width < crate::pods::NARROW, cx);
    if groups.iter().all(|group| group.entries.is_empty()) {
        let place = if all { "any project".to_string() } else { project.name.clone() };
        let (glyph, title, message) = if shell.repos_dirty_only {
            ("check", "No dirty worktrees", format!("Every worktree in {place} is clean."))
        } else {
            ("search", "No matches", format!("No worktree in {place} matches “{}”.", shell.search))
        };
        return div().flex().flex_col().size_full().child(head).child(empty_state(palette, glyph, title, &message, None).flex_1());
    }
    let mut list = div().flex().flex_col().gap(pt(if all { 20.0 } else { 16.0 })).w_full().p(pt(20.0));
    for group in &groups {
        if all {
            let detail = match group.repo_count() {
                0 => "no repositories".to_string(),
                repos => format!(
                    "{repos} repositor{} · {} worktree{}",
                    if repos == 1 { "y" } else { "ies" },
                    group.worktree_count(),
                    if group.worktree_count() == 1 { "" } else { "s" }
                ),
            };
            let current = snapshot.selected_project == Some(group.project.id);
            let mut section =
                crate::pods::project_section(shell, &group.project, &detail, current, crate::pods::SectionAction::Repository, cx);
            for entry in &group.entries {
                section = section.child(card(shell, group, entry, cx));
            }
            list = list.child(section);
            continue;
        }
        for entry in &group.entries {
            list = list.child(card(shell, group, entry, cx));
        }
    }
    div()
        .flex()
        .flex_col()
        .size_full()
        .child(head)
        .child(div().id("repos-scroll").flex_1().min_h_0().w_full().overflow_y_scroll().child(list))
}

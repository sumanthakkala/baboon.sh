//! The Pods page: this project's pods or every project's under its own header, your own pods
//! apart from review pods, pinned ones first, the rest sorted, two rows of them before "Show
//! more". A tile is a pod at a glance: its tickets, its name, its repositories with what is
//! changed in each, what is running, its branch.

use crate::app_icons::{open_button, OpensIn};
use crate::controls::{card, divider, empty_state, icon_button, pill_button, segment, segmented_well, Segment};
use crate::icons::icon;
use crate::menu::MenuItem;
use crate::page_type::PageType;
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::models::{IssueRef, Pod, PodMember, Project, Worktree, WorktreeStatus};
use baboon_core::pods_page::{self, Arrangement, PodKind, PodSort, ProjectScope};
use gpui::{div, prelude::*, AnyElement, Context, Div, FontWeight, MouseButton, SharedString, Window};
use uuid::Uuid;

pub const TILE_MINIMUM: f64 = 340.0;
pub const TILE_SPACING: f64 = 16.0;
const PAGE_PADDING: f32 = 20.0;
/// Under this the bar's buttons drop what they can: the scope its glyphs, the last its title.
pub(crate) const NARROW: f64 = 860.0;

pub fn page(shell: &Shell, window: &mut Window, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let snapshot = &shell.snapshot;
    let kind = snapshot.kind;
    let searching = !shell.search.trim().is_empty();
    let groups = pods_page::filtered(&snapshot.groups, &shell.search);
    // The grid fits the area the page is given: the window, or the column it is in.
    let width = shell.page_width.get().map_or(f64::from(f32::from(window.viewport_size().width)) / snapshot.zoom, f64::from);
    let all = snapshot.scope == ProjectScope::All;
    // A project's section is padded inside the page's own padding.
    let room = width - 2.0 * PAGE_PADDING as f64 - if all { 32.0 } else { 0.0 };
    let columns = pods_page::columns(room, TILE_MINIMUM, TILE_SPACING);

    let mut content = div().flex().flex_col().gap(pt(14.0)).p(pt(PAGE_PADDING)).w_full();
    if kind != PodKind::Routines && !snapshot.projects.is_empty() {
        content = content.children(notices(shell, cx));
    }
    if kind == PodKind::Routines {
        content = content.child(crate::routines::content(shell, columns, cx));
    } else if snapshot.projects.is_empty() {
        content = content.child(empty_state(
            palette,
            "folder-plus",
            "Create your first project",
            "Pick the folder that holds your repositories. Baboon.sh will find every git repository inside it and group their worktrees into pods.",
            Some(create_project_button(palette, cx)),
        ));
    } else if snapshot.pods_in_scope() == 0 {
        content = content.child(empty_state(
            palette,
            "grid",
            "No pods yet",
            "A pod is a set of worktrees, one per repository, for a single task or ticket. Existing worktrees under <repo>.worktrees/ show up here on their own.",
            Some(
                pill_button(palette, "empty-new-pod", Some("plus"), "New Pod…", true)
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::Sheet(crate::sheets::SheetAct::NewPod(None)), window, cx)))
                    .into_any_element(),
            ),
        ));
    } else if groups.is_empty() {
        content = content.child(
            div()
                .w_full()
                .pt(pt(40.0))
                .text_center()
                .text_color(palette.secondary())
                .child(format!("No pods match “{}”", shell.search.trim())),
        );
    } else if all {
        let mut sections = div().flex().flex_col().gap(pt(20.0));
        for group in &groups {
            let shown = group.pods.iter().filter(|pod| pods_page::is_review(pod) == (kind == PodKind::Reviews)).count();
            let noun = if kind == PodKind::Reviews { "review pod" } else { "pod" };
            let detail = if shown == 0 {
                if kind == PodKind::Reviews {
                    "no review pods".to_string()
                } else {
                    "no pods yet".to_string()
                }
            } else {
                format!("{shown} {noun}{}", if shown == 1 { "" } else { "s" })
            };
            let current = snapshot.selected_project == Some(group.project.id);
            let mut section = project_section(shell, &group.project, &detail, current, SectionAction::Pod, cx);
            if shown > 0 {
                // Every project's pods are all here, none folded away: this is where another
                // project's pod is found and opened without leaving the one being worked in.
                section = section.child(arranged(shell, &group.project, &group.pods, columns, true, cx));
            }
            sections = sections.child(section);
        }
        content = content.child(sections);
    } else {
        let pods: Vec<Pod> = groups.iter().flat_map(|group| group.pods.iter().cloned()).collect();
        if pods.iter().any(|pod| pods_page::is_review(pod) == (kind == PodKind::Reviews)) {
            if let Some(group) = groups.first() {
                content = content.child(arranged(shell, &group.project, &pods, columns, searching, cx));
            }
        } else {
            content = content.child(div().w_full().pt(pt(40.0)).text_center().text_size(pt(12.0)).text_color(palette.secondary()).child(if kind == PodKind::Reviews {
                "No review pods. Git Ops → Pull Requests → Review makes one for a pull request, and it is kept here, apart from your own pods."
            } else {
                "No pods of your own here — only review pods, under Reviews."
            }));
        }
    }

    div()
        .flex()
        .flex_col()
        .size_full()
        .child(scope_bar(shell, width < NARROW, cx))
        // A selection is of one kind of pod: the bar shows only where there are pods to choose.
        .when(shell.pod_selection.active() && kind != PodKind::Routines, |this| this.child(selection_bar(shell, cx)))
        .child(divider(palette))
        .child(
            div()
                .id("pods-scroll")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                // One project on screen: the page is its container, and a right-click in its
                // empty space is about the project.
                .when(!all && kind != PodKind::Routines, |this| {
                    this.on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, window, cx| {
                            let Some(items) = this.snapshot.selected().map(|project| crate::pod_menu::project(this, project)) else {
                                return;
                            };
                            this.open_menu(window.mouse_position(), items, cx);
                        }),
                    )
                })
                .child(content),
        )
}

/// Worktrees that are open and belong to no pod — main checkouts and ad-hoc worktrees — where
/// open means a Workbench tab in the strip or a Cursor window. The Pods page lists them under
/// "Also open", so a repository being worked in sits beside the pods, a click away like them.
pub fn also_open(shell: &Shell) -> Vec<Worktree> {
    use baboon_core::panes::Target;
    let snapshot = &shell.snapshot;
    let members: std::collections::HashSet<&str> = snapshot
        .groups
        .iter()
        .flat_map(|group| &group.pods)
        .flat_map(|pod| pod.members.iter().map(|member| member.worktree.path.as_str()))
        .collect();
    let tabbed: Vec<&str> = shell
        .selection
        .open
        .iter()
        .filter_map(|target| match target {
            Target::Worktree { path } => Some(path.as_str()),
            _ => None,
        })
        .collect();
    let mut out: Vec<Worktree> = snapshot
        .worktrees
        .values()
        .filter(|worktree| !members.contains(worktree.path.as_str()))
        .filter(|worktree| {
            snapshot.windows.get(&worktree.path).is_some_and(|state| state.is_open()) || tabbed.contains(&worktree.path.as_str())
        })
        .cloned()
        .collect();
    // A tab on a folder no scan lists (opened by path from the command line): still a place
    // being worked in, named by its folder.
    for path in tabbed {
        if !members.contains(path) && !out.iter().any(|worktree| worktree.path == path) {
            let name = path.rsplit('/').next().unwrap_or(path).to_string();
            out.push(Worktree {
                repo_name: name,
                path: path.to_string(),
                head: String::new(),
                branch: None,
                is_main: false,
                is_locked: false,
                is_prunable: false,
                // Nothing of git is known about it: no delete is offered.
                is_repository: false,
            });
        }
    }
    out.sort_by(|a, b| (a.repo_name.as_str(), a.folder_name()).cmp(&(b.repo_name.as_str(), b.folder_name())));
    out
}

/// A banner across the page: a glyph, a title over a line of explanation, buttons at the end.
pub(crate) fn banner(
    palette: &Palette,
    glyph: &'static str,
    tint: gpui::Hsla,
    title: String,
    detail: impl Into<gpui::SharedString>,
    buttons: Vec<AnyElement>,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(pt(12.0))
        .w_full()
        .p(pt(12.0))
        .rounded(pt(10.0))
        .bg(tint.opacity(0.1))
        .child(icon(glyph).size(pt(16.0)).text_color(tint))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(pt(2.0))
                .child(div().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().text_size(pt(11.5)).text_color(palette.secondary()).child(detail.into())),
        )
        .children(buttons)
}

/// Accessibility not granted: Cursor's windows cannot be read or moved until it is. Nothing to
/// say on a Mac without Cursor; docking an app asks for it where it is needed.
pub(crate) fn accessibility_banner(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let palette = &shell.palette;
    if !baboon_core::platform::DRIVES_WINDOWS
        || !shell.asks_accessibility
        || shell.snapshot.windows_readable
        || shell.app_icons.cursor.is_none()
    {
        return None;
    }
    Some(
        banner(
            palette,
            "hand",
            palette.accent,
            "Allow Accessibility access to toggle Cursor windows".to_string(),
            "Click Grant…, switch on Baboon.sh in System Settings, then Re-check. If the switch is already on and this banner stays, macOS remembers an older build of the app: use Reset & Grant Again.",
            vec![
                pill_button(palette, "accessibility-grant", None, "Grant…", true)
                    .on_click(cx.listener(move |this, _, window, cx| this.run(Act::RequestAccessibility, window, cx)))
                    .into_any_element(),
                pill_button(
                    palette,
                    "accessibility-reset",
                    None,
                    if shell.resetting_accessibility { "Resetting…" } else { "Reset & Grant Again" },
                    false,
                )
                .when(shell.resetting_accessibility, |this| this.opacity(0.5))
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::ResetAccessibility, window, cx)))
                .into_any_element(),
                pill_button(palette, "accessibility-recheck", None, "Re-check", false)
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::Refresh, window, cx)))
                    .into_any_element(),
            ],
        )
        .into_any_element(),
    )
}

/// What the page says before its pods: Accessibility not granted, pods on the old folder
/// naming, worktrees open outside any pod, repositories a scan could not read.
fn notices(shell: &Shell, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    let palette = &shell.palette;
    let snapshot = &shell.snapshot;
    let mut out: Vec<AnyElement> = Vec::new();
    out.extend(accessibility_banner(shell, cx));
    let legacy: Vec<(Uuid, String)> = snapshot
        .groups
        .iter()
        .flat_map(|group| &group.pods)
        .filter(|pod| !pod.legacy_members().is_empty())
        .map(|pod| (pod.project_id, pod.slug.clone()))
        .collect();
    if !legacy.is_empty() {
        let title = format!("{} pod{} the old folder naming", legacy.len(), if legacy.len() == 1 { " uses" } else { "s use" });
        out.push(
            banner(
                palette,
                "folder",
                palette.orange(),
                title,
                "Their worktree folders are named after the slug alone (api.worktrees/eng-12), so a window on one repository looks open for every repository of the pod. Renaming to api.worktrees/api.eng-12 fixes that; branches, changes and locks move with the folder.",
                vec![pill_button(palette, "legacy-rename", None, "Rename Folders…", true)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run(Act::Pod(crate::pod_menu::PodAct::AskRenameAllFolders(legacy.clone())), window, cx)
                    }))
                    .into_any_element()],
            )
            .into_any_element(),
        );
    }
    let outside = also_open(shell);
    if !outside.is_empty() {
        let count = outside.len();
        let mut rows = div().flex().flex_col();
        for (index, worktree) in outside.iter().enumerate() {
            if index > 0 {
                rows = rows.child(div().ml(pt(46.0)).h(gpui::px(1.0)).bg(palette.primary(0.07)));
            }
            rows = rows.child(crate::repos::worktree_row(shell, worktree, true, cx));
        }
        out.push(
            card(palette, 12.0)
                .flex()
                .flex_col()
                .w_full()
                .overflow_hidden()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(pt(8.0))
                        .w_full()
                        .px(pt(14.0))
                        .py(pt(10.0))
                        .rounded_t(pt(11.0))
                        .bg(palette.accent.opacity(0.14))
                        .border_b_1()
                        .border_color(palette.primary(0.09))
                        .child(icon("window").size(pt(14.0)).text_color(palette.accent))
                        .child(div().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).child("Also open"))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(pt(11.0))
                                .text_color(palette.tertiary())
                                .child("worktrees outside any pod: as a tab or in Cursor"),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(pt(11.0))
                                .text_color(palette.secondary())
                                .child(format!("{count} worktree{}", if count == 1 { "" } else { "s" })),
                        ),
                )
                .child(rows)
                .into_any_element(),
        );
    }
    if !snapshot.scan_errors.is_empty() {
        out.push(
            div()
                .flex()
                .items_start()
                .gap(pt(8.0))
                .w_full()
                .p(pt(10.0))
                .rounded(pt(8.0))
                .bg(palette.orange().opacity(0.08))
                .text_size(pt(12.5))
                .text_color(palette.orange())
                .child(icon("warning").size(pt(13.0)).mt(pt(2.0)).text_color(palette.orange()))
                .child(div().flex().flex_col().children(snapshot.scan_errors.iter().map(|line| div().child(line.clone()))))
                .into_any_element(),
        );
    }
    out
}

/// What choosing pods on the page can ask.
#[derive(Debug, Clone, PartialEq)]
pub enum ChooseAct {
    /// Starts choosing; with a pod, that one is chosen already (a ⌘-click on its tile).
    Begin(Option<(Uuid, String)>),
    Toggle(Uuid, String),
    All,
    None,
    /// Asks about deleting what is chosen, and stops choosing.
    Delete,
    End,
}

/// The pods a selection can take: the kind on show, in scope, matching the search and still on
/// disk — what is on screen, folded rows included.
pub fn selectable(shell: &Shell) -> Vec<Pod> {
    let kind = shell.snapshot.kind;
    if kind == PodKind::Routines {
        return Vec::new();
    }
    pods_page::filtered(&shell.snapshot.groups, &shell.search)
        .iter()
        .flat_map(|group| group.pods.iter())
        .filter(|pod| pods_page::is_review(pod) == (kind == PodKind::Reviews) && !pod.is_missing_on_disk())
        .cloned()
        .collect()
}

impl Shell {
    pub(crate) fn choose_act(&mut self, act: ChooseAct, window: &mut Window, cx: &mut Context<Self>) {
        let on_screen = selectable(self);
        let find = |project: Uuid, slug: &str| on_screen.iter().find(|pod| pod.project_id == project && pod.slug == slug);
        match act {
            ChooseAct::Begin(with) => {
                let with = with.and_then(|(project, slug)| find(project, &slug));
                self.pod_selection.begin(with);
            }
            ChooseAct::Toggle(project, slug) => {
                if let Some(pod) = find(project, &slug) {
                    self.pod_selection.toggle(pod);
                }
            }
            ChooseAct::All => self.pod_selection.select(&on_screen),
            ChooseAct::None => self.pod_selection.select([]),
            ChooseAct::Delete => {
                let chosen: Vec<(Uuid, String)> =
                    self.pod_selection.chosen(&on_screen).into_iter().map(|pod| (pod.project_id, pod.slug.clone())).collect();
                self.pod_selection.end();
                if !chosen.is_empty() {
                    self.run(Act::Sheet(crate::sheets::SheetAct::DeletePods(chosen)), window, cx);
                }
            }
            ChooseAct::End => {
                self.pod_selection.end();
            }
        }
        cx.notify();
    }
}

/// Under the page's bar while choosing: how many are chosen, all or none, delete, done.
fn selection_bar(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    use baboon_core::pod_selection::PodSelection;
    let palette = &shell.palette;
    let on_screen = selectable(shell);
    let chosen = shell.pod_selection.chosen(&on_screen).len();
    let everything = !on_screen.is_empty() && chosen == on_screen.len();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(10.0))
        .w_full()
        .px(pt(PAGE_PADDING))
        .py(pt(6.0))
        .bg(palette.accent.opacity(0.07))
        .child(icon("check").size(pt(12.0)).text_color(palette.accent))
        .child(div().text_size(pt(12.5)).font_weight(FontWeight::MEDIUM).tabular().child(PodSelection::caption(chosen, on_screen.len())))
        .child(
            div()
                .id("pods-choose-all")
                .text_size(pt(12.5))
                .text_color(palette.accent)
                .cursor_pointer()
                .hover(|style| style.opacity(0.8))
                .child(if everything { "Select None" } else { "Select All" })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run(Act::Choose(if everything { ChooseAct::None } else { ChooseAct::All }), window, cx)
                })),
        )
        .child(div().flex_1())
        .child(
            pill_button(palette, "pods-choose-delete", Some("trash"), PodSelection::delete_title(chosen), false)
                .text_color(palette.red())
                .when(chosen == 0, |this| this.opacity(0.4))
                .tip(palette, "Asks first: what runs in them, what else goes with them")
                .on_click(cx.listener(move |this, _, window, cx| {
                    if chosen > 0 {
                        this.run(Act::Choose(ChooseAct::Delete), window, cx)
                    }
                })),
        )
        .child(
            pill_button(palette, "pods-choose-done", None, "Done", false)
                .tip(palette, "Stop choosing (Esc)")
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::Choose(ChooseAct::End), window, cx))),
        )
}

/// Above the pods: this project's or every project's, which kind, how many, how sorted.
fn scope_bar(shell: &Shell, narrow: bool, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let snapshot = &shell.snapshot;
    let pods = snapshot.pods_in_scope();
    let reviews = snapshot.groups.iter().flat_map(|group| &group.pods).filter(|pod| pods_page::is_review(pod)).count();
    let mut kinds = segmented_well(palette);
    for choice in PodKind::ALL {
        let title = match choice {
            PodKind::Work => format!("Pods {}", pods - reviews),
            PodKind::Reviews => format!("Reviews {reviews}"),
            PodKind::Routines => crate::routines::kind_title(&shell.routines),
        };
        let one = Segment {
            id: SharedString::from(format!("kind-{}", choice.raw())),
            title: title.into(),
            icon: None,
            selected: snapshot.kind == choice,
        };
        kinds = kinds.child(
            segment(palette, &one, false, 22.0)
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::SetKind(choice), window, cx))),
        );
    }
    let caption = match (snapshot.kind, shell.routines.loaded) {
        (PodKind::Routines, false) => String::new(),
        (PodKind::Routines, true) => {
            pods_page::scope_caption(snapshot.scope, snapshot.projects.len(), shell.routines.rows.len(), "routine")
        }
        _ => pods_page::scope_caption(snapshot.scope, snapshot.projects.len(), pods, "pod"),
    };
    let sort = div()
        .id("pods-sort")
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(5.0))
        .h(pt(24.0))
        .px(pt(9.0))
        .rounded(pt(6.0))
        .bg(palette.primary(0.06))
        .border_1()
        .border_color(palette.primary(0.1))
        .text_size(pt(12.5))
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.1)))
        .child(snapshot.sort.title())
        .child(icon("chevron-updown").size(pt(10.0)).text_color(palette.secondary()))
        .on_click(cx.listener(|this, _, window, cx| {
            let current = this.snapshot.sort;
            let items = PodSort::ALL.iter().map(|sort| MenuItem::checked(sort.title(), *sort == current, Act::SetSort(*sort))).collect();
            this.open_menu(window.mouse_position(), items, cx);
        }));
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(10.0))
        .w_full()
        .px(pt(PAGE_PADDING))
        .py(pt(8.0))
        .child(scope_switch(shell, "scope", narrow, cx))
        .child(kinds)
        .child(div().flex_1().min_w_0().truncate().text_size(pt(10.5)).text_color(palette.secondary()).child(caption))
        .when(snapshot.kind != PodKind::Routines, |this| this.child(sort))
        // Nothing to choose from, no way to start choosing.
        .when(!shell.pod_selection.active() && !selectable(shell).is_empty(), |this| {
            this.child(
                pill_button(palette, "pods-select", None, "Select", false)
                    .tip(palette, "Choose several pods — click each, or ⌘-click a tile — and delete them together")
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::Choose(ChooseAct::Begin(None)), window, cx))),
            )
        })
        // One thing to make, and it is the kind on show.
        .children(
            match snapshot.kind {
                // A routine being written is not thrown away by starting another.
                PodKind::Routines if shell.routines.editor.is_some() || snapshot.projects.is_empty() => None,
                PodKind::Routines => Some(("routine-new", "New Routine", Act::Routines(crate::routines::RoutinesAct::New))),
                _ => Some(("new-pod", "New Pod", Act::Sheet(crate::sheets::SheetAct::NewPod(None)))),
            }
            .map(|(id, title, act)| {
                pill_button(palette, id, Some("plus"), if narrow { "" } else { title }, true)
                    .when(narrow, |this| this.gap(pt(0.0)).tip(palette, title))
                    .on_click(cx.listener(move |this, _, window, cx| this.run(act.clone(), window, cx)))
            }),
        )
}

/// This project, or every one. It decides what the whole page lists, so it is the loudest
/// thing in the bar: the chosen side is solid accent, where the switches beside it are tinted.
pub(crate) fn scope_switch(shell: &Shell, id: &str, narrow: bool, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let mut well = segmented_well(palette).border_color(palette.accent.opacity(0.45));
    for choice in ProjectScope::ALL {
        let selected = shell.snapshot.scope == choice;
        let ink = if selected { palette.on_accent() } else { palette.text() };
        let (glyph, help) = match choice {
            ProjectScope::Current => ("folder", "Only the selected project"),
            ProjectScope::All => {
                ("grid", "Every project, each under its own name. Anything here opens without changing the selected project.")
            }
        };
        well = well.child(
            div()
                .id(SharedString::from(format!("{id}-{}", choice.raw())))
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(5.0))
                .h(pt(26.0))
                .px(pt(11.0))
                .rounded_full()
                .text_size(pt(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ink)
                .cursor_pointer()
                .when(selected, |this| this.bg(palette.accent))
                .when(!selected, |this| this.hover(|style| style.bg(palette.primary(0.09))))
                .when(!narrow, |this| this.child(icon(glyph).size(pt(12.0)).text_color(ink)))
                .child(choice.title())
                .tip(palette, help)
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::SetScope(choice), window, cx))),
        );
    }
    well
}

/// What a page without a project offers.
pub(crate) fn create_project_button(palette: &Palette, cx: &mut Context<Shell>) -> AnyElement {
    pill_button(palette, "empty-create-project", Some("folder-plus"), "Create Project…", true)
        .on_click(cx.listener(|this, _, window, cx| this.run(Act::Project(crate::project_sheet::ProjectAct::New), window, cx)))
        .into_any_element()
}

/// What a project's section offers to make in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SectionAction {
    Pod,
    Repository,
    Routine,
}

impl SectionAction {
    fn title(self) -> &'static str {
        match self {
            SectionAction::Pod => "New Pod",
            SectionAction::Repository => "New Repository",
            SectionAction::Routine => "New Routine",
        }
    }

    /// The act, in this project: a sheet that works on the selected project selects it first.
    fn act(self, project: Uuid, current: bool) -> Act {
        let here = |act: Act| if current { act } else { Act::Chain(vec![Act::SelectProject(project), act]) };
        match self {
            SectionAction::Pod => Act::Sheet(crate::sheets::SheetAct::NewPod(Some(project))),
            SectionAction::Repository => here(Act::Repo(crate::repo_sheets::RepoAct::New)),
            SectionAction::Routine => here(Act::Routines(crate::routines::RoutinesAct::New)),
        }
    }
}

/// One project's group when every project is showing: a faint rounded field with a hairline
/// edge, the project's title row at the top and its tiles inside. The current project's field
/// is tinted a touch more and edged in the accent.
pub(crate) fn project_section(
    shell: &Shell,
    project: &Project,
    detail: &str,
    current: bool,
    action: SectionAction,
    cx: &mut Context<Shell>,
) -> Div {
    let palette = &shell.palette;
    let id = project.id;
    let home = std::env::var("HOME").unwrap_or_default();
    let root = match project.root_path.strip_prefix(&home) {
        Some(rest) if !home.is_empty() => format!("~{rest}"),
        _ => project.root_path.clone(),
    };
    let header = div()
        .flex()
        .items_center()
        .gap(pt(10.0))
        .w_full()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(pt(28.0))
                .rounded(pt(7.0))
                .bg(palette.accent.opacity(if current { 0.22 } else { 0.14 }))
                .child(icon("folder").size(pt(13.0)).text_color(palette.accent)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap(pt(1.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(pt(6.0))
                        .child(div().truncate().text_size(pt(15.0)).font_weight(FontWeight::SEMIBOLD).child(project.name.clone()))
                        .when(current, |this| {
                            this.child(
                                div()
                                    .px(pt(6.0))
                                    .py(pt(2.0))
                                    .rounded_full()
                                    .bg(palette.accent.opacity(0.18))
                                    .text_size(pt(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.accent)
                                    .child("current"),
                            )
                        }),
                )
                .child(div().truncate().text_size(pt(10.0)).text_color(palette.tertiary()).child(root)),
        )
        .child(div().flex_1())
        .child(div().flex_none().text_size(pt(12.0)).text_color(palette.secondary()).child(detail.to_string()))
        .when(!current, |this| {
            this.child(
                div()
                    .id(SharedString::from(format!("switch-{id}")))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(pt(4.0))
                    .px(pt(8.0))
                    .py(pt(3.0))
                    .rounded_full()
                    .text_size(pt(12.0))
                    .text_color(palette.secondary())
                    .cursor_pointer()
                    .hover(|style| style.bg(palette.primary(0.08)))
                    .child(icon("swap").size(pt(13.0)).text_color(palette.secondary()))
                    .child("Switch")
                    .tip(palette, format!("Make {} the selected project", project.name))
                    .on_click(cx.listener(move |this, _, window, cx| this.run(Act::SelectProject(id), window, cx))),
            )
        })
        .child(
            div()
                .id(SharedString::from(format!("section-new-{id}")))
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
                .child(icon("plus").size(pt(13.0)).text_color(palette.accent))
                .child(action.title())
                .on_click(cx.listener(move |this, _, window, cx| this.run(action.act(id, current), window, cx))),
        );
    div()
        .flex()
        .flex_col()
        .gap(pt(14.0))
        .p(pt(16.0))
        .w_full()
        .rounded(pt(18.0))
        .bg(palette.accent.opacity(if current { 0.08 } else { 0.04 }))
        .border_1()
        .border_color(if current { palette.accent.opacity(0.4) } else { palette.border })
        // The whole field is the project's: a right-click on its head, its empty space or
        // between its tiles is about the project. A tile keeps its own menu.
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, window, cx| {
                let Some(items) = this.snapshot.project(id).map(|project| crate::pod_menu::project(this, project)) else { return };
                cx.stop_propagation();
                this.open_menu(window.mouse_position(), items, cx);
            }),
        )
        .child(header)
}

/// A project's pods, laid out: the pinned ones under their own label, always all of them; then
/// the rest, two rows of them and "Show more" under, or `every` one.
fn arranged(shell: &Shell, project: &Project, pods: &[Pod], columns: usize, every: bool, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let snapshot = &shell.snapshot;
    let kind = snapshot.kind;
    let arrangement = Arrangement::arrange(pods, kind, snapshot.sort, |pod| {
        snapshot.live_summary(pod.members.iter().map(|member| member.worktree.path.as_str())).agents() > 0
    });
    let expanded = shell.unfolded.contains(&project.id);
    let (rest, hidden) = arrangement.visible_rest(columns, expanded, every);
    let grid = |pods: &[Pod], cx: &mut Context<Shell>| {
        let mut grid = div().grid().grid_cols(columns as u16).gap(pt(TILE_SPACING as f32)).w_full();
        for pod in pods {
            grid = grid.child(tile(shell, pod, cx));
        }
        grid
    };
    let label = |glyph: &'static str, title: &str, count: usize| {
        div()
            .flex()
            .items_center()
            .gap(pt(6.0))
            .text_color(palette.secondary())
            .child(icon(glyph).size(pt(12.0)).text_color(palette.secondary()))
            .child(div().text_size(pt(10.5)).font_weight(FontWeight::SEMIBOLD).child(title.to_uppercase()))
            .child(div().text_size(pt(10.5)).tabular().child(count.to_string()))
    };
    let mut column = div().flex().flex_col().gap(pt(12.0)).w_full();
    if !arrangement.pinned.is_empty() {
        column = column.child(label("pin", "Pinned", arrangement.pinned.len())).child(grid(&arrangement.pinned, cx));
    }
    if !arrangement.rest.is_empty() {
        if !arrangement.pinned.is_empty() {
            let (glyph, title) = if kind == PodKind::Reviews { ("sparkle-search", "Reviews") } else { ("grid", "Everything else") };
            column = column.child(label(glyph, title, arrangement.rest.len()));
        }
        column = column.child(grid(rest, cx));
        if let Some(hidden) = hidden {
            let id = project.id;
            let lit = SharedString::from(format!("show-more-lit-{id}"));
            let accent = palette.accent;
            let rule = || div().flex_1().h(gpui::px(1.0)).bg(palette.primary(0.1));
            column = column.child(
                div()
                    .id(SharedString::from(format!("show-more-{id}")))
                    .flex()
                    .items_center()
                    .gap(pt(10.0))
                    .w_full()
                    .cursor_pointer()
                    .group(lit.clone())
                    .child(rule())
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(pt(5.0))
                            .px(pt(12.0))
                            .py(pt(4.0))
                            .rounded_full()
                            .bg(palette.accent.opacity(0.07))
                            .text_size(pt(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.secondary())
                            .group_hover(lit.clone(), move |style| style.bg(accent.opacity(0.14)).text_color(accent))
                            .child(if expanded { "Show less".to_string() } else { format!("Show {hidden} more") })
                            .child(
                                icon(if expanded { "chevron-up" } else { "chevron-down" })
                                    .size(pt(10.0))
                                    .text_color(palette.secondary())
                                    .group_hover(lit, move |style| style.text_color(accent)),
                            ),
                    )
                    .child(rule())
                    .on_click(cx.listener(move |this, _, window, cx| this.run(Act::ToggleFold(id), window, cx))),
            );
        }
    }
    column
}

pub(crate) fn status_summary(palette: &Palette, status: Option<&WorktreeStatus>) -> Div {
    let mut row = div().flex().flex_none().items_center().gap(pt(6.0)).text_size(pt(12.0)).tabular();
    let Some(status) = status else { return row };
    let counted = |glyph: &'static str, count: u64, tint: gpui::Hsla| {
        div()
            .flex()
            .items_center()
            .gap(pt(2.0))
            .text_color(tint)
            .child(icon(glyph).size(pt(12.0)).text_color(tint))
            .child(count.to_string())
    };
    if status.changed_files > 0 {
        row = row.child(counted("pencil", status.changed_files, palette.orange()));
    }
    if status.commits_on_branch > 0 {
        row = row.child(counted("branch", status.commits_on_branch, palette.purple()));
    }
    if status.ahead > 0 {
        row = row.child(div().text_color(palette.secondary()).child(format!("↑{}", status.ahead)));
    }
    if status.behind > 0 {
        row = row.child(div().text_color(palette.secondary()).child(format!("↓{}", status.behind)));
    }
    if status.changed_files == 0 && status.ahead == 0 && status.behind == 0 && status.commits_on_branch == 0 {
        row = row.child(icon("check-circle").size(pt(12.0)).text_color(palette.green().opacity(0.8)));
    }
    row
}

fn member_row(shell: &Shell, pod: &Pod, member: &PodMember, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let snapshot = &shell.snapshot;
    let path = member.worktree.path.clone();
    let key = format!("{}-{}", pod.slug, member.repo_name);
    let now = snapshot.minute as f64 * 60.0;
    let group = SharedString::from(format!("member-row-{}-{key}", pod.project_id));
    // Under the pointer the row offers its two ways out; their room is kept, so nothing moves.
    let ways = div()
        .flex()
        .flex_none()
        .opacity(0.0)
        .group_hover(group.clone(), |style| style.opacity(1.0))
        .child(open_button(
            shell,
            format!("member-cursor-{key}"),
            OpensIn::Cursor,
            vec![path.clone()],
            "Open this worktree in Cursor",
            24.0,
            cx,
        ))
        .child(open_button(
            shell,
            format!("member-terminal-{key}"),
            OpensIn::Terminal,
            vec![path.clone()],
            "Open a terminal in this worktree",
            24.0,
            cx,
        ));
    let row = div()
        .id(SharedString::from(format!("member-{key}")))
        .group(group)
        .flex()
        .items_center()
        .gap(pt(6.0))
        .h(pt(24.0))
        .px(pt(4.0))
        .rounded(pt(5.0))
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.08)))
        .child(icon("box").size(pt(13.0)).text_color(palette.tertiary()))
        .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(member.repo_name.clone()))
        .children(crate::badges::window_dot(
            palette,
            format!("member-window-{key}"),
            snapshot.windows.get(&path),
            snapshot.windows_readable,
        ))
        .child(div().flex_1())
        // The buttons sit left of the lock and the status, which stay at the edge.
        .child(ways)
        .children(crate::badges::ownership(palette, format!("member-lock-{key}"), snapshot.locks.get(&path), now))
        .child(status_summary(palette, snapshot.statuses.get(&path)))
        .on_click(cx.listener({
            let path = path.clone();
            move |this, _, window, cx| {
                cx.stop_propagation();
                this.run(Act::OpenWorktree { path: path.clone() }, window, cx)
            }
        }));
    // The pull request gets its own line, so it is cut short instead of wrapping.
    let pull = snapshot.pulls.get(&path).and_then(|list| list.first()).map(|pr| {
        div().flex().pl(pt(18.0)).pb(pt(2.0)).w_full().child(crate::badges::pull_badge(
            shell,
            format!("member-pull-{key}"),
            pr,
            crate::badges::PullStyle::Line,
            cx,
        ))
    });
    div().flex().flex_col().gap(pt(1.0)).child(row).children(pull)
}

/// A pod at a glance.
/// What a pod's tile says under the pointer: what a click does, and what its marks mean.
pub fn tile_help(pinned: bool, wants_attention: bool, choosing: bool) -> String {
    let mut lines = vec![if choosing {
        "Click to choose this pod, or to leave it out.".to_string()
    } else {
        "Click for this pod’s Workbench: its agent sessions, terminals, servers and changes. The buttons open it in Cursor or a terminal."
            .to_string()
    }];
    if pinned {
        lines.push("Pinned: it stays first, whatever the order.".to_string());
    }
    if wants_attention {
        lines.push("An agent here finished or stopped and has not been looked at. Opening its session clears the mark.".to_string());
    }
    lines.join("\n")
}

/// The shadow of a card under the pointer.
pub(crate) fn lifted() -> Vec<gpui::BoxShadow> {
    vec![gpui::BoxShadow {
        color: gpui::black().opacity(0.14),
        offset: gpui::point(gpui::px(0.0), gpui::px(2.0)),
        blur_radius: gpui::px(10.0),
        spread_radius: gpui::px(0.0),
        inset: false,
    }]
}

fn tile(shell: &Shell, pod: &Pod, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let snapshot = &shell.snapshot;
    let (project, slug) = (pod.project_id, pod.slug.clone());
    let member_paths: Vec<String> = pod.members.iter().map(|member| member.worktree.path.clone()).collect();
    let open_tab = shell.selection.open.iter().any(|target| matches!(target, baboon_core::panes::Target::Pod { project_id, slug } if *project_id == pod.project_id && *slug == pod.slug));

    let marked = shell.wants_attention(&member_paths);
    let mut head = div().flex().flex_col().flex_1().min_w_0().gap(pt(6.0));
    if !pod.issues().is_empty() {
        let mut chips = div().flex().flex_wrap().gap(pt(4.0));
        for issue in pod.issues() {
            chips = chips.child(issue_chip(palette, format!("tile-issue-{project}-{slug}-{}", issue.identifier), issue, cx));
        }
        head = head.child(chips);
    }
    head = head.child(
        div()
            .flex()
            .items_start()
            .gap(pt(6.0))
            .when(pod.is_pinned(), |this| this.child(icon("pin-fill").size(pt(12.0)).mt(pt(4.0)).text_color(palette.secondary())))
            // An agent in the pod finished or stopped, and has not been looked at since.
            .when(marked, |this| this.child(crate::motion::mark(shell).mt(pt(5.0))))
            .child(div().min_w_0().line_clamp(2).text_size(pt(13.0)).font_weight(FontWeight::BOLD).child(pod.name())),
    );

    let mut members = div().flex().flex_col().gap(pt(2.0));
    if pod.is_missing_on_disk() {
        members = members.child(
            div()
                .flex()
                .items_center()
                .gap(pt(5.0))
                .text_size(pt(12.0))
                .text_color(palette.orange())
                .child(icon("warning").size(pt(13.0)).text_color(palette.orange()))
                .child("Worktrees not found on disk"),
        );
    }
    for member in &pod.members {
        members = members.child(member_row(shell, pod, member, cx));
    }

    let live = snapshot.live_summary(pod.members.iter().map(|member| member.worktree.path.as_str()));
    let running = crate::controls::live_label(shell, &live, 12.0);
    let spent = crate::indicators::spend_label(palette, &crate::indicators::spend_in(shell, &member_paths), 11.5);
    let (pin_project, pin_slug) = (project, slug.clone());
    let group = SharedString::from(format!("tile-{project}-{slug}"));
    let foot = div()
        .flex()
        .items_center()
        .gap(pt(6.0))
        .text_color(palette.secondary())
        .child(icon("branch").size(pt(13.0)).text_color(palette.secondary()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_ellipsis_middle()
                .overflow_hidden()
                .whitespace_nowrap()
                .font_family(crate::terminal::FONT)
                .text_size(pt(11.5))
                .child(pod.branch().unwrap_or_else(|| "detached HEAD".into())),
        )
        // Quiet until the pointer is on the tile.
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(2.0))
                .opacity(0.55)
                .group_hover(group.clone(), |style| style.opacity(1.0))
                .child(open_button(
                    shell,
                    format!("tile-cursor-{slug}"),
                    OpensIn::Cursor,
                    member_paths.clone(),
                    "Open the pod in Cursor",
                    26.0,
                    cx,
                ))
                .child(open_button(
                    shell,
                    format!("tile-terminal-{slug}"),
                    OpensIn::Terminal,
                    member_paths.clone(),
                    "Open a terminal in each worktree",
                    26.0,
                    cx,
                ))
                .child(
                    icon_button(palette, SharedString::from(format!("tile-more-{slug}")), "more", 14.0)
                        .tip(palette, "More for this pod")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            let Some(items) = this.pod(pin_project, &pin_slug).map(|pod| crate::pod_menu::pod(this, pod)) else {
                                return;
                            };
                            this.open_menu(window.mouse_position(), items, cx);
                        })),
                ),
        );

    let (menu_project, menu_slug) = (project, slug.clone());
    let (choosing, chosen, missing) = (shell.pod_selection.active(), shell.pod_selection.contains(pod), pod.is_missing_on_disk());
    // The pod's Cursor windows as the window's own dots: there while a window is up, and the
    // one that opens it under the pointer. Under them, in words, the windows and the tab.
    let windows = crate::badges::windows_of(&snapshot.windows, member_paths.iter().map(String::as_str));
    let states: Vec<_> = member_paths.iter().map(|path| snapshot.windows.get(path)).collect();
    let controls = (!choosing && !missing && snapshot.windows_readable)
        .then(|| crate::badges::window_controls(shell, &format!("tile-windows-{slug}"), group.clone(), &member_paths, windows, cx));
    let target = baboon_core::panes::Target::Pod { project_id: project, slug: slug.clone() };
    let badges: Vec<AnyElement> = crate::badges::pod_windows(palette, &states, snapshot.windows_readable)
        .map(IntoElement::into_any_element)
        .into_iter()
        .chain(crate::badges::tab_badge(shell, format!("tile-tab-{project}-{slug}"), &target, cx).map(IntoElement::into_any_element))
        .collect();
    let windows = (snapshot.windows_readable && windows.is_open()).then_some(&windows);
    let edge = tile_edge(palette, chosen, marked, windows, open_tab);
    let hover_edge = palette.accent.opacity(0.5);
    let deeper = lifted();
    card(palette, 14.0)
        .id(SharedString::from(format!("tile-{project}-{slug}")))
        .group(group)
        .tip(palette, tile_help(pod.is_pinned(), marked, choosing))
        .flex()
        .flex_col()
        .gap(pt(8.0))
        .p(pt(14.0))
        .min_h(pt(172.0))
        .cursor_pointer()
        .shadow_sm()
        .relative()
        // The edge says a state where there is one, and answers the pointer where there is none.
        .hover(move |style| if edge.is_none() { style.border_color(hover_edge).shadow(deeper) } else { style.shadow(deeper) })
        // The whole tile is lit while an agent's finished work in it has not been looked at.
        .when(edge.is_some_and(|(_, says)| says == "unseen"), |this| {
            let (wash, _) = crate::motion::halo(palette, &shell.motion);
            this.child(div().absolute().top_0().left_0().size_full().rounded(pt(13.0)).bg(wash))
        })
        .when_some(edge, |this, (tint, says)| {
            let tint = if says == "unseen" { crate::motion::halo(palette, &shell.motion).1 } else { tint };
            // Drawn over the card rather than as its own border, so a thicker edge moves nothing.
            this.border_color(gpui::transparent_black()).child(
                div()
                    .absolute()
                    .top(gpui::px(-1.0))
                    .left(gpui::px(-1.0))
                    .right(gpui::px(-1.0))
                    .bottom(gpui::px(-1.0))
                    .rounded(pt(14.0))
                    .border(gpui::px(2.0))
                    .border_color(tint),
            )
        })
        .children((choosing && !missing).then(|| {
            // While choosing, every tile that can be chosen says whether it is, on its corner:
            // over the tile, so choosing moves nothing in it.
            div()
                .absolute()
                .top(pt(-6.0))
                .left(pt(-6.0))
                .bg(palette.editor)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(pt(18.0))
                .rounded_full()
                .border_1()
                .border_color(if chosen { palette.accent } else { palette.secondary() })
                .when(chosen, |this| this.bg(palette.accent).child(icon("check").size(pt(10.0)).text_color(palette.on_accent())))
        }))
        .child(
            div().flex().items_start().gap(pt(8.0)).child(head).child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .items_end()
                    .gap(pt(6.0))
                    .children(controls)
                    .children((!badges.is_empty()).then(|| div().flex().items_center().gap(pt(8.0)).children(badges))),
            ),
        )
        .child(div().flex_1())
        .child(members)
        // What runs in the pod, and what every session in its worktrees has spent.
        .children(
            (running.is_some() || spent.is_some())
                .then(|| div().flex().items_center().gap(pt(8.0)).child(div().flex().flex_1().min_w_0().children(running)).children(spent)),
        )
        .child(foot)
        // A click opens the pod; while choosing, it ticks the pod instead, and a ⌘-click starts
        // choosing with this pod. A pod whose folders are gone cannot be chosen.
        .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
            let act = if missing {
                Act::OpenPod { project, slug: slug.clone() }
            } else if this.pod_selection.active() {
                Act::Choose(ChooseAct::Toggle(project, slug.clone()))
            } else if crate::keys::command(&event.modifiers()) {
                Act::Choose(ChooseAct::Begin(Some((project, slug.clone()))))
            } else {
                Act::OpenPod { project, slug: slug.clone() }
            };
            this.run(act, window, cx)
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, window, cx| {
                let Some(items) = this.pod(menu_project, &menu_slug).map(|pod| crate::pod_menu::pod(this, pod)) else { return };
                // The tile's own menu: the project's, on the field around it, stays shut.
                cx.stop_propagation();
                this.open_menu(window.mouse_position(), items, cx);
            }),
        )
        .into_any_element()
}

/// A tile's own edge and what it says: chosen first, then work that finished and has not been
/// looked at, then the pod's windows (green up, orange all minimized), then a tab in the strip.
/// Without one the tile has the card's hairline.
fn tile_edge(
    palette: &Palette,
    chosen: bool,
    unseen: bool,
    windows: Option<&baboon_core::windows::WindowState>,
    open_tab: bool,
) -> Option<(gpui::Hsla, &'static str)> {
    match windows {
        _ if chosen => Some((palette.accent, "chosen")),
        _ if unseen => Some((palette.accent, "unseen")),
        Some(state) if state.all_minimized() => Some((palette.orange().opacity(0.7), "minimized")),
        Some(_) => Some((palette.green().opacity(0.7), "open")),
        None => open_tab.then(|| (palette.accent.opacity(0.7), "tab")),
    }
}

/// A ticket as a small button in its state's colour: a click opens it in its tracker.
fn issue_chip(palette: &Palette, id: String, issue: &IssueRef, cx: &mut Context<Shell>) -> gpui::Stateful<Div> {
    let tint = issue_tint(palette, issue);
    let url = issue.url.clone();
    let place = if issue.tracker == "jira" { "Jira" } else { "Linear" };
    div()
        .id(SharedString::from(id))
        .flex_none()
        .px(pt(9.0))
        .py(pt(4.0))
        .rounded(pt(12.0))
        .bg(tint.opacity(tint.a * 0.15))
        .text_size(pt(12.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tint)
        .cursor_pointer()
        .hover(move |style| style.bg(tint.opacity(tint.a * 0.28)))
        .active(move |style| style.bg(tint.opacity(tint.a * 0.38)))
        .child(issue.identifier.clone())
        .tip(palette, format!("{}\n{} · click to open in {place}", issue.title, issue.state_name))
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.run(Act::OpenUrl(url.clone()), window, cx)
        }))
}

/// A ticket's colour by where it stands in its workflow; for a state of a team's own, the
/// colour the tracker gives it. A near-white one says nothing, and is quiet instead.
pub(crate) fn issue_tint(palette: &Palette, issue: &IssueRef) -> gpui::Hsla {
    match issue.state_type.as_str() {
        "started" => palette.blue(),
        "completed" => palette.green(),
        "canceled" | "cancelled" => palette.tertiary(),
        "backlog" => palette.secondary(),
        _ => issue
            .state_color
            .as_deref()
            .filter(|colour| !colour.eq_ignore_ascii_case("#e2e2e2"))
            .and_then(|colour| u32::from_str_radix(colour.strip_prefix('#').filter(|digits| digits.len() == 6)?, 16).ok())
            .map_or(palette.secondary(), crate::theme::hex),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use baboon_core::windows::WindowState;

    fn ticket(state_type: &str, colour: Option<&str>) -> IssueRef {
        IssueRef {
            id: "1".into(),
            identifier: "DEMO-123".into(),
            title: "Fix login".into(),
            url: "https://tracker.test/DEMO-123".into(),
            branch_name: String::new(),
            state_name: "Any".into(),
            state_type: state_type.into(),
            state_color: colour.map(str::to_string),
            assignee_name: None,
            tracker: "linear".into(),
            extra: Default::default(),
        }
    }

    #[test]
    fn a_ticket_wears_its_states_colour_and_a_teams_own_states_the_trackers() {
        let palette = Palette::standard();
        let tint = |state: &str, colour: Option<&str>| issue_tint(&palette, &ticket(state, colour));
        assert_eq!(tint("started", Some("#f2c94c")), palette.blue(), "work under way is one colour in every team");
        assert_eq!(tint("completed", None), palette.green());
        assert_eq!(tint("unstarted", Some("#ff8800")), crate::theme::hex(0xff8800));
        // Nothing usable: quiet, never a guess.
        for colour in [None, Some("#E2E2E2"), Some("orange"), Some("#12")] {
            assert_eq!(tint("unstarted", colour), palette.secondary(), "{colour:?}");
        }
    }

    #[test]
    fn a_tiles_edge_says_the_strongest_thing_about_it() {
        let palette = Palette::standard();
        let said =
            |chosen, unseen, windows: Option<&WindowState>, tab| tile_edge(&palette, chosen, unseen, windows, tab).map(|(_, says)| says);
        let (up, down) = (WindowState { open: 2, minimized: 1 }, WindowState { open: 2, minimized: 2 });
        assert_eq!(said(true, true, Some(&up), true), Some("chosen"));
        assert_eq!(said(false, true, Some(&up), true), Some("unseen"), "finished work outshines an open window");
        assert_eq!(said(false, false, Some(&up), true), Some("open"));
        assert_eq!(said(false, false, Some(&down), true), Some("minimized"));
        assert_eq!(said(false, false, None, true), Some("tab"));
        assert_eq!(said(false, false, None, false), None);
    }
}

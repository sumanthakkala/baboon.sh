//! The projects in the top bar: a button that says which one the pages show, or that they show
//! all of them; the list behind it; and the sheet where projects are edited and removed.

use crate::controls::{icon_button, pill_button, tag};
use crate::icons::icon;
use crate::project_sheet::ProjectAct;
use crate::sheets::{card, foot, ground, head};
use crate::shell::{Act, Shell};
use crate::store::Snapshot;
use crate::theme::pt;
use crate::tip::Tipped;
use baboon_core::models::Project;
use baboon_core::pods_page::ProjectScope;
use gpui::{div, prelude::*, px, AnyElement, Context, Div, FontWeight, Hsla, MouseButton, SharedString, Stateful, Window};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq)]
pub enum ProjectsAct {
    /// Opens the list, or puts it away.
    Menu,
    /// One project on the pages, or every one of them.
    Pick(Option<Uuid>),
    Manage,
    /// Escape: out of the question, then out of the sheet or the list.
    Back,
    Done,
    AskRemove(Uuid),
    Keep,
    Remove(Uuid),
}

#[derive(Default)]
pub struct ProjectsView {
    pub menu: bool,
    pub managing: bool,
    /// The project whose removal is being asked about.
    pub removing: Option<Uuid>,
}

impl ProjectsView {
    pub fn shown(&self) -> bool {
        self.menu || self.managing
    }
}

/// What the button says: the project the pages show, or that they show all.
pub fn showing(snapshot: &Snapshot) -> String {
    match snapshot.selected() {
        Some(_) if snapshot.scope == ProjectScope::All => ProjectScope::All.title().to_string(),
        Some(project) => project.name.clone(),
        None => "Baboon.sh".to_string(),
    }
}

/// How many pods a project has; `None` until it has been scanned.
fn pods(snapshot: &Snapshot, id: Uuid) -> Option<usize> {
    snapshot.groups.iter().chain(&snapshot.elsewhere).find(|group| group.project.id == id).map(|group| group.pods.len())
}

fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// What a project holds, in a line.
pub fn holds(snapshot: &Snapshot, project: &Project) -> String {
    let repos = counted(project.repos.len(), "repository", "repositories");
    match pods(snapshot, project.id) {
        Some(count) => format!("{repos} · {}", counted(count, "pod", "pods")),
        None => repos,
    }
}

fn short(path: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    match path.strip_prefix(&home) {
        Some(rest) if !home.is_empty() => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// A project's face: its first letter in its own colour, the same in the list and the sheet.
fn face(index: usize, name: &str, size: f32) -> Div {
    let tint = crate::workbench::sidebar::repository_tint(index);
    let letter = name.trim().chars().next().map(|letter| letter.to_uppercase().to_string()).unwrap_or_default();
    tile(tint, size).text_size(pt(size * 0.46)).font_weight(FontWeight::BOLD).text_color(tint).child(letter)
}

fn tile(tint: Hsla, size: f32) -> Div {
    div().flex().flex_none().items_center().justify_center().size(pt(size)).rounded(pt(size * 0.26)).bg(tint.opacity(0.18))
}

/// The top bar's button.
pub fn button(shell: &Shell, cx: &mut Context<Shell>) -> Stateful<Div> {
    let palette = &shell.palette;
    let open = shell.projects.menu;
    let all = shell.snapshot.scope == ProjectScope::All && shell.snapshot.selected().is_some();
    div()
        .id("project-switcher")
        .tip(palette, "Projects\nShow one, show all, or manage them")
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(6.0))
        .h(pt(28.0))
        .px(pt(11.0))
        .max_w(pt(240.0))
        .rounded_full()
        .bg(palette.primary(if open { 0.12 } else { 0.06 }))
        .border_1()
        .border_color(if open { palette.accent.opacity(0.6) } else { palette.primary(0.1) })
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.1)))
        .child(icon(if all { "grid" } else { "folder" }).size(pt(13.0)).text_color(palette.accent))
        .child(div().truncate().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).child(showing(&shell.snapshot)))
        .child(icon("chevron-updown").size(pt(10.0)).text_color(palette.secondary()))
        .on_click(cx.listener(|this, _, window, cx| this.run(Act::Projects(ProjectsAct::Menu), window, cx)))
}

type Click = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App)>;

fn does(cx: &mut Context<Shell>, act: Act) -> Click {
    Box::new(cx.listener(move |this: &mut Shell, _: &gpui::ClickEvent, window, cx| this.run(act.clone(), window, cx)))
}

/// One line of the list: a face, two lines of words, a tick on what the pages show.
fn line(shell: &Shell, id: String, face: Div, title: String, about: String, end: String, chosen: bool) -> Stateful<Div> {
    let palette = &shell.palette;
    div()
        .id(SharedString::from(id))
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(11.0))
        .w_full()
        .h(pt(50.0))
        .px(pt(9.0))
        .rounded(pt(8.0))
        .cursor_pointer()
        .when(chosen, |this| this.bg(crate::controls::selection(palette)))
        .when(!chosen, |this| this.hover(|style| style.bg(palette.primary(0.07))))
        .child(face)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(pt(1.0))
                .child(div().truncate().text_size(pt(13.5)).font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().truncate().text_size(pt(11.0)).text_color(palette.secondary()).child(about)),
        )
        .child(div().flex_none().text_size(pt(11.0)).text_color(palette.secondary()).child(end))
        .child(div().flex_none().w(pt(14.0)).children(chosen.then(|| icon("check").size(pt(13.0)).text_color(palette.accent))))
}

/// The list under the button. Everything else is covered while it is open, so a press anywhere
/// off it only puts it away.
pub fn menu(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    if !shell.projects.menu {
        return None;
    }
    let palette = &shell.palette;
    let snapshot = &shell.snapshot;
    let all = snapshot.scope == ProjectScope::All;
    let mut list = div().id("projects-list").flex().flex_col().gap(pt(2.0)).min_h_0().max_h(pt(420.0)).overflow_y_scroll().p(pt(7.0));
    if snapshot.projects.len() > 1 {
        let grid = tile(palette.accent, 30.0).child(icon("grid").size(pt(15.0)).text_color(palette.accent));
        let about = "Every project, each under its own name".to_string();
        let end = counted(snapshot.projects.len(), "project", "projects");
        list = list
            .child(
                line(shell, "projects-all".into(), grid, ProjectScope::All.title().into(), about, end, all)
                    .on_click(does(cx, Act::Projects(ProjectsAct::Pick(None)))),
            )
            .child(div().flex_none().h(px(1.0)).my(pt(4.0)).mx(pt(9.0)).bg(palette.primary(0.1)));
    }
    for (index, project) in snapshot.projects.iter().enumerate() {
        let chosen = !all && snapshot.selected_project == Some(project.id);
        let end = pods(snapshot, project.id).map(|count| counted(count, "pod", "pods")).unwrap_or_default();
        list = list.child(
            line(
                shell,
                format!("projects-pick-{}", project.id),
                face(index, &project.name, 30.0),
                project.name.clone(),
                short(&project.root_path),
                end,
                chosen,
            )
            .on_click(does(cx, Act::Projects(ProjectsAct::Pick(Some(project.id))))),
        );
    }
    if snapshot.projects.is_empty() {
        list = list.child(
            div()
                .px(pt(9.0))
                .py(pt(10.0))
                .text_size(pt(12.5))
                .text_color(palette.secondary())
                .child("No projects yet. A project is a folder that holds your git repositories."),
        );
    }
    let bar = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(8.0))
        .px(pt(12.0))
        .py(pt(10.0))
        .border_t_1()
        .border_color(palette.primary(0.1))
        .child(pill_button(palette, "projects-new", Some("plus"), "New Project…", false).on_click(does(cx, Act::Project(ProjectAct::New))))
        .child(div().flex_1())
        .when(!snapshot.projects.is_empty(), |this| {
            this.child(
                pill_button(palette, "projects-manage", Some("sliders"), "Manage Projects…", false)
                    .on_click(does(cx, Act::Projects(ProjectsAct::Manage))),
            )
        });
    let sheet = div()
        .id("projects-menu")
        .occlude()
        .absolute()
        .left(px(crate::topbar::TRAFFIC_LIGHTS))
        .top(pt(crate::topbar::HEIGHT - 3.0))
        .w(pt(370.0))
        .flex()
        .flex_col()
        .rounded(pt(12.0))
        .bg(ground(palette))
        .border_1()
        .border_color(palette.primary(0.16))
        .shadow_lg()
        .text_color(palette.text())
        .child(list)
        .child(bar);
    Some(
        div()
            .id("projects-away")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.run(Act::DismissMenu, window, cx)))
            .child(sheet.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()))
            .into_any_element(),
    )
}

/// Every project with what can be done to it.
pub fn manager(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    if !shell.projects.managing {
        return None;
    }
    let palette = &shell.palette;
    let snapshot = &shell.snapshot;
    let mut list = div().id("projects-managed").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().px(pt(12.0)).py(pt(8.0));
    for (index, project) in snapshot.projects.iter().enumerate() {
        let id = project.id;
        let row = div().flex().flex_none().items_center().gap(pt(12.0)).w_full().min_h(pt(62.0)).px(pt(10.0)).rounded(pt(9.0));
        if index > 0 {
            list = list.child(div().flex_none().h(px(1.0)).mx(pt(10.0)).bg(palette.primary(0.07)));
        }
        if shell.projects.removing == Some(id) {
            list = list.child(
                row.bg(palette.red().opacity(0.09))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .py(pt(9.0))
                            .gap(pt(2.0))
                            .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(format!("Remove “{}”?", project.name)))
                            .child(div().text_size(pt(11.5)).text_color(palette.secondary()).child(
                                "Its folder, repositories and worktrees stay on disk. The names and tickets given to its pods are forgotten.",
                            )),
                    )
                    .child(pill_button(palette, "projects-keep", None, "Cancel", false).on_click(does(cx, Act::Projects(ProjectsAct::Keep))))
                    .child(
                        crate::controls::tinted_button("projects-remove-yes", None, "Remove", palette.red())
                            .on_click(does(cx, Act::Projects(ProjectsAct::Remove(id)))),
                    ),
            );
            continue;
        }
        let current = snapshot.selected_project == Some(id);
        list = list.child(
            row.hover(|style| style.bg(palette.primary(0.04)))
                .child(face(index, &project.name, 36.0))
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
                                .gap(pt(7.0))
                                .child(div().truncate().text_size(pt(14.0)).font_weight(FontWeight::SEMIBOLD).child(project.name.clone()))
                                .when(current, |this| this.child(tag("current", palette.accent))),
                        )
                        .child(div().truncate().text_size(pt(11.5)).text_color(palette.secondary()).child(short(&project.root_path)))
                        .child(div().truncate().text_size(pt(11.0)).text_color(palette.tertiary()).child(holds(snapshot, project))),
                )
                .child(
                    icon_button(palette, SharedString::from(format!("projects-reveal-{id}")), "folder", 14.0)
                        .tip(palette, "Reveal in Finder")
                        .on_click(does(cx, Act::RevealInFinder(project.root_path.clone()))),
                )
                .child(
                    icon_button(palette, SharedString::from(format!("projects-edit-{id}")), "pencil", 14.0)
                        .tip(palette, "Edit: its name, its folder, what new pods start from")
                        .on_click(does(cx, Act::Project(ProjectAct::Edit(id)))),
                )
                .child(
                    icon_button(palette, SharedString::from(format!("projects-remove-{id}")), "trash", 14.0)
                        .tip(palette, "Remove from Baboon.sh. Nothing on disk is touched.")
                        .on_click(does(cx, Act::Projects(ProjectsAct::AskRemove(id)))),
                ),
        );
    }
    if snapshot.projects.is_empty() {
        list = list.child(
            div()
                .py(pt(36.0))
                .text_center()
                .text_color(palette.secondary())
                .child("No projects. New Project… starts one from a folder that holds your git repositories."),
        );
    }
    let content = card(palette, "projects-sheet", 640.0)
        .child(head(
            palette,
            Some(("grid", palette.accent)),
            "Projects",
            17.0,
            Some("Each is a folder that holds git repositories. Removing one here touches nothing on disk.".into()),
            None,
        ))
        .child(list)
        .child(
            foot(palette)
                .child(
                    pill_button(palette, "projects-sheet-new", Some("plus"), "New Project…", false)
                        .on_click(does(cx, Act::Project(ProjectAct::New))),
                )
                .child(div().flex_1())
                .child(pill_button(palette, "projects-done", None, "Done", true).on_click(does(cx, Act::Projects(ProjectsAct::Done)))),
        );
    Some(
        div()
            .id("projects-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::black().opacity(if palette.dark { 0.45 } else { 0.25 }))
            .child(content)
            .into_any_element(),
    )
}

impl Shell {
    pub(crate) fn projects_act(&mut self, act: ProjectsAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            ProjectsAct::Menu => {
                self.projects.menu = !self.projects.menu;
                // Escape is heard here and not by a terminal behind.
                window.focus(&self.focus, cx);
            }
            ProjectsAct::Pick(picked) => {
                self.projects.menu = false;
                let scope = if picked.is_some() { ProjectScope::Current } else { ProjectScope::All };
                self.edit(|snapshot| {
                    snapshot.scope = scope;
                    snapshot.selected_project = picked.or(snapshot.selected_project);
                });
                self.selection.show_all_pods();
                self.keep_selection();
                self.ask(move |api| {
                    let selected = picked.is_some_and(|id| api.engine.select_project(id));
                    if api.engine.set_project_scope(scope) || selected {
                        api.refresh();
                    }
                });
            }
            ProjectsAct::Manage => {
                self.projects = ProjectsView { managing: true, ..Default::default() };
                window.focus(&self.focus, cx);
            }
            ProjectsAct::Back if self.projects.removing.is_some() => self.projects.removing = None,
            ProjectsAct::Back | ProjectsAct::Done => self.projects = ProjectsView::default(),
            ProjectsAct::AskRemove(id) => self.projects.removing = Some(id),
            ProjectsAct::Keep => self.projects.removing = None,
            ProjectsAct::Remove(id) => {
                self.projects.removing = None;
                self.forget_project(id);
            }
        }
        cx.notify();
    }

    /// Takes a project off the list. The one shown in its place is scanned at once: its pages
    /// would otherwise stay empty until the next Refresh.
    pub(crate) fn forget_project(&mut self, id: Uuid) {
        self.ask(move |api| {
            api.engine.remove_project(id);
            api.refresh();
        });
    }
}

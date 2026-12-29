//! What a pod and each of its worktrees can do, as menus: the same entries on a tile's
//! right-click and behind its "more" button. Cursor's windows on the folders (front, minimize,
//! restore, close), terminals, the Finder, each member as a submenu, a repository to add, the
//! tickets, renaming, and the end: forgetting a pod whose folders are gone, or deleting one.

use crate::input::{InputEvent, TextInput};
use crate::menu::MenuItem;
use crate::shell::{Act, Shell};
use crate::theme::pt;
use baboon_core::engine::{PodRequest, StepStatus};
use baboon_core::models::{Pod, PodMember, Worktree};
use baboon_core::operations::Progress;
use baboon_server::api::WindowsMove;
use gpui::{anchored, deferred, div, prelude::*, AnyElement, Context, Entity, FontWeight, Pixels, Point, Window};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq)]
pub enum PodAct {
    /// Cursor's windows on these folders.
    Windows {
        paths: Vec<String>,
        what: WindowsMove,
    },
    /// Each folder, shown in the Finder.
    Reveal(Vec<String>),
    /// One more repository of the project joins the pod, on the pod's branch.
    AddRepo {
        project: Uuid,
        slug: String,
        repo: String,
    },
    /// Folders named with the bare slug are moved to `<repo>.<slug>`.
    /// The old folder naming of several pods, put right one pod after another.
    RenameAllFolders(Vec<(Uuid, String)>),
    /// Asks first: their windows are closed, since their paths change.
    AskRenameAllFolders(Vec<(Uuid, String)>),
    RenameFolders {
        project: Uuid,
        slug: String,
    },
    /// Opens the field to name the pod again.
    Rename {
        project: Uuid,
        slug: String,
    },
    /// A pod whose folders are gone leaves the list.
    Forget {
        project: Uuid,
        slug: String,
    },
    ClearLock(String),
    /// Names a space again from its tab's head: the same field a pod is named in.
    RenameSpace(Uuid),
}

/// A project's own menu, the same from its section's right-click and from the empty space of
/// a page that shows one project: what can be started in it, its routines, the way to its
/// folder, and its settings.
/// Anything with a path reaches the Finder in one wording: "Reveal in Finder", "Copy Path",
/// and the path from `root` when it is inside it.
pub fn finder(path: &str, root: Option<&str>) -> Vec<MenuItem> {
    let mut items = vec![
        MenuItem::action("Reveal in Finder", Act::RevealInFinder(path.to_string())),
        MenuItem::action("Copy Path", Act::CopyText(path.to_string())),
    ];
    if let Some(relative) = root.and_then(|root| path.strip_prefix(&format!("{root}/"))) {
        items.push(MenuItem::action("Copy Relative Path", Act::CopyText(relative.to_string())));
    }
    items
}

pub fn project(shell: &Shell, project: &baboon_core::models::Project) -> Vec<MenuItem> {
    use crate::project_sheet::ProjectAct;
    use crate::repo_sheets::RepoAct;
    use crate::routines::RoutinesAct;
    let id = project.id;
    let name = &project.name;
    let current = shell.snapshot.selected_project == Some(id);
    // A sheet that works on the current project is opened once this one is current.
    let here = |act: Act| if current { act } else { Act::Chain(vec![Act::SelectProject(id), act]) };
    let mut routines: Vec<MenuItem> = shell
        .routines
        .rows
        .iter()
        .filter(|row| row.routine.project_id == id)
        .map(|row| {
            let reason = row.unavailable.as_ref().map(|reason| format!(" — {reason}")).unwrap_or_default();
            MenuItem::action(format!("Run “{}”{reason}", row.routine.name), Act::Routines(RoutinesAct::Run(row.routine.id)))
                .enabled(row.unavailable.is_none())
        })
        .collect();
    if !routines.is_empty() {
        routines.push(MenuItem::Separator);
    }
    routines.push(MenuItem::action("New Routine…", here(Act::Routines(RoutinesAct::New))));
    routines.push(MenuItem::action("Show Routines", here(Act::SetKind(baboon_core::pods_page::PodKind::Routines))));
    let mut items = vec![
        MenuItem::action(format!("New Pod in “{name}”…"), Act::Sheet(crate::sheets::SheetAct::NewPod(Some(id)))),
        MenuItem::action(format!("New Repository in “{name}”…"), here(Act::Repo(RepoAct::New))),
        MenuItem::action(format!("Clone from GitHub into “{name}”…"), here(Act::Repo(RepoAct::Explore))),
        MenuItem::submenu("Routines", routines),
        MenuItem::Separator,
        MenuItem::action("Refresh", Act::Refresh),
    ];
    if !current {
        items.push(MenuItem::action(format!("Switch to “{name}”"), Act::SelectProject(id)));
    }
    items.push(MenuItem::Separator);
    items.push(MenuItem::action("Reveal Root in Finder", Act::RevealInFinder(project.root_path.clone())));
    items.push(MenuItem::action("Copy Path", Act::CopyText(project.root_path.clone())));
    items.push(MenuItem::Separator);
    items.push(MenuItem::action(format!("Edit “{name}”…"), Act::Project(ProjectAct::Edit(id))));
    items.push(MenuItem::action(
        format!("Remove “{name}” from Baboon.sh…"),
        Act::Chain(vec![Act::Project(ProjectAct::Edit(id)), Act::Project(ProjectAct::AskRemove)]),
    ));
    items
}

/// A pod being named again: a field where the menu was.
pub struct Rename {
    /// A space being named rather than a pod: `project` and `slug` say nothing then.
    pub space: Option<Uuid>,
    pub project: Uuid,
    pub slug: String,
    pub position: Point<Pixels>,
    pub input: Entity<TextInput>,
}

fn tracker_title(tracker: &str) -> &'static str {
    match tracker {
        "jira" => "Jira",
        _ => "Linear",
    }
}

/// The entries about Cursor's windows on some folders: one window or several.
fn window_entries(shell: &Shell, paths: &[String], plural: bool) -> Vec<MenuItem> {
    let known: Vec<_> = paths.iter().filter_map(|path| shell.snapshot.windows.get(path)).collect();
    let open: usize = known.iter().map(|state| state.open).sum();
    let minimized: usize = known.iter().map(|state| state.minimized).sum();
    let windows = |what| Act::Pod(PodAct::Windows { paths: paths.to_vec(), what });
    let noun = if plural { "Windows" } else { "Window" };
    if open == 0 {
        return vec![MenuItem::action("Open in Cursor", Act::OpenInCursor(paths.to_vec()))];
    }
    vec![
        MenuItem::action("Bring to Front", windows(WindowsMove::Front)),
        if minimized == open {
            MenuItem::action(format!("Restore {noun}"), windows(WindowsMove::Restore))
        } else {
            MenuItem::action(format!("Minimize {noun}"), windows(WindowsMove::Minimize))
        },
        MenuItem::action(format!("Close {noun}"), windows(WindowsMove::Close)),
        MenuItem::action("Open Again in Cursor", Act::OpenInCursor(paths.to_vec())),
    ]
}

/// One member of a pod: its window, its folder, its lock, and leaving the pod.
fn member(shell: &Shell, member: &PodMember) -> Vec<MenuItem> {
    let path = member.worktree.path.clone();
    let mut items = window_entries(shell, std::slice::from_ref(&path), false);
    items.push(MenuItem::Separator);
    items.push(MenuItem::action("Reveal in Finder", Act::RevealInFinder(path.clone())));
    items.push(MenuItem::action("Open in Terminal", Act::OpenInTerminal(vec![path.clone()])));
    items.push(MenuItem::action("Copy Path", Act::CopyText(path.clone())));
    if let Some(pr) = shell.snapshot.pulls.get(&path).and_then(|list| list.first()) {
        items.push(MenuItem::action(format!("Open Pull Request #{} on GitHub", pr.number), Act::OpenUrl(pr.url.clone())));
    }
    if shell.snapshot.stale_locks.contains(&path) {
        items.push(MenuItem::action("Remove Leftover Lock", Act::Pod(PodAct::ClearLock(path.clone()))));
    }
    items.push(MenuItem::Separator);
    items.push(MenuItem::action("Remove from Pod…", Act::Repos(crate::repos::ReposAct::Delete { path, branch: false })));
    items
}

/// Everything a pod can do.
pub fn pod(shell: &Shell, pod: &Pod) -> Vec<MenuItem> {
    let (project, slug) = (pod.project_id, pod.slug.clone());
    let paths = pod.member_paths();
    let missing = pod.is_missing_on_disk();
    let mut items = vec![MenuItem::action("Open Workbench", Act::OpenPod { project, slug: slug.clone() }), MenuItem::Separator];
    items.extend(window_entries(shell, &paths, true));
    items.push(MenuItem::action("Open a Terminal in Each Worktree", Act::OpenInTerminal(paths.clone())).enabled(!missing));
    items.push(
        MenuItem::action(
            if paths.len() == 1 { "Reveal in Finder".to_string() } else { format!("Reveal {} Worktrees in Finder", paths.len()) },
            Act::Pod(PodAct::Reveal(paths.clone())),
        )
        .enabled(!paths.is_empty()),
    );
    items.push(MenuItem::Separator);
    items.push(MenuItem::action(if pod.is_pinned() { "Unpin" } else { "Pin to Top" }, Act::TogglePin { project, slug: slug.clone() }));
    // Folders named the old way, with the slug alone: their windows cannot be told apart.
    if !pod.legacy_members().is_empty() {
        items.push(MenuItem::action("Rename Folders to repo.slug", Act::Pod(PodAct::RenameFolders { project, slug: slug.clone() })));
    }
    items.push(MenuItem::Separator);
    for each in &pod.members {
        items.push(MenuItem::submenu(each.repo_name.clone(), member(shell, each)));
    }
    // The project's repositories the pod has no worktree of; a detached pod has no branch to
    // make one on.
    if let Some(owner) = shell.snapshot.project(project).filter(|_| pod.branch().is_some()) {
        let absent: Vec<MenuItem> = owner
            .repos
            .iter()
            .filter(|repo| !pod.members.iter().any(|member| member.repo_name == repo.name))
            .map(|repo| {
                MenuItem::action(repo.name.clone(), Act::Pod(PodAct::AddRepo { project, slug: slug.clone(), repo: repo.name.clone() }))
            })
            .collect();
        if !absent.is_empty() {
            items.push(MenuItem::submenu("Add Repository", absent));
        }
    }
    if !pod.issues().is_empty() {
        items.push(MenuItem::Separator);
        for issue in pod.issues() {
            items.push(MenuItem::action(
                format!("Open {} in {}", issue.identifier, tracker_title(&issue.tracker)),
                Act::OpenUrl(issue.url.clone()),
            ));
        }
    }
    items.push(MenuItem::Separator);
    items.push(MenuItem::action("Rename…", Act::Pod(PodAct::Rename { project, slug: slug.clone() })));
    items.push(MenuItem::action("Copy Branch Name", Act::CopyText(pod.branch().unwrap_or_default())).enabled(pod.branch().is_some()));
    items.push(MenuItem::Separator);
    items.push(if missing {
        MenuItem::action("Forget Pod", Act::Pod(PodAct::Forget { project, slug }))
    } else {
        MenuItem::action("Delete Pod…", Act::Sheet(crate::sheets::SheetAct::DeletePod { project, slug }))
    });
    items
}

/// One worktree on its own: a row of the Repositories page.
pub fn worktree(shell: &Shell, worktree: &Worktree) -> Vec<MenuItem> {
    let path = worktree.path.clone();
    let mut items = vec![MenuItem::action("Open Workbench", Act::OpenAround { path: path.clone() }), MenuItem::Separator];
    items.extend(window_entries(shell, std::slice::from_ref(&path), true));
    items.push(MenuItem::Separator);
    items.push(MenuItem::action("Reveal in Finder", Act::RevealInFinder(path.clone())));
    items.push(MenuItem::action("Open in Terminal", Act::OpenInTerminal(vec![path.clone()])));
    items.push(MenuItem::action("Copy Path", Act::CopyText(path.clone())));
    if let Some(pr) = shell.snapshot.pulls.get(&path).and_then(|list| list.first()) {
        items.push(MenuItem::action(format!("Open Pull Request #{} on GitHub", pr.number), Act::OpenUrl(pr.url.clone())));
    }
    if let Some(branch) = &worktree.branch {
        items.push(MenuItem::action("Copy Branch Name", Act::CopyText(branch.clone())));
    }
    if shell.snapshot.stale_locks.contains(&path) {
        items.push(MenuItem::action("Remove Leftover Lock", Act::Pod(PodAct::ClearLock(path.clone()))));
    }
    if !worktree.is_main {
        items.push(MenuItem::Separator);
        items.push(MenuItem::action("Delete Worktree…", Act::Repos(crate::repos::ReposAct::AskDelete { path })));
    }
    items
}

impl Shell {
    pub fn pod_act(&mut self, act: PodAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            PodAct::Windows { paths, what } => self.ask(move |api| {
                let _ = api.drive_windows(&paths, what);
            }),
            PodAct::Reveal(paths) => {
                // Finder is asked off this thread; nothing waits on it.
                cx.background_executor()
                    .spawn(async move {
                        for path in paths {
                            baboon_core::platform::reveal(&path);
                        }
                    })
                    .detach();
            }
            PodAct::AddRepo { project, slug, repo } => {
                let Some(pod) = self.pod(project, &slug).cloned() else { return };
                let Some(config) = self.snapshot.project(project).and_then(|project| project.repo(&repo)).cloned() else { return };
                let Some(branch) = pod.branch() else { return };
                let request = PodRequest {
                    slug: slug.clone(),
                    name: pod.name(),
                    branch,
                    issues: pod.issues().to_vec(),
                    repos: vec![config],
                    base_branch: String::new(),
                };
                let log = self.operations.begin(
                    Progress::titled("Adding repository", "Repository added", &pod.name(), &[repo.as_str()]),
                    true,
                    true,
                );
                self.sheet = Some(crate::sheets::Sheet::Operation);
                self.ask(move |api| {
                    let steps = api.engine.create_pod_logged(project, &request, &log);
                    if steps.iter().any(|step| step.status == StepStatus::Done) {
                        log.set_pod(project, &request.slug);
                    }
                    log.finish();
                    api.refresh_activity(true);
                });
                self.watch_operations(cx);
            }
            PodAct::AskRenameAllFolders(pods) => {
                let count = pods.len();
                let items = vec![
                    MenuItem::Header(format!(
                        "Rename the worktree folders of {count} pod{}? Cursor and terminal windows on them are closed first, since their paths change. Nothing is lost: git moves the folders.",
                        if count == 1 { "" } else { "s" }
                    )),
                    MenuItem::action("Close Their Windows and Rename", Act::Pod(PodAct::RenameAllFolders(pods))),
                ];
                self.open_menu(window.mouse_position(), items, cx);
            }
            PodAct::RenameAllFolders(pods) => {
                for (project, slug) in pods {
                    self.run(Act::Pod(PodAct::RenameFolders { project, slug }), window, cx);
                }
            }
            PodAct::RenameFolders { project, slug } => {
                let Some(pod) = self.pod(project, &slug) else { return };
                let moves: Vec<(String, String)> =
                    pod.legacy_members().iter().map(|member| (member.repo_name.clone(), member.worktree.path.clone())).collect();
                if moves.is_empty() {
                    return;
                }
                let mut titles: Vec<&str> = moves.iter().map(|(repo, _)| repo.as_str()).collect();
                titles.push("Projects");
                let log = self.operations.begin(Progress::titled("Renaming folders", "Folders renamed", &pod.name(), &titles), true, true);
                self.sheet = Some(crate::sheets::Sheet::Operation);
                self.ask(move |api| {
                    // Their windows show paths that are about to change: closed first.
                    let paths: Vec<String> = moves.iter().map(|(_, path)| path.clone()).collect();
                    if api.drive_windows(&paths, WindowsMove::Close).is_ok() {
                        std::thread::sleep(std::time::Duration::from_millis(500));
                    }
                    api.engine.rename_legacy_folders(project, &slug, &moves, &log);
                    log.finish();
                    api.refresh_activity(true);
                });
                self.watch_operations(cx);
            }
            PodAct::Rename { project, slug } => self.start_rename(None, project, slug, window, cx),
            PodAct::RenameSpace(id) => self.start_rename(Some(id), Uuid::nil(), String::new(), window, cx),
            PodAct::Forget { project, slug } => {
                self.selection.close_tab(&baboon_core::panes::Target::Pod { project_id: project, slug: slug.clone() });
                self.keep_selection();
                self.ask(move |api| {
                    api.engine.forget_pod_record(project, &slug);
                });
            }
            PodAct::ClearLock(path) => self.ask(move |api| {
                let _ = api.engine.clear_stale_lock(&path);
            }),
        }
        cx.notify();
    }

    /// A field where the menu was, holding the pod's name, all of it selected.
    fn start_rename(&mut self, space: Option<Uuid>, project: Uuid, slug: String, window: &mut Window, cx: &mut Context<Self>) {
        let name = match space {
            Some(id) => self.snapshot.spaces.iter().find(|(space, _)| space.id == id).map(|(space, _)| space.name.clone()),
            None => self.pod(project, &slug).map(Pod::name),
        };
        let Some(name) = name else { return };
        let position = window.mouse_position();
        let input = cx.new(|cx| {
            let mut input = TextInput::new(if space.is_some() { "Space name" } else { "Pod name" }, cx);
            input.set_text(&name, cx);
            input
        });
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| match event {
            InputEvent::Submitted(name) => {
                if let Some(rename) = this.rename.take() {
                    if let Some(id) = rename.space {
                        // A space keeps its name when the field is left empty.
                        let name = name.trim().to_string();
                        if !name.is_empty() {
                            this.ask(move |api| api.engine.rename_space(&id, &name));
                        }
                        cx.notify();
                        return;
                    }
                    let (project, slug, name) = (rename.project, rename.slug, name.clone());
                    // An empty name is the slug again.
                    this.ask(move |api| {
                        api.engine.rename_pod(project, &slug, &name);
                    });
                }
                cx.notify();
            }
            InputEvent::Cancelled => {
                this.rename = None;
                cx.notify();
            }
            InputEvent::Changed(_) => {}
        })
        .detach();
        window.focus(&gpui::Focusable::focus_handle(input.read(cx), cx), cx);
        input.update(cx, |input, cx| input.select_everything(window, cx));
        self.rename = Some(Rename { space, project, slug, position, input });
    }
}

/// The field a pod is being named in.
pub fn overlay(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let rename = shell.rename.as_ref()?;
    let palette = &shell.palette;
    let ground = if palette.dark { crate::theme::hex(0x262626) } else { crate::theme::hex(0xFDFDFD) };
    let card = div()
        .id("rename-pod")
        .occlude()
        .flex()
        .flex_col()
        .gap(pt(8.0))
        .w(pt(320.0))
        .p(pt(12.0))
        .rounded(pt(10.0))
        .bg(ground)
        .border_1()
        .border_color(palette.primary(0.14))
        .shadow_lg()
        .text_size(pt(13.0))
        .text_color(palette.text())
        .child(div().text_size(pt(11.0)).font_weight(FontWeight::SEMIBOLD).text_color(palette.tertiary()).child("RENAME POD"))
        .child(
            div()
                .px(pt(8.0))
                .h(pt(28.0))
                .flex()
                .items_center()
                .rounded(pt(6.0))
                .bg(palette.primary(0.06))
                .border_1()
                .border_color(palette.accent.opacity(0.6))
                .child(rename.input.clone()),
        )
        .child(
            div()
                .text_size(pt(11.0))
                .text_color(palette.tertiary())
                .child(baboon_core::say::said("Return renames · Esc cancels · empty is the slug again")),
        )
        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
            this.rename = None;
            cx.notify();
        }));
    Some(deferred(anchored().position(rename.position).snap_to_window().child(card)).with_priority(9).into_any_element())
}

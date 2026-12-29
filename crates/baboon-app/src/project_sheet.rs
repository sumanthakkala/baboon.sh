//! New Project and Edit Project: a name, the folder that holds the repositories, what each
//! repository starts a pod from, and the options every new worktree follows. Removing a
//! project forgets its entry and its pods' records; nothing on disk is touched.

use crate::controls::pill_button;
use crate::input::{InputEvent, TextInput};
use crate::sheets::{boxed, card, choice, foot, head, section};
use crate::shell::{Act, Shell};
use crate::theme::pt;
use crate::tip::Tipped;
use baboon_core::models::Project;
use gpui::{div, prelude::*, AnyElement, Context, Entity, SharedString, Subscription, Window};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq)]
pub enum ProjectAct {
    New,
    Edit(Uuid),
    Cancel,
    /// Asks for the root folder.
    Choose,
    Root(String),
    Rescan,
    /// Whether a repository is picked to begin with when a pod is made.
    Include(String),
    CopyEnv,
    Fetch,
    Save,
    AskRemove,
    Remove,
}

pub struct ProjectSheet {
    pub project: Project,
    pub is_edit: bool,
    pub name: Entity<TextInput>,
    pub suffix: Entity<TextInput>,
    /// Per repository: the base branch and the setup command.
    pub fields: HashMap<String, (Entity<TextInput>, Entity<TextInput>)>,
    pub confirming_remove: bool,
    _subscription: Subscription,
}

impl Shell {
    fn project_field(&self, hint: &str, text: &str, cx: &mut Context<Self>) -> Entity<TextInput> {
        let (placeholder, caret, selection) = (self.palette.tertiary(), self.palette.accent, self.palette.accent.opacity(0.3));
        let (hint, text) = (hint.to_string(), text.to_string());
        cx.new(|cx| {
            let mut input = TextInput::new(hint, cx);
            input.colors(placeholder, caret, selection);
            input.set_text(&text, cx);
            input
        })
    }

    fn project_open(&mut self, project: Project, is_edit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.project_field("Name", &project.name, cx);
        let suffix = self.project_field(".worktrees", &project.worktrees_suffix, cx);
        let subscription = cx.subscribe_in(&name, window, |this: &mut Shell, _, event: &InputEvent, window, cx| match event {
            InputEvent::Changed(_) => cx.notify(),
            InputEvent::Submitted(_) => this.run(Act::Project(ProjectAct::Save), window, cx),
            InputEvent::Cancelled => this.run(Act::Project(ProjectAct::Cancel), window, cx),
        });
        window.focus(&gpui::Focusable::focus_handle(name.read(cx), cx), cx);
        self.project_sheet = Some(ProjectSheet {
            project,
            is_edit,
            name,
            suffix,
            fields: HashMap::new(),
            confirming_remove: false,
            _subscription: subscription,
        });
        self.project_fields(cx);
    }

    /// A pair of fields for every repository listed that has none yet; the rest keep theirs,
    /// and what was typed in them.
    fn project_fields(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = &self.project_sheet else { return };
        let missing: Vec<(String, String, String)> = sheet
            .project
            .repos
            .iter()
            .filter(|repo| !sheet.fields.contains_key(&repo.name))
            .map(|repo| (repo.name.clone(), repo.base_branch.clone(), repo.setup_command.clone()))
            .collect();
        for (name, base, setup) in missing {
            let pair = (self.project_field("base: auto", &base, cx), self.project_field("setup command", &setup, cx));
            if let Some(sheet) = &mut self.project_sheet {
                sheet.fields.insert(name, pair);
            }
        }
    }

    /// The project as the sheet has it now: the chosen parts with what is typed in the fields.
    fn project_as_typed(&self, cx: &Context<Self>) -> Option<Project> {
        let sheet = self.project_sheet.as_ref()?;
        let mut project = sheet.project.clone();
        project.name = sheet.name.read(cx).text().trim().to_string();
        let suffix = sheet.suffix.read(cx).text().trim().to_string();
        if !suffix.is_empty() {
            project.worktrees_suffix = suffix;
        }
        for repo in &mut project.repos {
            if let Some((base, setup)) = sheet.fields.get(&repo.name) {
                repo.base_branch = base.read(cx).text().trim().to_string();
                repo.setup_command = setup.read(cx).text().trim().to_string();
            }
        }
        Some(project)
    }

    pub fn project_act(&mut self, act: ProjectAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            ProjectAct::New => self.project_open(Project::new("", ""), false, window, cx),
            ProjectAct::Edit(id) => {
                if let Some(project) = self.snapshot.projects.iter().find(|project| project.id == id).cloned() {
                    self.project_open(project, true, window, cx);
                }
            }
            ProjectAct::Cancel => {
                // Esc backs out of the question first.
                match &mut self.project_sheet {
                    Some(sheet) if sheet.confirming_remove => sheet.confirming_remove = false,
                    _ => {
                        self.project_sheet = None;
                        window.focus(&self.focus, cx);
                    }
                }
            }
            ProjectAct::Choose => {
                let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some("Use as Root".into()),
                });
                cx.spawn_in(window, async move |this, cx| {
                    if let Some(paths) = crate::choose::paths(chosen.await, &this, cx) {
                        if let Some(path) = paths.into_iter().next() {
                            let root = path.to_string_lossy().into_owned();
                            let _ = this
                                .update_in(cx, |shell: &mut Shell, window, cx| shell.run(Act::Project(ProjectAct::Root(root)), window, cx));
                        }
                    }
                })
                .detach();
                return;
            }
            ProjectAct::Root(root) => {
                let Some(sheet) = &mut self.project_sheet else { return };
                sheet.project.root_path = root.clone();
                // A project not yet named takes the folder's name.
                if sheet.name.read(cx).text().trim().is_empty() {
                    let name = std::path::Path::new(&root).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                    sheet.name.update(cx, |input, cx| input.set_text(&name, cx));
                }
                self.run(Act::Project(ProjectAct::Rescan), window, cx);
                return;
            }
            ProjectAct::Rescan => {
                let Some(project) = self.project_as_typed(cx) else { return };
                if project.root_path.is_empty() {
                    return;
                }
                let (root, suffix) = (project.root_path.clone(), project.worktrees_suffix.clone());
                cx.spawn(async move |this, cx| {
                    // Listing a folder is the disk's time, not the window's.
                    let found = cx
                        .background_executor()
                        .spawn(async move { baboon_core::git::discover_repos(std::path::Path::new(&root), &suffix).unwrap_or_default() })
                        .await;
                    let _ = this.update(cx, |shell: &mut Shell, cx| {
                        // Only for the folder it was asked about.
                        let Some(sheet) = &mut shell.project_sheet else { return };
                        if sheet.project.root_path != project.root_path {
                            return;
                        }
                        sheet.project.sync_repos(&found, true);
                        shell.project_fields(cx);
                        cx.notify();
                    });
                })
                .detach();
            }
            ProjectAct::Include(name) => {
                if let Some(repo) =
                    self.project_sheet.as_mut().and_then(|sheet| sheet.project.repos.iter_mut().find(|repo| repo.name == name))
                {
                    repo.include_by_default = !repo.include_by_default;
                }
            }
            ProjectAct::CopyEnv => {
                if let Some(sheet) = &mut self.project_sheet {
                    sheet.project.copy_env_files = !sheet.project.copy_env_files;
                }
            }
            ProjectAct::Fetch => {
                if let Some(sheet) = &mut self.project_sheet {
                    sheet.project.fetch_before_create = !sheet.project.fetch_before_create;
                }
            }
            ProjectAct::Save => {
                let Some(project) = self.project_as_typed(cx) else { return };
                if project.name.is_empty() || project.root_path.is_empty() {
                    return;
                }
                self.project_sheet = None;
                window.focus(&self.focus, cx);
                // Edited from the list of them all, a project does not become the current one.
                let current = self
                    .snapshot
                    .selected_project
                    .filter(|_| self.projects.managing && self.snapshot.projects.iter().any(|known| known.id == project.id));
                self.ask(move |api| {
                    api.engine.upsert_project(project);
                    if let Some(current) = current {
                        api.engine.select_project(current);
                    }
                });
            }
            ProjectAct::AskRemove => {
                if let Some(sheet) = &mut self.project_sheet {
                    sheet.confirming_remove = true;
                }
            }
            ProjectAct::Remove => {
                let Some(sheet) = self.project_sheet.take() else { return };
                window.focus(&self.focus, cx);
                self.forget_project(sheet.project.id);
            }
        }
        cx.notify();
    }
}

type Clicked = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App)>;

fn act(cx: &mut Context<Shell>, act: ProjectAct) -> Clicked {
    Box::new(cx.listener(move |this: &mut Shell, _: &gpui::ClickEvent, window, cx| this.run(Act::Project(act.clone()), window, cx)))
}

pub fn overlay(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let sheet = shell.project_sheet.as_ref()?;
    let palette = &shell.palette;
    let project = &sheet.project;
    let note = |text: String| div().text_size(pt(11.0)).text_color(palette.secondary()).child(text);
    let can_save = !sheet.name.read(cx).text().trim().is_empty() && !project.root_path.is_empty();

    let mut repos = div().flex().flex_col().gap(pt(6.0));
    if project.repos.is_empty() {
        repos = repos.child(div().text_size(pt(12.5)).text_color(palette.secondary()).child(if project.root_path.is_empty() {
            "Choose a root folder to discover repositories."
        } else {
            "No git repositories found in this folder."
        }));
    }
    for repo in &project.repos {
        let Some((base, setup)) = sheet.fields.get(&repo.name) else { continue };
        repos = repos.child(
            div()
                .flex()
                .items_center()
                .gap(pt(10.0))
                .child(
                    div().w(pt(190.0)).flex_none().child(
                        choice(palette, &format!("project-repo-{}", repo.name), repo.include_by_default, true, &repo.name, "")
                            .on_click(act(cx, ProjectAct::Include(repo.name.clone()))),
                    ),
                )
                .child(div().w(pt(130.0)).flex_none().flex().child(boxed(palette, base)))
                .child(boxed(palette, setup)),
        );
    }

    let body = div()
        .flex()
        .flex_col()
        .gap(pt(14.0))
        .px(pt(20.0))
        .py(pt(16.0))
        .child(div().flex().flex_col().gap(pt(5.0)).child(section("Name")).child(boxed(palette, &sheet.name)))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(pt(5.0))
                .child(section("Root folder"))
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
                                .font_family(crate::terminal::FONT)
                                .text_size(pt(11.5))
                                .text_color(if project.root_path.is_empty() { palette.secondary() } else { palette.text() })
                                .child(if project.root_path.is_empty() { "Not chosen".to_string() } else { project.root_path.clone() }),
                        )
                        .when(!project.root_path.is_empty(), |this| {
                            let root = project.root_path.clone();
                            this.child(
                                crate::controls::icon_button(palette, "project-reveal", "folder", 13.0)
                                    .tip(palette, "Reveal in Finder")
                                    .on_click(cx.listener(move |this, _, window, cx| this.run(Act::RevealInFinder(root.clone()), window, cx))),
                            )
                        })
                        .child(pill_button(palette, "project-choose", None, "Choose…", false).on_click(act(cx, ProjectAct::Choose))),
                )
                .child(note(format!(
                    "Every git repository directly inside the root folder becomes part of the project. Pods live next to each repo in <repo>{}/<repo>.<pod>.",
                    project.worktrees_suffix
                ))),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(pt(7.0))
                .child(
                    div().flex().items_center().child(section("Repositories")).child(div().flex_1()).child(
                        pill_button(palette, "project-rescan", None, "Rescan", false)
                            .when(project.root_path.is_empty(), |this| this.opacity(0.5))
                            .when(!project.root_path.is_empty(), |this| this.on_click(act(cx, ProjectAct::Rescan))),
                    ),
                )
                .child(repos)
                .child(note(
                    "Checked repositories are pre-selected when you create a pod. The first field is the branch new pods start from (empty: origin/HEAD); the second is a shell command run inside each new worktree.".into(),
                )),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(pt(8.0))
                .child(section("Options"))
                .child(
                    choice(palette, "project-copy-env", project.copy_env_files, true, "Copy git-ignored .env files from the main checkout into new worktrees", "")
                        .on_click(act(cx, ProjectAct::CopyEnv)),
                )
                .child(
                    choice(palette, "project-fetch", project.fetch_before_create, true, "Fetch origin before creating a worktree", "")
                        .on_click(act(cx, ProjectAct::Fetch)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(pt(10.0))
                        .child(div().flex_none().text_size(pt(12.5)).child("Worktrees folder suffix"))
                        .child(div().w(pt(160.0)).flex_none().flex().child(boxed(palette, &sheet.suffix))),
                ),
        );

    let mut bar = foot(palette);
    if sheet.confirming_remove {
        bar = bar
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(pt(12.0))
                    .child(format!("Remove “{}”? Only the project entry is removed; nothing on disk is touched.", project.name)),
            )
            .child(pill_button(palette, "project-keep", None, "Cancel", false).on_click(act(cx, ProjectAct::Cancel)))
            .child(
                pill_button(palette, "project-remove-yes", None, "Remove Project", false)
                    .text_color(palette.red())
                    .on_click(act(cx, ProjectAct::Remove)),
            );
    } else {
        bar = bar
            .children(sheet.is_edit.then(|| {
                pill_button(palette, "project-remove", None, "Remove Project…", false)
                    .text_color(palette.red())
                    .on_click(act(cx, ProjectAct::AskRemove))
            }))
            .child(div().flex_1())
            .child(pill_button(palette, "project-cancel", None, "Cancel", false).on_click(act(cx, ProjectAct::Cancel)))
            .child(
                pill_button(palette, "project-save", None, if sheet.is_edit { "Save" } else { "Create Project" }, true)
                    .when(!can_save, |this| this.opacity(0.5))
                    .when(can_save, |this| this.on_click(act(cx, ProjectAct::Save))),
            );
    }
    let content = card(palette, "project-sheet", 680.0)
        .child(head(palette, None, if sheet.is_edit { "Edit Project" } else { "New Project" }, 17.0, None, None))
        .child(div().id("project-scroll").flex_1().min_h_0().overflow_y_scroll().child(body))
        .child(bar);
    Some(
        div()
            .id(SharedString::from("project-backdrop"))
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

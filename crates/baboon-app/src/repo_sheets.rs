//! New Repository and Explore GitHub: from nothing, or from a repository on GitHub, to work.
//!
//! Both end in the engine's own operations — the ones the `create_repo` and `clone_repo`
//! tools run — so the sheet, the command line and an agent see the same steps: a first commit
//! always, a failing step never undoing what was done, and a pod to start in.

use crate::controls::pill_button;
use crate::icons::icon;
use crate::input::{InputEvent, TextInput};
use crate::menu::MenuItem;
use crate::sheets::{boxed, card, choice, foot, label};
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::engine::RepoTemplate;
use baboon_core::github::Owner;
use gpui::{div, prelude::*, AnyElement, Context, Div, Entity, FontWeight, SharedString, Subscription, Window};
use serde_json::{json, Value};

#[derive(Clone, Debug, PartialEq)]
pub enum RepoAct {
    New,
    Explore,
    Cancel,
    Template(RepoTemplate),
    /// Start a pod in the repository once it is there.
    Pod,
    /// Publish to GitHub as well.
    Publish,
    PickOwner,
    Owner(String),
    Private(bool),
    Create,
    /// Clones "owner/name" into the project.
    Clone(String),
    /// Opens the sheet that publishes a repository with no remote.
    PublishExisting {
        project: uuid::Uuid,
        name: String,
    },
    /// The published repository's page on GitHub.
    OpenPublished,
    /// The Explore sheet's filters: an owner (none is all of them), forks, archived.
    PickExploreOwner,
    ExploreOwner(Option<String>),
    Forks,
    Archived,
    /// Asks GitHub for the list again.
    Reload,
    /// Sets a clone up: where it goes and how, before anything is fetched.
    Choose(String),
    Back,
    Ssh(bool),
    ByDefault,
    /// The folder of the name typed becomes the repository, its files in the first commit.
    Adopt,
    /// A repository already in the project, taken into the pod being set up.
    UseInPod(String),
    /// New Repository from the New Pod sheet: no pod of its own, and it comes back selected.
    NewForPod,
    /// Explore GitHub from the New Pod sheet, the same way.
    ExploreForPod,
}

/// One step of the operation, as the engine answered it.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub title: String,
    pub status: String,
    pub error: Option<String>,
}

pub struct NewRepo {
    pub name: Entity<TextInput>,
    pub description: Entity<TextInput>,
    pub template: RepoTemplate,
    pub pod: bool,
    pub publish: bool,
    /// Who the signed-in account can create under; `None` until GitHub has answered.
    pub owners: Option<Result<Vec<Owner>, String>>,
    pub owner: Option<String>,
    pub private: bool,
    /// The branch the first commit goes on; empty is main.
    pub branch: Entity<TextInput>,
    /// The folder of that name is there with files in it and no repository: offered as one.
    pub folder_has_files: bool,
    /// Its files go into the first commit.
    pub adopt: bool,
    pub by_default: bool,
    /// The remote is written for SSH rather than HTTPS.
    pub ssh: bool,
    /// What is wrong with the name as typed, said before Create is pressed.
    pub name_problem: Option<String>,
}

impl NewRepo {
    /// Looks at the folder the name as typed would be: whether it could be adopted and what,
    /// if anything, is wrong with the name. Reads the disk: called when the name or the choice
    /// changes, never while drawing.
    pub fn look(&mut self, project: &baboon_core::models::Project, cx: &gpui::App) {
        let name = baboon_core::naming::sanitize_repo_name(self.name.read(cx).text().trim());
        let path = project.root().join(&name);
        self.folder_has_files = !name.is_empty()
            && !baboon_core::git::is_git_repo(&path)
            && std::fs::read_dir(&path).map(|mut items| items.next().is_some()).unwrap_or(false);
        self.name_problem = if name.is_empty() {
            None
        } else {
            baboon_core::engine::Engine::repo_name_problem(project, &name, self.adopt && self.folder_has_files)
        };
    }
}

pub struct Explore {
    pub query: Entity<TextInput>,
    /// The folder the clone goes into; empty is the repository's own name.
    pub folder: Entity<TextInput>,
    pub owner: Option<String>,
    pub forks: bool,
    pub archived: bool,
    /// The repository a clone is being set up for.
    pub chosen: Option<String>,
    pub ssh: bool,
    pub by_default: bool,
    pub filter: String,
    /// The account's repositories, as `list_github_repos` answers them.
    pub repos: Option<Result<Vec<Value>, String>>,
    pub pod: bool,
    pub cloning: Option<String>,
}

/// Publishing a repository that is on this Mac only.
pub struct PublishRepo {
    pub project: uuid::Uuid,
    pub name: String,
    pub path: String,
    pub description: Entity<TextInput>,
    pub owners: Option<Result<Vec<Owner>, String>>,
    pub owner: Option<String>,
    pub private: bool,
    /// Its page on GitHub, once it is there.
    pub url: Option<String>,
}

pub enum Kind {
    New(NewRepo),
    Explore(Explore),
    Publish(PublishRepo),
}

pub struct RepoSheet {
    /// Opened from the New Pod sheet: the repository made joins the pod being set up there.
    pub for_pod: bool,
    pub kind: Kind,
    pub working: bool,
    pub problem: Option<String>,
    pub steps: Vec<Step>,
    /// Kept so the fields go on reporting what is typed.
    _subscriptions: Vec<Subscription>,
}

fn steps_of(answer: &Value) -> Vec<Step> {
    let text = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
    answer["steps"]
        .as_array()
        .map(|steps| {
            steps
                .iter()
                .map(|step| Step {
                    title: text(step, "step").unwrap_or_default(),
                    status: text(step, "status").unwrap_or_default(),
                    error: text(step, "error"),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn args(value: Value) -> serde_json::Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

impl Shell {
    fn repo_field(&mut self, placeholder: &str, window: &mut Window, cx: &mut Context<Self>) -> (Entity<TextInput>, Subscription) {
        let (hint, caret, selection) = (self.palette.tertiary(), self.palette.accent, self.palette.accent.opacity(0.3));
        let placeholder = placeholder.to_string();
        let input = cx.new(|cx| {
            let mut input = TextInput::new(placeholder, cx);
            input.colors(hint, caret, selection);
            input
        });
        let subscription = cx.subscribe_in(&input, window, |this: &mut Shell, _, event: &InputEvent, window, cx| match event {
            InputEvent::Changed(text) => {
                let project = this.snapshot.selected().cloned();
                if let Some(sheet) = &mut this.repo_sheet {
                    sheet.problem = None;
                    if let (Kind::New(new), Some(project)) = (&mut sheet.kind, &project) {
                        new.look(project, cx);
                    }
                    if let Kind::Explore(explore) = &mut sheet.kind {
                        // Whichever field was typed in, the filter is what the search holds.
                        let _ = text;
                        explore.filter = explore.query.read(cx).text().to_string();
                    }
                }
                cx.notify();
            }
            InputEvent::Submitted(_) => {
                if matches!(this.repo_sheet.as_ref().map(|sheet| &sheet.kind), Some(Kind::New(_) | Kind::Publish(_))) {
                    this.run(Act::Repo(RepoAct::Create), window, cx);
                }
                // Return in the clone's set-up clones.
                let chosen = match this.repo_sheet.as_ref().map(|sheet| &sheet.kind) {
                    Some(Kind::Explore(explore)) => explore.chosen.clone(),
                    _ => None,
                };
                if let Some(chosen) = chosen {
                    this.run(Act::Repo(RepoAct::Clone(chosen)), window, cx);
                }
            }
            InputEvent::Cancelled => this.run(Act::Repo(RepoAct::Cancel), window, cx),
        });
        (input, subscription)
    }

    pub fn repo_act(&mut self, act: RepoAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            RepoAct::New => {
                if self.snapshot.selected().is_none() {
                    return;
                }
                let (name, on_name) = self.repo_field("repository-name", window, cx);
                let (description, on_description) = self.repo_field("What it is for (optional)", window, cx);
                let (branch, on_branch) = self.repo_field("main", window, cx);
                window.focus(&gpui::Focusable::focus_handle(name.read(cx), cx), cx);
                self.repo_sheet = Some(RepoSheet {
                    kind: Kind::New(NewRepo {
                        name,
                        description,
                        template: RepoTemplate::Readme,
                        pod: true,
                        publish: false,
                        owners: None,
                        owner: None,
                        private: true,
                        branch,
                        folder_has_files: false,
                        adopt: false,
                        by_default: false,
                        ssh: false,
                        name_problem: None,
                    }),
                    for_pod: false,
                    working: false,
                    problem: None,
                    steps: Vec::new(),
                    _subscriptions: vec![on_name, on_description, on_branch],
                });
            }
            RepoAct::Explore => {
                if self.snapshot.selected().is_none() {
                    return;
                }
                let (query, on_query) = self.repo_field("Search, or owner/name or a GitHub URL for any repository", window, cx);
                let (folder, on_folder) = self.repo_field("the repository's name", window, cx);
                window.focus(&gpui::Focusable::focus_handle(query.read(cx), cx), cx);
                self.repo_sheet = Some(RepoSheet {
                    kind: Kind::Explore(Explore {
                        query,
                        folder,
                        owner: None,
                        forks: false,
                        archived: false,
                        chosen: None,
                        ssh: false,
                        by_default: false,
                        filter: String::new(),
                        repos: None,
                        pod: true,
                        cloning: None,
                    }),
                    for_pod: false,
                    working: false,
                    problem: None,
                    steps: Vec::new(),
                    _subscriptions: vec![on_query, on_folder],
                });
                self.list_github(cx);
            }
            RepoAct::Reload => {
                if let Some(RepoSheet { kind: Kind::Explore(explore), .. }) = &mut self.repo_sheet {
                    explore.repos = None;
                    self.list_github(cx);
                }
            }
            RepoAct::PickExploreOwner => {
                let Some(RepoSheet { kind: Kind::Explore(explore), .. }) = &self.repo_sheet else { return };
                let mut items = vec![MenuItem::checked("All owners", explore.owner.is_none(), Act::Repo(RepoAct::ExploreOwner(None)))];
                items.extend(explore.owners().into_iter().map(|owner| {
                    MenuItem::checked(
                        owner.clone(),
                        explore.owner.as_deref() == Some(owner.as_str()),
                        Act::Repo(RepoAct::ExploreOwner(Some(owner))),
                    )
                }));
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
            RepoAct::Choose(repo) => {
                let Some(RepoSheet { kind: Kind::Explore(explore), problem, steps, .. }) = &mut self.repo_sheet else { return };
                *problem = None;
                steps.clear();
                explore.chosen = Some(repo);
                let folder = explore.folder.clone();
                folder.update(cx, |input, cx| input.set_text("", cx));
                window.focus(&gpui::Focusable::focus_handle(folder.read(cx), cx), cx);
            }
            RepoAct::UseInPod(folder) => {
                self.repo_sheet = None;
                if let Some(crate::sheets::Sheet::NewPod(new)) = &mut self.sheet {
                    if new.project.repos.iter().any(|repo| repo.name == folder) {
                        new.repos.insert(folder);
                    }
                }
            }
            RepoAct::NewForPod | RepoAct::ExploreForPod => {
                let explore = act == RepoAct::ExploreForPod;
                self.repo_act(if explore { RepoAct::Explore } else { RepoAct::New }, window, cx);
                if let Some(sheet) = &mut self.repo_sheet {
                    sheet.for_pod = true;
                    match &mut sheet.kind {
                        Kind::New(new) => new.pod = false,
                        Kind::Explore(explore) => explore.pod = false,
                        Kind::Publish(_) => {}
                    }
                    return;
                }
            }
            RepoAct::PublishExisting { project, name } => {
                let Some(path) = self.snapshot.projects.iter().find(|each| each.id == project).map(|each| each.repo_path(&name)) else {
                    return;
                };
                let (description, on_description) = self.repo_field("Description — optional, shown on GitHub", window, cx);
                window.focus(&gpui::Focusable::focus_handle(description.read(cx), cx), cx);
                self.repo_sheet = Some(RepoSheet {
                    kind: Kind::Publish(PublishRepo {
                        project,
                        name,
                        path,
                        description,
                        owners: None,
                        owner: None,
                        private: true,
                        url: None,
                    }),
                    for_pod: false,
                    working: false,
                    problem: None,
                    steps: Vec::new(),
                    _subscriptions: vec![on_description],
                });
                // Who it can be made under is asked at once: there is nothing else to choose first.
                self.ask_then(
                    cx,
                    |api| api.github_owners(),
                    |shell, owners, cx| {
                        if let Some(RepoSheet { kind: Kind::Publish(publish), .. }) = &mut shell.repo_sheet {
                            if let Ok(owners) = &owners {
                                publish.owner = owners.first().map(|owner| owner.login.clone());
                            }
                            publish.owners = Some(owners);
                            cx.notify();
                        }
                    },
                );
            }
            RepoAct::OpenPublished => {
                if let Some(RepoSheet { kind: Kind::Publish(PublishRepo { url: Some(url), .. }), .. }) = &self.repo_sheet {
                    let url = url.clone();
                    self.run(Act::OpenUrl(url), window, cx);
                }
                return;
            }
            RepoAct::Cancel => {
                if !self.repo_sheet.as_ref().is_some_and(|sheet| sheet.working) {
                    self.repo_sheet = None;
                }
            }
            RepoAct::PickOwner => {
                let (owners, chosen) = match self.repo_sheet.as_ref().map(|sheet| &sheet.kind) {
                    Some(Kind::New(new)) => (&new.owners, &new.owner),
                    Some(Kind::Publish(publish)) => (&publish.owners, &publish.owner),
                    _ => return,
                };
                let Some(Ok(owners)) = owners else { return };
                let items = owners
                    .iter()
                    .map(|owner| {
                        MenuItem::checked(
                            owner.login.clone(),
                            chosen.as_deref() == Some(owner.login.as_str()),
                            Act::Repo(RepoAct::Owner(owner.login.clone())),
                        )
                    })
                    .collect();
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
            RepoAct::Create if matches!(self.repo_sheet.as_ref().map(|sheet| &sheet.kind), Some(Kind::Publish(_))) => self.publish_repo(cx),
            RepoAct::Create => self.create_repo(cx),
            RepoAct::Clone(repo) => self.clone_repo(repo, cx),
            change => {
                let project = self.snapshot.selected().cloned();
                let Some(sheet) = &mut self.repo_sheet else { return };
                sheet.problem = None;
                let mut ask_owners = false;
                match (&mut sheet.kind, change) {
                    (Kind::New(new), RepoAct::Template(template)) => new.template = template,
                    (Kind::New(new), RepoAct::Pod) => new.pod = !new.pod,
                    (Kind::Explore(explore), RepoAct::Pod) => explore.pod = !explore.pod,
                    (Kind::Explore(explore), RepoAct::ExploreOwner(owner)) => explore.owner = owner,
                    (Kind::Explore(explore), RepoAct::Forks) => explore.forks = !explore.forks,
                    (Kind::Explore(explore), RepoAct::Archived) => explore.archived = !explore.archived,
                    (Kind::Explore(explore), RepoAct::Back) => explore.chosen = None,
                    (Kind::Explore(explore), RepoAct::Ssh(ssh)) => explore.ssh = ssh,
                    (Kind::Explore(explore), RepoAct::ByDefault) => explore.by_default = !explore.by_default,
                    (Kind::New(new), RepoAct::ByDefault) => new.by_default = !new.by_default,
                    (Kind::New(new), RepoAct::Ssh(ssh)) => new.ssh = ssh,
                    (Kind::New(new), RepoAct::Adopt) => {
                        new.adopt = !new.adopt;
                        if let Some(project) = &project {
                            new.look(project, cx);
                        }
                    }
                    (Kind::New(new), RepoAct::Publish) => {
                        new.publish = !new.publish;
                        ask_owners = new.publish && new.owners.is_none();
                    }
                    (Kind::New(new), RepoAct::Owner(login)) => new.owner = Some(login),
                    (Kind::New(new), RepoAct::Private(private)) => new.private = private,
                    (Kind::Publish(publish), RepoAct::Owner(login)) => publish.owner = Some(login),
                    (Kind::Publish(publish), RepoAct::Private(private)) => publish.private = private,
                    _ => {}
                }
                if ask_owners {
                    // Asked once, when publishing is first switched on.
                    self.ask_then(
                        cx,
                        |api| api.github_owners(),
                        |shell, owners, cx| {
                            if let Some(RepoSheet { kind: Kind::New(new), .. }) = &mut shell.repo_sheet {
                                if let Ok(owners) = &owners {
                                    new.owner = new.owner.take().or_else(|| owners.first().map(|owner| owner.login.clone()));
                                }
                                new.owners = Some(owners);
                                cx.notify();
                            }
                        },
                    );
                }
            }
        }
        cx.notify();
    }

    /// What the operation answered: its steps stay on the sheet when one failed; otherwise
    /// the sheet goes and the window is in the pod, or on the Repositories page.
    fn repo_finished(&mut self, answer: Result<Value, String>, window_project: Option<uuid::Uuid>, cx: &mut Context<Self>) {
        let Some(sheet) = &mut self.repo_sheet else { return };
        sheet.working = false;
        if let Kind::Explore(explore) = &mut sheet.kind {
            explore.cloning = None;
        }
        match answer {
            Err(why) => sheet.problem = Some(why),
            Ok(answer) => {
                sheet.steps = steps_of(&answer);
                let failed = answer["failed"].as_bool().unwrap_or(false);
                let slug = answer["pod"]["slug"].as_str().map(str::to_string);
                if failed {
                    sheet.problem = Some(if answer["created"].as_bool().unwrap_or(false) {
                        "The repository is there; a step after it did not finish.".into()
                    } else {
                        "The repository was not made.".into()
                    });
                } else if sheet.for_pod {
                    // Back to the New Pod sheet, with the repository there and selected.
                    self.repo_sheet = None;
                    let name = answer["repo"].as_str().unwrap_or_default().to_string();
                    if let Some(crate::sheets::Sheet::NewPod(new)) = &mut self.sheet {
                        if !name.is_empty() {
                            if !new.project.repos.iter().any(|repo| repo.name == name) {
                                if let Ok(repo) = serde_json::from_value(json!({ "name": name })) {
                                    new.project.repos.push(repo);
                                }
                            }
                            new.repos.insert(name);
                        }
                    }
                } else {
                    self.repo_sheet = None;
                    if let (Some(project), Some(slug)) = (window_project, slug) {
                        self.selection.activate_workbench(&baboon_core::panes::Target::Pod { project_id: project, slug });
                        self.keep_selection();
                    }
                }
            }
        }
        cx.notify();
    }

    fn create_repo(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.snapshot.selected().map(|project| project.id) else { return };
        let Some(sheet) = &mut self.repo_sheet else { return };
        let Kind::New(new) = &sheet.kind else { return };
        if sheet.working {
            return;
        }
        let name = new.name.read(cx).text().trim().to_string();
        if name.is_empty() {
            sheet.problem = Some("Give the repository a name.".into());
            cx.notify();
            return;
        }
        let mut asked = json!({
            "name": name,
            "description": new.description.read(cx).text().trim(),
            "template": match new.template { RepoTemplate::Readme => "readme", RepoTemplate::AgentReady => "agent-ready", RepoTemplate::Empty => "empty" },
            "no_pod": !new.pod,
            "include_by_default": new.by_default,
            "adopt_existing_files": new.adopt && new.folder_has_files,
        });
        let branch = new.branch.read(cx).text().trim().to_string();
        if !branch.is_empty() {
            asked["branch"] = json!(branch);
        }
        if new.publish {
            let Some(owner) = new.owner.clone() else {
                sheet.problem = Some("GitHub has not said who you can create under yet.".into());
                cx.notify();
                return;
            };
            asked["owner"] = json!(owner);
            asked["visibility"] = json!(if new.private { "private" } else { "public" });
            asked["ssh"] = json!(new.ssh);
        }
        sheet.working = true;
        sheet.problem = None;
        sheet.steps.clear();
        cx.notify();
        self.ask_then(
            cx,
            move |api| api.call_tool("create_repo", &args(asked)),
            move |shell, answer, cx| shell.repo_finished(answer, Some(project), cx),
        );
    }

    /// Publishes the repository the sheet is about. Its steps stay on the sheet either way:
    /// done, the sheet offers its page on GitHub.
    fn publish_repo(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = &mut self.repo_sheet else { return };
        let Kind::Publish(publish) = &sheet.kind else { return };
        if sheet.working || publish.url.is_some() {
            return;
        }
        let Some(owner) = publish.owner.clone() else {
            sheet.problem = Some("GitHub has not said who you can create under yet.".into());
            cx.notify();
            return;
        };
        let (project, name, private) = (publish.project, publish.name.clone(), publish.private);
        let description = publish.description.read(cx).text().trim().to_string();
        sheet.working = true;
        sheet.problem = None;
        sheet.steps.clear();
        cx.notify();
        self.ask_then(
            cx,
            move |api| api.publish_repository(project, &name, &owner, private, &description),
            |shell, answer, cx| {
                let Some(sheet) = &mut shell.repo_sheet else { return };
                sheet.working = false;
                match answer {
                    Err(why) => sheet.problem = Some(why),
                    Ok(answer) => {
                        sheet.steps = steps_of(&answer);
                        if answer["failed"].as_bool().unwrap_or(false) {
                            sheet.problem = Some("Publishing did not finish.".into());
                        }
                        if let Kind::Publish(publish) = &mut sheet.kind {
                            publish.url = answer["github_url"].as_str().map(str::to_string);
                        }
                    }
                }
                cx.notify();
            },
        );
    }

    /// Asks GitHub for the account's repositories — forks and archived ones too; the sheet's
    /// own switches decide which show.
    fn list_github(&mut self, cx: &mut Context<Self>) {
        self.ask_then(
            cx,
            |api| api.call_tool("list_github_repos", &args(json!({ "limit": 300, "include_forks": true, "include_archived": true }))),
            |shell, listed, cx| {
                if let Some(RepoSheet { kind: Kind::Explore(explore), .. }) = &mut shell.repo_sheet {
                    explore.repos = Some(listed.map(|value| value.as_array().cloned().unwrap_or_default()));
                    cx.notify();
                }
            },
        );
    }

    fn clone_repo(&mut self, repo: String, cx: &mut Context<Self>) {
        let Some(project) = self.snapshot.selected().map(|project| project.id) else { return };
        let Some(sheet) = &mut self.repo_sheet else { return };
        let Kind::Explore(explore) = &mut sheet.kind else { return };
        if sheet.working {
            return;
        }
        sheet.working = true;
        sheet.problem = None;
        sheet.steps.clear();
        explore.cloning = Some(repo.clone());
        let mut asked = json!({ "repo": repo, "no_pod": !explore.pod, "ssh": explore.ssh, "include_by_default": explore.by_default });
        let folder = explore.folder.read(cx).text().trim().to_string();
        if !folder.is_empty() {
            asked["folder"] = json!(folder);
        }
        cx.notify();
        self.ask_then(
            cx,
            move |api| api.call_tool("clone_repo", &args(asked)),
            move |shell, answer, cx| shell.repo_finished(answer, Some(project), cx),
        );
    }
}

// MARK: Drawing

type Clicked = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App)>;

fn act(cx: &mut Context<Shell>, act: RepoAct) -> Clicked {
    Box::new(cx.listener(move |this: &mut Shell, _: &gpui::ClickEvent, window, cx| this.run(Act::Repo(act.clone()), window, cx)))
}

fn steps(palette: &Palette, sheet: &RepoSheet) -> Option<Div> {
    if sheet.steps.is_empty() && sheet.problem.is_none() {
        return None;
    }
    let mut list = div().flex().flex_col().gap(pt(4.0)).p(pt(10.0)).rounded(pt(8.0)).bg(palette.primary(0.04));
    for step in &sheet.steps {
        let (glyph, tint) = match step.status.as_str() {
            "done" => ("check", palette.green()),
            "failed" => ("x", palette.red()),
            _ => ("circle", palette.tertiary()),
        };
        list = list.child(
            div()
                .flex()
                .items_start()
                .gap(pt(7.0))
                .text_size(pt(12.0))
                .child(div().pt(pt(2.0)).child(icon(glyph).size(pt(11.0)).text_color(tint)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(step.title.clone())
                        .children(step.error.clone().map(|error| div().text_size(pt(11.0)).text_color(palette.red()).child(error))),
                ),
        );
    }
    if let Some(problem) = &sheet.problem {
        list = list.child(div().text_size(pt(12.0)).text_color(palette.red()).child(problem.clone()));
    }
    Some(list)
}

fn new_repo(shell: &Shell, sheet: &RepoSheet, new: &NewRepo, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let project = shell.snapshot.selected().map(|project| project.name.clone()).unwrap_or_default();
    let mut templates = div().flex().gap(pt(6.0));
    for (template, title) in [(RepoTemplate::Readme, "README"), (RepoTemplate::AgentReady, "Agent-ready"), (RepoTemplate::Empty, "Empty")] {
        templates = templates.child(
            pill_button(palette, format!("repo-template-{title}"), None, title, new.template == template)
                .on_click(act(cx, RepoAct::Template(template))),
        );
    }
    let about = match new.template {
        RepoTemplate::Readme => "A README with the name and what it is for.",
        RepoTemplate::AgentReady => "README, AGENTS.md for the coding agents, and CLAUDE.md pointing at it.",
        RepoTemplate::Empty => "No files: the first commit is an empty one, so a pod can still branch from it.",
    };
    let mut body = div()
        .flex()
        .flex_col()
        .gap(pt(12.0))
        .px(pt(20.0))
        .py(pt(16.0))
        .child(div().flex().flex_col().gap(pt(5.0)).child(label(palette, "Name")).child(boxed(palette, &new.name)))
        .child(div().flex().flex_col().gap(pt(5.0)).child(label(palette, "Description")).child(boxed(palette, &new.description)))
        .child(div().flex().flex_col().gap(pt(5.0)).child(label(palette, "Default branch")).child(boxed(palette, &new.branch)))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(pt(5.0))
                .child(label(palette, "Starts with"))
                .child(templates)
                .child(div().text_size(pt(11.5)).text_color(palette.secondary()).child(about)),
        )
        .when(new.folder_has_files, |this| {
            this.child(
                choice(
                    palette,
                    "repo-adopt",
                    new.adopt,
                    true,
                    "Make this folder a repository: its files go into the first commit",
                    "For work started before the repository. Git’s ignore rules apply if the folder has a .gitignore; anything else in it — build output, secrets — is committed too.",
                )
                .on_click(act(cx, RepoAct::Adopt)),
            )
        })
        .child(
            choice(
                palette,
                "repo-by-default",
                new.by_default,
                true,
                "Include in new pods by default",
                "Ticked already whenever a pod is set up in this project. Also in the project’s settings.",
            )
            .on_click(act(cx, RepoAct::ByDefault)),
        )
        .when(!sheet.for_pod, |this| {
            this.child(
                choice(
                    palette,
                    "repo-pod",
                    new.pod,
                    true,
                    "Start a pod in it",
                    "A first pod, “First steps”, on its own branch and worktree, opened when the repository is ready.",
                )
                .on_click(act(cx, RepoAct::Pod)),
            )
        })
        .child(
            choice(
                palette,
                "repo-publish",
                new.publish,
                true,
                "Publish to GitHub",
                "Makes the repository on GitHub, pushes the first commit and sets origin.",
            )
            .on_click(act(cx, RepoAct::Publish)),
        );
    if new.publish {
        let owner = owner_row(palette, &new.owners, &new.owner, new.private, cx);
        body = body.child(div().pl(pt(24.0)).child(owner));
        if let (Some(Ok(_)), Some(owner)) = (&new.owners, &new.owner) {
            let typed = baboon_core::naming::sanitize_repo_name(new.name.read(cx).text().trim());
            let name = if typed.is_empty() { "…".to_string() } else { typed };
            let remote =
                if new.ssh { format!("git@github.com:{owner}/{name}.git") } else { format!("https://github.com/{owner}/{name}.git") };
            body = body.child(
                div()
                    .pl(pt(24.0))
                    .flex()
                    .items_center()
                    .gap(pt(6.0))
                    .child(pill_button(palette, "repo-https", None, "HTTPS", !new.ssh).h(pt(22.0)).on_click(act(cx, RepoAct::Ssh(false))))
                    .child(pill_button(palette, "repo-ssh", None, "SSH", new.ssh).h(pt(22.0)).on_click(act(cx, RepoAct::Ssh(true))))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(crate::terminal::FONT)
                            .text_size(pt(11.0))
                            .text_color(palette.tertiary())
                            .child(remote),
                    ),
            );
        }
    }
    if let Some(problem) = &new.name_problem {
        body = body.child(
            div()
                .flex()
                .items_start()
                .gap(pt(6.0))
                .w_full()
                .text_size(pt(11.5))
                .text_color(palette.orange())
                .child(div().flex_none().pt(pt(2.0)).child(icon("warning").size(pt(12.0)).text_color(palette.orange())))
                .child(div().flex_1().min_w_0().child(problem.clone())),
        );
    }
    body = body.children(steps(palette, sheet));
    card(palette, "new-repo-sheet", 540.0)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(pt(2.0))
                .px(pt(20.0))
                .pt(pt(16.0))
                .child(div().text_size(pt(15.0)).font_weight(FontWeight::SEMIBOLD).child("New Repository"))
                .child(
                    div()
                        .text_size(pt(11.5))
                        .text_color(palette.secondary())
                        .child(format!("In {project}, beside its other repositories.")),
                ),
        )
        .child(div().id("new-repo-scroll").flex_1().min_h_0().overflow_y_scroll().child(body))
        .child(
            foot(palette)
                .child(div().flex_1())
                .child(
                    pill_button(palette, "repo-cancel", None, if sheet.steps.is_empty() { "Cancel" } else { "Close" }, false)
                        .on_click(act(cx, RepoAct::Cancel)),
                )
                .child(
                    pill_button(palette, "repo-create", None, if sheet.working { "Creating…" } else { "Create" }, true)
                        .when(sheet.working, |this| this.opacity(0.5))
                        .when(!sheet.working, |this| this.on_click(act(cx, RepoAct::Create))),
                ),
        )
        .into_any_element()
}

/// Who the repository is made under and who can see it: asked of GitHub, then chosen.
fn owner_row(
    palette: &Palette,
    owners: &Option<Result<Vec<Owner>, String>>,
    owner: &Option<String>,
    private: bool,
    cx: &mut Context<Shell>,
) -> AnyElement {
    match owners {
        None => {
            div().text_size(pt(12.0)).text_color(palette.secondary()).child("Asking GitHub who you can create under…").into_any_element()
        }
        Some(Err(why)) => div().text_size(pt(12.0)).text_color(palette.red()).child(why.clone()).into_any_element(),
        Some(Ok(_)) => div()
            .flex()
            .items_center()
            .gap(pt(8.0))
            .child(
                div()
                    .id("repo-owner")
                    .flex()
                    .items_center()
                    .gap(pt(6.0))
                    .h(pt(28.0))
                    .px(pt(10.0))
                    .rounded(pt(6.0))
                    .border_1()
                    .border_color(palette.primary(0.14))
                    .bg(palette.primary(0.04))
                    .cursor_pointer()
                    .child(owner.clone().unwrap_or_else(|| "Owner".into()))
                    .child(icon("chevron-down").size(pt(10.0)).text_color(palette.tertiary()))
                    .on_click(act(cx, RepoAct::PickOwner)),
            )
            .child(pill_button(palette, "repo-private", Some("lock"), "Private", private).on_click(act(cx, RepoAct::Private(true))))
            .child(pill_button(palette, "repo-public", None, "Public", !private).on_click(act(cx, RepoAct::Private(false))))
            .into_any_element(),
    }
}

fn publish(shell: &Shell, sheet: &RepoSheet, publish: &PublishRepo, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let done = publish.url.is_some();
    let body = div()
        .flex()
        .flex_col()
        .gap(pt(12.0))
        .px(pt(20.0))
        .py(pt(16.0))
        .child(
            div()
                .truncate()
                .font_family(crate::terminal::FONT)
                .text_size(pt(11.5))
                .text_color(palette.secondary())
                .child(publish.path.clone()),
        )
        .child(div().text_size(pt(11.5)).text_color(palette.secondary()).child(format!(
            "{} has no remote. Publishing makes it on GitHub, points origin at it, pushes the branch its main checkout is on and records that branch as origin’s default.",
            publish.name
        )))
        .child(div().flex().flex_col().gap(pt(5.0)).child(label(palette, "Description")).child(boxed(palette, &publish.description)))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(pt(5.0))
                .child(label(palette, "On GitHub"))
                .child(owner_row(palette, &publish.owners, &publish.owner, publish.private, cx)),
        )
        .children(steps(palette, sheet));
    let ready = matches!(publish.owners, Some(Ok(_))) && publish.owner.is_some() && !sheet.working;
    card(palette, "publish-repo-sheet", 540.0)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(8.0))
                .px(pt(20.0))
                .pt(pt(16.0))
                .child(div().text_size(pt(15.0)).font_weight(FontWeight::SEMIBOLD).child("Publish to GitHub"))
                .child(div().flex_1())
                .child(div().text_size(pt(12.5)).text_color(palette.secondary()).child(publish.name.clone())),
        )
        .child(div().id("publish-repo-scroll").flex_1().min_h_0().overflow_y_scroll().child(body))
        .child(
            foot(palette)
                .child(div().flex_1())
                .when(done, |this| {
                    this.child(
                        pill_button(palette, "publish-open", None, "Open on GitHub", false).on_click(act(cx, RepoAct::OpenPublished)),
                    )
                    .child(pill_button(palette, "publish-done", None, "Done", true).on_click(act(cx, RepoAct::Cancel)))
                })
                .when(!done, |this| {
                    this.child(
                        pill_button(palette, "repo-cancel", None, if sheet.steps.is_empty() { "Cancel" } else { "Close" }, false)
                            .on_click(act(cx, RepoAct::Cancel)),
                    )
                    .child(
                        pill_button(palette, "publish-go", None, if sheet.working { "Publishing…" } else { "Publish" }, true)
                            .when(!ready, |this| this.opacity(0.5))
                            .when(ready, |this| this.on_click(act(cx, RepoAct::Create))),
                    )
                }),
        )
        .into_any_element()
}

impl Explore {
    /// The owners among the repositories listed, for the filter's menu.
    pub fn owners(&self) -> Vec<String> {
        let Some(Ok(repos)) = &self.repos else { return Vec::new() };
        let mut owners: Vec<String> =
            repos.iter().filter_map(|repo| repo["repo"].as_str()?.split_once('/').map(|(owner, _)| owner.to_string())).collect();
        owners.sort_by_key(|owner| owner.to_lowercase());
        owners.dedup();
        owners
    }

    /// What the list shows: the search's words all found, the owner chosen, forks and archived
    /// repositories only when asked for.
    pub fn shown(&self) -> Vec<&Value> {
        let Some(Ok(repos)) = &self.repos else { return Vec::new() };
        let words: Vec<String> = self.filter.to_lowercase().split_whitespace().map(str::to_string).collect();
        let text = |repo: &Value, key: &str| repo[key].as_str().unwrap_or("").to_string();
        repos
            .iter()
            .filter(|repo| {
                let name = text(repo, "repo");
                if self.owner.as_ref().is_some_and(|owner| name.split_once('/').map(|(login, _)| login) != Some(owner.as_str())) {
                    return false;
                }
                if (repo["fork"].as_bool().unwrap_or(false) && !self.forks)
                    || (repo["archived"].as_bool().unwrap_or(false) && !self.archived)
                {
                    return false;
                }
                let all = format!("{name} {} {}", text(repo, "description"), text(repo, "language")).to_lowercase();
                words.iter().all(|word| all.contains(word))
            })
            .collect()
    }

    /// A repository named outright in the search — owner/name or a GitHub URL — that the list
    /// does not hold: any repository the token can read can be cloned, not only the account's.
    pub fn named(&self) -> Option<String> {
        let full_name = baboon_core::github::full_name_from_input(self.filter.trim())?;
        let listed = matches!(&self.repos, Some(Ok(repos)) if repos.iter().any(|repo| {
            repo["repo"].as_str().is_some_and(|name| name.eq_ignore_ascii_case(&full_name))
        }));
        (!listed).then_some(full_name)
    }
}

fn explore(shell: &Shell, sheet: &RepoSheet, explore: &Explore, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    if let Some(chosen) = &explore.chosen {
        return clone_options(shell, sheet, explore, chosen, cx);
    }
    let root = shell.snapshot.selected().map(|project| format!("{}/", project.root_path.trim_end_matches('/')));
    let project = shell.snapshot.selected().map(|project| project.id);
    let mut list = div().flex().flex_col().gap(pt(2.0));
    let row = |name: &str, detail: String, buttons: Vec<AnyElement>| {
        div()
            .id(SharedString::from(format!("explore-{name}")))
            .flex()
            .items_center()
            .gap(pt(10.0))
            .min_h(pt(44.0))
            .px(pt(10.0))
            .py(pt(5.0))
            .rounded(pt(7.0))
            .hover(|style| style.bg(palette.primary(0.05)))
            .child(icon("box").size(pt(14.0)).text_color(palette.secondary()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(name.to_string()))
                    .child(div().truncate().text_size(pt(11.0)).text_color(palette.secondary()).child(detail)),
            )
            .children(buttons)
    };
    if let Some(named) = explore.named() {
        let button = pill_button(palette, format!("clone-{named}"), Some("arrow-down"), "Clone…", false)
            .when(!sheet.working, |this| this.on_click(act(cx, RepoAct::Choose(named.clone()))))
            .into_any_element();
        list = list.child(row(&named, "Any repository on GitHub you can read, by its name".into(), vec![button]));
    }
    match &explore.repos {
        None => {
            list = list.child(
                div().py(pt(30.0)).text_size(pt(12.5)).text_color(palette.secondary()).child("Reading your repositories from GitHub…"),
            )
        }
        Some(Err(why)) => {
            list = list.child(div().py(pt(20.0)).text_size(pt(12.5)).text_color(palette.red()).child(why.clone())).child(
                div().child(pill_button(palette, "explore-again", Some("refresh"), "Try Again", false).on_click(act(cx, RepoAct::Reload))),
            )
        }
        Some(Ok(_)) => {
            let text = |repo: &Value, key: &str| repo[key].as_str().unwrap_or("").to_string();
            let shown: Vec<&Value> = explore.shown().into_iter().take(80).collect();
            if shown.is_empty() && explore.named().is_none() {
                list = list.child(div().py(pt(20.0)).text_size(pt(12.5)).text_color(palette.secondary()).child("No repository matches."));
            }
            for repo in shown {
                let name = text(repo, "repo");
                let places: Vec<(String, String)> = repo["cloned"]
                    .as_array()
                    .map(|places| places.iter().map(|place| (text(place, "folder"), text(place, "path"))).collect())
                    .unwrap_or_default();
                let cloned = !places.is_empty();
                // Here: in the project the window is on, where a pod can be made from it.
                let here = places.iter().find(|(_, path)| root.as_ref().is_some_and(|root| path.starts_with(root.as_str()))).cloned();
                let mut facts = Vec::new();
                if repo["private"].as_bool().unwrap_or(false) {
                    facts.push("private".to_string());
                }
                if repo["fork"].as_bool().unwrap_or(false) {
                    facts.push("fork".to_string());
                }
                if repo["archived"].as_bool().unwrap_or(false) {
                    facts.push("archived".to_string());
                }
                if !text(repo, "language").is_empty() {
                    facts.push(text(repo, "language"));
                }
                if cloned {
                    facts.push("already cloned".to_string());
                }
                let mut buttons: Vec<AnyElement> = Vec::new();
                if let (Some((folder, _)), Some(project)) = (here, project) {
                    if sheet.for_pod {
                        buttons.push(
                            pill_button(palette, format!("use-{name}"), None, "Use in Pod", true)
                                .on_click(act(cx, RepoAct::UseInPod(folder)))
                                .into_any_element(),
                        );
                    } else {
                        buttons.push(
                            pill_button(palette, format!("pod-{name}"), Some("plus"), "New Pod…", false)
                                .tip(palette, format!("A pod from {folder}"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.repo_sheet = None;
                                    this.run(Act::Sheet(crate::sheets::SheetAct::NewPodWith { project, repo: folder.clone() }), window, cx)
                                }))
                                .into_any_element(),
                        );
                    }
                }
                buttons.push(
                    pill_button(
                        palette,
                        format!("clone-{name}"),
                        Some("arrow-down"),
                        if cloned { "Clone Again…" } else { "Clone…" },
                        false,
                    )
                    .when(sheet.working, |this| this.opacity(0.5))
                    .when(!sheet.working, |this| this.on_click(act(cx, RepoAct::Choose(name.clone()))))
                    .into_any_element(),
                );
                let detail =
                    [text(repo, "description")].into_iter().filter(|part| !part.is_empty()).chain(facts).collect::<Vec<_>>().join(" · ");
                list = list.child(row(&name, detail, buttons));
            }
        }
    }
    let filters = div()
        .flex()
        .items_center()
        .gap(pt(6.0))
        .child(
            div()
                .id("explore-owner")
                .flex()
                .items_center()
                .gap(pt(6.0))
                .h(pt(24.0))
                .px(pt(9.0))
                .rounded(pt(6.0))
                .border_1()
                .border_color(palette.primary(0.14))
                .bg(palette.primary(0.04))
                .cursor_pointer()
                .text_size(pt(12.0))
                .child(explore.owner.clone().unwrap_or_else(|| "All owners".into()))
                .child(icon("chevron-down").size(pt(10.0)).text_color(palette.tertiary()))
                .on_click(act(cx, RepoAct::PickExploreOwner)),
        )
        .child(pill_button(palette, "explore-forks", None, "Forks", explore.forks).h(pt(24.0)).on_click(act(cx, RepoAct::Forks)))
        .child(
            pill_button(palette, "explore-archived", None, "Archived", explore.archived).h(pt(24.0)).on_click(act(cx, RepoAct::Archived)),
        )
        .child(div().flex_1())
        .child(
            crate::controls::icon_button(palette, "explore-reload", "refresh", 13.0)
                .tip(palette, "Ask GitHub again")
                .on_click(act(cx, RepoAct::Reload)),
        );
    card(palette, "explore-sheet", 640.0)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(pt(10.0))
                .px(pt(20.0))
                .pt(pt(16.0))
                .pb(pt(10.0))
                .child(div().text_size(pt(15.0)).font_weight(FontWeight::SEMIBOLD).child("Explore GitHub"))
                .child(boxed(palette, &explore.query))
                .child(filters),
        )
        .child(div().id("explore-scroll").flex_1().min_h_0().overflow_y_scroll().px(pt(12.0)).child(list))
        .children(steps(palette, sheet).map(|steps| div().flex_none().px(pt(20.0)).py(pt(8.0)).child(steps)))
        .child(
            foot(palette)
                .when(!sheet.for_pod, |this| {
                    this.child(
                        pill_button(palette, "explore-new", Some("plus"), "New Repository…", false)
                            .tip(palette, "Start a repository from nothing instead")
                            .on_click(act(cx, RepoAct::New)),
                    )
                })
                .child(div().flex_1())
                .child(pill_button(palette, "explore-close", None, "Close", false).on_click(act(cx, RepoAct::Cancel))),
        )
        .into_any_element()
}

/// The clone being set up: where it goes, how it is fetched, and what happens after.
fn clone_options(shell: &Shell, sheet: &RepoSheet, explore: &Explore, chosen: &str, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let project = shell.snapshot.selected().map(|project| project.name.clone()).unwrap_or_default();
    let mut body = div()
        .flex()
        .flex_col()
        .gap(pt(12.0))
        .px(pt(20.0))
        .py(pt(16.0))
        .child(div().flex().flex_col().gap(pt(5.0)).child(label(palette, "Folder")).child(boxed(palette, &explore.folder)).child(
            div().text_size(pt(11.5)).text_color(palette.secondary()).child(format!("In {project}, beside its other repositories.")),
        ))
        .child(
            div().flex().flex_col().gap(pt(5.0)).child(label(palette, "Fetched over")).child(
                div()
                    .flex()
                    .gap(pt(6.0))
                    .child(pill_button(palette, "clone-https", None, "HTTPS", !explore.ssh).on_click(act(cx, RepoAct::Ssh(false))))
                    .child(pill_button(palette, "clone-ssh", None, "SSH", explore.ssh).on_click(act(cx, RepoAct::Ssh(true)))),
            ),
        )
        .child(
            choice(
                palette,
                "clone-by-default",
                explore.by_default,
                true,
                "Include in new pods by default",
                "Ticked already when a new pod is set up in this project.",
            )
            .on_click(act(cx, RepoAct::ByDefault)),
        );
    if !sheet.for_pod {
        body = body.child(
            choice(palette, "explore-pod", explore.pod, true, "Start a pod in it", "“First steps”, opened when the clone is ready.")
                .on_click(act(cx, RepoAct::Pod)),
        );
    }
    body = body.children(steps(palette, sheet));
    let title = if sheet.working {
        "Cloning…"
    } else if explore.pod && !sheet.for_pod {
        "Clone and Start"
    } else {
        "Clone"
    };
    let go = chosen.to_string();
    card(palette, "explore-sheet", 540.0)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(8.0))
                .px(pt(20.0))
                .pt(pt(16.0))
                .child(div().text_size(pt(15.0)).font_weight(FontWeight::SEMIBOLD).child("Clone"))
                .child(div().truncate().text_size(pt(13.0)).text_color(palette.secondary()).child(chosen.to_string())),
        )
        .child(div().id("clone-options-scroll").flex_1().min_h_0().overflow_y_scroll().child(body))
        .child(
            foot(palette)
                .child(
                    pill_button(palette, "clone-back", None, "Back", false)
                        .when(!sheet.working, |this| this.on_click(act(cx, RepoAct::Back))),
                )
                .child(div().flex_1())
                .child(pill_button(palette, "explore-close", None, "Cancel", false).on_click(act(cx, RepoAct::Cancel)))
                .child(
                    pill_button(palette, "clone-go", Some("arrow-down"), title, true)
                        .when(sheet.working, |this| this.opacity(0.5))
                        .when(!sheet.working, |this| this.on_click(act(cx, RepoAct::Clone(go)))),
                ),
        )
        .into_any_element()
}

pub fn overlay(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let sheet = shell.repo_sheet.as_ref()?;
    let content = match &sheet.kind {
        Kind::New(new) => new_repo(shell, sheet, new, cx),
        Kind::Explore(found) => explore(shell, sheet, found, cx),
        Kind::Publish(found) => publish(shell, sheet, found, cx),
    };
    Some(
        div()
            .id("repo-sheet-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::black().opacity(if shell.palette.dark { 0.45 } else { 0.25 }))
            .child(content)
            .into_any_element(),
    )
}

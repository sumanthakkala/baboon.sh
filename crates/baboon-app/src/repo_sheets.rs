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
}

pub struct Explore {
    pub query: Entity<TextInput>,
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
                if let Some(sheet) = &mut this.repo_sheet {
                    sheet.problem = None;
                    if let Kind::Explore(explore) = &mut sheet.kind {
                        explore.filter = text.clone();
                    }
                }
                cx.notify();
            }
            InputEvent::Submitted(_) => {
                if matches!(this.repo_sheet.as_ref().map(|sheet| &sheet.kind), Some(Kind::New(_) | Kind::Publish(_))) {
                    this.run(Act::Repo(RepoAct::Create), window, cx);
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
                    }),
                    for_pod: false,
                    working: false,
                    problem: None,
                    steps: Vec::new(),
                    _subscriptions: vec![on_name, on_description],
                });
            }
            RepoAct::Explore => {
                if self.snapshot.selected().is_none() {
                    return;
                }
                let (query, on_query) = self.repo_field("Search your repositories", window, cx);
                window.focus(&gpui::Focusable::focus_handle(query.read(cx), cx), cx);
                self.repo_sheet = Some(RepoSheet {
                    kind: Kind::Explore(Explore { query, filter: String::new(), repos: None, pod: true, cloning: None }),
                    for_pod: false,
                    working: false,
                    problem: None,
                    steps: Vec::new(),
                    _subscriptions: vec![on_query],
                });
                self.ask_then(
                    cx,
                    |api| api.call_tool("list_github_repos", &args(json!({ "limit": 300, "include_forks": true }))),
                    |shell, listed, cx| {
                        if let Some(RepoSheet { kind: Kind::Explore(explore), .. }) = &mut shell.repo_sheet {
                            explore.repos = Some(listed.map(|value| value.as_array().cloned().unwrap_or_default()));
                            cx.notify();
                        }
                    },
                );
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
                let Some(sheet) = &mut self.repo_sheet else { return };
                sheet.problem = None;
                let mut ask_owners = false;
                match (&mut sheet.kind, change) {
                    (Kind::New(new), RepoAct::Template(template)) => new.template = template,
                    (Kind::New(new), RepoAct::Pod) => new.pod = !new.pod,
                    (Kind::Explore(explore), RepoAct::Pod) => explore.pod = !explore.pod,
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
        });
        if new.publish {
            let Some(owner) = new.owner.clone() else {
                sheet.problem = Some("GitHub has not said who you can create under yet.".into());
                cx.notify();
                return;
            };
            asked["owner"] = json!(owner);
            asked["visibility"] = json!(if new.private { "private" } else { "public" });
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
        let asked = json!({ "repo": repo, "no_pod": !explore.pod });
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
        .child(
            div()
                .flex()
                .flex_col()
                .gap(pt(5.0))
                .child(label(palette, "Starts with"))
                .child(templates)
                .child(div().text_size(pt(11.5)).text_color(palette.secondary()).child(about)),
        )
        .child(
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

fn explore(shell: &Shell, sheet: &RepoSheet, explore: &Explore, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let words: Vec<String> = explore.filter.to_lowercase().split_whitespace().map(str::to_string).collect();
    let mut list = div().flex().flex_col().gap(pt(2.0));
    match &explore.repos {
        None => {
            list = list.child(
                div().py(pt(30.0)).text_size(pt(12.5)).text_color(palette.secondary()).child("Reading your repositories from GitHub…"),
            )
        }
        Some(Err(why)) => list = list.child(div().py(pt(20.0)).text_size(pt(12.5)).text_color(palette.red()).child(why.clone())),
        Some(Ok(repos)) => {
            let text = |repo: &Value, key: &str| repo[key].as_str().unwrap_or("").to_string();
            let shown: Vec<&Value> = repos
                .iter()
                .filter(|repo| {
                    let all = format!("{} {} {}", text(repo, "repo"), text(repo, "description"), text(repo, "language")).to_lowercase();
                    words.iter().all(|word| all.contains(word))
                })
                .take(80)
                .collect();
            if shown.is_empty() {
                list = list.child(div().py(pt(20.0)).text_size(pt(12.5)).text_color(palette.secondary()).child("No repository matches."));
            }
            for repo in shown {
                let name = text(repo, "repo");
                let cloned = repo["cloned"].as_array().is_some_and(|places| !places.is_empty());
                let busy = explore.cloning.as_deref() == Some(name.as_str());
                let mut facts = Vec::new();
                if repo["private"].as_bool().unwrap_or(false) {
                    facts.push("private".to_string());
                }
                if repo["fork"].as_bool().unwrap_or(false) {
                    facts.push("fork".to_string());
                }
                if !text(repo, "language").is_empty() {
                    facts.push(text(repo, "language"));
                }
                if cloned {
                    facts.push("already cloned".to_string());
                }
                let button = if busy {
                    div().text_size(pt(11.5)).text_color(palette.secondary()).child("Cloning…").into_any_element()
                } else {
                    pill_button(palette, format!("clone-{name}"), Some("arrow-down"), if cloned { "Clone Again" } else { "Clone" }, false)
                        .when(sheet.working, |this| this.opacity(0.5))
                        .when(!sheet.working, |this| this.on_click(act(cx, RepoAct::Clone(name.clone()))))
                        .into_any_element()
                };
                list = list.child(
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
                                .child(div().truncate().font_weight(FontWeight::MEDIUM).child(name.clone()))
                                .child(
                                    div().truncate().text_size(pt(11.0)).text_color(palette.secondary()).child(
                                        [text(repo, "description")]
                                            .into_iter()
                                            .filter(|part| !part.is_empty())
                                            .chain(facts)
                                            .collect::<Vec<_>>()
                                            .join(" · "),
                                    ),
                                ),
                        )
                        .child(button),
                );
            }
        }
    }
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
                .child(boxed(palette, &explore.query)),
        )
        .child(div().id("explore-scroll").flex_1().min_h_0().overflow_y_scroll().px(pt(12.0)).child(list))
        .children(steps(palette, sheet).map(|steps| div().flex_none().px(pt(20.0)).py(pt(8.0)).child(steps)))
        .child(
            foot(palette)
                .child(
                    div().flex_1().child(
                        choice(palette, "explore-pod", explore.pod, true, "Start a pod in it", "Opened when the clone is ready.")
                            .on_click(act(cx, RepoAct::Pod)),
                    ),
                )
                .child(pill_button(palette, "explore-close", None, "Close", false).on_click(act(cx, RepoAct::Cancel))),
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

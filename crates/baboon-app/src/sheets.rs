//! The window's sheets: New Pod, Delete Pod, and the progress of a slow operation.
//!
//! A sheet is a card over the dimmed window. What it asks for runs on the engine's worker; an
//! operation writes its steps into `Operations` as they happen, and the window looks at that
//! record — never at the engine — while one is under way, so Hide, Abort and the bar answer
//! at once whatever git is doing.

use crate::controls::pill_button;
use crate::icons::icon;
use crate::input::{InputEvent, TextInput};
use crate::settings::SettingsAct;
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::engine::{PodRequest, StepStatus};
use baboon_core::models::{IssueRef, Pod, Project};
use baboon_core::naming;
use baboon_core::operations::Progress;
use baboon_server::api::DeletePreview;
use gpui::{div, prelude::*, AnyElement, Context, Div, Entity, Focusable, FontWeight, SharedString, Subscription, Window};
use std::collections::BTreeSet;
use std::time::Duration;
use uuid::Uuid;

/// What a sheet's controls ask for.
#[derive(Clone, Debug, PartialEq)]
pub enum SheetAct {
    /// In the project given, else the one selected.
    NewPod(Option<Uuid>),
    /// A new worktree of one repository: the sheet with that repository alone picked.
    NewPodWith {
        project: Uuid,
        repo: String,
    },
    DeletePod {
        project: Uuid,
        slug: String,
    },
    /// Several pods chosen together on the Pods page, asked about in one sheet.
    DeletePods(Vec<(Uuid, String)>),
    Dismiss,
    Submit,
    ToggleRepo(String),
    Repos(RepoChoice),
    Tracker(usize),
    PickIssue(usize),
    DropIssue(usize),
    Toggle(DeleteChoice),
    /// The operations under way and finished, as a menu.
    Activity,
    ShowOperation(Uuid),
    HideOperation,
    Abort(Uuid),
    Clear(Uuid),
    ClearFinished,
    /// Opens the pod the operation on show has made, and closes the sheet.
    OpenMade,
    /// What the finished operation on show offers to do next (its page on GitHub, its folder).
    Finish,
}

/// What a finished operation's offer does: `open:<url>` opens a page, `reveal:<path>` shows a
/// file or folder in the Finder.
pub fn finish_act(action: &str) -> Option<Act> {
    if action == "relaunch" {
        return Some(Act::Quit(crate::app_menu::QuitAct::Relaunch));
    }
    if let Some(url) = action.strip_prefix("open:") {
        return Some(Act::OpenUrl(url.to_string()));
    }
    action.strip_prefix("reveal:").map(|path| Act::RevealInFinder(path.to_string()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepoChoice {
    Defaults,
    All,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteChoice {
    StopRunning,
    Branches,
    Sessions,
    Nested,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Name,
    Slug,
    Branch,
    Base,
    Query,
}

pub enum Sheet {
    NewPod(NewPod),
    DeletePod(DeletePod),
    /// The operation `Operations` has on show.
    Operation,
    /// Which terminal app to open folders in.
    Terminal(crate::terminal_chooser::Chooser),
    /// A question before something is done, or a plain message with nothing to decide.
    Question(Question),
}

/// What is asked, and what Return does about it. With no act it is a message: one button.
#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub title: String,
    pub detail: String,
    pub confirm: String,
    pub destructive: bool,
    pub act: Option<Act>,
}

pub struct NewPod {
    pub project: Project,
    pub name: Entity<TextInput>,
    pub slug: Entity<TextInput>,
    pub branch: Entity<TextInput>,
    pub base: Entity<TextInput>,
    pub query: Entity<TextInput>,
    /// Typed by hand: the name no longer writes it.
    pub slug_edited: bool,
    pub branch_edited: bool,
    pub repos: BTreeSet<String>,
    /// The trackers that are connected; `None` until the engine has said.
    pub trackers: Option<Vec<&'static str>>,
    pub tracker: usize,
    pub found: Vec<IssueRef>,
    pub searching: bool,
    search: u64,
    pub issues: Vec<IssueRef>,
    pub error: Option<String>,
    /// Why no worktree can be made now (the disk is below the Headroom minimum), read once
    /// when the sheet opens.
    pub room_problem: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl NewPod {
    /// The folder's name as it will be: what was typed, made safe.
    pub fn final_slug(&self, cx: &gpui::App) -> String {
        naming::slug(self.slug.read(cx).text())
    }

    pub fn request(&self, cx: &gpui::App) -> Result<PodRequest, String> {
        let slug = self.final_slug(cx);
        if slug.is_empty() {
            return Err("Give the pod a name: its folders are named after it.".into());
        }
        let repos: Vec<_> = self.project.repos.iter().filter(|repo| self.repos.contains(&repo.name)).cloned().collect();
        if repos.is_empty() {
            return Err("Pick at least one repository.".into());
        }
        let name = self.name.read(cx).text().trim().to_string();
        let branch = self.branch.read(cx).text().trim().to_string();
        Ok(PodRequest {
            name: if name.is_empty() { slug.clone() } else { name },
            branch: if branch.is_empty() { slug.clone() } else { branch },
            slug,
            issues: self.issues.clone(),
            repos,
            base_branch: self.base.read(cx).text().trim().to_string(),
        })
    }
}

pub struct DeletePod {
    pub pod: Pod,
    /// The pods chosen along with it, when several are deleted as one.
    pub others: Vec<Pod>,
    pub name: String,
    /// What would stop and what would go with it; `None` while the process table is read.
    pub preview: Option<DeletePreview>,
    pub stop_running: bool,
    pub branches: bool,
    pub sessions: bool,
    pub nested: bool,
}

/// "1.2 GB", for the size of what a delete would take.
pub fn bytes(count: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if count < 1000 {
        return format!("{count} bytes");
    }
    let mut value = count as f64 / 1000.0;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// An answer from the worker, waiting for its turn to be applied.
pub(crate) type Answer = Box<dyn FnOnce(&mut Shell, &mut Context<Shell>)>;

impl Shell {
    fn sheet_field(
        &self,
        placeholder: &str,
        field: Field,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<TextInput>, Subscription) {
        let (hint, caret, selection) = (self.palette.tertiary(), self.palette.accent, self.palette.accent.opacity(0.3));
        let input = cx.new(|cx| {
            let mut input = TextInput::new(placeholder.to_string(), cx);
            input.colors(hint, caret, selection);
            input
        });
        let subscription = cx.subscribe_in(&input, window, move |this: &mut Shell, _, event: &InputEvent, window, cx| {
            this.sheet_typed(field, event, window, cx)
        });
        (input, subscription)
    }

    /// Runs a job on the engine's worker and hands what it answers back to the window.
    pub(crate) fn ask_then<T: Send + 'static>(
        &self,
        cx: &mut Context<Self>,
        job: impl FnOnce(&mut baboon_server::api::Api) -> T + Send + 'static,
        then: impl FnOnce(&mut Shell, T, &mut Context<Shell>) + 'static,
    ) {
        let (answer, answered) = futures::channel::oneshot::channel::<T>();
        self.ask(move |api| {
            let _ = answer.send(job(api));
        });
        // The worker answers in the order it was asked, but each answer wakes a task of its
        // own and nothing says which task runs first: an older read applied after a newer one
        // would put stale rows back on screen. So an answer waits for every one asked before it.
        let turn = self.asked.get();
        self.asked.set(turn + 1);
        cx.spawn(async move |this, cx| {
            let value = answered.await.ok();
            let _ = this.update(cx, |shell, cx| {
                // An answer that never came (the engine went away) still takes its turn.
                let apply: Answer = match value {
                    Some(value) => Box::new(move |shell, cx| then(shell, value, cx)),
                    None => Box::new(|_, _| {}),
                };
                shell.answers.insert(turn, apply);
                while let Some(apply) = shell.answers.remove(&shell.answered) {
                    shell.answered += 1;
                    apply(shell, cx);
                }
            });
        })
        .detach();
    }

    pub fn open_new_pod(&mut self, project: Option<Uuid>, window: &mut Window, cx: &mut Context<Self>) {
        let found = match project {
            Some(id) => self.snapshot.project(id),
            None => self.snapshot.selected(),
        };
        let Some(project) = found.cloned() else { return };
        let (name, on_name) = self.sheet_field("What is this pod for?", Field::Name, window, cx);
        let (slug, on_slug) = self.sheet_field("slug", Field::Slug, window, cx);
        let (branch, on_branch) = self.sheet_field("branch name", Field::Branch, window, cx);
        let (base, on_base) = self.sheet_field("auto (origin/HEAD, main, master)", Field::Base, window, cx);
        let (query, on_query) = self.sheet_field("Search tickets or type an identifier like DEMO-123", Field::Query, window, cx);
        let repos = project.default_repos().into_iter().map(|repo| repo.name).collect();
        window.focus(&name.focus_handle(cx), cx);
        self.sheet = Some(Sheet::NewPod(NewPod {
            project,
            name,
            slug,
            branch,
            base,
            query,
            slug_edited: false,
            branch_edited: false,
            repos,
            trackers: None,
            tracker: 0,
            found: Vec::new(),
            searching: false,
            search: 0,
            issues: Vec::new(),
            error: None,
            room_problem: None,
            _subscriptions: vec![on_name, on_slug, on_branch, on_base, on_query],
        }));
        self.ask_then(
            cx,
            |api| (api.trackers(), api.engine.worktree_room_problem()),
            |shell, (trackers, room_problem), cx| {
                if let Some(Sheet::NewPod(sheet)) = &mut shell.sheet {
                    sheet.room_problem = room_problem;
                    sheet.trackers = Some(trackers);
                    cx.notify();
                }
            },
        );
        cx.notify();
    }

    fn sheet_typed(&mut self, field: Field, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::Cancelled => self.run(Act::Sheet(SheetAct::Dismiss), window, cx),
            InputEvent::Submitted(_) if field == Field::Query => self.search_tickets(cx),
            InputEvent::Submitted(_) => self.run(Act::Sheet(SheetAct::Submit), window, cx),
            InputEvent::Changed(text) => {
                let Some(Sheet::NewPod(sheet)) = &mut self.sheet else { return };
                sheet.error = None;
                match field {
                    // The name writes the folder and the branch until either is typed by hand.
                    Field::Name if sheet.issues.is_empty() => {
                        let derived = naming::slug(text);
                        if !sheet.slug_edited {
                            sheet.slug.update(cx, |input, cx| input.set_text(&derived, cx));
                        }
                        if !sheet.branch_edited {
                            sheet.branch.update(cx, |input, cx| input.set_text(&derived, cx));
                        }
                    }
                    Field::Slug => sheet.slug_edited = !text.is_empty(),
                    Field::Branch => sheet.branch_edited = !text.is_empty(),
                    Field::Query => {
                        // Searched once the typing has stopped for a moment.
                        sheet.search += 1;
                        let asked = sheet.search;
                        cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(Duration::from_millis(300)).await;
                            let _ = this.update(cx, |shell: &mut Shell, cx| {
                                if matches!(&shell.sheet, Some(Sheet::NewPod(sheet)) if sheet.search == asked) {
                                    shell.search_tickets(cx);
                                }
                            });
                        })
                        .detach();
                    }
                    _ => {}
                }
                cx.notify();
            }
        }
    }

    fn search_tickets(&mut self, cx: &mut Context<Self>) {
        let Some(Sheet::NewPod(sheet)) = &mut self.sheet else { return };
        let query = sheet.query.read(cx).text().trim().to_string();
        let Some(tracker) = sheet.trackers.as_ref().and_then(|trackers| trackers.get(sheet.tracker).copied()) else { return };
        sheet.search += 1;
        let asked = sheet.search;
        if query.is_empty() {
            sheet.found.clear();
            sheet.searching = false;
            cx.notify();
            return;
        }
        sheet.searching = true;
        cx.notify();
        self.ask_then(
            cx,
            move |api| api.tickets(tracker, &query),
            move |shell, found, cx| {
                let Some(Sheet::NewPod(sheet)) = &mut shell.sheet else { return };
                if sheet.search != asked {
                    return;
                }
                sheet.searching = false;
                match found {
                    Ok(found) => sheet.found = found,
                    Err(problem) => {
                        sheet.found.clear();
                        sheet.error = Some(problem);
                    }
                }
                cx.notify();
            },
        );
    }

    pub fn open_delete_pod(&mut self, project: Uuid, slug: &str, cx: &mut Context<Self>) {
        self.open_delete_pods(vec![(project, slug.to_string())], cx)
    }

    /// Asks about deleting the pods given, one sheet for all of them: what runs in any of
    /// them, what would go with them. The ones that are gone meanwhile are left out.
    pub fn open_delete_pods(&mut self, chosen: Vec<(Uuid, String)>, cx: &mut Context<Self>) {
        let mut pods: Vec<Pod> = chosen.iter().filter_map(|(project, slug)| self.pod(*project, slug).cloned()).collect();
        if pods.is_empty() {
            return;
        }
        let pod = pods.remove(0);
        let asked = (pod.project_id, pod.slug.clone());
        let name = pod.name();
        let every: Vec<Pod> = std::iter::once(pod.clone()).chain(pods.iter().cloned()).collect();
        self.sheet = Some(Sheet::DeletePod(DeletePod {
            name,
            others: pods,
            pod: pod.clone(),
            preview: None,
            stop_running: true,
            branches: false,
            sessions: false,
            nested: false,
        }));
        self.ask_then(
            cx,
            // One account for all of them: what runs in any, what any would take along.
            move |api| {
                let mut all = DeletePreview::default();
                for each in &every {
                    let one = api.delete_preview(each);
                    all.running.extend(one.running);
                    all.logs += one.logs;
                    all.log_bytes += one.log_bytes;
                    all.nested.extend(one.nested);
                    all.held.extend(one.held);
                }
                // A pod chosen itself is not also "spun off".
                all.nested.retain(|(slug, _)| !every.iter().any(|each| each.slug == *slug));
                // What the last delete chose is what this one starts with.
                let kept = |key: &str| api.engine.setting_at(&[key]).and_then(|value| value.as_bool()).unwrap_or(false);
                let any_branch = every.iter().any(|each| each.branch().is_some());
                (all, any_branch && kept("deleteBranchOnPodDelete"), kept("deleteSessionsOnPodDelete"))
            },
            move |shell, (preview, branches, sessions), cx| {
                if let Some(Sheet::DeletePod(sheet)) = &mut shell.sheet {
                    if (sheet.pod.project_id, sheet.pod.slug.clone()) == asked {
                        // Only while the answer is still the first: a choice made meanwhile stands.
                        if sheet.preview.is_none() {
                            sheet.branches |= branches;
                            sheet.sessions |= sessions;
                        }
                        sheet.preview = Some(preview);
                        cx.notify();
                    }
                }
            },
        );
        cx.notify();
    }

    /// With the setting on (or an operation that ends somewhere else) and nothing failed: a
    /// moment to see the last tick land, then the sheet is gone. A pod's creation waits to be
    /// opened, and one that offers something to do next waits for that.
    fn close_operation_if_wanted(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.sheet, Some(Sheet::Operation)) {
            return;
        }
        let Some(operation) = self.operations.shown() else { return };
        let wanted = self.snapshot.prefs.auto_close_log || operation.closes_when_done;
        if !wanted
            || !operation.is_finished
            || operation.pod.is_some()
            || operation.finish_action.is_some()
            || operation.has_failures()
            || operation.cancel_requested
        {
            return;
        }
        let id = operation.id;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(900)).await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                if shell.operations.shown_id() == Some(id) && matches!(shell.sheet, Some(Sheet::Operation)) {
                    shell.operations.dismiss(id);
                    shell.sheet = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Redraws while an operation is under way: the record is looked at, never the engine.
    pub fn watch_operations(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.watching_operations, true) {
            return;
        }
        let operations = self.operations.clone();
        cx.spawn(async move |this, cx| {
            let mut seen = operations.revision();
            loop {
                cx.background_executor().timer(Duration::from_millis(120)).await;
                let now = operations.revision();
                let running = operations.running();
                let told = this.update(cx, |shell: &mut Shell, cx| {
                    // The last pass looks too: an operation can end before the first look at it.
                    if now != seen || running == 0 {
                        shell.sync_repo_steps();
                        cx.notify();
                        shell.close_operation_if_wanted(cx);
                    }
                    if running == 0 {
                        shell.watching_operations = false;
                    }
                });
                seen = now;
                if told.is_err() || running == 0 {
                    return;
                }
            }
        })
        .detach();
    }

    fn create_pod(&mut self, cx: &mut Context<Self>) {
        let Some(Sheet::NewPod(sheet)) = &mut self.sheet else { return };
        let request = match sheet.request(cx) {
            Ok(request) => request,
            Err(problem) => {
                sheet.error = Some(problem);
                cx.notify();
                return;
            }
        };
        let project = sheet.project.id;
        let titles: Vec<&str> = request.repos.iter().map(|repo| repo.name.as_str()).collect();
        let log = self.operations.begin(Progress::titled("Creating pod", "Pod created", &request.name, &titles), true, true);
        self.sheet = Some(Sheet::Operation);
        self.ask(move |api| {
            let steps = api.engine.create_pod_logged(project, &request, &log);
            if steps.iter().any(|step| step.status == StepStatus::Done) {
                log.set_pod(project, &request.slug);
            }
            log.finish();
            api.refresh_activity(true);
        });
        self.watch_operations(cx);
        cx.notify();
    }

    fn delete_pod(&mut self, cx: &mut Context<Self>) {
        let Some(Sheet::DeletePod(sheet)) = &self.sheet else { return };
        let pods: Vec<&Pod> = std::iter::once(&sheet.pod).chain(&sheet.others).collect();
        let calls: Vec<serde_json::Map<String, serde_json::Value>> = pods
            .iter()
            .map(|pod| {
                let mut args = serde_json::Map::new();
                args.insert("project".into(), pod.project_id.hyphenated().to_string().into());
                args.insert("pod".into(), pod.slug.clone().into());
                // The sheet has named who holds the folders; deleting is the answer to that.
                args.insert("force".into(), true.into());
                args.insert("stop_running".into(), sheet.stop_running.into());
                args.insert("delete_branches".into(), sheet.branches.into());
                args.insert("delete_sessions".into(), sheet.sessions.into());
                args.insert("delete_nested_pods".into(), sheet.nested.into());
                args
            })
            .collect();
        // One operation for all of them: a step a pod, in the order they were chosen.
        let several = pods.len() > 1;
        let names: Vec<String> = pods.iter().map(|pod| pod.name()).collect();
        let steps: Vec<&str> = if several { names.iter().map(String::as_str).collect() } else { vec!["Remove the pod and its worktrees"] };
        let subject = if several { format!("{} pods", pods.len()) } else { sheet.name.clone() };
        let log = self.operations.begin(
            Progress::titled(
                if several { "Deleting pods" } else { "Deleting pod" },
                if several { "Pods deleted" } else { "Pod deleted" },
                &subject,
                &steps,
            ),
            true,
            true,
        );
        // What was chosen is what the next delete starts with; the spun-off pods are not
        // remembered, so opting into those stays a decision taken each time.
        let (branches, sessions) = (sheet.branches, sheet.sessions);
        self.sheet = Some(Sheet::Operation);
        self.ask(move |api| {
            api.engine.set_setting(&["deleteBranchOnPodDelete"], branches.into());
            api.engine.set_setting(&["deleteSessionsOnPodDelete"], sessions.into());
            for (step, args) in calls.iter().enumerate() {
                // Abort between pods keeps what was done and leaves the rest.
                if log.is_cancelled() {
                    break;
                }
                log.step(step, StepStatus::Running);
                match api.call_tool("delete_pod", args) {
                    Ok(_) => log.step(step, StepStatus::Done),
                    Err(problem) => log.step(step, StepStatus::Failed(problem)),
                }
            }
            log.finish();
        });
        self.watch_operations(cx);
        cx.notify();
    }

    pub fn sheet_act(&mut self, act: SheetAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            SheetAct::NewPod(project) => self.open_new_pod(project, window, cx),
            SheetAct::NewPodWith { project, repo } => {
                self.open_new_pod(Some(project), window, cx);
                if let Some(Sheet::NewPod(sheet)) = &mut self.sheet {
                    sheet.repos = BTreeSet::from([repo]);
                }
            }
            SheetAct::DeletePod { project, slug } => self.open_delete_pod(project, &slug, cx),
            SheetAct::DeletePods(chosen) => self.open_delete_pods(chosen, cx),
            SheetAct::Dismiss => {
                if matches!(self.sheet, Some(Sheet::Operation)) {
                    self.operations.hide();
                }
                self.sheet = None;
                window.focus(&self.focus_handle(cx), cx);
            }
            SheetAct::Submit => match &self.sheet {
                Some(Sheet::NewPod(_)) => self.create_pod(cx),
                Some(Sheet::DeletePod(_)) => self.delete_pod(cx),
                Some(Sheet::Terminal(_)) => self.terminal_act(crate::terminal_chooser::TerminalAct::Open, cx),
                Some(Sheet::Question(question)) => {
                    let act = question.act.clone();
                    self.sheet = None;
                    window.focus(&self.focus_handle(cx), cx);
                    if let Some(act) = act {
                        self.run(act, window, cx);
                    }
                }
                _ => {}
            },
            SheetAct::ToggleRepo(name) => {
                if let Some(Sheet::NewPod(sheet)) = &mut self.sheet {
                    if !sheet.repos.remove(&name) {
                        sheet.repos.insert(name);
                    }
                    sheet.error = None;
                }
            }
            SheetAct::Repos(choice) => {
                if let Some(Sheet::NewPod(sheet)) = &mut self.sheet {
                    sheet.repos = match choice {
                        RepoChoice::Defaults => sheet.project.default_repos().into_iter().map(|repo| repo.name).collect(),
                        RepoChoice::All => sheet.project.repos.iter().map(|repo| repo.name.clone()).collect(),
                        RepoChoice::None => BTreeSet::new(),
                    };
                }
            }
            SheetAct::Tracker(index) => {
                if let Some(Sheet::NewPod(sheet)) = &mut self.sheet {
                    sheet.tracker = index;
                    sheet.found.clear();
                }
                self.search_tickets(cx);
            }
            SheetAct::PickIssue(index) => {
                if let Some(Sheet::NewPod(sheet)) = &mut self.sheet {
                    let Some(issue) = sheet.found.get(index).cloned() else { return };
                    if !sheet.issues.iter().any(|each| each.identifier == issue.identifier) {
                        // The first ticket names the pod: its title, its identifier as the
                        // folder, the branch its tracker suggests.
                        if sheet.issues.is_empty() {
                            let (slug, branch) = (issue.identifier.to_lowercase(), issue.branch_name.clone());
                            sheet.name.update(cx, |input, cx| input.set_text(&issue.title, cx));
                            if !sheet.slug_edited {
                                sheet.slug.update(cx, |input, cx| input.set_text(&slug, cx));
                            }
                            if !sheet.branch_edited {
                                let branch = if branch.is_empty() { slug.clone() } else { branch };
                                sheet.branch.update(cx, |input, cx| input.set_text(&branch, cx));
                            }
                        }
                        sheet.issues.push(issue);
                    }
                    sheet.found.clear();
                    sheet.query.update(cx, |input, cx| input.set_text("", cx));
                }
            }
            SheetAct::DropIssue(index) => {
                if let Some(Sheet::NewPod(sheet)) = &mut self.sheet {
                    if index < sheet.issues.len() {
                        sheet.issues.remove(index);
                    }
                }
            }
            SheetAct::Toggle(choice) => {
                if let Some(Sheet::DeletePod(sheet)) = &mut self.sheet {
                    let flag = match choice {
                        DeleteChoice::StopRunning => &mut sheet.stop_running,
                        DeleteChoice::Branches => &mut sheet.branches,
                        DeleteChoice::Sessions => &mut sheet.sessions,
                        DeleteChoice::Nested => &mut sheet.nested,
                    };
                    *flag = !*flag;
                }
            }
            SheetAct::Activity => {
                // The list under the button: a row for each operation, with its bar and buttons.
                let popover = crate::indicators::Popover { position: window.mouse_position(), about: crate::indicators::About::Activity };
                self.run(Act::Popover(Some(popover)), window, cx);
                return;
            }
            SheetAct::ShowOperation(id) => {
                if self.operations.show(id) {
                    self.sheet = Some(Sheet::Operation);
                }
            }
            SheetAct::HideOperation => {
                self.operations.hide();
                self.sheet = None;
            }
            SheetAct::Abort(id) => self.operations.cancel(id),
            SheetAct::Clear(id) => {
                self.operations.dismiss(id);
                if self.operations.shown_id().is_none() && matches!(self.sheet, Some(Sheet::Operation)) {
                    self.sheet = None;
                }
            }
            SheetAct::ClearFinished => self.operations.dismiss_finished(),
            SheetAct::Finish => {
                let Some(progress) = self.operations.shown() else { return };
                let Some(next) = progress.finish_action.as_ref().and_then(|offer| finish_act(&offer.action)) else { return };
                self.operations.dismiss(progress.id);
                self.sheet = None;
                self.run(next, window, cx);
                return;
            }
            SheetAct::OpenMade => {
                let Some(progress) = self.operations.shown() else { return };
                self.operations.dismiss(progress.id);
                self.sheet = None;
                if let Some((project, slug)) = progress.pod {
                    self.run(Act::OpenPod { project, slug }, window, cx);
                    return;
                }
            }
        }
        cx.notify();
    }
}

// MARK: Drawing

pub(crate) type Clicked = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App)>;

fn act(cx: &mut Context<Shell>, act: SheetAct) -> Clicked {
    Box::new(cx.listener(move |this, _, window, cx| this.run(Act::Sheet(act.clone()), window, cx)))
}

pub(crate) fn label(palette: &Palette, text: &str) -> Div {
    div().text_size(pt(11.0)).font_weight(FontWeight::SEMIBOLD).text_color(palette.secondary()).child(text.to_uppercase())
}

/// The top of a sheet, ruled off from what is under it: what it is about, a line on what it
/// does, and at the end whose it is.
pub(crate) fn head(
    palette: &Palette,
    lead: Option<(&'static str, gpui::Hsla)>,
    title: impl Into<SharedString>,
    size: f32,
    about: Option<String>,
    end: Option<AnyElement>,
) -> Div {
    div()
        .flex()
        .flex_none()
        .items_start()
        .gap(pt(12.0))
        .w_full()
        .px(pt(20.0))
        .py(pt(16.0))
        .border_b_1()
        .border_color(palette.primary(0.09))
        .children(lead.map(|(glyph, ink)| div().flex_none().child(icon(glyph).size(pt(20.0)).text_color(ink))))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(pt(3.0))
                .child(div().text_size(pt(size)).font_weight(FontWeight::SEMIBOLD).child(title.into()))
                .children(about.map(|text| div().text_size(pt(12.0)).text_color(palette.secondary()).child(text))),
        )
        .children(end)
}

/// The project a sheet works in, at the end of its head.
fn head_project(palette: &Palette, name: &str) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(5.0))
        .max_w(pt(220.0))
        .pt(pt(3.0))
        .child(icon("folder").size(pt(12.0)).text_color(palette.secondary()))
        .child(div().min_w_0().truncate().text_size(pt(12.5)).text_color(palette.secondary()).child(name.to_string()))
        .into_any_element()
}

/// A part of a sheet: its name, and a word on it.
pub(crate) fn section(title: &str) -> Div {
    div().text_size(pt(13.0)).font_weight(FontWeight::BOLD).child(title.to_string())
}

pub(crate) fn section_about(palette: &Palette, title: &str, about: &str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(pt(2.0))
        .child(section(title))
        .child(div().text_size(pt(10.0)).text_color(palette.secondary()).child(baboon_core::say::said(about)))
}

/// One of a few: a segmented switch, each choice's id, title, whether it is the one, and its click.
pub(crate) fn one_of(palette: &Palette, choices: Vec<(SharedString, SharedString, bool, Clicked)>) -> Div {
    use crate::controls::{segment, segmented_well, Segment};
    let mut well = segmented_well(palette);
    for (id, title, selected, clicked) in choices {
        well = well.child(segment(palette, &Segment { id, title, icon: None, selected }, false, 22.0).on_click(clicked));
    }
    div().flex().flex_none().child(well)
}

/// Where a step of an operation is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StepLook {
    Waiting,
    Running,
    Done,
    Failed,
}

/// A step's mark: a filled circle once it ended, an open one before it starts, and between
/// the two a turning one, still where nothing may move.
pub(crate) fn step_mark(shell: &Shell, id: impl Into<gpui::ElementId>, look: StepLook) -> AnyElement {
    let palette = &shell.palette;
    let filled = |glyph: &'static str, tint: gpui::Hsla| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(pt(16.0))
            .rounded_full()
            .bg(tint)
            .child(icon(glyph).size(pt(11.0)).text_color(gpui::white()))
            .into_any_element()
    };
    match look {
        StepLook::Done => filled("check", palette.green()),
        StepLook::Failed => filled("x", palette.red()),
        StepLook::Waiting => div().flex_none().size(pt(16.0)).rounded_full().border_1().border_color(palette.tertiary()).into_any_element(),
        StepLook::Running => {
            let mark = icon("refresh").flex_none().size(pt(16.0)).text_color(palette.accent);
            if !(shell.motion.runs && shell.motion.moving()) {
                return mark.into_any_element();
            }
            let turn = gpui::Animation::new(std::time::Duration::from_millis(1100)).repeat();
            use gpui::AnimationExt;
            mark.with_animation(id, turn, |mark, at| mark.with_transformation(gpui::Transformation::rotate(gpui::percentage(at))))
                .into_any_element()
        }
    }
}

pub(crate) fn boxed(palette: &Palette, input: &Entity<TextInput>) -> Div {
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .h(pt(26.0))
        .px(pt(8.0))
        .rounded(pt(6.0))
        .bg(palette.primary(0.05))
        .border_1()
        .border_color(palette.primary(0.13))
        .child(div().flex().flex_1().min_w_0().text_size(pt(12.5)).line_height(pt(18.0)).child(input.clone()))
}

fn row(name: &str, field: Div) -> Div {
    div()
        .flex()
        .items_center()
        .gap(pt(10.0))
        .w_full()
        .child(div().flex().flex_none().justify_end().w(pt(56.0)).text_size(pt(13.0)).child(name.to_string()))
        .child(field)
}

pub(crate) fn tick(palette: &Palette, on: bool) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(pt(15.0))
        .rounded(pt(4.0))
        .border_1()
        .map(|this| {
            if on {
                this.bg(palette.accent).border_color(palette.accent)
            } else {
                this.bg(palette.primary(0.04)).border_color(palette.primary(0.25))
            }
        })
        .when(on, |this| this.child(icon("check").size(pt(10.0)).text_color(palette.on_accent())))
}

/// A choice with a sentence under it; the whole row toggles it.
pub(crate) fn choice(palette: &Palette, id: &str, on: bool, enabled: bool, title: &str, detail: &str) -> gpui::Stateful<Div> {
    div()
        .id(SharedString::from(id.to_string()))
        .flex()
        .items_start()
        .gap(pt(9.0))
        .w_full()
        .when(enabled, |this| this.cursor_pointer())
        .when(!enabled, |this| this.opacity(0.5))
        .child(div().pt(pt(2.0)).child(tick(palette, on && enabled)))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(pt(2.0))
                .child(div().text_size(pt(13.0)).font_weight(FontWeight::MEDIUM).child(baboon_core::say::said(title)))
                .when(!detail.is_empty(), |this| {
                    this.child(div().text_size(pt(11.5)).text_color(palette.secondary()).child(baboon_core::say::said(detail)))
                }),
        )
}

/// What a sheet stands on: the theme's own ground a shade up, and never see-through, since the
/// page is right behind it.
pub(crate) fn ground(palette: &Palette) -> gpui::Hsla {
    let under = if palette.dark { crate::theme::hex(0x232326) } else { crate::theme::hex(0xFBFBFB) };
    let lift = if palette.dark { palette.primary(0.04) } else { gpui::white().opacity(0.5) };
    under.blend(palette.editor).blend(lift)
}

pub(crate) fn card(palette: &Palette, id: &'static str, width: f32) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .occlude()
        .flex()
        .flex_col()
        .w(pt(width))
        .max_w(gpui::relative(0.96))
        .max_h(gpui::relative(0.9))
        .rounded(pt(12.0))
        .bg(ground(palette))
        .border_1()
        .border_color(palette.primary(0.16))
        .shadow_lg()
        .text_size(pt(13.0))
        .text_color(palette.text())
}

pub(crate) fn foot(palette: &Palette) -> Div {
    div().flex().flex_none().items_center().gap(pt(8.0)).w_full().px(pt(20.0)).py(pt(14.0)).border_t_1().border_color(palette.primary(0.09))
}

fn new_pod(shell: &Shell, sheet: &NewPod, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let slug = sheet.final_slug(cx);
    let mut body =
        div().id("new-pod-body").flex().flex_col().gap(pt(16.0)).w_full().min_h_0().overflow_y_scroll().px(pt(20.0)).py(pt(16.0));

    // Tickets.
    let mut tickets = div().flex().flex_col().gap(pt(7.0)).w_full().child(section_about(
        palette,
        "Tickets",
        "Optional — picks the folder name and branch for you.",
    ));
    match &sheet.trackers {
        None => {}
        Some(trackers) if trackers.is_empty() => {
            tickets = tickets.child(
                div()
                    .text_size(pt(12.5))
                    .text_color(palette.secondary())
                    .child("No ticket tracker is connected. Connect Linear or Jira in Settings."),
            );
        }
        Some(trackers) => {
            let mut line = div().flex().items_center().gap(pt(8.0)).w_full();
            if trackers.len() > 1 {
                let choices = trackers.iter().enumerate().map(|(index, tracker)| {
                    let title = if *tracker == "jira" { "Jira" } else { "Linear" };
                    (format!("tracker-{tracker}").into(), title.into(), index == sheet.tracker, act(cx, SheetAct::Tracker(index)))
                });
                line = line.child(one_of(palette, choices.collect()));
            }
            let field =
                div().relative().flex().flex_1().min_w_0().child(boxed(palette, &sheet.query).pl(pt(26.0))).child(
                    div().absolute().left(pt(8.0)).top(pt(7.0)).child(icon("search").size(pt(12.0)).text_color(palette.secondary())),
                );
            tickets = tickets.child(line.child(field));
            if sheet.searching {
                tickets = tickets.child(div().text_size(pt(11.5)).text_color(palette.tertiary()).child("Searching…"));
            } else if sheet.found.is_empty() && !sheet.query.read(cx).text().trim().is_empty() {
                tickets = tickets.child(div().text_size(pt(11.5)).text_color(palette.secondary()).child("No ticket matches."));
            }
            let mut results = div().id("found-issues").flex().flex_col().w_full().max_h(pt(195.0)).overflow_y_scroll();
            for (index, issue) in sheet.found.iter().enumerate() {
                let picked = sheet.issues.iter().any(|each| each.identifier == issue.identifier);
                results = results.child(
                    div()
                        .id(SharedString::from(format!("found-issue-{index}")))
                        .flex()
                        .items_center()
                        .gap(pt(8.0))
                        .w_full()
                        .flex_none()
                        .h(pt(26.0))
                        .px(pt(8.0))
                        .rounded(pt(6.0))
                        .cursor_pointer()
                        .hover(|style| style.bg(palette.primary(0.07)))
                        .child(icon(if picked { "check-circle" } else { "circle" }).flex_none().size(pt(13.0)).text_color(if picked {
                            palette.accent
                        } else {
                            palette.tertiary()
                        }))
                        .child(
                            div()
                                .flex_none()
                                .w(pt(72.0))
                                .truncate()
                                .font_family(crate::terminal::FONT)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(pt(12.0))
                                .text_color(crate::pods::issue_tint(palette, issue))
                                .child(issue.identifier.clone()),
                        )
                        .child(div().flex_1().min_w_0().truncate().text_size(pt(12.5)).child(issue.title.clone()))
                        .child(div().flex_none().text_size(pt(11.0)).text_color(palette.tertiary()).child(issue.state_name.clone()))
                        .on_click(act(cx, SheetAct::PickIssue(index))),
                );
            }
            if !sheet.found.is_empty() {
                tickets = tickets.child(results);
            }
        }
    }
    if !sheet.issues.is_empty() {
        let mut chips = div().flex().flex_wrap().gap(pt(6.0));
        for (index, issue) in sheet.issues.iter().enumerate() {
            let tint = crate::pods::issue_tint(palette, issue);
            chips = chips.child(
                div()
                    .flex()
                    .items_center()
                    .gap(pt(5.0))
                    .h(pt(24.0))
                    .px(pt(9.0))
                    .rounded(pt(12.0))
                    .bg(tint.opacity(tint.a * 0.15))
                    .text_size(pt(12.0))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(tint).child(issue.identifier.clone()))
                    .child(div().max_w(pt(220.0)).truncate().child(issue.title.clone()))
                    .child(
                        div()
                            .id(SharedString::from(format!("drop-issue-{index}")))
                            .cursor_pointer()
                            .child(icon("x").size(pt(8.0)).text_color(palette.secondary()))
                            .on_click(act(cx, SheetAct::DropIssue(index))),
                    ),
            );
        }
        tickets = tickets.child(chips);
    }
    body = body.child(tickets);

    // What it is called and where it goes.
    let suffix = &sheet.project.worktrees_suffix;
    let place = format!("<repo>{suffix}/<repo>.{}", if slug.is_empty() { "…" } else { &slug });
    body = body.child(
        div()
            .flex()
            .flex_col()
            .gap(pt(8.0))
            .w_full()
            .child(section("Pod"))
            .child(row("Name", boxed(palette, &sheet.name)))
            .child(row(
                "Folder",
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(pt(8.0))
                    .child(boxed(palette, &sheet.slug).font_family(crate::terminal::FONT).flex_none().w(pt(190.0)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(crate::terminal::FONT)
                            .text_size(pt(11.0))
                            .text_color(palette.tertiary())
                            .child(place),
                    ),
            ))
            .child(row("Branch", boxed(palette, &sheet.branch).font_family(crate::terminal::FONT)))
            .child(row("Base", boxed(palette, &sheet.base).font_family(crate::terminal::FONT))),
    );

    // Which repositories get a worktree.
    let mut repos = div().flex().flex_col().gap(pt(4.0)).w_full().child(
        div()
            .flex()
            .items_center()
            .gap(pt(6.0))
            .w_full()
            .pb(pt(3.0))
            .child(section_about(palette, "Repositories", "One worktree is created per selected repository."))
            .child(div().flex_1())
            .child(
                pill_button(palette, "repos-defaults", None, "Defaults", false)
                    .h(pt(21.0))
                    .text_size(pt(11.5))
                    .on_click(act(cx, SheetAct::Repos(RepoChoice::Defaults))),
            )
            .child(
                pill_button(palette, "repos-all", None, "All", false)
                    .h(pt(21.0))
                    .text_size(pt(11.5))
                    .on_click(act(cx, SheetAct::Repos(RepoChoice::All))),
            )
            .child(
                pill_button(palette, "repos-none", None, "None", false)
                    .h(pt(21.0))
                    .text_size(pt(11.5))
                    .on_click(act(cx, SheetAct::Repos(RepoChoice::None))),
            ),
    );
    if sheet.project.repos.is_empty() {
        repos = repos.child(div().text_size(pt(12.5)).text_color(palette.secondary()).child("This project has no repositories yet."));
    }
    // A pod of this name is added to, not made again: the repositories it has are settled.
    let existing = shell.pod(sheet.project.id, &slug).filter(|pod| !pod.members.is_empty());
    let has = |repo: &str| existing.is_some_and(|pod| pod.members.iter().any(|member| member.repo_name == repo));
    for repo in &sheet.project.repos {
        let on = sheet.repos.contains(&repo.name);
        if has(&repo.name) {
            repos = repos.child(
                div()
                    .flex()
                    .items_center()
                    .gap(pt(9.0))
                    .w_full()
                    .h(pt(26.0))
                    .px(pt(6.0))
                    .opacity(0.55)
                    .child(tick(palette, true))
                    .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(repo.name.clone()))
                    .child(div().text_size(pt(11.0)).text_color(palette.secondary()).child("already exists")),
            );
            continue;
        }
        repos = repos.child(
            div()
                .id(SharedString::from(format!("repo-{}", repo.name)))
                .flex()
                .items_center()
                .gap(pt(9.0))
                .w_full()
                .h(pt(26.0))
                .px(pt(6.0))
                .rounded(pt(6.0))
                .cursor_pointer()
                .hover(|style| style.bg(palette.primary(0.06)))
                .child(tick(palette, on))
                .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(repo.name.clone()))
                .when(!repo.setup_command.is_empty(), |this| {
                    this.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(crate::terminal::FONT)
                            .text_size(pt(11.0))
                            .text_color(palette.tertiary())
                            .child(format!("runs: {}", repo.setup_command)),
                    )
                })
                .on_click(act(cx, SheetAct::ToggleRepo(repo.name.clone()))),
        );
    }
    // A new idea's repository, made without leaving the pod being set up: the same sheets, on
    // this project, and the repository comes back selected.
    repos = repos.child(
        div()
            .flex()
            .items_center()
            .gap(pt(6.0))
            .pt(pt(4.0))
            .child(div().flex_1())
            .child(
                pill_button(palette, "new-pod-from-github", Some("arrow-down"), "From GitHub…", false)
                    .h(pt(21.0))
                    .text_size(pt(11.5))
                    .tip(palette, format!("Clone one of your GitHub repositories into {} and add it to this pod", sheet.project.name))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.run(Act::Repo(crate::repo_sheets::RepoAct::ExploreForPod), window, cx)),
                    ),
            )
            .child(
                pill_button(palette, "new-pod-new-repo", Some("plus"), "New Repository…", false)
                    .h(pt(21.0))
                    .text_size(pt(11.5))
                    .tip(palette, format!("Make a repository in {} (and on GitHub) and add it to this pod", sheet.project.name))
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::Repo(crate::repo_sheets::RepoAct::NewForPod), window, cx))),
            ),
    );
    body = body.child(repos);
    if let Some(problem) = &sheet.error {
        body = body.child(div().text_size(pt(12.0)).text_color(palette.red()).child(problem.clone()));
    }
    if let Some(problem) = &sheet.room_problem {
        body = body.child(
            div()
                .flex()
                .items_start()
                .gap(pt(6.0))
                .text_size(pt(11.5))
                .text_color(palette.red())
                .child(div().pt(pt(2.0)).child(icon("drive").size(pt(12.0)).text_color(palette.red())))
                .child(div().flex_1().min_w_0().child(format!("Not now: {problem}.")))
                .child(
                    div()
                        .id("new-pod-headroom")
                        .flex_none()
                        .text_color(palette.accent)
                        .cursor_pointer()
                        .child("Headroom Settings…")
                        .on_click(cx.listener(|this, _, window, cx| {
                            let tab = baboon_core::settings_catalog::Tab::Headroom;
                            this.run(Act::Sheet(SheetAct::Dismiss), window, cx);
                            this.run(Act::Settings(crate::settings::SettingsAct::Open(Some(tab))), window, cx)
                        })),
                ),
        );
    }
    let adds_to = existing.map(|pod| pod.name());
    let adding = adds_to.is_some();
    let blocked = sheet.room_problem.is_some();

    // Faint until there is something to make; a click still says what is missing.
    let incomplete = slug.is_empty() || !sheet.repos.iter().any(|repo| !has(repo));

    card(palette, "sheet-new-pod", 640.0)
        .child(head(palette, None, "New Pod", 17.0, None, Some(head_project(palette, &sheet.project.name))))
        .child(body)
        .child(
            foot(palette)
                .children(adds_to.map(|name| {
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(pt(5.0))
                        .text_size(pt(11.5))
                        .text_color(palette.secondary())
                        .child(icon("info").size(pt(13.0)).text_color(palette.secondary()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(format!("Pod “{name}” already exists — the selected repositories will be added to it.")),
                        )
                }))
                .when(!adding, |this| this.child(div().flex_1()))
                .child(pill_button(palette, "sheet-cancel", None, "Cancel", false).on_click(act(cx, SheetAct::Dismiss)))
                .child(
                    pill_button(palette, "sheet-submit", Some("plus"), "Create Pod", true)
                        .when(blocked || incomplete, |this| this.opacity(0.4))
                        .when(!blocked, |this| this.on_click(act(cx, SheetAct::Submit))),
                ),
        )
        .into_any_element()
}

/// What Delete takes, in one line beside it.
fn delete_summary(worktrees: usize, branches: bool, sessions: usize, pods: usize) -> String {
    let counted = |count: usize, one: &str| format!("{count} {one}{}", if count == 1 { "" } else { "s" });
    let mut parts = vec![counted(worktrees, "worktree")];
    if branches {
        parts.push(if worktrees == 1 { "its branch".into() } else { "their branches".into() });
    }
    if sessions > 0 {
        parts.push(counted(sessions, "session"));
    }
    if pods > 0 {
        parts.push(counted(pods, "spun-off pod"));
    }
    format!("Deletes {}", parts.join(", "))
}

fn delete_pod(shell: &Shell, sheet: &DeletePod, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let several = !sheet.others.is_empty();
    let every: Vec<&Pod> = std::iter::once(&sheet.pod).chain(&sheet.others).collect();
    let members: usize = every.iter().map(|pod| pod.members.len()).sum();
    let lost = match (several, members) {
        (false, 1) => "Its worktree folder is removed. Uncommitted work in it is gone.".to_string(),
        (false, count) => format!("Its {count} worktree folders are removed. Uncommitted work in them is gone."),
        (true, count) => format!("Their {count} worktree folders are removed. Uncommitted work in them is gone."),
    };
    let mut body = div().id("delete-pod-body").flex().flex_col().gap(pt(18.0)).w_full().min_h_0().overflow_y_scroll().p(pt(20.0));

    let mut worktrees = div().flex().flex_col().gap(pt(7.0)).w_full().child(section("Worktrees"));
    for (pod, index, member) in
        every.iter().flat_map(|pod| pod.members.iter().enumerate().map(move |(index, member)| (*pod, index, member)))
    {
        // With several pods a repository's name alone does not say whose worktree it is.
        if several && index == 0 {
            worktrees =
                worktrees.child(div().pt(pt(3.0)).truncate().text_size(pt(12.0)).font_weight(FontWeight::SEMIBOLD).child(pod.name()));
        }
        let changed = shell.snapshot.statuses.get(&member.worktree.path).map_or(0, |status| status.changed_files);
        let title = member.repo_name.clone();
        let detail = if changed > 0 {
            format!("{changed} uncommitted change{} would be lost", if changed == 1 { "" } else { "s" })
        } else {
            member.worktree.folder_name()
        };
        worktrees = worktrees.child(
            div()
                .flex()
                .items_start()
                .gap(pt(8.0))
                .child(div().pt(pt(3.0)).child(icon("folder").size(pt(12.0)).text_color(palette.secondary())))
                .child(div().flex().flex_col().gap(pt(1.0)).child(div().font_weight(FontWeight::MEDIUM).child(title)).child(
                    div().text_size(pt(11.5)).text_color(if changed > 0 { palette.red() } else { palette.secondary() }).child(detail),
                )),
        );
    }
    body = body.child(worktrees);

    // What is running there, read fresh.
    let mut running = div().flex().flex_col().gap(pt(7.0)).w_full().child(section("Running here"));
    match &sheet.preview {
        None => running = running.child(div().text_size(pt(11.5)).text_color(palette.secondary()).child("Reading the process table…")),
        Some(preview) if preview.running.is_empty() => {
            running =
                running.child(div().text_size(pt(11.5)).text_color(palette.secondary()).child("Nothing is running in these folders."));
        }
        Some(preview) => {
            for thing in &preview.running {
                running = running.child(
                    div()
                        .flex()
                        .items_start()
                        .gap(pt(8.0))
                        .child(div().pt(pt(3.0)).child(icon("terminal").size(pt(12.0)).text_color(palette.secondary())))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .gap(pt(1.0))
                                .child(div().truncate().font_weight(FontWeight::MEDIUM).child(thing.title.clone()))
                                .child(div().truncate().text_size(pt(11.5)).text_color(palette.secondary()).child(thing.detail.clone())),
                        ),
                );
            }
            running = running.child(
                choice(
                    palette,
                    "delete-stop-running",
                    sheet.stop_running,
                    true,
                    "Stop everything running here",
                    "Closes the terminals and ends what runs in them; asks the rest to stop, and stops them itself after four seconds.",
                )
                .pt(pt(4.0))
                .on_click(act(cx, SheetAct::Toggle(DeleteChoice::StopRunning))),
            );
            if !sheet.stop_running {
                let summary = baboon_core::stopping::summary(&preview.running);
                let mut words = format!("{summary} will keep running in folders that no longer exist");
                words[..1].make_ascii_uppercase();
                if preview.held.is_empty() {
                    words.push('.');
                } else {
                    words.push_str(&format!("; a running agent has locked {}.", preview.held.join(", ")));
                }
                running = running.child(
                    div()
                        .flex()
                        .items_start()
                        .gap(pt(6.0))
                        .text_size(pt(11.5))
                        .text_color(palette.orange())
                        .child(div().pt(pt(2.0)).child(icon("warning").size(pt(13.0)).text_color(palette.orange())))
                        .child(div().flex_1().child(words)),
                );
            }
        }
    }
    body = body.child(running);

    // What goes with it.
    let branch = if several { every.iter().find_map(|pod| pod.branch()) } else { sheet.pod.branch() };
    let mut extras = div().flex().flex_col().gap(pt(12.0)).w_full().child(section("Take with it"));
    if let Some(branch) = &branch {
        extras = extras.child(
            choice(
                palette,
                "delete-branches",
                sheet.branches,
                true,
                if members == 1 { "The branch" } else { "The branches" },
                &if several {
                    "Each pod\u{2019}s branch, deleted in each repository once its worktree is gone.".to_string()
                } else {
                    format!("git branch -D {branch} in each repository, once its worktree is gone.")
                },
            )
            .on_click(act(cx, SheetAct::Toggle(DeleteChoice::Branches))),
        );
    }
    let sessions = match &sheet.preview {
        None => "Counting what the agents wrote in these folders…".to_string(),
        Some(preview) if preview.logs == 0 => "No agent has written a session in these folders.".to_string(),
        Some(preview) => {
            format!(
                "{} session{}, {} on disk. Never a CLI's memory, settings, credentials or command history.",
                preview.logs,
                if preview.logs == 1 { "" } else { "s" },
                bytes(preview.log_bytes)
            )
        }
    };
    extras = extras.child(
        choice(palette, "delete-sessions", sheet.sessions, true, "The agents' session transcripts", &sessions)
            .on_click(act(cx, SheetAct::Toggle(DeleteChoice::Sessions))),
    );
    let nested: &[(String, String)] = sheet.preview.as_ref().map_or(&[], |preview| &preview.nested);
    let nested_detail = match (&sheet.preview, nested.len()) {
        (None, _) => "Looking for worktrees its agents made…".to_string(),
        (_, 0) => "Its agents made no worktrees of their own.".to_string(),
        (_, 1) => "1 pod its agents made with git worktree add. Off by default: it is often work of its own by now.".to_string(),
        (_, count) => {
            format!("{count} pods its agents made with git worktree add. Off by default: they are often work of their own by now.")
        }
    };
    extras = extras.child(
        choice(
            palette,
            "delete-nested",
            sheet.nested,
            !nested.is_empty(),
            if several { "The pods these spun off" } else { "The pods this one spun off" },
            &nested_detail,
        )
        .when(!nested.is_empty(), |this| this.on_click(act(cx, SheetAct::Toggle(DeleteChoice::Nested)))),
    );
    if sheet.nested {
        for (_, name) in nested {
            extras = extras.child(div().pl(pt(24.0)).text_size(pt(11.5)).font_weight(FontWeight::MEDIUM).child(format!("↳ {name}")));
        }
    }
    body = body.child(extras);

    let sessions_going = sheet.preview.as_ref().filter(|_| sheet.sessions).map_or(0, |preview| preview.logs);
    let pods_going = if sheet.nested { nested.len() } else { 0 };
    let title = if several { format!("Delete {} pods?", every.len()) } else { format!("Delete pod “{}”?", sheet.name) };
    card(palette, "sheet-delete-pod", 560.0)
        .child(head(palette, Some(("trash", palette.red())), title, 15.0, Some(lost), None))
        .child(body)
        .child(
            foot(palette)
                .child(div().flex_1().min_w_0().truncate().text_size(pt(11.5)).text_color(palette.secondary()).child(delete_summary(
                    members,
                    sheet.branches && branch.is_some(),
                    sessions_going,
                    pods_going,
                )))
                .child(pill_button(palette, "sheet-cancel", None, "Cancel", false).on_click(act(cx, SheetAct::Dismiss)))
                .child(
                    pill_button(palette, "sheet-submit", None, "Delete", false)
                        .bg(palette.red())
                        .border_color(palette.red())
                        .text_color(gpui::white())
                        .on_click(act(cx, SheetAct::Submit)),
                ),
        )
        .into_any_element()
}

fn operation(shell: &Shell, progress: &Progress, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let id = progress.id;
    let tint = if !progress.is_finished {
        palette.accent
    } else if progress.cancel_requested || progress.has_failures() {
        palette.orange()
    } else {
        palette.green()
    };
    let mut steps =
        div().id("operation-steps").flex().flex_col().gap(pt(9.0)).w_full().min_h_0().overflow_y_scroll().px(pt(20.0)).py(pt(14.0));
    for (index, step) in progress.steps.iter().enumerate() {
        let look = match &step.status {
            StepStatus::Pending => StepLook::Waiting,
            StepStatus::Running => StepLook::Running,
            StepStatus::Done => StepLook::Done,
            StepStatus::Failed(_) => StepLook::Failed,
        };
        let mut words = div().flex().flex_col().flex_1().min_w_0().gap(pt(2.0)).child(
            div()
                .text_size(pt(13.0))
                .font_weight(FontWeight::BOLD)
                .text_color(if step.status == StepStatus::Pending { palette.secondary() } else { palette.text() })
                .child(step.title.clone()),
        );
        if let StepStatus::Failed(problem) = &step.status {
            words = words.child(div().text_size(pt(11.5)).text_color(palette.red()).child(problem.clone()));
        }
        // The last few lines the step said, as a command prints them.
        let said: Vec<&String> = step.log.iter().filter(|line| !line.trim().is_empty()).collect();
        let tail = said.len().saturating_sub(4);
        if !said.is_empty() {
            let mut printed = div()
                .flex()
                .flex_col()
                .w_full()
                .mt(pt(3.0))
                .p(pt(8.0))
                .rounded(pt(6.0))
                .bg(palette.primary(0.05))
                .font_family(crate::terminal::FONT)
                .text_size(pt(10.0))
                .text_color(palette.secondary());
            for line in &said[tail..] {
                printed = printed.child(div().truncate().child(line.to_string()));
            }
            words = words.child(printed);
        }
        steps = steps.child(
            div()
                .flex()
                .items_start()
                .gap(pt(9.0))
                .w_full()
                .child(div().pt(pt(2.0)).child(step_mark(shell, ("operation-step", index), look)))
                .child(words),
        );
    }
    let closes = shell.snapshot.prefs.auto_close_log;
    let mut buttons = foot(palette)
        // Said here too, where it is wanted; a pod being made waits to be opened either way.
        .when(!progress.is_finished && progress.pod.is_none(), |this| {
            let set = SettingsAct::Set { path: vec!["autoCloseOperationLog".into()], value: (!closes).into() };
            this.child(
                div()
                    .id("operation-closes")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(pt(7.0))
                    .cursor_pointer()
                    .text_size(pt(12.0))
                    .text_color(palette.secondary())
                    .child(tick(palette, closes))
                    .child("Close by itself when done")
                    .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Settings(set.clone()), window, cx))),
            )
        })
        .child(div().flex_1());
    if progress.is_finished {
        let made = progress.pod.is_some();
        buttons = buttons.child(pill_button(palette, "operation-done", None, "Done", !made).on_click(act(cx, SheetAct::Clear(id))));
        if made {
            // The other way in: each worktree the pod got, in Cursor.
            let paths = progress.pod.as_ref().and_then(|(project, slug)| shell.pod(*project, slug)).map(Pod::member_paths);
            if let Some(paths) = paths.filter(|paths| !paths.is_empty()) {
                let act = Act::Chain(vec![Act::Sheet(SheetAct::Clear(id)), Act::OpenInCursor(paths)]);
                buttons = buttons.child(
                    pill_button(palette, "operation-cursor", Some("code"), "Open in Cursor", false)
                        .on_click(cx.listener(move |this, _, window, cx| this.run(act.clone(), window, cx))),
                );
            }
            buttons =
                buttons.child(pill_button(palette, "operation-open", Some("box"), "Open Pod", true).on_click(act(cx, SheetAct::OpenMade)));
        } else if let Some(offer) = &progress.finish_action {
            buttons = buttons.child(
                pill_button(palette, "operation-finish", None, offer.title.clone(), true)
                    .tip(palette, offer.help.clone())
                    .on_click(act(cx, SheetAct::Finish)),
            );
        }
    } else {
        buttons = buttons
            .child(
                pill_button(palette, "operation-abort", None, if progress.cancel_requested { "Aborting…" } else { "Abort" }, false)
                    .text_color(palette.red())
                    .on_click(act(cx, SheetAct::Abort(id))),
            )
            .child(pill_button(palette, "operation-hide", None, "Hide", true).on_click(act(cx, SheetAct::HideOperation)));
    }
    let bar = div()
        .w_full()
        .h(pt(4.0))
        .rounded_full()
        .bg(palette.primary(0.1))
        .child(div().h_full().rounded_full().bg(tint).w(gpui::relative(progress.fraction() as f32)));
    card(palette, "sheet-operation", 500.0)
        .child(head(palette, None, progress.headline(), 15.0, Some(progress.subject.clone()), None).border_b_0().pb(pt(10.0)))
        .child(div().flex_none().w_full().px(pt(20.0)).pb(pt(14.0)).border_b_1().border_color(palette.primary(0.09)).child(bar))
        .child(steps)
        .child(buttons)
        .into_any_element()
}

fn question_view(shell: &Shell, question: &Question, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let mut text = div().flex().flex_col().gap(pt(10.0)).w_full().p(pt(20.0));
    // A message can carry a command on lines of its own: each line is kept.
    for (index, line) in question.title.lines().enumerate() {
        text = text.child(if index == 0 {
            div().text_size(pt(15.0)).font_weight(FontWeight::SEMIBOLD).child(line.to_string())
        } else {
            div().text_size(pt(12.0)).font_family(crate::terminal::FONT).text_color(palette.secondary()).child(line.to_string())
        });
    }
    if !question.detail.is_empty() {
        text = text.child(div().text_size(pt(12.5)).text_color(palette.secondary()).child(question.detail.clone()));
    }
    let mut buttons = foot(palette).child(div().flex_1());
    if question.act.is_some() {
        buttons = buttons.child(
            pill_button(palette, "sheet-cancel", None, "Cancel", false)
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::Sheet(SheetAct::Dismiss), window, cx))),
        );
    }
    let confirm = pill_button(palette, "sheet-submit", None, question.confirm.clone(), true)
        .when(question.destructive, |this| this.bg(palette.red().opacity(0.85)))
        .on_click(cx.listener(|this, _, window, cx| this.run(Act::Sheet(SheetAct::Submit), window, cx)));
    card(palette, "sheet-question", 460.0).child(text).child(buttons.child(confirm)).into_any_element()
}

/// The sheet on show, over the dimmed window.
pub fn overlay(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let content = match shell.sheet.as_ref()? {
        Sheet::NewPod(sheet) => new_pod(shell, sheet, cx),
        Sheet::DeletePod(sheet) => delete_pod(shell, sheet, cx),
        Sheet::Operation => operation(shell, &shell.operations.shown()?, cx),
        Sheet::Terminal(chooser) => crate::terminal_chooser::view(shell, chooser, cx),
        Sheet::Question(question) => question_view(shell, question, cx),
    };
    Some(
        div()
            .id("sheet-backdrop")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_foot_of_a_delete_counts_what_goes() {
        assert_eq!(delete_summary(1, false, 0, 0), "Deletes 1 worktree");
        assert_eq!(delete_summary(1, true, 1, 0), "Deletes 1 worktree, its branch, 1 session");
        assert_eq!(delete_summary(3, true, 12, 2), "Deletes 3 worktrees, their branches, 12 sessions, 2 spun-off pods");
    }

    #[test]
    fn sizes_are_said_in_the_unit_that_fits() {
        assert_eq!(bytes(512), "512 bytes");
        assert_eq!(bytes(1_500), "1.5 KB");
        assert_eq!(bytes(250_000_000), "250 MB");
        assert_eq!(bytes(1_230_000_000), "1.2 GB");
    }
}

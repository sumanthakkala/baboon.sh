//! Starting a review, and keeping one going until approved.
//!
//! **The review.** `start_review` finds the pull request's worktree — the one its branch is
//! checked out in (somebody's own work, used as it is), else the review pod made for it
//! earlier, else a new review pod — brings a review pod to the pull request's current head, and
//! starts the chosen agent there with the chosen skill as its first message: the ordinary
//! interactive CLI in a hosted terminal, handed in by whoever owns the terminals (`Host`).
//! Nothing is driven through an API. Then, as asked, the reviewers on GitHub and a notice on the
//! pull request — steps whose failure does not undo the review.
//!
//! **A loop.** After every read of the review queue each active loop is looked at against its
//! pull request as that read found it: merged or closed, done; approved by you, done; the last
//! run's agent still at work, nothing; the head moved or your review asked for again, a new run
//! in the background — unless the Mac is short of room, when it waits and says why. A run the
//! agent is still at work on is never doubled. When a loop ends its review pod is deleted, when
//! that was chosen, as one attempt.

use crate::board::{review_target, Entry, Notice, Scope};
use crate::engine::{Engine, Step, StepStatus};
use crate::github::{GitHub, PullRequestState};
use crate::headroom::Headroom;
use crate::models::{Pod, PodRecord};
use crate::process::Provider;
use crate::review_checkout::{self as checkout, Outcome, Plan};
use crate::review_settings::{is_re_review, notice_applies, notice_body, AddOn, InFlight, Loop, LoopStatus, Run};
use crate::reviews::{RepoPullRequest, ReviewerAction};
use crate::skills::{claude_skill_problem, Places, Skill};
use crate::{git, shell};
use serde_json::json;
use std::collections::HashMap;
use std::path::Path;
use uuid::Uuid;

/// What the engine needs of whoever owns the hosted terminals and the window.
pub trait Host {
    /// Starts the agent's real CLI in a hosted terminal at `path` with `prompt` as its first
    /// message; the terminal's id, or `None` when none could be started.
    fn start_agent(&mut self, agent: Provider, path: &str, prompt: &str, title: &str, show: bool) -> Option<String>;
    fn terminal_exists(&self, id: &str) -> bool;
    fn close_terminal(&mut self, id: &str);
    /// Whether the last run's agent is still at work — or might be: a terminal running a
    /// session not tied to it yet counts as at work, so a loop never starts a second agent
    /// over the first.
    fn loop_is_busy(&self, review_loop: &Loop, now: f64) -> bool;
    /// Whether this pod's tab is the one on screen.
    fn pod_on_screen(&self, _project: Uuid, _slug: &str) -> bool {
        false
    }
    /// Whether the operation under way was aborted.
    fn cancelled(&self) -> bool {
        false
    }
    /// Waits between two runs started in one pass.
    fn pause(&mut self, seconds: u64) {
        std::thread::sleep(std::time::Duration::from_secs(seconds));
    }
}

/// What starting a review gave: the terminal its agent runs in, or why it did not start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartOutcome {
    pub terminal: Option<String>,
    pub failure: Option<String>,
    /// What the operation is called and each of its steps, for a sheet or an API answer.
    pub title: String,
    pub subject: String,
    pub steps: Vec<Step>,
    /// Where the review is: the project, the pod's slug and the folder, for a window to open.
    pub place: Option<(Uuid, String, String)>,
    /// A notification to take back: the request this review answers.
    pub withdrawn: Option<String>,
    /// The reviewers changed on GitHub: the queue is worth reading again at once.
    pub reread_queue: bool,
}

/// What a loop should do next, against its pull request as the queue last read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoopStep {
    Finish(LoopStatus, String),
    Wait,
    MarkRunning,
    Run(String),
}

pub fn next_step(review_loop: &Loop, item: &RepoPullRequest, busy: bool) -> LoopStep {
    let running = review_loop.status == LoopStatus::Running;
    if item.pr.state != PullRequestState::Open {
        return LoopStep::Finish(LoopStatus::Closed, if item.pr.state == PullRequestState::Merged { "Merged" } else { "Closed" }.into());
    }
    if item.people.viewer_review_state.as_deref() == Some("APPROVED") {
        return LoopStep::Finish(LoopStatus::Approved, "You approved it".into());
    }
    if busy {
        return if running { LoopStep::Wait } else { LoopStep::MarkRunning };
    }
    let head = &item.people.head_sha;
    if !head.is_empty() && review_loop.last_head_sha.as_deref() != Some(head.as_str()) {
        return LoopStep::Run("new commits".into());
    }
    let asked_again = item.people.requested_of_viewer
        && item.people.viewer_reviewed_at.is_some()
        && review_loop.last_request_key.as_deref() != Some(item.people.request_key(&review_loop.id).as_str());
    if asked_again {
        return LoopStep::Run("your review was asked for again".into());
    }
    if running {
        LoopStep::Finish(LoopStatus::Watching, String::new())
    } else {
        LoopStep::Wait
    }
}

fn nonempty(text: &str) -> Option<String> {
    Some(text.to_string()).filter(|t| !t.is_empty())
}

impl Engine {
    // MARK: Starting a review

    /// The whole of it, as the Review sheet sets it (see `Run`): the pull request's code on disk
    /// and current, in its pod; then, when asked for, an agent there — with a skill, or a plain
    /// session — and the reviewers on GitHub.
    ///
    /// `background` is a review loop's run: the terminal started without being shown.
    #[allow(clippy::too_many_arguments)]
    pub fn start_review(
        &mut self,
        entry: &Entry,
        run: &Run,
        background: bool,
        github: &Result<GitHub, String>,
        host: &mut dyn Host,
        places: &Places,
        now: f64,
    ) -> StartOutcome {
        let refuse = |message: String| StartOutcome { failure: Some(message), ..StartOutcome::default() };
        if let Some(reason) = self.review_unavailable_reason(entry) {
            return refuse(reason);
        }
        let Some((project, repo)) = entry.project.as_ref().and_then(|p| Some((p.clone(), p.repo(&entry.repo_name)?.clone()))) else {
            let name = entry.project.as_ref().map(|p| p.name.as_str()).unwrap_or("the project");
            return refuse(format!("{} is not one of {name}'s repositories.", entry.repo_name));
        };
        self.reviews.starting.insert(entry.id());
        let outcome = self.start_review_in(entry, run, background, github, host, places, now, &project, &repo.name, &repo.setup_command);
        self.reviews.starting.remove(&entry.id());
        outcome
    }

    #[allow(clippy::too_many_arguments)]
    fn start_review_in(
        &mut self,
        entry: &Entry,
        run: &Run,
        background: bool,
        github: &Result<GitHub, String>,
        host: &mut dyn Host,
        places: &Places,
        now: f64,
        project: &crate::models::Project,
        repo_name: &str,
        setup_command: &str,
    ) -> StartOutcome {
        let skill = run.skill.as_ref();
        self.update_review_settings(|s| {
            s.last_agent = Some(run.agent.map(|a| a.raw()).unwrap_or("none").to_string());
            if let Some(skill) = skill {
                s.last_skill_id = Some(skill.id.clone());
            } else if run.agent.is_some() {
                s.last_skill_id = None;
            }
        });

        let repo_path = project.repo_path(repo_name);
        // A plugin's skill the repository's own copy of the plugin lacks would open a session
        // that only says "Unknown command"; say why, and how to fix it, instead.
        if let Some(problem) =
            skill.filter(|s| s.provider == Provider::ClaudeCode).and_then(|s| claude_skill_problem(&s.invocation, &repo_path, places))
        {
            return StartOutcome { failure: Some(problem), ..StartOutcome::default() };
        }
        let number = entry.pr.number;
        let plan = Plan {
            number,
            head_ref: entry.pr.head_ref_name.clone(),
            is_cross_repository: entry.people.as_ref().is_some_and(|p| p.is_cross_repository),
        };
        // Where the review happens: the worktree already on this branch (somebody's own work,
        // used as it is), else this pull request's review pod, else a new one.
        let existing = entry.worktree.as_ref();
        let own_worktree = existing.is_some() && !entry.is_review_pod();
        let slug = entry.pod.as_ref().map(|p| p.slug.clone()).unwrap_or_else(|| checkout::pod_slug(repo_name, number));
        let path = existing.map(|w| w.path.clone()).unwrap_or_else(|| project.worktree_path(repo_name, &slug));

        let viewer = self.reviews.queue.as_ref().map(|q| q.viewer.clone()).unwrap_or_default();
        let author = entry.people.as_ref().map(|p| p.author.as_str());
        let announce = run.announce && entry.slug.is_some() && notice_applies(run.agent, author, &viewer);
        let changes_reviewers = matches!(run.reviewer, ReviewerAction::Add | ReviewerAction::Replace);
        let mut steps = vec![
            Step::new(format!("Pull request #{number}")),
            Step::new(if own_worktree { "Your worktree" } else { "Review worktree" }),
            Step::new(run.agent.map(|a| a.title()).unwrap_or("Workbench")),
        ];
        if changes_reviewers {
            steps.push(Step::new("Reviewers on GitHub"));
        }
        if announce {
            steps.push(Step::new("Review notice on GitHub"));
        }
        let mut outcome = StartOutcome {
            title: if run.agent.is_none() { "Preparing pod" } else { "Starting review" }.into(),
            subject: format!("{}#{number} · {}", entry.slug.as_deref().unwrap_or(&entry.repo_name), run.summary()),
            place: Some((project.id, slug.clone(), path.clone())),
            ..StartOutcome::default()
        };
        // Abort, from the Activity list or the sheet: the steps from `step` on are not done.
        let aborted = |mut steps: Vec<Step>, from: usize, mut outcome: StartOutcome| {
            for step in &mut steps[from..] {
                step.status = StepStatus::Failed("Aborted".into());
            }
            outcome.steps = steps;
            outcome.failure = Some("Aborted".into());
            outcome
        };
        let failed = |mut steps: Vec<Step>, at: usize, message: String, mut outcome: StartOutcome| {
            steps[at].fail(message.clone());
            outcome.steps = steps;
            outcome.failure = Some(message);
            outcome
        };

        // 1. The pull request's head, fetched.
        let mut previous_head = None;
        if own_worktree {
            steps[0].log.push(format!("{} is checked out in {path}; it is reviewed as it is there.", entry.branch()));
        } else {
            steps[0].status = StepStatus::Running;
            steps[0].log.push(format!("git fetch origin {}", plan.source_ref()));
            match checkout::fetch(&plan, &repo_path) {
                Ok(before) => previous_head = before,
                Err(error) if host.cancelled() => {
                    let _ = error;
                    return aborted(steps, 0, outcome);
                }
                Err(error) => return failed(steps, 0, error.0, outcome),
            }
        }
        steps[0].status = StepStatus::Done;

        // 2. The worktree, made or brought up to date.
        if host.cancelled() {
            return aborted(steps, 1, outcome);
        }
        steps[1].status = StepStatus::Running;
        if own_worktree {
            if checkout::is_dirty(&path) {
                steps[1].log.push("It has uncommitted changes; the review sees them too.".into());
            }
        } else if Path::new(&path).exists() {
            match checkout::update(&plan, &path, previous_head.as_deref()) {
                Ok(moved) => steps[1].log.push(
                    match moved {
                        Outcome::UpToDate | Outcome::Created => "Already at the pull request's head",
                        Outcome::FastForwarded => "Fast-forwarded to the pull request's new commits",
                        Outcome::Reset => "The branch was rewritten on GitHub; moved to its new head",
                    }
                    .into(),
                ),
                Err(error) => return failed(steps, 1, error.0, outcome),
            }
        } else {
            if let Some(problem) = self.worktree_room_problem() {
                return failed(steps, 1, format!("Not making the review pod: {problem}."), outcome);
            }
            steps[1].log.push(format!("git worktree add {path} {}", plan.local_branch()));
            if let Err(error) = checkout::create(&plan, &repo_path, &path) {
                return failed(steps, 1, error.0, outcome);
            }
            if project.copy_env_files {
                let copied = git::copy_env_files(&repo_path, &path);
                if !copied.is_empty() {
                    steps[1].log.push(format!("Copied {}", copied.join(", ")));
                }
            }
            let setup = setup_command.trim();
            if !setup.is_empty() {
                steps[1].log.push(format!("$ {setup}"));
                match shell::login(setup, &path, 900) {
                    Ok(result) => {
                        let output = result.output();
                        let lines: Vec<&str> = output.split('\n').filter(|l| !l.is_empty()).collect();
                        steps[1].log.extend(lines[lines.len().saturating_sub(15)..].iter().map(|l| l.to_string()));
                        if !result.ok() {
                            steps[1].log.push(format!("The setup command exited with {}; starting the review anyway.", result.exit_code));
                        }
                    }
                    Err(error) => return failed(steps, 1, error.to_string(), outcome),
                }
            }
        }
        steps[1].status = StepStatus::Done;
        if !own_worktree {
            self.record_review_pod(project.id, &slug, &plan.local_branch(), entry, run.pod_name.as_deref());
        }

        // 3. The agent, at work — the last moment Abort stops anything: once the agent runs,
        // the review is under way and is stopped in its terminal.
        if host.cancelled() {
            return aborted(steps, 2, outcome);
        }
        steps[2].status = StepStatus::Running;
        self.refresh_project(project.id);
        let mut started = None;
        if let Some(agent) = run.agent {
            // The sheet's message is final (its add-ons chosen there); without the sheet, the
            // skill's message and the add-ons that are on by default.
            let text = run.prompt.clone().unwrap_or_else(|| {
                skill
                    .map(|s| AddOn::appending(&self.review_settings().default_add_ons(), &Engine::review_prompt(s, entry, &path)))
                    .unwrap_or_default()
            });
            let title = format!("{} · #{number}", skill.map(|s| s.name.as_str()).unwrap_or(agent.title()));
            started = host.start_agent(agent, &path, &text, &title, !background);
            steps[2].log.push(if text.is_empty() { format!("A {} session, waiting for you", agent.title()) } else { text });
            if self.acknowledge_review_request(entry) {
                outcome.withdrawn = Some(entry.id());
            }
        } else {
            steps[2].log.push("The pod is open; nothing was started in it".into());
        }
        steps[2].status = StepStatus::Done;

        // 4. The user on the reviewers, as asked.
        if changes_reviewers {
            steps[3].status = StepStatus::Running;
            let wanted = entry.people.as_ref().and_then(|people| run.reviewer.plan(people, &viewer)).zip(entry.slug.as_deref());
            if let Some((wanted, repo)) = wanted {
                if !wanted.add.is_empty() {
                    steps[3].log.push(format!("Asking {viewer} for a review"));
                }
                let removed: Vec<String> =
                    wanted.remove_users.iter().cloned().chain(wanted.remove_teams.iter().map(|t| format!("team {t}"))).collect();
                if !removed.is_empty() {
                    steps[3].log.push(format!("Taking the request back from {}", removed.join(", ")));
                }
                self.reviews.self_requested.insert(entry.id(), now);
                let answer = match github {
                    Ok(client) => client.set_reviewers(repo, number, &wanted).map_err(|e| e.message),
                    Err(why) => Err(why.clone()),
                };
                match answer {
                    Ok(()) => {
                        steps[3].status = StepStatus::Done;
                        outcome.reread_queue = true;
                    }
                    Err(message) => steps[3].fail(message),
                }
            } else {
                let opened = author.is_some_and(|a| a.to_lowercase() == viewer.to_lowercase());
                steps[3].log.push(if viewer.is_empty() {
                    "GitHub has not said who you are yet; nothing was changed.".into()
                } else {
                    format!("Nothing to change: {}.", if opened { "you opened it" } else { "you are already the reviewer" })
                });
                steps[3].status = StepStatus::Done;
            }
        }

        // 5. A comment on the pull request saying a review is under way. Only once the agent
        // has started, and its failure costs the review nothing.
        if let Some(repo) = entry.slug.as_deref().filter(|_| announce) {
            let at = if changes_reviewers { 4 } else { 3 };
            steps[at].status = StepStatus::Running;
            let re_review = is_re_review(entry.people.as_ref().map(|p| p.review_status()));
            let body = notice_body(&viewer, entry.people.as_ref().map(|p| p.head_sha.as_str()).unwrap_or(""), re_review);
            let answer = match github {
                Ok(client) => client.comment(repo, number, &body).map_err(|e| e.message),
                Err(why) => Err(why.clone()),
            };
            match answer {
                Ok(()) => {
                    steps[at].log.push(if re_review { "Posted: re-review in progress" } else { "Posted: review in progress" }.into());
                    steps[at].status = StepStatus::Done;
                }
                Err(message) => {
                    steps[at].log.push(format!("The comment could not be posted: {message}"));
                    steps[at].status = StepStatus::Failed(message);
                }
            }
        }
        if let Some(terminal) = &started {
            self.reviews.in_flight.insert(entry.id(), InFlight { started_at: now, terminal: terminal.clone() });
            if let Some(agent) = run.agent.filter(|_| run.keep_going) {
                self.begin_review_loop(
                    entry,
                    agent,
                    skill,
                    run.prompt.as_deref(),
                    run.announce,
                    Some(terminal),
                    run.delete_pod_when_done && !own_worktree,
                    now,
                );
            }
        }
        outcome.title = if run.agent.is_none() { "Pod ready" } else { "Review started" }.into();
        outcome.steps = steps;
        outcome.terminal = started;
        outcome
    }

    /// The pod's record: named for the pull request, and tied to it by repository and number.
    fn record_review_pod(&mut self, project: Uuid, slug: &str, branch: &str, entry: &Entry, chosen: Option<&str>) {
        let repo = entry.slug.clone().unwrap_or_else(|| entry.repo_name.clone());
        let target = json!({ "repo": repo, "number": entry.pr.number });
        let chosen = chosen.map(|n| n.trim_matches(|c| c == ' ' || c == '\t')).filter(|n| !n.is_empty());
        let name = chosen.map(str::to_string).unwrap_or_else(|| Engine::review_pod_name(entry));
        if let Some(record) = self.state.pods.iter_mut().find(|r| r.project_id == project && r.slug == slug) {
            if record.extra.get("review").is_some_and(|other| *other != target) {
                return;
            }
            record.extra.insert("review".into(), target);
            record.branch = Some(branch.to_string());
            if chosen.is_some() || record.name == record.slug {
                record.name = name;
            }
        } else {
            let mut record = PodRecord::new(project, slug, &name, branch, Vec::new());
            record.extra.insert("review".into(), target);
            self.state.pods.push(record);
        }
        self.save_quietly();
    }

    // MARK: Loops

    /// The loop on this pull request, if there is one (active or finished).
    pub fn review_loop(&self, entry: &Entry) -> Option<Loop> {
        let id = entry.id();
        self.review_settings().loops.into_iter().find(|l| l.id == id)
    }

    pub fn active_review_loops(&self) -> Vec<Loop> {
        self.review_settings().loops.into_iter().filter(Loop::is_active).collect()
    }

    /// A review started with the box ticked: from now on it is a loop, its first run the one
    /// just started.
    #[allow(clippy::too_many_arguments)]
    pub fn begin_review_loop(
        &mut self,
        entry: &Entry,
        agent: Provider,
        skill: Option<&Skill>,
        prompt: Option<&str>,
        announce: bool,
        terminal: Option<&String>,
        delete_pod_when_done: bool,
        now: f64,
    ) {
        let id = entry.id();
        let mut one = Loop::new(entry.slug.as_deref().unwrap_or(&entry.repo_name), entry.pr.number, agent);
        one.id = id.clone();
        one.skill_id = skill.map(|s| s.id.clone());
        one.prompt = prompt.map(str::to_string);
        one.announce = announce;
        one.status = LoopStatus::Running;
        one.last_run_at = Some(now as i64);
        one.last_head_sha = entry.people.as_ref().and_then(|p| nonempty(&p.head_sha));
        one.last_request_key = entry.people.as_ref().map(|p| p.request_key(&id));
        one.last_terminal = terminal.cloned();
        one.delete_pod_when_done = Some(delete_pod_when_done);
        self.update_review_settings(|s| {
            s.loops.retain(|l| l.id != id);
            s.loops.push(one);
            // Finished loops are kept a while, for the row to say how they ended; not forever.
            let over = s.loops.len().saturating_sub(60);
            s.loops.drain(..over);
        });
    }

    /// Keeps reviewing a pull request already reviewed, from its row's menu: the next push or
    /// re-request starts a run with the skill last used (or the first chosen).
    pub fn keep_reviewing(&mut self, entry: &Entry) -> Result<(), String> {
        let review = self.review_settings();
        let Some(skill) = review.ordered_skills().into_iter().next() else {
            return Err("Choose a review skill first (Git Ops → Pull Requests → Review Skills): a loop runs one each time.".into());
        };
        let id = entry.id();
        let mut one = Loop::new(entry.slug.as_deref().unwrap_or(&entry.repo_name), entry.pr.number, skill.provider);
        one.id = id.clone();
        one.skill_id = Some(skill.id);
        one.runs = 0;
        one.delete_pod_when_done = Some(entry.is_review_pod() && review.delete_pod_when_done);
        one.last_head_sha = entry.people.as_ref().and_then(|p| nonempty(&p.head_sha));
        one.last_request_key = entry.people.as_ref().map(|p| p.request_key(&id));
        self.update_review_settings(|s| {
            s.loops.retain(|l| l.id != id);
            s.loops.push(one);
        });
        Ok(())
    }

    pub fn stop_review_loop(&mut self, id: &str) {
        self.update_loop(id, |l| {
            if l.is_active() {
                l.status = LoopStatus::Stopped;
                l.note = Some("Stopped by you".into());
            }
        });
    }

    /// Takes a finished loop's record away.
    pub fn forget_review_loop(&mut self, id: &str) {
        self.update_review_settings(|s| s.loops.retain(|l| l.id != id || l.is_active()));
    }

    fn update_loop(&mut self, id: &str, change: impl FnOnce(&mut Loop)) {
        self.update_review_settings(|s| {
            if let Some(one) = s.loops.iter_mut().find(|l| l.id == id) {
                change(one);
            }
        });
    }

    /// The review pod a loop's runs were in: the pod made to review that very pull request.
    pub fn review_pod_of(&self, review_loop: &Loop) -> Option<Pod> {
        self.state
            .projects
            .iter()
            .filter_map(|p| self.scans.get(&p.id))
            .flat_map(|scan| &scan.pods)
            .find(|pod| {
                review_target(pod)
                    .is_some_and(|(repo, number)| number == review_loop.number && repo.to_lowercase() == review_loop.repo.to_lowercase())
            })
            .cloned()
    }

    /// One pass over the active loops, against the queue as last read. What comes back is what
    /// to tell the user, when notifications are on.
    pub fn advance_review_loops(&mut self, github: &Result<GitHub, String>, host: &mut dyn Host, places: &Places, now: f64) -> Vec<Notice> {
        let Some(queue) = self.reviews.queue.clone() else { return Vec::new() };
        let notify = self.review_settings().notify;
        let mut by_id: HashMap<String, &RepoPullRequest> = HashMap::new();
        for item in &queue.pull_requests {
            by_id.entry(item.id().to_lowercase()).or_insert(item);
        }
        let mut notices = Vec::new();
        let mut started_one = false;
        for review_loop in self.active_review_loops() {
            let Some(item) = by_id.get(&review_loop.id).copied() else { continue };
            match next_step(&review_loop, item, host.loop_is_busy(&review_loop, now)) {
                LoopStep::Wait => {}
                LoopStep::MarkRunning => self.update_loop(&review_loop.id, |l| l.status = LoopStatus::Running),
                LoopStep::Finish(status, note) => {
                    self.update_loop(&review_loop.id, |l| {
                        l.status = status;
                        l.note = nonempty(&note).or(l.note.take());
                        l.waiting = None;
                    });
                    if notify && matches!(status, LoopStatus::Approved | LoopStatus::Closed) {
                        notices.push(Notice {
                            title: if status == LoopStatus::Approved { "Review loop done: approved" } else { "Review loop done" }.into(),
                            body: format!("{}#{}: {}", item.repo, item.pr.number, item.pr.title),
                            id: review_loop.id.clone(),
                        });
                    }
                }
                LoopStep::Run(reason) => {
                    if started_one {
                        host.pause(Loop::START_SPACING);
                    }
                    let headroom = self.room.unwrap_or_else(Headroom::current);
                    if let Some(hold) = headroom.run_shortage(&self.headroom_limits(), self.review_pod_of(&review_loop).is_none()) {
                        self.update_loop(&review_loop.id, |l| l.waiting = Some(hold));
                        continue;
                    }
                    let (started, notice) = self.run_review_loop(&review_loop, item, &reason, github, host, places, now);
                    started_one |= started;
                    notices.extend(notice.filter(|_| notify));
                }
            }
        }
        notices.extend(self.delete_finished_review_pods(host, now).into_iter().filter(|_| notify));
        notices
    }

    /// Starts the loop's next run; whether one started, and what to say about it.
    #[allow(clippy::too_many_arguments)]
    fn run_review_loop(
        &mut self,
        review_loop: &Loop,
        item: &RepoPullRequest,
        reason: &str,
        github: &Result<GitHub, String>,
        host: &mut dyn Host,
        places: &Places,
        now: f64,
    ) -> (bool, Option<Notice>) {
        let stop = |engine: &mut Engine, note: String| {
            engine.update_loop(&review_loop.id, |l| {
                l.status = LoopStatus::Stopped;
                l.note = Some(note);
                l.waiting = None;
            });
            (false, None)
        };
        if review_loop.runs >= Loop::MAX_RUNS {
            return stop(self, format!("Stopped after {} runs", Loop::MAX_RUNS));
        }
        let Some(entry) = self.pull_request_board(Scope::All).into_iter().find(|e| e.id() == review_loop.id) else { return (false, None) };
        let skill = review_loop.skill_id.as_ref().and_then(|id| self.review_settings().skills.into_iter().find(|s| s.id == *id));
        if review_loop.skill_id.is_some() && skill.is_none() && review_loop.prompt.is_none() {
            return stop(self, "Its skill is no longer chosen in Review Skills".into());
        }
        // The last run's terminal, its agent done with its turn: closed, so a long loop does not
        // pile up terminals. Its conversation stays in Past Sessions.
        if let Some(old) = review_loop.last_terminal.as_ref().filter(|old| host.terminal_exists(old)) {
            host.close_terminal(old);
        }
        let run = Run {
            agent: Some(review_loop.agent),
            skill,
            prompt: review_loop.prompt.clone(),
            reviewer: ReviewerAction::Leave,
            pod_name: None,
            announce: review_loop.announce,
            keep_going: false,
            delete_pod_when_done: true,
        };
        let outcome = self.start_review(&entry, &run, true, github, host, places, now);
        let started = outcome.terminal.is_some();
        self.update_loop(&review_loop.id, |l| {
            l.last_run_at = Some(now as i64);
            l.last_head_sha = nonempty(&item.people.head_sha).or(l.last_head_sha.take());
            l.last_request_key = Some(item.people.request_key(&review_loop.id));
            l.waiting = None;
            match &outcome.terminal {
                Some(terminal) => {
                    l.runs += 1;
                    l.status = LoopStatus::Running;
                    l.last_terminal = Some(terminal.clone());
                    l.note = Some(format!("Run {}: {reason}", l.runs));
                }
                None => {
                    l.status = LoopStatus::Stopped;
                    l.note = Some(format!("Could not start run {}: {}", l.runs + 1, outcome.failure.as_deref().unwrap_or("unknown")));
                }
            }
        });
        let notice = Notice {
            title: if started { "Re-review started" } else { "Re-review could not start" }.into(),
            body: format!("{}#{} ({reason}): {}", item.repo, item.pr.number, item.pr.title),
            id: review_loop.id.clone(),
        };
        (started, Some(notice))
    }

    /// The pods of loops that have ended, deleted: worktrees removed with everything running
    /// in them stopped, branch and transcripts kept, as one attempt. It waits, for the next
    /// read, while the last run's agent is still at work (it may be posting the review), while
    /// another agent is live in the pod's folders, or while the pod is the tab on screen.
    pub fn delete_finished_review_pods(&mut self, host: &mut dyn Host, now: f64) -> Vec<Notice> {
        let review = self.review_settings();
        let mut notices = Vec::new();
        for review_loop in review.loops.iter().filter(|l| l.deletes_pod(review.delete_pod_when_done)) {
            let Some(pod) = self.review_pod_of(review_loop) else {
                // Nothing to delete — but only once every project has been read: a project not
                // scanned yet would hide the pod, and the one attempt would be spent on nothing.
                if self.state.projects.iter().all(|p| self.scans.contains_key(&p.id)) {
                    self.update_loop(&review_loop.id, |l| l.pod_deleted = Some(true));
                }
                continue;
            };
            if host.loop_is_busy(review_loop, now)
                || pod.members.iter().any(|m| self.lock(&m.worktree.path).is_held())
                || host.pod_on_screen(pod.project_id, &pod.slug)
            {
                continue;
            }
            self.update_loop(&review_loop.id, |l| l.pod_deleted = Some(true));
            let errors = match self.delete_pod_in(&pod, false, true) {
                Ok(done) => done.errors,
                Err(error) => vec![error],
            };
            let what =
                if errors.is_empty() { "review pod deleted".to_string() } else { format!("review pod not deleted: {}", errors.join("; ")) };
            self.update_loop(&review_loop.id, |l| {
                l.note =
                    Some(l.note.iter().filter(|n| !n.is_empty()).cloned().chain(std::iter::once(what)).collect::<Vec<_>>().join(" · "));
            });
            notices.push(Notice {
                title: if errors.is_empty() { "Review pod deleted" } else { "Review pod could not be deleted" }.into(),
                body: format!("{}#{}: {}", review_loop.repo, review_loop.number, errors.first().cloned().unwrap_or_else(|| pod.name())),
                id: review_loop.id.clone(),
            });
        }
        notices
    }

    /// What a row says about its loop, if it has one.
    pub fn review_loop_tag(&self, entry: &Entry) -> Option<String> {
        let one = self.review_loop(entry)?;
        match one.status {
            LoopStatus::Running => Some(format!("↻ Reviewing · run {}", one.runs)),
            LoopStatus::Watching => {
                Some(one.waiting.map(|w| format!("↻ Waiting to run: {w}")).unwrap_or_else(|| "↻ Watching for new commits".into()))
            }
            LoopStatus::Approved | LoopStatus::Closed => None,
            LoopStatus::Stopped => Some(format!("↻ Stopped{}", one.note.map(|n| format!(": {n}")).unwrap_or_default())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::tests::{item, pr};
    use crate::headroom::Pressure;
    use crate::http::standin::StandIn;
    use crate::reviews::ReviewQueue;
    use crate::shell::git_checked;
    use serde_json::Value;

    const PROJECT: &str = "11111111-1111-1111-1111-111111111111";

    /// The terminals a test stands in for: every start is written down.
    #[derive(Default)]
    struct Terminals {
        started: Vec<(Provider, String, String, String, bool)>,
        closed: Vec<String>,
        busy: bool,
        refuse: bool,
        on_screen: bool,
        paused: u64,
    }

    impl Host for Terminals {
        fn start_agent(&mut self, agent: Provider, path: &str, prompt: &str, title: &str, show: bool) -> Option<String> {
            if self.refuse {
                return None;
            }
            self.started.push((agent, path.into(), prompt.into(), title.into(), show));
            Some(format!("T{}", self.started.len()))
        }

        fn terminal_exists(&self, id: &str) -> bool {
            !self.closed.iter().any(|c| c == id)
        }

        fn close_terminal(&mut self, id: &str) {
            self.closed.push(id.into());
        }

        fn loop_is_busy(&self, _: &Loop, _: f64) -> bool {
            self.busy
        }

        fn pod_on_screen(&self, _: Uuid, _: &str) -> bool {
            self.on_screen
        }

        fn pause(&mut self, seconds: u64) {
            self.paused += seconds;
        }
    }

    /// A project whose repository `api` is a clone of an "origin" with a `feature` branch. The
    /// origin is a folder whose path reads as acme/api on GitHub, so the scan takes it for one.
    struct Fixture {
        root: std::path::PathBuf,
        engine: Engine,
        host: Terminals,
        places: Places,
    }

    impl Fixture {
        fn new(name: &str) -> Fixture {
            let root = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("baboon-runs-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let (origin, project, home) = (root.join("github.com/acme/api"), root.join("proj"), root.join("home"));
            for folder in [&origin, &project, &home] {
                std::fs::create_dir_all(folder).unwrap();
            }
            let origin = origin.to_string_lossy().into_owned();
            run_git(&["init", "-q", "-b", "main"], &origin);
            commit("README.md", "hi", &origin);
            run_git(&["checkout", "-q", "-b", "feature"], &origin);
            commit("a.txt", "one", &origin);
            run_git(&["checkout", "-q", "main"], &origin);
            run_git(&["clone", "-q", &origin, "api"], &project.to_string_lossy());
            std::fs::write(project.join("api/.env"), "KEY=1").unwrap();
            std::fs::write(project.join("api/.git/info/exclude"), ".env\n").unwrap();
            let state = json!({
                "settings": { "themeID": "ember", "headroom": { "minimumFreeDiskGB": 0 } },
                "selectedProjectID": PROJECT,
                "projects": [{
                    "id": PROJECT, "name": "Demo", "rootPath": project, "createdAt": "2026-12-18T00:00:00Z", "worktreesSuffix": ".worktrees",
                    "copyEnvFiles": true, "fetchBeforeCreate": false,
                    "repos": [{ "name": "api", "setupCommand": "echo ready; exit 3" }]
                }],
                "pods": []
            });
            std::fs::write(home.join("state.json"), serde_json::to_vec(&state).unwrap()).unwrap();
            let mut engine = Engine::open(&home).unwrap();
            engine.refresh();
            engine.room = Some(Headroom { pressure: Pressure::Normal, free_disk: Some(100 << 30) });
            let places = Places::at(&home);
            Fixture { root, engine, host: Terminals::default(), places }
        }

        fn path(&self, relative: &str) -> String {
            self.root.join(relative).to_string_lossy().into_owned()
        }

        /// The pull request #7 from `feature`, as the queue would give it.
        fn entry(&self, people: impl FnOnce(&mut crate::reviews::People)) -> Entry {
            let mut row = item("acme/api", 7, "sam", &["kim"]);
            row.pr = pr(7, PullRequestState::Open, "feature", "2026-09-01T00:00:00Z");
            people(&mut row.people);
            let project = self.engine.state.projects[0].clone();
            let pod = self.engine.pods().iter().find(|p| p.slug == "review-api-7").cloned();
            Entry {
                pr: row.pr,
                project: Some(project),
                repo_name: "api".into(),
                slug: Some("acme/api".into()),
                worktree: pod.as_ref().map(|p| p.members[0].worktree.clone()),
                issues: Vec::new(),
                pod,
                people: Some(row.people),
            }
        }

        fn viewer(&mut self, items: Vec<RepoPullRequest>) {
            self.engine.reviews.queue = Some(ReviewQueue { viewer: "me".into(), pull_requests: items, unread_repos: vec![] });
        }

        fn start(&mut self, entry: &Entry, run: &Run, github: &Result<GitHub, String>) -> StartOutcome {
            self.engine.start_review(entry, run, false, github, &mut self.host, &self.places, 1000.0)
        }

        fn saved(&self) -> Value {
            serde_json::from_slice(&std::fs::read(self.root.join("home/state.json")).unwrap()).unwrap()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn run_git(args: &[&str], dir: &str) -> String {
        let mut all = vec!["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"];
        all.extend_from_slice(args);
        git_checked(&all, dir, 60).unwrap_or_else(|error| panic!("git {args:?}: {error}")).stdout.trim().to_string()
    }

    fn commit(file: &str, text: &str, dir: &str) {
        std::fs::write(Path::new(dir).join(file), text).unwrap();
        run_git(&["add", "."], dir);
        run_git(&["commit", "-q", "-m", file], dir);
    }

    fn skill() -> Skill {
        Skill {
            id: "codex:$review".into(),
            provider: Provider::Codex,
            name: "review".into(),
            invocation: "$review".into(),
            source: "user skill".into(),
            summary: String::new(),
            prompt_template: "{invocation} {url}".into(),
        }
    }

    fn nobody() -> Result<GitHub, String> {
        Err("GitHub is not connected.".into())
    }

    fn statuses(outcome: &StartOutcome) -> Vec<(&str, &str)> {
        outcome.steps.iter().map(|s| (s.title.as_str(), s.status.words().0)).collect()
    }

    #[test]
    fn a_review_makes_its_pod_starts_the_agent_and_follows_the_author() {
        let mut f = Fixture::new("start");
        f.viewer(vec![]);
        let run = Run { agent: Some(Provider::Codex), skill: Some(skill()), ..Run::default() };
        let entry = f.entry(|_| {});
        let outcome = f.start(&entry, &run, &nobody());
        let worktree = f.path("proj/api.worktrees/api.review-api-7");
        assert_eq!(outcome.failure, None);
        assert_eq!(outcome.terminal.as_deref(), Some("T1"));
        assert_eq!(outcome.place, Some((Uuid::parse_str(PROJECT).unwrap(), "review-api-7".into(), worktree.clone())));
        assert_eq!((outcome.title.as_str(), outcome.subject.as_str()), ("Review started", "acme/api#7 · review · Codex"));
        assert_eq!(
            statuses(&outcome),
            [("Pull request #7", "done"), ("Review worktree", "done"), ("Codex", "done"), ("Review notice on GitHub", "failed")]
        );
        assert_eq!(
            outcome.steps[3].log,
            ["The comment could not be posted: GitHub is not connected."],
            "a notice that fails costs the review nothing"
        );
        let log = &outcome.steps[1].log;
        assert_eq!(log[0], format!("git worktree add {worktree} feature"));
        assert_eq!(
            &log[1..],
            ["Copied .env", "$ echo ready; exit 3", "ready", "The setup command exited with 3; starting the review anyway."]
        );
        let verdict = AddOn::verdict().text;
        assert_eq!(
            f.host.started,
            [(
                Provider::Codex,
                worktree.clone(),
                format!("$review https://github.com/acme/api/pull/7\n\n{verdict}"),
                "review · #7".into(),
                true
            )],
            "the skill's message, and the standing instructions on by default"
        );
        assert_eq!(run_git(&["branch", "--show-current"], &worktree), "feature");

        // The pod is recorded, named for the pull request and tied to it.
        let saved = f.saved();
        assert_eq!(saved["pods"][0]["review"], json!({ "repo": "acme/api", "number": 7 }));
        assert_eq!((saved["pods"][0]["name"].as_str(), saved["pods"][0]["branch"].as_str()), (Some("Review #7 · PR 7"), Some("feature")));
        assert_eq!(
            (saved["settings"]["review"]["lastAgent"].as_str(), saved["settings"]["review"]["lastSkillID"].as_str()),
            (Some("codex"), Some("codex:$review"))
        );
        assert!(f.engine.reviews.in_flight.contains_key("acme/api#7") && f.engine.reviews.starting.is_empty());
        let pod = f.engine.pods().iter().find(|p| p.slug == "review-api-7").expect("the scan finds the review pod");
        assert_eq!(review_target(pod), Some(("acme/api".into(), 7)));

        // The author pushes: the same pod is brought to the new head, with the user's own words.
        let origin = f.path("github.com/acme/api");
        run_git(&["checkout", "-q", "feature"], &origin);
        commit("b.txt", "two", &origin);
        let entry = f.entry(|_| {});
        assert!(entry.is_review_pod());
        let again = f.start(&entry, &Run { prompt: Some("Look again".into()), pod_name: Some(" Mine ".into()), ..run.clone() }, &nobody());
        assert_eq!(again.steps[1].log, ["Fast-forwarded to the pull request's new commits"]);
        assert_eq!(f.host.started[1].2, "Look again", "the sheet's message is final");
        assert_eq!(run_git(&["rev-parse", "HEAD"], &worktree), run_git(&["rev-parse", "feature"], &origin));
        assert_eq!(f.saved()["pods"][0]["name"], "Mine");
        assert_eq!(f.saved()["pods"].as_array().unwrap().len(), 1);

        // Uncommitted work in the review pod: left alone, and the review does not start.
        commit("c.txt", "three", &origin);
        std::fs::write(Path::new(&worktree).join("a.txt"), "local").unwrap();
        let entry = f.entry(|_| {});
        let refused = f.start(&entry, &run, &nobody());
        assert!(refused.failure.as_deref().is_some_and(|m| m.starts_with("The worktree has uncommitted changes")), "{refused:?}");
        assert_eq!(statuses(&refused)[1..3], [("Review worktree", "failed"), ("Codex", "pending")]);
        assert_eq!(f.host.started.len(), 2);
    }

    #[test]
    fn the_reviewers_and_the_notice_go_to_github_and_a_pod_alone_starts_nothing() {
        let mut f = Fixture::new("github");
        let github = StandIn::serve(|asked| match (asked.method.as_str(), asked.path()) {
            ("DELETE", _) => (422, "application/json", r#"{"message":"Cannot remove"}"#.into()),
            ("POST", path) if path.ends_with("/comments") => (201, "application/json", "{}".into()),
            _ => (201, "application/json", "{}".into()),
        });
        let client = Ok(GitHub::new(&github.url, "token"));
        f.viewer(vec![]);

        // A pod and nothing else: no agent, no notice, the request not answered.
        let entry = f.entry(|p| {
            p.requested_of_viewer = true;
            p.head_sha = "0123456789".into();
        });
        let only = f.start(&entry, &Run::default(), &client);
        assert_eq!((only.title.as_str(), only.terminal.as_deref()), ("Pod ready", None));
        assert_eq!(statuses(&only), [("Pull request #7", "done"), ("Review worktree", "done"), ("Workbench", "done")]);
        assert_eq!(only.steps[2].log, ["The pod is open; nothing was started in it"]);
        assert!(f.host.started.is_empty() && github.asked().is_empty() && f.engine.reviews.in_flight.is_empty());
        assert_eq!(f.saved()["settings"]["review"]["lastAgent"], "none");

        // Add me: asked, the notice posted, the request answered.
        let entry = f.entry(|p| {
            p.requested_of_viewer = true;
            p.requested_at = Some(900.0);
            p.head_sha = "0123456789".into();
        });
        let run = Run { agent: Some(Provider::ClaudeCode), reviewer: ReviewerAction::Add, ..Run::default() };
        let added = f.start(&entry, &run, &client);
        assert_eq!(statuses(&added)[2..], [("Claude Code", "done"), ("Reviewers on GitHub", "done"), ("Review notice on GitHub", "done")]);
        assert_eq!(added.steps[2].log, ["A Claude Code session, waiting for you"]);
        assert_eq!(added.steps[3].log, ["Asking me for a review"]);
        assert_eq!(added.steps[4].log, ["Posted: review in progress"]);
        assert_eq!((added.withdrawn.as_deref(), added.reread_queue), (Some("acme/api#7"), true));
        assert_eq!(f.engine.review_settings().acknowledged, ["acme/api#7@900"]);
        assert_eq!(f.engine.reviews.self_requested.get("acme/api#7"), Some(&1000.0));
        let asked = github.asked();
        assert_eq!(
            asked.iter().map(|a| (a.method.as_str(), a.path().to_string())).collect::<Vec<_>>(),
            [
                ("POST", "/repos/acme/api/pulls/7/requested_reviewers".to_string()),
                ("POST", "/repos/acme/api/issues/7/comments".to_string())
            ]
        );
        let comment: Value = serde_json::from_str(&asked[1].body).unwrap();
        assert!(comment["body"].as_str().unwrap().contains("@me started reviewing this pull request at `0123456`"));
        assert!(f.host.started[0].4);

        // Replace, refused by GitHub: the step says so and the review stands. A re-review says so.
        let entry = f.entry(|p| {
            p.requested = vec!["me".into(), "kim".into(), "acme/eng".into()];
            p.viewer_reviewed_at = Some(5.0);
            p.viewer_reviewed_sha = Some("old".into());
        });
        let replaced = f.start(&entry, &Run { reviewer: ReviewerAction::Replace, ..run.clone() }, &client);
        assert_eq!(replaced.steps[3].log[0], "Taking the request back from kim, team eng");
        assert!(replaced.steps[3].is_failed() && replaced.terminal.is_some());
        assert_eq!(replaced.steps[4].log, ["Posted: re-review in progress"]);

        // Your own pull request: nothing to change, and no notice.
        let entry = f.entry(|p| p.author = "Me".into());
        let own = f.start(&entry, &Run { reviewer: ReviewerAction::Add, ..run }, &client);
        assert_eq!(statuses(&own).len(), 4);
        assert_eq!(own.steps[3].log, ["Nothing to change: you opened it."]);
    }

    #[test]
    fn somebody_elses_worktree_is_reviewed_as_it_is_and_refusals_say_why() {
        let mut f = Fixture::new("own");
        f.viewer(vec![]);
        let repo = f.path("proj/api");
        let mine = f.path("proj/api.worktrees/api.mine");
        run_git(&["worktree", "add", "-q", "--track", "-b", "feature", &mine, "origin/feature"], &repo);
        std::fs::write(Path::new(&mine).join("a.txt"), "local").unwrap();
        f.engine.refresh();
        let mut entry = f.entry(|_| {});
        entry.worktree = f.engine.scan().unwrap().worktrees["api"].iter().find(|w| w.path == mine).cloned();
        let run = Run { agent: Some(Provider::Codex), announce: false, keep_going: true, ..Run::default() };
        let outcome = f.start(&entry, &run, &nobody());
        assert_eq!(statuses(&outcome), [("Pull request #7", "done"), ("Your worktree", "done"), ("Codex", "done")]);
        assert_eq!(outcome.steps[0].log, [format!("feature is checked out in {mine}; it is reviewed as it is there.")]);
        assert_eq!(outcome.steps[1].log, ["It has uncommitted changes; the review sees them too."]);
        // The worktree is a pod the scan found (it has the record every found pod has), but
        // nothing marks it as a review pod.
        let pods = f.saved()["pods"].as_array().cloned().unwrap_or_default();
        assert!(pods.iter().all(|pod| pod.get("review").is_none()), "no review pod is recorded for somebody's own worktree: {pods:?}");
        assert_eq!(std::fs::read_to_string(Path::new(&mine).join("a.txt")).unwrap(), "local");
        let kept = f.engine.review_loop(&entry).expect("a loop began");
        assert_eq!((kept.status, kept.delete_pod_when_done, kept.last_terminal.as_deref()), (LoopStatus::Running, Some(false), Some("T1")));

        // Refusals: merged, no agent able to start, a repository the project does not have, no room.
        let mut merged = f.entry(|_| {});
        merged.pr.state = PullRequestState::Merged;
        assert_eq!(f.start(&merged, &run, &nobody()).failure.as_deref(), Some("The pull request is merged"));
        let mut stranger = f.entry(|_| {});
        stranger.repo_name = "web".into();
        assert_eq!(f.start(&stranger, &run, &nobody()).failure.as_deref(), Some("web is not one of Demo's repositories."));
        f.engine.room = Some(Headroom { pressure: Pressure::Normal, free_disk: Some(1_000_000_000) });
        f.engine.state.extra["settings"]["headroom"]["minimumFreeDiskGB"] = json!(10);
        let tight = f.start(&f.entry(|_| {}), &run, &nobody());
        assert_eq!(
            tight.failure.as_deref(),
            Some("Not making the review pod: only 1 GB is free on disk, and Settings → Headroom keeps 10 GB free.")
        );
        assert!(!Path::new(&f.path("proj/api.worktrees/api.review-api-7")).exists());
    }

    #[test]
    fn a_loop_decides_from_what_the_queue_last_read() {
        let mut one = Loop::new("acme/api", 7, Provider::Codex);
        one.last_head_sha = Some("h1".into());
        let mut row = item("acme/api", 7, "sam", &[]);
        one.last_request_key = Some(row.people.request_key(&one.id));
        assert_eq!(next_step(&one, &row, false), LoopStep::Wait);
        assert_eq!(next_step(&one, &row, true), LoopStep::MarkRunning);
        one.status = LoopStatus::Running;
        assert_eq!(next_step(&one, &row, true), LoopStep::Wait, "a run still at work is never doubled");
        assert_eq!(next_step(&one, &row, false), LoopStep::Finish(LoopStatus::Watching, String::new()));

        row.people.head_sha = "h2".into();
        assert_eq!(next_step(&one, &row, false), LoopStep::Run("new commits".into()));
        assert_eq!(next_step(&one, &row, true), LoopStep::Wait);
        row.people.head_sha = "h1".into();
        row.people.requested_of_viewer = true;
        row.people.requested_at = Some(50.0);
        assert_eq!(
            next_step(&one, &row, false),
            LoopStep::Finish(LoopStatus::Watching, String::new()),
            "asked, but never reviewed: not a re-request"
        );
        row.people.viewer_reviewed_at = Some(40.0);
        assert_eq!(next_step(&one, &row, false), LoopStep::Run("your review was asked for again".into()));

        row.people.viewer_review_state = Some("APPROVED".into());
        assert_eq!(next_step(&one, &row, true), LoopStep::Finish(LoopStatus::Approved, "You approved it".into()));
        row.pr.state = PullRequestState::Merged;
        assert_eq!(next_step(&one, &row, false), LoopStep::Finish(LoopStatus::Closed, "Merged".into()));
        row.pr.state = PullRequestState::Closed;
        assert_eq!(next_step(&one, &row, false), LoopStep::Finish(LoopStatus::Closed, "Closed".into()));
    }

    #[test]
    fn a_loop_runs_again_on_new_commits_waits_for_room_and_deletes_its_pod_when_approved() {
        let mut f = Fixture::new("loop");
        let mut row = item("acme/api", 7, "sam", &[]);
        row.pr = pr(7, PullRequestState::Open, "feature", "2026-09-01T00:00:00Z");
        row.pr.title = "Add x".into();
        f.viewer(vec![row.clone()]);
        f.engine.set_review_skill(&skill(), true);
        let run = Run { agent: Some(Provider::Codex), skill: Some(skill()), announce: false, keep_going: true, ..Run::default() };
        let entry = f.entry(|_| {});
        assert_eq!(f.start(&entry, &run, &nobody()).terminal.as_deref(), Some("T1"));
        let id = "acme/api#7";
        let the_loop = |f: &Fixture| f.engine.review_settings().loops.into_iter().find(|l| l.id == id).unwrap();
        assert_eq!((the_loop(&f).runs, the_loop(&f).last_head_sha.as_deref()), (1, Some("h1")));
        assert_eq!(f.engine.review_loop_tag(&entry).as_deref(), Some("↻ Reviewing · run 1"));

        // Still at work: nothing. Done with its turn and nothing new: watching.
        f.host.busy = true;
        assert_eq!(f.engine.advance_review_loops(&nobody(), &mut f.host, &f.places, 2000.0), []);
        f.host.busy = false;
        f.engine.advance_review_loops(&nobody(), &mut f.host, &f.places, 2000.0);
        assert_eq!(the_loop(&f).status, LoopStatus::Watching);
        assert_eq!(f.engine.review_loop_tag(&entry).as_deref(), Some("↻ Watching for new commits"));

        // New commits while memory is critically low: it waits and says why.
        let origin = f.path("github.com/acme/api");
        run_git(&["checkout", "-q", "feature"], &origin);
        commit("b.txt", "two", &origin);
        row.people.head_sha = "h2".into();
        f.viewer(vec![row.clone()]);
        f.engine.room = Some(Headroom { pressure: Pressure::Critical, free_disk: Some(100 << 30) });
        f.engine.advance_review_loops(&nobody(), &mut f.host, &f.places, 3000.0);
        assert_eq!(the_loop(&f).waiting.as_deref(), Some("memory is critically low"));
        assert_eq!(f.engine.review_loop_tag(&entry).as_deref(), Some("↻ Waiting to run: memory is critically low"));
        assert_eq!(f.host.started.len(), 1);

        // Room again: the run starts in the background, the old terminal closed first.
        f.engine.room = Some(Headroom { pressure: Pressure::Normal, free_disk: Some(100 << 30) });
        let told = f.engine.advance_review_loops(&nobody(), &mut f.host, &f.places, 4000.0);
        assert_eq!(told, [Notice { title: "Re-review started".into(), body: "acme/api#7 (new commits): Add x".into(), id: id.into() }]);
        assert_eq!(f.host.closed, ["T1"]);
        assert_eq!((f.host.started.len(), f.host.started[1].4), (2, false), "not shown: the window stays where it is");
        let after = the_loop(&f);
        assert_eq!(
            (after.runs, after.status, after.note.as_deref(), after.waiting),
            (2, LoopStatus::Running, Some("Run 2: new commits"), None)
        );
        assert_eq!(
            (after.last_head_sha.as_deref(), after.last_terminal.as_deref(), after.last_run_at),
            (Some("h2"), Some("T2"), Some(4000))
        );
        assert_eq!(
            run_git(&["rev-parse", "HEAD"], &f.path("proj/api.worktrees/api.review-api-7")),
            run_git(&["rev-parse", "feature"], &origin)
        );

        // Approved: the loop is done, and its pod goes — but not while its tab is on screen.
        row.people.viewer_review_state = Some("APPROVED".into());
        f.viewer(vec![row.clone()]);
        f.host.on_screen = true;
        let told = f.engine.advance_review_loops(&nobody(), &mut f.host, &f.places, 5000.0);
        assert_eq!(told.iter().map(|n| n.title.as_str()).collect::<Vec<_>>(), ["Review loop done: approved"]);
        assert!(Path::new(&f.path("proj/api.worktrees/api.review-api-7")).exists());
        assert_eq!(f.engine.review_loop_tag(&entry), None);
        f.host.on_screen = false;
        let told = f.engine.advance_review_loops(&nobody(), &mut f.host, &f.places, 6000.0);
        assert_eq!(told, [Notice { title: "Review pod deleted".into(), body: "acme/api#7: Review #7 · PR 7".into(), id: id.into() }]);
        assert!(!Path::new(&f.path("proj/api.worktrees/api.review-api-7")).exists());
        assert_eq!(f.saved()["pods"], json!([]));
        let done = the_loop(&f);
        assert_eq!(
            (done.status, done.pod_deleted, done.note.as_deref()),
            (LoopStatus::Approved, Some(true), Some("You approved it · review pod deleted"))
        );
        assert_eq!(f.engine.advance_review_loops(&nobody(), &mut f.host, &f.places, 7000.0), [], "one attempt, never again");
        assert_eq!(
            run_git(&["branch", "--list", "feature"], &f.path("proj/api")).trim_start_matches(['*', ' ']),
            "feature",
            "the branch is kept"
        );

        f.engine.forget_review_loop(id);
        assert!(f.engine.review_settings().loops.is_empty());
    }

    #[test]
    fn a_loop_stops_by_hand_after_too_many_runs_and_when_its_skill_is_gone() {
        let mut f = Fixture::new("stops");
        let mut row = item("acme/api", 7, "sam", &[]);
        row.pr = pr(7, PullRequestState::Open, "feature", "2026-09-01T00:00:00Z");
        f.viewer(vec![row.clone()]);
        let entry = f.entry(|_| {});
        assert!(f.engine.keep_reviewing(&entry).unwrap_err().starts_with("Choose a review skill first"));
        f.engine.set_review_skill(&skill(), true);
        f.engine.keep_reviewing(&entry).unwrap();
        let id = "acme/api#7";
        let the_loop = |f: &Fixture| f.engine.review_settings().loops.into_iter().find(|l| l.id == id).unwrap();
        assert_eq!((the_loop(&f).runs, the_loop(&f).status, the_loop(&f).delete_pod_when_done), (0, LoopStatus::Watching, Some(false)));
        f.engine.forget_review_loop(id);
        assert_eq!(f.engine.active_review_loops().len(), 1, "an active loop is not forgotten");

        // Its skill no longer chosen: stopped, and it says so.
        row.people.head_sha = "h2".into();
        f.viewer(vec![row.clone()]);
        f.engine.set_review_skill(&skill(), false);
        assert_eq!(f.engine.advance_review_loops(&nobody(), &mut f.host, &f.places, 2000.0), []);
        assert_eq!(
            (the_loop(&f).status, the_loop(&f).note.as_deref()),
            (LoopStatus::Stopped, Some("Its skill is no longer chosen in Review Skills"))
        );
        assert_eq!(f.engine.review_loop_tag(&entry).as_deref(), Some("↻ Stopped: Its skill is no longer chosen in Review Skills"));

        // Too many runs.
        f.engine.set_review_skill(&skill(), true);
        f.engine.keep_reviewing(&entry).unwrap();
        f.engine.update_review_settings(|s| {
            s.loops[0].runs = Loop::MAX_RUNS;
            s.loops[0].last_head_sha = Some("h1".into());
        });
        f.engine.advance_review_loops(&nobody(), &mut f.host, &f.places, 3000.0);
        assert_eq!(the_loop(&f).note.as_deref(), Some("Stopped after 12 runs"));

        // An agent that cannot start: stopped with the reason, and told.
        f.engine.keep_reviewing(&entry).unwrap();
        f.engine.update_review_settings(|s| s.loops[0].last_head_sha = Some("h1".into()));
        f.host.refuse = true;
        let told = f.engine.advance_review_loops(&nobody(), &mut f.host, &f.places, 4000.0);
        assert_eq!(told.iter().map(|n| n.title.as_str()).collect::<Vec<_>>(), ["Re-review could not start"]);
        assert_eq!((the_loop(&f).status, the_loop(&f).note.as_deref()), (LoopStatus::Stopped, Some("Could not start run 1: unknown")));

        // By hand.
        f.host.refuse = false;
        f.engine.keep_reviewing(&entry).unwrap();
        f.engine.stop_review_loop(id);
        assert_eq!(the_loop(&f).note.as_deref(), Some("Stopped by you"));
        f.engine.forget_review_loop(id);
        assert!(f.engine.review_settings().loops.is_empty());
    }
}

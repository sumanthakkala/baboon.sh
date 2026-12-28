//! The engine: the state file in memory, the last scan of the selected project, and the slow
//! operations — making a pod, deleting one, making a repository — each reported step by step.
//!
//! One `Engine` is owned by one caller at a time (the server keeps it behind a lock), so
//! operations never interleave and every save is in order.

use crate::github::{CreatedRepository, Owner, RemoteRepository};
use crate::locks::{self, LockState};
use crate::models::{compare_names, IssueRef, PersistedState, Pod, PodRecord, Project, RepoConfig, WorktreeStatus};
use crate::operations::{Log, Steps};
use crate::scan::{self, ScanResult};
use crate::{git, naming, persistence, shell, stopping};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepStatus {
    Pending,
    Running,
    Done,
    Failed(String),
}

impl StepStatus {
    /// The word and the error an API answer carries.
    pub fn words(&self) -> (&'static str, &str) {
        match self {
            StepStatus::Pending => ("pending", ""),
            StepStatus::Running => ("running", ""),
            StepStatus::Done => ("done", ""),
            StepStatus::Failed(message) => ("failed", message),
        }
    }
}

/// One step of a slow operation: a repository's worktree, or a stage of making a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub title: String,
    pub status: StepStatus,
    pub log: Vec<String>,
}

impl Step {
    pub(crate) fn new(title: impl Into<String>) -> Step {
        Step { title: title.into(), status: StepStatus::Pending, log: Vec::new() }
    }

    pub(crate) fn fail(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.log.push(message.clone());
        self.status = StepStatus::Failed(message);
    }

    pub fn is_failed(&self) -> bool {
        matches!(self.status, StepStatus::Failed(_))
    }
}

#[derive(Debug, Clone)]
pub struct PodRequest {
    pub slug: String,
    pub name: String,
    pub branch: String,
    pub issues: Vec<IssueRef>,
    pub repos: Vec<RepoConfig>,
    /// Branch to start from; empty for each repository's own base.
    pub base_branch: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RepoTemplate {
    #[default]
    Readme,
    AgentReady,
    Empty,
}

impl RepoTemplate {
    pub fn parse(text: &str) -> Option<RepoTemplate> {
        match text {
            "readme" => Some(RepoTemplate::Readme),
            "agent-ready" | "agentReady" | "agent_ready" => Some(RepoTemplate::AgentReady),
            "empty" => Some(RepoTemplate::Empty),
            _ => None,
        }
    }

    /// The files to write, by path relative to the repository, in order.
    pub fn files(self, name: &str, description: &str) -> Vec<(&'static str, String)> {
        let description = description.trim();
        let readme = if description.is_empty() { format!("# {name}\n") } else { format!("# {name}\n\n{description}\n") };
        match self {
            RepoTemplate::Empty => Vec::new(),
            RepoTemplate::Readme => vec![("README.md", readme)],
            RepoTemplate::AgentReady => {
                let about =
                    if description.is_empty() { "What this repository is for: say it here, in a sentence or two." } else { description };
                let agents = format!(
                    "# Working on {name}\n\n{about}\n\n\
                     Instructions for the coding agents that work in this repository (Claude Code, Codex and\n\
                     others read this file). Keep it current: how to build and test, where things live, and\n\
                     the rules a change has to follow.\n\n\
                     ## Build and test\n\nNot set up yet.\n\n## Layout\n\nNot set up yet.\n"
                );
                vec![("README.md", readme), ("AGENTS.md", agents), ("CLAUDE.md", "@AGENTS.md\n".to_string())]
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RepoRequest {
    pub name: String,
    pub description: String,
    /// The default branch; `None` for git's `init.defaultBranch`, else `main`.
    pub branch: Option<String>,
    pub template: RepoTemplate,
    pub include_by_default: bool,
    /// The folder already exists with files in it: make it the repository.
    pub adopt_existing_files: bool,
    /// The pod to start in, as (name, branch); `None` for no pod.
    pub pod: Option<(String, String)>,
    /// Where on GitHub to publish it; `None` for a repository on this Mac only.
    pub github: Option<GitHubTarget>,
    /// End by opening the pod (or the main checkout) in Cursor: a step of its own, which the
    /// window takes (`RepoResult::open_step`).
    pub open: bool,
}

/// Where a repository goes on GitHub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubTarget {
    pub owner: String,
    pub is_organization: bool,
    pub is_private: bool,
    pub use_ssh: bool,
}

/// What makes the repository on GitHub: the real client in the app, a local stand-in in tests.
pub type MakeRemote<'a> = &'a dyn Fn(&str, &Owner, &str, bool) -> Result<CreatedRepository, String>;

/// A clone of a repository on GitHub into a project.
#[derive(Debug, Clone)]
pub struct CloneRequest {
    pub remote: RemoteRepository,
    /// The folder in the project root: the repository's name unless another was asked for.
    pub folder: String,
    pub use_ssh: bool,
    pub include_by_default: bool,
    pub pod: Option<(String, String)>,
    /// As `RepoRequest::open`.
    pub open: bool,
}

#[derive(Debug, Clone, Default)]
pub struct RepoResult {
    pub path: String,
    pub steps: Vec<Step>,
    /// The repository exists (its folder is under git), whatever happened after.
    pub created: bool,
    pub pod_slug: Option<String>,
    pub worktrees: Vec<String>,
    /// The repository's page on GitHub, when it is there.
    pub html_url: Option<String>,
    /// The step that opens Cursor, left for the window to take (still pending).
    pub open_step: Option<usize>,
}

impl RepoResult {
    /// This result with the run's steps as they stand: what every exit answers.
    fn with(mut self, run: Steps) -> RepoResult {
        self.steps = run.steps;
        self
    }
}

pub struct Engine {
    dir: PathBuf,
    pub state: PersistedState,
    pub(crate) scans: HashMap<Uuid, ScanResult>,
    pub(crate) statuses: HashMap<String, WorktreeStatus>,
    /// Who holds each worktree, by path: what its lock file said at the last scan.
    locks: HashMap<String, LockState>,
    /// The room the Mac has, when a test says what it is; unset, the Mac is read each time.
    pub room: Option<crate::headroom::Headroom>,
    /// What the review workflow holds between reads of GitHub.
    pub reviews: crate::board::ReviewState,
    /// What Git Ops holds between reads of GitHub.
    pub deploys: crate::deployments::Board,
    /// The stash, while the Grotto is on; nothing of it is read while it is off.
    pub stash: Option<crate::stash::Stash>,
    /// The Cursor and terminal windows of each worktree, as last looked at.
    pub window_states: HashMap<String, crate::windows::WindowState>,
    /// Whether macOS let the last look drive other apps' windows.
    pub accessibility_trusted: bool,
    /// What is known of each personal space's folder: there or not, git's or not, its branch.
    pub space_folders: HashMap<String, crate::spaces::FolderInfo>,
}

/// What deleting a pod did: its folders, the ones that were really removed, and what failed.
#[derive(Debug, Clone, Default)]
pub struct PodDeletion {
    pub worktrees: Vec<String>,
    pub removed: Vec<String>,
    pub errors: Vec<String>,
}

impl Engine {
    /// What the last scans could not read, a line a repository: shown on the Pods page.
    pub fn scan_errors(&self) -> Vec<String> {
        let mut errors: Vec<String> = self.scans.values().flat_map(|scan| scan.errors.iter().cloned()).collect();
        errors.sort();
        errors
    }

    /// Opens the data folder. A state file that cannot be read is an error, never a fresh start.
    pub fn open(dir: &Path) -> Result<Engine, String> {
        // A restore left for this launch goes into place before anything is read.
        persistence::apply_pending_restore(dir);
        let state = persistence::load(dir)?;
        let mut engine = Engine::with(dir, state);
        engine.take_grotto_default();
        engine.grotto_switched();
        Ok(engine)
    }

    fn with(dir: &Path, state: PersistedState) -> Engine {
        Engine {
            dir: dir.to_path_buf(),
            state,
            scans: HashMap::new(),
            statuses: HashMap::new(),
            locks: HashMap::new(),
            room: None,
            reviews: Default::default(),
            deploys: Default::default(),
            stash: None,
            window_states: HashMap::new(),
            accessibility_trusted: false,
            space_folders: HashMap::new(),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        persistence::save(&self.dir, &self.state)
    }

    /// The app's data folder.
    pub fn data_dir(&self) -> &Path {
        &self.dir
    }

    pub(crate) fn save_quietly(&self) {
        if let Err(error) = self.save() {
            eprintln!("baboon: {error}");
        }
    }

    // MARK: Projects

    pub fn selected_project(&self) -> Option<&Project> {
        self.state
            .selected_project_id
            .and_then(|id| self.state.projects.iter().find(|p| p.id == id))
            .or_else(|| self.state.projects.first())
    }

    /// Adds a project for a root folder and selects it; its repositories are found by the scan.
    pub fn add_project(&mut self, name: &str, root: &str) -> Uuid {
        let project = Project::new(name, root);
        let id = project.id;
        self.state.projects.push(project);
        self.state.selected_project_id = Some(id);
        self.save_quietly();
        self.refresh();
        id
    }

    /// Saves a project as edited, or adds it; either way it becomes the selected one.
    pub fn upsert_project(&mut self, project: Project) {
        let id = project.id;
        match self.state.projects.iter_mut().find(|existing| existing.id == id) {
            Some(existing) => *existing = project,
            None => self.state.projects.push(project),
        }
        self.state.selected_project_id = Some(id);
        self.save_quietly();
        self.refresh();
    }

    /// Forgets a project and its pods' records. Nothing on disk is touched.
    pub fn remove_project(&mut self, id: Uuid) {
        self.state.projects.retain(|project| project.id != id);
        self.state.pods.retain(|record| record.project_id != id);
        self.scans.remove(&id);
        if self.state.selected_project_id == Some(id) {
            self.state.selected_project_id = self.state.projects.first().map(|project| project.id);
        }
        self.save_quietly();
    }

    /// Selects the project named (by name or id, case ignored) when it is not the selected one.
    /// Makes a project the current one. False for a project that is not there, or already is.
    pub fn select_project(&mut self, id: Uuid) -> bool {
        if self.state.selected_project_id == Some(id) || !self.state.projects.iter().any(|project| project.id == id) {
            return false;
        }
        self.state.selected_project_id = Some(id);
        self.save_quietly();
        true
    }

    pub fn select_project_if_needed(&mut self, key: Option<&str>) -> Result<(), String> {
        let Some(key) = key.map(str::trim).filter(|k| !k.is_empty()) else {
            return if self.selected_project().is_some() { Ok(()) } else { Err("no project configured in Baboon.sh".into()) };
        };
        let wanted = key.to_lowercase();
        let Some(project) = self.state.projects.iter().find(|p| p.name.to_lowercase() == wanted || p.id.hyphenated().to_string() == wanted)
        else {
            let names: Vec<&str> = self.state.projects.iter().map(|p| p.name.as_str()).collect();
            return Err(format!("unknown project {key}; projects: {}", names.join(", ")));
        };
        let id = project.id;
        if self.selected_project().map(|p| p.id) != Some(id) {
            self.state.selected_project_id = Some(id);
            self.save_quietly();
            self.refresh();
        }
        Ok(())
    }

    // MARK: Scanning

    /// Rescans the projects in scope: repositories newly cloned into a root join its project,
    /// and its pods are rebuilt from what git says. One click does all of it. The selected
    /// project first, so what is in front is never behind the others; with "All projects" on,
    /// every other project follows (a group would otherwise stay empty until it was selected),
    /// and so does a project with a tab open: the tab stays when another project is selected.
    pub fn refresh(&mut self) {
        let _trace = crate::trace::span(c"Workspace refresh");
        let Some(current) = self.selected_project().map(|p| p.id) else { return };
        let mut others: Vec<Uuid> = self.projects_in_scope().iter().map(|p| p.id).filter(|id| *id != current).collect();
        for id in self.projects_with_tabs() {
            if id != current && !others.contains(&id) {
                others.push(id);
            }
        }
        self.refresh_project(current);
        for id in others {
            self.refresh_project(id);
        }
    }

    /// Rescans one project, selected or not.
    pub fn refresh_project(&mut self, id: Uuid) {
        let Some(index) = self.state.projects.iter().position(|p| p.id == id) else { return };
        let suffix = self.state.projects[index].worktrees_suffix.clone();
        let root = self.state.projects[index].root().to_path_buf();
        // An unreadable root finds nothing and prunes nothing.
        if let Some(found) = git::discover_repos(&root, &suffix) {
            if self.state.projects[index].sync_repos(&found, true) {
                self.save_quietly();
            }
        }
        let mut result = scan::scan(&self.state.projects[index], &self.state.pods);
        // Every pod found gets a record, so it can be named and given a ticket.
        let mut recorded = false;
        for pod in result.pods.iter_mut().filter(|pod| pod.record.is_none()) {
            let record =
                PodRecord::new(id, &pod.slug, &crate::naming::title_from_slug(&pod.slug), &pod.branch().unwrap_or_default(), Vec::new());
            self.state.pods.push(record.clone());
            pod.record = Some(record);
            recorded = true;
        }
        if recorded {
            self.save_quietly();
        }

        let paths: Vec<String> = result.pods.iter().flat_map(|p| p.member_paths()).collect();
        let statuses: Vec<(String, Option<WorktreeStatus>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = paths.iter().map(|path| scope.spawn(move || (path.clone(), git::status(path)))).collect();
            handles.into_iter().filter_map(|h| h.join().ok()).collect()
        });
        self.statuses.retain(|path, _| !paths.contains(path));
        for (path, status) in statuses {
            if let Some(status) = status {
                self.statuses.insert(path, status);
            }
        }
        // Lock files are small; read as a batch with the statuses.
        self.locks.retain(|path, _| !paths.contains(path));
        for path in &paths {
            self.locks.insert(path.clone(), locks::read(path));
        }
        self.scans.insert(id, result);
    }

    /// Puts every scanned pod's record back from the state, after records changed outside a
    /// scan (a ticket attached by Refresh).
    pub fn attach_records(&mut self) {
        for (project, scan) in self.scans.iter_mut() {
            for pod in scan.pods.iter_mut() {
                pod.record = self.state.pods.iter().find(|record| record.project_id == *project && record.slug == pod.slug).cloned();
            }
        }
    }

    /// One project's last scan, selected or not; `None` until it has been scanned.
    pub fn scan_of(&self, project: Uuid) -> Option<&ScanResult> {
        self.scans.get(&project)
    }

    pub fn scan(&self) -> Option<&ScanResult> {
        self.selected_project().and_then(|p| self.scans.get(&p.id))
    }

    /// The selected project's pods, newest first.
    pub fn pods(&self) -> &[Pod] {
        self.scan().map(|s| s.pods.as_slice()).unwrap_or(&[])
    }

    pub fn pod(&self, slug: &str) -> Option<&Pod> {
        self.pods().iter().find(|p| p.slug == slug)
    }

    /// A pod by slug, else by a ticket's identifier; case and surrounding space ignored.
    pub fn find_pod(&self, key: &str) -> Option<&Pod> {
        let key = key.trim().to_lowercase();
        self.pods()
            .iter()
            .find(|p| p.slug.to_lowercase() == key)
            .or_else(|| self.pods().iter().find(|p| p.issues().iter().any(|i| i.identifier.to_lowercase() == key)))
    }

    /// A pod's member paths, or every worktree of the selected project (main checkouts
    /// included, by path) when no pod is named.
    pub fn worktree_paths(&self, pod: Option<&str>) -> Result<Vec<String>, String> {
        if let Some(key) = pod.map(str::trim).filter(|k| !k.is_empty()) {
            return self.find_pod(key).map(Pod::member_paths).ok_or_else(|| format!("no pod matching {key}"));
        }
        let mut paths: Vec<String> =
            self.scan().map(|s| s.worktrees.values().flatten().map(|w| w.path.clone()).collect()).unwrap_or_default();
        paths.sort();
        Ok(paths)
    }

    pub fn lock(&self, worktree_path: &str) -> &LockState {
        self.locks.get(worktree_path).unwrap_or(&LockState::Unlocked)
    }

    /// Removes a worktree's lock file once its owner has exited. While the owner may still be
    /// running the file stays, and the error says who it is.
    pub fn clear_stale_lock(&mut self, worktree_path: &str) -> Result<(), String> {
        locks::clear_stale(worktree_path)?;
        self.locks.insert(worktree_path.to_string(), locks::read(worktree_path));
        Ok(())
    }

    /// Reads one worktree's status again — a change on disk was heard there — without a scan
    /// of anything else. True when it differs from what was known.
    pub fn refresh_status(&mut self, worktree_path: &str) -> bool {
        // Only a worktree already known: a path nobody scanned is not this engine's to add.
        if !self.statuses.contains_key(worktree_path) {
            return false;
        }
        match git::status(worktree_path) {
            Some(status) if self.statuses.get(worktree_path) != Some(&status) => {
                self.statuses.insert(worktree_path.to_string(), status);
                true
            }
            _ => false,
        }
    }

    pub fn status(&self, worktree_path: &str) -> Option<&WorktreeStatus> {
        self.statuses.get(worktree_path)
    }

    // MARK: Pods

    /// Why a new worktree cannot be made now (the disk is below Settings → Headroom's minimum),
    /// or `None`. Reads the disk.
    pub fn worktree_room_problem(&self) -> Option<String> {
        self.room.unwrap_or_else(crate::headroom::Headroom::current).worktree_shortage(&self.headroom_limits())
    }

    /// Makes a pod: a worktree per repository on one branch. Each repository is a step; one
    /// that fails does not stop the others. A creation that makes no worktree leaves no pod.
    pub fn create_pod(&mut self, project_id: Uuid, request: &PodRequest) -> Vec<Step> {
        self.create_pod_logged(project_id, request, &crate::operations::Log::silent())
    }

    /// `create_pod` as an operation: its steps written to `log` as they happen, Abort honoured
    /// at each repository and reaching the command under way. An aborted creation keeps the
    /// worktrees it made; one that made none leaves nothing behind.
    pub fn create_pod_logged(&mut self, project_id: Uuid, request: &PodRequest, log: &crate::operations::Log) -> Vec<Step> {
        let steps = shell::with_cancel(log.token(), || self.create_pod_steps(project_id, request, log));
        log.mirror(&steps);
        steps
    }

    fn create_pod_steps(&mut self, project_id: Uuid, request: &PodRequest, log: &crate::operations::Log) -> Vec<Step> {
        let mut steps: Vec<Step> = request.repos.iter().map(|r| Step::new(r.name.clone())).collect();
        let Some(project) = self.state.projects.iter().find(|p| p.id == project_id).cloned() else {
            for step in &mut steps {
                step.fail("Not made: the project is gone.");
            }
            return steps;
        };

        // Every worktree is a whole checkout: none is made into a disk already short of the room
        // Settings → Headroom keeps, whoever asks.
        if let Some(problem) = self.worktree_room_problem() {
            let reason = format!("Not made: {problem}.");
            for step in &mut steps {
                step.fail(reason.clone());
            }
            return steps;
        }

        // Aborted before it began: nothing is asked of git, whose refusal to run would read
        // as a repository with no commits.
        if log.is_cancelled() {
            for step in &mut steps {
                step.status = StepStatus::Failed("Aborted".into());
            }
            return steps;
        }

        // A repository with no commit has nothing to branch from: said before anything is made,
        // and when no repository is left, no record is made at all.
        let mut unborn = vec![false; request.repos.len()];
        for (i, repo) in request.repos.iter().enumerate() {
            if !git::has_commits(&project.repo_path(&repo.name)) {
                unborn[i] = true;
                steps[i].fail(format!(
                    "{} has no commits yet, so there is nothing to branch from. Make a first commit in it, then add it to the pod.",
                    repo.name
                ));
            }
        }
        if unborn.iter().all(|u| *u) {
            return steps;
        }

        let record_existed = self.state.pods.iter().any(|r| r.project_id == project.id && r.slug == request.slug);
        self.upsert_record(&project, request);

        for (i, repo) in request.repos.iter().enumerate() {
            if unborn[i] {
                continue;
            }
            if log.is_cancelled() {
                steps[i].status = StepStatus::Failed("Aborted".into());
                continue;
            }
            steps[i].status = StepStatus::Running;
            log.mirror(&steps);
            let repo_path = project.repo_path(&repo.name);
            let worktree_path = project.worktree_path(&repo.name, &request.slug);
            if project.fetch_before_create {
                steps[i].log.push("git fetch origin".into());
                if let Some(r) = git::fetch(&repo_path) {
                    if !r.ok() {
                        steps[i].log.push(format!("fetch failed, continuing: {}", r.stderr.trim()));
                    }
                }
            }
            let configured = if request.base_branch.trim().is_empty() { repo.base_branch.as_str() } else { request.base_branch.as_str() };
            let base = git::resolve_base(&repo_path, configured);
            match git::add_worktree(&repo_path, &worktree_path, &request.branch, &base) {
                Ok(outcome) => steps[i].log.push(match outcome {
                    git::AddOutcome::CreatedBranch { from } => format!("Created branch {} from {from}", request.branch),
                    git::AddOutcome::UsedLocalBranch => format!("Checked out existing local branch {}", request.branch),
                    git::AddOutcome::TrackedRemoteBranch => format!("Checked out origin/{}", request.branch),
                    git::AddOutcome::AlreadyExists => "Worktree already exists, reusing it".into(),
                }),
                Err(error) => {
                    steps[i].fail(error.to_string());
                    continue;
                }
            }
            steps[i].log.push(format!("→ {worktree_path}"));
            if project.copy_env_files {
                let copied = git::copy_env_files(&repo_path, &worktree_path);
                if !copied.is_empty() {
                    steps[i].log.push(format!("Copied {}", copied.join(", ")));
                }
            }
            let setup = repo.setup_command.trim();
            if !setup.is_empty() {
                steps[i].log.push(format!("$ {setup}"));
                match shell::login(setup, &worktree_path, 900) {
                    Ok(r) => {
                        let output = r.output();
                        let lines: Vec<&str> = output.lines().collect();
                        steps[i].log.extend(lines[lines.len().saturating_sub(15)..].iter().map(|l| l.to_string()));
                        if !r.ok() {
                            steps[i].status = StepStatus::Failed(format!("Setup command exited with {}", r.exit_code));
                            continue;
                        }
                    }
                    Err(error) => {
                        steps[i].fail(error.to_string());
                        continue;
                    }
                }
            }
            steps[i].status = StepStatus::Done;
        }

        // A creation that made no worktree leaves no pod behind: a record with no members is a
        // pod that is not there.
        if !record_existed && !steps.iter().any(|s| s.status == StepStatus::Done) {
            self.state.pods.retain(|r| !(r.project_id == project.id && r.slug == request.slug));
            self.save_quietly();
        }
        self.refresh();
        steps
    }

    fn upsert_record(&mut self, project: &Project, request: &PodRequest) {
        if let Some(record) = self.state.pods.iter_mut().find(|r| r.project_id == project.id && r.slug == request.slug) {
            if !request.name.is_empty() {
                record.name = request.name.clone();
            }
            record.branch = Some(request.branch.clone());
            for issue in &request.issues {
                if !record.issues.iter().any(|i| i.id == issue.id) {
                    record.issues.push(issue.clone());
                }
            }
        } else {
            let name = if request.name.trim().is_empty() { request.slug.as_str() } else { request.name.trim() };
            self.state.pods.push(PodRecord::new(project.id, &request.slug, name, &request.branch, request.issues.clone()));
        }
        self.save_quietly();
    }

    /// Deletes a pod: stops what runs in its folders (unless told not to), removes every
    /// worktree, optionally the branches, and forgets the pod when all of them went. What was
    /// removed stays removed when something else fails; the failures come back together.
    pub fn delete_pod(&mut self, slug: &str, delete_branches: bool, stop_running: bool) -> Result<Vec<String>, String> {
        let done = self.delete_pod_reporting(slug, delete_branches, stop_running)?;
        if done.errors.is_empty() {
            Ok(done.worktrees)
        } else {
            Err(done.errors.join("\n"))
        }
    }

    /// The same, saying which folders really went: what is deleted along with a pod (its
    /// agents' transcripts) is deleted only for a worktree that was removed.
    pub fn delete_pod_reporting(&mut self, slug: &str, delete_branches: bool, stop_running: bool) -> Result<PodDeletion, String> {
        let pod = self.pod(slug).cloned().ok_or_else(|| format!("no pod matching {slug}"))?;
        self.delete_pod_in(&pod, delete_branches, stop_running)
    }

    /// Deletes a pod of any project, selected or not.
    pub fn delete_pod_in(&mut self, pod: &Pod, delete_branches: bool, stop_running: bool) -> Result<PodDeletion, String> {
        let project =
            self.state.projects.iter().find(|p| p.id == pod.project_id).cloned().ok_or_else(|| "the pod's project is gone".to_string())?;
        let paths = pod.member_paths();
        let mut errors: Vec<String> = Vec::new();

        // Before the first folder goes: a process keeps running in a deleted folder.
        if stop_running {
            errors.extend(stopping::stop_running(&paths).failures);
        }
        let mut kept = false;
        let mut removed: Vec<String> = Vec::new();
        for member in &pod.members {
            let repo_path = project.repo_path(&member.repo_name);
            if let Err(error) = git::remove_worktree(&repo_path, &member.worktree.path, true) {
                errors.push(format!("{}: {error}", member.repo_name));
                kept = true;
                continue;
            }
            removed.push(member.worktree.path.clone());
            if delete_branches {
                if let Some(branch) = &member.worktree.branch {
                    if let Err(error) = git::delete_branch(&repo_path, branch) {
                        errors.push(format!("{}: branch not deleted ({error})", member.repo_name));
                    }
                }
            }
        }
        if !kept {
            self.state.pods.retain(|r| !(r.project_id == pod.project_id && r.slug == pod.slug));
        }
        self.save_quietly();
        self.refresh_project(pod.project_id);
        Ok(PodDeletion { worktrees: paths, removed, errors })
    }

    // MARK: Repositories

    /// Why a name cannot be used for a new repository, or `None` when it can.
    pub fn repo_name_problem(project: &Project, name: &str, adopting_files: bool) -> Option<String> {
        if name.is_empty() {
            return Some("Give the repository a name.".into());
        }
        if name.chars().count() > 100 {
            return Some("GitHub repository names are at most 100 characters.".into());
        }
        if project.repos.iter().any(|r| r.name.to_lowercase() == name.to_lowercase()) {
            return Some(format!("{} already has a repository called {name}.", project.name));
        }
        let path = project.root().join(name);
        if git::is_git_repo(&path) {
            return Some(format!("{} is already a git repository.", path.display()));
        }
        // An empty folder is fine to take over; one with files in it would all end up in the
        // first commit, which is never what "new repository" means.
        let has_files = std::fs::read_dir(&path).map(|mut items| items.next().is_some()).unwrap_or(false);
        if !adopting_files && has_files {
            return Some(format!("{} exists and is not empty.", path.display()));
        }
        None
    }

    /// Makes a repository in the selected project: a folder under git, a first commit (always —
    /// a pod branches from a commit), the project told about it, and a pod to work in. After
    /// the first commit a failing step never undoes what was done and never stops the rest.
    pub fn create_repo(&mut self, project_id: Uuid, request: &RepoRequest) -> RepoResult {
        self.create_repo_with(project_id, request, &|_, _, _, _| Err("GitHub is not reachable from here.".to_string()))
    }

    /// `create_repo`, with what makes the repository on GitHub when the request asks for one.
    pub fn create_repo_with(&mut self, project_id: Uuid, request: &RepoRequest, make_remote: MakeRemote) -> RepoResult {
        self.create_repo_logged(project_id, request, make_remote, &Log::silent())
    }

    /// `create_repo_with` as an operation: its steps written to `log` as they happen (the
    /// record's steps are this run's from the start), Abort honoured before each step and
    /// reaching the command under way. Aborting keeps what was done.
    pub fn create_repo_logged(&mut self, project_id: Uuid, request: &RepoRequest, make_remote: MakeRemote, log: &Log) -> RepoResult {
        shell::with_cancel(log.token(), || self.create_repo_steps(project_id, request, make_remote, log))
    }

    fn create_repo_steps(&mut self, project_id: Uuid, request: &RepoRequest, make_remote: MakeRemote, log: &Log) -> RepoResult {
        let Some(project) = self.state.projects.iter().find(|p| p.id == project_id).cloned() else {
            return RepoResult::default();
        };
        let name = request.name.clone();
        let path = project.repo_path(&name);
        let branch = request.branch.clone().filter(|b| !b.trim().is_empty()).unwrap_or_else(git::default_branch_name);
        let files = request.template.files(&name, &request.description);

        let mut titles = vec![
            format!("Create {name} and initialise git on {branch}"),
            if files.is_empty() {
                "Make an empty first commit".to_string()
            } else {
                format!("Write {} and make the first commit", files.iter().map(|f| f.0).collect::<Vec<_>>().join(", "))
            },
        ];
        let github_index = titles.len();
        if let Some(target) = &request.github {
            let visibility = if target.is_private { "private" } else { "public" };
            titles.push(format!("Create {}/{name} on GitHub ({visibility})", target.owner));
            titles.push(format!("Push {branch} and point origin/HEAD at it"));
        }
        let work_index = titles.len();
        titles.extend(Self::work_steps(&name, &project, request.pod.as_ref(), request.open));
        let mut run = Self::begin_steps(log, titles);
        let mut result = RepoResult { path: path.clone(), ..Default::default() };

        // 1. The folder, under git.
        if run.aborted(0) {
            return result.with(run);
        }
        run.status(0, StepStatus::Running);
        let made = match Self::repo_name_problem(&project, &name, request.adopt_existing_files) {
            Some(problem) => Err(problem),
            None => {
                run.log(0, &format!("git init -b {branch} → {path}"));
                git::init_repository(&path, &branch)
            }
        };
        if let Err(problem) = made {
            run.fail(0, &problem);
            run.skip(1, "Not reached: there is no repository.");
            return result.with(run);
        }
        run.status(0, StepStatus::Done);
        result.created = true;

        // 2. The first commit. A file already there is the folder's own and is kept.
        if run.aborted(1) {
            return result.with(run);
        }
        run.status(1, StepStatus::Running);
        for (file, text) in &files {
            let target = Path::new(&path).join(file);
            if target.exists() {
                run.log(1, &format!("Kept the {file} already there"));
            } else if let Err(error) = std::fs::write(&target, text) {
                run.log(1, &format!("{file} not written: {error}"));
            } else {
                run.log(1, &format!("Wrote {file}"));
            }
        }
        match git::commit_all(&path, "Initial commit", true) {
            Ok(()) => {
                run.log(1, &format!("Committed \"Initial commit\" on {branch}"));
                run.status(1, StepStatus::Done);
            }
            Err(error) => {
                run.fail(
                    1,
                    &format!(
                        "{error}\nThe repository is at {path} with no commit. Make one there (`git commit --allow-empty -m \"Initial commit\"`) before a pod can branch from it."
                    ),
                );
                run.skip(2, "Not reached: the repository has no first commit.");
                return result.with(run);
            }
        }

        // 3. GitHub.
        if let Some(target) = &request.github {
            if run.aborted(github_index) {
                return result.with(run);
            }
            result.html_url =
                Self::publish(&path, &name, &request.description, &branch, target, &mut run, github_index, github_index + 1, make_remote);
        }

        // 4 and 5. Into the project, then the pod; the window opens Cursor after.
        let (pod_slug, worktrees) =
            self.start_working(&project, &name, request.include_by_default, request.pod.as_ref(), &mut run, work_index);
        result.pod_slug = pod_slug;
        result.worktrees = worktrees;
        result.open_step = request.open.then(|| run.steps.len() - 1);
        result.with(run)
    }

    /// The run's steps, titled; the record shows them from the start.
    fn begin_steps(log: &Log, titles: Vec<String>) -> Steps {
        let steps: Vec<Step> = titles.into_iter().map(Step::new).collect();
        log.mirror(&steps);
        Steps::new(log.clone(), steps)
    }

    /// The steps every new repository ends in, however it came to be there: into the project,
    /// the pod, and Cursor when asked (which the window does: the engine has no Cursor).
    fn work_steps(repo: &str, project: &Project, pod: Option<&(String, String)>, open: bool) -> Vec<String> {
        let mut steps = vec![format!("Add {repo} to {}", project.name)];
        if let Some((pod_name, pod_branch)) = pod {
            steps.push(format!("Create the pod {pod_name} on {pod_branch}"));
        }
        if open {
            steps.push(if pod.is_some() { "Open the pod in Cursor".to_string() } else { "Open the main checkout in Cursor".to_string() });
        }
        steps
    }

    /// Into the project, then the pod to work in: `run`'s steps from `first`.
    fn start_working(
        &mut self,
        project: &Project,
        name: &str,
        include_by_default: bool,
        pod: Option<&(String, String)>,
        run: &mut Steps,
        first: usize,
    ) -> (Option<String>, Vec<String>) {
        if run.aborted(first) {
            return (None, Vec::new());
        }
        run.status(first, StepStatus::Running);
        if let Some(target) = self.state.projects.iter_mut().find(|p| p.id == project.id) {
            if target.repo(name).is_none() {
                target.repos.push(RepoConfig { include_by_default, ..RepoConfig::new(name) });
                target.repos.sort_by(|a, b| compare_names(&a.name, &b.name));
            }
        }
        self.save_quietly();
        self.refresh();
        run.log(first, &format!("{name} is one of {}'s repositories", project.name));
        if include_by_default {
            run.log(first, "Pre-selected for new pods");
        }
        run.status(first, StepStatus::Done);

        let Some((pod_name, pod_branch)) = pod else { return (None, Vec::new()) };
        if run.aborted(first + 1) {
            return (None, Vec::new());
        }
        run.status(first + 1, StepStatus::Running);
        let slug = naming::slug(pod_name);
        let pod_request = PodRequest {
            slug: slug.clone(),
            name: pod_name.clone(),
            branch: pod_branch.clone(),
            issues: Vec::new(),
            repos: vec![RepoConfig::new(name)],
            base_branch: String::new(),
        };
        let made = self.create_pod(project.id, &pod_request);
        if let Some(step) = made.first() {
            for line in &step.log {
                run.log(first + 1, line);
            }
            match &step.status {
                StepStatus::Failed(why) => {
                    let why = format!("{why} The repository is ready; New Pod makes one from it.");
                    run.status(first + 1, StepStatus::Failed(why));
                }
                other => run.status(first + 1, other.clone()),
            }
        }
        match self.pod(&slug) {
            Some(pod) if !pod.members.is_empty() => (Some(slug), pod.member_paths()),
            _ => (None, Vec::new()),
        }
    }

    /// Makes the repository on GitHub, points `origin` at it, pushes `branch` and points
    /// `origin/HEAD` at it: the GitHub half of a new repository, and all of Publish to GitHub.
    /// Answers the repository's page when GitHub made it. A failure keeps what was done and
    /// says what is left; the local repository is never touched beyond the remote and the push.
    #[allow(clippy::too_many_arguments)]
    fn publish(
        path: &str,
        name: &str,
        description: &str,
        branch: &str,
        target: &GitHubTarget,
        run: &mut Steps,
        create: usize,
        push: usize,
        make_remote: MakeRemote,
    ) -> Option<String> {
        run.status(create, StepStatus::Running);
        let owner = Owner { login: target.owner.clone(), is_organization: target.is_organization };
        let created = match make_remote(name, &owner, description, target.is_private) {
            Ok(created) => created,
            Err(error) => {
                run.fail(
                    create,
                    &format!(
                        "{error}\n{name} is a repository here, at {path}, with its commits; it is not on GitHub. Repositories → Publish to GitHub… tries again."
                    ),
                );
                run.status(push, StepStatus::Failed("Not reached: the repository is not on GitHub.".into()));
                return None;
            }
        };
        let visibility = if target.is_private { "Private" } else { "Public" };
        run.log(create, &format!("{visibility} repository {} → {}", created.full_name, created.html_url));
        run.status(create, StepStatus::Done);

        if run.aborted(push) {
            return Some(created.html_url);
        }
        run.status(push, StepStatus::Running);
        let url = if target.use_ssh { &created.ssh_url } else { &created.clone_url };
        if let Err(error) = git::add_remote(path, url) {
            run.fail(push, &error.to_string());
            return Some(created.html_url);
        }
        run.log(push, &format!("origin → {url}"));
        if let Err(error) = git::push(path, branch) {
            run.fail(
                push,
                &format!(
                    "{error}\nThe repository is on GitHub and origin points at it, but {branch} is not there yet. Once git can reach GitHub from a terminal, `git push -u origin {branch}` and `git remote set-head origin {branch}` in {path} finish the job."
                ),
            );
            return Some(created.html_url);
        }
        run.log(push, &format!("Pushed {branch}"));
        match git::set_remote_head(path, branch) {
            Ok(()) => {
                run.log(push, &format!("origin/HEAD → origin/{branch}"));
                run.status(push, StepStatus::Done);
            }
            Err(error) => run.fail(push, &format!("{error}\n`git remote set-head origin {branch}` in {path} sets it by hand.")),
        }
        Some(created.html_url)
    }

    /// Publishes a repository that has no `origin`: made on GitHub, pushed, `origin/HEAD` set.
    pub fn publish_repo(
        &mut self,
        project_id: Uuid,
        repo: &str,
        target: &GitHubTarget,
        description: &str,
        make_remote: MakeRemote,
    ) -> RepoResult {
        self.publish_repo_logged(project_id, repo, target, description, make_remote, &Log::silent())
    }

    /// `publish_repo` as an operation, as `create_repo_logged` is.
    pub fn publish_repo_logged(
        &mut self,
        project_id: Uuid,
        repo: &str,
        target: &GitHubTarget,
        description: &str,
        make_remote: MakeRemote,
        log: &Log,
    ) -> RepoResult {
        let Some(project) = self.state.projects.iter().find(|p| p.id == project_id).cloned() else {
            return RepoResult::default();
        };
        let path = project.repo_path(repo);
        let visibility = if target.is_private { "private" } else { "public" };
        let mut run = Self::begin_steps(
            log,
            vec![
                format!("Create {}/{repo} on GitHub ({visibility})", target.owner),
                "Push and point origin/HEAD at the branch".to_string(),
            ],
        );
        let mut result = RepoResult { path: path.clone(), created: true, ..Default::default() };
        if run.aborted(0) {
            return result.with(run);
        }
        // What publishing needs: no origin yet, a commit, a branch checked out.
        let refusal = if let Some(origin) = git::remote_url(&path) {
            Some(format!("{repo} already has origin ({origin}); nothing to publish."))
        } else if !git::has_commits(&path) {
            Some(format!(
                "{repo} has no commits yet; GitHub would get an empty repository and nothing could be pushed. Make a first commit, then publish."
            ))
        } else {
            None
        };
        let branch = git::current_branch(&path).filter(|b| b != "HEAD");
        match (refusal, branch) {
            (Some(reason), _) => {
                run.fail(0, &reason);
                run.status(1, StepStatus::Failed("Not reached.".into()));
            }
            (None, None) => {
                run.fail(0, &format!("{repo}'s main checkout is not on a branch (detached HEAD); check one out, then publish."));
                run.status(1, StepStatus::Failed("Not reached.".into()));
            }
            (None, Some(branch)) => {
                result.html_url = shell::with_cancel(log.token(), || {
                    Self::publish(&path, repo, description, &branch, target, &mut run, 0, 1, make_remote)
                });
                self.refresh();
            }
        }
        result.with(run)
    }

    /// Clones a repository from GitHub into the project and ends as a new one does: into the
    /// project, then a pod. `origin/HEAD` comes with the clone.
    pub fn clone_repo(&mut self, project_id: Uuid, request: &CloneRequest) -> RepoResult {
        self.clone_repo_logged(project_id, request, &Log::silent())
    }

    /// `clone_repo` as an operation: Abort kills the clone under way.
    pub fn clone_repo_logged(&mut self, project_id: Uuid, request: &CloneRequest, log: &Log) -> RepoResult {
        shell::with_cancel(log.token(), || self.clone_repo_steps(project_id, request, log))
    }

    fn clone_repo_steps(&mut self, project_id: Uuid, request: &CloneRequest, log: &Log) -> RepoResult {
        let Some(project) = self.state.projects.iter().find(|p| p.id == project_id).cloned() else {
            return RepoResult::default();
        };
        let path = project.repo_path(&request.folder);
        let url = if request.use_ssh { &request.remote.ssh_url } else { &request.remote.clone_url };
        let mut titles = vec![format!("Clone {} into {}", request.remote.full_name, project.name)];
        titles.extend(Self::work_steps(&request.folder, &project, request.pod.as_ref(), request.open));
        let mut run = Self::begin_steps(log, titles);
        let mut result = RepoResult { path: path.clone(), html_url: Some(request.remote.html_url.clone()), ..Default::default() };

        if run.aborted(0) {
            return result.with(run);
        }
        run.status(0, StepStatus::Running);
        let cloned = match Self::repo_name_problem(&project, &request.folder, false) {
            Some(problem) => Err(problem),
            None => {
                run.log(0, &format!("git clone {url} → {path}"));
                git::clone(url, &path).map_err(|e| e.to_string())
            }
        };
        if let Err(mut message) = cloned {
            if run.is_cancelled() {
                message = "Aborted while cloning.".to_string();
            }
            // git removes the folder of a clone that fails; say so when something is left.
            if crate::github::has_files(Path::new(&path)) {
                message += &format!("\nSomething was left at {path}; remove it before cloning again.");
            }
            run.fail(0, &message);
            run.skip(1, if run.is_cancelled() { "Aborted" } else { "Not reached: the repository was not cloned." });
            return result.with(run);
        }
        if let Some(head) = git::current_branch(&path) {
            run.log(0, &format!("On {head}"));
        }
        run.status(0, StepStatus::Done);
        result.created = true;

        let (pod_slug, worktrees) =
            self.start_working(&project, &request.folder, request.include_by_default, request.pod.as_ref(), &mut run, 1);
        result.pod_slug = pod_slug;
        result.worktrees = worktrees;
        result.open_step = request.open.then(|| run.steps.len() - 1);
        result.with(run)
    }

    /// Where each GitHub repository is already cloned, by its lower-cased "owner/name": the
    /// project, the folder and its path. Only projects that have been scanned are known.
    pub fn local_clones(&self) -> HashMap<String, Vec<(String, String, String)>> {
        let mut out: HashMap<String, Vec<(String, String, String)>> = HashMap::new();
        for project in &self.state.projects {
            let Some(scan) = self.scans.get(&project.id) else { continue };
            let mut remotes: Vec<(&String, &String)> = scan.remotes.iter().collect();
            remotes.sort();
            for (repo, url) in remotes {
                if let Some(slug) = crate::github::repo_slug(url) {
                    out.entry(slug.to_lowercase()).or_default().push((project.name.clone(), repo.clone(), project.repo_path(repo)));
                }
            }
        }
        out
    }
}

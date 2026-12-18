//! The engine: the state file in memory, the last scan of the selected project, and the slow
//! operations — making a pod, deleting one, making a repository — each reported step by step.
//!
//! One `Engine` is owned by one caller at a time (the server keeps it behind a lock), so
//! operations never interleave and every save is in order.

use crate::locks::{self, LockState};
use crate::models::{compare_names, IssueRef, PersistedState, Pod, PodRecord, Project, RepoConfig, WorktreeStatus};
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
    fn new(title: impl Into<String>) -> Step {
        Step { title: title.into(), status: StepStatus::Pending, log: Vec::new() }
    }

    fn fail(&mut self, message: impl Into<String>) {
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
}

#[derive(Debug, Clone, Default)]
pub struct RepoResult {
    pub path: String,
    pub steps: Vec<Step>,
    /// The repository exists (its folder is under git), whatever happened after.
    pub created: bool,
    pub pod_slug: Option<String>,
    pub worktrees: Vec<String>,
}

pub struct Engine {
    dir: PathBuf,
    pub state: PersistedState,
    scans: HashMap<Uuid, ScanResult>,
    statuses: HashMap<String, WorktreeStatus>,
    /// Who holds each worktree, by path: what its lock file said at the last scan.
    locks: HashMap<String, LockState>,
}

/// What deleting a pod did: its folders, the ones that were really removed, and what failed.
#[derive(Debug, Clone, Default)]
pub struct PodDeletion {
    pub worktrees: Vec<String>,
    pub removed: Vec<String>,
    pub errors: Vec<String>,
}

impl Engine {
    /// Opens the data folder. A state file that cannot be read is an error, never a fresh start.
    pub fn open(dir: &Path) -> Result<Engine, String> {
        // A restore left for this launch goes into place before anything is read.
        persistence::apply_pending_restore(dir);
        let state = persistence::load(dir)?;
        Ok(Engine { dir: dir.to_path_buf(), state, scans: HashMap::new(), statuses: HashMap::new(), locks: HashMap::new() })
    }

    pub fn save(&self) -> Result<(), String> {
        persistence::save(&self.dir, &self.state)
    }

    fn save_quietly(&self) {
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

    /// Selects the project named (by name or id, case ignored) when it is not the selected one.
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

    /// Rescans the selected project: repositories newly cloned into its root join it, and its
    /// pods are rebuilt from what git says. One click does all of it.
    pub fn refresh(&mut self) {
        let Some(id) = self.selected_project().map(|p| p.id) else { return };
        let Some(index) = self.state.projects.iter().position(|p| p.id == id) else { return };
        let suffix = self.state.projects[index].worktrees_suffix.clone();
        let root = self.state.projects[index].root().to_path_buf();
        // An unreadable root finds nothing and prunes nothing.
        if let Some(found) = git::discover_repos(&root, &suffix) {
            if self.state.projects[index].sync_repos(&found, true) {
                self.save_quietly();
            }
        }
        let result = scan::scan(&self.state.projects[index], &self.state.pods);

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

    pub fn status(&self, worktree_path: &str) -> Option<&WorktreeStatus> {
        self.statuses.get(worktree_path)
    }

    // MARK: Pods

    /// Makes a pod: a worktree per repository on one branch. Each repository is a step; one
    /// that fails does not stop the others. A creation that makes no worktree leaves no pod.
    pub fn create_pod(&mut self, project_id: Uuid, request: &PodRequest) -> Vec<Step> {
        let mut steps: Vec<Step> = request.repos.iter().map(|r| Step::new(r.name.clone())).collect();
        let Some(project) = self.state.projects.iter().find(|p| p.id == project_id).cloned() else {
            for step in &mut steps {
                step.fail("Not made: the project is gone.");
            }
            return steps;
        };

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
            steps[i].status = StepStatus::Running;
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
        self.refresh();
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
        let Some(project) = self.state.projects.iter().find(|p| p.id == project_id).cloned() else {
            return RepoResult::default();
        };
        let name = request.name.clone();
        let path = project.repo_path(&name);
        let branch = request.branch.clone().filter(|b| !b.trim().is_empty()).unwrap_or_else(git::default_branch_name);
        let files = request.template.files(&name, &request.description);

        let mut steps = vec![
            Step::new(format!("Create {name} and initialise git on {branch}")),
            Step::new(if files.is_empty() {
                "Make an empty first commit".to_string()
            } else {
                format!("Write {} and make the first commit", files.iter().map(|f| f.0).collect::<Vec<_>>().join(", "))
            }),
            Step::new(format!("Add {name} to {}", project.name)),
        ];
        if let Some((pod_name, pod_branch)) = &request.pod {
            steps.push(Step::new(format!("Create the pod {pod_name} on {pod_branch}")));
        }
        let mut result = RepoResult { path: path.clone(), ..Default::default() };
        let skip = |steps: &mut Vec<Step>, from: usize, reason: &str| {
            for step in steps.iter_mut().skip(from) {
                step.status = StepStatus::Failed(reason.to_string());
            }
        };

        // 1. The folder, under git.
        steps[0].status = StepStatus::Running;
        let made = match Self::repo_name_problem(&project, &name, request.adopt_existing_files) {
            Some(problem) => Err(problem),
            None => {
                steps[0].log.push(format!("git init -b {branch} → {path}"));
                git::init_repository(&path, &branch)
            }
        };
        if let Err(problem) = made {
            steps[0].fail(problem);
            skip(&mut steps, 1, "Not reached: there is no repository.");
            result.steps = steps;
            return result;
        }
        steps[0].status = StepStatus::Done;
        result.created = true;

        // 2. The first commit. A file already there is the folder's own and is kept.
        steps[1].status = StepStatus::Running;
        for (file, text) in &files {
            let target = Path::new(&path).join(file);
            if target.exists() {
                steps[1].log.push(format!("Kept the {file} already there"));
            } else if let Err(error) = std::fs::write(&target, text) {
                steps[1].log.push(format!("{file} not written: {error}"));
            } else {
                steps[1].log.push(format!("Wrote {file}"));
            }
        }
        match git::commit_all(&path, "Initial commit", true) {
            Ok(()) => {
                steps[1].log.push(format!("Committed \"Initial commit\" on {branch}"));
                steps[1].status = StepStatus::Done;
            }
            Err(error) => {
                steps[1].fail(format!(
                    "{error}\nThe repository is at {path} with no commit. Make one there (`git commit --allow-empty -m \"Initial commit\"`) before a pod can branch from it."
                ));
                skip(&mut steps, 2, "Not reached: the repository has no first commit.");
                result.steps = steps;
                return result;
            }
        }

        // 3. Into the project.
        steps[2].status = StepStatus::Running;
        if let Some(target) = self.state.projects.iter_mut().find(|p| p.id == project.id) {
            if target.repo(&name).is_none() {
                target.repos.push(RepoConfig { include_by_default: request.include_by_default, ..RepoConfig::new(&name) });
                target.repos.sort_by(|a, b| compare_names(&a.name, &b.name));
            }
        }
        self.save_quietly();
        self.refresh();
        steps[2].log.push(format!("{name} is one of {}'s repositories", project.name));
        steps[2].status = StepStatus::Done;

        // 4. The pod to work in.
        if let Some((pod_name, pod_branch)) = &request.pod {
            let slug = naming::slug(pod_name);
            let pod_request = PodRequest {
                slug: slug.clone(),
                name: pod_name.clone(),
                branch: pod_branch.clone(),
                issues: Vec::new(),
                repos: vec![RepoConfig::new(&name)],
                base_branch: String::new(),
            };
            let made = self.create_pod(project.id, &pod_request);
            if let Some(step) = made.first() {
                steps[3].log = step.log.clone();
                steps[3].status = step.status.clone();
            }
            if let Some(pod) = self.pod(&slug) {
                result.worktrees = pod.member_paths();
                result.pod_slug = Some(slug);
            }
        }
        result.steps = steps;
        result
    }
}

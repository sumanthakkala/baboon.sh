//! Everything an agent (the command line or an MCP client) can do, as tools over the engine.
//!
//! The tool list is `tools.json`: one definition for the socket, the command line and MCP.

use baboon_core::ax::Ax;
use baboon_core::engine::{CloneRequest, GitHubTarget, PodRequest, RepoRequest, RepoResult, RepoTemplate, Step, StepStatus};
use baboon_core::github::{self, GitHub, GitHubError, Owner, RemoteRepository};
use baboon_core::locks::LockState;
use baboon_core::models::{upper_uuid, IssueRef, Pod, Project, RepoConfig};
use baboon_core::operations::Log as OperationLog;
use baboon_core::panes::{Page, Target};
use baboon_core::process::Provider;
use baboon_core::secrets::{self, MemorySecrets, Secrets};
use baboon_core::sessions::{Host, Scanner, Session, SessionLogSet};
use baboon_core::spend::{PodSpend, SessionSpend, SpendShare};
use baboon_core::spinoffs::{Log, SpinoffScanner};
use baboon_core::terminals;
use baboon_core::tickets::{self, Jira, JiraAuth, JiraConfig, Linear};
use baboon_core::update;
use baboon_core::window::Window;
use baboon_core::windows::{Controller, Desktop, WindowInfo};
use baboon_core::{naming, Engine};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Instant;
use uuid::Uuid;

static TOOLS: LazyLock<Vec<Value>> = LazyLock::new(|| {
    let list: Value = serde_json::from_str(include_str!("../tools.json")).expect("tools.json is valid JSON");
    list.as_array().cloned().expect("tools.json is a list")
});

/// A command handed to a terminal app: which app, and the command itself when the app could
/// only be opened in the folder, for the clipboard.
#[derive(Debug, Clone, PartialEq)]
pub struct Launched {
    pub app: String,
    pub copy: Option<String>,
}

pub struct Api {
    pub engine: Engine,
    /// Reads the agents' own logs; its caches live as long as the server.
    pub scanner: Scanner,
    /// The sessions the last scan found, by worktree path, and when that was.
    sessions: HashMap<String, Vec<Session>>,
    /// The processes and ports the same scan found, by worktree path.
    activity: HashMap<String, baboon_core::process::WorktreeActivity>,
    scanned: Option<(Instant, Vec<String>)>,
    /// What agents did that the user has not seen yet: the marks, and what decides the next.
    pub attention: baboon_core::attention::Attention,
    /// The sessions on screen with the app in front, as the window last said: nothing is
    /// recorded about one being watched as it happens.
    pub watching: std::collections::HashSet<String>,
    /// What was recorded since the window last took them: a bell to sound, a row to unfold.
    pub alerts: Vec<baboon_core::attention::Alert>,
    /// Sessions a scan found under another id since the window last took these: each old id
    /// and the id its process goes by now.
    pub followed: Vec<(String, String)>,
    /// What the window shows: the tab strip, each tab's panes, the columns. Read from the state
    /// file the first time it is asked for and kept here after, since what runs (a conversation,
    /// a process) is not something the file brings back.
    window: Option<Window>,
    /// Counts the changes to `window` made here rather than by the window itself (the socket's
    /// `workbench.open`, a terminal closing, a session deleted): the window takes the engine's
    /// selection whenever this moves, and its own saves leave it alone.
    window_revision: u64,
    /// Reads the worktrees agents made for themselves out of their sessions' tool calls.
    spinoffs: SpinoffScanner,
    /// For each worktree in an open tab, the worktrees its agents made for themselves.
    pub spinoffs_found: HashMap<String, Vec<String>>,
    /// Where the trackers' credentials are kept: the keychain in the app, memory in tests.
    secrets: Box<dyn Secrets>,
    /// Linear's address; a test points it at a stand-in.
    pub linear_endpoint: String,
    /// The Linear key and the Jira token as last read, so a status call costs no keychain
    /// read. Read on first need and again on Refresh.
    credentials: Option<(Option<String>, Option<String>)>,
    /// GitHub's address; a test points it at a stand-in.
    pub github_api: String,
    /// Where GitHub's token comes from; the `gh` CLI is asked only when the app says so.
    pub github_access: github::Access,
    /// The token pasted in Settings, as last read from the keychain.
    github_stored: Option<Option<String>>,
    /// The terminal apps to offer in place of the ones installed: a test's made-up list.
    pub terminals: Option<Vec<terminals::TerminalApp>>,
    /// Whether a command is really handed to a terminal app; only the app itself says so.
    pub launches_commands: bool,
    /// There is a window, and it restarts the app once an update is installed: it may have
    /// unsaved files to ask about. With none, the install restarts it.
    pub window_restarts: bool,
    /// What was handed to a terminal app, or would have been: the command, the folder, the app.
    pub launched: Vec<(String, String, String)>,
    /// Cursor and its windows; `None` where the desktop is left alone.
    cursor: Option<Controller<Ax>>,
    windows_read: Option<Instant>,
    /// What the last check for a newer release found.
    updates: update::Updates,
    /// Where this app's releases are; a test names another repository.
    pub updater: update::Updater,
    /// The terminals the app hosts and the agents in them. A test starts bare shells in them.
    pub hosting: baboon_core::hosting::Hosting,
}

type Args = Map<String, Value>;

/// The terminal apps installed, best first, and the bundle id of the default among them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TerminalChoices {
    pub apps: Vec<terminals::TerminalApp>,
    pub default: Option<String>,
}

/// Which ticket trackers can be asked, and the Jira site as the settings keep it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrackerStatus {
    pub linear: bool,
    pub jira: bool,
    pub jira_config: JiraConfig,
}

/// What to do with the windows Cursor has on some folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowsMove {
    Front,
    Minimize,
    Restore,
    Close,
}

/// One row of the Pull Requests page.
#[derive(Debug, Clone, PartialEq)]
pub struct PullRow {
    pub entry: baboon_core::board::Entry,
    /// Where it stands with you, or that it is reviewed again on new commits.
    pub tag: Option<String>,
    /// Asked of you, and no review started from here since.
    pub unseen: bool,
    /// A loop reviews this again on new commits.
    pub looping: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PaletteExtras {
    pub recents: Vec<String>,
    pub providers: Vec<(String, String)>,
    pub terminal_name: Option<String>,
}

/// What the Review sheet opens with.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewOffer {
    pub entry: baboon_core::board::Entry,
    /// Why no review can start, when none can.
    pub unavailable: Option<String>,
    /// The folder the review would be in, and what kind of place that is.
    pub place: Option<(String, baboon_core::board::PlaceKind)>,
    /// The loop already reviewing this pull request, while it is at it.
    pub looping: Option<baboon_core::review_settings::Loop>,
    /// The skills chosen, most recent first, then the rest found on this Mac.
    pub skills: Vec<baboon_core::skills::Skill>,
    pub last_agent: Option<String>,
    pub last_skill: Option<String>,
    pub reviewer: baboon_core::reviews::ReviewerAction,
    pub keep_going: bool,
    pub delete_pod_when_done: bool,
    /// The standing instructions a review's first message can end with.
    pub add_ons: Vec<baboon_core::review_settings::AddOn>,
    /// What a new review pod is called unless the sheet names it.
    pub pod_name: String,
}

/// The Pull Requests page, as a value.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PullBoard {
    pub bands: Vec<(baboon_core::board::Group, Vec<PullRow>)>,
    pub mode: baboon_core::review_settings::Mode,
    pub viewer: String,
    /// The branches' pull requests could not be read.
    pub error: Option<String>,
    /// Authors, reviewers and review requests could not be read.
    pub queue_error: Option<String>,
    /// Repositories the last read of the queue left out.
    pub unread: Vec<String>,
    pub open_here: usize,
    pub open_all: usize,
    /// Every project, with how many of its pull requests are open: the sidebar's scope rows.
    pub open_by_project: Vec<(uuid::Uuid, String, usize)>,
    pub asks: usize,
    pub unseen: usize,
    pub authors: Vec<String>,
    pub reviewers: Vec<String>,
    /// The skills of the Review menu, the last one used first.
    pub skills: Vec<baboon_core::skills::Skill>,
    /// What starting a review does to the reviewers on GitHub.
    pub reviewer: baboon_core::reviews::ReviewerAction,
}

/// Everything one read of the pull requests needs, taken from the engine in one go.
#[derive(Debug, Clone)]
pub struct PullReader {
    pub github: GitHub,
    pub targets: Vec<github::RepoBranch>,
    pub by_target: std::collections::HashMap<github::RepoBranch, Vec<String>>,
    pub asked: std::collections::HashSet<String>,
    pub repos: Vec<String>,
    pub watching: Vec<String>,
}

/// What a read came back with: the branches' pull requests and the review queue, each on its
/// own, so one failing does not cost the other.
pub struct PullRead {
    pub lists: Result<std::collections::HashMap<github::RepoBranch, Vec<github::PullRequest>>, GitHubError>,
    pub queue: Result<baboon_core::reviews::ReviewQueue, GitHubError>,
}

impl PullReader {
    /// Asks GitHub. Waits on the network: call it off the window's thread and the engine's.
    pub fn read(&self) -> PullRead {
        PullRead {
            lists: self.github.pull_requests(&self.targets),
            queue: self.github.review_queue(&self.repos, &self.watching, std::time::Duration::from_secs(2)),
        }
    }
}

/// The Git Ops page's deploys, as a value.
#[derive(Debug, Clone, Default)]
pub struct DeployBoard {
    /// Repository name and its GitHub slug, in the page's order.
    pub repos: Vec<(String, String)>,
    pub states: std::collections::HashMap<String, baboon_core::deployments::RepoDeployState>,
    pub errors: std::collections::HashMap<String, String>,
}

/// What the delete sheet lists before anything goes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeletePreview {
    pub running: Vec<baboon_core::stopping::RunningThing>,
    /// The session logs written in the pod's own worktrees, and their size.
    pub logs: usize,
    pub log_bytes: u64,
    /// The pods spun off from this one: slug and name.
    pub nested: Vec<(String, String)>,
    /// The worktrees another agent holds a lock on, each with the tool holding it.
    pub held: Vec<String>,
}

fn text<'a>(args: &'a Args, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty())
}

fn flag(args: &Args, key: &str, default: bool) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(default)
}

impl Api {
    /// With a scanner that reads this user's logs and remembers nothing between launches.
    pub fn new(engine: Engine) -> Api {
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
        Api::with_scanner(engine, Scanner::new(home, None))
    }

    pub fn with_scanner(engine: Engine, scanner: Scanner) -> Api {
        Api {
            engine,
            scanner,
            sessions: HashMap::new(),
            activity: HashMap::new(),
            scanned: None,
            launches_commands: false,
            window_restarts: false,
            launched: Vec::new(),
            attention: Default::default(),
            watching: Default::default(),
            alerts: Vec::new(),
            followed: Vec::new(),
            window: None,
            window_revision: 0,
            spinoffs: SpinoffScanner::new(),
            spinoffs_found: HashMap::new(),
            secrets: Box::new(MemorySecrets::default()),
            linear_endpoint: tickets::LINEAR_ENDPOINT.into(),
            credentials: None,
            github_api: github::API_BASE.into(),
            github_access: github::Access::default(),
            github_stored: None,
            terminals: None,
            cursor: None,
            windows_read: None,
            updates: update::Updates::default(),
            updater: update::Updater::default(),
            hosting: baboon_core::hosting::Hosting::default(),
        }
    }

    /// The same API driving Cursor's windows on this desktop. Without it — as in a test — no
    /// window is looked at, opened or moved.
    pub fn with_desktop(mut self) -> Api {
        self.cursor = Some(Controller::new(Ax, &self.engine.cursor_settings().app_path));
        self
    }

    // MARK: Cursor's windows

    /// The controller, as Settings has Cursor now.
    fn cursor(&mut self) -> Result<&mut Controller<Ax>, String> {
        let settings = self.engine.cursor_settings();
        let cursor = self.cursor.as_mut().ok_or("this server does not drive Cursor's windows")?;
        cursor.app_path = settings.app_path;
        cursor.window_size = settings.window_size;
        cursor.terminal_window_size = settings.terminal_window_size;
        cursor.terminal_bundle_ids = terminals::installed().into_iter().map(|app| app.bundle_id).collect();
        Ok(cursor)
    }

    /// Looks at the windows again, at most every two seconds unless forced: the round-trips
    /// wait on Cursor, which can take its time.
    fn refresh_windows(&mut self, force: bool) {
        if !force && self.windows_read.is_some_and(|at| at.elapsed().as_secs_f64() < 2.0) {
            return;
        }
        let Ok(cursor) = self.cursor() else { return };
        let trusted = cursor.desktop.trusted();
        let windows: Vec<WindowInfo> = cursor.windows().into_iter().map(|w| w.info).collect();
        self.engine.note_windows(trusted, &windows);
        self.windows_read = Some(Instant::now());
    }

    /// What is known about updates: the last check, the release waiting, an install's phase.
    pub fn updates(&self) -> &update::Updates {
        &self.updates
    }

    /// Asks GitHub for the latest release and keeps the answer. One request, made here.
    pub fn check_for_updates(&mut self) {
        let (github, updater) = (self.github_for_releases(), self.updater.clone());
        self.updates.check(baboon_ipc::VERSION, baboon_core::time::now_seconds(), || updater.latest_release(&github));
    }

    /// The app's releases are public: a token is used when there is one, and none is needed.
    fn github_for_releases(&mut self) -> GitHub {
        self.github().unwrap_or_else(|_| GitHub::new(&self.github_api, ""))
    }

    /// The banner about the release waiting was closed; a different release brings it back.
    pub fn dismiss_update_banner(&mut self) {
        self.updates.banner_dismissed = true;
    }

    /// Starts installing the release waiting, on a thread of its own: the app restarts at the
    /// end, and whoever asked must hear back first. Refused when this copy is not an app
    /// bundle — a build run from a terminal, a test — so nothing is ever installed over those.
    pub fn install_update(&mut self) -> Result<(), String> {
        if let Some(refusal) = self.updates.refusal() {
            return Err(refusal);
        }
        let target = std::env::current_exe().ok().and_then(|exe| update::bundle_of(&exe));
        let target = target.ok_or("This copy is not an app bundle, so there is nothing to install an update over.")?;
        let (github, updater, phase) = (self.github_for_releases(), self.updater.clone(), self.updates.phase.clone());
        let Some(release) = self.updates.available.clone() else { return Err("No update available.".into()) };
        // Before the thread has started: whoever asks next must not read an earlier failure.
        *phase.lock().unwrap() = update::Phase::Downloading(0.0);
        let window_restarts = self.window_restarts;
        std::thread::spawn(move || {
            let installed = update::Updates::install(&phase, &release, &updater, &github, &target).is_ok();
            if installed && !window_restarts && update::relaunch(&target).is_ok() {
                std::process::exit(0);
            }
        });
        Ok(())
    }

    fn update_json(&self) -> Value {
        let date = |at: Option<f64>| at.map(|at| baboon_core::time::from_unix(at as i64));
        json!({
            "current": baboon_ipc::VERSION,
            "status": self.updates.status.clone().unwrap_or_default(),
            "problem": match self.updates.phase() {
                update::Phase::Failed(problem) => Some(problem),
                _ => None,
            },
            "checkedAt": date(self.updates.last_check),
            "available": self.updates.available.as_ref().map(|r| json!({
                "tag": r.tag, "version": r.version, "name": r.name, "notes": r.notes,
                "publishedAt": date(r.published_at), "url": r.html_url,
            })),
        })
    }

    fn windows_json(&self, slug: &str) -> Value {
        let state = self.engine.pod(slug).and_then(|pod| self.engine.window_state_of(pod)).unwrap_or_default();
        json!({ "pod": slug, "windows": { "open": state.open, "minimized": state.minimized }, "accessibility": self.engine.accessibility_trusted })
    }

    /// Opens folders in Cursor for an operation that asked to; what could not be done comes
    /// back as a warning, since the operation itself is already done.
    fn open_when_asked(&mut self, folders: &[String]) -> Option<String> {
        let open_terminal = self.engine.cursor_settings().open_terminal_on_launch;
        let outcome = self.cursor().and_then(|cursor| cursor.open_all(folders, open_terminal));
        self.refresh_windows(true);
        outcome.err().map(|error| format!("not opened in Cursor: {error}"))
    }

    /// One of the pod window tools: the pod's folders handed to `act`, then a fresh look.
    fn pod_windows(
        &mut self,
        args: &Args,
        settle: u64,
        act: impl FnOnce(&mut Controller<Ax>, &[String], bool) -> Result<(), String>,
    ) -> Result<Value, String> {
        let pod = self.require_pod(args)?;
        let (slug, paths) = (pod.slug.clone(), pod.member_paths());
        let open_terminal = self.engine.cursor_settings().open_terminal_on_launch;
        act(self.cursor()?, &paths, open_terminal)?;
        if settle > 0 {
            std::thread::sleep(std::time::Duration::from_millis(settle));
        }
        self.refresh_windows(true);
        Ok(self.windows_json(&slug))
    }

    /// The same API reading its credentials from `secrets` (the app hands it the keychain).
    pub fn with_secrets(mut self, secrets: Box<dyn Secrets>) -> Api {
        self.secrets = secrets;
        self.credentials = None;
        self.github_stored = None;
        self
    }

    // MARK: GitHub

    fn github_stored(&mut self) -> Option<String> {
        if self.github_stored.is_none() {
            self.github_stored = Some(self.secrets.get(secrets::GITHUB_ACCOUNT).filter(|t| !t.trim().is_empty()));
        }
        self.github_stored.clone().flatten()
    }

    /// A client with the token in use, or what to do about there being none.
    fn github(&mut self) -> Result<GitHub, String> {
        let stored = self.github_stored();
        match self.github_access.token(stored.as_deref()) {
            Some(token) => Ok(GitHub::new(&self.github_api, &token)),
            None => Err(self.github_access.auth_hint(stored.as_deref())),
        }
    }

    /// Where the GitHub token in use comes from, in words ("none" when there is none), and
    /// why there is none when that is known. `fresh` looks for the CLI's sign-in again.
    pub fn github_status(&mut self, fresh: bool) -> (String, Option<String>) {
        if fresh {
            self.github_access.forget();
            self.github_stored = None;
        }
        let stored = self.github_stored();
        let source = self.github_access.token_source(stored.as_deref());
        let problem = (source == "none").then(|| {
            self.github_access.problem(stored.as_deref()).map(github::Problem::explanation).unwrap_or_else(|| "No token was found.".into())
        });
        (source, problem)
    }

    /// Keeps a GitHub token in the keychain; an empty one removes the stored token, and the
    /// gh CLI's sign-in is used again.
    pub fn set_github_token(&mut self, token: &str) -> Result<(), String> {
        let token = token.trim();
        if token.is_empty() {
            self.secrets.delete(secrets::GITHUB_ACCOUNT);
        } else {
            self.secrets.set(token, secrets::GITHUB_ACCOUNT)?;
        }
        self.github_stored = None;
        Ok(())
    }

    /// A failure in words; a refused token is forgotten and comes with how to sign in.
    fn github_failure(&mut self, error: GitHubError) -> String {
        if !error.unauthorized {
            return error.message;
        }
        self.github_access.forget();
        let stored = self.github_stored();
        format!("GitHub rejected the token. {}", self.github_access.auth_hint(stored.as_deref()))
    }

    /// Who the signed-in account can make a repository under: itself, then its organizations.
    pub fn github_owners(&mut self) -> Result<Vec<Owner>, String> {
        let client = self.github()?;
        client.owners().map_err(|e| self.github_failure(e))
    }

    fn github_repositories(&mut self) -> Result<Vec<RemoteRepository>, String> {
        let client = self.github()?;
        client.repositories(10).map_err(|e| self.github_failure(e))
    }

    fn github_repository(&mut self, full_name: &str) -> Result<RemoteRepository, String> {
        let client = self.github()?;
        client.repository(full_name).map_err(|e| self.github_failure(e))
    }

    fn list_github_repos(&mut self, args: &Args) -> Result<Value, String> {
        let repos = self.github_repositories().map_err(|e| format!("GitHub: {e}"))?;
        let query = text(args, "query").unwrap_or("").to_lowercase();
        let words: Vec<&str> = query.split(' ').filter(|w| !w.is_empty()).collect();
        let owner = text(args, "owner").map(str::to_lowercase);
        let (forks, archived) = (flag(args, "include_forks", false), flag(args, "include_archived", false));
        let limit = args.get("limit").and_then(Value::as_i64).unwrap_or(50).max(1) as usize;
        let clones = self.engine.local_clones();
        let listed = repos
            .iter()
            .filter(|repo| {
                if owner.as_ref().is_some_and(|owner| repo.owner.to_lowercase() != *owner)
                    || (repo.is_fork && !forks)
                    || (repo.is_archived && !archived)
                {
                    return false;
                }
                let text = format!("{} {} {}", repo.full_name, repo.description, repo.language.as_deref().unwrap_or("")).to_lowercase();
                words.iter().all(|word| text.contains(word))
            })
            .take(limit)
            .map(|repo| {
                let cloned: Vec<Value> = clones
                    .get(&repo.id())
                    .map(|places| {
                        places.iter().map(|(project, folder, path)| json!({ "project": project, "folder": folder, "path": path })).collect()
                    })
                    .unwrap_or_default();
                json!({
                    "repo": repo.full_name, "description": repo.description, "private": repo.is_private, "fork": repo.is_fork,
                    "archived": repo.is_archived, "language": repo.language, "default_branch": repo.default_branch,
                    "pushed_at": repo.pushed_at, "url": repo.html_url, "cloned": cloned,
                })
            })
            .collect();
        Ok(Value::Array(listed))
    }

    fn clone_repo(&mut self, args: &Args) -> Result<Value, String> {
        self.clone_repo_logged(args, &OperationLog::silent())
    }

    /// `clone_repo` as the window's operation: its steps in `log`'s record as they go, Abort
    /// killing the clone under way. The caller finishes the log.
    pub fn clone_repo_logged(&mut self, args: &Args, log: &OperationLog) -> Result<Value, String> {
        self.engine.select_project_if_needed(text(args, "project"))?;
        let project = self.engine.selected_project().cloned().ok_or("no project configured in Baboon.sh")?;
        let full_name = text(args, "repo").and_then(github::full_name_from_input).ok_or("repo must be owner/name or a GitHub URL")?;
        let remote = self.github_repository(&full_name)?;
        let folder = naming::sanitize_repo_name(text(args, "folder").unwrap_or(&remote.name));
        if let Some(problem) = Engine::repo_name_problem(&project, &folder, false) {
            return Err(problem);
        }
        let request = CloneRequest {
            remote,
            folder: folder.clone(),
            use_ssh: flag(args, "ssh", false),
            include_by_default: flag(args, "include_by_default", false),
            pod: Self::pod_plan(args)?,
            open: flag(args, "open", false),
        };
        let mut result = self.engine.clone_repo_logged(project.id, &request, log);
        let warnings: Vec<String> = self.finish_repo(&mut result, project.id, request.pod.is_some(), log).into_iter().collect();
        let mut answer = self.repo_answer(&result, &folder);
        if !warnings.is_empty() {
            answer["warnings"] = json!(warnings);
        }
        Ok(answer)
    }

    /// What every repository operation does once the engine is through: the step that opens
    /// Cursor (the engine has none), the pod for the record to offer, and the page on GitHub
    /// offered when there is no pod. A Cursor that could not be reached is answered as a
    /// warning too.
    fn finish_repo(&mut self, result: &mut RepoResult, project: Uuid, wanted_pod: bool, log: &OperationLog) -> Option<String> {
        if let Some(slug) = &result.pod_slug {
            log.set_pod(project, slug);
        } else if let Some(url) = &result.html_url {
            log.offer(baboon_core::operations::FinishAction {
                title: "Open on GitHub".into(),
                help: "The repository's page on GitHub".into(),
                action: format!("open:{url}"),
            });
        }
        let index = result.open_step?;
        let set = |result: &mut RepoResult, status: StepStatus| {
            result.steps[index].status = status.clone();
            log.step(index, status);
        };
        if result.steps[index].status != StepStatus::Pending {
            return None;
        }
        if log.is_cancelled() {
            set(result, StepStatus::Failed("Aborted".into()));
            return None;
        }
        if !result.created || (wanted_pod && result.pod_slug.is_none()) {
            set(result, StepStatus::Failed(if result.created { "Not opened: there is no pod." } else { "Not reached." }.into()));
            return None;
        }
        set(result, StepStatus::Running);
        let folders = if result.worktrees.is_empty() { vec![result.path.clone()] } else { result.worktrees.clone() };
        match self.open_when_asked(&folders) {
            Some(warning) => {
                set(result, StepStatus::Failed(warning.clone()));
                Some(warning)
            }
            None => {
                set(result, StepStatus::Done);
                None
            }
        }
    }

    /// What `create_repo` and `clone_repo` answer: the steps as they went, and the pod.
    fn repo_answer(&self, result: &RepoResult, repo: &str) -> Value {
        let mut answer = json!({
            "repo": repo, "path": result.path, "created": result.created,
            // Cursor out of reach is said on its step and as a warning; the repository and
            // its pod are no less made for it.
            "failed": result.steps.iter().enumerate().any(|(i, step)| step.is_failed() && Some(i) != result.open_step),
            "github_url": result.html_url,
            "steps": result.steps.iter().map(|s| {
                let (status, error) = s.status.words();
                json!({ "step": s.title, "status": status, "error": error, "log": s.log })
            }).collect::<Vec<_>>(),
            "pod": null,
        });
        if let Some(pod) = result.pod_slug.as_deref().and_then(|slug| self.engine.pod(slug)) {
            answer["pod"] = self.pod_json(pod);
            answer["worktrees"] = json!(result.worktrees);
        }
        answer
    }

    // MARK: Ticket trackers

    fn credentials(&mut self) -> (Option<String>, Option<String>) {
        if self.credentials.is_none() {
            self.credentials = Some((self.secrets.get(secrets::LINEAR_ACCOUNT), self.secrets.get(secrets::JIRA_ACCOUNT)));
        }
        self.credentials.clone().unwrap_or_default()
    }

    fn linear(&mut self) -> Linear {
        Linear { endpoint: self.linear_endpoint.clone(), api_key: self.credentials().0 }
    }

    fn jira(&mut self) -> Jira {
        let config = JiraConfig::from_settings(self.engine.state.extra.get("settings"));
        Jira::new(config, self.credentials().1)
    }

    fn installed_terminals(&self) -> Vec<terminals::TerminalApp> {
        self.terminals.clone().unwrap_or_else(terminals::installed)
    }

    /// The terminal apps a folder can be opened in, and which of them is the default.
    pub fn terminal_choices(&mut self) -> TerminalChoices {
        let apps = self.installed_terminals();
        let default = self.engine.default_terminal(&apps).map(|app| app.bundle_id);
        TerminalChoices { apps, default }
    }

    /// A window of the terminal app in each folder; `make_default` keeps the app as the one
    /// to use from now on. The app's name, for saying what was done.
    pub fn open_terminals(&mut self, paths: &[String], bundle_id: &str, make_default: bool) -> Result<String, String> {
        let app =
            self.installed_terminals().into_iter().find(|app| app.bundle_id == bundle_id).ok_or("That terminal is no longer installed.")?;
        if make_default {
            self.engine.set_default_terminal(Some(&app));
        }
        if let Ok(cursor) = self.cursor() {
            cursor.open_terminal_group(paths, &app);
            self.refresh_windows(true);
        }
        Ok(app.name)
    }

    /// Keeps a terminal app as the one to use from now on.
    pub fn keep_default_terminal(&mut self, bundle_id: &str) {
        if let Some(app) = self.installed_terminals().into_iter().find(|app| app.bundle_id == bundle_id) {
            self.engine.set_default_terminal(Some(&app));
        }
    }

    /// Whether each tracker has what it needs to be asked, and the Jira site as kept.
    pub fn tracker_status(&mut self) -> TrackerStatus {
        TrackerStatus {
            linear: self.linear().is_configured(),
            jira: self.jira().is_configured(),
            jira_config: JiraConfig::from_settings(self.engine.state.extra.get("settings")),
        }
    }

    /// Asks Linear who the stored key belongs to.
    pub fn verify_linear(&mut self) -> Result<String, String> {
        self.linear().viewer().map(|viewer| viewer.name).map_err(|error| error.message)
    }

    /// Keeps a Linear key, once Linear has said whose it is; an empty one disconnects. A key
    /// that fails is never stored, and the one before it stays.
    pub fn set_linear_key(&mut self, key: &str) -> Result<Option<String>, String> {
        let key = key.trim();
        if key.is_empty() {
            self.secrets.delete(secrets::LINEAR_ACCOUNT);
            self.credentials = None;
            return Ok(None);
        }
        let asked = Linear { endpoint: self.linear_endpoint.clone(), api_key: Some(key.to_string()) };
        let viewer = asked.viewer().map_err(|error| error.message)?;
        self.secrets.set(key, secrets::LINEAR_ACCOUNT)?;
        self.credentials = None;
        self.reset_ticket_lookups();
        Ok(Some(viewer.name))
    }

    /// Asks the Jira site who the stored token belongs to.
    pub fn verify_jira(&mut self) -> Result<String, String> {
        self.jira().myself().map(|viewer| viewer.display_name).map_err(|error| error.message)
    }

    /// Keeps a Jira site and its token, once the site has said whose they are. An empty token
    /// means the stored one, with the site or the sign-in changed. Nothing is kept on a failure.
    pub fn set_jira(&mut self, raw: &JiraConfig, token: &str) -> Result<String, String> {
        let base = tickets::normalize_base_url(&raw.base_url).ok_or("Enter the site's address, like https://your-team.atlassian.net.")?;
        let config = JiraConfig::new(&base, raw.auth, raw.email.trim());
        if config.auth == JiraAuth::Cloud && config.email.is_empty() {
            return Err("Jira Cloud signs in with the account's email beside the API token; enter the email.".into());
        }
        let token = match token.trim() {
            "" => self.credentials().1,
            typed => Some(typed.to_string()),
        }
        .filter(|token| !token.is_empty())
        .ok_or_else(|| format!("Paste {}.", if config.auth == JiraAuth::Cloud { "an API token" } else { "a personal access token" }))?;
        let viewer = Jira::new(config.clone(), Some(token.clone())).myself().map_err(|error| error.message)?;
        self.secrets.set(&token, secrets::JIRA_ACCOUNT)?;
        self.credentials = None;
        self.reset_ticket_lookups();
        let auth = if config.auth == JiraAuth::Server { "server" } else { "cloud" };
        self.engine.set_setting(&["jira"], json!({ "baseURL": config.base_url, "auth": auth, "email": config.email }));
        Ok(viewer.display_name)
    }

    /// Forgets the Jira token. The site stays, for the next one.
    pub fn disconnect_jira(&mut self) {
        self.secrets.delete(secrets::JIRA_ACCOUNT);
        self.credentials = None;
    }

    /// A tracker's tickets: the caller's open ones for an empty query, else a search (an
    /// identifier finds that one ticket).
    pub fn tickets(&mut self, tracker: &str, query: &str) -> Result<Vec<IssueRef>, String> {
        let query = query.trim();
        let found = if tracker == "jira" {
            let jira = self.jira();
            if !jira.is_configured() {
                return Err("Jira is not connected in Baboon.sh (Settings → Linear & Jira)".into());
            }
            if query.is_empty() {
                jira.my_open_issues(50)
            } else {
                jira.search(query, 25)
            }
        } else {
            let linear = self.linear();
            if !linear.is_configured() {
                return Err("Linear is not connected in Baboon.sh (Settings → Linear & Jira)".into());
            }
            if query.is_empty() {
                linear.my_active_issues(50)
            } else {
                linear.search(query, 25)
            }
        };
        found.map_err(|error| error.message)
    }

    /// One ticket by identifier from whichever connected tracker has it, Linear first. A
    /// tracker that cannot be reached counts as not having it. Also the trackers asked.
    fn ticket(&mut self, identifier: &str) -> (Option<IssueRef>, Vec<&'static str>) {
        let (linear, jira) = (self.linear(), self.jira());
        let mut asked = Vec::new();
        if linear.is_configured() {
            asked.push("Linear");
            if let Ok(Some(issue)) = linear.issue_by_identifier(identifier) {
                return (Some(issue), asked);
            }
        }
        if jira.is_configured() {
            asked.push("Jira");
            if let Ok(Some(issue)) = jira.issue(identifier) {
                return (Some(issue), asked);
            }
        }
        (None, asked)
    }

    /// The agents whose logs are read: every one, unless switched off in Settings.
    /// Removes one worktree as an operation: what runs there stops, its Cursor windows close
    /// when this server drives them, the folder goes.
    pub fn delete_worktree(
        &mut self,
        worktree: &baboon_core::models::Worktree,
        delete_branch: bool,
        log: &baboon_core::operations::Log,
    ) -> Result<(), String> {
        // The controller takes Settings as they are now.
        let _ = self.cursor();
        let Api { engine, cursor, .. } = self;
        let done = engine.delete_worktree(worktree, delete_branch, log, &mut |path| {
            if let Some(cursor) = cursor.as_mut() {
                cursor.close_all(&[path.to_string()]);
            }
        });
        self.refresh_activity(true);
        done
    }

    // MARK: Deploys

    /// The Git Ops page's repositories (those with a GitHub origin, pinned first) and what is
    /// known of each one's deploys.
    pub fn deploy_board(&self) -> DeployBoard {
        let repos = self
            .engine
            .git_ops_repo_names()
            .into_iter()
            .filter_map(|name| Some((self.engine.github_slug(&name)?, name)))
            .map(|(slug, name)| (name, slug))
            .collect();
        DeployBoard { repos, states: self.engine.deploys.states.clone(), errors: self.engine.deploys.errors.clone() }
    }

    /// What reading one repository's deploys takes: its slug and a client, or why there is no
    /// client. The read itself waits on GitHub and is made off this thread
    /// (`deployments::repo_state`), its answer handed to `take_deployments`.
    pub fn deploy_reader(&mut self, repo_name: &str) -> Option<(String, Result<GitHub, String>)> {
        let slug = self.engine.github_slug(repo_name)?;
        Some((slug, self.github()))
    }

    pub fn take_deployments(&mut self, slug: &str, read: Result<baboon_core::deployments::RepoDeployState, GitHubError>) {
        let read = read.map_err(|error| self.github_failure(error));
        self.engine.take_deployments(slug, read, baboon_core::time::now_seconds());
    }

    /// Dispatches one deploy workflow on the repository's default branch.
    pub fn deploy(&mut self, repo_name: &str, app: &str, env: baboon_core::deployments::Env) -> Result<(), String> {
        let github = self.github();
        self.engine.deploy(&github, repo_name, app, env, baboon_core::time::now_seconds())
    }

    // MARK: Pull requests

    /// The Pull Requests page as a value: the bands of the chosen mode under the filters, and
    /// what its head and the sidebar count.
    pub fn pull_board(&self, scope: baboon_core::board::Scope, author: Option<&str>, reviewer: Option<&str>) -> PullBoard {
        use baboon_core::board::Scope;
        let engine = &self.engine;
        let mode = engine.review_settings().mode;
        let base = engine.pull_request_board_in(scope, mode);
        let names = |each: &dyn Fn(&baboon_core::reviews::People) -> Vec<String>| {
            let mut names: Vec<String> =
                base.iter().filter_map(|entry| entry.people.as_ref()).flat_map(each).filter(|name| !name.is_empty()).collect();
            names.sort_by_key(|name| name.to_lowercase());
            names.dedup_by_key(|name| name.to_lowercase());
            names
        };
        let bands = engine
            .pull_request_bands(scope, author, reviewer)
            .into_iter()
            .map(|(group, entries)| {
                let rows = entries
                    .into_iter()
                    .map(|entry| PullRow {
                        tag: engine.review_loop_tag(&entry).or_else(|| engine.review_tag(&entry)),
                        unseen: engine.is_unseen_review_request(&entry),
                        looping: engine.review_loop(&entry).is_some_and(|one| one.is_active()),
                        entry,
                    })
                    .collect();
                (group, rows)
            })
            .collect();
        let (asks, unseen) = engine.review_request_counts();
        let selected = engine.selected_project().map(|project| project.id);
        PullBoard {
            bands,
            mode,
            viewer: engine.reviews.queue.as_ref().map(|queue| queue.viewer.clone()).unwrap_or_default(),
            error: engine.reviews.pull_requests_error.clone(),
            queue_error: engine.reviews.queue_error.clone(),
            unread: engine.reviews.queue.as_ref().map(|queue| queue.unread_repos.clone()).unwrap_or_default(),
            open_here: selected.map_or(0, |id| engine.open_pull_request_count(Scope::Project(id))),
            open_all: engine.open_pull_request_count(Scope::All),
            open_by_project: engine
                .state
                .projects
                .iter()
                .map(|project| (project.id, project.name.clone(), engine.open_pull_request_count(Scope::Project(project.id))))
                .collect(),
            asks,
            unseen,
            authors: names(&|people| vec![people.author.clone()]),
            reviewers: names(&|people| people.reviewer_names()),
            skills: engine.review_settings().ordered_skills(),
            reviewer: engine.review_settings().reviewer_action,
        }
    }

    /// What reading the pull requests takes: a client, the branches to ask about, the
    /// repositories whose queue is read and the searches for who is watched. The read waits on
    /// GitHub and is made off this thread (`PullReader::read`), its answer handed to
    /// `take_pulls`.
    pub fn pull_reader(&mut self) -> Result<PullReader, String> {
        let github = self.github()?;
        let (targets, by_target, asked) = self.engine.pull_request_targets(None);
        Ok(PullReader {
            github,
            targets,
            by_target,
            asked,
            repos: self.engine.tracked_github_repos(),
            watching: self.engine.review_watch_searches(),
        })
    }

    /// Why there is no reading the pull requests at all: said where the list would be.
    pub fn pulls_unreadable(&mut self, why: String) {
        self.engine.reviews.pull_requests_error = Some(why);
    }

    /// Answers what the read asks of the notifications, and the bell's name for the new requests.
    pub fn take_pulls(&mut self, reader: &PullReader, read: PullRead) -> (baboon_core::board::Announcement, String) {
        let mut announcement = baboon_core::board::Announcement::default();
        match read.lists {
            Ok(found) => self.engine.take_pull_requests(found, &reader.by_target, &reader.asked),
            Err(error) => self.engine.reviews.pull_requests_error = Some(self.github_failure(error)),
        }
        match read.queue {
            Ok(queue) => {
                let Api { engine, hosting, .. } = self;
                announcement = engine.take_review_queue(queue, baboon_core::time::now_seconds(), |id| hosting.store.terminal(id).is_some());
            }
            Err(error) => self.engine.reviews.queue_error = Some(self.github_failure(error)),
        }
        (announcement, self.engine.alert_settings().sound_name)
    }

    /// Refresh as the window's button and the `refresh` tool do it: every project in scope
    /// rescanned, then the pods named like a ticket given that ticket.
    pub fn refresh(&mut self) {
        self.engine.refresh();
        self.enrich_with_tickets();
    }

    /// Pods found with a ticket's identifier for a slug (`eng-12`) and no ticket get that
    /// ticket, from Linear first, then Jira, whichever are connected; a pod still named by its
    /// slug takes the ticket's title. Each pod is asked about at most every six hours
    /// (`linearLookupAt`), so a slug no tracker knows costs nothing at the next Refresh.
    pub fn enrich_with_tickets(&mut self) {
        const AGAIN_AFTER: f64 = 6.0 * 3600.0;
        if self.trackers().is_empty() {
            return;
        }
        let scope: Vec<Uuid> = self.engine.projects_in_scope().iter().map(|project| project.id).collect();
        let now = baboon_core::time::now_seconds();
        let due: Vec<usize> = (0..self.engine.state.pods.len())
            .filter(|&i| {
                let record = &self.engine.state.pods[i];
                let asked = record.extra.get("linearLookupAt").and_then(Value::as_str).and_then(baboon_core::time::parse_iso);
                scope.contains(&record.project_id)
                    && record.issues.is_empty()
                    && naming::ticket_identifier(&record.slug).is_some()
                    && asked.is_none_or(|asked| now - asked >= AGAIN_AFTER)
            })
            .collect();
        if due.is_empty() {
            return;
        }
        for i in due {
            let slug = self.engine.state.pods[i].slug.clone();
            self.engine.state.pods[i].extra.insert("linearLookupAt".into(), json!(baboon_core::time::now()));
            if let (Some(issue), _) = self.ticket(&slug.to_uppercase()) {
                let record = &mut self.engine.state.pods[i];
                if record.name == slug || record.name == naming::title_from_slug(&slug) {
                    record.name = issue.title.clone();
                }
                record.issues = vec![issue];
            }
        }
        let _ = self.engine.save();
        self.engine.attach_records();
    }

    /// A tracker just connected can name pods the earlier lookups could not: the next Refresh
    /// asks again about every pod still without a ticket.
    fn reset_ticket_lookups(&mut self) {
        let mut changed = false;
        for record in self.engine.state.pods.iter_mut().filter(|record| record.issues.is_empty()) {
            changed |= record.extra.remove("linearLookupAt").is_some();
        }
        if changed {
            let _ = self.engine.save();
        }
    }

    /// The ticket trackers that are connected, by the name `tickets` takes.
    pub fn trackers(&mut self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.linear().is_configured() {
            out.push("linear");
        }
        if self.jira().is_configured() {
            out.push("jira");
        }
        out
    }

    /// The pod's repositories whose worktree a running agent has locked, as `repo (agent)`.
    fn locked_members(&self, pod: &Pod) -> Vec<String> {
        let mut held = Vec::new();
        for member in &pod.members {
            if let LockState::Held(owner) = self.engine.lock(&member.worktree.path) {
                held.push(format!("{} ({})", member.repo_name, owner.display_tool()));
            }
        }
        held
    }

    /// What deleting a pod would end and take, read fresh: the process table, the agents
    /// holding its folders, the pods spun off from it and the session logs written in it.
    pub fn delete_preview(&mut self, pod: &Pod) -> DeletePreview {
        let nested = self.nested_pods(pod);
        let mut paths = pod.member_paths();
        let own = paths.len();
        paths.extend(nested.iter().flat_map(|each| each.member_paths()));
        let running = baboon_core::stopping::running_things(&paths, &baboon_core::process::scan(&paths));
        let providers = self.enabled_providers();
        let logs = self.scanner.session_logs(&paths[..own], &providers);
        let held = self.locked_members(pod);
        DeletePreview {
            running,
            logs: logs.count(),
            log_bytes: logs.bytes(),
            nested: nested.iter().map(|each| (each.slug.clone(), each.name())).collect(),
            held,
        }
    }

    pub fn enabled_providers(&self) -> Vec<Provider> {
        let off: Vec<&str> = self
            .engine
            .state
            .extra
            .get("settings")
            .and_then(|settings| settings.get("disabledAIProviders"))
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        Provider::ALL.into_iter().filter(|provider| !off.contains(&provider.raw())).collect()
    }

    /// Reads which processes run in the project's worktrees and which sessions their logs hold.
    /// Navigation asks with `force: false` and gets what a scan within the last two seconds
    /// found; an agent asking what is running gets a fresh read.
    pub fn refresh_activity(&mut self, force: bool) {
        let _trace = baboon_core::trace::span(c"Activity refresh");
        self.refresh_windows(false);
        // Every project scanned, not only the one in the switcher: a pod of another project
        // can be open in a tab, and its rows are read from the same scan.
        let roots = self.engine.all_worktree_paths();
        if !force && self.scanned.as_ref().is_some_and(|(at, scanned)| *scanned == roots && at.elapsed().as_secs_f64() < 2.0) {
            return;
        }
        let activity = baboon_core::process::scan(&roots);
        let providers = self.enabled_providers();
        // A session under a hosted terminal's shell is one the app can type into.
        let hosted = self.hosting.store.hosted_processes();
        let before = std::mem::replace(&mut self.sessions, self.scanner.scan(&roots, &activity, &hosted, &providers));
        // What changed between the two scans is what an agent did: finished, or stopped.
        let (engine, watching) = (&self.engine, &self.watching);
        let noticed = self.attention.notice(
            &before,
            &self.sessions,
            baboon_core::time::now_seconds(),
            &engine.alert_settings(),
            |id| watching.contains(id),
            |path| engine.scan_worktree(path),
        );
        self.alerts.extend(noticed.alerts);
        // The process is the session: a page on an id that is listed no more follows the
        // process to the id it goes by now — the page showing and every one a tab remembers.
        let moved = baboon_core::sessions::followed(&before, &self.sessions);
        if !moved.is_empty() {
            let mut window = self.window();
            window.replace_pages(|page| match page {
                Page::Agent { id } => match moved.iter().find(|(old, _)| old == id) {
                    Some((_, new)) => Page::Agent { id: new.clone() },
                    None => page.clone(),
                },
                _ => page.clone(),
            });
            self.keep_window(window);
            self.followed.extend(moved);
        }
        self.activity = activity;
        self.hosting.adopt_sessions(self.sessions.clone());
        self.scanned = Some((Instant::now(), roots));
        self.refresh_spinoffs();
    }

    /// The folders of the tabs that are open: a pod's worktrees, a worktree, a space's folders.
    fn tab_paths(&mut self) -> Vec<String> {
        let window = self.window();
        let mut paths: Vec<String> = Vec::new();
        for target in window.open.iter().chain(window.workbench.as_ref()) {
            let found: Vec<String> = match target {
                Target::Pod { project_id, slug } => self
                    .engine
                    .pod_groups()
                    .iter()
                    .filter(|group| group.project.id == *project_id)
                    .flat_map(|group| &group.pods)
                    .find(|pod| pod.slug == *slug)
                    .map(|pod| pod.member_paths())
                    .unwrap_or_default(),
                Target::Worktree { path } => vec![path.clone()],
                Target::Space { id } => self
                    .engine
                    .space(id)
                    .map(|space| self.engine.space_worktrees(&space).into_iter().map(|folder| folder.path).collect())
                    .unwrap_or_default(),
            };
            for path in found {
                if !paths.contains(&path) {
                    paths.push(path);
                }
            }
        }
        paths
    }

    /// The worktrees the agents in the open tabs made for themselves: for each worktree, the
    /// others its sessions created with `git worktree add`, believed only when the folder is a
    /// worktree the scan knows. A log is read once, then only where it has grown; the tabs
    /// that are open bound what is read at all.
    pub fn refresh_spinoffs(&mut self) {
        let paths = self.tab_paths();
        let transcripts: HashMap<String, Vec<Log>> = paths
            .iter()
            .map(|path| {
                let logs = self.sessions_at(path).iter().filter_map(|session| {
                    let crush_session = (session.provider == Provider::Crush).then(|| session.session_id.clone());
                    Some(Log { path: session.transcript.clone()?, crush_session })
                });
                (path.clone(), logs.collect::<Vec<Log>>())
            })
            .filter(|(_, logs)| !logs.is_empty())
            .collect();
        if transcripts.is_empty() {
            self.spinoffs_found.clear();
            return;
        }
        let by_folder: HashMap<String, String> =
            self.engine.all_worktrees().into_iter().map(|worktree| (worktree.folder_name(), worktree.path.clone())).collect();
        self.spinoffs_found = self.spinoffs.folders(&transcripts, &by_folder);
    }

    /// Checks the pod's branch out again in a worktree left on another: only with a clean
    /// working tree and no agent at work there. `Ok(false)` when it was not safe.
    pub fn return_to_pod_branch(&mut self, path: &str) -> Result<bool, String> {
        self.refresh_activity(true);
        let Some(worktree) = self.engine.all_worktrees().into_iter().find(|worktree| worktree.path == path).cloned() else {
            return Ok(false);
        };
        let sessions = self.sessions_at(path).to_vec();
        self.engine.return_to_pod_branch(&worktree, &sessions)
    }

    /// What the window is showing: the sessions on screen are being watched (while the app is
    /// in front), and a mark on one of them has been seen.
    pub fn look_at(&mut self, sessions: std::collections::HashSet<String>, in_front: bool) {
        for id in &sessions {
            self.attention.clear(id);
        }
        self.watching = if in_front { sessions } else { Default::default() };
    }

    /// What the window shows now.
    pub fn window(&mut self) -> Window {
        match &self.window {
            Some(window) => window.clone(),
            None => {
                let window = self.engine.window();
                self.window = Some(window.clone());
                window
            }
        }
    }

    /// The open tabs whose pod was deleted, whose worktree was removed or whose space is gone
    /// since: the window closes them. A pod is gone only once its project has been scanned (a
    /// project not read yet says nothing); a space's missing folder leaves its tab, which says
    /// which folder is not there. Looks at the disk: never from the window's thread.
    pub fn gone_tabs(&self) -> Vec<baboon_core::panes::Target> {
        use baboon_core::panes::Target;
        let Some(window) = &self.window else { return Vec::new() };
        window
            .open
            .iter()
            .filter(|tab| match tab {
                Target::Pod { project_id, slug } => {
                    !self.engine.state.projects.iter().any(|project| project.id == *project_id)
                        || self.engine.scan_of(*project_id).is_some_and(|scan| !scan.pods.iter().any(|pod| pod.slug == *slug))
                }
                Target::Worktree { path } => !std::path::Path::new(path).exists(),
                Target::Space { id } => self.engine.stash.is_some() && self.engine.space(id).is_none(),
            })
            .cloned()
            .collect()
    }

    /// Keeps a window changed here, writing the state file only when what it would hold
    /// changed; the window on screen is told by the next snapshot.
    pub fn keep_window(&mut self, window: Window) {
        if self.window.as_ref() != Some(&window) {
            self.window_revision += 1;
        }
        self.engine.set_window(&window);
        self.window = Some(window);
    }

    /// Keeps the selection the window on screen already shows: nothing to tell it.
    pub fn keep_window_from_view(&mut self, window: Window) {
        self.engine.set_window(&window);
        self.window = Some(window);
    }

    /// The selection changed here, with how many times it has been: what a snapshot carries
    /// for the window to take on. Nothing until the first such change.
    pub fn window_change(&self) -> Option<(u64, Window)> {
        let window = self.window.as_ref().filter(|_| self.window_revision > 0)?;
        Some((self.window_revision, window.clone()))
    }

    /// The tab for a folder: the pod its worktree belongs to, else the space it is a folder of,
    /// else the worktree alone.
    pub fn target_around(&self, path: &str) -> Target {
        let pod = self.engine.scan().and_then(|scan| {
            let slug = scan
                .pod_slug_by_worktree_path
                .get(&baboon_core::sessions::canonical(path))
                .or_else(|| scan.pod_slug_by_worktree_path.get(path))?;
            scan.pods.iter().find(|pod| &pod.slug == slug)
        });
        if let Some(pod) = pod {
            return Target::Pod { project_id: pod.project_id, slug: pod.slug.clone() };
        }
        let inside = |folder: &String| path == folder || path.starts_with(&format!("{folder}/"));
        if self.engine.grotto_settings().enabled {
            if let Some(space) = self.engine.spaces().into_iter().find(|space| space.folders.iter().any(inside)) {
                return Target::Space { id: space.id };
            }
        }
        Target::Worktree { path: path.to_string() }
    }

    /// A tab's name and the folders it covers.
    fn workbench_of(&self, target: &Target) -> (String, Vec<String>) {
        match target {
            Target::Pod { slug, .. } => {
                self.engine.pod(slug).map_or(("Pod".to_string(), Vec::new()), |pod| (pod.name(), pod.member_paths()))
            }
            Target::Worktree { path } => {
                let main =
                    self.engine.scan().and_then(|scan| scan.worktrees.values().flatten().find(|w| &w.path == path)).filter(|w| w.is_main);
                let title = match main {
                    Some(worktree) => format!("{} · main checkout", worktree.repo_name),
                    None => path.trim_end_matches('/').rsplit('/').next().unwrap_or(path).to_string(),
                };
                (title, vec![path.clone()])
            }
            Target::Space { id } => self.engine.space(id).map_or(("Space".to_string(), Vec::new()), |space| (space.name, space.folders)),
        }
    }

    /// `workbench.open`: the window on a pod's or a worktree's tab, and on one of its pages.
    fn open_workbench(&mut self, params: &Args) -> Result<Value, String> {
        let target = if text(params, "pod").is_some() {
            let pod = self.require_pod(params)?;
            Target::Pod { project_id: pod.project_id, slug: pod.slug.clone() }
        } else if let Some(path) = text(params, "path") {
            self.target_around(path)
        } else {
            return Err("workbench.open needs a pod or a path".into());
        };
        let mut window = self.window();
        window.activate_workbench(&target);
        let (title, paths) = self.workbench_of(&target);
        if let Some(page) = text(params, "page") {
            self.refresh_activity(true);
            // A page of the worktree that was named, not of whichever is the pod's first.
            let mut paths = paths.clone();
            if let Some(asked) = text(params, "path") {
                paths.sort_by_key(|root| !std::path::Path::new(asked).starts_with(root));
            }
            let page = match page {
                "overview" => Some(Page::Overview),
                "changes" => paths.first().map(|path| Page::changes(path)),
                "graph" => paths.first().map(|path| Page::graph(path)),
                "agent" => {
                    // The session named, else the first live one, else the most recent.
                    let all: Vec<&Session> = paths.iter().flat_map(|path| self.sessions_at(path)).collect();
                    let key = text(params, "session");
                    let wanted = all.iter().find(|session| Some(session.session_id.as_str()) == key || Some(session.id().as_str()) == key);
                    wanted
                        .or_else(|| all.iter().find(|session| session.state.is_live()))
                        .or(all.first())
                        .map(|session| Page::agent(&session.id()))
                }
                "file" => {
                    // One file, in the viewer.
                    let file = text(params, "file").ok_or("page file needs a file (relative to the worktree, or absolute)")?;
                    let first = paths.first().map(String::as_str).unwrap_or("");
                    let full = if file.starts_with('/') { file.to_string() } else { format!("{}/{file}", first.trim_end_matches('/')) };
                    if !paths.iter().any(|root| full.starts_with(&format!("{root}/"))) {
                        return Err(format!("{full} is not inside the Workbench's worktrees"));
                    }
                    Some(Page::file(&full))
                }
                "process" => {
                    let activity = baboon_core::process::scan(&paths);
                    paths
                        .iter()
                        .find_map(|path| activity.get(path).and_then(|a| a.servers.first()).map(|server| Page::Process { pid: server.pid }))
                }
                // A shell in the first worktree; with `command`, running that first.
                "terminal" => match paths.first() {
                    Some(path) => {
                        let terminal = self.hosting.open(path, text(params, "command"), None, None, None, true)?;
                        self.hosting.take_shown();
                        self.scanned = None;
                        Uuid::parse_str(&terminal.id).ok().map(|id| Page::Terminal { id })
                    }
                    None => None,
                },
                // The file tree unfolded is the sidebar's own state; the tab is what there is to open.
                _ => None,
            };
            if let Some(page) = page {
                window.change_layout(None, |layout| layout.display(&page, false, false));
            }
        }
        let page = window.layout.focused_page().description();
        self.keep_window(window);
        Ok(json!({ "workbench": title, "worktrees": paths, "page": page }))
    }

    /// Continues a session in a terminal the app hosts: the CLI's own resume, interactive.
    fn resume(&mut self, params: &Args) -> Result<Value, String> {
        use baboon_core::hosting::Resume;
        let key = text(params, "session").ok_or("workbench.resume needs a session id")?;
        self.refresh_activity(true);
        // The worktree as the scan names it: a session's own folder is spelled canonically,
        // which is not always how the pod's worktree is.
        let (worktree, session) = self
            .sessions
            .iter()
            .find_map(|(path, sessions)| {
                sessions
                    .iter()
                    .find(|session| session.session_id == key || session.id() == key)
                    .map(|session| (path.clone(), session.clone()))
            })
            .ok_or_else(|| format!("no session {key} in the scanned worktrees"))?;
        let target = self.target_around(&worktree);
        let mut window = self.window();
        window.activate_workbench(&target);
        let terminal = match self.hosting.resume(&session) {
            Resume::Showing(id) | Resume::Typed(id) | Resume::Opened(id) => id,
            Resume::Refused(why) => {
                self.keep_window(window);
                return Err(why);
            }
        };
        self.hosting.take_shown();
        self.scanned = None;
        if let Ok(id) = Uuid::parse_str(&terminal) {
            window.change_layout(None, |layout| layout.display(&Page::Terminal { id }, false, false));
        }
        let page = window.layout.focused_page().description();
        self.keep_window(window);
        Ok(json!({ "session": session.id(), "command": session.resume_command(), "page": page }))
    }

    /// The half-minute look at the routines' schedules: a time come due is acted on once, and a
    /// run starts in a hosted terminal unless the last one is still at work.
    pub fn check_routines(&mut self, now: i64, places: &baboon_core::skills::Places) -> Vec<baboon_core::routines::Notice> {
        if !self.engine.routines().iter().any(|routine| routine.schedule.enabled) {
            return Vec::new();
        }
        // Who is at work in which terminal decides whether a run would double one.
        if !self.hosting.store.terminals().is_empty() {
            self.refresh_activity(false);
        }
        let notices = self.engine.check_routines(&mut self.hosting, places, now, baboon_core::routines::Zone::Local);
        self.hosting.take_shown();
        if !notices.is_empty() {
            self.scanned = None;
        }
        notices
    }

    // MARK: The palette

    /// What the palette needs that the window does not hold: the commands used lately, the
    /// agents switched on (raw id and title) and the terminal app a folder opens in.
    pub fn palette_extras(&self) -> PaletteExtras {
        PaletteExtras {
            recents: self.engine.palette_recents(),
            providers: self
                .enabled_providers()
                .into_iter()
                .map(|provider| (provider.raw().to_string(), provider.title().to_string()))
                .collect(),
            terminal_name: self.engine.default_terminal(&self.installed_terminals()).map(|app| app.name),
        }
    }

    /// One file, in Cursor.
    pub fn open_file_in_cursor(&mut self, file: &str) -> Result<(), String> {
        self.cursor()?.open_file(file)
    }

    /// Opens folders in Cursor, or brings the windows they already have to the front.
    pub fn open_in_cursor(&mut self, paths: &[String]) -> Result<(), String> {
        let open_terminal = self.engine.cursor_settings().open_terminal_on_launch;
        self.cursor()?.open_all(paths, open_terminal)?;
        self.refresh_windows(true);
        Ok(())
    }

    /// Cursor's windows on these folders, moved as asked; then a fresh look at them.
    pub fn drive_windows(&mut self, paths: &[String], what: WindowsMove) -> Result<(), String> {
        let cursor = self.cursor()?;
        match what {
            WindowsMove::Front => cursor.bring_to_front(paths),
            WindowsMove::Minimize => cursor.minimize_all(paths),
            WindowsMove::Restore => cursor.restore_all(paths),
            WindowsMove::Close => {
                cursor.close_all(paths);
                // Closing takes a moment to show in the window list.
                std::thread::sleep(std::time::Duration::from_millis(800));
            }
        }
        self.refresh_windows(true);
        Ok(())
    }

    // MARK: Back up and restore

    /// What there is to back up. `real_machine` asks this Mac for its tools and its Postgres;
    /// without it nothing outside the two folders of `places` is looked at.
    pub fn backup_catalog(&self, places: &baboon_core::backup::Places, real_machine: bool) -> baboon_core::backup::Catalog {
        use baboon_core::backup::run::Machine;
        let machine = if real_machine { Machine::real(&places.home) } else { Machine::bare() };
        self.engine.backup_catalog(places, &machine)
    }

    pub fn run_backup(
        &mut self,
        choice: &baboon_core::backup::BackupChoice,
        catalog: &baboon_core::backup::Catalog,
        places: &baboon_core::backup::Places,
        real_machine: bool,
    ) -> baboon_core::backup::run::Report {
        self.run_backup_logged(choice, catalog, places, real_machine, &baboon_core::operations::Log::silent())
    }

    /// A backup as an operation: its steps are the log's as they change, Abort stops the
    /// archive mid-file, and once written the operation offers the file in the Finder.
    pub fn run_backup_logged(
        &mut self,
        choice: &baboon_core::backup::BackupChoice,
        catalog: &baboon_core::backup::Catalog,
        places: &baboon_core::backup::Places,
        real_machine: bool,
        log: &baboon_core::operations::Log,
    ) -> baboon_core::backup::run::Report {
        use baboon_core::backup::{archive::Cancel, run::Machine};
        let machine = if real_machine { Machine::real(&places.home) } else { Machine::bare() };
        let mut mirror = |steps: &[baboon_core::engine::Step]| log.mirror(steps);
        let report = self.engine.run_backup(
            choice,
            catalog,
            places,
            self.secrets.as_ref(),
            &machine,
            &Cancel::sharing(log.token()),
            Some(&mut mirror),
        );
        finish_backup_operation(&report, log);
        report
    }

    /// Puts the chosen parts of a backup back; the engine rescans, as after any operation.
    pub fn run_restore(
        &mut self,
        file: &std::path::Path,
        passphrase: &str,
        manifest: &baboon_core::backup::Manifest,
        choice: &baboon_core::backup::RestoreChoice,
        places: &baboon_core::backup::Places,
        real_machine: bool,
    ) -> baboon_core::backup::run::Report {
        self.run_restore_logged(file, passphrase, manifest, choice, places, real_machine, &baboon_core::operations::Log::silent())
    }

    /// A restore as an operation, as `run_backup_logged` is a backup; when the app's own data
    /// is among what was put back, the operation offers the relaunch that takes it up.
    #[allow(clippy::too_many_arguments)]
    pub fn run_restore_logged(
        &mut self,
        file: &std::path::Path,
        passphrase: &str,
        manifest: &baboon_core::backup::Manifest,
        choice: &baboon_core::backup::RestoreChoice,
        places: &baboon_core::backup::Places,
        real_machine: bool,
        log: &baboon_core::operations::Log,
    ) -> baboon_core::backup::run::Report {
        use baboon_core::backup::{archive::Cancel, run, run::Machine};
        let machine = if real_machine { Machine::real(&places.home) } else { Machine::bare() };
        let mut mirror = |steps: &[baboon_core::engine::Step]| log.mirror(steps);
        let report = run::run_restore(
            file,
            passphrase,
            manifest,
            choice,
            places,
            self.secrets.as_ref(),
            &machine,
            &Cancel::sharing(log.token()),
            Some(&mut mirror),
        );
        self.engine.refresh();
        self.scanned = None;
        finish_backup_operation(&report, log);
        report
    }

    // MARK: Reviews

    /// A pull request of the board by its id ("owner/name#7", lower-cased), in any project.
    pub fn pull_entry(&self, id: &str) -> Option<baboon_core::board::Entry> {
        use baboon_core::{board::Scope, review_settings::Mode};
        self.engine.pull_request_board_in(Scope::All, Mode::Everyone).into_iter().find(|entry| entry.id() == id)
    }

    /// What the Review sheet opens with: the pull request, where its review would be, the
    /// skills chosen and found on this Mac, and what was used last.
    pub fn review_offer(&self, id: &str, places: &baboon_core::skills::Places) -> Option<ReviewOffer> {
        let entry = self.pull_entry(id)?;
        let settings = self.engine.review_settings();
        let repositories: Vec<String> = entry
            .project
            .as_ref()
            .map(|project| project.repos.iter().map(|repo| project.repo_path(&repo.name)).collect())
            .unwrap_or_default();
        let mut skills = settings.ordered_skills();
        for found in baboon_core::skills::discover(&repositories, places) {
            if !skills.iter().any(|skill| skill.id == found.id) {
                skills.push(found);
            }
        }
        Some(ReviewOffer {
            unavailable: self.engine.review_unavailable_reason(&entry),
            place: self.engine.review_place(&entry),
            looping: self.engine.review_loop(&entry).filter(|kept| kept.is_active()),
            skills,
            last_agent: settings.last_agent.clone(),
            last_skill: settings.last_skill_id.clone(),
            reviewer: settings.reviewer_action,
            keep_going: settings.loop_by_default,
            delete_pod_when_done: settings.delete_pod_when_done,
            add_ons: settings.add_ons.clone(),
            pod_name: baboon_core::Engine::review_pod_name(&entry),
            entry,
        })
    }

    /// Starts a review as the sheet set it: the pod, then the agent in a hosted terminal. The
    /// outcome says where it is, or why it did not start.
    pub fn start_review(
        &mut self,
        id: &str,
        run: &baboon_core::review_settings::Run,
        places: &baboon_core::skills::Places,
        now: f64,
    ) -> baboon_core::review_runs::StartOutcome {
        let Some(entry) = self.pull_entry(id) else {
            return baboon_core::review_runs::StartOutcome {
                failure: Some("The pull request is no longer on the board.".into()),
                ..Default::default()
            };
        };
        let github = self.github();
        let outcome = self.engine.start_review(&entry, run, false, &github, &mut self.hosting, places, now);
        self.hosting.take_shown();
        self.scanned = None;
        outcome
    }

    /// Looks at every review loop once: a new commit or a re-request runs the review again,
    /// and a loop that ended has its pod removed when that was asked for.
    pub fn advance_reviews(&mut self, places: &baboon_core::skills::Places, now: f64) -> Vec<baboon_core::board::Notice> {
        if self.engine.active_review_loops().is_empty() && self.engine.review_settings().loops.is_empty() {
            return Vec::new();
        }
        if !self.hosting.store.terminals().is_empty() {
            self.refresh_activity(false);
        }
        let github = self.github();
        let mut notices = self.engine.advance_review_loops(&github, &mut self.hosting, places, now);
        notices.extend(self.engine.delete_finished_review_pods(&mut self.hosting, now));
        self.hosting.take_shown();
        if !notices.is_empty() {
            self.scanned = None;
        }
        notices
    }

    /// The session with this key, wherever the last scan found it.
    pub fn session(&self, key: &str) -> Option<Session> {
        let mut paths: Vec<&String> = self.sessions.keys().collect();
        paths.sort();
        paths.into_iter().flat_map(|path| &self.sessions[path]).find(|session| session.id() == key).cloned()
    }

    /// The sessions running in a hosted terminal, by key.
    fn sessions_in_terminal(&self, id: &str) -> Vec<String> {
        let hosted =
            |session: &&Session| matches!(&session.host, Some(Host::Baboon { terminal_id, .. }) if terminal_id.eq_ignore_ascii_case(id));
        self.sessions.values().flatten().filter(hosted).map(Session::id).collect()
    }

    /// The user is ending these themselves: their stopping is not news, and a mark on one of
    /// them has nothing left to say.
    fn quiet(&mut self, sessions: &[String]) {
        self.attention.suppress(sessions, baboon_core::time::now_seconds(), 25.0);
        for id in sessions {
            self.attention.clear(id);
        }
    }

    /// What deleting one session would take, said before it is asked: a title and the detail.
    /// Refused for a session still running — its CLI holds the log open and would go on
    /// writing to a file with no name — and for one whose transcript has already gone.
    pub fn session_deletion_offer(&self, key: &str) -> Result<(String, String), String> {
        let session = self.session(key).ok_or("That session is no longer listed.")?;
        let name = session.provider.title();
        if session.state.is_live() {
            return Err(format!(
                "{name} is still running this session. Close its terminal, or let it finish, and its transcript can be deleted then."
            ));
        }
        let title = if session.title.is_empty() { "Untitled session".to_string() } else { session.title.clone() };
        let item = self.scanner.session_log(&session).ok_or_else(|| format!("There is no transcript on disk for “{title}” any more."))?;
        let beside = item.paths.len().saturating_sub(1).max(item.crush_sessions.len().saturating_sub(1));
        let size = baboon_core::sessions::short_byte_count(item.bytes);
        let (verb, taken) = if beside == 0 { ("is", String::new()) } else { ("are", beside.to_string()) };
        let detail = if session.provider == baboon_core::process::Provider::Crush {
            let with = match beside {
                0 => String::new(),
                1 => " and the sub-agent session it ran".to_string(),
                _ => format!(" and the {taken} sub-agent sessions it ran"),
            };
            format!(
                "The session{with} — {size} of its project's Crush database — {verb} deleted with `crush session delete`. The session cannot be read or continued afterwards, and this cannot be undone. The project's other sessions, and Crush's settings and credentials, are not touched."
            )
        } else {
            let with = match beside {
                0 => String::new(),
                1 => " and the folder beside it".to_string(),
                _ => format!(" and the {taken} folders beside it"),
            };
            format!(
                "Its {name} transcript{with} — {size} — {verb} removed from disk. The session cannot be read or continued afterwards, and this cannot be undone. Nothing else of {name}'s is touched: not its memory, its settings, its credentials or its command history."
            )
        };
        Ok((format!("Delete “{title}”?"), detail))
    }

    /// Takes one session's files away and leaves nothing pointing at them: its mark, any pane
    /// on its conversation, every cached read of the files. The scan that follows takes its
    /// row away. Never for a session still running.
    pub fn delete_session(&mut self, key: &str) -> Result<(), String> {
        self.refresh_activity(true);
        self.session_deletion_offer(key)?;
        let session = self.session(key).ok_or("That session is no longer listed.")?;
        let item = self.scanner.session_log(&session).ok_or("There is no transcript on disk for that session any more.")?;
        self.quiet(&[key.to_string()]);
        let done = self.scanner.delete_session_logs(&SessionLogSet { items: vec![item] });
        let gone = Page::Agent { id: key.to_string() };
        let mut window = self.window();
        window.replace_pages(|page| if *page == gone { Page::Overview } else { page.clone() });
        self.keep_window(window);
        self.refresh_activity(true);
        if done.failures.is_empty() {
            Ok(())
        } else {
            Err(done.failures.join("\n"))
        }
    }

    /// Ends a session where it runs (another window) and continues it in a terminal here.
    /// Attaching to another window's terminal is not possible; stopping the CLI there — it
    /// saves its conversation on the way out — and resuming that conversation here is. Only
    /// that one process is signalled: TERM, eight seconds to go, then KILL.
    pub fn continue_here(&mut self, key: &str) -> Result<Option<Page>, String> {
        let mut session = self.session(key).ok_or("That session is no longer listed.")?;
        self.quiet(&[key.to_string()]);
        if let Some(Host::External { pid }) = session.host.clone() {
            let alive = || unsafe { libc::kill(pid, 0) } == 0;
            unsafe { libc::kill(pid, libc::SIGTERM) };
            let deadline = Instant::now() + std::time::Duration::from_secs(8);
            while alive() && Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            if alive() {
                unsafe { libc::kill(pid, libc::SIGKILL) };
                std::thread::sleep(std::time::Duration::from_millis(400));
            }
            session.state = baboon_core::sessions::State::Ended;
            session.host = None;
        }
        use baboon_core::hosting::Resume;
        let terminal = match self.hosting.resume(&session) {
            Resume::Showing(id) | Resume::Typed(id) | Resume::Opened(id) => id,
            Resume::Refused(why) => return Err(why),
        };
        self.hosting.take_shown();
        self.scanned = None;
        self.refresh_activity(true);
        Ok(Uuid::parse_str(&terminal).ok().map(|id| Page::Terminal { id }))
    }

    /// Hands `command` at `cwd` to the terminal app chosen. `Ok(None)` when there is no default
    /// to hand it to: the window asks which. A terminal that cannot be handed a command has
    /// its folder opened, and the command comes back to be put on the clipboard.
    pub fn launch_in_terminal(&mut self, command: &str, cwd: &str, bundle_id: Option<&str>) -> Result<Option<Launched>, String> {
        let installed = self.installed_terminals();
        if installed.is_empty() {
            return Err("No terminal application was found on this Mac.".into());
        }
        let app = match bundle_id {
            Some(id) => installed.into_iter().find(|app| app.bundle_id == id).ok_or("That terminal is no longer installed.")?,
            None => match self.engine.default_terminal(&installed) {
                Some(app) => app,
                None => return Ok(None),
            },
        };
        self.launched.push((command.to_string(), cwd.to_string(), app.bundle_id.clone()));
        let outcome = if self.launches_commands { terminals::launch(command, cwd, &app, |_| {})? } else { terminals::Outcome::Launched };
        self.refresh_windows(true);
        Ok(Some(Launched { app: app.name, copy: (outcome == terminals::Outcome::CopiedCommand).then(|| command.to_string()) }))
    }

    /// What moving a session to the user's terminal app runs there, and where. A session in a
    /// terminal here is handed over — the CLI cannot run twice on one session — and its page
    /// becomes the conversation; one running in another window already is refused.
    pub fn pop_out_session(&mut self, key: &str) -> Result<(String, String), String> {
        let session = self.session(key).ok_or("That session is no longer listed.")?;
        let hosted = match &session.host {
            Some(Host::Baboon { terminal_id, .. }) => Some(terminal_id.clone()),
            _ => None,
        };
        if session.state.is_live() && hosted.is_none() {
            return Err(format!("{} is running this session in another window already.", session.provider.title()));
        }
        if let Some(terminal) = hosted {
            self.quiet(&[key.to_string()]);
            self.hosting.close(&terminal);
            self.scanned = None;
            if let Ok(id) = Uuid::parse_str(&terminal) {
                let (gone, instead) = (Page::Terminal { id }, Page::Agent { id: key.to_string() });
                let mut window = self.window();
                window.replace_pages(|page| if *page == gone { instead.clone() } else { page.clone() });
                self.keep_window(window);
            }
        }
        Ok((session.resume_command(), session.cwd.clone()))
    }

    /// Continues a session in Cursor's own terminal: its window on the session's folder is
    /// opened and the resume command typed there. Answers the command and whether it was
    /// typed; when it was not (no Accessibility access), the caller puts it on the clipboard.
    pub fn continue_in_cursor(&mut self, key: &str) -> Result<(String, bool), String> {
        let (command, cwd) = self.pop_out_session(key)?;
        let typed = self.cursor()?.open_with_command(&cwd, &command)?;
        self.refresh_windows(true);
        Ok((command, typed))
    }

    /// Brings the window a session runs in to the front: Cursor's window on its folder.
    pub fn bring_session_to_front(&mut self, key: &str) -> Result<(), String> {
        let session = self.session(key).ok_or("That session is no longer listed.")?;
        self.drive_windows(&[session.cwd], WindowsMove::Front)
    }

    /// Moves a hosted terminal's job to the terminal app: an agent's command to run there, or
    /// none for a plain shell, whose folder is simply opened. The hosted one closes.
    pub fn pop_out_terminal(&mut self, id: &str) -> Option<(Option<String>, String)> {
        let sessions = self.sessions_in_terminal(id);
        self.quiet(&sessions);
        let out = self.hosting.pop_out(id)?;
        self.scanned = None;
        if let Ok(id) = Uuid::parse_str(id) {
            let gone = Page::Terminal { id };
            let mut window = self.window();
            window.replace_pages(|page| if *page == gone { Page::Overview } else { page.clone() });
            self.keep_window(window);
        }
        Some(out)
    }

    /// Closes a hosted terminal: its page gives way to the Overview wherever it showed.
    pub fn close_terminal(&mut self, id: &str) {
        // The user is ending it, so its agent stopping is not news.
        let sessions = self.sessions_in_terminal(id);
        self.quiet(&sessions);
        self.hosting.close(id);
        self.scanned = None;
        if let Ok(id) = Uuid::parse_str(id) {
            let mut window = self.window();
            let gone = Page::Terminal { id };
            window.replace_pages(|page| if *page == gone { Page::Overview } else { page.clone() });
            self.keep_window(window);
        }
    }

    /// What is live in a worktree, as rows: the terminals the app hosts with the agents in
    /// them, then what runs from other windows. From the last scan; nothing is read here.
    pub fn live_items(&self, path: &str) -> Vec<baboon_core::live::LiveItem> {
        let canonical = baboon_core::sessions::canonical(path);
        let hosted: Vec<baboon_core::live::HostedTerminal> = self
            .hosting
            .store
            .terminals()
            .iter()
            .filter(|terminal| terminal.canonical_cwd == canonical || terminal.cwd == path)
            .map(|terminal| baboon_core::live::HostedTerminal::of(terminal))
            .collect();
        let none = baboon_core::process::WorktreeActivity::default();
        let activity = self.activity.get(path).or_else(|| self.activity.get(&canonical)).unwrap_or(&none);
        baboon_core::live::items(self.sessions_at(path), &hosted, activity, std::process::id() as i32, baboon_core::time::now_seconds())
    }

    pub fn sessions_at(&self, path: &str) -> &[Session] {
        self.sessions.get(path).or_else(|| self.sessions.get(&baboon_core::sessions::canonical(path))).map(Vec::as_slice).unwrap_or(&[])
    }

    /// What every session that has ever run in some worktrees has spent. Arithmetic over the
    /// sessions the last scan found: nothing is read here.
    fn spend(&self, paths: &[String]) -> PodSpend {
        let parts: Vec<PodSpend> = paths
            .iter()
            .filter_map(|path| self.sessions.get(path))
            .map(|sessions| PodSpend::of(sessions.iter().map(|session| (session.provider, &session.spend))))
            .collect();
        PodSpend::merged(&parts)
    }

    /// The socket's entry point.
    pub fn handle(&mut self, method: &str, params: &Args) -> Result<Value, String> {
        let connected = if method == "ping" { (self.linear().is_configured(), self.jira().is_configured()) } else { (false, false) };
        match method {
            "ping" => Ok(json!({
                "app": baboon_ipc::APP_NAME, "version": baboon_ipc::VERSION, "pid": std::process::id(),
                "accessibility": false, "linear": connected.0, "jira": connected.1, "engine": "rust",
            })),
            "mcp.tools" => Ok(Value::Array(TOOLS.clone())),
            "mcp.call" => {
                let name = text(params, "name").ok_or("mcp.call requires name")?.to_string();
                let empty = Map::new();
                let arguments = params.get("arguments").and_then(Value::as_object).unwrap_or(&empty);
                self.call_tool(&name, arguments)
            }
            // This build has no window to add a project from, so the socket can.
            "project.add" => {
                let root = text(params, "root").ok_or("project.add needs root, the folder that holds the repositories")?;
                let root = baboon_core::canonical_path(&baboon_ipc::expand_tilde(root).to_string_lossy());
                if !std::path::Path::new(&root).is_dir() {
                    return Err(format!("{root} is not a folder"));
                }
                if let Some(existing) = self.engine.state.projects.iter().find(|p| baboon_core::canonical_path(&p.root_path) == root) {
                    return Err(format!("{} is already the project {}", root, existing.name));
                }
                let fallback = std::path::Path::new(&root).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let name = text(params, "name").map(str::to_string).unwrap_or(fallback);
                let id = self.engine.add_project(&name, &root);
                let project = self.engine.state.projects.iter().find(|p| p.id == id).ok_or("the project was not added")?;
                Ok(self.project_json(project))
            }
            // Diagnostic: every window the app tracks, the folder it is known to show (if any),
            // and which worktree (if any) it matched.
            "pod.rename" => {
                let project = match text(params, "project") {
                    Some(key) => {
                        let wanted = key.trim().to_lowercase();
                        let named = |p: &&Project| p.name.to_lowercase() == wanted || p.id.hyphenated().to_string() == wanted;
                        self.engine.state.projects.iter().find(named).ok_or_else(|| format!("unknown project {key}"))?.id
                    }
                    None => self.engine.selected_project().ok_or("no project configured in Baboon.sh")?.id,
                };
                let key = text(params, "pod").ok_or("pod is required")?.trim().to_lowercase();
                let name = text(params, "name").ok_or("name is required")?;
                // The record, not the scan: a project that is not showing has not been scanned.
                let slug = self
                    .engine
                    .state
                    .pods
                    .iter()
                    .filter(|record| record.project_id == project)
                    .find(|record| {
                        record.slug.to_lowercase() == key || record.issues.iter().any(|issue| issue.identifier.to_lowercase() == key)
                    })
                    .map(|record| record.slug.clone())
                    .ok_or_else(|| format!("no pod matching {key}"))?;
                let renamed = self.engine.rename_pod(project, &slug, name);
                Ok(json!({ "slug": slug, "name": name.trim(), "renamed": renamed }))
            }
            "windows.list" => {
                let paths = self.engine.tracked_paths();
                let windows = self.cursor()?.windows();
                Ok(Value::Array(
                    windows
                        .iter()
                        .map(|w| {
                            json!({
                                "app": w.info.app.raw(), "pid": w.info.pid, "title": w.info.title, "minimized": w.info.is_minimized,
                                "path": w.info.path, "worktree": paths.iter().find(|path| w.info.matches(path)),
                            })
                        })
                        .collect(),
                ))
            }
            // A terminal in each worktree of a pod (or at given paths), optionally in a named terminal.
            "terminal.open" => {
                let paths: Vec<String> = match params.get("pod") {
                    Some(_) => self.require_pod(params)?.member_paths(),
                    None => params
                        .get("paths")
                        .and_then(Value::as_array)
                        .map(|list| list.iter().filter_map(|p| p.as_str().map(str::to_string)).collect())
                        .unwrap_or_default(),
                };
                if paths.is_empty() {
                    return Err("terminal.open needs a pod or paths".into());
                }
                let installed = self.installed_terminals();
                let app = text(params, "app").and_then(|key| terminals::find(&installed, key).cloned());
                let app = app
                    .or_else(|| self.engine.default_terminal(&installed))
                    .ok_or("No default terminal is set; pass app (e.g. Ghostty) or choose one in Settings → Opening & Windows.")?;
                self.cursor()?.open_terminal_group(&paths, &app);
                self.refresh_windows(true);
                Ok(json!({ "opened": paths, "app": app.name }))
            }
            "update.check" => {
                self.check_for_updates();
                Ok(self.update_json())
            }
            // Asks nothing of the network: how an install that was started is doing.
            "update.status" => Ok(self.update_json()),
            "update.install" => self.install_update().map(|()| json!({ "started": true })),
            "workbench.open" => self.open_workbench(params),
            "workbench.close" => {
                let mut window = self.window();
                window.close_workbench();
                self.keep_window(window);
                Ok(json!({ "closed": true }))
            }
            "workbench.resume" => self.resume(params),
            // Tools can be called directly by name too.
            other if Self::is_tool(other) => self.call_tool(other, params),
            other => Err(format!("unknown method: {other}")),
        }
    }

    fn is_tool(name: &str) -> bool {
        TOOLS.iter().any(|t| t["name"] == name)
    }

    pub fn call_tool(&mut self, name: &str, args: &Args) -> Result<Value, String> {
        if !Self::is_tool(name) {
            return Err(format!("unknown tool: {name}"));
        }
        match name {
            "open_pod" => {
                self.engine.select_project_if_needed(text(args, "project"))?;
                self.pod_windows(args, 0, |cursor, paths, open_terminal| cursor.open_all(paths, open_terminal))
            }
            "minimize_pod" => self.pod_windows(args, 0, |cursor, paths, _| {
                cursor.minimize_all(paths);
                Ok(())
            }),
            "restore_pod" => self.pod_windows(args, 0, |cursor, paths, _| {
                cursor.restore_all(paths);
                Ok(())
            }),
            // Closing takes a moment to show in the window list.
            "close_pod" => self.pod_windows(args, 800, |cursor, paths, _| {
                cursor.close_all(paths);
                Ok(())
            }),
            "list_projects" => Ok(Value::Array(self.engine.state.projects.iter().map(|p| self.project_json(p)).collect())),
            "list_pods" => {
                self.engine.select_project_if_needed(text(args, "project"))?;
                self.refresh_activity(false);
                Ok(Value::Array(self.engine.pods().iter().map(|p| self.pod_json(p)).collect()))
            }
            "get_pod" => {
                self.engine.select_project_if_needed(text(args, "project"))?;
                self.refresh_activity(false);
                let key = text(args, "pod").ok_or("pod is required")?;
                let pod = self.engine.find_pod(key).ok_or_else(|| format!("no pod matching {key}; use create_pod"))?;
                Ok(self.pod_json(pod))
            }
            "search_linear" | "search_jira" => {
                let tracker = if name == "search_jira" { "jira" } else { "linear" };
                let found = self.tickets(tracker, args.get("query").and_then(Value::as_str).unwrap_or(""))?;
                Ok(Value::Array(found.iter().map(Self::issue_json).collect()))
            }
            "create_pod" => self.create_pod(args),
            "add_repo_to_pod" => self.add_repo_to_pod(args),
            "delete_pod" => self.delete_pod(args),
            "refresh" => {
                self.engine.select_project_if_needed(text(args, "project"))?;
                self.refresh();
                // Refresh reconciles what changed outside: a key pasted since is read again.
                self.credentials = None;
                self.github_stored = None;
                self.github_access.forget();
                // A terminal installed since counts from here on, and the windows are looked at again.
                terminals::rescan();
                self.refresh_windows(true);
                let project = self.engine.selected_project().map(|p| p.name.clone()).unwrap_or_default();
                Ok(json!({ "pods": self.engine.pods().len(), "project": project }))
            }
            "create_repo" => self.create_repo(args),
            "list_github_repos" => self.list_github_repos(args),
            "clone_repo" => self.clone_repo(args),
            "list_sessions" => {
                self.engine.select_project_if_needed(text(args, "project"))?;
                self.refresh_activity(true);
                let paths = self.engine.worktree_paths(text(args, "pod"))?;
                let sessions = paths.iter().flat_map(|path| {
                    self.sessions.get(path).map(Vec::as_slice).unwrap_or(&[]).iter().map(move |session| session_json(session, path))
                });
                Ok(Value::Array(sessions.collect()))
            }
            "list_servers" => {
                self.engine.select_project_if_needed(text(args, "project"))?;
                let paths = self.engine.worktree_paths(text(args, "pod"))?;
                // Read fresh: an agent asking has usually just started the thing it asks about.
                let activity = baboon_core::process::scan(&paths);
                let servers = paths.iter().flat_map(|path| {
                    activity.get(path).map(|a| a.servers.as_slice()).unwrap_or(&[]).iter().map(move |server| {
                        json!({
                            "url": server.url(), "port": server.port, "pid": server.pid, "command": server.command,
                            "process": server.process_name, "cwd": server.cwd, "worktree": path,
                        })
                    })
                });
                Ok(Value::Array(servers.collect()))
            }
            other => Err(format!("unknown tool: {other}")),
        }
    }

    // MARK: Tools

    fn create_pod(&mut self, args: &Args) -> Result<Value, String> {
        self.create_pod_logged(args, &baboon_core::operations::Log::silent())
    }

    /// `create_pod` as an operation the window shows: each repository's step is written to
    /// `log` as it happens, and the pod it makes is named there for the sheet's Open Pod.
    pub fn create_pod_logged(&mut self, args: &Args, log: &baboon_core::operations::Log) -> Result<Value, String> {
        self.engine.select_project_if_needed(text(args, "project"))?;
        let project = self.engine.selected_project().cloned().ok_or("no project configured in Baboon.sh")?;
        let mut warnings: Vec<String> = Vec::new();
        let (mut slug, name, mut branch);
        let mut issues: Vec<IssueRef> = Vec::new();
        if let Some(ticket) = text(args, "ticket") {
            if naming::ticket_identifier(ticket).is_none() {
                return Err("ticket must look like DEMO-123 or PROJ-42".into());
            }
            match self.ticket(ticket) {
                (Some(issue), _) => {
                    slug = issue.identifier.to_lowercase();
                    name = issue.title.clone();
                    branch = issue.branch_name.clone();
                    issues = vec![issue];
                }
                (None, trackers) => {
                    slug = ticket.to_lowercase();
                    name = ticket.to_uppercase();
                    branch = slug.clone();
                    warnings.push(if trackers.is_empty() {
                        "no ticket tracker (Linear, Jira) is connected; used the identifier as slug and branch".into()
                    } else {
                        format!("ticket {ticket} not found in {}; used the identifier as slug and branch", trackers.join(" or "))
                    });
                }
            }
        } else if let Some(raw) = text(args, "name") {
            name = raw.to_string();
            slug = naming::slug(raw);
            branch = slug.clone();
        } else {
            return Err("pass ticket (e.g. DEMO-50) or name".into());
        }
        if let Some(s) = text(args, "slug") {
            slug = naming::slug(s);
        }
        if let Some(b) = text(args, "branch") {
            branch = b.to_string();
        }
        if slug.is_empty() {
            return Err("could not derive a slug".into());
        }

        let named: Vec<&str> =
            args.get("repos").and_then(Value::as_array).map(|list| list.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        let repos: Vec<RepoConfig> = if named.is_empty() {
            let defaults = project.default_repos();
            if defaults.is_empty() {
                return Err("no repositories given and the project has no defaults; pass repos or set defaults in the app".into());
            }
            defaults
        } else {
            let mut found = Vec::new();
            for repo in named {
                let config = project.repo(repo).cloned().ok_or_else(|| {
                    let names: Vec<&str> = project.repos.iter().map(|r| r.name.as_str()).collect();
                    format!("unknown repository {repo}; project has: {}", names.join(", "))
                })?;
                found.push(config);
            }
            found
        };

        let request =
            PodRequest { slug: slug.clone(), name, branch, issues, repos, base_branch: text(args, "base").unwrap_or("").to_string() };
        let steps = self.engine.create_pod_logged(project.id, &request, log);
        let paths = self.engine.pod(&slug).ok_or_else(|| Self::not_created(&steps))?.member_paths();
        log.set_pod(project.id, &slug);
        if flag(args, "open", false) {
            warnings.extend(self.open_when_asked(&paths));
        }
        let pod = self.engine.pod(&slug).ok_or_else(|| Self::not_created(&steps))?;
        Ok(json!({
            "pod": self.pod_json(pod),
            "steps": Self::repo_steps_json(&steps),
            "warnings": warnings,
            "failed": steps.iter().any(Step::is_failed),
        }))
    }

    /// A creation that made nothing has no pod to answer with; its reasons are the answer.
    fn not_created(steps: &[Step]) -> String {
        let reasons: Vec<String> = steps.iter().filter(|s| s.is_failed()).map(|s| format!("{}: {}", s.title, s.status.words().1)).collect();
        if reasons.is_empty() {
            "pod was not created; see steps".into()
        } else {
            format!("pod was not created. {}", reasons.join(" "))
        }
    }

    fn add_repo_to_pod(&mut self, args: &Args) -> Result<Value, String> {
        self.engine.select_project_if_needed(text(args, "project"))?;
        let pod = self.require_pod(args)?.clone();
        let project = self.engine.selected_project().cloned().ok_or("no project configured in Baboon.sh")?;
        let repo = text(args, "repo").and_then(|name| project.repo(name)).cloned().ok_or("unknown repository; see list_projects")?;
        let branch = pod.branch().ok_or("Cannot add a repository to a detached pod.")?;
        let request = PodRequest {
            slug: pod.slug.clone(),
            name: pod.name(),
            branch,
            issues: pod.issues().to_vec(),
            repos: vec![repo],
            base_branch: String::new(),
        };
        let steps = self.engine.create_pod(project.id, &request);
        let updated = self.engine.pod(&pod.slug).ok_or("pod disappeared")?;
        Ok(json!({ "pod": self.pod_json(updated), "steps": Self::repo_steps_json(&steps) }))
    }

    /// The pods a pod's own sessions made with `git worktree add`, and the pods *those* made,
    /// and so on. A pod is listed once, never itself, and a cycle (two pods that each made the
    /// other) ends the walk rather than repeating it. A log read before is read only where it
    /// has grown.
    fn nested_pods(&mut self, pod: &Pod) -> Vec<Pod> {
        self.refresh_activity(false);
        let Some(scan) = self.engine.scan() else { return Vec::new() };
        let by_folder: HashMap<String, String> = scan.worktrees.values().flatten().map(|w| (w.folder_name(), w.path.clone())).collect();
        let slug_of = |path: &str| {
            scan.pod_slug_by_worktree_path.get(&baboon_core::sessions::canonical(path)).or_else(|| scan.pod_slug_by_worktree_path.get(path))
        };
        let mut out: Vec<Pod> = Vec::new();
        let mut seen: Vec<String> = vec![pod.slug.clone()];
        let mut queue = std::collections::VecDeque::from([pod.clone()]);
        while let Some(next) = queue.pop_front() {
            let transcripts: HashMap<String, Vec<Log>> = next
                .member_paths()
                .into_iter()
                .map(|path| {
                    let logs = self.sessions.get(&path).map(Vec::as_slice).unwrap_or(&[]).iter().filter_map(|session| {
                        let crush_session = (session.provider == Provider::Crush).then(|| session.session_id.clone());
                        Some(Log { path: session.transcript.clone()?, crush_session })
                    });
                    (path.clone(), logs.collect())
                })
                .collect();
            if transcripts.values().all(Vec::is_empty) {
                continue;
            }
            let created = self.spinoffs.folders(&transcripts, &by_folder);
            let mut paths: Vec<&String> = created.values().flatten().collect();
            paths.sort();
            for path in paths {
                let Some(found) = slug_of(path).and_then(|slug| scan.pods.iter().find(|p| p.slug == *slug)) else { continue };
                if seen.contains(&found.slug) {
                    continue;
                }
                seen.push(found.slug.clone());
                out.push(found.clone());
                queue.push_back(found.clone());
            }
        }
        out
    }

    fn delete_pod(&mut self, args: &Args) -> Result<Value, String> {
        self.engine.select_project_if_needed(text(args, "project"))?;
        let pod = self.require_pod(args)?.clone();
        if !flag(args, "force", false) {
            let held = self.locked_members(&pod);
            if !held.is_empty() {
                return Err(format!("Locked by a running agent: {}. End that session first, or call again with force.", held.join(", ")));
            }
        }
        let sessions_too = flag(args, "delete_sessions", false);
        // The spun-off pods are read before anything goes; they are deleted first, then the pod.
        let nested = if flag(args, "delete_nested_pods", false) { self.nested_pods(&pod) } else { Vec::new() };
        let mut pods: Vec<&Pod> = nested.iter().collect();
        pods.push(&pod);
        // Which transcripts go with them, read while the folders are still there — and read per
        // worktree, so a folder that turns out not to be removable keeps its history.
        let mut logs_by_root: Vec<(String, SessionLogSet)> = Vec::new();
        if sessions_too {
            let providers = self.enabled_providers();
            for root in pods.iter().flat_map(|each| each.member_paths()) {
                let logs = self.scanner.session_logs(std::slice::from_ref(&root), &providers);
                logs_by_root.push((root, logs));
            }
        }
        let mut errors: Vec<String> = Vec::new();
        let mut removed: Vec<String> = Vec::new();
        // The pod's terminals inside the app close first, through their store: the whole group
        // is hung up, so an agent in one saves and leaves before its folder goes.
        if flag(args, "stop_running", true) {
            let doomed: Vec<String> = pods
                .iter()
                .flat_map(|each| each.member_paths())
                .flat_map(|path| self.hosting.store.terminals_in(&path))
                .map(|terminal| terminal.id.clone())
                .collect();
            for id in doomed {
                self.close_terminal(&id);
            }
        }
        for each in &pods {
            let done =
                self.engine.delete_pod_reporting(&each.slug, flag(args, "delete_branches", false), flag(args, "stop_running", true))?;
            errors.extend(done.errors);
            removed.extend(done.removed);
        }
        // After the folders, not before: a session writing to its log up to the last moment
        // still has that log taken, and nothing is deleted for a worktree that survived.
        if sessions_too {
            let mut logs = SessionLogSet::default();
            for (root, set) in logs_by_root {
                if removed.contains(&root) {
                    logs.add(set);
                }
            }
            errors.extend(self.scanner.delete_session_logs(&logs).failures);
            // The sessions listed for those folders have gone with them.
            self.refresh_activity(true);
        }
        if !errors.is_empty() {
            return Err(errors.join("\n"));
        }
        let mut answer = json!({ "deleted": pod.slug, "worktrees": pod.member_paths() });
        if !nested.is_empty() {
            answer["nested_pods"] = json!(nested.iter().map(|each| each.slug.as_str()).collect::<Vec<_>>());
        }
        Ok(answer)
    }

    fn create_repo(&mut self, args: &Args) -> Result<Value, String> {
        self.create_repo_logged(args, &OperationLog::silent())
    }

    /// `create_repo` as the window's operation, as `clone_repo_logged` is.
    pub fn create_repo_logged(&mut self, args: &Args, log: &OperationLog) -> Result<Value, String> {
        self.engine.select_project_if_needed(text(args, "project"))?;
        let project = self.engine.selected_project().cloned().ok_or("no project configured in Baboon.sh")?;
        let raw = text(args, "name").unwrap_or("");
        let name = naming::sanitize_repo_name(raw);
        let adopt = flag(args, "adopt_existing_files", false);
        if let Some(problem) = Engine::repo_name_problem(&project, &name, adopt) {
            return Err(problem);
        }
        let template_name = args.get("template").and_then(Value::as_str).unwrap_or("readme");
        let template = RepoTemplate::parse(template_name)
            .ok_or_else(|| format!("unknown template {template_name}; use readme, agent-ready or empty"))?;
        let mut target = None;
        if let Some(login) = text(args, "owner") {
            let owners = self.github_owners().map_err(|e| format!("GitHub: {e}"))?;
            let owner = owners.iter().find(|o| o.login.to_lowercase() == login.to_lowercase()).ok_or_else(|| {
                let known: Vec<&str> = owners.iter().map(|o| o.login.as_str()).collect();
                format!("{login} is not an owner this GitHub token can create under; owners: {}", known.join(", "))
            })?;
            let visibility = args.get("visibility").and_then(Value::as_str).unwrap_or("private");
            if !["private", "public"].contains(&visibility) {
                return Err("visibility is private or public".into());
            }
            target = Some(GitHubTarget {
                owner: owner.login.clone(),
                is_organization: owner.is_organization,
                is_private: visibility == "private",
                use_ssh: flag(args, "ssh", false),
            });
        }
        let request = RepoRequest {
            name: name.clone(),
            description: text(args, "description").unwrap_or("").to_string(),
            branch: text(args, "branch").map(str::to_string),
            template,
            include_by_default: flag(args, "include_by_default", false),
            adopt_existing_files: adopt,
            pod: Self::pod_plan(args)?,
            github: target,
            open: flag(args, "open", false),
        };
        // The token is settled before the work starts; the engine is only handed the call.
        let client = if request.github.is_some() { Some(self.github()?) } else { None };
        let mut result = self.engine.create_repo_logged(
            project.id,
            &request,
            &|name, owner, description, is_private| match &client {
                Some(client) => client.create_repository(name, owner, description, is_private).map_err(|e| e.message),
                None => Err("GitHub is not reachable from here.".into()),
            },
            log,
        );
        let mut warnings: Vec<String> = Vec::new();
        if name != raw {
            warnings.push(format!("the name was sanitized to {name}"));
        }
        warnings.extend(self.finish_repo(&mut result, project.id, request.pod.is_some(), log));
        let mut answer = self.repo_answer(&result, &name);
        if !warnings.is_empty() {
            answer["warnings"] = json!(warnings);
        }
        Ok(answer)
    }

    /// Publishes a repository that has no `origin`: made on GitHub under `owner`, origin pointed
    /// at it, the branch its main checkout is on pushed and recorded as origin's default. The
    /// answer has the steps as `create_repo`'s does.
    pub fn publish_repository(
        &mut self,
        project: Uuid,
        repo: &str,
        owner: &str,
        private: bool,
        description: &str,
    ) -> Result<Value, String> {
        self.publish_repository_logged(project, repo, owner, private, description, &OperationLog::silent())
    }

    /// `publish_repository` as the window's operation.
    pub fn publish_repository_logged(
        &mut self,
        project: Uuid,
        repo: &str,
        owner: &str,
        private: bool,
        description: &str,
        log: &OperationLog,
    ) -> Result<Value, String> {
        let owners = self.github_owners().map_err(|e| format!("GitHub: {e}"))?;
        let owner = owners.iter().find(|o| o.login.to_lowercase() == owner.to_lowercase()).ok_or_else(|| {
            let known: Vec<&str> = owners.iter().map(|o| o.login.as_str()).collect();
            format!("{owner} is not an owner this GitHub token can create under; owners: {}", known.join(", "))
        })?;
        let target =
            GitHubTarget { owner: owner.login.clone(), is_organization: owner.is_organization, is_private: private, use_ssh: false };
        let client = self.github()?;
        let mut result = self.engine.publish_repo_logged(
            project,
            repo,
            &target,
            description,
            &|name, owner, description, is_private| client.create_repository(name, owner, description, is_private).map_err(|e| e.message),
            log,
        );
        self.finish_repo(&mut result, project, false, log);
        Ok(self.repo_answer(&result, repo))
    }

    /// The pod a `create_repo` call asks for: "First steps" unless told otherwise.
    fn pod_plan(args: &Args) -> Result<Option<(String, String)>, String> {
        if flag(args, "no_pod", false) || args.get("pod") == Some(&Value::Bool(false)) {
            return Ok(None);
        }
        let (mut name, mut branch) = ("First steps".to_string(), "first-steps".to_string());
        match args.get("pod") {
            Some(Value::Object(pod)) => {
                if let Some(pod_name) = text(pod, "name") {
                    name = pod_name.to_string();
                    branch = naming::slug(pod_name);
                }
                if let Some(pod_branch) = text(pod, "branch") {
                    branch = pod_branch.to_string();
                }
            }
            Some(Value::String(pod_name)) if !pod_name.trim().is_empty() => {
                name = pod_name.trim().to_string();
                branch = naming::slug(&name);
            }
            _ => {}
        }
        if naming::slug(&name).is_empty() || branch.is_empty() {
            return Err("the pod needs a name a folder can be made from".into());
        }
        Ok(Some((name, branch)))
    }

    fn require_pod(&self, args: &Args) -> Result<&Pod, String> {
        let key = text(args, "pod").ok_or("pod is required")?;
        self.engine.find_pod(key).ok_or_else(|| format!("no pod matching {key}"))
    }

    // MARK: JSON

    fn repo_steps_json(steps: &[Step]) -> Value {
        Value::Array(
            steps
                .iter()
                .map(|s| {
                    let (status, error) = s.status.words();
                    json!({ "repo": s.title, "status": status, "error": error, "log": s.log })
                })
                .collect(),
        )
    }

    fn project_json(&self, project: &Project) -> Value {
        json!({
            "id": upper_uuid::string(&project.id), "name": project.name, "root": project.root_path,
            "worktreesSuffix": project.worktrees_suffix,
            "selected": self.engine.selected_project().map(|p| p.id) == Some(project.id),
            "repos": project.repos.iter().map(|r| json!({
                "name": r.name, "path": project.repo_path(&r.name), "default": r.include_by_default,
                "baseBranch": r.base_branch, "setupCommand": r.setup_command,
            })).collect::<Vec<_>>(),
        })
    }

    fn issue_json(issue: &IssueRef) -> Value {
        json!({
            "identifier": issue.identifier, "title": issue.title, "url": issue.url, "branchName": issue.branch_name,
            "state": issue.state_name, "assignee": issue.assignee_name, "tracker": issue.tracker,
        })
    }

    pub fn pod_json(&self, pod: &Pod) -> Value {
        let project = self.engine.state.projects.iter().find(|p| p.id == pod.project_id).map(|p| p.name.as_str()).unwrap_or("");
        json!({
            "slug": pod.slug, "name": pod.name(), "project": project, "branch": pod.branch(),
            "issues": pod.issues().iter().map(Self::issue_json).collect::<Vec<_>>(),
            "worktrees": pod.members.iter().map(|m| {
                let status = self.engine.status(&m.worktree.path);
                json!({
                    "repo": m.repo_name, "path": m.worktree.path, "branch": m.worktree.branch,
                    "changedFiles": status.map(|s| s.changed_files).unwrap_or(0),
                    "ahead": status.map(|s| s.ahead).unwrap_or(0),
                    "behind": status.map(|s| s.behind).unwrap_or(0),
                    "commitsOnBranch": status.map(|s| s.commits_on_branch).unwrap_or(0),
                    "base": status.and_then(|s| s.base.clone()),
                    "lock": lock_json(self.engine.lock(&m.worktree.path)),
                    "pullRequest": null, "pullRequests": [], "spinoffPods": [],
                })
            }).collect::<Vec<_>>(),
            "windows": {
                "open": self.engine.window_state_of(pod).map(|w| w.open).unwrap_or(0),
                "minimized": self.engine.window_state_of(pod).map(|w| w.minimized).unwrap_or(0),
            },
            "missingOnDisk": pod.is_missing_on_disk(),
            "pinned": pod.is_pinned(),
            "spend": pod_spend_json(&self.spend(&pod.member_paths())),
        })
    }
}

/// A number as Foundation writes it: a whole one without a decimal point.
fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

fn iso(seconds: f64) -> String {
    baboon_core::time::from_unix(seconds.floor() as i64)
}

/// What a session has spent since it began: the tokens, what they were, the calls that made
/// them, and the API's list price for them. `subagents` is inside the total; `carried` — the
/// history a resumed session copied from the one it continues — is not, because it is already
/// counted under that session.
fn spend_json(spend: &SessionSpend) -> Value {
    let share = |share: &SpendShare| {
        json!({
            "tokens": share.tokens.total(), "input": share.tokens.input, "cache_read": share.tokens.cache_read,
            "cache_write": share.tokens.cache_write, "output": share.tokens.output, "thinking": share.tokens.reasoning,
            "requests": share.requests, "cost_usd": number((share.cost_usd * 10_000.0).round() / 10_000.0), "priced": !share.unpriced,
            "tokens_recorded": !share.tokens_unrecorded,
        })
    };
    let mut out = json!({ "total": share(&spend.total()), "own": share(&spend.own) });
    if !spend.subagents.is_empty() {
        out["subagents"] = share(&spend.subagents);
    }
    if !spend.carried.is_empty() {
        out["carried"] = share(&spend.carried);
    }
    out
}

/// The `lock` field of a worktree in `get_pod` and `list_pods`.
fn lock_json(lock: &LockState) -> Value {
    let (state, owner) = match lock {
        LockState::Unlocked => return json!({ "state": "unlocked" }),
        LockState::Held(owner) => ("held", owner),
        LockState::Stale(owner) => ("stale", owner),
    };
    let since = owner.started.map(baboon_core::time::from_unix);
    json!({ "state": state, "tool": owner.tool, "session": owner.session, "pid": owner.pid, "since": since })
}

/// The same for a pod: every session that has ever run in its worktrees, and the split by agent.
fn pod_spend_json(pod: &PodSpend) -> Value {
    let mut out = spend_json(&pod.spend);
    out["sessions"] = json!(pod.sessions);
    out["by_provider"] = pod
        .providers
        .iter()
        .map(|entry| {
            let total = entry.spend.total();
            json!({
                "provider": entry.provider.raw(), "sessions": entry.sessions, "tokens": total.tokens.total(), "requests": total.requests,
                "cost_usd": number((total.cost_usd * 10_000.0).round() / 10_000.0),
                "tracks_tokens": entry.provider.tracks_tokens(), "tracks_cost": entry.provider.tracks_cost(),
            })
        })
        .collect();
    out
}

/// A session as an agent sees it.
pub fn session_json(session: &Session, worktree: &str) -> Value {
    let mut out = json!({
        "provider": session.provider.raw(), "id": session.session_id, "title": session.title,
        "state": session.state.raw(), "running": session.state.is_live(), "worktree": worktree, "cwd": session.cwd,
        "last_activity": iso(session.last_activity), "turns": session.turns,
        "compactions": session.compactions,
        "resume_command": session.resume_command(),
    });
    if let Some(last) = session.last_compaction {
        out["last_compaction"] = json!(iso(last));
    }
    if let Some(effort) = &session.effort {
        out["effort"] = json!(effort);
    }
    if let Some(context) = &session.context {
        let usage = &context.usage;
        let mut shown = json!({
            "used": usage.used, "input": usage.input, "cached": usage.cached,
            "cache_creation": usage.cache_creation, "output": usage.output, "thinking": usage.thinking,
        });
        if let Some(window) = context.window {
            shown["window"] = json!(window);
            shown["window_reported"] = json!(context.window_reported);
            if let Some(fraction) = context.fraction() {
                shown["fraction"] = number((fraction * 1000.0).round() / 1000.0);
            }
        }
        if let Some(totals) = &context.totals {
            shown["session_totals"] = json!({ "input": totals.input, "cached": totals.cached, "output": totals.output, "reasoning": totals.reasoning, "total": totals.total });
        }
        out["context"] = shown;
    }
    if !session.spend.is_empty() {
        out["spend"] = spend_json(&session.spend);
    }
    match &session.host {
        Some(Host::Baboon { .. }) => out["host"] = json!("baboon-sh"),
        Some(Host::External { pid }) => {
            out["host"] = json!("elsewhere");
            out["pid"] = json!(pid);
        }
        None => {}
    }
    if let Some(prompt) = &session.last_prompt {
        out["last_prompt"] = json!(prompt);
    }
    if let Some(model) = &session.model {
        out["model"] = json!(model);
    }
    if let Some(started) = session.started_at {
        out["started_at"] = json!(iso(started));
    }
    if let Some(file) = &session.transcript {
        // A Crush session is rows in its project's database, not a file of its own.
        let key = if session.provider == Provider::Crush { "database" } else { "transcript" };
        out[key] = json!(file.to_string_lossy());
    }
    out
}

/// The last word of a backup's or a restore's operation: its steps as they ended, and the
/// button it ends on. The window answers "reveal:" with the Finder and "relaunch" by quitting
/// and opening the app again.
fn finish_backup_operation(report: &baboon_core::backup::run::Report, log: &baboon_core::operations::Log) {
    use baboon_core::backup::run::Finish;
    use baboon_core::operations::FinishAction;
    log.mirror(&report.steps);
    match &report.finish {
        Some(Finish::ShowInFinder(path)) => log.offer(FinishAction {
            title: "Show in Finder".into(),
            help: "Reveal the backup file".into(),
            action: format!("reveal:{}", path.to_string_lossy()),
        }),
        Some(Finish::Relaunch) => log.offer(FinishAction {
            title: "Relaunch Baboon".into(),
            help: "Quit and reopen Baboon with the restored pods, tabs and settings".into(),
            action: "relaunch".into(),
        }),
        None => {}
    }
    log.finish();
}

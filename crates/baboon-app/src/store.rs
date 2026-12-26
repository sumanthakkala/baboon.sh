//! The engine behind the window. Everything slow (a scan, git, a network call) runs on one
//! worker thread, in the order asked; after each job the worker takes a snapshot of what the
//! window shows and hands it to the interface, which never waits on the engine and never reads
//! it while drawing. The socket's server answers through the same `Api`, one request at a time.

use baboon_core::hosted::Terminal;
use baboon_core::live::LiveItem;
use baboon_core::locks::LockState;
use baboon_core::models::{Project, Worktree, WorktreeStatus};
use baboon_core::panes::Page;
use baboon_core::pods_page::{Group, LiveSummary, PodKind, PodSort, ProjectScope};
use baboon_core::sessions::Session;
use baboon_core::window::MainView;
use baboon_server::api::Api;
use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

/// What the window draws from: values, taken off the engine in one go.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// The selection as the engine last changed it, by its count (`Api::window_change`).
    pub window: Option<(u64, baboon_core::window::Window)>,
    pub projects: Vec<Project>,
    pub selected_project: Option<Uuid>,
    pub theme_id: String,
    pub favorite_themes: Vec<String>,
    pub app_icon: crate::app_icon::AppIcon,
    pub zoom: f64,
    /// The settings the window reads as it draws.
    pub prefs: baboon_core::window::WindowPrefs,
    /// Who lives in the window, and how.
    pub pets: baboon_core::pets::Settings,
    /// Whether a commit message is offered to be written, and by which agent.
    pub commit: baboon_core::commit_message::Settings,
    pub scope: ProjectScope,
    pub kind: PodKind,
    pub sort: PodSort,
    /// The agents switched on in Settings, in their own order: the ones a session can be
    /// started with.
    pub providers: Vec<baboon_core::process::Provider>,
    /// One group per project in scope, each in the order its scan gave.
    pub groups: Vec<Group>,
    /// The scanned projects not in scope: the pages do not list them, and a tab open on one of
    /// their pods is as good as any other.
    pub elsewhere: Vec<Group>,
    /// The repositories of the same projects, each with its worktrees, unfiltered.
    pub repos: Vec<baboon_core::repos_page::RepoGroup>,
    /// The spaces, each with its folders as the Workbench lists them.
    pub spaces: Vec<(baboon_core::spaces::Space, Vec<baboon_core::models::Worktree>)>,
    pub statuses: HashMap<String, WorktreeStatus>,
    /// What is going on in a worktree, by its path; absent where nothing is.
    pub live: HashMap<String, LiveSummary>,
    /// The main pages in the bar now.
    pub available: Vec<MainView>,
    /// Every worktree of every project scanned, by path.
    pub worktrees: HashMap<String, Worktree>,
    /// What runs in a worktree, as rows; absent where nothing does.
    pub running: HashMap<String, Vec<LiveItem>>,
    /// A worktree's ended sessions, most recent first; absent where there are none.
    pub past: HashMap<String, Vec<Session>>,
    /// Cursor's windows on a worktree, by its path; empty until the desktop has been read.
    pub windows: HashMap<String, baboon_core::windows::WindowState>,
    /// The worktrees whose agent lock was left by a process that is gone.
    pub stale_locks: std::collections::HashSet<String>,
    /// The agent lock on a worktree, where there is one.
    pub locks: HashMap<String, LockState>,
    /// The pull requests opened from a worktree's branch, by its path: open first, then newest.
    pub pulls: HashMap<String, Vec<baboon_core::github::PullRequest>>,
    /// A pod's worktree left on another branch than the pod's: that branch, and whether going
    /// back is safe now (nothing uncommitted, no agent at work).
    pub branch_away: HashMap<String, (String, bool)>,
    /// The pods an agent in a worktree made for itself: project, slug and name, by the
    /// worktree's path. Known for the tabs that are open.
    pub spinoffs: HashMap<String, Vec<(uuid::Uuid, String, String)>>,
    /// Whether the desktop's windows can be read at all.
    pub windows_readable: bool,
    /// Open tabs whose pod, worktree or space is gone since: the window closes them.
    pub gone: Vec<baboon_core::panes::Target>,
    /// What the last scans could not read.
    pub scan_errors: Vec<String>,
    /// What agents did that has not been seen yet, newest first.
    pub attention: Vec<baboon_core::attention::Event>,
    /// Reviews whose agent is at work: the Git Ops tab shows its orb meanwhile.
    pub reviews_at_work: usize,
    /// When the picture was taken, to the minute: "5m ago" is worked out against it, and a
    /// finer clock would make every snapshot differ from the last.
    pub minute: i64,
}

impl Snapshot {
    pub fn of(api: &Api) -> Snapshot {
        let engine = &api.engine;
        let groups = engine.pod_groups();
        let elsewhere = engine.pod_groups_elsewhere();
        let mut statuses = HashMap::new();
        let mut worktrees = HashMap::new();
        let mut running = HashMap::new();
        let mut past = HashMap::new();
        let mut live = HashMap::new();
        let mut stale_locks = std::collections::HashSet::new();
        let mut locks = HashMap::new();
        let mut branch_away = HashMap::new();
        let mut spinoffs = HashMap::new();
        let every = || groups.iter().chain(&elsewhere);
        let members = every().flat_map(|group| &group.pods).flat_map(|pod| &pod.members).map(|member| &member.worktree);
        let spaces: Vec<_> = engine
            .ordered_spaces()
            .into_iter()
            .map(|space| (engine.space_worktrees(&space), space))
            .map(|(folders, space)| (space, folders))
            .collect();
        let folders = spaces.iter().flat_map(|(_, folders)| folders);
        for worktree in engine.all_worktrees().into_iter().chain(members).chain(folders) {
            let path = &worktree.path;
            if worktrees.contains_key(path) {
                continue;
            }
            worktrees.insert(path.clone(), worktree.clone());
            let lock = engine.lock(path);
            if *lock != LockState::Unlocked {
                locks.insert(path.clone(), lock.clone());
            }
            if matches!(lock, LockState::Stale(_)) {
                stale_locks.insert(path.clone());
            }
            if let Some(status) = engine.status(path) {
                statuses.insert(path.clone(), status.clone());
            }
            if let Some(branch) = engine.pod_branch_away(worktree) {
                branch_away.insert(path.clone(), (branch, engine.can_return_to_pod_branch(worktree, api.sessions_at(path))));
            }
            if api.spinoffs_found.contains_key(path) {
                let made: Vec<(uuid::Uuid, String, String)> = engine
                    .spinoff_pods(worktree, &api.spinoffs_found)
                    .into_iter()
                    .filter_map(|pod| {
                        let project = every()
                            .find(|group| group.pods.iter().any(|other| other.slug == pod.slug && other.project_id == pod.project_id))?
                            .project
                            .id;
                        Some((project, pod.slug.clone(), pod.name()))
                    })
                    .collect();
                if !made.is_empty() {
                    spinoffs.insert(path.clone(), made);
                }
            }
            let items = api.live_items(path);
            if !items.is_empty() {
                live.insert(path.clone(), baboon_core::live::summary(&items));
                running.insert(path.clone(), items);
            }
            let mut ended: Vec<Session> = baboon_core::live::past_sessions(api.sessions_at(path)).into_iter().cloned().collect();
            if !ended.is_empty() {
                ended.sort_by(|a, b| b.last_activity.total_cmp(&a.last_activity));
                past.insert(path.clone(), ended);
            }
        }
        Snapshot {
            window: api.window_change(),
            projects: engine.state.projects.clone(),
            selected_project: engine.selected_project().map(|project| project.id),
            theme_id: engine.theme().id.to_string(),
            favorite_themes: engine.favorite_theme_ids(),
            app_icon: crate::app_icon::AppIcon::chosen(engine),
            zoom: engine.ui_zoom(),
            prefs: engine.window_prefs(),
            pets: engine.pet_settings(),
            commit: engine.commit_message_settings(),
            scope: engine.project_scope(),
            kind: engine.pods_kind(),
            sort: engine.pods_sort(),
            providers: api.enabled_providers(),
            groups,
            elsewhere,
            repos: engine.repo_groups(),
            spaces: spaces.clone(),
            statuses,
            live,
            available: engine.available_main_views(),
            worktrees,
            running,
            past,
            windows: engine.window_states.clone(),
            stale_locks,
            locks,
            pulls: engine.reviews.pull_request_lists.clone(),
            branch_away,
            spinoffs,
            windows_readable: engine.accessibility_trusted,
            gone: api.gone_tabs(),
            scan_errors: engine.scan_errors(),
            reviews_at_work: engine.reviews_at_work(),
            attention: api.attention.events(),
            minute: (baboon_core::time::now_seconds() / 60.0) as i64,
        }
    }

    pub fn project(&self, id: Uuid) -> Option<&Project> {
        self.projects.iter().find(|project| project.id == id)
    }

    pub fn selected(&self) -> Option<&Project> {
        self.selected_project.and_then(|id| self.project(id))
    }

    /// Every group known, the ones the pages list first: for what is about one pod wherever it
    /// is (a tab, a worktree's own pod), never for a list of the page's.
    pub fn every_group(&self) -> impl Iterator<Item = &Group> {
        self.groups.iter().chain(&self.elsewhere)
    }

    pub fn pod(&self, project: Uuid, slug: &str) -> Option<&baboon_core::models::Pod> {
        self.every_group().filter(|group| group.project.id == project).flat_map(|group| &group.pods).find(|pod| pod.slug == slug)
    }

    /// The pod a worktree is a member of, in any project.
    pub fn pod_holding(&self, path: &str) -> Option<&baboon_core::models::Pod> {
        self.every_group().flat_map(|group| &group.pods).find(|pod| pod.members.iter().any(|member| member.worktree.path == path))
    }

    pub fn pods_in_scope(&self) -> usize {
        self.groups.iter().map(|group| group.pods.len()).sum()
    }

    pub fn live_summary<'a>(&self, paths: impl IntoIterator<Item = &'a str>) -> LiveSummary {
        let mut total = LiveSummary::default();
        for path in paths {
            if let Some(one) = self.live.get(path) {
                total.add(one);
            }
        }
        total
    }
}

/// What the engine hands the window after a job: the picture, and the pages the job asked to
/// have shown (a terminal it opened).
#[derive(Clone, Default)]
pub struct Update {
    pub snapshot: Snapshot,
    pub show: Vec<Page>,
    /// The terminals the app hosts now: the window keeps a screen for each.
    pub terminals: Vec<Arc<Terminal>>,
    /// What was recorded about the agents since the last update: bells to sound, rows to unfold.
    pub alerts: Vec<baboon_core::attention::Alert>,
    /// Sessions that go by another id now: the pages on the old one follow.
    pub followed: Vec<(String, String)>,
}

type Job = Box<dyn FnOnce(&mut Api) -> Option<Page> + Send>;

#[derive(Clone)]
pub struct Store {
    jobs: std::sync::mpsc::Sender<Job>,
}

impl Store {
    /// Starts the worker. The receiver gets an update after every job, the first one at once.
    pub fn start(api: Arc<Mutex<Api>>) -> (Store, UnboundedReceiver<Update>) {
        let (jobs, queue) = std::sync::mpsc::channel::<Job>();
        let (publish, updates): (UnboundedSender<Update>, _) = unbounded();
        let _ = std::thread::Builder::new().name("sh.baboon.app.engine".into()).spawn(move || {
            let take = |api: &Mutex<Api>, show: Vec<Page>| {
                let mut api = api.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                let alerts = std::mem::take(&mut api.alerts);
                let followed = std::mem::take(&mut api.followed);
                Update { snapshot: Snapshot::of(&api), show, terminals: api.hosting.store.terminals().to_vec(), alerts, followed }
            };
            let _ = publish.unbounded_send(take(&api, Vec::new()));
            while let Ok(job) = queue.recv() {
                // Several jobs queued behind one another publish once, after the last.
                let mut waiting = vec![job];
                let mut show = Vec::new();
                while let Some(next) = waiting.pop() {
                    {
                        let mut guard = api.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                        show.extend(next(&mut guard));
                    }
                    // In the order asked: whatever arrived meanwhile goes behind what is waiting.
                    let mut arrived: Vec<Job> = Vec::new();
                    while let Ok(more) = queue.try_recv() {
                        arrived.push(more);
                    }
                    arrived.reverse();
                    arrived.append(&mut waiting);
                    waiting = arrived;
                }
                if publish.unbounded_send(take(&api, show)).is_err() {
                    return;
                }
            }
        });
        (Store { jobs }, updates)
    }

    /// Asks the engine for something, off the interface's thread. An update follows.
    pub fn perform(&self, job: impl FnOnce(&mut Api) + Send + 'static) {
        let _ = self.jobs.send(Box::new(move |api| {
            job(api);
            None
        }));
    }

    /// Waits, for no longer than `limit`, until everything asked so far has been done: jobs
    /// run one at a time in the order asked, so a marker at the end is behind them all.
    pub fn drain(&self, limit: std::time::Duration) {
        let (done, waiting) = std::sync::mpsc::channel();
        self.perform(move |_| {
            let _ = done.send(());
        });
        let _ = waiting.recv_timeout(limit);
    }

    /// The same, for a job that ends with something to look at: the page it gives is shown.
    pub fn perform_showing(&self, job: impl FnOnce(&mut Api) -> Option<Page> + Send + 'static) {
        let _ = self.jobs.send(Box::new(job));
    }
}

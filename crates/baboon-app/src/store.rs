//! The engine behind the window. Everything slow (a scan, git, a network call) runs on one
//! worker thread, in the order asked; after each job the worker takes a snapshot of what the
//! window shows and hands it to the interface, which never waits on the engine and never reads
//! it while drawing. The socket's server answers through the same `Api`, one request at a time.

use baboon_core::models::{Project, WorktreeStatus};
use baboon_core::pods_page::{Group, LiveSummary, PodKind, PodSort, ProjectScope};
use baboon_core::window::MainView;
use baboon_server::api::Api;
use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

/// What the window draws from: values, taken off the engine in one go.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub projects: Vec<Project>,
    pub selected_project: Option<Uuid>,
    pub theme_id: String,
    pub favorite_themes: Vec<String>,
    pub zoom: f64,
    pub scope: ProjectScope,
    pub kind: PodKind,
    pub sort: PodSort,
    /// One group per project in scope, each in the order its scan gave.
    pub groups: Vec<Group>,
    pub statuses: HashMap<String, WorktreeStatus>,
    /// What is going on in a worktree, by its path; absent where nothing is.
    pub live: HashMap<String, LiveSummary>,
    /// The main pages in the bar now.
    pub available: Vec<MainView>,
}

impl Snapshot {
    pub fn of(api: &Api) -> Snapshot {
        let engine = &api.engine;
        let groups = engine.pod_groups();
        let mut statuses = HashMap::new();
        for pod in groups.iter().flat_map(|group| &group.pods) {
            for member in &pod.members {
                if let Some(status) = engine.status(&member.worktree.path) {
                    statuses.insert(member.worktree.path.clone(), status.clone());
                }
            }
        }
        Snapshot {
            projects: engine.state.projects.clone(),
            selected_project: engine.selected_project().map(|project| project.id),
            theme_id: engine.theme().id.to_string(),
            favorite_themes: engine.favorite_theme_ids(),
            zoom: engine.ui_zoom(),
            scope: engine.project_scope(),
            kind: engine.pods_kind(),
            sort: engine.pods_sort(),
            groups,
            statuses,
            live: HashMap::new(),
            available: engine.available_main_views(),
        }
    }

    pub fn project(&self, id: Uuid) -> Option<&Project> {
        self.projects.iter().find(|project| project.id == id)
    }

    pub fn selected(&self) -> Option<&Project> {
        self.selected_project.and_then(|id| self.project(id))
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

type Job = Box<dyn FnOnce(&mut Api) + Send>;

#[derive(Clone)]
pub struct Store {
    jobs: std::sync::mpsc::Sender<Job>,
}

impl Store {
    /// Starts the worker. The receiver gets a snapshot after every job, the first one at once.
    pub fn start(api: Arc<Mutex<Api>>) -> (Store, UnboundedReceiver<Snapshot>) {
        let (jobs, queue) = std::sync::mpsc::channel::<Job>();
        let (publish, snapshots): (UnboundedSender<Snapshot>, _) = unbounded();
        let _ = std::thread::Builder::new().name("sh.baboon.app.engine".into()).spawn(move || {
            let take = |api: &Mutex<Api>| Snapshot::of(&api.lock().unwrap_or_else(|poisoned| poisoned.into_inner()));
            let _ = publish.unbounded_send(take(&api));
            while let Ok(job) = queue.recv() {
                {
                    let mut guard = api.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    job(&mut guard);
                }
                // Several jobs queued behind one another publish once, after the last.
                let mut waiting = Vec::new();
                while let Ok(next) = queue.try_recv() {
                    waiting.push(next);
                }
                for next in waiting {
                    let mut guard = api.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    next(&mut guard);
                }
                if publish.unbounded_send(take(&api)).is_err() {
                    return;
                }
            }
        });
        (Store { jobs }, snapshots)
    }

    /// Asks the engine for something, off the interface's thread. A snapshot follows.
    pub fn perform(&self, job: impl FnOnce(&mut Api) + Send + 'static) {
        let _ = self.jobs.send(Box::new(job));
    }
}

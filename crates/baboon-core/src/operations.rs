//! Slow operations, shown step by step: what is being done, to what, each step with its log,
//! so that deleting a pod or renaming its folders visibly happens instead of silently taking
//! a while. The sheet shows the one that is `shown`; Hide only clears that, and the Activity
//! list (the toolbar's and the menu bar's) lists every one with its bar, Show, Abort and Clear.
//!
//! An operation's body writes through its `Log`; a `Log` that keeps nothing (`Log::silent`) is
//! what an agent's request over the API gets, whose answer goes back over the API and which is
//! not listed. Abort sets the operation's flag, which the body checks at each step
//! (`skip_if_cancelled`) and which a command under way can be handed (`Log::token`) to be
//! stopped rather than waited out. Aborting keeps what was done and marks the rest "Aborted".

use crate::engine::{Step, StepStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

/// A button the finished sheet offers (Show in Finder after a backup, Relaunch after a
/// restore), which also keeps the sheet up until it is pressed or closed. What it does is the
/// window's, by `action`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishAction {
    pub title: String,
    pub help: String,
    pub action: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Progress {
    pub id: Uuid,
    /// What is happening, while it does: "Deleting pod".
    pub title: String,
    /// What happened, once it is over: "Pod deleted".
    pub done_title: String,
    /// What it happens to: the pod's or the folder's name.
    pub subject: String,
    pub steps: Vec<Step>,
    pub is_finished: bool,
    /// Goes away by itself once every step is done, whatever the setting says: an operation
    /// that ends by showing its result somewhere else (a review ends in its agent's terminal).
    pub closes_when_done: bool,
    /// The pod the operation makes, for a creation: the sheet offers to open it once ready.
    pub pod: Option<(Uuid, String)>,
    pub finish_action: Option<FinishAction>,
    /// Abort was asked for. The operation stops at its next step and each step it did not
    /// reach says so.
    pub cancel_requested: bool,
    /// Seconds since 1970 when it began.
    pub started: f64,
}

impl Progress {
    pub fn new(title: &str, done_title: &str, subject: &str, steps: Vec<Step>) -> Progress {
        let started = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|since| since.as_secs_f64()).unwrap_or(0.0);
        Progress {
            id: Uuid::new_v4(),
            title: title.into(),
            done_title: done_title.into(),
            subject: subject.into(),
            steps,
            is_finished: false,
            closes_when_done: false,
            pod: None,
            finish_action: None,
            cancel_requested: false,
            started,
        }
    }

    /// Steps by their titles alone.
    pub fn titled(title: &str, done_title: &str, subject: &str, steps: &[&str]) -> Progress {
        Progress::new(
            title,
            done_title,
            subject,
            steps.iter().map(|each| Step { title: each.to_string(), status: StepStatus::Pending, log: Vec::new() }).collect(),
        )
    }

    pub fn has_failures(&self) -> bool {
        self.steps.iter().any(Step::is_failed)
    }

    /// How far along it is, for a progress bar: each step finished counts one, the one running half.
    pub fn fraction(&self) -> f64 {
        if self.is_finished {
            return 1.0;
        }
        if self.steps.is_empty() {
            return 0.0;
        }
        let done: f64 = self
            .steps
            .iter()
            .map(|step| match step.status {
                StepStatus::Pending => 0.0,
                StepStatus::Running => 0.5,
                StepStatus::Done | StepStatus::Failed(_) => 1.0,
            })
            .sum();
        (done / self.steps.len() as f64).min(0.99)
    }

    /// The step under way, or the last one reached.
    pub fn current_step(&self) -> Option<(usize, &Step)> {
        let index = self
            .steps
            .iter()
            .position(|step| step.status == StepStatus::Running)
            .or_else(|| self.steps.iter().rposition(|step| step.status != StepStatus::Pending))?;
        Some((index, &self.steps[index]))
    }

    /// What the operation's header says: under way, done, done with errors, or aborted.
    pub fn headline(&self) -> String {
        if !self.is_finished {
            return if self.cancel_requested { format!("{} — aborting…", self.title) } else { format!("{}…", self.title) };
        }
        if self.cancel_requested {
            return format!("{} — aborted", self.title);
        }
        if self.has_failures() {
            format!("{} — with errors", self.title)
        } else {
            self.done_title.clone()
        }
    }
}

#[derive(Default)]
struct Inner {
    operations: Vec<Progress>,
    shown: Option<Uuid>,
    tokens: Vec<(Uuid, Arc<AtomicBool>)>,
    /// Bumped on every change, so a view redraws only when there is something new.
    revision: u64,
}

impl Inner {
    fn index(&self, id: Uuid) -> Option<usize> {
        self.operations.iter().position(|each| each.id == id)
    }
}

/// Every operation the app has under way or has finished and not yet cleared.
#[derive(Clone, Default)]
pub struct Operations {
    inner: Arc<Mutex<Inner>>,
}

impl Operations {
    /// Starts showing an operation. A sheet already up for another operation gives way to this
    /// one; the other carries on under Activity. `present` false is an agent's request: nothing
    /// is listed. `in_sheet` false lists it under Activity without raising the sheet, for an
    /// operation whose own sheet shows its steps in place.
    pub fn begin(&self, progress: Progress, present: bool, in_sheet: bool) -> Log {
        if !present {
            return Log::silent();
        }
        let id = progress.id;
        let token = Arc::new(AtomicBool::new(false));
        let mut inner = self.inner.lock().unwrap();
        inner.operations.push(progress);
        inner.tokens.push((id, token.clone()));
        if in_sheet {
            inner.shown = Some(id);
        }
        inner.revision += 1;
        Log { store: Some(self.inner.clone()), id: Some(id), token }
    }

    pub fn list(&self) -> Vec<Progress> {
        self.inner.lock().unwrap().operations.clone()
    }

    pub fn get(&self, id: Uuid) -> Option<Progress> {
        let inner = self.inner.lock().unwrap();
        inner.index(id).map(|index| inner.operations[index].clone())
    }

    pub fn shown_id(&self) -> Option<Uuid> {
        self.inner.lock().unwrap().shown
    }

    /// The operation in the sheet.
    pub fn shown(&self) -> Option<Progress> {
        let inner = self.inner.lock().unwrap();
        let id = inner.shown?;
        inner.index(id).map(|index| inner.operations[index].clone())
    }

    /// Hide: the sheet goes, the operation carries on under Activity.
    pub fn hide(&self) {
        let mut inner = self.inner.lock().unwrap();
        if inner.shown.take().is_some() {
            inner.revision += 1;
        }
    }

    /// Puts an operation back in the sheet.
    pub fn show(&self, id: Uuid) -> bool {
        let mut inner = self.inner.lock().unwrap();
        if inner.index(id).is_none() {
            return false;
        }
        inner.shown = Some(id);
        inner.revision += 1;
        true
    }

    /// Abort: the operation stops at its next step and the command under way is cancelled.
    /// What was already done stays done, and the steps not reached say "Aborted".
    pub fn cancel(&self, id: Uuid) {
        let mut inner = self.inner.lock().unwrap();
        let Some(index) = inner.index(id).filter(|index| !inner.operations[*index].is_finished) else { return };
        inner.operations[index].cancel_requested = true;
        if let Some((_, token)) = inner.tokens.iter().find(|(each, _)| *each == id) {
            token.store(true, Ordering::SeqCst);
        }
        inner.revision += 1;
    }

    /// Forgets a finished operation: gone from the sheet and from Activity.
    pub fn dismiss(&self, id: Uuid) {
        let mut inner = self.inner.lock().unwrap();
        let Some(index) = inner.index(id).filter(|index| inner.operations[*index].is_finished) else { return };
        inner.operations.remove(index);
        if inner.shown == Some(id) {
            inner.shown = None;
        }
        inner.revision += 1;
    }

    /// Clear in the Activity list: every finished operation that is not on screen.
    pub fn dismiss_finished(&self) {
        let mut inner = self.inner.lock().unwrap();
        let shown = inner.shown;
        let before = inner.operations.len();
        inner.operations.retain(|each| !each.is_finished || Some(each.id) == shown);
        if inner.operations.len() != before {
            inner.revision += 1;
        }
    }

    /// How many are under way: the Activity button's count.
    pub fn running(&self) -> usize {
        self.inner.lock().unwrap().operations.iter().filter(|each| !each.is_finished).count()
    }

    pub fn revision(&self) -> u64 {
        self.inner.lock().unwrap().revision
    }
}

/// The steps of a slow operation, written into its record as they happen, or nowhere. Writes
/// go only to the operation they belong to, and stop once it has been dismissed.
#[derive(Clone)]
pub struct Log {
    store: Option<Arc<Mutex<Inner>>>,
    id: Option<Uuid>,
    token: Arc<AtomicBool>,
}

impl Log {
    /// A log that keeps nothing: for a caller with no sheet to show.
    pub fn silent() -> Log {
        Log { store: None, id: None, token: Arc::new(AtomicBool::new(false)) }
    }

    fn edit(&self, change: impl FnOnce(&mut Progress)) {
        let (Some(store), Some(id)) = (&self.store, self.id) else { return };
        let mut inner = store.lock().unwrap();
        if let Some(index) = inner.index(id) {
            change(&mut inner.operations[index]);
            inner.revision += 1;
        }
    }

    pub fn id(&self) -> Option<Uuid> {
        self.id
    }

    pub fn step(&self, index: usize, status: StepStatus) {
        self.edit(|progress| {
            if let Some(step) = progress.steps.get_mut(index) {
                step.status = status;
            }
        });
    }

    pub fn log(&self, index: usize, line: &str) {
        self.edit(|progress| {
            if let Some(step) = progress.steps.get_mut(index) {
                step.log.push(line.to_string());
            }
        });
    }

    pub fn offer(&self, action: FinishAction) {
        self.edit(|progress| progress.finish_action = Some(action));
    }

    pub fn set_pod(&self, project: Uuid, slug: &str) {
        self.edit(|progress| progress.pod = Some((project, slug.to_string())));
    }

    /// Writes a whole run's steps over the record's: for an operation the engine ran in one
    /// call and answered with its steps.
    pub fn mirror(&self, steps: &[Step]) {
        self.edit(|progress| progress.steps = steps.to_vec());
    }

    pub fn finish(&self) {
        // A token set under it (Abort) reads as aborted even when no step looked.
        let cancelled = self.token.load(Ordering::SeqCst);
        self.edit(|progress| {
            progress.is_finished = true;
            if cancelled {
                progress.cancel_requested = true;
            }
        });
        if let (Some(store), Some(id)) = (&self.store, self.id) {
            store.lock().unwrap().tokens.retain(|(each, _)| *each != id);
        }
    }

    /// The flag Abort sets: handed to a command under way so that it is stopped, not waited out.
    pub fn token(&self) -> Arc<AtomicBool> {
        self.token.clone()
    }

    /// Whether Abort was asked for.
    pub fn is_cancelled(&self) -> bool {
        self.token.load(Ordering::SeqCst)
    }

    /// At a step's start: when the operation has been aborted, marks the step as not done for
    /// that reason and answers true, and the caller goes on to the next.
    pub fn skip_if_cancelled(&self, index: usize) -> bool {
        if !self.is_cancelled() {
            return false;
        }
        self.step(index, StepStatus::Failed("Aborted".into()));
        true
    }
}

/// The steps of one repository operation as it goes: kept here for the caller's answer and
/// written to the operation's record (nowhere, for an agent's request, whose answer is this).
pub struct Steps {
    log: Log,
    pub steps: Vec<Step>,
}

impl Steps {
    pub fn new(log: Log, steps: Vec<Step>) -> Steps {
        Steps { log, steps }
    }

    pub fn status(&mut self, index: usize, value: StepStatus) {
        self.steps[index].status = value.clone();
        self.log.step(index, value);
    }

    pub fn log(&mut self, index: usize, line: &str) {
        self.steps[index].log.push(line.to_string());
        self.log.log(index, line);
    }

    pub fn fail(&mut self, index: usize, message: &str) {
        self.log(index, message);
        self.status(index, StepStatus::Failed(message.to_string()));
    }

    /// Marks every step from `index` on that has not started as not done, for `reason`.
    pub fn skip(&mut self, from: usize, reason: &str) {
        for index in from..self.steps.len() {
            if self.steps[index].status == StepStatus::Pending {
                self.status(index, StepStatus::Failed(reason.to_string()));
            }
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.log.is_cancelled()
    }

    /// At a step's start: aborted, every step left says so and the caller stops.
    pub fn aborted(&mut self, at: usize) -> bool {
        if !self.log.is_cancelled() {
            return false;
        }
        self.skip(at, "Aborted");
        true
    }
}

/// Runs an operation's body on a thread of its own, so the caller (the interface) is never
/// kept waiting; Abort reaches it through the log's token. The handle is for a test or a quit
/// that waits.
pub fn launch(work: impl FnOnce() + Send + 'static) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new().name("sh.baboon.app.operation".into()).spawn(work).expect("a thread for an operation")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hidden_operation_carries_on_in_the_list_and_can_be_aborted() {
        let operations = Operations::default();
        let log = operations.begin(Progress::titled("Doing", "Done", "it", &["one", "two"]), true, true);
        let id = operations.shown().unwrap().id;
        assert_eq!(log.id(), Some(id));

        operations.hide();
        assert!(operations.shown().is_none());
        assert_eq!(operations.list().iter().map(|each| each.id).collect::<Vec<_>>(), [id], "hidden, still listed");

        log.step(0, StepStatus::Done);
        let listed = operations.get(id).unwrap();
        assert_eq!(listed.steps[0].status, StepStatus::Done, "written while hidden");
        assert!((listed.fraction() - 0.5).abs() < 0.001);
        assert_eq!(listed.current_step().map(|(index, step)| (index, step.title.as_str())), Some((0, "one")));
        assert_eq!(listed.headline(), "Doing…");
        assert_eq!(operations.running(), 1);

        operations.cancel(id);
        assert!(log.is_cancelled() && log.token().load(Ordering::SeqCst));
        assert_eq!(operations.get(id).unwrap().headline(), "Doing — aborting…");
        assert!(log.skip_if_cancelled(1));
        assert_eq!(operations.get(id).unwrap().steps[1].status, StepStatus::Failed("Aborted".into()));
        log.finish();
        let finished = operations.get(id).unwrap();
        assert_eq!((finished.headline().as_str(), finished.fraction(), operations.running()), ("Doing — aborted", 1.0, 0));

        assert!(operations.show(id));
        assert_eq!(operations.shown_id(), Some(id));
        operations.dismiss(id);
        assert!(operations.list().is_empty() && operations.shown().is_none());
        assert!(!operations.show(id));
        // Written after it was dismissed: nowhere.
        log.log(0, "late");
        assert!(operations.list().is_empty());
    }

    #[test]
    fn a_new_operation_takes_the_sheet_and_the_other_stays_listed() {
        let operations = Operations::default();
        let first_log = operations.begin(Progress::titled("First", "", "", &[]), true, true);
        let first = operations.shown().unwrap().id;
        let _second = operations.begin(Progress::titled("Second", "", "", &[]), true, true);
        assert_eq!(operations.shown().unwrap().title, "Second");
        assert_eq!(operations.list().len(), 2);
        operations.dismiss_finished();
        assert_eq!(operations.list().len(), 2, "nothing finished, nothing cleared");
        operations.dismiss(first);
        assert_eq!(operations.list().len(), 2, "a running operation cannot be dismissed");
        // An operation an agent asked for over the API is not listed.
        let silent = operations.begin(Progress::titled("API", "", "", &["x"]), false, true);
        silent.step(0, StepStatus::Done);
        silent.finish();
        assert!(silent.id().is_none() && !silent.skip_if_cancelled(0));
        assert_eq!(operations.list().len(), 2);
        // One listed without the sheet leaves the sheet where it was.
        let quiet = operations.begin(Progress::titled("In place", "", "", &[]), true, false);
        assert_eq!((operations.shown().unwrap().title.as_str(), operations.list().len()), ("Second", 3));
        // Clear takes the finished ones that are not on screen.
        first_log.finish();
        quiet.finish();
        let revision = operations.revision();
        operations.dismiss_finished();
        assert_eq!(operations.list().iter().map(|each| each.title.as_str()).collect::<Vec<_>>(), ["Second"]);
        assert!(operations.revision() > revision);
        operations.cancel(first);
        assert_eq!(operations.list().len(), 1, "aborting what is gone does nothing");
    }

    #[test]
    fn the_header_says_how_it_ended_and_the_bar_how_far_it_is() {
        let mut progress = Progress::titled("Deleting pod", "Pod deleted", "fix-login", &["stop", "api", "web", "rescan"]);
        assert_eq!((progress.fraction(), progress.current_step()), (0.0, None));
        progress.steps[0].status = StepStatus::Done;
        progress.steps[1].status = StepStatus::Running;
        assert!((progress.fraction() - 0.375).abs() < 1e-9);
        assert_eq!(progress.current_step().unwrap().0, 1);
        for step in &mut progress.steps {
            step.status = StepStatus::Done;
        }
        assert_eq!(progress.fraction(), 0.99, "never full until it says it is finished");
        progress.is_finished = true;
        assert_eq!((progress.fraction(), progress.headline().as_str()), (1.0, "Pod deleted"));
        progress.steps[2].status = StepStatus::Failed("locked".into());
        assert!(progress.has_failures());
        assert_eq!(progress.headline(), "Deleting pod — with errors");
        assert_eq!(Progress::titled("Empty", "", "", &[]).fraction(), 0.0);
    }

    #[test]
    fn the_steps_of_a_run_are_kept_for_the_answer_and_written_to_the_record() {
        let operations = Operations::default();
        let progress = Progress::titled("Creating repository", "Repository ready", "tool", &["init", "commit", "github", "push"]);
        let log = operations.begin(progress.clone(), true, false);
        let mut run = Steps::new(log.clone(), progress.steps.clone());
        run.status(0, StepStatus::Done);
        run.log(1, "nothing to commit");
        run.fail(1, "git refused");
        assert!(!run.aborted(2));
        operations.cancel(progress.id);
        assert!(run.is_cancelled() && run.aborted(2));
        let aborted = StepStatus::Failed("Aborted".into());
        assert_eq!(
            run.steps.iter().map(|step| step.status.clone()).collect::<Vec<_>>(),
            [StepStatus::Done, StepStatus::Failed("git refused".into()), aborted.clone(), aborted]
        );
        log.offer(FinishAction { title: "Show in Finder".into(), help: "Reveals the folder".into(), action: "reveal".into() });
        log.set_pod(progress.id, "tool");
        log.finish();
        let record = operations.get(progress.id).unwrap();
        assert_eq!(record.steps, run.steps, "the sheet and the answer see the same steps");
        assert_eq!(record.steps[1].log, ["nothing to commit", "git refused"]);
        assert_eq!((record.finish_action.unwrap().action.as_str(), record.pod.unwrap().1.as_str()), ("reveal", "tool"));

        // An agent's request: the answer alone.
        let mut silent = Steps::new(Log::silent(), progress.steps.clone());
        silent.skip(1, "Not reached");
        assert_eq!(silent.steps[3].status, StepStatus::Failed("Not reached".into()));
        // A whole run mirrored at once.
        let whole = operations.begin(Progress::titled("Creating pod", "Pod ready", "x", &["api"]), true, true);
        whole.mirror(&run.steps);
        assert_eq!(operations.shown().unwrap().steps.len(), 4);
    }

    #[test]
    fn an_operation_launched_for_abort_is_stopped_through_its_token_not_waited_out() {
        let operations = Operations::default();
        let (store, began) = (operations.clone(), std::time::Instant::now());
        let handle = launch(move || {
            let log = store.begin(Progress::titled("Slow", "", "", &["wait"]), true, true);
            log.step(0, StepStatus::Running);
            let token = log.token();
            let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while !token.load(Ordering::SeqCst) && std::time::Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            log.step(0, StepStatus::Failed("Aborted".into()));
            log.finish();
        });
        while operations.list().is_empty() {
            std::thread::yield_now();
        }
        operations.cancel(operations.list()[0].id);
        handle.join().unwrap();
        assert!(began.elapsed().as_secs() < 5, "the wait was cancelled, not waited out");
        assert_eq!(operations.list()[0].headline(), "Slow — aborted");
    }
    fn project_with_a_repository(label: &str) -> (crate::engine::Engine, std::path::PathBuf) {
        let root = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("baboon-operations-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (project, home) = (root.join("proj"), root.join("home"));
        std::fs::create_dir_all(project.join("api")).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(project.join("api/README.md"), "x").unwrap();
        for arguments in
            [&["init", "-q", "-b", "main"][..], &["add", "."], &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "init"]]
        {
            assert!(std::process::Command::new("git").args(arguments).current_dir(project.join("api")).output().unwrap().status.success());
        }
        let id = "11111111-1111-1111-1111-111111111111";
        let state = serde_json::json!({
            "settings": { "themeID": "ember", "headroom": { "minimumFreeDiskGB": 0 } },
            "selectedProjectID": id,
            "projects": [{ "id": id, "name": "T", "rootPath": project, "createdAt": "2026-12-18T00:00:00Z", "worktreesSuffix": ".worktrees",
                "copyEnvFiles": false, "fetchBeforeCreate": false, "repos": [{ "name": "api" }] }],
            "pods": []
        });
        std::fs::write(home.join("state.json"), serde_json::to_vec(&state).unwrap()).unwrap();
        let mut engine = crate::engine::Engine::open(&home).unwrap();
        engine.refresh();
        (engine, root)
    }

    fn request(engine: &crate::engine::Engine, slug: &str) -> crate::engine::PodRequest {
        crate::engine::PodRequest {
            slug: slug.into(),
            name: slug.into(),
            branch: format!("b/{slug}"),
            issues: vec![],
            repos: engine.state.projects[0].repos.clone(),
            base_branch: String::new(),
        }
    }

    #[test]
    fn an_aborted_pod_creation_leaves_nothing_behind() {
        let (mut engine, root) = project_with_a_repository("aborted");
        let project = engine.state.projects[0].clone();
        let operations = Operations::default();
        let log = operations.begin(Progress::titled("Creating pod", "Pod ready", "gone", &["api"]), true, true);
        operations.cancel(log.id().unwrap());
        let steps = engine.create_pod_logged(project.id, &request(&engine, "gone"), &log);
        log.finish();
        let record = &operations.list()[0];
        assert_eq!(steps.iter().map(|step| step.status.clone()).collect::<Vec<_>>(), [StepStatus::Failed("Aborted".into())]);
        assert_eq!(record.steps, steps);
        assert!(record.cancel_requested && record.is_finished);
        assert!(!std::path::Path::new(&project.worktree_path("api", "gone")).exists());
        assert!(engine.state.pods.is_empty(), "no record for a pod that was never made");
        assert!(engine.pods().is_empty());

        // Not aborted: the same call makes the pod, and the sheet saw its steps.
        let log = operations.begin(Progress::titled("Creating pod", "Pod ready", "kept", &["api"]), true, true);
        let steps = engine.create_pod_logged(project.id, &request(&engine, "kept"), &log);
        log.finish();
        assert_eq!(steps[0].status, StepStatus::Done, "{steps:?}");
        assert_eq!(operations.shown().unwrap().headline(), "Pod ready");
        assert!(std::path::Path::new(&project.worktree_path("api", "kept")).exists());
        assert_eq!(engine.pods().len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn abort_stops_the_command_under_way_and_starts_no_other() {
        let flag = Arc::new(AtomicBool::new(false));
        let setter = flag.clone();
        let began = std::time::Instant::now();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(150));
            setter.store(true, Ordering::SeqCst);
        });
        let (first, second) = crate::shell::with_cancel(flag, || {
            let first = crate::shell::run("/bin/sh", &["-c", "exec sleep 30"], None, std::time::Duration::from_secs(60));
            let second = crate::shell::run("/bin/sh", &["-c", "echo never"], None, std::time::Duration::from_secs(60));
            (first, second)
        });
        assert!(began.elapsed().as_secs() < 10, "killed, not waited out");
        let first = first.unwrap();
        assert!(first.exit_code != 0 && !first.timed_out);
        assert_eq!(second.unwrap_err().kind(), std::io::ErrorKind::Interrupted, "nothing is started once aborted");
        // Outside the operation the flag is not in force.
        assert_eq!(crate::shell::run("/bin/sh", &["-c", "echo free"], None, std::time::Duration::from_secs(10)).unwrap().stdout, "free");
    }
}

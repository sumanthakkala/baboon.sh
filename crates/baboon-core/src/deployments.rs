//! Git Ops: what is deployed where, and how far behind the branch it is — read out of GitHub
//! Actions. The model is pure (no I/O); `repo_state` and `dispatch` at the end are the only
//! parts that talk to GitHub, through the same client and token as everything else.
//!
//!  - `GET  /repos/{slug}`                             default branch and web URL
//!  - `GET  /repos/{slug}/actions/workflows`           the workflow list
//!  - `GET  /repos/{slug}/actions/workflows/{id}/runs` deployed SHA and health, per target
//!  - `GET  /repos/{slug}/commits`                     the commit window
//!  - `POST /repos/{slug}/actions/workflows/{id}/dispatches`   deploy this branch now

use crate::board::github_repos;
use crate::engine::Engine;
use crate::github::{GitHub, GitHubError};
use crate::http::{self, Request};
use crate::time;
use serde_json::{json, Value};
use std::collections::HashMap;

// MARK: Environments

/// The two environments the timeline tracks: `int` = staging, `prod` = live.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Env {
    Int,
    Prod,
}

impl Env {
    pub const ALL: [Env; 2] = [Env::Int, Env::Prod];

    pub fn raw(self) -> &'static str {
        match self {
            Env::Int => "int",
            Env::Prod => "prod",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Env::Int => "INT",
            Env::Prod => "PROD",
        }
    }
}

/// State of the most recent deploy run for one (app, environment) pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Health {
    Success,
    Failure,
    InProgress,
    Queued,
    #[default]
    Unknown,
    /// This app asked GitHub for the deploy and GitHub has not listed the run yet — the first
    /// few seconds of every deploy started from here.
    Dispatched,
}

impl Health {
    /// Dispatched, queued and running all mean "a deploy is happening right now".
    pub fn is_running(self) -> bool {
        matches!(self, Health::InProgress | Health::Queued | Health::Dispatched)
    }
}

// MARK: Raw runs

/// A workflow run trimmed to what the timeline needs. Runs arrive newest first.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WorkflowRun {
    pub head_sha: String,
    /// "completed", "in_progress", "queued", "requested", "waiting", "pending"
    pub status: String,
    /// "success", "failure", "cancelled", "skipped", … none while the run is not completed.
    pub conclusion: Option<String>,
    pub created_at: Option<f64>,
    pub run_url: String,
    /// First line of the run's head commit message, when GitHub sent one.
    pub subject: Option<String>,
    /// Last change to the run; for a completed run, when it finished.
    pub updated_at: Option<f64>,
}

/// One workflow as GitHub lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowMeta {
    pub id: u64,
    pub name: String,
    pub state: String,
    /// ".github/workflows/deploy.yml" — the web Actions page is keyed by the file name.
    pub path: Option<String>,
}

// MARK: Deploy pointers

/// A deploy pointer that currently lands on a commit, drawn as a badge in the timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marker {
    pub app: String,
    pub env: Env,
    /// False when a newer deploy run for this target failed.
    pub healthy: bool,
    /// True when this is an in-flight deploy heading to the commit, not the live one.
    pub deploying: bool,
}

impl Marker {
    pub fn id(&self) -> String {
        format!("{}/{}/{}", self.app, self.env.raw(), if self.deploying { "deploying" } else { "live" })
    }
}

/// One commit on the repo's default branch.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CommitRow {
    pub sha: String,
    /// First line of the commit message.
    pub message: String,
    pub author_login: Option<String>,
    pub author_name: Option<String>,
    pub committed_at: Option<f64>,
    pub url: String,
    /// The deploy pointers that currently sit on this commit.
    pub markers: Vec<Marker>,
}

impl CommitRow {
    pub fn short_sha(&self) -> String {
        self.sha.chars().take(7).collect()
    }

    /// Who to show: the GitHub handle when there is one, else the committer's name.
    pub fn author(&self) -> Option<&str> {
        self.author_login.as_deref().or(self.author_name.as_deref())
    }
}

/// Current state of one (app, environment) deploy pointer.
#[derive(Debug, Clone, PartialEq)]
pub struct EnvDeploy {
    pub app: String,
    pub env: Env,
    /// Head of the latest *successful* run — what is live.
    pub sha: Option<String>,
    /// Commit subject for that SHA, when the run carried one.
    pub subject: Option<String>,
    pub deployed_at: Option<f64>,
    pub run_url: Option<String>,
    /// State of the *most recent* run, which may be a newer failed or in-flight deploy.
    pub latest_status: Health,
    pub latest_sha: Option<String>,
    pub latest_run_url: Option<String>,
    /// Index of `latest_sha` in the commit list; none when it is outside the window.
    pub latest_behind_by: Option<usize>,
    /// True only when the most recent meaningful run is the successful one.
    pub healthy: bool,
    /// Commits on the default branch newer than this pointer (0 = at the tip); none out of window.
    pub behind_by: Option<usize>,
    pub workflow_name: String,
    pub workflow_id: u64,
    /// When the latest meaningful run was created — or, while dispatched, when this app asked
    /// for it. The clock on the "deploying" chip counts from here.
    pub latest_run_at: Option<f64>,
    /// When the latest meaningful run finished, if it has.
    pub latest_finished_at: Option<f64>,
    /// Creation time of the newest run of any status, noise included. A dispatch is known to
    /// have registered once a run at least this new exists.
    pub newest_run_at: Option<f64>,
    /// The workflow file's path in the repo, for linking to its Actions page.
    pub workflow_path: Option<String>,
}

impl EnvDeploy {
    pub fn new(app: &str, env: Env, workflow_name: &str, workflow_id: u64) -> EnvDeploy {
        EnvDeploy {
            app: app.to_string(),
            env,
            sha: None,
            subject: None,
            deployed_at: None,
            run_url: None,
            latest_status: Health::Unknown,
            latest_sha: None,
            latest_run_url: None,
            latest_behind_by: None,
            healthy: false,
            behind_by: None,
            workflow_name: workflow_name.to_string(),
            workflow_id,
            latest_run_at: None,
            latest_finished_at: None,
            newest_run_at: None,
            workflow_path: None,
        }
    }

    pub fn id(&self) -> String {
        format!("{}/{}", self.app, self.env.raw())
    }

    pub fn short_sha(&self) -> Option<String> {
        self.sha.as_ref().map(|s| s.chars().take(7).collect())
    }

    pub fn latest_short_sha(&self) -> Option<String> {
        self.latest_sha.as_ref().map(|s| s.chars().take(7).collect())
    }

    /// A deploy is on its way to a commit that is not the live one.
    pub fn is_deploying(&self) -> bool {
        self.latest_status.is_running()
    }

    pub fn is_failing(&self) -> bool {
        self.latest_status == Health::Failure
    }

    /// Dispatched from this app and not yet listed by GitHub.
    pub fn is_awaiting_run(&self) -> bool {
        self.latest_status == Health::Dispatched
    }

    /// True for a few minutes (180 s) after the newest run landed, so the row can say
    /// "deployed" instead of silently swapping one SHA for another.
    pub fn landed_recently(&self, now: f64) -> bool {
        self.latest_status == Health::Success && self.latest_finished_at.is_some_and(|at| now - at < 180.0)
    }

    /// Whether the status chip has anything to say right now.
    pub fn has_live_status(&self, now: f64) -> bool {
        self.is_deploying() || self.is_failing() || self.landed_recently(now)
    }

    /// The workflow's Actions page on GitHub — where a run will appear before it has a URL.
    pub fn actions_url(&self, repo_url: &str) -> String {
        match self.workflow_path.as_deref().and_then(|p| p.split('/').rfind(|part| !part.is_empty())) {
            Some(file) => format!("{repo_url}/actions/workflows/{file}"),
            None => format!("{repo_url}/actions"),
        }
    }
}

/// A deploy this app dispatched. GitHub answers the dispatch before it lists the run, so for a
/// few seconds the only record of the deploy is this. `apply_pending` turns it into on-screen
/// state until a run at least this new shows up.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingDeploy {
    pub slug: String,
    pub app: String,
    pub env: Env,
    pub workflow_id: u64,
    pub dispatched_at: f64,
}

impl PendingDeploy {
    pub fn id(&self) -> String {
        format!("{}/{}/{}", self.slug, self.app, self.env.raw())
    }
}

/// An app deployed from a repo, with its int and prod pointers.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub app: String,
    pub int: Option<EnvDeploy>,
    pub prod: Option<EnvDeploy>,
    /// Commits int leads prod by; none when the two are not comparable inside the window.
    pub int_ahead_of_prod: Option<i64>,
}

impl Target {
    pub fn deploy(&self, env: Env) -> Option<&EnvDeploy> {
        match env {
            Env::Int => self.int.as_ref(),
            Env::Prod => self.prod.as_ref(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Error,
    Warning,
    Info,
}

/// Something worth saying about a repo that is not a failure of the whole view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeployNotice {
    pub level: Level,
    pub message: String,
    /// Groups notices this app adds on top of a fetch, so it can replace its own without
    /// touching the service's.
    pub tag: Option<String>,
}

/// Everything the Git Ops tab shows for one repository.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RepoDeployState {
    /// "owner/name" on GitHub.
    pub slug: String,
    pub default_branch: String,
    pub repo_url: String,
    pub commits: Vec<CommitRow>,
    pub targets: Vec<Target>,
    pub notices: Vec<DeployNotice>,
    pub fetched_at: f64,
}

impl RepoDeployState {
    /// Every (app, env) pointer, in card order.
    pub fn deploys(&self) -> Vec<EnvDeploy> {
        self.targets.iter().flat_map(|t| [t.int.clone(), t.prod.clone()]).flatten().collect()
    }

    /// True while any app of this repo has a deploy in flight — the view polls faster then.
    pub fn is_deploying(&self) -> bool {
        self.deploys().iter().any(EnvDeploy::is_deploying)
    }

    /// True while a deploy dispatched from this app has not been listed by GitHub yet — the
    /// view polls fastest then, because that is the moment the user is watching for.
    pub fn is_awaiting_run(&self) -> bool {
        self.deploys().iter().any(EnvDeploy::is_awaiting_run)
    }
}

// MARK: Which workflows deploy what

/// A workflow resolved to the (app, environment) it ships.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTarget {
    pub app: String,
    pub env: Env,
    pub workflow_id: u64,
    pub workflow_name: String,
    pub workflow_path: Option<String>,
}

const PROD_WORDS: &[&str] = &["prod", "production", "release", "live"];
const INT_WORDS: &[&str] = &["int", "integration", "integ", "staging", "stage", "dev", "develop", "qa", "sandbox", "preview"];
const DEPLOY_WORDS: &[&str] = &["deploy", "cd", "continuous deployment", "publish", "ship"];
const NOISE_WORDS: &[&str] =
    &["deploy", "cd", "ci", "continuous deployment", "continuous", "deployment", "publish", "ship", "release", "to", "the"];

fn is_word_char(c: char) -> bool {
    c.is_alphabetic() || c.is_numeric()
}

/// Lower-cased words, with the em/en dashes GitHub workflow names like using treated as gaps.
fn words(name: &str) -> Vec<String> {
    name.to_lowercase().split(|c| !is_word_char(c)).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

/// The environment a workflow name names, or none for neither. Prod wins if a name says both.
pub fn classify_env(name: &str) -> Option<Env> {
    let words = words(name);
    if words.iter().any(|w| PROD_WORDS.contains(&w.as_str())) {
        return Some(Env::Prod);
    }
    words.iter().any(|w| INT_WORDS.contains(&w.as_str())).then_some(Env::Int)
}

/// Whether a workflow name reads like a deploy at all.
pub fn looks_like_deploy(name: &str) -> bool {
    let words = words(name);
    if words.iter().any(|w| DEPLOY_WORDS.contains(&w.as_str())) {
        return true;
    }
    // "continuous deployment" and friends: a phrase rather than a single word.
    let joined = words.join(" ");
    DEPLOY_WORDS.iter().any(|phrase| phrase.contains(' ') && joined.contains(phrase))
}

/// Best-effort app label from a deploy workflow name, for auto-detected repos.
/// "CD — Billing (Production)" -> "Billing"
pub fn app_label(name: &str) -> String {
    // Anything in brackets is an environment aside, not part of the app's name.
    let (mut outside, mut depth) = (String::new(), 0usize);
    for c in name.chars() {
        match c {
            '(' => {
                depth += 1;
                outside.push(' ');
            }
            ')' => {
                depth = depth.saturating_sub(1);
                outside.push(' ');
            }
            _ if depth == 0 => outside.push(c),
            _ => {}
        }
    }
    let dropped = |word: &str| {
        let word = word.to_lowercase();
        PROD_WORDS.contains(&word.as_str()) || INT_WORDS.contains(&word.as_str()) || NOISE_WORDS.contains(&word.as_str())
    };
    let kept: Vec<&str> = outside.split(|c| !is_word_char(c)).filter(|w| !w.is_empty() && !dropped(w)).collect();
    if kept.is_empty() {
        "App".into()
    } else {
        kept.join(" ")
    }
}

/// A repo's deploy targets, detected from the names of its active workflows: a workflow counts
/// when its name reads like a deploy and says which environment it ships to.
pub fn resolve_targets(workflows: &[WorkflowMeta]) -> Vec<ResolvedTarget> {
    let resolved = |app: String, env, w: &WorkflowMeta| ResolvedTarget {
        app,
        env,
        workflow_id: w.id,
        workflow_name: w.name.clone(),
        workflow_path: w.path.clone(),
    };
    workflows
        .iter()
        .filter(|w| w.state == "active" && looks_like_deploy(&w.name))
        .filter_map(|w| Some(resolved(app_label(&w.name), classify_env(&w.name)?, w)))
        .collect()
}

// MARK: Building the timeline

const RUNNING_STATUSES: &[&str] = &["in_progress", "queued", "requested", "waiting", "pending"];
const FAILED_CONCLUSIONS: &[&str] = &["failure", "timed_out", "startup_failure"];

fn succeeded(run: &WorkflowRun) -> bool {
    run.status == "completed" && run.conclusion.as_deref() == Some("success")
}

fn failed(run: &WorkflowRun) -> bool {
    FAILED_CONCLUSIONS.contains(&run.conclusion.as_deref().unwrap_or(""))
}

/// A run counts towards health when it actually attempted a deploy: it is running now, or it
/// concluded success or failure. Skipped, cancelled, neutral and stale runs are noise
/// (path-filtered, or superseded by concurrency) and say nothing about the current state.
pub fn is_meaningful(run: &WorkflowRun) -> bool {
    if run.status != "completed" {
        return RUNNING_STATUSES.contains(&run.status.as_str());
    }
    run.conclusion.as_deref() == Some("success") || failed(run)
}

pub fn health(run: Option<&WorkflowRun>) -> Health {
    let Some(run) = run else { return Health::Unknown };
    if run.status != "completed" {
        return if run.status == "in_progress" { Health::InProgress } else { Health::Queued };
    }
    if run.conclusion.as_deref() == Some("success") {
        Health::Success
    } else if failed(run) {
        Health::Failure
    } else {
        Health::Unknown
    }
}

/// The deployed SHA and health for one (app, env) from its recent runs, newest first.
/// Deployed SHA = head of the latest successful run; `healthy` is true only when that success
/// is also the latest meaningful run, so a newer failure or in-flight deploy shows up.
pub fn summarize(target: &ResolvedTarget, runs: &[WorkflowRun]) -> EnvDeploy {
    let latest = runs.iter().find(|r| is_meaningful(r));
    let success = runs.iter().find(|r| succeeded(r));
    EnvDeploy {
        sha: success.map(|r| r.head_sha.clone()),
        subject: success.and_then(|r| r.subject.clone()),
        deployed_at: success.and_then(|r| r.created_at),
        run_url: success.map(|r| r.run_url.clone()),
        latest_status: health(latest),
        latest_sha: latest.map(|r| r.head_sha.clone()),
        latest_run_url: latest.map(|r| r.run_url.clone()),
        healthy: latest.is_some_and(succeeded),
        latest_run_at: latest.and_then(|r| r.created_at),
        latest_finished_at: latest.filter(|r| r.status == "completed").and_then(|r| r.updated_at),
        newest_run_at: runs.first().and_then(|r| r.created_at),
        workflow_path: target.workflow_path.clone(),
        ..EnvDeploy::new(&target.app, target.env, &target.workflow_name, target.workflow_id)
    }
}

/// Attaches deploy markers to the commits and works out the behind/ahead counts.
/// `commits` must be newest first (index 0 = tip of the default branch).
pub fn annotate(commits: &[CommitRow], deploys: &[EnvDeploy]) -> (Vec<CommitRow>, Vec<Target>) {
    let mut index_by_sha: HashMap<&str, usize> = HashMap::new();
    for (index, commit) in commits.iter().enumerate() {
        index_by_sha.entry(commit.sha.as_str()).or_insert(index);
    }
    let index_of = |sha: &Option<String>| sha.as_deref().and_then(|s| index_by_sha.get(s).copied());

    // behind_by is the position in the list (0 = tip), none when the SHA is out of the window.
    let mut deploys = deploys.to_vec();
    for deploy in &mut deploys {
        deploy.behind_by = index_of(&deploy.sha);
        deploy.latest_behind_by = index_of(&deploy.latest_sha);
    }
    let mut annotated: Vec<CommitRow> = commits.iter().map(|row| CommitRow { markers: Vec::new(), ..row.clone() }).collect();
    for deploy in &deploys {
        // The live (or last-good) head. "Healthy" here means no newer *failed* run on top — a
        // deploy in flight is not unhealthy.
        if let Some(index) = deploy.behind_by {
            let healthy = deploy.latest_status != Health::Failure;
            annotated[index].markers.push(Marker { app: deploy.app.clone(), env: deploy.env, healthy, deploying: false });
        }
        // A deploy on its way to some other commit.
        if let Some(index) = deploy.latest_behind_by.filter(|_| deploy.is_deploying() && deploy.latest_sha != deploy.sha) {
            annotated[index].markers.push(Marker { app: deploy.app.clone(), env: deploy.env, healthy: true, deploying: true });
        }
    }
    let mut targets: Vec<Target> = Vec::new();
    for deploy in deploys {
        let index = targets.iter().position(|t| t.app == deploy.app).unwrap_or_else(|| {
            targets.push(Target { app: deploy.app.clone(), int: None, prod: None, int_ahead_of_prod: None });
            targets.len() - 1
        });
        match deploy.env {
            Env::Int => targets[index].int = Some(deploy),
            Env::Prod => targets[index].prod = Some(deploy),
        }
    }
    for target in &mut targets {
        let behind = |deploy: &Option<EnvDeploy>| deploy.as_ref().and_then(|d| d.behind_by);
        if let (Some(int), Some(prod)) = (behind(&target.int), behind(&target.prod)) {
            // prod sits deeper in history; the gap is what int leads by.
            target.int_ahead_of_prod = Some(prod as i64 - int as i64);
        }
    }
    (annotated, targets)
}

// MARK: Deploys this app started

/// GitHub lists a dispatched run within seconds. A dispatch older than this with no run to show
/// for it is presumed lost, and the row stops claiming a deploy is starting.
pub const DISPATCH_GRACE: f64 = 180.0;
/// How long a lost dispatch stays on screen as a warning before it is forgotten.
pub const LOST_DISPATCH_TTL: f64 = 600.0;
/// Clock skew between this Mac and GitHub that still lets a run count as the dispatch's.
pub const DISPATCH_CLOCK_TOLERANCE: f64 = 90.0;
pub const LOST_DISPATCH_TAG: &str = "lost-dispatch";

/// Lays this app's own dispatches over a repo's fetched state.
///
/// A dispatch that GitHub has since listed (a run at least as new as it) is simply dropped: the
/// run tells the story from here. One GitHub has not listed yet becomes a dispatched pointer
/// heading for the branch tip — the same chip, marker and hollow node a queued run gets, so the
/// deploy is on screen from the click. One past `DISPATCH_GRACE` turns into a warning, and is
/// forgotten after `LOST_DISPATCH_TTL`.
///
/// Returns the state to show and the dispatches still worth remembering (this repo's only).
pub fn apply_pending(pending: &[PendingDeploy], state: &RepoDeployState, now: f64) -> (RepoDeployState, Vec<PendingDeploy>) {
    let mut deploys = state.deploys();
    let mut notices: Vec<DeployNotice> = state.notices.iter().filter(|n| n.tag.as_deref() != Some(LOST_DISPATCH_TAG)).cloned().collect();
    let mut remaining = Vec::new();
    let mut changed = false;
    for dispatch in pending.iter().filter(|p| p.slug == state.slug) {
        // The target has gone (workflow renamed, config changed): nothing to lay it over.
        let Some(deploy) = deploys.iter_mut().find(|d| d.app == dispatch.app && d.env == dispatch.env) else { continue };
        // Registered: GitHub lists a run created at or after the dispatch. Any status counts, a
        // cancelled run included — the dispatch did land, it just did not deploy.
        if deploy.newest_run_at.is_some_and(|at| at >= dispatch.dispatched_at - DISPATCH_CLOCK_TOLERANCE) {
            continue;
        }
        let age = now - dispatch.dispatched_at;
        if age < DISPATCH_GRACE {
            deploy.latest_status = Health::Dispatched;
            deploy.latest_sha = state.commits.first().map(|c| c.sha.clone());
            deploy.latest_run_at = Some(dispatch.dispatched_at);
            deploy.latest_finished_at = None;
            deploy.latest_run_url = Some(deploy.actions_url(&state.repo_url));
            deploy.healthy = false;
            changed = true;
            remaining.push(dispatch.clone());
        } else if age < LOST_DISPATCH_TTL {
            notices.push(DeployNotice {
                level: Level::Warning,
                message: format!(
                    "GitHub accepted the {} deploy of {} at {} but never listed a run for it. Check the Actions page before deploying again.",
                    dispatch.env.label(),
                    dispatch.app,
                    time::local_short_time(dispatch.dispatched_at)
                ),
                tag: Some(LOST_DISPATCH_TAG.into()),
            });
            remaining.push(dispatch.clone());
        }
    }
    let mut out = state.clone();
    out.notices = notices;
    if changed {
        (out.commits, out.targets) = annotate(&state.commits, &deploys);
    }
    (out, remaining)
}

// MARK: Parsing

fn first_line(text: Option<&str>) -> Option<String> {
    let line = text?.split('\n').next()?.trim_matches(|c| c == ' ' || c == '\t');
    (!line.is_empty()).then(|| line.to_string())
}

pub fn parse_run(json: &Value) -> Option<WorkflowRun> {
    Some(WorkflowRun {
        head_sha: json["head_sha"].as_str()?.to_string(),
        status: json["status"].as_str()?.to_string(),
        conclusion: json["conclusion"].as_str().map(str::to_string),
        created_at: json["created_at"].as_str().and_then(time::parse_iso),
        run_url: json["html_url"].as_str().unwrap_or("").to_string(),
        subject: first_line(json["head_commit"]["message"].as_str()),
        updated_at: json["updated_at"].as_str().and_then(time::parse_iso),
    })
}

pub fn parse_commit(json: &Value) -> Option<CommitRow> {
    let author = &json["commit"]["author"];
    Some(CommitRow {
        sha: json["sha"].as_str()?.to_string(),
        message: first_line(json["commit"]["message"].as_str()).unwrap_or_default(),
        author_login: json["author"]["login"].as_str().map(str::to_string),
        author_name: author["name"].as_str().map(str::to_string),
        committed_at: author["date"].as_str().and_then(time::parse_iso),
        url: json["html_url"].as_str().unwrap_or("https://github.com").to_string(),
        markers: Vec::new(),
    })
}

/// Percent-encoding for a query *value*: `/` and `+` are unsafe there even though a query
/// permits them, and branch names contain slashes.
pub fn query_value(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"!$'()*,-.:;@_~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

// MARK: GitHub

/// Commits of history to pull; comfortably covers normal int↔prod drift.
pub const COMMIT_WINDOW: usize = 60;
/// Recent runs to scan per workflow when looking for the latest success.
pub const RUNS_PER_WORKFLOW: usize = 15;

/// One repository's deployment timeline, assembled from GitHub Actions.
pub fn repo_state(github: &GitHub, slug: &str, now: f64) -> Result<RepoDeployState, GitHubError> {
    let object = |path: String| -> Result<Value, GitHubError> {
        let json = github.get_json(&path)?;
        if json.is_object() {
            Ok(json)
        } else {
            Err(GitHubError::plain(format!("GitHub sent something unexpected for {path}.")))
        }
    };
    let meta = object(format!("/repos/{slug}"))?;
    let branch = meta["default_branch"].as_str().filter(|b| !b.is_empty()).unwrap_or("main").to_string();
    let repo_url = meta["html_url"].as_str().map(str::to_string).unwrap_or_else(|| format!("https://github.com/{slug}"));

    let listed = object(format!("/repos/{slug}/actions/workflows?per_page=100"))?;
    let workflows: Vec<WorkflowMeta> = listed["workflows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| {
            Some(WorkflowMeta {
                id: w["id"].as_u64()?,
                name: w["name"].as_str()?.to_string(),
                state: w["state"].as_str().unwrap_or("active").to_string(),
                path: w["path"].as_str().map(str::to_string),
            })
        })
        .collect();
    let targets = resolve_targets(&workflows);

    // One request per target, in parallel; a single failing workflow must not sink the view.
    let encoded = query_value(&branch);
    let deploys: Vec<EnvDeploy> = std::thread::scope(|scope| {
        let reads: Vec<_> = targets
            .iter()
            .map(|target| {
                let path =
                    format!("/repos/{slug}/actions/workflows/{}/runs?branch={encoded}&per_page={RUNS_PER_WORKFLOW}", target.workflow_id);
                scope.spawn(move || {
                    let json = github.get_json(&path).ok();
                    let runs: Vec<WorkflowRun> =
                        json.as_ref().and_then(|j| j["workflow_runs"].as_array()).into_iter().flatten().filter_map(parse_run).collect();
                    summarize(target, &runs)
                })
            })
            .collect();
        reads.into_iter().zip(&targets).map(|(read, target)| read.join().unwrap_or_else(|_| summarize(target, &[]))).collect()
    });

    let mut notices = Vec::new();
    let mut commits = Vec::new();
    let path = format!("/repos/{slug}/commits?sha={encoded}&per_page={COMMIT_WINDOW}");
    match github.get_json(&path) {
        Ok(Value::Array(list)) => commits = list.iter().filter_map(parse_commit).collect(),
        Ok(_) => return Err(GitHubError::plain(format!("GitHub sent something unexpected for {path}."))),
        Err(error) if error.status == 403 || error.status == 404 => notices.push(DeployNotice {
            level: Level::Error,
            message: format!(
                "GitHub would not hand over {slug}'s commits (HTTP {}), so the timeline is empty. The deploy pointers above come from the Actions API and still work.",
                error.status
            ),
            tag: None,
        }),
        Err(error) => return Err(error),
    }
    let (commits, annotated) = annotate(&commits, &deploys);
    if targets.is_empty() {
        notices.push(DeployNotice {
            level: Level::Info,
            message: format!("No int/prod deploy workflows were found in {slug}."),
            tag: None,
        });
    }
    Ok(RepoDeployState { slug: slug.to_string(), default_branch: branch, repo_url, commits, targets: annotated, notices, fetched_at: now })
}

/// `workflow_dispatch` for one deploy workflow on a ref: "ship this branch to this env now".
pub fn dispatch(github: &GitHub, slug: &str, workflow_id: u64, git_ref: &str) -> Result<(), GitHubError> {
    let url = format!("{}/repos/{slug}/actions/workflows/{workflow_id}/dispatches", github.api_base());
    let request = github
        .request(Request::post(url, json!({ "ref": git_ref }).to_string().into_bytes()), "application/vnd.github+json")
        .header("Content-Type", "application/json");
    let response = http::send(&request).map_err(GitHubError::plain)?;
    if response.is_success() {
        return Ok(());
    }
    let status = response.status;
    let detail = response.json().and_then(|j| j["message"].as_str().map(str::to_string));
    let message = match status {
        401 => "GitHub rejected the token.".to_string(),
        403 => format!(
            "GitHub refused the deploy: {}. The token needs the `workflow` scope and write access to the repository.",
            detail.as_deref().unwrap_or("no access")
        ),
        404 => "GitHub could not find that workflow (404). It may have been renamed or removed; Refresh to reload the list.".to_string(),
        422 => format!(
            "GitHub rejected the deploy: {}. The workflow probably has no `workflow_dispatch` trigger, or requires inputs this app does not send.",
            detail.as_deref().unwrap_or("unprocessable")
        ),
        _ => format!("GitHub answered HTTP {status} to the deploy request{}", detail.map(|d| format!(": {d}")).unwrap_or_else(|| ".".into())),
    };
    Err(GitHubError { status, message, unauthorized: status == 401 })
}

// MARK: In the app

/// What Git Ops holds between reads of GitHub, by repository slug.
#[derive(Debug, Default)]
pub struct Board {
    pub states: HashMap<String, RepoDeployState>,
    pub errors: HashMap<String, String>,
    polled_at: HashMap<String, f64>,
    /// Deploys dispatched from here that GitHub has not listed yet.
    pub pending: Vec<PendingDeploy>,
}

impl Engine {
    /// The project's repositories that have a GitHub origin, in the Repositories view's order
    /// (pinned first). One row each in Git Ops; a repo without a GitHub remote has nothing to show.
    pub fn git_ops_repo_names(&self) -> Vec<String> {
        let (Some(project), Some(scan)) = (self.selected_project(), self.scan()) else { return Vec::new() };
        let known = github_repos(scan);
        let ordered = project.repos.iter().filter(|r| r.pinned).chain(project.repos.iter().filter(|r| !r.pinned));
        ordered.map(|r| r.name.clone()).filter(|name| known.contains_key(name)).collect()
    }

    /// "owner/name" on GitHub for one of the selected project's repositories.
    pub fn github_slug(&self, repo_name: &str) -> Option<String> {
        github_repos(self.scan()?).remove(repo_name)
    }

    /// Loads a repository's deployment timeline. Without `force` an answer newer than `max_age`
    /// is kept, so switching between repositories is instant and the poll is cheap. A failure
    /// keeps what was shown and is remembered in words.
    pub fn refresh_deployments(&mut self, github: &Result<GitHub, String>, repo_name: &str, force: bool, max_age: f64, now: f64) {
        let Some(slug) = self.github_slug(repo_name) else { return };
        if !force && self.deploys.states.get(&slug).is_some_and(|have| now - have.fetched_at < max_age) {
            return;
        }
        let read = match github {
            Ok(client) => repo_state(client, &slug, now).map_err(|e| e.message),
            Err(why) => Err(why.clone()),
        };
        self.take_deployments(&slug, read, now);
    }

    /// Keeps what a read of one repository came back with: a caller that reads off the
    /// engine's thread (`repo_state` waits on GitHub) hands the answer in here. A failure
    /// leaves the last good timeline on screen and is said beside it.
    pub fn take_deployments(&mut self, slug: &str, read: Result<RepoDeployState, String>, now: f64) {
        self.deploys.polled_at.insert(slug.to_string(), now);
        match read {
            Ok(state) => {
                self.deploys.states.insert(slug.to_string(), state);
                self.deploys.errors.remove(slug);
                self.apply_pending_deploys(slug, now);
            }
            Err(message) => {
                self.deploys.errors.insert(slug.to_string(), message);
            }
        }
    }

    /// How often Git Ops re-reads a repo while it is on screen: every few seconds right after a
    /// deploy is dispatched, because the run appears within seconds and that is the moment being
    /// watched; quicker than idle while a run is in flight; a minute otherwise.
    pub fn deploy_poll_interval(&self, slug: &str) -> f64 {
        match self.deploys.states.get(slug) {
            Some(have) if have.is_awaiting_run() => 5.0,
            Some(have) if have.is_deploying() => 15.0,
            _ => 60.0,
        }
    }

    /// One tick of the Git Ops poll: reloads the repo if it has gone unasked for longer than its
    /// current interval. Cheap to call often. True when it asked.
    pub fn poll_deployments_if_due(&mut self, github: &Result<GitHub, String>, repo_name: &str, now: f64) -> bool {
        let Some(slug) = self.github_slug(repo_name) else { return false };
        if self.deploys.polled_at.get(&slug).is_some_and(|last| now - last < self.deploy_poll_interval(&slug)) {
            return false;
        }
        self.refresh_deployments(github, repo_name, true, 60.0, now);
        true
    }

    /// Dispatches the (app, environment) deploy workflow on the repository's default branch.
    /// The row shows the deploy the moment GitHub accepts it — as "starting", heading for the
    /// branch tip — and the poll turns that into the real run as soon as GitHub lists it. The
    /// caller asks once more a few seconds later, in case nothing is polling.
    pub fn deploy(&mut self, github: &Result<GitHub, String>, repo_name: &str, app: &str, env: Env, now: f64) -> Result<(), String> {
        let known = self.github_slug(repo_name).and_then(|slug| {
            let state = self.deploys.states.get(&slug)?;
            let deploy = state.targets.iter().find(|t| t.app == app)?.deploy(env)?;
            Some((slug, deploy.workflow_id, state.default_branch.clone()))
        });
        let Some((slug, workflow_id, branch)) = known else {
            return Err(format!("No {} deploy workflow is known for {app} in {repo_name}. Refresh and try again.", env.label()));
        };
        match github {
            Ok(client) => dispatch(client, &slug, workflow_id, &branch).map_err(|e| e.message)?,
            Err(why) => return Err(why.clone()),
        }
        let pending = PendingDeploy { slug: slug.clone(), app: app.to_string(), env, workflow_id, dispatched_at: now };
        self.deploys.pending.retain(|p| p.id() != pending.id());
        self.deploys.pending.push(pending);
        self.apply_pending_deploys(&slug, now);
        Ok(())
    }

    /// Lays this app's own dispatches over what GitHub said, and forgets the ones it has caught up with.
    fn apply_pending_deploys(&mut self, slug: &str, now: f64) {
        let Some(have) = self.deploys.states.get(slug) else { return };
        let (shown, remaining) = apply_pending(&self.deploys.pending, have, now);
        self.deploys.states.insert(slug.to_string(), shown);
        self.deploys.pending.retain(|p| p.slug != slug);
        self.deploys.pending.extend(remaining);
    }

    /// The project's repositories with a deploy running right now — what the head says when
    /// something is shipping, and where a click on it goes.
    pub fn deploying_repo_names(&self) -> Vec<String> {
        self.git_ops_repo_names()
            .into_iter()
            .filter(|name| {
                self.github_slug(name).and_then(|slug| self.deploys.states.get(&slug)).is_some_and(RepoDeployState::is_deploying)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::standin::StandIn;

    fn workflow(id: u64, name: &str) -> WorkflowMeta {
        WorkflowMeta { id, name: name.into(), state: "active".into(), path: None }
    }

    #[test]
    fn a_workflow_name_says_its_environment_and_whether_it_deploys() {
        assert_eq!(classify_env("Deploy Baboon INT"), Some(Env::Int));
        assert_eq!(classify_env("CD — App (Integration)"), Some(Env::Int));
        assert_eq!(classify_env("Deploy to staging"), Some(Env::Int));
        assert_eq!(classify_env("Deploy Baboon PROD"), Some(Env::Prod));
        assert_eq!(classify_env("CD — App (Production)"), Some(Env::Prod));
        assert_eq!(classify_env("Release to production"), Some(Env::Prod));
        assert_eq!(classify_env("Promote integration build to production"), Some(Env::Prod));
        assert_eq!(classify_env("CI — App"), None);
        assert_eq!(classify_env("Dependency Audit"), None);
        // "print" contains "int", "interval" starts with it: whole words only.
        assert_eq!(classify_env("Print interval"), None);

        assert!(looks_like_deploy("Deploy Baboon INT"));
        assert!(looks_like_deploy("CD — App (Production)"));
        assert!(looks_like_deploy("Continuous Deployment (Integration)"));
        assert!(!looks_like_deploy("CI — App"));
        assert!(!looks_like_deploy("Deployment Health Check"));

        assert_eq!(app_label("Deploy Web App INT"), "Web App");
        assert_eq!(app_label("Deploy Baboon PROD"), "Baboon");
        assert_eq!(app_label("CD — App (Integration)"), "App");
        assert_eq!(app_label("CD — Billing (Production)"), "Billing");
        assert_eq!(app_label("Deploy PROD"), "App");
    }

    #[test]
    fn targets_are_the_active_workflows_whose_names_say_they_deploy_and_where() {
        let workflows = [
            workflow(10, "Deploy Billing INT"),
            WorkflowMeta { path: Some(".github/workflows/prod.yml".into()), ..workflow(11, "Deploy Billing PROD") },
            workflow(12, "CI"),
            // Says it deploys, not where; and says where, not that it deploys.
            workflow(13, "Deploy Billing"),
            workflow(14, "Smoke Tests (Production)"),
            WorkflowMeta { state: "disabled_manually".into(), ..workflow(15, "Deploy Old PROD") },
        ];
        let detected = resolve_targets(&workflows);
        assert_eq!(
            detected.iter().map(|t| (t.app.as_str(), t.env, t.workflow_id)).collect::<Vec<_>>(),
            [("Billing", Env::Int, 10), ("Billing", Env::Prod, 11)]
        );
        assert_eq!(detected[1].workflow_path.as_deref(), Some(".github/workflows/prod.yml"));

        // Several apps of one repository, whatever the case, dashes and order of the words.
        let several =
            [workflow(20, "cd-portal-staging"), workflow(21, "CD — Portal (Production)"), workflow(22, "Publish worker to production")];
        assert_eq!(
            resolve_targets(&several).iter().map(|t| (t.app.as_str(), t.env, t.workflow_id)).collect::<Vec<_>>(),
            [("portal", Env::Int, 20), ("Portal", Env::Prod, 21), ("worker", Env::Prod, 22)]
        );
        assert_eq!(resolve_targets(&[]), []);
    }

    fn run(sha: char, status: &str, conclusion: Option<&str>) -> WorkflowRun {
        WorkflowRun {
            head_sha: sha.to_string().repeat(40),
            status: status.into(),
            conclusion: conclusion.map(str::to_string),
            created_at: Some(1000.0),
            run_url: format!("https://github.com/run/{sha}"),
            subject: Some(format!("commit {sha}")),
            updated_at: Some(1300.0),
        }
    }

    fn target() -> ResolvedTarget {
        ResolvedTarget {
            app: "Baboon".into(),
            env: Env::Prod,
            workflow_id: 7,
            workflow_name: "Deploy Baboon PROD".into(),
            workflow_path: None,
        }
    }

    #[test]
    fn what_is_live_is_the_latest_success_and_health_is_the_latest_run_that_tried() {
        let fives = "5".repeat(40);
        let healthy = summarize(&target(), &[run('5', "completed", Some("success")), run('4', "completed", Some("success"))]);
        assert_eq!((healthy.sha.as_deref(), healthy.short_sha().as_deref()), (Some(fives.as_str()), Some("5555555")));
        assert!(healthy.healthy && healthy.latest_status == Health::Success);
        assert_eq!(
            (healthy.latest_finished_at, healthy.newest_run_at, healthy.subject.as_deref()),
            (Some(1300.0), Some(1000.0), Some("commit 5"))
        );

        let failing = summarize(&target(), &[run('6', "completed", Some("failure")), run('5', "completed", Some("success"))]);
        assert_eq!((failing.sha.as_deref(), failing.latest_status), (Some(fives.as_str()), Health::Failure));
        assert!(!failing.healthy && failing.is_failing());
        assert_eq!(summarize(&target(), &[run('6', "completed", Some("timed_out"))]).latest_status, Health::Failure);

        let flying = summarize(&target(), &[run('6', "in_progress", None), run('5', "completed", Some("success"))]);
        assert_eq!(
            (flying.latest_status, flying.sha.as_deref(), flying.latest_finished_at),
            (Health::InProgress, Some(fives.as_str()), None)
        );
        assert!(flying.is_deploying() && !flying.healthy);
        let queued = summarize(&target(), &[run('6', "queued", None), run('5', "completed", Some("success"))]);
        assert!(queued.latest_status == Health::Queued && queued.is_deploying());

        // Skipped and cancelled runs on top of a success are noise.
        let noisy = summarize(
            &target(),
            &[run('7', "completed", Some("skipped")), run('6', "completed", Some("cancelled")), run('5', "completed", Some("success"))],
        );
        assert_eq!((noisy.sha.as_deref(), noisy.latest_status, noisy.healthy), (Some(fives.as_str()), Health::Success, true));

        let none = summarize(&target(), &[]);
        assert_eq!((none.sha, none.latest_status, none.healthy), (None, Health::Unknown, false));
    }

    fn commits() -> Vec<CommitRow> {
        ["aaa", "bbb", "ccc"]
            .iter()
            .map(|sha| CommitRow {
                sha: sha.to_string(),
                message: format!("commit {sha}"),
                url: format!("https://github.com/c/{sha}"),
                ..CommitRow::default()
            })
            .collect()
    }

    fn deploy(app: &str, env: Env, sha: &str) -> EnvDeploy {
        EnvDeploy {
            sha: Some(sha.into()),
            latest_sha: Some(sha.into()),
            latest_status: Health::Success,
            healthy: true,
            ..EnvDeploy::new(app, env, "wf", 1)
        }
    }

    fn marker(env: Env, healthy: bool, deploying: bool) -> Marker {
        Marker { app: "Baboon".into(), env, healthy, deploying }
    }

    #[test]
    fn markers_and_counts_come_from_position_in_the_list() {
        let (annotated, targets) = annotate(&commits(), &[deploy("Baboon", Env::Int, "aaa"), deploy("Baboon", Env::Prod, "ccc")]);
        assert_eq!(annotated[0].markers, [marker(Env::Int, true, false)]);
        assert_eq!(annotated[1].markers, []);
        assert_eq!(annotated[2].markers, [marker(Env::Prod, true, false)]);
        assert_eq!(targets.len(), 1);
        assert_eq!(
            (targets[0].int.as_ref().unwrap().behind_by, targets[0].prod.as_ref().unwrap().behind_by, targets[0].int_ahead_of_prod),
            (Some(0), Some(2), Some(2))
        );
        assert_eq!(targets[0].deploy(Env::Prod).map(|d| d.id()), Some("Baboon/prod".into()));

        // In flight: its own marker at the commit it is heading for.
        let flying = EnvDeploy {
            latest_sha: Some("aaa".into()),
            latest_status: Health::InProgress,
            healthy: false,
            ..deploy("Baboon", Env::Int, "ccc")
        };
        let (annotated, targets) = annotate(&commits(), &[flying]);
        assert_eq!(annotated[2].markers, [marker(Env::Int, true, false)]);
        assert_eq!(annotated[0].markers, [marker(Env::Int, true, true)]);
        assert_eq!(annotated[0].markers[0].id(), "Baboon/int/deploying");
        assert_eq!(targets[0].int.as_ref().unwrap().latest_behind_by, Some(0));

        // Outside the window: no marker, no count.
        let (annotated, targets) = annotate(&commits(), &[deploy("Baboon", Env::Int, "aaa"), deploy("Baboon", Env::Prod, "zzz")]);
        assert_eq!((targets[0].prod.as_ref().unwrap().behind_by, targets[0].int_ahead_of_prod), (None, None));
        assert!(annotated.iter().all(|c| c.markers.iter().all(|m| m.env != Env::Prod)));

        // A failed run on top turns the live marker unhealthy, and leaves none at the failed commit.
        let failing = EnvDeploy {
            latest_sha: Some("aaa".into()),
            latest_status: Health::Failure,
            healthy: false,
            ..deploy("Baboon", Env::Prod, "bbb")
        };
        let (annotated, _) = annotate(&commits(), &[failing]);
        assert_eq!((annotated[1].markers.clone(), annotated[0].markers.clone()), (vec![marker(Env::Prod, false, false)], vec![]));

        // Targets keep the order their deploys arrived in.
        let (_, targets) =
            annotate(&commits(), &[deploy("API", Env::Int, "aaa"), deploy("Portal", Env::Int, "bbb"), deploy("API", Env::Prod, "ccc")]);
        assert_eq!(targets.iter().map(|t| t.app.as_str()).collect::<Vec<_>>(), ["API", "Portal"]);
        assert_eq!(targets[0].prod.as_ref().unwrap().sha.as_deref(), Some("ccc"));
    }

    const NOW: f64 = 1_780_000_000.0;

    /// prod is live on `bbb`; its newest run (the success) is `run_age` seconds old.
    fn live(run_age: f64) -> EnvDeploy {
        EnvDeploy {
            latest_run_at: Some(NOW - run_age),
            latest_finished_at: Some(NOW - run_age + 60.0),
            newest_run_at: Some(NOW - run_age),
            workflow_path: Some(".github/workflows/deploy-prod.yml".into()),
            ..deploy("Baboon", Env::Prod, "bbb")
        }
    }

    fn state(prod: EnvDeploy) -> RepoDeployState {
        let (commits, targets) = annotate(&commits(), &[prod]);
        RepoDeployState {
            slug: "acme/baboon".into(),
            default_branch: "main".into(),
            repo_url: "https://github.com/acme/baboon".into(),
            commits,
            targets,
            ..RepoDeployState::default()
        }
    }

    fn pending(age: f64) -> PendingDeploy {
        PendingDeploy { slug: "acme/baboon".into(), app: "Baboon".into(), env: Env::Prod, workflow_id: 7, dispatched_at: NOW - age }
    }

    #[test]
    fn a_deploy_started_here_is_on_screen_from_the_click() {
        let (shown, remaining) = apply_pending(&[pending(2.0)], &state(live(3600.0)), NOW);
        let prod = shown.targets[0].prod.clone().unwrap();
        assert_eq!(prod.latest_status, Health::Dispatched);
        assert!(prod.is_deploying() && prod.is_awaiting_run() && shown.is_deploying() && shown.is_awaiting_run());
        assert_eq!((prod.sha.as_deref(), prod.latest_sha.as_deref(), prod.latest_behind_by), (Some("bbb"), Some("aaa"), Some(0)));
        assert_eq!((prod.latest_run_at, prod.latest_finished_at), (Some(NOW - 2.0), None));
        assert_eq!(prod.latest_run_url.as_deref(), Some("https://github.com/acme/baboon/actions/workflows/deploy-prod.yml"));
        assert_eq!(shown.commits[0].markers, [marker(Env::Prod, true, true)]);
        assert_eq!(shown.commits[1].markers, [marker(Env::Prod, true, false)]);
        assert_eq!(remaining, [pending(2.0)]);
        assert!(shown.notices.is_empty());
        assert_eq!(pending(2.0).id(), "acme/baboon/Baboon/prod");

        // A run at least as new as the dispatch retires it — within the clock tolerance, and
        // whatever its status.
        let queued = EnvDeploy {
            latest_status: Health::Queued,
            latest_sha: Some("aaa".into()),
            newest_run_at: Some(NOW - 3.0),
            healthy: false,
            ..live(3600.0)
        };
        let (shown, remaining) = apply_pending(&[pending(5.0)], &state(queued), NOW);
        assert_eq!(shown.targets[0].prod.as_ref().unwrap().latest_status, Health::Queued);
        assert!(remaining.is_empty());
        let skewed = EnvDeploy { newest_run_at: Some(NOW - 5.0 - 60.0), ..live(3600.0) };
        assert!(apply_pending(&[pending(5.0)], &state(skewed), NOW).1.is_empty());
        let cancelled = EnvDeploy { newest_run_at: Some(NOW - 1.0), ..live(3600.0) };
        let (shown, remaining) = apply_pending(&[pending(5.0)], &state(cancelled), NOW);
        assert!(remaining.is_empty());
        assert_eq!(shown.targets[0].prod.as_ref().unwrap().latest_status, Health::Success);
    }

    #[test]
    fn a_dispatch_github_never_listed_becomes_a_warning_and_is_then_forgotten() {
        let stale = pending(DISPATCH_GRACE + 30.0);
        let (shown, remaining) = apply_pending(std::slice::from_ref(&stale), &state(live(3600.0)), NOW);
        assert_eq!(shown.targets[0].prod.as_ref().unwrap().latest_status, Health::Success);
        assert!(!shown.is_deploying());
        assert_eq!(shown.notices.len(), 1);
        assert_eq!((shown.notices[0].level, shown.notices[0].tag.as_deref()), (Level::Warning, Some(LOST_DISPATCH_TAG)));
        assert!(shown.notices[0].message.starts_with("GitHub accepted the PROD deploy of Baboon at "), "{}", shown.notices[0].message);
        assert!(shown.notices[0].message.ends_with("M but never listed a run for it. Check the Actions page before deploying again."));
        assert_eq!(remaining, std::slice::from_ref(&stale));

        // Laid over again: its own warning is replaced, not repeated.
        let again = apply_pending(std::slice::from_ref(&stale), &shown, NOW);
        assert_eq!(again.0.notices.len(), 1);
        let forgotten = apply_pending(&[pending(LOST_DISPATCH_TTL + 1.0)], &shown, NOW);
        assert!(forgotten.0.notices.is_empty() && forgotten.1.is_empty());

        // Another repo's, or a target that has gone: left alone.
        let elsewhere = PendingDeploy { slug: "acme/other".into(), ..pending(2.0) };
        let vanished = PendingDeploy { app: "Gone".into(), ..pending(2.0) };
        let (shown, remaining) = apply_pending(&[elsewhere, vanished], &state(live(3600.0)), NOW);
        assert_eq!(shown.targets[0].prod.as_ref().unwrap().latest_status, Health::Success);
        assert!(remaining.is_empty());
    }

    #[test]
    fn a_deploy_that_just_landed_says_so_for_a_few_minutes() {
        assert!(live(100.0).landed_recently(NOW));
        assert!(!live(3600.0).landed_recently(NOW));
        let failed = EnvDeploy { latest_status: Health::Failure, ..live(100.0) };
        assert!(!failed.landed_recently(NOW) && failed.has_live_status(NOW));
        assert!(!live(3600.0).has_live_status(NOW));
        assert_eq!(
            live(1.0).actions_url("https://github.com/acme/baboon"),
            "https://github.com/acme/baboon/actions/workflows/deploy-prod.yml"
        );
        let bare = EnvDeploy { workflow_path: None, ..live(1.0) };
        assert_eq!(bare.actions_url("https://github.com/acme/baboon"), "https://github.com/acme/baboon/actions");
    }

    #[test]
    fn runs_and_commits_are_read_from_githubs_answers() {
        let run = parse_run(&json!({
            "head_sha": "d6bf52661b0f257c322a6325444534b2f9c99a5e", "status": "completed", "conclusion": "success",
            "created_at": "2026-09-10T18:00:00Z", "updated_at": "2026-09-10T18:05:28Z", "html_url": "https://github.com/o/r/actions/runs/1",
            "head_commit": { "message": "feat: a thing (#125)\n\nLonger words." }
        }))
        .unwrap();
        assert_eq!(
            (run.head_sha.as_str(), run.subject.as_deref(), run.conclusion.as_deref()),
            ("d6bf52661b0f257c322a6325444534b2f9c99a5e", Some("feat: a thing (#125)"), Some("success"))
        );
        assert_eq!(run.updated_at.unwrap() - run.created_at.unwrap(), 328.0);
        let queued = parse_run(&json!({ "head_sha": "abc", "status": "queued", "conclusion": null })).unwrap();
        assert_eq!((queued.conclusion, queued.subject), (None, None));
        assert_eq!(parse_run(&json!({ "status": "queued" })), None);

        let commit = parse_commit(&json!({
            "sha": "c33f4191aa", "html_url": "https://github.com/o/r/commit/c33f419",
            "commit": { "message": "chore: measure the connect\n\nbody", "author": { "name": "A Person", "date": "2026-09-10T18:00:00Z" } },
            "author": { "login": "handle" }
        }))
        .unwrap();
        assert_eq!(
            (commit.short_sha().as_str(), commit.message.as_str(), commit.author()),
            ("c33f419", "chore: measure the connect", Some("handle"))
        );
        let anonymous =
            parse_commit(&json!({ "sha": "abc", "commit": { "message": "x", "author": { "name": "A Person" } }, "author": null })).unwrap();
        assert_eq!((anonymous.author(), anonymous.url.as_str()), (Some("A Person"), "https://github.com"));
        assert_eq!(parse_commit(&json!({ "html_url": "x" })), None);
        assert_eq!(query_value("release/2026-09"), "release%2F2026-09");
        assert_eq!(query_value("a+b&c=d?e#f g"), "a%2Bb%26c%3Dd%3Fe%23f%20g");
    }

    #[test]
    fn a_repository_is_read_from_a_stand_in_and_a_deploy_is_dispatched() {
        let server = StandIn::serve(|asked| {
            let json = |value: Value| (200, "application/json", value.to_string());
            match (asked.method.as_str(), asked.path()) {
                ("GET", "/repos/acme/billing") => {
                    json(json!({ "default_branch": "release/1", "html_url": "https://github.com/acme/billing" }))
                }
                ("GET", "/repos/acme/billing/actions/workflows") => json(json!({ "workflows": [
                    { "id": 10, "name": "Deploy Billing INT", "state": "active", "path": ".github/workflows/int.yml" },
                    { "id": 11, "name": "Deploy Billing PROD", "state": "active" },
                    { "id": 12, "name": "CI", "state": "active" }
                ] })),
                ("GET", "/repos/acme/billing/actions/workflows/10/runs") => json(json!({ "workflow_runs": [
                    { "head_sha": "aaa", "status": "in_progress", "conclusion": null, "created_at": "2026-09-10T18:00:00Z", "html_url": "u1" },
                    { "head_sha": "bbb", "status": "completed", "conclusion": "success", "created_at": "2026-09-10T17:00:00Z", "html_url": "u2" }
                ] })),
                ("GET", "/repos/acme/billing/actions/workflows/11/runs") => (500, "application/json", "{}".into()),
                ("GET", "/repos/acme/billing/commits") => json(json!([
                    { "sha": "aaa", "commit": { "message": "one" } }, { "sha": "bbb", "commit": { "message": "two" } }
                ])),
                ("GET", "/repos/acme/quiet") => json(json!({})),
                ("GET", "/repos/acme/quiet/actions/workflows") => json(json!({ "workflows": [] })),
                ("GET", "/repos/acme/quiet/commits") => (404, "application/json", "{}".into()),
                ("POST", "/repos/acme/billing/actions/workflows/10/dispatches") => (204, "application/json", String::new()),
                ("POST", "/repos/acme/billing/actions/workflows/11/dispatches") => {
                    (422, "application/json", r#"{"message":"Workflow does not have 'workflow_dispatch' trigger"}"#.into())
                }
                ("POST", "/repos/acme/billing/actions/workflows/12/dispatches") => (403, "application/json", "{}".into()),
                ("POST", _) => (404, "application/json", "{}".into()),
                _ => (401, "application/json", "{}".into()),
            }
        });
        let github = GitHub::new(&server.url, "token");
        let state = repo_state(&github, "acme/billing", 42.0).unwrap();
        assert_eq!(
            (state.default_branch.as_str(), state.repo_url.as_str(), state.fetched_at),
            ("release/1", "https://github.com/acme/billing", 42.0)
        );
        assert_eq!(state.targets.len(), 1);
        let int = state.targets[0].int.clone().unwrap();
        assert_eq!(
            (int.sha.as_deref(), int.latest_status, int.behind_by, int.latest_behind_by),
            (Some("bbb"), Health::InProgress, Some(1), Some(0))
        );
        assert_eq!(int.workflow_path.as_deref(), Some(".github/workflows/int.yml"));
        // A workflow whose runs could not be read does not sink the view.
        let prod = state.targets[0].prod.clone().unwrap();
        assert_eq!((prod.sha, prod.latest_status), (None, Health::Unknown));
        assert_eq!(state.commits.iter().map(|c| c.markers.len()).collect::<Vec<_>>(), [1, 1]);
        assert!(state.notices.is_empty() && state.is_deploying());
        let asked = server.asked();
        assert!(
            asked.iter().any(|a| a.target == "/repos/acme/billing/commits?sha=release%2F1&per_page=60"),
            "{:?}",
            asked.iter().map(|a| &a.target).collect::<Vec<_>>()
        );
        assert!(asked.iter().any(|a| a.target == "/repos/acme/billing/actions/workflows/10/runs?branch=release%2F1&per_page=15"));

        // No workflows, and commits GitHub will not hand over: two notices, not a failure.
        let quiet = repo_state(&github, "acme/quiet", 1.0).unwrap();
        assert_eq!((quiet.default_branch.as_str(), quiet.repo_url.as_str()), ("main", "https://github.com/acme/quiet"));
        assert_eq!(quiet.notices.iter().map(|n| n.level).collect::<Vec<_>>(), [Level::Error, Level::Info]);
        assert!(quiet.notices[0].message.starts_with("GitHub would not hand over acme/quiet's commits (HTTP 404)"));
        assert_eq!(quiet.notices[1].message, "No int/prod deploy workflows were found in acme/quiet.");
        assert!(repo_state(&github, "acme/secret", 1.0).unwrap_err().unauthorized);

        dispatch(&github, "acme/billing", 10, "release/1").unwrap();
        let sent = server.asked().into_iter().rfind(|a| a.method == "POST").unwrap();
        assert_eq!(serde_json::from_str::<Value>(&sent.body).unwrap(), json!({ "ref": "release/1" }));
        assert_eq!(
            dispatch(&github, "acme/billing", 11, "main").unwrap_err().message,
            "GitHub rejected the deploy: Workflow does not have 'workflow_dispatch' trigger. The workflow probably has no `workflow_dispatch` trigger, or requires inputs this app does not send."
        );
        assert_eq!(
            dispatch(&github, "acme/billing", 12, "main").unwrap_err().message,
            "GitHub refused the deploy: no access. The token needs the `workflow` scope and write access to the repository."
        );
        assert!(dispatch(&github, "acme/billing", 99, "main")
            .unwrap_err()
            .message
            .starts_with("GitHub could not find that workflow (404)."));
    }

    #[test]
    fn git_ops_reads_a_repository_paces_its_poll_and_shows_a_deploy_from_the_click() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        let listed = Arc::new(AtomicBool::new(false));
        let flag = listed.clone();
        let server = StandIn::serve(move |asked| {
            let json = |value: Value| (200, "application/json", value.to_string());
            let old = json!({ "head_sha": "bbb", "status": "completed", "conclusion": "success", "created_at": "2026-09-10T17:00:00Z", "updated_at": "2026-09-10T17:05:00Z", "html_url": "u2" });
            match (asked.method.as_str(), asked.path()) {
                ("GET", "/repos/acme/api") => json(json!({ "default_branch": "main" })),
                ("GET", "/repos/acme/api/actions/workflows") => {
                    json(json!({ "workflows": [{ "id": 11, "name": "Deploy Api PROD", "state": "active" }] }))
                }
                ("GET", "/repos/acme/api/actions/workflows/11/runs") if flag.load(Ordering::SeqCst) => json(json!({ "workflow_runs": [
                    { "head_sha": "aaa", "status": "queued", "conclusion": null, "created_at": "2027-01-01T00:00:00Z", "html_url": "u1" }, old
                ] })),
                ("GET", "/repos/acme/api/actions/workflows/11/runs") => json(json!({ "workflow_runs": [old] })),
                ("GET", "/repos/acme/api/commits") => {
                    json(json!([{ "sha": "aaa", "commit": { "message": "one" } }, { "sha": "bbb", "commit": { "message": "two" } }]))
                }
                ("POST", "/repos/acme/api/actions/workflows/11/dispatches") => (204, "application/json", String::new()),
                _ => (500, "application/json", "{}".into()),
            }
        });
        let github = Ok(GitHub::new(&server.url, "token"));
        let (mut engine, _home) = crate::board::tests::engine("deploys", false);
        // `notes` has no origin: only `api` has anything to show.
        assert_eq!(engine.git_ops_repo_names(), ["api"]);
        assert_eq!(engine.github_slug("notes"), None);
        let name = "api".to_string();
        let slug = engine.github_slug(&name).unwrap();
        assert_eq!(slug, "acme/api");
        let now = time::parse_iso("2026-09-10T18:00:00Z").unwrap();

        assert_eq!(
            engine.deploy(&github, &name, "Api", Env::Prod, now).unwrap_err(),
            format!("No PROD deploy workflow is known for Api in {name}. Refresh and try again.")
        );
        engine.refresh_deployments(&github, &name, false, 60.0, now);
        let reads = server.asked().len();
        assert_eq!(engine.deploys.states[&slug].targets[0].prod.as_ref().unwrap().sha.as_deref(), Some("bbb"));
        engine.refresh_deployments(&github, &name, false, 60.0, now + 30.0);
        assert_eq!(server.asked().len(), reads, "an answer newer than a minute is kept");
        assert!(!engine.poll_deployments_if_due(&github, &name, now + 59.0));
        assert_eq!(engine.deploy_poll_interval(&slug), 60.0);
        assert!(engine.deploying_repo_names().is_empty());

        // Deploy: on screen at once, and the poll quickens.
        engine.deploy(&github, &name, "Api", Env::Prod, now + 61.0).unwrap();
        let prod = engine.deploys.states[&slug].targets[0].prod.clone().unwrap();
        assert_eq!((prod.latest_status, prod.latest_sha.as_deref()), (Health::Dispatched, Some("aaa")));
        assert_eq!(engine.deploy_poll_interval(&slug), 5.0);
        assert_eq!(engine.deploying_repo_names(), std::slice::from_ref(&name));
        assert!(engine.poll_deployments_if_due(&github, &name, now + 62.0), "last asked a minute ago, and now due every five seconds");
        assert!(!engine.poll_deployments_if_due(&github, &name, now + 64.0));
        assert!(engine.poll_deployments_if_due(&github, &name, now + 68.0), "five seconds on, it asks again");
        assert_eq!(
            engine.deploys.states[&slug].targets[0].prod.as_ref().unwrap().latest_status,
            Health::Dispatched,
            "still not listed: still starting"
        );
        assert_eq!(engine.deploys.pending.len(), 1);

        // GitHub lists the run: the dispatch is forgotten and the run tells the story.
        listed.store(true, Ordering::SeqCst);
        assert!(engine.poll_deployments_if_due(&github, &name, now + 74.0));
        assert_eq!(engine.deploys.states[&slug].targets[0].prod.as_ref().unwrap().latest_status, Health::Queued);
        assert!(engine.deploys.pending.is_empty());
        assert_eq!(engine.deploy_poll_interval(&slug), 15.0);

        // A failure keeps what was shown, in words.
        engine.refresh_deployments(&Err("GitHub is not connected.".into()), &name, true, 60.0, now + 100.0);
        assert_eq!(engine.deploys.errors[&slug], "GitHub is not connected.");
        assert!(engine.deploys.states.contains_key(&slug));
    }
}

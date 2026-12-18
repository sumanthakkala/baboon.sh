//! What a review is started with and what the review workflow remembers: the first message
//! and its placeholders, the notice a pull request is given, the standing instructions, whose
//! requests are watched, a review kept going until approved, and the settings that hold them.
//!
//! Every run is the real CLI in a hosted terminal started with the message built here —
//! nothing is driven through an API.

use crate::engine::Engine;
use crate::process::Provider;
use crate::reviews::{RepoPullRequest, ReviewStatus, ReviewerAction};
use crate::skills::Skill;
use crate::time::{from_unix, parse_iso};
use serde_json::{json, Map, Value};

/// What the Pull Requests page lists: the work behind your own pods, everything asked of you,
/// or every pull request on the repositories the app tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    Review,
    #[default]
    Mine,
    Everyone,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Review, Mode::Mine, Mode::Everyone];

    pub fn raw(self) -> &'static str {
        match self {
            Mode::Review => "review",
            Mode::Mine => "mine",
            Mode::Everyone => "everyone",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Mode::Review => "Reviews",
            Mode::Mine => "Mine",
            Mode::Everyone => "Everyone",
        }
    }
}

// MARK: The first message

pub const PLACEHOLDERS: [(&str, &str); 10] = [
    ("{invocation}", "the skill: /plugin:skill or $skill"),
    ("{url}", "the pull request's link"),
    ("{number}", "its number"),
    ("{repo}", "the repository's name on GitHub"),
    ("{owner}", "the repository's owner"),
    ("{slug}", "owner/name"),
    ("{branch}", "the branch it came from"),
    ("{base}", "the branch it goes into"),
    ("{title}", "its title"),
    ("{path}", "the worktree it is checked out in"),
];

/// The pull request a message is about.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Subject {
    pub url: String,
    pub number: u64,
    pub slug: String,
    pub branch: String,
    pub base: String,
    pub title: String,
    pub path: String,
}

/// A template with each placeholder replaced as written — never inside a value put in, so a
/// title that says "{url}" stays a title.
pub(crate) fn fill(template: &str, values: &[(&str, String)]) -> String {
    let mut out = String::new();
    let mut rest = template;
    'scan: while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        for (key, value) in values {
            if let Some(after) = rest.strip_prefix(key) {
                out.push_str(value);
                rest = after;
                continue 'scan;
            }
        }
        out.push('{');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

/// A skill's template as the first message for one pull request.
pub fn render(template: &str, invocation: &str, subject: &Subject) -> String {
    let parts: Vec<&str> = subject.slug.split('/').filter(|part| !part.is_empty()).collect();
    let (owner, repo) = match parts[..] {
        [owner, repo] => (owner, repo),
        _ => ("", subject.slug.as_str()),
    };
    let values = [
        ("{invocation}", invocation.to_string()),
        ("{url}", subject.url.clone()),
        ("{number}", subject.number.to_string()),
        ("{repo}", repo.to_string()),
        ("{owner}", owner.to_string()),
        ("{slug}", subject.slug.clone()),
        ("{branch}", subject.branch.clone()),
        ("{base}", subject.base.clone()),
        ("{title}", subject.title.clone()),
        ("{path}", subject.path.clone()),
    ];
    fill(template, &values).trim().to_string()
}

/// Everything a review can be started with, as the Review sheet sets it: an agent or none (the
/// pod prepared and nothing started in it), a skill or none (a plain session), the first
/// message, what to do with the reviewers on GitHub, and the name a new pod takes.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub agent: Option<Provider>,
    pub skill: Option<Skill>,
    /// Replaces the skill's own message when set; without a skill, a message of the user's own.
    pub prompt: Option<String>,
    pub reviewer: ReviewerAction,
    pub pod_name: Option<String>,
    /// Comment on the pull request that a review is under way.
    pub announce: bool,
    /// Keep reviewing on new commits and re-requests until approved.
    pub keep_going: bool,
    /// When that loop ends — approved, merged or closed — delete its review pod.
    pub delete_pod_when_done: bool,
}

impl Default for Run {
    fn default() -> Run {
        Run {
            agent: None,
            skill: None,
            prompt: None,
            reviewer: ReviewerAction::Leave,
            pod_name: None,
            announce: true,
            keep_going: false,
            delete_pod_when_done: true,
        }
    }
}

impl Run {
    /// What the operation is called in its sheet.
    pub fn summary(&self) -> String {
        match (self.agent, &self.skill) {
            (None, _) => "pod only".into(),
            (Some(_), Some(skill)) => skill.menu_title(),
            (Some(agent), None) => format!("{} session", agent.title()),
        }
    }
}

// MARK: The notice

/// Whether a notice belongs on this pull request: an agent is at work (a pod prepared with
/// none is not a review yet), and the pull request is not the user's own.
pub fn notice_applies(agent: Option<Provider>, author: Option<&str>, viewer: &str) -> bool {
    if agent.is_none() {
        return false;
    }
    match author.filter(|a| !a.is_empty() && !viewer.is_empty()) {
        Some(author) => author.to_lowercase() != viewer.to_lowercase(),
        None => true,
    }
}

/// A re-review when the user has reviewed it before: asked again, or behind new commits.
pub fn is_re_review(status: Option<ReviewStatus>) -> bool {
    matches!(status, Some(ReviewStatus::ReRequested | ReviewStatus::NewCommits | ReviewStatus::Reviewed))
}

/// The comment that tells a pull request a review has started. It is posted with the user's own
/// GitHub sign-in, so it names whose review it is and the commit being reviewed.
pub fn notice_body(viewer: &str, head_sha: &str, re_review: bool) -> String {
    let who = if viewer.is_empty() { "A reviewer".to_string() } else { format!("@{viewer}") };
    let at = if head_sha.is_empty() { String::new() } else { format!(" at `{}`", head_sha.chars().take(7).collect::<String>()) };
    let (head, line) = if re_review {
        (
            "Re-review in progress",
            format!("{who} started re-reviewing this pull request{at}, the latest changes since the last review. The updated review will be posted here when it's done."),
        )
    } else {
        ("Review in progress", format!("{who} started reviewing this pull request{at}. The review will be posted here when it's done."))
    };
    format!(
        "🐒 **Baboon.sh** · {head}\n\n{line}\n\n<sub>Automated notice from [Baboon.sh](https://github.com/sumanthakkala/baboon.sh).</sub>"
    )
}

// MARK: The watch

/// Whose review requests Git Ops watches for: the signed-in GitHub account, other people,
/// teams, and pull requests nobody has been asked to review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watch {
    /// Requests of the signed-in account, directly or through one of its teams.
    pub me: bool,
    /// Other people's logins.
    pub people: Vec<String>,
    /// Teams, as "org/slug".
    pub teams: Vec<String>,
    /// Open pull requests (not drafts) with nobody asked and nobody reviewing yet.
    pub unassigned: bool,
}

impl Default for Watch {
    fn default() -> Watch {
        Watch { me: true, people: Vec::new(), teams: Vec::new(), unassigned: false }
    }
}

impl Watch {
    pub fn is_empty(&self) -> bool {
        !self.me && self.people.is_empty() && self.teams.is_empty() && !self.unassigned
    }

    fn from_json(value: &Value) -> Option<Watch> {
        let object = value.as_object()?;
        Some(Watch {
            me: flag(object, "me", true)?,
            people: strings(object, "people")?,
            teams: strings(object, "teams")?,
            unassigned: flag(object, "unassigned", false)?,
        })
    }

    fn to_json(&self) -> Value {
        json!({ "me": self.me, "people": self.people, "teams": self.teams, "unassigned": self.unassigned })
    }
}

/// One reason a pull request is on the watch: the target it matched (a stable part of its key)
/// and how a row or a notification says it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WatchMatch {
    /// "me", "u:<login>", "t:<org/slug>" or "none".
    pub target: String,
    /// "you", "kim", "acme/eng", "nobody yet".
    pub who: String,
}

// MARK: Standing instructions

/// A standing instruction added after a review's first message, offered as a checkbox in the
/// Review sheet. A review started without the sheet takes the ones on by default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddOn {
    pub id: String,
    pub title: String,
    pub text: String,
    pub on_by_default: bool,
}

impl AddOn {
    /// The one every review list starts with.
    pub fn verdict() -> AddOn {
        AddOn {
            id: "verdict".into(),
            title: "Post the verdict".into(),
            text: "When the review is done, post it on GitHub as a review of this pull request: if you found no blocking issues, approve it; if you found any blocking issues, request changes. In both cases, put your findings in the review.".into(),
            on_by_default: true,
        }
    }

    /// `message` with `add_ons` after it, a blank line between each.
    pub fn appending(add_ons: &[AddOn], message: &str) -> String {
        let extra: Vec<&str> = add_ons.iter().map(|a| a.text.trim()).filter(|t| !t.is_empty()).collect();
        if extra.is_empty() {
            return message.to_string();
        }
        let base = message.trim();
        std::iter::once(base).filter(|b| !b.is_empty()).chain(extra).collect::<Vec<_>>().join("\n\n")
    }

    fn from_json(value: &Value) -> Option<AddOn> {
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
        Some(AddOn { id: text("id")?, title: text("title")?, text: text("text")?, on_by_default: value.get("onByDefault")?.as_bool()? })
    }

    fn to_json(&self) -> Value {
        json!({ "id": self.id, "title": self.title, "text": self.text, "onByDefault": self.on_by_default })
    }
}

// MARK: A review kept going

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopStatus {
    /// Waiting for new commits or a re-request.
    Watching,
    /// A run is at work.
    Running,
    /// Your review approved it.
    Approved,
    /// Merged or closed.
    Closed,
    /// Stopped by hand, or after the most runs allowed, or a run that could not start.
    Stopped,
}

impl LoopStatus {
    const ALL: [LoopStatus; 5] = [LoopStatus::Watching, LoopStatus::Running, LoopStatus::Approved, LoopStatus::Closed, LoopStatus::Stopped];

    pub fn raw(self) -> &'static str {
        match self {
            LoopStatus::Watching => "watching",
            LoopStatus::Running => "running",
            LoopStatus::Approved => "approved",
            LoopStatus::Closed => "closed",
            LoopStatus::Stopped => "stopped",
        }
    }
}

/// A review kept going until you approve: it runs the same review again — in the pull
/// request's review pod, in the background — whenever the author pushes new commits after the
/// last run or asks for your review again, and stops once your own review approves it, it
/// closes, or it is stopped. A run the agent is still at work on is never doubled.
#[derive(Debug, Clone, PartialEq)]
pub struct Loop {
    /// "owner/name#number", lower-cased — the pull request's id in the review queue.
    pub id: String,
    pub repo: String,
    pub number: u64,
    pub agent: Provider,
    /// The skill it runs, by id (its template is read afresh each run).
    pub skill_id: Option<String>,
    /// The message it starts with, when the user wrote or edited it in the Review sheet.
    pub prompt: Option<String>,
    /// Comment "re-review in progress" on the pull request each run.
    pub announce: bool,
    pub status: LoopStatus,
    /// Runs started, the first included.
    pub runs: u64,
    pub last_run_at: Option<i64>,
    /// The head the last run reviewed; a head other than this is new commits.
    pub last_head_sha: Option<String>,
    /// The review request standing at the last run; another is a re-request.
    pub last_request_key: Option<String>,
    /// The terminal the last run is in, while the app has it.
    pub last_terminal: Option<String>,
    /// Why it stopped, or what the last run could not do.
    pub note: Option<String>,
    /// Why a run that is due has not started yet; cleared when one starts or the loop ends.
    pub waiting: Option<String>,
    /// Delete the review pod once the loop ends. Unset for a loop from before the choice
    /// existed, which follows the settings.
    pub delete_pod_when_done: Option<bool>,
    /// The one attempt at deleting the pod has been made (or there was no pod to delete).
    pub pod_deleted: Option<bool>,
}

impl Loop {
    /// At most this many runs; then it stops and says so, rather than reviewing a busy branch
    /// without end.
    pub const MAX_RUNS: u64 = 12;
    /// Seconds between two runs started in one pass, so a burst of pushes ramps up rather than
    /// landing at once.
    pub const START_SPACING: u64 = 30;

    pub fn new(repo: &str, number: u64, agent: Provider) -> Loop {
        Loop {
            id: format!("{repo}#{number}").to_lowercase(),
            repo: repo.to_string(),
            number,
            agent,
            skill_id: None,
            prompt: None,
            announce: true,
            status: LoopStatus::Watching,
            runs: 1,
            last_run_at: None,
            last_head_sha: None,
            last_request_key: None,
            last_terminal: None,
            note: None,
            waiting: None,
            delete_pod_when_done: None,
            pod_deleted: None,
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(self.status, LoopStatus::Watching | LoopStatus::Running)
    }

    /// Its pod is still to be deleted: the loop has ended, deleting was chosen (or, for a loop
    /// from before the choice, is the default), and it has not been tried.
    pub fn deletes_pod(&self, by_default: bool) -> bool {
        matches!(self.status, LoopStatus::Approved | LoopStatus::Closed)
            && self.delete_pod_when_done.unwrap_or(by_default)
            && self.pod_deleted != Some(true)
    }

    /// The keys read without a fallback are required.
    fn from_json(value: &Value) -> Option<Loop> {
        let object = value.as_object()?;
        let text = |key: &str| object.get(key).and_then(Value::as_str).map(str::to_string);
        let status = text("status")?;
        Some(Loop {
            id: text("id")?,
            repo: text("repo")?,
            number: object.get("number")?.as_u64()?,
            agent: Provider::from_raw(&text("agent")?)?,
            skill_id: text("skillID"),
            prompt: text("prompt"),
            announce: object.get("announce")?.as_bool()?,
            status: LoopStatus::ALL.into_iter().find(|s| s.raw() == status)?,
            runs: object.get("runs")?.as_u64()?,
            last_run_at: text("lastRunAt").and_then(|t| parse_iso(&t)).map(|t| t as i64),
            last_head_sha: text("lastHeadSHA"),
            last_request_key: text("lastRequestKey"),
            last_terminal: text("lastTerminal"),
            note: text("note"),
            waiting: text("waiting"),
            delete_pod_when_done: object.get("deletePodWhenDone").and_then(Value::as_bool),
            pod_deleted: object.get("podDeleted").and_then(Value::as_bool),
        })
    }

    fn to_json(&self) -> Value {
        let mut out = Map::new();
        let mut set = |key: &str, value: Value| {
            if !value.is_null() {
                out.insert(key.to_string(), value);
            }
        };
        set("id", json!(self.id));
        set("repo", json!(self.repo));
        set("number", json!(self.number));
        set("agent", json!(self.agent.raw()));
        set("skillID", json!(self.skill_id));
        set("prompt", json!(self.prompt));
        set("announce", json!(self.announce));
        set("status", json!(self.status.raw()));
        set("runs", json!(self.runs));
        set("lastRunAt", json!(self.last_run_at.map(from_unix)));
        set("lastHeadSHA", json!(self.last_head_sha));
        set("lastRequestKey", json!(self.last_request_key));
        set("lastTerminal", json!(self.last_terminal));
        set("note", json!(self.note));
        set("waiting", json!(self.waiting));
        set("deletePodWhenDone", json!(self.delete_pod_when_done));
        set("podDeleted", json!(self.pod_deleted));
        Value::Object(out)
    }
}

// MARK: A review under way

/// A review started here and not yet done: when it started, and the hosted terminal its agent
/// runs in.
#[derive(Debug, Clone, PartialEq)]
pub struct InFlight {
    pub started_at: f64,
    pub terminal: String,
}

impl InFlight {
    /// Longer than any review runs: past this it is over, whatever else says.
    pub const LIMIT: f64 = 4.0 * 60.0 * 60.0;

    /// Whether the queue's read of its pull request, or the terminal being gone, or the time,
    /// says it is over. A review counts as posted when GitHub's latest review by you was
    /// submitted after the start (a minute's leeway for clocks); a pull request missing from
    /// the read is not taken as done — a read can come back short.
    pub fn is_done(&self, item: Option<&RepoPullRequest>, terminal_exists: bool, now: f64) -> bool {
        if !terminal_exists || now - self.started_at > InFlight::LIMIT {
            return true;
        }
        let Some(item) = item else { return false };
        item.pr.state != crate::github::PullRequestState::Open
            || item.people.viewer_reviewed_at.is_some_and(|reviewed| reviewed > self.started_at - 60.0)
    }
}

// MARK: A table's order

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortColumn {
    Updated,
    Author,
    Reviewer,
}

impl SortColumn {
    const ALL: [SortColumn; 3] = [SortColumn::Updated, SortColumn::Author, SortColumn::Reviewer];

    pub fn raw(self) -> &'static str {
        match self {
            SortColumn::Updated => "updated",
            SortColumn::Author => "author",
            SortColumn::Reviewer => "reviewer",
        }
    }
}

/// What a table's row gives a sort.
pub trait SortRow {
    fn updated(&self) -> Option<f64>;
    fn author(&self) -> Option<String>;
    fn reviewer(&self) -> Option<String>;
}

impl SortRow for RepoPullRequest {
    fn updated(&self) -> Option<f64> {
        self.pr.updated_at.as_deref().and_then(parse_iso)
    }

    fn author(&self) -> Option<String> {
        Some(self.people.author.to_lowercase()).filter(|a| !a.is_empty())
    }

    fn reviewer(&self) -> Option<String> {
        self.people.reviewer_names().first().map(|name| name.to_lowercase())
    }
}

/// A Pull Requests table ordered by one of its columns. Applied within each band, so the bands
/// — open, drafts, merged — stay where they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableSort {
    pub column: SortColumn,
    /// Ascending: oldest first, A to Z.
    pub ascending: bool,
}

impl TableSort {
    /// A column's first click is its natural way: newest first, A to Z.
    pub fn first(column: SortColumn) -> TableSort {
        TableSort { column, ascending: column != SortColumn::Updated }
    }

    /// What a click on `column`'s header makes of `current`: its natural way, then the reverse,
    /// then back to the band's own order.
    pub fn click(column: SortColumn, current: Option<TableSort>) -> Option<TableSort> {
        match current.filter(|c| c.column == column) {
            None => Some(TableSort::first(column)),
            Some(c) if c.ascending == TableSort::first(column).ascending => Some(TableSort { column, ascending: !c.ascending }),
            Some(_) => None,
        }
    }

    /// The rows in this order. Ties, and rows with nothing to sort by, keep their band order —
    /// the empty ones last either way.
    pub fn sorted<T: SortRow + Clone>(&self, rows: &[T]) -> Vec<T> {
        use std::cmp::Ordering;
        fn place<K: PartialOrd>(a: Option<K>, b: Option<K>, ascending: bool) -> Ordering {
            match (a, b) {
                (Some(x), Some(y)) if x != y => {
                    let order = x.partial_cmp(&y).unwrap_or(Ordering::Equal);
                    if ascending {
                        order
                    } else {
                        order.reverse()
                    }
                }
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                _ => Ordering::Equal,
            }
        }
        let mut out = rows.to_vec();
        out.sort_by(|a, b| match self.column {
            SortColumn::Updated => place(a.updated(), b.updated(), self.ascending),
            SortColumn::Author => place(a.author(), b.author(), self.ascending),
            SortColumn::Reviewer => place(a.reviewer(), b.reviewer(), self.ascending),
        });
        out
    }

    fn from_json(value: &Value) -> Option<TableSort> {
        let column = value.get("column")?.as_str()?;
        Some(TableSort { column: SortColumn::ALL.into_iter().find(|c| c.raw() == column)?, ascending: value.get("ascending")?.as_bool()? })
    }
}

// MARK: The settings

/// What the review workflow remembers: the skills chosen for it, the last one used, and which
/// review requests have already been announced and answered.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// The skills the Review menu offers, in the order they were chosen.
    pub skills: Vec<Skill>,
    /// The skill the last review started with: first in the menu.
    pub last_skill_id: Option<String>,
    /// A notification when a review is asked of you, or asked again.
    pub notify: bool,
    /// Review requests already announced. The first read fills it without announcing anything.
    pub announced: Vec<String>,
    pub seeded: bool,
    /// Review requests the user has answered by starting a review here.
    pub acknowledged: Vec<String>,
    pub mode: Mode,
    /// How the tables order their rows, when a column header was clicked.
    pub table_sort: Option<TableSort>,
    /// What starting a review does to the reviewers on GitHub.
    pub reviewer_action: ReviewerAction,
    /// The agent the Review sheet last started, or "none" when it only prepared the pod.
    pub last_agent: Option<String>,
    pub watch: Watch,
    /// Requests looked at in the app — the Git Ops count no longer includes them.
    pub seen: Vec<String>,
    /// The count on the Git Ops tab.
    pub badge: bool,
    pub loops: Vec<Loop>,
    /// Whether the Review sheet's "keep reviewing until I approve" box starts ticked.
    pub loop_by_default: bool,
    /// Whether its "delete the review pod when the loop ends" box starts ticked.
    pub delete_pod_when_done: bool,
    pub add_ons: Vec<AddOn>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            skills: Vec::new(),
            last_skill_id: None,
            notify: true,
            announced: Vec::new(),
            seeded: false,
            acknowledged: Vec::new(),
            mode: Mode::Mine,
            table_sort: None,
            reviewer_action: ReviewerAction::Ask,
            last_agent: None,
            watch: Watch::default(),
            seen: Vec::new(),
            badge: true,
            loops: Vec::new(),
            loop_by_default: true,
            delete_pod_when_done: true,
            add_ons: vec![AddOn::verdict()],
        }
    }
}

/// A flag with a fallback when the key is missing; a key of the wrong kind fails the
/// read.
fn flag(object: &Map<String, Value>, key: &str, fallback: bool) -> Option<bool> {
    match object.get(key) {
        None | Some(Value::Null) => Some(fallback),
        Some(value) => value.as_bool(),
    }
}

fn strings(object: &Map<String, Value>, key: &str) -> Option<Vec<String>> {
    match object.get(key) {
        None | Some(Value::Null) => Some(Vec::new()),
        Some(value) => value.as_array()?.iter().map(|v| v.as_str().map(str::to_string)).collect(),
    }
}

/// A whole list, or nothing when any one of it cannot be read.
fn list<T>(object: &Map<String, Value>, key: &str, read: impl Fn(&Value) -> Option<T>) -> Option<Option<Vec<T>>> {
    match object.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(value) => value.as_array()?.iter().map(read).collect::<Option<Vec<T>>>().map(Some),
    }
}

impl Settings {
    /// How many keys each list keeps; the oldest go first.
    pub const KEY_LIMIT: usize = 400;

    /// The settings as stored. Anything that cannot be read gives the defaults;
    /// a list of loops or add-ons that cannot be read is only itself lost.
    pub fn from_json(value: &Value) -> Settings {
        Settings::read(value).unwrap_or_default()
    }

    fn read(value: &Value) -> Option<Settings> {
        let object = value.as_object()?;
        let text = |key: &str| match object.get(key) {
            None | Some(Value::Null) => Some(None),
            Some(value) => value.as_str().map(|t| Some(t.to_string())),
        };
        let mode = match text("mode")? {
            None => Mode::Mine,
            Some(raw) => Mode::ALL.into_iter().find(|m| m.raw() == raw)?,
        };
        let reviewer_action = match text("reviewerAction")? {
            None => ReviewerAction::Ask,
            Some(raw) => ReviewerAction::parse(&raw)?,
        };
        Some(Settings {
            skills: list(object, "skills", Skill::from_json)?.unwrap_or_default(),
            last_skill_id: text("lastSkillID")?,
            notify: flag(object, "notify", true)?,
            announced: strings(object, "announced")?,
            seeded: flag(object, "seeded", false)?,
            acknowledged: strings(object, "acknowledged")?,
            mode,
            table_sort: object.get("tableSort").and_then(TableSort::from_json),
            reviewer_action,
            last_agent: text("lastAgent")?,
            watch: match object.get("watch") {
                None | Some(Value::Null) => Watch::default(),
                Some(value) => Watch::from_json(value)?,
            },
            seen: strings(object, "seen")?,
            badge: flag(object, "badge", true)?,
            loops: list(object, "loops", Loop::from_json).flatten().unwrap_or_default(),
            loop_by_default: flag(object, "loopByDefault", true)?,
            delete_pod_when_done: flag(object, "deletePodWhenDone", true)?,
            add_ons: list(object, "addOns", AddOn::from_json).flatten().unwrap_or_else(|| vec![AddOn::verdict()]),
        })
    }

    /// Writes every setting into `object`, leaving keys this does not know where they are.
    pub fn write_into(&self, object: &mut Map<String, Value>) {
        let mut set = |key: &str, value: Value| {
            if value.is_null() {
                object.remove(key);
            } else {
                object.insert(key.to_string(), value);
            }
        };
        set("skills", Value::Array(self.skills.iter().map(Skill::to_json).collect()));
        set("lastSkillID", json!(self.last_skill_id));
        set("notify", json!(self.notify));
        set("announced", json!(self.announced));
        set("seeded", json!(self.seeded));
        set("acknowledged", json!(self.acknowledged));
        set("mode", json!(self.mode.raw()));
        set("tableSort", self.table_sort.map(|s| json!({ "column": s.column.raw(), "ascending": s.ascending })).unwrap_or(Value::Null));
        set("reviewerAction", json!(self.reviewer_action.raw()));
        set("lastAgent", json!(self.last_agent));
        set("watch", self.watch.to_json());
        set("seen", json!(self.seen));
        set("badge", json!(self.badge));
        set("loops", Value::Array(self.loops.iter().map(Loop::to_json).collect()));
        set("loopByDefault", json!(self.loop_by_default));
        set("deletePodWhenDone", json!(self.delete_pod_when_done));
        set("addOns", Value::Array(self.add_ons.iter().map(AddOn::to_json).collect()));
    }

    pub fn default_add_ons(&self) -> Vec<AddOn> {
        self.add_ons.iter().filter(|a| a.on_by_default).cloned().collect()
    }

    /// The chosen skills, the last one used first.
    pub fn ordered_skills(&self) -> Vec<Skill> {
        let mut out = self.skills.clone();
        if let Some(index) = self.last_skill_id.as_ref().and_then(|last| out.iter().position(|s| s.id == *last)) {
            let skill = out.remove(index);
            out.insert(0, skill);
        }
        out
    }

    /// `list` with the keys it lacks, bounded: the oldest go first.
    pub fn appending(keys: &[String], list: &[String]) -> Vec<String> {
        let mut out = list.to_vec();
        for key in keys {
            if !out.contains(key) {
                out.push(key.clone());
            }
        }
        let over = out.len().saturating_sub(Settings::KEY_LIMIT);
        out.drain(..over);
        out
    }
}

impl Engine {
    /// The review workflow's settings as the state holds them.
    pub fn review_settings(&self) -> Settings {
        self.state.extra.get("settings").and_then(|s| s.get("review")).map(Settings::from_json).unwrap_or_default()
    }

    /// Changes the review settings; nothing is written when nothing changed.
    pub fn update_review_settings(&mut self, change: impl FnOnce(&mut Settings)) {
        let before = self.review_settings();
        let mut after = before.clone();
        change(&mut after);
        if after == before {
            return;
        }
        let settings = self.state.extra.entry("settings".to_string()).or_insert_with(|| json!({}));
        let Some(settings) = settings.as_object_mut() else { return };
        let review = settings.entry("review".to_string()).or_insert_with(|| json!({}));
        if !review.is_object() {
            *review = json!({});
        }
        if let Some(review) = review.as_object_mut() {
            after.write_into(review);
        }
        self.save_quietly();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::{PullRequest, PullRequestState};
    use crate::reviews::People;

    fn subject() -> Subject {
        Subject {
            url: "https://github.com/acme/api/pull/42".into(),
            number: 42,
            slug: "acme/api".into(),
            branch: "feat/x".into(),
            base: "main".into(),
            title: "Add x".into(),
            path: "/w/api.review-api-42".into(),
        }
    }

    #[test]
    fn prompt_placeholders_are_filled() {
        let subject = subject();
        assert_eq!(render("{invocation} {repo}#{number} --base {base}", "/kit:review", &subject), "/kit:review api#42 --base main");
        assert_eq!(
            render("Review {url} ({owner}, {slug}, {branch}) at {path}: {title}\n", "", &subject),
            "Review https://github.com/acme/api/pull/42 (acme, acme/api, feat/x) at /w/api.review-api-42: Add x"
        );
        let odd = Subject { title: "{url} {nothing}".into(), slug: "solo".into(), ..subject };
        assert_eq!(render("{title} {repo} [{owner}] {unknown} {", "", &odd), "{url} {nothing} solo [] {unknown} {");
    }

    #[test]
    fn the_notice_names_whose_review_it_is_and_the_commit() {
        let agent = Some(Provider::ClaudeCode);
        assert!(!notice_applies(None, Some("sam"), "me"), "a pod prepared with no agent is not a review yet");
        assert!(!notice_applies(agent, Some("Me"), "me"), "never on the user's own pull request");
        assert!(notice_applies(agent, Some("sam"), "me"));
        assert!(notice_applies(agent, None, "me") && notice_applies(agent, Some("sam"), ""));
        assert!(is_re_review(Some(ReviewStatus::NewCommits)) && is_re_review(Some(ReviewStatus::Reviewed)));
        assert!(!is_re_review(Some(ReviewStatus::Requested)) && !is_re_review(None));
        assert_eq!(
            notice_body("kim", "0123456789abcdef", false),
            "🐒 **Baboon.sh** · Review in progress\n\n@kim started reviewing this pull request at `0123456`. The review will be posted here when it's done.\n\n<sub>Automated notice from [Baboon.sh](https://github.com/sumanthakkala/baboon.sh).</sub>"
        );
        let again = notice_body("", "", true);
        assert!(again.contains("Re-review in progress\n\nA reviewer started re-reviewing this pull request, the latest changes"));
    }

    #[test]
    fn standing_instructions_follow_the_message() {
        let quiet = AddOn { id: "x".into(), title: "X".into(), text: "  \n".into(), on_by_default: true };
        let more = AddOn { id: "y".into(), title: "Y".into(), text: " Be brief. ".into(), on_by_default: false };
        assert_eq!(AddOn::appending(std::slice::from_ref(&quiet), " hello "), " hello ", "nothing to add leaves the message as it was");
        assert_eq!(AddOn::appending(&[quiet.clone(), more.clone()], " hello \n"), "hello\n\nBe brief.");
        assert_eq!(AddOn::appending(&[more.clone(), AddOn::verdict()], "").split("\n\n").count(), 2);
        let settings = Settings { add_ons: vec![more, AddOn::verdict()], ..Settings::default() };
        assert_eq!(settings.default_add_ons().iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["verdict"]);
    }

    #[test]
    fn key_lists_stay_bounded() {
        let many: Vec<String> = (0..Settings::KEY_LIMIT + 50).map(|i| format!("k{i}")).collect();
        let kept = Settings::appending(&many, &[]);
        assert_eq!(kept.len(), Settings::KEY_LIMIT);
        assert_eq!(kept.last(), many.last(), "the oldest go first");
        assert_eq!(Settings::appending(&["b".into(), "a".into()], &["a".into()]), ["a", "b"]);
    }

    #[test]
    fn older_settings_read_with_the_defaults_and_a_bad_list_loses_only_itself() {
        let settings = Settings::from_json(&json!({}));
        assert_eq!(settings, Settings::default());
        assert_eq!((settings.mode, settings.notify, settings.seeded), (Mode::Mine, true, false));
        assert_eq!(settings.reviewer_action, ReviewerAction::Ask);
        assert_eq!(settings.add_ons, [AddOn::verdict()]);
        assert!(settings.watch.me && !settings.watch.is_empty());

        let partly = Settings::from_json(&json!({
            "mode": "everyone", "badge": false, "watch": { "me": false, "teams": ["acme/eng"] },
            "loops": [{ "id": "acme/api#1" }], "addOns": [{ "id": "half" }], "tableSort": { "column": "sideways" },
            "seen": ["a"]
        }));
        assert_eq!((partly.mode, partly.badge, partly.seen.len()), (Mode::Everyone, false, 1));
        assert_eq!(partly.watch, Watch { me: false, people: vec![], teams: vec!["acme/eng".into()], unassigned: false });
        assert!(partly.loops.is_empty() && partly.table_sort.is_none());
        assert_eq!(partly.add_ons, [AddOn::verdict()]);
        assert_eq!(
            Settings::from_json(&json!({ "mode": "sideways", "badge": false })),
            Settings::default(),
            "one unreadable value refuses the whole"
        );
    }

    #[test]
    fn a_loop_goes_round_through_the_settings() {
        let mut one = Loop::new("Acme/API", 7, Provider::Codex);
        assert_eq!(one.id, "acme/api#7");
        assert!(one.is_active() && !one.deletes_pod(true));
        one.status = LoopStatus::Approved;
        assert!(one.deletes_pod(true) && !one.deletes_pod(false));
        one.delete_pod_when_done = Some(true);
        assert!(one.deletes_pod(false));
        one.pod_deleted = Some(true);
        assert!(!one.deletes_pod(true));
        one.last_run_at = Some(1_790_000_000);
        one.last_terminal = Some("T".into());

        let skill = Skill {
            id: "claudeCode:/kit:review".into(),
            provider: Provider::ClaudeCode,
            name: "kit:review".into(),
            invocation: "/kit:review".into(),
            source: "kit plugin".into(),
            summary: String::new(),
            prompt_template: "/kit:review {url}".into(),
        };
        let other = Skill { id: "custom:1".into(), name: "mine".into(), ..skill.clone() };
        assert!(other.is_custom() && !skill.is_custom());
        let settings = Settings {
            skills: vec![skill.clone(), other.clone()],
            last_skill_id: Some("custom:1".into()),
            table_sort: TableSort::click(SortColumn::Author, None),
            loops: vec![one],
            last_agent: Some("none".into()),
            ..Settings::default()
        };
        assert_eq!(settings.ordered_skills(), [other, skill]);

        let mut stored = json!({ "kept": "as it was", "lastSkillID": "old", "tableSort": { "column": "updated", "ascending": true } });
        settings.write_into(stored.as_object_mut().unwrap());
        assert_eq!(stored["kept"], "as it was");
        assert_eq!(stored["loops"][0]["lastRunAt"], from_unix(1_790_000_000));
        assert!(stored["loops"][0].get("note").is_none(), "an unset value has no key");
        assert_eq!(Settings::from_json(&stored), settings);

        let cleared = Settings { last_skill_id: None, table_sort: None, ..settings };
        cleared.write_into(stored.as_object_mut().unwrap());
        assert!(stored.get("lastSkillID").is_none() && stored.get("tableSort").is_none());
    }

    fn row(number: u64, author: &str, requested: &[&str], updated: Option<&str>) -> RepoPullRequest {
        RepoPullRequest {
            repo: "acme/api".into(),
            pr: PullRequest {
                number,
                title: String::new(),
                url: String::new(),
                state: PullRequestState::Open,
                is_draft: false,
                review_decision: None,
                mergeable: None,
                comments: 0,
                checks: None,
                base_ref_name: "main".into(),
                updated_at: updated.map(str::to_string),
                head_ref_name: "b".into(),
                additions: None,
                deletions: None,
                changed_files: None,
            },
            people: People { author: author.into(), requested: requested.iter().map(|r| r.to_string()).collect(), ..People::default() },
        }
    }

    #[test]
    fn a_table_sorts_by_a_column_and_a_third_click_gives_the_band_back() {
        let first = TableSort::click(SortColumn::Updated, None).unwrap();
        assert!(!first.ascending, "newest first");
        let second = TableSort::click(SortColumn::Updated, Some(first)).unwrap();
        assert!(second.ascending);
        assert_eq!(TableSort::click(SortColumn::Updated, Some(second)), None);
        assert_eq!(TableSort::click(SortColumn::Author, Some(second)), Some(TableSort { column: SortColumn::Author, ascending: true }));

        let rows = [
            row(1, "Zed", &[], Some("2026-09-01T00:00:00Z")),
            row(2, "", &["kim"], None),
            row(3, "amy", &["Bo"], Some("2026-09-03T00:00:00Z")),
            row(4, "amy", &[], Some("2026-09-02T00:00:00Z")),
        ];
        let numbers = |sort: TableSort| sort.sorted(&rows).iter().map(|r| r.pr.number).collect::<Vec<_>>();
        assert_eq!(numbers(first), [3, 4, 1, 2], "newest first, the one with no date last");
        assert_eq!(numbers(second), [1, 4, 3, 2], "and last the other way too");
        assert_eq!(numbers(TableSort::first(SortColumn::Author)), [3, 4, 1, 2], "A to Z, ties in band order");
        assert_eq!(numbers(TableSort { column: SortColumn::Reviewer, ascending: false }), [2, 3, 1, 4]);
    }

    #[test]
    fn a_review_under_way_is_over_when_github_the_terminal_or_the_clock_says_so() {
        let flight = InFlight { started_at: 1000.0, terminal: "T".into() };
        let mut item = row(1, "sam", &[], None);
        assert!(flight.is_done(None, false, 1001.0), "its terminal is gone");
        assert!(flight.is_done(None, true, 1000.0 + InFlight::LIMIT + 1.0));
        assert!(!flight.is_done(None, true, 2000.0), "a read that came back short is not a review posted");
        assert!(!flight.is_done(Some(&item), true, 2000.0));
        item.people.viewer_reviewed_at = Some(900.0);
        assert!(!flight.is_done(Some(&item), true, 2000.0), "a review from before this one started");
        item.people.viewer_reviewed_at = Some(950.0);
        assert!(flight.is_done(Some(&item), true, 2000.0), "within the minute's leeway");
        item.people.viewer_reviewed_at = None;
        item.pr.state = PullRequestState::Merged;
        assert!(flight.is_done(Some(&item), true, 2000.0));
    }

    #[test]
    fn a_run_says_what_it_is() {
        assert_eq!(Run::default().summary(), "pod only");
        assert_eq!(Run { agent: Some(Provider::Codex), ..Run::default() }.summary(), "Codex session");
    }
}

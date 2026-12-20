//! The Pull Requests board: every pull request in scope with everything this app knows it
//! touches — its repository, the worktree its branch is checked out in, that worktree's pod and
//! the pod's tickets — and where each stands with the signed-in account.
//!
//! Two sources, merged by pull request: the branches checked out in the scope's worktrees (full
//! detail), and the review queue — every pull request on the tracked repositories and, across
//! every project, the ones asking for the user's review wherever they are. A pull request in
//! both is one row with both halves.
//!
//! **The watch.** A review request is announced once, keyed by when it was made: a re-request
//! after a review is a new key, so the author asking again is news again. The first read ever
//! only remembers what is already there. A request that no longer stands has its notification
//! taken back.

use crate::engine::Engine;
use crate::github::{repo_slug, GitHub, PullRequest, PullRequestState, RepoBranch};
use crate::models::{IssueRef, Pod, Project, Worktree};
use crate::process::Provider;
use crate::review_checkout::pod_slug;
use crate::review_settings::{self as settings, InFlight, Mode, Settings, Watch, WatchMatch};
use crate::reviews::{People, RepoPullRequest, ReviewQueue, ReviewStatus, ReviewerAction};
use crate::scan::ScanResult;
use crate::skills::Skill;
use crate::time::parse_iso;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use uuid::Uuid;

/// How much the Pull Requests page covers: one project, or all of them at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    All,
    Project(Uuid),
}

/// The bands the page reads in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Group {
    Open,
    Draft,
    Merged,
    Closed,
    AskedOfYou,
    Watched,
    NewCommits,
    ReviewedByYou,
}

impl Group {
    /// The bands a list by state is cut into, in order.
    pub const STATES: [Group; 4] = [Group::Open, Group::Draft, Group::Merged, Group::Closed];
    /// The bands the Reviews list is cut into.
    pub const REVIEW_BANDS: [Group; 4] = [Group::AskedOfYou, Group::Watched, Group::NewCommits, Group::ReviewedByYou];

    pub fn title(self) -> &'static str {
        match self {
            Group::Open => "Open",
            Group::Draft => "Drafts",
            Group::Merged => "Merged",
            Group::Closed => "Closed",
            Group::AskedOfYou => "Asked of you",
            Group::Watched => "Asked of people you watch",
            Group::NewCommits => "New commits since your review",
            Group::ReviewedByYou => "Reviewed by you · waiting on the author",
        }
    }

    fn order(self) -> usize {
        Group::STATES.iter().chain(&Group::REVIEW_BANDS).position(|g| *g == self).unwrap_or(usize::MAX)
    }
}

/// One pull request with everything this app knows it touches: a row of the page.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub pr: PullRequest,
    /// The project the repository is in; none for a pull request that asks the signed-in user
    /// for a review in a repository no project tracks.
    pub project: Option<Project>,
    pub repo_name: String,
    /// "owner/name" on GitHub, when the repository has an origin there.
    pub slug: Option<String>,
    /// The worktree the branch is checked out in, when one is.
    pub worktree: Option<Worktree>,
    /// The pod that worktree belongs to, when it belongs to one.
    pub pod: Option<Pod>,
    pub issues: Vec<IssueRef>,
    /// Who is on it and where the signed-in user stands, once the review queue has been read.
    pub people: Option<People>,
}

impl Entry {
    /// Lower-cased: a remote's spelling of the repository and GitHub's can differ in case.
    pub fn id(&self) -> String {
        format!("{}#{}", self.slug.as_deref().unwrap_or(&self.repo_name), self.pr.number).to_lowercase()
    }

    pub fn branch(&self) -> String {
        if self.pr.head_ref_name.is_empty() {
            self.worktree.as_ref().and_then(|w| w.branch.clone()).unwrap_or_default()
        } else {
            self.pr.head_ref_name.clone()
        }
    }

    pub fn review_status(&self) -> ReviewStatus {
        self.people.as_ref().map(People::review_status).unwrap_or(ReviewStatus::None)
    }

    /// Made by Git Ops to review this pull request.
    pub fn is_review_pod(&self) -> bool {
        self.pod.as_ref().is_some_and(|pod| review_target(pod).is_some())
    }

    /// Open work first, and drafts apart from it, because a draft is not waiting for anyone.
    pub fn group(&self) -> Group {
        match self.pr.state {
            PullRequestState::Open if self.pr.is_draft => Group::Draft,
            PullRequestState::Open => Group::Open,
            PullRequestState::Merged => Group::Merged,
            PullRequestState::Closed => Group::Closed,
        }
    }

    /// The title with a ticket identifier it already carries taken out, when the row's own
    /// ticket is named in it: `fix: DEMO-31 — resolve every report` reads `fix: resolve every
    /// report`, and the identifier stays in the Ticket column.
    pub fn display_title(&self) -> String {
        let mut out = self.pr.title.clone();
        for id in self.issues.iter().map(|i| i.identifier.as_str()).filter(|id| !id.is_empty()) {
            for pattern in [format!("{id} — "), format!("{id} – "), format!("{id} - "), format!("{id}: "), format!("{id} ")] {
                if let Some((start, end)) = find_ignoring_case(&out, &pattern) {
                    out.replace_range(start..end, "");
                    break;
                }
            }
        }
        let out = out.trim_matches(|c| c == ' ' || c == '\t');
        if out.is_empty() {
            self.pr.title.clone()
        } else {
            out.to_string()
        }
    }
}

/// Where `needle` is in `text`, letters compared without their case.
fn find_ignoring_case(text: &str, needle: &str) -> Option<(usize, usize)> {
    let wanted: Vec<String> = needle.chars().map(|c| c.to_lowercase().collect()).collect();
    text.char_indices().find_map(|(start, _)| {
        let mut end = start;
        let mut letters = text[start..].chars();
        for want in &wanted {
            let letter = letters.next()?;
            if letter.to_lowercase().collect::<String>() != *want {
                return None;
            }
            end += letter.len_utf8();
        }
        Some((start, end))
    })
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The pull request a review pod was made for: "owner/name" and its number.
pub fn review_target(pod: &Pod) -> Option<(String, u64)> {
    let review = pod.record.as_ref()?.extra.get("review")?;
    Some((review.get("repo")?.as_str()?.to_string(), review.get("number")?.as_u64()?))
}

/// A repository's name on GitHub by its name here, for those with an origin there.
pub fn github_repos(scan: &ScanResult) -> BTreeMap<String, String> {
    scan.remotes.iter().filter_map(|(name, url)| Some((name.clone(), repo_slug(url)?))).collect()
}

/// A login a person has: not a team (`org/slug`) and not a bot (`name[bot]`).
pub fn is_user_login(login: &str) -> bool {
    !login.is_empty() && login.chars().count() <= 39 && login.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// A match's key: the signed-in account's is the request's own (so a re-request is news);
/// anyone else's is the pull request and who, standing for as long as it stands.
pub fn watch_key(found: &WatchMatch, id: &str, people: &People) -> String {
    if found.target == "me" {
        people.request_key(id)
    } else {
        format!("{id}|{}", found.target)
    }
}

/// Where a review happens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceKind {
    OwnWorktree,
    ReviewPod,
    NewPod,
}

/// A notification to put up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: String,
    /// The pull request's id: what a later withdrawal names.
    pub id: String,
}

/// What a read of the queue asks of whoever owns the notifications.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Announcement {
    /// Notifications to take back: their requests no longer stand.
    pub withdrawn: Vec<String>,
    pub notices: Vec<Notice>,
    pub play_sound: bool,
}

/// What the review workflow holds in memory between reads; none of it is saved.
#[derive(Debug, Clone, Default)]
pub struct ReviewState {
    /// The pull requests of the branch checked out in each worktree, by path: three at most.
    pub pull_request_lists: HashMap<String, Vec<PullRequest>>,
    /// Why the last look at them failed.
    pub pull_requests_error: Option<String>,
    /// When they were last read whole (seconds).
    pub pull_requests_checked_at: Option<f64>,
    pub queue: Option<ReviewQueue>,
    pub queue_error: Option<String>,
    /// Requests the user made of themselves here, by pull request, and when (seconds).
    pub self_requested: HashMap<String, f64>,
    /// Pull requests whose review is being set up right now.
    pub starting: HashSet<String>,
    /// Reviews started here and not yet posted.
    pub in_flight: HashMap<String, InFlight>,
    /// Each standing watch key and the pull request it is of.
    pub watch_standing: HashMap<String, String>,
    /// Watched pull requests with a standing request not yet looked at or answered here.
    pub watch_unseen: usize,
}

type Standing = (RepoPullRequest, Vec<WatchMatch>, Vec<String>);

impl Engine {
    fn viewer(&self) -> &str {
        self.reviews.queue.as_ref().map(|q| q.viewer.as_str()).unwrap_or("")
    }

    fn projects_in(&self, scope: Scope) -> Vec<&Project> {
        self.state.projects.iter().filter(|p| scope == Scope::All || scope == Scope::Project(p.id)).collect()
    }

    // MARK: What is read

    /// Every GitHub repository the scanned projects have, once each.
    pub fn tracked_github_repos(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for project in &self.state.projects {
            let Some(scan) = self.scans.get(&project.id) else { continue };
            let mut slugs: Vec<String> = github_repos(scan).into_values().collect();
            slugs.sort();
            out.extend(slugs.into_iter().filter(|slug| seen.insert(slug.to_lowercase())));
        }
        out
    }

    /// The searches the watched people and teams need, beyond the tracked repositories.
    pub fn review_watch_searches(&self) -> Vec<String> {
        let watch = self.review_settings().watch;
        let people = watch.people.iter().filter(|login| is_user_login(login)).map(|login| format!("review-requested:{login}"));
        let teams = watch
            .teams
            .iter()
            .filter(|team| team.split('/').filter(|part| !part.is_empty()).count() == 2)
            .map(|team| format!("team-review-requested:{team}"));
        people.chain(teams).collect()
    }

    /// The branches to ask GitHub about for `projects` (all scanned ones when unset): each
    /// (repository, branch) once, the worktrees holding it, and every worktree asked about.
    pub fn pull_request_targets(&self, projects: Option<&[Uuid]>) -> (Vec<RepoBranch>, HashMap<RepoBranch, Vec<String>>, HashSet<String>) {
        let (mut targets, mut by_target, mut asked) = (Vec::new(), HashMap::<RepoBranch, Vec<String>>::new(), HashSet::new());
        for project in &self.state.projects {
            if projects.is_some_and(|wanted| !wanted.contains(&project.id)) {
                continue;
            }
            let Some(scan) = self.scans.get(&project.id) else { continue };
            let slugs = github_repos(scan);
            for (repo_name, list) in &scan.worktrees {
                let Some(slug) = slugs.get(repo_name) else { continue };
                for worktree in list {
                    let Some(branch) = &worktree.branch else { continue };
                    asked.insert(worktree.path.clone());
                    let target = RepoBranch { repo: slug.clone(), branch: branch.clone() };
                    if !by_target.contains_key(&target) {
                        targets.push(target.clone());
                    }
                    by_target.entry(target).or_default().push(worktree.path.clone());
                }
            }
        }
        (targets, by_target, asked)
    }

    /// Takes what GitHub found for the branches asked about. Only the worktrees this pass
    /// asked about are rewritten: a pass over one project must not wipe what another's found.
    pub fn take_pull_requests(
        &mut self,
        mut found: HashMap<RepoBranch, Vec<PullRequest>>,
        by_target: &HashMap<RepoBranch, Vec<String>>,
        asked: &HashSet<String>,
    ) {
        let lists = &mut self.reviews.pull_request_lists;
        lists.retain(|path, _| !asked.contains(path));
        for (target, paths) in by_target {
            let Some(mut list) = found.remove(target).filter(|list| !list.is_empty()) else { continue };
            // Open first, then the most recently touched.
            list.sort_by(|a, b| {
                let open = |pr: &PullRequest| pr.state != PullRequestState::Open;
                open(a).cmp(&open(b)).then(updated(b).total_cmp(&updated(a)))
            });
            list.truncate(3);
            for path in paths {
                lists.insert(path.clone(), list.clone());
            }
        }
        self.reviews.pull_requests_error = None;
        self.reviews.pull_requests_checked_at = Some(crate::time::now_seconds());
    }

    /// What Settings → GitHub says of the pull requests: how many worktrees have one and when
    /// they were looked at, or why the last look failed.
    pub fn pull_requests_line(&self, now: f64) -> String {
        if let Some(error) = &self.reviews.pull_requests_error {
            return error.clone();
        }
        let Some(at) = self.reviews.pull_requests_checked_at else { return "Not checked yet.".to_string() };
        let count = self.reviews.pull_request_lists.values().filter(|list| !list.is_empty()).count();
        let ago = match crate::live::relative(at, now) {
            now if now == "now" => "just now".to_string(),
            ago => ago,
        };
        format!("{count} worktree{} with a pull request, checked {ago}", if count == 1 { "" } else { "s" })
    }

    /// Asks GitHub for the pull requests of every branch checked out in `projects`.
    pub fn refresh_pull_requests(&mut self, github: &GitHub, projects: Option<&[Uuid]>) {
        let (targets, by_target, asked) = self.pull_request_targets(projects);
        match github.pull_requests(&targets) {
            Ok(found) => self.take_pull_requests(found, &by_target, &asked),
            Err(error) => self.reviews.pull_requests_error = Some(error.message),
        }
    }

    /// Takes a read of the review queue: the rows of repositories it could not reach are kept
    /// from the last read, the watched requests are announced, and the reviews this read shows
    /// are done are no longer under way.
    pub fn take_review_queue(&mut self, queue: ReviewQueue, now: f64, terminal_exists: impl Fn(&str) -> bool) -> Announcement {
        let queue = queue.keeping_rows(self.reviews.queue.as_ref());
        self.reviews.queue = Some(queue.clone());
        self.reviews.queue_error = None;
        let announcement = self.announce_review_requests(&queue, now);
        self.settle_reviews_in_flight(&queue, now, terminal_exists);
        announcement
    }

    /// Ends the reviews this read of the queue shows are done: your review posted since the
    /// start, the pull request merged or closed; or whose terminal has been closed; or started
    /// longer ago than any review runs.
    pub fn settle_reviews_in_flight(&mut self, queue: &ReviewQueue, now: f64, terminal_exists: impl Fn(&str) -> bool) {
        let by_id: HashMap<String, &RepoPullRequest> =
            queue.pull_requests.iter().rev().map(|item| (item.id().to_lowercase(), item)).collect();
        self.reviews.in_flight.retain(|id, flight| !flight.is_done(by_id.get(id).copied(), terminal_exists(&flight.terminal), now));
    }

    /// How many reviews are under way: started here and not yet posted.
    pub fn reviews_at_work(&self) -> usize {
        self.reviews.in_flight.len()
    }

    // MARK: The watch

    /// Why a pull request is on the watch — nothing when it is not open.
    pub fn watch_matches(&self, pr: &PullRequest, people: &People) -> Vec<WatchMatch> {
        self.watch_matches_with(&self.review_settings().watch, pr, people)
    }

    fn watch_matches_with(&self, watch: &Watch, pr: &PullRequest, people: &People) -> Vec<WatchMatch> {
        if pr.state != PullRequestState::Open {
            return Vec::new();
        }
        let viewer = self.viewer();
        let asked = |name: &str| people.requested.iter().any(|r| same(r, name));
        let mut out = Vec::new();
        if watch.me && people.requested_of_viewer {
            out.push(WatchMatch { target: "me".into(), who: "you".into() });
        }
        for login in watch.people.iter().filter(|login| !same(login, viewer) && asked(login)) {
            out.push(WatchMatch { target: format!("u:{}", login.to_lowercase()), who: login.clone() });
        }
        for team in watch.teams.iter().filter(|team| asked(team)) {
            out.push(WatchMatch { target: format!("t:{}", team.to_lowercase()), who: team.clone() });
        }
        if watch.unassigned && !pr.is_draft && people.requested.is_empty() && people.reviews.iter().all(|r| same(&r.author, &people.author))
        {
            out.push(WatchMatch { target: "none".into(), who: "nobody yet".into() });
        }
        out
    }

    /// Every standing match on the queue, by pull request, with its keys.
    fn standing_watch(&self, queue: &ReviewQueue) -> Vec<Standing> {
        let watch = self.review_settings().watch;
        queue
            .pull_requests
            .iter()
            .filter_map(|item| {
                let matches = self.watch_matches_with(&watch, &item.pr, &item.people);
                if matches.is_empty() {
                    return None;
                }
                let id = item.id().to_lowercase();
                let keys = matches.iter().map(|m| watch_key(m, &id, &item.people)).collect();
                Some((item.clone(), matches, keys))
            })
            .collect()
    }

    /// Announces each watched request not announced before, withdraws the notifications of the
    /// ones no longer standing, and recounts the tab. A request the user made of themselves
    /// here is taken as announced and answered at once.
    pub fn announce_review_requests(&mut self, queue: &ReviewQueue, now: f64) -> Announcement {
        let standing = self.standing_watch(queue);
        self.reviews.self_requested.retain(|_, at| now - *at < 3600.0);
        let own: Vec<String> = queue
            .pull_requests
            .iter()
            .filter(|item| {
                let id = item.id().to_lowercase();
                match (self.reviews.self_requested.get(&id), item.people.requested_at) {
                    (Some(at), Some(asked)) => item.people.requested_of_viewer && asked >= at - 120.0,
                    _ => false,
                }
            })
            .map(|item| item.people.request_key(&item.id().to_lowercase()))
            .collect();
        let review = self.review_settings();
        if own.iter().any(|key| !review.acknowledged.contains(key)) {
            self.update_review_settings(|s| s.acknowledged = Settings::appending(&own, &s.acknowledged));
        }
        let all_keys: HashSet<&String> = standing.iter().flat_map(|(_, _, keys)| keys).collect();
        let fresh: Vec<&Standing> =
            standing.iter().filter(|(_, _, keys)| keys.iter().any(|k| !review.announced.contains(k) && !own.contains(k))).collect();
        let seeded = review.seeded;
        // Someone else's request that stopped standing is forgotten, so the same request made
        // again is news again; the signed-in account's are keyed by when they were made instead.
        let lapsed = |key: &String| key.contains('|') && !all_keys.contains(key);
        let mut sorted: Vec<String> = all_keys.iter().map(|k| (*k).clone()).collect();
        sorted.sort();
        let kept: Vec<String> = review.announced.iter().filter(|k| !lapsed(k)).cloned().collect();
        let announced = Settings::appending(&sorted, &kept);
        let seen: Vec<String> = review.seen.iter().filter(|k| !lapsed(k)).cloned().collect();
        self.update_review_settings(|s| {
            s.announced = announced;
            s.seen = seen;
            s.seeded = true;
        });

        // Not sticky: a notification whose request no longer stands is taken back.
        let mut next: HashMap<String, String> = HashMap::new();
        for (item, _, keys) in &standing {
            for key in keys {
                next.insert(key.clone(), item.id().to_lowercase());
            }
        }
        let still: HashSet<&String> = next.values().collect();
        let mut withdrawn: Vec<String> = self
            .reviews
            .watch_standing
            .iter()
            .filter(|(key, note)| !next.contains_key(*key) && !still.contains(note))
            .map(|(_, note)| note.clone())
            .collect();
        withdrawn.sort();
        withdrawn.dedup();
        self.reviews.watch_standing = next;
        self.update_review_badge();

        let mut out = Announcement { withdrawn, ..Announcement::default() };
        if !seeded || !review.notify {
            return out;
        }
        for (item, matches, _) in &fresh {
            let who = if item.people.author.is_empty() { String::new() } else { format!(" from {}", item.people.author) };
            let title = match matches.first().map(|m| m.target.as_str()) {
                Some("me") if item.people.viewer_reviewed_at.is_some() => "Review requested again".to_string(),
                Some("me") => "Review requested".to_string(),
                Some("none") => "Pull request with no reviewer".to_string(),
                _ => format!("Review requested of {}", matches.iter().map(|m| m.who.as_str()).collect::<Vec<_>>().join(", ")),
            };
            out.notices.push(Notice {
                title,
                body: format!("{}#{}{who}: {}", item.repo, item.pr.number, item.pr.title),
                id: item.id().to_lowercase(),
            });
        }
        let sound = self.state.extra.get("settings").and_then(|s| s.get("agentAlertSound")).and_then(Value::as_bool).unwrap_or(true);
        out.play_sound = !fresh.is_empty() && sound;
        out
    }

    /// Recounts the Git Ops tab: watched pull requests with a standing request not yet looked
    /// at or answered here.
    pub fn update_review_badge(&mut self) {
        let review = self.review_settings();
        let count = match &self.reviews.queue {
            Some(queue) if review.badge => {
                let done: HashSet<&String> = review.seen.iter().chain(&review.acknowledged).collect();
                self.standing_watch(queue).iter().filter(|(_, _, keys)| keys.iter().any(|k| !done.contains(k))).count()
            }
            _ => 0,
        };
        self.reviews.watch_unseen = count;
    }

    /// Every standing request counts as looked at: the tab's count goes, and so do the
    /// notifications already delivered (their ids are the answer). The requests themselves stay
    /// listed until answered.
    pub fn mark_review_requests_seen(&mut self) -> Vec<String> {
        let Some(queue) = self.reviews.queue.clone() else { return Vec::new() };
        let standing = self.standing_watch(&queue);
        let seen = self.review_settings().seen;
        let keys: Vec<String> = standing.iter().flat_map(|(_, _, keys)| keys).filter(|k| !seen.contains(k)).cloned().collect();
        if !keys.is_empty() {
            self.update_review_settings(|s| s.seen = Settings::appending(&keys, &s.seen));
        }
        self.update_review_badge();
        standing.iter().map(|(item, _, _)| item.id().to_lowercase()).collect()
    }

    /// Changes whose requests are watched. Answers whether the searches changed, when the next
    /// read should ask GitHub for the new ones at once.
    pub fn update_review_watch(&mut self, change: impl FnOnce(&mut Watch)) -> bool {
        let before = self.review_settings().watch;
        let mut watch = before.clone();
        change(&mut watch);
        watch.people = unique_names(&watch.people);
        watch.teams = unique_names(&watch.teams);
        if watch == before {
            return false;
        }
        let searches_changed = watch.people != before.people || watch.teams != before.teams;
        self.update_review_settings(|s| s.watch = watch);
        self.update_review_badge();
        searches_changed
    }

    /// Who could be watched, from the pull requests already read: everyone who opened, was
    /// asked on or reviewed one, and every team asked.
    pub fn review_watch_candidates(&self) -> (Vec<String>, Vec<String>) {
        let viewer = self.viewer();
        let (mut people, mut teams) = (BTreeMap::new(), BTreeMap::new());
        for item in self.reviews.queue.iter().flat_map(|q| &q.pull_requests) {
            let names =
                std::iter::once(&item.people.author).chain(&item.people.requested).chain(item.people.reviews.iter().map(|r| &r.author));
            for name in names.filter(|name| !name.is_empty()) {
                if name.contains('/') {
                    teams.insert(name.to_lowercase(), name.clone());
                } else if is_user_login(name) && !same(name, viewer) {
                    people.insert(name.to_lowercase(), name.clone());
                }
            }
        }
        (people.into_values().collect(), teams.into_values().collect())
    }

    /// What a row says about why it is on the watch, when it is not the signed-in account's.
    pub fn watch_tag(&self, entry: &Entry) -> Option<String> {
        let people = entry.people.as_ref()?;
        let others: Vec<WatchMatch> = self.watch_matches(&entry.pr, people).into_iter().filter(|m| m.target != "me").collect();
        let first = others.first()?;
        if first.target == "none" {
            return Some("No reviewer".into());
        }
        let name = first.who.split('/').rfind(|part| !part.is_empty()).unwrap_or(&first.who);
        let more = if others.len() > 1 { format!(" +{}", others.len() - 1) } else { String::new() };
        Some(format!("For {name}{more}"))
    }

    /// Whether a row's review request is still unanswered here: asked, and no review started
    /// from this app since it was asked.
    pub fn is_unseen_review_request(&self, entry: &Entry) -> bool {
        let Some(people) = &entry.people else { return false };
        let review = self.review_settings();
        self.watch_matches(&entry.pr, people).iter().any(|found| {
            let key = watch_key(found, &entry.id(), people);
            !review.acknowledged.contains(&key) && !review.seen.contains(&key)
        })
    }

    /// How many watched pull requests stand (asks, not reviews already given), and how many of
    /// those have not been looked at.
    pub fn review_request_counts(&self) -> (usize, usize) {
        let asks = self
            .pull_request_board_in(Scope::All, Mode::Review)
            .iter()
            .filter(|entry| matches!(self.review_band(entry), Some(Group::AskedOfYou | Group::Watched)))
            .count();
        (asks, self.reviews.watch_unseen)
    }

    /// Where a pull request stands in the Reviews list: asked of you, asked of someone watched,
    /// moved on since your review, or reviewed by you and waiting on its author. `None` when
    /// it is none of those.
    pub fn review_band(&self, entry: &Entry) -> Option<Group> {
        let people = entry.people.as_ref().filter(|_| entry.pr.state == PullRequestState::Open)?;
        let matches = self.watch_matches(&entry.pr, people);
        if matches.iter().any(|m| m.target == "me") {
            return Some(Group::AskedOfYou);
        }
        if !matches.is_empty() {
            return Some(Group::Watched);
        }
        let viewer = self.viewer();
        if viewer.is_empty() || same(&people.author, viewer) {
            return None;
        }
        match people.review_status() {
            ReviewStatus::NewCommits => Some(Group::NewCommits),
            ReviewStatus::None => None,
            _ => people.viewer_reviewed_at.map(|_| Group::ReviewedByYou),
        }
    }

    /// What a row says about where it stands with you, or why it is watched.
    pub fn review_tag(&self, entry: &Entry) -> Option<String> {
        let people = entry.people.as_ref()?;
        match people.review_status() {
            ReviewStatus::Reviewed => Some(
                match people.viewer_review_state.as_deref() {
                    Some("APPROVED") => "You approved",
                    Some("CHANGES_REQUESTED") => "You asked for changes",
                    Some("COMMENTED") => "You commented",
                    _ => "You reviewed",
                }
                .to_string(),
            ),
            ReviewStatus::None => self.watch_tag(entry),
            status => status.tag().map(str::to_string),
        }
    }

    /// A review started here answers the request: no longer marked. Answers whether there was
    /// one to answer, when its notification is to be taken back.
    pub fn acknowledge_review_request(&mut self, entry: &Entry) -> bool {
        let Some(people) = entry.people.as_ref().filter(|p| p.review_status().is_ask()) else { return false };
        let key = people.request_key(&entry.id());
        if self.review_settings().acknowledged.contains(&key) {
            return false;
        }
        self.update_review_settings(|s| s.acknowledged = Settings::appending(std::slice::from_ref(&key), &s.acknowledged));
        self.update_review_badge();
        true
    }

    // MARK: Skills

    pub fn is_review_skill_chosen(&self, id: &str) -> bool {
        self.review_settings().skills.iter().any(|s| s.id == id)
    }

    /// Offers a skill in the Review menu, or stops offering it.
    pub fn set_review_skill(&mut self, skill: &Skill, chosen: bool) {
        self.update_review_settings(|s| {
            s.skills.retain(|other| other.id != skill.id);
            if chosen {
                s.skills.push(skill.clone());
            } else if s.last_skill_id.as_deref() == Some(skill.id.as_str()) {
                s.last_skill_id = None;
            }
        });
    }

    pub fn update_review_skill(&mut self, skill: &Skill) {
        self.update_review_settings(|s| {
            if let Some(mine) = s.skills.iter_mut().find(|other| other.id == skill.id) {
                *mine = skill.clone();
            }
        });
    }

    pub fn add_custom_review_skill(&mut self, provider: Provider) -> String {
        let skill = Skill {
            id: Skill::custom_id(),
            provider,
            name: "Custom review".into(),
            invocation: String::new(),
            source: "custom".into(),
            summary: String::new(),
            prompt_template: "Review this pull request: {url}".into(),
        };
        let id = skill.id.clone();
        self.update_review_settings(|s| s.skills.push(skill));
        id
    }

    // MARK: Before a review starts

    /// A review pod's name unless the user gives it another.
    pub fn review_pod_name(entry: &Entry) -> String {
        format!("Review #{} · {}", entry.pr.number, entry.pr.title)
    }

    /// Where a review of `entry` happens, for the Review sheet to say before it starts: the
    /// worktree its branch is already checked out in, this pull request's review pod, or a new
    /// pod's folder.
    pub fn review_place(&self, entry: &Entry) -> Option<(String, PlaceKind)> {
        let project = entry.project.as_ref()?;
        let repo = project.repo(&entry.repo_name)?;
        if let Some(worktree) = &entry.worktree {
            return Some((worktree.path.clone(), if entry.is_review_pod() { PlaceKind::ReviewPod } else { PlaceKind::OwnWorktree }));
        }
        Some((project.worktree_path(&repo.name, &pod_slug(&repo.name, entry.pr.number)), PlaceKind::NewPod))
    }

    /// Whether `entry` can be reviewed here, and if not, why — for a disabled menu item.
    pub fn review_unavailable_reason(&self, entry: &Entry) -> Option<String> {
        if entry.project.is_none() {
            return Some(format!("{} is not cloned in any project", entry.slug.as_deref().unwrap_or(&entry.repo_name)));
        }
        match entry.pr.state {
            PullRequestState::Merged => return Some("The pull request is merged".into()),
            PullRequestState::Closed => return Some("The pull request is closed".into()),
            PullRequestState::Open => {}
        }
        self.reviews.starting.contains(&entry.id()).then(|| "Setting up…".to_string())
    }

    /// The prompt `skill` starts with on `entry`, the placeholders filled.
    pub fn review_prompt(skill: &Skill, entry: &Entry, path: &str) -> String {
        let subject = settings::Subject {
            url: entry.pr.url.clone(),
            number: entry.pr.number,
            slug: entry.slug.clone().unwrap_or_else(|| entry.repo_name.clone()),
            branch: entry.branch(),
            base: entry.pr.base_ref_name.clone(),
            title: entry.pr.title.clone(),
            path: path.to_string(),
        };
        settings::render(&skill.prompt_template, &skill.invocation, &subject)
    }

    /// What starting a review does to the reviewers, or `None` when the user is to be asked
    /// first: the setting says to ask and there is something to do (the user is not the author,
    /// and is not already the only one asked).
    pub fn reviewer_action_for(&self, entry: &Entry) -> Option<ReviewerAction> {
        let action = self.review_settings().reviewer_action;
        if action != ReviewerAction::Ask {
            return Some(action);
        }
        let something_to_do = self.review_unavailable_reason(entry).is_none()
            && entry.people.as_ref().is_some_and(|people| ReviewerAction::Replace.plan(people, self.viewer()).is_some());
        (!something_to_do).then_some(ReviewerAction::Leave)
    }

    // MARK: The board

    /// Every pull request in scope, mapped to the pod, worktree and tickets it belongs to, in
    /// the order the page reads: open first, then drafts, then merged, then closed; inside
    /// each, the most recently touched first.
    pub fn pull_request_board(&self, scope: Scope) -> Vec<Entry> {
        let mut out: Vec<Entry> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        // Where each GitHub repository is, by lower-cased "owner/name".
        let mut places: HashMap<String, (&Project, String, String, &ScanResult)> = HashMap::new();
        for project in self.projects_in(scope) {
            let Some(scan) = self.scans.get(&project.id) else { continue };
            let slugs = github_repos(scan);
            for (repo_name, slug) in &slugs {
                places.entry(slug.to_lowercase()).or_insert((project, repo_name.clone(), slug.clone(), scan));
            }
            // Which pod a worktree belongs to, by path — a pod is a set of worktrees.
            let pod_by_path: HashMap<&str, &Pod> =
                scan.pods.iter().flat_map(|pod| pod.members.iter().map(move |m| (m.worktree.path.as_str(), pod))).collect();
            for (repo_name, worktrees) in &scan.worktrees {
                for worktree in worktrees {
                    for pr in self.reviews.pull_request_lists.get(&worktree.path).into_iter().flatten() {
                        let pod = pod_by_path.get(worktree.path.as_str()).copied();
                        let entry = Entry {
                            pr: pr.clone(),
                            project: Some(project.clone()),
                            repo_name: repo_name.clone(),
                            slug: slugs.get(repo_name).cloned(),
                            worktree: Some(worktree.clone()),
                            pod: pod.cloned(),
                            issues: pod.map(|p| p.issues().to_vec()).unwrap_or_default(),
                            people: None,
                        };
                        // Two worktrees can hold the same branch; the pull request is still one.
                        // The one with a pod wins, since that is the mapping worth showing.
                        match index.get(&entry.id()) {
                            Some(at) if pod.is_some() && out[*at].pod.is_none() => out[*at] = entry,
                            Some(_) => {}
                            None => {
                                index.insert(entry.id(), out.len());
                                out.push(entry);
                            }
                        }
                    }
                }
            }
        }
        let viewer = self.viewer();
        for item in self.reviews.queue.iter().flat_map(|q| &q.pull_requests) {
            let id = item.id().to_lowercase();
            if let Some(at) = index.get(&id) {
                out[*at].people = Some(item.people.clone());
                continue;
            }
            let entry = if let Some((project, repo_name, slug, scan)) = places.get(&item.repo.to_lowercase()) {
                // A review pod made for it, if there is one.
                let pod = scan
                    .pods
                    .iter()
                    .find(|pod| review_target(pod).is_some_and(|(repo, number)| same(&repo, &item.repo) && number == item.pr.number));
                Entry {
                    pr: item.pr.clone(),
                    project: Some((*project).clone()),
                    repo_name: repo_name.clone(),
                    slug: Some(slug.clone()),
                    worktree: pod.and_then(|p| p.members.iter().find(|m| m.repo_name == *repo_name)).map(|m| m.worktree.clone()),
                    pod: pod.cloned(),
                    issues: pod.map(|p| p.issues().to_vec()).unwrap_or_default(),
                    people: Some(item.people.clone()),
                }
            } else if scope == Scope::All
                && (item.people.requested_of_viewer
                    || item.people.viewer_reviewed_at.is_some()
                    || (!viewer.is_empty() && same(&item.people.author, viewer))
                    || !self.watch_matches(&item.pr, &item.people).is_empty())
            {
                // Asked of the user — or of someone watched — reviewed by them, or opened by
                // them, in a repository no project has: listed, so none of it is missed, though
                // there is nowhere on this Mac to check it out.
                Entry {
                    pr: item.pr.clone(),
                    project: None,
                    repo_name: item.repo.split('/').rfind(|part| !part.is_empty()).unwrap_or(&item.repo).to_string(),
                    slug: Some(item.repo.clone()),
                    worktree: None,
                    pod: None,
                    issues: Vec::new(),
                    people: Some(item.people.clone()),
                }
            } else {
                continue;
            };
            index.insert(id, out.len());
            out.push(entry);
        }
        out.sort_by(|a, b| a.group().order().cmp(&b.group().order()).then(updated(&b.pr).total_cmp(&updated(&a.pr))));
        out
    }

    /// The board as a mode shows it: yours (what your pods and worktrees hold, and what you
    /// opened), what asks for your review, or everything.
    pub fn pull_request_board_in(&self, scope: Scope, mode: Mode) -> Vec<Entry> {
        let board = self.pull_request_board(scope);
        let viewer = self.viewer();
        match mode {
            Mode::Everyone => board,
            // Everything the signed-in account is in on as a reviewer: GitHub takes a reviewer
            // off the request list the moment a review is submitted, and that work must not
            // vanish with it.
            Mode::Review => board.into_iter().filter(|entry| self.review_band(entry).is_some()).collect(),
            Mode::Mine => board
                .into_iter()
                .filter(|entry| {
                    entry.people.as_ref().is_some_and(|p| !viewer.is_empty() && same(&p.author, viewer))
                        || (entry.worktree.is_some() && !entry.is_review_pod())
                })
                .collect(),
        }
    }

    /// What the page lists: the chosen mode, then the author and reviewer filters.
    pub fn visible_pull_requests(&self, scope: Scope, author: Option<&str>, reviewer: Option<&str>) -> Vec<Entry> {
        let mut list = self.pull_request_board_in(scope, self.review_settings().mode);
        if let Some(author) = author {
            list.retain(|entry| entry.people.as_ref().is_some_and(|p| same(&p.author, author)));
        }
        if let Some(reviewer) = reviewer {
            list.retain(|entry| entry.people.as_ref().is_some_and(|p| p.reviewer_names().iter().any(|name| same(name, reviewer))));
        }
        list
    }

    /// Whether each filter still has someone on the board: a filter on somebody who is no
    /// longer on any pull request would hide everything, and is to be dropped.
    pub fn filters_still_match(&self, author: Option<&str>, reviewer: Option<&str>) -> (bool, bool) {
        let board = self.pull_request_board(Scope::All);
        let people = || board.iter().filter_map(|entry| entry.people.as_ref());
        (
            author.is_none_or(|a| people().any(|p| same(&p.author, a))),
            reviewer.is_none_or(|r| people().any(|p| p.reviewer_names().iter().any(|name| same(name, r)))),
        )
    }

    /// The board in its bands, empty bands left out.
    pub fn pull_request_bands(&self, scope: Scope, author: Option<&str>, reviewer: Option<&str>) -> Vec<(Group, Vec<Entry>)> {
        let board = self.visible_pull_requests(scope, author, reviewer);
        let review = self.review_settings().mode == Mode::Review;
        // In the Reviews list, cut by where each stands with you; within a band the board's
        // order — open before draft, then the most recently updated first — holds.
        let band = |entry: &Entry| if review { self.review_band(entry) } else { Some(entry.group()) };
        let banded: Vec<(Option<Group>, Entry)> = board.into_iter().map(|entry| (band(&entry), entry)).collect();
        let groups = if review { Group::REVIEW_BANDS } else { Group::STATES };
        groups
            .into_iter()
            .filter_map(|group| {
                let entries: Vec<Entry> = banded.iter().filter(|(g, _)| *g == Some(group)).map(|(_, e)| e.clone()).collect();
                (!entries.is_empty()).then_some((group, entries))
            })
            .collect()
    }

    /// What the sidebar's badge says: how many are open (drafts apart).
    pub fn open_pull_request_count(&self, scope: Scope) -> usize {
        self.pull_request_board_in(scope, Mode::Mine).iter().filter(|entry| entry.group() == Group::Open).count()
    }
}

fn updated(pr: &PullRequest) -> f64 {
    pr.updated_at.as_deref().and_then(parse_iso).unwrap_or(f64::NEG_INFINITY)
}

fn unique_names(names: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    names
        .iter()
        .map(|name| name.trim_matches(|c| c == ' ' || c == '\t').replace('@', ""))
        .filter(|name| !name.is_empty() && seen.insert(name.to_lowercase()))
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::models::{PodMember, PodRecord};
    use crate::reviews::Review;
    use serde_json::json;

    pub(crate) const DEMO: &str = "11111111-1111-1111-1111-111111111111";
    pub(crate) const OTHER: &str = "22222222-2222-2222-2222-222222222222";

    pub(crate) struct Home(pub std::path::PathBuf);

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub(crate) fn pr(number: u64, state: PullRequestState, branch: &str, updated: &str) -> PullRequest {
        PullRequest {
            number,
            title: format!("PR {number}"),
            url: format!("https://github.com/acme/api/pull/{number}"),
            state,
            is_draft: false,
            review_decision: None,
            mergeable: None,
            comments: 0,
            checks: None,
            base_ref_name: "main".into(),
            updated_at: Some(updated.into()),
            head_ref_name: branch.into(),
            additions: None,
            deletions: None,
            changed_files: None,
        }
    }

    pub(crate) fn item(repo: &str, number: u64, author: &str, requested: &[&str]) -> RepoPullRequest {
        RepoPullRequest {
            repo: repo.into(),
            pr: pr(number, PullRequestState::Open, &format!("feat-{number}"), "2026-09-01T00:00:00Z"),
            people: People {
                author: author.into(),
                requested: requested.iter().map(|r| r.to_string()).collect(),
                head_sha: "h1".into(),
                ..People::default()
            },
        }
    }

    fn worktree(repo: &str, path: &str, branch: &str, main: bool) -> Worktree {
        Worktree {
            repo_name: repo.into(),
            path: path.into(),
            head: "abc".into(),
            branch: Some(branch.into()),
            is_main: main,
            is_locked: false,
            is_prunable: false,
            is_repository: true,
        }
    }

    /// Two projects: Demo with `api` (acme/api on GitHub) and `notes` (no origin), and a pod
    /// "work" on `feat-1`; Other with `web` (Acme/Web), not yet scanned unless asked.
    pub(crate) fn engine(label: &str, scan_other: bool) -> (Engine, Home) {
        let home = std::env::temp_dir().join(format!("baboon-board-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let project = |id: &str, name: &str, root: &str, repos: &[&str]| {
            json!({
                "id": id, "name": name, "rootPath": root, "createdAt": "2026-12-18T00:00:00Z", "worktreesSuffix": ".worktrees",
                "repos": repos.iter().map(|name| json!({ "name": name })).collect::<Vec<_>>()
            })
        };
        let state = json!({
            "settings": { "themeID": "ember", "headroom": { "minimumFreeDiskGB": 0 } },
            "selectedProjectID": DEMO,
            "projects": [project(DEMO, "Demo", "/p", &["api", "notes"]), project(OTHER, "Other", "/o", &["web"])],
            "pods": []
        });
        std::fs::write(home.join("state.json"), serde_json::to_vec(&state).unwrap()).unwrap();
        let mut engine = Engine::open(&home).unwrap();
        let demo = Uuid::parse_str(DEMO).unwrap();
        let record = PodRecord::new(demo, "work", "Work", "feat-1", vec![]);
        let member = worktree("api", "/p/api.worktrees/api.work", "feat-1", false);
        let pod = Pod {
            slug: "work".into(),
            project_id: demo,
            record: Some(record),
            members: vec![PodMember { repo_name: "api".into(), worktree: member.clone() }],
        };
        let mut scan = ScanResult { project_id: demo, ..ScanResult::default() };
        scan.worktrees.insert("api".into(), vec![worktree("api", "/p/api", "main", true), member]);
        scan.worktrees.insert("notes".into(), vec![worktree("notes", "/p/notes", "main", true)]);
        scan.remotes.insert("api".into(), "git@github.com:acme/api.git".into());
        scan.pods.push(pod);
        engine.scans.insert(demo, scan);
        if scan_other {
            let other = Uuid::parse_str(OTHER).unwrap();
            let mut scan = ScanResult { project_id: other, ..ScanResult::default() };
            scan.worktrees.insert(
                "web".into(),
                vec![worktree("web", "/o/web", "main", true), worktree("web", "/o/web.worktrees/web.x", "feat-1", false)],
            );
            scan.remotes.insert("web".into(), "https://github.com/Acme/Web.git".into());
            engine.scans.insert(other, scan);
        }
        (engine, Home(home))
    }

    fn numbers(entries: &[Entry]) -> Vec<u64> {
        entries.iter().map(|e| e.pr.number).collect()
    }

    #[test]
    fn branches_are_asked_about_once_and_only_the_worktrees_asked_are_rewritten() {
        let (mut engine, _home) = engine("targets", true);
        assert_eq!(engine.tracked_github_repos(), ["acme/api", "Acme/Web"]);
        let demo = [Uuid::parse_str(DEMO).unwrap()];
        let (targets, by_target, asked) = engine.pull_request_targets(Some(&demo));
        let branch = |b: &str| RepoBranch { repo: "acme/api".into(), branch: b.into() };
        assert_eq!(targets, [branch("main"), branch("feat-1")], "a repository with no origin on GitHub is not asked about");
        assert_eq!(asked.len(), 2);

        engine
            .reviews
            .pull_request_lists
            .insert("/o/web.worktrees/web.x".into(), vec![pr(9, PullRequestState::Open, "feat-1", "2026-09-01T00:00:00Z")]);
        engine.reviews.pull_request_lists.insert("/p/api".into(), vec![pr(8, PullRequestState::Open, "main", "2026-09-01T00:00:00Z")]);
        let found = HashMap::from([(
            branch("feat-1"),
            vec![
                pr(1, PullRequestState::Merged, "feat-1", "2026-09-09T00:00:00Z"),
                pr(2, PullRequestState::Open, "feat-1", "2026-09-02T00:00:00Z"),
                pr(3, PullRequestState::Closed, "feat-1", "2026-09-05T00:00:00Z"),
                pr(4, PullRequestState::Open, "feat-1", "2026-09-03T00:00:00Z"),
            ],
        )]);
        engine.take_pull_requests(found, &by_target, &asked);
        let lists = &engine.reviews.pull_request_lists;
        let now = engine.reviews.pull_requests_checked_at.unwrap();
        assert_eq!(engine.pull_requests_line(now + 30.0), format!("{} worktrees with a pull request, checked just now", lists.len()));
        assert_eq!(engine.pull_requests_line(now + 7200.0).rsplit(", ").next(), Some("checked 2h ago"));
        assert_eq!(numbers_of(&lists["/p/api.worktrees/api.work"]), [4, 2, 1], "open first, then the latest, three at most");
        assert!(!lists.contains_key("/p/api"), "asked about and nothing found: its old answer goes");
        assert!(lists.contains_key("/o/web.worktrees/web.x"), "another project's answers are left alone");
        assert_eq!(engine.pull_request_targets(None).0.len(), 4);
    }

    fn numbers_of(list: &[PullRequest]) -> Vec<u64> {
        list.iter().map(|p| p.number).collect()
    }

    #[test]
    fn the_board_joins_both_sources_and_the_modes_narrow_it() {
        let (mut engine, _home) = engine("board", true);
        engine.reviews.pull_request_lists.insert(
            "/p/api.worktrees/api.work".into(),
            vec![
                pr(1, PullRequestState::Open, "feat-1", "2026-09-02T00:00:00Z"),
                pr(5, PullRequestState::Merged, "feat-1", "2026-09-08T00:00:00Z"),
            ],
        );
        let mut asked = item("acme/api", 2, "sam", &["me"]);
        asked.people.requested_of_viewer = true;
        asked.pr.updated_at = Some("2026-09-04T00:00:00Z".into());
        let mut reviewed = item("ACME/web", 3, "kim", &[]);
        reviewed.people.viewer_reviewed_at = Some(10.0);
        reviewed.people.viewer_reviewed_sha = Some("h1".into());
        reviewed.people.viewer_review_state = Some("CHANGES_REQUESTED".into());
        let mut elsewhere = item("far/away", 4, "zed", &["me"]);
        elsewhere.people.requested_of_viewer = true;
        elsewhere.pr.is_draft = true;
        let mine = item("acme/api", 1, "me", &["kim"]);
        let nobody = item("far/away", 6, "zed", &[]);
        engine.reviews.queue =
            Some(ReviewQueue { viewer: "me".into(), pull_requests: vec![asked, reviewed, elsewhere, mine, nobody], unread_repos: vec![] });

        let board = engine.pull_request_board(Scope::All);
        assert_eq!(numbers(&board), [2, 1, 3, 4, 5], "open by latest, drafts, then merged; a stranger's in no project is left out");
        let one = board.iter().find(|e| e.pr.number == 1).unwrap();
        assert_eq!(
            one.people.as_ref().map(|p| p.author.as_str()),
            Some("me"),
            "a pull request in both sources is one row with both halves"
        );
        assert_eq!((one.pod.as_ref().map(|p| p.slug.as_str()), one.id().as_str()), (Some("work"), "acme/api#1"));
        let three = board.iter().find(|e| e.pr.number == 3).unwrap();
        assert_eq!((three.project.as_ref().map(|p| p.name.as_str()), three.slug.as_deref()), (Some("Other"), Some("Acme/Web")));
        let four = board.iter().find(|e| e.pr.number == 4).unwrap();
        assert_eq!((four.project.is_none(), four.repo_name.as_str(), four.group()), (true, "away", Group::Draft));
        assert_eq!(engine.review_unavailable_reason(four).as_deref(), Some("far/away is not cloned in any project"));

        assert_eq!(numbers(&engine.pull_request_board(Scope::Project(Uuid::parse_str(DEMO).unwrap()))), [2, 1, 5]);
        assert_eq!(numbers(&engine.pull_request_board_in(Scope::All, Mode::Mine)), [1, 5], "what your worktrees hold and what you opened");
        assert_eq!(numbers(&engine.pull_request_board_in(Scope::All, Mode::Review)), [2, 3, 4]);
        assert_eq!(engine.open_pull_request_count(Scope::All), 1);

        let bands = engine.pull_request_bands(Scope::All, None, None);
        assert_eq!(bands.iter().map(|(g, e)| (*g, numbers(e))).collect::<Vec<_>>(), [(Group::Open, vec![1]), (Group::Merged, vec![5])]);
        engine.update_review_settings(|s| s.mode = Mode::Review);
        let bands = engine.pull_request_bands(Scope::All, None, None);
        assert_eq!(
            bands.iter().map(|(g, e)| (g.title(), numbers(e))).collect::<Vec<_>>(),
            [("Asked of you", vec![2, 4]), ("Reviewed by you · waiting on the author", vec![3])]
        );
        assert_eq!(numbers(&engine.visible_pull_requests(Scope::All, Some("SAM"), None)), [2]);
        assert_eq!(numbers(&engine.visible_pull_requests(Scope::All, None, Some("me"))), [2, 4]);
        assert_eq!(engine.filters_still_match(Some("sam"), Some("nobody")), (true, false));
        assert_eq!(engine.review_tag(three).as_deref(), Some("You asked for changes"));
        assert_eq!(engine.review_tag(&board[0]).as_deref(), Some("Your review"));
        assert_eq!(engine.review_request_counts().0, 2);
    }

    /// The same pull request reachable through two worktrees is one row, and the row is the one
    /// that knows the pod, whichever worktree is met first.
    #[test]
    fn the_same_pull_request_through_two_worktrees_is_one_row() {
        let (mut engine, _home) = engine("twins", true);
        let demo = Uuid::parse_str(DEMO).unwrap();
        let twin = worktree("api", "/p/api.worktrees/api.twin", "feat-1", false);
        engine.scans.get_mut(&demo).unwrap().worktrees.get_mut("api").unwrap().insert(0, twin);
        for path in ["/p/api.worktrees/api.twin", "/p/api.worktrees/api.work"] {
            engine.reviews.pull_request_lists.insert(path.into(), vec![pr(1, PullRequestState::Open, "feat-1", "2026-09-02T00:00:00Z")]);
        }
        let board = engine.pull_request_board(Scope::All);
        let ones: Vec<&Entry> = board.iter().filter(|entry| entry.pr.number == 1).collect();
        assert_eq!(ones.len(), 1, "one pull request, one row");
        assert_eq!(ones[0].pod.as_ref().map(|pod| pod.slug.as_str()), Some("work"), "and the row that knows the pod wins");
        assert_eq!(ones[0].worktree.as_ref().map(|w| w.path.as_str()), Some("/p/api.worktrees/api.work"));
    }

    #[test]
    fn a_review_pod_is_found_for_its_pull_request_and_a_row_knows_where_its_review_happens() {
        let (mut engine, _home) = engine("place", false);
        let demo = Uuid::parse_str(DEMO).unwrap();
        let mut record = PodRecord::new(demo, "review-api-7", "Review #7", "feat-7", vec![]);
        record.extra.insert("review".into(), json!({ "repo": "Acme/API", "number": 7 }));
        let member = worktree("api", "/p/api.worktrees/api.review-api-7", "feat-7", false);
        let pod = Pod {
            slug: "review-api-7".into(),
            project_id: demo,
            record: Some(record),
            members: vec![PodMember { repo_name: "api".into(), worktree: member }],
        };
        engine.scans.get_mut(&demo).unwrap().pods.push(pod);
        engine
            .reviews
            .pull_request_lists
            .insert("/p/api.worktrees/api.work".into(), vec![pr(1, PullRequestState::Open, "feat-1", "2026-09-02T00:00:00Z")]);
        engine.reviews.queue = Some(ReviewQueue {
            viewer: "me".into(),
            pull_requests: vec![item("acme/api", 7, "sam", &[]), item("acme/api", 8, "sam", &[]), item("acme/api", 1, "me", &[])],
            unread_repos: vec![],
        });
        let board = engine.pull_request_board(Scope::All);
        let by = |n: u64| board.iter().find(|e| e.pr.number == n).unwrap();
        assert!(by(7).is_review_pod());
        assert_eq!(engine.review_place(by(7)), Some(("/p/api.worktrees/api.review-api-7".into(), PlaceKind::ReviewPod)));
        assert_eq!(engine.review_place(by(1)), Some(("/p/api.worktrees/api.work".into(), PlaceKind::OwnWorktree)));
        assert_eq!(engine.review_place(by(8)), Some(("/p/api.worktrees/api.review-api-8".into(), PlaceKind::NewPod)));
        assert_eq!(numbers(&engine.pull_request_board_in(Scope::All, Mode::Mine)), [1], "a review pod's is not your own work");
        assert_eq!(Engine::review_pod_name(by(8)), "Review #8 · PR 8");

        let skill = Skill {
            id: "claudeCode:/r".into(),
            provider: Provider::ClaudeCode,
            name: "r".into(),
            invocation: "/r".into(),
            source: "user skill".into(),
            summary: String::new(),
            prompt_template: "{invocation} {slug}#{number} {branch}→{base} at {path}".into(),
        };
        assert_eq!(Engine::review_prompt(&skill, by(8), "/w"), "/r acme/api#8 feat-8→main at /w");
        engine.reviews.starting.insert("acme/api#8".into());
        assert_eq!(engine.review_unavailable_reason(by(8)).as_deref(), Some("Setting up…"));

        // Skills chosen for the menu.
        engine.set_review_skill(&skill, true);
        engine.update_review_settings(|s| s.last_skill_id = Some(skill.id.clone()));
        engine.update_review_skill(&Skill { prompt_template: "{invocation} {url}".into(), ..skill.clone() });
        assert_eq!(engine.review_settings().skills[0].prompt_template, "{invocation} {url}");
        let custom = engine.add_custom_review_skill(Provider::Codex);
        assert!(engine.is_review_skill_chosen(&custom) && custom.starts_with("custom:"));
        engine.set_review_skill(&skill, false);
        assert_eq!((engine.review_settings().skills.len(), engine.review_settings().last_skill_id), (1, None));
    }

    #[test]
    fn the_title_loses_a_ticket_it_already_carries() {
        let (engine, _home) = engine("title", false);
        let issue: IssueRef = serde_json::from_value(json!({
            "id": "1", "identifier": "DEMO-31", "title": "t", "url": "u", "branchName": "b", "stateName": "s", "stateType": "started"
        }))
        .unwrap();
        let mut entry = Entry {
            pr: pr(1, PullRequestState::Open, "b", "2026-09-01T00:00:00Z"),
            project: None,
            repo_name: "api".into(),
            slug: None,
            worktree: None,
            pod: None,
            issues: vec![issue],
            people: None,
        };
        entry.pr.title = "fix: demo-31 — resolve every flaky test".into();
        assert_eq!(entry.display_title(), "fix: resolve every flaky test");
        entry.pr.title = "DEMO-31: Tidy".into();
        assert_eq!(entry.display_title(), "Tidy");
        entry.pr.title = "DEMO-31 ".into();
        assert_eq!(entry.display_title(), "DEMO-31 ", "never an empty title");
        assert_eq!(entry.id(), "api#1");
        assert_eq!(engine.review_tag(&entry), None);
    }

    #[test]
    fn a_request_is_announced_once_and_a_re_request_is_news_again() {
        let (mut engine, _home) = engine("announce", false);
        let mut asked = item("acme/api", 2, "sam", &["me"]);
        asked.people.requested_of_viewer = true;
        asked.people.requested_at = Some(100.0);
        let queue = |items: Vec<RepoPullRequest>| ReviewQueue { viewer: "me".into(), pull_requests: items, unread_repos: vec![] };

        // The first read ever only remembers what is already there.
        let first = engine.take_review_queue(queue(vec![asked.clone()]), 1000.0, |_| true);
        assert_eq!(first, Announcement::default());
        let review = engine.review_settings();
        assert_eq!((review.seeded, review.announced.as_slice()), (true, ["acme/api#2@100".to_string()].as_slice()));
        assert_eq!(engine.reviews.watch_unseen, 1);

        // A new request is news, once.
        let mut another = item("acme/api", 3, "", &["me"]);
        another.people.requested_of_viewer = true;
        another.people.requested_at = Some(200.0);
        let second = engine.take_review_queue(queue(vec![asked.clone(), another.clone()]), 1100.0, |_| true);
        assert_eq!(second.notices, [Notice { title: "Review requested".into(), body: "acme/api#3: PR 3".into(), id: "acme/api#3".into() }]);
        assert!(second.play_sound);
        assert_eq!(engine.take_review_queue(queue(vec![asked.clone(), another.clone()]), 1200.0, |_| true), Announcement::default());

        // Asked again after a review: a new key, so news again; the answered one is withdrawn.
        asked.people.viewer_reviewed_at = Some(300.0);
        asked.people.requested_at = Some(400.0);
        let third = engine.take_review_queue(queue(vec![asked.clone()]), 1300.0, |_| true);
        assert_eq!(
            third.notices.iter().map(|n| (n.title.as_str(), n.body.as_str())).collect::<Vec<_>>(),
            [("Review requested again", "acme/api#2 from sam: PR 2")]
        );
        assert_eq!(third.withdrawn, ["acme/api#3"]);

        // Looked at: the count goes, the request stays.
        assert_eq!(engine.reviews.watch_unseen, 1);
        assert_eq!(engine.mark_review_requests_seen(), ["acme/api#2"]);
        assert_eq!(engine.reviews.watch_unseen, 0);

        // Notifications off: remembered, never put up.
        engine.update_review_settings(|s| s.notify = false);
        asked.people.requested_at = Some(500.0);
        assert_eq!(engine.take_review_queue(queue(vec![asked]), 1400.0, |_| true).notices, []);
        assert!(engine.review_settings().announced.contains(&"acme/api#2@500".to_string()));
    }

    #[test]
    fn watched_people_teams_and_unassigned_pull_requests_are_matched_and_forgotten_when_they_lapse() {
        let (mut engine, _home) = engine("watch", false);
        assert!(engine.update_review_watch(|w| {
            w.people = vec![" @Kim ".into(), "kim".into(), "me".into(), "bot[bot]".into()];
            w.teams = vec!["acme/eng".into(), "lonely".into()];
            w.unassigned = true;
        }));
        assert!(!engine.update_review_watch(|w| w.people.push("KIM".into())), "the same people again changes nothing");
        assert_eq!(engine.review_settings().watch.people, ["Kim", "me", "bot[bot]"]);
        assert_eq!(engine.review_watch_searches(), ["review-requested:Kim", "review-requested:me", "team-review-requested:acme/eng"]);
        assert!(!engine.update_review_watch(|w| w.me = false), "the searches did not change");

        let kims = item("acme/api", 2, "sam", &["kim", "Acme/Eng"]);
        let mut loose = item("acme/api", 3, "sam", &[]);
        loose.people.reviews = vec![Review { author: "Sam".into(), state: "COMMENTED".into(), submitted_at: None }];
        let mut draft = item("acme/api", 4, "sam", &[]);
        draft.pr.is_draft = true;
        let mut answered = item("acme/api", 5, "sam", &[]);
        answered.people.reviews = vec![Review { author: "zed".into(), state: "APPROVED".into(), submitted_at: None }];
        let mut merged = item("acme/api", 6, "sam", &["kim"]);
        merged.pr.state = PullRequestState::Merged;
        let queue = ReviewQueue {
            viewer: "me".into(),
            pull_requests: vec![kims.clone(), loose.clone(), draft, answered, merged],
            unread_repos: vec![],
        };

        let targets =
            |item: &RepoPullRequest| engine.watch_matches(&item.pr, &item.people).into_iter().map(|m| m.target).collect::<Vec<_>>();
        assert_eq!(targets(&kims), ["u:kim", "t:acme/eng"]);
        assert_eq!(targets(&loose), ["none"], "the author's own comments are not a review");
        assert!(queue.pull_requests[2..].iter().all(|item| targets(item).is_empty()), "a draft, one already reviewed, one merged");

        engine.take_review_queue(queue.clone(), 1000.0, |_| true);
        assert_eq!(engine.review_settings().announced, ["acme/api#2|t:acme/eng", "acme/api#2|u:kim", "acme/api#3|none"]);
        assert_eq!(engine.review_watch_candidates(), (vec!["kim".to_string(), "sam".into(), "zed".into()], vec!["Acme/Eng".to_string()]));
        let board = engine.pull_request_board(Scope::All);
        let by = |n: u64| board.iter().find(|e| e.pr.number == n).unwrap();
        assert_eq!(engine.watch_tag(by(2)).as_deref(), Some("For Kim +1"));
        assert_eq!(engine.watch_tag(by(3)).as_deref(), Some("No reviewer"));
        assert_eq!((engine.review_band(by(2)), engine.review_band(by(5))), (Some(Group::Watched), None));
        assert!(engine.is_unseen_review_request(by(2)));

        // Kim answers: her request lapses and is forgotten, so the same request again is news.
        let later = ReviewQueue { pull_requests: vec![item("acme/api", 2, "sam", &["acme/eng"]), loose], ..queue.clone() };
        let gone = engine.take_review_queue(later, 1100.0, |_| true);
        assert_eq!(gone.withdrawn, Vec::<String>::new(), "the team's request on it still stands");
        assert!(!engine.review_settings().announced.contains(&"acme/api#2|u:kim".to_string()));
        let again = engine.take_review_queue(queue, 1200.0, |_| true);
        assert_eq!(again.notices.iter().map(|n| n.title.as_str()).collect::<Vec<_>>(), ["Review requested of Kim, acme/eng"]);
    }

    #[test]
    fn a_request_made_here_is_answered_at_once_and_starting_a_review_answers_one() {
        let (mut engine, _home) = engine("own", false);
        let queue = |items: Vec<RepoPullRequest>| ReviewQueue { viewer: "me".into(), pull_requests: items, unread_repos: vec![] };
        engine.take_review_queue(queue(vec![]), 900.0, |_| true);
        let mut asked = item("acme/api", 2, "sam", &["me"]);
        asked.people.requested_of_viewer = true;
        asked.people.requested_at = Some(1000.0);
        engine.reviews.self_requested.insert("acme/api#2".into(), 1005.0);
        let told = engine.take_review_queue(queue(vec![asked.clone()]), 1100.0, |_| true);
        assert_eq!(told.notices, [], "asking yourself is not news");
        assert_eq!(engine.review_settings().acknowledged, ["acme/api#2@1000"]);
        assert_eq!(engine.reviews.watch_unseen, 0);

        let mut other = item("acme/api", 3, "sam", &["me", "kim"]);
        other.people.requested_of_viewer = true;
        other.people.requested_at = Some(1200.0);
        engine.take_review_queue(queue(vec![asked, other]), 5000.0, |_| true);
        assert!(engine.reviews.self_requested.is_empty(), "forgotten after an hour");
        let board = engine.pull_request_board(Scope::All);
        let three = board.iter().find(|e| e.pr.number == 3).unwrap();
        assert_eq!(engine.reviewer_action_for(three), None, "asked first: there is somebody else's request to decide about");
        assert!(engine.acknowledge_review_request(three) && !engine.acknowledge_review_request(three));
        assert_eq!(engine.reviews.watch_unseen, 0);
        engine.update_review_settings(|s| s.reviewer_action = ReviewerAction::Add);
        assert_eq!(engine.reviewer_action_for(three), Some(ReviewerAction::Add));
        let two = board.iter().find(|e| e.pr.number == 2).unwrap();
        engine.update_review_settings(|s| s.reviewer_action = ReviewerAction::Ask);
        assert_eq!(engine.reviewer_action_for(two), Some(ReviewerAction::Leave), "already the only one asked: nothing to ask about");
    }

    #[test]
    fn reviews_under_way_end_with_the_read_that_shows_them_done() {
        let (mut engine, _home) = engine("flight", false);
        for (id, terminal) in [("acme/api#2", "T2"), ("acme/api#3", "T3"), ("acme/api#4", "T4")] {
            engine.reviews.in_flight.insert(id.into(), InFlight { started_at: 1000.0, terminal: terminal.into() });
        }
        let mut posted = item("acme/api", 2, "sam", &[]);
        posted.people.viewer_reviewed_at = Some(1500.0);
        let queue = ReviewQueue { viewer: "me".into(), pull_requests: vec![posted, item("acme/api", 3, "sam", &[])], unread_repos: vec![] };
        engine.take_review_queue(queue, 2000.0, |terminal| terminal != "T4");
        assert_eq!(engine.reviews.in_flight.keys().collect::<Vec<_>>(), ["acme/api#3"]);
        assert_eq!(engine.reviews_at_work(), 1);
    }
}

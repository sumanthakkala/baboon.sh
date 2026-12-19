//! The review queue: the pull requests asked of the signed-in account, the ones it is
//! reviewing or opened, the watched people's and teams', and each watched repository's own —
//! with who was asked, who answered, and where each stands with the viewer.
//!
//! One GraphQL call for the searches and one per repository, four at a time, each tried twice:
//! a repository that still cannot be read is named rather than silently missing, and its rows
//! from the last read are kept.

use crate::github::{graphql_problem, parse_pull_request, CheckSummary, GitHub, GitHubError, PullRequest};
use crate::http::{self, Request};
use crate::time::parse_iso;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct Review {
    pub author: String,
    /// APPROVED, CHANGES_REQUESTED, COMMENTED, DISMISSED or PENDING.
    pub state: String,
    pub submitted_at: Option<f64>,
}

/// Who is on a pull request, and where it stands with the viewer.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct People {
    pub author: String,
    /// Those still asked: logins, and teams as "org/slug".
    pub requested: Vec<String>,
    pub reviews: Vec<Review>,
    pub head_sha: String,
    pub is_cross_repository: bool,
    pub requested_of_viewer: bool,
    pub requested_at: Option<f64>,
    pub viewer_reviewed_at: Option<f64>,
    pub viewer_review_state: Option<String>,
    pub viewer_reviewed_sha: Option<String>,
}

/// Where a pull request stands with the signed-in user, in the order a review queue cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReviewStatus {
    /// Asked for a first review.
    Requested,
    /// Asked again after reviewing: the author has answered the last one.
    ReRequested,
    /// Not asked again, but the branch has moved since the viewer's review.
    NewCommits,
    /// Reviewed, nothing new.
    Reviewed,
    None,
}

impl ReviewStatus {
    pub fn label(self) -> Option<&'static str> {
        match self {
            ReviewStatus::Requested => Some("Review requested"),
            ReviewStatus::ReRequested => Some("Re-review requested"),
            ReviewStatus::NewCommits => Some("New commits since your review"),
            ReviewStatus::Reviewed => Some("You reviewed"),
            ReviewStatus::None => None,
        }
    }

    /// Short, for a narrow cell.
    pub fn tag(self) -> Option<&'static str> {
        match self {
            ReviewStatus::Requested => Some("Your review"),
            ReviewStatus::ReRequested => Some("Re-review"),
            ReviewStatus::NewCommits => Some("New commits"),
            ReviewStatus::Reviewed => Some("Reviewed"),
            ReviewStatus::None => None,
        }
    }

    pub fn is_ask(self) -> bool {
        matches!(self, ReviewStatus::Requested | ReviewStatus::ReRequested)
    }
}

impl People {
    pub fn review_status(&self) -> ReviewStatus {
        if self.requested_of_viewer {
            return if self.viewer_reviewed_at.is_none() { ReviewStatus::Requested } else { ReviewStatus::ReRequested };
        }
        if self.viewer_reviewed_at.is_none() {
            return ReviewStatus::None;
        }
        match &self.viewer_reviewed_sha {
            Some(seen) if !self.head_sha.is_empty() && *seen != self.head_sha => ReviewStatus::NewCommits,
            _ => ReviewStatus::Reviewed,
        }
    }

    /// One request, identified by when it was made: a re-request is a new key, so it is news
    /// again even though the pull request is not.
    pub fn request_key(&self, id: &str) -> String {
        match self.requested_at {
            Some(at) => format!("{id}@{}", at as i64),
            None => id.to_string(),
        }
    }

    /// Everyone a reviewer filter can pick: those asked, then those who answered.
    pub fn reviewer_names(&self) -> Vec<String> {
        let mut out = self.requested.clone();
        for review in &self.reviews {
            if !out.contains(&review.author) {
                out.push(review.author.clone());
            }
        }
        out
    }
}

/// What starting a review does to the reviewers on GitHub.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReviewerAction {
    /// Ask, each time, which of the others.
    #[default]
    Ask,
    /// Put the user on the reviewers, leaving everyone else asked.
    Add,
    /// Put the user on, and take the request back from everyone else (people and teams).
    Replace,
    /// Change nothing on GitHub.
    Leave,
}

/// Whom to ask, and whose request to take back.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReviewerPlan {
    pub add: Vec<String>,
    pub remove_users: Vec<String>,
    pub remove_teams: Vec<String>,
}

impl ReviewerAction {
    pub fn parse(raw: &str) -> Option<ReviewerAction> {
        match raw {
            "ask" => Some(ReviewerAction::Ask),
            "add" => Some(ReviewerAction::Add),
            "replace" => Some(ReviewerAction::Replace),
            "leave" => Some(ReviewerAction::Leave),
            _ => None,
        }
    }

    /// The name the settings keep.
    pub fn raw(self) -> &'static str {
        match self {
            ReviewerAction::Ask => "ask",
            ReviewerAction::Add => "add",
            ReviewerAction::Replace => "replace",
            ReviewerAction::Leave => "leave",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            ReviewerAction::Ask => "Ask each time",
            ReviewerAction::Add => "Add me as a reviewer",
            ReviewerAction::Replace => "Replace the reviewers with me",
            ReviewerAction::Leave => "Leave the reviewers as they are",
        }
    }

    /// What `people` would change to, for `viewer`. Nothing when the user opened the pull
    /// request (GitHub refuses an author as reviewer), or when the list already says what was
    /// asked for.
    pub fn plan(self, people: &People, viewer: &str) -> Option<ReviewerPlan> {
        if !matches!(self, ReviewerAction::Add | ReviewerAction::Replace) || viewer.is_empty() || same(&people.author, viewer) {
            return None;
        }
        let mut plan = ReviewerPlan::default();
        if !people.requested.iter().any(|name| same(name, viewer)) {
            plan.add.push(viewer.to_string());
        }
        if self == ReviewerAction::Replace {
            for name in people.requested.iter().filter(|name| !same(name, viewer)) {
                // Teams are kept as "org/slug"; GitHub wants the slug.
                match name.rsplit_once('/') {
                    Some((_, slug)) => plan.remove_teams.push(slug.to_string()),
                    None => plan.remove_users.push(name.clone()),
                }
            }
        }
        (plan != ReviewerPlan::default()).then_some(plan)
    }
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

#[derive(Debug, Clone, PartialEq)]
pub struct RepoPullRequest {
    /// "owner/name".
    pub repo: String,
    pub pr: PullRequest,
    pub people: People,
}

impl RepoPullRequest {
    pub fn id(&self) -> String {
        format!("{}#{}", self.repo, self.pr.number)
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ReviewQueue {
    /// The signed-in login.
    pub viewer: String,
    pub pull_requests: Vec<RepoPullRequest>,
    /// Repositories that could not be read this time, in name order.
    pub unread_repos: Vec<String>,
}

impl ReviewQueue {
    /// This read, with the last read's rows for the repositories this one could not reach: a
    /// repository that failed once does not empty its part of the page.
    pub fn keeping_rows(mut self, previous: Option<&ReviewQueue>) -> ReviewQueue {
        let Some(previous) = previous.filter(|_| !self.unread_repos.is_empty()) else { return self };
        let failed: HashSet<String> = self.unread_repos.iter().map(|r| r.to_lowercase()).collect();
        let have: HashSet<String> = self.pull_requests.iter().map(|p| p.id().to_lowercase()).collect();
        let kept: Vec<RepoPullRequest> = previous
            .pull_requests
            .iter()
            .filter(|p| failed.contains(&p.repo.to_lowercase()) && !have.contains(&p.id().to_lowercase()))
            .cloned()
            .collect();
        self.pull_requests.extend(kept);
        self
    }
}

pub const OPEN_LIMIT: usize = 60;
pub const DONE_LIMIT: usize = 10;
/// Repositories read at once.
pub const CONCURRENCY: usize = 4;

pub const FRAGMENT: &str = "fragment RPR on PullRequest {
  number title url state isDraft mergedAt updatedAt reviewDecision totalCommentsCount baseRefName headRefName mergeable additions deletions changedFiles
  headRefOid isCrossRepository
  repository { nameWithOwner }
  author { login }
  commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }
  reviewRequests(first: 15) { nodes { requestedReviewer { __typename ... on User { login } ... on Team { slug organization { login } } ... on Bot { login } ... on Mannequin { login } } } }
  latestReviews(first: 15) { nodes { author { login } state submittedAt } }
  viewerLatestReview { state submittedAt commit { oid } }
  timelineItems(last: 8, itemTypes: [REVIEW_REQUESTED_EVENT]) { nodes { ... on ReviewRequestedEvent { createdAt requestedReviewer { __typename ... on User { login } ... on Team { slug organization { login } } } } } }
}";

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The query: the viewer's searches when `include_asked`, a search per watched qualifier, and
/// each repository's open and recently finished pull requests under `r<first_alias + n>`.
pub fn query(repos: &[String], include_asked: bool, watching: &[String], first_alias: usize) -> String {
    let mut body = String::new();
    if include_asked {
        body += "  viewer { login }\n";
        body +=
            "  asked: search(query: \"is:pr is:open archived:false review-requested:@me\", type: ISSUE, first: 50) { nodes { ...RPR } }\n";
        // What the viewer is already reviewing, and what they opened, wherever it is: a
        // repository's own page holds only its most recently updated pull requests, and a
        // review taken up (GitHub takes the reviewer off the request list the moment it is
        // submitted) must not depend on being among them.
        body +=
            "  reviewed: search(query: \"is:pr is:open archived:false reviewed-by:@me\", type: ISSUE, first: 50) { nodes { ...RPR } }\n";
        body += "  authored: search(query: \"is:pr is:open archived:false author:@me\", type: ISSUE, first: 50) { nodes { ...RPR } }\n";
    }
    for (index, qualifier) in watching.iter().enumerate() {
        body += &format!(
            "  w{index}: search(query: {}, type: ISSUE, first: 30) {{ nodes {{ ...RPR }} }}\n",
            quoted(&format!("is:pr is:open archived:false {qualifier}"))
        );
    }
    for (offset, repo) in repos.iter().enumerate() {
        let parts: Vec<&str> = repo.split('/').filter(|p| !p.is_empty()).collect();
        if parts.len() != 2 {
            continue;
        }
        body += &format!("  r{}: repository(owner: {}, name: {}) {{\n", first_alias + offset, quoted(parts[0]), quoted(parts[1]));
        body += &format!("    open: pullRequests(states: OPEN, first: {OPEN_LIMIT}, orderBy: {{field: UPDATED_AT, direction: DESC}}) {{ nodes {{ ...RPR }} }}\n");
        body += &format!("    done: pullRequests(states: [MERGED, CLOSED], first: {DONE_LIMIT}, orderBy: {{field: UPDATED_AT, direction: DESC}}) {{ nodes {{ ...RPR }} }}\n");
        body += "  }\n";
    }
    format!("query {{\n{body}}}\n{FRAGMENT}")
}

/// The `data` of one GraphQL answer.
type Data = Map<String, Value>;

impl GitHub {
    fn review_data(&self, query: &str) -> Result<Data, GitHubError> {
        let request = self
            .request(
                Request::post(format!("{}/graphql", self.api_base), json!({ "query": query }).to_string().into_bytes()),
                "application/json",
            )
            .header("Content-Type", "application/json");
        let response = http::send(&request).map_err(GitHubError::plain)?;
        if response.status != 200 {
            let message = if response.status == 401 {
                "GitHub rejected the token.".to_string()
            } else {
                format!("GitHub answered HTTP {} while reading the review queue.", response.status)
            };
            return Err(GitHubError { status: response.status, message, unauthorized: response.status == 401 });
        }
        let json =
            response.json().filter(Value::is_object).ok_or_else(|| GitHubError::plain("Could not read GitHub's review queue answer."))?;
        let problem = graphql_problem(&json);
        let Some(body) = json["data"].as_object() else {
            return Err(GitHubError::plain(problem.unwrap_or_else(|| "GitHub: no data in the answer".into())));
        };
        // Single sign-on refuses an organization's repositories one by one, each a null beside
        // the data: the queue would come back quietly short. Better said than silently missing.
        if let Some(problem) = problem.filter(|p| p.starts_with("GitHub's single sign-on")) {
            return Err(GitHubError::plain(problem));
        }
        Ok(body.clone())
    }

    /// The whole queue. `retry_after` is the pause before a repository's second try.
    pub fn review_queue(&self, repos: &[String], watching: &[String], retry_after: Duration) -> Result<ReviewQueue, GitHubError> {
        let mut merged = self.review_data(&query(&[], true, watching, 0))?;
        let next = Mutex::new(0usize);
        let results: Mutex<Vec<(usize, Option<Data>)>> = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for _ in 0..CONCURRENCY.min(repos.len()) {
                scope.spawn(|| loop {
                    let index = {
                        let mut next = next.lock().unwrap_or_else(|e| e.into_inner());
                        if *next >= repos.len() {
                            break;
                        }
                        *next += 1;
                        *next - 1
                    };
                    let text = query(std::slice::from_ref(&repos[index]), false, &[], index);
                    let mut data = self.review_data(&text).ok();
                    if data.is_none() {
                        std::thread::sleep(retry_after);
                        data = self.review_data(&text).ok();
                    }
                    results.lock().unwrap_or_else(|e| e.into_inner()).push((index, data));
                });
            }
        });
        let mut failures = Vec::new();
        for (index, data) in results.into_inner().unwrap_or_else(|e| e.into_inner()) {
            match data {
                Some(data) => {
                    for (key, value) in data {
                        merged.entry(key).or_insert(value);
                    }
                }
                None => failures.push(repos[index].clone()),
            }
        }
        failures.sort();
        let mut queue = parse_queue(&json!({ "data": merged }));
        queue.unread_repos = failures;
        Ok(queue)
    }

    /// Asks `add` for a review and takes the request back from the others.
    pub fn set_reviewers(&self, repo: &str, number: u64, plan: &ReviewerPlan) -> Result<(), GitHubError> {
        let path = format!("/repos/{repo}/pulls/{number}/requested_reviewers");
        if !plan.add.is_empty() {
            self.write("POST", &path, json!({ "reviewers": plan.add }), &[200, 201], "changing the reviewers")?;
        }
        if !plan.remove_users.is_empty() || !plan.remove_teams.is_empty() {
            self.write(
                "DELETE",
                &path,
                json!({ "reviewers": plan.remove_users, "team_reviewers": plan.remove_teams }),
                &[200],
                "changing the reviewers",
            )?;
        }
        Ok(())
    }

    /// A comment on the pull request's conversation.
    pub fn comment(&self, repo: &str, number: u64, body: &str) -> Result<(), GitHubError> {
        self.write(
            "POST",
            &format!("/repos/{repo}/issues/{number}/comments"),
            json!({ "body": body }),
            &[201],
            "commenting on the pull request",
        )
    }

    fn write(&self, method: &'static str, path: &str, body: Value, ok: &[u16], doing: &str) -> Result<(), GitHubError> {
        let mut request = Request::post(format!("{}{path}", self.api_base), body.to_string().into_bytes());
        request.method = method;
        let request = self.request(request, "application/vnd.github+json").header("Content-Type", "application/json");
        let response = http::send(&request).map_err(GitHubError::plain)?;
        if ok.contains(&response.status) {
            return Ok(());
        }
        let json = response.json();
        let said = [
            json.as_ref().and_then(|j| j["message"].as_str()),
            json.as_ref().and_then(|j| j["errors"].as_array()).and_then(|e| e.first()).and_then(|e| e["message"].as_str()),
        ];
        let message = said.into_iter().flatten().collect::<Vec<_>>().join(" — ");
        let status = response.status;
        let text = match status {
            401 => "GitHub rejected the token.".to_string(),
            403 | 404 => format!(
                "GitHub refused {doing} (HTTP {status}{}). The token needs write access to the repository.",
                if message.is_empty() { String::new() } else { format!(": {message}") }
            ),
            _ => format!(
                "GitHub answered HTTP {status} {doing}{}",
                if message.is_empty() { ".".to_string() } else { format!(": {message}") }
            ),
        };
        Err(GitHubError { status, message: text, unauthorized: status == 401 })
    }
}

/// Keys like `r12` or `w3`, in the order of their numbers (r2 before r10), so the rows come
/// out the same each read.
fn numbered(data: &Map<String, Value>, prefix: char) -> Vec<&String> {
    let mut keys: Vec<(u64, &String)> = data.keys().filter_map(|key| Some((key.strip_prefix(prefix)?.parse().ok()?, key))).collect();
    keys.sort();
    keys.into_iter().map(|(_, key)| key).collect()
}

pub fn parse_queue(response: &Value) -> ReviewQueue {
    let Some(data) = response["data"].as_object() else { return ReviewQueue::default() };
    let viewer = data.get("viewer").and_then(|v| v["login"].as_str()).unwrap_or("").to_string();
    let mut by_id: HashMap<String, RepoPullRequest> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut take = |node: &Value, asked: bool| {
        // A search answers with issues too, as empty objects under this fragment.
        let Some(mut entry) = node.as_object().and_then(|node| parse_node(node, &viewer)) else { return };
        if asked {
            entry.people.requested_of_viewer = true;
        }
        let id = entry.id();
        match by_id.get(&id) {
            Some(existing) if existing.people.requested_of_viewer => entry.people.requested_of_viewer = true,
            Some(_) => {}
            None => order.push(id.clone()),
        }
        by_id.insert(id, entry);
    };
    let nodes = |value: Option<&Value>| value.and_then(|v| v["nodes"].as_array()).cloned().unwrap_or_default();
    for key in numbered(data, 'r') {
        for list in ["open", "done"] {
            for node in nodes(data[key].get(list)) {
                take(&node, false);
            }
        }
    }
    for node in nodes(data.get("asked")) {
        take(&node, true);
    }
    for list in ["reviewed", "authored"] {
        for node in nodes(data.get(list)) {
            take(&node, false);
        }
    }
    // The watched people's and teams' searches: the same pull requests, not asked of the viewer.
    for key in numbered(data, 'w') {
        for node in nodes(data.get(key)) {
            take(&node, false);
        }
    }
    let pull_requests = order.iter().filter_map(|id| by_id.remove(id)).collect();
    ReviewQueue { viewer, pull_requests, unread_repos: Vec::new() }
}

fn reviewer_name(node: &Value) -> Option<String> {
    if let Some(login) = node["login"].as_str() {
        return Some(login.to_string());
    }
    let slug = node["slug"].as_str()?;
    Some(match node["organization"]["login"].as_str() {
        Some(org) => format!("{org}/{slug}"),
        None => slug.to_string(),
    })
}

pub fn parse_node(node: &Map<String, Value>, viewer: &str) -> Option<RepoPullRequest> {
    let mut pr = parse_pull_request(node)?;
    let repo = node.get("repository")?["nameWithOwner"].as_str()?.to_string();
    let field = |key: &str| node.get(key).unwrap_or(&Value::Null);
    let list = |key: &str| field(key)["nodes"].as_array().cloned().unwrap_or_default();
    // This fragment asks for the verdict alone, not every check.
    if pr.checks.as_ref().is_none_or(|c| c.total == 0 && c.rollup.is_none()) {
        pr.checks = list("commits")
            .first()
            .and_then(|c| c["commit"]["statusCheckRollup"]["state"].as_str())
            .map(|state| CheckSummary { rollup: Some(state.to_string()), ..Default::default() });
    }
    let date = |value: &Value| value.as_str().and_then(parse_iso);
    let mut people = People {
        author: field("author")["login"].as_str().unwrap_or("").to_string(),
        head_sha: field("headRefOid").as_str().unwrap_or("").to_string(),
        is_cross_repository: field("isCrossRepository").as_bool().unwrap_or(false),
        requested: list("reviewRequests").iter().filter_map(|r| reviewer_name(&r["requestedReviewer"])).collect(),
        ..Default::default()
    };
    for review in list("latestReviews") {
        let Some(author) = review["author"]["login"].as_str() else { continue };
        people.reviews.push(Review {
            author: author.to_string(),
            state: review["state"].as_str().unwrap_or("").to_string(),
            submitted_at: date(&review["submittedAt"]),
        });
    }
    let mine = field("viewerLatestReview");
    if mine.is_object() {
        people.viewer_review_state = mine["state"].as_str().map(str::to_string);
        people.viewer_reviewed_at = date(&mine["submittedAt"]);
        people.viewer_reviewed_sha = mine["commit"]["oid"].as_str().map(str::to_string);
    }
    people.requested_of_viewer = !viewer.is_empty() && people.requested.iter().any(|name| same(name, viewer));
    // When the request was made: the latest event naming the viewer, else (a team's request,
    // whose membership this query cannot see) the latest event naming any team still asked.
    let (mut for_viewer, mut for_team): (Option<f64>, Option<f64>) = (None, None);
    for event in list("timelineItems") {
        let Some(at) = date(&event["createdAt"]) else { continue };
        let reviewer = &event["requestedReviewer"];
        let Some(name) = reviewer_name(reviewer) else { continue };
        if same(&name, viewer) {
            for_viewer = Some(for_viewer.map_or(at, |seen| seen.max(at)));
        } else if reviewer["__typename"] == "Team" && people.requested.contains(&name) {
            for_team = Some(for_team.map_or(at, |seen| seen.max(at)));
        }
    }
    people.requested_at = for_viewer.or(for_team);
    Some(RepoPullRequest { repo, pr, people })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::standin::StandIn;

    fn node(repo: &str, number: u64, extra: &str) -> String {
        format!(
            r#"{{"number":{number},"title":"PR {number}","url":"https://github.com/{repo}/pull/{number}","state":"OPEN","isDraft":false,"baseRefName":"main","headRefName":"b{number}","headRefOid":"head{number}","repository":{{"nameWithOwner":"{repo}"}},"author":{{"login":"author"}}{extra}}}"#
        )
    }

    #[test]
    fn the_query_asks_the_searches_once_and_each_repository_under_its_own_alias() {
        let all = query(&[], true, &["review-requested:pat".into(), "team-review-requested:acme/\"core\"".into()], 0);
        assert!(all.starts_with("query {\n  viewer { login }\n  asked: search(query: \"is:pr is:open archived:false review-requested:@me\", type: ISSUE, first: 50) { nodes { ...RPR } }\n  reviewed: search("));
        assert!(all.contains(
            "  w0: search(query: \"is:pr is:open archived:false review-requested:pat\", type: ISSUE, first: 30) { nodes { ...RPR } }\n"
        ));
        assert!(all.contains(
            "  w1: search(query: \"is:pr is:open archived:false team-review-requested:acme/\\\"core\\\"\", type: ISSUE, first: 30)"
        ));
        assert!(all.ends_with(FRAGMENT));

        let one = query(&["acme/web".into(), "odd".into(), "acme/api".into()], false, &[], 7);
        assert!(one.starts_with("query {\n  r7: repository(owner: \"acme\", name: \"web\") {\n    open: pullRequests(states: OPEN, first: 60, orderBy: {field: UPDATED_AT, direction: DESC}) { nodes { ...RPR } }\n    done: pullRequests(states: [MERGED, CLOSED], first: 10,"));
        assert!(
            one.contains("  r9: repository(owner: \"acme\", name: \"api\")") && !one.contains("r8:") && !one.contains("viewer { login }")
        );
    }

    #[test]
    fn a_node_says_who_was_asked_who_answered_and_when() {
        let text = node(
            "acme/web",
            9,
            r#","commits":{"nodes":[{"commit":{"statusCheckRollup":{"state":"SUCCESS"}}}]},
            "isCrossRepository":true,
            "reviewRequests":{"nodes":[{"requestedReviewer":{"__typename":"User","login":"Me"}},{"requestedReviewer":{"__typename":"Team","slug":"core","organization":{"login":"acme"}}},{"requestedReviewer":null}]},
            "latestReviews":{"nodes":[{"author":{"login":"pat"},"state":"APPROVED","submittedAt":"2026-09-28T02:00:00Z"},{"author":null,"state":"COMMENTED"}]},
            "viewerLatestReview":{"state":"CHANGES_REQUESTED","submittedAt":"2026-09-27T00:00:00Z","commit":{"oid":"older"}},
            "timelineItems":{"nodes":[
              {"createdAt":"2026-09-26T00:00:00Z","requestedReviewer":{"__typename":"User","login":"me"}},
              {"createdAt":"2026-09-28T00:00:00Z","requestedReviewer":{"__typename":"User","login":"me"}},
              {"createdAt":"2026-09-29T00:00:00Z","requestedReviewer":{"__typename":"Team","slug":"core","organization":{"login":"acme"}}},
              {}
            ]}"#,
        );
        let value: Value = serde_json::from_str(&text).unwrap();
        let found = parse_node(value.as_object().unwrap(), "me").unwrap();
        assert_eq!((found.id().as_str(), found.repo.as_str()), ("acme/web#9", "acme/web"));
        let people = &found.people;
        assert_eq!(people.requested, ["Me", "acme/core"]);
        assert_eq!(people.reviewer_names(), ["Me", "acme/core", "pat"]);
        assert_eq!((people.reviews.len(), people.reviews[0].state.as_str()), (1, "APPROVED"));
        assert!(people.requested_of_viewer && people.is_cross_repository);
        assert_eq!(people.review_status(), ReviewStatus::ReRequested, "asked again after a review");
        assert_eq!(
            people.requested_at,
            parse_iso("2026-09-28T00:00:00Z"),
            "the latest request that names the viewer, not the team's later one"
        );
        assert_eq!(people.request_key("acme/web#9"), format!("acme/web#9@{}", parse_iso("2026-09-28T00:00:00Z").unwrap() as i64));
        assert_eq!(found.pr.checks.as_ref().unwrap().rollup.as_deref(), Some("SUCCESS"));

        // Asked through a team only: the team's event dates the request.
        let through_team = parse_node(value.as_object().unwrap(), "someone-else").unwrap().people;
        assert!(!through_team.requested_of_viewer);
        assert_eq!(through_team.requested_at, parse_iso("2026-09-29T00:00:00Z"));
        assert!(parse_node(serde_json::from_str::<Value>("{}").unwrap().as_object().unwrap(), "me").is_none());
    }

    #[test]
    fn where_a_pull_request_stands_with_the_viewer() {
        let mut people = People::default();
        assert_eq!((people.review_status(), people.review_status().label()), (ReviewStatus::None, None));
        people.requested_of_viewer = true;
        assert_eq!(people.review_status(), ReviewStatus::Requested);
        assert!(people.review_status().is_ask());
        people.requested_of_viewer = false;
        people.viewer_reviewed_at = Some(1.0);
        people.viewer_reviewed_sha = Some("a".into());
        people.head_sha = "a".into();
        assert_eq!((people.review_status(), people.review_status().tag()), (ReviewStatus::Reviewed, Some("Reviewed")));
        people.head_sha = "b".into();
        assert_eq!(people.review_status().label(), Some("New commits since your review"));
        assert_eq!(people.request_key("x#1"), "x#1", "no request, no date in the key");
    }

    #[test]
    fn a_reviewer_plan_adds_the_viewer_and_takes_back_only_what_replace_asks() {
        let people = People { author: "author".into(), requested: vec!["pat".into(), "acme/core".into()], ..Default::default() };
        assert_eq!(ReviewerAction::Add.plan(&people, "me"), Some(ReviewerPlan { add: vec!["me".into()], ..Default::default() }));
        assert_eq!(
            ReviewerAction::Replace.plan(&people, "me"),
            Some(ReviewerPlan { add: vec!["me".into()], remove_users: vec!["pat".into()], remove_teams: vec!["core".into()] })
        );
        assert_eq!(ReviewerAction::Leave.plan(&people, "me"), None);
        assert_eq!(ReviewerAction::Ask.plan(&people, "me"), None);
        assert_eq!(ReviewerAction::Replace.plan(&people, "AUTHOR"), None, "GitHub refuses an author as reviewer");
        assert_eq!(ReviewerAction::Add.plan(&people, ""), None);
        let already = People { author: "author".into(), requested: vec!["ME".into()], ..Default::default() };
        assert_eq!(ReviewerAction::Add.plan(&already, "me"), None, "the list already says so");
        assert_eq!(ReviewerAction::Replace.plan(&already, "me"), None);
        assert_eq!((ReviewerAction::parse("replace"), ReviewerAction::parse("x")), (Some(ReviewerAction::Replace), None));
        assert_eq!(ReviewerAction::Replace.title(), "Replace the reviewers with me");
    }

    #[test]
    fn the_queue_is_read_in_alias_order_and_an_ask_survives_a_second_sighting() {
        let response = format!(
            r#"{{"data":{{"viewer":{{"login":"me"}},
            "r10":{{"open":{{"nodes":[{}]}},"done":{{"nodes":[]}}}},
            "r2":{{"open":{{"nodes":[{}]}},"done":{{"nodes":[{}]}}}},
            "r3":null,
            "asked":{{"nodes":[{},{{}},{}]}},
            "reviewed":{{"nodes":[{}]}},
            "authored":{{"nodes":[]}},
            "w0":{{"nodes":[{},{}]}}
            }}}}"#,
            node("acme/ten", 1, ""),
            node("acme/two", 5, ""),
            node("acme/two", 4, ""),
            node("acme/two", 5, ""),
            node("other/far", 8, ""),
            node("acme/two", 5, ""),
            node("acme/two", 5, ""),
            node("else/where", 2, ""),
        );
        let queue = parse_queue(&serde_json::from_str(&response).unwrap());
        assert_eq!(queue.viewer, "me");
        let ids: Vec<String> = queue.pull_requests.iter().map(RepoPullRequest::id).collect();
        assert_eq!(ids, ["acme/two#5", "acme/two#4", "acme/ten#1", "other/far#8", "else/where#2"], "r2 before r10, then the searches' own");
        let asked: Vec<bool> = queue.pull_requests.iter().map(|p| p.people.requested_of_viewer).collect();
        assert_eq!(
            asked,
            [true, false, false, true, false],
            "found by the asked search, and still asked after the later searches saw it too"
        );
        assert_eq!(parse_queue(&json!({})), ReviewQueue::default());
    }

    #[test]
    fn a_repository_that_cannot_be_read_is_named_and_keeps_its_old_rows() {
        let server = StandIn::serve(|asked| {
            let body: Value = serde_json::from_str(&asked.body).unwrap_or(Value::Null);
            let text = body["query"].as_str().unwrap_or("");
            if text.contains("viewer { login }") {
                (
                    200,
                    "application/json",
                    format!(r#"{{"data":{{"viewer":{{"login":"me"}},"asked":{{"nodes":[{}]}}}}}}"#, node("acme/web", 3, "")),
                )
            } else if text.contains("name: \"web\"") {
                (
                    200,
                    "application/json",
                    format!(r#"{{"data":{{"r0":{{"open":{{"nodes":[{}]}},"done":{{"nodes":[]}}}}}}}}"#, node("acme/web", 3, "")),
                )
            } else if text.contains("name: \"api\"") {
                (502, "text/plain", "bad gateway".into())
            } else {
                (
                    200,
                    "application/json",
                    format!(r#"{{"data":{{"r2":{{"open":{{"nodes":[{}]}},"done":{{"nodes":[]}}}}}}}}"#, node("acme/lib", 6, "")),
                )
            }
        });
        let github = GitHub::new(&server.url, "tok");
        let repos = ["acme/web".to_string(), "acme/api".to_string(), "acme/lib".to_string()];
        let queue = github.review_queue(&repos, &[], Duration::from_millis(1)).unwrap();
        assert_eq!(queue.unread_repos, ["acme/api"]);
        let ids: Vec<String> = queue.pull_requests.iter().map(RepoPullRequest::id).collect();
        assert_eq!(ids, ["acme/web#3", "acme/lib#6"]);
        assert!(queue.pull_requests[0].people.requested_of_viewer);
        let tries = server.asked().iter().filter(|a| a.body.contains("name: \\\"api\\\"")).count();
        assert_eq!(tries, 2, "tried twice before it is given up on");

        let before = ReviewQueue {
            viewer: "me".into(),
            pull_requests: vec![
                parse_node(serde_json::from_str::<Value>(&node("acme/API", 1, "")).unwrap().as_object().unwrap(), "me").unwrap(),
                parse_node(serde_json::from_str::<Value>(&node("acme/gone", 2, "")).unwrap().as_object().unwrap(), "me").unwrap(),
            ],
            unread_repos: vec![],
        };
        let kept = queue.clone().keeping_rows(Some(&before));
        let ids: Vec<String> = kept.pull_requests.iter().map(RepoPullRequest::id).collect();
        assert_eq!(ids, ["acme/web#3", "acme/lib#6", "acme/API#1"], "only the unread repository's rows are carried over");
        assert_eq!(queue.clone().keeping_rows(None), queue);
    }

    #[test]
    fn single_sign_on_and_a_refused_token_stop_the_read_with_the_reason() {
        let server = StandIn::serve(|asked| {
            if asked.header("authorization") == Some("Bearer old") {
                return (401, "application/json", "{}".into());
            }
            (
                200,
                "application/json",
                r#"{"data":{"viewer":{"login":"me"}},"errors":[{"message":"Resource protected by organization SAML enforcement."}]}"#
                    .into(),
            )
        });
        let refused = GitHub::new(&server.url, "old").review_queue(&[], &[], Duration::ZERO).unwrap_err();
        assert!(refused.unauthorized);
        let blocked = GitHub::new(&server.url, "tok").review_queue(&[], &[], Duration::ZERO).unwrap_err();
        assert!(blocked.message.starts_with("GitHub's single sign-on is blocking the token"));
    }

    #[test]
    fn reviewers_are_changed_and_a_comment_is_left_with_the_right_calls() {
        let server = StandIn::serve(|asked| match (asked.method.as_str(), asked.path()) {
            ("POST", "/repos/acme/web/pulls/9/requested_reviewers") => (201, "application/json", "{}".into()),
            ("DELETE", "/repos/acme/web/pulls/9/requested_reviewers") => (200, "application/json", "{}".into()),
            ("POST", "/repos/acme/web/issues/9/comments") => (201, "application/json", "{}".into()),
            ("POST", "/repos/acme/locked/issues/1/comments") => {
                (403, "application/json", r#"{"message":"Resource not accessible"}"#.into())
            }
            _ => (
                422,
                "application/json",
                r#"{"message":"Validation Failed","errors":[{"message":"Review cannot be requested from pull request author."}]}"#.into(),
            ),
        });
        let github = GitHub::new(&server.url, "tok");
        let plan = ReviewerPlan { add: vec!["me".into()], remove_users: vec!["pat".into()], remove_teams: vec!["core".into()] };
        github.set_reviewers("acme/web", 9, &plan).unwrap();
        github.comment("acme/web", 9, "On it.").unwrap();
        let asked = server.asked();
        let sent: Vec<(String, Value)> = asked.iter().map(|a| (a.method.clone(), serde_json::from_str(&a.body).unwrap())).collect();
        assert_eq!(
            sent,
            [
                ("POST".to_string(), json!({ "reviewers": ["me"] })),
                ("DELETE".to_string(), json!({ "reviewers": ["pat"], "team_reviewers": ["core"] })),
                ("POST".to_string(), json!({ "body": "On it." }))
            ]
        );
        github.set_reviewers("acme/web", 9, &ReviewerPlan::default()).unwrap();
        assert_eq!(server.asked().len(), 3, "nothing to change is nothing sent");

        assert_eq!(
            github.comment("acme/locked", 1, "x").unwrap_err().message,
            "GitHub refused commenting on the pull request (HTTP 403: Resource not accessible). The token needs write access to the repository."
        );
        assert_eq!(
            github.set_reviewers("acme/other", 2, &ReviewerPlan { add: vec!["author".into()], ..Default::default() }).unwrap_err().message,
            "GitHub answered HTTP 422 changing the reviewers: Validation Failed — Review cannot be requested from pull request author."
        );
    }
}

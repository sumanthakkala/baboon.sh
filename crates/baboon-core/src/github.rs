//! GitHub: who is signed in, the repositories that sign-in can see, making one, and the pull
//! requests of a branch. One REST client and one GraphQL query, both over `http`.
//!
//! A token comes from the keychain when one was pasted in Settings, else from the `gh` CLI's
//! own sign-in. Nothing here is asked of GitHub by a test: `api_base` points at a stand-in on
//! this machine, and the CLI is only asked when `Access::use_cli` says so.

use crate::http::{self, Request};
use crate::shell;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

pub const API_BASE: &str = "https://api.github.com";

// MARK: Sign-in

/// Why there is no token, for the hint that says what to do about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    CliNotFound,
    CliNotLoggedIn(String),
}

impl Problem {
    pub fn explanation(&self) -> String {
        match self {
            Problem::CliNotFound if !cfg!(target_os = "macos") => {
                "The gh CLI wasn’t found on your PATH. Install it (on Ubuntu: `sudo apt install gh`).".into()
            }
            Problem::CliNotFound => "The gh CLI wasn't found — not on the PATH a login shell sets up (it reads ~/.zprofile, not ~/.zshrc), nor in /opt/homebrew/bin or /usr/local/bin.".into(),
            Problem::CliNotLoggedIn(path) => format!("The gh CLI ({path}) isn't signed in to github.com."),
        }
    }
}

/// Where a token is found. Owned by the server; the CLI's answer is kept until a 401 or a
/// Refresh forgets it, and a failed look is not repeated for a minute.
#[derive(Debug, Default)]
pub struct Access {
    /// Ask the `gh` CLI when no token is stored. Off in tests: the CLI's sign-in is the user's.
    pub use_cli: bool,
    cli_token: Option<String>,
    cli_path: Option<String>,
    last_problem: Option<(Problem, Instant)>,
}

impl Access {
    pub fn cli_locations() -> Vec<String> {
        let home = std::env::var("HOME").unwrap_or_default();
        vec![
            "/opt/homebrew/bin/gh".into(),
            "/usr/local/bin/gh".into(),
            format!("{home}/.local/bin/gh"),
            "/run/current-system/sw/bin/gh".into(),
            format!("{home}/.nix-profile/bin/gh"),
        ]
    }

    /// The stored token, else the CLI's.
    pub fn token(&mut self, stored: Option<&str>) -> Option<String> {
        if let Some(stored) = stored.map(str::trim).filter(|t| !t.is_empty()) {
            return Some(stored.to_string());
        }
        if let Some(cached) = &self.cli_token {
            return Some(cached.clone());
        }
        if !self.use_cli {
            return None;
        }
        if matches!(&self.last_problem, Some((_, at)) if at.elapsed() < Duration::from_secs(60)) {
            return None;
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
        if let Some(token) = shell::login("gh auth token 2>/dev/null", &home, 20).ok().filter(|r| r.ok()).and_then(|r| usable(&r.stdout)) {
            return Some(self.remember(token, None));
        }
        // Not found by the login shell, or not signed in there: the usual places, run directly.
        let mut installed: Option<String> = None;
        for path in Self::cli_locations() {
            if !is_executable(&path) {
                continue;
            }
            installed.get_or_insert_with(|| path.clone());
            let found = shell::run(&path, &["auth", "token"], Some(&home), Duration::from_secs(20));
            if let Some(token) = found.ok().filter(|r| r.ok()).and_then(|r| usable(&r.stdout)) {
                return Some(self.remember(token, Some(path)));
            }
        }
        if installed.is_none() {
            installed = shell::login("command -v gh", &home, 20)
                .ok()
                .filter(|r| r.ok())
                .map(|r| r.stdout.trim().to_string())
                .filter(|p| !p.is_empty());
        }
        self.last_problem = Some((installed.map(Problem::CliNotLoggedIn).unwrap_or(Problem::CliNotFound), Instant::now()));
        None
    }

    fn remember(&mut self, token: String, path: Option<String>) -> String {
        self.cli_token = Some(token.clone());
        self.cli_path = path;
        self.last_problem = None;
        token
    }

    /// Forgets the CLI's token and the last failure: after a 401, and on Refresh.
    pub fn forget(&mut self) {
        self.cli_token = None;
        self.cli_path = None;
        self.last_problem = None;
    }

    pub fn problem(&self, stored: Option<&str>) -> Option<&Problem> {
        if stored.is_some_and(|t| !t.trim().is_empty()) || self.cli_token.is_some() {
            return None;
        }
        self.last_problem.as_ref().map(|(problem, _)| problem)
    }

    /// What to do when there is no token, with why when that is known.
    pub fn auth_hint(&self, stored: Option<&str>) -> String {
        let why = self.problem(stored).map(|p| p.explanation() + " ").unwrap_or_default();
        why + "Sign in to GitHub: run `gh auth login`, or paste a token with read access to the repositories in Settings → GitHub."
    }

    /// Where the token in use came from, in words.
    pub fn token_source(&mut self, stored: Option<&str>) -> String {
        if stored.is_some_and(|t| !t.trim().is_empty()) {
            return "token from Settings (keychain)".into();
        }
        if self.token(None).is_none() {
            return "none".into();
        }
        self.cli_path.as_ref().map(|path| format!("gh CLI login ({path})")).unwrap_or_else(|| "gh CLI login".into())
    }
}

fn usable(output: &str) -> Option<String> {
    let token = output.trim();
    (!token.is_empty() && !token.contains(' ') && !token.contains('\n')).then(|| token.to_string())
}

fn is_executable(path: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

/// What a GraphQL answer's `errors` say, in one sentence; single sign-on gets its own, since
/// the fix is the user's to make.
pub fn graphql_problem(json: &Value) -> Option<String> {
    let messages: Vec<&str> = json["errors"].as_array()?.iter().filter_map(|e| e["message"].as_str()).collect();
    let first = messages.first()?;
    let sso = messages.iter().find(|m| {
        let lower = m.to_lowercase();
        lower.contains("saml") || lower.contains("single sign-on")
    });
    if let Some(sso) = sso {
        return Some(format!(
            "GitHub's single sign-on is blocking the token for an organization's repositories ({sso}). Authorize it: for the gh CLI run `gh auth refresh -h github.com` and approve the organization, or for a pasted token use github.com/settings/tokens → Configure SSO."
        ));
    }
    let more = if messages.len() > 1 { format!(" (and {} more)", messages.len() - 1) } else { String::new() };
    Some(format!("GitHub: {first}{more}"))
}

// MARK: Remotes and names

/// "owner/name" from a GitHub remote URL (https or ssh), or `None` for another host.
pub fn repo_slug(remote: &str) -> Option<String> {
    let trimmed = remote.trim();
    let at = trimmed.to_lowercase().find("github.com")?;
    let rest = trimmed[at + "github.com".len()..].trim_matches(|c| c == ':' || c == '/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let mut parts = rest.split('/').filter(|p| !p.is_empty());
    let (owner, name) = (parts.next()?, parts.next()?);
    Some(format!("{owner}/{name}"))
}

/// "owner/name" from what was typed: that, or any GitHub URL of the repository.
pub fn full_name_from_input(input: &str) -> Option<String> {
    let text = input.trim();
    if let Some(slug) = repo_slug(text) {
        return Some(slug);
    }
    let mut rest = text;
    for prefix in ["https://github.com/", "http://github.com/", "github.com/"] {
        if rest.to_lowercase().starts_with(prefix) {
            rest = &rest[prefix.len()..];
        }
    }
    let parts: Vec<&str> = rest.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 {
        return None;
    }
    let (owner, name) = (parts[0], parts[1].strip_suffix(".git").unwrap_or(parts[1]));
    let allowed = |text: &str| !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !allowed(owner) || !allowed(name) {
        return None;
    }
    if parts.len() > 2 && !text.to_lowercase().contains("github.com") {
        return None;
    }
    Some(format!("{owner}/{name}"))
}

// MARK: Values

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner {
    pub login: String,
    pub is_organization: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedRepository {
    pub full_name: String,
    pub html_url: String,
    pub clone_url: String,
    pub ssh_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RemoteRepository {
    pub full_name: String,
    pub name: String,
    pub owner: String,
    pub description: String,
    pub is_private: bool,
    pub is_fork: bool,
    pub is_archived: bool,
    pub language: Option<String>,
    pub default_branch: String,
    /// As GitHub wrote it (ISO 8601, UTC).
    pub pushed_at: Option<String>,
    pub stars: u64,
    pub html_url: String,
    pub clone_url: String,
    pub ssh_url: String,
}

impl RemoteRepository {
    /// What two spellings of one repository share.
    pub fn id(&self) -> String {
        self.full_name.to_lowercase()
    }

    pub fn from_json(json: &Value) -> Option<RemoteRepository> {
        let full_name = json["full_name"].as_str()?.to_string();
        let name = json["name"].as_str()?.to_string();
        let text = |key: &str, otherwise: String| json[key].as_str().map(str::to_string).unwrap_or(otherwise);
        Some(RemoteRepository {
            owner: json["owner"]["login"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| full_name.split('/').next().unwrap_or("").to_string()),
            description: text("description", String::new()),
            is_private: json["private"].as_bool().unwrap_or(false),
            is_fork: json["fork"].as_bool().unwrap_or(false),
            is_archived: json["archived"].as_bool().unwrap_or(false),
            language: json["language"].as_str().map(str::to_string),
            default_branch: text("default_branch", "main".into()),
            pushed_at: json["pushed_at"].as_str().filter(|t| is_timestamp(t)).map(str::to_string),
            stars: json["stargazers_count"].as_u64().unwrap_or(0),
            html_url: text("html_url", format!("https://github.com/{full_name}")),
            clone_url: text("clone_url", format!("https://github.com/{full_name}.git")),
            ssh_url: text("ssh_url", format!("git@github.com:{full_name}.git")),
            full_name,
            name,
        })
    }
}

/// `2026-09-28T02:41:52Z`: the one shape GitHub writes and the app reads back.
fn is_timestamp(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 20
        && bytes.iter().enumerate().all(|(i, b)| match i {
            4 | 7 => *b == b'-',
            10 => *b == b'T',
            13 | 16 => *b == b':',
            19 => *b == b'Z',
            _ => b.is_ascii_digit(),
        })
}

/// A failure with GitHub's status, so a caller can tell "not there" from "not allowed".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubError {
    pub status: u16,
    pub message: String,
    /// The token was refused: the caller forgets the CLI's and says how to sign in.
    pub unauthorized: bool,
}

impl GitHubError {
    pub(crate) fn plain(message: impl Into<String>) -> GitHubError {
        GitHubError { status: 0, message: message.into(), unauthorized: false }
    }

    fn http(status: u16, path: &str) -> GitHubError {
        let message = match status {
            401 => "GitHub rejected the token.".to_string(),
            403 => "GitHub refused access (403). The token may not reach this repository.".to_string(),
            404 => format!("GitHub could not find {path} (404)."),
            429 => "GitHub is rate-limiting this token (429). Try again in a few minutes.".to_string(),
            _ => format!("GitHub answered HTTP {status} for {path}."),
        };
        GitHubError { status, message, unauthorized: status == 401 }
    }
}

impl std::fmt::Display for GitHubError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

// MARK: The client

/// GitHub's API with one token, or with none (an empty one) for what is public. Cheap to make;
/// holds nothing between calls.
#[derive(Debug, Clone)]
pub struct GitHub {
    pub api_base: String,
    pub token: String,
}

impl GitHub {
    pub fn new(api_base: &str, token: &str) -> GitHub {
        GitHub { api_base: api_base.trim_end_matches('/').to_string(), token: token.to_string() }
    }

    pub fn api_base(&self) -> &str {
        &self.api_base
    }

    /// The same API asked as nobody in particular.
    pub fn anonymous(&self) -> GitHub {
        GitHub::new(&self.api_base, "")
    }

    pub(crate) fn request(&self, request: Request, accept: &str) -> Request {
        let request = if self.token.is_empty() { request } else { request.header("Authorization", &format!("Bearer {}", self.token)) };
        let mut request = request
            .header("Accept", accept)
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("User-Agent", concat!("BaboonDesktop/", env!("CARGO_PKG_VERSION")));
        request.timeout = Duration::from_secs(60);
        request
    }

    pub(crate) fn get_json(&self, path: &str) -> Result<Value, GitHubError> {
        let request = self.request(Request::get(format!("{}{path}", self.api_base)), "application/vnd.github+json");
        let response = http::send(&request).map_err(GitHubError::plain)?;
        if response.status != 200 {
            return Err(GitHubError::http(response.status, path));
        }
        response.json().ok_or_else(|| GitHubError::plain(format!("Could not read GitHub's answer for {path}.")))
    }

    /// Who the token is, then the organizations they belong to.
    pub fn owners(&self) -> Result<Vec<Owner>, GitHubError> {
        let user = self.get_json("/user")?;
        let login = user["login"].as_str().ok_or_else(|| GitHubError::plain("GitHub did not say who the token belongs to."))?;
        let mut out = vec![Owner { login: login.to_string(), is_organization: false }];
        if let Ok(Value::Array(orgs)) = self.get_json("/user/orgs?per_page=100") {
            out.extend(
                orgs.iter().filter_map(|org| org["login"].as_str()).map(|name| Owner { login: name.to_string(), is_organization: true }),
            );
        }
        Ok(out)
    }

    /// Makes an empty repository (no README: the first push brings the history).
    pub fn create_repository(
        &self,
        name: &str,
        owner: &Owner,
        description: &str,
        is_private: bool,
    ) -> Result<CreatedRepository, GitHubError> {
        let path = if owner.is_organization { format!("/orgs/{}/repos", owner.login) } else { "/user/repos".to_string() };
        let mut body = json!({ "name": name, "private": is_private, "auto_init": false });
        if !description.is_empty() {
            body["description"] = json!(description);
        }
        let request = self
            .request(Request::post(format!("{}{path}", self.api_base), body.to_string().into_bytes()), "application/vnd.github+json")
            .header("Content-Type", "application/json");
        let response = http::send(&request).map_err(GitHubError::plain)?;
        let json = response.json();
        let made = json
            .as_ref()
            .filter(|_| response.status == 201)
            .and_then(|json| Some((json["full_name"].as_str()?, json["html_url"].as_str()?, json)));
        let Some((full_name, html_url, json)) = made else {
            return Err(GitHubError {
                status: response.status,
                message: create_error(response.status, json.as_ref(), owner, name),
                unauthorized: response.status == 401,
            });
        };
        Ok(CreatedRepository {
            full_name: full_name.to_string(),
            html_url: html_url.to_string(),
            clone_url: json["clone_url"].as_str().map(str::to_string).unwrap_or_else(|| format!("https://github.com/{full_name}.git")),
            ssh_url: json["ssh_url"].as_str().map(str::to_string).unwrap_or_else(|| format!("git@github.com:{full_name}.git")),
        })
    }

    /// Every repository the sign-in can see, most recently pushed first, a hundred a page.
    pub fn repositories(&self, max_pages: usize) -> Result<Vec<RemoteRepository>, GitHubError> {
        let mut out = Vec::new();
        for page in 1..=max_pages.max(1) {
            let path = format!("/user/repos?per_page=100&sort=pushed&affiliation=owner,collaborator,organization_member&page={page}");
            let batch = self.get_json(&path)?;
            let batch = batch.as_array().cloned().unwrap_or_default();
            out.extend(batch.iter().filter_map(RemoteRepository::from_json));
            if batch.len() < 100 {
                break;
            }
        }
        Ok(out)
    }

    /// One repository by "owner/name".
    pub fn repository(&self, full_name: &str) -> Result<RemoteRepository, GitHubError> {
        match self.get_json(&format!("/repos/{full_name}")) {
            Ok(json) => {
                RemoteRepository::from_json(&json).ok_or_else(|| GitHubError::plain(format!("GitHub did not describe {full_name}.")))
            }
            Err(error) if error.status == 404 => {
                Err(GitHubError { message: format!("GitHub has no repository {full_name} that this sign-in can see."), ..error })
            }
            Err(error) => Err(error),
        }
    }

    /// The pull requests of each (repository, branch), newest first, five at most each.
    pub fn pull_requests(&self, targets: &[RepoBranch]) -> Result<HashMap<RepoBranch, Vec<PullRequest>>, GitHubError> {
        if targets.is_empty() {
            return Ok(HashMap::new());
        }
        let (query, aliases) = query(targets);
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
                format!("GitHub answered HTTP {} while looking up pull requests.", response.status)
            };
            return Err(GitHubError { status: response.status, message, unauthorized: response.status == 401 });
        }
        let json =
            response.json().filter(Value::is_object).ok_or_else(|| GitHubError::plain("Could not read GitHub's pull request answer."))?;
        let found = parse_lists(&json, &aliases);
        // Every repository refused (single sign-on, no access): say so, rather than show an
        // empty list as if there were no pull requests.
        if found.is_empty() {
            if let Some(problem) = graphql_problem(&json) {
                return Err(GitHubError::plain(problem));
            }
        }
        Ok(found)
    }
}

/// Why GitHub did not make the repository, with what the token would need.
pub fn create_error(status: u16, json: Option<&Value>, owner: &Owner, name: &str) -> String {
    let message = json.and_then(|j| j["message"].as_str());
    let detail =
        json.and_then(|j| j["errors"].as_array()).and_then(|e| e.first()).and_then(|first| first["message"].as_str().or(first.as_str()));
    let reason = [message, detail].into_iter().flatten().collect::<Vec<_>>().join(" — ");
    let login = &owner.login;
    match status {
        401 => "GitHub rejected the token.".to_string(),
        403 => format!(
            "GitHub refused to create {login}/{name}: {}. The token needs the `repo` scope{}",
            if reason.is_empty() { "no access" } else { &reason },
            if owner.is_organization { ", and the organization may restrict who creates repositories." } else { "." }
        ),
        404 if owner.is_organization => format!("GitHub could not find the organization {login}, or the token cannot see it."),
        404 => format!("GitHub answered 404 creating {name}."),
        422 => format!("GitHub rejected {login}/{name}: {}.", if reason.is_empty() { "unprocessable" } else { &reason }),
        _ => format!(
            "GitHub answered HTTP {status} creating {login}/{name}{}",
            if reason.is_empty() { ".".to_string() } else { format!(": {reason}") }
        ),
    }
}

// MARK: Pull requests

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepoBranch {
    pub repo: String,
    pub branch: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullRequestState {
    Open,
    Merged,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CheckSummary {
    pub total: u32,
    pub passed: u32,
    pub failed: u32,
    pub pending: u32,
    /// GitHub's own verdict over all of them.
    pub rollup: Option<String>,
}

impl CheckSummary {
    pub fn label(&self) -> String {
        if self.failed > 0 {
            format!("{} of {} checks failing", self.failed, self.total)
        } else if self.pending > 0 {
            format!("{} of {} checks pending", self.pending, self.total)
        } else {
            format!("{} of {} checks passed", self.passed, self.total)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: PullRequestState,
    pub is_draft: bool,
    pub review_decision: Option<String>,
    pub mergeable: Option<String>,
    pub comments: u64,
    pub checks: Option<CheckSummary>,
    pub base_ref_name: String,
    /// As GitHub wrote it.
    pub updated_at: Option<String>,
    pub head_ref_name: String,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub changed_files: Option<u64>,
}

impl PullRequest {
    pub fn state_label(&self) -> &'static str {
        match self.state {
            PullRequestState::Open if self.is_draft => "Draft",
            PullRequestState::Open => "Open",
            PullRequestState::Merged => "Merged",
            PullRequestState::Closed => "Closed",
        }
    }

    pub fn review_label(&self) -> Option<&'static str> {
        match self.review_decision.as_deref() {
            Some("APPROVED") => Some("approved"),
            Some("CHANGES_REQUESTED") => Some("changes requested"),
            Some("REVIEW_REQUIRED") => Some("review required"),
            _ => None,
        }
    }

    /// The one thing to read first: the review outcome while it is open, else its state.
    /// "Draft" only when no reviewer has spoken yet.
    pub fn headline(&self) -> &'static str {
        match self.state {
            PullRequestState::Merged => "Merged",
            PullRequestState::Closed => "Closed",
            PullRequestState::Open => match self.review_decision.as_deref() {
                Some("APPROVED") => "Approved",
                Some("CHANGES_REQUESTED") => "Changes requested",
                Some("REVIEW_REQUIRED") if !self.is_draft => "Review required",
                _ if self.is_draft => "Draft",
                _ => "Open",
            },
        }
    }

    /// Whether being a draft is worth a tag of its own, because the headline says something else.
    pub fn shows_draft_tag(&self) -> bool {
        self.is_draft && self.headline() != "Draft"
    }

    pub fn has_conflicts(&self) -> bool {
        self.mergeable.as_deref() == Some("CONFLICTING")
    }

    /// One line for tooltips, the command line and agents.
    pub fn summary(&self) -> String {
        let mut parts = vec![self.headline().to_string()];
        if self.shows_draft_tag() {
            parts.push("draft".into());
        }
        if let Some(checks) = self.checks.as_ref().filter(|checks| checks.total > 0) {
            parts.push(format!("CI: {}", checks.label()));
        }
        if self.has_conflicts() {
            parts.push("merge conflicts".into());
        }
        if self.comments > 0 {
            parts.push(format!("{} comment{}", self.comments, if self.comments == 1 { "" } else { "s" }));
        }
        parts.join(" · ")
    }
}

pub const FRAGMENT: &str = "fragment PR on PullRequest {
  number title url state isDraft mergedAt updatedAt reviewDecision totalCommentsCount baseRefName headRefName mergeable additions deletions changedFiles
  commits(last: 1) { nodes { commit { statusCheckRollup { state contexts(first: 100) { nodes {
    __typename
    ... on CheckRun { name status conclusion }
    ... on StatusContext { context state }
  } } } } } }
}";

/// One query for every branch asked about, a repository once however many branches it has;
/// the aliases say which answer is whose.
pub fn query(targets: &[RepoBranch]) -> (String, HashMap<String, RepoBranch>) {
    let mut order: Vec<(&str, Vec<&str>)> = Vec::new();
    for target in targets {
        match order.iter_mut().find(|(repo, _)| *repo == target.repo) {
            Some((_, branches)) if branches.contains(&target.branch.as_str()) => {}
            Some((_, branches)) => branches.push(&target.branch),
            None => order.push((&target.repo, vec![&target.branch])),
        }
    }
    let mut aliases = HashMap::new();
    let mut body = String::new();
    for (ri, (repo, branches)) in order.iter().enumerate() {
        let parts: Vec<&str> = repo.split('/').filter(|p| !p.is_empty()).collect();
        if parts.len() != 2 {
            continue;
        }
        body += &format!("  r{ri}: repository(owner: {}, name: {}) {{\n", literal(parts[0]), literal(parts[1]));
        for (bi, branch) in branches.iter().enumerate() {
            aliases.insert(format!("r{ri}.b{bi}"), RepoBranch { repo: repo.to_string(), branch: branch.to_string() });
            body += &format!(
                "    b{bi}: pullRequests(headRefName: {}, first: 5, orderBy: {{field: UPDATED_AT, direction: DESC}}) {{ nodes {{ ...PR }} }}\n",
                literal(branch)
            );
        }
        body += "  }\n";
    }
    (format!("query {{\n{body}}}\n{FRAGMENT}"), aliases)
}

fn literal(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

pub fn parse_lists(response: &Value, aliases: &HashMap<String, RepoBranch>) -> HashMap<RepoBranch, Vec<PullRequest>> {
    let mut out = HashMap::new();
    let Some(data) = response["data"].as_object() else { return out };
    for (repo_alias, repo_node) in data {
        let Some(repo_node) = repo_node.as_object() else { continue };
        for (branch_alias, connection) in repo_node {
            let (Some(target), Some(nodes)) = (aliases.get(&format!("{repo_alias}.{branch_alias}")), connection["nodes"].as_array()) else {
                continue;
            };
            out.insert(target.clone(), nodes.iter().filter_map(|node| node.as_object()).filter_map(parse_pull_request).collect());
        }
    }
    out
}

/// One pull request per branch: the open one, else the newest.
pub fn parse(response: &Value, aliases: &HashMap<String, RepoBranch>) -> HashMap<RepoBranch, PullRequest> {
    parse_lists(response, aliases)
        .into_iter()
        .filter_map(|(target, list)| {
            let chosen = list.iter().find(|pr| pr.state == PullRequestState::Open).or(list.first()).cloned()?;
            Some((target, chosen))
        })
        .collect()
}

pub fn parse_pull_request(node: &Map<String, Value>) -> Option<PullRequest> {
    let text = |key: &str| node.get(key).and_then(Value::as_str);
    let number = node.get("number")?.as_u64()?;
    let url = text("url")?.to_string();
    let state = match text("state")? {
        "OPEN" => PullRequestState::Open,
        "MERGED" => PullRequestState::Merged,
        "CLOSED" => PullRequestState::Closed,
        _ => return None,
    };
    let rollup =
        node.get("commits").and_then(|c| c["nodes"].as_array()).and_then(|nodes| nodes.first()).map(|n| &n["commit"]["statusCheckRollup"]);
    let checks = rollup.filter(|r| r.is_object()).map(|rollup| {
        let mut summary = CheckSummary { rollup: rollup["state"].as_str().map(str::to_string), ..Default::default() };
        for context in rollup["contexts"]["nodes"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
            let verdict = match context["__typename"].as_str() {
                Some("CheckRun") if context["status"].as_str() != Some("COMPLETED") => 'p',
                Some("CheckRun") => match context["conclusion"].as_str() {
                    Some("SUCCESS" | "NEUTRAL" | "SKIPPED") => 's',
                    _ => 'f',
                },
                Some("StatusContext") => match context["state"].as_str() {
                    Some("SUCCESS") => 's',
                    Some("PENDING" | "EXPECTED") => 'p',
                    _ => 'f',
                },
                _ => continue,
            };
            summary.total += 1;
            match verdict {
                's' => summary.passed += 1,
                'p' => summary.pending += 1,
                _ => summary.failed += 1,
            }
        }
        summary
    });
    Some(PullRequest {
        number,
        title: text("title").unwrap_or("").to_string(),
        url,
        state,
        is_draft: node.get("isDraft").and_then(Value::as_bool).unwrap_or(false),
        review_decision: text("reviewDecision").map(str::to_string),
        mergeable: text("mergeable").map(str::to_string),
        comments: node.get("totalCommentsCount").and_then(Value::as_u64).unwrap_or(0),
        checks,
        base_ref_name: text("baseRefName").unwrap_or("").to_string(),
        updated_at: text("updatedAt").map(str::to_string),
        head_ref_name: text("headRefName").unwrap_or("").to_string(),
        additions: node.get("additions").and_then(Value::as_u64),
        deletions: node.get("deletions").and_then(Value::as_u64),
        changed_files: node.get("changedFiles").and_then(Value::as_u64),
    })
}

/// Whether a folder has anything in it: what a failed clone may have left behind.
pub fn has_files(path: &Path) -> bool {
    std::fs::read_dir(path).map(|mut items| items.next().is_some()).unwrap_or(false)
}

/// How much a pull request changes, as its row says it.
pub mod changes {
    /// "1.2k" past a thousand, so a large change keeps to the column.
    pub fn short(n: u64) -> String {
        match n {
            0..=999 => n.to_string(),
            1000..=9999 => format!("{:.1}k", n as f64 / 1000.0),
            _ => format!("{}k", n / 1000),
        }
    }

    /// GitHub's five blocks: all five coloured for any change, split green to red by the share
    /// of lines added; none coloured for an empty pull request. Any addition shows one green
    /// block and any deletion one red, however lopsided the change.
    pub fn blocks(added: u64, deleted: u64) -> (usize, usize) {
        let total = added + deleted;
        if total == 0 {
            return (0, 0);
        }
        let mut green = (added as f64 / total as f64 * 5.0).round() as usize;
        if added > 0 {
            green = green.max(1);
        }
        if deleted > 0 {
            green = green.min(4);
        }
        (green, 5 - green)
    }

    pub fn help(added: u64, deleted: u64, files: Option<u64>) -> String {
        let mut line = format!("{added} line{} added, {deleted} deleted", if added == 1 { "" } else { "s" });
        if let Some(files) = files {
            line.push_str(&format!(" in {files} file{}", if files == 1 { "" } else { "s" }));
        }
        line
    }
}

/// The pull request table's columns at a width. Every column is kept at every width: they
/// narrow together toward their floors, and the title keeps its minimum until they are there.
pub mod table {
    /// The title keeps this much while the other columns give way, before it gives way too.
    pub const TITLE_MIN: f32 = 240.0;
    /// The review button's column, reserved whether or not the row shows one, so nothing moves.
    pub const ACTIONS: f32 = 74.0;
    /// The same with the button down to its glyph, once the other columns have no more to give.
    pub const ACTIONS_LEAST: f32 = 28.0;
    pub const GAP: f32 = 12.0;
    /// The page's and the row's padding, both sides.
    pub const PADDING: f32 = 64.0;
    /// Each narrowing column's width with room to spare, and the least it is narrowed to:
    /// status, people, number, ticket, place, checks, changes, updated.
    pub const NATURAL: [f32; 8] = [176.0, 170.0, 52.0, 76.0, 176.0, 118.0, 96.0, 60.0];
    pub const FLOORS: [f32; 8] = [96.0, 80.0, 40.0, 50.0, 72.0, 84.0, 72.0, 54.0];

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct Columns {
        pub width: f32,
        pub status: f32,
        pub people: f32,
        pub number: f32,
        pub ticket: f32,
        pub place: f32,
        pub checks: f32,
        pub changes: f32,
        pub updated: f32,
        pub actions: f32,
    }

    impl Columns {
        pub fn fit(width: f32) -> Columns {
            // What is left for the title and the narrowing columns: the padding, the actions
            // and the gaps between the row's ten cells are spoken for.
            let (natural, floors): (f32, f32) = (NATURAL.iter().sum(), FLOORS.iter().sum());
            let least = PADDING + ACTIONS_LEAST + 9.0 * GAP + TITLE_MIN + floors;
            let actions = if width < least { ACTIONS_LEAST } else { ACTIONS };
            let available = width - PADDING - actions - 9.0 * GAP;
            let spare = natural - floors;
            // 1 with room for every column at its width and the title's minimum; 0 at the floors.
            let share = if spare > 0.0 { ((available - TITLE_MIN - floors) / spare).clamp(0.0, 1.0) } else { 1.0 };
            let at = |index: usize| (FLOORS[index] + (NATURAL[index] - FLOORS[index]) * share).floor();
            Columns {
                width,
                status: at(0),
                people: at(1),
                number: at(2),
                ticket: at(3),
                place: at(4),
                checks: at(5),
                changes: at(6),
                updated: at(7),
                actions,
            }
        }

        pub fn all(&self) -> [f32; 8] {
            [self.status, self.people, self.number, self.ticket, self.place, self.checks, self.changes, self.updated]
        }

        /// What the title is left with.
        pub fn title(&self) -> f32 {
            self.width - PADDING - self.actions - 9.0 * GAP - self.all().iter().sum::<f32>()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_the_table_has_its_widths_and_narrowing_squeezes_every_column_rather_than_dropping_one() {
        let wide = table::Columns::fit(2200.0);
        assert_eq!(wide.all(), table::NATURAL);
        assert!(wide.title() > table::TITLE_MIN);
        let mut previous = wide.all();
        for width in (600..=2000).rev().step_by(50) {
            let layout = table::Columns::fit(width as f32);
            let now = layout.all();
            for (index, column) in now.iter().enumerate() {
                assert!(*column >= table::FLOORS[index], "column {index} at {width}");
                assert!(*column <= previous[index], "column {index} never widens as the pane narrows");
            }
            // While any column has room to give, the title keeps its minimum.
            if now.iter().zip(table::FLOORS).any(|(now, floor)| *now > floor + 1.0) {
                assert!(layout.title() >= table::TITLE_MIN - 8.0, "title at {width}");
            }
            previous = now;
        }
        assert_eq!(table::Columns::fit(600.0).all(), table::FLOORS, "at the floors when very narrow");
        // Beside its sidebar in a small window the row still fits, with some of the title.
        let small = table::Columns::fit(800.0);
        assert_eq!((wide.actions, small.actions), (table::ACTIONS, table::ACTIONS_LEAST));
        assert!(small.title() >= 48.0, "{}", small.title());
    }

    #[test]
    fn a_change_is_said_short_split_into_five_blocks_and_spelt_out_on_hover() {
        assert_eq!((changes::short(0), changes::short(999), changes::short(1000)), ("0".into(), "999".into(), "1.0k".into()));
        assert_eq!((changes::short(1234), changes::short(9999), changes::short(12_345)), ("1.2k".into(), "10.0k".into(), "12k".into()));
        assert_eq!(changes::blocks(0, 0), (0, 0));
        assert_eq!(changes::blocks(10, 0), (5, 0));
        assert_eq!(changes::blocks(0, 10), (0, 5));
        assert_eq!(changes::blocks(50, 50), (3, 2));
        // Any addition shows one green block; any deletion one red.
        assert_eq!(changes::blocks(1, 1000), (1, 4));
        assert_eq!(changes::blocks(1000, 1), (4, 1));
        assert_eq!(changes::help(1, 0, None), "1 line added, 0 deleted");
        assert_eq!(changes::help(12, 3, Some(1)), "12 lines added, 3 deleted in 1 file");
        assert_eq!(changes::help(12, 3, Some(4)), "12 lines added, 3 deleted in 4 files");
    }

    #[test]
    fn a_pull_request_says_its_review_outcome_first_and_the_rest_after() {
        let base = PullRequest {
            number: 7,
            title: "Fix".into(),
            url: "https://github.com/acme/api/pull/7".into(),
            state: PullRequestState::Open,
            is_draft: false,
            review_decision: None,
            mergeable: None,
            comments: 0,
            checks: None,
            base_ref_name: "main".into(),
            updated_at: None,
            head_ref_name: "fix".into(),
            additions: None,
            deletions: None,
            changed_files: None,
        };
        assert_eq!((base.headline(), base.shows_draft_tag(), base.summary()), ("Open", false, "Open".to_string()));
        // A draft nobody has reviewed is "Draft"; one with an outcome keeps the outcome and a tag.
        let draft = PullRequest { is_draft: true, ..base.clone() };
        assert_eq!((draft.headline(), draft.shows_draft_tag()), ("Draft", false));
        let waiting = PullRequest { review_decision: Some("REVIEW_REQUIRED".into()), ..draft.clone() };
        assert_eq!((waiting.headline(), waiting.shows_draft_tag()), ("Draft", false));
        let approved = PullRequest { review_decision: Some("APPROVED".into()), ..draft };
        assert_eq!((approved.headline(), approved.shows_draft_tag()), ("Approved", true));
        // Merged and closed say only that.
        let merged = PullRequest { state: PullRequestState::Merged, review_decision: Some("APPROVED".into()), ..base.clone() };
        assert_eq!(merged.headline(), "Merged");
        // The one line: outcome, draft, CI, conflicts, comments.
        let busy = PullRequest {
            review_decision: Some("CHANGES_REQUESTED".into()),
            mergeable: Some("CONFLICTING".into()),
            comments: 1,
            checks: Some(CheckSummary { total: 5, passed: 3, failed: 2, pending: 0, rollup: None }),
            ..approved
        };
        assert_eq!(busy.summary(), "Changes requested · draft · CI: 2 of 5 checks failing · merge conflicts · 1 comment");
    }
    use crate::http::standin::StandIn;

    #[test]
    fn remotes_and_typed_names_become_owner_and_name() {
        for remote in [
            "https://github.com/acme/web.git",
            "git@github.com:acme/web.git",
            "ssh://git@GitHub.com/acme/web",
            " https://github.com/acme/web/ ",
        ] {
            assert_eq!(repo_slug(remote).as_deref(), Some("acme/web"), "{remote}");
        }
        assert_eq!(repo_slug("https://gitlab.com/acme/web.git"), None);
        assert_eq!(repo_slug("https://github.com/acme"), None);

        assert_eq!(full_name_from_input("acme/web").as_deref(), Some("acme/web"));
        assert_eq!(full_name_from_input(" acme/web.git ").as_deref(), Some("acme/web"));
        assert_eq!(full_name_from_input("https://github.com/acme/web/pull/3").as_deref(), Some("acme/web"));
        assert_eq!(full_name_from_input("github.com/acme/web").as_deref(), Some("acme/web"));
        assert_eq!(full_name_from_input("acme/web/extra"), None, "a path that is not a GitHub URL");
        assert_eq!(full_name_from_input("acme"), None);
        assert_eq!(full_name_from_input("ac me/web"), None);
    }

    #[test]
    fn a_stored_token_wins_and_the_cli_is_not_asked_unless_allowed() {
        let mut access = Access::default();
        assert_eq!(access.token(Some(" ghp_stored ")).as_deref(), Some("ghp_stored"));
        assert_eq!(access.token(None), None, "nothing stored and the CLI is not to be asked");
        assert_eq!(access.token(Some("  ")), None);
        assert_eq!(access.token_source(Some("x")), "token from Settings (keychain)");
        assert_eq!(access.token_source(None), "none");
        assert_eq!(
            access.auth_hint(None),
            "Sign in to GitHub: run `gh auth login`, or paste a token with read access to the repositories in Settings → GitHub."
        );
        access.last_problem = Some((Problem::CliNotLoggedIn("/opt/homebrew/bin/gh".into()), Instant::now()));
        assert!(access.auth_hint(None).starts_with("The gh CLI (/opt/homebrew/bin/gh) isn't signed in to github.com. Sign in to GitHub"));
        assert!(access.auth_hint(Some("tok")).starts_with("Sign in"), "a stored token has no problem to explain");
        access.forget();
        assert_eq!(access.problem(None), None);
        assert_eq!(usable("gho_abc\n").as_deref(), Some("gho_abc"));
        assert_eq!(usable("not logged in\n"), None);
    }

    fn repo_json(full_name: &str, extra: &str) -> String {
        let name = full_name.split('/').nth(1).unwrap();
        let owner = full_name.split('/').next().unwrap();
        format!(r#"{{"full_name":"{full_name}","name":"{name}","owner":{{"login":"{owner}"}},"pushed_at":"2026-09-28T02:41:52Z"{extra}}}"#)
    }

    #[test]
    fn owners_repositories_and_one_repository_come_from_the_api() {
        let server = StandIn::serve(|asked| match asked.path() {
            "/user" => (200, "application/json", r#"{"login":"someone"}"#.into()),
            "/user/orgs" => (200, "application/json", r#"[{"login":"acme"},{"login":"other"}]"#.into()),
            "/user/repos" if asked.query("page").as_deref() == Some("1") => {
                let many: Vec<String> = (0..100).map(|i| repo_json(&format!("acme/r{i}"), "")).collect();
                (200, "application/json", format!("[{}]", many.join(",")))
            }
            "/user/repos" => (
                200,
                "application/json",
                format!(
                    "[{}]",
                    repo_json(
                        "someone/last",
                        r#","private":true,"fork":true,"archived":true,"language":"Rust","default_branch":"trunk","stargazers_count":7,"description":"The last one""#
                    )
                ),
            ),
            "/repos/acme/web" => (200, "application/json", repo_json("acme/web", "")),
            _ => (404, "application/json", r#"{"message":"Not Found"}"#.into()),
        });
        let github = GitHub::new(&server.url, "tok");
        assert_eq!(
            github.owners().unwrap(),
            vec![
                Owner { login: "someone".into(), is_organization: false },
                Owner { login: "acme".into(), is_organization: true },
                Owner { login: "other".into(), is_organization: true }
            ]
        );
        let repos = github.repositories(10).unwrap();
        assert_eq!(repos.len(), 101, "a full page asks for the next; a short one is the last");
        let last = repos.last().unwrap();
        assert_eq!((last.owner.as_str(), last.is_private, last.is_fork, last.is_archived), ("someone", true, true, true));
        assert_eq!(
            (last.language.as_deref(), last.default_branch.as_str(), last.stars, last.description.as_str()),
            (Some("Rust"), "trunk", 7, "The last one")
        );
        assert_eq!(last.pushed_at.as_deref(), Some("2026-09-28T02:41:52Z"));
        assert_eq!(repos[0].clone_url, "https://github.com/acme/r0.git", "what GitHub leaves out is what it would have said");
        assert_eq!((repos[0].default_branch.as_str(), repos[0].ssh_url.as_str()), ("main", "git@github.com:acme/r0.git"));

        assert_eq!(github.repository("acme/web").unwrap().id(), "acme/web");
        let missing = github.repository("acme/gone").unwrap_err();
        assert_eq!((missing.status, missing.message.as_str()), (404, "GitHub has no repository acme/gone that this sign-in can see."));

        let asked = server.asked();
        assert!(asked
            .iter()
            .all(|a| a.header("authorization") == Some("Bearer tok") && a.header("x-github-api-version") == Some("2022-11-28")));
        assert!(asked.iter().all(|a| a.header("user-agent").is_some_and(|agent| agent.starts_with("BaboonDesktop/"))));
        let listing = asked.iter().find(|a| a.path() == "/user/repos").unwrap();
        assert_eq!((listing.query("sort").as_deref(), listing.query("per_page").as_deref()), (Some("pushed"), Some("100")));
    }

    #[test]
    fn a_refused_token_is_told_apart_from_other_failures() {
        let server = StandIn::serve(|asked| match asked.path() {
            "/user" => (401, "application/json", r#"{"message":"Bad credentials"}"#.into()),
            "/user/repos" => (429, "application/json", "{}".into()),
            _ => (500, "text/plain", "oops".into()),
        });
        let github = GitHub::new(&server.url, "old");
        let refused = github.owners().unwrap_err();
        assert!(refused.unauthorized);
        assert_eq!(refused.message, "GitHub rejected the token.");
        let limited = github.repositories(1).unwrap_err();
        assert_eq!(
            (limited.unauthorized, limited.message.as_str()),
            (false, "GitHub is rate-limiting this token (429). Try again in a few minutes.")
        );
        assert_eq!(github.repository("a/b").unwrap_err().message, "GitHub answered HTTP 500 for /repos/a/b.");
    }

    #[test]
    fn creating_a_repository_posts_to_the_owner_and_explains_a_refusal() {
        let server = StandIn::serve(|asked| {
            let body: Value = serde_json::from_str(&asked.body).unwrap_or(Value::Null);
            match (asked.path(), body["name"].as_str()) {
                ("/user/repos", Some("mine")) => {
                    (201, "application/json", r#"{"full_name":"someone/mine","html_url":"https://github.com/someone/mine"}"#.into())
                }
                ("/orgs/acme/repos", Some("taken")) => (
                    422,
                    "application/json",
                    r#"{"message":"Repository creation failed.","errors":[{"message":"name already exists on this account"}]}"#.into(),
                ),
                ("/orgs/acme/repos", _) => (403, "application/json", r#"{"message":"Must have admin rights"}"#.into()),
                _ => (404, "application/json", "{}".into()),
            }
        });
        let github = GitHub::new(&server.url, "tok");
        let me = Owner { login: "someone".into(), is_organization: false };
        let acme = Owner { login: "acme".into(), is_organization: true };
        let made = github.create_repository("mine", &me, "Does things", true).unwrap();
        assert_eq!(
            (made.full_name.as_str(), made.clone_url.as_str(), made.ssh_url.as_str()),
            ("someone/mine", "https://github.com/someone/mine.git", "git@github.com:someone/mine.git")
        );
        let sent: Value = serde_json::from_str(&server.asked()[0].body).unwrap();
        assert_eq!(sent, json!({ "name": "mine", "private": true, "auto_init": false, "description": "Does things" }));
        assert_eq!(server.asked()[0].method, "POST");

        assert_eq!(
            github.create_repository("taken", &acme, "", false).unwrap_err().message,
            "GitHub rejected acme/taken: Repository creation failed. — name already exists on this account."
        );
        assert_eq!(
            github.create_repository("new", &acme, "", false).unwrap_err().message,
            "GitHub refused to create acme/new: Must have admin rights. The token needs the `repo` scope, and the organization may restrict who creates repositories."
        );
        assert_eq!(create_error(404, None, &acme, "x"), "GitHub could not find the organization acme, or the token cannot see it.");
        assert_eq!(create_error(404, None, &me, "x"), "GitHub answered 404 creating x.");
        assert_eq!(create_error(502, None, &me, "x"), "GitHub answered HTTP 502 creating someone/x.");
        assert_eq!(create_error(403, None, &me, "x"), "GitHub refused to create someone/x: no access. The token needs the `repo` scope.");
    }

    fn branch(repo: &str, branch: &str) -> RepoBranch {
        RepoBranch { repo: repo.into(), branch: branch.into() }
    }

    #[test]
    fn one_query_asks_about_every_branch_and_a_repository_once() {
        let targets = [
            branch("acme/web", "main"),
            branch("acme/api", "fix \"it\""),
            branch("acme/web", "next"),
            branch("acme/web", "main"),
            branch("odd", "x"),
        ];
        let (text, aliases) = query(&targets);
        assert!(text.starts_with("query {\n  r0: repository(owner: \"acme\", name: \"web\") {\n    b0: pullRequests(headRefName: \"main\", first: 5, orderBy: {field: UPDATED_AT, direction: DESC}) { nodes { ...PR } }\n    b1: pullRequests(headRefName: \"next\""));
        assert!(text.contains("  r1: repository(owner: \"acme\", name: \"api\") {\n    b0: pullRequests(headRefName: \"fix \\\"it\\\"\""));
        assert!(text.ends_with(FRAGMENT) && !text.contains("r2:"), "a name that is not owner/name is left out");
        assert_eq!(aliases.len(), 3);
        assert_eq!(aliases["r0.b1"], branch("acme/web", "next"));
        assert_eq!(aliases["r1.b0"], branch("acme/api", "fix \"it\""));
    }

    const ANSWER: &str = r#"{"data":{"r0":{
      "b0":{"nodes":[
        {"number":7,"title":"Old","url":"https://github.com/acme/web/pull/7","state":"MERGED","isDraft":false,"baseRefName":"main","headRefName":"fix"},
        {"number":9,"title":"Fix the login","url":"https://github.com/acme/web/pull/9","state":"OPEN","isDraft":true,"reviewDecision":"CHANGES_REQUESTED",
         "mergeable":"CONFLICTING","totalCommentsCount":4,"baseRefName":"main","headRefName":"fix","updatedAt":"2026-09-28T02:41:52Z","additions":10,"deletions":2,"changedFiles":3,
         "commits":{"nodes":[{"commit":{"statusCheckRollup":{"state":"FAILURE","contexts":{"nodes":[
           {"__typename":"CheckRun","name":"build","status":"COMPLETED","conclusion":"SUCCESS"},
           {"__typename":"CheckRun","name":"lint","status":"COMPLETED","conclusion":"SKIPPED"},
           {"__typename":"CheckRun","name":"test","status":"COMPLETED","conclusion":"FAILURE"},
           {"__typename":"CheckRun","name":"e2e","status":"IN_PROGRESS","conclusion":null},
           {"__typename":"StatusContext","context":"ci/a","state":"SUCCESS"},
           {"__typename":"StatusContext","context":"ci/b","state":"EXPECTED"},
           {"__typename":"StatusContext","context":"ci/c","state":"ERROR"},
           {"__typename":"SomethingNew"}
         ]}}}}]}},
        {"number":10,"url":"https://github.com/acme/web/pull/10","state":"WEIRD"}
      ]},
      "b1":{"nodes":[]}
    },"r1":null}}"#;

    #[test]
    fn pull_requests_are_read_with_their_checks_counted() {
        let (_, aliases) = query(&[branch("acme/web", "fix"), branch("acme/web", "quiet"), branch("acme/api", "fix")]);
        let json: Value = serde_json::from_str(ANSWER).unwrap();
        let lists = parse_lists(&json, &aliases);
        assert_eq!(lists.len(), 2, "a repository GitHub would not show is simply absent");
        assert!(lists[&branch("acme/web", "quiet")].is_empty());
        let found = &lists[&branch("acme/web", "fix")];
        assert_eq!(found.iter().map(|pr| pr.number).collect::<Vec<_>>(), [7, 9], "one in a state the app does not know is left out");
        let open = &found[1];
        assert_eq!(
            (open.state_label(), open.review_label(), open.mergeable.as_deref(), open.comments),
            ("Draft", Some("changes requested"), Some("CONFLICTING"), 4)
        );
        assert_eq!((open.additions, open.deletions, open.changed_files), (Some(10), Some(2), Some(3)));
        let checks = open.checks.as_ref().unwrap();
        assert_eq!((checks.total, checks.passed, checks.failed, checks.pending, checks.rollup.as_deref()), (7, 3, 2, 2, Some("FAILURE")));
        assert_eq!(checks.label(), "2 of 7 checks failing");
        assert_eq!((found[0].state_label(), found[0].checks.as_ref(), found[0].additions), ("Merged", None, None));

        let one = parse(&json, &aliases);
        assert_eq!(one[&branch("acme/web", "fix")].number, 9, "the open one, not the newest merged");
        assert!(!one.contains_key(&branch("acme/web", "quiet")));
    }

    #[test]
    fn the_pull_request_call_posts_one_query_and_says_when_everything_was_refused() {
        let server = StandIn::serve(|asked| {
            let body: Value = serde_json::from_str(&asked.body).unwrap_or(Value::Null);
            let query = body["query"].as_str().unwrap_or("");
            if query.contains("\"locked\"") {
                (
                    200,
                    "application/json",
                    r#"{"data":{"r0":null},"errors":[{"message":"Resource protected by organization SAML enforcement."},{"message":"x"}]}"#
                        .into(),
                )
            } else if query.contains("\"denied\"") {
                (401, "application/json", "{}".into())
            } else {
                (200, "application/json", ANSWER.into())
            }
        });
        let github = GitHub::new(&server.url, "tok");
        assert!(github.pull_requests(&[]).unwrap().is_empty());
        assert!(server.asked().is_empty(), "nothing asked about is nothing sent");
        let found = github.pull_requests(&[branch("acme/web", "fix")]).unwrap();
        assert_eq!(found[&branch("acme/web", "fix")].len(), 2);
        assert_eq!(server.asked()[0].path(), "/graphql");
        let refused = github.pull_requests(&[branch("acme/locked", "fix")]).unwrap_err();
        assert!(refused.message.starts_with("GitHub's single sign-on is blocking the token for an organization's repositories (Resource protected by organization SAML enforcement.)."));
        let denied = github.pull_requests(&[branch("acme/denied", "fix")]).unwrap_err();
        assert!(denied.unauthorized);
        assert_eq!(
            graphql_problem(&json!({ "errors": [{ "message": "a" }, { "message": "b" }] })).as_deref(),
            Some("GitHub: a (and 1 more)")
        );
        assert_eq!(graphql_problem(&json!({ "data": {} })), None);
    }
}

//! Tickets from Linear and Jira, in one shape (`IssueRef`).
//!
//! Linear is GraphQL with the API key as the `Authorization` header. Jira is two products
//! with one REST API: Cloud (`<site>.atlassian.net`, Basic auth with the account's email and
//! an API token, API v3) and Server / Data Center (a company's own address, a personal access
//! token as a Bearer, API v2). Both are asked only when the user has connected them, and both
//! say why in plain words when a request fails.

use crate::http::{self, Request};
use crate::models::IssueRef;
use crate::naming;
use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketError {
    pub message: String,
    /// The HTTP status, when the service answered with one.
    pub status: Option<u16>,
}

impl TicketError {
    fn new(message: impl Into<String>) -> TicketError {
        TicketError { message: message.into(), status: None }
    }
}

impl std::fmt::Display for TicketError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

fn string(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

// MARK: Linear

pub const LINEAR_ENDPOINT: &str = "https://api.linear.app/graphql";

const ISSUE_FIELDS: &str = "id identifier title url branchName\n    state { name type color }\n    assignee { name }\n    updatedAt";

pub struct Linear {
    /// The GraphQL address; a test points it at a stand-in.
    pub endpoint: String,
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinearViewer {
    pub id: String,
    pub name: String,
    pub email: String,
}

impl Linear {
    pub fn new(api_key: Option<String>) -> Linear {
        Linear { endpoint: LINEAR_ENDPOINT.into(), api_key: api_key.filter(|key| !key.is_empty()) }
    }

    pub fn is_configured(&self) -> bool {
        self.api_key.is_some()
    }

    pub fn viewer(&self) -> Result<LinearViewer, TicketError> {
        let data = self.query("{ viewer { id name email } }", json!({}))?;
        let viewer = &data["viewer"];
        match (string(viewer, "id"), string(viewer, "name"), string(viewer, "email")) {
            (Some(id), Some(name), Some(email)) => Ok(LinearViewer { id, name, email }),
            _ => Err(Self::shape()),
        }
    }

    /// The caller's issues that are not done or cancelled, most recently updated first.
    pub fn my_active_issues(&self, limit: usize) -> Result<Vec<IssueRef>, TicketError> {
        let query = format!(
            "{{ viewer {{ assignedIssues(first: {limit}, orderBy: updatedAt,\n    filter: {{ state: {{ type: {{ nin: [\"completed\", \"canceled\"] }} }} }}) {{\n    nodes {{ {ISSUE_FIELDS} }} }} }} }}"
        );
        Self::refs(&self.query(&query, json!({}))?["viewer"]["assignedIssues"])
    }

    pub fn search(&self, term: &str, limit: usize) -> Result<Vec<IssueRef>, TicketError> {
        let trimmed = term.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        // Exact identifier lookups (DEMO-123) are cheaper and always precise.
        if let Some((team, number)) = naming::ticket_identifier(trimmed) {
            if let Some(issue) = self.issue(&team, number)? {
                return Ok(vec![issue]);
            }
        }
        let query = format!("query Search($term: String!, $first: Int!) {{\n  searchIssues(term: $term, first: $first) {{ nodes {{ {ISSUE_FIELDS} }} }}\n}}");
        Self::refs(&self.query(&query, json!({ "term": trimmed, "first": limit }))?["searchIssues"])
    }

    pub fn issue(&self, team_key: &str, number: u64) -> Result<Option<IssueRef>, TicketError> {
        let query = format!(
            "query ByIdentifier($teamKey: String!, $number: Float!) {{\n  issues(filter: {{ team: {{ key: {{ eq: $teamKey }} }}, number: {{ eq: $number }} }}, first: 1) {{\n    nodes {{ {ISSUE_FIELDS} }} }}\n}}"
        );
        Ok(Self::refs(&self.query(&query, json!({ "teamKey": team_key, "number": number }))?["issues"])?.into_iter().next())
    }

    pub fn issue_by_identifier(&self, identifier: &str) -> Result<Option<IssueRef>, TicketError> {
        match naming::ticket_identifier(identifier) {
            Some((team, number)) => self.issue(&team, number),
            None => Ok(None),
        }
    }

    fn shape() -> TicketError {
        TicketError::new("Linear answered in a shape the app does not understand.")
    }

    fn refs(connection: &Value) -> Result<Vec<IssueRef>, TicketError> {
        connection
            .get("nodes")
            .and_then(Value::as_array)
            .ok_or_else(Self::shape)?
            .iter()
            .map(|node| Self::issue_ref(node).ok_or_else(Self::shape))
            .collect()
    }

    fn issue_ref(node: &Value) -> Option<IssueRef> {
        let state = node.get("state")?;
        Some(IssueRef {
            id: string(node, "id")?,
            identifier: string(node, "identifier")?,
            title: string(node, "title")?,
            url: string(node, "url")?,
            branch_name: string(node, "branchName")?,
            state_name: string(state, "name")?,
            state_type: string(state, "type")?,
            state_color: string(state, "color"),
            assignee_name: node.get("assignee").and_then(|assignee| string(assignee, "name")),
            tracker: "linear".into(),
            extra: Default::default(),
        })
    }

    fn query(&self, query: &str, variables: Value) -> Result<Value, TicketError> {
        let Some(api_key) = &self.api_key else {
            return Err(TicketError::new("Linear API key is not configured. Add it in Settings → Linear & Jira."));
        };
        let body = json!({ "query": query, "variables": variables }).to_string().into_bytes();
        let request = Request::post(&self.endpoint, body).header("Content-Type", "application/json").header("Authorization", api_key);
        let response = http::send(&request).map_err(|error| TicketError::new(format!("Could not reach Linear: {error}")))?;
        if !response.is_success() {
            let message = if matches!(response.status, 401 | 403) {
                format!("Linear rejected the API key (HTTP {}).", response.status)
            } else {
                format!("Linear API HTTP {}", response.status)
            };
            return Err(TicketError { message, status: Some(response.status) });
        }
        let envelope = response.json().ok_or_else(Self::shape)?;
        let errors: Vec<&str> = envelope
            .get("errors")
            .and_then(Value::as_array)
            .map(|errors| errors.iter().filter_map(|error| error.get("message").and_then(Value::as_str)).collect())
            .unwrap_or_default();
        if !errors.is_empty() {
            return Err(TicketError::new(errors.join("; ")));
        }
        envelope.get("data").filter(|data| !data.is_null()).cloned().ok_or_else(|| TicketError::new("Linear API returned no data"))
    }
}

// MARK: Jira

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JiraAuth {
    #[default]
    Cloud,
    Server,
}

/// A Jira site and how to sign in to it. The credential itself is in the keychain.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JiraConfig {
    /// The site: `https://your-team.atlassian.net`, or a Server's own address (with its
    /// context path, if it has one). Normalised by `normalize_base_url`.
    pub base_url: String,
    pub auth: JiraAuth,
    /// The Atlassian account's email; Cloud only (Basic auth is `email:token`).
    pub email: String,
}

impl JiraConfig {
    pub fn new(base_url: &str, auth: JiraAuth, email: &str) -> JiraConfig {
        JiraConfig { base_url: base_url.into(), auth, email: email.into() }
    }

    /// From the state file's `settings.jira`; every key optional.
    pub fn from_settings(settings: Option<&Value>) -> JiraConfig {
        let Some(jira) = settings.and_then(|settings| settings.get("jira")) else { return JiraConfig::default() };
        JiraConfig {
            base_url: string(jira, "baseURL").unwrap_or_default(),
            auth: if jira.get("auth").and_then(Value::as_str) == Some("server") { JiraAuth::Server } else { JiraAuth::Cloud },
            email: string(jira, "email").unwrap_or_default(),
        }
    }

    /// Everything but the token is there.
    pub fn is_complete(&self) -> bool {
        !self.base_url.trim_matches(' ').is_empty() && (self.auth == JiraAuth::Server || !self.email.trim_matches(' ').is_empty())
    }

    pub fn host(&self) -> Option<String> {
        let rest = self.base_url.split_once("://")?.1;
        let authority = rest.split(['/', '?', '#']).next()?;
        let host = authority.rsplit('@').next()?.split(':').next()?;
        (!host.is_empty()).then(|| host.to_string())
    }

    /// Jira Cloud sites live under atlassian.net (or the older jira.com).
    pub fn looks_like_cloud(&self) -> bool {
        self.host().map(|host| host.to_lowercase()).is_some_and(|host| host.ends_with(".atlassian.net") || host.ends_with(".jira.com"))
    }

    /// Where the credential is made: Atlassian's account page for Cloud; the user's profile
    /// on the site itself for Server and Data Center.
    pub fn token_page_url(&self) -> String {
        match self.auth {
            JiraAuth::Cloud => "https://id.atlassian.com/manage-profile/security/api-tokens".into(),
            JiraAuth::Server => format!("{}/secure/ViewProfile.jspa", self.base_url),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JiraViewer {
    pub display_name: String,
    pub email_address: Option<String>,
}

pub const JIRA_FIELDS: &str = "summary,status,assignee";
pub const MY_OPEN_ISSUES_JQL: &str = "assignee = currentUser() AND statusCategory != Done ORDER BY updated DESC";

pub struct Jira {
    config: Option<JiraConfig>,
    token: Option<String>,
}

impl Jira {
    pub fn new(config: JiraConfig, token: Option<String>) -> Jira {
        Jira { config: config.is_complete().then_some(config), token: token.filter(|token| !token.is_empty()) }
    }

    pub fn is_configured(&self) -> bool {
        self.config.is_some() && self.token.is_some()
    }

    fn credentials(&self) -> Result<(&JiraConfig, &str), TicketError> {
        match (&self.config, &self.token) {
            (Some(config), Some(token)) => Ok((config, token)),
            _ => Err(TicketError::new("Jira is not connected. Add the site and a token in Settings → Linear & Jira.")),
        }
    }

    /// Who the credential belongs to: the cheapest call that proves it works.
    pub fn myself(&self) -> Result<JiraViewer, TicketError> {
        let (config, _) = self.credentials()?;
        let (viewer, status) = self.get(&format!("/rest/api/{}/myself", api_version(config)), &[])?;
        let display_name = string(&viewer, "displayName").ok_or_else(|| Self::shape(status))?;
        Ok(JiraViewer { display_name, email_address: string(&viewer, "emailAddress") })
    }

    /// The caller's unfinished issues, most recently updated first.
    pub fn my_open_issues(&self, limit: usize) -> Result<Vec<IssueRef>, TicketError> {
        self.search_jql(MY_OPEN_ISSUES_JQL, limit)
    }

    pub fn search(&self, term: &str, limit: usize) -> Result<Vec<IssueRef>, TicketError> {
        let trimmed = term.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        // `PROJ-123` is an issue, not a search; asking for it by key is exact and cheap.
        if naming::ticket_identifier(trimmed).is_some() {
            if let Some(issue) = self.issue(trimmed)? {
                return Ok(vec![issue]);
            }
        }
        match jql_for_term(trimmed) {
            Some(jql) => self.search_jql(&jql, limit),
            None => Ok(Vec::new()),
        }
    }

    /// One issue by key (`PROJ-123`, any case). Nothing for a key the site does not have.
    pub fn issue(&self, raw_key: &str) -> Result<Option<IssueRef>, TicketError> {
        let Some((team, number)) = naming::ticket_identifier(raw_key) else { return Ok(None) };
        let (config, _) = self.credentials()?;
        match self.get(&format!("/rest/api/{}/issue/{team}-{number}", api_version(config)), &[("fields", JIRA_FIELDS)]) {
            Ok((node, status)) => issue_ref(&node, &config.base_url).map(Some).ok_or_else(|| Self::shape(status)),
            Err(error) if error.status == Some(404) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn search_jql(&self, jql: &str, limit: usize) -> Result<Vec<IssueRef>, TicketError> {
        let (config, _) = self.credentials()?;
        let (primary, fallback) = search_paths(config);
        let limit = limit.to_string();
        let query = [("jql", jql), ("maxResults", limit.as_str()), ("fields", JIRA_FIELDS)];
        // Asked the way the product's kind says, and the other way when that address is gone.
        let (page, status) = match self.get(primary, &query) {
            Err(error) if matches!(error.status, Some(404 | 410)) => self.get(fallback, &query)?,
            answered => answered?,
        };
        issues_from_search(&page, &config.base_url).ok_or_else(|| Self::shape(status))
    }

    fn shape(status: u16) -> TicketError {
        TicketError { message: "Jira answered in a shape the app does not understand.".into(), status: Some(status) }
    }

    fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<(Value, u16), TicketError> {
        let (config, token) = self.credentials()?;
        let host = config.host();
        let Some(named) = &host else { return Err(TicketError::new(format!("The Jira site URL is not valid: {}", config.base_url))) };
        let url = if query.is_empty() {
            format!("{}{path}", config.base_url)
        } else {
            format!("{}{path}?{}", config.base_url, http::query(query))
        };
        // Jira's XSRF check refuses requests it takes for a browser's; the last header marks a client.
        let request = Request::get(url)
            .header("Accept", "application/json")
            .header("Authorization", &authorization_header(config, token))
            .header("X-Atlassian-Token", "no-check");
        let response = http::send(&request).map_err(|error| TicketError::new(format!("Could not reach {named}: {error}")))?;
        let looks_like_json = response.content_type.to_lowercase().contains("json") || matches!(response.body.first(), Some(b'{' | b'['));
        if !response.is_success() {
            let message = failure_message(response.status, looks_like_json.then_some(response.body.as_slice()), config);
            return Err(TicketError { message, status: Some(response.status) });
        }
        if !looks_like_json {
            let message = format!(
                "{named} answered with a web page rather than the Jira REST API. Check the site URL — for Jira Cloud it is https://<your-site>.atlassian.net; for a Server, the address you open Jira at, including any path such as /jira."
            );
            return Err(TicketError { message, status: Some(response.status) });
        }
        response.json().map(|value| (value, response.status)).ok_or_else(|| Self::shape(response.status))
    }
}

/// A search for what was typed: every word must appear, in the summary, description or
/// comments. Jira's `text ~` is a Lucene query, so its reserved characters are taken out
/// rather than escaped, and words of three letters or more match as prefixes.
pub fn jql_for_term(term: &str) -> Option<String> {
    const RESERVED: &str = "+-&|!(){}[]^~*?\\:\"/";
    let words: Vec<String> = term
        .to_lowercase()
        .split(|c: char| RESERVED.contains(c) || c.is_whitespace())
        .filter(|word| !word.is_empty())
        .map(|word| if word.chars().count() >= 3 { format!("{word}*") } else { word.to_string() })
        .collect();
    (!words.is_empty()).then(|| format!("text ~ \"{}\" ORDER BY updated DESC", escape_jql_string(&words.join(" "))))
}

pub fn escape_jql_string(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

/// The site's root from whatever was pasted: a bare host, a link to an issue or a board, a
/// trailing slash. `acme.atlassian.net/browse/PROJ-1` becomes `https://acme.atlassian.net`. A
/// Server's context path (`https://jira.corp/jira`) is kept.
pub fn normalize_base_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let text = if trimmed.contains("://") { trimmed.to_string() } else { format!("https://{trimmed}") };
    let (scheme, rest) = text.split_once("://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = rest[..end].rsplit('@').next()?;
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    if host.is_empty() {
        return None;
    }
    let mut path = rest[end..].split(['?', '#']).next().unwrap_or("");
    for marker in
        ["/browse/", "/rest/", "/projects/", "/issues/", "/secure/", "/jira/software", "/jira/core", "/jira/servicedesk", "/plugins/"]
    {
        if let Some(at) = path.find(marker) {
            path = &path[..at];
        }
    }
    let port = port.filter(|port| !port.is_empty()).map(|port| format!(":{port}")).unwrap_or_default();
    Some(format!("{}://{}{port}{}", scheme.to_lowercase(), host.to_lowercase(), path.trim_end_matches('/')))
}

pub fn issue_url(base: &str, key: &str) -> String {
    format!("{base}/browse/{key}")
}

/// Jira suggests no branch name; this is the one a developer would type.
pub fn branch_name(key: &str, summary: &str) -> String {
    naming::slug(&format!("{key} {summary}"))
}

/// Jira's status category as Linear's state type: `new` → unstarted, `indeterminate` (in
/// progress) → started, `done` → completed.
pub fn state_type(category_key: Option<&str>) -> &'static str {
    match category_key {
        Some("indeterminate") => "started",
        Some("done") => "completed",
        _ => "unstarted", // "new", "undefined", or a Server that names no category
    }
}

/// Jira's own category colours, so a status reads the way it does on the board.
pub fn state_color(category_key: Option<&str>) -> &'static str {
    match category_key {
        Some("indeterminate") => "#0052CC",
        Some("done") => "#00875A",
        _ => "#6B778C",
    }
}

pub fn api_version(config: &JiraConfig) -> &'static str {
    match config.auth {
        JiraAuth::Cloud => "3",
        JiraAuth::Server => "2",
    }
}

pub fn authorization_header(config: &JiraConfig, token: &str) -> String {
    match config.auth {
        JiraAuth::Cloud => format!("Basic {}", http::base64(format!("{}:{token}", config.email.trim_matches(' ')).as_bytes())),
        JiraAuth::Server => format!("Bearer {token}"),
    }
}

/// Cloud removed `/rest/api/3/search` in 2025 in favour of `/search/jql`; Server and Data
/// Center have only `/rest/api/2/search`.
pub fn search_paths(config: &JiraConfig) -> (&'static str, &'static str) {
    match config.auth {
        JiraAuth::Cloud => ("/rest/api/3/search/jql", "/rest/api/2/search"),
        JiraAuth::Server => ("/rest/api/2/search", "/rest/api/3/search/jql"),
    }
}

pub fn issue_ref(node: &Value, base: &str) -> Option<IssueRef> {
    let (id, key) = (string(node, "id")?, string(node, "key")?);
    let fields = node.get("fields")?;
    let status = fields.get("status").filter(|status| !status.is_null());
    let category = status.and_then(|status| status.get("statusCategory")).and_then(|category| category.get("key")).and_then(Value::as_str);
    let summary = string(fields, "summary")
        .map(|summary| summary.trim().to_string())
        .filter(|summary| !summary.is_empty())
        .unwrap_or_else(|| key.clone());
    Some(IssueRef {
        id,
        url: issue_url(base, &key),
        branch_name: branch_name(&key, &summary),
        state_name: status.and_then(|status| string(status, "name")).unwrap_or_else(|| "Unknown".into()),
        state_type: state_type(category).into(),
        state_color: Some(state_color(category).into()),
        assignee_name: fields.get("assignee").and_then(|assignee| string(assignee, "displayName")),
        tracker: "jira".into(),
        identifier: key,
        title: summary,
        extra: Default::default(),
    })
}

/// A search page's issues.
pub fn issues_from_search(page: &Value, base: &str) -> Option<Vec<IssueRef>> {
    page.get("issues")?.as_array()?.iter().map(|node| issue_ref(node, base)).collect()
}

/// What to tell the user for a failed request. Jira's own words when it sent any; otherwise
/// what the status means for the kind of sign-in in use — the common mistake is picking the
/// wrong one.
pub fn failure_message(status: u16, data: Option<&[u8]>, config: &JiraConfig) -> String {
    let detail: Value = data.and_then(|data| serde_json::from_slice(data).ok()).unwrap_or(Value::Null);
    let mut said: Vec<String> = detail
        .get("errorMessages")
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    let mut errors: Vec<String> = detail
        .get("errors")
        .and_then(Value::as_object)
        .map(|errors| errors.values().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    errors.sort();
    said.extend(errors);
    said.extend(string(&detail, "message"));
    let host = config.host().unwrap_or_else(|| "Jira".into());
    let also = if said.is_empty() { String::new() } else { format!(" {}", said.join(" ")) };
    match status {
        401 => match config.auth {
            JiraAuth::Cloud => {
                let hint = if config.looks_like_cloud() {
                    ""
                } else {
                    " If this is a Jira Server or Data Center, pick that instead and use a personal access token."
                };
                format!("{host} rejected the email and API token (HTTP 401). The email must be the Atlassian account's and the token one of its API tokens (id.atlassian.com → Security → API tokens).{hint}")
            }
            JiraAuth::Server => {
                let hint = if config.looks_like_cloud() {
                    " This looks like a Jira Cloud site: pick Jira Cloud and sign in with your email and an API token."
                } else {
                    ""
                };
                format!("{host} rejected the personal access token (HTTP 401).{hint}")
            }
        },
        403 => format!("{host} refused the request (HTTP 403): the account is signed in but not allowed to read this.{also}"),
        404 => format!("{host} has nothing at that address (HTTP 404).{also}"),
        410 => format!("{host} says that endpoint is gone (HTTP 410).{also}"),
        400 if said.is_empty() => format!("{host} rejected the query (HTTP 400)."),
        400 => said.join(" "),
        _ if said.is_empty() => format!("{host} answered HTTP {status}."),
        _ => format!("{host} answered HTTP {status}: {}", said.join(" ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::standin::StandIn;

    const LINEAR_NODE: &str = r##"{"id":"u-1","identifier":"DEMO-12","title":"Fix the login flow","url":"https://linear.app/acme/issue/DEMO-12","branchName":"someone/demo-12-fix-the-login-flow","state":{"name":"In Progress","type":"started","color":"#f2c94c"},"assignee":{"name":"Someone"},"updatedAt":"2026-12-01T00:00:00Z"}"##;

    #[test]
    fn linear_finds_an_identifier_exactly_searches_text_and_says_why_it_failed() {
        let server = StandIn::serve(|asked| {
            let body: Value = serde_json::from_str(&asked.body).unwrap_or(Value::Null);
            let query = body["query"].as_str().unwrap_or("");
            if asked.header("authorization") != Some("lin_key") {
                return (401, "application/json", "{}".into());
            }
            if query.contains("ByIdentifier") {
                let found = body["variables"]["teamKey"] == "DEMO" && body["variables"]["number"] == 12;
                return (
                    200,
                    "application/json",
                    format!(r#"{{"data":{{"issues":{{"nodes":[{}]}}}}}}"#, if found { LINEAR_NODE } else { "" }),
                );
            }
            if query.contains("searchIssues") {
                if body["variables"]["term"] == "explode" {
                    return (200, "application/json", r#"{"errors":[{"message":"first"},{"message":"second"}]}"#.into());
                }
                let unassigned =
                    LINEAR_NODE.replace(r#""assignee":{"name":"Someone"}"#, r#""assignee":null"#).replace("DEMO-12", "DEMO-13");
                return (200, "application/json", format!(r#"{{"data":{{"searchIssues":{{"nodes":[{LINEAR_NODE},{unassigned}]}}}}}}"#));
            }
            if query.contains("assignedIssues") {
                return (200, "application/json", format!(r#"{{"data":{{"viewer":{{"assignedIssues":{{"nodes":[{LINEAR_NODE}]}}}}}}}}"#));
            }
            if query.contains("viewer") {
                return (
                    200,
                    "application/json",
                    r#"{"data":{"viewer":{"id":"v","name":"Someone","email":"someone@example.invalid"}}}"#.into(),
                );
            }
            (200, "application/json", r#"{"data":null}"#.into())
        });
        let linear = Linear { endpoint: server.url.clone(), api_key: Some("lin_key".into()) };
        assert_eq!(linear.viewer().unwrap().name, "Someone");
        let exact = linear.search(" demo-12 ", 25).unwrap();
        assert_eq!(exact.len(), 1);
        let issue = &exact[0];
        assert_eq!(
            (issue.identifier.as_str(), issue.title.as_str(), issue.branch_name.as_str()),
            ("DEMO-12", "Fix the login flow", "someone/demo-12-fix-the-login-flow")
        );
        assert_eq!(
            (
                issue.state_name.as_str(),
                issue.state_type.as_str(),
                issue.state_color.as_deref(),
                issue.assignee_name.as_deref(),
                issue.tracker.as_str()
            ),
            ("In Progress", "started", Some("#f2c94c"), Some("Someone"), "linear")
        );
        assert_eq!(linear.search("DEMO-99", 25).unwrap().len(), 2, "an identifier nobody has falls through to the text search");
        let found = linear.search("login flow", 7).unwrap();
        assert_eq!((found.len(), found[1].assignee_name.clone()), (2, None));
        assert_eq!(linear.my_active_issues(50).unwrap().len(), 1);
        assert_eq!(linear.issue_by_identifier("not a ticket").unwrap(), None);
        assert!(linear.search("   ", 25).unwrap().is_empty(), "nothing typed asks nothing");
        assert_eq!(linear.search("explode", 25).unwrap_err().message, "first; second");

        let asked = server.asked();
        let search: Value = serde_json::from_str(&asked.iter().find(|a| a.body.contains("login flow")).unwrap().body).unwrap();
        assert_eq!(search["variables"], json!({ "term": "login flow", "first": 7 }));
        assert!(asked.iter().all(|a| a.method == "POST" && a.header("content-type") == Some("application/json")));
        assert!(asked.iter().any(|a| a.body.contains("nin: [\\\"completed\\\", \\\"canceled\\\"]")));

        let wrong = Linear { endpoint: server.url.clone(), api_key: Some("bad".into()) };
        assert_eq!(
            wrong.viewer().unwrap_err(),
            TicketError { message: "Linear rejected the API key (HTTP 401).".into(), status: Some(401) }
        );
        let none = Linear::new(Some(String::new()));
        assert!(!none.is_configured() && none.endpoint == LINEAR_ENDPOINT);
        assert_eq!(none.viewer().unwrap_err().message, "Linear API key is not configured. Add it in Settings → Linear & Jira.");
    }

    #[test]
    fn a_jira_site_is_read_from_whatever_was_pasted() {
        let expected = [
            ("acme.atlassian.net", Some("https://acme.atlassian.net")),
            ("  https://Acme.atlassian.net/  ", Some("https://acme.atlassian.net")),
            ("https://acme.atlassian.net/browse/PROJ-123", Some("https://acme.atlassian.net")),
            ("https://acme.atlassian.net/jira/software/projects/PROJ/boards/1?selectedIssue=PROJ-1", Some("https://acme.atlassian.net")),
            ("https://jira.corp.example/jira/browse/OPS-7", Some("https://jira.corp.example/jira")),
            ("http://jira.corp.example:8080/rest/api/2/myself", Some("http://jira.corp.example:8080")),
            ("https://user:secret@Jira.corp.example/jira/", Some("https://jira.corp.example/jira")),
            ("", None),
            ("   ", None),
            ("https://", None),
        ];
        for (raw, normal) in expected {
            assert_eq!(normalize_base_url(raw).as_deref(), normal, "{raw}");
        }
        let cloud = JiraConfig::new("https://acme.atlassian.net", JiraAuth::Cloud, " me@acme.com ");
        let server = JiraConfig::new("https://jira.corp.example", JiraAuth::Server, "");
        assert!(cloud.looks_like_cloud() && !server.looks_like_cloud() && !JiraConfig::default().looks_like_cloud());
        assert!(!JiraConfig::new("https://acme.atlassian.net", JiraAuth::Cloud, "").is_complete(), "Cloud needs the email");
        assert!(cloud.is_complete() && server.is_complete() && !JiraConfig::new("", JiraAuth::Server, "").is_complete());
        assert_eq!(authorization_header(&cloud, "tok"), format!("Basic {}", http::base64(b"me@acme.com:tok")));
        assert_eq!(authorization_header(&server, "pat"), "Bearer pat");
        assert_eq!((api_version(&cloud), api_version(&server)), ("3", "2"));
        assert_eq!(search_paths(&cloud), ("/rest/api/3/search/jql", "/rest/api/2/search"));
        assert_eq!(search_paths(&server), ("/rest/api/2/search", "/rest/api/3/search/jql"));
        assert_eq!(cloud.token_page_url(), "https://id.atlassian.com/manage-profile/security/api-tokens");
        assert_eq!(server.token_page_url(), "https://jira.corp.example/secure/ViewProfile.jspa");
        let settings = json!({ "jira": { "baseURL": "https://jira.corp.example", "auth": "server" } });
        assert_eq!(JiraConfig::from_settings(Some(&settings)), server);
        assert_eq!(JiraConfig::from_settings(Some(&json!({}))), JiraConfig::default());
        assert_eq!(JiraConfig::from_settings(None).auth, JiraAuth::Cloud);
    }

    #[test]
    fn a_jira_search_is_every_word_as_a_prefix_and_failures_say_what_to_fix() {
        assert_eq!(jql_for_term("Fix login").as_deref(), Some("text ~ \"fix* login*\" ORDER BY updated DESC"));
        assert_eq!(jql_for_term("db").as_deref(), Some("text ~ \"db\" ORDER BY updated DESC"), "short words are left whole");
        assert_eq!(
            jql_for_term("login-flow (v2) \"quoted\" a:b").as_deref(),
            Some("text ~ \"login* flow* v2 quoted* a b\" ORDER BY updated DESC")
        );
        assert_eq!(jql_for_term("  *** "), None, "nothing searchable left");
        assert_eq!(escape_jql_string(r#"say "hi" \ there"#), r#"say \"hi\" \\ there"#);
        assert_eq!(branch_name("PROJ-1", "Ünïcode & symbols!"), "proj-1-unicode-symbols");
        assert!(branch_name("PROJ-1", &"word ".repeat(40)).chars().count() <= 48);

        let cloud_on_server = JiraConfig::new("https://jira.corp.example", JiraAuth::Cloud, "me@corp.example");
        let server_on_cloud = JiraConfig::new("https://acme.atlassian.net", JiraAuth::Server, "");
        assert!(failure_message(401, None, &cloud_on_server).contains("Jira Server or Data Center"));
        assert!(failure_message(401, None, &server_on_cloud).contains("pick Jira Cloud"));
        let jql = br#"{"errorMessages":["Error in the JQL Query: bad"],"errors":{}}"#;
        assert_eq!(failure_message(400, Some(jql), &server_on_cloud), "Error in the JQL Query: bad");
        assert_eq!(failure_message(400, None, &server_on_cloud), "acme.atlassian.net rejected the query (HTTP 400).");
        assert_eq!(failure_message(503, None, &server_on_cloud), "acme.atlassian.net answered HTTP 503.");
        assert_eq!(
            failure_message(500, Some(br#"{"errors":{"b":"second","a":"first"},"message":"third"}"#), &server_on_cloud),
            "acme.atlassian.net answered HTTP 500: first second third"
        );
        assert_eq!(failure_message(403, Some(jql), &cloud_on_server), "jira.corp.example refused the request (HTTP 403): the account is signed in but not allowed to read this. Error in the JQL Query: bad");
    }

    const JIRA_PAGE: &str = r#"{"issues":[
        {"id":"10042","key":"PROJ-42","fields":{"summary":" Fix the login flow ","status":{"name":"In Progress","statusCategory":{"key":"indeterminate","colorName":"yellow"}},"assignee":{"displayName":"Someone"}}},
        {"id":"10043","key":"PROJ-43","fields":{"summary":"Later","status":{"name":"To Do","statusCategory":{"key":"new"}},"assignee":null}}]}"#;

    #[test]
    fn jira_issues_come_in_the_apps_shape() {
        let issues = issues_from_search(&serde_json::from_str(JIRA_PAGE).unwrap(), "https://acme.atlassian.net").unwrap();
        assert_eq!(issues.len(), 2);
        let first = &issues[0];
        assert_eq!((first.id.as_str(), first.identifier.as_str(), first.title.as_str()), ("10042", "PROJ-42", "Fix the login flow"));
        assert_eq!(first.url, "https://acme.atlassian.net/browse/PROJ-42");
        assert_eq!(first.branch_name, "proj-42-fix-the-login-flow", "the key and the summary, slugged");
        assert_eq!(
            (first.state_name.as_str(), first.state_type.as_str(), first.assignee_name.as_deref(), first.tracker.as_str()),
            ("In Progress", "started", Some("Someone"), "jira")
        );
        assert_eq!(
            (issues[1].state_type.as_str(), issues[1].assignee_name.clone(), issues[1].state_color.as_deref()),
            ("unstarted", None, Some("#6B778C"))
        );
        let done = issue_ref(
            &json!({"id":"7","key":"OPS-7","fields":{"summary":"Done","status":{"name":"Closed","statusCategory":{"key":"done"}}}}),
            "https://jira.corp.example/jira",
        )
        .unwrap();
        assert_eq!(
            (done.state_type.as_str(), done.url.as_str(), done.state_color.as_deref()),
            ("completed", "https://jira.corp.example/jira/browse/OPS-7", Some("#00875A"))
        );
        let odd = issue_ref(&json!({"id":"1","key":"X-1","fields":{"status":{"name":"Odd"}}}), "https://j").unwrap();
        assert_eq!(
            (odd.title.as_str(), odd.branch_name.as_str(), odd.state_type.as_str(), odd.state_name.as_str()),
            ("X-1", "x-1-x-1", "unstarted", "Odd")
        );
        assert_eq!(issue_ref(&json!({"id":"1","key":"X-2","fields":{}}), "https://j").unwrap().state_name, "Unknown");
        assert!(issues_from_search(&json!({"nothing": true}), "https://j").is_none());
    }

    #[test]
    fn jira_asks_the_way_its_kind_says_and_the_other_way_when_that_is_gone() {
        let site = StandIn::serve(|asked| {
            if asked.header("authorization") != Some("Bearer pat") {
                return (401, "application/json", "{}".into());
            }
            match asked.path() {
                "/jira/rest/api/2/myself" => (200, "application/json", r#"{"displayName":"Someone","name":"someone"}"#.into()),
                "/jira/rest/api/2/search" => (410, "application/json", r#"{"errorMessages":["gone"]}"#.into()),
                "/jira/rest/api/3/search/jql" if asked.query("jql").as_deref() == Some("text ~ \"bad*\" ORDER BY updated DESC") => {
                    (400, "application/json", r#"{"errorMessages":["Error in the JQL Query: bad"]}"#.into())
                }
                "/jira/rest/api/3/search/jql" => (200, "application/json", JIRA_PAGE.into()),
                "/jira/rest/api/2/issue/PROJ-42" => (200, "application/json", r#"{"id":"10042","key":"PROJ-42","fields":{"summary":"Fix the login flow","status":{"name":"In Progress","statusCategory":{"key":"indeterminate"}}}}"#.into()),
                "/jira/rest/api/2/issue/PROJ-7" => (200, "text/html", "<html>Sign in</html>".into()),
                _ => (404, "application/json", r#"{"errorMessages":["Issue does not exist"]}"#.into()),
            }
        });
        let config = JiraConfig::new(&format!("{}/jira", site.url), JiraAuth::Server, "");
        let jira = Jira::new(config.clone(), Some("pat".into()));
        assert!(jira.is_configured());
        assert_eq!(jira.myself().unwrap(), JiraViewer { display_name: "Someone".into(), email_address: None });
        assert_eq!(jira.issue("proj-42").unwrap().unwrap().identifier, "PROJ-42", "a key in any case");
        assert_eq!(jira.issue("PROJ-404").unwrap(), None, "a key the site does not have is nothing, not an error");
        assert_eq!(jira.issue("not a key").unwrap(), None);
        assert!(jira.issue("PROJ-7").unwrap_err().message.contains("answered with a web page rather than the Jira REST API"));
        assert_eq!(jira.search("login flow", 25).unwrap().len(), 2, "the old search is gone here, so the new one is asked");
        assert_eq!(jira.my_open_issues(50).unwrap().len(), 2);
        assert_eq!(jira.search("PROJ-42", 25).unwrap().len(), 1, "a key is an issue, not a search");
        assert!(jira.search(" *** ", 25).unwrap().is_empty() && jira.search("", 25).unwrap().is_empty());
        assert_eq!(jira.search("bad", 25).unwrap_err(), TicketError { message: "Error in the JQL Query: bad".into(), status: Some(400) });

        let asked = site.asked();
        let search = asked.iter().find(|a| a.path() == "/jira/rest/api/3/search/jql").unwrap();
        assert_eq!(
            (search.query("jql").as_deref(), search.query("maxResults").as_deref(), search.query("fields").as_deref()),
            (Some("text ~ \"login* flow*\" ORDER BY updated DESC"), Some("25"), Some(JIRA_FIELDS))
        );
        assert_eq!(
            (search.header("x-atlassian-token"), search.header("accept"), search.method.as_str()),
            (Some("no-check"), Some("application/json"), "GET")
        );
        assert!(asked
            .iter()
            .any(|a| a.query("jql").as_deref() == Some(MY_OPEN_ISSUES_JQL) && a.query("maxResults").as_deref() == Some("50")));

        let wrong = Jira::new(config.clone(), Some("other".into()));
        let refused = wrong.myself().unwrap_err();
        assert_eq!(refused.status, Some(401));
        assert!(refused.message.contains("rejected the personal access token (HTTP 401)."));
        let unconnected = Jira::new(config, None);
        assert!(!unconnected.is_configured() && !Jira::new(JiraConfig::default(), Some("t".into())).is_configured());
        assert!(unconnected.search("x", 5).unwrap_err().message.contains("not connected"));
        assert_eq!(unconnected.issue("nonsense").unwrap(), None, "something that is not a key is never looked up");
    }
}

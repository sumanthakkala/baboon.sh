//! What the state file holds, and what is derived from disk.
//!
//! The persisted types read and write `state.json`. Each keeps the keys it does
//! not know in `extra`, so a file written by a build with more in it (settings, panes, review
//! targets) goes back out with everything it came in with.

use crate::naming;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// A UUID in the state file is written as Foundation writes it: uppercase.
pub mod upper_uuid {
    use serde::{Deserialize, Deserializer, Serializer};
    use uuid::Uuid;

    pub fn string(id: &Uuid) -> String {
        id.hyphenated().to_string().to_uppercase()
    }

    pub fn serialize<S: Serializer>(id: &Uuid, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&string(id))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Uuid, D::Error> {
        let text = String::deserialize(deserializer)?;
        Uuid::parse_str(&text).map_err(serde::de::Error::custom)
    }

    pub mod option {
        use super::*;

        pub fn serialize<S: Serializer>(id: &Option<Uuid>, serializer: S) -> Result<S::Ok, S::Error> {
            match id {
                Some(id) => serializer.serialize_str(&string(id)),
                None => serializer.serialize_none(),
            }
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Uuid>, D::Error> {
            let text = Option::<String>::deserialize(deserializer)?;
            text.map(|t| Uuid::parse_str(&t).map_err(serde::de::Error::custom)).transpose()
        }
    }
}

fn default_suffix() -> String {
    ".worktrees".into()
}

fn yes() -> bool {
    true
}

/// A project is a root folder that contains one or more git repositories as direct children.
/// Pods live next to each repository in `<repo><worktreesSuffix>/<repo>.<slug>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    #[serde(with = "upper_uuid")]
    pub id: Uuid,
    pub name: String,
    pub root_path: String,
    #[serde(default)]
    pub repos: Vec<RepoConfig>,
    /// Suffix appended to the repository's folder name to get its worktrees folder.
    #[serde(default = "default_suffix")]
    pub worktrees_suffix: String,
    /// Copy git-ignored `.env*` files from the main checkout into new worktrees.
    #[serde(default = "yes")]
    pub copy_env_files: bool,
    /// Run `git fetch origin` before creating a worktree so new branches start from the latest base.
    #[serde(default = "yes")]
    pub fetch_before_create: bool,
    #[serde(default = "crate::time::now")]
    pub created_at: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Project {
    pub fn new(name: &str, root_path: &str) -> Project {
        Project {
            id: Uuid::new_v4(),
            name: name.into(),
            root_path: root_path.into(),
            repos: Vec::new(),
            worktrees_suffix: default_suffix(),
            copy_env_files: true,
            fetch_before_create: true,
            created_at: crate::time::now(),
            extra: Map::new(),
        }
    }

    pub fn root(&self) -> &Path {
        Path::new(&self.root_path)
    }

    pub fn repo_path(&self, repo: &str) -> String {
        path_string(self.root().join(repo))
    }

    pub fn worktrees_dir(&self, repo: &str) -> String {
        path_string(self.root().join(format!("{repo}{}", self.worktrees_suffix)))
    }

    pub fn worktree_path(&self, repo: &str, slug: &str) -> String {
        path_string(Path::new(&self.worktrees_dir(repo)).join(naming::worktree_folder(repo, slug)))
    }

    pub fn default_repos(&self) -> Vec<RepoConfig> {
        self.repos.iter().filter(|r| r.include_by_default).cloned().collect()
    }

    pub fn repo(&self, name: &str) -> Option<&RepoConfig> {
        self.repos.iter().find(|r| r.name == name)
    }

    /// Brings `repos` in line with the git repositories found directly inside the root folder.
    /// Known repositories keep their settings; new ones are added, pre-selected when they
    /// already have a worktrees folder. Repositories that vanished from disk are dropped only
    /// when `prune_missing` is set, so an unreadable root never wipes per-repository settings.
    /// Returns true when the list changed.
    pub fn sync_repos(&mut self, discovered: &[String], prune_missing: bool) -> bool {
        let mut merged: Vec<RepoConfig> =
            if prune_missing { self.repos.iter().filter(|r| discovered.contains(&r.name)).cloned().collect() } else { self.repos.clone() };
        for name in discovered {
            if merged.iter().any(|r| &r.name == name) {
                continue;
            }
            // Repositories that already have a worktrees folder are probably the ones branched most.
            let has_worktrees = Path::new(&self.worktrees_dir(name)).exists();
            merged.push(RepoConfig { include_by_default: has_worktrees, ..RepoConfig::new(name) });
        }
        merged.sort_by(|a, b| compare_names(&a.name, &b.name));
        if merged == self.repos {
            return false;
        }
        self.repos = merged;
        true
    }
}

/// Case-insensitive order, ties broken by the exact text so the order is total.
pub fn compare_names(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b))
}

pub fn path_string(path: PathBuf) -> String {
    path.to_string_lossy().into_owned()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoConfig {
    pub name: String,
    /// Pre-selected when creating a new pod.
    #[serde(default)]
    pub include_by_default: bool,
    /// Branch new pod branches start from. Empty = auto (origin/HEAD, then main/master).
    #[serde(default)]
    pub base_branch: String,
    /// Optional shell command run inside each new worktree (e.g. `npm install`).
    #[serde(default)]
    pub setup_command: String,
    /// Pinned repositories sort to the top of the Repositories view.
    #[serde(default)]
    pub pinned: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl RepoConfig {
    pub fn new(name: &str) -> RepoConfig {
        RepoConfig {
            name: name.into(),
            include_by_default: false,
            base_branch: String::new(),
            setup_command: String::new(),
            pinned: false,
            extra: Map::new(),
        }
    }
}

/// A ticket as the app keeps it. The same shape for Linear and Jira; `tracker` says which, and
/// a ticket saved before Jira arrived is Linear's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueRef {
    pub id: String,
    pub identifier: String,
    pub title: String,
    pub url: String,
    pub branch_name: String,
    pub state_name: String,
    pub state_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_name: Option<String>,
    #[serde(default = "linear")]
    pub tracker: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn linear() -> String {
    "linear".into()
}

/// Persisted metadata for a pod. The pod's members (worktrees) are always derived from disk, so
/// the app stays in step with what `git worktree` says.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PodRecord {
    #[serde(with = "upper_uuid", default = "Uuid::new_v4")]
    pub id: Uuid,
    #[serde(rename = "projectID", with = "upper_uuid")]
    pub project_id: Uuid,
    pub slug: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default)]
    pub issues: Vec<IssueRef>,
    #[serde(default = "crate::time::now")]
    pub created_at: String,
    /// Pinned pods sort to the top of the Pods view.
    #[serde(default)]
    pub pinned: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl PodRecord {
    pub fn new(project_id: Uuid, slug: &str, name: &str, branch: &str, issues: Vec<IssueRef>) -> PodRecord {
        PodRecord {
            id: Uuid::new_v4(),
            project_id,
            slug: slug.into(),
            name: name.into(),
            branch: Some(branch.into()),
            issues,
            created_at: crate::time::now(),
            pinned: false,
            extra: Map::new(),
        }
    }
}

/// The whole state file. Only what the engine works with is typed; the rest (settings, tabs,
/// panes, spaces) rides along in `extra`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PersistedState {
    #[serde(default)]
    pub projects: Vec<Project>,
    #[serde(default)]
    pub pods: Vec<PodRecord>,
    #[serde(rename = "selectedProjectID", with = "upper_uuid::option", default, skip_serializing_if = "Option::is_none")]
    pub selected_project_id: Option<Uuid>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

// MARK: Derived from disk

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub repo_name: String,
    pub path: String,
    pub head: String,
    /// Short branch name, `None` when detached.
    pub branch: Option<String>,
    pub is_main: bool,
    pub is_locked: bool,
    pub is_prunable: bool,
    /// False for a personal space's folder git does not own: nothing of git is asked there.
    pub is_repository: bool,
}

impl Worktree {
    pub fn folder_name(&self) -> String {
        Path::new(&self.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeStatus {
    pub changed_files: u64,
    /// Against the branch's upstream: what is not pushed, and what the remote has that this does not.
    pub ahead: u64,
    pub behind: u64,
    /// Commits on this branch that its base does not have.
    pub commits_on_branch: u64,
    /// The base they were counted against, as git names it ("origin/main").
    pub base: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PodMember {
    pub repo_name: String,
    pub worktree: Worktree,
}

/// A pod = the set of worktrees that share one slug across a project's repositories.
#[derive(Debug, Clone, PartialEq)]
pub struct Pod {
    pub slug: String,
    pub project_id: Uuid,
    pub record: Option<PodRecord>,
    pub members: Vec<PodMember>,
}

impl Pod {
    pub fn name(&self) -> String {
        match self.record.as_ref().map(|r| r.name.trim()) {
            Some(name) if !name.is_empty() => name.to_string(),
            _ => self.slug.clone(),
        }
    }

    pub fn issues(&self) -> &[IssueRef] {
        self.record.as_ref().map(|r| r.issues.as_slice()).unwrap_or(&[])
    }

    pub fn is_pinned(&self) -> bool {
        self.record.as_ref().is_some_and(|r| r.pinned)
    }

    pub fn branch(&self) -> Option<String> {
        self.members.first().and_then(|m| m.worktree.branch.clone()).or_else(|| self.record.as_ref().and_then(|r| r.branch.clone()))
    }

    pub fn is_missing_on_disk(&self) -> bool {
        self.members.is_empty()
    }

    /// When the pod was made: its record's date, else its first folder's creation date, else
    /// the beginning of time (sorted last).
    pub fn created_at(&self) -> String {
        if let Some(record) = &self.record {
            return record.created_at.clone();
        }
        self.members
            .first()
            .and_then(|m| std::fs::metadata(&m.worktree.path).ok())
            .and_then(|meta| meta.created().ok())
            .map(crate::time::format)
            .unwrap_or_else(|| "0001-01-01T00:00:00Z".into())
    }

    pub fn member_paths(&self) -> Vec<String> {
        self.members.iter().map(|m| m.worktree.path.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_state_file_keeps_what_the_engine_does_not_read() {
        let text = json!({
            "mainView": "pods",
            "settings": { "themeID": "ember", "routines": [] },
            "selectedProjectID": "11111111-1111-1111-1111-111111111111",
            "projects": [{
                "copyEnvFiles": true, "createdAt": "2026-09-28T02:41:52Z", "fetchBeforeCreate": true,
                "id": "11111111-1111-1111-1111-111111111111", "name": "Demo", "rootPath": "/p",
                "worktreesSuffix": ".worktrees",
                "repos": [{ "baseBranch": "main", "includeByDefault": true, "name": "web", "pinned": true, "setupCommand": "npm install" }]
            }],
            "pods": [{
                "branch": "demo-1-x", "createdAt": "2026-09-28T02:41:52Z", "id": "22222222-2222-2222-2222-22222222222a",
                "issues": [{ "id": "abc", "identifier": "DEMO-1", "title": "X", "url": "u", "branchName": "demo-1-x",
                             "stateName": "In Progress", "stateType": "started" }],
                "name": "X", "pinned": true, "projectID": "11111111-1111-1111-1111-111111111111", "slug": "demo-1",
                "review": { "number": 7 }
            }]
        });
        let state: PersistedState = serde_json::from_value(text.clone()).unwrap();
        assert_eq!(state.projects[0].repos[0].setup_command, "npm install");
        assert_eq!(state.pods[0].issues[0].tracker, "linear");
        assert_eq!(state.pods[0].extra["review"]["number"], 7);
        let back = serde_json::to_value(&state).unwrap();
        assert_eq!(back["settings"], text["settings"]);
        assert_eq!(back["mainView"], "pods");
        assert_eq!(back["pods"][0]["review"]["number"], 7);
        assert_eq!(back["pods"][0]["id"], "22222222-2222-2222-2222-22222222222A");
        assert_eq!(back["projects"][0], text["projects"][0]);
    }

    #[test]
    fn an_older_record_decodes_with_defaults() {
        let record: PodRecord =
            serde_json::from_value(json!({ "projectID": "11111111-1111-1111-1111-111111111111", "slug": "old" })).unwrap();
        assert_eq!((record.slug.as_str(), record.pinned, record.issues.len()), ("old", false, 0));
        let repo: RepoConfig = serde_json::from_value(json!({ "name": "api" })).unwrap();
        assert_eq!(repo, RepoConfig::new("api"));
    }

    #[test]
    fn sync_repos_keeps_settings_and_prunes_only_when_asked() {
        let mut project = Project::new("Demo", "/nonexistent-root");
        project.repos = vec![RepoConfig { setup_command: "make".into(), ..RepoConfig::new("web") }, RepoConfig::new("gone")];
        assert!(project.sync_repos(&["web".into(), "Api".into()], false));
        assert_eq!(project.repos.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["Api", "gone", "web"]);
        assert_eq!(project.repo("web").unwrap().setup_command, "make");
        assert!(project.sync_repos(&["web".into(), "Api".into()], true));
        assert_eq!(project.repos.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["Api", "web"]);
        assert!(!project.sync_repos(&["web".into(), "Api".into()], true));
    }

    #[test]
    fn paths() {
        let project = Project::new("Demo", "/p");
        assert_eq!(project.repo_path("web"), "/p/web");
        assert_eq!(project.worktrees_dir("web"), "/p/web.worktrees");
        assert_eq!(project.worktree_path("web", "demo-1"), "/p/web.worktrees/web.demo-1");
    }
}

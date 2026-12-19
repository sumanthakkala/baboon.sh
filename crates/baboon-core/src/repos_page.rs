//! The Repositories page's listing: each project's repositories, pinned first, each with its
//! worktrees; and the two things the page does to them — pin a repository, remove a worktree.

use crate::engine::StepStatus;
use crate::models::{Project, RepoConfig, Worktree, WorktreeStatus};
use crate::operations::Log;
use crate::{git, stopping, Engine};
use std::collections::{BTreeSet, HashMap};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub repo: RepoConfig,
    pub worktrees: Vec<Worktree>,
}

/// One project's repositories.
#[derive(Debug, Clone, PartialEq)]
pub struct RepoGroup {
    pub project: Project,
    pub entries: Vec<Entry>,
    /// Dirty worktrees across the project, ignoring the filters.
    pub dirty: usize,
    /// Repositories with no `origin`: made here and never published.
    pub local_only: BTreeSet<String>,
}

impl RepoGroup {
    pub fn repo_count(&self) -> usize {
        self.entries.len()
    }

    pub fn worktree_count(&self) -> usize {
        self.entries.iter().map(|entry| entry.worktrees.len()).sum()
    }
}

pub fn is_dirty(worktree: &Worktree, statuses: &HashMap<String, WorktreeStatus>) -> bool {
    statuses.get(&worktree.path).is_some_and(|status| status.changed_files > 0)
}

/// A project's repositories as the page lists them: pinned first, then the rest, each in the
/// project's own order. A filter hides repositories with nothing left to show; without one, a
/// repository not scanned yet still gets its card.
pub fn entries(all: &[Entry], statuses: &HashMap<String, WorktreeStatus>, dirty_only: bool, search: &str) -> Vec<Entry> {
    let query = search.trim().to_lowercase();
    let filtering = dirty_only || !query.is_empty();
    let ordered = all.iter().filter(|entry| entry.repo.pinned).chain(all.iter().filter(|entry| !entry.repo.pinned));
    let mut out = Vec::new();
    for entry in ordered {
        let name = entry.repo.name.to_lowercase();
        let worktrees: Vec<Worktree> = entry
            .worktrees
            .iter()
            .filter(|worktree| !dirty_only || is_dirty(worktree, statuses))
            .filter(|worktree| {
                query.is_empty()
                    || worktree.folder_name().to_lowercase().contains(&query)
                    || worktree.branch.as_ref().is_some_and(|branch| branch.to_lowercase().contains(&query))
                    || name.contains(&query)
            })
            .cloned()
            .collect();
        if filtering && worktrees.is_empty() {
            continue;
        }
        out.push(Entry { repo: entry.repo.clone(), worktrees });
    }
    out
}

/// The listing per project, in the order given. While a filter is on a project with nothing
/// left drops out; otherwise every project keeps its group, empty or not.
pub fn filtered(groups: &[RepoGroup], statuses: &HashMap<String, WorktreeStatus>, dirty_only: bool, search: &str) -> Vec<RepoGroup> {
    let filtering = dirty_only || !search.trim().is_empty();
    groups
        .iter()
        .filter_map(|group| {
            let listed = entries(&group.entries, statuses, dirty_only, search);
            if filtering && listed.is_empty() {
                return None;
            }
            Some(RepoGroup { entries: listed, ..group.clone() })
        })
        .collect()
}

impl Engine {
    /// Every project in scope with its repositories and their worktrees, unfiltered.
    pub fn repo_groups(&self) -> Vec<RepoGroup> {
        self.projects_in_scope()
            .into_iter()
            .map(|project| {
                let scan = self.scans.get(&project.id);
                let entries: Vec<Entry> = project
                    .repos
                    .iter()
                    .map(|repo| Entry {
                        repo: repo.clone(),
                        worktrees: scan.and_then(|scan| scan.worktrees.get(&repo.name)).cloned().unwrap_or_default(),
                    })
                    .collect();
                let dirty = entries.iter().flat_map(|entry| &entry.worktrees).filter(|worktree| is_dirty(worktree, &self.statuses)).count();
                RepoGroup {
                    project: project.clone(),
                    entries,
                    dirty,
                    local_only: scan.map(|scan| scan.local_only.iter().cloned().collect()).unwrap_or_default(),
                }
            })
            .collect()
    }

    /// Pinned repositories sort to the top of the page.
    pub fn set_repo_pinned(&mut self, project: Uuid, name: &str, pinned: bool) -> bool {
        let Some(repo) = self
            .state
            .projects
            .iter_mut()
            .find(|each| each.id == project)
            .and_then(|each| each.repos.iter_mut().find(|repo| repo.name == name))
        else {
            return false;
        };
        if repo.pinned == pinned {
            return false;
        }
        repo.pinned = pinned;
        self.save_quietly();
        true
    }

    /// The project whose scan lists a worktree, else the one whose root folder holds it.
    pub fn project_of_worktree(&self, path: &str) -> Option<&Project> {
        let listed =
            self.scans.iter().find(|(_, scan)| scan.worktrees.values().flatten().any(|worktree| worktree.path == path)).map(|(id, _)| *id);
        match listed {
            Some(id) => self.state.projects.iter().find(|project| project.id == id),
            None => self.state.projects.iter().find(|project| path.starts_with(&format!("{}/", project.root_path.trim_end_matches('/')))),
        }
    }

    /// The steps `delete_worktree` goes through, by title.
    pub fn delete_worktree_steps(worktree: &Worktree, project: &str) -> Vec<String> {
        vec!["Running here".into(), "Cursor windows".into(), worktree.repo_name.clone(), project.into()]
    }

    /// Removes one worktree: what runs in it stops first, its windows close (`close_windows`
    /// is the caller's, who has the window controller), the folder goes, its branch with it
    /// when asked, and a pod whose last worktree this was is forgotten. The main checkout is
    /// never removed. Abort is honoured at each step; what was done stays done.
    pub fn delete_worktree(
        &mut self,
        worktree: &Worktree,
        delete_branch: bool,
        log: &Log,
        close_windows: &mut dyn FnMut(&str),
    ) -> Result<(), String> {
        if worktree.is_main {
            return Err("The main checkout is the repository itself; it is not removed.".into());
        }
        let project = self.project_of_worktree(&worktree.path).cloned().ok_or("No project holds this worktree.")?;
        // Looked up before the folder goes: its path reads differently once it no longer exists.
        let pod = self.scans.get(&project.id).and_then(|scan| {
            let slug = scan.pod_slug_by_worktree_path.get(&worktree.path)?;
            scan.pods.iter().find(|pod| &pod.slug == slug).cloned()
        });

        if !log.skip_if_cancelled(0) {
            log.step(0, StepStatus::Running);
            let outcome = stopping::stop_running(std::slice::from_ref(&worktree.path));
            for line in &outcome.log {
                log.log(0, line);
            }
            log.step(
                0,
                if outcome.failures.is_empty() {
                    StepStatus::Done
                } else {
                    StepStatus::Failed(format!("{} still running", outcome.failures.len()))
                },
            );
        }
        if !log.skip_if_cancelled(1) {
            log.step(1, StepStatus::Running);
            close_windows(&worktree.path);
            log.step(1, StepStatus::Done);
        }

        let mut result = Ok(());
        let mut removed = false;
        let repo_path = project.repo_path(&worktree.repo_name);
        if !log.skip_if_cancelled(2) {
            log.step(2, StepStatus::Running);
            log.log(2, &format!("git worktree remove --force {}", worktree.path));
            match git::remove_worktree(&repo_path, &worktree.path, true) {
                Ok(()) => {
                    removed = true;
                    log.log(2, &format!("Removed {}", worktree.folder_name()));
                    if let (true, Some(branch)) = (delete_branch, &worktree.branch) {
                        log.log(2, &format!("git branch -D {branch}"));
                        match git::delete_branch(&repo_path, branch) {
                            Ok(()) => log.log(2, &format!("Deleted branch {branch}")),
                            Err(error) => log.log(2, &format!("Branch not deleted: {error}")),
                        }
                    }
                    log.step(2, StepStatus::Done);
                }
                Err(error) => {
                    log.log(2, &error.to_string());
                    log.step(2, StepStatus::Failed(error.to_string()));
                    result = Err(error.to_string());
                }
            }
        }

        log.step(3, StepStatus::Running);
        if let (true, Some(pod)) = (removed, &pod) {
            if pod.members.len() == 1 {
                self.state.pods.retain(|record| !(record.project_id == pod.project_id && record.slug == pod.slug));
                self.save_quietly();
                log.log(3, &format!("Forgot the pod {}: this was its last worktree", pod.name()));
            }
        }
        log.log(3, "Rescanning the project");
        self.refresh_project(project.id);
        log.step(3, StepStatus::Done);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worktree(repo: &str, folder: &str, branch: &str) -> Worktree {
        Worktree {
            repo_name: repo.into(),
            path: format!("/p/{repo}.worktrees/{folder}"),
            head: "abc".into(),
            branch: Some(branch.into()),
            is_main: false,
            is_locked: false,
            is_prunable: false,
            is_repository: true,
        }
    }

    fn repo(name: &str, pinned: bool) -> RepoConfig {
        serde_json::from_value(serde_json::json!({ "name": name, "pinned": pinned })).unwrap()
    }

    fn all() -> Vec<Entry> {
        vec![
            Entry {
                repo: repo("api", false),
                worktrees: vec![worktree("api", "api.fix-login", "feature/fix-login"), worktree("api", "api.billing", "billing")],
            },
            Entry { repo: repo("web", true), worktrees: vec![worktree("web", "web.fix-login", "feature/fix-login")] },
            Entry { repo: repo("docs", false), worktrees: vec![] },
        ]
    }

    fn names(entries: &[Entry]) -> Vec<(&str, usize)> {
        entries.iter().map(|entry| (entry.repo.name.as_str(), entry.worktrees.len())).collect()
    }

    #[test]
    fn pinned_repositories_come_first_and_an_unscanned_one_keeps_its_card() {
        assert_eq!(names(&entries(&all(), &HashMap::new(), false, "")), [("web", 1), ("api", 2), ("docs", 0)]);
    }

    #[test]
    fn a_search_matches_folder_branch_or_repository_and_hides_what_is_left_empty() {
        let none = HashMap::new();
        assert_eq!(names(&entries(&all(), &none, false, "billing")), [("api", 1)]);
        assert_eq!(names(&entries(&all(), &none, false, " FEATURE/ ")), [("web", 1), ("api", 1)]);
        assert_eq!(names(&entries(&all(), &none, false, "web")), [("web", 1)]);
        assert!(entries(&all(), &none, false, "nothing-like-it").is_empty());
    }

    #[test]
    fn dirty_only_keeps_worktrees_with_uncommitted_changes() {
        let statuses =
            HashMap::from([("/p/api.worktrees/api.billing".to_string(), WorktreeStatus { changed_files: 2, ..Default::default() })]);
        assert_eq!(names(&entries(&all(), &statuses, true, "")), [("api", 1)]);
        assert!(is_dirty(&all()[0].worktrees[1], &statuses));
        assert!(!is_dirty(&all()[0].worktrees[0], &statuses));
    }

    #[test]
    fn a_project_with_nothing_left_drops_out_only_while_filtering() {
        let project: Project = serde_json::from_value(serde_json::json!({
            "id": "11111111-1111-1111-1111-111111111111", "name": "Demo", "rootPath": "/p", "createdAt": "2026-12-18T00:00:00Z"
        }))
        .unwrap();
        let groups = vec![RepoGroup { project, entries: all(), dirty: 0, local_only: BTreeSet::new() }];
        assert_eq!(filtered(&groups, &HashMap::new(), false, "").len(), 1);
        assert_eq!((groups[0].repo_count(), groups[0].worktree_count()), (3, 3));
        assert!(filtered(&groups, &HashMap::new(), true, "").is_empty());
    }
}

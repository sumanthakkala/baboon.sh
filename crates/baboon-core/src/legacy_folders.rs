//! Worktree folders named with the bare slug (`web.worktrees/demo-12`, made by hand or by older
//! versions) renamed to `<repo>.<slug>`: two members of a pod that share a folder name cannot be
//! told apart by their windows' titles. `git worktree move` does the moving, so the repository's
//! own record of the worktree goes with the folder.

use crate::engine::{Engine, StepStatus};
use crate::models::{Pod, PodMember};
use crate::naming;
use crate::operations::Log;
use crate::shell;
use std::path::Path;
use uuid::Uuid;

impl Pod {
    /// Members whose folder is not `<repo>.<slug>`.
    pub fn legacy_members(&self) -> Vec<&PodMember> {
        self.members
            .iter()
            .filter(|member| {
                let folder = Path::new(&member.worktree.path).file_name().map(|name| name.to_string_lossy().into_owned());
                folder.as_deref() != Some(naming::worktree_folder(&member.repo_name, &self.slug).as_str())
            })
            .collect()
    }
}

impl Engine {
    /// Moves each `(repository, folder)` of a pod to where the pod's worktree of that
    /// repository belongs, one step each (the log's steps are the repositories in this order,
    /// then one for the rescan). A step that fails says why and the rest go on; Abort stops
    /// before the next. Returns what could not be moved.
    pub fn rename_legacy_folders(&mut self, project_id: Uuid, slug: &str, moves: &[(String, String)], log: &Log) -> Vec<String> {
        let mut problems = Vec::new();
        let project = self.state.projects.iter().find(|project| project.id == project_id).cloned();
        for (index, (repo, from)) in moves.iter().enumerate() {
            if log.skip_if_cancelled(index) {
                continue;
            }
            log.step(index, StepStatus::Running);
            let Some(project) = project.as_ref().filter(|project| project.repos.iter().any(|each| &each.name == repo)) else {
                let problem = format!("{repo} is not one of the project\u{2019}s repositories");
                log.step(index, StepStatus::Failed(problem.clone()));
                problems.push(problem);
                continue;
            };
            let target = project.worktree_path(repo, slug);
            log.log(index, &format!("git worktree move {from} {target}"));
            match shell::git_checked(&["worktree", "move", from, &target], &project.repo_path(repo), 120) {
                Ok(_) => {
                    log.log(index, &format!("→ {target}"));
                    log.step(index, StepStatus::Done);
                }
                Err(error) => {
                    let problem = error.to_string();
                    log.log(index, &problem);
                    log.step(index, StepStatus::Failed(problem.clone()));
                    problems.push(format!("{repo}: {problem}"));
                }
            }
        }
        let last = moves.len();
        log.step(last, StepStatus::Running);
        log.log(last, "Rescanning");
        self.refresh();
        log.step(last, StepStatus::Done);
        problems
    }
}

#[cfg(test)]
mod tests {
    use crate::engine::Engine;
    use crate::operations::{Operations, Progress};
    use crate::shell;
    use serde_json::json;
    use std::path::Path;

    fn git_in(dir: &str, args: &[&str]) -> String {
        let mut all = vec!["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"];
        all.extend_from_slice(args);
        shell::git_checked(&all, dir, 60).unwrap_or_else(|error| panic!("git {args:?}: {error}")).stdout.trim().to_string()
    }

    #[test]
    fn a_folder_named_with_the_bare_slug_is_moved_to_repo_dot_slug_and_the_pod_keeps_it() {
        let root = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("baboon-legacy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (project, home) = (root.join("proj"), root.join("home"));
        std::fs::create_dir_all(project.join("api")).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let repo = project.join("api").to_string_lossy().into_owned();
        git_in(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(Path::new(&repo).join("a.txt"), "one").unwrap();
        git_in(&repo, &["add", "."]);
        git_in(&repo, &["commit", "-q", "-m", "one"]);
        // A worktree made by hand, the old way: the folder is the slug alone.
        let old = project.join("api.worktrees/old-way");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        git_in(&repo, &["worktree", "add", "-q", "-b", "old-way", &old.to_string_lossy()]);
        let id = "11111111-1111-1111-1111-111111111111";
        let state = json!({
            "settings": { "themeID": "ember", "headroom": { "minimumFreeDiskGB": 0 } },
            "selectedProjectID": id,
            "projects": [{ "id": id, "name": "Demo", "rootPath": project, "createdAt": "2026-12-18T00:00:00Z", "worktreesSuffix": ".worktrees",
                "copyEnvFiles": false, "fetchBeforeCreate": false, "repos": [{ "name": "api" }] }],
            "pods": []
        });
        std::fs::write(home.join("state.json"), serde_json::to_vec(&state).unwrap()).unwrap();
        let mut engine = Engine::open(&home).unwrap();
        engine.refresh();
        let project_id = engine.state.projects[0].id;
        let pod = engine.pod("old-way").expect("the folder is a pod by its slug").clone();
        let legacy = pod.legacy_members();
        assert_eq!(legacy.len(), 1);
        let moves = vec![("api".to_string(), legacy[0].worktree.path.clone())];

        let operations = Operations::default();
        let log = operations.begin(Progress::titled("Renaming folders", "Folders renamed", "old-way", &["api", "Projects"]), true, false);
        let problems = engine.rename_legacy_folders(project_id, "old-way", &moves, &log);
        log.finish();
        assert!(problems.is_empty(), "{problems:?}");
        let pod = engine.pod("old-way").expect("still a pod").clone();
        assert!(pod.legacy_members().is_empty());
        assert!(pod.members[0].worktree.path.ends_with("api.worktrees/api.old-way"), "{}", pod.members[0].worktree.path);
        assert!(!old.exists());
        let done = operations.list().into_iter().next().unwrap();
        assert!(done.is_finished && !done.has_failures(), "{:?}", done.steps);

        // A repository the project does not have fails its own step and says so; the rescan
        // still runs.
        let log = operations.begin(Progress::titled("Renaming folders", "Folders renamed", "x", &["ghost", "Projects"]), true, false);
        let problems = engine.rename_legacy_folders(project_id, "x", &[("ghost".into(), "/nowhere".into())], &log);
        assert_eq!(problems.len(), 1);
        let _ = std::fs::remove_dir_all(root);
    }
}

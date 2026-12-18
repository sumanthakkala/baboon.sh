//! A worktree's branch, as the app follows it. A pod's worktree *is* its branch — the pod was
//! made for one ticket, one branch across its repositories — and the app never offers to switch
//! it: an agent that wants another branch makes a sibling worktree, and switching under a
//! working agent would confuse both. What the app does is *follow*: when something checks a
//! branch out in a worktree, everything that names the branch says so; when a worktree has been
//! left on another branch, with a clean tree and no session at work, one action brings it back
//! to the pod's own.

use crate::engine::Engine;
use crate::models::{Pod, Worktree};
use crate::sessions::Session;
use crate::{git, shell};
use std::collections::{HashMap, HashSet};

/// The names in each worktrees folder, as last looked at.
#[derive(Debug, Default)]
pub struct WorktreeFolders {
    known: HashMap<String, HashSet<String>>,
    last_check: Option<f64>,
}

impl Engine {
    /// Re-reads a worktree's branch after its repository changed (HEAD, refs), and tells the
    /// scan. True when it changed: the pull requests are worth looking up again.
    pub fn refresh_branch(&mut self, path: &str) -> bool {
        let Some(branch) = git::current_branch(path) else { return false };
        self.update_worktree_branch(path, Some(branch).filter(|b| b != "HEAD"))
    }

    /// Writes a worktree's branch into every place the scan keeps a copy of it. True when it changed.
    pub fn update_worktree_branch(&mut self, path: &str, branch: Option<String>) -> bool {
        let mut changed = false;
        for scan in self.scans.values_mut() {
            let listed = scan.worktrees.values_mut().flatten();
            let members = scan.pods.iter_mut().flat_map(|pod| pod.members.iter_mut().map(|m| &mut m.worktree));
            for worktree in listed.chain(members).filter(|w| w.path == path && w.branch != branch) {
                worktree.branch = branch.clone();
                changed = true;
            }
        }
        changed
    }

    /// The pod a worktree is a member of, in whichever project.
    pub fn pod_of_worktree(&self, path: &str) -> Option<&Pod> {
        self.scans.values().flat_map(|scan| &scan.pods).find(|pod| pod.members.iter().any(|m| m.worktree.path == path))
    }

    /// The branch the pod was made for, when a worktree is not on it.
    pub fn pod_branch_away(&self, worktree: &Worktree) -> Option<String> {
        let branch = self.pod_of_worktree(&worktree.path)?.record.as_ref()?.branch.clone().filter(|b| !b.is_empty())?;
        (worktree.branch.as_deref() != Some(branch.as_str())).then_some(branch)
    }

    /// Whether coming back to the pod's branch is safe right now: nothing uncommitted, and no
    /// agent at work in the worktree.
    pub fn can_return_to_pod_branch(&self, worktree: &Worktree, sessions: &[Session]) -> bool {
        self.pod_branch_away(worktree).is_some()
            && self.status(&worktree.path).is_some_and(|s| s.changed_files == 0)
            && !sessions.iter().any(|s| s.state.is_live())
    }

    /// Checks the pod's branch out again in a worktree that was left on another. Nothing is
    /// done, and nothing is said, when it is not safe; git's refusal is the error.
    pub fn return_to_pod_branch(&mut self, worktree: &Worktree, sessions: &[Session]) -> Result<bool, String> {
        let Some(branch) = self.pod_branch_away(worktree).filter(|_| self.can_return_to_pod_branch(worktree, sessions)) else {
            return Ok(false);
        };
        let done = shell::git_checked(&["checkout", &branch], &worktree.path, 60).map(|_| ()).map_err(|e| e.to_string());
        self.refresh_branch(&worktree.path);
        if let Some(status) = git::status(&worktree.path) {
            self.statuses.insert(worktree.path.clone(), status);
        }
        done.map(|()| true)
    }

    /// The pods of the worktrees a worktree's sessions made, other than its own pod.
    /// `spinoffs` is what the spinoff scanner found: for each worktree, the worktrees made from it.
    pub fn spinoff_pods(&self, worktree: &Worktree, spinoffs: &HashMap<String, Vec<String>>) -> Vec<Pod> {
        let own = self.pod_of_worktree(&worktree.path).map(|p| p.slug.as_str());
        let mut out: Vec<Pod> = Vec::new();
        for created in spinoffs.get(&worktree.path).into_iter().flatten() {
            let Some(pod) = self.pod_of_worktree(created) else { continue };
            if Some(pod.slug.as_str()) != own && !out.iter().any(|p| p.slug == pod.slug) {
                out.push(pod.clone());
            }
        }
        out
    }

    /// A worktree folder that appeared or went since the last look — an agent made a sibling
    /// worktree for a branch of its own, or removed one — means the projects are worth scanning
    /// again, so the new pod shows without a Refresh. Looked at every ten seconds at most; a
    /// handful of directory listings. The first look only remembers.
    pub fn notice_new_worktrees(&self, folders: &mut WorktreeFolders, now: f64) -> bool {
        if folders.last_check.is_some_and(|last| now - last < 10.0) {
            return false;
        }
        folders.last_check = Some(now);
        let directories: HashSet<String> =
            self.state.projects.iter().flat_map(|p| p.repos.iter().map(|r| p.worktrees_dir(&r.name))).collect();
        let found: HashMap<String, HashSet<String>> = directories
            .into_iter()
            .map(|directory| {
                let names = std::fs::read_dir(&directory)
                    .map(|entries| {
                        entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with('.')).collect()
                    })
                    .unwrap_or_default();
                (directory, names)
            })
            .collect();
        let changed = found.iter().any(|(directory, names)| folders.known.get(directory).is_some_and(|known| known != names));
        folders.known = found;
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::PodRequest;
    use serde_json::json;
    use std::path::Path;

    fn git_in(dir: &str, args: &[&str]) -> String {
        let mut all = vec!["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"];
        all.extend_from_slice(args);
        shell::git_checked(&all, dir, 60).unwrap_or_else(|error| panic!("git {args:?}: {error}")).stdout.trim().to_string()
    }

    #[test]
    fn a_worktree_left_on_another_branch_is_followed_and_brought_back_when_safe() {
        let root = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("baboon-branches-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (project, home) = (root.join("proj"), root.join("home"));
        std::fs::create_dir_all(project.join("api")).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let repo = project.join("api").to_string_lossy().into_owned();
        git_in(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(Path::new(&repo).join("a.txt"), "one").unwrap();
        git_in(&repo, &["add", "."]);
        git_in(&repo, &["commit", "-q", "-m", "one"]);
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
        let mut folders = WorktreeFolders::default();
        assert!(!engine.notice_new_worktrees(&mut folders, 100.0), "the first look only remembers");

        let repos = engine.state.projects[0].repos.clone();
        let request = PodRequest {
            name: "Task".into(),
            slug: "task".into(),
            branch: "task".into(),
            repos: repos.clone(),
            issues: vec![],
            base_branch: String::new(),
        };
        let steps = engine.create_pod(engine.state.projects[0].id, &request);
        assert!(steps.iter().all(|s| !s.is_failed()), "{steps:?}");
        assert!(!engine.notice_new_worktrees(&mut folders, 105.0), "not looked at twice in ten seconds");
        assert!(engine.notice_new_worktrees(&mut folders, 111.0), "a new worktree folder is noticed");
        assert!(!engine.notice_new_worktrees(&mut folders, 122.0));

        let worktree = |engine: &Engine| engine.pod("task").unwrap().members[0].worktree.clone();
        let path = worktree(&engine).path;
        assert_eq!(engine.pod_of_worktree(&path).map(|p| p.slug.as_str()), Some("task"));
        assert_eq!(engine.pod_branch_away(&worktree(&engine)), None);
        assert!(!engine.refresh_branch(&path), "nothing moved");

        // Something checks another branch out there: the scan follows.
        git_in(&path, &["checkout", "-q", "-b", "side"]);
        assert!(engine.refresh_branch(&path));
        assert_eq!(worktree(&engine).branch.as_deref(), Some("side"));
        assert_eq!(engine.scan().unwrap().worktrees["api"].iter().find(|w| w.path == path).unwrap().branch.as_deref(), Some("side"));
        assert_eq!(engine.pod_branch_away(&worktree(&engine)).as_deref(), Some("task"));

        // Uncommitted work: not brought back, and nothing is touched.
        std::fs::write(Path::new(&path).join("a.txt"), "local").unwrap();
        engine.statuses.insert(path.clone(), git::status(&path).unwrap());
        assert!(!engine.can_return_to_pod_branch(&worktree(&engine), &[]));
        assert_eq!(engine.return_to_pod_branch(&worktree(&engine), &[]), Ok(false));
        assert_eq!(git_in(&path, &["branch", "--show-current"]), "side");

        // Clean again: back on the pod's branch.
        git_in(&path, &["checkout", "-q", "--", "a.txt"]);
        engine.statuses.insert(path.clone(), git::status(&path).unwrap());
        assert!(engine.can_return_to_pod_branch(&worktree(&engine), &[]));
        assert_eq!(engine.return_to_pod_branch(&worktree(&engine), &[]), Ok(true));
        assert_eq!(git_in(&path, &["branch", "--show-current"]), "task");
        assert_eq!(worktree(&engine).branch.as_deref(), Some("task"));

        // Detached: no branch at all.
        git_in(&path, &["checkout", "-q", "--detach"]);
        assert!(engine.refresh_branch(&path));
        assert_eq!(worktree(&engine).branch, None);

        // Worktrees an agent made from this one: their pods, never its own, each once.
        let other = PodRequest {
            name: "Other".into(),
            slug: "other".into(),
            branch: "other".into(),
            repos,
            issues: vec![],
            base_branch: String::new(),
        };
        engine.create_pod(engine.state.projects[0].id, &other);
        let made = engine.pod("other").unwrap().members[0].worktree.path.clone();
        let spinoffs = HashMap::from([(path.clone(), vec![made.clone(), path.clone(), made, "/nowhere".to_string()])]);
        let pods = engine.spinoff_pods(&worktree(&engine), &spinoffs);
        assert_eq!(pods.iter().map(|p| p.slug.as_str()).collect::<Vec<_>>(), ["other"]);
        let _ = std::fs::remove_dir_all(&root);
    }
}

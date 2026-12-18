//! Putting a pull request's head on disk for a review, and keeping it there as the author
//! pushes.
//!
//! The head is fetched into a remote-tracking ref of its own: `origin/<branch>` for a branch
//! on this repository, `origin/pr/<number>` for a fork's (GitHub's `refs/pull/<n>/head`). A
//! review worktree checks out a local branch of the same name — the pull request's own branch
//! name when it is on origin, so everything that maps a branch to its pull request finds it.
//!
//! Only a worktree made for the review is ever moved: fast-forward when the author added
//! commits, and a hard reset to the new head when they rewrote the branch — and either only
//! when the worktree has nothing uncommitted. Somebody's own worktree is used as it is.

use crate::shell::{git, git_checked, ShellError};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Plan {
    pub number: u64,
    /// The pull request's branch name.
    pub head_ref: String,
    pub is_cross_repository: bool,
}

impl Plan {
    /// Where the head is fetched to.
    pub fn remote_ref(&self) -> String {
        if self.is_cross_repository {
            format!("refs/remotes/origin/pr/{}", self.number)
        } else {
            format!("refs/remotes/origin/{}", self.head_ref)
        }
    }

    /// What is fetched from origin.
    pub fn source_ref(&self) -> String {
        if self.is_cross_repository {
            format!("refs/pull/{}/head", self.number)
        } else {
            format!("refs/heads/{}", self.head_ref)
        }
    }

    /// The local branch a review worktree checks out.
    pub fn local_branch(&self) -> String {
        if self.is_cross_repository {
            format!("pr/{}", self.number)
        } else {
            self.head_ref.clone()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Created,
    FastForwarded,
    Reset,
    UpToDate,
}

/// Why a checkout was not made or not moved, in words for the person reviewing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure(pub String);

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Failure {}

impl From<ShellError> for Failure {
    fn from(error: ShellError) -> Failure {
        Failure(error.to_string())
    }
}

fn succeeded(args: &[&str], cwd: &str, timeout: u64) -> Option<String> {
    git(args, cwd, timeout).ok().filter(|r| r.ok()).map(|r| r.stdout.trim().to_string())
}

/// `git fetch origin +<source>:<remote-ref>`. Answers where the ref pointed before, when it
/// existed: what a rewritten branch used to be, so `update` can tell the author's old commits
/// from anybody's own.
pub fn fetch(plan: &Plan, repo_path: &str) -> Result<Option<String>, Failure> {
    let before = succeeded(&["rev-parse", "--verify", "--quiet", &plan.remote_ref()], repo_path, 30);
    git_checked(&["fetch", "origin", "--quiet", &format!("+{}:{}", plan.source_ref(), plan.remote_ref())], repo_path, 180)?;
    Ok(before.filter(|sha| !sha.is_empty()))
}

/// A new worktree at `path` on the review branch, at the fetched head.
pub fn create(plan: &Plan, repo_path: &str, path: &str) -> Result<(), Failure> {
    if let Some(parent) = Path::new(path).parent() {
        std::fs::create_dir_all(parent).map_err(|error| Failure(error.to_string()))?;
    }
    let local = plan.local_branch();
    if succeeded(&["rev-parse", "--verify", "--quiet", &format!("refs/heads/{local}")], repo_path, 30).is_some() {
        // Left behind by an earlier review pod: check it out, then bring it to the head.
        git_checked(&["worktree", "add", path, &local], repo_path, 300)?;
        update(plan, path, None)?;
    } else if plan.is_cross_repository {
        git_checked(&["worktree", "add", "-b", &local, path, &plan.remote_ref()], repo_path, 300)?;
    } else {
        git_checked(&["worktree", "add", "--track", "-b", &local, path, &format!("origin/{}", plan.head_ref)], repo_path, 300)?;
    }
    Ok(())
}

/// Brings a review worktree to the fetched head. `previous_head` is where the head was before
/// this fetch (see `fetch`).
pub fn update(plan: &Plan, worktree_path: &str, previous_head: Option<&str>) -> Result<Outcome, Failure> {
    let status = git_checked(&["status", "--porcelain"], worktree_path, 60)?;
    let head = git_checked(&["rev-parse", "HEAD"], worktree_path, 30)?.stdout.trim().to_string();
    let target = git_checked(&["rev-parse", &plan.remote_ref()], worktree_path, 30)?.stdout.trim().to_string();
    if head == target {
        return Ok(Outcome::UpToDate);
    }
    if !status.stdout.trim().is_empty() {
        return Err(Failure("The worktree has uncommitted changes, so it was not moved to the pull request's new head. Commit, stash or discard them and review again.".into()));
    }
    if succeeded(&["merge", "--ff-only", "--quiet", &plan.remote_ref()], worktree_path, 120).is_some() {
        return Ok(Outcome::FastForwarded);
    }
    // The author rewrote the branch (a rebase, a force-push). The worktree exists for the
    // review and its tree is clean; it is moved only if nothing on it is somebody's own
    // commit — HEAD is what the pull request's head used to be, or is on a remote already.
    if !is_published(&head, previous_head, worktree_path) {
        return Err(Failure(
            "The branch was rewritten on GitHub, and this worktree has commits of its own that are not on it. It was left as it is.".into(),
        ));
    }
    git_checked(&["reset", "--hard", "--quiet", &plan.remote_ref()], worktree_path, 120)?;
    Ok(Outcome::Reset)
}

fn is_published(commit: &str, previous_head: Option<&str>, cwd: &str) -> bool {
    if previous_head.is_some_and(|previous| succeeded(&["merge-base", "--is-ancestor", commit, previous], cwd, 30).is_some()) {
        return true;
    }
    succeeded(&["for-each-ref", "--count=1", "--contains", commit, "refs/remotes"], cwd, 60).is_some_and(|out| !out.is_empty())
}

/// Whether `path` has uncommitted changes, for a message rather than a decision.
pub fn is_dirty(path: &str) -> bool {
    succeeded(&["status", "--porcelain"], path, 60).is_some_and(|out| !out.is_empty())
}

/// A pod slug for reviewing `number` in `repo_name`: one pod per pull request, named so two
/// repositories' pull requests with the same number never share one.
pub fn pod_slug(repo_name: &str, number: u64) -> String {
    let clean: String = repo_name.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    format!("review-{}-{number}", clean.trim_matches('-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An "origin" with the pull request's branch, and a clone of it that the review worktree
    /// hangs off.
    struct Fixture {
        root: std::path::PathBuf,
    }

    impl Fixture {
        fn new(name: &str) -> Fixture {
            let root = std::env::temp_dir().join(format!("baboon-review-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let fixture = Fixture { root };
            std::fs::create_dir_all(fixture.origin()).unwrap();
            let origin = fixture.origin();
            fixture.git(&["init", "-q", "-b", "main"], &origin);
            fixture.commit("README.md", "hi", &origin);
            fixture.git(&["checkout", "-q", "-b", "feature"], &origin);
            fixture.commit("a.txt", "one", &origin);
            fixture.git(&["checkout", "-q", "main"], &origin);
            fixture.git(&["clone", "-q", &origin, &fixture.clone()], &fixture.root.to_string_lossy());
            fixture
        }

        fn at(&self, name: &str) -> String {
            self.root.join(name).to_string_lossy().into_owned()
        }

        fn origin(&self) -> String {
            self.at("origin")
        }

        fn clone(&self) -> String {
            self.at("clone")
        }

        fn worktree(&self) -> String {
            self.at("clone.worktrees/clone.review-clone-7")
        }

        fn git(&self, args: &[&str], dir: &str) -> String {
            let mut all = vec!["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"];
            all.extend_from_slice(args);
            git_checked(&all, dir, 60).unwrap_or_else(|error| panic!("git {args:?}: {error}")).stdout.trim().to_string()
        }

        fn commit(&self, file: &str, text: &str, dir: &str) {
            std::fs::write(Path::new(dir).join(file), text).unwrap();
            self.git(&["add", "."], dir);
            self.git(&["commit", "-q", "-m", file], dir);
        }

        fn head(&self, reference: &str, dir: &str) -> String {
            self.git(&["rev-parse", reference], dir)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn plan() -> Plan {
        Plan { number: 7, head_ref: "feature".into(), is_cross_repository: false }
    }

    #[test]
    fn creates_then_follows_new_commits_and_a_rewrite() {
        let f = Fixture::new("follow");
        let (origin, clone, worktree) = (f.origin(), f.clone(), f.worktree());
        assert_eq!(fetch(&plan(), &clone).unwrap(), Some(f.head("feature", &origin)), "the clone already had the branch");
        create(&plan(), &clone, &worktree).unwrap();
        assert_eq!(f.git(&["branch", "--show-current"], &worktree), "feature", "the pull request's own branch name");
        assert_eq!(f.head("HEAD", &worktree), f.head("feature", &origin));
        assert_eq!(f.git(&["rev-parse", "--abbrev-ref", "@{upstream}"], &worktree), "origin/feature");
        assert!(!is_dirty(&worktree));

        // The author pushes another commit.
        f.git(&["checkout", "-q", "feature"], &origin);
        f.commit("b.txt", "two", &origin);
        let previous = fetch(&plan(), &clone).unwrap();
        assert_eq!(update(&plan(), &worktree, previous.as_deref()), Ok(Outcome::FastForwarded));
        assert_eq!(f.head("HEAD", &worktree), f.head("feature", &origin));
        assert_eq!(update(&plan(), &worktree, previous.as_deref()), Ok(Outcome::UpToDate));

        // …then rewrites it.
        f.git(&["commit", "-q", "--amend", "-m", "rewritten"], &origin);
        let previous = fetch(&plan(), &clone).unwrap();
        assert!(previous.is_some());
        assert_eq!(update(&plan(), &worktree, previous.as_deref()), Ok(Outcome::Reset));
        assert_eq!(f.head("HEAD", &worktree), f.head("feature", &origin));

        // A branch an earlier review pod left behind is checked out and brought to the head.
        f.git(&["worktree", "remove", "--force", &worktree], &clone);
        f.commit("c.txt", "three", &origin);
        fetch(&plan(), &clone).unwrap();
        create(&plan(), &clone, &worktree).unwrap();
        assert_eq!(f.head("HEAD", &worktree), f.head("feature", &origin));
    }

    #[test]
    fn never_moves_uncommitted_work_or_commits_of_its_own() {
        let f = Fixture::new("keep");
        let (origin, clone, worktree) = (f.origin(), f.clone(), f.worktree());
        fetch(&plan(), &clone).unwrap();
        create(&plan(), &clone, &worktree).unwrap();
        f.git(&["checkout", "-q", "feature"], &origin);
        f.commit("b.txt", "two", &origin);

        // Uncommitted: left where it is.
        std::fs::write(Path::new(&worktree).join("a.txt"), "local").unwrap();
        assert!(is_dirty(&worktree));
        let previous = fetch(&plan(), &clone).unwrap();
        let before = f.head("HEAD", &worktree);
        let refused = update(&plan(), &worktree, previous.as_deref()).unwrap_err();
        assert!(refused.0.starts_with("The worktree has uncommitted changes"), "{refused}");
        assert_eq!(f.head("HEAD", &worktree), before);
        f.git(&["checkout", "--", "a.txt"], &worktree);

        // A commit of its own, then the author rewrites the branch: kept.
        f.commit("mine.txt", "reviewer's", &worktree);
        let mine = f.head("HEAD", &worktree);
        f.git(&["commit", "-q", "--amend", "-m", "rewritten"], &origin);
        let previous = fetch(&plan(), &clone).unwrap();
        let refused = update(&plan(), &worktree, previous.as_deref()).unwrap_err();
        assert!(refused.0.starts_with("The branch was rewritten on GitHub"), "{refused}");
        assert_eq!(f.head("HEAD", &worktree), mine);
    }

    #[test]
    fn a_forks_pull_request_is_checked_out_from_its_pull_ref() {
        let f = Fixture::new("fork");
        let (origin, clone, worktree) = (f.origin(), f.clone(), f.worktree());
        let fork_head = f.head("feature", &origin);
        f.git(&["update-ref", "refs/pull/7/head", &fork_head], &origin);
        let fork = Plan { number: 7, head_ref: "main".into(), is_cross_repository: true };
        assert_eq!(fetch(&fork, &clone).unwrap(), None, "nothing was there before the first fetch");
        create(&fork, &clone, &worktree).unwrap();
        assert_eq!(f.git(&["branch", "--show-current"], &worktree), "pr/7", "never the fork's branch name, which can be anything");
        assert_eq!(f.head("HEAD", &worktree), fork_head);
        assert!(fetch(&Plan { number: 99, ..fork }, &clone).is_err(), "a pull request origin does not have");
    }

    #[test]
    fn the_pod_slug_keeps_repositories_apart() {
        assert_eq!(pod_slug("acme-api", 42), "review-acme-api-42");
        assert_eq!(pod_slug(".My Repo_", 7), "review-my-repo-7");
        assert_ne!(pod_slug("api", 7), pod_slug("web", 7));
    }
}

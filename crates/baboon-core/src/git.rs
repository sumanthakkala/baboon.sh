//! A thin wrapper over the git command line for worktree management.

use crate::canonical_path;
use crate::models::{compare_names, Worktree, WorktreeStatus};
use crate::shell::{self, ShellError, ShellResult};
use std::path::Path;

pub fn list_worktrees(repo_path: &str, repo_name: &str) -> Result<Vec<Worktree>, ShellError> {
    let r = shell::git_checked(&["worktree", "list", "--porcelain"], repo_path, 30)?;
    Ok(parse_worktree_list(&r.stdout, repo_name))
}

/// `origin`'s URL, `None` when the repository has no such remote.
pub fn remote_url(repo_path: &str) -> Option<String> {
    let r = shell::git(&["remote", "get-url", "origin"], repo_path, 20).ok()?;
    let url = r.stdout.trim();
    (r.ok() && !url.is_empty()).then(|| url.to_string())
}

pub fn parse_worktree_list(text: &str, repo_name: &str) -> Vec<Worktree> {
    #[derive(Default)]
    struct Entry {
        path: Option<String>,
        head: String,
        branch: Option<String>,
        locked: bool,
        prunable: bool,
        bare: bool,
    }
    fn flush(entry: &mut Entry, result: &mut Vec<Worktree>, repo_name: &str) {
        let done = std::mem::take(entry);
        if let (Some(path), false) = (done.path, done.bare) {
            result.push(Worktree {
                repo_name: repo_name.to_string(),
                path,
                head: done.head,
                branch: done.branch,
                is_main: result.is_empty(),
                is_locked: done.locked,
                is_prunable: done.prunable,
                is_repository: true,
            });
        }
    }

    let mut result = Vec::new();
    let mut entry = Entry::default();
    for line in text.split('\n') {
        if line.is_empty() {
            flush(&mut entry, &mut result, repo_name);
        } else if let Some(path) = line.strip_prefix("worktree ") {
            if entry.path.is_some() {
                flush(&mut entry, &mut result, repo_name);
            }
            entry.path = Some(path.to_string());
        } else if let Some(head) = line.strip_prefix("HEAD ") {
            entry.head = head.to_string();
        } else if let Some(reference) = line.strip_prefix("branch ") {
            entry.branch = Some(reference.strip_prefix("refs/heads/").unwrap_or(reference).to_string());
        } else if line == "detached" {
            entry.branch = None;
        } else if line == "bare" {
            entry.bare = true;
        } else if line.starts_with("locked") {
            entry.locked = true;
        } else if line.starts_with("prunable") {
            entry.prunable = true;
        }
    }
    flush(&mut entry, &mut result, repo_name);
    result
}

fn verified(repo_path: &str, reference: &str) -> bool {
    shell::git(&["rev-parse", "--verify", "--quiet", reference], repo_path, 20).map(|r| r.ok()).unwrap_or(false)
}

pub fn local_branch_exists(repo_path: &str, branch: &str) -> bool {
    verified(repo_path, &format!("refs/heads/{branch}"))
}

pub fn remote_branch_exists(repo_path: &str, branch: &str) -> bool {
    verified(repo_path, &format!("refs/remotes/origin/{branch}"))
}

/// Resolves the start point for new branches.
/// Preference: configured base -> origin/HEAD -> origin/main, master, develop -> the same
/// locally -> HEAD.
pub fn resolve_base(repo_path: &str, configured: &str) -> String {
    let configured = configured.trim();
    if !configured.is_empty() {
        if configured.contains('/') {
            return configured.to_string();
        }
        if remote_branch_exists(repo_path, configured) {
            return format!("origin/{configured}");
        }
        return configured.to_string();
    }
    if let Ok(r) = shell::git(&["symbolic-ref", "-q", "--short", "refs/remotes/origin/HEAD"], repo_path, 20) {
        if r.ok() && !r.stdout.trim().is_empty() {
            return r.stdout.trim().to_string(); // e.g. "origin/main"
        }
    }
    const CANDIDATES: [&str; 3] = ["main", "master", "develop"];
    if let Some(found) = CANDIDATES.iter().find(|c| remote_branch_exists(repo_path, c)) {
        return format!("origin/{found}");
    }
    if let Some(found) = CANDIDATES.iter().find(|c| local_branch_exists(repo_path, c)) {
        return found.to_string();
    }
    "HEAD".to_string()
}

pub fn fetch(repo_path: &str) -> Option<ShellResult> {
    shell::git(&["fetch", "origin", "--prune", "--quiet"], repo_path, 90).ok()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddOutcome {
    CreatedBranch { from: String },
    UsedLocalBranch,
    TrackedRemoteBranch,
    AlreadyExists,
}

/// Adds a worktree at `path` for `branch`, creating the branch from `base` when needed.
pub fn add_worktree(repo_path: &str, path: &str, branch: &str, base: &str) -> Result<AddOutcome, ShellError> {
    if Path::new(path).exists() {
        // Already there (maybe made by hand): make sure git knows about it.
        let wanted = canonical_path(path);
        if list_worktrees(repo_path, "")?.iter().any(|w| canonical_path(&w.path) == wanted) {
            return Ok(AddOutcome::AlreadyExists);
        }
        return Err(ShellError {
            command: "worktree add".into(),
            result: ShellResult {
                exit_code: 1,
                stderr: format!("{path} already exists but is not a registered worktree"),
                ..Default::default()
            },
        });
    }
    if let Some(parent) = Path::new(path).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if local_branch_exists(repo_path, branch) {
        shell::git_checked(&["worktree", "add", path, branch], repo_path, 300)?;
        return Ok(AddOutcome::UsedLocalBranch);
    }
    if remote_branch_exists(repo_path, branch) {
        let upstream = format!("origin/{branch}");
        shell::git_checked(&["worktree", "add", "--track", "-b", branch, path, &upstream], repo_path, 300)?;
        return Ok(AddOutcome::TrackedRemoteBranch);
    }
    shell::git_checked(&["worktree", "add", "--no-track", "-b", branch, path, base], repo_path, 300)?;
    Ok(AddOutcome::CreatedBranch { from: base.to_string() })
}

pub fn remove_worktree(repo_path: &str, path: &str, force: bool) -> Result<(), ShellError> {
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(path);
    let command = "git worktree remove".to_string();
    let result = shell::git(&args, repo_path, 120).map_err(|e| ShellError {
        command: command.clone(),
        result: ShellResult { exit_code: -1, stderr: e.to_string(), ..Default::default() },
    })?;
    if result.ok() {
        return Ok(());
    }
    // If the folder is already gone, just prune the stale registration.
    if !Path::new(path).exists() {
        shell::git_checked(&["worktree", "prune"], repo_path, 60)?;
        return Ok(());
    }
    Err(ShellError { command, result })
}

pub fn delete_branch(repo_path: &str, branch: &str) -> Result<(), ShellError> {
    shell::git_checked(&["branch", "-D", branch], repo_path, 30).map(|_| ())
}

pub fn status(worktree_path: &str) -> Option<WorktreeStatus> {
    let r = shell::git(&["status", "--porcelain=v2", "--branch"], worktree_path, 30).ok()?;
    if !r.ok() {
        return None;
    }
    let mut status = parse_status(&r.stdout);
    if let Some((base, count)) = commits_beyond_base(worktree_path) {
        status.base = Some(base);
        status.commits_on_branch = count;
    }
    Some(status)
}

/// Commits on this worktree's HEAD that its base branch does not have: the work done here that
/// main has never seen.
pub fn commits_beyond_base(worktree_path: &str) -> Option<(String, u64)> {
    let base = resolve_base(worktree_path, "");
    if base == "HEAD" {
        return None;
    }
    let r = shell::git(&["rev-list", "--count", &format!("{base}..HEAD")], worktree_path, 30).ok()?;
    if !r.ok() {
        return None;
    }
    Some((base, r.stdout.trim().parse().ok()?))
}

pub fn parse_status(text: &str) -> WorktreeStatus {
    let mut status = WorktreeStatus::default();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("# branch.ab ") {
            // "# branch.ab +1 -2"
            let mut parts = rest.split(' ');
            status.ahead = parts.next().and_then(|p| p.get(1..)).and_then(|n| n.parse().ok()).unwrap_or(0);
            status.behind = parts.next().and_then(|p| p.get(1..)).and_then(|n| n.parse().ok()).unwrap_or(0);
        } else if !line.starts_with('#') && !line.is_empty() {
            status.changed_files += 1;
        }
    }
    status
}

/// Git-ignored `.env*` files in the repository's root (the ones that never make it into a
/// fresh worktree), sorted.
pub fn ignored_env_files(repo_path: &str) -> Vec<String> {
    let Ok(items) = std::fs::read_dir(repo_path) else { return Vec::new() };
    let mut ignored: Vec<String> = items
        .flatten()
        .filter(|item| item.path().is_file())
        .map(|item| item.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".env"))
        .filter(|name| shell::git(&["check-ignore", "-q", name], repo_path, 20).map(|r| r.ok()).unwrap_or(false))
        .collect();
    ignored.sort();
    ignored
}

/// Copies ignored env files into a worktree without overwriting existing ones. Returns the
/// names copied.
pub fn copy_env_files(repo_path: &str, worktree_path: &str) -> Vec<String> {
    let mut copied = Vec::new();
    for name in ignored_env_files(repo_path) {
        let destination = Path::new(worktree_path).join(&name);
        if destination.exists() {
            continue;
        }
        if std::fs::copy(Path::new(repo_path).join(&name), destination).is_ok() {
            copied.push(name);
        }
    }
    copied
}

/// `git init` in `path` (created if missing) on `branch`. Refuses a folder that is already a
/// repository; an existing folder that is not one is fine.
pub fn init_repository(path: &str, branch: &str) -> Result<(), String> {
    if is_git_repo(Path::new(path)) {
        return Err(format!("{path} is already a git repository."));
    }
    std::fs::create_dir_all(path).map_err(|e| e.to_string())?;
    // `-b` needs git 2.28; older gits get the same result by pointing HEAD at the branch.
    if shell::git(&["init", "-q", "-b", branch], path, 30).map(|r| r.ok()).unwrap_or(false) {
        return Ok(());
    }
    shell::git_checked(&["init", "-q"], path, 30).map_err(|e| e.to_string())?;
    shell::git_checked(&["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")], path, 30).map_err(|e| e.to_string())?;
    Ok(())
}

/// Stages everything and commits it. `allow_empty` makes the commit even with nothing staged:
/// a new repository's first commit, so a pod always has something to branch from.
pub fn commit_all(repo_path: &str, message: &str, allow_empty: bool) -> Result<(), ShellError> {
    shell::git_checked(&["add", "-A"], repo_path, 60)?;
    let mut args = vec!["commit", "-q"];
    if allow_empty {
        args.push("--allow-empty");
    }
    args.extend(["-m", message]);
    shell::git_checked(&args, repo_path, 60).map(|_| ())
}

/// Whether the repository has at least one commit.
pub fn has_commits(repo_path: &str) -> bool {
    shell::git(&["rev-parse", "--verify", "-q", "HEAD"], repo_path, 20).map(|r| r.ok()).unwrap_or(false)
}

/// The branch checked out, or `HEAD` when detached.
pub fn current_branch(repo_path: &str) -> Option<String> {
    shell::git(&["rev-parse", "--abbrev-ref", "HEAD"], repo_path, 20).ok().map(|r| r.stdout.trim().to_string()).filter(|b| !b.is_empty())
}

/// `git clone <url> <path>`, from the folder above. Credentials come from the user's setup
/// (ssh-agent, the keychain helper, `gh`'s helper); a prompt is never shown.
pub fn clone(url: &str, path: &str) -> Result<(), ShellError> {
    let parent = Path::new(path).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
    let _ = std::fs::create_dir_all(&parent);
    shell::git_checked(&["clone", "--quiet", url, path], &parent, 3600).map(|_| ())
}

pub fn add_remote(repo_path: &str, url: &str) -> Result<(), ShellError> {
    shell::git_checked(&["remote", "add", "origin", url], repo_path, 20).map(|_| ())
}

/// `git push -u origin <branch>`.
pub fn push(repo_path: &str, branch: &str) -> Result<(), ShellError> {
    shell::git_checked(&["push", "-q", "-u", "origin", branch], repo_path, 180).map(|_| ())
}

/// Points `origin/HEAD` at `branch`: what a pod's base is resolved from.
pub fn set_remote_head(repo_path: &str, branch: &str) -> Result<(), ShellError> {
    shell::git_checked(&["remote", "set-head", "origin", branch], repo_path, 20).map(|_| ())
}

/// The user's `init.defaultBranch` (their global git configuration), else `main`.
pub fn default_branch_name() -> String {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
    shell::git(&["config", "--global", "init.defaultBranch"], &home, 10)
        .ok()
        .filter(|r| r.ok() && !r.stdout.trim().is_empty())
        .map(|r| r.stdout.trim().to_string())
        .unwrap_or_else(|| "main".into())
}

pub fn is_git_repo(path: &Path) -> bool {
    path.join(".git").exists()
}

/// Direct children of `root` that are git repositories (worktree folders are excluded).
/// `None` when the root cannot be read at all.
pub fn discover_repos(root: &Path, worktrees_suffix: &str) -> Option<Vec<String>> {
    let items = std::fs::read_dir(root).ok()?;
    let mut names: Vec<String> = items
        .flatten()
        .filter(|item| item.path().is_dir())
        .map(|item| item.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with('.') && !name.ends_with(worktrees_suffix))
        // A `.git` *directory* means a primary checkout; a `.git` file means a linked worktree.
        .filter(|name| root.join(name).join(".git").is_dir())
        .collect();
    names.sort_by(|a, b| compare_names(a, b));
    Some(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_worktree_list() {
        let text = "worktree /p/web\nHEAD 1111\nbranch refs/heads/main\n\n\
                    worktree /p/web.worktrees/web.demo-1\nHEAD 2222\nbranch refs/heads/demo-1-fix\nlocked reason\n\n\
                    worktree /p/web.worktrees/rca\nHEAD 3333\ndetached\nprunable gitdir file points to non-existent location\n";
        let list = parse_worktree_list(text, "web");
        assert_eq!(list.len(), 3);
        assert!(list[0].is_main && list[0].branch.as_deref() == Some("main"));
        assert!(!list[1].is_main && list[1].is_locked && list[1].branch.as_deref() == Some("demo-1-fix"));
        assert!(list[2].branch.is_none() && list[2].is_prunable);
        assert_eq!(list[1].folder_name(), "web.demo-1");
    }

    /// A repository of its own in the temporary folder, removed when the test is over.
    struct Fixture(std::path::PathBuf);

    impl Fixture {
        fn new(name: &str) -> Fixture {
            let folder = std::env::temp_dir().join(format!("baboon-git-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();
            let fixture = Fixture(folder);
            fixture.git(&["init", "-q", "-b", "main"]);
            fixture.git(&["config", "user.email", "test@example.com"]);
            fixture.git(&["config", "user.name", "Test"]);
            fixture.git(&["config", "commit.gpgsign", "false"]);
            fixture
        }

        fn path(&self) -> &str {
            self.0.to_str().unwrap()
        }

        fn git(&self, arguments: &[&str]) {
            let done = std::process::Command::new("git").args(arguments).current_dir(&self.0).output().unwrap();
            assert!(done.status.success(), "git {arguments:?}: {}", String::from_utf8_lossy(&done.stderr));
        }

        fn commit(&self, message: &str) {
            self.git(&["commit", "-q", "--allow-empty", "-m", message]);
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_branch_counts_the_commits_its_base_has_never_seen() {
        let repo = Fixture::new("counts");
        repo.commit("first");
        repo.commit("second");
        // On the base itself there is nothing beyond it.
        assert_eq!(commits_beyond_base(repo.path()), Some(("main".to_string(), 0)));
        repo.git(&["checkout", "-q", "-b", "feature"]);
        assert_eq!(commits_beyond_base(repo.path()), Some(("main".to_string(), 0)), "a fresh branch has done no work");
        repo.commit("work");
        repo.commit("more work");
        assert_eq!(commits_beyond_base(repo.path()), Some(("main".to_string(), 2)));
        // The base moving on does not add to the branch's own work.
        repo.git(&["checkout", "-q", "main"]);
        repo.commit("third");
        repo.git(&["checkout", "-q", "feature"]);
        assert_eq!(commits_beyond_base(repo.path()), Some(("main".to_string(), 2)));
        assert_eq!(status(repo.path()).map(|status| (status.base, status.commits_on_branch)), Some((Some("main".to_string()), 2)));
    }

    #[test]
    fn a_repository_with_no_base_to_measure_from_counts_nothing() {
        let repo = Fixture::new("nobase");
        repo.git(&["checkout", "-q", "-b", "trunk"]);
        repo.commit("first");
        assert_eq!(commits_beyond_base(repo.path()), None);
        assert_eq!(status(repo.path()).map(|status| (status.base, status.commits_on_branch)), Some((None, 0)));
    }

    #[test]
    fn a_bare_repository_is_not_a_worktree() {
        let text = "worktree /p/bare.git\nbare\n\nworktree /p/wt\nHEAD 1\nbranch refs/heads/x\n";
        let list = parse_worktree_list(text, "r");
        assert_eq!(list.len(), 1);
        assert!(list[0].is_main, "the first one that is a checkout is the main one");
    }

    #[test]
    fn parses_status() {
        let text = "# branch.oid abc\n# branch.head x\n# branch.upstream origin/x\n# branch.ab +3 -2\n1 .M N... a\n? new.txt\n";
        let s = parse_status(text);
        assert_eq!((s.changed_files, s.ahead, s.behind), (2, 3, 2));
        assert_eq!(parse_status("# branch.oid abc\n# branch.head x\n"), WorktreeStatus::default());
    }
}

//! The Git service end to end against real repositories in a temporary folder: discovery, a pod
//! made across two repositories, a second add of the same worktree, the scan, a record whose
//! worktrees are gone, the status of a tree whose only extra file is ignored, and the delete.

use baboon_core::git::{self, AddOutcome};
use baboon_core::models::{PodRecord, Project, RepoConfig};
use baboon_core::scan;
use std::path::Path;
use std::process::Command;

fn run_git(dir: &Path, args: &[&str]) {
    let done = Command::new("git")
        .args(["-c", "user.name=Ada Lovelace", "-c", "user.email=ada@example.invalid", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(done.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&done.stderr));
}

/// A repository on `main` with one commit that ignores `.env.local` and has one beside it.
fn make_repo(root: &Path, name: &str) {
    let repo = root.join(name);
    std::fs::create_dir_all(&repo).unwrap();
    run_git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("README.md"), format!("# {name}\n")).unwrap();
    std::fs::write(repo.join(".gitignore"), ".env.local\n").unwrap();
    run_git(&repo, &["add", "-A"]);
    run_git(&repo, &["commit", "-q", "-m", "first"]);
    std::fs::write(repo.join(".env.local"), "SECRET=stand-in\n").unwrap();
}

#[test]
fn discover_create_scan_and_delete() {
    let root = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("baboon-gitservice-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    make_repo(&root, "beta");
    make_repo(&root, "alpha");
    // Not repositories: a plain folder, a hidden one, and the worktrees folder.
    std::fs::create_dir_all(root.join("notes")).unwrap();
    std::fs::create_dir_all(root.join(".cache")).unwrap();
    std::fs::create_dir_all(root.join("alpha.worktrees")).unwrap();

    let repos = git::discover_repos(&root, ".worktrees").unwrap();
    assert_eq!(repos, ["alpha", "beta"]);

    let mut project = Project::new("T", root.to_str().unwrap());
    project.repos = repos.iter().map(|name| RepoConfig { include_by_default: true, ..RepoConfig::new(name) }).collect();
    project.fetch_before_create = false;

    // A pod across both repositories, each from its base, each given the ignored env file.
    for repo in &project.repos {
        let (repo_path, path) = (project.repo_path(&repo.name), project.worktree_path(&repo.name, "demo-1"));
        let base = git::resolve_base(&repo_path, "");
        assert_eq!(base, "main");
        assert_eq!(
            git::add_worktree(&repo_path, &path, "me/demo-1-thing", &base).unwrap(),
            AddOutcome::CreatedBranch { from: "main".into() }
        );
        assert_eq!(git::copy_env_files(&repo_path, &path), [".env.local"]);
    }
    // The same worktree asked for again is already there: nothing is made, nothing fails.
    let alpha = project.repos[0].name.clone();
    let again = git::add_worktree(&project.repo_path(&alpha), &project.worktree_path(&alpha, "demo-1"), "me/demo-1-thing", "main").unwrap();
    assert_eq!(again, AddOutcome::AlreadyExists);

    // The scan groups the worktrees by slug.
    let found = scan::scan(&project, &[]);
    assert!(found.errors.is_empty(), "{}", found.errors.join("\n"));
    assert_eq!(found.pods.len(), 1);
    let pod = &found.pods[0];
    assert_eq!(pod.slug, "demo-1");
    assert_eq!(pod.members.iter().map(|member| member.repo_name.as_str()).collect::<Vec<_>>(), ["alpha", "beta"]);
    assert_eq!(pod.branch().as_deref(), Some("me/demo-1-thing"));
    assert_eq!(found.worktrees["alpha"].len(), 2, "the main checkout and the pod's");

    // A record whose worktrees are not there shows as missing on disk.
    let ghost = PodRecord::new(project.id, "ghost", "Ghost", "me/ghost", Vec::new());
    let with_ghost = scan::scan(&project, &[ghost]);
    assert_eq!(with_ghost.pods.len(), 2);
    assert!(with_ghost.pods.iter().any(|pod| pod.slug == "ghost" && pod.is_missing_on_disk()));

    // The copied env file is ignored, so the tree is clean.
    let status = git::status(&project.worktree_path(&alpha, "demo-1")).unwrap();
    assert_eq!(status.changed_files, 0, ".env.local is ignored, so the tree is clean");

    // Removed (forced, for the ignored file) with its branch: no pod is left, nor its folder.
    for repo in &project.repos {
        let repo_path = project.repo_path(&repo.name);
        git::remove_worktree(&repo_path, &project.worktree_path(&repo.name, "demo-1"), true).unwrap();
        git::delete_branch(&repo_path, "me/demo-1-thing").unwrap();
    }
    assert!(scan::scan(&project, &[]).pods.is_empty());
    assert!(!Path::new(&project.worktree_path(&alpha, "demo-1")).exists());
    let _ = std::fs::remove_dir_all(&root);
}

//! A repository's setup command runs in each new worktree, through the login shell.
//!
//! Alone in its own test binary: the login shell is `$SHELL`, and `$HOME` says whose profile it
//! reads, so both are set for this process only — `/bin/sh` and a disposable home — and the
//! user's own shell and profile are never started.

use baboon_core::Engine;
use serde_json::json;
use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(["-c", "user.name=Ada Lovelace", "-c", "user.email=ada@example.invalid", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

#[test]
fn a_repositorys_setup_command_runs_in_each_new_worktree() {
    let base = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("baboon-setup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (root, home) = (base.join("proj"), base.join("home"));
    std::fs::create_dir_all(&home).unwrap();
    // SAFETY: the only test in this binary, before any thread of its own is started.
    unsafe {
        std::env::set_var("SHELL", "/bin/sh");
        std::env::set_var("HOME", &home);
    }
    let api = root.join("api");
    std::fs::create_dir_all(&api).unwrap();
    git(&api, &["init", "-q", "-b", "main"]);
    std::fs::write(api.join("README.md"), "# api\n").unwrap();
    git(&api, &["add", "-A"]);
    git(&api, &["commit", "-q", "-m", "first"]);
    let state = json!({
        "settings": { "headroom": { "minimumFreeDiskGB": 0 } },
        "selectedProjectID": "11111111-1111-1111-1111-111111111111",
        "projects": [{
            "id": "11111111-1111-1111-1111-111111111111", "name": "Demo", "rootPath": root, "createdAt": "2026-12-18T00:00:00Z",
            "fetchBeforeCreate": false, "worktreesSuffix": ".worktrees",
            "repos": [{ "name": "api", "includeByDefault": true, "setupCommand": "echo setup-ran > setup.log" }]
        }],
        "pods": []
    });
    std::fs::write(home.join("state.json"), serde_json::to_vec(&state).unwrap()).unwrap();
    let mut engine = Engine::open(&home).unwrap();
    engine.refresh();
    let mut api_server = baboon_server::api::Api::new(engine);
    let made = api_server.call_tool("create_pod", json!({ "name": "demo-1" }).as_object().unwrap()).unwrap();
    assert_eq!(made["failed"], false, "{made}");
    let worktree = root.join("api.worktrees/api.demo-1");
    assert_eq!(std::fs::read_to_string(worktree.join("setup.log")).unwrap().trim(), "setup-ran");
    // The step that made the worktree: its log names the folder.
    let step = |made: &serde_json::Value| {
        let steps = made["steps"].as_array().unwrap();
        let made_here = |step: &&serde_json::Value| {
            step["log"].as_array().is_some_and(|log| log.iter().any(|line| line.as_str().is_some_and(|line| line.starts_with('→'))))
        };
        steps.iter().find(made_here).cloned().unwrap()
    };
    let log: Vec<String> = step(&made)["log"].as_array().unwrap().iter().filter_map(|line| line.as_str().map(String::from)).collect();
    assert!(log.iter().any(|line| line == "$ echo setup-ran > setup.log"), "{log:?}");

    // A command that fails says so on its step, and the worktree it ran in stays.
    let mut state: serde_json::Value = serde_json::from_slice(&std::fs::read(home.join("state.json")).unwrap()).unwrap();
    state["projects"][0]["repos"][0]["setupCommand"] = json!("exit 3");
    std::fs::write(home.join("state.json"), serde_json::to_vec(&state).unwrap()).unwrap();
    let mut engine = Engine::open(&home).unwrap();
    engine.refresh();
    let mut api_server = baboon_server::api::Api::new(engine);
    let made = api_server.call_tool("create_pod", json!({ "name": "demo-2" }).as_object().unwrap()).unwrap();
    assert!(step(&made).to_string().contains("exited with 3"), "{made}");
    assert!(root.join("api.worktrees/api.demo-2/README.md").is_file());
    let _ = std::fs::remove_dir_all(&base);
}

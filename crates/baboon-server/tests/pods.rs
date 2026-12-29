//! The API end to end against disposable git repositories: what an agent asks, and what is on
//! disk afterwards. Nothing here touches a real project or the real data folder.

use baboon_core::Engine;
use baboon_server::api::Api;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Hosted terminals that run `cat` in a bare shell: a command that would have been an agent's
/// is only recorded on the terminal, never run, and no profile of the user's is read.
fn bare_shells() -> baboon_core::hosting::Hosting {
    baboon_core::hosting::Hosting::starting(|terminal| {
        let mut env = baboon_core::hosted::environment(std::iter::empty());
        env.insert("PATH".into(), "/usr/bin:/bin".into());
        terminal.start_with("/bin/sh", &["-c".into(), "printf 'up\\n'; cat".into()], env)
    })
}

struct Fixture {
    root: PathBuf,
    home: PathBuf,
    api: Api,
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(status.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&status.stderr));
}

fn make_repo(root: &Path, name: &str) {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("README.md"), format!("# {name}\n")).unwrap();
    std::fs::write(dir.join(".gitignore"), ".env\n").unwrap();
    std::fs::write(dir.join(".env"), "SECRET=1\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "first"]);
}

/// An API over the state in `home`, refreshed, reading agents' logs from `home` alone.
fn open_api(home: &Path) -> Api {
    let mut engine = Engine::open(home).unwrap();
    engine.refresh();
    // The agents' logs are read from the disposable home, never the real one.
    let mut scanner = baboon_core::sessions::Scanner::new(home.to_path_buf(), Some(home.join("session-ties.json")));
    scanner.claude_config = None;
    scanner.codex_home = None;
    scanner.crush_global = home.join(".local/share/crush");
    let mut api = Api::with_scanner(engine, scanner);
    api.hosting = bare_shells();
    api
}

impl Fixture {
    /// A project "Demo" with repositories `api` and `web`, both pre-selected for new pods.
    fn new(label: &str) -> Fixture {
        let base = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("baboon-api-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, home) = (base.join("proj"), base.join("home"));
        std::fs::create_dir_all(&home).unwrap();
        make_repo(&root, "api");
        make_repo(&root, "web");
        let state = json!({
            // A test must not depend on this disk being roomy.
            "settings": { "themeID": "ember", "headroom": { "minimumFreeDiskGB": 0 } },
            "selectedProjectID": "11111111-1111-1111-1111-111111111111",
            "projects": [{
                "id": "11111111-1111-1111-1111-111111111111", "name": "Demo", "rootPath": root, "createdAt": "2026-12-18T00:00:00Z",
                "copyEnvFiles": true, "fetchBeforeCreate": false, "worktreesSuffix": ".worktrees",
                "repos": [{ "name": "api", "includeByDefault": true }, { "name": "web", "includeByDefault": true }]
            }],
            "pods": []
        });
        std::fs::write(home.join("state.json"), serde_json::to_vec(&state).unwrap()).unwrap();
        let api = open_api(&home);
        Fixture { root, home, api }
    }

    /// The API opened again from what is saved, as a relaunch would.
    fn reopen(&mut self) {
        self.api = open_api(&self.home);
    }

    fn call(&mut self, tool: &str, args: Value) -> Result<Value, String> {
        self.api.call_tool(tool, args.as_object().unwrap_or(&Map::new()))
    }

    fn saved(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.home.join("state.json")).unwrap()).unwrap()
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(base) = self.root.parent() {
            let _ = std::fs::remove_dir_all(base);
        }
    }
}

#[test]
fn a_pod_is_a_worktree_per_repository_on_one_branch() {
    let mut f = Fixture::new("create");
    let made = f.call("create_pod", json!({ "name": "Fix the login flow" })).unwrap();
    assert_eq!(made["failed"], false, "{made}");
    assert_eq!(made["pod"]["slug"], "fix-the-login-flow");
    assert_eq!(made["pod"]["branch"], "fix-the-login-flow");
    assert_eq!(made["steps"][0]["repo"], "api");
    assert_eq!(made["steps"][1]["log"][0], "Created branch fix-the-login-flow from main");
    assert_eq!(made["steps"][1]["log"][2], "Copied .env", "git-ignored env files follow into the worktree");
    for repo in ["api", "web"] {
        let worktree = f.path(&format!("{repo}.worktrees/{repo}.fix-the-login-flow"));
        assert!(worktree.join("README.md").is_file());
        assert!(worktree.join(".env").is_file());
    }
    // The record is saved, and what the engine does not read is still in the file.
    let saved = f.saved();
    assert_eq!(saved["pods"][0]["slug"], "fix-the-login-flow");
    assert_eq!(saved["pods"][0]["name"], "Fix the login flow");
    assert_eq!(saved["settings"]["themeID"], "ember");

    // Found by slug whatever the case; changes show after a refresh.
    std::fs::write(f.path("web.worktrees/web.fix-the-login-flow/new.txt"), "x").unwrap();
    f.call("refresh", json!({})).unwrap();
    let pod = f.call("get_pod", json!({ "pod": " FIX-THE-LOGIN-FLOW " })).unwrap();
    assert_eq!(pod["worktrees"][1]["changedFiles"], 1);
    assert_eq!(pod["worktrees"][0]["changedFiles"], 0);
    assert_eq!(pod["worktrees"][0]["base"], "main");
}

#[test]
fn a_ticket_names_the_pod_and_a_repository_can_join_later() {
    let mut f = Fixture::new("ticket");
    let made = f.call("create_pod", json!({ "ticket": "DEMO-77", "repos": ["web"] })).unwrap();
    assert_eq!((made["pod"]["slug"].as_str(), made["pod"]["name"].as_str()), (Some("demo-77"), Some("DEMO-77")));
    assert_eq!(made["warnings"][0], "no ticket tracker (Linear, Jira) is connected; used the identifier as slug and branch");
    assert_eq!(made["pod"]["worktrees"].as_array().unwrap().len(), 1);

    let joined = f.call("add_repo_to_pod", json!({ "pod": "demo-77", "repo": "api" })).unwrap();
    let repos: Vec<&str> = joined["pod"]["worktrees"].as_array().unwrap().iter().map(|w| w["repo"].as_str().unwrap()).collect();
    assert_eq!(repos, ["api", "web"], "members come in the project's repository order");
    assert_eq!(f.saved()["pods"].as_array().unwrap().len(), 1, "joining a pod makes no second record");

    assert_eq!(f.call("create_pod", json!({ "ticket": "not a ticket" })).unwrap_err(), "ticket must look like DEMO-123 or PROJ-42");
    assert_eq!(f.call("create_pod", json!({})).unwrap_err(), "pass ticket (e.g. DEMO-50) or name");
    assert_eq!(
        f.call("create_pod", json!({ "name": "x", "repos": ["nope"] })).unwrap_err(),
        "unknown repository nope; project has: api, web"
    );
}

#[test]
fn deleting_a_pod_removes_its_folders_and_only_then_forgets_it() {
    let mut f = Fixture::new("delete");
    f.call("create_pod", json!({ "name": "Gone soon" })).unwrap();
    f.call("create_pod", json!({ "name": "Stays" })).unwrap();
    // Uncommitted work does not stop a delete: the choice was made by asking for it.
    std::fs::write(f.path("api.worktrees/api.gone-soon/scratch.txt"), "x").unwrap();

    let gone = f.call("delete_pod", json!({ "pod": "gone-soon", "delete_branches": true, "stop_running": false })).unwrap();
    assert_eq!(gone["deleted"], "gone-soon");
    assert_eq!(gone["worktrees"].as_array().unwrap().len(), 2);
    assert!(!f.path("api.worktrees/api.gone-soon").exists());
    assert!(f.path("api.worktrees/api.stays").is_dir(), "another pod's folders are left alone");
    let branches = Command::new("git").args(["branch", "--list"]).current_dir(f.path("api")).output().unwrap();
    let branches = String::from_utf8_lossy(&branches.stdout).into_owned();
    assert!(!branches.contains("gone-soon") && branches.contains("stays"), "{branches}");
    let slugs: Vec<String> = f.saved()["pods"].as_array().unwrap().iter().map(|p| p["slug"].as_str().unwrap().to_string()).collect();
    assert_eq!(slugs, ["stays"]);

    assert_eq!(f.call("delete_pod", json!({ "pod": "gone-soon" })).unwrap_err(), "no pod matching gone-soon");
    // Asked to take the pods this one's agents made, with no session saying it made any.
    f.call("create_pod", json!({ "name": "Lonely", "repos": ["api"] })).unwrap();
    let lonely = f.call("delete_pod", json!({ "pod": "lonely", "delete_nested_pods": true, "stop_running": false })).unwrap();
    assert!(lonely.get("nested_pods").is_none());
    assert!(f.path("api.worktrees/api.stays").is_dir());

    // The transcripts an agent wrote in a pod's folders go with it when asked, and only then;
    // what Claude keeps beside them that is not a session's stays.
    let log_of = |f: &Fixture, slug: &str, id: &str| {
        let worktree = f.path(&format!("api.worktrees/api.{slug}")).to_string_lossy().into_owned();
        let folder = f
            .home
            .join(".claude/projects")
            .join(baboon_core::sessions::claude_project_folder(&baboon_core::sessions::canonical(&worktree)));
        std::fs::create_dir_all(folder.join("memory")).unwrap();
        let log = folder.join(format!("{id}.jsonl"));
        std::fs::write(
            &log,
            format!(r#"{{"type":"user","cwd":"{worktree}","timestamp":"2026-09-28T02:41:52Z","message":{{"content":"work"}}}}"#) + "\n",
        )
        .unwrap();
        log
    };
    f.call("create_pod", json!({ "name": "Kept logs", "repos": ["api"] })).unwrap();
    let kept = log_of(&f, "kept-logs", "0a0a0a0a-0000-4000-8000-000000000001");
    let taken = log_of(&f, "stays", "0a0a0a0a-0000-4000-8000-000000000002");
    f.call("delete_pod", json!({ "pod": "kept-logs", "stop_running": false })).unwrap();
    assert!(kept.exists(), "not asked for, the history stays");
    f.call("delete_pod", json!({ "pod": "stays", "delete_sessions": true, "stop_running": false })).unwrap();
    assert!(!f.path("api.worktrees/api.stays").exists() && !taken.exists());
    assert!(taken.with_file_name("memory").is_dir() && kept.exists());
}

#[test]
fn a_pod_none_of_whose_worktrees_was_made_leaves_nothing_behind() {
    let mut f = Fixture::new("unborn");
    // A repository with no commit has nothing to branch from.
    let empty = f.path("empty");
    std::fs::create_dir_all(&empty).unwrap();
    git(&empty, &["init", "-q", "-b", "main"]);
    f.call("refresh", json!({})).unwrap();

    let error = f.call("create_pod", json!({ "name": "Nothing", "repos": ["empty"] })).unwrap_err();
    assert!(error.contains("empty has no commits yet"), "{error}");
    assert_eq!(f.saved()["pods"], json!([]), "there are no pods with no members");
    assert!(!f.path("empty.worktrees").exists());

    // With a repository that can be branched, the pod is made and the other one says why not.
    let mixed = f.call("create_pod", json!({ "name": "Half", "repos": ["empty", "web"] })).unwrap();
    assert_eq!(mixed["failed"], true);
    assert_eq!((mixed["steps"][0]["status"].as_str(), mixed["steps"][1]["status"].as_str()), (Some("failed"), Some("done")));
    assert_eq!(mixed["pod"]["worktrees"].as_array().unwrap().len(), 1);
}

#[test]
fn no_worktree_is_made_into_a_disk_short_of_the_room_kept_free() {
    let mut f = Fixture::new("room");
    // More than any disk has.
    f.api.engine.state.extra["settings"]["headroom"]["minimumFreeDiskGB"] = json!(1_000_000);
    let error = f.call("create_pod", json!({ "name": "Tight" })).unwrap_err();
    assert!(error.contains("Not made: only ") && error.contains("Settings → Headroom keeps 1000000 GB free."), "{error}");
    assert_eq!(f.saved()["pods"], json!([]));
    assert!(!f.path("api.worktrees").exists());

    // A read of the Mac a test hands in is the one used.
    f.api.engine.state.extra["settings"]["headroom"]["minimumFreeDiskGB"] = json!(10);
    f.api.engine.room =
        Some(baboon_core::headroom::Headroom { pressure: baboon_core::headroom::Pressure::Normal, free_disk: Some(2_000_000_000) });
    let error = f.call("create_pod", json!({ "name": "Tight" })).unwrap_err();
    assert!(error.contains("only 2 GB is free on disk"), "{error}");
    f.api.engine.room =
        Some(baboon_core::headroom::Headroom { pressure: baboon_core::headroom::Pressure::Critical, free_disk: Some(64 << 30) });
    assert_eq!(f.call("create_pod", json!({ "name": "Roomy" })).unwrap()["failed"], false, "memory alone never holds a worktree");
}

#[test]
fn a_new_repository_ends_in_a_pod() {
    let mut f = Fixture::new("repo");
    let made = f.call("create_repo", json!({ "name": "My Service!", "template": "agent-ready", "description": "Does things" })).unwrap();
    assert_eq!((made["repo"].as_str(), made["created"].as_bool(), made["failed"].as_bool()), (Some("My-Service"), Some(true), Some(false)));
    assert_eq!(made["warnings"][0], "the name was sanitized to My-Service");
    assert_eq!(made["pod"]["slug"], "first-steps");
    let repo = f.path("My-Service");
    assert_eq!(std::fs::read_to_string(repo.join("README.md")).unwrap(), "# My-Service\n\nDoes things\n");
    assert_eq!(std::fs::read_to_string(repo.join("CLAUDE.md")).unwrap(), "@AGENTS.md\n");
    assert!(f.path("My-Service.worktrees/My-Service.first-steps/AGENTS.md").is_file());
    let names: Vec<String> =
        f.saved()["projects"][0]["repos"].as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(names, ["api", "My-Service", "web"], "it joins the project, in name order");

    // An empty template still makes a commit: a pod branches from one.
    let bare = f.call("create_repo", json!({ "name": "bare", "template": "empty", "no_pod": true })).unwrap();
    assert_eq!((bare["pod"].is_null(), bare["failed"].as_bool()), (true, Some(false)));
    let log = Command::new("git").args(["log", "--oneline"]).current_dir(f.path("bare")).output().unwrap();
    assert!(String::from_utf8_lossy(&log.stdout).contains("Initial commit"));

    assert_eq!(f.call("create_repo", json!({ "name": "web" })).unwrap_err(), "Demo already has a repository called web.");
    assert_eq!(
        f.call("create_repo", json!({ "name": "x", "owner": "someone" })).unwrap_err(),
        "GitHub: Sign in to GitHub: run `gh auth login`, or paste a token with read access to the repositories in Settings → GitHub.",
        "with no sign-in nothing is made, here or there"
    );
    assert!(!f.path("x").exists());

    // A folder taken over keeps its own files.
    let taken = f.path("taken");
    std::fs::create_dir_all(&taken).unwrap();
    std::fs::write(taken.join("README.md"), "mine\n").unwrap();
    assert!(f.call("create_repo", json!({ "name": "taken" })).unwrap_err().ends_with("exists and is not empty."));
    let adopted = f.call("create_repo", json!({ "name": "taken", "adopt_existing_files": true, "no_pod": true })).unwrap();
    assert_eq!(adopted["failed"], false);
    assert_eq!(std::fs::read_to_string(taken.join("README.md")).unwrap(), "mine\n");
}

#[test]
fn a_repository_cloned_by_hand_joins_on_refresh_and_a_hand_made_worktree_is_a_pod() {
    let mut f = Fixture::new("refresh");
    make_repo(&f.root, "later");
    std::fs::create_dir_all(f.path("web.worktrees")).unwrap();
    // The bare-slug folder name older versions and people use.
    git(&f.path("web"), &["worktree", "add", "-q", "-b", "by-hand", f.path("web.worktrees/by-hand").to_str().unwrap()]);

    let answer = f.call("refresh", json!({})).unwrap();
    assert_eq!(answer, json!({ "pods": 1, "project": "Demo" }));
    let projects = f.call("list_projects", json!({})).unwrap();
    let names: Vec<&str> = projects[0]["repos"].as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["api", "later", "web"]);
    let pod = f.call("get_pod", json!({ "pod": "by-hand" })).unwrap();
    assert_eq!((pod["name"].as_str(), pod["branch"].as_str()), (Some("By Hand"), Some("by-hand")));
}

#[test]
fn window_tools_need_the_desktop_and_unknown_tools_are_unknown() {
    let mut f = Fixture::new("tools");
    assert_eq!(f.call("open_pod", json!({ "pod": "x" })).unwrap_err(), "no pod matching x");
    // A server that was not handed the desktop touches no window: it says so instead.
    assert_eq!(f.api.handle("windows.list", &Map::new()).unwrap_err(), "this server does not drive Cursor's windows");
    f.call("create_pod", json!({ "name": "Windows", "repos": ["web"] })).unwrap();
    for tool in ["open_pod", "minimize_pod", "restore_pod", "close_pod"] {
        assert_eq!(f.call(tool, json!({ "pod": "windows" })).unwrap_err(), "this server does not drive Cursor's windows");
    }
    let ask = |f: &mut Fixture, params: Value| f.api.handle("terminal.open", params.as_object().unwrap()).unwrap_err();
    assert_eq!(ask(&mut f, json!({})), "terminal.open needs a pod or paths");
    assert_eq!(ask(&mut f, json!({ "pod": "nope" })), "no pod matching nope");
    assert_eq!(
        ask(&mut f, json!({ "pod": "windows" })),
        "No default terminal is set; pass app (e.g. Ghostty) or choose one in Settings → Opening & Windows."
    );
    // The one terminal every Mac has.
    #[cfg(target_os = "macos")]
    assert_eq!(ask(&mut f, json!({ "pod": "windows", "app": "terminal" })), "this server does not drive Cursor's windows");
    let made = f.call("create_pod", json!({ "name": "Opened", "repos": ["web"], "open": true })).unwrap();
    assert_eq!(
        made["warnings"],
        json!(["not opened in Cursor: this server does not drive Cursor's windows"]),
        "the pod is made all the same"
    );
    assert_eq!(made["pod"]["windows"], json!({ "open": 0, "minimized": 0 }));
    assert_eq!(f.call("nope", json!({})).unwrap_err(), "unknown tool: nope");
    let tools = f.api.handle("mcp.tools", &Map::new()).unwrap();
    let names: Vec<&str> = tools.as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names.len(), 18);
    assert!(names.windows(2).all(|pair| pair[0] < pair[1]), "listed in name order");
    assert_eq!(f.api.handle("nope", &Map::new()).unwrap_err(), "unknown method: nope");
    assert_eq!(f.call("list_pods", json!({ "project": "Other" })).unwrap_err(), "unknown project Other; projects: Demo");
}

#[test]
fn pods_are_listed_newest_first_even_when_made_in_the_same_second() {
    let mut f = Fixture::new("order");
    for name in ["Zeta", "Alpha", "Mid"] {
        f.call("create_pod", json!({ "name": name, "repos": ["web"] })).unwrap();
    }
    let pods = f.call("list_pods", json!({})).unwrap();
    let slugs: Vec<&str> = pods.as_array().unwrap().iter().map(|p| p["slug"].as_str().unwrap()).collect();
    assert_eq!(slugs, ["mid", "alpha", "zeta"]);
}

#[test]
fn a_scheduled_routine_starts_its_agent_in_a_hosted_terminal_once() {
    let mut f = Fixture::new("routine");
    let places = baboon_core::skills::Places::at(&f.home);
    assert!(f.api.check_routines(0, &places).is_empty(), "no schedules, nothing looked at");
    let mut routine = baboon_core::routines::Routine::new("Sweep", "11111111-1111-1111-1111-111111111111".parse().unwrap());
    routine.agent = "codex".into();
    routine.invocation = "$sweep".into();
    routine.schedule.enabled = true;
    routine.schedule.mode = baboon_core::routines::Mode::Run;
    routine.schedule.weekdays = (1..=7).collect();
    // Saved a minute before its time today, whatever today is.
    let now = baboon_core::time::now_seconds() as i64;
    let clock = baboon_core::zones::Zone::local().civil(now);
    (routine.schedule.hour, routine.schedule.minute) = (clock.hour, clock.minute);
    let on_the_minute = now - now.rem_euclid(60);
    f.api.engine.save_routine(&routine, on_the_minute - 60);
    let notices = f.api.check_routines(on_the_minute + 5, &places);
    assert!(matches!(&notices[..], [baboon_core::routines::Notice::Ran { title, .. }] if title == "Sweep started"), "{notices:?}");
    let terminal = f.api.hosting.store.terminals()[0].clone();
    assert_eq!(
        (terminal.command.as_deref(), terminal.cwd.clone(), terminal.title()),
        (Some("codex '$sweep'"), f.path("api").to_string_lossy().into_owned(), "Sweep".to_string())
    );
    // The same occurrence is never acted on twice.
    assert!(f.api.check_routines(on_the_minute + 35, &places).is_empty());
    assert_eq!(f.api.hosting.store.terminals().len(), 1);
    f.api.hosting.store.close_all();
}

#[test]
fn deleting_a_pod_closes_the_terminals_the_app_hosts_in_it() {
    let mut f = Fixture::new("hosted");
    f.call("create_pod", json!({ "name": "Shells", "repos": ["api"] })).unwrap();
    f.call("create_pod", json!({ "name": "Stays", "repos": ["web"] })).unwrap();
    let ask = |f: &mut Fixture, pod: &str| {
        f.api.handle("workbench.open", json!({ "pod": pod, "page": "terminal" }).as_object().unwrap()).unwrap()
    };
    ask(&mut f, "shells");
    ask(&mut f, "stays");
    let (going, staying) = (f.api.hosting.store.terminals()[0].clone(), f.api.hosting.store.terminals()[1].clone());
    assert!(going.is_running() && staying.is_running());
    // Kept running when asked: the terminal survives its folder.
    // (Not asked here.) By default everything in the pod ends with it, and nothing outside it.
    f.call("delete_pod", json!({ "pod": "shells" })).unwrap();
    assert!(!f.path("api.worktrees/api.shells").exists());
    assert_eq!(
        f.api.hosting.store.terminals().iter().map(|terminal| terminal.id.clone()).collect::<Vec<_>>(),
        std::slice::from_ref(&staying.id)
    );
    let started = std::time::Instant::now();
    while going.is_running() && started.elapsed() < std::time::Duration::from_secs(10) {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(!going.is_running() && staying.is_running());
    f.api.hosting.store.close_all();
}

#[test]
fn servers_are_the_ports_listened_on_inside_the_worktrees_and_a_delete_stops_them() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let mut f = Fixture::new("servers");
    f.call("create_pod", json!({ "name": "Serving", "repos": ["web"] })).unwrap();
    assert_eq!(f.call("list_servers", json!({})).unwrap(), json!([]));

    let worktree = f.path("web.worktrees/web.serving");
    let script =
        "import socket,time\ns=socket.socket()\ns.bind(('127.0.0.1',0))\ns.listen()\nprint(s.getsockname()[1],flush=True)\ntime.sleep(60)";
    let mut child = Command::new("/usr/bin/python3").args(["-c", script]).current_dir(&worktree).stdout(Stdio::piped()).spawn().unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let port: u64 = line.trim().parse().unwrap();

    let servers = f.call("list_servers", json!({ "pod": "serving" })).unwrap();
    let server = servers.as_array().unwrap().iter().find(|s| s["port"] == port).expect("the port is listed");
    assert_eq!(server["url"], format!("http://localhost:{port}"));
    assert_eq!(server["worktree"], f.call("get_pod", json!({ "pod": "serving" })).unwrap()["worktrees"][0]["path"]);
    assert!(server["command"].as_str().unwrap().contains("-c import socket"), "{server}");
    // With no pod named, every worktree of the project is looked at; the main checkouts too.
    assert!(f.call("list_servers", json!({})).unwrap().as_array().unwrap().iter().any(|s| s["port"] == port));
    assert_eq!(f.call("list_servers", json!({ "pod": "nope" })).unwrap_err(), "no pod matching nope");

    // Deleting the pod is the end of what runs in it.
    f.call("delete_pod", json!({ "pod": "serving" })).unwrap();
    assert!(child.wait().is_ok());
    assert!(!worktree.exists());
}

#[test]
fn a_running_agents_lock_shows_on_the_pod_and_stops_its_deletion() {
    let mut f = Fixture::new("locks");
    f.call("create_pod", json!({ "name": "Shared", "repos": ["api"] })).unwrap();
    let worktree = f.path("api.worktrees/api.shared");
    let file = worktree.join(baboon_core::locks::FILE_NAME);
    let lock = |f: &mut Fixture| {
        f.call("refresh", json!({})).unwrap();
        f.call("get_pod", json!({ "pod": "shared" })).unwrap()["worktrees"][0]["lock"].clone()
    };
    assert_eq!(lock(&mut f), json!({ "state": "unlocked" }));

    // The owner has exited: reported as stale.
    let mut finished = Command::new("/usr/bin/true").spawn().unwrap();
    finished.wait().unwrap();
    std::fs::write(&file, format!("tool: crush\npid: {}\n", finished.id())).unwrap();
    assert_eq!(lock(&mut f), json!({ "state": "stale", "tool": "crush", "session": null, "pid": finished.id(), "since": null }));

    // The owner is running (this test's own process stands in for it): held, and in the way.
    let running = std::process::id();
    std::fs::write(&file, format!("session: s-7\ntool: codex\npid: {running}\nstarted: 2026-03-04T05:06:07Z\n")).unwrap();
    assert_eq!(
        lock(&mut f),
        json!({ "state": "held", "tool": "codex", "session": "s-7", "pid": running, "since": "2026-03-04T05:06:07Z" })
    );
    let error = f.call("delete_pod", json!({ "pod": "shared", "stop_running": false })).unwrap_err();
    assert_eq!(error, "Locked by a running agent: api (codex). End that session first, or call again with force.");
    assert!(worktree.is_dir());
    f.call("delete_pod", json!({ "pod": "shared", "stop_running": false, "force": true })).unwrap();
    assert!(!worktree.exists());
}

#[test]
fn a_lock_left_by_an_exited_agent_does_not_stop_a_deletion() {
    let mut f = Fixture::new("leftover-lock");
    f.call("create_pod", json!({ "name": "Leftover", "repos": ["api"] })).unwrap();
    let worktree = f.path("api.worktrees/api.leftover");
    let mut finished = Command::new("/usr/bin/true").spawn().unwrap();
    finished.wait().unwrap();
    std::fs::write(worktree.join(baboon_core::locks::FILE_NAME), format!("pid: {}\n", finished.id())).unwrap();
    f.call("refresh", json!({})).unwrap();
    f.call("delete_pod", json!({ "pod": "leftover", "stop_running": false })).unwrap();
    assert!(!worktree.exists());
}

#[test]
fn the_pods_an_agent_spun_off_go_with_the_pod_when_asked() {
    let mut f = Fixture::new("nested");
    for name in ["Parent", "Child", "Grandchild", "Bystander"] {
        f.call("create_pod", json!({ "name": name, "repos": ["api"] })).unwrap();
    }
    // What the agents ran, as their logs record it: the parent made the child, the child made
    // the grandchild and (a cycle) says it made the parent; nobody made the bystander, whose
    // folder is only mentioned.
    let ran = |f: &Fixture, slug: &str, id: &str, commands: &[String]| {
        let worktree = f.path(&format!("api.worktrees/api.{slug}")).to_string_lossy().into_owned();
        let folder = f
            .home
            .join(".claude/projects")
            .join(baboon_core::sessions::claude_project_folder(&baboon_core::sessions::canonical(&worktree)));
        std::fs::create_dir_all(&folder).unwrap();
        let mut lines = vec![json!({ "type": "user", "cwd": worktree, "timestamp": "2026-09-28T02:41:52Z", "message": { "content": "Split the work into a branch of its own, and say where it went" } }).to_string()];
        for command in commands {
            lines.push(json!({ "type": "assistant", "timestamp": "2026-09-28T02:42:00Z", "message": { "content": [{ "type": "tool_use", "name": "Bash", "input": { "command": command } }] } }).to_string());
        }
        std::fs::write(folder.join(format!("{id}.jsonl")), lines.join("\n") + "\n").unwrap();
    };
    let at = |f: &Fixture, slug: &str| f.path(&format!("api.worktrees/api.{slug}")).to_string_lossy().into_owned();
    ran(
        &f,
        "parent",
        "0a0a0a0a-0000-4000-8000-000000000011",
        &[format!("WT={}; git worktree add -b child \"$WT\"", at(&f, "child")), format!("ls {}", at(&f, "bystander"))],
    );
    ran(
        &f,
        "child",
        "0a0a0a0a-0000-4000-8000-000000000012",
        &[format!("git worktree add {} && git worktree add {}", at(&f, "grandchild"), at(&f, "parent"))],
    );

    // Not asked: only the pod goes... so ask on the one that has them.
    let done = f
        .call("delete_pod", json!({ "pod": "parent", "delete_nested_pods": true, "delete_sessions": true, "stop_running": false }))
        .unwrap();
    assert_eq!(done["deleted"], "parent");
    assert_eq!(done["nested_pods"], json!(["child", "grandchild"]));
    for gone in ["parent", "child", "grandchild"] {
        assert!(!f.path(&format!("api.worktrees/api.{gone}")).exists(), "{gone}");
    }
    assert!(f.path("api.worktrees/api.bystander").is_dir(), "a folder that was only mentioned is nobody's spinoff");
    let slugs: Vec<String> = f.saved()["pods"].as_array().unwrap().iter().map(|p| p["slug"].as_str().unwrap().to_string()).collect();
    assert_eq!(slugs, ["bystander"]);
    let left: Vec<_> = walk(&f.home.join(".claude/projects")).into_iter().filter(|p| p.extension().is_some_and(|e| e == "jsonl")).collect();
    assert!(left.is_empty(), "the transcripts of every pod that went: {left:?}");
}

fn walk(folder: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        if entry.path().is_dir() {
            out.extend(walk(&entry.path()));
        } else {
            out.push(entry.path());
        }
    }
    out
}

#[test]
fn sessions_are_read_from_the_agents_logs_and_a_pod_adds_up_what_they_spent() {
    use std::os::unix::process::CommandExt;
    let mut f = Fixture::new("sessions");
    f.call("create_pod", json!({ "name": "Tokens", "repos": ["api"] })).unwrap();
    let worktree = f.path("api.worktrees/api.tokens");
    let worktree_text = worktree.to_string_lossy().into_owned();
    assert_eq!(f.call("list_sessions", json!({ "pod": "tokens" })).unwrap(), json!([]));

    // A Claude Code log for that folder: one finished turn, one call.
    let id = "0a0a0a0a-0000-4000-8000-000000000001";
    let folder = f
        .home
        .join(".claude/projects")
        .join(baboon_core::sessions::claude_project_folder(&baboon_core::sessions::canonical(&worktree_text)));
    std::fs::create_dir_all(&folder).unwrap();
    let log = folder.join(format!("{id}.jsonl"));
    let lines = [
        format!(r#"{{"type":"user","cwd":"{worktree_text}","timestamp":"2026-09-28T02:41:52Z","message":{{"content":"count the tokens"}}}}"#),
        r#"{"type":"assistant","timestamp":"2099-01-01T00:00:00.000Z","requestId":"req_1","effort":"high","message":{"model":"claude-opus-5","stop_reason":"end_turn","content":[{"type":"text","text":"Counted."}],"usage":{"input_tokens":1000,"cache_creation_input_tokens":0,"cache_read_input_tokens":99000,"output_tokens":2000}}}"#.to_string(),
    ];
    std::fs::write(&log, lines.join("\n") + "\n").unwrap();

    let sessions = f.call("list_sessions", json!({ "pod": "tokens" })).unwrap();
    let session = &sessions[0];
    assert_eq!(sessions.as_array().unwrap().len(), 1);
    assert_eq!(session["provider"], "claudeCode");
    assert_eq!(session["id"], id);
    assert_eq!(session["title"], "count the tokens");
    assert_eq!((session["state"].as_str(), session["running"].as_bool()), (Some("ended"), Some(false)));
    assert_eq!(session["worktree"], worktree_text.as_str());
    assert_eq!(session["turns"], 1);
    assert_eq!(session["resume_command"], format!("claude --resume {id}"));
    assert_eq!(session["started_at"], "2026-09-28T02:41:52Z");
    assert_eq!(session["model"], "claude-opus-5");
    assert_eq!(session["effort"], "high");
    assert_eq!(
        session["context"],
        json!({ "used": 100000, "input": 1000, "cached": 99000, "cache_creation": 0, "output": 2000, "thinking": 0, "window": 1000000, "window_reported": false, "fraction": 0.1 })
    );
    // 1,000 in at $5, 99,000 read at $0.50, 2,000 out at $25, per million.
    assert_eq!(
        session["spend"]["own"],
        json!({ "tokens": 102000, "input": 1000, "cache_read": 99000, "cache_write": 0, "output": 2000, "thinking": 0, "requests": 1, "cost_usd": 0.1045, "priced": true, "tokens_recorded": true })
    );
    assert_eq!(session["spend"]["total"], session["spend"]["own"]);
    assert!(session.get("host").is_none() && session["spend"].get("subagents").is_none());
    assert_eq!(session["transcript"], log.to_string_lossy().as_ref());

    // The pod's figure is the sum over its sessions.
    let pod = f.call("get_pod", json!({ "pod": "tokens" })).unwrap();
    assert_eq!(pod["spend"]["sessions"], 1);
    assert_eq!(pod["spend"]["total"]["tokens"], 102000);
    assert_eq!(
        pod["spend"]["by_provider"],
        json!([{ "provider": "claudeCode", "sessions": 1, "tokens": 102000, "requests": 1, "cost_usd": 0.1045, "tracks_tokens": true, "tracks_cost": true }])
    );

    // An agent starts in the folder and the log is written again: the session is running, in
    // a process outside the app.
    let mut agent = Command::new("/bin/sleep").arg0("claude").arg("300").current_dir(&worktree).spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    std::fs::OpenOptions::new()
        .append(true)
        .open(&log)
        .and_then(|mut file| std::io::Write::write_all(&mut file, b"{\"type\":\"user\",\"message\":{\"content\":\"and once more\"}}\n"))
        .unwrap();
    let sessions = f.call("list_sessions", json!({})).unwrap();
    let _ = agent.kill();
    let _ = agent.wait();
    let session = &sessions[0];
    assert_eq!((session["state"].as_str(), session["running"].as_bool()), (Some("working"), Some(true)));
    assert_eq!((session["host"].as_str(), session["pid"].as_i64()), (Some("elsewhere"), Some(agent.id() as i64)));
    assert_eq!(session["last_prompt"], "and once more");
    assert_eq!(session["turns"], 2);

    // Gone again, it is a past session; a provider switched off in Settings is not read at all.
    let sessions = f.call("list_sessions", json!({})).unwrap();
    assert_eq!(sessions[0]["state"], "ended");
    f.api.engine.state.extra.insert("settings".into(), json!({ "disabledAIProviders": ["claudeCode"] }));
    assert_eq!(f.call("list_sessions", json!({})).unwrap(), json!([]));
}

#[test]
fn tickets_come_from_the_connected_trackers_and_name_the_pod() {
    use baboon_core::http::standin::StandIn;
    use baboon_core::secrets::MemorySecrets;
    let mut f = Fixture::new("tickets");
    assert_eq!(
        f.call("search_linear", json!({ "query": "x" })).unwrap_err(),
        "Linear is not connected in Baboon.sh (Settings → Linear & Jira)"
    );
    assert_eq!(f.call("search_jira", json!({})).unwrap_err(), "Jira is not connected in Baboon.sh (Settings → Linear & Jira)");
    let status = f.api.handle("ping", &Map::new()).unwrap();
    assert_eq!((&status["linear"], &status["jira"]), (&json!(false), &json!(false)));

    // Stand-ins for both services, on this machine: no account, no network.
    let node = r##"{"id":"u-1","identifier":"DEMO-12","title":"Fix the login flow","url":"https://linear.app/acme/issue/DEMO-12","branchName":"someone/demo-12-fix-the-login-flow","state":{"name":"In Progress","type":"started","color":"#f2c94c"},"assignee":{"name":"Someone"}}"##;
    let linear = StandIn::serve(move |asked| {
        let body: Value = serde_json::from_str(&asked.body).unwrap_or(Value::Null);
        let nodes = if body["query"].as_str().unwrap_or("").contains("ByIdentifier") && body["variables"]["teamKey"] != "DEMO" {
            String::new()
        } else {
            node.to_string()
        };
        let field = if body["query"].as_str().unwrap_or("").contains("ByIdentifier") {
            "issues"
        } else if body["query"].as_str().unwrap_or("").contains("searchIssues") {
            "searchIssues"
        } else {
            "assignedIssues"
        };
        let inner = format!(r#"{{"{field}":{{"nodes":[{nodes}]}}}}"#);
        (
            200,
            "application/json",
            if field == "assignedIssues" { format!(r#"{{"data":{{"viewer":{inner}}}}}"#) } else { format!(r#"{{"data":{inner}}}"#) },
        )
    });
    let jira = StandIn::serve(|asked| {
        match asked.path() {
        "/rest/api/2/issue/OPS-7" => (200, "application/json", r#"{"id":"7","key":"OPS-7","fields":{"summary":"Rotate the keys","status":{"name":"To Do","statusCategory":{"key":"new"}}}}"#.into()),
        "/rest/api/2/search" => (200, "application/json", r#"{"issues":[{"id":"7","key":"OPS-7","fields":{"summary":"Rotate the keys","status":{"name":"To Do","statusCategory":{"key":"new"}}}}]}"#.into()),
        _ => (404, "application/json", r#"{"errorMessages":["Issue does not exist"]}"#.into()),
    }
    });
    f.api.engine.state.extra.insert("settings".into(), json!({ "themeID": "ember", "jira": { "baseURL": jira.url, "auth": "server" } }));
    f.api = std::mem::replace(&mut f.api, Api::new(Engine::open(&f.home).unwrap()))
        .with_secrets(Box::new(MemorySecrets::with(&[("linear-api-key", "lin_key"), ("jira-api-token", "pat")])));
    f.api.linear_endpoint = linear.url.clone();

    let status = f.api.handle("ping", &Map::new()).unwrap();
    assert_eq!((&status["linear"], &status["jira"]), (&json!(true), &json!(true)));
    let found = f.call("search_linear", json!({ "query": "login" })).unwrap();
    assert_eq!(
        found,
        json!([{ "identifier": "DEMO-12", "title": "Fix the login flow", "url": "https://linear.app/acme/issue/DEMO-12", "branchName": "someone/demo-12-fix-the-login-flow", "state": "In Progress", "assignee": "Someone", "tracker": "linear" }])
    );
    assert_eq!(f.call("search_linear", json!({})).unwrap().as_array().unwrap().len(), 1, "no query lists the caller's open issues");
    let found = f.call("search_jira", json!({ "query": "rotate keys" })).unwrap();
    assert_eq!(found[0]["identifier"], "OPS-7");
    assert_eq!(
        (&found[0]["assignee"], &found[0]["tracker"], &found[0]["branchName"]),
        (&Value::Null, &json!("jira"), &json!("ops-7-rotate-the-keys"))
    );
    assert!(linear.asked().iter().all(|asked| asked.header("authorization") == Some("lin_key")));
    assert!(jira.asked().iter().all(|asked| asked.header("authorization") == Some("Bearer pat")));

    // Settings → GitHub: no token and no CLI asked is "none"; a stored one is named as such.
    assert_eq!(f.api.github_status(false), ("none".to_string(), Some("No token was found.".to_string())));
    f.api.set_github_token(" ghp_pasted ").unwrap();
    assert_eq!(f.api.github_status(false), ("token from Settings (keychain)".to_string(), None));
    f.api.set_github_token("").unwrap();
    assert_eq!(f.api.github_status(true).0, "none");

    // Settings → Linear & Jira: a key or a token is kept only once its service has said whose it is.
    let who = StandIn::serve(|asked| {
        if asked.header("authorization") == Some("lin_new") {
            (200, "application/json", r#"{"data":{"viewer":{"id":"u-1","name":"Someone","email":"someone@example.com"}}}"#.into())
        } else {
            (401, "application/json", r#"{"errors":[{"message":"Authentication required"}]}"#.into())
        }
    });
    f.api.linear_endpoint = who.url.clone();
    assert!(f.api.set_linear_key("lin_wrong").is_err());
    assert!(f.api.verify_linear().is_err(), "the key before it stays, and this stand-in does not know it");
    assert_eq!(f.api.set_linear_key(" lin_new ").unwrap().as_deref(), Some("Someone"));
    assert_eq!(f.api.verify_linear().unwrap(), "Someone");
    assert_eq!(f.api.set_linear_key("").unwrap(), None);
    assert!(!f.api.tracker_status().linear, "an empty key disconnects");
    let site = StandIn::serve(|asked| match (asked.path(), asked.header("authorization")) {
        ("/rest/api/2/myself", Some("Bearer pat2")) => (200, "application/json", r#"{"displayName":"Some One"}"#.into()),
        _ => (401, "application/json", r#"{"errorMessages":["no"]}"#.into()),
    });
    let server = baboon_core::tickets::JiraConfig::new(&site.url, baboon_core::tickets::JiraAuth::Server, "");
    assert!(f.api.set_jira(&server, "wrong").is_err());
    assert_ne!(f.api.tracker_status().jira_config.base_url, site.url, "a site that refused is not kept");
    assert_eq!(f.api.set_jira(&server, " pat2 ").unwrap(), "Some One");
    assert_eq!((f.api.tracker_status().jira, f.api.tracker_status().jira_config.base_url), (true, site.url.clone()));
    assert_eq!(f.api.verify_jira().unwrap(), "Some One");
    assert_eq!(f.api.set_jira(&server, "").unwrap(), "Some One", "no token typed: the stored one");
    let cloud = baboon_core::tickets::JiraConfig::new(&site.url, baboon_core::tickets::JiraAuth::Cloud, " ");
    assert_eq!(
        f.api.set_jira(&cloud, "x").unwrap_err(),
        "Jira Cloud signs in with the account's email beside the API token; enter the email."
    );
    assert_eq!(
        f.api.set_jira(&baboon_core::tickets::JiraConfig::default(), "x").unwrap_err(),
        "Enter the site's address, like https://your-team.atlassian.net."
    );
    f.api.disconnect_jira();
    assert!(!f.api.tracker_status().jira && f.api.tracker_status().jira_config.base_url == site.url, "the site stays for the next token");
    // Back to the first stand-ins for what follows.
    f.api = std::mem::replace(&mut f.api, Api::new(Engine::open(&f.home).unwrap()))
        .with_secrets(Box::new(MemorySecrets::with(&[("linear-api-key", "lin_key"), ("jira-api-token", "pat")])));
    f.api.linear_endpoint = linear.url.clone();
    f.api.engine.set_setting(&["jira"], json!({ "baseURL": jira.url, "auth": "server" }));

    // A ticket in Linear names the pod: its title, its branch, its identifier as the folder.
    let made = f.call("create_pod", json!({ "ticket": "demo-12", "repos": ["api"] })).unwrap();
    assert_eq!(
        (&made["pod"]["slug"], &made["pod"]["name"], &made["pod"]["branch"]),
        (&json!("demo-12"), &json!("Fix the login flow"), &json!("someone/demo-12-fix-the-login-flow"))
    );
    assert_eq!(made["pod"]["issues"][0]["identifier"], "DEMO-12");
    assert!(f.path("api.worktrees/api.demo-12").is_dir());
    assert_eq!(f.saved()["pods"][0]["issues"][0]["tracker"], "linear", "and the ticket is kept with the pod");
    // One only Jira has is found there, after Linear said no.
    let made = f.call("create_pod", json!({ "ticket": "OPS-7", "repos": ["api"] })).unwrap();
    assert_eq!(
        (&made["pod"]["slug"], &made["pod"]["name"], &made["pod"]["branch"]),
        (&json!("ops-7"), &json!("Rotate the keys"), &json!("ops-7-rotate-the-keys"))
    );
    // One neither has still makes a pod, and says where it looked.
    let made = f.call("create_pod", json!({ "ticket": "ZZ-404", "repos": ["api"] })).unwrap();
    assert_eq!(made["pod"]["slug"], "zz-404");
    assert_eq!(made["warnings"], json!(["ticket ZZ-404 not found in Linear or Jira; used the identifier as slug and branch"]));

    // A worktree made by hand under a ticket's identifier is given the ticket at Refresh; one
    // no tracker knows is asked about once, not at every Refresh.
    let api = f.path("api");
    git(&api, &["worktree", "add", "-q", "-b", "demo-99", f.path("api.worktrees/api.demo-99").to_str().unwrap()]);
    git(&api, &["worktree", "add", "-q", "-b", "qq-5", f.path("api.worktrees/api.qq-5").to_str().unwrap()]);
    f.call("refresh", json!({})).unwrap();
    let pod = f.call("get_pod", json!({ "pod": "demo-99" })).unwrap();
    assert_eq!((&pod["name"], &pod["issues"][0]["identifier"]), (&json!("Fix the login flow"), &json!("DEMO-12")));
    let unknown = f.call("get_pod", json!({ "pod": "qq-5" })).unwrap();
    assert_eq!((&unknown["name"], unknown["issues"].as_array().map(Vec::len)), (&json!("QQ-5"), Some(0)));
    let saved = f.saved();
    let qq = saved["pods"].as_array().unwrap().iter().find(|pod| pod["slug"] == "qq-5").unwrap().clone();
    assert!(qq["linearLookupAt"].is_string(), "the lookup is remembered: {qq}");
    let (asked_linear, asked_jira) = (linear.asked().len(), jira.asked().len());
    f.call("refresh", json!({})).unwrap();
    assert_eq!((linear.asked().len(), jira.asked().len()), (asked_linear, asked_jira), "not asked again within six hours");
}

#[test]
fn a_pod_found_on_disk_reads_well_and_can_be_renamed() {
    let mut f = Fixture::new("rename");
    let folder = f.path("api.worktrees/api.fix-login-flow");
    git(&f.path("api"), &["worktree", "add", "-q", "-b", "fix-login-flow", folder.to_str().unwrap()]);
    f.call("refresh", json!({})).unwrap();
    let name = |f: &mut Fixture| f.call("get_pod", json!({ "pod": "fix-login-flow" })).unwrap()["name"].clone();
    assert_eq!(name(&mut f), "Fix Login Flow");
    let rename = |f: &mut Fixture, params: Value| f.api.handle("pod.rename", params.as_object().unwrap());
    let done = rename(&mut f, json!({ "pod": "Fix-Login-Flow", "name": " Login, second try " })).unwrap();
    assert_eq!((&done["slug"], &done["name"]), (&json!("fix-login-flow"), &json!("Login, second try")));
    // Kept, and not undone by the next look at the disk.
    f.call("refresh", json!({})).unwrap();
    assert_eq!(name(&mut f), "Login, second try");
    assert_eq!(f.saved()["pods"][0]["name"], "Login, second try");
    assert!(folder.is_dir(), "the folder keeps its name");
    assert_eq!(rename(&mut f, json!({ "pod": "nothing", "name": "x" })).unwrap_err(), "no pod matching nothing");
    assert_eq!(rename(&mut f, json!({ "pod": "fix-login-flow", "name": "x", "project": "zz" })).unwrap_err(), "unknown project zz");
}

/// A stand-in for GitHub on this machine whose repositories are bare ones in the fixture's
/// folder: nothing is asked of, or made on, the real one.
fn github_stand_in(f: &Fixture) -> (baboon_core::http::standin::StandIn, PathBuf) {
    use baboon_core::http::standin::StandIn;
    let remotes = f.root.parent().unwrap().join("remotes");
    std::fs::create_dir_all(&remotes).unwrap();
    // "acme/lib" has history to clone; "someone/fresh" is where a new repository is pushed.
    git(&f.root, &["clone", "-q", "--bare", "api", remotes.join("lib.git").to_str().unwrap()]);
    let at = remotes.clone();
    let describe = move |full_name: &str, extra: &str| {
        let name = full_name.split('/').nth(1).unwrap();
        let owner = full_name.split('/').next().unwrap();
        format!(
            r#"{{"full_name":"{full_name}","name":"{name}","owner":{{"login":"{owner}"}},"html_url":"https://github.com/{full_name}","clone_url":"{}","ssh_url":"{}","pushed_at":"2026-09-28T02:41:52Z"{extra}}}"#,
            at.join(format!("{name}.git")).display(),
            at.join(format!("{name}-over-ssh.git")).display()
        )
    };
    let made_at = remotes.clone();
    let server = StandIn::serve(move |asked| {
        let body: Value = serde_json::from_str(&asked.body).unwrap_or(Value::Null);
        // What is public is not refused to nobody in particular: there is no such release.
        if asked.header("authorization").is_none() && asked.path().ends_with("/releases/latest") {
            return (404, "application/json", "{}".into());
        }
        if asked.header("authorization") != Some("Bearer ghp_test") {
            return (401, "application/json", r#"{"message":"Bad credentials"}"#.into());
        }
        match (asked.method.as_str(), asked.path()) {
            ("GET", "/user") => (200, "application/json", r#"{"login":"someone"}"#.into()),
            ("GET", "/user/orgs") => (200, "application/json", r#"[{"login":"acme"}]"#.into()),
            ("GET", "/user/repos") => (
                200,
                "application/json",
                format!(
                    "[{},{},{},{}]",
                    describe("acme/lib", r#","description":"Shared library","language":"Swift""#),
                    describe("acme/api", r#","private":true"#),
                    describe("someone/old", r#","archived":true"#),
                    describe("someone/copy", r#","fork":true"#)
                ),
            ),
            ("GET", "/repos/acme/lib") => (200, "application/json", describe("acme/lib", "")),
            ("GET", "/repos/acme/nowhere") => (200, "application/json", describe("acme/nowhere", "")),
            ("POST", "/user/repos") if body["name"] == "fresh" => {
                let bare = made_at.join("fresh.git");
                let made = Command::new("git").args(["init", "-q", "--bare"]).arg(&bare).status().map(|s| s.success()).unwrap_or(false);
                assert!(made, "the stand-in makes a bare repository");
                (201, "application/json", describe("someone/fresh", ""))
            }
            ("POST", "/orgs/acme/repos") => (403, "application/json", r#"{"message":"Must have admin rights"}"#.into()),
            _ => (404, "application/json", r#"{"message":"Not Found"}"#.into()),
        }
    });
    (server, remotes)
}

fn signed_in(label: &str) -> (Fixture, baboon_core::http::standin::StandIn, PathBuf) {
    use baboon_core::secrets::MemorySecrets;
    let mut f = Fixture::new(label);
    let (server, remotes) = github_stand_in(&f);
    f.api = std::mem::replace(&mut f.api, Api::new(Engine::open(&f.home).unwrap()))
        .with_secrets(Box::new(MemorySecrets::with(&[("github-token", "ghp_test")])));
    f.api.github_api = server.url.clone();
    (f, server, remotes)
}

fn git_out(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").args(args).current_dir(dir).output().expect("git runs");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn a_check_for_updates_says_what_github_said() {
    let (mut f, _server, _remotes) = signed_in("update");
    let ask = |f: &mut Fixture, method: &str| f.api.handle(method, &Map::new());
    assert_eq!(ask(&mut f, "update.install").unwrap_err(), "No update available (not checked yet).");
    // The stand-in has no releases for this repository: said, and nothing is on offer.
    f.api.updater.repo = "acme/lib".into();
    let checked = ask(&mut f, "update.check").unwrap();
    assert_eq!(checked["current"], baboon_ipc::VERSION);
    assert_eq!(checked["status"], "No release has been published yet.");
    assert_eq!((&checked["available"], &checked["checkedAt"]), (&Value::Null, &Value::Null));
    // An install that failed says why to whoever is waiting for it.
    assert_eq!(ask(&mut f, "update.status").unwrap()["problem"], Value::Null);
    *f.api.updates().phase.lock().unwrap() = baboon_core::update::Phase::Failed("signed by someone else".into());
    assert_eq!(ask(&mut f, "update.status").unwrap()["problem"], "signed by someone else");
    assert!(ask(&mut f, "update.install").unwrap_err().starts_with("No update available (No release has been published yet"));
}

#[test]
fn repositories_on_github_are_listed_with_where_they_are_cloned() {
    let (mut f, _server, remotes) = signed_in("ghlist");
    // The fixture's `api` is a clone of acme/api as far as its origin says.
    git(&f.path("api"), &["remote", "add", "origin", "git@github.com:Acme/API.git"]);
    f.call("refresh", json!({})).unwrap();

    let listed = f.call("list_github_repos", json!({})).unwrap();
    let names: Vec<&str> = listed.as_array().unwrap().iter().map(|r| r["repo"].as_str().unwrap()).collect();
    assert_eq!(names, ["acme/lib", "acme/api"], "forks and archived ones are left out unless asked for");
    assert_eq!(
        listed[0],
        json!({
            "repo": "acme/lib", "description": "Shared library", "private": false, "fork": false, "archived": false, "language": "Swift",
            "default_branch": "main", "pushed_at": "2026-09-28T02:41:52Z", "url": "https://github.com/acme/lib", "cloned": []
        })
    );
    assert_eq!(
        listed[1]["cloned"],
        json!([{ "project": "Demo", "folder": "api", "path": f.path("api") }]),
        "whatever the case of the remote"
    );
    assert_eq!((&listed[1]["language"], &listed[1]["private"]), (&Value::Null, &json!(true)));

    let all = f.call("list_github_repos", json!({ "include_forks": true, "include_archived": true })).unwrap();
    assert_eq!(all.as_array().unwrap().len(), 4);
    let mine = f.call("list_github_repos", json!({ "owner": "SOMEONE", "include_forks": true, "include_archived": true })).unwrap();
    assert_eq!(mine.as_array().unwrap().len(), 2);
    let found = f.call("list_github_repos", json!({ "query": "shared swift" })).unwrap();
    assert_eq!(found.as_array().unwrap().len(), 1, "every word, in the name, the description or the language");
    assert_eq!(f.call("list_github_repos", json!({ "limit": 1 })).unwrap().as_array().unwrap().len(), 1);
    assert_eq!(f.call("list_github_repos", json!({ "limit": 0 })).unwrap().as_array().unwrap().len(), 1, "at least one");
    assert!(remotes.join("lib.git").is_dir());

    // A token GitHub refuses says so, and how to sign in.
    use baboon_core::secrets::MemorySecrets;
    f.api = std::mem::replace(&mut f.api, Api::new(Engine::open(&f.home).unwrap()))
        .with_secrets(Box::new(MemorySecrets::with(&[("github-token", "old")])));
    f.api.github_api = _server.url.clone();
    assert_eq!(
        f.call("list_github_repos", json!({})).unwrap_err(),
        "GitHub: GitHub rejected the token. Sign in to GitHub: run `gh auth login`, or paste a token with read access to the repositories in Settings → GitHub."
    );
}

#[test]
fn a_clone_from_github_ends_in_a_pod() {
    let (mut f, _server, _remotes) = signed_in("ghclone");
    assert_eq!(f.call("clone_repo", json!({ "repo": "just-a-name" })).unwrap_err(), "repo must be owner/name or a GitHub URL");
    assert_eq!(
        f.call("clone_repo", json!({ "repo": "acme/gone" })).unwrap_err(),
        "GitHub has no repository acme/gone that this sign-in can see."
    );
    assert_eq!(
        f.call("clone_repo", json!({ "repo": "acme/lib", "folder": "web" })).unwrap_err(),
        "Demo already has a repository called web."
    );

    let made = f.call("clone_repo", json!({ "repo": "https://github.com/acme/lib/tree/main", "include_by_default": true })).unwrap();
    assert_eq!((made["repo"].as_str(), made["created"].as_bool(), made["failed"].as_bool()), (Some("lib"), Some(true), Some(false)));
    assert_eq!(made["github_url"], "https://github.com/acme/lib");
    let steps: Vec<&str> = made["steps"].as_array().unwrap().iter().map(|s| s["step"].as_str().unwrap()).collect();
    assert_eq!(steps, ["Clone acme/lib into Demo", "Add lib to Demo", "Create the pod First steps on first-steps"]);
    assert_eq!(made["steps"][0]["log"][1], "On main");
    assert_eq!(made["steps"][1]["log"], json!(["lib is one of Demo's repositories", "Pre-selected for new pods"]));
    assert_eq!(made["pod"]["slug"], "first-steps");
    assert_eq!(made["worktrees"], json!([f.path("lib.worktrees/lib.first-steps")]));
    assert!(f.path("lib/README.md").is_file() && f.path("lib.worktrees/lib.first-steps/README.md").is_file());
    assert_eq!(
        git_out(&f.path("lib"), &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]),
        "origin/main",
        "origin/HEAD comes with the clone"
    );
    let saved = f.saved();
    let lib = saved["projects"][0]["repos"].as_array().unwrap().iter().find(|r| r["name"] == "lib").unwrap().clone();
    assert_eq!(lib["includeByDefault"], true);

    // Another folder name, no pod.
    let second = f.call("clone_repo", json!({ "repo": "acme/lib", "folder": "Lib Two", "no_pod": true })).unwrap();
    assert_eq!((second["repo"].as_str(), second["pod"].is_null(), second["failed"].as_bool()), (Some("Lib-Two"), true, Some(false)));
    assert!(f.path("Lib-Two/.git").exists());

    // A clone git cannot make fails its step, reaches no other, and leaves nothing behind.
    let failed = f.call("clone_repo", json!({ "repo": "acme/nowhere" })).unwrap();
    assert_eq!((failed["created"].as_bool(), failed["failed"].as_bool(), failed["pod"].is_null()), (Some(false), Some(true), true));
    assert_eq!(failed["steps"][0]["status"], "failed");
    assert_eq!(failed["steps"][1]["error"], "Not reached: the repository was not cloned.");
    assert!(!f.path("nowhere").exists());
    assert!(f.saved()["projects"][0]["repos"].as_array().unwrap().iter().all(|r| r["name"] != "nowhere"));
}

#[test]
fn a_new_repository_can_be_published_and_a_refusal_keeps_the_local_one() {
    let (mut f, server, remotes) = signed_in("ghpublish");
    assert_eq!(
        f.call("create_repo", json!({ "name": "fresh", "owner": "nobody" })).unwrap_err(),
        "nobody is not an owner this GitHub token can create under; owners: someone, acme"
    );
    assert_eq!(
        f.call("create_repo", json!({ "name": "fresh", "owner": "someone", "visibility": "secret" })).unwrap_err(),
        "visibility is private or public"
    );
    assert!(!f.path("fresh").exists());

    let made = f.call("create_repo", json!({ "name": "fresh", "owner": "Someone", "branch": "trunk", "description": "New here" })).unwrap();
    assert_eq!(made["failed"], false, "{made}");
    assert_eq!(made["github_url"], "https://github.com/someone/fresh");
    let steps: Vec<&str> = made["steps"].as_array().unwrap().iter().map(|s| s["step"].as_str().unwrap()).collect();
    assert_eq!(
        steps,
        [
            "Create fresh and initialise git on trunk",
            "Write README.md and make the first commit",
            "Create someone/fresh on GitHub (private)",
            "Push trunk and point origin/HEAD at it",
            "Add fresh to Demo",
            "Create the pod First steps on first-steps"
        ]
    );
    assert_eq!(made["steps"][2]["log"], json!(["Private repository someone/fresh → https://github.com/someone/fresh"]));
    let bare = remotes.join("fresh.git");
    assert_eq!(made["steps"][3]["log"], json!([format!("origin → {}", bare.display()), "Pushed trunk", "origin/HEAD → origin/trunk"]));
    assert_eq!(git_out(&bare, &["log", "--format=%s", "trunk"]), "Initial commit", "the history is on the remote");
    assert_eq!(git_out(&f.path("fresh"), &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]), "origin/trunk");
    assert_eq!(made["pod"]["slug"], "first-steps");
    assert_eq!(git_out(&f.path("fresh.worktrees/fresh.first-steps"), &["rev-parse", "--abbrev-ref", "HEAD"]), "first-steps");
    let sent = server.asked().into_iter().find(|a| a.method == "POST").unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&sent.body).unwrap(),
        json!({ "name": "fresh", "private": true, "auto_init": false, "description": "New here" })
    );

    // GitHub refusing still leaves the repository and its pod.
    let kept =
        f.call("create_repo", json!({ "name": "inhouse", "owner": "acme", "visibility": "public", "pod": { "name": "Start" } })).unwrap();
    assert_eq!((kept["created"].as_bool(), kept["failed"].as_bool(), kept["github_url"].is_null()), (Some(true), Some(true), true));
    assert_eq!(kept["steps"][2]["step"], "Create acme/inhouse on GitHub (public)");
    let said = kept["steps"][2]["error"].as_str().unwrap();
    assert!(said.starts_with("GitHub refused to create acme/inhouse: Must have admin rights."), "{said}");
    assert!(said.ends_with("it is not on GitHub. Repositories → Publish to GitHub… tries again."), "{said}");
    assert_eq!(kept["steps"][3]["error"], "Not reached: the repository is not on GitHub.");
    assert_eq!((kept["steps"][4]["status"].as_str(), kept["pod"]["slug"].as_str()), (Some("done"), Some("start")));
    assert!(f.path("inhouse.worktrees/inhouse.start").is_dir());
    assert_eq!(git_out(&f.path("inhouse"), &["remote"]), "", "no origin was added");
}

#[test]
fn a_new_repository_is_an_operation_its_record_shows_as_it_goes_and_abort_stops() {
    use baboon_core::operations::{Operations, Progress};
    let args = |value: Value| value.as_object().cloned().unwrap();
    let (mut f, _server, _remotes) = signed_in("repoop");
    let operations = Operations::default();

    // The record has the run's steps from the start and as they ended; the pod is on it to be
    // opened, and Cursor — asked for, and not there under test — is a step that says why.
    let log = operations.begin(Progress::titled("Creating repository", "Repository ready", "svc", &[]), true, false);
    let id = log.id().unwrap();
    let made = f.api.create_repo_logged(&args(json!({ "name": "svc", "open": true })), &log).unwrap();
    log.finish();
    let record = operations.get(id).unwrap();
    let titles: Vec<&str> = record.steps.iter().map(|step| step.title.as_str()).collect();
    let answered: Vec<&str> = made["steps"].as_array().unwrap().iter().map(|s| s["step"].as_str().unwrap()).collect();
    assert_eq!(titles, answered);
    assert_eq!(titles.last(), Some(&"Open the pod in Cursor"));
    assert!(record.is_finished && operations.shown_id().is_none(), "listed under Activity; the sheet shows it in place");
    assert_eq!(record.pod.as_ref().map(|pod| pod.1.as_str()), Some("first-steps"));
    assert_eq!(made["pod"]["slug"], "first-steps");
    let open = &made["steps"][titles.len() - 1];
    assert_eq!(open["status"], "failed");
    assert!(open["error"].as_str().unwrap().starts_with("not opened in Cursor"), "{open}");
    assert_eq!(made["warnings"][0], open["error"]);
    assert_eq!(made["failed"], false, "Cursor out of reach unmakes nothing");

    // Published with no pod: the record offers the page on GitHub.
    let published = operations.begin(Progress::titled("Creating repository", "Repository ready", "fresh", &[]), true, false);
    let made = f.api.create_repo_logged(&args(json!({ "name": "fresh", "owner": "Someone", "no_pod": true })), &published).unwrap();
    published.finish();
    assert_eq!(made["failed"], false, "{made}");
    let offer = operations.get(published.id().unwrap()).unwrap().finish_action.unwrap();
    assert_eq!((offer.title.as_str(), offer.action.as_str()), ("Open on GitHub", "open:https://github.com/someone/fresh"));

    // Aborted before it began: nothing is made and every step says so.
    let aborted = operations.begin(Progress::titled("Creating repository", "Repository ready", "never", &[]), true, false);
    operations.cancel(aborted.id().unwrap());
    let made = f.api.create_repo_logged(&args(json!({ "name": "never" })), &aborted).unwrap();
    aborted.finish();
    assert_eq!((made["created"].as_bool(), made["failed"].as_bool()), (Some(false), Some(true)));
    assert!(made["steps"].as_array().unwrap().iter().all(|step| step["error"] == "Aborted"), "{made}");
    assert!(!f.path("never").exists());
    let record = operations.get(aborted.id().unwrap()).unwrap();
    assert!(record.cancel_requested && record.steps.iter().all(|step| step.is_failed()));

    // A clone aborted before it began clones nothing.
    let clone = operations.begin(Progress::titled("Cloning repository", "Repository cloned", "acme/lib", &[]), true, false);
    operations.cancel(clone.id().unwrap());
    let cloned = f.api.clone_repo_logged(&args(json!({ "repo": "acme/lib" })), &clone).unwrap();
    clone.finish();
    assert_eq!((cloned["created"].as_bool(), cloned["steps"][0]["error"].as_str()), (Some(false), Some("Aborted")));
    assert!(!f.path("lib").exists());
}

#[test]
fn publishing_needs_no_origin_a_commit_and_a_branch() {
    use baboon_core::engine::GitHubTarget;
    use baboon_core::github::CreatedRepository;
    let mut f = Fixture::new("publish");
    let project = f.api.engine.selected_project().unwrap().id;
    let target = GitHubTarget { owner: "someone".into(), is_organization: false, is_private: false, use_ssh: true };
    let bare = f.root.parent().unwrap().join("published.git");
    git(&f.root, &["init", "-q", "--bare", bare.to_str().unwrap()]);
    let made_at = bare.clone();
    let make = move |name: &str, owner: &baboon_core::github::Owner, _: &str, _: bool| {
        Ok(CreatedRepository {
            full_name: format!("{}/{name}", owner.login),
            html_url: format!("https://github.com/{}/{name}", owner.login),
            clone_url: "/nowhere/at/all.git".into(),
            ssh_url: made_at.to_string_lossy().into_owned(),
        })
    };
    let never =
        |_: &str, _: &baboon_core::github::Owner, _: &str, _: bool| -> Result<CreatedRepository, String> { panic!("GitHub is not asked") };

    // Detached: refused before GitHub hears of it.
    let head = git_out(&f.path("web"), &["rev-parse", "HEAD"]);
    git(&f.path("web"), &["checkout", "-q", "--detach", &head]);
    let refused = f.api.engine.publish_repo(project, "web", &target, "", &never);
    assert!(refused.steps[0].is_failed() && refused.html_url.is_none());
    assert_eq!(refused.steps[0].log, ["web's main checkout is not on a branch (detached HEAD); check one out, then publish."]);
    git(&f.path("web"), &["checkout", "-q", "main"]);

    let published = f.api.engine.publish_repo(project, "web", &target, "", &make);
    assert!(published.steps.iter().all(|s| !s.is_failed()), "{:?}", published.steps);
    assert_eq!(published.steps[0].title, "Create someone/web on GitHub (public)");
    assert_eq!(published.html_url.as_deref(), Some("https://github.com/someone/web"));
    assert_eq!(
        published.steps[1].log,
        [format!("origin → {}", bare.display()), "Pushed main".to_string(), "origin/HEAD → origin/main".to_string()]
    );
    assert_eq!(git_out(&bare, &["log", "--format=%s", "main"]), "first");

    // Published once is published: a second time is refused, and nothing is asked of GitHub.
    let again = f.api.engine.publish_repo(project, "web", &target, "", &never);
    assert_eq!(again.steps[0].log, [format!("web already has origin ({}); nothing to publish.", bare.display())]);
    assert_eq!(again.steps[1].title, "Push and point origin/HEAD at the branch");
}

#[test]
fn the_workbench_opens_on_a_pod_or_a_folder_and_remembers_its_tabs() {
    let mut f = Fixture::new("workbench");
    f.call("create_pod", json!({ "name": "Tabs" })).unwrap();
    let ask = |f: &mut Fixture, method: &str, params: Value| f.api.handle(method, params.as_object().unwrap());
    let (api, web) = (f.path("api.worktrees/api.tabs"), f.path("web.worktrees/web.tabs"));
    let text = |path: &Path| path.to_string_lossy().to_string();

    assert_eq!(ask(&mut f, "workbench.open", json!({})).unwrap_err(), "workbench.open needs a pod or a path");
    assert_eq!(ask(&mut f, "workbench.open", json!({ "pod": "nope" })).unwrap_err(), "no pod matching nope");

    let opened = ask(&mut f, "workbench.open", json!({ "pod": "tabs" })).unwrap();
    assert_eq!(opened, json!({ "workbench": "Tabs", "worktrees": [text(&api), text(&web)], "page": "overview" }));
    let changes = ask(&mut f, "workbench.open", json!({ "pod": "tabs", "page": "changes" })).unwrap();
    assert_eq!(changes["page"], format!("changes(path: {:?})", text(&api)));

    // One file, relative to the first worktree or absolute; never one outside the pod.
    let named = ask(&mut f, "workbench.open", json!({ "path": text(&web), "page": "changes" })).unwrap();
    assert!(named["page"].as_str().unwrap().contains(&text(&web)), "the worktree that was named: {named}");
    let file = ask(&mut f, "workbench.open", json!({ "pod": "tabs", "page": "file", "file": "README.md" })).unwrap();
    assert_eq!(file["page"], format!("file(path: {:?})", text(&api.join("README.md"))));
    let absolute = ask(&mut f, "workbench.open", json!({ "pod": "tabs", "page": "file", "file": text(&web.join("README.md")) })).unwrap();
    assert_eq!(absolute["page"], format!("file(path: {:?})", text(&web.join("README.md"))));
    let outside = ask(&mut f, "workbench.open", json!({ "pod": "tabs", "page": "file", "file": "/etc/hosts" })).unwrap_err();
    assert_eq!(outside, "/etc/hosts is not inside the Workbench's worktrees");
    assert!(ask(&mut f, "workbench.open", json!({ "pod": "tabs", "page": "file" })).unwrap_err().starts_with("page file needs a file"));
    // Nothing runs and no agent has been here: the page stays where it was.
    for page in ["agent", "process", "files"] {
        assert_eq!(ask(&mut f, "workbench.open", json!({ "pod": "tabs", "page": page })).unwrap()["page"], absolute["page"]);
    }

    // A shell in the first worktree is a terminal the app hosts, with its own page.
    let shell = ask(&mut f, "workbench.open", json!({ "pod": "tabs", "page": "terminal", "command": "pnpm dev" })).unwrap();
    let hosted = f.api.hosting.store.terminals()[0].clone();
    assert_eq!(shell["page"], format!("terminal(id: {})", hosted.id));
    assert_eq!((hosted.cwd.clone(), hosted.command.as_deref(), hosted.is_running()), (text(&api), Some("pnpm dev"), true));

    // A past session is continued in a hosted terminal: the CLI's own resume, interactive.
    let id = "0a0a0a0a-0000-4000-8000-00000000000b";
    let folder =
        f.home.join(".claude/projects").join(baboon_core::sessions::claude_project_folder(&baboon_core::sessions::canonical(&text(&web))));
    std::fs::create_dir_all(&folder).unwrap();
    let lines = [
        format!(r#"{{"type":"user","cwd":"{}","timestamp":"2026-09-28T02:41:52Z","message":{{"content":"tidy the tabs"}}}}"#, text(&web)),
        r#"{"type":"assistant","timestamp":"2026-09-28T02:42:00Z","requestId":"req_1","message":{"model":"claude-opus-5","stop_reason":"end_turn","content":[{"type":"text","text":"Done."}],"usage":{"input_tokens":10,"output_tokens":2}}}"#.to_string(),
    ];
    std::fs::write(folder.join(format!("{id}.jsonl")), lines.join("\n") + "\n").unwrap();
    assert_eq!(ask(&mut f, "workbench.resume", json!({})).unwrap_err(), "workbench.resume needs a session id");
    assert_eq!(ask(&mut f, "workbench.resume", json!({ "session": "nope" })).unwrap_err(), "no session nope in the scanned worktrees");
    let resumed = ask(&mut f, "workbench.resume", json!({ "session": id })).unwrap();
    let continued = f.api.hosting.store.for_session(id).unwrap();
    assert_eq!(
        resumed,
        json!({ "session": format!("claudeCode:{id}"), "command": format!("claude --resume {id}"), "page": format!("terminal(id: {})", continued.id) })
    );
    assert_eq!(
        (continued.cwd.clone(), continued.command.as_deref(), continued.title()),
        (baboon_core::sessions::canonical(&text(&web)), Some(format!("claude --resume {id}").as_str()), "tidy the tabs".to_string())
    );
    // Asked again, the terminal already continuing it is typed into, not doubled.
    ask(&mut f, "workbench.resume", json!({ "session": id })).unwrap();
    assert_eq!(f.api.hosting.store.terminals().len(), 2);
    // A closed terminal's page goes from every pane, and its shell with it.
    f.api.close_terminal(&continued.id.clone());
    let after = ask(&mut f, "workbench.open", json!({ "pod": "tabs" })).unwrap()["page"].as_str().unwrap().to_string();
    assert!(!after.contains(&continued.id), "{after}");
    assert_eq!(f.api.hosting.store.terminals().len(), 1);
    f.api.close_terminal(&hosted.id.clone());
    let after = ask(&mut f, "workbench.open", json!({ "pod": "tabs" })).unwrap()["page"].as_str().unwrap().to_string();
    assert!(!after.contains("terminal("), "{after}");
    f.api.hosting.store.close_all();

    // A folder inside a pod opens the pod; a main checkout opens on its own, named as one.
    let around = ask(&mut f, "workbench.open", json!({ "path": text(&web) })).unwrap();
    assert_eq!((&around["workbench"], &around["page"]), (&json!("Tabs"), &absolute["page"]));
    let checkout = text(&f.path("api"));
    let main = ask(&mut f, "workbench.open", json!({ "path": checkout, "page": "graph" })).unwrap();
    assert_eq!(
        main,
        json!({ "workbench": "api · main checkout", "worktrees": [text(&f.path("api"))], "page": format!("graph(path: {:?})", text(&f.path("api"))) })
    );

    // The strip is in the state file under the keys either app reads, with each tab's panes.
    let saved = f.saved();
    assert_eq!(saved["tabs"].as_array().unwrap().len(), 2);
    assert_eq!(saved["tabs"][0]["pod"]["slug"], "tabs");
    assert_eq!(saved["activeTab"], json!({ "worktree": { "path": text(&f.path("api")) } }));
    assert_eq!(saved["openWorkbenches"], saved["tabs"]);
    let pod_panes = &saved["tabLayouts"][0]["layout"]["root"]["pane"]["_0"];
    assert_eq!(pod_panes["tabs"].as_array().unwrap().len(), 5, "the Overview, both worktrees' changes and the two files");
    assert_eq!(pod_panes["page"], json!({ "file": { "path": text(&web.join("README.md")) } }));

    // Closing the tab showing goes back to the one before it; with none left, the main pages.
    assert_eq!(ask(&mut f, "workbench.close", json!({})).unwrap(), json!({ "closed": true }));
    assert_eq!(f.saved()["activeTab"]["pod"]["slug"], "tabs");
    ask(&mut f, "workbench.close", json!({})).unwrap();
    ask(&mut f, "workbench.close", json!({})).unwrap();
    let saved = f.saved();
    assert_eq!((saved["tabs"].clone(), saved.get("activeTab").cloned()), (json!([]), None));
}

#[test]
fn every_project_in_scope_lists_its_pods_and_a_row_from_another_is_acted_on_by_its_path() {
    use baboon_core::pods_page::ProjectScope;
    let mut f = Fixture::new("scope");
    // A second root with one repository and a worktree made by hand, the way a pod is.
    let other = f.root.parent().unwrap().join("other");
    make_repo(&other, "svc");
    std::fs::create_dir_all(other.join("svc.worktrees")).unwrap();
    let hand_made = other.join("svc.worktrees/svc.demo-2");
    git(&other.join("svc"), &["worktree", "add", "-q", "-b", "me/demo-2", hand_made.to_str().unwrap()]);
    let mut state = f.saved();
    state["projects"].as_array_mut().unwrap().push(json!({
        "id": "22222222-2222-2222-2222-222222222222", "name": "B", "rootPath": other, "createdAt": "2026-12-18T00:00:00Z",
        "fetchBeforeCreate": false, "worktreesSuffix": ".worktrees", "repos": [{ "name": "svc" }]
    }));
    std::fs::write(f.home.join("state.json"), serde_json::to_vec(&state).unwrap()).unwrap();
    f.reopen();
    let made = f.call("create_pod", json!({ "name": "demo-1", "repos": ["api"] })).unwrap();
    assert_eq!(made["failed"], false, "{made}");
    let b: uuid::Uuid = "22222222-2222-2222-2222-222222222222".parse().unwrap();

    // The default scope is the current project alone; B has not even been scanned.
    let engine = &f.api.engine;
    assert_eq!(engine.project_scope(), ProjectScope::Current);
    assert_eq!(engine.pod_groups().iter().map(|group| group.project.name.as_str()).collect::<Vec<_>>(), ["Demo"]);
    assert!(engine.scan_of(b).is_none());

    // Every project: in the switcher's order, each with its own pods, a detected one recorded.
    f.api.engine.set_project_scope(ProjectScope::All);
    f.api.engine.refresh();
    let engine = &f.api.engine;
    let groups = engine.pod_groups();
    assert_eq!(groups.iter().map(|group| group.project.name.as_str()).collect::<Vec<_>>(), ["Demo", "B"]);
    assert_eq!(groups[0].pods.iter().map(|pod| pod.slug.as_str()).collect::<Vec<_>>(), ["demo-1"]);
    assert_eq!(groups[1].pods.iter().map(|pod| pod.slug.as_str()).collect::<Vec<_>>(), ["demo-2"]);
    assert_eq!(
        engine.state.pods.iter().filter(|record| record.project_id == b).map(|record| record.slug.as_str()).collect::<Vec<_>>(),
        ["demo-2"]
    );

    // A row from B is acted on while Demo is current: lookups go by path, not by the switcher.
    let worktree = groups[1].pods[0].members[0].worktree.clone();
    assert_eq!(engine.pod_of_worktree(&worktree.path).map(|pod| pod.slug.as_str()), Some("demo-2"));
    assert_eq!(engine.project_of_worktree(&worktree.path).map(|project| project.id), Some(b));
    let api_main = f.path("api").to_string_lossy().to_string();
    assert_eq!(engine.project_of_worktree(&api_main).map(|project| project.name.as_str()), Some("Demo"));
    f.api.engine.delete_worktree(&worktree, false, &baboon_core::operations::Log::silent(), &mut |_| {}).unwrap();
    assert!(!hand_made.exists());
    f.api.engine.refresh();
    let groups = f.api.engine.pod_groups();
    assert!(groups[1].pods.is_empty(), "B keeps its (now empty) group; the pod's record went with its last member");
    assert_eq!(groups[0].pods.iter().map(|pod| pod.slug.as_str()).collect::<Vec<_>>(), ["demo-1"], "Demo was not touched");

    // The Repositories page follows the same scope, grouped and filtered per project.
    let engine = &f.api.engine;
    let groups = engine.repo_groups();
    assert_eq!(groups.iter().map(|group| group.project.name.as_str()).collect::<Vec<_>>(), ["Demo", "B"]);
    assert_eq!(groups[0].entries.iter().map(|entry| entry.repo.name.as_str()).collect::<Vec<_>>(), ["api", "web"]);
    assert_eq!(groups[1].entries.iter().map(|entry| entry.repo.name.as_str()).collect::<Vec<_>>(), ["svc"]);
    assert_eq!(groups[1].entries[0].worktrees.len(), 1, "svc's main checkout; its pod worktree was deleted above");
    let searched = baboon_core::repos_page::filtered(&groups, &Default::default(), false, "svc");
    assert_eq!(searched.iter().map(|group| group.project.name.as_str()).collect::<Vec<_>>(), ["B"]);
}

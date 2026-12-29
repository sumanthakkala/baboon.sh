//! `baboon`: Baboon.sh from the command line, and its MCP server for agents. Every command acts
//! through the running app over its socket; when nothing answers, the server beside this
//! binary is started.

use baboon_ipc::{framing, mcp::Bridge, Client, IpcError};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};
use std::time::Duration;

const USAGE: &str = r#"baboon — Baboon.sh from the command line (and MCP server for agents)

USAGE
  baboon status                              app reachable? version, socket, permissions
  baboon projects [--json]                   projects and their repositories
  baboon project add <folder> [--name N]     add a project: a folder that holds git repositories
  baboon pods [--project P] [--json]         pods with worktree paths, branches, status
  baboon pod get <slug|DEMO-123> [--json]     one pod (paths to work in)
  baboon pod create <DEMO-123|name> [--repos a,b] [--branch B] [--base main] [--slug S] [--project P] [--open] [--json]
  baboon pod rename <pod> <name> [--project P]  what the pod is called; its folders and branch stay
  baboon pod add-repo <pod> <repo>
  baboon pod delete <pod> [--branches] [--sessions] [--nested] [--keep-running]
  baboon pod open|minimize|restore|close <pod>
  baboon pod terminal <pod> [--app Ghostty]  a terminal in each worktree of the pod (its own tab group)
  baboon repo new <name> [--owner LOGIN] [--public] [--ssh] [--template readme|agent-ready|empty] [--description D]
                [--branch main] [--pod NAME] [--pod-branch B] [--no-pod] [--default] [--adopt] [--project P] [--open] [--json]
                                           a repository (and on GitHub with --owner), then a pod to work in
  baboon repo clone <owner/name|URL> [--folder F] [--ssh] [--pod NAME] [--pod-branch B] [--no-pod] [--default] [--project P] [--open] [--json]
                                           clone from GitHub into the project, then a pod to work in
  baboon github repos [query] [--owner LOGIN] [--forks] [--archived] [--json]
                                           your repositories on GitHub, and where each is cloned here
  baboon refresh [--project P]
  baboon linear search [query]              Linear issues (yours when no query)
  baboon jira search [query]                Jira issues (yours when no query)
  baboon update [--install] [--json]         check GitHub releases; --install updates and restarts the app
  baboon windows [--json]                    every Cursor / terminal window the app tracks, and its worktree
  baboon sessions [--pod P] [--json]         coding-agent sessions in the pod's (or every) worktree: running or not, titles, resume lines
  baboon servers [--pod P] [--json]          localhost ports listened on inside the worktrees
  baboon workbench <pod|path> [--changes|--graph|--files|--file <path>]  open the app's Workbench on a pod or worktree
  baboon mcp                                 run the MCP server over stdio (for Claude Code, Codex, Crush, …)
  baboon tools                               print the MCP tool definitions
  baboon call <method> [json]                any socket method with JSON params (workbench.open, workbench.resume, …)
  baboon quit                                stop the server

HOOK UP AN AGENT
  claude mcp add -s user baboon-sh -- "<path to this binary>" mcp
  codex  mcp add baboon-sh -- "<path to this binary>" mcp
  crush  add to ~/.config/crush/crush.json:
         "mcp": { "baboon-sh": { "type": "stdio", "command": "<path to this binary>", "args": ["mcp"] } }

If Baboon.sh is not running, baboon starts it."#;

/// Flags that take the next word as their value; every other `--word` is a switch.
const VALUE_FLAGS: [&str; 14] = [
    "repos",
    "branch",
    "base",
    "slug",
    "project",
    "app",
    "pod",
    "file",
    "owner",
    "template",
    "description",
    "pod-branch",
    "folder",
    "name",
];

#[derive(Default)]
struct Args {
    positional: Vec<String>,
    flags: BTreeMap<String, String>,
    switches: BTreeSet<String>,
}

impl Args {
    fn parse(raw: Vec<String>) -> Args {
        let mut args = Args::default();
        let mut i = 0;
        while i < raw.len() {
            let word = &raw[i];
            if let Some(key) = word.strip_prefix("--") {
                if let Some((name, value)) = key.split_once('=') {
                    args.flags.insert(name.to_string(), value.to_string());
                } else if i + 1 < raw.len() && !raw[i + 1].starts_with("--") && VALUE_FLAGS.contains(&key) {
                    args.flags.insert(key.to_string(), raw[i + 1].clone());
                    i += 1;
                } else {
                    args.switches.insert(key.to_string());
                }
            } else {
                args.positional.push(word.clone());
            }
            i += 1;
        }
        args
    }

    fn json(&self) -> bool {
        self.has("json")
    }

    fn has(&self, switch: &str) -> bool {
        self.switches.contains(switch)
    }

    fn at(&self, index: usize) -> &str {
        self.positional.get(index).map(String::as_str).unwrap_or("")
    }

    /// Copies the flags named into tool arguments under the same names.
    fn carry(&self, into: &mut Map<String, Value>, names: &[&str]) {
        for name in names {
            if let Some(value) = self.flags.get(*name) {
                into.insert(name.to_string(), json!(value));
            }
        }
    }
}

fn fail(message: &str) -> ! {
    eprintln!("baboon: {message}");
    exit(1)
}

fn print_json(value: &Value) {
    println!("{}", framing::pretty(value));
}

/// What starts Baboon.sh for this copy of the command.
#[derive(Debug, PartialEq)]
enum Launch {
    /// The app this command ships inside (…/Baboon.sh.app/Contents/MacOS/baboon), opened in
    /// the background: the bundle carries no separate server.
    App(PathBuf),
    /// A build folder's `baboond`, beside this binary.
    Server(PathBuf),
}

fn launcher(exe: &Path) -> Launch {
    let bundle = exe.parent().and_then(Path::parent).and_then(Path::parent);
    // On Linux the app is a program beside this one, and needs a desktop to open on.
    let app = exe.with_file_name("baboon-app");
    let desktop = ["DISPLAY", "WAYLAND_DISPLAY"].iter().any(|name| std::env::var_os(name).is_some());
    if cfg!(target_os = "linux") && desktop && app.is_file() {
        return Launch::Server(app);
    }
    match bundle {
        Some(bundle) if bundle.extension().is_some_and(|ext| ext == "app") => Launch::App(bundle.to_path_buf()),
        _ => Launch::Server(exe.with_file_name("baboond")),
    }
}

/// Starts Baboon.sh, detached from this terminal.
fn launch_server() -> Result<(), IpcError> {
    let me = std::env::current_exe().and_then(std::fs::canonicalize).map_err(|e| IpcError::new(e.to_string()))?;
    match launcher(&me) {
        Launch::App(bundle) => {
            let status = Command::new("/usr/bin/open")
                .arg("-g")
                .arg(&bundle)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map_err(|e| IpcError::new(format!("cannot start Baboon.sh: {e}")))?;
            if status.success() {
                Ok(())
            } else {
                Err(IpcError::new(format!("cannot start Baboon.sh: open exited with {status}")))
            }
        }
        Launch::Server(server) => {
            if !server.is_file() {
                return Err(IpcError::new(format!("cannot start Baboon.sh: {} is not there", server.display())));
            }
            Command::new(server)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .process_group(0)
                .spawn()
                .map(|_| ())
                .map_err(|e| IpcError::new(format!("cannot start Baboon.sh: {e}")))
        }
    }
}

fn connected() -> Client {
    let mut client = Client::default();
    if let Err(error) = client.ensure_running(Duration::from_secs(30), launch_server, |line| eprintln!("{line}")) {
        fail(&error.0);
    }
    client
}

const LONG: Duration = Duration::from_secs(900);

fn request(method: &str, params: Value) -> Value {
    connected().call(method, params, LONG).unwrap_or_else(|e| fail(&e.0))
}

fn call(tool: &str, arguments: Map<String, Value>) -> Value {
    request("mcp.call", json!({ "name": tool, "arguments": arguments }))
}

fn s<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

fn n(value: &Value, key: &str) -> i64 {
    value.get(key).and_then(Value::as_i64).unwrap_or(0)
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

/// A path's last component, as Foundation's `lastPathComponent` gives it.
fn last_component(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path)
}

fn truthy(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn describe_pod(pod: &Value) -> String {
    let mut lines = Vec::new();
    let issues: Vec<&str> = list(pod, "issues").iter().map(|i| s(i, "identifier")).filter(|i| !i.is_empty()).collect();
    let windows = pod.get("windows").cloned().unwrap_or(Value::Null);
    let (open, minimized) = (n(&windows, "open"), n(&windows, "minimized"));
    let state = if open == 0 {
        ""
    } else if minimized == open {
        "  [minimized]"
    } else {
        "  [open]"
    };
    let tickets = if issues.is_empty() { String::new() } else { format!("{}  ", issues.join(",")) };
    lines.push(format!("{}  {tickets}{}{state}", s(pod, "slug"), s(pod, "name")));
    if let Some(branch) = pod.get("branch").and_then(Value::as_str) {
        lines.push(format!("    branch  {branch}"));
    }
    for worktree in list(pod, "worktrees") {
        let mut status = Vec::new();
        if n(worktree, "changedFiles") > 0 {
            status.push(format!("{} changed", n(worktree, "changedFiles")));
        }
        if n(worktree, "ahead") > 0 {
            status.push(format!("↑{}", n(worktree, "ahead")));
        }
        if n(worktree, "behind") > 0 {
            status.push(format!("↓{}", n(worktree, "behind")));
        }
        let status = if status.is_empty() { String::new() } else { format!("  ({})", status.join(", ")) };
        lines.push(format!("    {}  {}{status}", s(worktree, "repo"), s(worktree, "path")));
    }
    if truthy(pod, "missingOnDisk") {
        lines.push("    (worktrees missing on disk)".into());
    }
    lines.join("\n")
}

fn mark(status: &str) -> &'static str {
    match status {
        "done" => "✓",
        "failed" => "✗",
        _ => "…",
    }
}

fn describe_steps(steps: &[Value]) -> String {
    steps
        .iter()
        .map(|step| {
            let error = s(step, "error");
            let log: Vec<String> = list(step, "log").iter().filter_map(Value::as_str).map(|l| format!("      {l}")).collect();
            let error = if error.is_empty() { String::new() } else { format!(": {error}") };
            format!("  {} {}{error}\n{}", mark(s(step, "status")), s(step, "repo"), log.join("\n"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The MCP stdio server: JSON-RPC in on stdin, out on stdout, tools answered by the app.
fn run_mcp() {
    let mut client = Client::default();
    let mut bridge = Bridge::new(move |method: &str, params: Value| {
        client.ensure_running(Duration::from_secs(30), launch_server, |line| eprintln!("baboon: {line}"))?;
        client.call(method, params, LONG)
    });
    let stdout = std::io::stdout();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let reply = match framing::decode(trimmed.as_bytes()) {
            Ok(message) => bridge.handle(&message),
            Err(_) => Some(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "parse error" } })),
        };
        if let Some(reply) = reply {
            let mut out = stdout.lock();
            let _ = out.write_all(&framing::encode(&reply));
            let _ = out.flush();
        }
    }
}

fn status() {
    let mut client = Client::default();
    let path = client.socket_path.display().to_string();
    match client.call("ping", json!({}), Duration::from_secs(3)) {
        Ok(info) => {
            let yes_no = |key: &str, yes: &'static str, no: &'static str| if truthy(&info, key) { yes } else { no };
            println!("Baboon.sh {} is running (pid {})", s(&info, "version"), n(&info, "pid"));
            println!("socket        {path}");
            if cfg!(target_os = "macos") {
                println!("accessibility {}", yes_no("accessibility", "granted", "not granted (window toggling disabled)"));
            }
            println!("linear        {}", yes_no("linear", "connected", "not connected"));
            println!("jira          {}", yes_no("jira", "connected", "not connected"));
        }
        Err(_) if client.is_listening() => {
            println!("{}", Client::not_responding_message());
            println!("socket        {path}");
        }
        Err(_) => println!("Baboon.sh is not running (socket {path}); any command will start it."),
    }
}

fn pod_command(args: &Args) {
    let (sub, target) = (args.at(1), args.at(2));
    let mut a = Map::new();
    args.carry(&mut a, &["project"]);
    match sub {
        "get" => {
            if target.is_empty() {
                fail("usage: baboon pod get <slug|DEMO-123>");
            }
            a.insert("pod".into(), json!(target));
            let result = call("get_pod", a);
            if args.json() {
                print_json(&result);
            } else {
                println!("{}", describe_pod(&result));
            }
        }
        "create" => {
            if target.is_empty() {
                fail("usage: baboon pod create <DEMO-123|name> [--repos a,b]");
            }
            let looks_like_ticket = target.rsplit_once('-').is_some_and(|(team, number)| {
                team.starts_with(|c: char| c.is_ascii_alphabetic())
                    && team.chars().all(|c| c.is_ascii_alphanumeric())
                    && !number.is_empty()
                    && number.chars().all(|c| c.is_ascii_digit())
            });
            a.insert(if looks_like_ticket { "ticket" } else { "name" }.into(), json!(target));
            if let Some(repos) = args.flags.get("repos") {
                a.insert("repos".into(), json!(repos.split(',').map(str::trim).collect::<Vec<_>>()));
            }
            args.carry(&mut a, &["branch", "base", "slug"]);
            if args.has("open") {
                a.insert("open".into(), json!(true));
            }
            let result = call("create_pod", a);
            if args.json() {
                print_json(&result);
                return;
            }
            if let Some(pod) = result.get("pod") {
                println!("{}", describe_pod(pod));
            }
            println!("{}", describe_steps(list(&result, "steps")));
            for warning in list(&result, "warnings") {
                println!("  ! {}", warning.as_str().unwrap_or(""));
            }
            if truthy(&result, "failed") {
                exit(2);
            }
        }
        "add-repo" => {
            if args.positional.len() <= 3 {
                fail("usage: baboon pod add-repo <pod> <repo>");
            }
            a.insert("pod".into(), json!(target));
            a.insert("repo".into(), json!(args.at(3)));
            let result = call("add_repo_to_pod", a);
            if args.json() {
                print_json(&result);
            } else if let Some(pod) = result.get("pod") {
                println!("{}", describe_pod(pod));
                println!("{}", describe_steps(list(&result, "steps")));
            }
        }
        "rename" => {
            if args.positional.len() <= 3 {
                fail("usage: baboon pod rename <pod> <name> [--project P]");
            }
            let mut params = Map::new();
            params.insert("pod".into(), json!(target));
            params.insert("name".into(), json!(args.positional[3..].join(" ")));
            args.carry(&mut params, &["project"]);
            let result = request("pod.rename", Value::Object(params));
            println!("{} is \"{}\"", s(&result, "slug"), s(&result, "name"));
        }
        "delete" => {
            if target.is_empty() {
                fail("usage: baboon pod delete <pod> [--branches] [--sessions] [--nested] [--keep-running]");
            }
            a.insert("pod".into(), json!(target));
            if args.has("branches") {
                a.insert("delete_branches".into(), json!(true));
            }
            // Everything running in the folders stops first unless asked to be left alone.
            if args.has("keep-running") {
                a.insert("stop_running".into(), json!(false));
            }
            if args.has("sessions") {
                a.insert("delete_sessions".into(), json!(true));
            }
            if args.has("nested") {
                a.insert("delete_nested_pods".into(), json!(true));
            }
            print_json(&call("delete_pod", a));
        }
        "terminal" => {
            if target.is_empty() {
                fail("usage: baboon pod terminal <pod> [--app Name]");
            }
            let mut params = Map::new();
            params.insert("pod".into(), json!(target));
            args.carry(&mut params, &["app"]);
            print_json(&request("terminal.open", Value::Object(params)));
        }
        "open" | "minimize" | "restore" | "close" => {
            if target.is_empty() {
                fail(&format!("usage: baboon pod {sub} <pod>"));
            }
            a.insert("pod".into(), json!(target));
            print_json(&call(&format!("{sub}_pod"), a));
        }
        other => fail(&format!("unknown pod command {other}\n\n{USAGE}")),
    }
}

fn repo_command(args: &Args) {
    let sub = args.at(1);
    if !["new", "clone"].contains(&sub) || args.positional.len() <= 2 {
        fail("usage: baboon repo new <name> [--owner LOGIN] [--public] [--template readme|agent-ready|empty] [--pod NAME] [--no-pod] [--open]\n       baboon repo clone <owner/name|URL> [--folder F] [--ssh] [--pod NAME] [--no-pod] [--open]");
    }
    let new = sub == "new";
    let mut a = Map::new();
    a.insert(if new { "name" } else { "repo" }.into(), json!(args.at(2)));
    args.carry(&mut a, &["project"]);
    if new {
        if let Some(owner) = args.flags.get("owner") {
            a.insert("owner".into(), json!(owner));
            a.insert("visibility".into(), json!(if args.has("public") { "public" } else { "private" }));
        }
        args.carry(&mut a, &["template", "description", "branch"]);
        if args.has("adopt") {
            a.insert("adopt_existing_files".into(), json!(true));
        }
    } else {
        args.carry(&mut a, &["folder"]);
    }
    if args.has("ssh") {
        a.insert("ssh".into(), json!(true));
    }
    if args.has("no-pod") {
        a.insert("no_pod".into(), json!(true));
    } else if args.flags.contains_key("pod") || args.flags.contains_key("pod-branch") {
        let mut pod = Map::new();
        if let Some(name) = args.flags.get("pod") {
            pod.insert("name".into(), json!(name));
        }
        if let Some(branch) = args.flags.get("pod-branch") {
            pod.insert("branch".into(), json!(branch));
        }
        a.insert("pod".into(), Value::Object(pod));
    }
    if args.has("default") {
        a.insert("include_by_default".into(), json!(true));
    }
    if args.has("open") {
        a.insert("open".into(), json!(true));
    }
    let result = call(if new { "create_repo" } else { "clone_repo" }, a);
    if args.json() {
        print_json(&result);
        return;
    }
    println!("{}  {}", s(&result, "repo"), s(&result, "path"));
    if let Some(url) = result.get("github_url").and_then(Value::as_str) {
        println!("    github  {url}");
    }
    if let Some(pod) = result.get("pod").filter(|p| p.is_object()) {
        println!("{}", describe_pod(pod));
    }
    for step in list(&result, "steps") {
        println!("  {} {}", mark(s(step, "status")), s(step, "step"));
        for line in s(step, "error").lines() {
            println!("      {line}");
        }
    }
    for warning in list(&result, "warnings") {
        println!("  ! {}", warning.as_str().unwrap_or(""));
    }
    if truthy(&result, "failed") {
        exit(2);
    }
}

fn main() {
    let args = Args::parse(std::env::args().skip(1).collect());
    let command = if args.positional.is_empty() { "help" } else { args.at(0) };
    match command {
        "help" | "-h" => println!("{USAGE}"),
        _ if args.has("help") => println!("{USAGE}"),
        "version" => println!("{}", baboon_ipc::VERSION),
        _ if args.has("version") => println!("{}", baboon_ipc::VERSION),
        "mcp" => run_mcp(),
        "tools" => print_json(&request("mcp.tools", json!({}))),
        "status" => status(),
        "quit" => {
            let mut client = Client::default();
            if !client.is_reachable() {
                println!("Baboon.sh is not running.");
            } else if let Err(error) = client.call("app.quit", json!({}), Duration::from_secs(5)) {
                fail(&error.0);
            }
        }
        "projects" => {
            let result = call("list_projects", Map::new());
            if args.json() {
                print_json(&result);
                return;
            }
            for project in result.as_array().map(Vec::as_slice).unwrap_or(&[]) {
                let repos: Vec<String> = list(project, "repos")
                    .iter()
                    .map(|r| if truthy(r, "default") { format!("{}*", s(r, "name")) } else { s(r, "name").to_string() })
                    .collect();
                let selected = if truthy(project, "selected") { " (selected)" } else { "" };
                println!("{}{selected}  {}", s(project, "name"), s(project, "root"));
                println!("    repos: {}  (* = default)", repos.join(", "));
            }
        }
        "project" => {
            if args.at(1) != "add" || args.at(2).is_empty() {
                fail("usage: baboon project add <folder> [--name N]");
            }
            let mut params = Map::new();
            let folder =
                std::fs::canonicalize(args.at(2)).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| args.at(2).to_string());
            params.insert("root".into(), json!(folder));
            args.carry(&mut params, &["name"]);
            let project = request("project.add", Value::Object(params));
            if args.json() {
                print_json(&project);
            } else {
                let repos: Vec<&str> = list(&project, "repos").iter().map(|r| s(r, "name")).collect();
                println!("{}  {}", s(&project, "name"), s(&project, "root"));
                println!("    repos: {}", if repos.is_empty() { "none found".to_string() } else { repos.join(", ") });
            }
        }
        "pods" => {
            let mut a = Map::new();
            args.carry(&mut a, &["project"]);
            let result = call("list_pods", a);
            if args.json() {
                print_json(&result);
                return;
            }
            let pods = result.as_array().map(Vec::as_slice).unwrap_or(&[]);
            if pods.is_empty() {
                println!("No pods.");
            }
            for pod in pods {
                println!("{}\n", describe_pod(pod));
            }
        }
        "pod" => pod_command(&args),
        "repo" => repo_command(&args),
        "github" => {
            if args.at(1) != "repos" {
                fail("usage: baboon github repos [query] [--owner LOGIN] [--forks] [--archived]");
            }
            let mut a = Map::new();
            a.insert("limit".into(), json!(1000));
            if args.positional.len() > 2 {
                a.insert("query".into(), json!(args.positional[2..].join(" ")));
            }
            args.carry(&mut a, &["owner"]);
            if args.has("forks") {
                a.insert("include_forks".into(), json!(true));
            }
            if args.has("archived") {
                a.insert("include_archived".into(), json!(true));
            }
            let result = call("list_github_repos", a);
            if args.json() {
                print_json(&result);
                return;
            }
            let repos = result.as_array().map(Vec::as_slice).unwrap_or(&[]);
            if repos.is_empty() {
                println!("No repositories.");
            }
            for repo in repos {
                let here: Vec<String> = list(repo, "cloned")
                    .iter()
                    .filter(|c| c.get("project").is_some_and(Value::is_string) && c.get("folder").is_some_and(Value::is_string))
                    .map(|c| format!("{} in {}", s(c, "folder"), s(c, "project")))
                    .collect();
                let flags: Vec<&str> = ["private", "fork", "archived"].into_iter().filter(|flag| truthy(repo, flag)).collect();
                let flags = if flags.is_empty() { String::new() } else { format!("  ({})", flags.join(", ")) };
                let here = if here.is_empty() { String::new() } else { format!("  ✓ {}", here.join(", ")) };
                println!("{}{flags}{here}", s(repo, "repo"));
                if !s(repo, "description").is_empty() {
                    println!("    {}", s(repo, "description"));
                }
            }
        }
        "update" => {
            let info = request("update.check", json!({}));
            if args.json() && !args.has("install") {
                print_json(&info);
                return;
            }
            let current = info.get("current").and_then(Value::as_str).unwrap_or("?");
            let Some(available) = info.get("available").filter(|a| a.is_object()) else {
                println!("Up to date: Baboon.sh {current}. {}", s(&info, "status"));
                return;
            };
            let wanted = available.get("version").and_then(Value::as_str).unwrap_or("?");
            println!("Baboon.sh {wanted} is available (installed: {current})");
            let notes = s(available, "notes").trim();
            if !notes.is_empty() {
                println!();
                println!("{}", notes.lines().map(|l| format!("  {l}")).collect::<Vec<_>>().join("\n"));
                println!();
            }
            if let Some(url) = available.get("url").and_then(Value::as_str) {
                println!("  {url}");
            }
            if !args.has("install") {
                println!("Run `baboon update --install` to install it (the app restarts).");
                return;
            }
            request("update.install", json!({}));
            println!("Updating… the app will restart.");
            let deadline = std::time::Instant::now() + Duration::from_secs(180);
            let mut client = Client::default();
            while std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_secs(2));
                if let Ok(ping) = client.call("ping", json!({}), Duration::from_secs(3)) {
                    if s(&ping, "version") == wanted {
                        println!("Baboon.sh {wanted} is running (pid {}).", n(&ping, "pid"));
                        return;
                    }
                    let status = client.call("update.status", json!({}), Duration::from_secs(3)).unwrap_or_default();
                    if let Some(problem) = status.get("problem").and_then(Value::as_str) {
                        fail(&format!("not updated: {problem}"));
                    }
                }
            }
            fail(&format!("the app did not come back as {wanted} within 3 minutes; check Settings → Updates in the app"));
        }
        "windows" => {
            let result = request("windows.list", json!({}));
            if args.json() {
                print_json(&result);
                return;
            }
            let windows = result.as_array().map(Vec::as_slice).unwrap_or(&[]);
            if windows.is_empty() {
                println!("No windows (is Accessibility granted, and Cursor or the chosen terminal running?)");
            }
            for w in windows {
                // The worktree it matched, and (when the window's folder is known outright rather
                // than by name) the folder it shows — the two differ only while a match is by name.
                let worktree = w.get("worktree").and_then(Value::as_str).unwrap_or("-");
                let known = w.get("path").and_then(Value::as_str).map(|p| format!(" (shows {p})")).unwrap_or(" (by name)".into());
                let app = w.get("app").and_then(Value::as_str).unwrap_or("?");
                let minimized = if truthy(w, "minimized") { "[min] " } else { "" };
                println!("{app}  {minimized}{worktree}{known}  ←  \"{}\"", s(w, "title"));
            }
        }
        "workbench" => {
            let target = args.at(1);
            if target.is_empty() {
                fail("usage: baboon workbench <pod|path> [--changes|--graph|--files|--file <path>]");
            }
            let mut a = Map::new();
            if target.starts_with('/') || target.starts_with('~') {
                a.insert("path".into(), json!(baboon_ipc::expand_tilde(target).to_string_lossy()));
            } else {
                a.insert("pod".into(), json!(target));
            }
            for page in ["changes", "graph", "files"] {
                if args.has(page) {
                    a.insert("page".into(), json!(page));
                }
            }
            if let Some(file) = args.flags.get("file") {
                a.insert("page".into(), json!("file"));
                a.insert("file".into(), json!(baboon_ipc::expand_tilde(file).to_string_lossy()));
            }
            print_json(&request("workbench.open", Value::Object(a)));
        }
        "refresh" => {
            let mut a = Map::new();
            args.carry(&mut a, &["project"]);
            print_json(&call("refresh", a));
        }
        "sessions" => {
            let mut a = Map::new();
            args.carry(&mut a, &["pod", "project"]);
            let result = call("list_sessions", a);
            if args.json() {
                print_json(&result);
                return;
            }
            let sessions = result.as_array().map(Vec::as_slice).unwrap_or(&[]);
            if sessions.is_empty() {
                println!("No agent sessions found in the worktrees.");
            }
            for session in sessions {
                let state = s(session, "state");
                let host = session.get("host").and_then(Value::as_str).map(|h| format!(" in {h}")).unwrap_or_default();
                let compactions = n(session, "compactions");
                let compactions = if compactions > 0 { format!("  compacted {compactions}×") } else { String::new() };
                let context = session
                    .get("context")
                    .filter(|c| c.get("used").is_some_and(Value::is_i64))
                    .map(|c| match c.get("fraction").and_then(Value::as_f64) {
                        Some(fraction) => {
                            let about = if truthy(c, "window_reported") { "" } else { "≈" };
                            format!("  context {about}{}%", (fraction * 100.0).round() as i64)
                        }
                        None => format!("  context {} tokens", n(c, "used")),
                    })
                    .unwrap_or_default();
                let mark = if state == "ended" { "○" } else { "●" };
                println!(
                    "{mark} {}  {}  {}  [{state}{host}]{context}{compactions}\n    {}",
                    s(session, "provider"),
                    last_component(s(session, "worktree")),
                    s(session, "title"),
                    s(session, "resume_command")
                );
            }
        }
        "servers" => {
            let mut a = Map::new();
            args.carry(&mut a, &["pod", "project"]);
            let result = call("list_servers", a);
            if args.json() {
                print_json(&result);
                return;
            }
            let servers = result.as_array().map(Vec::as_slice).unwrap_or(&[]);
            if servers.is_empty() {
                println!("Nothing is listening inside the worktrees.");
            }
            for server in servers {
                println!(
                    "{}  {}  {}  (pid {})",
                    s(server, "url"),
                    last_component(s(server, "worktree")),
                    s(server, "command"),
                    n(server, "pid")
                );
            }
        }
        "linear" | "jira" => {
            // `baboon linear search foo` / `baboon jira search foo`; the word "search" is optional.
            let query = args.positional[1..].iter().map(String::as_str).filter(|w| *w != "search").collect::<Vec<_>>().join(" ");
            let mut a = Map::new();
            a.insert("query".into(), json!(query));
            let result = call(if command == "jira" { "search_jira" } else { "search_linear" }, a);
            if args.json() {
                print_json(&result);
                return;
            }
            let issues = result.as_array().map(Vec::as_slice).unwrap_or(&[]);
            if issues.is_empty() {
                println!(
                    "{}",
                    if query.is_empty() {
                        "No open issues assigned to you.".to_string()
                    } else {
                        format!("No issues match “{query}”.")
                    }
                );
            }
            for issue in issues {
                println!("{}  {}  [{}]", s(issue, "identifier"), s(issue, "title"), s(issue, "state"));
            }
        }
        "call" => {
            if args.at(1).is_empty() {
                fail("usage: baboon call <method> [json-params]");
            }
            let params = match args.positional.get(2) {
                Some(raw) => match serde_json::from_str::<Value>(raw) {
                    Ok(value) if value.is_object() => value,
                    _ => fail("params must be a JSON object"),
                },
                None => json!({}),
            };
            print_json(&request(args.at(1), params));
        }
        other => fail(&format!("unknown command {other}\n\n{USAGE}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_inside_the_app_opens_the_app_and_a_build_folders_starts_its_server() {
        assert_eq!(
            launcher(Path::new("/Applications/Baboon.sh.app/Contents/MacOS/baboon")),
            Launch::App(PathBuf::from("/Applications/Baboon.sh.app")),
            "the bundle ships no baboond: asking for one there failed whenever the app was closed"
        );
        assert_eq!(
            launcher(Path::new("/work/baboon.sh/target/release/baboon")),
            Launch::Server(PathBuf::from("/work/baboon.sh/target/release/baboond"))
        );
    }
}

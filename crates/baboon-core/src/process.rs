//! Reads the kernel's process table: every process of this user with its working directory,
//! command line and the TCP ports it listens on. This is how a shell opened in a worktree from
//! any terminal, a dev server an agent started, or the agent itself is noticed — nothing has to
//! register with the app.
//!
//! All of it is asked of the kernel (`native`), no subprocess: a full pass over several hundred
//! processes takes milliseconds, cheap enough to run every couple of seconds.

use crate::canonical_path;
use std::collections::HashMap;

/// A process running with its working directory inside a worktree: a shell someone opened
/// there, a dev server, a build, a test run.
#[derive(Debug, Clone, PartialEq)]
pub struct WorktreeProcess {
    pub pid: i32,
    pub parent_pid: i32,
    /// The short process name the kernel keeps (16 chars): `node`, `zsh`, `next-server`.
    pub name: String,
    pub executable: String,
    /// The full command line, when it could be read; empty for a process that hides it.
    pub arguments: Vec<String>,
    pub cwd: String,
    /// Seconds since 1970.
    pub started_at: f64,
    /// TCP ports this process is listening on, ascending.
    pub listening_ports: Vec<u16>,
}

const SHELLS: [&str; 8] = ["zsh", "bash", "fish", "sh", "nu", "xonsh", "tcsh", "csh"];
const INTERPRETERS: [&str; 10] = ["node", "python", "python3", "ruby", "perl", "bun", "deno", "sh", "bash", "zsh"];
/// `crush` subcommands that are not a session: they read or change Crush's files and exit.
const CRUSH_ERRANDS: [&str; 14] = [
    "session",
    "sessions",
    "logs",
    "models",
    "projects",
    "stats",
    "schema",
    "login",
    "logout",
    "update-providers",
    "dirs",
    "server",
    "help",
    "completion",
];

/// The coding agents whose sessions the app follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Provider {
    ClaudeCode,
    Codex,
    Droid,
    Crush,
}

impl Provider {
    /// Every provider, in the order the app lists them.
    pub const ALL: [Provider; 4] = [Provider::Codex, Provider::ClaudeCode, Provider::Droid, Provider::Crush];

    pub fn order(self) -> usize {
        Provider::ALL.iter().position(|p| *p == self).unwrap_or(usize::MAX)
    }

    pub fn title(self) -> &'static str {
        match self {
            Provider::ClaudeCode => "Claude Code",
            Provider::Codex => "Codex",
            Provider::Droid => "Droid",
            Provider::Crush => "Crush",
        }
    }

    /// Whether the provider's records say how many tokens were spent.
    pub fn tracks_tokens(self) -> bool {
        matches!(self, Provider::Codex | Provider::ClaudeCode)
    }

    /// Whether they say what was spent in money: worked out from the tokens, or written down
    /// by the CLI itself (Crush).
    pub fn tracks_cost(self) -> bool {
        !matches!(self, Provider::Droid)
    }

    /// The company behind the CLI, for the provider header.
    pub fn vendor(self) -> &'static str {
        match self {
            Provider::Codex => "OpenAI",
            Provider::ClaudeCode => "Anthropic",
            Provider::Droid => "Factory",
            Provider::Crush => "Charm",
        }
    }

    /// The provider's symbol, by its SF Symbols name.
    pub fn icon(self) -> &'static str {
        match self {
            Provider::Codex => "chevron.left.forwardslash.chevron.right",
            Provider::ClaudeCode => "sparkle",
            Provider::Droid => "cpu",
            Provider::Crush => "bolt.heart.fill",
        }
    }

    /// The provider's colour, as RGB hex.
    pub fn accent(self) -> &'static str {
        match self {
            Provider::Codex => "10A37F",
            Provider::ClaudeCode => "D97757",
            Provider::Droid => "7C6CF2",
            Provider::Crush => "E54BD8",
        }
    }

    /// Where the CLI writes the logs this app reads, shown in the provider header and Settings.
    pub fn log_location(self) -> &'static str {
        match self {
            Provider::Codex => "~/.codex/sessions",
            Provider::ClaudeCode => "~/.claude/projects",
            Provider::Droid => "~/.factory/sessions",
            Provider::Crush => "~/.local/share/crush",
        }
    }

    /// Shown wherever the absence of a number needs explaining rather than a blank.
    pub fn missing_tokens_note(self) -> Option<&'static str> {
        match self {
            Provider::Droid => Some("Factory's session logs record turns and models but no token counts, so Droid shows activity rather than spend. Per-token billing lives in your Factory account."),
            Provider::Crush => Some("Crush's database records what each session cost, at the rates of its model catalog, but not the tokens of any call (those go only to its telemetry), so Crush shows turns and dollars rather than tokens. A session's cost is counted on the day it was last active, and a flat-rate plan's sessions cost nothing here."),
            Provider::Codex | Provider::ClaudeCode => None,
        }
    }

    /// The provider a stored name is.
    pub fn from_raw(raw: &str) -> Option<Provider> {
        Provider::ALL.into_iter().find(|p| p.raw() == raw)
    }

    /// The name the API and the state file use.
    pub fn raw(self) -> &'static str {
        match self {
            Provider::ClaudeCode => "claudeCode",
            Provider::Codex => "codex",
            Provider::Droid => "droid",
            Provider::Crush => "crush",
        }
    }
}

fn last_component(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path)
}

impl WorktreeProcess {
    /// Interactive shells are the roots of what the user did by hand in a worktree.
    pub fn is_shell(&self) -> bool {
        SHELLS.contains(&self.name.as_str())
    }

    /// A coding agent's own process. Their children (the shells they spawn) are not agents.
    pub fn agent_provider(&self) -> Option<Provider> {
        let (name, executable) = (self.name.as_str(), self.executable.as_str());
        // Claude Code's binary is named by its version (`2.1.263`) and lives under
        // `.local/share/claude/versions`; older installs run `node …/cli.js` under the name `claude`.
        if name == "claude"
            || executable.contains("/claude/versions/")
            || executable.ends_with("/bin/claude")
            || self.arguments.first().is_some_and(|a| a.ends_with("/claude") || a == "claude")
        {
            return Some(Provider::ClaudeCode);
        }
        if name == "codex" || executable.ends_with("/codex") {
            return Some(Provider::Codex);
        }
        if name == "droid" || executable.ends_with("/droid") || executable.contains("/.factory/bin/") {
            return Some(Provider::Droid);
        }
        // Crush is one Go binary. Only the interactive agent writes a session: `crush session …`,
        // `crush logs` and the other subcommands are quick errands, and `crush server` is a
        // daemon whose clients are the agents.
        if name == "crush" || executable.ends_with("/crush") {
            let subcommand = self.arguments.iter().skip(1).find(|a| !a.starts_with('-'));
            if subcommand.is_some_and(|s| CRUSH_ERRANDS.contains(&s.as_str())) {
                return None;
            }
            return Some(Provider::Crush);
        }
        None
    }

    /// What to call it in a list: the command as typed when known, else the name.
    pub fn command_line(&self) -> String {
        if self.arguments.is_empty() {
            return self.name.clone();
        }
        let quoted: Vec<String> = self.arguments.iter().map(|a| if a.contains(' ') { format!("\"{a}\"") } else { a.clone() }).collect();
        quoted.join(" ")
    }

    /// The command with its interpreter's path trimmed, for a one-line label: `next dev --port 7876`.
    pub fn short_command(&self) -> String {
        if self.arguments.is_empty() {
            return self.name.clone();
        }
        // Absolute paths read badly in a list; keep the last component. (A second `/` makes a
        // path, not a root.)
        let mut parts: Vec<&str> = self
            .arguments
            .iter()
            .map(|a| if a.starts_with('/') && a[1..].contains('/') { last_component(a) } else { a.as_str() })
            .collect();
        // `node /path/next dev` -> `next dev`; the interpreter adds nothing.
        // Before a flag it is what the flag is for: `python3 -m http.server`.
        if parts.len() > 1 && !parts[1].starts_with('-') && INTERPRETERS.contains(&last_component(parts[0])) {
            parts.remove(0);
        }
        parts.join(" ")
    }
}

/// A TCP port something inside a worktree is listening on, with the link to open it.
#[derive(Debug, Clone, PartialEq)]
pub struct WorktreeServer {
    pub port: u16,
    pub pid: i32,
    pub process_name: String,
    pub command: String,
    pub cwd: String,
    pub started_at: f64,
}

impl WorktreeServer {
    pub fn url(&self) -> String {
        format!("http://localhost:{}", self.port)
    }
}

/// Everything live the process scan found for one worktree.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorktreeActivity {
    /// Oldest first.
    pub processes: Vec<WorktreeProcess>,
    /// By port.
    pub servers: Vec<WorktreeServer>,
}

/// Everything found, keyed by the root (as given) each process belongs to. Only processes whose
/// working directory is one of `roots` or inside it are kept, so the rest of the machine costs
/// nothing beyond the working-directory lookup. This process itself is never listed.
pub fn scan(roots: &[String]) -> HashMap<String, WorktreeActivity> {
    let canonical: Vec<(&str, String)> = roots.iter().map(|r| (r.as_str(), normalized(&canonical_path(r)))).collect();
    let mut by_root: HashMap<String, WorktreeActivity> = HashMap::new();
    if canonical.is_empty() {
        return by_root;
    }
    let uid = unsafe { libc::getuid() };
    let own = std::process::id() as i32;
    for pid in all_pids() {
        if pid == own {
            continue;
        }
        let Some(cwd) = current_directory(pid).map(|c| normalized(&c)) else { continue };
        let Some(root) = root_for(&cwd, &canonical) else { continue };
        let Some(info) = info(pid) else { continue };
        if info.uid != uid {
            continue;
        }
        let (name, started_at) = (info.name, info.started_at);
        let process = WorktreeProcess {
            pid,
            parent_pid: info.parent_pid,
            name: name.clone(),
            executable: executable_path(pid),
            arguments: arguments(pid),
            cwd: cwd.clone(),
            started_at,
            listening_ports: listening_ports(pid),
        };
        let activity = by_root.entry(root.to_string()).or_default();
        for port in &process.listening_ports {
            activity.servers.push(WorktreeServer {
                port: *port,
                pid,
                process_name: name.clone(),
                command: process.short_command(),
                cwd: cwd.clone(),
                started_at,
            });
        }
        activity.processes.push(process);
    }
    for activity in by_root.values_mut() {
        activity.processes.sort_by(|a, b| a.started_at.total_cmp(&b.started_at));
        activity.servers.sort_by_key(|s| s.port);
    }
    by_root
}

/// The root a working directory belongs to: the longest one it is inside, so a worktree nested
/// under a project root wins over the root.
pub fn root_for<'a>(cwd: &str, roots: &[(&'a str, String)]) -> Option<&'a str> {
    roots
        .iter()
        .filter(|(_, canonical)| cwd == canonical || cwd.strip_prefix(canonical.as_str()).is_some_and(|rest| rest.starts_with('/')))
        // The first of the longest, as given.
        .fold(None::<(&str, usize)>, |best, (original, canonical)| match best {
            Some((_, length)) if length >= canonical.chars().count() => best,
            _ => Some((original, canonical.chars().count())),
        })
        .map(|(original, _)| original)
}

/// The kernel names the temp and var trees `/private/…`; the app names them without, so the two
/// are brought together here.
pub fn normalized(path: &str) -> String {
    path.strip_prefix("/private").filter(|rest| rest.starts_with('/')).unwrap_or(path).to_string()
}

// MARK: Kernel reads

/// What the kernel says of a process at a glance.
#[derive(Debug, Clone, PartialEq)]
pub struct Info {
    pub parent_pid: i32,
    pub uid: u32,
    /// The short name the kernel keeps.
    pub name: String,
    /// Seconds since 1970.
    pub started_at: f64,
    /// Ended, and waiting to be collected by its parent.
    pub zombie: bool,
}

#[cfg(target_os = "macos")]
#[path = "macos/process.rs"]
mod native;
#[cfg(target_os = "linux")]
#[path = "linux/process.rs"]
mod native;

pub use native::{all_pids, arguments, current_directory, environment, executable_path, info, listening_ports};

/// When the process under `pid` started, in seconds since 1970.
pub fn started_at(pid: i32) -> Option<f64> {
    info(pid).map(|info| info.started_at)
}

/// The session id each running Claude Code has handed to the commands under it, by the agent's
/// pid: every command it runs carries `CLAUDE_CODE_SESSION_ID` and `CLAUDE_PID` in its
/// environment. Reads the environment of every process of this user, so callers ask once per
/// scan and only when some agent could not be named any other way.
pub fn announced_claude_sessions() -> HashMap<i32, String> {
    let uid = unsafe { libc::getuid() };
    let mut out = HashMap::new();
    for pid in all_pids() {
        if !info(pid).is_some_and(|info| info.uid == uid) {
            continue;
        }
        let environment = environment(pid);
        let (Some(session), Some(owner)) = (environment.get("CLAUDE_CODE_SESSION_ID"), environment.get("CLAUDE_PID")) else { continue };
        if let (false, Ok(owner)) = (session.is_empty(), owner.parse::<i32>()) {
            out.insert(owner, session.clone());
        }
    }
    out
}

/// Alive, and not a zombie waiting to be collected by its parent.
pub fn is_alive(pid: i32) -> bool {
    info(pid).is_some_and(|info| !info.zombie)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    /// Not a test of anything: what the test below starts, to have a process of its own to read.
    #[test]
    #[ignore]
    fn waits_as_a_child_of_another_test() {
        std::thread::sleep(std::time::Duration::from_secs(30));
    }

    #[test]
    fn a_command_announces_its_agents_session_and_its_environment_is_readable() {
        // A command as Claude Code starts one: the session and the agent's pid in its environment.
        // The child is this test program itself, waiting: the system hides the environment of
        // its own binaries (`/bin/sleep`) from every reader, and an agent's commands are not those.
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "process::tests::waits_as_a_child_of_another_test"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env("CLAUDE_CODE_SESSION_ID", "session-under-test")
            .env("CLAUDE_PID", "2147480001")
            .env("BABOON_TEST_MARK", "here")
            .spawn()
            .unwrap();
        let pid = child.id() as i32;
        // The environment is readable once the child has replaced itself with the program.
        let limit = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !environment(pid).contains_key("BABOON_TEST_MARK") && std::time::Instant::now() < limit {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let read = environment(pid);
        let announced = announced_claude_sessions();
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(read.get("BABOON_TEST_MARK").map(String::as_str), Some("here"));
        assert_eq!(announced.get(&2147480001).map(String::as_str), Some("session-under-test"));
    }

    fn process(name: &str, executable: &str, arguments: &[&str]) -> WorktreeProcess {
        WorktreeProcess {
            pid: 1,
            parent_pid: 0,
            name: name.into(),
            executable: executable.into(),
            arguments: arguments.iter().map(|a| a.to_string()).collect(),
            cwd: "/p".into(),
            started_at: 0.0,
            listening_ports: Vec::new(),
        }
    }

    #[test]
    fn a_command_is_labelled_without_its_interpreter_or_long_paths() {
        assert_eq!(
            process("node", "", &["node", "/a/b/node_modules/.bin/next", "dev", "--port", "7876"]).short_command(),
            "next dev --port 7876"
        );
        assert_eq!(process("zsh", "", &[]).short_command(), "zsh");
        assert_eq!(process("x", "", &["/usr/bin/make", "all"]).short_command(), "make all");
        // A lone interpreter is the command; a root-level path is not shortened.
        assert_eq!(process("node", "", &["node"]).short_command(), "node");
        assert_eq!(process("python3", "", &["/usr/bin/python3", "-m", "http.server"]).short_command(), "python3 -m http.server");
        assert_eq!(process("x", "", &["run", "/tmp"]).short_command(), "run /tmp");
        assert_eq!(process("x", "", &["echo", "two words"]).command_line(), "echo \"two words\"");
    }

    #[test]
    fn agents_are_told_from_their_errands_and_their_children() {
        assert_eq!(process("2.1.263", "/Users/me/.local/share/claude/versions/2.1.263", &[]).agent_provider(), Some(Provider::ClaudeCode));
        assert_eq!(process("node", "/opt/node", &["claude", "--resume", "x"]).agent_provider(), Some(Provider::ClaudeCode));
        assert_eq!(process("codex", "", &[]).agent_provider(), Some(Provider::Codex));
        assert_eq!(process("droid", "/Users/me/.factory/bin/droid", &[]).agent_provider(), Some(Provider::Droid));
        assert_eq!(process("crush", "/opt/homebrew/bin/crush", &["crush"]).agent_provider(), Some(Provider::Crush));
        assert_eq!(process("crush", "/opt/homebrew/bin/crush", &["crush", "-y", "run", "hi"]).agent_provider(), Some(Provider::Crush));
        assert_eq!(process("crush", "/opt/homebrew/bin/crush", &["crush", "session", "list"]).agent_provider(), None);
        assert_eq!(process("zsh", "/bin/zsh", &["zsh", "-c", "claude"]).agent_provider(), None);
        assert!(process("zsh", "/bin/zsh", &[]).is_shell());
    }

    #[test]
    fn the_longest_root_wins_and_a_sibling_prefix_is_not_inside() {
        let roots = [("/p", "/p".to_string()), ("/p/web.x", "/p/web.x".to_string())];
        assert_eq!(root_for("/p/web.x/src", &roots), Some("/p/web.x"));
        assert_eq!(root_for("/p/web.x", &roots), Some("/p/web.x"));
        assert_eq!(root_for("/p/web.x-2", &roots), Some("/p"));
        assert_eq!(root_for("/q", &roots), None);
        assert_eq!(normalized("/private/tmp/x"), "/tmp/x");
        assert_eq!(normalized("/privateer/x"), "/privateer/x");
    }

    #[test]
    fn finds_a_listening_process_in_a_folder_with_its_command_and_port() {
        let dir = std::env::temp_dir().join(format!("baboon-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("inner")).unwrap();
        let script = "import socket,time\ns=socket.socket()\ns.bind(('127.0.0.1',0))\ns.listen()\nprint(s.getsockname()[1],flush=True)\ntime.sleep(60)";
        let mut child =
            Command::new("/usr/bin/python3").args(["-c", script]).current_dir(dir.join("inner")).stdout(Stdio::piped()).spawn().unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        let port: u16 = line.trim().parse().unwrap();

        let root = dir.to_string_lossy().into_owned();
        let found = scan(std::slice::from_ref(&root));
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);

        let activity = found.get(&root).expect("the folder has something running");
        // `/usr/bin/python3` is a launcher that may start the real interpreter as a child in
        // the same folder; whichever holds the socket is the server.
        let server = activity.servers.iter().find(|s| s.port == port).expect("the port is listed");
        let owner = activity.processes.iter().find(|p| p.pid == server.pid).unwrap();
        assert!(owner.cwd.ends_with("/inner") && !owner.cwd.starts_with("/private/"), "{}", owner.cwd);
        assert_eq!(owner.listening_ports, [port]);
        assert!(owner.arguments.iter().any(|a| a == "-c"), "{:?}", owner.arguments);
        assert_eq!(server.url(), format!("http://localhost:{port}"));
        assert!(is_alive(std::process::id() as i32));
        assert!(!activity.processes.iter().any(|p| p.pid == std::process::id() as i32));
    }
}

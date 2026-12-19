//! Reads the kernel's process table: every process of this user with its working directory,
//! command line and the TCP ports it listens on. This is how a shell opened in a worktree from
//! any terminal, a dev server an agent started, or the agent itself is noticed — nothing has to
//! register with the app.
//!
//! All of it is `proc_pidinfo` and `sysctl`, no subprocess: a full pass over several hundred
//! processes takes milliseconds, cheap enough to run every couple of seconds.

use crate::canonical_path;
use std::collections::{BTreeSet, HashMap};
use std::ffi::CStr;
use std::os::raw::{c_int, c_void};

extern "C" {
    fn baboon_listening_ports(pid: c_int, out: *mut c_int, capacity: c_int) -> c_int;
}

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
        if parts.len() > 1 && INTERPRETERS.contains(&last_component(parts[0])) {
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
        let Some(info) = bsd_info(pid) else { continue };
        if info.pbi_uid != uid {
            continue;
        }
        let name = process_name(&info);
        let started_at = info.pbi_start_tvsec as f64 + info.pbi_start_tvusec as f64 / 1_000_000.0;
        let process = WorktreeProcess {
            pid,
            parent_pid: info.pbi_ppid as i32,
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

pub fn all_pids() -> Vec<i32> {
    let bytes = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if bytes <= 0 {
        return Vec::new();
    }
    // The first call answers with a count; leave room for processes started since.
    let mut pids = vec![0i32; bytes as usize + 64];
    let got = unsafe { libc::proc_listallpids(pids.as_mut_ptr() as *mut c_void, (pids.len() * std::mem::size_of::<i32>()) as c_int) };
    if got <= 0 {
        return Vec::new();
    }
    pids.truncate(got as usize);
    pids.retain(|pid| *pid > 0);
    pids
}

fn c_string(bytes: &[libc::c_char]) -> String {
    let bytes: Vec<u8> = bytes.iter().take_while(|b| **b != 0).map(|b| *b as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

pub fn current_directory(pid: i32) -> Option<String> {
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as c_int;
    let got = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDVNODEPATHINFO, 0, &mut info as *mut _ as *mut c_void, size) };
    if got <= 0 {
        return None;
    }
    // `vip_path` is declared as rows of 32 bytes; it is one MAXPATHLEN buffer.
    let path: Vec<libc::c_char> = info.pvi_cdir.vip_path.iter().flatten().copied().collect();
    let path = c_string(&path);
    (!path.is_empty()).then_some(path)
}

pub fn bsd_info(pid: i32) -> Option<libc::proc_bsdinfo> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as c_int;
    let got = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, &mut info as *mut _ as *mut c_void, size) };
    (got > 0).then_some(info)
}

fn process_name(info: &libc::proc_bsdinfo) -> String {
    c_string(&info.pbi_comm)
}

pub fn executable_path(pid: i32) -> String {
    let mut buffer = vec![0u8; 4 * libc::PATH_MAX as usize];
    let got = unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr() as *mut c_void, buffer.len() as u32) };
    if got <= 0 {
        return String::new();
    }
    CStr::from_bytes_until_nul(&buffer).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The raw `KERN_PROCARGS2` buffer: an argc, the executable path, the NUL-separated arguments,
/// then the environment. `None` when the kernel refuses (another user's process, or one exiting).
fn procargs(pid: i32) -> Option<Vec<u8>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut size: libc::size_t = 0;
    let asked = unsafe { libc::sysctl(mib.as_mut_ptr(), 3, std::ptr::null_mut(), &mut size, std::ptr::null_mut(), 0) };
    if asked != 0 || size <= std::mem::size_of::<i32>() {
        return None;
    }
    let mut buffer = vec![0u8; size];
    let read = unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buffer.as_mut_ptr() as *mut c_void, &mut size, std::ptr::null_mut(), 0) };
    if read != 0 || size <= std::mem::size_of::<i32>() {
        return None;
    }
    buffer.truncate(size);
    Some(buffer)
}

/// The strings of a `KERN_PROCARGS2` buffer after the executable path: the arguments, then the
/// environment; and the argument count.
fn procargs_strings(buffer: &[u8]) -> (usize, Vec<String>) {
    let argc = i32::from_ne_bytes([buffer[0], buffer[1], buffer[2], buffer[3]]).max(0) as usize;
    let mut index = std::mem::size_of::<i32>();
    // Skip the executable path and the padding NULs after it.
    while index < buffer.len() && buffer[index] != 0 {
        index += 1;
    }
    while index < buffer.len() && buffer[index] == 0 {
        index += 1;
    }
    let mut strings = Vec::new();
    let mut start = index;
    while index < buffer.len() {
        if buffer[index] == 0 {
            // Past the arguments, a double NUL ends the environment.
            if index == start && strings.len() >= argc {
                break;
            }
            strings.push(String::from_utf8_lossy(&buffer[start..index]).into_owned());
            start = index + 1;
        }
        index += 1;
    }
    if strings.len() < argc && start < buffer.len() {
        strings.push(String::from_utf8_lossy(&buffer[start..]).into_owned());
    }
    (argc, strings)
}

/// The command line. Empty when the kernel refuses.
pub fn arguments(pid: i32) -> Vec<String> {
    let Some(buffer) = procargs(pid) else { return Vec::new() };
    let (argc, mut strings) = procargs_strings(&buffer);
    strings.truncate(argc);
    strings
}

/// The process's environment. Readable for this user's processes only, and the kernel hides it
/// for Apple's own binaries (`zsh`, `sleep`, `python3`).
pub fn environment(pid: i32) -> HashMap<String, String> {
    let Some(buffer) = procargs(pid) else { return HashMap::new() };
    let (argc, strings) = procargs_strings(&buffer);
    strings
        .into_iter()
        .skip(argc)
        .filter_map(|entry| entry.split_once('=').map(|(key, value)| (key.to_string(), value.to_string())))
        .collect()
}

/// TCP ports the process has a listening socket on, ascending, each once.
pub fn listening_ports(pid: i32) -> Vec<u16> {
    let mut out = [0 as c_int; 256];
    let count = unsafe { baboon_listening_ports(pid, out.as_mut_ptr(), out.len() as c_int) };
    let ports: BTreeSet<u16> = out[..count.max(0) as usize].iter().map(|p| *p as u16).collect();
    ports.into_iter().collect()
}

/// When the process under `pid` started, in seconds since 1970.
pub fn started_at(pid: i32) -> Option<f64> {
    bsd_info(pid).map(|info| info.pbi_start_tvsec as f64 + info.pbi_start_tvusec as f64 / 1_000_000.0)
}

/// The session id each running Claude Code has handed to the commands under it, by the agent's
/// pid: every command it runs carries `CLAUDE_CODE_SESSION_ID` and `CLAUDE_PID` in its
/// environment. Reads the environment of every process of this user, so callers ask once per
/// scan and only when some agent could not be named any other way.
pub fn announced_claude_sessions() -> HashMap<i32, String> {
    let uid = unsafe { libc::getuid() };
    let mut out = HashMap::new();
    for pid in all_pids() {
        if !bsd_info(pid).is_some_and(|info| info.pbi_uid == uid) {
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
    const SZOMB: u32 = 5;
    bsd_info(pid).is_some_and(|info| info.pbi_status != SZOMB)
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
    fn procargs_split_into_arguments_and_environment() {
        let mut buffer = 2i32.to_ne_bytes().to_vec();
        buffer.extend_from_slice(b"/bin/echo\0\0\0echo\0hello there\0HOME=/Users/me\0EMPTY=\0A=b=c\0\0tail");
        let (argc, strings) = procargs_strings(&buffer);
        assert_eq!(argc, 2);
        assert_eq!(strings, ["echo", "hello there", "HOME=/Users/me", "EMPTY=", "A=b=c"]);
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

//! Running other programs: bounded, timed, and never waiting on a prompt.
//!
//! At most six children run at once across the whole process: a burst
//! of git calls over many repositories must not exhaust file descriptors or starve the machine.
//! Output is drained on its own threads so a chatty child never blocks on a full pipe, and only
//! the first `OUTPUT_LIMIT` bytes of each stream are kept.

use std::collections::HashMap;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

const MAX_CHILDREN: usize = 6;
const OUTPUT_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShellResult {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

impl ShellResult {
    pub fn ok(&self) -> bool {
        self.exit_code == 0 && !self.timed_out
    }

    /// Both streams, for showing a command's tail.
    pub fn output(&self) -> String {
        match (self.stdout.is_empty(), self.stderr.is_empty()) {
            (false, false) => format!("{}\n{}", self.stdout, self.stderr),
            (false, true) => self.stdout.clone(),
            _ => self.stderr.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ShellError {
    pub command: String,
    pub result: ShellResult,
}

impl std::fmt::Display for ShellError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.result.timed_out {
            return write!(f, "{} timed out", self.command);
        }
        let detail = if self.result.stderr.trim().is_empty() { self.result.stdout.trim() } else { self.result.stderr.trim() };
        if detail.is_empty() {
            write!(f, "{} exited with {}", self.command, self.result.exit_code)
        } else {
            f.write_str(detail)
        }
    }
}

impl std::error::Error for ShellError {}

/// How soon a command is wanted. Someone is waiting on an interactive one; a background scan
/// can wait its turn behind every interactive command queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Background,
    Interactive,
}

thread_local! {
    static PRIORITY: std::cell::Cell<Priority> = const { std::cell::Cell::new(Priority::Interactive) };
}

/// Runs `work` as a background scan: every command this thread starts meanwhile queues behind
/// the interactive ones. The priority in force before is put back when `work` returns.
pub fn as_background<T>(work: impl FnOnce() -> T) -> T {
    struct Restore(Priority);
    impl Drop for Restore {
        fn drop(&mut self) {
            PRIORITY.with(|slot| slot.set(self.0));
        }
    }
    let _restore = Restore(PRIORITY.with(|slot| slot.replace(Priority::Background)));
    work()
}

#[derive(Default)]
struct Queue {
    running: usize,
    /// Who is waiting, in the order they came: a ticket and how soon it is wanted.
    waiting: Vec<(u64, Priority)>,
    tickets: u64,
}

impl Queue {
    /// The one to go next: the most urgent, the earliest of those.
    fn next(&self) -> Option<u64> {
        let urgent = self.waiting.iter().map(|(_, priority)| *priority).max()?;
        self.waiting.iter().find(|(_, priority)| *priority == urgent).map(|(ticket, _)| *ticket)
    }
}

/// Admits at most `limit` commands at a time, the queued interactive ones before the queued
/// background ones and each kind in the order it came. A waiter whose operation is aborted
/// leaves the queue without ever starting.
pub struct Gate {
    limit: usize,
    queue: Mutex<Queue>,
    freed: Condvar,
}

static GATE: Gate = Gate::new(MAX_CHILDREN);

pub struct Permit<'a>(&'a Gate);

impl Gate {
    pub const fn new(limit: usize) -> Gate {
        Gate { limit, queue: Mutex::new(Queue { running: 0, waiting: Vec::new(), tickets: 0 }), freed: Condvar::new() }
    }

    /// Waits for a place. None when `cancel` was set while waiting: nothing was started.
    pub fn take(&self, priority: Priority, cancel: Option<&std::sync::atomic::AtomicBool>) -> Option<Permit<'_>> {
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        queue.tickets += 1;
        let ticket = queue.tickets;
        queue.waiting.push((ticket, priority));
        loop {
            if cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::SeqCst)) {
                queue.waiting.retain(|(each, _)| *each != ticket);
                drop(queue);
                // Whoever was behind this one may be next now.
                self.freed.notify_all();
                return None;
            }
            if queue.running < self.limit && queue.next() == Some(ticket) {
                queue.waiting.retain(|(each, _)| *each != ticket);
                queue.running += 1;
                drop(queue);
                self.freed.notify_all();
                return Some(Permit(self));
            }
            // A waiter with a flag looks at it now and then; the others sleep until a place frees.
            queue = match cancel {
                Some(_) => self.freed.wait_timeout(queue, Duration::from_millis(25)).unwrap_or_else(|e| e.into_inner()).0,
                None => self.freed.wait(queue).unwrap_or_else(|e| e.into_inner()),
            };
        }
    }

    pub fn running(&self) -> usize {
        self.queue.lock().unwrap_or_else(|e| e.into_inner()).running
    }

    pub fn waiting(&self) -> usize {
        self.queue.lock().unwrap_or_else(|e| e.into_inner()).waiting.len()
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.0.queue.lock().unwrap_or_else(|e| e.into_inner()).running -= 1;
        self.0.freed.notify_all();
    }
}

fn admitted(cancel: Option<&std::sync::atomic::AtomicBool>) -> std::io::Result<Permit<'static>> {
    GATE.take(PRIORITY.with(|slot| slot.get()), cancel).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::Interrupted, "Aborted"))
}

/// Whether an environment variable is another agent session's marker. A process started from
/// here must not inherit one: a terminal it opens would look like that session's child.
pub fn is_session_marker(key: &str, value: &str) -> bool {
    match key {
        "CRUSH" => return true,
        "AGENT" | "AI_AGENT" => return value == "crush",
        _ => {}
    }
    if ["CLAUDE_CONFIG_DIR", "CODEX_HOME"].iter().any(|kept| key.starts_with(kept)) {
        return false;
    }
    ["CLAUDE_CODE_", "CLAUDECODE", "CLAUDE_EFFORT", "CODEX_", "BABOON_HOSTED_"].iter().any(|p| key.starts_with(p))
}

/// This process's environment for a child: no session markers, no credential prompts, and the
/// usual places a Mac keeps its tools on the path.
pub fn child_environment() -> HashMap<String, String> {
    let mut env: HashMap<String, String> = std::env::vars().filter(|(k, v)| !is_session_marker(k, v)).collect();
    env.insert("GIT_TERMINAL_PROMPT".into(), "0".into());
    env.insert("GIT_OPTIONAL_LOCKS".into(), "0".into());
    let path = env.get("PATH").cloned().unwrap_or_else(|| "/usr/bin:/bin".into());
    if cfg!(target_os = "macos") {
        if !path.contains("/opt/homebrew/bin") {
            env.insert("PATH".into(), format!("/opt/homebrew/bin:/usr/local/bin:{path}"));
        }
    } else {
        // An app started from the desktop has the session's path, which leaves out what the
        // shell's own start-up files add; installers of agents put them in these.
        let home = env.get("HOME").cloned().unwrap_or_default();
        let missing: Vec<String> = [".local/bin", ".bun/bin", ".volta/bin", ".npm-global/bin", ".cargo/bin"]
            .iter()
            .map(|place| format!("{home}/{place}"))
            .chain(["/usr/local/bin".to_string(), "/snap/bin".to_string()])
            .filter(|place| !path.split(':').any(|each| each == place) && std::path::Path::new(place).is_dir())
            .collect();
        if !missing.is_empty() {
            env.insert("PATH".into(), format!("{path}:{}", missing.join(":")));
        }
    }
    env
}

pub fn is_executable(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|info| info.is_file() && info.permissions().mode() & 0o111 != 0)
}

/// `find_executable` for the signed-in user.
pub fn find_tool(name: &str) -> Option<String> {
    let home = std::env::var("HOME").unwrap_or_default();
    find_executable(name, std::path::Path::new(&home)).map(|path| path.to_string_lossy().into_owned())
}

/// A command-line tool by name, in the places a GUI app's short `PATH` misses, then `PATH`.
pub fn find_executable(name: &str, home: &std::path::Path) -> Option<std::path::PathBuf> {
    let home = home.to_string_lossy();
    let mut places: Vec<String> =
        [".local/bin", ".bun/bin", ".volta/bin", ".npm-global/bin", ".nvm/current/bin"].iter().map(|p| format!("{home}/{p}")).collect();
    places.splice(1..1, ["/opt/homebrew/bin".to_string(), "/usr/local/bin".to_string()]);
    places.extend(["/usr/bin".to_string(), "/bin".to_string()]);
    places.extend(std::env::var("PATH").unwrap_or_default().split(':').map(str::to_string));
    places.into_iter().map(|place| std::path::Path::new(&place).join(name)).find(|candidate| is_executable(candidate))
}

/// Whether there is a git to run. A Mac without Apple's command line tools has only a stand-in
/// at `/usr/bin/git`, and running that puts up the system's "install the tools" dialog, once
/// for every call. Looked for by file, so asking never brings it up. Once found it is taken as
/// there for good.
pub fn git_installed() -> bool {
    static FOUND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    use std::sync::atomic::Ordering::Relaxed;
    if FOUND.load(Relaxed) {
        return true;
    }
    let path = child_environment().remove("PATH").unwrap_or_default();
    // Only a Mac has the stand-in.
    if !cfg!(target_os = "macos") {
        let found = path.split(':').any(|place| is_executable(&std::path::Path::new(place).join("git")));
        FOUND.store(found, Relaxed);
        return found;
    }
    let developer = std::env::var("DEVELOPER_DIR").ok();
    let found = git_among(
        path.split(':'),
        developer.as_deref().into_iter().chain([
            "/var/db/xcode_select_link",
            "/Library/Developer/CommandLineTools",
            "/Applications/Xcode.app/Contents/Developer",
        ]),
    );
    FOUND.store(found, Relaxed);
    found
}

fn needs_git(program: &str) -> std::io::Result<()> {
    if program == "git" && !git_installed() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("Git is not installed on this {}.", crate::platform::MACHINE),
        ));
    }
    Ok(())
}

fn git_among<'a>(mut path: impl Iterator<Item = &'a str>, mut developer: impl Iterator<Item = &'a str>) -> bool {
    path.any(|folder| folder != "/usr/bin" && is_executable(&std::path::Path::new(folder).join("git")))
        || developer.any(|folder| is_executable(&std::path::Path::new(folder).join("usr/bin/git")))
}

pub fn run(program: &str, args: &[&str], cwd: Option<&str>, timeout: Duration) -> std::io::Result<ShellResult> {
    run_with_input(program, args, cwd, None, timeout)
}

thread_local! {
    /// The flag of the operation this thread is running, when it is running one.
    static CANCEL: std::cell::RefCell<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>> = const { std::cell::RefCell::new(None) };
}

fn cancel_flag() -> Option<std::sync::Arc<std::sync::atomic::AtomicBool>> {
    CANCEL.with(|slot| slot.borrow().clone())
}

/// Runs `work` as an operation Abort can stop: while it runs, every command this thread starts
/// through `run` is killed once `flag` is set rather than waited out, and none is started after.
/// The flag in force before is put back when `work` returns.
pub fn with_cancel<T>(flag: std::sync::Arc<std::sync::atomic::AtomicBool>, work: impl FnOnce() -> T) -> T {
    struct Restore(Option<std::sync::Arc<std::sync::atomic::AtomicBool>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let before = self.0.take();
            CANCEL.with(|slot| *slot.borrow_mut() = before);
        }
    }
    let _restore = Restore(CANCEL.with(|slot| slot.borrow_mut().replace(flag)));
    work()
}

/// `run`, with text for the command's standard input. It is written on a thread of its own and
/// the pipe closed after it, so a command that answers before it has read everything, or never
/// reads at all, cannot hold the caller.
pub fn run_with_input(
    program: &str,
    args: &[&str],
    cwd: Option<&str>,
    input: Option<&str>,
    timeout: Duration,
) -> std::io::Result<ShellResult> {
    let cancel = cancel_flag();
    if cancel.as_ref().is_some_and(|flag| flag.load(std::sync::atomic::Ordering::SeqCst)) {
        return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "Aborted"));
    }
    needs_git(program)?;
    let _permit = admitted(cancel.as_deref())?;
    let mut command = Command::new(program);
    command.args(args).stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    command.env_clear().envs(child_environment());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let mut child = command.spawn()?;
    if let (Some(text), Some(mut pipe)) = (input, child.stdin.take()) {
        let text = text.to_string();
        std::thread::spawn(move || {
            use std::io::Write;
            let _ = pipe.write_all(text.as_bytes());
        });
    }
    let out = drain(child.stdout.take());
    let err = drain(child.stderr.take());

    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let mut pause = Duration::from_millis(2);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            timed_out = true;
            let _ = child.kill();
            break child.wait()?;
        }
        if cancel.as_ref().is_some_and(|flag| flag.load(std::sync::atomic::Ordering::SeqCst)) {
            let _ = child.kill();
            break child.wait()?;
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(50));
    };
    Ok(ShellResult {
        exit_code: status.code().unwrap_or(-1),
        stdout: out.join().unwrap_or_default().trim_end_matches('\n').to_string(),
        stderr: err.join().unwrap_or_default().trim_end_matches('\n').to_string(),
        timed_out,
    })
}

/// Reads a stream to its end on a thread of its own, keeping the first `OUTPUT_LIMIT` bytes and
/// discarding the rest, so the child can always write.
fn drain<R: Read + Send + 'static>(stream: Option<R>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let Some(mut stream) = stream else { return String::new() };
        let mut kept = Vec::new();
        let mut chunk = [0u8; 65536];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let room = OUTPUT_LIMIT.saturating_sub(kept.len());
                    kept.extend_from_slice(&chunk[..n.min(room)]);
                }
            }
        }
        String::from_utf8_lossy(&kept).into_owned()
    })
}

/// What a command wrote, byte for byte — no trimming, no text decoding — for output whose
/// exact end matters (a diff) or that is not text at all (a blob).
pub struct RawOutput {
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: String,
    pub timed_out: bool,
}

/// Runs a command and keeps at most `limit + 1` bytes of what it wrote: one byte over the limit
/// is the sentinel that says there was more. The rest is drained so the command can exit.
pub fn run_raw(program: &str, args: &[&str], cwd: Option<&str>, timeout: Duration, limit: usize) -> std::io::Result<RawOutput> {
    needs_git(program)?;
    let _permit = admitted(None)?;
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    command.env_clear().envs(child_environment());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let mut child = command.spawn()?;
    let stdout = child.stdout.take();
    let out = std::thread::spawn(move || {
        let Some(mut stream) = stdout else { return Vec::new() };
        let mut kept = Vec::new();
        let mut chunk = [0u8; 65536];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let room = (limit + 1).saturating_sub(kept.len());
                    kept.extend_from_slice(&chunk[..n.min(room)]);
                }
            }
        }
        kept
    });
    let err = drain(child.stderr.take());
    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let mut pause = Duration::from_millis(2);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            timed_out = true;
            let _ = child.kill();
            break child.wait()?;
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(50));
    };
    Ok(RawOutput {
        exit_code: status.code().unwrap_or(-1),
        stdout: out.join().unwrap_or_default(),
        stderr: err.join().unwrap_or_default(),
        timed_out,
    })
}

/// git's output as text, exactly as written (the trailing newline kept).
pub fn git_raw(args: &[&str], cwd: &str, timeout_seconds: u64) -> std::io::Result<ShellResult> {
    let raw = run_raw("git", args, Some(cwd), Duration::from_secs(timeout_seconds), OUTPUT_LIMIT)?;
    Ok(ShellResult {
        exit_code: raw.exit_code,
        stdout: String::from_utf8_lossy(&raw.stdout).into_owned(),
        stderr: raw.stderr,
        timed_out: raw.timed_out,
    })
}

/// The bytes git wrote, at most `limit + 1` of them; `None` when git failed or timed out.
pub fn git_data(args: &[&str], cwd: &str, timeout_seconds: u64, limit: usize) -> Option<Vec<u8>> {
    let raw = run_raw("git", args, Some(cwd), Duration::from_secs(timeout_seconds), limit).ok()?;
    (raw.exit_code == 0 && !raw.timed_out).then_some(raw.stdout)
}

pub fn git(args: &[&str], cwd: &str, timeout_seconds: u64) -> std::io::Result<ShellResult> {
    run("git", args, Some(cwd), Duration::from_secs(timeout_seconds))
}

pub fn git_checked(args: &[&str], cwd: &str, timeout_seconds: u64) -> Result<ShellResult, ShellError> {
    let command = format!("git {}", args.join(" "));
    match git(args, cwd, timeout_seconds) {
        Ok(result) if result.ok() => Ok(result),
        Ok(result) => Err(ShellError { command, result }),
        Err(error) => Err(ShellError { command, result: ShellResult { exit_code: -1, stderr: error.to_string(), ..Default::default() } }),
    }
}

/// Runs a command through the user's login shell so its path (nvm, brew, …) is available.
pub fn login(command: &str, cwd: &str, timeout_seconds: u64) -> std::io::Result<ShellResult> {
    // This crate's own tests never start the user's login shell or read their profile: a plain
    // shell runs the command. (Other crates' tests set `SHELL` and `HOME` in a binary of their own.)
    #[cfg(test)]
    let (shell, flag) = ("/bin/sh".to_string(), "-c");
    #[cfg(not(test))]
    let (shell, flag) = (std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into()), "-lc");
    run(&shell, &[flag, command], Some(cwd), Duration::from_secs(timeout_seconds))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Waits until `gate` has `count` waiters, so a test's order is the order it meant.
    fn queued(gate: &Gate, count: usize) {
        let limit = Instant::now() + Duration::from_secs(5);
        while gate.waiting() != count {
            assert!(Instant::now() < limit, "{} waiting, wanted {count}", gate.waiting());
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn the_gate_admits_its_limit_and_the_next_waits_for_a_place() {
        let gate = Gate::new(6);
        let held: Vec<_> = (0..6).map(|_| gate.take(Priority::Interactive, None).unwrap()).collect();
        assert_eq!((gate.running(), gate.waiting()), (6, 0));
        std::thread::scope(|scope| {
            let seventh = scope.spawn(|| gate.take(Priority::Interactive, None).map(|_permit| gate.running()));
            queued(&gate, 1);
            assert_eq!(gate.running(), 6, "the seventh has not started");
            drop(held);
            // The six finish one after another, and it may start as soon as the first has.
            let running = seventh.join().unwrap().expect("a place came free");
            assert!((1..=6).contains(&running), "{running} at once");
        });
        assert_eq!((gate.running(), gate.waiting()), (0, 0));
    }

    #[test]
    fn queued_interactive_commands_go_before_background_ones_each_in_the_order_they_came() {
        let gate = Gate::new(1);
        let order = Mutex::new(Vec::new());
        let held = gate.take(Priority::Interactive, None).unwrap();
        std::thread::scope(|scope| {
            let wait = |name: &'static str, priority| {
                let (gate, order) = (&gate, &order);
                scope.spawn(move || {
                    let _permit = gate.take(priority, None).unwrap();
                    order.lock().unwrap().push(name);
                })
            };
            let mut count = 0;
            for (name, priority) in [
                ("scan one", Priority::Background),
                ("scan two", Priority::Background),
                ("click one", Priority::Interactive),
                ("click two", Priority::Interactive),
            ] {
                wait(name, priority);
                count += 1;
                queued(&gate, count);
            }
            drop(held);
        });
        assert_eq!(*order.lock().unwrap(), ["click one", "click two", "scan one", "scan two"]);
    }

    #[test]
    fn a_queued_waiter_whose_operation_is_aborted_leaves_without_starting() {
        let gate = Gate::new(1);
        let held = gate.take(Priority::Interactive, None).unwrap();
        let flag = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            let aborted = scope.spawn(|| gate.take(Priority::Interactive, Some(&flag)).is_none());
            let behind = scope.spawn(|| gate.take(Priority::Background, None).is_some());
            queued(&gate, 2);
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
            assert!(aborted.join().unwrap(), "it never started");
            queued(&gate, 1);
            assert_eq!(gate.running(), 1);
            drop(held);
            assert!(behind.join().unwrap(), "and the one behind it still gets its turn");
        });
        assert_eq!((gate.running(), gate.waiting()), (0, 0));
    }

    #[test]
    fn a_scan_marks_its_commands_as_background_and_the_mark_ends_with_it() {
        let inside = as_background(|| PRIORITY.with(|slot| slot.get()));
        assert_eq!((inside, PRIORITY.with(|slot| slot.get())), (Priority::Background, Priority::Interactive));
    }

    #[test]
    fn a_command_that_cannot_start_and_ones_that_finish_leave_nothing_open() {
        fn open_descriptors() -> usize {
            std::fs::read_dir("/dev/fd").map(|entries| entries.count()).unwrap_or(0)
        }
        // Warm whatever the first command opens for good, then measure.
        let _ = run("/bin/sh", &["-c", "true"], None, Duration::from_secs(10));
        let before = open_descriptors();
        for _ in 0..40 {
            assert!(run("/nonexistent/program", &[], None, Duration::from_secs(10)).is_err());
            assert!(run("/bin/sh", &["-c", "echo out; echo err >&2"], None, Duration::from_secs(10)).unwrap().ok());
        }
        // Other tests run commands meanwhile; a leak of even one pipe per command would be 80 or more.
        let after = open_descriptors();
        assert!(after < before + 40, "{before} descriptors before, {after} after");
    }

    #[test]
    fn captures_output_and_exit_code() {
        let r = run("/bin/sh", &["-c", "echo out; echo err >&2; exit 3"], None, Duration::from_secs(10)).unwrap();
        assert_eq!((r.exit_code, r.stdout.as_str(), r.stderr.as_str(), r.timed_out), (3, "out", "err", false));
        assert!(!r.ok());
    }

    #[test]
    fn a_timeout_kills_the_child() {
        let started = Instant::now();
        let r = run("/bin/sleep", &["30"], None, Duration::from_millis(200)).unwrap();
        assert!(r.timed_out && !r.ok());
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_failed_launch_frees_its_place() {
        for _ in 0..(MAX_CHILDREN * 3) {
            assert!(run("/no/such/program", &[], None, Duration::from_secs(1)).is_err());
        }
        assert!(run("/usr/bin/true", &[], None, Duration::from_secs(10)).unwrap().ok());
    }

    #[test]
    fn output_larger_than_a_pipe_does_not_block() {
        let r = run("/bin/sh", &["-c", "head -c 3000000 /dev/zero | tr '\\0' 'a'"], None, Duration::from_secs(20)).unwrap();
        assert!(r.ok());
        assert_eq!(r.stdout.len(), 3_000_000);
    }

    #[test]
    fn session_markers() {
        assert!(is_session_marker("CLAUDECODE", "1"));
        assert!(is_session_marker("CLAUDE_CODE_ENTRYPOINT", "cli"));
        assert!(is_session_marker("CODEX_SANDBOX", "x"));
        assert!(is_session_marker("AGENT", "crush"));
        assert!(!is_session_marker("AGENT", "mine"));
        assert!(!is_session_marker("CODEX_HOME", "/x"));
        assert!(!is_session_marker("CLAUDE_CONFIG_DIR", "/x"));
        assert!(!is_session_marker("PATH", "/bin"));
    }

    #[test]
    fn the_systems_stand_in_for_git_does_not_count_as_git() {
        let root = std::env::temp_dir().join(format!("baboon-git-there-{}", uuid::Uuid::new_v4()));
        let tools = root.join("tools/usr/bin");
        std::fs::create_dir_all(&tools).unwrap();
        std::os::unix::fs::symlink("/bin/echo", tools.join("git")).unwrap();
        let (bin, developer) = (tools.to_string_lossy().into_owned(), root.join("tools").to_string_lossy().into_owned());
        assert!(!git_among(["/usr/bin", "/nowhere"].into_iter(), ["/nowhere"].into_iter()), "/usr/bin/git alone proves nothing");
        assert!(git_among(["/usr/bin"].into_iter(), [developer.as_str()].into_iter()));
        assert!(git_among([bin.as_str()].into_iter(), std::iter::empty()));
        let _ = std::fs::remove_dir_all(&root);
    }
}

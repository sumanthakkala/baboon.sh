//! A terminal the app hosts: a real pseudo-terminal running the user's login shell (or one
//! command in it). What runs inside is exactly what would run in Terminal or iTerm (`claude`,
//! `codex`, `pnpm dev`) with the user's own environment and sign-ins, so an agent resumed here
//! is the CLI's own interactive program, billed to the same subscription. Never a headless run.
//!
//! This is the ownership half: the PTY, the shell's process group, what is typed into it and
//! the bytes that come out, in order. Drawing those bytes is the window's; a view attaches as
//! a sink and is first handed the backlog, so navigating away and back loses nothing and the
//! process survives every page change. A terminal has one current view at most.

use crate::process::Provider;
use crate::sessions::HostedProcess;
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How much output is kept for a view that attaches later. Bytes, not lines: the view's own
/// scrollback is what a person scrolls; this only has to rebuild it.
pub const BACKLOG_LIMIT: usize = 8 * 1024 * 1024;

/// How far back a hosted terminal can be scrolled, in lines: Settings' choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scrollback {
    Short,
    #[default]
    Long,
    Longest,
}

impl Scrollback {
    pub fn lines(self) -> usize {
        match self {
            Scrollback::Short => 2_000,
            Scrollback::Long => 10_000,
            Scrollback::Longest => 50_000,
        }
    }
}

type Sink = Box<dyn FnMut(&[u8]) + Send>;

struct State {
    title: String,
    running: bool,
    exit_code: Option<i32>,
    shell_pid: i32,
    last_output_at: Option<Instant>,
    bracketed_paste: bool,
    backlog: VecDeque<u8>,
    /// Output dropped from the front of the backlog: a view told of it starts from a clear screen.
    dropped: u64,
    sink: Option<Sink>,
    master: Option<Arc<OwnedFd>>,
    size: (u16, u16),
    scan: Scan,
}

pub struct Terminal {
    pub id: String,
    pub cwd: String,
    pub canonical_cwd: String,
    /// The command the terminal was opened for, if any; none is a plain shell.
    pub command: Option<String>,
    /// The agent session this terminal was opened to resume, when it was.
    pub session_id: Option<String>,
    pub provider: Option<Provider>,
    pub created_at: f64,
    state: Mutex<State>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The environment a terminal app would give a shell: the app's own (a GUI app's is small; the
/// login shell builds the rest), with the terminal variables programs look at, and free of any
/// agent session's markers: a `claude` started here would otherwise take itself for a child
/// session and stop saving its transcript.
pub fn environment(own: impl Iterator<Item = (String, String)>) -> HashMap<String, String> {
    let mut env: HashMap<String, String> = own.filter(|(key, value)| !crate::shell::is_session_marker(key, value)).collect();
    env.insert("TERM".into(), "xterm-256color".into());
    env.insert("COLORTERM".into(), "truecolor".into());
    env.insert("TERM_PROGRAM".into(), "Baboon.sh".into());
    env.insert("TERM_PROGRAM_VERSION".into(), env!("CARGO_PKG_VERSION").into());
    env.entry("LANG".into()).or_insert_with(|| "en_US.UTF-8".into());
    env.entry("LC_CTYPE".into()).or_insert_with(|| "UTF-8".into());
    // This process's own, of no use to a shell.
    for key in ["__CFBundleIdentifier", "XPC_SERVICE_NAME", "XPC_FLAGS"] {
        env.remove(key);
    }
    env
}

/// The login shell's arguments: interactive, running `command` first when there is one and
/// dropping into the shell when it exits, so a finished agent leaves a prompt, not a dead pane.
pub fn shell_arguments(shell: &str, command: Option<&str>) -> Vec<String> {
    let mut arguments = vec!["-l".to_string(), "-i".to_string()];
    if let Some(command) = command {
        arguments.extend(["-c".to_string(), format!("{command}; exec \"{shell}\" -l -i")]);
    }
    arguments
}

/// What is typed for `text`: several lines go in as one bracketed paste, which is how the
/// agents' input boxes take a multi-line message.
pub fn typed(text: &str) -> String {
    let trimmed = text.trim_matches(['\n', '\r']);
    if trimmed.contains('\n') {
        format!("\u{1b}[200~{trimmed}\u{1b}[201~")
    } else {
        trimmed.to_string()
    }
}

impl Terminal {
    pub fn new(cwd: &str, command: Option<&str>, title: &str, session_id: Option<&str>, provider: Option<Provider>) -> Terminal {
        Terminal {
            id: uuid::Uuid::new_v4().to_string().to_uppercase(),
            cwd: cwd.to_string(),
            canonical_cwd: crate::canonical_path(cwd),
            command: command.map(str::to_string),
            session_id: session_id.map(str::to_string),
            provider,
            created_at: crate::time::now_seconds(),
            state: Mutex::new(State {
                title: title.to_string(),
                running: false,
                exit_code: None,
                shell_pid: 0,
                last_output_at: None,
                bracketed_paste: false,
                backlog: VecDeque::new(),
                dropped: 0,
                sink: None,
                master: None,
                size: (120, 32),
                scan: Scan::default(),
            }),
        }
    }

    /// What the program inside calls itself (OSC title), else what it was opened as.
    pub fn title(&self) -> String {
        lock(&self.state).title.clone()
    }

    pub fn is_running(&self) -> bool {
        lock(&self.state).running
    }

    pub fn exit_code(&self) -> Option<i32> {
        lock(&self.state).exit_code
    }

    /// The pid of the shell the PTY runs. Agents started inside are its descendants.
    pub fn shell_pid(&self) -> i32 {
        lock(&self.state).shell_pid
    }

    /// Whether the program inside asked for pastes to be bracketed.
    pub fn bracketed_paste(&self) -> bool {
        lock(&self.state).bracketed_paste
    }

    /// How long ago output last arrived, if any has.
    pub fn quiet_for(&self) -> Option<Duration> {
        lock(&self.state).last_output_at.map(|at| at.elapsed())
    }

    /// The folder's name, for tabs and rows.
    pub fn folder_name(&self) -> String {
        self.cwd.rsplit('/').next().unwrap_or(&self.cwd).to_string()
    }

    /// Where the shell is now (it may have `cd`ed since it opened), else where it opened.
    pub fn live_cwd(&self) -> String {
        let pid = self.shell_pid();
        (pid > 0).then(|| crate::process::current_directory(pid)).flatten().unwrap_or_else(|| self.cwd.clone())
    }

    /// Starts the login shell on a new pseudo-terminal.
    pub fn start(self: &Arc<Self>) -> Result<(), String> {
        let shell = std::env::var("SHELL")
            .ok()
            .filter(|shell| !shell.is_empty())
            .unwrap_or_else(|| if cfg!(target_os = "macos") { "/bin/zsh" } else { "/bin/bash" }.into());
        self.start_with(&shell, &shell_arguments(&shell, self.command.as_deref()), environment(std::env::vars()))
    }

    /// The same with the program and its environment given: a test runs a bare shell that
    /// reads no profile.
    pub fn start_with(self: &Arc<Self>, program: &str, arguments: &[String], env: HashMap<String, String>) -> Result<(), String> {
        let size = lock(&self.state).size;
        let mut window = libc::winsize { ws_row: size.1, ws_col: size.0, ws_xpixel: 0, ws_ypixel: 0 };
        let (mut master, mut slave) = (0, 0);
        // SAFETY: both descriptors are this frame's, and the size is a whole struct.
        if unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), &raw mut window) } != 0 {
            return Err(format!("No terminal could be opened: {}", std::io::Error::last_os_error()));
        }
        // SAFETY: openpty handed over two open descriptors that nothing else owns.
        let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
        // SAFETY: sets a flag on a descriptor this frame owns; the shell must not inherit the master.
        unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
        let mut command = std::process::Command::new(program);
        command.args(arguments).env_clear().envs(env).current_dir(&self.cwd);
        let duplicate = |fd: &OwnedFd| fd.try_clone().map_err(|error| error.to_string());
        command.stdin(duplicate(&slave)?).stdout(duplicate(&slave)?).stderr(duplicate(&slave)?);
        // SAFETY: only async-signal-safe calls between fork and exec. The shell becomes the
        // leader of a session of its own with the pty as its controlling terminal, so its
        // process group is the shell and everything it runs.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::ioctl(0, libc::TIOCSCTTY as libc::c_ulong, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                // A terminal's program starts with every signal as the system has it: an
                // ignored signal is inherited through exec and a shell cannot give it back to
                // what it runs, so an app started with Control-C ignored (from a script's
                // background job, say) would host programs that Control-C cannot stop.
                for signal in [
                    libc::SIGINT,
                    libc::SIGQUIT,
                    libc::SIGTERM,
                    libc::SIGHUP,
                    libc::SIGTSTP,
                    libc::SIGTTIN,
                    libc::SIGTTOU,
                    libc::SIGPIPE,
                    libc::SIGCHLD,
                    libc::SIGWINCH,
                ] {
                    libc::signal(signal, libc::SIG_DFL);
                }
                Ok(())
            });
        }
        let mut child = command.spawn().map_err(|error| format!("{program} could not be started: {error}"))?;
        drop(slave);
        let master = Arc::new(master);
        {
            let mut state = lock(&self.state);
            state.running = true;
            state.exit_code = None;
            state.shell_pid = child.id() as i32;
            state.master = Some(master.clone());
        }
        let terminal = self.clone();
        std::thread::spawn(move || {
            let mut reader = std::fs::File::from(match master.try_clone() {
                Ok(fd) => fd,
                Err(_) => return,
            });
            drop(master);
            let mut buffer = vec![0u8; 64 * 1024];
            loop {
                match reader.read(&mut buffer) {
                    // The shell's side closed: on macOS that reads as an error, not as the end.
                    Ok(0) | Err(_) => break,
                    Ok(count) => terminal.received(&buffer[..count]),
                }
            }
            let code = child.wait().ok().and_then(|status| status.code());
            let mut state = lock(&terminal.state);
            state.running = false;
            state.exit_code = code;
            state.master = None;
        });
        Ok(())
    }

    /// Output, in the order it arrived: scanned for the title and the paste mode, kept for a
    /// later view, and handed to the view there is.
    fn received(&self, bytes: &[u8]) {
        let mut state = lock(&self.state);
        state.last_output_at = Some(Instant::now());
        let mut scan = std::mem::take(&mut state.scan);
        for event in scan.feed(bytes) {
            match event {
                Event::Title(title) => state.title = title,
                Event::BracketedPaste(on) => state.bracketed_paste = on,
            }
        }
        state.scan = scan;
        state.backlog.extend(bytes);
        let over = state.backlog.len().saturating_sub(BACKLOG_LIMIT);
        if over > 0 {
            state.backlog.drain(..over);
            state.dropped += over as u64;
        }
        if let Some(sink) = state.sink.as_mut() {
            sink(bytes);
        }
    }

    /// Makes `sink` the terminal's one view: it is handed everything kept so far, then every
    /// byte as it arrives. A view attached before it hears nothing more. Returns how much
    /// earlier output was no longer kept.
    pub fn attach(&self, mut sink: impl FnMut(&[u8]) + Send + 'static) -> u64 {
        let mut state = lock(&self.state);
        let (front, back) = state.backlog.as_slices();
        if !front.is_empty() {
            sink(front);
        }
        if !back.is_empty() {
            sink(back);
        }
        state.sink = Some(Box::new(sink));
        state.dropped
    }

    pub fn detach(&self) {
        lock(&self.state).sink = None;
    }

    /// Everything kept so far, for a caller that only wants to read it.
    pub fn output(&self) -> Vec<u8> {
        lock(&self.state).backlog.iter().copied().collect()
    }

    /// Bytes to the program, as from the keyboard.
    pub fn send(&self, bytes: &[u8]) -> bool {
        let Some(master) = lock(&self.state).master.clone() else { return false };
        let Ok(fd) = master.try_clone() else { return false };
        std::fs::File::from(fd).write_all(bytes).is_ok()
    }

    /// Types `text` as if at the keyboard, then Return a moment later: the program's input box
    /// has to take a paste before Return lands.
    pub fn type_text(self: &Arc<Self>, text: &str, submit: bool) {
        if !self.is_running() {
            return;
        }
        self.send(typed(text).as_bytes());
        if submit {
            let terminal = self.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(120));
                terminal.send(b"\r");
            });
        }
    }

    /// Types `text` once the program has drawn its screen and gone quiet: for an agent whose
    /// interface takes no opening prompt on its command line, so the prompt lands in its input
    /// box rather than in the shell before the program is up. Output must have arrived and then
    /// stopped for `quiet`; a program that never stops drawing gets the text at `limit`.
    pub fn type_when_settled(self: &Arc<Self>, text: &str, quiet: Duration, limit: Duration) {
        let (terminal, text, started) = (self.clone(), text.to_string(), Instant::now());
        std::thread::spawn(move || {
            while terminal.is_running() {
                let settled = terminal.quiet_for().is_some_and(|silence| silence >= quiet)
                    && started.elapsed() >= Duration::from_millis(1500).min(limit);
                if settled || started.elapsed() >= limit {
                    terminal.type_text(&text, true);
                    return;
                }
                std::thread::sleep(Duration::from_millis(200).min(quiet));
            }
        });
    }

    /// Ctrl-C, for stopping whatever runs inside.
    pub fn interrupt(&self) {
        self.send(&[0x03]);
    }

    /// Puts text in where the cursor is, as a paste (bracketed when the program inside asked
    /// for that) and sends nothing after it.
    pub fn paste(&self, text: &str) {
        if !self.is_running() || text.is_empty() {
            return;
        }
        if self.bracketed_paste() {
            self.send(format!("\u{1b}[200~{text}\u{1b}[201~").as_bytes());
        } else {
            self.send(text.as_bytes());
        }
    }

    /// Files dropped on the terminal from outside the app: their paths, quoted the way a shell
    /// needs them, typed where the cursor is. Nothing is submitted.
    pub fn insert_dropped(&self, paths: &[&str]) {
        self.paste(&crate::terminal_drop::text(paths));
    }

    /// The view's size in cells, once it has stood still. A placeholder size is ignored.
    pub fn resize(&self, columns: u16, rows: u16) {
        if columns < 2 || rows < 1 {
            return;
        }
        let mut state = lock(&self.state);
        if state.size == (columns, rows) {
            return;
        }
        state.size = (columns, rows);
        if let Some(master) = &state.master {
            let window = libc::winsize { ws_row: rows, ws_col: columns, ws_xpixel: 0, ws_ypixel: 0 };
            // SAFETY: the descriptor is open while the state holds it; the size is a whole struct.
            unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ as libc::c_ulong, &window) };
        }
    }

    pub fn size(&self) -> (u16, u16) {
        lock(&self.state).size
    }

    /// Ends the terminal and everything running in it.
    ///
    /// One SIGTERM to the shell is not enough: an interactive zsh ignores it, and the shell and
    /// the agent inside would live on with no terminal. The shell is the session leader of its
    /// own pty, so its process group is the shell and all it runs: SIGHUP to the group is what
    /// a closed terminal means, and zsh passes it on to its jobs (Claude Code saves and exits
    /// on it, and the session is a past session, one click from continuing). TERM and then
    /// KILL follow for anything that does not listen.
    pub fn terminate(&self) {
        let pid = {
            let state = lock(&self.state);
            if !state.running {
                return;
            }
            state.shell_pid
        };
        if pid <= 0 {
            return;
        }
        // SAFETY: signals a process group this terminal started.
        unsafe { libc::kill(-pid, libc::SIGHUP) };
        std::thread::spawn(move || {
            // SAFETY: as above; a pid that no longer answers is left alone.
            let alive = || unsafe { libc::kill(pid, 0) } == 0;
            std::thread::sleep(Duration::from_secs(3));
            if !alive() {
                return;
            }
            unsafe { libc::kill(-pid, libc::SIGTERM) };
            std::thread::sleep(Duration::from_secs(3));
            if alive() {
                unsafe { libc::kill(-pid, libc::SIGKILL) };
            }
        });
    }
}

enum Event {
    Title(String),
    BracketedPaste(bool),
}

/// Just enough of the escape sequences to hear the two things the owner needs: the title a
/// program sets (OSC 0 or 2) and whether it asked for bracketed paste (`CSI ? 2004 h`/`l`).
/// A sequence may be split across reads; anything long or unknown is let go.
#[derive(Default)]
enum Scan {
    #[default]
    Ground,
    Escape,
    Osc(Vec<u8>),
    OscEscape(Vec<u8>),
    Csi(Vec<u8>),
}

impl Scan {
    fn feed(&mut self, bytes: &[u8]) -> Vec<Event> {
        let mut events = Vec::new();
        for &byte in bytes {
            *self = match std::mem::take(self) {
                Scan::Ground => {
                    if byte == 0x1b {
                        Scan::Escape
                    } else {
                        Scan::Ground
                    }
                }
                Scan::Escape => match byte {
                    b']' => Scan::Osc(Vec::new()),
                    b'[' => Scan::Csi(Vec::new()),
                    0x1b => Scan::Escape,
                    _ => Scan::Ground,
                },
                Scan::Osc(mut text) => match byte {
                    0x07 => {
                        events.extend(title(&text));
                        Scan::Ground
                    }
                    0x1b => Scan::OscEscape(text),
                    _ if text.len() >= 1024 => Scan::Ground,
                    _ => {
                        text.push(byte);
                        Scan::Osc(text)
                    }
                },
                Scan::OscEscape(text) => {
                    if byte == b'\\' {
                        events.extend(title(&text));
                    }
                    Scan::Ground
                }
                Scan::Csi(mut text) => match byte {
                    0x40..=0x7e => {
                        if text == b"?2004" && (byte == b'h' || byte == b'l') {
                            events.push(Event::BracketedPaste(byte == b'h'));
                        }
                        Scan::Ground
                    }
                    _ if text.len() >= 32 => Scan::Ground,
                    _ => {
                        text.push(byte);
                        Scan::Csi(text)
                    }
                },
            };
        }
        events
    }
}

fn title(osc: &[u8]) -> Option<Event> {
    let text = String::from_utf8_lossy(osc);
    let (kind, title) = text.split_once(';')?;
    let title = title.trim();
    (matches!(kind, "0" | "2") && !title.is_empty()).then(|| Event::Title(title.to_string()))
}

/// Every terminal the app is hosting, in the order they were opened.
#[derive(Default)]
pub struct Store {
    terminals: Vec<Arc<Terminal>>,
}

impl Store {
    pub fn terminals(&self) -> &[Arc<Terminal>] {
        &self.terminals
    }

    pub fn terminal(&self, id: &str) -> Option<Arc<Terminal>> {
        self.terminals.iter().find(|terminal| terminal.id == id).cloned()
    }

    pub fn terminals_in(&self, cwd: &str) -> Vec<Arc<Terminal>> {
        if self.terminals.is_empty() {
            return Vec::new();
        }
        let key = crate::canonical_path(cwd);
        self.terminals.iter().filter(|terminal| terminal.cwd == cwd || terminal.canonical_cwd == key).cloned().collect()
    }

    /// Opens a shell at `cwd`, or a command in one.
    pub fn open(
        &mut self,
        cwd: &str,
        command: Option<&str>,
        title: Option<&str>,
        session_id: Option<&str>,
        provider: Option<Provider>,
    ) -> Result<Arc<Terminal>, String> {
        let folder = cwd.rsplit('/').next().unwrap_or(cwd);
        let terminal = Arc::new(Terminal::new(cwd, command, title.or(command).unwrap_or(folder), session_id, provider));
        terminal.start()?;
        self.terminals.push(terminal.clone());
        Ok(terminal)
    }

    /// Takes in a terminal started by other means.
    pub fn adopt(&mut self, terminal: Arc<Terminal>) {
        self.terminals.push(terminal);
    }

    /// The terminal already resuming a session, if one is.
    pub fn for_session(&self, session_id: &str) -> Option<Arc<Terminal>> {
        self.terminals.iter().find(|terminal| terminal.session_id.as_deref() == Some(session_id) && terminal.is_running()).cloned()
    }

    pub fn close(&mut self, id: &str) {
        if let Some(index) = self.terminals.iter().position(|terminal| terminal.id == id) {
            self.terminals.remove(index).terminate();
        }
    }

    pub fn close_all(&mut self) {
        for terminal in self.terminals.drain(..) {
            terminal.terminate();
        }
    }

    /// The shells' pids, so the session scan can tell a hosted agent from one elsewhere.
    pub fn hosted_processes(&self) -> Vec<HostedProcess> {
        self.terminals
            .iter()
            .filter(|terminal| terminal.is_running())
            .map(|terminal| HostedProcess { terminal_id: terminal.id.clone(), pid: terminal.shell_pid() })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(String);

    impl Folder {
        fn new(label: &str) -> Folder {
            let path = std::env::temp_dir().join(format!("baboon-hosted-{label}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Folder(std::fs::canonicalize(path).unwrap().to_string_lossy().into_owned())
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A bare `sh` reading no profile: quick to start, and nothing of the user's is run.
    fn bare(folder: &Folder, command: Option<&str>) -> Arc<Terminal> {
        let terminal = Arc::new(Terminal::new(&folder.0, command, "test", None, None));
        let mut env = environment(std::iter::empty());
        env.insert("PATH".into(), "/usr/bin:/bin".into());
        env.insert("PS1".into(), "ready> ".into());
        let arguments: Vec<String> = match command {
            Some(command) => vec!["-c".into(), command.into()],
            None => vec!["-i".into()],
        };
        terminal.start_with("/bin/sh", &arguments, env).unwrap();
        terminal
    }

    fn wait(what: &str, limit: Duration, condition: impl Fn() -> bool) {
        let started = Instant::now();
        while !condition() {
            assert!(started.elapsed() < limit, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn text(terminal: &Terminal) -> String {
        String::from_utf8_lossy(&terminal.output()).into_owned()
    }

    fn alive(pid: i32) -> bool {
        // A zombie still answers kill(pid, 0); its state says Z.
        if unsafe { libc::kill(pid, 0) } != 0 {
            return false;
        }
        let state = crate::shell::run("/bin/ps", &["-o", "stat=", "-p", &pid.to_string()], None, Duration::from_secs(5))
            .map(|result| result.stdout)
            .unwrap_or_default();
        !state.trim().starts_with('Z') && !state.trim().is_empty()
    }

    #[test]
    fn what_is_typed_reaches_the_program_and_its_output_comes_back_in_order() {
        let folder = Folder::new("typed");
        let terminal = bare(&folder, None);
        assert!(terminal.is_running() && terminal.shell_pid() > 0);
        wait("the prompt", Duration::from_secs(10), || text(&terminal).contains("ready> "));
        terminal.type_text("echo one-$((40+2)); pwd; tty", true);
        wait("the answer", Duration::from_secs(10), || {
            text(&terminal).contains("one-42")
                && text(&terminal).contains(if cfg!(target_os = "macos") { "/dev/ttys" } else { "/dev/pts/" })
        });
        let output = text(&terminal);
        assert!(output.contains(&folder.0), "the shell runs in the folder it was opened at: {output}");
        assert_eq!(terminal.live_cwd(), folder.0);
        assert!(terminal.quiet_for().is_some());

        // A view attached now is handed everything so far, then what follows, and a second
        // view takes its place: a terminal has one current view.
        let seen: Arc<Mutex<Vec<u8>>> = Arc::default();
        let sink = seen.clone();
        assert_eq!(terminal.attach(move |bytes| lock(&sink).extend_from_slice(bytes)), 0);
        assert_eq!(*lock(&seen), terminal.output(), "the backlog first, byte for byte");
        terminal.type_text("printf 'after-%s\\n' attach", true);
        wait("output to the view", Duration::from_secs(10), || String::from_utf8_lossy(&lock(&seen)).contains("after-attach"));
        let later: Arc<Mutex<Vec<u8>>> = Arc::default();
        let sink = later.clone();
        terminal.attach(move |bytes| lock(&sink).extend_from_slice(bytes));
        let before = lock(&seen).len();
        terminal.type_text("echo second-view", true);
        wait("output to the second view", Duration::from_secs(10), || {
            String::from_utf8_lossy(&lock(&later)).contains("\r\nsecond-view\r\n")
        });
        assert_eq!(lock(&seen).len(), before, "a late callback to the old view never arrives");

        // The size reaches the program; a placeholder size is ignored.
        terminal.resize(101, 37);
        terminal.resize(0, 0);
        assert_eq!(terminal.size(), (101, 37));
        terminal.type_text("stty size", true);
        wait("the size", Duration::from_secs(10), || text(&terminal).contains("37 101"));

        // The title a program sets and the paste mode it asks for are heard, split across reads or not.
        terminal.type_text("printf '\\033]0;agent at work\\007\\033[?2004h'", true);
        wait("the title", Duration::from_secs(10), || terminal.title() == "agent at work" && terminal.bracketed_paste());
        terminal.type_text("cat -v", true);
        wait("cat to start", Duration::from_secs(10), || text(&terminal).contains("cat -v\r\n"));
        terminal.paste("pasted text");
        terminal.insert_dropped(&["/tmp/a file.txt"]);
        // Nothing was submitted; the line is ended here so `cat` hands back what it was given.
        terminal.send(b"\n");
        // Twice over: once as the terminal echoes what was typed, once as `cat` hands it back.
        // Only the second says `cat` is the program in front, which is what Ctrl-C must reach:
        // sent on the echo alone, it can land on the shell while `cat` is still starting.
        wait("the paste, bracketed", Duration::from_secs(10), || {
            text(&terminal).matches("^[[200~pasted text^[[201~").count() >= 2
                && text(&terminal).matches("^[[200~'/tmp/a file.txt' ^[[201~").count() >= 2
        });
        // Ctrl-C stops what runs inside and leaves the shell.
        let prompts = text(&terminal).matches("ready> ").count();
        terminal.interrupt();
        // The interrupt flushes what was typed and not yet read: the next line waits for the prompt.
        wait("the prompt after Ctrl-C", Duration::from_secs(10), || text(&terminal).matches("ready> ").count() > prompts);
        terminal.type_text("echo still-$((1+1))", true);
        wait("the shell after Ctrl-C", Duration::from_secs(10), || text(&terminal).contains("still-2"));
        assert!(terminal.is_running());

        // The program ending is heard, with its code.
        terminal.type_text("exit 7", true);
        wait("the exit", Duration::from_secs(10), || !terminal.is_running());
        assert_eq!(terminal.exit_code(), Some(7));
        assert!(!terminal.send(b"x"), "nothing is typed into a terminal that ended");
    }

    /// Control-C stops what runs in a terminal even when the app itself was started with the
    /// interrupt ignored, as a background job of a script is: the program starts with the
    /// system's own dispositions.
    #[test]
    fn control_c_stops_the_program_however_the_app_was_started() {
        let folder = Folder::new("interrupt");
        // SAFETY: the interrupt's disposition is set and put back around the start alone; it
        // is what a child inherits that is under test.
        let before = unsafe { libc::signal(libc::SIGINT, libc::SIG_IGN) };
        let terminal = bare(&folder, Some("echo started; exec sleep 600"));
        unsafe { libc::signal(libc::SIGINT, before) };
        wait("the program", Duration::from_secs(10), || text(&terminal).contains("started"));
        assert!(terminal.is_running());
        assert!(terminal.send(&[3]));
        wait("the program to stop", Duration::from_secs(10), || !terminal.is_running());
    }

    /// A closed terminal takes its shell, and what runs in it, with it.
    #[test]
    fn terminate_ends_the_shell_and_what_it_runs() {
        let folder = Folder::new("terminate");
        // A shell that ignores TERM, as an interactive zsh does, with a child of its own.
        let terminal = bare(&folder, Some("trap '' TERM; sleep 600 & echo child=$!; wait"));
        wait("the child", Duration::from_secs(10), || text(&terminal).contains("child="));
        let shell = terminal.shell_pid();
        let output = text(&terminal);
        let sleeper: i32 =
            output.split("child=").nth(1).and_then(|rest| rest.split_whitespace().next()).and_then(|pid| pid.parse().ok()).unwrap();
        assert!(alive(shell) && alive(sleeper));
        terminal.terminate();
        wait("the shell and its child to end", Duration::from_secs(12), || !alive(shell) && !alive(sleeper));
        wait("the terminal to hear it", Duration::from_secs(5), || !terminal.is_running());
        terminal.terminate();
    }

    #[test]
    fn text_is_typed_once_the_program_has_gone_quiet() {
        let folder = Folder::new("settled");
        let terminal = bare(&folder, Some("printf 'drawing'; sleep 0.3; printf ' done\\n'; read line; echo got:$line"));
        terminal.type_when_settled("hello there", Duration::from_millis(300), Duration::from_secs(10));
        wait("the line to be read", Duration::from_secs(10), || text(&terminal).contains("got:hello there"));
        let output = text(&terminal);
        assert!(output.find(" done").unwrap() < output.find("hello there").unwrap(), "typed after the program finished drawing: {output}");
    }

    #[test]
    fn the_store_finds_terminals_by_folder_and_session_and_closes_them() {
        let folder = Folder::new("store");
        let mut store = Store::default();
        assert!(store.terminals_in(&folder.0).is_empty());
        let resumed = Arc::new(Terminal::new(&folder.0, Some("claude --resume abc"), "claude", Some("abc"), Some(Provider::ClaudeCode)));
        let mut env = environment(std::iter::empty());
        env.insert("PATH".into(), "/usr/bin:/bin".into());
        resumed.start_with("/bin/sh", &["-c".into(), "sleep 600".into()], env).unwrap();
        store.adopt(resumed.clone());
        store.adopt(bare(&folder, Some("sleep 600")));
        assert_eq!(store.terminals().len(), 2);
        assert_eq!(store.terminals_in(&folder.0).len(), 2);
        // The folder by another spelling is the same folder.
        let spelled = folder.0.replacen("/private/var/", "/var/", 1);
        assert_eq!(store.terminals_in(&spelled).len(), 2);
        assert_eq!(store.for_session("abc").map(|terminal| terminal.id.clone()), Some(resumed.id.clone()));
        assert!(store.for_session("other").is_none());
        assert_eq!(
            store.hosted_processes().iter().map(|hosted| hosted.pid).collect::<Vec<_>>(),
            store.terminals().iter().map(|terminal| terminal.shell_pid()).collect::<Vec<_>>()
        );
        assert_eq!(
            (resumed.folder_name(), resumed.title(), resumed.id.len()),
            (folder.0.rsplit('/').next().unwrap().to_string(), "claude".to_string(), 36)
        );

        let pid = resumed.shell_pid();
        store.close(&resumed.id);
        assert!(store.terminal(&resumed.id).is_none() && store.terminals().len() == 1);
        wait("the closed terminal's shell to end", Duration::from_secs(12), || !alive(pid));
        assert!(store.for_session("abc").is_none());
        let other = store.terminals()[0].shell_pid();
        store.close_all();
        assert!(store.terminals().is_empty());
        wait("the rest to end", Duration::from_secs(12), || !alive(other));
    }

    #[test]
    fn the_environment_is_a_terminals_and_carries_no_agent_markers() {
        let own = [
            ("HOME", "/Users/someone"),
            ("CLAUDECODE", "1"),
            ("CLAUDE_CODE_ENTRYPOINT", "cli"),
            ("CODEX_SANDBOX", "x"),
            ("CLAUDE_CONFIG_DIR", "/c"),
            ("CODEX_HOME", "/x"),
            ("__CFBundleIdentifier", "sh.baboon.app"),
            ("XPC_FLAGS", "0"),
            ("LANG", "fr_FR.UTF-8"),
        ];
        let env = environment(own.iter().map(|(key, value)| (key.to_string(), value.to_string())));
        assert_eq!(
            (env["TERM"].as_str(), env["COLORTERM"].as_str(), env["TERM_PROGRAM"].as_str(), env["LANG"].as_str(), env["LC_CTYPE"].as_str()),
            ("xterm-256color", "truecolor", "Baboon.sh", "fr_FR.UTF-8", "UTF-8")
        );
        assert_eq!(env["TERM_PROGRAM_VERSION"], env!("CARGO_PKG_VERSION"));
        for gone in ["CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT", "CODEX_SANDBOX", "__CFBundleIdentifier", "XPC_FLAGS"] {
            assert!(!env.contains_key(gone), "{gone}");
        }
        assert!(
            env.contains_key("CLAUDE_CONFIG_DIR") && env.contains_key("CODEX_HOME"),
            "where the CLIs keep their homes is the user's choice, kept"
        );
        assert_eq!(environment(std::iter::empty())["LANG"], "en_US.UTF-8");

        assert_eq!(shell_arguments("/bin/zsh", None), ["-l", "-i"]);
        assert_eq!(
            shell_arguments("/bin/zsh", Some("claude --resume abc")),
            ["-l", "-i", "-c", "claude --resume abc; exec \"/bin/zsh\" -l -i"]
        );
        assert_eq!(typed("one line\n"), "one line");
        assert_eq!(typed("two\nlines\n"), "\u{1b}[200~two\nlines\u{1b}[201~");
        assert_eq!((Scrollback::default().lines(), Scrollback::Short.lines(), Scrollback::Longest.lines()), (10_000, 2_000, 50_000));

        // Sequences split across reads, a string terminator, and what is not a title.
        let mut scan = Scan::default();
        let mut titles = Vec::new();
        for chunk in
            [&b"text\x1b]2;half"[..], b" and half\x1b", b"\\more\x1b[?20", b"04h\x1b]7;file:///x\x07\x1b]0;  \x07\x1b[?2004l\x1b[31m"]
        {
            for event in scan.feed(chunk) {
                titles.push(match event {
                    Event::Title(title) => title,
                    Event::BracketedPaste(on) => format!("paste={on}"),
                });
            }
        }
        assert_eq!(titles, ["half and half", "paste=true", "paste=false"]);
    }
}

//! What the app does with its hosted terminals: starting an agent's real CLI in one, continuing
//! a past session, typing a message to a session, moving a session here from another window,
//! and being the host the review loops and the routines start their runs in.
//!
//! An agent here is always the CLI's own interactive program in a real terminal, on the user's
//! subscription: an opening prompt goes on the command line the way each CLI takes one, never
//! through a print mode, `exec`, or an API.

use crate::engine::Engine;
use crate::hosted::{Store, Terminal};
use crate::process::Provider;
use crate::review_settings::Loop;
use crate::sessions::{Host, Session, State};
use crate::terminals::shell_quoted;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// How long a terminal whose session the scan has not tied to it yet counts as at work: a run
/// is never doubled over one that may be.
pub const UNTIED_GRACE: f64 = 30.0 * 60.0;

/// The command a fresh session starts with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub command: String,
    /// Claude Code takes its session id on the command line, so the log this process writes is
    /// known from the first second, never guessed; the others pick their own.
    pub session_id: Option<String>,
    /// A prompt typed once the program's screen is up: Crush takes none on its command line.
    pub typed: Option<String>,
}

pub fn launch(provider: Provider, prompt: Option<&str>, new_id: impl FnOnce() -> String) -> Launch {
    let (mut command, session_id) = match provider {
        Provider::ClaudeCode => {
            let id = new_id();
            (format!("claude --session-id {id}"), Some(id))
        }
        Provider::Codex => ("codex".to_string(), None),
        Provider::Droid => ("droid".to_string(), None),
        Provider::Crush => ("crush".to_string(), None),
    };
    let opening = prompt.map(str::trim).filter(|prompt| !prompt.is_empty());
    let mut typed = None;
    match opening {
        Some(opening) if provider == Provider::Crush => typed = Some(opening.to_string()),
        Some(opening) => command = format!("{command} {}", shell_quoted(opening)),
        None => {}
    }
    Launch { command, session_id, typed }
}

/// What continuing a session came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resume {
    /// It runs in a terminal here already: that terminal, to show.
    Showing(String),
    /// Its CLI was quit but its terminal is still a shell at the prompt: continued there.
    Typed(String),
    /// A new terminal was opened on it.
    Opened(String),
    /// It cannot be continued, and why.
    Refused(String),
}

type Starter = Box<dyn Fn(&Arc<Terminal>) -> Result<(), String> + Send>;

/// The hosted terminals and what the last scan said of the sessions in them.
pub struct Hosting {
    pub store: Store,
    /// Sessions by worktree, as the activity scan last found them.
    sessions: HashMap<String, Vec<Session>>,
    /// Terminals asked to be put on screen, oldest first, for the window to take.
    shown: Vec<String>,
    starter: Starter,
    /// How long a typed opening prompt waits for the program to go quiet, and its limit.
    settle: (Duration, Duration),
}

impl Default for Hosting {
    fn default() -> Hosting {
        Hosting::starting(|terminal| terminal.start())
    }
}

impl Hosting {
    /// With what starts a terminal given: a test starts a bare shell and never an agent's CLI.
    pub fn starting(starter: impl Fn(&Arc<Terminal>) -> Result<(), String> + Send + 'static) -> Hosting {
        Hosting {
            store: Store::default(),
            sessions: HashMap::new(),
            shown: Vec::new(),
            starter: Box::new(starter),
            settle: (Duration::from_secs(1), Duration::from_secs(20)),
        }
    }

    /// The scan's latest sessions, kept for who is at work in which terminal.
    pub fn adopt_sessions(&mut self, sessions: HashMap<String, Vec<Session>>) {
        self.sessions = sessions;
    }

    pub fn sessions_in(&self, terminal: &str) -> Vec<&Session> {
        self.sessions
            .values()
            .flatten()
            .filter(|session| matches!(&session.host, Some(Host::Baboon { terminal_id, .. }) if terminal_id == terminal))
            .collect()
    }

    /// The terminals asked to be shown since the last look.
    pub fn take_shown(&mut self) -> Vec<String> {
        std::mem::take(&mut self.shown)
    }

    /// A shell at `path` inside the app, or a command in one. `show: false` opens it without
    /// putting it on screen: a review loop's run, started while the window shows something
    /// else, is a row in its pod's sidebar and nothing more.
    pub fn open(
        &mut self,
        path: &str,
        command: Option<&str>,
        title: Option<&str>,
        session_id: Option<&str>,
        provider: Option<Provider>,
        show: bool,
    ) -> Result<Arc<Terminal>, String> {
        let folder = path.rsplit('/').next().unwrap_or(path);
        let terminal = Arc::new(Terminal::new(path, command, title.or(command).unwrap_or(folder), session_id, provider));
        (self.starter)(&terminal)?;
        self.store.adopt(terminal.clone());
        if show {
            self.shown.push(terminal.id.clone());
        }
        Ok(terminal)
    }

    /// Starts a fresh agent session in a hosted terminal at `path`, `prompt` its first message.
    pub fn start_agent(
        &mut self,
        provider: Provider,
        path: &str,
        prompt: Option<&str>,
        title: Option<&str>,
        show: bool,
    ) -> Result<Arc<Terminal>, String> {
        let launch = launch(provider, prompt, || Uuid::new_v4().to_string());
        let folder = path.rsplit('/').next().unwrap_or(path);
        let named = format!("{} · {folder}", provider.title());
        let terminal =
            self.open(path, Some(&launch.command), Some(title.unwrap_or(&named)), launch.session_id.as_deref(), Some(provider), show)?;
        if let Some(typed) = &launch.typed {
            terminal.type_when_settled(typed, self.settle.0, self.settle.1);
        }
        Ok(terminal)
    }

    /// Continues a session in a terminal the app hosts, or shows the one already doing so.
    pub fn resume(&mut self, session: &Session) -> Resume {
        if session.state.is_live() {
            if let Some(Host::Baboon { terminal_id, .. }) = &session.host {
                if self.store.terminal(terminal_id).is_some() {
                    self.shown.push(terminal_id.clone());
                    return Resume::Showing(terminal_id.clone());
                }
            }
            return Resume::Refused(format!(
                "{} is still running this session in another window. Bring that window to the front, or stop it there first.",
                session.provider.title()
            ));
        }
        if let Some(running) = self.store.for_session(&session.session_id) {
            running.type_text(&session.resume_command(), true);
            self.shown.push(running.id.clone());
            return Resume::Typed(running.id.clone());
        }
        match self.open(
            &session.cwd,
            Some(&session.resume_command()),
            Some(&session.title),
            Some(&session.session_id),
            Some(session.provider),
            true,
        ) {
            Ok(terminal) => Resume::Opened(terminal.id.clone()),
            Err(error) => Resume::Refused(error),
        }
    }

    /// Stops a session where it runs (its conversation so far is saved) and continues it here.
    /// `stop(pid, force)` signals it and `alive(pid)` says whether it is still there; a
    /// stubborn one is killed after `patience`.
    pub fn move_here(&mut self, session: &Session, stop: &dyn Fn(i32, bool), alive: &dyn Fn(i32) -> bool, patience: Duration) -> Resume {
        let Some(Host::External { pid }) = session.host else { return self.resume(session) };
        stop(pid, false);
        let started = std::time::Instant::now();
        while started.elapsed() < patience && alive(pid) {
            std::thread::sleep(Duration::from_millis(50).min(patience));
        }
        if alive(pid) {
            stop(pid, true);
            std::thread::sleep(Duration::from_millis(400).min(patience));
        }
        let mut ended = session.clone();
        ended.state = State::Ended;
        ended.host = None;
        self.resume(&ended)
    }

    /// Types a message into the hosted terminal a session runs in. False when the session is
    /// not hosted here (running elsewhere, or not running), so a view can say what to do.
    pub fn send(&self, text: &str, session: &Session) -> bool {
        let hosted = match &session.host {
            Some(Host::Baboon { terminal_id, .. }) => self.store.terminal(terminal_id),
            _ => None,
        }
        .or_else(|| self.store.for_session(&session.session_id));
        match hosted {
            Some(terminal) if terminal.is_running() => {
                terminal.type_text(text, true);
                true
            }
            _ => false,
        }
    }

    /// Ctrl-C into the hosted terminal a session runs in: what the agent is doing stops, the
    /// session stays. False when the session is not hosted here.
    pub fn interrupt(&self, session: &Session) -> bool {
        let hosted = match &session.host {
            Some(Host::Baboon { terminal_id, .. }) => self.store.terminal(terminal_id),
            _ => None,
        }
        .or_else(|| self.store.for_session(&session.session_id));
        match hosted {
            Some(terminal) if terminal.is_running() => {
                terminal.interrupt();
                true
            }
            _ => false,
        }
    }

    /// Closes a terminal. Answers the sessions that were in it: the user is ending them, so
    /// their stopping is not news.
    pub fn close(&mut self, id: &str) -> Vec<String> {
        let sessions = self.sessions_in(id).iter().map(|session| session.session_id.clone()).collect();
        self.store.close(id);
        self.shown.retain(|shown| shown != id);
        sessions
    }

    /// What moving a hosted terminal's job to the user's terminal app runs there: an agent's
    /// command, or nothing for a plain shell (the folder is opened). The hosted one closes.
    pub fn pop_out(&mut self, id: &str) -> Option<(Option<String>, String)> {
        let terminal = self.store.terminal(id)?;
        self.close(id);
        Some((terminal.command.clone(), terminal.cwd.clone()))
    }

    /// Where the run in `terminal` stands: its agent at work, waiting, or done; nothing once the
    /// terminal is gone. `started_at` is when the run began, seconds since 1970.
    pub fn run_state(&self, terminal: Option<&str>, started_at: Option<f64>, now: f64) -> Option<State> {
        let terminal = self.store.terminal(terminal?)?;
        if !terminal.is_running() {
            return Some(State::Ended);
        }
        let states: Vec<State> = self.sessions_in(&terminal.id).iter().map(|session| session.state).collect();
        if states.contains(&State::Working) {
            return Some(State::Working);
        }
        if states.contains(&State::Waiting) {
            return Some(State::Waiting);
        }
        // A session the scan has not tied to the terminal yet: at work, as far as anyone can tell.
        Some(if now - started_at.unwrap_or(f64::MIN) < UNTIED_GRACE { State::Working } else { State::Waiting })
    }
}

impl crate::review_runs::Host for Hosting {
    fn start_agent(&mut self, agent: Provider, path: &str, prompt: &str, title: &str, show: bool) -> Option<String> {
        Hosting::start_agent(self, agent, path, Some(prompt), Some(title), show).ok().map(|terminal| terminal.id.clone())
    }

    fn terminal_exists(&self, id: &str) -> bool {
        self.store.terminal(id).is_some()
    }

    fn close_terminal(&mut self, id: &str) {
        self.close(id);
    }

    fn loop_is_busy(&self, review_loop: &Loop, now: f64) -> bool {
        let Some(terminal) =
            review_loop.last_terminal.as_deref().and_then(|id| self.store.terminal(id)).filter(|terminal| terminal.is_running())
        else {
            return false;
        };
        let states: Vec<State> = self.sessions_in(&terminal.id).iter().map(|session| session.state).collect();
        if states.is_empty() {
            return now - review_loop.last_run_at.map(|at| at as f64).unwrap_or(f64::MIN) < UNTIED_GRACE;
        }
        states.contains(&State::Working)
    }
}

impl Engine {
    /// Where a routine's last run stands.
    pub fn routine_run_state(&self, routine: &crate::routines::Routine, hosting: &Hosting, now: i64) -> Option<State> {
        hosting.run_state(routine.last_terminal.as_deref(), routine.last_run_at.map(|at| at as f64), now as f64)
    }

    /// Runs a routine now: its agent's CLI in a hosted terminal at its repository's main
    /// checkout. `background` is the schedule's run, which is not put on screen and closes the
    /// schedule's previous terminal once its agent is done with its turn, so a routine that
    /// runs every morning does not pile up terminals; a run started by hand is never closed.
    /// Answers why it could not start, when it could not; the reason goes on the card.
    pub fn run_routine(
        &mut self,
        id: Uuid,
        background: bool,
        hosting: &mut Hosting,
        places: &crate::skills::Places,
        now: i64,
        zone: crate::routines::Zone,
    ) -> Option<String> {
        let Some(routine) = self.routine(id) else { return Some("The routine is gone".into()) };
        let refused = |engine: &mut Engine, message: String| {
            engine.routine_refused(id, &message);
            Some(message)
        };
        if let Some(reason) = self.routine_unavailable_reason(&routine) {
            return refused(self, reason);
        }
        let Some(path) = self.routine_place(&routine).map(|(_, _, path)| path) else {
            return refused(self, "It has nowhere to run".into());
        };
        if let Some(problem) = self.routine_start_problem(&routine, places) {
            return refused(self, problem);
        }
        let Some(agent) = Provider::from_raw(&routine.agent) else {
            return refused(self, format!("{} is not an agent Baboon.sh knows", routine.agent));
        };
        if background
            && routine.last_run_scheduled
            && self.routine_run_state(&routine, hosting, now).is_some_and(|state| state != State::Working)
        {
            if let Some(old) = routine.last_terminal.as_deref() {
                hosting.close(old);
            }
        }
        let prompt = self.routine_prompt(&routine, now, zone);
        match hosting.start_agent(agent, &path, Some(&prompt), Some(&routine.name), !background) {
            Ok(terminal) => {
                self.routine_started(id, &terminal.id, terminal.session_id.as_deref(), background, now);
                None
            }
            Err(error) => refused(self, error),
        }
    }

    /// The half-minute look at the schedules, with the hosted terminals as where runs start.
    pub fn check_routines(
        &mut self,
        hosting: &mut Hosting,
        places: &crate::skills::Places,
        now: i64,
        zone: crate::routines::Zone,
    ) -> Vec<crate::routines::Notice> {
        let busy: Vec<Uuid> = self
            .routines()
            .iter()
            .filter(|routine| self.routine_run_state(routine, hosting, now) == Some(State::Working))
            .map(|routine| routine.id)
            .collect();
        self.check_routine_schedules(now, zone, &|routine| busy.contains(&routine.id), &mut |engine, routine| {
            engine.run_routine(routine.id, true, hosting, places, now, zone)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review_runs::Host as _;
    use crate::routines::{Mode, Routine, Zone};
    use serde_json::json;
    use std::time::Instant;

    struct Home(std::path::PathBuf);

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn home(label: &str) -> Home {
        let path = std::env::temp_dir().join(format!("baboon-hosting-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join("root/api")).unwrap();
        Home(std::fs::canonicalize(path).unwrap())
    }

    /// Terminals that run `cat` in a bare shell: whatever would have been an agent's command is
    /// only recorded on the terminal, never run.
    fn hosting() -> Hosting {
        let mut hosting = Hosting::starting(|terminal| {
            let mut env = crate::hosted::environment(std::iter::empty());
            env.insert("PATH".into(), "/usr/bin:/bin".into());
            terminal.start_with("/bin/sh", &["-c".into(), "printf 'up\\n'; cat".into()], env)
        });
        hosting.settle = (Duration::from_millis(200), Duration::from_secs(5));
        hosting
    }

    fn wait(what: &str, condition: impl Fn() -> bool) {
        let started = Instant::now();
        while !condition() {
            assert!(started.elapsed() < Duration::from_secs(10), "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn text(terminal: &Terminal) -> String {
        String::from_utf8_lossy(&terminal.output()).into_owned()
    }

    #[test]
    fn each_agent_starts_as_its_own_interactive_cli() {
        let id = || "0b6f".to_string();
        assert_eq!(
            launch(Provider::ClaudeCode, None, id),
            Launch { command: "claude --session-id 0b6f".into(), session_id: Some("0b6f".into()), typed: None }
        );
        assert_eq!(
            launch(Provider::ClaudeCode, Some("  /review it's ready\n"), id).command,
            "claude --session-id 0b6f '/review it'\\''s ready'"
        );
        assert_eq!(launch(Provider::Codex, Some("$sweep"), id), Launch { command: "codex '$sweep'".into(), session_id: None, typed: None });
        assert_eq!(launch(Provider::Droid, Some("   "), id).command, "droid");
        assert_eq!(
            launch(Provider::Crush, Some("look around"), id),
            Launch { command: "crush".into(), session_id: None, typed: Some("look around".into()) }
        );
        for provider in [Provider::ClaudeCode, Provider::Codex, Provider::Droid, Provider::Crush] {
            let command = launch(provider, Some("hello"), id).command;
            assert!(
                !command.contains(" -p") && !command.contains("exec") && !command.contains("--print"),
                "never a headless run: {command}"
            );
        }
    }

    #[test]
    fn agents_start_resume_take_messages_and_close_in_hosted_terminals() {
        let home = home("agents");
        let path = home.0.join("root/api").to_string_lossy().into_owned();
        let mut hosting = hosting();
        let claude = hosting.start_agent(Provider::ClaudeCode, &path, Some("/standup"), None, true).unwrap();
        let session_id = claude.session_id.clone().unwrap();
        assert_eq!(claude.command.as_deref(), Some(format!("claude --session-id {session_id} '/standup'").as_str()));
        assert_eq!((claude.title(), claude.provider, session_id.len()), ("Claude Code · api".to_string(), Some(Provider::ClaudeCode), 36));
        assert_eq!(session_id, session_id.to_lowercase());
        // Not shown: a row and nothing more.
        let crush = hosting.start_agent(Provider::Crush, &path, Some("look around"), Some("Sweep"), false).unwrap();
        assert_eq!((crush.command.as_deref(), crush.title(), crush.session_id.clone()), (Some("crush"), "Sweep".to_string(), None));
        assert_eq!(hosting.take_shown(), std::slice::from_ref(&claude.id));
        assert!(hosting.take_shown().is_empty());
        // Crush's prompt is typed once its screen is up and quiet.
        wait("the typed opening prompt", || text(&crush).contains("look around"));
        assert!(!text(&claude).contains("/standup"), "the others take theirs on the command line");

        // The scan ties a working session to the terminal: a message is typed into it.
        let mut session = Session::bare(Provider::ClaudeCode, &session_id, &path);
        session.title = "Standup".into();
        session.state = State::Working;
        session.host = Some(Host::Baboon { terminal_id: claude.id.clone(), pid: claude.shell_pid() });
        hosting.adopt_sessions(HashMap::from([(path.clone(), vec![session.clone()])]));
        assert!(hosting.send("carry on", &session));
        wait("the message", || text(&claude).contains("carry on"));
        assert_eq!(hosting.resume(&session), Resume::Showing(claude.id.clone()));
        assert_eq!(hosting.run_state(Some(&claude.id), None, 0.0), Some(State::Working));
        assert_eq!(hosting.run_state(Some("gone"), None, 0.0), None);
        // Untied yet: at work for half an hour, then taken to be waiting.
        assert_eq!(hosting.run_state(Some(&crush.id), Some(1000.0), 1000.0 + 60.0), Some(State::Working));
        assert_eq!(hosting.run_state(Some(&crush.id), Some(1000.0), 1000.0 + UNTIED_GRACE), Some(State::Waiting));

        // Running in another window: not continued here, and not typed into.
        let mut elsewhere = Session::bare(Provider::Codex, "s-2", &path);
        elsewhere.state = State::Waiting;
        elsewhere.host = Some(Host::External { pid: 1 });
        assert_eq!(
            hosting.resume(&elsewhere),
            Resume::Refused(
                "Codex is still running this session in another window. Bring that window to the front, or stop it there first.".into()
            )
        );
        assert!(!hosting.send("hello", &elsewhere));
        assert!(!hosting.interrupt(&elsewhere), "nor interrupted from here");
        // Stopped there and continued here: asked nicely, then killed when it will not go.
        let signals = std::sync::Mutex::new(Vec::new());
        let moved =
            hosting.move_here(&elsewhere, &|pid, force| signals.lock().unwrap().push((pid, force)), &|_| true, Duration::from_millis(120));
        assert_eq!(*signals.lock().unwrap(), [(1, false), (1, true)]);
        let Resume::Opened(moved) = moved else { panic!("{moved:?}") };
        let moved = hosting.store.terminal(&moved).unwrap();
        assert_eq!((moved.command.as_deref(), moved.session_id.as_deref()), (Some("codex resume s-2"), Some("s-2")));

        // A past session whose terminal is still a shell at the prompt is continued there.
        let mut past = session.clone();
        past.state = State::Ended;
        past.host = None;
        assert_eq!(hosting.resume(&past), Resume::Typed(claude.id.clone()));
        wait("the resume command, typed", || text(&claude).contains(&format!("claude --resume {session_id}")));
        // One with no terminal gets a new one, shown.
        let old = Session::bare(Provider::Crush, "c-9", &path);
        let Resume::Opened(opened) = hosting.resume(&old) else { panic!() };
        assert_eq!(hosting.store.terminal(&opened).unwrap().command.as_deref(), Some("crush --session c-9"));
        assert_eq!(hosting.take_shown(), [claude.id.clone(), moved.id.clone(), claude.id.clone(), opened.clone()]);

        // Closing answers whose stopping is not news; popping out hands over the command.
        assert_eq!(hosting.close(&claude.id), std::slice::from_ref(&session_id));
        assert!(!hosting.send("anyone?", &session));
        assert_eq!(hosting.pop_out(&opened), Some((Some("crush --session c-9".into()), path.clone())));
        assert_eq!(hosting.pop_out(&opened), None);
        assert_eq!(hosting.store.terminals().len(), 2);
        hosting.store.close_all();
    }

    #[test]
    fn a_review_loop_is_busy_while_its_terminal_may_be_at_work() {
        let home = home("loops");
        let path = home.0.join("root/api").to_string_lossy().into_owned();
        let mut hosting = hosting();
        let id = crate::review_runs::Host::start_agent(&mut hosting, Provider::Codex, &path, "$review 12", "Review #12", false).unwrap();
        assert!(hosting.terminal_exists(&id) && hosting.take_shown().is_empty());
        let mut review = Loop::new("acme/api", 12, Provider::Codex);
        assert!(!hosting.loop_is_busy(&review, 5000.0), "a loop that never ran");
        review.last_terminal = Some(id.clone());
        review.last_run_at = Some(5000);
        assert!(hosting.loop_is_busy(&review, 5000.0 + 60.0), "untied yet: taken to be at work");
        assert!(!hosting.loop_is_busy(&review, 5000.0 + UNTIED_GRACE));
        let mut session = Session::bare(Provider::Codex, "s-1", &path);
        session.host = Some(Host::Baboon { terminal_id: id.clone(), pid: 0 });
        session.state = State::Waiting;
        hosting.adopt_sessions(HashMap::from([(path.clone(), vec![session.clone()])]));
        assert!(!hosting.loop_is_busy(&review, 5000.0 + 60.0), "its turn is over");
        session.state = State::Working;
        hosting.adopt_sessions(HashMap::from([(path.clone(), vec![session])]));
        assert!(hosting.loop_is_busy(&review, 5000.0 + UNTIED_GRACE * 2.0));
        hosting.close_terminal(&id);
        assert!(!hosting.terminal_exists(&id) && !hosting.loop_is_busy(&review, 5000.0));
    }

    #[test]
    fn a_routine_runs_in_a_hosted_terminal_and_the_schedule_tidies_only_its_own() {
        let home = home("routines");
        let root = home.0.join("root").to_string_lossy().into_owned();
        let project = "11111111-1111-1111-1111-111111111111";
        let state = json!({
            "settings": { "themeID": "ember" }, "selectedProjectID": project, "pods": [],
            "projects": [{ "id": project, "name": "Demo", "rootPath": root, "createdAt": "2026-12-18T00:00:00Z", "worktreesSuffix": ".worktrees", "repos": [{ "name": "api" }] }]
        });
        std::fs::write(home.0.join("state.json"), serde_json::to_vec(&state).unwrap()).unwrap();
        let mut engine = Engine::open(&home.0).unwrap();
        let places = crate::skills::Places::at(&home.0);
        let zone = Zone::Fixed(0);
        let mut hosting = hosting();
        assert_eq!(engine.run_routine(Uuid::new_v4(), false, &mut hosting, &places, 0, zone).as_deref(), Some("The routine is gone"));

        let mut routine = Routine::new("Sweep", Uuid::parse_str(project).unwrap());
        routine.agent = "codex".into();
        routine.invocation = "$sweep".into();
        routine.schedule.enabled = true;
        routine.schedule.mode = Mode::Run;
        let monday = crate::time::parse_iso("2026-09-28T08:00:00Z").unwrap() as i64;
        engine.save_routine(&routine, monday);

        // By hand: shown, and recorded as not the schedule's.
        let quarter_to = monday + 2700;
        assert_eq!(engine.run_routine(routine.id, false, &mut hosting, &places, quarter_to, zone), None);
        let by_hand = engine.routine(routine.id).unwrap();
        let first = hosting.store.terminal(by_hand.last_terminal.as_deref().unwrap()).unwrap();
        assert_eq!(
            (first.command.as_deref(), first.title(), first.cwd.clone()),
            (Some("codex '$sweep'"), "Sweep".to_string(), format!("{root}/api"))
        );
        assert_eq!((by_hand.last_run_at, by_hand.last_run_scheduled, by_hand.note.clone()), (Some(quarter_to), false, None));
        assert_eq!(hosting.take_shown(), std::slice::from_ref(&first.id));
        assert_eq!(engine.routine_run_state(&by_hand, &hosting, quarter_to + 60), Some(State::Working));

        // Nine o'clock while that run may still be at work: skipped, never doubled.
        let nine = monday + 3600 + 20;
        let notices = engine.check_routines(&mut hosting, &places, nine, zone);
        assert_eq!(notices, [crate::routines::Notice::Skipped { id: routine.id }]);
        assert_eq!(hosting.store.terminals().len(), 1);
        assert_eq!(engine.routine(routine.id).unwrap().note.as_deref(), Some("Skipped the 09:00 run: the last run was still at work"));

        // Tuesday: the run by hand is long done with its turn. The schedule starts its own,
        // off screen, and leaves the terminal started by hand alone.
        let tuesday = nine + 86_400;
        let notices = engine.check_routines(&mut hosting, &places, tuesday, zone);
        assert!(matches!(&notices[..], [crate::routines::Notice::Ran { title, .. }] if title == "Sweep started"), "{notices:?}");
        let scheduled = engine.routine(routine.id).unwrap();
        assert!(scheduled.last_run_scheduled && scheduled.last_terminal.as_deref() != Some(first.id.as_str()));
        assert_eq!(hosting.store.terminals().len(), 2, "a run started by hand is never closed by the app");
        assert!(hosting.take_shown().is_empty());
        // Wednesday: the schedule's previous terminal is closed by the schedule's next run.
        let previous = scheduled.last_terminal.clone().unwrap();
        let wednesday = tuesday + 86_400;
        engine.check_routines(&mut hosting, &places, wednesday, zone);
        assert!(hosting.store.terminal(&previous).is_none() && hosting.store.terminal(&first.id).is_some());
        assert_eq!(hosting.store.terminals().len(), 2);

        // Its folder gone: said on the card, and nothing is started.
        std::fs::remove_dir_all(home.0.join("root/api")).unwrap();
        let problem = engine.run_routine(routine.id, false, &mut hosting, &places, wednesday + 5, zone);
        assert_eq!(problem.as_deref(), Some(format!("{root}/api is not there").as_str()));
        assert_eq!(engine.routine(routine.id).unwrap().note.as_deref(), Some(format!("Could not start: {root}/api is not there").as_str()));
        assert_eq!(hosting.store.terminals().len(), 2);
        hosting.store.close_all();
    }
}

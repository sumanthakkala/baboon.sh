//! One live thing in a worktree, as the sidebar and the Overview list it: a terminal the app
//! hosts (with the agent running inside it, if one is), an agent running in some other window,
//! a shell someone opened elsewhere, a server. Every item is one row, and a row with more than
//! one face (the agent's conversation, its terminal, its process) carries a tab for each.
//!
//! Built from the same scans everywhere (`items`), so the sidebar, the cards, the tiles and the
//! header agree on what is running.

use crate::panes::Page;
use crate::pods_page::LiveSummary;
use crate::process::{WorktreeActivity, WorktreeProcess, WorktreeServer};
use crate::sessions::{Host, Session, State};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// Where the thing runs: in a terminal the app hosts, or elsewhere on this Mac.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Origin {
    Baboon,
    Elsewhere,
}

/// The faces of an item, as the row's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Face {
    Agent,
    Terminal,
    Process,
}

impl Face {
    pub const ALL: [Face; 3] = [Face::Agent, Face::Terminal, Face::Process];

    pub fn title(self) -> &'static str {
        match self {
            Face::Agent => "Conversation",
            Face::Terminal => "Terminal",
            Face::Process => "Process",
        }
    }
}

/// What the window needs to know of a hosted terminal, taken off the terminal itself.
#[derive(Debug, Clone, PartialEq)]
pub struct HostedTerminal {
    pub id: String,
    pub cwd: String,
    pub canonical_cwd: String,
    pub command: Option<String>,
    pub session_id: Option<String>,
    pub shell_pid: i32,
    pub running: bool,
    pub exit_code: Option<i32>,
    pub title: String,
}

impl HostedTerminal {
    pub fn of(terminal: &crate::hosted::Terminal) -> HostedTerminal {
        HostedTerminal {
            id: terminal.id.clone(),
            cwd: terminal.cwd.clone(),
            canonical_cwd: terminal.canonical_cwd.clone(),
            command: terminal.command.clone(),
            session_id: terminal.session_id.clone(),
            shell_pid: terminal.shell_pid(),
            running: terminal.is_running(),
            exit_code: terminal.exit_code(),
            title: terminal.title(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveItem {
    pub id: String,
    pub origin: Origin,
    pub terminal: Option<HostedTerminal>,
    pub session: Option<Session>,
    /// The item's own process: the hosted shell, the agent, the shell someone opened, the server.
    pub process: Option<WorktreeProcess>,
    /// Ports anything under this item listens on.
    pub servers: Vec<WorktreeServer>,
    /// What the process has started, for the second line.
    pub children: Vec<WorktreeProcess>,
}

/// Commands that come and go in a moment and are nobody's "session": never a row.
pub const TRANSIENT_TOOLS: [&str; 20] = [
    "git",
    "git-remote-https",
    "git-remote-http",
    "git-remote-ssh",
    "ssh",
    "gh",
    "ps",
    "lsof",
    "sleep",
    "cat",
    "ls",
    "grep",
    "rg",
    "find",
    "sed",
    "awk",
    "xcodebuild",
    "swift-frontend",
    "swift-build",
    "swift-build-tool",
];

impl LiveItem {
    pub fn faces(&self) -> Vec<Face> {
        let mut out = Vec::new();
        if self.session.is_some() {
            out.push(Face::Agent);
        }
        // Something started elsewhere has no terminal here, but what it prints may be in a
        // file: its Terminal face streams that, or says where it goes.
        if self.terminal.is_some() || (self.origin == Origin::Elsewhere && self.process.is_some()) {
            out.push(Face::Terminal);
        }
        if self.process.is_some() {
            out.push(Face::Process);
        }
        out
    }

    /// The page a face opens.
    pub fn page(&self, face: Face) -> Option<Page> {
        match face {
            Face::Agent => self.session.as_ref().map(|session| Page::agent(&session.id())),
            Face::Terminal => match &self.terminal {
                Some(terminal) => Uuid::parse_str(&terminal.id).ok().map(|id| Page::Terminal { id }),
                None if self.origin == Origin::Elsewhere => self.process.as_ref().map(|process| Page::Output { pid: process.pid }),
                None => None,
            },
            Face::Process => self.process.as_ref().map(|process| Page::Process { pid: process.pid }),
        }
    }

    /// Where a click on the row itself goes: the conversation, else the terminal, else the
    /// process. The stream of something started elsewhere is one tab away, not the first page.
    pub fn primary_page(&self) -> Option<Page> {
        self.faces().into_iter().filter(|face| !(*face == Face::Terminal && self.terminal.is_none())).find_map(|face| self.page(face))
    }

    /// The same, opening the face asked for first when the item has it.
    pub fn primary_page_preferring(&self, terminal_first: bool) -> Option<Page> {
        self.page(if terminal_first { Face::Terminal } else { Face::Agent }).or_else(|| self.primary_page())
    }

    /// The face a page belongs to, when the page is one of this item's.
    pub fn face_for(&self, page: &Page) -> Option<Face> {
        self.faces().into_iter().find(|face| self.page(*face).as_ref() == Some(page))
    }

    pub fn is_agent(&self) -> bool {
        self.session.is_some()
    }

    pub fn is_working(&self) -> bool {
        self.session.as_ref().is_some_and(|session| session.state == State::Working)
    }

    pub fn is_server(&self) -> bool {
        !self.servers.is_empty() && self.session.is_none() && self.terminal.is_none()
    }

    /// The folder the thing is in: where the hosted terminal was opened, else where the
    /// process is running, else where the session ran.
    pub fn folder(&self) -> Option<&str> {
        self.terminal
            .as_ref()
            .map(|terminal| terminal.cwd.as_str())
            .or(self.process.as_ref().map(|process| process.cwd.as_str()))
            .or(self.session.as_ref().map(|session| session.cwd.as_str()))
    }

    /// The row's title: the agent's session, else the process's command, else "Terminal".
    /// What the row says under the pointer: who runs and in what state, what was last asked
    /// (or the command), where it runs, and why the row is marked when it is.
    pub fn help(&self, attention: Option<crate::attention::Kind>) -> String {
        let mut lines: Vec<String> = Vec::new();
        if let Some(session) = &self.session {
            lines.push(format!("{} · {}", session.provider.title(), session.state.title()));
            lines.extend(session.last_prompt.clone().filter(|prompt| !prompt.is_empty()));
        } else if let Some(process) = &self.process {
            lines.push(process.command_line());
        }
        lines.push(
            if self.origin == Origin::Baboon { "Runs in a terminal inside Baboon.sh" } else { "Runs in another window on this Mac" }
                .to_string(),
        );
        if let Some(kind) = attention {
            let who = self.session.as_ref().map(|session| session.provider.title()).unwrap_or("The agent");
            lines.push(format!("{who} {}. Opening this clears the mark.", kind.sentence()));
        }
        lines.join("\n")
    }

    pub fn title(&self) -> String {
        if let Some(session) = &self.session {
            return session.title.clone();
        }
        match &self.process {
            Some(process) if process.is_shell() => format!("{} shell", process.name),
            Some(process) => process.short_command(),
            None => "Terminal".to_string(),
        }
    }

    /// The row's second line: the agent's state or last prompt, the shell's command, ports.
    pub fn subtitle(&self, now: f64) -> String {
        let mut parts = Vec::new();
        if let Some(session) = &self.session {
            parts.push(match session.state {
                State::Working => format!(
                    "Working{}",
                    session.last_prompt.as_deref().map(|prompt| format!(" · {}", one_line(prompt))).unwrap_or_default()
                ),
                State::Waiting => format!("Waiting for you · {}", relative(session.last_activity, now)),
                State::Ended => format!("Ended · {}", relative(session.last_activity, now)),
            });
        } else if let Some(terminal) = &self.terminal {
            parts.push(if !terminal.running {
                format!("Exited{}", terminal.exit_code.map(|code| format!(" ({code})")).unwrap_or_default())
            } else {
                terminal.command.clone().unwrap_or_else(|| "Shell".to_string())
            });
        } else if let Some(process) = &self.process {
            parts.push(format!("since {}", relative(process.started_at, now).replace(" ago", "")));
        }
        if !self.children.is_empty() && self.session.is_none() {
            parts.push(self.children.iter().take(3).map(WorktreeProcess::short_command).collect::<Vec<_>>().join(", "));
        }
        parts.join(" · ")
    }

    fn rank(&self) -> usize {
        if self.is_agent() {
            0
        } else if !self.servers.is_empty() {
            1
        } else if self.process.as_ref().is_some_and(WorktreeProcess::is_shell) {
            2
        } else {
            3
        }
    }
}

pub fn one_line(text: &str) -> &str {
    text.lines().next().unwrap_or(text)
}

/// "now", "5m ago", "3h ago", "2d ago": how long since, in one short word.
pub fn relative(then: f64, now: f64) -> String {
    let seconds = (now - then).max(0.0);
    if seconds < 60.0 {
        "now".to_string()
    } else if seconds < 3600.0 {
        format!("{}m ago", (seconds / 60.0) as i64)
    } else if seconds < 86_400.0 {
        format!("{}h ago", (seconds / 3600.0) as i64)
    } else {
        format!("{}d ago", (seconds / 86_400.0) as i64)
    }
}

/// Every live item in a worktree: hosted terminals first (each with its agent), then what runs
/// elsewhere (agents, servers, shells, other commands), each once.
///
/// A row must stand still to be clicked: the app's own `git status` runs in every worktree
/// every few seconds, and tools like it live for a fraction of a second. A process gets a row
/// of its own only once it has been alive a few seconds, and never when this app started it.
pub fn items(sessions: &[Session], hosted: &[HostedTerminal], activity: &WorktreeActivity, own_pid: i32, now: f64) -> Vec<LiveItem> {
    let by_pid: HashMap<i32, &WorktreeProcess> = activity.processes.iter().rev().map(|process| (process.pid, process)).collect();
    let mut children_of: HashMap<i32, Vec<&WorktreeProcess>> = HashMap::new();
    for process in &activity.processes {
        children_of.entry(process.parent_pid).or_default().push(process);
    }
    let is_agent = |process: &WorktreeProcess| process.agent_provider().is_some();
    let descendants = |pid: i32| -> Vec<&WorktreeProcess> {
        let mut out = Vec::new();
        let mut queue: std::collections::VecDeque<&WorktreeProcess> = children_of.get(&pid).cloned().unwrap_or_default().into();
        let mut seen = HashSet::new();
        while let Some(next) = queue.pop_front() {
            if !seen.insert(next.pid) {
                continue;
            }
            out.push(next);
            queue.extend(children_of.get(&next.pid).cloned().unwrap_or_default());
        }
        out
    };
    let mut claimed: HashSet<i32> = HashSet::new();
    let claim = |root: i32, claimed: &mut HashSet<i32>| -> (Vec<WorktreeProcess>, Vec<WorktreeServer>) {
        let kids = descendants(root);
        let mut pids: HashSet<i32> = kids.iter().map(|kid| kid.pid).collect();
        pids.insert(root);
        claimed.extend(pids.iter().copied());
        // The direct, telling children: not the shells an agent runs commands through.
        let direct = kids
            .iter()
            .filter(|kid| {
                !kid.is_shell()
                    && !is_agent(kid)
                    && (kid.parent_pid == root || by_pid.get(&kid.parent_pid).is_some_and(|parent| parent.is_shell()))
            })
            .map(|kid| (*kid).clone())
            .collect();
        let mut servers: Vec<WorktreeServer> = activity.servers.iter().filter(|server| pids.contains(&server.owner)).cloned().collect();
        servers.sort_by_key(WorktreeServer::order);
        (direct, servers)
    };
    let settled = |process: &WorktreeProcess| {
        process.parent_pid != own_pid
            && !TRANSIENT_TOOLS.contains(&process.name.as_str())
            && (process.is_shell() || is_agent(process) || !process.listening_ports.is_empty() || now - process.started_at >= 5.0)
    };
    let live: Vec<&Session> = sessions.iter().filter(|session| session.state.is_live()).collect();
    let mut out: Vec<LiveItem> = Vec::new();

    // 1. Terminals the app hosts, with the agent inside each when there is one.
    for terminal in hosted {
        let session = live
            .iter()
            .copied()
            .find(|session| hosted_in(session) == Some(terminal.id.as_str()))
            .or_else(|| terminal.session_id.as_ref().and_then(|id| sessions.iter().find(|session| &session.session_id == id)));
        let (children, servers) = if terminal.shell_pid > 0 { claim(terminal.shell_pid, &mut claimed) } else { (Vec::new(), Vec::new()) };
        let session_pid = session.and_then(Session::pid);
        if let Some(pid) = session_pid {
            claimed.insert(pid);
        }
        out.push(LiveItem {
            id: format!("t:{}", terminal.id),
            origin: Origin::Baboon,
            terminal: Some(terminal.clone()),
            session: session.cloned(),
            process: by_pid.get(&terminal.shell_pid).map(|process| (*process).clone()),
            servers,
            children: children.into_iter().filter(|child| Some(child.pid) != session_pid).collect(),
        });
    }

    // 2. Agents running in some other window.
    for session in &live {
        if hosted_in(session).is_some_and(|id| hosted.iter().any(|terminal| terminal.id == id)) {
            continue;
        }
        let Some(pid) = session.pid().filter(|pid| !claimed.contains(pid)) else { continue };
        let (children, servers) = claim(pid, &mut claimed);
        out.push(LiveItem {
            id: format!("a:{}", session.id()),
            origin: Origin::Elsewhere,
            terminal: None,
            session: Some((*session).clone()),
            process: by_pid.get(&pid).map(|process| (*process).clone()),
            servers,
            children,
        });
    }

    // 3. Shells opened by hand elsewhere (a terminal app, an editor): their parent is outside
    //    the worktree. What they started rides along.
    let mut shells: Vec<&WorktreeProcess> = activity
        .processes
        .iter()
        .filter(|process| {
            process.is_shell() && !claimed.contains(&process.pid) && !by_pid.contains_key(&process.parent_pid) && settled(process)
        })
        .collect();
    shells.sort_by(|a, b| a.started_at.total_cmp(&b.started_at));
    for shell in shells {
        let (children, servers) = claim(shell.pid, &mut claimed);
        out.push(LiveItem {
            id: format!("p:{}", shell.pid),
            origin: Origin::Elsewhere,
            terminal: None,
            session: None,
            process: Some(shell.clone()),
            servers,
            children,
        });
    }

    // 4. Anything else at the top of its own tree: a server or a build started straight from
    //    an editor or a task runner, without a shell of its own in the worktree.
    let mut roots: Vec<&WorktreeProcess> = activity
        .processes
        .iter()
        .filter(|process| {
            !claimed.contains(&process.pid)
                && !is_agent(process)
                && settled(process)
                && by_pid.get(&process.parent_pid).is_none_or(|parent| claimed.contains(&parent.pid))
        })
        .collect();
    roots.sort_by(|a, b| a.started_at.total_cmp(&b.started_at));
    for process in roots {
        if claimed.contains(&process.pid) {
            continue;
        }
        let (children, servers) = claim(process.pid, &mut claimed);
        out.push(LiveItem {
            id: format!("p:{}", process.pid),
            origin: Origin::Elsewhere,
            terminal: None,
            session: None,
            process: Some(process.clone()),
            servers,
            children,
        });
    }

    // 5. Ports on processes that slipped through (an agent process the scan lists without a
    //    session, a process whose parent chain left the worktree): one item per process.
    let mut strays: std::collections::BTreeMap<i32, Vec<WorktreeServer>> = std::collections::BTreeMap::new();
    for server in activity.servers.iter().filter(|server| !claimed.contains(&server.owner)) {
        strays.entry(server.owner).or_default().push(server.clone());
    }
    for (pid, mut ports) in strays {
        claimed.insert(pid);
        ports.sort_by_key(WorktreeServer::order);
        out.push(LiveItem {
            id: format!("s:{pid}"),
            origin: Origin::Elsewhere,
            terminal: None,
            session: None,
            process: by_pid.get(&pid).map(|process| (*process).clone()),
            servers: ports,
            children: Vec::new(),
        });
    }

    // Hosted first in the order opened; elsewhere: agents, then servers, then shells, then the rest.
    let (hosted_items, mut elsewhere): (Vec<LiveItem>, Vec<LiveItem>) = out.into_iter().partition(|item| item.origin == Origin::Baboon);
    let started = |item: &LiveItem| item.process.as_ref().map_or(f64::MIN, |process| process.started_at);
    elsewhere.sort_by(|a, b| a.rank().cmp(&b.rank()).then(started(a).total_cmp(&started(b))));
    hosted_items.into_iter().chain(elsewhere).collect()
}

fn hosted_in(session: &Session) -> Option<&str> {
    match &session.host {
        Some(Host::Baboon { terminal_id, .. }) => Some(terminal_id.as_str()),
        _ => None,
    }
}

/// The ended sessions of a worktree: the history the Past Sessions list shows.
pub fn past_sessions(sessions: &[Session]) -> Vec<&Session> {
    sessions.iter().filter(|session| !session.state.is_live()).collect()
}

/// The rows counted, never the raw process table, which holds the shell an agent runs in as
/// well as the agent and the shells its commands run through: a lone agent would read as
/// "1 waiting · 1 shell" while the repository's section listed one row.
pub fn summary(items: &[LiveItem]) -> LiveSummary {
    let mut summary = LiveSummary::default();
    for item in items {
        match &item.session {
            Some(session) => match session.state {
                State::Working => summary.working_agents += 1,
                State::Waiting => summary.waiting_agents += 1,
                State::Ended => {}
            },
            None if item.terminal.is_some() || item.process.as_ref().is_some_and(WorktreeProcess::is_shell) => summary.shells += 1,
            None => {}
        }
        summary.servers += item.servers.len();
    }
    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::Provider;

    const NOW: f64 = 1_800_000_100.0;

    fn process(pid: i32, parent: i32, name: &str, ports: &[u16]) -> WorktreeProcess {
        WorktreeProcess {
            pid,
            parent_pid: parent,
            name: name.into(),
            executable: format!("/bin/{name}"),
            arguments: vec![name.into()],
            cwd: "/w".into(),
            started_at: 1_800_000_000.0 + pid as f64 / 1000.0,
            listening_ports: ports.to_vec(),
        }
    }

    fn server(port: u16, pid: i32) -> WorktreeServer {
        WorktreeServer {
            port,
            pid,
            owner: pid,
            process_name: "node".into(),
            command: "next dev".into(),
            cwd: "/w".into(),
            started_at: 1_800_000_000.0,
        }
    }

    fn session(id: &str, state: State, host: Option<Host>) -> Session {
        let mut session = Session::bare(Provider::ClaudeCode, id, "/w");
        session.title = format!("Session {id}");
        session.state = state;
        session.host = host;
        session.last_activity = NOW - 600.0;
        session
    }

    fn terminal(id: &str, shell_pid: i32) -> HostedTerminal {
        HostedTerminal {
            id: id.into(),
            cwd: "/w".into(),
            canonical_cwd: "/w".into(),
            command: None,
            session_id: None,
            shell_pid,
            running: true,
            exit_code: None,
            title: "zsh".into(),
        }
    }

    #[test]
    fn a_row_says_who_runs_where_and_why_it_is_marked() {
        let mut asked = session("s1", State::Waiting, None);
        asked.last_prompt = Some("Fix the login loop".into());
        let agent = LiveItem {
            id: "e:s1".into(),
            origin: Origin::Elsewhere,
            terminal: None,
            session: Some(asked),
            process: None,
            servers: Vec::new(),
            children: Vec::new(),
        };
        assert_eq!(agent.help(None), "Claude Code · Waiting\nFix the login loop\nRuns in another window on this Mac");
        assert!(agent
            .help(Some(crate::attention::Kind::Finished))
            .ends_with("\nClaude Code finished and is waiting for you. Opening this clears the mark."));
        let shell = LiveItem { id: "p:9".into(), origin: Origin::Baboon, session: None, process: Some(process(9, 1, "zsh", &[])), ..agent };
        assert_eq!(shell.help(None), "zsh\nRuns in a terminal inside Baboon.sh");
    }

    #[test]
    fn a_hosted_terminal_claims_its_agent_and_what_the_agent_runs() {
        let id = "0a0b0c0d-0000-4000-8000-000000000001";
        let activity = WorktreeActivity {
            processes: vec![
                process(10, 1, "zsh", &[]),
                process(11, 10, "claude", &[]),
                process(12, 11, "zsh", &[]),
                process(13, 12, "node", &[3000]),
            ],
            servers: vec![server(3000, 13)],
        };
        let sessions = [session("s1", State::Working, Some(Host::Baboon { terminal_id: id.into(), pid: 11 }))];
        let found = items(&sessions, &[terminal(id, 10)], &activity, 999, NOW);
        assert_eq!(found.len(), 1, "one row: the terminal, with the agent in it and the server under it");
        let item = &found[0];
        assert_eq!((item.origin, item.servers.len(), item.is_working()), (Origin::Baboon, 1, true));
        assert_eq!(item.faces(), [Face::Agent, Face::Terminal, Face::Process]);
        assert_eq!(item.primary_page(), Some(Page::agent(&sessions[0].id())));
        assert_eq!(item.primary_page_preferring(true), Some(Page::Terminal { id: Uuid::parse_str(id).unwrap() }));
        assert_eq!(item.children.iter().map(|child| child.pid).collect::<Vec<_>>(), [13], "the server, not the agent or its shell");
        assert_eq!(summary(&found), LiveSummary { working_agents: 1, waiting_agents: 0, servers: 1, shells: 0 });
        assert!(item.subtitle(NOW).starts_with("Working"));
    }

    #[test]
    fn elsewhere_lists_agents_then_servers_then_shells_and_never_a_passing_tool() {
        let activity = WorktreeActivity {
            processes: vec![
                process(20, 1, "zsh", &[]),
                process(21, 20, "vim", &[]),
                process(30, 1, "node", &[4000]),
                process(40, 1, "claude", &[]),
                process(50, 1, "git", &[]),
                // Started a moment ago with no port: not yet a row.
                WorktreeProcess { started_at: NOW - 1.0, ..process(60, 1, "make", &[]) },
                // This app's own child: never a row.
                process(70, 999, "node", &[]),
            ],
            servers: vec![server(4000, 30)],
        };
        let sessions = [session("s2", State::Waiting, Some(Host::External { pid: 40 })), session("old", State::Ended, None)];
        let found = items(&sessions, &[], &activity, 999, NOW);
        assert_eq!(
            found.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(),
            [format!("a:{}", sessions[0].id()).as_str(), "p:30", "p:20"]
        );
        assert!(found.iter().all(|item| item.origin == Origin::Elsewhere));
        assert_eq!(found[2].title(), "zsh shell");
        assert_eq!(found[2].subtitle(NOW), "since 1m · vim");
        assert_eq!(found[1].page(Face::Terminal), Some(Page::Output { pid: 30 }), "what it prints, if it can be found");
        assert_eq!(found[1].primary_page(), Some(Page::Process { pid: 30 }), "but the row itself opens the process");
        assert!(found[1].is_server());
        assert_eq!(found[0].subtitle(NOW), "Waiting for you · 10m ago");
        assert_eq!(summary(&found), LiveSummary { working_agents: 0, waiting_agents: 1, servers: 1, shells: 1 });
        assert_eq!(past_sessions(&sessions).len(), 1);
    }

    #[test]
    fn a_server_running_in_another_folder_is_on_the_row_that_started_it() {
        let activity = WorktreeActivity {
            processes: vec![process(20, 1, "zsh", &[]), process(21, 20, "node", &[8700])],
            // The scan names it by the process of the worktree it runs under.
            servers: vec![server(8700, 21), WorktreeServer { owner: 21, cwd: "/elsewhere".into(), ..server(8643, 90) }],
        };
        let found = items(&[], &[], &activity, 999, NOW);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].servers.iter().map(|server| server.port).collect::<Vec<_>>(), [8643, 8700]);
    }

    #[test]
    fn a_port_on_a_process_nothing_claimed_is_still_listed_and_an_exited_terminal_says_so() {
        let activity = WorktreeActivity { processes: vec![], servers: vec![server(5000, 80), server(5001, 80)] };
        let mut exited = terminal("0a0b0c0d-0000-4000-8000-000000000002", 0);
        exited.running = false;
        exited.exit_code = Some(2);
        let found = items(&[], &[exited], &activity, 999, NOW);
        assert_eq!(found.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(), ["t:0a0b0c0d-0000-4000-8000-000000000002", "s:80"]);
        assert_eq!(found[0].subtitle(NOW), "Exited (2)");
        assert_eq!(found[1].servers.len(), 2);
        assert_eq!(found[1].faces(), Vec::<Face>::new(), "no process read, so nothing to open");
        assert_eq!(summary(&found), LiveSummary { working_agents: 0, waiting_agents: 0, servers: 2, shells: 1 });
        assert_eq!(
            (relative(NOW - 5.0, NOW), relative(NOW - 7200.0, NOW), relative(NOW - 200_000.0, NOW)),
            ("now".into(), "2h ago".into(), "2d ago".into())
        );
    }
}

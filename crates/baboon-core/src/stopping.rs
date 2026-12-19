//! Stopping what runs in a pod's folders before they go. Deleting a pod is meant to be the end
//! of it: not only its folders, but everything still running in them — an agent, a dev server,
//! a shell left open. Left alone they would keep running in a folder that no longer exists, out
//! of sight. So they are listed from a fresh read of the process table, asked to stop, given
//! four seconds, and killed if still there.
//!
//! Terminals the app hosts are closed through their store (the whole group is hung up, then
//! terminated, then killed); the rest are signalled here.

use crate::process::{self, WorktreeActivity, WorktreeProcess};
use crate::sessions::{Host, Session};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Terminal,
    Agent,
    Server,
    Shell,
    Process,
}

/// One thing running in a pod's folders, as a delete lists it and stops it: a server with its
/// ports, a shell, or any other command — each with the processes under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningThing {
    pub id: String,
    pub kind: Kind,
    pub title: String,
    pub detail: String,
    /// The process and everything it started, all of which stop with it.
    pub pids: Vec<i32>,
    /// The hosted terminal this is, which its store closes.
    pub terminal: Option<String>,
}

/// "2 servers and 1 shell", for a sentence about what would stop.
pub fn summary(things: &[RunningThing]) -> String {
    let count = |kind: Kind, one: &str, many: &str| {
        let n = things.iter().filter(|t| t.kind == kind).count();
        (n > 0).then(|| format!("{n} {}", if n == 1 { one } else { many }))
    };
    let parts: Vec<String> = [
        count(Kind::Terminal, "terminal", "terminals"),
        count(Kind::Agent, "agent", "agents"),
        count(Kind::Server, "server", "servers"),
        count(Kind::Shell, "shell", "shells"),
        count(Kind::Process, "process", "processes"),
    ]
    .into_iter()
    .flatten()
    .collect();
    match parts.split_last() {
        None => "nothing".into(),
        Some((only, [])) => only.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// A terminal the app hosts, as a delete needs to know it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedShell {
    pub id: String,
    pub cwd: String,
    pub canonical_cwd: String,
    pub title: String,
    pub shell_pid: i32,
}

impl HostedShell {
    pub fn of(terminal: &crate::hosted::Terminal) -> HostedShell {
        HostedShell {
            id: terminal.id.clone(),
            cwd: terminal.cwd.clone(),
            canonical_cwd: terminal.canonical_cwd.clone(),
            title: terminal.title(),
            shell_pid: terminal.shell_pid(),
        }
    }
}

/// Everything running in `paths`, from a scan of them: each process at the top of its own tree
/// (its parent is not in the folder), with what it started.
pub fn running_things(paths: &[String], activity: &HashMap<String, WorktreeActivity>) -> Vec<RunningThing> {
    running_things_with(paths, activity, &[], &HashMap::new())
}

/// The same with what the app knows beyond the process table: the terminals it hosts, each
/// with the agent inside it when there is one, then agents in other windows, then everything
/// else at the top of its own tree (servers, shells, builds) with what each started.
pub fn running_things_with(
    paths: &[String],
    activity: &HashMap<String, WorktreeActivity>,
    hosted: &[HostedShell],
    sessions: &HashMap<String, Vec<Session>>,
) -> Vec<RunningThing> {
    let mut out = Vec::new();
    let none = Vec::new();
    for path in paths {
        let processes = activity.get(path).map(|a| &a.processes).unwrap_or(&none);
        let by_pid: HashMap<i32, &WorktreeProcess> = processes.iter().map(|p| (p.pid, p)).collect();
        let mut claimed: HashSet<i32> = HashSet::new();
        let tree = |root: i32, claimed: &mut HashSet<i32>| {
            let mut pids = vec![root];
            let mut next = 0;
            while next < pids.len() {
                let parent = pids[next];
                pids.extend(
                    processes.iter().filter(|p| p.parent_pid == parent && !pids.contains(&p.pid)).map(|p| p.pid).collect::<Vec<_>>(),
                );
                next += 1;
            }
            claimed.extend(&pids);
            pids
        };
        let ports = |pids: &[i32]| {
            let mut ports: Vec<u16> = pids.iter().filter_map(|pid| by_pid.get(pid)).flat_map(|p| p.listening_ports.clone()).collect();
            ports.sort_unstable();
            ports
        };
        let port_list = |ports: &[u16]| ports.iter().map(|p| format!(":{p}")).collect::<Vec<_>>().join(" ");
        let canonical = crate::canonical_path(path);
        let live: Vec<&Session> = sessions
            .get(path)
            .or_else(|| sessions.get(&crate::sessions::canonical(path)))
            .map(|list| list.iter().filter(|session| session.state.is_live()).collect())
            .unwrap_or_default();
        let hosted_in = |session: &Session| match &session.host {
            Some(Host::Baboon { terminal_id, .. }) => Some(terminal_id.clone()),
            _ => None,
        };

        // 1. Terminals the app hosts, each with the agent inside it when there is one.
        for terminal in hosted.iter().filter(|terminal| &terminal.cwd == path || terminal.canonical_cwd == canonical) {
            let session = live.iter().find(|session| hosted_in(session).as_deref() == Some(terminal.id.as_str()));
            let pids = if terminal.shell_pid > 0 { tree(terminal.shell_pid, &mut claimed) } else { Vec::new() };
            if let Some(pid) = session.and_then(|session| session.pid()) {
                claimed.insert(pid);
            }
            let open = ports(&pids);
            let mut detail = vec![match session {
                Some(session) => format!("{} in a terminal inside Baboon.sh", session.provider.title()),
                None => "terminal inside Baboon.sh".to_string(),
            }];
            if !open.is_empty() {
                detail.push(port_list(&open));
            }
            out.push(RunningThing {
                id: format!("t:{}", terminal.id),
                kind: Kind::Terminal,
                title: session.map(|session| session.title.clone()).unwrap_or_else(|| terminal.title.clone()),
                detail: detail.join(" · "),
                pids,
                terminal: Some(terminal.id.clone()),
            });
        }
        // 2. Agents in other windows.
        for session in &live {
            if hosted_in(session).is_some_and(|id| hosted.iter().any(|terminal| terminal.id == id)) {
                continue;
            }
            let Some(pid) = session.pid().filter(|pid| !claimed.contains(pid)) else { continue };
            let pids = tree(pid, &mut claimed);
            let open = ports(&pids);
            let mut detail = vec![format!("{} in another window · pid {pid}", session.provider.title())];
            if !open.is_empty() {
                detail.push(port_list(&open));
            }
            out.push(RunningThing {
                id: format!("a:{}", session.id()),
                kind: Kind::Agent,
                title: session.title.clone(),
                detail: detail.join(" · "),
                pids,
                terminal: None,
            });
        }
        // 3. Everything else at the top of its own tree, oldest first as the scan lists them.
        let roots: Vec<&WorktreeProcess> = processes
            .iter()
            .filter(|p| !claimed.contains(&p.pid) && (!by_pid.contains_key(&p.parent_pid) || claimed.contains(&p.parent_pid)))
            .collect();
        for root in roots {
            if claimed.contains(&root.pid) {
                continue;
            }
            let pids = tree(root.pid, &mut claimed);
            let open = ports(&pids);
            let kind = if !open.is_empty() {
                Kind::Server
            } else if root.is_shell() {
                Kind::Shell
            } else {
                Kind::Process
            };
            let mut detail = vec![format!("pid {}", root.pid)];
            if !open.is_empty() {
                detail.push(port_list(&open));
            }
            if pids.len() > 1 {
                detail.push(format!("{} more under it", pids.len() - 1));
            }
            out.push(RunningThing {
                id: format!("p:{}", root.pid),
                kind,
                title: if root.is_shell() { format!("{} shell", root.name) } else { root.short_command() },
                detail: detail.join(" · "),
                pids,
                terminal: None,
            });
        }
    }
    out.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.title.cmp(&b.title)));
    out
}

#[derive(Debug, Clone, Default)]
pub struct StopOutcome {
    pub log: Vec<String>,
    pub stopped: usize,
    pub failures: Vec<String>,
}

/// Stops everything running in `paths`, naming each in the log: all are terminated, given four
/// seconds, and killed if still there.
pub fn stop_running(paths: &[String]) -> StopOutcome {
    stop_running_with(paths, &[], &HashMap::new(), &mut |_| {})
}

/// The same with the app's terminals and sessions known: `close` closes a hosted terminal.
pub fn stop_running_with(
    paths: &[String],
    hosted: &[HostedShell],
    sessions: &HashMap<String, Vec<Session>>,
    close: &mut dyn FnMut(&str),
) -> StopOutcome {
    let mut outcome = StopOutcome::default();
    let things = running_things_with(paths, &process::scan(paths), hosted, sessions);
    if things.is_empty() {
        outcome.log.push("Nothing is running in these folders".into());
        return outcome;
    }
    let mut pids: Vec<i32> = Vec::new();
    for thing in &things {
        outcome.log.push(format!("Stopping {} — {}", thing.title, thing.detail));
        if let Some(terminal) = &thing.terminal {
            close(terminal);
        }
        for pid in &thing.pids {
            if *pid > 1 && !pids.contains(pid) {
                pids.push(*pid);
            }
        }
    }
    // The hosted shells have been hung up by their store; a TERM asks the rest to leave as well.
    let hung_up: HashSet<i32> = things.iter().filter(|thing| thing.terminal.is_some()).flat_map(|thing| thing.pids.clone()).collect();
    for pid in pids.iter().filter(|pid| !hung_up.contains(pid)) {
        unsafe { libc::kill(*pid, libc::SIGTERM) };
    }
    let mut alive: Vec<i32> = pids.iter().copied().filter(|pid| process::is_alive(*pid)).collect();
    let deadline = Instant::now() + Duration::from_secs(4);
    while !alive.is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
        alive.retain(|pid| process::is_alive(*pid));
    }
    if !alive.is_empty() {
        let list: Vec<String> = alive.iter().map(i32::to_string).collect();
        outcome.log.push(format!("Killing {} that did not stop: {}", alive.len(), list.join(", ")));
        for pid in &alive {
            unsafe { libc::kill(*pid, libc::SIGKILL) };
        }
        std::thread::sleep(Duration::from_millis(500));
        alive.retain(|pid| process::is_alive(*pid));
    }
    // Something still running may have started more while it was being stopped (a loop that
    // ignores the request starts its next command). Those were never asked, and their parent is
    // gone: one more look, and whatever is there now is ended outright.
    let late: Vec<i32> = running_things(paths, &process::scan(paths))
        .iter()
        .flat_map(|t| t.pids.clone())
        .filter(|pid| *pid > 1 && !pids.contains(pid))
        .collect();
    if !late.is_empty() {
        let list: Vec<String> = late.iter().map(i32::to_string).collect();
        outcome.log.push(format!("Killing {} started while stopping: {}", late.len(), list.join(", ")));
        for pid in &late {
            unsafe { libc::kill(*pid, libc::SIGKILL) };
        }
        std::thread::sleep(Duration::from_millis(300));
        alive.extend(late.iter().copied().filter(|pid| process::is_alive(*pid)));
    }
    outcome.stopped = pids.len() + late.len() - alive.len();
    outcome.log.push(format!("Stopped {} ({} process{})", summary(&things), outcome.stopped, if outcome.stopped == 1 { "" } else { "es" }));
    outcome.failures = alive.iter().map(|pid| format!("Process {pid} is still running")).collect();
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn process(pid: i32, parent: i32, name: &str, arguments: &[&str], ports: &[u16], started: f64) -> WorktreeProcess {
        WorktreeProcess {
            pid,
            parent_pid: parent,
            name: name.into(),
            executable: String::new(),
            arguments: arguments.iter().map(|a| a.to_string()).collect(),
            cwd: "/p/web.x".into(),
            started_at: started,
            listening_ports: ports.to_vec(),
        }
    }

    #[test]
    fn a_tree_is_one_thing_named_for_its_root_and_a_port_makes_it_a_server() {
        let path = "/p/web.x".to_string();
        let activity = HashMap::from([(
            path.clone(),
            WorktreeActivity {
                processes: vec![
                    process(10, 1, "zsh", &["-zsh"], &[], 1.0),
                    process(11, 10, "node", &["node", "/x/y/next", "dev"], &[], 2.0),
                    process(12, 11, "next-server", &[], &[3000], 3.0),
                    process(20, 1, "zsh", &[], &[], 4.0),
                    process(30, 999, "make", &["make", "watch"], &[], 5.0),
                ],
                servers: Vec::new(),
            },
        )]);
        let things = running_things(&[path], &activity);
        let seen: Vec<(Kind, &str, &str, &[i32])> =
            things.iter().map(|t| (t.kind, t.title.as_str(), t.detail.as_str(), t.pids.as_slice())).collect();
        assert_eq!(
            seen,
            [
                (Kind::Server, "zsh shell", "pid 10 · :3000 · 2 more under it", &[10, 11, 12][..]),
                (Kind::Shell, "zsh shell", "pid 20", &[20][..]),
                (Kind::Process, "make watch", "pid 30", &[30][..]),
            ]
        );
        assert_eq!(summary(&things), "1 server, 1 shell and 1 process");

        // With the app's terminals and sessions known: the hosted terminal with its agent comes
        // first, then an agent in another window, and neither is listed again as a process.
        let hosted =
            [HostedShell { id: "T1".into(), cwd: "/p/web.x".into(), canonical_cwd: "/p/web.x".into(), title: "zsh".into(), shell_pid: 10 }];
        let mut inside = Session::bare(crate::process::Provider::ClaudeCode, "s-1", "/p/web.x");
        inside.title = "Fix the build".into();
        inside.state = crate::sessions::State::Working;
        inside.host = Some(Host::Baboon { terminal_id: "T1".into(), pid: 11 });
        let mut elsewhere = Session::bare(crate::process::Provider::Codex, "s-2", "/p/web.x");
        elsewhere.title = "Review".into();
        elsewhere.state = crate::sessions::State::Waiting;
        elsewhere.host = Some(Host::External { pid: 30 });
        let mut past = Session::bare(crate::process::Provider::Codex, "s-3", "/p/web.x");
        past.title = "Long ago".into();
        let sessions = HashMap::from([("/p/web.x".to_string(), vec![inside, elsewhere, past])]);
        let known = running_things_with(&["/p/web.x".to_string()], &activity, &hosted, &sessions);
        type Seen<'a> = (Kind, &'a str, &'a str, &'a [i32], Option<&'a str>);
        let seen: Vec<Seen> =
            known.iter().map(|t| (t.kind, t.title.as_str(), t.detail.as_str(), t.pids.as_slice(), t.terminal.as_deref())).collect();
        assert_eq!(
            seen,
            [
                (Kind::Terminal, "Fix the build", "Claude Code in a terminal inside Baboon.sh · :3000", &[10, 11, 12][..], Some("T1")),
                (Kind::Agent, "Review", "Codex in another window · pid 30", &[30][..], None),
                (Kind::Shell, "zsh shell", "pid 20", &[20][..], None),
            ]
        );
        assert_eq!(summary(&known), "1 terminal, 1 agent and 1 shell");
        assert_eq!(summary(&things[..1]), "1 server");
        assert_eq!(summary(&[]), "nothing");
    }

    #[test]
    fn stops_what_runs_in_the_folder_with_what_it_started_and_nothing_else() {
        let base = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let dir = base.join(format!("baboon-stop-{}", std::process::id()));
        let other = base.join(format!("baboon-stop-{}-other", std::process::id()));
        for d in [&dir, &other] {
            let _ = std::fs::remove_dir_all(d);
            std::fs::create_dir_all(d).unwrap();
        }
        // A shell that started something, and something that ignores being asked.
        let mut tree = Command::new("/bin/sh").args(["-c", "/bin/sleep 61 & wait"]).current_dir(&dir).spawn().unwrap();
        let mut stubborn =
            Command::new("/bin/sh").args(["-c", "trap '' TERM; while :; do /bin/sleep 1; done"]).current_dir(&dir).spawn().unwrap();
        let mut outside = Command::new("/bin/sleep").arg("60").current_dir(&other).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(300));

        let outcome = stop_running(&[dir.to_string_lossy().into_owned()]);
        assert!(outcome.failures.is_empty(), "{outcome:?}");
        assert!(outcome.stopped >= 3, "{outcome:?}");
        assert!(outcome.log.iter().any(|l| l.contains(&format!("pid {}", tree.id())) && l.contains("more under it")), "{:?}", outcome.log);
        assert!(
            outcome.log.iter().any(|l| l.starts_with("Killing ") && l.contains("did not stop")),
            "the one that ignored the request is killed: {:?}",
            outcome.log
        );
        assert!(tree.wait().is_ok() && stubborn.wait().is_ok());
        assert!(outside.try_wait().unwrap().is_none(), "a process elsewhere is left running");
        assert_eq!(stop_running(&[dir.to_string_lossy().into_owned()]).log, ["Nothing is running in these folders"]);
        let _ = outside.kill();
        let _ = outside.wait();
        for d in [&dir, &other] {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

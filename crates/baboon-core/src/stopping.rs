//! Stopping what runs in a pod's folders before they go. Deleting a pod is meant to be the end
//! of it: not only its folders, but everything still running in them — an agent, a dev server,
//! a shell left open. Left alone they would keep running in a folder that no longer exists, out
//! of sight. So they are listed from a fresh read of the process table, asked to stop, given
//! four seconds, and killed if still there.
//!
//! Not here yet: terminals the app hosts and agent sessions as their own kinds (an agent is
//! listed as the command it is until sessions are read).

use crate::process::{self, WorktreeActivity, WorktreeProcess};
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

/// Everything running in `paths`, from a scan of them: each process at the top of its own tree
/// (its parent is not in the folder), with what it started.
pub fn running_things(paths: &[String], activity: &HashMap<String, WorktreeActivity>) -> Vec<RunningThing> {
    let mut out = Vec::new();
    for path in paths {
        let Some(processes) = activity.get(path).map(|a| &a.processes) else { continue };
        let by_pid: HashMap<i32, &WorktreeProcess> = processes.iter().map(|p| (p.pid, p)).collect();
        let mut claimed: HashSet<i32> = HashSet::new();
        // Oldest first, as the scan lists them.
        let roots: Vec<&WorktreeProcess> = processes.iter().filter(|p| !by_pid.contains_key(&p.parent_pid)).collect();
        for root in roots {
            if claimed.contains(&root.pid) {
                continue;
            }
            let mut pids = vec![root.pid];
            let mut next = 0;
            while next < pids.len() {
                let parent = pids[next];
                pids.extend(
                    processes.iter().filter(|p| p.parent_pid == parent && !pids.contains(&p.pid)).map(|p| p.pid).collect::<Vec<_>>(),
                );
                next += 1;
            }
            claimed.extend(&pids);
            let mut ports: Vec<u16> = pids.iter().flat_map(|pid| by_pid[pid].listening_ports.clone()).collect();
            ports.sort_unstable();
            let kind = if !ports.is_empty() {
                Kind::Server
            } else if root.is_shell() {
                Kind::Shell
            } else {
                Kind::Process
            };
            let mut detail = vec![format!("pid {}", root.pid)];
            if !ports.is_empty() {
                detail.push(ports.iter().map(|p| format!(":{p}")).collect::<Vec<_>>().join(" "));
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
    let mut outcome = StopOutcome::default();
    let things = running_things(paths, &process::scan(paths));
    if things.is_empty() {
        outcome.log.push("Nothing is running in these folders".into());
        return outcome;
    }
    let mut pids: Vec<i32> = Vec::new();
    for thing in &things {
        outcome.log.push(format!("Stopping {} — {}", thing.title, thing.detail));
        for pid in &thing.pids {
            if *pid > 1 && !pids.contains(pid) {
                pids.push(*pid);
            }
        }
    }
    for pid in &pids {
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

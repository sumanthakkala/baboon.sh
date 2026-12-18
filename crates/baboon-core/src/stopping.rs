//! Stopping what runs in a pod's folders before they go: a process keeps running in a deleted
//! folder, so everything whose working directory is inside one is asked to stop, given four
//! seconds, and then killed. The process table is read fresh each time.

use crate::canonical_path;
use crate::shell;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningProcess {
    pub pid: i32,
    pub command: String,
    pub cwd: String,
}

#[derive(Debug, Clone, Default)]
pub struct StopOutcome {
    pub log: Vec<String>,
    pub failures: Vec<String>,
}

/// `lsof -a -d cwd -F pcn`: one `p<pid>`, `c<command>`, then `n<cwd>` per process.
pub fn parse_lsof(text: &str) -> Vec<RunningProcess> {
    let mut out = Vec::new();
    let (mut pid, mut command) = (None, String::new());
    for line in text.lines() {
        match line.split_at(line.len().min(1)) {
            ("p", rest) => {
                pid = rest.parse().ok();
                command.clear();
            }
            ("c", rest) => command = rest.to_string(),
            ("n", rest) => {
                if let Some(pid) = pid {
                    out.push(RunningProcess { pid, command: command.clone(), cwd: rest.to_string() });
                }
            }
            _ => {}
        }
    }
    out
}

fn inside(path: &str, root: &str) -> bool {
    path == root || path.strip_prefix(root).is_some_and(|rest| rest.starts_with('/'))
}

/// The processes whose working directory is in one of `roots`, this process excluded.
pub fn running_in(roots: &[String]) -> Vec<RunningProcess> {
    let roots: Vec<String> = roots.iter().map(|r| canonical_path(r)).collect();
    let Ok(result) = shell::run("/usr/sbin/lsof", &["-a", "-d", "cwd", "-F", "pcn"], None, Duration::from_secs(20)) else {
        return Vec::new();
    };
    let own = std::process::id() as i32;
    parse_lsof(&result.stdout).into_iter().filter(|p| p.pid != own && roots.iter().any(|root| inside(&p.cwd, root))).collect()
}

fn alive(pid: i32) -> bool {
    // Signal 0 asks only whether the process is there (and ours to signal).
    unsafe { libc::kill(pid, 0) == 0 }
}

pub fn stop_running(roots: &[String]) -> StopOutcome {
    let mut outcome = StopOutcome::default();
    let found = running_in(roots);
    if found.is_empty() {
        outcome.log.push("Nothing is running in the pod's folders".into());
        return outcome;
    }
    for process in &found {
        outcome.log.push(format!("Stopping {} (pid {})", process.command, process.pid));
        unsafe { libc::kill(process.pid, libc::SIGTERM) };
    }
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline && found.iter().any(|p| alive(p.pid)) {
        std::thread::sleep(Duration::from_millis(100));
    }
    for process in found.iter().filter(|p| alive(p.pid)) {
        outcome.log.push(format!("Killing {} (pid {}): it did not stop when asked", process.command, process.pid));
        unsafe { libc::kill(process.pid, libc::SIGKILL) };
    }
    std::thread::sleep(Duration::from_millis(200));
    for process in found.iter().filter(|p| alive(p.pid)) {
        outcome.failures.push(format!("{} (pid {}) is still running", process.command, process.pid));
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lsof_fields() {
        let list = parse_lsof("p101\ncnode\nfcwd\nn/p/web.worktrees/web.x\np202\nczsh\nfcwd\nn/Users/me\n");
        assert_eq!(list.len(), 2);
        assert_eq!(list[0], RunningProcess { pid: 101, command: "node".into(), cwd: "/p/web.worktrees/web.x".into() });
    }

    #[test]
    fn a_sibling_folder_with_the_same_prefix_is_not_inside() {
        assert!(inside("/p/web.x", "/p/web.x"));
        assert!(inside("/p/web.x/src", "/p/web.x"));
        assert!(!inside("/p/web.x-2", "/p/web.x"));
    }

    #[test]
    fn stops_a_process_running_in_the_folder_and_only_that_one() {
        let dir = std::env::temp_dir().join(format!("baboon-stop-{}", std::process::id()));
        let other = std::env::temp_dir().join(format!("baboon-stop-{}-other", std::process::id()));
        for d in [&dir, &other] {
            let _ = std::fs::remove_dir_all(d);
            std::fs::create_dir_all(d).unwrap();
        }
        let mut inside = std::process::Command::new("/bin/sleep").arg("60").current_dir(&dir).spawn().unwrap();
        let inside_pid = inside.id();
        // The stopped process is this test's own child, so someone has to collect it: until a
        // parent does, a process that has exited still answers a signal. (What the engine stops
        // is never its own child.)
        let reaper = std::thread::spawn(move || inside.wait().is_ok());
        let mut outside = std::process::Command::new("/bin/sleep").arg("60").current_dir(&other).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(200));

        let outcome = stop_running(&[dir.to_string_lossy().into_owned()]);
        assert!(outcome.failures.is_empty(), "{:?}", outcome);
        assert!(outcome.log.iter().any(|l| l.contains(&format!("pid {inside_pid}"))), "{:?}", outcome.log);
        assert!(reaper.join().unwrap());
        assert!(outside.try_wait().unwrap().is_none(), "a process elsewhere is left running");
        let _ = outside.kill();
        let _ = outside.wait();
        for d in [&dir, &other] {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

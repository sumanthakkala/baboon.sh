//! The process table on Linux: `/proc`, read as files.

use super::Info;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;

pub fn all_pids() -> Vec<i32> {
    fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|entry| entry.file_name().to_str()?.parse().ok()).collect()
}

/// Where a link under `/proc/<pid>` leads. The kernel marks what has been deleted since.
fn link(pid: i32, name: &str) -> Option<String> {
    let path = fs::read_link(format!("/proc/{pid}/{name}")).ok()?.to_string_lossy().into_owned();
    Some(path.strip_suffix(" (deleted)").map(str::to_string).unwrap_or(path)).filter(|path| !path.is_empty())
}

pub fn current_directory(pid: i32) -> Option<String> {
    link(pid, "cwd")
}

pub fn executable_path(pid: i32) -> String {
    link(pid, "exe").unwrap_or_default()
}

/// The name, state, parent and start (in clock ticks since boot) in a `/proc/<pid>/stat`. The
/// name is in parentheses and can hold anything, parentheses too.
fn stat(line: &str) -> Option<(String, char, i32, u64)> {
    let (open, close) = (line.find('(')?, line.rfind(')')?);
    let rest: Vec<&str> = line[close + 1..].split_whitespace().collect();
    Some((line[open + 1..close].to_string(), rest.first()?.chars().next()?, rest.get(1)?.parse().ok()?, rest.get(19)?.parse().ok()?))
}

/// When the machine started, in seconds since 1970. It never changes while the app runs.
fn booted_at() -> f64 {
    static BOOT: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *BOOT.get_or_init(|| {
        let stat = fs::read_to_string("/proc/stat").unwrap_or_default();
        stat.lines().find_map(|line| line.strip_prefix("btime ")?.trim().parse().ok()).unwrap_or(0.0)
    })
}

pub fn info(pid: i32) -> Option<Info> {
    let line = fs::read(format!("/proc/{pid}/stat")).ok()?;
    let (name, state, parent_pid, ticks) = stat(&String::from_utf8_lossy(&line))?;
    let uid = fs::metadata(format!("/proc/{pid}")).ok()?.uid();
    // SAFETY: reads a constant of the system.
    let per_second = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64;
    Some(Info { parent_pid, uid, name, started_at: booted_at() + ticks as f64 / per_second, zombie: matches!(state, 'Z' | 'X') })
}

fn strings(pid: i32, name: &str) -> Vec<String> {
    let Ok(bytes) = fs::read(format!("/proc/{pid}/{name}")) else { return Vec::new() };
    let mut parts: Vec<String> = bytes.split(|byte| *byte == 0).map(|part| String::from_utf8_lossy(part).into_owned()).collect();
    // Each string ends in a NUL, so what follows the last is no string.
    parts.pop();
    parts
}

/// The command line. Empty when the kernel refuses.
pub fn arguments(pid: i32) -> Vec<String> {
    strings(pid, "cmdline")
}

/// The process's environment as it was started with. Readable for this user's processes only.
pub fn environment(pid: i32) -> HashMap<String, String> {
    strings(pid, "environ")
        .into_iter()
        .filter_map(|entry| entry.split_once('=').map(|(key, value)| (key.to_string(), value.to_string())))
        .collect()
}

/// The listening sockets in a `/proc/<pid>/net/tcp`: each one's inode and port.
fn listeners(table: &str) -> Vec<(u64, u16)> {
    const LISTEN: &str = "0A";
    table
        .lines()
        .skip(1)
        .filter_map(|line| {
            let columns: Vec<&str> = line.split_whitespace().collect();
            if *columns.get(3)? != LISTEN {
                return None;
            }
            let port = u16::from_str_radix(columns.get(1)?.rsplit(':').next()?, 16).ok()?;
            Some((columns.get(9)?.parse().ok()?, port))
        })
        .collect()
}

/// TCP ports the process has a listening socket on, ascending, each once.
pub fn listening_ports(pid: i32) -> Vec<u16> {
    let sockets: HashSet<u64> = fs::read_dir(format!("/proc/{pid}/fd"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| fs::read_link(entry.path()).ok()?.to_str()?.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok())
        .collect();
    if sockets.is_empty() {
        return Vec::new();
    }
    // The process's own tables: one in another network namespace has others than this one's.
    let ports: BTreeSet<u16> = ["tcp", "tcp6"]
        .iter()
        .filter_map(|name| fs::read_to_string(format!("/proc/{pid}/net/{name}")).ok())
        .flat_map(|table| listeners(&table))
        .filter(|(inode, _)| sockets.contains(inode))
        .map(|(_, port)| port)
        .collect();
    ports.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_with_parentheses_does_not_shift_the_columns() {
        let line = "42 (a) b (c)) S 7 42 42 0 -1 4194560 1 0 0 0 3 4 0 0 20 0 1 0 98765 1000 2 184";
        assert_eq!(stat(line), Some(("a) b (c)".into(), 'S', 7, 98765)));
        assert_eq!(stat("nonsense"), None);
    }

    #[test]
    fn only_listening_sockets_are_read() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   \
            0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 5551 1\n   \
            1: 0100007F:1F91 0100007F:C000 01 00000000:00000000 00:00000000 00000000  1000        0 5552 1\n";
        assert_eq!(listeners(table), [(5551, 8080)]);
    }
}

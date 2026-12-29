//! The kernel's process table on macOS: `proc_pidinfo` and `sysctl`.

use super::Info;
use std::collections::{BTreeSet, HashMap};
use std::ffi::CStr;
use std::os::raw::{c_int, c_void};

extern "C" {
    fn baboon_listening_ports(pid: c_int, out: *mut c_int, capacity: c_int) -> c_int;
}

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

fn bsd_info(pid: i32) -> Option<libc::proc_bsdinfo> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as c_int;
    let got = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, &mut info as *mut _ as *mut c_void, size) };
    (got > 0).then_some(info)
}

pub fn info(pid: i32) -> Option<Info> {
    const SZOMB: u32 = 5;
    let info = bsd_info(pid)?;
    Some(Info {
        parent_pid: info.pbi_ppid as i32,
        uid: info.pbi_uid,
        name: c_string(&info.pbi_comm),
        started_at: info.pbi_start_tvsec as f64 + info.pbi_start_tvusec as f64 / 1_000_000.0,
        zombie: info.pbi_status == SZOMB,
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn procargs_split_into_arguments_and_environment() {
        let mut buffer = 2i32.to_ne_bytes().to_vec();
        buffer.extend_from_slice(b"/bin/echo\0\0\0echo\0hello there\0HOME=/Users/me\0EMPTY=\0A=b=c\0\0tail");
        let (argc, strings) = procargs_strings(&buffer);
        assert_eq!(argc, 2);
        assert_eq!(strings, ["echo", "hello there", "HOME=/Users/me", "EMPTY=", "A=b=c"]);
    }
}

//! Where a process's output goes, and — when that is a file — following it as it is written.
//!
//! Nothing here is particular to one agent: it reads where the process's own output goes,
//! whoever started it. A process writes to one of three places. **A file**: a background command
//! an agent sends to a file (Claude Code's background shells write a task file), `nohup`,
//! `cmd > log 2>&1`. That file can be read by anyone the file lets read it, so the app streams
//! it. **A terminal** (`/dev/ttys…`): a server started by hand in a terminal; macOS lets only
//! the program holding a terminal read it. **A pipe**: output a program captures for itself.
//! Taking over another program's input is not possible either, so this is a view, never a
//! control — the process can still be stopped.
//!
//! Finding it is `proc_pidinfo` on the process's own descriptors 1 and 2 (no subprocess, no
//! privilege: a process of the same user). A process with neither on a file hands over to its
//! children, since a shell started for a command is often the one found while its child writes.

#[cfg(target_os = "macos")]
use std::ffi::{c_char, c_int, CStr};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;

#[cfg(target_os = "macos")]
extern "C" {
    fn baboon_fd_destination(pid: c_int, fd: c_int, path: *mut c_char, capacity: c_int) -> c_int;
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Destination {
    File(String),
    Terminal(String),
    Pipe,
    Socket,
    None,
}

/// A path a descriptor is open on: a terminal, nothing worth reading, or a file.
fn at_path(path: String) -> Destination {
    if path.starts_with("/dev/tty") || path.starts_with("/dev/pts") {
        Destination::Terminal(path)
    } else if path == "/dev/null" || path.is_empty() {
        Destination::None
    } else {
        Destination::File(path)
    }
}

#[cfg(target_os = "macos")]
fn destination(pid: i32, fd: i32) -> Destination {
    let mut path = [0 as c_char; 1024];
    // SAFETY: the buffer is ours and its length is passed; the C side never writes past it.
    let kind = unsafe { baboon_fd_destination(pid, fd, path.as_mut_ptr(), path.len() as c_int) };
    match kind {
        // SAFETY: `strlcpy` always terminates within the capacity given.
        1 => at_path(unsafe { CStr::from_ptr(path.as_ptr()) }.to_string_lossy().into_owned()),
        2 => Destination::Pipe,
        3 => Destination::Socket,
        _ => Destination::None,
    }
}

#[cfg(target_os = "linux")]
fn destination(pid: i32, fd: i32) -> Destination {
    let Ok(target) = std::fs::read_link(format!("/proc/{pid}/fd/{fd}")) else { return Destination::None };
    let target = target.to_string_lossy().into_owned();
    match target.split_once(':') {
        Some(("pipe", _)) => Destination::Pipe,
        Some(("socket", _)) => Destination::Socket,
        // Something of the kernel's with no file behind it, or a file deleted since.
        _ if !target.starts_with('/') || target.ends_with(" (deleted)") => Destination::None,
        _ => at_path(target),
    }
}

/// Descriptors 1 and 2 of `pid`, as far as the kernel says.
pub fn destinations(pid: i32) -> (Destination, Destination) {
    (destination(pid, 1), destination(pid, 2))
}

/// What the page shows for a process: the file to stream, or why there is none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The files its output goes to (stdout first; stderr when it goes elsewhere).
    pub files: Vec<String>,
    /// When there is no file: where the output goes instead.
    pub elsewhere: Destination,
    /// The process whose descriptors were read (the one asked about, or a child of it).
    pub pid: i32,
}

/// The first of `pid`, then `children`, whose output goes to a file; else where `pid`'s goes.
pub fn find(pid: i32, children: &[i32]) -> Found {
    find_with(pid, children, destinations)
}

pub fn find_with(pid: i32, children: &[i32], read: impl Fn(i32) -> (Destination, Destination)) -> Found {
    let own = read(pid);
    for candidate in std::iter::once(pid).chain(children.iter().copied()) {
        let (stdout, stderr) = if candidate == pid { own.clone() } else { read(candidate) };
        let mut files: Vec<String> = Vec::new();
        for destination in [stdout, stderr] {
            if let Destination::File(path) = destination {
                if !files.contains(&path) {
                    files.push(path);
                }
            }
        }
        if !files.is_empty() {
            return Found { files, elsewhere: Destination::None, pid: candidate };
        }
    }
    Found { files: Vec::new(), elsewhere: own.0, pid }
}

/// What a poll of the tail found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tailed {
    Nothing,
    Bytes(Vec<u8>),
    /// The file was cut short or replaced: what follows is a different file, read from its
    /// beginning, so what is shown is never a splice of two.
    Restarted(Vec<u8>),
}

/// Follows a file as it is written: the end of what is there first, then every byte appended.
/// A file cut short (a log rotated or truncated) or replaced (a restarted server writing a new
/// one at the same path) starts over from its beginning, and says so.
///
/// **Bounds.** At most `INITIAL_BYTES` of what was there before (the end of it), and at most
/// `CHUNK_BYTES` per read, so a file growing faster than it can be shown is read in steps
/// rather than all at once. Nothing is kept here: the bytes go to the view, whose scrollback is
/// its own. **Lifetime.** One per open page, polled by the page's own timer (a quarter
/// second) off the window's thread; dropping it closes the file.
pub struct OutputTail {
    path: String,
    handle: Option<std::fs::File>,
    offset: u64,
    inode: u64,
    /// Started partway into the file: the first line is cut, and so may be a colour code in it.
    skip_to_line_start: bool,
}

impl OutputTail {
    pub const INITIAL_BYTES: u64 = 256 * 1024;
    pub const CHUNK_BYTES: u64 = 512 * 1024;

    /// Opens at the end of what is there (less `INITIAL_BYTES`); the first `poll` reads it.
    pub fn new(path: &str) -> OutputTail {
        let mut tail = OutputTail { path: path.to_string(), handle: None, offset: 0, inode: 0, skip_to_line_start: false };
        tail.open(true);
        tail
    }

    fn stat(&self) -> Option<(u64, u64)> {
        std::fs::metadata(&self.path).ok().map(|info| (info.len(), info.ino()))
    }

    fn open(&mut self, from_end: bool) {
        self.handle = std::fs::File::open(&self.path).ok();
        let Some((size, inode)) = self.stat() else { return };
        self.inode = inode;
        self.offset = if from_end && size > Self::INITIAL_BYTES { size - Self::INITIAL_BYTES } else { 0 };
        self.skip_to_line_start = self.offset > 0;
        if let Some(handle) = self.handle.as_mut() {
            let _ = handle.seek(SeekFrom::Start(self.offset));
        }
    }

    fn read(&mut self, size: u64) -> Vec<u8> {
        let Some(handle) = self.handle.as_mut().filter(|_| size > self.offset) else { return Vec::new() };
        let mut bytes = vec![0u8; Self::CHUNK_BYTES.min(size - self.offset) as usize];
        let got = handle.read(&mut bytes).unwrap_or(0);
        bytes.truncate(got);
        self.offset += got as u64;
        if self.skip_to_line_start && !bytes.is_empty() {
            let Some(newline) = bytes.iter().position(|byte| *byte == b'\n') else { return Vec::new() };
            bytes.drain(..=newline);
            self.skip_to_line_start = false;
        }
        bytes
    }

    /// What was written since the last poll.
    pub fn poll(&mut self) -> Tailed {
        let Some((size, inode)) = self.stat() else { return Tailed::Nothing };
        if inode != self.inode || size < self.offset {
            self.open(false);
            let size = self.stat().map_or(0, |(size, _)| size);
            return Tailed::Restarted(self.read(size));
        }
        let bytes = self.read(size);
        if bytes.is_empty() {
            Tailed::Nothing
        } else {
            Tailed::Bytes(bytes)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn file(path: &str) -> Destination {
        Destination::File(path.to_string())
    }

    #[test]
    fn a_process_writing_to_a_file_is_found_and_one_on_a_terminal_hands_over_to_its_child() {
        let table = |pid: i32| match pid {
            1 => (Destination::Terminal("/dev/ttys004".into()), Destination::Terminal("/dev/ttys004".into())),
            2 => (Destination::Pipe, Destination::None),
            3 => (file("/tmp/out.log"), file("/tmp/out.log")),
            4 => (file("/tmp/out.log"), file("/tmp/err.log")),
            _ => (Destination::None, Destination::None),
        };
        assert_eq!(find_with(3, &[], table), Found { files: vec!["/tmp/out.log".into()], elsewhere: Destination::None, pid: 3 });
        assert_eq!(find_with(4, &[3], table).files, ["/tmp/out.log", "/tmp/err.log"], "stderr too when it goes elsewhere");
        assert_eq!(find_with(1, &[2, 4], table).pid, 4, "a shell started for a command hands over to the child that writes");
        assert_eq!(find_with(1, &[2], table), Found { files: vec![], elsewhere: Destination::Terminal("/dev/ttys004".into()), pid: 1 });
        assert_eq!(find_with(2, &[], table).elsewhere, Destination::Pipe);

        // This very process, with its output sent to a file: the kernel says which.
        let folder = std::env::temp_dir().join(format!("baboon-output-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let log = std::fs::canonicalize(&folder).unwrap().join("child.log");
        let out = std::fs::File::create(&log).unwrap();
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("5")
            .stdout(out.try_clone().unwrap())
            .stderr(out)
            .stdin(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let found = find(child.id() as i32, &[]);
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(found.files, [log.to_string_lossy().to_string()]);
        assert_eq!(destinations(-1), (Destination::None, Destination::None), "a process that is not there has no output");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_tail_reads_the_end_then_what_is_appended_and_starts_over_when_the_file_is_replaced() {
        let folder = std::env::temp_dir().join(format!("baboon-tail-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("server.log");
        let text = path.to_string_lossy().to_string();
        let append = |bytes: &[u8]| std::fs::OpenOptions::new().append(true).create(true).open(&path).unwrap().write_all(bytes).unwrap();

        std::fs::write(&path, "listening on 3000\n").unwrap();
        let mut tail = OutputTail::new(&text);
        assert_eq!(tail.poll(), Tailed::Bytes(b"listening on 3000\n".to_vec()));
        assert_eq!(tail.poll(), Tailed::Nothing);
        append(b"GET /\n");
        assert_eq!(tail.poll(), Tailed::Bytes(b"GET /\n".to_vec()));

        // Cut short: a different file from here on, from its beginning.
        std::fs::write(&path, "restarted\n").unwrap();
        assert_eq!(tail.poll(), Tailed::Restarted(b"restarted\n".to_vec()));
        // Replaced at the same path: the same.
        std::fs::remove_file(&path).unwrap();
        assert_eq!(tail.poll(), Tailed::Nothing, "gone for a moment is not news");
        std::fs::write(folder.join("next.log"), "a new file, longer than the one before it\n").unwrap();
        std::fs::rename(folder.join("next.log"), &path).unwrap();
        assert_eq!(tail.poll(), Tailed::Restarted(b"a new file, longer than the one before it\n".to_vec()));

        // A long file is joined near its end, at the start of a line, and read in steps.
        let line = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcde\n";
        let big = line.repeat((OutputTail::INITIAL_BYTES as usize / line.len()) * 4);
        std::fs::write(&path, &big).unwrap();
        let mut late = OutputTail::new(&text);
        let Tailed::Bytes(first) = late.poll() else { panic!("the end of the file") };
        assert!(first.len() as u64 <= OutputTail::INITIAL_BYTES && first.len() as u64 > OutputTail::INITIAL_BYTES - 2 * line.len() as u64);
        assert!(first.starts_with(b"0123456789abcdef") && first.ends_with(b"\n"), "from the first whole line");
        assert_eq!(late.poll(), Tailed::Nothing);
        assert_eq!(OutputTail::new("/nowhere/at/all.log").poll(), Tailed::Nothing);
        let _ = std::fs::remove_dir_all(&folder);
    }
}

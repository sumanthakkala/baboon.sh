//! What the app (server) and the `baboon` command (client) share: where the socket is, how a
//! message is framed, a blocking client, and the Model Context Protocol bridge.
//!
//! The protocol: one JSON object per line, UTF-8, newline
//! terminated; one request per connection, one response, then close.

use serde_json::{json, Map, Value};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub mod mcp;

pub const APP_NAME: &str = "Baboon.sh";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The data folder's name under Application Support. Fixed: renaming it would
/// leave every existing installation's state behind.
pub const DATA_FOLDER: &str = "Baboon.sh Rust";

/// `BABOON_HOME` moves the whole data folder — state, socket — so a copy under test keeps to
/// itself. Unset in normal use.
pub fn home_override() -> Option<PathBuf> {
    let raw = std::env::var("BABOON_HOME").ok()?;
    if raw.is_empty() {
        return None;
    }
    Some(expand_tilde(&raw))
}

pub fn expand_tilde(path: &str) -> PathBuf {
    if path == "~" {
        return home_dir();
    }
    if let Some(rest) = path.strip_prefix("~/") {
        return home_dir().join(rest);
    }
    PathBuf::from(path)
}

pub fn home_dir() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/".into()))
}

/// The data folder: `BABOON_HOME`, else `~/Library/Application Support/<DATA_FOLDER>` on a Mac
/// and `baboon` under `$XDG_DATA_HOME` (`~/.local/share`) on Linux.
pub fn data_dir() -> PathBuf {
    home_override().unwrap_or_else(|| {
        if cfg!(target_os = "macos") {
            return home_dir().join("Library/Application Support").join(DATA_FOLDER);
        }
        let shared = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|path| path.is_absolute());
        shared.unwrap_or_else(|| home_dir().join(".local/share")).join("baboon")
    })
}

/// The Unix domain socket the app listens on. Lives next to the app's state, mode 0600.
pub fn socket_path() -> PathBuf {
    data_dir().join("baboon.sock")
}

/// The process answering on the socket at `path`, or none when nobody is. Asked of the kernel,
/// so a server too busy to answer still counts.
pub fn pid_serving(path: &Path) -> Option<i32> {
    #[cfg(target_os = "linux")]
    use std::os::fd::AsRawFd;
    let stream = UnixStream::connect(path).ok()?;
    #[cfg(target_os = "linux")]
    {
        let mut peer = libc::ucred { pid: 0, uid: 0, gid: 0 };
        let mut size = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: the descriptor is open for the length of the call, and `peer` has the `size`
        // bytes the option fills.
        let asked = unsafe {
            libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&mut peer as *mut libc::ucred).cast(), &mut size)
        };
        (asked == 0 && peer.pid > 0).then_some(peer.pid)
    }
    #[cfg(target_os = "macos")]
    peer_of(&stream)
}

#[cfg(target_os = "macos")]
fn peer_of(stream: &UnixStream) -> Option<i32> {
    use std::os::fd::AsRawFd;
    let mut pid: libc::pid_t = 0;
    let mut size = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    // SAFETY: the descriptor is open for the length of the call, and `pid` has the `size` bytes
    // the option fills.
    let asked = unsafe {
        libc::getsockopt(stream.as_raw_fd(), libc::SOL_LOCAL, libc::LOCAL_PEERPID, (&mut pid as *mut libc::pid_t).cast(), &mut size)
    };
    (asked == 0 && pid > 0).then_some(pid)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpcError(pub String);

impl IpcError {
    pub fn new(message: impl Into<String>) -> Self {
        IpcError(message.into())
    }
}

impl std::fmt::Display for IpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for IpcError {}

pub type Result<T> = std::result::Result<T, IpcError>;

/// One JSON object per line. Keys are written sorted.
pub mod framing {
    use super::*;

    /// Every object's keys in order, whatever order the build's JSON maps keep: a dependency
    /// of the window turns on `serde_json`'s `preserve_order` for everything built with it.
    pub fn sorted(value: Value) -> Value {
        match value {
            Value::Object(map) => {
                let mut entries: Vec<(String, Value)> = map.into_iter().collect();
                entries.sort_by(|a, b| a.0.cmp(&b.0));
                Value::Object(entries.into_iter().map(|(key, value)| (key, sorted(value))).collect())
            }
            Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
            other => other,
        }
    }

    pub fn encode(object: &Value) -> Vec<u8> {
        let mut data = serde_json::to_vec(&sorted(object.clone())).expect("a JSON value always serializes");
        data.push(b'\n');
        data
    }

    pub fn decode(data: &[u8]) -> Result<Map<String, Value>> {
        let trimmed = if data.last() == Some(&b'\n') { &data[..data.len() - 1] } else { data };
        match serde_json::from_slice::<Value>(trimmed) {
            Ok(Value::Object(map)) => Ok(map),
            _ => Err(IpcError::new("expected a JSON object")),
        }
    }

    /// Pretty JSON for people (CLI output, MCP text content): two-space indent, sorted keys,
    /// and ` : ` between a key and its value.
    pub fn pretty(value: &Value) -> String {
        let mut out = String::new();
        write_pretty(&sorted(value.clone()), 0, &mut out);
        out
    }

    /// A double as Foundation writes it: seventeen significant digits (C's `%.17g`), so `0.044`
    /// reads `0.043999999999999997`, and a whole number without a decimal point.
    pub fn double(value: f64) -> String {
        if !value.is_finite() {
            return "null".into();
        }
        if value == 0.0 {
            return "0".into();
        }
        // Seventeen significant digits and the decimal exponent, from the scientific form.
        let scientific = format!("{:.16e}", value.abs());
        let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
        let exponent: i32 = exponent.parse().unwrap_or(0);
        let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
        let sign = if value < 0.0 { "-" } else { "" };
        let trimmed = |text: &str| -> String {
            if text.contains('.') {
                text.trim_end_matches('0').trim_end_matches('.').to_string()
            } else {
                text.to_string()
            }
        };
        if !(-4..17).contains(&exponent) {
            let fraction = trimmed(&format!("{}.{}", &digits[..1], &digits[1..]));
            return format!("{sign}{fraction}e{}{:02}", if exponent < 0 { '-' } else { '+' }, exponent.abs());
        }
        let body = if exponent < 0 {
            format!("0.{}{digits}", "0".repeat((-exponent - 1) as usize))
        } else {
            let whole = exponent as usize + 1;
            format!("{}.{}", &digits[..whole], &digits[whole..])
        };
        format!("{sign}{}", trimmed(&body))
    }

    fn write_pretty(value: &Value, depth: usize, out: &mut String) {
        let pad = "  ".repeat(depth + 1);
        let close = "  ".repeat(depth);
        match value {
            Value::Array(items) => {
                if items.is_empty() {
                    out.push_str("[\n\n");
                    out.push_str(&close);
                    out.push(']');
                    return;
                }
                out.push_str("[\n");
                for (i, item) in items.iter().enumerate() {
                    out.push_str(&pad);
                    write_pretty(item, depth + 1, out);
                    if i + 1 < items.len() {
                        out.push(',');
                    }
                    out.push('\n');
                }
                out.push_str(&close);
                out.push(']');
            }
            Value::Object(map) => {
                if map.is_empty() {
                    out.push_str("{\n\n");
                    out.push_str(&close);
                    out.push('}');
                    return;
                }
                out.push_str("{\n");
                let count = map.len();
                for (i, (key, item)) in map.iter().enumerate() {
                    out.push_str(&pad);
                    out.push_str(&escape(key));
                    out.push_str(" : ");
                    write_pretty(item, depth + 1, out);
                    if i + 1 < count {
                        out.push(',');
                    }
                    out.push('\n');
                }
                out.push_str(&close);
                out.push('}');
            }
            Value::String(text) => out.push_str(&escape(text)),
            Value::Number(number) if number.is_f64() => out.push_str(&double(number.as_f64().unwrap_or(0.0))),
            other => out.push_str(&other.to_string()),
        }
    }

    /// A JSON string as Foundation writes one: a forward slash is escaped.
    fn escape(text: &str) -> String {
        serde_json::to_string(text).expect("a string always serializes").replace('/', "\\/")
    }
}

/// Blocking client for the app's local socket.
pub struct Client {
    pub socket_path: PathBuf,
    next_id: u64,
}

impl Default for Client {
    fn default() -> Self {
        Client::new(socket_path())
    }
}

impl Client {
    pub fn new(socket_path: PathBuf) -> Self {
        Client { socket_path, next_id: 1 }
    }

    /// Sends `{id, method, params}` and returns the `result` field.
    pub fn call(&mut self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({ "id": id, "method": method, "params": params });
        let mut response = self.round_trip(&framing::encode(&request), timeout)?;
        if let Some(Value::Object(error)) = response.get("error") {
            let message = error.get("message").and_then(Value::as_str).unwrap_or("unknown error");
            return Err(IpcError::new(message));
        }
        Ok(response.remove("result").unwrap_or(Value::Null))
    }

    pub fn is_reachable(&mut self) -> bool {
        self.call("ping", json!({}), Duration::from_secs(3)).is_ok()
    }

    /// True when a process accepts connections on the socket, whether or not it answers.
    pub fn is_listening(&self) -> bool {
        UnixStream::connect(&self.socket_path).is_ok()
    }

    pub fn not_responding_message() -> String {
        format!("{APP_NAME} is running but not responding. Wait a moment and try again, or quit and relaunch it.")
    }

    /// Starts the app when the socket does not answer, then waits for it. `launch` is how: the
    /// command line starts the server that sits beside it.
    pub fn ensure_running(&mut self, timeout: Duration, launch: impl FnOnce() -> Result<()>, log: impl Fn(&str)) -> Result<()> {
        if self.is_reachable() {
            return Ok(());
        }
        if self.is_listening() {
            return Err(IpcError::new(Self::not_responding_message()));
        }
        log(&format!("{APP_NAME} is not running; starting it…"));
        launch()?;
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(200));
            if self.is_reachable() {
                return Ok(());
            }
        }
        Err(IpcError::new(format!("{APP_NAME} did not start within {}s. Start it by hand and try again.", timeout.as_secs())))
    }

    fn round_trip(&self, payload: &[u8], timeout: Duration) -> Result<Map<String, Value>> {
        let mut stream = UnixStream::connect(&self.socket_path)
            .map_err(|e| IpcError::new(format!("cannot connect to {APP_NAME} at {}: {e}", self.socket_path.display())))?;
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));
        stream.write_all(payload).map_err(|e| IpcError::new(format!("write failed: {e}")))?;
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 65536];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    buffer.extend_from_slice(&chunk[..n]);
                    if buffer.last() == Some(&b'\n') {
                        break;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(IpcError::new(format!("read failed: {e}"))),
            }
        }
        if buffer.is_empty() {
            return Err(IpcError::new(format!("empty response from {APP_NAME}")));
        }
        framing::decode(&buffer)
    }
}

/// A Unix socket path has to fit `sockaddr_un.sun_path` (104 bytes on macOS, the NUL included).
pub fn check_socket_path(path: &Path) -> Result<()> {
    let capacity = std::mem::size_of::<libc::sockaddr_un>() - std::mem::size_of::<libc::sa_family_t>() - 1;
    if path.as_os_str().len() + 1 > capacity {
        return Err(IpcError::new(format!("socket path too long: {}", path.display())));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framing_round_trips_and_sorts_keys() {
        let data = framing::encode(&json!({ "b": 1, "a": [true, null] }));
        assert_eq!(data, b"{\"a\":[true,null],\"b\":1}\n");
        let map = framing::decode(&data).unwrap();
        assert_eq!(map["b"], json!(1));
        assert!(framing::decode(b"[1]\n").is_err());
    }

    #[test]
    fn doubles_are_written_with_seventeen_digits() {
        assert_eq!(framing::double(0.044), "0.043999999999999997");
        assert_eq!(framing::double(0.013), "0.012999999999999999");
        assert_eq!(framing::double(0.5), "0.5");
        assert_eq!(framing::double(-1.25), "-1.25");
        assert_eq!(framing::double(3.0), "3");
        assert_eq!(framing::double(0.1045), "0.1045");
        assert_eq!(framing::double(123456.789), "123456.789");
        assert_eq!(framing::double(0.00001234), "1.234e-05");
        assert_eq!(framing::double(0.0), "0");
    }

    #[test]
    fn pretty_matches_foundation() {
        let value = json!({ "path": "/a/b", "items": [], "n": { "x": 1 }, "list": [1, "two"] });
        let expected = "{\n  \"items\" : [\n\n  ],\n  \"list\" : [\n    1,\n    \"two\"\n  ],\n  \"n\" : {\n    \"x\" : 1\n  },\n  \"path\" : \"\\/a\\/b\"\n}";
        assert_eq!(framing::pretty(&value), expected);
    }

    #[test]
    fn socket_path_follows_the_home_override() {
        // One test owns the variable: tests in a binary share the process environment.
        std::env::set_var("BABOON_HOME", "/tmp/bh");
        assert_eq!(socket_path(), PathBuf::from("/tmp/bh/baboon.sock"));
        std::env::remove_var("BABOON_HOME");
        let kept = if cfg!(target_os = "macos") { "Library/Application Support/Baboon.sh Rust/baboon.sock" } else { "baboon/baboon.sock" };
        assert!(socket_path().ends_with(kept));
    }

    #[test]
    fn whoever_answers_on_a_socket_is_known_by_its_process() {
        let path = std::env::temp_dir().join(format!("bbn-pid-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        assert_eq!(pid_serving(&path), None);
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        assert_eq!(pid_serving(&path), Some(std::process::id() as i32));
        // The file outlives the process that made it: nobody is there.
        drop(listener);
        assert_eq!(pid_serving(&path), None);
        let _ = std::fs::remove_file(&path);
    }
}

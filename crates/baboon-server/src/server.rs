//! The Unix-domain-socket server. One JSON request per connection (newline-terminated), one
//! JSON response, then close.
//!
//! `accept` runs on the calling thread; each connection is read and answered on a thread of its
//! own, and the engine behind the API is taken one request at a time.

use crate::api::Api;
use baboon_ipc::{framing, IpcError};
use serde_json::{json, Map, Value};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct Server {
    listener: UnixListener,
    api: Arc<Mutex<Api>>,
    path: PathBuf,
    /// The socket file as bound (device, inode): another file in its place means this listener
    /// can no longer be reached.
    identity: Option<(u64, u64)>,
    /// `run` waits on the listener and on this pipe's read end; a byte written to the other
    /// end stops it, since nothing else wakes an `accept` on macOS.
    wake: (OwnedFd, OwnedFd),
}

/// How often `keep_serving` looks at the socket file.
pub const DISPLACED_CHECK: Duration = Duration::from_secs(5);

fn identity_of(path: &Path) -> Option<(u64, u64)> {
    std::fs::symlink_metadata(path).ok().map(|meta| (meta.dev(), meta.ino()))
}

impl Server {
    /// Binds the socket. A socket another process is answering on is left alone (two servers
    /// on one data folder would write one state file); a stale one is replaced.
    pub fn bind(path: &Path, api: Api) -> Result<Server, IpcError> {
        Server::bind_shared(path, Arc::new(Mutex::new(api)))
    }

    /// `bind`, for an API something else acts through too (the window): when the socket cannot
    /// be had, the caller still has its API.
    pub fn bind_shared(path: &Path, api: Arc<Mutex<Api>>) -> Result<Server, IpcError> {
        baboon_ipc::check_socket_path(path)?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| IpcError::new(format!("cannot create {}: {e}", dir.display())))?;
        }
        if UnixStream::connect(path).is_ok() {
            return Err(IpcError::new(format!("another Baboon is already answering on {}", path.display())));
        }
        let _ = std::fs::remove_file(path);
        let listener = UnixListener::bind(path).map_err(|e| IpcError::new(format!("bind() failed for {}: {e}", path.display())))?;
        // Only this user may talk to the app.
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        let mut fds = [0; 2];
        // SAFETY: `pipe` fills both descriptors on success; each is owned from here on.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(IpcError::new(format!("pipe() failed: {}", std::io::Error::last_os_error())));
        }
        let wake = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        Ok(Server { listener, api, path: path.to_path_buf(), identity: identity_of(path), wake })
    }

    /// Whether something else replaced or removed the socket file (another copy of the app
    /// starting, a stray test run): the listener is still alive but nobody can reach it.
    pub fn is_displaced(&self) -> bool {
        identity_of(&self.path) != self.identity
    }

    /// Ends `run` at its next look, from any thread.
    pub fn stop(&self) {
        // SAFETY: writes one byte from a live buffer to a descriptor this server owns.
        unsafe { libc::write(self.wake.1.as_raw_fd(), [1u8].as_ptr().cast(), 1) };
    }

    /// Serves at `path` for the rest of the process, binding again whenever the socket file is
    /// displaced: the listener that nobody can reach is stopped and a
    /// fresh one bound. When another Baboon is answering there by then, it keeps the socket and
    /// this one stops serving. The routines' scheduler is the caller's to start, once.
    pub fn keep_serving(path: &Path, api: Arc<Mutex<Api>>, every: Duration) -> Result<(), IpcError> {
        let first = Server::bind_shared(path, Arc::clone(&api))?;
        let path = path.to_path_buf();
        std::thread::spawn(move || {
            let mut server = Arc::new(first);
            loop {
                let serving = Arc::clone(&server);
                let accepting = std::thread::spawn(move || serving.run());
                while !server.is_displaced() {
                    std::thread::sleep(every);
                }
                server.stop();
                let _ = accepting.join();
                match Server::bind_shared(&path, Arc::clone(&api)) {
                    Ok(again) => {
                        eprintln!("baboond: the socket at {} was displaced; bound again", path.display());
                        server = Arc::new(again);
                    }
                    Err(error) => {
                        eprintln!("baboond: the socket was displaced and could not be bound again: {error}");
                        return;
                    }
                }
            }
        });
        Ok(())
    }

    /// The API behind the socket: the window acts through the same one, one request at a time.
    pub fn api(&self) -> Arc<Mutex<Api>> {
        Arc::clone(&self.api)
    }

    /// Starts the look at the routines' schedules: every half minute, from the server itself
    /// and never from a view, after a moment for the launch to settle.
    pub fn start_routine_scheduler(&self) {
        start_routine_scheduler(Arc::clone(&self.api));
    }

    /// Serves until the process ends, or until `stop`.
    pub fn run(&self) {
        loop {
            let mut waiting = [
                libc::pollfd { fd: self.listener.as_raw_fd(), events: libc::POLLIN, revents: 0 },
                libc::pollfd { fd: self.wake.0.as_raw_fd(), events: libc::POLLIN, revents: 0 },
            ];
            // SAFETY: two live pollfd records, no timeout: this thread sleeps until one is ready.
            let ready = unsafe { libc::poll(waiting.as_mut_ptr(), 2, -1) };
            if ready < 0 {
                if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                eprintln!("baboond: poll failed ({}); stopping", std::io::Error::last_os_error());
                return;
            }
            if waiting[1].revents != 0 {
                return;
            }
            if waiting[0].revents == 0 {
                continue;
            }
            match self.listener.accept() {
                Ok((stream, _)) => {
                    let api = Arc::clone(&self.api);
                    std::thread::spawn(move || serve(stream, &api));
                }
                Err(error) => match error.raw_os_error() {
                    Some(libc::EINTR) | Some(libc::ECONNABORTED) => continue,
                    // Out of descriptors for the moment (a burst of git processes, say). Giving
                    // up here would leave the socket bound but deaf for the rest of the app's
                    // life. Wait for some to close instead.
                    Some(libc::EMFILE) | Some(libc::ENFILE) | Some(libc::ENOBUFS) | Some(libc::ENOMEM) => {
                        eprintln!("baboond: accept failed ({error}); retrying");
                        std::thread::sleep(Duration::from_millis(250));
                    }
                    _ => {
                        eprintln!("baboond: accept failed ({error}); stopping");
                        return;
                    }
                },
            }
        }
    }
}

/// The look at the routines' schedules: every half minute, from the server's side and never
/// from a view, after a moment for the launch to settle. Reads the real skills' places: only
/// the app and `baboond` start it.
pub fn start_routine_scheduler(api: Arc<Mutex<Api>>) {
    std::thread::spawn(move || {
        let places = baboon_core::skills::Places::real();
        std::thread::sleep(Duration::from_secs(10));
        loop {
            let notices = {
                let mut api = api.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                api.check_routines(baboon_core::time::now_seconds() as i64, &places)
            };
            for notice in notices {
                eprintln!("baboond: {notice:?}");
            }
            std::thread::sleep(Duration::from_secs(30));
        }
    });
}

fn serve(stream: UnixStream, api: &Mutex<Api>) {
    serve_one(stream, |request| answer(request, api));
}

/// One connection: a request read to its newline, the answer written whole. Public for the
/// socket tests, which answer with what they like.
#[doc(hidden)]
pub fn serve_one(mut stream: UnixStream, answer: impl FnOnce(&[u8]) -> Value) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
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
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let response = answer(&buffer);
    let _ = send(&mut stream, &framing::encode(&response), Duration::from_secs(10));
}

/// Writes all of `bytes`, waiting for the reader whenever the socket's buffer is full: a large
/// answer (thousands of sessions) is several buffers' worth, and a socket left non-blocking
/// would give up at the first full one. The wait for each part is bounded by `timeout`.
pub fn send(stream: &mut UnixStream, bytes: &[u8], timeout: Duration) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_write_timeout(Some(timeout))?;
    stream.write_all(bytes)?;
    stream.flush()
}

fn answer(request: &[u8], api: &Mutex<Api>) -> Value {
    let Ok(message) = framing::decode(request) else {
        return json!({ "id": null, "error": { "message": "invalid request: expected one JSON object per line" } });
    };
    let id = message.get("id").cloned().unwrap_or(Value::Null);
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        return json!({ "id": id, "error": { "message": "request has no method" } });
    };
    let empty = Map::new();
    let params = message.get("params").and_then(Value::as_object).unwrap_or(&empty);
    if method == "app.quit" {
        // Answer first, then go: the caller is waiting on this connection.
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(100));
            let _ = std::fs::remove_file(baboon_ipc::socket_path());
            std::process::exit(0);
        });
        return json!({ "id": id, "result": { "quitting": true } });
    }
    // A request that panicked must not take the lock, and with it the server, down for good.
    let mut guard = api.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    match guard.handle(method, params) {
        Ok(result) => json!({ "id": id, "result": result }),
        Err(message) => json!({ "id": id, "error": { "message": message } }),
    }
}

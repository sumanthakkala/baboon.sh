//! The Unix-domain-socket server. One JSON request per connection (newline-terminated), one
//! JSON response, then close.
//!
//! `accept` runs on the calling thread; each connection is read and answered on a thread of its
//! own, and the engine behind the API is taken one request at a time.

use crate::api::Api;
use baboon_ipc::{framing, IpcError};
use serde_json::{json, Map, Value};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct Server {
    listener: UnixListener,
    api: Arc<Mutex<Api>>,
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
        Ok(Server { listener, api })
    }

    /// The API behind the socket: the window acts through the same one, one request at a time.
    pub fn api(&self) -> Arc<Mutex<Api>> {
        Arc::clone(&self.api)
    }

    /// Starts the look at the routines' schedules: every half minute, from the server itself
    /// and never from a view, after a moment for the launch to settle.
    pub fn start_routine_scheduler(&self) {
        let api = Arc::clone(&self.api);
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

    /// Serves until the process ends.
    pub fn run(&self) {
        loop {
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

fn serve(mut stream: UnixStream, api: &Mutex<Api>) {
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
    let response = answer(&buffer, api);
    let _ = stream.write_all(&framing::encode(&response));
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

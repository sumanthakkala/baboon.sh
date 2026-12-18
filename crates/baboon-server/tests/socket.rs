//! The socket itself: a request in, an answer out, for one user only.

use baboon_core::Engine;
use baboon_ipc::Client;
use baboon_server::{api::Api, server::Server};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

#[test]
fn a_client_gets_answers_and_errors_over_the_socket() {
    // Short on purpose: a socket path has to fit in 104 bytes.
    let home = std::path::PathBuf::from(format!("/tmp/bbn-sock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let socket = home.join("baboon.sock");
    let server = Server::bind(&socket, Api::new(Engine::open(&home).unwrap())).unwrap();
    assert_eq!(std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777, 0o600);
    std::thread::spawn(move || server.run());

    let mut client = Client::new(socket.clone());
    let ping = client.call("ping", json!({}), Duration::from_secs(5)).unwrap();
    assert_eq!((ping["app"].as_str(), ping["engine"].as_str()), (Some("Baboon.sh"), Some("rust")));
    assert_eq!(client.call("list_projects", json!({}), Duration::from_secs(5)).unwrap(), json!([]));
    let error = client.call("mcp.call", json!({ "name": "list_pods", "arguments": {} }), Duration::from_secs(5)).unwrap_err();
    assert_eq!(error.0, "no project configured in Baboon.sh");

    // A second server on the same socket is refused while the first answers.
    let second = Server::bind(&socket, Api::new(Engine::open(&home).unwrap()));
    assert!(second.is_err_and(|e| e.0.contains("already answering")));
    let _ = std::fs::remove_dir_all(&home);
}

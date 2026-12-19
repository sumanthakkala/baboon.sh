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

#[test]
fn a_socket_file_taken_away_is_bound_again_and_a_stopped_server_returns() {
    let home = std::path::PathBuf::from(format!("/tmp/bbn-rebind-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let socket = home.join("baboon.sock");
    let api = std::sync::Arc::new(std::sync::Mutex::new(Api::new(Engine::open(&home).unwrap())));

    // `stop` ends `run`, which otherwise waits for ever.
    let server = std::sync::Arc::new(Server::bind_shared(&socket, api.clone()).unwrap());
    let serving = server.clone();
    let running = std::thread::spawn(move || serving.run());
    assert!(!server.is_displaced());
    server.stop();
    running.join().unwrap();
    drop(server);
    std::fs::remove_file(&socket).unwrap();

    Server::keep_serving(&socket, api, Duration::from_millis(50)).unwrap();
    let ping = |socket: &std::path::Path| Client::new(socket.to_path_buf()).call("ping", json!({}), Duration::from_secs(5));
    assert!(ping(&socket).is_ok());
    // Something else removes the file (a stray test run, another copy starting): the
    // listener could no longer be reached, so it is bound again.
    std::fs::remove_file(&socket).unwrap();
    let start = std::time::Instant::now();
    while ping(&socket).is_err() {
        assert!(start.elapsed() < Duration::from_secs(5), "bound again");
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn a_large_answer_arrives_whole() {
    // Three thousand sessions' worth: several of the socket's buffers.
    let big: Vec<serde_json::Value> =
        (0..3000).map(|index| json!({ "id": format!("session-{index}"), "title": "x".repeat(100) })).collect();
    let socket = std::path::PathBuf::from(format!("/tmp/bbn-big-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&socket);
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let answer = big.clone();
    let serving = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        baboon_server::server::serve_one(stream, move |request| {
            let asked: serde_json::Value = serde_json::from_slice(request).unwrap();
            json!({ "id": asked["id"], "result": answer })
        });
    });
    let got = Client::new(socket.clone()).call("list", json!({}), Duration::from_secs(30)).unwrap();
    serving.join().unwrap();
    let got = got.as_array().unwrap();
    assert_eq!(got.len(), 3000);
    assert_eq!(got.last().unwrap()["id"], "session-2999");
    let _ = std::fs::remove_file(&socket);
}

#[test]
fn a_write_waits_for_a_full_buffer_rather_than_giving_up() {
    use std::io::Read;
    let (mut writer, mut reader) = std::os::unix::net::UnixStream::pair().unwrap();
    // As a socket handed over non-blocking would be: the first full buffer would be an error.
    writer.set_nonblocking(true).unwrap();
    let payload = vec![b'a'; 500_000];
    let reading = std::thread::spawn(move || {
        let mut got = 0;
        let mut chunk = [0u8; 4096];
        while got < 500_000 {
            std::thread::sleep(Duration::from_millis(1));
            match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => got += n,
            }
        }
        got
    });
    baboon_server::server::send(&mut writer, &payload, Duration::from_secs(20)).unwrap();
    drop(writer);
    assert_eq!(reading.join().unwrap(), 500_000);
}

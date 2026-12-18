//! `baboond`: the engine and its socket with no window. The `baboon` command starts it when
//! nothing is answering; the app hosts the same server itself.

use baboon_core::Engine;
use baboon_server::{api::Api, server::Server};

fn main() {
    // Started by the command from wherever it was typed, often inside a pod's folder: a server
    // that stayed there would hold the folder, and be one of the things a delete stops.
    let _ = std::env::set_current_dir("/");
    let dir = baboon_ipc::data_dir();
    let mut engine = match Engine::open(&dir) {
        Ok(engine) => engine,
        Err(error) => {
            eprintln!("baboond: {error}");
            std::process::exit(1);
        }
    };
    engine.refresh();
    let server = match Server::bind(&baboon_ipc::socket_path(), Api::new(engine)) {
        Ok(server) => server,
        Err(error) => {
            eprintln!("baboond: {error}");
            std::process::exit(1);
        }
    };
    server.run();
}

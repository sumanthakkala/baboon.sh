//! `baboond`: the engine and its socket with no window. The `baboon` command starts it when
//! nothing is answering; the app hosts the same server itself.

use baboon_core::Engine;
use baboon_server::{api::Api, server::Server};

fn main() {
    // Started by the command from wherever it was typed, often inside a pod's folder: a server
    // that stayed there would hold the folder, and be one of the things a delete stops.
    let _ = std::env::set_current_dir("/");
    baboon_core::system::raise_open_files();
    let dir = baboon_ipc::data_dir();
    let mut engine = match Engine::open(&dir) {
        Ok(engine) => engine,
        Err(error) => {
            eprintln!("baboond: {error}");
            std::process::exit(1);
        }
    };
    engine.refresh();
    // Which process writes which log is remembered between launches, beside the state file.
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
    let scanner = baboon_core::sessions::Scanner::new(home, Some(dir.join("session-ties.json")));
    let mut api = Api::with_scanner(engine, scanner)
        .with_secrets(Box::new(baboon_core::secrets::Keychain::login(baboon_core::secrets::SERVICE)))
        .with_desktop();
    // With no token pasted in Settings, GitHub's is the `gh` CLI's own sign-in.
    api.github_access.use_cli = true;
    api.launches_commands = true;
    let server = match Server::bind(&baboon_ipc::socket_path(), api) {
        Ok(server) => server,
        Err(error) => {
            eprintln!("baboond: {error}");
            std::process::exit(1);
        }
    };
    server.start_routine_scheduler();
    server.run();
}

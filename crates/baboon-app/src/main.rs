//! Baboon.sh, the app: the engine, its socket for the `baboon` command and agents, and the window.

use baboon_app::{Shell, Snapshot, Store};
use baboon_core::Engine;
use baboon_server::{api::Api, server::Server};
use futures::StreamExt;
use gpui::{point, prelude::*, px, size, App, Bounds, TitlebarOptions, WindowBounds, WindowOptions};
use std::sync::{Arc, Mutex};

fn main() {
    // Opened from anywhere, often inside a pod's folder: an app that stayed there would hold
    // the folder, and be one of the things a delete stops.
    let _ = std::env::set_current_dir("/");
    let dir = baboon_ipc::data_dir();
    let mut engine = match Engine::open(&dir) {
        Ok(engine) => engine,
        Err(error) => {
            eprintln!("Baboon.sh: {error}");
            std::process::exit(1);
        }
    };
    // Defaults that changed after they were written into every state file in use are handed
    // over once each, recorded in the file.
    engine.hand_over_theme_default();
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
    let scanner = baboon_core::sessions::Scanner::new(home, Some(dir.join("session-ties.json")));
    let mut api = Api::with_scanner(engine, scanner)
        .with_secrets(Box::new(baboon_core::secrets::Keychain::login(baboon_core::secrets::SERVICE)))
        .with_desktop();
    // With no token pasted in Settings, GitHub's is the `gh` CLI's own sign-in.
    api.github_access.use_cli = true;
    let selection = api.window();
    let first = Snapshot::of(&api);
    let api = Arc::new(Mutex::new(api));

    // The socket the command line and agents talk to. Another Baboon answering on it keeps it;
    // this window still works.
    match Server::bind_shared(&baboon_ipc::socket_path(), Arc::clone(&api)) {
        Ok(server) => {
            server.start_routine_scheduler();
            std::thread::spawn(move || server.run());
        }
        Err(error) => eprintln!("Baboon.sh: {error}"),
    }

    let (store, mut snapshots) = Store::start(api);
    // The first scan, off the interface's thread: the window is up before it is done.
    store.perform(|api| api.engine.refresh());

    gpui_platform::application().with_assets(baboon_app::icons::Assets).run(move |cx: &mut App| {
        baboon_app::shell::bind(cx);
        let bounds = Bounds::centered(None, size(px(1320.0), px(860.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Baboon.sh".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(14.0), px(14.0))),
            }),
            window_min_size: Some(size(px(720.0), px(480.0))),
            ..Default::default()
        };
        cx.open_window(options, move |window, cx| {
            cx.new(|cx| {
                let shell = Shell::new(first, selection, Some(store), window, cx);
                cx.spawn(async move |this, cx| {
                    while let Some(snapshot) = snapshots.next().await {
                        if this.update(cx, |shell, cx| shell.apply(snapshot, cx)).is_err() {
                            return;
                        }
                    }
                })
                .detach();
                shell
            })
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

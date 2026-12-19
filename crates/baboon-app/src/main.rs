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
    // A backup reads these two folders and a restore writes into them.
    let (backup_home, backup_data) = (home.clone(), dir.clone());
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

    let (store, mut updates) = Store::start(api);
    // The first scan, off the interface's thread: the window is up before it is done.
    store.perform(|api| {
        api.engine.refresh();
        api.refresh_activity(true);
    });

    gpui_platform::application().with_assets(baboon_app::icons::Assets).run(move |cx: &mut App| {
        baboon_app::shell::bind(cx);
        cx.set_menus(baboon_app::app_menu::menus());
        // There is no menu bar item to come back from yet: the window closed is the app done.
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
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
                let mut shell = Shell::new(first, selection, Some(store.clone()), window, cx);
                shell.quits = true;
                baboon_app::app_menu::watch_close(window, cx);
                shell.burn.limits_api = Some(baboon_core::claude_limits::API.to_string());
                shell.routines.places = baboon_core::skills::Places::real();
                shell.backup_setup = Some(baboon_app::backup_sheets::Setup {
                    places: baboon_core::backup::Places { home: backup_home.clone(), data: backup_data.clone() },
                    real_machine: true,
                });
                shell.docked.desktop = Some(std::sync::Arc::new(std::sync::Mutex::new(Box::new(baboon_app::docked::Mac))));
                shell.pulse.reader = Some(Box::new(|| Box::new(baboon_core::system::Reader::default())));
                shell.pulse.battery_reader = Some(std::sync::Arc::new(baboon_core::bluetooth::system_profile));
                shell.pulse.awake_driver = Some(Box::new(baboon_core::system::PowerAssertions::default()));
                cx.spawn(async move |this, cx| {
                    while let Some(update) = updates.next().await {
                        let applied = this.update(cx, |shell, cx| {
                            baboon_app::terminal::reconcile(&mut shell.screens, &update.terminals, cx);
                            shell.apply(update.snapshot, cx);
                            shell.show_pages(update.show, cx);
                        });
                        if applied.is_err() {
                            return;
                        }
                    }
                })
                .detach();
                // What runs changes on its own: looked at again every few seconds while the
                // window is the one in use, and published only when the picture differs.
                cx.spawn(async move |this, cx| loop {
                    cx.background_executor().timer(std::time::Duration::from_secs(3)).await;
                    let Ok(active) = this.update_in(cx, |_, window, _| window.is_window_active()) else { return };
                    if active {
                        store.perform(|api| api.refresh_activity(false));
                        if this.update_in(cx, |shell, window, cx| shell.run(baboon_app::Act::Tick, window, cx)).is_err() {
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

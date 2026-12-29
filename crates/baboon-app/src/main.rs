//! Baboon.sh, the app: the engine, its socket for the `baboon` command and agents, and the window.

use baboon_app::{Shell, Snapshot, Store};
use baboon_core::Engine;
use baboon_server::{api::Api, server::Server};
use futures::StreamExt;
use gpui::{point, prelude::*, px, App, TitlebarOptions, WindowOptions};
use std::sync::{Arc, Mutex};

/// A file of the repository this was built from, for a debug build run from its build folder. A
/// release carries what it needs in its bundle, and nothing of where it was built.
#[cfg(debug_assertions)]
fn in_repository(path: &str) -> Option<std::path::PathBuf> {
    Some(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(path))
}

#[cfg(not(debug_assertions))]
fn in_repository(_: &str) -> Option<std::path::PathBuf> {
    None
}

/// A file the app was shipped with: in the bundle's resources on a Mac, in `share/baboon` beside
/// the `bin` the app is in on Linux.
fn shipped(path: &str) -> Option<std::path::PathBuf> {
    let beside = std::env::current_exe().ok()?.parent()?.parent()?.to_path_buf();
    Some(beside.join(if cfg!(target_os = "macos") { "Resources" } else { "share/baboon" }).join(path))
}

/// The picture the menu bar's item is drawn with: the bundle's, or the repository's when the
/// app is run from a build folder.
#[cfg(target_os = "macos")]
fn menu_bar_icon() -> Option<std::path::PathBuf> {
    shipped("MenuBarIcon.png").into_iter().chain(in_repository("resources/MenuBarIcon.png")).find(|path| path.is_file())
}

/// The explorer's icon theme: the bundle's, or the repository's vendored copy when the app is
/// run from a build folder; none when neither is there.
fn file_icons() -> Option<baboon_app::files::FileIcons> {
    shipped("file-icons").into_iter().chain(in_repository("vendor/file-icons")).find_map(|root| baboon_app::files::FileIcons::at(&root))
}

/// The typefaces the Linux build carries (`scripts/fetch-fonts.sh`), under the names GPUI and
/// `terminal::FONT` ask for them by. Without them the text is in whatever the system has.
#[cfg(target_os = "linux")]
fn load_fonts(cx: &App) {
    let folder = shipped("fonts").into_iter().chain(in_repository("vendor/fonts")).find(|path| path.is_dir());
    let files = folder.and_then(|folder| std::fs::read_dir(folder).ok()).into_iter().flatten().flatten().map(|entry| entry.path());
    let fonts =
        files.filter(|path| path.extension().is_some_and(|extension| extension == "ttf")).filter_map(|path| std::fs::read(path).ok());
    if let Err(error) = cx.text_system().add_fonts(fonts.map(std::borrow::Cow::Owned).collect()) {
        eprintln!("Baboon.sh: its fonts could not be loaded: {error}");
    }
}

fn main() {
    // Opened from anywhere, often inside a pod's folder: an app that stayed there would hold
    // the folder, and be one of the things a delete stops.
    let _ = std::env::set_current_dir("/");
    baboon_core::system::raise_open_files();
    let dir = baboon_ipc::data_dir();
    // One copy to a data folder: two would write over each other's state file. A second one
    // (opened from the disk image, say) brings the first forward and goes.
    if let Some(running) = baboon_ipc::pid_serving(&baboon_ipc::socket_path()) {
        if !baboon_core::ax::bring_forward(running) {
            baboon_core::system::alert(
                "Baboon.sh is already running",
                &format!("Process {running} is using its data. Quit that first, then open Baboon.sh again."),
            );
        }
        std::process::exit(0);
    }
    let mut engine = match Engine::open(&dir) {
        Ok(engine) => engine,
        Err(error) => {
            // Opened from the Finder there is no terminal to read this in.
            eprintln!("Baboon.sh: {error}");
            baboon_core::system::alert("Baboon.sh cannot open", &format!("{error}\n\nIts data is in {}.", dir.display()));
            std::process::exit(1);
        }
    };
    // Defaults that changed after they were written into every state file in use are handed
    // over once each, recorded in the file.
    engine.hand_over_theme_default();
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
    // A backup reads these two folders and a restore writes into them.
    let (backup_home, backup_data, arrival_home) = (home.clone(), dir.clone(), home.clone());
    let window_place = dir.join(baboon_app::window_place::FILE);
    #[cfg(target_os = "macos")]
    let signature_seen = dir.join("accessibility-signature.txt");
    let scanner = baboon_core::sessions::Scanner::new(home, Some(dir.join("session-ties.json")));
    let mut api = Api::with_scanner(engine, scanner)
        .with_secrets(Box::new(baboon_core::secrets::Keychain::login(baboon_core::secrets::SERVICE)))
        .with_desktop();
    // With no token pasted in Settings, GitHub's is the `gh` CLI's own sign-in.
    api.github_access.use_cli = true;
    api.launches_commands = true;
    api.window_restarts = true;
    let selection = api.window();
    // An item in the menu bar, unless Settings says not: looked at when the app starts.
    #[cfg(target_os = "macos")]
    let in_menu_bar = api.engine.setting_at(&["showInMenuBar"]).and_then(|value| value.as_bool()).unwrap_or(true);
    let first = Snapshot::of(&api);
    let api = Arc::new(Mutex::new(api));

    // The socket the command line and agents talk to, bound again whenever something else
    // takes its file away. Another Baboon answering on it keeps it; this window still works.
    match Server::keep_serving(&baboon_ipc::socket_path(), Arc::clone(&api), baboon_server::server::DISPLACED_CHECK) {
        Ok(()) => baboon_server::server::start_routine_scheduler(Arc::clone(&api)),
        Err(error) => eprintln!("Baboon.sh: {error}"),
    }

    let (store, mut updates) = Store::start(api);
    // The first scan, off the interface's thread: the window is up before it is done.
    store.perform(|api| {
        api.refresh();
        api.refresh_activity(true);
    });

    gpui_platform::application().with_assets(baboon_app::icons::Assets).run(move |cx: &mut App| {
        #[cfg(target_os = "linux")]
        load_fonts(cx);
        baboon_app::shell::bind(cx);
        cx.set_menus(baboon_app::app_menu::menus());
        // The window's close button hides the app while its item is in the menu bar (see
        // `watch_close`); a window really gone, with none left, is the app done.
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        // The size and place it was left at, on the display it was on.
        let (window_bounds, display_id) = baboon_app::window_place::opening(&window_place, cx);
        let options = WindowOptions {
            window_bounds: Some(window_bounds),
            display_id,
            titlebar: Some(TitlebarOptions {
                title: Some("Baboon.sh".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(14.0), px(14.0))),
            }),
            app_id: Some("sh.baboon.Baboon".into()),
            // On Linux the top bar is the window's own title bar, buttons and all.
            window_decorations: cfg!(target_os = "linux").then_some(gpui::WindowDecorations::Client),
            window_min_size: Some(baboon_app::window_place::SMALLEST),
            ..Default::default()
        };
        let opened = cx.open_window(options, move |window, cx| {
            cx.new(|cx| {
                let mut shell = Shell::new(first, selection, Some(store.clone()), window, cx);
                // Page visibility is the window in use, not only the tab chosen.
                cx.observe_window_activation(window, |shell: &mut Shell, window, cx| {
                    shell.window_activation(window.is_window_active(), cx)
                })
                .detach();
                shell.quits = true;
                shell.motion.runs = true;
                shell.motion.reduce = baboon_core::system::reduce_motion();
                baboon_app::app_menu::watch_close(window, cx);
                baboon_app::window_place::watch(window_place, window, cx);
                shell.burn.limits_api = Some(baboon_core::claude_limits::API.to_string());
                shell.routines.places = baboon_core::skills::Places::real();
                shell.backup_setup = Some(baboon_app::backup_sheets::Setup {
                    places: baboon_core::backup::Places { home: backup_home.clone(), data: backup_data.clone() },
                    real_machine: true,
                });
                shell.sounds = true;
                shell.pulls.auto = true;
                // Notifications belong to an app bundle: a bare binary has no identity to
                // post them under, and asking the system would end the process.
                if let Some(notifier) = baboon_app::notify_native::install() {
                    shell.notifier = notifier;
                }
                shell.file_icons = file_icons();
                shell.grotto.who = baboon_core::system::account_name();
                shell.faces.base = Some("https://github.com".to_string());
                shell.asks_accessibility = baboon_core::platform::DRIVES_WINDOWS;
                // Settings in a window of their own.
                shell.settings_windowed = true;
                shell.sets_menus = true;
                shell.login_item = baboon_app::login_item_native::for_this_app();
                // Reset & Grant Again: macOS forgets what it holds for this identifier (an
                // older build's signature), then System Settings opens for the new grant.
                #[cfg(target_os = "macos")]
                {
                    let bundle = std::env::current_exe().ok().and_then(|exe| baboon_core::update::bundle_of(&exe));
                    if let Some(bundle) = bundle.clone() {
                        // An older build's grant is found by itself too, once for each signature.
                        cx.background_executor()
                            .spawn(async move {
                                let trusted = baboon_core::ax::is_trusted();
                                baboon_core::grant::clear_stale(&bundle, &signature_seen, trusted, baboon_core::grant::forget);
                            })
                            .detach();
                    }
                    shell.accessibility_reset = Some(std::sync::Arc::new(move || {
                        let wait = std::time::Duration::from_secs(20);
                        if let Some(identifier) = bundle.as_deref().and_then(baboon_core::grant::identifier) {
                            baboon_core::grant::forget(&identifier);
                        }
                        // Asked again with the system's own prompt, as a fresh grant is.
                        baboon_core::ax::ask_trust();
                        let settings = "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";
                        let _ = baboon_core::shell::run("/usr/bin/open", &[settings], None, wait);
                    }));
                }
                // The pets' choices are their own each launch, and their clock runs here only.
                let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(7, |since| since.as_nanos() as u64);
                shell.pets = baboon_app::pets::PetsView::new(&shell.snapshot.pets, seed);
                shell.pets.runs = true;
                shell.grotto.native_clipboard = true;
                #[cfg(target_os = "macos")]
                {
                    shell.grotto.drag_out = Some(std::rc::Rc::new(baboon_app::drag_native::begin));
                }
                shell.start_watching(cx);
                shell.arrival.places = baboon_app::arrival::Places::of_this_app(&arrival_home);
                shell.arrival.git = Some(Arc::new(baboon_core::shell::git_installed));
                shell.look_for_git(cx);
                shell.updates.auto = true;
                shell.start_update_checks(cx);
                // The agent CLIs that can write a commit message: a handful of stats, once.
                if let Some(home) = std::env::var_os("HOME") {
                    shell.commit_agents =
                        Some(std::sync::Arc::new(baboon_core::commit_message::Agents::installed_for(std::path::Path::new(&home))));
                }
                #[cfg(target_os = "macos")]
                {
                    shell.dock_icon = Some(std::rc::Rc::new(baboon_app::dock_icon_native::set));
                    shell.wear_icon();
                }
                shell.app_icons.reader = Some(std::sync::Arc::new(baboon_app::app_icon_native::png));
                shell.look_for_opening_apps(cx);
                #[cfg(target_os = "macos")]
                {
                    shell.docked.desktop = Some(std::sync::Arc::new(std::sync::Mutex::new(Box::new(baboon_app::docked::Mac::default()))));
                    // This window ordered against the docked ones, and what the apps do on their own.
                    shell.docked.windowing = Some(std::rc::Rc::new(baboon_app::docked_control::NativeWindowing));
                    shell.docked_listen(baboon_app::docked_control::native_events(), cx);
                }
                shell.pulse.reader = Some(Box::new(|| Box::new(baboon_core::system::Reader::default())));
                if baboon_core::platform::READS_SENSORS {
                    shell.pulse.battery_reader = Some(std::sync::Arc::new(baboon_core::bluetooth::system_profile));
                }
                #[cfg(target_os = "macos")]
                {
                    // Other makers' devices, asked through CoreBluetooth once the user allows it.
                    shell.pulse.central.central = Some(std::rc::Rc::new(baboon_app::pulse_bluetooth::NativeCentral));
                    shell.pulse_bluetooth_listen(baboon_app::pulse_bluetooth::native_news(), cx);
                }
                // The fans' owner: the helper's client and registration, and a reader of its own for
                // automatic cooling's reading (the chip's sensors and the fans, no counters).
                #[cfg(target_os = "macos")]
                {
                    use baboon_core::pulse::{fan_wire, fan_worker, fans};
                    use baboon_core::system::Reading;
                    let control = fans::FanControl::new(
                        Box::new(fan_wire::Client::privileged()),
                        Box::new(fan_wire::SystemService),
                        fans::Availability::NotEnabled,
                    );
                    let mut reader = baboon_core::system::Reader::default();
                    shell.pulse.fan_card.worker = Some(fan_worker::FanWorker::start(
                        control,
                        fan_worker::Senses {
                            uptime: baboon_core::system::uptime,
                            wall: baboon_core::time::now_seconds,
                            under_pressure: baboon_core::system::under_thermal_pressure,
                            sample: Box::new(move || reader.cooling_sample()),
                            open_approval: Some(fan_wire::open_approval),
                        },
                    ));
                }
                // The one thing on the deck that leaves the Mac: a zone's coordinates, for its sky.
                shell.pulse.weather_service =
                    Some(std::sync::Arc::new(std::sync::Mutex::new(Box::new(baboon_core::weather::OpenMeteo::default()))));
                if baboon_core::platform::KEEPS_AWAKE {
                    shell.pulse.awake_driver = Some(Box::new(baboon_core::system::PowerAssertions::default()));
                }
                cx.spawn(async move |this, cx| {
                    while let Some(update) = updates.next().await {
                        let applied = this.update(cx, |shell, cx| {
                            baboon_app::terminal::reconcile(&mut shell.screens, &update.terminals, shell.snapshot.prefs.scrollback, cx);
                            shell.apply(update.snapshot, cx);
                            shell.follow_sessions(update.followed, cx);
                            shell.show_pages(update.show, cx);
                            shell.take_alerts(update.alerts, cx);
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
                    // What the agents are doing is looked at whether or not the window is in
                    // use: one that finishes while the user is elsewhere is the news.
                    // A scan by the clock: its commands queue behind whatever a click asked for.
                    store.perform(|api| baboon_core::shell::as_background(|| api.refresh_activity(false)));
                    // Keep Awake reaches its end, or its limit, with the window in use or not.
                    if this.update(cx, |shell, cx| shell.awake_tick(cx)).is_err() {
                        return;
                    }
                    // An update installed over the socket restarts the app too.
                    if this.update(cx, |shell, cx| shell.restart_into_update(cx)).is_err() {
                        return;
                    }
                    // Reviews asked of the user are found whether or not the window is in use.
                    if this.update(cx, |shell, cx| shell.pulls_tick(cx)).is_err() {
                        return;
                    }
                    // The menu bar's panel, open with the window not in use, keeps its deploys fresh.
                    if this.update(cx, |shell, cx| shell.panel_tick(cx)).is_err() {
                        return;
                    }
                    if active && this.update_in(cx, |shell, window, cx| shell.run(baboon_app::Act::Tick, window, cx)).is_err() {
                        return;
                    }
                })
                .detach();
                shell
            })
        });
        #[cfg(not(target_os = "macos"))]
        cx.spawn(async move |_| {
            if let Err(error) = opened.await {
                eprintln!("Baboon.sh: {error}");
            }
        })
        .detach();
        #[cfg(target_os = "macos")]
        cx.spawn(async move |cx| match opened.await {
            Ok(window) => {
                cx.update(|cx| {
                    let Ok(shell) = window.entity(cx) else { return };
                    if in_menu_bar {
                        baboon_app::menubar_native::install(shell.clone(), window.into(), menu_bar_icon(), cx);
                    }
                    // The setting, changed later, puts the item in or takes it out at once.
                    let main: gpui::AnyWindowHandle = window.into();
                    shell.update(cx, |shell, _| {
                        shell.status_item = Some(std::rc::Rc::new(move |on, shell, cx| {
                            if on {
                                baboon_app::menubar_native::install(shell, main, menu_bar_icon(), cx);
                            } else {
                                baboon_app::menubar_native::uninstall(shell, cx);
                            }
                        }));
                    });
                });
            }
            Err(error) => eprintln!("Baboon.sh: {error}"),
        })
        .detach();
        cx.activate(true);
    });
}

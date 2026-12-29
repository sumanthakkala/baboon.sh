//! What the two systems the app runs on do differently, in one place: which features there are,
//! and how a file, a link or another app is opened. What reads the machine has a module for each
//! system under the name the rest of the app uses (`ax`, `system::native`, `process::native`).

use std::path::Path;
use std::time::Duration;

/// Whether other apps' windows can be shown over a page, and moved, raised and closed.
pub const DRIVES_WINDOWS: bool = cfg!(target_os = "macos");
/// Whether the fans can be set: Apple's controller only.
pub const CONTROLS_FANS: bool = cfg!(target_os = "macos");
/// Whether the page shows what depends on the machine's own parts and drivers: graphics load,
/// temperatures, batteries. On Linux these are there on one computer and not on the next, so
/// none of them is offered: only what every machine has.
pub const READS_SENSORS: bool = cfg!(target_os = "macos");
/// Whether the machine can be kept from sleeping. On Linux each desktop decides about sleep in
/// its own way, so it is not offered.
pub const KEEPS_AWAKE: bool = cfg!(target_os = "macos");
/// Whether the app writes and reads its encrypted backups: they are made with macOS's archiver.
pub const BACKS_UP: bool = cfg!(target_os = "macos");
/// Whether the app replaces its own files with a newer version. On Linux a package manager
/// owns them, and the app says where the new version is.
pub const INSTALLS_UPDATES: bool = cfg!(target_os = "macos");

/// What the machine is called in a sentence.
pub const MACHINE: &str = if cfg!(target_os = "macos") { "Mac" } else { "computer" };
/// Where passwords are kept, by name.
pub const KEYCHAIN: &str = if cfg!(target_os = "macos") { "Keychain" } else { "keyring" };
/// The app that shows folders.
pub const FILE_MANAGER: &str = if cfg!(target_os = "macos") { "Finder" } else { "Files" };

/// Where Cursor is looked for until Settings says otherwise.
pub fn default_editor() -> String {
    #[cfg(target_os = "macos")]
    return "/Applications/Cursor.app".into();
    #[cfg(not(target_os = "macos"))]
    // Cursor, else VS Code, which takes the same arguments.
    ["cursor", "code", "codium"].iter().find_map(|name| crate::shell::find_tool(name)).unwrap_or_else(|| "/usr/bin/cursor".into())
}

/// The command that opens a file, a folder or a link with whatever the user opens it with.
pub fn open_command(target: &str) -> (&'static str, Vec<String>) {
    let program = if cfg!(target_os = "macos") { "/usr/bin/open" } else { "xdg-open" };
    (program, vec![target.to_string()])
}

/// The command that opens a folder or a file in one app.
pub fn open_with_command(app: &str, target: &str) -> (String, Vec<String>) {
    #[cfg(target_os = "macos")]
    return ("/usr/bin/open".into(), vec!["-a".into(), app.into(), target.into()]);
    #[cfg(not(target_os = "macos"))]
    (app.into(), crate::terminals::folder_arguments(app, target).unwrap_or_else(|| vec![target.into()]))
}

/// Opens a file, a folder or a link. Waits for the hand-over, not for the app.
pub fn open(target: &str) -> bool {
    let (program, args) = open_command(target);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    launch(program, &args).unwrap_or(false)
}

/// Shows a file or folder selected in its folder.
pub fn reveal(path: &str) -> bool {
    #[cfg(target_os = "macos")]
    return launch("/usr/bin/open", &["-R", path]).unwrap_or(false);
    #[cfg(not(target_os = "macos"))]
    {
        let uri = format!("array:string:file://{}", uri_path(path));
        let asked = crate::shell::run(
            "dbus-send",
            &[
                "--session",
                "--print-reply",
                "--dest=org.freedesktop.FileManager1",
                "/org/freedesktop/FileManager1",
                "org.freedesktop.FileManager1.ShowItems",
                &uri,
                "string:",
            ],
            None,
            Duration::from_secs(10),
        );
        // No file manager that knows how: the folder it is in, then.
        asked.is_ok_and(|answer| answer.ok()) || open(&Path::new(path).parent().unwrap_or(Path::new("/")).to_string_lossy())
    }
}

/// A path as it is written in a `file://` address. A comma would part `dbus-send`'s list.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn uri_path(path: &str) -> String {
    path.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => (byte as char).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// Runs what opens another app. On a Mac that is `open`, which returns at once. A Linux app's
/// own command can be the app itself and stay for as long as its window does, so it is started
/// on its own, and only one that fails at once is a failure.
pub fn launch(program: &str, args: &[&str]) -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    return crate::shell::run(program, args, None, Duration::from_secs(30)).map(|result| result.ok()).map_err(|error| error.to_string());
    #[cfg(not(target_os = "macos"))]
    {
        use std::os::unix::process::CommandExt;
        let null = std::process::Stdio::null;
        let mut child = std::process::Command::new(program)
            .args(args)
            .env_clear()
            .envs(crate::shell::child_environment())
            .stdin(null())
            .stdout(null())
            .stderr(null())
            .process_group(0)
            .spawn()
            .map_err(|error| format!("{program}: {error}"))?;
        for _ in 0..15 {
            if let Ok(Some(status)) = child.try_wait() {
                return Ok(status.success());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        // Collected when it ends, so no zombie is left behind.
        std::thread::spawn(move || drop(child.wait()));
        Ok(true)
    }
}

/// Puts text on the clipboard, from where there is no window to do it.
pub fn copy(text: &str) {
    copy_as(text, None);
}

/// Puts files on the clipboard as files, to be pasted in a folder or a message.
#[cfg(not(target_os = "macos"))]
pub fn copy_files(files: &[std::path::PathBuf]) {
    let list: String = files.iter().map(|file| format!("file://{}\r\n", uri_path(&file.to_string_lossy()))).collect();
    copy_as(&list, Some("text/uri-list"));
}

fn copy_as(text: &str, kind: Option<&str>) {
    use std::io::Write;
    let tools: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("/usr/bin/pbcopy", &[])]
    } else if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        &[("wl-copy", &[]), ("xclip", &["-selection", "clipboard"])]
    } else {
        &[("xclip", &["-selection", "clipboard"]), ("xsel", &["-ib"])]
    };
    for (program, args) in tools {
        let null = std::process::Stdio::null;
        let typed: Vec<&str> = match (kind, *program) {
            (Some(kind), "wl-copy") => vec!["--type", kind],
            (Some(kind), "xclip") => vec!["-t", kind],
            (Some(_), _) => continue,
            (None, _) => Vec::new(),
        };
        let spawned = std::process::Command::new(program)
            .args(*args)
            .args(typed)
            .stdin(std::process::Stdio::piped())
            .stdout(null())
            .stderr(null())
            .spawn();
        let Ok(mut child) = spawned else { continue };
        if let Some(mut input) = child.stdin.take() {
            let _ = input.write_all(text.as_bytes());
        }
        if child.wait().is_ok_and(|status| status.success()) {
            return;
        }
    }
}

/// Plays a sound file, to its end.
pub fn play(file: &Path) {
    let players: &[&str] = if cfg!(target_os = "macos") { &["/usr/bin/afplay"] } else { &["pw-play", "paplay", "aplay"] };
    // The last of them plays anything it does not know as noise.
    let wave = file.extension().is_some_and(|extension| extension == "wav");
    for player in players.iter().filter(|player| **player != "aplay" || wave) {
        let null = std::process::Stdio::null;
        let played = std::process::Command::new(player).arg(file).stdin(null()).stdout(null()).stderr(null()).status();
        if played.is_ok_and(|status| status.success()) {
            return;
        }
    }
}

/// The program a known app is, by the identifier the state file keeps for it.
#[cfg(not(target_os = "macos"))]
pub fn app_path(identifier: &str) -> Option<String> {
    crate::terminals::program(identifier).and_then(crate::shell::find_tool)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_keeps_only_what_an_address_may_hold() {
        assert_eq!(uri_path("/home/ann/a b,c/é.txt"), "/home/ann/a%20b%2Cc/%C3%A9.txt");
    }

    #[test]
    fn what_cannot_start_or_fails_at_once_is_not_opened() {
        assert!(launch("/no/such/program", &[]).is_err());
        assert_eq!(launch("false", &[]), Ok(false));
        assert_eq!(launch("true", &[]), Ok(true));
    }
}

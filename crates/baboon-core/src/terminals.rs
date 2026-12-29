//! Terminal emulators installed on this Mac, opening a folder in one of them, and handing one a
//! command — the "pop out" of a hosted terminal or a resumable agent session: the same
//! `claude --resume …` the app would host, running in Terminal, iTerm2, Ghostty and the rest.
//!
//! Each terminal has its own way of being handed a command. Those that have none (Warp, Hyper,
//! Tabby) get the folder opened and the command put on the clipboard, and the caller is told so.

use crate::engine::Engine;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TerminalApp {
    pub bundle_id: String,
    pub name: String,
    /// Where the app is installed.
    pub path: String,
    /// Puts each opened folder into a tab of its current window rather than a new window.
    pub opens_as_tabs: bool,
}

/// Bundle ids we know how to open a folder in, best first, and whether opening a folder lands in
/// a tab of the current window (so a pod needs a fresh window first).
#[cfg(target_os = "macos")]
pub const KNOWN: &[(&str, &str, bool)] = &[
    ("com.googlecode.iterm2", "iTerm2", false),
    ("dev.warp.Warp-Stable", "Warp", true),
    ("com.mitchellh.ghostty", "Ghostty", true),
    ("net.kovidgoyal.kitty", "kitty", false),
    ("com.github.wez.wezterm", "WezTerm", false),
    ("org.alacritty", "Alacritty", false),
    ("co.zeit.hyper", "Hyper", true),
    ("org.tabby", "Tabby", true),
    ("com.apple.Terminal", "Terminal", false),
];

/// The terminals of Linux's desktops. Ptyxis and Console are what Ubuntu and GNOME come with now,
/// GNOME Terminal what they came with before.
#[cfg(not(target_os = "macos"))]
pub const KNOWN: &[(&str, &str, bool)] = &[
    ("com.mitchellh.ghostty", "Ghostty", false),
    ("net.kovidgoyal.kitty", "kitty", false),
    ("com.github.wez.wezterm", "WezTerm", false),
    ("org.alacritty", "Alacritty", false),
    ("org.gnome.Ptyxis", "Ptyxis", false),
    ("org.gnome.Terminal", "GNOME Terminal", false),
    ("org.gnome.Console", "Console", false),
    ("org.kde.konsole", "Konsole", false),
    ("org.xfce.terminal", "Xfce Terminal", false),
    ("com.gexperts.Tilix", "Tilix", false),
];

/// The command each of those is started with.
#[cfg(not(target_os = "macos"))]
pub fn program(identifier: &str) -> Option<&'static str> {
    Some(match identifier {
        "com.mitchellh.ghostty" => "ghostty",
        "net.kovidgoyal.kitty" => "kitty",
        "com.github.wez.wezterm" => "wezterm",
        "org.alacritty" => "alacritty",
        "org.gnome.Ptyxis" => "ptyxis",
        "org.gnome.Terminal" => "gnome-terminal",
        "org.gnome.Console" => "kgx",
        "org.kde.konsole" => "konsole",
        "org.xfce.terminal" => "xfce4-terminal",
        "com.gexperts.Tilix" => "tilix",
        _ => return None,
    })
}

/// How the terminal at this path opens a window at `folder`; none for what is no known terminal.
#[cfg(not(target_os = "macos"))]
pub fn folder_arguments(app: &str, folder: &str) -> Option<Vec<String>> {
    let name = Path::new(app).file_name()?.to_string_lossy().into_owned();
    let (identifier, ..) = KNOWN.iter().find(|(identifier, ..)| program(identifier) == Some(name.as_str()))?;
    window_arguments(identifier, folder)
}

/// What starts a terminal's window at `folder`, before any command.
#[cfg(not(target_os = "macos"))]
fn window_arguments(identifier: &str, folder: &str) -> Option<Vec<String>> {
    let args: Vec<String> = match identifier {
        "com.mitchellh.ghostty" => vec![format!("--working-directory={folder}")],
        "net.kovidgoyal.kitty" => vec![format!("--directory={folder}")],
        "com.github.wez.wezterm" => vec!["start".into(), "--cwd".into(), folder.into()],
        "org.alacritty" => vec!["--working-directory".into(), folder.into()],
        "org.gnome.Ptyxis" => vec!["--new-window".into(), format!("--working-directory={folder}")],
        "org.gnome.Terminal" => vec!["--window".into(), format!("--working-directory={folder}")],
        "org.gnome.Console" | "org.xfce.terminal" | "com.gexperts.Tilix" => vec![format!("--working-directory={folder}")],
        "org.kde.konsole" => vec!["--workdir".into(), folder.into()],
        _ => return None,
    };
    Some(args)
}

/// The known terminals `locate` finds, in `KNOWN`'s order.
pub fn look_up(locate: impl Fn(&str) -> Option<String>) -> Vec<TerminalApp> {
    KNOWN
        .iter()
        .filter_map(|(bundle_id, name, opens_as_tabs)| {
            Some(TerminalApp {
                bundle_id: bundle_id.to_string(),
                name: name.to_string(),
                path: locate(bundle_id)?,
                opens_as_tabs: *opens_as_tabs,
            })
        })
        .collect()
}

/// Cached, because this is a LaunchServices lookup per known terminal, and it is asked from
/// places that draw. A newly installed terminal is picked up by `rescan`, which Refresh calls.
static CACHE: Mutex<Option<Vec<TerminalApp>>> = Mutex::new(None);

pub fn installed() -> Vec<TerminalApp> {
    let mut cache = CACHE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    cache.get_or_insert_with(|| look_up(crate::ax::app_path)).clone()
}

/// Looks again for terminals installed since launch.
pub fn rescan() -> Vec<TerminalApp> {
    let found = look_up(crate::ax::app_path);
    *CACHE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(found.clone());
    found
}

/// The terminal a name or bundle id means: the id exactly, or the name whatever its case.
pub fn find<'a>(apps: &'a [TerminalApp], key: &str) -> Option<&'a TerminalApp> {
    apps.iter().find(|app| app.bundle_id == key || app.name.to_lowercase() == key.to_lowercase())
}

/// Opens a new terminal window (or tab) at `path`.
pub fn open(path: &str, app: &TerminalApp) -> bool {
    let (program, args) = crate::platform::open_with_command(&app.path, path);
    crate::platform::launch(&program, &args.iter().map(String::as_str).collect::<Vec<_>>()).unwrap_or(false)
}

// MARK: Handing a terminal a command

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The command is running in a new window.
    Launched,
    /// The folder opened; the command is on the clipboard to paste.
    CopiedCommand,
}

/// How one terminal is handed a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// A `.command` file is what Terminal runs on double-click; opening one needs no Automation
    /// permission and no AppleScript. The file's name stem and its contents.
    CommandFile { stem: String, contents: String },
    /// iTerm2 is told through AppleScript.
    AppleScript(String),
    /// A fresh instance started with these command-line arguments.
    Arguments(Vec<String>),
    /// No way in: the folder is opened and the command copied.
    CopyAndOpen,
}

pub fn shell_quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

#[cfg(target_os = "macos")]
fn apple_script_string(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// How `command` is run at `cwd` in the terminal with this bundle id, leaving an interactive
/// shell behind when it exits.
#[cfg(not(target_os = "macos"))]
pub fn plan(command: &str, cwd: &str, bundle_id: &str, shell: &str) -> Plan {
    let Some(mut args) = window_arguments(bundle_id, cwd) else { return Plan::CopyAndOpen };
    let script = format!("{command}; exec \"{shell}\" -l -i");
    // What parts the window's own options from the command it runs.
    match bundle_id {
        "com.mitchellh.ghostty" | "org.alacritty" | "org.kde.konsole" => args.push("-e".into()),
        "org.xfce.terminal" => args.push("-x".into()),
        // Takes one command line rather than its parts.
        "com.gexperts.Tilix" => {
            args.extend(["-e".into(), format!("{shell} -l -i -c {}", shell_quoted(&script))]);
            return Plan::Arguments(args);
        }
        "net.kovidgoyal.kitty" => {}
        _ => args.push("--".into()),
    }
    args.extend([shell, "-l", "-i", "-c", &script].map(str::to_string));
    Plan::Arguments(args)
}

/// How `command` is run at `cwd` in the terminal with this bundle id, leaving an interactive
/// shell behind when it exits.
#[cfg(target_os = "macos")]
pub fn plan(command: &str, cwd: &str, bundle_id: &str, shell: &str) -> Plan {
    // The command line the terminal runs: the command, then the shell again.
    let script = format!("{command}; exec \"{shell}\" -l -i");
    let run = |before: &[&str]| {
        let mut args: Vec<String> = before.iter().map(|a| a.to_string()).collect();
        args.extend([shell, "-l", "-i", "-c", &script].map(str::to_string));
        Plan::Arguments(args)
    };
    match bundle_id {
        "com.apple.Terminal" => {
            let folder = Path::new(cwd).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            // The folder's name without its last extension, as the file's name begins.
            let stem = match folder.rfind('.') {
                Some(dot) if dot > 0 => folder[..dot].to_string(),
                _ => folder,
            };
            Plan::CommandFile { stem, contents: format!("#!{shell} -l\ncd {} || exit 1\nclear\n{script}\n", shell_quoted(cwd)) }
        }
        "com.googlecode.iterm2" => Plan::AppleScript(format!(
            "tell application \"iTerm2\"\n    set w to (create window with default profile)\n    tell current session of w\n        write text {}\n    end tell\n    activate\nend tell",
            apple_script_string(&format!("cd {} && clear && {script}", shell_quoted(cwd)))
        )),
        "com.mitchellh.ghostty" => run(&[&format!("--working-directory={cwd}"), "-e"]),
        "net.kovidgoyal.kitty" => run(&[&format!("--directory={cwd}")]),
        "com.github.wez.wezterm" => run(&["start", "--cwd", cwd, "--"]),
        "org.alacritty" => run(&["--working-directory", cwd, "-e"]),
        _ => Plan::CopyAndOpen,
    }
}

/// The user's shell, for the command line a terminal is handed.
pub fn user_shell() -> String {
    std::env::var("SHELL")
        .ok()
        .filter(|shell| !shell.is_empty())
        .unwrap_or_else(|| if cfg!(target_os = "macos") { "/bin/zsh" } else { "/bin/bash" }.into())
}

/// Writes the runnable `.command` file of a plan, in the temporary folder.
pub fn write_command_file(stem: &str, contents: &str) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join("baboon-sh-terminals");
    std::fs::create_dir_all(&dir)?;
    let unique = uuid::Uuid::new_v4().simple().to_string();
    let file = dir.join(format!("{stem}-{}.command", unique[..8].to_uppercase()));
    std::fs::write(&file, contents)?;
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755))?;
    Ok(file)
}

fn run(program: &str, args: &[&str]) -> Result<crate::shell::ShellResult, String> {
    crate::shell::run(program, args, None, Duration::from_secs(30)).map_err(|error| error.to_string())
}

/// Runs `command` at `cwd` in `app`. `copy` puts text on the clipboard, for the terminals that
/// cannot be handed a command.
pub fn launch(command: &str, cwd: &str, app: &TerminalApp, copy: impl Fn(&str)) -> Result<Outcome, String> {
    let started = |result: crate::shell::ShellResult, what: &str| {
        if result.ok() {
            Ok(Outcome::Launched)
        } else {
            Err(format!("{what}: {}", result.stderr.trim()))
        }
    };
    match plan(command, cwd, &app.bundle_id, &user_shell()) {
        Plan::CommandFile { stem, contents } => {
            let file = write_command_file(&stem, &contents).map_err(|error| error.to_string())?;
            started(run("/usr/bin/open", &["-a", &app.path, &file.to_string_lossy()])?, &format!("{} did not open the command", app.name))
        }
        Plan::AppleScript(source) => started(run("/usr/bin/osascript", &["-e", &source])?, "iTerm2 did not take the command"),
        #[cfg(not(target_os = "macos"))]
        Plan::Arguments(arguments) => {
            let args: Vec<&str> = arguments.iter().map(String::as_str).collect();
            match crate::platform::launch(&app.path, &args)? {
                true => Ok(Outcome::Launched),
                false => Err(format!("{} did not start", app.name)),
            }
        }
        #[cfg(target_os = "macos")]
        Plan::Arguments(arguments) => {
            // A fresh instance is what these terminals expect their command-line arguments from.
            let mut args = vec!["-n", "-a", app.path.as_str(), "--args"];
            args.extend(arguments.iter().map(String::as_str));
            started(run("/usr/bin/open", &args)?, &format!("{} did not start", app.name))
        }
        Plan::CopyAndOpen => {
            copy(command);
            open(cwd, app);
            Ok(Outcome::CopiedCommand)
        }
    }
}

impl Engine {
    /// The terminal chosen in Settings, when it is still installed.
    pub fn default_terminal(&self, installed: &[TerminalApp]) -> Option<TerminalApp> {
        let chosen = self.state.extra.get("settings")?.get("terminalBundleID")?.as_str()?;
        installed.iter().find(|app| app.bundle_id == chosen).cloned()
    }

    pub fn set_default_terminal(&mut self, app: Option<&TerminalApp>) {
        let settings = self.state.extra.entry("settings".to_string()).or_insert_with(|| serde_json::json!({}));
        let Some(settings) = settings.as_object_mut() else { return };
        let chosen = app.map(|app| serde_json::Value::String(app.bundle_id.clone()));
        if settings.get("terminalBundleID").filter(|v| !v.is_null()) == chosen.as_ref() {
            return;
        }
        match chosen {
            Some(id) => settings.insert("terminalBundleID".into(), id),
            None => settings.remove("terminalBundleID"),
        };
        self.save_quietly();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some(names: &[&str]) -> Vec<TerminalApp> {
        look_up(|id| {
            KNOWN
                .iter()
                .find(|(known, name, _)| *known == id && names.contains(name))
                .map(|(_, name, _)| format!("/Applications/{name}.app"))
        })
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn installed_terminals_are_listed_best_first_and_found_by_name_or_id() {
        let apps = some(&["Terminal", "Ghostty", "iTerm2"]);
        assert_eq!(
            apps.iter().map(|a| (a.name.as_str(), a.opens_as_tabs)).collect::<Vec<_>>(),
            [("iTerm2", false), ("Ghostty", true), ("Terminal", false)]
        );
        assert_eq!(find(&apps, "ghostty").map(|a| a.path.as_str()), Some("/Applications/Ghostty.app"));
        assert_eq!(find(&apps, "com.apple.Terminal").map(|a| a.name.as_str()), Some("Terminal"));
        assert_eq!(find(&apps, "Warp"), None);
        assert!(look_up(|_| None).is_empty());
        // The real lookup answers, and the same again from the cache.
        assert_eq!(installed(), rescan());
        assert!(installed().iter().any(|app| app.bundle_id == "com.apple.Terminal"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn each_terminal_is_handed_a_command_its_own_way() {
        let (command, cwd, shell) = ("claude --resume abc", "/p/it's/api.demo-1", "/bin/zsh");
        let script = "claude --resume abc; exec \"/bin/zsh\" -l -i";
        assert_eq!(
            plan(command, cwd, "com.apple.Terminal", shell),
            Plan::CommandFile {
                stem: "api".into(),
                contents: format!("#!/bin/zsh -l\ncd '/p/it'\\''s/api.demo-1' || exit 1\nclear\n{script}\n")
            }
        );
        let Plan::AppleScript(source) = plan(command, cwd, "com.googlecode.iterm2", shell) else { panic!("iTerm2 takes AppleScript") };
        assert!(
            source.contains("write text \"cd '/p/it'\\\\''s/api.demo-1' && clear && claude --resume abc; exec \\\"/bin/zsh\\\" -l -i\""),
            "{source}"
        );
        let tail = ["/bin/zsh", "-l", "-i", "-c", script];
        let with = |head: &[&str]| Plan::Arguments(head.iter().chain(tail.iter()).map(|a| a.to_string()).collect());
        assert_eq!(plan(command, cwd, "com.mitchellh.ghostty", shell), with(&["--working-directory=/p/it's/api.demo-1", "-e"]));
        assert_eq!(plan(command, cwd, "net.kovidgoyal.kitty", shell), with(&["--directory=/p/it's/api.demo-1"]));
        assert_eq!(plan(command, cwd, "com.github.wez.wezterm", shell), with(&["start", "--cwd", cwd, "--"]));
        assert_eq!(plan(command, cwd, "org.alacritty", shell), with(&["--working-directory", cwd, "-e"]));
        for none in ["dev.warp.Warp-Stable", "co.zeit.hyper", "org.tabby"] {
            assert_eq!(plan(command, cwd, none, shell), Plan::CopyAndOpen);
        }
        assert_eq!(shell_quoted("plain"), "'plain'");

        // The file Terminal is handed can be run.
        use std::os::unix::fs::PermissionsExt;
        let file = write_command_file("api", "#!/bin/zsh -l\n").unwrap();
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("api-") && name.ends_with(".command") && name.len() == "api-12345678.command".len(), "{name}");
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o755);
        std::fs::remove_file(&file).unwrap();
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn each_desktops_terminal_is_started_with_its_own_arguments() {
        let (command, cwd, shell) = ("claude --resume abc", "/p/it's/api.demo-1", "/bin/bash");
        let script = "claude --resume abc; exec \"/bin/bash\" -l -i";
        let tail = ["/bin/bash", "-l", "-i", "-c", script];
        let with = |head: &[&str]| Plan::Arguments(head.iter().chain(tail.iter()).map(|a| a.to_string()).collect());
        let folder = "--working-directory=/p/it's/api.demo-1";
        assert_eq!(plan(command, cwd, "org.gnome.Terminal", shell), with(&["--window", folder, "--"]));
        assert_eq!(plan(command, cwd, "org.gnome.Ptyxis", shell), with(&["--new-window", folder, "--"]));
        assert_eq!(plan(command, cwd, "org.kde.konsole", shell), with(&["--workdir", cwd, "-e"]));
        assert_eq!(plan(command, cwd, "org.xfce.terminal", shell), with(&[folder, "-x"]));
        assert_eq!(plan(command, cwd, "com.mitchellh.ghostty", shell), with(&[folder, "-e"]));
        assert_eq!(plan(command, cwd, "net.kovidgoyal.kitty", shell), with(&["--directory=/p/it's/api.demo-1"]));
        assert_eq!(plan(command, cwd, "co.example.unknown", shell), Plan::CopyAndOpen);
        assert_eq!(folder_arguments("/usr/bin/gnome-terminal", cwd), Some(vec!["--window".to_string(), folder.to_string()]));
        assert_eq!(folder_arguments("/usr/bin/code", cwd), None);
        for (identifier, ..) in KNOWN {
            assert!(program(identifier).is_some() && window_arguments(identifier, "/p").is_some(), "{identifier} can be opened");
        }
    }

    #[test]
    fn the_default_terminal_is_the_one_chosen_while_it_is_installed() {
        let (mut engine, _home) = crate::board::tests::engine("terminals", false);
        let other = if cfg!(target_os = "macos") { "Terminal" } else { "GNOME Terminal" };
        let apps = some(&[other, "Ghostty"]);
        assert_eq!(engine.default_terminal(&apps), None);
        engine.set_default_terminal(find(&apps, "Ghostty"));
        assert_eq!(engine.default_terminal(&apps).map(|a| a.name), Some("Ghostty".into()));
        assert_eq!(engine.default_terminal(&some(&[other])), None, "uninstalled since: no default");
        engine.set_default_terminal(None);
        assert_eq!(engine.default_terminal(&apps), None);
    }
}

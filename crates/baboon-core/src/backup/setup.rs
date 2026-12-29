//! The tools a backup was made with, and — on the Mac restoring it — what is missing and how to
//! get it. Nothing here installs anything by itself: an install asks for a password, takes a
//! licence, or downloads gigabytes, so each fix is a command run in Terminal where it can be
//! seen and answered, and the sheet checks again afterwards.

use super::postgres::{self, Problem, Server};
use super::{bytes_short, Manifest, Places, PostgresInstallKind, PostgresRecord, Section, Tool, Toolchain};
use crate::shell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The command-line tools recorded, by the name they are run as.
pub const TOOL_NAMES: [&str; 11] = ["git", "gh", "brew", "node", "npm", "claude", "codex", "crush", "droid", "psql", "cursor"];

fn run(program: &str, arguments: &[&str], seconds: u64) -> Option<shell::ShellResult> {
    shell::run(program, arguments, None, Duration::from_secs(seconds)).ok()
}

fn lines(program: &str, arguments: &[&str]) -> Vec<String> {
    run(program, arguments, 120)
        .map(|result| result.stdout)
        .unwrap_or_default()
        .lines()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect()
}

/// The names of npm's global packages, or nothing when npm does not answer.
fn npm_globals(npm: &str) -> Option<Vec<String>> {
    let answer = run(npm, &["ls", "-g", "--depth=0", "--json"], 60)?;
    let json: serde_json::Value = serde_json::from_str(&answer.stdout).ok()?;
    Some(json.get("dependencies")?.as_object()?.keys().cloned().collect())
}

/// One of the Git identity's two values, as the configuration under `home` has it.
pub(crate) fn git_identity(key: &str, home: &Path) -> Option<String> {
    let at = format!("HOME={}", home.display());
    let answer = run("/usr/bin/env", &[&at, "git", "config", "--global", key], 10)?;
    let value = answer.stdout.trim().to_string();
    (answer.ok() && !value.is_empty()).then_some(value)
}

/// What this Mac works with, for a backup's manifest.
pub fn capture(apps: Vec<String>, home: &Path) -> Toolchain {
    let mut chain = Toolchain::default();
    for name in TOOL_NAMES {
        let Some(path) = shell::find_executable(name, home) else { continue };
        let path = path.to_string_lossy().into_owned();
        let version = run(&path, &["--version"], 15)
            .and_then(|result| result.stdout.lines().next().map(|line| line.trim().to_string()))
            .unwrap_or_default();
        chain.tools.push(Tool { name: name.to_string(), path, version });
    }
    if let Some(brew) = chain.tool("brew").map(|tool| tool.path.clone()) {
        chain.brew_taps = lines(&brew, &["tap"]);
        chain.brew_formulae = lines(&brew, &["leaves", "--installed-on-request"]);
        chain.brew_casks = lines(&brew, &["list", "--cask", "-1"]);
    }
    if let Some(mut globals) = chain.tool("npm").and_then(|npm| npm_globals(&npm.path)) {
        globals.retain(|name| name != "npm" && name != "corepack");
        globals.sort();
        chain.npm_globals = globals;
    }
    chain.apps = apps;
    chain.git_user_name = git_identity("user.name", home);
    chain.git_user_email = git_identity("user.email", home);
    chain
}

#[cfg(target_os = "macos")]
/// The apps and the Git identity alone: what a test records of a "Mac" without asking the real
/// one for its tools.
#[cfg(test)]
pub(crate) fn capture_identity(apps: Vec<String>, home: &Path) -> Toolchain {
    Toolchain {
        apps,
        git_user_name: git_identity("user.name", home),
        git_user_email: git_identity("user.email", home),
        ..Default::default()
    }
}

// MARK: Checking a Mac against a backup

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    Ok,
    Missing,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub id: String,
    pub title: String,
    pub detail: String,
    pub status: Status,
    pub fix: Option<Fix>,
    /// The parts of the restore that cannot run while this is missing.
    pub blocks: HashSet<Section>,
}

impl Check {
    fn new(id: &str, title: impl Into<String>, detail: impl Into<String>, status: Status, fix: Option<Fix>) -> Check {
        Check { id: id.to_string(), title: title.into(), detail: detail.into(), status, fix, blocks: HashSet::new() }
    }

    fn blocking(mut self, sections: &[Section]) -> Check {
        self.blocks = sections.iter().copied().collect();
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Fix {
    /// A shell command run in Terminal, where a password or a licence can be answered.
    Terminal {
        title: String,
        command: String,
    },
    StartPostgres(PostgresInstallKind, i64),
}

impl Fix {
    fn terminal(title: impl Into<String>, command: impl Into<String>) -> Fix {
        Fix::Terminal { title: title.into(), command: command.into() }
    }

    pub fn title(&self) -> &str {
        match self {
            Fix::Terminal { title, .. } => title,
            Fix::StartPostgres(..) => "Start Postgres",
        }
    }
}

pub const HOMEBREW_INSTALL: &str = r#"/bin/bash -c "$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)""#;
pub const CLAUDE_INSTALL: &str = "curl -fsSL https://claude.ai/install.sh | bash";
const SIGN_IN: &str = "gh auth login && gh auth setup-git";

/// Homebrew's packages the backup's Mac had and this one lacks.
pub fn brew_packages(chain: &Toolchain, formulae: &HashSet<String>, casks: &HashSet<String>, taps: &HashSet<String>) -> Check {
    // `leaves` names a tapped formula in full; `list` names it short.
    let missing_formulae: Vec<&str> = chain
        .brew_formulae
        .iter()
        .filter(|name| !formulae.contains(*name) && !formulae.contains(name.rsplit('/').next().unwrap_or("")))
        .map(String::as_str)
        .collect();
    let missing_casks: Vec<&str> = chain.brew_casks.iter().filter(|name| !casks.contains(*name)).map(String::as_str).collect();
    if missing_formulae.is_empty() && missing_casks.is_empty() {
        return Check::new(
            "brew.packages",
            "Homebrew packages",
            format!("All {} installed", chain.brew_formulae.len() + chain.brew_casks.len()),
            Status::Ok,
            None,
        );
    }
    let mut commands: Vec<String> =
        chain.brew_taps.iter().filter(|tap| !taps.contains(*tap)).map(|tap| format!("brew tap {tap}")).collect();
    if !missing_formulae.is_empty() {
        commands.push(format!("brew install {}", missing_formulae.join(" ")));
    }
    if !missing_casks.is_empty() {
        commands.push(format!("brew install --cask {}", missing_casks.join(" ")));
    }
    let names: Vec<&str> = missing_formulae.iter().chain(&missing_casks).copied().collect();
    let first: Vec<&str> = names.iter().take(8).copied().collect();
    Check::new(
        "brew.packages",
        "Homebrew packages",
        format!("{} missing: {}{}", names.len(), first.join(", "), if names.len() > 8 { "…" } else { "" }),
        Status::Missing,
        Some(Fix::terminal(format!("Install {}", names.len()), commands.join(" ; "))),
    )
}

/// npm's global packages the backup's Mac had and this one lacks.
pub fn npm_packages(chain: &Toolchain, have: &HashSet<String>, npm_here: bool, brew_here: bool) -> Check {
    let missing: Vec<&str> = chain.npm_globals.iter().filter(|name| !have.contains(*name)).map(String::as_str).collect();
    if missing.is_empty() {
        return Check::new("npm", "npm global packages", format!("All {} installed", chain.npm_globals.len()), Status::Ok, None);
    }
    let node = if !npm_here && brew_here { "brew install node && " } else { "" };
    let title = if npm_here { format!("Install {}", missing.len()) } else { "Install Node and them".to_string() };
    Check::new(
        "npm",
        "npm global packages",
        format!("Missing: {}", missing.join(", ")),
        Status::Missing,
        Some(Fix::terminal(title, format!("{node}npm install -g {}", missing.join(" ")))),
    )
}

/// One agent's CLI: here, or where it was and how to get it again.
pub fn agent_tool(recorded: &Tool, here: Option<&str>, npm_here: bool) -> Check {
    let name = recorded.name.as_str();
    let mut fix = None;
    if here.is_none() {
        if name == "claude" && !recorded.path.contains("/node_modules/") && !recorded.path.starts_with("/opt/homebrew") {
            fix = Some(Fix::terminal("Install", CLAUDE_INSTALL));
        } else if recorded.path.starts_with("/opt/homebrew") || recorded.path.starts_with("/usr/local/Cellar") {
            // The Homebrew packages bring it.
        } else if let (true, Some(package)) = (npm_here, npm_package(name)) {
            fix = Some(Fix::terminal("Install", format!("npm install -g {package}")));
        }
    }
    let detail = here.map(|path| format!("At {path}")).unwrap_or_else(|| format!("Was at {} ({})", recorded.path, recorded.version));
    Check::new(&format!("tool.{name}"), name, detail, if here.is_some() { Status::Ok } else { Status::Missing }, fix)
}

/// Room to unpack: the chosen parts are unpacked beside the home folder, then moved in.
pub fn disk(free: i64, manifest: &Manifest, sections: &HashSet<Section>) -> Check {
    let needed = manifest.uncompressed_bytes + manifest.repos.iter().map(|repo| repo.pack_bytes).sum::<i64>() + (1 << 30);
    let mut check = Check::new(
        "disk",
        "Disk space",
        format!("{} free; about {} needed, more for the repositories' history", bytes_short(free), bytes_short(needed)),
        if free >= needed { Status::Ok } else { Status::Missing },
        None,
    );
    if free < needed {
        check.blocks = sections.clone();
    }
    check
}

/// The Postgres a backup's dumps need, against what answered here.
pub fn postgres_check(
    record: &PostgresRecord,
    found: &Result<Server, Problem>,
    app_installed: bool,
    homebrew_tools: bool,
    brew_here: bool,
) -> Check {
    match found {
        Ok(server) if server.major >= record.server_major => Check::new(
            "postgres",
            format!("PostgreSQL {}", server.major),
            format!("Running at {}:{}", server.host, server.port),
            Status::Ok,
            None,
        ),
        Ok(server) => Check::new(
            "postgres",
            format!("PostgreSQL {} or newer", record.server_major),
            format!("This Mac runs {}; the dumps are from {}", server.major, record.server_major),
            Status::Missing,
            postgres_install(record, brew_here),
        )
        .blocking(&[Section::Postgres]),
        Err(problem) => {
            let fix = if app_installed {
                Some(Fix::StartPostgres(PostgresInstallKind::PostgresApp, record.server_major))
            } else if homebrew_tools {
                Some(Fix::StartPostgres(PostgresInstallKind::Homebrew, record.server_major))
            } else {
                postgres_install(record, brew_here)
            };
            Check::new("postgres", format!("PostgreSQL {}", record.server_major), problem.message(), Status::Missing, fix)
                .blocking(&[Section::Postgres])
        }
    }
}

/// The free room on the volume `folder` is on.
pub fn free_space(folder: &Path) -> Option<i64> {
    let path = std::ffi::CString::new(folder.to_string_lossy().as_bytes()).ok()?;
    // SAFETY: the path is a NUL-terminated string and the structure is this call's to fill.
    unsafe {
        let mut info: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(path.as_ptr(), &mut info) == 0).then(|| info.f_bavail as i64 * info.f_frsize as i64)
    }
}

/// What this Mac lacks for `manifest`'s parts in `sections`.
pub fn checks(manifest: &Manifest, sections: &HashSet<Section>, places: &Places) -> Vec<Check> {
    let mut out = Vec::new();
    let chain = &manifest.toolchain;
    let find = |name: &str| shell::find_executable(name, &places.home).map(|path| path.to_string_lossy().into_owned());
    let brew = find("brew");

    let tools = run("/usr/bin/xcode-select", &["-p"], 10).is_some_and(|result| result.ok());
    out.push(
        Check::new(
            "clt",
            "Command Line Tools",
            if tools { "Installed" } else { "Git and the compilers come with them" },
            if tools { Status::Ok } else { Status::Missing },
            (!tools).then(|| Fix::terminal("Install", "xcode-select --install")),
        )
        .blocking(&[Section::Repos]),
    );

    if chain.tool("brew").is_some() || !chain.brew_formulae.is_empty() {
        out.push(Check::new(
            "brew",
            "Homebrew",
            if brew.is_some() { "Installed" } else { "The backup's Mac installed its tools with it" },
            if brew.is_some() { Status::Ok } else { Status::Missing },
            brew.is_none().then(|| Fix::terminal("Install Homebrew", HOMEBREW_INSTALL)),
        ));
        if let Some(brew) = &brew {
            let set = |arguments: &[&str]| lines(brew, arguments).into_iter().collect::<HashSet<String>>();
            out.push(brew_packages(chain, &set(&["list", "--formula", "-1"]), &set(&["list", "--cask", "-1"]), &set(&["tap"])));
        }
    }

    let npm = find("npm");
    if !chain.npm_globals.is_empty() {
        let have: HashSet<String> = npm.as_deref().and_then(npm_globals).unwrap_or_default().into_iter().collect();
        out.push(npm_packages(chain, &have, npm.is_some(), brew.is_some()));
    }

    // The agents' CLIs: what their folders are for.
    for (name, section) in [("claude", Section::Claude), ("codex", Section::Codex), ("crush", Section::Crush), ("droid", Section::Droid)] {
        if let Some(recorded) = chain.tool(name).filter(|_| sections.contains(&section) || sections.contains(&Section::Baboon)) {
            out.push(agent_tool(recorded, find(name).as_deref(), npm.is_some()));
        }
    }

    if sections.contains(&Section::Repos) && !manifest.repos.is_empty() {
        let gh = find("gh");
        if let Some(gh) = &gh {
            let signed_in = run(gh, &["auth", "status"], 20).is_some_and(|result| result.ok());
            out.push(Check::new(
                "gh.auth",
                "GitHub sign-in",
                if signed_in { "Signed in" } else { "Needed to fetch private repositories" },
                if signed_in { Status::Ok } else { Status::Missing },
                (!signed_in).then(|| Fix::terminal("Sign In", SIGN_IN)),
            ));
        }
        // Can git reach the first remote at all: the one check that covers HTTPS and SSH alike.
        if let Some(remote) = manifest.repos.iter().find_map(|repo| repo.remotes.first()) {
            let probe = run("git", &["ls-remote", "--heads", &remote.url], 25);
            let reached = probe.as_ref().is_some_and(|result| result.ok());
            let detail = match (&probe, reached) {
                (_, true) => format!("Fetched from {}", remote.url),
                (Some(result), _) => result.output().lines().last().unwrap_or("No answer").to_string(),
                (None, _) => "No answer".to_string(),
            };
            let fix = match (reached, &gh, &brew) {
                (true, ..) => None,
                (_, Some(_), _) => Some(Fix::terminal("Sign In", SIGN_IN)),
                (_, None, Some(_)) => Some(Fix::terminal("Install gh", format!("brew install gh && {SIGN_IN}"))),
                _ => None,
            };
            out.push(
                Check::new(
                    "git.reach",
                    format!("Git can reach {}", host_of(&remote.url)),
                    detail,
                    if reached { Status::Ok } else { Status::Missing },
                    fix,
                )
                .blocking(&[Section::Repos]),
            );
        }
    }

    if let Some(record) = manifest.postgres.as_ref().filter(|_| sections.contains(&Section::Postgres)) {
        let found = postgres::discover(postgres::DEFAULT_HOST, record.port);
        let app = Path::new("/Applications/Postgres.app").exists();
        let kegs = postgres::tool_directories()
            .iter()
            .any(|tools| tools.major >= record.server_major && tools.kind == PostgresInstallKind::Homebrew);
        out.push(postgres_check(record, &found, app, kegs, brew.is_some()));
    }

    for app in chain.apps.iter().filter(|app| !Path::new("/Applications").join(app).exists()) {
        let fix = known_cask(app).filter(|_| brew.is_some()).map(|cask| Fix::terminal("Install", format!("brew install --cask {cask}")));
        out.push(Check::new(&format!("app.{app}"), app.replace(".app", ""), "Not in Applications", Status::Warning, fix));
    }

    if let Some(free) = free_space(&places.home) {
        out.push(disk(free, manifest, sections));
    }

    let running = running_agents();
    if !running.is_empty() && Section::AGENTS.iter().any(|section| sections.contains(section)) {
        out.push(Check::new(
            "agents.running",
            "Agents running",
            format!("Quit {} first: they would write over what is restored", running.join(", ")),
            Status::Warning,
            None,
        ));
    }
    out
}

pub const KNOWN_CASKS: [(&str, &str); 10] = [
    ("Cursor.app", "cursor"),
    ("Docker.app", "docker"),
    ("ChatGPT.app", "chatgpt"),
    ("Claude.app", "claude"),
    ("Postgres.app", "postgres-unofficial"),
    ("Ghostty.app", "ghostty"),
    ("iTerm.app", "iterm2"),
    ("Warp.app", "warp"),
    ("Visual Studio Code.app", "visual-studio-code"),
    ("Codex.app", "codex"),
];

pub fn known_cask(app: &str) -> Option<&'static str> {
    KNOWN_CASKS.iter().find(|(name, _)| *name == app).map(|(_, cask)| *cask)
}

fn npm_package(tool: &str) -> Option<&'static str> {
    match tool {
        "claude" => Some("@anthropic-ai/claude-code"),
        "codex" => Some("@openai/codex"),
        _ => None,
    }
}

fn postgres_install(record: &PostgresRecord, brew_here: bool) -> Option<Fix> {
    if !brew_here {
        return None;
    }
    Some(match record.install_kind {
        PostgresInstallKind::PostgresApp => {
            Fix::terminal("Install Postgres.app", "brew install --cask postgres-unofficial && open -a Postgres")
        }
        _ => {
            let major = record.server_major;
            Fix::terminal(
                format!("Install PostgreSQL {major}"),
                format!("brew install postgresql@{major} && brew services start postgresql@{major}"),
            )
        }
    })
}

/// The host a remote names: `https://github.com/o/r` and `git@github.com:o/r.git` alike.
pub fn host_of(url: &str) -> String {
    if let Some((_, rest)) = url.split_once("://") {
        let authority = rest.split('/').next().unwrap_or("");
        let host = authority.rsplit('@').next().unwrap_or("").split(':').next().unwrap_or("");
        if !host.is_empty() {
            return host.to_string();
        }
    }
    url.rsplit('@').next().and_then(|rest| rest.split(':').next()).unwrap_or(url).to_string()
}

/// Agent CLIs running as the user, by name.
pub fn running_agents() -> Vec<String> {
    // SAFETY: getuid cannot fail.
    let user = unsafe { libc::getuid() }.to_string();
    ["claude", "codex", "crush", "droid"]
        .iter()
        .filter(|name| run("/usr/bin/pgrep", &["-x", "-U", &user, name], 5).is_some_and(|result| result.ok()))
        .map(|name| name.to_string())
        .collect()
}

// MARK: Fixing

/// What a fix runs in Terminal: the command, and a line that says how it ended.
pub fn terminal_script(command: &str, title: &str) -> String {
    format!(
        "#!/bin/zsh -l\necho \"Baboon setup: {}\"\necho\n{command}\nstatus=$?\necho\nif [ $status -eq 0 ]; then echo \"Done. Go back to Baboon and click Check Again.\"; else echo \"That ended with status $status.\"; fi\n",
        title.replace('"', "'")
    )
}

/// The `.command` file macOS opens in a new Terminal window for a fix; the window opens it.
pub fn write_terminal_command(command: &str, title: &str, folder: &Path) -> Result<PathBuf, String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let file = folder.join(format!("{}.command", title.replace('/', "-")));
    std::fs::write(&file, terminal_script(command, title)).map_err(|e| e.to_string())?;
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    Ok(file)
}

/// Opens a fix's command in Terminal, where it can be seen and answered.
pub fn run_in_terminal(command: &str, title: &str) -> Result<(), String> {
    let file = write_terminal_command(command, title, &std::env::temp_dir().join("Baboon Setup"))?;
    let opened = run("/usr/bin/open", &["-a", "/System/Applications/Utilities/Terminal.app", &file.to_string_lossy()], 20);
    if opened.is_some_and(|result| result.ok()) {
        Ok(())
    } else {
        Err("Terminal could not be opened.".into())
    }
}

pub fn start_postgres(kind: PostgresInstallKind, major: i64, home: &Path) {
    match kind {
        PostgresInstallKind::PostgresApp => drop(run("/usr/bin/open", &["/Applications/Postgres.app"], 20)),
        _ => {
            if let Some(brew) = shell::find_executable("brew", home) {
                let _ = run(&brew.to_string_lossy(), &["services", "start", &format!("postgresql@{major}")], 120);
            }
        }
    }
}

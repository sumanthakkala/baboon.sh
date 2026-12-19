//! Local Postgres: the server, its databases, and the tools to dump and restore them.
//!
//! The tools have to be at least the server's version — `pg_dump` refuses a newer server, and
//! the first `pg_dump` on one Mac's `PATH` was Homebrew's 14 against Postgres.app's 15 — so
//! every install on the Mac is looked through (Postgres.app's versions, Homebrew's kegs, the
//! usual `bin` folders) and the lowest version that is new enough is used. Dumps are `pg_dump
//! -Fc` (compressed, restorable selectively, with owners and grants); roles come first, from
//! `pg_dumpall --globals-only`.

use super::{PostgresDatabase, PostgresInstallKind};
use crate::shell::{self, ShellResult};
use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

pub const DEFAULT_HOST: &str = "localhost";
pub const DEFAULT_PORT: u16 = 5432;

/// A `bin` folder that holds Postgres tools, with the major version it ships.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tools {
    pub path: String,
    pub major: i64,
    pub kind: PostgresInstallKind,
}

/// A Postgres server found on this Mac, with the tools that can dump it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub host: String,
    pub port: u16,
    pub user: Option<String>,
    pub version: String,
    pub major: i64,
    pub install_kind: PostgresInstallKind,
    /// `bin` folder whose `pg_dump`/`pg_restore`/`psql` are at least the server's version.
    pub bin_directory: String,
    pub databases: Vec<PostgresDatabase>,
}

fn names_in(folder: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .map(|items| items.flatten().map(|item| item.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    names.sort();
    names
}

/// The `bin` folders that may hold Postgres tools, each with the major version it ships.
pub fn tool_directories() -> Vec<Tools> {
    let mut found: Vec<Tools> = Vec::new();
    let mut add = |bin: String, kind: PostgresInstallKind| {
        if let Some(major) = major_of_tools(&bin) {
            found.push(Tools { path: bin, major, kind });
        }
    };
    let app = "/Applications/Postgres.app/Contents/Versions";
    for version in names_in(app) {
        add(format!("{app}/{version}/bin"), PostgresInstallKind::PostgresApp);
    }
    for prefix in ["/opt/homebrew/opt", "/usr/local/opt"] {
        for keg in names_in(prefix).into_iter().filter(|keg| keg.starts_with("postgresql") || keg.starts_with("libpq")) {
            add(format!("{prefix}/{keg}/bin"), PostgresInstallKind::Homebrew);
        }
    }
    for bin in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/local/pgsql/bin"] {
        add(bin.to_string(), PostgresInstallKind::Other);
    }
    let mut seen = HashSet::new();
    found.retain(|tools| seen.insert(std::fs::canonicalize(&tools.path).unwrap_or_else(|_| tools.path.clone().into())));
    found
}

/// The major version of the tools in `bin`, read from where `pg_dump` really is without running
/// it (Postgres.app's `Versions/15`, Homebrew's `postgresql@16`).
fn major_of_tools(bin: &str) -> Option<i64> {
    let dump = Path::new(bin).join("pg_dump");
    if !shell::is_executable(&dump) || !shell::is_executable(&Path::new(bin).join("psql")) {
        return None;
    }
    let resolved = std::fs::canonicalize(&dump).unwrap_or(dump);
    major_in(&resolved.to_string_lossy())
}

/// The version a tool's real path names: the last part that begins with a number from 9 to 99.
pub(crate) fn major_in(path: &str) -> Option<i64> {
    path.split('/').rev().find_map(|part| {
        let digits = part.replace("postgresql@", "");
        digits.split('.').next().and_then(|first| first.parse::<i64>().ok()).filter(|major| (9..100).contains(major))
    })
}

/// The tools to use with a server of `major`: the lowest version that is not older.
pub fn tools_for(major: i64) -> Option<Tools> {
    lowest_at_least(&tool_directories(), major)
}

pub(crate) fn lowest_at_least(tools: &[Tools], major: i64) -> Option<Tools> {
    tools.iter().filter(|tools| tools.major >= major).min_by_key(|tools| tools.major).cloned()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    NoTools,
    NotRunning(String),
    ToolsTooOld { server: i64, newest: i64 },
}

impl Problem {
    pub fn message(&self) -> String {
        match self {
            Problem::NoTools => "No Postgres tools (psql, pg_dump) were found on this Mac.".into(),
            Problem::NotRunning(detail) => {
                let first = detail.lines().next().unwrap_or("");
                format!(
                    "No Postgres server answered at {DEFAULT_HOST}:{DEFAULT_PORT}.{}",
                    if first.is_empty() { String::new() } else { format!(" {first}") }
                )
            }
            Problem::ToolsTooOld { server, newest } => {
                format!("The server is PostgreSQL {server}, and the newest pg_dump here is {newest}.")
            }
        }
    }
}

/// The server at `host:port`, with its databases (templates aside), or why there is none.
pub fn discover(host: &str, port: u16) -> Result<Server, Problem> {
    let directories = tool_directories();
    let any = directories.iter().max_by_key(|tools| tools.major).ok_or(Problem::NoTools)?;
    let answer =
        psql(&any.path, host, port, "postgres", "select current_setting('server_version') || '|' || current_setting('server_version_num')")
            .map_err(|error| Problem::NotRunning(error.to_string()))?;
    if !answer.ok() {
        return Err(Problem::NotRunning(answer.output()));
    }
    let version = answer.stdout.trim().to_string();
    let Some((name, number)) = version.split_once('|').and_then(|(name, number)| Some((name, number.parse::<i64>().ok()?))) else {
        return Err(Problem::NotRunning(version));
    };
    let major = number / 10000;
    let tools = lowest_at_least(&directories, major).ok_or(Problem::ToolsTooOld { server: major, newest: any.major })?;
    let list = psql(
        &tools.path,
        host,
        port,
        "postgres",
        "select datname || '|' || pg_get_userbyid(datdba) || '|' || pg_database_size(datname) from pg_database where not datistemplate and datallowconn order by pg_database_size(datname) desc",
    );
    let databases = list
        .map(|list| list.stdout)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split('|').collect();
            (fields.len() == 3).then(|| PostgresDatabase {
                name: fields[0].to_string(),
                owner: (!fields[1].is_empty()).then(|| fields[1].to_string()),
                bytes: fields[2].parse().unwrap_or(0),
                file: None,
            })
        })
        .collect();
    // Which install is serving it: the server's own data directory says.
    let data = psql(&tools.path, host, port, "postgres", "show data_directory").map(|answer| answer.stdout).unwrap_or_default();
    let install_kind = if data.contains("Postgres/var") || data.contains("Postgres.app") {
        PostgresInstallKind::PostgresApp
    } else if data.contains("homebrew") || data.contains("/usr/local/var") {
        PostgresInstallKind::Homebrew
    } else {
        tools.kind
    };
    Ok(Server {
        host: host.to_string(),
        port,
        user: None,
        version: name.to_string(),
        major,
        install_kind,
        bin_directory: tools.path,
        databases,
    })
}

fn run(server: &Server, tool: &str, arguments: &[&str], seconds: u64) -> Result<ShellResult, String> {
    let port = server.port.to_string();
    let mut all = vec!["-h", server.host.as_str(), "-p", port.as_str()];
    all.extend(arguments);
    shell::run(&format!("{}/{tool}", server.bin_directory), &all, None, Duration::from_secs(seconds))
        .map_err(|error| format!("{tool}: {error}"))
}

fn checked(result: ShellResult, command: &str) -> Result<ShellResult, String> {
    if result.ok() {
        Ok(result)
    } else {
        Err(format!("{command}: {}", result.output().trim()))
    }
}

// MARK: Dumping

pub fn dump_globals(server: &Server, file: &Path) -> Result<(), String> {
    let file = file.to_string_lossy();
    let mut result = run(server, "pg_dumpall", &["--globals-only", "-f", &file], 600)?;
    // Reading role passwords needs a superuser; without one the roles still come.
    if !result.ok() {
        result = run(server, "pg_dumpall", &["--globals-only", "-f", &file, "--no-role-passwords"], 600)?;
    }
    checked(result, "pg_dumpall").map(|_| ())
}

pub fn dump(database: &str, server: &Server, file: &Path) -> Result<(), String> {
    let result = run(server, "pg_dump", &["-Fc", "-f", &file.to_string_lossy(), "-d", database], 6 * 3600)?;
    checked(result, &format!("pg_dump {database}")).map(|_| ())
}

// MARK: Restoring

/// Puts the roles back; answers what went wrong, when something did.
pub fn restore_globals(file: &Path, server: &Server) -> Option<String> {
    // A role that already exists is an error per statement and nothing more: carry on.
    let result = run(server, "psql", &["-d", "postgres", "-q", "-f", &file.to_string_lossy()], 600).ok()?;
    let errors: Vec<&str> =
        result.stderr.lines().filter(|line| line.contains("ERROR") && !line.contains("already exists")).take(3).collect();
    (!errors.is_empty()).then(|| errors.join("; "))
}

fn one(server: &Server, sql: &str) -> bool {
    psql(&server.bin_directory, &server.host, server.port, "postgres", sql).is_ok_and(|answer| answer.stdout.trim() == "1")
}

pub fn exists(database: &str, server: &Server) -> bool {
    one(server, &format!("select 1 from pg_database where datname = '{}'", database.replace('\'', "''")))
}

fn role_exists(role: &str, server: &Server) -> bool {
    one(server, &format!("select 1 from pg_roles where rolname = '{}'", role.replace('\'', "''")))
}

/// Creates `name` and restores `file` into it. A dump restores with warnings as often as not
/// (an extension's comment, a role this server lacks); those are returned, not failures.
pub fn restore(file: &Path, name: &str, owner: Option<&str>, replacing: bool, server: &Server) -> Result<Vec<String>, String> {
    if replacing {
        checked(run(server, "dropdb", &["--if-exists", "--force", name], 600)?, &format!("dropdb {name}"))?;
    }
    let mut create = Vec::new();
    if let Some(owner) = owner.filter(|owner| role_exists(owner, server)) {
        create.extend(["-O", owner]);
    }
    create.push(name);
    checked(run(server, "createdb", &create, 600)?, &format!("createdb {name}"))?;
    let restored = run(server, "pg_restore", &["-d", name, "-j", "4", &file.to_string_lossy()], 6 * 3600)?;
    if restored.exit_code != 0 && !restored.stderr.contains("errors ignored on restore") {
        return Err(format!("pg_restore {name}: {}", restored.output().trim()));
    }
    Ok(restored.stderr.lines().filter(|line| line.contains("error") || line.contains("ERROR")).take(3).map(str::to_string).collect())
}

fn psql(bin: &str, host: &str, port: u16, database: &str, sql: &str) -> std::io::Result<ShellResult> {
    let (tool, port) = (format!("{bin}/psql"), port.to_string());
    // Five seconds to connect: a server that is not there must not hold a sheet for a minute.
    shell::run(
        "/usr/bin/env",
        &["PGCONNECT_TIMEOUT=5", &tool, "-h", host, "-p", &port, "-d", database, "-X", "-A", "-t", "-c", sql],
        None,
        Duration::from_secs(60),
    )
}

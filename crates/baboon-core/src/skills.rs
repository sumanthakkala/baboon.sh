//! The skills and commands Claude Code, Codex and Crush would offer on this Mac, found where
//! each CLI looks for them, so a review or a routine can be started with one without anyone
//! typing its name.
//!
//! Read-only: it lists folders and reads the first 16 KiB of each skill file. Nothing is
//! cached here — the owner keeps the last list and a rescan is the user's Rescan button.
//!
//! Where each CLI looks:
//! - Claude Code (each `CLAUDE_CONFIG_DIR` root, then `~/.claude`): `skills/<name>/SKILL.md`
//!   and `commands/**/<name>.md` as `/<name>`; every enabled plugin in
//!   `plugins/installed_plugins.json` (`enabledPlugins` in `settings.json`), its `skills/` and
//!   `commands/` as `/<plugin>:<name>`; and a repository's own `.claude/skills` and
//!   `.claude/commands`.
//! - Codex (`CODEX_HOME`, else `~/.codex`): `skills/**/SKILL.md` and `~/.agents/skills` as
//!   `$<name>`; `prompts/<name>.md` as `/prompts:<name>`; every plugin `config.toml` enables,
//!   from its newest cached version; and a repository's `.codex/skills` and `.agents/skills`.
//!   A skill `config.toml` turns off is left out.
//! - Crush (`$CRUSH_SKILLS_DIR`, else `~/.config/crush/skills`, `~/.config/agents/skills`,
//!   `~/.agents/skills` and `~/.claude/skills`), and a repository's `.agents/skills`,
//!   `.crush/skills`, `.claude/skills` and `.cursor/skills`. Crush has no typed syntax for a
//!   skill, so it is asked for by name, in words.

use crate::process::Provider;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// A skill, command or prompt an agent can be started with: found on disk or written by hand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    /// Provider and invocation, so the same skill found twice is one entry.
    pub id: String,
    pub provider: Provider,
    /// What a person calls it.
    pub name: String,
    /// How the agent is asked for it: `/plugin:skill`, `$skill`, or nothing for a plain prompt.
    pub invocation: String,
    /// Where it was found: "kit plugin", "user skill", "api repository", "custom".
    pub source: String,
    /// The first words of its description.
    pub summary: String,
    /// The agent's first message, with placeholders.
    pub prompt_template: String,
}

impl Skill {
    pub fn custom_id() -> String {
        format!("custom:{}", uuid::Uuid::new_v4().to_string().to_lowercase())
    }

    pub fn is_custom(&self) -> bool {
        self.id.starts_with("custom:")
    }

    /// "full-review-lean · Claude Code"
    pub fn menu_title(&self) -> String {
        format!("{} · {}", self.name, self.provider.title())
    }

    /// As the settings keep it; every key is needed.
    pub fn from_json(value: &Value) -> Option<Skill> {
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
        Some(Skill {
            id: text("id")?,
            provider: Provider::from_raw(&text("provider")?)?,
            name: text("name")?,
            invocation: text("invocation")?,
            source: text("source")?,
            summary: text("summary")?,
            prompt_template: text("promptTemplate")?,
        })
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "provider": self.provider.raw(),
            "name": self.name,
            "invocation": self.invocation,
            "source": self.source,
            "summary": self.summary,
            "promptTemplate": self.prompt_template,
        })
    }
}

/// A first guess at how a skill takes a pull request, from what its description says it
/// accepts. Anything unrecognised gets the link, which every review skill can work from.
pub fn default_template(invocation: &str, description: &str) -> String {
    let d = description.to_lowercase();
    let lead = if invocation.is_empty() { "Review this pull request:" } else { invocation };
    if d.contains("<repo>#<pr>") || d.contains("repo#pr") || d.contains("<repo>#<number>") {
        return format!("{lead} {{repo}}#{{number}}");
    }
    if d.contains("--pr <number>") || d.contains("--pr <n") || d.contains("--pr=<") {
        return format!("{lead} --pr {{number}}");
    }
    format!("{lead} {{url}}")
}

/// Where the catalog looks from: a home folder and an environment, so a test gives its own.
#[derive(Debug, Clone)]
pub struct Places {
    pub home: PathBuf,
    pub environment: HashMap<String, String>,
}

impl Places {
    /// The signed-in user's.
    pub fn real() -> Places {
        Places { home: PathBuf::from(std::env::var("HOME").unwrap_or_default()), environment: std::env::vars().collect() }
    }

    pub fn at(home: impl Into<PathBuf>) -> Places {
        Places { home: home.into(), environment: HashMap::new() }
    }

    fn variable(&self, name: &str) -> Option<&str> {
        self.environment.get(name).map(String::as_str).filter(|v| !v.is_empty())
    }
}

/// Everything the three CLIs would offer, each skill once.
pub fn discover(repositories: &[String], places: &Places) -> Vec<Skill> {
    let mut seen = HashSet::new();
    claude(repositories, places)
        .into_iter()
        .chain(codex(repositories, places))
        .chain(crush(repositories, places))
        .filter(|skill| seen.insert(skill.id.clone()))
        .collect()
}

// MARK: Claude Code

pub fn claude_roots(places: &Places) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(configured) = places.variable("CLAUDE_CONFIG_DIR") {
        roots.extend(configured.split(',').filter(|part| !part.is_empty()).map(|part| PathBuf::from(trim(part))));
    }
    roots.push(places.home.join(".claude"));
    let mut seen = HashSet::new();
    roots.retain(|root| seen.insert(standardized(root)));
    roots
}

fn claude(repositories: &[String], places: &Places) -> Vec<Skill> {
    let mut out = Vec::new();
    let mut both = |base: &Path, namespace: Option<&str>, skills: &str, commands: &str| {
        for file in skill_files(&base.join("skills"), 2) {
            out.push(skill(Provider::ClaudeCode, &file, "/", namespace, skills, false));
        }
        for file in command_files(&base.join("commands"), 2) {
            out.push(skill(Provider::ClaudeCode, &file, "/", namespace, commands, true));
        }
    };
    for root in claude_roots(places) {
        both(&root, None, "user skill", "user command");
        for plugin in claude_plugins(&root, repositories) {
            let source = format!("{} plugin", plugin.name);
            both(&plugin.path, Some(&plugin.name), &source, &source);
        }
    }
    for repo in repositories {
        let source = format!("{} repository", last_component(repo));
        both(&Path::new(repo).join(".claude"), None, &source, &source);
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plugin {
    pub name: String,
    pub path: PathBuf,
}

fn installed_plugins(root: &Path) -> Option<Map<String, Value>> {
    let text = std::fs::read(root.join("plugins/installed_plugins.json")).ok()?;
    let json: Value = serde_json::from_slice(&text).ok()?;
    json.get("plugins")?.as_object().cloned()
}

/// The part of "name@marketplace" before the marketplace.
fn plugin_name(key: &str) -> &str {
    key.split('@').find(|part| !part.is_empty()).unwrap_or(key)
}

/// The installed plugins Claude Code has switched on, each at one install: the user-wide one,
/// else one installed for a repository the app tracks, else the most recently updated.
pub fn claude_plugins(root: &Path, repositories: &[String]) -> Vec<Plugin> {
    let Some(plugins) = installed_plugins(root) else { return Vec::new() };
    let mut off: HashSet<String> = HashSet::new();
    if let Some(enabled) = std::fs::read(root.join("settings.json"))
        .ok()
        .and_then(|data| serde_json::from_slice::<Value>(&data).ok())
        .and_then(|settings| settings.get("enabledPlugins").and_then(Value::as_object).cloned())
    {
        // Anything but a plain `false` is a yes.
        off.extend(enabled.iter().filter(|(_, v)| v.as_bool() == Some(false)).map(|(k, _)| k.clone()));
    }
    let mut keys: Vec<&String> = plugins.keys().collect();
    keys.sort();
    let mut out = Vec::new();
    for key in keys {
        // Absent from `enabledPlugins` is not a no: older installs never wrote the key.
        if off.contains(key) {
            continue;
        }
        let installs: Vec<&Value> = match &plugins[key] {
            Value::Array(list) => list.iter().filter(|v| v.is_object()).collect(),
            one @ Value::Object(_) => vec![one],
            _ => Vec::new(),
        };
        let text = |install: &Value, name: &str| install.get(name).and_then(Value::as_str).map(str::to_string);
        let chosen = installs
            .iter()
            .find(|install| text(install, "scope").as_deref() == Some("user"))
            .or_else(|| {
                installs.iter().find(|install| {
                    text(install, "projectPath")
                        .is_some_and(|p| repositories.iter().any(|repo| *repo == p || repo.starts_with(&format!("{p}/"))))
                })
            })
            .or_else(|| {
                // The first of the latest.
                let mut best: Option<&&Value> = None;
                for install in &installs {
                    let updated = |i: &Value| text(i, "lastUpdated").unwrap_or_default();
                    if best.is_none_or(|b| updated(b) < updated(install)) {
                        best = Some(install);
                    }
                }
                best
            });
        let Some(path) = chosen.and_then(|install| text(install, "installPath")).filter(|p| Path::new(p).exists()) else { continue };
        out.push(Plugin { name: plugin_name(key).to_string(), path: PathBuf::from(path) });
    }
    out
}

/// Whether Claude Code, started in `repository` (a main checkout), would find a plugin's skill
/// (`/plugin:skill`), and if not, why and how to put it right. `None` means it would, or that
/// the invocation is not a plugin's.
///
/// Claude Code keeps an install of a plugin per scope, each at its own version, and in a
/// repository an install made for it (`local` or `project`, keyed by the main checkout's path)
/// wins over the user-wide one. So a skill added to the plugin after that install is listed by
/// the user-wide copy and still unknown in the repository until the repository's copy is
/// updated.
pub fn claude_skill_problem(invocation: &str, repository: &str, places: &Places) -> Option<String> {
    let rest = invocation.strip_prefix('/')?;
    let (plugin, wanted) = rest.split_once(':')?;
    let repo = standardized(Path::new(repository));
    for root in claude_roots(places) {
        let Some(plugins) = installed_plugins(&root) else { continue };
        for (key, value) in &plugins {
            if key.split('@').find(|part| !part.is_empty()) != Some(plugin) {
                continue;
            }
            let installs: Vec<&Value> = value.as_array().map(|list| list.iter().filter(|v| v.is_object()).collect()).unwrap_or_default();
            let text = |install: &Value, name: &str| install.get(name).and_then(Value::as_str).map(str::to_string);
            let for_repo = installs.iter().find(|install| {
                matches!(text(install, "scope").as_deref(), Some("local" | "project"))
                    && text(install, "projectPath").is_some_and(|p| standardized(Path::new(&p)) == repo)
            });
            let Some(install) = for_repo.or_else(|| installs.iter().find(|i| text(i, "scope").as_deref() == Some("user"))) else {
                continue;
            };
            let Some(path) = text(install, "installPath") else { continue };
            if plugin_has(wanted, Path::new(&path)) {
                return None;
            }
            let version = text(install, "version").unwrap_or_else(|| "?".into());
            let Some(scope) = for_repo.and_then(|install| text(install, "scope")) else {
                return Some(format!(
                    "Claude Code's {key} (version {version}) has no {wanted}. Update it with `claude plugin update {key}`."
                ));
            };
            return Some(format!(
                "In {name}, Claude Code loads {key} from its {scope} install for that repository (version {version}), which has no {wanted} — so the session would answer \"Unknown command\". Bring that install up to date, then review again:\n\ncd {folder} && claude plugin update {key} --scope {scope}",
                name = last_component(repository),
                folder = shell_quoted(repository),
            ));
        }
    }
    None
}

/// Whether a plugin folder has a skill or command by this name (a folder name, or a skill's
/// own `name:`).
fn plugin_has(wanted: &str, path: &Path) -> bool {
    path.join(format!("skills/{wanted}/SKILL.md")).exists()
        || command_files(&path.join("commands"), 2).iter().any(|file| stem(file) == wanted)
        || skill_files(&path.join("skills"), 2).iter().any(|file| front_matter_of(file).0.as_deref() == Some(wanted))
}

/// One argument, quoted for a shell.
pub fn shell_quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

// MARK: Crush

/// The folders Crush discovers skills in, in its order.
pub fn crush_skill_roots(places: &Places) -> Vec<PathBuf> {
    if let Some(custom) = places.variable("CRUSH_SKILLS_DIR") {
        return vec![PathBuf::from(custom)];
    }
    let config = places.variable("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| places.home.join(".config"));
    vec![config.join("crush/skills"), config.join("agents/skills"), places.home.join(".agents/skills"), places.home.join(".claude/skills")]
}

fn crush(repositories: &[String], places: &Places) -> Vec<Skill> {
    let mut out = Vec::new();
    for root in crush_skill_roots(places) {
        out.extend(skill_files(&root, 2).iter().map(|file| crush_skill(file, "user skill")));
    }
    for repo in repositories {
        let source = format!("{} repository", last_component(repo));
        for sub in [".agents/skills", ".crush/skills", ".claude/skills", ".cursor/skills"] {
            out.extend(skill_files(&Path::new(repo).join(sub), 2).iter().map(|file| crush_skill(file, &source)));
        }
    }
    out
}

/// A Crush skill, asked for in words: Crush lists every skill it found to the model, which
/// loads the one named.
fn crush_skill(file: &Path, source: &str) -> Skill {
    let (name, description) = front_matter_of(file);
    let name = name.filter(|n| !n.is_empty()).unwrap_or_else(|| folder_name(file));
    let invocation = format!("Use the {name} skill on");
    let description = description.unwrap_or_default();
    Skill {
        id: format!("{}:{name}", Provider::Crush.raw()),
        provider: Provider::Crush,
        name,
        source: source.to_string(),
        summary: description.chars().take(400).collect(),
        prompt_template: default_template(&invocation, &description),
        invocation,
    }
}

// MARK: Codex

pub fn codex_home(places: &Places) -> PathBuf {
    places.variable("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| places.home.join(".codex"))
}

fn codex(repositories: &[String], places: &Places) -> Vec<Skill> {
    let codex_home = codex_home(places);
    let config = std::fs::read(codex_home.join("config.toml")).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let parsed = parse_codex_config(&config);
    let disabled: HashSet<String> = parsed.disabled_skills.iter().map(|p| standardized(Path::new(p))).collect();
    let mut out = Vec::new();
    let take = |files: Vec<PathBuf>, source: &str, out: &mut Vec<Skill>| {
        for file in files.iter().filter(|file| !disabled.contains(&standardized(file))) {
            out.push(skill(Provider::Codex, file, "$", None, source, false));
        }
    };
    take(skill_files(&codex_home.join("skills"), 3), "user skill", &mut out);
    take(skill_files(&places.home.join(".agents/skills"), 2), "user skill", &mut out);
    for file in command_files(&codex_home.join("prompts"), 2) {
        out.push(skill(Provider::Codex, &file, "/prompts:", None, "custom prompt", true));
    }
    let cache = codex_home.join("plugins/cache");
    for key in &parsed.enabled_plugins {
        let parts: Vec<&str> = key.split('@').filter(|part| !part.is_empty()).collect();
        let [name, marketplace] = parts[..] else { continue };
        let Some(version) = newest_child(&cache.join(marketplace).join(name)) else { continue };
        take(skill_files(&version.join("skills"), 2), &format!("{name} plugin"), &mut out);
    }
    for repo in repositories {
        let source = format!("{} repository", last_component(repo));
        for sub in [".codex/skills", ".agents/skills"] {
            take(skill_files(&Path::new(repo).join(sub), 2), &source, &mut out);
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CodexConfig {
    pub enabled_plugins: Vec<String>,
    pub disabled_skills: Vec<String>,
}

/// The two things this reads from Codex's `config.toml`, by line rather than with a TOML
/// parser: `[plugins."name@marketplace"]` tables with `enabled = true`, and
/// `[[skills.config]]` entries with a `path` and `enabled = false`.
pub fn parse_codex_config(text: &str) -> CodexConfig {
    const SKILLS: &str = "[[skills.config]]";
    let mut out = CodexConfig::default();
    let mut table = String::new();
    let mut plugin: Option<String> = None;
    let mut skill_path: Option<String> = None;
    let mut skill_enabled = true;
    let close = |path: &mut Option<String>, enabled: &mut bool, out: &mut CodexConfig| {
        if let Some(path) = path.take().filter(|_| !*enabled) {
            out.disabled_skills.push(path);
        }
        *enabled = true;
    };
    for raw in lines(text) {
        let line = trim(raw);
        if line.starts_with('[') {
            if table == SKILLS {
                close(&mut skill_path, &mut skill_enabled, &mut out);
            }
            table = line.to_string();
            plugin = line
                .strip_prefix("[plugins.\"")
                .and_then(|rest| rest.rfind("\"]").map(|end| rest[..end].to_string()))
                .filter(|_| line.len() >= "[plugins.\"\"]".len());
            continue;
        }
        // Split once, dropping empty pieces.
        let body = line.trim_start_matches('=');
        let Some((key, value)) = body.split_once('=') else { continue };
        if value.is_empty() {
            continue;
        }
        let (key, value) = (trim(key), trim(value));
        if let Some(name) = plugin.as_ref().filter(|_| key == "enabled" && value == "true") {
            out.enabled_plugins.push(name.clone());
        }
        if table == SKILLS {
            if key == "path" {
                skill_path = Some(value.trim_matches(|c| c == '"' || c == '\'').to_string());
            }
            if key == "enabled" {
                skill_enabled = value != "false";
            }
        }
    }
    if table == SKILLS {
        close(&mut skill_path, &mut skill_enabled, &mut out);
    }
    out
}

// MARK: Files

/// A folder's visible children, in name order.
fn children(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<PathBuf> =
        entries.flatten().filter(|entry| !entry.file_name().to_string_lossy().starts_with('.')).map(|entry| entry.path()).collect();
    out.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    out
}

/// `<dir>/<name>/SKILL.md`, looking up to `depth` folders down (Codex nests system skills one
/// level deeper). Hidden folders are left out.
pub fn skill_files(dir: &Path, depth: usize) -> Vec<PathBuf> {
    if depth == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for child in children(dir).into_iter().filter(|child| child.is_dir()) {
        let file = child.join("SKILL.md");
        if file.exists() {
            out.push(file);
        } else {
            out.extend(skill_files(&child, depth - 1));
        }
    }
    out
}

/// `<dir>/**/<name>.md`, two folders deep at most.
pub fn command_files(dir: &Path, depth: usize) -> Vec<PathBuf> {
    if depth == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for child in children(dir) {
        if child.is_dir() {
            out.extend(command_files(&child, depth - 1));
        } else if child.exists() && child.extension().is_some_and(|e| e == "md") {
            out.push(child);
        }
    }
    out
}

fn newest_child(dir: &Path) -> Option<PathBuf> {
    let modified = |path: &Path| std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let mut best: Option<PathBuf> = None;
    for child in children(dir) {
        if best.as_ref().is_none_or(|b| modified(b) < modified(&child)) {
            best = Some(child);
        }
    }
    best
}

fn skill(provider: Provider, file: &Path, prefix: &str, namespace: Option<&str>, source: &str, command: bool) -> Skill {
    let (name, description) = front_matter_of(file);
    // A command is invoked by its file name whatever its front matter calls it.
    let name = if command { stem(file) } else { name.filter(|n| !n.is_empty()).unwrap_or_else(|| folder_name(file)) };
    let spaced = namespace.map(|n| format!("{n}:")).unwrap_or_default();
    let invocation = format!("{prefix}{spaced}{name}");
    let description = description.unwrap_or_default();
    Skill {
        id: format!("{}:{invocation}", provider.raw()),
        provider,
        name: format!("{spaced}{name}"),
        source: source.to_string(),
        summary: description.chars().take(400).collect(),
        prompt_template: default_template(&invocation, &description),
        invocation,
    }
}

/// `name` and `description` from a Markdown file's YAML front matter, read from its first
/// 16 KiB.
pub fn front_matter_of(file: &Path) -> (Option<String>, Option<String>) {
    let Ok(handle) = std::fs::File::open(file) else { return (None, None) };
    let mut data = Vec::new();
    let _ = handle.take(16 * 1024).read_to_end(&mut data);
    front_matter(&String::from_utf8_lossy(&data))
}

/// Folded (`>`) and literal (`|`) descriptions are joined into one line.
pub fn front_matter(text: &str) -> (Option<String>, Option<String>) {
    let lines = lines(text);
    if lines.first().map(|l| trim(l)) != Some("---") {
        return (None, None);
    }
    let (mut name, mut description) = (None, None);
    let mut i = 1;
    while i < lines.len() {
        let line = lines[i];
        if trim(line) == "---" {
            break;
        }
        if let Some(v) = value_of("name", line) {
            name = Some(unquote(v));
        }
        if let Some(v) = value_of("description", line) {
            if matches!(v, ">" | "|" | ">-" | "|-" | "") {
                let mut parts = Vec::new();
                while i + 1 < lines.len() && (lines[i + 1].starts_with(' ') || lines[i + 1].starts_with('\t')) {
                    i += 1;
                    parts.push(trim(lines[i]));
                }
                description = Some(parts.join(" "));
            } else {
                description = Some(unquote(v));
            }
        }
        i += 1;
    }
    (name, description)
}

fn value_of<'a>(key: &str, line: &'a str) -> Option<&'a str> {
    line.strip_prefix(key)?.strip_prefix(':').map(trim)
}

fn unquote(text: &str) -> String {
    let quoted =
        text.chars().count() >= 2 && ((text.starts_with('"') && text.ends_with('"')) || (text.starts_with('\'') && text.ends_with('\'')));
    if !quoted {
        return text.to_string();
    }
    text[1..text.len() - 1].replace("\\\"", "\"")
}

// MARK: Text and paths, as Foundation reads them

/// Lines ended by a bare `\n`: a `\r\n` does not end one.
fn lines(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    for (i, byte) in bytes.iter().enumerate() {
        if *byte == b'\n' && (i == 0 || bytes[i - 1] != b'\r') {
            out.push(&text[start..i]);
            start = i + 1;
        }
    }
    out.push(&text[start..]);
    out
}

/// Spaces and tabs off both ends (Foundation's `.whitespaces`), never line ends.
fn trim(text: &str) -> &str {
    text.trim_matches(|c: char| {
        c == '\t' || (c.is_whitespace() && !matches!(c, '\n' | '\r' | '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}'))
    })
}

/// A path with its `.` and `..` worked out and the kernel's `/private` taken off, without
/// looking at the disk: two spellings of one place compare equal.
pub fn standardized(path: &Path) -> String {
    let mut parts: Vec<String> = Vec::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                parts.pop();
            }
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }
    let joined = if path.is_absolute() { format!("/{}", parts.join("/")) } else { parts.join("/") };
    crate::process::normalized(&joined)
}

fn last_component(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path)
}

fn stem(file: &Path) -> String {
    file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn folder_name(file: &Path) -> String {
    file.parent().and_then(Path::file_name).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Home(PathBuf);

    impl Home {
        fn new(name: &str) -> Home {
            let folder = std::env::temp_dir().join(format!("baboon-skills-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();
            Home(folder)
        }

        fn write(&self, text: &str, to: &str) {
            let path = self.0.join(to);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn path(&self, relative: &str) -> String {
            self.0.join(relative).to_string_lossy().into_owned()
        }

        fn places(&self) -> Places {
            Places::at(&self.0)
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn front_matter_reads_the_name_and_every_shape_of_description() {
        let (name, description) =
            front_matter("---\nname: deep-review\ndescription: \"Reviews a PR. Accepts <repo>#<pr> tokens.\"\n---\n# Body");
        assert_eq!(name.as_deref(), Some("deep-review"));
        assert_eq!(description.as_deref(), Some("Reviews a PR. Accepts <repo>#<pr> tokens."));

        let (_, folded) = front_matter("---\nname: lean\ndescription: >\n  First line\n  second line\nother: x\n---\n");
        assert_eq!(folded.as_deref(), Some("First line second line"));

        assert_eq!(front_matter("# Just a heading\n"), (None, None));
        assert_eq!(front_matter("---\nname: 'it''s'\ndescription: say \\\"hi\\\"\n---").0.as_deref(), Some("it''s"));
        assert_eq!(front_matter("---\r\nname: x\r\n---\r\n"), (None, None), "a CRLF file is one line");
    }

    #[test]
    fn codex_config_gives_the_enabled_plugins_and_the_skills_switched_off() {
        let toml = "model = \"gpt-5\"\n[plugins.\"github@openai-curated\"]\nenabled = true\n\n[plugins.\"slack@openai-curated\"]\nenabled = false\n\n[[skills.config]]\npath = \"/x/skills/off/SKILL.md\"\nenabled = false\n\n[[skills.config]]\npath = \"/x/skills/on/SKILL.md\"\nenabled = true";
        let parsed = parse_codex_config(toml);
        assert_eq!(parsed.enabled_plugins, ["github@openai-curated"]);
        assert_eq!(parsed.disabled_skills, ["/x/skills/off/SKILL.md"]);
        // A last entry with nothing after it still counts.
        assert_eq!(parse_codex_config("[[skills.config]]\nenabled = false\npath = '/y'\n").disabled_skills, ["/y"]);
    }

    /// Everywhere each CLI looks, and the invocation each one takes.
    #[test]
    fn discovery_finds_user_skills_commands_plugins_and_repository_ones() {
        let home = Home::new("discover");
        // Claude Code: a user skill, a user command, an enabled plugin, a disabled one.
        home.write("---\nname: tidy\ndescription: Tidies\n---\n", ".claude/skills/tidy/SKILL.md");
        home.write("---\ndescription: Checks\n---\n", ".claude/commands/check.md");
        home.write("---\nname: hidden\n---\n", ".claude/skills/.hidden/SKILL.md");
        let plugin = home.path(".claude/plugins/cache/team/kit/abc");
        let off = home.path(".claude/plugins/cache/team/off/abc");
        home.write(
            "---\nname: full-review\ndescription: Accepts <repo>#<pr> tokens\n---\n",
            ".claude/plugins/cache/team/kit/abc/skills/full-review/SKILL.md",
        );
        home.write("---\nname: nope\n---\n", ".claude/plugins/cache/team/off/abc/skills/nope/SKILL.md");
        home.write(
            &format!(
                r#"{{"version": 2, "plugins": {{
                  "kit@team": [{{"scope": "user", "installPath": "{plugin}", "lastUpdated": "2026-09-01"}}],
                  "off@team": [{{"scope": "user", "installPath": "{off}"}}]
                }}}}"#
            ),
            ".claude/plugins/installed_plugins.json",
        );
        home.write(r#"{"enabledPlugins": {"kit@team": true, "off@team": false}}"#, ".claude/settings.json");
        // Codex: a user skill, a switched-off one, a prompt, an enabled plugin's skill.
        home.write("---\nname: review\ndescription: Use --pr <number>\n---\n", ".codex/skills/review/SKILL.md");
        home.write("---\nname: quiet\n---\n", ".codex/skills/quiet/SKILL.md");
        home.write("---\nname: nested\n---\n", ".codex/skills/.system/inner/nested/SKILL.md");
        home.write("---\nname: deep\n---\n", ".codex/skills/group/inner/deep/SKILL.md");
        home.write("Review the diff\n", ".codex/prompts/diffcheck.md");
        home.write("---\nname: gh-review\n---\n", ".codex/plugins/cache/curated/github/1.0/skills/gh-review/SKILL.md");
        home.write(
            &format!(
                "[plugins.\"github@curated\"]\nenabled = true\n[[skills.config]]\npath = \"{}\"\nenabled = false\n",
                home.path(".codex/skills/quiet/SKILL.md")
            ),
            ".codex/config.toml",
        );
        // Crush's own folder, and a repository's own.
        home.write("---\nname: polish\ndescription: Polishes\n---\n", ".config/crush/skills/polish/SKILL.md");
        home.write("---\nname: repo-review\n---\n", "work/api/.claude/skills/repo-review/SKILL.md");

        let found = discover(&[home.path("work/api")], &home.places());
        let by_id: HashMap<&str, &Skill> = found.iter().map(|s| (s.id.as_str(), s)).collect();
        assert_eq!(by_id.len(), found.len(), "each skill once");

        assert!(by_id.contains_key("claudeCode:/tidy"));
        assert!(by_id.contains_key("claudeCode:/check"), "a command, by its file name");
        assert!(!by_id.contains_key("claudeCode:/hidden"), "a hidden folder is not looked in");
        let deep = by_id["claudeCode:/kit:full-review"];
        assert_eq!((deep.source.as_str(), deep.name.as_str()), ("kit plugin", "kit:full-review"));
        assert_eq!(deep.prompt_template, "/kit:full-review {repo}#{number}", "a skill that says it takes <repo>#<pr> is given that");
        assert!(!by_id.contains_key("claudeCode:/off:nope"), "a plugin switched off in settings.json is left out");
        assert_eq!(by_id["claudeCode:/repo-review"].source, "api repository");

        assert_eq!(by_id["codex:$review"].prompt_template, "$review --pr {number}");
        assert!(!by_id.contains_key("codex:$quiet"), "a skill config.toml switches off is left out");
        assert!(by_id.contains_key("codex:/prompts:diffcheck"));
        assert_eq!(by_id["codex:$gh-review"].prompt_template, "$gh-review {url}", "anything else is given the link");
        assert!(by_id.contains_key("codex:$deep"), "Codex's skills are looked for one folder deeper");
        assert!(!by_id.contains_key("codex:$nested"));

        let polish = by_id["crush:polish"];
        assert_eq!(polish.invocation, "Use the polish skill on");
        assert_eq!(polish.prompt_template, "Use the polish skill on {url}");
        assert_eq!(by_id["crush:tidy"].source, "user skill", "Crush reads Claude's skills folder too");
        assert_eq!(by_id["crush:repo-review"].source, "api repository");
        assert_eq!(polish.menu_title(), "polish · Crush");
        assert_eq!(Skill::from_json(&polish.to_json()).as_ref(), Some(polish));
    }

    #[test]
    fn the_environment_moves_each_cli_home() {
        let home = Home::new("environment");
        home.write("---\nname: one\n---\n", "claude-a/skills/one/SKILL.md");
        home.write("---\nname: two\n---\n", "codex-b/skills/two/SKILL.md");
        home.write("---\nname: three\n---\n", "crush-c/three/SKILL.md");
        home.write("---\nname: stay\n---\n", ".codex/skills/stay/SKILL.md");
        let mut places = home.places();
        places.environment.insert("CLAUDE_CONFIG_DIR".into(), format!(" {} ,{}", home.path("claude-a"), home.path(".claude")));
        places.environment.insert("CODEX_HOME".into(), home.path("codex-b"));
        places.environment.insert("CRUSH_SKILLS_DIR".into(), home.path("crush-c"));
        assert_eq!(claude_roots(&places).len(), 2, "the same root named twice is one");
        let ids: Vec<String> = discover(&[], &places).into_iter().map(|s| s.id).collect();
        assert_eq!(ids, ["claudeCode:/one", "codex:$two", "crush:three"]);
    }

    /// Claude Code loads a repository's own install of a plugin over the user-wide one, so a
    /// skill newer than that install is unknown there even though the user-wide copy lists it.
    #[test]
    fn a_repositorys_own_stale_install_of_a_plugin_hides_a_newer_skill() {
        let home = Home::new("stale");
        home.write("---\nname: lean\n---\n", ".claude/plugins/cache/team/kit/new/skills/lean/SKILL.md");
        home.write("---\nname: deep\n---\n", ".claude/plugins/cache/team/kit/new/skills/deep/SKILL.md");
        home.write("---\nname: deep\n---\n", ".claude/plugins/cache/team/kit/old/skills/deep/SKILL.md");
        let (repo, other) = (home.path("work/it's api"), home.path("work/web"));
        home.write(
            &format!(
                r#"{{"version": 2, "plugins": {{"kit@team": [
                  {{"scope": "local", "projectPath": "{repo}", "installPath": "{old}", "version": "old"}},
                  {{"scope": "user", "installPath": "{user}", "version": "new"}}
                ]}}}}"#,
                old = home.path(".claude/plugins/cache/team/kit/old"),
                user = home.path(".claude/plugins/cache/team/kit/new"),
            ),
            ".claude/plugins/installed_plugins.json",
        );
        let places = home.places();
        let problem = claude_skill_problem("/kit:lean", &repo, &places).expect("the repository's install has no lean");
        assert!(problem.starts_with("In it's api, Claude Code loads kit@team from its local install for that repository (version old)"));
        assert!(
            problem.ends_with(&format!("cd '{}' && claude plugin update kit@team --scope local", repo.replace('\'', "'\\''"))),
            "{problem}"
        );
        assert_eq!(claude_skill_problem("/kit:deep", &repo, &places), None, "a skill the old install has is fine");
        assert_eq!(claude_skill_problem("/kit:lean", &other, &places), None, "elsewhere the user-wide install is the one loaded");
        assert_eq!(claude_skill_problem("/tidy", &repo, &places), None, "not a plugin's skill: nothing to check");
        assert_eq!(
            claude_skill_problem("/kit:gone", &other, &places).as_deref(),
            Some("Claude Code's kit@team (version new) has no gone. Update it with `claude plugin update kit@team`.")
        );
    }

    #[test]
    fn a_plugin_with_no_user_install_is_taken_from_a_tracked_repository_or_the_latest() {
        let home = Home::new("installs");
        for version in ["a", "b", "c"] {
            home.write("---\nname: s\n---\n", &format!("p/{version}/skills/s-{version}/SKILL.md"));
        }
        let installs = |text: &str| home.write(&format!(r#"{{"plugins": {{"p@m": {text}}}}}"#), ".claude/plugins/installed_plugins.json");
        let chosen =
            |repos: &[String]| claude_plugins(&home.0.join(".claude"), repos).first().map(|p| p.path.to_string_lossy().into_owned());
        installs(&format!(
            r#"[{{"scope": "project", "projectPath": "/w/api", "installPath": "{}", "lastUpdated": "2"}},
                {{"scope": "project", "projectPath": "/w/web", "installPath": "{}", "lastUpdated": "3"}},
                {{"scope": "project", "projectPath": "/w/old", "installPath": "{}", "lastUpdated": "3"}}]"#,
            home.path("p/a"),
            home.path("p/b"),
            home.path("p/c")
        ));
        assert_eq!(chosen(&["/w/api/sub".into()]), Some(home.path("p/a")), "an install for a tracked repository");
        assert_eq!(chosen(&[]), Some(home.path("p/b")), "else the latest, the first of equals");
        installs(&format!(r#"{{"scope": "user", "installPath": "{}"}}"#, home.path("p/c")));
        assert_eq!(chosen(&[]), Some(home.path("p/c")), "an older file's single install");
        installs(r#"[{"scope": "user", "installPath": "/nowhere/at/all"}]"#);
        assert_eq!(chosen(&[]), None, "an install whose folder is gone");
    }

    #[test]
    fn paths_are_compared_by_where_they_lead() {
        assert_eq!(standardized(Path::new("/a/b/../c/./d/")), "/a/c/d");
        assert_eq!(standardized(Path::new("/private/tmp/x")), "/tmp/x");
        assert_eq!(shell_quoted("it's"), "'it'\\''s'");
        assert_eq!(default_template("", "anything"), "Review this pull request: {url}");
        assert_eq!(default_template("/x", "Takes repo#pr"), "/x {repo}#{number}");
        assert_eq!(default_template("/x", "Use --pr=<n>"), "/x --pr {number}");
    }
}

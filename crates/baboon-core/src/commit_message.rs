//! Writes a commit message with whatever coding agent is already installed on this Mac.
//!
//! **Why this is not an API key.** The app asks for no key and holds no model of its own: it
//! runs the CLI the user already signs into (Codex, Claude Code, Droid or Crush), so the message
//! costs what that plan costs and nothing new has to be set up. Nothing happens at all when
//! none of them is installed; the button simply is not there.
//!
//! **Why it does not show up as a session.** A coding agent's sessions are the developer's own
//! record of the work, and a pod's session list is read from the agent's logs, keyed by the
//! directory it ran in. So this never runs in the worktree:
//!
//!   * **Codex** takes `--ephemeral`, which writes no session file at all.
//!   * **Claude Code** and **Droid** write a transcript per working directory, so they are run
//!     in a scratch directory of the app's own (`<app data>/commit-message`). Their transcript
//!     lands under that directory's name, never under a worktree. Silicon Burn still counts
//!     the tokens, which is the honest thing: they were spent.
//!   * **Crush** keeps its sessions in a database in the folder it runs in, so it is run in
//!     the same scratch directory.
//!
//! The diff goes in on standard input and the model is asked for a message. It reads nothing,
//! writes nothing and runs one turn: the CLI is used the way `git` is, not driven as an agent.
//! Every interactive session in this app is still the real thing in a real terminal.

use crate::engine::Engine;
use crate::shell::{self, ShellResult};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The agents this can ask, in the order it prefers them: Codex first because it leaves no
/// session file behind at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool {
    Codex,
    ClaudeCode,
    Droid,
    Crush,
}

impl Tool {
    pub const ALL: [Tool; 4] = [Tool::Codex, Tool::ClaudeCode, Tool::Droid, Tool::Crush];

    pub fn raw(self) -> &'static str {
        match self {
            Tool::Codex => "codex",
            Tool::ClaudeCode => "claudeCode",
            Tool::Droid => "droid",
            Tool::Crush => "crush",
        }
    }

    pub fn from_raw(raw: &str) -> Option<Tool> {
        Tool::ALL.into_iter().find(|tool| tool.raw() == raw)
    }

    pub fn title(self) -> &'static str {
        match self {
            Tool::Codex => "Codex",
            Tool::ClaudeCode => "Claude Code",
            Tool::Droid => "Droid",
            Tool::Crush => "Crush",
        }
    }

    pub fn command(self) -> &'static str {
        match self {
            Tool::Codex => "codex",
            Tool::ClaudeCode => "claude",
            Tool::Droid => "droid",
            Tool::Crush => "crush",
        }
    }

    /// What it leaves behind, said plainly in Settings.
    pub fn trace(self) -> &'static str {
        match self {
            Tool::Codex => "runs with --ephemeral, so no session file is written at all",
            Tool::ClaudeCode | Tool::Droid => "runs in Baboon.sh's own folder, so its transcript is never filed under a worktree",
            Tool::Crush => "runs in Baboon.sh's own folder, so its session is kept in that folder's database, never a worktree's",
        }
    }
}

/// How much of a diff is worth sending. Enough to describe the change properly (a message
/// that says *what* changed needs to have seen it) while still answering in a few seconds.
pub const DIFF_BUDGET: usize = 28_000;

pub const NONE_INSTALLED: &str = "No coding agent is installed on this Mac. Install Codex, Claude Code, Droid or Crush — there is no API key to enter — and the ✦ button appears.";

const SYSTEM_PROMPT: &str = "You write git commit messages: a conventional-commit subject, then bullets describing what the change does. Reply with the message only.";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Request {
    pub repo_name: String,
    pub branch: Option<String>,
    /// The ticket the pod is for, when it has one: the identifier belongs in the subject.
    pub issues: Vec<String>,
    /// `git diff --cached --stat`, or the unstaged equivalent.
    pub stat: String,
    /// The patch itself, already trimmed to `DIFF_BUDGET`.
    pub patch: String,
}

/// Where each CLI is, if it is anywhere: looked up on the usual paths rather than the app's
/// own `PATH`, which a GUI app inherits from `launchd` and which rarely has any of these.
pub struct Agents {
    found: Vec<(Tool, PathBuf)>,
}

impl Agents {
    pub fn installed_for(home: &Path) -> Agents {
        Agents::at(Tool::ALL.into_iter().filter_map(|tool| Some((tool, shell::find_executable(tool.command(), home)?))).collect())
    }

    /// The ones at known places, for a caller that already looked (and for tests, which never
    /// run a real agent).
    pub fn at(found: Vec<(Tool, PathBuf)>) -> Agents {
        let mut ordered: Vec<(Tool, PathBuf)> = Vec::new();
        for tool in Tool::ALL {
            if let Some(entry) = found.iter().find(|(each, _)| *each == tool) {
                ordered.push(entry.clone());
            }
        }
        Agents { found: ordered }
    }

    /// Every agent installed here, preferred order first.
    pub fn installed(&self) -> Vec<Tool> {
        self.found.iter().map(|(tool, _)| *tool).collect()
    }

    pub fn executable(&self, tool: Tool) -> Option<&Path> {
        self.found.iter().find(|(each, _)| *each == tool).map(|(_, path)| path.as_path())
    }

    /// Which agent will actually run. The one chosen in Settings while it is still installed,
    /// else the best of whatever *is* installed: nobody is assumed to have any particular one,
    /// which is the point of supporting four. None means none of them is here, and then the
    /// button is not shown at all rather than failing when pressed.
    pub fn preferred(&self, setting: Option<Tool>) -> Option<Tool> {
        setting.filter(|tool| self.executable(*tool).is_some()).or_else(|| self.installed().first().copied())
    }

    /// The message, from the first agent that can write one.
    ///
    /// Installed is not the same as ready: a CLI can be there and not signed in, or signed out
    /// since yesterday. So a failure falls through to the next agent installed rather than
    /// stopping, and if they all fail the error names every one that was tried and says what
    /// each said, because "Codex could not write a message" on its own tells nobody what to do.
    pub fn generate(
        &self,
        request: &Request,
        setting: Option<Tool>,
        instruction: Option<&str>,
        scratch: &Path,
        timeout: Duration,
    ) -> Result<(String, Tool), String> {
        let mut order = self.installed();
        if order.is_empty() {
            return Err(NONE_INSTALLED.to_string());
        }
        if let Some(index) = self.preferred(setting).and_then(|first| order.iter().position(|tool| *tool == first)) {
            let first = order.remove(index);
            order.insert(0, first);
        }
        let mut failures = Vec::new();
        for tool in order {
            match self.generate_with(request, tool, instruction, scratch, timeout) {
                Ok(message) => return Ok((message, tool)),
                Err(reason) => failures.push(format!("{}: {reason}", tool.title())),
            }
        }
        Err(format!("No agent could write the message.\n{}", failures.join("\n")))
    }

    /// Runs one agent and answers the message it wrote, or the CLI's own words when it fails,
    /// because "Codex is not signed in" is the sort of thing only the CLI can say.
    pub fn generate_with(
        &self,
        request: &Request,
        tool: Tool,
        instruction: Option<&str>,
        scratch: &Path,
        timeout: Duration,
    ) -> Result<String, String> {
        let Some(executable) = self.executable(tool) else { return Err(format!("{} is not installed on this Mac.", tool.title())) };
        std::fs::create_dir_all(scratch).map_err(|error| error.to_string())?;
        let cwd = scratch.to_string_lossy().into_owned();
        let text = prompt(request, instruction);
        let (arguments, input): (Vec<&str>, Option<&str>) = match tool {
            // --ephemeral: no session file. --skip-git-repo-check: the scratch folder is not a
            // repository, deliberately. A read-only sandbox and no user config: it has no work
            // to do but answer, and a config full of MCP servers would only make it slower.
            Tool::Codex => (
                vec![
                    "exec",
                    "--ephemeral",
                    "--skip-git-repo-check",
                    "--sandbox",
                    "read-only",
                    "--color",
                    "never",
                    "--ignore-user-config",
                    "-",
                ],
                Some(&text),
            ),
            // --system-prompt replaces the agent's own preamble with this one job, which is
            // both faster and keeps it from reaching for tools; --strict-mcp-config with no
            // config means no MCP server is started for a one-line answer.
            Tool::ClaudeCode => (
                vec!["-p", "--output-format", "text", "--strict-mcp-config", "--setting-sources", "user", "--system-prompt", SYSTEM_PROMPT],
                Some(&text),
            ),
            Tool::Droid => (vec!["exec", "--output-format", "text", "--cwd", &cwd, &text], None),
            // `run` is Crush's one-prompt mode: the prompt on standard input, the answer on
            // standard output, --quiet for no spinner around it.
            Tool::Crush => (vec!["run", "--quiet"], Some(&text)),
        };
        let result: ShellResult = shell::run_with_input(&executable.to_string_lossy(), &arguments, Some(&cwd), input, timeout)
            .map_err(|error| error.to_string())?;
        let message = clean(&result.stdout);
        if result.ok() && !message.is_empty() {
            return Ok(message);
        }
        let said = [&result.stderr, &result.stdout].into_iter().map(|text| text.trim()).find(|text| !text.is_empty());
        Err(said.map(|text| text.chars().take(400).collect()).unwrap_or_else(|| format!("{} returned nothing.", tool.title())))
    }
}

/// The instruction as it ships: the shape a good commit message has anywhere: a subject
/// somebody can scan in a log, then a body saying what the change does, grouped by what it
/// does rather than by which files it touched. The worked example is there because "be
/// descriptive" means nothing to a model while a sample of the wanted output means everything.
///
/// Settings can replace this with anything. What it cannot replace is the context the app
/// appends below it (the repository, the branch, the ticket, the files and the diff) because a
/// prompt with no change in it can only be answered with a guess.
pub fn standard_instruction(issues: &[String]) -> String {
    instruction_lines(issues).join("\n")
}

fn instruction_lines(issues: &[String]) -> Vec<String> {
    let mut lines: Vec<String> = [
        "You are writing the git commit message for the change below. Describe the change so a",
        "reader who was not here understands what it does and why, without opening the diff.",
        "",
        "Shape:",
        "",
        "    <type>: <subject — imperative, at most 72 characters, no full stop>",
        "",
        "    - <what this part of the change does, and why it matters>",
        "    - <the next part, if there is one>",
        "",
        "Rules:",
        "- `type` is one of feat, fix, refactor, perf, test, docs, chore, build, ci, style — whichever the change actually is.",
        "- The subject is the single most important thing the change does. Imperative mood: \"add\", \"fix\", \"move\", never \"added\" or \"fixes\".",
        "- Then a blank line, then 2 to 6 bullets. One bullet per distinct part of the change, in the order a reader would care about.",
        "- A bullet says the effect and the reason, and names the thing that changed — a view, a function, a setting, a table — when that helps someone find it.",
        "- Group related edits into one bullet. Never list files for their own sake, never say \"updated X\" without saying what about it changed.",
        "- A one-line change needs no bullets: the subject alone is the message.",
        "- No filler: no \"various improvements\", no \"miscellaneous fixes\", no restating the diff line by line, no summary of the summary.",
        "- Plain past-tense-free English, no marketing, no emoji, no attribution or trailers of any kind.",
        "- Reply with the commit message and nothing else: no quotes, no code fences, no preamble, no closing remark.",
    ]
    .iter()
    .map(|line| line.to_string())
    .collect();
    if !issues.is_empty() {
        lines.push(format!("- This work is for {}. Name that identifier in the subject.", issues.join(", ")));
    }
    lines.extend(
        [
            "",
            "Example of the wanted output (for a different change):",
            "",
            "    fix: stop the session poller double-counting cached tokens",
            "",
            "    - cache reads were added to the input total as well as their own, so a long",
            "      conversation reported roughly twice the tokens it had spent",
            "    - the daily rollup now sums the four token kinds once, and the parser keeps",
            "      cache reads apart from fresh input",
            "    - covered by a test that replays a transcript with cache hits",
        ]
        .iter()
        .map(|line| line.to_string()),
    );
    lines
}

/// The whole thing an agent is sent: the instruction (the shipped one, or whatever Settings
/// holds in its place) and then the change itself, which the app always appends.
pub fn prompt(request: &Request, custom: Option<&str>) -> String {
    let mut lines: Vec<String> = Vec::new();
    let trimmed = custom.map(str::trim).unwrap_or("");
    if trimmed.is_empty() {
        lines = instruction_lines(&request.issues);
    } else {
        lines.push(trimmed.to_string());
        // A ticket is context rather than style, so it is said whatever the instruction is.
        if !request.issues.is_empty() {
            lines.push(String::new());
            lines.push(format!("This work is for {}.", request.issues.join(", ")));
        }
    }
    lines.push(String::new());
    lines.push("Now the change itself.".into());
    lines.push(String::new());
    lines.push(format!("Repository: {}", request.repo_name));
    if let Some(branch) = &request.branch {
        lines.push(format!("Branch: {branch}"));
    }
    lines.push(String::new());
    lines.push("Files changed:".into());
    lines.push(if request.stat.is_empty() { "(none reported)".into() } else { request.stat.clone() });
    lines.push(String::new());
    lines.push("Diff:".into());
    lines.push(if request.patch.is_empty() { "(empty)".into() } else { request.patch.clone() });
    lines.join("\n")
}

/// What the model said, as a commit message: fences, quotes and any chatter around it taken
/// off. A model that ignores "reply with the message only" usually wraps it, so unwrapping is
/// cheaper than asking twice.
pub fn clean(raw: &str) -> String {
    let normal = raw.replace("\r\n", "\n");
    let mut lines: Vec<&str> = normal.split('\n').collect();
    let blank = |c: char| c == ' ' || c == '\t';
    let fence = |line: &&str| line.trim_matches(blank).starts_with("```");
    // A fenced block: keep what is inside it.
    if let Some(open) = lines.iter().position(fence) {
        if let Some(length) = lines[open + 1..].iter().position(fence) {
            lines = lines[open + 1..open + 1 + length].to_vec();
        }
    }
    // Anything before a blank-line-separated preamble ("Here is the message:") goes.
    while let Some(first) = lines.first() {
        let line = first.trim_matches(blank);
        if line.is_empty() || (line.ends_with(':') && line.chars().count() < 60 && !line.contains('(')) {
            lines.remove(0);
        } else {
            break;
        }
    }
    // Attribution trailers. A harness configured to sign its commits adds them to anything
    // that looks like a commit message, and this message is the user's, not the agent's:
    // whatever they have set up for their own commits still applies to their own commits.
    let trailers = ["co-authored-by:", "claude-session:", "generated with", "🤖 generated with", "signed-off-by: claude"];
    while let Some(last) = lines.last() {
        let line = last.trim_matches(blank).to_lowercase();
        if line.is_empty() || line.contains("](https://claude.com/claude-code)") || trailers.iter().any(|trailer| line.starts_with(trailer))
        {
            lines.pop();
        } else {
            break;
        }
    }
    let message = lines.join("\n").trim().to_string();
    // A subject in quotes is the other common wrapper.
    for (open, close) in [('"', '"'), ('“', '”'), ('\'', '\'')] {
        if message.starts_with(open) && message.ends_with(close) && message.chars().count() > 2 {
            let inner: String = message.chars().skip(1).take(message.chars().count() - 2).collect();
            return inner.trim().to_string();
        }
    }
    message
}

/// What Settings holds about commit messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Whether the button is offered at all. On unless switched off.
    pub offered: bool,
    /// The agent to ask first; none means the best of what is installed.
    pub tool: Option<Tool>,
    /// The user's instruction in place of the shipped one; empty means the shipped one.
    pub instruction: String,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { offered: true, tool: None, instruction: String::new() }
    }
}

impl Engine {
    pub fn commit_message_settings(&self) -> Settings {
        let settings = self.state.extra.get("settings");
        let read = |key: &str| settings.and_then(|settings| settings.get(key));
        Settings {
            offered: read("commitMessageAI").and_then(Value::as_bool).unwrap_or(true),
            tool: read("commitMessageTool").and_then(Value::as_str).and_then(Tool::from_raw),
            instruction: read("commitMessagePrompt").and_then(Value::as_str).unwrap_or("").to_string(),
        }
    }

    /// The scratch directory the CLIs are run in: empty, ours, and nothing to do with any
    /// repository, which is exactly why a transcript filed under it pollutes nothing.
    pub fn commit_message_scratch(&self) -> PathBuf {
        self.data_dir().join("commit-message")
    }

    /// The agent that would write a message here, when the button is offered and one is installed.
    pub fn commit_message_tool(&self, agents: &Agents) -> Option<Tool> {
        let settings = self.commit_message_settings();
        if !settings.offered {
            return None;
        }
        agents.preferred(settings.tool)
    }

    /// Asks whichever coding agent is installed to write the commit message for what a commit
    /// in this worktree would take: the staged change when there is one, else everything.
    pub fn write_commit_message(
        &self,
        worktree_path: &str,
        staged: bool,
        repo_name: &str,
        branch: Option<&str>,
        issues: &[String],
        agents: &Agents,
    ) -> Result<(String, Tool), String> {
        if self.commit_message_tool(agents).is_none() {
            return Err(NONE_INSTALLED.to_string());
        }
        let settings = self.commit_message_settings();
        let (stat, patch) = crate::changes::commit_preview(worktree_path, staged, DIFF_BUDGET);
        let request =
            Request { repo_name: repo_name.to_string(), branch: branch.map(str::to_string), issues: issues.to_vec(), stat, patch };
        agents.generate(&request, settings.tool, Some(&settings.instruction), &self.commit_message_scratch(), Duration::from_secs(90))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn clean_takes_off_what_a_model_wraps_a_message_in() {
        assert_eq!(clean("```\nfix: keep the draft\n\n- one\n```\n"), "fix: keep the draft\n\n- one", "a fenced block");
        assert_eq!(
            clean("Here is the commit message:\n\nfeat: add the thing\n\n- does it"),
            "feat: add the thing\n\n- does it",
            "a preamble goes, the body stays"
        );
        assert_eq!(clean("\"feat: commit from the Changes view\""), "feat: commit from the Changes view");
        assert_eq!(clean("“feat: curly”"), "feat: curly");
        let message = "feat: commit from the Changes view";
        assert_eq!(clean(message), message);
        assert_eq!(clean(&format!("\n\n{message}\r\n\n")), message);
        assert_eq!(
            clean("fix(parser): handle (this):\n\nbody"),
            "fix(parser): handle (this):\n\nbody",
            "a subject that ends in a colon after a bracket is no preamble"
        );
        assert_eq!(clean(""), "");
    }

    #[test]
    fn clean_strips_attribution_trailers_and_nothing_else() {
        let raw = "feat: commit from the Changes view\n\nLets a commit be written and made without leaving the app.\n\nCo-Authored-By: Claude Opus 5 <noreply@anthropic.com>\nClaude-Session: https://example.com/session_x\n";
        assert_eq!(clean(raw), "feat: commit from the Changes view\n\nLets a commit be written and made without leaving the app.");
        assert_eq!(
            clean("fix: keep the draft when a commit fails\n\n🤖 Generated with [Claude Code](https://claude.com/claude-code)\n"),
            "fix: keep the draft when a commit fails"
        );
        let prose = "docs: explain how co-authored-by trailers are added";
        assert_eq!(clean(prose), prose, "only a trailer line goes, not a subject about one");
    }

    fn request(issues: &[&str]) -> Request {
        Request {
            repo_name: "api".into(),
            branch: Some("someone/demo-1".into()),
            issues: issues.iter().map(|id| id.to_string()).collect(),
            stat: " one.swift | 2 +-".into(),
            patch: "@@ -1 +1 @@\n-a\n+b".into(),
        }
    }

    #[test]
    fn the_prompt_carries_what_a_good_subject_needs() {
        let text = prompt(&request(&["DEMO-1"]), None);
        for wanted in [
            "DEMO-1",
            "Branch: someone/demo-1",
            "Repository: api",
            "@@ -1 +1 @@",
            "at most 72 characters",
            "2 to 6 bullets",
            "feat, fix, refactor",
            "Example of the wanted output",
            "no attribution or trailers",
            "Name that identifier in the subject",
        ] {
            assert!(text.contains(wanted), "{wanted}");
        }
        // The prompt is yours to change; the change itself is not yours to remove.
        let custom = prompt(&request(&["DEMO-9"]), Some("Write it in haiku."));
        assert!(custom.starts_with("Write it in haiku.\n\nThis work is for DEMO-9.\n\nNow the change itself."));
        assert!(!custom.contains("2 to 6 bullets") && custom.contains("@@ -1 +1 @@") && custom.contains("Repository: api"));
        // Empty, or nothing but spaces, means the instruction the app ships.
        let bare = Request { repo_name: "api".into(), ..Request::default() };
        for instruction in [None, Some(""), Some("   \n  ")] {
            let text = prompt(&bare, instruction);
            assert!(text.contains("2 to 6 bullets") && !text.contains("Branch:"));
            assert!(text.ends_with("Files changed:\n(none reported)\n\nDiff:\n(empty)"));
        }
        // What Settings shows as the default is the same text the app sends.
        let shown = standard_instruction(&[]);
        assert!(shown.contains("at most 72 characters") && shown.contains("Example of the wanted output"));
        assert!(!shown.contains("Repository:") && !shown.contains("Diff:"), "the context is appended, not part of the instruction");
        assert!(prompt(&bare, None).starts_with(&shown));
        assert!((20_000..=60_000).contains(&DIFF_BUDGET), "enough to describe a change, still one quick answer");
    }

    /// A stand-in for an agent's CLI: a script that writes down how it was run and answers.
    /// A test never runs a real one.
    fn stand_in(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        let script = format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{0}.args\"\npwd > \"{0}.cwd\"\n{body}\n", path.display());
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn folder(label: &str) -> PathBuf {
        let dir = PathBuf::from(crate::canonical_path(&std::env::temp_dir().to_string_lossy()))
            .join(format!("baboon-commit-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn each_agent_is_run_once_outside_every_worktree() {
        let dir = folder("run");
        let scratch = dir.join("data/commit-message");
        let answer = "cat > \"$0.stdin\"; echo '```'; echo 'feat: add it'; echo '```'";
        let agents = Agents::at(vec![
            (Tool::Crush, stand_in(&dir, "crush", answer)),
            (Tool::Droid, stand_in(&dir, "droid", "echo 'feat: from droid'")),
            (Tool::ClaudeCode, stand_in(&dir, "claude", answer)),
            (Tool::Codex, stand_in(&dir, "codex", answer)),
        ]);
        assert_eq!(agents.installed(), Tool::ALL, "preferred order, however they were found");
        let wait = Duration::from_secs(20);
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();

        for (tool, name) in [(Tool::Codex, "codex"), (Tool::ClaudeCode, "claude"), (Tool::Crush, "crush")] {
            assert_eq!(agents.generate_with(&request(&[]), tool, None, &scratch, wait).unwrap(), "feat: add it", "{name}");
            assert_eq!(read(&format!("{name}.stdin")), prompt(&request(&[]), None), "{name}: the change goes in on standard input");
            assert_eq!(read(&format!("{name}.cwd")).trim(), scratch.to_string_lossy(), "{name} runs in the app's own folder");
        }
        assert_eq!(
            read("codex.args"),
            "exec\n--ephemeral\n--skip-git-repo-check\n--sandbox\nread-only\n--color\nnever\n--ignore-user-config\n-\n"
        );
        assert!(read("claude.args").starts_with(
            "-p\n--output-format\ntext\n--strict-mcp-config\n--setting-sources\nuser\n--system-prompt\nYou write git commit messages"
        ));
        assert_eq!(read("crush.args"), "run\n--quiet\n");
        assert_eq!(agents.generate_with(&request(&[]), Tool::Droid, None, &scratch, wait).unwrap(), "feat: from droid");
        let droid = read("droid.args");
        assert!(
            droid
                .starts_with(&format!("exec\n--output-format\ntext\n--cwd\n{}\nYou are writing the git commit message", scratch.display())),
            "{droid}"
        );
        assert!(!scratch.to_string_lossy().contains(".worktrees"));

        // The one chosen in Settings goes first; without a choice, the first installed.
        assert_eq!(
            agents.generate(&request(&[]), Some(Tool::Droid), None, &scratch, wait).unwrap(),
            ("feat: from droid".into(), Tool::Droid)
        );
        assert_eq!(agents.generate(&request(&[]), None, None, &scratch, wait).unwrap().1, Tool::Codex);
        assert_eq!((agents.preferred(Some(Tool::Crush)), agents.preferred(None)), (Some(Tool::Crush), Some(Tool::Codex)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failure_falls_through_to_the_next_agent_and_all_failing_says_why() {
        let dir = folder("fall");
        let scratch = dir.join("scratch");
        let signed_out = stand_in(&dir, "codex", "echo 'Not signed in. Run codex login.' >&2; exit 1");
        let silent = stand_in(&dir, "claude", "cat > /dev/null");
        let works = stand_in(&dir, "crush", "cat > /dev/null; echo 'fix: it'");
        let wait = Duration::from_secs(20);

        let agents = Agents::at(vec![(Tool::Codex, signed_out.clone()), (Tool::ClaudeCode, silent.clone()), (Tool::Crush, works)]);
        assert_eq!(
            agents.generate(&request(&[]), None, None, &scratch, wait).unwrap(),
            ("fix: it".into(), Tool::Crush),
            "installed is not the same as ready"
        );
        // A choice that is not installed is not a reason to fail.
        assert_eq!(agents.preferred(Some(Tool::Droid)), Some(Tool::Codex));
        assert_eq!(
            agents.generate_with(&request(&[]), Tool::Droid, None, &scratch, wait).unwrap_err(),
            "Droid is not installed on this Mac."
        );

        let broken = Agents::at(vec![(Tool::Codex, signed_out), (Tool::ClaudeCode, silent)]);
        assert_eq!(
            broken.generate(&request(&[]), Some(Tool::ClaudeCode), None, &scratch, wait).unwrap_err(),
            "No agent could write the message.\nClaude Code: Claude Code returned nothing.\nCodex: Not signed in. Run codex login."
        );
        assert_eq!(Agents::at(Vec::new()).generate(&request(&[]), None, None, &scratch, wait).unwrap_err(), NONE_INSTALLED);

        // One that never answers is given up on, and its words are bounded.
        let hangs = Agents::at(vec![(Tool::Crush, stand_in(&dir, "slow", "printf 'x%.0s' $(seq 1 900); exec sleep 30"))]);
        let said = hangs.generate_with(&request(&[]), Tool::Crush, None, &scratch, Duration::from_millis(600)).unwrap_err();
        assert_eq!(said.chars().count(), 400);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_engine_writes_a_message_for_what_a_commit_would_take() {
        let (mut engine, _home) = crate::board::tests::engine("commitmsg", false);
        assert_eq!(engine.commit_message_settings(), Settings { offered: true, tool: None, instruction: String::new() });
        let scratch = engine.commit_message_scratch();
        assert!(scratch.ends_with("commit-message") && scratch.starts_with(engine.data_dir()), "the scratch directory is the app's own");

        let dir = folder("engine");
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let at = repo.to_string_lossy().into_owned();
        for arguments in [vec!["init", "-q", "-b", "main"], vec!["config", "user.email", "t@example.com"], vec!["config", "user.name", "T"]]
        {
            shell::git(&arguments, &at, 30).unwrap();
        }
        std::fs::write(repo.join("one.txt"), "a\n").unwrap();
        crate::changes::commit("first", &at, true).unwrap();
        std::fs::write(repo.join("one.txt"), "b\n").unwrap();
        std::fs::write(repo.join("two.txt"), "staged\n").unwrap();
        shell::git(&["add", "two.txt"], &at, 30).unwrap();

        let agents = Agents::at(vec![(Tool::Crush, stand_in(&dir, "crush", "cat > \"$0.stdin\"; echo 'feat: DEMO-7 add two'"))]);
        assert_eq!(engine.commit_message_tool(&agents), Some(Tool::Crush));
        let issues = ["DEMO-7".to_string()];
        let written = engine.write_commit_message(&at, true, "api", Some("main"), &issues, &agents).unwrap();
        assert_eq!(written, ("feat: DEMO-7 add two".into(), Tool::Crush));
        let sent = std::fs::read_to_string(dir.join("crush.stdin")).unwrap();
        assert!(
            sent.contains("two.txt") && sent.contains("+staged") && !sent.contains("one.txt"),
            "only what is staged, when something is"
        );
        assert!(sent.contains("Repository: api\nBranch: main") && sent.contains("This work is for DEMO-7. Name that identifier"));
        engine.write_commit_message(&at, false, "api", None, &[], &agents).unwrap();
        assert!(std::fs::read_to_string(dir.join("crush.stdin")).unwrap().contains("one.txt"), "else the whole working tree");
        assert!(scratch.is_dir());
        assert!(shell::git(&["status", "--porcelain"], &at, 30).unwrap().stdout.contains("two.txt"), "nothing was committed or changed");

        // The user's instruction and choice, and switching the offer off.
        let settings = engine.state.extra.entry("settings".to_string()).or_insert_with(|| serde_json::json!({}));
        settings["commitMessagePrompt"] = "Write it in haiku.".into();
        settings["commitMessageTool"] = "droid".into();
        assert_eq!(engine.commit_message_settings().tool, Some(Tool::Droid));
        engine.write_commit_message(&at, true, "api", None, &[], &agents).unwrap();
        assert!(std::fs::read_to_string(dir.join("crush.stdin")).unwrap().starts_with("Write it in haiku.\n\nNow the change itself."));
        assert_eq!(engine.write_commit_message(&at, true, "api", None, &[], &Agents::at(Vec::new())).unwrap_err(), NONE_INSTALLED);
        engine.state.extra.get_mut("settings").unwrap()["commitMessageAI"] = false.into();
        assert_eq!(engine.commit_message_tool(&agents), None, "switched off, the button is not there");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

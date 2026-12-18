//! The worktrees an agent made for itself.
//!
//! When an agent working in one worktree needs a clean branch for something else, it runs
//! `git worktree add …` from where it is. That command is in the session's log as a tool call,
//! and it is the only evidence used here: a path that merely *appears* in a session (a `cd`, a
//! grep, the user's own prompt, the agent's notes, a diff) is not a claim to have created it.
//!
//! So this reads shell, not text. A command is split into statements and words the way a shell
//! would, and only a statement that really is `git … worktree add <path>` counts — which rules
//! out the same words inside a quoted grep pattern, a heredoc body, a commit message or a
//! `echo`. The path is usually a variable set earlier in the same command, so assignments are
//! followed.

use crate::crush;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const NEEDLE: &str = "worktree add";

/// The folder names created by the tool calls of one log record. Empty for anything that is
/// not a tool call's command.
pub fn folders_in_record(data: &[u8]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if !contains(data, NEEDLE.as_bytes()) {
        return out;
    }
    let Ok(record) = serde_json::from_slice::<Value>(data) else { return out };
    for command in commands(&record) {
        if command.contains(NEEDLE) {
            out.extend(folders_in_command(&command));
        }
    }
    out
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|window| window == needle)
}

/// The commands a session ran through a Crush `bash` tool call that created a worktree.
pub fn folders_in_crush_session(database: &Path, session_id: &str) -> Option<BTreeSet<String>> {
    let commands = crush::commands(database, session_id, NEEDLE)?;
    Some(commands.iter().flat_map(|command| folders_in_command(command)).collect())
}

/// The shell commands in a log record's tool calls: Claude Code's `tool_use` blocks, Codex's
/// `function_call` arguments, Droid's the same shape as Claude's.
fn commands(record: &Value) -> Vec<String> {
    fn from_input(value: Option<&Value>, out: &mut Vec<String>) {
        match value {
            Some(Value::Object(dict)) => {
                for key in ["command", "cmd", "script"] {
                    if let Some(text) = dict.get(key).and_then(Value::as_str) {
                        out.push(text.to_string());
                    }
                }
                if let Some(array) = dict.get("command").and_then(Value::as_array) {
                    if !array.is_empty() && array.iter().all(Value::is_string) {
                        out.push(array.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "));
                    }
                }
            }
            Some(Value::String(text)) => {
                // Codex hands its arguments over as a JSON string.
                match serde_json::from_str::<Value>(text) {
                    Ok(dict @ Value::Object(_)) => from_input(Some(&dict), out),
                    _ => out.push(text.clone()),
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for block in record.get("message").and_then(|m| m.get("content")).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
        if block.get("type").and_then(Value::as_str) == Some("tool_use") {
            from_input(block.get("input"), &mut out);
        }
    }
    if let Some(payload) = record.get("payload") {
        if matches!(payload.get("type").and_then(Value::as_str), Some("function_call" | "custom_tool_call")) {
            from_input(payload.get("arguments").or_else(|| payload.get("input")), &mut out);
        }
    }
    out
}

/// The folder names of the worktrees a shell command creates.
pub fn folders_in_command(command: &str) -> BTreeSet<String> {
    let script = without_heredoc_bodies(command).replace("\\\n", " ");
    let mut assignments: HashMap<String, String> = HashMap::new();
    let mut out = BTreeSet::new();
    for statement in statements(&script) {
        // `NAME=value` at the head of a statement, which is where a path is usually kept.
        for token in &statement {
            let Some(name) = assigned_name(token) else { break };
            assignments.insert(name.to_string(), token[name.len() + 1..].to_string());
        }
        let Some(argument) = worktree_add_path(&statement) else { continue };
        let path = resolve(argument, &assignments);
        if !is_path_like(&path) {
            continue;
        }
        if let Some(name) = path.split('/').rfind(|part| !part.is_empty()) {
            out.insert(name.to_string());
        }
    }
    out
}

// MARK: Reading the shell

/// Drops the bodies of heredocs: they are data handed to a command, never commands.
pub fn without_heredoc_bodies(command: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut delimiter: Option<String> = None;
    for line in command.split('\n') {
        if let Some(open) = &delimiter {
            if line.trim_matches([' ', '\t']) == open {
                delimiter = None;
            }
            continue;
        }
        kept.push(line);
        delimiter = heredoc_delimiter(line);
    }
    kept.join("\n")
}

fn heredoc_delimiter(line: &str) -> Option<String> {
    let mut rest = &line[line.find("<<")? + 2..];
    if rest.starts_with('<') {
        return None; // `<<<` is a here-string, not a heredoc
    }
    rest = rest.strip_prefix('-').unwrap_or(rest);
    let word: String =
        rest.trim_start_matches([' ', '\t']).chars().take_while(|c| !c.is_whitespace() && !matches!(c, ';' | '|' | '&')).collect();
    let cleaned = word.trim_matches(['\'', '"']);
    (!cleaned.is_empty()).then(|| cleaned.to_string())
}

/// Splits a script into statements (at `;`, newlines, `&&`, `||`, `|`, `&`, parentheses) and
/// each statement into words, honouring quotes and backslashes. Quotes are removed; what was
/// inside them stays one word, which is exactly why a quoted pattern is not a command.
pub fn statements(script: &str) -> Vec<Vec<String>> {
    let mut statements: Vec<Vec<String>> = Vec::new();
    let mut tokens: Vec<String> = Vec::new();
    let mut token = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for character in script.chars() {
        if escaped {
            token.push(character);
            escaped = false;
            continue;
        }
        if character == '\\' && quote != Some('\'') {
            escaped = true;
            continue;
        }
        if let Some(open) = quote {
            if character == open {
                quote = None;
            } else {
                token.push(character);
            }
            continue;
        }
        match character {
            '\'' | '"' => quote = Some(character),
            ';' | '\n' | '|' | '&' | '(' | ')' => {
                if !token.is_empty() {
                    tokens.push(std::mem::take(&mut token));
                }
                if !tokens.is_empty() {
                    statements.push(std::mem::take(&mut tokens));
                }
            }
            ' ' | '\t' => {
                if !token.is_empty() {
                    tokens.push(std::mem::take(&mut token));
                }
            }
            _ => token.push(character),
        }
    }
    if !token.is_empty() {
        tokens.push(token);
    }
    if !tokens.is_empty() {
        statements.push(tokens);
    }
    statements
}

/// The path argument of `git [options] worktree add [options] <path> [<commit-ish>]`.
pub fn worktree_add_path(tokens: &[String]) -> Option<&str> {
    let git = tokens.iter().position(|token| token == "git" || token.ends_with("/git"))?;
    let mut index = git + 1;
    // git's own options, before the subcommand.
    while index < tokens.len() {
        let token = &tokens[index];
        if token == "-C" || token == "-c" {
            index += 2;
        } else if token.starts_with('-') {
            index += 1;
        } else {
            break;
        }
    }
    if index + 1 >= tokens.len() || tokens[index] != "worktree" || tokens[index + 1] != "add" {
        return None;
    }
    index += 2;
    while index < tokens.len() {
        let token = tokens[index].as_str();
        if matches!(token, "-b" | "-B" | "--reason" | "--orphan-branch") {
            index += 2;
        } else if token.starts_with('-') {
            index += 1;
        } else {
            return Some(token);
        }
    }
    None
}

fn is_name_character(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

fn assigned_name(token: &str) -> Option<&str> {
    let equals = token.find('=').filter(|index| *index > 0)?;
    let name = &token[..equals];
    name.chars().all(is_name_character).then_some(name)
}

/// `$WT`, `${WT}` and `$WT/sub` with what the command assigned; anything else as it stands.
fn resolve(argument: &str, assignments: &HashMap<String, String>) -> String {
    let Some(mut rest) = argument.strip_prefix('$') else { return argument.to_string() };
    let braced = rest.starts_with('{');
    if braced {
        rest = &rest[1..];
    }
    let length: usize = rest.chars().take_while(|c| is_name_character(*c)).map(char::len_utf8).sum();
    let (name, mut tail) = rest.split_at(length);
    if braced {
        tail = tail.strip_prefix('}').unwrap_or(tail);
    }
    match assignments.get(name) {
        Some(value) => format!("{value}{tail}"),
        None => argument.to_string(),
    }
}

/// A real folder path, not a placeholder from an example (`<path>`), an unresolved variable
/// or a glob.
fn is_path_like(path: &str) -> bool {
    path.contains('/') && !path.contains(['$', '<', '>', '*', '?'])
}

// MARK: The scanner

/// A session's record of what it ran: a log file, or — for Crush — a session of a database.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Log {
    pub path: PathBuf,
    pub crush_session: Option<String>,
}

impl Log {
    pub fn file(path: PathBuf) -> Log {
        Log { path, crush_session: None }
    }
}

#[derive(Default)]
struct Entry {
    inode: u64,
    modified: f64,
    offset: u64,
    pending: Vec<u8>,
    dropping_long_record: bool,
    folders: BTreeSet<String>,
}

/// Session logs grow by append; the scanner keeps one cursor and the discoveries per file. An
/// unchanged log costs a `stat`, an appended log costs only the appended bytes, and a truncated
/// or replaced log is read again from the start. Entries for logs no longer asked about are
/// dropped by `scan`.
#[derive(Default)]
pub struct SpinoffScanner {
    entries: HashMap<Log, Entry>,
    crush_entries: HashMap<Log, (crush::Stamp, BTreeSet<String>)>,
    /// How many bytes have been read from logs in all: what a test measures.
    pub bytes_read: u64,
}

impl SpinoffScanner {
    pub fn new() -> SpinoffScanner {
        SpinoffScanner::default()
    }

    /// For each worktree, the other worktrees its transcripts created.
    ///
    /// `worktrees_by_folder` maps a folder name to the path of a worktree that exists; a
    /// created folder that is not in it (removed since, or never a worktree of a known
    /// repository) is not reported. Logs not named in this request are forgotten.
    pub fn scan(
        &mut self,
        transcripts: &HashMap<String, Vec<Log>>,
        worktrees_by_folder: &HashMap<String, String>,
    ) -> HashMap<String, Vec<String>> {
        let asked: HashSet<&Log> = transcripts.values().flatten().collect();
        self.entries.retain(|log, _| asked.contains(log));
        self.crush_entries.retain(|log, _| asked.contains(log));
        self.folders(transcripts, worktrees_by_folder)
    }

    /// The same, for a question asked beside the standing one: what was read for other logs
    /// stays.
    pub fn folders(
        &mut self,
        transcripts: &HashMap<String, Vec<Log>>,
        worktrees_by_folder: &HashMap<String, String>,
    ) -> HashMap<String, Vec<String>> {
        let mut result = HashMap::new();
        for (root, logs) in transcripts {
            let mut paths: BTreeSet<String> = BTreeSet::new();
            for log in logs {
                for folder in self.read(log) {
                    if let Some(path) = worktrees_by_folder.get(&folder).filter(|path| *path != root) {
                        paths.insert(path.clone());
                    }
                }
            }
            if !paths.is_empty() {
                result.insert(root.clone(), paths.into_iter().collect());
            }
        }
        result
    }

    fn read(&mut self, log: &Log) -> BTreeSet<String> {
        // A Crush session is rows of a database: asked again only when the database's stamp moves.
        if let Some(session_id) = &log.crush_session {
            let Some(stamp) = crush::stamp(&log.path) else {
                self.crush_entries.remove(log);
                return BTreeSet::new();
            };
            if let Some((_, folders)) = self.crush_entries.get(log).filter(|(read_at, _)| *read_at == stamp) {
                return folders.clone();
            }
            let Some(folders) = folders_in_crush_session(&log.path, session_id) else {
                return self.crush_entries.get(log).map(|(_, folders)| folders.clone()).unwrap_or_default();
            };
            self.crush_entries.insert(log.clone(), (stamp, folders.clone()));
            return folders;
        }
        let Ok(info) = std::fs::metadata(&log.path) else {
            self.entries.remove(log);
            return BTreeSet::new();
        };
        let (size, inode) = (info.len(), info.ino());
        let modified = info.modified().map(crate::time::seconds_of).unwrap_or(0.0);
        let mut entry = self.entries.remove(log).unwrap_or(Entry { inode, modified, ..Entry::default() });
        if inode != entry.inode || size < entry.offset || (size == entry.offset && modified != entry.modified) {
            entry = Entry { inode, modified, ..Entry::default() };
        }
        if size != entry.offset {
            if let Ok(mut handle) = std::fs::File::open(&log.path) {
                // A failed read does not advance the stored cursor; the next pass can retry.
                let before = (entry.offset, entry.pending.clone(), entry.dropping_long_record, entry.folders.clone());
                if self.read_appended(&mut handle, &mut entry, size).is_ok() {
                    entry.modified = modified;
                } else {
                    (entry.offset, entry.pending, entry.dropping_long_record, entry.folders) = before;
                }
            }
        }
        let folders = entry.folders.clone();
        self.entries.insert(log.clone(), entry);
        folders
    }

    fn read_appended(&mut self, handle: &mut std::fs::File, entry: &mut Entry, size: u64) -> std::io::Result<()> {
        handle.seek(SeekFrom::Start(entry.offset))?;
        let mut chunk = vec![0u8; 64 * 1024];
        // Stop at the size we observed: a busy agent must not keep this scan alive forever.
        while entry.offset < size {
            let want = (size - entry.offset).min(chunk.len() as u64) as usize;
            let got = handle.read(&mut chunk[..want])?;
            if got == 0 {
                break;
            }
            entry.offset += got as u64;
            self.bytes_read += got as u64;
            entry.pending.extend_from_slice(&chunk[..got]);
            let mut start = 0;
            while let Some(end) = entry.pending[start..].iter().position(|byte| *byte == b'\n').map(|at| start + at) {
                if !entry.dropping_long_record {
                    entry.folders.extend(folders_in_record(&entry.pending[start..end]));
                }
                entry.dropping_long_record = false;
                start = end + 1;
            }
            entry.pending.drain(..start);
            // Images and tool output can be enormous JSON records. They are not commands worth
            // retaining between polls; bound the partial-record buffer to 1 MiB.
            if entry.pending.len() > 1024 * 1024 {
                entry.pending = Vec::new();
                entry.dropping_long_record = true;
            }
        }
        // Some CLIs leave a complete last record without a newline. Parse it, retaining the
        // bytes so an incomplete record can still be completed by the next append.
        if !entry.dropping_long_record {
            entry.folders.extend(folders_in_record(&entry.pending));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn found(command: &str) -> Vec<String> {
        folders_in_command(command).into_iter().collect()
    }

    /// Verbatim in shape from a session that really did spin a worktree off: the path is in a
    /// variable set earlier in the same command, and the branch flag has a variable of its own.
    #[test]
    fn the_real_invocation() {
        let command = "WT=~/Projects/Work/baboon.worktrees/baboon.dry-run-upload-override; BR=fix/dry-run-upload-config-override; \\\necho \"=== patch ===\"; git add -A && git diff --cached --stat && git reset -q; \\\necho \"=== worktree off origin/main ===\"; git worktree add -b \"$BR\" \"$WT\" origin/main 2>&1 | tail -3; \\\ncd \"$WT\" && git log --oneline -1";
        assert_eq!(found(command), ["baboon.dry-run-upload-override"]);
        assert_eq!(found("W=/srv/w; git worktree add ${W}/repo.braced"), ["repo.braced"]);
    }

    #[test]
    fn plain_and_optioned_invocations() {
        assert_eq!(found("git worktree add /tmp/x/demo.alpha"), ["demo.alpha"]);
        assert_eq!(found("git worktree add -b feat/x ~/w/repo.feature"), ["repo.feature"]);
        assert_eq!(found("git -C /srv/repo worktree add --detach /srv/w/repo.detached"), ["repo.detached"]);
        assert_eq!(found("cd /srv/repo && git worktree add -q ../w/repo.quiet -b b"), ["repo.quiet"]);
        assert_eq!(found("/usr/bin/git worktree add ../w/repo.full"), ["repo.full"]);
    }

    #[test]
    fn what_only_mentions_the_command_credits_nothing() {
        // Searching for the phrase is not running the command: the pattern is one quoted token.
        assert!(found(
            r#"D=~/Projects/Work/baboon.worktrees/baboon.improvs; grep -ho "git worktree add[^\"]\{0,70\}" $D/*.jsonl | sort -u"#
        )
        .is_empty());
        // A heredoc carries text. Notes that quote the command — even with a real path — are not it.
        let notes = "cat > notes.md <<'EOF'\nAn agent that needs a branch runs `git worktree add ~/Projects/Work/baboon.worktrees/baboon.improvs -b x`\nand the folder becomes a pod of its own.\nEOF\necho done";
        assert!(found(notes).is_empty());
        assert!(!without_heredoc_bodies(notes).contains("baboon.improvs"));
        assert!(without_heredoc_bodies("cat <<< 'git worktree add /a/b'\nls").contains("ls"));
        // Neighbouring git commands are not `worktree add`, and other paths are not its path.
        assert!(found("git add -A ~/w/repo.something").is_empty());
        assert!(found("cd /repo && git worktree remove --force ../w/repo.beta").is_empty());
        assert!(found("git worktree list; ls ~/w/repo.gamma").is_empty());
        assert!(found("echo 'worktree add' > /w/repo.delta/readme").is_empty());
        // The path argument, not the branch's name, even when the branch looks like a path.
        assert_eq!(found("git worktree add -b fix/upload ~/w/repo.fix"), ["repo.fix"]);
        // Placeholders, unresolved variables and globs.
        assert!(found("git worktree add <path> -b <branch>").is_empty());
        assert!(found("git worktree add \"$UNSET\" -b b").is_empty());
        assert!(found("git worktree add ~/w/*.glob").is_empty());
    }

    #[test]
    fn only_tool_commands_are_read() {
        let lines = [
            // Prose: ignored.
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Run git worktree add ~/w/repo.imagined for that."}]}}"#,
            // A Bash tool call: this is what counts.
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"git worktree add -b feat/real ~/w/repo.real"}}]}}"#,
            // Codex's shape: the command inside a JSON argument string, or an array of words.
            r#"{"type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{\"command\":\"git worktree add ~/w/repo.codex\"}"}}"#,
            r#"{"type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{\"command\":[\"git\",\"worktree\",\"add\",\"/w/repo.words\"]}"}}"#,
        ];
        let all: Vec<String> = lines.iter().flat_map(|line| folders_in_record(line.as_bytes())).collect();
        // A record is looked at only when it holds the phrase's bytes, and
        // words handed over one by one never do.
        assert_eq!(all, ["repo.real", "repo.codex"]);
    }

    fn scratch(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("baboon-spinoffs-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn a_scan_reads_only_appended_bytes_and_handles_partial_records() {
        let folder = scratch("append");
        let file = folder.join("session.jsonl");
        let history = "{\"type\":\"noise\"}\n".repeat(50_000);
        std::fs::write(&file, &history).unwrap();
        let mut scanner = SpinoffScanner::new();
        let transcripts: HashMap<String, Vec<Log>> = [("/source".to_string(), vec![Log::file(file.clone())])].into();
        let targets: HashMap<String, String> = [("new-pod".to_string(), "/project/new-pod".to_string())].into();
        scanner.scan(&transcripts, &targets);
        let initial = scanner.bytes_read;
        assert_eq!(initial, history.len() as u64);
        scanner.scan(&transcripts, &targets);
        assert_eq!(scanner.bytes_read, initial, "unchanged history is not reread");

        let record = "{\"payload\":{\"arguments\":\"git worktree add /project/new-pod\",\"type\":\"function_call\"}}\n";
        let split = record.len() / 2;
        let mut handle = std::fs::OpenOptions::new().append(true).open(&file).unwrap();
        handle.write_all(&record.as_bytes()[..split]).unwrap();
        assert!(scanner.scan(&transcripts, &targets).is_empty());
        handle.write_all(&record.as_bytes()[split..]).unwrap();
        drop(handle);
        assert_eq!(scanner.scan(&transcripts, &targets)["/source"], ["/project/new-pod"]);
        assert_eq!(scanner.bytes_read - initial, record.len() as u64);
        // The worktree itself is never its own spinoff.
        let own: HashMap<String, String> = [("new-pod".to_string(), "/source".to_string())].into();
        assert!(scanner.folders(&transcripts, &own).is_empty());

        std::fs::remove_file(&file).unwrap();
        std::fs::write(&file, "{\"type\":\"noise\"}\n").unwrap();
        assert!(scanner.scan(&transcripts, &targets).is_empty(), "replacement drops discoveries from the old transcript");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_scan_recovers_after_an_oversized_partial_record_and_reads_crush() {
        let folder = scratch("oversized");
        let file = folder.join("session.jsonl");
        std::fs::write(&file, vec![65u8; 2 * 1024 * 1024]).unwrap();
        let mut scanner = SpinoffScanner::new();
        let mut transcripts: HashMap<String, Vec<Log>> = [("/source".to_string(), vec![Log::file(file.clone())])].into();
        let mut targets: HashMap<String, String> = [("new-pod".to_string(), "/project/new-pod".to_string())].into();
        scanner.scan(&transcripts, &targets);
        let mut handle = std::fs::OpenOptions::new().append(true).open(&file).unwrap();
        handle.write_all(b"\n{\"payload\":{\"type\":\"function_call\",\"arguments\":\"git worktree add /project/new-pod\"}}\n").unwrap();
        drop(handle);
        assert_eq!(scanner.scan(&transcripts, &targets)["/source"], ["/project/new-pod"]);

        // Crush: the `bash` calls of a session's replies, from its database.
        let database = folder.join(".crush/crush.db");
        assert!(crush::write_fixture(&database));
        let finished = "8474d852-1d0b-428f-b127-8f4bbe8460cf";
        assert_eq!(folders_in_crush_session(&database, finished).unwrap().into_iter().collect::<Vec<_>>(), ["app.spin"]);
        assert!(folders_in_crush_session(&database, "f236970e-f378-413a-95d6-e9eb9f0c6a1f").unwrap().is_empty());
        transcripts.insert("/crush".into(), vec![Log { path: database, crush_session: Some(finished.into()) }]);
        targets.insert("app.spin".into(), "/project/app.spin".into());
        assert_eq!(scanner.scan(&transcripts, &targets)["/crush"], ["/project/app.spin"]);
        let _ = std::fs::remove_dir_all(&folder);
    }
}

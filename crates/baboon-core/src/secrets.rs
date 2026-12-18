//! Secrets live in the login keychain, written and read through `/usr/bin/security`.
//!
//! A keychain item's access is bound to the code that made it. A locally built app has a new
//! code hash on every build, so an item it made through the Security framework would prompt
//! for the login password after each update. The system's own `security` tool is the same
//! binary on every launch: items it makes stay readable without a prompt. So every item is
//! made, read and deleted by that tool — a marker in the item's comment says so — and the
//! value never appears on a command line: it goes in as hex on the tool's standard input.
//!
//! The items sit under a service name of the app's own, so no other app's can be replaced.

use std::collections::HashMap;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Mutex;

pub const SERVICE: &str = "sh.baboon.app.rust";
pub const LINEAR_ACCOUNT: &str = "linear-api-key";
pub const JIRA_ACCOUNT: &str = "jira-api-token";
pub const GITHUB_ACCOUNT: &str = "github-token";

/// Where secrets are kept. The keychain in the app; memory in tests, which never reach it.
pub trait Secrets: Send {
    fn get(&self, account: &str) -> Option<String>;
    fn set(&self, value: &str, account: &str) -> Result<(), String>;
    fn delete(&self, account: &str);
}

/// Secrets that live as long as the process.
#[derive(Default)]
pub struct MemorySecrets(Mutex<HashMap<String, String>>);

impl MemorySecrets {
    pub fn with(items: &[(&str, &str)]) -> MemorySecrets {
        MemorySecrets(Mutex::new(items.iter().map(|(account, value)| (account.to_string(), value.to_string())).collect()))
    }
}

impl Secrets for MemorySecrets {
    fn get(&self, account: &str) -> Option<String> {
        self.0.lock().ok()?.get(account).cloned().filter(|value| !value.is_empty())
    }

    fn set(&self, value: &str, account: &str) -> Result<(), String> {
        self.0.lock().map_err(|_| "the store is poisoned".to_string())?.insert(account.to_string(), value.to_string());
        Ok(())
    }

    fn delete(&self, account: &str) {
        if let Ok(mut items) = self.0.lock() {
            items.remove(account);
        }
    }
}

const TOOL_MARKER: &str = "baboon-sh:security-tool";
/// `security`'s exit status for "the item is not there".
const ITEM_NOT_FOUND: i32 = 44;

struct ToolResult {
    status: i32,
    output: String,
    error_text: String,
}

pub struct Keychain {
    pub service: String,
    /// The keychain file every call names, so nothing depends on the search list.
    pub keychain: String,
    /// The `security` program; a test points this at a stand-in.
    pub tool: String,
    /// Why the last read gave nothing although an item is there, in words for the user.
    last_read_error: Mutex<Option<String>>,
}

impl Keychain {
    /// The user's login keychain, as the tool itself reports it.
    pub fn login(service: &str) -> Keychain {
        let mut keychain = Keychain {
            service: service.to_string(),
            keychain: String::new(),
            tool: "/usr/bin/security".into(),
            last_read_error: Mutex::new(None),
        };
        let standard = format!("{}/Library/Keychains/login.keychain-db", std::env::var("HOME").unwrap_or_default());
        let reported = keychain.security(&["login-keychain"], None).output.trim().trim_matches('"').to_string();
        keychain.keychain = if std::path::Path::new(&reported).exists() { reported } else { standard };
        keychain
    }

    pub fn at(service: &str, keychain: &str, tool: &str) -> Keychain {
        Keychain { service: service.to_string(), keychain: keychain.to_string(), tool: tool.to_string(), last_read_error: Mutex::new(None) }
    }

    pub fn last_read_error(&self) -> Option<String> {
        self.last_read_error.lock().ok()?.clone()
    }

    fn note(&self, error: Option<String>) {
        if let Ok(mut last) = self.last_read_error.lock() {
            *last = error;
        }
    }

    fn marked(&self, attributes: &str) -> bool {
        attributes.contains(&format!("\"icmt\"<blob>=\"{TOOL_MARKER}\""))
    }

    fn security(&self, arguments: &[&str], stdin: Option<&str>) -> ToolResult {
        let mut command = Command::new(&self.tool);
        command.args(arguments).stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => return ToolResult { status: -1, output: String::new(), error_text: error.to_string() },
        };
        if let (Some(text), Some(mut input)) = (stdin, child.stdin.take()) {
            let _ = input.write_all(text.as_bytes());
        }
        match child.wait_with_output() {
            Ok(output) => ToolResult {
                status: output.status.code().unwrap_or(-1),
                output: String::from_utf8_lossy(&output.stdout).into_owned(),
                error_text: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            },
            Err(error) => ToolResult { status: -1, output: String::new(), error_text: error.to_string() },
        }
    }
}

impl Secrets for Keychain {
    fn get(&self, account: &str) -> Option<String> {
        // Attributes never need the item decrypted, so this never prompts.
        let probe = self.security(&["find-generic-password", "-s", &self.service, "-a", account, &self.keychain], None);
        if probe.status == ITEM_NOT_FOUND {
            self.note(None);
            return None;
        }
        // An item this tool did not make would ask for the login password to be read; it is
        // left alone and reported as not there.
        if probe.status != 0 || !self.marked(&probe.output) {
            self.note(None);
            return None;
        }
        let read = self.security(&["find-generic-password", "-s", &self.service, "-a", account, "-w", &self.keychain], None);
        if read.status != 0 {
            self.note(Some(format!("Keychain refused to hand over the stored key ({}). Paste it again to re-save it.", read.error_text)));
            return None;
        }
        self.note(None);
        Some(read.output.trim_matches(['\n', '\r']).to_string()).filter(|value| !value.is_empty())
    }

    fn set(&self, value: &str, account: &str) -> Result<(), String> {
        // Re-create rather than update: an update keeps the old partition list and access list.
        self.delete(account);
        let check = self.security(&["find-generic-password", "-s", &self.service, "-a", account, &self.keychain], None);
        if check.status != ITEM_NOT_FOUND {
            return Err(format!("The existing keychain item could not be replaced. Delete “Baboon.sh – {account}” in Keychain Access, then paste the key again."));
        }
        // The value goes in as hex on the tool's stdin (its interactive mode), never on a command line.
        let hex: String = value.bytes().map(|byte| format!("{byte:02x}")).collect();
        let command = format!(
            "add-generic-password -A -s \"{}\" -a \"{account}\" -l \"Baboon.sh – {account}\" -j \"{TOOL_MARKER}\" -X {hex} \"{}\"\n",
            self.service, self.keychain
        );
        let added = self.security(&["-i"], Some(&command));
        let verify = self.security(&["find-generic-password", "-s", &self.service, "-a", account, &self.keychain], None);
        if verify.status != 0 || !self.marked(&verify.output) {
            return Err(format!(
                "Keychain write failed: {}",
                if added.error_text.is_empty() { verify.error_text } else { added.error_text }
            ));
        }
        Ok(())
    }

    fn delete(&self, account: &str) {
        let _ = self.security(&["delete-generic-password", "-s", &self.service, "-a", account, &self.keychain], None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A stand-in for `security` that keeps items as files: the real keychain is never touched.
    fn stand_in(name: &str) -> (String, String) {
        let folder = std::env::temp_dir().join(format!("baboon-secrets-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("items")).unwrap();
        let tool = folder.join("security");
        let script = r#"#!/bin/sh
store="$(dirname "$0")/items"
echo "$@" >> "$(dirname "$0")/calls"
item() { s=""; a=""; while [ $# -gt 0 ]; do case "$1" in -s) s="$2"; shift;; -a) a="$2"; shift;; esac; shift; done; echo "$store/$s.$a"; }
case "$1" in
  find-generic-password)
    f="$(item "$@")"; [ -f "$f" ] || exit 44
    case " $* " in *" -w "*) [ -f "$f.locked" ] && { echo "user interaction is not allowed" >&2; exit 36; }; xxd -r -p "$f"; echo;; *) echo "    \"icmt\"<blob>=\"$(cat "$f.comment")\"";; esac;;
  delete-generic-password) f="$(item "$@")"; [ -f "$f" ] || exit 44; [ -f "$f.stuck" ] || rm -f "$f" "$f.comment";;
  -i)
    read -r line; echo "stdin: $line" >> "$(dirname "$0")/calls"
    eval "set -- $line"; shift; s=""; a=""; j=""; x=""
    while [ $# -gt 0 ]; do case "$1" in -s) s="$2"; shift;; -a) a="$2"; shift;; -j) j="$2"; shift;; -X) x="$2"; shift;; -l) shift;; esac; shift; done
    printf '%s' "$x" > "$store/$s.$a"; printf '%s' "$j" > "$store/$s.$a.comment";;
esac
"#;
        std::fs::write(&tool, script).unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        (folder.to_string_lossy().into_owned(), tool.to_string_lossy().into_owned())
    }

    #[test]
    fn a_secret_is_written_as_hex_on_stdin_read_back_replaced_and_deleted() {
        let (folder, tool) = stand_in("round");
        let keychain = Keychain::at("sh.test", "/nowhere/test.keychain-db", &tool);
        assert_eq!(keychain.get(LINEAR_ACCOUNT), None);
        keychain.set("lin_api_ sécret \"1\"", LINEAR_ACCOUNT).unwrap();
        assert_eq!(keychain.get(LINEAR_ACCOUNT).as_deref(), Some("lin_api_ sécret \"1\""));
        keychain.set("second", LINEAR_ACCOUNT).unwrap();
        assert_eq!(keychain.get(LINEAR_ACCOUNT).as_deref(), Some("second"), "re-created, not updated");
        assert_eq!(keychain.get(JIRA_ACCOUNT), None, "another account is another item");

        let calls = std::fs::read_to_string(format!("{folder}/calls")).unwrap();
        assert!(
            !calls.lines().filter(|line| !line.starts_with("stdin: ")).any(|line| line.contains("second") || line.contains("7365636f6e64")),
            "the value is never an argument"
        );
        assert!(calls.contains("stdin: add-generic-password -A -s \"sh.test\" -a \"linear-api-key\" -l \"Baboon.sh – linear-api-key\" -j \"baboon-sh:security-tool\" -X 7365636f6e64 \"/nowhere/test.keychain-db\""));
        assert!(
            calls.lines().all(|line| line.starts_with("stdin: ") || line == "-i" || line.ends_with("/nowhere/test.keychain-db")),
            "every call names the keychain file"
        );

        // An item some other code made is not read (it would prompt), and one the keychain will not hand over says why.
        std::fs::write(format!("{folder}/items/sh.test.linear-api-key.comment"), "someone else").unwrap();
        assert_eq!(keychain.get(LINEAR_ACCOUNT), None);
        std::fs::write(format!("{folder}/items/sh.test.linear-api-key.comment"), TOOL_MARKER).unwrap();
        std::fs::write(format!("{folder}/items/sh.test.linear-api-key.locked"), "").unwrap();
        assert_eq!(keychain.get(LINEAR_ACCOUNT), None);
        assert!(keychain.last_read_error().unwrap().contains("user interaction is not allowed"));
        std::fs::remove_file(format!("{folder}/items/sh.test.linear-api-key.locked")).unwrap();
        assert_eq!((keychain.get(LINEAR_ACCOUNT).as_deref(), keychain.last_read_error()), (Some("second"), None));

        std::fs::write(format!("{folder}/items/sh.test.linear-api-key.stuck"), "").unwrap();
        assert!(keychain.set("third", LINEAR_ACCOUNT).unwrap_err().contains("could not be replaced"));
        std::fs::remove_file(format!("{folder}/items/sh.test.linear-api-key.stuck")).unwrap();
        keychain.delete(LINEAR_ACCOUNT);
        assert_eq!(keychain.get(LINEAR_ACCOUNT), None);
        assert!(Keychain::at("s", "k", "/nowhere/security").set("x", "a").is_err(), "a tool that cannot run is a failed write");

        let memory = MemorySecrets::with(&[(JIRA_ACCOUNT, "token"), ("empty", "")]);
        assert_eq!((memory.get(JIRA_ACCOUNT).as_deref(), memory.get("empty"), memory.get("none")), (Some("token"), None, None));
        memory.set("key", LINEAR_ACCOUNT).unwrap();
        memory.delete(JIRA_ACCOUNT);
        assert_eq!((memory.get(LINEAR_ACCOUNT).as_deref(), memory.get(JIRA_ACCOUNT)), (Some("key"), None));
        let _ = std::fs::remove_dir_all(&folder);
    }
}

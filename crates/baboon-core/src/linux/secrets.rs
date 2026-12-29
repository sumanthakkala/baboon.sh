//! Secrets on Linux live in the desktop's keyring (GNOME Keyring, KWallet), reached through
//! `secret-tool`, which speaks to whichever one the desktop runs. The value goes in on the
//! tool's standard input, never on a command line. With no keyring running nothing is written
//! anywhere else: the user is told, rather than a password being left in a plain file.

use super::Secrets;
use std::io::Write;
use std::process::{Command, Stdio};

pub struct Keychain {
    pub service: String,
    /// The `secret-tool` program; a test points this at a stand-in.
    pub tool: String,
}

impl Keychain {
    /// The signed-in user's keyring.
    pub fn login(service: &str) -> Keychain {
        Keychain { service: service.to_string(), tool: "secret-tool".into() }
    }

    fn run(&self, arguments: &[&str], input: Option<&str>) -> Result<(bool, String, String), String> {
        let mut child = Command::new(&self.tool)
            .args(arguments)
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| "secret-tool is not installed. Install it with: sudo apt install libsecret-tools".to_string())?;
        if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
            let _ = stdin.write_all(text.as_bytes());
        }
        let output = child.wait_with_output().map_err(|error| error.to_string())?;
        Ok((
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ))
    }
}

impl Secrets for Keychain {
    fn get(&self, account: &str) -> Option<String> {
        let (found, value, _) = self.run(&["lookup", "service", &self.service, "account", account], None).ok()?;
        found.then(|| value.trim_matches(['\n', '\r']).to_string()).filter(|value| !value.is_empty())
    }

    fn set(&self, value: &str, account: &str) -> Result<(), String> {
        let label = format!("Baboon.sh – {account}");
        let (_, _, problem) = self.run(&["store", "--label", &label, "service", &self.service, "account", account], Some(value))?;
        // Read back: what counts is that it is there at the next launch.
        if self.get(account).as_deref() == Some(value) {
            return Ok(());
        }
        let detail = if problem.is_empty() { "nothing was stored".into() } else { problem };
        Err(format!("The keyring did not take the key: {detail}. Check that a keyring (such as gnome-keyring) is running and unlocked."))
    }

    fn delete(&self, account: &str) {
        let _ = self.run(&["clear", "service", &self.service, "account", account], None);
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_secret_goes_in_on_stdin_and_comes_back_and_a_missing_keyring_is_said() {
        let folder = std::env::temp_dir().join(format!("baboon-keyring-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let tool = folder.join("secret-tool");
        let script = "#!/bin/sh\ncd \"$(dirname \"$0\")\"\necho \"$@\" >> calls\n[ -f broken ] && { echo 'no such secret service' >&2; exit 1; }\nfor a in \"$@\"; do last=\"$a\"; done\ncase \"$1\" in store) cat > \"item.$last\";; lookup) [ -f \"item.$last\" ] && cat \"item.$last\";; clear) rm -f \"item.$last\";; esac\n";
        std::fs::write(&tool, script).unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        let keyring = Keychain { service: "sh.test".into(), tool: tool.to_string_lossy().into_owned() };
        assert_eq!(keyring.get(LINEAR_ACCOUNT), None);
        keyring.set("lin_api_ sécret", LINEAR_ACCOUNT).unwrap();
        assert_eq!(keyring.get(LINEAR_ACCOUNT).as_deref(), Some("lin_api_ sécret"));
        assert_eq!(keyring.get(JIRA_ACCOUNT), None, "another account is another item");
        assert!(!std::fs::read_to_string(folder.join("calls")).unwrap().contains("lin_api_"), "the value is never an argument");
        keyring.delete(LINEAR_ACCOUNT);
        assert_eq!(keyring.get(LINEAR_ACCOUNT), None);
        std::fs::write(folder.join("broken"), "").unwrap();
        assert!(keyring.set("x", LINEAR_ACCOUNT).unwrap_err().contains("no such secret service"));
        let none = Keychain { service: "s".into(), tool: "/nowhere/secret-tool".into() };
        assert!(none.set("x", "a").unwrap_err().contains("libsecret-tools"));
        let _ = std::fs::remove_dir_all(&folder);
    }
}

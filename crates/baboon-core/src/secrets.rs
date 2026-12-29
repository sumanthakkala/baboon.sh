//! Secrets: the keys the user pastes, kept where the system keeps passwords (`native`) and
//! never in the state file.

use std::collections::HashMap;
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

#[cfg(target_os = "macos")]
#[path = "macos/secrets.rs"]
mod native;
#[cfg(target_os = "linux")]
#[path = "linux/secrets.rs"]
mod native;

pub use native::Keychain;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_in_memory_are_set_and_deleted_and_an_empty_one_is_none() {
        let memory = MemorySecrets::with(&[(JIRA_ACCOUNT, "token"), ("empty", "")]);
        assert_eq!((memory.get(JIRA_ACCOUNT).as_deref(), memory.get("empty"), memory.get("none")), (Some("token"), None, None));
        memory.set("key", LINEAR_ACCOUNT).unwrap();
        memory.delete(JIRA_ACCOUNT);
        assert_eq!((memory.get(LINEAR_ACCOUNT).as_deref(), memory.get(JIRA_ACCOUNT)), (Some("key"), None));
    }
}

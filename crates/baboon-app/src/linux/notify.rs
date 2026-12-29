//! Notifications over the desktop's own D-Bus service. Each is shown by a thread of its own,
//! which stays until it is clicked or closed: that is how a click comes back.

use crate::notify::{Click, Note, Notifier};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const RUN_ACTION: &str = "run-now";

#[derive(Default)]
struct Kept {
    clicks: Vec<Click>,
    /// What each notification is known as to the desktop.
    shown: HashMap<String, u32>,
}

pub struct Native {
    kept: Arc<Mutex<Kept>>,
}

fn locked(kept: &Mutex<Kept>) -> std::sync::MutexGuard<'_, Kept> {
    kept.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Text is read as markup by most desktops.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

impl Notifier for Native {
    fn post(&self, note: Note) {
        let kept = Arc::clone(&self.kept);
        let _ = std::thread::Builder::new().name("notification".into()).spawn(move || {
            let mut notification = notify_rust::Notification::new();
            notification.appname("Baboon.sh").icon("baboon").summary(&note.title).body(&escaped(&note.body)).action("default", "Open");
            notification.hint(notify_rust::Hint::DesktopEntry("sh.baboon.Baboon".into()));
            if note.run_now {
                notification.action(RUN_ACTION, "Run Now");
            }
            // One about the same thing takes the place of the one before.
            if let Some(before) = locked(&kept).shown.get(&note.id) {
                notification.id(*before);
            }
            let handle = match notification.show() {
                Ok(handle) => handle,
                Err(error) => {
                    eprintln!("Baboon.sh: a notification could not be shown: {error}");
                    return;
                }
            };
            let number = handle.id();
            locked(&kept).shown.insert(note.id.clone(), number);
            handle.wait_for_action(|action| {
                let mut kept = locked(&kept);
                if matches!(action, "default" | RUN_ACTION) {
                    kept.clicks.push(Click { id: note.id.clone(), run_now: action == RUN_ACTION });
                }
                if kept.shown.get(&note.id) == Some(&number) {
                    kept.shown.remove(&note.id);
                }
            });
        });
    }

    fn withdraw(&self, ids: &[String]) {
        let numbers: Vec<u32> = {
            let mut kept = locked(&self.kept);
            ids.iter().filter_map(|id| kept.shown.remove(id)).collect()
        };
        if numbers.is_empty() {
            return;
        }
        let _ = std::thread::Builder::new().name("notification".into()).spawn(move || {
            for number in numbers {
                let close =
                    ["call", "--session", "--dest", "org.freedesktop.Notifications", "--object-path", "/org/freedesktop/Notifications"];
                let method = ["--method", "org.freedesktop.Notifications.CloseNotification", &number.to_string()].map(str::to_string);
                let args: Vec<&str> = close.into_iter().chain(method.iter().map(String::as_str)).collect();
                let _ = baboon_core::shell::run("gdbus", &args, None, std::time::Duration::from_secs(5));
            }
        });
    }

    fn clicks(&self) -> Vec<Click> {
        std::mem::take(&mut locked(&self.kept).clicks)
    }
}

pub fn install() -> Option<std::rc::Rc<dyn Notifier>> {
    Some(std::rc::Rc::new(Native { kept: Arc::default() }))
}

//! System notifications: an agent that wants the user, a review asked of them, a routine that
//! is due or was started by the schedule.
//!
//! The app speaks to a `Notifier` and never to the system itself. The real one
//! (`notify_native`) is installed by `main` alone, and only for a copy running as an app
//! bundle; everywhere else — every test — the shell holds `Silent`, or a `Recording` a test
//! put there, so a test never puts a banner on the user's screen or asks for their permission.
//!
//! A notification is named by what it is about, so the next one about the same thing replaces
//! it and it can be taken back once the user has seen the thing itself:
//! `agent.<session>`, `review.<owner/name#n>`, `routine.<id>`. A click comes back as the same
//! name, read on the window's tick.

use crate::pulls::PullsAct;
use crate::routines::RoutinesAct;
use crate::shell::{Act, Shell};
use baboon_core::attention::Alert;
use baboon_core::board::Announcement;
use baboon_core::window::MainView;
use gpui::{Context, Window};
use std::cell::RefCell;

/// One notification to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub id: String,
    pub title: String,
    pub body: String,
    /// Carries a Run Now button: a routine's reminder, answered from the banner.
    pub run_now: bool,
}

/// A notification the user clicked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Click {
    pub id: String,
    /// Its Run Now button rather than the notification itself.
    pub run_now: bool,
}

pub trait Notifier {
    fn post(&self, note: Note);
    fn withdraw(&self, ids: &[String]);
    /// The clicks since the last call.
    fn clicks(&self) -> Vec<Click>;
}

/// Shows nothing and hears nothing: what the shell holds until told otherwise.
pub struct Silent;

impl Notifier for Silent {
    fn post(&self, _: Note) {}
    fn withdraw(&self, _: &[String]) {}
    fn clicks(&self) -> Vec<Click> {
        Vec::new()
    }
}

/// Keeps what it was asked, for a test to read, and hands back the clicks a test made up.
#[derive(Default)]
pub struct Recording {
    pub posted: RefCell<Vec<Note>>,
    pub withdrawn: RefCell<Vec<String>>,
    pub clicked: RefCell<Vec<Click>>,
}

impl Notifier for Recording {
    fn post(&self, note: Note) {
        self.posted.borrow_mut().push(note);
    }
    fn withdraw(&self, ids: &[String]) {
        self.withdrawn.borrow_mut().extend(ids.iter().cloned());
    }
    fn clicks(&self) -> Vec<Click> {
        std::mem::take(&mut self.clicked.borrow_mut())
    }
}

/// The one Settings sends to try them out: a click on it is about nothing but the app.
pub const TEST_ID: &str = "test";

pub fn agent_id(session: &str) -> String {
    format!("agent.{session}")
}

pub fn review_id(pull_request: &str) -> String {
    format!("review.{}", pull_request.to_lowercase())
}

pub fn routine_id(routine: uuid::Uuid) -> String {
    format!("routine.{routine}")
}

impl Shell {
    /// An agent finished or stopped while the user was elsewhere: one notification per
    /// session, when Settings asks for them.
    pub(crate) fn notify_alert(&self, alert: &Alert) {
        if let Some((title, body)) = &alert.notification {
            self.notifier.post(Note { id: agent_id(&alert.event.session_id), title: title.clone(), body: body.clone(), run_now: false });
        }
    }

    /// Settings → Notifications: one to look at, whether or not agents' are switched on.
    pub(crate) fn notify_test(&self) {
        // The one before it goes first: put in its place, macOS would show no new banner.
        self.notifier.withdraw(&[TEST_ID.to_string()]);
        let body = "This is what one looks like when an agent finishes or stops.".to_string();
        self.notifier.post(Note { id: TEST_ID.into(), title: "Notifications work".into(), body, run_now: false });
    }

    /// The sessions the user has now seen: their notifications are taken back.
    pub(crate) fn withdraw_agents<'a>(&self, sessions: impl IntoIterator<Item = &'a String>) {
        let ids: Vec<String> = sessions.into_iter().map(|session| agent_id(session)).collect();
        if !ids.is_empty() {
            self.notifier.withdraw(&ids);
        }
    }

    /// What a read of the review queue asks for: requests that no longer stand are taken
    /// back, new ones are announced, and the bell rings once for all of them.
    pub(crate) fn announce_reviews(&mut self, announcement: Announcement, sound: String) {
        let withdrawn: Vec<String> = announcement.withdrawn.iter().map(|id| review_id(id)).collect();
        if !withdrawn.is_empty() {
            self.notifier.withdraw(&withdrawn);
        }
        for notice in announcement.notices {
            self.notifier.post(Note { id: review_id(&notice.id), title: notice.title, body: notice.body, run_now: false });
        }
        if announcement.play_sound && self.sounds {
            crate::alerts::ring(sound);
        }
    }

    pub(crate) fn withdraw_reviews(&self, pull_requests: &[String]) {
        let ids: Vec<String> = pull_requests.iter().map(|id| review_id(id)).collect();
        if !ids.is_empty() {
            self.notifier.withdraw(&ids);
        }
    }

    /// What the half-minute look at the schedules found: a reminder with Run Now, word that a
    /// run was started (or could not be), and reminders answered some other way taken back.
    pub(crate) fn routine_notices(&self, notices: Vec<baboon_core::routines::Notice>) {
        use baboon_core::routines::Notice;
        for notice in notices {
            match notice {
                Notice::Due { id, title, body } => self.notifier.post(Note { id: routine_id(id), title, body, run_now: true }),
                Notice::Ran { id, title, body } => self.notifier.post(Note { id: routine_id(id), title, body, run_now: false }),
                Notice::Skipped { id } => self.notifier.withdraw(&[routine_id(id)]),
            }
        }
    }

    pub(crate) fn withdraw_routine(&self, routine: uuid::Uuid) {
        self.notifier.withdraw(&[routine_id(routine)]);
    }

    /// The notifications clicked since the last tick, each taken to what it is about.
    pub fn take_note_clicks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let clicks = self.notifier.clicks();
        if clicks.is_empty() {
            return;
        }
        // The click was outside the app: the window comes forward to show what it opens.
        if self.quits {
            cx.activate(true);
            window.activate_window();
        }
        for click in clicks {
            if let Some(session) = click.id.strip_prefix("agent.") {
                self.open_attention(session.to_string(), cx);
            } else if click.id.starts_with("review.") {
                // The requests asked of the user, across every project; seeing them is what
                // the count on the tab was for.
                self.run(Act::ShowAll, window, cx);
                self.run(Act::ShowMainView(MainView::GitOps), window, cx);
                self.run(Act::Pulls(PullsAct::Show { all: true }), window, cx);
                self.run(Act::Pulls(PullsAct::Mode(baboon_core::review_settings::Mode::Review)), window, cx);
                self.run(Act::Pulls(PullsAct::MarkSeen), window, cx);
            } else if let Some(id) = click.id.strip_prefix("routine.").and_then(|id| uuid::Uuid::parse_str(id).ok()) {
                let Some(routine) = self.routines.rows.iter().find(|row| row.routine.id == id).map(|row| row.routine.clone()) else {
                    continue;
                };
                let act = if click.run_now {
                    RoutinesAct::Run(id)
                } else if routine.due.is_some() || (routine.last_terminal.is_none() && routine.last_session_id.is_none()) {
                    // A reminder opens its card.
                    RoutinesAct::Show(id)
                } else {
                    // Word of a run opens the run.
                    RoutinesAct::ShowLastRun(id)
                };
                self.run(Act::ShowAll, window, cx);
                self.run(Act::ShowMainView(MainView::Pods), window, cx);
                self.run(Act::Routines(act), window, cx);
            }
        }
    }
}

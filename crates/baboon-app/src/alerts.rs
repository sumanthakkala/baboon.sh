//! What the window does about an agent that finished or stopped while the user was elsewhere:
//! sounds the bell, unfolds the sidebar down to the session's row, clears the mark once its
//! page is on screen, and goes there when the mark is clicked.
//!
//! The marks themselves and the rules that make them are the engine's (`baboon_core::attention`);
//! the window is told of each one once, with the update that follows the scan that found it.

use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::workbench::sidebar::fold_key;
use baboon_core::attention::{Alert, Event, Place, Tone, BABOON_CHIME};
use baboon_core::panes::Page;
use gpui::{div, prelude::*, Context, Div};
use std::collections::HashSet;

/// How many alerts are kept for a test (and nothing else) to read back.
const KEPT: usize = 32;

/// What the window last told the engine it is looking at.
#[derive(Default)]
pub struct Looking {
    sessions: HashSet<String>,
    in_front: bool,
}

/// Where a sound's file is: the app's own chime, written out once, or one of the system's.
pub fn sound_file(name: &str, tone: Tone) -> Option<std::path::PathBuf> {
    if name == BABOON_CHIME {
        return baboon_core::attention::chime::file(tone);
    }
    // A name is one of the list in Settings, never a path: nothing outside the folder is played.
    if !baboon_core::attention::SOUND_NAMES.contains(&name) {
        return None;
    }
    Some(std::path::PathBuf::from(format!("/System/Library/Sounds/{name}.aiff")))
}

/// Plays a sound without waiting for it. Only the app itself calls this: a test hears nothing.
fn play(name: String, tone: Tone) {
    let _ = std::thread::Builder::new().name("sh.baboon.app.bell".into()).spawn(move || {
        if let Some(file) = sound_file(&name, tone).filter(|file| file.is_file()) {
            let _ = std::process::Command::new("/usr/bin/afplay").arg(file).status();
        }
    });
}

/// The bell for something that is not an agent's: a review asked of the user. Called only
/// where `Shell::sounds` is on.
pub(crate) fn ring(name: String) {
    play(name, Tone::Finished);
}

/// The dot a row, a tab or a card wears while something under it wants the user.
pub fn mark(palette: &Palette) -> Div {
    div().flex_none().size(pt(7.0)).rounded_full().bg(palette.accent)
}

impl Shell {
    /// The alerts an update brought: each is sounded once and its row made reachable.
    pub fn take_alerts(&mut self, alerts: Vec<Alert>, cx: &mut Context<Self>) {
        if alerts.is_empty() {
            return;
        }
        for alert in alerts {
            // A mark behind a fold is no mark at all: the worktree's section, and the band the
            // session sits in, open.
            let path = &alert.event.worktree_path;
            self.folds.remove(&fold_key("collapsed", path));
            match alert.place {
                Place::Hosted => {
                    self.folds.remove(&fold_key("hosted-closed", path));
                }
                Place::Elsewhere => {
                    self.folds.insert(fold_key("elsewhere", path));
                }
                Place::History => {
                    self.folds.insert(fold_key("history", path));
                }
            }
            if let Some((name, tone)) = alert.sound.clone().filter(|_| self.sounds) {
                play(name, tone);
            }
            self.notify_alert(&alert);
            self.heard.push(alert);
        }
        let extra = self.heard.len().saturating_sub(KEPT);
        self.heard.drain(..extra);
        cx.notify();
    }

    /// The sessions whose conversation or terminal a pane shows now.
    fn sessions_on_screen(&self) -> HashSet<String> {
        let mut out = HashSet::new();
        if self.selection.workbench.is_none() {
            return out;
        }
        let layout = self.selection.layout_for(None);
        let terminals: HashSet<String> = layout
            .panes()
            .iter()
            .filter_map(|pane| if let Page::Terminal { id } = &pane.page { Some(id.to_string().to_uppercase()) } else { None })
            .collect();
        for pane in layout.panes() {
            if let Page::Agent { id } = &pane.page {
                out.insert(id.clone());
            }
        }
        if !terminals.is_empty() {
            // A session in a hosted terminal on screen is as seen as its conversation.
            for item in self.snapshot.running.values().flatten() {
                let hosted = item.terminal.as_ref().is_some_and(|terminal| terminals.contains(&terminal.id.to_uppercase()));
                if let Some(session) = item.session.as_ref().filter(|_| hosted) {
                    out.insert(session.id());
                }
            }
        }
        out
    }

    /// Tells the engine what is on screen when that changed, or when a mark stands on something
    /// that is: seeing it clears it, which is what makes the marks trustworthy.
    pub fn look(&mut self, in_front: bool) {
        let sessions = self.sessions_on_screen();
        let marked = self.snapshot.attention.iter().any(|event| sessions.contains(&event.session_id));
        if !marked && sessions == self.looking.sessions && in_front == self.looking.in_front {
            return;
        }
        self.looking = Looking { sessions: sessions.clone(), in_front };
        if marked {
            // Seen: the mark goes, and the notification that said so with it.
            self.withdraw_agents(self.snapshot.attention.iter().map(|event| &event.session_id).filter(|id| sessions.contains(*id)));
            self.edit(|snapshot| snapshot.attention.retain(|event| !sessions.contains(&event.session_id)));
        }
        self.ask(move |api| api.look_at(sessions, in_front));
    }

    /// Whether anything in these folders wants the user.
    pub fn wants_attention<'a>(&self, paths: impl IntoIterator<Item = &'a String>) -> bool {
        if self.snapshot.attention.is_empty() {
            return false;
        }
        paths.into_iter().any(|path| self.snapshot.attention.iter().any(|event| &event.worktree_path == path))
    }

    /// Opens what an event is about: the tab its folder is in, and that session's page.
    pub fn open_attention(&mut self, session: String, cx: &mut Context<Self>) {
        let Some(event) = self.snapshot.attention.iter().find(|event| event.session_id == session).cloned() else { return };
        let page = Page::Agent { id: event.session_id.clone() };
        // A fixed snapshot has no engine to ask where the folder belongs: its own tab then.
        if !self.has_engine() {
            self.show_attention(baboon_core::panes::Target::Worktree { path: event.worktree_path }, page, cx);
            return;
        }
        let path = event.worktree_path;
        self.ask_then(cx, move |api| api.target_around(&path), move |shell, target, cx| shell.show_attention(target, page, cx));
    }

    fn show_attention(&mut self, target: baboon_core::panes::Target, page: Page, cx: &mut Context<Self>) {
        self.settings.open = false;
        self.selection.activate_workbench(&target);
        self.keep_selection();
        self.panes(|layout| layout.display(&page, false, false));
        self.look(true);
        cx.notify();
    }
}

/// "finished and is waiting for you · api · 2m"
pub fn line(shell: &Shell, event: &Event, now: f64) -> String {
    let place = shell
        .snapshot
        .worktrees
        .get(&event.worktree_path)
        .map(|worktree| worktree.repo_name.clone())
        .unwrap_or_else(|| event.worktree_path.rsplit('/').next().unwrap_or_default().to_string());
    format!("{} · {place} · {}", event.kind.sentence(), crate::graph::ago(now as i64, event.at as i64))
}

/// The act a click on an event asks for.
pub fn open(event: &Event) -> Act {
    Act::OpenAttention(event.session_id.clone())
}

//! What can be done to one session from its row or its page: deleted (its transcript and what
//! the CLI wrote beside it), continued here when it runs in another window, or moved out to
//! the user's terminal app. Each is the engine's to do; the window asks first where something
//! would be lost, and says what was refused in the engine's own words.

use crate::menu::MenuItem;
use crate::sheets::{Question, Sheet};
use crate::shell::{Act, Shell};
use baboon_core::panes::Page;
use baboon_core::sessions::{Host, Session};
use gpui::Context;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq)]
pub enum SessionAct {
    /// Reads what deleting would take, then asks.
    AskDelete(String),
    Delete(String),
    /// Asks before a session running in another window is stopped there and resumed here.
    AskContinueHere(String),
    ContinueHere(String),
    /// The session resumed in the user's terminal app; one hosted here is handed over.
    PopOut(String),
    /// A hosted terminal's job moved to the terminal app; the hosted one closes.
    PopOutTerminal(String),
    /// Hands a command to a terminal app: the default, or the one named.
    Launch {
        command: String,
        cwd: String,
        bundle_id: Option<String>,
    },
}

/// What a session's right-click adds below the pages it opens.
pub fn menu(session: &Session) -> Vec<MenuItem> {
    let key = session.id();
    let mut items = Vec::new();
    match &session.host {
        // Running in another window: it can be brought here, and nothing else.
        Some(Host::External { .. }) if session.state.is_live() => {
            items.push(MenuItem::action("Continue Here…", Act::Session(SessionAct::AskContinueHere(key))));
        }
        Some(Host::Baboon { .. }) => {
            items.push(MenuItem::action("Move to Terminal App", Act::Session(SessionAct::PopOut(key))));
        }
        _ => {
            items.push(MenuItem::action("Open in Terminal App", Act::Session(SessionAct::PopOut(key.clone()))));
            // Never for a live session: the entry is there, greyed, rather than hidden.
            items.push(MenuItem::action("Delete Session…", Act::Session(SessionAct::AskDelete(key))).enabled(!session.state.is_live()));
        }
    }
    items
}

impl Shell {
    /// A plain message over the window: what could not be done, in a sentence.
    pub fn say(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.sheet = Some(Sheet::Question(Question {
            title: text.into(),
            detail: String::new(),
            confirm: "OK".into(),
            destructive: false,
            act: None,
        }));
        cx.notify();
    }

    pub fn session_act(&mut self, act: SessionAct, cx: &mut Context<Self>) {
        match act {
            SessionAct::AskDelete(key) => {
                let asked = key.clone();
                self.ask_then(
                    cx,
                    move |api| api.session_deletion_offer(&asked),
                    move |shell, offer, cx| match offer {
                        Ok((title, detail)) => {
                            shell.sheet = Some(Sheet::Question(Question {
                                title,
                                detail,
                                confirm: "Delete Session".into(),
                                destructive: true,
                                act: Some(Act::Session(SessionAct::Delete(key))),
                            }));
                            cx.notify();
                        }
                        Err(why) => shell.say(why, cx),
                    },
                );
            }
            SessionAct::Delete(key) => {
                let gone = Page::Agent { id: key.clone() };
                self.selection.replace_pages(|page| if *page == gone { Page::Overview } else { page.clone() });
                self.keep_selection();
                self.talks.remove(&key);
                self.edit(|snapshot| snapshot.attention.retain(|event| event.session_id != key));
                let asked = key.clone();
                self.ask_then(
                    cx,
                    move |api| api.delete_session(&asked),
                    |shell, done, cx| {
                        if let Err(why) = done {
                            shell.say(why, cx);
                        }
                    },
                );
            }
            SessionAct::AskContinueHere(key) => {
                let Some(session) = self.session(&key) else { return };
                let title = if session.title.is_empty() { "Untitled session".to_string() } else { session.title.clone() };
                self.sheet = Some(Sheet::Question(Question {
                    title: format!("Continue “{title}” here?"),
                    detail: format!(
                        "{} is stopped in the window it runs in — its conversation so far is saved — and resumed in a terminal inside Baboon.sh. Anything it is doing at that moment is interrupted.",
                        session.provider.title()
                    ),
                    confirm: "Stop There and Continue Here".into(),
                    destructive: false,
                    act: Some(Act::Session(SessionAct::ContinueHere(key))),
                }));
            }
            SessionAct::ContinueHere(key) => self.ask_then(
                cx,
                move |api| api.continue_here(&key),
                |shell, resumed, cx| match resumed {
                    Ok(page) => shell.show_pages(page.into_iter().collect(), cx),
                    Err(why) => shell.say(why, cx),
                },
            ),
            SessionAct::PopOut(key) => {
                let asked = key.clone();
                self.ask_then(
                    cx,
                    move |api| {
                        let hosted = api.session(&asked).and_then(|session| match session.host {
                            Some(Host::Baboon { terminal_id, .. }) => Uuid::parse_str(&terminal_id).ok(),
                            _ => None,
                        });
                        api.pop_out_session(&asked).map(|(command, cwd)| (command, cwd, hosted))
                    },
                    move |shell, out, cx| match out {
                        Ok((command, cwd, hosted)) => {
                            // Handed over: where its terminal showed, its conversation does.
                            if let Some(id) = hosted {
                                let (gone, instead) = (Page::Terminal { id }, Page::Agent { id: key.clone() });
                                shell.selection.replace_pages(|page| if *page == gone { instead.clone() } else { page.clone() });
                                shell.keep_selection();
                            }
                            shell.session_act(SessionAct::Launch { command, cwd, bundle_id: None }, cx);
                        }
                        Err(why) => shell.say(why, cx),
                    },
                );
            }
            SessionAct::PopOutTerminal(id) => {
                if let Ok(parsed) = Uuid::parse_str(&id) {
                    let gone = Page::Terminal { id: parsed };
                    self.selection.replace_pages(|page| if *page == gone { Page::Overview } else { page.clone() });
                    self.keep_selection();
                }
                self.ask_then(
                    cx,
                    move |api| api.pop_out_terminal(&id),
                    |shell, out, cx| match out {
                        Some((Some(command), cwd)) => shell.session_act(SessionAct::Launch { command, cwd, bundle_id: None }, cx),
                        // A plain shell: the folder is opened there.
                        Some((None, cwd)) => shell.terminal_act(crate::terminal_chooser::TerminalAct::OpenAt(vec![cwd]), cx),
                        None => {}
                    },
                );
            }
            SessionAct::Launch { command, cwd, bundle_id } => {
                let (asked, at) = (command.clone(), cwd.clone());
                self.ask_then(
                    cx,
                    move |api| (api.launch_in_terminal(&asked, &at, bundle_id.as_deref()), api.terminal_choices()),
                    move |shell, (launched, choices), cx| {
                        shell.terminals = Some(choices.clone());
                        match launched {
                            Ok(Some(done)) => {
                                if let Some(text) = done.copy {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
                                    shell.say(
                                        format!(
                                            "{} cannot be handed a command, so the folder was opened there and this is on your clipboard to paste:\n{text}",
                                            done.app
                                        ),
                                        cx,
                                    );
                                }
                            }
                            // No default yet: the chooser asks which, and runs the command there.
                            Ok(None) => shell.show_chooser_for(vec![cwd], Some(command), choices, cx),
                            Err(why) => shell.say(why, cx),
                        }
                    },
                );
            }
        }
        cx.notify();
    }

    /// The session with this key, from what the window was last handed.
    pub fn session(&self, key: &str) -> Option<Session> {
        let running = self.snapshot.running.values().flatten().filter_map(|item| item.session.as_ref());
        let past = self.snapshot.past.values().flatten();
        running.chain(past).find(|session| session.id() == key).cloned()
    }
}

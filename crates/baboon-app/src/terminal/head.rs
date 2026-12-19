//! The strip over a hosted terminal: which folder it is in and what runs there, the session's
//! context and spend when an agent is in it, and the ways to move it out or close it. Under an
//! exited terminal, a bar saying how it ended.

use crate::controls::{icon_button, pill_button};
use crate::icons::icon;
use crate::menu::MenuItem;
use crate::session_acts::SessionAct;
use crate::shell::{Act, Shell};
use crate::theme::pt;
use crate::tip::Tipped;
use baboon_core::live::LiveItem;
use baboon_core::sessions::State;
use gpui::{div, prelude::*, Context, Div, FontWeight};

/// The head's height, its hairline included.
pub const HEIGHT: f32 = 39.0;
/// The bar under a terminal whose program has ended.
pub const EXITED: f32 = 41.0;

/// What the head says of a terminal, read off the terminal itself: the snapshot may be a
/// moment behind one that has just opened or just ended.
pub struct Facts {
    pub id: String,
    pub title: String,
    pub cwd: String,
    pub command: Option<String>,
    pub running: bool,
    pub exit_code: Option<i32>,
}

/// The live item a terminal belongs to, when the scan has tied one to it.
pub fn item<'a>(shell: &'a Shell, id: &str) -> Option<&'a LiveItem> {
    shell
        .snapshot
        .running
        .values()
        .flatten()
        .find(|item| item.terminal.as_ref().is_some_and(|terminal| terminal.id.eq_ignore_ascii_case(id)))
}

/// `~/…` for a path under the home folder.
fn abbreviated(path: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && path.starts_with(&home) => format!("~{}", &path[home.len()..]),
        _ => path.to_string(),
    }
}

pub fn head(shell: &Shell, facts: &Facts, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let session = item(shell, &facts.id).and_then(|item| item.session.as_ref());
    let mut parts: Vec<String> = Vec::new();
    if let Some(session) = session {
        parts.push(
            match session.state {
                State::Working => "Working",
                State::Waiting => "Waiting for you",
                State::Ended => "Ended",
            }
            .to_string(),
        );
        parts.extend(session.model.clone());
        parts.extend(session.effort.as_ref().map(|effort| format!("effort {effort}")));
    }
    parts.push(abbreviated(&facts.cwd));
    parts.extend(facts.command.clone());
    let mark = match session {
        Some(session) => {
            crate::workbench::sidebar::provider_mark_live(session.provider, 16.0, session.state == State::Working, &shell.motion)
                .into_any_element()
        }
        None => {
            icon("terminal").size(pt(14.0)).text_color(if facts.running { palette.accent } else { palette.secondary() }).into_any_element()
        }
    };
    let title = session.map(|session| session.title.clone()).filter(|title| !title.is_empty()).unwrap_or_else(|| facts.title.clone());
    let (out_id, close_id, menu_cwd) = (facts.id.clone(), facts.id.clone(), facts.cwd.clone());
    // A plain shell that ended has nothing to move; a command that ended cannot be run twice.
    let movable = facts.running || facts.command.is_none();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(9.0))
        .w_full()
        .h(pt(HEIGHT - 1.0))
        .px(pt(12.0))
        .border_b_1()
        .border_color(palette.primary(0.09))
        .child(mark)
        .child(div().flex_none().max_w(pt(320.0)).truncate().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).child(title))
        .child(div().flex_1().min_w_0().truncate().text_size(pt(11.5)).text_color(palette.secondary()).child(parts.join(" · ")))
        // The same two figures as the conversation's head: facts about the session, not about
        // which of its faces is on screen.
        .children(session.and_then(|session| crate::indicators::context_button(shell, session, cx)))
        .children(session.and_then(|session| crate::indicators::spend_button(shell, session, cx)))
        .child(
            pill_button(palette, "terminal-pop-out", Some("window"), "Pop Out", false)
                .when(!movable, |this| this.opacity(0.45))
                .tip(
                    palette,
                    if facts.command.is_none() {
                        "Open a window of your terminal app at this folder instead (this one closes)"
                    } else {
                        "Move this to a window of your terminal app: it closes here and the same command runs there"
                    },
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if movable {
                        this.run(Act::Session(SessionAct::PopOutTerminal(out_id.clone())), window, cx)
                    }
                })),
        )
        .child(
            pill_button(palette, "terminal-close", Some("x"), "Close", false)
                .tip(
                    palette,
                    if session.is_some() {
                        "Close this terminal: the agent's session ends here and stays in Past Sessions to continue later"
                    } else {
                        "Close this terminal (ends whatever runs in it)"
                    },
                )
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::CloseTerminal(close_id.clone()), window, cx))),
        )
        .child(
            icon_button(palette, "terminal-more", "more", 14.0)
                .tip(palette, "More: reveal this terminal's folder in Finder, copy its path, open another here")
                .on_click(cx.listener(move |this, _, window, cx| {
                    let items = vec![
                        MenuItem::action("Reveal Folder in Finder", Act::RevealInFinder(menu_cwd.clone())),
                        MenuItem::action("Copy Path", Act::CopyText(menu_cwd.clone())),
                        MenuItem::Separator,
                        MenuItem::action("Open Another Terminal Here", Act::NewTerminal { path: menu_cwd.clone() }),
                    ];
                    this.open_menu(window.mouse_position(), items, cx);
                })),
        )
}

/// How it ended, and what to do next.
pub fn exited(shell: &Shell, facts: &Facts, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let (again, close_id) = (facts.cwd.clone(), facts.id.clone());
    let words = match facts.exit_code {
        Some(code) => format!("Exited with code {code}."),
        None => "Exited.".to_string(),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(8.0))
        .w_full()
        .h(pt(EXITED - 1.0))
        .px(pt(12.0))
        .border_t_1()
        .border_color(palette.primary(0.09))
        .child(icon("x").size(pt(11.0)).text_color(palette.secondary()))
        .child(div().flex_1().text_size(pt(12.5)).text_color(palette.secondary()).child(words))
        .child(
            pill_button(palette, "terminal-another", Some("plus"), "Open Another Here", false)
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::NewTerminal { path: again.clone() }, window, cx))),
        )
        .child(
            pill_button(palette, "terminal-exited-close", None, "Close", false)
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::CloseTerminal(close_id.clone()), window, cx))),
        )
}

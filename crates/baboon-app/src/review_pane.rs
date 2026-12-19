//! Settings → Reviews: whether a watched review request notifies and counts on the Git Ops
//! tab, whose requests are watched (you, pull requests nobody was asked on, other people,
//! teams), the standing instructions added after a review's first message, and the reviews
//! kept going until approved.
//!
//! The pane draws from the settings as last kept and changes them at once on screen; the
//! engine's copy follows, and what it kept comes back.

use crate::controls::{card, icon_button, pill_button};
use crate::icons::icon;
use crate::input::{InputEvent, TextInput};
use crate::menu::MenuItem;
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::review_settings::{AddOn, Loop, LoopStatus, Settings};
use gpui::{div, prelude::*, AnyElement, Context, Div, Entity, FontWeight, SharedString, Subscription, Window};
use serde_json::json;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flag {
    Notify,
    Badge,
    Me,
    Unassigned,
    LoopByDefault,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ReviewPaneAct {
    Toggle(Flag),
    /// A login or an "org/team" to watch; none takes what is typed in the field.
    Watch {
        team: bool,
        name: Option<String>,
    },
    Unwatch {
        team: bool,
        name: String,
    },
    /// Everyone the tracked pull requests name, as a menu.
    Candidates {
        team: bool,
    },
    AddInstruction,
    /// "Post the verdict", put back first.
    RestoreVerdict,
    RemoveInstruction(String),
    InstructionDefault(String),
    StopLoop(String),
    ForgetLoop(String),
}

#[derive(Default)]
pub struct ReviewPane {
    pub person: Option<Entity<TextInput>>,
    pub team: Option<Entity<TextInput>>,
    /// Each instruction's name and text, by its id.
    pub fields: HashMap<String, (Entity<TextInput>, Entity<crate::textarea::TextArea>)>,
    /// People and teams the pull requests read so far name.
    pub candidates: (Vec<String>, Vec<String>),
    asked_candidates: bool,
    subscriptions: Vec<Subscription>,
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// How a loop's row says where it stands.
pub fn loop_summary(one: &Loop) -> String {
    let runs = if one.runs == 1 { "1 run".to_string() } else { format!("{} runs", one.runs) };
    let status = match one.status {
        LoopStatus::Watching => "watching for new commits".to_string(),
        LoopStatus::Running => "reviewing".to_string(),
        LoopStatus::Approved => "done — you approved it".to_string(),
        LoopStatus::Closed => format!("done — {}", one.note.as_deref().unwrap_or("closed").to_lowercase()),
        LoopStatus::Stopped => format!("stopped{}", one.note.as_ref().map(|note| format!(" — {note}")).unwrap_or_default()),
    };
    format!("{} · {runs} · {status}", one.agent.title())
}

impl Shell {
    pub fn review_settings(&self) -> Settings {
        self.settings.values.get("review").map(Settings::from_json).unwrap_or_default()
    }

    /// Changes the review settings: on screen now, in the engine next, and what the engine
    /// kept comes back.
    fn change_review(&mut self, change: impl Fn(&mut Settings) + Send + Clone + 'static, cx: &mut Context<Self>) {
        let mut now = self.review_settings();
        change(&mut now);
        if !self.settings.values.is_object() {
            self.settings.values = json!({});
        }
        if let Some(values) = self.settings.values.as_object_mut() {
            let review = values.entry("review".to_string()).or_insert_with(|| json!({}));
            if !review.is_object() {
                *review = json!({});
            }
            if let Some(review) = review.as_object_mut() {
                now.write_into(review);
            }
        }
        self.ask_then(
            cx,
            move |api| {
                api.engine.update_review_settings(|settings| change(settings));
                api.engine.state.extra.get("settings").cloned().unwrap_or_else(|| json!({}))
            },
            |shell, values, cx| {
                shell.settings.values = values;
                cx.notify();
            },
        );
        cx.notify();
    }

    /// The pane's fields, made when it is first shown and as instructions come and go. A
    /// field's text is the user's from then on: what the settings hold is put in only once.
    pub fn sync_review_pane(&mut self, cx: &mut Context<Self>) {
        let (hint, caret, selection) = (self.palette.tertiary(), self.palette.accent, self.palette.accent.opacity(0.3));
        let field = |placeholder: &'static str, text: &str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut input = TextInput::new(placeholder, cx);
                input.colors(hint, caret, selection);
                input.set_text(text, cx);
                input
            })
        };
        if self.settings.review.person.is_none() {
            for team in [false, true] {
                let input = field(if team { "organisation/team" } else { "login" }, "", cx);
                let subscription = cx.subscribe(&input, move |this: &mut Shell, input, event: &InputEvent, cx| {
                    if let InputEvent::Submitted(name) = event {
                        this.watch(team, name.clone(), cx);
                        input.update(cx, |input, cx| input.set_text("", cx));
                    }
                });
                self.settings.review.subscriptions.push(subscription);
                if team {
                    self.settings.review.team = Some(input);
                } else {
                    self.settings.review.person = Some(input);
                }
            }
        }
        let add_ons = self.review_settings().add_ons;
        self.settings.review.fields.retain(|id, _| add_ons.iter().any(|one| one.id == *id));
        for one in &add_ons {
            if self.settings.review.fields.contains_key(&one.id) {
                continue;
            }
            let title = field("Name", &one.title, cx);
            // What the agent is told runs to several lines: Return starts a new one.
            let text = cx.new(|cx| {
                let mut area = crate::textarea::TextArea::new("What the agent is told", cx);
                area.inks = crate::textarea::Inks { placeholder: hint, caret, selection, ..Default::default() };
                area.markdown = false;
                area.max_rows = 5;
                area.return_adds_line = true;
                area.set_text(&one.text, cx);
                area
            });
            for is_title in [true, false] {
                let id = one.id.clone();
                let typed = move |this: &mut Shell, event: &InputEvent, cx: &mut Context<Shell>| {
                    if let InputEvent::Changed(value) = event {
                        let (id, value) = (id.clone(), value.clone());
                        this.change_review(
                            move |settings| {
                                if let Some(one) = settings.add_ons.iter_mut().find(|one| one.id == id) {
                                    if is_title {
                                        one.title = value.clone();
                                    } else {
                                        one.text = value.clone();
                                    }
                                }
                            },
                            cx,
                        );
                    }
                };
                let subscription = if is_title {
                    cx.subscribe(&title, move |this: &mut Shell, _, event: &InputEvent, cx| typed(this, event, cx))
                } else {
                    cx.subscribe(&text, move |this: &mut Shell, _, event: &InputEvent, cx| typed(this, event, cx))
                };
                self.settings.review.subscriptions.push(subscription);
            }
            self.settings.review.fields.insert(one.id.clone(), (title, text));
        }
        if !self.settings.review.asked_candidates {
            self.settings.review.asked_candidates = true;
            self.ask_then(
                cx,
                |api| api.engine.review_watch_candidates(),
                |shell, candidates, cx| {
                    shell.settings.review.candidates = candidates;
                    cx.notify();
                },
            );
        }
    }

    fn watch(&mut self, team: bool, name: String, cx: &mut Context<Self>) {
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        self.change_review(
            move |settings| {
                let list = if team { &mut settings.watch.teams } else { &mut settings.watch.people };
                if !list.iter().any(|each| same(each, &name)) {
                    list.push(name.clone());
                }
            },
            cx,
        );
    }

    pub fn review_pane_act(&mut self, act: ReviewPaneAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            ReviewPaneAct::Toggle(flag) => self.change_review(
                move |settings| match flag {
                    Flag::Notify => settings.notify = !settings.notify,
                    Flag::Badge => settings.badge = !settings.badge,
                    Flag::Me => settings.watch.me = !settings.watch.me,
                    Flag::Unassigned => settings.watch.unassigned = !settings.watch.unassigned,
                    Flag::LoopByDefault => settings.loop_by_default = !settings.loop_by_default,
                },
                cx,
            ),
            ReviewPaneAct::Watch { team, name } => {
                let field = if team { self.settings.review.team.clone() } else { self.settings.review.person.clone() };
                let name = match name {
                    Some(name) => name,
                    None => {
                        let Some(field) = field else { return };
                        let typed = field.read(cx).text().to_string();
                        field.update(cx, |input, cx| input.set_text("", cx));
                        typed
                    }
                };
                self.watch(team, name, cx);
            }
            ReviewPaneAct::Unwatch { team, name } => self.change_review(
                move |settings| {
                    let list = if team { &mut settings.watch.teams } else { &mut settings.watch.people };
                    list.retain(|each| *each != name);
                },
                cx,
            ),
            ReviewPaneAct::Candidates { team } => {
                let watch = self.review_settings().watch;
                let (all, watched) = if team {
                    (&self.settings.review.candidates.1, &watch.teams)
                } else {
                    (&self.settings.review.candidates.0, &watch.people)
                };
                let mut items: Vec<MenuItem> = all
                    .iter()
                    .filter(|name| !watched.iter().any(|each| same(each, name)))
                    .map(|name| MenuItem::action(name.clone(), Act::ReviewPane(ReviewPaneAct::Watch { team, name: Some(name.clone()) })))
                    .collect();
                if items.is_empty() {
                    items.push(MenuItem::Header("Nobody else is on the tracked pull requests yet".into()));
                }
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
            ReviewPaneAct::AddInstruction => {
                let id = uuid::Uuid::new_v4().hyphenated().to_string().to_uppercase();
                self.change_review(
                    move |settings| {
                        if !settings.add_ons.iter().any(|one| one.id == id) {
                            settings.add_ons.push(AddOn {
                                id: id.clone(),
                                title: "New instruction".into(),
                                text: String::new(),
                                on_by_default: false,
                            });
                        }
                    },
                    cx,
                );
            }
            ReviewPaneAct::RestoreVerdict => self.change_review(
                |settings| {
                    if !settings.add_ons.iter().any(|one| one.id == AddOn::verdict().id) {
                        settings.add_ons.insert(0, AddOn::verdict());
                    }
                },
                cx,
            ),
            ReviewPaneAct::RemoveInstruction(id) => self.change_review(move |settings| settings.add_ons.retain(|one| one.id != id), cx),
            ReviewPaneAct::InstructionDefault(id) => self.change_review(
                move |settings| {
                    if let Some(one) = settings.add_ons.iter_mut().find(|one| one.id == id) {
                        one.on_by_default = !one.on_by_default;
                    }
                },
                cx,
            ),
            // A loop is the engine's to end: it may be mid-run.
            ReviewPaneAct::StopLoop(id) => self.ask_then(
                cx,
                move |api| {
                    api.engine.stop_review_loop(&id);
                    api.engine.state.extra.get("settings").cloned().unwrap_or_else(|| json!({}))
                },
                |shell, values, cx| {
                    shell.settings.values = values;
                    cx.notify();
                },
            ),
            ReviewPaneAct::ForgetLoop(id) => {
                self.change_review(move |settings| settings.loops.retain(|one| one.id != id || one.is_active()), cx)
            }
        }
        self.sync_review_pane(cx);
        cx.notify();
    }
}

pub(crate) fn head(palette: &Palette, title: &str) -> Div {
    div()
        .px(pt(14.0))
        .pt(pt(14.0))
        .pb(pt(4.0))
        .text_size(pt(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.tertiary())
        .child(title.to_uppercase())
}

pub(crate) fn note(palette: &Palette, text: &'static str) -> Div {
    div().px(pt(14.0)).py(pt(6.0)).text_size(pt(11.5)).text_color(palette.secondary()).child(text)
}

pub(crate) fn line() -> Div {
    div().flex().items_center().gap(pt(10.0)).w_full().min_h(pt(38.0)).px(pt(14.0)).text_size(pt(13.0))
}

fn toggle(shell: &Shell, flag: Flag, on: bool, title: String, detail: Option<&'static str>, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    line()
        .id(SharedString::from(format!("review-flag-{flag:?}")))
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.04)))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(title)
                .children(detail.map(|detail| div().text_size(pt(11.0)).text_color(palette.secondary()).child(detail))),
        )
        .child(crate::settings::switch(palette, on))
        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::ReviewPane(ReviewPaneAct::Toggle(flag)), window, cx)))
        .into_any_element()
}

pub(crate) fn field_box(palette: &Palette, input: &Entity<TextInput>) -> Div {
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .h(pt(26.0))
        .px(pt(8.0))
        .rounded(pt(6.0))
        .bg(palette.primary(0.05))
        .border_1()
        .border_color(palette.primary(0.12))
        .child(input.clone())
}

/// The watched people or teams, then the field and the menu that add one.
fn watched(shell: &Shell, team: bool, names: &[String], cx: &mut Context<Shell>) -> Vec<AnyElement> {
    let palette = &shell.palette;
    let mut rows: Vec<AnyElement> = Vec::new();
    if names.is_empty() {
        rows.push(line().text_color(palette.secondary()).child("None yet").into_any_element());
    }
    for name in names {
        let gone = name.clone();
        rows.push(
            line()
                .child(icon("person").flex_none().size(pt(13.0)).text_color(palette.secondary()))
                .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                .child(
                    icon_button(palette, SharedString::from(format!("review-unwatch-{team}-{name}")), "minus", 12.0)
                        .tip(palette, "Stop watching")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run(Act::ReviewPane(ReviewPaneAct::Unwatch { team, name: gone.clone() }), window, cx)
                        })),
                )
                .into_any_element(),
        );
    }
    let input = if team { &shell.settings.review.team } else { &shell.settings.review.person };
    rows.push(
        line()
            .children(input.as_ref().map(|input| field_box(palette, input)))
            .child(pill_button(palette, SharedString::from(format!("review-watch-{team}")), None, "Add", false).on_click(
                cx.listener(move |this, _, window, cx| this.run(Act::ReviewPane(ReviewPaneAct::Watch { team, name: None }), window, cx)),
            ))
            .child(
                pill_button(
                    palette,
                    SharedString::from(format!("review-candidates-{team}")),
                    Some("chevron-down"),
                    if team { "Add a Team" } else { "Add a Contributor" },
                    false,
                )
                .on_click(
                    cx.listener(move |this, _, window, cx| this.run(Act::ReviewPane(ReviewPaneAct::Candidates { team }), window, cx)),
                ),
            )
            .into_any_element(),
    );
    rows
}

fn instruction(shell: &Shell, one: &AddOn, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let fields = shell.settings.review.fields.get(&one.id);
    let (by_default, remove) = (one.id.clone(), one.id.clone());
    let on = one.on_by_default;
    div()
        .flex()
        .flex_col()
        .gap(pt(6.0))
        .w_full()
        .px(pt(14.0))
        .py(pt(8.0))
        .text_size(pt(13.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(10.0))
                .children(fields.map(|(title, _)| field_box(palette, title)))
                .child(
                    div()
                        .id(SharedString::from(format!("review-default-{}", one.id)))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(pt(6.0))
                        .cursor_pointer()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(pt(15.0))
                                .rounded(pt(4.0))
                                .border_1()
                                .border_color(if on { palette.accent } else { palette.primary(0.3) })
                                .when(on, |this| {
                                    this.bg(palette.accent).child(icon("check").size(pt(10.0)).text_color(palette.on_accent()))
                                }),
                        )
                        .child(div().text_size(pt(12.0)).text_color(palette.secondary()).child("On by default"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run(Act::ReviewPane(ReviewPaneAct::InstructionDefault(by_default.clone())), window, cx)
                        })),
                )
                .child(
                    icon_button(palette, SharedString::from(format!("review-remove-{}", one.id)), "x", 11.0)
                        .tip(palette, "Remove this instruction")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run(Act::ReviewPane(ReviewPaneAct::RemoveInstruction(remove.clone())), window, cx)
                        })),
                ),
        )
        .children(fields.map(|(_, text)| {
            div()
                .w_full()
                .min_h(pt(54.0))
                .px(pt(8.0))
                .py(pt(6.0))
                .rounded(pt(6.0))
                .bg(palette.primary(0.05))
                .border_1()
                .border_color(palette.primary(0.12))
                .text_size(pt(12.5))
                .child(text.clone())
        }))
        .into_any_element()
}

fn loop_row(shell: &Shell, one: &Loop, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let active = one.is_active();
    let id = one.id.clone();
    let glyph = if active {
        "refresh"
    } else if one.status == LoopStatus::Approved {
        "check"
    } else {
        "circle"
    };
    line()
        .child(icon(glyph).flex_none().size(pt(13.0)).text_color(if active { palette.accent } else { palette.secondary() }))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(format!("{}#{}", one.repo, one.number))
                .child(div().truncate().text_size(pt(11.0)).text_color(palette.secondary()).child(loop_summary(one))),
        )
        .child(if active {
            pill_button(palette, SharedString::from(format!("review-loop-stop-{}", one.id)), None, "Stop", false)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.run(Act::ReviewPane(ReviewPaneAct::StopLoop(id.clone())), window, cx)),
                )
                .into_any_element()
        } else {
            icon_button(palette, SharedString::from(format!("review-loop-forget-{}", one.id)), "x", 11.0)
                .tip(palette, "Forget this loop")
                .on_click(
                    cx.listener(move |this, _, window, cx| this.run(Act::ReviewPane(ReviewPaneAct::ForgetLoop(id.clone())), window, cx)),
                )
                .into_any_element()
        })
        .into_any_element()
}

pub fn view(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let review = shell.review_settings();
    let watch = &review.watch;
    let mut list = card(palette, 12.0).flex().flex_col().w_full().py(pt(4.0));
    list = list
        .child(head(palette, "Tell me"))
        .child(toggle(shell, Flag::Notify, review.notify, "Send a notification when a watched review request arrives".into(), None, cx))
        .child(toggle(shell, Flag::Badge, review.badge, "Count them on the Git Ops tab".into(), None, cx))
        .child(note(
            palette,
            "Neither is sticky: when a request is answered or taken back, its notification is withdrawn and it leaves the count. Opening Git Ops → Pull Requests clears the count.",
        ))
        .child(head(palette, "Watch review requests for"))
        .child(toggle(
            shell,
            Flag::Me,
            watch.me,
            // The account's login, once the queue has been read with it.
            if shell.pulls.board.viewer.is_empty() { "You".into() } else { format!("You ({})", shell.pulls.board.viewer) },
            Some("The GitHub account Baboon.sh signs in with, asked directly or through one of its teams"),
            cx,
        ))
        .child(toggle(
            shell,
            Flag::Unassigned,
            watch.unassigned,
            "Pull requests with no reviewer".into(),
            Some("Open, not drafts, on the tracked repositories, with nobody asked and nobody reviewing yet"),
            cx,
        ))
        .child(head(palette, "People"))
        .children(watched(shell, false, &watch.people, cx))
        .child(head(palette, "Teams"))
        .children(watched(shell, true, &watch.teams, cx))
        .child(note(
            palette,
            "A team is its organisation and its slug, as GitHub writes it after the @ (acme/platform). Its requests are found on any repository the signed-in account can see.",
        ))
        .child(head(palette, "Standing instructions"))
        .child(note(
            palette,
            "Added after a review's first message. Each is a checkbox in the Review sheet, ticked there when “on by default” is; a review started from the Review menu takes the ones on by default.",
        ))
        .children(review.add_ons.iter().map(|one| instruction(shell, one, cx)));
    let has_verdict = review.add_ons.iter().any(|one| one.id == AddOn::verdict().id);
    list = list
        .child(
            line()
                .child(
                    pill_button(palette, "review-add-instruction", Some("plus"), "Add an Instruction", false)
                        .on_click(cx.listener(|this, _, window, cx| this.run(Act::ReviewPane(ReviewPaneAct::AddInstruction), window, cx))),
                )
                .when(!has_verdict, |this| {
                    this.child(
                        pill_button(palette, "review-restore-verdict", None, "Add “Post the verdict” Back", false).on_click(
                            cx.listener(|this, _, window, cx| this.run(Act::ReviewPane(ReviewPaneAct::RestoreVerdict), window, cx)),
                        ),
                    )
                }),
        )
        .child(head(palette, "Reviews kept going until approved"))
        .child(toggle(
            shell,
            Flag::LoopByDefault,
            review.loop_by_default,
            "Start every review with “review again until I approve” ticked".into(),
            None,
            cx,
        ));
    if review.loops.is_empty() {
        list = list.child(note(palette, "None yet. Tick the box in the Review sheet, or right-click a pull request you have reviewed."));
    }
    // The newest first.
    list = list.children(review.loops.iter().rev().map(|one| loop_row(shell, one, cx)));
    // The queue could not be read: said here, where what is watched is chosen.
    if let Some(error) = &shell.pulls.board.queue_error {
        list = list.child(
            div()
                .flex()
                .items_start()
                .gap(pt(8.0))
                .px(pt(14.0))
                .py(pt(8.0))
                .text_size(pt(12.5))
                .text_color(palette.orange())
                .child(icon("warning").size(pt(12.0)).flex_none().mt(pt(2.0)).text_color(palette.orange()))
                .child(div().min_w_0().child(error.clone())),
        );
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use baboon_core::process::Provider;

    #[test]
    fn a_loops_row_says_who_reviews_how_often_and_where_it_stands() {
        let mut one = Loop::new("acme/api", 12, Provider::ClaudeCode);
        one.runs = 1;
        assert_eq!(loop_summary(&one), "Claude Code · 1 run · watching for new commits");
        one.runs = 3;
        one.status = LoopStatus::Stopped;
        one.note = Some("Stopped by you".into());
        assert_eq!(loop_summary(&one), "Claude Code · 3 runs · stopped — Stopped by you");
        one.status = LoopStatus::Closed;
        one.note = Some("Merged".into());
        assert_eq!(loop_summary(&one), "Claude Code · 3 runs · done — merged");
        one.note = None;
        assert_eq!(loop_summary(&one), "Claude Code · 3 runs · done — closed");
    }
}

//! The Review sheet: a pull request, where its review will be, who reviews it and how.
//!
//! Starting a review is the engine's one operation (`Api::start_review`): the pull request's
//! code in its pod, then the agent's real CLI in a hosted terminal there with the skill's
//! prompt as its first message. The sheet only sets the `Run`. Loops — the same review again
//! on a new commit or a re-request — are looked at every half minute from the window's tick,
//! never from a view.

use crate::controls::pill_button;
use crate::icons::icon;
use crate::input::TextInput;
use crate::menu::MenuItem;
use crate::sheets::{boxed, card, choice, foot, label};
use crate::shell::{Act, Shell};
use crate::theme::pt;
use baboon_core::board::PlaceKind;
use baboon_core::panes::Page;
use baboon_core::process::Provider;
use baboon_core::review_settings::{AddOn, Run};
use baboon_core::reviews::ReviewerAction;
use baboon_server::api::ReviewOffer;
use gpui::{div, prelude::*, AnyElement, Context, Entity, FontWeight, SharedString, Window};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq)]
pub enum ReviewAct {
    /// Opens the sheet on a pull request of the board, by its id.
    Open(String),
    Cancel,
    /// The agent that reviews; none makes the pod and starts nothing in it.
    Agent(Option<Provider>),
    PickSkill,
    Skill(Option<String>),
    PickReviewer,
    Reviewer(ReviewerAction),
    Announce,
    KeepGoing,
    DeletePod,
    /// From a row's menu: the skill started on the pull request with no sheet.
    Quick {
        pull: String,
        skill: String,
    },
    /// The reviewer question answered: the review starts.
    Answer(ReviewerAction),
    Remember,
    CancelQuestion,
    /// Ticks a standing instruction, or takes it off this review.
    AddOn(String),
    Start,
    /// Ends the loop reviewing a pull request; its pod and what was written stay.
    StopLoop(String),
    /// Reviews a pull request again on each new commit until it is approved, with the first
    /// of the review skills.
    KeepReviewing(String),
}

/// Asked before a review started from a row's menu, when the setting says to ask and there is
/// something to do: the user on the reviewers beside the others, in their place, or nothing.
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewerQuestion {
    pub pull: String,
    pub skill: baboon_core::skills::Skill,
    pub title: String,
    /// Who is asked now, the user marked.
    pub requested: Vec<String>,
    pub remember: bool,
}

pub struct ReviewSheet {
    pub offer: ReviewOffer,
    pub agent: Option<Provider>,
    pub skill: Option<String>,
    pub reviewer: ReviewerAction,
    pub announce: bool,
    pub keep_going: bool,
    pub delete_pod: bool,
    pub starting: bool,
    pub problem: Option<String>,
    /// The agent's first message, the skill's own until it is typed over.
    pub prompt: Option<Entity<TextInput>>,
    /// What a new review pod is called.
    pub pod_name: Option<Entity<TextInput>>,
    /// The standing instructions ticked for this review.
    pub add_ons: std::collections::HashSet<String>,
    _subscriptions: Vec<gpui::Subscription>,
}

impl ReviewSheet {
    fn new(offer: ReviewOffer) -> ReviewSheet {
        // What was used last comes back: the agent, and its skill when it is still there.
        let agent = match offer.last_agent.as_deref() {
            Some("none") => None,
            Some(raw) => Provider::from_raw(raw).or(Some(Provider::ClaudeCode)),
            None => Some(offer.skills.first().map_or(Provider::ClaudeCode, |skill| skill.provider)),
        };
        let skill = offer
            .last_skill
            .clone()
            .filter(|id| offer.skills.iter().any(|skill| skill.id == *id && Some(skill.provider) == agent))
            .or_else(|| offer.skills.iter().find(|skill| Some(skill.provider) == agent).map(|skill| skill.id.clone()));
        // Asking each time is this sheet's own picker: it starts at changing nothing.
        let reviewer = if offer.reviewer == ReviewerAction::Ask { ReviewerAction::Leave } else { offer.reviewer };
        ReviewSheet {
            agent,
            skill,
            reviewer,
            announce: true,
            keep_going: offer.keep_going,
            delete_pod: offer.delete_pod_when_done,
            starting: false,
            problem: None,
            prompt: None,
            pod_name: None,
            add_ons: Default::default(),
            _subscriptions: Vec::new(),
            offer,
        }
    }

    fn skills(&self) -> impl Iterator<Item = &baboon_core::skills::Skill> {
        self.offer.skills.iter().filter(|skill| Some(skill.provider) == self.agent)
    }

    /// The skill's first message for this pull request, before anything is typed over it.
    pub fn skill_prompt(&self) -> String {
        let path = self.offer.place.as_ref().map(|(path, _)| path.as_str()).unwrap_or_default();
        self.agent
            .and(self.skill.as_ref())
            .and_then(|id| self.offer.skills.iter().find(|skill| skill.id == *id))
            .map(|skill| baboon_core::Engine::review_prompt(skill, &self.offer.entry, path))
            .unwrap_or_default()
    }

    /// Another skill, another first message: what was typed over the last one goes with it.
    fn fill_prompt(&mut self, cx: &mut Context<Shell>) {
        let text = self.skill_prompt();
        if let Some(input) = &self.prompt {
            input.update(cx, |input, cx| input.set_text(&text, cx));
        }
    }

    /// The run as the sheet stands.
    pub fn run(&self, cx: &gpui::App) -> Run {
        let own = matches!(self.offer.place, Some((_, PlaceKind::OwnWorktree)));
        // The message is final here: what the field holds, then the instructions ticked.
        let chosen: Vec<AddOn> = self.offer.add_ons.iter().filter(|add_on| self.add_ons.contains(&add_on.id)).cloned().collect();
        let message = self.prompt.as_ref().map(|input| input.read(cx).text().to_string()).unwrap_or_else(|| self.skill_prompt());
        let name = self.pod_name.as_ref().map(|input| input.read(cx).text().trim().to_string()).filter(|name| !name.is_empty());
        Run {
            agent: self.agent,
            skill: self.agent.and(self.skill.as_ref()).and_then(|id| self.offer.skills.iter().find(|skill| skill.id == *id).cloned()),
            prompt: self.agent.map(|_| AddOn::appending(&chosen, &message)),
            reviewer: self.reviewer,
            pod_name: name.filter(|_| matches!(self.offer.place, Some((_, PlaceKind::NewPod)))),
            announce: self.announce && self.agent.is_some(),
            keep_going: self.keep_going && self.agent.is_some(),
            // Somebody's own worktree is never the app's to remove.
            delete_pod_when_done: self.delete_pod && !own,
        }
    }
}

fn reviewer_title(action: ReviewerAction) -> &'static str {
    match action {
        ReviewerAction::Add => "Add me as a reviewer",
        ReviewerAction::Replace => "Replace the reviewers with me",
        ReviewerAction::Leave | ReviewerAction::Ask => "Leave the reviewers as they are",
    }
}

impl Shell {
    /// Every half minute: the loops look at their pull requests.
    pub fn reviews_tick(&mut self, cx: &mut Context<Self>) {
        let now = baboon_core::time::now_seconds();
        if !self.has_engine() || now - self.reviews_checked < 30.0 {
            return;
        }
        self.reviews_checked = now;
        let places = self.routines.places.clone();
        self.ask_then(
            cx,
            move |api| !api.advance_reviews(&places, now).is_empty(),
            |shell, changed, cx| {
                if changed {
                    shell.refresh_pulls(true, cx);
                }
            },
        );
    }

    pub fn review_act(&mut self, act: ReviewAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            ReviewAct::Open(id) => {
                let places = self.routines.places.clone();
                self.ask_then(
                    cx,
                    move |api| api.review_offer(&id, &places),
                    |shell, offer, cx| {
                        shell.review = offer.map(ReviewSheet::new);
                        shell.skills_sheet = None;
                        let (hint, caret, selection) = (shell.palette.tertiary(), shell.palette.accent, shell.palette.accent.opacity(0.3));
                        let field = |placeholder: &'static str, text: String, cx: &mut Context<Shell>| {
                            let input = cx.new(|cx| {
                                let mut input = TextInput::new(placeholder, cx);
                                input.colors(hint, caret, selection);
                                input.set_text(&text, cx);
                                input
                            });
                            let subscription = cx.subscribe(&input, |_, _, _: &crate::input::InputEvent, cx| cx.notify());
                            (input, subscription)
                        };
                        if let Some(sheet) = &shell.review {
                            let (prompt, on_prompt) =
                                field("First message: empty is a session that waits for you", sheet.skill_prompt(), cx);
                            let (name, on_name) = field("Pod name", sheet.offer.pod_name.clone(), cx);
                            let ticked =
                                sheet.offer.add_ons.iter().filter(|add_on| add_on.on_by_default).map(|add_on| add_on.id.clone()).collect();
                            if let Some(sheet) = &mut shell.review {
                                sheet.prompt = Some(prompt);
                                sheet.pod_name = Some(name);
                                sheet.add_ons = ticked;
                                sheet._subscriptions = vec![on_prompt, on_name];
                            }
                        }
                        cx.notify();
                    },
                );
                return;
            }
            ReviewAct::Cancel => self.review = None,
            ReviewAct::Quick { pull, skill } => {
                let Some(skill) = self.pulls.board.skills.iter().find(|each| each.id == skill).cloned() else { return };
                let Some(entry) = self.pulls.rows().find(|row| row.entry.id() == pull).map(|row| row.entry.clone()) else { return };
                let (action, viewer) = (self.pulls.board.reviewer, self.pulls.board.viewer.clone());
                let people = entry.people.clone().unwrap_or_default();
                if action == ReviewerAction::Ask && ReviewerAction::Replace.plan(&people, &viewer).is_some() {
                    let requested = people
                        .requested
                        .iter()
                        .map(|name| if name.eq_ignore_ascii_case(&viewer) { format!("{name} (you)") } else { name.clone() })
                        .collect();
                    self.reviewer_question = Some(ReviewerQuestion {
                        pull,
                        skill,
                        title: format!("#{} {}", entry.pr.number, entry.pr.title),
                        requested,
                        remember: false,
                    });
                } else {
                    let reviewer = if action == ReviewerAction::Ask { ReviewerAction::Leave } else { action };
                    let run = Run { agent: Some(skill.provider), skill: Some(skill), reviewer, ..Run::default() };
                    self.launch_review(pull, run, cx);
                }
            }
            ReviewAct::Answer(action) => {
                let Some(question) = self.reviewer_question.take() else { return };
                if question.remember {
                    self.ask(move |api| api.engine.update_review_settings(|settings| settings.reviewer_action = action));
                    self.pulls.board.reviewer = action;
                }
                let run = Run { agent: Some(question.skill.provider), skill: Some(question.skill), reviewer: action, ..Run::default() };
                self.launch_review(question.pull, run, cx);
            }
            ReviewAct::Remember => {
                if let Some(question) = &mut self.reviewer_question {
                    question.remember = !question.remember;
                }
            }
            ReviewAct::CancelQuestion => self.reviewer_question = None,
            ReviewAct::KeepReviewing(id) => {
                let Some(entry) = self.pulls.rows().find(|row| row.entry.id() == id).map(|row| row.entry.clone()) else { return };
                self.ask_then(
                    cx,
                    move |api| api.engine.keep_reviewing(&entry),
                    |shell, done, cx| {
                        if let Err(why) = done {
                            shell.say(why, cx);
                        }
                        shell.redraw_pulls(cx);
                    },
                );
            }
            ReviewAct::StopLoop(id) => {
                self.review = None;
                self.ask_then(cx, move |api| api.engine.stop_review_loop(&id), |shell, _, cx| shell.refresh_pulls(true, cx));
            }
            ReviewAct::PickSkill => {
                let Some(sheet) = &self.review else { return };
                let mut items: Vec<MenuItem> = sheet
                    .skills()
                    .map(|skill| {
                        let on = sheet.skill.as_deref() == Some(skill.id.as_str());
                        MenuItem::checked(
                            format!("{} — {}", skill.name, skill.source),
                            on,
                            Act::Review(ReviewAct::Skill(Some(skill.id.clone()))),
                        )
                    })
                    .collect();
                if !items.is_empty() {
                    items.push(MenuItem::Separator);
                }
                items.push(MenuItem::checked("No skill: a plain session", sheet.skill.is_none(), Act::Review(ReviewAct::Skill(None))));
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
            ReviewAct::PickReviewer => {
                let Some(sheet) = &self.review else { return };
                let items = [ReviewerAction::Leave, ReviewerAction::Add, ReviewerAction::Replace]
                    .into_iter()
                    .map(|action| {
                        MenuItem::checked(reviewer_title(action), sheet.reviewer == action, Act::Review(ReviewAct::Reviewer(action)))
                    })
                    .collect();
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
            ReviewAct::Start => self.start_review(cx),
            change => {
                let Some(sheet) = &mut self.review else { return };
                sheet.problem = None;
                match change {
                    ReviewAct::Agent(agent) => {
                        sheet.agent = agent;
                        let first = sheet.skills().next().map(|skill| skill.id.clone());
                        sheet.skill = first;
                        sheet.fill_prompt(cx);
                    }
                    ReviewAct::Skill(skill) => {
                        sheet.skill = skill;
                        sheet.fill_prompt(cx);
                    }
                    ReviewAct::AddOn(id) => {
                        if !sheet.add_ons.remove(&id) {
                            sheet.add_ons.insert(id);
                        }
                    }
                    ReviewAct::Reviewer(action) => sheet.reviewer = action,
                    ReviewAct::Announce => sheet.announce = !sheet.announce,
                    ReviewAct::KeepGoing => sheet.keep_going = !sheet.keep_going,
                    ReviewAct::DeletePod => sheet.delete_pod = !sheet.delete_pod,
                    _ => {}
                }
            }
        }
        cx.notify();
    }

    fn start_review(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = &mut self.review else { return };
        if sheet.starting || sheet.offer.unavailable.is_some() {
            return;
        }
        sheet.starting = true;
        sheet.problem = None;
        let (id, run) = (sheet.offer.entry.id(), sheet.run(cx));
        // Reviewing it is answering the request: its notification is taken back.
        self.withdraw_reviews(std::slice::from_ref(&id));
        self.launch_review(id, run, cx);
    }

    /// Starts the run and takes the window to it; why not is said in the sheet, or in one of its own.
    fn launch_review(&mut self, id: String, run: Run, cx: &mut Context<Self>) {
        let places = self.routines.places.clone();
        self.ask_then(
            cx,
            move |api| {
                let outcome = api.start_review(&id, &run, &places, baboon_core::time::now_seconds());
                // Where to take the window: the pod's tab, and the terminal the agent is in.
                let shown = outcome.place.as_ref().map(|(_, _, folder)| {
                    api.refresh_activity(true);
                    let terminal = outcome.terminal.as_deref().and_then(|id| Uuid::parse_str(id).ok());
                    (api.target_around(folder), terminal.map(|id| Page::Terminal { id }))
                });
                (outcome, shown)
            },
            |shell, (outcome, shown), cx| {
                match outcome.failure {
                    Some(why) => match &mut shell.review {
                        Some(sheet) => {
                            sheet.starting = false;
                            sheet.problem = Some(why);
                        }
                        None => {
                            shell.sheet = Some(crate::sheets::Sheet::Question(crate::sheets::Question {
                                title: "The review did not start".into(),
                                detail: why,
                                confirm: "OK".into(),
                                destructive: false,
                                act: None,
                            }))
                        }
                    },
                    None => {
                        shell.review = None;
                        if let Some((target, page)) = shown {
                            shell.selection.activate_workbench(&target);
                            shell.keep_selection();
                            if let Some(page) = page {
                                shell.panes(|layout| layout.display(&page, false, false));
                            }
                        }
                        shell.refresh_pulls(true, cx);
                    }
                }
                cx.notify();
            },
        );
    }
}

// MARK: Drawing

type Clicked = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App)>;

fn act(cx: &mut Context<Shell>, act: ReviewAct) -> Clicked {
    Box::new(cx.listener(move |this: &mut Shell, _: &gpui::ClickEvent, window, cx| this.run(Act::Review(act.clone()), window, cx)))
}

/// The reviewer question, over the dimmed window.
pub fn question_overlay(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    use crate::tip::Tipped;
    let question = shell.reviewer_question.as_ref()?;
    let palette = &shell.palette;
    let asked = if question.requested.is_empty() { "Nobody".to_string() } else { question.requested.join(", ") };
    let content = card(palette, "reviewer-question", 520.0)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(pt(14.0))
                .p(pt(20.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(pt(3.0))
                        .child(div().text_size(pt(15.0)).font_weight(FontWeight::SEMIBOLD).child("Take this review on GitHub?"))
                        .child(div().text_color(palette.secondary()).line_clamp(2).child(question.title.clone())),
                )
                .child(div().flex().flex_col().gap(pt(4.0)).child(label(palette, "Asked for a review now")).child(div().child(asked)))
                .child(
                    div()
                        .id("reviewer-remember")
                        .flex()
                        .items_center()
                        .gap(pt(8.0))
                        .cursor_pointer()
                        .child(crate::sheets::tick(palette, question.remember))
                        .child("Remember my choice")
                        .tip(palette, "Changeable later in Review Skills → When a review starts")
                        .on_click(act(cx, ReviewAct::Remember)),
                ),
        )
        .child(
            foot(palette)
                .child(pill_button(palette, "reviewer-cancel", None, "Cancel", false).on_click(act(cx, ReviewAct::CancelQuestion)))
                .child(div().flex_1())
                .child(
                    pill_button(palette, "reviewer-leave", None, "Leave as Is", false)
                        .tip(palette, "Start the review and change nothing on GitHub")
                        .on_click(act(cx, ReviewAct::Answer(ReviewerAction::Leave))),
                )
                .child(
                    pill_button(palette, "reviewer-add", None, "Add Me", false)
                        .tip(palette, "Ask you for a review too; everyone else stays asked")
                        .on_click(act(cx, ReviewAct::Answer(ReviewerAction::Add))),
                )
                .child(
                    pill_button(palette, "reviewer-replace", None, "Replace with Me", true)
                        .tip(palette, "Ask you for the review and take the request back from everyone else, teams included")
                        .on_click(act(cx, ReviewAct::Answer(ReviewerAction::Replace))),
                ),
        );
    Some(
        div()
            .id("reviewer-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::black().opacity(if palette.dark { 0.45 } else { 0.25 }))
            .child(content)
            .into_any_element(),
    )
}

/// The sheet over the dimmed window, while one is open.
pub fn overlay(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let sheet = shell.review.as_ref()?;
    let palette = &shell.palette;
    let entry = &sheet.offer.entry;

    let mut body = div().flex().flex_col().gap(pt(14.0)).px(pt(20.0)).py(pt(16.0));
    // The pull request.
    let people = entry.people.as_ref();
    let mut about = vec![format!("{}#{}", entry.slug.as_deref().unwrap_or(&entry.repo_name), entry.pr.number)];
    if let Some(author) = people.map(|people| people.author.as_str()).filter(|author| !author.is_empty()) {
        about.push(format!("by {author}"));
    }
    about.push(format!("{} → {}", entry.pr.head_ref_name, entry.pr.base_ref_name));
    body = body.child(
        div()
            .flex()
            .flex_col()
            .gap(pt(3.0))
            .child(div().text_size(pt(14.0)).font_weight(FontWeight::SEMIBOLD).child(entry.pr.title.clone()))
            .child(div().text_size(pt(11.5)).text_color(palette.secondary()).child(about.join(" · "))),
    );
    // Where.
    let place = match (&sheet.offer.unavailable, &sheet.offer.place) {
        (Some(why), _) => why.clone(),
        (None, Some((_, PlaceKind::OwnWorktree))) => {
            "In the worktree the branch is already checked out in, as it is — nothing there is moved.".into()
        }
        (None, Some((_, PlaceKind::ReviewPod))) => "In this pull request's review pod, brought to its current head first.".into(),
        (None, Some((_, PlaceKind::NewPod))) => "In a new pod on the pull request's branch, with its own worktree.".into(),
        (None, None) => "Not cloned in any project, so there is nowhere to check it out.".into(),
    };
    body = body.child(
        div().flex().flex_col().gap(pt(4.0)).child(label(palette, "Where")).child(div().text_size(pt(12.5)).child(place)).children(
            sheet.offer.place.as_ref().map(|(folder, _)| {
                div().font_family(crate::terminal::FONT).text_size(pt(11.0)).text_color(palette.secondary()).child(folder.clone())
            }),
        ),
    );
    // A new pod is named here; one that exists keeps its name.
    if let (None, Some((_, PlaceKind::NewPod)), Some(name)) = (&sheet.offer.unavailable, &sheet.offer.place, &sheet.pod_name) {
        body = body.child(div().flex().child(boxed(palette, name)));
    }
    // Who reviews.
    let mut agents = crate::controls::segmented_well(palette);
    for agent in [Provider::ClaudeCode, Provider::Codex, Provider::Droid, Provider::Crush].map(Some).into_iter().chain([None]) {
        let title = agent.map_or("Pod only", |agent| agent.title());
        let one = crate::controls::Segment {
            id: format!("review-agent-{title}").into(),
            title: title.into(),
            icon: None,
            selected: sheet.agent == agent,
        };
        let mark = agent.map(|agent| crate::workbench::sidebar::provider_mark(agent, 13.0).into_any_element());
        agents = agents.child(crate::controls::segment_led(palette, &one, false, 24.0, mark).on_click(act(cx, ReviewAct::Agent(agent))));
    }
    body = body.child(div().flex().flex_col().gap(pt(6.0)).child(label(palette, "Reviewed by")).child(div().flex().child(agents)));
    let picker = |id: &'static str, text: String| {
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(pt(6.0))
            .h(pt(28.0))
            .px(pt(10.0))
            .rounded(pt(6.0))
            .border_1()
            .border_color(palette.primary(0.14))
            .bg(palette.primary(0.04))
            .cursor_pointer()
            .hover(|style| style.bg(palette.primary(0.08)))
            .child(div().flex_1().min_w_0().truncate().child(text))
            .child(icon("chevron-down").size(pt(10.0)).text_color(palette.tertiary()))
    };
    match sheet.agent {
        None => {
            body = body.child(
                div()
                    .text_size(pt(12.0))
                    .text_color(palette.secondary())
                    .child("The pod is made and brought to the pull request's head, and opened; nothing is started in it."),
            )
        }
        Some(agent) => {
            let skill = sheet.skill.as_ref().and_then(|id| sheet.offer.skills.iter().find(|skill| skill.id == *id));
            let words = match skill {
                Some(skill) => format!("{}  {}", skill.name, skill.invocation),
                None if sheet.skills().next().is_none() => {
                    baboon_core::say::said(&format!("No {} skills on this Mac: a plain session", agent.title()))
                }
                None => "No skill: a plain session".into(),
            };
            let mut first = div().flex().flex_col().gap(pt(6.0)).child(label(palette, "First message"));
            if let Some(prompt) = &sheet.prompt {
                first = first.child(div().flex().child(boxed(palette, prompt)));
            }
            if sheet.offer.add_ons.is_empty() {
                first = first.child(
                    div()
                        .text_size(pt(11.0))
                        .text_color(palette.secondary())
                        .child("No standing instructions. Add some in Settings → Pull Request Reviews."),
                );
            }
            for (index, add_on) in sheet.offer.add_ons.iter().enumerate() {
                first = first.child(
                    choice(
                        palette,
                        &format!("review-add-on-{index}"),
                        sheet.add_ons.contains(&add_on.id),
                        true,
                        &add_on.title,
                        &add_on.text,
                    )
                    .on_click(act(cx, ReviewAct::AddOn(add_on.id.clone()))),
                );
            }
            first = first.child(
                div()
                    .id("review-edit-add-ons")
                    .text_size(pt(11.5))
                    .text_color(palette.accent)
                    .cursor_pointer()
                    .child("Edit Standing Instructions…")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.review = None;
                        let reviews = baboon_core::settings_catalog::Tab::Reviews;
                        this.run(Act::Settings(crate::settings::SettingsAct::Open(Some(reviews))), window, cx)
                    })),
            );
            body = body
                .child(div().flex().flex_col().gap(pt(6.0)).child(label(palette, "Skill")).child(picker("review-skill", words).on_click(act(cx, ReviewAct::PickSkill))))
                .child(first)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(pt(6.0))
                        .child(label(palette, "On GitHub"))
                        .child(picker("review-reviewer", reviewer_title(sheet.reviewer).into()).on_click(act(cx, ReviewAct::PickReviewer)))
                        .child(div().text_size(pt(11.0)).text_color(palette.secondary()).child(format!(
                            "Asked now: {}",
                            people.filter(|people| !people.requested.is_empty()).map_or("nobody".to_string(), |people| people.requested.join(", "))
                        ))),
                )
                .child(
                    choice(palette, "review-announce", sheet.announce, true, "Comment on the pull request that a review is in progress", "One comment, with the commit it looks at; never on your own pull request.")
                        .on_click(act(cx, ReviewAct::Announce)),
                )
                .child(
                    choice(
                        palette,
                        "review-loop",
                        sheet.keep_going,
                        true,
                        "Review again on new commits or a re-request, until I approve",
                        "Each time the author pushes after the last run, or asks for your review again, the same review runs once more in this pull request's pod.",
                    )
                    .on_click(act(cx, ReviewAct::KeepGoing)),
                );
            if sheet.keep_going && !matches!(sheet.offer.place, Some((_, PlaceKind::OwnWorktree))) {
                body = body.child(
                    choice(
                        palette,
                        "review-delete-pod",
                        sheet.delete_pod,
                        true,
                        "Delete the review pod when the loop ends",
                        "Once you approve it, or it is merged or closed: the pod's worktree is removed and what runs in it stopped.",
                    )
                    .on_click(act(cx, ReviewAct::DeletePod)),
                );
            }
        }
    }
    if let Some(kept) = &sheet.offer.looping {
        let id = kept.id.clone();
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(pt(10.0))
                .p(pt(10.0))
                .rounded(pt(8.0))
                .bg(palette.accent.opacity(0.1))
                .child(div().flex_1().text_size(pt(12.0)).child("This pull request is already reviewed again on each new commit."))
                .child(pill_button(palette, "review-stop-loop", None, "Stop Reviewing", false).on_click(act(cx, ReviewAct::StopLoop(id)))),
        );
    }
    if let Some(problem) = &sheet.problem {
        body = body.child(
            div()
                .p(pt(10.0))
                .rounded(pt(8.0))
                .bg(palette.red().opacity(0.12))
                .text_size(pt(12.0))
                .text_color(palette.red())
                .child(problem.clone()),
        );
    }
    let blocked = sheet.offer.unavailable.is_some() || sheet.starting;
    let start = match (sheet.starting, sheet.agent) {
        (true, _) => "Starting…",
        (false, None) => "Make the Pod",
        (false, Some(_)) => "Start Review",
    };
    let content =
        card(palette, "review-sheet", 560.0)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(pt(8.0))
                    .px(pt(20.0))
                    .pt(pt(16.0))
                    .child(icon("pull-request").size(pt(16.0)).text_color(palette.accent))
                    .child(div().text_size(pt(15.0)).font_weight(FontWeight::SEMIBOLD).child("Review")),
            )
            .child(div().id("review-scroll").flex_1().min_h_0().overflow_y_scroll().child(body))
            .child(
                foot(palette)
                    .child(pill_button(palette, "review-skills", None, "Review Skills…", false).on_click(
                        cx.listener(|this, _, window, cx| this.run(Act::Skills(crate::review_skills::SkillsAct::Open), window, cx)),
                    ))
                    .child(div().flex_1())
                    .child(pill_button(palette, "review-cancel", None, "Cancel", false).on_click(act(cx, ReviewAct::Cancel)))
                    .child(
                        pill_button(palette, "review-start", None, start, true)
                            .when(blocked, |this| this.opacity(0.5))
                            .when(!blocked, |this| this.on_click(act(cx, ReviewAct::Start))),
                    ),
            );
    Some(
        div()
            .id(SharedString::from("review-backdrop"))
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::black().opacity(if palette.dark { 0.45 } else { 0.25 }))
            .child(content)
            .into_any_element(),
    )
}

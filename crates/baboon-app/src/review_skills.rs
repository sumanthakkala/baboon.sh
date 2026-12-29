//! The Review Skills sheet: what the Review button on a pull request can start.
//!
//! Two lists. "In the Review menu" is what the user chose, each with the agent's first message
//! to edit; "Found on this Mac" is what the agents' own folders hold, read off the window when
//! the sheet opens and again on Rescan, never while drawing. Everything typed is written to the
//! settings as it is typed: there is no Save.

use crate::controls::{icon_button, pill_button, segment_led, segmented_well, Segment};
use crate::icons::icon;
use crate::input::{InputEvent, TextInput};
use crate::menu::MenuItem;
use crate::sheets::{boxed, card, foot, label, tick, Clicked};
use crate::shell::{Act, Shell};
use crate::theme::pt;
use crate::tip::Tipped;
use baboon_core::process::Provider;
use baboon_core::review_settings::{Settings, PLACEHOLDERS};
use baboon_core::reviews::ReviewerAction;
use baboon_core::skills::Skill;
use gpui::{div, prelude::*, AnyElement, Context, Entity, FontWeight, SharedString, Subscription, Window};

/// The agents a skill can be for.
pub const PROVIDERS: [Provider; 3] = [Provider::ClaudeCode, Provider::Codex, Provider::Crush];

#[derive(Clone, Debug, PartialEq)]
pub enum SkillsAct {
    Open,
    Done,
    /// Looks again for the agents' skills, commands and plugins.
    Rescan,
    Provider(Provider),
    /// Offers a found skill in the Review menu, or takes one out of it.
    Choose {
        id: String,
        on: bool,
    },
    PickCustom,
    /// A prompt of the user's own, for anything that is not a skill.
    AddCustom(Provider),
    PickReviewer,
    Reviewer(ReviewerAction),
    Notify,
}

/// A skill in the Review menu, with the fields that edit it.
pub struct Chosen {
    pub skill: Skill,
    /// A custom prompt is named by hand; a found skill keeps the name it came with.
    pub name: Option<Entity<TextInput>>,
    pub template: Entity<TextInput>,
    _subscriptions: Vec<Subscription>,
}

pub struct SkillsSheet {
    pub chosen: Vec<Chosen>,
    /// What the agents' folders hold; `None` while they are being read.
    pub found: Option<Vec<Skill>>,
    pub provider: Provider,
    pub filter: Entity<TextInput>,
    pub last: Option<String>,
    pub reviewer: ReviewerAction,
    pub notify: bool,
    _subscription: Subscription,
}

impl SkillsSheet {
    /// The found skills of the agent picked that the filter's words match.
    pub fn listed(&self, cx: &gpui::App) -> Vec<&Skill> {
        let query = self.filter.read(cx).text().trim().to_lowercase();
        self.found
            .iter()
            .flatten()
            .filter(|skill| skill.provider == self.provider)
            .filter(|skill| {
                query.is_empty() || [&skill.name, &skill.summary, &skill.source].iter().any(|text| text.to_lowercase().contains(&query))
            })
            .collect()
    }

    pub fn is_chosen(&self, id: &str) -> bool {
        self.chosen.iter().any(|row| row.skill.id == id)
    }
}

/// Where an agent's skills are looked for, for the sentence that says none were found.
pub fn where_it_looks(provider: Provider) -> &'static str {
    match provider {
        Provider::ClaudeCode => {
            "Claude Code looks in ~/.claude/skills, ~/.claude/commands, installed plugins and each repository’s .claude folder."
        }
        Provider::Codex => {
            "Codex looks in ~/.codex/skills, ~/.agents/skills, ~/.codex/prompts, enabled plugins and each repository’s .codex folder."
        }
        Provider::Crush => {
            "Crush looks in ~/.config/crush/skills, ~/.config/agents/skills, ~/.agents/skills, ~/.claude/skills and each repository’s .agents, .crush, .claude and .cursor skills folders."
        }
        _ => "",
    }
}

impl Shell {
    fn skill_field(
        &mut self,
        placeholder: &str,
        text: &str,
        id: Option<String>,
        cx: &mut Context<Self>,
    ) -> (Entity<TextInput>, Subscription) {
        let (hint, caret, selection) = (self.palette.tertiary(), self.palette.accent, self.palette.accent.opacity(0.3));
        let placeholder = placeholder.to_string();
        let input = cx.new(|cx| {
            let mut input = TextInput::new(placeholder, cx);
            input.colors(hint, caret, selection);
            input.set_text(text, cx);
            input
        });
        let subscription = cx.subscribe(&input, move |this: &mut Shell, _, event: &InputEvent, cx| {
            if let (InputEvent::Changed(_), Some(id)) = (event, &id) {
                this.skill_edited(id, cx);
            }
            cx.notify();
        });
        (input, subscription)
    }

    /// A chosen skill's fields were typed in: the settings hold what they say now.
    fn skill_edited(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(row) = self.skills_sheet.as_mut().and_then(|sheet| sheet.chosen.iter_mut().find(|row| row.skill.id == id)) else {
            return;
        };
        let mut updated = row.skill.clone();
        updated.prompt_template = row.template.read(cx).text().to_string();
        if let Some(name) = row.name.as_ref().map(|name| name.read(cx).text().trim().to_string()).filter(|name| !name.is_empty()) {
            updated.name = name;
        }
        if updated != row.skill {
            row.skill = updated.clone();
            self.ask(move |api| api.engine.update_review_skill(&updated));
        }
    }

    /// Makes the change, then reads the settings back; with `rescan`, the agents' folders too.
    fn skills_load(&mut self, rescan: bool, change: impl FnOnce(&mut baboon_server::api::Api) + Send + 'static, cx: &mut Context<Self>) {
        let places = self.routines.places.clone();
        if rescan {
            if let Some(sheet) = &mut self.skills_sheet {
                sheet.found = None;
            }
        }
        self.ask_then(
            cx,
            move |api| {
                change(api);
                let found = rescan.then(|| {
                    let repositories: Vec<String> = api
                        .engine
                        .state
                        .projects
                        .iter()
                        .flat_map(|project| project.repos.iter().map(|repo| project.repo_path(&repo.name)))
                        .collect();
                    baboon_core::skills::discover(&repositories, &places)
                });
                (api.engine.review_settings(), found)
            },
            |shell, (settings, found), cx| shell.skills_loaded(settings, found, cx),
        );
    }

    fn skills_loaded(&mut self, settings: Settings, found: Option<Vec<Skill>>, cx: &mut Context<Self>) {
        let Some(mut sheet) = self.skills_sheet.take() else { return };
        // A row that is still chosen keeps its fields, and whatever is being typed in them.
        let mut kept: Vec<Chosen> = std::mem::take(&mut sheet.chosen);
        for skill in &settings.skills {
            let row = match kept.iter().position(|row| row.skill.id == skill.id) {
                Some(index) => kept.remove(index),
                None => {
                    let (template, on_template) = self.skill_field("First message", &skill.prompt_template, Some(skill.id.clone()), cx);
                    let mut subscriptions = vec![on_template];
                    let name = skill.is_custom().then(|| {
                        let (name, on_name) = self.skill_field("Name", &skill.name, Some(skill.id.clone()), cx);
                        subscriptions.push(on_name);
                        name
                    });
                    Chosen { skill: skill.clone(), name, template, _subscriptions: subscriptions }
                }
            };
            sheet.chosen.push(row);
        }
        sheet.last = settings.last_skill_id.clone();
        sheet.reviewer = settings.reviewer_action;
        sheet.notify = settings.notify;
        if found.is_some() {
            sheet.found = found;
        }
        self.skills_sheet = Some(sheet);
        cx.notify();
    }

    pub fn skills_act(&mut self, act: SkillsAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            SkillsAct::Open => {
                let (filter, subscription) = self.skill_field("Filter", "", None, cx);
                self.review = None;
                self.skills_sheet = Some(SkillsSheet {
                    chosen: Vec::new(),
                    found: None,
                    provider: Provider::ClaudeCode,
                    filter,
                    last: None,
                    reviewer: ReviewerAction::Ask,
                    notify: false,
                    _subscription: subscription,
                });
                self.skills_load(true, |_| {}, cx);
            }
            SkillsAct::Done => self.skills_sheet = None,
            SkillsAct::Rescan => self.skills_load(true, |_| {}, cx),
            SkillsAct::Provider(provider) => {
                if let Some(sheet) = &mut self.skills_sheet {
                    sheet.provider = provider;
                }
            }
            SkillsAct::Choose { id, on } => {
                let Some(sheet) = &self.skills_sheet else { return };
                let skill = sheet
                    .found
                    .iter()
                    .flatten()
                    .find(|skill| skill.id == id)
                    .or_else(|| sheet.chosen.iter().map(|row| &row.skill).find(|skill| skill.id == id))
                    .cloned();
                if let Some(skill) = skill {
                    self.skills_load(false, move |api| api.engine.set_review_skill(&skill, on), cx);
                }
            }
            SkillsAct::PickCustom => {
                let items = PROVIDERS
                    .iter()
                    .map(|provider| MenuItem::action(provider.title(), Act::Skills(SkillsAct::AddCustom(*provider))))
                    .collect();
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
            SkillsAct::AddCustom(provider) => self.skills_load(
                false,
                move |api| {
                    api.engine.add_custom_review_skill(provider);
                },
                cx,
            ),
            SkillsAct::PickReviewer => {
                let Some(sheet) = &self.skills_sheet else { return };
                let items = [ReviewerAction::Ask, ReviewerAction::Add, ReviewerAction::Replace, ReviewerAction::Leave]
                    .into_iter()
                    .map(|action| MenuItem::checked(action.title(), sheet.reviewer == action, Act::Skills(SkillsAct::Reviewer(action))))
                    .collect();
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
            SkillsAct::Reviewer(action) => {
                self.skills_load(false, move |api| api.engine.update_review_settings(|s| s.reviewer_action = action), cx)
            }
            SkillsAct::Notify => self.skills_load(false, |api| api.engine.update_review_settings(|s| s.notify = !s.notify), cx),
        }
        cx.notify();
    }
}

fn act(cx: &mut Context<Shell>, act: SkillsAct) -> Clicked {
    Box::new(cx.listener(move |this, _, window, cx| this.run(Act::Skills(act.clone()), window, cx)))
}

pub fn overlay(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let sheet = shell.skills_sheet.as_ref()?;
    let palette = &shell.palette;

    // In the Review menu.
    let mut chosen = div().flex().flex_col().gap(pt(8.0)).child(
        div().flex().items_center().child(div().font_weight(FontWeight::SEMIBOLD).child("In the Review menu")).child(div().flex_1()).child(
            pill_button(palette, "skills-custom", Some("plus"), "Add Custom Prompt", false)
                .h(pt(22.0))
                .text_size(pt(11.5))
                .tip(palette, "A prompt of your own, for anything that is not a skill")
                .on_click(act(cx, SkillsAct::PickCustom)),
        ),
    );
    if sheet.chosen.is_empty() {
        chosen = chosen.child(
            div().text_color(palette.secondary()).child("Nothing yet. Switch on a skill below; it will be offered on every pull request."),
        );
    }
    for (index, row) in sheet.chosen.iter().enumerate() {
        let skill = &row.skill;
        let mut head = div().flex().items_center().gap(pt(8.0)).child(crate::workbench::sidebar::provider_mark(skill.provider, 13.0));
        head = match &row.name {
            Some(name) => head.child(div().w(pt(220.0)).child(boxed(palette, name))),
            None => head.child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(skill.name.clone())),
        };
        head = head
            .child(div().flex_1().min_w_0().truncate().text_size(pt(11.5)).text_color(palette.secondary()).child(format!(
                "{} · {}",
                skill.provider.title(),
                skill.source
            )))
            .when(sheet.last.as_deref() == Some(skill.id.as_str()), |this| {
                this.child(div().flex_none().text_size(pt(10.5)).text_color(palette.tertiary()).child("last used"))
            })
            .child(
                icon_button(palette, SharedString::from(format!("skills-out-{index}")), "minus", 13.0)
                    .tip(palette, "Take it out of the Review menu")
                    .on_click(act(cx, SkillsAct::Choose { id: skill.id.clone(), on: false })),
            );
        chosen = chosen.child(
            div()
                .flex()
                .flex_col()
                .gap(pt(6.0))
                .p(pt(10.0))
                .rounded(pt(8.0))
                .bg(palette.primary(0.04))
                .child(head)
                .child(boxed(palette, &row.template)),
        );
    }
    if !sheet.chosen.is_empty() {
        let keys: Vec<&str> = PLACEHOLDERS.iter().map(|(key, _)| *key).collect();
        let meanings: Vec<String> = PLACEHOLDERS.iter().map(|(key, meaning)| format!("{key} — {meaning}")).collect();
        chosen = chosen.child(
            div()
                .id("skills-placeholders")
                .font_family(crate::terminal::FONT)
                .text_size(pt(11.0))
                .text_color(palette.secondary())
                .child(format!("In a prompt: {}", keys.join(" ")))
                .tip(palette, meanings.join("\n")),
        );
    }

    // Found on this Mac.
    let mut providers = segmented_well(palette);
    for provider in PROVIDERS {
        let one = Segment {
            id: format!("skills-for-{}", provider.raw()).into(),
            title: provider.title().into(),
            icon: None,
            selected: sheet.provider == provider,
        };
        let mark = crate::workbench::sidebar::provider_mark(provider, 13.0).into_any_element();
        providers = providers.child(segment_led(palette, &one, false, 22.0, Some(mark)).on_click(act(cx, SkillsAct::Provider(provider))));
    }
    let mut found = div().flex().flex_col().gap(pt(8.0)).child(
        div()
            .flex()
            .items_center()
            .gap(pt(10.0))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(baboon_core::say::said("Found on this Mac")))
            .child(div().flex_1())
            .child(providers)
            .child(div().w(pt(160.0)).child(boxed(palette, &sheet.filter))),
    );
    let listed = sheet.listed(cx);
    let filter = sheet.filter.read(cx).text().trim().to_string();
    if sheet.found.is_none() {
        found = found.child(div().py(pt(14.0)).text_color(palette.secondary()).child("Looking for skills…"));
    } else if listed.is_empty() {
        let none = if filter.is_empty() {
            format!("No {} skills were found. {}", sheet.provider.title(), where_it_looks(sheet.provider))
        } else {
            format!("Nothing matches “{filter}”.")
        };
        found = found.child(div().text_color(palette.secondary()).child(none));
    } else {
        // Plain rows: a few hundred at most, and no menus in them.
        let mut list = div().flex().flex_col().rounded(pt(8.0)).bg(palette.primary(0.04));
        for (index, skill) in listed.into_iter().enumerate() {
            let on = sheet.is_chosen(&skill.id);
            list = list.child(
                div()
                    .id(SharedString::from(format!("skills-found-{index}")))
                    .flex()
                    .items_start()
                    .gap(pt(10.0))
                    .px(pt(10.0))
                    .py(pt(7.0))
                    .cursor_pointer()
                    .when(index > 0, |this| this.border_t_1().border_color(palette.primary(0.06)))
                    .hover(|style| style.bg(palette.primary(0.05)))
                    .child(div().pt(pt(1.0)).child(tick(palette, on)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(pt(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(pt(6.0))
                                    .child(
                                        div()
                                            .font_family(crate::terminal::FONT)
                                            .text_size(pt(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(if skill.invocation.is_empty() { skill.name.clone() } else { skill.invocation.clone() }),
                                    )
                                    .child(div().text_size(pt(11.0)).text_color(palette.tertiary()).child(skill.source.clone())),
                            )
                            .when(!skill.summary.is_empty(), |this| {
                                this.child(
                                    div().text_size(pt(11.5)).text_color(palette.secondary()).line_clamp(2).child(skill.summary.clone()),
                                )
                            }),
                    )
                    .on_click(act(cx, SkillsAct::Choose { id: skill.id.clone(), on: !on })),
            );
        }
        found = found.child(list);
    }

    let scanning = sheet.found.is_none();
    let content = card(palette, "skills-sheet", 720.0)
        .child(
            div()
                .flex()
                .flex_none()
                .items_start()
                .gap(pt(12.0))
                .p(pt(20.0))
                .border_b_1()
                .border_color(palette.primary(0.09))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(pt(4.0))
                        .child(div().text_size(pt(15.0)).font_weight(FontWeight::SEMIBOLD).child("Review Skills"))
                        .child(div().text_color(palette.secondary()).child(
                            "Choose what the Review button on a pull request can start. Each one opens the pull request in its own pod and starts the agent with the prompt below as its first message.",
                        )),
                )
                .child(
                    pill_button(palette, "skills-rescan", Some("refresh"), if scanning { "Looking…" } else { "Rescan" }, false)
                        .when(scanning, |this| this.opacity(0.5))
                        .when(!scanning, |this| this.on_click(act(cx, SkillsAct::Rescan)))
                        .tip(palette, "Look again for the agents’ skills, commands and plugins"),
                ),
        )
        .child(
            div()
                .id("skills-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(div().flex().flex_col().gap(pt(18.0)).p(pt(20.0)).child(chosen).child(found)),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(8.0))
                .px(pt(20.0))
                .pt(pt(12.0))
                .border_t_1()
                .border_color(palette.primary(0.09))
                .child(label(palette, "When a review starts"))
                .child(
                    div()
                        .id("skills-reviewer")
                        .flex()
                        .items_center()
                        .gap(pt(6.0))
                        .h(pt(24.0))
                        .px(pt(9.0))
                        .rounded(pt(6.0))
                        .border_1()
                        .border_color(palette.primary(0.14))
                        .bg(palette.primary(0.04))
                        .cursor_pointer()
                        .text_size(pt(12.0))
                        .child(sheet.reviewer.title())
                        .child(icon("chevron-down").size(pt(10.0)).text_color(palette.tertiary()))
                        .tip(palette, "What starting a review does to the pull request’s reviewers on GitHub")
                        .on_click(act(cx, SkillsAct::PickReviewer)),
                ),
        )
        .child(
            foot(palette)
                .border_t_0()
                .child(
                    div()
                        .id("skills-notify")
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(pt(8.0))
                        .cursor_pointer()
                        .child(tick(palette, sheet.notify))
                        .child(div().truncate().child("Notify me when a watched review is requested (Settings → Pull Request Reviews)"))
                        .on_click(act(cx, SkillsAct::Notify)),
                )
                .child(pill_button(palette, "skills-done", None, "Done", true).on_click(act(cx, SkillsAct::Done))),
        );
    Some(
        div()
            .id("skills-backdrop")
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

//! Routines: the user's named, per-project runs of a skill, by hand or on a schedule.
//!
//! A run is the agent's real CLI in a hosted terminal at the routine's repository's main
//! checkout, never an API call. The page draws what the engine's worker last handed over;
//! the schedule is looked at from the window's tick, never from this view.

use crate::controls::{card, chip, empty_state, icon_button, pill_button};
use crate::icons::icon;
use crate::input::{InputEvent, TextInput};
use crate::menu::MenuItem;
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::panes::Page;
use baboon_core::pods_page::ProjectScope;
use baboon_core::routines::{Mode, Routine, Zone};
use baboon_core::sessions::State;
use baboon_core::skills::{Places, Skill};
use gpui::{div, prelude::*, AnyElement, Context, Div, Entity, FontWeight, MouseButton, SharedString, Subscription, Window};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq)]
pub enum RoutinesAct {
    New,
    Edit(Uuid),
    Run(Uuid),
    ShowLastRun(Uuid),
    Skip(Uuid),
    Duplicate(Uuid),
    /// The Routines page with one routine's card marked: where a reminder leads.
    Show(Uuid),
    AskDelete(Uuid),
    Delete(Uuid),
    Menu(Uuid),
    // The editor's.
    Cancel,
    Save {
        run: bool,
    },
    PickProject,
    Project(Uuid),
    PickRepo,
    Repo(Option<String>),
    Agent(String),
    PickSkill,
    Skill(Option<String>),
    Scheduled(bool),
    Weekday(i64),
    Mode(Mode),
}

/// One routine as its card says it.
#[derive(Clone)]
pub struct Row {
    pub routine: Routine,
    pub project: String,
    pub repo: Option<String>,
    pub unavailable: Option<String>,
    pub state: Option<State>,
    pub next: Option<i64>,
    pub has_run: bool,
}

/// The routine being made or changed. The typed parts are in the fields; the chosen parts here.
pub struct Editor {
    pub draft: Routine,
    pub new: bool,
    pub name: Entity<TextInput>,
    /// How the skill is asked for: the skill's own invocation, or one typed by hand.
    pub invocation: Entity<TextInput>,
    /// The first message, of several lines: Return starts a new one.
    pub prompt: Entity<crate::textarea::TextArea>,
    pub time: Entity<TextInput>,
    /// The message as a run started now would send it.
    pub preview: String,
    /// What the agents can be started with in the draft's project, once found.
    pub skills: Option<Vec<Skill>>,
    pub problem: Option<String>,
    _subscriptions: Vec<Subscription>,
}

pub struct RoutinesView {
    pub rows: Vec<Row>,
    pub loaded: bool,
    pub editor: Option<Editor>,
    pub starting: std::collections::HashSet<Uuid>,
    /// The routine whose card is marked: the one just asked to be shown.
    pub highlight: Option<Uuid>,
    /// Where skills are looked for; a test gives a home of its own.
    pub places: Places,
    /// When the schedule was last looked at.
    checked: f64,
    read_at: f64,
    pub now: Option<i64>,
}

impl Default for RoutinesView {
    fn default() -> RoutinesView {
        RoutinesView {
            rows: Vec::new(),
            loaded: false,
            editor: None,
            starting: Default::default(),
            highlight: None,
            places: Places::at(std::path::PathBuf::new()),
            checked: 0.0,
            read_at: 0.0,
            now: None,
        }
    }
}

impl RoutinesView {
    pub fn now(&self) -> i64 {
        self.now.unwrap_or_else(|| baboon_core::time::now_seconds() as i64)
    }
}

fn rows(api: &baboon_server::api::Api) -> Vec<Row> {
    let engine = &api.engine;
    let now = baboon_core::time::now_seconds() as i64;
    let selected = engine.selected_project().map(|project| project.id);
    let all = engine.project_scope() == ProjectScope::All;
    engine
        .routines()
        .into_iter()
        .filter(|routine| all || Some(routine.project_id) == selected)
        .map(|routine| {
            let place = engine.routine_place(&routine);
            Row {
                project: place.as_ref().map(|(project, _, _)| project.name.clone()).unwrap_or_default(),
                repo: place.map(|(_, repo, _)| repo),
                unavailable: engine.routine_unavailable_reason(&routine),
                state: engine.routine_run_state(&routine, &api.hosting, now),
                next: routine.schedule.enabled.then(|| routine.schedule.next_after(now, Zone::Local)).flatten(),
                has_run: routine.last_terminal.as_deref().is_some_and(|id| api.hosting.store.terminal(id).is_some())
                    || routine.last_session_id.is_some(),
                routine,
            }
        })
        .collect()
}

impl Shell {
    /// Runs a change against the routines, then draws what the engine holds.
    fn routines_change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut baboon_server::api::Api) + Send + 'static) {
        self.ask_then(
            cx,
            move |api| {
                change(api);
                rows(api)
            },
            |shell, rows, cx| {
                shell.routines.rows = rows;
                shell.routines.loaded = true;
                cx.notify();
            },
        );
    }

    /// The window's tick: the schedule is looked at every half minute whatever page is showing,
    /// and the page's cards are read again while it shows.
    pub fn routines_tick(&mut self, showing: bool, cx: &mut Context<Self>) {
        if !self.has_engine() {
            return;
        }
        let now = baboon_core::time::now_seconds();
        let check = now - self.routines.checked >= 30.0;
        let read = showing && now - self.routines.read_at >= if self.routines.loaded { 5.0 } else { 0.0 };
        if !check && !read {
            return;
        }
        if check {
            self.routines.checked = now;
        }
        self.routines.read_at = now;
        let places = self.routines.places.clone();
        self.ask_then(
            cx,
            move |api| {
                let notices = if check { api.check_routines(now as i64, &places) } else { Vec::new() };
                (notices, rows(api))
            },
            |shell, (notices, rows), cx| {
                shell.routine_notices(notices);
                shell.routines.rows = rows;
                shell.routines.loaded = true;
                cx.notify();
            },
        );
    }

    fn routines_field(
        &mut self,
        placeholder: &str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<TextInput>, Subscription) {
        let (hint, caret, selection) = (self.palette.tertiary(), self.palette.accent, self.palette.accent.opacity(0.3));
        let (placeholder, text) = (placeholder.to_string(), text.to_string());
        let input = cx.new(|cx| {
            let mut input = TextInput::new(placeholder, cx);
            input.colors(hint, caret, selection);
            input.set_text(&text, cx);
            input
        });
        let subscription = cx.subscribe_in(&input, window, |this: &mut Shell, _, event: &InputEvent, window, cx| match event {
            InputEvent::Submitted(_) => this.run(Act::Routines(RoutinesAct::Save { run: false }), window, cx),
            InputEvent::Cancelled => this.run(Act::Routines(RoutinesAct::Cancel), window, cx),
            InputEvent::Changed(_) => {
                // What was wrong was said about what was typed before.
                if let Some(editor) = &mut this.routines.editor {
                    editor.problem = None;
                }
                this.preview_routine(cx);
                cx.notify()
            }
        });
        (input, subscription)
    }

    /// The draft with what is typed in its fields.
    fn typed_routine(&self, cx: &Context<Self>) -> Option<Routine> {
        let editor = self.routines.editor.as_ref()?;
        let mut draft = editor.draft.clone();
        draft.name = editor.name.read(cx).text().trim().to_string();
        draft.invocation = editor.invocation.read(cx).text().trim().to_string();
        draft.prompt = editor.prompt.read(cx).text().trim().to_string();
        if draft.prompt.is_empty() {
            draft.prompt = "{invocation}".into();
        }
        Some(draft)
    }

    /// Asks what a run started now would say, for the line under the message.
    fn preview_routine(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.typed_routine(cx) else { return };
        let id = draft.id;
        self.ask_then(
            cx,
            move |api| api.engine.routine_prompt(&draft, baboon_core::time::now_seconds() as i64, Zone::Local),
            move |shell, preview, cx| {
                if let Some(editor) = shell.routines.editor.as_mut().filter(|editor| editor.draft.id == id) {
                    if editor.preview != preview {
                        editor.preview = preview;
                        cx.notify();
                    }
                }
            },
        );
    }

    fn edit_routine(&mut self, draft: Routine, new: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (name, a) = self.routines_field("What you call it", &draft.name, window, cx);
        let (invocation, d) =
            self.routines_field(if draft.agent == "codex" { "$skill" } else { "/plugin:skill" }, &draft.invocation, window, cx);
        let (hint, caret, selection) = (self.palette.tertiary(), self.palette.accent, self.palette.accent.opacity(0.3));
        let kept = draft.prompt.clone();
        let prompt = cx.new(|cx| {
            let mut area = crate::textarea::TextArea::new("{invocation}", cx);
            area.inks = crate::textarea::Inks { placeholder: hint, caret, selection, ..Default::default() };
            area.markdown = false;
            area.max_rows = 6;
            area.return_adds_line = true;
            area.set_text(&kept, cx);
            area
        });
        let b = cx.subscribe_in(&prompt, window, |this: &mut Shell, _, event: &InputEvent, window, cx| match event {
            // ⌘Return saves; Return is a new line of the message.
            InputEvent::Submitted(_) => this.run(Act::Routines(RoutinesAct::Save { run: false }), window, cx),
            InputEvent::Cancelled => this.run(Act::Routines(RoutinesAct::Cancel), window, cx),
            InputEvent::Changed(_) => {
                if let Some(editor) = &mut this.routines.editor {
                    editor.problem = None;
                }
                this.preview_routine(cx);
                cx.notify()
            }
        });
        let (time, c) = self.routines_field("09:00", &draft.schedule.time(), window, cx);
        window.focus(&gpui::Focusable::focus_handle(&name, cx), cx);
        self.routines.editor = Some(Editor {
            draft,
            new,
            name,
            invocation,
            prompt,
            time,
            preview: String::new(),
            skills: None,
            problem: None,
            _subscriptions: vec![a, b, c, d],
        });
        self.preview_routine(cx);
        self.find_skills(cx);
    }

    /// Looks for the skills of the draft's project, off the window's thread.
    fn find_skills(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.routines.editor else { return };
        editor.skills = None;
        let project = editor.draft.project_id;
        let repositories: Vec<String> = self
            .snapshot
            .projects
            .iter()
            .find(|one| one.id == project)
            .map(|one| one.repos.iter().map(|repo| one.repo_path(&repo.name)).collect())
            .unwrap_or_default();
        let places = self.routines.places.clone();
        cx.spawn(async move |this, cx| {
            let found = cx.background_executor().spawn(async move { baboon_core::skills::discover(&repositories, &places) }).await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                if let Some(editor) = shell.routines.editor.as_mut().filter(|editor| editor.draft.project_id == project) {
                    editor.skills = Some(found);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Starts a run and shows its terminal in the tab of the folder it runs in.
    fn run_routine(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if !self.routines.starting.insert(id) {
            return;
        }
        // Run by hand: the reminder standing on it is answered.
        self.withdraw_routine(id);
        let places = self.routines.places.clone();
        self.ask_then(
            cx,
            move |api| {
                let now = baboon_core::time::now_seconds() as i64;
                let problem = api.engine.run_routine(id, false, &mut api.hosting, &places, now, Zone::Local);
                api.hosting.take_shown();
                let shown = match problem {
                    Some(_) => None,
                    None => {
                        api.refresh_activity(true);
                        last_run_page(api, id)
                    }
                };
                (shown, rows(api))
            },
            move |shell, (shown, rows), cx| {
                shell.routines.starting.remove(&id);
                shell.routines.rows = rows;
                if let Some((target, page)) = shown {
                    shell.selection.activate_workbench(&target);
                    shell.keep_selection();
                    shell.panes(|layout| layout.display(&page, false, false));
                }
                cx.notify();
            },
        );
    }

    pub fn routines_act(&mut self, act: RoutinesAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            RoutinesAct::New => {
                let Some(project) = self.snapshot.selected().or(self.snapshot.projects.first()) else { return };
                let draft = Routine::new("", project.id);
                self.edit_routine(draft, true, window, cx);
            }
            RoutinesAct::Edit(id) => {
                let Some(row) = self.routines.rows.iter().find(|row| row.routine.id == id) else { return };
                let draft = row.routine.clone();
                self.edit_routine(draft, false, window, cx);
            }
            RoutinesAct::Run(id) => self.run_routine(id, cx),
            RoutinesAct::ShowLastRun(id) => {
                self.ask_then(
                    cx,
                    move |api| last_run_page(api, id),
                    |shell, shown, cx| {
                        if let Some((target, page)) = shown {
                            shell.selection.activate_workbench(&target);
                            shell.keep_selection();
                            shell.panes(|layout| layout.display(&page, false, false));
                            cx.notify();
                        }
                    },
                );
            }
            RoutinesAct::Skip(id) => {
                self.withdraw_routine(id);
                self.routines_change(cx, move |api| api.engine.skip_due_routine(id))
            }
            RoutinesAct::Duplicate(id) => self.routines_change(cx, move |api| {
                api.engine.duplicate_routine(id);
            }),
            RoutinesAct::Show(id) => {
                // Scoped so the routine is on the page: its project, when one project shows.
                let project = self.routines.rows.iter().find(|row| row.routine.id == id).map(|row| row.routine.project_id);
                if let Some(project) = project.filter(|project| {
                    self.snapshot.scope != baboon_core::pods_page::ProjectScope::All && self.snapshot.selected_project != Some(*project)
                }) {
                    self.run(Act::SelectProject(project), window, cx);
                }
                self.routines.highlight = Some(id);
                self.run(Act::SetKind(baboon_core::pods_page::PodKind::Routines), window, cx);
                return;
            }
            RoutinesAct::AskDelete(id) => {
                let items = vec![
                    MenuItem::Header("The routine and its schedule go. Its past runs stay in Past Sessions.".into()),
                    MenuItem::action("Delete Routine", Act::Routines(RoutinesAct::Delete(id))),
                ];
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
            RoutinesAct::Delete(id) => {
                if self.routines.editor.as_ref().is_some_and(|editor| editor.draft.id == id) {
                    self.routines.editor = None;
                }
                self.withdraw_routine(id);
                self.routines_change(cx, move |api| api.engine.delete_routine(id));
            }
            RoutinesAct::Menu(id) => {
                let Some(row) = self.routines.rows.iter().find(|row| row.routine.id == id) else { return };
                let mut items = vec![MenuItem::action("Run Now", Act::Routines(RoutinesAct::Run(id)))];
                if row.has_run {
                    items.push(MenuItem::action("Show Last Run", Act::Routines(RoutinesAct::ShowLastRun(id))));
                }
                if row.routine.due.is_some() {
                    items.push(MenuItem::action("Skip This Time", Act::Routines(RoutinesAct::Skip(id))));
                }
                items.push(MenuItem::Separator);
                items.push(MenuItem::action("Edit…", Act::Routines(RoutinesAct::Edit(id))));
                items.push(MenuItem::action("Duplicate", Act::Routines(RoutinesAct::Duplicate(id))));
                items.push(MenuItem::Separator);
                items.push(MenuItem::action("Delete…", Act::Routines(RoutinesAct::AskDelete(id))));
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
            RoutinesAct::Cancel => self.routines.editor = None,
            RoutinesAct::Save { run } => {
                let Some(mut draft) = self.typed_routine(cx) else { return };
                let Some(editor) = &mut self.routines.editor else { return };
                // A skill's own invocation typed over is no longer that skill's.
                if draft.skill_id.is_some()
                    && editor.skills.as_ref().is_some_and(|skills| {
                        skills
                            .iter()
                            .find(|skill| Some(&skill.id) == draft.skill_id.as_ref())
                            .is_some_and(|skill| skill.invocation != draft.invocation)
                    })
                {
                    draft.skill_id = None;
                    draft.skill_name = None;
                }
                let typed = editor.time.read(cx).text().trim().to_string();
                let time = typed.split_once(':').and_then(|(hour, minute)| Some((hour.parse::<i64>().ok()?, minute.parse::<i64>().ok()?)));
                let problem = match time {
                    _ if draft.name.is_empty() => Some("Give it a name".to_string()),
                    Some((hour, minute)) if (0..24).contains(&hour) && (0..60).contains(&minute) => {
                        draft.schedule.hour = hour;
                        draft.schedule.minute = minute;
                        None
                    }
                    _ => Some(format!("“{typed}” is not a time: write it as 09:00")),
                };
                if problem.is_some() {
                    editor.problem = problem;
                    cx.notify();
                    return;
                }
                let id = draft.id;
                self.routines.editor = None;
                self.routines_change(cx, move |api| api.engine.save_routine(&draft, baboon_core::time::now_seconds() as i64));
                if run {
                    self.run_routine(id, cx);
                }
            }
            RoutinesAct::PickProject => {
                let Some(editor) = &self.routines.editor else { return };
                let chosen = editor.draft.project_id;
                let items = self
                    .snapshot
                    .projects
                    .iter()
                    .map(|project| {
                        MenuItem::checked(project.name.clone(), project.id == chosen, Act::Routines(RoutinesAct::Project(project.id)))
                    })
                    .collect();
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
            RoutinesAct::Project(id) => {
                let Some(editor) = &mut self.routines.editor else { return };
                if editor.draft.project_id != id {
                    editor.draft.project_id = id;
                    editor.draft.repo_name = None;
                    self.find_skills(cx);
                }
            }
            RoutinesAct::PickRepo => {
                let Some(editor) = &self.routines.editor else { return };
                let Some(project) = self.snapshot.projects.iter().find(|project| project.id == editor.draft.project_id) else { return };
                let chosen = editor.draft.repo_name.clone();
                let mut items = vec![
                    MenuItem::checked("The first repository", chosen.is_none(), Act::Routines(RoutinesAct::Repo(None))),
                    MenuItem::Separator,
                ];
                for repo in &project.repos {
                    items.push(MenuItem::checked(
                        repo.name.clone(),
                        chosen.as_deref() == Some(repo.name.as_str()),
                        Act::Routines(RoutinesAct::Repo(Some(repo.name.clone()))),
                    ));
                }
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
            RoutinesAct::Repo(name) => {
                if let Some(editor) = &mut self.routines.editor {
                    editor.draft.repo_name = name;
                }
                self.preview_routine(cx);
            }
            RoutinesAct::Agent(agent) => {
                if let Some(editor) = &mut self.routines.editor {
                    if editor.draft.agent != agent {
                        // A skill is one agent's: another agent starts from the message alone.
                        editor.draft.agent = agent;
                        editor.draft.skill_id = None;
                        editor.draft.skill_name = None;
                        editor.draft.invocation = String::new();
                        editor.invocation.update(cx, |input, cx| input.set_text("", cx));
                    }
                }
                self.preview_routine(cx);
            }
            RoutinesAct::PickSkill => {
                let Some(editor) = &self.routines.editor else { return };
                let chosen = editor.draft.skill_id.clone();
                let mut items = vec![
                    MenuItem::checked("No skill — only the message", chosen.is_none(), Act::Routines(RoutinesAct::Skill(None))),
                    MenuItem::Separator,
                ];
                match &editor.skills {
                    None => items.push(MenuItem::Header("Looking for skills…".into())),
                    Some(skills) => {
                        for skill in skills.iter().filter(|skill| skill.provider.raw() == editor.draft.agent) {
                            let title = format!("{} · {}", skill.name, skill.source);
                            items.push(MenuItem::checked(
                                title,
                                chosen.as_deref() == Some(skill.id.as_str()),
                                Act::Routines(RoutinesAct::Skill(Some(skill.id.clone()))),
                            ));
                        }
                    }
                }
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
            RoutinesAct::Skill(id) => {
                let Some(editor) = &mut self.routines.editor else { return };
                let skill = id.and_then(|id| editor.skills.as_ref()?.iter().find(|skill| skill.id == id).cloned());
                editor.draft.skill_id = skill.as_ref().map(|skill| skill.id.clone());
                editor.draft.skill_name = skill.as_ref().map(|skill| skill.name.clone());
                editor.draft.invocation = skill.as_ref().map(|skill| skill.invocation.clone()).unwrap_or_default();
                let invocation = editor.draft.invocation.clone();
                editor.invocation.update(cx, |input, cx| input.set_text(&invocation, cx));
                if let Some(skill) = skill.filter(|_| editor.name.read(cx).text().trim().is_empty()) {
                    editor.name.update(cx, |input, cx| input.set_text(&skill.name, cx));
                }
                self.preview_routine(cx);
            }
            RoutinesAct::Scheduled(on) => {
                if let Some(editor) = &mut self.routines.editor {
                    editor.draft.schedule.enabled = on;
                }
            }
            RoutinesAct::Weekday(day) => {
                if let Some(editor) = &mut self.routines.editor {
                    let days = &mut editor.draft.schedule.weekdays;
                    match days.iter().position(|one| *one == day) {
                        Some(index) => drop(days.remove(index)),
                        None => days.push(day),
                    }
                    days.sort();
                }
            }
            RoutinesAct::Mode(mode) => {
                if let Some(editor) = &mut self.routines.editor {
                    editor.draft.schedule.mode = mode;
                }
            }
        }
        cx.notify();
    }
}

/// The tab and page of a routine's last run: its terminal while that is open, else its conversation.
fn last_run_page(api: &baboon_server::api::Api, id: Uuid) -> Option<(baboon_core::panes::Target, Page)> {
    let routine = api.engine.routine(id)?;
    let (_, _, path) = api.engine.routine_place(&routine)?;
    let target = api.target_around(&path);
    let terminal =
        routine.last_terminal.as_deref().filter(|id| api.hosting.store.terminal(id).is_some()).and_then(|id| Uuid::parse_str(id).ok());
    match (terminal, routine.last_session_id) {
        (Some(id), _) => Some((target, Page::Terminal { id })),
        (None, Some(session)) => Some((target, Page::Agent { id: session })),
        _ => None,
    }
}

// MARK: Drawing

fn detail(palette: &Palette, glyph: &'static str, text: String, mono: bool) -> Div {
    div()
        .flex()
        .items_center()
        .gap(pt(7.0))
        .text_size(pt(11.5))
        .text_color(palette.secondary())
        .child(icon(glyph).size(pt(11.0)).text_color(palette.tertiary()))
        .child(div().flex_1().min_w_0().truncate().when(mono, |this| this.font_family("Menlo")).child(text))
}

fn routine_card(shell: &Shell, row: &Row, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let routine = &row.routine;
    let id = routine.id;
    let now = shell.routines.now();
    let schedule = &routine.schedule;
    let schedule_line = if !schedule.enabled {
        "Not scheduled · runs when you click Run".to_string()
    } else {
        let mut line = format!("{} · {}", schedule.summary(), if schedule.mode == Mode::Remind { "reminds you" } else { "runs by itself" });
        if let Some(next) = row.next {
            line += &format!(" · next {} {}", baboon_core::routines::day_text(next, Zone::Local), schedule.time());
        }
        line
    };
    let last = match routine.last_run_at {
        None => "Never run".to_string(),
        Some(at) => match crate::graph::ago(now, at).as_str() {
            "now" => "Ran just now".to_string(),
            other => format!("Ran {other} ago"),
        },
    };
    let mut head = div()
        .flex()
        .items_center()
        .gap(pt(8.0))
        .children(
            baboon_core::process::Provider::from_raw(&routine.agent)
                .map(|provider| crate::workbench::sidebar::provider_mark(provider, 14.0)),
        )
        .child(div().flex_1().min_w_0().truncate().text_size(pt(14.0)).font_weight(FontWeight::SEMIBOLD).child(routine.name.clone()));
    if routine.due.is_some() {
        head = head.child(chip("Due", palette.accent));
    }
    if let Some(state) = row.state {
        let (title, tint) = match state {
            State::Working => ("Working", palette.accent),
            State::Waiting => ("Waiting for you", palette.orange()),
            State::Ended => ("Done", palette.secondary()),
        };
        head = head.child(chip(title, tint));
    }
    let able = row.unavailable.is_none();
    let starting = shell.routines.starting.contains(&id);
    let mut actions = div().flex().items_center().gap(pt(8.0)).child(
        pill_button(palette, format!("routine-run-{id}"), Some(if starting { "clock" } else { "play" }), "Run", true)
            .when(!able, |this| this.opacity(0.4))
            .when(able, |this| {
                this.on_click(cx.listener(move |this, _, window, cx| this.run(Act::Routines(RoutinesAct::Run(id)), window, cx)))
            }),
    );
    if row.has_run {
        actions = actions.child(
            div()
                .id(SharedString::from(format!("routine-last-{id}")))
                .text_size(pt(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.accent)
                .cursor_pointer()
                .child("Show Last Run")
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Routines(RoutinesAct::ShowLastRun(id)), window, cx))),
        );
    }
    actions = actions
        .child(div().flex_1())
        .child(div().text_size(pt(11.0)).text_color(palette.tertiary()).child(last))
        .child(
            icon_button(palette, format!("routine-edit-{id}"), "gear", 22.0)
                .tip(palette, "Edit this routine…")
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Routines(RoutinesAct::Edit(id)), window, cx))),
        )
        .child(
            icon_button(palette, format!("routine-more-{id}"), "more", 22.0)
                .tip(palette, "More for this routine")
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Routines(RoutinesAct::Menu(id)), window, cx))),
        );
    card(palette, 14.0)
        .id(SharedString::from(format!("routine-{id}")))
        .flex()
        .flex_col()
        .gap(pt(8.0))
        .w(pt(360.0))
        .min_h(pt(150.0))
        .p(pt(14.0))
        .when(routine.due.is_some() || shell.routines.highlight == Some(id), |this| this.border_color(palette.accent.opacity(0.8)))
        .when(shell.routines.highlight == Some(id), |this| this.border_2())
        .child(head)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(pt(3.0))
                .child(detail(
                    palette,
                    "play",
                    if routine.invocation.is_empty() { "Your own message".into() } else { routine.invocation.clone() },
                    true,
                ))
                .child(detail(
                    palette,
                    "folder",
                    row.repo.as_ref().map_or("Nowhere to run".to_string(), |repo| format!("{repo} · main checkout")),
                    false,
                ))
                .child(detail(palette, "clock", schedule_line, false)),
        )
        .child(div().flex_1())
        .children(
            row.unavailable.clone().or(routine.note.clone()).map(|note| div().text_size(pt(11.0)).text_color(palette.orange()).child(note)),
        )
        .child(actions)
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, window, cx| this.run(Act::Routines(RoutinesAct::Menu(id)), window, cx)),
        )
        .into_any_element()
}

fn labelled(palette: &Palette, label: &'static str, content: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap(pt(12.0))
        .child(div().flex_none().w(pt(92.0)).text_size(pt(12.5)).text_color(palette.secondary()).child(label))
        .child(div().flex_1().min_w_0().child(content))
}

fn boxed(palette: &Palette, input: &Entity<TextInput>) -> Div {
    div()
        .w_full()
        .min_h(pt(28.0))
        .px(pt(8.0))
        .py(pt(4.0))
        .rounded(pt(6.0))
        .border_1()
        .border_color(palette.primary(0.14))
        .bg(palette.primary(0.04))
        .text_size(pt(13.0))
        .child(input.clone())
}

fn choice(shell: &Shell, id: &'static str, title: String, act: RoutinesAct, cx: &mut Context<Shell>) -> gpui::Stateful<Div> {
    let palette = &shell.palette;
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
        .text_size(pt(13.0))
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.08)))
        .child(div().flex_1().min_w_0().truncate().child(title))
        .child(icon("chevron-down").size(pt(10.0)).text_color(palette.tertiary()))
        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Routines(act.clone()), window, cx)))
}

fn toggle(shell: &Shell, id: String, title: &'static str, on: bool, act: RoutinesAct, cx: &mut Context<Shell>) -> gpui::Stateful<Div> {
    let palette = &shell.palette;
    div()
        .id(SharedString::from(id))
        .flex()
        .items_center()
        .justify_center()
        .h(pt(26.0))
        .px(pt(10.0))
        .rounded(pt(6.0))
        .text_size(pt(12.0))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .when(on, |this| this.bg(palette.accent).text_color(palette.on_accent()))
        .when(!on, |this| this.bg(palette.primary(0.07)).text_color(palette.secondary()))
        .child(title)
        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Routines(act.clone()), window, cx)))
}

fn editor(shell: &Shell, editor: &Editor, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let draft = &editor.draft;
    let project = shell.snapshot.projects.iter().find(|project| project.id == draft.project_id);
    let repo = draft.repo_name.clone().or_else(|| project.and_then(|project| project.repos.first().map(|repo| repo.name.clone())));
    let mut agents = div().flex().gap(pt(6.0));
    for (raw, title) in [("claudeCode", "Claude Code"), ("codex", "Codex"), ("droid", "Droid"), ("crush", "Crush")] {
        agents = agents.child(toggle(shell, format!("routine-agent-{raw}"), title, draft.agent == raw, RoutinesAct::Agent(raw.into()), cx));
    }
    let skill = match (&draft.skill_name, draft.invocation.is_empty()) {
        (Some(name), _) => name.clone(),
        (None, false) => draft.invocation.clone(),
        (None, true) => "No skill — only the message below".to_string(),
    };
    let mut days = div().flex().gap(pt(5.0));
    for (day, title) in [(2, "Mon"), (3, "Tue"), (4, "Wed"), (5, "Thu"), (6, "Fri"), (7, "Sat"), (1, "Sun")] {
        days = days.child(toggle(
            shell,
            format!("routine-day-{day}"),
            title,
            draft.schedule.weekdays.contains(&day),
            RoutinesAct::Weekday(day),
            cx,
        ));
    }
    let scheduled = draft.schedule.enabled;
    let mut form = card(palette, 14.0)
        .flex()
        .flex_col()
        .gap(pt(12.0))
        .w_full()
        .max_w(pt(720.0))
        .mx_auto()
        .p(pt(20.0))
        .child(div().text_size(pt(17.0)).font_weight(FontWeight::SEMIBOLD).child(if editor.new { "New Routine" } else { "Edit Routine" }))
        .child(div().text_size(pt(12.0)).text_color(palette.secondary()).child(
            "Something you have an agent do again and again. Each run is a new session in a terminal at the repository's main checkout, started with the message below.",
        ))
        .child(labelled(palette, "Name", boxed(palette, &editor.name)))
        .child(labelled(palette, "Project", choice(shell, "routine-project", project.map_or("No project".to_string(), |project| project.name.clone()), RoutinesAct::PickProject, cx)))
        .child(labelled(palette, "Runs in", choice(shell, "routine-repo", repo.map_or("No repository".to_string(), |repo| format!("{repo} · its main checkout")), RoutinesAct::PickRepo, cx)))
        .child(labelled(palette, "Agent", agents))
        .child(labelled(palette, "Skill", choice(shell, "routine-skill", skill, RoutinesAct::PickSkill, cx)));
    form = form.child(labelled(
        palette,
        "Asked for as",
        div()
            .flex()
            .items_center()
            .gap(pt(8.0))
            .child(div().w(pt(260.0)).font_family("Menlo").child(boxed(palette, &editor.invocation)))
            .child(div().text_size(pt(11.0)).text_color(palette.tertiary()).child("{invocation} in the message")),
    ));
    form = form
        .child(labelled(
            palette,
            "First message",
            div()
                .w_full()
                .min_h(pt(44.0))
                .px(pt(8.0))
                .py(pt(4.0))
                .rounded(pt(6.0))
                .border_1()
                .border_color(palette.primary(0.14))
                .bg(palette.primary(0.04))
                .font_family("Menlo")
                .text_size(pt(12.5))
                .child(editor.prompt.clone()),
        ))
        .child(labelled(
            palette,
            "",
            div()
                .text_size(pt(11.0))
                .text_color(palette.tertiary())
                .child("In the message: {invocation} {project} {repo} {path} {repos} {root} {date} {last_run}"),
        ))
        .children((!editor.preview.is_empty()).then(|| {
            labelled(
                palette,
                "",
                div()
                    .text_size(pt(11.0))
                    .text_color(palette.tertiary())
                    .line_clamp(3)
                    .child(format!("Today it would say: {}", editor.preview)),
            )
        }))
        .child(labelled(
            palette,
            "Schedule",
            div()
                .flex()
                .gap(pt(6.0))
                .child(toggle(shell, "routine-unscheduled".into(), "Only when I click Run", !scheduled, RoutinesAct::Scheduled(false), cx))
                .child(toggle(shell, "routine-scheduled".into(), "On a schedule", scheduled, RoutinesAct::Scheduled(true), cx)),
        ));
    if scheduled {
        form = form
            .child(labelled(palette, "At", div().w(pt(90.0)).child(boxed(palette, &editor.time))))
            .child(labelled(palette, "On", days))
            .child(labelled(
                palette,
                "When it is time",
                div()
                    .flex()
                    .gap(pt(6.0))
                    .child(toggle(
                        shell,
                        "routine-remind".into(),
                        "Remind me",
                        draft.schedule.mode == Mode::Remind,
                        RoutinesAct::Mode(Mode::Remind),
                        cx,
                    ))
                    .child(toggle(
                        shell,
                        "routine-run-itself".into(),
                        "Run by itself",
                        draft.schedule.mode == Mode::Run,
                        RoutinesAct::Mode(Mode::Run),
                        cx,
                    )),
            ))
            .child(labelled(
                palette,
                "",
                div().text_size(pt(11.0)).text_color(palette.tertiary()).child(format!(
                    "A time the Mac was asleep or the app was closed for still counts for {} hours after it.",
                    baboon_core::routines::Schedule::GRACE / 3600
                )),
            ));
    }
    if let Some(problem) = &editor.problem {
        form = form.child(div().text_size(pt(12.0)).text_color(palette.red()).child(problem.clone()));
    }
    let id = draft.id;
    let act = |act: RoutinesAct| {
        cx.listener(move |this: &mut Shell, _: &gpui::ClickEvent, window, cx| this.run(Act::Routines(act.clone()), window, cx))
    };
    form.child(
        div()
            .flex()
            .items_center()
            .gap(pt(8.0))
            .pt(pt(4.0))
            .when(!editor.new, |this| {
                this.child(pill_button(palette, "routine-delete", None, "Delete…", false).on_click(act(RoutinesAct::AskDelete(id))))
            })
            .child(div().flex_1())
            .child(pill_button(palette, "routine-cancel", None, "Cancel", false).on_click(act(RoutinesAct::Cancel)))
            .child(
                pill_button(palette, "routine-save-run", Some("play"), "Save and Run", false)
                    .on_click(act(RoutinesAct::Save { run: true })),
            )
            .child(pill_button(palette, "routine-save", None, "Save", true).on_click(act(RoutinesAct::Save { run: false }))),
    )
}

/// What the Pods page shows under its Routines kind.
pub fn content(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.routines;
    if let Some(open) = &view.editor {
        return div().flex().flex_col().w_full().child(editor(shell, open, cx));
    }
    let new = pill_button(palette, "routine-new", Some("plus"), "New Routine", true)
        .on_click(cx.listener(|this, _, window, cx| this.run(Act::Routines(RoutinesAct::New), window, cx)));
    if shell.snapshot.projects.is_empty() {
        return div().w_full().child(empty_state(
            palette,
            "clock",
            "Routines run in a project",
            "Add a project first; a routine starts an agent in one of its repositories.",
            None,
        ));
    }
    let query = shell.search.trim().to_lowercase();
    let shown: Vec<&Row> = view
        .rows
        .iter()
        .filter(|row| {
            query.is_empty() || row.routine.name.to_lowercase().contains(&query) || row.routine.invocation.to_lowercase().contains(&query)
        })
        .collect();
    if view.rows.is_empty() {
        return div().w_full().child(empty_state(
            palette,
            "clock",
            "No routines yet",
            "A routine is something you have an agent do again and again: a named run of a skill in one repository, started by hand or on a schedule. Each run is a real session in a terminal.",
            Some(new.into_any_element()),
        ));
    }
    let due = view.rows.iter().filter(|row| row.routine.due.is_some()).count();
    let mut body = div().flex().flex_col().gap(pt(14.0)).w_full().child(
        div()
            .flex()
            .items_center()
            .gap(pt(10.0))
            .child(div().text_size(pt(12.5)).text_color(palette.secondary()).child(format!(
                "{} routine{}{}",
                view.rows.len(),
                if view.rows.len() == 1 { "" } else { "s" },
                if due > 0 { format!(" · {due} due") } else { String::new() }
            )))
            .child(div().flex_1())
            .child(new),
    );
    if shown.is_empty() {
        return body.child(
            div()
                .pt(pt(40.0))
                .w_full()
                .flex()
                .justify_center()
                .text_color(palette.secondary())
                .child(format!("No routines match “{}”", shell.search.trim())),
        );
    }
    // One section per project when every project is in scope.
    let all = shell.snapshot.scope == ProjectScope::All;
    let mut projects: Vec<&str> = Vec::new();
    for row in &shown {
        if !projects.contains(&row.project.as_str()) {
            projects.push(&row.project);
        }
    }
    for project in projects {
        if all {
            body = body.child(div().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).child(if project.is_empty() {
                "No project".to_string()
            } else {
                project.to_string()
            }));
        }
        let mut grid = div().flex().flex_wrap().gap(pt(12.0)).w_full();
        for row in shown.iter().filter(|row| row.project == project) {
            grid = grid.child(routine_card(shell, row, cx));
        }
        body = body.child(grid);
    }
    body
}

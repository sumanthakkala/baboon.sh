//! A session's conversation: its log folded into turns — what was asked, the steps the agent
//! took, what it answered — and, for a session hosted here, a line to steer it with.
//!
//! The log is read off the interface's thread, appended to rather than read again, and folded
//! there; replies are cut into Markdown blocks there too. The page is a lazy list: a row is
//! laid out when it comes on screen, and a change to the rows is spliced in so that what is
//! being read does not move.

use crate::controls::{empty_state, pill_button};
use crate::icons::icon;
use crate::markdown::{self, Block};
use crate::shell::{Act, Shell};
use crate::textarea::TextArea;
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::changes::{Line, LineKind};
use baboon_core::conversation::{self as model, Item, PatchChange, Step, StepStatus, ToolDetail, Turn};
use baboon_core::models::Worktree;
use baboon_core::process::Provider;
use baboon_core::sessions::{Session, State};
use baboon_core::transcript::{self, Entry};
use gpui::{
    div, list, prelude::*, px, AnyElement, App, Context, Div, Entity, FontWeight, ListAlignment, ListState, SharedString, WeakEntity,
    Window,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// What was read of a log, ready to draw.
#[derive(Default)]
pub struct Read {
    pub turns: Vec<Turn>,
    /// A reply's blocks, by its entry id.
    pub replies: HashMap<String, Vec<Block>>,
}

/// One row of the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    /// A turn's first line: what was asked.
    Head(usize),
    /// One thing in a turn.
    Item(usize, usize),
}

pub struct Talk {
    pub read: Arc<Read>,
    pub rows: Arc<Vec<Row>>,
    keys: Vec<String>,
    pub list: ListState,
    /// Turns folded to their first line.
    pub folded: HashSet<String>,
    /// Steps opened to their detail.
    pub opened: HashSet<String>,
    /// What is being typed to the agent: several lines, Return sends, Shift-Return a new line.
    pub message: Entity<TextArea>,
    /// The log as read so far; taken while a read is under way.
    snapshot: Option<transcript::Snapshot>,
    pub loaded: bool,
}

fn row_key(read: &Read, row: Row) -> String {
    match row {
        Row::Head(turn) => format!("head:{}", read.turns[turn].id),
        Row::Item(turn, item) => format!("item:{}", read.turns[turn].items[item].id()),
    }
}

/// The rows of what was read, a folded turn giving only its first line.
pub fn rows(read: &Read, folded: &HashSet<String>) -> Vec<Row> {
    let mut out = Vec::new();
    for (index, turn) in read.turns.iter().enumerate() {
        out.push(Row::Head(index));
        if !folded.contains(&turn.id) {
            out.extend((0..turn.items.len()).map(|item| Row::Item(index, item)));
        }
    }
    out
}

/// Where two lists of row keys differ: the range of the old one to replace, and with how many.
pub fn splice(old: &[String], new: &[String]) -> Option<(std::ops::Range<usize>, usize)> {
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    if prefix == old.len() && prefix == new.len() {
        return None;
    }
    let suffix = old[prefix..].iter().rev().zip(new[prefix..].iter().rev()).take_while(|(a, b)| a == b).count();
    Some((prefix..old.len() - suffix, new.len() - suffix - prefix))
}

impl Talk {
    /// Puts new rows in place of the old, leaving what did not change where it is.
    fn set_rows(&mut self) {
        let rows = rows(&self.read, &self.folded);
        let keys: Vec<String> = rows.iter().map(|row| row_key(&self.read, *row)).collect();
        match splice(&self.keys, &keys) {
            Some((range, count)) => self.list.splice(range, count),
            // The same rows; one of them may have changed height (a step got its result).
            None if !keys.is_empty() => self.list.splice(keys.len() - 1..keys.len(), 1),
            None => {}
        }
        self.rows = Arc::new(rows);
        self.keys = keys;
    }
}

/// Reads a session's log on from where `snapshot` stopped, and folds it.
fn read_log(session: &Session, mut snapshot: transcript::Snapshot) -> (transcript::Snapshot, Read) {
    if let Some(file) = &session.transcript {
        if session.provider == Provider::Crush {
            // Crush keeps rows in a database, read whole each time its stamp moves.
            snapshot = baboon_core::crush_transcript::read(file, &session.session_id).unwrap_or_default();
        } else {
            transcript::read(session.provider, file, &mut snapshot);
        }
    }
    let turns = model::fold(&snapshot.entries, snapshot.turn_in_progress);
    let mut replies = HashMap::new();
    for turn in &turns {
        for item in &turn.items {
            if let Item::Reply(entry) = item {
                replies.insert(entry.id.clone(), markdown::blocks(&entry.text));
            }
        }
    }
    (snapshot, Read { turns, replies })
}

/// The session a conversation page is about: one that runs, or one from the past.
pub fn session_for<'a>(shell: &'a Shell, worktrees: &[Worktree], id: &str) -> Option<&'a Session> {
    let snapshot = &shell.snapshot;
    let running =
        worktrees.iter().filter_map(|worktree| snapshot.running.get(&worktree.path)).flatten().filter_map(|item| item.session.as_ref());
    let past = worktrees.iter().filter_map(|worktree| snapshot.past.get(&worktree.path)).flatten();
    running.chain(past).find(|session| session.id() == id)
}

impl Shell {
    /// Reads a conversation's log, or what was written to it since the last read.
    pub fn load_talk(&mut self, session: &Session, cx: &mut Context<Self>) {
        let id = session.id();
        if !self.talks.contains_key(&id) {
            let palette = self.palette.clone();
            let message = cx.new(|cx| {
                let mut field = TextArea::new("Message the agent — Return sends, Shift-Return for a new line", cx);
                field.inks = crate::textarea::Inks {
                    placeholder: palette.tertiary(),
                    caret: palette.accent,
                    selection: palette.accent.opacity(0.3),
                    accent: palette.accent,
                    quiet: palette.tertiary(),
                    code: palette.orange(),
                    code_ground: palette.primary(0.07),
                };
                // What is typed goes to a terminal as it is: no formats, and a box that grows.
                field.markdown = false;
                field.max_rows = 8;
                field
            });
            let sent = id.clone();
            cx.subscribe(&message, move |shell: &mut Shell, _, event: &crate::input::InputEvent, cx| {
                if let crate::input::InputEvent::Submitted(_) = event {
                    shell.send_to_agent(&sent, cx);
                }
            })
            .detach();
            self.talks.insert(
                id.clone(),
                Talk {
                    read: Arc::default(),
                    rows: Arc::default(),
                    keys: Vec::new(),
                    list: ListState::new(0, ListAlignment::Bottom, px(900.0)),
                    folded: HashSet::new(),
                    opened: HashSet::new(),
                    message,
                    snapshot: Some(transcript::Snapshot::default()),
                    loaded: false,
                },
            );
        }
        // One read at a time: the log's own offset is what the next read goes on from.
        let Some(snapshot) = self.talks.get_mut(&id).and_then(|talk| talk.snapshot.take()) else { return };
        let session = session.clone();
        cx.spawn(async move |this, cx| {
            let (snapshot, read) = cx.background_executor().spawn(async move { read_log(&session, snapshot) }).await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                let Some(talk) = shell.talks.get_mut(&id) else { return };
                talk.snapshot = Some(snapshot);
                let first = !talk.loaded;
                talk.loaded = true;
                if !first && talk.read.turns == read.turns {
                    return;
                }
                talk.read = Arc::new(read);
                talk.set_rows();
                cx.notify();
            });
        })
        .detach();
    }

    /// Ctrl-C to the agent's own terminal: the turn stops, the session stays.
    pub fn stop_agent(&mut self, id: &str) {
        let session =
            self.snapshot.running.values().flatten().filter_map(|item| item.session.as_ref()).find(|session| session.id() == id).cloned();
        if let Some(session) = session {
            self.ask(move |api| {
                api.hosting.interrupt(&session);
            });
        }
    }

    /// Types what is in a conversation's field into the agent's own terminal.
    pub fn send_to_agent(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(talk) = self.talks.get(id) else { return };
        let text = talk.message.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        talk.message.update(cx, |field, cx| field.set_text("", cx));
        let session =
            self.snapshot.running.values().flatten().filter_map(|item| item.session.as_ref()).find(|session| session.id() == id).cloned();
        if let Some(session) = session {
            self.ask(move |api| {
                api.hosting.send(&text, &session);
            });
        }
    }

    pub fn toggle_turn(&mut self, session: &str, turn: &str) {
        let Some(talk) = self.talks.get_mut(session) else { return };
        if !talk.folded.remove(turn) {
            talk.folded.insert(turn.to_string());
        }
        talk.set_rows();
    }

    pub fn toggle_step(&mut self, session: &str, step: &str) {
        let Some(talk) = self.talks.get_mut(session) else { return };
        if !talk.opened.remove(step) {
            talk.opened.insert(step.to_string());
        }
        // The step's row changes height: measured again, in place.
        if let Some(index) = talk.keys.iter().position(|key| key == &format!("item:{step}")) {
            talk.list.splice(index..index + 1, 1);
        }
    }

    /// Opens every step of a turn, or closes them all when all are open.
    pub fn toggle_steps(&mut self, session: &str, turn: &str) {
        let Some(talk) = self.talks.get_mut(session) else { return };
        let Some(found) = talk.read.turns.iter().find(|one| one.id == turn) else { return };
        let steps: Vec<String> = found.steps().iter().map(|step| step.id.clone()).collect();
        if steps.iter().all(|step| talk.opened.contains(step)) {
            talk.opened.retain(|step| !steps.contains(step));
        } else {
            talk.opened.extend(steps);
        }
        talk.list.reset(talk.keys.len());
    }
}

// MARK: Words

pub fn duration(seconds: f64) -> String {
    let seconds = seconds.max(0.0);
    if seconds < 10.0 {
        return format!("{seconds:.1}s");
    }
    if seconds < 60.0 {
        return format!("{}s", seconds as i64);
    }
    let minutes = seconds as i64 / 60;
    if minutes < 60 {
        return format!("{minutes}m {}s", seconds as i64 % 60);
    }
    format!("{}h {}m", minutes / 60, minutes % 60)
}

fn one_line(text: &str) -> String {
    text.lines().next().unwrap_or(text).to_string()
}

fn short_path(path: &str) -> String {
    let parts: Vec<&str> = path.rsplit('/').take(2).collect();
    parts.into_iter().rev().collect::<Vec<_>>().join("/")
}

/// A step's glyph and the words of its line.
pub fn step_line(step: &Step) -> (&'static str, String, Option<String>) {
    let counts = |lines: &[Line]| {
        let added = lines.iter().filter(|line| line.kind == LineKind::Added).count();
        let removed = lines.iter().filter(|line| line.kind == LineKind::Removed).count();
        format!("+{added} −{removed}")
    };
    match step.detail() {
        Some(ToolDetail::Command { command, description }) => ("terminal", one_line(command), description.clone()),
        Some(ToolDetail::Script { title, .. }) => (
            "code",
            title.clone().or_else(|| Some(step.summary().to_string()).filter(|s| !s.is_empty())).unwrap_or_else(|| "Script".into()),
            None,
        ),
        Some(ToolDetail::Read { path, offset, limit }) => (
            "file-text",
            short_path(path),
            match (offset, limit) {
                (Some(offset), Some(limit)) => Some(format!("lines {offset}–{}", offset + limit)),
                (Some(offset), None) => Some(format!("from line {offset}")),
                _ => None,
            },
        ),
        Some(ToolDetail::List { path }) => ("folder", short_path(path), None),
        Some(ToolDetail::Edit { path, diff, .. }) => ("brush", short_path(path), Some(counts(diff))),
        Some(ToolDetail::Write { path, lines, .. }) => ("brush", short_path(path), Some(format!("+{} −0", lines.len()))),
        Some(ToolDetail::Patch(files)) => {
            let first = files.first().map(|file| short_path(&file.path)).unwrap_or_else(|| "Patch".into());
            ("brush", first, (files.len() > 1).then(|| format!("and {} more", files.len() - 1)))
        }
        Some(ToolDetail::Search { pattern, path, glob }) => {
            ("search", pattern.clone(), path.as_deref().map(short_path).or_else(|| glob.clone()))
        }
        Some(ToolDetail::Web(what)) => ("globe", what.clone(), None),
        Some(ToolDetail::Agent { description, .. }) => ("bubble", description.clone(), Some("sub-agent".into())),
        Some(ToolDetail::Plan(steps)) => {
            let done = steps.iter().filter(|step| step.status == "completed").count();
            ("check", "Plan".into(), Some(format!("{done} of {} done", steps.len())))
        }
        Some(ToolDetail::Question(questions)) => ("bubble", questions.first().cloned().unwrap_or_else(|| "Question".into()), None),
        None => ("code", step.name().to_string(), Some(step.summary().to_string()).filter(|summary| !summary.is_empty())),
    }
}

// MARK: Rows

const EDGE: f32 = 20.0;
const RADIUS: f32 = 8.0;
const STEP_ROW: f32 = 30.0;

type Run = Arc<dyn Fn(Act, &mut Window, &mut App)>;

fn mono(palette: &Palette, text: &str, limit: usize) -> Div {
    let mut block = div().flex().flex_col().w_full().font_family(crate::terminal::FONT).text_size(pt(11.5)).line_height(pt(17.0));
    let lines: Vec<&str> = text.lines().collect();
    for line in lines.iter().take(limit) {
        block = block.child(div().whitespace_nowrap().child(if line.is_empty() { " ".to_string() } else { line.replace('\t', "    ") }));
    }
    if lines.len() > limit {
        block = block.child(div().text_color(palette.tertiary()).child(format!("… {} more lines", lines.len() - limit)));
    }
    block
}

fn diff_lines(palette: &Palette, lines: &[Line], truncated: bool) -> Div {
    let mut block =
        div().flex().flex_col().w_full().font_family(crate::terminal::FONT).text_size(pt(11.5)).rounded(pt(6.0)).overflow_hidden();
    for line in lines.iter().take(120) {
        let mark = match line.kind {
            LineKind::Added => "+",
            LineKind::Removed => "−",
            _ => " ",
        };
        block = block.child(
            div()
                .flex()
                .w_full()
                .h(pt(17.0))
                .items_center()
                .when_some(crate::changes::tint(palette, line.kind), |this, ground| this.bg(ground))
                .child(div().flex_none().w(pt(18.0)).text_center().text_color(palette.secondary()).child(mark))
                .child(div().flex_1().min_w_0().whitespace_nowrap().child(line.text.replace('\t', "    "))),
        );
    }
    if truncated || lines.len() > 120 {
        block =
            block.child(div().px(pt(8.0)).py(pt(3.0)).text_color(palette.tertiary()).child("The rest of the change is not shown here."));
    }
    block
}

fn label(palette: &Palette, text: &str) -> Div {
    div().text_size(pt(10.5)).font_weight(FontWeight::SEMIBOLD).text_color(palette.tertiary()).child(text.to_uppercase())
}

/// What an opened step shows under its line.
fn step_detail(palette: &Palette, step: &Step) -> Div {
    let mut detail =
        div().flex().flex_col().w_full().gap(pt(7.0)).px(pt(12.0)).py(pt(9.0)).border_t_1().border_color(palette.primary(0.08));
    let output = step.result.as_ref().map(|result| result.text.trim_end()).filter(|text| !text.is_empty());
    let mut show_output = true;
    match step.detail() {
        Some(ToolDetail::Command { command, .. }) => detail = detail.child(mono(palette, command, 40).text_color(palette.text())),
        Some(ToolDetail::Script { code, .. }) => detail = detail.child(mono(palette, code, 60)),
        Some(ToolDetail::Edit { diff, truncated, .. }) => {
            detail = detail.child(diff_lines(palette, diff, *truncated));
            show_output = step.status == StepStatus::Failed;
        }
        Some(ToolDetail::Write { lines, truncated, .. }) => {
            detail = detail.child(diff_lines(palette, lines, *truncated));
            show_output = step.status == StepStatus::Failed;
        }
        Some(ToolDetail::Patch(files)) => {
            for file in files {
                let change = match file.change {
                    PatchChange::Add => "Added",
                    PatchChange::Update => "Changed",
                    PatchChange::Delete => "Deleted",
                };
                let moved = file.moved_to.as_ref().map(|to| format!(" → {to}")).unwrap_or_default();
                detail =
                    detail.child(div().text_size(pt(12.0)).text_color(palette.secondary()).child(format!("{change} {}{moved}", file.path)));
                let lines: Vec<Line> = file.diff.hunks.iter().flat_map(|hunk| hunk.lines.iter().cloned()).collect();
                detail = detail.child(diff_lines(palette, &lines, false));
            }
            show_output = step.status == StepStatus::Failed;
        }
        Some(ToolDetail::Agent { prompt, .. }) => {
            detail = detail.child(label(palette, "Asked")).child(div().text_size(pt(12.5)).child(prompt.clone()))
        }
        Some(ToolDetail::Plan(steps)) => {
            for one in steps {
                let (glyph, tint) = match one.status.as_str() {
                    "completed" => ("check", palette.green()),
                    "in_progress" => ("chevron-right", palette.accent),
                    _ => ("minus", palette.tertiary()),
                };
                detail = detail.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(pt(7.0))
                        .text_size(pt(12.5))
                        .child(icon(glyph).size(pt(10.0)).text_color(tint))
                        .child(div().when(one.status == "completed", |this| this.text_color(palette.secondary())).child(one.text.clone())),
                );
            }
            show_output = false;
        }
        Some(ToolDetail::Question(questions)) => {
            for question in questions {
                detail = detail.child(div().text_size(pt(12.5)).child(question.clone()));
            }
        }
        Some(ToolDetail::Read { path, .. }) | Some(ToolDetail::List { path }) => {
            detail = detail.child(div().text_size(pt(12.0)).text_color(palette.secondary()).child(path.clone()))
        }
        Some(ToolDetail::Search { pattern, path, glob }) => {
            let place = [path.clone(), glob.clone()].into_iter().flatten().collect::<Vec<_>>().join(" · ");
            detail = detail
                .child(mono(palette, pattern, 4))
                .when(!place.is_empty(), |this| this.child(div().text_size(pt(12.0)).text_color(palette.secondary()).child(place)));
        }
        Some(ToolDetail::Web(what)) => detail = detail.child(div().text_size(pt(12.0)).text_color(palette.secondary()).child(what.clone())),
        None => {
            let summary = step.summary();
            if !summary.is_empty() {
                detail = detail.child(mono(palette, summary, 12));
            }
        }
    }
    match (output, step.status) {
        (Some(output), _) if show_output => {
            detail = detail.child(label(palette, if step.status == StepStatus::Failed { "Error" } else { "Output" })).child(
                mono(palette, output, 80).text_color(if step.status == StepStatus::Failed { palette.red() } else { palette.secondary() }),
            );
            if step.result.as_ref().is_some_and(|result| result.truncated) {
                detail = detail
                    .child(div().text_size(pt(11.0)).text_color(palette.tertiary()).child("The output is longer than what is kept here."));
            }
        }
        (None, StepStatus::Running) => {
            detail = detail.child(div().text_size(pt(12.0)).text_color(palette.tertiary()).child("Still running…"))
        }
        (None, StepStatus::Interrupted) => {
            detail = detail.child(div().text_size(pt(12.0)).text_color(palette.tertiary()).child("Interrupted before it answered."))
        }
        _ => {}
    }
    detail
}

fn step_row(palette: &Palette, session: &str, step: &Step, live: bool, opened: bool, run: Run) -> AnyElement {
    let running = step.status == StepStatus::Running && live;
    let (status, tint) = match step.status {
        StepStatus::Running if live => ("chevron-right", palette.accent),
        StepStatus::Running => ("minus", palette.secondary()),
        StepStatus::Done => ("check", palette.secondary().opacity(0.7)),
        StepStatus::Failed => ("x", palette.red()),
        StepStatus::Interrupted => ("minus", palette.secondary()),
    };
    let (glyph, title, note) = step_line(step);
    let is_command = matches!(step.detail(), Some(ToolDetail::Command { .. }));
    let trailing = match (step.exit_code().filter(|code| *code != 0), step.duration) {
        (Some(code), _) => Some((format!("exit {code}"), palette.red())),
        (None, Some(seconds)) if seconds >= 1.0 => Some((duration(seconds), palette.tertiary())),
        _ if running => Some(("running".to_string(), palette.accent)),
        _ => None,
    };
    let (at, id) = (session.to_string(), step.id.clone());
    let line = div()
        .id(SharedString::from(format!("step-{}", step.id)))
        .flex()
        .items_center()
        .gap(pt(8.0))
        .w_full()
        .min_h(pt(STEP_ROW))
        .px(pt(12.0))
        .cursor_pointer()
        .when(opened, |this| this.bg(palette.primary(0.035)))
        .hover(|style| style.bg(palette.primary(0.06)))
        .child(div().flex().flex_none().justify_center().w(pt(14.0)).child(icon(status).size(pt(10.0)).text_color(tint)))
        .child(div().flex().flex_none().justify_center().w(pt(14.0)).child(icon(glyph).size(pt(11.5)).text_color(palette.secondary())))
        .child(
            div()
                .flex_initial()
                .min_w_0()
                .truncate()
                .text_size(pt(12.5))
                .when(is_command, |this| this.font_family(crate::terminal::FONT).text_size(pt(12.0)))
                .child(title),
        )
        .children(
            note.map(|note| div().flex_none().max_w(pt(260.0)).truncate().text_size(pt(11.5)).text_color(palette.secondary()).child(note)),
        )
        .child(div().flex_1())
        .children(trailing.map(|(text, tint)| div().flex_none().text_size(pt(11.0)).text_color(tint).child(text)))
        .child(icon(if opened { "chevron-down" } else { "chevron-right" }).size(pt(9.0)).text_color(palette.tertiary()))
        .on_click(move |_, window, cx| run(Act::ToggleStep { session: at.clone(), step: id.clone() }, window, cx));
    div()
        .w_full()
        .px(pt(EDGE))
        .pb(pt(6.0))
        .child(
            div()
                .flex()
                .flex_col()
                .w_full()
                .rounded(pt(RADIUS))
                .bg(palette.primary(0.03))
                .border_1()
                .border_color(if step.status == StepStatus::Failed { palette.red().opacity(0.4) } else { palette.primary(0.09) })
                .overflow_hidden()
                .child(line)
                .when(opened, |this| this.child(step_detail(palette, step))),
        )
        .into_any_element()
}

fn turn_head(palette: &Palette, session: &str, turn: &Turn, live: bool, folded: bool, all_open: bool, run: Run) -> AnyElement {
    let running = turn.open && live;
    let failed = turn.tally.failures > 0;
    let stripe = if failed { Some(palette.red()) } else { running.then_some(palette.accent) };
    let prompt = turn.prompt.as_ref().map(|prompt| prompt.text.clone()).unwrap_or_else(|| "Before the first prompt".into());
    let mut meta: Vec<String> = Vec::new();
    match (turn.duration(), running) {
        (_, true) => meta.push("working".into()),
        (Some(seconds), _) => meta.push(duration(seconds)),
        _ => {}
    }
    meta.extend(turn.tally.summary());
    if failed {
        meta.push(format!("{} failed", turn.tally.failures));
    }
    let (at, id) = (session.to_string(), turn.id.clone());
    let (steps_at, steps_id, steps_run) = (at.clone(), id.clone(), run.clone());
    div()
        .w_full()
        .pt(pt(10.0))
        .child(
            div()
                .id(SharedString::from(format!("turn-{}", turn.id)))
                .flex()
                .items_start()
                .gap(pt(10.0))
                .w_full()
                .px(pt(EDGE))
                .py(pt(9.0))
                .border_t_1()
                .border_color(palette.primary(0.1))
                .when_some(stripe, |this, tint| this.border_l_2().border_color(tint))
                .cursor_pointer()
                .hover(|style| style.bg(palette.primary(0.04)))
                .child(
                    div()
                        .flex_none()
                        .pt(pt(3.0))
                        .child(icon(if turn.prompt.is_some() { "person" } else { "clock" }).size(pt(12.0)).text_color(palette.accent)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(pt(3.0))
                        .child(
                            div()
                                .w_full()
                                .line_clamp(3)
                                .text_size(pt(13.5))
                                .font_weight(FontWeight::MEDIUM)
                                .when(folded, |this| this.text_color(palette.secondary()))
                                .child(prompt),
                        )
                        .when(!meta.is_empty(), |this| {
                            this.child(
                                div()
                                    .text_size(pt(11.5))
                                    .text_color(if failed { palette.red() } else { palette.secondary() })
                                    .child(meta.join(" · ")),
                            )
                        }),
                )
                .when(turn.tally.steps > 0 && !folded, |this| {
                    this.child(
                        crate::controls::icon_button(
                            palette,
                            SharedString::from(format!("turn-steps-{}", turn.id)),
                            if all_open { "chevron-up" } else { "chevron-updown" },
                            13.0,
                        )
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            steps_run(Act::ToggleSteps { session: steps_at.clone(), turn: steps_id.clone() }, window, cx)
                        }),
                    )
                })
                .child(
                    div()
                        .flex_none()
                        .pt(pt(5.0))
                        .child(icon(if folded { "chevron-right" } else { "chevron-down" }).size(pt(9.0)).text_color(palette.tertiary())),
                )
                .on_click(move |_, window, cx| run(Act::ToggleTurn { session: at.clone(), turn: id.clone() }, window, cx)),
        )
        .into_any_element()
}

fn reply(palette: &Palette, blocks: &[Block]) -> AnyElement {
    let mut body = div().flex().flex_col().w_full().text_size(pt(13.5)).line_height(pt(21.0));
    for block in blocks {
        body = body.child(markdown::block(palette, block));
    }
    div().w_full().px(pt(EDGE)).pb(pt(8.0)).child(body).into_any_element()
}

fn aside(palette: &Palette, glyph: &'static str, title: &str, entry: &Entry, italic: bool) -> AnyElement {
    div()
        .w_full()
        .px(pt(EDGE))
        .pb(pt(6.0))
        .child(
            div()
                .flex()
                .items_start()
                .gap(pt(8.0))
                .w_full()
                .text_size(pt(12.5))
                .text_color(palette.secondary())
                .child(div().flex_none().pt(pt(3.0)).child(icon(glyph).size(pt(10.5)).text_color(palette.tertiary())))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(pt(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.tertiary())
                                .child(title.to_uppercase()),
                        )
                        .child(div().w_full().line_clamp(6).when(italic, |this| this.italic()).child(entry.text.trim().to_string())),
                ),
        )
        .into_any_element()
}

// MARK: The page

fn head(shell: &Shell, session: &Session, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let (state, tint) = match session.state {
        State::Working => ("Working", palette.green()),
        State::Waiting => ("Waiting for you", palette.orange()),
        State::Ended => ("Ended", palette.secondary()),
    };
    let mut facts: Vec<String> = Vec::new();
    facts.extend(session.model.clone());
    facts.extend(session.effort.clone());
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(9.0))
        .w_full()
        .h(pt(38.0))
        .px(pt(12.0))
        .border_b_1()
        .border_color(palette.primary(0.09))
        .child(crate::workbench::sidebar::provider_mark(session.provider, 16.0))
        .child(div().flex_initial().min_w_0().truncate().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).child(session.title.clone()))
        .child(crate::controls::chip(state, tint))
        .child(div().flex_1())
        .child(div().flex_none().text_size(pt(11.5)).text_color(palette.secondary()).child(facts.join(" · ")))
        // How full the context is now, and what filling it has cost: each opens its account.
        .children(crate::indicators::context_button(shell, session, cx))
        .children(crate::indicators::spend_button(shell, session, cx))
        // What else can be done with the session: moved out, continued here, deleted.
        .child({
            use crate::tip::Tipped;
            let about = session.clone();
            crate::controls::icon_button(palette, "session-more", "more", 14.0).tip(palette, "More").on_click(cx.listener(
                move |this, _, window, cx| {
                    let items = crate::session_acts::menu(&about);
                    this.open_menu(window.mouse_position(), items, cx);
                },
            ))
        })
}

/// The conversation of the session a page is about.
pub fn page(shell: &Shell, id: &str, worktrees: &[Worktree], cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let Some(session) = session_for(shell, worktrees, id) else {
        return empty_state(palette, "bubble", "This session is no longer here", "Its log was deleted, or its worktree is gone.", None)
            .size_full()
            .into_any_element();
    };
    let weak: WeakEntity<Shell> = cx.entity().downgrade();
    let Some(talk) = shell.talks.get(id).filter(|talk| talk.loaded) else {
        // Asked once, after this frame: a page restored with the window has nothing read yet.
        let (weak, asked) = (weak.clone(), session.clone());
        cx.defer(move |cx| {
            let _ = weak.update(cx, |shell, cx| shell.load_talk(&asked, cx));
        });
        return div()
            .flex()
            .flex_col()
            .size_full()
            .child(head(shell, session, cx))
            .child(empty_state(palette, "bubble", &session.title, "Reading the conversation…", None).size_full())
            .into_any_element();
    };
    let live = session.state == State::Working;
    let body: AnyElement = if talk.rows.is_empty() {
        let words = if session.transcript.is_none() {
            "This session keeps no log the app can read."
        } else {
            "Nothing has been said in this session yet."
        };
        empty_state(palette, "bubble", "No conversation yet", words, None).size_full().into_any_element()
    } else {
        let (read, rows, palette, at) = (talk.read.clone(), talk.rows.clone(), palette.clone(), id.to_string());
        let (opened, folded) = (Arc::new(talk.opened.clone()), Arc::new(talk.folded.clone()));
        let run: Run = Arc::new(move |act, window, cx| {
            let _ = weak.update(cx, |shell, cx| shell.run(act, window, cx));
        });
        div()
            .flex()
            .size_full()
            .justify_center()
            .child(
                list(talk.list.clone(), move |index, _, _| match rows[index] {
                    Row::Head(turn) => {
                        let turn = &read.turns[turn];
                        let all_open = turn.tally.steps > 0 && turn.steps().iter().all(|step| opened.contains(&step.id));
                        turn_head(&palette, &at, turn, live, folded.contains(&turn.id), all_open, run.clone())
                    }
                    Row::Item(turn, item) => {
                        let turn = &read.turns[turn];
                        match &turn.items[item] {
                            Item::Step(step) => step_row(&palette, &at, step, turn.open && live, opened.contains(&step.id), run.clone()),
                            Item::Reply(entry) => reply(&palette, read.replies.get(&entry.id).map(Vec::as_slice).unwrap_or(&[])),
                            Item::Thinking(entry) => aside(&palette, "bubble", "Thinking", entry, true),
                            Item::Note(entry) => aside(&palette, "warning", "Note", entry, false),
                            Item::Queued(entry) => aside(&palette, "clock", "Queued — sent when the agent is free", entry, false),
                        }
                    }
                })
                // A centred column, as wide as a conversation reads well.
                .max_w(pt(980.0))
                .size_full(),
            )
            .into_any_element()
    };
    // Steering: only where the agent's terminal is this app's own.
    let hosted = worktrees
        .iter()
        .filter_map(|worktree| shell.snapshot.running.get(&worktree.path))
        .flatten()
        .any(|item| item.terminal.is_some() && item.session.as_ref().is_some_and(|one| one.id() == id));
    let foot = if hosted {
        let (at, stop_at) = (id.to_string(), id.to_string());
        let working = session.state == State::Working;
        div()
            .flex()
            .flex_none()
            .items_end()
            .gap(pt(8.0))
            .w_full()
            .px(pt(12.0))
            .py(pt(9.0))
            .border_t_1()
            .border_color(palette.primary(0.09))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h(pt(30.0))
                    .px(pt(10.0))
                    .py(pt(5.0))
                    .rounded(pt(7.0))
                    .bg(palette.primary(0.05))
                    .border_1()
                    .border_color(palette.primary(0.12))
                    .text_size(pt(13.0))
                    .child(talk.message.clone()),
            )
            // While the agent works: Ctrl-C to its terminal, as Escape or ⌃C there would be.
            .children(working.then(|| {
                pill_button(palette, "talk-stop", Some("x"), "Stop", false)
                    .tip(palette, "Interrupt what the agent is doing (Ctrl-C in its terminal); the session stays")
                    .on_click(cx.listener(move |this, _, _, _| this.stop_agent(&stop_at)))
            }))
            .child(
                pill_button(palette, "talk-send", Some("chevron-up"), "Send", true)
                    .on_click(cx.listener(move |this, _, _, cx| this.send_to_agent(&at, cx))),
            )
    } else {
        let ended = session.state == State::Ended;
        let words = if ended { "This session has ended." } else { "This agent runs in another window; it is steered there." };
        let key = session.id();
        let act = if ended {
            Act::Resume { path: session.cwd.clone(), session: key }
        } else {
            Act::Session(crate::session_acts::SessionAct::AskContinueHere(key))
        };
        let go_on = pill_button(palette, "talk-continue", Some("play"), if ended { "Continue Here" } else { "Continue Here…" }, false)
            .tip(
                palette,
                if ended {
                    "Resume this conversation in a terminal inside Baboon.sh"
                } else {
                    "Stop it where it runs and resume it in a terminal inside Baboon.sh"
                },
            )
            .on_click(cx.listener(move |this, _, window, cx| this.run(act.clone(), window, cx)));
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(pt(10.0))
            .w_full()
            .px(pt(14.0))
            .py(pt(8.0))
            .border_t_1()
            .border_color(palette.primary(0.09))
            .text_size(pt(11.5))
            .text_color(palette.tertiary())
            .child(words)
            .child(go_on)
    };
    div()
        .flex()
        .flex_col()
        .size_full()
        .child(head(shell, session, cx))
        .child(div().flex_1().min_h_0().w_full().overflow_hidden().child(body))
        .child(foot)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn a_change_to_the_rows_is_the_smallest_splice() {
        assert_eq!(splice(&keys("a b c"), &keys("a b c")), None);
        assert_eq!(splice(&keys("a b c"), &keys("a b c d e")), Some((3..3, 2)), "rows appended");
        assert_eq!(splice(&keys("a b c d"), &keys("a d")), Some((1..3, 0)), "a turn folded");
        assert_eq!(splice(&keys("a d"), &keys("a b c d")), Some((1..1, 2)), "and unfolded");
        assert_eq!(splice(&keys("a b c"), &keys("a x c")), Some((1..2, 1)));
        assert_eq!(splice(&[], &keys("a b")), Some((0..0, 2)));
        assert_eq!(splice(&keys("a a"), &keys("a a a")), Some((2..2, 1)), "repeats do not overlap the two ends");
    }

    #[test]
    fn durations_read_short() {
        assert_eq!(duration(0.44), "0.4s");
        assert_eq!(duration(9.96), "10.0s");
        assert_eq!(duration(42.9), "42s");
        assert_eq!(duration(125.0), "2m 5s");
        assert_eq!(duration(3725.0), "1h 2m");
        assert_eq!(duration(-3.0), "0.0s");
    }
}

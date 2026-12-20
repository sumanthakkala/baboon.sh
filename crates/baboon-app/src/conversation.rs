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
use crate::menu::MenuItem;
use crate::page_type::PageType;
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
    div, list, prelude::*, px, AnyElement, App, Context, Div, Entity, Focusable, FontWeight, ListAlignment, ListState, SharedString,
    WeakEntity, Window,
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
    /// An older turn's steps, as one line until asked for.
    Steps(usize),
}

/// The newest blocks show every step; a block older than these shows its steps as one line.
/// What one reads back through is what was asked and what was said, and a list of a few rows
/// a block opens in a moment however long the session.
pub const OPEN_BLOCKS: usize = 3;

pub struct Talk {
    pub read: Arc<Read>,
    pub rows: Arc<Vec<Row>>,
    keys: Vec<String>,
    pub list: ListState,
    /// Turns folded to their first line.
    pub folded: HashSet<String>,
    /// Steps opened to their detail by hand.
    pub opened: HashSet<String>,
    /// Steps that would open unasked, closed by hand.
    pub closed: HashSet<String>,
    /// The agent's thinking is among the rows. Off unless asked for.
    pub thinking: bool,
    /// The find bar is up.
    pub finding: bool,
    pub find: Entity<crate::input::TextInput>,
    /// What is being looked for, as last typed.
    pub query: String,
    /// The blocks that hold it; none while nothing is looked for. The rest fold.
    pub matched: Option<Arc<HashSet<String>>>,
    /// What is being typed to the agent: several lines, Return sends, Shift-Return a new line.
    pub message: Entity<TextArea>,
    /// Older blocks whose steps were asked for.
    pub expanded: HashSet<String>,
    /// A message typed to a session that had ended: held while the session is resumed.
    pub pending: Option<String>,
    /// What is said above the field about that message.
    pub note: Option<String>,
    /// The block ⌘↑ and ⌘↓ have walked to; none until they are pressed, none again past the last.
    pub selected: Option<String>,
    /// Steps whose long output or change is shown whole.
    pub whole: HashSet<String>,
    /// The log as read so far; taken while a read is under way.
    snapshot: Option<transcript::Snapshot>,
    pub loaded: bool,
}

fn row_key(read: &Read, row: Row) -> String {
    match row {
        Row::Head(turn) => format!("head:{}", read.turns[turn].id),
        Row::Item(turn, item) => format!("item:{}", read.turns[turn].items[item].id()),
        Row::Steps(turn) => format!("steps:{}", read.turns[turn].id),
    }
}

/// The rows of what was read, a folded turn giving only its first line; the agent's thinking
/// only when it is asked for.
pub fn rows(
    read: &Read,
    folded: &HashSet<String>,
    expanded: &HashSet<String>,
    thinking: bool,
    matched: Option<&HashSet<String>>,
) -> Vec<Row> {
    let mut out = Vec::new();
    let open_from = read.turns.len().saturating_sub(OPEN_BLOCKS);
    for (index, turn) in read.turns.iter().enumerate() {
        out.push(Row::Head(index));
        // While something is looked for, a block that does not hold it is its first line only.
        if !folded.contains(&turn.id) && matched.is_none_or(|matched| matched.contains(&turn.id)) {
            // An older block's steps are one line, unless they were asked for or are being found in.
            let condensed = index < open_from && !expanded.contains(&turn.id) && matched.is_none() && turn.tally.steps > 0;
            if condensed {
                out.push(Row::Steps(index));
            }
            out.extend(
                turn.items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| thinking || !matches!(item, Item::Thinking(_)))
                    .filter(|(_, item)| !condensed || !matches!(item, Item::Step(_)))
                    .map(|(item, _)| Row::Item(index, item)),
            );
        }
    }
    out
}

/// What is done about a message held for a session being resumed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Carry {
    /// The CLI is up in a terminal here and waiting for input: the message goes in.
    Send,
    Wait,
    /// It did not come up in time: the message is let go and the page says so.
    GiveUp,
}

/// How long a held message waits for its session, in seconds.
pub const CARRY_PATIENCE: f64 = 25.0;

pub fn carry(state: Option<State>, hosted: bool, waited: f64) -> Carry {
    if hosted && state == Some(State::Waiting) {
        Carry::Send
    } else if waited >= CARRY_PATIENCE {
        Carry::GiveUp
    } else {
        Carry::Wait
    }
}

/// Whether a step shows its detail: a hand that opened or closed it is remembered over what
/// opens unasked (a failure, a small diff, a plan, the step running now).
pub fn step_open(opened: &HashSet<String>, closed: &HashSet<String>, turn: &Turn, step: &Step, live: bool) -> bool {
    if closed.contains(&step.id) {
        return false;
    }
    if opened.contains(&step.id) {
        return true;
    }
    let last = turn.last_step.as_ref().is_some_and(|(id, _)| *id == step.id);
    step.opens_unasked(last && turn.open && live)
}

/// Where ⌘↑ or ⌘↓ leaves the selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Moved {
    To(String),
    /// Past the last block: the selection lets go and the list follows the log again.
    Released,
    Stays,
}

/// One block up or down among the blocks on show. With none selected, up takes the last block
/// (the one in view) and down the first; up from the first stays there.
pub fn moved(visible: &[&str], selected: Option<&str>, by: isize) -> Moved {
    let (Some(first), Some(last)) = (visible.first(), visible.last()) else { return Moved::Stays };
    let Some(index) = selected.and_then(|selected| visible.iter().position(|id| *id == selected)) else {
        return Moved::To(if by < 0 { last } else { first }.to_string());
    };
    match index as isize + by {
        next if next < 0 => Moved::Stays,
        next if next as usize >= visible.len() => Moved::Released,
        next => Moved::To(visible[next as usize].to_string()),
    }
}

/// The most lines of one output or change drawn, even when all are asked for.
pub const WHOLE_LINES: usize = 5_000;

/// How many of `total` lines are drawn, and what the link under them says: nothing when they
/// all fit in the cut.
pub fn lines_shown(total: usize, cut: usize, whole: bool) -> (usize, Option<String>) {
    match (total > cut, whole) {
        (false, _) => (total, None),
        (true, false) => (cut, Some(format!("Show all {total} lines"))),
        (true, true) => (total.min(WHOLE_LINES), Some("Show fewer lines".to_string())),
    }
}

/// What a block's first line says under the prompt: how long it took (counting, while it is
/// under way), what was done in it, what failed.
pub fn head_meta(turn: &Turn, running: bool, now: f64) -> Vec<String> {
    let mut meta: Vec<String> = Vec::new();
    match (turn.duration(), running, turn.started_at) {
        (_, true, Some(started)) => meta.push(duration((now - started).max(0.0))),
        (_, true, None) => meta.push("working".into()),
        (Some(seconds), _, _) => meta.push(duration(seconds)),
        _ => {}
    }
    meta.extend(turn.tally.summary());
    if turn.tally.failures > 0 {
        meta.push(format!("{} failed", turn.tally.failures));
    }
    meta
}

/// What the first line adds about how the block stands: the agent at work on it, or a block
/// that was left open when the agent was not (waiting for the user, or gone).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    Working(String),
    Left(&'static str),
}

pub fn standing(turn: &Turn, state: State, provider: &str) -> Option<Standing> {
    if !turn.open {
        return None;
    }
    Some(match state {
        State::Working => Standing::Working(format!("{provider} is working")),
        State::Waiting => Standing::Left("left unfinished"),
        _ => Standing::Left("stopped"),
    })
}

/// A reply as one line, for a folded block's first line.
pub fn reply_line(text: &str) -> String {
    let mut out = String::new();
    for word in text.split_whitespace() {
        if out.chars().count() > 200 {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// The line under a block under way: thinking before anything was done in it, working after.
pub fn working_line(turn: &Turn, provider: &str) -> String {
    if turn.items.is_empty() {
        format!("{provider} is thinking…")
    } else {
        format!("{provider} is working…")
    }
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
        let rows = rows(&self.read, &self.folded, &self.expanded, self.thinking, self.matched.as_deref());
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
            let find = cx.new(|cx| {
                let mut field = crate::input::TextInput::new("Find in this conversation", cx);
                field.colors(palette.tertiary(), palette.accent, palette.accent.opacity(0.3));
                field
            });
            let found = id.clone();
            cx.subscribe(&find, move |shell: &mut Shell, _, event: &crate::input::InputEvent, cx| match event {
                crate::input::InputEvent::Changed(query) => shell.look_in_talk(&found, query, cx),
                crate::input::InputEvent::Cancelled => shell.stop_finding(&found, cx),
                crate::input::InputEvent::Submitted(_) => {}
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
                    closed: HashSet::new(),
                    thinking: self.folds.contains(SHOW_THINKING),
                    finding: false,
                    find,
                    query: String::new(),
                    matched: None,
                    message,
                    expanded: HashSet::new(),
                    pending: None,
                    note: None,
                    selected: None,
                    whole: HashSet::new(),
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
                // What is being looked for is looked for in what was just read as well.
                if !talk.query.is_empty() {
                    let query = talk.query.clone();
                    shell.look_in_talk(&id, &query, cx);
                }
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

    /// The session an agent of this app's own terminals is in, when it is in one.
    pub fn hosted_session(&self, id: &str) -> Option<Session> {
        let hosted = self.snapshot.running.values().flatten().filter(|item| item.terminal.is_some());
        hosted.filter_map(|item| item.session.as_ref()).find(|session| session.id() == id).cloned()
    }

    /// Types what is in a conversation's field into the agent's own terminal. A session that
    /// has ended is continued in a terminal here first, and the message goes in once its CLI
    /// is ready for it.
    pub fn send_to_agent(&mut self, id: &str, cx: &mut Context<Self>) {
        let hosted = self.hosted_session(id);
        let ended = self.session(id).filter(|session| session.state == State::Ended);
        let Some(talk) = self.talks.get_mut(id) else { return };
        let text = talk.message.read(cx).text().trim().to_string();
        if text.is_empty() || talk.pending.is_some() {
            return;
        }
        if let Some(session) = hosted {
            talk.message.update(cx, |field, cx| field.set_text("", cx));
            self.ask(move |api| {
                api.hosting.send(&text, &session);
            });
            return;
        }
        // Running in another window: it is steered there, and the words stay in the field.
        let Some(session) = ended else { return };
        talk.message.update(cx, |field, cx| field.set_text("", cx));
        talk.pending = Some(text);
        talk.note =
            Some(format!("Continuing the session in a terminal here; your message goes in once {} is ready…", session.provider.title()));
        let (path, key) = (session.cwd.clone(), id.to_string());
        self.ask(move |api| {
            if let Some(found) = api.sessions_at(&path).iter().find(|one| one.id() == key).cloned() {
                let _ = api.hosting.resume(&found);
                // The conversation stays the page on show: nothing is left for another reader.
                api.hosting.take_shown();
            }
            api.refresh_activity(true);
        });
        let (id, title) = (id.to_string(), session.provider.title().to_string());
        cx.spawn(async move |this, cx| {
            const LOOK: f64 = 0.6;
            let mut waited = 0.0;
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs_f64(LOOK)).await;
                waited += LOOK;
                let step = this.update(cx, |shell, _| {
                    shell.ask(|api| api.refresh_activity(true));
                    let hosted = shell.hosted_session(&id);
                    carry(hosted.as_ref().map(|session| session.state), hosted.is_some(), waited)
                });
                match step {
                    Ok(Carry::Wait) => continue,
                    Ok(Carry::Send) => {
                        // A breath more: the input box appears a moment after the process does.
                        cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
                        let _ = this.update(cx, |shell, cx| {
                            let session = shell.hosted_session(&id);
                            let Some(talk) = shell.talks.get_mut(&id) else { return };
                            talk.note = None;
                            if let (Some(text), Some(session)) = (talk.pending.take(), session) {
                                shell.ask(move |api| {
                                    api.hosting.send(&text, &session);
                                });
                            }
                            cx.notify();
                        });
                    }
                    Ok(Carry::GiveUp) => {
                        let _ = this.update(cx, |shell, cx| {
                            let Some(talk) = shell.talks.get_mut(&id) else { return };
                            // The words go back in the field: nothing typed is thrown away.
                            if let Some(text) = talk.pending.take() {
                                talk.message.update(cx, |field, cx| field.set_text(&text, cx));
                            }
                            talk.note =
                                Some(format!("{title} did not become ready in time. If its terminal is open, type your message there."));
                            cx.notify();
                        });
                    }
                    Err(_) => {}
                }
                return;
            }
        })
        .detach();
    }

    /// An older block's steps, one by one.
    pub fn show_steps(&mut self, session: &str, turn: &str) {
        let Some(talk) = self.talks.get_mut(session) else { return };
        talk.expanded.insert(turn.to_string());
        talk.set_rows();
    }

    pub fn toggle_turn(&mut self, session: &str, turn: &str) {
        let Some(talk) = self.talks.get_mut(session) else { return };
        if !talk.folded.remove(turn) {
            talk.folded.insert(turn.to_string());
        }
        talk.set_rows();
    }

    /// ⌥⌘F: the find bar of the conversation in the focused pane, its field taking the keys.
    pub fn find_in_talk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selection.workbench.is_none() {
            return;
        }
        let baboon_core::panes::Page::Agent { id } = self.selection.layout_for(None).focused_page() else { return };
        let Some(talk) = self.talks.get_mut(&id) else { return };
        talk.finding = true;
        let handle = talk.find.focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// Looks for `query` in a conversation: the blocks that hold it stay open, the rest fold.
    /// The looking is off the window — a long session is megabytes of text — and an answer for
    /// a query no longer typed is dropped.
    pub fn look_in_talk(&mut self, id: &str, query: &str, cx: &mut Context<Self>) {
        let Some(talk) = self.talks.get_mut(id) else { return };
        talk.query = query.trim().to_string();
        if talk.query.is_empty() {
            if talk.matched.take().is_some() {
                talk.set_rows();
                cx.notify();
            }
            return;
        }
        let (read, asked, at) = (talk.read.clone(), talk.query.clone(), id.to_string());
        cx.spawn(async move |this, cx| {
            let looked = asked.clone();
            let matched: HashSet<String> = cx
                .background_executor()
                .spawn(async move { read.turns.iter().filter(|turn| turn.matches(&looked)).map(|turn| turn.id.clone()).collect() })
                .await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                let Some(talk) = shell.talks.get_mut(&at) else { return };
                if talk.query != asked {
                    return;
                }
                talk.matched = Some(Arc::new(matched));
                talk.set_rows();
                cx.notify();
            });
        })
        .detach();
    }

    /// Puts the find bar away: every block is as it was folded or open before.
    pub fn stop_finding(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(talk) = self.talks.get_mut(id) else { return };
        talk.finding = false;
        talk.query.clear();
        talk.matched = None;
        talk.find.update(cx, |field, cx| field.set_text("", cx));
        talk.set_rows();
        cx.notify();
    }

    /// Shows the agents' thinking in every conversation, or hides it again.
    pub fn toggle_thinking(&mut self) {
        if !self.folds.remove(SHOW_THINKING) {
            self.folds.insert(SHOW_THINKING.to_string());
        }
        let shown = self.folds.contains(SHOW_THINKING);
        for talk in self.talks.values_mut() {
            talk.thinking = shown;
            talk.set_rows();
        }
    }

    /// Whether the session a conversation is about is at work, as the snapshot has it.
    fn talk_live(&self, session: &str) -> bool {
        self.session(session).is_some_and(|session| session.state == State::Working)
    }

    pub fn toggle_step(&mut self, session: &str, step: &str) {
        let live = self.talk_live(session);
        let Some(talk) = self.talks.get_mut(session) else { return };
        let read = talk.read.clone();
        let found = read.turns.iter().find_map(|turn| turn.steps().into_iter().find(|one| one.id == step).map(|one| (turn, one)));
        let open = found.is_some_and(|(turn, one)| step_open(&talk.opened, &talk.closed, turn, one, live));
        if open {
            talk.opened.remove(step);
            talk.closed.insert(step.to_string());
        } else {
            talk.closed.remove(step);
            talk.opened.insert(step.to_string());
        }
        // The step's row changes height: measured again, in place.
        if let Some(index) = talk.keys.iter().position(|key| key == &format!("item:{step}")) {
            talk.list.splice(index..index + 1, 1);
        }
    }

    /// The conversation in the focused pane, when that is what the pane shows.
    pub fn focused_talk(&self) -> Option<String> {
        self.selection.workbench.as_ref()?;
        let baboon_core::panes::Page::Agent { id } = self.selection.layout_for(None).focused_page() else { return None };
        self.talks.contains_key(&id).then_some(id)
    }

    /// ⌘↑ and ⌘↓: the selection walks the blocks on show, and the list brings it to the top.
    pub fn move_block(&mut self, by: isize) -> bool {
        let Some(id) = self.focused_talk() else { return false };
        let Some(talk) = self.talks.get_mut(&id) else { return false };
        let read = talk.read.clone();
        let visible: Vec<&str> = read
            .turns
            .iter()
            .filter(|turn| talk.matched.as_ref().is_none_or(|matched| matched.contains(&turn.id)))
            .map(|turn| turn.id.as_str())
            .collect();
        match moved(&visible, talk.selected.as_deref(), by) {
            Moved::To(turn) => {
                if let Some(index) = talk.keys.iter().position(|key| *key == format!("head:{turn}")) {
                    talk.list.scroll_to(gpui::ListOffset { item_ix: index, offset_in_item: px(0.0) });
                }
                talk.selected = Some(turn);
            }
            Moved::Released => {
                talk.selected = None;
                talk.list.scroll_to(gpui::ListOffset { item_ix: talk.keys.len(), offset_in_item: px(0.0) });
            }
            Moved::Stays => {}
        }
        true
    }

    /// The selected block of the focused conversation, as Markdown.
    pub fn selected_block_markdown(&self) -> Option<String> {
        let talk = self.talks.get(&self.focused_talk()?)?;
        let selected = talk.selected.as_ref()?;
        talk.read.turns.iter().find(|turn| turn.id == *selected).map(Turn::markdown)
    }

    /// Escape: the selection lets go. Says whether there was one.
    pub fn release_block(&mut self) -> bool {
        let Some(talk) = self.focused_talk().and_then(|id| self.talks.get_mut(&id)) else { return false };
        talk.selected.take().is_some()
    }

    /// A step's long output or change, shown whole or cut again.
    pub fn toggle_lines(&mut self, session: &str, step: &str) {
        let Some(talk) = self.talks.get_mut(session) else { return };
        if !talk.whole.remove(step) {
            talk.whole.insert(step.to_string());
        }
        if let Some(index) = talk.keys.iter().position(|key| key == &format!("item:{step}")) {
            talk.list.splice(index..index + 1, 1);
        }
    }

    /// Opens every step of a turn, or closes them all when all are open.
    pub fn toggle_steps(&mut self, session: &str, turn: &str) {
        let live = self.talk_live(session);
        let Some(talk) = self.talks.get_mut(session) else { return };
        let read = talk.read.clone();
        let Some(found) = read.turns.iter().find(|one| one.id == turn) else { return };
        let all_open = found.steps().iter().all(|step| step_open(&talk.opened, &talk.closed, found, step, live));
        let steps: Vec<String> = found.steps().iter().map(|step| step.id.clone()).collect();
        if all_open {
            talk.opened.retain(|step| !steps.contains(step));
            talk.closed.extend(steps);
            // Closing all makes an older block quiet again: its steps are one line once more.
            talk.expanded.remove(turn);
        } else {
            talk.closed.retain(|step| !steps.contains(step));
            talk.opened.extend(steps);
            talk.expanded.insert(turn.to_string());
        }
        talk.set_rows();
        talk.list.reset(talk.keys.len());
    }
}

/// The fold key that says thinking is shown.
pub const SHOW_THINKING: &str = "conversation:thinking";

impl Shell {
    /// A block's right-click: what was asked and answered, to copy; the files it changed.
    pub fn turn_menu(&mut self, session: &str, turn: &str, window: &mut Window, cx: &mut Context<Self>) {
        let live = self.talk_live(session);
        let Some(talk) = self.talks.get(session) else { return };
        let Some(found) = talk.read.turns.iter().find(|one| one.id == turn) else { return };
        let mut items = Vec::new();
        if let Some(prompt) = &found.prompt {
            items.push(MenuItem::action("Copy Prompt", Act::CopyText(prompt.text.clone())));
        }
        if let Some(reply) = found.last_reply() {
            items.push(MenuItem::action("Copy Reply", Act::CopyText(reply.text.clone())));
        }
        items.push(MenuItem::action("Copy Block as Markdown", Act::CopyText(found.markdown())));
        // The links written in the block: each to open or copy — the sure way to get one onto
        // the clipboard, whatever the text around it.
        let links = baboon_core::terminal_links::web_links(&found.markdown());
        if !links.is_empty() {
            let mut each: Vec<MenuItem> = links
                .iter()
                .map(|link| {
                    MenuItem::submenu(
                        link.clone(),
                        vec![
                            MenuItem::action("Open", Act::OpenUrl(link.clone())),
                            MenuItem::action("Copy Link", Act::CopyText(link.clone())),
                        ],
                    )
                })
                .collect();
            if links.len() > 1 {
                each.push(MenuItem::Separator);
                each.push(MenuItem::action("Copy All Links", Act::CopyText(links.join("\n"))));
            }
            items.push(MenuItem::submenu(if links.len() == 1 { "1 Link".to_string() } else { format!("{} Links", links.len()) }, each));
        }
        let changed = &found.tally.changed_files;
        if !changed.is_empty() {
            items.push(MenuItem::Separator);
            match changed.as_slice() {
                [only] => items.push(MenuItem::action("Reveal Changed File in Finder", Act::RevealInFinder(only.clone()))),
                several => items.push(MenuItem::submenu(
                    format!("Reveal {} Changed Files in Finder", several.len()),
                    several.iter().map(|path| MenuItem::action(short_path(path), Act::RevealInFinder(path.clone()))).collect(),
                )),
            }
            items.push(MenuItem::action("Copy Changed File Paths", Act::CopyText(changed.join("\n"))));
        }
        items.push(MenuItem::Separator);
        let (at, id) = (session.to_string(), turn.to_string());
        items.push(MenuItem::action(
            if talk.folded.contains(turn) { "Open Block" } else { "Fold Block" },
            Act::ToggleTurn { session: at.clone(), turn: id.clone() },
        ));
        if found.tally.steps > 0 {
            let all_open = found.steps().iter().all(|step| step_open(&talk.opened, &talk.closed, found, step, live));
            items.push(MenuItem::action(
                if all_open { "Close All Steps" } else { "Open All Steps" },
                Act::ToggleSteps { session: at, turn: id },
            ));
        }
        self.open_menu(window.mouse_position(), items, cx);
    }

    /// A step's right-click: its command, its file, its output and its diff, each to copy or open.
    pub fn step_menu(&mut self, session: &str, step: &str, window: &mut Window, cx: &mut Context<Self>) {
        let live = self.talk_live(session);
        let Some(talk) = self.talks.get(session) else { return };
        let Some((turn, found)) =
            talk.read.turns.iter().find_map(|turn| turn.steps().into_iter().find(|one| one.id == step).map(|one| (turn, one)))
        else {
            return;
        };
        let open_file = |path: &str| Act::OpenFile { path: path.to_string(), beside: false, keep: false };
        let mut items = Vec::new();
        match found.detail() {
            Some(ToolDetail::Command { command, .. }) => items.push(MenuItem::action("Copy Command", Act::CopyText(command.clone()))),
            Some(ToolDetail::Script { code, .. }) => items.push(MenuItem::action("Copy Script", Act::CopyText(code.clone()))),
            Some(ToolDetail::Search { pattern, .. }) => items.push(MenuItem::action("Copy Pattern", Act::CopyText(pattern.clone()))),
            Some(ToolDetail::Web(what)) => {
                items.push(MenuItem::action("Copy", Act::CopyText(what.clone())));
                if what.starts_with("http://") || what.starts_with("https://") {
                    items.push(MenuItem::action("Open in Browser", Act::OpenUrl(what.clone())));
                }
            }
            _ => {}
        }
        match found.detail() {
            // Several files: each by name, behind one entry.
            Some(ToolDetail::Patch(files)) if files.len() > 1 => {
                items.push(MenuItem::submenu(
                    "Open File",
                    files.iter().map(|file| MenuItem::action(short_path(&file.path), open_file(&file.path))).collect(),
                ));
                items.push(MenuItem::submenu(
                    "Reveal in Finder",
                    files.iter().map(|file| MenuItem::action(short_path(&file.path), Act::RevealInFinder(file.path.clone()))).collect(),
                ));
            }
            _ => {
                if let Some(path) = found.path() {
                    items.push(MenuItem::action("Open File", open_file(path)));
                    items.push(MenuItem::action("Reveal in Finder", Act::RevealInFinder(path.to_string())));
                    items.push(MenuItem::action("Copy Path", Act::CopyText(path.to_string())));
                }
            }
        }
        if let Some(result) = found.result.as_ref().filter(|result| !result.text.is_empty()) {
            items.push(MenuItem::action("Copy Output", Act::CopyText(result.text.clone())));
        }
        if let Some(diff) = found.diff_text() {
            let title = if matches!(found.detail(), Some(ToolDetail::Patch(_))) { "Copy Patch" } else { "Copy Diff" };
            items.push(MenuItem::action(title, Act::CopyText(diff)));
        }
        items.push(MenuItem::action("Copy Input as JSON", Act::CopyText(found.call.text.clone())));
        items.push(MenuItem::Separator);
        let open = step_open(&talk.opened, &talk.closed, turn, found, live);
        items.push(MenuItem::action(
            if open { "Close" } else { "Open" },
            Act::ToggleStep { session: session.to_string(), step: step.to_string() },
        ));
        self.open_menu(window.mouse_position(), items, cx);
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

/// What a step's long text needs to offer all of itself: whether it is whole now, and whom to
/// tell when the link is clicked.
struct More<'a> {
    whole: bool,
    session: &'a str,
    step: &'a str,
    run: &'a Run,
}

impl More<'_> {
    /// "Show all 340 lines", or "Show fewer lines": `part` tells one text of the step from another.
    fn link(&self, palette: &Palette, part: &str, said: String) -> impl IntoElement {
        let (run, session, step) = (self.run.clone(), self.session.to_string(), self.step.to_string());
        div().flex().child(
            div()
                .id(SharedString::from(format!("lines-{}-{part}", self.step)))
                .py(pt(2.0))
                .text_size(pt(11.0))
                .text_color(palette.accent)
                .cursor_pointer()
                .hover(|style| style.underline())
                .child(said)
                .on_click(move |_, window, cx| run(Act::ToggleLines { session: session.clone(), step: step.clone() }, window, cx)),
        )
    }
}

fn mono(palette: &Palette, text: &str, limit: usize, more: Option<(&More, &str)>) -> Div {
    let mut block = div().flex().flex_col().w_full().font_family(crate::terminal::FONT).text_size(pt(11.5)).line_height(pt(17.0));
    let lines: Vec<&str> = text.lines().collect();
    let (shown, said) = lines_shown(lines.len(), limit, more.is_some_and(|(more, _)| more.whole));
    for line in lines.iter().take(shown) {
        block = block.child(div().whitespace_nowrap().child(if line.is_empty() { " ".to_string() } else { line.replace('\t', "    ") }));
    }
    match (said, more) {
        (Some(said), Some((more, part))) => block = block.child(more.link(palette, part, said)),
        (Some(_), None) => block = block.child(div().text_color(palette.tertiary()).child(format!("… {} more lines", lines.len() - limit))),
        _ => {}
    }
    block
}

fn diff_lines(palette: &Palette, lines: &[Line], truncated: bool, more: &More, part: &str) -> Div {
    let mut block =
        div().flex().flex_col().w_full().font_family(crate::terminal::FONT).text_size(pt(11.5)).rounded(pt(6.0)).overflow_hidden();
    let (shown, said) = lines_shown(lines.len(), 120, more.whole);
    for line in lines.iter().take(shown) {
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
    if let Some(said) = said {
        block = block.child(div().px(pt(8.0)).child(more.link(palette, part, said)));
    }
    if truncated || lines.len() > shown {
        block =
            block.child(div().px(pt(8.0)).py(pt(3.0)).text_color(palette.tertiary()).child("The rest of the change is not shown here."));
    }
    block
}

fn label(palette: &Palette, text: &str) -> Div {
    div().text_size(pt(10.5)).font_weight(FontWeight::SEMIBOLD).text_color(palette.tertiary()).child(text.to_uppercase())
}

/// What an opened step shows under its line.
fn step_detail(palette: &Palette, step: &Step, more: &More) -> Div {
    let mut detail =
        div().flex().flex_col().w_full().gap(pt(7.0)).px(pt(12.0)).py(pt(9.0)).border_t_1().border_color(palette.primary(0.08));
    let output = step.result.as_ref().map(|result| result.text.trim_end()).filter(|text| !text.is_empty());
    let mut show_output = true;
    match step.detail() {
        Some(ToolDetail::Command { command, .. }) => {
            detail = detail.child(mono(palette, command, 40, Some((more, "command"))).text_color(palette.text()))
        }
        Some(ToolDetail::Script { code, .. }) => detail = detail.child(mono(palette, code, 60, Some((more, "script")))),
        Some(ToolDetail::Edit { diff, truncated, .. }) => {
            detail = detail.child(diff_lines(palette, diff, *truncated, more, "edit"));
            show_output = step.status == StepStatus::Failed;
        }
        Some(ToolDetail::Write { lines, truncated, .. }) => {
            detail = detail.child(diff_lines(palette, lines, *truncated, more, "write"));
            show_output = step.status == StepStatus::Failed;
        }
        Some(ToolDetail::Patch(files)) => {
            for (index, file) in files.iter().enumerate() {
                let change = match file.change {
                    PatchChange::Add => "Added",
                    PatchChange::Update => "Changed",
                    PatchChange::Delete => "Deleted",
                };
                let moved = file.moved_to.as_ref().map(|to| format!(" → {to}")).unwrap_or_default();
                detail =
                    detail.child(div().text_size(pt(12.0)).text_color(palette.secondary()).child(format!("{change} {}{moved}", file.path)));
                let lines: Vec<Line> = file.diff.hunks.iter().flat_map(|hunk| hunk.lines.iter().cloned()).collect();
                detail = detail.child(diff_lines(palette, &lines, false, more, &format!("patch-{index}")));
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
                .child(mono(palette, pattern, 4, None))
                .when(!place.is_empty(), |this| this.child(div().text_size(pt(12.0)).text_color(palette.secondary()).child(place)));
        }
        Some(ToolDetail::Web(what)) => detail = detail.child(div().text_size(pt(12.0)).text_color(palette.secondary()).child(what.clone())),
        None => {
            let summary = step.summary();
            if !summary.is_empty() {
                detail = detail.child(mono(palette, summary, 12, None));
            }
        }
    }
    match (output, step.status) {
        (Some(output), _) if show_output => {
            detail = detail.child(label(palette, if step.status == StepStatus::Failed { "Error" } else { "Output" })).child(
                mono(palette, output, 80, Some((more, "output"))).text_color(if step.status == StepStatus::Failed {
                    palette.red()
                } else {
                    palette.secondary()
                }),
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

fn step_row(palette: &Palette, session: &str, step: &Step, live: bool, opened: bool, whole: bool, run: Run) -> AnyElement {
    let detail = opened.then(|| step_detail(palette, step, &More { whole, session, step: &step.id, run: &run }));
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
        .children(trailing.map(|(text, tint)| div().flex_none().text_size(pt(11.0)).tabular().text_color(tint).child(text)))
        .child(icon(if opened { "chevron-down" } else { "chevron-right" }).size(pt(9.0)).text_color(palette.tertiary()))
        .on_mouse_down(gpui::MouseButton::Right, {
            let (run, at, id) = (run.clone(), at.clone(), id.clone());
            move |_, window, cx| run(Act::StepMenu { session: at.clone(), step: id.clone() }, window, cx)
        })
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
                .children(detail),
        )
        .into_any_element()
}

/// An older block's steps in one line — how many, of what, and whether any failed — that
/// opens them on a click.
fn steps_row(palette: &Palette, session: &str, turn: &Turn, run: Run) -> AnyElement {
    let (at, id) = (session.to_string(), turn.id.clone());
    let steps = turn.tally.steps;
    let failed = turn.tally.failures > 0;
    let dot = || div().flex_none().text_color(palette.tertiary()).child("·");
    div()
        .w_full()
        .px(pt(EDGE))
        .pb(pt(6.0))
        .tabular()
        .child(
            div()
                .id(SharedString::from(format!("steps-{}", turn.id)))
                .group("steps-row")
                .flex()
                .items_center()
                .gap(pt(8.0))
                .w_full()
                .min_h(pt(STEP_ROW))
                .px(pt(12.0))
                .rounded(pt(RADIUS))
                .bg(palette.primary(0.03))
                .border_1()
                .border_color(if failed { palette.red().opacity(0.4) } else { palette.primary(0.09) })
                .cursor_pointer()
                .hover(|style| style.bg(palette.primary(0.06)))
                .text_size(pt(12.5))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .justify_center()
                        .w(pt(14.0))
                        .child(icon("chevron-right").size(pt(9.0)).text_color(palette.tertiary())),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .justify_center()
                        .w(pt(14.0))
                        .child(icon("list-indent").size(pt(11.5)).text_color(palette.secondary())),
                )
                .child(
                    div().flex_none().font_weight(FontWeight::MEDIUM).child(format!("{steps} step{}", if steps == 1 { "" } else { "s" })),
                )
                .children(turn.tally.summary().map(|summary| {
                    div()
                        .flex()
                        .flex_initial()
                        .min_w_0()
                        .gap(pt(8.0))
                        .child(dot())
                        .child(div().truncate().text_color(palette.secondary()).child(summary))
                }))
                .children(failed.then(|| {
                    div()
                        .flex()
                        .flex_none()
                        .gap(pt(8.0))
                        .child(dot())
                        .child(div().text_color(palette.red()).child(format!("{} failed", turn.tally.failures)))
                }))
                .child(div().flex_1())
                .child(
                    div()
                        .flex_none()
                        .text_size(pt(11.0))
                        .text_color(palette.secondary())
                        .opacity(0.6)
                        .group_hover("steps-row", |style| style.opacity(1.0))
                        .child("Show"),
                )
                .on_click(move |_, window, cx| run(Act::ShowSteps { session: at.clone(), turn: id.clone() }, window, cx)),
        )
        .into_any_element()
}

/// How a block's first line stands: under way, folded, every step open, the one selected.
#[derive(Clone, Copy)]
struct HeadState {
    provider: Provider,
    state: State,
    live: bool,
    folded: bool,
    all_open: bool,
    selected: bool,
}

fn turn_head(palette: &Palette, session: &str, turn: &Turn, state: HeadState, run: Run) -> AnyElement {
    let HeadState { provider, state: session_state, live, folded, all_open, selected } = state;
    let running = turn.open && live;
    let stands = standing(turn, session_state, provider.title());
    let said = if folded { turn.last_reply().map(|reply| reply_line(&reply.text)).filter(|line| !line.is_empty()) } else { None };
    let failed = turn.tally.failures > 0;
    let stripe = if failed { Some(palette.red()) } else { running.then_some(palette.accent) };
    let prompt = turn.prompt.as_ref().map(|prompt| prompt.text.clone()).unwrap_or_else(|| "Before the first prompt".into());
    let meta = head_meta(turn, running, baboon_core::time::now_seconds());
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
                // The block the keys have walked to.
                .when(selected, |this| this.bg(palette.accent.opacity(0.1)).border_l_2().border_color(palette.accent))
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
                        .when(!meta.is_empty() || stands.is_some() || said.is_some(), |this| {
                            let dot = || div().flex_none().text_color(palette.tertiary()).child("·");
                            let mut line = div().flex().items_center().gap(pt(5.0)).w_full().min_w_0().text_size(pt(11.5));
                            let mut any = !meta.is_empty();
                            if any {
                                // Only the failures are red: the rest says what was done.
                                let (plain, red) = match failed {
                                    true => (&meta[..meta.len() - 1], meta.last().cloned()),
                                    false => (&meta[..], None),
                                };
                                if !plain.is_empty() {
                                    line = line.child(div().flex_none().text_color(palette.secondary()).child(plain.join(" · ")));
                                }
                                if let Some(red) = red {
                                    line = line
                                        .when(!plain.is_empty(), |this| this.child(dot()))
                                        .child(div().flex_none().text_color(palette.red()).child(red));
                                }
                            }
                            match stands {
                                Some(Standing::Working(words)) => {
                                    line = line.when(any, |this| this.child(dot())).child(
                                        div()
                                            .flex()
                                            .flex_none()
                                            .items_center()
                                            .gap(pt(4.0))
                                            .text_color(palette.accent)
                                            .child(crate::workbench::sidebar::provider_mark(provider, 10.0))
                                            .child(words),
                                    );
                                    any = true;
                                }
                                Some(Standing::Left(words)) => {
                                    line = line
                                        .when(any, |this| this.child(dot()))
                                        .child(div().flex_none().text_color(palette.tertiary()).child(words));
                                    any = true;
                                }
                                None => {}
                            }
                            // Folded, the block still says how it ended.
                            if let Some(said) = said {
                                line = line
                                    .when(any, |this| this.child(dot()))
                                    .child(div().flex_1().min_w_0().truncate().text_color(palette.secondary()).child(said));
                            }
                            this.child(line)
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
                .on_mouse_down(gpui::MouseButton::Right, {
                    let (run, at, id) = (run.clone(), at.clone(), id.clone());
                    move |_, window, cx| run(Act::TurnMenu { session: at.clone(), turn: id.clone() }, window, cx)
                })
                .on_click(move |_, window, cx| run(Act::ToggleTurn { session: at.clone(), turn: id.clone() }, window, cx)),
        )
        .into_any_element()
}

/// A reply, as Markdown. A link in it goes to the browser, or, for a file the agent named
/// that is in one of the tab's worktrees, to the viewer here.
fn reply(palette: &Palette, key: &str, blocks: &[Block], run: Run) -> AnyElement {
    let open: markdown::OpenLink =
        std::rc::Rc::new(move |link, window, cx| run(Act::OpenLink { link: link.to_string(), base: None }, window, cx));
    let within = markdown::Page { key: SharedString::from(format!("reply-{key}")), base: None, open: Some(open) };
    let mut body = div().flex().flex_col().w_full().text_size(pt(13.5)).line_height(pt(21.0));
    for (index, block) in blocks.iter().enumerate() {
        body = body.child(markdown::block_in(palette, block, &within, index));
    }
    // On a surface of its own, so it is never mistaken for a step's output nor lost between two.
    div()
        .w_full()
        .px(pt(EDGE))
        .pb(pt(8.0))
        .child(
            div()
                .w_full()
                .px(pt(12.0))
                .py(pt(10.0))
                .rounded(pt(10.0))
                .bg(palette.surface.opacity(0.6))
                .border_1()
                .border_color(palette.border)
                .child(body),
        )
        .into_any_element()
}

/// Under the last row of a block the agent is at work on.
fn working_row(palette: &Palette, provider: Provider, words: String) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(pt(8.0))
        .w_full()
        .px(pt(EDGE))
        .pt(pt(10.0))
        .pb(pt(14.0))
        .text_size(pt(12.5))
        .text_color(palette.secondary())
        .child(crate::workbench::sidebar::provider_mark(provider, 14.0))
        .child(words)
        .into_any_element()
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
    facts.extend(session.effort.as_ref().map(|effort| format!("effort {effort}")));
    let blocks = shell.talks.get(&session.id()).filter(|talk| talk.loaded).map_or(0, |talk| talk.read.turns.len());
    if blocks > 0 {
        facts.push(format!("{blocks} block{}", if blocks == 1 { "" } else { "s" }));
    }
    let thinking = shell.folds.contains(SHOW_THINKING);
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
        .child(crate::workbench::sidebar::provider_mark_live(session.provider, 16.0, session.state == State::Working, &shell.motion))
        .child(div().flex_initial().min_w_0().truncate().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).child(session.title.clone()))
        .child(crate::controls::chip(state, tint))
        .child(div().flex_1())
        .child(div().flex_none().text_size(pt(11.5)).text_color(palette.secondary()).child(facts.join(" · ")))
        // How full the context is now, and what filling it has cost: each opens its account.
        .children(crate::indicators::context_button(shell, session, cx))
        .children(crate::indicators::spend_button(shell, session, cx))
        // The agent's reasoning between its steps: off unless asked for, in every conversation.
        .child(
            crate::controls::icon_button(palette, "session-thinking", "bubble", 14.0)
                .when(thinking, |this| this.bg(palette.accent.opacity(0.18)))
                .tip(palette, if thinking { "Hide the agent's thinking" } else { "Show the agent's thinking" })
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::ToggleThinking, window, cx))),
        )
        // What else can be done with the session: moved out, continued here, deleted.
        .child({
            let about = session.clone();
            crate::controls::icon_button(palette, "session-more", "more", 14.0).tip(palette, "More").on_click(cx.listener(
                move |this, _, window, cx| {
                    let items = crate::session_acts::menu(&about);
                    this.open_menu(window.mouse_position(), items, cx);
                },
            ))
        })
}

/// The find bar: what is looked for, how many blocks hold it, and the way out.
fn find_bar(shell: &Shell, id: &str, talk: &Talk, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let blocks = talk.read.turns.len();
    let count = match &talk.matched {
        Some(matched) => format!("{} of {blocks} block{}", matched.len(), if blocks == 1 { "" } else { "s" }),
        None => format!("{blocks} block{}", if blocks == 1 { "" } else { "s" }),
    };
    let none = talk.matched.as_ref().is_some_and(|matched| matched.is_empty());
    let at = id.to_string();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(8.0))
        .w_full()
        .h(pt(34.0))
        .px(pt(12.0))
        .border_b_1()
        .border_color(palette.primary(0.09))
        .bg(palette.primary(0.03))
        .child(icon("search").size(pt(12.0)).text_color(palette.secondary()))
        .child(div().flex_1().min_w_0().text_size(pt(13.0)).child(talk.find.clone()))
        .child(
            div().flex_none().text_size(pt(11.5)).tabular().text_color(if none { palette.red() } else { palette.secondary() }).child(count),
        )
        .child(
            crate::controls::icon_button(palette, "talk-find-close", "x", 11.0)
                .tip(palette, "Close (Esc)")
                .on_click(cx.listener(move |this, _, _, cx| this.stop_finding(&at, cx))),
        )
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
        let (opened, closed, folded) = (Arc::new(talk.opened.clone()), Arc::new(talk.closed.clone()), Arc::new(talk.folded.clone()));
        let (selected, whole) = (talk.selected.clone(), Arc::new(talk.whole.clone()));
        let (provider, session_state) = (session.provider, session.state);
        // A turn under way counts its seconds: one more look in a second, asked for once.
        if live && talk.read.turns.last().is_some_and(|turn| turn.open) && !shell.talk_ticking.replace(true) {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                let _ = this.update(cx, |shell, cx| {
                    shell.talk_ticking.set(false);
                    cx.notify();
                });
            })
            .detach();
        }
        let run: Run = Arc::new(move |act, window, cx| {
            let _ = weak.update(cx, |shell, cx| shell.run(act, window, cx));
        });
        div()
            .flex()
            .size_full()
            .justify_center()
            .child(
                list(talk.list.clone(), move |index, _, _| {
                    let row = match rows[index] {
                        Row::Head(turn) => {
                            let turn = &read.turns[turn];
                            let all_open =
                                turn.tally.steps > 0 && turn.steps().iter().all(|step| step_open(&opened, &closed, turn, step, live));
                            let state = HeadState {
                                provider,
                                state: session_state,
                                live,
                                folded: folded.contains(&turn.id),
                                all_open,
                                selected: selected.as_ref() == Some(&turn.id),
                            };
                            turn_head(&palette, &at, turn, state, run.clone())
                        }
                        Row::Steps(turn) => steps_row(&palette, &at, &read.turns[turn], run.clone()),
                        Row::Item(turn, item) => {
                            let turn = &read.turns[turn];
                            match &turn.items[item] {
                                Item::Step(step) => {
                                    let open = step_open(&opened, &closed, turn, step, live);
                                    step_row(&palette, &at, step, turn.open && live, open, whole.contains(&step.id), run.clone())
                                }
                                Item::Reply(entry) => {
                                    reply(&palette, &entry.id, read.replies.get(&entry.id).map(Vec::as_slice).unwrap_or(&[]), run.clone())
                                }
                                Item::Thinking(entry) => aside(&palette, "bubble", "Thinking", entry, true),
                                Item::Note(entry) => aside(&palette, "warning", "Note", entry, false),
                                Item::Queued(entry) => aside(&palette, "clock", "Queued — sent when the agent is free", entry, false),
                            }
                        }
                    };
                    // The block under way ends in a line that says the agent is still at it.
                    match read.turns.last() {
                        Some(turn) if index + 1 == rows.len() && live && turn.open && !folded.contains(&turn.id) => div()
                            .w_full()
                            .child(row)
                            .child(working_row(&palette, provider, working_line(turn, provider.title())))
                            .into_any_element(),
                        _ => row,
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
    let ended = session.state == State::Ended;
    // A session that has ended can be typed to as well: it is continued here, then told.
    let foot = if hosted || ended {
        let (at, stop_at) = (id.to_string(), id.to_string());
        let working = hosted && session.state == State::Working;
        let resume = Act::Resume { path: session.cwd.clone(), session: session.id() };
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
                pill_button(palette, "talk-send", Some("chevron-up"), if hosted { "Send" } else { "Continue and Send" }, true)
                    .when(!hosted, |this| this.tip(palette, "Resume this conversation in a terminal here, then type the message into it"))
                    .on_click(cx.listener(move |this, _, _, cx| this.send_to_agent(&at, cx))),
            )
            .children((!hosted).then(|| {
                pill_button(palette, "talk-continue", Some("play"), "Continue Here", false)
                    .tip(palette, "Resume this conversation in a terminal inside Baboon.sh")
                    .on_click(cx.listener(move |this, _, window, cx| this.run(resume.clone(), window, cx)))
            }))
    } else {
        let words = "This agent runs in another window; it is steered there.";
        let act = Act::Session(crate::session_acts::SessionAct::AskContinueHere(session.id()));
        let go_on = pill_button(palette, "talk-continue", Some("play"), "Continue Here…", false)
            .tip(palette, "Stop it where it runs and resume it in a terminal inside Baboon.sh")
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
        .children(talk.finding.then(|| find_bar(shell, id, talk, cx)))
        .child(div().flex_1().min_h_0().w_full().overflow_hidden().child(body))
        // What is being done about a message typed to a session that had ended.
        .children(talk.note.clone().map(|note| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(7.0))
                .w_full()
                .px(pt(14.0))
                .pt(pt(7.0))
                .text_size(pt(11.5))
                .text_color(palette.secondary())
                .child(icon("clock").size(pt(11.0)).text_color(palette.tertiary()))
                .child(note)
        }))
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

    #[test]
    fn the_block_keys_walk_the_blocks_and_let_go_past_the_last() {
        let blocks = ["a", "b", "c"];
        // Nothing selected: up takes the block in view (the last), down the first.
        assert_eq!(moved(&blocks, None, -1), Moved::To("c".into()));
        assert_eq!(moved(&blocks, None, 1), Moved::To("a".into()));
        assert_eq!(moved(&blocks, Some("b"), -1), Moved::To("a".into()));
        assert_eq!(moved(&blocks, Some("b"), 1), Moved::To("c".into()));
        assert_eq!(moved(&blocks, Some("a"), -1), Moved::Stays);
        assert_eq!(moved(&blocks, Some("c"), 1), Moved::Released);
        // A selection the find has since folded away counts as none; no blocks, nothing moves.
        assert_eq!(moved(&blocks, Some("gone"), 1), Moved::To("a".into()));
        assert_eq!(moved(&[], None, 1), Moved::Stays);
    }

    #[test]
    fn long_text_is_cut_until_all_of_it_is_asked_for() {
        assert_eq!(lines_shown(80, 80, false), (80, None));
        assert_eq!(lines_shown(340, 80, false), (80, Some("Show all 340 lines".into())));
        assert_eq!(lines_shown(340, 80, true), (340, Some("Show fewer lines".into())));
        assert_eq!(lines_shown(9_000, 80, true).0, WHOLE_LINES);
        assert_eq!(lines_shown(3, 80, true), (3, None));
    }

    #[test]
    fn a_block_says_how_it_stands_and_a_folded_one_how_it_ended() {
        let closed = Turn { open: false, ..Turn::default() };
        assert_eq!(standing(&closed, State::Working, "Codex"), None);
        let open = Turn { open: true, ..Turn::default() };
        assert_eq!(standing(&open, State::Working, "Codex"), Some(Standing::Working("Codex is working".into())));
        assert_eq!(standing(&open, State::Waiting, "Codex"), Some(Standing::Left("left unfinished")));
        assert_eq!(standing(&open, State::Ended, "Codex"), Some(Standing::Left("stopped")));
        assert_eq!(working_line(&open, "Claude Code"), "Claude Code is thinking…");
        assert_eq!(reply_line("Done.\n\n  Two files   changed.\n"), "Done. Two files changed.");
        assert!(reply_line(&"word ".repeat(200)).chars().count() < 210);
    }

    #[test]
    fn a_block_under_way_counts_its_seconds() {
        let mut turn = Turn { id: "t".into(), started_at: Some(100.0), ..Default::default() };
        assert_eq!(head_meta(&turn, true, 168.0), ["1m 8s"]);
        assert_eq!(head_meta(&turn, false, 168.0), Vec::<String>::new());
        turn.ended_at = Some(104.5);
        assert_eq!(head_meta(&turn, false, 500.0), ["4.5s"]);
        turn.started_at = None;
        assert_eq!(head_meta(&turn, true, 500.0), ["working"]);
    }

    #[test]
    fn an_older_block_shows_its_steps_as_one_line_until_asked() {
        let step = |id: &str| {
            let call = Entry {
                id: id.into(),
                kind: baboon_core::transcript::Kind::Assistant,
                text: String::new(),
                timestamp: None,
                tool_id: None,
                queued: false,
                truncated: false,
                tool: None,
                outcome: None,
            };
            Item::Step(Box::new(Step { id: id.into(), call, result: None, status: StepStatus::Done, duration: None }))
        };
        let reply = |id: &str| {
            let Item::Step(step) = step(id) else { unreachable!() };
            Item::Reply(step.call)
        };
        let turn = |id: &str, steps: usize| {
            let mut items: Vec<Item> = (0..steps).map(|index| step(&format!("{id}-s{index}"))).collect();
            items.push(reply(&format!("{id}-r")));
            let mut turn = Turn { id: id.into(), items, ..Default::default() };
            turn.tally.steps = steps;
            turn
        };
        let read = Read { turns: vec![turn("a", 2), turn("b", 0), turn("c", 1), turn("d", 1), turn("e", 2)], ..Default::default() };
        let none = HashSet::new();
        let shape = |rows: Vec<Row>| -> String {
            rows.iter()
                .map(|row| match row {
                    Row::Head(_) => "H",
                    Row::Steps(_) => "S",
                    Row::Item(..) => "i",
                })
                .collect()
        };
        // The three newest show every step; the two before them one line for theirs, and none
        // for a block that took no step.
        assert_eq!(shape(rows(&read, &none, &none, false, None)), "HSi".to_owned() + "Hi" + "Hii" + "Hii" + "Hiii");
        // Asked for, an older block shows them all; while something is looked for, every block does.
        let asked: HashSet<String> = ["a".to_string()].into();
        assert_eq!(shape(rows(&read, &none, &asked, false, None)), "Hiii".to_owned() + "Hi" + "Hii" + "Hii" + "Hiii");
        let all: HashSet<String> = ["a", "b", "c", "d", "e"].iter().map(|id| id.to_string()).collect();
        assert_eq!(shape(rows(&read, &none, &none, false, Some(&all))), "Hiii".to_owned() + "Hi" + "Hii" + "Hii" + "Hiii");
        // Folded, a block is its first line whatever its age.
        assert_eq!(shape(rows(&read, &asked, &none, false, None)), "H".to_owned() + "Hi" + "Hii" + "Hii" + "Hiii");
    }

    #[test]
    fn a_message_for_a_session_being_resumed_waits_for_its_prompt() {
        assert_eq!(carry(None, false, 0.6), Carry::Wait);
        assert_eq!(carry(Some(State::Working), true, 3.0), Carry::Wait, "up, but not yet ready for input");
        assert_eq!(carry(Some(State::Waiting), true, 3.0), Carry::Send);
        assert_eq!(carry(Some(State::Waiting), false, 3.0), Carry::Wait, "waiting in some other window is not ours to type into");
        assert_eq!(carry(None, false, CARRY_PATIENCE), Carry::GiveUp);
        assert_eq!(carry(Some(State::Waiting), true, CARRY_PATIENCE + 1.0), Carry::Send, "ready at the last moment still counts");
    }
}

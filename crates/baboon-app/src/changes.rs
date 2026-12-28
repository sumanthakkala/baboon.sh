//! A worktree's changes: the list of what differs (in the sidebar), the diff of the file
//! picked (in a pane), and staging and committing.
//!
//! Everything git is asked happens off the interface's thread. A list or a diff is asked for
//! under a generation; an answer that arrives after a newer question is dropped, so an old
//! result never appears under a newly picked file.

use crate::controls::{empty_state, pill_button};
use crate::icons::icon;
use crate::page_type::PageType;
use crate::shell::{Act, Shell};
use crate::textarea::TextArea;
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::changes::{self, ChangeScope, ChangedFile, DiffSide, FileDiff, Line, LineKind, SideBySideRow, Status, WorktreeChanges};
use baboon_core::diff_fold::{self, Item};
use baboon_core::syntax::{Language, Span, State};
use gpui::{div, prelude::*, uniform_list, AnyElement, Context, Div, Entity, Focusable, FontWeight, Hsla, SharedString, WeakEntity};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// A diff ready to draw: its lines in order, and the same as side-by-side rows.
#[derive(Debug, Default, PartialEq)]
pub struct Shown {
    pub diff: FileDiff,
    pub lines: Vec<Line>,
    pub rows: Vec<SideBySideRow>,
    pub added: usize,
    pub removed: usize,
    /// What each line is coloured as, by its numbers on the two sides: read once, off the
    /// main thread, with the diff. A line with nothing to colour has no entry.
    pub colors: HashMap<LineKey, Vec<Span>>,
    /// The words that changed within a changed line, as byte ranges of its text: what a
    /// removed line lost, what the line that replaced it gained. Read with the colours.
    pub marks: HashMap<LineKey, Vec<std::ops::Range<usize>>>,
    /// The longest line, in characters as drawn: how far the rows can be slid sideways.
    pub longest: usize,
}

/// How far a diff's lines are slid to the left, in points, and how to slide them: a long line
/// is read by scrolling sideways, every row moving together, the numbers staying put.
#[derive(Clone)]
pub(crate) struct Slide {
    pub offset: f32,
    pub set: SetSlide,
    /// And where the diff's rows are scrolled to, down: read and moved by the overview.
    pub scroll: gpui::UniformListScrollHandle,
}

/// Slides a diff's lines to an offset, in points.
pub(crate) type SetSlide = Arc<dyn Fn(f32, &mut gpui::App)>;

/// A character of the diff's font, in points: an estimate, enough to know where a line ends.
const CHARACTER: f32 = 7.25;

impl Slide {
    /// The furthest a diff slides: until the end of its longest line is a little way in.
    pub fn limit(longest: usize) -> f32 {
        (longest as f32 * CHARACTER - 240.0).max(0.0)
    }

    /// Where the rows stand after the wheel moved `delta` points sideways.
    pub fn after(offset: f32, delta: f32, longest: usize) -> f32 {
        (offset - delta).clamp(0.0, Slide::limit(longest))
    }
}

/// A diff line's old and new numbers: what tells it from every other line of the diff.
pub type LineKey = (Option<usize>, Option<usize>);

/// The longest line of a diff that is read for colours; a longer one is drawn plain.
const COLORED_LINE_LIMIT: usize = 4_000;

/// Colours for a diff's lines. Each side is read as its own text — what was removed with the
/// state of the old file, what was added with the new one's — and both begin again at each
/// hunk, since what lies between two hunks was never read.
fn colors_of(diff: &FileDiff) -> HashMap<LineKey, Vec<Span>> {
    let mut out = HashMap::new();
    let Some(language) = Language::of(&diff.path) else { return out };
    for hunk in &diff.hunks {
        let (mut old, mut new) = (State::Normal, State::Normal);
        for line in &hunk.lines {
            if line.text.len() > COLORED_LINE_LIMIT {
                continue;
            }
            let spans = match line.kind {
                LineKind::Context => {
                    old = language.line(&line.text, old).1;
                    let (spans, state) = language.line(&line.text, new);
                    new = state;
                    spans
                }
                LineKind::Removed => {
                    let (spans, state) = language.line(&line.text, old);
                    old = state;
                    spans
                }
                LineKind::Added => {
                    let (spans, state) = language.line(&line.text, new);
                    new = state;
                    spans
                }
                _ => continue,
            };
            if !spans.is_empty() {
                out.insert((line.old_number, line.new_number), spans);
            }
        }
    }
    out
}

impl Shown {
    pub fn of(diff: FileDiff) -> Shown {
        let lines: Vec<Line> = diff
            .hunks
            .iter()
            .flat_map(|hunk| hunk.lines.iter())
            .filter(|line| matches!(line.kind, LineKind::Context | LineKind::Added | LineKind::Removed))
            .cloned()
            .collect();
        let rows = diff.side_by_side().into_iter().filter(|row| row.left.is_some() || row.right.is_some()).collect();
        let marks = baboon_core::diff_words::marks(&diff.hunks);
        let longest =
            lines.iter().map(|line| line.text.chars().map(|character| if character == '\t' { 4 } else { 1 }).sum()).max().unwrap_or(0);
        Shown { added: diff.added(), removed: diff.removed(), colors: colors_of(&diff), marks, longest, lines, rows, diff }
    }

    fn changed(line: Option<&Line>) -> bool {
        line.is_some_and(|line| line.kind != LineKind::Context)
    }

    /// The rows and bands to draw, the unchanged stretches folded away.
    pub fn items(&self, side_by_side: bool, expanded: &HashSet<usize>) -> Vec<Item> {
        if side_by_side {
            diff_fold::standard_items(
                self.rows.len(),
                |index| Shown::changed(self.rows[index].left.as_ref()) || Shown::changed(self.rows[index].right.as_ref()),
                expanded,
            )
        } else {
            diff_fold::standard_items(self.lines.len(), |index| self.lines[index].kind != LineKind::Context, expanded)
        }
    }
}

/// What the window holds about one worktree's changes.
pub struct Changes {
    pub scope: ChangeScope,
    pub list: Option<WorktreeChanges>,
    pub loading: bool,
    generation: u64,
    /// The file picked and which two versions of it are compared.
    pub selected: Option<(ChangedFile, DiffSide)>,
    pub shown: Option<Arc<Shown>>,
    diff_generation: u64,
    /// Folders of the list folded shut.
    pub collapsed: HashSet<String>,
    /// The unchanged stretches of the diff the reader opened, by their first row.
    pub expanded: HashSet<usize>,
    /// Where the diff's rows are scrolled to: read by the overview beside them, and moved by it.
    pub scroll: gpui::UniformListScrollHandle,
    /// How far the diff's lines are slid sideways, in points.
    pub slide: f32,
    /// `None` follows the pane's width.
    pub side_by_side: Option<bool>,
    /// The commit message: a few lines, Return a new line and ⌘Return the commit.
    pub message: Entity<TextArea>,
    /// What git said when staging or committing failed.
    pub error: Option<String>,
    pub busy: bool,
    /// An agent is writing the message.
    pub writing: bool,
}

impl Changes {
    pub fn staged(&self) -> Vec<&ChangedFile> {
        self.list.iter().flat_map(|list| &list.files).filter(|file| file.staged).collect()
    }

    pub fn unstaged(&self) -> Vec<&ChangedFile> {
        self.list.iter().flat_map(|list| &list.files).filter(|file| file.unstaged).collect()
    }
}

pub fn status_tint(palette: &Palette, status: Status) -> Hsla {
    match status {
        Status::Added | Status::Untracked => palette.green(),
        Status::Copied => palette.green(),
        Status::Deleted => palette.red(),
        Status::Renamed | Status::TypeChanged => palette.blue(),
        Status::Modified | Status::Conflicted => palette.orange(),
    }
}

/// A file's status as a small square of its colour with its letter, wherever a page names it.
pub fn status_tag(palette: &Palette, status: Status) -> gpui::Div {
    let tint = status_tint(palette, status);
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(pt(16.0))
        .rounded(pt(4.0))
        .bg(tint.opacity(0.18))
        .font_family(crate::terminal::FONT)
        .text_size(pt(10.0))
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(tint)
        .child(status.letter())
}

impl Shell {
    /// Commits what is staged in a worktree — everything, when nothing is — with the message typed.
    pub fn commit(&mut self, path: &str, cx: &mut Context<Self>) {
        let state = self.changes_of(path, cx);
        let message = state.message.read(cx).text().trim().to_string();
        // With nothing staged, a commit takes everything, as `git commit -a` with the new files.
        let everything = state.staged().is_empty();
        if message.is_empty() {
            self.changes_of(path, cx).error = Some("Write a commit message first.".into());
            cx.notify();
            return;
        }
        let field = path.to_string();
        self.change_repository(
            path,
            move |folder| baboon_core::changes::commit(&message, folder, everything),
            move |shell, cx| {
                if let Some(state) = shell.changes.get(&field) {
                    state.message.update(cx, |input, cx| input.set_text("", cx));
                }
            },
            cx,
        );
    }

    /// Asks an installed agent CLI for the message of what a commit here would take. The
    /// settings are read on the engine's worker and the CLI runs on a thread of its own, in
    /// the app's scratch folder: neither the window nor the engine waits on it.
    pub fn write_commit_message(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(agents) = self.commit_agents.clone() else { return };
        let state = self.changes_of(path, cx);
        if state.writing {
            return;
        }
        state.writing = true;
        state.error = None;
        let staged = !state.staged().is_empty();
        let worktree = self.snapshot.worktrees.get(path);
        let repo_name = worktree.map_or_else(|| path.rsplit('/').next().unwrap_or(path).to_string(), |worktree| worktree.repo_name.clone());
        let branch = worktree.and_then(|worktree| worktree.branch.clone());
        // The ticket the pod is for: its identifier belongs in the subject.
        let issues: Vec<String> = self
            .snapshot
            .pod_holding(path)
            .map(|pod| pod.issues().iter().map(|issue| issue.identifier.clone()).collect())
            .unwrap_or_default();
        let at = path.to_string();
        self.ask_then(
            cx,
            |api| (api.engine.commit_message_settings(), api.engine.commit_message_scratch()),
            move |_, (settings, scratch), cx| {
                cx.spawn(async move |this, cx| {
                    let folder = at.clone();
                    let written = cx
                        .background_executor()
                        .spawn(async move {
                            use baboon_core::commit_message::{Request, DIFF_BUDGET};
                            let (stat, patch) = changes::commit_preview(&folder, staged, DIFF_BUDGET);
                            let request = Request { repo_name, branch, issues, stat, patch };
                            agents.generate(
                                &request,
                                settings.tool,
                                Some(&settings.instruction),
                                &scratch,
                                std::time::Duration::from_secs(90),
                            )
                        })
                        .await;
                    let _ = this.update(cx, |shell, cx| {
                        let Some(state) = shell.changes.get_mut(&at) else { return };
                        state.writing = false;
                        match written {
                            Ok((message, _)) => state.message.update(cx, |field, cx| field.set_text(&message, cx)),
                            Err(why) => state.error = Some(why),
                        }
                        cx.notify();
                    });
                })
                .detach();
            },
        );
        cx.notify();
    }

    /// The state for a worktree's changes, made the first time it is asked for.
    pub fn changes_of(&mut self, path: &str, cx: &mut Context<Self>) -> &mut Changes {
        if !self.changes.contains_key(path) {
            let inks = crate::textarea::Inks {
                placeholder: self.palette.tertiary(),
                caret: self.palette.accent,
                selection: self.palette.accent.opacity(0.3),
                accent: self.palette.accent,
                quiet: self.palette.tertiary(),
                code: self.palette.orange(),
                code_ground: self.palette.primary(0.07),
            };
            let name = path.rsplit('/').next().unwrap_or(path).to_string();
            let name = self.snapshot.worktrees.get(path).map_or(name, |worktree| worktree.repo_name.clone());
            let message = cx.new(|cx| {
                let mut field = TextArea::new(format!("Message for {name}"), cx);
                field.inks = inks;
                // A commit message is plain text, two lines to four; past that it scrolls.
                field.markdown = false;
                field.max_rows = 4;
                field.return_adds_line = true;
                field
            });
            let at = path.to_string();
            cx.subscribe(&message, move |shell: &mut Shell, _, event: &crate::input::InputEvent, cx| {
                if matches!(event, crate::input::InputEvent::Submitted(_)) {
                    shell.commit(&at, cx);
                }
            })
            .detach();
            self.changes.insert(
                path.to_string(),
                Changes {
                    scope: ChangeScope::Working,
                    list: None,
                    loading: false,
                    generation: 0,
                    selected: None,
                    shown: None,
                    diff_generation: 0,
                    collapsed: HashSet::new(),
                    expanded: HashSet::new(),
                    scroll: gpui::UniformListScrollHandle::new(),
                    slide: 0.0,
                    side_by_side: None,
                    message,
                    error: None,
                    busy: false,
                    writing: false,
                },
            );
        }
        self.changes.get_mut(path).expect("just inserted")
    }

    /// Reads the worktree's list again. One read at a time per worktree: a read asked for
    /// while one is under way replaces it, and only the last one is published.
    pub fn load_changes(&mut self, path: &str, cx: &mut Context<Self>) {
        let state = self.changes_of(path, cx);
        state.generation += 1;
        state.loading = true;
        let (generation, scope, at) = (state.generation, state.scope, path.to_string());
        cx.spawn(async move |this, cx| {
            let folder = at.clone();
            let list = cx
                .background_executor()
                .spawn(async move {
                    match scope {
                        ChangeScope::Working => changes::working(&folder),
                        ChangeScope::Branch => changes::branch(&folder, None),
                    }
                })
                .await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                let Some(state) = shell.changes.get_mut(&at) else { return };
                if state.generation != generation {
                    return;
                }
                state.loading = false;
                let changed = state.list.as_ref() != Some(&list);
                state.list = Some(list);
                shell.settle_selection(&at, changed, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// After a new list: keeps the file picked if it is still there (reading its diff again
    /// when anything changed), else picks the first one.
    fn settle_selection(&mut self, path: &str, changed: bool, cx: &mut Context<Self>) {
        let Some(state) = self.changes.get(path) else { return };
        let Some(list) = &state.list else { return };
        let base = list.base.clone();
        let side_for = |file: &ChangedFile, wanted: Option<&DiffSide>| match list.scope {
            ChangeScope::Branch => DiffSide::Branch { base: base.clone() },
            ChangeScope::Working => match wanted {
                Some(DiffSide::Staged) if file.staged => DiffSide::Staged,
                Some(DiffSide::Unstaged) if file.unstaged => DiffSide::Unstaged,
                _ if file.unstaged => DiffSide::Unstaged,
                _ => DiffSide::Staged,
            },
        };
        let kept = state.selected.as_ref().and_then(|(file, side)| {
            list.files.iter().find(|one| one.path == file.path).map(|one| (one.clone(), side_for(one, Some(side))))
        });
        // With nothing picked, the first row of the list as it is shown: what is staged comes first.
        let first = match list.scope {
            ChangeScope::Working => list.files.iter().find(|file| file.staged).map(|file| (file.clone(), DiffSide::Staged)),
            ChangeScope::Branch => None,
        };
        let next = kept.or(first).or_else(|| list.files.first().map(|file| (file.clone(), side_for(file, None))));
        let same = next == state.selected;
        match next {
            // Read again even when the list is the same: git's letter is not a content version,
            // and another edit leaves a file `M`. The same file keeps its folds, and what comes
            // back is published only when it differs from what is showing.
            Some((file, side)) => {
                let _ = changed;
                self.select_change(path, file, side, same, cx)
            }
            None => {
                let state = self.changes.get_mut(path).expect("checked above");
                state.selected = None;
                state.shown = None;
                state.diff_generation += 1;
            }
        }
    }

    /// Picks a file and reads its diff. `keep_folds` is for the same file read again.
    pub fn select_change(&mut self, path: &str, file: ChangedFile, side: DiffSide, keep_folds: bool, cx: &mut Context<Self>) {
        let state = self.changes_of(path, cx);
        state.diff_generation += 1;
        if !keep_folds {
            state.expanded.clear();
            state.slide = 0.0;
            state.shown = None;
            // Another file's diff starts at its top.
            state.scroll = gpui::UniformListScrollHandle::new();
        }
        state.selected = Some((file.clone(), side.clone()));
        let (generation, at) = (state.diff_generation, path.to_string());
        cx.spawn(async move |this, cx| {
            let folder = at.clone();
            let shown = cx.background_executor().spawn(async move { Shown::of(changes::diff(&folder, &file, &side)) }).await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                let Some(state) = shell.changes.get_mut(&at) else { return };
                if state.diff_generation != generation {
                    return;
                }
                if state.shown.as_deref() != Some(&shown) {
                    state.shown = Some(Arc::new(shown));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Runs something that changes the repository, then reads the list again.
    pub fn change_repository(
        &mut self,
        path: &str,
        work: impl FnOnce(&str) -> Result<(), String> + Send + 'static,
        then: impl FnOnce(&mut Shell, &mut Context<Shell>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let state = self.changes_of(path, cx);
        if state.busy {
            return;
        }
        state.busy = true;
        state.error = None;
        let at = path.to_string();
        cx.spawn(async move |this, cx| {
            let folder = at.clone();
            let result = cx.background_executor().spawn(async move { work(&folder) }).await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                if let Some(state) = shell.changes.get_mut(&at) {
                    state.busy = false;
                    state.error = result.as_ref().err().cloned();
                }
                if result.is_ok() {
                    then(shell, cx);
                }
                shell.load_changes(&at, cx);
                // The cards and the sidebar's count read the engine's status.
                shell.refresh_engine();
                cx.notify();
            });
        })
        .detach();
    }
}

const ROW: f32 = 20.0;
const NUMBER: f32 = 46.0;

fn mono() -> &'static str {
    crate::terminal::FONT
}

pub(crate) fn tint(palette: &Palette, kind: LineKind) -> Option<Hsla> {
    match kind {
        LineKind::Added => Some(palette.green().opacity(if palette.dark { 0.16 } else { 0.14 })),
        LineKind::Removed => Some(palette.red().opacity(if palette.dark { 0.18 } else { 0.13 })),
        _ => None,
    }
}

fn shown_text(text: &str) -> String {
    if text.contains('\t') {
        text.replace('\t', "    ")
    } else {
        text.to_string()
    }
}

/// A diff line's text in its colours, tabs widened as `shown_text` widens them.
fn colored_text(palette: &Palette, shown: &Shown, line: &Line) -> AnyElement {
    let text = shown_text(&line.text);
    let key = (line.old_number, line.new_number);
    let (spans, marks) = (shown.colors.get(&key), shown.marks.get(&key));
    if spans.is_none() && marks.is_none() {
        return text.into_any_element();
    }
    let colors = crate::editor::syntax_colors(palette);
    // Where a place in the line is once every tab before it has become four spaces.
    let place = |index: usize| index + line.text.as_bytes()[..index].iter().filter(|byte| **byte == b'\t').count() * 3;
    let inks = spans.into_iter().flatten().map(|span| {
        (place(span.start)..place(span.end), gpui::HighlightStyle { color: Some(colors[span.kind as usize]), ..Default::default() })
    });
    // The words that changed stand out of the line's own tint.
    let ground = match line.kind {
        LineKind::Removed => palette.red(),
        _ => palette.green(),
    }
    .opacity(if palette.dark { 0.38 } else { 0.3 });
    let grounds = marks
        .into_iter()
        .flatten()
        .map(|range| (place(range.start)..place(range.end), gpui::HighlightStyle { background_color: Some(ground), ..Default::default() }));
    let highlights: Vec<_> = gpui::combine_highlights(inks, grounds).collect();
    gpui::StyledText::new(text).with_highlights(highlights).into_any_element()
}

fn number(palette: &Palette, value: Option<usize>) -> Div {
    div()
        .flex_none()
        .w(pt(NUMBER))
        .pr(pt(8.0))
        .text_right()
        .text_color(palette.tertiary())
        .child(value.map(|value| value.to_string()).unwrap_or_default())
}

/// A line's text, slid: the cell clips, the text inside it moves.
fn text_cell(palette: &Palette, shown: &Shown, line: &Line, slide: f32) -> Div {
    div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(div().ml(pt(-slide)).child(colored_text(palette, shown, line)))
}

fn half(palette: &Palette, shown: &Shown, line: Option<&Line>, slide: f32, number_of: impl Fn(&Line) -> Option<usize>) -> Div {
    let base = div().flex().flex_1().min_w_0().h_full().overflow_hidden();
    match line {
        None => base.bg(palette.primary(0.035)),
        Some(line) => base
            .when_some(tint(palette, line.kind), |this, ground| this.bg(ground))
            .child(number(palette, number_of(line)))
            .child(text_cell(palette, shown, line, slide)),
    }
}

fn unified_row(palette: &Palette, shown: &Shown, line: &Line, slide: f32) -> Div {
    let mark = match line.kind {
        LineKind::Added => "+",
        LineKind::Removed => "-",
        _ => " ",
    };
    div()
        .flex()
        .w_full()
        .h(pt(ROW))
        .items_center()
        .when_some(tint(palette, line.kind), |this, ground| this.bg(ground))
        .child(number(palette, line.old_number))
        .child(number(palette, line.new_number))
        .child(div().flex_none().w(pt(14.0)).text_color(palette.secondary()).child(mark))
        .child(text_cell(palette, shown, line, slide))
}

fn side_row(palette: &Palette, shown: &Shown, row: &SideBySideRow, slide: f32) -> Div {
    div()
        .flex()
        .w_full()
        .h(pt(ROW))
        .items_center()
        .child(half(palette, shown, row.left.as_ref(), slide, |line| line.old_number))
        .child(div().flex_none().w(gpui::px(1.0)).h_full().bg(palette.primary(0.1)))
        .child(half(palette, shown, row.right.as_ref(), slide, |line| line.new_number))
}

/// The diff's rows, drawn only where they are on screen.
fn body(shell: &Shell, path: &str, state: &Changes, shown: Arc<Shown>, side_by_side: bool, cx: &mut Context<Shell>) -> AnyElement {
    let weak: WeakEntity<Shell> = cx.entity().downgrade();
    let at = path.to_string();
    let open: OpenGap = Arc::new(move |start, cx| {
        let _ = weak.update(cx, |shell, cx| {
            if let Some(state) = shell.changes.get_mut(&at) {
                state.expanded.insert(start);
                cx.notify();
            }
        });
    });
    let (weak, at): (WeakEntity<Shell>, String) = (cx.entity().downgrade(), path.to_string());
    let slide = Slide {
        scroll: state.scroll.clone(),
        offset: state.slide,
        set: Arc::new(move |offset, cx| {
            let _ = weak.update(cx, |shell, cx| {
                if let Some(state) = shell.changes.get_mut(&at) {
                    state.slide = offset;
                    cx.notify();
                }
            });
        }),
    };
    diff_rows(&shell.palette, "diff-rows", shown, &state.expanded, side_by_side, open, slide)
}

/// Opens the unchanged stretch that starts at a line.
pub(crate) type OpenGap = Arc<dyn Fn(usize, &mut gpui::App)>;

/// A diff's rows, inline or side by side, unchanged stretches folded behind bands that open
/// them; drawn only where they are on screen.
pub(crate) fn diff_rows(
    palette: &Palette,
    id: &'static str,
    shown: Arc<Shown>,
    expanded: &HashSet<usize>,
    side_by_side: bool,
    open: OpenGap,
    slide: Slide,
) -> AnyElement {
    let palette = palette.clone();
    let scroll = slide.scroll;
    let (offset, longest, set) = (slide.offset.min(Slide::limit(shown.longest)), shown.longest, slide.set);
    let items = Arc::new(shown.items(side_by_side, expanded));
    let count = items.len();
    let overview = overview(&palette, id, &shown, &items, side_by_side, scroll.clone());
    let list = uniform_list(id, count, move |range, _, _| {
        range
            .map(|index| match items[index] {
                Item::Row(row) if side_by_side => side_row(&palette, &shown, &shown.rows[row], offset).into_any_element(),
                Item::Row(row) => unified_row(&palette, &shown, &shown.lines[row], offset).into_any_element(),
                Item::Gap { start, end } => {
                    let open = open.clone();
                    div()
                        .id(SharedString::from(format!("{id}-gap-{start}")))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(pt(6.0))
                        .w_full()
                        .h(pt(ROW))
                        .bg(palette.primary(0.05))
                        .text_color(palette.secondary())
                        .cursor_pointer()
                        .hover(|style| style.bg(palette.primary(0.1)))
                        .child(icon("chevron-updown").size(pt(9.0)).text_color(palette.secondary()))
                        .child(format!("{} unchanged lines", end - start + 1))
                        .on_click(move |_, _, cx| open(start, cx))
                        .into_any_element()
                }
            })
            .collect::<Vec<_>>()
    })
    .track_scroll(&scroll)
    .flex_1()
    .h_full()
    .font_family(mono())
    .text_size(pt(12.0));
    // The list scrolls its rows; a sideways turn of the wheel slides every line together.
    div()
        .id(SharedString::from(format!("{id}-slide")))
        .flex()
        .size_full()
        .on_scroll(move |event, window, cx| {
            let delta = event.delta.pixel_delta(window.line_height());
            let (across, along) = (f32::from(delta.x), f32::from(delta.y));
            if across.abs() <= along.abs() {
                return;
            }
            let points = across / (f32::from(window.rem_size()) / 16.0).max(0.1);
            let next = Slide::after(offset, points, longest);
            if next != offset {
                set(next, cx);
            }
        })
        .child(list)
        .children(overview)
        .into_any_element()
}

/// The width of the overview beside a diff.
const OVERVIEW: f32 = 12.0;

/// What a stretch of the overview marks: lines added, lines taken out, or a row with both
/// (side by side, a line replaced).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    Added,
    Removed,
    Both,
}

/// Beside a diff, as Monaco's overview ruler: the whole diff from top to bottom in a strip,
/// where lines were added in green and taken out in red, the rows on screen shaded over them;
/// a press takes the diff there. None for a diff with nothing marked.
fn overview(
    palette: &Palette,
    id: &'static str,
    shown: &Shown,
    items: &[Item],
    side_by_side: bool,
    scroll: gpui::UniformListScrollHandle,
) -> Option<gpui::Stateful<Div>> {
    // Runs of rows marked alike: (first row, how many, what).
    let mut runs: Vec<(usize, usize, Mark)> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let mark = match *item {
            Item::Row(row) if side_by_side => {
                let row = &shown.rows[row];
                let removed = row.left.as_ref().is_some_and(|line| line.kind == LineKind::Removed);
                let added = row.right.as_ref().is_some_and(|line| line.kind == LineKind::Added);
                match (added, removed) {
                    (true, true) => Some(Mark::Both),
                    (true, false) => Some(Mark::Added),
                    (false, true) => Some(Mark::Removed),
                    _ => None,
                }
            }
            Item::Row(row) => match shown.lines[row].kind {
                LineKind::Added => Some(Mark::Added),
                LineKind::Removed => Some(Mark::Removed),
                _ => None,
            },
            Item::Gap { .. } => None,
        };
        if let Some(mark) = mark {
            match runs.last_mut() {
                Some((first, length, kind)) if *kind == mark && *first + *length == index => *length += 1,
                _ => runs.push((index, 1, mark)),
            }
        }
    }
    if runs.is_empty() {
        return None;
    }
    let count = items.len().max(1);
    let (green, red, shade) = (palette.green(), palette.red(), palette.primary(0.1));
    let place = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::<gpui::Pixels>::default()));
    let (painted, pressed, held) = (place.clone(), place, scroll.clone());
    let strip = gpui::canvas(
        move |bounds, _, _| painted.set(bounds),
        move |bounds, _, window, _| {
            let height = f32::from(bounds.size.height);
            let at = |row: usize| f32::from(bounds.top()) + height * row as f32 / count as f32;
            for (first, length, mark) in &runs {
                let top = at(*first);
                let tall = (at(first + length) - top).max(2.0);
                let quad = |left: f32, width: f32, color: Hsla| {
                    gpui::fill(
                        gpui::Bounds::new(gpui::point(gpui::px(left), gpui::px(top)), gpui::size(gpui::px(width), gpui::px(tall))),
                        color,
                    )
                };
                let (left, width) = (f32::from(bounds.left()) + 2.0, f32::from(bounds.size.width) - 4.0);
                match mark {
                    Mark::Added => window.paint_quad(quad(left, width, green)),
                    Mark::Removed => window.paint_quad(quad(left, width, red)),
                    Mark::Both => {
                        window.paint_quad(quad(left, width / 2.0, red));
                        window.paint_quad(quad(left + width / 2.0, width / 2.0, green));
                    }
                }
            }
            // The rows on screen, shaded over the marks, when not every row is.
            let state = scroll.0.borrow();
            let (offset, most, view) = (state.base_handle.offset(), state.base_handle.max_offset(), state.base_handle.bounds());
            let whole = f32::from(most.y) + f32::from(view.size.height);
            if f32::from(most.y) > 0.0 && whole > 0.0 {
                let top = f32::from(bounds.top()) + height * (-f32::from(offset.y) / whole);
                let tall = height * f32::from(view.size.height) / whole;
                window.paint_quad(gpui::fill(
                    gpui::Bounds::new(gpui::point(bounds.left(), gpui::px(top)), gpui::size(bounds.size.width, gpui::px(tall))),
                    shade,
                ));
            }
        },
    )
    .size_full();
    Some(
        div()
            .id(SharedString::from(format!("{id}-overview")))
            .flex_none()
            .w(pt(OVERVIEW))
            .h_full()
            .border_l_1()
            .border_color(palette.primary(0.08))
            .child(strip)
            .on_mouse_down(gpui::MouseButton::Left, move |event, window, _| {
                let bounds = pressed.get();
                if bounds.size.height > gpui::px(0.0) {
                    let fraction = ((event.position.y - bounds.top()) / bounds.size.height).clamp(0.0, 1.0);
                    let row = ((fraction * count as f32) as usize).min(count - 1);
                    held.scroll_to_item(row, gpui::ScrollStrategy::Center);
                    window.refresh();
                }
            }),
    )
}

/// One choice of a head's switch: its word, or its glyph where the head is short of room.
pub(crate) fn choice(
    palette: &Palette,
    id: &str,
    title: &'static str,
    glyph: &'static str,
    selected: bool,
    tight: bool,
) -> gpui::Stateful<Div> {
    let segment =
        crate::controls::Segment { id: SharedString::from(id.to_string()), title: title.into(), icon: tight.then_some(glyph), selected };
    crate::controls::segment(palette, &segment, tight, 22.0).text_size(pt(12.0)).when(tight, |this| this.tip(palette, title))
}

/// What a head's button does something with, said in its colour: quiet, or red for what cannot
/// be taken back. Its words go when the head is short of room; the tooltip keeps them.
pub(crate) fn action(palette: &Palette, id: &str, glyph: &'static str, title: &'static str, ink: Hsla, tight: bool) -> gpui::Stateful<Div> {
    div()
        .id(SharedString::from(id.to_string()))
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(5.0))
        .h(pt(24.0))
        .px(pt(if tight { 6.0 } else { 9.0 }))
        .rounded(pt(7.0))
        .bg(palette.primary(0.06))
        .border_1()
        .border_color(palette.primary(0.1))
        .text_size(pt(12.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(ink)
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.12)))
        .child(icon(glyph).size(pt(13.0)).text_color(ink))
        .when(!tight, |this| this.child(title))
}

/// Which two versions a diff is between, in the colour that goes with it.
pub fn side_tint(palette: &Palette, side: &DiffSide) -> Hsla {
    match side {
        DiffSide::Staged => palette.green(),
        DiffSide::Unstaged => palette.orange(),
        DiffSide::Branch { .. } => palette.blue(),
        DiffSide::Commit { .. } => palette.purple(),
    }
}

/// A file's path in a head: its folder quiet, its name at full strength.
pub(crate) fn path_line(palette: &Palette, path: &str) -> Div {
    let (folder, name) = path.rsplit_once('/').map_or((String::new(), path), |(folder, name)| (format!("{folder}/"), name));
    div()
        .flex()
        .min_w_0()
        .overflow_hidden()
        .font_family(crate::terminal::FONT)
        .text_size(pt(12.0))
        .child(div().min_w_0().truncate().text_color(palette.secondary()).child(folder))
        .child(div().flex_none().child(name.to_string()))
}

/// How many lines came and went, in a diff's own colours; a side with none is left out.
pub(crate) fn line_counts(palette: &Palette, added: usize, removed: usize) -> Div {
    div()
        .flex()
        .flex_none()
        .gap(pt(5.0))
        .text_size(pt(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .tabular()
        .when(added > 0, |this| this.child(div().text_color(palette.green()).child(format!("+{added}"))))
        .when(removed > 0, |this| this.child(div().text_color(palette.red()).child(format!("−{removed}"))))
}

/// The line under the page's name: what there is, and where to pick from when nothing is.
pub fn changes_line(scope: ChangeScope, staged: usize, unstaged: usize, files: usize, picked: bool) -> String {
    let count = match scope {
        _ if files == 0 && scope == ChangeScope::Working => return "Working tree clean".into(),
        ChangeScope::Working => {
            let mut parts = Vec::new();
            if staged > 0 {
                parts.push(format!("{staged} staged"));
            }
            if unstaged > 0 {
                parts.push(format!("{unstaged} unstaged"));
            }
            parts.join(" · ")
        }
        ChangeScope::Branch => format!("{files} file{} on this branch", if files == 1 { "" } else { "s" }),
    };
    if picked || files == 0 {
        count
    } else {
        format!("{count} · pick a file in the sidebar")
    }
}

/// Under this a head keeps to glyphs where it had words.
const TIGHT: f32 = 860.0;
/// Under this the file's strip does too.
const TIGHT_STRIP: f32 = 640.0;
/// Under this the head's controls go on a line of their own, so the page keeps its name.
const CRAMPED: f32 = 480.0;

/// The diff head's menus: the file as a page (the right-click has those; the More button
/// stands beside the Open File button already), in Cursor, in the Finder.
pub fn file_menu(whole: &str, file: &ChangedFile, with_open: bool) -> Vec<crate::menu::MenuItem> {
    use crate::menu::MenuItem;
    let there = file.status != Status::Deleted;
    let mut items = Vec::new();
    if with_open {
        items.push(MenuItem::action("Open File", Act::RevealFile { path: whole.to_string(), beside: false }).enabled(there));
        items.push(MenuItem::action("Open File to the Side", Act::RevealFile { path: whole.to_string(), beside: true }).enabled(there));
    }
    items.push(MenuItem::action("Open in Cursor", Act::OpenFileInCursor(whole.to_string())).enabled(there));
    items.push(MenuItem::Separator);
    items.push(MenuItem::action("Reveal in Finder", Act::RevealInFinder(whole.to_string())).enabled(there));
    items.push(MenuItem::action("Copy Path", Act::CopyText(whole.to_string())));
    items.push(MenuItem::action("Copy Relative Path", Act::CopyText(file.path.clone())));
    items
}

/// The Changes page for a worktree, in a pane `width` points wide.
pub fn page(shell: &Shell, path: &str, worktrees: &[baboon_core::models::Worktree], width: f32, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let Some(state) = shell.changes.get(path) else {
        return empty_state(palette, "diff", "Changes", "Reading what changed…", None).size_full().into_any_element();
    };
    let side_by_side = state.side_by_side.unwrap_or(width >= 760.0);
    let at = path.to_string();
    let tight = width < TIGHT;
    let (staged, unstaged) = (state.staged().len(), state.unstaged().len());

    // The head: whose changes, how many, what is compared and how it is shown.
    let said = state
        .list
        .as_ref()
        .filter(|list| list.error.is_none())
        .map(|list| SharedString::from(changes_line(state.scope, staged, unstaged, list.files.len(), state.selected.is_some())));
    let head = crate::controls::page_head(palette)
        .overflow_hidden()
        .children(crate::workbench::whose(shell, worktrees, path, cx))
        .child(icon("diff").flex_none().size(pt(16.0)).text_color(palette.orange()))
        .child(crate::controls::head_titles(palette, "Changes", said).flex_1());
    let cramped = width < CRAMPED;
    let mut controls = div().flex().flex_none().items_center().gap(pt(11.0));
    // Everything in or out of the index at once.
    if state.scope == ChangeScope::Working {
        if unstaged > 0 {
            let to = at.clone();
            controls = controls.child(
                action(palette, "changes-stage-all", "plus", "Stage All", palette.text(), tight)
                    .tip(palette, "Stage every change (git add -A)")
                    .on_click(cx.listener(move |this, _, window, cx| this.run(Act::StageAll { path: to.clone() }, window, cx))),
            );
        }
        if staged > 0 {
            let to = at.clone();
            controls = controls.child(
                action(palette, "changes-unstage-all", "minus", "Unstage All", palette.text(), tight)
                    .tip(palette, "Take everything out of the index (git reset)")
                    .on_click(cx.listener(move |this, _, window, cx| this.run(Act::UnstageAll { path: to.clone() }, window, cx))),
            );
        }
    }
    let mut scopes = crate::controls::segmented_well(palette);
    for (scope, id, glyph) in
        [(ChangeScope::Working, "changes-scope-working", "pencil"), (ChangeScope::Branch, "changes-scope-branch", "branch")]
    {
        let to = at.clone();
        scopes = scopes.child(
            choice(palette, id, scope.title(), glyph, state.scope == scope, tight)
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::SetChangeScope { path: to.clone(), scope }, window, cx))),
        );
    }
    let mut views = crate::controls::segmented_well(palette);
    for (wanted, id, title, glyph) in
        [(false, "changes-view-unified", "Inline", "list-indent"), (true, "changes-view-split", "Side by Side", "split-right")]
    {
        let to = at.clone();
        views = views.child(choice(palette, id, title, glyph, side_by_side == wanted, tight).on_click(
            cx.listener(move |this, _, window, cx| this.run(Act::SetDiffSideBySide { path: to.clone(), side_by_side: wanted }, window, cx)),
        ));
    }
    let controls = controls.child(scopes).child(div().when(cramped, |this| this.flex_1())).child(views);
    let (head, under) = match cramped {
        true => (head, Some(controls.w_full().h(pt(40.0)).px(pt(14.0)).gap(pt(6.0)).border_b_1().border_color(palette.primary(0.1)))),
        false => (head.child(controls), None),
    };
    let strip = state.selected.as_ref().map(|(file, side)| file_strip(shell, &at, file, side, state.shown.as_deref(), width, cx));

    // The diff, or what stands in for it.
    let content: AnyElement = match (&state.list, &state.selected, &state.shown) {
        (None, _, _) => empty_state(palette, "diff", "Changes", "Reading what changed…", None).size_full().into_any_element(),
        (Some(list), _, _) if list.error.is_some() => {
            empty_state(palette, "warning", "Git could not read this folder", list.error.as_deref().unwrap_or(""), None)
                .size_full()
                .into_any_element()
        }
        (Some(_), None, _) => match state.scope {
            ChangeScope::Working => {
                empty_state(palette, "check", "Nothing to commit", "The working tree is clean.", None).size_full().into_any_element()
            }
            ChangeScope::Branch => {
                empty_state(palette, "check", "Nothing on this branch yet", "This branch has no commits its base does not have.", None)
                    .size_full()
                    .into_any_element()
            }
        },
        (Some(_), Some(_), None) => div().size_full().into_any_element(),
        (Some(_), Some((file, _)), Some(shown)) if shown.diff.is_binary => {
            empty_state(palette, "file", file.file_name(), "A binary file: there are no lines to compare.", None)
                .size_full()
                .into_any_element()
        }
        (Some(_), Some((file, _)), Some(shown)) if shown.lines.is_empty() => {
            let message = shown
                .diff
                .hunks
                .first()
                .map(|hunk| hunk.header.clone())
                .filter(|header| !header.is_empty())
                .unwrap_or_else(|| "No lines differ: the change is to the file's mode or name.".to_string());
            empty_state(palette, "file", file.file_name(), &message, None).size_full().into_any_element()
        }
        (Some(_), Some(_), Some(shown)) => body(shell, path, state, shown.clone(), side_by_side, cx),
    };

    let page = div()
        .flex()
        .flex_col()
        .size_full()
        .bg(palette.editor)
        .child(head)
        .children(under)
        .children(strip)
        .child(div().flex_1().min_h_0().w_full().child(content));

    page.into_any_element()
}

/// The file whose diff shows, over it: what happened to it, where it is, which versions are
/// compared, and what can be done with it.
fn file_strip(
    shell: &Shell,
    at: &str,
    file: &ChangedFile,
    side: &DiffSide,
    shown: Option<&Shown>,
    width: f32,
    cx: &mut Context<Shell>,
) -> Div {
    let palette = &shell.palette;
    let tight = width < TIGHT_STRIP;
    let whole = format!("{at}/{}", file.path);
    let gone = file.status == Status::Deleted;
    let mut strip = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(8.0))
        .w_full()
        .h(pt(40.0))
        .px(pt(14.0))
        .overflow_hidden()
        .border_b_1()
        .border_color(palette.primary(0.1))
        .child(status_tag(palette, file.status))
        .child(path_line(palette, &file.path))
        // A rename says where the file was.
        .children(file.previous_path.as_ref().map(|from| {
            div()
                .min_w_0()
                .truncate()
                .font_family(crate::terminal::FONT)
                .text_size(pt(11.5))
                .text_color(palette.secondary())
                .child(format!("← {from}"))
        }))
        .when(width >= CRAMPED, |this| this.child(crate::controls::tag(side.title(), side_tint(palette, side))))
        .child(div().flex_1())
        .children(shown.map(|shown| line_counts(palette, shown.added, shown.removed)));
    // Into or out of the index, thrown away, opened.
    match side {
        DiffSide::Unstaged => {
            let (to, name) = (at.to_string(), file.path.clone());
            strip = strip.child(
                action(palette, "changes-stage", "plus", "Stage", palette.text(), tight).tip(palette, "Stage this file").on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.run(Act::Stage { path: to.clone(), files: vec![name.clone()] }, window, cx)
                    }),
                ),
            );
            let (to, asked) = (at.to_string(), file.clone());
            let untracked = file.status == Status::Untracked;
            let (glyph, title) = if untracked { ("trash", "Delete") } else { ("undo", "Discard") };
            strip = strip.child(
                action(palette, "changes-discard", glyph, title, palette.red(), tight)
                    .tip(palette, if untracked { "Delete this untracked file…" } else { "Throw away the changes to this file…" })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run(Act::AskDiscard { path: to.clone(), file: asked.clone() }, window, cx)
                    })),
            );
        }
        DiffSide::Staged => {
            let (to, name) = (at.to_string(), file.path.clone());
            strip = strip.child(
                action(palette, "changes-unstage", "minus", "Unstage", palette.text(), tight)
                    .tip(palette, "Take this file out of the index")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run(Act::Unstage { path: to.clone(), files: vec![name.clone()] }, window, cx)
                    })),
            );
        }
        _ => {}
    }
    let open = whole.clone();
    let (menu_whole, menu_file) = (whole.clone(), file.clone());
    let (all_whole, all_file) = (whole, file.clone());
    strip
        .child(
            action(palette, "changes-open-file", "file", "Open File", palette.text(), tight)
                .when(gone, |this| this.opacity(0.4))
                .tip(palette, "Open the whole file as it is now\n⌥-click opens it beside this pane, so the diff stays")
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    if !gone {
                        let beside = event.modifiers().alt;
                        this.run(Act::RevealFile { path: open.clone(), beside }, window, cx)
                    }
                })),
        )
        .child(
            crate::controls::icon_button(palette, "changes-more", "more", 13.0)
                .tip(palette, "More: open in Cursor, reveal this file in Finder, copy its path")
                .on_click(cx.listener(move |this, _, window, cx| {
                    let items = file_menu(&menu_whole, &menu_file, false);
                    this.open_menu(window.mouse_position(), items, cx);
                })),
        )
        // The whole strip answers the right-click, not only the words on it.
        .on_mouse_down(
            gpui::MouseButton::Right,
            cx.listener(move |this, _, window, cx| {
                let items = file_menu(&all_whole, &all_file, true);
                this.open_menu(window.mouse_position(), items, cx);
            }),
        )
}

/// Which repository the sidebar's commit box serves: the
/// Changes page in focus; else the one Changes page showing; else, with no diff open, the one
/// repository whose changed files are unfolded and has some. Never a guess between two.
pub fn commit_footer_path(
    shell: &Shell,
    target: &baboon_core::panes::Target,
    worktrees: &[baboon_core::models::Worktree],
) -> Option<String> {
    use crate::workbench::sidebar::fold_key;
    let layout = shell.selection.layout_for(Some(target));
    use baboon_core::panes::Page;
    if let Page::Changes { path } = layout.focused_page() {
        return Some(path);
    }
    let showing: Vec<String> = layout
        .panes()
        .iter()
        .filter_map(|pane| match &pane.page {
            Page::Changes { path } => Some(path.clone()),
            _ => None,
        })
        .collect();
    match showing.len() {
        1 => return showing.into_iter().next(),
        0 => {}
        _ => return None,
    }
    let unfolded: Vec<&baboon_core::models::Worktree> = worktrees
        .iter()
        .filter(|worktree| {
            shell.folds.contains(&fold_key("changes", &worktree.path))
                && !shell.folds.contains(&fold_key("collapsed", &worktree.path))
                && shell.snapshot.statuses.get(&worktree.path).is_some_and(|status| status.changed_files > 0)
        })
        .collect();
    (unfolded.len() == 1).then(|| unfolded[0].path.clone())
}

/// Commit from the bottom of the sidebar, where an editor's source-control view puts it: the
/// message, then one full-width button under it saying what it will take and where, the agent
/// that can write the message, and what went wrong. Nothing until the repository's changes are
/// read.
/// The commit box's floor, two lines with its inset, and its ceiling, four: about twice the floor.
pub const COMMIT_LEAST: f32 = 44.0;
pub const COMMIT_MOST: f32 = 96.0;

pub fn commit_footer(shell: &Shell, path: &str, repo: &str, cx: &mut Context<Shell>) -> Option<Div> {
    let palette = &shell.palette;
    let state = shell.changes.get(path)?;
    let list = state.list.as_ref()?;
    let at = path.to_string();
    let files = list.files.len();
    let staged = state.staged().len();
    let stage_too = staged == 0;
    let typed = !state.message.read(cx).text().trim().is_empty();
    let able = !state.busy && typed && files > 0;
    let (commit_at, write_at, dismiss_at) = (at.clone(), at.clone(), at.clone());
    // The agent that would write the message: the one chosen in Settings when it is installed,
    // else the best there is. None installed, or the offer switched off: no button.
    let offer = &shell.snapshot.commit;
    let tool = shell.commit_agents.as_ref().filter(|_| offer.offered).and_then(|agents| agents.preferred(offer.tool));
    let mut field = div()
        .flex()
        .items_start()
        .w_full()
        .rounded(pt(7.0))
        .bg(palette.primary(0.05))
        .border_1()
        .border_color(palette.primary(0.12))
        .track_focus(&state.message.read(cx).focus_handle(cx))
        .focus(|style| style.border_color(palette.accent.opacity(0.55)))
        // Two lines to start with, up to four as the message grows; past that it scrolls, so the
        // list of changed files above is never squeezed out by an essay.
        .child(
            div()
                .flex_1()
                .min_w_0()
                .min_h(pt(COMMIT_LEAST))
                .max_h(pt(COMMIT_MOST))
                .overflow_hidden()
                .px(pt(9.0))
                .py(pt(5.0))
                .child(state.message.clone()),
        );
    if let Some(tool) = tool {
        let help = if state.writing {
            format!("{} is writing a message…", tool.title())
        } else {
            format!("Write the message from this repository's diff with {} — {}", tool.title(), tool.trace())
        };
        let can_write = !state.writing && files > 0;
        field = field.child(
            crate::controls::icon_button(palette, "changes-write-message", if state.writing { "clock" } else { "sparkles" }, 13.0)
                .m(pt(4.0))
                .when(!can_write, |this| this.opacity(0.5))
                .tip(palette, help)
                .when(can_write, |this| {
                    this.on_click(
                        cx.listener(move |this, _, window, cx| this.run(Act::WriteCommitMessage { path: write_at.clone() }, window, cx)),
                    )
                }),
        );
    }
    // The button says the repository and the count: what exactly is going in, and where.
    let title = if state.busy {
        "Working…".to_string()
    } else if files == 0 {
        "Nothing to commit".to_string()
    } else if stage_too {
        format!("Stage All & Commit · {repo}")
    } else {
        format!("Commit {staged} · {repo}")
    };
    let button = pill_button(palette, "changes-commit", Some("check"), title, true)
        .w_full()
        .justify_center()
        .when(!able, |this| this.opacity(0.45))
        .tip(
            palette,
            if stage_too {
                format!("Nothing is staged, so this stages every change in {repo} and commits it (⌘↩)")
            } else {
                format!(
                    "Commit the {staged} staged file{} in {repo}; the unstaged ones stay as they are (⌘↩)",
                    if staged == 1 { "" } else { "s" }
                )
            },
        )
        .when(able, |this| {
            this.on_click(cx.listener(move |this, _, window, cx| this.run(Act::Commit { path: commit_at.clone() }, window, cx)))
        });
    let mut foot = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(pt(6.0))
        .w_full()
        .px(pt(8.0))
        .pt(pt(8.0))
        .pb(pt(10.0))
        .border_t_1()
        .border_color(palette.primary(0.1))
        .bg(palette.surface)
        .child(field)
        .child(button);
    if let Some(tool) = tool {
        // Who writes the message, and that what they are asked for is the user's to change.
        foot = foot.child(
            div()
                .flex()
                .items_center()
                .gap(pt(4.0))
                .text_size(pt(11.0))
                .text_color(palette.tertiary())
                .child(icon("sparkles").size(pt(11.0)).text_color(palette.tertiary()))
                .child(format!("asks {}", tool.title()))
                .child("·")
                .child(
                    div()
                        .id("changes-edit-prompt")
                        .cursor_pointer()
                        .underline()
                        .child("edit the prompt")
                        .tip(palette, "Settings → Commit Messages: change what the agent is asked for, or put it back")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.run(
                                Act::Settings(crate::settings::SettingsAct::Open(Some(baboon_core::settings_catalog::Tab::Commits))),
                                window,
                                cx,
                            )
                        })),
                ),
        );
    }
    foot = foot.children(state.error.as_ref().map(|error| {
        div()
            .flex()
            .items_start()
            .gap(pt(5.0))
            .text_size(pt(11.0))
            .text_color(palette.secondary())
            .child(icon("warning").size(pt(12.0)).text_color(palette.orange()))
            .child(div().flex_1().min_w_0().child(error.clone()))
            .child(
                div()
                    .id("changes-dismiss-error")
                    .flex_none()
                    .cursor_pointer()
                    .child(icon("x").size(pt(8.0)).text_color(palette.tertiary()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(state) = this.changes.get_mut(&dismiss_at) {
                            state.error = None;
                            cx.notify();
                        }
                    })),
            )
    }));
    Some(foot)
}

#[cfg(test)]
mod slide_tests {
    use super::*;

    #[test]
    fn the_line_under_changes_counts_what_there_is_and_says_where_to_pick() {
        use ChangeScope::{Branch, Working};
        assert_eq!(changes_line(Working, 0, 0, 0, false), "Working tree clean");
        assert_eq!(changes_line(Working, 1, 3, 4, false), "1 staged · 3 unstaged · pick a file in the sidebar");
        assert_eq!(changes_line(Working, 0, 2, 2, true), "2 unstaged");
        assert_eq!(changes_line(Branch, 0, 0, 1, true), "1 file on this branch");
        assert_eq!(changes_line(Branch, 0, 0, 0, false), "0 files on this branch");
    }

    #[test]
    fn a_diff_slides_no_further_than_its_longest_line_and_never_before_its_start() {
        // A diff whose lines all fit does not slide at all.
        assert_eq!(Slide::limit(20), 0.0);
        assert_eq!(Slide::after(0.0, -500.0, 20), 0.0);
        // A 400-character line: the wheel turned left moves the text left, up to the limit.
        let limit = Slide::limit(400);
        assert_eq!(limit, 400.0 * CHARACTER - 240.0);
        assert_eq!(Slide::after(0.0, -120.0, 400), 120.0);
        assert_eq!(Slide::after(120.0, -1.0e6, 400), limit);
        assert_eq!(Slide::after(120.0, 300.0, 400), 0.0);
    }

    #[test]
    fn the_longest_line_counts_a_tab_as_the_four_spaces_it_is_drawn_as() {
        let line =
            |id: usize, text: &str| Line { id, kind: LineKind::Added, text: text.into(), old_number: None, new_number: Some(id + 1) };
        let diff = FileDiff {
            path: "a.txt".into(),
            hunks: vec![baboon_core::changes::Hunk {
                id: 0,
                header: "@@ -0,0 +1,2 @@".into(),
                lines: vec![line(0, "\t\tab"), line(1, "abcde")],
            }],
            ..FileDiff::default()
        };
        assert_eq!(Shown::of(diff).longest, 10);
    }
}

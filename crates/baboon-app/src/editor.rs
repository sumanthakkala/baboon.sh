//! A text editor for a file open in a pane: GPUI has none. The text and every key's meaning
//! are `Buffer`'s; this is the drawing — only the lines on screen are shaped, so a long file
//! costs what a short one does — the caret and selection, the mouse, the wheel, the clipboard,
//! and the system's input methods (dead keys and composed scripts go through them).
//!
//! The editor owns its scroll position and says one thing to whoever holds it: the text
//! changed. What "unsaved" means, and saving, are the page's and the shell's.

mod buffer;
pub mod fold;
pub mod wrap;

pub use buffer::Buffer;

use crate::input::{
    Backspace, Copy, Cut, Delete, DeleteToStart, DeleteWordLeft, End, Home, Left, Paste, Right, SelectAll, SelectEnd, SelectHome,
    SelectLeft, SelectRight, SelectWordLeft, SelectWordRight, WordLeft, WordRight,
};
use crate::input::{InputEvent, TextInput};
use crate::theme::pt;
use baboon_core::syntax::{Kind, Language, Span, State};
use gpui::{
    actions, div, fill, point, prelude::*, px, relative, size, App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font, GlobalElementId, Hsla, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, ScrollEvent, ShapedLine, SharedString, Style,
    TextRun, UTF16Selection, UnderlineStyle, Window,
};
use std::ops::Range;

actions!(
    code_editor,
    [
        Up,
        Down,
        SelectUp,
        SelectDown,
        PageUp,
        PageDown,
        DocumentStart,
        DocumentEnd,
        SelectDocumentStart,
        SelectDocumentEnd,
        Newline,
        Indent,
        Outdent,
        Undo,
        Redo,
        Find,
        FindNext,
        FindPrevious,
        Replace,
        ReplaceAll,
        GoToLine,
        Fold,
        Unfold,
        FoldAll,
        UnfoldAll
    ]
);

/// The find bar's own context: the field in it is not the editor, but ⌘G still walks.
const FIND_CONTEXT: &str = "CodeEditorFind";

const CONTEXT: &str = "CodeEditor";
/// A line's height, in points; the same as the read-only listing's.
pub const ROW: f32 = 19.0;
/// How much of one line is laid out. A line past this (a minified bundle, a JSON dump on one
/// line) is cut on screen, and its file is not typed into: see `too_wide`.
pub const LINE_LIMIT: usize = 20_000;
const TAB: &str = "    ";
/// The minimap, as Monaco draws it at its first scale: a strip at the right, a row of the text
/// two pixels tall, a column three quarters of one, as far as 120 columns.
const MINIMAP_ROW: f32 = 2.0;
const MINIMAP_COLUMN: f32 = 0.75;
const MINIMAP_COLUMNS: usize = 120;
const MINIMAP_WIDTH: f32 = MINIMAP_COLUMN * MINIMAP_COLUMNS as f32;
/// How wide the text has to be, the minimap aside, for the minimap to be drawn at all.
const MINIMAP_LEAST_TEXT: f32 = 320.0;

/// A stretch of a row in the minimap: where it starts and how long it is, in columns, and what
/// it is coloured as (`None`, the text's own colour).
#[derive(Clone, Copy)]
struct Block {
    row: u32,
    column: u16,
    columns: u16,
    kind: Option<Kind>,
}

/// What a minimap's blocks were built from: the text's edit count, the folds, the wrap width,
/// and the rows.
type MinimapKey = (u64, u64, Option<usize>, usize, usize);

/// The minimap as the last frame laid it out, for the mouse.
#[derive(Clone)]
struct MinimapMetrics {
    left: Pixels,
    /// The first row it shows.
    first: usize,
    /// How far the slider moves for each pixel the text scrolls: the slider's place is this
    /// times the scroll.
    per_scroll: f32,
    slider_top: Pixels,
    slider_height: Pixels,
}

/// The keys an editor answers, bound once when the app starts.
pub fn bind(cx: &mut App) {
    let on = Some(CONTEXT);
    cx.bind_keys(
        [
            crate::keys::on("backspace", Backspace, on),
            crate::keys::on("delete", Delete, on),
            crate::keys::on("left", Left, on),
            crate::keys::on("right", Right, on),
            crate::keys::on("up", Up, on),
            crate::keys::on("down", Down, on),
            crate::keys::on("shift-left", SelectLeft, on),
            crate::keys::on("shift-right", SelectRight, on),
            crate::keys::on("shift-up", SelectUp, on),
            crate::keys::on("shift-down", SelectDown, on),
            crate::keys::on("alt-left", WordLeft, on),
            crate::keys::on("alt-right", WordRight, on),
            crate::keys::on("alt-shift-left", SelectWordLeft, on),
            crate::keys::on("alt-shift-right", SelectWordRight, on),
            crate::keys::on("alt-backspace", DeleteWordLeft, on),
            crate::keys::on("cmd-backspace", DeleteToStart, on),
            crate::keys::on("cmd-a", SelectAll, on),
            crate::keys::on("cmd-left", Home, on),
            crate::keys::on("cmd-right", End, on),
            crate::keys::on("home", Home, on),
            crate::keys::on("end", End, on),
            crate::keys::on("ctrl-a", Home, on),
            crate::keys::on("ctrl-e", End, on),
            crate::keys::on("cmd-shift-left", SelectHome, on),
            crate::keys::on("cmd-shift-right", SelectEnd, on),
            crate::keys::on("shift-home", SelectHome, on),
            crate::keys::on("shift-end", SelectEnd, on),
            crate::keys::on("cmd-up", DocumentStart, on),
            crate::keys::on("cmd-down", DocumentEnd, on),
            crate::keys::on("cmd-shift-up", SelectDocumentStart, on),
            crate::keys::on("cmd-shift-down", SelectDocumentEnd, on),
            crate::keys::on("pageup", PageUp, on),
            crate::keys::on("pagedown", PageDown, on),
            crate::keys::on("enter", Newline, on),
            crate::keys::on("tab", Indent, on),
            crate::keys::on("shift-tab", Outdent, on),
            crate::keys::on("cmd-z", Undo, on),
            crate::keys::on("cmd-f", Find, on),
            // Monaco's folding chords; ⌘⌥[ is the window's, for the pane before.
            crate::keys::on("cmd-k cmd-[", Fold, on),
            crate::keys::on("cmd-k cmd-]", Unfold, on),
            crate::keys::on("cmd-k cmd-0", FoldAll, on),
            crate::keys::on("cmd-k cmd-j", UnfoldAll, on),
            crate::keys::on("cmd-g", FindNext, on),
            crate::keys::on("cmd-shift-g", FindPrevious, on),
            crate::keys::on("cmd-f", Find, Some(FIND_CONTEXT)),
            crate::keys::on("cmd-g", FindNext, Some(FIND_CONTEXT)),
            crate::keys::on("cmd-shift-g", FindPrevious, Some(FIND_CONTEXT)),
            crate::keys::on("shift-enter", FindPrevious, Some(FIND_CONTEXT)),
            crate::keys::on("alt-cmd-f", Replace, on),
            crate::keys::on("alt-cmd-f", Replace, Some(FIND_CONTEXT)),
            crate::keys::on("alt-cmd-enter", ReplaceAll, Some(FIND_CONTEXT)),
            crate::keys::on("ctrl-g", GoToLine, on),
            crate::keys::on("cmd-shift-z", Redo, on),
            crate::keys::on("cmd-v", Paste, on),
            crate::keys::on("cmd-c", Copy, on),
            crate::keys::on("cmd-x", Cut, on),
        ]
        .into_iter()
        .flatten(),
    );
}

/// The one thing an editor says: its text is no longer what it was.
#[derive(Clone, Debug, PartialEq)]
pub enum EditorEvent {
    Changed,
}

#[derive(Clone, Copy, Debug)]
pub struct Colors {
    pub ground: Hsla,
    pub numbers: Hsla,
    pub caret: Hsla,
    pub selection: Hsla,
    pub current_line: Hsla,
    /// What a comment, a string, a keyword and the rest are drawn in; see `syntax_colors`.
    pub syntax: [Hsla; KINDS],
    /// Behind every place the words being looked for occur.
    pub found: Hsla,
    /// The find bar: its ground, its words, its quieter words and its hairline.
    pub bar: Hsla,
    pub text: Hsla,
    pub quiet: Hsla,
    pub line: Hsla,
}

/// The words being looked for in an editor, and where they are.
struct Finding {
    input: Entity<TextInput>,
    query: String,
    /// Every place, in order; of the text as it was after `edits` changes.
    places: Vec<Range<usize>>,
    edits: u64,
    /// The second field, once ⌥⌘F has asked for it, and what is typed in it.
    replace: Option<Entity<TextInput>>,
    replacement: String,
}

impl Finding {
    /// The place that is selected right now, when the selection is one of them.
    fn current(&self, selection: &Range<usize>) -> Option<usize> {
        self.places.binary_search_by_key(&selection.start, |place| place.start).ok().filter(|index| self.places[*index] == *selection)
    }
}

/// How many kinds of coloured text there are.
pub const KINDS: usize = 11;

/// The colour each kind of text takes in a theme: the palette's own hues, so a file reads as
/// part of the app in every theme.
pub fn syntax_colors(palette: &crate::theme::Palette) -> [Hsla; KINDS] {
    let mut colors = [palette.text(); KINDS];
    for (kind, color) in [
        (Kind::Comment, palette.tertiary()),
        (Kind::String, palette.green()),
        (Kind::Number, palette.orange()),
        (Kind::Keyword, palette.purple()),
        (Kind::Constant, palette.orange()),
        (Kind::Type, palette.yellow()),
        (Kind::Function, palette.blue()),
        (Kind::Key, palette.blue()),
        (Kind::Tag, palette.red()),
        (Kind::Attribute, palette.orange()),
        (Kind::Heading, palette.blue()),
    ] {
        // Opaque, over the editor's ground: a highlight is blended over the text's own colour,
        // and a translucent grey over white text is white again.
        colors[kind as usize] = palette.editor.blend(color);
    }
    colors
}

/// A line as the tokenizer reads it: what is drawn of it, and no more.
fn cut(line: &str) -> &str {
    if line.len() <= LINE_LIMIT {
        return line;
    }
    let mut end = LINE_LIMIT;
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    &line[..end]
}

/// The coloured stretches of a line that fall within part of it, counted from that part's start.
fn spans_within(spans: &[Span], within: Range<usize>) -> Vec<Span> {
    spans
        .iter()
        .filter(|span| span.end > within.start && span.start < within.end)
        .map(|span| Span {
            start: span.start.max(within.start) - within.start,
            end: span.end.min(within.end) - within.start,
            kind: span.kind,
        })
        .collect()
}

/// A line's coloured stretches as runs over the line as drawn (tabs widened), plain text between.
fn colored_runs(line: &str, spans: &[Span], font: &Font, base: Hsla, colors: &[Hsla; KINDS]) -> Vec<TextRun> {
    let run =
        |len: usize, color: Hsla| TextRun { len, font: font.clone(), color, background_color: None, underline: None, strikethrough: None };
    let total = shown(line, line.len());
    let mut runs = Vec::with_capacity(spans.len() * 2 + 1);
    let mut at = 0;
    for span in spans {
        let (start, end) = (shown(line, span.start), shown(line, span.end));
        if start > at {
            runs.push(run(start - at, base));
        }
        if end > start {
            runs.push(run(end - start, colors[span.kind as usize]));
        }
        at = end.max(at);
    }
    if total > at {
        runs.push(run(total - at, base));
    }
    runs
}

/// Where a reader was in a file: what was scrolled to, the caret and selection, what was folded.
/// Kept when the file's editor goes with its tab and given to the next one, as Monaco's view
/// states are.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewState {
    scroll: Point<Pixels>,
    anchor: usize,
    head: usize,
    folds: std::collections::BTreeSet<usize>,
}

/// What the last frame measured, for the mouse to be answered with.
#[derive(Clone)]
struct Metrics {
    bounds: Bounds<Pixels>,
    gutter: Pixels,
    line_height: Pixels,
    font: Font,
    font_size: Pixels,
    advance: Pixels,
    minimap: Option<MinimapMetrics>,
}

pub struct Editor {
    focus: FocusHandle,
    pub buffer: Buffer,
    /// Shown and selectable, never changed: text the app could not write back unchanged.
    pub read_only: bool,
    pub colors: Colors,
    /// How far the text is scrolled, both ways; never negative.
    scroll: Point<Pixels>,
    /// The caret moved: the next frame scrolls it into view.
    reveal: bool,
    selecting: bool,
    /// What an input method is composing.
    marked: Option<Range<usize>>,
    /// The widest line seen so far: how far the text scrolls sideways.
    widest: Pixels,
    metrics: Option<Metrics>,
    /// What the text is written in; `None` is drawn plain.
    pub language: Option<&'static Language>,
    /// The state each line begins in, for as many lines as have been asked for: kept from
    /// frame to frame, cut back to the line an edit touched, and read on only as far as the
    /// last line on screen. Owned by the editor and gone with it; one byte or two per line.
    states: Vec<State>,
    /// The find bar, while it is open.
    finding: Option<Finding>,
    /// The Go to Line field, while it is open.
    going: Option<Entity<TextInput>>,
    /// Long lines wrap at the pane's edge instead of running past it (Markdown read as source,
    /// under its budget). Off, the text scrolls sideways.
    pub wrap: bool,
    /// Where the lines break, for the width and the text of the last frame; rebuilt when either
    /// changes, dropped when the file is read again.
    layout: Option<wrap::Layout>,
    /// The column a run of up and down keys keeps aiming for through wrapped rows, with the
    /// place the caret was left at: any other move leaves the caret elsewhere and ends the run.
    goal: Option<(usize, usize)>,
    /// The lines whose regions are folded, by the line each opens from.
    folds: std::collections::BTreeSet<usize>,
    /// Counts every change to `folds`: what tells the layout it is old.
    fold_generation: u64,
    /// Where the text can fold, for the text it was found in (its edit count). Found when first
    /// asked for after a change, never per frame.
    regions: Option<(u64, Vec<fold::Region>)>,
    /// The pointer is over the numbers: the fold marks show.
    gutter_hover: bool,
    /// The minimap at the right, as Monaco's (on unless a holder says otherwise; drawn only
    /// where the pane is wide enough to spare it).
    pub minimap: bool,
    /// The pointer is over the minimap: its slider shows.
    minimap_hover: bool,
    /// The slider is being dragged, held this far below its top.
    minimap_drag: Option<Pixels>,
    /// The minimap's blocks for the rows it last drew, and what they were drawn from: the text's
    /// edit count, the folds, the wrap width, the rows. Built again when any of these changes.
    minimap_blocks: Option<(MinimapKey, std::rc::Rc<Vec<Block>>)>,
    /// The rows the last frame laid out: the ones on screen, never the whole text.
    drawn: Range<usize>,
}

impl EventEmitter<EditorEvent> for Editor {}

/// A line as it is drawn: tabs as four spaces, cut at the limit.
fn display(line: &str) -> String {
    let line = if line.len() > LINE_LIMIT {
        let mut end = LINE_LIMIT;
        while !line.is_char_boundary(end) {
            end -= 1;
        }
        &line[..end]
    } else {
        line
    };
    if line.contains('\t') {
        line.replace('\t', TAB)
    } else {
        line.to_string()
    }
}

/// A place in a line, in the line as drawn.
fn shown(line: &str, index: usize) -> usize {
    let index = index.min(line.len()).min(LINE_LIMIT);
    index + line.as_bytes()[..index].iter().filter(|byte| **byte == b'\t').count() * (TAB.len() - 1)
}

/// The other way: a place in the drawn line, back in the line.
fn unshown(line: &str, index: usize) -> usize {
    let mut drawn = 0;
    for (at, ch) in line.char_indices() {
        let width = if ch == '\t' { TAB.len() } else { ch.len_utf8() };
        if drawn + width > index {
            // Past the middle of a tab is after it.
            return if ch == '\t' && index - drawn > TAB.len() / 2 { at + 1 } else { at };
        }
        drawn += width;
    }
    line.len()
}

fn shape(window: &mut Window, font: &Font, font_size: Pixels, text: String, color: Hsla, underlined: Option<Range<usize>>) -> ShapedLine {
    let run = TextRun { len: text.len(), font: font.clone(), color, background_color: None, underline: None, strikethrough: None };
    let runs: Vec<TextRun> = match underlined.filter(|range| range.end <= text.len() && !range.is_empty()) {
        Some(range) => vec![
            TextRun { len: range.start, ..run.clone() },
            TextRun {
                len: range.end - range.start,
                underline: Some(UnderlineStyle { color: Some(color), thickness: px(1.0), wavy: false }),
                ..run.clone()
            },
            TextRun { len: text.len() - range.end, ..run },
        ]
        .into_iter()
        .filter(|run| run.len > 0)
        .collect(),
        None => vec![run],
    };
    window.text_system().shape_line(SharedString::from(text), font_size, &runs, None)
}

impl Editor {
    pub fn new(text: &str, cx: &mut Context<Self>) -> Editor {
        Editor {
            focus: cx.focus_handle(),
            buffer: Buffer::new(text),
            read_only: false,
            colors: Colors {
                ground: gpui::black(),
                numbers: gpui::hsla(0.0, 0.0, 0.5, 0.6),
                caret: gpui::blue(),
                selection: gpui::hsla(0.6, 0.8, 0.5, 0.3),
                current_line: gpui::hsla(0.0, 0.0, 0.5, 0.06),
                syntax: [gpui::black(); KINDS],
                found: gpui::hsla(0.13, 0.9, 0.5, 0.3),
                bar: gpui::black(),
                text: gpui::white(),
                quiet: gpui::hsla(0.0, 0.0, 0.5, 0.8),
                line: gpui::hsla(0.0, 0.0, 0.5, 0.2),
            },
            scroll: Point::default(),
            reveal: false,
            selecting: false,
            marked: None,
            widest: px(0.0),
            metrics: None,
            language: None,
            states: Vec::new(),
            finding: None,
            going: None,
            wrap: false,
            layout: None,
            goal: None,
            folds: Default::default(),
            fold_generation: 0,
            regions: None,
            gutter_hover: false,
            minimap: true,
            minimap_hover: false,
            minimap_drag: None,
            minimap_blocks: None,
            drawn: 0..0,
        }
    }

    // MARK: Finding

    /// The words in the find bar, and what the bar says about them; `None` while it is shut.
    pub fn finding(&self) -> Option<(&str, String)> {
        let finding = self.finding.as_ref()?;
        let current = finding.current(&self.buffer.selection());
        Some((&finding.query, baboon_core::find::summary(current, finding.places.len(), &finding.query)))
    }

    /// Looks the places up again when the text has changed under them.
    fn refresh_places(&mut self) {
        let Some(finding) = self.finding.as_mut() else { return };
        if finding.edits != self.buffer.edits {
            finding.places = baboon_core::find::matches(self.buffer.text(), &finding.query, baboon_core::find::LIMIT);
            finding.edits = self.buffer.edits;
        }
    }

    /// ⌘F: the bar opens with what is selected in it (when that is words on one line), or
    /// the bar already open takes the keys again.
    fn find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        let selected = Some(self.buffer.selected_text()).filter(|text| !text.is_empty() && !text.contains('\n') && text.len() <= 200);
        let selected = selected.map(str::to_string);
        if self.finding.is_none() {
            let input = cx.new(|cx| TextInput::new("Find", cx));
            cx.subscribe_in(&input, window, |editor: &mut Editor, _, event: &InputEvent, window, cx| match event {
                InputEvent::Changed(query) => editor.look_for(query, cx),
                InputEvent::Submitted(_) => editor.step(true, cx),
                InputEvent::Cancelled => editor.close_find(window, cx),
            })
            .detach();
            self.finding = Some(Finding {
                input,
                query: String::new(),
                places: Vec::new(),
                edits: self.buffer.edits,
                replace: None,
                replacement: String::new(),
            });
        }
        let Some(finding) = self.finding.as_ref() else { return };
        let input = finding.input.clone();
        if let Some(selected) = selected {
            input.update(cx, |input, cx| input.set_text(&selected, cx));
            self.look_for(&selected, cx);
        }
        input.update(cx, |input, cx| {
            window.focus(&input.focus_handle(cx), cx);
            input.select_everything(window, cx);
        });
        cx.notify();
    }

    /// The words changed: the places are found again and the nearest one from the caret on is
    /// selected, so typing a longer word keeps the place it is at.
    fn look_for(&mut self, query: &str, cx: &mut Context<Self>) {
        let Some(finding) = self.finding.as_mut() else { return };
        finding.query = query.to_string();
        finding.places = baboon_core::find::matches(self.buffer.text(), query, baboon_core::find::LIMIT);
        finding.edits = self.buffer.edits;
        let from = self.buffer.selection().start;
        if let Some(index) = baboon_core::find::next_from(&finding.places, from) {
            let place = finding.places[index].clone();
            self.buffer.select(place);
            self.reveal = true;
        }
        cx.notify();
    }

    /// To the next place, or the one before; round the end of the text and on.
    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.refresh_places();
        let Some(finding) = self.finding.as_ref() else { return };
        let selection = self.buffer.selection();
        let index = if forward {
            // From a place that is selected, on past it; from a bare caret, the one at it counts.
            let from = if finding.current(&selection).is_some() { selection.end } else { selection.start };
            baboon_core::find::next_from(&finding.places, from)
        } else {
            baboon_core::find::previous_from(&finding.places, selection.start)
        };
        if let Some(index) = index {
            let place = finding.places[index].clone();
            self.buffer.select(place);
            self.reveal = true;
            cx.notify();
        }
    }

    /// ⌥⌘F: the find bar with a second field under it. A text that cannot be edited only finds.
    fn replace(&mut self, _: &Replace, window: &mut Window, cx: &mut Context<Self>) {
        self.find(&Find, window, cx);
        if self.read_only {
            return;
        }
        let Some(finding) = self.finding.as_mut() else { return };
        if finding.replace.is_none() {
            let input = cx.new(|cx| TextInput::new("Replace", cx));
            cx.subscribe_in(&input, window, |editor: &mut Editor, _, event: &InputEvent, window, cx| match event {
                InputEvent::Changed(text) => {
                    if let Some(finding) = editor.finding.as_mut() {
                        finding.replacement = text.clone();
                    }
                }
                InputEvent::Submitted(_) => editor.replace_one(window, cx),
                InputEvent::Cancelled => editor.close_find(window, cx),
            })
            .detach();
            finding.replace = Some(input);
        }
        cx.notify();
    }

    /// Replaces the place that is selected and goes on to the next; with none selected, goes
    /// to the next, so the first Return shows what the second will change.
    pub fn replace_one(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_places();
        let Some(finding) = self.finding.as_ref() else { return };
        let selection = self.buffer.selection();
        if finding.current(&selection).is_some() {
            let with = finding.replacement.clone();
            self.edit(window, cx, |buffer| buffer.replace(selection, &with, false));
        }
        self.step(true, cx);
    }

    /// Replaces every place, as one change that one ⌘Z takes back.
    pub fn replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_places();
        let Some(finding) = self.finding.as_ref() else { return };
        let Some((range, after)) = baboon_core::find::replaced(self.buffer.text(), &finding.places, &finding.replacement) else { return };
        self.edit(window, cx, |buffer| buffer.replace(range, &after, false));
        self.refresh_places();
    }

    /// What the replace field holds, for the outside to set (a test, a command).
    pub fn set_replacement(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(finding) = self.finding.as_mut() else { return };
        finding.replacement = text.to_string();
        if let Some(input) = finding.replace.clone() {
            input.update(cx, |input, cx| input.set_text(text, cx));
        }
    }

    fn replace_all_asked(&mut self, _: &ReplaceAll, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_all(window, cx);
    }

    /// The replace field's focus, while the field is showing.
    pub fn replace_focus(&self, cx: &App) -> Option<gpui::FocusHandle> {
        Some(self.finding.as_ref()?.replace.as_ref()?.focus_handle(cx))
    }

    /// Whether the replace field is showing.
    pub fn replacing(&self) -> bool {
        self.finding.as_ref().is_some_and(|finding| finding.replace.is_some())
    }

    // MARK: Go to line

    /// ⌃G: a field for a line, or `line:column`; Return goes there, Escape gives up.
    fn go_to_line_asked(&mut self, _: &GoToLine, window: &mut Window, cx: &mut Context<Self>) {
        let input = match self.going.clone() {
            Some(input) => input,
            None => {
                let lines = self.buffer.line_count();
                let input = cx.new(|cx| TextInput::new(format!("Line, or line:column — 1 to {lines}"), cx));
                cx.subscribe_in(&input, window, |editor: &mut Editor, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Changed(_) => {}
                    InputEvent::Submitted(typed) => {
                        if let Some((line, column)) = baboon_core::find::line_and_column(typed) {
                            editor.go_to(line, column, cx);
                        }
                        editor.close_going(window, cx);
                    }
                    InputEvent::Cancelled => editor.close_going(window, cx),
                })
                .detach();
                self.going = Some(input.clone());
                input
            }
        };
        input.update(cx, |input, cx| {
            window.focus(&input.focus_handle(cx), cx);
            input.select_everything(window, cx);
        });
        cx.notify();
    }

    fn close_going(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.going = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Whether the Go to Line field is showing.
    pub fn going(&self) -> bool {
        self.going.is_some()
    }

    /// Puts the caret at a line and a column of it, both counted from one; past the end of
    /// either is the end.
    pub fn go_to(&mut self, line: usize, column: Option<usize>, cx: &mut Context<Self>) {
        let line = line.saturating_sub(1).min(self.buffer.line_count() - 1);
        let text = self.buffer.line(line);
        let within = column.map_or(0, |column| text.char_indices().nth(column - 1).map_or(text.len(), |(index, _)| index));
        self.buffer.move_to(self.buffer.line_start(line) + within, false);
        self.reveal = true;
        cx.notify();
    }

    /// The caret's place, as a byte of the text.
    pub fn caret(&self) -> usize {
        self.buffer.selection().end
    }

    fn going_bar(&self) -> Option<gpui::Div> {
        let input = self.going.clone()?;
        let colors = self.colors;
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(8.0))
                .w_full()
                .h(pt(32.0))
                .px(pt(10.0))
                .bg(colors.bar)
                .border_b_1()
                .border_color(colors.line)
                .text_color(colors.text)
                .child(div().flex_none().text_color(colors.quiet).child("Go to"))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .w(pt(280.0))
                        .h(pt(22.0))
                        .px(pt(7.0))
                        .rounded(pt(5.0))
                        .border_1()
                        .border_color(colors.line)
                        .child(input),
                ),
        )
    }

    fn find_next(&mut self, _: &FindNext, _: &mut Window, cx: &mut Context<Self>) {
        self.step(true, cx);
    }

    fn find_previous(&mut self, _: &FindPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.step(false, cx);
    }

    /// Escape, or the bar's cross: the bar goes and the keys are the text's again, the place
    /// that was found still selected.
    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finding = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn find_bar(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let finding = self.finding.as_ref()?;
        let colors = self.colors;
        let said = self.finding().map(|(_, said)| said).unwrap_or_default();
        let nothing = finding.places.is_empty() && !finding.query.is_empty();
        let button = |id: &'static str, glyph: &'static str| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(pt(22.0))
                .rounded(pt(5.0))
                .cursor_pointer()
                .hover(move |style| style.bg(colors.line))
                .child(crate::icons::icon(glyph).size(pt(13.0)).text_color(colors.quiet))
        };
        let field = |input: Entity<TextInput>| {
            div()
                .flex()
                .items_center()
                .w(pt(280.0))
                .h(pt(22.0))
                .px(pt(7.0))
                .rounded(pt(5.0))
                .border_1()
                .border_color(colors.line)
                .child(input)
        };
        let word = |id: &'static str, title: SharedString| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .h(pt(22.0))
                .px(pt(8.0))
                .rounded(pt(5.0))
                .border_1()
                .border_color(colors.line)
                .cursor_pointer()
                .hover(move |style| style.bg(colors.line))
                .child(title)
        };
        // The second row: what to put in the place's stead, and the two ways to do it.
        let second = finding.replace.clone().map(|input| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(6.0))
                .w_full()
                .h(pt(30.0))
                .pb(pt(2.0))
                .child(crate::icons::icon("brush").size(pt(13.0)).text_color(colors.quiet))
                .child(field(input))
                .child(word("replace-one", "Replace".into()).on_click(cx.listener(|editor, _, window, cx| editor.replace_one(window, cx))))
                .child(
                    word("replace-all", baboon_core::say::said("All (⌥⌘↩)").into())
                        .on_click(cx.listener(|editor, _, window, cx| editor.replace_all(window, cx))),
                )
        });
        let first = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(6.0))
            .w_full()
            .h(pt(32.0))
            .child(crate::icons::icon("search").size(pt(13.0)).text_color(colors.quiet))
            .child(
                div()
                    .flex()
                    .items_center()
                    .w(pt(280.0))
                    .h(pt(22.0))
                    .px(pt(7.0))
                    .rounded(pt(5.0))
                    .border_1()
                    .border_color(colors.line)
                    .child(finding.input.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .min_w(pt(64.0))
                    .text_color(if nothing { colors.syntax[Kind::Tag as usize] } else { colors.quiet })
                    .child(said),
            )
            .child(button("find-previous", "chevron-up").on_click(cx.listener(|editor, _, _, cx| editor.step(false, cx))))
            .child(button("find-next", "chevron-down").on_click(cx.listener(|editor, _, _, cx| editor.step(true, cx))))
            .child(div().flex_1())
            .child(button("find-close", "x").on_click(cx.listener(|editor, _, window, cx| editor.close_find(window, cx))));
        Some(
            div()
                .key_context(FIND_CONTEXT)
                .on_action(cx.listener(Self::find))
                .on_action(cx.listener(Self::find_next))
                .on_action(cx.listener(Self::find_previous))
                .on_action(cx.listener(Self::replace))
                .on_action(cx.listener(Self::replace_all_asked))
                .flex()
                .flex_col()
                .flex_none()
                .w_full()
                .px(pt(10.0))
                .bg(colors.bar)
                .border_b_1()
                .border_color(colors.line)
                .text_color(colors.text)
                .child(first)
                .children(second),
        )
    }

    /// The state each of the lines `first..last` begins in. Lines above an edit keep what was
    /// read; from the edit down they are read again, and only as far as is asked.
    fn states_through(&mut self, last: usize) -> Option<(&'static Language, &[State])> {
        let language = self.language?;
        if let Some(from) = self.buffer.take_changed_from() {
            self.states.truncate(from + 1);
        }
        if self.states.is_empty() {
            self.states.push(State::Normal);
        }
        let last = last.min(self.buffer.line_count());
        while self.states.len() <= last {
            let row = self.states.len() - 1;
            let state = language.line(cut(self.buffer.line(row)), self.states[row]).1;
            self.states.push(state);
        }
        Some((language, &self.states))
    }

    pub fn text(&self) -> &str {
        self.buffer.text()
    }

    /// The rows the last frame laid out.
    pub fn drawn_rows(&self) -> Range<usize> {
        self.drawn.clone()
    }

    /// A file with a line too long to lay out is read here and edited elsewhere.
    pub fn too_wide(&self) -> bool {
        self.buffer.longest_line() > LINE_LIMIT
    }

    /// The file was read again: its text in place of what is here. Says nothing to the holder;
    /// the holder is the one that read it.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.buffer.text() == text {
            return;
        }
        self.buffer.reset(text);
        self.marked = None;
        self.widest = px(0.0);
        self.layout = None;
        cx.notify();
    }

    /// The line the cursor is on, counted from one.
    pub fn cursor_line(&self) -> usize {
        self.buffer.line_of(self.buffer.selection().end) + 1
    }

    /// Puts the caret on a line (counted from one) and brings it into view.
    pub fn go_to_line(&mut self, line: usize, cx: &mut Context<Self>) {
        let line = line.saturating_sub(1).min(self.buffer.line_count() - 1);
        self.buffer.move_to(self.buffer.line_start(line), false);
        self.reveal = true;
        cx.notify();
    }

    // MARK: Rows

    fn line_range(&self, line: usize) -> Range<usize> {
        self.buffer.line_start(line)..self.buffer.line_end(line)
    }

    /// The row layout, when the text wraps or has folds and the layout is of this text and
    /// these folds.
    fn laid_out(&self) -> Option<&wrap::Layout> {
        self.layout.as_ref().filter(|layout| layout.edits == self.buffer.edits && layout.folds == self.fold_generation)
    }

    /// Builds the row layout for this many columns, unless the one there is already it. With
    /// nothing wrapping and nothing folded, rows are lines and there is none.
    fn lay_out(&mut self, columns: usize) {
        self.open_folds_at_caret();
        let hidden = self.hidden();
        if !self.wrap && self.folds.is_empty() {
            self.layout = None;
            return;
        }
        let columns = self.wrap.then_some(columns);
        if self.laid_out().is_some_and(|layout| layout.columns == columns) {
            return;
        }
        let lines: Vec<(usize, usize)> =
            (0..self.buffer.line_count()).map(|line| (self.buffer.line_start(line), self.buffer.line_end(line))).collect();
        self.layout =
            Some(wrap::Layout::new(lines.into_iter(), self.buffer.text(), columns, &hidden, self.buffer.edits, self.fold_generation));
    }

    // MARK: The minimap

    /// The minimap's blocks for rows `first..last`: each row's runs of characters that are not
    /// space, cut where their colour changes, as far as the minimap's columns.
    fn minimap_blocks(&mut self, first: usize, last: usize) -> std::rc::Rc<Vec<Block>> {
        let key = (self.buffer.edits, self.fold_generation, self.laid_out().and_then(|layout| layout.columns), first, last);
        if let Some((kept, blocks)) = &self.minimap_blocks {
            if *kept == key {
                return blocks.clone();
            }
        }
        let rows: Vec<wrap::Row> = (first..last).map(|row| self.row(row)).collect();
        let (first_line, last_line) = match (rows.first(), rows.last()) {
            (Some(top), Some(bottom)) => (top.line, bottom.line + 1),
            _ => (0, 0),
        };
        let spans: Vec<Vec<Span>> = match self.states_through(last_line) {
            Some((language, states)) => {
                let states = states[first_line.min(states.len())..].to_vec();
                (first_line..last_line).zip(states).map(|(line, state)| language.line(cut(self.buffer.line(line)), state).0).collect()
            }
            None => Vec::new(),
        };
        let mut blocks = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            let text = &self.buffer.text()[row.range.clone()];
            let into = row.range.start - self.buffer.line_start(row.line);
            let spans = spans.get(row.line - first_line).map(|spans| spans_within(spans, into..into + text.len())).unwrap_or_default();
            let (mut column, mut run, mut next) = (0usize, None::<(usize, Option<Kind>)>, 0usize);
            let mut flush = |run: &mut Option<(usize, Option<Kind>)>, column: usize| {
                if let Some((start, kind)) = run.take() {
                    if column > start {
                        blocks.push(Block { row: index as u32, column: start as u16, columns: (column - start) as u16, kind });
                    }
                }
            };
            for (at, ch) in text.char_indices() {
                if column >= MINIMAP_COLUMNS {
                    break;
                }
                while next < spans.len() && spans[next].end <= at {
                    next += 1;
                }
                let kind = spans.get(next).filter(|span| span.start <= at).map(|span| span.kind);
                if ch.is_whitespace() {
                    flush(&mut run, column);
                } else if run.is_none_or(|(_, running)| running != kind) {
                    flush(&mut run, column);
                    run = Some((column, kind));
                }
                column += if ch == '\t' { TAB.len() } else { 1 };
            }
            flush(&mut run, column.min(MINIMAP_COLUMNS));
        }
        let blocks = std::rc::Rc::new(blocks);
        self.minimap_blocks = Some((key, blocks.clone()));
        blocks
    }

    // MARK: Folds

    /// Where the text can fold: by heading in Markdown, by indentation in everything else. A
    /// fold whose line no longer opens a region is let go.
    fn regions(&mut self) -> &[fold::Region] {
        if self.regions.as_ref().is_none_or(|(edits, _)| *edits != self.buffer.edits) {
            let lines = (0..self.buffer.line_count()).map(|line| self.buffer.line(line));
            let found = if self.language.is_some_and(|language| language.name == "Markdown") {
                fold::by_heading(lines)
            } else {
                fold::by_indent(lines)
            };
            let before = self.folds.len();
            self.folds.retain(|start| found.binary_search_by_key(start, |region| region.start).is_ok());
            if self.folds.len() != before {
                self.fold_generation += 1;
            }
            self.regions = Some((self.buffer.edits, found));
        }
        self.regions.as_ref().map_or(&[], |(_, regions)| regions)
    }

    /// The lines folded away.
    fn hidden(&mut self) -> Vec<Range<usize>> {
        if self.folds.is_empty() {
            return Vec::new();
        }
        let folds = self.folds.clone();
        self.regions().iter().filter(|region| folds.contains(&region.start)).map(|region| region.hidden.clone()).collect()
    }

    /// Whether a line opens a region, and whether that region is folded.
    pub fn fold_at(&mut self, line: usize) -> Option<bool> {
        let opens = self.regions().binary_search_by_key(&line, |region| region.start).is_ok();
        opens.then(|| self.folds.contains(&line))
    }

    /// Folds or unfolds the region a line opens; false when it opens none.
    pub fn toggle_fold(&mut self, line: usize) -> bool {
        if self.fold_at(line).is_none() {
            return false;
        }
        if !self.folds.remove(&line) {
            self.folds.insert(line);
            self.keep_caret_out_of(line);
        }
        self.fold_generation += 1;
        true
    }

    /// A fold never hides the caret: folding the region it is in leaves it on the fold's line.
    fn keep_caret_out_of(&mut self, start: usize) {
        let line = self.buffer.line_of(self.buffer.head);
        if self.regions().iter().any(|region| region.start == start && region.hidden.contains(&line)) {
            self.buffer.move_to(self.buffer.line_end(start), false);
        }
    }

    /// The caret went somewhere a fold hides (a find, a link's line, an arrow key): the folds
    /// hiding it open.
    fn open_folds_at_caret(&mut self) {
        if self.folds.is_empty() {
            return;
        }
        let line = self.buffer.line_of(self.buffer.head);
        let folds = self.folds.clone();
        let opening: Vec<usize> = self
            .regions()
            .iter()
            .filter(|region| folds.contains(&region.start) && region.hidden.contains(&line))
            .map(|region| region.start)
            .collect();
        if !opening.is_empty() {
            for start in opening {
                self.folds.remove(&start);
            }
            self.fold_generation += 1;
        }
    }

    /// The innermost region the caret's line opens or is inside, folded or not as asked.
    fn region_at_caret(&mut self, folded: bool) -> Option<usize> {
        let line = self.buffer.line_of(self.buffer.head);
        let folds = self.folds.clone();
        self.regions()
            .iter()
            .filter(|region| (region.start == line || region.hidden.contains(&line)) && folds.contains(&region.start) == folded)
            .map(|region| region.start)
            .max()
    }

    fn fold(&mut self, _: &Fold, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(start) = self.region_at_caret(false) {
            self.toggle_fold(start);
            self.moved(cx);
        }
    }

    fn unfold(&mut self, _: &Unfold, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(start) = self.region_at_caret(true) {
            self.toggle_fold(start);
            self.moved(cx);
        }
    }

    fn fold_all(&mut self, _: &FoldAll, _: &mut Window, cx: &mut Context<Self>) {
        let starts: Vec<usize> = self.regions().iter().map(|region| region.start).collect();
        if starts.is_empty() {
            return;
        }
        self.folds.extend(starts);
        // The caret is left on the line of the outermost fold over it.
        let line = self.buffer.line_of(self.buffer.head);
        if let Some(outer) = self.regions().iter().find(|region| region.hidden.contains(&line)).map(|region| region.start) {
            self.buffer.move_to(self.buffer.line_end(outer), false);
        }
        self.fold_generation += 1;
        self.moved(cx);
    }

    fn unfold_all(&mut self, _: &UnfoldAll, _: &mut Window, cx: &mut Context<Self>) {
        if !self.folds.is_empty() {
            self.folds.clear();
            self.fold_generation += 1;
            self.moved(cx);
        }
    }

    /// How many rows the text takes on screen.
    fn row_count(&self) -> usize {
        self.laid_out().map_or(self.buffer.line_count(), wrap::Layout::rows)
    }

    /// A row on screen: a line, or a part of one when the text wraps.
    fn row(&self, row: usize) -> wrap::Row {
        match self.laid_out() {
            Some(layout) => layout.row(row, |line| self.line_range(line)),
            None => wrap::Row { line: row, range: self.line_range(row), first: true, last: true },
        }
    }

    /// The row the caret at `offset` is drawn on.
    fn row_of(&self, offset: usize) -> usize {
        let line = self.buffer.line_of(offset);
        self.laid_out().map_or(line, |layout| layout.row_of(line, offset - self.buffer.line_start(line)))
    }

    /// Up or down by rows on screen: by lines, or through a wrapped line's rows one at a time,
    /// keeping to the column the run began in.
    fn vertical(&mut self, rows: isize, extend: bool) {
        if self.laid_out().is_none() {
            self.buffer.vertical(rows, extend);
            return;
        }
        let head = self.buffer.head;
        let current = self.row_of(head);
        let here = self.row(current);
        let column = match self.goal {
            Some((at, column)) if at == head => column,
            _ => self.buffer.text()[here.range.start..head].chars().count(),
        };
        let target = current as isize + rows;
        let to = if target < 0 {
            0
        } else if target as usize >= self.row_count() {
            self.buffer.text().len()
        } else {
            let row = self.row(target as usize);
            let text = &self.buffer.text()[row.range.clone()];
            let mut at = text.char_indices().nth(column).map_or(text.len(), |(at, _)| at);
            // The end of a row that goes on is drawn at the start of the next: stop short of it.
            if !row.last && at == text.len() {
                at = text.char_indices().last().map_or(0, |(at, _)| at);
            }
            row.range.start + at
        };
        self.buffer.move_to(to, extend);
        self.goal = Some((self.buffer.head, column));
    }

    fn moved(&mut self, cx: &mut Context<Self>) {
        self.reveal = true;
        cx.notify();
    }

    fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        self.reveal = true;
        window.notify_text_input_changed(&self.focus);
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    /// Runs a change, unless the text is read-only.
    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>, change: impl FnOnce(&mut Buffer)) {
        if self.read_only {
            return;
        }
        let before = self.buffer.text().len();
        let undo = self.buffer.can_undo();
        let (lines, at) = (self.buffer.line_count(), self.buffer.line_of(self.buffer.selection().start));
        change(&mut self.buffer);
        // Folds below the change move with their lines; one whose line was taken out goes.
        let moved = self.buffer.line_count() as isize - lines as isize;
        if moved != 0 && !self.folds.is_empty() {
            self.folds = self
                .folds
                .iter()
                .filter_map(|start| {
                    if *start <= at {
                        return Some(*start);
                    }
                    let to = *start as isize + moved;
                    (to > at as isize).then_some(to as usize)
                })
                .collect();
            self.fold_generation += 1;
        }
        // Every change either moves the length or leaves a step to take back.
        if self.buffer.text().len() != before || self.buffer.can_undo() || undo {
            self.changed(window, cx);
        }
    }

    // MARK: Keys

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.left(false);
        self.moved(cx);
    }
    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.right(false);
        self.moved(cx);
    }
    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.left(true);
        self.moved(cx);
    }
    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.right(true);
        self.moved(cx);
    }
    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-1, false);
        self.moved(cx);
    }
    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(1, false);
        self.moved(cx);
    }
    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-1, true);
        self.moved(cx);
    }
    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(1, true);
        self.moved(cx);
    }
    fn page(&self) -> isize {
        self.metrics.as_ref().map_or(20, |metrics| ((metrics.bounds.size.height / metrics.line_height) as isize - 1).max(1))
    }
    fn page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-self.page(), false);
        self.moved(cx);
    }
    fn page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(self.page(), false);
        self.moved(cx);
    }
    fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.word_left(false);
        self.moved(cx);
    }
    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.word_right(false);
        self.moved(cx);
    }
    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.word_left(true);
        self.moved(cx);
    }
    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.word_right(true);
        self.moved(cx);
    }
    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.home(false);
        self.moved(cx);
    }
    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.end(false);
        self.moved(cx);
    }
    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.home(true);
        self.moved(cx);
    }
    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.end(true);
        self.moved(cx);
    }
    fn document_start(&mut self, _: &DocumentStart, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.document_start(false);
        self.moved(cx);
    }
    fn document_end(&mut self, _: &DocumentEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.document_end(false);
        self.moved(cx);
    }
    fn select_document_start(&mut self, _: &SelectDocumentStart, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.document_start(true);
        self.moved(cx);
    }
    fn select_document_end(&mut self, _: &SelectDocumentEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.document_end(true);
        self.moved(cx);
    }
    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.select_all();
        cx.notify();
    }
    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(window, cx, Buffer::backspace);
    }
    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(window, cx, Buffer::delete);
    }
    fn delete_word_left(&mut self, _: &DeleteWordLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(window, cx, Buffer::delete_word_left);
    }
    fn delete_to_start(&mut self, _: &DeleteToStart, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(window, cx, Buffer::delete_to_line_start);
    }
    fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(window, cx, Buffer::newline);
    }
    fn indent(&mut self, _: &Indent, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(window, cx, Buffer::tab);
    }
    fn outdent(&mut self, _: &Outdent, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(window, cx, Buffer::outdent);
    }
    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if !self.read_only && self.buffer.undo() {
            self.changed(window, cx);
        }
    }
    fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        if !self.read_only && self.buffer.redo() {
            self.changed(window, cx);
        }
    }
    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.has_selection() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.buffer.selected_text().to_string()));
        }
    }
    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.has_selection() && !self.read_only {
            cx.write_to_clipboard(ClipboardItem::new_string(self.buffer.selected_text().to_string()));
            self.edit(window, cx, |buffer| buffer.replace(buffer.selection(), "", false));
        }
    }
    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            // A paste keeps its lines; the file's own line ending is `\n` here.
            let text = text.replace("\r\n", "\n");
            self.edit(window, cx, |buffer| buffer.replace(buffer.selection(), &text, false));
        }
    }

    // MARK: The mouse

    /// The place in the text under a point of the window.
    fn offset_at(&self, position: Point<Pixels>, window: &mut Window) -> usize {
        let Some(metrics) = self.metrics.clone() else { return self.buffer.head };
        let row = ((position.y - metrics.bounds.top() + self.scroll.y) / metrics.line_height).floor();
        if row < 0.0 {
            return 0;
        }
        let row = row as usize;
        if row >= self.row_count() {
            return self.buffer.text().len();
        }
        let row = self.row(row);
        let text = &self.buffer.text()[row.range.clone()];
        let x = position.x - metrics.bounds.left() - metrics.gutter + self.scroll.x;
        let shaped = shape(window, &metrics.font, metrics.font_size, display(text), gpui::black(), None);
        let at = unshown(text, shaped.closest_index_for_x(x.max(px(0.0))));
        // Past the end of a row that goes on is its last character, not the next row's start.
        let at = if !row.last && at == text.len() { text.char_indices().last().map_or(0, |(at, _)| at) } else { at };
        row.range.start + at
    }

    /// How far the text is scrolled down, and where the minimap is drawn (its left edge, the
    /// window's top of it, its height, and the middle of its slider), as of the last frame: for
    /// a test to press it.
    pub fn minimap_place(&self) -> (Pixels, Option<(Pixels, Pixels, Pixels, Pixels)>) {
        let minimap = self.metrics.as_ref().and_then(|metrics| {
            metrics.minimap.as_ref().map(|minimap| {
                let slider = metrics.bounds.top() + minimap.slider_top + minimap.slider_height / 2.0;
                (minimap.left, metrics.bounds.top(), metrics.bounds.size.height, slider)
            })
        });
        (self.scroll.y, minimap)
    }

    /// Where the reader is in the file, to be given back to the next editor of it.
    pub fn view_state(&self) -> ViewState {
        ViewState { scroll: self.scroll, anchor: self.buffer.anchor, head: self.buffer.head, folds: self.folds.clone() }
    }

    /// Puts the reader back where a view state says: what does not fit the text as it is now
    /// (a place past its end, a fold on a line that opens nothing) is let go.
    pub fn restore(&mut self, state: &ViewState, cx: &mut Context<Self>) {
        self.buffer.move_to(state.anchor, false);
        self.buffer.move_to(state.head, true);
        self.folds = state.folds.clone();
        self.fold_generation += 1;
        // Clamped to the text when the next frame is laid out.
        self.scroll = state.scroll;
        cx.notify();
    }

    /// Where the fold mark beside a line is drawn, in the window, as of the last frame: for a
    /// test to press it, and nothing else.
    pub fn mark_center(&self, line: usize) -> Option<Point<Pixels>> {
        let metrics = self.metrics.as_ref()?;
        let row = self.row_of(self.buffer.line_start(line));
        let y = metrics.bounds.top() + metrics.line_height * (row as f32 + 0.5) - self.scroll.y;
        Some(point(metrics.bounds.left() + metrics.gutter - metrics.advance * 1.45, y))
    }

    /// The row a fold mark is beside, when a point is on the marks' column.
    fn mark_at(&self, position: Point<Pixels>) -> Option<usize> {
        let metrics = self.metrics.as_ref()?;
        let x = position.x - metrics.bounds.left();
        if x < metrics.gutter - metrics.advance * 2.4 || x > metrics.gutter - metrics.advance * 0.4 {
            return None;
        }
        let row = ((position.y - metrics.bounds.top() + self.scroll.y) / metrics.line_height).floor();
        (row >= 0.0 && (row as usize) < self.row_count()).then_some(row as usize)
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A press on the minimap: on the slider it takes hold of it; elsewhere the text goes to
        // the rows pressed, centred, and the slider is held from its middle.
        if let Some((metrics, minimap)) = self.metrics.as_ref().and_then(|metrics| Some((metrics, metrics.minimap.as_ref()?))) {
            if event.position.x >= minimap.left && metrics.bounds.contains(&event.position) {
                let y = event.position.y - metrics.bounds.top();
                let grab = if y >= minimap.slider_top && y <= minimap.slider_top + minimap.slider_height {
                    y - minimap.slider_top
                } else {
                    let row = minimap.first as f32 + f32::from(y) / MINIMAP_ROW;
                    self.scroll.y = (metrics.line_height * row - metrics.bounds.size.height / 2.0).max(px(0.0));
                    minimap.slider_height / 2.0
                };
                self.minimap_drag = Some(grab);
                cx.notify();
                return;
            }
        }
        // A press on a fold mark folds or unfolds, and puts nothing in the text.
        if let Some(row) = self.mark_at(event.position).map(|row| self.row(row)).filter(|row| row.first) {
            if self.toggle_fold(row.line) {
                cx.notify();
                return;
            }
        }
        self.selecting = true;
        window.focus(&self.focus, cx);
        let offset = self.offset_at(event.position, window);
        match event.click_count {
            2 => self.buffer.select(self.buffer.word_at(offset)),
            count if count >= 3 => self.buffer.select(self.buffer.line_range(offset)),
            _ => self.buffer.move_to(offset, event.modifiers.shift),
        }
        cx.notify();
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.selecting = false;
        if self.minimap_drag.take().is_some() {
            cx.notify();
        }
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let over = self
            .metrics
            .as_ref()
            .is_some_and(|metrics| metrics.bounds.contains(&event.position) && event.position.x < metrics.bounds.left() + metrics.gutter);
        if over != self.gutter_hover {
            self.gutter_hover = over;
            cx.notify();
        }
        let on_minimap = self.metrics.as_ref().is_some_and(|metrics| {
            metrics.bounds.contains(&event.position) && metrics.minimap.as_ref().is_some_and(|minimap| event.position.x >= minimap.left)
        });
        if on_minimap != self.minimap_hover {
            self.minimap_hover = on_minimap;
            cx.notify();
        }
        // The slider dragged: the text follows it.
        if let (Some(grab), Some(metrics)) = (self.minimap_drag, self.metrics.as_ref()) {
            if event.pressed_button == Some(MouseButton::Left) {
                if let Some(minimap) = metrics.minimap.as_ref() {
                    let top = event.position.y - metrics.bounds.top() - grab;
                    self.scroll.y = px((f32::from(top) / minimap.per_scroll).max(0.0));
                    cx.notify();
                }
                return;
            }
            self.minimap_drag = None;
        }
        if self.selecting && event.pressed_button == Some(MouseButton::Left) {
            let offset = self.offset_at(event.position, window);
            if offset != self.buffer.head {
                self.buffer.move_to(offset, true);
                self.moved(cx);
            }
        }
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let line_height = self.metrics.as_ref().map_or(px(ROW), |metrics| metrics.line_height);
        let delta = event.delta.pixel_delta(line_height);
        // Clamped to the text when the next frame is laid out.
        self.scroll = point((self.scroll.x - delta.x).max(px(0.0)), (self.scroll.y - delta.y).max(px(0.0)));
        cx.notify();
        cx.stop_propagation();
    }

    // MARK: Input methods
    //
    // The system asks for text by UTF-16 offsets into "the document". Counting those through a
    // whole file on every keystroke would cost the file's length each time, so the document it
    // is shown is one line: the line the caret (or what is being composed) is on.

    fn window_line(&self) -> Range<usize> {
        let at = self.marked.as_ref().map_or(self.buffer.selection().start, |marked| marked.start);
        let line = self.buffer.line_of(at);
        self.buffer.line_start(line)..self.buffer.line_end(line)
    }

    fn to_utf16(&self, offset: usize) -> usize {
        let line = self.window_line();
        let offset = offset.clamp(line.start, line.end);
        self.buffer.text()[line.start..offset].encode_utf16().count()
    }

    fn at_utf16(&self, offset: usize) -> usize {
        let line = self.window_line();
        let mut units = 0;
        for (at, ch) in self.buffer.text()[line.clone()].char_indices() {
            if units >= offset {
                return line.start + at;
            }
            units += ch.len_utf16();
        }
        line.end
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.at_utf16(range.start)..self.at_utf16(range.end)
    }
}

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual.replace(self.to_utf16(range.start)..self.to_utf16(range.end));
        Some(self.buffer.text()[range].to_string())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let selection = self.buffer.selection();
        Some(UTF16Selection {
            range: self.to_utf16(selection.start)..self.to_utf16(selection.end),
            reversed: self.buffer.head < self.buffer.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|range| self.to_utf16(range.start)..self.to_utf16(range.end))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(&mut self, range_utf16: Option<Range<usize>>, new_text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        // No range is the ordinary case: what was typed goes over the selection, whole.
        let range =
            range_utf16.as_ref().map(|range| self.range_from_utf16(range)).or(self.marked.clone()).unwrap_or(self.buffer.selection());
        if range.is_empty() && new_text.is_empty() {
            return;
        }
        let typed = range.is_empty() && self.marked.is_none() && !new_text.contains('\n');
        self.buffer.replace(range, new_text, typed);
        self.changed(window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let range =
            range_utf16.as_ref().map(|range| self.range_from_utf16(range)).or(self.marked.clone()).unwrap_or(self.buffer.selection());
        let start = range.start;
        self.buffer.replace(range, new_text, false);
        self.changed(window, cx);
        self.marked = (!new_text.is_empty()).then(|| start..start + new_text.len());
        if let Some(selected) = new_selected {
            let units = self.to_utf16(start);
            let selected = self.range_from_utf16(&(units + selected.start..units + selected.end));
            self.buffer.select(selected.start.min(start + new_text.len())..selected.end.min(start + new_text.len()));
        }
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let metrics = self.metrics.clone()?;
        let range = self.range_from_utf16(&range_utf16);
        let row = self.buffer.line_of(range.start);
        let (line, start) = (self.buffer.line(row), self.buffer.line_start(row));
        let shaped = shape(window, &metrics.font, metrics.font_size, display(line), gpui::black(), None);
        let left = metrics.bounds.left() + metrics.gutter - self.scroll.x;
        let top = metrics.bounds.top() + metrics.line_height * row as f32 - self.scroll.y;
        Some(Bounds::from_corners(
            point(left + shaped.x_for_index(shown(line, range.start - start)), top),
            point(left + shaped.x_for_index(shown(line, range.end.saturating_sub(start))), top + metrics.line_height),
        ))
    }

    fn character_index_for_point(&mut self, point: Point<Pixels>, window: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.to_utf16(self.offset_at(point, window)))
    }
}

// MARK: Drawing

struct EditorElement {
    editor: Entity<Editor>,
}

struct Frame {
    lines: Vec<(Point<Pixels>, ShapedLine)>,
    numbers: Vec<(Point<Pixels>, ShapedLine)>,
    backgrounds: Vec<PaintQuad>,
    gutter: PaintQuad,
    caret: Option<PaintQuad>,
    line_height: Pixels,
    /// The fold marks beside the numbers, and whether each is folded.
    marks: Vec<(Bounds<Pixels>, bool)>,
    mark_color: Hsla,
    /// The ⋯ after a folded line.
    ellipses: Vec<(Point<Pixels>, ShapedLine)>,
    /// The minimap's ground, blocks and slider, drawn over the text's right edge.
    minimap: Vec<PaintQuad>,
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = Frame;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Frame {
        let style = window.text_style();
        let (font, font_size, color) = (style.font(), style.font_size.to_pixels(window.rem_size()), style.color);
        let line_height = pt(ROW).to_pixels(window.rem_size());
        let advance = shape(window, &font, font_size, "0".into(), color, None).width;

        let lines = self.editor.read(cx).buffer.line_count();
        let digits = lines.to_string().len().max(3) as f32;
        let gutter = advance * (digits + 3.5);
        let (width, height) = ((bounds.size.width - gutter).max(advance), bounds.size.height);
        // The minimap takes its strip from the text's width, where there is width to spare.
        let show_minimap = self.editor.read(cx).minimap && width > px(MINIMAP_WIDTH + MINIMAP_LEAST_TEXT);
        let width = if show_minimap { width - px(MINIMAP_WIDTH) } else { width };
        // Wrapped, a row holds as many columns as the text's width, less a little air at the edge.
        let columns = ((width - advance * 2.0) / advance).floor().max(8.0) as usize;

        // The caret's row is shaped first: where it is decides how far the text is scrolled.
        let (count, caret_row, caret_text, caret_index, colors, wrapping) = self.editor.update(cx, |editor, _| {
            editor.lay_out(columns);
            let caret_row = editor.row_of(editor.buffer.head);
            let row = editor.row(caret_row);
            let text = editor.buffer.text()[row.range.clone()].to_string();
            (editor.row_count(), caret_row, text, editor.buffer.head - row.range.start, editor.colors, editor.wrap)
        });
        let caret_x = shape(window, &font, font_size, display(&caret_text), color, None).x_for_index(shown(&caret_text, caret_index));
        let scroll = self.editor.update(cx, |editor, _| {
            if std::mem::take(&mut editor.reveal) {
                let top = line_height * caret_row as f32;
                if top < editor.scroll.y {
                    editor.scroll.y = top;
                } else if top + line_height > editor.scroll.y + height {
                    editor.scroll.y = top + line_height - height;
                }
                // Wrapped, nothing is off to the side.
                if !wrapping && caret_x < editor.scroll.x {
                    editor.scroll.x = (caret_x - advance * 4.0).max(px(0.0));
                } else if !wrapping && caret_x > editor.scroll.x + width - advance * 2.0 {
                    editor.scroll.x = caret_x - width + advance * 6.0;
                }
            }
            if wrapping {
                editor.scroll.x = px(0.0);
            }
            // Never past the last row, less a few so the end of a file has air under it.
            let most = (line_height * (count as f32 + 3.0) - height).max(px(0.0));
            editor.scroll.y = editor.scroll.y.clamp(px(0.0), most);
            editor.scroll
        });

        let first = (scroll.y / line_height).floor() as usize;
        let last = (first + (height / line_height).ceil() as usize + 1).min(count);
        self.editor.update(cx, |editor, _| editor.drawn = first..last);

        // The minimap: the rows around the ones on screen, at two pixels a row. When the whole
        // text does not fit in it, it scrolls too, in step with the text, so its first row is to
        // its last as the text's scroll is to its furthest.
        let mut minimap_metrics = None;
        let mut minimap_frame = None;
        if show_minimap {
            let left = bounds.right() - px(MINIMAP_WIDTH);
            let shown = (height / px(MINIMAP_ROW)).floor().max(1.0) as usize;
            let most = (line_height * (count as f32 + 3.0) - height).max(px(0.0));
            let over = count.saturating_sub(shown) as f32;
            let ratio = if most > px(0.0) { scroll.y / most } else { 0.0 };
            let first_row = (over * ratio).round() as usize;
            let last_row = (first_row + shown).min(count);
            let row_pixels = MINIMAP_ROW / f32::from(line_height);
            let per_scroll = if most > px(0.0) { row_pixels - over * MINIMAP_ROW / f32::from(most) } else { row_pixels };
            let slider_top = px(f32::from(scroll.y) * row_pixels - first_row as f32 * MINIMAP_ROW);
            let slider_height = px(f32::from(height) * row_pixels);
            let (blocks, hover, dragging) = self
                .editor
                .update(cx, |editor, _| (editor.minimap_blocks(first_row, last_row), editor.minimap_hover, editor.minimap_drag.is_some()));
            let mut quads = Vec::with_capacity(blocks.len() + 2);
            quads.push(fill(Bounds::new(point(left, bounds.top()), size(px(MINIMAP_WIDTH), height)), colors.ground));
            for block in blocks.iter() {
                let tint = block.kind.map_or(color, |kind| colors.syntax[kind as usize]);
                quads.push(fill(
                    Bounds::new(
                        point(left + px(block.column as f32 * MINIMAP_COLUMN), bounds.top() + px(block.row as f32 * MINIMAP_ROW)),
                        size(px(block.columns as f32 * MINIMAP_COLUMN), px(MINIMAP_ROW)),
                    ),
                    tint.opacity(0.6),
                ));
            }
            // The slider over the rows on screen: shown while the pointer is over the minimap.
            if hover || dragging {
                quads.push(fill(
                    Bounds::new(point(left, bounds.top() + slider_top), size(px(MINIMAP_WIDTH), slider_height)),
                    colors.numbers.opacity(if dragging { 0.3 } else { 0.18 }),
                ));
            }
            minimap_frame = Some(quads);
            minimap_metrics =
                Some(MinimapMetrics { left, first: first_row, per_scroll: per_scroll.max(0.0001), slider_top, slider_height });
        }
        let rows: Vec<wrap::Row> = {
            let editor = self.editor.read(cx);
            (first..last).map(|row| editor.row(row)).collect()
        };
        // The lines those rows are parts of.
        let (first_line, last_line) = match (rows.first(), rows.last()) {
            (Some(top), Some(bottom)) => (top.line, bottom.line + 1),
            _ => (0, 0),
        };
        // What each line on screen is coloured as: read here, once a frame, for those lines only.
        let spans: Vec<Vec<Span>> = self.editor.update(cx, |editor, _| {
            let Some((language, states)) = editor.states_through(last_line) else { return Vec::new() };
            let states = states[first_line.min(states.len())..].to_vec();
            (first_line..last_line).zip(states).map(|(line, state)| language.line(cut(editor.buffer.line(line)), state).0).collect()
        });
        // Where the words being looked for are, among the rows on screen.
        let found: Vec<Range<usize>> = self.editor.update(cx, |editor, _| {
            editor.refresh_places();
            let Some(finding) = editor.finding.as_ref() else { return Vec::new() };
            let (Some(top), Some(bottom)) = (rows.first(), rows.last()) else { return Vec::new() };
            let (from, to) = (top.range.start, bottom.range.end);
            let low = finding.places.partition_point(|place| place.end <= from);
            let high = finding.places.partition_point(|place| place.start < to);
            finding.places[low..high.max(low)].to_vec()
        });
        // Which rows open a region, folded or not: always shown for a fold, for the rest only
        // while the pointer is over the numbers, as Monaco shows them.
        let marks: Vec<Option<bool>> = self.editor.update(cx, |editor, _| {
            if !editor.gutter_hover && editor.folds.is_empty() {
                return Vec::new();
            }
            let hover = editor.gutter_hover;
            rows.iter().map(|row| row.first.then(|| editor.fold_at(row.line)).flatten().filter(|folded| *folded || hover)).collect()
        });
        let editor = self.editor.read(cx);
        let selection = editor.buffer.selection();
        let (head, marked, focused) = (editor.buffer.head, editor.marked.clone(), editor.focus.is_focused(window));
        let caret_line = editor.buffer.line_of(head);
        // Each row with its text and how far into its line it begins.
        let texts: Vec<(String, usize)> = rows
            .iter()
            .map(|row| (editor.buffer.text()[row.range.clone()].to_string(), row.range.start - editor.buffer.line_start(row.line)))
            .collect();
        // The bracket at the caret and its partner, when nothing is selected.
        let pair = (selection.is_empty() && focused)
            .then(|| baboon_core::find::bracket_pair(editor.buffer.text(), head, baboon_core::find::BRACKET_REACH))
            .flatten();

        let mut frame = Frame {
            lines: Vec::with_capacity(rows.len()),
            numbers: Vec::with_capacity(rows.len()),
            backgrounds: Vec::new(),
            gutter: fill(Bounds::new(bounds.origin, size(gutter - advance, height)), colors.ground),
            caret: None,
            line_height,
            marks: Vec::new(),
            mark_color: colors.numbers,
            ellipses: Vec::new(),
            minimap: minimap_frame.unwrap_or_default(),
        };
        let text_left = bounds.left() + gutter;
        let mut widest = px(0.0);
        let mut scroll_x = scroll.x;
        let shaped: Vec<ShapedLine> = rows
            .iter()
            .zip(&texts)
            .map(|(row, (text, into))| {
                let start = row.range.start;
                let composing = marked.as_ref().filter(|marked| marked.start >= start && marked.end <= start + text.len());
                let underlined = composing.map(|marked| shown(text, marked.start - start)..shown(text, marked.end - start));
                // A row being composed into is drawn plain, under its underline.
                match spans.get(row.line - first_line).filter(|spans| !spans.is_empty() && underlined.is_none()) {
                    Some(spans) => {
                        let text = cut(text);
                        let spans = spans_within(spans, *into..into + text.len());
                        let runs = colored_runs(text, &spans, &font, color, &colors.syntax);
                        window.text_system().shape_line(SharedString::from(display(text)), font_size, &runs, None)
                    }
                    None => shape(window, &font, font_size, display(text), color, underlined),
                }
            })
            .collect();
        for line in &shaped {
            widest = widest.max(line.width);
        }
        self.editor.update(cx, |editor, _| {
            editor.widest = editor.widest.max(widest);
            let most = if wrapping { px(0.0) } else { (editor.widest + advance * 6.0 - width).max(px(0.0)) };
            editor.scroll.x = editor.scroll.x.clamp(px(0.0), most);
            scroll_x = editor.scroll.x;
            editor.metrics =
                Some(Metrics { bounds, gutter, line_height, font: font.clone(), font_size, advance, minimap: minimap_metrics.clone() });
        });

        for (((visual, (row, (line, _))), shaped), mark) in
            (first..).zip(rows.iter().zip(&texts)).zip(shaped).zip(marks.iter().copied().chain(std::iter::repeat(None)))
        {
            let top = bounds.top() + line_height * visual as f32 - scroll.y;
            let (start, end) = (row.range.start, row.range.end);
            // The line the caret is on, when nothing is selected: every row of it.
            if selection.is_empty() && row.line == caret_line && focused {
                frame
                    .backgrounds
                    .push(fill(Bounds::new(point(bounds.left(), top), size(bounds.size.width, line_height)), colors.current_line));
            }
            // The bracket at the caret, and the one it belongs with.
            for bracket in pair.iter().flat_map(|(open, close)| [*open, *close]).filter(|bracket| (start..end).contains(bracket)) {
                let from = shaped.x_for_index(shown(line, bracket - start));
                let to = shaped.x_for_index(shown(line, bracket + 1 - start));
                frame
                    .backgrounds
                    .push(fill(Bounds::new(point(text_left + from - scroll_x, top), size(to - from, line_height)), colors.line));
            }
            // Every place the words occur on this row; the one selected wears the selection.
            let low = found.partition_point(|place| place.end <= start);
            for place in found[low..].iter().take_while(|place| place.start < end) {
                if *place == selection {
                    continue;
                }
                let from = shaped.x_for_index(shown(line, place.start.max(start) - start));
                let to = shaped.x_for_index(shown(line, place.end.min(end) - start));
                if to > from {
                    frame
                        .backgrounds
                        .push(fill(Bounds::new(point(text_left + from - scroll_x, top), size(to - from, line_height)), colors.found));
                }
            }
            if !selection.is_empty() && selection.start <= end && selection.end >= start {
                let from = if selection.start > start { shaped.x_for_index(shown(line, selection.start - start)) } else { px(0.0) };
                // A selection that goes on past the line takes its line break too; past a row
                // that goes on, it reaches the row's end.
                let to = if selection.end > end {
                    shaped.width + if row.last { advance * 0.6 } else { px(0.0) }
                } else {
                    shaped.x_for_index(shown(line, selection.end - start))
                };
                if to > from {
                    frame
                        .backgrounds
                        .push(fill(Bounds::new(point(text_left + from - scroll_x, top), size(to - from, line_height)), colors.selection));
                }
            }
            if row.holds_caret(head) {
                let x = shaped.x_for_index(shown(line, head - start));
                frame.caret = Some(fill(
                    Bounds::new(point(text_left + x - scroll_x, top + px(1.0)), size(px(1.5), line_height - px(2.0))),
                    colors.caret,
                ));
            }
            // A fold's mark beside the number; a folded line says it goes on.
            if let Some(folded) = mark {
                let side = (advance * 1.3).min(line_height * 0.75);
                let x = bounds.left() + gutter - advance * 1.45 - side / 2.0;
                frame.marks.push((Bounds::new(point(x, top + (line_height - side) / 2.0), size(side, side)), folded));
                if folded {
                    let dots = shape(window, &font, font_size, "⋯".into(), colors.numbers, None);
                    let x = text_left + shaped.width + advance - scroll_x;
                    frame.backgrounds.push(
                        fill(
                            Bounds::new(point(x - advance * 0.4, top + px(2.0)), size(dots.width + advance * 0.8, line_height - px(4.0))),
                            colors.line,
                        )
                        .corner_radii(px(3.0)),
                    );
                    frame.ellipses.push((point(x, top), dots));
                }
            }
            // The number beside a line's first row only.
            if row.first {
                let number = shape(window, &font, font_size, (row.line + 1).to_string(), colors.numbers, None);
                frame.numbers.push((point(bounds.left() + gutter - advance * 2.0 - number.width, top), number));
            }
            frame.lines.push((point(text_left - scroll_x, top), shaped));
        }
        frame
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        frame: &mut Frame,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.editor.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.editor.clone()), cx);
        let line_height = frame.line_height;
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for quad in frame.backgrounds.drain(..) {
                window.paint_quad(quad);
            }
            for (origin, line) in frame.lines.drain(..) {
                let _ = line.paint(origin, line_height, gpui::TextAlign::Left, None, window, cx);
            }
            if focus.is_focused(window) {
                if let Some(caret) = frame.caret.take() {
                    window.paint_quad(caret);
                }
            }
            // The numbers stand over whatever the text has been scrolled under them.
            window.paint_quad(frame.gutter.clone());
            for (origin, number) in frame.numbers.drain(..) {
                let _ = number.paint(origin, line_height, gpui::TextAlign::Left, None, window, cx);
            }
            for (origin, dots) in frame.ellipses.drain(..) {
                let _ = dots.paint(origin, line_height, gpui::TextAlign::Left, None, window, cx);
            }
            for quad in frame.minimap.drain(..) {
                window.paint_quad(quad);
            }
            for (bounds, folded) in frame.marks.drain(..) {
                let path = if folded { "icons/chevron-right.svg" } else { "icons/chevron-down.svg" };
                let _ = window.paint_svg(bounds, path.into(), None, gpui::TransformationMatrix::unit(), frame.mark_color, cx);
            }
        });
    }
}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The bar is beside the text, not inside it: its field has keys of its own.
        let bar = self.find_bar(cx);
        let going = self.going_bar();
        let text = div()
            .id("code-editor-text")
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::find))
            .on_action(cx.listener(Self::find_next))
            .on_action(cx.listener(Self::find_previous))
            .on_action(cx.listener(Self::replace))
            .on_action(cx.listener(Self::go_to_line_asked))
            .on_action(cx.listener(Self::fold))
            .on_action(cx.listener(Self::unfold))
            .on_action(cx.listener(Self::fold_all))
            .on_action(cx.listener(Self::unfold_all))
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::page_up))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::document_start))
            .on_action(cx.listener(Self::document_end))
            .on_action(cx.listener(Self::select_document_start))
            .on_action(cx.listener(Self::select_document_end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_to_start))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::indent))
            .on_action(cx.listener(Self::outdent))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll(cx.listener(Self::on_scroll))
            // Leaving the text puts the fold marks away again.
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered && (this.gutter_hover || this.minimap_hover) {
                    this.gutter_hover = false;
                    this.minimap_hover = false;
                    cx.notify();
                }
            }))
            .child(EditorElement { editor: cx.entity() });
        div().flex().flex_col().size_full().children(bar).children(going).child(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_text_has_a_colour_and_runs_cover_the_line_as_drawn() {
        assert_eq!(Kind::Heading as usize, KINDS - 1, "a new kind needs a colour");
        let font = gpui::font(crate::terminal::FONT);
        let (base, mut colors) = (gpui::white(), [gpui::white(); KINDS]);
        colors[Kind::Keyword as usize] = gpui::red();
        colors[Kind::Comment as usize] = gpui::green();
        // A tab before the keyword: the runs are over the line with its tab widened.
        let line = "\tlet x = 1; // one";
        let language = Language::of("a.rs").unwrap();
        let spans = language.line(line, State::Normal).0;
        let runs = colored_runs(line, &spans, &font, base, &colors);
        assert_eq!(runs.iter().map(|run| run.len).sum::<usize>(), display(line).len());
        let drawn: Vec<(usize, Hsla)> = runs.iter().map(|run| (run.len, run.color)).collect();
        assert_eq!(drawn[..2], [(TAB.len(), base), (3, gpui::red())]);
        assert_eq!(drawn.last(), Some(&("// one".len(), gpui::green())));
        // Nothing to colour: one plain run, and none at all for an empty line.
        assert_eq!(colored_runs("plain", &[], &font, base, &colors).len(), 1);
        assert!(colored_runs("", &[], &font, base, &colors).is_empty());
    }

    #[test]
    fn a_tab_is_four_columns_wide_and_a_point_in_it_snaps_to_an_edge() {
        let line = "\tif x {\t}";
        assert_eq!(display(line), "    if x {    }");
        assert_eq!((shown(line, 0), shown(line, 1), shown(line, 7), shown(line, 8)), (0, 4, 10, 14));
        // Every place maps back to itself.
        for index in 0..=line.len() {
            assert_eq!(unshown(line, shown(line, index)), index);
        }
        // Inside a tab: before its middle is before it, past the middle is after it.
        assert_eq!((unshown(line, 1), unshown(line, 2), unshown(line, 3)), (0, 0, 1));
        assert_eq!(unshown("é\tb", 2), 2);
    }

    #[test]
    fn a_line_over_the_limit_is_cut_on_screen() {
        let line = "é".repeat(LINE_LIMIT);
        assert!(display(&line).len() <= LINE_LIMIT);
        assert_eq!(shown(&line, line.len()), LINE_LIMIT);
    }
}

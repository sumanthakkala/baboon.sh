//! A text field of several lines: the stash composer. It wraps at its width, grows with what
//! is typed up to a limit and scrolls past it, takes a selection across lines by keys and by
//! mouse, and — where it holds Markdown — draws the message the way it will read: bold is
//! bold, code is code, the markers stay but quiet. Return sends; Shift-Return is a new line,
//! which carries a list's marker on. The formats are Slack's, on Slack's keys.
//!
//! Typing goes through the system's input methods, as the one-line field's does. Only the look
//! changes with the styling: the text is the message exactly as it will be kept.

use crate::input::{
    Backspace, Cancel, Copy, Cut, Delete, DeleteToStart, DeleteWordLeft, End, Home, InputEvent, Left, Paste, Right, SelectAll, SelectEnd,
    SelectHome, SelectLeft, SelectRight, SelectWordLeft, SelectWordRight, Submit, WordLeft, WordRight,
};
use baboon_core::markdown_edit::{self, Format, Style as Look, TextEdit};
use gpui::{
    actions, div, fill, point, prelude::*, px, relative, size, App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, FontWeight, GlobalElementId, Hsla, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, SharedString, StrikethroughStyle, Style, TextRun,
    UTF16Selection, UnderlineStyle, Window, WrappedLine,
};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

actions!(
    text_area,
    [
        Up,
        Down,
        SelectUp,
        SelectDown,
        DocumentStart,
        DocumentEnd,
        NewLine,
        Send,
        Bold,
        Italic,
        Strikethrough,
        Link,
        OrderedList,
        BulletList,
        Quote,
        Code,
        CodeBlock
    ]
);

const CONTEXT: &str = "TextArea";

/// The keys the field answers, bound once when the app starts.
pub fn bind(cx: &mut App) {
    cx.bind_keys(
        [
            crate::keys::on("backspace", Backspace, Some(CONTEXT)),
            crate::keys::on("delete", Delete, Some(CONTEXT)),
            crate::keys::on("left", Left, Some(CONTEXT)),
            crate::keys::on("right", Right, Some(CONTEXT)),
            crate::keys::on("up", Up, Some(CONTEXT)),
            crate::keys::on("down", Down, Some(CONTEXT)),
            crate::keys::on("shift-left", SelectLeft, Some(CONTEXT)),
            crate::keys::on("shift-right", SelectRight, Some(CONTEXT)),
            crate::keys::on("shift-up", SelectUp, Some(CONTEXT)),
            crate::keys::on("shift-down", SelectDown, Some(CONTEXT)),
            crate::keys::on("alt-left", WordLeft, Some(CONTEXT)),
            crate::keys::on("alt-right", WordRight, Some(CONTEXT)),
            crate::keys::on("alt-shift-left", SelectWordLeft, Some(CONTEXT)),
            crate::keys::on("alt-shift-right", SelectWordRight, Some(CONTEXT)),
            crate::keys::on("alt-backspace", DeleteWordLeft, Some(CONTEXT)),
            crate::keys::on("cmd-backspace", DeleteToStart, Some(CONTEXT)),
            crate::keys::on("cmd-a", SelectAll, Some(CONTEXT)),
            crate::keys::on("cmd-left", Home, Some(CONTEXT)),
            crate::keys::on("cmd-right", End, Some(CONTEXT)),
            crate::keys::on("home", Home, Some(CONTEXT)),
            crate::keys::on("end", End, Some(CONTEXT)),
            crate::keys::on("ctrl-a", Home, Some(CONTEXT)),
            crate::keys::on("ctrl-e", End, Some(CONTEXT)),
            crate::keys::on("cmd-shift-left", SelectHome, Some(CONTEXT)),
            crate::keys::on("cmd-shift-right", SelectEnd, Some(CONTEXT)),
            crate::keys::on("cmd-up", DocumentStart, Some(CONTEXT)),
            crate::keys::on("cmd-down", DocumentEnd, Some(CONTEXT)),
            crate::keys::on("cmd-v", Paste, Some(CONTEXT)),
            crate::keys::on("cmd-c", Copy, Some(CONTEXT)),
            crate::keys::on("cmd-x", Cut, Some(CONTEXT)),
            crate::keys::on("enter", Submit, Some(CONTEXT)),
            crate::keys::on("shift-enter", NewLine, Some(CONTEXT)),
            crate::keys::on("cmd-enter", Send, Some(CONTEXT)),
            crate::keys::on("escape", Cancel, Some(CONTEXT)),
            // Slack's formats, on Slack's keys.
            crate::keys::on("cmd-b", Bold, Some(CONTEXT)),
            crate::keys::on("cmd-i", Italic, Some(CONTEXT)),
            crate::keys::on("cmd-shift-x", Strikethrough, Some(CONTEXT)),
            crate::keys::on("cmd-shift-u", Link, Some(CONTEXT)),
            crate::keys::on("cmd-shift-7", OrderedList, Some(CONTEXT)),
            crate::keys::on("cmd-shift-8", BulletList, Some(CONTEXT)),
            crate::keys::on("cmd-shift-9", Quote, Some(CONTEXT)),
            crate::keys::on("cmd-shift-c", Code, Some(CONTEXT)),
            crate::keys::on("cmd-alt-shift-c", CodeBlock, Some(CONTEXT)),
        ]
        .into_iter()
        .flatten(),
    );
}

/// The colours the styling draws with, from the theme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Inks {
    pub placeholder: Hsla,
    pub caret: Hsla,
    pub selection: Hsla,
    pub accent: Hsla,
    /// Markers and a link's address.
    pub quiet: Hsla,
    /// Inline code's words.
    pub code: Hsla,
    /// Behind code, inline or fenced.
    pub code_ground: Hsla,
}

impl Default for Inks {
    fn default() -> Inks {
        Inks {
            placeholder: gpui::hsla(0.0, 0.0, 0.5, 0.6),
            caret: gpui::blue(),
            selection: gpui::hsla(0.6, 0.8, 0.5, 0.3),
            accent: gpui::blue(),
            quiet: gpui::hsla(0.0, 0.0, 0.5, 0.6),
            code: gpui::hsla(0.93, 0.7, 0.6, 1.0),
            code_ground: gpui::hsla(0.0, 0.0, 0.5, 0.12),
        }
    }
}

/// One line as typed (between line breaks), wrapped to the field's width.
struct Hard {
    /// Where it starts in the text.
    start: usize,
    line: WrappedLine,
    /// The rows it wraps into, as ranges within the line.
    rows: Vec<Range<usize>>,
    /// Rows above it.
    first_row: usize,
}

/// The text as last laid out: what a click and a caret are placed by.
struct Laid {
    lines: Vec<Hard>,
    line_height: Pixels,
    rows: usize,
}

impl Laid {
    fn of(lines: impl IntoIterator<Item = WrappedLine>, text: &str, line_height: Pixels) -> Laid {
        let mut starts = text.split('\n').scan(0, |at, line| {
            let start = *at;
            *at += line.len() + 1;
            Some(start)
        });
        let (mut out, mut rows) = (Vec::new(), 0);
        for line in lines {
            let Some(start) = starts.next() else { break };
            let mut ends: Vec<usize> = line
                .wrap_boundaries()
                .iter()
                .filter_map(|boundary| {
                    line.unwrapped_layout.runs.get(boundary.run_ix)?.glyphs.get(boundary.glyph_ix).map(|glyph| glyph.index)
                })
                .collect();
            ends.push(line.len());
            let mut from = 0;
            let ranges: Vec<Range<usize>> = ends
                .into_iter()
                .map(|end| {
                    let range = from..end.max(from);
                    from = range.end;
                    range
                })
                .collect();
            let count = ranges.len();
            out.push(Hard { start, line, rows: ranges, first_row: rows });
            rows += count;
        }
        Laid { lines: out, line_height, rows: rows.max(1) }
    }

    fn hard(&self, index: usize) -> Option<&Hard> {
        self.lines.iter().rev().find(|hard| hard.start <= index).or(self.lines.first())
    }

    /// Where a place in the text is drawn: its x, and the row it is on.
    fn place(&self, index: usize) -> (Pixels, usize) {
        let Some(hard) = self.hard(index) else { return (px(0.0), 0) };
        let local = index.saturating_sub(hard.start).min(hard.line.len());
        let last = hard.rows.len().saturating_sub(1);
        let row = hard.rows.iter().position(|row| local < row.end).unwrap_or(last);
        let x = |at: usize| hard.line.unwrapped_layout.x_for_index(at);
        (x(local) - x(hard.rows[row].start), hard.first_row + row)
    }

    /// The place in the text nearest a point, measured from the text's top left corner.
    fn index_at(&self, at: Point<Pixels>) -> usize {
        let row = ((at.y / self.line_height).floor().max(0.0) as usize).min(self.rows - 1);
        let Some(hard) = self.lines.iter().rev().find(|hard| hard.first_row <= row) else { return 0 };
        let within = hard.rows[(row - hard.first_row).min(hard.rows.len() - 1)].clone();
        let layout = &hard.line.unwrapped_layout;
        let local = layout.closest_index_for_x(at.x.max(px(0.0)) + layout.x_for_index(within.start));
        hard.start + local.clamp(within.start, within.end)
    }

    /// The stretches a selection covers, one per row it touches, from the text's corner.
    fn selection(&self, selected: &Range<usize>) -> Vec<Bounds<Pixels>> {
        let mut out = Vec::new();
        for hard in &self.lines {
            let x = |at: usize| hard.line.unwrapped_layout.x_for_index(at);
            for (number, row) in hard.rows.iter().enumerate() {
                let (from, to) = (hard.start + row.start, hard.start + row.end);
                let (a, b) = (selected.start.max(from), selected.end.min(to));
                // The line break at a line's end is part of a selection that runs past it.
                let through = number + 1 == hard.rows.len() && selected.start <= to && selected.end > to;
                if a < b || through {
                    let (a, b) = (a.min(to), b.max(a.min(to)));
                    let left = x(a - hard.start) - x(row.start);
                    let right = x(b - hard.start) - x(row.start) + if through { px(6.0) } else { px(0.0) };
                    out.push(Bounds::new(
                        point(left, self.line_height * (hard.first_row + number) as f32),
                        size(right - left, self.line_height),
                    ));
                }
            }
        }
        out
    }
}

pub struct TextArea {
    focus: FocusHandle,
    content: String,
    pub placeholder: SharedString,
    pub inks: Inks,
    /// Drawn as the Markdown it is. Off, the text is plain.
    pub markdown: bool,
    /// The most rows shown before the field scrolls.
    pub max_rows: usize,
    /// Copied files and pictures pasted here are handed on (`AreaEvent`) rather than dropped.
    pub takes_files: bool,
    /// Return starts a new line, as in an editor, and ⌘Return submits. Off, Return submits.
    pub return_adds_line: bool,
    selected: Range<usize>,
    reversed: bool,
    marked: Option<Range<usize>>,
    laid: Option<Laid>,
    bounds: Option<Bounds<Pixels>>,
    /// Rows scrolled off the top.
    scrolled: usize,
    selecting: bool,
    /// The x an Up or Down keeps to across lines of different lengths.
    goal: Option<Pixels>,
}

impl EventEmitter<InputEvent> for TextArea {}

/// What the field hands on rather than taking as text.
#[derive(Clone, Debug)]
pub enum AreaEvent {
    /// Copied files were pasted.
    Files(Vec<std::path::PathBuf>),
    /// A copied picture was pasted, with no words beside it.
    Picture(gpui::Image),
    /// Up was pressed in an empty field.
    UpWhenEmpty,
}

impl EventEmitter<AreaEvent> for TextArea {}

impl TextArea {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> TextArea {
        TextArea {
            focus: cx.focus_handle(),
            content: String::new(),
            placeholder: baboon_core::say::said(&placeholder.into()).into(),
            inks: Inks::default(),
            markdown: true,
            max_rows: 12,
            takes_files: false,
            return_adds_line: false,
            selected: 0..0,
            reversed: false,
            marked: None,
            laid: None,
            bounds: None,
            scrolled: 0,
            selecting: false,
            goal: None,
        }
    }

    /// The rows the field showed when last drawn: it grows with what is typed, up to
    /// `max_rows`, then scrolls.
    pub fn shown_rows(&self) -> Option<usize> {
        let (laid, bounds) = (self.laid.as_ref()?, self.bounds?);
        Some((bounds.size.height / laid.line_height).round() as usize)
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    pub fn selection(&self) -> Range<usize> {
        self.selected.clone()
    }

    /// Puts text in the field from outside (a draft, a message being edited, nothing after a
    /// send): the caret goes to its end and nobody is told, since whoever set it knows.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.content == text {
            return;
        }
        self.content = text.to_string();
        self.selected = text.len()..text.len();
        self.reversed = false;
        self.marked = None;
        self.goal = None;
        cx.notify();
    }

    /// Selects a stretch of the text, as a test or a caller that knows the text does.
    pub fn select(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        let snap = |mut at: usize| {
            at = at.min(self.content.len());
            while !self.content.is_char_boundary(at) {
                at -= 1;
            }
            at
        };
        self.selected = snap(range.start.min(range.end))..snap(range.start.max(range.end));
        self.reversed = false;
        self.goal = None;
        cx.notify();
    }

    fn cursor(&self) -> usize {
        if self.reversed {
            self.selected.start
        } else {
            self.selected.end
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.selected = offset..offset;
        self.reversed = false;
        window.notify_text_selection_changed(&self.focus);
        cx.notify()
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        if self.reversed {
            self.selected.start = offset
        } else {
            self.selected.end = offset
        };
        if self.selected.end < self.selected.start {
            self.reversed = !self.reversed;
            self.selected = self.selected.end..self.selected.start;
        }
        window.notify_text_selection_changed(&self.focus);
        cx.notify()
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content.grapheme_indices(true).rev().find_map(|(index, _)| (index < offset).then_some(index)).unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content.grapheme_indices(true).find_map(|(index, _)| (index > offset).then_some(index)).unwrap_or(self.content.len())
    }

    fn previous_word(&self, offset: usize) -> usize {
        self.content.unicode_word_indices().rev().find_map(|(index, _)| (index < offset).then_some(index)).unwrap_or(0)
    }

    fn next_word(&self, offset: usize) -> usize {
        self.content
            .unicode_word_indices()
            .find_map(|(index, word)| (index + word.len() > offset).then_some(index + word.len()))
            .unwrap_or(self.content.len())
    }

    /// The start and the end of the line as typed that holds a place.
    fn line_around(&self, offset: usize) -> Range<usize> {
        let start = self.content[..offset].rfind('\n').map_or(0, |at| at + 1);
        let end = self.content[offset..].find('\n').map_or(self.content.len(), |at| offset + at);
        start..end
    }

    /// One row up or down from the caret, keeping to the x the move began at. Off the first
    /// row it is the text's start; off the last, its end.
    fn vertical(&mut self, down: bool) -> usize {
        let Some(laid) = &self.laid else { return self.cursor() };
        let (x, row) = laid.place(self.cursor());
        let x = *self.goal.get_or_insert(x);
        if !down && row == 0 {
            return 0;
        }
        if down && row + 1 >= laid.rows {
            return self.content.len();
        }
        let target = if down { row + 1 } else { row - 1 };
        laid.index_at(point(x, laid.line_height * (target as f32 + 0.5)))
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        self.goal = None;
        let to = if self.selected.is_empty() { self.previous_boundary(self.cursor()) } else { self.selected.start };
        self.move_to(to, window, cx);
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        self.goal = None;
        let to = if self.selected.is_empty() { self.next_boundary(self.cursor()) } else { self.selected.end };
        self.move_to(to, window, cx);
    }

    fn up(&mut self, _: &Up, window: &mut Window, cx: &mut Context<Self>) {
        if self.content.is_empty() {
            cx.emit(AreaEvent::UpWhenEmpty);
            return;
        }
        let to = self.vertical(false);
        self.move_to(to, window, cx);
    }

    fn down(&mut self, _: &Down, window: &mut Window, cx: &mut Context<Self>) {
        let to = self.vertical(true);
        self.move_to(to, window, cx);
    }

    fn select_up(&mut self, _: &SelectUp, window: &mut Window, cx: &mut Context<Self>) {
        let to = self.vertical(false);
        self.select_to(to, window, cx);
    }

    fn select_down(&mut self, _: &SelectDown, window: &mut Window, cx: &mut Context<Self>) {
        let to = self.vertical(true);
        self.select_to(to, window, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.goal = None;
        self.select_to(self.previous_boundary(self.cursor()), window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.goal = None;
        self.select_to(self.next_boundary(self.cursor()), window, cx);
    }

    fn word_left(&mut self, _: &WordLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.goal = None;
        self.move_to(self.previous_word(self.cursor()), window, cx);
    }

    fn word_right(&mut self, _: &WordRight, window: &mut Window, cx: &mut Context<Self>) {
        self.goal = None;
        self.move_to(self.next_word(self.cursor()), window, cx);
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.goal = None;
        self.select_to(self.previous_word(self.cursor()), window, cx);
    }

    fn select_word_right(&mut self, _: &SelectWordRight, window: &mut Window, cx: &mut Context<Self>) {
        self.goal = None;
        self.select_to(self.next_word(self.cursor()), window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.goal = None;
        self.move_to(0, window, cx);
        self.select_to(self.content.len(), window, cx)
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        self.goal = None;
        self.move_to(self.line_around(self.cursor()).start, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        self.goal = None;
        self.move_to(self.line_around(self.cursor()).end, window, cx);
    }

    fn select_home(&mut self, _: &SelectHome, window: &mut Window, cx: &mut Context<Self>) {
        self.goal = None;
        self.select_to(self.line_around(self.cursor()).start, window, cx);
    }

    fn select_end(&mut self, _: &SelectEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.goal = None;
        self.select_to(self.line_around(self.cursor()).end, window, cx);
    }

    fn document_start(&mut self, _: &DocumentStart, window: &mut Window, cx: &mut Context<Self>) {
        self.goal = None;
        self.move_to(0, window, cx);
    }

    fn document_end(&mut self, _: &DocumentEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.goal = None;
        self.move_to(self.content.len(), window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected.is_empty() {
            let previous = self.previous_boundary(self.cursor());
            if previous == self.cursor() {
                return;
            }
            self.select_to(previous, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected.is_empty() {
            let next = self.next_boundary(self.cursor());
            if next == self.cursor() {
                return;
            }
            self.select_to(next, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete_word_left(&mut self, _: &DeleteWordLeft, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected.is_empty() {
            self.select_to(self.previous_word(self.cursor()), window, cx);
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    /// ⌘⌫ takes the line back to its start, not the whole message.
    fn delete_to_start(&mut self, _: &DeleteToStart, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected.is_empty() {
            self.select_to(self.line_around(self.cursor()).start, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        // Copied files and pictures are handed on, to be attached; anything else is text.
        if self.takes_files {
            let files: Vec<std::path::PathBuf> = item
                .entries
                .iter()
                .filter_map(|entry| match entry {
                    gpui::ClipboardEntry::ExternalPaths(paths) => Some(paths.paths().to_vec()),
                    _ => None,
                })
                .flatten()
                .collect();
            if !files.is_empty() {
                cx.emit(AreaEvent::Files(files));
                return;
            }
            let picture = item.entries.iter().find_map(|entry| match entry {
                gpui::ClipboardEntry::Image(image) => Some(image.clone()),
                _ => None,
            });
            if let Some(picture) = picture.filter(|_| item.text().is_none_or(|text| text.is_empty())) {
                cx.emit(AreaEvent::Picture(picture));
                return;
            }
        }
        if let Some(text) = item.text() {
            // The lines are kept; a Windows line break is one break.
            self.replace_text_in_range(None, &text.replace("\r\n", "\n").replace('\r', "\n"), window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.content[self.selected.clone()].to_string()));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.content[self.selected.clone()].to_string()));
            self.replace_text_in_range(None, "", window, cx)
        }
    }

    fn submit(&mut self, _: &Submit, window: &mut Window, cx: &mut Context<Self>) {
        if self.return_adds_line {
            return self.new_line(&NewLine, window, cx);
        }
        cx.emit(InputEvent::Submitted(self.content.clone()));
    }

    /// ⌘Return: submits whatever Return does here.
    fn send(&mut self, _: &Send, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(InputEvent::Submitted(self.content.clone()));
    }

    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(InputEvent::Cancelled);
    }

    /// One edit worked out from the text and the selection: put in, the selection moved,
    /// whoever listens told.
    fn take(&mut self, edit: TextEdit, cx: &mut Context<Self>) {
        self.content.replace_range(edit.range, &edit.replacement);
        self.selected = edit.selection;
        self.reversed = false;
        self.marked = None;
        self.goal = None;
        cx.emit(InputEvent::Changed(self.content.clone()));
        cx.notify();
    }

    /// A format from the bar or a shortcut: wraps the selection, or takes the format off it.
    pub fn format(&mut self, format: Format, cx: &mut Context<Self>) {
        let edit = markdown_edit::apply(format, &self.content, self.selected.clone());
        self.take(edit, cx);
    }

    /// Shift-Return: a new line; inside a list or a quote it carries the marker on.
    fn new_line(&mut self, _: &NewLine, _: &mut Window, cx: &mut Context<Self>) {
        let edit = if self.markdown && self.selected.is_empty() {
            markdown_edit::newline(&self.content, self.selected.clone())
        } else {
            let at = self.selected.start + 1;
            TextEdit { range: self.selected.clone(), replacement: "\n".into(), selection: at..at }
        };
        self.take(edit, cx);
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        let (Some(bounds), Some(laid)) = (self.bounds.as_ref(), self.laid.as_ref()) else { return 0 };
        if self.content.is_empty() {
            return 0;
        }
        laid.index_at(point(position.x - bounds.left(), position.y - bounds.top() + laid.line_height * self.scrolled as f32))
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.selecting = true;
        self.goal = None;
        window.focus(&self.focus, cx);
        let index = self.index_for_mouse_position(event.position);
        if event.click_count == 2 {
            // A double click takes the word.
            let start = self.previous_word(self.next_boundary(index));
            self.move_to(start, window, cx);
            self.select_to(self.next_word(start), window, cx);
        } else if event.click_count >= 3 {
            // A triple click takes the line.
            let line = self.line_around(index);
            self.move_to(line.start, window, cx);
            self.select_to(line.end, window, cx);
        } else if event.modifiers.shift {
            self.select_to(index, window, cx);
        } else {
            self.move_to(index, window, cx)
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.selecting {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        }
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let (mut utf8, mut utf16) = (0, 0);
        for ch in self.content.chars() {
            if utf16 >= offset {
                break;
            }
            utf16 += ch.len_utf16();
            utf8 += ch.len_utf8();
        }
        utf8
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let (mut utf8, mut utf16) = (0, 0);
        for ch in self.content.chars() {
            if utf8 >= offset {
                break;
            }
            utf8 += ch.len_utf8();
            utf16 += ch.len_utf16();
        }
        utf16
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range.start)..self.offset_from_utf16(range.end)
    }

    /// The text as runs of one look each, covering every byte, the line breaks included.
    fn runs(&self, base: &TextRun) -> Vec<TextRun> {
        const BOLD: u8 = 1;
        const ITALIC: u8 = 2;
        const STRIKE: u8 = 4;
        const QUIET: u8 = 8;
        const CODE: u8 = 16;
        const BLOCK: u8 = 32;
        const LINK: u8 = 64;
        const MARKER: u8 = 128;
        const MARKED: u16 = 256;
        let mut looks = vec![0u16; self.content.len()];
        if self.markdown {
            for styled in markdown_edit::styles(&self.content) {
                let bit = match styled.style {
                    Look::Bold => BOLD,
                    Look::Italic => ITALIC,
                    Look::Strike => STRIKE,
                    Look::Quiet => QUIET,
                    Look::Code => CODE,
                    Look::CodeBlock => BLOCK,
                    Look::LinkText => LINK,
                    Look::LineMarker => MARKER,
                };
                for look in &mut looks[styled.range] {
                    *look |= bit as u16;
                }
            }
        }
        if let Some(marked) = &self.marked {
            for look in &mut looks[marked.clone()] {
                *look |= MARKED;
            }
        }
        let has = |look: u16, bit: u8| look & bit as u16 != 0;
        let mut out: Vec<TextRun> = Vec::new();
        let mut at = 0;
        while at < looks.len() {
            let look = looks[at];
            let length = looks[at..].iter().take_while(|other| **other == look).count();
            let mut font = base.font.clone();
            if has(look, CODE) || has(look, BLOCK) {
                font.family = crate::terminal::FONT.into();
            }
            if has(look, BOLD) {
                font.weight = FontWeight::BOLD;
            }
            if has(look, ITALIC) {
                font = font.italic();
            }
            let color = if has(look, QUIET) {
                self.inks.quiet
            } else if has(look, LINK) || has(look, MARKER) {
                self.inks.accent
            } else if has(look, CODE) {
                self.inks.code
            } else {
                base.color
            };
            let line = |color: Hsla| UnderlineStyle { color: Some(color), thickness: px(1.0), wavy: false };
            out.push(TextRun {
                len: length,
                font,
                color,
                background_color: (has(look, CODE) || has(look, BLOCK)).then_some(self.inks.code_ground),
                underline: if look & MARKED != 0 { Some(line(base.color)) } else { has(look, LINK).then(|| line(self.inks.accent)) },
                strikethrough: has(look, STRIKE).then(|| StrikethroughStyle { thickness: px(1.0), color: Some(color) }),
            });
            at += length;
        }
        out
    }
}

impl EntityInputHandler for TextArea {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.range_to_utf16(&self.selected), reversed: self.reversed })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(&mut self, range_utf16: Option<Range<usize>>, new_text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let range = range_utf16.as_ref().map(|range| self.range_from_utf16(range)).or(self.marked.clone()).unwrap_or(self.selected.clone());
        if range.is_empty() && new_text.is_empty() {
            return;
        }
        self.content.replace_range(range.clone(), new_text);
        self.selected = range.start + new_text.len()..range.start + new_text.len();
        self.reversed = false;
        self.marked.take();
        self.goal = None;
        window.notify_text_input_changed(&self.focus);
        cx.emit(InputEvent::Changed(self.content.clone()));
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16.as_ref().map(|range| self.range_from_utf16(range)).or(self.marked.clone()).unwrap_or(self.selected.clone());
        self.content.replace_range(range.clone(), new_text);
        self.marked = (!new_text.is_empty()).then(|| range.start..range.start + new_text.len());
        let start_utf16 = self.offset_to_utf16(range.start);
        let length_utf16 = new_text.encode_utf16().count();
        self.selected = new_selected
            .map(|selected| {
                self.range_from_utf16(&(start_utf16 + selected.start.min(length_utf16)..start_utf16 + selected.end.min(length_utf16)))
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.reversed = false;
        self.goal = None;
        window.notify_text_input_changed(&self.focus);
        cx.emit(InputEvent::Changed(self.content.clone()));
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let laid = self.laid.as_ref()?;
        let range = self.range_from_utf16(&range_utf16);
        let (x, row) = laid.place(range.start);
        let top = bounds.top() + laid.line_height * (row as f32 - self.scrolled as f32);
        Some(Bounds::new(point(bounds.left() + x, top), size(px(2.0), laid.line_height)))
    }

    fn character_index_for_point(&mut self, point: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.offset_to_utf16(self.index_for_mouse_position(point)))
    }
}

struct AreaElement {
    area: Entity<TextArea>,
}

struct Prepaint {
    laid: Option<Laid>,
    cursor: Option<PaintQuad>,
    selection: Vec<PaintQuad>,
    scrolled: usize,
}

/// What the field draws: its text in its looks, or the placeholder in one.
fn shown(area: &TextArea, window: &Window) -> (SharedString, Vec<TextRun>) {
    let style = window.text_style();
    let base = TextRun { len: 0, font: style.font(), color: style.color, background_color: None, underline: None, strikethrough: None };
    if area.content.is_empty() {
        let text = area.placeholder.clone();
        return (text.clone(), vec![TextRun { len: text.len(), color: area.inks.placeholder, ..base }]);
    }
    (SharedString::from(area.content.clone()), area.runs(&base))
}

impl Element for AreaElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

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
        let area = self.area.read(cx);
        let (text, runs) = shown(area, window);
        let max_rows = area.max_rows.max(1);
        let font_size = window.text_style().font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        // As tall as its rows at the width it is given, up to the most it shows.
        let layout = window.request_measured_layout(style, move |known, available, window, _| {
            let width = known.width.or(match available.width {
                gpui::AvailableSpace::Definite(width) => Some(width),
                _ => None,
            });
            let rows = match window.text_system().shape_text(text.clone(), font_size, &runs, width, None) {
                Ok(lines) => lines.iter().map(|line| line.wrap_boundaries().len() + 1).sum::<usize>(),
                Err(_) => 1,
            };
            size(width.unwrap_or(px(0.0)), line_height * rows.clamp(1, max_rows) as f32)
        });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        let area = self.area.read(cx);
        let (text, runs) = shown(area, window);
        let font_size = window.text_style().font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        let Ok(lines) = window.text_system().shape_text(text.clone(), font_size, &runs, Some(bounds.size.width), None) else {
            return Prepaint { laid: None, cursor: None, selection: Vec::new(), scrolled: 0 };
        };
        let laid = Laid::of(lines, &text, line_height);
        let empty = area.content.is_empty();
        let (x, row) = if empty { (px(0.0), 0) } else { laid.place(area.cursor()) };
        // The caret's row stays in sight: the field scrolls by whole rows.
        let visible = ((bounds.size.height / line_height).round() as usize).max(1);
        let mut scrolled = area.scrolled.min(laid.rows.saturating_sub(visible));
        if row < scrolled {
            scrolled = row;
        } else if row >= scrolled + visible {
            scrolled = row + 1 - visible;
        }
        let lift = line_height * scrolled as f32;
        let corner = point(bounds.left(), bounds.top() - lift);
        let selection = if empty || area.selected.is_empty() {
            Vec::new()
        } else {
            laid.selection(&area.selected)
                .into_iter()
                .map(|part| fill(Bounds::new(corner + part.origin, part.size), area.inks.selection))
                .collect()
        };
        let cursor = area.selected.is_empty().then(|| {
            fill(Bounds::new(corner + point(x, line_height * row as f32 + px(1.0)), size(px(1.5), line_height - px(2.0))), area.inks.caret)
        });
        Prepaint { laid: Some(laid), cursor, selection, scrolled }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.area.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.area.clone()), cx);
        let Some(laid) = prepaint.laid.take() else { return };
        let lift = laid.line_height * prepaint.scrolled as f32;
        let focused = focus.is_focused(window);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for quad in prepaint.selection.drain(..) {
                window.paint_quad(quad);
            }
            for hard in &laid.lines {
                let origin = point(bounds.left(), bounds.top() - lift + laid.line_height * hard.first_row as f32);
                let _ = hard.line.paint_background(origin, laid.line_height, gpui::TextAlign::Left, None, window, cx);
                let _ = hard.line.paint(origin, laid.line_height, gpui::TextAlign::Left, None, window, cx);
            }
            if focused {
                if let Some(cursor) = prepaint.cursor.take() {
                    window.paint_quad(cursor);
                }
            }
        });
        let scrolled = prepaint.scrolled;
        self.area.update(cx, |area, _| {
            area.laid = Some(laid);
            area.bounds = Some(bounds);
            area.scrolled = scrolled;
        });
    }
}

impl Focusable for TextArea {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TextArea {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let format = |format: Format| move |this: &mut TextArea, cx: &mut Context<TextArea>| this.format(format, cx);
        let (bold, italic, strike, link) =
            (format(Format::Bold), format(Format::Italic), format(Format::Strikethrough), format(Format::Link));
        let (ordered, bullets, quote) = (format(Format::OrderedList), format(Format::BulletList), format(Format::Quote));
        let (code, block) = (format(Format::Code), format(Format::CodeBlock));
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_to_start))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::document_start))
            .on_action(cx.listener(Self::document_end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::send))
            .on_action(cx.listener(Self::new_line))
            .on_action(cx.listener(Self::cancel))
            .when(self.markdown, |this| {
                this.on_action(cx.listener(move |this, _: &Bold, _, cx| bold(this, cx)))
                    .on_action(cx.listener(move |this, _: &Italic, _, cx| italic(this, cx)))
                    .on_action(cx.listener(move |this, _: &Strikethrough, _, cx| strike(this, cx)))
                    .on_action(cx.listener(move |this, _: &Link, _, cx| link(this, cx)))
                    .on_action(cx.listener(move |this, _: &OrderedList, _, cx| ordered(this, cx)))
                    .on_action(cx.listener(move |this, _: &BulletList, _, cx| bullets(this, cx)))
                    .on_action(cx.listener(move |this, _: &Quote, _, cx| quote(this, cx)))
                    .on_action(cx.listener(move |this, _: &Code, _, cx| code(this, cx)))
                    .on_action(cx.listener(move |this, _: &CodeBlock, _, cx| block(this, cx)))
            })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .child(AreaElement { area: cx.entity() })
    }
}

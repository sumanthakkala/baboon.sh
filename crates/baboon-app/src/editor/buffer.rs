//! The text an editor holds: the characters, where its lines start, the selection, and the
//! changes that can be taken back. No drawing and no window: every key an editor answers is a
//! method here, so it is tested as text.
//!
//! A change touches the string once (`replace_range`) and the line starts incrementally: the
//! starts inside the replaced range go, the inserted newlines come, and what follows is moved
//! along. A keystroke in a file of a hundred thousand lines never re-reads the file.

use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// One change, as much as is needed to take it back and to make it again.
#[derive(Debug, Clone, PartialEq)]
struct Change {
    at: usize,
    removed: String,
    inserted: String,
    /// The selection (anchor, head) before and after.
    before: (usize, usize),
    after: (usize, usize),
    /// Typed one character after another: the next one joins it, so ⌘Z takes a word, not a letter.
    typed: bool,
}

pub struct Buffer {
    text: String,
    /// The offset each line starts at; always at least the first.
    starts: Vec<usize>,
    /// Where the selection began, and where the caret is. Equal when nothing is selected.
    pub anchor: usize,
    pub head: usize,
    /// The column a run of up and down keeps aiming for, through shorter lines.
    goal: Option<usize>,
    undo: Vec<Change>,
    redo: Vec<Change>,
    /// What one press of Tab puts in: a tab if the file indents with tabs, else four spaces.
    pub indent: &'static str,
    /// The first line whose text has changed since this was last asked; `usize::MAX` for none.
    /// What is kept per line (a line's syntax state) is good above it and stale from it down.
    changed_from: usize,
    /// How many times the text has changed: what tells a list of places in it that it is old.
    pub edits: u64,
}

fn starts_of(text: &str) -> Vec<usize> {
    std::iter::once(0).chain(text.match_indices('\n').map(|(at, _)| at + 1)).collect()
}

fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

impl Buffer {
    pub fn new(text: &str) -> Buffer {
        let starts = starts_of(text);
        // A file says how it indents in its first lines that are indented at all.
        let tabs = text
            .lines()
            .take(2000)
            .find(|line| line.starts_with('\t') || line.starts_with("  "))
            .is_some_and(|line| line.starts_with('\t'));
        Buffer {
            text: text.to_string(),
            starts,
            anchor: 0,
            head: 0,
            goal: None,
            undo: Vec::new(),
            redo: Vec::new(),
            indent: if tabs { "\t" } else { "    " },
            changed_from: usize::MAX,
            edits: 0,
        }
    }

    /// The first line changed since the last call, and none after it.
    pub fn take_changed_from(&mut self) -> Option<usize> {
        let from = std::mem::replace(&mut self.changed_from, usize::MAX);
        (from != usize::MAX).then_some(from)
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Puts other text in place of everything: the file was read again. Nothing can be taken
    /// back across it, and the caret stays as near to where it was as the new text allows.
    pub fn reset(&mut self, text: &str) {
        self.text = text.to_string();
        self.starts = starts_of(text);
        self.changed_from = 0;
        self.edits += 1;
        self.undo.clear();
        self.redo.clear();
        self.goal = None;
        self.head = self.floor(self.head.min(self.text.len()));
        self.anchor = self.head;
    }

    // MARK: Lines

    pub fn line_count(&self) -> usize {
        self.starts.len()
    }

    pub fn line_of(&self, offset: usize) -> usize {
        self.starts.partition_point(|start| *start <= offset).saturating_sub(1)
    }

    pub fn line_start(&self, line: usize) -> usize {
        self.starts[line.min(self.starts.len() - 1)]
    }

    /// Where a line's text ends: before its newline, and before the `\r` of a CRLF file.
    pub fn line_end(&self, line: usize) -> usize {
        let line = line.min(self.starts.len() - 1);
        let end = self.starts.get(line + 1).map_or(self.text.len(), |next| next - 1);
        if end > self.starts[line] && self.text.as_bytes()[end - 1] == b'\r' {
            end - 1
        } else {
            end
        }
    }

    pub fn line(&self, line: usize) -> &str {
        &self.text[self.line_start(line)..self.line_end(line)]
    }

    /// The longest line, in bytes: a file with one enormous line is not laid out for typing.
    pub fn longest_line(&self) -> usize {
        self.starts
            .windows(2)
            .map(|pair| pair[1] - pair[0])
            .chain(std::iter::once(self.text.len() - self.starts[self.starts.len() - 1]))
            .max()
            .unwrap_or(0)
    }

    /// The nearest character boundary at or before an offset.
    fn floor(&self, mut offset: usize) -> usize {
        while offset > 0 && !self.text.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    }

    // MARK: The selection

    pub fn selection(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn has_selection(&self) -> bool {
        self.anchor != self.head
    }

    pub fn selected_text(&self) -> &str {
        &self.text[self.selection()]
    }

    /// Moves the caret; `extend` keeps the anchor, as Shift does.
    pub fn move_to(&mut self, offset: usize, extend: bool) {
        self.head = self.floor(offset.min(self.text.len()));
        if !extend {
            self.anchor = self.head;
        }
        self.goal = None;
        self.break_typing();
    }

    pub fn select(&mut self, range: Range<usize>) {
        self.anchor = range.start.min(self.text.len());
        self.head = range.end.min(self.text.len());
        self.goal = None;
        self.break_typing();
    }

    pub fn select_all(&mut self) {
        self.select(0..self.text.len());
    }

    /// The word at an offset, or the one character there when it is not in a word.
    pub fn word_at(&self, offset: usize) -> Range<usize> {
        let offset = self.floor(offset.min(self.text.len()));
        let (line_start, line_end) = (self.line_start(self.line_of(offset)), self.line_end(self.line_of(offset)));
        let after = self.text[offset..line_end].chars().next();
        let before = self.text[line_start..offset].chars().next_back();
        let probe = match (after, before) {
            (Some(ch), _) if is_word(ch) => true,
            (_, Some(ch)) if is_word(ch) => true,
            _ => false,
        };
        if !probe {
            let end = after.map_or(offset, |ch| offset + ch.len_utf8());
            return offset..end;
        }
        let start = self.text[line_start..offset]
            .char_indices()
            .rev()
            .take_while(|(_, ch)| is_word(*ch))
            .last()
            .map_or(offset, |(at, _)| line_start + at);
        let end = offset + self.text[offset..line_end].char_indices().find(|(_, ch)| !is_word(*ch)).map_or(line_end - offset, |(at, _)| at);
        start..end
    }

    /// A whole line with its newline, as a triple click takes it.
    pub fn line_range(&self, offset: usize) -> Range<usize> {
        let line = self.line_of(offset);
        self.line_start(line)..self.starts.get(line + 1).copied().unwrap_or(self.text.len())
    }

    // MARK: Moving

    fn previous(&self, offset: usize) -> usize {
        if offset == 0 {
            return 0;
        }
        let start = self.line_start(self.line_of(offset));
        if offset == start {
            // Over the line break, both bytes of a CRLF at once.
            return self.line_end(self.line_of(offset) - 1);
        }
        self.text[start..offset].grapheme_indices(true).next_back().map_or(start, |(at, _)| start + at)
    }

    fn next(&self, offset: usize) -> usize {
        if offset >= self.text.len() {
            return self.text.len();
        }
        let line = self.line_of(offset);
        let end = self.line_end(line);
        if offset >= end {
            return self.starts.get(line + 1).copied().unwrap_or(self.text.len());
        }
        self.text[offset..end].graphemes(true).next().map_or(end, |grapheme| offset + grapheme.len())
    }

    fn previous_word(&self, offset: usize) -> usize {
        let mut at = offset;
        // Back over what is not a word, then over the word.
        while at > 0 && !self.text[..at].chars().next_back().is_some_and(is_word) {
            let before = self.previous(at);
            if self.line_of(before) != self.line_of(at) && at != offset {
                return at;
            }
            at = before;
        }
        while at > 0 && self.text[..at].chars().next_back().is_some_and(is_word) {
            at = self.previous(at);
        }
        at
    }

    fn next_word(&self, offset: usize) -> usize {
        let mut at = offset;
        let length = self.text.len();
        while at < length && !self.text[at..].chars().next().is_some_and(is_word) {
            let after = self.next(at);
            if self.line_of(after) != self.line_of(at) && at != offset {
                return at;
            }
            at = after;
        }
        while at < length && self.text[at..].chars().next().is_some_and(is_word) {
            at = self.next(at);
        }
        at
    }

    pub fn left(&mut self, extend: bool) {
        // With something selected, an arrow goes to its edge.
        let to = if self.has_selection() && !extend { self.selection().start } else { self.previous(self.head) };
        self.move_to(to, extend);
    }

    pub fn right(&mut self, extend: bool) {
        let to = if self.has_selection() && !extend { self.selection().end } else { self.next(self.head) };
        self.move_to(to, extend);
    }

    pub fn word_left(&mut self, extend: bool) {
        self.move_to(self.previous_word(self.head), extend);
    }

    pub fn word_right(&mut self, extend: bool) {
        self.move_to(self.next_word(self.head), extend);
    }

    /// The start of the line's text; pressed again there, the start of the line.
    pub fn home(&mut self, extend: bool) {
        let line = self.line_of(self.head);
        let start = self.line_start(line);
        let text = start + self.line(line).len() - self.line(line).trim_start().len();
        self.move_to(if self.head == text { start } else { text }, extend);
    }

    pub fn end(&mut self, extend: bool) {
        self.move_to(self.line_end(self.line_of(self.head)), extend);
    }

    pub fn column(&self, offset: usize) -> usize {
        self.text[self.line_start(self.line_of(offset))..offset].chars().count()
    }

    fn at_column(&self, line: usize, column: usize) -> usize {
        let text = self.line(line);
        self.line_start(line) + text.char_indices().nth(column).map_or(text.len(), |(at, _)| at)
    }

    /// Up or down by lines, keeping to the column the run began in.
    pub fn vertical(&mut self, lines: isize, extend: bool) {
        let line = self.line_of(self.head) as isize;
        let goal = self.goal.unwrap_or_else(|| self.column(self.head));
        let target = line + lines;
        let to = if target < 0 {
            0
        } else if target >= self.line_count() as isize {
            self.text.len()
        } else {
            self.at_column(target as usize, goal)
        };
        self.move_to(to, extend);
        self.goal = Some(goal);
    }

    pub fn document_start(&mut self, extend: bool) {
        self.move_to(0, extend);
    }

    pub fn document_end(&mut self, extend: bool) {
        self.move_to(self.text.len(), extend);
    }

    // MARK: Changing

    fn break_typing(&mut self) {
        if let Some(last) = self.undo.last_mut() {
            last.typed = false;
        }
    }

    fn apply(&mut self, at: usize, removed: usize, inserted: &str) {
        let end = at + removed;
        self.text.replace_range(at..end, inserted);
        let low = self.starts.partition_point(|start| *start <= at);
        let high = self.starts.partition_point(|start| *start <= end);
        self.changed_from = self.changed_from.min(low.saturating_sub(1));
        self.edits += 1;
        let delta = inserted.len() as isize - removed as isize;
        for start in &mut self.starts[high..] {
            *start = (*start as isize + delta) as usize;
        }
        self.starts.splice(low..high, inserted.match_indices('\n').map(|(index, _)| at + index + 1));
    }

    /// Puts `inserted` in place of `range`, the caret after it. `typed` lets the next typed
    /// character join this change.
    pub fn replace(&mut self, range: Range<usize>, inserted: &str, typed: bool) {
        let range = self.floor(range.start.min(self.text.len()))..self.floor(range.end.min(self.text.len()));
        if range.is_empty() && inserted.is_empty() {
            return;
        }
        let before = (self.anchor, self.head);
        let removed = self.text[range.clone()].to_string();
        self.apply(range.start, removed.len(), inserted);
        self.head = range.start + inserted.len();
        self.anchor = self.head;
        self.goal = None;
        self.redo.clear();
        let after = (self.anchor, self.head);
        // A letter typed right after the last one is the same change.
        if let Some(last) = self.undo.last_mut().filter(|last| typed && last.typed) {
            if removed.is_empty() && last.at + last.inserted.len() == range.start && !inserted.contains('\n') {
                last.inserted.push_str(inserted);
                last.after = after;
                return;
            }
        }
        self.undo.push(Change { at: range.start, removed, inserted: inserted.to_string(), before, after, typed });
    }

    /// What typing does: over the selection.
    pub fn insert(&mut self, text: &str) {
        self.replace(self.selection(), text, !text.contains('\n') && !self.has_selection());
    }

    /// Return: a new line that begins where this one's text does.
    pub fn newline(&mut self) {
        let selection = self.selection();
        let line = self.line_of(selection.start);
        let before = &self.text[self.line_start(line)..selection.start];
        let indent: String = before.chars().take_while(|ch| *ch == ' ' || *ch == '\t').collect();
        self.replace(selection, &format!("\n{indent}"), false);
    }

    pub fn backspace(&mut self) {
        if self.has_selection() {
            return self.replace(self.selection(), "", false);
        }
        let start = self.line_start(self.line_of(self.head));
        let before = &self.text[start..self.head];
        // In an indentation made of spaces, back to the tab stop before.
        let to = if !before.is_empty() && before.bytes().all(|byte| byte == b' ') && self.indent != "\t" {
            let width = self.indent.len();
            self.head - ((before.len() - 1) % width + 1)
        } else {
            self.previous(self.head)
        };
        self.replace(to..self.head, "", false);
    }

    pub fn delete(&mut self) {
        let range = if self.has_selection() { self.selection() } else { self.head..self.next(self.head) };
        self.replace(range, "", false);
    }

    pub fn delete_word_left(&mut self) {
        let range = if self.has_selection() { self.selection() } else { self.previous_word(self.head)..self.head };
        self.replace(range, "", false);
    }

    pub fn delete_to_line_start(&mut self) {
        let range = if self.has_selection() { self.selection() } else { self.line_start(self.line_of(self.head))..self.head };
        self.replace(range, "", false);
    }

    /// The lines the selection touches, as one range of whole lines without the last newline.
    fn selected_lines(&self) -> (usize, usize) {
        let selection = self.selection();
        let first = self.line_of(selection.start);
        let mut last = self.line_of(selection.end);
        // A selection that ends at the start of a line does not touch that line.
        if last > first && selection.end == self.line_start(last) {
            last -= 1;
        }
        (first, last)
    }

    /// Tab: indentation where the caret is, or every selected line moved in.
    pub fn tab(&mut self) {
        let (first, last) = self.selected_lines();
        if first == last {
            let unit = if self.indent == "\t" {
                "\t".to_string()
            } else {
                // To the next tab stop.
                let column = self.column(self.selection().start);
                " ".repeat(self.indent.len() - column % self.indent.len())
            };
            return self.replace(self.selection(), &unit, false);
        }
        let indent = self.indent;
        self.reline(first, last, |line| if line.is_empty() { String::new() } else { format!("{indent}{line}") });
    }

    /// Shift-Tab: every selected line moved out by one step, as far as it is indented.
    pub fn outdent(&mut self) {
        let (first, last) = self.selected_lines();
        let width = self.indent.len();
        self.reline(first, last, |line| {
            if let Some(rest) = line.strip_prefix('\t') {
                rest.to_string()
            } else {
                let spaces = line.bytes().take(width.max(1)).take_while(|byte| *byte == b' ').count();
                line[spaces..].to_string()
            }
        });
    }

    /// Rewrites whole lines in one change and leaves them selected.
    fn reline(&mut self, first: usize, last: usize, each: impl Fn(&str) -> String) {
        let range = self.line_start(first)..self.line_end(last);
        let rewritten: Vec<String> = self.text[range.clone()]
            .split('\n')
            .map(|line| {
                let (body, ending) = line.strip_suffix('\r').map_or((line, ""), |body| (body, "\r"));
                format!("{}{ending}", each(body))
            })
            .collect();
        let rewritten = rewritten.join("\n");
        if rewritten == self.text[range.clone()] {
            return;
        }
        let start = range.start;
        self.replace(range, &rewritten, false);
        self.anchor = start;
        self.head = start + rewritten.len();
        if let Some(last) = self.undo.last_mut() {
            last.after = (self.anchor, self.head);
        }
    }

    // MARK: Taking back

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(mut change) = self.undo.pop() else { return false };
        self.apply(change.at, change.inserted.len(), &change.removed.clone());
        (self.anchor, self.head) = change.before;
        self.goal = None;
        change.typed = false;
        self.redo.push(change);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(change) = self.redo.pop() else { return false };
        self.apply(change.at, change.removed.len(), &change.inserted.clone());
        (self.anchor, self.head) = change.after;
        self.goal = None;
        self.undo.push(change);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(buffer: &Buffer) -> Vec<&str> {
        (0..buffer.line_count()).map(|line| buffer.line(line)).collect()
    }

    #[test]
    fn the_first_changed_line_is_remembered_until_it_is_asked_for() {
        let mut buffer = Buffer::new("one\ntwo\nthree\nfour");
        assert_eq!(buffer.take_changed_from(), None);
        // Two edits, the lower one first: the higher line is the one that counts.
        buffer.replace(14..14, "!", true);
        buffer.replace(5..6, "W", false);
        assert_eq!(buffer.take_changed_from(), Some(1));
        assert_eq!(buffer.take_changed_from(), None);
        // Taking a change back changes its line again; a file read again changes every line.
        buffer.undo();
        assert_eq!(buffer.take_changed_from(), Some(1));
        buffer.reset("other");
        assert_eq!(buffer.take_changed_from(), Some(0));
    }

    #[test]
    fn line_starts_follow_every_change_without_a_recount() {
        let mut buffer = Buffer::new("one\ntwo\nthree");
        assert_eq!(lines(&buffer), ["one", "two", "three"]);
        buffer.replace(4..7, "2\n2b\n2c", false);
        assert_eq!(buffer.text(), "one\n2\n2b\n2c\nthree");
        assert_eq!(buffer.starts, starts_of(buffer.text()));
        // Taking lines out, the newline of the first included.
        buffer.replace(4..9, "", false);
        assert_eq!(buffer.text(), "one\n2c\nthree");
        assert_eq!(buffer.starts, starts_of(buffer.text()));
        buffer.replace(0..buffer.text().len(), "", false);
        assert_eq!((buffer.line_count(), buffer.line(0)), (1, ""));
        // A CRLF file's lines end before the return.
        let windows = Buffer::new("a\r\nb\r\n");
        assert_eq!(lines(&windows), ["a", "b", ""]);
        assert_eq!((windows.line_of(0), windows.line_of(3), windows.line_of(6)), (0, 1, 2));
    }

    #[test]
    fn typing_joins_into_one_change_and_undo_takes_it_back_whole() {
        let mut buffer = Buffer::new("fn main() {}\n");
        buffer.move_to(11, false);
        for letter in ["r", "u", "n", "(", ")"] {
            buffer.insert(letter);
        }
        assert_eq!(buffer.text(), "fn main() {run()}\n");
        assert!(buffer.undo());
        assert_eq!((buffer.text(), buffer.head), ("fn main() {}\n", 11));
        assert!(buffer.redo());
        assert_eq!((buffer.text(), buffer.head), ("fn main() {run()}\n", 16));
        // Moving the caret ends the run: the next letters are their own change.
        buffer.move_to(0, false);
        buffer.insert("p");
        buffer.insert("ub ");
        assert!(buffer.undo());
        assert_eq!(buffer.text(), "fn main() {run()}\n");
        assert!(buffer.undo());
        assert!(!buffer.undo());
        assert_eq!(buffer.text(), "fn main() {}\n");
    }

    #[test]
    fn return_keeps_the_indentation_and_backspace_goes_back_a_tab_stop() {
        let mut buffer = Buffer::new("    let a = 1;");
        buffer.document_end(false);
        buffer.newline();
        assert_eq!(buffer.text(), "    let a = 1;\n    ");
        buffer.insert("    ");
        buffer.backspace();
        assert_eq!(buffer.text(), "    let a = 1;\n    ");
        buffer.backspace();
        buffer.backspace();
        assert_eq!(buffer.text(), "    let a = 1;");
        // Tab goes to the next stop from wherever the caret is.
        buffer.move_to(6, false);
        buffer.tab();
        assert_eq!(buffer.text(), "    le  t a = 1;");
        // A file that indents with tabs gets tabs.
        let mut tabbed = Buffer::new("a {\n\tb\n}");
        assert_eq!(tabbed.indent, "\t");
        tabbed.move_to(6, false);
        tabbed.newline();
        assert_eq!(tabbed.text(), "a {\n\tb\n\t\n}");
    }

    #[test]
    fn tab_and_shift_tab_move_every_selected_line() {
        let mut buffer = Buffer::new("a\nb\n\nc\nd");
        buffer.select(0..6);
        buffer.tab();
        assert_eq!(buffer.text(), "    a\n    b\n\n    c\nd");
        assert_eq!(buffer.selected_text(), "    a\n    b\n\n    c");
        buffer.outdent();
        assert_eq!(buffer.text(), "a\nb\n\nc\nd");
        buffer.undo();
        assert_eq!(buffer.text(), "    a\n    b\n\n    c\nd");
    }

    #[test]
    fn the_caret_moves_by_characters_words_and_lines() {
        let mut buffer = Buffer::new("let café = \"é\";\nab\n\nlonger line");
        buffer.word_right(false);
        assert_eq!(buffer.head, 3);
        buffer.word_right(false);
        assert_eq!(&buffer.text()[..buffer.head], "let café");
        buffer.word_left(true);
        assert_eq!(buffer.selected_text(), "café");
        // An arrow with a selection goes to its edge.
        buffer.right(false);
        assert_eq!(&buffer.text()[..buffer.head], "let café");
        // Down keeps the column through a shorter line and an empty one.
        buffer.vertical(1, false);
        assert_eq!(buffer.column(buffer.head), 2);
        buffer.vertical(1, false);
        assert_eq!(buffer.column(buffer.head), 0);
        buffer.vertical(1, false);
        assert_eq!((buffer.line_of(buffer.head), buffer.column(buffer.head)), (3, 8));
        buffer.vertical(1, false);
        assert_eq!(buffer.head, buffer.text().len());
        // Home goes to the text, then to the margin.
        let mut indented = Buffer::new("    x = 1");
        indented.document_end(false);
        indented.home(false);
        assert_eq!(indented.head, 4);
        indented.home(false);
        assert_eq!(indented.head, 0);
        // A word under a double click, and a line under a triple.
        assert_eq!(&buffer.text()[buffer.word_at(5)], "café");
        assert_eq!(&buffer.text()[buffer.line_range(18)], "ab\n");
    }

    #[test]
    fn deleting_takes_the_selection_or_what_is_beside_the_caret() {
        let mut buffer = Buffer::new("one two\r\nthree");
        buffer.move_to(7, false);
        buffer.delete();
        assert_eq!(buffer.text(), "one twothree");
        buffer.delete_word_left();
        assert_eq!(buffer.text(), "one three");
        buffer.document_end(false);
        buffer.delete_to_line_start();
        assert_eq!(buffer.text(), "");
        buffer.insert("héllo");
        buffer.backspace();
        buffer.backspace();
        buffer.backspace();
        buffer.backspace();
        assert_eq!(buffer.text(), "h");
    }
}

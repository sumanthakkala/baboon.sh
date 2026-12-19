//! The stash composer's formatting, as edits of Markdown text: what a button or a shortcut does
//! to the text and the selection. Pure, so what ⌘B does to "a **b** c" is a test, not a hope.
//!
//! Slack's shortcuts, Slack's behaviour: a format applied to a selection wraps it, applied again
//! takes it off; with nothing selected the markers go in with the cursor between them; a line
//! format (a list, a quote) goes on every line the selection touches.
//!
//! Places in the text are byte offsets on character boundaries, as the app's text fields count.

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    Bold,
    Italic,
    Strikethrough,
    Link,
    OrderedList,
    BulletList,
    Quote,
    Code,
    CodeBlock,
}

/// The modifier keys held with a key, for telling a format's shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Keys {
    pub command: bool,
    pub shift: bool,
    pub option: bool,
    pub control: bool,
}

impl Format {
    pub const ALL: [Format; 9] = [
        Format::Bold,
        Format::Italic,
        Format::Strikethrough,
        Format::Link,
        Format::OrderedList,
        Format::BulletList,
        Format::Quote,
        Format::Code,
        Format::CodeBlock,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Format::Bold => "Bold",
            Format::Italic => "Italic",
            Format::Strikethrough => "Strikethrough",
            Format::Link => "Link",
            Format::OrderedList => "Numbered list",
            Format::BulletList => "Bulleted list",
            Format::Quote => "Quote",
            Format::Code => "Code",
            Format::CodeBlock => "Code block",
        }
    }

    /// Slack's shortcut, for the tooltip.
    pub fn shortcut(self) -> &'static str {
        match self {
            Format::Bold => "⌘B",
            Format::Italic => "⌘I",
            Format::Strikethrough => "⌘⇧X",
            Format::Link => "⌘⇧U",
            Format::OrderedList => "⌘⇧7",
            Format::BulletList => "⌘⇧8",
            Format::Quote => "⌘⇧9",
            Format::Code => "⌘⇧C",
            Format::CodeBlock => "⌘⌥⇧C",
        }
    }

    /// The format a key equivalent stands for, if any.
    pub fn for_key(characters: &str, keys: Keys) -> Option<Format> {
        if keys.control || !keys.command {
            return None;
        }
        let key = characters.to_lowercase();
        match (key.as_str(), keys.shift, keys.option) {
            ("b", false, false) => Some(Format::Bold),
            ("i", false, false) => Some(Format::Italic),
            ("x", true, false) => Some(Format::Strikethrough),
            ("u", true, false) => Some(Format::Link),
            ("7" | "&", true, false) => Some(Format::OrderedList),
            ("8" | "*", true, false) => Some(Format::BulletList),
            ("9" | "(", true, false) => Some(Format::Quote),
            ("c", true, false) => Some(Format::Code),
            ("c" | "ç", true, true) => Some(Format::CodeBlock),
            _ => None,
        }
    }
}

/// One replacement: what to put where, and where the selection ends up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    pub range: Range<usize>,
    pub replacement: String,
    pub selection: Range<usize>,
}

impl TextEdit {
    /// The text with the edit applied.
    pub fn applied(&self, text: &str) -> String {
        format!("{}{}{}", &text[..self.range.start], self.replacement, &text[self.range.end..])
    }
}

fn caret(at: usize) -> Range<usize> {
    at..at
}

/// A selection handed in from outside, made safe: inside the text, in order, on boundaries.
fn clamped(text: &str, selection: Range<usize>) -> Range<usize> {
    let snap = |mut at: usize| {
        at = at.min(text.len());
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    let (start, end) = (snap(selection.start.min(selection.end)), snap(selection.start.max(selection.end)));
    start..end
}

pub fn apply(format: Format, text: &str, selection: Range<usize>) -> TextEdit {
    let selection = clamped(text, selection);
    match format {
        Format::Bold => wrap(text, selection, "**"),
        Format::Italic => wrap(text, selection, "_"),
        Format::Strikethrough => wrap(text, selection, "~~"),
        Format::Code => wrap(text, selection, "`"),
        Format::Link => link(text, selection),
        Format::BulletList => prefix_lines(text, selection, LineKind::Bullet),
        Format::OrderedList => prefix_lines(text, selection, LineKind::Ordered),
        Format::Quote => prefix_lines(text, selection, LineKind::Quote),
        Format::CodeBlock => fence(text, selection),
    }
}

// MARK: Inline

pub fn wrap(text: &str, selection: Range<usize>, marker: &str) -> TextEdit {
    let m = marker.len();
    let mut sel = clamped(text, selection);
    let before = |at: usize| at >= m && text.get(at - m..at) == Some(marker);
    let after = |at: usize| text.get(at..at + m) == Some(marker);
    if sel.is_empty() {
        // Between an empty pair: take the pair away again.
        if before(sel.start) && after(sel.start) {
            return TextEdit { range: sel.start - m..sel.start + m, replacement: String::new(), selection: caret(sel.start - m) };
        }
        return TextEdit { range: sel.clone(), replacement: format!("{marker}{marker}"), selection: caret(sel.start + m) };
    }
    // Markdown will not open a marker before a space or close one after it: whitespace at
    // either end of the selection (a double-click takes the space after a word) stays outside.
    let chosen = &text[sel.clone()];
    sel.start += chosen.len() - chosen.trim_start().len();
    sel.end -= chosen.len() - chosen.trim_end().len();
    if sel.start >= sel.end {
        return TextEdit { range: caret(sel.start), replacement: format!("{marker}{marker}"), selection: caret(sel.start + m) };
    }
    let selected = &text[sel.clone()];
    // The markers are inside the selection: take them off.
    if selected.len() > 2 * m && selected.starts_with(marker) && selected.ends_with(marker) {
        let stripped = &selected[m..selected.len() - m];
        return TextEdit { range: sel.clone(), replacement: stripped.to_string(), selection: sel.start..sel.start + stripped.len() };
    }
    // The markers are just outside it: take them off.
    if before(sel.start) && after(sel.end) {
        return TextEdit { range: sel.start - m..sel.end + m, replacement: selected.to_string(), selection: sel.start - m..sel.end - m };
    }
    TextEdit { range: sel.clone(), replacement: format!("{marker}{selected}{marker}"), selection: sel.start + m..sel.end + m }
}

pub fn link(text: &str, selection: Range<usize>) -> TextEdit {
    let selection = clamped(text, selection);
    let trimmed = text[selection.clone()].trim();
    if looks_like_url(trimmed) {
        // A pasted address: it is both the text and the target; the text is selected to rename.
        return TextEdit {
            range: selection.clone(),
            replacement: format!("[{trimmed}]({trimmed})"),
            selection: selection.start + 1..selection.start + 1 + trimmed.len(),
        };
    }
    let label = if trimmed.is_empty() { "text" } else { trimmed };
    let replacement = format!("[{label}](url)");
    if trimmed.is_empty() {
        // Nothing selected: the label is selected, to be typed over.
        return TextEdit { range: selection.clone(), replacement, selection: selection.start + 1..selection.start + 1 + label.len() };
    }
    // Text selected: the address is what is still to be written.
    let address = selection.start + label.len() + 3;
    TextEdit { range: selection, replacement, selection: address..address + 3 }
}

pub fn looks_like_url(text: &str) -> bool {
    if text.is_empty() || text.contains(char::is_whitespace) {
        return false;
    }
    let Some((scheme, rest)) = text.split_once(':') else { return false };
    match scheme.to_lowercase().as_str() {
        "mailto" | "file" => true,
        "http" | "https" => rest.strip_prefix("//").is_some_and(|host| !host.is_empty() && !host.starts_with('/')),
        _ => false,
    }
}

// MARK: Lines

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Bullet,
    Ordered,
    Quote,
}

/// How long a numbered item's marker is ("12. " is four), when the line starts with one.
fn ordered_prefix(line: &str) -> Option<usize> {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    (digits > 0 && line[digits..].starts_with(". ")).then_some(digits + 2)
}

fn prefix_of(line: &str, kind: LineKind) -> Option<usize> {
    match kind {
        LineKind::Bullet => (line.starts_with("- ") || line.starts_with("* ")).then_some(2),
        LineKind::Quote if line.starts_with("> ") => Some(2),
        LineKind::Quote => (line == ">").then_some(1),
        LineKind::Ordered => ordered_prefix(line),
    }
}

/// The whole lines a span touches, the last one's line break included.
fn line_range(text: &str, span: &Range<usize>) -> Range<usize> {
    let start = text[..span.start].rfind('\n').map_or(0, |at| at + 1);
    // The line holding the span's last character; a cursor's own line.
    let last = if span.is_empty() { span.start } else { span.end - 1 };
    let end = text[last..].find('\n').map_or(text.len(), |at| last + at + 1);
    start..end
}

pub fn prefix_lines(text: &str, selection: Range<usize>, kind: LineKind) -> TextEdit {
    let selection = clamped(text, selection);
    let mut span = selection.clone();
    // A selection that ends at the very start of a line does not take that line.
    if !span.is_empty() && text.as_bytes()[span.end - 1] == b'\n' {
        span.end -= 1;
    }
    let block = line_range(text, &span);
    let mut body = &text[block.clone()];
    let trailing_newline = body.ends_with('\n');
    if trailing_newline {
        body = &body[..body.len() - 1];
    }
    let lines: Vec<&str> = body.split('\n').collect();
    let mut marked = lines.iter().filter(|line| !line.is_empty()).peekable();
    let removing = marked.peek().is_some() && marked.all(|line| prefix_of(line, kind).is_some());
    let mut out: Vec<String> = Vec::new();
    let mut number = 1;
    for line in &lines {
        if removing {
            out.push(line[prefix_of(line, kind).unwrap_or(0)..].to_string());
        } else if line.is_empty() && lines.len() > 1 {
            out.push(String::new());
        } else {
            // A line already in another kind of list changes kind rather than taking two.
            let mut bare = *line;
            for other in [LineKind::Bullet, LineKind::Ordered, LineKind::Quote] {
                if other != kind {
                    if let Some(cut) = prefix_of(bare, other) {
                        bare = &bare[cut..];
                    }
                }
            }
            match kind {
                LineKind::Bullet => out.push(format!("- {bare}")),
                LineKind::Quote => out.push(format!("> {bare}")),
                LineKind::Ordered => {
                    out.push(format!("{number}. {bare}"));
                    number += 1;
                }
            }
        }
    }
    let joined = out.join("\n");
    let new_length = joined.len();
    let new_selection = if selection.is_empty() && lines.len() == 1 {
        // A cursor keeps its place in the line's text, the marker added or taken before it.
        let moved = selection.start as isize + new_length as isize - body.len() as isize;
        caret((moved.max(block.start as isize) as usize).min(block.start + new_length))
    } else {
        block.start..block.start + new_length
    };
    TextEdit { range: block, replacement: joined + if trailing_newline { "\n" } else { "" }, selection: new_selection }
}

pub fn fence(text: &str, selection: Range<usize>) -> TextEdit {
    let selection = clamped(text, selection);
    let at_line_start = selection.start == 0 || text.as_bytes()[selection.start - 1] == b'\n';
    let lead = if at_line_start { "" } else { "\n" };
    if selection.is_empty() {
        let inside = selection.start + lead.len() + 4;
        return TextEdit { range: selection, replacement: format!("{lead}```\n\n```"), selection: caret(inside) };
    }
    let selected = &text[selection.clone()];
    if selected.len() >= 8 && selected.starts_with("```\n") && selected.ends_with("\n```") {
        let inner = &selected[4..selected.len() - 4];
        return TextEdit {
            range: selection.clone(),
            replacement: inner.to_string(),
            selection: selection.start..selection.start + inner.len(),
        };
    }
    let inside = selection.start + lead.len() + 4;
    TextEdit { range: selection, replacement: format!("{lead}```\n{selected}\n```"), selection: inside..inside + selected.len() }
}

// MARK: A new line

/// Shift-Return inside a list or a quote: the next line carries the marker on (the next
/// number, for a numbered list); on an item left empty, the marker goes and the list ends.
pub fn newline(text: &str, selection: Range<usize>) -> TextEdit {
    let selection = clamped(text, selection);
    let line_range = line_range(text, &caret(selection.start));
    let line = text[line_range.clone()].strip_suffix('\n').unwrap_or(&text[line_range.clone()]);
    let carried: Option<(&str, String)> = if line.starts_with("- ") || line.starts_with("* ") {
        Some((&line[..2], line[..2].to_string()))
    } else if line.starts_with("> ") {
        Some(("> ", "> ".to_string()))
    } else {
        ordered_prefix(line).map(|length| {
            let number: u64 = line[..length - 2].parse().unwrap_or(0);
            (&line[..length], format!("{}. ", number + 1))
        })
    };
    let Some((marker, next)) = carried else {
        return TextEdit { range: selection.clone(), replacement: "\n".into(), selection: caret(selection.start + 1) };
    };
    if line == marker {
        // An empty item: the list ends here; the marker goes and the line stays.
        return TextEdit {
            range: line_range.start..line_range.start + marker.len(),
            replacement: String::new(),
            selection: caret(line_range.start),
        };
    }
    let insert = format!("\n{next}");
    let after = selection.start + insert.len();
    TextEdit { range: selection, replacement: insert, selection: caret(after) }
}

// MARK: Styling as it is typed

/// How a stretch of the composer's text is drawn. Only the look changes; the text is the
/// message exactly as it will be kept, markers and all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Style {
    /// A fenced block: monospaced, on a quiet ground.
    CodeBlock,
    /// Inline code: monospaced, on a quiet ground, in its own colour.
    Code,
    Bold,
    Italic,
    Strike,
    /// A marker, or a link's address: there, but quiet.
    Quiet,
    /// A link's words: the accent, underlined.
    LinkText,
    /// A list's or a quote's marker at the start of a line: the accent.
    LineMarker,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Styled {
    pub range: Range<usize>,
    pub style: Style,
}

/// A composer holds a message, not a document: past this many bytes the text is left plain,
/// so a large paste never costs a restyle per keystroke.
pub const STYLE_LIMIT: usize = 20_000;

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The stretches of `text` that are drawn as something other than plain words, in the order
/// they are laid on: a later one adds to an earlier one where they overlap.
pub fn styles(text: &str) -> Vec<Styled> {
    let mut out: Vec<Styled> = Vec::new();
    if text.len() > STYLE_LIMIT {
        return out;
    }
    let mut code: Vec<Range<usize>> = Vec::new();

    // Fenced blocks: from a line that opens with ``` to a line that is ``` alone, or the end.
    let mut at = 0;
    while at < text.len() {
        let line_end = text[at..].find('\n').map_or(text.len(), |found| at + found);
        if text[at..line_end].starts_with("```") && line_end < text.len() {
            let mut scan = line_end + 1;
            let mut close = text.len();
            loop {
                let end = text[scan..].find('\n').map_or(text.len(), |found| scan + found);
                let line = &text[scan..end];
                if line.starts_with("```") && line[3..].trim().is_empty() {
                    close = end;
                    break;
                }
                if end >= text.len() {
                    break;
                }
                scan = end + 1;
            }
            out.push(Styled { range: at..close, style: Style::CodeBlock });
            code.push(at..close);
            at = (close + 1).min(text.len());
            continue;
        }
        at = line_end + 1;
    }
    let free = |range: &Range<usize>, code: &[Range<usize>]| !code.iter().any(|taken| taken.start < range.end && range.start < taken.end);

    // Inline code: a pair of backticks on one line with something between.
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'`' {
            let rest = &text[at + 1..];
            let stop = rest.find(['`', '\n']);
            if let Some(length) = stop.filter(|length| *length > 0 && rest.as_bytes()[*length] == b'`') {
                let range = at..at + length + 2;
                if free(&range, &code) {
                    out.push(Styled { range: range.clone(), style: Style::Code });
                    code.push(range.clone());
                }
                at = range.end;
                continue;
            }
        }
        at += 1;
    }

    let char_after = |at: usize| text[at..].chars().next();
    let char_before = |at: usize| text[..at].chars().next_back();
    // A pair of two-character markers around words that touch them: bold, struck through.
    let paired = |marker: &str, style: Style, out: &mut Vec<Styled>| {
        let mut at = 0;
        while let Some(found) = text[at..].find(marker) {
            let open = at + found;
            let inner_start = open + marker.len();
            let line_end = text[inner_start..].find('\n').map_or(text.len(), |length| inner_start + length);
            let mut matched = None;
            if char_after(inner_start).is_some_and(|c| !c.is_whitespace()) {
                // The nearest closing pair with a word right before it.
                let mut from = inner_start + char_after(inner_start).map_or(0, char::len_utf8);
                while let Some(next) = text[from..line_end].find(marker) {
                    let close = from + next;
                    if char_before(close).is_some_and(|c| !c.is_whitespace()) {
                        matched = Some(close);
                        break;
                    }
                    from = close + 1;
                }
            }
            match matched {
                Some(close) => {
                    let whole = open..close + marker.len();
                    if free(&whole, &code) {
                        out.push(Styled { range: inner_start..close, style });
                        out.push(Styled { range: open..inner_start, style: Style::Quiet });
                        out.push(Styled { range: close..whole.end, style: Style::Quiet });
                    }
                    at = whole.end;
                }
                None => at = open + 1,
            }
        }
    };
    paired("**", Style::Bold, &mut out);

    // Italic: one _ or * each side, words touching them inside, no word touching them outside.
    let mut at = 0;
    while at < bytes.len() {
        let c = bytes[at];
        if (c == b'_' || c == b'*')
            && !char_before(at).is_some_and(|before| is_word(before) || before == '*')
            && char_after(at + 1).is_some_and(|after| !after.is_whitespace() && after != '_' && after != '*')
        {
            let rest = &text[at + 1..];
            if let Some(length) = rest.find(['_', '*', '\n']).filter(|length| rest.as_bytes()[*length] != b'\n') {
                let close = at + 1 + length;
                let whole = at..close + 1;
                if char_before(close).is_some_and(|before| !before.is_whitespace())
                    && !char_after(close + 1).is_some_and(|after| is_word(after) || after == '*')
                    && free(&whole, &code)
                {
                    out.push(Styled { range: at + 1..close, style: Style::Italic });
                    out.push(Styled { range: at..at + 1, style: Style::Quiet });
                    out.push(Styled { range: close..close + 1, style: Style::Quiet });
                    at = whole.end;
                    continue;
                }
            }
        }
        at += 1;
    }
    paired("~~", Style::Strike, &mut out);

    // Links: [words](address).
    let mut at = 0;
    while let Some(found) = text[at..].find('[') {
        let open = at + found;
        at = open + 1;
        let rest = &text[open + 1..];
        let Some(label) = rest.find([']', '\n']).filter(|length| *length > 0 && rest.as_bytes()[*length] == b']') else { continue };
        let target_start = open + 1 + label + 2;
        if !text[open + 1 + label + 1..].starts_with('(') {
            continue;
        }
        let target = &text[target_start..];
        let Some(length) =
            target.find(|c: char| c == ')' || c.is_whitespace()).filter(|length| *length > 0 && target.as_bytes()[*length] == b')')
        else {
            continue;
        };
        let whole = open..target_start + length + 1;
        if free(&whole, &code) {
            out.push(Styled { range: open + 1..open + 1 + label, style: Style::LinkText });
            out.push(Styled { range: target_start..target_start + length, style: Style::Quiet });
        }
        at = whole.end;
    }

    // A list's or a quote's marker at the start of a line.
    let mut at = 0;
    while at <= text.len() {
        let line_end = text[at..].find('\n').map_or(text.len(), |found| at + found);
        let line = &text[at..line_end];
        let indent = line.len() - line.trim_start().len();
        let item = &line[indent..];
        let length = if line.starts_with('>') {
            Some(if line.starts_with("> ") { 2 } else { 1 })
        } else if item.starts_with("- ") || item.starts_with("* ") {
            Some(indent + 2)
        } else {
            ordered_prefix(item).map(|length| indent + length)
        };
        if let Some(length) = length {
            let range = at..at + length;
            if free(&range, &code) {
                out.push(Styled { range, style: Style::LineMarker });
            }
        }
        if line_end >= text.len() {
            break;
        }
        at = line_end + 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A place counted in characters, as the tests are written, to the byte the code counts.
    fn byte(text: &str, chars: usize) -> usize {
        text.char_indices().nth(chars).map_or(text.len(), |(at, _)| at)
    }

    fn run(format: Format, text: &str, location: usize, length: usize) -> (String, Range<usize>) {
        let edit = apply(format, text, byte(text, location)..byte(text, location + length));
        (edit.applied(text), edit.selection)
    }

    #[test]
    fn inline_formats_wrap_and_unwrap() {
        assert_eq!(run(Format::Bold, "a word b", 2, 4).0, "a **word** b");
        assert_eq!(run(Format::Bold, "a **word** b", 4, 4).0, "a word b", "applied again, it comes off");
        assert_eq!(run(Format::Bold, "a **word** b", 2, 8).0, "a word b", "markers inside the selection come off too");
        assert_eq!(run(Format::Italic, "a word b", 2, 5).0, "a _word_ b", "the space a double-click takes stays outside");
        assert_eq!(run(Format::Strikethrough, "x", 0, 1).0, "~~x~~");
        let empty = run(Format::Code, "ab", 1, 0);
        assert_eq!(empty, ("a``b".to_string(), 2..2), "the cursor between the markers");
        assert_eq!(run(Format::Code, "a``b", 2, 0).0, "ab", "an empty pair toggles away");
        assert_eq!(run(Format::Bold, "é 😀 x", 2, 1).0, "é **😀** x", "places are bytes, on character boundaries");
        // The selection after wrapping is the words, so the same key takes it off again.
        let (text, selection) = run(Format::Bold, "a word b", 2, 4);
        assert_eq!(&text[selection.clone()], "word");
        assert_eq!(apply(Format::Bold, &text, selection).applied(&text), "a word b");
        // Only whitespace selected: an empty pair, the cursor inside.
        assert_eq!(run(Format::Bold, "a   b", 1, 3), ("a   ****b".to_string(), 6..6));
    }

    #[test]
    fn links() {
        let url = run(Format::Link, "see https://example.com now", 4, 19);
        assert_eq!(url.0, "see [https://example.com](https://example.com) now");
        assert_eq!(&url.0[url.1], "https://example.com", "the words are selected, to rename");
        let text = run(Format::Link, "the docs", 4, 4);
        assert_eq!(text.0, "the [docs](url)");
        assert_eq!(&text.0[text.1], "url", "the address is what is left to type");
        let nothing = run(Format::Link, "", 0, 0);
        assert_eq!(&nothing.0[nothing.1], "text");
        assert!(looks_like_url("mailto:someone@example.com") && looks_like_url("file:///tmp/a"));
        assert!(!looks_like_url("https://") && !looks_like_url("docs") && !looks_like_url("ftp://example.com") && !looks_like_url("a b"));
    }

    #[test]
    fn line_formats_go_on_every_line_and_come_off() {
        assert_eq!(run(Format::BulletList, "one\ntwo\nthree", 0, 7).0, "- one\n- two\nthree", "only the lines the selection touches");
        assert_eq!(run(Format::BulletList, "- one\n- two", 0, 11).0, "one\ntwo");
        assert_eq!(run(Format::OrderedList, "a\nb\nc", 0, 5).0, "1. a\n2. b\n3. c");
        assert_eq!(run(Format::OrderedList, "- a\n- b", 0, 7).0, "1. a\n2. b", "a list changes kind rather than taking two markers");
        assert_eq!(run(Format::Quote, "hi", 1, 0), ("> hi".to_string(), 3..3), "the cursor keeps its place in the words");
        assert_eq!(run(Format::BulletList, "a\nb\n", 0, 2).0, "- a\nb\n", "a selection ending at a line's start does not take that line");
        // A blank line between items is left blank, and the numbering goes on past it.
        assert_eq!(run(Format::OrderedList, "a\n\nb", 0, 4).0, "1. a\n\n2. b");
        // A cursor in the last, empty line of a text.
        assert_eq!(run(Format::BulletList, "a\n", 2, 0), ("a\n- ".to_string(), 4..4));
        assert_eq!(run(Format::Quote, "> hi", 3, 0), ("hi".to_string(), 1..1));
    }

    #[test]
    fn code_blocks_and_new_lines_in_lists() {
        assert_eq!(run(Format::CodeBlock, "let x", 0, 5).0, "```\nlet x\n```");
        assert_eq!(run(Format::CodeBlock, "```\nlet x\n```", 0, 13).0, "let x");
        assert_eq!(run(Format::CodeBlock, "say", 3, 0), ("say\n```\n\n```".to_string(), 8..8), "a fence starts on a line of its own");

        let new = |text: &str, at: usize| newline(text, at..at).applied(text);
        assert_eq!(new("- a", 3), "- a\n- ");
        assert_eq!(new("3. a", 4), "3. a\n4. ");
        assert_eq!(new("> said", 6), "> said\n> ");
        assert_eq!(new("- a\n- ", 6), "- a\n", "an empty item ends the list");
        assert_eq!(new("plain", 5), "plain\n");
        assert_eq!(newline("- a", 3..3).selection, 6..6);
    }

    #[test]
    fn slacks_shortcuts() {
        let keys = |shift: bool, option: bool| Keys { command: true, shift, option, control: false };
        assert_eq!(Format::for_key("b", keys(false, false)), Some(Format::Bold));
        assert_eq!(Format::for_key("X", keys(true, false)), Some(Format::Strikethrough));
        assert_eq!(Format::for_key("*", keys(true, false)), Some(Format::BulletList));
        assert_eq!(Format::for_key("c", keys(true, true)), Some(Format::CodeBlock));
        assert_eq!(Format::for_key("c", keys(false, false)), None, "⌘C is still copy");
        assert_eq!(Format::for_key("b", Keys::default()), None, "a plain b is a b");
        assert_eq!(Format::ALL.len(), 9);
        assert!(Format::ALL.iter().all(|format| !format.title().is_empty() && format.shortcut().starts_with('⌘')));
    }

    #[test]
    fn the_styler_finds_what_each_stretch_is_and_leaves_code_alone() {
        let text = "**bold** _it_ `code` [a](http://b) ~~s~~\n- item\n```\nx **no**\n```";
        let found = styles(text);
        let of =
            |style: Style| -> Vec<&str> { found.iter().filter(|one| one.style == style).map(|one| &text[one.range.clone()]).collect() };
        assert_eq!(of(Style::Bold), ["bold"]);
        assert_eq!(of(Style::Italic), ["it"]);
        assert_eq!(of(Style::Code), ["`code`"]);
        assert_eq!(of(Style::Strike), ["s"]);
        assert_eq!(of(Style::LinkText), ["a"]);
        assert_eq!(of(Style::LineMarker), ["- "]);
        assert_eq!(of(Style::CodeBlock), ["```\nx **no**\n```"], "nothing inside a fence is styled");
        assert_eq!(of(Style::Quiet), ["**", "**", "_", "_", "~~", "~~", "http://b"]);
        // An open fence runs to the end; markers that touch no word are not markers.
        assert_eq!(styles("```\nstill typing").len(), 1);
        assert!(styles("2 * 3 * 4 and a ** b ** c and snake_case_name").is_empty());
        assert_eq!(styles("1. one\n> two\n  * three").iter().filter(|one| one.style == Style::LineMarker).count(), 3);
        // A large paste is left plain.
        assert!(styles(&"**a** ".repeat(STYLE_LIMIT)).is_empty());
    }
}

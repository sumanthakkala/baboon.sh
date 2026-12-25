//! Markdown, read into blocks and drawn natively. A page is laid out from the runs the reader
//! cut (each a few blocks), so what is parsed here is always a bounded piece of text.

use crate::theme::{pt, Palette};
use baboon_core::syntax::{Language, Span, State};
use gpui::{
    div, img, prelude::*, AnyElement, App, Div, FontStyle, FontWeight, HighlightStyle, InteractiveText, SharedString, StrikethroughStyle,
    StyledImage, StyledText, UnderlineStyle, Window,
};
use std::ops::Range;
use std::rc::Rc;

/// Opens what a link in a page leads to.
pub type OpenLink = Rc<dyn Fn(&str, &mut Window, &mut App)>;

/// What a block needs of the page it is drawn in. The default is a page whose links are only
/// drawn and whose pictures have no folder to be looked for in.
#[derive(Clone, Default)]
pub struct Page {
    /// Tells this page's texts from every other's on screen.
    pub key: SharedString,
    /// The folder a picture named beside the document is looked for in.
    pub base: Option<String>,
    pub open: Option<OpenLink>,
}

/// The most code in one block that is read for colours; more is drawn plain.
const COLORED_CODE_LIMIT: usize = 64 * 1024;
/// The longest line of a code block that is read for colours.
const COLORED_LINE_LIMIT: usize = 4_000;

/// How a stretch of a line is marked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Bold,
    Italic,
    Code,
    Strike,
    Link,
}

/// A line's text with its marks taken out of it, and where each applied.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Inline {
    pub text: String,
    pub marks: Vec<(Range<usize>, Mark)>,
    /// Where each link goes, by the range of its text.
    pub links: Vec<(Range<usize>, String)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Heading {
        level: usize,
        text: Inline,
    },
    Paragraph(Inline),
    /// A list item: how deep, its marker ("•", "3.", "☐", "☑"), its text.
    Item {
        depth: usize,
        marker: String,
        text: Inline,
    },
    Quote(Inline),
    Code {
        language: String,
        text: String,
        /// Each line's colours, read once with the block; empty for a language not known.
        colors: Vec<Vec<Span>>,
    },
    /// A picture standing as a paragraph of its own: `![alt](source)`, and where it leads
    /// when it is itself a link.
    Image {
        alt: String,
        source: String,
        link: Option<String>,
    },
    Rule,
    Table {
        head: Vec<Inline>,
        rows: Vec<Vec<Inline>>,
    },
}

/// Reads the marks of one line: `**bold**`, `*italic*`, `_italic_`, `` `code` ``,
/// `~~strike~~`, `[text](url)`, `<url>`; a backslash keeps the next character as it is.
pub fn inline(source: &str) -> Inline {
    let mut out = Inline::default();
    let characters: Vec<char> = source.chars().collect();
    // What is open: the mark, the delimiter that closes it, where its text starts.
    let mut open: Vec<(Mark, &'static str, usize)> = Vec::new();
    let at =
        |index: usize, text: &str| text.chars().enumerate().all(|(offset, character)| characters.get(index + offset) == Some(&character));
    let closes_later = |from: usize, delimiter: &str| (from..characters.len()).any(|index| at(index, delimiter));
    let mut index = 0;
    while index < characters.len() {
        let character = characters[index];
        if character == '\\' && index + 1 < characters.len() && characters[index + 1].is_ascii_punctuation() {
            out.text.push(characters[index + 1]);
            index += 2;
            continue;
        }
        // A picture inside a line is drawn as a link to it, by its description.
        if character == '!' && characters.get(index + 1) == Some(&'[') {
            let close = (index + 2..characters.len()).find(|end| characters[*end] == ']');
            if close.is_some_and(|close| characters.get(close + 1) == Some(&'(')) {
                index += 1;
                continue;
            }
        }
        // Code takes everything up to its closing tick as it is.
        if character == '`' {
            if let Some(end) = (index + 1..characters.len()).find(|end| characters[*end] == '`') {
                let start = out.text.len();
                out.text.extend(&characters[index + 1..end]);
                out.marks.push((start..out.text.len(), Mark::Code));
                index = end + 1;
                continue;
            }
        }
        if character == '[' {
            // `[text](url)`: the text may hold marks of its own.
            let close = (index + 1..characters.len()).find(|end| characters[*end] == ']');
            if let Some(close) = close.filter(|close| characters.get(close + 1) == Some(&'(')) {
                if let Some(end) = (close + 2..characters.len()).find(|end| characters[*end] == ')') {
                    let label: String = characters[index + 1..close].iter().collect();
                    let target: String = characters[close + 2..end].iter().collect();
                    let inner = inline(&label);
                    let start = out.text.len();
                    out.text.push_str(&inner.text);
                    out.marks.extend(inner.marks.into_iter().map(|(range, mark)| (range.start + start..range.end + start, mark)));
                    out.marks.push((start..out.text.len(), Mark::Link));
                    out.links.push((start..out.text.len(), target.split_whitespace().next().unwrap_or("").to_string()));
                    index = end + 1;
                    continue;
                }
            }
        }
        if character == '<' {
            if let Some(end) = (index + 1..characters.len()).find(|end| characters[*end] == '>') {
                let target: String = characters[index + 1..end].iter().collect();
                if target.starts_with("http://") || target.starts_with("https://") {
                    let start = out.text.len();
                    out.text.push_str(&target);
                    out.marks.push((start..out.text.len(), Mark::Link));
                    out.links.push((start..out.text.len(), target));
                    index = end + 1;
                    continue;
                }
            }
        }
        let mut matched = false;
        for (delimiter, mark) in [("**", Mark::Bold), ("__", Mark::Bold), ("~~", Mark::Strike), ("*", Mark::Italic), ("_", Mark::Italic)] {
            if !at(index, delimiter) {
                continue;
            }
            let width = delimiter.chars().count();
            if let Some(position) = open.iter().rposition(|(_, closing, _)| *closing == delimiter) {
                // An underscore inside a word is a name, not a mark.
                let (mark, _, start) = open[position];
                open.truncate(position);
                if out.text.len() > start {
                    out.marks.push((start..out.text.len(), mark));
                }
                index += width;
                matched = true;
                break;
            }
            let before_word = characters.get(index + width).is_some_and(|next| !next.is_whitespace());
            let inside_word = delimiter.starts_with('_') && index > 0 && characters[index - 1].is_alphanumeric();
            if before_word && !inside_word && closes_later(index + width, delimiter) {
                open.push((mark, delimiter, out.text.len()));
                index += width;
                matched = true;
                break;
            }
            // Neither opening nor closing: the characters themselves, all of them at once, so
            // that half of a `**` is not then read as a `*`.
            out.text.push_str(delimiter);
            index += width;
            matched = true;
            break;
        }
        if matched {
            continue;
        }
        out.text.push(character);
        index += 1;
    }
    out.marks.sort_by_key(|(range, _)| (range.start, range.end));
    out
}

fn is_rule(line: &str) -> bool {
    let trimmed: String = line.chars().filter(|character| !character.is_whitespace()).collect();
    trimmed.len() >= 3 && (trimmed.chars().all(|c| c == '-') || trimmed.chars().all(|c| c == '*') || trimmed.chars().all(|c| c == '_'))
}

/// A list item's depth, marker and text, when the line starts one.
fn item(line: &str) -> Option<(usize, String, &str)> {
    let indent =
        line.chars().take_while(|character| *character == ' ' || *character == '\t').map(|c| if c == '\t' { 4 } else { 1 }).sum::<usize>();
    let rest = line.trim_start();
    let (marker, text) = if let Some(text) = rest.strip_prefix("- ").or_else(|| rest.strip_prefix("* ")).or_else(|| rest.strip_prefix("+ "))
    {
        ("•".to_string(), text)
    } else {
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        let after = &rest[digits..];
        if digits == 0 || digits > 9 || !(after.starts_with(". ") || after.starts_with(") ")) {
            return None;
        }
        (format!("{}.", &rest[..digits]), &after[2..])
    };
    let (marker, text) = match text {
        text if text.starts_with("[ ] ") => ("☐".to_string(), &text[4..]),
        text if text.starts_with("[x] ") || text.starts_with("[X] ") => ("☑".to_string(), &text[4..]),
        text => (marker, text),
    };
    Some((indent / 2, marker, text))
}

fn cells(line: &str) -> Vec<String> {
    let trimmed = line.trim().trim_start_matches('|').trim_end_matches('|');
    trimmed.split('|').map(|cell| cell.trim().to_string()).collect()
}

fn is_table_rule(line: &str) -> bool {
    let line = line.trim();
    line.contains('-') && line.contains('|') && line.chars().all(|character| matches!(character, '|' | '-' | ':' | ' '))
}

/// The blocks of a piece of Markdown, in order.
/// A line that is one picture and nothing else: `![alt](source "title")`, or that inside a
/// link, `[![alt](source)](href)`.
fn image_line(line: &str) -> Option<(String, String, Option<String>)> {
    let picture = |text: &str| -> Option<(String, String, usize)> {
        let rest = text.strip_prefix("![")?;
        let close = rest.find("](")?;
        let end = close + 2 + rest[close + 2..].find(')')?;
        let source = rest[close + 2..end].split_whitespace().next()?.to_string();
        Some((rest[..close].to_string(), source, 2 + end + 1))
    };
    if let Some(inner) = line.strip_prefix('[') {
        let (alt, source, used) = picture(inner)?;
        let href = inner[used..].strip_prefix("](")?.strip_suffix(')')?;
        return Some((alt, source, Some(href.split_whitespace().next()?.to_string())));
    }
    let (alt, source, used) = picture(line)?;
    (used == line.len()).then_some((alt, source, None))
}

/// The language a fence names, by the names people write after the ticks.
fn language_named(name: &str) -> Option<&'static Language> {
    let name = name.split(|character: char| character.is_whitespace() || character == ',' || character == '{').next()?.to_ascii_lowercase();
    let extension = match name.as_str() {
        "" => return None,
        "rust" => "rs",
        "python" | "python3" => "py",
        "javascript" | "node" => "js",
        "typescript" => "ts",
        "shell" | "bash" | "zsh" | "console" | "shellscript" => "sh",
        "yml" => "yaml",
        "golang" => "go",
        "c++" => "cpp",
        "objective-c" | "objc" => "m",
        "kotlin" => "kt",
        "ruby" => "rb",
        "markdown" => "md",
        other => other,
    };
    Language::of(&format!("code.{extension}"))
}

/// A code block's colours, line by line, the state carried down the block. Bounded: a block
/// over the limit, or of a language not known, has none and is drawn plain.
fn code_colors(language: &str, text: &str) -> Vec<Vec<Span>> {
    let Some(language) = language_named(language).filter(|_| text.len() <= COLORED_CODE_LIMIT) else { return Vec::new() };
    let mut state = State::Normal;
    text.split('\n')
        .map(|line| {
            if line.len() > COLORED_LINE_LIMIT {
                return Vec::new();
            }
            let (spans, next) = language.line(line, state);
            state = next;
            spans
        })
        .collect()
}

/// Where a picture named in a page is on disk, when it is: named in full, under `~`, as a
/// `file://` address, or beside the document. A picture on the web has no path. Reads nothing.
pub fn image_path(source: &str, base: Option<&str>) -> Option<std::path::PathBuf> {
    let lower = source.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("data:") {
        return None;
    }
    let decoded = baboon_core::terminal_links::percent_decoded(source.split(['#', '?']).next().unwrap_or(""));
    if let Some(rest) = decoded.strip_prefix("file://") {
        return Some(rest[rest.find('/')?..].into());
    }
    if decoded.starts_with('/') {
        return Some(decoded.into());
    }
    if let Some(rest) = decoded.strip_prefix("~/") {
        return Some(format!("{}/{rest}", std::env::var("HOME").unwrap_or_default()).into());
    }
    let base = base.filter(|_| !decoded.is_empty())?;
    Some(format!("{base}/{decoded}").into())
}

pub fn blocks(source: &str) -> Vec<Block> {
    let lines: Vec<&str> = source.lines().collect();
    let mut out = Vec::new();
    let mut paragraph: Vec<&str> = Vec::new();
    let flush = |paragraph: &mut Vec<&str>, out: &mut Vec<Block>| {
        if !paragraph.is_empty() {
            out.push(Block::Paragraph(inline(&paragraph.join(" "))));
            paragraph.clear();
        }
    };
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        let trimmed = line.trim();
        if let Some(fence) = ["```", "~~~"].into_iter().find(|fence| trimmed.starts_with(fence)) {
            flush(&mut paragraph, &mut out);
            let language = trimmed[3..].trim().to_string();
            let mut body = Vec::new();
            index += 1;
            while index < lines.len() && !lines[index].trim().starts_with(fence) {
                body.push(lines[index]);
                index += 1;
            }
            let text = body.join("\n");
            let colors = code_colors(&language, &text);
            out.push(Block::Code { language, text, colors });
            index += 1;
            continue;
        }
        if trimmed.is_empty() {
            flush(&mut paragraph, &mut out);
        } else if let Some(level) = baboon_core::markdown::heading_level(line) {
            flush(&mut paragraph, &mut out);
            out.push(Block::Heading { level, text: inline(trimmed.trim_start_matches('#').trim().trim_end_matches('#').trim_end()) });
        } else if is_rule(line) && paragraph.is_empty() {
            out.push(Block::Rule);
        } else if let Some(quoted) = trimmed.strip_prefix('>') {
            flush(&mut paragraph, &mut out);
            let mut quote = vec![quoted.trim()];
            while index + 1 < lines.len() && lines[index + 1].trim().starts_with('>') {
                index += 1;
                quote.push(lines[index].trim()[1..].trim());
            }
            out.push(Block::Quote(inline(&quote.join(" "))));
        } else if let Some((depth, marker, text)) = item(line) {
            flush(&mut paragraph, &mut out);
            // A line under an item, indented and not an item itself, goes on with it.
            let mut whole = text.to_string();
            while index + 1 < lines.len()
                && lines[index + 1].starts_with(' ')
                && !lines[index + 1].trim().is_empty()
                && item(lines[index + 1]).is_none()
            {
                index += 1;
                whole.push(' ');
                whole.push_str(lines[index].trim());
            }
            out.push(Block::Item { depth, marker, text: inline(&whole) });
        } else if trimmed.contains('|') && lines.get(index + 1).is_some_and(|next| is_table_rule(next)) {
            flush(&mut paragraph, &mut out);
            let head = cells(line).iter().map(|cell| inline(cell)).collect();
            index += 2;
            let mut rows = Vec::new();
            while index < lines.len() && lines[index].contains('|') && !lines[index].trim().is_empty() {
                rows.push(cells(lines[index]).iter().map(|cell| inline(cell)).collect());
                index += 1;
            }
            out.push(Block::Table { head, rows });
            continue;
        } else if let Some((alt, source, link)) = image_line(trimmed) {
            flush(&mut paragraph, &mut out);
            out.push(Block::Image { alt, source, link });
        } else {
            paragraph.push(trimmed);
        }
        index += 1;
    }
    flush(&mut paragraph, &mut out);
    out
}

fn styled(palette: &Palette, inline: &Inline) -> StyledText {
    let highlights = inline.marks.iter().map(|(range, mark)| {
        let style = match mark {
            Mark::Bold => HighlightStyle { font_weight: Some(FontWeight::BOLD), ..Default::default() },
            Mark::Italic => HighlightStyle { font_style: Some(FontStyle::Italic), ..Default::default() },
            Mark::Code => HighlightStyle { background_color: Some(palette.primary(0.08)), ..Default::default() },
            Mark::Strike => {
                HighlightStyle { strikethrough: Some(StrikethroughStyle { thickness: gpui::px(1.0), color: None }), ..Default::default() }
            }
            Mark::Link => HighlightStyle {
                color: Some(palette.accent),
                underline: Some(UnderlineStyle { thickness: gpui::px(1.0), color: Some(palette.accent.opacity(0.5)), wavy: false }),
                ..Default::default()
            },
        };
        (range.clone(), style)
    });
    StyledText::new(SharedString::from(inline.text.clone()))
        .with_highlights(flatten(highlights.collect()))
        .with_font_family_overrides(code_ranges(inline).into_iter().map(|range| (range, SharedString::from(crate::terminal::FONT))))
}

/// Where a line is code, in order: the stretches set in the code face.
fn code_ranges(inline: &Inline) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> =
        inline.marks.iter().filter(|(range, mark)| *mark == Mark::Code && !range.is_empty()).map(|(range, _)| range.clone()).collect();
    ranges.sort_by_key(|range| range.start);
    ranges
}

/// The size of a document's text. A message's is the page's own.
pub const DOCUMENT: f32 = 15.0;

/// How big a heading is: a document has room for a title, a message is read among others.
fn heading_size(level: usize, document: bool) -> f32 {
    let level = level.clamp(1, 6) - 1;
    match document {
        true => DOCUMENT * [1.7, 1.4, 1.2, 1.05, 1.0, 1.0][level],
        false => [22.0, 18.0, 15.5, 14.0, 13.5, 13.0][level],
    }
}

/// A list item's marker: a task's is a box, filled once it is done.
fn marker_mark(palette: &Palette, marker: &str) -> AnyElement {
    let edge = |filled: bool| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .mt(pt(3.5))
            .size(pt(14.0))
            .rounded(pt(3.5))
            .border_1()
            .border_color(if filled { palette.accent } else { palette.primary(0.35) })
    };
    match marker {
        "☑" => edge(true)
            .bg(palette.accent)
            .child(crate::icons::icon("check").size(pt(10.0)).text_color(palette.on_accent()))
            .into_any_element(),
        "☐" => edge(false).into_any_element(),
        other => div().flex_none().min_w(pt(12.0)).text_color(palette.secondary()).child(other.to_string()).into_any_element(),
    }
}

/// Highlights as GPUI wants them: in order and not overlapping. Where two marks cover the
/// same text the inner one is kept for that stretch.
fn flatten(mut marks: Vec<(Range<usize>, HighlightStyle)>) -> Vec<(Range<usize>, HighlightStyle)> {
    marks.sort_by_key(|(range, _)| (range.start, std::cmp::Reverse(range.end)));
    let mut out: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    for (range, style) in marks {
        if range.is_empty() {
            continue;
        }
        match out.last().cloned() {
            Some((last, outer)) if range.start < last.end => {
                // Inside the one before: split it around this one, the two styles together.
                out.pop();
                if last.start < range.start {
                    out.push((last.start..range.start, outer));
                }
                let end = range.end.min(last.end);
                out.push((range.start..end, outer.highlight(style)));
                if end < last.end {
                    out.push((end..last.end, outer));
                }
            }
            _ => out.push((range, style)),
        }
    }
    out
}

/// A line's text; its links answer a click when the page opens links. `slot` tells this text
/// from the others of its block.
fn text(palette: &Palette, inline: &Inline, page: &Page, index: usize, slot: usize) -> AnyElement {
    let styled = styled(palette, inline);
    match &page.open {
        Some(open) if !inline.links.is_empty() => {
            let open = open.clone();
            let (ranges, targets): (Vec<Range<usize>>, Vec<String>) = inline.links.iter().cloned().unzip();
            InteractiveText::new(SharedString::from(format!("{}-{index}-{slot}", page.key)), styled)
                .on_click(ranges, move |link, window, cx| open(&targets[link], window, cx))
                .into_any_element()
        }
        _ => styled.into_any_element(),
    }
}

/// One block, drawn as part of no page: links are drawn and do nothing.
pub fn block(palette: &Palette, block: &Block) -> AnyElement {
    block_in(palette, block, &Page::default(), 0)
}

/// One block of a message, drawn; `index` is its place in the page.
pub fn block_in(palette: &Palette, block: &Block, page: &Page, index: usize) -> AnyElement {
    drawn(palette, block, page, index, false)
}

/// One block of a document on a page of its own: the same, with a document's headings.
pub fn document_block_in(palette: &Palette, block: &Block, page: &Page, index: usize) -> AnyElement {
    drawn(palette, block, page, index, true)
}

fn drawn(palette: &Palette, block: &Block, page: &Page, index: usize, document: bool) -> AnyElement {
    match block {
        Block::Image { alt, source, link } => {
            let name = if alt.is_empty() { source.rsplit('/').next().unwrap_or(source).to_string() } else { alt.clone() };
            let label = {
                let (palette, name) = (palette.clone(), name.clone());
                move || {
                    div()
                        .flex()
                        .items_center()
                        .gap(pt(6.0))
                        .text_size(pt(12.0))
                        .text_color(palette.secondary())
                        .child(crate::icons::icon("photo").size(pt(13.0)).text_color(palette.secondary()))
                        .child(name.clone())
                        .into_any_element()
                }
            };
            let picture = match image_path(source, page.base.as_deref()) {
                // Shown at its own size, or narrower to fit the column.
                Some(path) => img(path).max_w_full().rounded(pt(6.0)).with_fallback(label).into_any_element(),
                // A picture on the web is named, and opens where it is.
                None => label(),
            };
            let leads = link.clone().or_else(|| image_path(source, page.base.as_deref()).is_none().then(|| source.clone()));
            let open = page.open.clone();
            div()
                .id(SharedString::from(format!("{}-{index}-picture", page.key)))
                .flex()
                .w_full()
                .py(pt(6.0))
                .child(picture)
                .when_some(leads.zip(open), |this, (leads, open)| {
                    this.cursor_pointer().on_click(move |_, window, cx| open(&leads, window, cx))
                })
                .into_any_element()
        }
        Block::Heading { level, text } => {
            let size = heading_size(*level, document);
            div()
                .w_full()
                .pt(pt(if *level <= 2 { 14.0 } else { 9.0 }))
                .pb(pt(4.0))
                .text_size(pt(size))
                .line_height(pt(size * 1.35))
                .font_weight(if *level == 1 { FontWeight::BOLD } else { FontWeight::SEMIBOLD })
                .when(document && *level <= 2, |this| this.border_b_1().border_color(palette.primary(0.1)).mb(pt(4.0)))
                .child(self::text(palette, text, page, index, 0))
                .into_any_element()
        }
        Block::Paragraph(text) => div().w_full().py(pt(4.0)).child(self::text(palette, text, page, index, 0)).into_any_element(),
        Block::Item { depth, marker, text } => div()
            .flex()
            .w_full()
            .py(pt(2.0))
            .pl(pt(6.0 + *depth as f32 * 20.0))
            .gap(pt(7.0))
            .child(marker_mark(palette, marker))
            .child(div().flex_1().min_w_0().child(self::text(palette, text, page, index, 0)))
            .into_any_element(),
        Block::Quote(text) => div()
            .w_full()
            .my(pt(4.0))
            .pl(pt(12.0))
            .py(pt(3.0))
            .border_l(gpui::px(3.0))
            .border_color(palette.accent.opacity(0.6))
            .text_color(palette.secondary())
            .child(self::text(palette, text, page, index, 0))
            .into_any_element(),
        Block::Code { language, text, colors } => {
            let inks = crate::editor::syntax_colors(palette);
            let mut lines = div().flex().flex_col().w_full();
            for (number, line) in text.split('\n').enumerate() {
                let shown = if line.is_empty() { " ".to_string() } else { line.replace('\t', "    ") };
                let row = div().min_h(pt(18.0)).line_height(pt(18.0));
                lines = lines.child(match colors.get(number).filter(|spans| !spans.is_empty()) {
                    Some(spans) => {
                        // Where a place in the line is once every tab before it is four spaces.
                        let place = |at: usize| at + line.as_bytes()[..at].iter().filter(|byte| **byte == b'\t').count() * 3;
                        let highlights = spans.iter().map(|span| {
                            (
                                place(span.start)..place(span.end),
                                HighlightStyle { color: Some(inks[span.kind as usize]), ..Default::default() },
                            )
                        });
                        row.child(StyledText::new(shown).with_highlights(highlights.collect::<Vec<_>>()))
                    }
                    None => row.child(shown),
                });
            }
            let lit = SharedString::from(format!("{}-{index}-code", page.key));
            div()
                .group(lit.clone())
                .relative()
                .w_full()
                .my(pt(6.0))
                .p(pt(11.0))
                .rounded(pt(8.0))
                .bg(palette.primary(0.06))
                .border_1()
                .border_color(palette.primary(0.09))
                .overflow_hidden()
                .font_family(crate::terminal::FONT)
                .text_size(pt(12.0))
                .when(!language.is_empty(), |this| {
                    this.child(div().pb(pt(5.0)).text_size(pt(10.5)).text_color(palette.tertiary()).child(language.clone()))
                })
                .child(lines)
                // A page with no name of its own cannot tell one block's button from another's.
                .when(!page.key.is_empty(), |this| {
                    let copied = text.clone();
                    this.child(
                        div()
                            .absolute()
                            .top(pt(5.0))
                            .right(pt(5.0))
                            .opacity(0.0)
                            .group_hover(lit.clone(), |style| style.opacity(1.0))
                            .child(
                                crate::controls::pill_button(
                                    palette,
                                    SharedString::from(format!("{}-{index}-copy", page.key)),
                                    Some("copy"),
                                    "Copy",
                                    false,
                                )
                                .bg(palette.surface)
                                .on_click(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(copied.clone()))),
                            ),
                    )
                })
                .into_any_element()
        }
        Block::Rule => div().w_full().my(pt(10.0)).h(gpui::px(1.0)).bg(palette.primary(0.14)).into_any_element(),
        Block::Table { head, rows } => {
            let row = |cells: &[Inline], heading: bool, number: usize| -> Div {
                let mut line = div().flex().w_full().border_b_1().border_color(palette.primary(0.1));
                for (column, cell) in cells.iter().take(head.len().max(1)).enumerate() {
                    line = line.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(pt(9.0))
                            .py(pt(5.0))
                            .when(heading, |this| this.font_weight(FontWeight::SEMIBOLD))
                            .child(self::text(palette, cell, page, index, 1 + number * 64 + column)),
                    );
                }
                line.when(heading, |this| this.bg(palette.primary(0.06)))
                    .when(!heading && number.is_multiple_of(2), |this| this.bg(palette.primary(0.035)))
            };
            let mut table = div()
                .flex()
                .flex_col()
                .w_full()
                .my(pt(6.0))
                .rounded(pt(7.0))
                .border_1()
                .border_color(palette.primary(0.12))
                .overflow_hidden()
                .child(row(head, true, 0));
            for (number, cells) in rows.iter().enumerate() {
                table = table.child(row(cells, false, number + 1));
            }
            table.into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marks(source: &str) -> (String, Vec<(String, Mark)>) {
        let read = inline(source);
        let found = read.marks.iter().map(|(range, mark)| (read.text[range.clone()].to_string(), *mark)).collect();
        (read.text, found)
    }

    #[test]
    fn a_line_gives_up_its_marks() {
        assert_eq!(marks("plain text"), ("plain text".into(), vec![]));
        assert_eq!(
            marks("a **bold** and *slanted* and `code` word"),
            (
                "a bold and slanted and code word".into(),
                vec![("bold".into(), Mark::Bold), ("slanted".into(), Mark::Italic), ("code".into(), Mark::Code)]
            )
        );
        assert_eq!(
            marks("~~gone~~ and __strong__ and _soft_"),
            (
                "gone and strong and soft".into(),
                vec![("gone".into(), Mark::Strike), ("strong".into(), Mark::Bold), ("soft".into(), Mark::Italic)]
            )
        );
        assert_eq!(
            marks("**bold with *slant* inside**").1,
            vec![("bold with slant inside".into(), Mark::Bold), ("slant".into(), Mark::Italic)]
        );
    }

    #[test]
    fn code_in_a_line_is_set_in_the_code_face_and_nothing_else_is() {
        let read = inline("run `cargo test` then **see** `log`");
        let set: Vec<&str> = code_ranges(&read).into_iter().map(|range| &read.text[range]).collect();
        assert_eq!(set, ["cargo test", "log"]);
    }

    #[test]
    fn a_messages_headings_are_smaller_than_a_documents() {
        assert!((1..=2).all(|level| heading_size(level, false) < heading_size(level, true)));
        for document in [false, true] {
            let sizes: Vec<f32> = (1..=6).map(|level| heading_size(level, document)).collect();
            assert!(sizes.windows(2).all(|pair| pair[0] >= pair[1]), "{sizes:?}");
        }
    }

    #[test]
    fn what_is_not_a_mark_stays_as_written() {
        assert_eq!(marks("a snake_case_name and 2 * 3 * 4"), ("a snake_case_name and 2 * 3 * 4".into(), vec![]));
        assert_eq!(marks("an unclosed **star"), ("an unclosed **star".into(), vec![]));
        assert_eq!(marks("escaped \\*stars\\*"), ("escaped *stars*".into(), vec![]));
        assert_eq!(marks("`a * b ** c`"), ("a * b ** c".into(), vec![("a * b ** c".into(), Mark::Code)]), "code keeps what is in it");
    }

    #[test]
    fn links_keep_their_text_and_remember_where_they_go() {
        let read = inline("see [the **guide**](https://example.com/guide \"title\") or <https://example.com>");
        assert_eq!(read.text, "see the guide or https://example.com");
        assert_eq!(read.links, vec![(4..13, "https://example.com/guide".to_string()), (17..36, "https://example.com".to_string())]);
        assert!(read.marks.contains(&(8..13, Mark::Bold)));
        assert_eq!(inline("an [unfinished link").text, "an [unfinished link");
    }

    #[test]
    fn a_document_reads_into_blocks() {
        let source = "# Title\n\nFirst line\nsecond line.\n\n- one\n- two\n  goes on\n  - nested\n1. first\n- [ ] to do\n- [x] done\n\n> quoted\n> again\n\n```rust\nlet a = 1;\n\nlet b = 2;\n```\n\n---\n\n| Name | Value |\n| --- | ---: |\n| a | 1 |\n| b | 2 |\n\nLast.";
        let read = blocks(source);
        let kinds: Vec<String> = read
            .iter()
            .map(|block| match block {
                Block::Heading { level, text } => format!("h{level}:{}", text.text),
                Block::Paragraph(text) => format!("p:{}", text.text),
                Block::Item { depth, marker, text } => format!("i{depth}:{marker}:{}", text.text),
                Block::Quote(text) => format!("q:{}", text.text),
                Block::Code { language, text, .. } => format!("c:{language}:{}", text.replace('\n', "⏎")),
                Block::Image { alt, source, link } => format!("img:{alt}:{source}:{}", link.clone().unwrap_or_default()),
                Block::Rule => "rule".into(),
                Block::Table { head, rows } => format!("t:{}x{}", head.len(), rows.len()),
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "h1:Title",
                "p:First line second line.",
                "i0:•:one",
                "i0:•:two goes on",
                "i1:•:nested",
                "i0:1.:first",
                "i0:☐:to do",
                "i0:☑:done",
                "q:quoted again",
                "c:rust:let a = 1;⏎⏎let b = 2;",
                "rule",
                "t:2x2",
                "p:Last."
            ]
        );
    }

    #[test]
    fn overlapping_marks_flatten_in_order() {
        let bold = HighlightStyle { font_weight: Some(FontWeight::BOLD), ..Default::default() };
        let slant = HighlightStyle { font_style: Some(FontStyle::Italic), ..Default::default() };
        let flat = flatten(vec![(0..10, bold), (4..7, slant)]);
        assert_eq!(flat.iter().map(|(range, _)| range.clone()).collect::<Vec<_>>(), [0..4, 4..7, 7..10]);
        assert_eq!((flat[1].1.font_weight, flat[1].1.font_style), (Some(FontWeight::BOLD), Some(FontStyle::Italic)));
    }

    #[test]
    fn a_picture_alone_on_a_line_is_a_block_and_one_in_a_sentence_is_a_link() {
        let read = blocks("Before.\n\n![The layout](img/layout.png \"wide\")\n\n[![badge](https://example.com/b.svg)](https://example.com)\n\nSee ![inline](a.png) here.");
        assert_eq!(read[1], Block::Image { alt: "The layout".into(), source: "img/layout.png".into(), link: None });
        assert_eq!(
            read[2],
            Block::Image { alt: "badge".into(), source: "https://example.com/b.svg".into(), link: Some("https://example.com".into()) }
        );
        let Block::Paragraph(line) = &read[3] else { panic!("{:?}", read[3]) };
        assert_eq!(line.text, "See inline here.");
        assert_eq!(line.links, vec![(4..10, "a.png".to_string())]);
        // An exclamation mark that is only that stays.
        assert_eq!(inline("Done! [x](y)").text, "Done! x");
    }

    #[test]
    fn a_picture_is_looked_for_beside_the_document_and_the_web_has_no_path() {
        let path = |source: &str| image_path(source, Some("/repo/docs")).map(|path| path.to_string_lossy().into_owned());
        assert_eq!(path("img/layout.png").as_deref(), Some("/repo/docs/img/layout.png"));
        assert_eq!(path("/abs/a.png").as_deref(), Some("/abs/a.png"));
        assert_eq!(path("file:///abs/My%20Shot.png").as_deref(), Some("/abs/My Shot.png"));
        assert_eq!(path("https://example.com/a.png"), None);
        assert_eq!(image_path("img/layout.png", None), None);
    }

    #[test]
    fn a_fenced_block_is_coloured_by_the_language_it_names() {
        use baboon_core::syntax::Kind;
        let read = blocks("```rust\nlet a = 3; // three\n```\n\n```\nplain\n```\n\n```nonsense\nx\n```");
        let Block::Code { text, colors, .. } = &read[0] else { panic!() };
        let kinds: Vec<(&str, Kind)> = colors[0].iter().map(|span| (&text[span.start..span.end], span.kind)).collect();
        assert_eq!(kinds, [("let", Kind::Keyword), ("3", Kind::Number), ("// three", Kind::Comment)]);
        for plain in &read[1..] {
            let Block::Code { colors, .. } = plain else { panic!() };
            assert!(colors.is_empty());
        }
        assert!(language_named("python").is_some() && language_named("ts").is_some() && language_named("bash").is_some());
    }
}

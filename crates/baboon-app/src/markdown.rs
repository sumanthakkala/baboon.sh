//! Markdown, read into blocks and drawn natively. A page is laid out from the runs the reader
//! cut (each a few blocks), so what is parsed here is always a bounded piece of text.

use crate::theme::{pt, Palette};
use gpui::{
    div, prelude::*, AnyElement, Div, FontStyle, FontWeight, HighlightStyle, SharedString, StrikethroughStyle, StyledText, UnderlineStyle,
};
use std::ops::Range;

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
            out.push(Block::Code { language, text: body.join("\n") });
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
            Mark::Code => {
                HighlightStyle { background_color: Some(palette.primary(0.09)), color: Some(palette.orange()), ..Default::default() }
            }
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
    StyledText::new(SharedString::from(inline.text.clone())).with_highlights(flatten(highlights.collect()))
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

/// One block, drawn.
pub fn block(palette: &Palette, block: &Block) -> AnyElement {
    match block {
        Block::Heading { level, text } => {
            let size = [26.0, 21.0, 17.5, 15.5, 14.0, 13.0][level.clamp(&1, &6) - 1];
            div()
                .w_full()
                .pt(pt(if *level <= 2 { 14.0 } else { 9.0 }))
                .pb(pt(4.0))
                .text_size(pt(size))
                .font_weight(FontWeight::BOLD)
                .when(*level <= 2, |this| this.border_b_1().border_color(palette.primary(0.1)).mb(pt(4.0)))
                .child(styled(palette, text))
                .into_any_element()
        }
        Block::Paragraph(text) => div().w_full().py(pt(4.0)).child(styled(palette, text)).into_any_element(),
        Block::Item { depth, marker, text } => div()
            .flex()
            .w_full()
            .py(pt(2.0))
            .pl(pt(6.0 + *depth as f32 * 20.0))
            .gap(pt(7.0))
            .child(div().flex_none().min_w(pt(12.0)).text_color(palette.secondary()).child(marker.clone()))
            .child(div().flex_1().min_w_0().child(styled(palette, text)))
            .into_any_element(),
        Block::Quote(text) => div()
            .w_full()
            .my(pt(4.0))
            .pl(pt(12.0))
            .py(pt(3.0))
            .border_l_2()
            .border_color(palette.primary(0.25))
            .text_color(palette.secondary())
            .child(styled(palette, text))
            .into_any_element(),
        Block::Code { language, text } => {
            let mut lines = div().flex().flex_col().w_full();
            for line in text.split('\n') {
                lines = lines.child(div().h(pt(18.0)).whitespace_nowrap().child(if line.is_empty() {
                    " ".to_string()
                } else {
                    line.replace('\t', "    ")
                }));
            }
            div()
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
                .into_any_element()
        }
        Block::Rule => div().w_full().my(pt(10.0)).h(gpui::px(1.0)).bg(palette.primary(0.14)).into_any_element(),
        Block::Table { head, rows } => {
            let row = |cells: &[Inline], heading: bool| -> Div {
                let mut line = div().flex().w_full().border_b_1().border_color(palette.primary(0.1));
                for cell in cells.iter().take(head.len().max(1)) {
                    line = line.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(pt(9.0))
                            .py(pt(5.0))
                            .when(heading, |this| this.font_weight(FontWeight::SEMIBOLD))
                            .child(styled(palette, cell)),
                    );
                }
                line.when(heading, |this| this.bg(palette.primary(0.05)))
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
                .child(row(head, true));
            for cells in rows {
                table = table.child(row(cells, false));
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
                Block::Code { language, text } => format!("c:{language}:{}", text.replace('\n', "⏎")),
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
}

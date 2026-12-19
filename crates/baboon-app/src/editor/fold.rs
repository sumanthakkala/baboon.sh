//! Folding: which lines a fold can hide, found as Monaco finds them without a language's own
//! folding provider — by indentation — and for Markdown by its headings, as Monaco's Markdown
//! provider does. A pass over the text, redone when the text changes, never per frame.

use std::ops::Range;

/// A region that can fold: the line it is opened and closed from, and the lines it hides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Region {
    pub start: usize,
    /// The lines hidden while it is folded: the ones after `start`, through its last line.
    pub hidden: Range<usize>,
}

/// How deep a line is indented, in columns (a tab is four); `None` for a blank line, which
/// belongs to whatever is around it.
fn indent(line: &str) -> Option<usize> {
    let mut columns = 0;
    for ch in line.chars() {
        match ch {
            ' ' => columns += 1,
            '\t' => columns += 4,
            _ => return (!ch.is_whitespace()).then_some(columns),
        }
    }
    None
}

/// Indentation regions: a line followed by lines indented deeper folds them, through the last
/// such line that is not blank (the closing line of a block, back at its opener's depth, stays).
pub fn by_indent<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<Region> {
    let mut out = Vec::new();
    // Lines whose region is still open, with their depth.
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut previous = None::<usize>;
    for (at, line) in lines.enumerate() {
        let Some(depth) = indent(line) else { continue };
        while let Some(&(start, opened)) = open.last() {
            if opened < depth {
                break;
            }
            open.pop();
            if let Some(last) = previous.filter(|last| *last > start) {
                out.push(Region { start, hidden: start + 1..last + 1 });
            }
        }
        open.push((at, depth));
        previous = Some(at);
    }
    while let Some((start, _)) = open.pop() {
        if let Some(last) = previous.filter(|last| *last > start) {
            out.push(Region { start, hidden: start + 1..last + 1 });
        }
    }
    out.sort_by_key(|region| region.start);
    out
}

/// Markdown's regions: a heading folds what follows it, up to the next heading of its level or
/// higher, less the blank lines before that. A `#` inside a fenced block is not a heading.
pub fn by_heading<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<Region> {
    let mut out = Vec::new();
    let mut open: Vec<(usize, usize)> = Vec::new();
    let (mut fence, mut previous) = (None::<&str>, None::<usize>);
    let close = |open: &mut Vec<(usize, usize)>, level: usize, previous: Option<usize>, out: &mut Vec<Region>| {
        while let Some(&(start, opened)) = open.last() {
            if opened < level {
                break;
            }
            open.pop();
            if let Some(last) = previous.filter(|last| *last > start) {
                out.push(Region { start, hidden: start + 1..last + 1 });
            }
        }
    };
    for (at, line) in lines.enumerate() {
        let trimmed = line.trim_start();
        if let Some(marker) = ["```", "~~~"].into_iter().find(|marker| trimmed.starts_with(marker)) {
            fence = match fence {
                Some(open) if open == marker => None,
                None => Some(marker),
                other => other,
            };
        } else if fence.is_none() && line.len() - trimmed.len() < 4 {
            let level = trimmed.chars().take_while(|ch| *ch == '#').count();
            if (1..=6).contains(&level) && trimmed[level..].chars().next().is_none_or(char::is_whitespace) {
                close(&mut open, level, previous, &mut out);
                open.push((at, level));
            }
        }
        if !line.trim().is_empty() {
            previous = Some(at);
        }
    }
    close(&mut open, 0, previous, &mut out);
    out.sort_by_key(|region| region.start);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_folds_its_deeper_lines_and_keeps_its_closing_line() {
        let code = "fn main() {\n    let x = 1;\n    if x {\n        go();\n\n    }\n}\nfn other() {}\n";
        let regions = by_indent(code.lines());
        assert_eq!(
            regions,
            [Region { start: 0, hidden: 1..6 }, Region { start: 2, hidden: 3..4 }],
            "the closing braces stay, and a blank line before one is not folded"
        );
        // Nothing deeper after it: no region.
        assert!(by_indent("a\nb\nc".lines()).is_empty());
        // Blank lines at the end of a block are not folded into it.
        assert_eq!(by_indent("a:\n  b\n\nc".lines()), [Region { start: 0, hidden: 1..2 }]);
    }

    #[test]
    fn a_heading_folds_to_the_next_of_its_level_and_fences_are_not_headings() {
        let text = "# Title\n\nIntro.\n\n## One\n\nText\n```sh\n# not a heading\n```\n\n## Two\nMore\n# Next\n";
        let regions = by_heading(text.lines());
        assert_eq!(regions, [Region { start: 0, hidden: 1..13 }, Region { start: 4, hidden: 5..10 }, Region { start: 11, hidden: 12..13 }]);
        // "#hashtag" is not a heading.
        assert!(by_heading("#tag\ntext".lines()).is_empty());
    }
}

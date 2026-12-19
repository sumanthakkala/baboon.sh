//! What changed *within* a changed line: the words a removed line lost and the line that
//! replaced it gained, so a one-word edit in a long line reads as one word.
//!
//! Lines are paired the way an editor's diff pairs them: inside a hunk, a run of removed lines
//! followed by a run of added ones is one replacement, its lines matched in order. Each pair
//! is compared by tokens (a word, a run of spaces, or one other character) with a longest
//! common subsequence, after the shared head and tail are set aside. A pair with too little
//! in common gets no marks: the whole line changed, and its tint already says so.
//!
//! Computed once per diff, off the window's thread, with the diff's colours. Bounded: a line
//! over `LINE_LIMIT` bytes is not compared, and a pair whose table would exceed `TABLE_LIMIT`
//! cells keeps only what the shared head and tail give.

use crate::changes::{Hunk, Line, LineKind};
use std::collections::HashMap;
use std::ops::Range;

/// The longest line that is compared word by word.
pub const LINE_LIMIT: usize = 4_000;
/// The most cells one pair's table may take.
const TABLE_LIMIT: usize = 250_000;
/// The least share of the shorter line's ink the two lines must have in common for marks.
const COMMON_SHARE: f64 = 0.3;

/// A diff line's old and new numbers.
pub type LineKey = (Option<usize>, Option<usize>);

/// The byte ranges of `old` that `new` no longer has, and of `new` that `old` did not have.
/// Both are empty when the lines are equal, and when they have too little in common.
pub fn changed(old: &str, new: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    if old == new || old.len() > LINE_LIMIT || new.len() > LINE_LIMIT {
        return (Vec::new(), Vec::new());
    }
    let (left, right) = (tokens(old), tokens(new));
    let head = left.iter().zip(&right).take_while(|(a, b)| old[(*a).clone()] == new[(*b).clone()]).count();
    let tail =
        left[head..].iter().rev().zip(right[head..].iter().rev()).take_while(|(a, b)| old[(*a).clone()] == new[(*b).clone()]).count();
    let (mid_left, mid_right) = (&left[head..left.len() - tail], &right[head..right.len() - tail]);
    // Which of the middle's tokens are kept, by the longest common subsequence.
    let (mut kept_left, mut kept_right) = (vec![false; mid_left.len()], vec![false; mid_right.len()]);
    if !mid_left.is_empty() && !mid_right.is_empty() && mid_left.len() * mid_right.len() <= TABLE_LIMIT {
        let (rows, columns) = (mid_left.len(), mid_right.len());
        let mut table = vec![0u32; (rows + 1) * (columns + 1)];
        let at = |row: usize, column: usize| row * (columns + 1) + column;
        for row in (0..rows).rev() {
            for column in (0..columns).rev() {
                table[at(row, column)] = if old[mid_left[row].clone()] == new[mid_right[column].clone()] {
                    table[at(row + 1, column + 1)] + 1
                } else {
                    table[at(row + 1, column)].max(table[at(row, column + 1)])
                };
            }
        }
        let (mut row, mut column) = (0, 0);
        while row < rows && column < columns {
            if old[mid_left[row].clone()] == new[mid_right[column].clone()] {
                kept_left[row] = true;
                kept_right[column] = true;
                row += 1;
                column += 1;
            } else if table[at(row + 1, column)] >= table[at(row, column + 1)] {
                row += 1;
            } else {
                column += 1;
            }
        }
    }
    // Too little in common: the line was rewritten, not edited.
    let ink = |text: &str| text.bytes().filter(|byte| !byte.is_ascii_whitespace()).count();
    let common: usize = left[..head]
        .iter()
        .chain(&left[left.len() - tail..])
        .chain(mid_left.iter().zip(&kept_left).filter(|(_, kept)| **kept).map(|(token, _)| token))
        .map(|token| ink(&old[token.clone()]))
        .sum();
    let shorter = ink(old).min(ink(new));
    if shorter == 0 || (common as f64) < shorter as f64 * COMMON_SHARE {
        return (Vec::new(), Vec::new());
    }
    (ranges(old, mid_left, &kept_left), ranges(new, mid_right, &kept_right))
}

/// The tokens of a line as byte ranges: a word, a run of white space, or one other character.
fn tokens(text: &str) -> Vec<Range<usize>> {
    #[derive(PartialEq, Clone, Copy)]
    enum Class {
        Word,
        Space,
        Other,
    }
    let class = |character: char| match character {
        character if character.is_alphanumeric() || character == '_' => Class::Word,
        character if character.is_whitespace() => Class::Space,
        _ => Class::Other,
    };
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut last = Class::Other;
    for (index, character) in text.char_indices() {
        let now = class(character);
        let end = index + character.len_utf8();
        match out.last_mut() {
            Some(range) if now == last && now != Class::Other => range.end = end,
            _ => out.push(index..end),
        }
        last = now;
    }
    out
}

/// The tokens not kept, neighbours joined into one range. White space kept between two
/// tokens that were not is taken with them: "old value" replaced reads as one mark, not two.
fn ranges(text: &str, tokens: &[Range<usize>], kept: &[bool]) -> Vec<Range<usize>> {
    let between = |index: usize| {
        index > 0
            && index + 1 < tokens.len()
            && !kept[index - 1]
            && !kept[index + 1]
            && text[tokens[index].clone()].chars().all(char::is_whitespace)
    };
    let gone: Vec<bool> = (0..tokens.len()).map(|index| !kept[index] || between(index)).collect();
    let mut out: Vec<Range<usize>> = Vec::new();
    for (token, _) in tokens.iter().zip(&gone).filter(|(_, gone)| **gone) {
        match out.last_mut() {
            Some(range) if range.end == token.start => range.end = token.end,
            _ => out.push(token.clone()),
        }
    }
    out
}

/// The marks of a diff's lines, by each line's numbers. A line with nothing marked has no
/// entry.
pub fn marks(hunks: &[Hunk]) -> HashMap<LineKey, Vec<Range<usize>>> {
    let mut out = HashMap::new();
    for hunk in hunks {
        let lines: Vec<&Line> = hunk.lines.iter().collect();
        let mut index = 0;
        while index < lines.len() {
            if lines[index].kind != LineKind::Removed {
                index += 1;
                continue;
            }
            let removed_end = index + lines[index..].iter().take_while(|line| line.kind == LineKind::Removed).count();
            let added_end = removed_end + lines[removed_end..].iter().take_while(|line| line.kind == LineKind::Added).count();
            for (old, new) in lines[index..removed_end].iter().zip(&lines[removed_end..added_end]) {
                let (gone, came) = changed(&old.text, &new.text);
                if !gone.is_empty() {
                    out.insert((old.old_number, old.new_number), gone);
                }
                if !came.is_empty() {
                    out.insert((new.old_number, new.new_number), came);
                }
            }
            index = added_end.max(index + 1);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words<'a>(text: &'a str, ranges: &[Range<usize>]) -> Vec<&'a str> {
        ranges.iter().map(|range| &text[range.clone()]).collect()
    }

    #[test]
    fn one_word_edited_in_a_long_line_is_one_mark_on_each_side() {
        let (old, new) = ("    let retries = 3; // was unbounded", "    let attempts = 3; // was unbounded");
        let (gone, came) = changed(old, new);
        assert_eq!(words(old, &gone), ["retries"]);
        assert_eq!(words(new, &came), ["attempts"]);
    }

    #[test]
    fn something_added_marks_only_the_new_line() {
        let (old, new) = ("call(a, b)", "call(a, b, timeout)");
        let (gone, came) = changed(old, new);
        assert!(gone.is_empty());
        assert_eq!(words(new, &came), [", timeout"]);
    }

    #[test]
    fn two_edits_apart_are_two_marks_and_neighbours_join() {
        let (old, new) = ("fn load(path: &str, limit: usize) -> Vec<u8>", "fn read(path: &Path, limit: usize) -> Vec<u8>");
        let (gone, came) = changed(old, new);
        assert_eq!(words(old, &gone), ["load", "str"]);
        assert_eq!(words(new, &came), ["read", "Path"]);
        let (old, new) = ("let total = old value + offset;", "let total = brand new thing + offset;");
        let (gone, came) = changed(old, new);
        assert_eq!(words(old, &gone), ["old value"]);
        assert_eq!(words(new, &came), ["brand new thing"]);
    }

    #[test]
    fn a_rewritten_line_and_an_equal_one_get_no_marks() {
        assert_eq!(changed("step_12();", "let retries = 3;"), (Vec::new(), Vec::new()));
        assert_eq!(changed("same", "same"), (Vec::new(), Vec::new()));
        assert_eq!(changed("", "anything"), (Vec::new(), Vec::new()));
        // Only the indentation in common is nothing in common.
        assert_eq!(changed("        alpha", "        beta"), (Vec::new(), Vec::new()));
    }

    #[test]
    fn marks_fall_on_character_boundaries() {
        let (old, new) = ("title = “Größe”; // note", "title = “Länge”; // note");
        let (gone, came) = changed(old, new);
        assert_eq!(words(old, &gone), ["Größe"]);
        assert_eq!(words(new, &came), ["Länge"]);
    }

    #[test]
    fn a_line_over_the_limit_is_not_compared() {
        let old = format!("x = {};", "a".repeat(LINE_LIMIT));
        assert_eq!(changed(&old, "x = b;"), (Vec::new(), Vec::new()));
    }

    #[test]
    fn a_replacement_pairs_its_lines_in_order_and_extra_lines_stay_plain() {
        let line = |id: usize, kind: LineKind, text: &str, old: Option<usize>, new: Option<usize>| Line {
            id,
            kind,
            text: text.into(),
            old_number: old,
            new_number: new,
        };
        let hunk = Hunk {
            id: 0,
            header: "@@ -1,3 +1,4 @@".into(),
            lines: vec![
                line(0, LineKind::Context, "fn main() {", Some(1), Some(1)),
                line(1, LineKind::Removed, "    let limit = 10;", Some(2), None),
                line(2, LineKind::Removed, "    run(limit);", Some(3), None),
                line(3, LineKind::Added, "    let limit = 20;", None, Some(2)),
                line(4, LineKind::Added, "    run(limit, true);", None, Some(3)),
                line(5, LineKind::Added, "    done();", None, Some(4)),
            ],
        };
        let marks = marks(&[hunk]);
        let one = |start: usize, end: usize| std::iter::once(start..end).collect::<Vec<_>>();
        assert_eq!(marks[&(Some(2), None)], one(16, 18));
        assert_eq!(marks[&(None, Some(2))], one(16, 18));
        assert!(!marks.contains_key(&(Some(3), None)), "nothing was taken from the second line");
        assert_eq!(marks[&(None, Some(3))], one(13, 19));
        assert!(!marks.contains_key(&(None, Some(4))), "a line with no partner is plain");
    }
}

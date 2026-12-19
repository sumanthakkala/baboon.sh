//! Finding words in a text: where they are, and which one is next.
//!
//! Letters match whatever their case (ASCII's; other letters match as written). The places
//! are byte ranges of the text itself: a query is whole characters, so a match of its bytes
//! in valid UTF-8 begins and ends between characters and can be selected as it is.

use std::ops::Range;

/// The most places kept for one query. A file can hold a common word a million times; the
/// bar says "10000+" and the first ten thousand are walked.
pub const LIMIT: usize = 10_000;

/// Every place `query` occurs in `text`, in order and never overlapping, up to `limit`.
pub fn matches(text: &str, query: &str, limit: usize) -> Vec<Range<usize>> {
    let (hay, needle) = (text.as_bytes(), query.as_bytes());
    let mut out = Vec::new();
    if needle.is_empty() || needle.len() > hay.len() {
        return out;
    }
    let (first, upper) = (needle[0].to_ascii_lowercase(), needle[0].to_ascii_uppercase());
    let last = hay.len() - needle.len();
    let mut at = 0;
    while at <= last && out.len() < limit {
        // The first byte is looked for on its own; the rest is compared only where it is.
        let Some(found) = hay[at..=last].iter().position(|byte| *byte == first || *byte == upper) else { break };
        let start = at + found;
        if hay[start..start + needle.len()].eq_ignore_ascii_case(needle) {
            out.push(start..start + needle.len());
            at = start + needle.len();
        } else {
            at = start + 1;
        }
    }
    out
}

/// The match to go to from a place in the text: the first that begins at or after it, or the
/// first of all when there is none (the search goes round).
pub fn next_from(matches: &[Range<usize>], offset: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    let index = matches.partition_point(|range| range.start < offset);
    Some(if index == matches.len() { 0 } else { index })
}

/// The match before a place in the text: the last that ends at or before it, or the last of
/// all when there is none.
pub fn previous_from(matches: &[Range<usize>], offset: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    let index = matches.partition_point(|range| range.end <= offset);
    Some(if index == 0 { matches.len() - 1 } else { index - 1 })
}

/// "3 of 17", "No results", "10000+": what the bar says beside the field.
pub fn summary(current: Option<usize>, count: usize, query: &str) -> String {
    if query.is_empty() {
        return String::new();
    }
    if count == 0 {
        return "No results".into();
    }
    let total = if count >= LIMIT { format!("{LIMIT}+") } else { count.to_string() };
    match current {
        Some(current) => format!("{} of {total}", current + 1),
        None => total,
    }
}

/// Every place replaced at once, as one change: the stretch of the text that changes — from
/// the first place to the end of the last — and what stands there after. `None` with no
/// place to replace.
pub fn replaced(text: &str, places: &[Range<usize>], replacement: &str) -> Option<(Range<usize>, String)> {
    let (first, last) = (places.first()?, places.last()?);
    let mut out = String::with_capacity(last.end - first.start);
    let mut at = first.start;
    for place in places {
        out.push_str(&text[at..place.start]);
        out.push_str(replacement);
        at = place.end;
    }
    Some((first.start..last.end, out))
}

/// What was typed into Go to Line: `12`, or `12:5` for a column too, both counted from one.
pub fn line_and_column(typed: &str) -> Option<(usize, Option<usize>)> {
    let mut parts = typed.trim().splitn(2, [':', ',']);
    let line: usize = parts.next()?.trim().parse().ok().filter(|line| *line > 0)?;
    let column = parts.next().and_then(|column| column.trim().parse().ok()).filter(|column| *column > 0);
    Some((line, column))
}

/// How far from the caret a bracket's partner is looked for, in bytes.
pub const BRACKET_REACH: usize = 100_000;

/// The bracket at the caret and its partner, as the places of the opening and the closing one:
/// the bracket right after the caret, else the one right before it. Brackets of the other
/// kinds between them are not looked at; a partner further than `reach` bytes away is not
/// found.
pub fn bracket_pair(text: &str, caret: usize, reach: usize) -> Option<(usize, usize)> {
    const PAIRS: [(u8, u8); 3] = [(b'(', b')'), (b'[', b']'), (b'{', b'}')];
    let bytes = text.as_bytes();
    let at = [Some(caret), caret.checked_sub(1)]
        .into_iter()
        .flatten()
        .find(|index| bytes.get(*index).is_some_and(|byte| PAIRS.iter().any(|(open, close)| byte == open || byte == close)))?;
    let (open, close) = *PAIRS.iter().find(|(open, close)| bytes[at] == *open || bytes[at] == *close)?;
    let mut depth = 0usize;
    if bytes[at] == open {
        for (index, byte) in bytes.iter().enumerate().skip(at).take(reach) {
            if *byte == open {
                depth += 1;
            } else if *byte == close {
                depth -= 1;
                if depth == 0 {
                    return Some((at, index));
                }
            }
        }
    } else {
        for index in (at.saturating_sub(reach)..=at).rev() {
            if bytes[index] == close {
                depth += 1;
            } else if bytes[index] == open {
                depth -= 1;
                if depth == 0 {
                    return Some((index, at));
                }
            }
        }
    }
    None
}

#[cfg(test)]
// A list of places with one place in it is what these tests mean to write.
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;

    #[test]
    fn words_are_found_whatever_their_case_and_never_overlapping() {
        let text = "Retry the retry; RETRYING is not a retr";
        assert_eq!(matches(text, "retry", LIMIT), [0..5, 10..15, 17..22]);
        assert_eq!(matches(text, "RETRY", LIMIT), [0..5, 10..15, 17..22]);
        assert_eq!(matches("aaaa", "aa", LIMIT), [0..2, 2..4]);
        assert_eq!(matches("aaaa", "aa", 1), [0..2]);
        assert!(matches(text, "", LIMIT).is_empty());
        assert!(matches("ab", "abc", LIMIT).is_empty());
        assert!(matches(text, "absent", LIMIT).is_empty());
        // The end of the text is looked at too.
        assert_eq!(matches("xxab", "ab", LIMIT), [2..4]);
    }

    #[test]
    fn a_match_in_text_that_is_not_ascii_is_whole_characters() {
        let text = "café ☕ Café";
        let found = matches(text, "café", LIMIT);
        // The accented letter matches as written; the plain ones whatever their case.
        assert_eq!(found.len(), 2);
        for range in &found {
            assert!(text.is_char_boundary(range.start) && text.is_char_boundary(range.end));
        }
        assert_eq!(&text[found[1].clone()], "Café");
        assert_eq!(matches(text, "☕", LIMIT).len(), 1);
    }

    #[test]
    fn next_and_previous_go_round() {
        let found = [2..4, 10..12, 20..22];
        assert_eq!(next_from(&found, 0), Some(0));
        assert_eq!(next_from(&found, 2), Some(0));
        assert_eq!(next_from(&found, 3), Some(1));
        assert_eq!(next_from(&found, 21), Some(0), "past the last: the first again");
        assert_eq!(previous_from(&found, 22), Some(2));
        assert_eq!(previous_from(&found, 12), Some(1));
        assert_eq!(previous_from(&found, 3), Some(2), "before the first: the last");
        assert_eq!((next_from(&[], 0), previous_from(&[], 0)), (None, None));
    }

    #[test]
    fn the_bar_says_where_it_is() {
        assert_eq!(summary(Some(2), 17, "x"), "3 of 17");
        assert_eq!(summary(None, 17, "x"), "17");
        assert_eq!(summary(None, 0, "x"), "No results");
        assert_eq!(summary(None, 0, ""), "");
        assert_eq!(summary(Some(0), LIMIT, "x"), "1 of 10000+");
    }

    #[test]
    fn every_place_is_replaced_as_one_change() {
        let text = "let retry = retry_count(retry);";
        let places = matches(text, "retry", LIMIT);
        let (range, after) = replaced(text, &places, "attempt").unwrap();
        assert_eq!((range.clone(), after.as_str()), (4..29, "attempt = attempt_count(attempt"));
        let mut whole = text.to_string();
        whole.replace_range(range, &after);
        assert_eq!(whole, "let attempt = attempt_count(attempt);");
        // Replacing with nothing takes the words out; nothing found is nothing to do.
        assert_eq!(replaced("a-b-c", &matches("a-b-c", "-", LIMIT), "").unwrap().1, "b");
        assert_eq!(replaced(text, &[], "x"), None);
    }

    #[test]
    fn go_to_line_reads_a_line_and_maybe_a_column() {
        assert_eq!(line_and_column("12"), Some((12, None)));
        assert_eq!(line_and_column(" 12:5 "), Some((12, Some(5))));
        assert_eq!(line_and_column("12,5"), Some((12, Some(5))));
        assert_eq!(line_and_column("12:"), Some((12, None)));
        assert_eq!(line_and_column("0"), None);
        assert_eq!(line_and_column("twelve"), None);
        assert_eq!(line_and_column(""), None);
    }

    #[test]
    fn a_bracket_at_the_caret_finds_its_partner() {
        let text = "call(a[1], { b(c) })";
        // Right after the caret, or right before it; the one after wins.
        assert_eq!(bracket_pair(text, 4, BRACKET_REACH), Some((4, 19)));
        assert_eq!(bracket_pair(text, 20, BRACKET_REACH), Some((4, 19)));
        assert_eq!(bracket_pair(text, 6, BRACKET_REACH), Some((6, 8)));
        assert_eq!(bracket_pair(text, 11, BRACKET_REACH), Some((11, 18)));
        assert_eq!(bracket_pair(text, 17, BRACKET_REACH), Some((14, 16)), "the one before the caret");
        // No bracket there, one with no partner, one whose partner is out of reach.
        assert_eq!(bracket_pair(text, 2, BRACKET_REACH), None);
        assert_eq!(bracket_pair("((", 0, BRACKET_REACH), None);
        assert_eq!(bracket_pair(")", 0, BRACKET_REACH), None);
        assert_eq!(bracket_pair(text, 4, 5), None);
        assert_eq!(bracket_pair("", 0, BRACKET_REACH), None);
    }
}

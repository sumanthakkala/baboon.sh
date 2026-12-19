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
}

//! A few known fields, read straight out of a JSON line's bytes.
//!
//! Why not decode the line: a session's spend is the sum of every call it ever made, and the
//! logs hold tens of thousands of records — a Claude Code reply's record is a couple of
//! kilobytes and can be a hundred and sixty. Decoding each one to add four numbers is what
//! makes a gigabyte of history expensive; reading the four numbers where they lie costs a
//! search and a handful of digits.
//!
//! Why it cannot pick up the wrong number: a key's bytes cannot appear inside a JSON string. A
//! quote inside a string is written `\"`, so the text of a message that talks about
//! `"input_tokens":` is stored as `\"input_tokens\":` and never matches a needle that starts
//! and ends with a real quote. What is left is another *structural* key of the same name
//! elsewhere in the record — a tool call's arguments, say — and against that the callers pass a
//! window: the numbers are read from the few hundred bytes around the marker the line was found
//! by, never from the whole line.

use std::ops::Range;

/// Where `needle` starts in `haystack`, or `None`.
pub fn search(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    let (first, rest) = (needle[0], &needle[1..]);
    let last_start = haystack.len() - needle.len();
    let mut from = 0;
    while from <= last_start {
        // The first byte by a fast scan, the rest compared in place.
        let hit = from + haystack[from..=last_start].iter().position(|b| *b == first)?;
        if &haystack[hit + 1..hit + needle.len()] == rest {
            return Some(hit);
        }
        from = hit + 1;
    }
    None
}

/// Where `needle` starts within `range` of the line, or `None`. The range is clamped to the line
/// (it may start below zero: callers ask for a window around an anchor).
pub fn find(line: &[u8], needle: &[u8], range: Range<isize>) -> Option<usize> {
    let lower = range.start.max(0) as usize;
    let upper = (range.end.max(0) as usize).min(line.len());
    if upper <= lower {
        return None;
    }
    search(&line[lower..upper], needle).map(|at| at + lower)
}

/// The whole line as a range, for the callers that mean "anywhere in the record".
pub fn whole(line: &[u8]) -> Range<isize> {
    0..line.len() as isize
}

/// The non-negative integer written after `key` within `range` — `"output_tokens":2585` — or
/// `None` when the key is not there or is not followed by digits. A fractional part is ignored:
/// these are counts, and `2585.0` should still read as 2585 rather than as nothing.
pub fn int(line: &[u8], key: &[u8], range: Range<isize>) -> Option<i64> {
    let start = find(line, key, range)?;
    let mut index = start + key.len();
    while index < line.len() && line[index] == b' ' {
        index += 1;
    }
    let (mut value, mut digits) = (0i64, 0);
    while index < line.len() && line[index].is_ascii_digit() && digits < 18 {
        value = value * 10 + i64::from(line[index] - b'0');
        index += 1;
        digits += 1;
    }
    (digits > 0).then_some(value)
}

/// The bytes of the string written after `key` within `range`, when it ends within `limit`
/// bytes. The key carries the value's opening quote — `"model":"` — and may carry the start of
/// the value itself: `"id":"msg_` finds an API message's id and nothing else called `id`.
///
/// `None` when the key is not there, the value runs past the limit (how a needle that landed in
/// the wrong place stops rather than copying a message body), or the value holds an escape:
/// every field read this way — a model, an id, a stamp — has none.
fn string_bounds(line: &[u8], key: &[u8], range: Range<isize>, limit: usize) -> Option<Range<usize>> {
    let start = find(line, key, range)?;
    let first = start + key.len();
    let end = line.len().min(first + limit);
    for (index, byte) in line.iter().enumerate().take(end).skip(first) {
        match byte {
            b'"' => return Some(first..index),
            b'\\' => return None,
            _ => {}
        }
    }
    None
}

pub fn string(line: &[u8], key: &[u8], range: Range<isize>, limit: usize) -> Option<String> {
    string_bounds(line, key, range, limit).map(|bounds| String::from_utf8_lossy(&line[bounds]).into_owned())
}

/// A 64-bit digest (FNV-1a) of the first of `keys` that is there and not empty, for an identity
/// that has to be kept but never shown: the several records of one API call carry one request
/// id, and remembering a few of those costs eight bytes each rather than a string each.
pub fn digest(line: &[u8], keys: &[&[u8]], range: Range<isize>) -> Option<u64> {
    for key in keys {
        let Some(bounds) = string_bounds(line, key, range.clone(), 128).filter(|b| !b.is_empty()) else { continue };
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in &line[bounds] {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3);
        }
        return Some(hash);
    }
    None
}

/// `2026-09-03T22:10:27.649Z` as whole seconds since 1970. `None` unless the value has the
/// shape every harness writes: a UTC date and time, to the second, ending in `Z`.
pub fn seconds(line: &[u8], key: &[u8], range: Range<isize>) -> Option<i64> {
    let bounds = string_bounds(line, key, range, 40)?;
    let value = &line[bounds];
    if value.len() < 20 || value[value.len() - 1] != b'Z' || value[4] != b'-' || value[10] != b'T' {
        return None;
    }
    let digits = |offset: usize, count: usize| -> Option<i64> {
        value[offset..offset + count].iter().try_fold(0i64, |sum, byte| byte.is_ascii_digit().then(|| sum * 10 + i64::from(byte - b'0')))
    };
    let (year, month, day) = (digits(0, 4)?, digits(5, 2)?, digits(8, 2)?);
    let (hour, minute, second) = (digits(11, 2)?, digits(14, 2)?, digits(17, 2)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some(crate::time::days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_read_where_they_lie_and_only_inside_the_window() {
        let line = br#"{"tool":{"input_tokens":999},"usage":{"input_tokens":12,"output_tokens": 2585.0,"cache_read_input_tokens":40}}"#;
        let anchor = find(line, b"\"cache_read_input_tokens\":", whole(line)).unwrap() as isize;
        assert_eq!(int(line, b"\"input_tokens\":", whole(line)), Some(999), "the whole line finds the wrong one first");
        assert_eq!(int(line, b"\"input_tokens\":", anchor - 60..anchor + 100), Some(12));
        assert_eq!(int(line, b"\"output_tokens\":", anchor - 60..anchor + 100), Some(2585));
        assert_eq!(int(line, b"\"missing\":", whole(line)), None);
        assert_eq!(int(br#"{"n":"7"}"#, b"\"n\":", 0..9), None, "a string is not a count");
        // A window that starts before the line is clamped.
        assert_eq!(int(line, b"\"input_tokens\":", -500..40), Some(999));
    }

    #[test]
    fn a_key_inside_a_message_is_escaped_and_never_matches() {
        let line = br#"{"text":"it said \"input_tokens\":5 here","input_tokens":8}"#;
        assert_eq!(int(line, b"\"input_tokens\":", whole(line)), Some(8));
    }

    #[test]
    fn strings_stop_at_the_limit_and_at_an_escape() {
        let line = br#"{"model":"claude-opus-5","id":"msg_01","note":"a\"b","requestId":""}"#;
        assert_eq!(string(line, b"\"model\":\"", whole(line), 64).as_deref(), Some("claude-opus-5"));
        assert_eq!(string(line, b"\"model\":\"", whole(line), 5), None);
        assert_eq!(string(line, b"\"note\":\"", whole(line), 64), None);
        // An empty request id falls through to the next key.
        let by_message = digest(line, &[b"\"requestId\":\"", b"\"id\":\"msg_"], whole(line));
        assert!(by_message.is_some());
        assert_eq!(by_message, digest(br#"{"id":"msg_01"}"#, &[b"\"id\":\"msg_"], 0..15));
        assert_ne!(by_message, digest(br#"{"id":"msg_02"}"#, &[b"\"id\":\"msg_"], 0..15));
    }

    #[test]
    fn stamps_are_read_without_a_formatter() {
        let line = br#"{"timestamp":"2026-09-28T02:41:52.250Z","other":"2026-09-28T02:41:52+00:00"}"#;
        assert_eq!(seconds(line, b"\"timestamp\":\"", whole(line)), Some(1_790_563_312));
        assert_eq!(seconds(line, b"\"other\":\"", whole(line)), None);
        assert_eq!(search(b"aaab", b"ab"), Some(2));
        assert_eq!(search(b"abc", b"abcd"), None);
    }
}

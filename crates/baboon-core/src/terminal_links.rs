//! Where a link in a terminal's text leads: a web address, or a file on disk. The terminal finds
//! the link text under the pointer (a URL, or a path with a slash, `~`, `.`, or `/` in front,
//! optionally `:line:column` after); this decides what the app does with it. A path counts only
//! when it resolves to a file that exists — absolute, under `~`, or relative to the shell's
//! working directory — so a hand pointer is never a promise the click cannot keep.

use std::ops::Range;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Url(String),
    /// A file on disk, and the line the text named after a colon (`main.swift:12`).
    File {
        path: String,
        line: Option<usize>,
    },
}

/// The target of `link`, looking at this Mac's disk and the user's home.
pub fn target(link: &str, cwd: Option<&str>) -> Option<Target> {
    let home = std::env::var("HOME").unwrap_or_default();
    target_with(link, cwd, &home, |path| Path::new(path).is_file())
}

pub fn target_with(link: &str, cwd: Option<&str>, home: &str, file_exists: impl Fn(&str) -> bool) -> Option<Target> {
    let trimmed = link.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut body = trimmed.to_string();
    if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("file://") {
        // `file://host/path`: the path is what counts, its escapes undone.
        let rest = &trimmed[7..];
        body = percent_decoded(&rest[rest.find('/')?..]);
    } else if let Some(scheme) = scheme(trimmed) {
        // `https://…`, `mailto:…` and the like are the system's to open. A Windows-style or
        // scheme-looking path (`c:/x`) is not a thing on a Mac, so a scheme wins.
        let rest = &trimmed[scheme.len() + 1..];
        let has_host = rest.strip_prefix("//").is_some_and(|rest| !rest.is_empty() && !rest.starts_with(['/', '?', '#']));
        return (has_host || scheme == "mailto" || scheme == "tel").then(|| Target::Url(trimmed.to_string()));
    }
    // `:line` and `:line:col` at the end; a colon inside a path is left alone.
    let (path, line) = split_line(&body);
    let line = line.and_then(|line| line.split(':').next()?.parse().ok());
    if path.is_empty() {
        return None;
    }
    let expanded = if path == "~" {
        home.to_string()
    } else if let Some(rest) = path.strip_prefix("~/") {
        format!("{home}/{rest}")
    } else if path.starts_with('/') {
        path.to_string()
    } else {
        format!("{}/{path}", cwd?)
    };
    let standardized = standardized(&expanded);
    file_exists(&standardized).then_some(Target::File { path: standardized, line })
}

/// The scheme a web address opens with, lower-cased, when the text has one: letters, digits,
/// `+`, `-` and `.` before the first colon, a letter first, and nothing of a path before it.
fn scheme(text: &str) -> Option<String> {
    let colon = text.find(':')?;
    let name = &text[..colon];
    let valid =
        name.starts_with(|first: char| first.is_ascii_alphabetic()) && name.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    (valid && !text.contains(char::is_whitespace)).then(|| name.to_ascii_lowercase()).filter(|name| name != "file")
}

/// Where a link written in a document leads: a web address, or a file that exists — one
/// beside the document (`base` is the document's folder), under `~`, or named in full. A
/// path's `#section` and `?query` belong to the page, not the file, and its escapes are
/// undone (`My%20Notes.md`). A link to a place in the same page (`#section`) leads nowhere.
pub fn document_target(link: &str, base: Option<&str>) -> Option<Target> {
    let home = std::env::var("HOME").unwrap_or_default();
    document_target_with(link, base, &home, |path| Path::new(path).is_file())
}

pub fn document_target_with(link: &str, base: Option<&str>, home: &str, file_exists: impl Fn(&str) -> bool) -> Option<Target> {
    let trimmed = link.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.contains("://") || lower.starts_with("mailto:") || lower.starts_with("tel:") {
        return target_with(trimmed, base, home, file_exists);
    }
    let path = trimmed.split(['#', '?']).next().unwrap_or("");
    target_with(&percent_decoded(path), base, home, file_exists)
}

pub fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let hex =
            (bytes[index] == b'%').then(|| text.get(index + 1..index + 3).and_then(|pair| u8::from_str_radix(pair, 16).ok())).flatten();
        out.push(hex.unwrap_or(bytes[index]));
        index += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `path:12:5` as `("path", Some("12:5"))`; a body with no line after it as itself.
fn split_line(body: &str) -> (&str, Option<&str>) {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let mut parts = body.rsplitn(3, ':');
    let last = parts.next().unwrap_or("");
    let Some(middle) = parts.next() else { return (body, None) };
    if !digits(last) {
        return (body, None);
    }
    match parts.next() {
        Some(_) if digits(middle) => {
            let cut = body.len() - last.len() - middle.len() - 2;
            (&body[..cut], Some(&body[cut + 1..]))
        }
        _ => {
            let cut = body.len() - last.len() - 1;
            (&body[..cut], Some(&body[cut + 1..]))
        }
    }
}

/// `.` and `..` taken out, doubled slashes made one, and a leading `/private` dropped when the
/// path without it is there too (which is how a Mac shows its temporary folders).
fn standardized(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let joined = format!("/{}", parts.join("/"));
    match joined.strip_prefix("/private") {
        Some(short) if short.starts_with('/') && Path::new(short).exists() => short.to_string(),
        _ => joined,
    }
}

// MARK: Finding links in a line of text

/// One link in a line: where it starts and ends, in characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub range: Range<usize>,
    pub text: String,
}

const SCHEMES: [&str; 7] = ["https://", "http://", "ftp://", "ssh://", "git://", "file://", "mailto:"];

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// What a segment of a relative path is made of; a rooted one may hold a `~` too.
fn segment(c: char, rooted: bool) -> bool {
    word(c) || "-.+@%".contains(c) || (rooted && c == '~')
}

/// The end of `:line` or `:line:col` starting at `at`, or `at` when there is none.
fn line_suffix(chars: &[char], at: usize) -> usize {
    let digits = |from: usize| chars[from.min(chars.len())..].iter().take_while(|c| c.is_ascii_digit()).count();
    if chars.get(at) != Some(&':') || digits(at + 1) == 0 {
        return at;
    }
    let end = at + 1 + digits(at + 1);
    if chars.get(end) == Some(&':') && digits(end + 1) > 0 {
        return end + 1 + digits(end + 1);
    }
    end
}

/// Segments parted by single slashes from `at`: the end of the last whole one, and how many.
fn segments(chars: &[char], at: usize, rooted: bool) -> (usize, usize) {
    let run = |from: usize| chars[from..].iter().take_while(|c| segment(**c, rooted)).count();
    let mut end = at + run(at);
    let mut count = usize::from(end > at);
    while count > 0 && chars.get(end) == Some(&'/') && end + 1 < chars.len() && run(end + 1) > 0 {
        end += 1 + run(end + 1);
        count += 1;
    }
    (end, count)
}

fn link_at(chars: &[char], at: usize) -> Option<usize> {
    // A web address: its scheme, then everything up to a space, a bracket or a quote.
    for scheme in SCHEMES {
        let length = scheme.chars().count();
        if chars.len() >= at + length && chars[at..at + length].iter().copied().eq(scheme.chars()) {
            let body = chars[at + length..].iter().take_while(|c| !c.is_whitespace() && !"<>\"'`]".contains(**c)).count();
            if body > 0 {
                return Some(at + length + body);
            }
        }
    }
    let before = at.checked_sub(1).map(|index| chars[index]);
    // A path from `/`, `~`, `.` or `..`.
    if !before.is_some_and(|c| word(c) || "@%.-".contains(c)) {
        let prefixes: &[usize] = match chars[at] {
            '~' => &[1],
            '.' if chars.get(at + 1) == Some(&'.') => &[2, 1],
            '.' => &[1],
            _ => &[0],
        };
        for prefix in prefixes {
            if chars.get(at + prefix) == Some(&'/') {
                let (end, count) = segments(chars, at + prefix + 1, true);
                if count > 0 {
                    return Some(line_suffix(chars, end));
                }
            }
        }
    }
    // A relative path with a slash in it.
    if !before.is_some_and(|c| word(c) || "@%./-".contains(c)) {
        let (end, count) = segments(chars, at, false);
        if count > 1 {
            return Some(line_suffix(chars, end));
        }
    }
    None
}

/// The links in `text`, in order, as character ranges: web addresses (`https://…` and its kin);
/// a path from `/`, `~` or `.`; a relative path with a slash in it (`src/login.ts`, `a/b/c`),
/// with an optional `:line` or `:line:col` after any of them. Trailing punctuation is left out.
/// Cheap enough to run over every visible row of a terminal each time its output settles.
pub fn runs(text: &str) -> Vec<Run> {
    if !text.contains('/') && !text.contains(':') {
        return Vec::new();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        let Some(end) = link_at(&chars, at) else {
            at += 1;
            continue;
        };
        let mut body: Vec<char> = chars[at..end].to_vec();
        // `See https://x.y/z.` — the full stop is the sentence's; a `)` that closes nothing in
        // the link is the sentence's too.
        while let Some(last) = body.last().copied() {
            let count = |wanted: char| body.iter().filter(|c| **c == wanted).count();
            if ".,;:!?'\"".contains(last) || (last == ')' && count(')') > count('(')) {
                body.pop();
            } else {
                break;
            }
        }
        let found: String = body.iter().collect();
        if !body.is_empty() && plausible(&found) {
            out.push(Run { range: at..at + body.len(), text: found });
        }
        at = end;
    }
    out
}

/// A relative path is a path when it names a file (a dot in its last part, or a line after it)
/// or runs two folders deep; `and/or`, `TCP/IP` and `1/2` are words.
fn plausible(body: &str) -> bool {
    if body.contains("://") || body.starts_with("mailto:") || body.starts_with(['/', '~', '.']) {
        return true;
    }
    let (path, line) = split_line(body);
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    if parts.iter().all(|part| part.chars().all(char::is_numeric)) {
        return false;
    }
    if line.is_some() {
        return true;
    }
    parts.last().is_some_and(|last| last.contains('.') && !last.starts_with('.')) || parts.len() >= 3
}

/// The web links written out in a text, each once, in the order they appear: `http` or `https`
/// up to the first space, bracket or quote, without the punctuation a sentence ends on.
pub fn web_links(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("http") {
        let tail = &rest[at..];
        let scheme = if tail.starts_with("https://") {
            8
        } else if tail.starts_with("http://") {
            7
        } else {
            rest = &tail[4..];
            continue;
        };
        let end = tail.find(|c: char| c.is_whitespace() || "<>()[]\"'".contains(c)).unwrap_or(tail.len());
        let link = tail[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']);
        if link.len() > scheme && !found.iter().any(|one| one == link) {
            found.push(link.to_string());
        }
        rest = &tail[end.max(4)..];
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(line: &str) -> Vec<String> {
        runs(line).into_iter().map(|run| run.text).collect()
    }

    #[test]
    fn web_addresses_are_found_without_the_sentences_punctuation() {
        assert_eq!(
            texts("The published page is unchanged in substance: ⧉ https://example.com/artifact/Ab12Cd34Ef56."),
            ["https://example.com/artifact/Ab12Cd34Ef56"]
        );
        assert_eq!(
            texts("see (https://en.wikipedia.org/wiki/Foo_(bar)) and https://x.y/z?a=1&b=2, ok"),
            ["https://en.wikipedia.org/wiki/Foo_(bar)", "https://x.y/z?a=1&b=2"]
        );
        assert_eq!(texts("mail mailto:a@b.c now"), ["mailto:a@b.c"]);
    }

    #[test]
    fn paths_are_found_and_words_with_a_slash_are_not() {
        assert_eq!(
            texts("Edited /Users/me/Projects/app/src/login.ts:12 and ~/notes.md, then ./run.sh"),
            ["/Users/me/Projects/app/src/login.ts:12", "~/notes.md", "./run.sh"]
        );
        assert_eq!(
            texts("in src/login.ts:3:4 and packages/api/src, and/or TCP/IP on 09/16/2026 at 1/2"),
            ["src/login.ts:3:4", "packages/api/src"]
        );
        assert_eq!(texts("plain words, no links here"), Vec::<String>::new());
        assert_eq!(texts("up in ../lib/x.rs and a/b and time 12:30"), ["../lib/x.rs"]);
    }

    #[test]
    fn ranges_are_in_characters() {
        let found = runs("⧉ https://a.b/c.");
        assert_eq!(found, [Run { range: 2..15, text: "https://a.b/c".into() }]);
    }

    #[test]
    fn a_path_leads_to_a_file_that_exists() {
        let folder = std::env::temp_dir().join(format!("baboon-links-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("src")).unwrap();
        std::fs::write(folder.join("src/main.swift"), "x").unwrap();
        let cwd = folder.to_string_lossy().to_string();
        let main = standardized(&format!("{cwd}/src/main.swift"));
        let file = |line: Option<usize>| Some(Target::File { path: main.clone(), line });

        assert_eq!(
            target("src/main.swift:12:5", Some(&cwd)),
            file(Some(12)),
            "a relative path with a line resolves against the shell's folder"
        );
        assert_eq!(target("./src/main.swift", Some(&cwd)), file(None));
        assert_eq!(target("src/../src/main.swift:3", Some(&cwd)), file(Some(3)));
        assert_eq!(target(&main, None), file(None), "an absolute path needs no folder");
        assert_eq!(target(&format!("file://{main}"), None), file(None));
        assert_eq!(target("src/main.swift", None), None, "a relative path needs a folder to be relative to");
        assert_eq!(target("src/", Some(&cwd)), None, "a folder is not a file to open");
        assert_eq!(target("/nowhere/x.txt", Some(&cwd)), None, "a path to nothing is not a link");
        assert_eq!(target("", Some(&cwd)), None);
        assert_eq!(
            target_with("~/x.md", None, "/Users/me", |path| path == "/Users/me/x.md"),
            Some(Target::File { path: "/Users/me/x.md".into(), line: None }),
            "~ is home"
        );
        assert_eq!(
            target_with("file:///tmp/my%20notes.md", None, "", |path| path == "/tmp/my notes.md"),
            Some(Target::File { path: "/tmp/my notes.md".into(), line: None })
        );
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_web_address_is_the_systems_to_open() {
        let url = |text: &str| Some(Target::Url(text.to_string()));
        assert_eq!(target("https://example.com/a/b?x=1", None), url("https://example.com/a/b?x=1"));
        assert_eq!(target("http://localhost:3000/", Some("/tmp")), url("http://localhost:3000/"));
        assert_eq!(target("mailto:a@b.c", None), url("mailto:a@b.c"));
        assert_eq!(target("example.com", None), None, "no scheme and no file: nothing");
        assert_eq!(target("c:/x", Some("/tmp")), None, "a scheme wins over a path");
    }

    #[test]
    fn a_link_in_a_document_leads_beside_the_document_or_to_the_web() {
        let there = |path: &str| ["/repo/docs/guide.md", "/repo/README.md", "/repo/docs/My Notes.md", "/Users/me/notes.md"].contains(&path);
        let leads = |link: &str| document_target_with(link, Some("/repo/docs"), "/Users/me", there);
        let file = |path: &str| Some(Target::File { path: path.into(), line: None });
        assert_eq!(leads("guide.md"), file("/repo/docs/guide.md"));
        assert_eq!(leads("./guide.md#install"), file("/repo/docs/guide.md"));
        assert_eq!(leads("../README.md?plain=1"), file("/repo/README.md"));
        assert_eq!(leads("My%20Notes.md"), file("/repo/docs/My Notes.md"));
        assert_eq!(leads("~/notes.md"), file("/Users/me/notes.md"));
        assert_eq!(leads("file:///repo/README.md"), file("/repo/README.md"));
        assert_eq!(leads("https://example.com/a#b"), Some(Target::Url("https://example.com/a#b".into())));
        assert_eq!(leads("mailto:someone@example.com"), Some(Target::Url("mailto:someone@example.com".into())));
        // A place in the same page, a file that is not there, a path with no folder to start from.
        assert_eq!(leads("#install"), None);
        assert_eq!(leads("missing.md"), None);
        assert_eq!(document_target_with("guide.md", None, "/Users/me", there), None);
    }

    #[test]
    fn the_links_of_a_text_once_each_and_without_the_sentence_around_them() {
        let text = "See https://example.com/a?b=1, then (http://localhost:3000/x) and https://example.com/a?b=1. \
                    Not a link: http, https:// or httpfoo. [docs](https://docs.rs/gpui)! \"https://quoted.dev\"";
        assert_eq!(web_links(text), ["https://example.com/a?b=1", "http://localhost:3000/x", "https://docs.rs/gpui", "https://quoted.dev"]);
        assert!(web_links("no links — only words, and é accents").is_empty());
    }
}

//! Cuts a Markdown document into consecutive runs of whole top-level blocks, so a long page
//! can sit in a lazy stack and only the runs near the viewport are laid out.
//!
//! A cut is made only where CommonMark is certain to start a new top-level block, so
//! rendering the runs one after another gives the page that rendering the whole text would:
//! before an ATX heading, and — once a run is long enough — before a paragraph that follows a
//! blank line. Never inside a fenced code block, never before an indented line, a list item,
//! a block quote, a table row or raw HTML. Link reference definitions are document-wide, so
//! they are copied to the end of every run.

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Chunk {
    pub id: usize,
    pub text: String,
    /// The level of the heading that opens the run, if one does.
    pub heading_level: Option<usize>,
}

/// Bounds on what is laid out natively. A run is laid out whole when it is on screen, so the
/// run is bounded as well as the document; over budget, Markdown opens as source.
pub mod budget {
    pub const RUN_BYTES: usize = 128 * 1024;
    pub const RUN_LINES: usize = 2_000;
    pub const DOCUMENT_BYTES: usize = 512 * 1024;
    pub const DOCUMENT_LINES: usize = 20_000;
}

/// The lines of `text` ended by a bare line feed: a
/// carriage return and line feed together do not split.
fn lines_of(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let (mut lines, mut start) = (Vec::new(), 0);
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'\n' && (index == 0 || bytes[index - 1] != b'\r') {
            lines.push(&text[start..index]);
            start = index + 1;
        }
    }
    lines.push(&text[start..]);
    lines
}

/// The document as runs of about `target_lines` lines each, cut only at block starts. A
/// document under twice the target is left whole. Pass `between_list_items` to also cut a
/// long list between its top-level items.
pub fn chunks(text: &str, target_lines: usize, between_list_items: bool) -> Vec<Chunk> {
    let lines = lines_of(text);
    if lines.len() <= target_lines * 2 {
        return vec![Chunk { id: 0, text: text.to_string(), heading_level: heading_level(lines.first().copied().unwrap_or("")) }];
    }
    let mut runs: Vec<Vec<&str>> = vec![Vec::new()];
    let mut references: Vec<&str> = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    for (index, line) in lines.iter().copied().enumerate() {
        if fence.is_none() {
            let run_length = runs.last().map(Vec::len).unwrap_or(0);
            if index > 0 && run_length > 0 && cuts(line, lines[index - 1], run_length, target_lines, between_list_items) {
                runs.push(Vec::new());
            }
            if is_reference_definition(line) {
                references.push(line);
            }
        }
        runs.last_mut().expect("a run").push(line);
        // Fences open and close after the cut is decided: the opening line belongs to the
        // run the cut began, and a closing line never starts one.
        match fence {
            Some(open) if closes_fence(line, open) => fence = None,
            Some(_) => {}
            None => fence = opens_fence(line),
        }
    }
    let trailer = if references.is_empty() { String::new() } else { format!("\n\n{}", references.join("\n")) };
    runs.iter()
        .enumerate()
        .map(|(id, run)| {
            let body = run.join("\n");
            let own = run.iter().filter(|line| is_reference_definition(line)).count();
            let text = if own > 0 && references.len() == own { body } else { body + &trailer };
            Chunk { id, text, heading_level: heading_level(run.first().copied().unwrap_or("")) }
        })
        .collect()
}

fn cuts(line: &str, previous: &str, run_length: usize, target: usize, between_list_items: bool) -> bool {
    if heading_level(line).is_some() {
        return true;
    }
    if run_length < target {
        return false;
    }
    if previous.chars().all(char::is_whitespace) {
        return starts_paragraph(line);
    }
    between_list_items && starts_list_item(line)
}

/// A list item at the left margin: `- `, `* `, `+ `, or digits and `.`/`)` then a space.
pub fn starts_list_item(line: &str) -> bool {
    let mut characters = line.chars();
    let Some(first) = characters.next() else { return false };
    if matches!(first, '-' | '*' | '+') {
        return characters.next() == Some(' ');
    }
    if !first.is_numeric() {
        return false;
    }
    let mut after = line.chars().skip_while(|c| c.is_numeric());
    matches!(after.next(), Some('.' | ')')) && after.next() == Some(' ')
}

fn unindented(line: &str) -> &str {
    let spaces = line.bytes().take(3).take_while(|byte| *byte == b' ').count();
    &line[spaces..]
}

/// `# Title` through `###### Title`, with up to three spaces of indentation.
pub fn heading_level(line: &str) -> Option<usize> {
    let rest = unindented(line);
    let level = rest.chars().take(7).take_while(|c| *c == '#').count();
    let after = rest[level..].chars().next();
    ((1..=6).contains(&level) && matches!(after, None | Some(' ' | '\t'))).then_some(level)
}

/// A line that can only begin a paragraph: text at the left margin, with none of the
/// characters that open another kind of block or continue one.
fn starts_paragraph(line: &str) -> bool {
    let Some(first) = line.chars().next().filter(|first| !first.is_whitespace()) else { return false };
    if matches!(first, '-' | '*' | '+' | '>' | '|' | '#' | '`' | '~' | '<' | '=') {
        return false;
    }
    // `1.` and `1)` open ordered lists; `2024 was` does not.
    !(first.is_numeric() && matches!(line.chars().find(|c| !c.is_numeric()), Some('.' | ')')))
}

fn opens_fence(line: &str) -> Option<(char, usize)> {
    let rest = unindented(line);
    let marker = rest.chars().next().filter(|marker| matches!(marker, '`' | '~'))?;
    let run = rest.chars().take_while(|c| *c == marker).count();
    // A backtick fence's info string may not contain a backtick.
    (run >= 3 && !(marker == '`' && rest[run..].contains('`'))).then_some((marker, run))
}

fn closes_fence(line: &str, open: (char, usize)) -> bool {
    let rest = unindented(line);
    let run = rest.chars().take_while(|c| *c == open.0).count();
    run >= open.1 && rest[run..].chars().all(char::is_whitespace)
}

/// `[label]: destination`, the one construct whose meaning reaches across the document.
pub fn is_reference_definition(line: &str) -> bool {
    let Some(rest) = unindented(line).strip_prefix('[') else { return false };
    let Some(close) = rest.find(']') else { return false };
    let Some(after) = rest[close + 1..].strip_prefix(':') else { return false };
    !rest[..close].chars().all(char::is_whitespace) && !after.chars().all(char::is_whitespace)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(count: usize, make: impl Fn(usize) -> String) -> String {
        (0..count).map(make).collect::<Vec<_>>().join("\n")
    }

    fn joined(chunks: &[Chunk]) -> String {
        chunks.iter().map(|chunk| chunk.text.as_str()).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn a_short_document_is_one_run_and_runs_begin_at_headings_keeping_every_line() {
        let text = lines(60, |i| format!("line {i}"));
        let one = chunks(&text, 48, false);
        assert_eq!((one.len(), one[0].text.as_str()), (1, text.as_str()));
        assert_eq!(chunks("# Title\n\nHello", 48, false)[0].heading_level, Some(1));
        assert_eq!(
            chunks(&lines(200, |i| format!("line {i}\r")), 10, false).len(),
            1,
            "a line feed after a carriage return does not split"
        );

        let mut text = String::new();
        for section in 1..=12 {
            text += &format!("## Section {section}\n\n{}\n", lines(20, |i| format!("Paragraph {section}.{i} of prose.\n")));
        }
        let cut = chunks(&text, 10, false);
        assert!(cut.len() > 6);
        assert!(
            cut.iter().skip(1).all(|c| c.heading_level == Some(2) || c.text.chars().next().is_some_and(char::is_alphabetic)),
            "a run begins at a heading or at a paragraph"
        );
        assert_eq!(joined(&cut), text, "nothing is lost or added when runs are joined again");
        assert_eq!(cut.iter().map(|c| c.id).collect::<Vec<_>>(), (0..cut.len()).collect::<Vec<_>>());
        assert_eq!(
            [heading_level("   ### x"), heading_level("    # x"), heading_level("#x"), heading_level("####### x"), heading_level("#")],
            [Some(3), None, None, None, Some(1)]
        );
    }

    #[test]
    fn nothing_is_cut_inside_a_fence_a_list_a_quote_a_table_or_indented_code() {
        let mut text = "# Top\n\n```swift\n".to_string();
        text += &lines(120, |i| format!("# not a heading {i}\n"));
        text += "```\n\n";
        text += &(lines(120, |i| format!("- item {i}")) + "\n\n");
        text += &(lines(120, |i| format!("> quoted {i}")) + "\n\n");
        text += "Plain paragraph at the end.\n";
        let cut = chunks(&text, 10, false);
        assert_eq!(
            cut.len(),
            2,
            "one run for the heading, fence, list and quote — which allow no cut — and one for the paragraph after them"
        );
        assert!(cut[0].text.ends_with("> quoted 119\n"));
        assert_eq!(cut[1].text, "Plain paragraph at the end.\n");
        let tilde = format!("~~~\n{}~~~\n\nAfter.\n", lines(80, |i| format!("text {i}\n\n")));
        assert_eq!(chunks(&tilde, 10, false).len(), 2, "a tilde fence holds together the same way");

        let mut text = "# Top\n\n".to_string();
        text += &lines(60, |i| format!("{}. step\n", i + 1));
        text += &format!("\n{}", lines(60, |i| format!("    code {i}\n")));
        text += &format!("\n{}", lines(60, |_| "| a | b |\n".to_string()));
        text += "\n2024 was a year.\n";
        let cut = chunks(&text, 10, false);
        assert_eq!(cut.len(), 2);
        assert_eq!(cut[1].text, "2024 was a year.\n", "a paragraph that starts with a number that is not a list marker may begin a run");
    }

    #[test]
    fn every_run_gets_the_link_reference_definitions() {
        let mut text = "See [the docs][docs] and [the spec][spec].\n\n".to_string();
        for section in 1..=6 {
            text += &format!("## Section {section}\n\n{}\n", lines(20, |i| format!("Prose {i} with [a link][docs].\n")));
        }
        text += "[docs]: https://example.com/docs\n[spec]: https://example.com/spec \"The spec\"\n";
        let cut = chunks(&text, 10, false);
        assert!(cut.len() > 3);
        for chunk in &cut {
            assert!(chunk.text.contains("[docs]: https://example.com/docs"), "run {} can resolve its links", chunk.id);
            assert!(chunk.text.contains("[spec]: https://example.com/spec"));
        }
        assert_eq!(cut.last().unwrap().text.matches("[docs]: ").count(), 1, "the run that holds them all is not given them twice");
        assert!(is_reference_definition("  [x]: /url"));
        assert!(
            !is_reference_definition("[x] not a definition") && !is_reference_definition("[]: /url") && !is_reference_definition("[x]:  ")
        );
    }

    #[test]
    fn a_long_list_is_cut_between_its_items_when_asked() {
        let list = (1..=12).map(|i| format!("- item {i} with a few words after it")).collect::<Vec<_>>().join("\n");
        let text = format!("Intro line.\n\n{list}\n\nAfter the list.");
        assert_eq!(chunks(&text, 4, false).len(), 2, "a list is one block: cut only after it");
        let cut = chunks(&text, 4, true);
        assert!(cut.len() >= 4, "cut between top-level items once a run is long enough");
        assert!(
            cut.iter().skip(1).all(|c| c.text.starts_with("- item") || c.text.starts_with("After")),
            "every run after the first opens on an item, or on what follows the list"
        );
        assert_eq!(joined(&cut), text, "nothing lost, nothing added");
        assert!(
            starts_list_item("1. one")
                && starts_list_item("- x")
                && starts_list_item("12) x")
                && !starts_list_item("  - nested")
                && !starts_list_item("-x")
                && !starts_list_item("2024 was")
        );
    }
}

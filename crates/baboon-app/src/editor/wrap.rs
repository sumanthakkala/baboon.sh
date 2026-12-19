//! Word wrap for the editor: where each line breaks at a given width, in columns.
//!
//! The editor's text is monospaced, so a line's breaks are found by counting characters (a tab
//! is four columns) rather than by shaping it: a whole document's breaks are a pass over its
//! bytes, cheap enough to redo after every keystroke for the documents that wrap (Markdown under
//! its budget). A character wider than one column (CJK, emoji)
//! is counted as one, so such a row can run a little past the edge; it is still drawn whole.

use std::ops::Range;

/// How many columns a tab takes, as the editor draws it.
const TAB_COLUMNS: usize = 4;

/// The byte offsets at which a line's rows after the first begin, wrapped at `columns`: after
/// the last space that fits, else (a word longer than the row) at the edge. Spaces at the end of
/// a row hang past it rather than starting the next one.
pub fn breaks(line: &str, columns: usize) -> Vec<usize> {
    let columns = columns.max(1);
    let mut out = Vec::new();
    let (mut row_start, mut used, mut after_space) = (0, 0, None::<usize>);
    for (at, ch) in line.char_indices() {
        let width = if ch == '\t' { TAB_COLUMNS } else { 1 };
        if used + width > columns && at > row_start && !ch.is_whitespace() {
            let cut = after_space.filter(|after| *after > row_start).unwrap_or(at);
            out.push(cut);
            used = line[cut..at].chars().map(|ch| if ch == '\t' { TAB_COLUMNS } else { 1 }).sum();
            row_start = cut;
            after_space = None;
        }
        used += width;
        if ch == ' ' || ch == '\t' {
            after_space = Some(at + ch.len_utf8());
        }
    }
    out
}

/// One row on screen: a whole line, or one part of a wrapped one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// The line it is part of, counted from nought.
    pub line: usize,
    /// Where in the text it begins and ends (the line break not included).
    pub range: Range<usize>,
    /// The line's first row: the one its number is beside.
    pub first: bool,
    /// The line's last row: the one the caret at the line's end is drawn on.
    pub last: bool,
}

impl Row {
    /// Whether the caret at `offset` is drawn on this row: a place where the line breaks is the
    /// start of the next row, except at the line's own end.
    pub fn holds_caret(&self, offset: usize) -> bool {
        (self.range.start..self.range.end).contains(&offset) || (offset == self.range.end && self.last)
    }
}

/// A document's rows when wrapped: built for one width and one version of the text, and built
/// again when either changes. Owned by the editor; a few words per line.
pub struct Layout {
    pub columns: usize,
    pub edits: u64,
    /// The row each line begins on, and after the last line the number of rows.
    first_rows: Vec<usize>,
    /// Each line's breaks, as offsets from its start.
    breaks: Vec<Vec<usize>>,
}

impl Layout {
    pub fn new(lines: impl Iterator<Item = (usize, usize)>, text: &str, columns: usize, edits: u64) -> Layout {
        let mut first_rows = vec![0];
        let mut all = Vec::new();
        for (start, end) in lines {
            let points: Vec<usize> = breaks(&text[start..end], columns);
            first_rows.push(first_rows.last().copied().unwrap_or(0) + points.len() + 1);
            all.push(points);
        }
        Layout { columns, edits, first_rows, breaks: all }
    }

    /// How many rows the document takes.
    pub fn rows(&self) -> usize {
        self.first_rows.last().copied().unwrap_or(0)
    }

    /// The line a row is part of.
    pub fn line_of_row(&self, row: usize) -> usize {
        self.first_rows.partition_point(|first| *first <= row).saturating_sub(1).min(self.breaks.len().saturating_sub(1))
    }

    /// The row a line begins on.
    pub fn first_row(&self, line: usize) -> usize {
        self.first_rows[line.min(self.first_rows.len() - 1)]
    }

    /// A row, given where its line starts and ends in the text.
    pub fn row(&self, row: usize, line_range: impl Fn(usize) -> Range<usize>) -> Row {
        let line = self.line_of_row(row);
        let index = row - self.first_rows[line];
        let points = &self.breaks[line];
        let whole = line_range(line);
        let start = if index == 0 { whole.start } else { whole.start + points[index - 1] };
        let end = points.get(index).map_or(whole.end, |point| whole.start + point);
        Row { line, range: start..end, first: index == 0, last: index == points.len() }
    }

    /// The row the caret at `offset`, on `line`, is drawn on.
    pub fn row_of(&self, line: usize, offset_in_line: usize) -> usize {
        let points = &self.breaks[line];
        // A break is the start of the row after it.
        self.first_rows[line] + points.partition_point(|point| *point <= offset_in_line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_breaks_after_the_last_space_that_fits_and_a_long_word_at_the_edge() {
        assert!(breaks("short", 10).is_empty());
        // "the quick " fits in ten columns; "brown" begins the next row.
        assert_eq!(breaks("the quick brown fox", 10), vec![10]);
        let text = "the quick brown fox";
        let rows: Vec<&str> = [0, 10, text.len()].windows(2).map(|w| &text[w[0]..w[1]]).collect();
        assert_eq!(rows, ["the quick ", "brown fox"]);
        // A word longer than the row is cut at the edge.
        assert_eq!(breaks("abcdefghijkl", 5), vec![5, 10]);
        // Spaces at a row's end hang past it.
        assert_eq!(breaks("abcd      efg", 4), vec![10]);
        // A tab is four columns.
        assert_eq!(breaks("\t\tabc", 8), vec![2]);
        // Characters, not bytes, are counted.
        assert!(breaks("éééé", 4).is_empty());
        assert_eq!(breaks("ééééé", 4), vec![8]);
    }

    #[test]
    fn rows_map_to_lines_and_back() {
        let text = "one\nthe quick brown fox\n\nend";
        let starts: Vec<usize> = std::iter::once(0).chain(text.match_indices('\n').map(|(at, _)| at + 1)).collect();
        let range = |line: usize| {
            let start = starts[line];
            let end = starts.get(line + 1).map_or(text.len(), |next| next - 1);
            start..end
        };
        let layout = Layout::new((0..starts.len()).map(|line| (range(line).start, range(line).end)), text, 10, 7);
        assert_eq!(layout.rows(), 5);
        assert_eq!((0..5).map(|row| layout.line_of_row(row)).collect::<Vec<_>>(), [0, 1, 1, 2, 3]);
        let second = layout.row(2, range);
        assert_eq!(&text[second.range.clone()], "brown fox");
        assert!(!second.first && second.last);
        let first = layout.row(1, range);
        assert_eq!(&text[first.range.clone()], "the quick ");
        assert!(first.first && !first.last);
        // The caret at the break is on the second row; at the end of the first row of a line
        // that goes on, it is not on the first.
        assert_eq!(layout.row_of(1, 10), 2);
        assert_eq!(layout.row_of(1, 9), 1);
        assert!(!first.holds_caret(first.range.end) && second.holds_caret(second.range.start));
        assert!(second.holds_caret(second.range.end));
        assert_eq!(layout.first_row(3), 4);
    }
}

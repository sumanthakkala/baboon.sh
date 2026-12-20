//! What a hosted terminal's bytes come to on screen: an emulator fed with everything the
//! program prints, read back as rows of styled runs. Nothing here draws; the view does.
//!
//! The emulator answers the questions a program asks through the terminal (where the cursor
//! is, what colour the background has, how large the text area is): the answers are kept
//! until whoever owns the PTY writes them back.

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Processor, Rgb};
use std::sync::{Arc, Mutex};

/// A colour, red green blue.
pub type Ink = (u8, u8, u8);

/// The colours a terminal is drawn in: the ground, the text, and the sixteen ANSI colours
/// from a palette made for that ground. The emulator's own default blue (links, paths, the
/// names of things) sinks into a dark background, so the sixteen are chosen, not defaulted.
#[derive(Debug, Clone, PartialEq)]
pub struct Colours {
    pub foreground: Ink,
    pub background: Ink,
    pub ansi: [Ink; 16],
}

const fn ink(value: u32) -> Ink {
    ((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

impl Colours {
    /// For a dark ground (Tokyo Night).
    pub const DARK: [Ink; 16] = [
        ink(0x414868),
        ink(0xF7768E),
        ink(0x9ECE6A),
        ink(0xE0AF68),
        ink(0x7AA2F7),
        ink(0xBB9AF7),
        ink(0x7DCFFF),
        ink(0xC0CAF5),
        ink(0x565F89),
        ink(0xFF899D),
        ink(0xB9F27C),
        ink(0xFFB86C),
        ink(0x89B4FF),
        ink(0xD0A9FF),
        ink(0x9AE4FF),
        ink(0xFFFFFF),
    ];
    /// For a light ground (GitHub's light palette).
    pub const LIGHT: [Ink; 16] = [
        ink(0x24292F),
        ink(0xCF222E),
        ink(0x116329),
        ink(0x8A6100),
        ink(0x0969DA),
        ink(0x8250DF),
        ink(0x1B7C83),
        ink(0x6E7781),
        ink(0x57606A),
        ink(0xA40E26),
        ink(0x1A7F37),
        ink(0x9A6700),
        ink(0x218BFF),
        ink(0xA475F9),
        ink(0x3192AA),
        ink(0x8C959F),
    ];

    pub fn dark(background: Ink) -> Colours {
        Colours { foreground: (230, 230, 230), background, ansi: Colours::DARK }
    }

    pub fn light() -> Colours {
        Colours { foreground: (31, 31, 31), background: (255, 255, 255), ansi: Colours::LIGHT }
    }

    /// One of the 256 indexed colours: the sixteen, the 6×6×6 cube, the grey ramp.
    pub fn indexed(&self, index: u8) -> Ink {
        match index {
            0..=15 => self.ansi[index as usize],
            16..=231 => {
                let value = index - 16;
                let level = |step: u8| if step == 0 { 0 } else { 55 + step * 40 };
                (level(value / 36), level((value / 6) % 6), level(value % 6))
            }
            _ => {
                let grey = 8 + (index - 232) * 10;
                (grey, grey, grey)
            }
        }
    }

    fn named(&self, name: NamedColor) -> Ink {
        let dim = |(red, green, blue): Ink| ((red as u16 * 2 / 3) as u8, (green as u16 * 2 / 3) as u8, (blue as u16 * 2 / 3) as u8);
        match name {
            NamedColor::Foreground | NamedColor::BrightForeground => self.foreground,
            NamedColor::Background => self.background,
            NamedColor::Cursor => self.foreground,
            NamedColor::DimForeground => dim(self.foreground),
            NamedColor::DimBlack => dim(self.ansi[0]),
            NamedColor::DimRed => dim(self.ansi[1]),
            NamedColor::DimGreen => dim(self.ansi[2]),
            NamedColor::DimYellow => dim(self.ansi[3]),
            NamedColor::DimBlue => dim(self.ansi[4]),
            NamedColor::DimMagenta => dim(self.ansi[5]),
            NamedColor::DimCyan => dim(self.ansi[6]),
            NamedColor::DimWhite => dim(self.ansi[7]),
            other => self.ansi[(other as usize).min(15)],
        }
    }
}

/// Text of one style, in a row.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// The column the run starts at.
    pub column: usize,
    pub text: String,
    /// How many columns the run takes: a wide character takes two.
    pub columns: usize,
    pub foreground: Ink,
    /// `None` is the terminal's own ground.
    pub background: Option<Ink>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,
    pub selected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caret {
    Block,
    Underline,
    Beam,
}

/// What is on screen now.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Frame {
    pub rows: Vec<Vec<Run>>,
    /// The cursor's column and row, when it is showing and on screen.
    pub cursor: Option<(usize, usize, Caret)>,
    pub columns: usize,
    /// How far back the display is scrolled, in lines.
    pub scrolled: usize,
}

impl Frame {
    /// The text of a row, for a test or a search.
    pub fn row_text(&self, row: usize) -> String {
        self.rows
            .get(row)
            .map(|runs| runs.iter().map(|run| run.text.as_str()).collect::<String>())
            .unwrap_or_default()
            .trim_end()
            .to_string()
    }

    pub fn text(&self) -> String {
        (0..self.rows.len()).map(|row| self.row_text(row)).collect::<Vec<_>>().join("\n")
    }
}

#[derive(Clone)]
struct Asked {
    replies: Arc<Mutex<Vec<u8>>>,
    title: Arc<Mutex<Option<String>>>,
    colours: Arc<Mutex<Colours>>,
    size: Arc<Mutex<WindowSize>>,
}

impl EventListener for Asked {
    fn send_event(&self, event: Event) {
        let reply = |text: String| self.replies.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).extend_from_slice(text.as_bytes());
        match event {
            Event::PtyWrite(text) => reply(text),
            Event::ColorRequest(index, format) => {
                let colours = self.colours.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                let (r, g, b) = match index {
                    0..=255 => colours.indexed(index as u8),
                    256 | 267 => colours.foreground,
                    257 => colours.background,
                    _ => colours.foreground,
                };
                reply(format(Rgb { r, g, b }));
            }
            Event::TextAreaSizeRequest(format) => reply(format(*self.size.lock().unwrap_or_else(|poisoned| poisoned.into_inner()))),
            Event::Title(title) => *self.title.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(title),
            Event::ResetTitle => *self.title.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None,
            _ => {}
        }
    }
}

struct Size {
    columns: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.columns
    }
}

pub struct Screen {
    term: Term<Asked>,
    parser: Processor,
    asked: Asked,
    colours: Colours,
}

impl Screen {
    pub fn new(columns: usize, rows: usize, scrollback: usize, colours: Colours) -> Screen {
        let (columns, rows) = (columns.max(2), rows.max(1));
        let asked = Asked {
            replies: Arc::default(),
            title: Arc::default(),
            colours: Arc::new(Mutex::new(colours.clone())),
            size: Arc::new(Mutex::new(WindowSize { num_lines: rows as u16, num_cols: columns as u16, cell_width: 8, cell_height: 17 })),
        };
        let config = Config { scrolling_history: scrollback, ..Config::default() };
        Screen { term: Term::new(config, &Size { columns, rows }, asked.clone()), parser: Processor::new(), asked, colours }
    }

    /// Everything the program printed, in the order it printed it.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    /// The answers to what the program asked, to be written to it; taken once.
    pub fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut *self.asked.replies.lock().unwrap_or_else(|poisoned| poisoned.into_inner()))
    }

    /// The title the program set, if it set one.
    pub fn title(&self) -> Option<String> {
        self.asked.title.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }

    pub fn size(&self) -> (usize, usize) {
        (self.term.columns(), self.term.screen_lines())
    }

    pub fn resize(&mut self, columns: usize, rows: usize, cell: (u16, u16)) {
        let (columns, rows) = (columns.max(2), rows.max(1));
        *self.asked.size.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) =
            WindowSize { num_lines: rows as u16, num_cols: columns as u16, cell_width: cell.0, cell_height: cell.1 };
        if self.size() != (columns, rows) {
            self.term.resize(Size { columns, rows });
        }
    }

    pub fn set_colours(&mut self, colours: Colours) {
        if self.colours != colours {
            *self.asked.colours.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = colours.clone();
            self.colours = colours;
        }
    }

    pub fn colours(&self) -> &Colours {
        &self.colours
    }

    pub fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    /// Scrolls the display back (positive) or forward through what scrolled away.
    pub fn scroll(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
    }

    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    fn point(&self, column: usize, row: usize) -> Point {
        let offset = self.term.grid().display_offset() as i32;
        Point::new(Line(row.min(self.term.screen_lines() - 1) as i32 - offset), Column(column.min(self.term.columns() - 1)))
    }

    /// Starts a selection at a cell on screen; `kind` 1 is by character, 2 by word, 3 by line.
    pub fn select_from(&mut self, column: usize, row: usize, kind: usize) {
        let ty = match kind {
            2 => SelectionType::Semantic,
            3 => SelectionType::Lines,
            _ => SelectionType::Simple,
        };
        self.term.selection = Some(Selection::new(ty, self.point(column, row), Side::Left));
    }

    pub fn select_to(&mut self, column: usize, row: usize) {
        let point = self.point(column, row);
        if let Some(selection) = self.term.selection.as_mut() {
            selection.update(point, Side::Right);
        }
    }

    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    pub fn selected_text(&self) -> Option<String> {
        self.term.selection_to_string().filter(|text| !text.is_empty())
    }

    fn resolve(&self, colour: Color) -> Ink {
        let overridden = |index: usize| self.term.colors()[index].map(|rgb| (rgb.r, rgb.g, rgb.b));
        match colour {
            Color::Spec(rgb) => (rgb.r, rgb.g, rgb.b),
            Color::Indexed(index) => overridden(index as usize).unwrap_or_else(|| self.colours.indexed(index)),
            Color::Named(name) => overridden(name as usize).unwrap_or_else(|| self.colours.named(name)),
        }
    }

    /// What is on screen, as rows of runs: neighbouring cells of one style are one run, and
    /// the blank end of a row on the terminal's own ground is left out.
    /// One row on screen as text, and the column each character starts at (a wide character
    /// takes two): read straight from the grid, the rest of the screen untouched. What a
    /// pointer's move looks for a link in.
    pub fn row_cells(&self, row: usize) -> Option<(String, Vec<usize>)> {
        if row >= self.term.screen_lines() {
            return None;
        }
        let line = Line(row as i32 - self.term.grid().display_offset() as i32);
        let cells = &self.term.grid()[line];
        let (mut text, mut columns) = (String::new(), Vec::new());
        for column in 0..self.term.columns() {
            let cell = &cells[Column(column)];
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            text.push(cell.c);
            columns.push(column);
        }
        Some((text, columns))
    }

    pub fn frame(&self) -> Frame {
        let content = self.term.renderable_content();
        let (columns, rows) = (self.term.columns(), self.term.screen_lines());
        let offset = content.display_offset as i32;
        let mut out: Vec<Vec<Run>> = vec![Vec::new(); rows];
        for indexed in content.display_iter {
            let row = (indexed.point.line.0 + offset) as usize;
            let Some(runs) = out.get_mut(row) else { continue };
            let cell = indexed.cell;
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let (mut foreground, mut background) = (self.resolve(cell.fg), self.resolve(cell.bg));
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut foreground, &mut background);
            }
            if cell.flags.contains(Flags::DIM) && !matches!(cell.fg, Color::Named(name) if name as usize >= NamedColor::DimBlack as usize) {
                let mix = |ink: u8, ground: u8| ((ink as u16 * 2 + ground as u16) / 3) as u8;
                foreground = (mix(foreground.0, background.0), mix(foreground.1, background.1), mix(foreground.2, background.2));
            }
            if cell.flags.contains(Flags::HIDDEN) {
                foreground = background;
            }
            let selected = content.selection.as_ref().is_some_and(|range| range.contains(indexed.point));
            let style = Run {
                column: indexed.point.column.0,
                text: String::new(),
                columns: 0,
                foreground,
                background: (background != self.colours.background).then_some(background),
                bold: cell.flags.contains(Flags::BOLD),
                italic: cell.flags.contains(Flags::ITALIC),
                underline: cell.flags.intersects(Flags::ALL_UNDERLINES),
                strikeout: cell.flags.contains(Flags::STRIKEOUT),
                selected,
            };
            // A character outside ASCII may come from another face with another advance: it is a
            // run of its own, so the view can put it on its column and nothing after it drifts.
            let plain = cell.c.is_ascii();
            let same = runs.last().is_some_and(|last| {
                plain
                    && last.text.is_ascii()
                    && last.foreground == style.foreground
                    && last.background == style.background
                    && last.bold == style.bold
                    && last.italic == style.italic
                    && last.underline == style.underline
                    && last.strikeout == style.strikeout
                    && last.selected == style.selected
            });
            if !same {
                runs.push(style);
            }
            let Some(run) = runs.last_mut() else { continue };
            run.text.push(if cell.c == '\0' { ' ' } else { cell.c });
            if let Some(extra) = cell.zerowidth() {
                run.text.extend(extra.iter());
            }
            run.columns += if cell.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
        }
        for runs in &mut out {
            while let Some(last) = runs.last_mut() {
                if last.background.is_some() || last.underline || last.strikeout || last.selected {
                    break;
                }
                let kept = last.text.trim_end_matches(' ').len();
                if kept == last.text.len() {
                    break;
                }
                last.columns -= last.text.len() - kept;
                last.text.truncate(kept);
                if !last.text.is_empty() {
                    break;
                }
                runs.pop();
            }
        }
        let cursor = (content.cursor.shape != CursorShape::Hidden)
            .then(|| {
                let row = content.cursor.point.line.0 + offset;
                let caret = match content.cursor.shape {
                    CursorShape::Underline => Caret::Underline,
                    CursorShape::Beam => Caret::Beam,
                    _ => Caret::Block,
                };
                (row >= 0 && (row as usize) < rows).then_some((content.cursor.point.column.0, row as usize, caret))
            })
            .flatten();
        Frame { rows: out, cursor, columns, scrolled: content.display_offset }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> Screen {
        Screen::new(40, 6, 100, Colours::dark((20, 20, 24)))
    }

    #[test]
    fn printed_text_lands_in_rows_with_its_colours() {
        let mut screen = screen();
        screen.feed(b"plain \x1b[1;31mred bold\x1b[0m \x1b[44mon blue\x1b[0m\r\nsecond");
        let frame = screen.frame();
        assert_eq!(frame.row_text(0), "plain red bold on blue");
        assert_eq!(frame.row_text(1), "second");
        let runs = &frame.rows[0];
        assert_eq!(runs[0].text, "plain ");
        assert_eq!(runs[0].foreground, (230, 230, 230));
        assert_eq!((runs[1].text.as_str(), runs[1].bold, runs[1].foreground), ("red bold", true, Colours::DARK[1]));
        let blue = runs.iter().find(|run| run.text == "on blue").expect("the run on blue");
        assert_eq!(blue.background, Some(Colours::DARK[4]));
        assert_eq!(frame.cursor, Some((6, 1, Caret::Block)));
        assert_eq!(frame.rows[1].iter().map(|run| run.columns).sum::<usize>(), 6, "the blank end of a row is left out");
    }

    #[test]
    fn indexed_and_true_colours_resolve() {
        let mut screen = screen();
        screen.feed(b"\x1b[38;5;196mA\x1b[38;2;10;20;30mB\x1b[38;5;244mC\x1b[7mD");
        let runs = &screen.frame().rows[0];
        assert_eq!(runs[0].foreground, (255, 0, 0));
        assert_eq!(runs[1].foreground, (10, 20, 30));
        assert_eq!(runs[2].foreground, (128, 128, 128));
        assert_eq!((runs[3].foreground, runs[3].background), ((20, 20, 24), Some((128, 128, 128))), "inverse swaps ink and ground");
    }

    #[test]
    fn what_the_program_asks_is_answered_once() {
        let mut screen = screen();
        screen.feed(b"abc\x1b[6n");
        assert_eq!(screen.take_replies(), b"\x1b[1;4R");
        assert!(screen.take_replies().is_empty());
        screen.feed(b"\x1b]11;?\x07");
        assert_eq!(String::from_utf8(screen.take_replies()).unwrap(), "\x1b]11;rgb:1414/1414/1818\x07", "the background it is drawn on");
        screen.feed(b"\x1b]0;my title\x07");
        assert_eq!(screen.title().as_deref(), Some("my title"));
    }

    #[test]
    fn output_scrolls_away_and_back() {
        let mut screen = screen();
        for line in 0..20 {
            screen.feed(format!("line {line}\r\n").as_bytes());
        }
        assert_eq!(screen.frame().row_text(0), "line 15");
        screen.scroll(3);
        let frame = screen.frame();
        assert_eq!((frame.row_text(0).as_str(), frame.scrolled), ("line 12", 3));
        assert_eq!(frame.cursor, None, "the cursor's row is off screen");
        screen.scroll_to_bottom();
        assert_eq!(screen.frame().row_text(4), "line 19");
    }

    #[test]
    fn a_selection_reads_back_and_survives_more_output() {
        let mut screen = screen();
        screen.feed(b"hello world\r\nsecond line");
        screen.select_from(6, 0, 1);
        screen.select_to(10, 0);
        assert_eq!(screen.selected_text().as_deref(), Some("world"));
        assert!(screen.frame().rows[0].iter().any(|run| run.selected && run.text == "world"));
        screen.feed(b" and more");
        assert_eq!(screen.selected_text().as_deref(), Some("world"), "output elsewhere leaves the selection alone");
        screen.select_from(1, 1, 2);
        assert_eq!(screen.selected_text().as_deref(), Some("second"), "a double click takes the word");
    }

    #[test]
    fn narrowing_and_widening_reflows_and_an_alternate_screen_is_told_apart() {
        let mut screen = screen();
        screen.feed(b"0123456789012345678901234567890123456789abc");
        screen.resize(20, 6, (8, 17));
        assert_eq!(screen.frame().row_text(0), "01234567890123456789");
        screen.resize(40, 6, (8, 17));
        assert_eq!(screen.frame().row_text(0), "0123456789012345678901234567890123456789");
        assert!(!screen.mode().contains(TermMode::ALT_SCREEN));
        screen.feed(b"\x1b[?1049h\x1b[?1000h\x1b[?1006h");
        assert!(screen.mode().contains(TermMode::ALT_SCREEN | TermMode::SGR_MOUSE | TermMode::MOUSE_REPORT_CLICK));
    }

    /// A terminal narrowed and widened again (a file opened beside it, then closed) must show
    /// the agent's interface as the agent last drew it: a row the narrowing reflow split, then
    /// erased and rewritten in place, is not a continuation of the row above on widening.
    #[test]
    fn rows_redrawn_after_a_narrowing_are_not_joined_on_widening() {
        let mut screen = Screen::new(40, 8, 200, Colours::dark((20, 20, 24)));
        // What is drawn, top to bottom, the blank rows left out.
        let rows = |screen: &Screen| {
            let frame = screen.frame();
            (0..frame.rows.len()).map(|row| frame.row_text(row)).filter(|text| !text.is_empty()).collect::<Vec<_>>()
        };
        // A prompt bar padded to the full width, as an agent's interface draws it, then two lines.
        let bar = "=".repeat(40);
        screen.feed(format!("before\r\n{bar}\r\nanswer line one\r\nanswer line two\r\n").as_bytes());
        assert_eq!(rows(&screen), ["before", bar.as_str(), "answer line one", "answer line two"]);
        // Narrow: the bar no longer fits and the reflow splits it over two rows; the row that
        // no longer fits above the cursor goes into the scrollback.
        screen.resize(24, 8, (8, 17));
        assert_eq!(rows(&screen), [&bar[..24], &bar[..16], "answer line one", "answer line two"]);
        // The interface redraws its frame at the new width: up to the top of it, erase each
        // line, write it again: the bar now 24 wide, the two lines as they were.
        let narrow = "=".repeat(24);
        screen.feed(b"\x1b[4A");
        for _ in 0..4 {
            screen.feed(b"\x1b[2K\x1b[1B");
        }
        screen.feed(format!("\x1b[4A\r{narrow}\r\nanswer line one\r\nanswer line two\r\n").as_bytes());
        assert_eq!(rows(&screen), [narrow.as_str(), "answer line one", "answer line two"]);
        // Widen back: every row stays its own row, and what scrolled away comes back above them.
        screen.resize(40, 8, (8, 17));
        let widened = rows(&screen);
        assert!(widened.ends_with(&[narrow.clone(), "answer line one".to_string(), "answer line two".to_string()]), "{widened:?}");
    }

    #[test]
    fn a_wide_character_takes_two_columns() {
        let mut screen = screen();
        screen.feed("a\u{4e16}b".as_bytes());
        let frame = screen.frame();
        assert_eq!(frame.row_text(0), "a\u{4e16}b");
        assert_eq!(frame.rows[0].iter().map(|run| run.columns).sum::<usize>(), 4);
        assert_eq!(
            frame.rows[0].iter().map(|run| (run.column, run.text.as_str())).collect::<Vec<_>>(),
            [(0, "a"), (1, "\u{4e16}"), (3, "b")],
            "each on its column"
        );
        assert_eq!(frame.cursor.map(|cursor| cursor.0), Some(4));
    }
}

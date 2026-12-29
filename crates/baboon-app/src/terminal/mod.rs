//! A hosted terminal's page: the program's screen, drawn from an emulator fed by the real
//! PTY, with the keyboard and the mouse going back to the program.
//!
//! One view per hosted terminal, kept for as long as the terminal lives: the emulator is the
//! terminal's one listener, so it is fed whether or not its page is showing and a page opened
//! later shows the screen as the program last drew it. Output re-renders this view alone.

pub mod head;
pub mod keys;
pub mod screen;

use crate::controls::empty_state;
use crate::shell::Shell;
use crate::theme::Palette;
use alacritty_terminal::term::TermMode;
use baboon_core::hosted::Terminal;
use baboon_core::terminal_links::Target as LinkTarget;
use futures::channel::mpsc::unbounded;
use futures::StreamExt;
use gpui::{
    canvas, div, font, prelude::*, px, AnyElement, App, Bounds, ClipboardItem, Context, Entity, FocusHandle, FontStyle, FontWeight, Hsla,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Rgba, ScrollDelta, ScrollEvent,
    StrikethroughStyle, StyledText, TextRun, UnderlineStyle, Window,
};
use keys::Held;
use screen::{Caret, Colours, Frame, Ink, Screen};
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The terminal's type, in points at zoom 1: the system's monospaced face at the size the
/// agents' interfaces are laid out for.
pub const FONT: &str = if cfg!(target_os = "macos") { "Menlo" } else { "DejaVu Sans Mono" };
pub const FONT_SIZE: f32 = 12.5;
const PADDING: f32 = 8.0;
/// How long a new size has to stand still before the program is told of it.
const SETTLE: Duration = Duration::from_millis(70);

/// How a terminal is drawn: its type's measures in pixels and its colours.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub font_size: f32,
    pub cell_width: f32,
    pub cell_height: f32,
    pub colours: Colours,
    pub caret: Hsla,
    pub selection: Hsla,
    /// The line under the link the pointer is on.
    pub link: Hsla,
}

fn ink(hsla: Hsla) -> Ink {
    let rgba = Rgba::from(hsla);
    ((rgba.r * 255.0).round() as u8, (rgba.g * 255.0).round() as u8, (rgba.b * 255.0).round() as u8)
}

fn hue((red, green, blue): Ink) -> Hsla {
    Rgba { r: red as f32 / 255.0, g: green as f32 / 255.0, b: blue as f32 / 255.0, a: 1.0 }.into()
}

impl Look {
    /// The look for a theme at a zoom. The ground is the theme's surface taken a third of the
    /// way to black in a dark theme, white in a light one.
    pub fn of(palette: &Palette, zoom: f32, window: &Window) -> Look {
        let font_size = FONT_SIZE * zoom;
        let text = window.text_system();
        let cell_width = text.em_advance(text.resolve_font(&font(FONT)), px(font_size)).map(f32::from).unwrap_or(font_size * 0.6);
        let colours = if palette.dark {
            let (red, green, blue) = ink(palette.surface);
            let toward_black = |value: u8| (value as f32 * 0.65).round() as u8;
            Colours::dark((toward_black(red), toward_black(green), toward_black(blue)))
        } else {
            Colours::light()
        };
        Look {
            font_size,
            cell_width,
            cell_height: (font_size * 1.32).ceil(),
            colours,
            caret: palette.accent,
            selection: palette.accent.opacity(0.35),
            link: palette.accent,
        }
    }

    /// How many columns and rows fit an area given in pixels.
    pub fn fit(&self, width: f32, height: f32) -> (usize, usize) {
        let columns = ((width - 2.0 * PADDING) / self.cell_width).floor().max(2.0) as usize;
        let rows = ((height - 2.0 * PADDING) / self.cell_height).floor().max(1.0) as usize;
        (columns.min(1000), rows.min(500))
    }
}

pub struct TerminalView {
    pub id: String,
    terminal: Option<Arc<Terminal>>,
    screen: Arc<Mutex<Screen>>,
    pub focus: FocusHandle,
    look: Option<Look>,
    /// Where the grid was last drawn, for turning a pointer's place into a cell.
    drawn: Rc<Cell<Bounds<Pixels>>>,
    selecting: bool,
    reporting: bool,
    /// The size asked for and not yet given to the program.
    wanted: Option<(usize, usize)>,
    wheel: f32,
    /// The cell a press landed on, where a drag's selection starts.
    drawn_from: Option<(usize, usize)>,
    /// The link under the pointer: its row and the columns it takes. Underlined, and only it.
    hover: Option<(usize, Range<usize>)>,
    /// Where the pointer was last seen over the view with no button down: what is under it is
    /// found again when the screen moves beneath it.
    pointer: Option<gpui::Point<Pixels>>,
    /// What a ⌘-click on a link does with where it leads; the window sets it.
    pub on_open: Option<Opens>,
}

/// Where a link leads, handed to whoever opens things.
pub type Opens = Rc<dyn Fn(LinkTarget, &mut App)>;

fn locked(screen: &Mutex<Screen>) -> std::sync::MutexGuard<'_, Screen> {
    screen.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl TerminalView {
    /// A view on a terminal the app hosts. The emulator becomes the terminal's listener: it is
    /// handed everything kept so far, then every byte as it arrives.
    pub fn hosted(terminal: Arc<Terminal>, scrollback: usize, cx: &mut Context<Self>) -> TerminalView {
        let (columns, rows) = terminal.size();
        let screen = Arc::new(Mutex::new(Screen::new(columns as usize, rows as usize, scrollback, Colours::dark((16, 16, 20)))));
        let (wake, mut woken) = unbounded::<()>();
        let fed = screen.clone();
        // On the terminal's reader thread: the bytes go into the emulator there, and the
        // window is only told that something changed.
        terminal.attach(move |bytes| {
            locked(&fed).feed(bytes);
            let _ = wake.unbounded_send(());
        });
        cx.spawn(async move |this, cx| {
            while woken.next().await.is_some() {
                // However much arrived, one look.
                while woken.try_recv().is_ok() {}
                if this.update(cx, |view: &mut TerminalView, cx| view.changed(cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
        let mut view = TerminalView::bare(terminal.id.clone(), screen, cx);
        view.terminal = Some(terminal);
        view.answer();
        view
    }

    /// A view on no program, fed by hand: what a test or a picture uses.
    pub fn detached(id: &str, columns: usize, rows: usize, cx: &mut Context<Self>) -> TerminalView {
        TerminalView::bare(id.to_string(), Arc::new(Mutex::new(Screen::new(columns, rows, 1000, Colours::dark((16, 16, 20))))), cx)
    }

    fn bare(id: String, screen: Arc<Mutex<Screen>>, cx: &mut Context<Self>) -> TerminalView {
        TerminalView {
            id,
            terminal: None,
            screen,
            focus: cx.focus_handle(),
            look: None,
            drawn: Rc::default(),
            selecting: false,
            reporting: false,
            wanted: None,
            wheel: 0.0,
            drawn_from: None,
            hover: None,
            pointer: None,
            on_open: None,
        }
    }

    pub fn feed(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        locked(&self.screen).feed(bytes);
        self.changed(cx);
    }

    /// Whether the program the terminal was opened for still runs.
    pub fn is_running(&self) -> bool {
        self.terminal.as_ref().is_some_and(|terminal| terminal.is_running())
    }

    pub fn frame(&self) -> Frame {
        locked(&self.screen).frame()
    }

    pub fn size(&self) -> (usize, usize) {
        locked(&self.screen).size()
    }

    /// Writes back what the program asked of the terminal.
    fn answer(&mut self) {
        let replies = locked(&self.screen).take_replies();
        if let (Some(terminal), false) = (&self.terminal, replies.is_empty()) {
            terminal.send(&replies);
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.answer();
        // Output may have moved what was under the pointer: what is there now is underlined.
        self.rehover();
        cx.notify();
    }

    /// The link under the pointer, found again: one row looked at, nothing on the disk. Says
    /// whether the underline changed.
    fn rehover(&mut self) -> bool {
        let hover = self.pointer.filter(|at| self.drawn.get().contains(at)).and_then(|at| {
            let (column, row) = self.cell_at(at);
            self.link_at(column, row).map(|(columns, _)| (row, columns))
        });
        let changed = hover != self.hover;
        self.hover = hover;
        changed
    }

    /// The link at a cell: the columns it takes on its row, and its text. Only that row is
    /// looked at, and nothing on the disk.
    pub fn link_at(&self, column: usize, row: usize) -> Option<(Range<usize>, String)> {
        let screen = locked(&self.screen);
        let (text, columns) = screen.row_cells(row)?;
        let width = screen.size().0;
        drop(screen);
        baboon_core::terminal_links::runs(&text).into_iter().find_map(|run| {
            let start = *columns.get(run.range.start)?;
            let end = columns.get(run.range.end).copied().unwrap_or(width);
            (start..end).contains(&column).then_some((start..end, run.text))
        })
    }

    /// The middle of a cell in the window, once the grid has been drawn.
    pub fn place_of(&self, column: usize, row: usize) -> Option<(f32, f32)> {
        let look = self.look.as_ref()?;
        let origin = self.drawn.get().origin;
        Some((f32::from(origin.x) + (column as f32 + 0.5) * look.cell_width, f32::from(origin.y) + (row as f32 + 0.5) * look.cell_height))
    }

    /// The link under the pointer, as the row and columns underlined.
    pub fn hovered(&self) -> Option<(usize, Range<usize>)> {
        self.hover.clone()
    }

    /// Opens what the link at a cell leads to: a file that exists, against the folder the
    /// shell is in now, with its line; else a web address. Says whether there was one.
    pub fn open_at(&mut self, column: usize, row: usize, cx: &mut Context<Self>) -> bool {
        let Some((_, text)) = self.link_at(column, row) else { return false };
        let folder = self.terminal.as_ref().map(|terminal| terminal.live_cwd());
        let Some(target) = baboon_core::terminal_links::target(&text, folder.as_deref()) else { return false };
        if let Some(open) = self.on_open.clone() {
            open(target, cx);
        }
        true
    }

    /// Files dropped from outside the app: their paths typed where the cursor is, quoted the
    /// way a shell needs them. Nothing is submitted.
    pub fn take_files(&mut self, paths: &[std::path::PathBuf], cx: &mut Context<Self>) {
        let paths: Vec<String> = paths.iter().map(|path| path.to_string_lossy().into_owned()).collect();
        if let (Some(terminal), false) = (&self.terminal, paths.is_empty()) {
            terminal.insert_dropped(&paths.iter().map(String::as_str).collect::<Vec<_>>());
            locked(&self.screen).scroll_to_bottom();
            cx.notify();
        }
    }

    fn send(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        let Some(terminal) = &self.terminal else { return };
        terminal.send(bytes);
        // Typing goes to the end of the output, as in any terminal.
        let mut screen = locked(&self.screen);
        screen.scroll_to_bottom();
        screen.clear_selection();
        drop(screen);
        cx.notify();
    }

    /// Gives the view its area's size in cells and its look. The first size is taken at once;
    /// a later one only after it has stood still, so a divider drag is one resize, not fifty.
    pub fn fit(&mut self, columns: usize, rows: usize, look: Look, cx: &mut Context<Self>) {
        let first = self.look.is_none();
        if self.look.as_ref() != Some(&look) {
            locked(&self.screen).set_colours(look.colours.clone());
            self.look = Some(look);
        }
        if self.size() == (columns, rows) {
            self.wanted = None;
            return;
        }
        if first {
            self.resize(columns, rows);
            return;
        }
        if self.wanted == Some((columns, rows)) {
            return;
        }
        self.wanted = Some((columns, rows));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let _ = this.update(cx, |view: &mut TerminalView, cx| {
                if view.wanted == Some((columns, rows)) {
                    view.wanted = None;
                    view.resize(columns, rows);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn resize(&mut self, columns: usize, rows: usize) {
        let cell = self.look.as_ref().map_or((8, 17), |look| (look.cell_width.round() as u16, look.cell_height.round() as u16));
        locked(&self.screen).resize(columns, rows, cell);
        if let Some(terminal) = &self.terminal {
            terminal.resize(columns as u16, rows as u16);
        }
    }

    fn cell_at(&self, position: Point<Pixels>) -> (usize, usize) {
        let Some(look) = &self.look else { return (0, 0) };
        let origin = self.drawn.get().origin;
        let column = (f32::from(position.x - origin.x) / look.cell_width).floor().max(0.0) as usize;
        let row = (f32::from(position.y - origin.y) / look.cell_height).floor().max(0.0) as usize;
        let (columns, rows) = self.size();
        (column.min(columns.saturating_sub(1)), row.min(rows.saturating_sub(1)))
    }

    /// Whether the program asked to be told of the mouse, and in the encoding this app speaks.
    fn reports_mouse(&self, mode: TermMode) -> bool {
        self.terminal.is_some() && mode.intersects(TermMode::MOUSE_MODE) && mode.contains(TermMode::SGR_MOUSE)
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let item = cx.read_from_clipboard();
        let picture = item.as_ref().is_some_and(|item| item.entries().iter().any(|entry| matches!(entry, gpui::ClipboardEntry::Image(_))));
        match (&self.terminal, item.and_then(|item| item.text())) {
            (Some(terminal), Some(text)) => {
                terminal.paste(&text);
                locked(&self.screen).scroll_to_bottom();
                cx.notify();
            }
            // A picture and no text: the agents read the clipboard themselves when
            // they are sent Ctrl-V.
            (Some(terminal), None) if picture => {
                terminal.send(b"\x16");
            }
            _ => {}
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        // The app's own keys here: Command's on a Mac; with Control and Shift on Linux, where
        // Control alone is the program's.
        let ours = if cfg!(target_os = "macos") {
            stroke.modifiers.platform
        } else {
            (stroke.modifiers.control && stroke.modifiers.shift && matches!(stroke.key.as_str(), "c" | "v" | "k" | "backspace"))
                || stroke.modifiers.platform
        };
        if !cfg!(target_os = "macos") && stroke.modifiers.shift && stroke.key == "insert" {
            self.paste(cx);
            cx.stop_propagation();
            return;
        }
        if ours {
            match stroke.key.as_str() {
                "v" => {
                    self.paste(cx);
                    cx.stop_propagation();
                }
                "c" => {
                    if let Some(text) = locked(&self.screen).selected_text() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        cx.stop_propagation();
                    }
                }
                "k" => {
                    // Clear: the program redraws its prompt on a form feed.
                    self.send(b"\x0c", cx);
                    cx.stop_propagation();
                }
                key => {
                    let mac = cfg!(target_os = "macos");
                    let held =
                        Held { control: mac && stroke.modifiers.control, alt: stroke.modifiers.alt, shift: mac && stroke.modifiers.shift };
                    if let Some(bytes) = keys::command(key, held) {
                        self.send(bytes, cx);
                        cx.stop_propagation();
                    }
                }
            }
            return;
        }
        let held = Held { control: stroke.modifiers.control, alt: stroke.modifiers.alt, shift: stroke.modifiers.shift };
        let application = locked(&self.screen).mode().contains(TermMode::APP_CURSOR);
        if let Some(bytes) = keys::encode(&stroke.key, stroke.key_char.as_deref(), held, application) {
            self.send(&bytes, cx);
            cx.stop_propagation();
        }
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let (column, row) = self.cell_at(event.position);
        // ⌘-click opens the link under the pointer, whatever the program does with the mouse.
        if crate::keys::command(&event.modifiers) && self.open_at(column, row, cx) {
            return;
        }
        let mode = locked(&self.screen).mode();
        // Shift takes the mouse back from the program, for selecting in an agent's interface.
        if self.reports_mouse(mode) && !event.modifiers.shift {
            self.reporting = true;
            let held = Held { control: event.modifiers.control, alt: event.modifiers.alt, shift: false };
            if let Some(terminal) = &self.terminal {
                terminal.send(&keys::mouse_report(0, column, row, held, true));
            }
            return;
        }
        self.selecting = true;
        let mut screen = locked(&self.screen);
        if event.click_count >= 2 {
            // A double click takes the word, a triple the line.
            screen.select_from(column, row, event.click_count.min(3));
        } else {
            // A plain click drops the selection; dragging from here starts the next.
            screen.clear_selection();
        }
        drop(screen);
        self.drawn_from = Some((column, row));
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let (column, row) = self.cell_at(event.position);
        if event.pressed_button != Some(MouseButton::Left) {
            // No button down: the link under the pointer is the one underlined. Published
            // only when it changes, so a pointer crossing the page redraws nothing.
            self.pointer = Some(event.position);
            if self.rehover() {
                cx.notify();
            }
            return;
        }
        if self.reporting {
            let mode = locked(&self.screen).mode();
            if mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) {
                if let Some(terminal) = &self.terminal {
                    terminal.send(&keys::mouse_report(32, column, row, Held::default(), true));
                }
            }
            return;
        }
        if !self.selecting {
            return;
        }
        let mut screen = locked(&self.screen);
        if screen.selected_text().is_none() {
            if let Some((from_column, from_row)) = self.drawn_from {
                if (from_column, from_row) == (column, row) {
                    return;
                }
                screen.select_from(from_column, from_row, 1);
            }
        }
        screen.select_to(column, row);
        drop(screen);
        cx.notify();
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        if self.reporting {
            self.reporting = false;
            let (column, row) = self.cell_at(event.position);
            if let Some(terminal) = &self.terminal {
                terminal.send(&keys::mouse_report(0, column, row, Held::default(), false));
            }
        }
        self.selecting = false;
    }

    fn wheel(&mut self, event: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(look) = &self.look else { return };
        self.wheel += match event.delta {
            ScrollDelta::Pixels(delta) => f32::from(delta.y) / look.cell_height,
            ScrollDelta::Lines(delta) => delta.y,
        };
        let lines = self.wheel.trunc() as i32;
        if lines == 0 {
            return;
        }
        self.wheel -= lines as f32;
        let mode = locked(&self.screen).mode();
        let (column, row) = self.cell_at(event.position);
        if self.reports_mouse(mode) && !event.modifiers.shift {
            // The program scrolls its own view: a wheel report per line.
            if let Some(terminal) = &self.terminal {
                let report = keys::mouse_report(if lines > 0 { 64 } else { 65 }, column, row, Held::default(), true);
                for _ in 0..lines.unsigned_abs().min(20) {
                    terminal.send(&report);
                }
            }
        } else if mode.contains(TermMode::ALT_SCREEN) {
            // A full-screen program with no mouse: the wheel is its arrow keys.
            if let Some(terminal) = &self.terminal {
                let application = mode.contains(TermMode::APP_CURSOR);
                if let Some(bytes) = keys::encode(if lines > 0 { "up" } else { "down" }, None, Held::default(), application) {
                    for _ in 0..lines.unsigned_abs().min(20) {
                        terminal.send(&bytes);
                    }
                }
            }
        } else {
            locked(&self.screen).scroll(lines);
            // The text under the pointer is another line now: its link, if it has one, is the
            // one underlined.
            self.pointer = Some(event.position);
            self.rehover();
            cx.notify();
        }
    }
}

impl Drop for TerminalView {
    fn drop(&mut self) {
        if let Some(terminal) = &self.terminal {
            terminal.detach();
        }
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = self.frame();
        let Some(look) = self.look.clone() else { return div().size_full().into_any_element() };
        let ground = hue(look.colours.background);
        let focused = self.focus.is_focused(window);
        let face = |bold: bool, italic: bool| {
            let mut face = font(FONT);
            face.weight = if bold { FontWeight::BOLD } else { FontWeight::NORMAL };
            face.style = if italic { FontStyle::Italic } else { FontStyle::Normal };
            face
        };
        let mut grid = div().relative().size_full().overflow_hidden();
        let drawn = self.drawn.clone();
        grid = grid.child(canvas(move |bounds, _, _| drawn.set(bounds), |_, _, _, _| {}).absolute().size_full());
        for (row, runs) in frame.rows.iter().enumerate() {
            let top = px(row as f32 * look.cell_height);
            // The grounds first, as cells, so a glyph narrower than its cell leaves no gap.
            for run in runs.iter().filter(|run| run.selected || run.background.is_some()) {
                let ground = if run.selected { look.selection } else { run.background.map(hue).unwrap_or(ground) };
                grid = grid.child(
                    div()
                        .absolute()
                        .left(px(run.column as f32 * look.cell_width))
                        .top(top)
                        .w(px(run.columns as f32 * look.cell_width))
                        .h(px(look.cell_height))
                        .bg(ground),
                );
            }
            // Then the text: neighbouring ASCII runs in one line of text, anything else on its own column.
            let mut line: Option<(usize, String, Vec<TextRun>)> = None;
            let mut lines: Vec<(usize, String, Vec<TextRun>)> = Vec::new();
            for run in runs {
                let colour = hue(run.foreground);
                let styled = TextRun {
                    len: run.text.len(),
                    font: face(run.bold, run.italic),
                    color: colour,
                    background_color: None,
                    underline: run.underline.then_some(UnderlineStyle { thickness: px(1.0), color: Some(colour), wavy: false }),
                    strikethrough: run.strikeout.then_some(StrikethroughStyle { thickness: px(1.0), color: Some(colour) }),
                };
                match &mut line {
                    Some((_, text, styles)) if run.text.is_ascii() && text.is_ascii() => {
                        text.push_str(&run.text);
                        styles.push(styled);
                    }
                    _ => {
                        lines.extend(line.take());
                        line = Some((run.column, run.text.clone(), vec![styled]));
                    }
                }
            }
            lines.extend(line);
            for (column, text, styles) in lines {
                if text.trim().is_empty() && styles.iter().all(|style| style.underline.is_none() && style.strikethrough.is_none()) {
                    continue;
                }
                grid = grid.child(
                    div()
                        .absolute()
                        .left(px(column as f32 * look.cell_width))
                        .top(top)
                        .h(px(look.cell_height))
                        .whitespace_nowrap()
                        .child(StyledText::new(text).with_runs(styles)),
                );
            }
        }
        if let Some((row, columns)) = &self.hover {
            // The link under the pointer: a line under it in the accent, and a hand.
            grid = grid.child(
                div()
                    .absolute()
                    .left(px(columns.start as f32 * look.cell_width))
                    .top(px(*row as f32 * look.cell_height))
                    .w(px(columns.len() as f32 * look.cell_width))
                    .h(px(look.cell_height))
                    .border_b_1()
                    .border_color(look.link)
                    .cursor_pointer(),
            );
        }
        if let Some((column, row, caret)) = frame.cursor {
            let (left, top) = (column as f32 * look.cell_width, row as f32 * look.cell_height);
            let mark = div().absolute().left(px(left)).top(px(top));
            grid = grid.child(match (caret, focused) {
                // Not the window's keys: an outline, so the place is still seen.
                (_, false) => mark.w(px(look.cell_width)).h(px(look.cell_height)).border_1().border_color(look.caret.opacity(0.7)),
                (Caret::Block, true) => mark.w(px(look.cell_width)).h(px(look.cell_height)).bg(look.caret.opacity(0.55)),
                (Caret::Beam, true) => mark.w(px(2.0)).h(px(look.cell_height)).bg(look.caret),
                (Caret::Underline, true) => mark.top(px(top + look.cell_height - 2.0)).w(px(look.cell_width)).h(px(2.0)).bg(look.caret),
            });
        }
        let ended = self.terminal.as_ref().filter(|terminal| !terminal.is_running()).map(|terminal| match terminal.exit_code() {
            Some(code) => format!("Process ended (exit {code})"),
            None => "Process ended".to_string(),
        });
        div()
            .id(gpui::SharedString::from(format!("terminal-{}", self.id)))
            .key_context("Terminal")
            .track_focus(&self.focus)
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(ground)
            .font_family(FONT)
            .text_size(px(look.font_size))
            .line_height(px(look.cell_height))
            .cursor_text()
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_scroll(cx.listener(Self::wheel))
            // Files from outside the app, and only those: a page of the app's own dragged over
            // a terminal is the pane's to take.
            .on_drop(cx.listener(|view, paths: &gpui::ExternalPaths, _, cx| view.take_files(paths.paths(), cx)))
            .child(div().flex_1().min_h_0().p(px(PADDING)).child(grid))
            .children(frame.scrolled.gt(&0).then(|| {
                div()
                    .flex_none()
                    .px(px(PADDING))
                    .py(px(2.0))
                    .text_size(px(look.font_size * 0.88))
                    .text_color(hue(look.colours.foreground).opacity(0.55))
                    .child(format!("{} lines back", frame.scrolled))
            }))
            .children(ended.map(|text| {
                div()
                    .flex_none()
                    .px(px(PADDING))
                    .py(px(4.0))
                    .text_size(px(look.font_size * 0.92))
                    .text_color(hue(look.colours.foreground).opacity(0.6))
                    .child(text)
            }))
            // A file from outside over the terminal: an outline in the link colour says it will
            // land here. Drawn over the screen, so nothing under it moves; it takes no click.
            .child({
                let link = look.link;
                div()
                    .id(gpui::SharedString::from(format!("terminal-drop-{}", self.id)))
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .drag_over::<gpui::ExternalPaths>(move |style, _, _, _| style.border_2().border_color(link))
            })
            .into_any_element()
    }
}

#[allow(clippy::too_many_arguments)]
/// The page for a terminal in a pane `width` by `height` points.
pub fn page(
    shell: &Shell,
    id: &str,
    worktrees: &[baboon_core::models::Worktree],
    width: f32,
    height: f32,
    corner: bool,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> AnyElement {
    // A terminal's id is written in capitals; a page's is a UUID.
    let Some(view) = shell.screens.get(&id.to_uppercase()) else {
        return empty_state(&shell.palette, "terminal", "Terminal closed", "This terminal is not running any more.", None)
            .size_full()
            .into_any_element();
    };
    // What the head says, off the terminal itself; a screen with none behind it says its id.
    let facts = match view.read(cx).terminal.as_ref() {
        Some(terminal) => head::Facts {
            id: terminal.id.clone(),
            title: terminal.title(),
            cwd: terminal.cwd.clone(),
            command: terminal.command.clone(),
            running: terminal.is_running(),
            exit_code: terminal.exit_code(),
        },
        None => head::Facts {
            id: id.to_uppercase(),
            title: "Terminal".into(),
            cwd: String::new(),
            command: None,
            running: true,
            exit_code: None,
        },
    };
    let height = height - head::HEIGHT - if facts.running { 0.0 } else { head::EXITED };
    let zoom = shell.snapshot.zoom as f32;
    let look = Look::of(&shell.palette, zoom, window);
    let (columns, rows) = look.fit(width * zoom, height * zoom);
    let opens = cx.entity().downgrade();
    view.update(cx, |view, cx| {
        if view.on_open.is_none() {
            view.on_open = Some(Rc::new(move |target, cx| {
                // After the click's own update is over: the window may be the one handling it.
                let opens = opens.clone();
                cx.defer(move |cx| {
                    let _ = opens.update(cx, |shell, cx| shell.open_terminal_link(target, cx));
                });
            }));
        }
        view.fit(columns, rows, look, cx)
    });
    gpui::div()
        .flex()
        .flex_col()
        .size_full()
        .child(head::head(shell, &facts, worktrees, width, cx))
        .child(gpui::div().flex_1().min_h_0().w_full().child(view.clone()))
        .children((!facts.running).then(|| head::exited(shell, &facts, corner, cx)))
        .into_any_element()
}

/// Makes a view for every hosted terminal that has none, and lets go of the views of
/// terminals that are gone.
/// A new view keeps `scrollback` lines; one already made keeps what it was made with.
pub fn reconcile(
    screens: &mut std::collections::HashMap<String, Entity<TerminalView>>,
    terminals: &[Arc<Terminal>],
    scrollback: usize,
    cx: &mut App,
) {
    screens.retain(|id, _| terminals.iter().any(|terminal| terminal.id == *id));
    for terminal in terminals {
        if !screens.contains_key(&terminal.id) {
            let hosted = terminal.clone();
            screens.insert(terminal.id.clone(), cx.new(|cx| TerminalView::hosted(hosted, scrollback, cx)));
        }
    }
}

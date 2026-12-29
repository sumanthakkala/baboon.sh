//! What a terminal's scrollback costs, and that the cost is memory rather than speed. A process
//! of its own, so nothing else allocating at the same time is counted.
//!
//! The megabytes Settings quotes come from here: alacritty keeps each line of history as a row
//! of cells at the terminal's full width, whatever was written on it.

use baboon_app::terminal::screen::{Colours, Screen};
use baboon_core::hosted::Scrollback;

/// What the process holds in memory, as the system counts it for Activity Monitor.
#[cfg(target_os = "macos")]
fn footprint() -> i64 {
    let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
    let done = unsafe { libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V2, (&mut info as *mut libc::rusage_info_v2).cast()) };
    assert_eq!(done, 0, "the footprint is read");
    info.ri_phys_footprint as i64
}

/// The same from the kernel's account of the process, in pages.
#[cfg(target_os = "linux")]
fn footprint() -> i64 {
    let pages = std::fs::read_to_string("/proc/self/statm").unwrap();
    let resident: i64 = pages.split_whitespace().nth(1).unwrap().parse().unwrap();
    resident * unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as i64
}

fn filled(columns: usize, lines: usize) -> Screen {
    let mut screen = Screen::new(columns, 45, lines, Colours::dark((20, 20, 24)));
    let line = format!("{}\r\n", "x".repeat(columns - 1));
    for _ in 0..lines + 45 {
        screen.feed(line.as_bytes());
    }
    screen
}

#[test]
fn a_full_buffer_costs_about_what_settings_says_and_scrolling_does_not_care() {
    let cell = std::mem::size_of::<alacritty_terminal::term::cell::Cell>();
    eprintln!("a cell is {cell} bytes");

    // 2,500 lines at 200 columns: lines × columns × a cell, near enough.
    let (columns, lines) = (200, 2_500);
    let before = footprint();
    let screen = filled(columns, lines);
    let cost = footprint() - before;
    let expected = (lines * columns * cell) as i64;
    eprintln!("2,500 lines at 200 columns: {:.1} MB, {:.1} MB by the cells", cost as f64 / 1e6, expected as f64 / 1e6);
    assert!(cost > expected / 3, "the lines are really kept: {cost} against {expected}");
    assert!(cost < expected * 3, "and cost about what their cells do: {cost} against {expected}");

    // What Settings quotes is the same sum at 200 columns, for each size it offers.
    for size in [Scrollback::Short, Scrollback::Long, Scrollback::Longest] {
        let quoted = baboon_app::settings::scrollback_megabytes(size);
        let sum = (size.lines() * 200 * cell) as f64 / 1e6;
        assert!((quoted as f64 - sum).abs() <= sum * 0.1 + 1.0, "{size:?}: Settings says {quoted} MB, the cells come to {sum:.1} MB");
    }

    // Only the rows on screen are ever drawn: ten times the history does not cost ten times
    // the frame.
    let cost_of_frames = |screen: &Screen| {
        let started = std::time::Instant::now();
        for _ in 0..200 {
            std::hint::black_box(screen.frame());
        }
        started.elapsed()
    };
    let small = filled(columns, 500);
    let large = filled(columns, 5_000);
    let (small, large) = (cost_of_frames(&small), cost_of_frames(&large));
    eprintln!("200 frames: {small:?} with 500 lines behind, {large:?} with 5,000");
    assert!(large < (small * 3).max(std::time::Duration::from_millis(50)), "a frame does not grow with the history");
    drop(screen);
}

//! Opt-in end to end against the real Cursor: two worktree windows are
//! opened, found, minimized, restored, then closed.
//!
//!     BABOON_LIVE_TESTS=1 BABOON_LIVE_ROOT=/path/to/demo-project cargo test -p baboon-core --test live_cursor
//!
//! The demo project holds `api` and `web` with a `demo-100` worktree each. It needs Accessibility
//! for the process running the tests, and no `demo-100` window open beforehand. It moves real
//! windows on screen, so it is skipped unless asked for; `BABOON_LIVE_SHOT` names a file for a
//! picture of one of the windows, for a person to check that its terminal opened.
use baboon_core::ax::Ax;
use baboon_core::windows::{Controller, Desktop, ToggleOutcome};
use std::path::Path;
use std::time::{Duration, Instant};

const SLUG: &str = "demo-100";

/// Asks again until `done` holds or the time is up, and says whether it held.
fn eventually(within: Duration, mut done: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + within;
    loop {
        if done() {
            return true;
        }
        if Instant::now() > until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[test]
fn open_minimize_restore_close() {
    let (Ok("1"), Ok(root)) = (std::env::var("BABOON_LIVE_TESTS").as_deref(), std::env::var("BABOON_LIVE_ROOT")) else {
        eprintln!("skipped: set BABOON_LIVE_TESTS=1 and BABOON_LIVE_ROOT to run");
        return;
    };
    if !Ax.trusted() {
        eprintln!("skipped: this process is not trusted for Accessibility");
        return;
    }
    // Either layout a pod's worktree can have: `<repo>.<slug>` now, `<slug>` before.
    let folders: Vec<String> = ["api", "web"]
        .iter()
        .map(|repo| {
            let named = format!("{root}/{repo}.worktrees/{repo}.{SLUG}");
            if Path::new(&named).exists() {
                named
            } else {
                format!("{root}/{repo}.worktrees/{SLUG}")
            }
        })
        .collect();
    for folder in &folders {
        assert!(Path::new(folder).exists(), "missing {folder}");
    }
    let mut cursor = Controller::new(Ax, "/Applications/Cursor.app");
    if !cursor.is_installed() {
        eprintln!("skipped: Cursor is not installed");
        return;
    }

    // 1. Nothing open yet: the toggle opens both windows, a terminal in each.
    let before = cursor.windows_matching(&folders, None);
    assert!(before.is_empty(), "no {SLUG} windows before the test; found {:?}", before.iter().map(|w| &w.info.title).collect::<Vec<_>>());
    assert_eq!(cursor.toggle(&folders, true).unwrap(), ToggleOutcome::Opened);
    assert!(
        eventually(Duration::from_secs(30), || cursor.windows_matching(&folders, None).len() == 2),
        "both worktrees open in their own windows"
    );
    let open = cursor.windows_matching(&folders, None);
    println!("titles after open: {:?}", open.iter().map(|w| &w.info.title).collect::<Vec<_>>());

    if let Ok(shot) = std::env::var("BABOON_LIVE_SHOT") {
        std::thread::sleep(Duration::from_secs(2));
        let pid = open[0].info.pid;
        match baboon_core::ax::window_list().into_iter().find(|window| window.pid == pid && window.layer == 0) {
            Some(window) => {
                let status = std::process::Command::new("/usr/sbin/screencapture")
                    .args(["-x", "-o", "-l", &window.number.to_string(), &shot])
                    .status()
                    .unwrap();
                println!("screenshot: {shot} ({status})");
            }
            None => println!("no on-screen Cursor window to picture"),
        }
    }

    // 2. Again: both minimize.
    assert_eq!(cursor.toggle(&folders, false).unwrap(), ToggleOutcome::Minimized);
    assert!(
        eventually(Duration::from_secs(10), || cursor.windows_matching(&folders, None).iter().filter(|w| w.info.is_minimized).count() == 2),
        "both windows minimized"
    );

    // 3. Again: both come back.
    assert_eq!(cursor.toggle(&folders, false).unwrap(), ToggleOutcome::Restored);
    assert!(
        eventually(Duration::from_secs(10), || cursor.windows_matching(&folders, None).iter().filter(|w| !w.info.is_minimized).count()
            == 2),
        "both windows restored"
    );

    // 4. Closed, as Close in the pod's menu closes them.
    cursor.close_all(&folders);
    assert!(eventually(Duration::from_secs(10), || cursor.windows_matching(&folders, None).is_empty()), "the windows close");
}

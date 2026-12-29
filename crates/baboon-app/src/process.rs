//! A process found running in a worktree: the page that says what it is (its command, its
//! ports, its children, a way to stop it), and the page that streams what it prints when that
//! goes to a file — or says where it goes instead.
//!
//! The output is followed off the interface's thread, a quarter second at a time, and only
//! while its page has a tab; what was written before is bounded by the tail itself.

use crate::controls::{chip, empty_state, pill_button};
use crate::icons::icon;
use crate::menu::MenuItem;
use crate::shell::{Act, Shell};
use crate::terminal::{Look, TerminalView};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::live::LiveItem;
use baboon_core::models::Worktree;
use baboon_core::panes::Page;
use baboon_core::process::WorktreeProcess;
use baboon_core::process_output::{self, Destination, Found, OutputTail, Tailed};
use gpui::{div, prelude::*, AnyElement, Context, Div, Entity, FontWeight, SharedString, Window};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What a process's output page holds.
pub struct Output {
    /// Where the output goes, once the kernel has been asked.
    pub found: Option<Found>,
    pub view: Option<Entity<TerminalView>>,
    /// Set when the page is closed: the follower stops at its next look.
    closed: Arc<AtomicBool>,
}

impl Drop for Output {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
    }
}

/// A file's bytes as a terminal wants them: a line feed alone does not return the carriage.
pub fn for_terminal(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + bytes.len() / 40);
    let mut last = 0u8;
    for byte in bytes {
        if *byte == b'\n' && last != b'\r' {
            out.push(b'\r');
        }
        out.push(*byte);
        last = *byte;
    }
    out
}

/// The process a page is about, and the running thing it belongs to.
pub fn find<'a>(shell: &'a Shell, worktrees: &[Worktree], pid: i32) -> Option<(&'a LiveItem, &'a WorktreeProcess)> {
    worktrees.iter().filter_map(|worktree| shell.snapshot.running.get(&worktree.path)).flatten().find_map(|item| {
        let own = item.process.as_ref().filter(|process| process.pid == pid);
        own.or_else(|| item.children.iter().find(|child| child.pid == pid)).map(|process| (item, process))
    })
}

impl Shell {
    /// Asks where a process's output goes and, when that is a file, follows it.
    pub fn follow_output(&mut self, pid: i32, children: Vec<i32>, cx: &mut Context<Self>) {
        if self.outputs.contains_key(&pid) {
            return;
        }
        let closed = Arc::new(AtomicBool::new(false));
        self.outputs.insert(pid, Output { found: None, view: None, closed: closed.clone() });
        cx.spawn(async move |this, cx| {
            let found = cx.background_executor().spawn(async move { process_output::find(pid, &children) }).await;
            let file = found.files.first().cloned();
            let view = this.update(cx, |shell: &mut Shell, cx| {
                let view = file.is_some().then(|| cx.new(|cx| TerminalView::detached(&format!("output-{pid}"), 120, 40, cx)));
                if let Some(output) = shell.outputs.get_mut(&pid) {
                    output.found = Some(found);
                    output.view = view.clone();
                }
                cx.notify();
                view
            });
            let (Ok(Some(view)), Some(file)) = (view, file) else { return };
            let tail = Arc::new(Mutex::new(OutputTail::new(&file)));
            while !closed.load(Ordering::Relaxed) {
                let reader = tail.clone();
                let read = cx.background_executor().spawn(async move { reader.lock().unwrap().poll() }).await;
                match read {
                    Tailed::Nothing => {}
                    Tailed::Bytes(bytes) => view.update(cx, |view, cx| view.feed(&for_terminal(&bytes), cx)),
                    // Another file at the same path: what was shown is cleared, never spliced.
                    Tailed::Restarted(bytes) => view.update(cx, |view, cx| {
                        view.feed(b"\x1bc", cx);
                        view.feed(&for_terminal(&bytes), cx)
                    }),
                }
                cx.background_executor().timer(Duration::from_millis(250)).await;
            }
        })
        .detach();
    }

    /// Asks a process to stop, or makes it; what runs is read again after.
    pub fn stop_process(&mut self, pid: i32, force: bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .spawn(async move {
                    let signal = if force { "-KILL" } else { "-TERM" };
                    let _ = std::process::Command::new("/bin/kill").args([signal, &pid.to_string()]).status();
                })
                .await;
            let _ = this.update(cx, |shell: &mut Shell, _| shell.ask(|api| api.refresh_activity(true)));
        })
        .detach();
    }
}

fn section(palette: &Palette, title: &str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(pt(7.0))
        .w_full()
        .p(pt(14.0))
        .rounded(pt(10.0))
        .bg(palette.primary(0.035))
        .border_1()
        .border_color(palette.primary(0.09))
        .child(div().text_size(pt(11.0)).font_weight(FontWeight::SEMIBOLD).text_color(palette.secondary()).child(title.to_uppercase()))
}

fn fact(palette: &Palette, name: &str, value: String, mono: bool) -> Div {
    div()
        .flex()
        .items_start()
        .gap(pt(12.0))
        .w_full()
        .text_size(pt(12.5))
        .child(div().flex_none().w(pt(76.0)).text_color(palette.secondary()).child(name.to_string()))
        .child(div().flex_1().min_w_0().when(mono, |this| this.font_family(crate::terminal::FONT).text_size(pt(12.0))).child(value))
}

/// The glyph a process goes by: a shell, something that serves, or a program.
fn process_glyph(is_shell: bool, serves: bool) -> &'static str {
    match (is_shell, serves) {
        (true, _) => "terminal",
        (_, true) => "globe",
        _ => "gear",
    }
}

/// What a process is called: a shell by its name, anything else by the command it was given.
fn process_title(process: &WorktreeProcess) -> String {
    if process.is_shell() {
        format!("{} shell", process.name)
    } else {
        process.short_command()
    }
}

/// What a process started, each under the one that started it and how far in. One whose parent
/// is not among them stands at the edge.
fn descent(own: i32, children: &[WorktreeProcess]) -> Vec<(usize, &WorktreeProcess)> {
    fn under<'a>(
        parent: i32,
        depth: usize,
        children: &'a [WorktreeProcess],
        taken: &mut Vec<i32>,
        out: &mut Vec<(usize, &'a WorktreeProcess)>,
    ) {
        for child in children.iter().filter(|child| child.parent_pid == parent) {
            if !taken.contains(&child.pid) {
                taken.push(child.pid);
                out.push((depth, child));
                under(child.pid, depth + 1, children, taken, out);
            }
        }
    }
    let (mut taken, mut out) = (Vec::new(), Vec::new());
    under(own, 0, children, &mut taken, &mut out);
    let known: Vec<i32> = children.iter().map(|child| child.pid).collect();
    for child in children.iter().filter(|child| !known.contains(&child.parent_pid)) {
        if !taken.contains(&child.pid) {
            taken.push(child.pid);
            out.push((0, child));
            under(child.pid, 1, children, &mut taken, &mut out);
        }
    }
    out
}

/// The page that says what a process is.
pub fn page(shell: &Shell, pid: i32, worktrees: &[Worktree], cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let Some((item, process)) = find(shell, worktrees, pid) else {
        return empty_state(
            palette,
            "gear",
            "This process has ended",
            &format!("Nothing with pid {pid} is running in this tab's worktrees any more."),
            None,
        )
        .size_full()
        .into_any_element();
    };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs() as i64);
    let command = if process.arguments.is_empty() { process.executable.clone() } else { process.arguments.join(" ") };
    let mut buttons = div().flex().flex_none().items_center().gap(pt(7.0));
    if item.terminal.is_none() {
        buttons = buttons.child(pill_button(palette, "process-output", Some("terminal"), "Output", false).on_click(
            cx.listener(move |this, _, window, cx| this.run(Act::Open { page: Page::Output { pid }, beside: false }, window, cx)),
        ));
    }
    let folder = process.cwd.clone();
    buttons = buttons
        .child(
            pill_button(palette, "process-terminal-here", Some("plus"), "Terminal here", false)
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::NewTerminal { path: folder.clone() }, window, cx))),
        )
        .child(pill_button(palette, "process-stop", Some("x"), "Stop", false).text_color(palette.red()).on_click(cx.listener(
            move |this, _, window, cx| {
                // Stopping is asked twice: the button, then which way.
                let items = vec![
                    MenuItem::Header("Stop this process?".into()),
                    MenuItem::action("Stop (SIGTERM)", Act::StopProcess { pid, force: false }),
                    MenuItem::action("Force Stop (SIGKILL)", Act::StopProcess { pid, force: true }),
                ];
                this.open_menu(window.mouse_position(), items, cx);
            },
        )));
    // What it listens on, each a link to the page it serves.
    let mut ports: Vec<u16> = process.listening_ports.clone();
    ports.extend(item.servers.iter().filter(|server| server.pid == pid || server.owner == pid).map(|server| server.port));
    ports.sort_unstable();
    ports.dedup();
    let place = if item.terminal.is_some() { "in a terminal inside Baboon.sh" } else { "started from another window" };
    let head = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(pt(12.0))
        .w_full()
        .children(crate::workbench::whose(shell, worktrees, &process.cwd, cx))
        .child(icon(process_glyph(process.is_shell(), !ports.is_empty())).flex_none().size(pt(20.0)).text_color(palette.accent))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(pt(180.0))
                .gap(pt(2.0))
                .child(div().truncate().text_size(pt(17.0)).font_weight(FontWeight::SEMIBOLD).child(process_title(process)))
                .child(div().text_size(pt(12.0)).text_color(palette.secondary()).child(format!(
                    "pid {} · since {} · {place}",
                    process.pid,
                    crate::graph::since(now, process.started_at as i64)
                ))),
        )
        .child(buttons);
    let mut body = div().flex().flex_col().gap(pt(14.0)).w_full().max_w(pt(820.0)).p(pt(20.0)).child(head);
    if !ports.is_empty() {
        let mut links = div().flex().flex_wrap().gap(pt(8.0));
        for port in ports {
            links = links.child(
                chip(format!("localhost:{port}"), palette.green())
                    .id(SharedString::from(format!("process-port-{port}")))
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.run(Act::OpenUrl(format!("http://localhost:{port}")), window, cx)),
                    ),
            );
        }
        body = body.child(section(palette, "Listening").child(links));
    }
    body = body.child(
        section(palette, "Details")
            .child(
                div()
                    .w_full()
                    .p(pt(9.0))
                    .rounded(pt(7.0))
                    .bg(palette.primary(0.06))
                    .font_family(crate::terminal::FONT)
                    .text_size(pt(12.0))
                    .child(command),
            )
            .child(fact(palette, "Folder", process.cwd.clone(), true))
            .child(fact(palette, "Parent", format!("pid {}", process.parent_pid), true)),
    );
    // What it started, when the page is about the item's own process.
    let children = if item.process.as_ref().is_some_and(|own| own.pid == pid) { descent(pid, &item.children) } else { Vec::new() };
    if !children.is_empty() {
        let mut list = section(palette, "Started by it");
        for (depth, child) in children {
            let to = child.pid;
            list = list.child(
                div()
                    .id(SharedString::from(format!("process-child-{to}")))
                    .flex()
                    .items_center()
                    .gap(pt(8.0))
                    .w_full()
                    .h(pt(26.0))
                    .pl(pt(6.0 + depth.min(8) as f32 * 16.0))
                    .pr(pt(6.0))
                    .rounded(pt(6.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(palette.primary(0.07)))
                    .child(
                        icon(process_glyph(child.is_shell(), !child.listening_ports.is_empty()))
                            .flex_none()
                            .size(pt(12.0))
                            .text_color(palette.secondary()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(crate::terminal::FONT)
                            .text_size(pt(12.0))
                            .child(if child.arguments.is_empty() { child.name.clone() } else { child.arguments.join(" ") }),
                    )
                    .children(child.listening_ports.iter().take(3).map(|port| {
                        div()
                            .flex_none()
                            .font_family(crate::terminal::FONT)
                            .text_size(pt(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.green())
                            .child(format!(":{port}"))
                    }))
                    .child(div().flex_none().text_size(pt(11.0)).text_color(palette.tertiary()).child(format!("pid {to}")))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run(Act::Open { page: Page::Process { pid: to }, beside: false }, window, cx)
                    })),
            );
        }
        body = body.child(list);
    }
    let last = if item.terminal.is_some() {
        "It runs in a terminal hosted here: closing that terminal ends it."
    } else {
        "It was started in another window. It can be watched and stopped from here, not typed to."
    };
    body = body.child(div().text_size(pt(12.0)).text_color(palette.tertiary()).child(last));
    div().id(SharedString::from(format!("process-{pid}"))).size_full().overflow_y_scroll().child(body).into_any_element()
}

/// Why there is nothing to stream, in a title and a few sentences.
pub fn elsewhere(destination: &Destination, agent: Option<&str>) -> (&'static str, String, String) {
    match (destination, agent) {
        (Destination::Terminal(tty), Some(agent)) => (
            "terminal",
            format!("{agent} is holding its output"),
            format!("{agent} started it on a terminal of its own ({tty}) and reads what it prints there; macOS lets only the program holding a terminal read it, so it cannot be shown here. What {agent} saw of it is in its conversation. Anything whose output goes to a file — any agent's background command that writes one, `cmd > log 2>&1` — streams here."),
        ),
        (Destination::Terminal(tty), None) => (
            "terminal",
            "Its output is in another terminal".into(),
            format!("It prints to {tty}, a terminal held by another program — a window elsewhere on this Mac. macOS lets only the program holding a terminal read it, so it cannot be shown here. Started from a terminal inside Baboon.sh, or with its output sent to a file (`cmd > log 2>&1`), it would be."),
        ),
        (Destination::Pipe, Some(agent)) => (
            "split-right",
            format!("{agent} is reading its output"),
            format!("{agent} runs it with a pipe and reads what it prints itself; only {agent} can. What it saw of it is in its conversation. Anything whose output goes to a file streams here, whichever agent started it."),
        ),
        (Destination::Pipe, None) => (
            "split-right",
            "Its output goes to the program that started it".into(),
            "The program that started it is reading what it prints, and only that program can. Anything whose output goes to a file streams here.".into(),
        ),
        (Destination::Socket, _) => ("globe", "Its output goes over a socket".into(), "Its output goes to a network or local socket rather than to a file or a terminal.".into()),
        _ => ("x", "It writes its output nowhere".into(), "Both its output and its errors go to /dev/null or are closed, so there is nothing to show.".into()),
    }
}

/// The page that streams what a process prints.
pub fn output_page(
    shell: &Shell,
    pid: i32,
    worktrees: &[Worktree],
    width: f32,
    height: f32,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let palette = &shell.palette;
    let found = find(shell, worktrees, pid);
    let Some(output) = shell.outputs.get(&pid) else {
        // Asked once, after this frame.
        let children: Vec<i32> = found.map(|(item, _)| item.children.iter().map(|child| child.pid).collect()).unwrap_or_default();
        let weak = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = weak.update(cx, |shell, cx| shell.follow_output(pid, children, cx));
        });
        return empty_state(palette, "terminal", "Output", "Finding where it prints…", None).size_full().into_any_element();
    };
    let Some(place) = &output.found else {
        return empty_state(palette, "terminal", "Output", "Finding where it prints…", None).size_full().into_any_element();
    };
    let (Some(view), Some(file)) = (&output.view, place.files.first()) else {
        let agent = found.and_then(|(item, _)| item.session.as_ref()).map(|session| session.provider.title());
        let (glyph, title, message) = elsewhere(&place.elsewhere, agent);
        return empty_state(palette, glyph, &title, &message, None).size_full().into_any_element();
    };
    let home = std::env::var("HOME").unwrap_or_default();
    let shown = match file.strip_prefix(&home) {
        Some(rest) if !home.is_empty() => format!("~{rest}"),
        _ => file.clone(),
    };
    const HEAD: f32 = crate::controls::HEAD;
    let zoom = shell.snapshot.zoom as f32;
    let look = Look::of(palette, zoom, window);
    let (columns, rows) = look.fit(width * zoom, (height - HEAD) * zoom);
    view.update(cx, |view, cx| view.fit(columns, rows, look, cx));
    div()
        .flex()
        .flex_col()
        .size_full()
        .child(
            crate::controls::page_head(palette)
                .overflow_hidden()
                .child(icon("terminal").flex_none().size(pt(16.0)).text_color(palette.accent))
                .child(
                    crate::controls::head_titles(
                        palette,
                        found.map_or_else(|| "Output".to_string(), |(_, process)| process_title(process)),
                        Some(format!("Live from {shown} · read-only").into()),
                    )
                    .flex_1(),
                )
                .child({
                    let file = file.clone();
                    crate::controls::icon_button(palette, "output-reveal", "folder", 13.0)
                        .tip(palette, "Reveal this file in Finder")
                        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::RevealInFinder(file.clone()), window, cx)))
                })
                .child({
                    let file = file.clone();
                    crate::controls::icon_button(palette, "output-copy-path", "copy", 13.0)
                        .tip(palette, "Copy this file's path")
                        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::CopyText(file.clone()), window, cx)))
                }),
        )
        .child(div().flex_1().min_h_0().w_full().child(view.clone()))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_files_line_feeds_return_the_carriage_once() {
        assert_eq!(for_terminal(b"one\ntwo\r\nthree\n\n"), b"one\r\ntwo\r\nthree\r\n\r\n");
        assert_eq!(for_terminal(b""), b"");
    }

    fn started(pid: i32, parent_pid: i32, name: &str, arguments: &[&str]) -> WorktreeProcess {
        WorktreeProcess {
            pid,
            parent_pid,
            name: name.into(),
            executable: String::new(),
            arguments: arguments.iter().map(|one| one.to_string()).collect(),
            cwd: "/w/api".into(),
            started_at: 0.0,
            listening_ports: Vec::new(),
        }
    }

    #[test]
    fn what_a_process_started_stands_under_what_started_it() {
        let children = [started(4, 3, "esbuild", &[]), started(2, 1, "npm", &[]), started(3, 2, "node", &[]), started(9, 77, "stray", &[])];
        let shape: Vec<(usize, i32)> = descent(1, &children).into_iter().map(|(depth, child)| (depth, child.pid)).collect();
        assert_eq!(shape, [(0, 2), (1, 3), (2, 4), (0, 9)]);
        // Two that name each other are left out of no loop: each is read once at most.
        assert!(descent(1, &[started(5, 6, "a", &[]), started(6, 5, "b", &[])]).len() <= 2);
    }

    #[test]
    fn a_process_is_named_and_marked_by_what_it_is() {
        assert_eq!(process_title(&started(1, 0, "zsh", &["-zsh"])), "zsh shell");
        assert_eq!(process_title(&started(1, 0, "node", &["node", "/w/api/bin/next", "dev"])), "next dev");
        assert_eq!([process_glyph(true, true), process_glyph(false, true), process_glyph(false, false)], ["terminal", "globe", "gear"]);
    }

    #[test]
    fn why_nothing_streams_is_said_for_each_place() {
        let (_, title, message) = elsewhere(&Destination::Terminal("/dev/ttys004".into()), None);
        assert_eq!(title, "Its output is in another terminal");
        assert!(message.contains("/dev/ttys004") && message.contains("cmd > log 2>&1"));
        assert_eq!(elsewhere(&Destination::Pipe, Some("Claude Code")).1, "Claude Code is reading its output");
        assert_eq!(elsewhere(&Destination::Socket, Some("Codex")).1, "Its output goes over a socket");
        assert_eq!(elsewhere(&Destination::None, None).1, "It writes its output nowhere");
    }
}

//! The head of a Workbench tab: what the tab is (its name, its tickets, the copy buttons),
//! what is going on in it, and the ways to start something — each a button whose menu names
//! the repository it will act in, so what starts where is never in doubt.

use crate::controls::{chip, icon_button, live_label};
use crate::grotto::GrottoAct;
use crate::icons::icon;
use crate::menu::MenuItem;
use crate::shell::{Act, Shell};
use crate::theme::pt;
use crate::tip::Tipped;
use baboon_core::models::{Pod, Worktree};
use baboon_core::panes::Target;
use gpui::{div, prelude::*, AnyElement, Context, Div, FontWeight, SharedString, Window};

/// The head's height in points.
pub const HEIGHT: f32 = 54.0;

/// The buttons that start things, and the one that holds the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderMenu {
    NewAgent,
    NewTerminal,
    Cursor,
    TerminalApp,
    More,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HeaderAct {
    pub menu: HeaderMenu,
    pub target: Target,
}

fn pod_of<'a>(shell: &'a Shell, target: &Target) -> Option<&'a Pod> {
    match target {
        Target::Pod { project_id, slug } => shell.pod(*project_id, slug),
        _ => None,
    }
}

/// "New Agent": a provider in a worktree, the providers under each worktree in turn.
pub fn new_agent(shell: &Shell, worktrees: &[Worktree]) -> Vec<MenuItem> {
    let providers = &shell.snapshot.providers;
    if providers.is_empty() {
        return vec![MenuItem::Header("No agent switched on (Settings → Silicon Burn)".into())];
    }
    let mut items = Vec::new();
    for (index, worktree) in worktrees.iter().enumerate() {
        if index > 0 {
            items.push(MenuItem::Separator);
        }
        for provider in providers.iter().copied() {
            items.push(MenuItem::action(
                format!("{} in {}", provider.title(), worktree.repo_name),
                Act::StartAgent { path: worktree.path.clone(), provider },
            ));
        }
    }
    items
}

/// "New Terminal": a shell inside the app, in one worktree.
pub fn new_terminal(worktrees: &[Worktree]) -> Vec<MenuItem> {
    worktrees
        .iter()
        .map(|worktree| MenuItem::action(format!("Terminal in {}", worktree.repo_name), Act::NewTerminal { path: worktree.path.clone() }))
        .collect()
}

/// "Cursor": every worktree at once, or one of them.
pub fn cursor(shell: &Shell, worktrees: &[Worktree]) -> Vec<MenuItem> {
    let mut items = Vec::new();
    if worktrees.len() > 1 {
        items.push(MenuItem::action(
            "Every worktree of this pod",
            Act::OpenInCursor(worktrees.iter().map(|worktree| worktree.path.clone()).collect()),
        ));
        items.push(MenuItem::Separator);
    }
    for worktree in worktrees {
        let open = shell.snapshot.windows.get(&worktree.path).is_some_and(|state| state.is_open());
        let title = if open { format!("Bring {} to Front", worktree.repo_name) } else { format!("Open {}", worktree.repo_name) };
        items.push(MenuItem::action(title, Act::OpenInCursor(vec![worktree.path.clone()])));
    }
    items
}

/// "Terminal": the terminal app, at one worktree or every one, named when the default is
/// known; with more than one terminal installed, the others in a submenu, this once.
pub fn terminal_app(shell: &Shell, worktrees: &[Worktree]) -> Vec<MenuItem> {
    let choices = shell.terminals.as_ref();
    let name = choices
        .and_then(|choices| choices.apps.iter().find(|app| Some(&app.bundle_id) == choices.default.as_ref()))
        .map_or("Terminal", |app| app.name.as_str());
    let mut items = Vec::new();
    if worktrees.len() > 1 {
        items.push(MenuItem::action(
            format!("{name} in every worktree"),
            Act::OpenInTerminal(worktrees.iter().map(|worktree| worktree.path.clone()).collect()),
        ));
        items.push(MenuItem::Separator);
    }
    for worktree in worktrees {
        items.push(MenuItem::action(format!("{name} in {}", worktree.repo_name), Act::OpenInTerminal(vec![worktree.path.clone()])));
    }
    if let Some(choices) = choices.filter(|choices| choices.apps.len() > 1) {
        let others = choices
            .apps
            .iter()
            .flat_map(|app| {
                worktrees.iter().map(move |worktree| {
                    MenuItem::action(
                        format!("{} in {}", app.name, worktree.repo_name),
                        Act::Terminal(crate::terminal_chooser::TerminalAct::OpenWith {
                            paths: vec![worktree.path.clone()],
                            bundle_id: app.bundle_id.clone(),
                        }),
                    )
                })
            })
            .collect();
        items.push(MenuItem::Separator);
        items.push(MenuItem::submenu("Other Terminals", others));
    }
    items
}

/// Everything to do with one worktree, from the "+" on its head in the sidebar or a
/// right-click on that head: a session or a shell here, Cursor, a terminal window, the
/// Finder, its pages, and — in a space with more than one folder — taking it out.
pub fn worktree_strip(shell: &Shell, worktree: &Worktree) -> Vec<MenuItem> {
    let path = worktree.path.clone();
    let mut items: Vec<MenuItem> = shell
        .snapshot
        .providers
        .iter()
        .map(|provider| {
            MenuItem::action(format!("New {} Session Here", provider.title()), Act::StartAgent { path: path.clone(), provider: *provider })
        })
        .collect();
    items.push(MenuItem::action("New Terminal Here", Act::NewTerminal { path: path.clone() }));
    items.push(MenuItem::Separator);
    let open = shell.snapshot.windows.get(&path).is_some_and(|state| state.is_open());
    items.push(MenuItem::action(
        if open { "Bring Cursor Window to Front" } else { "Open in Cursor" },
        Act::OpenInCursor(vec![path.clone()]),
    ));
    let terminal = shell
        .terminals
        .as_ref()
        .and_then(|choices| choices.apps.iter().find(|app| Some(&app.bundle_id) == choices.default.as_ref()))
        .map_or("a Terminal Window".to_string(), |app| app.name.clone());
    items.push(MenuItem::action(format!("Open in {terminal}"), Act::OpenInTerminal(vec![path.clone()])));
    items.push(MenuItem::action("Reveal in Finder", Act::RevealInFinder(path.clone())));
    items.push(MenuItem::Separator);
    if worktree.is_repository {
        items.push(MenuItem::action("Changes", Act::Open { page: baboon_core::panes::Page::changes(&path), beside: false }));
        items.push(MenuItem::action("Commit Graph", Act::Open { page: baboon_core::panes::Page::graph(&path), beside: false }));
    }
    items.push(MenuItem::action("Copy Path", Act::CopyText(path.clone())));
    if let Some(Target::Space { id }) = shell.selection.workbench.as_ref() {
        if let Some((space, _)) = shell.snapshot.spaces.iter().find(|(space, _)| space.id == *id) {
            if space.folders.len() > 1 && space.folders.contains(&path) {
                items.push(MenuItem::Separator);
                items.push(MenuItem::action(
                    format!("Take Folder Out of {}", space.name),
                    Act::Grotto(GrottoAct::TakeOut { id: *id, path }),
                ));
            }
        }
    }
    items
}

/// The rest: the pod's own menu, the space's, or the one worktree's.
pub fn more(shell: &Shell, target: &Target, worktrees: &[Worktree]) -> Vec<MenuItem> {
    match target {
        Target::Pod { .. } => pod_of(shell, target)
            .map(|pod| {
                // The tab is the Workbench: the entry that opens it says nothing here.
                crate::pod_menu::pod(shell, pod).into_iter().skip(2).collect()
            })
            .unwrap_or_default(),
        Target::Worktree { .. } => {
            worktrees.first().map(|worktree| crate::pod_menu::worktree(shell, worktree).into_iter().skip(2).collect()).unwrap_or_default()
        }
        Target::Space { id } => {
            let Some((space, folders)) = shell.snapshot.spaces.iter().find(|(space, _)| space.id == *id) else { return Vec::new() };
            let mut items = vec![MenuItem::action(
                if space.pinned { "Unpin" } else { "Pin" },
                Act::Grotto(GrottoAct::PinSpace { id: *id, pinned: !space.pinned }),
            )];
            items.push(MenuItem::action("Rename…", Act::Pod(crate::pod_menu::PodAct::RenameSpace(*id))));
            items.push(MenuItem::Separator);
            for folder in folders {
                items.push(MenuItem::submenu(
                    folder.repo_name.clone(),
                    vec![
                        MenuItem::action("Reveal in Finder", Act::RevealInFinder(folder.path.clone())),
                        MenuItem::action("Copy Path", Act::CopyText(folder.path.clone())),
                    ],
                ));
            }
            items.push(MenuItem::Separator);
            items.push(MenuItem::Header("Removing a space leaves its folders alone.".into()));
            items.push(MenuItem::action("Remove Space", Act::Grotto(GrottoAct::RemoveSpace(*id))));
            items
        }
    }
}

impl Shell {
    /// A head button pressed: its menu at the pointer, or — a menu of one entry — that entry
    /// straight away.
    pub fn header_act(&mut self, act: HeaderAct, window: &mut Window, cx: &mut Context<Self>) {
        let worktrees = super::worktrees(&self.snapshot, &act.target);
        let items = match act.menu {
            HeaderMenu::NewAgent => new_agent(self, &worktrees),
            HeaderMenu::NewTerminal => new_terminal(&worktrees),
            HeaderMenu::Cursor => cursor(self, &worktrees),
            HeaderMenu::TerminalApp => {
                // Which terminals there are is read once; until then the menu names none.
                if self.terminals.is_none() {
                    self.terminal_act(crate::terminal_chooser::TerminalAct::Look, cx);
                }
                terminal_app(self, &worktrees)
            }
            HeaderMenu::More => more(self, &act.target, &worktrees),
        };
        if items.is_empty() {
            return;
        }
        if act.menu != HeaderMenu::More {
            if let [MenuItem::Action { act: only, enabled: true, .. }] = items.as_slice() {
                let only = only.clone();
                self.run(only, window, cx);
                return;
            }
        }
        self.open_menu(window.mouse_position(), items, cx);
    }
}

/// A glyph that copies something, saying what in its tip.
fn copy_button(shell: &Shell, id: &'static str, glyph: &'static str, help: String, text: String, cx: &mut Context<Shell>) -> AnyElement {
    icon_button(&shell.palette, id, glyph, 11.0)
        .tip(&shell.palette, help)
        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::CopyText(text.clone()), window, cx)))
        .into_any_element()
}

/// A titled button of the head.
fn start_button(
    shell: &Shell,
    id: &'static str,
    glyph: AnyElement,
    title: &'static str,
    help: &'static str,
    act: HeaderAct,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let palette = &shell.palette;
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(5.0))
        .h(pt(26.0))
        .px(pt(9.0))
        .rounded(pt(7.0))
        .cursor_pointer()
        .text_size(pt(12.5))
        .hover(|style| style.bg(palette.primary(0.1)))
        .child(div().flex().flex_none().items_center().justify_center().size(pt(16.0)).child(glyph))
        .child(title)
        // It opens a menu, and says so.
        .child(icon("chevron-down").size(pt(8.0)).text_color(palette.tertiary()))
        .tip(palette, help)
        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Header(act.clone()), window, cx)))
        .into_any_element()
}

/// The head of a tab, `width` points across.
pub fn header(shell: &Shell, target: &Target, worktrees: &[Worktree], width: f32, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let snapshot = &shell.snapshot;
    let pod = pod_of(shell, target);
    let space = match target {
        Target::Space { id } => snapshot.spaces.iter().find(|(space, _)| space.id == *id).map(|(space, _)| space),
        _ => None,
    };
    let title = shell.tab_title(target);
    let glyph = if space.is_some() {
        "cave"
    } else if pod.is_some() {
        "grid"
    } else if worktrees.first().is_some_and(|worktree| worktree.is_main) {
        "home"
    } else {
        "branch"
    };
    let issues: &[baboon_core::models::IssueRef] = pod.map(|pod| pod.issues()).unwrap_or_default();
    let branch = pod.and_then(|pod| pod.branch()).or_else(|| worktrees.first().and_then(|worktree| worktree.branch.clone()));
    let pinned = pod.is_some_and(|pod| pod.is_pinned()) || space.is_some_and(|space| space.pinned);
    // A narrow column keeps the glyphs and lets the words go.
    let words = width >= 900.0;

    let mut name = div()
        .flex()
        .items_center()
        .gap(pt(8.0))
        .min_w_0()
        .child(icon(glyph).size(pt(14.0)).flex_none().text_color(palette.accent))
        // The title gives way first: a long name ends in an ellipsis while the tickets and
        // the copy buttons keep their place.
        .child(div().min_w_0().truncate().text_size(pt(16.0)).font_weight(FontWeight::SEMIBOLD).child(title.clone()));
    for issue in issues {
        let url = issue.url.clone();
        name = name.child(
            div()
                .id(SharedString::from(format!("header-issue-{}", issue.identifier)))
                .flex_none()
                .cursor_pointer()
                .child(chip(issue.identifier.clone(), palette.accent))
                .tip(palette, format!("{}\nClick to open it", issue.title))
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::OpenUrl(url.clone()), window, cx))),
        );
    }
    if pinned {
        name = name.child(icon("pin-fill").size(pt(10.0)).flex_none().text_color(palette.secondary()));
    }
    let mut copies = div().flex().flex_none().items_center();
    copies = copies.child(copy_button(shell, "header-copy-name", "textformat", format!("Copy the name: {title}"), title.clone(), cx));
    if !issues.is_empty() {
        let join = |each: fn(&baboon_core::models::IssueRef) -> &str, with: &str| issues.iter().map(each).collect::<Vec<_>>().join(with);
        let (ids, titles, links) =
            (join(|issue| &issue.identifier, ", "), join(|issue| &issue.title, "\n"), join(|issue| &issue.url, "\n"));
        let one = issues.len() == 1;
        copies = copies
            .child(copy_button(shell, "header-copy-ids", "hash", format!("Copy the ticket id: {ids}"), ids, cx))
            .child(copy_button(
                shell,
                "header-copy-titles",
                "quote",
                if one { format!("Copy the ticket's title: {titles}") } else { "Copy every ticket's title, one per line".to_string() },
                titles,
                cx,
            ))
            .child(copy_button(
                shell,
                "header-copy-links",
                "link",
                if one { "Copy the ticket's link".to_string() } else { "Copy every ticket's link, one per line".to_string() },
                links,
                cx,
            ));
    }
    if let Some(branch) = branch {
        copies = copies.child(copy_button(shell, "header-copy-branch", "branch", format!("Copy the branch: {branch}"), branch, cx));
    }
    name = name.child(copies);

    // One line under the name, and only what has no home of its own: what is going on, the
    // project when it is not the one selected, and what every agent here has spent.
    let live = snapshot.live_summary(worktrees.iter().map(|worktree| worktree.path.as_str()));
    let paths: Vec<String> = worktrees.iter().map(|worktree| worktree.path.clone()).collect();
    let spent = crate::indicators::spend_in(shell, &paths);
    let mut note = div().flex().items_center().gap(pt(10.0)).text_size(pt(12.0));
    note = match live_label(shell, &live, 12.0) {
        Some(label) => note.child(label),
        None => {
            // A space's folders need not be git's; say what they are.
            let folders = worktrees.iter().any(|worktree| !worktree.is_repository);
            let (one, many) = if folders { ("folder", "folders") } else { ("repository", "repositories") };
            note.child(div().text_color(palette.tertiary()).child(format!(
                "{} {} · nothing running",
                worktrees.len(),
                if worktrees.len() == 1 { one } else { many }
            )))
        }
    };
    if let Target::Pod { project_id, .. } = target {
        if snapshot.selected_project != Some(*project_id) {
            if let Some(project) = snapshot.project(*project_id) {
                note = note.child(div().text_color(palette.tertiary()).child(project.name.clone()));
            }
        }
    }
    note = note.children(crate::indicators::pod_spend_chip(shell, target, &spent, cx));

    // Cursor's windows on these folders, merged into one word.
    let merged =
        paths.iter().filter_map(|path| snapshot.windows.get(path)).fold(None, |sum: Option<baboon_core::windows::WindowState>, state| {
            let sum = sum.unwrap_or_default();
            Some(baboon_core::windows::WindowState { open: sum.open + state.open, minimized: sum.minimized + state.minimized })
        });
    let act = |menu| HeaderAct { menu, target: target.clone() };
    let accent = |name: &'static str| icon(name).size(pt(13.0)).text_color(palette.accent).into_any_element();
    let quiet = |name: &'static str| icon(name).size(pt(13.0)).text_color(palette.secondary()).into_any_element();
    let show = |title: &'static str| if words { title } else { "" };
    let mut starts = div().flex().flex_none().items_center().gap(pt(2.0));
    if space.is_none() {
        starts = starts
            .children(crate::badges::window_badge(palette, merged.as_ref(), snapshot.windows_readable).map(|badge| badge.mr(pt(8.0))));
    }
    starts = starts
        .child(start_button(
            shell,
            "header-new-agent",
            accent("sparkles"),
            show("New Agent"),
            "Start a fresh Claude Code, Codex, Droid or Crush session in a terminal inside Baboon.sh — the menu says in which repository",
            act(HeaderMenu::NewAgent),
            cx,
        ))
        .child(start_button(
            shell,
            "header-new-terminal",
            accent("terminal"),
            show("New Terminal"),
            "Open a shell inside Baboon.sh — the menu says in which repository",
            act(HeaderMenu::NewTerminal),
            cx,
        ))
        .child(start_button(
            shell,
            "header-cursor",
            quiet("code"),
            show("Cursor"),
            "Open in Cursor, or bring its window to the front — the menu says which repository",
            act(HeaderMenu::Cursor),
            cx,
        ))
        .child(start_button(
            shell,
            "header-terminal-app",
            quiet("window"),
            show("Terminal"),
            "Open a terminal window at a repository — the menu says which",
            act(HeaderMenu::TerminalApp),
            cx,
        ))
        .child(
            icon_button(palette, "header-more", "more", 15.0)
                .tip(
                    palette,
                    if space.is_some() {
                        "More actions for this space"
                    } else if pod.is_some() {
                        "More actions for this pod"
                    } else {
                        "More actions for this worktree"
                    },
                )
                .on_click(cx.listener({
                    let act = act(HeaderMenu::More);
                    move |this, _, window, cx| this.run(Act::Header(act.clone()), window, cx)
                })),
        );

    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(12.0))
        .w_full()
        .h(pt(HEIGHT))
        .px(pt(16.0))
        .child(div().flex().flex_col().flex_1().min_w_0().gap(pt(2.0)).child(name).child(note))
        .child(starts)
}

//! A pod's Workbench: on the left what the pod holds, repository by repository; on the right
//! the panes, each an editor group of tabs.

pub mod header;
pub mod overview;
pub mod panes;
pub mod sidebar;

use crate::shell::Shell;
use crate::store::Snapshot;
use crate::theme::pt;
use crate::tip::Tipped;
use baboon_core::live::LiveItem;
use baboon_core::models::Worktree;
use baboon_core::panes::{Page, Target};
use gpui::{div, prelude::*, Context, Div, MouseButton, SharedString, Stateful, Window};

/// The worktrees a tab is about: a pod's members, or the one folder.
pub fn worktrees(snapshot: &Snapshot, target: &Target) -> Vec<Worktree> {
    match target {
        Target::Pod { project_id, slug } => snapshot
            .pod(*project_id, slug)
            .map(|pod| pod.members.iter().map(|member| member.worktree.clone()).collect())
            .unwrap_or_default(),
        Target::Worktree { path } => snapshot.worktrees.get(path).cloned().into_iter().collect(),
        Target::Space { id } => {
            snapshot.spaces.iter().find(|(space, _)| space.id == *id).map(|(_, folders)| folders.clone()).unwrap_or_default()
        }
    }
}

/// The running thing a page is a face of, wherever in the tab it runs.
pub fn live_item<'a>(snapshot: &'a Snapshot, worktrees: &[Worktree], page: &Page) -> Option<&'a LiveItem> {
    // Document pages are most pages, and none of them is anything running.
    if !matches!(page, Page::Agent { .. } | Page::Terminal { .. } | Page::Process { .. } | Page::Output { .. }) {
        return None;
    }
    worktrees.iter().filter_map(|worktree| snapshot.running.get(&worktree.path)).flatten().find(|item| item.face_for(page).is_some())
}

/// The file or folder a tab stands for, for its Finder entries: a document's own path, a
/// terminal's or a conversation's folder; nothing for the Overview or a process.
pub fn tab_path(snapshot: &Snapshot, worktrees: &[Worktree], page: &Page) -> Option<String> {
    match page {
        Page::File { path } | Page::Changes { path } | Page::Graph { path } => Some(path.clone()),
        Page::Terminal { .. } => {
            live_item(snapshot, worktrees, page).and_then(|item| item.terminal.as_ref()).map(|terminal| terminal.cwd.clone())
        }
        Page::Agent { id } => live_item(snapshot, worktrees, page)
            .and_then(|item| {
                item.session.as_ref().map(|session| session.cwd.clone()).or_else(|| item.terminal.as_ref().map(|t| t.cwd.clone()))
            })
            .or_else(|| {
                worktrees
                    .iter()
                    .filter_map(|worktree| snapshot.past.get(&worktree.path))
                    .flatten()
                    .find(|session| session.id() == *id)
                    .map(|session| session.cwd.clone())
            }),
        Page::Overview | Page::Process { .. } | Page::Output { .. } => None,
    }
}

/// The worktree of the tab a page belongs to: the one it names, the one holding its file, or
/// the one its running thing (or past conversation) was found in.
pub fn tab_worktree<'a>(snapshot: &Snapshot, worktrees: &'a [Worktree], page: &Page) -> Option<&'a Worktree> {
    let holding = |path: &str| {
        worktrees
            .iter()
            .filter(|worktree| path == worktree.path || path.starts_with(&format!("{}/", worktree.path)))
            .max_by_key(|worktree| worktree.path.len())
    };
    match page {
        Page::Changes { path } | Page::Graph { path } | Page::File { path } => holding(path),
        Page::Terminal { .. } | Page::Agent { .. } => {
            let running = worktrees.iter().find(|worktree| {
                snapshot.running.get(&worktree.path).is_some_and(|items| items.iter().any(|item| item.face_for(page).is_some()))
            });
            running.or_else(|| match page {
                Page::Agent { id } => worktrees.iter().find(|worktree| {
                    snapshot.past.get(&worktree.path).is_some_and(|sessions| sessions.iter().any(|session| session.id() == *id))
                }),
                _ => None,
            })
        }
        Page::Overview | Page::Process { .. } | Page::Output { .. } => None,
    }
}

/// What stands beside a tab's name: the folder, when another tab in the strip has the same file
/// name (as an editor tells two `index.ts` apart); else the repository, in a tab of several, for
/// a page that belongs to one.
pub fn tab_detail(snapshot: &Snapshot, worktrees: &[Worktree], page: &Page, strip: &[Page]) -> Option<String> {
    let name = |path: &str| path.rsplit('/').next().unwrap_or(path).to_string();
    if let Page::File { path } = page {
        let clashes =
            strip.iter().any(|other| matches!(other, Page::File { path: theirs } if theirs != path && name(theirs) == name(path)));
        if clashes {
            return path.rsplit_once('/').map(|(folder, _)| name(folder));
        }
    }
    if worktrees.len() < 2 {
        return None;
    }
    tab_worktree(snapshot, worktrees, page).map(|worktree| worktree.repo_name.clone())
}

/// Which of a tab's repositories holds a path, by its place among them: the place is what gives
/// a repository its colour, so it is read from the page's own tab and not from the one in front.
pub fn holder(worktrees: &[Worktree], path: &str) -> Option<usize> {
    worktrees
        .iter()
        .enumerate()
        .filter(|(_, worktree)| path == worktree.path || path.starts_with(&format!("{}/", worktree.path)))
        .max_by_key(|(_, worktree)| worktree.path.len())
        .map(|(index, _)| index)
}

/// Whose page this is, at the start of its head: the repository's bar and name in its colour.
/// A right-click opens the repository's own menu, from whatever page is up. Nothing for a path
/// outside the tab.
pub fn whose(shell: &Shell, worktrees: &[Worktree], path: &str, cx: &mut Context<Shell>) -> Option<Stateful<Div>> {
    let index = holder(worktrees, path)?;
    let worktree = worktrees[index].clone();
    let tint = crate::theme::hex(baboon_core::overview::tint(index));
    Some(
        crate::controls::swatch(worktree.repo_name.clone(), tint)
            .id(SharedString::from(format!("whose-{path}")))
            .tip(&shell.palette, format!("{}\nRight-click for this repository's menu", worktree.path))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    let items = crate::pod_menu::worktree(this, &worktree);
                    this.open_menu(window.mouse_position(), items, cx);
                    cx.stop_propagation();
                }),
            ),
    )
}

/// What a page is called on its tab.
pub fn page_title(snapshot: &Snapshot, worktrees: &[Worktree], page: &Page) -> String {
    page.title(|page| match page {
        Page::Agent { id } => live_item(snapshot, worktrees, page).map(LiveItem::title).or_else(|| {
            worktrees
                .iter()
                .filter_map(|worktree| snapshot.past.get(&worktree.path))
                .flatten()
                .find(|session| session.id() == *id)
                .map(|session| session.title.clone())
        }),
        _ => live_item(snapshot, worktrees, page).map(LiveItem::title),
    })
}

/// A tab's page in an area `width` by `height` points: the whole window's content, or one of
/// its columns.
pub fn page(shell: &Shell, target: &Target, width: f32, height: f32, window: &mut Window, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let worktrees = worktrees(&shell.snapshot, target);
    let head = header::header(shell, target, &worktrees, width, cx);
    let total = width;
    let sidebar_width = shell.split_width(crate::splits::Split::Workbench, total);
    let width = width - sidebar_width - 1.0;
    let height = height - header::HEIGHT - 1.0;
    let body = div()
        .flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(sidebar::sidebar(shell, target, &worktrees, sidebar_width, cx))
        .child(crate::splits::divider(shell, crate::splits::Split::Workbench, total, cx))
        .child(div().relative().flex_1().min_w_0().h_full().child(panes::tree(
            shell,
            target,
            &worktrees,
            width.max(200.0),
            height.max(120.0),
            window,
            cx,
        )));
    div()
        .flex()
        .flex_col()
        .size_full()
        .child(head)
        .child(div().flex_none().h(gpui::px(1.0)).w_full().bg(palette.primary(0.12)))
        .child(body)
        .text_size(pt(13.0))
}

#[cfg(test)]
mod tab_tests {
    use super::*;

    fn worktree(repo: &str, path: &str) -> Worktree {
        Worktree {
            repo_name: repo.into(),
            path: path.into(),
            head: String::new(),
            branch: Some("b".into()),
            is_main: false,
            is_locked: false,
            is_prunable: false,
            is_repository: true,
        }
    }

    #[test]
    fn a_page_belongs_to_the_innermost_repository_that_holds_its_path() {
        let nested = [worktree("api", "/w/api"), worktree("web", "/w/api/web"), worktree("docs", "/w/docs")];
        assert_eq!(holder(&nested, "/w/api"), Some(0));
        assert_eq!(holder(&nested, "/w/api/web/src/index.ts"), Some(1));
        assert_eq!(holder(&nested, "/w/docs/README.md"), Some(2));
        // A folder that only starts with the same letters is another folder.
        assert_eq!(holder(&nested, "/w/docs-old/README.md"), None);
    }

    #[test]
    fn a_tab_names_its_repository_in_a_pod_of_several_and_its_folder_when_names_clash() {
        let snapshot = Snapshot::default();
        let both = [worktree("api", "/w/api.fix"), worktree("web", "/w/web.fix")];
        let file = |path: &str| Page::File { path: path.into() };
        let a = file("/w/web.fix/src/index.ts");
        let b = file("/w/api.fix/lib/index.ts");
        let readme = file("/w/api.fix/README.md");
        // The repository a page belongs to, when the tab has two.
        assert_eq!(tab_detail(&snapshot, &both, &readme, std::slice::from_ref(&readme)), Some("api".into()));
        assert_eq!(tab_detail(&snapshot, &both, &Page::Changes { path: "/w/web.fix".into() }, &[]), Some("web".into()));
        // Two index.ts in one strip: each says its folder instead.
        let strip = [a.clone(), b.clone()];
        assert_eq!(tab_detail(&snapshot, &both, &a, &strip), Some("src".into()));
        assert_eq!(tab_detail(&snapshot, &both, &b, &strip), Some("lib".into()));
        // A tab of one repository says nothing more; neither does the Overview.
        assert_eq!(tab_detail(&snapshot, &both[..1], &readme, std::slice::from_ref(&readme)), None);
        assert_eq!(tab_detail(&snapshot, &both, &Page::Overview, &[]), None);
        // The Finder's path and the root a relative path is taken from.
        assert_eq!(tab_path(&snapshot, &both, &readme).as_deref(), Some("/w/api.fix/README.md"));
        assert_eq!(tab_worktree(&snapshot, &both, &readme).map(|w| w.path.as_str()), Some("/w/api.fix"));
        assert_eq!(tab_path(&snapshot, &both, &Page::Overview), None);
        let items = crate::pod_menu::finder("/w/api.fix/README.md", Some("/w/api.fix"));
        let titles: Vec<_> = items.iter().map(|item| item.title().to_string()).collect();
        assert_eq!(titles, ["Reveal in Finder", "Copy Path", "Copy Relative Path"]);
        assert!(matches!(&items[2], crate::menu::MenuItem::Action { act: crate::shell::Act::CopyText(text), .. } if text == "README.md"));
        assert_eq!(crate::pod_menu::finder("/w/api.fix", None).len(), 2);
    }
}

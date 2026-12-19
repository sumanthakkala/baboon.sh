//! A worktree's commit graph: the commits of this branch or of every branch, drawn with their
//! lanes; a commit picked shows its files, and a file its diff.
//!
//! The history is read off the interface's thread under a generation, a page of commits at a
//! time; rows are drawn only where they are on screen.

use crate::changes::{diff_rows, head_button, status_tint, OpenGap, Shown};
use crate::controls::empty_state;
use crate::icons::icon;
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::changes::{self, ChangedFile, DiffSide};
use baboon_core::history::{self, CommitHistory, GraphRow, Ref, RefKind, Scope};
use gpui::{
    canvas, div, point, prelude::*, px, uniform_list, AnyElement, Context, Div, FontWeight, Hsla, PathBuilder, SharedString, WeakEntity,
};
use std::collections::HashSet;
use std::sync::Arc;

const ROW: f32 = 28.0;
const LANE: f32 = 14.0;

pub struct Graph {
    pub scope: Scope,
    pub history: Option<Arc<CommitHistory>>,
    pub loading: bool,
    generation: u64,
    /// How many commits are asked for; grows a page at a time.
    pub limit: usize,
    pub selected: Option<String>,
    /// The picked commit's files, once read.
    pub files: Option<Arc<Vec<ChangedFile>>>,
    pub picked: Option<ChangedFile>,
    pub shown: Option<Arc<Shown>>,
    pub expanded: HashSet<usize>,
    /// Where the commit's diff is scrolled to, for the overview beside it.
    pub scroll: gpui::UniformListScrollHandle,
    /// How far the commit's diff is slid sideways, in points.
    pub slide: f32,
    /// Inline or side by side, once chosen; until then, whichever the width suits.
    pub side_by_side: Option<bool>,
    detail_generation: u64,
}

impl Default for Graph {
    fn default() -> Graph {
        Graph {
            scope: Scope::Branch,
            history: None,
            loading: false,
            generation: 0,
            limit: history::PAGE_SIZE,
            selected: None,
            files: None,
            picked: None,
            shown: None,
            expanded: HashSet::new(),
            scroll: gpui::UniformListScrollHandle::new(),
            slide: 0.0,
            side_by_side: None,
            detail_generation: 0,
        }
    }
}

impl Graph {
    /// Another scope is another history: what was read and picked is let go. The generations
    /// go on counting, so an answer still on its way for the old scope is not taken for new.
    pub fn rescope(&mut self, scope: Scope) {
        let (generation, detail_generation) = (self.generation + 1, self.detail_generation + 1);
        *self = Graph { scope, generation, detail_generation, ..Default::default() };
    }
}

impl Shell {
    /// Reads a worktree's history in the scope and to the length its page shows.
    pub fn load_graph(&mut self, path: &str, cx: &mut Context<Self>) {
        let graph = self.graphs.entry(path.to_string()).or_default();
        graph.generation += 1;
        graph.loading = true;
        let (generation, scope, limit, at) = (graph.generation, graph.scope, graph.limit, path.to_string());
        cx.spawn(async move |this, cx| {
            let folder = at.clone();
            let read = cx.background_executor().spawn(async move { history::read(&folder, scope, limit) }).await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                let Some(graph) = shell.graphs.get_mut(&at) else { return };
                if graph.generation != generation {
                    return;
                }
                graph.loading = false;
                // A history seen for the first time opens on its newest commit.
                let first = match (&graph.history, &graph.selected) {
                    (None, None) => read.commits.first().map(|commit| commit.hash.clone()),
                    _ => None,
                };
                if graph.history.as_deref() != Some(&read) {
                    graph.history = Some(Arc::new(read));
                }
                if let Some(hash) = first {
                    shell.select_commit(&at, &hash, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Picks a commit, or lets go of the one picked, and reads its files.
    pub fn select_commit(&mut self, path: &str, hash: &str, cx: &mut Context<Self>) {
        let Some(graph) = self.graphs.get_mut(path) else { return };
        graph.detail_generation += 1;
        (graph.files, graph.picked, graph.shown) = (None, None, None);
        graph.expanded.clear();
        graph.slide = 0.0;
        graph.scroll = gpui::UniformListScrollHandle::new();
        if graph.selected.as_deref() == Some(hash) {
            graph.selected = None;
            return;
        }
        graph.selected = Some(hash.to_string());
        let parent = graph
            .history
            .as_ref()
            .and_then(|history| history.commits.iter().find(|commit| commit.hash == hash))
            .and_then(|commit| commit.first_parent().map(str::to_string));
        let (generation, at, hash) = (graph.detail_generation, path.to_string(), hash.to_string());
        cx.spawn(async move |this, cx| {
            let (folder, commit) = (at.clone(), hash.clone());
            let files = cx.background_executor().spawn(async move { changes::files_of_commit(&commit, parent.as_deref(), &folder) }).await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                let Some(graph) = shell.graphs.get_mut(&at).filter(|graph| graph.detail_generation == generation) else { return };
                let first = files.first().cloned();
                graph.files = Some(Arc::new(files));
                cx.notify();
                // The first file's diff comes with the commit, as picking it would give.
                if let Some(first) = first {
                    shell.select_commit_file(&at, first, cx);
                }
            });
        })
        .detach();
    }

    pub fn select_commit_file(&mut self, path: &str, file: ChangedFile, cx: &mut Context<Self>) {
        let Some(graph) = self.graphs.get_mut(path) else { return };
        let Some(hash) = graph.selected.clone() else { return };
        graph.detail_generation += 1;
        graph.picked = Some(file.clone());
        graph.expanded.clear();
        graph.slide = 0.0;
        graph.scroll = gpui::UniformListScrollHandle::new();
        let parent = graph
            .history
            .as_ref()
            .and_then(|history| history.commits.iter().find(|commit| commit.hash == hash))
            .and_then(|commit| commit.first_parent().map(str::to_string));
        let (generation, at) = (graph.detail_generation, path.to_string());
        cx.spawn(async move |this, cx| {
            let folder = at.clone();
            let shown = cx
                .background_executor()
                .spawn(async move { Shown::of(changes::diff(&folder, &file, &DiffSide::Commit { hash, parent })) })
                .await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                let Some(graph) = shell.graphs.get_mut(&at).filter(|graph| graph.detail_generation == generation) else { return };
                graph.shown = Some(Arc::new(shown));
                cx.notify();
            });
        })
        .detach();
    }
}

/// A commit row's right-click: what can be copied of it.
pub fn commit_menu(commit: &baboon_core::history::Commit) -> Vec<crate::menu::MenuItem> {
    use crate::menu::MenuItem;
    vec![
        MenuItem::action("Copy Hash", Act::CopyText(commit.hash.clone())),
        MenuItem::action("Copy Short Hash", Act::CopyText(commit.short())),
        MenuItem::action("Copy Subject", Act::CopyText(commit.subject.clone())),
    ]
}

/// What a commit row says when pointed at: the whole subject, who, when, and that it is a merge.
pub fn commit_help(commit: &baboon_core::history::Commit) -> String {
    let when = baboon_core::time::from_unix(commit.date);
    let mut help = format!("{}\n{} · {} · {}", commit.subject, commit.author, when, commit.short());
    if commit.is_merge() {
        help.push_str(&format!("\nMerge of {} parents", commit.parents.len()));
    }
    help
}

/// How long ago, in a few characters.
pub fn ago(now: i64, then: i64) -> String {
    let seconds = (now - then).max(0);
    match seconds {
        0..=59 => "now".into(),
        60..=3_599 => format!("{}m", seconds / 60),
        3_600..=86_399 => format!("{}h", seconds / 3_600),
        86_400..=604_799 => format!("{}d", seconds / 86_400),
        604_800..=2_629_799 => format!("{}w", seconds / 604_800),
        2_629_800..=31_557_599 => format!("{}mo", seconds / 2_629_800),
        _ => format!("{}y", seconds / 31_557_600),
    }
}

fn lane_tint(lane: usize) -> Hsla {
    let hex = u32::from_str_radix(history::lane_color(lane as i64), 16).unwrap_or(0x4C8DFF);
    gpui::rgb(hex).into()
}

/// The lanes of one row: lines through it, into its commit and out of it, and the commit's dot.
fn lanes(row: &GraphRow, widest: usize, is_head: bool, ground: Hsla) -> impl IntoElement {
    let (column, through, into, out, count) =
        (row.column, row.pass_through.clone(), row.into_node.clone(), row.out_of_node.clone(), widest);
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let scale = window.rem_size() / px(16.0);
            let x = |lane: usize| bounds.origin.x + px((lane as f32 + 0.5) * LANE * scale + 4.0 * scale);
            let (top, middle, bottom) = (bounds.origin.y, bounds.origin.y + bounds.size.height / 2.0, bounds.origin.y + bounds.size.height);
            let mut line = |from: (gpui::Pixels, gpui::Pixels), to: (gpui::Pixels, gpui::Pixels), lane: usize| {
                let mut path = PathBuilder::stroke(px(1.6 * scale));
                path.move_to(point(from.0, from.1));
                if from.0 == to.0 {
                    path.line_to(point(to.0, to.1));
                } else {
                    // A lane that changes column bends, leaving and arriving straight.
                    let half = (from.1 + to.1) / 2.0;
                    path.cubic_bezier_to(point(to.0, to.1), point(from.0, half), point(to.0, half));
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, lane_tint(lane));
                }
            };
            for lane in &through {
                line((x(*lane), top), (x(*lane), bottom), *lane);
            }
            for lane in &into {
                line((x(*lane), top), (x(column), middle), *lane);
            }
            for lane in &out {
                line((x(column), middle), (x(*lane), bottom), *lane);
            }
            let radius = px(if is_head { 5.0 } else { 4.0 } * scale);
            let dot = gpui::Bounds::new(point(x(column) - radius, middle - radius), gpui::size(radius * 2.0, radius * 2.0));
            window.paint_quad(gpui::fill(dot, lane_tint(column)).corner_radii(radius));
            if is_head {
                // The checked-out commit is a ring.
                let inner = radius - px(2.0 * scale);
                let hole = gpui::Bounds::new(point(x(column) - inner, middle - inner), gpui::size(inner * 2.0, inner * 2.0));
                window.paint_quad(gpui::fill(hole, ground).corner_radii(inner));
            }
        },
    )
    .w(pt(count.max(1) as f32 * LANE + 8.0))
    .h_full()
    .flex_none()
}

fn ref_chip(palette: &Palette, one: &Ref) -> Div {
    let tint = match one.kind {
        RefKind::Head => palette.accent,
        RefKind::Local => palette.green(),
        RefKind::Remote => palette.blue(),
        RefKind::Tag => palette.yellow(),
    };
    div()
        .flex_none()
        .max_w(pt(170.0))
        .truncate()
        .px(pt(6.0))
        .rounded(pt(4.0))
        .bg(tint.opacity(0.16))
        .border_1()
        .border_color(tint.opacity(if one.is_head { 0.7 } else { 0.3 }))
        .text_size(pt(10.5))
        .font_weight(if one.is_head { FontWeight::BOLD } else { FontWeight::SEMIBOLD })
        .text_color(tint)
        .child(one.name.clone())
}

fn file_name(path: &str) -> (&str, &str) {
    path.rsplit_once('/').map_or((path, ""), |(folder, name)| (name, folder))
}

/// The graph's page for one worktree.
/// Under this the page is too narrow for the commits and a commit side by side: the commit
/// goes under the list instead.
pub const WIDE: f32 = 720.0;

pub fn page(shell: &Shell, path: &str, width: f32, height: f32, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let weak: WeakEntity<Shell> = cx.entity().downgrade();
    let Some(graph) = shell.graphs.get(path) else {
        // A page restored with the window has nothing read yet: ask once, after this frame.
        let (weak, at) = (weak.clone(), path.to_string());
        cx.defer(move |cx| {
            let _ = weak.update(cx, |shell, cx| shell.load_graph(&at, cx));
        });
        return empty_state(palette, "graph", "Commit Graph", "Reading the history…", None).size_full().into_any_element();
    };
    let mut head = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(8.0))
        .w_full()
        .h(pt(38.0))
        .px(pt(12.0))
        .border_b_1()
        .border_color(palette.primary(0.09))
        .child(icon("graph").size(pt(13.0)).text_color(palette.purple()))
        .child(div().flex_none().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).child("Commit Graph"))
        .child(div().flex_1().min_w_0().truncate().text_size(pt(12.0)).text_color(palette.secondary()).child(match &graph.history {
            Some(history) => format!("{} commits{}", history.commits.len(), if history.may_have_more { ", more below" } else { "" }),
            None => String::new(),
        }));
    for (scope, id) in [(Scope::Branch, "graph-scope-branch"), (Scope::All, "graph-scope-all")] {
        let at = path.to_string();
        head = head.child(
            head_button(palette, id, scope.title(), graph.scope == scope)
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::SetGraphScope { path: at.clone(), scope }, window, cx))),
        );
    }
    let Some(history) = graph.history.clone() else {
        return div()
            .flex()
            .flex_col()
            .size_full()
            .child(head)
            .child(empty_state(palette, "graph", "Commit Graph", "Reading the history…", None).size_full())
            .into_any_element();
    };
    if let Some(error) = &history.error {
        return div()
            .flex()
            .flex_col()
            .size_full()
            .child(head)
            .child(empty_state(palette, "warning", "Git could not read the history", error, None).size_full())
            .into_any_element();
    }
    if history.rows.is_empty() {
        return div()
            .flex()
            .flex_col()
            .size_full()
            .child(head)
            .child(empty_state(palette, "graph", "No commits yet", "This branch has no history to draw.", None).size_full())
            .into_any_element();
    }

    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs() as i64);
    let rows = {
        let (history, palette, at, weak) = (history.clone(), palette.clone(), path.to_string(), weak.clone());
        let selected = graph.selected.clone();
        let more = history.may_have_more;
        // One width for every row, so the subjects line up in a column.
        let widest = history.rows.iter().map(|row| row.lane_count).max().unwrap_or(1);
        let count = history.rows.len() + usize::from(more);
        uniform_list("graph-rows", count, move |range, _, _| {
            range
                .map(|index| {
                    let (weak, at) = (weak.clone(), at.clone());
                    let Some(row) = history.rows.get(index) else {
                        // Past the last commit read: the next page.
                        return div()
                            .id("graph-more")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w_full()
                            .h(pt(ROW))
                            .text_size(pt(12.0))
                            .text_color(palette.accent)
                            .cursor_pointer()
                            .hover(|style| style.bg(palette.primary(0.06)))
                            .child("Show more commits")
                            .on_click(move |_, window, cx| {
                                let _ = weak.update(cx, |shell, cx| shell.run(Act::MoreCommits { path: at.clone() }, window, cx));
                            })
                            .into_any_element();
                    };
                    let commit = &row.commit;
                    let picked = selected.as_deref() == Some(commit.hash.as_str());
                    let is_head = history.head.as_deref() == Some(commit.hash.as_str());
                    let hash = commit.hash.clone();
                    // The checked-out commit's ring is cut with the ground's own tone.
                    let ground = if palette.dark { gpui::black() } else { gpui::white() };
                    div()
                        .id(SharedString::from(format!("commit-{}", commit.hash)))
                        .flex()
                        .items_center()
                        .gap(pt(7.0))
                        .w_full()
                        .h(pt(ROW))
                        .pr(pt(12.0))
                        .cursor_pointer()
                        .when(picked, |this| this.bg(palette.accent.opacity(0.16)))
                        .when(!picked, |this| this.hover(|style| style.bg(palette.primary(0.06))))
                        .child(lanes(row, widest, is_head, ground))
                        .children(commit.refs.iter().take(4).map(|one| ref_chip(&palette, one)))
                        .when(commit.refs.len() > 4, |this| {
                            this.child(
                                div()
                                    .flex_none()
                                    .text_size(pt(10.5))
                                    .text_color(palette.tertiary())
                                    .child(format!("+{}", commit.refs.len() - 4)),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(pt(13.0))
                                .font_weight(if picked { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                                .child(commit.subject.clone()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .max_w(pt(130.0))
                                .truncate()
                                .text_size(pt(12.0))
                                .text_color(palette.secondary())
                                .child(commit.author.clone()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .w(pt(34.0))
                                .text_right()
                                .text_size(pt(11.5))
                                .text_color(palette.tertiary())
                                .child(ago(now, commit.date)),
                        )
                        .child(
                            div()
                                .flex_none()
                                .font_family(crate::terminal::FONT)
                                .text_size(pt(11.0))
                                .text_color(palette.tertiary())
                                .child(commit.short()),
                        )
                        .on_click({
                            let weak = weak.clone();
                            move |_, window, cx| {
                                let _ = weak.update(cx, |shell, cx| {
                                    shell.run(Act::SelectCommit { path: at.clone(), hash: hash.clone() }, window, cx)
                                });
                            }
                        })
                        .on_mouse_down(gpui::MouseButton::Right, {
                            let items = commit_menu(commit);
                            move |_, window, cx| {
                                let items = items.clone();
                                let _ = weak.update(cx, |shell, cx| shell.open_menu(window.mouse_position(), items, cx));
                            }
                        })
                        .tip(&palette, commit_help(commit))
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        })
        .size_full()
    };

    // Wide enough, the commits keep a column whose width drags and the commit picked stands
    // beside them; narrower, the list keeps the upper part and the commit takes the rest.
    let wide = width >= WIDE;
    let list_width = shell.split_width(crate::splits::Split::Graph, width);
    let Some(commit) = graph.selected.as_ref().and_then(|hash| history.commits.iter().find(|commit| &commit.hash == hash)) else {
        if !wide {
            return div().flex().flex_col().size_full().child(head).child(div().flex_1().min_h_0().w_full().child(rows)).into_any_element();
        }
        return div()
            .flex()
            .flex_col()
            .size_full()
            .child(head)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(div().flex_none().w(pt(list_width)).h_full().child(rows))
                    .child(crate::splits::divider(shell, crate::splits::Split::Graph, width, cx))
                    .child(
                        div().flex_1().min_w_0().h_full().child(
                            empty_state(palette, "graph", "Pick a commit", "Its files and their diffs show here.", None).size_full(),
                        ),
                    ),
            )
            .into_any_element();
    };
    let upper = ((height - 38.0) * 0.42).max(120.0);
    let diff_width = if wide { width - list_width - 1.0 } else { width - 270.0 };
    let side_by_side = graph.side_by_side.unwrap_or(diff_width >= 760.0);
    let mut facts = vec![commit.author.clone(), format!("{} ago", ago(now, commit.date)).replace("now ago", "just now")];
    if commit.is_merge() {
        facts.push(format!(
            "merge of {}",
            commit.parents.iter().map(|parent| parent.chars().take(7).collect::<String>()).collect::<Vec<_>>().join(" + ")
        ));
    }
    let about = div()
        .flex()
        .flex_none()
        .flex_col()
        .gap(pt(3.0))
        .w_full()
        .px(pt(14.0))
        .py(pt(9.0))
        .border_y_1()
        .border_color(palette.primary(0.1))
        .child(div().w_full().truncate().text_size(pt(14.0)).font_weight(FontWeight::SEMIBOLD).child(commit.subject.clone()))
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(8.0))
                .text_size(pt(11.5))
                .text_color(palette.secondary())
                .child(div().font_family(crate::terminal::FONT).text_color(palette.accent).child(commit.short()))
                .child(facts.join(" · ")),
        );
    let files: AnyElement = match &graph.files {
        None => div().p(pt(10.0)).text_size(pt(12.0)).text_color(palette.tertiary()).child("Reading…").into_any_element(),
        Some(files) if files.is_empty() => {
            div().p(pt(10.0)).text_size(pt(12.0)).text_color(palette.tertiary()).child("No files changed").into_any_element()
        }
        Some(files) => {
            let mut list = div().id("commit-files").flex().flex_col().size_full().overflow_y_scroll().p(pt(4.0));
            for (index, file) in files.iter().enumerate() {
                let picked = graph.picked.as_ref().is_some_and(|one| one.path == file.path);
                let (name, folder) = file_name(&file.path);
                let (at, to) = (path.to_string(), file.clone());
                list = list.child(
                    div()
                        .id(SharedString::from(format!("commit-file-{index}")))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(pt(7.0))
                        .w_full()
                        .h(pt(24.0))
                        .px(pt(8.0))
                        .rounded(pt(6.0))
                        .cursor_pointer()
                        .when(picked, |this| this.bg(palette.accent.opacity(0.16)))
                        .when(!picked, |this| this.hover(|style| style.bg(palette.primary(0.07))))
                        .child(
                            div()
                                .flex_none()
                                .w(pt(12.0))
                                .text_size(pt(11.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(status_tint(palette, file.status))
                                .child(file.status.letter()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .max_w_full()
                                .truncate()
                                .text_size(pt(12.5))
                                .font_weight(if picked { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                                .child(name.to_string()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(pt(11.5))
                                .text_color(palette.secondary())
                                .child(folder.to_string()),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run(Act::SelectCommitFile { path: at.clone(), file: to.clone() }, window, cx)
                        })),
                );
            }
            list.into_any_element()
        }
    };
    let diff: AnyElement = match (&graph.picked, &graph.shown) {
        (None, _) => div()
            .flex()
            .size_full()
            .items_center()
            .justify_center()
            .text_size(pt(12.5))
            .text_color(palette.secondary())
            .child("Pick a file for its diff")
            .into_any_element(),
        (Some(_), None) => div()
            .flex()
            .size_full()
            .items_center()
            .justify_center()
            .text_size(pt(12.5))
            .text_color(palette.tertiary())
            .child("Reading the diff…")
            .into_any_element(),
        (Some(_), Some(shown)) if shown.diff.is_binary => div()
            .flex()
            .size_full()
            .items_center()
            .justify_center()
            .text_size(pt(12.5))
            .text_color(palette.secondary())
            .child("Binary file: nothing to compare as text")
            .into_any_element(),
        (Some(_), Some(shown)) => {
            let at = path.to_string();
            let open: OpenGap = Arc::new(move |start, cx| {
                let _ = weak.update(cx, |shell, cx| {
                    if let Some(graph) = shell.graphs.get_mut(&at) {
                        graph.expanded.insert(start);
                        cx.notify();
                    }
                });
            });
            let (weak, at) = (cx.entity().downgrade(), path.to_string());
            let slide = crate::changes::Slide {
                scroll: graph.scroll.clone(),
                offset: graph.slide,
                set: Arc::new(move |offset, cx| {
                    let _ = weak.update(cx, |shell: &mut Shell, cx| {
                        if let Some(graph) = shell.graphs.get_mut(&at) {
                            graph.slide = offset;
                            cx.notify();
                        }
                    });
                }),
            };
            diff_rows(palette, "commit-diff", shown.clone(), &graph.expanded, side_by_side, open, slide)
        }
    };
    // How many files, and how their diffs are drawn.
    let count = graph.files.as_ref().map_or(0, |files| files.len());
    let mut files_head = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(8.0))
        .w_full()
        .h(pt(30.0))
        .px(pt(14.0))
        .child(div().flex_none().text_size(pt(11.0)).font_weight(FontWeight::SEMIBOLD).text_color(palette.secondary()).child("FILES"))
        .child(div().flex_1().text_size(pt(11.0)).text_color(palette.secondary()).child(match &graph.files {
            Some(_) => count.to_string(),
            None => "…".to_string(),
        }));
    for (wanted, id, title) in [(false, "graph-view-unified", "Inline"), (true, "graph-view-split", "Side by Side")] {
        let at = path.to_string();
        files_head =
            files_head.child(head_button(palette, id, title, side_by_side == wanted).on_click(cx.listener(move |this, _, window, cx| {
                this.run(Act::SetGraphSideBySide { path: at.clone(), side_by_side: wanted }, window, cx)
            })));
    }
    if wide {
        // The file whose diff shows, named over it.
        let named = graph.picked.as_ref().map(|file| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(8.0))
                .w_full()
                .h(pt(28.0))
                .px(pt(14.0))
                .border_y_1()
                .border_color(palette.primary(0.1))
                .child(
                    div()
                        .flex_none()
                        .text_size(pt(11.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(status_tint(palette, file.status))
                        .child(file.status.letter()),
                )
                .child(
                    div()
                        .flex_none()
                        .max_w_full()
                        .truncate()
                        .text_size(pt(11.5))
                        .font_family(crate::terminal::FONT)
                        .child(file.path.clone()),
                )
                .children(file.previous_path.as_ref().map(|from| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(pt(10.5))
                        .font_family(crate::terminal::FONT)
                        .text_color(palette.tertiary())
                        .child(format!("← {from}"))
                }))
        });
        let listed = (count.max(1) as f32 * 26.0 + 12.0).min(240.0);
        return div()
            .flex()
            .flex_col()
            .size_full()
            .child(head)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(div().flex_none().w(pt(list_width)).h_full().child(rows))
                    .child(crate::splits::divider(shell, crate::splits::Split::Graph, width, cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(about)
                            .child(files_head)
                            .child(div().flex_none().w_full().h(pt(listed)).child(files))
                            .children(named)
                            .child(div().flex_1().min_h_0().w_full().overflow_hidden().child(diff)),
                    ),
            )
            .into_any_element();
    }
    div()
        .flex()
        .flex_col()
        .size_full()
        .child(head)
        .child(div().flex_none().w_full().h(pt(upper)).child(rows))
        .child(about)
        .child(files_head)
        .child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(div().flex_none().w(pt(270.0)).h_full().border_r_1().border_color(palette.primary(0.1)).child(files))
                .child(div().flex_1().min_w_0().h_full().overflow_hidden().child(diff)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn how_long_ago_fits_in_a_few_characters() {
        let now = 1_800_000_000;
        let said: Vec<String> =
            [5, 90, 7_200, 3 * 86_400, 15 * 86_400, 70 * 86_400, 800 * 86_400, -40].iter().map(|seconds| ago(now, now - seconds)).collect();
        assert_eq!(said, ["now", "1m", "2h", "3d", "2w", "2mo", "2y", "now"]);
    }

    #[test]
    fn a_path_splits_into_its_name_and_its_folder() {
        assert_eq!(file_name("src/session/refresh.rs"), ("refresh.rs", "src/session"));
        assert_eq!(file_name("README.md"), ("README.md", ""));
    }
}

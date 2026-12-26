//! A worktree's commit graph: the commits of this branch or of every branch, drawn with their
//! lanes; a commit picked shows its files, and a file its diff.
//!
//! The history is read off the interface's thread under a generation, a page of commits at a
//! time; rows are drawn only where they are on screen.

use crate::changes::{choice, diff_rows, line_counts, path_line, status_tag, OpenGap, Shown};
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

/// The same as it is read in a sentence of its own: "7h ago", and "now" for the last minute.
pub fn since(now: i64, then: i64) -> String {
    match ago(now, then) {
        said if said == "now" => said,
        said => format!("{said} ago"),
    }
}

/// A commit's date in full, for the head over its files.
fn full_date(seconds: i64) -> String {
    let iso = baboon_core::time::from_unix(seconds);
    format!("{} {} UTC", &iso[..10], &iso[11..16])
}

fn lane_tint(lane: usize) -> Hsla {
    let hex = u32::from_str_radix(history::lane_color(lane as i64), 16).unwrap_or(0x4C8DFF);
    gpui::rgb(hex).into()
}

/// The lanes of one row: lines through it, into its commit and out of it, and the commit's dot.
/// The lines of one row and its commit's dot: filled for a commit, open for a merge, with a ring
/// round the one checked out.
fn lanes(row: &GraphRow, widest: usize, is_head: bool) -> impl IntoElement {
    let is_merge = row.commit.is_merge();
    let (column, through, into, out, count) =
        (row.column, row.pass_through.clone(), row.into_node.clone(), row.out_of_node.clone(), widest);
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let scale = window.rem_size() / px(16.0);
            let x = |lane: usize| bounds.origin.x + px((lane as f32 + 0.5) * LANE * scale + 4.0 * scale);
            let (top, middle, bottom) = (bounds.origin.y, bounds.origin.y + bounds.size.height / 2.0, bounds.origin.y + bounds.size.height);
            let mut line = |from: (gpui::Pixels, gpui::Pixels), to: (gpui::Pixels, gpui::Pixels), lane: usize| {
                let mut path = PathBuilder::stroke(px(2.0 * scale));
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
            let tint = lane_tint(column);
            let mut round = |radius: f32, fill: Hsla, edge: f32| {
                let radius = px(radius * scale);
                let bounds = gpui::Bounds::new(point(x(column) - radius, middle - radius), gpui::size(radius * 2.0, radius * 2.0));
                window.paint_quad(gpui::quad(bounds, radius, fill, px(edge * scale), tint, gpui::BorderStyle::Solid));
            };
            if is_merge {
                round(5.0, gpui::white().opacity(0.9), 2.0);
            } else {
                round(4.5, tint, 0.0);
            }
            if is_head {
                round(7.5, gpui::transparent_black(), 1.5);
            }
        },
    )
    .w(pt(count.max(1) as f32 * LANE + 8.0))
    .h_full()
    .flex_none()
}

/// A ref's glyph, its colour, and what it is in words.
fn ref_kind(palette: &Palette, kind: RefKind) -> (&'static str, Hsla, &'static str) {
    match kind {
        RefKind::Local => ("branch", palette.blue(), "Branch"),
        RefKind::Remote => ("cloud", palette.teal(), "Remote branch"),
        RefKind::Tag => ("bookmark", palette.orange(), "Tag"),
        RefKind::Head => ("location", palette.green(), "Checked out, on no branch"),
    }
}

fn ref_chip(palette: &Palette, one: &Ref) -> gpui::Stateful<Div> {
    let (glyph, tint, kind) = ref_kind(palette, one.kind);
    let help = format!("{kind}: {}{}", one.name, if one.is_head { " (checked out)" } else { "" });
    div()
        .id(SharedString::from(format!("ref-{kind}-{}", one.name)))
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(4.0))
        .max_w(pt(170.0))
        .px(pt(6.0))
        .py(pt(1.0))
        .rounded_full()
        .bg(tint.opacity(if one.is_head { 0.28 } else { 0.16 }))
        .border_1()
        .border_color(if one.is_head { tint.opacity(0.8) } else { gpui::transparent_black() })
        .text_size(pt(10.5))
        .font_weight(if one.is_head { FontWeight::BOLD } else { FontWeight::SEMIBOLD })
        .text_color(tint)
        .child(icon(glyph).flex_none().size(pt(11.0)).text_color(tint))
        .child(div().min_w_0().truncate().child(one.name.clone()))
        .tip(palette, help)
}

fn file_name(path: &str) -> (&str, &str) {
    path.rsplit_once('/').map_or((path, ""), |(folder, name)| (name, folder))
}

/// The line under the page's name: how much was read, and of what.
pub fn graph_line(history: &CommitHistory) -> String {
    let count = history.commits.len();
    let count = format!(
        "{count}{} commit{}",
        if history.may_have_more { "+" } else { "" },
        if count == 1 && !history.may_have_more { "" } else { "s" }
    );
    let branch = history.commits.iter().flat_map(|commit| &commit.refs).find(|one| one.is_head).map(|one| one.name.as_str());
    match (history.scope, branch, &history.base) {
        (Scope::All, ..) => format!("{count} · every branch"),
        (Scope::Branch, Some(branch), Some(base)) => format!("{count} · {branch} against {base}"),
        (Scope::Branch, Some(branch), None) => format!("{count} · {branch}"),
        (Scope::Branch, None, _) => count,
    }
}

/// Under this the page is too narrow for the commits and a commit side by side: the commit
/// goes under the list instead.
pub const WIDE: f32 = 720.0;
/// Under this the head's switch keeps to glyphs.
const TIGHT: f32 = 520.0;

/// The graph's page for one worktree.
pub fn page(
    shell: &Shell,
    path: &str,
    worktrees: &[baboon_core::models::Worktree],
    width: f32,
    height: f32,
    cx: &mut Context<Shell>,
) -> AnyElement {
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
    let said = graph.history.as_ref().filter(|history| history.error.is_none()).map(|history| SharedString::from(graph_line(history)));
    let head = crate::controls::page_head(palette)
        .overflow_hidden()
        .children(crate::workbench::whose(shell, worktrees, path, cx))
        .child(icon("graph").flex_none().size(pt(16.0)).text_color(palette.purple()))
        .child(crate::controls::head_titles(palette, "Commit Graph", said).flex_1());
    let mut scopes = crate::controls::segmented_well(palette);
    for (scope, id, glyph) in [(Scope::Branch, "graph-scope-branch", "branch"), (Scope::All, "graph-scope-all", "graph")] {
        let at = path.to_string();
        scopes =
            scopes
                .child(choice(palette, id, scope.title(), glyph, graph.scope == scope, width < TIGHT).on_click(
                    cx.listener(move |this, _, window, cx| this.run(Act::SetGraphScope { path: at.clone(), scope }, window, cx)),
                ));
    }
    let head = head.child(scopes);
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
    // Wide enough, the commits keep a column whose width drags and the commit picked stands
    // beside them; narrower, the list keeps the upper part and the commit takes the rest.
    let wide = width >= WIDE;
    let list_width = shell.split_width(crate::splits::Split::Graph, width);
    // A short row keeps what was done and when; who and which are in its tooltip.
    let room = if wide { list_width } else { width };
    let (names, hashes) = (room >= 400.0, room >= 340.0);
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
                    div()
                        .id(SharedString::from(format!("commit-{}", commit.hash)))
                        .flex()
                        .items_center()
                        .gap(pt(7.0))
                        .w_full()
                        .h(pt(ROW))
                        .pr(pt(12.0))
                        .rounded(pt(6.0))
                        .cursor_pointer()
                        .when(picked, |this| this.bg(crate::controls::selection(&palette)))
                        .when(!picked, |this| this.hover(|style| style.bg(palette.primary(0.06))))
                        .child(lanes(row, widest, is_head))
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
                        .children(names.then(|| {
                            div()
                                .flex_none()
                                .max_w(pt(130.0))
                                .truncate()
                                .text_size(pt(12.0))
                                .text_color(palette.secondary())
                                .child(commit.author.clone())
                        }))
                        .child(
                            div()
                                .flex_none()
                                .w(pt(56.0))
                                .text_right()
                                .text_size(pt(11.5))
                                .text_color(palette.secondary())
                                .child(since(now, commit.date)),
                        )
                        .children(hashes.then(|| {
                            div()
                                .flex_none()
                                .font_family(crate::terminal::FONT)
                                .text_size(pt(11.0))
                                .text_color(palette.secondary())
                                .child(commit.short())
                        }))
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
    let files_width = (width * 0.45).min(270.0);
    let upper = ((height - crate::controls::HEAD) * 0.42).max(120.0);
    let diff_width = if wide { width - list_width - 1.0 } else { width - files_width };
    let side_by_side = graph.side_by_side.unwrap_or(diff_width >= 760.0);
    let mut facts = vec![commit.author.clone(), format!("{} ({})", since(now, commit.date), full_date(commit.date))];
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
                .child(div().flex_none().font_family(crate::terminal::FONT).text_color(palette.accent).child(commit.short()))
                .child({
                    let hash = commit.hash.clone();
                    crate::controls::icon_button(palette, "commit-copy-hash", "copy", 13.0)
                        .tip(palette, "Copy the full hash")
                        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::CopyText(hash.clone()), window, cx)))
                })
                .child(div().min_w_0().truncate().child(facts.join(" · "))),
        )
        .when(!commit.refs.is_empty(), |this| {
            this.child(div().flex().flex_wrap().gap(pt(5.0)).pt(pt(2.0)).children(commit.refs.iter().map(|one| ref_chip(palette, one))))
        });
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
                        .h(pt(26.0))
                        .px(pt(8.0))
                        .rounded(pt(7.0))
                        .cursor_pointer()
                        .when(picked, |this| this.bg(crate::controls::selection(palette)))
                        .when(!picked, |this| this.hover(|style| style.bg(palette.primary(0.07))))
                        .child(status_tag(palette, file.status))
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
        .h(pt(40.0))
        .px(pt(14.0))
        .child(div().flex_none().text_size(pt(11.0)).font_weight(FontWeight::SEMIBOLD).text_color(palette.secondary()).child("FILES"))
        .child(div().flex_1().text_size(pt(11.0)).text_color(palette.secondary()).child(match &graph.files {
            Some(_) => count.to_string(),
            None => "…".to_string(),
        }));
    let mut views = crate::controls::segmented_well(palette);
    for (wanted, id, title, glyph) in
        [(false, "graph-view-unified", "Inline", "list-indent"), (true, "graph-view-split", "Side by Side", "split-right")]
    {
        let at = path.to_string();
        views = views.child(choice(palette, id, title, glyph, side_by_side == wanted, width < TIGHT).on_click(cx.listener(
            move |this, _, window, cx| this.run(Act::SetGraphSideBySide { path: at.clone(), side_by_side: wanted }, window, cx),
        )));
    }
    files_head = files_head.child(views);
    if wide {
        // The file whose diff shows, named over it.
        let named = graph.picked.as_ref().map(|file| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(8.0))
                .w_full()
                .h(pt(34.0))
                .px(pt(14.0))
                .overflow_hidden()
                .border_y_1()
                .border_color(palette.primary(0.1))
                .child(status_tag(palette, file.status))
                .child(path_line(palette, &file.path))
                .children(file.previous_path.as_ref().map(|from| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(pt(11.5))
                        .font_family(crate::terminal::FONT)
                        .text_color(palette.secondary())
                        .child(format!("← {from}"))
                }))
                .child(div().flex_1())
                .children(graph.shown.as_ref().map(|shown| line_counts(palette, shown.added, shown.removed)))
        });
        let listed = (count.max(1) as f32 * 26.0 + 10.0).min(240.0);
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
                .child(div().flex_none().w(pt(files_width)).h_full().border_r_1().border_color(palette.primary(0.1)).child(files))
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
    fn a_row_says_ago_only_of_a_time_that_has_passed() {
        assert_eq!(since(1_000, 990), "now");
        assert_eq!(since(1_800_000_000, 1_800_000_000 - 7 * 3_600), "7h ago");
        assert_eq!(full_date(1_790_563_312), "2026-09-28 02:41 UTC");
    }

    #[test]
    fn the_line_under_the_graph_names_the_branch_and_what_it_left() {
        let head = Ref { name: "acme-7".into(), kind: RefKind::Local, is_head: true };
        let commit = history::Commit {
            hash: "a1".into(),
            parents: Vec::new(),
            author: "Ada".into(),
            date: 0,
            refs: vec![head],
            subject: "First".into(),
        };
        let mut read = CommitHistory {
            scope: Scope::Branch,
            commits: vec![commit],
            rows: Vec::new(),
            head: None,
            base: Some("origin/main".into()),
            may_have_more: false,
            error: None,
        };
        assert_eq!(graph_line(&read), "1 commit · acme-7 against origin/main");
        read.commits[0].refs.clear();
        assert_eq!(graph_line(&read), "1 commit");
        read.scope = Scope::All;
        read.may_have_more = true;
        assert_eq!(graph_line(&read), "1+ commits · every branch");
    }

    #[test]
    fn each_kind_of_ref_has_its_own_glyph_and_colour() {
        let palette = Palette::standard();
        let kinds = [RefKind::Local, RefKind::Remote, RefKind::Tag, RefKind::Head].map(|kind| ref_kind(&palette, kind));
        for (index, one) in kinds.iter().enumerate() {
            assert!(kinds[index + 1..].iter().all(|other| other.0 != one.0 && other.1 != one.1), "{}", one.2);
        }
    }

    #[test]
    fn a_path_splits_into_its_name_and_its_folder() {
        assert_eq!(file_name("src/session/refresh.rs"), ("refresh.rs", "src/session"));
        assert_eq!(file_name("README.md"), ("README.md", ""));
    }
}

//! The strip under the top bar: **All** (the main pages), then a tab per pod or worktree
//! opened in the Workbench, from any project. It is drawn as a tab bar: a shallow well with a
//! rule along its foot, the tab showing cut out of it with the accent along its top.

use crate::columns::DraggedTab;
use crate::icons::icon;
use crate::menu::MenuItem;
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::panes::Target;
use gpui::{div, prelude::*, px, Context, Div, FontWeight, MouseButton, SharedString};

pub const HEIGHT: f32 = 38.0;
/// The well left above the tabs' shoulders.
const SHOULDER: f32 = 6.0;
const RADIUS: f32 = 8.0;

pub fn strip(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let well = palette.primary(if palette.dark { 0.05 } else { 0.045 });
    let rule = palette.primary(0.12);
    let active = shell.selection.workbench.clone();

    let tab =
        |id: SharedString, glyph: &'static str, title: String, selected: bool, dashed: bool, separator: bool, tickets: Option<String>| {
            let lit = SharedString::from(format!("{id}-lit"));
            let ink = if selected { palette.text() } else { palette.secondary() };
            let mark = if id == "tab-all" { ink } else { palette.accent };
            div()
                .id(id)
                .group(lit.clone())
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(7.0))
                .h_full()
                .pt(pt(SHOULDER))
                .pl(pt(12.0))
                .pr(pt(8.0))
                .text_size(pt(12.5))
                .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                .text_color(ink)
                .cursor_pointer()
                .map(|this| {
                    let shape = div().absolute().top(pt(SHOULDER)).left_0().right_0().bottom_0().rounded_t(pt(RADIUS));
                    if selected {
                        // Cut out of the well: no ground of its own, a hairline round its shoulders,
                        // the accent along its top, and the rule stops at its sides.
                        this.child(div().absolute().top_0().left_0().right_0().h(pt(SHOULDER)).bg(well)).child(
                            shape
                                .overflow_hidden()
                                .border_t_1()
                                .border_l_1()
                                .border_r_1()
                                .when(dashed, |this| this.border_dashed())
                                .border_color(if dashed { palette.accent.opacity(0.7) } else { rule })
                                .child(div().absolute().top_0().left_0().right_0().h(px(2.0)).bg(palette.accent)),
                        )
                    } else {
                        // Part of the well, standing on its rule, lifted a little under the pointer.
                        this.bg(well)
                            .child(div().absolute().left_0().right_0().bottom_0().h(px(1.0)).bg(rule))
                            .child(
                                shape
                                    .when(dashed, |this| {
                                        this.border_t_1()
                                            .border_l_1()
                                            .border_r_1()
                                            .border_dashed()
                                            .border_color(palette.accent.opacity(0.45))
                                    })
                                    .group_hover(lit, |style| style.bg(palette.primary(0.06))),
                            )
                            .when(separator, |this| {
                                this.child(div().absolute().right_0().top(pt(SHOULDER + 8.0)).bottom(pt(9.0)).w(px(1.0)).bg(rule))
                            })
                    }
                })
                .child(icon(glyph).flex_none().size(pt(12.0)).text_color(mark))
                // The ticket first: a long name is cut at its end, and the ticket says which it is.
                .children(tickets.map(|tickets| {
                    div().flex_none().font_family(crate::terminal::FONT).text_size(pt(11.0)).text_color(palette.accent).child(tickets)
                }))
                .child(div().truncate().max_w(pt(200.0)).child(title))
        };

    let mut row =
        div().flex().flex_none().w_full().h(pt(HEIGHT)).child(div().w(pt(12.0)).h_full().bg(well).border_b_1().border_color(rule));
    // Everything waiting, wherever it is: the one number to glance at.
    let waiting = shell.snapshot.attention.len();
    row = row.child(
        tab(
            "tab-all".into(),
            "grid",
            "All".into(),
            active.is_none(),
            false,
            separated(None, shell.selection.open.first(), active.as_ref()),
            None,
        )
        .pr(pt(12.0))
        .children((waiting > 0).then(|| attention_badge(palette, waiting)))
        .on_click(cx.listener(|this, _, window, cx| this.run(Act::ShowAll, window, cx))),
    );
    let count = shell.selection.open.len();
    // A drag along the strip, while one is under way: the tabs are drawn where it puts them.
    let riding = shell.strip_drag.as_ref().filter(|_| cx.has_active_drag());
    shell.strip_riding.set(riding.is_some());
    let label = std::rc::Rc::new(crate::pane_drag::label_unless(palette, shell.strip_riding.clone()));
    let mut tabs = div().relative().flex().flex_none().h_full();
    // The room the others have made, drawn as a tab's ground, where the dragged one lands.
    if let Some(drag) = riding {
        let (at, width) = drag.gap();
        tabs = tabs.child(div().absolute().top_0().left(px(at)).w(px(width)).h_full().bg(well).border_b_1().border_color(rule));
    }
    for (index, target) in shell.selection.open.iter().enumerate() {
        let selected = active.as_ref() == Some(target);
        let (glyph, dashed) = match target {
            Target::Pod { .. } => ("grid", false),
            Target::Worktree { path } if shell.snapshot.worktrees.get(path).is_some_and(|worktree| worktree.is_main) => ("home", true),
            Target::Worktree { .. } => ("branch", true),
            Target::Space { .. } => ("cave", false),
        };
        let (select, close, middle, side) = (target.clone(), target.clone(), target.clone(), target.clone());
        let title = shell.tab_title(target);
        // A tab not in front says so when an agent in it wants the user.
        let marked = !selected
            && !shell.snapshot.attention.is_empty()
            && shell.wants_attention(crate::workbench::worktrees(&shell.snapshot, target).iter().map(|worktree| &worktree.path));
        let dragged = DraggedTab { target: target.clone(), title: title.clone(), glyph };
        let make = label.clone();
        // No separator while a tab is dragged: none of them is in its place.
        let separator = riding.is_none() && separated(Some(target), shell.selection.open.get(index + 1), active.as_ref());
        let says = Says::of(shell, target);
        let element = tab(SharedString::from(format!("tab-{index}")), glyph, title, selected, dashed, separator, says.tickets)
            .children(says.main.then(|| {
                div()
                    .flex_none()
                    .px(pt(5.0))
                    .py(pt(1.0))
                    .rounded_full()
                    .bg(palette.primary(0.08))
                    .text_size(pt(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.secondary())
                    .child("main")
            }))
            .children(says.project.map(|project| {
                div().flex_none().text_size(pt(11.0)).font_weight(FontWeight::NORMAL).text_color(palette.tertiary()).child(project)
            }))
            // One mark for the agents: working or waiting. One that has finished unseen lights
            // the whole tab instead, never two marks for one fact.
            .children(says.agents.filter(|_| !marked).map(|working| crate::motion::agent_dot(shell, working, 6.0)))
            .when(marked, |this| crate::motion::tab_halo(this, shell, SHOULDER, RADIUS))
            .when_some(riding.filter(|drag| drag.from != index).map(|drag| drag.offset(index)), |this, offset| this.left(px(offset)))
            .on_drag(dragged, move |dragged: &DraggedTab, _, _, cx| make(&dragged.title, dragged.glyph, cx))
            // Where a drag is measured from.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, _| {
                    this.strip_press = Some(event.position.x);
                    this.strip_drag = None;
                }),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.run(Act::SelectTab(select.clone()), window, cx)))
            // A middle click closes a tab, as in a browser.
            .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, window, cx| this.run(Act::CloseTab(middle.clone()), window, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    let items = menu(this, &side);
                    this.open_menu(window.mouse_position(), items, cx);
                }),
            )
            .tip(palette, help(shell, target, marked))
            .child(
                div()
                    .id(SharedString::from(format!("tab-close-{index}")))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(pt(18.0))
                    .rounded(pt(4.0))
                    // Its place is kept whether it shows or not, so no tab moves for it.
                    .when(!selected, |this| {
                        this.opacity(0.0).group_hover(SharedString::from(format!("tab-{index}-lit")), |style| style.opacity(1.0))
                    })
                    .hover(|style| style.bg(palette.primary(0.14)))
                    .child(icon("x").size(pt(9.0)).text_color(palette.secondary()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.run(Act::CloseTab(close.clone()), window, cx)
                    })),
            );
        // The dragged tab floats over the others it passes, on a ground of its own: a tab's own
        // is see-through (the one showing has none, being cut out of the well).
        tabs = match riding.filter(|drag| drag.from == index) {
            Some(drag) => tabs.child(gpui::deferred(
                div()
                    .relative()
                    .flex()
                    .flex_none()
                    .h_full()
                    .left(px(drag.translation))
                    .rounded_t(pt(7.0))
                    .bg(palette.background.first().copied().unwrap_or(gpui::black()))
                    .shadow_md()
                    .child(element),
            )),
            None => tabs.child(element),
        };
    }
    let frames = shell.strip_frames.clone();
    let tabs = tabs.on_children_prepainted(move |bounds, _, _| {
        // The ground of the gap, when there is one, is the first child and not a tab.
        let skip = bounds.len().saturating_sub(count);
        *frames.borrow_mut() = bounds[skip..].to_vec();
    });
    row = row.child(tabs);
    // The well runs on to the window's edge, so the rule along its foot is never cut short.
    let row = row.child(div().id("tab-strip-end").flex_1().h_full().bg(well).border_b_1().border_color(rule));
    // A tab dragged along the strip rides the pointer; dragged off it, down into the window,
    // the tabs settle back and the window's columns take the drag.
    row.on_drag_move::<DraggedTab>(cx.listener(move |this, event: &gpui::DragMoveEvent<DraggedTab>, _, cx| {
        let at = event.event.position;
        let on_strip = at.y >= event.bounds.top() && at.y < event.bounds.bottom();
        if !on_strip {
            if this.strip_drag.take().is_some() {
                cx.notify();
            }
            return;
        }
        let target = event.drag(cx).target.clone();
        if this.strip_drag.as_ref().is_none_or(|drag| drag.target != target) {
            let Some(from) = this.selection.open.iter().position(|open| *open == target) else { return };
            let frames: Vec<(f32, f32)> = this.strip_frames.borrow().iter().map(|b| (f32::from(b.left()), f32::from(b.right()))).collect();
            // A press not seen (it began elsewhere): measured from the tab's middle.
            if this.strip_press.is_none() {
                this.strip_press = frames.get(from).map(|(l, r)| px((l + r) / 2.0));
            }
            this.strip_drag = StripDrag::new(target, from, frames);
        }
        let press = this.strip_press.unwrap_or(at.x);
        if let Some(drag) = this.strip_drag.as_mut() {
            let before = drag.translation;
            drag.move_by(f32::from(at.x - press));
            if drag.translation != before || this.column_drop.is_some() {
                this.column_drop = None;
                cx.notify();
            }
        }
    }))
    .on_drop(cx.listener(|this, dragged: &DraggedTab, window, cx| {
        if let Some(drag) = this.strip_drag.take().filter(|drag| drag.target == dragged.target) {
            let slot = drag.slot();
            this.run(Act::Column(crate::columns::ColumnAct::MoveTab { target: drag.target, slot }), window, cx);
        }
        cx.notify();
    }))
}

/// Whether a line parts two neighbours: only two that are both at rest. The tab showing has
/// edges of its own. `None` on the left is All, which is showing when no tab is.
fn separated(left: Option<&Target>, right: Option<&Target>, showing: Option<&Target>) -> bool {
    right.is_some() && left != showing && right != showing
}

/// The project a tab belongs to: a pod's own, or the one whose folder a worktree is in.
fn project_of(shell: &Shell, target: &Target) -> Option<String> {
    let projects = &shell.snapshot.projects;
    match target {
        Target::Pod { project_id, .. } => projects.iter().find(|project| project.id == *project_id),
        Target::Worktree { path } => projects.iter().find(|project| std::path::Path::new(path).starts_with(project.root())),
        Target::Space { .. } => None,
    }
    .map(|project| project.name.clone())
}

/// What a tab says after its name.
#[derive(Debug, Default, PartialEq)]
pub struct Says {
    /// The pod's ticket, and how many more it has.
    pub tickets: Option<String>,
    /// A main checkout.
    pub main: bool,
    /// Its project, once there is more than one to tell apart.
    pub project: Option<String>,
    /// Whether an agent in it works (true) or only waits (false); none when none runs.
    pub agents: Option<bool>,
}

impl Says {
    pub fn of(shell: &Shell, target: &Target) -> Says {
        let snapshot = &shell.snapshot;
        let worktrees = crate::workbench::worktrees(snapshot, target);
        let live = snapshot.live_summary(worktrees.iter().map(|worktree| worktree.path.as_str()));
        let tickets = match target {
            Target::Pod { project_id, slug } => shell.pod(*project_id, slug).and_then(|pod| match pod.issues() {
                [] => None,
                [only] => Some(only.identifier.clone()),
                [first, rest @ ..] => Some(format!("{} +{}", first.identifier, rest.len())),
            }),
            _ => None,
        };
        Says {
            tickets,
            main: matches!(target, Target::Worktree { .. }) && worktrees.first().is_some_and(|worktree| worktree.is_main),
            project: project_of(shell, target).filter(|_| snapshot.projects.len() > 1),
            agents: (live.agents() > 0).then_some(live.working_agents > 0),
        }
    }
}

/// A tab's right-click: beside, its column, closing — this one, the others, all — where it is
/// listed among the main pages, and its folders in the Finder.
pub fn menu(shell: &Shell, target: &Target) -> Vec<MenuItem> {
    use baboon_core::window::{ColumnContent, MainView};
    let content = ColumnContent::Workbench(target.clone());
    let selection = &shell.selection;
    let mut items = vec![MenuItem::action("Open to the Side", Act::Column(crate::columns::ColumnAct::OpenToSide(content.clone())))
        .enabled(selection.can_open_to_side(&content))];
    if selection.is_split() {
        if let Some(column) = selection.columns.iter().find(|column| selection.content_of(column) == content) {
            items.push(MenuItem::action("Close Its Column", Act::Column(crate::columns::ColumnAct::Close(column.id))));
        }
    }
    items.extend([
        MenuItem::Separator,
        MenuItem::action("Close Tab", Act::CloseTab(target.clone())),
        MenuItem::action("Close Other Tabs", Act::CloseOtherTabs(target.clone())).enabled(selection.open.len() > 1),
        MenuItem::action("Close All Tabs", Act::CloseAllTabs),
        MenuItem::Separator,
    ]);
    items.push(match target {
        Target::Space { .. } => {
            MenuItem::action("Show in Grotto", Act::Grotto(crate::grotto::GrottoAct::Show(baboon_core::spaces::Section::Spaces)))
        }
        Target::Pod { .. } => MenuItem::action("Show in Pods", Act::ShowMainView(MainView::Pods)),
        Target::Worktree { .. } => MenuItem::action("Show in Repositories", Act::ShowMainView(MainView::Repos)),
    });
    // The folders the tab stands for: one for a repository, one per repository for a pod. A
    // tab that has lost its folders offers nothing to reveal.
    let paths: Vec<String> = crate::workbench::worktrees(&shell.snapshot, target).iter().map(|worktree| worktree.path.clone()).collect();
    if !paths.is_empty() {
        let noun = if matches!(target, Target::Space { .. }) { "Folders" } else { "Worktrees" };
        let title = if paths.len() == 1 { "Reveal in Finder".to_string() } else { format!("Reveal {} {noun} in Finder", paths.len()) };
        items.extend([MenuItem::Separator, MenuItem::action(title, Act::Pod(crate::pod_menu::PodAct::Reveal(paths)))]);
    }
    items
}

/// Nothing on a tab is decoration, and none of it is obvious: the tooltip says what the tab
/// is, whose it is, and what its marks mean.
pub fn help(shell: &Shell, target: &Target, attention: bool) -> String {
    let snapshot = &shell.snapshot;
    let worktrees = crate::workbench::worktrees(snapshot, target);
    let mut line = shell.tab_title(target);
    match target {
        Target::Pod { project_id, slug } => {
            let issues: Vec<String> = shell
                .pod(*project_id, slug)
                .map(|pod| pod.issues().iter().map(|issue| issue.identifier.clone()).collect())
                .unwrap_or_default();
            if !issues.is_empty() {
                line = format!("{} — {line}", issues.join(", "));
            }
        }
        Target::Worktree { .. } => {
            if let Some(worktree) = worktrees.first() {
                line = if worktree.is_main {
                    format!("{} — the main checkout, not a pod", worktree.repo_name)
                } else {
                    format!("{} — a worktree outside any pod", worktree.folder_name())
                };
            }
        }
        Target::Space { .. } => {}
    }
    if let Some(project) = project_of(shell, target) {
        line = format!("{line} · {project}");
    }
    let mut lines = vec![line];
    match target {
        Target::Pod { .. } if !worktrees.is_empty() => {
            let repos: Vec<&str> = worktrees.iter().map(|worktree| worktree.repo_name.as_str()).collect();
            lines.push(format!("{}{}", if repos.len() == 1 { "Repository: " } else { "Repositories: " }, repos.join(", ")));
        }
        Target::Space { .. } => {
            let folders: Vec<String> = worktrees.iter().map(|worktree| worktree.folder_name()).collect();
            lines.push(format!("A space of your own (the Grotto): {}", folders.join(", ")));
        }
        _ => {}
    }
    let live = snapshot.live_summary(worktrees.iter().map(|worktree| worktree.path.as_str()));
    if attention {
        lines.push("The lit outline: an agent here has finished and you have not opened it yet.".into());
    }
    if !attention && live.agents() > 0 {
        lines.push(if live.working_agents > 0 {
            "The green dot: an agent here is working.".into()
        } else {
            "The orange dot: an agent here is waiting for you.".into()
        });
    }
    if let Some(live) = live.summary() {
        lines.push(live);
    }
    lines.join("\n")
}

/// A tab dragged along the strip, as in a browser: it rides the pointer, the tabs it passes
/// ease aside to make room where it will land, and the move is made on release. The frames are
/// the ones the tabs stood in when the drag began; what is drawn shifted is measured from them.
#[derive(Clone, Debug, PartialEq)]
pub struct StripDrag {
    pub target: Target,
    /// Where it was in the strip.
    pub from: usize,
    /// Every tab's left and right edge when the drag began, in the strip's order.
    pub frames: Vec<(f32, f32)>,
    /// How far it has been dragged, kept within the tabs.
    pub translation: f32,
}

impl StripDrag {
    pub fn new(target: Target, from: usize, frames: Vec<(f32, f32)>) -> Option<StripDrag> {
        (from < frames.len()).then_some(StripDrag { target, from, frames, translation: 0.0 })
    }

    fn start(&self) -> (f32, f32) {
        self.frames[self.from]
    }

    pub fn width(&self) -> f32 {
        let (left, right) = self.start();
        right - left
    }

    /// Dragged `dx` from where it was pressed: never past the first tab's left edge or the last
    /// one's right.
    pub fn move_by(&mut self, dx: f32) {
        let (left, right) = self.start();
        let first = self.frames.iter().map(|frame| frame.0).fold(f32::INFINITY, f32::min);
        let last = self.frames.iter().map(|frame| frame.1).fold(f32::NEG_INFINITY, f32::max);
        self.translation = dx.max(first - left).min(last - right);
    }

    /// Its index among the other tabs where it would land. It changes places with a tab as soon
    /// as its edge going that way passes that tab's middle, as in a browser: waiting for the
    /// middles to cross would take a whole tab's width of dragging.
    pub fn destination(&self) -> usize {
        let (left, right) = self.start();
        let (left, right) = (left + self.translation, right + self.translation);
        self.frames
            .iter()
            .enumerate()
            .filter(|(index, (l, r))| {
                let middle = (l + r) / 2.0;
                match index.cmp(&self.from) {
                    std::cmp::Ordering::Less => middle <= left,
                    std::cmp::Ordering::Greater => middle < right,
                    std::cmp::Ordering::Equal => false,
                }
            })
            .count()
    }

    /// The slot of the strip to let it go at (the count of tabs before the gap, itself
    /// included when it lands after where it was), as `ColumnAct::MoveTab` takes it.
    pub fn slot(&self) -> usize {
        let to = self.destination();
        if to > self.from {
            to + 1
        } else {
            to
        }
    }

    /// How far a tab is drawn from its place: the dragged one by the drag, one it has passed by
    /// the dragged one's width, back the way it came.
    pub fn offset(&self, index: usize) -> f32 {
        if index == self.from {
            return self.translation;
        }
        let to = self.destination();
        let among = if index > self.from { index - 1 } else { index };
        if index > self.from && among < to {
            -self.width()
        } else if index < self.from && among >= to {
            self.width()
        } else {
            0.0
        }
    }

    /// The room the others have made, from the first tab's left edge: where it lands.
    pub fn gap(&self) -> (f32, f32) {
        let to = self.destination();
        let before: f32 = self.frames.iter().enumerate().filter(|(index, _)| *index != self.from).take(to).map(|(_, (l, r))| r - l).sum();
        (before, self.width())
    }
}

/// How many agents are waiting, on the accent: on the All tab, where there is no one row to
/// pulse.
pub fn attention_badge(palette: &Palette, count: usize) -> gpui::Stateful<Div> {
    use crate::page_type::PageType;
    use crate::tip::Tipped;
    div()
        .id("attention-count")
        .flex_none()
        .px(pt(5.0))
        .py(pt(1.0))
        .rounded_full()
        .bg(palette.accent)
        .text_color(palette.on_accent())
        .text_size(pt(10.0))
        .font_weight(gpui::FontWeight::BOLD)
        .tabular()
        .child(count.to_string())
        .tip(palette, if count == 1 { "One agent is waiting for you".to_string() } else { format!("{count} agents are waiting for you") })
}

#[cfg(test)]
mod drag_tests {
    use super::*;

    #[test]
    fn a_line_parts_two_tabs_at_rest_and_none_touches_the_one_showing() {
        let tab = |path: &str| Target::Worktree { path: path.into() };
        let (a, b, c) = (tab("/a"), tab("/b"), tab("/c"));
        assert!(separated(Some(&a), Some(&b), Some(&c)));
        assert!(separated(None, Some(&a), Some(&c)), "All is at rest while a tab shows");
        assert!(!separated(None, Some(&a), None), "All is showing");
        assert!(!separated(Some(&a), Some(&b), Some(&a)) && !separated(Some(&a), Some(&b), Some(&b)));
        assert!(!separated(Some(&c), None, Some(&a)), "nothing to part the last tab from");
    }

    fn drag(from: usize) -> StripDrag {
        // Three tabs, 100, 120 and 80 wide, from x = 10.
        StripDrag::new(Target::Worktree { path: "/w".into() }, from, vec![(10.0, 110.0), (110.0, 230.0), (230.0, 310.0)]).unwrap()
    }

    #[test]
    fn a_tab_takes_a_place_once_its_leading_edge_passes_the_middle() {
        let mut third = drag(2);
        // Its left edge at 230; the second tab's middle is 170.
        third.move_by(-60.0);
        assert_eq!((third.destination(), third.slot()), (2, 2), "on the middle, not past it: it stays");
        third.move_by(-61.0);
        assert_eq!((third.destination(), third.slot()), (1, 1), "past it: one place to the left");
        assert_eq!(third.offset(1), 80.0, "the tab it passed makes room, its own width over");
        assert_eq!((third.offset(0), third.offset(2)), (0.0, -61.0));
        assert_eq!(third.gap(), (100.0, 80.0), "the room is after the first tab");

        let mut first = drag(0);
        first.move_by(61.0);
        assert_eq!(first.destination(), 1, "its right edge, 171, passed the second's middle");
        assert_eq!(first.slot(), 2, "let go, it lands after the second tab");
        assert_eq!(first.offset(1), -100.0);
        assert_eq!(first.gap(), (120.0, 100.0));
    }

    #[test]
    fn a_drag_is_kept_within_the_tabs() {
        let mut first = drag(0);
        first.move_by(-500.0);
        assert_eq!(first.translation, 0.0);
        first.move_by(500.0);
        assert_eq!(first.translation, 200.0, "its right edge at the last tab's");
        assert_eq!((first.destination(), first.slot()), (2, 3));
        assert!(StripDrag::new(Target::Worktree { path: "/w".into() }, 3, vec![]).is_none());
    }
}

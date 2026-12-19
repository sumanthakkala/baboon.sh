//! The top bar. Three groups, left to right: the project on the left, the page switcher in the
//! middle, and on the right the things that act on what you are looking at: filter, zoom,
//! theme, palette, Settings.

use crate::controls::{icon_button, segment, segmented_well, Segment};
use crate::icons::icon;
use crate::menu::MenuItem;
use crate::shell::{Act, Shell};
use crate::theme::pt;
use crate::tip::Tipped;
use baboon_core::window::{self as selection, MainView};
use gpui::{div, prelude::*, px, Context, Div, FontWeight, MouseButton, SharedString, Window};

/// The bar's height in points at actual size.
pub const HEIGHT: f32 = 44.0;
/// The room the window's own close, minimize and zoom buttons take, which the zoom does not scale.
pub const TRAFFIC_LIGHTS: f32 = 78.0;
/// Room kept in hand when fitting the bar: folding early is fine, overlapping is not.
const SLACK: f32 = 24.0;

pub fn glyph(view: MainView) -> &'static str {
    match view {
        MainView::Pods => "grid",
        MainView::Repos => "box",
        MainView::GitOps => "pull-request",
        MainView::SiliconBurn => "flame",
        MainView::PulseDeck => "pulse",
        MainView::Grotto => "cave",
        MainView::DockedApps => "dock",
    }
}

pub fn bar(shell: &Shell, window: &mut Window, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let zoom = shell.snapshot.zoom;
    let width = f32::from(window.viewport_size().width) / zoom as f32;
    // A fit, not a breakpoint: the switcher is centred, so each side has half of what it leaves,
    // and it folds to glyphs when the wider side would not fit beside its titles.
    let titled: f32 = shell.selection.available.iter().map(|view| view.title().len() as f32 * 7.6 + 46.0).sum::<f32>() + 8.0;
    let has_filter = shell.selection.workbench.is_none() && shell.selection.main_view.has_filter();
    // The deck's clocks sit after the project and its readings before the zoom, as many of
    // each as their side has room for; one clock and two readings are worth folding for.
    let now = shell.pulse.now() as i64;
    let faces = crate::pulse::bar_faces(shell);
    let stats = crate::pulse::bar_stats(shell);
    let clock_widths: Vec<f32> = faces.iter().map(|face| crate::pulse::bar_clock_width(face, now)).collect();
    let stat_widths: Vec<f32> = stats.iter().map(|stat| crate::pulse::bar_stat_width(*stat)).collect();
    let strip = |widths: &[f32]| if widths.is_empty() { 0.0 } else { widths.iter().sum::<f32>() + 26.0 };
    // The terminal button is there with a project.
    let terminal = if shell.snapshot.selected().is_some() { 34.0 } else { 0.0 };
    let activity = if shell.operations.list().is_empty() { 0.0 } else { 34.0 };
    let (left, right) = (TRAFFIC_LIGHTS + 250.0, terminal + activity + if has_filter { 430.0 } else { 240.0 });
    let side = (left + strip(&clock_widths[..clock_widths.len().min(1)])).max(right + strip(&stat_widths[..stat_widths.len().min(2)]));
    let folds = titled + 2.0 * side + SLACK > width;
    // Folded and still short of room: the filter becomes its glyph, as the More menu would hold it.
    let glyphs = shell.selection.available.len() as f32 * 36.0 + 8.0;
    let tight = folds && glyphs + 2.0 * (if has_filter { 400.0 } else { 240.0 }) + SLACK > width;
    let showing_page = shell.selection.workbench.is_none();
    let half = (width - if folds { glyphs } else { titled }) / 2.0 - SLACK / 2.0;
    let clocks = if tight { 0 } else { crate::pulse::bar_fit(&clock_widths, half - left - 10.0) };
    let room = half - if tight { 240.0 } else { right - if folds && has_filter { 60.0 } else { 0.0 } } - 26.0;
    let readings = crate::pulse::bar_fit(&stat_widths, room - if stats.len() > 1 { 24.0 } else { 0.0 })
        .max(crate::pulse::bar_fit(&stat_widths, room).min(1));
    let readings = if crate::pulse::bar_fit(&stat_widths, room) == stats.len() { stats.len() } else { readings };

    // The project, with the menu of every project behind it.
    let project_name = shell.snapshot.selected().map(|project| project.name.clone()).unwrap_or_else(|| "Baboon.sh".to_string());
    let project = div()
        .id("project-switcher")
        .tip(palette, "Switch project\nEdit this one, or make a new one")
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(6.0))
        .h(pt(28.0))
        .px(pt(11.0))
        .max_w(pt(240.0))
        .rounded_full()
        .bg(palette.primary(0.06))
        .border_1()
        .border_color(palette.primary(0.1))
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.1)))
        .child(icon("folder").size(pt(13.0)).text_color(palette.accent))
        .child(div().truncate().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).child(project_name))
        .child(icon("chevron-updown").size(pt(10.0)).text_color(palette.secondary()))
        .on_click(cx.listener(|this, _, window, cx| {
            let mut items: Vec<MenuItem> = this
                .snapshot
                .projects
                .iter()
                .map(|project| {
                    MenuItem::checked(
                        project.name.clone(),
                        Some(project.id) == this.snapshot.selected_project,
                        Act::SelectProject(project.id),
                    )
                })
                .collect();
            if !items.is_empty() {
                items.push(MenuItem::Separator);
            }
            if let Some(id) = this.snapshot.selected_project {
                items.push(MenuItem::action("Edit Project…", Act::Project(crate::project_sheet::ProjectAct::Edit(id))));
            }
            items.push(MenuItem::action("New Project…", Act::Project(crate::project_sheet::ProjectAct::New)));
            items.push(MenuItem::Separator);
            items.push(MenuItem::action("Refresh", Act::Refresh));
            this.open_menu(window.mouse_position(), items, cx);
        }));

    // The pages.
    let mut switcher = segmented_well(palette);
    for view in shell.selection.available.iter().copied() {
        let one = Segment {
            id: SharedString::from(format!("view-{}", view.raw())),
            title: view.title().into(),
            icon: Some(glyph(view)),
            selected: showing_page && shell.selection.main_view == view,
        };
        switcher = switcher.child(
            segment(palette, &one, folds, 26.0)
                .tip(palette, if folds { view.title() } else { "" })
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::ShowMainView(view), window, cx)))
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, _, window, cx| {
                        let content = baboon_core::window::ColumnContent::Main(view);
                        if this.selection.can_open_to_side(&content) {
                            let items =
                                vec![MenuItem::action("Open to the Side", Act::Column(crate::columns::ColumnAct::OpenToSide(content)))];
                            this.open_menu(window.mouse_position(), items, cx);
                        }
                    }),
                ),
        );
    }

    // What acts on the page.
    let mut actions = div().flex().flex_none().items_center().gap(pt(6.0));
    if !stats.is_empty() && (readings > 0 || !tight) {
        actions = actions.child(crate::pulse::bar_readings(shell, &stats, readings, cx));
    }
    if has_filter && tight {
        actions = actions.child(
            icon_button(palette, "filter-button", "search", 15.0)
                .tip(palette, "Filter this page\n⌘F")
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::FocusFilter, window, cx))),
        );
    } else if has_filter {
        actions = actions.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(6.0))
                .w(pt(if folds { 120.0 } else { 180.0 }))
                .h(pt(28.0))
                .px(pt(10.0))
                .rounded_full()
                .bg(palette.primary(0.06))
                .border_1()
                .border_color(palette.primary(0.12))
                .child(icon("search").size(pt(12.0)).text_color(palette.secondary()))
                .child(div().flex().flex_1().min_w_0().text_size(pt(12.5)).line_height(pt(18.0)).child(shell.filter.clone()))
                .when(!shell.search.is_empty(), |this| {
                    this.child(
                        div()
                            .id("filter-clear")
                            .flex_none()
                            .cursor_pointer()
                            .child(icon("x").size(pt(9.0)).text_color(palette.secondary()))
                            .on_click(cx.listener(|this, _, window, cx| this.run(Act::ClearFilter, window, cx))),
                    )
                })
                // A press in the field is the field's, not the window's handle.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
        );
    }
    let actual = (zoom - 1.0).abs() < 0.001;
    actions = actions.child(
        div()
            .id("zoom-badge")
            .tip(palette, "Zoom\n⌘+ and ⌘− step it, ⌘0 is actual size")
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(5.0))
            .h(pt(28.0))
            .px(pt(9.0))
            .rounded_full()
            .bg(palette.primary(0.06))
            .border_1()
            .border_color(palette.primary(0.12))
            .cursor_pointer()
            .text_size(pt(12.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if actual { palette.secondary() } else { palette.text() })
            .child(
                icon(if actual {
                    "search"
                } else if zoom > 1.0 {
                    "zoom-in"
                } else {
                    "zoom-out"
                })
                .size(pt(12.5))
                .text_color(if actual { palette.secondary() } else { palette.text() }),
            )
            .child(selection::zoom_percent(zoom))
            .on_click(cx.listener(|this, _, window, cx| {
                let current = this.snapshot.zoom;
                let mut items: Vec<MenuItem> = selection::ZOOM_STEPS
                    .iter()
                    .map(|step| MenuItem::checked(selection::zoom_percent(*step), (step - current).abs() < 0.001, Act::SetZoom(*step)))
                    .collect();
                items.push(MenuItem::Separator);
                items.push(MenuItem::action("Actual Size", Act::SetZoom(1.0)));
                this.open_menu(window.mouse_position(), items, cx);
            })),
    );
    // Activity: there while anything slow is under way or finished and not yet cleared. Never
    // folded: it is how a hidden operation is found again.
    let operations = shell.operations.list();
    if !operations.is_empty() {
        let running = operations.iter().filter(|progress| !progress.is_finished).count();
        let failed = operations.iter().any(|progress| progress.is_finished && (progress.has_failures() || progress.cancel_requested));
        let tint = if running > 0 {
            palette.accent
        } else if failed {
            palette.red()
        } else {
            palette.green()
        };
        let help = if running == 0 {
            format!("Activity: {} finished", operations.len())
        } else {
            format!("Activity: {running} running\nShow their progress, or abort one")
        };
        actions = actions.child(
            div()
                .id("activity-button")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(pt(28.0))
                .rounded_full()
                .cursor_pointer()
                .hover(|style| style.bg(palette.primary(0.1)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(pt(17.0))
                        .rounded_full()
                        .border_2()
                        .border_color(tint)
                        .text_size(pt(9.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(tint)
                        .map(|this| match (running, failed) {
                            (0, true) => this.child("!"),
                            (0, false) => this.child(icon("check").size(pt(9.0)).text_color(tint)),
                            (count, _) => this.child(count.to_string()),
                        }),
                )
                .tip(palette, help)
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::Sheet(crate::sheets::SheetAct::Activity), window, cx))),
        );
    }
    // A terminal at the project's root: the default one, or the chooser the first time.
    if let Some(root) = shell.snapshot.selected().map(|project| project.root_path.clone()).filter(|_| !tight) {
        let menu_root = root.clone();
        actions = actions.child(
            icon_button(palette, "terminal-button", "terminal", 16.0)
                .tip(palette, "Open a terminal at the project root\nRight-click for other terminals")
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::OpenInTerminal(vec![root.clone()]), window, cx)))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, window, cx| {
                        let items = crate::terminal_chooser::menu(this, &menu_root);
                        this.open_menu(window.mouse_position(), items, cx);
                    }),
                ),
        );
    }
    if !tight {
        actions = actions.child(crate::awake_controls::button(shell, "awake-button", 16.0, false, cx));
    }
    actions =
        actions
            .child(
                icon_button(palette, "theme-button", "brush", 16.0)
                    .tip(palette, "Next theme\nEvery theme is in Settings → Appearance")
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::CycleTheme, window, cx))),
            )
            .child(
                icon_button(palette, "palette-button", "command", 16.0)
                    .tip(palette, "Jump to anything\n⌘P")
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::Jump(crate::jump::JumpAct::Toggle), window, cx))),
            )
            .child(
                icon_button(palette, "refresh-button", "refresh", 15.0)
                    .tip(palette, "Refresh\nWorktrees, new repositories, pull requests, windows · ⌘R")
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::Refresh, window, cx))),
            )
            .child(icon_button(palette, "settings-button", "gear", 16.0).tip(palette, "Settings\n⌘,").on_click(
                cx.listener(|this, _, window, cx| this.run(Act::Settings(crate::settings::SettingsAct::Open(None)), window, cx)),
            ));

    div()
        .flex()
        .flex_none()
        .items_center()
        .w_full()
        .h(pt(HEIGHT))
        .pl(px(TRAFFIC_LIGHTS))
        .pr(pt(12.0))
        .gap(pt(10.0))
        // The bar is the window's handle: a press on its empty part moves the window.
        .on_mouse_down(MouseButton::Left, |event, window, _| {
            if event.click_count == 2 {
                window.titlebar_double_click();
            } else {
                window.start_window_move();
            }
        })
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(pt(8.0))
                .child(project)
                .when(clocks > 0, |this| this.child(crate::pulse::bar_clocks(shell, &faces[..clocks], cx))),
        )
        .child(switcher)
        .child(div().flex().flex_1().min_w_0().items_center().justify_end().child(actions))
}

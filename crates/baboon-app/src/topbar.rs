//! The top bar. Three groups, left to right: the project on the left, the page switcher in the
//! middle, and on the right the things that act on what you are looking at: filter, zoom,
//! theme, palette, Settings.

use crate::controls::{bar_hover, icon_button};
use crate::icons::icon;
use crate::menu::MenuItem;
use crate::page_type::PageType;
use crate::shell::{Act, Shell};
use crate::theme::pt;
use crate::tip::Tipped;
use baboon_core::toolbar::{Density, Inventory, Layout, TAB_GAP};
use baboon_core::window::{self as selection, MainView};
use gpui::{div, prelude::*, px, Context, Div, FontWeight, MouseButton, SharedString, Window};

/// The bar's height in points at actual size.
pub const HEIGHT: f32 = 44.0;
/// The pill drawn behind a page's tab or a docked app, in the middle of a target as tall as the bar.
pub const PILL: f32 = 30.0;
/// The room the window's own close, minimize and zoom buttons take, which the zoom does not scale.
pub const TRAFFIC_LIGHTS: f32 = baboon_core::toolbar::TRAFFIC_LIGHTS;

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

/// What the bar holds right now, for `Layout` to measure.
pub fn inventory(shell: &Shell) -> Inventory {
    let now = shell.pulse.now() as i64;
    let bar_apps = if shell.selection.available.contains(&MainView::DockedApps) { shell.docked.settings.top_bar_apps().len() } else { 0 };
    Inventory {
        project_name: crate::projects::showing(&shell.snapshot),
        clocks: crate::pulse::bar_faces(shell).iter().map(|face| crate::pulse::bar_clock_width(face, now)).collect(),
        stats: crate::pulse::bar_stats(shell).iter().map(|stat| crate::pulse::bar_stat_width(shell, *stat)).collect(),
        tab_titles: shell
            .selection
            .available
            .iter()
            .map(|view| if *view == MainView::DockedApps && bar_apps > 0 { String::new() } else { view.title().to_string() })
            .collect(),
        top_bar_apps: bar_apps,
        tab_badge: Some(shell.pulls.board.unseen).filter(|unseen| *unseen > 0),
        has_filter: shell.selection.workbench.is_none() && shell.selection.main_view.has_filter(),
        filter_open: shell.filter_open || !shell.search.is_empty(),
        has_terminal: shell.snapshot.selected().is_some(),
        has_activity: !shell.operations.list().is_empty(),
        zoom_percent: selection::zoom_percent(shell.snapshot.zoom),
    }
}

/// The bar's layout in a window `width` pixels wide: the fullest that fits at the zoom.
pub fn layout(shell: &Shell, width: f32) -> Layout {
    let zoom = shell.snapshot.zoom;
    Layout::resolve(width / zoom as f32, zoom, &inventory(shell))
}

/// The right-hand buttons when the bar folds, as one menu that names every one of them: awake,
/// the theme, the palette, a terminal, Settings — and the readings the strip had no room for.
/// Nothing goes missing because the window got narrow.
pub fn more_menu(shell: &Shell, layout: &Layout) -> Vec<MenuItem> {
    use baboon_core::settings_catalog::Tab;
    let settings = |tab| Act::Settings(crate::settings::SettingsAct::Open(Some(tab)));
    let mut items = if !baboon_core::platform::KEEPS_AWAKE {
        Vec::new()
    } else {
        vec![
            MenuItem::action(
                if shell.pulse.awake.requested { "Stop Keeping Awake" } else { "Keep Awake" },
                Act::Pulse(crate::pulse::PulseAct::ToggleAwake),
            ),
            MenuItem::action("Awake Options…", settings(Tab::KeepAwake)),
            MenuItem::Separator,
        ]
    };
    let favorites: Vec<&baboon_core::themes::Theme> =
        shell.snapshot.favorite_themes.iter().filter_map(|id| baboon_core::themes::find(id)).collect();
    let mut themes: Vec<MenuItem> = favorites
        .iter()
        .map(|theme| MenuItem::checked(theme.name.to_string(), theme.id == shell.snapshot.theme_id, Act::SetTheme(theme.id.to_string())))
        .collect();
    if !themes.is_empty() {
        themes.push(MenuItem::Separator);
    }
    themes.push(MenuItem::action("Edit Favourites…", settings(Tab::Appearance)));
    // Nothing to cycle to with one favourite that is already on.
    let another = favorites.iter().any(|theme| theme.id != shell.snapshot.theme_id);
    items.push(MenuItem::Action {
        title: "Next Favourite Theme".into(),
        glyph: None,
        checked: false,
        enabled: another,
        act: Act::CycleTheme,
    });
    items.push(MenuItem::Submenu { title: "Theme".into(), items: themes });
    items.push(MenuItem::Separator);
    // The deck's readings the bar had no room for: each with its figure, opening the deck.
    let stats = crate::pulse::bar_stats(shell);
    let hidden = &stats[layout.stat_limit(stats.len())..];
    for stat in hidden {
        items.push(MenuItem::action(crate::pulse::bar_reading_line(shell, *stat), Act::ShowMainView(MainView::PulseDeck)));
    }
    if !hidden.is_empty() {
        items.push(MenuItem::Separator);
    }
    items.push(MenuItem::action("Jump to Anything…", Act::Jump(crate::jump::JumpAct::Toggle)));
    if let Some(project) = shell.snapshot.selected() {
        items.push(MenuItem::action("Open a Terminal at the Project", Act::OpenInTerminal(vec![project.root_path.clone()])));
    }
    items.push(MenuItem::Separator);
    items.push(MenuItem::action("Settings…", Act::Settings(crate::settings::SettingsAct::Open(None))));
    items
}

pub fn bar(shell: &Shell, window: &mut Window, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let zoom = shell.snapshot.zoom;
    // A fit, not a breakpoint: the parts are measured and the fullest layout that fits is used
    // (`baboon_core::toolbar`). The deck's clocks sit after the project and its readings before
    // the zoom, as many of each as their side has room for.
    let layout = layout(shell, f32::from(window.viewport_size().width));
    let (folds, tight) = (layout.folds(), layout.density == Density::Tight);
    let folds_buttons = layout.folds_buttons();
    let has_filter = shell.selection.workbench.is_none() && shell.selection.main_view.has_filter();
    // Folded to its glyph, it opens while it is typed in.
    let filter_open = shell.filter_open || !shell.search.is_empty();
    let faces = crate::pulse::bar_faces(shell);
    let stats = crate::pulse::bar_stats(shell);
    let showing_page = shell.selection.workbench.is_none();
    let clocks = layout.clock_limit().min(faces.len());
    let readings = layout.stat_limit(stats.len());

    // The project, or all of them, with the list to pick from behind it.
    let project = crate::projects::button(shell, cx);

    // The pages.
    let bar_apps = crate::docked::bar_apps(shell, cx);
    let has_bar_apps = bar_apps.is_some();
    // One capsule travels to the chosen page rather than a ground on each segment.
    let mut segments: Vec<gpui::AnyElement> = Vec::new();
    let mut chosen = None;
    for (index, view) in shell.selection.available.iter().copied().enumerate() {
        let selected = showing_page && shell.selection.main_view == view;
        if selected {
            chosen = Some(index);
        }
        // Each tab's icon is drawn, and does its thing for a moment when its tab is chosen.
        let ink = if selected { palette.text() } else { palette.secondary() };
        let drawn = crate::glyphs::page_icon(shell, view, selected, ink, baboon_core::toolbar::TAB_GLYPH).into_any_element();
        // Git Ops carries the review watch's count: requests standing and not looked at yet.
        let waiting = if view == MainView::GitOps { shell.pulls.board.unseen } else { 0 };
        // Docked Apps is its glyph alone while its apps stand beside it in the bar.
        let folds = folds || (view == MainView::DockedApps && has_bar_apps);
        let help = switcher_help(view, waiting, shell.docked.settings.locked, folds);
        let id = SharedString::from(format!("view-{}", view.raw()));
        let (lit, rim) = bar_hover(palette);
        let mut tab = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(5.0))
            .h(pt(PILL))
            .px(pt(layout.tab_inset(folds)))
            .rounded_full()
            .border_1()
            .border_color(gpui::transparent_black())
            .text_size(pt(13.0))
            .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
            .text_color(ink)
            .when(!selected, |this| this.group_hover(id.clone(), move |style| style.bg(lit).border_color(rim)))
            .child(div().flex_none().child(drawn))
            .when(!folds, |this| this.child(view.title()));
        if waiting > 0 {
            tab = if folds {
                // Folded to its glyph, a dot at its corner says there is something.
                tab.relative().child(div().absolute().top(pt(3.0)).right(pt(4.0)).size(pt(7.0)).rounded_full().bg(palette.accent))
            } else {
                tab.child(
                    div()
                        .flex_none()
                        .px(pt(5.0))
                        .py(pt(1.0))
                        .rounded_full()
                        .bg(palette.accent)
                        .text_size(pt(10.0))
                        .font_weight(FontWeight::BOLD)
                        .tabular()
                        .text_color(palette.on_accent())
                        .child(if waiting > 99 { "99+".to_string() } else { waiting.to_string() }),
                )
            };
        }
        // The target is the bar's whole height and meets the next one: only the pill is drawn.
        segments.push(
            div()
                .id(id.clone())
                .group(id)
                .flex()
                .flex_none()
                .items_center()
                .h(pt(HEIGHT))
                .px(pt(TAB_GAP / 2.0))
                .cursor_pointer()
                .child(tab)
                .tip(palette, help)
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    this.run(Act::ShowMainView(view), window, cx);
                    // Docked Apps: a double-click locks or unlocks the docked windows — the
                    // first click has already gone to the tab, as any click does.
                    if view == MainView::DockedApps && event.click_count() == 2 {
                        let locked = this.docked.settings.locked;
                        this.run(Act::Docked(crate::docked::DockedAct::Lock(!locked)), window, cx);
                    }
                }))
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, _, window, cx| {
                        let items = switcher_menu(this, view);
                        if !items.is_empty() {
                            this.open_menu(window.mouse_position(), items, cx);
                        }
                    }),
                )
                .into_any_element(),
        );
    }
    // No ground behind them all: the tabs stand on the bar itself.
    let inset = gpui::size(pt(TAB_GAP / 2.0), pt((HEIGHT - PILL) / 2.0));
    let switcher = crate::motion::sliding_well(shell, "switcher", div().flex().flex_none().items_center(), inset, chosen, segments);

    // What acts on the page.
    let mut actions = div().flex().flex_none().items_center().gap(pt(6.0));
    if !stats.is_empty() && (readings > 0 || !tight) {
        actions = actions.child(crate::pulse::bar_readings(shell, &stats, readings, cx));
    }
    if has_filter && layout.filter_width().is_none() && !filter_open {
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
                .w(pt(layout.filter_width().unwrap_or(baboon_core::toolbar::FILTER_OPEN)))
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
            .child(div().tabular().child(selection::zoom_percent(zoom)))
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
        let fraction = if running == 0 {
            1.0
        } else {
            operations.iter().filter(|progress| !progress.is_finished).map(|progress| progress.fraction()).sum::<f64>() / running as f64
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
                    // The ring is the running operations' progress taken together; whole once
                    // none runs.
                    crate::indicators::ring_tinted(palette, fraction, 17.0, tint).child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(pt(9.5))
                            .font_weight(FontWeight::BOLD)
                            .tabular()
                            .text_color(tint)
                            .map(|this| match (running, failed) {
                                (0, true) => this.child("!"),
                                (0, false) => this.child(icon("check").size(pt(9.0)).text_color(tint)),
                                (count, _) => this.child(count.to_string()),
                            }),
                    ),
                )
                .tip(palette, help)
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::Sheet(crate::sheets::SheetAct::Activity), window, cx))),
        );
    }
    // Refresh is never folded: it is what the eye goes to after something changed outside.
    actions = actions.child(
        icon_button(palette, "refresh-button", "refresh", 15.0)
            .tip(palette, format!("Refresh\n{} · ⌘R", shell.refresh_help()))
            .on_click(cx.listener(|this, _, window, cx| this.run(Act::Refresh, window, cx))),
    );
    if folds_buttons {
        // Drawn as its neighbours are, so the folded bar is still one row of the same buttons.
        actions = actions.child(
            icon_button(palette, "more-button", "more", 16.0)
                .tip(
                    palette,
                    if baboon_core::platform::KEEPS_AWAKE {
                        "More\nKeep awake, the theme, jump to anything, a terminal, Settings — what the bar has no room for at this width"
                    } else {
                        "More\nThe theme, jump to anything, a terminal, Settings — what the bar has no room for at this width"
                    },
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    let items = more_menu(this, &layout);
                    this.open_menu(window.mouse_position(), items, cx);
                })),
        );
    }
    if !folds_buttons {
        // The cup is drawn larger than its neighbours: how full it is says whether the Mac is kept awake.
        actions = actions
            .children(
                baboon_core::platform::KEEPS_AWAKE
                    .then(|| crate::awake_controls::button(shell, "awake-button", baboon_core::toolbar::CUP, false, cx)),
            )
            .child(brush(shell, cx))
            .child(
                icon_button(palette, "palette-button", "command", 16.0)
                    .tip(palette, "Jump to anything\n⌘P")
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::Jump(crate::jump::JumpAct::Toggle), window, cx))),
            );
        // A terminal at the project's root: the default one, wearing its icon, or the chooser
        // the first time.
        if let Some(root) = shell.snapshot.selected().map(|project| project.root_path.clone()) {
            let menu_root = root.clone();
            actions = actions.child(
                crate::app_icons::open_button(
                    shell,
                    "terminal-button",
                    crate::app_icons::OpensIn::Terminal,
                    vec![root],
                    "Open a terminal at the project root\nRight-click for other terminals",
                    28.0,
                    cx,
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, window, cx| {
                        let items = crate::terminal_chooser::menu(this, &menu_root);
                        this.open_menu(window.mouse_position(), items, cx);
                    }),
                ),
            );
        }
        actions =
            actions.child(icon_button(palette, "settings-button", "gear", 16.0).tip(palette, "Settings\n⌘,").on_click(
                cx.listener(|this, _, window, cx| this.run(Act::Settings(crate::settings::SettingsAct::Open(None)), window, cx)),
            ));
    }

    let this = cx.entity().downgrade();
    let buttons = crate::frame::buttons(palette, HEIGHT, true, window, move |window, cx| {
        let _ = this.update(cx, |shell, cx| shell.run(Act::Quit(crate::app_menu::QuitAct::Ask), window, cx));
    });
    div()
        .flex()
        .flex_none()
        .items_center()
        .w_full()
        .h(pt(HEIGHT))
        .pl(px(TRAFFIC_LIGHTS))
        .when(buttons.is_none(), |this| this.pr(pt(12.0)))
        .gap(pt(10.0))
        .relative()
        .child(handle(cx))
        // The controls cover the handle where they stand; the gaps between them are the handle.
        .child(
            div().flex().flex_1().min_w_0().items_center().child(
                div()
                    .occlude()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(pt(8.0))
                    .children(crate::frame::menu_button(shell, cx))
                    .child(project)
                    .when(clocks > 0, |this| this.child(crate::pulse::bar_clocks(shell, &faces[..clocks], cx))),
            ),
        )
        .child(div().occlude().flex().flex_none().items_center().child(switcher).children(bar_apps))
        .child(div().flex().flex_1().min_w_0().items_center().justify_end().child(actions.occlude()))
        .children(buttons)
}

/// The bar's empty part is the window's handle. A double-click there zooms the window as a
/// title bar does. A press moves the window only once the pointer moves with it held: AppKit's
/// window drag is a loop of its own that keeps the button's release, so starting it on the press
/// would leave the click without its end.
fn handle(cx: &mut Context<Shell>) -> Div {
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|shell, event: &gpui::MouseDownEvent, window, _| {
                if event.click_count == 2 {
                    shell.bar_pressed = false;
                    // A Mac does what its settings say; elsewhere a double-click maximizes.
                    if crate::frame::OWN {
                        window.zoom_window();
                    } else {
                        window.titlebar_double_click();
                    }
                } else {
                    shell.bar_pressed = true;
                }
            }),
        )
        .on_mouse_move(cx.listener(|shell, event: &gpui::MouseMoveEvent, window, _| {
            if std::mem::take(&mut shell.bar_pressed) && event.pressed_button == Some(MouseButton::Left) {
                window.start_window_move();
            }
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(|shell, _, _, _| shell.bar_pressed = false))
        .on_mouse_up_out(MouseButton::Left, cx.listener(|shell, _, _, _| shell.bar_pressed = false))
}

/// What a page's tab says under the pointer: its name when it has folded to a glyph, the
/// review requests not looked at yet on Git Ops, and what a double-click does on Docked Apps.
pub fn switcher_help(view: MainView, waiting: usize, locked: bool, folded: bool) -> String {
    if view == MainView::DockedApps {
        return if locked {
            "Docked Apps · locked: the docked windows follow this window. Double-click to unlock them.".to_string()
        } else {
            "Docked Apps · unlocked: the docked windows are free to move. Double-click to lock them in place.".to_string()
        };
    }
    if waiting == 0 {
        return if folded { view.title().to_string() } else { String::new() };
    }
    format!(
        "{} — {} you have not looked at. Click to see them; right-click to mark them seen.",
        view.title(),
        if waiting == 1 { "1 review request".to_string() } else { format!("{waiting} review requests") }
    )
}

/// A page's tab's right-click: the review requests on Git Ops, and the page beside the one in
/// front where that can be.
pub fn switcher_menu(shell: &Shell, view: MainView) -> Vec<MenuItem> {
    use crate::pulls::PullsAct;
    let mut items = Vec::new();
    if view == MainView::GitOps {
        items.push(MenuItem::action(
            "Show Review Requests",
            Act::Chain(vec![
                Act::ShowAll,
                Act::ShowMainView(MainView::GitOps),
                Act::Pulls(PullsAct::Show { all: true }),
                Act::Pulls(PullsAct::Mode(baboon_core::review_settings::Mode::Review)),
            ]),
        ));
        items.push(MenuItem::action("Mark Review Requests as Seen", Act::Pulls(PullsAct::MarkSeen)).enabled(shell.pulls.board.unseen > 0));
        items.push(MenuItem::Separator);
        items.push(MenuItem::action(
            "Review Notifications…",
            Act::Settings(crate::settings::SettingsAct::Show(baboon_core::settings_catalog::Tab::Reviews)),
        ));
    }
    let content = baboon_core::window::ColumnContent::Main(view);
    if shell.selection.can_open_to_side(&content) {
        if !items.is_empty() {
            items.push(MenuItem::Separator);
        }
        items.push(MenuItem::action("Open to the Side", Act::Column(crate::columns::ColumnAct::OpenToSide(content))));
    }
    items
}

/// The theme brush: a click paints the next favourite on from where it was pressed (or opens
/// the favourites when there is none to move to), the right-click picks one, and the brush
/// takes the theme's colour under the pointer and dips when pressed.
fn brush(shell: &Shell, cx: &mut Context<Shell>) -> gpui::Stateful<Div> {
    let palette = &shell.palette;
    let current = baboon_core::themes::find(&shell.snapshot.theme_id);
    let next = shell.next_favorite_theme().and_then(|id| baboon_core::themes::find(&id));
    let mut help = format!("Theme: {}.", current.map_or("—", |theme| theme.name));
    match next {
        Some(next) => help.push_str(&format!(" Click to paint {} on, the next favourite (⌥⌘T).", next.name)),
        None => help.push_str(" Click to choose favourites."),
    }
    help.push_str(" Right-click to pick one.");
    let lean = shell.motion.dip().unwrap_or(0.0);
    let glyph = crate::icons::icon("brush")
        .size(pt(16.0))
        .text_color(palette.secondary())
        .group_hover("theme-brush", |style| style.text_color(palette.accent))
        .with_transformation(
            gpui::Transformation::rotate(gpui::radians(-14f32.to_radians() * lean))
                .with_scaling(gpui::size(1.0 - 0.06 * lean, 1.0 - 0.06 * lean)),
        );
    div()
        .id("theme-button")
        .group("theme-brush")
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(pt(28.0))
        .rounded_full()
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.1)))
        .child(glyph)
        .tip(palette, help)
        .on_click(cx.listener(|this, _, window, cx| {
            let from = window.mouse_position();
            this.run(Act::CycleThemeFrom(from), window, cx)
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|this, _, window, cx| {
                let items = brush_menu(this);
                this.open_menu(window.mouse_position(), items, cx);
            }),
        )
}

/// The brush's right-click: the favourites, the current one ticked, and the way to edit them.
pub fn brush_menu(shell: &Shell) -> Vec<MenuItem> {
    let mut items: Vec<MenuItem> = shell
        .snapshot
        .favorite_themes
        .iter()
        .filter_map(|id| baboon_core::themes::find(id))
        .map(|theme| MenuItem::checked(theme.name, theme.id == shell.snapshot.theme_id, Act::SetTheme(theme.id.to_string())))
        .collect();
    if !items.is_empty() {
        items.push(MenuItem::Separator);
    }
    items.push(MenuItem::action(
        "Edit Favourites…",
        Act::Settings(crate::settings::SettingsAct::Open(Some(baboon_core::settings_catalog::Tab::Appearance))),
    ));
    items
}

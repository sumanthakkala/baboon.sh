//! The menu bar panel: the app at the width of a popover.
//!
//! What the window can do from its Pods and Repositories pages, the panel can do from the
//! menu bar — open a pod or one worktree, bring Cursor's windows forward, minimize or close
//! them, a terminal, the "…" menu, New Pod, Refresh — with the other pages a click away. It is
//! drawn by the shell from the snapshot the window is drawn from, so the two never disagree.
//!
//! The panel is a window of its own (see `menubar_native`), and nothing that is asked for in
//! it happens there: `Shell::run` hands every act to the app's window, and brings that
//! window forward first unless the act is one that needs no window (`is_quiet`). Under test
//! there is one window and it draws the panel alone (`MenuBar::alone`).

use crate::app_icons::{app_button, OpensIn};
use crate::controls::{divider, icon_button, selection, selection_edge};
use crate::icons::icon;
use crate::menu::MenuItem;
use crate::page_type::PageType;
use crate::pod_menu::PodAct;
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::models::{Pod, PodMember, Worktree};
use baboon_core::pods_page::ProjectScope;
use baboon_core::window::MainView;
use baboon_core::windows::WindowState;
use baboon_server::api::WindowsMove;
use gpui::{div, prelude::*, AnyElement, App, Context, Div, FontWeight, Hsla, SharedString, Stateful, Window};
use std::rc::Rc;

/// The panel's width, in points.
pub const WIDTH: f32 = 460.0;
/// How tall a list in the panel grows before it scrolls.
pub const LIST_MAX_HEIGHT: f32 = 420.0;

#[derive(Clone, Debug, PartialEq)]
pub enum MenuBarAct {
    /// The panel's own page.
    Section(MainView),
    /// The app's window, in front.
    ShowWindow,
    /// A page of the window, the window in front.
    ShowInWindow(MainView),
    /// A section of the Grotto, in the window.
    ShowGrotto(baboon_core::spaces::Section),
    /// The Grotto's spaces in the window, and the question of which folder to open as one.
    OpenFolder,
    /// One docked app, in the window's Docked Apps tab.
    ShowDocked(String),
    /// One provider's page of Silicon Burn, in the window.
    ShowProvider(baboon_core::process::Provider),
    /// The app ends, the menu bar item with it. (⌘Q in the window only hides it.)
    QuitCompletely,
}

/// Puts the panel's window away.
pub type Dismiss = Rc<dyn Fn(&mut App)>;

/// What a button does when it is clicked.
type Clicked = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut App)>;

use crate::gitops::GitOpsAct;

pub struct MenuBar {
    /// Which page the panel shows. Its own: looking at Repositories here moves nothing in the window.
    pub section: MainView,
    /// The window draws the panel and nothing else: how a test looks at it and clicks in it.
    pub alone: bool,
    /// The app's window, once the panel is a window of its own.
    pub main_window: Option<gpui::AnyWindowHandle>,
    /// Puts the panel away; set by whatever opened it.
    pub dismiss: Option<Dismiss>,
    /// There is an item in the menu bar: closing the window hides the app instead of ending it.
    pub installed: bool,
    /// The panel's own window is open now.
    pub showing: bool,
    /// The menu that is open was opened in the panel, and is drawn there.
    pub menu_here: bool,
}

impl Default for MenuBar {
    fn default() -> Self {
        MenuBar {
            section: MainView::Pods,
            alone: false,
            main_window: None,
            dismiss: None,
            installed: false,
            showing: false,
            menu_here: false,
        }
    }
}

/// Acts that need no window: what they do is seen in Cursor, a terminal, the Finder, the
/// browser, or the panel itself. Everything else is seen in the app's window, which comes
/// forward for it.
pub fn is_quiet(act: &Act) -> bool {
    matches!(
        act,
        Act::Refresh
            | Act::OpenInCursor(_)
            | Act::Activate(_)
            | Act::OpenInTerminal(_)
            | Act::Pod(PodAct::Windows { .. })
            | Act::Pod(PodAct::Reveal(_))
            | Act::CopyText(_)
            | Act::OpenUrl(_)
            | Act::DismissMenu
            | Act::Tick
            | Act::MenuBar(MenuBarAct::Section(_))
            | Act::Pulse(crate::pulse::PulseAct::ToggleAwake | crate::pulse::PulseAct::AwakeStart(_))
            | Act::SetScope(_)
            // What these change is on the panel's own page.
            | Act::Burn(crate::burn::BurnAct::Rescan)
            | Act::Repos(crate::repos::ReposAct::Pin { .. })
            | Act::Sheet(
                crate::sheets::SheetAct::Abort(_) | crate::sheets::SheetAct::Clear(_) | crate::sheets::SheetAct::ClearFinished
            )
            | Act::Grotto(crate::grotto::GrottoAct::Keep(_) | crate::grotto::GrottoAct::StashClipboard)
            | Act::GitOps(
                GitOpsAct::Show(_) | GitOpsAct::Refresh | GitOpsAct::Deploy { .. } | GitOpsAct::DismissProblem | GitOpsAct::Pin { .. }
            )
    )
}

/// What the settings window does itself. The docked apps' own acts are the app's window's to do,
/// behind the settings; anything else opens a sheet or a page there, and it comes forward.
fn stays_in_settings(act: &Act) -> bool {
    matches!(
        act,
        Act::Settings(_)
            | Act::DismissMenu
            | Act::GitHubPane(_)
            | Act::Setup(_)
            | Act::Tickets(_)
            | Act::ReviewPane(_)
            | Act::Update(_)
            | Act::Burn(_)
            | Act::Pets(_)
            | Act::Pulse(_)
            | Act::SetTheme(_)
            | Act::CycleTheme
            | Act::SetZoom(_)
            | Act::RequestAccessibility
            | Act::RevealInFinder(_)
            | Act::CopyText(_)
            | Act::OpenUrl(_)
    )
}

impl MenuBar {
    /// Whether the panel is being looked at: in its window, or as the one thing a test draws.
    pub fn on_screen(&self) -> bool {
        self.alone || self.showing
    }
}

impl Shell {
    /// The clock's beat while the panel is open: the window's own tick runs only while the
    /// window is the one in use, which it is not while the panel is. Git Ops in the panel reads
    /// its deploys again at the page's pace (every few seconds while one starts, fifteen while
    /// one runs, a minute otherwise).
    pub fn panel_tick(&mut self, cx: &mut Context<Self>) {
        if self.menu_bar.on_screen() && self.menu_bar.section == MainView::GitOps {
            self.refresh_gitops(false, cx);
        }
    }

    /// The panel asked for something: it happens in the app's window. True when the act was
    /// handed over and the caller has nothing left to do.
    pub(crate) fn hand_to_window(&mut self, act: &Act, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(main) = self.menu_bar.main_window.filter(|main| *main != window.window_handle()) else { return false };
        // The settings window is not the panel: what a pane does is seen in the pane, and the
        // app's window must not come forward over it.
        let settings = self.settings.window.is_some_and(|settings| gpui::AnyWindowHandle::from(settings) == window.window_handle());
        if settings && stays_in_settings(act) {
            return false;
        }
        // The panel's own page is the panel's: nothing to hand over.
        // So is the question asked before a deploy, which is drawn where it was asked.
        // So is the one before a worktree goes, and the panel's own filters.
        if matches!(
            act,
            Act::MenuBar(MenuBarAct::Section(_))
                | Act::GitOps(GitOpsAct::AskDeploy { .. })
                | Act::Repos(crate::repos::ReposAct::AskDelete { .. } | crate::repos::ReposAct::ToggleDirtyOnly)
        ) {
            return false;
        }
        self.menu = None;
        self.menu_bar.menu_here = false;
        cx.notify();
        let show = !is_quiet(act) && !(settings && matches!(act, Act::Docked(_)));
        let dismiss = self.menu_bar.dismiss.clone().filter(|_| show);
        let act = act.clone();
        cx.defer(move |cx| {
            if let Some(dismiss) = dismiss {
                dismiss(cx);
            }
            let _ = main.update(cx, |root, window, cx| {
                if show {
                    cx.activate(true);
                    window.activate_window();
                }
                if let Ok(shell) = root.downcast::<Shell>() {
                    shell.update(cx, |shell, cx| shell.run(act, window, cx));
                }
            });
        });
        true
    }

    pub(crate) fn menu_bar_act(&mut self, act: MenuBarAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            MenuBarAct::Section(view) => {
                self.menu_bar.section = view;
                // The figures are read when they are looked at, and only when they are old.
                if view == MainView::SiliconBurn && self.burn.is_old() {
                    self.refresh_burn(false, cx);
                }
                if view == MainView::GitOps {
                    self.refresh_gitops(false, cx);
                }
                if view == MainView::Grotto {
                    self.show_grotto_in_panel(cx);
                }
                if view == MainView::DockedApps {
                    self.docked_load(cx);
                }
                // The Pulse Deck's figures start with the window's next tick (`pulse_bar_tick`).
            }
            MenuBarAct::ShowGrotto(section) => {
                self.run(Act::ShowMainView(MainView::Grotto), window, cx);
                self.run(Act::Grotto(crate::grotto::GrottoAct::Show(section)), window, cx);
            }
            MenuBarAct::OpenFolder => {
                self.run(Act::ShowMainView(MainView::Grotto), window, cx);
                self.run(Act::Grotto(crate::grotto::GrottoAct::Show(baboon_core::spaces::Section::Spaces)), window, cx);
                self.run(Act::Grotto(crate::grotto::GrottoAct::ChooseFolders), window, cx);
            }
            MenuBarAct::ShowDocked(id) => {
                self.run(Act::ShowMainView(MainView::DockedApps), window, cx);
                self.run(Act::Docked(crate::docked::DockedAct::Pick(id)), window, cx);
            }
            MenuBarAct::ShowProvider(provider) => {
                self.burn_act(crate::burn::BurnAct::Show(baboon_core::usage::Page::Provider(provider)), cx);
                self.run(Act::ShowMainView(MainView::SiliconBurn), window, cx);
            }
            // Handed to the window, the act has already brought it forward.
            MenuBarAct::ShowWindow => {}
            MenuBarAct::ShowInWindow(view) => self.run(Act::ShowMainView(view), window, cx),
            MenuBarAct::QuitCompletely => {
                // Asked as a quit, not as ⌘Q: the item in the menu bar does not keep the app.
                let installed = std::mem::take(&mut self.menu_bar.installed);
                self.quit_act(crate::app_menu::QuitAct::Ask, cx);
                // Unsaved files asked a question first; Cancel there leaves things as they were.
                self.menu_bar.installed = installed && self.quit_prompt.is_some();
            }
        }
        cx.notify();
    }

    /// A menu opened from the panel is drawn in the panel, not in the app's window.
    pub(crate) fn open_panel_menu(&mut self, window: &Window, items: Vec<MenuItem>, cx: &mut Context<Self>) {
        self.open_menu(window.mouse_position(), items, cx);
        self.menu_bar.menu_here = self.menu_bar.main_window.is_some_and(|main| main != window.window_handle());
    }

    /// The pages the panel can show: the window's own, in its order.
    fn panel_sections(&self) -> Vec<MainView> {
        self.selection.available.clone()
    }
}

// MARK: Building blocks

/// A row that answers the pointer: the hover ground of every row of the panel.
fn row(palette: &Palette, id: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex()
        .flex_col()
        .w_full()
        .px(pt(8.0))
        .rounded(pt(6.0))
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.07)))
}

/// A small-caps title inside a list, with what it holds said after it.
pub(crate) fn section_label(palette: &Palette, glyph: &'static str, title: &str, detail: &str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(pt(6.0))
        .px(pt(8.0))
        .pt(pt(8.0))
        .pb(pt(3.0))
        .child(icon(glyph).size(pt(12.0)).text_color(palette.accent))
        .child(div().text_size(pt(10.5)).font_weight(FontWeight::SEMIBOLD).text_color(palette.secondary()).child(title.to_uppercase()))
        .child(div().min_w_0().truncate().text_size(pt(10.5)).text_color(palette.tertiary()).child(detail.to_string()))
}

/// The dot before a row: green with a window open, orange with all of them minimized, a
/// faint ring's worth of grey otherwise — and grey always while the windows cannot be read.
fn window_dot_color(palette: &Palette, state: Option<&WindowState>, readable: bool) -> Hsla {
    match state.filter(|state| readable && state.open > 0) {
        Some(state) if state.minimized == state.open => palette.orange(),
        Some(_) => palette.green(),
        None => palette.primary(0.15),
    }
}

/// The windows of several folders as one: how many are open and how many of those minimized.
fn windows_of<'a>(shell: &Shell, paths: impl IntoIterator<Item = &'a String>) -> Option<WindowState> {
    let mut total: Option<WindowState> = None;
    for state in paths.into_iter().filter_map(|path| shell.snapshot.windows.get(path)) {
        let sum = total.get_or_insert(WindowState { open: 0, minimized: 0 });
        sum.open += state.open;
        sum.minimized += state.minimized;
    }
    total
}

/// A wide button of the panel's head: New Pod, Refresh.
pub(crate) fn wide_button(id: &'static str, glyph: &'static str, title: &str, tint: Hsla) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .gap(pt(8.0))
        .h(pt(38.0))
        .rounded(pt(9.0))
        .bg(tint.opacity(0.14))
        .border_1()
        .border_color(tint.opacity(0.35))
        .cursor_pointer()
        .hover(move |style| style.bg(tint.opacity(0.26)).border_color(tint.opacity(0.7)))
        .child(icon(glyph).size(pt(16.0)).text_color(tint))
        .child(div().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).child(title.to_string()))
}

/// The place each of a row's buttons keeps, whether it is there or not.
const SLOT: f32 = 26.0;

/// A row's window button, in the colour of what it does: green restores, orange minimizes,
/// red closes.
fn tinted_button(id: SharedString, glyph: &'static str, tint: Hsla) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(pt(SLOT))
        .rounded(pt(6.0))
        .cursor_pointer()
        .hover(move |style| style.bg(tint.opacity(0.16)))
        .child(icon(glyph).size(pt(14.0)).text_color(tint))
}

/// What a click on a row will do, said before it is done: what is open comes forward, and with
/// nothing open the click setting names what opens.
fn activate_help(shell: &Shell, paths: &[String], pod: bool) -> String {
    let open = paths.iter().any(|path| shell.snapshot.windows.get(path).is_some_and(|state| state.is_open()));
    let opens = shell.snapshot.prefs.click_opens.title();
    match (pod, open) {
        (true, true) => "Click to bring everything open for this pod to the front".into(),
        (true, false) => format!("Click to open every repo in this pod in {opens}"),
        (false, true) => "Click to bring this worktree\u{2019}s windows to the front".into(),
        (false, false) => format!("Click to open this worktree in {opens}"),
    }
}

/// A click that does one thing and goes no further: the row under the button stays as it is.
pub(crate) fn click(act: Act, cx: &mut Context<Shell>) -> Clicked {
    Box::new(cx.listener(move |this: &mut Shell, _: &gpui::ClickEvent, window: &mut Window, cx: &mut Context<Shell>| {
        cx.stop_propagation();
        this.run(act.clone(), window, cx);
    }))
}

/// The fixed trailing group of a row: Cursor, a terminal, the "…" menu, then minimize or
/// restore and close while the row's windows are open — their places kept empty otherwise, so
/// every row's icons line up in the same columns.
fn row_controls(
    shell: &Shell,
    key: &str,
    paths: Vec<String>,
    state: Option<WindowState>,
    delete: Delete,
    more: impl Fn(&Shell) -> Vec<MenuItem> + 'static,
    cx: &mut Context<Shell>,
) -> Div {
    let palette = &shell.palette;
    let many = paths.len() != 1;
    // The delete slot sits at the outer edge: an empty one (a main checkout) leaves no gap
    // between the other icons.
    let trash = match delete {
        Delete::Slot => Some(div().size(pt(SLOT)).into_any_element()),
        Delete::Ask(help, act) => Some(
            icon_button(palette, SharedString::from(format!("bar-delete-{key}")), "trash", 13.0)
                .size(pt(SLOT))
                .tip(palette, help)
                .on_click(click(act, cx))
                .into_any_element(),
        ),
    };
    let mut controls = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(1.0))
        .children(trash)
        .child(
            app_button(shell, format!("bar-cursor-{key}"), OpensIn::Cursor, SLOT)
                .cursor_pointer()
                .hover(|style| style.bg(palette.primary(0.1)))
                .tip(palette, if many { "Open each worktree in Cursor" } else { "Open this worktree in Cursor" })
                .on_click(click(Act::OpenInCursor(paths.clone()), cx)),
        )
        .child(
            app_button(shell, format!("bar-terminal-{key}"), OpensIn::Terminal, SLOT)
                .cursor_pointer()
                .hover(|style| style.bg(palette.primary(0.1)))
                .tip(palette, if many { "Open a terminal in each worktree" } else { "Open a terminal in this worktree" })
                .on_click(click(Act::OpenInTerminal(paths.clone()), cx)),
        )
        .child(
            icon_button(palette, SharedString::from(format!("bar-more-{key}")), "more", 14.0)
                .size(pt(SLOT))
                .tip(palette, "More actions")
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    let items = more(this);
                    if !items.is_empty() {
                        this.open_panel_menu(window, items, cx);
                    }
                })),
        );
    let open = state.as_ref().is_some_and(|state| state.open > 0) && shell.snapshot.windows_readable;
    if open {
        let minimized = state.as_ref().is_some_and(|state| state.minimized == state.open);
        controls = controls
            .child(if minimized {
                tinted_button(SharedString::from(format!("bar-restore-{key}")), "expand", palette.green())
                    .tip(palette, "Restore the Cursor windows")
                    .on_click(click(Act::Pod(PodAct::Windows { paths: paths.clone(), what: WindowsMove::Restore }), cx))
            } else {
                tinted_button(SharedString::from(format!("bar-minimize-{key}")), "minus-circle", palette.orange())
                    .tip(palette, "Minimize the Cursor windows")
                    .on_click(click(Act::Pod(PodAct::Windows { paths: paths.clone(), what: WindowsMove::Minimize }), cx))
            })
            .child(
                tinted_button(SharedString::from(format!("bar-close-{key}")), "x-circle", palette.red())
                    .tip(palette, "Close the Cursor windows")
                    .on_click(click(Act::Pod(PodAct::Windows { paths: paths.clone(), what: WindowsMove::Close }), cx)),
            );
    } else {
        controls = controls.child(div().size(pt(SLOT))).child(div().size(pt(SLOT)));
    }
    controls
}

/// The trash at the head of a row's controls.
enum Delete {
    /// The slot kept empty, so the rows around it line up.
    Slot,
    Ask(&'static str, Act),
}

/// The panel's scope picker: this project's, or every project's. Pods and Repositories share
/// the choice with the window.
fn scope_picker(shell: &Shell, noun: &str, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let mut scope = crate::controls::segmented_well(palette);
    for choice in ProjectScope::ALL {
        let one = crate::controls::Segment {
            id: SharedString::from(format!("bar-scope-{}", choice.raw())),
            title: choice.title().into(),
            icon: None,
            selected: shell.snapshot.scope == choice,
        };
        scope = scope.child(
            crate::controls::segment(palette, &one, false, 20.0)
                .tip(palette, format!("This project's {noun}, or every project's\nPods and Repositories share the choice"))
                .on_click(click(Act::SetScope(choice), cx)),
        );
    }
    scope
}

fn filter_bar(palette: &Palette) -> Div {
    div().flex().flex_none().items_center().gap(pt(8.0)).w_full().px(pt(12.0)).py(pt(6.0)).border_b_1().border_color(palette.primary(0.08))
}

// MARK: Rows

/// A repository inside a pod's row: a click opens just that worktree; the dot says its
/// Cursor window is open, or minimized.
fn member_chip(shell: &Shell, pod: &Pod, member: &PodMember, cx: &mut Context<Shell>) -> Stateful<Div> {
    let palette = &shell.palette;
    let path = member.worktree.path.clone();
    let state = shell.snapshot.windows.get(&path).filter(|state| shell.snapshot.windows_readable && state.open > 0);
    div()
        .id(SharedString::from(format!("bar-member-{}-{}", pod.slug, member.repo_name)))
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(3.0))
        .px(pt(6.0))
        .py(pt(1.0))
        .rounded_full()
        .bg(palette.primary(0.07))
        .text_size(pt(11.0))
        .text_color(palette.secondary())
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.14)))
        .children(state.map(|state| {
            div().size(pt(5.0)).rounded_full().bg(if state.minimized == state.open { palette.orange() } else { palette.green() })
        }))
        .child(member.repo_name.clone())
        .tip(
            palette,
            if state.is_some() {
                "Open this repository's worktree\nIts Cursor window is open"
            } else {
                "Open just this repository's worktree"
            },
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.run(Act::OpenWorktree { path: path.clone() }, window, cx);
        }))
}

/// A pod: line one is the name with the controls; line two wraps the ticket, the repository
/// chips with their pull requests, and what runs there.
fn pod_row(shell: &Shell, pod: &Pod, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let snapshot = &shell.snapshot;
    let (project, slug) = (pod.project_id, pod.slug.clone());
    let paths: Vec<String> = pod.members.iter().map(|member| member.worktree.path.clone()).collect();
    let state = windows_of(shell, &paths);
    let activate = paths.clone();
    let key = format!("{project}-{slug}");

    let mut second = div().flex().flex_wrap().items_center().gap(pt(4.0)).pl(pt(16.0));
    if let Some(issue) = pod.issues().first() {
        second = second.child(
            div()
                .pr(pt(2.0))
                .text_size(pt(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(crate::pods::issue_tint(palette, issue))
                .child(issue.identifier.clone()),
        );
    }
    if pod.members.is_empty() {
        second = second.child(div().text_size(pt(11.0)).text_color(palette.secondary()).child("worktrees missing on disk"));
    }
    for member in &pod.members {
        second = second.child(member_chip(shell, pod, member, cx));
        if let Some(pr) = snapshot.pulls.get(&member.worktree.path).and_then(|list| list.first()) {
            second = second.child(crate::badges::pull_badge(
                shell,
                format!("bar-pull-{key}-{}", member.repo_name),
                pr,
                crate::badges::PullStyle::Compact,
                cx,
            ));
        }
    }
    let live = snapshot.live_summary(paths.iter().map(String::as_str));
    second = second.children(crate::controls::live_label(shell, &live, 11.0));

    let (menu_project, menu_slug) = (project, slug.clone());
    let (more_project, more_slug) = (project, slug.clone());
    row(palette, format!("bar-pod-{key}"))
        .py(pt(6.0))
        .gap(pt(3.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(8.0))
                .child(div().flex_none().size(pt(8.0)).rounded_full().bg(window_dot_color(
                    palette,
                    state.as_ref(),
                    snapshot.windows_readable,
                )))
                .when(pod.is_pinned(), |this| this.child(icon("pin-fill").size(pt(12.0)).text_color(palette.secondary())))
                .when(shell.wants_attention(&pod.member_paths()), |this| this.child(crate::motion::mark(shell)))
                .child(div().flex_1().min_w_0().truncate().text_size(pt(13.0)).font_weight(FontWeight::MEDIUM).child(pod.name()))
                .child(row_controls(
                    shell,
                    &key,
                    paths,
                    state,
                    Delete::Ask("Delete this pod…", Act::Sheet(crate::sheets::SheetAct::DeletePod { project, slug: pod.slug.clone() })),
                    move |shell| shell.pod(more_project, &more_slug).map(|pod| crate::pod_menu::pod(shell, pod)).unwrap_or_default(),
                    cx,
                )),
        )
        .child(second)
        .tip(palette, activate_help(shell, &activate, true))
        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Activate(activate.clone()), window, cx)))
        .on_mouse_down(
            gpui::MouseButton::Right,
            cx.listener(move |this, _, window, cx| {
                let Some(items) = this.pod(menu_project, &menu_slug).map(|pod| crate::pod_menu::pod(this, pod)) else { return };
                this.open_panel_menu(window, items, cx);
            }),
        )
        .into_any_element()
}

/// A worktree: line one is the folder with the controls; line two is the branch, then the
/// pod it belongs to, its pull request, its lock and its status.
fn worktree_row(shell: &Shell, worktree: &Worktree, show_repo: bool, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let snapshot = &shell.snapshot;
    let path = worktree.path.clone();
    let state = snapshot.windows.get(&path).copied();
    let pod = snapshot.pod_holding(&path);
    let now = snapshot.minute as f64 * 60.0;
    let name = if worktree.is_main { "main checkout".to_string() } else { worktree.folder_name() };
    let title = if show_repo { format!("{} · {name}", worktree.repo_name) } else { name };
    let branch = worktree.branch.clone().unwrap_or_else(|| format!("detached @ {}", worktree.head.chars().take(8).collect::<String>()));

    let mut second = div().flex().items_center().gap(pt(6.0)).pl(pt(28.0)).child(
        div().min_w_0().truncate().font_family(crate::terminal::FONT).text_size(pt(11.0)).text_color(palette.secondary()).child(branch),
    );
    if let Some(pod) = pod {
        second =
            second.child(div().flex_none().max_w(pt(140.0)).truncate().text_size(pt(10.5)).text_color(palette.accent).child(pod.name()));
    }
    if let Some(pr) = snapshot.pulls.get(&path).and_then(|list| list.first()) {
        second = second.child(crate::badges::pull_badge(shell, format!("bar-wt-pull-{path}"), pr, crate::badges::PullStyle::Compact, cx));
    }
    second = second
        .children(crate::badges::ownership(palette, format!("bar-wt-lock-{path}"), snapshot.locks.get(&path), now))
        .child(crate::pods::status_summary(palette, snapshot.statuses.get(&path)));

    let (menu_path, more_path, open_path) = (path.clone(), path.clone(), path.clone());
    let find = |shell: &Shell, path: &str| shell.snapshot.worktrees.get(path).map(|worktree| crate::pod_menu::worktree(shell, worktree));
    row(palette, format!("bar-worktree-{path}"))
        .py(pt(5.0))
        .gap(pt(2.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(8.0))
                .child(div().flex_none().size(pt(6.0)).rounded_full().bg(window_dot_color(
                    palette,
                    state.as_ref(),
                    snapshot.windows_readable,
                )))
                .child(icon(if worktree.is_main { "home" } else { "branch" }).size(pt(13.0)).text_color(if worktree.is_main {
                    palette.accent
                } else {
                    palette.secondary()
                }))
                .child(div().flex_1().min_w_0().truncate().text_size(pt(13.0)).font_weight(FontWeight::MEDIUM).child(title))
                .child(row_controls(
                    shell,
                    &path,
                    vec![path.clone()],
                    state,
                    if worktree.is_main {
                        Delete::Slot
                    } else {
                        Delete::Ask("Delete this worktree…", Act::Repos(crate::repos::ReposAct::AskDelete { path: path.clone() }))
                    },
                    move |shell| find(shell, &more_path).unwrap_or_default(),
                    cx,
                )),
        )
        .child(second)
        .tip(palette, activate_help(shell, std::slice::from_ref(&open_path), false))
        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Activate(vec![open_path.clone()]), window, cx)))
        .on_mouse_down(
            gpui::MouseButton::Right,
            cx.listener(move |this, _, window, cx| {
                let Some(items) = find(this, &menu_path) else { return };
                this.open_panel_menu(window, items, cx);
            }),
        )
        .into_any_element()
}

// MARK: The panel's parts

/// The app's own icon, at twice the size it is drawn.
fn app_icon() -> std::sync::Arc<gpui::Image> {
    static ICON: std::sync::OnceLock<std::sync::Arc<gpui::Image>> = std::sync::OnceLock::new();
    ICON.get_or_init(|| {
        let bytes = include_bytes!("../../../resources/AppIcon-88.png").to_vec();
        std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes))
    })
    .clone()
}

fn header(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let project_name = shell.snapshot.selected().map(|project| project.name.clone()).unwrap_or_else(|| "Baboon.sh".to_string());
    let project = div()
        .id("bar-project")
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(6.0))
        .h(pt(26.0))
        .px(pt(10.0))
        .max_w(pt(220.0))
        .rounded_full()
        .bg(palette.primary(0.06))
        .border_1()
        .border_color(palette.primary(0.1))
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.1)))
        .child(icon("folder").size(pt(12.0)).text_color(palette.accent))
        .child(div().truncate().text_size(pt(12.5)).font_weight(FontWeight::SEMIBOLD).child(project_name))
        .child(icon("chevron-updown").size(pt(9.0)).text_color(palette.secondary()))
        .tip(palette, "Switch project")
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
            items.push(MenuItem::action("Manage Projects…", Act::Projects(crate::projects::ProjectsAct::Manage)));
            this.open_panel_menu(window, items, cx);
        }));
    let mut bar = div()
        .flex()
        .items_center()
        .gap(pt(8.0))
        .px(pt(14.0))
        .py(pt(8.0))
        .child(gpui::img(app_icon()).flex_none().size(pt(24.0)))
        .child(project)
        .child(div().flex_1())
        // The cup is a switch as much as a glyph: larger, so its fill can be read.
        .child(crate::awake_controls::button(shell, "bar-awake", 20.0, true, cx));
    // A terminal at the project's root: the default one, or the list of them.
    if let Some(root) = shell.snapshot.selected().map(|project| project.root_path.clone()) {
        let menu_root = root.clone();
        bar = bar.child(
            app_button(shell, "bar-terminal", OpensIn::Terminal, 26.0)
                .cursor_pointer()
                .hover(|style| style.bg(palette.primary(0.1)))
                .tip(palette, "Open a terminal at the project root\nRight-click for other terminals")
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::OpenInTerminal(vec![root.clone()]), window, cx)))
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, _, window, cx| {
                        let items = crate::terminal_chooser::menu(this, &menu_root);
                        this.open_panel_menu(window, items, cx);
                    }),
                ),
        );
    }
    if let Some(release) = &shell.updates.known.available {
        bar = bar.child(
            div()
                .id("bar-update")
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(4.0))
                .h(pt(22.0))
                .px(pt(8.0))
                .rounded_full()
                .bg(palette.accent.opacity(0.16))
                .text_size(pt(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.accent)
                .cursor_pointer()
                .child(icon("arrow-down").size(pt(12.0)).text_color(palette.accent))
                .child(format!("Update to {}", release.version))
                .tip(
                    palette,
                    format!("{} is available\nOpens Settings → Updates with the release notes and the Update button", release.name),
                )
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::Update(crate::updates_pane::UpdateAct::Show), window, cx))),
        );
    }
    if !shell.snapshot.windows_readable {
        bar = bar.child(
            div()
                .id("bar-accessibility")
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(4.0))
                .h(pt(22.0))
                .px(pt(8.0))
                .rounded_full()
                .bg(palette.orange().opacity(0.16))
                .text_size(pt(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.orange())
                .cursor_pointer()
                .child(icon("lock").size(pt(12.0)).text_color(palette.orange()))
                .child("Accessibility")
                .tip(palette, "Allow Accessibility access\nSo pods can minimize and restore Cursor's windows")
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::RequestAccessibility, window, cx))),
        );
    }
    bar.child(
        icon_button(palette, "bar-settings", "gear", 14.0)
            .tip(palette, "Settings")
            .on_click(cx.listener(|this, _, window, cx| this.run(Act::Settings(crate::settings::SettingsAct::Open(None)), window, cx))),
    )
}

/// What is under way: the window's own list, each with its step, Show and Abort.
fn activity(shell: &Shell, cx: &mut Context<Shell>) -> Option<Div> {
    (!shell.operations.list().is_empty()).then(|| div().px(pt(12.0)).py(pt(10.0)).child(crate::indicators::activity_list(shell, 204.0, cx)))
}

/// The view switcher at popover width: glyphs only, each with its name as a tip.
fn switcher(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let mut well = div().flex().items_center().gap(pt(2.0)).p(pt(3.0)).rounded(pt(9.0)).bg(palette.primary(0.06));
    for view in shell.panel_sections() {
        let selected = view == shell.menu_bar.section;
        well = well.child(
            div()
                .id(SharedString::from(format!("bar-section-{}", view.raw())))
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .h(pt(33.0))
                .rounded(pt(7.0))
                .border_1()
                .border_color(if selected { selection_edge(palette) } else { gpui::transparent_black() })
                .when(selected, |this| this.bg(selection(palette)))
                .when(!selected, |this| this.cursor_pointer().hover(|style| style.bg(palette.primary(0.08))))
                // The same drawn icons as the tabs, at rest: the panel is a glance, not a stage.
                .child(crate::glyphs::page_icon(shell, view, false, if selected { palette.text() } else { palette.secondary() }, 17.0))
                .tip(palette, view.title())
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::MenuBar(MenuBarAct::Section(view)), window, cx))),
        );
    }
    div().px(pt(12.0)).py(pt(8.0)).child(well)
}

fn note(palette: &Palette, text: &str) -> Div {
    div().p(pt(14.0)).text_size(pt(12.5)).text_color(palette.secondary()).child(text.to_string())
}

/// A page the popover has no room for, said in a line, with the way to it.
fn in_the_window(shell: &Shell, view: MainView, said: &str, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    div()
        .flex()
        .flex_col()
        .gap(pt(10.0))
        .p(pt(14.0))
        .child(div().text_size(pt(12.5)).text_color(palette.secondary()).child(said.to_string()))
        .child(
            div()
                .id(SharedString::from(format!("bar-show-{}", view.raw())))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .h(pt(28.0))
                .rounded(pt(7.0))
                .bg(palette.primary(0.07))
                .text_size(pt(12.5))
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .hover(|style| style.bg(palette.primary(0.12)))
                .child(format!("Show {} in the Window", view.title()))
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::MenuBar(MenuBarAct::ShowInWindow(view)), window, cx))),
        )
}

pub(crate) fn list(id: &'static str, rows: Div) -> Stateful<Div> {
    div().id(id).max_h(pt(LIST_MAX_HEIGHT)).overflow_y_scroll().child(rows.flex().flex_col().p(pt(6.0)))
}

fn pods(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let snapshot = &shell.snapshot;
    let every = snapshot.scope == ProjectScope::All;
    let mut rows = div();
    // Worktrees open as tabs that belong to no pod.
    let outside: Vec<&Worktree> = shell
        .selection
        .open
        .iter()
        .filter_map(|target| match target {
            baboon_core::panes::Target::Worktree { path } => snapshot.worktrees.get(path),
            _ => None,
        })
        .collect();
    if !outside.is_empty() {
        rows = rows.child(section_label(palette, "tab", "Also open", "worktrees outside any pod"));
        for worktree in outside {
            rows = rows.child(worktree_row(shell, worktree, true, cx));
        }
        rows = rows.child(div().py(pt(4.0)).child(divider(palette)));
    }
    let count: usize = snapshot.groups.iter().map(|group| group.pods.len()).sum();
    let pods = if count == 1 { "1 pod".to_string() } else { format!("{count} pods") };
    let projects = snapshot.projects.len();
    let summary = if every { format!("{projects} project{} · {pods}", if projects == 1 { "" } else { "s" }) } else { pods };
    let bar = filter_bar(palette)
        .child(scope_picker(shell, "pods", cx))
        .child(div().text_size(pt(11.0)).text_color(palette.secondary()).child(summary));
    if count == 0 {
        return div()
            .child(bar)
            .child(list("bar-pods", rows.child(note(palette, "No pods yet. Click New Pod to create one."))))
            .into_any_element();
    }
    for group in &snapshot.groups {
        // Every project, each under its own label: the window's headers at popover width.
        if every {
            let pods = match group.pods.len() {
                0 => "no pods yet".to_string(),
                1 => "1 pod".to_string(),
                count => format!("{count} pods"),
            };
            let current = snapshot.selected_project == Some(group.project.id);
            rows = rows.child(section_label(
                palette,
                "folder",
                &group.project.name,
                &if current { format!("{pods} · current") } else { pods },
            ));
        }
        for pod in &group.pods {
            rows = rows.child(pod_row(shell, pod, cx));
        }
    }
    div().child(bar).child(list("bar-pods", rows)).into_any_element()
}

fn repos(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let snapshot = &shell.snapshot;
    let every = snapshot.scope == ProjectScope::All;
    let groups = baboon_core::repos_page::filtered(&snapshot.repos, &snapshot.statuses, shell.repos_dirty_only, "");
    let dirty: usize = snapshot.repos.iter().map(|group| group.dirty).sum();
    let bar = filter_bar(palette)
        .child(scope_picker(shell, "repositories", cx))
        .child(
            crate::controls::pill_button(palette, "bar-dirty-only", Some("brush"), "Dirty only", shell.repos_dirty_only)
                .tip(palette, "Only worktrees with uncommitted changes\nAnd only the repositories that have them")
                .on_click(click(Act::Repos(crate::repos::ReposAct::ToggleDirtyOnly), cx)),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(pt(11.0))
                .text_color(if dirty == 0 { palette.secondary() } else { palette.orange() })
                .child(match dirty {
                    0 => "all clean".to_string(),
                    1 => "1 dirty".to_string(),
                    count => format!("{count} dirty"),
                }),
        )
        .child(div().flex_1())
        .child(
            icon_button(palette, "bar-explore", "search", 13.0)
                .tip(palette, "Clone from GitHub\nA repository of yours, then a pod in it")
                .on_click(click(Act::Repo(crate::repo_sheets::RepoAct::Explore), cx)),
        )
        .child(
            icon_button(palette, "bar-new-repo", "plus", 13.0)
                .tip(palette, "New Repository\nA folder in the project root under git, and on GitHub if wanted")
                .on_click(click(Act::Repo(crate::repo_sheets::RepoAct::New), cx)),
        );
    if groups.iter().all(|group| group.entries.iter().all(|entry| entry.worktrees.is_empty())) {
        let said = if shell.repos_dirty_only { "No dirty worktrees." } else { "No repositories." };
        return div().child(bar).child(note(palette, said)).into_any_element();
    }
    let mut rows = div();
    for group in &groups {
        if every {
            let repos = match group.repo_count() {
                0 => "no repositories".to_string(),
                1 => "1 repository".to_string(),
                count => format!("{count} repositories"),
            };
            let current = snapshot.selected_project == Some(group.project.id);
            rows = rows.child(section_label(
                palette,
                "folder",
                &group.project.name,
                &if current { format!("{repos} · current") } else { repos },
            ));
        }
        for entry in &group.entries {
            let (project, repo) = (group.project.id, entry.repo.name.clone());
            let count = entry.worktrees.len();
            let pinned = entry.repo.pinned;
            let pin = Act::Repos(crate::repos::ReposAct::Pin { project, name: repo.clone(), pinned: !pinned });
            rows = rows.child(
                div()
                    .flex()
                    .items_center()
                    .gap(pt(6.0))
                    .mt(pt(6.0))
                    .mb(pt(2.0))
                    .px(pt(8.0))
                    .py(pt(3.0))
                    .rounded(pt(6.0))
                    .bg(palette.accent.opacity(0.14))
                    .child(icon("box").size(pt(12.0)).text_color(palette.accent))
                    .child(div().min_w_0().truncate().text_size(pt(12.5)).font_weight(FontWeight::SEMIBOLD).child(entry.repo.name.clone()))
                    .child(div().flex_1())
                    .child(div().text_size(pt(10.5)).text_color(palette.secondary()).child(if count == 1 {
                        "1 worktree".to_string()
                    } else {
                        format!("{count} worktrees")
                    }))
                    .child(
                        crate::controls::icon_button_tinted(
                            palette,
                            SharedString::from(format!("bar-pin-{project}-{repo}")),
                            if pinned { "pin-fill" } else { "pin" },
                            12.0,
                            pinned.then_some(palette.accent),
                        )
                        .tip(palette, if pinned { "Unpin from the top" } else { "Pin to the top" })
                        .on_click(click(pin, cx)),
                    )
                    .child(
                        crate::controls::icon_button_tinted(
                            palette,
                            SharedString::from(format!("bar-new-worktree-{project}-{repo}")),
                            "plus",
                            12.0,
                            Some(palette.accent),
                        )
                        .tip(palette, "New worktree of this repository\nA pod with it alone picked")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run(Act::Sheet(crate::sheets::SheetAct::NewPodWith { project, repo: repo.clone() }), window, cx)
                        })),
                    ),
            );
            for worktree in &entry.worktrees {
                rows = rows.child(worktree_row(shell, worktree, false, cx));
            }
        }
    }
    div().child(bar).child(list("bar-repos", rows)).into_any_element()
}

fn content(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    match shell.menu_bar.section {
        MainView::Pods => pods(shell, cx),
        MainView::Repos => repos(shell, cx),
        // No commit timeline at this width: the window has it, and the deploys with it.
        MainView::GitOps => crate::gitops::menu_bar_section(shell, cx),
        // The charts, sessions and per-model breakdowns need room the popover does not have.
        // Figures of one width, so a changing number does not move its neighbours.
        MainView::SiliconBurn => div().tabular().child(crate::burn::menu_bar_section(shell, cx)).into_any_element(),
        MainView::Grotto => crate::grotto::menu_bar_section(shell, cx),
        MainView::PulseDeck => div().tabular().child(crate::pulse::menu_bar_section(shell, cx)).into_any_element(),
        // The docked apps live in the window: each one's own window is kept over the tab there.
        MainView::DockedApps => {
            let mut body = in_the_window(
                shell,
                MainView::DockedApps,
                "Docked apps keep their own windows over the Docked Apps tab in the main window.",
                cx,
            )
            .text_color(palette.text());
            for app in &shell.docked.settings.apps {
                let id = app.id().to_string();
                let running = shell.docked.running.contains(&id);
                body = body.child(
                    row(palette, SharedString::from(format!("bar-docked-{id}")))
                        .flex_row()
                        .items_center()
                        .gap(pt(8.0))
                        .h(pt(28.0))
                        .px(pt(8.0))
                        .text_size(pt(12.5))
                        .child(div().flex_none().size(pt(6.0)).rounded_full().bg(if running {
                            palette.green()
                        } else {
                            palette.primary(0.15)
                        }))
                        .child(format!("Show {} in the Window", app.name))
                        .on_click(click(Act::MenuBar(MenuBarAct::ShowDocked(id)), cx)),
                );
            }
            body.into_any_element()
        }
    }
}

fn footer(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let button = |id: &'static str, glyph: &'static str, title: &'static str| {
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(6.0))
            .h(pt(28.0))
            .px(pt(9.0))
            .rounded(pt(6.0))
            .text_size(pt(12.5))
            .cursor_pointer()
            .hover(|style| style.bg(palette.primary(0.08)))
            .child(icon(glyph).size(pt(12.0)).text_color(palette.secondary()))
            .child(title)
    };
    div()
        .flex()
        .items_center()
        .p(pt(6.0))
        .child(
            button("bar-open", "window", "Open Baboon.sh")
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::MenuBar(MenuBarAct::ShowWindow), window, cx))),
        )
        .child(div().flex_1())
        .child(
            button("bar-quit", "power", "Quit Baboon.sh")
                .tip(palette, "Exit completely\n⌘Q in the window only hides it to the menu bar")
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::MenuBar(MenuBarAct::QuitCompletely), window, cx))),
        )
}

/// The whole panel, as wide as `WIDTH` and as tall as what it holds.
pub fn panel(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let section = shell.menu_bar.section;
    let mut column = div().relative().flex().flex_col().w(pt(WIDTH)).text_color(palette.text());
    column = column.child(header(shell, cx)).child(divider(palette));
    if let Some(band) = attention_band(shell, cx) {
        column = column.child(band).child(divider(palette));
    }
    if let Some(activity) = activity(shell, cx) {
        column = column.child(activity).child(divider(palette));
    }
    column = column.child(switcher(shell, cx));
    if shell.snapshot.projects.is_empty() && section.needs_project() {
        column = column.child(note(palette, "Create a project in the main window to get started."));
    } else {
        if section.needs_project() {
            column = column
                .child(
                    div()
                        .flex()
                        .gap(pt(8.0))
                        .px(pt(12.0))
                        .pb(pt(8.0))
                        .child(wide_button("bar-new-pod", "plus-circle", "New Pod", palette.accent).on_click(
                            cx.listener(|this, _, window, cx| this.run(Act::Sheet(crate::sheets::SheetAct::NewPod(None)), window, cx)),
                        ))
                        .child(
                            wide_button("bar-refresh", "refresh", "Refresh", palette.secondary())
                                .on_click(cx.listener(|this, _, window, cx| this.run(Act::Refresh, window, cx))),
                        ),
                )
                .child(divider(palette));
        }
        column = column.child(div().bg(palette.primary(0.03)).child(content(shell, cx)));
    }
    column.child(divider(palette)).child(footer(shell, cx))
}

/// The panel as the content of a window of its own: drawn by the shell, redrawn when it changes.
pub struct Root {
    shell: gpui::Entity<Shell>,
}

impl Root {
    pub fn new(shell: gpui::Entity<Shell>, cx: &mut Context<Self>) -> Root {
        cx.observe(&shell, |_, _, cx| cx.notify()).detach();
        Root { shell }
    }

    pub fn shell(&self) -> &gpui::Entity<Shell> {
        &self.shell
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.shell.update(cx, |shell, cx| alone(shell, true, window, cx))
    }
}

/// The agents that finished while the user was elsewhere, under the panel's head where the eye
/// lands: a click opens the one clicked, in the window, which clears its mark.
fn attention_band(shell: &Shell, cx: &mut Context<Shell>) -> Option<Div> {
    let palette = &shell.palette;
    let events = &shell.snapshot.attention;
    if events.is_empty() {
        return None;
    }
    let now = baboon_core::time::now_seconds();
    let mut band = div().flex().flex_col().gap(pt(4.0)).px(pt(12.0)).py(pt(8.0)).bg(palette.accent.opacity(0.10)).child(
        div()
            .flex()
            .items_center()
            .gap(pt(6.0))
            .child(
                div()
                    .flex_none()
                    .px(pt(6.0))
                    .rounded_full()
                    .bg(palette.accent)
                    .text_color(palette.editor)
                    .text_size(pt(11.0))
                    .font_weight(FontWeight::BOLD)
                    .tabular()
                    .child(events.len().to_string()),
            )
            .child(div().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).child(if events.len() == 1 {
                "agent is waiting for you"
            } else {
                "agents are waiting for you"
            })),
    );
    for event in events.iter().take(4) {
        let title = if event.title.is_empty() { "Untitled session".to_string() } else { event.title.clone() };
        band = band.child(
            row(palette, SharedString::from(format!("bar-attention-{}", event.session_id)))
                .flex_row()
                .items_center()
                .gap(pt(7.0))
                .px(pt(4.0))
                .py(pt(3.0))
                .child(crate::workbench::sidebar::provider_mark(event.provider, 13.0))
                .child(div().flex().flex_col().min_w_0().child(div().truncate().text_size(pt(13.0)).child(title)).child(
                    div().truncate().text_size(pt(11.0)).text_color(palette.secondary()).child(crate::alerts::line(shell, event, now)),
                ))
                .on_click(click(crate::alerts::open(event), cx)),
        );
    }
    if events.len() > 4 {
        band = band.child(div().text_size(pt(11.0)).text_color(palette.secondary()).child(format!("+{} more", events.len() - 4)));
    }
    Some(band)
}

/// The panel filling a window, with the menu that was opened in it.
pub(crate) fn alone(shell: &Shell, own_window: bool, window: &mut Window, cx: &mut Context<Shell>) -> AnyElement {
    window.set_rem_size(gpui::px(16.0 * shell.snapshot.zoom as f32));
    let palette = shell.palette.clone();
    let menu = shell.menu.as_ref().filter(|_| !own_window || shell.menu_bar.menu_here);
    div()
        .id("menu-bar-panel")
        .relative()
        .size_full()
        .child(crate::backdrop::backdrop(&palette))
        .child(panel(shell, cx))
        .children(menu.map(|menu| crate::menu::overlay(menu, &palette, cx)))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_seen_outside_the_window_does_not_bring_the_window_forward() {
        // Cursor's windows, a terminal, the Finder, the clipboard and a refresh need no window.
        for act in [
            Act::Refresh,
            Act::OpenInCursor(vec!["/w".into()]),
            Act::Activate(vec!["/w".into()]),
            Act::OpenInTerminal(vec!["/w".into()]),
            Act::Pod(PodAct::Windows { paths: vec!["/w".into()], what: WindowsMove::Minimize }),
            Act::Pod(PodAct::Reveal(vec!["/w".into()])),
            Act::CopyText("x".into()),
            Act::MenuBar(MenuBarAct::Section(MainView::Repos)),
            // What is under way is listed in the panel, and answered there.
            Act::Sheet(crate::sheets::SheetAct::ClearFinished),
            Act::Repos(crate::repos::ReposAct::Pin { project: uuid::Uuid::nil(), name: "acme".into(), pinned: true }),
        ] {
            assert!(is_quiet(&act), "{act:?}");
        }
        // A pod opened, a sheet, the settings, a page: those are the window's.
        for act in [
            Act::OpenPod { project: uuid::Uuid::nil(), slug: "a".into() },
            Act::OpenWorktree { path: "/w".into() },
            Act::Sheet(crate::sheets::SheetAct::NewPod(None)),
            Act::Settings(crate::settings::SettingsAct::Open(None)),
            Act::MenuBar(MenuBarAct::ShowWindow),
            Act::MenuBar(MenuBarAct::ShowInWindow(MainView::GitOps)),
            // Quitting may have a question to ask about unsaved files, and asks it there.
            Act::MenuBar(MenuBarAct::QuitCompletely),
        ] {
            assert!(!is_quiet(&act), "{act:?}");
        }
    }
}

//! Git Ops: where each repository's default branch stands against what is deployed, read from
//! GitHub Actions, and the button that ships it.
//!
//! A repository's timeline is read off the interface's thread and off the engine's worker
//! (the read waits on GitHub): the worker hands out a client, a background thread asks, and
//! the answer goes back to the engine, which keeps the last good timeline when one fails.
//! While the page shows a repository it is read again on a pace set by what it shows — every
//! few seconds while a deploy is being listed, a quarter of a minute while one runs, a minute
//! otherwise.

use crate::controls::{card, empty_state, icon_button, icon_button_tinted, pill_button};
use crate::icons::icon;
use crate::menu::MenuItem;
use crate::page_type::PageType;
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use crate::workbench::sidebar::metrics;
use baboon_core::deployments::{self, CommitRow, Env, EnvDeploy, Health, Level, RepoDeployState, Target};
use baboon_server::api::DeployBoard;
use gpui::{div, prelude::*, AnyElement, Context, Div, FontWeight, Hsla, SharedString, Window};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq)]
pub enum GitOpsAct {
    /// Shows one repository's deploys.
    Show(String),
    Refresh,
    /// Asks before shipping: the confirmation names the workflow and the branch.
    AskDeploy {
        app: String,
        env: Env,
    },
    Deploy {
        repo: String,
        app: String,
        env: Env,
    },
    DismissProblem,
    /// Folds one of the sidebar's groups, or opens it again.
    ToggleGroup(&'static str),
    /// Pins a repository to the front of the tabs (and the top of the Repositories list), or
    /// lets it sort with the others again.
    Pin {
        repo: String,
        pinned: bool,
    },
}

#[derive(Default)]
pub struct GitOpsView {
    /// The Pull Requests list is on show rather than a repository's deploys.
    pub pulls: bool,
    /// The repository chosen, when it is still one of the page's.
    pub repo: Option<String>,
    pub board: DeployBoard,
    /// Slugs being read now.
    pub loading: HashSet<String>,
    /// When each slug was last asked for.
    pub asked: HashMap<String, f64>,
    /// A deploy GitHub refused, in its words.
    pub problem: Option<String>,
    /// The sidebar's groups folded shut, by key.
    pub collapsed: HashSet<&'static str>,
    /// The clock the ages are measured against; a test fixes it.
    pub now: Option<f64>,
}

impl GitOpsView {
    pub fn now(&self) -> f64 {
        self.now.unwrap_or_else(baboon_core::time::now_seconds)
    }

    /// The repository on show: the one chosen, else the first.
    pub fn shown(&self) -> Option<&(String, String)> {
        self.repo.as_ref().and_then(|chosen| self.board.repos.iter().find(|(name, _)| name == chosen)).or_else(|| self.board.repos.first())
    }

    pub fn state(&self, slug: &str) -> Option<&RepoDeployState> {
        self.board.states.get(slug)
    }

    /// Whether the repository on show has a deploy on its way, whose chip counts the seconds.
    pub fn ticking(&self) -> bool {
        self.shown().and_then(|(_, slug)| self.state(slug)).is_some_and(RepoDeployState::is_deploying)
    }

    /// The first repository with a deploy on its way, by name.
    pub fn deploying_repo(&self) -> Option<&str> {
        self.board.repos.iter().find(|(_, slug)| self.state(slug).is_some_and(RepoDeployState::is_deploying)).map(|(name, _)| name.as_str())
    }

    /// How long a timeline may stand before it is read again.
    fn pace(&self, slug: &str) -> f64 {
        match self.state(slug) {
            Some(have) if have.is_awaiting_run() => 5.0,
            Some(have) if have.is_deploying() => 15.0,
            _ => 60.0,
        }
    }
}

impl Shell {
    /// Brings the page's list up to date and reads the shown repository when it is due.
    pub fn refresh_gitops(&mut self, force: bool, cx: &mut Context<Self>) {
        if !self.has_engine() {
            return;
        }
        self.ask_then(
            cx,
            |api| api.deploy_board(),
            move |shell, board, cx| {
                shell.gitops.board = board;
                cx.notify();
                let Some((name, slug)) = shell.gitops.shown().cloned() else { return };
                let now = shell.gitops.now();
                let due = shell.gitops.asked.get(&slug).is_none_or(|last| now - last >= shell.gitops.pace(&slug));
                if shell.gitops.loading.contains(&slug) || !(force || due) {
                    return;
                }
                shell.gitops.loading.insert(slug.clone());
                shell.gitops.asked.insert(slug.clone(), now);
                shell.ask_then(
                    cx,
                    move |api| api.deploy_reader(&name),
                    move |shell, reader, cx| {
                        let Some((slug, github)) = reader else {
                            // The repository left the page between the two questions.
                            shell.gitops.loading.clear();
                            return;
                        };
                        cx.spawn(async move |this, cx| {
                            let asked = slug.clone();
                            let read = cx
                                .background_executor()
                                .spawn(async move {
                                    match github {
                                        Ok(client) => {
                                            deployments::repo_state(&client, &asked, baboon_core::time::now_seconds()).map_err(Err)
                                        }
                                        Err(why) => Err(Ok(why)),
                                    }
                                })
                                .await;
                            let _ = this.update(cx, |shell: &mut Shell, cx| {
                                let kept = slug.clone();
                                shell.ask_then(
                                    cx,
                                    move |api| {
                                        match read {
                                            Ok(state) => api.take_deployments(&kept, Ok(state)),
                                            Err(Err(error)) => api.take_deployments(&kept, Err(error)),
                                            // No client at all: said as it is.
                                            Err(Ok(why)) => api.engine.take_deployments(&kept, Err(why), baboon_core::time::now_seconds()),
                                        }
                                        api.deploy_board()
                                    },
                                    move |shell, board, cx| {
                                        shell.gitops.board = board;
                                        shell.gitops.loading.remove(&slug);
                                        cx.notify();
                                    },
                                );
                            });
                        })
                        .detach();
                    },
                );
            },
        );
    }

    pub fn gitops_act(&mut self, act: GitOpsAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            GitOpsAct::Show(name) => {
                self.gitops.pulls = false;
                self.gitops.repo = Some(name);
                self.refresh_gitops(false, cx);
            }
            GitOpsAct::Refresh => {
                self.refresh_gitops(true, cx);
                self.refresh_pulls(true, cx);
            }
            GitOpsAct::AskDeploy { app, env } => {
                let Some((repo, slug)) = self.gitops.shown().cloned() else { return };
                let Some(state) = self.gitops.state(&slug) else { return };
                let Some(deploy) = state.targets.iter().find(|target| target.app == app).and_then(|target| target.deploy(env)) else {
                    return;
                };
                let items = vec![
                    MenuItem::Header(format!("Deploy {} to {} for {app}?", state.default_branch, env.label())),
                    MenuItem::Header(format!("Dispatches “{}” on {}.", deploy.workflow_name, state.default_branch)),
                    MenuItem::action(format!("Deploy to {}", env.label()), Act::GitOps(GitOpsAct::Deploy { repo, app, env })),
                ];
                // Asked where the button was pressed: in the menu bar's panel, there.
                self.open_panel_menu(window, items, cx);
                return;
            }
            GitOpsAct::Deploy { repo, app, env } => {
                self.gitops.problem = None;
                self.ask_then(
                    cx,
                    move |api| (api.deploy(&repo, &app, env), api.deploy_board()),
                    |shell, (done, board), cx| {
                        shell.gitops.board = board;
                        shell.gitops.problem = done.err();
                        cx.notify();
                    },
                );
            }
            GitOpsAct::DismissProblem => self.gitops.problem = None,
            GitOpsAct::ToggleGroup(key) => {
                if !self.gitops.collapsed.remove(key) {
                    self.gitops.collapsed.insert(key);
                }
            }
            GitOpsAct::Pin { repo, pinned } => {
                let Some(project) = self.snapshot.selected_project else { return };
                // The tabs are in the new order as soon as the pin is written.
                self.ask_then(
                    cx,
                    move |api| {
                        api.engine.set_repo_pinned(project, &repo, pinned);
                        api.deploy_board()
                    },
                    |shell, board, cx| {
                        shell.gitops.board = board;
                        cx.notify();
                    },
                );
            }
        }
        cx.notify();
    }

    /// Whether one of the selected project's repositories is pinned.
    pub fn repo_is_pinned(&self, name: &str) -> bool {
        self.snapshot.selected().is_some_and(|project| project.repos.iter().any(|repo| repo.name == name && repo.pinned))
    }

    /// A repository tab's right-click, the same in the window and the menu bar: pin or unpin
    /// it, its pages on GitHub, and the copy of it on this Mac.
    pub fn gitops_tab_menu(&self, name: &str, slug: &str) -> Vec<MenuItem> {
        let pinned = self.repo_is_pinned(name);
        let url = self.gitops.state(slug).map(|state| state.repo_url.clone()).unwrap_or_else(|| format!("https://github.com/{slug}"));
        let mut items = vec![
            MenuItem::action(
                if pinned { "Unpin" } else { "Pin to Front" },
                Act::GitOps(GitOpsAct::Pin { repo: name.to_string(), pinned: !pinned }),
            ),
            MenuItem::Separator,
            MenuItem::action(format!("Open {slug} on GitHub"), Act::OpenUrl(url.clone())),
            MenuItem::action("Open Actions on GitHub", Act::OpenUrl(format!("{url}/actions"))),
        ];
        if let Some(project) = self.snapshot.selected() {
            let path = project.repo_path(name);
            items.push(MenuItem::Separator);
            items.push(MenuItem::action("Reveal the Checkout in Finder", Act::RevealInFinder(path.clone())));
            items.push(MenuItem::action("Copy Path", Act::CopyText(path)));
        }
        items
    }
}

// MARK: Drawing

fn env_tint(palette: &Palette, env: Env) -> Hsla {
    match env {
        Env::Int => palette.blue(),
        Env::Prod => palette.green(),
    }
}

fn ago(now: f64, then: f64) -> String {
    match crate::graph::ago(now as i64, then as i64).as_str() {
        "now" => "just now".into(),
        other => format!("{other} ago"),
    }
}

/// "INT", or "Web · PROD" on a commit of a repository with several apps.
fn env_badge(palette: &Palette, env: Env, app: Option<&str>, healthy: bool, deploying: bool) -> Div {
    let white = gpui::white();
    let dot = || div().flex_none().size(pt(5.0)).rounded_full().bg(white);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(4.0))
        .px(pt(6.0))
        .py(pt(2.0))
        .rounded(pt(4.0))
        .bg(env_tint(palette, env).opacity(if deploying { 0.65 } else { 1.0 }))
        .text_size(pt(10.5))
        .font_weight(FontWeight::BOLD)
        .text_color(white)
        .when(deploying, |this| this.child(dot()))
        .children(app.map(|app| format!("{app} ·")))
        .child(env.label())
        .when(!healthy, |this| this.child(dot().border_1().border_color(palette.red())))
}

fn chip(id: String, tint: Hsla, glyph: Option<&'static str>, text: String, url: String, cx: &mut Context<Shell>) -> AnyElement {
    div()
        .id(SharedString::from(id))
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(4.0))
        .px(pt(9.0))
        .py(pt(3.0))
        .rounded_full()
        .bg(tint.opacity(0.15))
        .text_size(pt(11.5))
        .font_weight(FontWeight::MEDIUM)
        .tabular()
        .text_color(tint)
        .cursor_pointer()
        .hover(|style| style.bg(tint.opacity(0.28)))
        .children(glyph.map(|glyph| icon(glyph).size(pt(13.0)).text_color(tint)))
        .child(text)
        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::OpenUrl(url.clone()), window, cx)))
        .into_any_element()
}

/// A clock from when a run began: "0:42", "12:05", "1:02:05".
fn clock(since: f64, now: f64) -> String {
    let seconds = (now - since).max(0.0) as i64;
    if seconds >= 3600 {
        return format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60);
    }
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// What is happening to an environment now: starting, queued or deploying with a clock, just
/// landed, or the newest run failed. Nothing while all is quiet.
fn status_chip(palette: &Palette, deploy: &EnvDeploy, repo_url: &str, now: f64, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let url = deploy.latest_run_url.clone().unwrap_or_else(|| repo_url.to_string());
    let id = format!("deploy-status-{}", deploy.id());
    if deploy.is_deploying() {
        let word = match deploy.latest_status {
            Health::Dispatched => "starting",
            Health::Queued => "queued",
            _ => "deploying",
        };
        let mut text = word.to_string();
        if let Some(since) = deploy.latest_run_at {
            text.push_str(&format!(" {}", clock(since, now)));
        }
        if let Some(short) = deploy.latest_short_sha().filter(|_| deploy.latest_sha != deploy.sha) {
            text.push_str(&format!(" {short}"));
        }
        return Some(chip(id, palette.orange(), Some("clock"), text, url, cx));
    }
    if deploy.is_failing() {
        return Some(chip(id, palette.red(), Some("warning"), "last run failed".into(), url, cx));
    }
    let landed = deploy.latest_finished_at.filter(|_| deploy.landed_recently(now))?;
    Some(chip(id, palette.green(), Some("check"), format!("deployed {}", ago(now, landed)), url, cx))
}

fn deploy_button(id: String, title: String, glyph: &'static str, tint: Hsla, app: &str, env: Env, cx: &mut Context<Shell>) -> AnyElement {
    let app = app.to_string();
    crate::controls::tinted_button(id, Some(glyph), title, tint)
        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::GitOps(GitOpsAct::AskDeploy { app: app.clone(), env }), window, cx)))
        .into_any_element()
}

fn env_row(palette: &Palette, env: Env, deploy: Option<&EnvDeploy>, state: &RepoDeployState, now: f64, cx: &mut Context<Shell>) -> Div {
    let mut row = div().flex().items_center().gap(pt(8.0)).w_full().px(pt(14.0)).py(pt(8.0)).text_size(pt(12.5)).child(env_badge(
        palette,
        env,
        None,
        !deploy.is_some_and(EnvDeploy::is_failing),
        false,
    ));
    match deploy.and_then(|deploy| Some((deploy.sha.clone()?, deploy.short_sha()?))) {
        Some((sha, short)) => {
            let url = format!("{}/commit/{sha}", state.repo_url);
            row = row.child(
                div()
                    .id(SharedString::from(format!("deployed-sha-{}-{}", deploy.map(EnvDeploy::id).unwrap_or_default(), env.raw())))
                    .font_family(crate::terminal::FONT)
                    .cursor_pointer()
                    .hover(|style| style.text_color(palette.accent))
                    .child(short)
                    .on_click(cx.listener(move |this, _, window, cx| this.run(Act::OpenUrl(url.clone()), window, cx))),
            );
        }
        None => row = row.child(div().font_family(crate::terminal::FONT).text_color(palette.tertiary()).child("not deployed")),
    }
    if let Some(behind) = deploy.and_then(|deploy| deploy.behind_by) {
        row = row.child(if behind == 0 {
            div().font_weight(FontWeight::MEDIUM).text_color(palette.green()).child("latest")
        } else {
            div().text_color(palette.secondary()).child(format!("{behind} behind"))
        });
    } else if deploy.is_some_and(|deploy| deploy.sha.is_some()) {
        row = row.child(div().text_color(palette.tertiary()).child("older than the window"));
    }
    if let Some(at) = deploy.and_then(|deploy| deploy.deployed_at) {
        row = row.child(div().text_color(palette.tertiary()).child(ago(now, at)));
    }
    if let Some(deploy) = deploy {
        row = row.children(status_chip(palette, deploy, &state.repo_url, now, cx));
    }
    row = row.child(div().flex_1());
    if let Some(deploy) = deploy {
        row = row.child(deploy_button(
            format!("deploy-{}", deploy.id()),
            "Deploy".into(),
            "send",
            env_tint(palette, env),
            &deploy.app,
            env,
            cx,
        ));
    }
    row
}

fn target_card(palette: &Palette, target: &Target, state: &RepoDeployState, now: f64, cx: &mut Context<Shell>) -> Div {
    let mut head = div()
        .flex()
        .items_center()
        .gap(pt(8.0))
        .w_full()
        .px(pt(14.0))
        .py(pt(10.0))
        .child(div().flex_1().min_w_0().truncate().text_size(pt(14.0)).font_weight(FontWeight::SEMIBOLD).child(target.app.clone()));
    match target.int_ahead_of_prod {
        Some(ahead) if ahead > 0 && target.prod.is_some() => {
            head = head.child(deploy_button(
                format!("ship-{}", target.app),
                format!("{ahead} to ship"),
                "arrow-up",
                palette.orange(),
                &target.app,
                Env::Prod,
                cx,
            ));
        }
        Some(0) => {
            head = head.child(div().text_size(pt(12.5)).font_weight(FontWeight::MEDIUM).text_color(palette.green()).child("in sync"))
        }
        _ => {}
    }
    card(palette, 12.0)
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .child(head)
        .child(crate::controls::divider(palette))
        .child(env_row(palette, Env::Int, target.int.as_ref(), state, now, cx))
        .child(div().pl(pt(14.0)).child(crate::controls::divider(palette)))
        .child(env_row(palette, Env::Prod, target.prod.as_ref(), state, now, cx))
}

/// A lane per app down the timeline: where prod sits, where int sits, and what waits above.
struct Lane {
    int: Option<usize>,
    prod: Option<usize>,
    int_healthy: bool,
    prod_healthy: bool,
    int_heading: Option<usize>,
    prod_heading: Option<usize>,
}

fn lanes(state: &RepoDeployState) -> Vec<Lane> {
    // Where a deploy in flight is heading, when that is not where the environment already is.
    let heading = |deploy: Option<&EnvDeploy>| {
        deploy.filter(|deploy| deploy.is_deploying() && deploy.latest_sha != deploy.sha).and_then(|deploy| deploy.latest_behind_by)
    };
    state
        .targets
        .iter()
        .map(|target| Lane {
            int: target.int.as_ref().and_then(|deploy| deploy.behind_by),
            prod: target.prod.as_ref().and_then(|deploy| deploy.behind_by),
            // Red means a deploy failed, not that one is merely in flight.
            int_healthy: !target.int.as_ref().is_some_and(EnvDeploy::is_failing),
            prod_healthy: !target.prod.as_ref().is_some_and(EnvDeploy::is_failing),
            int_heading: heading(target.int.as_ref()),
            prod_heading: heading(target.prod.as_ref()),
        })
        .collect()
}

fn lane_width(state: &RepoDeployState) -> f32 {
    let widest = state.targets.iter().map(|target| target.app.chars().count()).max().unwrap_or(0) as f32 * 6.4 + 14.0;
    widest.clamp(34.0, if state.targets.len() > 3 { 44.0 } else { 104.0 })
}

#[allow(clippy::too_many_arguments)]
fn commit_row(
    palette: &Palette,
    commit: &CommitRow,
    index: usize,
    lanes: &[Lane],
    width: f32,
    show_app: bool,
    now: f64,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let mut row = div()
        .id(SharedString::from(format!("deploy-commit-{}", commit.sha)))
        .flex()
        .items_center()
        .w_full()
        .h(pt(30.0))
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.06)));
    for lane in lanes {
        // Everything at or below prod is live; at or below int is staged; the rest waits.
        let rail = if lane.prod.is_some_and(|at| index >= at) {
            env_tint(palette, Env::Prod).opacity(0.75)
        } else if lane.int.is_some_and(|at| index >= at) {
            env_tint(palette, Env::Int).opacity(0.7)
        } else {
            palette.primary(0.12)
        };
        // Cut out of the rail in the page's own colour, not a card's.
        let page = palette.background.first().copied().unwrap_or(palette.surface);
        let filled = |tint: Hsla| div().absolute().size(pt(11.0)).rounded_full().bg(tint).border_2().border_color(page);
        let hollow = |tint: Hsla| div().absolute().size(pt(11.0)).rounded_full().bg(page).border_2().border_color(tint);
        let node = if lane.prod == Some(index) {
            Some(filled(if lane.prod_healthy { env_tint(palette, Env::Prod) } else { palette.red() }))
        } else if lane.int == Some(index) {
            Some(filled(if lane.int_healthy { env_tint(palette, Env::Int) } else { palette.red() }))
        } else if lane.prod_heading == Some(index) {
            Some(hollow(env_tint(palette, Env::Prod)))
        } else if lane.int_heading == Some(index) {
            Some(hollow(env_tint(palette, Env::Int)))
        } else {
            None
        };
        row = row.child(
            div()
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(pt(width))
                .h_full()
                .child(div().w(pt(4.0)).h_full().bg(rail))
                .children(node),
        );
    }
    let mut text = div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(pt(8.0))
        .pl(pt(12.0))
        .pr(pt(8.0))
        .text_size(pt(12.5))
        .child(div().flex_none().font_family(crate::terminal::FONT).text_color(palette.secondary()).child(commit.short_sha()));
    for marker in &commit.markers {
        text = text.child(env_badge(palette, marker.env, show_app.then_some(marker.app.as_str()), marker.healthy, marker.deploying));
    }
    text = text.child(div().flex_1().min_w_0().truncate().child(commit.message.lines().next().unwrap_or_default().to_string()));
    if let Some(author) = commit.author() {
        text = text.child(
            div().flex_none().max_w(pt(140.0)).truncate().text_size(pt(11.0)).text_color(palette.tertiary()).child(author.to_string()),
        );
    }
    if let Some(at) = commit.committed_at {
        text = text.child(div().flex_none().text_size(pt(11.0)).text_color(palette.tertiary()).child(ago(now, at)));
    }
    let url = commit.url.clone();
    row.child(text).on_click(cx.listener(move |this, _, window, cx| this.run(Act::OpenUrl(url.clone()), window, cx))).into_any_element()
}

fn timeline(palette: &Palette, state: &RepoDeployState, now: f64, cx: &mut Context<Shell>) -> Div {
    let lanes = lanes(state);
    let width = lane_width(state);
    let legend = |tint: Hsla, label: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(pt(5.0))
            .child(div().size(pt(8.0)).rounded_full().bg(tint))
            .child(div().text_size(pt(11.0)).text_color(palette.tertiary()).child(label))
    };
    let mut head = div().flex().flex_none().items_center().w_full().px(pt(20.0)).py(pt(6.0));
    for target in &state.targets {
        head = head.child(
            div()
                .flex_none()
                .w(pt(width))
                .truncate()
                .text_center()
                .text_size(pt(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.secondary())
                .child(target.app.clone()),
        );
    }
    head = head
        .child(
            div()
                .pl(pt(12.0))
                .font_family(crate::terminal::FONT)
                .text_size(pt(11.0))
                .text_color(palette.tertiary())
                .child(state.default_branch.clone()),
        )
        .child(div().flex_1());
    if !lanes.is_empty() {
        head = head.child(
            div()
                .flex()
                .gap(pt(12.0))
                .child(legend(env_tint(palette, Env::Prod).opacity(0.75), "in prod"))
                .child(legend(env_tint(palette, Env::Int).opacity(0.7), "in int"))
                .child(legend(palette.primary(0.12), "pending")),
        );
    }
    let mut rows = div().flex().flex_col().w_full().px(pt(20.0)).py(pt(8.0));
    for (index, commit) in state.commits.iter().enumerate() {
        rows = rows.child(commit_row(palette, commit, index, &lanes, width, state.targets.len() > 1, now, cx));
    }
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(head)
        .child(crate::controls::divider(palette))
        .child(div().id("deploy-timeline").flex_1().min_h_0().w_full().overflow_y_scroll().child(rows))
}

fn banner(palette: &Palette, level: Level, message: &str, dismiss: Option<AnyElement>) -> Div {
    let (tint, glyph) = banner_look(palette, level);
    div()
        .flex()
        .flex_none()
        .items_start()
        .gap(pt(8.0))
        .w_full()
        .px(pt(20.0))
        .py(pt(8.0))
        .bg(tint.opacity(0.1))
        .border_b_1()
        .border_color(palette.primary(0.1))
        .text_size(pt(12.5))
        .child(div().flex_none().pt(pt(2.0)).child(icon(glyph).size(pt(13.0)).text_color(tint)))
        .child(div().flex_1().min_w_0().text_color(palette.secondary()).child(message.to_string()))
        .children(dismiss)
}

fn banner_look(palette: &Palette, level: Level) -> (Hsla, &'static str) {
    match level {
        Level::Error => (palette.red(), "warning"),
        Level::Warning => (palette.orange(), "warning"),
        Level::Info => (palette.blue(), "info"),
    }
}

/// What the sidebar's head says: how many pull requests are open, and how many repositories
/// have a deploy on its way.
fn sidebar_summary(open: usize, deploying: usize) -> String {
    let pulls = if open == 1 { "1 pull request open".to_string() } else { format!("{open} pull requests open") };
    if deploying == 0 {
        pulls
    } else {
        format!("{pulls} · {deploying} deploying")
    }
}

/// A row of the sidebar, and a group's head: one line.
const ROW: f32 = 26.0;

fn sidebar(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.gitops;
    let shown = view.shown().map(|(name, _)| name.clone()).filter(|_| !view.pulls);
    let pulls = &shell.pulls;
    // Every row is one line under its group's head, its glyph in a column of its own.
    let base = |id: SharedString, glyph: &'static str, selected: bool, lit: bool| {
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(8.0))
            .w_full()
            .h(pt(ROW))
            .pl(pt(8.0 + metrics::INDENT))
            .pr(pt(6.0))
            .rounded(pt(metrics::CORNER))
            .cursor_pointer()
            .when(selected, |this| this.bg(crate::controls::selection(palette)))
            .when(!selected, |this| this.hover(|style| style.bg(palette.primary(0.07))))
            .child(div().flex().flex_none().justify_center().w(pt(16.0)).child(icon(glyph).size(pt(13.0)).text_color(if selected || lit {
                palette.accent
            } else {
                palette.secondary()
            })))
    };
    let scope_row = |id: SharedString, glyph: &'static str, title: SharedString, count: usize, selected: bool, unseen: bool| {
        base(id, glyph, selected, unseen)
            .child(div().flex_1().min_w_0().truncate().child(title))
            .when(unseen, |this| this.child(crate::motion::mark(shell)))
            .when(count > 0, |this| this.child(crate::pulls::ask_count(palette, count, unseen)))
    };
    let reviews = pulls.board.mode == baboon_core::review_settings::Mode::Review;
    // A group's head: its glyph, its name, a count, and a chevron; the whole strip folds it.
    let group_head = |key: &'static str, glyph: &'static str, title: String, count: usize, cx: &mut Context<Shell>| {
        let open = !view.collapsed.contains(key);
        div()
            .id(SharedString::from(format!("gitops-group-{key}")))
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(6.0))
            .w_full()
            .h(pt(ROW))
            .pl(pt(8.0))
            .pr(pt(6.0))
            .rounded(pt(5.0))
            .bg(palette.primary(0.06))
            .text_size(pt(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(palette.secondary())
            .cursor_pointer()
            .hover(|style| style.bg(palette.primary(0.1)))
            .child(icon(glyph).flex_none().size(pt(13.0)).text_color(palette.secondary()))
            .child(div().min_w_0().truncate().child(title.to_uppercase()))
            .when(count > 0, |this| {
                this.child(div().flex_none().font_weight(FontWeight::MEDIUM).text_color(palette.tertiary()).child(count.to_string()))
            })
            .child(div().flex_1())
            .child(icon(if open { "chevron-down" } else { "chevron-right" }).flex_none().size(pt(10.0)).text_color(palette.tertiary()))
            .on_click(cx.listener(move |this, _, window, cx| this.run(Act::GitOps(GitOpsAct::ToggleGroup(key)), window, cx)))
    };
    let deploying = view.board.states.values().filter(|state| state.is_deploying()).count();
    let refresh = div()
        .id("gitops-refresh")
        .group("gitops-refresh")
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(pt(metrics::TWO_LINE_ROW))
        .rounded(pt(metrics::CORNER))
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.07)))
        .child(
            icon("refresh")
                .size(pt(14.0))
                .text_color(palette.secondary())
                .group_hover("gitops-refresh", |style| style.text_color(palette.text())),
        )
        .tip(palette, "Re-read every project's pull requests, and the deploys showing")
        .on_click(cx.listener(|this, _, window, cx| this.run(Act::GitOps(GitOpsAct::Refresh), window, cx)));
    let head = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(8.0))
        .w_full()
        .h(pt(crate::controls::HEAD))
        .pl(pt(16.0))
        .pr(pt(8.0))
        .border_b_1()
        .border_color(palette.primary(0.1))
        .child(
            div()
                .id("gitops-head")
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(pt(8.0))
                .cursor_pointer()
                .child(icon("box").flex_none().size(pt(15.0)).text_color(palette.accent))
                .child(crate::controls::head_titles(palette, "Git Ops", Some(sidebar_summary(pulls.board.open_all, deploying).into())))
                .tip(palette, "What is open and what is shipping, across every project")
                // To what is on its way, else to everything open.
                .on_click(cx.listener(|this, _, window, cx| {
                    let act = match this.gitops.deploying_repo() {
                        Some(name) => Act::GitOps(GitOpsAct::Show(name.to_string())),
                        None => Act::Pulls(crate::pulls::PullsAct::Show { all: true }),
                    };
                    this.run(act, window, cx)
                })),
        )
        .child(refresh);
    let mut list = div()
        .id("gitops-sidebar")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap(pt(1.0))
        .px(pt(8.0))
        .pt(pt(6.0))
        .pb(pt(20.0))
        .overflow_y_scroll()
        .child(group_head("pullRequests", "pull-request", "Pull Requests".into(), pulls.board.open_all, cx).tip(
            palette,
            "Every pull request your pods opened, whichever project it is in: what is open, who it waits for,\nand the pod, ticket and worktree behind it.",
        ));
    let framed = |list: gpui::Stateful<Div>| {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(pt(shell.split_width(crate::splits::Split::GitOps, f32::INFINITY)))
            .h_full()
            .bg(palette.surface.opacity(0.6))
            .child(head)
            .child(list)
    };
    if !view.collapsed.contains("pullRequests") {
        list = list.child(
            scope_row(
                "gitops-review-requests".into(),
                "sparkle-search",
                "Review requests".into(),
                pulls.board.asks,
                view.pulls && reviews,
                pulls.board.unseen > 0,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.run(Act::Pulls(crate::pulls::PullsAct::Mode(baboon_core::review_settings::Mode::Review)), window, cx);
                this.run(Act::Pulls(crate::pulls::PullsAct::Show { all: true }), window, cx);
            })),
        );
        // Leaving the review queue for a scope goes back to what the account opened.
        let leave = |this: &mut Shell, window: &mut Window, cx: &mut Context<Shell>| {
            if this.pulls.board.mode == baboon_core::review_settings::Mode::Review {
                this.run(Act::Pulls(crate::pulls::PullsAct::Mode(baboon_core::review_settings::Mode::Mine)), window, cx);
            }
        };
        list = list.child(
            scope_row(
                "gitops-pulls-all".into(),
                "layers",
                "All projects".into(),
                pulls.board.open_all,
                view.pulls && pulls.all && !reviews,
                false,
            )
            .tip(palette, "Every project's pull requests in one list")
            .on_click(cx.listener(move |this, _, window, cx| {
                leave(this, window, cx);
                this.run(Act::Pulls(crate::pulls::PullsAct::Show { all: true }), window, cx)
            })),
        );
        // One project alone needs no chooser: the list is the project.
        if pulls.board.open_by_project.len() > 1 {
            let showing = pulls.project.or(shell.snapshot.selected_project);
            for (id, name, open) in &pulls.board.open_by_project {
                let id = *id;
                let selected = view.pulls && !pulls.all && !reviews && showing == Some(id);
                list = list.child(
                    scope_row(SharedString::from(format!("gitops-pulls-{id}")), "folder", name.clone().into(), *open, selected, false)
                        .tip(palette, format!("Only {name}'s pull requests"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            leave(this, window, cx);
                            this.run(Act::Pulls(crate::pulls::PullsAct::ShowProject(id)), window, cx)
                        })),
                );
            }
        }
    }
    // Named for its project when there are several: the group above spans them all.
    let title = match shell.snapshot.selected() {
        Some(project) if shell.snapshot.projects.len() > 1 => format!("Deploys · {}", project.name),
        _ => "Deploys".to_string(),
    };
    list = list.child(div().flex_none().h(pt(8.0))).child(group_head("deploys", "box", title, view.board.repos.len(), cx).tip(
        palette,
        "What each repository's deploy workflows have shipped to which environment,\nand how far behind its default branch each one is.",
    ));
    if view.collapsed.contains("deploys") {
        return framed(list);
    }
    if view.board.repos.is_empty() {
        list = list.child(
            div()
                .pl(pt(8.0 + metrics::INDENT))
                .py(pt(4.0))
                .text_size(pt(12.0))
                .text_color(palette.secondary())
                .child("No repository here has a GitHub origin"),
        );
    }
    for (name, slug) in &view.board.repos {
        let selected = shown.as_deref() == Some(name.as_str());
        let state = view.state(slug);
        let mark = if view.board.errors.contains_key(slug) || state.is_some_and(|state| state.deploys().iter().any(EnvDeploy::is_failing)) {
            Some(palette.red())
        } else if state.is_some_and(RepoDeployState::is_deploying) {
            Some(palette.orange())
        } else {
            None
        };
        let chosen = name.clone();
        list = list.child(
            base(SharedString::from(format!("gitops-repo-{name}")), "box", selected, false)
                .child(div().min_w_0().truncate().child(name.clone()))
                .children(shell.repo_is_pinned(name).then(|| icon("pin-fill").flex_none().size(pt(12.0)).text_color(palette.tertiary())))
                .child(div().flex_1())
                .children(mark.map(|tint| div().flex_none().size(pt(7.0)).rounded_full().bg(tint)))
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::GitOps(GitOpsAct::Show(chosen.clone())), window, cx)))
                .on_mouse_down(gpui::MouseButton::Right, {
                    let (name, slug) = (name.clone(), slug.clone());
                    cx.listener(move |this, _, window, cx| {
                        let items = this.gitops_tab_menu(&name, &slug);
                        this.open_menu(window.mouse_position(), items, cx);
                    })
                }),
        );
    }
    framed(list)
}

/// The pin of the repository showing: filled and in the accent while it is pinned.
fn pin_button(palette: &Palette, id: &'static str, pinned: bool, size: f32) -> gpui::Stateful<Div> {
    let (glyph, tint) = pin_look(palette, pinned);
    icon_button_tinted(palette, id, glyph, size, tint)
}

fn pin_look(palette: &Palette, pinned: bool) -> (&'static str, Option<Hsla>) {
    if pinned {
        ("pin-fill", Some(palette.accent))
    } else {
        ("pin", None)
    }
}

fn pane(shell: &Shell, name: &str, slug: &str, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.gitops;
    let now = view.now();
    let state = view.state(slug);
    let problem = view.board.errors.get(slug);
    let reading = view.loading.contains(slug);
    let url = state.map(|state| state.repo_url.clone()).unwrap_or_else(|| format!("https://github.com/{slug}"));
    let freshness = match state {
        _ if reading => "Reading…".to_string(),
        Some(state) => format!("updated {}", ago(now, state.fetched_at)),
        None => String::new(),
    };
    let head = crate::controls::page_head(palette)
        .px(pt(20.0))
        .child(icon("box").flex_none().size(pt(15.0)).text_color(palette.accent))
        .child(crate::controls::head_titles(palette, "Deploys", Some(slug.to_string().into())).flex_1())
        .children(state.map(|state| {
            let commits = format!("{}/commits/{}", state.repo_url, state.default_branch);
            div()
                .id("gitops-branch")
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(4.0))
                .font_family(crate::terminal::FONT)
                .text_size(pt(11.0))
                .text_color(palette.secondary())
                .cursor_pointer()
                .hover(|style| style.text_color(palette.accent))
                .child(icon("branch").size(pt(13.0)).text_color(palette.secondary()))
                .child(state.default_branch.clone())
                .tip(palette, format!("Open {} on GitHub", state.default_branch))
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::OpenUrl(commits.clone()), window, cx)))
        }))
        .child(div().flex_none().text_size(pt(11.0)).text_color(palette.tertiary()).child(freshness))
        .child({
            let pinned = shell.repo_is_pinned(name);
            let repo = name.to_string();
            pin_button(palette, "gitops-pin", pinned, 13.0)
                .tip(
                    palette,
                    if pinned {
                        format!("Unpin {name}: sort its tab with the other repositories")
                    } else {
                        format!("Pin {name} to the front of the tabs (and the top of the Repositories list)")
                    },
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run(Act::GitOps(GitOpsAct::Pin { repo: repo.clone(), pinned: !pinned }), window, cx)
                }))
        })
        .child(
            icon_button(palette, "gitops-reload", "refresh", 14.0)
                .tip(palette, format!("Reload {name}'s deploys and commits from GitHub"))
                .on_click(cx.listener(|this, _, _, cx| this.refresh_gitops(true, cx))),
        )
        .child(
            pill_button(palette, "gitops-open-github", Some("globe"), "GitHub", false)
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::OpenUrl(url.clone()), window, cx))),
        );
    let mut body = div().flex().flex_col().flex_1().min_w_0().h_full().child(head);
    if let Some(problem) = &view.problem {
        let dismiss = div()
            .id("gitops-dismiss-problem")
            .cursor_pointer()
            .child(icon("x").size(pt(12.0)).text_color(palette.secondary()))
            .on_click(cx.listener(|this, _, window, cx| this.run(Act::GitOps(GitOpsAct::DismissProblem), window, cx)))
            .into_any_element();
        body = body.child(banner(palette, Level::Error, problem, Some(dismiss)));
    }
    let Some(state) = state else {
        return match problem {
            Some(problem) => {
                let again = pill_button(palette, "gitops-try-again", None, "Try Again", true)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_gitops(true, cx)))
                    .into_any_element();
                body.child(empty_state(palette, "warning", &format!("Could not load {name}"), problem, Some(again)))
            }
            None => body.child(empty_state(palette, "clock", &format!("Reading {slug}'s workflows and commits…"), "", None)),
        };
    };
    // A failed read keeps the last good timeline and says so above it.
    if let Some(problem) = problem {
        body = body.child(banner(palette, Level::Warning, &format!("Could not refresh: {problem}"), None));
    }
    for notice in &state.notices {
        body = body.child(banner(palette, notice.level, &notice.message, None));
    }
    if !state.targets.is_empty() {
        // Two to a row: wide enough for a SHA, a badge, the age and the Deploy button.
        let mut band = div().flex().flex_col().flex_none().gap(pt(12.0)).w_full().p(pt(20.0));
        for pair in state.targets.chunks(2) {
            let mut row = div().flex().items_start().gap(pt(12.0)).w_full();
            for target in pair {
                row = row.child(target_card(palette, target, state, now, cx));
            }
            if pair.len() == 1 && state.targets.len() > 1 {
                row = row.child(div().flex_1());
            }
            band = band.child(row);
        }
        body = body.child(band).child(crate::controls::divider(palette));
    }
    if state.commits.is_empty() {
        body.child(empty_state(
            palette,
            "branch",
            "No commit timeline",
            &format!("GitHub returned no commits for {}.", state.default_branch),
            None,
        ))
    } else {
        body.child(timeline(palette, state, now, cx))
    }
}

/// Git Ops at the menu bar panel's width: for the repository picked, where each app's int and
/// prod sit and how far behind they are, with the same Deploy action. The commit timeline
/// needs room the panel does not have, and stays in the window.
pub(crate) fn menu_bar_section(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    use crate::controls::divider;
    use crate::menubar::{click, list, section_label};
    let palette = &shell.palette;
    let view = &shell.gitops;
    let said = |text: String, tint: Hsla| div().p(pt(14.0)).text_size(pt(12.5)).text_color(tint).child(text).into_any_element();
    let Some((name, slug)) = view.shown().cloned() else {
        return said("No repository of this project has a GitHub remote, so there is nothing to deploy.".into(), palette.secondary());
    };
    let now = view.now();
    let state = view.state(&slug);

    let mut tabs = div().id("bar-gitops-repos").flex().flex_1().min_w_0().items_center().gap(pt(4.0)).overflow_x_scroll();
    for (repo, repo_slug) in &view.board.repos {
        let selected = *repo == name;
        let mut tab = div()
            .id(SharedString::from(format!("bar-gitops-repo-{repo}")))
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(5.0))
            .px(pt(9.0))
            .py(pt(4.0))
            .rounded(pt(8.0))
            .text_size(pt(12.5))
            .cursor_pointer()
            .children(shell.repo_is_pinned(repo).then(|| icon("pin-fill").size(pt(10.0)).text_color(palette.secondary())))
            .child(repo.clone());
        tab = if selected {
            tab.bg(palette.accent.opacity(0.18)).font_weight(FontWeight::SEMIBOLD)
        } else {
            tab.text_color(palette.secondary()).hover(|style| style.bg(palette.primary(0.06)))
        };
        if view.state(repo_slug).is_some_and(|state| state.is_deploying()) {
            tab = tab.child(div().flex_none().size(pt(5.0)).rounded_full().bg(palette.orange()));
        }
        let (menu_name, menu_slug) = (repo.clone(), repo_slug.clone());
        tabs = tabs.child(
            tab.tip(palette, format!("Deployments for {repo}"))
                .on_click(click(Act::GitOps(GitOpsAct::Show(repo.clone())), cx))
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, _, window, cx| {
                        let items = this.gitops_tab_menu(&menu_name, &menu_slug);
                        this.open_panel_menu(window, items, cx);
                    }),
                ),
        );
    }
    let reload = if view.loading.contains(&slug) {
        div().flex_none().text_size(pt(11.0)).text_color(palette.tertiary()).child("Reading…").into_any_element()
    } else {
        icon_button(palette, "bar-gitops-reload", "refresh", 13.0)
            .tip(palette, format!("Reload the deploys of {name} from GitHub"))
            .on_click(click(Act::GitOps(GitOpsAct::Refresh), cx))
            .into_any_element()
    };
    let pin = {
        let pinned = shell.repo_is_pinned(&name);
        let repo = name.to_string();
        pin_button(palette, "bar-gitops-pin", pinned, 12.0)
            .tip(palette, if pinned { format!("Unpin {name}") } else { format!("Pin {name} to the front of the tabs") })
            .on_click(click(Act::GitOps(GitOpsAct::Pin { repo, pinned: !pinned }), cx))
    };
    let head = div().flex().items_center().gap(pt(6.0)).px(pt(10.0)).py(pt(6.0)).child(tabs).child(pin).child(reload);

    let body = match state {
        Some(state) if !state.targets.is_empty() => {
            let mut rows = div();
            if let Some(problem) = &view.problem {
                rows = rows.child(div().px(pt(8.0)).py(pt(6.0)).text_size(pt(12.0)).text_color(palette.red()).child(problem.clone()));
            }
            for target in &state.targets {
                let ahead = match target.int_ahead_of_prod {
                    Some(0) => "in sync".to_string(),
                    Some(ahead) => format!("{ahead} to ship"),
                    None => String::new(),
                };
                rows = rows
                    .child(section_label(palette, "box", &target.app, &ahead))
                    .child(env_row(palette, Env::Int, target.int.as_ref(), state, now, cx).px(pt(8.0)).py(pt(4.0)))
                    .child(env_row(palette, Env::Prod, target.prod.as_ref(), state, now, cx).px(pt(8.0)).py(pt(4.0)));
            }
            list("bar-gitops", rows).into_any_element()
        }
        _ if view.board.errors.contains_key(&slug) => said(view.board.errors[&slug].clone(), palette.red()),
        Some(_) => said(format!("No int/prod deploy workflows were found in {slug}."), palette.secondary()),
        None => said(format!("Reading the workflows of {slug}…"), palette.secondary()),
    };
    div().flex().flex_col().child(head).child(divider(palette)).child(body).into_any_element()
}

pub fn page(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let content = match shell.gitops.shown() {
        _ if shell.gitops.pulls => crate::pulls::page(shell, cx),
        Some((name, slug)) => pane(shell, name, slug, cx),
        None => div().flex().flex_1().child(empty_state(
            palette,
            "branch",
            "No GitHub repositories",
            "Git Ops reads deploy workflows from GitHub Actions. None of this project's repositories has a GitHub origin.",
            None,
        )),
    };
    div()
        .flex()
        .size_full()
        .child(sidebar(shell, cx))
        .child(crate::splits::divider(shell, crate::splits::Split::GitOps, f32::INFINITY, cx))
        .child(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_running_deploys_clock_counts_hours_as_hours() {
        assert_eq!(clock(0.0, 42.0), "0:42");
        assert_eq!(clock(0.0, 725.0), "12:05");
        assert_eq!(clock(0.0, 3_725.0), "1:02:05");
        assert_eq!(clock(100.0, 0.0), "0:00", "a clock ahead of this one");
    }

    #[test]
    fn a_pinned_repository_looks_pinned_and_a_piece_of_news_is_not_a_warning() {
        let palette = Palette::standard();
        assert_eq!(pin_look(&palette, true), ("pin-fill", Some(palette.accent)));
        assert_eq!(pin_look(&palette, false), ("pin", None));
        assert_eq!(banner_look(&palette, Level::Info), (palette.blue(), "info"));
        assert_eq!(banner_look(&palette, Level::Warning).1, "warning");
    }

    #[test]
    fn the_sidebars_head_says_what_is_open_and_what_is_on_its_way() {
        assert_eq!(sidebar_summary(1, 0), "1 pull request open");
        assert_eq!(sidebar_summary(12, 2), "12 pull requests open · 2 deploying");
    }
}

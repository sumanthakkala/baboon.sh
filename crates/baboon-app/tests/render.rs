//! Renders the window's views offscreen, with real text and the real renderer, into PNGs:
//! what a view looks like is checked by looking at it. No window is opened on the desktop and
//! no engine runs: each picture is drawn from a snapshot made up here.

use baboon_app::{Shell, Snapshot};
use baboon_core::models::{Pod, PodMember, PodRecord, Project, Worktree, WorktreeStatus};
use baboon_core::panes::Target;
use baboon_core::pods_page::{Group, LiveSummary, PodKind, PodSort, ProjectScope};
use baboon_core::window::{MainView, Window as Selection};
use gpui::{prelude::*, px, size, HeadlessAppContext};
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

fn context() -> HeadlessAppContext {
    let text = Arc::new(gpui_platform_apple::AppleTextSystem::new());
    HeadlessAppContext::with_platform(text, Arc::new(baboon_app::icons::Assets), gpui_platform::current_headless_renderer)
}

fn out(name: &str) -> std::path::PathBuf {
    let dir =
        std::env::var_os("BABOON_RENDER_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("baboon-render"));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(format!("{name}.png"))
}

#[allow(clippy::too_many_arguments)]
fn pod(
    project: &Project,
    slug: &str,
    name: &str,
    repos: &[&str],
    age: i64,
    pinned: bool,
    review: bool,
    ticket: Option<(&str, &str)>,
) -> Pod {
    let mut record = PodRecord::new(project.id, slug, name, &format!("feature/{slug}"), vec![]);
    record.created_at = baboon_core::time::from_unix(1_800_000_000 - age);
    record.pinned = pinned;
    if review {
        record.extra.insert("review".into(), json!({ "repo": "acme/api", "number": 42 }));
    }
    if let Some((identifier, state)) = ticket {
        record.issues = vec![serde_json::from_value(json!({
            "id": identifier, "identifier": identifier, "title": name, "url": "", "branchName": "", "stateName": state, "stateType": state
        }))
        .unwrap()];
    }
    let members = repos
        .iter()
        .map(|repo| PodMember {
            repo_name: repo.to_string(),
            worktree: Worktree {
                repo_name: repo.to_string(),
                path: format!("{}/{repo}.worktrees/{repo}.{slug}", project.root_path),
                head: "abc1234".into(),
                branch: Some(format!("feature/{slug}")),
                is_main: false,
                is_locked: false,
                is_prunable: false,
                is_repository: true,
            },
        })
        .collect();
    Pod { slug: slug.into(), project_id: project.id, record: Some(record), members }
}

fn fixture(theme: &str, scope: ProjectScope) -> Snapshot {
    let demo = Project::new("Demo", "/Users/someone/Projects/demo");
    let other = Project::new("Side Project", "/Users/someone/Projects/side");
    let pods = vec![
        pod(&demo, "fix-login", "Fix the login loop on expired sessions", &["api", "web"], 10, true, false, Some(("ENG-412", "started"))),
        pod(&demo, "billing", "Billing export", &["api"], 20, false, false, Some(("ENG-398", "backlog"))),
        pod(
            &demo,
            "search",
            "Search: rank exact matches first, then prefix, then fuzzy",
            &["api", "web", "worker"],
            30,
            false,
            false,
            None,
        ),
        pod(&demo, "onboarding", "Onboarding checklist", &["web"], 40, false, false, Some(("ENG-377", "completed"))),
        pod(&demo, "pr-42", "Review #42 Cache invalidation", &["api"], 5, false, true, None),
        pod(&demo, "infra", "Infra cleanup", &["api", "worker"], 50, false, false, None),
        pod(&demo, "docs", "Docs pass", &[], 60, false, false, None),
        pod(&demo, "perf", "Perf: list virtualisation", &["web"], 70, false, false, None),
        pod(&demo, "a11y", "Accessibility audit", &["web"], 80, false, false, None),
        pod(&demo, "exports", "CSV exports", &["api"], 90, false, false, None),
    ];
    let side = vec![pod(&other, "spike", "Spike: realtime cursors", &["app"], 15, false, false, None)];
    let mut statuses = std::collections::HashMap::new();
    let mut live = std::collections::HashMap::new();
    let first = &pods[0].members;
    statuses.insert(
        first[0].worktree.path.clone(),
        WorktreeStatus { changed_files: 3, ahead: 2, behind: 0, commits_on_branch: 4, base: Some("origin/main".into()) },
    );
    statuses.insert(
        first[1].worktree.path.clone(),
        WorktreeStatus { changed_files: 0, ahead: 0, behind: 0, commits_on_branch: 0, base: Some("origin/main".into()) },
    );
    statuses.insert(
        pods[1].members[0].worktree.path.clone(),
        WorktreeStatus { changed_files: 12, ahead: 0, behind: 3, commits_on_branch: 1, base: None },
    );
    live.insert(first[0].worktree.path.clone(), LiveSummary { working_agents: 1, waiting_agents: 1, servers: 2, shells: 1 });
    live.insert(pods[2].members[0].worktree.path.clone(), LiveSummary { working_agents: 0, waiting_agents: 1, servers: 0, shells: 0 });
    let mut groups = vec![Group { project: demo.clone(), pods }];
    if scope == ProjectScope::All {
        groups.push(Group { project: other.clone(), pods: side });
    }
    Snapshot {
        selected_project: Some(demo.id),
        projects: vec![demo, other],
        theme_id: theme.into(),
        favorite_themes: vec!["cursor-dark".into(), "ember".into()],
        zoom: 1.0,
        scope,
        kind: PodKind::Work,
        sort: PodSort::Newest,
        groups,
        statuses,
        live,
        available: vec![MainView::Pods, MainView::Repos, MainView::GitOps, MainView::SiliconBurn, MainView::Grotto],
    }
}

fn render(name: &str, width: f32, height: f32, snapshot: Snapshot, prepare: impl FnOnce(&mut Shell) + 'static) {
    let mut cx = context();
    let window = cx
        .open_window(size(px(width), px(height)), move |window, cx| {
            cx.new(|cx| {
                let selection = Selection::new(snapshot.available.clone());
                let mut shell = Shell::new(snapshot, selection, None, window, cx);
                prepare(&mut shell);
                shell
            })
        })
        .unwrap();
    cx.run_until_parked();
    let image = cx.capture_screenshot(window.into()).unwrap();
    assert!(image.width() as f32 >= width);
    image.save(out(name)).unwrap();
}

#[test]
fn the_pods_page_in_the_standard_theme() {
    render("pods-cursor-dark", 1280.0, 820.0, fixture("cursor-dark", ProjectScope::Current), |_| {});
}

#[test]
fn the_pods_page_for_every_project_in_a_light_theme() {
    render("pods-all-baboon-classic", 1280.0, 900.0, fixture("baboon-classic", ProjectScope::All), |_| {});
}

#[test]
fn the_pods_page_in_a_wild_theme_with_tabs_open_and_zoomed() {
    let mut snapshot = fixture("ember", ProjectScope::Current);
    snapshot.zoom = 1.25;
    let project = snapshot.projects[0].id;
    render("pods-ember-zoomed", 1280.0, 820.0, snapshot, move |shell| {
        shell.selection.activate_workbench(&Target::Pod { project_id: project, slug: "fix-login".into() });
        shell.selection.activate_workbench(&Target::Worktree { path: "/Users/someone/Projects/demo/api".into() });
        shell.selection.show_all_pods();
    });
}

#[test]
fn a_narrow_window_folds_the_switcher_to_glyphs() {
    let _ = Uuid::new_v4();
    render("pods-narrow", 760.0, 600.0, fixture("nord", ProjectScope::Current), |_| {});
}

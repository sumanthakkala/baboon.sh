//! Renders the window's views offscreen, with real text and the real renderer, into PNGs:
//! what a view looks like is checked by looking at it. No window is opened on the desktop and
//! no engine runs: each picture is drawn from a snapshot made up here.

use baboon_app::{Shell, Snapshot};
use baboon_core::live::{HostedTerminal, LiveItem, Origin};
use baboon_core::models::{Pod, PodMember, PodRecord, Project, Worktree, WorktreeStatus};
use baboon_core::panes::{Page, Target};
use baboon_core::pods_page::{Group, LiveSummary, PodKind, PodSort, ProjectScope};
use baboon_core::process::{Provider, WorktreeProcess, WorktreeServer};
use baboon_core::sessions::{Host, Session, State};
use baboon_core::window::{MainView, Window as Selection};
use gpui::{prelude::*, px, size, Focusable, HeadlessAppContext};
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

#[cfg(target_os = "macos")]
fn text_system() -> Arc<gpui_platform_apple::AppleTextSystem> {
    Arc::new(gpui_platform_apple::AppleTextSystem::new())
}

/// The fonts the package ships, and no others: a page measures the same on every machine.
#[cfg(target_os = "linux")]
fn text_system() -> Arc<InItsOwnWords> {
    use gpui::PlatformTextSystem;
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/fonts");
    let files = std::fs::read_dir(&folder).expect("scripts/fetch-fonts.sh has been run").flatten().map(|entry| entry.path());
    let fonts = files.filter(|path| path.extension().is_some_and(|kind| kind == "ttf")).map(|path| std::fs::read(path).unwrap().into());
    let text = gpui_renderer_wgpu::CosmicTextSystem::new_without_system_fonts("IBM Plex Sans");
    text.add_fonts(fonts.collect()).unwrap();
    Arc::new(InItsOwnWords(text))
}

/// The marks Claude Code, Codex and the rest print, in the typeface terminals are drawn in: a system
/// may have no font for them, and an empty box on every line reads as broken.
#[cfg(target_os = "linux")]
#[test]
fn every_mark_an_agent_prints_has_a_glyph() {
    use gpui::PlatformTextSystem;
    let text = text_system();
    let font_id = text.font_id(&gpui::font(baboon_app::terminal::FONT)).unwrap();
    let marks = "⎿⏺⏵⏸⏹✻✢✳✶✽·●○◐◯⠋╭│└├─█▌▐▛▜▘▝❯↵…→✓✔✗✘☐☑☒⚠⚡⎯⏎◼◻▪⬢⏱≈";
    let missing: String = marks
        .chars()
        .filter(|mark| {
            let one = mark.to_string();
            let line = text.layout_line(&one, gpui::px(13.0), &[gpui::FontRun { len: one.len(), font_id }]);
            !line.runs.iter().flat_map(|run| &run.glyphs).any(|glyph| glyph.id.0 != 0)
        })
        .collect();
    assert_eq!(missing, "", "drawn as empty boxes");
}

/// The text system, listening to what every page writes: a Mac's names and keys have no place
/// on Linux (`baboon_core::say`), and a test that draws one fails.
#[cfg(target_os = "linux")]
struct InItsOwnWords(gpui_renderer_wgpu::CosmicTextSystem);

#[cfg(target_os = "linux")]
impl InItsOwnWords {
    fn listen(text: &str) {
        let word = |word: &str| text.split(|c: char| !c.is_alphanumeric()).any(|one| one == word);
        let foreign = text.contains(['⌘', '⌥', '⌃', '⇧']) || ["Mac", "Macs", "macOS", "Finder", "Keychain"].into_iter().any(word);
        assert!(!foreign, "said on Linux: {text:?}");
    }
}

#[cfg(target_os = "linux")]
impl gpui::PlatformTextSystem for InItsOwnWords {
    fn add_fonts(&self, fonts: Vec<std::borrow::Cow<'static, [u8]>>) -> anyhow::Result<()> {
        self.0.add_fonts(fonts)
    }
    fn all_font_names(&self) -> Vec<String> {
        self.0.all_font_names()
    }
    fn font_id(&self, font: &gpui::Font) -> anyhow::Result<gpui::FontId> {
        self.0.font_id(font)
    }
    fn font_metrics(&self, font: gpui::FontId) -> gpui::FontMetrics {
        self.0.font_metrics(font)
    }
    fn typographic_bounds(&self, font: gpui::FontId, glyph: gpui::GlyphId) -> anyhow::Result<gpui::Bounds<f32>> {
        self.0.typographic_bounds(font, glyph)
    }
    fn advance(&self, font: gpui::FontId, glyph: gpui::GlyphId) -> anyhow::Result<gpui::Size<f32>> {
        self.0.advance(font, glyph)
    }
    fn glyph_for_char(&self, font: gpui::FontId, character: char) -> Option<gpui::GlyphId> {
        self.0.glyph_for_char(font, character)
    }
    fn glyph_raster_bounds(&self, params: &gpui::RenderGlyphParams) -> anyhow::Result<gpui::Bounds<gpui::DevicePixels>> {
        self.0.glyph_raster_bounds(params)
    }
    fn rasterize_glyph(
        &self,
        params: &gpui::RenderGlyphParams,
        bounds: gpui::Bounds<gpui::DevicePixels>,
    ) -> anyhow::Result<(gpui::Size<gpui::DevicePixels>, Vec<u8>)> {
        self.0.rasterize_glyph(params, bounds)
    }
    fn layout_line(&self, text: &str, size: gpui::Pixels, runs: &[gpui::FontRun]) -> gpui::LineLayout {
        Self::listen(text);
        self.0.layout_line(text, size, runs)
    }
    fn recommended_rendering_mode(&self, font: gpui::FontId, size: gpui::Pixels) -> gpui::TextRenderingMode {
        self.0.recommended_rendering_mode(font, size)
    }
}

fn context() -> HeadlessAppContext {
    let text = text_system();
    HeadlessAppContext::with_platform(text, Arc::new(baboon_app::icons::Assets), gpui_platform::current_headless_renderer)
}

/// Quitting's question about one file typed in and not saved.
fn leaving(path: &str) -> baboon_app::app_menu::Leaving {
    baboon_app::app_menu::Leaving { unsaved: vec![path.to_string()], running: 0 }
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
        // A row of a running agent opens its conversation here, as these tests were written.
        // And the sidebar is as wide as it was when their clicks were placed.
        prefs: baboon_core::window::WindowPrefs {
            terminal_first: false,
            workbench_sidebar: 290.0,
            git_ops_sidebar: 240.0,
            grotto_sidebar: 250.0,
            ..Default::default()
        },
        scope,
        kind: PodKind::Work,
        sort: PodSort::Newest,
        providers: vec![baboon_core::process::Provider::ClaudeCode, baboon_core::process::Provider::Codex],
        groups,
        statuses,
        live,
        available: vec![MainView::Pods, MainView::Repos, MainView::GitOps, MainView::SiliconBurn, MainView::Grotto],
        ..Default::default()
    }
}

/// A window drawn offscreen that a test drives as a user would: keys and clicks go through the
/// window's own dispatch, and the result is read back from the view or saved as a picture.
struct Driven {
    cx: HeadlessAppContext,
    window: gpui::WindowHandle<Shell>,
    /// The engine behind a live window; none for one opened on a made-up snapshot.
    engine: Option<Arc<std::sync::Mutex<baboon_server::api::Api>>>,
}

impl Driven {
    fn open(width: f32, height: f32, snapshot: Snapshot, prepare: impl FnOnce(&mut Shell) + 'static) -> Driven {
        let mut cx = context();
        cx.update(baboon_app::shell::bind);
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
        let mut driven = Driven { cx, window, engine: None };
        driven.settle();
        driven
    }

    /// A window over a real engine: jobs run on its worker and its snapshots are applied, as
    /// the app itself does. The engine is the test's own, over a disposable folder.
    fn open_live(width: f32, height: f32, api: baboon_server::api::Api) -> Driven {
        use futures::StreamExt;
        let engine = Arc::new(std::sync::Mutex::new(api));
        let (store, mut updates) = baboon_app::store::Store::start(engine.clone());
        let first = futures::executor::block_on(updates.next()).unwrap();
        let mut cx = context();
        cx.update(baboon_app::shell::bind);
        let window = cx
            .open_window(size(px(width), px(height)), move |window, cx| {
                cx.new(|cx| {
                    let selection = Selection::new(first.snapshot.available.clone());
                    let shell = Shell::new(first.snapshot, selection, Some(store), window, cx);
                    cx.spawn(async move |this, cx| {
                        while let Some(update) = updates.next().await {
                            let applied = this.update(cx, |shell: &mut Shell, cx| {
                                shell.apply(update.snapshot, cx);
                                shell.follow_sessions(update.followed, cx);
                                shell.take_alerts(update.alerts, cx);
                            });
                            if applied.is_err() {
                                return;
                            }
                        }
                    })
                    .detach();
                    shell
                })
            })
            .unwrap();
        cx.run_until_parked();
        let mut driven = Driven { cx, window, engine: Some(engine) };
        driven.settle();
        driven
    }

    /// Waits until everything asked of the engine so far is done. A settle does not wait for the
    /// engine's thread, and on a slow machine that is where a change still is.
    fn drain(&mut self) {
        self.settle();
        let store = self.window.update(&mut self.cx, |shell, _, _| shell.store.clone()).unwrap();
        store.expect("a live window").drain(std::time::Duration::from_secs(45));
        self.settle();
    }

    /// Reads the engine behind a live window, once neither has anything left to do.
    fn ask<R>(&mut self, read: impl FnOnce(&mut baboon_server::api::Api) -> R) -> R {
        self.drain();
        let engine = self.engine.clone().expect("a live window");
        let mut api = engine.lock().unwrap();
        read(&mut api)
    }

    /// The state file once everything asked of the engine so far is done.
    fn state_file(&mut self, base: &std::path::Path) -> serde_json::Value {
        self.drain();
        serde_json::from_slice(&std::fs::read(base.join("home/state.json")).unwrap()).unwrap()
    }

    /// Changes the window's view with the app at hand, for what a test sets up after opening.
    fn update<T>(&mut self, change: impl FnOnce(&mut Shell, &mut gpui::Context<Shell>) -> T) -> T {
        let result = self.window.update(&mut self.cx, |shell, _, cx| change(shell, cx)).unwrap();
        self.settle();
        result
    }

    /// Puts the keyboard in a field.
    fn focus(&mut self, handle: &gpui::FocusHandle) {
        let handle = handle.clone();
        self.window.update(&mut self.cx, |_, window, cx| window.focus(&handle, cx)).unwrap();
        self.settle();
    }

    /// Does what a click in the window would ask for.
    fn run(&mut self, act: baboon_app::Act) {
        self.window.update(&mut self.cx, |shell, window, cx| shell.run(act, window, cx)).unwrap();
        self.settle();
    }

    /// Waits for work off the interface's thread to land, looking again every few milliseconds.
    fn until(&mut self, what: &str, done: impl Fn(&Shell) -> bool) {
        let started = std::time::Instant::now();
        loop {
            self.settle();
            if self.read(&done) {
                return;
            }
            assert!(started.elapsed() < std::time::Duration::from_secs(45), "waited for {what}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Waits for something the engine does on its own thread after the window let go of it.
    fn engine_until(&mut self, what: &str, done: impl Fn(&mut baboon_server::api::Api) -> bool) {
        let started = std::time::Instant::now();
        while !self.ask(&done) {
            assert!(started.elapsed() < std::time::Duration::from_secs(45), "waited for {what}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Lets time go by on the window's own clock, for what waits on a timer.
    fn pass(&mut self, time: std::time::Duration) {
        self.settle();
        self.cx.advance_clock(time);
        self.settle();
    }

    /// Draws a frame, so that what was just changed is laid out and can be clicked.
    fn settle(&mut self) {
        self.cx.run_until_parked();
        self.cx.update_window(self.window.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
        self.cx.run_until_parked();
    }

    fn keys(&mut self, keystrokes: &str) {
        let keystrokes = keystrokes.to_string();
        for keystroke in keystrokes.split(' ') {
            // Written as a Mac's; pressed as this system has them.
            let Some(keystroke) = baboon_core::say::binding(keystroke) else { continue };
            let keystroke = gpui::Keystroke::parse(Box::leak(keystroke.into_boxed_str())).unwrap();
            self.cx.update_window(self.window.into(), |_, window, cx| window.dispatch_keystroke(keystroke, cx)).unwrap();
            self.settle();
        }
    }

    fn type_text(&mut self, text: &str) {
        for character in text.chars() {
            let key = if character == ' ' { "space".to_string() } else { character.to_string() };
            self.keys(&key);
        }
    }

    /// A press at one point, moves through others with the button held, and a release at the last.
    fn drag(&mut self, from: (f32, f32), through: &[(f32, f32)]) {
        self.hold(from, through);
        self.release(through.last().copied().unwrap_or(from));
    }

    /// Lets go of what `hold` took.
    fn release(&mut self, (x, y): (f32, f32)) {
        let event = gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
            button: gpui::MouseButton::Left,
            position: gpui::point(px(x), px(y)),
            modifiers: Default::default(),
            click_count: 1,
        });
        self.cx
            .update_window(self.window.into(), |_, window, cx| {
                window.dispatch_event(event, cx);
            })
            .unwrap();
        self.settle();
    }

    /// Presses at a point and moves through the others, without letting go.
    fn hold(&mut self, from: (f32, f32), through: &[(f32, f32)]) {
        let at = |(x, y): (f32, f32)| gpui::point(px(x), px(y));
        let button = gpui::MouseButton::Left;
        let mut events = vec![
            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                position: at(from),
                pressed_button: None,
                modifiers: Default::default(),
            }),
            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                button,
                position: at(from),
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }),
        ];
        events.extend(through.iter().map(|point| {
            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                position: at(*point),
                pressed_button: Some(button),
                modifiers: Default::default(),
            })
        }));
        for event in events {
            self.cx
                .update_window(self.window.into(), |_, window, cx| {
                    window.dispatch_event(event, cx);
                })
                .unwrap();
            // Each frame is drawn: what takes the next event is what the last one left on screen.
            self.settle();
        }
    }

    /// Rests the pointer at a point for as long as a tooltip takes to show.
    fn hover(&mut self, x: f32, y: f32) {
        let position = gpui::point(px(x), px(y));
        self.settle();
        self.cx
            .update_window(self.window.into(), |_, window, cx| {
                window.dispatch_event(
                    gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position, pressed_button: None, modifiers: Default::default() }),
                    cx,
                );
            })
            .unwrap();
        self.settle();
        self.cx.advance_clock(baboon_app::tip::DELAY + std::time::Duration::from_millis(50));
        self.settle();
    }

    fn click(&mut self, x: f32, y: f32) {
        self.press(x, y, gpui::MouseButton::Left);
    }

    fn press(&mut self, x: f32, y: f32, button: gpui::MouseButton) {
        self.press_with(x, y, button, false);
    }

    /// A press that is also the click bringing an inactive window forward.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn first_click(&mut self, x: f32, y: f32) {
        self.press_with(x, y, gpui::MouseButton::Left, true);
    }

    fn press_with(&mut self, x: f32, y: f32, button: gpui::MouseButton, first_mouse: bool) {
        let position = gpui::point(px(x), px(y));
        self.cx
            .update_window(self.window.into(), |_, window, cx| {
                window.dispatch_event(
                    gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position, pressed_button: None, modifiers: Default::default() }),
                    cx,
                );
                window.dispatch_event(
                    gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                        button,
                        position,
                        modifiers: Default::default(),
                        click_count: 1,
                        first_mouse,
                    }),
                    cx,
                );
                window.dispatch_event(
                    gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button, position, modifiers: Default::default(), click_count: 1 }),
                    cx,
                );
            })
            .unwrap();
        self.settle();
    }

    fn read<R>(&mut self, read: impl FnOnce(&Shell) -> R) -> R {
        self.cx.update(|cx| read(self.window.read(cx).unwrap()))
    }

    fn shot(&mut self) -> image::RgbaImage {
        self.settle();
        self.cx.capture_screenshot(self.window.into()).unwrap()
    }

    fn picture(&mut self, name: &str) {
        self.settle();
        let image = self.cx.capture_screenshot(self.window.into()).unwrap();
        image.save(out(name)).unwrap();
    }
}

const TERMINAL: &str = "0a0b0c0d-0000-4000-8000-000000000001";

/// The fixture with things running in the first pod and sessions behind it.
fn busy(theme: &str) -> Snapshot {
    let mut snapshot = fixture(theme, ProjectScope::Current);
    snapshot.minute = 30_000_000;
    let now = snapshot.minute as f64 * 60.0;
    let members = snapshot.groups[0].pods[0].members.clone();
    let (api, web) = (members[0].worktree.path.clone(), members[1].worktree.path.clone());
    for member in &members {
        snapshot.worktrees.insert(member.worktree.path.clone(), member.worktree.clone());
    }
    let session = |id: &str, title: &str, provider: Provider, state: State, ago: f64, cwd: &str| {
        let mut session = Session::bare(provider, id, cwd);
        session.title = title.into();
        session.state = state;
        session.last_activity = now - ago;
        session.last_prompt = Some("make the retry loop give up after three tries".into());
        session
    };
    let process = |pid: i32, name: &str, cwd: &str| WorktreeProcess {
        pid,
        parent_pid: 1,
        name: name.into(),
        executable: format!("/bin/{name}"),
        arguments: vec![name.into()],
        cwd: cwd.into(),
        started_at: now - 4000.0,
        listening_ports: vec![],
    };
    let mut hosted = session("s1", "Fix the session refresh race", Provider::ClaudeCode, State::Working, 20.0, &api);
    hosted.host = Some(Host::Baboon { terminal_id: TERMINAL.into(), pid: 11 });
    let mut outside = session("s2", "Write the migration", Provider::Codex, State::Waiting, 900.0, &api);
    outside.host = Some(Host::External { pid: 40 });
    snapshot.running.insert(
        api.clone(),
        vec![
            LiveItem {
                id: format!("t:{TERMINAL}"),
                origin: Origin::Baboon,
                terminal: Some(HostedTerminal {
                    id: TERMINAL.into(),
                    cwd: api.clone(),
                    canonical_cwd: api.clone(),
                    command: Some("claude".into()),
                    session_id: Some("s1".into()),
                    shell_pid: 10,
                    running: true,
                    exit_code: None,
                    title: "Claude Code · api".into(),
                }),
                session: Some(hosted),
                process: Some(process(10, "zsh", &api)),
                servers: vec![WorktreeServer {
                    port: 3000,
                    pid: 13,
                    owner: 13,
                    process_name: "node".into(),
                    command: "next dev".into(),
                    cwd: api.clone(),
                    started_at: now - 300.0,
                }],
                children: vec![],
            },
            LiveItem {
                id: "a:codex:s2".into(),
                origin: Origin::Elsewhere,
                terminal: None,
                session: Some(outside),
                process: Some(process(40, "codex", &api)),
                servers: vec![],
                children: vec![],
            },
            LiveItem {
                id: "p:20".into(),
                origin: Origin::Elsewhere,
                terminal: None,
                session: None,
                process: Some(process(20, "zsh", &api)),
                servers: vec![],
                children: vec![process(21, "vim", &api)],
            },
        ],
    );
    snapshot.past.insert(
        api.clone(),
        (0..7)
            .map(|index| {
                session(
                    &format!("old{index}"),
                    &format!("Earlier work, part {}", index + 1),
                    if index % 2 == 0 { Provider::ClaudeCode } else { Provider::Codex },
                    State::Ended,
                    3600.0 * (index + 1) as f64,
                    &api,
                )
            })
            .collect(),
    );
    snapshot
        .past
        .insert(web.clone(), vec![session("w1", "Restyle the login form", Provider::ClaudeCode, State::Ended, 86_400.0 * 3.0, &web)]);
    snapshot
}

fn pod_target(snapshot: &Snapshot) -> Target {
    Target::Pod { project_id: snapshot.projects[0].id, slug: "fix-login".into() }
}

#[test]
fn the_workbench_head_names_the_tab_and_starts_things_where_its_menus_say() {
    use baboon_app::workbench::header::{HeaderAct, HeaderMenu};
    let snapshot = busy("cursor-dark");
    let target = pod_target(&snapshot);
    let mut window = Driven::open(1400.0, 880.0, snapshot, {
        let target = target.clone();
        move |shell| shell.selection.activate_workbench(&target)
    });
    window.picture("workbench-header");
    let titles = |window: &mut Driven| -> Vec<String> {
        window.read(|shell| {
            shell.menu.as_ref().map(|menu| menu.items.iter().map(|item| item.title().to_string()).collect()).unwrap_or_default()
        })
    };
    // Two repositories and two agents: each agent under each repository, a rule between.
    window.run(baboon_app::Act::Header(HeaderAct { menu: HeaderMenu::NewAgent, target: target.clone() }));
    let agents = titles(&mut window);
    assert_eq!(agents.len(), 5, "{agents:?}");
    assert!(agents[0].ends_with(" in api") && agents[2].is_empty() && agents[4].ends_with(" in web"), "{agents:?}");
    window.picture("workbench-header-new-agent");
    window.run(baboon_app::Act::Header(HeaderAct { menu: HeaderMenu::NewTerminal, target: target.clone() }));
    assert_eq!(titles(&mut window), ["Terminal in api", "Terminal in web"]);
    window.run(baboon_app::Act::Header(HeaderAct { menu: HeaderMenu::Cursor, target: target.clone() }));
    let cursor = titles(&mut window);
    assert_eq!(cursor[0], "Every worktree of this pod");
    assert_eq!(cursor.len(), 4);
    window.run(baboon_app::Act::Header(HeaderAct { menu: HeaderMenu::TerminalApp, target: target.clone() }));
    assert_eq!(titles(&mut window)[0], "Terminal in every worktree");
    // Once the terminals are known the default is named, and the others open this once.
    window.update(|shell, _| {
        let app = |id: &str, name: &str| baboon_core::terminals::TerminalApp {
            bundle_id: id.into(),
            name: name.into(),
            path: format!("/Applications/{name}.app"),
            opens_as_tabs: false,
        };
        shell.terminals = Some(baboon_server::api::TerminalChoices {
            apps: vec![app("com.example.one", "Terminal"), app("com.example.two", "Ghostly")],
            default: Some("com.example.two".into()),
        });
    });
    window.run(baboon_app::Act::Header(HeaderAct { menu: HeaderMenu::TerminalApp, target: target.clone() }));
    assert_eq!(titles(&mut window), ["Ghostly in every worktree", "", "Ghostly in api", "Ghostly in web", "", "Other Terminals"]);
    // The pod's own menu, without the entry that opens the tab it is in.
    window.run(baboon_app::Act::Header(HeaderAct { menu: HeaderMenu::More, target }));
    let more = titles(&mut window);
    assert!(!more.iter().any(|title| title == "Open Workbench"), "{more:?}");
    assert!(more.iter().any(|title| title == "Rename…") && more.iter().any(|title| title == "Delete Pod…"), "{more:?}");
}

#[test]
fn the_workbench_overview_with_things_running() {
    let snapshot = busy("cursor-dark");
    let target = pod_target(&snapshot);
    render("workbench-overview", 1400.0, 880.0, snapshot.clone(), {
        let target = target.clone();
        move |shell| shell.selection.activate_workbench(&target)
    });
    // Under the pointer a repository's head shows the ways in: each enabled agent, a shell,
    // Cursor. A click on one starts there, and does not fold the section.
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    window.hover(120.0, 160.0);
    window.picture("sidebar-quick-start");
    let folds = window.read(|shell| shell.folds.len());
    assert_eq!(window.read(|shell| shell.snapshot.providers.len()), 2);
    assert_eq!(window.read(|shell| shell.folds.len()), folds);
}

/// A server's port is a way out to it: a click there leaves the page alone, where one on the
/// rest of the row opens the session.
#[test]
fn a_click_on_a_port_is_not_a_click_on_its_session() {
    let snapshot = busy("cursor-dark");
    let target = pod_target(&snapshot);
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    let showing = |shell: &Shell| shell.selection.layout_for(None).focused_page();
    window.click(790.0, 446.0);
    assert_eq!(window.read(showing), Page::Overview);
    window.picture("port-chip");
    window.click(600.0, 446.0);
    assert!(matches!(window.read(showing), Page::Agent { .. } | Page::Terminal { .. }));
}

#[test]
fn the_workbench_in_a_light_theme_with_history_open_and_panes_split() {
    let snapshot = busy("baboon-classic");
    let target = pod_target(&snapshot);
    let api = snapshot.groups[0].pods[0].members[0].worktree.path.clone();
    render("workbench-split-light", 1400.0, 880.0, snapshot, move |shell| {
        shell.selection.activate_workbench(&target);
        shell.folds.insert(format!("history:{api}"));
        shell.folds.insert(format!("elsewhere:{api}"));
        let terminal = Page::Terminal { id: Uuid::parse_str(TERMINAL).unwrap() };
        shell.selection.change_layout(None, |layout| {
            layout.display(&terminal, false, false);
            layout.display(&Page::changes(&api), true, false);
            layout.display(&Page::file(&format!("{api}/README.md")), false, true);
        });
    });
}

#[test]
fn the_sidebar_opens_pages_and_the_strip_closes_and_splits_them() {
    let snapshot = busy("cursor-dark");
    let target = pod_target(&snapshot);
    let api = snapshot.groups[0].pods[0].members[0].worktree.path.clone();
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    let showing = |shell: &Shell| shell.selection.layout_for(None).focused_page();
    // "Commit Graph" is the first row under the first repository's head.
    window.click(120.0, 245.0);
    assert_eq!(window.read(showing), Page::graph(&api));
    // "Changes" under it.
    window.click(120.0, 269.0);
    assert_eq!(window.read(showing), Page::changes(&api));
    // The same row folds its list again; the page stays.
    assert!(window.read(|shell| shell.folds.iter().any(|key| key.starts_with("changes:"))));
    window.click(120.0, 269.0);
    assert!(!window.read(|shell| shell.folds.iter().any(|key| key.starts_with("changes:"))));
    assert_eq!(window.read(showing), Page::changes(&api));
    assert_eq!(window.read(|shell| shell.selection.layout_for(None).panes()[0].tabs.len()), 3, "Overview, the graph, the changes");
    // Past Sessions unfolds; a session opens its conversation.
    window.click(120.0, 317.0);
    assert!(window.read(|shell| shell.folds.contains(&format!("history:{api}"))));
    window.picture("workbench-history-open");
    // Under the pointer Continue lights up round its glyph, with room above it: the row's top
    // edge there keeps the row's own ground.
    window.hover(266.0, 360.0);
    window.picture("sidebar-continue-hover");
    let drawn = window.cx.capture_screenshot(window.window.into()).unwrap();
    let scale = drawn.width() as f32 / 1400.0;
    let ground = |x: f32, y: f32| drawn.get_pixel((x * scale) as u32, (y * scale) as u32).0;
    assert_ne!(ground(258.5, 360.0), ground(240.0, 360.0), "lit beside the glyph");
    assert_eq!(ground(266.0, 343.0), ground(240.0, 343.0), "and not up to the row's edge");
    // Continue is as tall as its row: a click just inside the row's top edge is on it, and does
    // not open the conversation under it.
    window.click(266.0, 341.0);
    assert_eq!(window.read(showing), Page::changes(&api), "the button's, not the row's");
    window.click(140.0, 351.0);
    assert!(matches!(window.read(showing), Page::Agent { .. }));
    // The Overview row at the top goes back.
    window.click(120.0, 162.0);
    assert_eq!(window.read(showing), Page::Overview);
    // Split right from the strip, then close the new pane.
    let panes = |shell: &Shell| shell.selection.layout_for(None).panes().len();
    window.click(1352.0, 146.0);
    assert_eq!(window.read(panes), 2);
    window.picture("workbench-after-split");
    window.keys("cmd-shift-w");
    assert!(window.read(|shell| shell.selection.workbench.is_none()), "⌘⇧W closes the pod's tab");
}

#[test]
fn a_row_or_a_tab_dragged_onto_a_pane_becomes_a_tab_there_or_splits_it() {
    use baboon_core::panes::DropZone;
    let snapshot = busy("cursor-dark");
    let target = pod_target(&snapshot);
    let api = snapshot.groups[0].pods[0].members[0].worktree.path.clone();
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    let tabs = |window: &mut Driven| -> Vec<Vec<Page>> {
        window.read(|shell| shell.selection.layout_for(None).panes().iter().map(|pane| pane.tabs.clone()).collect())
    };
    let showing = |shell: &Shell| shell.selection.layout_for(None).focused_page();
    let graph = Page::graph(&api);
    assert_eq!(tabs(&mut window), [vec![Page::Overview]]);

    // "Commit Graph" held over the pane's right edge: the half it would take is marked, and
    // nothing has changed yet.
    window.hold((120.0, 245.0), &[(200.0, 315.0), (1340.0, 500.0)]);
    let first = window.read(|shell| shell.selection.layout_for(None).panes()[0].id);
    assert_eq!(window.read(|shell| shell.pane_drop), Some((first, DropZone::Right)));
    assert_eq!(tabs(&mut window), [vec![Page::Overview]]);
    window.picture("pane-drop-edge");
    // Let go: the pane splits, the graph in the new half, which has the focus.
    window.release((1340.0, 500.0));
    assert_eq!(tabs(&mut window), [vec![Page::Overview], vec![graph.clone()]]);
    assert_eq!(window.read(showing), graph);
    assert_eq!(window.read(|shell| shell.pane_drop), None);

    // Its tab dragged to the end of the first pane's strip moves there; the pane it left,
    // with no tab, closes.
    window.hold((880.0, 146.0), &[(860.0, 150.0), (700.0, 146.0)]);
    assert_eq!(window.read(|shell| shell.pane_drop), Some((first, DropZone::Tab(1))));
    window.picture("pane-drop-strip");
    window.release((700.0, 146.0));
    assert_eq!(tabs(&mut window), [vec![Page::Overview, graph.clone()]]);
    assert_eq!(window.read(showing), graph);

    // Along its own strip a tab moves: before the first tab, let go on that tab's leading half.
    window.drag((440.0, 146.0), &[(420.0, 148.0), (300.0, 146.0)]);
    assert_eq!(tabs(&mut window), [vec![graph.clone(), Page::Overview]]);

    // Onto the middle of the pane it is already in: nowhere to go, nothing changes.
    window.drag((320.0, 146.0), &[(330.0, 175.0), (800.0, 500.0)]);
    assert_eq!(tabs(&mut window), [vec![graph.clone(), Page::Overview]]);
    // A drag let go outside every pane leaves no zone behind.
    window.drag((320.0, 146.0), &[(330.0, 175.0), (120.0, 500.0)]);
    assert_eq!(tabs(&mut window), [vec![graph, Page::Overview]]);
}

/// A tab stays what it is whichever project is selected: its name, its tickets, its project and
/// its agents on the strip, and its repositories in the Workbench.
#[test]
fn a_tab_of_another_project_keeps_its_name_its_worktrees_and_its_marks() {
    use baboon_app::tabstrip::Says;
    let mut snapshot = busy("cursor-dark");
    let mine = pod_target(&snapshot);
    let second = Target::Pod { project_id: snapshot.projects[0].id, slug: "search".into() };
    let mut side = fixture("cursor-dark", ProjectScope::All).groups.remove(1);
    side.project = snapshot.projects[1].clone();
    side.pods.iter_mut().for_each(|pod| pod.project_id = snapshot.projects[1].id);
    let path = side.pods[0].members[0].worktree.path.clone();
    snapshot.worktrees.insert(path.clone(), side.pods[0].members[0].worktree.clone());
    snapshot.live.insert(path.clone(), LiveSummary { working_agents: 0, waiting_agents: 1, servers: 0, shells: 0 });
    let theirs = Target::Pod { project_id: side.project.id, slug: "spike".into() };
    // The selected project's pods alone are the page's.
    snapshot.elsewhere = vec![side];
    let open = [mine.clone(), second, theirs.clone()];
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| {
        for target in &open {
            shell.selection.activate_workbench(target);
        }
    });
    assert_eq!(window.read(|shell| shell.tab_title(&theirs)), "Spike: realtime cursors");
    assert_eq!(
        window.read(|shell| Says::of(shell, &theirs)),
        Says { tickets: None, main: false, project: Some("Side Project".into()), agents: Some(false) }
    );
    assert_eq!(
        window.read(|shell| Says::of(shell, &mine)),
        Says { tickets: Some("ENG-412".into()), main: false, project: Some("Demo".into()), agents: Some(true) }
    );
    let shown = window.read(|shell| baboon_app::workbench::worktrees(&shell.snapshot, &theirs));
    assert_eq!(shown.iter().map(|worktree| worktree.path.clone()).collect::<Vec<_>>(), [path]);
    assert_eq!(window.read(|shell| shell.snapshot.pods_in_scope()), 10, "the page lists what it did");
    window.picture("tabs-of-two-projects");
    // An agent finished in a tab not in front: the whole tab is lit, in place of its dot.
    window.update(|shell, _| {
        let api = shell.snapshot.groups[0].pods[0].members[0].worktree.path.clone();
        Arc::make_mut(&mut shell.snapshot).attention = vec![baboon_core::attention::Event {
            session_id: "s1".into(),
            kind: baboon_core::attention::Kind::Finished,
            provider: Provider::ClaudeCode,
            title: "Fix the session refresh race".into(),
            worktree_path: api,
            at: 0.0,
        }];
    });
    window.picture("tabs-one-lit");
}

/// The busy pod with what GitHub, the agents' locks and the desktop say about its worktrees.
fn badged(theme: &str) -> Snapshot {
    use baboon_core::github::{CheckSummary, PullRequest, PullRequestState};
    use baboon_core::locks::{LockState, Ownership};
    let mut snapshot = busy(theme);
    let members = snapshot.groups[0].pods[0].members.clone();
    let (api, web) = (members[0].worktree.path.clone(), members[1].worktree.path.clone());
    let pull = |number: u64, title: &str| PullRequest {
        number,
        title: title.into(),
        url: format!("https://github.com/acme/api/pull/{number}"),
        state: PullRequestState::Open,
        is_draft: false,
        review_decision: None,
        mergeable: None,
        comments: 0,
        checks: None,
        base_ref_name: "main".into(),
        updated_at: None,
        head_ref_name: "feature/fix-login".into(),
        additions: None,
        deletions: None,
        changed_files: None,
    };
    let first = PullRequest {
        review_decision: Some("CHANGES_REQUESTED".into()),
        mergeable: Some("CONFLICTING".into()),
        comments: 4,
        checks: Some(CheckSummary { total: 12, passed: 9, failed: 3, pending: 0, rollup: None }),
        ..pull(482, "Give up the refresh retry after three tries")
    };
    let second = PullRequest { state: PullRequestState::Merged, ..pull(471, "Earlier attempt") };
    let approved = PullRequest {
        review_decision: Some("APPROVED".into()),
        is_draft: true,
        checks: Some(CheckSummary { total: 6, passed: 6, failed: 0, pending: 0, rollup: None }),
        ..pull(133, "Show the sign-in page when the session has expired")
    };
    snapshot.pulls.insert(api.clone(), vec![first, second]);
    snapshot.pulls.insert(web.clone(), vec![approved]);
    let owner = |tool: &str, ago: i64| Ownership {
        session: None,
        tool: Some(tool.into()),
        pid: Some(1),
        started: Some(snapshot.minute * 60 - ago),
    };
    snapshot.locks.insert(api.clone(), LockState::Held(owner("Claude Code", 1_200)));
    snapshot.locks.insert(web.clone(), LockState::Stale(owner("Codex", 90_000)));
    snapshot.windows_readable = true;
    snapshot.windows.insert(api, baboon_core::windows::WindowState { open: 1, minimized: 0 });
    snapshot.windows.insert(web, baboon_core::windows::WindowState { open: 2, minimized: 2 });
    snapshot
}

/// The window's size is kept a moment after it changes, with nothing said to the app about
/// quitting, and is what the next window opens with.
#[test]
fn the_window_opens_at_the_size_it_was_left_at() {
    use baboon_app::window_place::{opening, watch, Place, STILL};
    let folder = std::env::temp_dir().join(format!("baboon-window-place-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join(baboon_app::window_place::FILE);
    let mut window = Driven::open(1200.0, 800.0, busy("cursor-dark"), |_| {});
    let first = window.cx.update(|cx| opening(&path, cx).0.get_bounds().size);
    assert_eq!(first, size(px(1320.0), px(860.0)), "nothing kept yet");
    let kept = path.clone();
    window.window.update(&mut window.cx, |_, window, cx| watch(kept, window, cx)).unwrap();
    for width in [1000.0, 1050.0, 1111.0] {
        gpui::AnyWindowHandle::from(window.window)
            .update(&mut window.cx, |_, window, cx| {
                window.resize(size(px(width), px(777.0)));
                window.bounds_changed(cx);
            })
            .unwrap();
    }
    window.settle();
    assert!(!path.exists(), "a drag is not a write at every step");
    window.cx.advance_clock(STILL);
    window.settle();
    assert_eq!(Place::load(&path).map(|place| place.bounds.size), Some(size(px(1111.0), px(777.0))));
    let next = window.cx.update(|cx| opening(&path, cx).0.get_bounds().size);
    assert_eq!(next, size(px(1111.0), px(777.0)));
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A page's tab answers over the bar's whole height and right up to the next tab, not only on
/// the pill that is drawn.
#[test]
fn a_tab_in_the_top_bar_is_as_tall_as_the_bar() {
    use baboon_app::topbar::{HEIGHT, PILL};
    let mut window = Driven::open(1400.0, 880.0, fixture("ember", ProjectScope::Current), |_| {});
    let pill = |window: &mut Driven, view| {
        window.run(baboon_app::Act::ShowMainView(view));
        window.read(|shell| shell.motion.slide_drawn("switcher")).expect("the capsule is drawn")
    };
    let repos = pill(&mut window, MainView::Repos);
    let pods = pill(&mut window, MainView::Pods);
    assert_eq!(f32::from(repos.size.height), PILL);
    // Pods showing, the next pill starts 4 points after its own: 3 is in the gap, the next tab's.
    let next = f32::from(pods.right());
    for (x, y) in [(next + 3.0, HEIGHT / 2.0), (next + 12.0, 1.0), (next + 12.0, HEIGHT - 1.0)] {
        window.run(baboon_app::Act::ShowMainView(MainView::Pods));
        window.click(x, y);
        assert_eq!(window.read(|shell| shell.selection.main_view), MainView::Repos, "{x} {y}");
    }
    let burn = pill(&mut window, MainView::SiliconBurn);
    window.run(baboon_app::Act::ShowMainView(MainView::Repos));
    window.hover(f32::from(burn.center().x), 3.0);
    window.picture("topbar-ember");
}

/// Settings sends a notification to try them out, a new banner at every click, even with the
/// agents' own switched off; a click on it goes nowhere.
#[test]
fn a_test_notification_is_sent_from_settings() {
    use baboon_app::settings::{titles, SettingsAct};
    use baboon_core::settings_catalog::Tab;
    let notes = std::rc::Rc::new(baboon_app::notify::Recording::default());
    let installed = notes.clone();
    let mut window = Driven::open(1400.0, 880.0, badged("cursor-dark"), |_| {});
    window.update(move |shell, _| shell.notifier = installed);
    window.run(baboon_app::Act::Settings(SettingsAct::Open(Some(Tab::Notifications))));
    window.settle();
    window.picture("settings-notifications");
    assert!(window.read(|shell| titles(shell, Tab::Notifications)).contains(&"Send a Test Notification".to_string()));
    for sent in 1..=2 {
        window.run(baboon_app::Act::Settings(SettingsAct::TestNotification));
        assert_eq!((notes.posted.borrow().len(), notes.withdrawn.borrow().len()), (sent, sent));
    }
    assert_eq!(notes.posted.borrow()[0].id, baboon_app::notify::TEST_ID);
    let showing = window.read(|shell| shell.selection.main_view);
    notes.clicked.borrow_mut().push(baboon_app::notify::Click { id: baboon_app::notify::TEST_ID.into(), run_now: false });
    window.window.update(&mut window.cx, |shell, window, cx| shell.take_note_clicks(window, cx)).unwrap();
    assert_eq!(window.read(|shell| shell.selection.main_view), showing);
}

/// Without Accessibility the Pods page says so, and Reset & Grant Again runs the reset off the
/// window's thread, never twice at once. Under test the reset is a counter.
#[cfg(target_os = "macos")]
#[test]
fn the_accessibility_banner_resets_an_older_builds_grant_once_per_click() {
    let mut snapshot = badged("cursor-dark");
    snapshot.windows_readable = false;
    let runs = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = runs.clone();
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| {
        shell.asks_accessibility = true;
        shell.app_icons.cursor = Some("/Applications/Cursor.app".into());
        shell.accessibility_reset = Some(std::sync::Arc::new(move || {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }));
    });
    window.picture("accessibility-banner");
    // While one is at work a click starts nothing.
    window.update(|shell, _| shell.resetting_accessibility = true);
    window.run(baboon_app::Act::ResetAccessibility);
    window.settle();
    assert_eq!(runs.load(std::sync::atomic::Ordering::SeqCst), 0);
    window.update(|shell, _| shell.resetting_accessibility = false);
    window.run(baboon_app::Act::ResetAccessibility);
    window.until("the reset to end", |shell| !shell.resetting_accessibility);
    assert_eq!(runs.load(std::sync::atomic::Ordering::SeqCst), 1);
    // Settings has the same way out, for a Mac without Cursor.
    window.run(baboon_app::Act::Settings(baboon_app::settings::SettingsAct::Open(Some(baboon_core::settings_catalog::Tab::DockedApps))));
    window.settle();
    window.picture("accessibility-settings");
    window.run(baboon_app::Act::Settings(baboon_app::settings::SettingsAct::Close));
    // With nothing to run (every test but this one) the click is nothing at all.
    window.update(|shell, _| shell.accessibility_reset = None);
    window.run(baboon_app::Act::ResetAccessibility);
    assert!(window.read(|shell| !shell.resetting_accessibility));
}

#[test]
fn a_worktree_wears_its_pull_request_its_lock_and_its_windows_wherever_it_is_shown() {
    use baboon_app::workbench::sidebar::{items, Item};
    let snapshot = badged("cursor-dark");
    let target = pod_target(&snapshot);
    let pod = target.clone();
    let worktrees: Vec<_> = snapshot.groups[0].pods[0].members.iter().map(|member| member.worktree.clone()).collect();
    // On the Pods page: a line under each member, a lock and a window dot beside it.
    let mut window = Driven::open(1400.0, 880.0, snapshot.clone(), |_| {});
    window.picture("badges-pods");
    // In the Workbench: the card's head, and a row under the commit graph for every pull
    // request of the branch, none for a worktree that has none.
    window.update(move |shell, cx| {
        shell.selection.activate_workbench(&pod);
        cx.notify();
    });
    window.settle();
    let rows = window.read(move |shell| {
        let rows = items(shell, &worktrees);
        rows.iter().filter_map(|item| if let Item::Pull(pr) = item { Some(pr.number) } else { None }).collect::<Vec<_>>()
    });
    assert_eq!(rows, [482, 471, 133]);
    window.picture("badges-workbench");
    // The tile of a pod open as a tab says so on the Repositories page only for a worktree
    // that is not a pod's; here the rows wear the pull request, the lock and the window word.
    let mut repos = Driven::open(1400.0, 880.0, with_repositories(snapshot), move |shell| {
        shell.selection.activate_workbench(&target);
        shell.selection.show_all_pods();
        shell.selection.show_main_view(MainView::Repos);
    });
    repos.picture("badges-repos");
}

#[test]
fn the_menu_bar_panel_lists_pods_and_repositories_and_acts_on_them() {
    use baboon_app::menubar::MenuBarAct;
    let snapshot = with_repositories(badged("cursor-dark"));
    let target = pod_target(&snapshot);
    let mut window = Driven::open(460.0, 760.0, snapshot, |shell| shell.menu_bar.alone = true);
    window.picture("menubar-pods");
    // The panel's page is its own: Repositories here moves nothing in the window.
    window.run(baboon_app::Act::MenuBar(MenuBarAct::Section(MainView::Repos)));
    // Dirty only is the window's filter, set from here without bringing the window up.
    assert!(baboon_app::menubar::is_quiet(&baboon_app::Act::SetScope(baboon_core::pods_page::ProjectScope::All)));
    window.run(baboon_app::Act::Repos(baboon_app::repos::ReposAct::ToggleDirtyOnly));
    assert!(window.read(|shell| shell.repos_dirty_only));
    window.picture("menubar-repos-dirty");
    // A worktree's trash asks in a menu, where it was clicked.
    let linked =
        window.read(|shell| shell.snapshot.worktrees.values().find(|worktree| !worktree.is_main).map(|worktree| worktree.path.clone()));
    if let Some(path) = linked {
        window.run(baboon_app::Act::Repos(baboon_app::repos::ReposAct::AskDelete { path }));
        let asked: Vec<String> = window.read(|shell| {
            shell.menu.as_ref().map(|menu| menu.items.iter().map(|item| item.title().to_string()).collect()).unwrap_or_default()
        });
        assert_eq!(asked.get(1).map(String::as_str), Some("Delete Worktree"));
        window.run(baboon_app::Act::DismissMenu);
    }
    window.run(baboon_app::Act::Repos(baboon_app::repos::ReposAct::ToggleDirtyOnly));
    assert_eq!(window.read(|shell| (shell.menu_bar.section, shell.selection.main_view)), (MainView::Repos, MainView::Pods));
    window.picture("menubar-repos");
    // Silicon Burn: today across every agent, and each provider's tightest window.
    let now = 1_795_000_000.0_f64 - 1_795_000_000.0_f64 % 86_400.0 + 43_200.0;
    window.update(move |shell, _| {
        use baboon_core::process::Provider;
        shell.burn.now = Some(now);
        shell.burn.calendar = baboon_core::usage::Calendar::Fixed(0);
        shell.burn.generated_at = now - 240.0;
        shell.burn.providers = vec![
            burnt(Provider::Codex, now, 300_000),
            burnt(Provider::ClaudeCode, now, 1_400_000),
            baboon_core::usage::ProviderUsage::new(Provider::Droid),
        ];
    });
    window.run(baboon_app::Act::MenuBar(MenuBarAct::Section(MainView::SiliconBurn)));
    window.picture("menubar-burn");
    window.run(baboon_app::Act::MenuBar(MenuBarAct::ShowProvider(baboon_core::process::Provider::Codex)));
    assert_eq!(
        window.read(|shell| (shell.selection.main_view, shell.burn.settings.page)),
        (MainView::SiliconBurn, baboon_core::usage::Page::Provider(baboon_core::process::Provider::Codex))
    );
    window.run(baboon_app::Act::ShowMainView(MainView::Pods));
    // The window's own pages are one act away from the panel.
    window.run(baboon_app::Act::MenuBar(MenuBarAct::ShowInWindow(MainView::GitOps)));
    assert_eq!(window.read(|shell| shell.selection.main_view), MainView::GitOps);
    window.run(baboon_app::Act::ShowMainView(MainView::Pods));
    // A click on a section's glyph shows it; back to the pods.
    window.click(143.0, 77.0);
    assert_eq!(window.read(|shell| shell.menu_bar.section), MainView::Repos);
    window.click(57.0, 77.0);
    assert_eq!(window.read(|shell| shell.menu_bar.section), MainView::Pods);
    // The "…" of a row is the pod's own menu, drawn in the panel; picking from it acts.
    window.click(380.0, 215.0);
    let titles = window.read(|shell| {
        shell
            .menu
            .as_ref()
            .map(|menu| menu.items.iter().map(|item| item.title().to_string()).filter(|title| !title.is_empty()).collect::<Vec<_>>())
    });
    let titles = titles.expect("the pod's menu");
    assert!(titles.iter().any(|title| title == "Delete Pod…") && titles.iter().any(|title| title.contains("Minimize")), "{titles:?}");
    window.picture("menubar-menu");
    window.run(baboon_app::Act::DismissMenu);
    // A button of the row acts and goes no further: the pod is not opened by it.
    window.click(406.0, 215.0);
    assert_eq!(window.read(|shell| shell.selection.workbench.clone()), None);
    // New Pod is the window's sheet.
    window.click(119.0, 123.0);
    assert!(window.read(|shell| matches!(shell.sheet, Some(baboon_app::sheets::Sheet::NewPod(_)))));
    window.run(baboon_app::Act::Sheet(baboon_app::sheets::SheetAct::Dismiss));
    // The row itself is the pod's windows — what is open comes to the front, and with nothing
    // open it opens in what the click setting names — never a tab in this window: Open
    // Workbench in the row's menu is that.
    window.click(160.0, 215.0);
    assert_eq!(window.read(|shell| shell.selection.workbench.clone()), None);
    let Target::Pod { project_id, slug } = target.clone() else { unreachable!() };
    window.run(baboon_app::Act::OpenPod { project: project_id, slug });
    assert_eq!(window.read(|shell| shell.selection.workbench.clone()), Some(target));
}

#[test]
fn the_menu_bar_panel_lists_what_is_under_way_and_answers_it_there() {
    use baboon_app::sheets::SheetAct;
    use baboon_core::operations::Progress;
    let mut window = Driven::open(460.0, 760.0, badged("cursor-dark"), |shell| shell.menu_bar.alone = true);
    window.update(|shell, cx| {
        let made = Progress::titled("Creating pod", "Pod created", "DEMO-123", &["Add worktrees", "Open the pod"]);
        shell.operations.begin(made, true, false).finish();
        let running = Progress::titled("Creating repository", "Repository created", "acme", &["Initialise git", "Push"]);
        shell.operations.begin(running, true, false);
        cx.notify();
    });
    window.settle();
    window.picture("menubar-activity");
    // The newest is first, and Abort is its second button: pressed here, it stops here.
    window.click(413.0, 164.0);
    let cancelled = window.read(|shell| shell.operations.list().iter().map(|one| one.cancel_requested).collect::<Vec<_>>());
    assert_eq!(cancelled, [false, true]);
    window.run(baboon_app::Act::Sheet(SheetAct::ClearFinished));
    assert_eq!(window.read(|shell| shell.operations.list().len()), 1);
    assert!(window.read(|shell| shell.sheet.is_none()));
}

#[test]
fn an_agent_that_finished_is_marked_until_its_page_is_looked_at() {
    use baboon_core::attention::{Alert, Event, Kind, Place};
    let mut snapshot = busy("cursor-dark");
    let now = baboon_core::time::now_seconds();
    let pod = snapshot.groups[0].pods[0].clone();
    let api = pod.members[0].worktree.path.clone();
    let outside = snapshot.running[&api].iter().filter_map(|item| item.session.clone()).find(|session| session.session_id == "s2").unwrap();
    let event = Event {
        session_id: outside.id(),
        kind: Kind::Finished,
        provider: outside.provider,
        title: outside.title.clone(),
        worktree_path: api.clone(),
        at: now - 125.0,
    };
    snapshot.attention = vec![event.clone()];
    let target = pod_target(&snapshot);
    let mut window = Driven::open(1400.0, 900.0, snapshot, |_| {});
    // The pod's card wears the mark, and so does its row in the menu bar's panel, under a
    // band that says what happened.
    assert!(window.read(|shell| shell.wants_attention(std::slice::from_ref(&api))));
    window.picture("attention-pods");
    window.update(|shell, cx| {
        shell.menu_bar.alone = true;
        cx.notify();
    });
    assert_eq!(
        window.read(|shell| baboon_app::alerts::line(shell, &shell.snapshot.attention[0], now)),
        "finished and is waiting for you · api · 2m"
    );
    window.picture("attention-panel");
    window.update(|shell, cx| {
        shell.menu_bar.alone = false;
        cx.notify();
    });
    // The alert the engine sends with it unfolds the sidebar down to the session's row; a
    // test hears no bell.
    let folded = baboon_app::workbench::sidebar::fold_key("elsewhere", &api);
    assert!(window.read(|shell| !shell.folds.contains(&folded) && !shell.sounds));
    let alert = Alert {
        event: event.clone(),
        sound: Some(("Glass".into(), baboon_core::attention::Tone::Finished)),
        notification: Some(("Claude Code finished and is waiting for you".into(), "Fix the login loop · api".into())),
        place: Place::Elsewhere,
    };
    // The notification goes to a recording stand-in: nothing reaches the system's centre.
    let notes = std::rc::Rc::new(baboon_app::notify::Recording::default());
    let installed = notes.clone();
    window.update(move |shell, cx| {
        shell.notifier = installed;
        shell.take_alerts(vec![alert], cx)
    });
    assert!(window.read(|shell| shell.folds.contains(&folded) && shell.heard.len() == 1));
    // One notification for the session, named by it.
    let named = baboon_app::notify::agent_id(&event.session_id);
    assert_eq!(
        *notes.posted.borrow(),
        [baboon_app::notify::Note {
            id: named.clone(),
            title: "Claude Code finished and is waiting for you".into(),
            body: "Fix the login loop · api".into(),
            run_now: false,
        }]
    );
    // Another tab in front: the pod's tab says an agent in it wants the user.
    window.run(baboon_app::Act::SelectTab(target.clone()));
    // The marks breathe: drawn here mid-breath, and a mark is reason enough for the clock.
    window.update(|shell, cx| {
        shell.motion = baboon_app::motion::Motion::frozen_at(0.6);
        cx.notify();
    });
    assert!(window.read(|shell| shell.motion_wanted()));
    window.picture("attention-sidebar");
    assert_eq!(window.read(|shell| shell.snapshot.attention.len()), 1, "the Overview is not the session");
    window.run(baboon_app::Act::Tick);
    assert_eq!(window.read(|shell| shell.snapshot.attention.len()), 1);
    // A click on the notification goes there: the conversation shows, seeing it clears the
    // mark, and the notification is taken back.
    window.run(baboon_app::Act::ShowAll);
    assert!(notes.withdrawn.borrow().is_empty());
    notes.clicked.borrow_mut().push(baboon_app::notify::Click { id: named.clone(), run_now: false });
    window.run(baboon_app::Act::Tick);
    let showing = window.read(|shell| (shell.selection.workbench.clone(), shell.selection.layout_for(None).focused_page()));
    assert_eq!(showing.1, baboon_core::panes::Page::Agent { id: event.session_id.clone() });
    assert!(showing.0.is_some());
    assert!(window.read(|shell| shell.snapshot.attention.is_empty()));
    assert_eq!(*notes.withdrawn.borrow(), [named]);
    // A click on a review request's notification opens the requests asked of the user.
    notes.clicked.borrow_mut().push(baboon_app::notify::Click { id: baboon_app::notify::review_id("Acme/API#7"), run_now: false });
    window.run(baboon_app::Act::Tick);
    assert!(window.read(|shell| {
        shell.selection.workbench.is_none()
            && shell.selection.main_view == MainView::GitOps
            && shell.gitops.pulls
            && shell.pulls.all
            && shell.pulls.board.mode == baboon_core::review_settings::Mode::Review
    }));
    // A tile says what a click does and what its marks mean.
    assert_eq!(baboon_app::pods::tile_help(true, true, false).lines().count(), 3, "{}", baboon_app::pods::tile_help(true, true, false));
    assert!(baboon_app::pods::tile_help(false, false, true).starts_with("Click to choose"));
    // A sound's name is one of the list, never a path.
    assert_eq!(baboon_app::alerts::sound_file("../../etc/passwd", baboon_core::attention::Tone::Finished), None);
    #[cfg(target_os = "macos")]
    assert_eq!(
        baboon_app::alerts::sound_file("Glass", baboon_core::attention::Tone::Stopped),
        Some(std::path::PathBuf::from("/System/Library/Sounds/Glass.aiff"))
    );
}

#[test]
fn a_strip_tab_dragged_along_the_strip_moves_and_down_into_the_window_opens_beside() {
    let snapshot = busy("cursor-dark");
    let pod = pod_target(&snapshot);
    let worktree = Target::Worktree { path: snapshot.groups[0].pods[0].members[0].worktree.path.clone() };
    let (first, second) = (pod.clone(), worktree.clone());
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| {
        shell.selection.activate_workbench(&second);
        shell.selection.activate_workbench(&first);
    });
    let open = |window: &mut Driven| window.read(|shell| shell.selection.open.clone());
    assert_eq!(open(&mut window), [worktree.clone(), pod.clone()]);
    // The pod's tab let go on the leading half of the first tab goes before it.
    window.hold((300.0, 60.0), &[(280.0, 62.0), (90.0, 60.0)]);
    assert_eq!(window.read(|shell| shell.strip_drag.as_ref().map(|drag| drag.slot())), Some(0));
    window.release((90.0, 60.0));
    assert_eq!(open(&mut window), [pod.clone(), worktree.clone()]);
    assert_eq!(window.read(|shell| shell.selection.workbench.clone()), Some(pod.clone()), "moving a tab selects nothing");

    // The tab showing, dragged down into the window: it is already what the window shows,
    // so no half is offered and nothing happens.
    window.hold((150.0, 60.0), &[(160.0, 90.0), (1100.0, 500.0)]);
    assert_eq!(window.read(|shell| shell.column_drop), None);
    window.release((1100.0, 500.0));
    assert!(window.read(|shell| !shell.selection.is_split()));

    // The other tab, held over the window's right half: that half is marked, and let go it
    // opens there beside what was showing, with the focus.
    window.hold((560.0, 60.0), &[(570.0, 90.0), (1100.0, 500.0)]);
    assert_eq!(window.read(|shell| shell.column_drop), Some((None, false)));
    window.picture("column-drop");
    window.release((1100.0, 500.0));
    let shape = |window: &mut Driven| {
        window.read(|shell| {
            let focused = shell.selection.focused_column;
            let columns = shell.selection.columns.iter();
            columns.map(|column| (shell.selection.content_of(column), Some(column.id) == focused)).collect::<Vec<_>>()
        })
    };
    use baboon_core::window::ColumnContent::Workbench;
    assert_eq!(shape(&mut window), [(Workbench(pod.clone()), false), (Workbench(worktree.clone()), true)]);
    assert_eq!(window.read(|shell| shell.column_drop), None);

    // A tab already in a column, let go over another: nothing is in two columns, the focus
    // goes to the one it is in.
    window.drag((150.0, 60.0), &[(160.0, 90.0), (800.0, 500.0)]);
    assert_eq!(shape(&mut window), [(Workbench(pod), true), (Workbench(worktree), false)]);
}

/// What an agent's interface looks like in a terminal: colours, a box, a prompt.
const AGENT_SCREEN: &str = concat!(
    "\x1b[38;5;208m \u{273b} \x1b[1mWelcome back\x1b[0m\r\n\r\n",
    "\x1b[2m  cwd: ~/code/api.worktrees/api.fix-login\x1b[0m\r\n\r\n",
    "\x1b[1;34m\u{23fa}\x1b[0m I'll look at how the session is refreshed.\r\n\r\n",
    "\x1b[32m\u{23fa}\x1b[0m \x1b[1mRead\x1b[0m(src/session/refresh.ts)\r\n",
    "  \x1b[2m\u{23bf}  Read 212 lines\x1b[0m\r\n\r\n",
    "\x1b[32m\u{23fa}\x1b[0m \x1b[1mUpdate\x1b[0m(src/session/refresh.ts)\r\n",
    "  \x1b[2m\u{23bf}\x1b[0m  \x1b[41;97m - if (retries > 0) retry();          \x1b[0m\r\n",
    "     \x1b[42;30m + if (retries < 3) retry();          \x1b[0m\r\n\r\n",
    "\x1b[38;5;244m\u{256d}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{256e}\x1b[0m\r\n",
    "\x1b[38;5;244m\u{2502}\x1b[0m > run the tests        \x1b[38;5;244m\u{2502}\x1b[0m\r\n",
    "\x1b[38;5;244m\u{2570}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{256f}\x1b[0m\r\n",
    "  \x1b[2m? for shortcuts\x1b[0m\x1b[2A\x1b[4G",
);

fn terminal_page() -> Page {
    Page::Terminal { id: Uuid::parse_str(TERMINAL).unwrap() }
}

#[test]
fn a_terminal_draws_what_the_program_printed_in_both_grounds() {
    for (theme, name) in [("cursor-dark", "terminal-dark"), ("baboon-classic", "terminal-light")] {
        let snapshot = busy(theme);
        let target = pod_target(&snapshot);
        let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| {
            shell.selection.activate_workbench(&target);
            shell.selection.change_layout(None, |layout| layout.display(&terminal_page(), false, false));
        });
        window.update(|shell, cx| {
            let view = cx.new(|cx| baboon_app::terminal::TerminalView::detached(&TERMINAL.to_uppercase(), 80, 24, cx));
            view.update(cx, |view, cx| view.feed(AGENT_SCREEN.as_bytes(), cx));
            shell.screens.insert(TERMINAL.to_uppercase(), view);
            cx.notify();
        });
        let (frame, size) = window.update(|shell, cx| {
            let view = shell.screens[&TERMINAL.to_uppercase()].read(cx);
            (view.frame(), view.size())
        });
        assert_eq!(frame.row_text(4), "\u{23fa} I'll look at how the session is refreshed.");
        assert_eq!(frame.cursor.map(|cursor| (cursor.0, cursor.1)), Some((3, 14)), "the cursor sits in the prompt box");
        // 1109 by 567 points of pane under the heads, the strip and the face bar, in 12.5-point Menlo, the padding off.
        assert_eq!(size, (145, 33), "the screen is fitted to its pane");
        window.picture(name);
    }
}

#[test]
fn a_link_in_a_terminal_is_underlined_under_the_pointer_and_opens_its_file_at_the_line() {
    let folder = std::env::temp_dir().join(format!("baboon-app-terminal-links-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let notes = folder.join("notes.txt");
    std::fs::write(&notes, "one\ntwo\nthree\nfour\nfive\n").unwrap();
    let notes = notes.to_str().unwrap().to_string();
    let snapshot = busy("cursor-dark");
    let target = pod_target(&snapshot);
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| {
        shell.selection.activate_workbench(&target);
        shell.selection.change_layout(None, |layout| layout.display(&terminal_page(), false, false));
    });
    let printed = format!("error in {notes}:4 here\r\nsee https://example.com/guide, then go on\r\nplain words and/or nothing");
    window.update(move |shell, cx| {
        let view = cx.new(|cx| baboon_app::terminal::TerminalView::detached(&TERMINAL.to_uppercase(), 80, 24, cx));
        view.update(cx, |view, cx| view.feed(printed.as_bytes(), cx));
        shell.screens.insert(TERMINAL.to_uppercase(), view);
        cx.notify();
    });
    let view = |shell: &Shell| shell.screens[&TERMINAL.to_uppercase()].clone();
    // The path with its line is one link; the address stops before the sentence's comma;
    // plain words are none.
    let (file, address, none) = window.update(move |shell, cx| {
        let view = view(shell).read(cx);
        (view.link_at(12, 0), view.link_at(8, 1), view.link_at(8, 2))
    });
    let (columns, text) = file.unwrap();
    assert_eq!(text, format!("{notes}:4"));
    assert_eq!(columns.start, 9);
    assert_eq!(address.unwrap().1, "https://example.com/guide");
    assert_eq!(none, None);

    // Under the pointer it is underlined, and only it; off it, nothing is.
    let (x, y) = window.update(move |shell, cx| view(shell).read(cx).place_of(12, 0).unwrap());
    window.hover(x, y);
    let hovered = window.update(move |shell, cx| view(shell).read(cx).hovered());
    assert_eq!(hovered, Some((0, columns)));
    window.picture("terminal-link-hover");
    let (x, y) = window.update(move |shell, cx| view(shell).read(cx).place_of(3, 2).unwrap());
    window.hover(x, y);
    assert_eq!(window.update(move |shell, cx| view(shell).read(cx).hovered()), None);

    // Opening it shows the file as source in the pane, the cursor on the line the text named.
    let opened = window.update(move |shell, cx| view(shell).update(cx, |view, cx| view.open_at(12, 0, cx)));
    assert!(opened);
    let showing = |shell: &Shell| shell.selection.layout_for(None).focused_page();
    assert_eq!(window.read(showing), Page::file(&notes));
    let at = notes.clone();
    window.until("the file's editor", move |shell| shell.files.editors.contains_key(&at));
    let at = notes.clone();
    let line = window.update(move |shell, cx| shell.files.editors[&at].read(cx).cursor_line());
    assert_eq!(line, 4);
    window.picture("terminal-link-opened");
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn a_real_shell_takes_the_keys_and_its_output_comes_back() {
    let snapshot = busy("cursor-dark");
    let target = pod_target(&snapshot);
    let folder = std::env::temp_dir().join(format!("baboon-app-terminal-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    // A bare shell, never the user's own: no profile, a prompt known in advance.
    let terminal = std::sync::Arc::new(baboon_core::hosted::Terminal::new(folder.to_str().unwrap(), None, "sh", None, None));
    let env = [("PATH", "/usr/bin:/bin"), ("TERM", "xterm-256color"), ("PS1", "ready> "), ("HOME", folder.to_str().unwrap())];
    terminal.start_with("/bin/sh", &[], env.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect()).unwrap();
    let id = terminal.id.clone();
    let page = Page::Terminal { id: Uuid::parse_str(&id).unwrap() };
    let shown = page.clone();
    let mut window = Driven::open(1100.0, 700.0, snapshot, move |shell| {
        shell.selection.activate_workbench(&target);
        shell.selection.change_layout(None, |layout| layout.display(&shown, false, false));
    });
    let hosted = vec![terminal.clone()];
    window.update(|shell, cx| {
        baboon_app::terminal::reconcile(&mut shell.screens, &hosted, 10_000, cx);
        shell.focus_terminal = Some(hosted[0].id.clone());
        cx.notify();
    });
    let text = |window: &mut Driven| window.update(|shell, cx| shell.screens.values().next().unwrap().read(cx).frame().text());
    let wait = |window: &mut Driven, wanted: &str| {
        let started = std::time::Instant::now();
        loop {
            let now = text(window);
            if now.contains(wanted) {
                return now;
            }
            assert!(started.elapsed() < std::time::Duration::from_secs(10), "waited for {wanted:?}, the screen shows:\n{now}");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    };
    wait(&mut window, "ready>");
    // The program was told the size its pane fits.
    let size = window.update(|shell, cx| shell.screens.values().next().unwrap().read(cx).size());
    assert_eq!((terminal.size().0 as usize, terminal.size().1 as usize), size);
    assert!(size.0 > 80 && size.1 > 25, "fitted to the pane, not left at the default: {size:?}");
    // Typed through the window's own key dispatch, as a user's keys arrive.
    window.type_text("echo baboon-$((6*7))");
    wait(&mut window, "ready> echo baboon-$((6*7))");
    window.keys("enter");
    // The answer, and the prompt back under it.
    wait(&mut window, "\nbaboon-42\nready>");
    // Control-C at a prompt gives a fresh one; a window shortcut still reaches the window.
    // The program says it has started before it is interrupted: a Control-C that arrives while
    // the shell is still starting it goes to the shell, and the program would run on.
    window.type_text("sh -c 'echo started; exec sleep 30'");
    wait(&mut window, "exec sleep 30'");
    window.keys("enter");
    wait(&mut window, "\nstarted\n");
    window.keys("ctrl-c");
    // The prompt is back before anything more is typed: an interrupt flushes what the
    // terminal had not yet handed to the shell, and keys typed into that would be lost.
    let started = std::time::Instant::now();
    loop {
        let now = text(&mut window);
        if now.contains("^C") && now.trim_end().ends_with("ready>") {
            break;
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(20), "waited for the prompt after ^C, the screen shows:\n{now}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    window.type_text("echo after-$((1+1))");
    window.keys("enter");
    wait(&mut window, "\nafter-2\nready>");
    window.picture("terminal-real-shell");
    // The program ends: a bar under the screen says so.
    terminal.terminate();
    let started = std::time::Instant::now();
    while terminal.is_running() {
        assert!(started.elapsed() < std::time::Duration::from_secs(10), "the shell never ended");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    window.update(|_, cx| cx.notify());
    window.picture("terminal-exited");
    window.keys("cmd-shift-w");
    assert!(window.read(|shell| shell.selection.workbench.is_none()), "⌘⇧W still closes the pod's tab from inside a terminal");
    let _ = std::fs::remove_dir_all(&folder);
}

fn git(folder: &std::path::Path, arguments: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(arguments)
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_DATE", "2026-01-02T03:04:05Z")
        .env("GIT_COMMITTER_DATE", "2026-01-02T03:04:05Z")
        .output()
        .unwrap();
    assert!(output.status.success(), "git {arguments:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// A repository with one commit and work on top of it: one file staged, one edited in two
/// places far apart, one new, one deleted.
fn repository(label: &str) -> std::path::PathBuf {
    let folder = std::env::temp_dir().join(format!("baboon-app-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(folder.join("src/session")).unwrap();
    let source = |changed: bool| {
        (1..=120)
            .map(|line| match (changed, line) {
                (true, 12) => "    let retries = 3; // was unbounded".to_string(),
                (true, 90) => "    log::warn!(\"gave up after {retries} tries\");".to_string(),
                (true, 91) => "    return Err(Error::GaveUp);".to_string(),
                _ => format!("    step_{line}();"),
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    };
    std::fs::write(folder.join("src/session/refresh.rs"), source(false)).unwrap();
    std::fs::write(folder.join("README.md"), "# api\n\nThe service.\n").unwrap();
    std::fs::write(folder.join("old.txt"), "going away\n").unwrap();
    git(&folder, &["init", "-q", "-b", "main"]);
    for (key, value) in [("user.name", "Test"), ("user.email", "test@example.com"), ("commit.gpgsign", "false")] {
        git(&folder, &["config", key, value]);
    }
    git(&folder, &["add", "-A"]);
    git(&folder, &["commit", "-q", "-m", "first"]);
    std::fs::write(folder.join("src/session/refresh.rs"), source(true)).unwrap();
    std::fs::write(folder.join("README.md"), "# api\n\nThe service, with a retry limit.\n").unwrap();
    git(&folder, &["add", "README.md"]);
    std::fs::write(folder.join("src/notes.txt"), "remember the limit\n").unwrap();
    std::fs::remove_file(folder.join("old.txt")).unwrap();
    folder
}

/// The busy fixture with its first worktree on a real repository.
fn on_repository(theme: &str, folder: &std::path::Path) -> (Snapshot, Target, String) {
    let mut snapshot = busy(theme);
    // Canonical, as git and the engine both write a path.
    let path = std::fs::canonicalize(folder).unwrap().to_str().unwrap().to_string();
    let old = snapshot.groups[0].pods[0].members[0].worktree.path.clone();
    snapshot.groups[0].pods[0].members[0].worktree.path = path.clone();
    if let Some(status) = snapshot.statuses.remove(&old) {
        snapshot.statuses.insert(path.clone(), status);
    }
    if let Some(running) = snapshot.running.remove(&old) {
        snapshot.running.insert(path.clone(), running);
    }
    snapshot.past.remove(&old);
    let target = pod_target(&snapshot);
    (snapshot, target, path)
}

#[test]
fn changes_list_diff_fold_stage_and_commit_against_a_real_repository() {
    let folder = repository("changes");
    let (snapshot, target, path) = on_repository("cursor-dark", &folder);
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    // The Changes head unfolds the list and shows the page.
    window.run(baboon_app::Act::ToggleChanges { path: path.clone() });
    let at = path.clone();
    window.until("the list and the first diff", move |shell| {
        shell.changes.get(&at).is_some_and(|state| state.list.is_some() && state.shown.is_some())
    });
    let state = |window: &mut Driven, read: &dyn Fn(&baboon_app::changes::Changes) -> String| {
        let at = path.clone();
        window.update(|shell, _| read(&shell.changes[&at]))
    };
    let names = |files: Vec<&baboon_core::changes::ChangedFile>| {
        files.iter().map(|file| format!("{} {}", file.status.letter(), file.path)).collect::<Vec<_>>().join(", ")
    };
    assert_eq!(state(&mut window, &|state| names(state.staged())), "M README.md");
    assert_eq!(state(&mut window, &|state| names(state.unstaged())), "D old.txt, ? src/notes.txt, M src/session/refresh.rs");
    assert_eq!(window.read(|shell| shell.selection.layout_for(None).focused_page()), Page::changes(&path));
    // The first file is picked by itself, on the side it has.
    assert_eq!(
        state(&mut window, &|state| format!("{:?}", state.selected.as_ref().map(|(file, side)| (file.path.clone(), side.title())))),
        "Some((\"README.md\", \"Staged\"))"
    );
    // The words that changed within a line are marked on the side that has them: here, what the new line gained.
    let at = path.clone();
    let marked = window.update(move |shell, _| {
        let shown = shell.changes[&at].shown.as_ref().unwrap();
        let mut marked: Vec<(bool, String)> = shown
            .lines
            .iter()
            .filter_map(|line| {
                let ranges = shown.marks.get(&(line.old_number, line.new_number))?;
                Some((line.old_number.is_some(), ranges.iter().map(|range| &line.text[range.clone()]).collect::<Vec<_>>().join("|")))
            })
            .collect();
        marked.sort();
        marked
    });
    assert_eq!(marked, [(false, ", with a retry limit".to_string())]);
    window.picture("changes-staged-file");

    // The edited file: two changes 78 lines apart, the unchanged stretches folded.
    let file = window
        .update(|shell, _| shell.changes[&path].unstaged().into_iter().find(|file| file.path.ends_with("refresh.rs")).cloned().unwrap());
    window.run(baboon_app::Act::SelectChange { path: path.clone(), file, side: baboon_core::changes::DiffSide::Unstaged, beside: false });
    let at = path.clone();
    window.until("the edited file's diff", move |shell| {
        shell.changes[&at].shown.as_ref().is_some_and(|shown| shown.diff.path.ends_with("refresh.rs"))
    });
    // The diff's lines are read for their colours with the diff: the added line's comment.
    let at = path.clone();
    let comment = window.update(move |shell, _| {
        let shown = shell.changes[&at].shown.as_ref().unwrap();
        let line = shown.lines.iter().find(|line| line.text.contains("// was unbounded")).unwrap();
        let spans = &shown.colors[&(line.old_number, line.new_number)];
        spans.iter().map(|span| (line.text[span.start..span.end].to_string(), span.kind)).collect::<Vec<_>>()
    });
    {
        use baboon_core::syntax::Kind;
        assert_eq!(
            comment,
            [("let".to_string(), Kind::Keyword), ("3".to_string(), Kind::Number), ("// was unbounded".to_string(), Kind::Comment)]
        );
    }
    let folded = |window: &mut Driven, side_by_side: bool| {
        let at = path.clone();
        window.update(move |shell, _| {
            let state = &shell.changes[&at];
            let shown = state.shown.as_ref().unwrap();
            let items = shown.items(side_by_side, &state.expanded);
            let gaps = items.iter().filter(|item| matches!(item, baboon_core::diff_fold::Item::Gap { .. })).count();
            (shown.added, shown.removed, gaps, items.len())
        })
    };
    let (added, removed, gaps, rows) = folded(&mut window, true);
    assert_eq!((added, removed, gaps), (3, 3, 3), "three lines replaced; folded before, between and after");
    assert!(rows < 40, "120 lines come to {rows} rows and bands");
    window.picture("changes-side-by-side");
    // Opening the band between the two changes puts its lines back.
    let at = path.clone();
    let first_gap = window.update(move |shell, _| {
        let state = &shell.changes[&at];
        state
            .shown
            .as_ref()
            .unwrap()
            .items(true, &state.expanded)
            .into_iter()
            .find_map(|item| if let baboon_core::diff_fold::Item::Gap { start, .. } = item { Some(start) } else { None })
            .unwrap()
    });
    let at = path.clone();
    window.update(move |shell, cx| {
        shell.changes.get_mut(&at).unwrap().expanded.insert(first_gap);
        cx.notify();
    });
    assert_eq!(folded(&mut window, true).2, 2);
    window.run(baboon_app::Act::SetDiffSideBySide { path: path.clone(), side_by_side: false });
    assert_eq!(folded(&mut window, false).2, 3, "the inline view folds its own rows");
    window.picture("changes-inline");

    // Staging one file moves it between the groups; git agrees.
    window.run(baboon_app::Act::Stage { path: path.clone(), files: vec!["src/notes.txt".into()] });
    let at = path.clone();
    window.until("the staged file", move |shell| shell.changes[&at].staged().len() == 2 && !shell.changes[&at].busy);
    assert_eq!(git(&folder, &["diff", "--cached", "--name-only"]).trim(), "README.md\nsrc/notes.txt");

    // A commit with no message is refused in words; with one, it takes what is staged.
    window.run(baboon_app::Act::Commit { path: path.clone() });
    assert_eq!(state(&mut window, &|state| state.error.clone().unwrap_or_default()), "Write a commit message first.");
    let at = path.clone();
    window.update(move |shell, cx| shell.changes[&at].message.clone().update(cx, |field, cx| field.set_text("Limit the retries", cx)));
    window.run(baboon_app::Act::Commit { path: path.clone() });
    let at = path.clone();
    window.until("the commit", move |shell| {
        shell.changes[&at].staged().is_empty() && !shell.changes[&at].busy && !shell.changes[&at].loading
    });
    assert_eq!(git(&folder, &["log", "-1", "--format=%s"]).trim(), "Limit the retries");
    assert_eq!(git(&folder, &["show", "--name-only", "--format=", "HEAD"]).trim(), "README.md\nsrc/notes.txt");
    assert_eq!(
        state(&mut window, &|state| names(state.unstaged())),
        "D old.txt, M src/session/refresh.rs",
        "what was not staged is still to do"
    );
    let at = path.clone();
    assert_eq!(window.update(move |shell, cx| shell.changes[&at].message.read(cx).text().to_string()), "", "the message is used up");

    // The branch's scope lists what the branch holds; here it is on its own base.
    window.run(baboon_app::Act::SetChangeScope { path: path.clone(), scope: baboon_core::changes::ChangeScope::Branch });
    let at = path.clone();
    window.until("the branch's list", move |shell| {
        shell.changes[&at].list.as_ref().is_some_and(|list| list.scope == baboon_core::changes::ChangeScope::Branch)
    });
    window.picture("changes-branch-scope");

    // Discarding asks first, in the file's own words; then the edit is gone from the disk.
    window.run(baboon_app::Act::SetChangeScope { path: path.clone(), scope: baboon_core::changes::ChangeScope::Working });
    let at = path.clone();
    window.until("the working list again", move |shell| {
        shell.changes[&at].list.as_ref().is_some_and(|list| list.scope == baboon_core::changes::ChangeScope::Working)
            && !shell.changes[&at].loading
    });
    let at = path.clone();
    let edited = window
        .update(move |shell, _| shell.changes[&at].unstaged().into_iter().find(|file| file.path.ends_with("refresh.rs")).cloned().unwrap());
    window.run(baboon_app::Act::AskDiscard { path: path.clone(), file: edited });
    let asked = window.read(|shell| match &shell.sheet {
        Some(baboon_app::sheets::Sheet::Question(question)) => (question.title.clone(), question.confirm.clone(), question.destructive),
        _ => Default::default(),
    });
    assert_eq!(asked, ("Discard changes to refresh.rs?".to_string(), "Discard Changes".to_string(), true));
    assert!(!git(&folder, &["status", "--porcelain"]).is_empty(), "nothing is thrown away by asking");
    window.picture("changes-discard-question");
    window.run(baboon_app::Act::Sheet(baboon_app::sheets::SheetAct::Submit));
    let at = path.clone();
    window.until("the edit is gone", move |shell| {
        !shell.changes[&at].busy && !shell.changes[&at].unstaged().iter().any(|file| file.path.ends_with("refresh.rs"))
    });
    assert_eq!(git(&folder, &["status", "--porcelain"]).trim(), "D old.txt");
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn the_file_tree_opens_folders_and_a_file_shows_as_source_or_as_a_page() {
    let folder = repository("files");
    std::fs::write(folder.join(".gitignore"), "build/\n").unwrap();
    std::fs::create_dir_all(folder.join("build")).unwrap();
    std::fs::write(folder.join("build/out.bin"), [0u8, 159, 146, 150]).unwrap();
    std::fs::write(
        folder.join("GUIDE.md"),
        "# The retry limit\n\nA session that **cannot** refresh gives up after `3` tries, as the [design note](https://example.com/note) says.\n\n## Steps\n\n1. Ask for a new token\n2. Wait, then ask again\n   - at most three times\n- [x] Limit added\n- [ ] Limit documented\n\n> Unbounded retries kept a dead session alive.\n\n```rust\nlet retries = 3;\nwhile retries > 0 {\n    refresh()?;\n}\n```\n\n| Setting | Value |\n| --- | --- |\n| retries | 3 |\n| backoff | 2 s |\n\n---\n\nThat is *all*.\n",
    )
    .unwrap();
    let (snapshot, target, path) = on_repository("cursor-dark", &folder);
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    window.run(baboon_app::Act::ToggleFiles { path: path.clone() });
    let at = path.clone();
    window.until("the tree and what changed", move |shell| {
        shell.files.listings.contains_key(&at)
            && shell.files.ignored.contains_key(&at)
            && shell.changes.get(&at).is_some_and(|state| state.list.is_some())
    });
    let rows = |window: &mut Driven| {
        let at = path.clone();
        window.update(move |shell, _| {
            let rows = baboon_app::files::tree_rows(&shell.files, &at).unwrap();
            rows.iter()
                .map(|row| format!("{}{}{}", "  ".repeat(row.level), row.entry.name, if row.ignored { " (ignored)" } else { "" }))
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(rows(&mut window), ["build (ignored)", "src", ".gitignore", "GUIDE.md", "README.md"]);
    // Opening a folder reads it; its rows come directly under it.
    window.run(baboon_app::Act::ToggleFolder { worktree: path.clone(), folder: format!("{path}/src") });
    let at = format!("{path}/src");
    window.until("the folder", move |shell| shell.files.listings.contains_key(&at));
    assert_eq!(rows(&mut window), ["build (ignored)", "src", "  session", "  notes.txt", ".gitignore", "GUIDE.md", "README.md"]);
    window.run(baboon_app::Act::ToggleFolder { worktree: path.clone(), folder: format!("{path}/src/session") });
    let at = format!("{path}/src/session");
    window.until("the folder inside it", move |shell| shell.files.listings.contains_key(&at));

    // One click shows a file in the preview tab; the next file takes its place.
    let showing = |shell: &Shell| shell.selection.layout_for(None).focused_page();
    let tabs = |shell: &Shell| shell.selection.layout_for(None).panes()[0].tabs.len();
    let source = format!("{path}/src/session/refresh.rs");
    window.run(baboon_app::Act::OpenFile { path: source.clone(), beside: false, keep: false });
    let at = source.clone();
    window.until("the source", move |shell| shell.files.docs.contains_key(&at));
    assert_eq!(window.read(showing), Page::file(&source));
    assert_eq!(window.read(tabs), 2);
    let at = source.clone();
    assert_eq!(
        window.update(move |shell, _| (shell.files.docs[&at].lines.len(), shell.files.docs[&at].lines[11].to_string())),
        (121, "    let retries = 3; // was unbounded".to_string())
    );
    window.picture("file-source");

    // ⌘F finds in the file: every place is marked, the first from the caret is selected,
    // Return goes on and ⇧Return back, round the ends.
    let finding = |window: &mut Driven| {
        let at = source.clone();
        window.update(move |shell, cx| {
            let editor = shell.files.editors[&at].read(cx);
            (editor.finding().map(|(query, said)| (query.to_string(), said)), editor.buffer.selected_text().to_string())
        })
    };
    let at = source.clone();
    let places =
        window.update(move |shell, cx| baboon_core::find::matches(shell.files.editors[&at].read(cx).text(), "step_1", 10_000).len());
    assert!(places > 10, "{places}");
    window.click(900.0, 500.0);
    window.keys("cmd-up");
    assert_eq!(finding(&mut window).0, None);
    window.keys("cmd-f");
    window.type_text("step_1");
    assert_eq!(finding(&mut window), (Some(("step_1".to_string(), format!("1 of {places}"))), "step_1".to_string()));
    window.picture("file-find");
    window.keys("enter");
    assert_eq!(finding(&mut window).0.unwrap().1, format!("2 of {places}"));
    window.keys("shift-enter shift-enter");
    assert_eq!(finding(&mut window).0.unwrap().1, format!("{places} of {places}"), "back past the first is the last");
    window.keys("cmd-g");
    assert_eq!(finding(&mut window).0.unwrap().1, format!("1 of {places}"));
    // Words that are nowhere say so and move nothing.
    window.type_text("zzz");
    assert_eq!(finding(&mut window), (Some(("step_1zzz".to_string(), "No results".to_string())), "step_1".to_string()));
    // Escape shuts the bar and hands the keys back to the text: ⌘F there opens it again
    // with what is selected.
    window.keys("escape");
    assert_eq!(finding(&mut window).0, None);
    window.keys("cmd-f");
    assert_eq!(finding(&mut window).0.unwrap().0, "step_1");
    window.keys("escape");
    // ⌥⌘F adds the second field. Return in it replaces the place selected and goes on to the
    // next; ⌥⌘Return replaces every place as one change, and one ⌘Z takes each back.
    let text_of = |window: &mut Driven| {
        let at = source.clone();
        window.update(move |shell, cx| shell.files.editors[&at].read(cx).text().to_string())
    };
    let untouched = text_of(&mut window);
    let count = |text: &str, word: &str| baboon_core::find::matches(text, word, 10_000).len();
    assert_eq!((count(&untouched, "step_11"), count(&untouched, "stage_11")), (11, 0));
    window.keys("cmd-up");
    window.keys(if cfg!(target_os = "macos") { "alt-cmd-f" } else { "ctrl-h" });
    window.type_text("step_11");
    let at = source.clone();
    let field = window.update(move |shell, cx| {
        let editor = shell.files.editors[&at].read(cx);
        assert!(editor.replacing());
        editor.replace_focus(cx).unwrap()
    });
    window.focus(&field);
    window.type_text("stage_11");
    window.picture("file-replace");
    window.keys("enter");
    let once = text_of(&mut window);
    assert_eq!((count(&once, "step_11"), count(&once, "stage_11")), (10, 1), "the place selected, and only it");
    assert_eq!(finding(&mut window), (Some(("step_11".to_string(), "1 of 10".to_string())), "step_11".to_string()), "on to the next");
    window.keys("alt-cmd-enter");
    let all = text_of(&mut window);
    assert_eq!((count(&all, "step_11"), count(&all, "stage_11")), (0, 11));
    assert_eq!(finding(&mut window).0.unwrap().1, "No results");
    window.keys("escape cmd-z");
    assert_eq!(text_of(&mut window), once, "every place came back with one undo");
    window.keys("cmd-z");
    assert_eq!(text_of(&mut window), untouched);

    // ⌃G asks for a line, or a line and a column; Return puts the caret there.
    window.keys("ctrl-g");
    let at = source.clone();
    assert!(window.update(move |shell, cx| shell.files.editors[&at].read(cx).going()));
    window.type_text("40:9");
    window.keys("enter");
    let at = source.clone();
    let (going, line, column) = window.update(move |shell, cx| {
        let editor = shell.files.editors[&at].read(cx);
        let caret = editor.caret();
        (editor.going(), editor.cursor_line(), caret - editor.buffer.line_start(editor.buffer.line_of(caret)) + 1)
    });
    assert_eq!((going, line, column), (false, 40, 9));
    // Escape gives up and moves nothing; a line past the end is the last one.
    window.keys("ctrl-g");
    window.type_text("7");
    window.keys("escape");
    let at = source.clone();
    assert_eq!(window.update(move |shell, cx| shell.files.editors[&at].read(cx).cursor_line()), 40);
    window.keys("ctrl-g");
    window.type_text("99999");
    window.keys("enter");
    let at = source.clone();
    let (line, lines) = window.update(move |shell, cx| {
        let editor = shell.files.editors[&at].read(cx);
        (editor.cursor_line(), editor.buffer.line_count())
    });
    assert_eq!(line, lines);
    let guide = format!("{path}/GUIDE.md");
    window.run(baboon_app::Act::OpenFile { path: guide.clone(), beside: false, keep: false });
    let at = guide.clone();
    window.until("the guide", move |shell| shell.files.docs.contains_key(&at));
    assert_eq!(window.read(tabs), 2, "the preview tab was replaced, not added to");
    let at = guide.clone();
    assert_eq!(window.update(move |shell, _| shell.files.docs[&at].blocks.len()), 13);
    window.picture("file-markdown");
    // Markdown shows as source when asked, and goes back.
    window.run(baboon_app::Act::ShowMarkdownSource { path: guide.clone(), source: true });
    window.picture("file-markdown-source");
    window.run(baboon_app::Act::ShowMarkdownSource { path: guide.clone(), source: false });
    // Kept, a file's tab stays when the next is previewed.
    window.run(baboon_app::Act::OpenFile { path: guide.clone(), beside: false, keep: true });
    window.run(baboon_app::Act::OpenFile { path: source.clone(), beside: false, keep: false });
    assert_eq!(window.read(tabs), 3);

    // A file written by something else is read again at the next look, and only then.
    std::fs::write(folder.join("GUIDE.md"), "# Rewritten\n\nShort now.\n").unwrap();
    window.run(baboon_app::Act::OpenFile { path: guide.clone(), beside: false, keep: true });
    let at = guide.clone();
    window.until("the rewritten guide", move |shell| shell.files.docs[&at].blocks.len() == 2);
    // What is not text says so instead of showing bytes.
    let binary = format!("{path}/build/out.bin");
    window.run(baboon_app::Act::OpenFile { path: binary.clone(), beside: false, keep: false });
    let at = binary.clone();
    window.until("the binary file", move |shell| shell.files.docs.contains_key(&at));
    let at = binary.clone();
    assert_eq!(window.update(move |shell, _| shell.files.docs[&at].preview.kind.clone()), baboon_core::documents::PreviewKind::Binary);
    // A tick drops what was read of files that no longer have a tab.
    let pane = window.read(|shell| shell.selection.layout_for(None).panes()[0].id);
    window.run(baboon_app::Act::ClosePaneTab { pane, page: Page::file(&binary) });
    window.run(baboon_app::Act::Tick);
    let at = binary.clone();
    assert!(!window.read(move |shell| shell.files.docs.contains_key(&at)));
    let _ = std::fs::remove_dir_all(&folder);
}

/// A Claude Code log's lines: two turns, the second still going.
fn log_lines() -> Vec<String> {
    let at = |second: u32| format!("2026-09-08T10:00:{second:02}.000Z");
    let user = |text: &str, second: u32| {
        serde_json::json!({"type": "user", "message": {"role": "user", "content": text}, "timestamp": at(second)}).to_string()
    };
    let says = |content: serde_json::Value, second: u32| {
        serde_json::json!({"type": "assistant", "message": {"model": "claude-fable-5-2", "role": "assistant", "content": content}, "timestamp": at(second)}).to_string()
    };
    let result = |id: &str, text: &str, failed: bool, second: u32| {
        serde_json::json!({"type": "user", "message": {"role": "user", "content": [{"tool_use_id": id, "type": "tool_result", "content": text, "is_error": failed}]}, "timestamp": at(second)})
            .to_string()
    };
    vec![
        user("Make the retry loop give up after three tries", 1),
        says(serde_json::json!([{"type": "thinking", "thinking": "The loop has no bound; find where it is."}]), 2),
        says(
            serde_json::json!([{"type": "tool_use", "id": "t1", "name": "Grep", "input": {"pattern": "fn refresh", "path": "/w/src"}}]),
            3,
        ),
        result("t1", "src/session/refresh.rs:12:fn refresh()", false, 4),
        says(
            serde_json::json!([{"type": "tool_use", "id": "t2", "name": "Edit", "input": {"file_path": "/w/src/session/refresh.rs", "old_string": "loop {\n    refresh();\n}", "new_string": "for _ in 0..3 {\n    refresh();\n}\nreturn Err(GaveUp);"}}]),
            6,
        ),
        result("t2", "The file was updated.", false, 7),
        says(
            serde_json::json!([{"type": "tool_use", "id": "t3", "name": "Bash", "input": {"command": "cargo test --lib session", "description": "Run the session tests"}}]),
            8,
        ),
        result("t3", "running 4 tests\ntest session::gives_up ... ok\ntest result: ok. 4 passed", false, 21),
        says(
            serde_json::json!([{"type": "text", "text": "The loop now **gives up after three tries**:\n\n- `refresh()` is called at most 3 times\n- then it returns `Err(GaveUp)`\n\nAll four session tests pass."}]),
            22,
        ),
        user("Now run the whole suite, as https://example.test/ci says (and http://localhost:3000/status).", 40),
        says(serde_json::json!([{"type": "tool_use", "id": "t4", "name": "Bash", "input": {"command": "cargo test"}}]), 41),
        result("t4", "Exit code 101\ntest web::login ... FAILED", true, 55),
    ]
}

#[test]
fn a_sessions_context_and_spend_stand_at_the_head_of_its_page_and_open_their_accounts() {
    use baboon_app::indicators::{About, Popover};
    use baboon_core::pricing::Tokens;
    use baboon_core::spend::{CompactionRecord, ContextUsage, SessionContext, SpendShare};
    let mut snapshot = busy("cursor-dark");
    let api = snapshot.running.keys().next().unwrap().clone();
    let now = snapshot.minute as f64 * 60.0;
    let session = snapshot.running.get_mut(&api).unwrap()[0].session.as_mut().unwrap();
    session.model = Some("claude-fable-5-2".into());
    session.effort = Some("high".into());
    session.context = Some(SessionContext {
        usage: ContextUsage {
            used: 412_000,
            input: 6_000,
            cached: 390_000,
            cache_creation: 16_000,
            output: 2_400,
            thinking: 900,
            at: Some(now - 120.0),
        },
        window: Some(1_000_000),
        window_reported: false,
        totals: None,
    });
    session.compactions = 2;
    session.last_compaction = Some(now - 3_600.0);
    session.last_compaction_record = Some(CompactionRecord {
        trigger: Some("auto".into()),
        before: Some(960_000),
        after: Some(41_000),
        dropped_so_far: Some(1_800_000),
    });
    session.spend.own = SpendShare {
        tokens: Tokens { input: 900_000, cache_read: 310_000_000, cache_write: 7_000_000, output: 1_100_000, reasoning: 300_000 },
        requests: 842,
        cost_usd: 512.4,
        ..Default::default()
    };
    session.spend.subagents = SpendShare {
        tokens: Tokens { input: 40_000, cache_read: 2_000_000, output: 60_000, ..Default::default() },
        requests: 31,
        cost_usd: 4.1,
        ..Default::default()
    };
    let id = session.id();
    let target = pod_target(&snapshot);
    let pod = target.clone();
    let mut window = Driven::open(1400.0, 1000.0, snapshot, move |shell| shell.selection.activate_workbench(&target));

    // The Overview carries the pod's figure: every session its worktrees have had.
    let paths: Vec<String> = window.read(|shell| shell.snapshot.running.keys().cloned().collect());
    let spent = window.read(move |shell| baboon_app::indicators::spend_in(shell, &paths));
    assert_eq!(baboon_app::indicators::pod_tokens(&spent), 321_100_000);
    window.picture("spend-overview");
    let at = gpui::point(px(700.0), px(300.0));
    window.run(baboon_app::Act::Popover(Some(Popover { position: at, about: About::PodSpend { target: pod.clone() } })));
    window.picture("spend-pod-account");
    // Asked for again, the account goes away.
    window.run(baboon_app::Act::Popover(Some(Popover { position: at, about: About::PodSpend { target: pod } })));
    assert!(window.read(|shell| shell.popover.is_none()));

    // The session's page: the ring with its share, the figure, and each one's account.
    window.run(baboon_app::Act::Open { page: Page::Agent { id: id.clone() }, beside: false });
    window.picture("session-head");
    window.run(baboon_app::Act::Popover(Some(Popover { position: at, about: About::Context { session: id.clone() } })));
    window.picture("context-account");
    window.run(baboon_app::Act::Popover(Some(Popover { position: at, about: About::Spend { session: id.clone() } })));
    assert_eq!(window.read(|shell| shell.popover.as_ref().map(|popover| popover.about.clone())), Some(About::Spend { session: id }));
    window.picture("spend-account");
}

/// Three pages in narrow panes: each head says whose page it is, in the repository's own menu
/// on a right-click, and a conversation read back through offers the way to its end.
#[test]
fn narrow_pages_keep_whose_they_are_and_a_way_to_the_end() {
    let folder = repository("narrow");
    let log = folder.join(".git/s1.jsonl");
    let lines = log_lines();
    std::fs::write(&log, format!("{}\n", lines.join("\n"))).unwrap();
    let (mut snapshot, target, path) = on_repository("baboon-classic", &folder);
    let session = snapshot.running.get_mut(&path).unwrap()[0].session.as_mut().unwrap();
    session.transcript = Some(log);
    let id = session.id();
    let mut window = Driven::open(1400.0, 700.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    window.run(baboon_app::Act::Open { page: Page::Agent { id: id.clone() }, beside: false });
    window.run(baboon_app::Act::Open { page: Page::Graph { path: path.clone() }, beside: true });
    window.run(baboon_app::Act::Open { page: Page::changes(&path), beside: true });
    let (at, talk) = (path.clone(), id.clone());
    window.until("all three pages", move |shell| {
        shell.changes.get(&at).is_some_and(|state| state.shown.is_some())
            && shell.graphs.get(&at).is_some_and(|graph| graph.history.is_some())
            && shell.talks.get(&talk).is_some_and(|talk| talk.loaded)
    });
    // Drawn once at its end, then read back to its start.
    window.picture("narrow-pages");
    let at = id.clone();
    window.update(move |shell, cx| {
        shell.talks[&at].list.scroll_to(gpui::ListOffset { item_ix: 0, offset_in_item: gpui::px(0.0) });
        cx.notify();
    });
    window.picture("narrow-pages-scrolled");
    let at = id.clone();
    let top = move |shell: &Shell| shell.talks[&at].list.logical_scroll_top().item_ix;
    assert_eq!(window.read(top.clone()), 0);
    // The button stands in the list's corner, over the composer.
    let right = 290.0
        + window.read(|shell| {
            let layout = shell.selection.layout_for(None);
            let within = baboon_core::windows::Rect::new(0.0, 0.0, 1110.0, 560.0);
            baboon_core::panes::Geometry::resolve(&layout.root, within, 180.0, 1.0, &Default::default()).panes[0].rect.width as f32
        });
    window.click(right - 40.0, 700.0 - 53.0 - 25.0);
    assert!(window.read(top) > 0, "back at the end");
    // The Changes page is the last: its swatch is the first thing in its head.
    let left = window.read(|shell| {
        let layout = shell.selection.layout_for(None);
        let within = baboon_core::windows::Rect::new(0.0, 0.0, 1110.0, 560.0);
        baboon_core::panes::Geometry::resolve(&layout.root, within, 180.0, 1.0, &Default::default()).panes[2].rect.x as f32
    });
    window.press(290.0 + left + 26.0, 202.0, gpui::MouseButton::Right);
    let titles = window.read(|shell| shell.menu.as_ref().map(|menu| menu.items.len()));
    let expected = window.read(|shell| {
        let worktree = &shell.snapshot.groups[0].pods[0].members[0].worktree;
        baboon_app::pod_menu::worktree(shell, worktree).len()
    });
    assert_eq!(titles, Some(expected), "the repository's own menu");
    let _ = std::fs::remove_dir_all(&folder);
}

/// A message typed to a session that has ended is held while the session is continued in a
/// terminal here; when the CLI never comes up the words go back in the field and the page says so.
#[test]
fn a_message_to_an_ended_session_is_held_until_its_cli_is_ready() {
    let snapshot = busy("cursor-dark");
    let ended = snapshot.past.values().flatten().find(|session| session.state == baboon_core::sessions::State::Ended).cloned();
    let ended = ended.expect("the fixture has a past session");
    let id = ended.id();
    let target = pod_target(&snapshot);
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    window.run(baboon_app::Act::Open { page: Page::Agent { id: id.clone() }, beside: false });
    let at = id.clone();
    window.until("the conversation", move |shell| shell.talks.get(&at).is_some_and(|talk| talk.loaded));
    let at = id.clone();
    window.update(move |shell, cx| {
        shell.talks[&at].message.update(cx, |field, cx| field.set_text("and now the edge cases", cx));
        shell.send_to_agent(&at, cx);
    });
    let state = |window: &mut Driven| {
        let at = id.clone();
        window.update(move |shell, cx| {
            let talk = &shell.talks[&at];
            (talk.pending.clone(), talk.note.clone().unwrap_or_default(), talk.message.read(cx).text().to_string())
        })
    };
    let (pending, note, field) = state(&mut window);
    assert_eq!((pending.as_deref(), field.as_str()), (Some("and now the edge cases"), ""));
    assert!(note.starts_with("Continuing the session in a terminal here"), "{note}");
    window.picture("conversation-ended-sending");
    // A second Return while it is held sends nothing twice.
    let at = id.clone();
    window.update(move |shell, cx| {
        shell.talks[&at].message.update(cx, |field, cx| field.set_text("again", cx));
        shell.send_to_agent(&at, cx);
    });
    assert_eq!(state(&mut window).0.as_deref(), Some("and now the edge cases"));
    let at = id.clone();
    window.update(move |shell, cx| shell.talks[&at].message.update(cx, |field, cx| field.set_text("", cx)));
    // Nothing comes up (there is no engine here): after its patience the words are handed back.
    for _ in 0..50 {
        window.pass(std::time::Duration::from_millis(600));
    }
    let (pending, note, field) = state(&mut window);
    assert_eq!((pending, field.as_str()), (None, "and now the edge cases"));
    assert!(note.contains("did not become ready in time"), "{note}");
}

#[test]
fn a_conversation_reads_as_turns_with_steps_that_open_and_goes_on_as_the_log_grows() {
    let folder = std::env::temp_dir().join(format!("baboon-app-talk-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let log = folder.join("s1.jsonl");
    let lines = log_lines();
    std::fs::write(&log, format!("{}\n", lines[..9].join("\n"))).unwrap();
    let mut snapshot = busy("cursor-dark");
    let api = snapshot.running.keys().next().unwrap().clone();
    let session = snapshot.running.get_mut(&api).unwrap()[0].session.as_mut().unwrap();
    session.transcript = Some(log.clone());
    session.model = Some("claude-fable-5-2".into());
    let id = session.id();
    let target = pod_target(&snapshot);
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    window.run(baboon_app::Act::Open { page: Page::Agent { id: id.clone() }, beside: false });
    let at = id.clone();
    window.until("the conversation", move |shell| shell.talks.get(&at).is_some_and(|talk| talk.loaded));
    let shape = |window: &mut Driven| {
        let at = id.clone();
        window.update(move |shell, _| {
            let talk = &shell.talks[&at];
            let turns: Vec<String> = talk
                .read
                .turns
                .iter()
                .map(|turn| format!("{} items, {}", turn.items.len(), turn.tally.summary().unwrap_or_default()))
                .collect();
            (turns, talk.rows.len(), talk.list.item_count())
        })
    };
    // One turn: thinking, three steps, a reply. The thinking is not a row until it is asked for.
    assert_eq!(shape(&mut window), (vec!["5 items, 1 command · 1 file edited · 1 search".to_string()], 5, 5));
    window.run(baboon_app::Act::ToggleThinking);
    assert_eq!(shape(&mut window).1, 6, "a first line and five rows");
    let at = id.clone();
    let steps = window.update(move |shell, _| {
        let turn = &shell.talks[&at].read.turns[0];
        turn.steps()
            .iter()
            .map(|step| {
                let (glyph, title, note) = baboon_app::conversation::step_line(step);
                format!("{glyph} {title} {}", note.unwrap_or_default())
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(
        steps,
        ["search fn refresh w/src", "pencil session/refresh.rs +2 −1", "terminal cargo test --lib session Run the session tests"]
    );
    let at = id.clone();
    assert_eq!(
        window.update(move |shell, _| shell.talks[&at].read.replies.values().next().map(Vec::len)),
        Some(4),
        "the reply was cut into blocks as it was read"
    );
    // A step opens to its detail and closes again; opening all at once does the same for each.
    let turn = {
        let at = id.clone();
        window.update(move |shell, _| shell.talks[&at].read.turns[0].id.clone())
    };
    let edit = {
        let at = id.clone();
        window.update(move |shell, _| shell.talks[&at].read.turns[0].steps()[1].id.clone())
    };
    // The edit is a small diff: open without being asked, and closed by a hand that stays closed.
    let open = |window: &mut Driven, step: &str| {
        let (at, step) = (id.clone(), step.to_string());
        window.update(move |shell, _| {
            let talk = &shell.talks[&at];
            let turn = &talk.read.turns[0];
            let found = turn.steps().into_iter().find(|one| one.id == step).unwrap();
            baboon_app::conversation::step_open(&talk.opened, &talk.closed, turn, found, true)
        })
    };
    assert!(open(&mut window, &edit), "a small diff shows itself");
    window.picture("conversation-step-open");
    window.run(baboon_app::Act::ToggleStep { session: id.clone(), step: edit.clone() });
    assert!(!open(&mut window, &edit));
    window.run(baboon_app::Act::ToggleStep { session: id.clone(), step: edit.clone() });
    assert!(open(&mut window, &edit));
    // A block's right-click copies what was asked and answered; a step's, what it ran and made.
    let titles = |window: &mut Driven| -> Vec<String> {
        window.read(|shell| {
            shell.menu.as_ref().map(|menu| menu.items.iter().map(|item| item.title().to_string()).collect()).unwrap_or_default()
        })
    };
    window.run(baboon_app::Act::TurnMenu { session: id.clone(), turn: turn.clone() });
    assert_eq!(
        titles(&mut window),
        [
            "Copy Prompt",
            "Copy Reply",
            "Copy Block as Markdown",
            "",
            "Reveal Changed File in Finder",
            "Copy Changed File Paths",
            "",
            "Fold Block",
            "Open All Steps"
        ]
    );
    window.run(baboon_app::Act::StepMenu { session: id.clone(), step: edit.clone() });
    assert_eq!(
        titles(&mut window),
        ["Open File", "Reveal in Finder", "Copy Path", "Copy Output", "Copy Diff", "Copy Input as JSON", "", "Close"]
    );
    window.update(|shell, _| shell.menu = None);
    // ⌥⌘F: what is typed is looked for in every block, and how many hold it is said.
    window.keys("alt-cmd-f");
    let at = id.clone();
    assert!(window.read(move |shell| shell.talks[&at].finding));
    window.type_text("REFRESH");
    let at = id.clone();
    window.until("the one block that holds it", move |shell| shell.talks[&at].matched.as_ref().is_some_and(|matched| matched.len() == 1));
    window.picture("conversation-find");
    window.type_text("zzz");
    let at = id.clone();
    window.until("no block holds that", move |shell| shell.talks[&at].matched.as_ref().is_some_and(|matched| matched.is_empty()));
    // The block is its first line alone while nothing in it matches; Escape puts all back.
    assert_eq!(shape(&mut window).1, 1);
    window.keys("escape");
    let at = id.clone();
    assert!(window.read(move |shell| !shell.talks[&at].finding && shell.talks[&at].matched.is_none()));
    assert_eq!(shape(&mut window).1, 6);
    window.run(baboon_app::Act::ToggleSteps { session: id.clone(), turn: turn.clone() });
    let at = id.clone();
    assert_eq!(window.update(move |shell, _| shell.talks[&at].opened.len()), 3);
    window.picture("conversation-all-open");
    window.run(baboon_app::Act::ToggleSteps { session: id.clone(), turn: turn.clone() });
    let at = id.clone();
    assert_eq!(window.update(move |shell, _| shell.talks[&at].opened.len()), 0);

    // The log grows: the next look reads only what was added, and the rows are added to.
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
    writeln!(file, "{}", lines[9..].join("\n")).unwrap();
    drop(file);
    window.run(baboon_app::Act::Tick);
    let at = id.clone();
    window.until("the second turn", move |shell| shell.talks[&at].read.turns.len() == 2);
    assert_eq!(
        shape(&mut window),
        (vec!["5 items, 1 command · 1 file edited · 1 search".to_string(), "1 items, 1 command".to_string()], 8, 8)
    );
    // The links written in a block are in its menu, each to open or copy, and all at once.
    let second = {
        let at = id.clone();
        window.update(move |shell, _| shell.talks[&at].read.turns[1].id.clone())
    };
    window.run(baboon_app::Act::TurnMenu { session: id.clone(), turn: second });
    let links = window.read(|shell| {
        let menu = shell.menu.as_ref().unwrap();
        let found = menu.items.iter().find(|item| item.title() == "2 Links").expect("the links of the block");
        match found {
            baboon_app::menu::MenuItem::Submenu { items, .. } => items.iter().map(|item| item.title().to_string()).collect::<Vec<_>>(),
            _ => Vec::new(),
        }
    });
    assert_eq!(links, ["https://example.test/ci", "http://localhost:3000/status", "", "Copy All Links"]);
    window.update(|shell, _| shell.menu = None);
    let at = id.clone();
    let failed = window.update(move |shell, _| {
        let step = shell.talks[&at].read.turns[1].steps()[0].clone();
        (step.status, step.exit_code())
    });
    assert_eq!(failed, (baboon_core::conversation::StepStatus::Failed, Some(101)));
    // Folding a turn leaves its first line; the list is spliced, not rebuilt.
    window.run(baboon_app::Act::ToggleTurn { session: id.clone(), turn: turn.clone() });
    assert_eq!(shape(&mut window).1, 3);
    window.picture("conversation-folded");
    window.run(baboon_app::Act::ToggleTurn { session: id.clone(), turn });
    assert_eq!(shape(&mut window).1, 8);
    window.picture("conversation");

    // ⌘↑ and ⌘↓ walk the blocks: up from nothing is the last one, on past the last lets go.
    let selected = |window: &mut Driven| {
        let at = id.clone();
        window.update(move |shell, _| shell.talks[&at].selected.clone())
    };
    let at = id.clone();
    let turns: Vec<String> = window.update(move |shell, _| shell.talks[&at].read.turns.iter().map(|turn| turn.id.clone()).collect());
    let focus = window.update(|shell, cx| gpui::Focusable::focus_handle(shell, cx));
    window.focus(&focus);
    let (up, down) = if cfg!(target_os = "macos") { ("cmd-up", "cmd-down") } else { ("ctrl-shift-up", "ctrl-shift-down") };
    assert_eq!(selected(&mut window), None);
    window.keys(up);
    assert_eq!(selected(&mut window), Some(turns[1].clone()));
    window.keys(up);
    window.keys(up);
    assert_eq!(selected(&mut window), Some(turns[0].clone()), "up from the first stays there");
    window.picture("conversation-block-selected");
    // ⇧⌘C copies the block as Markdown: what was asked, and what was answered.
    window.keys("cmd-shift-c");
    let at = id.clone();
    let asked = window.update(move |shell, _| shell.talks[&at].read.turns[0].prompt.as_ref().unwrap().text.clone());
    let copied = window.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text())).unwrap();
    assert!(copied.contains(&asked), "{copied}");
    window.keys(down);
    assert_eq!(selected(&mut window), Some(turns[1].clone()));
    window.keys(down);
    assert_eq!(selected(&mut window), None, "past the last: the list follows the log again");
    // Escape lets a selection go.
    window.keys(down);
    assert_eq!(selected(&mut window), Some(turns[0].clone()));
    window.keys("escape");
    assert_eq!(selected(&mut window), None);
    // A step's long text is shown whole when asked, and cut again when asked again.
    let at = id.clone();
    let step = window.update(move |shell, _| shell.talks[&at].read.turns[0].steps()[0].id.clone());
    window.run(baboon_app::Act::ToggleLines { session: id.clone(), step: step.clone() });
    let at = id.clone();
    assert!(window.update(move |shell, _| shell.talks[&at].whole.contains(&step)));
    let at = id.clone();
    let step = window.update(move |shell, _| shell.talks[&at].read.turns[0].steps()[0].id.clone());
    window.run(baboon_app::Act::ToggleLines { session: id.clone(), step });
    let at = id.clone();
    assert!(window.update(move |shell, _| shell.talks[&at].whole.is_empty()));

    // A look with nothing new publishes nothing: the same turns are still the ones shown.
    let at = id.clone();
    let before = window.update(move |shell, _| std::sync::Arc::as_ptr(&shell.talks[&at].read) as usize);
    window.run(baboon_app::Act::Tick);
    std::thread::sleep(std::time::Duration::from_millis(150));
    window.settle();
    let at = id.clone();
    assert_eq!(window.update(move |shell, _| std::sync::Arc::as_ptr(&shell.talks[&at].read) as usize), before);
    // Closing the tab lets go of what was read.
    let pane = window.read(|shell| shell.selection.layout_for(None).panes()[0].id);
    window.run(baboon_app::Act::ClosePaneTab { pane, page: Page::Agent { id: id.clone() } });
    window.run(baboon_app::Act::Tick);
    assert!(!window.read(move |shell| shell.talks.contains_key(&id)));
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn a_file_is_typed_into_saved_in_place_and_a_save_over_someone_elses_write_asks_first() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let folder = repository("editing");
    let (snapshot, target, path) = on_repository("cursor-dark", &folder);
    let notes = format!("{path}/src/notes.txt");
    std::fs::write(&notes, "first line\n    second line\n").unwrap();
    std::fs::set_permissions(&notes, std::fs::Permissions::from_mode(0o640)).unwrap();
    let link = format!("{path}/link.txt");
    std::os::unix::fs::symlink(&notes, &link).unwrap();
    let inode = std::fs::metadata(&notes).unwrap().ino();
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    let open = |window: &mut Driven, file: &str| {
        window.run(baboon_app::Act::OpenFile { path: file.to_string(), beside: false, keep: true });
        let at = file.to_string();
        window.until("the editor", move |shell| shell.files.editors.contains_key(&at));
    };
    let text = |window: &mut Driven, file: &str| {
        let at = file.to_string();
        window.update(move |shell, cx| shell.files.editors[&at].read(cx).text().to_string())
    };
    let dirty = |window: &mut Driven, file: &str| {
        let at = file.to_string();
        window.read(move |shell| shell.files.edits.is_dirty(&at))
    };
    let saved = |window: &mut Driven, file: &str| {
        let at = file.to_string();
        window.until("the save and the read back", move |shell| !shell.files.edits.is_dirty(&at) && shell.files.edits.text(&at).is_none());
    };
    open(&mut window, &notes);
    assert_eq!(text(&mut window, &notes), "first line\n    second line\n");

    // A click takes the keyboard; typing makes the file unsaved, and its tab and head say so.
    window.click(900.0, 500.0);
    window.keys("cmd-up");
    window.type_text("a note");
    window.keys("enter");
    assert_eq!(text(&mut window, &notes), "a note\nfirst line\n    second line\n");
    assert!(dirty(&mut window, &notes));
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "first line\n    second line\n", "nothing is written until a save");
    window.picture("file-editing");
    // ⌘Q with a file unsaved asks first, naming it; Cancel leaves everything as it was, and
    // only Quit Anyway lets the window close.
    use baboon_app::app_menu::QuitAct;
    window.keys("cmd-q");
    assert_eq!(window.read(|shell| shell.quit_prompt.clone()), Some(leaving(&notes)));
    window.picture("quit-unsaved");
    assert!(!window.update(|shell, cx| shell.may_quit(cx)), "the close button gets the same answer");
    window.run(baboon_app::Act::Quit(QuitAct::Cancel));
    assert!(window.read(|shell| shell.quit_prompt.is_none() && !shell.quit_allowed));
    assert!(dirty(&mut window, &notes));
    // The panes answer to their keys: ⌘\ splits to the right, ⌘⌥] moves on, ⌃⌘W closes.
    let panes = |window: &mut Driven| window.read(|shell| shell.selection.layout.panes().len());
    assert_eq!(panes(&mut window), 1);
    window.keys("cmd-\\");
    assert_eq!(panes(&mut window), 2);
    window.keys("cmd-alt-] cmd-ctrl-w");
    assert_eq!(panes(&mut window), 1);
    window.click(900.0, 500.0);
    // Typing it back makes it saved again; ⌘Z takes a run of typing back whole.
    window.keys("cmd-z cmd-z");
    assert_eq!(text(&mut window, &notes), "first line\n    second line\n");
    assert!(!dirty(&mut window, &notes));
    window.keys("cmd-shift-z cmd-shift-z");
    assert!(dirty(&mut window, &notes));
    // Return keeps the indentation of the line it is pressed on.
    window.keys("cmd-down up end enter");
    window.type_text("third");
    assert_eq!(text(&mut window, &notes), "a note\nfirst line\n    second line\n    third\n");

    // ⌘S writes in place: the same file, the same mode.
    window.keys("cmd-s");
    saved(&mut window, &notes);
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "a note\nfirst line\n    second line\n    third\n");
    let metadata = std::fs::metadata(&notes).unwrap();
    assert_eq!((metadata.ino(), metadata.permissions().mode() & 0o777), (inode, 0o640));

    // Through a symlink the save goes to the file it points at, and the link stays a link.
    open(&mut window, &link);
    window.click(900.0, 500.0);
    window.keys("cmd-up");
    window.type_text("linked");
    window.keys("space cmd-s");
    saved(&mut window, &link);
    assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "linked a note\nfirst line\n    second line\n    third\n");

    // Something else writes the file while it is being edited here: the save asks first.
    window.type_text("mine");
    std::fs::write(&notes, "an agent wrote this\n").unwrap();
    window.keys("cmd-s");
    let at = link.clone();
    window.until("the question", move |shell| shell.files.conflict.as_ref().is_some_and(|conflict| conflict.path == at));
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "an agent wrote this\n", "nothing was written over it");
    window.picture("file-conflict");
    // Cancel keeps both: the typing here, the other version on disk.
    window.run(baboon_app::Act::DismissConflict);
    assert!(dirty(&mut window, &link));
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "an agent wrote this\n");
    // Save Anyway puts what is on screen over it.
    window.keys("cmd-s");
    let at = link.clone();
    window.until("the question again", move |shell| shell.files.conflict.as_ref().is_some_and(|conflict| conflict.path == at));
    window.run(baboon_app::Act::SaveAnyway(link.clone()));
    saved(&mut window, &link);
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "linked minea note\nfirst line\n    second line\n    third\n");
    assert!(window.read(|shell| shell.files.conflict.is_none()));

    // Revert throws the typing away and shows the file again.
    window.type_text("gone");
    assert!(dirty(&mut window, &link));
    window.run(baboon_app::Act::RevertFile(link.clone()));
    assert!(!dirty(&mut window, &link));
    assert_eq!(text(&mut window, &link), "linked minea note\nfirst line\n    second line\n    third\n");

    // What was typed and not saved outlives its tab: closing and opening again brings it back.
    window.type_text("kept");
    let showing = window.read(|shell| shell.selection.layout_for(None).focused);
    window.run(baboon_app::Act::ClosePaneTab { pane: showing, page: Page::file(&link) });
    // The editor goes with the tab; the typing does not.
    window.update(|shell, cx| shell.forget_closed_files(&Default::default(), cx));
    let at = link.clone();
    assert!(window.read(move |shell| !shell.files.editors.contains_key(&at)));
    open(&mut window, &link);
    assert!(text(&mut window, &link).contains("kept"));
    assert!(dirty(&mut window, &link));
    let _ = std::fs::remove_dir_all(&folder);
}

/// With the icon theme at hand a file, a folder, a tab and a page's head wear the theme's
/// pictures, looked up as the theme does (whole name, then each suffix); a name the theme has
/// no picture for keeps its glyph. Which pictures exist is read once, with the theme.
#[test]
fn the_tree_wears_the_icon_theme_when_the_app_has_one() {
    let folder = repository("icons");
    std::fs::create_dir_all(folder.join("src")).unwrap();
    std::fs::write(folder.join("src/main.ts"), "export const answer = 42;\n").unwrap();
    std::fs::write(folder.join("notes.txt"), "plain\n").unwrap();
    let theme = std::env::temp_dir().join(format!("baboon-icons-{}", std::process::id()));
    std::fs::create_dir_all(theme.join("icons")).unwrap();
    std::fs::write(
        theme.join("material-icons.json"),
        r#"{"iconDefinitions":{"file":{},"folder":{},"folder-open":{},"typescript":{},"folder-src":{},"folder-src-open":{},"readme":{}},
            "fileExtensions":{"ts":"typescript"},"fileNames":{"readme.md":"readme"},
            "folderNames":{"src":"folder-src"},"folderNamesExpanded":{"src":"folder-src-open"},
            "file":"file","folder":"folder","folderExpanded":"folder-open"}"#,
    )
    .unwrap();
    let svg = |fill: &str| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect x="2" y="2" width="12" height="12" rx="3" fill="{fill}"/></svg>"#
        )
    };
    for (name, fill) in
        [("typescript", "#3178c6"), ("folder-src", "#4caf50"), ("folder-src-open", "#81c784"), ("file", "#90a4ae"), ("folder", "#ffb300")]
    {
        std::fs::write(theme.join("icons").join(format!("{name}.svg")), svg(fill)).unwrap();
    }
    let icons = baboon_app::files::FileIcons::at(&theme).unwrap();
    let named = |name: &str, directory: bool, open: bool| {
        icons.picture(name, directory, open).map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
    };
    assert_eq!(named("main.ts", false, false).as_deref(), Some("typescript.svg"));
    assert_eq!(named("main.test.ts", false, false).as_deref(), Some("typescript.svg"));
    assert_eq!(named("notes.txt", false, false).as_deref(), Some("file.svg"));
    assert_eq!(named("src", true, false).as_deref(), Some("folder-src.svg"));
    assert_eq!(named("src", true, true).as_deref(), Some("folder-src-open.svg"));
    assert_eq!(named("docs", true, true), None, "the open folder has no picture here: the glyph stands in");
    assert_eq!(named("README.md", false, false), None, "named in the theme, but its picture is not at hand");

    let (snapshot, target, path) = on_repository("cursor-dark", &folder);
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| {
        shell.file_icons = Some(icons);
        shell.selection.activate_workbench(&target)
    });
    window.run(baboon_app::Act::RevealFile { path: format!("{path}/src/main.ts"), beside: false });
    let at = format!("{path}/src");
    window.until("the folder listed", move |shell| shell.files.listings.contains_key(&at));
    window.settle();
    window.picture("file-icons");
    let _ = std::fs::remove_dir_all(&theme);
    let _ = std::fs::remove_dir_all(&folder);
}

/// A file opened from somewhere that is not the tree (a change's Open File, a link ⌘-clicked
/// in a terminal) is shown where it lives: the tree unfolds down to it, every folder on the
/// way listed, and the sidebar goes to its row.
#[test]
fn a_file_opened_from_elsewhere_is_shown_where_it_lives_in_the_tree() {
    let folder = repository("revealing");
    let (snapshot, target, path) = on_repository("cursor-dark", &folder);
    let deep = format!("{path}/zz/models/deep");
    std::fs::create_dir_all(&deep).unwrap();
    // Enough rows above it (folders sort first, by name) that the file is below the fold.
    for index in 0..60 {
        std::fs::create_dir_all(format!("{path}/a{index:02}")).unwrap();
    }
    let file = format!("{deep}/user.rs");
    std::fs::write(&file, "pub struct User;\n").unwrap();
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    assert!(window.read(|shell| shell.files.listings.is_empty()), "nothing is read until asked");
    window.run(baboon_app::Act::RevealFile { path: file.clone(), beside: false });
    let (root, at) = (path.clone(), deep.clone());
    window.until("every folder down to the file", move |shell| {
        [root.clone(), format!("{root}/zz"), format!("{root}/zz/models"), at.clone()]
            .iter()
            .all(|folder| shell.files.listings.contains_key(folder))
    });
    window.until("the sidebar to go to the row", |shell| shell.sidebar_reveal.borrow().is_none());
    window.settle();
    assert_eq!(window.read(|shell| shell.selection.layout_for(None).focused_page()), Page::file(&file));
    let at = path.clone();
    let rows = window.update(move |shell, _| {
        baboon_app::files::tree_rows(&shell.files, &at).unwrap_or_default().iter().map(|row| row.entry.path.clone()).collect::<Vec<_>>()
    });
    assert!(rows.contains(&file), "the file has a row");
    let (top, index) = window.read(move |shell| {
        let lists = shell.sidebar_lists.borrow();
        let list = lists.values().next().unwrap();
        let index = list.position(&format!("file:{file}")).expect("the file's row is in the list");
        (list.state.logical_scroll_top().item_ix, index)
    });
    assert!(top > 0 && top <= index && index < top + 40, "and the list scrolled down to it: row {index} under a top of {top}");
    window.picture("file-revealed");

    // A terminal's link opens beside its pane; a file outside the tab's folders just opens.
    let other = format!("{path}/README.md");
    std::fs::write(&other, "# Read me\n").unwrap();
    window.update({
        let other = other.clone();
        move |shell, cx| shell.open_terminal_link(baboon_core::terminal_links::Target::File { path: other, line: None }, cx)
    });
    assert!(window.read(|shell| shell.selection.layout_for(None).is_split()), "beside, so the terminal stays");
    let outside = std::env::temp_dir().join(format!("baboon-outside-{}.txt", std::process::id()));
    std::fs::write(&outside, "elsewhere\n").unwrap();
    let elsewhere = outside.to_string_lossy().into_owned();
    window.run(baboon_app::Act::RevealFile { path: elsewhere.clone(), beside: false });
    assert_eq!(window.read(|shell| shell.selection.layout_for(None).focused_page()), Page::file(&elsewhere));
    assert!(window.read(|shell| shell.sidebar_reveal.borrow().is_none()));
    let _ = std::fs::remove_file(&outside);
}

#[test]
fn a_new_file_is_named_in_the_tree_made_with_its_folders_and_opened() {
    let folder = repository("naming");
    let (snapshot, target, path) = on_repository("cursor-dark", &folder);
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    let rows = |window: &mut Driven| {
        let at = path.clone();
        window.update(move |shell, _| {
            baboon_app::files::tree_rows(&shell.files, &at)
                .unwrap_or_default()
                .iter()
                .map(|row| format!("{}{}", "  ".repeat(row.level), row.entry.name))
                .collect::<Vec<_>>()
        })
    };
    // Asking unfolds the tree, and the row being named takes the keyboard.
    window.run(baboon_app::Act::NewEntry { worktree: path.clone(), parent: path.clone(), directory: false });
    let at = path.clone();
    window.until("the tree", move |shell| shell.files.listings.contains_key(&at));
    assert!(window.read(|shell| shell.files.new_entry.is_some()));
    window.type_text("models/user.rs");
    window.picture("file-naming");
    window.keys("enter");
    let made = format!("{path}/models/user.rs");
    let at = made.clone();
    window.until("the new file's page", move |shell| shell.files.new_entry.is_none() && shell.files.editors.contains_key(&at));
    assert!(std::path::Path::new(&made).is_file());
    assert_eq!(window.read(|shell| shell.selection.layout_for(None).focused_page()), Page::file(&made));
    let at = format!("{path}/models");
    window.until("the folder it made, unfolded", move |shell| shell.files.listings.contains_key(&at));
    assert_eq!(rows(&mut window)[..2], ["models".to_string(), "  user.rs".to_string()]);

    // Nothing is ever made over something that is there, and a name cannot leave its folder.
    window.run(baboon_app::Act::NewEntry { worktree: path.clone(), parent: format!("{path}/models"), directory: false });
    window.type_text("user.rs");
    window.keys("enter");
    window.until("the refusal", |shell| shell.files.new_entry.as_ref().is_some_and(|draft| draft.problem.is_some()));
    assert_eq!(window.read(|shell| shell.files.new_entry.as_ref().unwrap().problem.clone()).unwrap(), "user.rs is already there.");
    window.picture("file-naming-refused");
    // Escape gives up and leaves nothing behind.
    window.keys("escape");
    assert!(window.read(|shell| shell.files.new_entry.is_none()));
    window.run(baboon_app::Act::NewEntry { worktree: path.clone(), parent: format!("{path}/models"), directory: true });
    window.type_text("../out");
    window.keys("enter");
    window.until("the refusal", |shell| shell.files.new_entry.as_ref().is_some_and(|draft| draft.problem.is_some()));
    assert!(!std::path::Path::new(&format!("{path}/out")).exists());
    // Return on an empty field is a change of mind.
    window.keys("cmd-a backspace enter");
    assert!(window.read(|shell| shell.files.new_entry.is_none()));
    // A folder is made and unfolds.
    window.run(baboon_app::Act::NewEntry { worktree: path.clone(), parent: format!("{path}/models"), directory: true });
    window.type_text("drafts");
    window.keys("enter");
    let at = format!("{path}/models/drafts");
    window.until("the folder", move |shell| shell.files.new_entry.is_none() && shell.files.expanded.contains(&at));
    assert!(std::path::Path::new(&format!("{path}/models/drafts")).is_dir());
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn a_pods_menu_lists_its_windows_its_members_and_its_end_and_renames_in_a_field() {
    use baboon_app::menu::MenuItem;
    use baboon_app::pod_menu::{self, PodAct};
    let mut snapshot = busy("cursor-dark");
    let pod = snapshot.groups[0].pods.iter().find(|pod| pod.slug == "fix-login").cloned().expect("the busy pod");
    let paths = pod.member_paths();
    // Cursor has one window on the first member, minimized; none on the second.
    snapshot.windows.insert(paths[0].clone(), baboon_core::windows::WindowState { open: 1, minimized: 1 });
    snapshot.stale_locks.insert(paths[1].clone());
    let mut window = Driven::open(1400.0, 900.0, snapshot, |_| {});
    let titles = |items: &[MenuItem]| items.iter().map(|item| item.title().to_string()).collect::<Vec<_>>();
    let items = window.read(|shell| pod_menu::pod(shell, &pod));
    assert_eq!(
        titles(&items),
        [
            "Open Workbench",
            "",
            "Bring to Front",
            "Restore Windows",
            "Close Windows",
            "Open Again in Cursor",
            "Open a Terminal in Each Worktree",
            "Reveal 2 Worktrees in Finder",
            "",
            "Unpin",
            "",
            "api",
            "web",
            "",
            "Open ENG-412 in Linear",
            "",
            "Rename…",
            "Copy Branch Name",
            "",
            "Delete Pod…",
        ]
    );
    // Each member is a submenu of its own: its window as it stands, its folder, its lock.
    let inner = |name: &str| match items.iter().find(|item| item.title() == name) {
        Some(MenuItem::Submenu { items, .. }) => titles(items),
        other => panic!("{name} is not a submenu: {other:?}"),
    };
    assert_eq!(
        inner("api"),
        [
            "Bring to Front",
            "Restore Window",
            "Close Window",
            "Open Again in Cursor",
            "",
            "Reveal in Finder",
            "Open in Terminal",
            "Copy Path",
            "",
            "Remove from Pod…"
        ]
    );
    assert_eq!(
        inner("web"),
        ["Open in Cursor", "", "Reveal in Finder", "Open in Terminal", "Copy Path", "Remove Leftover Lock", "", "Remove from Pod…"]
    );

    // The menu on screen, a member's submenu open beside it.
    let at = items.iter().position(|item| item.title() == "web").unwrap();
    let shown = items.clone();
    window.update(move |shell, cx| {
        shell.open_menu(gpui::point(px(300.0), px(200.0)), shown, cx);
        shell.menu.as_mut().unwrap().open = Some(at);
    });
    window.picture("pod-menu");
    // A press on a row of the submenu runs it and puts the menu away.
    window.update(|shell, _| shell.menu.as_mut().unwrap().open = Some(11));
    window.picture("pod-menu-api");

    // Rename opens a field holding the name; Return hands it over and the field goes.
    window.run(baboon_app::Act::Pod(PodAct::Rename { project: pod.project_id, slug: pod.slug.clone() }));
    assert!(window.read(|shell| shell.menu.is_none()));
    let held = window.update(|shell, cx| shell.rename.as_ref().map(|rename| rename.input.read(cx).text().to_string()));
    assert_eq!(held.as_deref(), Some("Fix the login loop on expired sessions"));
    window.picture("pod-rename");
    window.keys("escape");
    assert!(window.read(|shell| shell.rename.is_none()), "Esc is a change of mind");
    window.run(baboon_app::Act::Pod(PodAct::Rename { project: pod.project_id, slug: pod.slug.clone() }));
    window.type_text("Login loop");
    window.keys("enter");
    assert!(window.read(|shell| shell.rename.is_none()));

    // A pod whose folders are gone can only be forgotten; one with no window opens in Cursor.
    let mut gone = pod.clone();
    gone.members.clear();
    let end = window.read(|shell| pod_menu::pod(shell, &gone));
    assert_eq!(end.last().map(|item| item.title().to_string()).as_deref(), Some("Forget Pod"));
    assert!(matches!(
        end.iter().find(|item| item.title() == "Open a Terminal in Each Worktree"),
        Some(MenuItem::Action { enabled: false, .. })
    ));
}

#[test]
fn the_window_splits_into_columns_and_a_press_in_one_makes_it_the_selection() {
    use baboon_app::columns::ColumnAct;
    use baboon_core::window::ColumnContent;
    let snapshot = busy("cursor-dark");
    let target = pod_target(&snapshot);
    let pod = target.clone();
    let mut window = Driven::open(1600.0, 900.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    // Unsplit, the window is exactly as before.
    assert!(window.read(|shell| !shell.selection.is_split()));

    // A page opened to the side: two columns, the new one focused, so it is the selection.
    window.run(baboon_app::Act::Column(ColumnAct::OpenToSide(ColumnContent::Main(MainView::Repos))));
    let shape = |window: &mut Driven| {
        window.read(|shell| {
            let focused = shell.selection.focused_column;
            shell
                .selection
                .columns
                .iter()
                .map(|column| {
                    let name = match shell.selection.content_of(column) {
                        ColumnContent::Main(view) => view.title().to_string(),
                        ColumnContent::Workbench(target) => shell.tab_title(&target),
                    };
                    format!("{name}{}", if Some(column.id) == focused { " *" } else { "" })
                })
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(shape(&mut window), ["Fix the login loop on expired sessions", "Repositories *"]);
    assert_eq!(window.read(|shell| (shell.selection.workbench.clone(), shell.selection.main_view)), (None, MainView::Repos));
    window.picture("columns");

    // A press anywhere in the other column focuses it before the press is handled: the row
    // clicked in the pod's sidebar opens in the pod, not in the page that was focused.
    window.click(120.0, 262.0);
    assert_eq!(shape(&mut window), ["Fix the login loop on expired sessions *", "Repositories"]);
    assert_eq!(window.read(|shell| shell.selection.workbench.clone()), Some(pod.clone()));

    // Asking for what another column shows moves the focus there; nothing is in two columns.
    window.run(baboon_app::Act::Column(ColumnAct::OpenToSide(ColumnContent::Main(MainView::Repos))));
    assert_eq!(shape(&mut window), ["Fix the login loop on expired sessions", "Repositories *"]);

    // The split button puts the first page not on screen beside its column.
    let first = window.read(|shell| shell.selection.columns[0].id);
    window.run(baboon_app::Act::Column(ColumnAct::Split(first)));
    assert_eq!(shape(&mut window), ["Fix the login loop on expired sessions", "Pods *", "Repositories"]);
    window.picture("columns-three");

    // The hairline between two columns drags to share their width; the third keeps its own.
    let before = window.read(|shell| shell.selection.columns.iter().map(|column| column.weight).collect::<Vec<_>>());
    assert_eq!(before, [1.0, 1.0, 1.0]);
    window.drag((533.0, 400.0), &[(600.0, 400.0), (653.0, 400.0)]);
    let after = window.read(|shell| shell.selection.columns.iter().map(|column| column.weight).collect::<Vec<_>>());
    assert!(window.read(|shell| shell.column_drag.is_none()));
    assert!((after[0] - after[1] - 240.0).abs() < 4.0 && (after[0] + after[1] + after[2] - 1598.0).abs() < 1.0, "{after:?}");
    assert!((after[2] - 1598.0 / 3.0).abs() < 1.0, "{after:?}");

    // Showing something else in a column, and closing columns: one left is no split at all.
    let last = window.read(|shell| shell.selection.columns[2].id);
    window.run(baboon_app::Act::Column(ColumnAct::Show { column: last, content: ColumnContent::Main(MainView::SiliconBurn) }));
    assert_eq!(shape(&mut window), ["Fix the login loop on expired sessions", "Pods", "Silicon Burn *"]);
    window.run(baboon_app::Act::Column(ColumnAct::Close(last)));
    assert_eq!(window.read(|shell| shell.selection.columns.len()), 2);
    window.run(baboon_app::Act::Column(ColumnAct::CloseOthers(first)));
    assert!(window.read(|shell| !shell.selection.is_split()));
    assert_eq!(window.read(|shell| shell.selection.workbench.clone()), Some(pod), "what the kept column showed is the window");
}

#[test]
fn the_commit_graph_draws_lanes_and_a_commit_shows_its_files_and_diff() {
    let folder = repository("graph");
    // A side branch merged back, so that there are two lanes and a merge.
    git(&folder, &["add", "-A"]);
    git(&folder, &["commit", "-q", "-m", "Limit the retries"]);
    git(&folder, &["checkout", "-q", "-b", "feature/backoff"]);
    std::fs::write(folder.join("src/backoff.rs"), "pub const BACKOFF: u64 = 2;\n").unwrap();
    git(&folder, &["add", "-A"]);
    git(&folder, &["commit", "-q", "-m", "Add a backoff between tries"]);
    git(&folder, &["checkout", "-q", "main"]);
    std::fs::write(folder.join("README.md"), "# api\n\nThe service. Retries are limited.\n").unwrap();
    git(&folder, &["commit", "-q", "-am", "Say so in the README"]);
    git(&folder, &["merge", "-q", "--no-ff", "feature/backoff", "-m", "Merge the backoff"]);
    git(&folder, &["tag", "v1.0"]);
    let (snapshot, target, path) = on_repository("cursor-dark", &folder);
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    window.run(baboon_app::Act::Open { page: Page::Graph { path: path.clone() }, beside: false });
    window.run(baboon_app::Act::SetGraphScope { path: path.clone(), scope: baboon_core::history::Scope::All });
    let at = path.clone();
    window.until("the history", move |shell| shell.graphs.get(&at).is_some_and(|graph| graph.history.is_some() && !graph.loading));
    let at = path.clone();
    let (subjects, lanes, head_refs) = window.update(move |shell, _| {
        let history = shell.graphs[&at].history.clone().unwrap();
        let subjects: Vec<String> = history.rows.iter().map(|row| format!("{}@{}", row.commit.subject, row.column)).collect();
        let refs: Vec<String> = history.rows[0].commit.refs.iter().map(|one| one.name.clone()).collect();
        (subjects, history.rows.iter().map(|row| row.lane_count).max().unwrap(), refs)
    });
    assert_eq!(
        subjects,
        ["Merge the backoff@0", "Say so in the README@0", "Add a backoff between tries@1", "Limit the retries@0", "first@0"]
    );
    assert_eq!(lanes, 2);
    assert!(head_refs.contains(&"main".to_string()) && head_refs.contains(&"v1.0".to_string()), "{head_refs:?}");
    window.picture("graph");

    // A commit picked shows its files, and the first one's diff with it.
    let at = path.clone();
    let hash = window.update(move |shell, _| shell.graphs[&at].history.as_ref().unwrap().commits[3].hash.clone());
    window.run(baboon_app::Act::SelectCommit { path: path.clone(), hash: hash.clone() });
    let at = path.clone();
    window.until("the commit's files and a diff", move |shell| shell.graphs[&at].files.is_some() && shell.graphs[&at].shown.is_some());
    let at = path.clone();
    let (files, picked, added) = window.update(move |shell, _| {
        let graph = &shell.graphs[&at];
        let files: Vec<String> =
            graph.files.as_ref().unwrap().iter().map(|file| format!("{} {}", file.status.letter(), file.path)).collect();
        (files, graph.picked.as_ref().map(|file| file.path.clone()), graph.shown.as_ref().unwrap().added)
    });
    assert_eq!(files, ["D old.txt", "M README.md", "A src/notes.txt", "M src/session/refresh.rs"]);
    assert_eq!((picked.as_deref(), added), (Some("old.txt"), 0));
    let at = path.clone();
    let file = window.update(move |shell, _| shell.graphs[&at].files.as_ref().unwrap()[3].clone());
    window.run(baboon_app::Act::SelectCommitFile { path: path.clone(), file });
    let at = path.clone();
    window.until("the other file's diff", move |shell| {
        shell.graphs[&at].shown.as_ref().is_some_and(|shown| shown.diff.path.ends_with("refresh.rs"))
    });
    let at = path.clone();
    assert_eq!(
        window.update(move |shell, _| {
            let shown = shell.graphs[&at].shown.clone().unwrap();
            (shown.added, shown.removed)
        }),
        (3, 3)
    );
    window.picture("graph-commit");
    // The diff is drawn inline or side by side, as asked; the choice outlives the file picked.
    window.run(baboon_app::Act::SetGraphSideBySide { path: path.clone(), side_by_side: true });
    let at = path.clone();
    assert_eq!(window.read(move |shell| shell.graphs[&at].side_by_side), Some(true));
    window.picture("graph-commit-side-by-side");
    window.run(baboon_app::Act::SetGraphSideBySide { path: path.clone(), side_by_side: false });
    // The commits' column drags: wider under the pointer, held to what the commit beside it
    // must keep, and written to the settings once, on release.
    use baboon_app::splits::Split;
    let before = window.read(|shell| shell.split_width(Split::Graph, 1000.0));
    assert_eq!(before, 520.0);
    window.update(|shell, cx| shell.begin_split_drag(Split::Graph, 1000.0, 600.0, cx));
    window.update(|shell, cx| shell.drag_split(660.0, cx));
    assert_eq!(window.read(|shell| shell.split_width(Split::Graph, 1000.0)), 580.0);
    window.update(|shell, cx| shell.drag_split(2000.0, cx));
    assert_eq!(window.read(|shell| shell.split_width(Split::Graph, 1000.0)), 679.0, "the commit keeps 320 points");
    window.update(|shell, cx| shell.drag_split(640.0, cx));
    window.update(|shell, cx| shell.drop_split(cx));
    assert_eq!(window.read(|shell| shell.snapshot.prefs.graph_list), 560.0);
    window.picture("graph-commit-dragged");
    // Picked again, the commit is let go of.
    window.run(baboon_app::Act::SelectCommit { path: path.clone(), hash });
    let at = path.clone();
    assert!(window.update(move |shell, _| shell.graphs[&at].selected.is_none() && shell.graphs[&at].files.is_none()));
    // This branch's scope: the same commits here, read anew.
    window.run(baboon_app::Act::SetGraphScope { path: path.clone(), scope: baboon_core::history::Scope::Branch });
    let at = path.clone();
    window.until("the branch's history", move |shell| {
        shell.graphs[&at].history.as_ref().is_some_and(|history| history.scope == baboon_core::history::Scope::Branch)
    });
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn a_process_page_says_what_runs_and_its_output_streams_from_the_file_it_writes() {
    let folder = std::env::temp_dir().join(format!("baboon-app-process-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let log = folder.join("server.log");
    std::fs::write(&log, "booting\n").unwrap();
    // A child of this test, printing into a file as a server started with `> log` does.
    let script = "echo ready on 4010; sleep 0.4; printf '\\033[32mGET /health 200\\033[0m\\n'; sleep 30";
    let mut child = std::process::Command::new("/bin/sh")
        .args(["-c", script])
        .stdout(std::fs::OpenOptions::new().append(true).open(&log).unwrap())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id() as i32;
    let mut snapshot = busy("cursor-dark");
    let api = snapshot.running.keys().next().unwrap().clone();
    // The fixture's server, started elsewhere, becomes that child.
    let item =
        snapshot.running.get_mut(&api).unwrap().iter_mut().find(|item| item.origin == Origin::Elsewhere && item.process.is_some()).unwrap();
    let process = item.process.as_mut().unwrap();
    (process.pid, process.name, process.arguments, process.listening_ports) =
        (pid, "sh".into(), vec!["/bin/sh".into(), "-c".into(), "serve".into()], vec![4010]);
    let target = pod_target(&snapshot);
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    window.run(baboon_app::Act::Open { page: Page::Process { pid }, beside: false });
    window.picture("process");
    // Its output: found in the file, the end of what was there first, then what is written.
    window.run(baboon_app::Act::Open { page: Page::Output { pid }, beside: false });
    window.until("where it prints", move |shell| shell.outputs.get(&pid).is_some_and(|output| output.found.is_some()));
    let found = window.update(move |shell, _| shell.outputs[&pid].found.clone().unwrap());
    assert_eq!(found.files.len(), 1);
    assert!(found.files[0].ends_with("server.log"), "{:?}", found.files);
    let text = |window: &mut Driven| {
        window.update(move |shell, cx| {
            let frame = shell.outputs[&pid].view.as_ref().unwrap().read(cx).frame();
            frame
                .rows
                .iter()
                .map(|row| row.iter().map(|run| run.text.as_str()).collect::<String>().trim_end().to_string())
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
        })
    };
    let started = std::time::Instant::now();
    loop {
        window.settle();
        let lines = text(&mut window);
        if lines == ["booting", "ready on 4010", "GET /health 200"] {
            break;
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(15), "the output so far: {lines:?}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    window.picture("process-output");
    // Stopping asks the process to end; it is this test's own child.
    window.run(baboon_app::Act::StopProcess { pid, force: false });
    let ended = (0..300).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(20));
        child.try_wait().ok().flatten().is_some()
    });
    assert!(ended, "the child was asked to stop");
    // With its tab closed, the page's follower is let go of.
    let pane = window.read(|shell| shell.selection.layout_for(None).panes()[0].id);
    window.run(baboon_app::Act::ClosePaneTab { pane, page: Page::Output { pid } });
    window.run(baboon_app::Act::Tick);
    assert!(!window.read(move |shell| shell.outputs.contains_key(&pid)));
    let _ = child.kill();
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn a_divider_dragged_shares_the_room_anew_and_the_layout_changes_on_release() {
    let snapshot = busy("cursor-dark");
    let target = pod_target(&snapshot);
    let api = snapshot.running.keys().next().unwrap().clone();
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    window.run(baboon_app::Act::Open { page: Page::changes(&api), beside: true });
    let widths = |shell: &Shell| {
        let layout = shell.selection.layout_for(None);
        let geometry = baboon_core::panes::Geometry::resolve(
            &layout.root,
            baboon_core::windows::Rect::new(0.0, 0.0, 1110.0, 804.0),
            180.0,
            1.0,
            &Default::default(),
        );
        (geometry.panes.iter().map(|pane| pane.rect.width.round() as i64).collect::<Vec<_>>(), geometry.dividers[0].rect.x)
    };
    let (before, divider) = window.read(widths);
    assert_eq!(before.len(), 2);
    assert!((before[0] - before[1]).abs() <= 1, "an even split to start: {before:?}");
    // The divider is under the sidebar's 290 points and the strips; held, it follows the pointer.
    let x = 290.0 + divider as f32;
    window.drag((x, 400.0), &[(x - 60.0, 400.0), (x - 150.0, 410.0)]);
    assert!(window.read(|shell| shell.divider_drag.is_none()), "let go");
    let (after, moved) = window.read(widths);
    // Whole points, give or take the rounding of a half.
    assert!(
        (after[0] - (before[0] - 150)).abs() <= 1 && (after[1] - (before[1] + 150)).abs() <= 1,
        "what one pane lost the other gained: {before:?} to {after:?}"
    );
    assert!((moved - (divider - 150.0)).abs() <= 1.0, "{divider} to {moved}");
    // Neither pane goes under its minimum, however far the pointer goes.
    window.drag((290.0 + moved as f32, 400.0), &[(310.0, 400.0)]);
    assert_eq!(window.read(widths).0[0], 180);
    window.picture("panes-divider-dragged");
}

/// An engine over a disposable project "Demo" with repositories `api` and `web`, its agents'
/// logs read from a disposable home.
fn live_project(label: &str) -> (baboon_server::api::Api, std::path::PathBuf) {
    let base = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("baboon-app-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (root, home) = (base.join("proj"), base.join("home"));
    std::fs::create_dir_all(&home).unwrap();
    for name in ["api", "web"] {
        let folder = root.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        git(&folder, &["init", "-q", "-b", "main"]);
        git(&folder, &["config", "user.email", "test@example.com"]);
        git(&folder, &["config", "user.name", "Test"]);
        std::fs::write(folder.join("README.md"), format!("# {name}\n")).unwrap();
        git(&folder, &["add", "-A"]);
        git(&folder, &["commit", "-q", "-m", "first"]);
    }
    let state = json!({
        "settings": { "themeID": "cursor-dark", "headroom": { "minimumFreeDiskGB": 0 } },
        "selectedProjectID": "11111111-1111-1111-1111-111111111111",
        "projects": [{
            "id": "11111111-1111-1111-1111-111111111111", "name": "Demo", "rootPath": root, "createdAt": "2026-12-18T00:00:00Z",
            "copyEnvFiles": true, "fetchBeforeCreate": false, "worktreesSuffix": ".worktrees",
            "repos": [{ "name": "api", "includeByDefault": true }, { "name": "web", "includeByDefault": false }]
        }],
        "pods": []
    });
    std::fs::write(home.join("state.json"), serde_json::to_vec(&state).unwrap()).unwrap();
    let mut engine = baboon_core::Engine::open(&home).unwrap();
    engine.refresh();
    let mut scanner = baboon_core::sessions::Scanner::new(home.clone(), Some(home.join("session-ties.json")));
    scanner.claude_config = None;
    scanner.codex_home = None;
    scanner.crush_global = home.join(".local/share/crush");
    (baboon_server::api::Api::with_scanner(engine, scanner), base)
}

#[test]
fn the_window_follows_what_the_socket_opens_and_keeps_what_it_changed_itself() {
    let (api, base) = live_project("socket-selection");
    let path = base.join("proj/api").to_str().unwrap().to_string();
    let mut window = Driven::open_live(1400.0, 880.0, api);
    assert_eq!(window.update(|shell, _| shell.selection.workbench.clone()), None, "the All tab to start with");

    // `baboon workbench` and an agent's open: the engine's selection, which the window must show.
    let at = path.clone();
    window.update(move |shell, _| {
        shell.ask(move |api| {
            api.handle("workbench.open", serde_json::json!({ "path": at }).as_object().unwrap()).unwrap();
        })
    });
    window.until("the worktree's tab", |shell| shell.selection.workbench.is_some());
    let shown = window.update(|shell, _| shell.selection.workbench.clone()).unwrap();
    assert!(matches!(&shown, baboon_core::panes::Target::Worktree { path: p } if *p == path), "{shown:?}");

    // What the window changes itself is not taken back by the engine's older selection.
    window.run(baboon_app::Act::ShowAll);
    window.update(|shell, _| shell.ask(|api| api.refresh_activity(true)));
    window.settle();
    assert_eq!(window.update(|shell, _| shell.selection.workbench.clone()), None);
    assert_eq!(window.ask(|api| api.window().workbench), None, "and the engine keeps the window's choice");

    // Closing it from the socket closes it on screen.
    let at = path.clone();
    window.update(move |shell, _| {
        shell.ask(move |api| {
            api.handle("workbench.open", serde_json::json!({ "path": at }).as_object().unwrap()).unwrap();
        })
    });
    window.until("the tab again", |shell| shell.selection.workbench.is_some());
    window.update(|shell, _| shell.ask(|api| drop(api.handle("workbench.close", &serde_json::Map::new()))));
    window.until("the tab closed", |shell| shell.selection.workbench.is_none() && shell.selection.open.is_empty());
}

#[test]
fn the_commit_message_is_several_lines_and_an_installed_agent_writes_it_from_the_diff() {
    use std::os::unix::fs::PermissionsExt;
    let (api, base) = live_project("commit-message");
    let folder = base.join("proj/api");
    std::fs::write(folder.join("README.md"), "# api\n\nRetries stop after three tries.\n").unwrap();
    let path = folder.to_str().unwrap().to_string();
    // A stand-in for the CLI: a test never runs a real agent. It keeps what it was handed.
    let cli = base.join("codex");
    std::fs::write(&cli, format!("#!/bin/sh\npwd > \"{0}.cwd\"\ncat > \"{0}.stdin\"\necho '```'\necho 'docs: say when retries stop'\necho\necho '- the README names the limit'\necho '```'\n", cli.display()))
        .unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    let agents = baboon_core::commit_message::Agents::at(vec![(baboon_core::commit_message::Tool::Codex, cli.clone())]);

    let mut window = Driven::open_live(1400.0, 880.0, api);
    window.update(move |shell, _| shell.commit_agents = Some(std::sync::Arc::new(agents)));
    window.run(baboon_app::Act::OpenWorktree { path: path.clone() });
    window.run(baboon_app::Act::ToggleChanges { path: path.clone() });
    let at = path.clone();
    window.until("the list of changes", move |shell| {
        shell.changes.get(&at).is_some_and(|state| state.list.is_some() && state.shown.is_some())
    });

    // Return is a new line in the message; nothing is committed by it.
    let at = path.clone();
    let field = window.update(move |shell, cx| shell.changes[&at].message.read(cx).focus_handle(cx));
    window.focus(&field);
    window.type_text("first line");
    window.keys("enter");
    window.type_text("second");
    let at = path.clone();
    assert_eq!(window.update(move |shell, cx| shell.changes[&at].message.read(cx).text().to_string()), "first line\nsecond");
    assert_eq!(git(&folder, &["log", "--format=%s"]).trim(), "first");
    window.picture("commit-footer-lines");
    // The box: two lines to start with, growing with what is typed to four, then scrolling.
    let rows = |window: &mut Driven| {
        let at = path.clone();
        window.update(move |shell, cx| shell.changes[&at].message.read(cx).shown_rows())
    };
    assert_eq!(rows(&mut window), Some(2));
    window.keys("enter");
    window.type_text("third");
    assert_eq!(rows(&mut window), Some(3));
    for _ in 0..6 {
        window.keys("enter");
        window.type_text("more");
    }
    assert_eq!(rows(&mut window), Some(4), "a long message scrolls rather than pushing the file list out");
    let ratio = baboon_app::changes::COMMIT_MOST / baboon_app::changes::COMMIT_LEAST;
    assert!((ratio - 2.18).abs() < 0.3, "the ceiling is about twice the floor");
    let at = path.clone();
    window.update(move |shell, cx| shell.changes[&at].message.update(cx, |field, cx| field.set_text("first line\nsecond", cx)));

    // The agent's button: the message comes back cleaned of its fence, in place of what was typed.
    window.run(baboon_app::Act::WriteCommitMessage { path: path.clone() });
    let at = path.clone();
    window.until("the written message", move |shell| !shell.changes[&at].writing);
    let at = path.clone();
    assert_eq!(
        window.update(move |shell, cx| shell.changes[&at].message.read(cx).text().to_string()),
        "docs: say when retries stop\n\n- the README names the limit"
    );
    // It ran in the app's own folder, never in the worktree, and was handed the diff.
    let ran_in = std::fs::read_to_string(format!("{}.cwd", cli.display())).unwrap();
    assert!(ran_in.trim().ends_with("/commit-message") && !ran_in.contains("/proj/"), "{ran_in}");
    assert!(std::fs::read_to_string(format!("{}.stdin", cli.display())).unwrap().contains("Retries stop after three tries."));
    window.picture("commit-footer-written");

    // ⌘Return commits it.
    window.focus(&field);
    window.keys("cmd-enter");
    let at = path.clone();
    window.until("the commit", move |shell| {
        !shell.changes[&at].busy && shell.changes[&at].list.as_ref().is_some_and(|list| list.files.is_empty())
    });
    assert_eq!(git(&folder, &["log", "-1", "--format=%B"]).trim(), "docs: say when retries stop\n\n- the README names the limit");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn the_sidebar_lists_package_scripts_and_a_click_runs_one_in_a_terminal_where_its_package_is() {
    use baboon_app::workbench::sidebar::{fold_key, items, Item};
    let (mut api, base) = live_project("scripts");
    // No script is run here: the terminal is a bare shell that says it is up.
    api.hosting = baboon_core::hosting::Hosting::starting(|terminal| {
        let mut env = baboon_core::hosted::environment(std::iter::empty());
        env.insert("PATH".into(), "/usr/bin:/bin".into());
        terminal.start_with("/bin/sh", &["-c".into(), "printf 'up\\n'; cat".into()], env)
    });
    let folder = base.join("proj/api");
    std::fs::write(folder.join("package.json"), r#"{"name":"api","scripts":{"dev":"vite --port 4000","test":"vitest run"}}"#).unwrap();
    std::fs::write(folder.join("pnpm-lock.yaml"), "").unwrap();
    std::fs::create_dir_all(folder.join("packages/web")).unwrap();
    std::fs::write(folder.join("packages/web/package.json"), r#"{"name":"web","scripts":{"build":"next build"}}"#).unwrap();
    // A dependency's own scripts are nobody's to run.
    std::fs::create_dir_all(folder.join("node_modules/left-pad")).unwrap();
    std::fs::write(folder.join("node_modules/left-pad/package.json"), r#"{"scripts":{"test":"tape"}}"#).unwrap();
    let path = folder.to_str().unwrap().to_string();

    let mut window = Driven::open_live(1400.0, 880.0, api);
    window.run(baboon_app::Act::OpenWorktree { path: path.clone() });
    let at = path.clone();
    window.until("the scripts read", move |shell| shell.scripts.contains_key(&at));
    let rows = |window: &mut Driven| {
        window.update(|shell, _| {
            let worktrees = baboon_app::workbench::worktrees(&shell.snapshot, shell.selection.workbench.as_ref().unwrap());
            items(shell, &worktrees)
                .into_iter()
                .filter_map(|item| match item {
                    Item::ScriptsHead { count, runner, open, .. } => {
                        Some(format!("head {count} {} {open}", runner.map_or("mixed", |runner| runner.title())))
                    }
                    Item::ScriptPackage { package, open } => Some(format!("package {} {open}", package.label())),
                    Item::Script { package, script, indented } => {
                        Some(format!("script {} = {} [{}] {indented}", script.name, script.body, package.runner.command(&script.name)))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
    };
    // Folded by default: the head alone, with how many and what runs them.
    assert_eq!(rows(&mut window), ["head 3 pnpm false"]);
    window.run(baboon_app::Act::ToggleFoldKey(fold_key("scripts", &path)));
    assert_eq!(rows(&mut window), ["head 3 pnpm true", "package api false", "package packages/web false"]);
    window.run(baboon_app::Act::ToggleFoldKey(fold_key("script-package", &path)));
    assert_eq!(
        rows(&mut window),
        [
            "head 3 pnpm true",
            "package api true",
            "script dev = vite --port 4000 [pnpm run dev] true",
            "script test = vitest run [pnpm run test] true",
            "package packages/web false"
        ]
    );
    window.picture("sidebar-scripts");

    // A click on a script: a hosted terminal in the package's folder, with the typed line.
    let web = format!("{path}/packages/web");
    window.run(baboon_app::Act::RunScript {
        directory: web.clone(),
        command: "pnpm run build".into(),
        title: "build · packages/web".into(),
    });
    window.engine_until("the terminal", |api| !api.hosting.store.terminals().is_empty());
    let (cwd, command, title) = window.ask(|api| {
        let terminal = &api.hosting.store.terminals()[0];
        (terminal.cwd.clone(), terminal.command.clone(), terminal.title())
    });
    assert_eq!((cwd, command.as_deref(), title.as_str()), (web, Some("pnpm run build"), "build · packages/web"));

    // Read again after the file changed: the list follows.
    std::fs::remove_file(folder.join("packages/web/package.json")).unwrap();
    window.run(baboon_app::Act::ReadScripts { path: path.clone() });
    let at = path.clone();
    window.until("the scripts read again", move |shell| shell.scripts[&at].len() == 1);
    // One package: its scripts sit straight under the head.
    assert_eq!(
        rows(&mut window),
        ["head 2 pnpm true", "script dev = vite --port 4000 [pnpm run dev] false", "script test = vitest run [pnpm run test] false"]
    );
    window.ask(|api| api.hosting.store.close_all());
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_change_made_on_disk_by_anyone_reaches_the_window_without_a_refresh() {
    let (api, base) = live_project("watching");
    let folder = base.join("proj/api");
    let path = folder.to_str().unwrap().to_string();
    let mut window = Driven::open_live(1400.0, 880.0, api);
    window.run(baboon_app::Act::OpenWorktree { path: path.clone() });
    window.run(baboon_app::Act::ToggleChanges { path: path.clone() });
    window.run(baboon_app::Act::ToggleFiles { path: path.clone() });
    let at = path.clone();
    window.until("a clean list and the tree", move |shell| {
        shell.changes.get(&at).is_some_and(|state| state.list.as_ref().is_some_and(|list| list.files.is_empty()))
            && shell.files.listings.contains_key(&at)
    });
    // Nothing ticks in a window under test: from here on only the disk can say so.
    window.update(|shell, cx| shell.start_watching(cx));
    // The stream takes a moment to be up; a write before that is nobody's to hear.
    std::thread::sleep(std::time::Duration::from_millis(600));

    // Somebody else — an agent, an editor — writes a file.
    std::fs::write(folder.join("notes.md"), "written from outside\n").unwrap();
    let at = path.clone();
    window.until("the new file in the list and the tree", move |shell| {
        shell.changes[&at].list.as_ref().is_some_and(|list| list.files.iter().any(|file| file.path == "notes.md"))
            && shell.files.listings[&at].iter().any(|entry| entry.name == "notes.md")
    });

    // And commits it from a terminal: the index and HEAD moved, the list empties.
    git(&folder, &["add", "-A"]);
    git(&folder, &["commit", "-q", "-m", "notes"]);
    let at = path.clone();
    window.until("the commit heard", move |shell| shell.changes[&at].list.as_ref().is_some_and(|list| list.files.is_empty()));

    // A tab closed is no longer watched: nothing of it is read again.
    window.run(baboon_app::Act::ShowAll);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_pod_is_made_from_the_sheet_opened_and_deleted_again() {
    use baboon_app::sheets::{DeleteChoice, Sheet, SheetAct};
    let (api, base) = live_project("sheets");
    let root = base.join("proj");
    let project = Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap();
    let mut window = Driven::open_live(1280.0, 860.0, api);
    let act = |act: SheetAct| baboon_app::Act::Sheet(act);
    window.run(act(SheetAct::NewPod(None)));
    window.until("the trackers", |shell| matches!(&shell.sheet, Some(Sheet::NewPod(sheet)) if sheet.trackers.is_some()));
    // The name writes the folder and the branch as it is typed.
    window.type_text("fix login");
    let fields = |shell: &Shell, cx: &gpui::App| match &shell.sheet {
        Some(Sheet::NewPod(sheet)) => (sheet.slug.read(cx).text().to_string(), sheet.branch.read(cx).text().to_string(), sheet.repos.len()),
        _ => Default::default(),
    };
    assert_eq!(window.update(move |shell, cx| fields(shell, cx)), ("fix-login".to_string(), "fix-login".to_string(), 1));
    // The other repository too.
    window.run(act(SheetAct::ToggleRepo("web".into())));
    window.picture("sheet-new-pod");
    window.run(act(SheetAct::Submit));
    assert!(window.read(|shell| matches!(shell.sheet, Some(Sheet::Operation))));
    window.until("the pod", |shell| shell.operations.shown().is_some_and(|progress| progress.is_finished));
    let made = window.read(|shell| shell.operations.shown().unwrap());
    assert_eq!(made.headline(), "Pod created", "{:?}", made.steps);
    assert_eq!(made.steps.iter().map(|step| step.title.as_str()).collect::<Vec<_>>(), ["api", "web"]);
    assert_eq!(made.pod, Some((project, "fix-login".to_string())));
    for repo in ["api", "web"] {
        assert!(root.join(format!("{repo}.worktrees/{repo}.fix-login/README.md")).exists(), "{repo}'s worktree");
    }
    window.until("the pod in the picture", move |shell| shell.pod(project, "fix-login").is_some());
    window.picture("sheet-operation-done");
    // Hidden, the operation is still there behind the top bar's Activity button, whose list
    // shows it again.
    window.run(act(SheetAct::HideOperation));
    assert!(window.read(|shell| shell.sheet.is_none() && shell.operations.list().len() == 1));
    window.picture("activity-button");
    // The list is a row for each operation: its bar, how it ended, Show and Clear.
    window.run(act(SheetAct::Activity));
    assert!(window.read(|shell| shell.popover.as_ref().is_some_and(|popover| popover.about == baboon_app::indicators::About::Activity)));
    assert_eq!(baboon_app::indicators::activity_detail(&made), "All 2 steps done");
    window.picture("activity-list");
    window.run(baboon_app::Act::Popover(None));
    window.run(act(SheetAct::ShowOperation(made.id)));
    assert!(window.read(|shell| matches!(shell.sheet, Some(Sheet::Operation))));
    // Open Pod is what the finished sheet offers first.
    window.run(act(SheetAct::OpenMade));
    assert!(window.read(|shell| shell.sheet.is_none()));
    assert_eq!(window.read(|shell| shell.selection.workbench.clone()), Some(Target::Pod { project_id: project, slug: "fix-login".into() }));
    assert!(window.read(|shell| shell.operations.list().is_empty()));

    // One worktree removed from the Repositories page: the pod keeps the other.
    let web = root.join("web.worktrees/web.fix-login");
    let web_path = web.to_str().unwrap().to_string();
    assert!(window.read({
        let web_path = web_path.clone();
        move |shell| shell.snapshot.repos[0].entries.iter().any(|entry| entry.worktrees.iter().any(|worktree| worktree.path == web_path))
    }));
    window.run(baboon_app::Act::Repos(baboon_app::repos::ReposAct::Delete { path: web_path, branch: true }));
    window.until("the worktree to go", |shell| shell.operations.shown().is_some_and(|progress| progress.is_finished));
    let removed = window.read(|shell| shell.operations.shown().unwrap());
    assert_eq!(removed.headline(), "Worktree removed", "{:?}", removed.steps);
    assert_eq!(removed.steps.iter().map(|step| step.title.as_str()).collect::<Vec<_>>(), ["Running here", "Cursor windows", "web", "Demo"]);
    assert!(!web.exists());
    assert_eq!(git(&root.join("web"), &["branch", "--list", "fix-login"]).trim(), "");
    window.run(act(SheetAct::Clear(removed.id)));
    window.until("the pod with one worktree", move |shell| shell.pod(project, "fix-login").is_some_and(|pod| pod.members.len() == 1));

    // Deleting: what would go is listed first, then it goes — its branches with it when asked.
    std::fs::write(root.join("api.worktrees/api.fix-login/notes.txt"), "unsaved\n").unwrap();
    window.run(baboon_app::Act::Refresh);
    window.run(act(SheetAct::DeletePod { project, slug: "fix-login".into() }));
    window.until("what runs there", |shell| matches!(&shell.sheet, Some(Sheet::DeletePod(sheet)) if sheet.preview.is_some()));
    window.run(act(SheetAct::Toggle(DeleteChoice::Branches)));
    window.picture("sheet-delete-pod");
    window.run(act(SheetAct::Submit));
    window.until("the pod to go", |shell| shell.operations.shown().is_some_and(|progress| progress.is_finished));
    let gone = window.read(|shell| shell.operations.shown().unwrap());
    assert_eq!(gone.headline(), "Pod deleted", "{:?}", gone.steps);
    assert!(!root.join("api.worktrees/api.fix-login").exists());
    assert_eq!(git(&root.join("api"), &["branch", "--list", "fix-login"]).trim(), "");
    window.run(act(SheetAct::Clear(gone.id)));
    assert!(window.read(|shell| shell.sheet.is_none()));
    window.until("the pod out of the picture", move |shell| shell.pod(project, "fix-login").is_none());
    drop(window);
    let _ = std::fs::remove_dir_all(&base);
}

/// A stand-in for GitHub's Actions API: `acme/api` with one app deployed to int and prod, and a
/// queued prod run once a deploy has been dispatched.
fn deploys_stand_in() -> (baboon_core::http::standin::StandIn, std::sync::Arc<std::sync::atomic::AtomicBool>) {
    use std::sync::atomic::{AtomicBool, Ordering};
    let dispatched = std::sync::Arc::new(AtomicBool::new(false));
    let flag = dispatched.clone();
    let server = baboon_core::http::standin::StandIn::serve(move |asked| {
        let answer = |value: serde_json::Value| (200, "application/json", value.to_string());
        let run = |sha: &str, status: &str, conclusion: Option<&str>, at: &str| json!({ "head_sha": sha, "status": status, "conclusion": conclusion, "created_at": at, "updated_at": at, "html_url": format!("https://github.com/acme/api/actions/runs/{sha}") });
        let commit = |sha: &str, message: &str, at: &str| json!({ "sha": sha, "html_url": format!("https://github.com/acme/api/commit/{sha}"), "commit": { "message": message, "author": { "name": "Robin", "date": at } }, "author": { "login": "robin" } });
        match (asked.method.as_str(), asked.path()) {
            ("GET", "/repos/acme/api") => answer(json!({ "default_branch": "main", "html_url": "https://github.com/acme/api" })),
            ("GET", "/repos/acme/api/actions/workflows") => answer(json!({ "workflows": [
                { "id": 10, "name": "Deploy Api INT", "state": "active" },
                { "id": 11, "name": "Deploy Api PROD", "state": "active" },
                { "id": 12, "name": "CI", "state": "active" }
            ] })),
            ("GET", "/repos/acme/api/actions/workflows/10/runs") => {
                answer(json!({ "workflow_runs": [run("aaaaaaa1", "completed", Some("success"), "2026-09-10T17:30:00Z")] }))
            }
            ("GET", "/repos/acme/api/actions/workflows/11/runs") if flag.load(Ordering::SeqCst) => answer(json!({ "workflow_runs": [
                run("aaaaaaa1", "queued", None, "2030-01-01T00:00:00Z"), run("ccccccc3", "completed", Some("success"), "2026-09-09T12:00:00Z")
            ] })),
            ("GET", "/repos/acme/api/actions/workflows/11/runs") => {
                answer(json!({ "workflow_runs": [run("ccccccc3", "completed", Some("success"), "2026-09-09T12:00:00Z")] }))
            }
            ("GET", "/repos/acme/api/commits") => answer(json!([
                commit("aaaaaaa1", "Rank exact matches first", "2026-09-10T17:00:00Z"),
                commit("bbbbbbb2", "Fix the login loop on expired sessions", "2026-09-10T09:00:00Z"),
                commit("ccccccc3", "Billing export: stream rows", "2026-09-09T11:00:00Z"),
                commit("ddddddd4", "Bump dependencies", "2026-09-08T11:00:00Z")
            ])),
            ("POST", "/repos/acme/api/actions/workflows/11/dispatches") => {
                flag.store(true, Ordering::SeqCst);
                (204, "application/json", String::new())
            }
            ("POST", _) => (422, "application/json", r#"{"message":"Workflow does not have 'workflow_dispatch' trigger"}"#.into()),
            _ => (404, "application/json", "{}".into()),
        }
    });
    (server, dispatched)
}

/// A pinned repository leads the Git Ops tabs; the pin is on the page's head and in a tab's
/// right-click, with the repository's pages on GitHub and its checkout on this Mac.
#[test]
fn a_git_ops_repository_pins_to_the_front_from_its_head_or_its_menu() {
    use baboon_app::gitops::GitOpsAct;
    let (api, base) = live_project("gitops-pins");
    git(&base.join("proj/api"), &["remote", "add", "origin", "https://github.com/acme/api.git"]);
    git(&base.join("proj/web"), &["remote", "add", "origin", "https://github.com/acme/web.git"]);
    let (server, _dispatched) = deploys_stand_in();
    let mut api = api.with_secrets(Box::new(baboon_core::secrets::MemorySecrets::with(&[("github-token", "ghp_test")])));
    api.github_api = server.url.clone();
    // A second project, so that the sidebar has a scope row for each; the first stays selected.
    let first = api.engine.selected_project().map(|project| project.id).unwrap();
    let other = api.engine.add_project("Other", "/nowhere/other");
    api.engine.select_project(first);
    api.engine.refresh();
    let mut window = Driven::open_live(1400.0, 900.0, api);
    window.run(baboon_app::Act::ShowMainView(MainView::GitOps));
    let names =
        |window: &mut Driven| window.read(|shell| shell.gitops.board.repos.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>());
    window.until("both repositories", |shell| shell.gitops.board.repos.len() == 2);
    assert_eq!(names(&mut window), ["api", "web"]);
    let titles = |window: &mut Driven| {
        window.read(|shell| shell.gitops_tab_menu("web", "acme/web").iter().map(|item| item.title().to_string()).collect::<Vec<_>>())
    };
    assert_eq!(
        titles(&mut window),
        ["Pin to Front", "", "Open acme/web on GitHub", "Open Actions on GitHub", "", "Reveal the Checkout in Finder", "Copy Path"]
    );
    window.run(baboon_app::Act::GitOps(GitOpsAct::Pin { repo: "web".into(), pinned: true }));
    window.until("the pinned one in front", |shell| shell.gitops.board.repos.first().is_some_and(|(name, _)| name == "web"));
    window.until("the snapshot to say so", |shell| shell.repo_is_pinned("web"));
    assert_eq!(titles(&mut window)[0], "Unpin");
    assert!(!window.read(|shell| shell.repo_is_pinned("api")));
    window.picture("gitops-pinned");
    // The sidebar's groups fold: a folded Deploys group lists no repository.
    window.run(baboon_app::Act::GitOps(GitOpsAct::ToggleGroup("deploys")));
    window.run(baboon_app::Act::GitOps(GitOpsAct::ToggleGroup("pullRequests")));
    assert!(window.read(|shell| shell.gitops.collapsed.contains("deploys") && shell.gitops.collapsed.contains("pullRequests")));
    window.picture("gitops-folded");
    window.run(baboon_app::Act::GitOps(GitOpsAct::ToggleGroup("deploys")));
    window.run(baboon_app::Act::GitOps(GitOpsAct::ToggleGroup("pullRequests")));
    assert!(window.read(|shell| shell.gitops.collapsed.is_empty()));
    // One scope row for every project once there is more than one; a project picked there is
    // the list's scope whichever project is selected.
    window.run(baboon_app::Act::Pulls(baboon_app::pulls::PullsAct::Show { all: true }));
    window.until("a row per project", |shell| shell.pulls.board.open_by_project.len() == 2);
    window.run(baboon_app::Act::Pulls(baboon_app::pulls::PullsAct::ShowProject(other)));
    assert!(window.read(move |shell| shell.gitops.pulls && !shell.pulls.all && shell.pulls.project == Some(other)));
    window.picture("gitops-scopes");
    window.run(baboon_app::Act::Pulls(baboon_app::pulls::PullsAct::Show { all: true }));
    assert!(window.read(|shell| shell.pulls.all));
    window.run(baboon_app::Act::GitOps(GitOpsAct::Show("web".into())));
    window.run(baboon_app::Act::GitOps(GitOpsAct::Pin { repo: "web".into(), pinned: false }));
    window.until("the old order", |shell| shell.gitops.board.repos.first().is_some_and(|(name, _)| name == "api"));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn git_ops_reads_a_repositorys_deploys_and_ships_one_after_asking() {
    use baboon_app::gitops::GitOpsAct;
    use baboon_core::deployments::{Env, Health};
    let (api, base) = live_project("gitops");
    // Only `api` has a GitHub origin; the token is one a test made up, and GitHub is a stand-in.
    git(&base.join("proj/api"), &["remote", "add", "origin", "https://github.com/acme/api.git"]);
    let (server, dispatched) = deploys_stand_in();
    let mut api = api.with_secrets(Box::new(baboon_core::secrets::MemorySecrets::with(&[("github-token", "ghp_test")])));
    api.github_api = server.url.clone();
    api.engine.refresh();
    let mut window = Driven::open_live(1400.0, 900.0, api);
    window.run(baboon_app::Act::ShowMainView(MainView::GitOps));
    window.until("the timeline", |shell| shell.gitops.state("acme/api").is_some() && shell.gitops.loading.is_empty());
    assert_eq!(window.read(|shell| shell.gitops.board.repos.clone()), [("api".to_string(), "acme/api".to_string())]);
    let state = window.read(|shell| shell.gitops.state("acme/api").cloned().unwrap());
    assert_eq!(state.commits.len(), 4);
    let target = &state.targets[0];
    assert_eq!((target.app.as_str(), target.int_ahead_of_prod), ("Api", Some(2)));
    assert_eq!(target.int.as_ref().unwrap().behind_by, Some(0));
    assert_eq!(target.prod.as_ref().unwrap().behind_by, Some(2));
    assert!(server.asked().iter().all(|asked| asked.header("authorization") == Some("Bearer ghp_test")));
    window.picture("gitops");
    assert_eq!(window.read(|shell| shell.gitops.deploying_repo().map(str::to_string)), None, "nothing is shipping yet");
    // The menu bar's panel has the same deploys without the timeline, and the same question.
    window.update(|shell, cx| {
        shell.menu_bar.alone = true;
        cx.notify();
    });
    window.run(baboon_app::Act::MenuBar(baboon_app::menubar::MenuBarAct::Section(MainView::GitOps)));
    window.picture("menubar-gitops");
    window.update(|shell, cx| {
        shell.menu_bar.alone = false;
        cx.notify();
    });
    // Shipping is asked first: the confirmation names the workflow and the branch.
    window.run(baboon_app::Act::GitOps(GitOpsAct::AskDeploy { app: "Api".into(), env: Env::Prod }));
    let asked = window.read(|shell| shell.menu.as_ref().map(|menu| menu.items.len()));
    assert_eq!(asked, Some(3));
    assert!(!dispatched.load(std::sync::atomic::Ordering::SeqCst));
    window.picture("gitops-confirm");
    window.run(baboon_app::Act::DismissMenu);
    window.run(baboon_app::Act::GitOps(GitOpsAct::Deploy { repo: "api".into(), app: "Api".into(), env: Env::Prod }));
    window.until("the deploy to start", |shell| {
        shell
            .gitops
            .state("acme/api")
            .is_some_and(|state| state.targets[0].prod.as_ref().is_some_and(|prod| prod.latest_status == Health::Dispatched))
    });
    assert!(dispatched.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(window.read(|shell| shell.gitops.problem.clone()), None);
    // The sidebar's head leads to what is on its way.
    assert_eq!(window.read(|shell| shell.gitops.deploying_repo().map(str::to_string)), Some("api".to_string()));
    window.picture("gitops-starting");
    // The panel, open while the window is not in use, reads the deploys again at the page's
    // pace; closed, its beat reads nothing.
    let before = server.asked().len();
    window.update(|shell, cx| {
        shell.gitops.asked.insert("acme/api".into(), 0.0);
        shell.panel_tick(cx);
    });
    window.settle();
    assert_eq!(server.asked().len(), before, "the panel is not open");
    window.update(|shell, cx| {
        shell.menu_bar.alone = true;
        shell.menu_bar.section = MainView::GitOps;
        shell.panel_tick(cx);
    });
    // Waited on what the panel asked, not on the loading flag: the read can still be on its
    // way when the flag first reads empty.
    window.until("the panel's read", |shell| server.asked().len() > before && shell.gitops.loading.is_empty());
    // Pinned from the panel, the tab says so; nothing comes forward in the window for it.
    window.run(baboon_app::Act::GitOps(GitOpsAct::Pin { repo: "api".into(), pinned: true }));
    window.until("pinned", |shell| shell.repo_is_pinned("api"));
    window.picture("menubar-gitops-pinned");
    window.run(baboon_app::Act::GitOps(GitOpsAct::Pin { repo: "api".into(), pinned: false }));
    window.until("unpinned", |shell| !shell.repo_is_pinned("api"));
    window.update(|shell, cx| {
        shell.menu_bar.alone = false;
        cx.notify();
    });
    // The next read finds the run GitHub now lists.
    window.run(baboon_app::Act::GitOps(GitOpsAct::Refresh));
    window.until("the run to be listed", |shell| {
        shell
            .gitops
            .state("acme/api")
            .is_some_and(|state| state.targets[0].prod.as_ref().is_some_and(|prod| prod.latest_status == Health::Queued))
    });
    // A workflow GitHub will not dispatch says why, on the page.
    window.run(baboon_app::Act::GitOps(GitOpsAct::Deploy { repo: "api".into(), app: "Api".into(), env: Env::Int }));
    window.until("the refusal", |shell| shell.gitops.problem.is_some());
    assert!(window.read(|shell| shell.gitops.problem.clone().unwrap()).contains("workflow_dispatch"));
    window.picture("gitops-refused");
    window.run(baboon_app::Act::GitOps(GitOpsAct::DismissProblem));
    assert_eq!(window.read(|shell| shell.gitops.problem.clone()), None);
    let _ = std::fs::remove_dir_all(&base);
}

/// A stand-in for GitHub's GraphQL: `acme/api` with four pull requests, one of them asking the
/// signed-in account ("me") for a review.
fn pulls_stand_in() -> baboon_core::http::standin::StandIn {
    let node = |number: u64, title: &str, author: &str, state: &str, draft: bool, extra: serde_json::Value| {
        let mut node = json!({
            "number": number, "title": title, "url": format!("https://github.com/acme/api/pull/{number}"), "state": state, "isDraft": draft,
            "baseRefName": "main", "headRefName": format!("feature/b{number}"), "headRefOid": format!("head{number}"),
            "updatedAt": "2026-09-10T17:00:00Z", "additions": 120 * number, "deletions": 14 * number, "changedFiles": number,
            "totalCommentsCount": number - 3, "mergeable": if number == 9 { "CONFLICTING" } else { "MERGEABLE" },
            "repository": { "nameWithOwner": "acme/api" }, "author": { "login": author },
            "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "state": if number == 7 { "FAILURE" } else { "SUCCESS" } } } }] }
        });
        for (key, value) in extra.as_object().unwrap() {
            node[key] = value.clone();
        }
        node
    };
    baboon_core::http::standin::StandIn::serve(move |asked| {
        if (asked.method.as_str(), asked.path()) != ("POST", "/graphql") {
            return (404, "application/json", "{}".into());
        }
        let body: serde_json::Value = serde_json::from_str(&asked.body).unwrap_or_default();
        let text = body["query"].as_str().unwrap_or("");
        let mine = node(
            5,
            "ENG-412 Fix the login loop on expired sessions",
            "me",
            "OPEN",
            false,
            json!({
                "reviewDecision": "APPROVED",
                "latestReviews": { "nodes": [{ "author": { "login": "robin" }, "state": "APPROVED", "submittedAt": "2026-09-10T16:00:00Z" }] }
            }),
        );
        let asked_of_me = node(
            7,
            "Search: rank exact matches first",
            "robin",
            "OPEN",
            false,
            json!({
                "reviewDecision": "REVIEW_REQUIRED",
                "reviewRequests": { "nodes": [{ "requestedReviewer": { "__typename": "User", "login": "me" } }, { "requestedReviewer": { "__typename": "User", "login": "kim" } }] },
                "timelineItems": { "nodes": [{ "createdAt": "2026-09-10T15:00:00Z", "requestedReviewer": { "__typename": "User", "login": "me" } }] }
            }),
        );
        let draft = node(9, "Billing export: stream rows", "kim", "OPEN", true, json!({}));
        let merged = node(3, "Bump dependencies", "robin", "MERGED", false, json!({ "mergedAt": "2026-09-09T10:00:00Z" }));
        let data = if text.contains("viewer { login }") {
            json!({ "viewer": { "login": "me" }, "asked": { "nodes": [asked_of_me] }, "reviewed": { "nodes": [] }, "authored": { "nodes": [mine] } })
        } else if text.contains("open: pullRequests") {
            let alias = text
                .split("repository(")
                .next()
                .and_then(|head| head.rsplit("  ").next())
                .unwrap_or("r0:")
                .trim()
                .trim_end_matches(':')
                .to_string();
            json!({ alias: { "open": { "nodes": [mine, asked_of_me, draft] }, "done": { "nodes": [merged] } } })
        } else if text.contains("pullRequests(headRefName:") {
            // Each branch asked about: pull request 7 is the one on feature/b7, the rest have none.
            let mut data = serde_json::Map::new();
            let mut repository = String::new();
            for line in text.lines().map(str::trim) {
                let Some((alias, rest)) = line.split_once(": ") else { continue };
                if rest.starts_with("repository(") {
                    repository = alias.to_string();
                    data.insert(repository.clone(), json!({}));
                } else if rest.starts_with("pullRequests(headRefName:") {
                    let nodes = if rest.contains("\"feature/b7\"") { vec![asked_of_me.clone()] } else { Vec::new() };
                    data[&repository][alias] = json!({ "nodes": nodes });
                }
            }
            serde_json::Value::Object(data)
        } else {
            json!({})
        };
        (200, "application/json", json!({ "data": data }).to_string())
    })
}

#[test]
fn git_ops_lists_pull_requests_in_bands_and_what_asks_for_a_review() {
    use baboon_app::pulls::PullsAct;
    use baboon_core::board::Group;
    use baboon_core::review_settings::Mode;
    let (api, base) = live_project("pulls");
    git(&base.join("proj/api"), &["remote", "add", "origin", "https://github.com/acme/api.git"]);
    let server = pulls_stand_in();
    let mut api = api.with_secrets(Box::new(baboon_core::secrets::MemorySecrets::with(&[("github-token", "ghp_test")])));
    api.github_api = server.url.clone();
    api.engine.refresh();
    let mut window = Driven::open_live(1500.0, 900.0, api);
    // The people's pictures come from a stand-in too: one for "me", none for anyone else.
    let pictures = baboon_core::http::standin::StandIn::serve(|asked| match asked.path() {
        "/me.png" => (
            200,
            "image/svg+xml",
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" fill="#e91e63"/></svg>"##.into(),
        ),
        _ => (404, "text/plain", "Not Found".into()),
    });
    let from = pictures.url.clone();
    window.update(move |shell, _| shell.faces.base = Some(from));
    // The clock reads the queue with another page in front, and not again within three minutes.
    assert!(window.read(|shell| !shell.pulls.auto && shell.pulls.read_at.is_none()), "a test asks when it means to");
    window.update(|shell, cx| {
        shell.pulls_tick(cx);
        assert!(shell.pulls.read_at.is_none(), "off, the clock asks nothing");
        shell.pulls.auto = true;
        shell.pulls_tick(cx);
    });
    window.until("the clock's read", |shell| !shell.pulls.loading && !shell.pulls.board.viewer.is_empty());
    let read_at = window.read(|shell| shell.pulls.read_at);
    assert!(read_at.is_some());
    window.update(|shell, cx| {
        shell.pulls_tick(cx);
        shell.pulls.auto = false;
    });
    assert_eq!(window.read(|shell| (shell.pulls.read_at, shell.pulls.loading)), (read_at, false));
    window.run(baboon_app::Act::ShowMainView(MainView::GitOps));
    window.run(baboon_app::Act::Pulls(PullsAct::Show { all: false }));
    window.until("the pull requests", |shell| !shell.pulls.loading && !shell.pulls.board.viewer.is_empty());
    // A row never fetches: the board asked once for each person it lists, and the one picture
    // there is has been published.
    window.until("the author's picture", |shell| shell.faces.image("me").is_some());
    assert_eq!(window.read(|shell| (shell.faces.count(), shell.faces.image("robin").is_some())), (1, false));
    let asked: Vec<String> = pictures.asked().iter().map(|asked| asked.path().to_string()).collect();
    assert_eq!(asked.iter().filter(|path| *path == "/me.png").count(), 1, "{asked:?}");
    assert!(asked.contains(&"/robin.png".to_string()), "{asked:?}");
    let numbers = |shell: &Shell| {
        shell
            .pulls
            .board
            .bands
            .iter()
            .map(|(group, rows)| (*group, rows.iter().map(|row| row.entry.pr.number).collect::<Vec<_>>()))
            .collect::<Vec<_>>()
    };
    // Mine: what the signed-in account opened.
    assert_eq!(window.read(|shell| (shell.pulls.board.mode, shell.pulls.board.viewer.clone())), (Mode::Mine, "me".to_string()));
    assert_eq!(window.read(numbers), [(Group::Open, vec![5])]);
    assert_eq!(window.read(|shell| (shell.pulls.board.open_here, shell.pulls.board.asks)), (1, 1));
    // Everyone: the repository's, open before drafts before merged.
    window.run(baboon_app::Act::Pulls(PullsAct::Mode(Mode::Everyone)));
    window.until("everyone's", move |shell| shell.pulls.board.bands.len() == 3);
    assert_eq!(window.read(numbers), [(Group::Open, vec![5, 7]), (Group::Draft, vec![9]), (Group::Merged, vec![3])]);
    assert_eq!(
        window.read(|shell| (shell.pulls.board.authors.clone(), shell.pulls.board.reviewers.clone())),
        (vec!["kim".to_string(), "me".into(), "robin".into()], vec!["kim".to_string(), "me".into(), "robin".into()])
    );
    // The Git Ops tab's own menu leads to the requests, and its tip counts the ones not seen.
    let menu = window.read(|shell| {
        baboon_app::topbar::switcher_menu(shell, MainView::GitOps).iter().map(|item| item.title().to_string()).collect::<Vec<_>>()
    });
    assert_eq!(menu[..4], ["Show Review Requests", "Mark Review Requests as Seen", "", "Review Notifications…"], "{menu:?}");
    assert_eq!(
        baboon_app::topbar::switcher_help(MainView::GitOps, 2, false, false),
        "Git Ops — 2 review requests you have not looked at. Click to see them; right-click to mark them seen."
    );
    assert_eq!(baboon_app::topbar::switcher_help(MainView::GitOps, 0, false, true), "Git Ops");
    assert!(baboon_app::topbar::switcher_help(MainView::DockedApps, 0, true, false).ends_with("Double-click to unlock them."));
    // The bands and their rows are one lazy list: three heads and four rows.
    assert_eq!(window.read(|shell| shell.pulls.listed.count()), 7);
    window.picture("pulls-everyone");
    // A row's menu: a pull request this account has not reviewed offers no loop.
    let menu_of = |window: &mut Driven, number: u64| {
        let id = window.read(move |shell| shell.pulls.rows().find(|row| row.entry.pr.number == number).map(|row| row.entry.id()).unwrap());
        window.run(baboon_app::Act::Pulls(PullsAct::Menu(id)));
        let titles: Vec<String> = window.read(|shell| {
            shell.menu.as_ref().map(|menu| menu.items.iter().map(|item| item.title().to_string()).collect()).unwrap_or_default()
        });
        window.update(|shell, _| shell.menu = None);
        titles
    };
    let titles = menu_of(&mut window, 5);
    assert_eq!(titles[..2], ["Review…".to_string(), "Review With".to_string()], "{titles:?}");
    assert!(!titles.iter().any(|title| title.contains("New Commits")), "{titles:?}");
    // The table is fitted to the page as it was drawn: the columns it has room for.
    let (measured, opened) = window.read(|shell| (shell.pulls.width.get(), 0.0));
    let _ = opened;
    assert!(measured > 600.0, "the page's width is read as it is painted: {measured}");
    // The filters narrow it, and a row's menu offers its author.
    window.run(baboon_app::Act::Pulls(PullsAct::Pick { reviewers: false }));
    assert_eq!(window.read(|shell| shell.menu.as_ref().map(|menu| menu.items.len())), Some(5));
    window.run(baboon_app::Act::DismissMenu);
    window.run(baboon_app::Act::Pulls(PullsAct::Author(Some("robin".into()))));
    window.until("robin's", move |shell| shell.pulls.board.bands.len() == 2);
    assert_eq!(window.read(numbers), [(Group::Open, vec![7]), (Group::Merged, vec![3])]);
    // Review… and its rule, the three links, a rule and the author.
    window.run(baboon_app::Act::Pulls(PullsAct::Menu("acme/api#7".into())));
    assert_eq!(window.read(|shell| shell.menu.as_ref().map(|menu| menu.items.len())), Some(8));
    window.run(baboon_app::Act::DismissMenu);
    window.run(baboon_app::Act::Pulls(PullsAct::Author(None)));
    // Reviews: what asks for yours, kept in the settings.
    window.run(baboon_app::Act::Pulls(PullsAct::Mode(Mode::Review)));
    window.until("the reviews", move |shell| shell.pulls.board.bands.first().is_some_and(|(group, _)| *group == Group::AskedOfYou));
    assert_eq!(window.read(numbers), [(Group::AskedOfYou, vec![7])]);
    let asked = window.read(|shell| shell.pulls.board.bands[0].1[0].clone());
    assert_eq!(asked.tag.as_deref(), Some("Your review"));
    window.picture("pulls-reviews");
    window.until("the mode to be kept", {
        let home = base.join("home");
        move |_| {
            std::fs::read(home.join("state.json"))
                .ok()
                .and_then(|data| serde_json::from_slice::<serde_json::Value>(&data).ok())
                .is_some_and(|state| state["settings"]["review"]["mode"] == "review")
        }
    });
    window.run(baboon_app::Act::Pulls(PullsAct::MarkSeen));
    window.until("nothing unseen", |shell| shell.pulls.board.unseen == 0);
    // Pull request 7's branch checked out in a worktree here: its row names the worktree, and
    // wears the mark of an agent at work there.
    let b7 = base.join("proj/api.worktrees/api.b7");
    git(&base.join("proj/api"), &["worktree", "add", "-q", "-b", "feature/b7", b7.to_str().unwrap()]);
    window.update(|shell, cx| {
        shell.ask(|api| api.refresh());
        shell.refresh_pulls(true, cx);
    });
    let placed = |shell: &Shell| {
        shell.pulls.rows().filter_map(|row| row.entry.worktree.as_ref().map(|worktree| worktree.path.clone())).collect::<Vec<_>>()
    };
    window.until("pull request 7 in its worktree", move |shell| !placed(shell).is_empty());
    let placed = window.read(placed);
    {
        let path = placed[0].clone();
        window.update(move |shell, cx| {
            let mut snapshot = (*shell.snapshot).clone();
            snapshot.live.insert(path, baboon_core::pods_page::LiveSummary { working_agents: 1, ..Default::default() });
            shell.snapshot = std::sync::Arc::new(snapshot);
            cx.notify();
        });
        window.settle();
        window.picture("pulls-agent-at-work");
    }
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn the_grotto_keeps_a_stash_and_opens_folders_as_spaces() {
    use baboon_app::grotto::GrottoAct;
    use baboon_core::spaces::Section;
    let (api, base) = live_project("grotto");
    let home = base.join("home");
    let mut window = Driven::open_live(1400.0, 900.0, api);
    window.run(baboon_app::Act::ShowMainView(MainView::Grotto));
    window.until("the stash to be read", |shell| shell.grotto.board.loaded && shell.grotto.composer.is_some());
    assert_eq!(window.read(|shell| shell.grotto.board.messages.len()), 0);
    window.picture("grotto-empty");
    let say = |window: &mut Driven, text: &str| {
        let text = text.to_string();
        window.update(move |shell, cx| shell.grotto.composer.clone().unwrap().update(cx, |input, cx| input.set_text(&text, cx)));
        window.run(baboon_app::Act::Grotto(GrottoAct::Send));
    };
    say(&mut window, "Remember: `cargo fmt` before every commit");
    say(&mut window, "The staging URL is **https://staging.example.test**");
    window.until("two messages", |shell| shell.grotto.board.messages.len() == 2);
    // Signed with the account's name and its initials (a stand-in name: never the real one here).
    window.update(|shell, cx| {
        shell.grotto.who = "Ada Lovelace".into();
        cx.notify();
    });
    assert_eq!(window.read(|shell| shell.grotto.name()), "Ada Lovelace");
    window.picture("grotto-stash-signed");
    // The stash's own search: typing filters, Escape empties it.
    let search = window.update(|shell, cx| shell.grotto.query.clone().unwrap().read(cx).focus_handle(cx));
    window.focus(&search);
    window.type_text("staging");
    assert_eq!(window.read(|shell| shell.grotto.query_text.clone()), "staging");
    window.picture("grotto-stash-search");
    window.keys("escape");
    assert_eq!(window.read(|shell| shell.grotto.query_text.clone()), "");
    // A file rides with the next message; its copy is the stash's own.
    let note = base.join("notes.txt");
    std::fs::write(&note, "a note to keep\n").unwrap();
    window.run(baboon_app::Act::Grotto(GrottoAct::Attach(vec![note.clone()])));
    window.until("the draft's file", |shell| shell.grotto.board.draft.len() == 1 && shell.grotto.importing == 0);
    // While another file is still coming in, Send waits: the message would go without it.
    window.update(|shell, cx| {
        shell.grotto.importing = 1;
        cx.notify();
    });
    say(&mut window, "the notes");
    window.pass(std::time::Duration::from_millis(200));
    assert_eq!(window.read(|shell| shell.grotto.board.messages.len()), 2, "held while importing");
    window.picture("grotto-importing");
    window.update(|shell, cx| {
        shell.grotto.importing = 0;
        cx.notify();
    });
    window.run(baboon_app::Act::Grotto(GrottoAct::Send));
    window.until("three messages", |shell| shell.grotto.board.messages.len() == 3 && shell.grotto.board.draft.is_empty());
    let (first, third) = window.read(|shell| (shell.grotto.board.messages[0].id, shell.grotto.board.messages[2].clone()));
    assert_eq!((third.text.as_str(), third.attachments[0].name.as_str()), ("the notes", "notes.txt"));
    let chip = third.attachments[0].id;
    let copy = window.read(move |shell| shell.grotto.board.files[&chip].clone());
    std::fs::remove_file(&note).unwrap();
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "a note to keep\n");
    // Pressed and moved, a kept file goes out as a drag of the stash's copy (a stand-in here
    // for AppKit's session; a press that does not move stays a click). Felt for with presses
    // alone, never a release, so nothing on the way is clicked.
    let dragged: std::rc::Rc<std::cell::RefCell<Vec<std::path::PathBuf>>> = Default::default();
    let seen = dragged.clone();
    window.update(move |shell, cx| {
        shell.grotto.drag_out = Some(std::rc::Rc::new(move |files: &[std::path::PathBuf]| {
            seen.borrow_mut().extend_from_slice(files);
            true
        }));
        cx.notify();
    });
    window.settle();
    let mut found = None;
    'feel: for x in [480.0, 520.0, 440.0, 560.0] {
        for step in 0..150 {
            let y = 880.0 - step as f32 * 5.0;
            let position = gpui::point(px(x), px(y));
            window
                .cx
                .update_window(window.window.into(), |_, w, cx| {
                    w.dispatch_event(
                        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                            button: gpui::MouseButton::Left,
                            position,
                            modifiers: Default::default(),
                            click_count: 1,
                            first_mouse: false,
                        }),
                        cx,
                    );
                })
                .unwrap();
            if window.read(move |shell| shell.grotto.pressed.map(|(id, _)| id)) == Some(chip) {
                found = Some(position);
                break 'feel;
            }
        }
    }
    let from = found.expect("the file's chip under a press");
    // Felt for from below, the press is near the chip's bottom edge: the move goes up and in.
    let to = gpui::point(from.x + px(5.0), from.y - px(4.0));
    window
        .cx
        .update_window(window.window.into(), |_, w, cx| {
            w.dispatch_event(
                gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                    position: to,
                    pressed_button: Some(gpui::MouseButton::Left),
                    modifiers: Default::default(),
                }),
                cx,
            );
        })
        .unwrap();
    assert_eq!(*dragged.borrow(), vec![copy.clone()], "the kept copy, not the original");
    assert!(window.read(|shell| shell.grotto.pressed.is_none()));
    // Pinned, edited, and found by the filter.
    window.run(baboon_app::Act::Grotto(GrottoAct::Pin { id: first, pinned: true }));
    window.run(baboon_app::Act::Grotto(GrottoAct::Edit(first)));
    assert_eq!(window.read(|shell| shell.grotto.editing), Some(first));
    say(&mut window, "Remember: `cargo fmt` and clippy before every commit");
    window.until("the edit", |shell| shell.grotto.board.messages[0].edited_at.is_some() && shell.grotto.board.messages[0].pinned);
    assert_eq!(window.read(|shell| (shell.grotto.editing, shell.grotto.board.messages.len())), (None, 3));
    window.run(baboon_app::Act::Grotto(GrottoAct::Menu(first)));
    assert_eq!(window.read(|shell| shell.menu.as_ref().map(|menu| menu.items.len())), Some(5));
    window.run(baboon_app::Act::DismissMenu);
    window.picture("grotto-stash");
    // Deleting a message takes its file.
    let last = window.read(|shell| shell.grotto.board.messages[2].id);
    window.run(baboon_app::Act::Grotto(GrottoAct::Delete(last)));
    window.until("two left", |shell| shell.grotto.board.messages.len() == 2);
    assert!(home.join("Stash").exists());
    // Refresh on this page reads the stash from disk again: a message another hand wrote
    // (a second copy of the app, a restore) shows.
    assert_eq!(window.read(|shell| shell.refresh_help()), "Re-read the stash from disk and look at every space's folders again");
    let mut outside = baboon_core::stash::Store::new(&home.join("Stash"));
    outside.load(baboon_core::time::now_seconds()).unwrap();
    outside.put(&baboon_core::stash::Message::new("written elsewhere", Vec::new(), baboon_core::time::now_seconds())).unwrap();
    window.run(baboon_app::Act::Refresh);
    window.until("the message from disk", |shell| shell.grotto.board.messages.iter().any(|message| message.text == "written elsewhere"));
    window.run(baboon_app::Act::ShowMainView(MainView::GitOps));
    assert!(window.read(|shell| shell.refresh_help()).starts_with("Ask GitHub again"));
    window.run(baboon_app::Act::ShowMainView(MainView::Grotto));
    // A folder opens as a space: a tab of its own, with no project around it.
    let scratch = base.join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    std::fs::write(scratch.join("todo.md"), "# To do\n").unwrap();
    let folder = scratch.to_string_lossy().into_owned();
    window.run(baboon_app::Act::Grotto(GrottoAct::OpenFolders(vec![folder.clone()])));
    window.until("the space's tab", |shell| {
        matches!(shell.selection.workbench, Some(Target::Space { .. })) && shell.snapshot.spaces.len() == 1
    });
    let (id, name, folders) = window.read(|shell| {
        let (space, folders) = &shell.snapshot.spaces[0];
        (space.id, space.name.clone(), folders.iter().map(|worktree| worktree.path.clone()).collect::<Vec<_>>())
    });
    // A space keeps the folder's path as the Finder says it, without the kernel's `/private`.
    assert_eq!((name.as_str(), folders), ("scratch", vec![folder.trim_start_matches("/private").to_string()]));
    assert_eq!(window.read(move |shell| shell.tab_title(&Target::Space { id })), "scratch");
    window.picture("grotto-space-tab");
    // The tab's own head renames the space, in the field a pod is named in.
    let more = window.update(move |shell, _| {
        let target = Target::Space { id };
        let worktrees = baboon_app::workbench::worktrees(&shell.snapshot, &target);
        baboon_app::workbench::header::more(shell, &target, &worktrees).iter().map(|item| item.title().to_string()).collect::<Vec<_>>()
    });
    assert_eq!(more[..2], ["Pin".to_string(), "Rename…".to_string()], "{more:?}");
    for name in ["notes", "scratch"] {
        window.run(baboon_app::Act::Pod(baboon_app::pod_menu::PodAct::RenameSpace(id)));
        assert!(window.read(move |shell| shell.rename.as_ref().is_some_and(|rename| rename.space == Some(id))));
        window.type_text(name);
        window.keys("enter");
        window.until("the new name", move |shell| shell.rename.is_none() && shell.tab_title(&Target::Space { id }) == name);
    }
    // The same folder again is the same space; back on the page it is listed, pinned, and gone.
    window.run(baboon_app::Act::ShowAll);
    window.run(baboon_app::Act::Grotto(GrottoAct::OpenFolders(vec![folder])));
    window.until("still one space", |shell| shell.grotto.board.spaces.len() == 1);
    window.run(baboon_app::Act::ShowAll);
    // A space set up by hand: a name and two folders, one left out again and put back.
    let (docs, notes) = (base.join("docs"), base.join("notes"));
    for folder in [&docs, &notes] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let (docs, notes) = (docs.to_string_lossy().into_owned(), notes.to_string_lossy().into_owned());
    let grotto = |act: GrottoAct| baboon_app::Act::Grotto(act);
    window.run(grotto(GrottoAct::NewSpace));
    window.run(grotto(GrottoAct::NewSpaceCreate));
    assert!(window.read(|shell| shell.grotto.new_space.is_some()), "a space of nothing is not made");
    window.run(grotto(GrottoAct::NewSpaceFolders(vec![docs.clone(), notes.clone(), docs.clone()])));
    // Named twice, a folder is there once; a folder is kept as the Finder says it.
    let listed = window.read(|shell| shell.grotto.new_space.as_ref().unwrap().folders.clone());
    assert_eq!(listed.len(), 2, "{listed:?}");
    window.run(grotto(GrottoAct::NewSpaceLeaveOut(listed[1].clone())));
    assert_eq!(window.read(|shell| shell.grotto.new_space.as_ref().unwrap().folders.len()), 1);
    window.run(grotto(GrottoAct::NewSpaceFolders(vec![notes.clone()])));
    window.type_text("Writing");
    window.picture("grotto-new-space");
    window.run(grotto(GrottoAct::NewSpaceCreate));
    window.until("the space made by hand", |shell| {
        shell.grotto.new_space.is_none()
            && shell.grotto.board.spaces.iter().any(|space| space.name == "Writing" && space.folders.len() == 2)
    });
    let writing = window.read(|shell| shell.grotto.board.spaces.iter().find(|space| space.name == "Writing").unwrap().id);
    assert_eq!(window.read(|shell| shell.selection.workbench.clone()), Some(Target::Space { id: writing }));
    // Its menu takes a folder out (never the last) and adds one.
    window.run(grotto(GrottoAct::SpaceMenu(writing)));
    let titles = window.read(|shell| shell.menu.as_ref().unwrap().items.iter().map(|item| item.title().to_string()).collect::<Vec<_>>());
    for wanted in ["Add Folder…", "Take Folder Out", "Reveal in Finder", "Copy Path", "Remove Space"] {
        assert!(titles.iter().any(|title| title == wanted), "{wanted} in {titles:?}");
    }
    window.run(baboon_app::Act::DismissMenu);
    let folders_of =
        move |shell: &Shell| shell.grotto.board.spaces.iter().find(|space| space.id == writing).map(|space| space.folders.len());
    let first = window.read(move |shell| shell.grotto.board.spaces.iter().find(|space| space.id == writing).unwrap().folders[0].clone());
    window.run(grotto(GrottoAct::TakeOut { id: writing, path: first }));
    window.until("one folder left", move |shell| folders_of(shell) == Some(1));
    let last = window.read(move |shell| shell.grotto.board.spaces.iter().find(|space| space.id == writing).unwrap().folders[0].clone());
    window.run(grotto(GrottoAct::TakeOut { id: writing, path: last }));
    window.run(grotto(GrottoAct::AddFolders { id: writing, folders: vec![docs.clone(), notes.clone()] }));
    window.until("both again", move |shell| folders_of(shell) == Some(2));
    window.run(grotto(GrottoAct::RemoveSpace(writing)));
    window.until("the space forgotten", |shell| shell.grotto.board.spaces.len() == 1);
    assert!(std::path::Path::new(&docs).is_dir(), "its folders are the user's and stay");
    window.run(baboon_app::Act::ShowAll);
    // The menu bar's panel: a quick note kept, the latest of the stash, the spaces.
    use baboon_app::menubar::MenuBarAct;
    let before = window.read(|shell| shell.grotto.board.messages.len());
    window.update(|shell, cx| {
        shell.menu_bar.alone = true;
        cx.notify();
    });
    window.run(baboon_app::Act::MenuBar(MenuBarAct::Section(MainView::Grotto)));
    assert!(window.read(|shell| shell.grotto.note.is_some()), "the panel's note field");
    window.run(baboon_app::Act::Grotto(GrottoAct::Keep("  \nremember the milk\nand the eggs".into())));
    window.until("the note kept", move |shell| shell.grotto.board.messages.len() == before + 1);
    let kept = window.read(|shell| shell.grotto.board.messages.last().cloned().unwrap());
    assert_eq!(baboon_app::grotto::summary(&kept), "remember the milk");
    // Kept: the button says "Stashed" for a moment, then is itself again.
    assert!(window.read(|shell| shell.grotto.stashed.is_some()), "the Stashed flash");
    // A space where an agent works says so on its row.
    let space_folder = window.read(|shell| shell.grotto.board.spaces[0].folders[0].clone());
    window.update(move |shell, cx| {
        let mut snapshot = (*shell.snapshot).clone();
        snapshot.live.insert(space_folder, baboon_core::pods_page::LiveSummary { working_agents: 1, ..Default::default() });
        shell.snapshot = std::sync::Arc::new(snapshot);
        cx.notify();
    });
    window.picture("menubar-grotto");
    window.pass(std::time::Duration::from_millis(1400));
    assert!(window.read(|shell| shell.grotto.stashed.is_none()), "the flash ends");
    // A click on a recent row copies the message back and says "Copied" there.
    window.run(baboon_app::Act::Grotto(GrottoAct::Copy(kept.id)));
    assert_eq!(window.read(|shell| shell.grotto.copied), Some(kept.id));
    assert_eq!(window.read(|shell| shell.grotto.handed_back.last().map(|(text, _)| text.clone())), Some(kept.text.clone()));
    window.picture("menubar-grotto-copied");
    window.run(baboon_app::Act::MenuBar(MenuBarAct::ShowGrotto(Section::Stash)));
    window.until("the stash in the window", |shell| shell.grotto.board.section == Section::Stash);
    window.update(|shell, cx| {
        shell.menu_bar.alone = false;
        cx.notify();
    });
    window.run(baboon_app::Act::Grotto(GrottoAct::Show(Section::Spaces)));
    window.run(baboon_app::Act::Grotto(GrottoAct::PinSpace { id, pinned: true }));
    window.until("the pin", |shell| shell.grotto.board.section == Section::Spaces && shell.grotto.board.spaces[0].pinned);
    window.picture("grotto-spaces");
    window.run(baboon_app::Act::Grotto(GrottoAct::RemoveSpace(id)));
    window.until("no spaces", |shell| shell.grotto.board.spaces.is_empty() && shell.snapshot.spaces.is_empty());
    assert!(scratch.join("todo.md").exists(), "the folder is the user's");
    assert!(window.read(|shell| !shell.selection.open.iter().any(|tab| matches!(tab, Target::Space { .. }))));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_routine_is_made_scheduled_run_in_a_terminal_and_deleted() {
    use baboon_app::routines::RoutinesAct;
    use baboon_core::pods_page::PodKind;
    use baboon_core::routines::Mode;
    let (mut api, base) = live_project("routines");
    // No agent's CLI is started here: a run is a bare shell that says it is up.
    api.hosting = baboon_core::hosting::Hosting::starting(|terminal| {
        let mut env = baboon_core::hosted::environment(std::iter::empty());
        env.insert("PATH".into(), "/usr/bin:/bin".into());
        terminal.start_with("/bin/sh", &["-c".into(), "printf 'up\\n'; cat".into()], env)
    });
    // A skill of the user's own, in a home that is this test's.
    let skill = base.join("home/.claude/skills/sweep");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\nname: sweep\ndescription: Sweep the repository for loose ends\n---\nSweep.\n").unwrap();
    let places = baboon_core::skills::Places::at(base.join("home"));
    let mut window = Driven::open_live(1400.0, 900.0, api);
    window.update(move |shell, _| shell.routines.places = places);
    window.run(baboon_app::Act::SetKind(PodKind::Routines));
    window.run(baboon_app::Act::Tick);
    window.until("the routines to be read", |shell| shell.routines.loaded);
    window.picture("routines-empty");

    // The editor: a name is asked for, the skill is found on disk, the schedule is chosen.
    window.run(baboon_app::Act::Routines(RoutinesAct::New));
    window.until("the skills", |shell| shell.routines.editor.as_ref().is_some_and(|editor| editor.skills.is_some()));
    window.run(baboon_app::Act::Routines(RoutinesAct::Save { run: false }));
    assert_eq!(window.read(|shell| shell.routines.editor.as_ref().unwrap().problem.clone()).as_deref(), Some("Give it a name"));
    let found = window.read(|shell| shell.routines.editor.as_ref().unwrap().skills.clone().unwrap());
    let sweep = found.iter().find(|skill| skill.name == "sweep").expect("the user's skill");
    assert_eq!(sweep.invocation, "/sweep");
    window.run(baboon_app::Act::Routines(RoutinesAct::Skill(Some(sweep.id.clone()))));
    // An empty name takes the skill's.
    assert_eq!(window.update(|shell, cx| shell.routines.editor.as_ref().unwrap().name.read(cx).text().to_string()), "sweep");
    window.update(|shell, cx| {
        shell.routines.editor.as_ref().unwrap().name.clone().update(cx, |input, cx| input.set_text("Morning sweep", cx))
    });
    window.run(baboon_app::Act::Routines(RoutinesAct::Repo(Some("web".into()))));
    // The skill's invocation is in its field, and the message is several lines: what a run
    // would say today stands under it.
    assert_eq!(window.update(|shell, cx| shell.routines.editor.as_ref().unwrap().invocation.read(cx).text().to_string()), "/sweep");
    let message = window.read(|shell| shell.routines.editor.as_ref().unwrap().prompt.clone());
    let handle = window.update(|_, cx| gpui::Focusable::focus_handle(message.read(cx), cx));
    window.focus(&handle);
    window.keys("cmd-a");
    window.type_text("{invocation} in {repo}");
    window.keys("enter");
    window.type_text("then stop");
    assert_eq!(window.update(|_, cx| message.read(cx).text().to_string()), "{invocation} in {repo}\nthen stop");
    window.until("today's message", |shell| {
        shell.routines.editor.as_ref().is_some_and(|editor| editor.preview == "/sweep in web\nthen stop")
    });
    window.run(baboon_app::Act::Routines(RoutinesAct::Scheduled(true)));
    window.run(baboon_app::Act::Routines(RoutinesAct::Weekday(7)));
    window.run(baboon_app::Act::Routines(RoutinesAct::Mode(Mode::Run)));
    window.update(|shell, cx| shell.routines.editor.as_ref().unwrap().time.clone().update(cx, |input, cx| input.set_text("25:00", cx)));
    window.run(baboon_app::Act::Routines(RoutinesAct::Save { run: false }));
    assert!(window.read(|shell| shell.routines.editor.as_ref().unwrap().problem.clone()).unwrap().contains("not a time"));
    window.update(|shell, cx| shell.routines.editor.as_ref().unwrap().time.clone().update(cx, |input, cx| input.set_text("07:30", cx)));
    window.picture("routines-editor");
    window.run(baboon_app::Act::Routines(RoutinesAct::Save { run: false }));
    window.until("the routine", |shell| shell.routines.editor.is_none() && shell.routines.rows.len() == 1);
    assert_eq!(window.read(|shell| baboon_app::routines::kind_title(&shell.routines)), "Routines 1");
    let row = window.read(|shell| shell.routines.rows[0].clone());
    let id = row.routine.id;
    assert_eq!((row.routine.name.as_str(), row.routine.invocation.as_str(), row.repo.as_deref()), ("Morning sweep", "/sweep", Some("web")));
    assert_eq!(row.routine.prompt, "{invocation} in {repo}\nthen stop");
    assert_eq!(row.routine.schedule.summary(), "Mon, Tue, Wed, Thu, Fri, Sat at 07:30");
    assert!(row.next.is_some() && row.unavailable.is_none() && !row.has_run && row.routine.due.is_none());

    // Run: a hosted terminal at the repository's main checkout, shown in that folder's tab.
    let notes = std::rc::Rc::new(baboon_app::notify::Recording::default());
    let installed = notes.clone();
    window.update(move |shell, _| shell.notifier = installed);
    window.run(baboon_app::Act::Routines(RoutinesAct::Run(id)));
    window.until("the run", |shell| shell.routines.starting.is_empty() && shell.routines.rows[0].has_run);
    // Run by hand, a reminder standing on it is answered: its notification is taken back.
    assert_eq!(*notes.withdrawn.borrow(), [baboon_app::notify::routine_id(id)]);
    let ran = window.read(|shell| shell.routines.rows[0].routine.clone());
    assert_eq!(ran.note, None);
    assert!(ran.last_run_at.is_some() && !ran.last_run_scheduled);
    let terminal = Uuid::parse_str(ran.last_terminal.as_deref().unwrap()).unwrap();
    let web = base.join("proj/web").to_string_lossy().into_owned();
    assert_eq!(window.read(|shell| shell.selection.workbench.clone()), Some(Target::Worktree { path: web }));
    assert!(window.read(move |shell| shell
        .selection
        .layout_for(None)
        .panes()
        .iter()
        .any(|pane| pane.tabs.contains(&Page::Terminal { id: terminal }))));
    // Back on the page the card says it ran and offers the run.
    window.run(baboon_app::Act::ShowAll);
    window.picture("routines");
    window.run(baboon_app::Act::Routines(RoutinesAct::Menu(id)));
    let titles = window.read(|shell| shell.menu.as_ref().map(|menu| menu.items.len()));
    assert_eq!(titles, Some(7));
    window.run(baboon_app::Act::DismissMenu);
    window.run(baboon_app::Act::CloseTerminal(terminal.to_string()));

    // A copy, then both gone.
    window.run(baboon_app::Act::Routines(RoutinesAct::Duplicate(id)));
    window.until("the copy", |shell| shell.routines.rows.len() == 2);
    let copy = window.read(move |shell| shell.routines.rows.iter().find(|row| row.routine.id != id).unwrap().routine.clone());
    assert!(copy.name.starts_with("Morning sweep") && copy.last_run_at.is_none());
    // A click on its notification — a reminder, say — shows the page on Routines with its
    // card marked: the copy has never run, so there is no run to show.
    window.run(baboon_app::Act::SetKind(baboon_core::pods_page::PodKind::Work));
    notes.clicked.borrow_mut().push(baboon_app::notify::Click { id: baboon_app::notify::routine_id(copy.id), run_now: false });
    window.run(baboon_app::Act::Tick);
    assert!(window
        .read(move |shell| shell.snapshot.kind == baboon_core::pods_page::PodKind::Routines && shell.routines.highlight == Some(copy.id)));
    window.picture("routines-marked");
    window.run(baboon_app::Act::Routines(RoutinesAct::Delete(copy.id)));
    window.run(baboon_app::Act::Routines(RoutinesAct::Delete(id)));
    window.until("none left", |shell| shell.routines.rows.is_empty());
    let _ = std::fs::remove_dir_all(&base);
}

/// The Review Skills sheet: what was found on this Mac, what the Review menu offers, and the
/// first message of each, written to the settings as it is typed.
#[test]
fn review_skills_are_chosen_from_what_was_found_and_their_first_message_is_edited() {
    use baboon_app::review_skills::SkillsAct;
    use baboon_core::process::Provider;
    use baboon_core::reviews::ReviewerAction;
    let (api, base) = live_project("review-skills");
    // Two skills of the user's own, in a home that is this test's.
    for (name, about) in [("sweep", "Sweep the repository for loose ends"), ("deep-review", "Review a pull request in depth")] {
        let skill = base.join("home/.claude/skills").join(name);
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), format!("---\nname: {name}\ndescription: {about}\n---\nDo it.\n")).unwrap();
    }
    let places = baboon_core::skills::Places::at(base.join("home"));
    let mut window = Driven::open_live(1400.0, 900.0, api);
    window.update(move |shell, _| shell.routines.places = places);
    let skills = |act: SkillsAct| baboon_app::Act::Skills(act);
    window.run(skills(SkillsAct::Open));
    window.until("the skills found", |shell| shell.skills_sheet.as_ref().is_some_and(|sheet| sheet.found.is_some()));
    let found = window.update(|shell, cx| {
        let sheet = shell.skills_sheet.as_ref().unwrap();
        sheet.listed(cx).iter().map(|skill| (skill.id.clone(), skill.name.clone())).collect::<Vec<_>>()
    });
    assert_eq!(found.iter().map(|(_, name)| name.as_str()).collect::<Vec<_>>(), ["deep-review", "sweep"], "{found:?}");
    assert!(window.read(|shell| shell.skills_sheet.as_ref().unwrap().chosen.is_empty()));
    // The filter narrows the list; another agent has none, and the sheet says where it looked.
    window.update(|shell, cx| shell.skills_sheet.as_ref().unwrap().filter.clone().update(cx, |input, cx| input.set_text("depth", cx)));
    assert_eq!(window.update(|shell, cx| shell.skills_sheet.as_ref().unwrap().listed(cx).len()), 1);
    window.update(|shell, cx| shell.skills_sheet.as_ref().unwrap().filter.clone().update(cx, |input, cx| input.set_text("", cx)));
    window.run(skills(SkillsAct::Provider(Provider::Codex)));
    assert_eq!(window.update(|shell, cx| shell.skills_sheet.as_ref().unwrap().listed(cx).len()), 0);
    window.run(skills(SkillsAct::Provider(Provider::ClaudeCode)));
    // One is switched on, and a prompt of the user's own is added.
    let deep = found[0].0.clone();
    window.run(skills(SkillsAct::Choose { id: deep.clone(), on: true }));
    window.until("the skill chosen", |shell| shell.skills_sheet.as_ref().unwrap().chosen.len() == 1);
    window.run(skills(SkillsAct::AddCustom(Provider::Codex)));
    window.until("the custom prompt", |shell| shell.skills_sheet.as_ref().unwrap().chosen.len() == 2);
    let custom = window.read(|shell| {
        let row = &shell.skills_sheet.as_ref().unwrap().chosen[1];
        assert!(row.skill.is_custom() && row.name.is_some() && row.skill.provider == Provider::Codex);
        row.skill.id.clone()
    });
    // What is typed is the setting: the first message and the name.
    window.update(|shell, cx| {
        let row = &shell.skills_sheet.as_ref().unwrap().chosen[1];
        let (name, template) = (row.name.clone().unwrap(), row.template.clone());
        template.update(cx, |input, cx| input.set_text("Look for races in {url}", cx));
        name.update(cx, |input, cx| input.set_text("Races", cx));
    });
    window.update(|shell, cx| {
        let row = &shell.skills_sheet.as_ref().unwrap().chosen[1];
        let (name, template) = (row.name.clone().unwrap(), row.template.clone());
        template.update(cx, |_, cx| cx.emit(baboon_app::input::InputEvent::Changed("Look for races in {url}".into())));
        name.update(cx, |_, cx| cx.emit(baboon_app::input::InputEvent::Changed("Races".into())));
    });
    window.run(skills(SkillsAct::Reviewer(ReviewerAction::Add)));
    window.run(skills(SkillsAct::Notify));
    window.until("the settings kept", |shell| {
        let sheet = shell.skills_sheet.as_ref().unwrap();
        sheet.reviewer == ReviewerAction::Add && sheet.chosen[1].skill.name == "Races"
    });
    window.picture("review-skills");
    let notify = window.read(|shell| shell.skills_sheet.as_ref().unwrap().notify);
    // The sheet closed and opened again shows what the settings hold.
    window.run(skills(SkillsAct::Done));
    assert!(window.read(|shell| shell.skills_sheet.is_none()));
    window.run(skills(SkillsAct::Open));
    window.until("the sheet again", |shell| {
        shell.skills_sheet.as_ref().is_some_and(|sheet| sheet.found.is_some() && sheet.chosen.len() == 2)
    });
    let kept = window.read(|shell| {
        let sheet = shell.skills_sheet.as_ref().unwrap();
        (
            sheet
                .chosen
                .iter()
                .map(|row| (row.skill.id.clone(), row.skill.name.clone(), row.skill.prompt_template.clone()))
                .collect::<Vec<_>>(),
            sheet.reviewer,
            sheet.notify,
            sheet.is_chosen(&deep),
        )
    });
    assert_eq!(kept.0[1], (custom.clone(), "Races".to_string(), "Look for races in {url}".to_string()));
    assert_eq!((kept.0[0].0.as_str(), kept.1, kept.2, kept.3), (deep.as_str(), ReviewerAction::Add, notify, true));
    // Taken out of the menu, a found skill is still found; a custom prompt is gone.
    window.run(skills(SkillsAct::Choose { id: deep.clone(), on: false }));
    window.run(skills(SkillsAct::Choose { id: custom, on: false }));
    window.until("nothing chosen", |shell| shell.skills_sheet.as_ref().unwrap().chosen.is_empty());
    assert_eq!(window.update(|shell, cx| shell.skills_sheet.as_ref().unwrap().listed(cx).len()), 2);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn the_reviews_pane_keeps_who_is_watched_the_standing_instructions_and_ends_a_loop() {
    use baboon_app::review_pane::{Flag, ReviewPaneAct};
    use baboon_app::settings::SettingsAct;
    use baboon_core::settings_catalog::Tab;
    let (mut api, base) = live_project("reviews-pane");
    // One loop at work and one finished, as a review left them.
    api.engine.update_review_settings(|settings| {
        let mut going = baboon_core::review_settings::Loop::new("acme/api", 12, baboon_core::process::Provider::ClaudeCode);
        going.runs = 2;
        let mut done = baboon_core::review_settings::Loop::new("acme/web", 7, baboon_core::process::Provider::Codex);
        done.status = baboon_core::review_settings::LoopStatus::Approved;
        done.runs = 1;
        settings.loops = vec![done, going];
    });
    let mut window = Driven::open_live(1300.0, 1500.0, api);
    window.run(baboon_app::Act::Settings(SettingsAct::Open(Some(Tab::Reviews))));
    window.until("the pane's fields", |shell| shell.settings.review.person.is_some() && shell.settings.review.fields.len() == 1);
    let kept = || -> serde_json::Value {
        let state: serde_json::Value =
            std::fs::read(base.join("home/state.json")).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        state["settings"]["review"].clone()
    };

    // Who is watched: a switch, a name typed and Return, a team through the Add button.
    window.run(baboon_app::Act::ReviewPane(ReviewPaneAct::Toggle(Flag::Unassigned)));
    let person = window.read(|shell| shell.settings.review.person.clone().unwrap());
    window.update(|_, cx| person.update(cx, |input, cx| input.set_text("kim", cx)));
    window.run(baboon_app::Act::ReviewPane(ReviewPaneAct::Watch { team: false, name: None }));
    window.run(baboon_app::Act::ReviewPane(ReviewPaneAct::Watch { team: false, name: Some("KIM".into()) }));
    window.run(baboon_app::Act::ReviewPane(ReviewPaneAct::Watch { team: true, name: Some(" acme/platform ".into()) }));
    window.until("the watch to be kept", |_| kept()["watch"]["teams"] == json!(["acme/platform"]));
    assert_eq!(kept()["watch"], json!({ "me": true, "people": ["kim"], "teams": ["acme/platform"], "unassigned": true }));
    assert_eq!(window.update(|_, cx| person.read(cx).text().to_string()), "", "the field is emptied for the next name");

    // A standing instruction: added, named and written in its fields, on by default.
    window.run(baboon_app::Act::ReviewPane(ReviewPaneAct::AddInstruction));
    window.until("the new instruction's fields", |shell| shell.settings.review.fields.len() == 2);
    let added = window.read(|shell| shell.review_settings().add_ons[1].id.clone());
    let (title, text) = window.read(|shell| shell.settings.review.fields[&added].clone());
    // Typing is what changes it: the keys go through the fields.
    window.update(|_, cx| title.update(cx, |input, cx| input.set_text("", cx)));
    let handle = window.update(|_, cx| gpui::Focusable::focus_handle(title.read(cx), cx));
    window.focus(&handle);
    window.type_text("Be brief");
    // What the agent is told is a field of several lines: Return starts a new one.
    window.update(|_, cx| text.update(cx, |area, cx| area.set_text("", cx)));
    let handle = window.update(|_, cx| gpui::Focusable::focus_handle(text.read(cx), cx));
    window.focus(&handle);
    window.type_text("Keep the review under ten lines.");
    window.keys("enter");
    window.type_text("No praise.");
    assert_eq!(window.update(|_, cx| text.read(cx).text().to_string()), "Keep the review under ten lines.\nNo praise.");
    window.keys("backspace backspace backspace backspace backspace backspace backspace backspace backspace backspace backspace");
    window.run(baboon_app::Act::ReviewPane(ReviewPaneAct::InstructionDefault(added.clone())));
    window.until("the instruction to be kept", |_| {
        let one = kept()["addOns"][1].clone();
        one["title"] == json!("Be brief") && one["text"] == json!("Keep the review under ten lines.") && one["onByDefault"] == json!(true)
    });
    window.picture("settings-reviews");

    // "Post the verdict" can go and come back, first.
    let verdict = baboon_core::review_settings::AddOn::verdict().id;
    window.run(baboon_app::Act::ReviewPane(ReviewPaneAct::RemoveInstruction(verdict.clone())));
    window.until("the verdict to go", |shell| shell.settings.review.fields.len() == 1);
    window.run(baboon_app::Act::ReviewPane(ReviewPaneAct::RestoreVerdict));
    window.until("the verdict back", |_| kept()["addOns"][0]["id"] == json!(verdict));

    // A loop at work is stopped, never forgotten; a finished one is forgotten.
    window.run(baboon_app::Act::ReviewPane(ReviewPaneAct::ForgetLoop("acme/api#12".into())));
    window.run(baboon_app::Act::ReviewPane(ReviewPaneAct::ForgetLoop("acme/web#7".into())));
    window.until("the finished loop to go", |_| kept()["loops"].as_array().map(Vec::len) == Some(1));
    window.run(baboon_app::Act::ReviewPane(ReviewPaneAct::StopLoop("acme/api#12".into())));
    window.until("the loop to stop", |_| kept()["loops"][0]["status"] == json!("stopped"));
    assert_eq!(kept()["loops"][0]["note"], json!("Stopped by you"));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn the_tickets_pane_keeps_a_key_only_once_its_service_has_said_whose_it_is() {
    use baboon_app::settings::SettingsAct;
    use baboon_app::tickets_pane::{Check, TicketsAct, Tracker};
    use baboon_core::http::standin::StandIn;
    use baboon_core::settings_catalog::Tab;
    use baboon_core::tickets::JiraAuth;
    // Stand-ins for both services, on this machine: no account, no network, no keychain.
    let linear = StandIn::serve(|asked| {
        if asked.header("authorization") == Some("lin_new") {
            (200, "application/json", r#"{"data":{"viewer":{"id":"u-1","name":"Someone","email":"someone@example.com"}}}"#.into())
        } else {
            (401, "application/json", r#"{"errors":[{"message":"Authentication required"}]}"#.into())
        }
    });
    let site = StandIn::serve(|asked| match (asked.path(), asked.header("authorization")) {
        ("/rest/api/2/myself", Some("Bearer pat2")) => (200, "application/json", r#"{"displayName":"Some One"}"#.into()),
        _ => (401, "application/json", r#"{"errorMessages":["no"]}"#.into()),
    });
    let (mut api, base) = live_project("tickets-pane");
    api.linear_endpoint = linear.url.clone();
    let mut window = Driven::open_live(1300.0, 1100.0, api);
    window.run(baboon_app::Act::Settings(SettingsAct::Open(Some(Tab::Tickets))));
    window.until("the pane's fields", |shell| shell.settings.tickets.jira_token.is_some());
    assert_eq!(window.read(|shell| (shell.settings.tickets.linear.clone(), shell.settings.tickets.status.linear)), (Check::Unknown, false));
    let (key, jira_site, token) = window.read(|shell| {
        let pane = &shell.settings.tickets;
        (pane.linear_key.clone().unwrap(), pane.jira_site.clone().unwrap(), pane.jira_token.clone().unwrap())
    });

    // A key Linear refuses is not kept, and says why; one it knows is, and leaves the field.
    window.update(|_, cx| key.update(cx, |input, cx| input.set_text("lin_wrong", cx)));
    window.run(baboon_app::Act::Tickets(TicketsAct::Save(Tracker::Linear)));
    window.until("the refusal", |shell| matches!(shell.settings.tickets.linear, Check::Failed(_)));
    assert!(window
        .read(|shell| !shell.settings.tickets.status.linear && shell.settings.tickets.linear_note.as_ref().is_some_and(|note| note.1)));
    window.update(|_, cx| key.update(cx, |input, cx| input.set_text("lin_new", cx)));
    window.run(baboon_app::Act::Tickets(TicketsAct::Save(Tracker::Linear)));
    window.until("the key to be kept", |shell| shell.settings.tickets.linear == Check::Connected("Someone".into()));
    assert!(window.read(|shell| shell.settings.tickets.status.linear));
    assert_eq!(window.update(|_, cx| key.read(cx).text().to_string()), "", "the key is in the keychain now, not on screen");

    // Jira on a server of its own: the site, a personal access token, no email.
    let address = site.url.clone();
    window.update(|_, cx| {
        jira_site.update(cx, |input, cx| input.set_text(&format!("{address}/browse/OPS-7"), cx));
        token.update(cx, |input, cx| input.set_text("pat2", cx));
    });
    window.run(baboon_app::Act::Tickets(TicketsAct::Mode(JiraAuth::Server)));
    window.run(baboon_app::Act::Tickets(TicketsAct::Save(Tracker::Jira)));
    window.until("the site to be kept", |shell| shell.settings.tickets.jira == Check::Connected("Some One".into()));
    assert_eq!(window.update(|_, cx| jira_site.read(cx).text().to_string()), site.url, "as normalised: an issue's path cut off");
    let kept = window.state_file(&base);
    assert_eq!(kept["settings"]["jira"], json!({ "baseURL": site.url, "auth": "server", "email": "" }));
    assert!(
        !String::from_utf8_lossy(&std::fs::read(base.join("home/state.json")).unwrap()).contains("pat2"),
        "a credential is never in the state file"
    );
    window.picture("settings-tickets");

    // Settings → GitHub: no token is said in red; one pasted is kept and named, then removed.
    use baboon_app::github_pane::GitHubPaneAct;
    window.run(baboon_app::Act::Settings(SettingsAct::Show(Tab::GitHub)));
    window.until("the look for a token", |shell| shell.settings.github.source == "none" && !shell.settings.github.checking);
    assert_eq!(window.read(|shell| shell.settings.github.problem.clone()).as_deref(), Some("No token was found."));
    let pasted = window.read(|shell| shell.settings.github.token.clone().unwrap());
    window.update(|_, cx| pasted.update(cx, |input, cx| input.set_text("ghp_pasted", cx)));
    window.run(baboon_app::Act::GitHubPane(GitHubPaneAct::SaveToken));
    window.until("the token to be kept", |shell| shell.settings.github.source == "token from Settings (keychain)");
    assert_eq!(
        window.read(|shell| (shell.settings.github.problem.clone(), shell.settings.github.message.clone())),
        (None, Some("Token saved to the keychain.".into()))
    );
    assert_eq!(window.update(|_, cx| pasted.read(cx).text().to_string()), "");
    window.picture("settings-github");
    window.run(baboon_app::Act::GitHubPane(GitHubPaneAct::RemoveToken));
    window.until("the token to go", |shell| {
        shell.settings.github.source == "none" && shell.settings.github.message.as_deref() == Some("Token removed.")
    });
    window.run(baboon_app::Act::Settings(SettingsAct::Show(Tab::Tickets)));

    // Disconnecting forgets the credential; the Jira site stays for the next token.
    window.run(baboon_app::Act::Tickets(TicketsAct::Disconnect(Tracker::Linear)));
    window.run(baboon_app::Act::Tickets(TicketsAct::Disconnect(Tracker::Jira)));
    window.until("both to be gone", |shell| !shell.settings.tickets.status.linear && !shell.settings.tickets.status.jira);
    assert_eq!(window.read(|shell| shell.settings.tickets.status.jira_config.base_url.clone()), site.url);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_terminal_is_asked_for_once_and_then_opened_in_the_one_chosen() {
    use baboon_app::sheets::Sheet;
    use baboon_app::terminal_chooser::TerminalAct;
    use baboon_core::terminals::TerminalApp;
    // Terminals made up: nothing installed here is looked for, and nothing is opened (the
    // API under test drives no windows).
    let app = |bundle_id: &str, name: &str| TerminalApp {
        bundle_id: bundle_id.into(),
        name: name.into(),
        path: format!("/Applications/{name}.app"),
        opens_as_tabs: false,
    };
    let (mut api, base) = live_project("terminal-chooser");
    api.terminals = Some(vec![app("com.example.swift-term", "SwiftTerm"), app("com.example.plain", "Plain Terminal")]);
    let mut window = Driven::open_live(1300.0, 900.0, api);
    let root = window.read(|shell| shell.snapshot.selected().unwrap().root_path.clone());

    // No default yet: the sheet asks which, the first one picked, kept from now on.
    window.run(baboon_app::Act::OpenInTerminal(vec![root.clone()]));
    window.until("the chooser", |shell| matches!(shell.sheet, Some(Sheet::Terminal(_))));
    let asked = window.read(|shell| match &shell.sheet {
        Some(Sheet::Terminal(chooser)) => (chooser.apps.len(), chooser.selected, chooser.make_default, chooser.default.clone()),
        _ => unreachable!(),
    });
    assert_eq!(asked, (2, Some(0), true, None));
    window.run(baboon_app::Act::Terminal(TerminalAct::Pick(1)));
    window.picture("terminal-chooser");
    window.run(baboon_app::Act::Terminal(TerminalAct::Open));
    window.until("the default to be kept", |shell| {
        shell.sheet.is_none() && shell.terminals.as_ref().is_some_and(|choices| choices.default.as_deref() == Some("com.example.plain"))
    });
    window.until("the state file", |_| {
        std::fs::read(base.join("home/state.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .is_some_and(|state| state["settings"]["terminalBundleID"] == "com.example.plain")
    });

    // From now on a folder opens with no question, and the bar's menu marks the default.
    window.run(baboon_app::Act::OpenInTerminal(vec![root.clone()]));
    window.settle();
    assert!(window.read(|shell| shell.sheet.is_none()));
    let titles = window.read(|shell| {
        baboon_app::terminal_chooser::menu(shell, "/work")
            .iter()
            .map(|item| item.title().to_string())
            .filter(|title| !title.is_empty())
            .collect::<Vec<_>>()
    });
    assert_eq!(titles, ["Open in SwiftTerm", "Open in Plain Terminal (default)", "Choose Default Terminal…", "Reveal Root in Finder"]);

    // Choosing again shows the sheet with the default picked and named.
    window.run(baboon_app::Act::Terminal(TerminalAct::Choose(vec![root.clone(), format!("{root}/other")])));
    window.until("the chooser again", |shell| matches!(&shell.sheet, Some(Sheet::Terminal(chooser)) if chooser.selected == Some(1)));
    window.run(baboon_app::Act::Sheet(baboon_app::sheets::SheetAct::Dismiss));
    assert!(window.read(|shell| shell.sheet.is_none()));
    let _ = std::fs::remove_dir_all(&base);
}

/// The Commits pane names who writes a message and keeps what they are asked for; the Agents
/// pane says how each agent is told about the command.
#[test]
fn settings_keep_the_commit_instruction_and_say_how_to_hook_the_command_up() {
    use baboon_app::settings::SettingsAct;
    use baboon_app::setup_panes::{snippets, SetupAct};
    use baboon_core::commit_message::{standard_instruction, Agents, Tool};
    use baboon_core::settings_catalog::Tab;
    let (api, base) = live_project("setup-panes");
    let mut window = Driven::open_live(1400.0, 900.0, api);
    // With no agent on this Mac the pane says so and offers nothing to edit.
    window.run(baboon_app::Act::Settings(SettingsAct::Open(Some(Tab::Commits))));
    window.until("the settings to be read", |shell| !shell.settings.data_folder.is_empty() && shell.settings.setup.prompt.is_some());
    window.picture("settings-commits-none");
    // Two are made up as installed (never run): the first is asked unless another is chosen.
    let agents = Agents::at(vec![(Tool::Codex, base.join("codex")), (Tool::ClaudeCode, base.join("claude"))]);
    window.update(move |shell, cx| {
        shell.commit_agents = Some(std::sync::Arc::new(agents));
        cx.notify();
    });
    window.run(baboon_app::Act::Settings(SettingsAct::Set { path: vec!["commitMessageTool".into()], value: json!("claudeCode") }));
    // The shipped instruction is put in the field to be changed, then changed.
    window.run(baboon_app::Act::Setup(SetupAct::Shipped));
    assert!(window.read(|shell| shell.settings.setup.shipped_open));
    window.run(baboon_app::Act::Setup(SetupAct::StartFromDefault));
    let shipped = standard_instruction(&[]);
    assert_eq!(window.update(|shell, cx| shell.settings.setup.prompt.as_ref().unwrap().read(cx).text().to_string()), shipped);
    window
        .until("the instruction kept", |shell| shell.settings.values["commitMessagePrompt"].as_str().is_some_and(|text| !text.is_empty()));
    window.update(|shell, cx| {
        let area = shell.settings.setup.prompt.clone().unwrap();
        area.update(cx, |area, cx| {
            area.set_text("Write it in one line.", cx);
            cx.emit(baboon_app::input::InputEvent::Changed("Write it in one line.".into()));
        });
    });
    window.settle();
    window.picture("settings-commits");
    window.until("the instruction written", |shell| shell.settings.values["commitMessagePrompt"] == json!("Write it in one line."));
    window.settle();
    // The Changes page's button follows the choice: the agent named is the one chosen here.
    window.until("the window to know the choice", |shell| {
        shell.snapshot.commit.tool == Some(Tool::ClaudeCode) && shell.snapshot.commit.offered
    });
    let settings = window.state_file(&base)["settings"].clone();
    assert_eq!(
        (settings["commitMessagePrompt"].clone(), settings["commitMessageTool"].clone()),
        (json!("Write it in one line."), json!("claudeCode"))
    );
    // Restored, the field is empty and the app's own instruction is what is asked.
    window.run(baboon_app::Act::Setup(SetupAct::RestorePrompt));
    assert_eq!(window.update(|shell, cx| shell.settings.setup.prompt.as_ref().unwrap().read(cx).text().to_string()), "");
    assert_eq!(window.state_file(&base)["settings"]["commitMessagePrompt"], json!(""));

    // Two changes, and an answer to the first that comes after the second was made: the second
    // stays as it was written.
    let engine = window.engine.clone().unwrap();
    let held = engine.lock().unwrap();
    window.run(baboon_app::Act::Settings(SettingsAct::Set { path: vec!["commitMessageTool".into()], value: json!("codex") }));
    window.run(baboon_app::Act::Setup(SetupAct::StartFromDefault));
    drop(held);
    window.drain();
    let shown = |shell: &Shell| (shell.settings.values["commitMessagePrompt"].clone(), shell.settings.values["commitMessageTool"].clone());
    window.until("both kept", |shell| shown(shell) == (json!(standard_instruction(&[])), json!("codex")));

    // The Agents pane: five ways in, each naming the command beside this app.
    window.run(baboon_app::Act::Settings(SettingsAct::Show(Tab::Agents)));
    let command = window.read(|shell| shell.settings.setup.command.clone());
    assert!(command.ends_with("/baboon"), "{command}");
    let lines = snippets(&command);
    assert_eq!(lines.len(), 5);
    assert_eq!(lines[0].1, format!("claude mcp add -s user baboon-sh -- \"{command}\" mcp"));
    assert!(lines[2].1.starts_with("[mcp_servers.baboon-sh]\ncommand = ") && lines[4].1.starts_with("alias baboon="));
    window.run(baboon_app::Act::Setup(SetupAct::Copy("Codex CLI".into())));
    assert_eq!(window.read(|shell| shell.settings.setup.copied.clone()).as_deref(), Some("Codex CLI"));
    window.picture("settings-agents");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_repository_head_offers_its_strip_reads_itself_again_and_a_removed_worktree_closes_its_tab() {
    let (api, base) = live_project("strip");
    let main = base.join("proj/api").to_string_lossy().into_owned();
    let side = base.join("proj/api.worktrees/api.side");
    git(&base.join("proj/api"), &["worktree", "add", "-q", "-b", "side", side.to_str().unwrap()]);
    let side = side.to_string_lossy().into_owned();
    let old = base.join("proj/api.worktrees/api.old");
    git(&base.join("proj/api"), &["worktree", "add", "-q", "-b", "old", old.to_str().unwrap()]);
    let old = old.to_string_lossy().into_owned();
    let mut window = Driven::open_live(1400.0, 880.0, api);
    window.run(baboon_app::Act::Refresh);
    let at = side.clone();
    window.until("the new worktrees", move |shell| shell.snapshot.worktrees.contains_key(&at) && shell.snapshot.statuses.contains_key(&at));

    // The head's "+" (and its right-click) is the worktree strip.
    window.run(baboon_app::Act::OpenWorktree { path: main.clone() });
    window.run(baboon_app::Act::WorktreeMenu(main.clone()));
    let titles = window.read(|shell| {
        shell.menu.as_ref().map(|menu| menu.items.iter().map(|item| item.title().to_string()).collect::<Vec<_>>()).unwrap_or_default()
    });
    assert!(titles.iter().any(|title| title.ends_with("Session Here")), "{titles:?}");
    for wanted in ["New Terminal Here", "Open in Cursor", "Reveal in Finder", "Changes", "Commit Graph", "Copy Path"] {
        assert!(titles.iter().any(|title| title == wanted), "{wanted} in {titles:?}");
    }
    window.picture("worktree-strip-menu");
    window.run(baboon_app::Act::DismissMenu);

    // Its re-read: a file written since shows in the worktree's status.
    window.run(baboon_app::Act::OpenWorktree { path: side.clone() });
    std::fs::write(std::path::Path::new(&side).join("new.txt"), "new\n").unwrap();
    window.run(baboon_app::Act::RefreshWorktree(side.clone()));
    let at = side.clone();
    window.until("the status read again", move |shell| shell.snapshot.statuses.get(&at).is_some_and(|status| status.changed_files == 1));

    // A worktree removed outside: its tab goes at the next Refresh.
    window.run(baboon_app::Act::OpenWorktree { path: old.clone() });
    let tab = baboon_core::panes::Target::Worktree { path: old.clone() };
    let open = tab.clone();
    assert!(window.read(move |shell| shell.selection.open.contains(&open)));
    git(&base.join("proj/api"), &["worktree", "remove", "--force", &old]);
    window.run(baboon_app::Act::Refresh);
    let gone = tab.clone();
    window.until("the tab closed", move |shell| !shell.selection.open.contains(&gone));
    let main_tab = baboon_core::panes::Target::Worktree { path: main.clone() };
    assert!(window.read(move |shell| shell.selection.open.contains(&main_tab)), "the other tab stays");
    let _ = std::fs::remove_dir_all(&base);
}

/// In a pod of two repositories a tab says which one its page belongs to, and two files of one
/// name say their folders.
#[test]
fn tabs_in_a_pod_of_two_say_their_repository() {
    let (mut api, base) = live_project("tab-detail");
    api.call_tool("create_pod", json!({ "name": "both", "repos": ["api", "web"] }).as_object().unwrap()).unwrap();
    let project = Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap();
    let mut window = Driven::open_live(1400.0, 700.0, api);
    window.until("the pod", move |shell| shell.pod(project, "both").is_some_and(|pod| pod.members.len() == 2));
    window.run(baboon_app::Act::OpenPod { project, slug: "both".into() });
    let paths =
        window.read(move |shell| shell.pod(project, "both").unwrap().members.iter().map(|m| m.worktree.path.clone()).collect::<Vec<_>>());
    for path in &paths {
        window.run(baboon_app::Act::Open { page: baboon_core::panes::Page::File { path: format!("{path}/README.md") }, beside: false });
        window.run(baboon_app::Act::Open { page: baboon_core::panes::Page::Changes { path: path.clone() }, beside: false });
    }
    window.settle();
    window.picture("pane-tabs-repository-detail");
    let _ = std::fs::remove_dir_all(&base);
}

/// A deploy on its way on the Git Ops page keeps one frame a second going, so its chip's clock
/// counts; with nothing deploying, or another page in front, nothing ticks for it.
#[test]
fn a_deploy_on_its_way_ticks_its_clock_every_second() {
    use baboon_core::deployments::{Env, EnvDeploy, Health, RepoDeployState, Target};
    // A window with no engine behind it: nothing reads the board over what the test puts there.
    let mut window = Driven::open(1200.0, 700.0, with_repositories(badged("cursor-dark")), |_| {});
    let state = |status: Health| {
        let mut int = EnvDeploy::new("api", Env::Int, "Deploy", 1);
        int.latest_status = status;
        int.latest_run_at = Some(baboon_core::time::now_seconds() - 42.0);
        RepoDeployState {
            slug: "acme/api".into(),
            default_branch: "main".into(),
            repo_url: "https://github.invalid/acme/api".into(),
            commits: Vec::new(),
            targets: vec![Target { app: "api".into(), int: Some(int), prod: None, int_ahead_of_prod: None }],
            notices: Vec::new(),
            fetched_at: baboon_core::time::now_seconds(),
        }
    };
    let set = move |window: &mut Driven, status: Health| {
        let state = state(status);
        window.update(move |shell, _| {
            shell.gitops.board.repos = vec![("api".into(), "acme/api".into())];
            shell.gitops.board.states.insert("acme/api".into(), state);
        });
    };
    // The page's own read of the board lands first; the deploy is put in after it.
    window.run(baboon_app::Act::ShowMainView(MainView::GitOps));
    window.settle();
    set(&mut window, Health::InProgress);
    assert_eq!(window.read(|shell| shell.motion_fps()), Some(baboon_app::motion::CLOCK_FPS));
    window.run(baboon_app::Act::ShowMainView(MainView::Pods));
    assert_eq!(window.read(|shell| shell.motion_fps()), None, "another page in front");
    window.run(baboon_app::Act::ShowMainView(MainView::GitOps));
    window.settle();
    set(&mut window, Health::InProgress);
    assert_eq!(window.read(|shell| shell.motion_fps()), Some(baboon_app::motion::CLOCK_FPS), "back on the page");
    set(&mut window, Health::Success);
    assert_eq!(window.read(|shell| shell.motion_fps()), None, "nothing deploying");
}

/// A file from the Finder held over a hosted terminal outlines it in the link colour; let go,
/// its path is typed where the cursor is.
#[test]
fn a_file_held_over_a_terminal_outlines_it() {
    let snapshot = busy("cursor-dark");
    let target = pod_target(&snapshot);
    let folder = std::env::temp_dir().join(format!("baboon-app-terminal-drop-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("notes for later.md");
    std::fs::write(&file, "x").unwrap();
    // A bare shell, never the user's own.
    let terminal = std::sync::Arc::new(baboon_core::hosted::Terminal::new(folder.to_str().unwrap(), None, "sh", None, None));
    let env = [("PATH", "/usr/bin:/bin"), ("TERM", "xterm-256color"), ("PS1", "ready> "), ("HOME", folder.to_str().unwrap())];
    terminal.start_with("/bin/sh", &[], env.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect()).unwrap();
    let page = Page::Terminal { id: Uuid::parse_str(&terminal.id).unwrap() };
    let mut window = Driven::open(1100.0, 700.0, snapshot, move |shell| {
        shell.selection.activate_workbench(&target);
        shell.selection.change_layout(None, |layout| layout.display(&page, false, false));
    });
    let hosted = vec![terminal.clone()];
    window.update(|shell, cx| {
        baboon_app::terminal::reconcile(&mut shell.screens, &hosted, 10_000, cx);
        cx.notify();
    });
    // The screen's text with its soft wraps joined: a long path runs past the edge.
    let text =
        |window: &mut Driven| window.update(|shell, cx| shell.screens.values().next().unwrap().read(cx).frame().text()).replace('\n', "");
    let wait = |window: &mut Driven, wanted: &str| {
        let started = std::time::Instant::now();
        while !text(window).contains(wanted) {
            assert!(started.elapsed() < std::time::Duration::from_secs(10), "waited for {wanted:?}:\n{}", text(window));
            window.pass(std::time::Duration::from_millis(50));
        }
    };
    wait(&mut window, "ready>");
    let position = gpui::point(px(800.0), px(450.0));
    let send = |window: &mut Driven, event: gpui::FileDropEvent| {
        window
            .cx
            .update_window(window.window.into(), |_, w, cx| {
                w.dispatch_event(gpui::PlatformInput::FileDrop(event), cx);
            })
            .unwrap();
        window.settle();
    };
    send(&mut window, gpui::FileDropEvent::Entered { position, paths: gpui::ExternalPaths(vec![file.clone()].into()) });
    send(&mut window, gpui::FileDropEvent::Pending { position });
    window.picture("terminal-drop-over");
    // The pane's own drop target is for the app's pages: a file from outside is not its.
    assert_eq!(window.read(|shell| shell.pane_drop), None, "the pane does not take a file dragged in from outside");
    let panes = |window: &mut Driven| {
        window.read(|shell| shell.selection.layout_for(None).panes().iter().map(|pane| pane.tabs.clone()).collect::<Vec<_>>())
    };
    let before = panes(&mut window);
    // Let go: the path is typed where the cursor is, quoted for the shell, and nothing is run.
    send(&mut window, gpui::FileDropEvent::Submit { position });
    wait(&mut window, "notes for later.md'");
    assert_eq!(panes(&mut window), before, "and the drop changes no pane");
    assert!(text(&mut window).contains(&format!("'{}'", file.display())), "the path is quoted: {}", text(&mut window));
    window.picture("terminal-drop-taken");
    terminal.terminate();
    let _ = std::fs::remove_dir_all(&folder);
}

/// The menu bar's item follows its setting at once: taken out when it is turned off, put back
/// when it is turned on, with the setting written either way.
#[test]
fn the_menu_bar_item_comes_and_goes_with_its_setting() {
    use baboon_app::settings::SettingsAct;
    let (api, base) = live_project("status-item");
    let mut window = Driven::open_live(1000.0, 700.0, api);
    let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let heard = asked.clone();
    window.update(move |shell, _| {
        shell.status_item = Some(std::rc::Rc::new(move |on, shell: gpui::Entity<Shell>, cx: &mut gpui::App| {
            heard.borrow_mut().push(on);
            shell.update(cx, |shell, _| shell.menu_bar.installed = on);
        }))
    });
    let set = |window: &mut Driven, on: bool| {
        window.run(baboon_app::Act::Settings(SettingsAct::Set { path: vec!["showInMenuBar".into()], value: json!(on) }));
    };
    let kept = |shell: &Shell| shell.settings.values.get("showInMenuBar").and_then(|value| value.as_bool());
    set(&mut window, false);
    window.until("the item out", |shell| !shell.menu_bar.installed && kept(shell) == Some(false));
    set(&mut window, true);
    window.until("the item back", |shell| shell.menu_bar.installed && kept(shell) == Some(true));
    assert_eq!(*asked.borrow(), [false, true]);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn launch_at_login_is_kept_only_once_the_system_has_the_login_item() {
    use baboon_app::settings::SettingsAct;
    let (api, base) = live_project("login");
    let mut window = Driven::open_live(1000.0, 700.0, api);
    // A stand-in for the system's service manager: it refuses once, then registers.
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let heard = asked.clone();
    window.update(move |shell, _| {
        shell.login_item = Some(std::sync::Arc::new(move |enabled| {
            let mut asked = heard.lock().unwrap();
            asked.push(enabled);
            if asked.len() == 1 {
                Err("Operation not permitted".into())
            } else {
                Ok(())
            }
        }))
    });
    let set = |window: &mut Driven, on: bool| {
        window.run(baboon_app::Act::Settings(SettingsAct::Set { path: vec!["launchAtLogin".into()], value: json!(on) }));
    };
    let kept = |shell: &Shell| shell.settings.values.get("launchAtLogin").and_then(|value| value.as_bool());

    set(&mut window, true);
    window.until("the refusal", |shell| matches!(&shell.sheet, Some(baboon_app::sheets::Sheet::Question(question)) if question.title == "Could not update login item: Operation not permitted"));
    assert_eq!(window.read(kept), None, "a login item the system refused is not recorded as on");
    window.run(baboon_app::Act::Sheet(baboon_app::sheets::SheetAct::Dismiss));

    set(&mut window, true);
    window.until("the setting", |shell| kept(shell) == Some(true));
    assert_eq!(*asked.lock().unwrap(), [true, true]);
    window.until("the state file", |_| {
        std::fs::read(base.join("home/state.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .is_some_and(|state| state["settings"]["launchAtLogin"] == true)
    });
}

#[test]
fn settings_find_a_setting_by_name_and_write_it_where_the_state_file_keeps_it() {
    use baboon_app::settings::SettingsAct;
    use baboon_core::settings_catalog::Tab;
    let (api, base) = live_project("settings");
    let mut window = Driven::open_live(1400.0, 900.0, api);
    window.run(baboon_app::Act::Settings(SettingsAct::Open(None)));
    window.until("the settings to be read", |shell| !shell.settings.data_folder.is_empty());
    assert_eq!(window.read(|shell| (shell.settings.open, shell.settings.tab)), (true, Some(Tab::General)));
    window.picture("settings-general");

    // Return in the search goes to the first pane found, though the one showing is found too.
    let found = baboon_core::settings_catalog::search("show");
    let (first, last) = (found.first().unwrap().0.tab, found.last().unwrap().0.tab);
    assert_ne!(first, last);
    window.run(baboon_app::Act::Settings(SettingsAct::Show(last)));
    let search = window.update(|shell, cx| shell.settings.search.clone().unwrap().read(cx).focus_handle(cx));
    window.window.update(&mut window.cx, |_, window, cx| window.focus(&search, cx)).unwrap();
    window.keys("enter");
    assert_eq!(window.read(|shell| shell.settings.tab), Some(last), "nothing typed, nothing found");
    window.update(|shell, cx| shell.settings.search.clone().unwrap().update(cx, |input, cx| input.set_text("show", cx)));
    window.keys("enter");
    assert_eq!(window.read(|shell| shell.settings.tab), Some(first));

    // A search moves to the pane that holds the setting.
    window.update(|shell, cx| shell.settings.search.clone().unwrap().update(cx, |input, cx| input.set_text("free on disk", cx)));
    window.update(|shell, cx| {
        let text = shell.settings.search.as_ref().unwrap().read(cx).text().to_string();
        shell.settings.query = text;
    });
    window.run(baboon_app::Act::Settings(SettingsAct::Show(Tab::Headroom)));
    window.run(baboon_app::Act::Settings(SettingsAct::Choose { path: vec!["headroom".into(), "minimumFreeDiskGB".into()] }));
    assert_eq!(window.read(|shell| shell.menu.as_ref().map(|menu| menu.items.len())), Some(7));
    window.run(baboon_app::Act::DismissMenu);
    window.run(baboon_app::Act::Settings(SettingsAct::Set { path: vec!["headroom".into(), "minimumFreeDiskGB".into()], value: json!(30) }));
    window.picture("settings-headroom");

    // Every page has its tab to begin with. The Pulse Deck's switch takes its tab out of the bar
    // and puts it back; the Grotto's takes its tab out.
    let every = MainView::ALL.into_iter().filter(|view| baboon_core::platform::DRIVES_WINDOWS || *view != MainView::DockedApps);
    assert_eq!(window.read(|shell| shell.snapshot.available.clone()), every.collect::<Vec<_>>());
    window.run(baboon_app::Act::Settings(SettingsAct::Set { path: vec!["pulseDeck".into(), "enabled".into()], value: json!(false) }));
    window.until("the deck's tab to go", |shell| !shell.snapshot.available.contains(&MainView::PulseDeck));
    window.update(|shell, cx| shell.settings.search.clone().unwrap().update(cx, |input, cx| input.set_text("", cx)));
    window.update(|shell, _| shell.settings.query.clear());
    window.run(baboon_app::Act::Settings(SettingsAct::Show(Tab::PulseDeck)));
    window.run(baboon_app::Act::Settings(SettingsAct::Set { path: vec!["pulseDeck".into(), "enabled".into()], value: json!(true) }));
    window.run(baboon_app::Act::Settings(SettingsAct::Set { path: vec!["pulseDeck".into(), "showSeconds".into()], value: json!(false) }));
    window.run(baboon_app::Act::Settings(SettingsAct::Set { path: vec!["grotto".into(), "enabled".into()], value: json!(false) }));
    window.until("the tabs to follow", |shell| {
        shell.snapshot.available.contains(&MainView::PulseDeck) && !shell.snapshot.available.contains(&MainView::Grotto)
    });
    assert!(window.read(|shell| !shell.pulse.settings.show_seconds && shell.pulse.settings.enabled));
    window.picture("settings-pulse-deck");
    // A page switched on carries the way to it; one switched off does not.
    let pulse = window.read(|shell| baboon_app::settings::titles(shell, Tab::PulseDeck));
    assert_eq!(pulse[..2], ["Show the Pulse Deck tab", "Go to the Tab"]);
    assert!(!window.read(|shell| baboon_app::settings::titles(shell, Tab::Grotto)).contains(&"Go to the Tab".to_string()));

    // Appearance: a theme is chosen and a favourite kept.
    window.run(baboon_app::Act::Settings(SettingsAct::Show(Tab::Appearance)));
    window.run(baboon_app::Act::SetTheme("ember".into()));
    window.run(baboon_app::Act::Settings(SettingsAct::FavoriteTheme("ember".into())));
    // Ember is a favourite from the start, so the pin lets it go.
    window.until("the favourite to go", |shell| {
        shell.snapshot.theme_id == "ember" && !shell.snapshot.favorite_themes.iter().any(|id| id == "ember")
    });
    window.picture("settings-appearance");
    // The app's icon: the one picked is on the Dock's tile and in the state file; the bundle's
    // own is asked for by handing the Dock nothing.
    use baboon_app::app_icon::AppIcon;
    assert_eq!(window.read(|shell| shell.snapshot.app_icon), AppIcon::Shades);
    let worn = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = worn.clone();
    window.update(move |shell, _| {
        shell.dock_icon = Some(std::rc::Rc::new(move |picture: Option<&'static [u8]>| seen.borrow_mut().push(picture.map(<[u8]>::len))))
    });
    let icon_kept = || -> serde_json::Value {
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(base.join("home/state.json")).unwrap()).unwrap()["settings"]["appIcon"]
            .clone()
    };
    window.run(baboon_app::Act::Settings(SettingsAct::AppIcon(AppIcon::Golden)));
    window.settle();
    window.until("the icon kept", |_| icon_kept() == json!("golden"));
    window.picture("settings-appearance-icon");
    assert_eq!(window.read(|shell| shell.snapshot.app_icon), AppIcon::Golden);
    window.run(baboon_app::Act::Settings(SettingsAct::AppIcon(AppIcon::Shades)));
    window.until("the first icon again", |_| icon_kept() == json!("shades"));
    let worn = worn.borrow();
    assert!(matches!(worn[..], [Some(1000..), None]), "one picture, then the bundle's own: {worn:?}");
    drop(worn);
    // The brush's menu: the favourites in their order, the current one ticked, then the way to
    // edit them; and a pick from it is the theme.
    let favourites = window.read(|shell| shell.snapshot.favorite_themes.clone());
    assert!(favourites.len() >= 2, "the standard favourites: {favourites:?}");
    let first = baboon_core::themes::find(&favourites[0]).unwrap();
    let menu = window.read(baboon_app::topbar::brush_menu);
    let titles: Vec<String> = menu.iter().map(|item| item.title().to_string()).collect();
    assert_eq!(titles.last().map(String::as_str), Some("Edit Favourites…"));
    assert_eq!(titles[0], first.name);
    assert_eq!(titles.len(), favourites.len() + 2);
    // Ember is not a favourite now, so the brush paints the first favourite on.
    window.run(baboon_app::Act::Settings(SettingsAct::Close));
    window.run(baboon_app::Act::CycleThemeFrom(gpui::point(px(900.0), px(20.0))));
    window.until("the first favourite", |shell| shell.snapshot.theme_id == first.id);
    // With none to move to, the brush opens the favourites instead.
    for id in favourites.iter().skip(1) {
        window.run(baboon_app::Act::Settings(SettingsAct::FavoriteTheme(id.clone())));
    }
    window.until("one favourite", |shell| shell.snapshot.favorite_themes.len() == 1);
    window.run(baboon_app::Act::CycleThemeFrom(gpui::point(px(900.0), px(20.0))));
    let seen = window
        .read(|shell| (shell.settings.open, shell.settings.tab, shell.snapshot.favorite_themes.clone(), shell.snapshot.theme_id.clone()));
    assert!(seen.0 && seen.1 == Some(Tab::Appearance), "the brush opens Appearance: {seen:?}");
    window.picture("settings-appearance-one-favourite");

    // Going to a page puts the settings away; what was set is in the state file under its old keys.
    window.run(baboon_app::Act::ShowMainView(MainView::Repos));
    assert!(window.read(|shell| !shell.settings.open));
    let kept = window.state_file(&base);
    let settings = &kept["settings"];
    assert_eq!(settings["headroom"]["minimumFreeDiskGB"], json!(30));
    assert_eq!((settings["pulseDeck"]["enabled"].clone(), settings["pulseDeck"]["showSeconds"].clone()), (json!(true), json!(false)));
    // The brush painted the first favourite on over Ember.
    assert_eq!((settings["grotto"]["enabled"].clone(), settings["themeID"].clone()), (json!(false), json!(first.id)));
    assert_eq!(settings["favoriteThemes"], json!([first.id]));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_review_starts_an_agent_in_the_pull_requests_worktree_and_keeps_reviewing_until_stopped() {
    use baboon_app::pulls::PullsAct;
    use baboon_app::reviews::ReviewAct;
    use baboon_core::board::PlaceKind;
    use baboon_core::process::Provider;
    use baboon_core::review_settings::Mode;
    let (api, base) = live_project("review");
    let repo = base.join("proj/api");
    git(&repo, &["remote", "add", "origin", "https://github.com/acme/api.git"]);
    // Pull request 7's branch is already checked out in a worktree: the review happens there, as it is.
    let mine = base.join("proj/api.worktrees/api.b7");
    git(&repo, &["worktree", "add", "-q", "-b", "feature/b7", mine.to_str().unwrap()]);
    let server = pulls_stand_in();
    let mut api = api.with_secrets(Box::new(baboon_core::secrets::MemorySecrets::with(&[("github-token", "ghp_test")])));
    api.github_api = server.url.clone();
    // No agent's CLI is started here: a run is a bare shell that says it is up.
    api.hosting = baboon_core::hosting::Hosting::starting(|terminal| {
        let mut env = baboon_core::hosted::environment(std::iter::empty());
        env.insert("PATH".into(), "/usr/bin:/bin".into());
        terminal.start_with("/bin/sh", &["-c".into(), "printf 'up\\n'; cat".into()], env)
    });
    api.engine.refresh();
    let mut window = Driven::open_live(1500.0, 900.0, api);
    let home = base.join("home");
    window.update(move |shell, _| shell.routines.places = baboon_core::skills::Places::at(&home));
    window.run(baboon_app::Act::ShowMainView(MainView::GitOps));
    window.run(baboon_app::Act::Pulls(PullsAct::Show { all: false }));
    window.until("the pull requests", |shell| !shell.pulls.loading && !shell.pulls.board.viewer.is_empty());
    window.run(baboon_app::Act::Pulls(PullsAct::Mode(Mode::Everyone)));
    window.until("everyone's", |shell| shell.pulls.rows().any(|row| row.entry.pr.number == 7));

    // The sheet says where the review will be and starts from changing nothing on GitHub.
    window.run(baboon_app::Act::Review(ReviewAct::Open("acme/api#7".into())));
    window.until("the sheet", |shell| shell.review.is_some());
    let (kind, unavailable, keep) = window.read(|shell| {
        let sheet = shell.review.as_ref().unwrap();
        (sheet.offer.place.as_ref().map(|(_, kind)| *kind), sheet.offer.unavailable.clone(), sheet.keep_going)
    });
    assert_eq!((kind, unavailable, keep), (Some(PlaceKind::OwnWorktree), None, true));
    window.run(baboon_app::Act::Review(ReviewAct::Agent(Some(Provider::Codex))));
    window.run(baboon_app::Act::Review(ReviewAct::Announce));
    window.run(baboon_app::Act::Review(ReviewAct::PickSkill));
    assert_eq!(window.read(|shell| shell.menu.as_ref().map(|menu| menu.items.len())), Some(1));
    window.run(baboon_app::Act::DismissMenu);
    let run = window.update(|shell, cx| shell.review.as_ref().unwrap().run(cx));
    assert_eq!((run.agent, run.announce, run.keep_going, run.delete_pod_when_done), (Some(Provider::Codex), false, true, false));
    // No skill: only the standing instruction on by default is said. Unticked, a session that waits.
    let verdict = baboon_core::review_settings::AddOn::verdict();
    assert_eq!((run.prompt.as_deref(), run.pod_name.as_deref()), (Some(verdict.text.as_str()), None));
    assert_eq!(window.read(|shell| shell.review.as_ref().unwrap().offer.add_ons.len()), 1);
    window.run(baboon_app::Act::Review(ReviewAct::AddOn("verdict".into())));
    assert_eq!(window.update(|shell, cx| shell.review.as_ref().unwrap().run(cx)).prompt.as_deref(), Some(""));
    // What is typed is the first message, and the instruction ticked again follows it.
    window.update(|shell, cx| {
        let prompt = shell.review.as_ref().unwrap().prompt.clone().unwrap();
        prompt.update(cx, |input, cx| input.set_text("Mind the migrations", cx));
    });
    window.run(baboon_app::Act::Review(ReviewAct::AddOn("verdict".into())));
    assert_eq!(
        window.update(|shell, cx| shell.review.as_ref().unwrap().run(cx)).prompt,
        Some(format!("Mind the migrations\n\n{}", verdict.text))
    );
    window.run(baboon_app::Act::Review(ReviewAct::AddOn("verdict".into())));
    window.update(|shell, cx| {
        let prompt = shell.review.as_ref().unwrap().prompt.clone().unwrap();
        prompt.update(cx, |input, cx| input.set_text("", cx));
    });
    window.picture("review-sheet");

    // Started: the sheet goes, the window is in the worktree's tab on the agent's terminal, a loop is kept.
    window.run(baboon_app::Act::Review(ReviewAct::Start));
    window.until("the review to start", |shell| shell.review.is_none() && shell.selection.workbench.is_some());
    let kept = window.state_file(&base);
    let loops = kept["settings"]["review"]["loops"].as_array().cloned().unwrap_or_default();
    assert_eq!(loops.len(), 1);
    assert_eq!((loops[0]["id"].clone(), loops[0]["status"].clone()), (json!("acme/api#7"), json!("running")));
    let terminal = loops[0]["lastTerminal"].as_str().expect("the loop knows its terminal").to_string();
    window.picture("review-started");

    // The sheet on the same pull request offers to stop the loop; stopped, it is no longer at it.
    window.run(baboon_app::Act::Review(ReviewAct::Open("acme/api#7".into())));
    window.until("the sheet again", |shell| shell.review.as_ref().is_some_and(|sheet| sheet.offer.looping.is_some()));
    window.run(baboon_app::Act::Review(ReviewAct::StopLoop("acme/api#7".into())));
    window.until("the sheet to go", |shell| shell.review.is_none());
    window.run(baboon_app::Act::Review(ReviewAct::Open("acme/api#7".into())));
    window.until("no loop", |shell| shell.review.as_ref().is_some_and(|sheet| sheet.offer.looping.is_none()));
    window.run(baboon_app::Act::Review(ReviewAct::Cancel));
    window.run(baboon_app::Act::CloseTerminal(terminal));

    // From the row's menu a chosen skill starts straight away — once the reviewers are settled,
    // which is asked while the setting says to ask and somebody else is asked too.
    use baboon_app::review_skills::SkillsAct;
    use baboon_core::reviews::ReviewerAction;
    window.run(baboon_app::Act::ShowAll);
    window.run(baboon_app::Act::Skills(SkillsAct::Open));
    window.run(baboon_app::Act::Skills(SkillsAct::AddCustom(Provider::Codex)));
    window.until("a prompt of my own", |shell| shell.skills_sheet.as_ref().is_some_and(|sheet| sheet.chosen.len() == 1));
    window.run(baboon_app::Act::Skills(SkillsAct::Done));
    window.update(|shell, cx| shell.refresh_pulls(true, cx));
    window.until("the menu's skills", |shell| shell.pulls.board.skills.len() == 1 && !shell.pulls.loading);
    let skill = window.read(|shell| shell.pulls.board.skills[0].id.clone());
    window.run(baboon_app::Act::Pulls(PullsAct::Menu("acme/api#7".into())));
    let with = window.read(|shell| {
        shell.menu.as_ref().unwrap().items.iter().find_map(|item| match item {
            baboon_app::menu::MenuItem::Submenu { title, items } if title == "Review With" => Some(items.len()),
            _ => None,
        })
    });
    assert_eq!(with, Some(3), "the skill, a rule, Review Skills…");
    window.run(baboon_app::Act::DismissMenu);
    window.run(baboon_app::Act::Review(ReviewAct::Quick { pull: "acme/api#7".into(), skill }));
    let asked = window.read(|shell| shell.reviewer_question.as_ref().map(|question| question.requested.clone()));
    assert_eq!(asked, Some(vec!["me (you)".to_string(), "kim".to_string()]));
    window.picture("reviewer-question");
    window.run(baboon_app::Act::Review(ReviewAct::Remember));
    window.run(baboon_app::Act::Review(ReviewAct::Answer(ReviewerAction::Leave)));
    window.until("the quick review", |shell| shell.reviewer_question.is_none() && shell.selection.workbench.is_some());
    // Remembered: the next one from the menu asks nothing.
    assert_eq!(window.read(|shell| shell.pulls.board.reviewer), ReviewerAction::Leave);
    let kept = window.state_file(&base);
    assert_eq!(kept["settings"]["review"]["reviewerAction"], json!("leave"));
    // The tab shows the terminal the skill was started in; closed, nothing of the test is left running.
    let shown: Vec<String> = window.read(|shell| {
        let layout = shell.selection.layout_for(None);
        layout
            .panes()
            .iter()
            .flat_map(|pane| pane.tabs.iter())
            .filter_map(|page| match page {
                baboon_core::panes::Page::Terminal { id } => Some(id.to_string()),
                _ => None,
            })
            .collect()
    });
    assert_eq!(shown.len(), 1, "{shown:?}");
    for id in shown {
        window.run(baboon_app::Act::CloseTerminal(id));
    }
    let _ = std::fs::remove_dir_all(&base);
}

/// A stand-in for GitHub whose repositories are bare ones on this disk: "acme/lib" has
/// history to clone, and a new "fresh" is made where the first push will go.
fn repos_stand_in(base: &std::path::Path) -> baboon_core::http::standin::StandIn {
    let remotes = base.join("remotes");
    std::fs::create_dir_all(&remotes).unwrap();
    git(&base.join("proj"), &["clone", "-q", "--bare", "api", remotes.join("lib.git").to_str().unwrap()]);
    let at = remotes.clone();
    let describe = move |full_name: &str, extra: &str| {
        let (owner, name) = full_name.split_once('/').unwrap();
        format!(
            r#"{{"full_name":"{full_name}","name":"{name}","owner":{{"login":"{owner}"}},"html_url":"https://github.com/{full_name}","clone_url":"{}","ssh_url":"{}","pushed_at":"2026-09-28T02:41:52Z"{extra}}}"#,
            at.join(format!("{name}.git")).display(),
            at.join(format!("{name}-over-ssh.git")).display()
        )
    };
    baboon_core::http::standin::StandIn::serve(move |asked| {
        let body: serde_json::Value = serde_json::from_str(&asked.body).unwrap_or_default();
        match (asked.method.as_str(), asked.path()) {
            ("GET", "/user") => (200, "application/json", r#"{"login":"someone"}"#.into()),
            ("GET", "/user/orgs") => (200, "application/json", r#"[{"login":"acme"}]"#.into()),
            ("GET", "/user/repos") => (
                200,
                "application/json",
                format!(
                    "[{},{},{}]",
                    describe("acme/lib", r#","description":"Shared library","language":"Swift""#),
                    describe("acme/billing", r#","private":true,"description":"Invoices""#),
                    describe("someone/copy", r#","fork":true"#)
                ),
            ),
            ("GET", "/repos/acme/lib") => (200, "application/json", describe("acme/lib", "")),
            ("POST", "/user/repos") if body["name"] == "fresh" || body["name"] == "web" => {
                let name = body["name"].as_str().unwrap_or_default().to_string();
                let bare = remotes.join(format!("{name}.git"));
                let made = std::process::Command::new("git")
                    .args(["init", "-q", "--bare"])
                    .arg(&bare)
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
                assert!(made, "the stand-in makes a bare repository");
                (201, "application/json", describe(&format!("someone/{name}"), ""))
            }
            _ => (404, "application/json", r#"{"message":"Not Found"}"#.into()),
        }
    })
}

#[test]
fn a_repository_is_made_or_cloned_from_its_sheet_and_ends_in_a_pod() {
    use baboon_app::repo_sheets::{Kind, RepoAct};
    use baboon_core::engine::RepoTemplate;
    let (api, base) = live_project("newrepo");
    let server = repos_stand_in(&base);
    let mut api = api.with_secrets(Box::new(baboon_core::secrets::MemorySecrets::with(&[("github-token", "ghp_test")])));
    api.github_api = server.url.clone();
    let mut window = Driven::open_live(1400.0, 900.0, api);
    window.run(baboon_app::Act::ShowMainView(MainView::Repos));

    // New Repository: a name is asked for; publishing asks GitHub who can own it.
    window.run(baboon_app::Act::Repo(RepoAct::New));
    window.run(baboon_app::Act::Repo(RepoAct::Create));
    assert_eq!(window.read(|shell| shell.repo_sheet.as_ref().unwrap().problem.clone()).as_deref(), Some("Give the repository a name."));
    let typed = |window: &mut Driven, name: &str, about: &str| {
        let (name, about) = (name.to_string(), about.to_string());
        window.update(move |shell, cx| {
            let Kind::New(new) = &shell.repo_sheet.as_ref().unwrap().kind else { panic!("the New Repository sheet") };
            new.name.clone().update(cx, |input, cx| input.set_text(&name, cx));
            new.description.clone().update(cx, |input, cx| input.set_text(&about, cx));
        });
    };
    typed(&mut window, "fresh", "A place to try things");
    window.run(baboon_app::Act::Repo(RepoAct::Template(RepoTemplate::AgentReady)));
    window.run(baboon_app::Act::Repo(RepoAct::Publish));
    window.until(
        "the owners",
        |shell| matches!(&shell.repo_sheet.as_ref().unwrap().kind, Kind::New(new) if new.owner.as_deref() == Some("someone")),
    );
    window.run(baboon_app::Act::Repo(RepoAct::PickOwner));
    assert_eq!(window.read(|shell| shell.menu.as_ref().map(|menu| menu.items.len())), Some(2));
    window.run(baboon_app::Act::DismissMenu);
    window.picture("new-repository");
    window.run(baboon_app::Act::Repo(RepoAct::Create));
    window.until("the repository and its pod", |shell| shell.repo_sheet.is_none() && shell.selection.workbench.is_some());
    let made = base.join("proj/fresh");
    assert!(made.join("AGENTS.md").exists() && made.join("CLAUDE.md").exists() && made.join("README.md").exists());
    let pushed = std::process::Command::new("git")
        .args(["rev-list", "--count", "--all"])
        .current_dir(base.join("remotes/fresh.git"))
        .output()
        .unwrap();
    assert_ne!(String::from_utf8_lossy(&pushed.stdout).trim(), "0", "the first commit was pushed");
    assert!(base.join("proj/fresh.worktrees").exists(), "the first pod has its worktree");
    // The creation is listed under Activity as one operation, its steps as the sheet showed them.
    let listed = window.read(|shell| shell.operations.list());
    let creation = listed.iter().find(|record| record.title == "Creating repository").expect("listed under Activity");
    assert!(creation.is_finished && creation.subject == "fresh", "{creation:?}");
    assert_eq!(creation.steps.first().map(|step| step.title.as_str()), Some("Create fresh and initialise git on main"));
    // Its last step opens the pod in Cursor, which under test is not there: the step says so,
    // and only that step — the repository and its pod are made, and the sheet moved on to it.
    let last = creation.steps.last().unwrap();
    assert_eq!(last.title, "Open the pod in Cursor");
    assert!(last.is_failed() && creation.steps.iter().filter(|step| step.is_failed()).count() == 1, "{creation:?}");
    assert_eq!(creation.pod.as_ref().map(|pod| pod.1.as_str()), Some("first-steps"));

    // While a creation runs the sheet's way out is Abort, and Abort stops it at its next step.
    window.run(baboon_app::Act::Repo(RepoAct::New));
    typed(&mut window, "halted", "");
    // The engine is held at a gate until Abort has been asked for, so the creation cannot have
    // begun before it.
    let (open_gate, gate) = std::sync::mpsc::channel::<()>();
    window.update(move |shell, _| {
        shell.ask(move |_| {
            let _ = gate.recv();
        })
    });
    window
        .window
        .update(&mut window.cx, |shell, window, cx| {
            shell.repo_act(RepoAct::Create, window, cx);
            let id = shell.repo_sheet.as_ref().and_then(|sheet| sheet.operation).expect("the sheet's operation");
            shell.operations.cancel(id);
        })
        .unwrap();
    open_gate.send(()).unwrap();
    window.until("the abort", |shell| shell.repo_sheet.as_ref().is_some_and(|sheet| !sheet.working));
    let steps = window.read(|shell| shell.repo_sheet.as_ref().unwrap().steps.clone());
    assert!(!steps.is_empty() && steps.iter().all(|step| step.error.as_deref() == Some("Aborted")), "{steps:?}");
    assert!(!base.join("proj/halted").exists(), "nothing was made");
    window.run(baboon_app::Act::Repo(RepoAct::Cancel));

    // The first pod is named in the sheet; its branch follows the name until typed in itself.
    window.run(baboon_app::Act::Repo(RepoAct::New));
    typed(&mut window, "named", "");
    let focus = |window: &mut Driven, branch: bool| {
        window
            .window
            .update(&mut window.cx, |shell, window, cx| {
                let Kind::New(new) = &shell.repo_sheet.as_ref().unwrap().kind else { panic!("the New Repository sheet") };
                let input = if branch { new.first_pod.branch.clone() } else { new.first_pod.name.clone() };
                window.focus(&gpui::Focusable::focus_handle(input.read(cx), cx), cx);
            })
            .unwrap();
    };
    focus(&mut window, false);
    window.type_text("Fix login");
    let branch_now = |window: &mut Driven| {
        window.update(|shell, cx| match &shell.repo_sheet.as_ref().unwrap().kind {
            Kind::New(new) => new.first_pod.branch.read(cx).text().to_string(),
            _ => String::new(),
        })
    };
    assert_eq!(branch_now(&mut window), "fix-login");
    focus(&mut window, true);
    window.type_text("-2");
    focus(&mut window, false);
    window.type_text(" now");
    assert_eq!(branch_now(&mut window), "fix-login-2", "a branch typed in no longer follows the name");
    window.picture("new-repository-first-pod");
    window.run(baboon_app::Act::Repo(RepoAct::Create));
    window.until("the named pod", |shell| shell.repo_sheet.is_none());
    let made = window.read(|shell| shell.operations.list().into_iter().find(|record| record.subject == "named").unwrap());
    let slug = made.pod.as_ref().map(|pod| pod.1.clone()).unwrap();
    assert_eq!(slug, "fix-login-now");
    let head = std::process::Command::new("git")
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(base.join(format!("proj/named.worktrees/named.{slug}")))
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&head.stdout).trim(), "fix-login-2");
    window.run(baboon_app::Act::ShowAll);

    // Explore GitHub: the account's repositories, narrowed by a search, cloned into the project.
    window.run(baboon_app::Act::ShowAll);
    window.run(baboon_app::Act::Repo(RepoAct::Explore));
    window.until("the list", |shell| matches!(&shell.repo_sheet.as_ref().unwrap().kind, Kind::Explore(found) if found.repos.is_some()));
    let listed = window.read(|shell| match &shell.repo_sheet.as_ref().unwrap().kind {
        Kind::Explore(found) => {
            found.repos.clone().unwrap().unwrap().iter().map(|repo| repo["repo"].as_str().unwrap().to_string()).collect::<Vec<_>>()
        }
        _ => Vec::new(),
    });
    assert_eq!(listed, ["acme/lib", "acme/billing", "someone/copy"]);
    // Forks are left out until asked for; an owner narrows the list; a name typed outright is
    // offered though the list does not hold it.
    let shown = |window: &mut Driven| {
        window.read(|shell| match &shell.repo_sheet.as_ref().unwrap().kind {
            Kind::Explore(found) => (
                found.shown().iter().map(|repo| repo["repo"].as_str().unwrap().to_string()).collect::<Vec<_>>(),
                found.owners(),
                found.named(),
            ),
            _ => Default::default(),
        })
    };
    assert_eq!(
        shown(&mut window),
        (vec!["acme/lib".to_string(), "acme/billing".to_string()], vec!["acme".to_string(), "someone".to_string()], None)
    );
    window.run(baboon_app::Act::Repo(RepoAct::Forks));
    assert_eq!(shown(&mut window).0.len(), 3);
    window.run(baboon_app::Act::Repo(RepoAct::ExploreOwner(Some("someone".into()))));
    assert_eq!(shown(&mut window).0, ["someone/copy"]);
    window.run(baboon_app::Act::Repo(RepoAct::ExploreOwner(None)));
    window.run(baboon_app::Act::Repo(RepoAct::Forks));
    window.type_text("https://github.com/elsewhere/tool");
    assert_eq!(shown(&mut window), (Vec::new(), vec!["acme".to_string(), "someone".to_string()], Some("elsewhere/tool".to_string())));
    window.update(|shell, cx| {
        let Kind::Explore(found) = &mut shell.repo_sheet.as_mut().unwrap().kind else { panic!("the Explore sheet") };
        found.query.clone().update(cx, |input, cx| input.set_text("", cx));
        found.filter.clear();
        cx.notify();
    });
    window.picture("explore-github");
    // A clone is set up before anything is fetched: its folder, how it is fetched, what follows.
    window.run(baboon_app::Act::Repo(RepoAct::Choose("acme/lib".into())));
    window.run(baboon_app::Act::Repo(RepoAct::Then(baboon_app::repo_sheets::Then::Checkout)));
    window.run(baboon_app::Act::Repo(RepoAct::ByDefault));
    window.type_text("library");
    window.picture("explore-github-clone");
    window.run(baboon_app::Act::Repo(RepoAct::Back));
    assert!(window.read(|shell| matches!(&shell.repo_sheet.as_ref().unwrap().kind, Kind::Explore(found) if found.chosen.is_none())));
    window.run(baboon_app::Act::Repo(RepoAct::Choose("acme/lib".into())));
    window.type_text("lib");
    window.run(baboon_app::Act::Repo(RepoAct::Clone("acme/lib".into())));
    window.until("the clone", |shell| shell.repo_sheet.is_none());
    assert!(base.join("proj/lib/.git").exists());
    assert!(!base.join("proj/lib.worktrees").exists(), "no pod was asked for");
    let clone = window.read(|shell| shell.operations.list().into_iter().find(|record| record.title == "Cloning repository").unwrap());
    let titles: Vec<String> = clone.steps.iter().map(|step| step.title.clone()).collect();
    assert_eq!(titles, ["Clone acme/lib into Demo", "Add lib to Demo", "Open the main checkout in Cursor"]);
    window.until("in new pods by default", |shell| {
        shell.snapshot.selected().is_some_and(|project| project.repos.iter().any(|repo| repo.name == "lib" && repo.include_by_default))
    });
    window.until("the project to know it", |shell| {
        shell.snapshot.selected().is_some_and(|project| project.repos.iter().any(|repo| repo.name == "lib"))
    });

    // Publish to GitHub: a repository with no remote is made there, origin pointed at it and
    // its branch pushed; the sheet keeps the steps and offers its page.
    let project = uuid::Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap();
    assert!(window.read(|shell| shell.snapshot.repos.iter().any(|group| group.local_only.contains("web"))), "web has no remote");
    window.run(baboon_app::Act::Repo(RepoAct::PublishExisting { project, name: "web".into() }));
    window.until(
        "who it can be made under",
        |shell| matches!(&shell.repo_sheet.as_ref().unwrap().kind, Kind::Publish(publish) if publish.owner.as_deref() == Some("someone")),
    );
    window.run(baboon_app::Act::Repo(RepoAct::Private(false)));
    window.picture("publish-repository");
    window.run(baboon_app::Act::Repo(RepoAct::Create));
    window.until(
        "its page on GitHub",
        |shell| matches!(&shell.repo_sheet.as_ref().map(|sheet| &sheet.kind), Some(Kind::Publish(publish)) if publish.url.is_some()),
    );
    let (url, steps, problem) = window.read(|shell| {
        let sheet = shell.repo_sheet.as_ref().unwrap();
        let Kind::Publish(publish) = &sheet.kind else { panic!("the publish sheet") };
        (
            publish.url.clone(),
            sheet.steps.iter().map(|step| (step.title.clone(), step.status.clone())).collect::<Vec<_>>(),
            sheet.problem.clone(),
        )
    });
    assert_eq!(url.as_deref(), Some("https://github.com/someone/web"));
    assert_eq!(problem, None, "{steps:?}");
    assert_eq!(steps[0], ("Create someone/web on GitHub (public)".to_string(), "done".to_string()));
    let origin = git(&base.join("proj/web"), &["remote", "get-url", "origin"]);
    assert_eq!(origin.trim(), base.join("remotes/web.git").to_str().unwrap());
    window.picture("publish-repository-done");
    window.run(baboon_app::Act::Repo(RepoAct::Cancel));
    window.until("no longer local only", |shell| !shell.snapshot.repos.iter().any(|group| group.local_only.contains("web")));
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(target_os = "macos")]
#[test]
fn a_backup_is_written_to_one_file_and_read_back_by_the_restore_sheet() {
    use baboon_app::backup_sheets::{BackupAct, Kind, Setup};
    use baboon_core::backup::{Places, Section};
    let (api, base) = live_project("backup");
    // A home of this test's own, with a session, a setting and a shell file in it.
    let home = base.join("user");
    std::fs::create_dir_all(home.join(".claude/projects/-p-api")).unwrap();
    std::fs::write(home.join(".claude/projects/-p-api/s1.jsonl"), "{\"type\":\"summary\"}\n").unwrap();
    std::fs::write(home.join(".claude/settings.json"), "{}").unwrap();
    std::fs::write(home.join(".zshrc"), "export EDITOR=vi\n").unwrap();
    let mut window = Driven::open_live(1400.0, 1000.0, api);
    let places = Places { home: home.clone(), data: base.join("home") };
    window.update(move |shell, _| shell.backup_setup = Some(Setup { places, real_machine: false }));

    // Back up: what is on this Mac is listed; what is not cannot be chosen.
    window.run(baboon_app::Act::Backup(BackupAct::OpenBackup));
    window.until(
        "the catalog",
        |shell| matches!(&shell.backup_sheet.as_ref().unwrap().kind, Kind::Backup(backup) if backup.catalog.is_some()),
    );
    let chosen = window.read(|shell| match &shell.backup_sheet.as_ref().unwrap().kind {
        Kind::Backup(backup) => {
            let mut sections: Vec<Section> = backup.sections.iter().copied().collect();
            sections.sort();
            sections
        }
        Kind::Restore(_) => Vec::new(),
    });
    assert_eq!(chosen, [Section::Baboon, Section::Claude, Section::Dotfiles, Section::Repos]);
    window.run(baboon_app::Act::Backup(BackupAct::Run));
    assert_eq!(
        window.read(|shell| shell.backup_sheet.as_ref().unwrap().problem.clone()).as_deref(),
        Some("Choose where to save the backup.")
    );
    let file = base.join("out.baboonbackup");
    window.run(baboon_app::Act::Backup(BackupAct::File(file.clone())));
    window.picture("backup-open");
    // Keys without a passphrase are refused; with one, the file is encrypted. Choosing them asks
    // for it.
    let protect = |shell: &Shell| matches!(&shell.backup_sheet.as_ref().unwrap().kind, Kind::Backup(backup) if backup.protect);
    assert!(!window.read(protect));
    window.run(baboon_app::Act::Backup(BackupAct::Section(Section::Secrets)));
    assert!(window.read(protect));
    window.run(baboon_app::Act::Backup(BackupAct::Run));
    assert!(window.read(|shell| shell.backup_sheet.as_ref().unwrap().problem.clone()).unwrap().contains("passphrase"));
    let type_into = |window: &mut Driven, confirm: bool, text: &'static str| {
        window.update(move |shell, cx| {
            let sheet = shell.backup_sheet.as_mut().unwrap();
            // Typing clears what was said about the last try; setting the text does not type.
            sheet.problem = None;
            let field = if confirm { sheet.confirm.clone() } else { sheet.passphrase.clone() };
            field.update(cx, |input, cx| input.set_text(text, cx))
        })
    };
    // Too short a passphrase, then one typed differently twice, are refused before anything runs.
    type_into(&mut window, false, "short");
    window.run(baboon_app::Act::Backup(BackupAct::Run));
    assert!(window.read(|shell| shell.backup_sheet.as_ref().unwrap().problem.clone()).unwrap().contains("at least 8"));
    type_into(&mut window, false, "correct horse");
    type_into(&mut window, true, "correct hose");
    window.run(baboon_app::Act::Backup(BackupAct::Run));
    assert_eq!(window.read(|shell| shell.backup_sheet.as_ref().unwrap().problem.clone()).as_deref(), Some("The passphrases differ."));
    type_into(&mut window, true, "correct horse");

    // Repositories are chosen one by one: none chosen is no repositories part at all.
    let backup_state = |window: &mut Driven| {
        window.read(|shell| match &shell.backup_sheet.as_ref().unwrap().kind {
            Kind::Backup(backup) => (backup.repos.len(), backup.chosen().contains(&Section::Repos), backup.estimate()),
            Kind::Restore(_) => (0, false, String::new()),
        })
    };
    let (repos, part, estimate) = backup_state(&mut window);
    assert!(repos >= 1 && part && estimate.contains(&format!("plus {repos} repository recipe")), "{estimate}");
    window.run(baboon_app::Act::Backup(BackupAct::AllRepos));
    let (none, part, estimate) = backup_state(&mut window);
    assert_eq!((none, part), (0, false));
    assert!(estimate.starts_with("About ") && !estimate.contains("recipe"), "{estimate}");
    let first = window.read(|shell| match &shell.backup_sheet.as_ref().unwrap().kind {
        Kind::Backup(backup) => backup.catalog.as_ref().unwrap().repos[0].path.clone(),
        Kind::Restore(_) => String::new(),
    });
    window.run(baboon_app::Act::Backup(BackupAct::Repo(first)));
    assert_eq!(backup_state(&mut window).0, 1);
    window.run(baboon_app::Act::Backup(BackupAct::AllRepos));
    assert_eq!(backup_state(&mut window).0, repos);
    window.picture("backup-sheet");

    // Abort: the engine's jobs run one at a time, so a job holding the worker keeps the backup
    // waiting until Abort has been pressed; it then stops before writing the file.
    let (gate, held) = std::sync::mpsc::channel::<()>();
    window.update(move |shell, _| {
        shell.ask(move |_| {
            let _ = held.recv();
        })
    });
    window.run(baboon_app::Act::Backup(BackupAct::Run));
    assert!(window.read(|shell| shell.backup_sheet.is_none()), "the sheet gives way to the operation");
    let id = window.read(|shell| shell.operations.shown_id()).expect("the operation is on screen");
    window.run(baboon_app::Act::Sheet(baboon_app::sheets::SheetAct::Abort(id)));
    gate.send(()).unwrap();
    window.until("the aborted backup", move |shell| shell.operations.get(id).is_some_and(|operation| operation.is_finished));
    let aborted = window.read(move |shell| shell.operations.get(id).unwrap());
    assert!(aborted.cancel_requested && aborted.has_failures(), "{aborted:?}");
    assert!(!file.exists(), "an aborted backup writes no file");
    window.run(baboon_app::Act::Sheet(baboon_app::sheets::SheetAct::Clear(id)));

    // Run again, to the end: the steps come and go under Activity, and the operation ends on
    // Show in Finder.
    window.run(baboon_app::Act::Backup(BackupAct::OpenBackup));
    window.until(
        "the catalog again",
        |shell| matches!(&shell.backup_sheet.as_ref().unwrap().kind, Kind::Backup(backup) if backup.catalog.is_some()),
    );
    window.run(baboon_app::Act::Backup(BackupAct::File(file.clone())));
    window.run(baboon_app::Act::Backup(BackupAct::Section(Section::Secrets)));
    type_into(&mut window, false, "correct horse");
    type_into(&mut window, true, "correct horse");
    window.run(baboon_app::Act::Backup(BackupAct::Run));
    let id = window.read(|shell| shell.operations.shown_id()).unwrap();
    window.until("the backup", move |shell| shell.operations.get(id).is_some_and(|operation| operation.is_finished));
    let written = window.read(move |shell| shell.operations.get(id).unwrap());
    assert!(!written.has_failures(), "{written:?}");
    assert_eq!((written.title.as_str(), written.done_title.as_str()), ("Backing up", "Backup written"));
    assert!(written.steps.len() >= 3, "the operation shows the backup's own steps: {:?}", written.steps);
    let offer = written.finish_action.clone().unwrap();
    assert_eq!((offer.title.as_str(), offer.action.clone()), ("Show in Finder", format!("reveal:{}", file.to_string_lossy())));
    assert!(file.exists());
    window.picture("backup-done");
    window.run(baboon_app::Act::Sheet(baboon_app::sheets::SheetAct::Clear(id)));

    // Restore: the file says it needs its passphrase, then what it holds.
    std::fs::remove_file(home.join(".zshrc")).unwrap();
    window.run(baboon_app::Act::Backup(BackupAct::OpenRestore));
    window.run(baboon_app::Act::Backup(BackupAct::File(file.clone())));
    window.until("the refusal", |shell| shell.backup_sheet.as_ref().unwrap().problem.is_some());
    assert_eq!(
        window.read(|shell| shell.backup_sheet.as_ref().unwrap().problem.clone()).as_deref(),
        Some("This backup is encrypted; enter its passphrase.")
    );
    window.update(|shell, cx| {
        shell.backup_sheet.as_ref().unwrap().passphrase.clone().update(cx, |input, cx| input.set_text("correct horse", cx))
    });
    window.run(baboon_app::Act::Backup(BackupAct::Read));
    window.until(
        "what it holds",
        |shell| matches!(&shell.backup_sheet.as_ref().unwrap().kind, Kind::Restore(restore) if restore.manifest.is_some()),
    );
    let (held, on) = window.read(|shell| match &shell.backup_sheet.as_ref().unwrap().kind {
        Kind::Restore(restore) => (restore.manifest.as_ref().unwrap().sections.len(), restore.sections.contains(&Section::Secrets)),
        Kind::Backup(_) => (0, true),
    });
    assert_eq!((held, on), (5, false), "the keys are in the file and are not put back unasked");
    // The repositories in it, one by one, each saying where it goes and that it is already here.
    let (recipes, present) = window.read(|shell| match &shell.backup_sheet.as_ref().unwrap().kind {
        Kind::Restore(restore) => (restore.repos.len(), restore.present.len()),
        Kind::Backup(_) => (0, 0),
    });
    assert!(recipes >= 1 && present == recipes, "every repository of the backup is still on this Mac: {recipes} {present}");
    // What a check offers is drawn with its fix; under test a fix never runs.
    window.update(|shell, _| {
        if let Some(baboon_app::backup_sheets::BackupSheet { kind: Kind::Restore(restore), .. }) = &mut shell.backup_sheet {
            restore.checks.push(baboon_core::backup::setup::Check {
                id: "brew".into(),
                title: "Homebrew".into(),
                detail: "The backup's Mac had Homebrew and 4 of its packages".into(),
                status: baboon_core::backup::setup::Status::Missing,
                fix: Some(baboon_core::backup::setup::Fix::Terminal { title: "Install…".into(), command: "true".into() }),
                blocks: [Section::Repos].into_iter().collect(),
            });
        }
    });
    window.run(baboon_app::Act::Backup(BackupAct::Fix("brew".into())));
    window.picture("restore-sheet");
    window.update(|shell, _| {
        if let Some(baboon_app::backup_sheets::BackupSheet { kind: Kind::Restore(restore), .. }) = &mut shell.backup_sheet {
            restore.checks.clear();
        }
    });
    window.run(baboon_app::Act::Backup(BackupAct::Run));
    assert!(window.read(|shell| shell.backup_sheet.is_none()));
    let id = window.read(|shell| shell.operations.shown_id()).unwrap();
    window.until("the restore", move |shell| shell.operations.get(id).is_some_and(|operation| operation.is_finished));
    let restored = window.read(move |shell| shell.operations.get(id).unwrap());
    assert!(!restored.has_failures(), "{restored:?}");
    assert_eq!(std::fs::read_to_string(home.join(".zshrc")).unwrap(), "export EDITOR=vi\n", "the deleted file is back");
    assert!(base.join("home/Pending Restore").exists(), "the app's own data waits for the next launch");
    // It ends on Relaunch; under test the window does not quit, so pressing it only asks.
    assert_eq!(restored.finish_action.as_ref().map(|offer| offer.action.as_str()), Some("relaunch"));
    window.run(baboon_app::Act::Sheet(baboon_app::sheets::SheetAct::Finish));
    assert!(window.read(|shell| shell.relaunches));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_project_is_made_from_a_folder_edited_and_removed_without_touching_the_disk() {
    use baboon_app::project_sheet::ProjectAct;
    let (api, base) = live_project("project-sheet");
    // A second root with one repository in it.
    let other = base.join("other");
    std::fs::create_dir_all(other.join("tools")).unwrap();
    git(&other.join("tools"), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(other.join("notes")).unwrap();
    let mut window = Driven::open_live(1400.0, 1000.0, api);
    let act = |act: ProjectAct| baboon_app::Act::Project(act);

    // New: the folder names the project and its repositories are found; a plain folder is not one.
    window.run(act(ProjectAct::New));
    window.run(act(ProjectAct::Root(other.to_string_lossy().into_owned())));
    window.until("the repositories", |shell| !shell.project_sheet.as_ref().unwrap().project.repos.is_empty());
    let (name, repos) = window.read(|shell| {
        let sheet = shell.project_sheet.as_ref().unwrap();
        (sheet.project.root_path.clone(), sheet.project.repos.iter().map(|repo| repo.name.clone()).collect::<Vec<_>>())
    });
    assert!(name.ends_with("/other"));
    assert_eq!(repos, ["tools"]);
    window.run(act(ProjectAct::Include("tools".into())));
    window.update(|shell, cx| {
        let sheet = shell.project_sheet.as_ref().unwrap();
        let (base, setup) = sheet.fields["tools"].clone();
        base.update(cx, |input, cx| input.set_text("develop", cx));
        setup.update(cx, |input, cx| input.set_text("make deps", cx));
    });
    window.picture("project-sheet");
    window.run(act(ProjectAct::Save));
    window.until("the project", |shell| shell.snapshot.projects.len() == 2);
    let made = window.read(|shell| shell.snapshot.projects.iter().find(|project| project.name == "other").cloned().unwrap());
    assert_eq!(window.read(|shell| shell.snapshot.selected_project), Some(made.id), "a new project is the one selected");
    assert_eq!(
        (made.repos[0].include_by_default, made.repos[0].base_branch.as_str(), made.repos[0].setup_command.as_str()),
        (true, "develop", "make deps")
    );

    // Edit: an option changed and kept.
    window.run(act(ProjectAct::Edit(made.id)));
    assert!(window.read(|shell| shell.project_sheet.as_ref().unwrap().is_edit));
    window.run(act(ProjectAct::CopyEnv));
    window.run(act(ProjectAct::Save));
    window.until("the option", |shell| shell.snapshot.projects.iter().any(|project| project.id == made.id && !project.copy_env_files));

    // Remove asks first; Esc backs out of the question, then the entry goes and the folder stays.
    window.run(act(ProjectAct::Edit(made.id)));
    window.run(act(ProjectAct::AskRemove));
    window.picture("project-remove");
    window.run(act(ProjectAct::Cancel));
    assert!(window.read(|shell| shell.project_sheet.as_ref().is_some_and(|sheet| !sheet.confirming_remove)));
    window.run(act(ProjectAct::AskRemove));
    window.run(act(ProjectAct::Remove));
    window.until("the removal", |shell| shell.snapshot.projects.len() == 1);
    assert!(other.join("tools/.git").exists());
    assert_eq!(
        window.read(|shell| shell.snapshot.selected_project),
        window.read(|shell| shell.snapshot.projects.first().map(|project| project.id))
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// What the stand-in desktop holds: which apps run (by name), the window server's list, the
/// frames of windows left from before, what is missing, whether the permission is there.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Default)]
struct World {
    pids: std::collections::HashMap<String, i32>,
    windows: Vec<baboon_core::docked::control::OnScreen>,
    frames: std::collections::HashMap<i32, baboon_core::windows::Rect>,
    no_window: std::collections::HashSet<i32>,
    missing: std::collections::HashSet<String>,
    untrusted: bool,
}

/// A desktop that moves nothing: it writes down what it was asked, and answers from `World`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct WrittenDesktop {
    asked: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    world: std::sync::Arc<std::sync::Mutex<World>>,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl WrittenDesktop {
    fn new(asked: &std::sync::Arc<std::sync::Mutex<Vec<String>>>) -> WrittenDesktop {
        WrittenDesktop { asked: asked.clone(), world: Default::default() }
    }
}

impl baboon_app::docked::Desktop for WrittenDesktop {
    fn pid(&mut self, entry: &baboon_core::docked::Entry) -> Option<i32> {
        self.world.lock().unwrap().pids.get(&entry.name).copied()
    }
    fn show(&mut self, entry: &baboon_core::docked::Entry, _path: &str, _activate: bool) -> Result<i32, String> {
        self.asked.lock().unwrap().push(format!("show {}", entry.name));
        let mut world = self.world.lock().unwrap();
        let next = 500 + world.pids.len() as i32;
        Ok(*world.pids.entry(entry.name.clone()).or_insert(next))
    }
    fn look(&mut self, pid: i32) -> (bool, bool) {
        let world = self.world.lock().unwrap();
        (!world.no_window.contains(&pid), world.pids.values().any(|each| *each == pid))
    }
    fn place(&mut self, entry: &baboon_core::docked::Entry, frame: baboon_core::windows::Rect) -> bool {
        self.asked.lock().unwrap().push(format!("place {} {:.0}x{:.0}", entry.name, frame.width, frame.height));
        true
    }
    fn quit(&mut self, entry: &baboon_core::docked::Entry, force: bool) {
        self.asked.lock().unwrap().push(format!("quit {} {force}", entry.name));
    }
    fn trusted(&mut self) -> bool {
        !self.world.lock().unwrap().untrusted
    }
    fn locate(&mut self, entry: &baboon_core::docked::Entry) -> Option<String> {
        (!self.world.lock().unwrap().missing.contains(&entry.name)).then(|| entry.path.clone())
    }
    fn windows(&mut self) -> Vec<baboon_core::docked::control::OnScreen> {
        self.world.lock().unwrap().windows.clone()
    }
    fn frame(&mut self, pid: i32) -> Option<baboon_core::windows::Rect> {
        let world = self.world.lock().unwrap();
        world.frames.get(&pid).copied().or_else(|| world.windows.iter().find(|window| window.pid == pid).map(|window| window.bounds))
    }
    fn watch(&mut self, pid: i32) {
        self.asked.lock().unwrap().push(format!("watch {pid}"));
    }
}

/// This window's side, written down: its number is 1, and whether this app is active is the
/// test's to say.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct WrittenWindowing {
    asked: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    active: std::rc::Rc<std::cell::Cell<bool>>,
}

impl baboon_app::docked_control::Windowing for WrittenWindowing {
    fn number(&self, _: &gpui::Window) -> Option<u32> {
        Some(1)
    }
    fn order(&self, _: &gpui::Window, order: baboon_core::ax::Order) {
        self.asked.lock().unwrap().push(format!("order {order:?}"));
    }
    fn active(&self) -> bool {
        self.active.get()
    }
    fn activate_self(&self) {
        self.asked.lock().unwrap().push("activate self".into());
    }
    fn hand_activation(&self, pid: i32) {
        self.asked.lock().unwrap().push(format!("hand {pid}"));
    }
    fn activate(&self, pid: i32) {
        self.asked.lock().unwrap().push(format!("activate {pid}"));
    }
    fn app_active(&self, _: i32) -> bool {
        true
    }
    fn screen_frame(&self, _: &gpui::Window) -> Option<baboon_core::windows::Rect> {
        None
    }
    fn pass_through(&self, _: &gpui::Window) {
        self.asked.lock().unwrap().push("pass through".into());
    }
}

/// An application bundle with nothing in it but its name.
fn made_up_app(base: &std::path::Path, name: &str, identifier: &str) -> String {
    let bundle = base.join(format!("{name}.app"));
    std::fs::create_dir_all(bundle.join("Contents")).unwrap();
    let plist = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\n<key>CFBundleIdentifier</key><string>{identifier}</string>\n<key>CFBundleName</key><string>{name}</string>\n</dict></plist>\n"
    );
    std::fs::write(bundle.join("Contents/Info.plist"), plist).unwrap();
    bundle.to_string_lossy().into_owned()
}

#[cfg(target_os = "macos")]
#[test]
fn docked_apps_follow_what_the_apps_do_and_keep_this_window_beneath_them() {
    use baboon_app::docked::DockedAct;
    use baboon_core::docked::control::{Event, OnScreen, Phase};
    use baboon_core::windows::Rect;
    let (api, base) = live_project("docked-control");
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let desk = WrittenDesktop::new(&asked);
    let world = desk.world.clone();
    let active = std::rc::Rc::new(std::cell::Cell::new(true));
    let windowing = WrittenWindowing { asked: asked.clone(), active: active.clone() };
    let mut window = Driven::open_live(1400.0, 900.0, api);
    window.update(move |shell, _| {
        shell.docked.desktop = Some(std::sync::Arc::new(std::sync::Mutex::new(Box::new(desk) as Box<dyn baboon_app::docked::Desktop>)));
        shell.docked.windowing = Some(std::rc::Rc::new(windowing));
    });
    let said = |start: &str| asked.lock().unwrap().iter().filter(|line| line.starts_with(start)).count();
    let last_order = || asked.lock().unwrap().iter().rev().find(|line| line.starts_with("order")).cloned().unwrap_or_default();
    let phase = |window: &mut Driven, id: &'static str| window.read(move |shell| shell.docked.status(id).phase);
    let hear = |window: &mut Driven, event: Event| {
        window.update(move |shell, cx| shell.docked_event_now(event, cx));
        window.settle();
    };

    window.run(baboon_app::Act::Docked(DockedAct::Add(made_up_app(&base, "Notes", "test.notes"))));
    window.run(baboon_app::Act::Docked(DockedAct::Add(made_up_app(&base, "Mail", "test.mail"))));
    window.until("both docked", |shell| shell.docked.is_docked("test.notes") && shell.docked.is_docked("test.mail"));
    let (notes, mail) = {
        let world = world.lock().unwrap();
        (world.pids["Notes"], world.pids["Mail"])
    };
    let me = std::process::id() as i32;
    let on_screen = |number: u32, pid: i32| OnScreen { number, pid, layer: 0, bounds: Rect::new(40.0, 120.0, 1300.0, 700.0) };
    world.lock().unwrap().windows = vec![on_screen(21, mail), on_screen(20, notes), on_screen(1, me)];

    // On the tab, this window goes directly beneath the docked window showing, and every docked
    // app's window is watched.
    window.run(baboon_app::Act::ShowMainView(MainView::DockedApps));
    window.until("this window beneath Mail", |_| last_order() == "order Below(21)");
    assert_eq!(phase(&mut window, "test.mail"), Phase::Docked);
    assert!(said(&format!("watch {mail}")) > 0 && said(&format!("watch {notes}")) > 0);
    window.picture("docked-control");

    // Our own placement's echo is not a hand; a move heard later is put back once let go.
    window.until("placed", |_| said("place Mail") > 0);
    // Each launch places its window again a moment later, as an app just unhidden moves it back.
    window.pass(std::time::Duration::from_millis(600));
    let placed = said("place Mail");
    hear(&mut window, Event::WindowMoved(mail));
    window.pass(std::time::Duration::from_millis(400));
    assert_eq!(said("place Mail"), placed, "the echo of our own placement is left alone");
    window.pass(std::time::Duration::from_secs(1));
    hear(&mut window, Event::WindowMoved(mail));
    hear(&mut window, Event::WindowResized(mail));
    window.pass(std::time::Duration::from_millis(100));
    assert_eq!(said("place Mail"), placed, "not while the hand still holds it");
    window.pass(std::time::Duration::from_millis(300));
    window.until("put back", |_| said("place Mail") > placed);

    // A menu of this app's over the area lifts this window over the docked ones; gone, it goes
    // back beneath.
    window.run(baboon_app::Act::Docked(DockedAct::Menu("test.mail".into())));
    window.until("over the docked windows", |_| last_order() == "order Above(21)");
    window.update(|shell, _| shell.menu = None);
    window.until("back beneath", |_| last_order() == "order Below(21)");

    // A click in the window, locked, tucks it back beneath them.
    let orders = said("order");
    window.click(700.0, 600.0);
    window.until("the tuck", |_| said("order") > orders);
    assert_eq!(last_order(), "order Below(21)");

    // A third app's window over the docked one: the docked app is brought forward, and this
    // app takes the activation straight back before going beneath it.
    world.lock().unwrap().windows = vec![on_screen(30, 999), on_screen(21, mail), on_screen(20, notes), on_screen(1, me)];
    window.run(baboon_app::Act::Docked(DockedAct::Menu("test.mail".into())));
    window.until("over", |_| last_order() == "order Above(30)" || last_order() == "order Above(21)");
    window.update(|shell, _| shell.menu = None);
    window.until("the docked app brought forward", |_| said(&format!("activate {mail}")) > 0);
    window.pass(std::time::Duration::from_millis(200));
    window.until("activation taken back", |_| said("activate self") > 0);
    world.lock().unwrap().windows = vec![on_screen(21, mail), on_screen(20, notes), on_screen(1, me)];

    // The docked window closed: the pane says so, and Open a Window brings it back.
    hear(&mut window, Event::WindowDestroyed(mail));
    assert_eq!(phase(&mut window, "test.mail"), Phase::NoWindow);
    window.picture("docked-no-window");
    let shows = said("show Mail");
    window.run(baboon_app::Act::Docked(DockedAct::OpenApp("test.mail".into())));
    window.until("docked again", |shell| shell.docked.is_docked("test.mail") && said("show Mail") > shows);
    assert_eq!(phase(&mut window, "test.mail"), Phase::Docked);

    // Hidden from inside the app, and shown again.
    hear(&mut window, Event::Hidden(mail));
    assert_eq!(phase(&mut window, "test.mail"), Phase::HiddenByUser);
    hear(&mut window, Event::Unhidden(mail));
    assert_eq!(phase(&mut window, "test.mail"), Phase::Docked);

    // Notes brought forward by the user's own hand: the pick follows it, and this window comes
    // up beneath it.
    world.lock().unwrap().windows = vec![on_screen(20, notes), on_screen(21, mail), on_screen(1, me)];
    hear(&mut window, Event::Activated(notes));
    window.until("the pick to follow", |shell| shell.docked.settings.selected_id.as_deref() == Some("test.notes"));
    window.until("beneath Notes", |_| last_order() == "order Below(20)");

    // Notes quits: its dot goes out, the pane says so.
    world.lock().unwrap().pids.remove("Notes");
    hear(&mut window, Event::Terminated(notes));
    assert_eq!(phase(&mut window, "test.notes"), Phase::Quit);
    assert!(window.read(|shell| !shell.docked.running.contains("test.notes") && !shell.docked.is_docked("test.notes")));
    window.picture("docked-quit");

    // Running again from an earlier launch with its window over the area, it is taken back in
    // at the next look without being picked; a window elsewhere would be left alone.
    let area = window.read(|shell| shell.docked_area()).expect("the area is known");
    {
        let mut world = world.lock().unwrap();
        world.pids.insert("Notes".into(), 777);
        world.frames.insert(777, Rect::new(area.x + 10.0, area.y + 10.0, area.width - 40.0, area.height - 40.0));
    }
    window.run(baboon_app::Act::Docked(DockedAct::LookAgain));
    window.until("adopted", |shell| shell.docked.is_docked("test.notes"));

    // Moved away from where it was chosen and nowhere else: not on this Mac any more.
    world.lock().unwrap().missing.insert("Mail".into());
    world.lock().unwrap().pids.remove("Mail");
    hear(&mut window, Event::Terminated(mail));
    window.run(baboon_app::Act::Docked(DockedAct::LookAgain));
    window.until("missing", |shell| shell.docked.status("test.mail").phase == Phase::NotInstalled);
    window.run(baboon_app::Act::Docked(DockedAct::Pick("test.mail".into())));
    window.until("picked", |shell| shell.docked.settings.selected_id.as_deref() == Some("test.mail"));
    window.settle();
    assert_eq!(phase(&mut window, "test.mail"), Phase::NotInstalled);
    window.picture("docked-not-installed");

    // Back where it was, but the permission is missing: the pane asks for it; granted, Re-check
    // docks the app.
    {
        let mut world = world.lock().unwrap();
        world.missing.clear();
        world.untrusted = true;
    }
    window.run(baboon_app::Act::Docked(DockedAct::LookAgain));
    window.until("the permission asked for", |shell| shell.docked.status("test.mail").phase == Phase::NeedsAccessibility);
    window.picture("docked-accessibility");
    world.lock().unwrap().untrusted = false;
    window.run(baboon_app::Act::Docked(DockedAct::Recheck));
    window.until("docked once allowed", |shell| shell.docked.status("test.mail").phase == Phase::Docked);

    // Off the tab, this window goes over every docked window.
    window.run(baboon_app::Act::ShowMainView(MainView::Pods));
    window.until("covering", |_| last_order().starts_with("order Above"));
    assert!(window.read(|shell| shell.docked.status("test.mail").phase == Phase::Idle));

    // A pod's tab opened from the page leaves it as surely, at once and with no tick; closed
    // again, the page is back and so are the docked windows. A docked app's other window, in
    // front of the one docked, is covered with it.
    let mail = world.lock().unwrap().pids["Mail"];
    world.lock().unwrap().windows = vec![on_screen(41, mail), on_screen(40, mail), on_screen(1, me)];
    window.run(baboon_app::Act::ShowMainView(MainView::DockedApps));
    window.until("beneath again", |_| last_order().starts_with("order Below"));
    let pod = baboon_core::panes::Target::Worktree { path: base.join("proj/api").to_string_lossy().into_owned() };
    window.run(baboon_app::Act::SelectTab(pod.clone()));
    window.until("the pod over the docked windows", |_| last_order() == "order Above(41)");
    window.run(baboon_app::Act::CloseTab(pod));
    window.until("the page back", |_| last_order().starts_with("order Below"));

    // Settings over the page cover them too, and a tick does not bring them back over it.
    window.update(|shell, cx| {
        shell.settings_windowed = false;
        shell.settings.open = true;
        cx.notify();
    });
    window.until("Settings over the docked windows", |_| last_order() == "order Above(41)");
    let orders = said("order");
    window.run(baboon_app::Act::Tick);
    window.settle();
    assert_eq!(said("order"), orders, "a tick leaves the order alone: {}", last_order());
    drop(active);
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(target_os = "macos")]
#[test]
fn docked_apps_are_laid_out_from_the_row_reordered_by_drag_and_kept_as_presets() {
    use baboon_app::docked::DockedAct;
    use baboon_core::docked::{Edge, Layout};
    let (api, base) = live_project("docked-layout");
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut window = Driven::open_live(1400.0, 900.0, api);
    let desk: Box<dyn baboon_app::docked::Desktop> = Box::new(WrittenDesktop::new(&asked));
    window.update(move |shell, _| shell.docked.desktop = Some(std::sync::Arc::new(std::sync::Mutex::new(desk))));
    for (name, id) in [("Notes", "test.notes"), ("Mail", "test.mail"), ("Slack", "test.slack")] {
        window.run(baboon_app::Act::Docked(DockedAct::Add(made_up_app(&base, name, id))));
    }
    window.until("three apps", |shell| shell.docked.settings.apps.len() == 3);
    window.run(baboon_app::Act::ShowMainView(MainView::DockedApps));
    window.settle();
    let order =
        |window: &mut Driven| window.read(|shell| shell.docked.settings.apps.iter().map(|app| app.name.clone()).collect::<Vec<_>>());
    let leaves = |window: &mut Driven| {
        window
            .read(|shell| shell.docked.settings.layout.leaves().into_iter().map(|leaf| leaf.unwrap_or("").to_string()).collect::<Vec<_>>())
    };

    // Side by side: the app picked (the last docked) and the next in the row, wrapping round.
    window.run(baboon_app::Act::Docked(DockedAct::Split { stacked: false }));
    window.until("the split", |shell| shell.docked.settings.layout.is_split());
    assert_eq!(leaves(&mut window), ["test.slack", "test.notes"]);

    // The grip in the seam drags the split's share; the windows follow, and it is written once.
    window.settle();
    let area = window.read(|shell| shell.docked_area_bounds()).expect("the area is drawn");
    let (ax, ay, aw, ah) = (f32::from(area.origin.x), f32::from(area.origin.y), f32::from(area.size.width), f32::from(area.size.height));
    let seam = ax + ((aw - 16.0) * 0.5).round() + 8.0;
    window.drag((seam, ay + ah / 2.0), &[(seam - 40.0, ay + ah / 2.0), (ax + aw * 0.3, ay + ah / 2.0)]);
    window.until("the new share", |shell| match &shell.docked.settings.layout {
        Layout::Split(split) => (split.ratio - 0.3).abs() < 0.03,
        Layout::App(_) => false,
    });
    assert!(window.read(|shell| shell.docked.dividing.is_none()));

    // Along the row, a tile dragged past the others moves there, Dock-style.
    let tile = |window: &mut Driven, name: &'static str| {
        window.read(move |shell| {
            let id = shell.docked.settings.apps.iter().find(|app| app.name == name).unwrap().id().to_string();
            shell.docked_tile_bounds(&id).unwrap()
        })
    };
    let (notes, slack) = (tile(&mut window, "Notes"), tile(&mut window, "Slack"));
    let (nx, ny) = (f32::from(notes.center().x), f32::from(notes.center().y));
    let past = f32::from(slack.origin.x + slack.size.width) + 10.0;
    window.drag((nx, ny), &[(nx + 10.0, ny), (past, ny)]);
    window.until("the new order", |shell| {
        shell.docked.settings.apps.iter().map(|app| app.name.as_str()).collect::<Vec<_>>() == ["Mail", "Slack", "Notes"]
    });
    assert_eq!(order(&mut window), ["Mail", "Slack", "Notes"]);

    // Into the area: let go over the right half of the right pane, Mail splits it.
    let mail = tile(&mut window, "Mail");
    let (mx, my) = (f32::from(mail.center().x), f32::from(mail.center().y));
    let right = (ax + aw * 0.95, ay + ah / 2.0);
    // Above the docked windows a panel of its own draws the panes, the zone and the caption,
    // letting every click through; it goes when the tile is let go.
    let passed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let windowing = WrittenWindowing { asked: passed.clone(), active: Default::default() };
    window.update(move |shell, _| shell.docked.windowing = Some(std::rc::Rc::new(windowing)));
    window.hold((mx, my), &[(mx, my + 20.0), (ax + aw * 0.8, ay + ah / 2.0), right]);
    window.until("the overlay", |shell| shell.docked_overlay_window().is_some());
    let (caption, zone) = window.update(|shell, cx| shell.docked_overlay_state(cx).unwrap());
    assert_eq!(caption, "Mail on the right");
    assert_eq!(zone.map(|zone| zone.edge), Some(Some(Edge::Right)));
    assert!(passed.lock().unwrap().iter().any(|said| said == "pass through"), "the overlay lets clicks through");
    let overlay = window.read(|shell| shell.docked_overlay_window().unwrap());
    window.cx.capture_screenshot(overlay).unwrap().save(out("docked-drag-overlay")).unwrap();
    window.release(right);
    window.until("Mail in a pane", |shell| shell.docked.settings.layout.contains("test.mail"));
    window.until("the overlay gone", |shell| !shell.docked_overlay_up());
    assert_eq!(leaves(&mut window), ["test.slack", "test.notes", "test.mail"]);
    window.picture("docked-layout");

    // Kept by name; another layout; the preset brings it back; forgotten, it is gone.
    window.run(baboon_app::Act::Docked(DockedAct::NamePreset));
    window.update(|shell, cx| shell.docked.naming.clone().unwrap().update(cx, |input, cx| input.set_text("Three", cx)));
    window.picture("docked-preset-name");
    window.run(baboon_app::Act::Docked(DockedAct::SavePreset));
    window.until("the preset", |shell| shell.docked.settings.presets.len() == 1);
    let kept = window.read(|shell| shell.docked.settings.presets[0].clone());
    assert_eq!(kept.name, "Three");
    window.run(baboon_app::Act::Docked(DockedAct::Split { stacked: true }));
    window.until("stacked", |shell| shell.docked.settings.layout.top_level_stacked());
    window.run(baboon_app::Act::Docked(DockedAct::Presets));
    let menu: Vec<String> = window.read(|shell| shell.menu.as_ref().unwrap().items.iter().map(|item| item.title().to_string()).collect());
    assert_eq!(menu, ["Three", "", "Save Layout as Preset…", "Forget Preset"]);
    window.update(|shell, _| shell.menu = None);
    window.run(baboon_app::Act::Docked(DockedAct::ApplyPreset(kept.id)));
    window.until("the preset's layout", |shell| shell.docked.settings.layout == kept.layout);

    // A pane's own menu closes it; an emptied pane offers to be filled.
    window.run(baboon_app::Act::Docked(DockedAct::ClosePane(vec![1, 1])));
    window.until("two panes", |shell| shell.docked.settings.layout.leaves().len() == 2);
    window.run(baboon_app::Act::Docked(DockedAct::Place { id: "test.notes".into(), path: vec![1], edge: Some(Edge::Bottom) }));
    window.until("Notes below", |shell| shell.docked.settings.layout.leaves().len() == 3);
    window.run(baboon_app::Act::Docked(DockedAct::PaneMenu(vec![0])));
    let menu: Vec<String> = window.read(|shell| shell.menu.as_ref().unwrap().items.iter().map(|item| item.title().to_string()).collect());
    assert_eq!(menu, ["Slack", "", "Close This Pane", "Quit Slack"]);
    window.update(|shell, _| shell.menu = None);
    window.run(baboon_app::Act::Docked(DockedAct::ForgetPreset(kept.id)));
    window.until("no presets", |shell| shell.docked.settings.presets.is_empty());
    // One pane again: the reset.
    window.run(baboon_app::Act::Docked(DockedAct::Single));
    window.until("one pane", |shell| !shell.docked.settings.layout.is_split());
    // Settings lists them, each with its place in the top bar and a way out.
    window.run(baboon_app::Act::Settings(baboon_app::settings::SettingsAct::Open(Some(baboon_core::settings_catalog::Tab::DockedApps))));
    window.picture("settings-docked-apps");
    let first = window.read(|shell| shell.docked.settings.apps[0].id().to_string());
    window.click(1103.0, 360.0);
    window.until("the app in the top bar", move |shell| shell.docked.settings.is_in_top_bar(&first));
    window.click(1178.0, 360.0);
    window.until("one app fewer", |shell| shell.docked.settings.apps.len() == 2);
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(target_os = "macos")]
#[test]
fn docked_apps_keep_their_windows_over_their_panes_only_while_locked_and_showing() {
    use baboon_app::docked::DockedAct;
    use baboon_core::docked::Edge;
    let (api, base) = live_project("docked");
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut window = Driven::open_live(1400.0, 900.0, api);
    let desk: Box<dyn baboon_app::docked::Desktop> = Box::new(WrittenDesktop::new(&asked));
    // Icons are made up too: Notes has one, Mail has none and stays its letter. Each app is
    // asked for once, however often the list is read again.
    let reads = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let read_log = reads.clone();
    let ordered = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let windowing = WrittenWindowing { asked: ordered.clone(), active: Default::default() };
    window.update(move |shell, _| {
        shell.docked.desktop = Some(std::sync::Arc::new(std::sync::Mutex::new(desk)));
        shell.docked.windowing = Some(std::rc::Rc::new(windowing));
        shell.app_icons.reader = Some(std::sync::Arc::new(move |path: &str| {
            read_log.lock().unwrap().push(path.to_string());
            path.contains("Notes").then(|| {
                br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="14" fill="#f5b301"/></svg>"##
                    .to_vec()
            })
        }));
    });
    let said = |asked: &std::sync::Arc<std::sync::Mutex<Vec<String>>>, start: &str| {
        asked.lock().unwrap().iter().filter(|line| line.starts_with(start)).count()
    };

    // The tab is there before any app is docked, and its page says how to add one.
    assert!(window.read(|shell| shell.snapshot.available.contains(&MainView::DockedApps)));
    window.run(baboon_app::Act::ShowMainView(MainView::DockedApps));
    assert_eq!(window.read(|shell| shell.selection.main_view), MainView::DockedApps);
    window.picture("docked-empty");
    window.run(baboon_app::Act::ShowMainView(MainView::Pods));
    window.run(baboon_app::Act::Docked(DockedAct::Add(made_up_app(&base, "Notes", "test.notes"))));
    window.run(baboon_app::Act::Docked(DockedAct::Add(made_up_app(&base, "Mail", "test.mail"))));
    window.until("the apps", |shell| shell.docked.settings.apps.len() == 2);
    assert_eq!(window.read(|shell| shell.docked.settings.selected_id.clone()), Some("test.mail".to_string()));
    window.until("both to be shown", |_| said(&asked, "show") == 2);
    // Nothing was placed: the page is not showing.
    assert_eq!(said(&asked, "place"), 0);

    // On the page, locked, every docked window is put over the area — the one picked in front,
    // the other waiting behind it for its pick — and the picked app is handed the activation.
    window.run(baboon_app::Act::ShowMainView(MainView::DockedApps));
    window.settle();
    window.run(baboon_app::Act::Tick);
    window.until("the windows to be placed", |_| said(&asked, "place Mail") > 0 && said(&asked, "place Notes") > 0);
    let full = asked.lock().unwrap().iter().find(|line| line.starts_with("place Mail")).cloned().unwrap();
    let hands = |ordered: &std::sync::Arc<std::sync::Mutex<Vec<String>>>| {
        ordered.lock().unwrap().iter().filter(|line| line.starts_with("hand")).count()
    };
    assert!(hands(&ordered) > 0, "the pick hands the activation: {:?}", ordered.lock().unwrap());
    window.until("the running dots", |shell| shell.docked.running.len() == 2);

    // Beside: both apps have a pane and both windows are placed, each narrower than the area.
    window.run(baboon_app::Act::Docked(DockedAct::Beside { id: "test.notes".into(), edge: Edge::Right }));
    window.until("a split", |shell| shell.docked.settings.layout.is_split());
    window.run(baboon_app::Act::Tick);
    let narrower = full.replace("Mail", "Notes");
    window.until("both windows to be placed in their panes", |_| {
        asked.lock().unwrap().iter().any(|line| line.starts_with("place Notes") && *line != narrower)
    });
    window.picture("docked-apps");

    // Unlocked, nothing more is placed; a pick still brings the app forward — handed the
    // activation, not launched again.
    window.run(baboon_app::Act::Docked(DockedAct::Lock(false)));
    window.until("the lock to be off", |shell| !shell.docked.settings.locked);
    window.settle();
    let placed = said(&asked, "place");
    let handed = hands(&ordered);
    window.run(baboon_app::Act::Docked(DockedAct::Pick("test.notes".into())));
    window.run(baboon_app::Act::Tick);
    window.until("the pick", |_| hands(&ordered) > handed);
    window.settle();
    assert_eq!(said(&asked, "place"), placed);
    assert_eq!(said(&asked, "show Notes"), 1, "an app docked already is not launched again");

    // Chosen for the top bar, an app stands beside the switcher from any page, and the bar's
    // fit counts it; a click there opens the tab on it.
    window.until("the icon", |shell| shell.docked.settings.apps.iter().any(|app| shell.app_icons.image(&app.path).is_some()));
    assert_eq!(
        window.read(|shell| {
            shell.docked.settings.apps.iter().map(|app| (app.name.clone(), shell.app_icons.image(&app.path).is_some())).collect::<Vec<_>>()
        }),
        [("Notes".to_string(), true), ("Mail".to_string(), false)]
    );
    window.run(baboon_app::Act::Docked(DockedAct::TopBar { id: "test.notes".into(), on: true }));
    window.until("the launcher", |shell| shell.docked.settings.top_bar_apps().len() == 1);
    window.run(baboon_app::Act::ShowMainView(MainView::Pods));
    let fit = window.read(baboon_app::topbar::inventory);
    assert_eq!(fit.top_bar_apps, 1);
    assert!(fit.tab_titles.contains(&String::new()), "Docked Apps is its glyph alone beside its apps: {:?}", fit.tab_titles);
    window.picture("docked-bar-apps");
    // The click that brings the window forward acts on a launcher and nowhere else: on the
    // Repositories tab it only activates (FirstClick).
    window.run(baboon_app::Act::ShowMainView(MainView::Repos));
    let repos = window.read(|shell| shell.motion.slide_drawn("switcher")).expect("the capsule is drawn");
    window.run(baboon_app::Act::ShowMainView(MainView::Pods));
    let (rx, ry) = (f32::from(repos.center().x), f32::from(repos.center().y));
    window.first_click(rx, ry);
    assert_eq!(window.read(|shell| shell.selection.main_view), MainView::Pods, "a first click off a launcher only activates");
    window.click(rx, ry);
    assert_eq!(window.read(|shell| shell.selection.main_view), MainView::Repos, "the next click acts");
    window.run(baboon_app::Act::ShowMainView(MainView::Pods));
    let places = window.read(|shell| shell.launchers.places());
    assert_eq!(places.len(), 1, "the top bar's one launcher: {places:?}");
    let shown = hands(&ordered);
    window.first_click(f32::from(places[0].center().x), f32::from(places[0].center().y));
    window.until("the launcher's pick", |_| hands(&ordered) > shown);
    assert!(window.read(|shell| shell.selection.main_view == MainView::DockedApps && shell.selection.workbench.is_none()));
    window.run(baboon_app::Act::Docked(DockedAct::BarMenu("test.notes".into())));
    let menu: Vec<String> = window.read(|shell| shell.menu.as_ref().unwrap().items.iter().map(|item| item.title().to_string()).collect());
    assert_eq!(menu, ["Open Notes", "", "Quit Notes", "Force Quit Notes", "", "Remove from Top Bar"]);
    window.update(|shell, _| shell.menu = None);
    window.run(baboon_app::Act::Docked(DockedAct::TopBar { id: "test.notes".into(), on: false }));
    window.until("the launcher to go", |shell| shell.docked.settings.top_bar_apps().is_empty());
    // The one store also holds the terminal apps' icons; each docked app's is read once.
    let read_paths: Vec<String> =
        reads.lock().unwrap().iter().filter(|path| path.ends_with("Notes.app") || path.ends_with("Mail.app")).cloned().collect();
    assert_eq!(read_paths.len(), 2, "each app's icon is read once: {read_paths:?}");

    // The top bar choice, Quit and Remove; the last app gone leaves the page and its tab.
    window.run(baboon_app::Act::Docked(DockedAct::TopBar { id: "test.mail".into(), on: true }));
    window.run(baboon_app::Act::Docked(DockedAct::Quit { id: "test.mail".into(), force: false }));
    window.until("the quit", |_| said(&asked, "quit Mail false") == 1);
    // The settings are written behind the window: wait for the file to say so.
    let read = || -> serde_json::Value {
        std::fs::read(base.join("home/state.json")).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
    };
    window.until("the top bar choice to be kept", |_| read()["settings"]["dockedApps"]["topBar"] == json!(["test.mail"]));
    let kept = read();
    let docked = &kept["settings"]["dockedApps"];
    assert_eq!((docked["locked"].clone(), docked["topBar"].clone()), (json!(false), json!(["test.mail"])));
    assert_eq!(docked["apps"].as_array().map(Vec::len), Some(2));
    window.run(baboon_app::Act::Docked(DockedAct::Remove("test.mail".into())));
    window.run(baboon_app::Act::Docked(DockedAct::Remove("test.notes".into())));
    window.until("the apps to go", |shell| shell.docked.settings.apps.is_empty());
    assert!(window.read(|shell| shell.snapshot.available.contains(&MainView::DockedApps)));
    let _ = std::fs::remove_dir_all(&base);
}

/// A Mac made up: every reading is given, and the processor climbs a little each time.
struct MadeUpMac {
    reads: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl baboon_core::system::Reading for MadeUpMac {
    fn reset(&mut self) {}

    fn sample(&mut self, include_thermal_details: bool) -> baboon_core::pulse::Snapshot {
        use baboon_core::pulse::thermal::{Group, Readings, Sensor};
        let read = self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst) as f64;
        let sensor = |name: &str, group, celsius| Sensor { id: name.into(), name: name.into(), group, celsius, included_in_average: true };
        baboon_core::pulse::Snapshot {
            cpu: Some(22.0 + read * 3.0),
            gpu: Some(9.0),
            memory_used: Some(21.5 * 1_073_741_824.0),
            memory_total: 36.0 * 1_073_741_824.0,
            memory_pressure: "Normal".into(),
            swap_used: Some(512.0 * 1_048_576.0),
            download_bytes: Some(1_800_000.0),
            upload_bytes: Some(96_000.0),
            disk_total: Some(994.0e9),
            disk_available: Some(140.0e9),
            disk_free: Some(120.0e9),
            temperature: Some(58.0),
            temperature_sensor: Some("P-core 1".into()),
            thermals: include_thermal_details.then(|| Readings {
                sensors: vec![
                    sensor("P-core 1", Group::Cpu, 58.0),
                    sensor("P-core 2", Group::Cpu, 54.0),
                    sensor("GPU 1", Group::Gpu, 49.0),
                ],
            }),
            thermal_state: "Nominal".into(),
            power: baboon_core::pulse::PowerReading { battery_percent: Some(81), on_battery: false, charging: true, available: true },
            fans: Some(vec![baboon_core::pulse::Fan {
                id: 0,
                name: "Left".into(),
                rpm: Some(2400.0),
                minimum: Some(1200.0),
                maximum: Some(6000.0),
                target: None,
                manual: Some(false),
            }]),
            chip: "Apple M9 Max".into(),
            uptime: 3.0 * 86_400.0 + 4.0 * 3_600.0,
        }
    }

    fn cooling_sample(&mut self) -> baboon_core::system::CoolingSample {
        Default::default()
    }
}

/// A sky that is made up: every place is partly cloudy at 21°, and what was asked is kept.
struct MadeUpSky {
    asked: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    sunrise: i64,
}

impl baboon_core::weather::Fetching for MadeUpSky {
    fn reading(&mut self, zone: &str, fahrenheit: bool) -> Result<baboon_core::weather::Reading, baboon_core::weather::Failure> {
        self.asked.lock().unwrap().push(zone.to_string());
        Ok(baboon_core::weather::Reading {
            temperature: 21.4,
            unit: if fahrenheit { "°F" } else { "°C" }.into(),
            code: 2,
            is_day: true,
            sunrise: Some(self.sunrise),
            sunset: Some(self.sunrise + 11 * 3600),
            fetched_at: 0.0,
        })
    }
}

/// The clock card: the large clock with its day and sky, the cities pinned beside it, and the
/// sheet that chooses them. Weather is asked only while the page shows, of a stand-in here.
#[test]
fn the_clock_card_shows_each_places_day_and_sky_and_its_sheet_chooses_the_zones() {
    use baboon_app::pulse::PulseAct;
    let (mut api, base) = live_project("pulse-clock");
    api.engine.update_pulse_deck_settings(|settings| {
        settings.enabled = true;
        settings.clock_time_zone_id = Some("Asia/Kolkata".into());
        settings.world_time_zone_ids = vec!["Europe/Berlin".into(), "America/Los_Angeles".into()];
    });
    let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let now = baboon_core::time::parse_iso("2026-12-18T09:41:07Z").unwrap();
    let mut window = Driven::open_live(1400.0, 1000.0, api);
    let (counter, sky) = (reads.clone(), asked.clone());
    window.update(move |shell, _| {
        shell.pulse.reader = Some(Box::new(move || Box::new(MadeUpMac { reads: counter.clone() })));
        shell.pulse.now = Some(now);
        shell.pulse.fahrenheit = Some(false);
        let service: Box<dyn baboon_core::weather::Fetching + Send> = Box::new(MadeUpSky { asked: sky, sunrise: now as i64 - 8 * 3600 });
        shell.pulse.weather_service = Some(std::sync::Arc::new(std::sync::Mutex::new(service)));
    });
    // Hidden, nothing is asked of anyone.
    assert!(asked.lock().unwrap().is_empty());
    window.run(baboon_app::Act::ShowMainView(MainView::PulseDeck));
    window.until("the three skies", |shell| shell.pulse.weather.readings.len() == 3);
    assert_eq!(*asked.lock().unwrap(), ["Asia/Kolkata", "Europe/Berlin", "America/Los_Angeles"]);
    let faces = window.read(|shell| {
        let unix = shell.pulse.now() as i64;
        shell.pulse.faces.iter().map(|face| (face.title.clone(), face.time(unix), face.zone.abbreviation(unix))).collect::<Vec<_>>()
    });
    let told = |title: &str, time: &str, zone: &str| (title.to_string(), time.to_string(), zone.to_string());
    assert_eq!(faces, [told("Kolkata", "15:11:07", "IST"), told("Berlin", "10:41:07", "CET"), told("Los Angeles", "01:41:07", "PST")]);
    window.picture("pulse-clock");

    // The sheet: the database's zones by city, narrowed by a search; a city is pinned, a fifth is not.
    window.run(baboon_app::Act::Pulse(PulseAct::Zones(true)));
    window.until("the zones", |shell| shell.pulse.zones.as_ref().is_some_and(|picker| picker.loaded));
    assert!(window.update(|shell, cx| shell.pulse.zones.as_ref().unwrap().matches(cx).len()) > 300);
    window.update(|shell, cx| shell.pulse.zones.as_ref().unwrap().search.clone().update(cx, |input, cx| input.set_text("tok", cx)));
    let found = window.update(|shell, cx| shell.pulse.zones.as_ref().unwrap().matches(cx).into_iter().cloned().collect::<Vec<_>>());
    assert!(found.contains(&"Asia/Tokyo".to_string()) && found.len() < 10, "{found:?}");
    for id in ["Asia/Tokyo", "Asia/Dubai", "Asia/Seoul"] {
        window.run(baboon_app::Act::Pulse(PulseAct::PinZone(id.into())));
    }
    assert_eq!(
        window.read(|shell| shell.pulse.settings.world_time_zone_ids.clone()),
        ["Europe/Berlin", "America/Los_Angeles", "Asia/Tokyo", "Asia/Dubai"]
    );
    window.picture("pulse-zones");
    // The new cities' skies follow; the large clock goes back to the Mac's own zone.
    window.until("five skies", |shell| shell.pulse.weather.readings.len() == 5);
    window.run(baboon_app::Act::Pulse(PulseAct::PinZone("Asia/Dubai".into())));
    window.run(baboon_app::Act::Pulse(PulseAct::MainZone(None)));
    let (first, count) = window.read(|shell| (shell.pulse.faces[0].title.clone(), shell.pulse.faces.len()));
    assert!(first.starts_with("Local time · ") && (3..=4).contains(&count), "{first} {count}");
    window.run(baboon_app::Act::Pulse(PulseAct::Zones(false)));
    assert!(window.read(|shell| shell.pulse.zones.is_none()));
    window.settle();
    let kept = window.state_file(&base);
    let deck = &kept["settings"]["pulseDeck"];
    assert_eq!(deck["worldTimeZoneIDs"], json!(["Europe/Berlin", "America/Los_Angeles", "Asia/Tokyo"]));
    assert!(deck.get("clockTimeZoneID").is_none_or(|id| id.is_null()), "{deck}");

    // Away from the page the weather stops: nothing more is asked.
    window.run(baboon_app::Act::ShowMainView(MainView::Pods));
    window.until("the weather to stop", |shell| !shell.pulse.weather.is_active());
    let so_far = asked.lock().unwrap().len();
    window.settle();
    window.settle();
    assert_eq!(asked.lock().unwrap().len(), so_far);
    let _ = std::fs::remove_dir_all(&base);
}

/// A fan helper that only writes down what it was sent: no fan is written by a test.
#[derive(Clone, Default)]
struct MadeUpHelper(std::sync::Arc<std::sync::Mutex<Vec<baboon_core::pulse::fans::Command>>>);

impl baboon_core::pulse::fans::Sending for MadeUpHelper {
    fn send(&mut self, command: baboon_core::pulse::fans::Command) -> Result<(), baboon_core::pulse::fans::SendError> {
        self.0.lock().unwrap().push(command);
        Ok(())
    }

    fn disconnect(&mut self) {}
}

/// A registration that is not there until it is asked for.
#[derive(Clone, Default)]
struct MadeUpRegistration(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl baboon_core::pulse::fans::Registering for MadeUpRegistration {
    fn status(&mut self) -> Option<baboon_core::pulse::fans::Status> {
        use baboon_core::pulse::fans::Status;
        Some(if self.0.load(std::sync::atomic::Ordering::SeqCst) { Status::Enabled } else { Status::NotRegistered })
    }

    fn register(&mut self) -> Option<String> {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        None
    }

    fn unregister(&mut self) -> Result<(), String> {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
}

/// The Fans card: enabling the helper, a fan held at a speed by hand, and automatic cooling
/// taking the fans over. The helper is a stand-in that writes down what it was sent.
#[test]
fn the_fans_card_sets_a_speed_by_hand_and_automatic_cooling_takes_the_fans_over() {
    use baboon_app::pulse::PulseAct;
    use baboon_app::pulse_fans::FanAct;
    use baboon_core::pulse::fan_worker::{FanWorker, Senses};
    use baboon_core::pulse::fans::{Availability, Command, FanControl};
    let (mut api, base) = live_project("pulse-fans");
    api.engine.update_pulse_deck_settings(|settings| {
        settings.enabled = true;
        settings.refresh_seconds = 1;
        settings.show_clock = false;
    });
    let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let sent = MadeUpHelper::default();
    let mut window = Driven::open_live(1400.0, 1100.0, api);
    let (counter, helper) = (reads.clone(), sent.clone());
    window.update(move |shell, _| {
        shell.pulse.reader = Some(Box::new(move || Box::new(MadeUpMac { reads: counter.clone() })));
        let mut control = FanControl::new(Box::new(helper), Box::new(MadeUpRegistration::default()), Availability::NotEnabled);
        control.settle_pause = std::time::Duration::ZERO;
        // The chip reads hot, so automatic cooling has something to do once it is on.
        let sample = || baboon_core::system::CoolingSample {
            hottest: Some(baboon_core::pulse::thermal::Sensor {
                id: "Tp01".into(),
                name: "Performance core".into(),
                group: baboon_core::pulse::thermal::Group::Cpu,
                celsius: 97.0,
                included_in_average: true,
            }),
            fans: Some(vec![baboon_core::pulse::Fan {
                id: 0,
                name: "Left".into(),
                rpm: Some(2400.0),
                minimum: Some(1200.0),
                maximum: Some(6000.0),
                target: None,
                manual: Some(false),
            }]),
        };
        shell.pulse.fan_card.worker = Some(FanWorker::start(
            control,
            Senses {
                uptime: baboon_core::system::uptime,
                wall: baboon_core::time::now_seconds,
                under_pressure: || false,
                sample: Box::new(sample),
                open_approval: None,
            },
        ));
    });
    let tick = |window: &mut Driven, what: &str, done: &dyn Fn(&baboon_app::Shell) -> bool| {
        let started = std::time::Instant::now();
        while started.elapsed() < std::time::Duration::from_secs(45) {
            window.run(baboon_app::Act::Tick);
            if window.read(done) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("waited for {what}");
    };
    window.run(baboon_app::Act::ShowMainView(MainView::PulseDeck));
    window.until("a reading", |shell| shell.pulse.deck.as_ref().is_some_and(|deck| deck.state().has_sample));
    window.update(|shell, cx| shell.pulse_read(cx));
    // Not enabled: the card offers to enable it, and nothing has been sent to any helper.
    tick(&mut window, "the first look", &|shell| !shell.pulse.fan_card.state.probing && shell.pulse.fan_card.state.revision > 0);
    assert_eq!(window.read(|shell| shell.pulse.fan_card.state.availability), Availability::NotEnabled);
    window.picture("pulse-fans-setup");
    // Read in the same turn as the click: the stand-in helper can answer before a settle ends.
    let busy = window
        .window
        .update(&mut window.cx, |shell, window, cx| {
            shell.run(baboon_app::Act::Pulse(PulseAct::Fans(FanAct::Enable)), window, cx);
            shell.pulse.fan_card.state.busy
        })
        .unwrap();
    assert!(busy, "the click shows at once");
    window.settle();
    tick(&mut window, "the helper", &|shell| {
        shell.pulse.fan_card.state.availability == Availability::Ready && !shell.pulse.fan_card.state.busy
    });

    // Manual: the switch moves on the click, the fan's own speed is what is asked for first.
    let moved = window
        .window
        .update(&mut window.cx, |shell, window, cx| {
            shell.run(baboon_app::Act::Pulse(PulseAct::Fans(FanAct::Manual { fan: 0, on: true })), window, cx);
            shell.pulse.fan_card.pending.get(&0).copied()
        })
        .unwrap();
    assert_eq!(moved, Some(true));
    window.settle();
    tick(&mut window, "manual control", &|shell| {
        shell.pulse.fan_card.state.manual_targets.get(&0) == Some(&2400) && shell.pulse.fan_card.pending.is_empty()
    });
    // The helper can answer before the click is over, so that no later change says it has: the
    // switch still goes by what the helper decided.
    window.update(|shell, _| {
        shell.pulse.fan_card.state = shell.pulse.fan_card.worker.as_ref().unwrap().state();
        shell.pulse.fan_card.pending.insert(0, false);
    });
    window.run(baboon_app::Act::Tick);
    assert!(window.read(|shell| shell.pulse.fan_card.pending.is_empty()), "an answered click is not pending");
    // The slider stands where it is put, in the fan's own range; Set speed asks for it.
    window.run(baboon_app::Act::Pulse(PulseAct::Fans(FanAct::Draft { fan: 0, rpm: 90_000 })));
    assert_eq!(window.read(|shell| shell.pulse.fan_card.drafts.get(&0).copied()), Some(6000));
    window.run(baboon_app::Act::Pulse(PulseAct::Fans(FanAct::Draft { fan: 0, rpm: 3650 })));
    window.run(baboon_app::Act::Pulse(PulseAct::Fans(FanAct::Set(0))));
    tick(&mut window, "the set speed", &|shell| {
        shell.pulse.fan_card.state.manual_targets.get(&0) == Some(&3650) && !shell.pulse.fan_card.state.busy
    });
    window.picture("pulse-fans-manual");
    assert!(sent.0.lock().unwrap().ends_with(&[Command::Set(0, 2400), Command::Set(0, 3650)]), "{:?}", sent.0.lock().unwrap());

    // Automatic cooling's temperatures move by a degree and stay five apart; switched on,
    // it takes the fan from the hand and holds it at full speed for a chip at 97 °C.
    window.run(baboon_app::Act::Pulse(PulseAct::Fans(FanAct::Start(1))));
    for _ in 0..30 {
        window.run(baboon_app::Act::Pulse(PulseAct::Fans(FanAct::Full(-1))));
    }
    assert_eq!(window.read(|shell| (shell.pulse.settings.cooling.start_celsius, shell.pulse.settings.cooling.full_celsius)), (76, 81));
    window.run(baboon_app::Act::Pulse(PulseAct::AutoCooling(true)));
    tick(&mut window, "cooling to engage", &|shell| {
        let state = &shell.pulse.fan_card.state;
        state.cooling.engaged && state.cooling.targets.get(&0) == Some(&6000)
    });
    window.picture("pulse-fans-cooling");
    // A speed by hand is not taken while it runs.
    let before = sent.0.lock().unwrap().len();
    window.run(baboon_app::Act::Pulse(PulseAct::Fans(FanAct::Maximum(0))));
    tick(&mut window, "the click to settle", &|shell| !shell.pulse.fan_card.state.busy);
    assert_eq!(sent.0.lock().unwrap().len(), before);

    // Off: the fan goes back to macOS. Then fan control is removed, and the card offers it again.
    window.run(baboon_app::Act::Pulse(PulseAct::AutoCooling(false)));
    tick(&mut window, "cooling to stop", &|shell| {
        !shell.pulse.fan_card.state.cooling.running && shell.pulse.fan_card.state.manual_targets.is_empty()
    });
    assert!(matches!(sent.0.lock().unwrap().last(), Some(Command::Automatic(0) | Command::Restore)));
    window.run(baboon_app::Act::Pulse(PulseAct::Fans(FanAct::Panel(true))));
    window.run(baboon_app::Act::Pulse(PulseAct::Fans(FanAct::Remove)));
    tick(&mut window, "fan control to go", &|shell| {
        shell.pulse.fan_card.state.availability == Availability::NotEnabled && !shell.pulse.fan_card.state.busy
    });
    assert!(window.read(|shell| !shell.pulse.fan_card.panel));
    window.settle();
    let kept = window.state_file(&base);
    assert_eq!(kept["settings"]["pulseDeck"]["cooling"], json!({ "enabled": false, "startCelsius": 76, "fullCelsius": 81 }));
    window.update(|shell, _| {
        if let Some(mut worker) = shell.pulse.fan_card.worker.take() {
            worker.shutdown();
        }
    });
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn the_pulse_deck_reads_while_it_shows_and_pauses_when_it_does_not() {
    use baboon_app::pulse::PulseAct;
    let (mut api, base) = live_project("pulse");
    api.engine.update_pulse_deck_settings(|settings| {
        settings.enabled = true;
        settings.refresh_seconds = 1;
    });
    let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut window = Driven::open_live(1400.0, 1100.0, api);
    let counter = reads.clone();
    window.update(move |shell, _| {
        shell.pulse.reader = Some(Box::new(move || Box::new(MadeUpMac { reads: counter.clone() })));
        shell.pulse.now = Some(baboon_core::time::parse_iso("2026-12-18T09:41:07Z").unwrap());
        // The Bluetooth devices are made up too: a mouse running low, a pair of buds in
        // their case, a keyboard that says nothing of its battery.
        use baboon_core::bluetooth::{Entry, Part};
        shell.pulse.battery_reader = Some(std::sync::Arc::new(|| {
            Some(vec![
                Entry {
                    name: "Desk Mouse".into(),
                    address: Some("AA:01".into()),
                    minor_type: Some("Mouse".into()),
                    parts: vec![Part::new(None, 9)],
                },
                Entry {
                    name: "Some Buds".into(),
                    address: Some("AA:02".into()),
                    minor_type: Some("Headphones".into()),
                    parts: vec![Part::new(Some("Left"), 90), Part::new(Some("Right"), 85), Part::new(Some("Case"), 48)],
                },
                Entry { name: "Old Keyboard".into(), address: Some("AA:03".into()), minor_type: Some("Keyboard".into()), parts: vec![] },
            ])
        }));
    });
    // Nothing is read, and no reader exists, until the page is shown.
    assert!(window.read(|shell| shell.pulse.deck.is_none()));
    assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert!(window.read(|shell| shell.snapshot.available.contains(&MainView::PulseDeck)));
    window.run(baboon_app::Act::ShowMainView(MainView::PulseDeck));
    window.until("two readings", |shell| shell.pulse.deck.as_ref().is_some_and(|deck| deck.state().history.len() >= 2));
    window.update(|shell, cx| shell.pulse_read(cx));
    let state = window.read(|shell| shell.pulse.state.clone());
    assert!(state.monitoring && state.has_sample);
    assert_eq!((state.snapshot.chip.as_str(), state.snapshot.thermals.is_some()), ("Apple M9 Max", false));
    assert_eq!(window.read(|shell| shell.pulse.settings.refresh_seconds), 1);

    // The Bluetooth batteries are read once the card is on screen: the buds by their lower
    // bud, the mouse in red, the keyboard listed with no figure.
    window.until("the batteries", |shell| shell.pulse.bluetooth.has_read);
    let juice =
        window.read(|shell| shell.pulse.bluetooth.devices.iter().map(|device| (device.name.clone(), device.percent())).collect::<Vec<_>>());
    assert_eq!(juice.len(), 3);
    assert!(juice.contains(&("Some Buds".to_string(), Some(85))) && juice.contains(&("Old Keyboard".to_string(), None)));
    assert_eq!(window.read(|shell| shell.pulse.bluetooth.worst_level()), baboon_core::pulse::Level::Alert);

    // Thermal details are read only once asked for.
    window.run(baboon_app::Act::Pulse(PulseAct::ToggleThermals));
    window.until("the sensors", |shell| shell.pulse.deck.as_ref().is_some_and(|deck| deck.state().snapshot.thermals.is_some()));
    window.update(|shell, cx| shell.pulse_read(cx));
    window.picture("pulse-deck");
    // The note names the sensor the overview's figure is, and an empty read says why.
    assert!(baboon_app::pulse::thermal_note(Some("CPU Package")).contains("The overview uses cpu package. "));
    assert!(!baboon_app::pulse::thermal_note(None).contains("overview"));
    assert!(baboon_app::pulse::thermal_waiting(false, true).starts_with("Readings are paused"));
    assert_eq!(baboon_app::pulse::thermal_waiting(true, false), "Reading the available sensors…");
    // The window left for another app: the deck stops reading, and starts again on return.
    window.update(|shell, cx| shell.window_activation(false, cx));
    assert!(window.read(|shell| !shell.pulse.showing));
    window.update(|shell, cx| shell.window_activation(true, cx));
    assert!(window.read(|shell| shell.pulse.showing));
    // The ⓘ beside the chip explains the four readings.
    window.run(baboon_app::Act::Popover(Some(baboon_app::indicators::Popover {
        position: gpui::point(gpui::px(300.0), gpui::px(200.0)),
        about: baboon_app::indicators::About::Readings,
    })));
    window.picture("pulse-readings-guide");
    window.run(baboon_app::Act::Popover(None));

    // The menu bar's panel has the three loads, and keeps the deck reading for them while
    // the window is on another page.
    window.run(baboon_app::Act::ShowMainView(MainView::Pods));
    window.until("the deck paused", |shell| shell.pulse.deck.as_ref().is_some_and(|deck| !deck.state().monitoring));
    window.update(|shell, cx| {
        shell.menu_bar.alone = true;
        cx.notify();
    });
    window.run(baboon_app::Act::MenuBar(baboon_app::menubar::MenuBarAct::Section(MainView::PulseDeck)));
    window.run(baboon_app::Act::Tick);
    window.until("the deck reading for the panel", |shell| shell.pulse.deck.as_ref().is_some_and(|deck| deck.state().monitoring));
    window.picture("menubar-pulse");
    window.run(baboon_app::Act::MenuBar(baboon_app::menubar::MenuBarAct::Section(MainView::Pods)));
    window.update(|shell, cx| {
        shell.menu_bar.alone = false;
        cx.notify();
    });
    window.run(baboon_app::Act::Tick);
    window.until("the deck paused again", |shell| shell.pulse.deck.as_ref().is_some_and(|deck| !deck.state().monitoring));
    window.run(baboon_app::Act::ShowMainView(MainView::PulseDeck));

    // The top bar: the deck's clocks after the project, and, once readouts are chosen in
    // Settings, the readings before the zoom; the deck goes on sampling for them when its
    // page is not the one showing.
    use baboon_app::settings::SettingsAct;
    use baboon_core::pulse::Stat;
    window.run(baboon_app::Act::Tick);
    assert_eq!(window.read(|shell| (baboon_app::pulse::bar_faces(shell).len(), baboon_app::pulse::bar_stats(shell).len())), (1, 0));
    window.run(baboon_app::Act::Settings(SettingsAct::Set {
        path: vec!["pulseDeck".into(), "toolbarStats".into()],
        value: json!(["cpu", "memory", "temperature"]),
    }));
    window.run(baboon_app::Act::Settings(SettingsAct::Set {
        path: vec!["pulseDeck".into(), "worldTimeZoneIDs".into()],
        value: json!(["Asia/Tokyo"]),
    }));
    let mut offered = vec![Stat::Cpu, Stat::Memory, Stat::Temperature];
    offered.retain(|stat| stat.offered());
    assert_eq!(window.read(baboon_app::pulse::bar_stats), offered, "a reading this system does not offer stays out of the bar");
    assert_eq!(window.read(|shell| baboon_app::pulse::bar_faces(shell).len()), 2, "the main clock and the pinned city");
    window.run(baboon_app::Act::ShowMainView(MainView::Pods));
    window.run(baboon_app::Act::Tick);
    let before = reads.load(std::sync::atomic::Ordering::SeqCst);
    window.until("a reading for the bar", |_| reads.load(std::sync::atomic::Ordering::SeqCst) > before + 1);
    window.run(baboon_app::Act::Tick);
    assert!(window.read(|shell| shell.pulse.state.snapshot.value(Stat::Cpu).is_some()));
    window.picture("topbar-pulse");
    // With no readout chosen and the page away, nothing is sampled.
    window.run(baboon_app::Act::Settings(SettingsAct::Set { path: vec!["pulseDeck".into(), "toolbarStats".into()], value: json!([]) }));
    window.run(baboon_app::Act::Tick);
    window.until("the deck to rest", |shell| shell.pulse.deck.as_ref().is_some_and(|deck| !deck.state().monitoring));
    window.run(baboon_app::Act::ShowMainView(MainView::PulseDeck));

    // The display's choices are the engine's settings.
    window.run(baboon_app::Act::Pulse(PulseAct::DisplayMenu));
    assert_eq!(window.read(|shell| shell.menu.as_ref().map(|menu| menu.items.len())), Some(8));
    window.run(baboon_app::Act::DismissMenu);
    window.run(baboon_app::Act::Pulse(PulseAct::Refresh(5)));
    window.run(baboon_app::Act::Pulse(PulseAct::ShowSeconds(false)));
    // Nothing holds this Mac awake under test, and the page says so rather than pretending.
    window.run(baboon_app::Act::Pulse(PulseAct::ToggleAwake));
    #[cfg(target_os = "macos")]
    assert_eq!(
        window.read(|shell| (shell.pulse.awake.requested, shell.pulse.awake.message.clone())),
        (false, Some("Keep Awake is not available here.".to_string()))
    );

    // While a speed test runs, the dial shows what is really moving: 1.8 MB/s is 14.4 Mbps,
    // on a dial that tops out at 100.
    window.update(|shell, cx| {
        shell.pulse.speed.running = true;
        shell.pulse.speed.started_at = Some(0.0);
        cx.notify();
    });
    window.picture("pulse-speed-dial");
    window.update(|shell, cx| {
        shell.pulse.speed.running = false;
        shell.pulse.speed.started_at = None;
        cx.notify();
    });

    // Leaving the page stops the readings.
    window.run(baboon_app::Act::ShowMainView(MainView::Pods));
    window.until("the pause", |shell| shell.pulse.deck.as_ref().is_some_and(|deck| !deck.monitoring()));
    std::thread::sleep(std::time::Duration::from_millis(300));
    let paused = reads.load(std::sync::atomic::Ordering::SeqCst);
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), paused, "a hidden page reads nothing");
    let kept = window.state_file(&base);
    assert_eq!(
        (kept["settings"]["pulseDeck"]["refreshSeconds"].as_i64(), kept["settings"]["pulseDeck"]["showSeconds"].as_bool()),
        (Some(5), Some(false))
    );
    window.update(|shell, _| {
        if let Some(deck) = shell.pulse.deck.take() {
            deck.shutdown();
        }
    });
    let _ = std::fs::remove_dir_all(&base);
}

/// A provider's month, made up: a figure a day that rises towards today.
fn burnt(provider: baboon_core::process::Provider, now: f64, scale: i64) -> baboon_core::usage::ProviderUsage {
    use baboon_core::pricing::Tokens;
    use baboon_core::usage::{DayUsage, LimitWindow, ModelUsage, ProjectUsage, ProviderUsage, SessionUsage};
    let today = (now / 86_400.0).floor() * 86_400.0;
    let days = (0..24)
        .map(|back| {
            let amount = scale * (30 - back) * (1 + back % 3);
            let tokens = Tokens { input: amount, cache_read: amount * 6, cache_write: amount / 2, output: amount / 4, reasoning: 0 };
            let model = |name: &str, share: i64| ModelUsage {
                model: name.into(),
                tokens: Tokens {
                    input: tokens.input / share,
                    cache_read: tokens.cache_read / share,
                    cache_write: tokens.cache_write / share,
                    output: tokens.output / share,
                    reasoning: 0,
                },
                requests: 40 / share,
                cost_usd: amount as f64 / 90_000.0 / share as f64,
                unpriced: false,
            };
            DayUsage {
                day: today - back as f64 * 86_400.0,
                tokens,
                requests: 40 + back,
                cost_usd: amount as f64 / 90_000.0,
                models: vec![model("claude-opus-5", 2), model("claude-sonnet-5", 2)],
            }
        })
        .rev()
        .collect();
    ProviderUsage {
        detected: true,
        file_count: 132,
        days,
        sessions: (0..5)
            .map(|index| SessionUsage {
                id: format!("sess-{index}"),
                project: "demo/api".into(),
                title: Some(["Fix the login loop", "Billing export", "Search ranking", "Docs pass", "Review #42"][index].into()),
                last_activity: now - index as f64 * 5_400.0,
                tokens: Tokens { input: 40_000 * scale / 1000, cache_read: 900_000, cache_write: 20_000, output: 12_000, reasoning: 0 },
                requests: 31 - index as i64 * 4,
                cost_usd: 3.4 - index as f64 * 0.5,
                models: vec!["claude-opus-5".into()],
            })
            .collect(),
        projects: vec![
            ProjectUsage {
                name: "demo/api".into(),
                tokens: Tokens { input: 4_000_000, cache_read: 90_000_000, cache_write: 2_000_000, output: 1_200_000, reasoning: 0 },
                requests: 812,
                cost_usd: 96.2,
                sessions: 14,
            },
            ProjectUsage {
                name: "demo/web".into(),
                tokens: Tokens { input: 1_000_000, cache_read: 30_000_000, cache_write: 700_000, output: 400_000, reasoning: 0 },
                requests: 301,
                cost_usd: 31.0,
                sessions: 6,
            },
        ],
        limits: vec![
            LimitWindow {
                id: "five_hour".into(),
                label: "5-hour session".into(),
                percent_used: 38.0,
                resets_at: Some(now + 7_800.0),
                detail: None,
            },
            LimitWindow {
                id: "seven_day".into(),
                label: "Weekly, all models".into(),
                percent_used: 81.0,
                resets_at: Some(now + 200_000.0),
                detail: None,
            },
        ],
        plan_name: Some("Max".into()),
        scanned_at: now,
        ..ProviderUsage::new(provider)
    }
}

#[test]
fn silicon_burn_shows_the_overview_and_a_provider_and_takes_its_choices() {
    use baboon_app::burn::BurnAct;
    use baboon_core::process::Provider;
    use baboon_core::usage::{Calendar, HistoryWindow, Page, ProviderUsage};
    // Noon UTC on a fixed day, and a fixed calendar, so the picture is the same everywhere.
    let now = 1_795_000_000.0_f64 - 1_795_000_000.0_f64 % 86_400.0 + 43_200.0;
    let mut window = Driven::open(1400.0, 1000.0, fixture("cursor-dark", ProjectScope::Current), move |shell| {
        shell.selection.main_view = MainView::SiliconBurn;
        shell.burn.now = Some(now);
        shell.burn.calendar = Calendar::Fixed(0);
        shell.burn.generated_at = now - 240.0;
        shell.burn.providers = vec![
            burnt(Provider::Codex, now, 300_000),
            burnt(Provider::ClaudeCode, now, 1_400_000),
            ProviderUsage::new(Provider::Droid),
            ProviderUsage::new(Provider::Crush),
        ];
    });
    window.picture("burn-overview");
    let today = window.read(|shell| baboon_core::usage::totals(&shell.burn.combined_days(), 1, shell.burn.now(), shell.burn.calendar));
    assert_eq!(today.tokens.total(), (300_000 + 1_400_000) * 30 * 7 + (300_000 + 1_400_000) * 30 / 2 + (300_000 + 1_400_000) * 30 / 4);
    // A provider's own page.
    window.run(baboon_app::Act::Burn(BurnAct::Show(Page::Provider(Provider::ClaudeCode))));
    assert_eq!(window.read(|shell| shell.burn.settings.page), Page::Provider(Provider::ClaudeCode));
    window.picture("burn-claude");
    // One that has never run here says so.
    window.run(baboon_app::Act::Burn(BurnAct::Show(Page::Provider(Provider::Droid))));
    window.picture("burn-not-installed");
    // The window of days is a choice, and switching a provider off takes it out of the count
    // and off its own page.
    window.run(baboon_app::Act::Burn(BurnAct::Window(HistoryWindow::Week)));
    assert_eq!(window.read(|shell| shell.burn.settings.window), HistoryWindow::Week);
    window.run(baboon_app::Act::Burn(BurnAct::Show(Page::Provider(Provider::Codex))));
    window.run(baboon_app::Act::Burn(BurnAct::Enable { provider: Provider::Codex, enabled: false }));
    assert_eq!(
        window.read(|shell| (shell.burn.settings.page, shell.burn.providers.len(), shell.burn.settings.is_enabled(Provider::Codex))),
        (Page::Overview, 3, false)
    );
    let mut light = Driven::open(1400.0, 1000.0, fixture("paper", ProjectScope::Current), move |shell| {
        shell.selection.main_view = MainView::SiliconBurn;
        shell.burn.now = Some(now);
        shell.burn.calendar = Calendar::Fixed(0);
        shell.burn.generated_at = now;
        shell.burn.providers = vec![burnt(Provider::ClaudeCode, now, 1_400_000)];
    });
    light.picture("burn-overview-light");
}

#[test]
fn silicon_burn_reads_the_logs_under_the_engines_home_and_keeps_the_scan() {
    use baboon_app::burn::BurnAct;
    use baboon_core::process::Provider;
    use baboon_core::usage::{HistoryWindow, Page};
    let (api, base) = live_project("burn");
    let home = base.join("home");
    // A made-up Claude Code log, written a moment ago.
    let stamp =
        String::from_utf8(std::process::Command::new("/bin/date").args(["-u", "+%Y-%m-%dT%H:%M:%SZ"]).output().unwrap().stdout).unwrap();
    let stamp = stamp.trim();
    let folder = home.join(".claude/projects/-work-demo");
    std::fs::create_dir_all(&folder).unwrap();
    let line = |request: &str, input: i64| {
        format!(
            r#"{{"type":"assistant","timestamp":"{stamp}","requestId":"{request}","message":{{"id":"msg_{request}","model":"claude-opus-5","usage":{{"input_tokens":{input},"cache_read_input_tokens":1000,"output_tokens":50}}}}}}"#
        )
    };
    std::fs::write(folder.join("sess-a.jsonl"), format!("{}\n{}\n{}\n", line("req_1", 100), line("req_1", 100), line("req_2", 300)))
        .unwrap();
    let mut window = Driven::open_live(1400.0, 900.0, api);
    window.run(baboon_app::Act::ShowMainView(MainView::SiliconBurn));
    window.until("the scan", |shell| !shell.burn.scanning && !shell.burn.is_old());
    let claude = window.read(|shell| shell.burn.provider(Provider::ClaudeCode));
    assert!(claude.detected);
    assert_eq!(claude.file_count, 1);
    // One call written twice is one call.
    assert_eq!((claude.days.len(), claude.days[0].requests, claude.days[0].tokens.total()), (1, 2, 100 + 300 + 2000 + 100));
    assert!(!window.read(|shell| shell.burn.provider(Provider::Codex)).detected);
    // The scan is kept beside the state, and the choices in the settings.
    assert!(baboon_core::usage::Snapshot::path(&home).exists());
    window.run(baboon_app::Act::Burn(BurnAct::Show(Page::Provider(Provider::ClaudeCode))));
    window.run(baboon_app::Act::Burn(BurnAct::Window(HistoryWindow::Quarter)));
    window.until("the longer window", |shell| !shell.burn.scanning && shell.burn.settings.window == HistoryWindow::Quarter);
    window.run(baboon_app::Act::Burn(BurnAct::Enable { provider: Provider::Droid, enabled: false }));
    window.settle();
    window.until("the settings to be kept", {
        let home = home.clone();
        move |_| {
            let state: serde_json::Value = serde_json::from_slice(&std::fs::read(home.join("state.json")).unwrap()).unwrap();
            let settings = &state["settings"];
            settings["aiHistoryWindow"] == 90
                && settings["siliconBurnPage"] == "claudeCode"
                && settings["disabledAIProviders"] == json!(["droid"])
        }
    });
    window.picture("burn-live");

    // The same choices in Settings → Silicon Burn, with where each provider's logs are.
    assert_eq!(
        baboon_app::burn::provider_detail(&window.read(|shell| shell.burn.provider(Provider::ClaudeCode))),
        "~/.claude/projects · 1 files in window"
    );
    window.run(baboon_app::Act::Settings(baboon_app::settings::SettingsAct::Open(Some(baboon_core::settings_catalog::Tab::SiliconBurn))));
    window.run(baboon_app::Act::Burn(BurnAct::Limits(false)));
    window.until("the limits choice to be kept", {
        let home = home.clone();
        move |shell| {
            let state: serde_json::Value = serde_json::from_slice(&std::fs::read(home.join("state.json")).unwrap()).unwrap();
            !shell.burn.scanning && state["settings"]["claudeLimitsEnabled"] == json!(false)
        }
    });
    window.picture("settings-burn");
    let _ = std::fs::remove_dir_all(&base);
}

/// The fixture's pods turned into the Repositories page's listing: each repository with a
/// main checkout and the pods' worktrees of it.
fn with_repositories(mut snapshot: Snapshot) -> Snapshot {
    use baboon_core::repos_page::{Entry, RepoGroup};
    let mut repos = Vec::new();
    for group in &snapshot.groups {
        let mut names: Vec<String> = group.pods.iter().flat_map(|pod| &pod.members).map(|member| member.repo_name.clone()).collect();
        names.sort();
        names.dedup();
        let entries: Vec<Entry> = names
            .iter()
            .map(|name| {
                let main = Worktree {
                    repo_name: name.clone(),
                    path: format!("{}/{name}", group.project.root_path),
                    head: "0123456789abcdef".into(),
                    branch: Some("main".into()),
                    is_main: true,
                    is_locked: false,
                    is_prunable: false,
                    is_repository: true,
                };
                let members = group
                    .pods
                    .iter()
                    .flat_map(|pod| &pod.members)
                    .filter(|member| &member.repo_name == name)
                    .map(|member| member.worktree.clone());
                Entry {
                    repo: serde_json::from_value(json!({ "name": name, "pinned": name == "web" })).unwrap(),
                    worktrees: std::iter::once(main).chain(members).collect(),
                }
            })
            .collect();
        for worktree in entries.iter().flat_map(|entry| &entry.worktrees) {
            snapshot.worktrees.insert(worktree.path.clone(), worktree.clone());
        }
        let dirty = entries
            .iter()
            .flat_map(|entry| &entry.worktrees)
            .filter(|worktree| baboon_core::repos_page::is_dirty(worktree, &snapshot.statuses))
            .count();
        repos.push(RepoGroup { project: group.project.clone(), entries, dirty, local_only: ["worker".to_string()].into() });
    }
    snapshot.repos = repos;
    snapshot
}

#[test]
fn the_repositories_page_lists_worktrees_filters_them_and_opens_one() {
    use baboon_app::repos::ReposAct;
    let snapshot = with_repositories(fixture("cursor-dark", ProjectScope::Current));
    let path = snapshot.groups[0].pods[0].members[0].worktree.path.clone();
    let mut window = Driven::open(1400.0, 900.0, snapshot, |shell| shell.selection.main_view = MainView::Repos);
    window.picture("repos");
    // Dirty only: the two worktrees with uncommitted changes, both in api.
    window.run(baboon_app::Act::Repos(ReposAct::ToggleDirtyOnly));
    let listed = |shell: &Shell| {
        baboon_core::repos_page::filtered(&shell.snapshot.repos, &shell.snapshot.statuses, shell.repos_dirty_only, &shell.search)
            .iter()
            .flat_map(|group| group.entries.iter().map(|entry| (entry.repo.name.clone(), entry.worktrees.len())))
            .collect::<Vec<_>>()
    };
    assert_eq!(window.read(listed), [("api".to_string(), 2)]);
    window.picture("repos-dirty-only");
    window.run(baboon_app::Act::Repos(ReposAct::ToggleDirtyOnly));
    assert_eq!(window.read(listed).iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["web", "api", "worker"], "pinned first");
    // Removing is asked first, with the branch as the second way.
    window.run(baboon_app::Act::Repos(ReposAct::AskDelete { path: path.clone() }));
    assert_eq!(window.read(|shell| shell.menu.as_ref().map(|menu| menu.items.len())), Some(3));
    window.run(baboon_app::Act::DismissMenu);
    // A row opens the worktree's Workbench.
    window.run(baboon_app::Act::OpenWorktree { path: path.clone() });
    assert_eq!(window.read(|shell| shell.selection.workbench.clone()), Some(Target::Worktree { path }));
    // Every project: each under its own head.
    let mut all = Driven::open(1400.0, 900.0, with_repositories(fixture("github-light", ProjectScope::All)), |shell| {
        shell.selection.main_view = MainView::Repos
    });
    all.picture("repos-all-projects");
}

/// With every project on show nothing is folded away: another project's pod is a click from
/// its Workbench, and the project being worked in stays the selected one.
#[test]
fn another_projects_pod_opens_in_one_click_and_the_selected_project_stays() {
    let mut snapshot = fixture("cursor-dark", ProjectScope::All);
    let current = snapshot.selected_project;
    let mut side = snapshot.groups.remove(1);
    assert_ne!(Some(side.project.id), current);
    let spike = side.pods[0].clone();
    // More of them than two rows hold.
    side.pods = (1..=8)
        .map(|number| {
            let mut pod = spike.clone();
            pod.slug = format!("spike-{number}");
            if let Some(record) = &mut pod.record {
                record.slug = pod.slug.clone();
                record.name = format!("Spike {number}");
            }
            pod
        })
        .collect();
    let project_id = side.project.id;
    snapshot.groups.insert(0, side);
    snapshot.sort = baboon_core::pods_page::PodSort::Name;
    let mut window = Driven::open(1400.0, 1000.0, snapshot, |_| {});
    window.picture("pods-another-project");
    // The third row's first tile, on its name.
    window.click(80.0, 723.0);
    assert_eq!(window.read(|shell| shell.selection.workbench.clone()), Some(Target::Pod { project_id, slug: "spike-7".into() }));
    assert_eq!(window.read(|shell| shell.snapshot.selected_project), current);
}

#[test]
fn the_repositories_bar_and_rows_fit_a_narrow_window() {
    let mut window = Driven::open(760.0, 600.0, with_repositories(fixture("baboon-classic", ProjectScope::Current)), |shell| {
        shell.selection.main_view = MainView::Repos
    });
    window.picture("repos-narrow");
}

/// The pages' Cursor buttons wear Cursor's own icon, read once and off the window's thread. A
/// Cursor that is not where the settings say is never asked for its picture, and its button
/// keeps the plain glyph.
#[test]
fn a_tiles_buttons_wear_the_icons_of_the_apps_they_open() {
    for installed in [true, false] {
        let (mut api, base) = live_project(if installed { "icons" } else { "no-icons" });
        api.call_tool("create_pod", json!({ "name": "one" }).as_object().unwrap()).unwrap();
        let there = made_up_app(&base, "Editor", "test.editor");
        let path = if installed { there } else { base.join("Gone.app").to_string_lossy().into_owned() };
        api.engine.set_setting(&["cursorAppPath"], json!(path));
        let mut window = Driven::open_live(1000.0, 500.0, api);
        window.until("the pod", |shell| shell.snapshot.pods_in_scope() == 1);
        window.update(|shell, cx| {
            shell.app_icons.reader = Some(std::sync::Arc::new(|_| {
                Some(
                    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="14" fill="#f5b301"/></svg>"##
                        .to_vec(),
                )
            }));
            shell.look_for_opening_apps(cx);
        });
        window.until("the terminals, asked for after Cursor", |shell| shell.terminals.is_some());
        if installed {
            let path = path.clone();
            window.until("Cursor's icon", move |shell| shell.app_icons.image(&path).is_some());
            window.hover(200.0, 265.0);
            window.picture("pods-app-icons");
            // A pod's own page wears them too: its head, its repository's row and its card.
            let project_id = window.read(|shell| shell.snapshot.projects[0].id);
            let slug = window.read(|shell| shell.snapshot.groups[0].pods[0].slug.clone());
            let target = Target::Pod { project_id, slug };
            window.update(move |shell, cx| {
                let app = shell.terminals.as_ref().and_then(|choices| choices.apps.first()).map(|app| app.bundle_id.clone());
                if let Some(choices) = &mut shell.terminals {
                    choices.default = app;
                }
                shell.selection.activate_workbench(&target);
                cx.notify();
            });
            window.settle();
            let drawn = window.shot();
            window.picture("workbench-app-icons");
            let worn = |x: std::ops::Range<u32>, y: std::ops::Range<u32>| {
                let scale = drawn.width() / 1000;
                x.flat_map(|x| y.clone().map(move |y| (x * scale, y * scale)))
                    .filter(|(x, y)| drawn.get_pixel(*x, *y).0[..3] == [0xF5, 0xB3, 0x01])
                    .count()
            };
            assert!(worn(500..1000, 80..136) > 100, "the head's Cursor and Terminal");
            assert!(worn(0..360, 136..500) > 100, "the sidebar's Cursor");
            assert!(worn(361..1000, 136..500) > 100, "the card's Cursor and Terminal");
        }
        assert_eq!(window.read(|shell| shell.app_icons.cursor.clone()), installed.then_some(path));
        let _ = std::fs::remove_dir_all(&base);
    }
}

/// The Projects dropdown stays open until something is picked, shows one project or all of them,
/// and leads to the sheet where projects are edited and taken off the list.
#[test]
fn the_projects_dropdown_stays_open_picks_one_or_all_and_leads_to_managing_them() {
    use baboon_app::projects::ProjectsAct;
    let act = |act| baboon_app::Act::Projects(act);
    let (mut api, base) = live_project("projects");
    std::fs::create_dir_all(base.join("second")).unwrap();
    let first = api.engine.selected_project().unwrap().id;
    let second = api.engine.add_project("Second", base.join("second").to_str().unwrap());
    api.engine.select_project(first);
    api.refresh();
    let mut window = Driven::open_live(1400.0, 900.0, api);
    window.until("both projects", |shell| shell.snapshot.projects.len() == 2);

    // Open, it is still there after the app's beat, which comes every few seconds.
    window.run(act(ProjectsAct::Menu));
    window.run(baboon_app::Act::Tick);
    window.settle();
    assert!(window.read(|shell| shell.projects.shown()));
    window.picture("projects-dropdown");
    window.keys("escape");
    assert!(!window.read(|shell| shell.projects.shown()));

    window.run(act(ProjectsAct::Pick(None)));
    window.until("every project", |shell| shell.snapshot.scope == ProjectScope::All && !shell.projects.shown());
    assert_eq!(window.read(|shell| baboon_app::projects::showing(&shell.snapshot)), ProjectScope::All.title());
    window.run(act(ProjectsAct::Pick(Some(second))));
    window.until("the second project", move |shell| {
        shell.snapshot.scope == ProjectScope::Current && shell.snapshot.selected_project == Some(second)
    });
    window.settle();
    window.ask(move |api| assert_eq!(api.engine.selected_project().map(|project| project.id), Some(second)));

    // Managing: a removal is asked about first, and can be kept from.
    window.run(act(ProjectsAct::Manage));
    window.picture("projects-manage");
    window.run(act(ProjectsAct::AskRemove(second)));
    window.picture("projects-manage-remove");
    window.run(act(ProjectsAct::Keep));
    assert_eq!(window.read(|shell| shell.snapshot.projects.len()), 2);
    window.run(act(ProjectsAct::AskRemove(second)));
    window.run(act(ProjectsAct::Remove(second)));
    window.until("the project to go", move |shell| shell.snapshot.projects.iter().all(|project| project.id != second));
    assert!(base.join("second").is_dir(), "its folder is not touched");
    window.run(act(ProjectsAct::Done));
    assert!(!window.read(|shell| shell.projects.shown()));
    let _ = std::fs::remove_dir_all(&base);
}

fn render(name: &str, width: f32, height: f32, snapshot: Snapshot, prepare: impl FnOnce(&mut Shell) + 'static) {
    Driven::open(width, height, snapshot, prepare).picture(name);
}

/// Where the bar has folded the filter to its glyph, asking for it opens the field: what is
/// typed next goes into it, not nowhere.
#[test]
fn a_folded_filter_opens_to_be_typed_in_and_folds_again() {
    // A Mac's bar has more room: the window's own buttons are smaller, and no menu button.
    let width = if cfg!(target_os = "macos") { 780.0 } else { 960.0 };
    let mut window = Driven::open(width, 820.0, fixture("cursor-dark", ProjectScope::Current), |_| {});
    let folded =
        |window: &mut Driven| window.read(|shell| !shell.filter_open && baboon_app::topbar::layout(shell, width).filter_width().is_none());
    assert!(folded(&mut window), "narrow enough for the glyph alone");
    window.keys("cmd-f");
    window.type_text("billing");
    assert_eq!(window.read(|shell| shell.search.clone()), "billing");
    window.picture("filter-folded-open");
    window.keys("escape");
    assert!(folded(&mut window));
}

#[test]
fn typing_in_the_filter_narrows_the_pods_and_escape_clears_it() {
    let mut window = Driven::open(1280.0, 820.0, fixture("cursor-dark", ProjectScope::Current), |_| {});
    window.keys("cmd-f");
    window.type_text("billing x");
    window.keys("backspace backspace");
    assert_eq!(window.read(|shell| shell.search.clone()), "billing");
    window.picture("pods-filtered");
    // Word and line keys.
    window.type_text(" export");
    window.keys("alt-backspace");
    assert_eq!(window.read(|shell| shell.search.clone()), "billing ");
    window.keys("cmd-a");
    window.type_text("zzz");
    assert_eq!(window.read(|shell| shell.search.clone()), "zzz");
    window.picture("pods-filter-no-match");
    window.keys("escape");
    assert_eq!(window.read(|shell| shell.search.clone()), "");
}

#[test]
fn a_projects_own_menu_starts_things_in_it_and_makes_it_current_first() {
    let snapshot = fixture("cursor-dark", ProjectScope::All);
    assert!(snapshot.projects.len() > 1, "the fixture has more than one project");
    let current = snapshot.selected_project.unwrap();
    let other = snapshot.projects.iter().find(|project| project.id != current).unwrap().clone();
    let mut window = Driven::open(1280.0, 820.0, snapshot, |_| {});
    let titles = |window: &mut Driven, id: uuid::Uuid| {
        window.update(move |shell, _| {
            let project = shell.snapshot.project(id).unwrap().clone();
            baboon_app::pod_menu::project(shell, &project).iter().map(|item| item.title().to_string()).collect::<Vec<_>>()
        })
    };
    // The current project: nothing to switch to.
    let here = titles(&mut window, current);
    assert!(here[0].starts_with("New Pod in “") && here[3] == "Routines", "{here:?}");
    assert!(!here.iter().any(|title| title.starts_with("Switch to")), "{here:?}");
    assert!(here.iter().any(|title| title == "Reveal Root in Finder") && here.last().unwrap().starts_with("Remove “"), "{here:?}");
    // Another project offers the switch, and a sheet about it makes it current on the way.
    let there = titles(&mut window, other.id);
    assert!(there.contains(&format!("Switch to “{}”", other.name)), "{there:?}");
    let new_repository = window.update(move |shell, _| {
        let project = shell.snapshot.project(other.id).unwrap().clone();
        match &baboon_app::pod_menu::project(shell, &project)[1] {
            baboon_app::menu::MenuItem::Action { act, .. } => act.clone(),
            _ => panic!("New Repository is an action"),
        }
    });
    window.run(new_repository);
    assert_eq!(window.read(|shell| shell.snapshot.selected_project), Some(other.id));
    assert!(window.read(|shell| shell.repo_sheet.is_some()), "the New Repository sheet, on the project just made current");
}

#[test]
fn jump_to_anything_finds_a_page_a_pod_a_theme_and_an_action_from_the_keys() {
    let snapshot = fixture("cursor-dark", ProjectScope::Current);
    let project = snapshot.projects[0].id;
    let mut window = Driven::open(1280.0, 820.0, snapshot, |_| {});
    let titles = |shell: &Shell| -> Vec<(String, Vec<String>)> {
        let jump = shell.jump.as_ref().unwrap();
        jump.listed("")
            .into_iter()
            .map(|(section, commands)| (section.title().to_string(), commands.iter().map(|c| c.title.clone()).collect()))
            .collect()
    };

    // ⌘P opens it; at rest it lists where to go, the pods and the actions.
    window.keys("cmd-p");
    let resting = window.read(titles);
    let heads: Vec<&str> = resting.iter().map(|(head, _)| head.as_str()).collect();
    assert_eq!(heads, ["Go to", "Pods", "Actions"], "{resting:?}");
    window.picture("jump");

    // A page by a few letters, and Return.
    window.type_text("burn");
    window.picture("jump-burn");
    window.keys("enter");
    assert!(window.read(|shell| shell.jump.is_none()));
    assert_eq!(window.read(|shell| shell.selection.main_view), MainView::SiliconBurn);

    // A pod by its name: its Workbench opens.
    window.keys("cmd-p");
    window.type_text("fix login");
    window.keys("enter");
    assert_eq!(window.read(|shell| shell.selection.workbench.clone()), Some(Target::Pod { project_id: project, slug: "fix-login".into() }));

    // In a pod the list begins with what can be done here; an action runs on the panes.
    window.keys("cmd-p");
    let here = window.read(titles);
    assert_eq!(here[0].0, "This pod", "{here:?}");
    window.picture("jump-in-a-pod");
    window.type_text("split right");
    window.keys("enter");
    assert!(window.read(|shell| shell.selection.layout.is_split()));

    // The arrows move the selection round the list; Esc puts the panel away and changes nothing.
    window.keys("cmd-p");
    window.keys("down down up");
    assert_eq!(window.read(|shell| shell.jump.as_ref().unwrap().selected), 1);
    window.keys("up up");
    let count: usize = window.read(titles).iter().map(|(_, commands)| commands.len()).sum();
    assert_eq!(window.read(|shell| shell.jump.as_ref().unwrap().selected), count - 1, "it wraps");
    // Wrapped to the last row, the list has scrolled down to it.
    window.settle();
    assert!(window.read(|shell| f32::from(shell.jump.as_ref().unwrap().scroll.offset().y)) < 0.0, "the last row is brought into view");
    window.picture("jump-last-row");
    // Each worktree of the tab has a colour of its own.
    let tints = window.read(|shell| {
        let target = shell.selection.workbench.clone().unwrap();
        baboon_app::workbench::worktrees(&shell.snapshot, &target)
            .iter()
            .map(|worktree| baboon_app::jump::worktree_tint(shell, &worktree.path))
            .collect::<Vec<_>>()
    });
    assert!(tints.len() > 1 && tints[0] != tints[1], "{tints:?}");
    window.keys("escape");
    assert!(window.read(|shell| shell.jump.is_none()));

    // A theme by its name.
    window.keys("cmd-p");
    window.type_text("midnight");
    window.keys("enter");
    assert_eq!(window.read(|shell| shell.snapshot.theme_id.clone()), "midnight");
}

#[test]
fn keys_zoom_switch_pages_and_walk_the_tabs() {
    let snapshot = fixture("cursor-dark", ProjectScope::Current);
    let project = snapshot.projects[0].id;
    let mut window = Driven::open(1280.0, 820.0, snapshot, move |shell| {
        shell.selection.activate_workbench(&Target::Pod { project_id: project, slug: "fix-login".into() });
        shell.selection.show_all_pods();
    });
    window.keys("cmd-=");
    assert!(window.read(|shell| shell.snapshot.zoom) > 1.0);
    window.keys("cmd-0");
    assert_eq!(window.read(|shell| shell.snapshot.zoom), 1.0);
    window.keys("cmd-2");
    assert_eq!(window.read(|shell| shell.selection.main_view), MainView::Repos);
    window.keys("cmd-1");
    window.keys("cmd-shift-]");
    assert!(window.read(|shell| shell.selection.workbench.is_some()), "All, then the first open tab");
    window.keys("cmd-shift-]");
    assert!(window.read(|shell| shell.selection.workbench.is_none()), "and round to All again");
    window.keys("cmd-shift-[ cmd-shift-w");
    assert!(window.read(|shell| shell.selection.open.is_empty() && shell.selection.workbench.is_none()));
}

#[test]
fn clicks_open_a_pod_switch_scope_and_pick_from_a_menu() {
    let mut window = Driven::open(1280.0, 820.0, fixture("cursor-dark", ProjectScope::Current), |_| {});
    // "All projects" in the scope bar.
    window.click(166.0, 98.0);
    assert_eq!(window.read(|shell| shell.snapshot.scope), ProjectScope::All);
    window.click(70.0, 98.0);
    assert_eq!(window.read(|shell| shell.snapshot.scope), ProjectScope::Current);
    // The pointer rested on the Settings gear: a tooltip says what it is and its key.
    window.hover(1252.0, 22.0);
    window.picture("tooltip");
    // The sort menu: open it, pick the second entry.
    window.click(1030.0, 98.0);
    assert!(window.read(|shell| shell.menu.is_some()));
    window.picture("pods-sort-menu");
    window.click(1060.0, 136.0);
    assert!(window.read(|shell| shell.menu.is_none()));
    assert_eq!(window.read(|shell| shell.snapshot.sort), PodSort::Name);
    // A tile's name opens the pod in a tab.
    window.click(200.0, 226.0);
    assert!(window.read(|shell| matches!(&shell.selection.workbench, Some(Target::Pod { slug, .. }) if slug == "fix-login")));
    window.picture("workbench-placeholder");
    // And the All tab goes back.
    window.click(40.0, 60.0);
    assert!(window.read(|shell| shell.selection.workbench.is_none() && shell.selection.open.len() == 1));
}

/// Each kind of art a theme can carry is drawn behind the page: dots, ribbons, scanlines, and
/// the sun over its grid.
#[test]
fn every_kind_of_theme_art_is_drawn_behind_the_page() {
    use baboon_core::themes::Art;
    let mut kinds = std::collections::BTreeSet::new();
    for id in ["paper", "aurora", "phosphor", "synthwave"] {
        let theme = baboon_core::themes::find(id).unwrap();
        for art in theme.art {
            kinds.insert(match art {
                Art::Blobs(_) => "blobs",
                Art::Aurora(_) => "aurora",
                Art::Synthwave => "synthwave",
                Art::Scanlines(_) => "scanlines",
                Art::Dots(_) => "dots",
            });
        }
        let mut window = Driven::open(1200.0, 760.0, fixture(id, ProjectScope::Current), |_| {});
        window.picture(&format!("art-{id}"));
    }
    assert!(["aurora", "dots", "scanlines", "synthwave"].iter().all(|kind| kinds.contains(kind)), "{kinds:?}");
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

/// A Claude Code log with one finished turn in a disposable home, written an hour ago.
fn finished_claude_session(home: &std::path::Path, root: &str, id: &str, prompt: &str) -> std::path::PathBuf {
    let folder = home.join(".claude/projects").join(baboon_core::sessions::claude_project_folder(root));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join(format!("{id}.jsonl"));
    let lines = [
        format!(r#"{{"type":"user","cwd":"{root}","timestamp":"2026-09-28T02:41:52Z","message":{{"content":"{prompt}"}}}}"#),
        format!(
            r#"{{"type":"assistant","timestamp":"2026-09-28T02:42:52.000Z","requestId":"req_{id}","message":{{"model":"claude-opus-5","stop_reason":"end_turn","content":[{{"type":"text","text":"Done, and a little padding so the log is past the size a real one always is."}}],"usage":{{"input_tokens":10,"cache_creation_input_tokens":0,"cache_read_input_tokens":1000,"output_tokens":50}}}}}}"#
        ),
    ];
    std::fs::write(&file, lines.join("\n") + "\n").unwrap();
    let at = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::File::options().write(true).open(&file).unwrap().set_modified(at).unwrap();
    file
}

#[test]
fn a_session_is_deleted_after_a_question_and_moved_to_the_terminal_app_from_its_row() {
    use baboon_app::session_acts::SessionAct;
    use baboon_app::sheets::{Sheet, SheetAct};
    let (mut api, base) = live_project("session-acts");
    let (home, root) = (base.join("home"), base.join("proj/api").to_string_lossy().to_string());
    let id = "0f0e0d0c-1111-4222-8333-444455556666";
    let other = "0f0e0d0c-1111-4222-8333-777788889999";
    let log = finished_claude_session(&home, &root, id, "Tidy the importer");
    let kept = finished_claude_session(&home, &root, other, "Another piece of work");
    // What the CLI wrote beside the transcript goes with it; its memory does not.
    let folder = log.parent().unwrap().to_path_buf();
    std::fs::create_dir_all(folder.join(id).join("subagents")).unwrap();
    std::fs::write(folder.join(id).join("subagents/agent-1.jsonl"), "x".repeat(4000)).unwrap();
    std::fs::create_dir_all(folder.join("memory")).unwrap();
    std::fs::write(folder.join("memory/MEMORY.md"), "- kept\n").unwrap();
    let app = |bundle: &str, name: &str| baboon_core::terminals::TerminalApp {
        bundle_id: bundle.into(),
        name: name.into(),
        path: format!("/Applications/{name}.app"),
        opens_as_tabs: false,
    };
    api.terminals = Some(vec![app("com.example.swift-term", "SwiftTerm"), app("com.example.plain", "Plain Terminal")]);
    api.refresh_activity(true);
    let key = api.session(&api.sessions_at(&root).iter().find(|one| one.session_id == id).unwrap().id()).unwrap().id();
    // The question says what goes and how much it is; nothing has gone yet.
    let (title, detail) = api.session_deletion_offer(&key).unwrap();
    assert_eq!(title, "Delete “Tidy the importer”?");
    assert!(detail.starts_with("Its Claude Code transcript and the folder beside it — "), "{detail}");
    assert!(detail.contains("not its memory, its settings, its credentials or its command history"));
    assert_eq!(api.session_deletion_offer("nobody"), Err("That session is no longer listed.".into()));

    let mut window = Driven::open_live(1400.0, 900.0, api);
    let wanted = key.clone();
    window.until("the sessions are listed", move |shell| shell.session(&wanted).is_some());
    // Its row's menu offers the terminal app and the delete.
    let session = window.read(|shell| shell.session(&key).unwrap());
    let titles: Vec<String> = baboon_app::session_acts::menu(&session).iter().map(|item| item.title().to_string()).collect();
    assert_eq!(
        titles,
        [
            "Continue in Baboon.sh",
            "",
            "Open in Terminal App",
            "Continue in Cursor",
            "Copy Resume Command",
            "",
            "Reveal Working Folder in Finder",
            "Reveal Transcript in Finder",
            "Copy Transcript Path",
            "",
            "Delete Session…"
        ]
    );
    // This window drives no Cursor: asked to continue there, it says so and nothing is lost.
    window.run(baboon_app::Act::Session(SessionAct::ContinueInCursor(key.clone())));
    window.until("the refusal", |shell| matches!(&shell.sheet, Some(Sheet::Question(question)) if question.title.contains("Cursor")));
    // Folders too: a button that does nothing says nothing about why.
    window.update(|shell, _| shell.sheet = None);
    window.run(baboon_app::Act::OpenInCursor(vec!["/w/main".into()]));
    window.until(
        "the refusal for folders",
        |shell| matches!(&shell.sheet, Some(Sheet::Question(question)) if question.title.contains("Cursor")),
    );
    window.run(baboon_app::Act::Sheet(SheetAct::Submit));

    // No default terminal yet: the chooser asks, and the command runs in the one picked.
    window.run(baboon_app::Act::Session(SessionAct::PopOut(key.clone())));
    window.until("the chooser is up", |shell| matches!(&shell.sheet, Some(Sheet::Terminal(chooser)) if chooser.command.is_some()));
    window.picture("session-popout-chooser");
    window.run(baboon_app::Act::Sheet(SheetAct::Submit));
    window.until("the sheet is gone", |shell| shell.sheet.is_none());
    window.engine_until("the command is handed over", |api| api.launched.len() == 1);
    let launched = window.ask(|api| api.launched.clone());
    assert_eq!(launched.len(), 1);
    // The folder is the session's own, as its log names it.
    assert!(root.ends_with(launched[0].1.as_str()), "{}", launched[0].1);
    assert_eq!(launched[0].2, "com.example.swift-term");
    assert!(launched[0].0.contains(id), "{}", launched[0].0);
    // The choice was kept: the next one goes straight there.
    window.run(baboon_app::Act::Session(SessionAct::PopOut(key.clone())));
    window.until("handed over again", |shell| shell.sheet.is_none());
    window.engine_until("the command is handed over again", |api| api.launched.len() == 2);
    let count = window.ask(|api| api.launched.len());
    assert_eq!(count, 2);

    // Deleting asks first, in a sheet; Cancel leaves everything.
    window.run(baboon_app::Act::Open { page: baboon_core::panes::Page::Agent { id: key.clone() }, beside: false });
    window.run(baboon_app::Act::Session(SessionAct::AskDelete(key.clone())));
    window.until("the question is asked", |shell| matches!(&shell.sheet, Some(Sheet::Question(question)) if question.destructive));
    window.picture("session-delete-question");
    window.run(baboon_app::Act::Sheet(SheetAct::Dismiss));
    assert!(log.exists() && window.read(|shell| shell.sheet.is_none()));
    window.run(baboon_app::Act::Session(SessionAct::AskDelete(key.clone())));
    window.until("the question is asked", |shell| matches!(&shell.sheet, Some(Sheet::Question(_))));
    window.run(baboon_app::Act::Sheet(SheetAct::Submit));
    let gone = key.clone();
    window.until("the session is gone", move |shell| shell.session(&gone).is_none());
    assert!(!log.exists() && !folder.join(id).exists(), "the transcript and its folder go");
    assert!(kept.exists() && folder.join("memory/MEMORY.md").exists(), "another session and the memory stay");
    // No pane is left on a conversation that is not there.
    let pages = window.read(|shell| shell.selection.layout_for(None).focused_page());
    assert_ne!(pages, baboon_core::panes::Page::Agent { id: key.clone() });
    // Asking about one that has gone says so, as a message with one button.
    window.run(baboon_app::Act::Session(SessionAct::AskDelete(key.clone())));
    window.until("the refusal is said", |shell| matches!(&shell.sheet, Some(Sheet::Question(question)) if question.act.is_none()));
    assert_eq!(
        window.read(|shell| match &shell.sheet {
            Some(Sheet::Question(question)) => question.title.clone(),
            _ => String::new(),
        }),
        "That session is no longer listed."
    );
    let _ = std::fs::remove_dir_all(base);
}

/// Holds nothing awake: it records what it was asked to hold.
#[cfg(target_os = "macos")]
struct RecordingAwake(Arc<std::sync::Mutex<Vec<Held>>>);

/// What was asked to be held: the display too or not (none lets go), and for how long.
#[cfg(target_os = "macos")]
type Held = (Option<bool>, Option<f64>);

#[cfg(target_os = "macos")]
impl baboon_core::system::AwakeDriving for RecordingAwake {
    fn replace(&mut self, display: Option<bool>, timeout: Option<f64>) -> Result<(), String> {
        self.0.lock().unwrap().push((display, timeout));
        Ok(())
    }

    fn power(&mut self) -> baboon_core::pulse::PowerReading {
        baboon_core::pulse::PowerReading::default()
    }
}

#[cfg(target_os = "macos")]
#[test]
fn the_cup_keeps_the_mac_awake_from_the_top_bar_and_the_panel_with_the_tab_off() {
    use baboon_app::pulse::PulseAct;
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let driver = RecordingAwake(asked.clone());
    // The Pulse Deck's tab is off: the cup is the app's, and is there all the same.
    let mut snapshot = with_repositories(badged("cursor-dark"));
    snapshot.available.retain(|view| *view != MainView::PulseDeck);
    let mut window = Driven::open(1400.0, 760.0, snapshot, move |shell| {
        shell.pulse.awake_driver = Some(Box::new(driver));
        shell.pulse.now = Some(1_000_000.0);
    });
    assert!(window.read(|shell| !shell.pulse.awake.requested && baboon_app::awake_controls::help(shell).starts_with("Keep this Mac awake")));
    window.picture("awake-topbar-off");
    // Its menu: on or off, the lengths, the options.
    let titles: Vec<String> =
        window.read(|shell| baboon_app::awake_controls::menu(shell).iter().map(|item| item.title().to_string()).collect());
    assert_eq!(titles[0], "Keep Awake");
    assert_eq!(&titles[2..5], ["Until I turn it off", "15 minutes", "30 minutes"]);
    assert_eq!(titles.last().map(String::as_str), Some("Awake Options…"));
    // Two hours, this once.
    window.run(baboon_app::Act::Pulse(PulseAct::AwakeStart(120)));
    assert!(window.read(|shell| shell.pulse.awake.is_active && shell.pulse.awake.expires_at == Some(1_000_000.0 + 7200.0)));
    assert!(asked.lock().unwrap().last().is_some_and(|(display, _)| display.is_some()));
    assert_eq!(window.read(|shell| baboon_app::awake_controls::menu(shell)[0].title().to_string()), "Stop Keeping Awake");
    window.picture("awake-topbar-on");
    // The panel wears the same cup beside a terminal button.
    window.update(|shell, cx| {
        shell.menu_bar.alone = true;
        cx.notify();
    });
    window.picture("awake-panel-on");
    window.update(|shell, cx| {
        shell.menu_bar.alone = false;
        cx.notify();
    });
    // The run ends by itself when its time is up, looked at with the app's own tick.
    window.update(|shell, cx| {
        shell.pulse.now = Some(1_000_000.0 + 7300.0);
        shell.awake_tick(cx);
    });
    assert!(window.read(|shell| !shell.pulse.awake.requested && !shell.pulse.awake.is_active));
    assert_eq!(asked.lock().unwrap().last().map(|(display, _)| *display), Some(None));
    // ⌥⌘K is the same toggle.
    window.keys("alt-cmd-k");
    assert!(window.read(|shell| shell.pulse.awake.requested));
    window.keys("alt-cmd-k");
    assert!(window.read(|shell| !shell.pulse.awake.requested));
    // Switched on, the cup fills from its foot: a tenth of a second in it is two thirds full.
    window.update(|shell, cx| {
        shell.motion.frozen = Some(48.0);
        // In the panel, where the cup always shows (the bar folds it at this width).
        shell.menu_bar.alone = true;
        cx.notify();
    });
    // The cup's fill follows what was drawn: frames of it emptying and empty, then one as it is
    // switched on.
    window.picture("awake-cup-emptying");
    window.update(|shell, cx| {
        shell.motion.frozen = Some(50.0);
        cx.notify();
    });
    window.picture("awake-cup-empty");
    window.run(baboon_app::Act::Pulse(PulseAct::AwakeStart(120)));
    window.picture("awake-cup-switched");
    window.update(|shell, cx| {
        shell.motion.frozen = Some(50.1);
        cx.notify();
    });
    let fill = window.read(|shell| shell.motion.cup_fill(true));
    assert!((fill - 0.64).abs() < 0.01, "{fill}");
    window.picture("awake-cup-filling");
}

#[test]
fn the_stash_composer_takes_lines_and_slacks_formats() {
    use baboon_app::grotto::GrottoAct;
    use baboon_core::markdown_edit::Format;
    let (api, _base) = live_project("composer");
    let mut window = Driven::open_live(1100.0, 760.0, api);
    window.run(baboon_app::Act::ShowMainView(MainView::Grotto));
    window.until("the stash to be read", |shell| shell.grotto.board.loaded && shell.grotto.composer.is_some());
    let text = |window: &mut Driven| window.update(|shell, cx| shell.grotto.composer.clone().unwrap().read(cx).text().to_string());
    let selected = |window: &mut Driven| {
        window.update(|shell, cx| {
            let area = shell.grotto.composer.clone().unwrap();
            let area = area.read(cx);
            area.text()[area.selection()].to_string()
        })
    };
    // A click in the box puts the keyboard there; what is typed goes in.
    window.click(500.0, 700.0);
    window.type_text("ship it");
    assert_eq!(text(&mut window), "ship it");
    // ⌘B with nothing selected opens a pair with the caret inside; typing fills it.
    window.keys("space cmd-b");
    window.type_text("now");
    assert_eq!(text(&mut window), "ship it **now**");
    // Shift-Return is a new line, not a send; in a list it carries the marker on.
    window.keys("cmd-right shift-enter");
    window.type_text("- one");
    window.keys("shift-enter");
    window.type_text("two");
    assert_eq!(text(&mut window), "ship it **now**\n- one\n- two");
    assert_eq!(window.read(|shell| shell.grotto.board.messages.len()), 0, "nothing was sent by a new line");
    // Up keeps to the column; ⌘⇧← selects back to the line's start, and the bar's button formats it.
    window.keys("up cmd-shift-left");
    assert_eq!(selected(&mut window), "- one");
    window.run(baboon_app::Act::Grotto(GrottoAct::Format(Format::OrderedList)));
    assert_eq!(text(&mut window), "ship it **now**\n1. one\n- two", "a list changes kind");
    // A double click takes a word; the bar's Italic wraps it and leaves it selected.
    window.update(|shell, cx| shell.grotto.composer.clone().unwrap().update(cx, |area, cx| area.select(0..4, cx)));
    window.run(baboon_app::Act::Grotto(GrottoAct::Format(Format::Italic)));
    assert_eq!((text(&mut window).as_str(), selected(&mut window).as_str()), ("_ship_ it **now**\n1. one\n- two", "ship"));
    // A new line carries the list on; a second, on the empty item, ends it.
    window.keys("cmd-down shift-enter shift-enter");
    window.type_text("see `cargo` and [docs](https://example.test) ~~later~~");
    window.picture("composer-styled");
    // The bar goes away and comes back.
    window.run(baboon_app::Act::Grotto(GrottoAct::ToggleFormatting));
    assert!(window.read(|shell| shell.grotto.plain));
    window.picture("composer-plain");
    window.run(baboon_app::Act::Grotto(GrottoAct::ToggleFormatting));
    // Return sends the lot as one message, and the box is empty again.
    window.keys("enter");
    window.until("the message", |shell| shell.grotto.board.messages.len() == 1);
    assert_eq!(
        window.read(|shell| shell.grotto.board.messages[0].text.clone()),
        "_ship_ it **now**\n1. one\n- two\nsee `cargo` and [docs](https://example.test) ~~later~~"
    );
    assert_eq!(text(&mut window), "");
    window.picture("composer-sent");
}

#[test]
fn the_stash_thread_groups_runs_pages_back_and_hands_things_back_out() {
    use baboon_app::grotto::GrottoAct;
    use baboon_core::stash::{Message, THREAD_PAGE};
    let (mut api, base) = live_project("thread");
    // A picture and a file to keep, and a long history: two days, runs within five minutes.
    let picture = base.join("chart.png");
    image::RgbaImage::from_fn(900, 500, |x, y| image::Rgba([(x / 4) as u8, (y / 2) as u8, 160, 255])).save(&picture).unwrap();
    let notes = base.join("notes.txt");
    std::fs::write(&notes, "kept\n").unwrap();
    let now = 1_790_000_000.0;
    {
        let stash = api.engine.stash.as_mut().expect("the stash is on");
        stash.load_if_needed(now);
        for index in 0..(THREAD_PAGE + 20) {
            stash.add(Message::new(&format!("older note {index}"), Vec::new(), now - 200_000.0 + index as f64 * 400.0));
        }
        stash.add(Message::new("the **plan** for today", Vec::new(), now - 900.0));
        stash.add(Message::new("and a follow-up, a minute later", Vec::new(), now - 840.0));
        stash.attach(std::slice::from_ref(&picture));
        stash.draft = "the chart".into();
        stash.send(now - 100.0);
        stash.attach(std::slice::from_ref(&notes));
        stash.send(now - 60.0);
    }
    let mut window = Driven::open_live(1100.0, 800.0, api);
    window.update(|shell, _| shell.grotto.now = Some(now));
    window.run(baboon_app::Act::ShowMainView(MainView::Grotto));
    window.until("the stash to be read", |shell| shell.grotto.board.loaded && shell.grotto.board.messages.len() == THREAD_PAGE + 24);
    // The picture in view is decoded off the interface's thread, scaled down, and kept.
    window.until("the thumbnail", |shell| shell.grotto.thumbs.borrow().len() == 1);
    assert!(window.read(|shell| shell.grotto.thumbs.borrow().cost()) <= 720 * 400 * 4);
    window.picture("stash-thread");
    // Earlier messages are held back a page at a time.
    assert_eq!(window.read(|shell| shell.grotto.earlier), 0);
    window.run(baboon_app::Act::Grotto(GrottoAct::ShowEarlier));
    assert_eq!(window.read(|shell| shell.grotto.earlier), THREAD_PAGE);
    // Copy hands back the words and the files; the button shows a tick for a moment.
    let (plan, chart, file) = window.read(|shell| {
        let messages = &shell.grotto.board.messages;
        let count = messages.len();
        (messages[count - 4].id, messages[count - 2].clone(), messages[count - 1].clone())
    });
    window.run(baboon_app::Act::Grotto(GrottoAct::Copy(chart.id)));
    let handed = window.read(|shell| (shell.grotto.copied, shell.grotto.handed_back.last().cloned().unwrap()));
    assert_eq!((handed.0, handed.1 .0.as_str(), handed.1 .1.len()), (Some(chart.id), "the chart", 1));
    assert!(handed.1 .1[0].ends_with("chart.png"));
    window.run(baboon_app::Act::Grotto(GrottoAct::CopyTextOnly(chart.id)));
    assert!(window.read(|shell| shell.grotto.handed_back.last().unwrap().1.is_empty()));
    // A message with words and files offers both copies; an attachment has a menu of its own.
    window.run(baboon_app::Act::Grotto(GrottoAct::Menu(chart.id)));
    assert_eq!(window.read(|shell| shell.menu.as_ref().map(|menu| menu.items.len())), Some(6));
    window.run(baboon_app::Act::DismissMenu);
    window.run(baboon_app::Act::Grotto(GrottoAct::AttachmentMenu(file.attachments[0].id)));
    assert_eq!(
        window.read(|shell| shell.menu.as_ref().map(|menu| menu.items.iter().map(|item| item.title().to_string()).collect::<Vec<_>>())),
        Some(vec!["Open".to_string(), "Save As…".into(), String::new(), "Reveal in Finder".into(), "Copy Path".into()])
    );
    window.run(baboon_app::Act::DismissMenu);
    // Save As copies the file out, and never over what is there.
    let saved = base.join("saved-notes.txt");
    window.run(baboon_app::Act::Grotto(GrottoAct::SaveTo { id: file.attachments[0].id, path: saved.clone() }));
    window.until("the copy", |_| saved.exists());
    assert_eq!(std::fs::read_to_string(&saved).unwrap(), "kept\n");
    window.run(baboon_app::Act::Grotto(GrottoAct::SaveTo { id: file.attachments[0].id, path: saved.clone() }));
    window.until("the refusal", |shell| shell.grotto.board.problem.as_deref().is_some_and(|problem| problem.contains("already there")));
    window.run(baboon_app::Act::Grotto(GrottoAct::DismissProblem));
    // Pinned only: the head's button lists the pinned messages alone.
    window.run(baboon_app::Act::Grotto(GrottoAct::Pin { id: plan, pinned: true }));
    window.until("the pin", |shell| shell.grotto.board.messages.iter().any(|message| message.pinned));
    window.run(baboon_app::Act::Grotto(GrottoAct::TogglePinnedOnly));
    assert!(window.read(|shell| shell.grotto.pinned_only));
    window.picture("stash-pinned-only");
    window.run(baboon_app::Act::Grotto(GrottoAct::TogglePinnedOnly));
    // Up in the empty box edits the last message with words.
    window.click(500.0, 745.0);
    window.keys("up");
    assert_eq!(window.read(|shell| shell.grotto.editing), Some(chart.id));
    window.keys("escape");
    assert_eq!(window.read(|shell| shell.grotto.editing), None);
    // A pasted picture rides with the draft; pasted files too.
    let bytes = std::fs::read(&picture).unwrap();
    window.cx.update(|cx| {
        cx.write_to_clipboard(gpui::ClipboardItem {
            entries: vec![gpui::ClipboardEntry::Image(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes))],
        })
    });
    window.keys("cmd-v");
    window.until("the pasted picture", |shell| shell.grotto.board.draft.len() == 1);
    let pasted = window.read(|shell| shell.grotto.board.draft[0].clone());
    assert!(pasted.is_image() && pasted.name.starts_with("Pasted image ") && pasted.width == Some(900));
    window.picture("stash-draft-picture");
    // Copied files are the files, not their names: the name beside them on the clipboard is
    // not typed.
    let copied = base.join("doc.txt");
    std::fs::write(&copied, "x").unwrap();
    let paths = gpui::ExternalPaths(std::iter::once(copied.clone()).collect());
    window.cx.update(|cx| {
        cx.write_to_clipboard(gpui::ClipboardItem {
            entries: vec![
                gpui::ClipboardEntry::ExternalPaths(paths),
                gpui::ClipboardEntry::String(gpui::ClipboardString::new("doc.txt".into())),
            ],
        })
    });
    window.keys("cmd-v");
    window.until("the pasted file", |shell| shell.grotto.board.draft.len() == 2);
    let typed = |window: &mut Driven| window.update(|shell, cx| shell.grotto.composer.as_ref().unwrap().read(cx).text().to_string());
    assert_eq!(window.read(|shell| shell.grotto.board.draft[1].name.clone()), "doc.txt");
    assert_eq!(typed(&mut window), "");
    // Words are words.
    window.cx.update(|cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("just words".into())));
    window.keys("cmd-v");
    assert_eq!(typed(&mut window), "just words");
    assert_eq!(window.read(|shell| shell.grotto.board.draft.len()), 2, "nothing more attached");
    window.update(|shell, cx| shell.grotto.composer.as_ref().unwrap().update(cx, |field, cx| field.set_text("", cx)));
    // Deleting a message lets go of its thumbnail.
    window.run(baboon_app::Act::Grotto(GrottoAct::Delete(chart.id)));
    window.until("the message gone", |shell| shell.grotto.board.messages.len() == THREAD_PAGE + 23);
    let drawn = chart.attachments[0].id;
    assert!(window.read(move |shell| !shell.grotto.thumbs.borrow().holds(&drawn)));
    // And so does leaving a picture out of the draft.
    assert!(window.read(move |shell| shell.grotto.thumbs.borrow().holds(&pasted.id)));
    window.run(baboon_app::Act::Grotto(GrottoAct::Detach(pasted.id)));
    window.until("the picture left out", |shell| shell.grotto.board.draft.len() == 1);
    assert!(window.read(|shell| shell.grotto.thumbs.borrow().is_empty()));
    // The hover toolbar shows over the message under the pointer.
    window.hover(600.0, 560.0);
    window.picture("stash-hover-toolbar");
}

/// With the setting on, the progress sheet of an operation that ended well goes by itself; one
/// with a failure stays up to be read.
#[test]
fn the_progress_sheet_closes_by_itself_once_done_when_asked_to() {
    use baboon_app::sheets::Sheet;
    use baboon_core::engine::StepStatus;
    use baboon_core::operations::Progress;
    let mut window = Driven::open(1100.0, 760.0, busy("cursor-dark"), |_| {});
    let begin = |window: &mut Driven| {
        window.update(|shell, cx| {
            let log = shell.operations.begin(Progress::titled("Removing worktree", "Worktree removed", "web", &["web"]), true, true);
            shell.sheet = Some(Sheet::Operation);
            shell.watch_operations(cx);
            log
        })
    };
    // Off, as it is until chosen: the finished sheet waits for a hand.
    let log = begin(&mut window);
    log.step(0, StepStatus::Done);
    log.finish();
    window.pass(std::time::Duration::from_millis(1500));
    assert!(window.read(|shell| matches!(shell.sheet, Some(Sheet::Operation))));
    window.run(baboon_app::Act::Sheet(baboon_app::sheets::SheetAct::Dismiss));
    // On: a moment after the last tick, the sheet and the record are gone.
    window.update(|shell, _| std::sync::Arc::make_mut(&mut shell.snapshot).prefs.auto_close_log = true);
    let log = begin(&mut window);
    log.step(0, StepStatus::Done);
    log.finish();
    window.pass(std::time::Duration::from_millis(200));
    assert!(window.read(|shell| matches!(shell.sheet, Some(Sheet::Operation))), "a moment to see the last tick land");
    window.pass(std::time::Duration::from_millis(1000));
    assert!(window.read(|shell| shell.sheet.is_none() && shell.operations.shown().is_none()));
    // A failure is there to be read, whatever the setting says.
    let log = begin(&mut window);
    log.step(0, StepStatus::Failed("the folder is in use".into()));
    log.finish();
    window.pass(std::time::Duration::from_millis(1500));
    assert!(window.read(|shell| matches!(shell.sheet, Some(Sheet::Operation))));
}

/// A release newer than this copy: Check Now finds it, the pane shows its notes and the Update
/// button, the main pages carry the banner until it is closed, and the menu bar says so too.
/// An install is refused here — a test is not an app bundle — and the pane says why.
#[cfg(target_os = "macos")]
#[test]
fn a_newer_release_is_found_shown_with_its_notes_and_offered_everywhere() {
    use baboon_app::updates_pane::UpdateAct;
    use baboon_core::settings_catalog::Tab;
    let (api, base) = live_project("updates");
    let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = asked.clone();
    let github = baboon_core::http::standin::StandIn::serve(move |request| {
        if !request.path().ends_with("/releases/latest") {
            return (404, "application/json", "{}".into());
        }
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let release = json!({
            "tag_name": "v99.1.0", "name": "Baboon.sh 99.1.0", "published_at": "2026-12-01T10:00:00Z",
            "html_url": "https://github.example/releases/v99.1.0",
            "body": "## What is new\n\n- Panes **remember** their tabs\n- `baboon update` says what it did\n",
            "assets": [{ "id": 1, "name": "Baboon.sh-99.1.0.zip", "size": 10, "url": "https://github.example/assets/1" }]
        });
        (200, "application/json", release.to_string())
    });
    let mut api = api.with_secrets(Box::new(baboon_core::secrets::MemorySecrets::with(&[("github-token", "ghp_test")])));
    api.github_api = github.url.clone();
    let mut window = Driven::open_live(1280.0, 860.0, api);
    // Nothing is asked until someone asks: a test has no check by the clock.
    window.settle();
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert!(window.read(|shell| shell.updates.known.available.is_none() && !shell.updates.auto));

    // The menu's "Check for Updates…": the pane, and one request.
    window.run(baboon_app::Act::Update(UpdateAct::Show));
    assert!(window.read(|shell| shell.settings.open && shell.settings.tab == Some(Tab::Updates)));
    window.until("the release", |shell| shell.updates.known.available.is_some() && !shell.updates.checking);
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);
    let known = window.read(|shell| shell.updates.known.clone());
    assert_eq!(known.status.as_deref(), Some("Baboon.sh 99.1.0 is available."));
    assert_eq!(known.available.as_ref().map(|release| release.version.as_str()), Some("99.1.0"));
    window.picture("updates-pane");

    // Update: this copy is no app bundle, so nothing is downloaded and the pane says why.
    window.run(baboon_app::Act::Update(UpdateAct::Install));
    window.until("the refusal", |shell| shell.updates.known.status.as_deref().is_some_and(|status| status.contains("not an app bundle")));
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);

    // Out of the settings: the banner is over the page until it is closed.
    window.run(baboon_app::Act::Settings(baboon_app::settings::SettingsAct::Close));
    window.picture("updates-banner");
    assert!(window.read(|shell| !shell.updates.known.banner_dismissed));
    window.run(baboon_app::Act::Update(UpdateAct::DismissBanner));
    assert!(window.read(|shell| shell.updates.known.banner_dismissed));
    // The engine was told as well: the next look at it does not bring the banner back.
    window.engine_until("the engine to hear", |api| api.updates().banner_dismissed);
    let _ = std::fs::remove_dir_all(base);
}

/// An update installed restarts the app as Quit would: a file unsaved asks first, and called
/// off there, the pane says when the new version starts.
#[test]
fn an_installed_update_asks_about_unsaved_files_before_it_restarts() {
    use baboon_app::app_menu::QuitAct;
    use baboon_core::update::Phase;
    let mut window = Driven::open(1280.0, 860.0, busy("cursor-dark"), |_| {});
    window.update(|shell, cx| {
        shell.files.edits.edited("typed", "/w/main/notes.txt", "saved", None);
        shell.updates.known.set(Phase::Installing);
        shell.restart_into_update(cx);
    });
    assert!(window.read(|shell| shell.quit_prompt.is_none()), "nothing before it is in place");
    window.update(|shell, cx| {
        shell.updates.known.set(Phase::Restarting);
        shell.restart_into_update(cx);
    });
    assert_eq!(window.read(|shell| shell.quit_prompt.clone()), Some(leaving("/w/main/notes.txt")));
    window.run(baboon_app::Act::Quit(QuitAct::Cancel));
    window.update(|shell, cx| shell.restart_into_update(cx));
    assert!(window.read(|shell| shell.quit_prompt.is_none() && !shell.relaunches), "asked once");
    assert!(window.read(|shell| shell.updates.known.status.as_deref().is_some_and(|status| status.contains("next time you open"))));
}

/// A copy just downloaded: opened from its disk image it offers to move to Applications, and
/// without git it says so, until each is settled.
#[cfg(target_os = "macos")]
#[test]
fn a_new_copy_says_what_it_still_needs_until_it_has_it() {
    use baboon_app::arrival::{ArrivalAct, Places};
    let root = std::env::temp_dir().join(format!("baboon-arrival-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (bundle, apps) = (root.join("image/Demo.app"), root.join("Applications"));
    std::fs::create_dir_all(bundle.join("Contents")).unwrap();
    let there = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let look = there.clone();
    let mut window = Driven::open(1280.0, 860.0, busy("cursor-dark"), move |_| {});
    let shown = |window: &mut Driven| window.update(|shell, cx| baboon_app::arrival::banners(shell, cx).is_some());
    assert!(!shown(&mut window), "nothing to say for a copy that is settled");
    // The folder it should go to cannot be made: said, and the app stays.
    let bad = Places { bundle: bundle.clone(), folders: vec!["/System/No Such Folder".into()] };
    window.update(move |shell, cx| {
        shell.arrival.places = Some(bad);
        shell.arrival.git = Some(std::sync::Arc::new(move || look.load(std::sync::atomic::Ordering::SeqCst)));
        shell.look_for_git(cx);
    });
    window.picture("arrival");
    assert!(shown(&mut window) && window.read(|shell| shell.arrival.git_missing));
    window.run(baboon_app::Act::Arrival(ArrivalAct::MoveIn));
    window.until("the refusal", |shell| shell.arrival.problem.is_some());
    assert!(window.read(|shell| !shell.arrival.moving && !shell.relaunches));

    // Git arrives: its banner goes at the next look, and it is not looked for again.
    there.store(true, std::sync::atomic::Ordering::SeqCst);
    window.update(|shell, cx| shell.look_for_git(cx));
    assert!(window.read(|shell| !shell.arrival.git_missing && shell.arrival.git.is_none()));

    let folders = vec![apps.clone()];
    window.update(move |shell, _| shell.arrival.places = Some(Places { bundle, folders }));
    window.run(baboon_app::Act::Arrival(ArrivalAct::MoveIn));
    window.until("the move", |shell| shell.relaunches);
    assert!(apps.join("Demo.app/Contents").is_dir());
    let _ = std::fs::remove_dir_all(&root);
}

/// The menus and the shortcuts work in a window nobody has clicked in, and still do when what
/// had the keyboard is gone.
#[test]
fn the_menus_work_before_any_click_and_after_the_focus_is_lost() {
    let mut window = Driven::open(1280.0, 860.0, busy("cursor-dark"), |_| {});
    let works = |window: &mut Driven| {
        let shown = window.window;
        window.cx.update_window(shown.into(), |_, window, cx| window.is_action_available(&baboon_app::shell::ShowSettings, cx)).unwrap()
    };
    assert!(works(&mut window), "nothing has been clicked yet");
    window.keys("cmd-f");
    window.run(baboon_app::Act::ShowPage(3));
    assert!(works(&mut window), "the filter had the keyboard and went with its page");
}

/// The right-clicks that copy and close: a strip tab (this one, the others, all; where it is
/// listed; its folders), a commit row (its hashes and subject), and the diff head (the file as
/// a page, in Cursor, in the Finder).
#[test]
fn tabs_commits_and_the_diff_head_have_their_menus() {
    let snapshot = busy("cursor-dark");
    let target = pod_target(&snapshot);
    let other = Target::Worktree { path: "/w/main".into() };
    let mut window = Driven::open(1400.0, 880.0, snapshot, {
        let (target, other) = (target.clone(), other.clone());
        move |shell| {
            shell.selection.activate_workbench(&other);
            shell.selection.activate_workbench(&target);
        }
    });
    let titles = |items: &[baboon_app::menu::MenuItem]| items.iter().map(|item| item.title().to_string()).collect::<Vec<_>>();
    let pod_menu = window.read({
        let target = target.clone();
        move |shell| baboon_app::tabstrip::menu(shell, &target)
    });
    assert_eq!(
        titles(&pod_menu),
        ["Open to the Side", "", "Close Tab", "Close Other Tabs", "Close All Tabs", "", "Show in Pods", "", "Reveal 2 Worktrees in Finder"]
    );
    // What the tab is, said when pointed at: its ticket, its project, its repositories.
    let help = window.read({
        let target = target.clone();
        move |shell| baboon_app::tabstrip::help(shell, &target, false)
    });
    assert!(help.starts_with("ENG-412 — ") && help.contains(" · Demo") && help.contains("Repositories: api, web"), "{help}");
    // A tab whose folder is gone has nothing to reveal.
    let lost = window.read({
        let other = other.clone();
        move |shell| baboon_app::tabstrip::menu(shell, &other)
    });
    assert_eq!(titles(&lost).last().map(String::as_str), Some("Show in Repositories"));
    // Close Other Tabs leaves this one, showing; Close All Tabs leaves the main pages.
    window.run(baboon_app::Act::CloseOtherTabs(target.clone()));
    assert_eq!(
        window.read(|shell| (shell.selection.open.clone(), shell.selection.workbench.clone())),
        (vec![target.clone()], Some(target))
    );
    window.run(baboon_app::Act::CloseAllTabs);
    assert!(window.read(|shell| shell.selection.open.is_empty() && shell.selection.workbench.is_none()));

    let commit = baboon_core::history::Commit {
        hash: "0123456789abcdef0123456789abcdef01234567".into(),
        parents: vec!["a".into(), "b".into()],
        author: "Robin".into(),
        date: 1_780_000_000,
        refs: vec![],
        subject: "Merge the retry fix".into(),
    };
    let menu = baboon_app::graph::commit_menu(&commit);
    assert_eq!(titles(&menu), ["Copy Hash", "Copy Short Hash", "Copy Subject"]);
    assert_eq!(menu[1], baboon_app::menu::MenuItem::action("Copy Short Hash", baboon_app::Act::CopyText("01234567".into())));
    let help = baboon_app::graph::commit_help(&commit);
    assert!(help.starts_with("Merge the retry fix\nRobin · ") && help.ends_with("Merge of 2 parents"), "{help}");

    let file = baboon_core::changes::ChangedFile {
        path: "src/new.rs".into(),
        status: baboon_core::changes::Status::Renamed,
        previous_path: Some("src/old.rs".into()),
        staged: true,
        unstaged: false,
    };
    let menu = baboon_app::changes::file_menu("/w/api/src/new.rs", &file, true);
    assert_eq!(
        titles(&menu),
        ["Open File", "Open File to the Side", "Open in Cursor", "", "Reveal in Finder", "Copy Path", "Copy Relative Path"]
    );
    assert_eq!(menu[6], baboon_app::menu::MenuItem::action("Copy Relative Path", baboon_app::Act::CopyText("src/new.rs".into())));
    // A deleted file can be neither opened nor revealed; its path can still be copied.
    let deleted = baboon_core::changes::ChangedFile { status: baboon_core::changes::Status::Deleted, previous_path: None, ..file };
    let menu = baboon_app::changes::file_menu("/w/api/src/new.rs", &deleted, false);
    assert_eq!(titles(&menu), ["Open in Cursor", "", "Reveal in Finder", "Copy Path", "Copy Relative Path"]);
    assert_eq!(
        menu.iter().filter(|item| !item.title().is_empty()).map(|item| item.is_enabled()).collect::<Vec<_>>(),
        [false, false, true, true]
    );
}

/// Every row stands beside its repository's line, in the colour the repository's Overview card
/// carries, and the rows of an open list beside a second one; a head is its own mark.
#[test]
fn a_repositorys_rows_carry_its_colour_down_the_sidebar() {
    use baboon_app::workbench::sidebar::{fold_key, guides, items, repositories, repository_tint, Item};
    let snapshot = busy("cursor-dark");
    let target = pod_target(&snapshot);
    let api = snapshot.groups[0].pods[0].members[0].worktree.path.clone();
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| {
        shell.selection.activate_workbench(&target);
        shell.folds.insert(fold_key("history", &api));
    });
    window.read(|shell| {
        let worktrees = baboon_app::workbench::worktrees(&shell.snapshot, shell.selection.workbench.as_ref().unwrap());
        let items = items(shell, &worktrees);
        let places = repositories(&items);
        assert_eq!(repository_tint(1), baboon_app::theme::hex(baboon_core::overview::tint(1)));
        let mut seen = std::collections::BTreeSet::new();
        for (item, place) in items.iter().zip(&places) {
            let lines = guides(&shell.palette, *place, item);
            match item {
                Item::SectionHead(worktree) => {
                    assert_eq!(worktree.path, worktrees[*place].path);
                    assert!(lines.is_empty());
                }
                Item::PastSession(worktree, _) => {
                    assert_eq!(worktree.path, worktrees[*place].path);
                    assert_eq!(lines, [repository_tint(*place), shell.palette.secondary()]);
                }
                Item::Graph(_) | Item::PastHead { .. } | Item::Live(..) => assert_eq!(lines, [repository_tint(*place)]),
                _ => {}
            }
            seen.insert(*place);
        }
        assert_eq!(seen.into_iter().collect::<Vec<_>>(), [0, 1], "both repositories have rows");
    });
}

/// The sidebar's own controls: the changes as a list (each file's folder beside it) or as a
/// tree, the fold button beside Overview cycling through its three states, the file tree's
/// fold cycling shut → top level → everything, and the actions a row offers under the pointer.
#[test]
fn the_sidebar_folds_in_three_steps_and_lists_changes_flat_or_as_a_tree() {
    use baboon_app::workbench::sidebar::{fold_key, items, Item};
    use baboon_core::explorer::{FileTreeFold, SidebarFold};
    let folder = repository("sidebar-folds");
    let (snapshot, target, path) = on_repository("cursor-dark", &folder);
    let shown = target.clone();
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&shown));
    let rows = |window: &mut Driven| {
        let target = target.clone();
        window.read(move |shell| {
            let worktrees = baboon_app::workbench::worktrees(&shell.snapshot, &target);
            items(shell, &worktrees)
                .into_iter()
                .filter_map(|item| match item {
                    Item::ChangeGroup { title, count, .. } => Some(format!("[{title} {count}]")),
                    Item::ChangeFolder { name, level, .. } => Some(format!("{}{name}/", "  ".repeat(level))),
                    Item::ChangeFile { file, level, tree, .. } => {
                        Some(format!("{}{}{}", "  ".repeat(level), file.file_name(), if tree { "" } else { " (list)" }))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
    };
    // Nothing is open at first: the button offers to expand everything.
    assert_eq!(window.read(|shell| shell.sidebar_fold()), SidebarFold::TreesFolded);
    assert_eq!(SidebarFold::TreesFolded.next().action_title(), "Expand everything");
    window.run(baboon_app::Act::CycleSidebarFold);
    assert_eq!(window.read(|shell| shell.sidebar_fold()), SidebarFold::Collapsed);
    window.run(baboon_app::Act::CycleSidebarFold);
    assert_eq!(window.read(|shell| shell.sidebar_fold()), SidebarFold::Expanded);
    // Expanding opened the changes and the files, and read both.
    let at = path.clone();
    window.until("the lists opened by the fold button", move |shell| {
        shell.folds.contains(&fold_key("changes", &at))
            && shell.folds.contains(&fold_key("files", &at))
            && shell.changes.get(&at).is_some_and(|state| state.list.is_some())
            && shell.files.listings.contains_key(&at)
    });
    // A list by default, as an editor's source control is: every file with its folder beside it.
    assert_eq!(
        rows(&mut window),
        ["[Staged 1]", "README.md (list)", "[Changes 3]", "old.txt (list)", "notes.txt (list)", "refresh.rs (list)"]
    );
    window.picture("sidebar-changes-list");
    window.run(baboon_app::Act::SetChangesAsTree(true));
    assert_eq!(
        rows(&mut window),
        ["[Staged 1]", "README.md", "[Changes 3]", "src/", "  session/", "    refresh.rs", "  notes.txt", "old.txt"]
    );
    window.picture("sidebar-changes-tree");

    // The file tree: shut, then its top-level folders, then every folder, then shut again.
    let fold = |window: &mut Driven| {
        let at = path.clone();
        window.read(move |shell| FileTreeFold::of(&shell.files.expanded, &at))
    };
    assert_eq!(fold(&mut window), FileTreeFold::Collapsed);
    window.run(baboon_app::Act::CycleTreeFold { path: path.clone() });
    let (at, src) = (path.clone(), format!("{path}/src"));
    window.until("the top-level folders", move |shell| shell.files.expanded.contains(&src) && shell.files.listings.contains_key(&at));
    assert_eq!(fold(&mut window), FileTreeFold::TopLevel);
    assert!(!window.read({
        let deep = format!("{path}/src/session");
        move |shell| shell.files.expanded.contains(&deep)
    }));
    window.run(baboon_app::Act::CycleTreeFold { path: path.clone() });
    let deep = format!("{path}/src/session");
    window.until("every folder", move |shell| shell.files.expanded.contains(&deep) && shell.files.listings.contains_key(&deep));
    assert_eq!(fold(&mut window), FileTreeFold::Expanded);
    window.picture("sidebar-tree-expanded");
    window.run(baboon_app::Act::CycleTreeFold { path: path.clone() });
    assert_eq!(fold(&mut window), FileTreeFold::Collapsed);

    // Folding the lists keeps the repository open; the next step folds it.
    window.run(baboon_app::Act::CycleSidebarFold);
    assert_eq!(window.read(|shell| shell.sidebar_fold()), SidebarFold::TreesFolded);
    assert!(rows(&mut window).is_empty());
}

/// A sidebar's divider drags: the width follows the pointer between the page's limits, lives
/// in the drag until release, and is the stored setting after.
#[test]
fn a_sidebar_divider_drags_between_its_limits_and_the_width_is_kept() {
    use baboon_app::splits::Split;
    let snapshot = busy("cursor-dark");
    let target = pod_target(&snapshot);
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    let width = |window: &mut Driven| window.read(|shell| shell.split_width(Split::Workbench, 1400.0));
    assert_eq!(width(&mut window), 290.0);
    window.update(|shell, cx| shell.begin_split_drag(Split::Workbench, 1400.0, 290.0, cx));
    window.update(|shell, cx| shell.drag_split(350.0, cx));
    assert_eq!(width(&mut window), 350.0);
    // Held, the setting has not moved yet.
    assert_eq!(window.read(|shell| shell.snapshot.prefs.workbench_sidebar), 290.0);
    window.picture("sidebar-dragged-wider");
    // Past either limit the divider stops.
    window.update(|shell, cx| shell.drag_split(900.0, cx));
    assert_eq!(width(&mut window), 460.0);
    window.update(|shell, cx| shell.drag_split(0.0, cx));
    assert_eq!(width(&mut window), 260.0);
    window.update(|shell, cx| shell.drag_split(330.0, cx));
    window.update(|shell, cx| shell.drop_split(cx));
    assert!(window.read(|shell| shell.split_drag.is_none()));
    assert_eq!(window.read(|shell| shell.snapshot.prefs.workbench_sidebar), 330.0);
    assert_eq!(width(&mut window), 330.0);
    // A narrow column leaves the page beside it its room first.
    assert_eq!(Split::Workbench.clamped(460.0, 800.0), 379.0);
    assert_eq!(Split::Workbench.clamped(460.0, 500.0), 260.0);
    assert_eq!(Split::Grotto.clamped(100.0, f32::INFINITY), 220.0);
}

/// Markdown read as source wraps at the pane's edge, as an editor does for prose: a long
/// paragraph takes several rows, the number only beside the first, and the down key walks
/// through its rows before it leaves the line. Code does not wrap.
#[test]
fn markdown_source_wraps_and_the_caret_walks_its_rows() {
    let folder = repository("wrap");
    let paragraph =
        "Retries stop after three tries, and every one of them waits twice as long as the one before it, so that a server that is \
                     struggling is given room to come back rather than being asked again and again while it is already down. The limit is \
                     kept in one place, beside the client, so that the tests and the code can never disagree about it.";
    std::fs::write(folder.join("notes.md"), format!("# Notes\n\n{paragraph}\n\nThe end.\n")).unwrap();
    std::fs::write(folder.join("long.rs"), format!("// {paragraph}\nfn main() {{}}\n")).unwrap();
    let (snapshot, target, path) = on_repository("cursor-dark", &folder);
    let mut window = Driven::open(1200.0, 800.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    let notes = format!("{path}/notes.md");
    window.run(baboon_app::Act::OpenFile { path: notes.clone(), beside: false, keep: true });
    window.run(baboon_app::Act::ShowMarkdownSource { path: notes.clone(), source: true });
    let at = notes.clone();
    window.until("the editor", move |shell| shell.files.editors.contains_key(&at));
    window.settle();
    window.click(900.0, 400.0);
    window.keys("cmd-up");
    let at = notes.clone();
    let place = move |window: &mut Driven| {
        let at = at.clone();
        window.update(move |shell, cx| {
            let editor = shell.files.editors[&at].read(cx);
            (editor.cursor_line(), editor.caret())
        })
    };
    let start = "# Notes\n\n".len();
    window.keys("down down");
    assert_eq!(place(&mut window), (3, start));
    // Down again stays in the paragraph, on its second row, at the same column.
    window.keys("down");
    let (line, caret) = place(&mut window);
    assert_eq!(line, 3);
    assert!(caret > start + 40 && caret < start + paragraph.len(), "{caret}");
    // Up comes back to where it began.
    window.keys("up");
    assert_eq!(place(&mut window), (3, start));
    window.picture("markdown-source-wrapped");

    // Code runs on past the edge.
    let code = format!("{path}/long.rs");
    window.run(baboon_app::Act::OpenFile { path: code.clone(), beside: false, keep: true });
    let at = code.clone();
    window.until("the code", move |shell| shell.files.editors.contains_key(&at));
    let at = code.clone();
    assert!(!window.update(move |shell, cx| shell.files.editors[&at].read(cx).wrap));
    let _ = std::fs::remove_dir_all(&folder);
}

/// Code folds by its indentation, as Monaco's does: ⌘K ⌘[ folds the block the caret is in, the
/// down key steps over what is folded, a press on a mark beside the numbers folds that block,
/// and ⌘K ⌘J opens everything. A fold never hides the caret.
#[test]
fn code_folds_by_indentation_from_the_keys_and_the_marks() {
    let folder = repository("fold");
    std::fs::write(
        folder.join("main.rs"),
        "fn main() {\n    let tries = 3;\n    if tries > 2 {\n        stop();\n    }\n}\nfn other() {}\n",
    )
    .unwrap();
    let (snapshot, target, path) = on_repository("cursor-dark", &folder);
    let mut window = Driven::open(1200.0, 800.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    let file = format!("{path}/main.rs");
    window.run(baboon_app::Act::OpenFile { path: file.clone(), beside: false, keep: true });
    let at = file.clone();
    window.until("the editor", move |shell| shell.files.editors.contains_key(&at));
    window.settle();
    window.click(900.0, 400.0);
    window.keys("cmd-up");
    let fold_at = |window: &mut Driven, line: usize| {
        let at = file.clone();
        window.update(move |shell, cx| shell.files.editors[&at].update(cx, |editor, _| editor.fold_at(line)))
    };
    let line = |window: &mut Driven| {
        let at = file.clone();
        window.update(move |shell, cx| shell.files.editors[&at].read(cx).cursor_line())
    };
    // Lines that open nothing have no fold.
    assert_eq!((fold_at(&mut window, 0), fold_at(&mut window, 2), fold_at(&mut window, 1)), (Some(false), Some(false), None));
    window.keys("cmd-k cmd-[");
    assert_eq!(fold_at(&mut window, 0), Some(true));
    // Down from the folded line lands on the line after the fold.
    window.keys("down");
    assert_eq!(line(&mut window), 6);
    window.picture("editor-folded");

    // Everything open again; then the inner block folded from its mark.
    window.keys("cmd-k cmd-j");
    assert_eq!(fold_at(&mut window, 0), Some(false));
    window.settle();
    let at = file.clone();
    let mark = window.update(move |shell, cx| shell.files.editors[&at].read(cx).mark_center(2)).expect("a frame was drawn");
    window
        .cx
        .update_window(window.window.into(), |_, w, cx| {
            w.dispatch_event(
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    button: gpui::MouseButton::Left,
                    position: mark,
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            )
        })
        .unwrap();
    window.settle();
    assert_eq!((fold_at(&mut window, 2), fold_at(&mut window, 0)), (Some(true), Some(false)));
    // The keys walk over the folded line, both ways.
    window.keys("cmd-up down down down");
    assert_eq!(line(&mut window), 5, "down from line 3 steps over the folded lines");
    window.keys("up");
    assert_eq!(line(&mut window), 3);

    // Closed and opened again, the file is as it was left: the caret's line and the fold.
    let showing = window.read(|shell| shell.selection.layout_for(None).focused);
    window.run(baboon_app::Act::ClosePaneTab { pane: showing, page: Page::file(&file) });
    window.update(|shell, cx| shell.forget_closed_files(&Default::default(), cx));
    let at = file.clone();
    assert!(window.read(move |shell| !shell.files.editors.contains_key(&at)));
    window.run(baboon_app::Act::OpenFile { path: file.clone(), beside: false, keep: true });
    let at = file.clone();
    window.until("the editor again", move |shell| shell.files.editors.contains_key(&at));
    assert_eq!((line(&mut window), fold_at(&mut window, 2)), (3, Some(true)));
    let _ = std::fs::remove_dir_all(&folder);
}

/// The editor's minimap, as Monaco's: a long file is drawn small at the pane's right; a press
/// on it takes the text to the rows pressed, and the slider dragged scrolls the text with it.
/// A narrow pane spares no room for it.
#[test]
fn the_minimap_shows_the_whole_file_and_moves_the_text() {
    let folder = repository("minimap");
    let mut code = String::new();
    for step in 0..400 {
        code.push_str(&format!(
            "fn step_{step}(tries: u32) -> bool {{\n    // keep going while there are tries left\n    tries > {step}\n}}\n\n"
        ));
    }
    std::fs::write(folder.join("steps.rs"), code).unwrap();
    let (snapshot, target, path) = on_repository("cursor-dark", &folder);
    let mut window = Driven::open(1400.0, 800.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    let file = format!("{path}/steps.rs");
    window.run(baboon_app::Act::OpenFile { path: file.clone(), beside: false, keep: true });
    let at = file.clone();
    window.until("the editor", move |shell| shell.files.editors.contains_key(&at));
    window.settle();
    let place = |window: &mut Driven| {
        let at = file.clone();
        window.update(move |shell, cx| shell.files.editors[&at].read(cx).minimap_place())
    };
    let (scrolled, minimap) = place(&mut window);
    let (left, top, height, _) = minimap.expect("a wide pane draws the minimap");
    assert_eq!(scrolled, gpui::px(0.0));
    let press = |window: &mut Driven, kind: &str, at: gpui::Point<gpui::Pixels>| {
        let event = match kind {
            "down" => gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                button: gpui::MouseButton::Left,
                position: at,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }),
            "move" => gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                position: at,
                pressed_button: Some(gpui::MouseButton::Left),
                modifiers: Default::default(),
            }),
            _ => gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                button: gpui::MouseButton::Left,
                position: at,
                modifiers: Default::default(),
                click_count: 1,
            }),
        };
        window.cx.update_window(window.window.into(), |_, w, cx| w.dispatch_event(event, cx)).unwrap();
        window.settle();
    };
    // A press three quarters of the way down: the text goes there.
    let x = left + gpui::px(20.0);
    press(&mut window, "down", gpui::point(x, top + height * 0.75));
    let (jumped, _) = place(&mut window);
    assert!(jumped > gpui::px(2000.0), "{jumped:?}");
    press(&mut window, "up", gpui::point(x, top + height * 0.75));
    window.settle();
    window.picture("editor-minimap");
    // The slider taken where it is and dragged up: the text scrolls back up with it; dragged
    // down, down again.
    let slider = place(&mut window).1.unwrap().3;
    press(&mut window, "down", gpui::point(x, slider));
    assert_eq!(place(&mut window).0, jumped, "a press on the slider holds it, nothing moves");
    press(&mut window, "move", gpui::point(x, slider - gpui::px(20.0)));
    let (dragged, _) = place(&mut window);
    assert!(dragged < jumped, "{dragged:?} after {jumped:?}");
    press(&mut window, "move", gpui::point(x, slider + gpui::px(20.0)));
    assert!(place(&mut window).0 > jumped);
    press(&mut window, "up", gpui::point(x, slider));

    // In a window too narrow to spare the strip, there is none.
    drop(window);
    let (snapshot, target, _) = on_repository("cursor-dark", &folder);
    let mut narrow = Driven::open(640.0, 600.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    narrow.run(baboon_app::Act::OpenFile { path: file.clone(), beside: false, keep: true });
    let at = file.clone();
    narrow.until("the editor", move |shell| shell.files.editors.contains_key(&at));
    narrow.settle();
    assert!(place(&mut narrow).1.is_none());
    let _ = std::fs::remove_dir_all(&folder);
}

/// Beside a diff, as Monaco's overview ruler: where lines were added and taken out, from top to
/// bottom; a press near its foot takes the diff there, and another file's diff starts at its top.
#[test]
fn the_diff_overview_marks_the_changes_and_moves_the_diff() {
    let folder = repository("overview");
    let long: String = (1..=300).map(|line| format!("Line {line} of the guide.\n")).collect();
    std::fs::write(folder.join("README.md"), long).unwrap();
    let added = std::process::Command::new("git").arg("-C").arg(&folder).args(["add", "README.md"]).status().unwrap();
    assert!(added.success());
    let (snapshot, target, path) = on_repository("cursor-dark", &folder);
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    window.run(baboon_app::Act::ToggleChanges { path: path.clone() });
    let at = path.clone();
    window.until("the long diff", move |shell| {
        shell.changes.get(&at).and_then(|state| state.shown.as_ref()).is_some_and(|shown| shown.lines.len() > 250)
    });
    window.settle();
    let offset = |window: &mut Driven| {
        let at = path.clone();
        window.update(move |shell, _| f32::from(shell.changes[&at].scroll.0.borrow().base_handle.offset().y))
    };
    assert_eq!(offset(&mut window), 0.0);
    window.picture("diff-overview");
    window
        .cx
        .update_window(window.window.into(), |_, w, cx| {
            w.dispatch_event(
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    button: gpui::MouseButton::Left,
                    position: gpui::point(gpui::px(1394.0), gpui::px(800.0)),
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            )
        })
        .unwrap();
    window.settle();
    let moved = offset(&mut window);
    assert!(moved < -3000.0, "{moved}");
    window.picture("diff-overview-moved");
    let _ = std::fs::remove_dir_all(&folder);
}

/// A picture file in a pane is decoded behind the window and no longer than 2048 pixels on its
/// longer side, its shape kept: a large scan is not handed whole to the window.
#[test]
fn a_large_picture_opens_decoded_to_a_bounded_size() {
    let folder = repository("picture");
    let scan = image::RgbImage::from_pixel(3000, 1500, image::Rgb([40, 120, 200]));
    scan.save(folder.join("scan.png")).unwrap();
    let (snapshot, target, path) = on_repository("cursor-dark", &folder);
    let mut window = Driven::open(1200.0, 800.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    let file = format!("{path}/scan.png");
    window.run(baboon_app::Act::OpenFile { path: file.clone(), beside: false, keep: true });
    let at = file.clone();
    window.until("the picture", move |shell| shell.files.docs.get(&at).is_some_and(|doc| doc.image.is_some()));
    let at = file.clone();
    let size = window.read(move |shell| match shell.files.docs[&at].image.as_ref() {
        Some(gpui::ImageSource::Render(pixels)) => {
            let size = pixels.size(0);
            (size.width.0, size.height.0)
        }
        _ => (0, 0),
    });
    assert_eq!(size, (2048, 1024));
    window.settle();
    window.picture("file-picture-bounded");
    let _ = std::fs::remove_dir_all(&folder);
}

/// A Markdown page's links and pictures: a link to a file beside the document opens it in the
/// viewer, a picture named beside the document is drawn, a fenced block takes its language's
/// colours, and a link that leads nowhere says so.
#[test]
fn a_markdown_page_follows_its_links_and_shows_its_pictures() {
    const SQUARE: [u8; 102] = [
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 48, 0, 0, 0, 24, 8, 2, 0, 0, 0, 51, 159, 233, 139, 0, 0, 0,
        45, 73, 68, 65, 84, 120, 218, 237, 206, 65, 9, 0, 0, 8, 4, 176, 139, 100, 4, 251, 191, 140, 100, 13, 193, 193, 2, 44, 211, 117, 74,
        132, 132, 132, 132, 132, 132, 132, 132, 132, 132, 132, 132, 126, 133, 22, 155, 88, 160, 76, 246, 99, 25, 213, 0, 0, 0, 0, 73, 69,
        78, 68, 174, 66, 96, 130,
    ];
    let folder = repository("links");
    std::fs::create_dir_all(folder.join("docs")).unwrap();
    std::fs::write(folder.join("docs/square.png"), SQUARE).unwrap();
    std::fs::write(
        folder.join("docs/guide.md"),
        "# Guide\n\nStart with [the readme](../README.md#top), then the code:\n\n```rust\nlet retries = 3; // enough\n```\n\n![A red square](square.png)\n\nMore at [nowhere](missing.md).\n",
    )
    .unwrap();
    let (snapshot, target, path) = on_repository("cursor-dark", &folder);
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    let guide = format!("{path}/docs/guide.md");
    window.run(baboon_app::Act::OpenFile { path: guide.clone(), beside: false, keep: true });
    let at = guide.clone();
    window.until("the guide", move |shell| shell.files.docs.contains_key(&at));
    let at = guide.clone();
    let kinds = window.update(move |shell, _| {
        shell.files.docs[&at]
            .blocks
            .iter()
            .map(|block| match block {
                baboon_app::markdown::Block::Heading { .. } => "heading",
                baboon_app::markdown::Block::Paragraph(_) => "paragraph",
                baboon_app::markdown::Block::Code { colors, .. } if !colors.is_empty() => "coloured code",
                baboon_app::markdown::Block::Image { .. } => "picture",
                _ => "other",
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(kinds, ["heading", "paragraph", "coloured code", "picture", "paragraph"]);
    window.settle();
    window.picture("markdown-links-and-picture");

    // The link to the readme, clicked: the file opens in the viewer, in the pane showing.
    let docs = format!("{path}/docs");
    window.run(baboon_app::Act::OpenLink { link: "../README.md#top".into(), base: Some(docs.clone()) });
    let readme = format!("{path}/README.md");
    assert_eq!(window.read(|shell| shell.selection.layout_for(None).focused_page()), Page::file(&readme));
    // A link to a file that is not there is said, and nothing moves.
    window.run(baboon_app::Act::OpenLink { link: "missing.md".into(), base: Some(docs) });
    let said = window.read(|shell| match &shell.sheet {
        Some(baboon_app::sheets::Sheet::Question(question)) => question.title.clone(),
        _ => String::new(),
    });
    assert_eq!(said, "Nothing to open at missing.md");
    assert_eq!(window.read(|shell| shell.selection.layout_for(None).focused_page()), Page::file(&readme));
    // A link to a place in the same page does nothing at all.
    window.run(baboon_app::Act::Sheet(baboon_app::sheets::SheetAct::Dismiss));
    window.run(baboon_app::Act::OpenLink { link: "#steps".into(), base: None });
    assert!(window.read(|shell| shell.sheet.is_none()));
    let _ = std::fs::remove_dir_all(&folder);
}

/// Pets live in the window: everyone adopted is drawn on the stage, a press on a pet's body is
/// the pet's and a press beside it is not, the paw opens their room, and the keys send everyone
/// backstage and out again. Nothing ticks here: the test steps the clock.
#[test]
fn pets_live_on_the_stage_take_their_own_clicks_and_have_a_room() {
    use baboon_app::pets::PetAct;
    use baboon_core::pets::engine::{Layer, Point};
    let mut snapshot = busy("cursor-dark");
    snapshot.pets.enabled = true;
    snapshot.pets.adopted = baboon_core::pets::CATALOG.iter().map(|species| species.id.to_string()).collect();
    let mut window = Driven::open(1400.0, 880.0, snapshot, |_| ());
    window.settle();
    assert_eq!(window.read(|shell| shell.pets.engine.actors.len()), 12);
    assert!(!window.read(|shell| shell.pets.runs), "under test the pets' clock is the test's");
    // The window in a test is not the one in use, so the stage is stepped as if it were.
    let step = |window: &mut Driven, seconds: f64| {
        window.update(move |shell, cx| {
            shell.pets.engine.visible = true;
            let mut left = seconds;
            while left > 0.0 {
                shell.step_pets(1.0 / 30.0);
                left -= 1.0 / 30.0;
            }
            cx.notify();
        });
        window.settle();
    };
    step(&mut window, 2.0);
    window.picture("pets-stage");
    // A press on a body is the pet's; the same press far from anyone is nobody's.
    let (at, bubble_before) = window.read(|shell| {
        let actor = shell.pets.engine.actors.iter().find(|actor| actor.layer == Layer::Front && actor.id() == "cat").unwrap();
        let size = shell.pets.engine.size.points();
        (Point::new(actor.position.x, actor.position.y - actor.pose.lift - size * 0.5), actor.bubble.clone())
    });
    let taken = window.update(move |shell, _| (shell.pets.engine.click(at), shell.pets.engine.click(Point::new(700.0, 300.0))));
    assert_eq!(taken, (true, false), "before: {bubble_before:?}");
    // The room, and everyone in it.
    window.run(baboon_app::Act::Pets(PetAct::ToggleRoom));
    window.settle();
    window.picture("pets-room");
    window.run(baboon_app::Act::Pets(PetAct::CloseRoom));
    // ⇧⌘P sends everyone backstage, and again lets everyone out; the settings follow.
    let focus = window.update(|shell, cx| gpui::Focusable::focus_handle(shell, cx));
    window.focus(&focus);
    window.keys("cmd-shift-p");
    assert_eq!(
        window.read(|shell| (
            shell.snapshot.pets.backstage.len(),
            shell.pets.engine.actors.iter().all(|actor| actor.layer == Layer::Backstage)
        )),
        (12, true)
    );
    step(&mut window, 0.5);
    window.picture("pets-backstage");
    window.keys("cmd-shift-p");
    assert!(window.read(|shell| shell.snapshot.pets.backstage.is_empty()));
    // A treat and a call are heard about, never played: a test only counts.
    window.keys("cmd-shift-m");
    assert!(!window.read(|shell| shell.snapshot.pets.sounds));
    // The Pets menu says what its items would do now: muted, it offers to be heard; with
    // everyone backstage, to let them out.
    assert_eq!(
        window.read(|shell| (shell.menu_state.sound_title(), shell.menu_state.stage_title())),
        ("Let Pets Be Heard", "Send Everyone Backstage")
    );
    window.run(baboon_app::Act::Pets(PetAct::ToggleStage));
    assert_eq!(window.read(|shell| shell.menu_state.stage_title()), "Let Everyone Out");
    window.run(baboon_app::Act::Pets(PetAct::ToggleStage));
    window.keys("cmd-shift-m");
    assert_eq!(
        window.read(|shell| (shell.menu_state.sound_title(), shell.menu_state.stage_title())),
        ("Mute Pets", "Send Everyone Backstage")
    );
    window.run(baboon_app::Act::Pets(PetAct::CallOver));
    step(&mut window, 1.5);
    assert!(window.read(|shell| shell.pets.played) > 0, "the call is answered");
    assert!(!window.read(|shell| shell.sounds), "and nothing was really played");
    // Letting everyone go but one, then switching pets off, empties the stage.
    window.run(baboon_app::Act::Pets(PetAct::SetEnabled(false)));
    assert_eq!(window.read(|shell| shell.pets.engine.actors.len()), 0);
    // Settings → Pets.
    window.run(baboon_app::Act::Pets(PetAct::SetEnabled(true)));
    window.run(baboon_app::Act::Pets(PetAct::Adopt("rock".into(), false)));
    window.run(baboon_app::Act::Pets(PetAct::SetSize(baboon_core::pets::Size::Large)));
    assert_eq!(window.read(|shell| (shell.pets.engine.actors.len(), shell.pets.engine.size)), (11, baboon_core::pets::Size::Large));
    window.run(baboon_app::Act::Settings(baboon_app::settings::SettingsAct::Open(Some(baboon_core::settings_catalog::Tab::Pets))));
    // The shelf's pets breathe and blink while it shows, so the clock runs for it: drawn here
    // at 42.05 s, a twentieth of a second into a blink (every 4.2 s).
    window.update(|shell, _| shell.motion.frozen = Some(42.05));
    assert!(window.read(|shell| shell.motion_fps().is_some()), "the shelf keeps the clock going");
    window.settle();
    window.picture("pets-settings");
}

/// A hosted agent is listed under its pid until its log exists; when the scan finds it under the
/// log's id, a conversation page on the old id — showing, or in a tab's memory — is on the new one.
#[test]
fn a_conversation_page_follows_its_session_to_the_id_its_log_gives_it() {
    let snapshot = busy("cursor-dark");
    let target = pod_target(&snapshot);
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    window.run(baboon_app::Act::Open { page: Page::Agent { id: "codex:pid-4242".into() }, beside: false });
    window.run(baboon_app::Act::Open { page: Page::Agent { id: "claude:bystander".into() }, beside: true });
    let agents = |shell: &Shell| {
        let mut ids: Vec<String> = shell
            .selection
            .layout
            .panes()
            .into_iter()
            .flat_map(|pane| pane.tabs.iter())
            .filter_map(|page| match page {
                Page::Agent { id } => Some(id.clone()),
                _ => None,
            })
            .collect();
        ids.sort();
        ids.dedup();
        ids
    };
    assert_eq!(window.read(agents), ["claude:bystander", "codex:pid-4242"]);
    window.update(|shell, cx| shell.follow_sessions(vec![("codex:pid-4242".into(), "codex:019a-thread".into())], cx));
    assert_eq!(window.read(agents), ["claude:bystander", "codex:019a-thread"]);
    // Nothing moved is nothing done.
    window.update(|shell, cx| shell.follow_sessions(Vec::new(), cx));
    assert_eq!(window.read(agents), ["claude:bystander", "codex:019a-thread"]);
}

/// Git's status letter is not a content version: a second edit leaves the file `M` and the list
/// exactly as it was, and the diff showing is still read again.
#[test]
fn another_edit_that_keeps_the_same_status_still_shows_its_diff() {
    let folder = repository("m-to-m");
    let (snapshot, target, path) = on_repository("cursor-dark", &folder);
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    window.run(baboon_app::Act::ToggleChanges { path: path.clone() });
    let at = path.clone();
    window.until("the list and the first diff", move |shell| {
        shell.changes.get(&at).is_some_and(|state| state.list.is_some() && state.shown.is_some())
    });
    // The unstaged change to the source file, picked.
    let file = window.read({
        let at = path.clone();
        move |shell| shell.changes[&at].unstaged().into_iter().find(|file| file.path == "src/session/refresh.rs").cloned().unwrap()
    });
    let at = path.clone();
    window.update(move |shell, cx| shell.select_change(&at, file, baboon_core::changes::DiffSide::Unstaged, false, cx));
    let shows = |needle: &'static str| {
        let at = path.clone();
        move |shell: &Shell| {
            shell
                .changes
                .get(&at)
                .and_then(|state| state.shown.clone())
                .is_some_and(|shown| shown.lines.iter().any(|line| line.text.contains(needle)))
        }
    };
    window.until("the first edit", shows("was unbounded"));
    let (list_before, added_before) = window.read({
        let at = path.clone();
        move |shell| (shell.changes[&at].list.clone(), shell.changes[&at].shown.as_ref().map(|shown| shown.added))
    });
    // Another edit: still modified, the list is what it was.
    let source = std::fs::read_to_string(folder.join("src/session/refresh.rs")).unwrap();
    std::fs::write(folder.join("src/session/refresh.rs"), source.replace("step_40();", "step_40(); // and a second edit")).unwrap();
    let at = path.clone();
    window.update(move |shell, cx| shell.load_changes(&at, cx));
    window.until("the second edit", shows("and a second edit"));
    let (list_after, added_after) = window.read({
        let at = path.clone();
        move |shell| (shell.changes[&at].list.clone(), shell.changes[&at].shown.as_ref().map(|shown| shown.added))
    });
    assert_eq!(list_before, list_after, "the list did not change: the letter is still M");
    assert_eq!(added_after, added_before.map(|added| added + 1));
    let _ = std::fs::remove_dir_all(&folder);
}

/// Pods chosen on the Pods page are deleted together: a click ticks a tile while choosing, the
/// bar counts them, one sheet asks about all of them, and one operation takes them in turn.
#[test]
fn several_pods_chosen_on_the_page_are_deleted_as_one() {
    use baboon_app::pods::ChooseAct;
    use baboon_app::sheets::{Sheet, SheetAct};
    let (mut api, base) = live_project("several-pods");
    for name in ["one", "two", "three"] {
        let args = json!({ "name": name });
        api.call_tool("create_pod", args.as_object().unwrap()).unwrap();
    }
    let project = uuid::Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap();
    let root = base.join("proj");
    let mut window = Driven::open_live(1400.0, 880.0, api);
    window.until("the three pods", |shell| baboon_app::pods::selectable(shell).len() == 3);
    assert!(!window.read(|shell| shell.pod_selection.active()));
    // Choosing begins from the bar, or from a ⌘-click on a tile; then a click ticks.
    window.run(baboon_app::Act::Choose(ChooseAct::Begin(Some((project, "one".into())))));
    window.run(baboon_app::Act::Choose(ChooseAct::Toggle(project, "three".into())));
    window.run(baboon_app::Act::Choose(ChooseAct::Toggle(project, "two".into())));
    window.run(baboon_app::Act::Choose(ChooseAct::Toggle(project, "two".into())));
    // A pod that is not on screen cannot be chosen.
    window.run(baboon_app::Act::Choose(ChooseAct::Toggle(project, "nowhere".into())));
    let chosen = |shell: &Shell| {
        let on_screen = baboon_app::pods::selectable(shell);
        let mut slugs: Vec<String> = shell.pod_selection.chosen(&on_screen).into_iter().map(|pod| pod.slug.clone()).collect();
        slugs.sort();
        slugs
    };
    assert_eq!(window.read(chosen), ["one", "three"]);
    window.settle();
    window.picture("pods-choosing");
    // All, none, and Escape stops choosing.
    window.run(baboon_app::Act::Choose(ChooseAct::All));
    assert_eq!(window.read(chosen).len(), 3);
    window.run(baboon_app::Act::Choose(ChooseAct::None));
    assert!(window.read(|shell| shell.pod_selection.active()) && window.read(chosen).is_empty());
    window.run(baboon_app::Act::Choose(ChooseAct::End));
    assert!(!window.read(|shell| shell.pod_selection.active()));

    // One sheet for the two of them.
    window.run(baboon_app::Act::Choose(ChooseAct::Begin(Some((project, "one".into())))));
    window.run(baboon_app::Act::Choose(ChooseAct::Toggle(project, "three".into())));
    window.run(baboon_app::Act::Choose(ChooseAct::Delete));
    assert!(!window.read(|shell| shell.pod_selection.active()), "asking ends the choosing");
    window.until("what runs in them", |shell| matches!(&shell.sheet, Some(Sheet::DeletePod(sheet)) if sheet.preview.is_some()));
    let asked = window.read(|shell| match &shell.sheet {
        Some(Sheet::DeletePod(sheet)) => std::iter::once(&sheet.pod).chain(&sheet.others).map(|pod| pod.slug.clone()).collect::<Vec<_>>(),
        _ => Vec::new(),
    });
    assert_eq!(asked.len(), 2);
    assert!(asked.contains(&"one".to_string()) && asked.contains(&"three".to_string()));
    window.settle();
    window.picture("sheet-delete-pods");
    window.run(baboon_app::Act::Sheet(SheetAct::Submit));
    window.until("the pods to go", |shell| shell.operations.shown().is_some_and(|progress| progress.is_finished));
    let gone = window.read(|shell| shell.operations.shown().unwrap());
    assert_eq!((gone.headline().as_str(), gone.subject.as_str()), ("Pods deleted", "2 pods"), "{:?}", gone.steps);
    assert_eq!(gone.steps.len(), 2, "a step a pod");
    for slug in ["one", "three"] {
        assert!(!root.join(format!("api.worktrees/api.{slug}")).exists(), "{slug} is gone");
    }
    assert!(root.join("api.worktrees/api.two").exists(), "the one not chosen is kept");
    window.until("only the one kept", |shell| {
        baboon_app::pods::selectable(shell).iter().map(|pod| pod.slug.as_str()).collect::<Vec<_>>() == ["two"]
    });
    window.run(baboon_app::Act::Sheet(SheetAct::Clear(gone.id)));

    // What a delete chose is what the next one starts with: the branches, kept in the settings.
    assert_eq!(window.state_file(&base)["settings"]["deleteBranchOnPodDelete"], json!(false));
    window.run(baboon_app::Act::Sheet(SheetAct::DeletePod { project, slug: "two".into() }));
    window.until("what runs in it", |shell| matches!(&shell.sheet, Some(Sheet::DeletePod(sheet)) if sheet.preview.is_some()));
    assert!(window.read(|shell| matches!(&shell.sheet, Some(Sheet::DeletePod(sheet)) if !sheet.branches && !sheet.sessions)));
    window.run(baboon_app::Act::Sheet(SheetAct::Toggle(baboon_app::sheets::DeleteChoice::Branches)));
    window.run(baboon_app::Act::Sheet(SheetAct::Submit));
    window.until("the last pod to go", |shell| shell.operations.shown().is_some_and(|progress| progress.is_finished));
    assert_eq!(git(&root.join("api"), &["branch", "--list", "two"]).trim(), "");
    let kept = window.state_file(&base)["settings"].clone();
    assert_eq!((&kept["deleteBranchOnPodDelete"], &kept["deleteSessionsOnPodDelete"]), (&json!(true), &json!(false)));
    drop(window);
    let _ = std::fs::remove_dir_all(&base);
}

/// The top bar is a fit: wide it shows every button and the tabs' titles; narrow it folds the
/// switcher to glyphs and the buttons into one More menu that still names every one of them.
#[test]
fn a_narrow_top_bar_folds_its_buttons_into_a_menu_that_names_them_all() {
    use baboon_core::toolbar::Density;
    let mut wide = Driven::open(1700.0, 700.0, fixture("cursor-dark", ProjectScope::Current), |_| {});
    let layout = wide.read(|shell| baboon_app::topbar::layout(shell, 1700.0));
    assert!(!layout.folds(), "{layout:?}");
    wide.picture("topbar-wide");
    drop(wide);

    let mut window = Driven::open(900.0, 700.0, fixture("cursor-dark", ProjectScope::Current), |_| {});
    let layout = window.read(|shell| baboon_app::topbar::layout(shell, 900.0));
    assert!(layout.folds(), "{layout:?}");
    // The same window zoomed in has fewer points to lay the bar out in, and never holds more.
    let zoomed = window.read(|shell| {
        let mut inventory = baboon_app::topbar::inventory(shell);
        inventory.zoom_percent = "120%".into();
        baboon_core::toolbar::Layout::resolve(900.0 / 1.2, 1.2, &inventory)
    });
    assert!(zoomed.density <= layout.density);
    let titles = window
        .read(move |shell| baboon_app::topbar::more_menu(shell, &layout).iter().map(|item| item.title().to_string()).collect::<Vec<_>>());
    for expected in ["Next Favourite Theme", "Theme", "Jump to Anything…", "Open a Terminal at the Project", "Settings…"] {
        assert!(titles.iter().any(|title| title == expected), "{expected} is in the More menu: {titles:?}");
    }
    for title in ["Keep Awake", "Awake Options…"] {
        assert_eq!(titles.iter().any(|found| found == title), baboon_core::platform::KEEPS_AWAKE, "{title}");
    }
    window.settle();
    window.picture("topbar-folded");
    // Narrower still, the filter is a glyph and the clocks are gone.
    let tight = window.read(|shell| baboon_app::topbar::layout(shell, 560.0));
    assert_eq!((tight.density, tight.clock_limit(), tight.filter_width()), (Density::Tight, 0, None));
}

/// Before its pods the Pods page says what is open outside them — a worktree with a tab or a
/// Cursor window that belongs to no pod — and what the last scan could not read.
#[test]
fn the_pods_page_lists_worktrees_open_outside_any_pod_and_what_a_scan_could_not_read() {
    let mut window = Driven::open(1280.0, 820.0, fixture("cursor-dark", ProjectScope::Current), |_| {});
    assert!(window.read(|shell| baboon_app::pods::also_open(shell).is_empty()), "nothing is open outside the pods yet");
    // A main checkout opened as a tab, and a folder no scan lists.
    let main = "/tmp/demo/api".to_string();
    window.update({
        let main = main.clone();
        move |shell, cx| {
            std::sync::Arc::make_mut(&mut shell.snapshot).worktrees.insert(
                main.clone(),
                baboon_core::models::Worktree {
                    repo_name: "api".into(),
                    path: main.clone(),
                    head: "0123456789abcdef".into(),
                    branch: Some("main".into()),
                    is_main: true,
                    is_locked: false,
                    is_prunable: false,
                    is_repository: true,
                },
            );
            shell.selection.open.push(Target::Worktree { path: main });
            shell.selection.open.push(Target::Worktree { path: "/tmp/elsewhere/scratch".into() });
            std::sync::Arc::make_mut(&mut shell.snapshot).scan_errors = vec!["billing: not a git repository".into()];
            cx.notify();
        }
    });
    let listed = window.read(|shell| baboon_app::pods::also_open(shell).into_iter().map(|worktree| worktree.path).collect::<Vec<_>>());
    assert!(listed.contains(&main) && listed.contains(&"/tmp/elsewhere/scratch".to_string()), "{listed:?}");
    assert_eq!(listed.len(), 2, "a pod's own worktrees are not listed: {listed:?}");
    window.settle();
    window.picture("pods-also-open");
}

/// A pod's tile wears its Cursor windows as the window's own dots: close and minimize while
/// one is up, restore when all are down.
#[test]
fn a_pod_tile_wears_its_cursor_windows_as_dots() {
    use baboon_core::windows::WindowState;
    let mut window = Driven::open(1280.0, 820.0, fixture("cursor-dark", ProjectScope::Current), |_| {});
    let pods: Vec<Vec<String>> =
        window.read(|shell| baboon_app::pods::selectable(shell).iter().take(2).map(|pod| pod.member_paths()).collect());
    assert_eq!(pods.len(), 2);
    window.update({
        let pods = pods.clone();
        move |shell, cx| {
            let snapshot = std::sync::Arc::make_mut(&mut shell.snapshot);
            snapshot.windows_readable = true;
            for path in &pods[0] {
                snapshot.windows.insert(path.clone(), WindowState { open: 1, minimized: 0 });
            }
            for path in &pods[1] {
                snapshot.windows.insert(path.clone(), WindowState { open: 2, minimized: 2 });
            }
            cx.notify();
        }
    });
    let (up, down, none) = window.read(move |shell| {
        let of = |paths: &[String]| baboon_app::badges::windows_of(&shell.snapshot.windows, paths.iter().map(String::as_str));
        (of(&pods[0]), of(&pods[1]), of(&["/nowhere".to_string()]))
    });
    assert!(up.is_open() && !up.all_minimized());
    assert!(down.is_open() && down.all_minimized());
    assert!(!none.is_open());
    window.settle();
    window.picture("pods-window-dots");
}

/// The New Pod sheet knows a pod of the same name: its repositories are settled and the rest
/// are added to it. A repository made from the sheet comes back selected, with no pod of its own.
#[test]
fn the_new_pod_sheet_adds_to_a_pod_that_exists_and_makes_a_repository_on_the_way() {
    use baboon_app::repo_sheets::{Kind, RepoAct};
    use baboon_app::sheets::{Sheet, SheetAct};
    let (mut api, base) = live_project("newpod-more");
    api.call_tool("create_pod", json!({ "name": "one" }).as_object().unwrap()).unwrap();
    let project = Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap();
    let mut window = Driven::open_live(1280.0, 900.0, api);
    window.until("the pod", move |shell| shell.pod(project, "one").is_some());
    window.run(baboon_app::Act::Sheet(SheetAct::NewPod(None)));
    window.until("the trackers", |shell| matches!(&shell.sheet, Some(Sheet::NewPod(sheet)) if sheet.trackers.is_some()));
    assert!(window.read(|shell| matches!(&shell.sheet, Some(Sheet::NewPod(sheet)) if sheet.room_problem.is_none())));
    window.type_text("one");
    let members = window.read(move |shell| {
        shell.pod(project, "one").map(|pod| pod.members.iter().map(|member| member.repo_name.clone()).collect::<Vec<_>>())
    });
    assert_eq!(members, Some(vec!["api".to_string()]), "the pod has api already");

    // A repository made on the way: the same sheet, no pod of its own, selected when it is there.
    window.run(baboon_app::Act::Repo(RepoAct::NewForPod));
    assert!(window.read(
        |shell| matches!(&shell.repo_sheet, Some(sheet) if sheet.for_pod && matches!(&sheet.kind, Kind::New(new) if !new.then.pod()))
    ));
    window.update(|shell, cx| {
        let Kind::New(new) = &shell.repo_sheet.as_ref().unwrap().kind else { panic!("the New Repository sheet") };
        new.name.clone().update(cx, |input, cx| input.set_text("side", cx));
    });
    window.run(baboon_app::Act::Repo(RepoAct::Create));
    window.until("the repository", |shell| shell.repo_sheet.is_none());
    assert!(base.join("proj/side/.git").exists());
    assert!(!base.join("proj/side.worktrees").exists(), "it got no pod of its own");
    let (chosen, listed) = window.read(|shell| match &shell.sheet {
        Some(Sheet::NewPod(sheet)) => (sheet.repos.contains("side"), sheet.project.repos.iter().any(|repo| repo.name == "side")),
        _ => (false, false),
    });
    assert!(chosen && listed, "the New Pod sheet is still up, with the repository selected");
    window.settle();
    window.picture("sheet-new-pod-existing");

    // Created: the pod that was there gains the worktrees, api's is left as it was.
    window.run(baboon_app::Act::Sheet(SheetAct::Submit));
    window.until("the pod to grow", |shell| shell.operations.shown().is_some_and(|progress| progress.is_finished));
    assert!(base.join("proj/side.worktrees/side.one").exists());
    window.until("its members", move |shell| shell.pod(project, "one").is_some_and(|pod| pod.members.len() >= 2));
    drop(window);
    let _ = std::fs::remove_dir_all(&base);
}

/// A folder with work in it becomes the repository: the sheet offers it once the name is typed,
/// says what is wrong until it is taken, and the files go into the first commit on the branch asked for.
#[test]
fn a_folder_with_files_is_adopted_as_a_new_repository_on_the_branch_asked_for() {
    use baboon_app::repo_sheets::{Kind, RepoAct};
    let (api, base) = live_project("adopt");
    std::fs::create_dir_all(base.join("proj/started")).unwrap();
    std::fs::write(base.join("proj/started/notes.txt"), "begun before git\n").unwrap();
    let mut window = Driven::open_live(1280.0, 900.0, api);
    let run = |window: &mut Driven, act: RepoAct| window.run(baboon_app::Act::Repo(act));
    run(&mut window, RepoAct::New);
    window.type_text("started");
    let state = |window: &mut Driven| {
        window.read(|shell| match &shell.repo_sheet.as_ref().unwrap().kind {
            Kind::New(new) => (new.folder_has_files, new.name_problem.clone()),
            _ => Default::default(),
        })
    };
    let (has_files, problem) = state(&mut window);
    assert!(has_files);
    assert!(problem.as_deref().is_some_and(|problem| problem.ends_with("exists and is not empty.")), "{problem:?}");
    window.picture("new-repo-adopt");
    run(&mut window, RepoAct::Adopt);
    assert_eq!(state(&mut window), (true, None));
    run(&mut window, RepoAct::Then(baboon_app::repo_sheets::Then::Nothing));
    run(&mut window, RepoAct::ByDefault);
    window.update(|shell, cx| {
        let Kind::New(new) = &shell.repo_sheet.as_ref().unwrap().kind else { panic!("the New Repository sheet") };
        new.branch.clone().update(cx, |input, cx| input.set_text("trunk", cx));
    });
    run(&mut window, RepoAct::Create);
    window.until("the repository", |shell| shell.repo_sheet.is_none());
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git").arg("-C").arg(base.join("proj/started")).args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    assert_eq!(git(&["branch", "--show-current"]), "trunk");
    assert!(git(&["ls-files"]).lines().any(|file| file == "notes.txt"), "the folder's file is in the first commit");
    window.until("in new pods by default", |shell| {
        shell.snapshot.selected().is_some_and(|project| project.repos.iter().any(|repo| repo.name == "started" && repo.include_by_default))
    });
    drop(window);
    let _ = std::fs::remove_dir_all(&base);
}

/// A pod's card on the Overview says when its worktree was left on another branch and offers
/// the way back, and links the pod an agent there made for itself.
#[test]
fn an_overview_card_offers_the_way_back_to_the_pods_branch_and_links_what_an_agent_made() {
    let (mut api, base) = live_project("overview-card");
    for name in ["Parent", "Child"] {
        api.call_tool("create_pod", json!({ "name": name, "repos": ["api"] }).as_object().unwrap()).unwrap();
    }
    let at = |slug: &str| base.join(format!("proj/api.worktrees/api.{slug}")).to_string_lossy().into_owned();
    let (parent, child) = (at("parent"), at("child"));
    // What the agent ran, as its log records it: the parent made the child.
    let folder =
        base.join("home/.claude/projects").join(baboon_core::sessions::claude_project_folder(&baboon_core::sessions::canonical(&parent)));
    std::fs::create_dir_all(&folder).unwrap();
    let lines = [
        json!({ "type": "user", "cwd": parent, "timestamp": "2026-09-28T02:41:52Z", "message": { "content": "Split the work into a branch of its own" } }),
        json!({ "type": "assistant", "timestamp": "2026-09-28T02:42:00Z", "message": { "content": [{ "type": "tool_use", "name": "Bash", "input": { "command": format!("git worktree add -b child {child}") } }] } }),
    ];
    std::fs::write(folder.join("0a0a0a0a-0000-4000-8000-000000000021.jsonl"), lines.map(|line| line.to_string()).join("\n") + "\n")
        .unwrap();
    // And left the worktree on a branch of its own.
    git(std::path::Path::new(&parent), &["checkout", "-q", "-b", "elsewhere"]);

    let project = Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap();
    let mut window = Driven::open_live(1400.0, 900.0, api);
    window.until("the pods", move |shell| shell.pod(project, "parent").is_some() && shell.pod(project, "child").is_some());
    window.run(baboon_app::Act::OpenPod { project, slug: "parent".into() });
    // Refresh looks at what runs now, as the app's clock does every few seconds.
    window.settle();
    window.run(baboon_app::Act::Refresh);
    let here = parent.clone();
    window.until("the branch it was left on", move |shell| shell.snapshot.branch_away.get(&here) == Some(&("parent".to_string(), true)));
    let here = parent.clone();
    window.until("what the agent made", move |shell| {
        shell.snapshot.spinoffs.get(&here).is_some_and(|made| made.len() == 1 && made[0].1 == "child" && made[0].2 == "Child")
    });
    window.run(baboon_app::Act::OverviewNote);
    window.settle();
    window.picture("overview-card-away");
    // The sidebar has the same thread, under the graph: a row that opens the pod.
    let rows = window.read(|shell| {
        let target = shell.selection.workbench.clone().unwrap();
        let worktrees = baboon_app::workbench::worktrees(&shell.snapshot, &target);
        baboon_app::workbench::sidebar::items(shell, &worktrees)
            .iter()
            .filter_map(|item| match item {
                baboon_app::workbench::sidebar::Item::Spinoff { slug, name, .. } => Some((slug.clone(), name.clone())),
                _ => None,
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(rows, [("child".to_string(), "Child".to_string())]);

    // Back to the pod's branch: the worktree is clean and nothing works there.
    window.run(baboon_app::Act::ReturnToPodBranch(parent.clone()));
    let here = parent.clone();
    window.until("the pod's branch again", move |shell| !shell.snapshot.branch_away.contains_key(&here));
    let out = std::process::Command::new("git").arg("-C").arg(&parent).args(["branch", "--show-current"]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "parent");
    assert!(window.read(|shell| shell.sheet.is_none()), "nothing went wrong, so nothing is said");
    drop(window);
    let _ = std::fs::remove_dir_all(&base);
}

/// What one whole frame of the window costs to build (render, layout, prepaint, paint), on the
/// Pods page and in a busy pod: what a breathing mark spends per frame, since the window is
/// drawn whole. Run with `--release --ignored` and read the printed figures.
#[test]
#[ignore]
fn a_frame_of_the_window_costs_probe() {
    let snapshot = busy("cursor-dark");
    let target = pod_target(&snapshot);
    for (name, open_pod) in [("pods", false), ("workbench", true)] {
        let target = target.clone();
        let mut window = Driven::open(1440.0, 900.0, snapshot.clone(), move |shell| {
            if open_pod {
                shell.selection.activate_workbench(&target)
            }
        });
        let mut times = Vec::new();
        for _ in 0..80 {
            window.update(|_, cx| cx.notify());
            let started = std::time::Instant::now();
            window.cx.update_window(window.window.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
            times.push(started.elapsed().as_secs_f64() * 1000.0);
        }
        times.sort_by(f64::total_cmp);
        let mean = times.iter().sum::<f64>() / times.len() as f64;
        println!("frame probe {name}: mean {mean:.2} ms, median {:.2} ms, p95 {:.2} ms", times[40], times[76]);
    }
}

/// Every drawn tab icon, large: still, then at three moments of its flourish, then (Git Ops)
/// the orb a working review shows. A picture to look at, and a check that every pose draws.
#[test]
fn every_tab_icon_is_drawn_still_and_in_flight() {
    use baboon_app::glyphs::{pose, tab_icon};
    use baboon_app::motion::Motion;
    struct Gallery;
    impl gpui::Render for Gallery {
        fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            let ink: gpui::Hsla = gpui::rgb(0x2a2a2a).into();
            let fire: gpui::Hsla = gpui::rgb(0xff8a1f).into();
            let views = [
                MainView::Pods,
                MainView::Repos,
                MainView::GitOps,
                MainView::Grotto,
                MainView::DockedApps,
                MainView::SiliconBurn,
                MainView::PulseDeck,
            ];
            let mut grid = gpui::div().flex().flex_col().gap(px(14.0)).p(px(16.0)).bg(gpui::white()).size_full();
            for view in views {
                let mut line = gpui::div().flex().items_center().gap(px(22.0));
                for (index, at) in [None, Some(0.2), Some(0.5), Some(0.8)].into_iter().enumerate() {
                    let mut motion = Motion::frozen_at(10.0);
                    if let Some(at) = at {
                        motion.note_page(Some((MainView::Pods, view != MainView::DockedApps)));
                        motion.note_page(Some((view, index % 2 == 0)));
                        motion.frozen = Some(10.0 + at * baboon_app::motion::FLOURISH);
                    }
                    let locked = if view == MainView::DockedApps { index % 2 == 0 } else { true };
                    line = line.child(tab_icon(pose(&motion, view, at.is_some(), false, locked, ink, fire), 60.0));
                }
                if view == MainView::GitOps {
                    for at in [10.0, 10.7] {
                        let motion = Motion::frozen_at(at);
                        line = line.child(tab_icon(pose(&motion, view, false, true, true, ink, fire), 60.0));
                    }
                }
                grid = grid.child(line);
            }
            // The agents' marks: still, then working at three moments of a turn.
            let mut marks = gpui::div().flex().items_center().gap(px(22.0));
            for provider in [Provider::ClaudeCode, Provider::Codex, Provider::Droid, Provider::Crush] {
                marks = marks.child(baboon_app::workbench::sidebar::provider_mark(provider, 40.0));
                for at in [10.0, 10.8, 11.6] {
                    let motion = Motion::frozen_at(at);
                    marks = marks.child(baboon_app::workbench::sidebar::provider_mark_live(provider, 40.0, true, &motion));
                }
            }
            grid.child(marks)
        }
    }
    let mut cx = context();
    let window = cx.open_window(size(px(1100.0), px(720.0)), |_, cx| cx.new(|_| Gallery)).unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
    let image = cx.capture_screenshot(window.into()).unwrap();
    image.save(out("tab-icons")).unwrap();
}

/// The page switcher's selection is one capsule that travels from the page left to the page
/// chosen, settling a little past and back; it is a still capsule where nothing moves.
#[test]
fn the_switchers_capsule_travels_to_the_page_chosen() {
    let mut window = Driven::open(1280.0, 820.0, fixture("cursor-dark", ProjectScope::Current), |_| {});
    let at = |window: &mut Driven, seconds: f64| {
        window.update(move |shell, cx| {
            shell.motion.frozen = Some(seconds);
            cx.notify();
        });
        window.settle();
        window.read(|shell| shell.motion.slide_drawn("switcher").map(|bounds| f32::from(bounds.origin.x)).unwrap())
    };
    let pods = at(&mut window, 10.0);
    window.run(baboon_app::Act::ShowMainView(MainView::Repos));
    let leaving = at(&mut window, 10.0);
    let between = at(&mut window, 10.12);
    window.picture("switcher-capsule-travelling");
    let arrived = at(&mut window, 11.0);
    assert!((leaving - pods).abs() < 0.5, "it sets off from where it was: {pods} {leaving}");
    assert!(pods < between && between < arrived + 4.0, "on its way: {pods} {between} {arrived}");
    assert!(window.read(|shell| shell.motion_wanted()), "a frozen clock counts as moving");
    let repos = window.read(|shell| shell.motion.slide_drawn("switcher").unwrap());
    assert!(f32::from(repos.origin.x) > pods + 40.0);
}

/// A central that says what it was asked, with macOS's answer and the devices' readings made up.
struct RecordedCentral {
    said: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
    described: std::rc::Rc<std::cell::Cell<bool>>,
    allowed: std::rc::Rc<std::cell::Cell<baboon_core::bt::Authorization>>,
    readings: std::rc::Rc<std::cell::RefCell<Vec<baboon_core::bluetooth::LiveReading>>>,
}

impl baboon_app::pulse_bluetooth::Central for RecordedCentral {
    fn usage_described(&self) -> bool {
        self.described.get()
    }
    fn authorization(&self) -> baboon_core::bt::Authorization {
        self.allowed.get()
    }
    fn start(&self) {
        self.said.borrow_mut().push("start".into());
    }
    fn resume(&self) {
        self.said.borrow_mut().push("resume".into());
    }
    fn pause(&self) {
        self.said.borrow_mut().push("pause".into());
    }
    fn rescan(&self) {
        self.said.borrow_mut().push("rescan".into());
    }
    fn readings(&self) -> Vec<baboon_core::bluetooth::LiveReading> {
        self.readings.borrow().clone()
    }
}

#[test]
fn the_juice_card_asks_other_makers_devices_only_once_bluetooth_is_allowed() {
    use baboon_app::pulse::PulseAct;
    use baboon_app::pulse_bluetooth::CentralNews;
    use baboon_core::bluetooth::{Access, Entry, LiveReading};
    use baboon_core::bt::Authorization;
    use std::rc::Rc;
    let (mut api, base) = live_project("pulse-bluetooth");
    api.engine.update_pulse_deck_settings(|settings| settings.enabled = true);
    let said = Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let described = Rc::new(std::cell::Cell::new(false));
    let allowed = Rc::new(std::cell::Cell::new(Authorization::NotDetermined));
    let readings = Rc::new(std::cell::RefCell::new(Vec::new()));
    let central =
        RecordedCentral { said: said.clone(), described: described.clone(), allowed: allowed.clone(), readings: readings.clone() };
    // Tall enough that the Juice left card is on screen.
    let mut window = Driven::open_live(1400.0, 2000.0, api);
    let counter = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    window.update(move |shell, _| {
        shell.pulse.reader = Some(Box::new(move || Box::new(MadeUpMac { reads: counter.clone() })));
        shell.pulse.now = Some(baboon_core::time::parse_iso("2026-12-18T09:41:07Z").unwrap());
        // macOS lists a keyboard from another maker, with no level of its own.
        shell.pulse.battery_reader = Some(std::sync::Arc::new(|| {
            Some(vec![Entry {
                name: "Old Keyboard".into(),
                address: Some("AA:03".into()),
                minor_type: Some("Keyboard".into()),
                parts: vec![],
            }])
        }));
        shell.pulse.central.central = Some(Rc::new(central));
    });
    let access = |window: &mut Driven| window.read(|shell| shell.pulse.bluetooth.access);
    // The deck's look every half second, by hand: timers here run on the test's clock.
    let look = |window: &mut Driven| window.update(|shell, cx| shell.pulse_read(cx));

    // A process that does not say why it uses Bluetooth never makes a central, even asked.
    window.run(baboon_app::Act::ShowMainView(MainView::PulseDeck));
    look(&mut window);
    window.until("the batteries", |shell| shell.pulse.bluetooth.has_read);
    assert_eq!(access(&mut window), Access::Unavailable);
    window.run(baboon_app::Act::Pulse(PulseAct::AllowBluetooth));
    assert!(!said.borrow().contains(&"start".to_string()), "no central without the usage string");

    // macOS has not asked yet: opening the page makes nothing; the card offers to ask.
    window.run(baboon_app::Act::ShowMainView(MainView::Pods));
    look(&mut window);
    described.set(true);
    window.run(baboon_app::Act::ShowMainView(MainView::PulseDeck));
    look(&mut window);
    window.until("not asked", |shell| shell.pulse.bluetooth.access == Access::NotAsked);
    assert!(!said.borrow().contains(&"start".to_string()), "opening the page asks nothing");
    window.picture("pulse-bluetooth-ask");

    // The click makes the central (macOS asks then), and reading starts.
    window.run(baboon_app::Act::Pulse(PulseAct::AllowBluetooth));
    assert!(said.borrow().ends_with(&["start".to_string(), "resume".to_string()]));
    window.update(|shell, cx| shell.pulse_bluetooth_news(CentralNews::State(5), cx));
    assert_eq!(access(&mut window), Access::Allowed);
    // The keyboard answers: its level joins macOS's entry, read from the device.
    readings.borrow_mut().push(LiveReading { name: "Old Keyboard".into(), percent: 64 });
    window.update(|shell, cx| shell.pulse_bluetooth_news(CentralNews::Changed, cx));
    let keyboard = window.read(|shell| shell.pulse.bluetooth.devices.iter().find(|device| device.name == "Old Keyboard").cloned().unwrap());
    assert_eq!((keyboard.percent(), keyboard.live), (Some(64), true));
    window.picture("pulse-bluetooth-allowed");

    // Read again: the devices are asked again too.
    let before = said.borrow().iter().filter(|word| *word == "rescan").count();
    window.run(baboon_app::Act::Pulse(PulseAct::ReadBatteries));
    assert!(said.borrow().iter().filter(|word| *word == "rescan").count() > before);

    // Hidden, the app's links go and the reading stays for the bar; shown, asked again.
    window.run(baboon_app::Act::ShowMainView(MainView::Pods));
    look(&mut window);
    window.until("paused", |_| said.borrow().last().map(String::as_str) == Some("pause"));
    assert_eq!(window.read(|shell| shell.pulse.bluetooth.devices.iter().find_map(|device| device.percent())), Some(64));
    window.run(baboon_app::Act::ShowMainView(MainView::PulseDeck));
    look(&mut window);
    window.until("resumed", |_| {
        said.borrow().last().map(String::as_str) == Some("resume") || said.borrow().last().map(String::as_str) == Some("rescan")
    });
    assert_eq!(said.borrow().iter().filter(|word| *word == "start").count(), 1, "the central is made once");

    // Bluetooth switched off, then the permission taken away: the card says each.
    window.update(|shell, cx| shell.pulse_bluetooth_news(CentralNews::State(4), cx));
    assert_eq!(access(&mut window), Access::Off);
    window.picture("pulse-bluetooth-off");
    window.update(|shell, cx| shell.pulse_bluetooth_news(CentralNews::State(3), cx));
    assert_eq!(access(&mut window), Access::Denied);
    window.picture("pulse-bluetooth-denied");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn settings_open_in_a_window_of_their_own_and_go_with_it() {
    use baboon_app::settings::SettingsAct;
    use baboon_core::settings_catalog::Tab;
    let (api, base) = live_project("settings-window");
    let mut window = Driven::open_live(1400.0, 900.0, api);
    window.update(|shell, _| shell.settings_windowed = true);

    // Asked for, a window opens, titled with its pane; the main window keeps its page.
    window.run(baboon_app::Act::Settings(SettingsAct::Open(None)));
    window.until("the settings window", |shell| shell.settings_window().is_some());
    window.until("the settings to be read", |shell| !shell.settings.data_folder.is_empty());
    assert!(window.read(|shell| shell.settings.open && !shell.settings_cover()));
    assert_eq!(window.read(|shell| shell.settings_title()), "General");
    let settings = window.read(|shell| shell.settings_window().unwrap());
    let size = window.cx.update_window(settings, |_, settings, _| settings.bounds().size).unwrap();
    assert_eq!((f32::from(size.width), f32::from(size.height)), (880.0, 640.0));
    let shot = |window: &mut Driven, name: &str| {
        window.settle();
        let settings = window.read(|shell| shell.settings_window().unwrap());
        window.cx.capture_screenshot(settings).unwrap().save(out(name)).unwrap();
    };
    shot(&mut window, "settings-window");
    window.picture("settings-window-main");

    // Asked for again, the same window comes forward on the pane asked for.
    window.run(baboon_app::Act::Settings(SettingsAct::Open(Some(Tab::Headroom))));
    assert_eq!(window.read(|shell| shell.settings_window()), Some(settings));
    assert_eq!(window.read(|shell| shell.settings_title()), "Headroom");

    // A menu a pane opens is drawn in the settings window, not the main one.
    let shell = window.window.entity(&window.cx).unwrap();
    let choose = SettingsAct::Choose { path: vec!["headroom".into(), "minimumFreeDiskGB".into()] };
    window
        .cx
        .update_window(settings, |_, settings, cx| shell.update(cx, |shell, cx| shell.run(baboon_app::Act::Settings(choose), settings, cx)))
        .unwrap();
    window.settle();
    assert!(window.read(|shell| shell.menu.is_some() && shell.settings.menu_here));
    shot(&mut window, "settings-window-menu");
    // The beat leaves an open menu where it is.
    window.run(baboon_app::Act::Tick);
    assert!(window.read(|shell| shell.menu.is_some() && shell.settings.menu_here));
    window.run(baboon_app::Act::DismissMenu);

    // Beside the menu bar's panel, as the running app is: a pane picked in the settings window
    // shows there, and the settings stay open.
    let main: gpui::AnyWindowHandle = window.window.into();
    window.update(move |shell, _| shell.menu_bar.main_window = Some(main));
    let shell = window.window.entity(&window.cx).unwrap();
    for pane in [Tab::DockedApps, Tab::Appearance, Tab::Headroom] {
        let pick = baboon_app::Act::Settings(SettingsAct::Show(pane));
        window.cx.update_window(settings, |_, settings, cx| shell.update(cx, |shell, cx| shell.run(pick, settings, cx))).unwrap();
        window.settle();
        assert_eq!(window.read(|shell| (shell.settings.open, shell.settings_window())), (true, Some(settings)));
    }
    assert_eq!(window.read(|shell| shell.settings_title()), "Headroom");
    window.update(|shell, _| shell.menu_bar.main_window = None);

    // Going elsewhere in the main window leaves the settings window open.
    window.run(baboon_app::Act::ShowMainView(MainView::Repos));
    assert!(window.read(|shell| shell.settings.open && shell.settings_window().is_some()));

    // ⌘W in it puts it away.
    let keystroke = gpui::Keystroke::parse(if cfg!(target_os = "macos") { "cmd-w" } else { "ctrl-w" }).unwrap();
    window.cx.update_window(settings, |_, settings, cx| settings.dispatch_keystroke(keystroke, cx)).unwrap();
    window.settle();
    assert!(window.read(|shell| !shell.settings.open && shell.settings_window().is_none()));

    // Opened again and put away by the act: the window goes with it.
    window.run(baboon_app::Act::Settings(SettingsAct::Open(Some(Tab::Appearance))));
    window.until("the settings window again", |shell| shell.settings_window().is_some());
    window.run(baboon_app::Act::Settings(SettingsAct::Close));
    assert!(window.read(|shell| !shell.settings.open && shell.settings_window().is_none()));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_hosted_terminal_on_screen_is_as_seen_as_its_conversation() {
    use baboon_core::attention::{Event, Kind};
    let mut snapshot = busy("cursor-dark");
    let api = snapshot.groups[0].pods[0].members[0].worktree.path.clone();
    // The session in the app's own terminal stopped while the user was on another page.
    let hosted = snapshot.running[&api].iter().filter_map(|item| item.session.clone()).find(|session| session.session_id == "s1").unwrap();
    let event = Event {
        session_id: hosted.id(),
        kind: Kind::Finished,
        provider: hosted.provider,
        title: hosted.title.clone(),
        worktree_path: api.clone(),
        at: baboon_core::time::now_seconds() - 30.0,
    };
    snapshot.attention = vec![event];
    let target = pod_target(&snapshot);
    let mut window = Driven::open(1400.0, 900.0, snapshot, |_| {});
    // Its pod's tab, on the Overview: the terminal is not on screen, the mark stays.
    window.run(baboon_app::Act::SelectTab(target));
    window.run(baboon_app::Act::Tick);
    assert_eq!(window.read(|shell| shell.snapshot.attention.len()), 1, "the Overview is not the terminal");
    // The terminal's page shown: seeing it clears the mark, as its conversation would.
    let terminal = baboon_core::panes::Page::Terminal { id: Uuid::parse_str(TERMINAL).unwrap() };
    window.run(baboon_app::Act::Open { page: terminal, beside: false });
    window.run(baboon_app::Act::Tick);
    assert!(window.read(|shell| shell.snapshot.attention.is_empty()));
}

#[test]
fn a_crush_conversation_sees_a_reply_rewritten_in_place() {
    use baboon_core::conversation::Item;
    const WORKING: &str = "f236970e-f378-413a-95d6-e9eb9f0c6a1f";
    let folder = std::env::temp_dir().join(format!("baboon-app-crush-talk-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let database = folder.join(".crush").join(baboon_core::crush::FILE_NAME);
    assert!(baboon_core::crush::write_fixture(&database));
    let mut snapshot = busy("cursor-dark");
    let api = snapshot.running.keys().next().unwrap().clone();
    let session = snapshot.running.get_mut(&api).unwrap()[0].session.as_mut().unwrap();
    session.provider = Provider::Crush;
    session.session_id = WORKING.into();
    session.transcript = Some(database.clone());
    let id = session.id();
    let target = pod_target(&snapshot);
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    window.run(baboon_app::Act::Open { page: Page::Agent { id: id.clone() }, beside: false });
    let at = id.clone();
    window.until("the conversation", move |shell| shell.talks.get(&at).is_some_and(|talk| talk.loaded));
    // What the page holds: the prompts, the last reply's text, and whether the turn is open.
    let shape = |window: &mut Driven| {
        let at = id.clone();
        window.read(move |shell| {
            let turns = &shell.talks[&at].read.turns;
            let reply = turns.last().and_then(|turn| {
                turn.items.iter().rev().find_map(|item| if let Item::Reply(entry) = item { Some(entry.text.clone()) } else { None })
            });
            let prompts: Vec<String> = turns.iter().filter_map(|turn| turn.prompt.as_ref().map(|entry| entry.text.clone())).collect();
            (prompts, reply, turns.last().is_some_and(|turn| turn.open))
        })
    };
    assert_eq!(shape(&mut window), (vec!["Add a dark mode toggle".to_string()], None, true));

    // Crush writes the reply as it streams, then rewrites the same row when it finishes.
    let writer = baboon_core::crush::Writer::open(&database).unwrap();
    assert!(writer.exec(&format!(
        "INSERT INTO messages (id, session_id, role, parts, model, created_at, updated_at)
         VALUES ('reply', '{WORKING}', 'assistant', '[{{\"type\":\"text\",\"data\":{{\"text\":\"Adding\"}}}}]', 'claude-fable-5-1', strftime('%s','now'), strftime('%s','now'))"
    )));
    let at = id.clone();
    let read = move |shell: &baboon_app::Shell, text: &str| {
        shell.talks[&at]
            .read
            .turns
            .last()
            .is_some_and(|turn| turn.items.iter().any(|item| matches!(item, Item::Reply(entry) if entry.text == text)))
    };
    let streaming = read.clone();
    window.run(baboon_app::Act::Tick);
    window.until("the streamed reply", move |shell| streaming(shell, "Adding"));
    assert!(shape(&mut window).2, "no finish yet: still streaming");
    assert!(writer.exec(
        "UPDATE messages SET parts = '[{\"type\":\"text\",\"data\":{\"text\":\"Added the toggle.\"}},{\"type\":\"finish\",\"data\":{\"reason\":\"end_turn\",\"time\":1}}]' WHERE id = 'reply'"
    ));
    let finished = read.clone();
    window.run(baboon_app::Act::Tick);
    window.until("the rewritten reply", move |shell| finished(shell, "Added the toggle."));
    let (prompts, reply, open) = shape(&mut window);
    assert_eq!((prompts.len(), reply.as_deref(), open), (1, Some("Added the toggle."), false), "one turn, finished, its row rewritten");
    drop(writer);
    let _ = std::fs::remove_dir_all(&folder);
}

/// Ten thousand wide JSON lines, and ten thousand with one line of a megabyte: read whole, shown
/// a screen at a time, and scrolled to the end with only the rows on screen laid out.
#[test]
fn large_files_are_read_whole_and_laid_out_a_screen_at_a_time() {
    let (api, base) = live_project("large-files");
    let folder = base.join("proj/api");
    let path = folder.to_str().unwrap().to_string();
    let mut window = Driven::open_live(1400.0, 880.0, api);
    window.run(baboon_app::Act::OpenWorktree { path: path.clone() });

    let check = |window: &mut Driven, name: &str, text: &str| {
        let file = folder.join(name);
        std::fs::write(&file, text).unwrap();
        let file = file.to_str().unwrap().to_string();
        window.run(baboon_app::Act::OpenFile { path: file.clone(), beside: false, keep: false });
        let at = file.clone();
        window.until("the file's editor", move |shell| shell.files.editors.contains_key(&at));
        let at = file.clone();
        let editor = move |shell: &Shell| shell.files.editors[&at].clone();
        let read = window.update({
            let editor = editor.clone();
            move |shell, cx| {
                let editor = editor(shell).read(cx);
                (editor.text().len(), editor.buffer.line_count(), editor.drawn_rows())
            }
        });
        assert_eq!(read.0, text.len(), "{name}: read whole");
        assert_eq!(read.1, 10_000, "{name}");
        assert!(read.2.start == 0 && read.2.len() < 100, "{name}: the first screen, not the file: {:?}", read.2);
        // To the end: the last line is on screen, and still only a screen's rows are laid out.
        window.update({
            let editor = editor.clone();
            move |shell, cx| editor(shell).update(cx, |editor, cx| editor.go_to_line(10_000, cx))
        });
        window.settle();
        let drawn = window.update({
            let editor = editor.clone();
            move |shell, cx| editor(shell).read(cx).drawn_rows()
        });
        assert!(drawn.contains(&9_999) && drawn.len() < 100, "{name}: {drawn:?}");
        window.update(move |shell, cx| {
            let editor = editor(shell).read(cx);
            (editor.buffer.line(9_999).to_string(), editor.buffer.line(0).len(), editor.too_wide())
        })
    };

    let rows: Vec<String> = (1..=9_998)
        .map(|i| {
            format!(
                "  {{\"id\": {i}, \"description\": \"{}\", \"enabled\": true}}{}",
                "payload ".repeat(30),
                if i == 9_998 { "" } else { "," }
            )
        })
        .collect();
    let json = ["[".to_string()].into_iter().chain(rows).chain(["]".to_string()]).collect::<Vec<_>>().join("\n");
    let (last, _, wide) = check(&mut window, "wide.json", &json);
    assert_eq!((last.as_str(), wide), ("]", false));
    window.picture("large-json-end");

    let long = format!("const longValue = '{}';", "x".repeat(1024 * 1024));
    let text = std::iter::once(long.clone()).chain((2..=10_000).map(|i| format!("const value{i} = {i};"))).collect::<Vec<_>>().join("\n");
    let (last, first, wide) = check(&mut window, "long-line.js", &text);
    assert_eq!((last.as_str(), first), ("const value10000 = 10000;", long.len()), "the long line is kept whole");
    assert!(wide, "a line past the limit is cut on screen, and the file is not typed into");
    let _ = std::fs::remove_dir_all(&base);
}

/// An eight-megabyte file with every line changed: the Changes page reads the diff whole, off
/// the main thread, and draws it a screen at a time.
#[test]
fn a_dense_eight_megabyte_diff_is_shown_whole() {
    let (api, base) = live_project("dense-diff");
    let folder = base.join("proj/api");
    let path = folder.to_str().unwrap().to_string();
    let original: String = (1..=10_000)
        .map(|i| format!("{{\"id\": {i}, \"state\": \"original\", \"data\": \"{}\"}}", "x".repeat(800)))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(folder.join("wide.jsonl"), &original).unwrap();
    git(&folder, &["add", "."]);
    git(&folder, &["commit", "-q", "-m", "fixture"]);
    std::fs::write(folder.join("wide.jsonl"), original.replace("original", "modified")).unwrap();

    let mut window = Driven::open_live(1400.0, 880.0, api);
    window.run(baboon_app::Act::OpenWorktree { path: path.clone() });
    window.run(baboon_app::Act::ToggleChanges { path: path.clone() });
    let at = path.clone();
    window.until("the list of changes", move |shell| shell.changes.get(&at).is_some_and(|state| state.list.is_some()));
    let file = window.update({
        let at = path.clone();
        move |shell, _| shell.changes[&at].unstaged().into_iter().find(|file| file.path == "wide.jsonl").cloned().unwrap()
    });
    let started = std::time::Instant::now();
    window.run(baboon_app::Act::SelectChange { path: path.clone(), file, side: baboon_core::changes::DiffSide::Unstaged, beside: false });
    let at = path.clone();
    window.until("the dense diff", move |shell| shell.changes[&at].shown.as_ref().is_some_and(|shown| shown.diff.path == "wide.jsonl"));
    eprintln!("dense diff, 2 × {} bytes, read and prepared in {:?}", original.len(), started.elapsed());
    let at = path.clone();
    let counts = window.update(move |shell, _| {
        let shown = shell.changes[&at].shown.as_ref().unwrap();
        let first = &shown.rows[0];
        (shown.added, shown.removed, shown.rows.len(), first.left.is_some() && first.right.is_some())
    });
    assert_eq!((counts.0, counts.1), (10_000, 10_000), "every line, out and in");
    // Side by side, each old line faces its new one: a row a pair, not one a side.
    assert_eq!((counts.2, counts.3), (10_000, true));
    window.picture("dense-diff");
    let _ = std::fs::remove_dir_all(&base);
}

/// The four summary cards go four across, two and two, or one above another: never three with
/// the fourth alone on a second row.
#[test]
fn the_deck_never_leaves_a_lone_summary_card_on_a_second_row() {
    for (width, rows) in [(1400.0, vec![4]), (640.0, vec![2, 2]), (330.0, vec![1, 1, 1, 1])] {
        let (mut api, base) = live_project(&format!("pulse-rows-{}", width as i32));
        api.engine.update_pulse_deck_settings(|settings| settings.enabled = true);
        let mut window = Driven::open_live(width, 1100.0, api);
        window.update(|shell, _| {
            let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            shell.pulse.reader = Some(Box::new(move || Box::new(MadeUpMac { reads: reads.clone() })));
            shell.pulse.battery_reader = Some(std::sync::Arc::new(|| Some(Vec::new())));
        });
        window.run(baboon_app::Act::ShowMainView(MainView::PulseDeck));
        window.update(|shell, cx| shell.pulse_read(cx));
        window.until("a reading", |shell| shell.pulse.deck.as_ref().is_some_and(|deck| !deck.state().history.is_empty()));
        window.settle();
        // Without the machine's sensors there are only the first two cards.
        let rows = if baboon_core::platform::READS_SENSORS {
            rows
        } else if width < 400.0 {
            vec![1, 1]
        } else {
            vec![2]
        };
        assert_eq!(window.read(|shell| shell.pulse.summary_rows()), rows, "at {width} points");
        window.picture(&format!("pulse-rows-{}", width as i32));
        let _ = std::fs::remove_dir_all(&base);
    }
}

/// Git Ops' board: every project unless one is picked; a picked project since removed reads as
/// every project.
#[test]
fn the_pull_request_board_falls_back_to_every_project_when_its_project_is_gone() {
    use baboon_core::board::Scope;
    let snapshot = busy("cursor-dark");
    let demo = snapshot.projects[0].id;
    let mut window = Driven::open(1200.0, 800.0, snapshot, |_| {});
    let scope = |window: &mut Driven| window.read(|shell| shell.pulls_scope());
    assert_eq!(scope(&mut window), Scope::All, "the board opens on every project");
    window.update(move |shell, _| {
        shell.pulls.all = false;
        shell.pulls.project = Some(demo);
    });
    assert_eq!(scope(&mut window), Scope::Project(demo));
    window.update(|shell, _| shell.pulls.project = Some(uuid::Uuid::from_u128(7)));
    assert_eq!(scope(&mut window), Scope::All, "a scope whose project is gone reads as every project");
    window.update(|shell, _| shell.pulls.project = None);
    assert_eq!(scope(&mut window), Scope::Project(demo), "no project picked: the one showing");
}

/// A menu on screen is the entries it was given: a divider, a greyed entry that does nothing, a
/// submenu that opens beside it, and a click that runs what an entry says and puts the menu
/// away. Every act here is a copy, so a click reaches nothing outside the test.
#[test]
fn a_menu_on_screen_shows_its_entries_and_a_click_runs_one() {
    use baboon_app::menu::MenuItem;
    use baboon_app::Act;
    let mut window = Driven::open(1200.0, 800.0, busy("cursor-dark"), |_| {});
    let copy = |what: &str| Act::CopyText(what.into());
    let items = vec![
        MenuItem::action("Open", copy("open")),
        MenuItem::Separator,
        MenuItem::action("Gone", copy("gone")).enabled(false),
        MenuItem::submenu("More", vec![MenuItem::action("Inner", copy("inner"))]),
        MenuItem::action("Delete…", copy("delete")),
    ];
    let copied = |window: &mut Driven| window.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    let open = |window: &mut Driven| {
        let shown = items.clone();
        window.update(move |shell, cx| shell.open_menu(gpui::point(px(300.0), px(200.0)), shown, cx));
    };
    // The rows from the top of the menu: 5 of padding, 24 a row, 9 a divider.
    let (x, open_y, gone_y, more_y, delete_y) = (340.0, 217.0, 250.0, 274.0, 298.0);
    let click = |window: &mut Driven, y: f32| {
        window.click(x, y);
        window.release((x, y));
    };

    open(&mut window);
    window.picture("menu-entries");
    click(&mut window, open_y);
    assert_eq!(copied(&mut window).as_deref(), Some("open"));
    assert!(window.read(|shell| shell.menu.is_none()), "a click puts the menu away");

    open(&mut window);
    click(&mut window, gone_y);
    assert_eq!(copied(&mut window).as_deref(), Some("open"), "a greyed entry does nothing");
    assert!(window.read(|shell| shell.menu.is_some()), "and leaves the menu up");

    window.click(x, more_y);
    assert_eq!(window.read(|shell| shell.menu.as_ref().and_then(|menu| menu.open)), Some(3), "a press opens the submenu");
    window.picture("menu-submenu");
    // Its one row sits beside the submenu's row, level with it.
    window.click(x + 200.0, more_y);
    assert_eq!(copied(&mut window).as_deref(), Some("inner"));
    assert!(window.read(|shell| shell.menu.is_none()));

    // Against the window's right edge it opens on the left, clear of the menu it belongs to.
    let shown = items.clone();
    window.update(move |shell, cx| shell.open_menu(gpui::point(px(1190.0), px(200.0)), shown, cx));
    window.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("nothing".into())));
    window.click(1100.0, more_y);
    window.picture("menu-submenu-left");
    window.click(900.0, more_y);
    assert_eq!(copied(&mut window).as_deref(), Some("inner"));

    open(&mut window);
    click(&mut window, delete_y);
    assert_eq!(copied(&mut window).as_deref(), Some("delete"));
}

/// A worktree's own menu, and the Finder's words wherever a path is shown.
#[test]
fn a_worktrees_menu_never_offers_the_main_checkout_for_deletion() {
    use baboon_app::pod_menu::{self, finder};
    use baboon_core::models::Worktree;
    let window = Driven::open(1200.0, 800.0, busy("cursor-dark"), |_| {});
    let titles = |items: &[baboon_app::menu::MenuItem]| items.iter().map(|item| item.title().to_string()).collect::<Vec<_>>();
    let tree = |path: &str, branch: &str, is_main: bool| Worktree {
        repo_name: "api".into(),
        path: path.into(),
        head: "abc".into(),
        branch: Some(branch.into()),
        is_main,
        is_locked: false,
        is_prunable: false,
        is_repository: true,
    };
    let main = tree("/tmp/p/api", "main", true);
    let member = tree("/tmp/p/api.worktrees/api.demo-1", "me/demo-1", false);
    let mut window = window;
    let (main, member) = window.read(move |shell| (titles(&pod_menu::worktree(shell, &main)), titles(&pod_menu::worktree(shell, &member))));
    assert!(main.contains(&"Copy Branch Name".to_string()) && main.contains(&"Reveal in Finder".to_string()));
    assert!(!main.contains(&"Delete Worktree…".to_string()), "the main checkout is never offered for deletion: {main:?}");
    assert_eq!(member.last().map(String::as_str), Some("Delete Worktree…"));

    assert_eq!(titles(&finder("/tmp/p/api/src/main.rs", None)), ["Reveal in Finder", "Copy Path"]);
    assert_eq!(titles(&finder("/tmp/p/api/src/main.rs", Some("/tmp/p/api"))), ["Reveal in Finder", "Copy Path", "Copy Relative Path"]);
    assert_eq!(
        titles(&finder("/elsewhere/main.rs", Some("/tmp/p/api"))),
        ["Reveal in Finder", "Copy Path"],
        "no relative form outside the root"
    );
    assert_eq!(
        titles(&finder("/tmp/p/api2/x.rs", Some("/tmp/p/api"))),
        ["Reveal in Finder", "Copy Path"],
        "a sibling with a longer name is not inside"
    );
}

/// A strip tab dragged along the strip, as in a browser: it rides the pointer, the tab it passes
/// makes room, and it takes a place once its leading edge passes that tab's middle. A drag begun
/// on the × moves the tab and closes nothing; the × still closes on a click, and a click on a
/// tab is still a click.
#[test]
fn a_strip_tab_rides_the_pointer_and_the_one_it_passes_makes_room() {
    let names = ["alpha", "bravo", "charlie"];
    let targets: Vec<Target> = names.iter().map(|name| Target::Worktree { path: format!("/tmp/p/{name}") }).collect();
    let opened = targets.clone();
    let mut window = Driven::open(1400.0, 880.0, busy("cursor-dark"), move |shell| {
        for target in &opened {
            shell.selection.activate_workbench(target);
        }
    });
    let open = |window: &mut Driven| window.read(|shell| shell.selection.open.clone());
    let frames = |window: &mut Driven| {
        window.settle();
        window.read(|shell| shell.strip_frames.borrow().iter().map(|b| (f32::from(b.left()), f32::from(b.right()))).collect::<Vec<_>>())
    };
    assert_eq!(open(&mut window), targets);
    let y = 60.0;

    // Charlie's leading edge just past bravo's middle: one place to the left.
    let tabs = frames(&mut window);
    let ((_, _), (bravo_l, bravo_r), (charlie_l, charlie_r)) = (tabs[0], tabs[1], tabs[2]);
    let middle = (charlie_l + charlie_r) / 2.0;
    let distance = charlie_l - (bravo_l + bravo_r) / 2.0 + 6.0;
    window.hold((middle, y), &[(middle - 8.0, y), (middle - distance, y)]);
    let (to, room) = window.read(|shell| {
        let drag = shell.strip_drag.as_ref().expect("a drag along the strip");
        (drag.destination(), drag.offset(1))
    });
    assert_eq!(to, 1);
    assert_eq!(room, charlie_r - charlie_l, "bravo moves aside by charlie's width");
    assert!(window.read(|shell| shell.strip_riding.get()), "the tab itself rides the pointer: no second label");
    window.picture("strip-drag-room");
    window.release((middle - distance, y));
    assert_eq!(open(&mut window), [targets[0].clone(), targets[2].clone(), targets[1].clone()]);
    assert!(window.read(|shell| !shell.strip_riding.get()));

    // Pressed on alpha's ×, dragged past charlie: moved, and not closed.
    let tabs = frames(&mut window);
    let ((alpha_l, alpha_r), (_, next_r)) = (tabs[0], tabs[1]);
    let close = alpha_r - 16.0;
    let far = close + (next_r - alpha_r);
    window.hold((close, y), &[(close + 8.0, y), (far, y)]);
    window.release((far, y));
    assert_eq!(open(&mut window), [targets[2].clone(), targets[0].clone(), targets[1].clone()], "moved, and not closed");

    // A click is still a click: it shows the tab and moves nothing.
    let tabs = frames(&mut window);
    let (first_l, first_r) = tabs[0];
    let at = ((first_l + first_r) / 2.0, y);
    window.click(at.0, at.1);
    window.release(at);
    assert_eq!(window.read(|shell| shell.selection.workbench.clone()), Some(targets[2].clone()));
    assert_eq!(open(&mut window), [targets[2].clone(), targets[0].clone(), targets[1].clone()]);

    // And alpha's × still closes it.
    let (_, alpha_r) = frames(&mut window)[1];
    window.click(alpha_r - 16.0, y);
    window.release((alpha_r - 16.0, y));
    assert_eq!(open(&mut window), [targets[2].clone(), targets[1].clone()]);
    let _ = alpha_l;

    // At a zoom the tabs are laid out larger, not drawn larger: the same short drag takes one
    // place there too.
    let mut zoomed = busy("cursor-dark");
    zoomed.zoom = 1.1;
    let opened = targets.clone();
    let mut window = Driven::open(1400.0, 880.0, zoomed, move |shell| {
        for target in &opened {
            shell.selection.activate_workbench(target);
        }
    });
    let tabs = frames(&mut window);
    let ((bravo_l, bravo_r), (charlie_l, charlie_r)) = (tabs[1], tabs[2]);
    let y = 60.0 * 1.1;
    let middle = (charlie_l + charlie_r) / 2.0;
    let distance = charlie_l - (bravo_l + bravo_r) / 2.0 + 6.0;
    window.hold((middle, y), &[(middle - 8.0, y), (middle - distance, y)]);
    window.release((middle - distance, y));
    assert_eq!(open(&mut window), [targets[0].clone(), targets[2].clone(), targets[1].clone()], "at 110% too");
}

/// A repository's row and a pull request's worktree open "around" the folder: a pod's worktree
/// opens its pod, in whichever project; a folder of a space opens the space; anything else is
/// a tab of its own, from any project, in the one strip. What is open outside the pods is
/// listed until its tab is closed.
#[test]
fn a_folder_opens_its_pod_or_its_space_and_tabs_from_every_project_share_the_strip() {
    use baboon_app::Act;
    let mut snapshot = fixture("cursor-dark", ProjectScope::All);
    let fix = snapshot.groups[0].pods.iter().find(|pod| pod.slug == "fix-login").cloned().unwrap();
    let spike = snapshot.groups.iter().flat_map(|group| &group.pods).find(|pod| pod.slug == "spike").cloned().unwrap();
    let side_main = "/Users/someone/Projects/side/app".to_string();
    snapshot.worktrees.insert(
        side_main.clone(),
        baboon_core::models::Worktree {
            repo_name: "app".into(),
            path: side_main.clone(),
            head: "0123456789abcdef".into(),
            branch: Some("main".into()),
            is_main: true,
            is_locked: false,
            is_prunable: false,
            is_repository: true,
        },
    );
    let space = baboon_core::spaces::Space::new("Notes", vec!["/Users/someone/notes".into()], 0.0);
    let space_id = space.id;
    snapshot.spaces.push((space, vec![]));
    let mut window = Driven::open(1400.0, 880.0, snapshot, |_| {});
    let showing = |window: &mut Driven| window.read(|shell| shell.selection.workbench.clone());

    window.run(Act::OpenAround { path: fix.members[0].worktree.path.clone() });
    assert_eq!(
        showing(&mut window),
        Some(Target::Pod { project_id: fix.project_id, slug: "fix-login".into() }),
        "a pod's worktree opens its pod"
    );
    window.run(Act::OpenAround { path: spike.members[0].worktree.path.clone() });
    assert_eq!(showing(&mut window), Some(Target::Pod { project_id: spike.project_id, slug: "spike".into() }), "in another project too");
    window.run(Act::OpenAround { path: side_main.clone() });
    let side = Target::Worktree { path: side_main.clone() };
    assert_eq!(showing(&mut window), Some(side.clone()), "a main checkout opens on its own, not as a pod");
    assert_eq!(window.read(|shell| shell.tab_title(&Target::Worktree { path: "/Users/someone/Projects/side/app".into() })), "app");
    window.run(Act::OpenAround { path: "/Users/someone/notes/drafts".into() });
    assert_eq!(showing(&mut window), Some(Target::Space { id: space_id }), "a folder inside a space opens the space");
    window.run(Act::OpenAround { path: "/tmp/elsewhere/scratch".into() });
    let stray = Target::Worktree { path: "/tmp/elsewhere/scratch".into() };
    assert_eq!(showing(&mut window), Some(stray.clone()));
    assert_eq!(window.read(|shell| shell.tab_title(&stray)), "scratch", "a folder no scan lists is named by its folder");
    assert_eq!(window.read(|shell| shell.selection.open.len()), 5, "every project's tabs are in the one strip");
    window.picture("strip-every-project");

    let listed =
        |window: &mut Driven| window.read(|shell| baboon_app::pods::also_open(shell).into_iter().map(|w| w.path).collect::<Vec<_>>());
    assert_eq!(
        listed(&mut window),
        ["/Users/someone/Projects/side/app", "/tmp/elsewhere/scratch"],
        "a pod's member is the pod's, not listed"
    );
    window.run(Act::CloseTab(side));
    window.run(Act::CloseTab(stray));
    assert!(listed(&mut window).is_empty(), "closing the tabs takes them off the list");
}

/// Opening a page folds nothing: the changes it opens are unfolded, and the other heads stay as
/// they were. With nothing running and no past sessions, the sidebar has no head for either.
#[test]
fn opening_a_page_folds_nothing_and_an_empty_list_has_no_head() {
    use baboon_app::workbench::sidebar::{fold_key, items, Item};
    let snapshot = busy("cursor-dark");
    let target = pod_target(&snapshot);
    let pod = snapshot.groups[0].pods.iter().find(|pod| pod.slug == "fix-login").cloned().unwrap();
    let (api, web) = (pod.members[0].worktree.path.clone(), pod.members[1].worktree.path.clone());
    let opened = target.clone();
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&opened));
    let (files, history, changes) = (fold_key("files", &api), fold_key("history", &api), fold_key("changes", &api));
    window.update({
        let (files, history) = (files.clone(), history.clone());
        move |shell, _| {
            shell.folds.insert(files);
            shell.folds.insert(history);
        }
    });
    window.run(baboon_app::Act::Open { page: baboon_core::panes::Page::changes(&api), beside: false });
    let folds = |window: &mut Driven| window.read(|shell| shell.folds.clone());
    let now = folds(&mut window);
    assert!(now.contains(&files) && now.contains(&history), "the file tree and the history stay open");
    assert!(now.contains(&changes), "the changes it opened are unfolded");
    window.run(baboon_app::Act::Open { page: baboon_core::panes::Page::file(&format!("{web}/src/index.ts")), beside: false });
    assert_eq!(folds(&mut window), now, "a file opened elsewhere folds nothing");

    // A worktree where nothing runs and nothing has run: no Running head, no Past Sessions.
    window.update(move |shell, _| {
        let snapshot = std::sync::Arc::make_mut(&mut shell.snapshot);
        snapshot.past.insert(web.clone(), vec![]);
        snapshot.running.remove(&web);
    });
    let quiet = window.read(move |shell| {
        let worktrees = baboon_app::workbench::worktrees(&shell.snapshot, &target);
        items(shell, &worktrees[1..])
    });
    assert!(!quiet.is_empty(), "the repository itself is listed");
    assert!(!quiet.iter().any(|item| matches!(item, Item::PastHead { .. })), "no past sessions, no row");
    assert!(!quiet.iter().any(|item| matches!(item, Item::RunningHead { .. })), "nothing running, no head for it");
}

/// A press lands in the pane drawn under it at every zoom: the zoom is the size things are laid
/// out at, so a pane answers where it is drawn, at 150% and at 75% as at 100%.
#[test]
fn a_click_focuses_the_pane_it_lands_in_at_every_zoom() {
    use baboon_core::panes::Axis;
    for zoom in [1.0, 1.5, 0.75] {
        let mut snapshot = busy("cursor-dark");
        snapshot.zoom = zoom;
        let target = pod_target(&snapshot);
        let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
        let first = window.read(|shell| shell.selection.layout_for(None).focused);
        window.run(baboon_app::Act::SplitPane { pane: first, axis: Axis::Horizontal });
        window.settle();
        let frames = window.read(|shell| shell.pane_frames.borrow().clone());
        assert_eq!(frames.len(), 2, "at {zoom}: two panes drawn");
        let widths: Vec<f32> = frames.iter().map(|(_, bounds)| f32::from(bounds.size.width)).collect();
        assert!((widths[0] - widths[1]).abs() < 2.0, "at {zoom}: side by side, as wide as each other: {widths:?}");
        for (id, bounds) in &frames {
            // The middle of the pane's strip, between its tab and its buttons: a press there is
            // the pane's own and nothing else's.
            let (x, y) = (f32::from(bounds.left()) + f32::from(bounds.size.width) / 2.0, f32::from(bounds.top()) + 14.0 * zoom as f32);
            window.click(x, y);
            assert_eq!(
                window.read(|shell| shell.selection.layout_for(None).focused),
                *id,
                "at {}%: a press on a pane as drawn focuses it",
                zoom * 100.0
            );
        }
    }
}

/// The underline follows what is under the pointer when the screen moves beneath it: a scroll
/// by the user and output both find the link there again, rather than leaving the old one's
/// columns underlined on another line. Reading a screen's links stays far under a frame.
#[test]
fn a_terminal_underline_follows_a_scroll_by_the_user_and_one_by_output() {
    let snapshot = busy("cursor-dark");
    let target = pod_target(&snapshot);
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| {
        shell.selection.activate_workbench(&target);
        shell.selection.change_layout(None, |layout| layout.display(&terminal_page(), false, false));
    });
    // Each line's address starts a column later once its number has two digits.
    let printed: String = (0..120).map(|i| format!("line {i} see https://example.com/page/{i} now\r\n")).collect();
    window.update(move |shell, cx| {
        let view = cx.new(|cx| baboon_app::terminal::TerminalView::detached(&TERMINAL.to_uppercase(), 80, 24, cx));
        view.update(cx, |view, cx| view.feed(printed.as_bytes(), cx));
        shell.screens.insert(TERMINAL.to_uppercase(), view);
        cx.notify();
    });
    window.settle();
    let view = |shell: &Shell| shell.screens[&TERMINAL.to_uppercase()].clone();
    let hovered = |window: &mut Driven| window.update(move |shell, cx| view(shell).read(cx).hovered());
    let link = |window: &mut Driven, column: usize, row: usize| window.update(move |shell, cx| view(shell).read(cx).link_at(column, row));

    // Column 12 of the top row is inside a two-digit line's address.
    let (column, row) = (12, 0);
    assert!(link(&mut window, column, row).is_some_and(|(columns, _)| columns.start == 12));
    let (x, y) = window.update(move |shell, cx| view(shell).read(cx).place_of(column, row).unwrap());
    window.hover(x, y);
    assert_eq!(hovered(&mut window).map(|(row, columns)| (row, columns.start)), Some((0, 12)));

    // The user scrolls back to the one-digit lines: the address there starts at column 11.
    window
        .cx
        .update_window(window.window.into(), |_, w, cx| {
            w.dispatch_event(
                gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                    position: gpui::point(px(x), px(y)),
                    delta: gpui::ScrollDelta::Lines(gpui::point(0.0, 120.0)),
                    modifiers: Default::default(),
                    touch_phase: gpui::TouchPhase::Moved,
                    source: Default::default(),
                }),
                cx,
            );
        })
        .unwrap();
    window.settle();
    let now = link(&mut window, column, row).map(|(columns, _)| columns);
    assert_eq!(now.as_ref().map(|columns| columns.start), Some(11), "the top row is a one-digit line now");
    assert_eq!(hovered(&mut window), Some((0, now.unwrap())), "the underline is the link under the pointer now, not the old columns");
    window.picture("terminal-link-scrolled");

    // Output moves the screen too: back at the bottom, what is under the pointer is found again.
    window.update(move |shell, cx| view(shell).update(cx, |view, cx| view.feed(b"plain words with nothing to open\r\n", cx)));
    window.settle();
    let expected = link(&mut window, column, row).map(|(columns, _)| (row, columns));
    assert_eq!(hovered(&mut window), expected, "after output the underline is what is under the pointer");

    // A whole screen of links is read in a fraction of a frame: every row, as a move over each would.
    let (found, per_screen) = window.update(move |shell, cx| {
        let view = view(shell).read(cx);
        let started = std::time::Instant::now();
        let mut found = 0;
        for _ in 0..20 {
            for row in 0..24 {
                found += usize::from(view.link_at(20, row).is_some());
            }
        }
        (found, started.elapsed().as_secs_f64() * 1000.0 / 20.0)
    });
    eprintln!("PERF link read: {per_screen:.3} ms a screen of 24 rows");
    assert!(found > 0);
    // One row is read for each, not the whole screen: 1.8 ms a screen in a debug build, where
    // building the screen for every look took 34.
    assert!(per_screen < 10.0, "a screen of links read in {per_screen:.3} ms");

    // A wide character takes two columns: the address after two of them starts at column 5.
    let (columns, text) = window.update(|_, cx| {
        let wide = cx.new(|cx| baboon_app::terminal::TerminalView::detached("wide", 80, 24, cx));
        wide.update(cx, |view, cx| view.feed("漢字 https://example.com/x\r\n".as_bytes(), cx));
        wide.read(cx).link_at(9, 0).unwrap()
    });
    assert_eq!((columns, text.as_str()), (5..26, "https://example.com/x"));
}

// ---- Probes: measurements, not assertions. Each returns at once unless BABOON_PERF_PROBE is
// set, and then prints one PERF line per case:
//
//     BABOON_PERF_PROBE=1 cargo test --release -p baboon-app --test render -- probe --nocapture --test-threads=1 2>&1 | grep PERF

fn probing() -> bool {
    std::env::var_os("BABOON_PERF_PROBE").is_some()
}

impl Driven {
    /// One frame drawn after whatever was just changed, in milliseconds: the layout and paint
    /// of the whole window, as the app's own frame would be.
    fn frame(&mut self) -> f64 {
        self.cx.run_until_parked();
        let started = std::time::Instant::now();
        self.cx.update_window(self.window.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
        started.elapsed().as_secs_f64() * 1000.0
    }
}

fn report(label: &str, samples: &[f64]) {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let average = samples.iter().sum::<f64>() / samples.len() as f64;
    println!(
        "PERF {label}: n={} avg={average:.1}ms median={:.1}ms max={:.1}ms",
        samples.len(),
        sorted[sorted.len() / 2],
        sorted.last().copied().unwrap_or(0.0)
    );
}

/// What a pane resize, a split and a close cost with a long Markdown page beside a terminal.
#[test]
fn probe_pane_resize_split_and_close() {
    if !probing() {
        return;
    }
    let folder = repository("perf-panes");
    let mut body = String::from("# Long document\n\n");
    for i in 1..=270 {
        body += &format!(
            "## Section {i}\n\nA paragraph {i} of ordinary prose that wraps at narrow widths and re-wraps as the pane changes.\n\n- item one\n- item two\n\n"
        );
    }
    std::fs::write(folder.join("README.md"), &body).unwrap();
    println!("PERF markdown bytes={} lines={}", body.len(), body.lines().count());
    let (snapshot, target, path) = on_repository("cursor-dark", &folder);
    let readme = format!("{path}/README.md");
    let page = Page::file(&readme);
    let mut window = Driven::open(1500.0, 900.0, snapshot, move |shell| {
        shell.selection.activate_workbench(&target);
        shell.selection.change_layout(None, |layout| layout.display(&terminal_page(), false, false));
    });
    window.update(|shell, cx| {
        let view = cx.new(|cx| baboon_app::terminal::TerminalView::detached(&TERMINAL.to_uppercase(), 80, 24, cx));
        view.update(cx, |view, cx| view.feed(AGENT_SCREEN.as_bytes(), cx));
        shell.screens.insert(TERMINAL.to_uppercase(), view);
        cx.notify();
    });
    window.run(baboon_app::Act::OpenFile { path: readme.clone(), beside: true, keep: true });
    let at = readme.clone();
    window.until("the document", move |shell| shell.files.docs.contains_key(&at));
    let root = window.read(|shell| match &shell.selection.layout_for(None).root {
        baboon_core::panes::PaneLayout::Split { id, .. } => *id,
        _ => panic!("the document opens beside the terminal"),
    });
    let shares = |window: &mut Driven, split: Uuid, share: f64| {
        window.update(move |shell, cx| {
            shell.selection.change_layout(None, |layout| layout.set_shares(&[share, 1.0 - share], split));
            cx.notify();
        })
    };

    let idle: Vec<f64> = (0..10).map(|_| window.frame()).collect();
    report("idle frame", &idle);

    // A divider drag: the Markdown pane's width changes every frame.
    let mut widths = Vec::new();
    for i in 0..24 {
        shares(&mut window, root, 0.5 + (i % 12) as f64 * 0.01);
        widths.push(window.frame());
    }
    report("width change (markdown pane, terminal pane)", &widths);
    window.picture("probe-panes-width");
    shares(&mut window, root, 0.5);
    window.frame();

    // Splitting the Markdown pane down, then closing the new pane: the first pane only moves.
    let markdown = window.read(|shell| shell.selection.layout_for(None).panes()[1].id);
    let mut splits = Vec::new();
    for _ in 0..5 {
        let page = page.clone();
        let new = window.update(move |shell, cx| {
            let mut new = None;
            shell
                .selection
                .change_layout(None, |layout| new = Some(layout.split(markdown, baboon_core::panes::Axis::Vertical, &page, false)));
            cx.notify();
            new.unwrap()
        });
        splits.push(window.frame());
        window.update(move |shell, cx| {
            shell.selection.change_layout(None, |layout| {
                layout.close(new);
            });
            cx.notify();
        });
        window.frame();
    }
    report("split down (markdown duplicated)", &splits);

    // Height-only changes: a divider under the Markdown pane.
    let page_again = page.clone();
    window.update(move |shell, cx| {
        shell.selection.change_layout(None, |layout| {
            layout.split(markdown, baboon_core::panes::Axis::Vertical, &page_again, false);
        });
        cx.notify();
    });
    window.settle();
    let column = window.read(|shell| match &shell.selection.layout_for(None).root {
        baboon_core::panes::PaneLayout::Split { children, .. } => match &children[1] {
            baboon_core::panes::PaneLayout::Split { id, .. } => *id,
            _ => panic!("a column under the document"),
        },
        _ => panic!("still split"),
    });
    let mut heights = Vec::new();
    for i in 0..24 {
        shares(&mut window, column, 0.5 + (i % 12) as f64 * 0.01);
        heights.push(window.frame());
    }
    report("height change (two markdown panes)", &heights);

    // The Overview instead of the Markdown, for scale.
    window.update(move |shell, cx| {
        shell.selection.change_layout(None, |layout| {
            let third = layout.panes()[2].id;
            layout.close(third);
            let second = layout.panes()[1].id;
            layout.focus(second);
            layout.display(&Page::Overview, false, false);
        });
        cx.notify();
    });
    window.settle();
    let mut overview = Vec::new();
    for i in 0..24 {
        shares(&mut window, root, 0.5 + (i % 12) as f64 * 0.01);
        overview.push(window.frame());
    }
    report("width change (overview pane, terminal pane)", &overview);
}

/// A Claude Code log of many long turns: each
/// turn 25 steps (a test run with 6 KB of output, a read, an edit, a search, a failing lint)
/// and a long reply with a list, a table and a code block.
fn long_log(worktree: &str, turns: usize) -> String {
    let start = baboon_core::time::now_seconds() as i64 - 7200;
    let stamp = |seconds: i64| baboon_core::time::from_unix(start + seconds);
    let assistant = |content: serde_json::Value, stop: &str, at: i64| {
        json!({"type": "assistant", "message": {"model": "claude-opus-5", "role": "assistant", "content": content, "stop_reason": stop}, "timestamp": stamp(at), "sessionId": "s1"}).to_string()
    };
    let result = |id: &str, content: serde_json::Value, error: bool, at: i64| {
        let mut block = json!({"tool_use_id": id, "type": "tool_result", "content": content});
        if error {
            block["is_error"] = json!(true);
        }
        json!({"type": "user", "message": {"role": "user", "content": [block]}, "timestamp": stamp(at), "sessionId": "s1"}).to_string()
    };
    let output: String = (1..=110)
        .map(|i| format!("  ✓ test case {i} passed in 0.0{i}s — src/module{}/thing.test.ts (renders, hydrates, and settles)", i % 7))
        .collect::<Vec<_>>()
        .join("\n");
    let mut lines = Vec::new();
    let mut t = 0i64;
    for turn in 0..turns {
        let module = turn % 7;
        let ask =
            format!("Turn {turn}: please fix the failing tests in module {module}, then run the whole suite and lint what you touched");
        lines.push(
            json!({"type": "user", "message": {"role": "user", "content": ask}, "timestamp": stamp(t), "cwd": worktree, "sessionId": "s1"})
                .to_string(),
        );
        t += 2;
        for step in 0..25 {
            let id = format!("t{turn}_{step}");
            let file = format!("{worktree}/src/module{module}/thing.ts");
            match step % 5 {
                0 => {
                    lines.push(assistant(json!([
                        {"type": "thinking", "thinking": format!("Looking at module {module} first; the failure is probably in the setup.")},
                        {"type": "tool_use", "id": id, "name": "Bash", "input": {"command": format!("npm test -- src/module{module}"), "description": "Run the module's tests"}}
                    ]), "tool_use", t));
                    lines.push(result(&id, json!(output), false, t + 3));
                }
                1 => {
                    lines.push(assistant(
                        json!([{"type": "tool_use", "id": id, "name": "Read", "input": {"file_path": file}}]),
                        "tool_use",
                        t,
                    ));
                    let read: String =
                        (1..=40).map(|i| format!("    {i}\texport const value{i} = compute({i})")).collect::<Vec<_>>().join("\n");
                    lines.push(result(&id, json!(read), false, t + 1));
                }
                2 => {
                    lines.push(assistant(json!([{"type": "tool_use", "id": id, "name": "Edit", "input": {
                        "file_path": file,
                        "old_string": "export const value = compute(1)\nexport const other = compute(2)",
                        "new_string": "export const value = compute(1, { retries: 3 })\nexport const other = compute(2, { retries: 3 })\nexport const third = compute(3)",
                        "replace_all": false
                    }}]), "tool_use", t));
                    lines.push(result(&id, json!("The file has been updated."), false, t + 1));
                }
                3 => {
                    lines.push(assistant(json!([{"type": "tool_use", "id": id, "name": "Grep", "input": {"pattern": "compute\\(", "path": format!("{worktree}/src"), "glob": "*.ts"}}]), "tool_use", t));
                    let found: String = (1..=15)
                        .map(|i| format!("src/module{}/thing.ts:{}:export const value{i} = compute({i})", i % 7, i * 3))
                        .collect::<Vec<_>>()
                        .join("\n");
                    lines.push(result(&id, json!(found), false, t + 1));
                }
                _ => {
                    lines.push(assistant(json!([{"type": "tool_use", "id": id, "name": "Bash", "input": {"command": format!("npm run lint -- src/module{module}"), "description": "Lint"}}]), "tool_use", t));
                    let lint = format!("Exit code 1\nsrc/module{module}/thing.ts\n  12:3  error  Unexpected any  @typescript-eslint/no-explicit-any\n\n1 problem");
                    lines.push(result(&id, json!(lint), true, t + 2));
                }
            }
            t += 4;
        }
        let mut reply = format!("Module {module} is fixed. What changed:\n\n");
        reply += &(1..=12)
            .map(|i| format!("- `src/module{module}/thing{i}.ts`: `compute` now retries **three times** before giving up, and the setup no longer awaits a promise that never settles when the fixture is missing"))
            .collect::<Vec<_>>()
            .join("\n");
        reply += "\n\n| File | Before | After |\n| --- | --- | --- |\n";
        reply += &(1..=8).map(|i| format!("| thing{i}.ts | {} failing | 0 failing |", i * 3)).collect::<Vec<_>>().join("\n");
        reply += "\n\n```ts\n";
        reply += &(1..=30)
            .map(|i| format!("export const value{i} = compute({i}, {{ retries: 3, backoff: 'exponential' }})"))
            .collect::<Vec<_>>()
            .join("\n");
        reply += &format!("\n```\n\nNext I would look at module {}, whose tests share the same fixture and will fail the same way once the retry lands there.", (turn + 1) % 7);
        lines.push(assistant(json!([{"type": "text", "text": reply}]), "end_turn", t));
        lines.push(
            json!({"type": "system", "subtype": "turn_duration", "durationMs": 40000, "timestamp": stamp(t), "sessionId": "s1"})
                .to_string(),
        );
        t += 60;
    }
    lines.join("\n") + "\n"
}

/// What scrolling a long conversation costs, frame by frame: opening it, scrolling to the top
/// and back a third of a viewport a frame, a width change, and the log growing while it shows.
#[test]
fn probe_scrolling_a_long_conversation() {
    if !probing() {
        return;
    }
    let folder = std::env::temp_dir().join(format!("baboon-probe-talk-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let log = folder.join("s1.jsonl");
    let mut snapshot = busy("cursor-dark");
    let api = snapshot.running.keys().next().unwrap().clone();
    std::fs::write(&log, long_log(&api, 80)).unwrap();
    let bytes = std::fs::metadata(&log).unwrap().len();
    let session = snapshot.running.get_mut(&api).unwrap()[0].session.as_mut().unwrap();
    session.transcript = Some(log.clone());
    let id = session.id();
    let target = pod_target(&snapshot);
    let mut window = Driven::open(1500.0, 940.0, snapshot, move |shell| shell.selection.activate_workbench(&target));

    // Opening: frame by frame until the log has been read and laid out.
    let started = std::time::Instant::now();
    window.update({
        let id = id.clone();
        move |shell, cx| {
            shell.selection.change_layout(None, |layout| layout.display(&Page::Agent { id }, false, false));
            cx.notify();
        }
    });
    let mut opening = Vec::new();
    loop {
        opening.push(window.frame());
        let at = id.clone();
        if window.read(move |shell| shell.talks.get(&at).is_some_and(|talk| talk.loaded)) {
            break;
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(30), "the conversation opens");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    opening.push(window.frame());
    let rows = window.read({
        let at = id.clone();
        move |shell| shell.talks[&at].rows.len()
    });
    println!(
        "PERF log: 80 turns, {:.1} MB, {rows} rows; read and laid out after {:.0} ms",
        bytes as f64 / 1_048_576.0,
        started.elapsed().as_secs_f64() * 1000.0
    );
    report("opening frames", &opening);
    let list = window.read({
        let at = id.clone();
        move |shell| shell.talks[&at].list.clone()
    });
    let viewport = f32::from(list.viewport_bounds().size.height);
    println!("PERF viewport {viewport:.0} pt");
    let idle: Vec<f64> = (0..10).map(|_| window.frame()).collect();
    report("idle frame", &idle);

    // From the end, where it opens, to the top a third of a viewport a frame, then back down.
    // A wheel over the list, as the hand would turn it: the list's own handler moves it.
    let bounds = list.viewport_bounds();
    let over = bounds.center();
    let wheel = |window: &mut Driven, lines: f32| {
        window
            .cx
            .update_window(window.window.into(), |_, w, cx| {
                w.dispatch_event(
                    gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                        position: over,
                        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(lines))),
                        modifiers: Default::default(),
                        touch_phase: gpui::TouchPhase::Moved,
                        source: Default::default(),
                    }),
                    cx,
                );
            })
            .unwrap();
    };
    let at_top = |list: &gpui::ListState| {
        let top = list.logical_scroll_top();
        top.item_ix == 0 && top.offset_in_item == px(0.0)
    };
    let mut up = Vec::new();
    while !at_top(&list) && up.len() < 20_000 {
        wheel(&mut window, viewport / 3.0);
        up.push(window.frame());
    }
    report("scroll up, one step per frame", &up);
    window.picture("probe-talk-top");
    let mut down = Vec::new();
    let mut last = None;
    while down.len() < 20_000 {
        wheel(&mut window, -viewport / 3.0);
        down.push(window.frame());
        let top = list.logical_scroll_top();
        if last == Some((top.item_ix, top.offset_in_item)) {
            break;
        }
        last = Some((top.item_ix, top.offset_in_item));
    }
    report("scroll down, one step per frame", &down);

    // The window narrows and widens, as a divider drag does: every row on screen re-wraps.
    let mut widths = Vec::new();
    for i in 0..8 {
        let width = if i % 2 == 0 { 1380.0 } else { 1500.0 };
        window.cx.update_window(window.window.into(), |_, w, _| w.resize(size(px(width), px(940.0)))).unwrap();
        widths.push(window.frame());
    }
    report("width change (window ±120 pt)", &widths);

    // The log grows while the page shows: the worst frame while the addition is read and drawn.
    use std::io::Write;
    let mut growth = Vec::new();
    for i in 0..6 {
        let mut file = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        let line = json!({"type": "assistant", "message": {"model": "claude-opus-5", "role": "assistant", "content": [{"type": "text", "text": format!("Growth line {i}: still working on it.")}], "stop_reason": "end_turn"}, "timestamp": baboon_core::time::now(), "sessionId": "s1"});
        writeln!(file, "{line}").unwrap();
        drop(file);
        window.window.update(&mut window.cx, |shell, w, cx| shell.run(baboon_app::Act::Tick, w, cx)).unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_millis(400);
        let mut worst = 0f64;
        while std::time::Instant::now() < until {
            worst = worst.max(window.frame());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        growth.push(worst);
    }
    report("worst frame in the 400 ms after the log grew", &growth);
    let _ = std::fs::remove_dir_all(&folder);
}

fn measure(label: &str, count: usize, mut body: impl FnMut()) {
    body();
    let mut samples = Vec::with_capacity(count);
    for _ in 0..count {
        let started = std::time::Instant::now();
        body();
        samples.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(f64::total_cmp);
    println!("PERF {label}: median={:.3}ms max={:.3}ms", samples[samples.len() / 2], samples.last().unwrap());
}

/// What editing costs the rest of the app: the sidebar's rows with a tree of a thousand files,
/// a keystroke's text arriving from the editor, the moment a file becomes unsaved, a save, a
/// file made, and files dropped on a terminal.
#[test]
fn probe_editing_costs() {
    if !probing() {
        return;
    }
    let folder = repository("perf-editing");
    for module in 1..=20 {
        std::fs::create_dir_all(folder.join(format!("src/module{module}"))).unwrap();
        for file in 1..=50 {
            std::fs::write(folder.join(format!("src/module{module}/file{file}.swift")), format!("let value{file} = {file}\n")).unwrap();
        }
    }
    let source: String = (1..=400).map(|i| format!("let value{i} = compute({i}, retries: 3)")).collect::<Vec<_>>().join("\n");
    std::fs::write(folder.join("src/module1/file1.swift"), &source).unwrap();
    let (snapshot, target, path) = on_repository("cursor-dark", &folder);
    let file = format!("{path}/src/module1/file1.swift");
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    let frames: Vec<f64> = (0..10).map(|_| window.frame()).collect();
    report("a frame with the tree closed", &frames);
    window.run(baboon_app::Act::ToggleFiles { path: path.clone() });
    let at = path.clone();
    window.until("the tree", move |shell| shell.files.listings.contains_key(&at));
    let mut folders = vec![format!("{path}/src")];
    folders.extend((1..=20).map(|module| format!("{path}/src/module{module}")));
    for opened in folders {
        window.run(baboon_app::Act::ToggleFolder { worktree: path.clone(), folder: opened.clone() });
        window.until("the folder", move |shell| shell.files.listings.contains_key(&opened));
    }
    let tree = path.clone();
    let count = window.read(move |shell| baboon_app::files::tree_rows(&shell.files, &tree).map_or(0, |rows| rows.len()));
    let tree = path.clone();
    window.update(move |shell, _| {
        measure(&format!("file tree rows, {count} rows"), 30, || {
            std::hint::black_box(baboon_app::files::tree_rows(&shell.files, &tree));
        });
        let worktrees: Vec<Worktree> = shell.snapshot.worktrees.values().cloned().collect();
        measure("sidebar items", 30, || {
            std::hint::black_box(baboon_app::workbench::sidebar::items(shell, &worktrees));
        });
    });
    let frames: Vec<f64> = (0..10).map(|_| window.frame()).collect();
    report(&format!("a frame with the {count}-row tree on show"), &frames);

    // A row being named and a file unsaved.
    window.run(baboon_app::Act::NewEntry { worktree: path.clone(), parent: format!("{path}/src"), directory: false });
    let stamp = baboon_core::files::FileStamp::of(std::path::Path::new(&file));
    let (typed_file, saved) = (file.clone(), source.clone());
    window.update(move |shell, _| {
        shell.files.edits.edited(&format!("{saved}\nlet more = 1"), &typed_file, &saved, stamp);
        let worktrees: Vec<Worktree> = shell.snapshot.worktrees.values().cloned().collect();
        measure("sidebar items, one file unsaved and a row being named", 30, || {
            std::hint::black_box(baboon_app::workbench::sidebar::items(shell, &worktrees));
        });
    });
    let frames: Vec<f64> = (0..10).map(|_| window.frame()).collect();
    report("a frame with a file unsaved and a row being named", &frames);
    window.keys("escape");

    // A keystroke's text arriving from the editor, on a file already unsaved, and the flip.
    let (typed_file, saved) = (file.clone(), source.clone());
    window.update(move |shell, _| {
        let edits = &mut shell.files.edits;
        let mut typed = format!("{saved}\nlet more = 1");
        measure("one keystroke's text (16 KB file) into the app", 200, || {
            typed.push('x');
            edits.edited(&typed, &typed_file, &saved, stamp);
        });
        let unsaved = format!("{saved}!");
        measure("becoming unsaved, and saved again", 200, || {
            edits.edited(&unsaved, &typed_file, &saved, stamp);
            edits.edited(&saved, &typed_file, &saved, stamp);
        });
    });
    // A keystroke in the editor itself: the buffer changes and the page is drawn again.
    window.run(baboon_app::Act::OpenFile { path: file.clone(), beside: false, keep: true });
    let at = file.clone();
    window.until("the editor", move |shell| shell.files.editors.contains_key(&at));
    let at = file.clone();
    let handle = window.update(move |shell, cx| shell.files.editors[&at].read(cx).focus_handle(cx));
    window.focus(&handle);
    let at = file.clone();
    let lines_before = window.update(move |shell, cx| shell.files.editors[&at].read(cx).text().len());
    let mut keystrokes = Vec::new();
    for _ in 0..40 {
        let started = std::time::Instant::now();
        let key = gpui::Keystroke::parse("x").unwrap();
        window.cx.update_window(window.window.into(), |_, w, cx| w.dispatch_keystroke(key, cx)).unwrap();
        let drawn = window.frame();
        keystrokes.push(started.elapsed().as_secs_f64() * 1000.0);
        let _ = drawn;
    }
    let at = file.clone();
    let lines_after = window.update(move |shell, cx| shell.files.editors[&at].read(cx).text().len());
    assert_eq!(lines_after, lines_before + 40, "the keys reached the editor");
    report("a key typed in a 400-line file, and its frame (1,024-row tree open)", &keystrokes);
    window.run(baboon_app::Act::ToggleFiles { path: path.clone() });
    window.focus(&handle);
    let mut keystrokes = Vec::new();
    for _ in 0..40 {
        let started = std::time::Instant::now();
        let key = gpui::Keystroke::parse("x").unwrap();
        window.cx.update_window(window.window.into(), |_, w, cx| w.dispatch_keystroke(key, cx)).unwrap();
        window.frame();
        keystrokes.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    report("a key typed in a 400-line file, and its frame (tree closed)", &keystrokes);
    let idle: Vec<f64> = (0..10).map(|_| window.frame()).collect();
    report("an idle frame with the file open (tree closed)", &idle);

    // One send of a document the size of a vendored file.
    let large = "const value = compute(1, { retries: 3 });\n".repeat(24_000);
    let large_path = folder.join("src/large.js");
    std::fs::write(&large_path, &large).unwrap();
    let large_path = large_path.to_string_lossy().to_string();
    let large_stamp = baboon_core::files::FileStamp::of(std::path::Path::new(&large_path));
    window.update(move |shell, _| {
        let mut typed = format!("{large}\n");
        measure("one send of a 1 MB document into the app", 50, || {
            typed.push('x');
            shell.files.edits.edited(&typed, &large_path, &large, large_stamp);
        });
    });

    let save = format!("{source}\nlet saved = 1");
    measure("saving a 16 KB file", 20, || {
        baboon_core::files::write(&save, &file, None).unwrap();
    });
    let parent = format!("{path}/src");
    let mut made = 0;
    measure("making a file", 20, || {
        made += 1;
        baboon_core::files::create(&format!("made{made}.swift"), &parent, false).unwrap();
    });
    let dropped: Vec<String> = (1..=5).map(|i| format!("{path}/src/module1/file{i}.swift")).collect();
    let dropped: Vec<&str> = dropped.iter().map(String::as_str).collect();
    measure("five files dropped on a terminal, as text", 200, || {
        std::hint::black_box(baboon_core::terminal_drop::text(&dropped));
    });
}

/// The sidebar builds only the rows on screen: a folder of a thousand files open lays out the
/// rows that show and keeps the rest unmeasured until they are scrolled to, so a frame costs
/// what thirty rows do.
#[test]
fn a_long_file_tree_lays_out_only_the_rows_on_screen() {
    let folder = repository("long-tree");
    std::fs::create_dir_all(folder.join("many")).unwrap();
    for file in 0..1000 {
        std::fs::write(folder.join(format!("many/file{file:04}.txt")), "x\n").unwrap();
    }
    let (snapshot, target, path) = on_repository("cursor-dark", &folder);
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    window.run(baboon_app::Act::ToggleFiles { path: path.clone() });
    let at = path.clone();
    window.until("the tree", move |shell| shell.files.listings.contains_key(&at));
    let many = format!("{path}/many");
    window.run(baboon_app::Act::ToggleFolder { worktree: path.clone(), folder: many.clone() });
    let at = many.clone();
    window.until("the folder", move |shell| shell.files.listings.contains_key(&at));
    window.settle();
    let key = |index: usize| format!("file:{many}/file{index:04}.txt");
    let (first, last) = (key(0), key(999));
    let (first, last, measured) = window.read(move |shell| {
        let lists = shell.sidebar_lists.borrow();
        let list = lists.values().next().unwrap();
        let (first, last) = (list.position(&first).unwrap(), list.position(&last).unwrap());
        (first, last, (list.state.bounds_for_item(first).is_some(), list.state.bounds_for_item(last).is_some()))
    });
    assert!(last > first + 900, "a thousand rows in the list");
    assert_eq!(measured, (true, false), "the first file's row is laid out, the thousandth is not");

    // Revealing the last file scrolls the list to it, and then it is laid out.
    let file = format!("{many}/file0999.txt");
    window.run(baboon_app::Act::RevealFile { path: file.clone(), beside: false });
    window.until("the sidebar to go to the row", |shell| shell.sidebar_reveal.borrow().is_none());
    window.settle();
    let shown = window.read(move |shell| {
        let lists = shell.sidebar_lists.borrow();
        let list = lists.values().next().unwrap();
        let viewport = list.state.viewport_bounds();
        list.state.bounds_for_item(last).is_some_and(|row| row.top() >= viewport.top() && row.bottom() <= viewport.bottom())
    });
    assert!(shown, "the thousandth file's row is on screen once revealed");
    window.picture("long-tree-revealed");
}

/// What Git Ops → Pull Requests costs with a busy workspace's worth of pull requests: the
/// board built from the engine, the page's first frame, scrolling it a step at a time, and a
/// fast flick. With 210 pull requests, at 110% zoom.
#[test]
fn probe_scrolling_the_pull_requests() {
    if !probing() {
        return;
    }
    use baboon_core::github::{CheckSummary, PullRequest, PullRequestState};
    use baboon_core::reviews::{People, RepoPullRequest, Review, ReviewQueue};
    let (mut api, base) = live_project("perf-pulls");
    git(&base.join("proj/api"), &["remote", "add", "origin", "https://github.com/acme/api.git"]);
    api.engine.refresh();
    let pull = |number: u64, state: PullRequestState| PullRequest {
        number,
        title: format!("A reasonably long pull request title number {number} that fills its cell"),
        url: format!("https://github.com/acme/api/pull/{number}"),
        state,
        is_draft: number.is_multiple_of(9),
        review_decision: Some(if number.is_multiple_of(3) { "APPROVED" } else { "REVIEW_REQUIRED" }.into()),
        mergeable: None,
        comments: number % 5,
        checks: Some(CheckSummary { rollup: Some("SUCCESS".into()), ..Default::default() }),
        base_ref_name: "main".into(),
        updated_at: Some(baboon_core::time::from_unix(baboon_core::time::now_seconds() as i64 - number as i64 * 600)),
        head_ref_name: format!("branch-{number}"),
        additions: Some(number * 7),
        deletions: Some(number * 2),
        changed_files: Some(number % 12 + 1),
    };
    let mut pulls = Vec::new();
    for group in 0..3u64 {
        for k in 0..70u64 {
            let number = group * 1000 + k + 1;
            let people = People {
                author: ["sam", "kim", "lee", "me"][k as usize % 4].into(),
                requested: ["kim", "acme/eng"].iter().take(k as usize % 3).map(|one| one.to_string()).collect(),
                requested_of_viewer: k % 7 == 0,
                reviews: vec![Review { author: "ari".into(), state: "APPROVED".into(), submitted_at: None }],
                ..Default::default()
            };
            let state = if k % 6 == 0 { PullRequestState::Merged } else { PullRequestState::Open };
            pulls.push(RepoPullRequest { repo: "acme/api".into(), pr: pull(number, state), people });
        }
    }
    api.engine.reviews.queue = Some(ReviewQueue { viewer: "me".into(), pull_requests: pulls, unread_repos: Vec::new() });
    api.engine.update_review_settings(|settings| settings.mode = baboon_core::review_settings::Mode::Everyone);
    let mut samples = Vec::new();
    let mut rows = 0;
    for _ in 0..20 {
        let started = std::time::Instant::now();
        let board = api.pull_board(baboon_core::board::Scope::All, None, None);
        samples.push(started.elapsed().as_secs_f64() * 1000.0);
        rows = board.bands.iter().map(|(_, rows)| rows.len()).sum();
    }
    report(&format!("board from the engine ({rows} rows)"), &samples);

    let mut window = Driven::open_live(1400.0, 900.0, api);
    window.run(baboon_app::Act::SetZoom(1.1));
    window.until("the zoom", |shell| (shell.snapshot.zoom - 1.1).abs() < 1e-6);
    window.run(baboon_app::Act::ShowMainView(MainView::GitOps));
    let started = std::time::Instant::now();
    window.run(baboon_app::Act::Pulls(baboon_app::pulls::PullsAct::Show { all: true }));
    window.until("the board", |shell| shell.pulls.board.bands.iter().map(|(_, rows)| rows.len()).sum::<usize>() > 200);
    println!("PERF the board read and drawn: {:.1}ms", started.elapsed().as_secs_f64() * 1000.0);
    let first = window.frame();
    println!("PERF first frame with the board: {first:.1}ms");
    let list = window.read(|shell| shell.pulls.listed.list.clone());
    let over = list.viewport_bounds().center();
    let wheel = |window: &mut Driven, by: f32| {
        window
            .cx
            .update_window(window.window.into(), |_, w, cx| {
                w.dispatch_event(
                    gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                        position: over,
                        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(by))),
                        modifiers: Default::default(),
                        touch_phase: gpui::TouchPhase::Moved,
                        source: Default::default(),
                    }),
                    cx,
                );
            })
            .unwrap();
    };
    let mut steps = Vec::new();
    for _ in 0..80 {
        let started = std::time::Instant::now();
        wheel(&mut window, -90.0);
        window.frame();
        steps.append(&mut vec![started.elapsed().as_secs_f64() * 1000.0]);
    }
    report("scroll step (90 pt, about two new rows)", &steps);
    let top = list.logical_scroll_top();
    println!("PERF after 80 steps the top row is {} of {}", top.item_ix, list.item_count());
    let mut flick = Vec::new();
    for i in 0..240 {
        let started = std::time::Instant::now();
        wheel(&mut window, if (i / 60) % 2 == 0 { 24.0 } else { -24.0 });
        window.frame();
        flick.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    let late = flick.iter().filter(|ms| **ms > 8.3).count();
    report(&format!("flick frame (24 pt), {late} of {} over 8.3 ms", flick.len()), &flick);
    window.picture("probe-pulls");
}

/// Digits of one width: with `tabular`, "1111" and "8888" take the same room in the
/// interface's face; without it they do not, which is what made ticking numbers shift.
// Of the two systems' typefaces only the Mac's has digits of different widths to begin with.
#[cfg(target_os = "macos")]
#[test]
fn tabular_digits_are_all_one_width() {
    let mut window = Driven::open(400.0, 300.0, busy("cursor-dark"), |_| {});
    let widths = window
        .cx
        .update_window(window.window.into(), |_, w, _| {
            let text = w.text_system().clone();
            let width = |digits: &str, features: gpui::FontFeatures| {
                let mut font = gpui::font(".SystemUIFont");
                font.features = features;
                let run = gpui::TextRun {
                    len: digits.len(),
                    font,
                    color: gpui::black(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                f32::from(text.shape_line(digits.to_string().into(), px(14.0), &[run], None).width)
            };
            let tabular = baboon_app::page_type::tabular_figures();
            (width("1111", Default::default()), width("8888", Default::default()), width("1111", tabular.clone()), width("8888", tabular))
        })
        .unwrap();
    let (ones, eights, tabular_ones, tabular_eights) = widths;
    assert!((ones - eights).abs() > 0.5, "proportional digits differ: {ones} against {eights}");
    assert!((tabular_ones - tabular_eights).abs() < 0.01, "tabular digits do not: {tabular_ones} against {tabular_eights}");
}

/// The All tab carries how many agents wait, wherever they are: the one number to glance at,
/// and none while nothing waits.
#[test]
fn the_all_tab_counts_the_agents_waiting() {
    use baboon_core::attention::{Event, Kind};
    let mut snapshot = busy("cursor-dark");
    let now = snapshot.minute as f64 * 60.0;
    let api = snapshot.groups[0].pods[0].members[0].worktree.path.clone();
    let event = |id: &str| Event {
        session_id: id.into(),
        kind: Kind::Finished,
        provider: Provider::ClaudeCode,
        title: "Fix the session refresh race".into(),
        worktree_path: api.clone(),
        at: now - 60.0,
    };
    snapshot.attention = vec![event("one"), event("two")];
    let target = pod_target(&snapshot);
    let mut window = Driven::open(1400.0, 880.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
    assert_eq!(window.read(|shell| shell.snapshot.attention.len()), 2);
    window.picture("all-tab-waiting");
    window.update(|shell, cx| {
        let mut snapshot = (*shell.snapshot).clone();
        snapshot.attention.clear();
        shell.snapshot = std::sync::Arc::new(snapshot);
        cx.notify();
    });
    window.picture("all-tab-quiet");
}

/// What a screen of one kind of conversation row costs to lay out afresh: the price the list
/// pays when such rows come on screen (GPUI's list lays out only
/// what shows, so a screen of them is the unit). The floor is a
/// conversation of one short prompt. Skipped unless `BABOON_PERF_PROBE` is set.
#[test]
fn probe_row_costs() {
    if !probing() {
        return;
    }
    let folder = std::env::temp_dir().join(format!("baboon-probe-rows-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let snapshot = busy("cursor-dark");
    let api = snapshot.running.keys().next().unwrap().clone();
    let start = baboon_core::time::now_seconds() as i64 - 3600;
    let stamp = |at: i64| baboon_core::time::from_unix(start + at);
    let user = |text: &str, at: i64| {
        json!({"type": "user", "message": {"role": "user", "content": text}, "timestamp": stamp(at), "cwd": api, "sessionId": "s1"})
            .to_string()
    };
    let assistant = |content: serde_json::Value, stop: &str, at: i64| {
        json!({"type": "assistant", "message": {"model": "claude-opus-5", "role": "assistant", "content": content, "stop_reason": stop}, "timestamp": stamp(at), "sessionId": "s1"}).to_string()
    };
    let result = |id: &str, content: &str, error: bool, at: i64| {
        let mut block = json!({"tool_use_id": id, "type": "tool_result", "content": content});
        if error {
            block["is_error"] = json!(true);
        }
        json!({"type": "user", "message": {"role": "user", "content": [block]}, "timestamp": stamp(at), "sessionId": "s1"}).to_string()
    };
    let output: String = (1..=110)
        .map(|i| format!("  ✓ test case {i} passed in 0.0{i}s — src/module{}/thing.test.ts (renders, hydrates, and settles)", i % 7))
        .collect::<Vec<_>>()
        .join("\n");
    let ask = "Fix the failing tests in module 1, then run the whole suite and lint what you touched";
    // Twenty steps of one kind in one turn.
    let steps = |kind: &str| -> Vec<String> {
        let mut lines = vec![user(ask, 0)];
        for n in 0..20 {
            let id = format!("t{n}");
            let at = 2 + n * 4;
            match kind {
                "command" => {
                    lines.push(assistant(json!([{"type": "tool_use", "id": id, "name": "Bash", "input": {"command": "npm test -- src/module1", "description": "Run the tests"}}]), "tool_use", at));
                    lines.push(result(&id, &output, false, at + 3));
                }
                "edit" => {
                    lines.push(assistant(json!([{"type": "tool_use", "id": id, "name": "Edit", "input": {
                        "file_path": format!("{api}/src/thing.ts"),
                        "old_string": "export const value = compute(1)\nexport const other = compute(2)",
                        "new_string": "export const value = compute(1, { retries: 3 })\nexport const other = compute(2, { retries: 3 })\nexport const third = compute(3)",
                        "replace_all": false
                    }}]), "tool_use", at));
                    lines.push(result(&id, "The file has been updated.", false, at + 1));
                }
                _ => {
                    lines.push(assistant(json!([{"type": "tool_use", "id": id, "name": "Bash", "input": {"command": "npm run lint -- src", "description": "Lint"}}]), "tool_use", at));
                    lines.push(result(&id, "Exit code 1\nsrc/thing.ts\n  12:3  error  Unexpected any\n\n1 problem", true, at + 2));
                }
            }
        }
        lines.push(assistant(json!([{"type": "text", "text": "Done."}]), "end_turn", 200));
        lines
    };
    let paragraph = "Module 1 is fixed. The suite passes, one lint error remains, an `any` at line 12, which is pre-existing. Next I would look at module 2, whose tests share the same fixture and will fail the same way once the retry lands there.";
    let bullets = (1..=12)
        .map(|i| format!("- `src/module1/thing{i}.ts`: `compute` now retries **three times** before giving up, and the setup no longer awaits a promise that never settles"))
        .collect::<Vec<_>>()
        .join("\n");
    let table = "| File | Before | After |\n| --- | --- | --- |\n".to_string()
        + &(1..=8).map(|i| format!("| thing{i}.ts | {} failing | 0 failing |", i * 3)).collect::<Vec<_>>().join("\n");
    let code = "```ts\n".to_string()
        + &(1..=30)
            .map(|i| format!("export const value{i} = compute({i}, {{ retries: 3, backoff: 'exponential' }})"))
            .collect::<Vec<_>>()
            .join("\n")
        + "\n```";
    // Twenty turns, each a prompt and one reply of this text.
    let replies = |text: &str| -> Vec<String> {
        let mut lines = Vec::new();
        for n in 0..20 {
            lines.push(user(&format!("Turn {n}: {ask}"), n * 10));
            lines.push(assistant(json!([{"type": "text", "text": text}]), "end_turn", n * 10 + 5));
        }
        lines
    };
    let cases: Vec<(&str, Vec<String>, bool)> = vec![
        ("floor: one short prompt", vec![user("npm test -- src/module1", 0)], false),
        ("steps, closed commands", steps("command"), false),
        ("steps, opened commands with 6 KB output", steps("command"), true),
        ("steps, opened edits (5-line diff)", steps("edit"), true),
        ("steps, failed commands, opened", steps("failed"), true),
        ("replies, a paragraph", replies(paragraph), false),
        ("replies, 12 bullets", replies(&bullets), false),
        ("replies, a table of 8 rows", replies(&table), false),
        ("replies, code of 30 lines", replies(&code), false),
    ];
    for (number, (label, lines, open)) in cases.into_iter().enumerate() {
        let log = folder.join(format!("s{number}.jsonl"));
        std::fs::write(&log, lines.join("\n") + "\n").unwrap();
        let mut snapshot = snapshot.clone();
        let session = snapshot.running.get_mut(&api).unwrap()[0].session.as_mut().unwrap();
        session.transcript = Some(log);
        let id = session.id();
        let target = pod_target(&snapshot);
        let mut window = Driven::open(1400.0, 800.0, snapshot, move |shell| shell.selection.activate_workbench(&target));
        window.update({
            let id = id.clone();
            move |shell, cx| {
                shell.selection.change_layout(None, |layout| layout.display(&Page::Agent { id }, false, false));
                cx.notify();
            }
        });
        let started = std::time::Instant::now();
        // The frame in which the rows first show is the cold one: their text shaped afresh.
        let mut cold;
        loop {
            cold = window.frame();
            let at = id.clone();
            if window.read(move |shell| shell.talks.get(&at).is_some_and(|talk| talk.loaded)) {
                break;
            }
            assert!(started.elapsed() < std::time::Duration::from_secs(30), "the conversation opens");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        if open {
            let session = id.clone();
            let opened = window.update(move |shell, cx| {
                let steps: Vec<String> = shell.talks[&session]
                    .read
                    .turns
                    .iter()
                    .flat_map(|turn| &turn.items)
                    .filter_map(|item| match item {
                        baboon_core::conversation::Item::Step(step) => Some(step.id.clone()),
                        _ => None,
                    })
                    .collect();
                for step in &steps {
                    shell.toggle_step(&session, step);
                }
                cx.notify();
                steps.len()
            });
            assert_eq!(opened, 20, "every step is opened");
            cold = window.frame();
        }
        let list = window.read({
            let at = id.clone();
            move |shell| shell.talks[&at].list.clone()
        });
        let samples: Vec<f64> = (0..25)
            .map(|_| {
                list.remeasure();
                window.frame()
            })
            .collect();
        println!("PERF row screen, {label}: first showing {cold:.1}ms");
        report(&format!("row screen, {label}, laid out again"), &samples);
    }
    let _ = std::fs::remove_dir_all(&folder);
}

/// The user's own load, offscreen: the state file `BABOON_REAL_STATE`
/// names is copied into a disposable home, so nothing is ever written beside the original; their
/// repositories are read, with git's optional locks off (`child_environment`); their agents' logs
/// are read unless `BABOON_PROBE_NO_LOGS` is set. Measures the first refresh, the window's first
/// build on Pods, a scroll of Pods frame by frame, a switch to each open tab, and frames while the
/// background loops run. Skipped unless `BABOON_REAL_STATE` is set.
#[test]
fn probe_real_load() {
    let Ok(path) = std::env::var("BABOON_REAL_STATE") else {
        return;
    };
    let home = std::env::temp_dir().join(format!("baboon-real-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    std::fs::copy(&path, home.join("state.json")).unwrap();
    let started = std::time::Instant::now();
    let mut engine = baboon_core::Engine::open(&home).unwrap();
    engine.refresh();
    println!("PERF first refresh (scan of every project): {:.0}ms", started.elapsed().as_secs_f64() * 1000.0);
    let mut scanner = baboon_core::sessions::Scanner::new(home.clone(), Some(home.join("session-ties.json")));
    if std::env::var("BABOON_PROBE_NO_LOGS").is_ok() {
        scanner.claude_config = None;
        scanner.codex_home = None;
        scanner.crush_global = home.join(".local/share/crush");
    }
    let mut api = baboon_server::api::Api::with_scanner(engine, scanner);
    let started = std::time::Instant::now();
    // The window as it was left — its open tabs — brought back as main.rs brings it back.
    let restored = api.window();
    let mut window = Driven::open_live(1800.0, 1100.0, api);
    window.update(move |shell, cx| {
        shell.selection = restored;
        cx.notify();
    });
    window.run(baboon_app::Act::ShowAll);
    window.run(baboon_app::Act::ShowMainView(MainView::Pods));
    let first = window.frame();
    println!("PERF first build of the window on Pods: {:.0}ms (its first frame {first:.1}ms)", started.elapsed().as_secs_f64() * 1000.0);
    let (pods, worktrees, sessions, tabs) = window.read(|shell| {
        let snapshot = &shell.snapshot;
        (
            snapshot.groups.iter().map(|group| group.pods.len()).sum::<usize>(),
            snapshot.groups.iter().flat_map(|group| &group.pods).map(|pod| pod.members.len()).sum::<usize>(),
            snapshot.running.values().map(Vec::len).sum::<usize>(),
            shell.selection.open.len(),
        )
    });
    println!("LOAD pods={pods} worktrees={worktrees} running={sessions} tabs={tabs}");

    // 1. Pods, scrolled to the end and back, a wheel's notch a frame.
    let center = gpui::point(px(900.0), px(600.0));
    let wheel = |window: &mut Driven, by: f32| {
        window
            .cx
            .update_window(window.window.into(), |_, w, cx| {
                w.dispatch_event(
                    gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                        position: center,
                        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(by))),
                        modifiers: Default::default(),
                        touch_phase: gpui::TouchPhase::Moved,
                        source: Default::default(),
                    }),
                    cx,
                );
            })
            .unwrap();
    };
    let mut scroll = Vec::new();
    for by in std::iter::repeat_n(-120.0, 60).chain(std::iter::repeat_n(120.0, 60)) {
        wheel(&mut window, by);
        scroll.push(window.frame());
    }
    report("Pods scrolled end to end", &scroll);

    // 2. Each open tab, then back to Pods.
    let open = window.read(|shell| shell.selection.open.clone());
    let mut switches = Vec::new();
    for target in open {
        window.update(move |shell, cx| {
            shell.selection.activate_workbench(&target);
            cx.notify();
        });
        switches.push(window.frame());
        window.run(baboon_app::Act::ShowAll);
        switches.push(window.frame());
    }
    if switches.is_empty() {
        println!("PERF tab switches: none open");
    } else {
        report("tab switches (to the tab, and back to All)", &switches);
    }

    // 3. Three seconds as the window sits, its background loops running.
    let mut idle = Vec::new();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while std::time::Instant::now() < until {
        idle.push(window.frame());
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
    report("frames while the background loops run", &idle);
    let _ = std::fs::remove_dir_all(&home);
}

/// The New Pod sheet's tickets: the tracker is switched with a click, every ticket found can be
/// reached, and a chosen one names the pod. Then an operation part of the way through.
#[test]
fn tickets_are_chosen_in_the_new_pod_sheet_and_an_operation_shows_where_it_is() {
    use baboon_app::sheets::{Sheet, SheetAct};
    use baboon_core::engine::StepStatus;
    use baboon_core::operations::Progress;
    let mut window = Driven::open(1000.0, 800.0, fixture("baboon-classic", ProjectScope::Current), |_| {});
    window.run(baboon_app::Act::Sheet(SheetAct::NewPod(None)));
    window.update(|shell, cx| {
        let Some(Sheet::NewPod(sheet)) = &mut shell.sheet else { panic!("the New Pod sheet") };
        sheet.trackers = Some(vec!["linear", "jira"]);
        sheet.room_problem = None;
        sheet.found = (0..12)
            .map(|index| {
                let (state, kind) = [("Todo", "unstarted"), ("In Progress", "started"), ("Done", "completed")][index % 3];
                serde_json::from_value(json!({
                    "id": index.to_string(), "identifier": format!("DEMO-{}", 120 + index), "title": format!("Ticket number {index}"),
                    "url": "https://example.com", "branchName": format!("demo-{}-ticket", 120 + index), "stateName": state, "stateType": kind
                }))
                .unwrap()
            })
            .collect();
        cx.notify();
    });
    window.picture("sheet-new-pod-tickets");
    window.run(baboon_app::Act::Sheet(SheetAct::PickIssue(11)));
    let named = window.update(|shell, cx| match &shell.sheet {
        Some(Sheet::NewPod(sheet)) => (sheet.issues.len(), sheet.final_slug(cx)),
        _ => (0, String::new()),
    });
    assert_eq!(named, (1, "demo-131".to_string()));
    window.picture("sheet-new-pod-chosen");
    window.run(baboon_app::Act::Sheet(SheetAct::Dismiss));

    let log = window.update(|shell, cx| {
        let progress = Progress::titled("Creating pod", "Pod created", "DEMO-131", &["api", "web", "docs", "Demo"]);
        let log = shell.operations.begin(progress, true, true);
        shell.sheet = Some(Sheet::Operation);
        cx.notify();
        log
    });
    log.step(0, StepStatus::Done);
    log.step(1, StepStatus::Failed("The branch is checked out somewhere else.".into()));
    log.step(2, StepStatus::Running);
    log.log(2, "Preparing worktree (new branch 'demo-131-ticket')");
    log.log(2, "Updating files: 48% (1024/2130)");
    window.picture("sheet-operation-running");
}

/// The progress sheet's own tick is the setting: turned on there, it is on in Settings.
#[test]
fn the_progress_sheet_can_be_told_to_close_by_itself_while_it_runs() {
    use baboon_core::operations::Progress;
    let (api, base) = live_project("close-by-itself");
    let mut window = Driven::open_live(1000.0, 800.0, api);
    window.update(|shell, cx| {
        shell.operations.begin(Progress::titled("Removing worktree", "Worktree removed", "web", &["web"]), true, true);
        shell.sheet = Some(baboon_app::sheets::Sheet::Operation);
        cx.notify();
    });
    window.picture("sheet-operation-closes");
    assert!(!window.read(|shell| shell.snapshot.prefs.auto_close_log));
    window.click(330.0, 466.0);
    window.until("the setting", |shell| shell.snapshot.prefs.auto_close_log);
    drop(window);
    let _ = std::fs::remove_dir_all(&base);
}

/// A pod whose first repository has a server with several ports running outside the app, a
/// hosted agent with a long name, and sessions that were compacted.
fn serving(theme: &str) -> Snapshot {
    let mut snapshot = busy(theme);
    let api = snapshot.groups[0].pods[0].members[0].worktree.path.clone();
    let now = snapshot.minute as f64 * 60.0;
    let server = |port: u16, pid: i32| WorktreeServer {
        port,
        pid,
        owner: 30,
        process_name: "node".into(),
        command: "next dev".into(),
        cwd: api.clone(),
        started_at: now - 300.0,
    };
    let running = snapshot.running.get_mut(&api).unwrap();
    let hosted = running[0].session.as_mut().unwrap();
    hosted.title = "Fix the session refresh race when two tabs renew the same token at the same moment".into();
    hosted.compactions = 3;
    running[1].session.as_mut().unwrap().compactions = 12;
    let mut dev = running[2].clone();
    dev.id = "p:30".into();
    let process = dev.process.as_mut().unwrap();
    (process.pid, process.name) = (30, "node".into());
    process.arguments = ["node", "/w/node_modules/.bin/next", "dev", "--port", "7876", "--experimental-https"].map(String::from).to_vec();
    dev.children = Vec::new();
    dev.servers = vec![server(3000, 30), server(3001, 31), server(7876, 32), server(9229, 33)];
    running.insert(2, dev);
    snapshot.past.get_mut(&api).unwrap()[0].compactions = 2;
    snapshot
}

#[test]
fn a_running_row_keeps_everything_under_the_pointer_and_grows_to_show_it_whole() {
    let mut snapshot = serving("cursor-dark");
    snapshot.prefs.workbench_sidebar = 260.0;
    let target = pod_target(&snapshot);
    let api = snapshot.groups[0].pods[0].members[0].worktree.path.clone();
    let mut window = Driven::open(1400.0, 1000.0, snapshot, {
        let target = target.clone();
        move |shell| shell.selection.activate_workbench(&target)
    });
    let row = format!("live:{api}:t:{TERMINAL}");
    let height = |window: &mut Driven, key: &str| {
        window.read(|shell| {
            let lists = shell.sidebar_lists.borrow();
            let list = &lists[&target];
            f32::from(list.state.bounds_for_item(list.position(key).expect("the row is listed")).expect("and drawn").size.height)
        })
    };
    // Whether anything of a colour is drawn in a stretch of the row.
    let drawn = |window: &mut Driven, from: f32, to: f32, colour: fn([u8; 4]) -> bool| {
        let shot = window.shot();
        let scale = shot.width() as f32 / 1400.0;
        let (x, y) = ((from * scale) as u32..(to * scale) as u32, (376.0 * scale) as u32..(396.0 * scale) as u32);
        x.flat_map(|x| y.clone().map(move |y| (x, y))).any(|(x, y)| colour(shot.get_pixel(x, y).0))
    };
    let compactions: fn([u8; 4]) -> bool = |[r, g, b, _]| r < 90 && g > 140 && b > 160;
    let state: fn([u8; 4]) -> bool = |[r, g, b, _]| r < 90 && g > 170 && b < 110;
    window.hover(1000.0, 900.0);
    window.picture("sidebar-running");
    let rest = height(&mut window, &row);
    assert!(drawn(&mut window, 205.0, 226.0, compactions) && drawn(&mut window, 228.0, 244.0, state));

    // Under the pointer the row is as tall as its whole title needs, with all it had.
    window.hover(122.0, 376.0);
    window.picture("sidebar-running-whole");
    assert!(height(&mut window, &row) > rest + 40.0, "{rest}");
    assert!(drawn(&mut window, 205.0, 226.0, compactions) && drawn(&mut window, 228.0, 244.0, state), "nothing gave way");
    window.hover(1000.0, 900.0);
    assert_eq!(height(&mut window, &row), rest, "and as it was once the pointer has left");

    // A port is a way out to the browser: the row under it neither opens nor is dragged off,
    // even by a hand that slips a little.
    let showing = |shell: &Shell| shell.selection.layout_for(None).focused_page();
    let dragging = |window: &mut Driven| window.cx.update(|cx| cx.has_active_drag());
    window.click(97.0, 397.0);
    window.hold((97.0, 397.0), &[(100.0, 398.0), (103.0, 398.0)]);
    assert!(!dragging(&mut window));
    window.release((103.0, 398.0));
    // So is one on the head of a list that is folded, which stays folded.
    window.click(172.0, 421.0);
    assert!(!window.read(|shell| shell.folds.contains(&format!("elsewhere:{api}"))));
    assert_eq!(window.read(showing), Page::Overview);
    window.hold((122.0, 376.0), &[(125.0, 377.0), (130.0, 378.0)]);
    assert!(dragging(&mut window), "the row itself is still one to drag");
    window.release((130.0, 378.0));
    window.click(122.0, 376.0);
    assert!(matches!(window.read(showing), Page::Agent { .. }));

    // With the lists open: a past session's compactions, and a row that fits stays as it is.
    window.update(|shell, cx| {
        shell.folds.extend([format!("elsewhere:{api}"), format!("history:{api}")]);
        cx.notify();
    });
    let shell_row = format!("live:{api}:p:20");
    let rest = height(&mut window, &shell_row);
    window.hover(120.0, 790.0);
    window.picture("sidebar-running-open");
    assert_eq!(window.read(|shell| shell.sidebar_whole.clone()), Some(shell_row.clone()));
    assert_eq!(height(&mut window, &shell_row), rest);
}

#[test]
fn as_many_ports_show_as_there_is_room_for_and_always_one() {
    use baboon_app::workbench::sidebar::ports_at_rest;
    assert_eq!((ports_at_rest(260.0, 0), ports_at_rest(260.0, 1), ports_at_rest(260.0, 4)), (0, 1, 1));
    assert_eq!((ports_at_rest(320.0, 4), ports_at_rest(420.0, 4), ports_at_rest(460.0, 9)), (2, 4, 4));
}

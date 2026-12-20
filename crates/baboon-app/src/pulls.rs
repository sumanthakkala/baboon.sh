//! Git Ops' Pull Requests: every pull request behind the project's branches, and what asks for
//! a review, in bands.
//!
//! One read asks GitHub for the branches' pull requests and for the review queue, off the
//! interface's thread and off the engine's worker; the engine maps what comes back to pods,
//! worktrees and tickets, and the page draws the bands it is handed.

use crate::controls::{empty_state, segment, segmented_well, Segment};
use crate::icons::icon;
use crate::menu::MenuItem;
use crate::page_type::PageType;
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::board::{Group, Scope};
use baboon_core::github::table::Columns;
use baboon_core::github::{PullRequest, PullRequestState};
use baboon_core::review_settings::Mode;
use baboon_core::reviews::People;
use baboon_server::api::{PullBoard, PullRow};
use gpui::{div, prelude::*, AnyElement, Context, Div, FontWeight, Hsla, MouseButton, SharedString, Window};
use std::collections::HashMap;
use std::sync::Arc;

/// A list younger than this is shown as it is while the page is up.
const FRESH_FOR: f64 = 120.0;
/// How often the clock reads the review queue: one GraphQL query, however many repositories.
const POLL_EVERY: f64 = 180.0;

#[derive(Clone, Debug, PartialEq)]
pub enum PullsAct {
    /// Shows the list, for this project or for every one.
    Show {
        all: bool,
    },
    /// Shows the list for one project, whichever is selected.
    ShowProject(uuid::Uuid),
    Mode(Mode),
    Author(Option<String>),
    Reviewer(Option<String>),
    /// Opens the menu of authors, or of reviewers.
    Pick {
        reviewers: bool,
    },
    MarkSeen,
    Refresh,
    /// A row's right-click menu.
    Menu(String),
}

#[derive(Default)]
pub struct PullsView {
    /// Every project's pull requests rather than one project's.
    pub all: bool,
    /// The one project whose pull requests show when not all: the sidebar's pick, else the
    /// selected project.
    pub project: Option<uuid::Uuid>,
    pub author: Option<String>,
    pub reviewer: Option<String>,
    pub board: PullBoard,
    pub loading: bool,
    /// When GitHub was last asked.
    pub read_at: Option<f64>,
    /// The clock the ages are measured against; a test fixes it.
    pub now: Option<f64>,
    /// Reads the pull requests and the review queue by the clock, whatever page is showing,
    /// so a review asked of the user is announced soon after it is made. On only in the app
    /// itself: a test asks when it means to.
    pub auto: bool,
    /// When the clock last asked.
    pub(crate) polled_at: Option<f64>,
    /// How wide the page was drawn last, in points: what the columns are fitted to.
    pub width: std::rc::Rc<std::cell::Cell<f32>>,
    /// The bands' heads and rows as one list, of which only what is on screen is built.
    pub listed: Listed,
}

/// The board flattened for a lazy list: each item a band's head, or one of its rows. The
/// list's own state (where it is scrolled, what it measured) is kept while the shape of the
/// board stays the same, so a re-read does not send the page back to the top.
pub struct Listed {
    pub list: gpui::ListState,
    flat: Vec<(usize, Option<usize>)>,
}

impl Default for Listed {
    fn default() -> Listed {
        Listed { list: gpui::ListState::new(0, gpui::ListAlignment::Top, gpui::px(600.0)), flat: Vec::new() }
    }
}

impl Listed {
    pub fn count(&self) -> usize {
        self.flat.len()
    }
}

impl PullsView {
    /// Lays the board out as the list's items again; the list starts over only when the
    /// bands or how many rows each has have changed.
    fn relist(&mut self) {
        let flat: Vec<(usize, Option<usize>)> = self
            .board
            .bands
            .iter()
            .enumerate()
            .flat_map(|(band, (_, rows))| std::iter::once((band, None)).chain((0..rows.len()).map(move |row| (band, Some(row)))))
            .collect();
        if flat != self.listed.flat {
            self.listed.list.reset(flat.len());
            self.listed.flat = flat;
        }
    }

    pub fn now(&self) -> f64 {
        self.now.unwrap_or_else(baboon_core::time::now_seconds)
    }

    pub fn rows(&self) -> impl Iterator<Item = &PullRow> {
        self.board.bands.iter().flat_map(|(_, rows)| rows)
    }
}

/// GitHub's pictures of the people on the board (see `baboon_core::avatars` for the store:
/// its key, its bounds, and how often a missing picture is asked for again). A row never
/// fetches: the board asks for the logins it lists when it is redrawn, and a row reads what
/// has arrived.
#[derive(Default)]
pub struct Faces {
    pub store: baboon_core::avatars::Avatars,
    /// Where pictures are asked for: GitHub in the running app. None under test, where
    /// nothing is asked for unless the test points this at its stand-in.
    pub base: Option<String>,
    /// The published pictures as the window draws them, made once when they are published
    /// and dropped with the store's own entry.
    images: HashMap<String, Arc<gpui::Image>>,
}

impl Faces {
    /// The picture of a login, when it has arrived.
    pub fn image(&self, login: &str) -> Option<Arc<gpui::Image>> {
        self.images.get(&login.to_lowercase()).cloned()
    }

    pub fn count(&self) -> usize {
        self.images.len()
    }
}

/// What kind of picture the bytes are, by how they begin: GitHub answers `.png` with whatever
/// the account uploaded.
pub(crate) fn picture_format(bytes: &[u8]) -> Option<gpui::ImageFormat> {
    use gpui::ImageFormat;
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some(ImageFormat::Png),
        [0xff, 0xd8, ..] => Some(ImageFormat::Jpeg),
        [b'G', b'I', b'F', ..] => Some(ImageFormat::Gif),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some(ImageFormat::Webp),
        _ if bytes.starts_with(b"<svg") || bytes.starts_with(b"<?xml") => Some(ImageFormat::Svg),
        _ => None,
    }
}

/// A person's picture cut to a circle, when it has arrived.
fn face(shell: &Shell, login: &str, size: f32) -> Option<AnyElement> {
    let image = shell.faces.image(login)?;
    Some(gpui::img(image).flex_none().size(pt(size)).rounded_full().into_any_element())
}

impl Shell {
    /// Every login the board lists: authors, and who is asked or has answered.
    fn board_logins(&self) -> Vec<String> {
        let mut logins: Vec<String> = self
            .pulls
            .rows()
            .filter_map(|row| row.entry.people.as_ref())
            .flat_map(|people| std::iter::once(people.author.clone()).chain(people.reviewer_names()))
            .map(|login| login.to_lowercase())
            .collect();
        logins.sort();
        logins.dedup();
        logins
    }

    /// Asks for the pictures of the people the board now lists that are not here yet.
    fn prefetch_faces(&mut self, cx: &mut Context<Self>) {
        if self.faces.base.is_none() {
            return;
        }
        let logins = self.board_logins();
        let start = self.faces.store.prefetch(logins.iter().map(String::as_str), baboon_core::time::now_seconds());
        self.start_faces(start, cx);
    }

    fn start_faces(&mut self, logins: Vec<String>, cx: &mut Context<Self>) {
        let Some(base) = self.faces.base.clone() else { return };
        for login in logins {
            let base = base.clone();
            cx.spawn(async move |this, cx| {
                let asked = login.clone();
                let picture = cx.background_executor().spawn(async move { baboon_core::avatars::download(&base, &asked) }).await;
                let schedule = this
                    .update(cx, |shell: &mut Shell, cx| {
                        let (next, schedule) = shell.faces.store.finished(&login, picture, baboon_core::time::now_seconds());
                        shell.start_faces(next, cx);
                        // The last of a burst: everything that arrived is published at once.
                        if shell.faces.store.is_idle() {
                            shell.publish_faces(cx);
                            return false;
                        }
                        schedule
                    })
                    .unwrap_or(false);
                if schedule {
                    // A burst's arrivals are published together, a moment after the first.
                    let wait = std::time::Duration::from_secs_f64(baboon_core::avatars::FLUSH_DELAY);
                    cx.background_executor().timer(wait).await;
                    let _ = this.update(cx, |shell: &mut Shell, cx| shell.publish_faces(cx));
                }
            })
            .detach();
        }
    }

    /// Publishes what arrived: the rows have pictures to read, and are drawn again once.
    pub fn publish_faces(&mut self, cx: &mut Context<Self>) {
        if !self.faces.store.flush() {
            return;
        }
        let logins = self.board_logins();
        let store = &self.faces.store;
        self.faces.images.retain(|login, _| store.avatar(login).is_some());
        for login in logins {
            if self.faces.images.contains_key(&login) {
                continue;
            }
            let Some(bytes) = self.faces.store.avatar(&login) else { continue };
            if let Some(format) = picture_format(&bytes) {
                self.faces.images.insert(login, Arc::new(gpui::Image::from_bytes(format, bytes.to_vec())));
            }
        }
        cx.notify();
    }

    /// The projects the board shows: every one, a project picked, or the one showing. A project
    /// picked and since removed reads as every project.
    pub fn pulls_scope(&self) -> Scope {
        if self.pulls.all {
            return Scope::All;
        }
        match self.pulls.project {
            Some(id) if self.snapshot.project(id).is_some() => Scope::Project(id),
            Some(_) => Scope::All,
            None => self.snapshot.selected_project.map_or(Scope::All, Scope::Project),
        }
    }

    /// Draws the board again from what the engine holds, without asking GitHub.
    pub(crate) fn redraw_pulls(&mut self, cx: &mut Context<Self>) {
        let (scope, author, reviewer) = (self.pulls_scope(), self.pulls.author.clone(), self.pulls.reviewer.clone());
        self.ask_then(
            cx,
            move |api| api.pull_board(scope, author.as_deref(), reviewer.as_deref()),
            |shell, board, cx| {
                shell.pulls.board = board;
                shell.pulls.relist();
                shell.prefetch_faces(cx);
                cx.notify();
            },
        );
    }

    /// The clock's look: at launch, then every three minutes, with the window in use or not.
    pub fn pulls_tick(&mut self, cx: &mut Context<Self>) {
        if !self.pulls.auto {
            return;
        }
        let now = self.pulls.now();
        if self.pulls.polled_at.is_some_and(|at| now - at < POLL_EVERY) {
            return;
        }
        self.pulls.polled_at = Some(now);
        self.refresh_pulls(false, cx);
    }

    /// Reads the pull requests again when the list has gone old, or at once when `force`.
    pub fn refresh_pulls(&mut self, force: bool, cx: &mut Context<Self>) {
        if !self.has_engine() || self.pulls.loading {
            return;
        }
        let now = self.pulls.now();
        if !force && self.pulls.read_at.is_some_and(|at| now - at < FRESH_FOR) {
            return;
        }
        self.pulls.loading = true;
        self.pulls.read_at = Some(now);
        self.redraw_pulls(cx);
        self.ask_then(
            cx,
            |api| api.pull_reader(),
            |shell, reader, cx| {
                let done = |shell: &mut Shell, cx: &mut Context<Shell>| {
                    shell.pulls.loading = false;
                    shell.redraw_pulls(cx);
                };
                let reader = match reader {
                    Ok(reader) => reader,
                    Err(why) => {
                        shell.ask_then(cx, move |api| api.pulls_unreadable(why), move |shell, _, cx| done(shell, cx));
                        return;
                    }
                };
                cx.spawn(async move |this, cx| {
                    let asked = reader.clone();
                    let read = cx.background_executor().spawn(async move { asked.read() }).await;
                    let _ = this.update(cx, |shell: &mut Shell, cx| {
                        shell.ask_then(
                            cx,
                            move |api| api.take_pulls(&reader, read),
                            move |shell, (announcement, sound), cx| {
                                shell.announce_reviews(announcement, sound);
                                done(shell, cx)
                            },
                        );
                    });
                })
                .detach();
            },
        );
        cx.notify();
    }

    pub fn pulls_act(&mut self, act: PullsAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            PullsAct::ShowProject(id) => {
                self.gitops.pulls = true;
                self.pulls.all = false;
                self.pulls.project = Some(id);
                self.redraw_pulls(cx);
                self.refresh_pulls(false, cx);
            }
            PullsAct::Show { all } => {
                self.gitops.pulls = true;
                self.pulls.all = all;
                if !all {
                    self.pulls.project = None;
                }
                self.redraw_pulls(cx);
                self.refresh_pulls(false, cx);
            }
            PullsAct::Mode(mode) => {
                self.pulls.board.mode = mode;
                self.ask(move |api| api.engine.update_review_settings(|settings| settings.mode = mode));
                self.redraw_pulls(cx);
            }
            PullsAct::Author(author) => {
                self.pulls.author = author;
                self.redraw_pulls(cx);
            }
            PullsAct::Reviewer(reviewer) => {
                self.pulls.reviewer = reviewer;
                self.redraw_pulls(cx);
            }
            PullsAct::Pick { reviewers } => {
                let (names, chosen) = if reviewers {
                    (&self.pulls.board.reviewers, &self.pulls.reviewer)
                } else {
                    (&self.pulls.board.authors, &self.pulls.author)
                };
                let pick = |name: Option<String>| Act::Pulls(if reviewers { PullsAct::Reviewer(name) } else { PullsAct::Author(name) });
                let mut items = vec![MenuItem::checked("Anyone", chosen.is_none(), pick(None)), MenuItem::Separator];
                for name in names {
                    let title = if name.eq_ignore_ascii_case(&self.pulls.board.viewer) { format!("{name} (you)") } else { name.clone() };
                    items.push(MenuItem::checked(title, chosen.as_deref() == Some(name.as_str()), pick(Some(name.clone()))));
                }
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
            PullsAct::MarkSeen => {
                self.pulls.board.unseen = 0;
                // Looked at: the notifications already delivered go with the count.
                self.ask_then(cx, |api| api.engine.mark_review_requests_seen(), |shell, seen, _| shell.withdraw_reviews(&seen));
                self.redraw_pulls(cx);
            }
            PullsAct::Refresh => self.refresh_pulls(true, cx),
            PullsAct::Menu(id) => {
                let Some(row) = self.pulls.rows().find(|row| row.entry.id() == id) else { return };
                let entry = &row.entry;
                // A loop that is running can be stopped; one can be started on an open pull
                // request this account has already reviewed.
                let again = if row.looping {
                    Some(MenuItem::action(
                        "Stop Reviewing Again on New Commits",
                        Act::Review(crate::reviews::ReviewAct::StopLoop(entry.id())),
                    ))
                } else if entry.pr.state == PullRequestState::Open
                    && entry.people.as_ref().is_some_and(|people| people.viewer_reviewed_at.is_some())
                {
                    Some(MenuItem::action(
                        "Review Again on New Commits Until Approved",
                        Act::Review(crate::reviews::ReviewAct::KeepReviewing(entry.id())),
                    ))
                } else {
                    None
                };
                let mut items = vec![
                    MenuItem::action("Review…", Act::Review(crate::reviews::ReviewAct::Open(entry.id()))),
                    // The skills straight away: no sheet, every choice as the settings have it.
                    MenuItem::Submenu {
                        title: "Review With".into(),
                        items: self
                            .pulls
                            .board
                            .skills
                            .iter()
                            .map(|skill| {
                                let quick = crate::reviews::ReviewAct::Quick { pull: entry.id(), skill: skill.id.clone() };
                                MenuItem::action(skill.menu_title(), Act::Review(quick))
                            })
                            .chain([
                                MenuItem::Separator,
                                MenuItem::action("Review Skills…", Act::Skills(crate::review_skills::SkillsAct::Open)),
                            ])
                            .collect(),
                    },
                ];
                items.splice(1..1, again);
                items.extend([
                    MenuItem::Separator,
                    MenuItem::action("Open on GitHub", Act::OpenUrl(entry.pr.url.clone())),
                    MenuItem::action("Copy Link", Act::CopyText(entry.pr.url.clone())),
                    MenuItem::action(
                        "Copy Link as Markdown",
                        Act::CopyText(format!("[#{} {}]({})", entry.pr.number, entry.pr.title, entry.pr.url)),
                    ),
                ]);
                if let Some(author) = entry.people.as_ref().map(|people| people.author.clone()).filter(|author| !author.is_empty()) {
                    items.push(MenuItem::Separator);
                    items.push(MenuItem::action(format!("Only Pull Requests by {author}"), Act::Pulls(PullsAct::Author(Some(author)))));
                }
                if let Some(pod) = &entry.pod {
                    items.push(MenuItem::Separator);
                    items.push(MenuItem::action(
                        format!("Open {}", pod.name()),
                        Act::OpenPod { project: pod.project_id, slug: pod.slug.clone() },
                    ));
                } else if let Some(worktree) = &entry.worktree {
                    items.push(MenuItem::Separator);
                    items.push(MenuItem::action(
                        format!("Open {}", worktree.folder_name()),
                        Act::OpenAround { path: worktree.path.clone() },
                    ));
                }
                for issue in &entry.issues {
                    items.push(MenuItem::action(format!("Open {}", issue.identifier), Act::OpenUrl(issue.url.clone())));
                }
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
        }
        cx.notify();
    }
}

// MARK: Drawing

/// The one phrase a pull request wears everywhere, and its colour.
pub fn headline(palette: &Palette, pr: &PullRequest) -> (&'static str, Hsla) {
    match pr.state {
        PullRequestState::Merged => ("Merged", palette.purple()),
        PullRequestState::Closed => ("Closed", palette.red()),
        PullRequestState::Open if pr.is_draft => ("Draft", palette.secondary()),
        PullRequestState::Open => match pr.review_decision.as_deref() {
            Some("APPROVED") => ("Approved", palette.green()),
            Some("CHANGES_REQUESTED") => ("Changes requested", palette.red()),
            Some("REVIEW_REQUIRED") => ("Review required", palette.orange()),
            _ => ("Open", palette.green()),
        },
    }
}

const REVIEW: f32 = baboon_core::github::table::ACTIONS;

thread_local! {
    /// The columns of the table being drawn: fitted to the page's width once per frame, read by
    /// every cell and the column names, so a row and its header can never disagree.
    static COLUMNS: std::cell::Cell<Columns> = std::cell::Cell::new(Columns::fit(2200.0));
}

fn columns_now() -> Columns {
    COLUMNS.with(|slot| slot.get())
}

/// Who is asked and who has answered, three at most: a mark per standing.
fn reviewers(shell: &Shell, people: &People) -> Div {
    let palette = &shell.palette;
    let asked = &people.requested;
    let answered = people
        .reviews
        .iter()
        .filter(|review| !asked.iter().any(|name| name.eq_ignore_ascii_case(&review.author)) && review.author != people.author);
    let all: Vec<(String, &str)> = asked
        .iter()
        .map(|name| (name.clone(), "ASKED"))
        .chain(answered.map(|review| (review.author.clone(), review.state.as_str())))
        .collect();
    let mut line = div().flex().items_center().gap(pt(7.0)).text_size(pt(11.0)).text_color(palette.secondary());
    if all.is_empty() {
        return line.text_color(palette.tertiary()).child("no reviewers");
    }
    for (name, state) in all.iter().take(3) {
        let (glyph, tint) = match *state {
            "APPROVED" => ("check", palette.green()),
            "CHANGES_REQUESTED" => ("x", palette.red()),
            "COMMENTED" => ("bubble", palette.secondary()),
            "ASKED" => ("circle", palette.orange()),
            _ => ("circle", palette.secondary()),
        };
        let short = name.rsplit('/').next().unwrap_or(name).to_string();
        line = line.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(3.0))
                .child(icon(glyph).size(pt(9.0)).text_color(tint))
                .children(face(shell, name, baboon_core::avatars::SMALL_POINTS as f32))
                .child(short),
        );
    }
    if all.len() > 3 {
        line = line.child(div().text_color(palette.tertiary()).child(format!("+{}", all.len() - 3)));
    }
    line
}

/// Lines added and deleted, five blocks split between them, and how many files.
fn changes(palette: &Palette, pr: &PullRequest) -> AnyElement {
    use crate::tip::Tipped;
    use baboon_core::github::changes;
    let (Some(added), Some(deleted)) = (pr.additions, pr.deletions) else {
        return div()
            .flex_none()
            .w(pt(columns_now().changes))
            .text_size(pt(11.0))
            .text_color(palette.tertiary())
            .child("—")
            .into_any_element();
    };
    let (green, red) = changes::blocks(added, deleted);
    let mut blocks = div().flex().gap(pt(1.5));
    for index in 0..5 {
        let tint = if index < green {
            palette.green()
        } else if index < green + red {
            palette.red()
        } else {
            palette.primary(0.18)
        };
        blocks = blocks.child(div().size(pt(7.0)).rounded(pt(1.5)).bg(tint));
    }
    div()
        .id(SharedString::from(format!("pr-changes-{}", pr.url)))
        .flex()
        .flex_col()
        .flex_none()
        .gap(pt(3.0))
        .w(pt(columns_now().changes))
        .text_size(pt(11.5))
        .tabular()
        .child(
            div()
                .flex()
                .gap(pt(6.0))
                .font_weight(FontWeight::MEDIUM)
                .whitespace_nowrap()
                .child(div().text_color(palette.green()).child(format!("+{}", changes::short(added))))
                .child(div().text_color(palette.red()).child(format!("−{}", changes::short(deleted)))),
        )
        .child(div().flex().items_center().gap(pt(6.0)).child(blocks).children(pr.changed_files.map(|files| {
            div().text_size(pt(10.5)).text_color(palette.tertiary()).child(format!("{files} file{}", if files == 1 { "" } else { "s" }))
        })))
        .tip(palette, changes::help(added, deleted, pr.changed_files))
        .into_any_element()
}

/// CI in one shape: the tick or the cross, passed of total, conflicts and comments.
fn checks(palette: &Palette, pr: &PullRequest) -> Div {
    let mut line = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(6.0))
        .w(pt(columns_now().checks))
        .overflow_hidden()
        .text_size(pt(11.5))
        .text_color(palette.secondary());
    match &pr.checks {
        Some(summary) if summary.total > 0 => {
            let (glyph, tint) = if summary.failed > 0 {
                ("x", palette.red())
            } else if summary.pending > 0 {
                ("clock", palette.orange())
            } else {
                ("check", palette.green())
            };
            line = line.child(icon(glyph).size(pt(11.0)).text_color(tint)).child(format!("{}/{}", summary.passed, summary.total));
        }
        // Only the roll-up is known: the word for it.
        Some(summary) if summary.rollup.is_some() => {
            let (glyph, tint, word) = match summary.rollup.as_deref() {
                Some("SUCCESS") => ("check", palette.green(), "passing"),
                Some("FAILURE" | "ERROR") => ("x", palette.red(), "failing"),
                _ => ("clock", palette.orange(), "running"),
            };
            line = line.child(icon(glyph).size(pt(11.0)).text_color(tint)).child(word);
        }
        _ => line = line.child(div().text_color(palette.tertiary()).child("no checks")),
    }
    if pr.mergeable.as_deref() == Some("CONFLICTING") {
        line = line.child(div().text_color(palette.red()).child("conflicts"));
    }
    if pr.comments > 0 {
        line = line.child(
            div()
                .flex()
                .items_center()
                .gap(pt(2.0))
                .child(icon("bubble").size(pt(10.0)).text_color(palette.tertiary()))
                .child(pr.comments.to_string()),
        );
    }
    line
}

fn row(shell: &Shell, row: &PullRow, all_projects: bool, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let entry = &row.entry;
    let pr = &entry.pr;
    let (phrase, tint) = headline(palette, pr);
    let asks = entry.review_status().is_ask() || entry.review_status().tag().is_none();
    let status = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(pt(2.0))
        .w(pt(columns_now().status))
        .overflow_hidden()
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(6.0))
                .child(div().flex_none().size(pt(7.0)).rounded_full().bg(tint))
                .child(div().truncate().text_size(pt(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(tint).child(phrase))
                .when(pr.is_draft && phrase != "Draft", |this| {
                    this.child(div().text_size(pt(10.5)).text_color(palette.secondary()).child("draft"))
                }),
        )
        .children(row.tag.clone().filter(|_| pr.state == PullRequestState::Open).map(|tag| {
            div()
                .flex()
                .items_center()
                .gap(pt(5.0))
                .pl(pt(13.0))
                .when(row.unseen, |this| this.child(div().flex_none().size(pt(7.0)).rounded_full().bg(palette.accent)))
                .child(
                    div()
                        .truncate()
                        .text_size(pt(11.0))
                        .when(asks, |this| this.font_weight(FontWeight::SEMIBOLD).text_color(palette.accent))
                        .when(!asks, |this| this.text_color(palette.secondary()))
                        .child(tag),
                )
        }));
    let people = match entry.people.as_ref().filter(|people| !people.author.is_empty()) {
        Some(people) => div()
            .flex()
            .flex_col()
            .gap(pt(2.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(pt(5.0))
                    .children(face(shell, &people.author, baboon_core::avatars::REGULAR_POINTS as f32))
                    .child(div().truncate().text_size(pt(12.5)).font_weight(FontWeight::MEDIUM).child(people.author.clone())),
            )
            .child(reviewers(shell, people)),
        None => div().text_color(palette.tertiary()).child("—"),
    }
    .flex_none()
    .w(pt(columns_now().people))
    .overflow_hidden();
    let branch = entry.branch();
    let title = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(pt(2.0))
        .child(div().truncate().text_size(pt(13.0)).child(entry.display_title()))
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(4.0))
                .text_size(pt(11.0))
                .text_color(palette.secondary())
                .when(!branch.is_empty(), |this| {
                    this.child(icon("branch").size(pt(10.0)).text_color(palette.secondary()))
                        .child(div().truncate().font_family("Menlo").child(branch.clone()))
                })
                .when(branch.is_empty(), |this| this.child(" ")),
        );
    let ticket = match entry.issues.first() {
        Some(issue) => div()
            .flex()
            .gap(pt(4.0))
            .child(
                div()
                    .truncate()
                    .text_size(pt(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.accent)
                    .child(issue.identifier.clone()),
            )
            .when(entry.issues.len() > 1, |this| {
                this.child(div().text_size(pt(10.5)).text_color(palette.secondary()).child(format!("+{}", entry.issues.len() - 1)))
            }),
        None => div().text_color(palette.tertiary()).child("—"),
    }
    .flex_none()
    .w(pt(columns_now().ticket))
    .overflow_hidden();
    let project = entry.project.as_ref().filter(|_| all_projects).map(|project| format!("{} / ", project.name));
    let place: AnyElement = if let Some(pod) = &entry.pod {
        let (project_id, slug) = (pod.project_id, pod.slug.clone());
        div()
            .id(SharedString::from(format!("pull-pod-{}", entry.id())))
            .flex()
            .items_center()
            .gap(pt(4.0))
            .text_size(pt(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(palette.accent)
            .cursor_pointer()
            .child(icon("grid").size(pt(10.0)).text_color(palette.accent))
            .child(div().truncate().child(pod.name().to_string()))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.run(Act::OpenPod { project: project_id, slug: slug.clone() }, window, cx)
            }))
            .into_any_element()
    } else if let Some(worktree) = &entry.worktree {
        let path = worktree.path.clone();
        div()
            .id(SharedString::from(format!("pull-worktree-{}", entry.id())))
            .truncate()
            .text_size(pt(11.0))
            .text_color(palette.secondary())
            .cursor_pointer()
            .child(worktree.folder_name())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.run(Act::OpenAround { path: path.clone() }, window, cx)
            }))
            .into_any_element()
    } else {
        div().text_size(pt(11.0)).text_color(palette.tertiary()).child("no pod").into_any_element()
    };
    let place = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(pt(2.0))
        .w(pt(columns_now().place))
        .overflow_hidden()
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(4.0))
                .text_size(pt(12.5))
                .children(project.map(|project| div().flex_none().text_color(palette.secondary()).child(project)))
                .child(icon("box").size(pt(10.0)).text_color(palette.secondary()))
                .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(entry.repo_name.clone())),
        )
        .child(div().flex().items_center().gap(pt(5.0)).min_w_0().child(place).children(agent_pulse(shell, entry)));
    let updated = pr
        .updated_at
        .as_deref()
        .and_then(baboon_core::time::parse_iso)
        .map(|at| crate::graph::ago(shell.pulls.now() as i64, at as i64))
        .unwrap_or_default();
    let (url, id) = (pr.url.clone(), entry.id());
    // A review is of something still open; what is merged or closed has only its menu.
    let (review, reviewable) = (entry.id(), pr.state == baboon_core::github::PullRequestState::Open);
    div()
        .id(SharedString::from(format!("pull-{}", entry.id())))
        .flex()
        .items_center()
        .gap(pt(12.0))
        .w_full()
        .h(pt(46.0))
        .px(pt(12.0))
        .rounded(pt(7.0))
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.05)))
        .child(status)
        .child(people)
        .child(
            div()
                .flex_none()
                .w(pt(columns_now().number))
                .text_right()
                .text_size(pt(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .tabular()
                // One line: a four-digit number at a narrow width
                // wrapped its last digit under the rest.
                .truncate()
                .child(format!("#{}", pr.number)),
        )
        .child(title)
        .child(ticket)
        .child(place)
        .child(checks(palette, pr))
        .child(changes(palette, pr))
        .child(
            div()
                .flex_none()
                .w(pt(columns_now().updated))
                .text_right()
                .text_size(pt(11.0))
                .tabular()
                .text_color(palette.tertiary())
                .child(updated),
        )
        .child(div().flex().flex_none().justify_end().w(pt(REVIEW)).children(reviewable.then(|| {
            crate::controls::pill_button(palette, format!("review-{review}"), None, "Review", false).on_click(cx.listener(
                move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.run(Act::Review(crate::reviews::ReviewAct::Open(review.clone())), window, cx)
                },
            ))
        })))
        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::OpenUrl(url.clone()), window, cx)))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, window, cx| this.run(Act::Pulls(PullsAct::Menu(id.clone())), window, cx)),
        )
        .into_any_element()
}

fn columns(palette: &Palette) -> Div {
    let head = |title: &'static str, width: f32| div().flex_none().w(pt(width)).overflow_hidden().whitespace_nowrap().child(title);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(12.0))
        .w_full()
        .h(pt(26.0))
        .px(pt(32.0))
        .text_size(pt(10.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.tertiary())
        .child(head("STATUS", columns_now().status))
        .child(head("AUTHOR · REVIEWERS", columns_now().people))
        .child(head("", columns_now().number))
        .child(div().flex_1().child("PULL REQUEST"))
        .child(head("TICKET", columns_now().ticket))
        .child(head("REPOSITORY · POD", columns_now().place))
        .child(head("CHECKS", columns_now().checks))
        .child(head("CHANGES", columns_now().changes))
        .child(head("", columns_now().updated))
        .child(head("", REVIEW))
}

fn people_menu(palette: &Palette, title: &str, chosen: Option<&str>, reviewers: bool, cx: &mut Context<Shell>) -> AnyElement {
    div()
        .id(SharedString::from(format!("pulls-filter-{title}")))
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(5.0))
        .h(pt(24.0))
        .px(pt(9.0))
        .rounded_full()
        .border_1()
        .border_color(if chosen.is_some() { palette.accent.opacity(0.6) } else { palette.primary(0.12) })
        .text_size(pt(12.0))
        .text_color(if chosen.is_some() { palette.accent } else { palette.secondary() })
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.06)))
        .child(match chosen {
            Some(name) => format!("{title}: {name}"),
            None => title.to_string(),
        })
        .child(icon("chevron-down").size(pt(10.0)).text_color(palette.secondary()))
        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Pulls(PullsAct::Pick { reviewers }), window, cx)))
        .into_any_element()
}

fn filter_bar(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.pulls;
    let board = &view.board;
    let mut modes = segmented_well(palette);
    for mode in Mode::ALL {
        let title =
            if mode == Mode::Review && board.asks > 0 { format!("{} · {}", mode.title(), board.asks) } else { mode.title().to_string() };
        let one = Segment {
            id: SharedString::from(format!("pulls-mode-{}", mode.raw())),
            title: title.into(),
            icon: None,
            selected: board.mode == mode,
        };
        modes = modes.child(
            segment(palette, &one, false, 22.0)
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Pulls(PullsAct::Mode(mode)), window, cx))),
        );
    }
    let problem =
        board.queue_error.as_ref().map(|error| format!("Authors, reviewers and review requests could not be read: {error}")).or_else(
            || {
                (!board.unread.is_empty()).then(|| {
                    format!(
                        "{} repositor{} could not be read; their rows are from the last read",
                        board.unread.len(),
                        if board.unread.len() == 1 { "y" } else { "ies" }
                    )
                })
            },
        );
    let mut bar = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(10.0))
        .w_full()
        .h(pt(38.0))
        .px(pt(20.0))
        .child(modes)
        .child(people_menu(palette, "Author", view.author.as_deref(), false, cx))
        .child(people_menu(palette, "Reviewer", view.reviewer.as_deref(), true, cx))
        .child(div().flex_1());
    if let Some(problem) = problem {
        bar = bar.child(
            div()
                .flex()
                .items_center()
                .gap(pt(5.0))
                .max_w(pt(420.0))
                .text_size(pt(11.5))
                .text_color(palette.orange())
                .child(icon("warning").size(pt(12.0)).text_color(palette.orange()))
                .child(div().truncate().child(problem)),
        );
    }
    bar = bar.child(
        crate::controls::pill_button(palette, "pulls-watch", Some("bell"), "Watch", false)
            .h(pt(24.0))
            .text_size(pt(12.0))
            .tip(
                palette,
                "Whose review requests notify you and count on the Git Ops tab:\nyou, other people, teams, pull requests with no reviewer",
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.run(Act::Settings(crate::settings::SettingsAct::Show(baboon_core::settings_catalog::Tab::Reviews)), window, cx)
            })),
    );
    bar = bar.child(
        crate::controls::pill_button(palette, "pulls-review-skills", Some("sparkles"), "Review Skills…", false)
            .h(pt(24.0))
            .text_size(pt(12.0))
            .tip(palette, "Choose what the Review button can start")
            .on_click(cx.listener(|this, _, window, cx| this.run(Act::Skills(crate::review_skills::SkillsAct::Open), window, cx))),
    );
    if board.unseen > 0 {
        bar = bar.child(
            div()
                .id("pulls-mark-seen")
                .text_size(pt(12.5))
                .text_color(palette.accent)
                .cursor_pointer()
                .child(format!("Mark {} Seen", board.unseen))
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::Pulls(PullsAct::MarkSeen), window, cx))),
        );
    }
    bar
}

/// One item of the board's list: a band's head, or a pull request's row.
fn board_item(shell: &Shell, index: usize, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let view = &shell.pulls;
    let Some((band, row_index)) = view.listed.flat.get(index).copied() else { return div().into_any_element() };
    let Some((group, rows)) = view.board.bands.get(band) else { return div().into_any_element() };
    let last = index + 1 == view.listed.flat.len();
    let item: AnyElement = match row_index {
        None => {
            let tint = match group {
                Group::Open | Group::AskedOfYou => palette.green(),
                Group::Merged => palette.purple(),
                Group::Closed => palette.red(),
                Group::Watched | Group::NewCommits => palette.orange(),
                Group::Draft | Group::ReviewedByYou => palette.secondary(),
            };
            div()
                .flex()
                .items_center()
                .gap(pt(7.0))
                .pt(pt(14.0))
                .pb(pt(4.0))
                .px(pt(12.0))
                .child(div().size(pt(7.0)).rounded_full().bg(tint))
                .child(div().text_size(pt(12.5)).font_weight(FontWeight::SEMIBOLD).child(group.title()))
                .child(div().text_size(pt(11.0)).tabular().text_color(palette.tertiary()).child(rows.len().to_string()))
                .into_any_element()
        }
        Some(at) => match rows.get(at) {
            Some(each) => row(shell, each, view.all, cx),
            None => div().into_any_element(),
        },
    };
    div().w_full().px(pt(20.0)).when(last, |this| this.pb(pt(16.0))).child(item).into_any_element()
}

pub fn page(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.pulls;
    // Before the page has been drawn once there is no width: the columns have theirs.
    let width = Some(view.width.get()).filter(|width| *width > 0.0).unwrap_or(2200.0);
    COLUMNS.with(|slot| slot.set(Columns::fit(width)));
    let board = &view.board;
    let freshness = if view.loading {
        "Reading…".to_string()
    } else {
        view.read_at
            .map(|at| match crate::graph::ago(view.now() as i64, at as i64).as_str() {
                "now" => "updated just now".to_string(),
                other => format!("updated {other} ago"),
            })
            .unwrap_or_default()
    };
    let head = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(10.0))
        .w_full()
        .h(pt(52.0))
        .px(pt(20.0))
        .border_b_1()
        .border_color(palette.primary(0.08))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .child(div().text_size(pt(15.0)).font_weight(FontWeight::SEMIBOLD).child("Pull Requests"))
                .child(div().text_size(pt(11.0)).text_color(palette.secondary()).child(if view.all {
                    "Every project".to_string()
                } else {
                    // The project picked in the sidebar, by name; else the selected one.
                    view.project
                        .or(shell.snapshot.selected_project)
                        .and_then(|id| shell.snapshot.project(id))
                        .map_or_else(|| "This project".to_string(), |project| project.name.clone())
                })),
        )
        .child(div().text_size(pt(11.0)).text_color(palette.tertiary()).child(freshness));
    let mut body = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .h_full()
        .child(head)
        .child(filter_bar(shell, cx))
        .child(crate::controls::divider(palette));
    if board.bands.is_empty() {
        let (title, message) = match (&board.error, view.loading, board.mode) {
            (Some(error), _, _) => ("Could not read GitHub".to_string(), error.clone()),
            (None, true, _) => ("Reading pull requests…".to_string(), String::new()),
            (None, false, Mode::Review) => (
                "Nothing asks for your review".to_string(),
                "Pull requests that request you, or the people and teams you watch, are listed here.".to_string(),
            ),
            (None, false, _) => ("No pull requests".to_string(), "None of the branches checked out here has a pull request.".to_string()),
        };
        return body.child(empty_state(palette, if board.error.is_some() { "warning" } else { "pull-request" }, &title, &message, None));
    }
    if let Some(error) = &board.error {
        body = body.child(
            div().px(pt(20.0)).py(pt(6.0)).text_size(pt(12.0)).text_color(palette.orange()).child(format!("Could not refresh: {error}")),
        );
    }
    // Only the items on screen are built: each is asked for by its place in the flat list.
    let list = gpui::list(view.listed.list.clone(), cx.processor(|shell: &mut Shell, index: usize, _, cx| board_item(shell, index, cx)))
        .size_full();
    // How wide the page is, read as it is painted: the next frame's columns are fitted to it,
    // and a frame is asked for only when the width has changed.
    let measured = view.width.clone();
    let entity = cx.entity().downgrade();
    let ruler = gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            let width = bounds.size.width / (window.rem_size() / gpui::px(16.0)) / gpui::px(1.0);
            if (measured.get() - width).abs() >= 1.0 {
                measured.set(width);
                let entity = entity.clone();
                window.defer(cx, move |_, cx| {
                    let _ = entity.update(cx, |_, cx| cx.notify());
                });
            }
        },
    )
    .w_full()
    .h_0();
    body.child(ruler).child(columns(palette)).child(div().id("pulls-scroll").flex_1().min_h_0().w_full().child(list))
}

/// What the agents in the pod behind a pull request are doing, in the mark the rest of the app
/// uses: the accent breathing while one has finished and not been opened, green while one
/// works, orange while one waits, nothing when nothing runs there. One fact, one mark,
/// wherever a pod is named: the same rule as the pod's tab.
fn agent_pulse(shell: &Shell, entry: &baboon_core::board::Entry) -> Option<AnyElement> {
    let paths: Vec<&String> = match (&entry.pod, &entry.worktree) {
        (Some(pod), _) => pod.members.iter().map(|member| &member.worktree.path).collect(),
        (None, Some(worktree)) => vec![&worktree.path],
        (None, None) => return None,
    };
    let palette = &shell.palette;
    if !shell.snapshot.attention.is_empty() && shell.wants_attention(paths.iter().copied()) {
        return Some(
            div()
                .id(SharedString::from(format!("pull-pulse-{}", entry.id())))
                .child(crate::motion::mark(shell))
                .tip(palette, "An agent in this pod finished and has not been opened yet")
                .into_any_element(),
        );
    }
    let (working, waiting) = paths
        .iter()
        .filter_map(|path| shell.snapshot.live.get(*path))
        .fold((0, 0), |(working, waiting), live| (working + live.working_agents, waiting + live.waiting_agents));
    if working + waiting == 0 {
        return None;
    }
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    let (tint, help) = if working > 0 {
        (palette.green(), format!("{working} agent{} at work in this pod", plural(working)))
    } else {
        (palette.orange(), format!("{waiting} agent{} here waiting for you", plural(waiting)))
    };
    Some(
        div()
            .id(SharedString::from(format!("pull-pulse-{}", entry.id())))
            .flex_none()
            .size(pt(6.0))
            .rounded_full()
            .bg(tint)
            .tip(palette, help)
            .into_any_element(),
    )
}

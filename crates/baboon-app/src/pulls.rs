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
use baboon_core::github::table::ACTIONS;
use baboon_core::github::{PullRequest, PullRequestState};
use baboon_core::review_settings::Mode;
use baboon_core::reviews::{People, ReviewStatus};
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

/// A band's colour and glyph: the colour a pull request in that state has everywhere else, and
/// one of its own for each way a review can be waited on.
fn band_look(palette: &Palette, group: Group) -> (Hsla, &'static str) {
    match group {
        Group::Open => (palette.blue(), "pull-request"),
        Group::Draft => (palette.secondary(), "pencil"),
        Group::Merged => (palette.purple(), "merge"),
        Group::Closed => (palette.secondary(), "x-circle"),
        Group::AskedOfYou => (palette.orange(), "person"),
        Group::Watched => (palette.teal(), "bell"),
        Group::NewCommits => (palette.blue(), "refresh"),
        Group::ReviewedByYou => (palette.secondary(), "check-circle"),
    }
}

/// How a row's Review button is shown: always, or only under the pointer; and filled, when the
/// pull request is asking for the user's review.
fn review_button_look(status: ReviewStatus) -> (bool, bool) {
    (status != ReviewStatus::None, status.is_ask())
}

/// What the page's head says under its title: whose pull requests, how many are open, how many
/// of those wait for a change, and how many ask for the user's review.
fn board_summary(scope: &str, open: usize, changing: usize, asks: usize) -> String {
    let mut parts = vec![scope.to_string(), format!("{open} open")];
    if changing > 0 {
        parts.push(format!("{changing} needing a change"));
    }
    match asks {
        0 => {}
        1 => parts.push("1 asks for your review".into()),
        _ => parts.push(format!("{asks} ask for your review")),
    }
    parts.join(" · ")
}

/// The author has something to do: a reviewer asked for changes, or a check failed.
fn needs_a_change(pr: &PullRequest) -> bool {
    pr.review_decision.as_deref() == Some("CHANGES_REQUESTED")
        || pr.checks.as_ref().is_some_and(|checks| checks.failed > 0 || matches!(checks.rollup.as_deref(), Some("FAILURE" | "ERROR")))
}

/// Where a row sits in its band's card, whose corners are round only at its ends.
#[derive(Clone, Copy)]
struct Place {
    first: bool,
    last: bool,
}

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
                .child(icon(glyph).size(pt(11.0)).text_color(tint))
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
/// Whether the word for how the checks stand fits a cell this wide, beside the marks it shares it with.
fn worded(width: f32, conflicting: bool, comments: u64) -> bool {
    let marks = if conflicting { 16.0 } else { 0.0 } + if comments > 0 { 36.0 } else { 0.0 };
    width >= 60.0 + marks
}

fn checks(palette: &Palette, pr: &PullRequest) -> Div {
    let mut line = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(5.0))
        .w(pt(columns_now().checks))
        .overflow_hidden()
        .text_size(pt(11.5))
        .text_color(palette.secondary());
    match &pr.checks {
        Some(summary) if summary.total > 0 => {
            let (glyph, tint) = if summary.failed > 0 {
                ("x-circle", palette.red())
            } else if summary.pending > 0 {
                ("clock", palette.orange())
            } else {
                ("check-circle", palette.green())
            };
            line = line.child(icon(glyph).size(pt(13.0)).text_color(tint)).child(format!("{}/{}", summary.passed, summary.total));
        }
        // Only the roll-up is known: the word for it.
        Some(summary) if summary.rollup.is_some() => {
            let (glyph, tint, word) = match summary.rollup.as_deref() {
                Some("SUCCESS") => ("check-circle", palette.green(), "passing"),
                Some("FAILURE" | "ERROR") => ("x-circle", palette.red(), "failing"),
                _ => ("clock", palette.orange(), "running"),
            };
            // Squeezed, the mark says it alone: the word would push the comments out of the cell.
            let room = worded(columns_now().checks, pr.mergeable.as_deref() == Some("CONFLICTING"), pr.comments);
            line = line.child(icon(glyph).size(pt(13.0)).text_color(tint)).when(room, |this| this.child(word));
        }
        _ => line = line.child(div().text_color(palette.tertiary()).child("—")),
    }
    if pr.mergeable.as_deref() == Some("CONFLICTING") {
        line = line.child(
            div()
                .id(SharedString::from(format!("pr-conflicts-{}", pr.url)))
                .flex_none()
                .child(icon("warning").size(pt(13.0)).text_color(palette.orange()))
                .tip(palette, "The branch conflicts with its base"),
        );
    }
    if pr.comments > 0 {
        line = line.child(
            div()
                .flex()
                .items_center()
                .gap(pt(2.0))
                .child(icon("bubble").size(pt(12.0)).text_color(palette.tertiary()))
                .child(pr.comments.to_string()),
        );
    }
    line
}

fn row(shell: &Shell, row: &PullRow, all_projects: bool, place_in: Place, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let entry = &row.entry;
    let pr = &entry.pr;
    let (phrase, tint) = (pr.headline(), crate::badges::pull_tint(palette, pr));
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
                .when(pr.shows_draft_tag(), |this| this.child(div().text_size(pt(10.5)).text_color(palette.secondary()).child("draft"))),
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
                    this.child(icon("branch").size(pt(12.0)).text_color(palette.secondary()))
                        .child(div().truncate().font_family(crate::terminal::FONT).child(branch.clone()))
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
                    .text_color(crate::pods::issue_tint(palette, issue))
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
            .child(icon("grid").size(pt(12.0)).text_color(palette.accent))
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
                .child(icon("box").size(pt(12.0)).text_color(palette.secondary()))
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
    let group = SharedString::from(format!("pull-row-{}", entry.id()));
    let Place { first, last } = place_in;
    let ends = move |layer: Div| layer.when(first, |this| this.rounded_t(pt(8.0))).when(last, |this| this.rounded_b(pt(8.0)));
    let fill = || ends(div().absolute().top_0().left_0().size_full());
    // One with a pod here is the work to pick up: a deeper wash of its state and a wider edge.
    let (wash, edge, bar) = if entry.pod.is_some() { (0.17, 0.95, 5.0) } else { (0.075, 0.8, 3.0) };
    ends(div())
        .id(SharedString::from(format!("pull-{}", entry.id())))
        .group(group.clone())
        .relative()
        .flex()
        .items_center()
        .gap(pt(12.0))
        .w_full()
        .h(pt(50.0))
        .px(pt(12.0))
        .cursor_pointer()
        .bg(palette.surface.opacity(if palette.glass { 0.38 } else { 0.55 }))
        .child(fill().bg(tint.opacity(wash)).border_l(pt(bar)).border_color(tint.opacity(edge)))
        .child(
            fill()
                .when(row.unseen, |this| this.bg(palette.accent.opacity(0.05)))
                .group_hover(group.clone(), |style| style.bg(palette.primary(0.05))),
        )
        .when(!first, |this| this.child(div().absolute().top_0().left_0().w_full().h(gpui::px(0.5)).bg(palette.primary(0.08))))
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
                .relative()
                .flex_none()
                .w(pt(columns_now().updated))
                .text_right()
                .text_size(pt(11.0))
                .tabular()
                .text_color(palette.tertiary())
                .child(div().group_hover(group.clone(), |style| style.opacity(0.0)).child(updated))
                .child(links(palette, entry, &group, cx)),
        )
        .child(review_button(palette, entry, &group, cx))
        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::OpenUrl(url.clone()), window, cx)))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, window, cx| this.run(Act::Pulls(PullsAct::Menu(id.clone())), window, cx)),
        )
        .into_any_element()
}

fn shown_on_hover(element: gpui::Stateful<Div>, group: &SharedString) -> gpui::Stateful<Div> {
    element.opacity(0.0).group_hover(group.clone(), |style| style.opacity(1.0))
}

/// Review, in a column kept for it whether or not the pointer is here, so nothing in the row
/// moves. It stays in view on a pull request that has something to do with the user, and is
/// its glyph alone when the table has no room for the word.
fn review_button(palette: &Palette, entry: &baboon_core::board::Entry, group: &SharedString, cx: &mut Context<Shell>) -> Div {
    let (pr, width) = (&entry.pr, columns_now().actions);
    let mut line = div().flex().flex_none().items_center().justify_end().w(pt(width));
    // A review is of something still open; what is merged or closed has nothing here.
    if pr.state == PullRequestState::Open {
        let (stays, filled) = review_button_look(entry.review_status());
        let (ink, ground) = if filled { (palette.on_accent(), palette.accent) } else { (palette.accent, palette.accent.opacity(0.12)) };
        let (hovered, id) = (if filled { palette.accent.opacity(0.85) } else { palette.accent.opacity(0.24) }, entry.id());
        let button = div()
            .id(SharedString::from(format!("review-{id}")))
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(4.0))
            .px(pt(if width < ACTIONS { 7.0 } else { 8.0 }))
            .h(pt(24.0))
            .rounded_full()
            .bg(ground)
            .text_size(pt(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(ink)
            .cursor_pointer()
            .hover(move |style| style.bg(hovered))
            .child(icon("sparkle-search").size(pt(12.0)).text_color(ink))
            .when(width >= ACTIONS, |this| this.child("Review"))
            .tip(
                palette,
                format!(
                    "Set up a review of #{}: its pod, an agent and a skill.\nRight-click the row for the skills straight away.",
                    pr.number
                ),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.run(Act::Review(crate::reviews::ReviewAct::Open(id.clone())), window, cx)
            }));
        line = line.child(if stays { button } else { shown_on_hover(button, group) });
    }
    line
}

/// Copy the link, open it: they stand where the time does, while the pointer is on the row.
fn links(palette: &Palette, entry: &baboon_core::board::Entry, group: &SharedString, cx: &mut Context<Shell>) -> Div {
    let pr = &entry.pr;
    let (copied, opened) = (pr.url.clone(), pr.url.clone());
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .right_0()
        .flex()
        .items_center()
        .child(shown_on_hover(
            crate::controls::icon_button(palette, format!("pull-link-{}", entry.id()), "link", 13.0)
                .tip(palette, "Copy the pull request's link")
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.run(Act::CopyText(copied.clone()), window, cx)
                })),
            group,
        ))
        .child(shown_on_hover(
            crate::controls::icon_button(palette, format!("pull-open-{}", entry.id()), "globe", 13.0)
                .tip(palette, "Open on GitHub")
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.run(Act::OpenUrl(opened.clone()), window, cx)
                })),
            group,
        ))
}

/// The names of the columns, under every band's head: a long list keeps them near.
fn columns(palette: &Palette) -> Div {
    let head = |title: &'static str, width: f32| div().flex_none().w(pt(width)).overflow_hidden().whitespace_nowrap().child(title);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(12.0))
        .w_full()
        .h(pt(24.0))
        .px(pt(12.0))
        .text_size(pt(9.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.tertiary())
        .child(head("STATUS", columns_now().status))
        .child(head("AUTHOR · REVIEWERS", columns_now().people))
        .child(head("PR", columns_now().number).text_right())
        .child(div().flex_1().min_w_0().truncate().child("PULL REQUEST"))
        .child(head("TICKET", columns_now().ticket))
        .child(head("REPOSITORY · POD", columns_now().place))
        .child(head("CHECKS", columns_now().checks))
        .child(head("CHANGES", columns_now().changes))
        .child(head("UPDATED", columns_now().updated).text_right())
        .child(head("", columns_now().actions))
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

/// How many pull requests ask for the user's review: filled while one has not been looked at.
pub(crate) fn ask_count(palette: &Palette, asks: usize, unseen: bool) -> Div {
    div()
        .flex_none()
        .px(pt(6.0))
        .py(pt(1.0))
        .rounded_full()
        .bg(if unseen { palette.accent } else { palette.primary(0.1) })
        .text_size(pt(10.5))
        .font_weight(FontWeight::BOLD)
        .tabular()
        .text_color(if unseen { palette.on_accent() } else { palette.secondary() })
        .child(asks.to_string())
}

fn filter_bar(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.pulls;
    let board = &view.board;
    let mut modes = segmented_well(palette);
    for mode in Mode::ALL {
        let one = Segment {
            id: SharedString::from(format!("pulls-mode-{}", mode.raw())),
            title: mode.title().into(),
            icon: None,
            selected: board.mode == mode,
        };
        modes = modes.child(
            segment(palette, &one, false, 22.0)
                .children((mode == Mode::Review && board.asks > 0).then(|| ask_count(palette, board.asks, board.unseen > 0)))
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
            let (tint, glyph) = band_look(palette, *group);
            div()
                .flex()
                .flex_col()
                .pt(pt(if band == 0 { 14.0 } else { 20.0 }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(pt(8.0))
                        .w_full()
                        .h(pt(28.0))
                        .px(pt(12.0))
                        .rounded(pt(6.0))
                        .bg(tint.opacity(0.1))
                        .text_size(pt(11.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(tint)
                        .child(icon(glyph).size(pt(12.0)).text_color(tint))
                        .child(group.title().to_uppercase())
                        .child(div().px(pt(6.0)).py(pt(1.0)).rounded_full().bg(tint.opacity(0.18)).tabular().child(rows.len().to_string())),
                )
                .child(columns(palette))
                .into_any_element()
        }
        Some(at) => match rows.get(at) {
            Some(each) => row(shell, each, view.all, Place { first: at == 0, last: at + 1 == rows.len() }, cx),
            None => div().into_any_element(),
        },
    };
    div().w_full().px(pt(20.0)).when(last, |this| this.pb(pt(24.0))).child(item).into_any_element()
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
    let scope = if view.all {
        "Every project".to_string()
    } else {
        // The project picked in the sidebar, by name; else the selected one.
        view.project
            .or(shell.snapshot.selected_project)
            .and_then(|id| shell.snapshot.project(id))
            .map_or_else(|| "This project".to_string(), |project| project.name.clone())
    };
    let open = || view.rows().map(|row| &row.entry.pr).filter(|pr| pr.state == PullRequestState::Open && !pr.is_draft);
    let summary = board_summary(&scope, open().count(), open().filter(|pr| needs_a_change(pr)).count(), board.asks);
    let head = crate::controls::page_head(palette)
        .px(pt(20.0))
        .child(icon("pull-request").flex_none().size(pt(15.0)).text_color(palette.accent))
        .child(crate::controls::head_titles(palette, "Pull Requests", Some(summary.into())).flex_1())
        .child(div().flex_none().text_size(pt(11.0)).text_color(palette.tertiary()).child(freshness))
        .child(
            crate::controls::icon_button(palette, "pulls-refresh", "refresh", 14.0)
                .tip(palette, "Ask GitHub again for every branch and pull request in scope")
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::Pulls(PullsAct::Refresh), window, cx))),
        );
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
            (None, false, _) if view.author.is_some() || view.reviewer.is_some() => {
                ("Nothing matches the filters".to_string(), "Clear the author or reviewer filter to see the rest.".to_string())
            }
            (None, false, Mode::Review) => (
                "Nothing asks for your review".to_string(),
                "Pull requests that request you, or the people and teams you watch, are listed here.".to_string(),
            ),
            (None, false, _) => ("No pull requests".to_string(), "None of the branches checked out here has a pull request.".to_string()),
        };
        let again = board.error.is_some().then(|| {
            crate::controls::pill_button(palette, "pulls-try-again", None, "Try Again", true)
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::Pulls(PullsAct::Refresh), window, cx)))
                .into_any_element()
        });
        return body.child(empty_state(palette, if board.error.is_some() { "warning" } else { "pull-request" }, &title, &message, again));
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
    body.child(ruler).child(div().id("pulls-scroll").flex_1().min_h_0().w_full().child(list))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_word_for_the_checks_gives_way_before_a_mark_beside_it_is_cut() {
        assert!(worded(84.0, false, 0), "alone it fits the narrowest cell");
        assert!(worded(100.0, false, 6) && !worded(84.0, false, 6));
        assert!(worded(118.0, true, 6) && !worded(100.0, true, 6));
    }

    #[test]
    fn a_band_wears_the_colour_its_pull_requests_have() {
        let palette = Palette::standard();
        let tint = |group| band_look(&palette, group).0;
        let mut pr = PullRequest {
            number: 7,
            title: "Fix".into(),
            url: "https://github.com/acme/api/pull/7".into(),
            state: PullRequestState::Open,
            is_draft: false,
            review_decision: None,
            mergeable: None,
            comments: 0,
            checks: None,
            base_ref_name: "main".into(),
            updated_at: None,
            head_ref_name: "fix".into(),
            additions: None,
            deletions: None,
            changed_files: None,
        };
        assert_eq!(tint(Group::Open), crate::badges::pull_tint(&palette, &pr));
        pr.state = PullRequestState::Merged;
        assert_eq!(tint(Group::Merged), crate::badges::pull_tint(&palette, &pr));
        pr.state = PullRequestState::Closed;
        assert_eq!(tint(Group::Closed), crate::badges::pull_tint(&palette, &pr));
        // Closed is over, not wrong; what is asked of you stands out from what is merely open.
        assert_ne!(tint(Group::Closed), palette.red());
        assert_ne!(tint(Group::AskedOfYou), tint(Group::Open));
        assert_ne!(tint(Group::Watched), tint(Group::AskedOfYou));
    }

    #[test]
    fn review_is_filled_when_asked_for_and_waits_for_the_pointer_when_it_is_nobodys_business() {
        assert_eq!(review_button_look(ReviewStatus::Requested), (true, true));
        assert_eq!(review_button_look(ReviewStatus::ReRequested), (true, true));
        assert_eq!(review_button_look(ReviewStatus::NewCommits), (true, false));
        assert_eq!(review_button_look(ReviewStatus::None), (false, false));
    }

    #[test]
    fn the_head_counts_what_is_open_what_waits_and_what_asks() {
        assert_eq!(board_summary("Demo", 0, 0, 0), "Demo · 0 open");
        assert_eq!(board_summary("Every project", 5, 2, 1), "Every project · 5 open · 2 needing a change · 1 asks for your review");
        assert!(board_summary("Demo", 1, 0, 3).ends_with("1 open · 3 ask for your review"));
    }
}

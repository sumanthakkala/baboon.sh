//! Updates in the window: Settings → Updates (what is installed, the last check, Check Now, the
//! release's notes and the Update button with an install's progress), the banner over the main
//! pages while a release waits, and the check made shortly after launch and every six hours.
//!
//! The engine does the asking and the installing (`baboon_core::update`); this is what is
//! known of it, copied off the engine whenever it may have changed. `auto` is true only in the
//! app itself: a test never checks by the clock.

use crate::controls::{icon_button, pill_button};
use crate::forms::{footer, form, labelled, line, section};
use crate::icons::icon;
use crate::shell::{Act, Shell};
use crate::theme::pt;
use crate::tip::Tipped;
use baboon_core::settings_catalog::Tab;
use baboon_core::update::{Phase, Updates};
use gpui::{div, prelude::*, AnyElement, Context, Div, FontWeight};
use std::time::Duration;

/// Shortly after launch, then this often while running.
pub const FIRST_CHECK: Duration = Duration::from_secs(5);
pub const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);

#[derive(Clone, Debug, PartialEq)]
pub enum UpdateAct {
    /// Asks GitHub for the latest release.
    Check,
    /// The menu's "Check for Updates…": the pane, and a check.
    Show,
    /// Downloads, verifies, replaces the app and relaunches.
    Install,
    /// Hides the banner until a different release.
    DismissBanner,
}

#[derive(Default)]
pub struct UpdatesView {
    /// What the engine knew when last asked. Its phase is shared with an install under way.
    pub known: Updates,
    /// A check is out.
    pub checking: bool,
    /// Checks by the clock. Only the app itself.
    pub auto: bool,
    watching: bool,
}

impl UpdatesView {
    /// The restart into an update was called off. The new version is in place already, so it is
    /// what opens next.
    pub fn stay(&mut self) {
        if self.known.phase() == Phase::Restarting {
            self.known.set(Phase::Idle);
            self.known.status = Some("Updated. The new version starts the next time you open Baboon.sh.".into());
        }
    }
}

impl Shell {
    /// An installed update restarts the app the way Quit ends it: unsaved files ask first, and
    /// what the engine still has to write is written.
    pub fn restart_into_update(&mut self, cx: &mut Context<Self>) {
        if self.updates.known.phase() == Phase::Restarting && self.quit_prompt.is_none() && !self.relaunches {
            self.quit_act(crate::app_menu::QuitAct::Relaunch, cx);
        }
    }

    pub fn update_act(&mut self, act: UpdateAct, window: &mut gpui::Window, cx: &mut Context<Self>) {
        match act {
            UpdateAct::Check => self.check_for_updates(cx),
            UpdateAct::Show => {
                self.run(Act::Settings(crate::settings::SettingsAct::Open(Some(Tab::Updates))), window, cx);
                self.check_for_updates(cx);
            }
            // The package manager owns the files here: the release's page has the new package.
            UpdateAct::Install if !baboon_core::platform::INSTALLS_UPDATES => {
                if let Some(url) = self.updates.known.available.as_ref().and_then(|release| release.html_url.clone()) {
                    self.run(Act::OpenUrl(url), window, cx);
                }
            }
            UpdateAct::Install => {
                if self.updates.known.phase().is_busy() {
                    return;
                }
                self.ask_then(
                    cx,
                    |api| (api.install_update(), api.updates().clone()),
                    |shell, (started, known), cx| {
                        shell.updates.known = known;
                        if let Err(problem) = started {
                            shell.updates.known.status = Some(problem);
                        }
                        shell.watch_update(cx);
                        cx.notify();
                    },
                );
            }
            UpdateAct::DismissBanner => {
                self.updates.known.banner_dismissed = true;
                self.ask(|api| api.dismiss_update_banner());
            }
        }
    }

    /// One check at a time; the answer is what the pane, the banner and the menu bar show.
    pub fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if self.updates.checking || self.updates.known.phase().is_busy() {
            return;
        }
        self.updates.checking = true;
        cx.notify();
        self.ask_then(
            cx,
            |api| {
                api.check_for_updates();
                api.updates().clone()
            },
            |shell, known, cx| {
                shell.updates.checking = false;
                shell.updates.known = known;
                cx.notify();
            },
        );
    }

    /// What the engine knows now: a check asked for over the socket shows here too.
    pub fn sync_updates(&mut self, cx: &mut Context<Self>) {
        self.ask_then(
            cx,
            |api| api.updates().clone(),
            |shell, known, cx| {
                if shell.updates.checking {
                    return;
                }
                shell.updates.known = known;
                cx.notify();
            },
        );
    }

    /// The check by the clock: shortly after launch, then every six hours, while the setting
    /// is on. Started once, from the app.
    pub fn start_update_checks(&mut self, cx: &mut Context<Self>) {
        if !self.updates.auto {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIRST_CHECK).await;
            loop {
                let told = this.update(cx, |shell: &mut Shell, cx| {
                    if shell.snapshot.prefs.check_updates {
                        shell.check_for_updates(cx);
                    }
                });
                if told.is_err() {
                    return;
                }
                cx.background_executor().timer(CHECK_EVERY).await;
            }
        })
        .detach();
    }

    /// Redraws while an install moves through its phases.
    fn watch_update(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.updates.watching, true) {
            return;
        }
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(150)).await;
            let busy = this.update(cx, |shell: &mut Shell, cx| {
                cx.notify();
                let busy = shell.updates.known.phase().is_busy();
                shell.restart_into_update(cx);
                if !busy {
                    shell.updates.watching = false;
                }
                busy
            });
            if !matches!(busy, Ok(true)) {
                return;
            }
        })
        .detach();
    }
}

/// "3 minutes", "2 hours", "5 days": how long ago, in words a sentence can end with "ago".
pub fn elapsed(now: f64, then: f64) -> String {
    let seconds = (now - then).max(0.0) as u64;
    let (count, unit) = match seconds {
        0..=59 => return "less than a minute".into(),
        60..=3_599 => (seconds / 60, "minute"),
        3_600..=86_399 => (seconds / 3_600, "hour"),
        _ => (seconds / 86_400, "day"),
    };
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

/// The first line of a release's notes that says something: headings lose their marks.
pub fn first_line(notes: &str) -> Option<String> {
    notes.lines().map(|line| line.trim().trim_start_matches('#').trim()).find(|line| !line.is_empty()).map(str::to_string)
}

/// Settings → Updates, above the pane's own switch.
pub fn view(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let updates = &shell.updates;
    let known = &updates.known;
    let phase = known.phase();
    let checking = updates.checking || phase == Phase::Checking;
    let now = baboon_core::time::now_seconds();
    let status = if checking { "Checking…".to_string() } else { known.status.clone().unwrap_or_else(|| "Not checked yet.".into()) };
    let busy = checking || phase.is_busy();
    let quiet = |text: String| div().min_w_0().truncate().text_color(palette.secondary()).child(text);
    let mut rows = vec![
        labelled("Installed").child(quiet(format!("Baboon.sh {}", baboon_ipc::VERSION))).into_any_element(),
        labelled("Status")
            .child(quiet(status).when(known.available.is_some() && !checking, |this| this.text_color(palette.text())))
            .child(pill_button(palette, "updates-check", None, "Check Now", false).when(busy, |this| this.opacity(0.45)).on_click(
                cx.listener(move |this, _, window, cx| {
                    if !busy {
                        this.run(Act::Update(UpdateAct::Check), window, cx)
                    }
                }),
            ))
            .into_any_element(),
    ];
    if let Some(last) = known.last_check {
        rows.push(labelled("Last checked").child(quiet(format!("{} ago", elapsed(now, last)))).into_any_element());
    }
    let repo = shell.updates_repo.clone();
    let pane = form().child(section(palette, Some("This copy"), rows).child(footer(
        palette,
        &if baboon_core::platform::INSTALLS_UPDATES {
            format!(
                "Releases come from github.com/{repo}; no GitHub account is needed. Updating downloads the release, checks it \
                 against its checksum and this copy\u{2019}s certificate, replaces the app and reopens it. Permissions carry over."
            )
        } else {
            format!(
                "Releases come from github.com/{repo}; no GitHub account is needed. To update, download the new package from \
                 the release and install it over this one, or run the install command again. Your data stays as it is."
            )
        },
    )));
    let Some(release) = &known.available else { return pane };

    // The release: its tag and age, its notes, and the button with an install's progress.
    let mut facts = div()
        .flex()
        .items_center()
        .gap(pt(8.0))
        .px(pt(14.0))
        .py(pt(9.0))
        .text_size(pt(11.5))
        .text_color(palette.secondary())
        .child(div().font_family(crate::terminal::FONT).child(release.tag.clone()));
    if let Some(published) = release.published_at {
        facts = facts.child(format!("published {} ago", elapsed(now, published)));
    }
    facts = facts.child(div().flex_1());
    if let Some(url) = release.html_url.clone() {
        facts = facts.child(
            div()
                .id("updates-on-github")
                .cursor_pointer()
                .text_color(palette.accent)
                .child("View on GitHub")
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::OpenUrl(url.clone()), window, cx))),
        );
    }
    let notes = if release.notes.trim().is_empty() { "_No release notes._".to_string() } else { release.notes.clone() };
    let within = crate::markdown::Page { key: "release-notes".into(), base: None, open: Some(Shell::link_opener(None, cx)) };
    let notes: Vec<AnyElement> = crate::markdown::blocks(&notes)
        .iter()
        .enumerate()
        .map(|(index, block)| crate::markdown::block_in(palette, block, &within, index))
        .collect();
    let progress: AnyElement = match &phase {
        Phase::Downloading(fraction) => div()
            .flex()
            .items_center()
            .gap(pt(8.0))
            .child(
                div()
                    .w(pt(160.0))
                    .h(pt(5.0))
                    .rounded_full()
                    .bg(palette.primary(0.1))
                    .child(div().h_full().rounded_full().bg(palette.accent).w(gpui::relative(fraction.clamp(0.0, 1.0) as f32))),
            )
            .child(div().text_color(palette.secondary()).child(format!("Downloading {}%", (fraction * 100.0) as u32)))
            .into_any_element(),
        Phase::Verifying => div().text_color(palette.secondary()).child("Verifying checksum…").into_any_element(),
        Phase::Installing => div().text_color(palette.secondary()).child("Installing…").into_any_element(),
        Phase::Restarting => div().text_color(palette.secondary()).child("Restarting…").into_any_element(),
        Phase::Failed(message) => div()
            .flex()
            .items_center()
            .gap(pt(6.0))
            .child(icon("warning").size(pt(12.0)).text_color(palette.orange()))
            .child(div().text_color(palette.red()).child(message.clone()))
            .into_any_element(),
        Phase::Idle | Phase::Checking => div()
            .text_size(pt(11.5))
            .text_color(palette.secondary())
            .child(if baboon_core::platform::INSTALLS_UPDATES {
                "Downloads, verifies, replaces the app and reopens it. Terminals and agents running in it end."
            } else {
                "The release has a .deb for Ubuntu and Debian, and a .tar.gz for everything else."
            })
            .into_any_element(),
    };
    let installing = phase.is_busy();
    let shown = div()
        .id("updates-notes")
        .flex()
        .flex_col()
        .gap(pt(4.0))
        .max_h(pt(180.0))
        .overflow_y_scroll()
        .px(pt(14.0))
        .py(pt(8.0))
        .text_size(pt(12.5))
        .children(notes);
    let install = line().py(pt(7.0)).child(div().flex_1().min_w_0().child(progress)).child(
        pill_button(
            palette,
            "updates-install",
            Some("arrow-down"),
            format!("{} {}", if baboon_core::platform::INSTALLS_UPDATES { "Update to" } else { "Get" }, release.version),
            true,
        )
        .when(installing, |this| this.opacity(0.45))
        .on_click(cx.listener(move |this, _, window, cx| {
            if !installing {
                this.run(Act::Update(UpdateAct::Install), window, cx)
            }
        })),
    );
    pane.child(section(palette, Some(&release.name), vec![facts.into_any_element(), shown.into_any_element(), install.into_any_element()]))
}

/// Over the main pages while a release waits and the banner has not been closed.
pub fn banner(shell: &Shell, cx: &mut Context<Shell>) -> Option<Div> {
    let palette = &shell.palette;
    let known = &shell.updates.known;
    let release = known.available.as_ref().filter(|_| !known.banner_dismissed)?;
    let second = first_line(&release.notes).unwrap_or_else(|| "A newer release is ready to install.".into());
    Some(
        div().flex_none().px(pt(20.0)).pt(pt(14.0)).child(
            div()
                .flex()
                .items_center()
                .gap(pt(12.0))
                .p(pt(12.0))
                .rounded(pt(10.0))
                .bg(palette.accent.opacity(0.1))
                .child(icon("arrow-down").size(pt(18.0)).text_color(palette.accent))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(pt(2.0))
                        .child(div().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).child(format!(
                            "Baboon.sh {} is available (you have {})",
                            release.version,
                            baboon_ipc::VERSION
                        )))
                        .child(div().truncate().text_size(pt(11.5)).text_color(palette.secondary()).child(second)),
                )
                .child(
                    pill_button(palette, "update-banner-open", None, "What\u{2019}s New & Update…", true)
                        .on_click(cx.listener(|this, _, window, cx| this.run(Act::Update(UpdateAct::Show), window, cx))),
                )
                .child(
                    icon_button(palette, "update-banner-close", "x", 13.0)
                        .tip(palette, "Hide until the next release")
                        .on_click(cx.listener(|this, _, window, cx| this.run(Act::Update(UpdateAct::DismissBanner), window, cx))),
                ),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn how_long_ago_is_said_in_words_and_a_banner_takes_the_first_line_that_says_something() {
        assert_eq!(elapsed(100.0, 90.0), "less than a minute");
        assert_eq!((elapsed(200.0, 100.0), elapsed(7_300.0, 100.0)), ("1 minute".to_string(), "2 hours".to_string()));
        assert_eq!(elapsed(3.0 * 86_400.0, 0.0), "3 days");
        assert_eq!(first_line("\n## What changed\n- a").as_deref(), Some("What changed"));
        assert_eq!(first_line("  \n"), None);
    }
}

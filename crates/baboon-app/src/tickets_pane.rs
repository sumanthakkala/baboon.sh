//! Settings → Linear & Jira: the two ticket trackers, each with where it stands, the field
//! its credential is pasted in, Save & Test, and Disconnect. A key or a token is kept (in the
//! login keychain) only once its service has said whose it is.

use crate::controls::pill_button;
use crate::forms::{field, footer, form, line, section};
use crate::input::{InputEvent, TextInput};
use crate::shell::{Act, Shell};
use crate::theme::pt;
use baboon_core::tickets::{JiraAuth, JiraConfig};
use baboon_server::api::TrackerStatus;
use gpui::{div, prelude::*, AnyElement, Context, Div, Entity, SharedString, Subscription};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tracker {
    Linear,
    Jira,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TicketsAct {
    Verify(Tracker),
    Save(Tracker),
    Disconnect(Tracker),
    /// How Jira is signed in to; choosing by hand stops the site's address from choosing.
    Mode(JiraAuth),
}

/// What is known of a tracker's connection.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Check {
    #[default]
    Unknown,
    Checking,
    Connected(String),
    Failed(String),
}

#[derive(Default)]
pub struct TicketsPane {
    pub linear_key: Option<Entity<TextInput>>,
    pub jira_site: Option<Entity<TextInput>>,
    pub jira_email: Option<Entity<TextInput>>,
    pub jira_token: Option<Entity<TextInput>>,
    pub status: TrackerStatus,
    pub linear: Check,
    pub jira: Check,
    /// What the last Save or Disconnect came to, and whether it failed.
    pub linear_note: Option<(String, bool)>,
    pub jira_note: Option<(String, bool)>,
    pub mode: JiraAuth,
    mode_chosen: bool,
    loaded: bool,
    subscriptions: Vec<Subscription>,
}

/// The status line's words and whether it is good (true), bad (false) or neither.
pub fn status_line(check: &Check, configured: bool, stored: &'static str) -> (String, Option<bool>) {
    match check {
        Check::Checking => ("Checking…".into(), None),
        Check::Connected(name) => (format!("Connected as {name}"), Some(true)),
        Check::Failed(error) => (error.clone(), Some(false)),
        Check::Unknown if configured => (format!("{stored} stored, not verified yet"), None),
        Check::Unknown => ("Not connected".into(), None),
    }
}

impl Shell {
    fn text_of(&self, field: &Option<Entity<TextInput>>, cx: &Context<Self>) -> String {
        field.as_ref().map(|field| field.read(cx).text().trim().to_string()).unwrap_or_default()
    }

    /// The pane's fields, made when it is first shown; then what the engine knows of the two
    /// trackers, and a check of each that has a credential.
    pub fn sync_tickets_pane(&mut self, cx: &mut Context<Self>) {
        if self.settings.tickets.linear_key.is_none() {
            let (hint, caret, selection) = (self.palette.tertiary(), self.palette.accent, self.palette.accent.opacity(0.3));
            let mut field = |placeholder: &'static str, masked: bool, save: Option<Tracker>, cx: &mut Context<Self>| {
                let input = cx.new(|cx| {
                    let mut input = TextInput::new(placeholder, cx);
                    input.colors(hint, caret, selection);
                    input.masked = masked;
                    input
                });
                let subscription = cx.subscribe(&input, move |this: &mut Shell, _, event: &InputEvent, cx| match event {
                    InputEvent::Submitted(_) => {
                        if let Some(tracker) = save {
                            this.tickets_act(TicketsAct::Save(tracker), cx);
                        }
                    }
                    // A site under atlassian.net is Cloud, until the choice is made by hand.
                    InputEvent::Changed(text) if save.is_none() => {
                        let pane = &mut this.settings.tickets;
                        let typed = baboon_core::tickets::normalize_base_url(text).unwrap_or_else(|| text.clone());
                        if !pane.mode_chosen
                            && JiraConfig::new(&typed, JiraAuth::Cloud, "").looks_like_cloud()
                            && pane.mode != JiraAuth::Cloud
                        {
                            pane.mode = JiraAuth::Cloud;
                            cx.notify();
                        }
                    }
                    _ => {}
                });
                self.settings.tickets.subscriptions.push(subscription);
                input
            };
            let key = field("Personal API key (lin_api_…)", true, Some(Tracker::Linear), cx);
            let site = field("https://your-team.atlassian.net", false, None, cx);
            let email = field("the Atlassian account's email", false, Some(Tracker::Jira), cx);
            let token = field("API token or personal access token", true, Some(Tracker::Jira), cx);
            let pane = &mut self.settings.tickets;
            (pane.linear_key, pane.jira_site, pane.jira_email, pane.jira_token) = (Some(key), Some(site), Some(email), Some(token));
        }
        self.ask_then(
            cx,
            |api| api.tracker_status(),
            |shell, status, cx| {
                let pane = &mut shell.settings.tickets;
                pane.status = status.clone();
                if !pane.loaded {
                    pane.loaded = true;
                    pane.mode = status.jira_config.auth;
                    pane.mode_chosen = status.jira_config.is_complete();
                    let (site, email) = (pane.jira_site.clone(), pane.jira_email.clone());
                    if let Some(site) = site {
                        site.update(cx, |input, cx| input.set_text(&status.jira_config.base_url, cx));
                    }
                    if let Some(email) = email {
                        email.update(cx, |input, cx| input.set_text(&status.jira_config.email, cx));
                    }
                }
                // A credential not yet checked this session is checked once.
                if status.linear && shell.settings.tickets.linear == Check::Unknown {
                    shell.tickets_act(TicketsAct::Verify(Tracker::Linear), cx);
                }
                if status.jira && shell.settings.tickets.jira == Check::Unknown {
                    shell.tickets_act(TicketsAct::Verify(Tracker::Jira), cx);
                }
                cx.notify();
            },
        );
    }

    fn checked(&mut self, tracker: Tracker, answer: Result<String, String>, said: Option<&str>, cx: &mut Context<Self>) {
        let pane = &mut self.settings.tickets;
        let check = match &answer {
            Ok(name) => Check::Connected(name.clone()),
            Err(error) => Check::Failed(error.clone()),
        };
        let told = said.map(|_| match &answer {
            Ok(name) => (format!("Connected as {name}"), false),
            Err(error) => (error.clone(), true),
        });
        match tracker {
            Tracker::Linear => {
                pane.linear = check;
                pane.linear_note = told.or(pane.linear_note.take());
            }
            Tracker::Jira => {
                pane.jira = check;
                pane.jira_note = told.or(pane.jira_note.take());
            }
        }
        cx.notify();
    }

    pub fn tickets_act(&mut self, act: TicketsAct, cx: &mut Context<Self>) {
        match act {
            TicketsAct::Verify(tracker) => {
                match tracker {
                    Tracker::Linear => self.settings.tickets.linear = Check::Checking,
                    Tracker::Jira => self.settings.tickets.jira = Check::Checking,
                }
                self.ask_then(
                    cx,
                    move |api| match tracker {
                        Tracker::Linear => api.verify_linear(),
                        Tracker::Jira => api.verify_jira(),
                    },
                    move |shell, answer, cx| shell.checked(tracker, answer, None, cx),
                );
            }
            TicketsAct::Save(Tracker::Linear) => {
                let key = self.text_of(&self.settings.tickets.linear_key, cx);
                if key.is_empty() {
                    return;
                }
                let field = self.settings.tickets.linear_key.clone();
                self.settings.tickets.linear = Check::Checking;
                self.ask_then(
                    cx,
                    move |api| (api.set_linear_key(&key), api.tracker_status()),
                    move |shell, (answer, status), cx| {
                        shell.settings.tickets.status = status;
                        if answer.is_ok() {
                            // The key is in the keychain now, not on screen.
                            if let Some(field) = field {
                                field.update(cx, |input, cx| input.set_text("", cx));
                            }
                            shell.refresh_engine();
                        }
                        shell.checked(Tracker::Linear, answer.map(Option::unwrap_or_default), Some("saved"), cx);
                    },
                );
            }
            TicketsAct::Save(Tracker::Jira) => {
                let pane = &self.settings.tickets;
                let config = JiraConfig::new(&self.text_of(&pane.jira_site, cx), pane.mode, &self.text_of(&pane.jira_email, cx));
                let token = self.text_of(&pane.jira_token, cx);
                let (site, field) = (pane.jira_site.clone(), pane.jira_token.clone());
                self.settings.tickets.jira = Check::Checking;
                self.ask_then(
                    cx,
                    move |api| (api.set_jira(&config, &token), api.tracker_status()),
                    move |shell, (answer, status), cx| {
                        if answer.is_ok() {
                            if let Some(field) = field {
                                field.update(cx, |input, cx| input.set_text("", cx));
                            }
                            // As normalised: a scheme added, an issue's path cut off.
                            if let Some(site) = site {
                                site.update(cx, |input, cx| input.set_text(&status.jira_config.base_url, cx));
                            }
                            shell.settings.tickets.mode_chosen = true;
                            shell.refresh_engine();
                        }
                        shell.settings.tickets.status = status;
                        shell.checked(Tracker::Jira, answer, Some("saved"), cx);
                    },
                );
            }
            TicketsAct::Disconnect(tracker) => {
                let pane = &mut self.settings.tickets;
                match tracker {
                    Tracker::Linear => {
                        pane.linear = Check::Unknown;
                        pane.linear_note = Some(("Key removed from keychain".into(), false));
                    }
                    Tracker::Jira => {
                        pane.jira = Check::Unknown;
                        pane.jira_note = Some(("Token removed from keychain".into(), false));
                    }
                }
                self.ask_then(
                    cx,
                    move |api| {
                        match tracker {
                            Tracker::Linear => drop(api.set_linear_key("")),
                            Tracker::Jira => api.disconnect_jira(),
                        }
                        api.tracker_status()
                    },
                    |shell, status, cx| {
                        shell.settings.tickets.status = status;
                        cx.notify();
                    },
                );
            }
            TicketsAct::Mode(mode) => {
                self.settings.tickets.mode = mode;
                self.settings.tickets.mode_chosen = true;
            }
        }
        cx.notify();
    }
}

fn status_row(
    shell: &Shell,
    tracker: Tracker,
    check: &Check,
    configured: bool,
    extra: Option<String>,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let palette = &shell.palette;
    let (text, good) = status_line(check, configured, if tracker == Tracker::Linear { "Key" } else { "Connection" });
    let dot = match good {
        Some(true) => palette.green(),
        Some(false) => palette.red(),
        None if configured => palette.orange(),
        None => palette.secondary(),
    };
    let can = configured && *check != Check::Checking;
    line()
        .child(div().flex_none().size(pt(8.0)).rounded_full().bg(dot))
        .child(div().min_w_0().truncate().when(good == Some(false), |this| this.text_color(palette.red())).child(text))
        .children(extra.map(|extra| div().flex_1().min_w_0().truncate().text_color(palette.secondary()).child(extra)))
        .child(div().flex_1())
        .child(
            pill_button(palette, SharedString::from(format!("tickets-verify-{tracker:?}")), None, "Verify", false)
                .when(!can, |this| this.opacity(0.45))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if can {
                        this.run(Act::Tickets(TicketsAct::Verify(tracker)), window, cx)
                    }
                })),
        )
        .into_any_element()
}

fn buttons(
    shell: &Shell,
    tracker: Tracker,
    configured: bool,
    typed: bool,
    said: &Option<(String, bool)>,
    link: (&'static str, String),
    cx: &mut Context<Shell>,
) -> AnyElement {
    let palette = &shell.palette;
    let (link_title, url) = link;
    line()
        .child(
            pill_button(palette, SharedString::from(format!("tickets-save-{tracker:?}")), None, "Save & Test", typed)
                .when(!typed, |this| this.opacity(0.45))
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Tickets(TicketsAct::Save(tracker)), window, cx))),
        )
        .when(configured, |this| {
            this.child(
                pill_button(palette, SharedString::from(format!("tickets-disconnect-{tracker:?}")), None, "Disconnect", false)
                    .text_color(palette.red())
                    .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Tickets(TicketsAct::Disconnect(tracker)), window, cx))),
            )
        })
        .children(said.as_ref().map(|(text, failed)| {
            div().flex_1().min_w_0().truncate().text_color(if *failed { palette.red() } else { palette.green() }).child(text.clone())
        }))
        .child(div().flex_1())
        .child(
            div()
                .id(SharedString::from(format!("tickets-link-{tracker:?}")))
                .flex_none()
                .cursor_pointer()
                .text_color(palette.accent)
                .hover(|style| style.opacity(0.8))
                .child(link_title)
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::OpenUrl(url.clone()), window, cx))),
        )
        .into_any_element()
}

pub fn view(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let pane = &shell.settings.tickets;
    let filled = |input: &Option<Entity<TextInput>>| input.as_ref().is_some_and(|input| !input.read(cx).text().trim().is_empty());
    // What each Save needs: a key; or a site and a token, a new one or the one kept.
    let linear_typed = filled(&pane.linear_key);
    let jira_typed = filled(&pane.jira_site)
        && (filled(&pane.jira_token) || pane.status.jira)
        && (pane.mode == JiraAuth::Server || filled(&pane.jira_email));
    let host = pane.status.jira_config.host().filter(|_| matches!(pane.jira, Check::Connected(_)));
    let signed = if pane.status.jira_config.auth == JiraAuth::Server { "personal access token" } else { "email and API token" };
    let mut modes = crate::controls::segmented_well(palette);
    for (mode, title) in [
        (JiraAuth::Cloud, "Email and API token (Jira Cloud)"),
        (
            JiraAuth::Server,
            if cfg!(target_os = "macos") { "Personal access token (Server / Data Center)" } else { "Access token (Server)" },
        ),
    ] {
        let one = crate::controls::Segment {
            id: SharedString::from(format!("tickets-mode-{mode:?}")),
            title: title.into(),
            icon: None,
            selected: pane.mode == mode,
        };
        modes = modes.child(
            crate::controls::segment(palette, &one, false, 22.0)
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Tickets(TicketsAct::Mode(mode)), window, cx))),
        );
    }
    let token_page = JiraConfig::new(
        &baboon_core::tickets::normalize_base_url(
            &pane.jira_site.as_ref().map(|site| site.read(cx).text().to_string()).unwrap_or_default(),
        )
        .unwrap_or_default(),
        pane.mode,
        "",
    )
    .token_page_url();
    let linear = vec![
        status_row(shell, Tracker::Linear, &pane.linear, pane.status.linear, None, cx),
        field(palette, if pane.status.linear { "New key" } else { "API key" }, &pane.linear_key).into_any_element(),
        buttons(
            shell,
            Tracker::Linear,
            pane.status.linear,
            linear_typed,
            &pane.linear_note,
            ("Create a key", "https://linear.app/settings/account/security".into()),
            cx,
        ),
    ];
    let mut jira = vec![
        status_row(shell, Tracker::Jira, &pane.jira, pane.status.jira, host.map(|host| format!("· {host} · {signed}")), cx),
        field(palette, "Site", &pane.jira_site).into_any_element(),
        line().child(div().flex_none().w(pt(96.0)).child("Sign in")).child(modes).into_any_element(),
    ];
    if pane.mode == JiraAuth::Cloud {
        jira.push(field(palette, "Email", &pane.jira_email).into_any_element());
    }
    jira.push(field(palette, if pane.status.jira { "New token" } else { "Token" }, &pane.jira_token).into_any_element());
    jira.push(buttons(
        shell,
        Tracker::Jira,
        pane.status.jira,
        jira_typed,
        &pane.jira_note,
        (if pane.mode == JiraAuth::Cloud { "Create an API token" } else { "Create a personal access token" }, token_page),
        cx,
    ));
    form()
        .child(section(palette, Some("Linear"), linear).child(footer(
            palette,
            "A personal API key from Linear → Settings → Security & access. It is verified against api.linear.app before it is saved, is stored in your login keychain, and never leaves this Mac except to Linear.",
        )))
        .child(section(palette, Some("Jira"), jira).child(footer(
            palette,
            "Jira Cloud (a site under atlassian.net) signs in with your email and an API token from id.atlassian.com → Security → API tokens; Jira Server and Data Center sign in with a personal access token from your profile on the site. The token is checked against the site before anything is saved and is kept in your login keychain.",
        )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trackers_status_says_where_its_connection_stands() {
        assert_eq!(status_line(&Check::Unknown, false, "Key"), ("Not connected".into(), None));
        assert_eq!(status_line(&Check::Unknown, true, "Key"), ("Key stored, not verified yet".into(), None));
        assert_eq!(status_line(&Check::Unknown, true, "Connection"), ("Connection stored, not verified yet".into(), None));
        assert_eq!(status_line(&Check::Checking, true, "Key"), ("Checking…".into(), None));
        assert_eq!(status_line(&Check::Connected("Someone".into()), true, "Key"), ("Connected as Someone".into(), Some(true)));
        assert_eq!(status_line(&Check::Failed("no".into()), true, "Key"), ("no".into(), Some(false)));
    }
}

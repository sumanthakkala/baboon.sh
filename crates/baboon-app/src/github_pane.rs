//! Settings → GitHub: where the token in use comes from (one pasted here and kept in the
//! keychain, else whatever `gh auth login` signed in with), why there is none when there is
//! none, and the field a token is pasted in.

use crate::controls::{card, pill_button};
use crate::input::{InputEvent, TextInput};
use crate::review_pane::{field_box, head, line, note};
use crate::shell::{Act, Shell};
use crate::theme::pt;
use gpui::{div, prelude::*, Context, Div, Entity, Subscription};

#[derive(Clone, Debug, PartialEq)]
pub enum GitHubPaneAct {
    /// Looks for a token; `fresh` asks the gh CLI again rather than trusting the last look.
    Check {
        fresh: bool,
    },
    SaveToken,
    RemoveToken,
}

#[derive(Default)]
pub struct GitHubPane {
    pub token: Option<Entity<TextInput>>,
    /// "token from Settings (keychain)", "gh CLI login (…)", "none"; empty until asked.
    pub source: String,
    pub problem: Option<String>,
    pub checking: bool,
    pub message: Option<String>,
    /// How many worktrees have a pull request and when they were read, or why not.
    pub pulls: String,
    pub pulls_failed: bool,
    subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn sync_github_pane(&mut self, cx: &mut Context<Self>) {
        if self.settings.github.token.is_none() {
            let (hint, caret, selection) = (self.palette.tertiary(), self.palette.accent, self.palette.accent.opacity(0.3));
            let input = cx.new(|cx| {
                let mut input = TextInput::new("Leave empty to use the gh CLI's login", cx);
                input.colors(hint, caret, selection);
                input.masked = true;
                input
            });
            let subscription = cx.subscribe(&input, |this: &mut Shell, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Submitted(_)) {
                    this.github_pane_act(GitHubPaneAct::SaveToken, cx);
                }
            });
            self.settings.github.subscriptions.push(subscription);
            self.settings.github.token = Some(input);
        }
        self.github_pane_act(GitHubPaneAct::Check { fresh: false }, cx);
    }

    pub fn github_pane_act(&mut self, act: GitHubPaneAct, cx: &mut Context<Self>) {
        let field = self.settings.github.token.clone();
        let typed = field.as_ref().map(|field| field.read(cx).text().trim().to_string()).unwrap_or_default();
        let (token, fresh, said) = match act {
            GitHubPaneAct::Check { fresh } => (None, fresh, None),
            GitHubPaneAct::SaveToken if typed.is_empty() => return,
            GitHubPaneAct::SaveToken => (Some(typed), false, Some("Token saved to the keychain.")),
            GitHubPaneAct::RemoveToken => (Some(String::new()), true, Some("Token removed.")),
        };
        self.settings.github.checking = true;
        self.ask_then(
            cx,
            move |api| {
                let kept = token.map(|token| api.set_github_token(&token));
                (
                    kept,
                    api.github_status(fresh),
                    (api.engine.pull_requests_line(baboon_core::time::now_seconds()), api.engine.reviews.pull_requests_error.is_some()),
                )
            },
            move |shell, (kept, (source, problem), (pulls, failed)), cx| {
                let pane = &mut shell.settings.github;
                (pane.source, pane.problem, pane.checking, pane.pulls, pane.pulls_failed) = (source, problem, false, pulls, failed);
                match kept {
                    Some(Err(error)) => pane.message = Some(error),
                    Some(Ok(())) => {
                        pane.message = said.map(str::to_string);
                        // The token is in the keychain now, not on screen.
                        if let Some(field) = field {
                            field.update(cx, |input, cx| input.set_text("", cx));
                        }
                    }
                    None => {}
                }
                cx.notify();
            },
        );
        cx.notify();
    }
}

pub fn view(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let pane = &shell.settings.github;
    let none = pane.source == "none";
    let checking = pane.checking;
    let source = match (pane.source.is_empty(), checking) {
        (true, _) => "…".to_string(),
        (false, true) => format!("{} · checking…", pane.source),
        (false, false) => pane.source.clone(),
    };
    card(palette, 12.0)
        .flex()
        .flex_col()
        .w_full()
        .py(pt(4.0))
        .child(head(palette, "Access"))
        .child(
            line()
                .child(div().flex_none().w(pt(70.0)).text_color(palette.secondary()).child("Access"))
                .child(div().flex_1().min_w_0().truncate().text_color(if none { palette.red() } else { palette.secondary() }).child(source))
                .child(
                    pill_button(palette, "github-check", None, "Check Again", false).when(checking, |this| this.opacity(0.45)).on_click(cx.listener(
                        move |this, _, window, cx| {
                            if !checking {
                                this.run(Act::GitHubPane(GitHubPaneAct::Check { fresh: true }), window, cx)
                            }
                        },
                    )),
                ),
        )
        .children(pane.problem.as_ref().map(|problem| {
            div()
                .px(pt(14.0))
                .py(pt(6.0))
                .text_size(pt(11.5))
                .text_color(palette.red())
                .child(format!("{problem} Run `gh auth login` in Terminal, then Check Again — or paste a token below."))
        }))
        .child(
            line()
                .child(div().flex_none().w(pt(70.0)).text_color(palette.secondary()).child("Pull requests"))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .line_clamp(3)
                        .text_color(
                            if pane.pulls_failed { palette.red() } else { palette.secondary() },
                        )
                        .child(if pane.pulls.is_empty() { "…".to_string() } else { pane.pulls.clone() }),
                ),
        )
        .child(head(palette, "Token"))
        .child(
            line()
                .child(div().flex_none().w(pt(70.0)).text_color(palette.secondary()).child("Token"))
                .children(pane.token.as_ref().map(|input| field_box(palette, input))),
        )
        .child(
            line()
                .child(
                    pill_button(palette, "github-save", None, "Save Token", true)
                        .on_click(cx.listener(|this, _, window, cx| this.run(Act::GitHubPane(GitHubPaneAct::SaveToken), window, cx))),
                )
                .child(
                    pill_button(palette, "github-remove", None, "Remove Token", false)
                        .text_color(palette.red())
                        .on_click(cx.listener(|this, _, window, cx| this.run(Act::GitHubPane(GitHubPaneAct::RemoveToken), window, cx))),
                )
                .children(pane.message.as_ref().map(|message| div().flex_1().min_w_0().truncate().text_color(palette.secondary()).child(message.clone()))),
        )
        .child(note(
            palette,
            "With no token stored, the app uses whatever `gh auth login` signed in with. Otherwise paste a fine-grained token with read access to the repositories' contents and pull requests (and write access to pull requests, to review from here). It is kept in your login keychain.",
        ))
}

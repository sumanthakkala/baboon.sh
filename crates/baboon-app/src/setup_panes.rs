//! Two Settings panes that are more than switches: Commits (who writes a commit message and
//! what they are asked for) and Agents (the local API's state, and the lines that hook the
//! `baboon` command up to each agent).
//!
//! Nothing here looks at the disk while drawing: the command's path and whether the socket is
//! there are read when the pane is shown.

use crate::controls::{card, pill_button};
use crate::input::InputEvent;
use crate::review_pane::{head, line, note};
use crate::settings::SettingsAct;
use crate::shell::{Act, Shell};
use crate::textarea::{Inks, TextArea};
use crate::theme::pt;
use baboon_core::commit_message::{standard_instruction, Tool};
use gpui::{div, prelude::*, AnyElement, Context, Div, Entity, FontWeight, SharedString, Subscription, Window};
use serde_json::{json, Value};

#[derive(Clone, Debug, PartialEq)]
pub enum SetupAct {
    /// An empty instruction: the one the app ships is used.
    RestorePrompt,
    /// The shipped instruction, put in the field to be changed.
    StartFromDefault,
    CopyPrompt,
    /// Folds the shipped instruction open or shut.
    Shipped,
    /// Copies a hook-up line, by its title.
    Copy(String),
}

#[derive(Default)]
pub struct SetupPanes {
    pub prompt: Option<Entity<TextArea>>,
    pub shipped_open: bool,
    /// The `baboon` command beside this app's own executable.
    pub command: String,
    pub socket: String,
    pub listening: bool,
    /// The hook-up line copied last, to say so on its button.
    pub copied: Option<String>,
    subscriptions: Vec<Subscription>,
}

/// The lines that tell each agent about the `baboon` command: a title and what to paste.
pub fn snippets(command: &str) -> Vec<(&'static str, String)> {
    vec![
        ("Claude Code", format!("claude mcp add -s user baboon-sh -- \"{command}\" mcp")),
        ("Codex CLI", format!("codex mcp add baboon-sh -- \"{command}\" mcp")),
        ("Codex config.toml", format!("[mcp_servers.baboon-sh]\ncommand = \"{command}\"\nargs = [\"mcp\"]")),
        // Crush has no `mcp add`: its servers are an `mcp` object in its settings file.
        (
            "Crush crush.json (~/.config/crush)",
            format!("\"mcp\": {{\n  \"baboon-sh\": {{ \"type\": \"stdio\", \"command\": \"{command}\", \"args\": [\"mcp\"] }}\n}}"),
        ),
        ("Shell alias", format!("alias baboon=\"{command}\"")),
    ]
}

impl Shell {
    fn commit_prompt(&self) -> String {
        self.settings.values.get("commitMessagePrompt").and_then(Value::as_str).unwrap_or("").to_string()
    }

    /// The Commits pane's field, made once and holding what the settings say.
    pub fn sync_commit_pane(&mut self, cx: &mut Context<Self>) {
        let kept = self.commit_prompt();
        if let Some(area) = &self.settings.setup.prompt {
            // What is being typed is ahead of the settings, never behind them.
            if area.read(cx).text().is_empty() && !kept.is_empty() {
                area.update(cx, |area, cx| area.set_text(&kept, cx));
            }
            return;
        }
        let inks = Inks {
            placeholder: self.palette.tertiary(),
            caret: self.palette.accent,
            selection: self.palette.accent.opacity(0.3),
            accent: self.palette.accent,
            quiet: self.palette.tertiary(),
            code: self.palette.orange(),
            code_ground: self.palette.primary(0.07),
        };
        let area = cx.new(|cx| {
            let mut area = TextArea::new("Empty: the instruction the app ships", cx);
            area.inks = inks;
            area.markdown = false;
            area.max_rows = 12;
            area.return_adds_line = true;
            area.set_text(&kept, cx);
            area
        });
        let subscription = cx.subscribe(&area, |this: &mut Shell, _, event: &InputEvent, cx| {
            if let InputEvent::Changed(text) = event {
                this.keep_commit_prompt(text.clone(), cx);
            }
        });
        self.settings.setup.subscriptions.push(subscription);
        self.settings.setup.prompt = Some(area);
    }

    fn keep_commit_prompt(&mut self, text: String, cx: &mut Context<Self>) {
        if self.commit_prompt() == text {
            return;
        }
        if !self.settings.values.is_object() {
            self.settings.values = json!({});
        }
        self.settings.values["commitMessagePrompt"] = json!(text);
        self.ask(move |api| {
            api.engine.set_setting(&["commitMessagePrompt"], json!(text));
        });
        cx.notify();
    }

    /// The Agents pane: where the command is and whether the socket is there, read once.
    pub fn sync_agents_pane(&mut self, cx: &mut Context<Self>) {
        let pane = &mut self.settings.setup;
        let socket = baboon_ipc::socket_path();
        pane.command = std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(|folder| folder.join("baboon")))
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| "baboon".into());
        pane.listening = socket.exists();
        pane.socket = socket.to_string_lossy().into_owned();
        pane.copied = None;
        cx.notify();
    }

    pub fn setup_act(&mut self, act: SetupAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            SetupAct::RestorePrompt | SetupAct::StartFromDefault => {
                let text = if act == SetupAct::StartFromDefault { standard_instruction(&[]) } else { String::new() };
                if let Some(area) = self.settings.setup.prompt.clone() {
                    area.update(cx, |area, cx| area.set_text(&text, cx));
                }
                self.keep_commit_prompt(text, cx);
            }
            SetupAct::CopyPrompt => {
                let kept = self.commit_prompt();
                let text = if kept.is_empty() { standard_instruction(&[]) } else { kept };
                self.run(Act::CopyText(text), window, cx);
            }
            SetupAct::Shipped => self.settings.setup.shipped_open = !self.settings.setup.shipped_open,
            SetupAct::Copy(title) => {
                if let Some((_, text)) = snippets(&self.settings.setup.command).into_iter().find(|(each, _)| *each == title) {
                    self.run(Act::CopyText(text), window, cx);
                    self.settings.setup.copied = Some(title);
                }
            }
        }
        cx.notify();
    }
}

fn press(cx: &mut Context<Shell>, act: SetupAct) -> crate::sheets::Clicked {
    Box::new(cx.listener(move |this, _, window, cx| this.run(Act::Setup(act.clone()), window, cx)))
}

fn mono(shell: &Shell, text: String) -> Div {
    let palette = &shell.palette;
    div()
        .w_full()
        .p(pt(8.0))
        .rounded(pt(6.0))
        .bg(palette.primary(0.05))
        .font_family(crate::terminal::FONT)
        .text_size(pt(11.0))
        .text_color(palette.secondary())
        .children(text.lines().map(|each| div().min_h(pt(15.0)).child(each.to_string())).collect::<Vec<_>>())
}

/// The Commits pane: who writes the message, and what they are asked for.
pub fn commits(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let values = &shell.settings.values;
    let installed: Vec<Tool> = shell.commit_agents.as_ref().map(|agents| agents.installed()).unwrap_or_default();
    let offered = values.get("commitMessageAI").and_then(Value::as_bool).unwrap_or(true);
    let mut who = card(palette, 12.0).flex().flex_col().w_full().py(pt(4.0)).child(head(palette, "Who writes it"));
    if installed.is_empty() {
        who = who.child(note(
            palette,
            "No coding agent was found on this Mac, so the ✦ button is not shown. Install Codex, Claude Code, Droid or Crush and it appears — there is no API key to enter.",
        ));
        return who.into_any_element();
    }
    let chosen = values.get("commitMessageTool").and_then(Value::as_str).and_then(Tool::from_raw).filter(|tool| installed.contains(tool));
    let tool = chosen.unwrap_or(installed[0]);
    who = who.child(
        line()
            .id("commit-offer")
            .cursor_pointer()
            .hover(|style| style.bg(palette.primary(0.04)))
            .child(div().flex_1().child("Offer to write the message"))
            .child(crate::sheets::tick(palette, offered))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.run(Act::Settings(SettingsAct::Set { path: vec!["commitMessageAI".into()], value: json!(!offered) }), window, cx)
            })),
    );
    if !offered {
        return who.into_any_element();
    }
    let mut tools = div().flex().gap(pt(4.0));
    for each in &installed {
        let raw = each.raw();
        tools = tools.child(
            pill_button(palette, SharedString::from(format!("commit-tool-{raw}")), None, each.title(), *each == tool)
                .h(pt(22.0))
                .text_size(pt(11.5))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run(Act::Settings(SettingsAct::Set { path: vec!["commitMessageTool".into()], value: json!(raw) }), window, cx)
                })),
        );
    }
    who = who.child(line().child(div().flex_1().child("Ask")).child(tools)).child(
        div().px(pt(14.0)).py(pt(6.0)).text_size(pt(11.5)).text_color(palette.secondary()).child(format!(
            "It runs {} once, outside every worktree — it {} — so no pod’s sessions, agents or Past Sessions ever show it. If it is signed out, the next one installed is asked instead. The tokens are counted in Silicon Burn, because they were spent.",
            tool.title(),
            tool.trace()
        )),
    );

    let kept = shell.commit_prompt();
    let empty = kept.is_empty();
    let mut asked = card(palette, 12.0).flex().flex_col().w_full().py(pt(4.0)).child(head(palette, "What they are asked for"));
    if let Some(area) = &shell.settings.setup.prompt {
        asked = asked.child(
            div().px(pt(14.0)).py(pt(6.0)).child(
                div()
                    .w_full()
                    .min_h(pt(150.0))
                    .p(pt(8.0))
                    .rounded(pt(6.0))
                    .border_1()
                    .border_color(palette.primary(0.15))
                    .bg(palette.primary(0.03))
                    .font_family(crate::terminal::FONT)
                    .text_size(pt(12.0))
                    .child(area.clone()),
            ),
        );
    }
    asked = asked
        .child(
            line()
                .child(
                    pill_button(palette, "commit-prompt-restore", None, "Restore the default", false)
                        .when(empty, |this| this.opacity(0.45))
                        .when(!empty, |this| this.on_click(press(cx, SetupAct::RestorePrompt))),
                )
                .child(
                    pill_button(palette, "commit-prompt-start", None, "Start from the default", false)
                        .on_click(press(cx, SetupAct::StartFromDefault)),
                )
                .child(div().flex_1())
                .child(pill_button(palette, "commit-prompt-copy", None, "Copy", false).on_click(press(cx, SetupAct::CopyPrompt))),
        )
        .child(note(
            palette,
            if empty {
                "Empty means the instruction the app ships, shown below. Whatever is here, the app appends the repository, the branch, the ticket, the files changed and the diff — the message is written about your change, not in the abstract."
            } else {
                "Your instruction is used instead of the app’s. The repository, branch, ticket, files changed and diff are still appended."
            },
        ));
    if empty {
        let open = shell.settings.setup.shipped_open;
        asked = asked.child(
            line()
                .id("commit-prompt-shipped")
                .cursor_pointer()
                .hover(|style| style.bg(palette.primary(0.04)))
                .child(
                    crate::icons::icon(if open { "chevron-down" } else { "chevron-right" }).size(pt(10.0)).text_color(palette.tertiary()),
                )
                .child(div().flex_1().child("The instruction the app ships"))
                .on_click(press(cx, SetupAct::Shipped)),
        );
        if open {
            asked = asked.child(div().px(pt(14.0)).pb(pt(10.0)).child(mono(shell, standard_instruction(&[]))));
        }
    }
    div().flex().flex_col().gap(pt(14.0)).w_full().child(who).child(asked).into_any_element()
}

/// The Agents pane: the local API and the lines that hook each agent up to it.
pub fn agents(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let pane = &shell.settings.setup;
    let on = shell.settings.values.get("agentAPIEnabled").and_then(Value::as_bool).unwrap_or(true);
    let listening = on && pane.listening;
    let api = card(palette, 12.0)
        .flex()
        .flex_col()
        .w_full()
        .py(pt(4.0))
        .child(head(palette, "Agents"))
        .child(
            line()
                .id("agents-expose")
                .cursor_pointer()
                .hover(|style| style.bg(palette.primary(0.04)))
                .child(div().flex_1().child("Expose a local API for agents (Unix socket, this user only)"))
                .child(crate::sheets::tick(palette, on))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run(Act::Settings(SettingsAct::Set { path: vec!["agentAPIEnabled".into()], value: json!(!on) }), window, cx)
                })),
        )
        .child(
            line()
                .child(div().flex_none().w(pt(70.0)).text_color(palette.secondary()).child("Status"))
                .child(div().flex_none().size(pt(8.0)).rounded_full().bg(if listening { palette.green() } else { palette.orange() }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(pt(11.5))
                        .child(if listening { format!("Listening at {}", pane.socket) } else { "Stopped".to_string() }),
                ),
        )
        .child(note(
            palette,
            "The `baboon` command inside the app talks to this socket. Agents can list projects and pods, create pods from Linear tickets, add repositories, open/minimize/close Cursor windows and delete pods — the same operations as the UI, so the window updates live.",
        ));
    let mut hook = card(palette, 12.0).flex().flex_col().w_full().py(pt(4.0)).child(head(palette, "Hook up"));
    for (index, (title, text)) in snippets(&pane.command).into_iter().enumerate() {
        let copied = pane.copied.as_deref() == Some(title);
        hook = hook.child(
            div()
                .flex()
                .flex_col()
                .gap(pt(4.0))
                .px(pt(14.0))
                .py(pt(7.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .text_size(pt(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.secondary())
                                .child(title),
                        )
                        .child(
                            pill_button(
                                palette,
                                SharedString::from(format!("agents-copy-{index}")),
                                None,
                                if copied { "Copied" } else { "Copy" },
                                false,
                            )
                            .h(pt(20.0))
                            .text_size(pt(11.0))
                            .on_click(press(cx, SetupAct::Copy(title.to_string()))),
                        ),
                )
                .child(mono(shell, text)),
        );
    }
    div().flex().flex_col().gap(pt(14.0)).w_full().child(api).child(hook).into_any_element()
}

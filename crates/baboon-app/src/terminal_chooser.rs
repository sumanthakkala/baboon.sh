//! Opening a terminal app in a folder: the default one at once, or, the first time, a sheet
//! that asks which and whether to keep it. The top bar's terminal button opens one at the
//! project's root; its right-click lists every installed terminal.

use crate::controls::pill_button;
use crate::icons::icon;
use crate::menu::MenuItem;
use crate::sheets::{foot, Sheet, SheetAct};
use crate::shell::{Act, Shell};
use crate::theme::pt;
use baboon_core::terminals::TerminalApp;
use baboon_server::api::TerminalChoices;
use gpui::{div, prelude::*, AnyElement, Context, FontWeight, SharedString};

#[derive(Clone, Debug, PartialEq)]
pub enum TerminalAct {
    /// Reads which terminals are installed, for the top bar's menu.
    Look,
    /// In the default terminal; the chooser when none is set.
    OpenAt(Vec<String>),
    /// The chooser, whatever the default is.
    Choose(Vec<String>),
    /// In one terminal, this once.
    OpenWith {
        paths: Vec<String>,
        bundle_id: String,
    },
    Pick(usize),
    ToggleDefault,
    /// The chooser's Open.
    Open,
}

pub struct Chooser {
    /// A command to run there, at the first folder; none opens the folders.
    pub command: Option<String>,
    pub paths: Vec<String>,
    pub apps: Vec<TerminalApp>,
    pub default: Option<String>,
    pub selected: Option<usize>,
    pub make_default: bool,
}

/// What the sheet says it will open: the folder, or how many worktrees and their names.
pub fn subject(paths: &[String]) -> String {
    match paths {
        [one] => one.clone(),
        many => {
            let names: Vec<&str> = many.iter().map(|path| path.rsplit('/').next().unwrap_or(path)).collect();
            format!("{} worktrees: {}", many.len(), names.join(", "))
        }
    }
}

/// The right-click of the top bar's terminal button.
pub fn menu(shell: &Shell, root: &str) -> Vec<MenuItem> {
    let choices = shell.terminals.clone().unwrap_or_default();
    let mut items: Vec<MenuItem> = choices
        .apps
        .iter()
        .map(|app| {
            let default = if choices.default.as_deref() == Some(app.bundle_id.as_str()) { " (default)" } else { "" };
            MenuItem::action(
                format!("Open in {}{default}", app.name),
                Act::Terminal(TerminalAct::OpenWith { paths: vec![root.to_string()], bundle_id: app.bundle_id.clone() }),
            )
        })
        .collect();
    if items.is_empty() {
        items.push(MenuItem::action("No terminal application found", Act::DismissMenu).enabled(false));
    }
    items.push(MenuItem::Separator);
    items.push(MenuItem::action("Choose Default Terminal…", Act::Terminal(TerminalAct::Choose(vec![root.to_string()]))));
    items.push(MenuItem::action("Reveal Root in Finder", Act::RevealInFinder(root.to_string())));
    items
}

impl Shell {
    fn show_chooser(&mut self, paths: Vec<String>, choices: TerminalChoices, cx: &mut Context<Self>) {
        self.show_chooser_for(paths, None, choices, cx);
    }

    /// The chooser, for folders to open or for a command to run in the first of them.
    pub(crate) fn show_chooser_for(
        &mut self,
        paths: Vec<String>,
        command: Option<String>,
        choices: TerminalChoices,
        cx: &mut Context<Self>,
    ) {
        let selected = choices
            .default
            .as_ref()
            .and_then(|default| choices.apps.iter().position(|app| &app.bundle_id == default))
            .or((!choices.apps.is_empty()).then_some(0));
        self.sheet =
            Some(Sheet::Terminal(Chooser { command, paths, apps: choices.apps, default: choices.default, selected, make_default: true }));
        cx.notify();
    }

    fn open_terminals(&mut self, paths: Vec<String>, bundle_id: String, make_default: bool, cx: &mut Context<Self>) {
        self.ask_then(
            cx,
            move |api| {
                let _ = api.open_terminals(&paths, &bundle_id, make_default);
                api.terminal_choices()
            },
            |shell, choices, cx| {
                shell.want_app_icons(choices.apps.iter().map(|app| app.path.clone()), cx);
                shell.terminals = Some(choices);
                cx.notify();
            },
        );
    }

    pub fn terminal_act(&mut self, act: TerminalAct, cx: &mut Context<Self>) {
        match act {
            TerminalAct::Look => self.ask_then(
                cx,
                |api| api.terminal_choices(),
                |shell, choices, cx| {
                    shell.want_app_icons(choices.apps.iter().map(|app| app.path.clone()), cx);
                    shell.terminals = Some(choices);
                    cx.notify();
                },
            ),
            TerminalAct::OpenAt(paths) if paths.is_empty() => {}
            TerminalAct::OpenAt(paths) => self.ask_then(
                cx,
                |api| api.terminal_choices(),
                move |shell, choices, cx| {
                    shell.want_app_icons(choices.apps.iter().map(|app| app.path.clone()), cx);
                    shell.terminals = Some(choices.clone());
                    match choices.default.clone() {
                        Some(default) => shell.open_terminals(paths.clone(), default, false, cx),
                        None => shell.show_chooser(paths.clone(), choices, cx),
                    }
                },
            ),
            TerminalAct::Choose(paths) => self.ask_then(
                cx,
                |api| api.terminal_choices(),
                move |shell, choices, cx| {
                    shell.want_app_icons(choices.apps.iter().map(|app| app.path.clone()), cx);
                    shell.terminals = Some(choices.clone());
                    shell.show_chooser(paths.clone(), choices, cx);
                },
            ),
            TerminalAct::OpenWith { paths, bundle_id } => self.open_terminals(paths, bundle_id, false, cx),
            TerminalAct::Pick(index) => {
                if let Some(Sheet::Terminal(chooser)) = &mut self.sheet {
                    chooser.selected = Some(index);
                }
            }
            TerminalAct::ToggleDefault => {
                if let Some(Sheet::Terminal(chooser)) = &mut self.sheet {
                    chooser.make_default = !chooser.make_default;
                }
            }
            TerminalAct::Open => {
                let Some(Sheet::Terminal(chooser)) = &self.sheet else { return };
                let Some(app) = chooser.selected.and_then(|index| chooser.apps.get(index)) else { return };
                let (paths, bundle_id, make_default) = (chooser.paths.clone(), app.bundle_id.clone(), chooser.make_default);
                let command = chooser.command.clone();
                self.sheet = None;
                match (command, paths.first().cloned()) {
                    // A command was waiting on the choice: it runs there, and the choice is kept.
                    (Some(command), Some(cwd)) => {
                        if make_default {
                            let chosen = bundle_id.clone();
                            self.ask(move |api| api.keep_default_terminal(&chosen));
                        }
                        self.session_act(crate::session_acts::SessionAct::Launch { command, cwd, bundle_id: Some(bundle_id) }, cx);
                    }
                    _ => self.open_terminals(paths, bundle_id, make_default, cx),
                }
            }
        }
        cx.notify();
    }
}

pub fn view(shell: &Shell, chooser: &Chooser, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let mut list = div()
        .flex()
        .flex_col()
        .gap(pt(2.0))
        .w_full()
        .p(pt(4.0))
        .rounded(pt(10.0))
        .bg(palette.primary(0.04))
        .border_1()
        .border_color(palette.primary(0.1));
    if chooser.apps.is_empty() {
        list = list.child(
            div().px(pt(10.0)).py(pt(8.0)).text_size(pt(12.5)).text_color(palette.secondary()).child("No terminal application found."),
        );
    }
    for (index, app) in chooser.apps.iter().enumerate() {
        let selected = chooser.selected == Some(index);
        list = list.child(
            div()
                .id(SharedString::from(format!("terminal-choice-{index}")))
                .flex()
                .items_center()
                .gap(pt(10.0))
                .px(pt(10.0))
                .py(pt(7.0))
                .rounded(pt(8.0))
                .cursor_pointer()
                .when(selected, |this| this.bg(palette.accent.opacity(0.16)))
                .when(!selected, |this| this.hover(|style| style.bg(palette.primary(0.05))))
                // The app's own icon once it has been read; the terminal glyph until then.
                .child(match shell.app_icons.image(&app.path) {
                    Some(image) => gpui::img(image).flex_none().size(pt(22.0)).into_any_element(),
                    None => div()
                        .flex()
                        .flex_none()
                        .justify_center()
                        .w(pt(22.0))
                        .child(icon("terminal").size(pt(18.0)).text_color(if selected { palette.accent } else { palette.secondary() }))
                        .into_any_element(),
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(pt(13.5))
                        .when(selected, |this| this.font_weight(FontWeight::SEMIBOLD))
                        .child(app.name.clone()),
                )
                .when(chooser.default.as_deref() == Some(app.bundle_id.as_str()), |this| {
                    this.child(div().flex_none().text_size(pt(11.0)).text_color(palette.secondary()).child("current default"))
                })
                .when(selected, |this| this.child(icon("check").size(pt(12.0)).text_color(palette.accent)))
                // A second press of the same row opens it.
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    this.run(Act::Terminal(TerminalAct::Pick(index)), window, cx);
                    if event.click_count() >= 2 {
                        this.run(Act::Terminal(TerminalAct::Open), window, cx);
                    }
                })),
        );
    }
    let can = chooser.selected.is_some();
    crate::sheets::card(palette, "sheet-terminal", 440.0)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(pt(12.0))
                .w_full()
                .p(pt(20.0))
                .child(div().text_size(pt(17.0)).font_weight(FontWeight::SEMIBOLD).child("Open a terminal"))
                .child(div().truncate().text_size(pt(11.5)).text_color(palette.secondary()).child(subject(&chooser.paths)))
                .child(list)
                .child(
                    div()
                        .id("terminal-make-default")
                        .flex()
                        .items_center()
                        .gap(pt(8.0))
                        .cursor_pointer()
                        .text_size(pt(12.5))
                        .child(crate::sheets::tick(palette, chooser.make_default))
                        .child(div().flex_1().min_w_0().child("Always use this terminal (change it later in Settings → Opening & Windows)"))
                        .on_click(cx.listener(|this, _, window, cx| this.run(Act::Terminal(TerminalAct::ToggleDefault), window, cx))),
                ),
        )
        .child(
            foot(palette)
                .child(div().flex_1())
                .child(
                    pill_button(palette, "sheet-cancel", None, "Cancel", false)
                        .on_click(cx.listener(|this, _, window, cx| this.run(Act::Sheet(SheetAct::Dismiss), window, cx))),
                )
                .child(
                    pill_button(palette, "sheet-submit", None, "Open", true)
                        .when(!can, |this| this.opacity(0.45))
                        .on_click(cx.listener(|this, _, window, cx| this.run(Act::Terminal(TerminalAct::Open), window, cx))),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chooser_names_one_folder_whole_and_several_by_their_last_part() {
        assert_eq!(subject(&["/work/api".to_string()]), "/work/api");
        assert_eq!(
            subject(&["/work/api.worktrees/api.fix".to_string(), "/work/web.worktrees/web.fix".to_string()]),
            "2 worktrees: api.fix, web.fix"
        );
    }
}

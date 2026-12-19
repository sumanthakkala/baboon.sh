//! The app's menu bar and the keys that go with it, and what happens when the app is asked
//! to quit: with files typed in and not saved, a question first, never a silent loss.
//!
//! The menus are kept by hand beside the keys bound here and the Shortcuts pane of Settings:
//! change one, change the others.

use crate::controls::pill_button;
use crate::icons::icon;
use crate::sheets::foot;
use crate::shell::{Act, Shell};
use crate::theme::pt;
use baboon_core::panes::Axis;
use gpui::{actions, div, prelude::*, AnyElement, App, Context, FontWeight, KeyBinding, Menu, MenuItem, Stateful, Window};

actions!(
    baboon,
    [
        Quit,
        HideApp,
        HideOthers,
        NewPod,
        NewProject,
        NewRepository,
        ExploreGitHub,
        BackUp,
        RestoreBackup,
        Shortcuts,
        OpenSpace,
        SplitRight,
        SplitDown,
        NextPane,
        PreviousPane,
        ClosePane,
        CloseEditorTab,
        NextEditorTab,
        PreviousEditorTab
    ]
);

/// What a key or a menu asks of the panes of the tab in front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneKey {
    Split(Axis),
    /// The pane after the focused one, or before it.
    Step(i64),
    Close,
    CloseTab,
    /// The tab after the one showing in the focused pane, or before it.
    StepTab(i64),
}

#[derive(Clone, Debug, PartialEq)]
pub enum QuitAct {
    /// Quit, asking first when something typed has not been saved.
    Ask,
    Cancel,
    Anyway,
}

pub fn bind(cx: &mut App) {
    let on = Some("Shell");
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", HideApp, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-n", NewPod, on),
        KeyBinding::new("cmd-shift-n", NewProject, on),
        KeyBinding::new("cmd-alt-n", NewRepository, on),
        KeyBinding::new("cmd-alt-o", ExploreGitHub, on),
        KeyBinding::new("cmd-/", Shortcuts, on),
        KeyBinding::new("cmd-shift-o", OpenSpace, on),
        KeyBinding::new("cmd-\\", SplitRight, on),
        KeyBinding::new("cmd-alt-\\", SplitDown, on),
        KeyBinding::new("cmd-alt-]", NextPane, on),
        KeyBinding::new("cmd-alt-[", PreviousPane, on),
        KeyBinding::new("cmd-ctrl-w", ClosePane, on),
        KeyBinding::new("cmd-w", CloseEditorTab, on),
        KeyBinding::new("cmd-alt-right", NextEditorTab, on),
        KeyBinding::new("cmd-alt-left", PreviousEditorTab, on),
        KeyBinding::new("cmd-alt-t", crate::shell::NextTheme, on),
    ]);
    // With no window to answer, these are the app's own.
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
}

/// What the Pets menu's two changing titles say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PetsMenu {
    pub any_backstage: bool,
    pub sounds: bool,
}

impl Default for PetsMenu {
    fn default() -> PetsMenu {
        PetsMenu { any_backstage: false, sounds: true }
    }
}

impl PetsMenu {
    pub fn stage_title(self) -> &'static str {
        if self.any_backstage {
            "Let Everyone Out"
        } else {
            "Send Everyone Backstage"
        }
    }

    pub fn sound_title(self) -> &'static str {
        if self.sounds {
            "Mute Pets"
        } else {
            "Let Pets Be Heard"
        }
    }
}

/// The menu bar.
pub fn menus() -> Vec<Menu> {
    menus_with(PetsMenu::default())
}

pub fn menus_with(pets: PetsMenu) -> Vec<Menu> {
    use crate::shell as keys;
    vec![
        Menu::new("Baboon.sh").items([
            MenuItem::action("Check for Updates…", keys::CheckForUpdates),
            MenuItem::separator(),
            MenuItem::action("Settings…", keys::ShowSettings),
            MenuItem::action("Keyboard Shortcuts", Shortcuts),
            MenuItem::separator(),
            MenuItem::action("Hide Baboon.sh", HideApp),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::separator(),
            MenuItem::action("Quit Baboon.sh", Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("New Pod…", NewPod),
            MenuItem::action("New Project…", NewProject),
            MenuItem::action("New Repository…", NewRepository),
            MenuItem::action("Explore GitHub…", ExploreGitHub),
            MenuItem::action("Open Folder as a Space…", OpenSpace),
            MenuItem::separator(),
            MenuItem::action("Back Up Baboon…", BackUp),
            MenuItem::action("Restore from Backup…", RestoreBackup),
            MenuItem::separator(),
            MenuItem::action("Save", keys::SaveFile),
            MenuItem::action("Jump to Anything…", keys::Jump),
        ]),
        Menu::new("Edit").items([MenuItem::action("Find", keys::Find)]),
        Menu::new("View").items([
            MenuItem::action("Refresh", keys::Reload),
            MenuItem::separator(),
            MenuItem::action("Pods", keys::Page1),
            MenuItem::action("Repositories", keys::Page2),
            MenuItem::action("Git Ops", keys::Page3),
            MenuItem::action("Silicon Burn", keys::Page4),
            MenuItem::separator(),
            MenuItem::action("Next Tab", keys::NextTab),
            MenuItem::action("Previous Tab", keys::PreviousTab),
            MenuItem::action("Close Tab", keys::CloseCurrentTab),
            MenuItem::separator(),
            MenuItem::action("Split Pane Right", SplitRight),
            MenuItem::action("Split Pane Down", SplitDown),
            MenuItem::action("Next Pane", NextPane),
            MenuItem::action("Previous Pane", PreviousPane),
            MenuItem::action("Close Pane", ClosePane),
            MenuItem::separator(),
            MenuItem::action("Close Editor Tab", CloseEditorTab),
            MenuItem::action("Next Editor Tab", NextEditorTab),
            MenuItem::action("Previous Editor Tab", PreviousEditorTab),
            MenuItem::separator(),
            MenuItem::action("Zoom In", keys::ZoomIn),
            MenuItem::action("Zoom Out", keys::ZoomOut),
            MenuItem::action("Actual Size", keys::ZoomReset),
            MenuItem::separator(),
            MenuItem::action("Next Favourite Theme", keys::NextTheme),
        ]),
        // The same actions as the pet dock, for when the dock is hidden. Window only: the
        // pets never visit the menu bar's status item.
        Menu::new("Pets").items([
            MenuItem::action(pets.stage_title(), keys::PetsStage),
            MenuItem::action("Call Pets Over", keys::PetsCallOver),
            MenuItem::action("Give a Treat", keys::PetsTreat),
            MenuItem::separator(),
            MenuItem::action(pets.sound_title(), keys::PetsSound),
            MenuItem::separator(),
            MenuItem::action("Manage Pets…", keys::ManagePets),
        ]),
    ]
}

/// The question's two lines: what is unsaved, then where and what quitting does to it.
pub fn unsaved_text(paths: &[String], home: &str) -> (String, String) {
    let name = |path: &str| path.rsplit('/').next().unwrap_or(path).to_string();
    let title = match paths {
        [one] => format!("{} has unsaved changes.", name(one)),
        many => format!("{} files have unsaved changes.", many.len()),
    };
    let short = |path: &String| match path.strip_prefix(home) {
        Some(rest) if !home.is_empty() && rest.starts_with('/') => format!("~{rest}"),
        _ => path.clone(),
    };
    let listed = paths.iter().map(short).collect::<Vec<_>>().join("\n");
    (title, format!("{listed}\n\nQuitting throws them away. ⌘S saves the file a pane is showing."))
}

impl Shell {
    /// The files typed in and not saved, in a stable order.
    pub fn unsaved_files(&self) -> Vec<String> {
        let mut paths: Vec<String> = self.files.edits.dirty_paths().iter().cloned().collect();
        paths.sort();
        paths
    }

    /// Whether the window may close now. With unsaved files it may not: the question is put
    /// instead, and Quit Anyway is what closes it.
    pub fn may_quit(&mut self, cx: &mut Context<Self>) -> bool {
        if self.quit_allowed {
            return true;
        }
        let unsaved = self.unsaved_files();
        if unsaved.is_empty() {
            return true;
        }
        self.quit_prompt = Some(unsaved);
        cx.notify();
        false
    }

    pub fn quit_act(&mut self, act: QuitAct, cx: &mut Context<Self>) {
        match act {
            // With the item in the menu bar, ⌘Q puts the window away and the app stays: the
            // panel's Quit is the one that ends it.
            QuitAct::Ask if self.menu_bar.installed => cx.hide(),
            QuitAct::Ask => {
                if self.may_quit(cx) {
                    self.quit_now(cx);
                }
            }
            QuitAct::Cancel => self.quit_prompt = None,
            QuitAct::Anyway => {
                self.quit_prompt = None;
                self.quit_allowed = true;
                self.quit_now(cx);
            }
        }
        cx.notify();
    }

    /// What was asked of the engine is done before the app goes, so the last selection and
    /// setting are in the state file.
    fn quit_now(&mut self, cx: &mut Context<Self>) {
        if let Some(store) = &self.store {
            store.drain(std::time::Duration::from_secs(2));
        }
        // Fan control is shut down before the app is gone: the helper gives back whatever is
        // held as soon as its connection closes.
        if let Some(mut worker) = self.pulse.fan_card.worker.take() {
            worker.shutdown();
        }
        if self.quits {
            cx.quit();
        }
    }

    pub fn pane_key(&mut self, key: PaneKey) {
        if self.selection.workbench.is_none() {
            return;
        }
        self.panes(|layout| match key {
            PaneKey::Split(axis) => {
                layout.split_pane(None, axis);
            }
            PaneKey::Step(by) => layout.focus_offset(by),
            PaneKey::Close => {
                layout.close_pane(None);
            }
            PaneKey::CloseTab => {
                layout.close_focused_tab();
            }
            PaneKey::StepTab(by) => layout.select_tab(by),
        });
    }
}

/// The window's answers to the menu bar's actions and their keys.
pub fn answer(root: Stateful<gpui::Div>, cx: &mut Context<Shell>) -> Stateful<gpui::Div> {
    use crate::backup_sheets::BackupAct;
    use crate::repo_sheets::RepoAct;
    let pane = |key: PaneKey| Act::PaneKey(key);
    root.on_action(cx.listener(|this, _: &Quit, window, cx| this.run(Act::Quit(QuitAct::Ask), window, cx)))
        .on_action(cx.listener(|this, _: &NewPod, window, cx| this.run(Act::Sheet(crate::sheets::SheetAct::NewPod(None)), window, cx)))
        .on_action(
            cx.listener(|this, _: &NewProject, window, cx| this.run(Act::Project(crate::project_sheet::ProjectAct::New), window, cx)),
        )
        .on_action(cx.listener(|this, _: &NewRepository, window, cx| this.run(Act::Repo(RepoAct::New), window, cx)))
        .on_action(cx.listener(|this, _: &ExploreGitHub, window, cx| this.run(Act::Repo(RepoAct::Explore), window, cx)))
        .on_action(cx.listener(|this, _: &BackUp, window, cx| this.run(Act::Backup(BackupAct::OpenBackup), window, cx)))
        .on_action(cx.listener(|this, _: &RestoreBackup, window, cx| this.run(Act::Backup(BackupAct::OpenRestore), window, cx)))
        .on_action(cx.listener(|this, _: &Shortcuts, window, cx| {
            let tab = Some(baboon_core::settings_catalog::Tab::Shortcuts);
            this.run(Act::Settings(crate::settings::SettingsAct::Open(tab)), window, cx)
        }))
        .on_action(
            cx.listener(|this, _: &OpenSpace, window, cx| this.run(Act::Grotto(crate::grotto::GrottoAct::ChooseFolders), window, cx)),
        )
        .on_action(cx.listener(move |this, _: &SplitRight, window, cx| this.run(pane(PaneKey::Split(Axis::Horizontal)), window, cx)))
        .on_action(cx.listener(move |this, _: &SplitDown, window, cx| this.run(pane(PaneKey::Split(Axis::Vertical)), window, cx)))
        .on_action(cx.listener(move |this, _: &NextPane, window, cx| this.run(pane(PaneKey::Step(1)), window, cx)))
        .on_action(cx.listener(move |this, _: &PreviousPane, window, cx| this.run(pane(PaneKey::Step(-1)), window, cx)))
        .on_action(cx.listener(move |this, _: &ClosePane, window, cx| this.run(pane(PaneKey::Close), window, cx)))
        .on_action(cx.listener(move |this, _: &CloseEditorTab, window, cx| this.run(pane(PaneKey::CloseTab), window, cx)))
        .on_action(cx.listener(move |this, _: &NextEditorTab, window, cx| this.run(pane(PaneKey::StepTab(1)), window, cx)))
        .on_action(cx.listener(move |this, _: &PreviousEditorTab, window, cx| this.run(pane(PaneKey::StepTab(-1)), window, cx)))
}

/// The question, over the dimmed window.
pub fn overlay(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let unsaved = shell.quit_prompt.as_ref()?;
    let palette = &shell.palette;
    let home = std::env::var("HOME").unwrap_or_default();
    let (title, detail) = unsaved_text(unsaved, &home);
    let mut lines = div().flex().flex_col().gap(pt(2.0)).text_size(pt(12.0)).text_color(palette.secondary());
    for line in detail.lines() {
        lines = lines.child(div().min_h(pt(8.0)).truncate().child(line.to_string()));
    }
    let card = crate::sheets::card(palette, "sheet-unsaved", 480.0)
        .child(
            div()
                .flex()
                .items_start()
                .gap(pt(12.0))
                .w_full()
                .p(pt(20.0))
                .child(div().pt(pt(3.0)).child(icon("warning").size(pt(18.0)).text_color(palette.orange())))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(pt(8.0))
                        .child(div().text_size(pt(15.0)).font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(lines),
                ),
        )
        .child(
            foot(palette)
                .child(div().flex_1())
                .child(
                    pill_button(palette, "quit-cancel", None, "Cancel", true)
                        .on_click(cx.listener(|this, _, window, cx| this.run(Act::Quit(QuitAct::Cancel), window, cx))),
                )
                .child(
                    pill_button(palette, "quit-anyway", None, "Quit Anyway", false)
                        .text_color(palette.red())
                        .on_click(cx.listener(|this, _, window, cx| this.run(Act::Quit(QuitAct::Anyway), window, cx))),
                ),
        );
    Some(
        div()
            .id("quit-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::black().opacity(if palette.dark { 0.45 } else { 0.25 }))
            .child(card)
            .into_any_element(),
    )
}

/// The window's close button asks the same question as Quit.
pub fn watch_close(window: &mut Window, cx: &mut Context<Shell>) {
    let this = cx.entity().downgrade();
    window.on_window_should_close(cx, move |_, cx| {
        this.update(cx, |shell, cx| {
            // The app lives on in the menu bar: the window is hidden, not closed, and comes
            // back as it was.
            if shell.menu_bar.installed {
                cx.hide();
                return false;
            }
            shell.may_quit(cx)
        })
        .unwrap_or(true)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pets_menu_says_what_its_items_would_do() {
        let named = |pets: PetsMenu| {
            let all = menus_with(pets);
            assert_eq!(all.last().map(|menu| menu.name.to_string()), Some("Pets".to_string()));
            (pets.stage_title(), pets.sound_title(), all.len())
        };
        assert_eq!(named(PetsMenu::default()), ("Send Everyone Backstage", "Mute Pets", 5));
        assert_eq!(named(PetsMenu { any_backstage: true, sounds: false }), ("Let Everyone Out", "Let Pets Be Heard", 5));
        assert_eq!(menus().len(), 5);
    }

    #[test]
    fn the_question_names_one_file_and_counts_several() {
        let (title, detail) = unsaved_text(&["/Users/someone/work/api/notes.md".to_string()], "/Users/someone");
        assert_eq!(title, "notes.md has unsaved changes.");
        assert!(detail.starts_with("~/work/api/notes.md\n\nQuitting throws them away."));
        let two = ["/Users/someone/a.rs".to_string(), "/elsewhere/b.rs".to_string()];
        let (title, detail) = unsaved_text(&two, "/Users/someone");
        assert_eq!(title, "2 files have unsaved changes.");
        assert!(detail.starts_with("~/a.rs\n/elsewhere/b.rs\n\n"));
    }

    #[test]
    fn every_menu_command_has_a_name_and_the_bar_has_the_five_menus() {
        let menus = menus();
        assert_eq!(menus.iter().map(|menu| menu.name.to_string()).collect::<Vec<_>>(), ["Baboon.sh", "File", "Edit", "View", "Pets"]);
        assert!(menus.iter().all(|menu| !menu.items.is_empty()));
    }
}

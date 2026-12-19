//! The Grotto: a stash of your own — a thread with yourself for notes, links, snippets,
//! pictures and files — and spaces, which are pods without a project.
//!
//! The stash is the user's data, not a cache: every change goes through the engine's one
//! store, on its worker, and the page draws the value handed back. Nothing of it is read
//! until the page is first shown.

use crate::controls::{card, empty_state, pill_button};
use crate::icons::icon;
use crate::input::{InputEvent, TextInput};
use crate::menu::MenuItem;
use crate::shell::{Act, Shell};
use crate::textarea::{Inks, TextArea};
use crate::theme::pt;
use crate::tip::Tipped;
use baboon_core::markdown_edit::Format;
use baboon_core::panes::Target;
use baboon_core::spaces::{Section, Space};
use baboon_core::stash::{Attachment, Kind, Message};
use gpui::Focusable;
use gpui::{div, img, prelude::*, AnyElement, Context, Div, Entity, FontWeight, MouseButton, SharedString, Subscription, Window};
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq)]
pub enum GrottoAct {
    Show(Section),
    /// Sends what is in the composer, or saves the message being edited.
    Send,
    Edit(Uuid),
    CancelEdit,
    Pin {
        id: Uuid,
        pinned: bool,
    },
    AskDelete(Uuid),
    Delete(Uuid),
    Menu(Uuid),
    /// Asks for files and attaches them to the draft.
    ChooseFiles,
    Attach(Vec<PathBuf>),
    Detach(Uuid),
    DismissProblem,
    OpenAttachment(Uuid),
    /// Asks for folders and opens them as a space.
    ChooseFolders,
    OpenFolders(Vec<String>),
    OpenSpace(Uuid),
    PinSpace {
        id: Uuid,
        pinned: bool,
    },
    Rename(Uuid),
    RemoveSpace(Uuid),
    SpaceMenu(Uuid),
    /// Keeps a finished note in the stash, whatever is being written in the composer.
    Keep(String),
    /// Keeps the text on the clipboard.
    StashClipboard,
    /// A format from the bar, on what is selected in the composer.
    Format(Format),
    /// Shows or hides the formatting bar.
    ToggleFormatting,
}

/// What the page draws, as the engine last handed it over.
#[derive(Clone, Default)]
pub struct GrottoBoard {
    pub section: Section,
    pub loaded: bool,
    pub messages: Vec<Message>,
    pub problem: Option<String>,
    pub draft: Vec<Attachment>,
    /// Where each attachment's copy is, by its id.
    pub files: std::collections::HashMap<Uuid, PathBuf>,
    pub spaces: Vec<Space>,
}

#[derive(Default)]
pub struct GrottoView {
    pub board: GrottoBoard,
    pub composer: Option<Entity<TextArea>>,
    /// The formatting bar is put away.
    pub plain: bool,
    /// The message the composer is editing rather than adding.
    pub editing: Option<Uuid>,
    /// The space whose name the composer's twin is taking.
    pub renaming: Option<Uuid>,
    pub rename: Option<Entity<TextInput>>,
    /// The quick note of the menu bar's panel.
    pub note: Option<Entity<TextInput>>,
    subscriptions: Vec<Subscription>,
    asked: bool,
    /// The clock the times are said against; a test fixes it.
    pub now: Option<f64>,
}

impl GrottoView {
    pub fn now(&self) -> f64 {
        self.now.unwrap_or_else(baboon_core::time::now_seconds)
    }
}

fn board(api: &mut baboon_server::api::Api) -> GrottoBoard {
    let now = baboon_core::time::now_seconds();
    let section = api.engine.grotto_settings().section;
    let spaces = api.engine.ordered_spaces();
    let Some(stash) = api.engine.stash.as_mut() else { return GrottoBoard { section, spaces, ..GrottoBoard::default() } };
    stash.load_if_needed(now);
    let files = stash
        .messages
        .iter()
        .flat_map(|message| &message.attachments)
        .chain(&stash.draft_attachments)
        .map(|attachment| (attachment.id, stash.path_of(attachment)))
        .collect();
    GrottoBoard {
        section,
        loaded: stash.loaded,
        messages: stash.messages.clone(),
        problem: stash.error_message.clone(),
        draft: stash.draft_attachments.clone(),
        files,
        spaces,
    }
}

impl Shell {
    /// Runs a change against the stash or the spaces, then draws what the engine holds.
    fn grotto_change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut baboon_server::api::Api) + Send + 'static) {
        self.ask_then(
            cx,
            move |api| {
                change(api);
                board(api)
            },
            |shell, board, cx| {
                shell.grotto.board = board;
                cx.notify();
            },
        );
    }

    /// The page came to the front: its fields are made and the stash is read, once.
    pub fn show_grotto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.grotto.composer.is_none() {
            let (hint, caret, selection) = (self.palette.tertiary(), self.palette.accent, self.palette.accent.opacity(0.3));
            let field = |placeholder: &str, rename: bool, shell: &mut Shell, cx: &mut Context<Shell>| {
                let input = cx.new(|cx| {
                    let mut input = TextInput::new(placeholder.to_string(), cx);
                    input.colors(hint, caret, selection);
                    input
                });
                let subscription = cx.subscribe_in(&input, window, move |this: &mut Shell, _, event: &InputEvent, window, cx| {
                    this.grotto_typed(rename, event, window, cx)
                });
                shell.grotto.subscriptions.push(subscription);
                input
            };
            let inks = Inks {
                placeholder: hint,
                caret,
                selection,
                accent: self.palette.accent,
                quiet: self.palette.tertiary(),
                code: self.palette.orange(),
                code_ground: self.palette.primary(0.07),
            };
            let composer = cx.new(|cx| {
                let mut area = TextArea::new("Message yourself", cx);
                area.inks = inks;
                area
            });
            let subscription = cx.subscribe_in(&composer, window, |this: &mut Shell, _, event: &InputEvent, window, cx| {
                this.grotto_typed(false, event, window, cx)
            });
            self.grotto.subscriptions.push(subscription);
            self.grotto.composer = Some(composer);
            self.grotto.rename = Some(field("Name", true, self, cx));
        }
        if !self.grotto.asked && self.has_engine() {
            self.grotto.asked = true;
            self.grotto_change(cx, |_| {});
        }
    }

    /// The menu bar's panel came to the Grotto: its note field is made and the stash read, once.
    pub(crate) fn show_grotto_in_panel(&mut self, cx: &mut Context<Self>) {
        if self.grotto.note.is_none() {
            let (hint, caret, selection) = (self.palette.tertiary(), self.palette.accent, self.palette.accent.opacity(0.3));
            let input = cx.new(|cx| {
                let mut input = TextInput::new("A quick note for the stash — Return keeps it", cx);
                input.colors(hint, caret, selection);
                input
            });
            // No window in this: the panel's window comes and goes, and keeping a note needs none.
            let subscription = cx.subscribe(&input, |this: &mut Shell, input, event: &InputEvent, cx| {
                if let InputEvent::Submitted(text) = event {
                    this.keep_in_stash(text.clone(), cx);
                    input.update(cx, |input, cx| input.set_text("", cx));
                }
            });
            self.grotto.subscriptions.push(subscription);
            self.grotto.note = Some(input);
        }
        if !self.grotto.asked && self.has_engine() {
            self.grotto.asked = true;
            self.grotto_change(cx, |_| {});
        }
    }

    /// A finished note into the stash; what is being written in the composer is put back after.
    pub(crate) fn keep_in_stash(&mut self, text: String, cx: &mut Context<Self>) {
        if text.trim().is_empty() {
            return;
        }
        self.grotto_change(cx, move |api| {
            if let Some(stash) = api.engine.stash.as_mut() {
                let draft = std::mem::replace(&mut stash.draft, text);
                let files = std::mem::take(&mut stash.draft_attachments);
                stash.send(baboon_core::time::now_seconds());
                stash.draft = draft;
                stash.draft_attachments = files;
            }
        });
    }

    fn grotto_typed(&mut self, rename: bool, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match (rename, event) {
            (false, InputEvent::Submitted(_)) => self.run(Act::Grotto(GrottoAct::Send), window, cx),
            (false, InputEvent::Cancelled) => self.run(Act::Grotto(GrottoAct::CancelEdit), window, cx),
            (true, InputEvent::Submitted(name)) => {
                if let Some(id) = self.grotto.renaming.take() {
                    let name = name.trim().to_string();
                    if !name.is_empty() {
                        self.grotto_change(cx, move |api| api.engine.rename_space(&id, &name));
                    }
                }
                cx.notify();
            }
            (true, InputEvent::Cancelled) => {
                self.grotto.renaming = None;
                cx.notify();
            }
            _ => {}
        }
    }

    fn composer_text(&self, cx: &Context<Self>) -> String {
        self.grotto.composer.as_ref().map(|input| input.read(cx).text().to_string()).unwrap_or_default()
    }

    fn set_composer(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(input) = self.grotto.composer.clone() {
            input.update(cx, |input, cx| input.set_text(text, cx));
        }
    }

    pub fn grotto_act(&mut self, act: GrottoAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            GrottoAct::Show(section) => {
                self.grotto.board.section = section;
                self.grotto_change(cx, move |api| api.engine.update_grotto_settings(|settings| settings.section = section));
            }
            GrottoAct::Send => {
                let text = self.composer_text(cx);
                self.set_composer("", cx);
                match self.grotto.editing.take() {
                    Some(id) => self.grotto_change(cx, move |api| {
                        if let Some(stash) = api.engine.stash.as_mut() {
                            stash.edit(&id, &text, baboon_core::time::now_seconds());
                        }
                    }),
                    None => self.grotto_change(cx, move |api| {
                        if let Some(stash) = api.engine.stash.as_mut() {
                            stash.draft = text;
                            stash.send(baboon_core::time::now_seconds());
                        }
                    }),
                }
            }
            GrottoAct::Edit(id) => {
                let Some(message) = self.grotto.board.messages.iter().find(|message| message.id == id) else { return };
                let text = message.text.clone();
                self.grotto.editing = Some(id);
                self.set_composer(&text, cx);
            }
            GrottoAct::CancelEdit => {
                if self.grotto.editing.take().is_some() {
                    self.set_composer("", cx);
                }
            }
            GrottoAct::Pin { id, pinned } => self.grotto_change(cx, move |api| {
                if let Some(stash) = api.engine.stash.as_mut() {
                    stash.set_pinned(&id, pinned);
                }
            }),
            GrottoAct::AskDelete(id) => {
                let items = vec![
                    MenuItem::Header("Delete this message? Its files go with it.".into()),
                    MenuItem::action("Delete Message", Act::Grotto(GrottoAct::Delete(id))),
                ];
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
            GrottoAct::Delete(id) => {
                if self.grotto.editing == Some(id) {
                    self.grotto.editing = None;
                    self.set_composer("", cx);
                }
                self.grotto_change(cx, move |api| {
                    if let Some(stash) = api.engine.stash.as_mut() {
                        stash.delete(&id);
                    }
                });
            }
            GrottoAct::Menu(id) => {
                let Some(message) = self.grotto.board.messages.iter().find(|message| message.id == id) else { return };
                let mut items = Vec::new();
                if !message.text.is_empty() {
                    items.push(MenuItem::action("Copy", Act::CopyText(message.text.clone())));
                    items.push(MenuItem::action("Edit Message", Act::Grotto(GrottoAct::Edit(id))));
                }
                items.push(MenuItem::action(
                    if message.pinned { "Unpin" } else { "Pin" },
                    Act::Grotto(GrottoAct::Pin { id, pinned: !message.pinned }),
                ));
                items.push(MenuItem::Separator);
                items.push(MenuItem::action("Delete Message…", Act::Grotto(GrottoAct::AskDelete(id))));
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
            GrottoAct::ChooseFiles => {
                let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
                    files: true,
                    directories: true,
                    multiple: true,
                    prompt: Some("Attach".into()),
                });
                cx.spawn_in(window, async move |this, cx| {
                    if let Ok(Ok(Some(paths))) = chosen.await {
                        let _ = this
                            .update_in(cx, |shell: &mut Shell, window, cx| shell.run(Act::Grotto(GrottoAct::Attach(paths)), window, cx));
                    }
                })
                .detach();
            }
            GrottoAct::Attach(paths) => self.grotto_change(cx, move |api| {
                if let Some(stash) = api.engine.stash.as_mut() {
                    stash.attach(&paths);
                }
            }),
            GrottoAct::Detach(id) => self.grotto_change(cx, move |api| {
                if let Some(stash) = api.engine.stash.as_mut() {
                    if let Some(attachment) = stash.draft_attachments.iter().find(|attachment| attachment.id == id).cloned() {
                        stash.remove_draft_attachment(&attachment);
                    }
                }
            }),
            GrottoAct::DismissProblem => {
                self.grotto.board.problem = None;
                self.grotto_change(cx, |api| {
                    if let Some(stash) = api.engine.stash.as_mut() {
                        stash.error_message = None;
                    }
                });
            }
            GrottoAct::OpenAttachment(id) => {
                if let Some(path) = self.grotto.board.files.get(&id) {
                    cx.open_url(&format!("file://{}", path.display()));
                }
            }
            GrottoAct::Keep(text) => self.keep_in_stash(text, cx),
            GrottoAct::Format(format) => {
                if let Some(area) = self.grotto.composer.clone() {
                    // The words stay selected and the caret stays in the box, as after a shortcut.
                    area.update(cx, |area, cx| area.format(format, cx));
                    let focus = area.read(cx).focus_handle(cx);
                    window.focus(&focus, cx);
                }
            }
            GrottoAct::ToggleFormatting => {
                self.grotto.plain = !self.grotto.plain;
                cx.notify();
            }
            GrottoAct::StashClipboard => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.keep_in_stash(text, cx);
                }
            }
            GrottoAct::ChooseFolders => {
                let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: true,
                    prompt: Some("Open".into()),
                });
                cx.spawn_in(window, async move |this, cx| {
                    if let Ok(Ok(Some(paths))) = chosen.await {
                        let folders = paths.iter().map(|path| path.to_string_lossy().into_owned()).collect();
                        let _ = this.update_in(cx, |shell: &mut Shell, window, cx| {
                            shell.run(Act::Grotto(GrottoAct::OpenFolders(folders)), window, cx)
                        });
                    }
                })
                .detach();
            }
            GrottoAct::OpenFolders(folders) => {
                self.ask_then(
                    cx,
                    move |api| {
                        let space = api.engine.open_space(&folders, None, baboon_core::time::now_seconds());
                        api.engine.refresh_space_folders();
                        (space.map(|space| space.id), board(api))
                    },
                    |shell, (opened, board), cx| {
                        shell.grotto.board = board;
                        if let Some(id) = opened {
                            shell.selection.activate_workbench(&Target::Space { id });
                            shell.keep_selection();
                        }
                        cx.notify();
                    },
                );
            }
            GrottoAct::OpenSpace(id) => {
                self.grotto_change(cx, move |api| {
                    api.engine.note_space_opened(&id, baboon_core::time::now_seconds());
                    api.engine.refresh_space_folders();
                });
                self.selection.activate_workbench(&Target::Space { id });
                self.keep_selection();
            }
            GrottoAct::PinSpace { id, pinned } => self.grotto_change(cx, move |api| api.engine.set_space_pinned(&id, pinned)),
            GrottoAct::Rename(id) => {
                let Some(space) = self.grotto.board.spaces.iter().find(|space| space.id == id) else { return };
                let name = space.name.clone();
                self.grotto.renaming = Some(id);
                if let Some(input) = self.grotto.rename.clone() {
                    input.update(cx, |input, cx| input.set_text(&name, cx));
                    window.focus(&input.focus_handle(cx), cx);
                }
            }
            GrottoAct::RemoveSpace(id) => {
                // The tab goes with the space; the folders are the user's and stay.
                self.selection.close_tab(&Target::Space { id });
                self.keep_selection();
                self.grotto_change(cx, move |api| api.engine.remove_space(&id));
            }
            GrottoAct::SpaceMenu(id) => {
                let Some(space) = self.grotto.board.spaces.iter().find(|space| space.id == id) else { return };
                let items = vec![
                    MenuItem::action("Open", Act::Grotto(GrottoAct::OpenSpace(id))),
                    MenuItem::action(
                        if space.pinned { "Unpin" } else { "Pin" },
                        Act::Grotto(GrottoAct::PinSpace { id, pinned: !space.pinned }),
                    ),
                    MenuItem::action("Rename…", Act::Grotto(GrottoAct::Rename(id))),
                    MenuItem::Separator,
                    MenuItem::Header("Removing a space leaves its folders alone.".into()),
                    MenuItem::action("Remove Space", Act::Grotto(GrottoAct::RemoveSpace(id))),
                ];
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
        }
        cx.notify();
    }
}

// MARK: Drawing

fn sidebar(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let board = &shell.grotto.board;
    let row = |id: String, glyph: &'static str, title: String, count: Option<usize>, selected: bool, indent: bool| {
        div()
            .id(SharedString::from(id))
            .flex()
            .items_center()
            .gap(pt(8.0))
            .w_full()
            .h(pt(30.0))
            .pl(pt(if indent { 20.0 } else { 8.0 }))
            .pr(pt(8.0))
            .rounded(pt(7.0))
            .cursor_pointer()
            .when(selected, |this| this.bg(palette.accent.opacity(0.16)))
            .when(!selected, |this| this.hover(|style| style.bg(palette.primary(0.06))))
            .child(icon(glyph).size(pt(13.0)).text_color(if selected { palette.accent } else { palette.secondary() }))
            .child(div().flex_1().min_w_0().truncate().child(title))
            .children(count.map(|count| div().flex_none().text_size(pt(11.0)).text_color(palette.tertiary()).child(count.to_string())))
    };
    let act = |act: GrottoAct| {
        cx.listener(move |this: &mut Shell, _: &gpui::ClickEvent, window, cx| this.run(Act::Grotto(act.clone()), window, cx))
    };
    let mut list = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(pt(2.0))
        .w(pt(250.0))
        .h_full()
        .p(pt(10.0))
        .border_r_1()
        .border_color(palette.primary(0.08))
        .child(
            div()
                .flex()
                .flex_col()
                .px(pt(8.0))
                .pb(pt(8.0))
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Grotto"))
                .child(div().text_size(pt(11.0)).text_color(palette.secondary()).child("Yours alone — no project needed")),
        )
        .child(
            row(
                "grotto-stash".into(),
                "cave",
                "Stash".into(),
                board.loaded.then_some(board.messages.len()),
                board.section == Section::Stash,
                false,
            )
            .on_click(act(GrottoAct::Show(Section::Stash))),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(6.0))
                .px(pt(8.0))
                .pt(pt(12.0))
                .pb(pt(3.0))
                .text_size(pt(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.tertiary())
                .child("SPACES")
                .when(!board.spaces.is_empty(), |this| this.child(board.spaces.len().to_string())),
        )
        .child(
            row("grotto-spaces".into(), "grid", "All Spaces".into(), None, board.section == Section::Spaces, true)
                .on_click(act(GrottoAct::Show(Section::Spaces))),
        );
    for space in &board.spaces {
        let id = space.id;
        list = list.child(
            row(format!("grotto-space-{id}"), if space.pinned { "pin" } else { "folder" }, space.name.clone(), None, false, true)
                .on_click(act(GrottoAct::OpenSpace(id)))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, window, cx| this.run(Act::Grotto(GrottoAct::SpaceMenu(id)), window, cx)),
                ),
        );
    }
    list.child(
        row("grotto-open-folder".into(), "folder-plus", "Open Folder…".into(), None, false, true).on_click(act(GrottoAct::ChooseFolders)),
    )
}

/// A path with the home folder said as `~`.
fn abbreviated(path: &str) -> String {
    match std::env::var("HOME").ok().filter(|home| !home.is_empty() && path.starts_with(home.as_str())) {
        Some(home) => format!("~{}", &path[home.len()..]),
        None => path.to_string(),
    }
}

fn size(bytes: u64) -> String {
    match bytes {
        0..=999 => format!("{bytes} B"),
        1_000..=999_999 => format!("{:.0} KB", bytes as f64 / 1_000.0),
        1_000_000..=999_999_999 => format!("{:.1} MB", bytes as f64 / 1_000_000.0),
        _ => format!("{:.1} GB", bytes as f64 / 1_000_000_000.0),
    }
}

fn attachment(shell: &Shell, attachment: &Attachment, removable: bool, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let id = attachment.id;
    let open = cx.listener(move |this: &mut Shell, _: &gpui::ClickEvent, window, cx| {
        this.run(Act::Grotto(GrottoAct::OpenAttachment(id)), window, cx)
    });
    let path = shell.grotto.board.files.get(&id);
    if let (true, Some(path), false) = (attachment.is_image(), path, removable) {
        // A picture at its own shape, no taller than a third of a page.
        let (width, height) = (attachment.width.unwrap_or(4) as f32, attachment.height.unwrap_or(3) as f32);
        let scale = (360.0 / width).min(240.0 / height).min(1.0);
        return div()
            .id(SharedString::from(format!("stash-image-{id}")))
            .flex_none()
            .w(pt(width * scale))
            .h(pt(height * scale))
            .rounded(pt(8.0))
            .overflow_hidden()
            .border_1()
            .border_color(palette.primary(0.1))
            .cursor_pointer()
            .child(img(path.clone()).size_full())
            .on_click(open)
            .into_any_element();
    }
    let glyph = match attachment.kind {
        Kind::Image => "photo",
        Kind::File => "file",
        Kind::Folder => "folder",
    };
    let mut chip = div()
        .id(SharedString::from(format!("stash-file-{id}")))
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(8.0))
        .max_w(pt(320.0))
        .px(pt(10.0))
        .py(pt(7.0))
        .rounded(pt(8.0))
        .border_1()
        .border_color(palette.primary(0.1))
        .bg(palette.primary(0.04))
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.08)))
        .child(icon(glyph).size(pt(15.0)).text_color(palette.accent))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(div().truncate().text_size(pt(12.5)).font_weight(FontWeight::MEDIUM).child(attachment.name.clone()))
                .child(div().text_size(pt(10.5)).text_color(palette.tertiary()).child(size(attachment.byte_count))),
        )
        .on_click(open);
    if removable {
        chip = chip.child(
            div()
                .id(SharedString::from(format!("stash-detach-{id}")))
                .cursor_pointer()
                .child(icon("x").size(pt(11.0)).text_color(palette.secondary()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.run(Act::Grotto(GrottoAct::Detach(id)), window, cx)
                })),
        );
    }
    chip.into_any_element()
}

fn message_row(shell: &Shell, message: &Message, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let id = message.id;
    let mut body = div().flex().flex_col().flex_1().min_w_0().gap(pt(5.0));
    let mut head = div()
        .flex()
        .items_center()
        .gap(pt(7.0))
        .text_size(pt(11.0))
        .text_color(palette.tertiary())
        .child(baboon_core::usage::format::time(message.date));
    if message.pinned {
        head = head.child(
            div()
                .flex()
                .items_center()
                .gap(pt(3.0))
                .text_color(palette.orange())
                .child(icon("pin").size(pt(10.0)).text_color(palette.orange()))
                .child("Pinned"),
        );
    }
    if message.edited_at.is_some() {
        head = head.child("(edited)");
    }
    body = body.child(head);
    if !message.text.is_empty() {
        let mut text = div().flex().flex_col().w_full().text_size(pt(13.5));
        for block in crate::markdown::blocks(&message.text) {
            text = text.child(crate::markdown::block(palette, &block));
        }
        body = body.child(text);
    }
    if !message.attachments.is_empty() {
        let mut files = div().flex().flex_wrap().gap(pt(8.0));
        for each in &message.attachments {
            files = files.child(attachment(shell, each, false, cx));
        }
        body = body.child(files);
    }
    div()
        .id(SharedString::from(format!("stash-message-{id}")))
        .flex()
        .gap(pt(10.0))
        .w_full()
        .px(pt(12.0))
        .py(pt(7.0))
        .rounded(pt(8.0))
        .when(shell.grotto.editing == Some(id), |this| this.bg(palette.accent.opacity(0.1)))
        .hover(|style| style.bg(palette.primary(0.04)))
        .child(
            div()
                .flex_none()
                .mt(pt(2.0))
                .size(pt(26.0))
                .rounded(pt(7.0))
                .bg(palette.accent.opacity(0.22))
                .flex()
                .items_center()
                .justify_center()
                .child(icon("person").size(pt(14.0)).text_color(palette.accent)),
        )
        .child(body)
        .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, window, cx| this.run(Act::Grotto(GrottoAct::Menu(id)), window, cx)))
        .into_any_element()
}

fn stash_page(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.grotto;
    let board = &view.board;
    let calendar = baboon_core::usage::Calendar::Local;
    let query = shell.search.trim().to_string();
    let shown: Vec<&Message> = board.messages.iter().filter(|message| message.matches(&query)).collect();
    let head = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(8.0))
        .w_full()
        .h(pt(52.0))
        .px(pt(20.0))
        .border_b_1()
        .border_color(palette.primary(0.08))
        .child(div().text_size(pt(15.0)).font_weight(FontWeight::SEMIBOLD).child("Stash"))
        .child(div().text_size(pt(13.0)).text_color(palette.secondary()).child("(you)"))
        .child(div().flex_1())
        .child(div().text_size(pt(11.0)).text_color(palette.tertiary()).child(if query.is_empty() {
            format!("{} message{}", board.messages.len(), if board.messages.len() == 1 { "" } else { "s" })
        } else {
            format!("{} of {} match “{query}”", shown.len(), board.messages.len())
        }));
    let mut thread = div().flex().flex_col().w_full().max_w(pt(860.0)).mx_auto().px(pt(12.0)).py(pt(12.0));
    if board.messages.is_empty() {
        thread = thread.child(empty_state(
            palette,
            "cave",
            "This is your space.",
            "Keep what you would otherwise paste somewhere to remember: notes, links, snippets, pictures and files. Nothing here leaves this Mac.",
            None,
        ));
    }
    let mut day = f64::NAN;
    for message in &shown {
        let start = calendar.start_of_day(message.date);
        if start != day {
            day = start;
            thread = thread.child(
                div()
                    .flex()
                    .items_center()
                    .gap(pt(10.0))
                    .w_full()
                    .py(pt(8.0))
                    .child(div().flex_1().h(gpui::px(1.0)).bg(palette.primary(0.08)))
                    .child(
                        div()
                            .text_size(pt(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.secondary())
                            .child(baboon_core::usage::format::day(message.date, view.now(), calendar)),
                    )
                    .child(div().flex_1().h(gpui::px(1.0)).bg(palette.primary(0.08))),
            );
        }
        thread = thread.child(message_row(shell, message, cx));
    }
    let mut composer =
        div().flex().flex_col().flex_none().gap(pt(6.0)).w_full().max_w(pt(860.0)).mx_auto().px(pt(24.0)).pb(pt(14.0)).pt(pt(6.0));
    if let Some(problem) = &board.problem {
        composer = composer.child(
            div()
                .flex()
                .items_center()
                .gap(pt(8.0))
                .px(pt(10.0))
                .py(pt(6.0))
                .rounded(pt(7.0))
                .bg(palette.red().opacity(0.12))
                .text_size(pt(12.0))
                .child(icon("warning").size(pt(12.0)).text_color(palette.red()))
                .child(div().flex_1().child(problem.clone()))
                .child(
                    div()
                        .id("stash-dismiss")
                        .cursor_pointer()
                        .text_color(palette.accent)
                        .child("Dismiss")
                        .on_click(cx.listener(|this, _, window, cx| this.run(Act::Grotto(GrottoAct::DismissProblem), window, cx))),
                ),
        );
    }
    if view.editing.is_some() {
        composer = composer
            .child(div().text_size(pt(11.0)).text_color(palette.accent).child("Editing a message · Return to save · Escape to cancel"));
    }
    if !board.draft.is_empty() {
        let mut files = div().flex().flex_wrap().gap(pt(8.0));
        for each in &board.draft {
            files = files.child(attachment(shell, each, true, cx));
        }
        composer = composer.child(files);
    }
    let tool = |id: &'static str, glyph: &'static str, help: String, on: bool, act: GrottoAct, cx: &mut Context<Shell>| {
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(pt(24.0))
            .rounded(pt(6.0))
            .cursor_pointer()
            .when(on, |this| this.bg(palette.primary(0.1)))
            .hover(|style| style.bg(palette.primary(0.08)))
            .child(icon(glyph).size(pt(13.0)).text_color(if on { palette.text() } else { palette.secondary() }))
            .tip(palette, help)
            .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Grotto(act.clone()), window, cx)))
    };
    let rule = || div().flex_none().w(gpui::px(1.0)).h(pt(14.0)).mx(pt(5.0)).bg(palette.primary(0.14));
    let mut field = div()
        .flex()
        .flex_col()
        .w_full()
        .rounded(pt(10.0))
        .border_1()
        .border_color(palette.primary(0.14))
        .bg(palette.surface)
        .overflow_hidden();
    if !view.plain {
        // Slack's bar: the formats in their groups, each on its shortcut.
        let groups: [&[Format]; 5] = [
            &[Format::Bold, Format::Italic, Format::Strikethrough],
            &[Format::Link],
            &[Format::OrderedList, Format::BulletList],
            &[Format::Quote],
            &[Format::Code, Format::CodeBlock],
        ];
        let mut bar = div().flex().items_center().gap(pt(2.0)).px(pt(8.0)).py(pt(4.0)).bg(palette.primary(0.035));
        for (index, group) in groups.iter().enumerate() {
            if index > 0 {
                bar = bar.child(rule());
            }
            for format in group.iter().copied() {
                let (id, glyph) = match format {
                    Format::Bold => ("stash-format-bold", "bold"),
                    Format::Italic => ("stash-format-italic", "italic"),
                    Format::Strikethrough => ("stash-format-strike", "strikethrough"),
                    Format::Link => ("stash-format-link", "link"),
                    Format::OrderedList => ("stash-format-numbers", "list-number"),
                    Format::BulletList => ("stash-format-bullets", "list-bullet"),
                    Format::Quote => ("stash-format-quote", "quote"),
                    Format::Code => ("stash-format-code", "code"),
                    Format::CodeBlock => ("stash-format-block", "code-block"),
                };
                let help = format!("{} ({})", format.title(), format.shortcut());
                bar = bar.child(tool(id, glyph, help, false, GrottoAct::Format(format), cx));
            }
        }
        field = field.child(bar);
    }
    field = field
        .children(
            view.composer
                .clone()
                .map(|input| div().flex().w_full().min_w_0().px(pt(12.0)).pt(pt(8.0)).pb(pt(4.0)).text_size(pt(13.5)).child(input)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(2.0))
                .px(pt(8.0))
                .pb(pt(6.0))
                .child(tool("stash-attach", "plus", "Attach files or folders".into(), false, GrottoAct::ChooseFiles, cx))
                .child(tool(
                    "stash-formatting",
                    "textformat",
                    if view.plain { "Show formatting" } else { "Hide formatting" }.into(),
                    !view.plain,
                    GrottoAct::ToggleFormatting,
                    cx,
                ))
                .child(rule())
                .child(tool(
                    "stash-clipboard",
                    "clipboard",
                    "Stash what is on the clipboard now, as a message of its own".into(),
                    false,
                    GrottoAct::StashClipboard,
                    cx,
                ))
                .child(div().flex_1())
                .child(
                    pill_button(palette, "stash-send", Some("arrow-up"), if view.editing.is_some() { "Save" } else { "Send" }, true)
                        .tip(palette, "Send (Return · Shift-Return for a new line)")
                        .on_click(cx.listener(|this, _, window, cx| this.run(Act::Grotto(GrottoAct::Send), window, cx))),
                ),
        );
    composer = composer.child(field);
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .h_full()
        .child(head)
        .child(div().id("stash-thread").flex_1().min_h_0().w_full().overflow_y_scroll().child(thread))
        .child(composer)
}

fn spaces_page(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.grotto;
    let board = &view.board;
    let mut body = div().flex().flex_col().gap(pt(16.0)).w_full().max_w(pt(980.0)).mx_auto().px(pt(24.0)).py(pt(20.0));
    body = body.child(
        div().flex().gap(pt(12.0)).child(
            card(palette, 12.0)
                .id("spaces-open-folder")
                .flex()
                .items_center()
                .gap(pt(12.0))
                .w(pt(320.0))
                .p(pt(14.0))
                .cursor_pointer()
                .hover(|style| style.bg(palette.primary(0.05)))
                .child(icon("folder-plus").size(pt(22.0)).text_color(palette.accent))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child("Open Folder…"))
                        .child(div().text_size(pt(11.5)).text_color(palette.secondary()).child("Any folder, or several, as a space")),
                )
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::Grotto(GrottoAct::ChooseFolders), window, cx))),
        ),
    );
    if board.spaces.is_empty() {
        return div().flex().flex_col().flex_1().min_w_0().h_full().child(body.child(empty_state(
            palette,
            "cave",
            "No spaces yet",
            "A space is a place of your own to work in: a notes folder, a scratch project, your dotfiles. It opens as a tab, like a pod: agents, terminals and files, with no project around it.",
            None,
        )));
    }
    body = body.child(div().text_size(pt(10.5)).font_weight(FontWeight::SEMIBOLD).text_color(palette.tertiary()).child("RECENT"));
    let mut grid = div().flex().flex_wrap().gap(pt(12.0)).w_full();
    for space in &board.spaces {
        let id = space.id;
        let opened = space.opened_at.map(|at| match crate::graph::ago(view.now() as i64, at as i64).as_str() {
            "now" => "opened just now".to_string(),
            other => format!("opened {other} ago"),
        });
        let name: AnyElement = match (&view.rename, view.renaming == Some(id)) {
            (Some(input), true) => div()
                .flex_1()
                .min_w_0()
                .px(pt(6.0))
                .rounded(pt(5.0))
                .border_1()
                .border_color(palette.accent.opacity(0.6))
                .child(input.clone())
                .into_any_element(),
            _ => div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(pt(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(space.name.clone())
                .into_any_element(),
        };
        let mut folders = div().flex().flex_col().gap(pt(2.0)).text_size(pt(11.5)).text_color(palette.secondary());
        for folder in space.folders.iter().take(3) {
            folders = folders.child(div().truncate().font_family("Menlo").child(abbreviated(folder)));
        }
        if space.folders.len() > 3 {
            folders = folders.child(format!("+{} more", space.folders.len() - 3));
        }
        grid = grid.child(
            card(palette, 12.0)
                .id(SharedString::from(format!("space-card-{id}")))
                .flex()
                .flex_col()
                .gap(pt(8.0))
                .w(pt(300.0))
                .p(pt(14.0))
                .cursor_pointer()
                .hover(|style| style.bg(palette.primary(0.04)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(pt(8.0))
                        .child(icon(if space.pinned { "pin" } else { "folder" }).size(pt(14.0)).text_color(palette.accent))
                        .child(name),
                )
                .child(folders)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .child(div().flex_1().text_size(pt(11.0)).text_color(palette.tertiary()).children(opened))
                        .child(pill_button(palette, format!("space-open-{id}"), None, "Open", true).on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.run(Act::Grotto(GrottoAct::OpenSpace(id)), window, cx)
                            },
                        ))),
                )
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Grotto(GrottoAct::OpenSpace(id)), window, cx)))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, window, cx| this.run(Act::Grotto(GrottoAct::SpaceMenu(id)), window, cx)),
                ),
        );
    }
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .h_full()
        .child(div().id("spaces-scroll").size_full().overflow_y_scroll().child(body.child(grid)))
}

/// What a message says in one line: its first line with words on it (not a code fence's
/// opening), else the names of its files.
pub fn summary(message: &Message) -> String {
    let line = message.text.lines().map(str::trim).find(|line| !line.is_empty() && !line.starts_with("```"));
    if let Some(line) = line {
        return line.to_string();
    }
    match message.attachments.as_slice() {
        [] => String::new(),
        [only] => only.name.clone(),
        [first, rest @ ..] => format!("{} +{}", first.name, rest.len()),
    }
}

/// The Grotto at the menu bar panel's width: the clipboard or a quick note into the stash, the
/// latest of the stash to copy back, and the spaces to open.
pub(crate) fn menu_bar_section(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    use crate::menubar::{click, section_label, wide_button, MenuBarAct};
    use crate::tip::Tipped;
    let palette = &shell.palette;
    let view = &shell.grotto;
    let board = &view.board;
    let mut body = div().flex().flex_col().gap(pt(8.0)).p(pt(12.0));
    body = body.child(
        div()
            .flex()
            .gap(pt(8.0))
            .child(
                wide_button("bar-grotto-clipboard", "clipboard", "Stash the Clipboard", palette.accent)
                    .on_click(click(Act::Grotto(GrottoAct::StashClipboard), cx)),
            )
            .child(
                wide_button("bar-grotto-folder", "folder", "Open Folder…", palette.secondary())
                    .on_click(click(Act::MenuBar(MenuBarAct::OpenFolder), cx)),
            ),
    );
    if let Some(note) = &view.note {
        let keep = note.clone();
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(pt(6.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(pt(26.0))
                        .flex()
                        .items_center()
                        .px(pt(8.0))
                        .rounded(pt(6.0))
                        .border_1()
                        .border_color(palette.primary(0.14))
                        .text_size(pt(12.5))
                        .child(note.clone()),
                )
                .child(
                    crate::controls::icon_button(palette, "bar-grotto-keep", "send", 12.0).tip(palette, "Keep it in the stash").on_click(
                        cx.listener(move |this, _, _, cx| {
                            let text = keep.read(cx).text().to_string();
                            keep.update(cx, |input, cx| input.set_text("", cx));
                            this.keep_in_stash(text, cx);
                        }),
                    ),
                ),
        );
    }
    if let Some(problem) = &board.problem {
        body = body.child(div().text_size(pt(12.0)).text_color(palette.red()).child(problem.clone()));
    }
    let recent: Vec<&Message> = board.messages.iter().rev().take(5).collect();
    if !recent.is_empty() {
        let mut rows = div().flex().flex_col().gap(pt(2.0));
        for message in recent {
            let glyph = match message.attachments.first() {
                None => "file-text",
                Some(file) if file.is_image() => "photo",
                Some(_) => "file",
            };
            let age = crate::graph::ago(view.now() as i64, message.date as i64);
            rows = rows.child(
                div()
                    .id(SharedString::from(format!("bar-stash-{}", message.id)))
                    .flex()
                    .items_center()
                    .gap(pt(8.0))
                    .h(pt(26.0))
                    .px(pt(8.0))
                    .rounded(pt(6.0))
                    .text_size(pt(12.5))
                    .cursor_pointer()
                    .hover(|style| style.bg(palette.primary(0.07)))
                    .child(icon(glyph).flex_none().size(pt(12.0)).text_color(palette.secondary()))
                    .child(div().flex_1().min_w_0().truncate().child(summary(message)))
                    .child(div().flex_none().text_size(pt(11.0)).text_color(palette.secondary()).child(age))
                    .tip(palette, "Copy it back to the clipboard")
                    .on_click(click(Act::CopyText(message.text.clone()), cx)),
            );
        }
        body = body.child(section_label(palette, "inbox", "Stash", "latest first · click to copy").px(pt(0.0))).child(rows).child(
            div()
                .id("bar-grotto-open-stash")
                .text_size(pt(12.5))
                .text_color(palette.accent)
                .cursor_pointer()
                .child("Open the Stash")
                .on_click(click(Act::MenuBar(MenuBarAct::ShowGrotto(Section::Stash)), cx)),
        );
    }
    if !board.spaces.is_empty() {
        let mut rows = div().flex().flex_col().gap(pt(2.0));
        for space in board.spaces.iter().take(6) {
            let folders = match space.folders.as_slice() {
                [only] => abbreviated(only),
                folders => format!("{} folders", folders.len()),
            };
            rows = rows.child(
                div()
                    .id(SharedString::from(format!("bar-space-{}", space.id)))
                    .flex()
                    .items_center()
                    .gap(pt(8.0))
                    .h(pt(26.0))
                    .px(pt(8.0))
                    .rounded(pt(6.0))
                    .text_size(pt(12.5))
                    .cursor_pointer()
                    .hover(|style| style.bg(palette.primary(0.07)))
                    .child(icon(if space.pinned { "pin" } else { "folder" }).flex_none().size(pt(12.0)).text_color(palette.secondary()))
                    .child(div().flex_none().max_w(gpui::relative(0.5)).truncate().child(space.name.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(pt(11.0))
                            .font_family("Menlo")
                            .text_color(palette.tertiary())
                            .child(folders),
                    )
                    .on_click(click(Act::Grotto(GrottoAct::OpenSpace(space.id)), cx)),
            );
        }
        body = body.child(section_label(palette, "grid", "Spaces", "").px(pt(0.0))).child(rows);
    }
    body.into_any_element()
}

pub fn page(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let content = match shell.grotto.board.section {
        Section::Stash => stash_page(shell, cx),
        Section::Spaces => spaces_page(shell, cx),
    };
    div().flex().size_full().child(sidebar(shell, cx)).child(content)
}

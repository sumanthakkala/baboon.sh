//! The Grotto: a stash of your own — a thread with yourself for notes, links, snippets,
//! pictures and files — and spaces, which are pods without a project.
//!
//! The stash is the user's data, not a cache: every change goes through the engine's one
//! store, on its worker, and the page draws the value handed back. Nothing of it is read
//! until the page is first shown.

use crate::controls::{card, count_pill, empty_state, head_titles, icon_button, page_head, pill_button, selection, selection_edge};
use crate::icons::icon;
use crate::input::{InputEvent, TextInput};
use crate::menu::MenuItem;
use crate::page_type::PageType;
use crate::shell::{Act, Shell};
use crate::stash_thumbs::Thumbnails;
use crate::textarea::AreaEvent;
use crate::textarea::{Inks, TextArea};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::markdown_edit::Format;
use baboon_core::panes::Target;
use baboon_core::spaces::{Section, Space};
use baboon_core::stash::{Attachment, Kind, Message, ThreadRow, THREAD_PAGE};
use baboon_core::window::MainView;
use gpui::Focusable;
use gpui::{div, img, prelude::*, AnyElement, Context, Div, Entity, FontWeight, MouseButton, SharedString, Stateful, Subscription, Window};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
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
    /// The New Space sheet: a name, and the folders it opens.
    NewSpace,
    /// Asks for folders for the space being set up.
    NewSpaceChoose,
    NewSpaceFolders(Vec<String>),
    NewSpaceLeaveOut(String),
    NewSpaceCreate,
    NewSpaceCancel,
    /// Asks for folders and adds them to a space that exists.
    ChooseFoldersFor(Uuid),
    AddFolders {
        id: Uuid,
        folders: Vec<String>,
    },
    /// Takes a folder out of a space; the folder itself is not touched, and the last one stays.
    TakeOut {
        id: Uuid,
        path: String,
    },
    RemoveSpace(Uuid),
    SpaceMenu(Uuid),
    /// Keeps a finished note in the stash, whatever is being written in the composer.
    Keep(String),
    /// Keeps the text on the clipboard.
    StashClipboard,
    /// Stashes a pasted picture's bytes, already a PNG, with the draft.
    AttachPicture(Vec<u8>),
    /// Lays out another page of earlier messages.
    ShowEarlier,
    /// Shows the pinned messages only, or every message again.
    TogglePinnedOnly,
    /// Puts a message back on the clipboard: its words, and its files as files.
    Copy(Uuid),
    CopyTextOnly(Uuid),
    /// Shows a message's first file in the Finder.
    Reveal(Uuid),
    /// An attachment's own menu.
    AttachmentMenu(Uuid),
    /// Asks where, then saves a copy of an attachment there.
    SaveAs(Uuid),
    SaveTo {
        id: Uuid,
        path: PathBuf,
    },
    /// Edits the latest message that has words (Up in an empty box).
    EditLast,
    /// The head's More menu.
    HeadMenu,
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
    /// The stash's own folder.
    pub folder: PathBuf,
}

/// A space being set up: what it will be called and what it opens.
pub struct NewSpace {
    pub name: Entity<TextInput>,
    pub folders: Vec<String>,
    _subscription: Subscription,
}

#[derive(Default)]
pub struct GrottoView {
    pub board: GrottoBoard,
    pub new_space: Option<NewSpace>,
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
    /// The thread's scroll: it opens at the newest message and follows what is sent.
    pub scroll: gpui::ScrollHandle,
    /// The newest message the thread was last scrolled to.
    newest: Option<Uuid>,
    /// Only the pinned messages are listed.
    pub pinned_only: bool,
    /// Messages laid out beyond the first page.
    pub earlier: usize,
    /// The message whose Copy was just pressed: its button shows a tick for a moment.
    pub copied: Option<Uuid>,
    /// Something was just kept from the menu bar (the clipboard, a quick note): its button says
    /// "Stashed" for a moment. The count is which flash it was, so an older one ends no newer one.
    pub stashed: Option<u64>,
    /// Files and pictures on their way into the draft: copied in off the window, as many as are
    /// still going. While any are, the draft shows a spinner and Send waits.
    pub importing: usize,
    /// Whose stash this is: the account's full name, set by the app itself
    /// (`system::account_name`); empty under test, where the rows say "You".
    pub who: String,
    /// The stash's own search field, made with the page's other fields; the top bar has no
    /// filter on this page. What is typed in it filters as it changes.
    pub query: Option<Entity<TextInput>>,
    pub query_text: String,
    /// Hands files to a drag out of the app: AppKit's dragging session in the app
    /// (`drag_native::begin`, set in `main`), a stand-in under test, nothing otherwise.
    #[allow(clippy::type_complexity)]
    pub drag_out: Option<Rc<dyn Fn(&[PathBuf]) -> bool>>,
    /// A stashed file or picture pressed and not yet let go: which, and where the press began.
    pub pressed: Option<(Uuid, gpui::Point<gpui::Pixels>)>,
    /// Decoded thumbnails of the pictures in view; see `stash_thumbs`.
    pub thumbs: Rc<RefCell<Thumbnails>>,
    /// Whether files go on the system's clipboard as files; only the app itself turns this on.
    pub native_clipboard: bool,
    /// What was put on the clipboard, the latest last: the words and the files. A test reads it.
    pub handed_back: Vec<(String, Vec<PathBuf>)>,
}

impl GrottoView {
    /// The name on your messages: the account's, or "You" where it is not known.
    pub fn name(&self) -> String {
        if self.who.trim().is_empty() {
            "You".to_string()
        } else {
            self.who.trim().to_string()
        }
    }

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
        folder: stash.store.directory.clone(),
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
    pub(crate) fn grotto_change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut baboon_server::api::Api) + Send + 'static) {
        self.ask_then(
            cx,
            move |api| {
                change(api);
                board(api)
            },
            |shell, board, cx| {
                // What was just sent, and the stash as first read, is what should be in view.
                let newest = board.messages.last().map(|message| message.id);
                if newest != shell.grotto.newest {
                    shell.grotto.newest = newest;
                    shell.grotto.scroll.scroll_to_bottom();
                }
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
                area.takes_files = true;
                area
            });
            let pasted = cx.subscribe_in(&composer, window, |this: &mut Shell, _, event: &AreaEvent, window, cx| {
                let act = match event {
                    AreaEvent::Files(paths) => GrottoAct::Attach(paths.clone()),
                    // Kept as a PNG, whatever the clipboard held it as.
                    AreaEvent::Picture(picture) => match crate::stash_thumbs::png(&picture.bytes) {
                        Some(bytes) => GrottoAct::AttachPicture(bytes),
                        None => return,
                    },
                    AreaEvent::UpWhenEmpty => GrottoAct::EditLast,
                };
                this.run(Act::Grotto(act), window, cx)
            });
            self.grotto.subscriptions.push(pasted);
            let subscription = cx.subscribe_in(&composer, window, |this: &mut Shell, _, event: &InputEvent, window, cx| {
                this.grotto_typed(false, event, window, cx)
            });
            self.grotto.subscriptions.push(subscription);
            self.grotto.composer = Some(composer);
            self.grotto.rename = Some(field("Name", true, self, cx));
            let query = cx.new(|cx| {
                let mut input = TextInput::new("Search the stash", cx);
                input.colors(hint, caret, selection);
                input
            });
            let subscription = cx.subscribe(&query, |this: &mut Shell, input, event: &InputEvent, cx| {
                match event {
                    InputEvent::Changed(text) => this.grotto.query_text = text.clone(),
                    // Escape empties it, as a search field does.
                    InputEvent::Cancelled => {
                        this.grotto.query_text.clear();
                        input.update(cx, |input, cx| input.set_text("", cx));
                    }
                    InputEvent::Submitted(_) => {}
                }
                cx.notify();
            });
            self.grotto.subscriptions.push(subscription);
            self.grotto.query = Some(query);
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
                    if !text.trim().is_empty() {
                        this.keep_in_stash(text.clone(), cx);
                        this.flash_stashed(cx);
                    }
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
    /// Something to attach to the draft, copied in behind the window: counted while it goes.
    fn grotto_import(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut baboon_server::api::Api) + Send + 'static) {
        self.grotto.importing += 1;
        cx.notify();
        self.ask_then(
            cx,
            move |api| {
                change(api);
                board(api)
            },
            |shell, board, cx| {
                shell.grotto.importing = shell.grotto.importing.saturating_sub(1);
                shell.grotto.board = board;
                cx.notify();
            },
        );
    }

    /// "Stashed" on the menu bar's button for a moment.
    pub(crate) fn flash_stashed(&mut self, cx: &mut Context<Self>) {
        let flash = self.grotto.stashed.map_or(1, |last| last + 1);
        self.grotto.stashed = Some(flash);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(1200)).await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                if shell.grotto.stashed == Some(flash) {
                    shell.grotto.stashed = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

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

    /// Puts words and files on the clipboard: through the system's pasteboard in the app, so the
    /// files arrive as files; recorded, and the words alone written, anywhere else.
    fn hand_back(&mut self, text: String, files: Vec<PathBuf>, picture: Option<PathBuf>, cx: &mut Context<Self>) {
        if text.is_empty() && files.is_empty() {
            return;
        }
        self.grotto.handed_back.push((text.clone(), files.clone()));
        #[cfg(target_os = "macos")]
        if self.grotto.native_clipboard {
            crate::pasteboard_native::write(Some(&text), &files, picture.as_ref());
            return;
        }
        let _ = picture;
        #[cfg(target_os = "linux")]
        if self.grotto.native_clipboard && !files.is_empty() {
            baboon_core::platform::copy_files(&files);
            return;
        }
        if !text.is_empty() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
    }

    pub fn grotto_act(&mut self, act: GrottoAct, window: &mut Window, cx: &mut Context<Self>) {
        let whole = matches!(act, GrottoAct::Copy(_));
        match act {
            GrottoAct::Show(section) => {
                self.grotto.board.section = section;
                self.grotto_change(cx, move |api| api.engine.update_grotto_settings(|settings| settings.section = section));
            }
            // Not while files are still coming in: the message would go without them.
            GrottoAct::Send if self.grotto.importing > 0 => {}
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
                // Its pictures go from the thumbnails too, and from the window's atlas.
                let gone: Vec<Uuid> = self
                    .grotto
                    .board
                    .messages
                    .iter()
                    .filter(|message| message.id == id)
                    .flat_map(|message| message.attachments.iter().map(|attachment| attachment.id))
                    .collect();
                for attachment in gone {
                    let dropped = self.grotto.thumbs.borrow_mut().forget(&attachment);
                    if let Some(image) = dropped {
                        cx.drop_image(image, Some(window));
                    }
                }
                self.grotto.board.messages.retain(|message| message.id != id);
                self.grotto_change(cx, move |api| {
                    if let Some(stash) = api.engine.stash.as_mut() {
                        stash.delete(&id);
                    }
                });
            }
            GrottoAct::Menu(id) => {
                let Some(message) = self.grotto.board.messages.iter().find(|message| message.id == id) else { return };
                let mut items = Vec::new();
                items.push(MenuItem::action("Copy", Act::Grotto(GrottoAct::Copy(id))));
                if !message.text.is_empty() && !message.attachments.is_empty() {
                    items.push(MenuItem::action("Copy Text Only", Act::Grotto(GrottoAct::CopyTextOnly(id))));
                }
                items.push(MenuItem::action(
                    if message.pinned { "Unpin" } else { "Pin" },
                    Act::Grotto(GrottoAct::Pin { id, pinned: !message.pinned }),
                ));
                if !message.text.is_empty() {
                    items.push(MenuItem::action("Edit Message", Act::Grotto(GrottoAct::Edit(id))));
                }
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
                    if let Some(paths) = crate::choose::paths(chosen.await, &this, cx) {
                        let _ = this
                            .update_in(cx, |shell: &mut Shell, window, cx| shell.run(Act::Grotto(GrottoAct::Attach(paths)), window, cx));
                    }
                })
                .detach();
            }
            GrottoAct::Attach(paths) => self.grotto_import(cx, move |api| {
                if let Some(stash) = api.engine.stash.as_mut() {
                    stash.attach(&paths);
                }
            }),
            GrottoAct::Detach(id) => {
                // Gone from here at once, and the square it was drawn as with it: drawn again
                // before the stash answers, it would be read again.
                self.grotto.board.draft.retain(|attachment| attachment.id != id);
                let dropped = self.grotto.thumbs.borrow_mut().forget(&id);
                if let Some(image) = dropped {
                    cx.drop_image(image, None);
                }
                self.grotto_change(cx, move |api| {
                    if let Some(stash) = api.engine.stash.as_mut() {
                        if let Some(attachment) = stash.draft_attachments.iter().find(|attachment| attachment.id == id).cloned() {
                            stash.remove_draft_attachment(&attachment);
                        }
                    }
                })
            }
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
            // The menu bar's quick note: kept, and its button says so for a moment.
            GrottoAct::Keep(text) => {
                if !text.trim().is_empty() {
                    self.keep_in_stash(text, cx);
                    self.flash_stashed(cx);
                }
            }
            GrottoAct::AttachPicture(bytes) => self.grotto_import(cx, move |api| {
                if let Some(stash) = api.engine.stash.as_mut() {
                    let name = baboon_core::stash::pasted_image_name(baboon_core::time::now_seconds());
                    stash.attach_data(&bytes, &name);
                }
            }),
            GrottoAct::ShowEarlier => {
                // The message that was first in view stays where it was as the earlier ones go
                // above it: the thread keeps its distance from its end once they are laid out.
                let scroll = self.grotto.scroll.clone();
                let from_end = scroll.max_offset().y + scroll.offset().y;
                self.grotto.earlier += THREAD_PAGE;
                cx.notify();
                cx.on_next_frame(window, move |_, _, cx| {
                    scroll.set_offset(gpui::point(gpui::px(0.0), from_end - scroll.max_offset().y));
                    cx.notify();
                });
            }
            GrottoAct::TogglePinnedOnly => {
                self.grotto.pinned_only = !self.grotto.pinned_only;
                cx.notify();
            }
            GrottoAct::Copy(id) | GrottoAct::CopyTextOnly(id) => {
                let Some(message) = self.grotto.board.messages.iter().find(|message| message.id == id) else { return };
                let text = message.text.clone();
                let files: Vec<PathBuf> = if whole {
                    message.attachments.iter().filter_map(|attachment| self.grotto.board.files.get(&attachment.id).cloned()).collect()
                } else {
                    Vec::new()
                };
                // A picture alone goes as a picture too, for what takes pictures and not files.
                let picture = (text.is_empty() && message.attachments.len() == 1 && message.attachments[0].is_image())
                    .then(|| files.first().cloned())
                    .flatten();
                self.hand_back(text, files, picture, cx);
                self.grotto.copied = Some(id);
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(1200)).await;
                    let _ = this.update(cx, |shell: &mut Shell, cx| {
                        if shell.grotto.copied == Some(id) {
                            shell.grotto.copied = None;
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            GrottoAct::Reveal(id) => {
                let path = self
                    .grotto
                    .board
                    .messages
                    .iter()
                    .find(|message| message.id == id)
                    .and_then(|message| message.attachments.first())
                    .and_then(|attachment| self.grotto.board.files.get(&attachment.id));
                if let Some(path) = path {
                    let path = path.to_string_lossy().into_owned();
                    self.run(Act::RevealInFinder(path), window, cx);
                }
                return;
            }
            GrottoAct::AttachmentMenu(id) => {
                let Some(path) = self.grotto.board.files.get(&id) else { return };
                let path = path.to_string_lossy().into_owned();
                let items = vec![
                    MenuItem::action("Open", Act::Grotto(GrottoAct::OpenAttachment(id))),
                    MenuItem::action("Save As…", Act::Grotto(GrottoAct::SaveAs(id))),
                    MenuItem::Separator,
                    MenuItem::action("Reveal in Finder", Act::RevealInFinder(path.clone())),
                    MenuItem::action("Copy Path", Act::CopyText(path)),
                ];
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
            GrottoAct::SaveAs(id) => {
                let Some(source) = self.grotto.board.files.get(&id) else { return };
                let name = source.file_name().map(|name| name.to_string_lossy().into_owned());
                let downloads = std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Downloads")).unwrap_or_default();
                let chosen = cx.prompt_for_new_path(&downloads, name.as_deref());
                cx.spawn_in(window, async move |this, cx| {
                    if let Ok(Ok(Some(path))) = chosen.await {
                        let _ = this.update_in(cx, |shell: &mut Shell, window, cx| {
                            shell.run(Act::Grotto(GrottoAct::SaveTo { id, path }), window, cx)
                        });
                    }
                })
                .detach();
                return;
            }
            GrottoAct::SaveTo { id, path } => {
                let Some(source) = self.grotto.board.files.get(&id).cloned() else { return };
                cx.spawn(async move |this, cx| {
                    let saved = cx.background_executor().spawn(async move { baboon_core::stash::save_copy(&source, &path) }).await;
                    if let Err(problem) = saved {
                        let _ = this.update(cx, |shell: &mut Shell, cx| {
                            shell.grotto.board.problem = Some(problem);
                            cx.notify();
                        });
                    }
                })
                .detach();
                return;
            }
            GrottoAct::EditLast => {
                if self.grotto.editing.is_none() {
                    if let Some(id) =
                        self.grotto.board.messages.iter().rev().find(|message| !message.text.is_empty()).map(|message| message.id)
                    {
                        self.run(Act::Grotto(GrottoAct::Edit(id)), window, cx);
                    }
                }
                return;
            }
            GrottoAct::HeadMenu => {
                let folder = self.grotto.board.folder.to_string_lossy().into_owned();
                let items = vec![
                    MenuItem::action("Stash the Clipboard", Act::Grotto(GrottoAct::StashClipboard)),
                    MenuItem::Separator,
                    MenuItem::action("Reveal the Stash in Finder", Act::RevealInFinder(folder.clone())),
                    MenuItem::action("Copy Path", Act::CopyText(folder)),
                ];
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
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
                // Files as files, words as words, and a picture when there is nothing else.
                let Some(item) = cx.read_from_clipboard() else { return };
                let files: Vec<PathBuf> = item
                    .entries
                    .iter()
                    .filter_map(|entry| match entry {
                        gpui::ClipboardEntry::ExternalPaths(paths) => Some(paths.paths().to_vec()),
                        _ => None,
                    })
                    .flatten()
                    .collect();
                let text = item.text().filter(|text| !text.is_empty());
                let picture = item.entries.iter().find_map(|entry| match entry {
                    gpui::ClipboardEntry::Image(image) => crate::stash_thumbs::png(&image.bytes),
                    _ => None,
                });
                if !files.is_empty() {
                    self.grotto_change(cx, move |api| {
                        if let Some(stash) = api.engine.stash.as_mut() {
                            stash.stash_files(&files, baboon_core::time::now_seconds());
                        }
                    });
                } else if let Some(text) = text {
                    self.keep_in_stash(text, cx);
                } else if let Some(bytes) = picture {
                    self.grotto_change(cx, move |api| {
                        if let Some(stash) = api.engine.stash.as_mut() {
                            let now = baboon_core::time::now_seconds();
                            stash.stash_data(&bytes, &baboon_core::stash::pasted_image_name(now), now);
                        }
                    });
                } else {
                    return;
                }
                self.flash_stashed(cx);
            }
            GrottoAct::ChooseFolders => {
                let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: true,
                    prompt: Some("Open".into()),
                });
                cx.spawn_in(window, async move |this, cx| {
                    if let Some(paths) = crate::choose::paths(chosen.await, &this, cx) {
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
            GrottoAct::NewSpace => {
                let (hint, caret, selection) = (self.palette.tertiary(), self.palette.accent, self.palette.accent.opacity(0.3));
                let name = cx.new(|cx| {
                    let mut input = TextInput::new("Name".to_string(), cx);
                    input.colors(hint, caret, selection);
                    input
                });
                let subscription = cx.subscribe_in(&name, window, |this: &mut Shell, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Submitted(_) => this.run(Act::Grotto(GrottoAct::NewSpaceCreate), window, cx),
                    InputEvent::Cancelled => this.run(Act::Grotto(GrottoAct::NewSpaceCancel), window, cx),
                    _ => cx.notify(),
                });
                window.focus(&name.focus_handle(cx), cx);
                self.grotto.new_space = Some(NewSpace { name, folders: Vec::new(), _subscription: subscription });
            }
            GrottoAct::NewSpaceChoose | GrottoAct::ChooseFoldersFor(_) => {
                let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: true,
                    prompt: Some("Add".into()),
                });
                let space = if let GrottoAct::ChooseFoldersFor(id) = act { Some(id) } else { None };
                cx.spawn_in(window, async move |this, cx| {
                    if let Some(paths) = crate::choose::paths(chosen.await, &this, cx) {
                        let folders: Vec<String> = paths.iter().map(|path| path.to_string_lossy().into_owned()).collect();
                        let _ = this.update_in(cx, |shell: &mut Shell, window, cx| {
                            let act = match space {
                                Some(id) => GrottoAct::AddFolders { id, folders },
                                None => GrottoAct::NewSpaceFolders(folders),
                            };
                            shell.run(Act::Grotto(act), window, cx)
                        });
                    }
                })
                .detach();
            }
            GrottoAct::NewSpaceFolders(folders) => {
                if let Some(new) = &mut self.grotto.new_space {
                    let mut all = new.folders.clone();
                    all.extend(folders);
                    new.folders = baboon_core::spaces::unique_folders(&all);
                }
            }
            GrottoAct::NewSpaceLeaveOut(path) => {
                if let Some(new) = &mut self.grotto.new_space {
                    new.folders.retain(|folder| *folder != path);
                }
            }
            GrottoAct::NewSpaceCancel => self.grotto.new_space = None,
            GrottoAct::NewSpaceCreate => {
                // A space of nothing is not made: the button waits for a folder.
                let Some(new) = self.grotto.new_space.as_ref().filter(|new| !new.folders.is_empty()) else { return };
                let (folders, typed) = (new.folders.clone(), new.name.read(cx).text().trim().to_string());
                self.grotto.new_space = None;
                self.ask_then(
                    cx,
                    move |api| {
                        let name = (!typed.is_empty()).then_some(typed);
                        let space = api.engine.open_space(&folders, name.as_deref(), baboon_core::time::now_seconds());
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
            GrottoAct::AddFolders { id, folders } => self.grotto_change(cx, move |api| {
                api.engine.add_folders_to_space(&id, &folders);
                api.engine.refresh_space_folders();
                api.refresh_activity(true);
            }),
            GrottoAct::TakeOut { id, path } => {
                // Pages on what lived there go with it: a terminal keeps running and stays
                // reachable from the Overview; a file page on a folder no longer in the tab
                // would point nowhere.
                let several = self.grotto.board.spaces.iter().find(|space| space.id == id).is_some_and(|space| space.folders.len() > 1);
                if !several {
                    return;
                }
                let under = format!("{path}/");
                let changed = self.selection.replace_pages(|page| match page {
                    baboon_core::panes::Page::File { path: file } if *file == path || file.starts_with(&under) => {
                        baboon_core::panes::Page::Overview
                    }
                    page => page.clone(),
                });
                if changed {
                    self.keep_selection();
                }
                self.grotto_change(cx, move |api| {
                    if api.engine.remove_folder_from_space(&id, &path) {
                        api.engine.refresh_space_folders();
                    }
                });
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
                    MenuItem::action("Add Folder…", Act::Grotto(GrottoAct::ChooseFoldersFor(id))),
                ];
                let mut items = items;
                items.extend(space_folder_entries(space));
                items.extend([
                    MenuItem::Separator,
                    MenuItem::Header("Removing a space leaves its folders alone.".into()),
                    MenuItem::action("Remove Space", Act::Grotto(GrottoAct::RemoveSpace(id))),
                ]);
                self.open_menu(window.mouse_position(), items, cx);
                return;
            }
        }
        cx.notify();
    }
}

// MARK: Drawing

/// The fold of the sidebar's list of spaces.
const SPACES_FOLD: &str = "grotto-spaces";

/// A row of the sidebar. A `nested` one is a space's, or stands among them.
fn side_row(palette: &Palette, id: String, glyph: &'static str, title: &str, selected: bool, nested: bool) -> Stateful<Div> {
    div()
        .id(SharedString::from(id))
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(8.0))
        .w_full()
        .h(pt(if nested { 26.0 } else { 32.0 }))
        .pl(pt(if nested { 22.0 } else { 10.0 }))
        .pr(pt(8.0))
        .rounded(pt(8.0))
        .border_1()
        .border_color(if selected { selection_edge(palette) } else { gpui::transparent_black() })
        .text_size(pt(if nested { 12.5 } else { 13.0 }))
        .cursor_pointer()
        .when(selected, |this| this.bg(selection(palette)))
        .when(!selected, |this| this.hover(|style| style.bg(palette.primary(0.06))))
        .child(icon(glyph).size(pt(if nested { 12.0 } else { 14.0 })).text_color(if selected {
            palette.accent
        } else {
            palette.secondary()
        }))
        .child(div().min_w_0().truncate().child(title.to_string()))
}

fn sidebar(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let board = &shell.grotto.board;
    let act = |act: GrottoAct| {
        cx.listener(move |this: &mut Shell, _: &gpui::ClickEvent, window, cx| this.run(Act::Grotto(act.clone()), window, cx))
    };
    let folded = shell.folds.contains(SPACES_FOLD);
    let head = page_head(palette)
        .child(div().flex().flex_none().items_center().justify_center().w(pt(20.0)).h(pt(18.0)).child(crate::glyphs::page_icon(
            shell,
            MainView::Grotto,
            false,
            palette.accent,
            18.0,
        )))
        .child(head_titles(palette, "Grotto", Some("Yours alone — no project needed".into())));
    let mut list = div()
        .id("grotto-sidebar")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap(pt(1.0))
        .p(pt(10.0))
        .overflow_y_scroll()
        .child(
            side_row(palette, "grotto-stash".into(), "inbox", "Stash", board.section == Section::Stash, false)
                .child(div().flex_1())
                .when(board.loaded && !board.messages.is_empty(), |this| this.child(count_pill(board.messages.len(), palette.secondary())))
                .on_click(act(GrottoAct::Show(Section::Stash))),
        )
        .child(
            div()
                .id("grotto-spaces-fold")
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(6.0))
                .px(pt(10.0))
                .pt(pt(12.0))
                .pb(pt(4.0))
                .text_size(pt(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.secondary())
                .cursor_pointer()
                .child(icon("cave").size(pt(13.0)).text_color(palette.secondary()))
                .child("SPACES")
                .when(!board.spaces.is_empty(), |this| {
                    this.child(div().font_weight(FontWeight::NORMAL).tabular().child(board.spaces.len().to_string()))
                })
                .child(div().flex_1())
                .child(icon(if folded { "chevron-right" } else { "chevron-down" }).size(pt(10.0)).text_color(palette.secondary()))
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::ToggleFoldKey(SPACES_FOLD.into()), window, cx))),
        )
        .child(
            side_row(palette, "grotto-spaces".into(), "grid", "All Spaces", board.section == Section::Spaces, true)
                .on_click(act(GrottoAct::Show(Section::Spaces))),
        );
    if !folded {
        for space in &board.spaces {
            let id = space.id;
            let live = shell.snapshot.live_summary(space.folders.iter().map(String::as_str));
            // One that is open as a tab wears the accent.
            let open = shell.selection.open.contains(&Target::Space { id });
            list = list.child(
                side_row(palette, format!("grotto-space-{id}"), "cave", &space.name, false, true)
                    .when(open, |this| this.text_color(palette.accent))
                    .when(space.pinned, |this| this.child(icon("pin-fill").size(pt(11.0)).text_color(palette.secondary())))
                    .child(div().flex_1())
                    .when(live.agents() > 0, |this| this.child(crate::motion::agent_dot(shell, live.working_agents > 0, 6.0)))
                    .on_click(act(GrottoAct::OpenSpace(id)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, window, cx| this.run(Act::Grotto(GrottoAct::SpaceMenu(id)), window, cx)),
                    ),
            );
        }
    }
    let list = list
        .child(
            side_row(palette, "grotto-open-folder".into(), "folder-plus", "Open Folder…", false, true)
                .on_click(act(GrottoAct::ChooseFolders)),
        )
        .child(side_row(palette, "grotto-new-space".into(), "plus", "New Space…", false, true).on_click(act(GrottoAct::NewSpace)));
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(pt(shell.split_width(crate::splits::Split::Grotto, f32::INFINITY)))
        .h_full()
        .child(head)
        .child(list)
}

/// What a space's menu says about its folders: take one out (never the last), reach them in
/// the Finder, copy where they are.
pub fn space_folder_entries(space: &Space) -> Vec<MenuItem> {
    let name =
        |path: &str| std::path::Path::new(path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| path.into());
    let id = space.id;
    let mut out = Vec::new();
    if space.folders.len() > 1 {
        out.push(MenuItem::Submenu {
            title: "Take Folder Out".into(),
            items: space
                .folders
                .iter()
                .map(|path| MenuItem::action(name(path), Act::Grotto(GrottoAct::TakeOut { id, path: path.clone() })))
                .collect(),
        });
    }
    out.push(MenuItem::Separator);
    match space.folders.as_slice() {
        [only] => {
            out.push(MenuItem::action("Reveal in Finder", Act::RevealInFinder(only.clone())));
            out.push(MenuItem::action("Copy Path", Act::CopyText(only.clone())));
        }
        folders => {
            out.push(MenuItem::Submenu {
                title: "Reveal in Finder".into(),
                items: folders.iter().map(|path| MenuItem::action(name(path), Act::RevealInFinder(path.clone()))).collect(),
            });
            out.push(MenuItem::Submenu {
                title: "Copy Path".into(),
                items: folders.iter().map(|path| MenuItem::action(name(path), Act::CopyText(path.clone()))).collect(),
            });
        }
    }
    out
}

/// The New Space sheet, over the window.
pub fn overlay(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    use crate::sheets::{boxed, card, foot, label};
    let palette = &shell.palette;
    let new = shell.grotto.new_space.as_ref()?;
    fn act(act: GrottoAct, cx: &mut Context<Shell>) -> crate::sheets::Clicked {
        Box::new(cx.listener(move |this: &mut Shell, _: &gpui::ClickEvent, window, cx| this.run(Act::Grotto(act.clone()), window, cx)))
    }
    let mut folders = div().flex().flex_col().gap(pt(6.0)).child(label(palette, "Folders"));
    if new.folders.is_empty() {
        folders = folders.child(div().text_color(palette.secondary()).child("None yet — add at least one."));
    }
    for (index, path) in new.folders.iter().enumerate() {
        folders = folders.child(
            div()
                .flex()
                .items_center()
                .gap(pt(8.0))
                .child(icon("folder").size(pt(12.0)).text_color(palette.secondary()))
                // The name first: two long paths cut at the same place would read as one folder.
                .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(
                    std::path::Path::new(path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| path.clone()),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(crate::terminal::FONT)
                        .text_size(pt(11.0))
                        .text_color(palette.tertiary())
                        .child(abbreviated(path)),
                )
                .child(
                    icon_button(palette, SharedString::from(format!("new-space-out-{index}")), "minus-circle", 13.0)
                        .tip(palette, "Leave this folder out")
                        .on_click(act(GrottoAct::NewSpaceLeaveOut(path.clone()), cx)),
                ),
        );
    }
    folders = folders.child(div().flex().child(
        pill_button(palette, "new-space-add", Some("folder-plus"), "Add Folder…", false).on_click(act(GrottoAct::NewSpaceChoose, cx)),
    ));
    let ready = !new.folders.is_empty();
    // The name it gets when none is typed is said where the name goes.
    let unnamed = new.name.read(cx).text().trim().is_empty();
    let content = card(palette, "new-space-sheet", 480.0)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(pt(14.0))
                .p(pt(20.0))
                .child(div().text_size(pt(15.0)).font_weight(FontWeight::SEMIBOLD).child("New Space"))
                .child(
                    div()
                        .text_color(palette.secondary())
                        .child("A space opens its folders as a tab, like a pod: agents, terminals and files, in folders of your own."),
                )
                .child(div().flex().flex_col().gap(pt(4.0)).child(boxed(palette, &new.name)).when(unnamed && ready, |this| {
                    this.child(
                        div()
                            .text_size(pt(11.5))
                            .text_color(palette.tertiary())
                            .child(format!("Called “{}” unless you name it.", Space::default_name(&new.folders))),
                    )
                }))
                .child(folders),
        )
        .child(
            foot(palette)
                .child(div().flex_1())
                .child(pill_button(palette, "new-space-cancel", None, "Cancel", false).on_click(act(GrottoAct::NewSpaceCancel, cx)))
                .child(
                    pill_button(palette, "new-space-create", None, "Create and Open", true)
                        .when(!ready, |this| this.opacity(0.4))
                        .when(ready, |this| this.on_click(act(GrottoAct::NewSpaceCreate, cx))),
                ),
        );
    Some(
        div()
            .id("new-space-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::black().opacity(if palette.dark { 0.45 } else { 0.25 }))
            .child(content)
            .into_any_element(),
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
    let menu = cx.listener(move |this: &mut Shell, _: &gpui::MouseDownEvent, window, cx| {
        cx.stop_propagation();
        this.run(Act::Grotto(GrottoAct::AttachmentMenu(id)), window, cx)
    });
    let unreadable = shell.grotto.thumbs.borrow().failed(&id);
    if let (true, Some(path), false) = (attachment.is_image(), path, unreadable) {
        // In the box a picture is a small square; in the thread it has its own shape, no taller
        // than a third of a page: the box is that shape from the start, so nothing jumps when
        // the thumbnail arrives.
        let (width, height) = if removable {
            (DRAFT_TILE, DRAFT_TILE)
        } else {
            let (width, height) = (attachment.width.unwrap_or(4) as f32, attachment.height.unwrap_or(3) as f32);
            let scale = (360.0 / width).min(300.0 / height).min(1.0);
            (width * scale, height * scale)
        };
        let thumbnail = shell.grotto.thumbs.borrow_mut().get(&id, false);
        // Asked for, and counted as in use, only while the box is in view.
        let (thumbs, path, page) = (shell.grotto.thumbs.clone(), path.clone(), cx.entity().downgrade());
        let watch = gpui::canvas(
            move |bounds, window, cx| {
                if !window.content_mask().bounds.intersects(&bounds) {
                    return;
                }
                let mut cache = thumbs.borrow_mut();
                if cache.get(&id, true).is_some() || !cache.begin(id) {
                    return;
                }
                drop(cache);
                let (thumbs, path, page) = (thumbs.clone(), path.clone(), page.clone());
                cx.spawn(async move |cx| {
                    let decoded = cx
                        .background_executor()
                        .spawn(async move { crate::stash_thumbs::decode(&path, crate::stash_thumbs::MAX_SIDE) })
                        .await;
                    let dropped = thumbs.borrow_mut().landed(id, decoded);
                    cx.update(|cx| {
                        for image in dropped {
                            cx.drop_image(image, None);
                        }
                    });
                    let _ = page.update(cx, |_, cx| cx.notify());
                })
                .detach();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let picture = div()
            .id(SharedString::from(format!("stash-image-{id}")))
            .relative()
            .flex_none()
            .w(pt(width))
            .h(pt(height))
            .rounded(pt(8.0))
            .overflow_hidden()
            .border_1()
            .border_color(palette.primary(0.1))
            .bg(palette.primary(0.06))
            .cursor_pointer()
            .child(watch)
            .map(|this| match thumbnail {
                Some(image) => {
                    this.child(img(gpui::ImageSource::Render(image)).size_full().rounded(pt(7.0)).object_fit(gpui::ObjectFit::Cover))
                }
                None => this.flex().items_center().justify_center().child(icon("photo").size(pt(18.0)).text_color(palette.tertiary())),
            })
            .on_click(open);
        if removable {
            let picture = picture.tip(palette, attachment.name.clone());
            return div().relative().flex_none().child(picture).child(detach(shell, id, cx)).into_any_element();
        }
        return picture.on_mouse_down(MouseButton::Right, menu).map(|this| drags_out(this, id, cx)).into_any_element();
    }
    let (badge, tint) = file_badge(palette, attachment);
    let chip = div()
        .id(SharedString::from(format!("stash-file-{id}")))
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(10.0))
        .max_w(pt(320.0))
        // In the box it stands as tall as the pictures beside it.
        .when(removable, |this| this.h(pt(DRAFT_TILE)).max_w(pt(240.0)))
        .p(pt(8.0))
        .pr(pt(14.0))
        .rounded(pt(8.0))
        .border_1()
        .border_color(palette.primary(0.12))
        .bg(palette.primary(0.04))
        .cursor_pointer()
        .hover(|style| style.bg(palette.primary(0.08)))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(pt(34.0))
                .rounded(pt(7.0))
                .bg(tint)
                .text_size(pt(if badge.len() > 3 { 9.0 } else { 10.5 }))
                .font_weight(FontWeight::BOLD)
                .text_color(gpui::white())
                .map(|this| match attachment.kind {
                    Kind::Folder => this.child(icon("folder").size(pt(17.0)).text_color(gpui::white())),
                    _ if badge.is_empty() => this.child(icon("file").size(pt(17.0)).text_color(gpui::white())),
                    _ => this.child(badge),
                }),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(div().truncate().text_size(pt(12.5)).font_weight(FontWeight::SEMIBOLD).child(attachment.name.clone()))
                .child(div().truncate().text_size(pt(11.0)).text_color(palette.secondary()).child(file_detail(attachment))),
        )
        .on_click(open)
        .when(!removable, |this| this.on_mouse_down(MouseButton::Right, menu).map(|this| drags_out(this, id, cx)));
    if removable {
        return div().relative().flex_none().child(chip).child(detach(shell, id, cx)).into_any_element();
    }
    chip.into_any_element()
}

/// The side of a file waiting in the composer.
const DRAFT_TILE: f32 = 56.0;

/// Takes a file out of the draft: a small mark over the corner of its tile.
fn detach(shell: &Shell, id: Uuid, cx: &mut Context<Shell>) -> Stateful<Div> {
    div()
        .id(SharedString::from(format!("stash-detach-{id}")))
        .absolute()
        .top(pt(-5.0))
        .right(pt(-5.0))
        .flex()
        .items_center()
        .justify_center()
        .size(pt(16.0))
        .rounded_full()
        .bg(gpui::black().opacity(0.75))
        .cursor_pointer()
        .child(icon("x").size(pt(9.0)).text_color(gpui::white()))
        .tip(&shell.palette, "Leave it out")
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.run(Act::Grotto(GrottoAct::Detach(id)), window, cx)
        }))
}

/// A file's ending, lowercase; none for a folder, a name without one, or one too long to be a
/// kind of file.
fn ending(attachment: &Attachment) -> Option<String> {
    if attachment.kind == Kind::Folder {
        return None;
    }
    let ending = std::path::Path::new(&attachment.name).extension()?.to_string_lossy().to_lowercase();
    ((1..=7).contains(&ending.len()) && ending.chars().all(|c| c.is_ascii_alphanumeric())).then_some(ending)
}

/// What a file's tile says and its colour: its ending, on the colour its kind of file has, so a
/// document, a sheet and an archive are told apart before the names are read.
fn file_badge(palette: &Palette, attachment: &Attachment) -> (String, gpui::Hsla) {
    let ending = ending(attachment).unwrap_or_default();
    let tint = match ending.as_str() {
        _ if attachment.kind == Kind::Folder => palette.blue(),
        "pdf" => palette.red(),
        "doc" | "docx" | "pages" | "rtf" | "odt" => palette.blue(),
        "xls" | "xlsx" | "csv" | "tsv" | "numbers" | "ods" => crate::theme::hex(0x2E9E4F),
        "ppt" | "pptx" | "key" | "odp" => crate::theme::hex(0xD9730D),
        "mp3" | "wav" | "m4a" | "mp4" | "mov" | "webm" | "png" | "jpg" | "jpeg" | "gif" | "heic" | "webp" | "svg" => palette.purple(),
        "md" | "txt" | "log" => crate::theme::hex(0x1E8FA8),
        "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "go" | "rb" | "sh" | "c" | "h" | "cpp" | "java" | "json" | "yaml" | "yml" | "toml"
        | "html" | "css" | "sql" => crate::theme::hex(0x5E5CE6),
        _ => crate::theme::hex(0x7A7A80),
    };
    // One too long for the tile leaves it to the glyph; the line under the name says it.
    (if ending.len() > 4 { String::new() } else { ending.to_uppercase() }, tint)
}

/// What a file is, and its size.
fn file_detail(attachment: &Attachment) -> String {
    let kind = match (attachment.kind, ending(attachment)) {
        (Kind::Folder, _) => "Folder".to_string(),
        (_, Some(ending)) => ending.to_uppercase(),
        (_, None) => "File".to_string(),
    };
    format!("{kind} · {}", size(attachment.byte_count))
}

/// How far a press moves before it is a drag rather than a click.
const DRAG_START: f32 = 4.0;

/// A stashed file or picture pressed and moved goes out as a drag of its kept copy, to anywhere
/// that takes a file; a press that does not move stays a click.
fn drags_out(element: gpui::Stateful<Div>, id: Uuid, cx: &mut Context<Shell>) -> gpui::Stateful<Div> {
    element
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &gpui::MouseDownEvent, _, _| this.grotto.pressed = Some((id, event.position))),
        )
        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.grotto.pressed = None))
        .on_mouse_move(cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
            let Some((pressed, from)) = this.grotto.pressed else { return };
            if pressed != id || event.pressed_button != Some(MouseButton::Left) {
                return;
            }
            let moved = event.position - from;
            if f32::from(moved.x).hypot(f32::from(moved.y)) < DRAG_START {
                return;
            }
            this.grotto.pressed = None;
            let (Some(drag), Some(path)) = (this.grotto.drag_out.clone(), this.grotto.board.files.get(&id).cloned()) else { return };
            if drag(std::slice::from_ref(&path)) {
                cx.stop_propagation();
            }
        }))
}

/// Your face in the stash: the name's initials, white on the accent fading to the corner, in a
/// rounded square.
fn avatar(shell: &Shell, size: f32) -> Div {
    let accent = shell.palette.accent;
    let letters = if shell.grotto.who.trim().is_empty() { None } else { Some(baboon_core::stash::initials(&shell.grotto.who)) };
    let face = div()
        .flex_none()
        .size(pt(size))
        .rounded(pt(size * 0.22))
        .bg(gpui::linear_gradient(135.0, gpui::linear_color_stop(accent, 0.0), gpui::linear_color_stop(accent.opacity(0.7), 1.0)))
        .flex()
        .items_center()
        .justify_center();
    match letters {
        Some(letters) => face.text_size(pt(size * 0.4)).font_weight(FontWeight::BOLD).text_color(gpui::white()).child(letters),
        None => face.child(icon("person").size(pt(size * 0.5)).text_color(gpui::white())),
    }
}

/// The column of faces and times before the messages.
const GUTTER: f32 = 44.0;

/// The ground of what floats over the page. On a theme of glass a card lets the page through;
/// what floats over text has to cover it.
fn floating(palette: &Palette) -> gpui::Hsla {
    if palette.glass {
        palette.surface.opacity(1.0).alpha(0.94)
    } else {
        palette.surface
    }
}

fn message_row(shell: &Shell, message: &Message, continued: bool, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let id = message.id;
    let group = SharedString::from(format!("stash-row-{id}"));
    let editing = shell.grotto.editing == Some(id);
    let time = baboon_core::usage::format::time(message.date);
    let mut body = div().flex().flex_col().flex_1().min_w_0().gap(pt(4.0));
    if message.pinned {
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(pt(3.0))
                .text_size(pt(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.orange())
                .child(icon("pin-fill").size(pt(12.0)).text_color(palette.orange()))
                .child("Pinned"),
        );
    }
    if !continued {
        body = body.child(
            div()
                .flex()
                .items_baseline()
                .gap(pt(7.0))
                .child(div().text_size(pt(14.5)).font_weight(FontWeight::BOLD).child(shell.grotto.name()))
                .child(div().text_size(pt(11.5)).text_color(palette.secondary()).child(time.clone())),
        );
    }
    if !message.text.is_empty() {
        let mut text = div().flex().flex_col().w_full().text_size(pt(14.0));
        let within = crate::markdown::Page {
            key: SharedString::from(format!("stash-{}", message.id)),
            base: None,
            open: Some(Shell::link_opener(None, cx)),
        };
        for (index, block) in crate::markdown::blocks(&message.text).iter().enumerate() {
            text = text.child(crate::markdown::block_in(palette, block, &within, index));
        }
        body = body.child(text);
        if message.edited_at.is_some() {
            body = body.child(div().text_size(pt(10.5)).text_color(palette.tertiary()).child("(edited)"));
        }
    }
    if !message.attachments.is_empty() {
        // Pictures side by side; files one under another, a list to read down.
        let (pictures, others): (Vec<_>, Vec<_>) = message.attachments.iter().partition(|each| each.is_image());
        for (group, stacked) in [(pictures, false), (others, true)] {
            if group.is_empty() {
                continue;
            }
            let mut files = div().flex().gap(pt(6.0)).map(|this| if stacked { this.flex_col().items_start() } else { this.flex_wrap() });
            for each in group {
                files = files.child(attachment(shell, each, false, cx));
            }
            body = body.child(files);
        }
    }
    // The gutter: the mark on the first message of a run; the time, on hover, on the rest.
    let gutter = if continued {
        div()
            .flex_none()
            .w(pt(GUTTER))
            .pt(pt(3.0))
            .text_size(pt(10.5))
            .text_color(palette.secondary())
            .flex()
            .justify_end()
            .opacity(0.0)
            .group_hover(group.clone(), |style| style.opacity(1.0))
            .child(time)
    } else {
        div().flex_none().w(pt(GUTTER)).flex().justify_end().child(div().mt(pt(2.0)).child(avatar(shell, 36.0)))
    };
    // The toolbar Slack floats over the message under the pointer.
    let tool = |name: &'static str, glyph: &'static str, help: &'static str, act: GrottoAct, cx: &mut Context<Shell>| {
        div()
            .id(SharedString::from(format!("stash-{name}-{id}")))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(pt(28.0))
            .h(pt(26.0))
            .rounded(pt(5.0))
            .cursor_pointer()
            .text_color(palette.secondary())
            .hover(|style| style.bg(palette.primary(0.08)))
            .child(icon(glyph).size(pt(12.5)).text_color(palette.secondary()))
            .tip(palette, help)
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.run(Act::Grotto(act.clone()), window, cx)
            }))
    };
    let mut toolbar = div()
        .absolute()
        .top(pt(2.0))
        .right(pt(20.0))
        .flex()
        .items_center()
        .p(pt(2.0))
        .rounded(pt(7.0))
        .border_1()
        .border_color(palette.primary(0.14))
        .bg(floating(palette))
        .shadow_sm()
        .opacity(0.0)
        .group_hover(group.clone(), |style| style.opacity(1.0))
        .child(tool(
            "copy",
            if shell.grotto.copied == Some(id) { "check" } else { "copy" },
            if message.attachments.is_empty() { "Copy the text" } else { "Copy — the text, and the files as files" },
            GrottoAct::Copy(id),
            cx,
        ))
        .child(tool(
            "pin",
            if message.pinned { "pin-off" } else { "pin" },
            if message.pinned { "Unpin" } else { "Pin — it stays easy to find (the pin in the header)" },
            GrottoAct::Pin { id, pinned: !message.pinned },
            cx,
        ));
    if !message.text.is_empty() {
        toolbar = toolbar.child(tool("edit", "pencil", "Edit (↑ in an empty box edits the last one)", GrottoAct::Edit(id), cx));
    }
    if !message.attachments.is_empty() {
        toolbar = toolbar.child(tool("reveal", "folder", "Reveal in Finder", GrottoAct::Reveal(id), cx));
    }
    toolbar = toolbar.child(tool("delete", "trash", "Delete…", GrottoAct::AskDelete(id), cx));
    div()
        .id(SharedString::from(format!("stash-message-{id}")))
        .group(group)
        .relative()
        .flex()
        .gap(pt(8.0))
        .w_full()
        .px(pt(12.0))
        // A new run starts well clear of the one above; a message in a run keeps a little air.
        .pt(pt(if continued { 5.0 } else { 14.0 }))
        .pb(pt(5.0))
        .rounded(pt(6.0))
        .map(|this| {
            if editing {
                this.bg(palette.accent.opacity(0.1))
            } else if message.pinned {
                this.bg(palette.orange().opacity(0.07))
            } else {
                this.hover(|style| style.bg(palette.primary(0.035)))
            }
        })
        .child(gutter)
        .child(body)
        .when(!editing, |this| this.child(toolbar))
        .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, window, cx| this.run(Act::Grotto(GrottoAct::Menu(id)), window, cx)))
        .into_any_element()
}

/// How wide the thread and its box are let grow.
const THREAD: f32 = 860.0;
/// What the pets' paw takes of the window's right edge, with a gap before it.
const PAW: f32 = 58.0;

/// The width of the page beside the Grotto's sidebar, in points.
fn page_room(shell: &Shell, window: &Window) -> f32 {
    f32::from(window.viewport_size().width) / f32::from(pt(1.0).to_pixels(window.rem_size()))
        - shell.split_width(crate::splits::Split::Grotto, f32::INFINITY)
}

/// The green of a message that can be sent.
const SEND: gpui::Rgba = gpui::Rgba { r: 0.0, g: 0.478, b: 0.353, a: 1.0 };

fn stash_page(shell: &Shell, window: &Window, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.grotto;
    let board = &view.board;
    let calendar = baboon_core::usage::Calendar::Local;
    let query = view.query_text.trim().to_string();
    let pinned = board.messages.iter().filter(|message| message.pinned).count();
    let filtering = view.pinned_only || !query.is_empty();
    let shown: Vec<&Message> =
        board.messages.iter().filter(|message| (!view.pinned_only || message.pinned) && message.matches(&query)).collect();
    // A frame of the thread: what it draws of the thumbnails is what is in use.
    view.thumbs.borrow_mut().tick();
    let head = page_head(palette)
        .px(pt(20.0))
        .child(avatar(shell, 36.0))
        .child(head_titles(
            palette,
            if view.who.trim().is_empty() { "Stash (you)".to_string() } else { format!("{} (you)", view.name()) },
            Some(if query.is_empty() {
                format!("Stash · {} kept", board.messages.len()).into()
            } else {
                format!("{} of {} match “{query}”", shown.len(), board.messages.len()).into()
            }),
        ))
        .child(div().flex_1())
        .child({
            let on = view.pinned_only;
            let able = pinned > 0 || on;
            div()
                .id("stash-pinned-only")
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(5.0))
                .h(pt(24.0))
                .px(pt(8.0))
                .rounded(pt(6.0))
                .text_size(pt(12.0))
                .text_color(if on { palette.accent } else { palette.secondary() })
                .when(on, |this| this.bg(palette.accent.opacity(0.14)))
                .when(!able, |this| this.opacity(0.45))
                .when(able, |this| {
                    this.cursor_pointer()
                        .hover(|style| style.bg(palette.primary(0.08)))
                        .on_click(cx.listener(|this, _, window, cx| this.run(Act::Grotto(GrottoAct::TogglePinnedOnly), window, cx)))
                })
                .child(icon(if on { "pin-fill" } else { "pin" }).size(pt(12.0)).text_color(if on {
                    palette.accent
                } else {
                    palette.secondary()
                }))
                .child(if pinned == 0 { "Pinned".to_string() } else { format!("{pinned} pinned") })
                .tip(palette, if on { "Show every message" } else { "Show the pinned messages only" })
        })
        .children(view.query.as_ref().map(|input| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(5.0))
                .w(pt(200.0))
                .h(pt(26.0))
                .px(pt(8.0))
                .rounded(pt(6.0))
                .bg(palette.primary(0.05))
                .border_1()
                .border_color(palette.primary(0.1))
                .child(icon("search").size(pt(13.0)).text_color(palette.secondary()))
                .child(div().flex_1().min_w_0().text_size(pt(12.5)).child(input.clone()))
                .when(!view.query_text.is_empty(), |this| {
                    let input = input.clone();
                    this.child(
                        div()
                            .id("stash-search-clear")
                            .cursor_pointer()
                            .child(icon("x-circle").size(pt(12.0)).text_color(palette.secondary()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.grotto.query_text.clear();
                                input.update(cx, |input, cx| input.set_text("", cx));
                                cx.notify();
                            })),
                    )
                })
        }))
        .child(
            icon_button(palette, "stash-more", "more", 14.0)
                .tip(palette, "More")
                .on_click(cx.listener(|this, _, window, cx| this.run(Act::Grotto(GrottoAct::HeadMenu), window, cx))),
        );
    let mut thread = div().flex().flex_col().w_full().max_w(pt(THREAD)).mx_auto().px(pt(12.0)).py(pt(12.0));
    let limit = if filtering { shown.len() } else { THREAD_PAGE + view.earlier };
    for row in baboon_core::stash::thread_rows(&shown, limit, calendar) {
        match row {
            ThreadRow::Intro if board.messages.is_empty() => {
                thread = thread.child(empty_state(
                    palette,
                    "cave",
                    "This is your space.",
                    "Keep what you would otherwise paste somewhere to remember: notes, links, snippets, pictures and files. Nothing here leaves this Mac.",
                    None,
                ));
            }
            ThreadRow::Intro if filtering => {
                let what = if view.pinned_only { "pinned message" } else { "message" };
                let count = shown.len();
                let mut note = format!("{count} {what}{}", if count == 1 { "" } else { "s" });
                if !query.is_empty() {
                    note.push_str(&format!(" matching “{query}”"));
                }
                thread =
                    thread.child(div().w_full().px(pt(12.0)).py(pt(8.0)).text_size(pt(12.0)).text_color(palette.secondary()).child(note));
            }
            ThreadRow::Intro => {
                thread = thread.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(pt(6.0))
                        .w_full()
                        .max_w(pt(640.0))
                        .px(pt(12.0))
                        .pt(pt(8.0))
                        .pb(pt(6.0))
                        .when(!view.who.trim().is_empty(), |this| this.child(avatar(shell, 72.0)))
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap(pt(6.0))
                                .text_size(pt(18.0))
                                .child(div().font_weight(FontWeight::BOLD).child(if view.who.trim().is_empty() {
                                    "Stash".to_string()
                                } else {
                                    view.name()
                                }))
                                .child(div().text_color(palette.secondary()).child("(you)")),
                        )
                        .child(div().text_size(pt(13.0)).text_color(palette.secondary()).child(
                            "This is your space. Keep what you would otherwise paste somewhere to remember: notes, links, snippets, screenshots, files. Paste or drop anything into the box below. Hover over a message to copy it back out, pin it, or edit it; drag a picture or a file straight out of here into anywhere that takes one.",
                        )),
                );
            }
            ThreadRow::Earlier(hidden) => {
                let more = hidden.min(THREAD_PAGE);
                thread = thread.child(
                    div().flex().justify_center().w_full().py(pt(10.0)).child(
                        div()
                            .id("stash-earlier")
                            .cursor_pointer()
                            .text_size(pt(12.5))
                            .text_color(palette.accent)
                            .child(format!("Show {more} earlier message{}", if more == 1 { "" } else { "s" }))
                            .on_click(cx.listener(|this, _, window, cx| this.run(Act::Grotto(GrottoAct::ShowEarlier), window, cx))),
                    ),
                );
            }
            ThreadRow::Day(day) => {
                thread = thread.child(
                    div()
                        .flex()
                        .items_center()
                        .w_full()
                        .py(pt(8.0))
                        .child(div().flex_1().h(gpui::px(1.0)).bg(palette.primary(0.12)))
                        .child(
                            div()
                                .px(pt(14.0))
                                .py(pt(3.0))
                                .rounded_full()
                                .border_1()
                                .border_color(palette.primary(0.14))
                                .bg(palette.surface)
                                .text_size(pt(12.0))
                                .font_weight(FontWeight::BOLD)
                                .child(baboon_core::stash::day_title(day, view.now(), calendar)),
                        )
                        .child(div().flex_1().h(gpui::px(1.0)).bg(palette.primary(0.12))),
                );
            }
            ThreadRow::Message { message, continued } => thread = thread.child(message_row(shell, message, continued, cx)),
        }
    }
    let mut composer =
        div().flex().flex_col().flex_none().gap(pt(6.0)).w_full().max_w(pt(THREAD)).mx_auto().px(pt(24.0)).pb(pt(14.0)).pt(pt(6.0));
    // In a narrow window the pets' paw would sit on Send: the box ends short of it.
    let beside = ((page_room(shell, window) - THREAD) / 2.0).max(0.0) + 24.0;
    if shell.pets.settings.show_dock && beside < PAW {
        composer = composer.pr(pt(24.0 + PAW - beside));
    }
    // What went wrong, across the page under its head.
    let problem = board.problem.as_ref().map(|problem| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(8.0))
            .w_full()
            .px(pt(20.0))
            .py(pt(7.0))
            .bg(palette.orange().opacity(0.1))
            .border_b_1()
            .border_color(palette.primary(0.1))
            .text_size(pt(12.0))
            .child(icon("warning").size(pt(12.0)).text_color(palette.orange()))
            .child(div().flex_1().min_w_0().child(problem.clone()))
            .child(
                div()
                    .id("stash-dismiss")
                    .cursor_pointer()
                    .text_color(palette.accent)
                    .child("Dismiss")
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::Grotto(GrottoAct::DismissProblem), window, cx))),
            )
    });
    if view.editing.is_some() {
        composer = composer.child(
            div()
                .text_size(pt(11.0))
                .text_color(palette.accent)
                .child(baboon_core::say::said("Editing a message · Return to save · Escape to cancel")),
        );
    }
    // The files on their way, inside the box with the words they go with: one row, scrolled
    // sideways when it is full.
    let draft = (!board.draft.is_empty() || view.importing > 0).then(|| {
        let mut files = div()
            .id("stash-draft")
            .flex()
            .gap(pt(10.0))
            .w_full()
            .px(pt(12.0))
            // Room for the marks over the tiles' corners.
            .pt(pt(8.0))
            .pb(pt(6.0))
            .overflow_x_scroll();
        for each in &board.draft {
            files = files.child(attachment(shell, each, true, cx));
        }
        if view.importing > 0 {
            files = files.child(importing_tile(shell));
        }
        files
    });
    let written = view.composer.as_ref().is_some_and(|input| !input.read(cx).text().trim().is_empty());
    let ready = (written || !board.draft.is_empty()) && view.importing == 0;
    let writing = view.composer.as_ref().is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(window));
    let tool = |id: &'static str, glyph: &'static str, help: String, on: bool, act: GrottoAct, cx: &mut Context<Shell>| {
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(pt(26.0))
            .rounded(pt(6.0))
            .cursor_pointer()
            .when(on, |this| this.bg(palette.primary(0.1)))
            .hover(|style| style.bg(palette.primary(0.08)))
            .child(icon(glyph).size(pt(14.0)).text_color(if on { palette.text() } else { palette.secondary() }))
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
        // Plainer at rest, clearer while it is written in.
        .border_color(palette.primary(if writing { 0.35 } else { 0.18 }))
        .bg(floating(palette))
        .overflow_hidden()
        // Files dropped on the box — the formatting bar and the buttons included — attach.
        .drag_over::<gpui::ExternalPaths>({
            let accent = palette.accent;
            move |style, _, _, _| style.border_color(accent).bg(accent.opacity(0.08))
        })
        .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
            this.run(Act::Grotto(GrottoAct::Attach(paths.paths().to_vec())), window, cx)
        }));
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
                .map(|input| div().flex().w_full().min_w_0().px(pt(12.0)).pt(pt(8.0)).pb(pt(4.0)).text_size(pt(14.0)).child(input)),
        )
        .children(draft)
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
                    // Green once there is something to send, and only a glyph until then.
                    div()
                        .id("stash-send")
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .w(pt(34.0))
                        .h(pt(28.0))
                        .rounded(pt(5.0))
                        .cursor_pointer()
                        .map(|this| {
                            if ready {
                                this.bg(gpui::Hsla::from(SEND).opacity(0.92)).hover(|style| style.bg(SEND))
                            } else {
                                this.hover(|style| style.bg(palette.primary(0.06)))
                            }
                        })
                        .child(icon("send").size(pt(15.0)).text_color(if ready { gpui::white() } else { palette.secondary().opacity(0.7) }))
                        .tip(
                            palette,
                            if view.importing > 0 {
                                "Waiting for the files to come in"
                            } else if view.editing.is_some() {
                                "Save (Return · Shift-Return for a new line)"
                            } else {
                                "Send (Return · Shift-Return for a new line)"
                            },
                        )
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
        .children(problem)
        .child(div().id("stash-thread").flex_1().min_h_0().w_full().overflow_y_scroll().track_scroll(&view.scroll).child(thread))
        .child(composer)
}

/// How many cards of spaces stand side by side in a page this wide: each at least 300 points.
fn space_columns(room: f32) -> u16 {
    let inside = room.min(1080.0) - 48.0;
    (((inside + 14.0) / 314.0) as u16).max(1)
}

fn spaces_page(shell: &Shell, window: &Window, cx: &mut Context<Shell>) -> Div {
    let palette = &shell.palette;
    let view = &shell.grotto;
    let board = &view.board;
    let head = page_head(palette).px(pt(20.0)).child(icon("cave").size(pt(18.0)).text_color(palette.accent)).child(head_titles(
        palette,
        "Spaces",
        Some("Folders of your own, each opened as a tab".into()),
    ));
    let start = |id: &'static str, glyph: &'static str, title: &'static str, detail: &'static str| {
        card(palette, 12.0)
            .id(id)
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(pt(12.0))
            .max_w(pt(340.0))
            .p(pt(14.0))
            .cursor_pointer()
            .hover(|style| style.border_color(palette.accent.opacity(0.5)))
            .child(icon(glyph).size(pt(20.0)).text_color(palette.accent))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(div().text_size(pt(14.0)).font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().truncate().text_size(pt(12.0)).text_color(palette.secondary()).child(detail)),
            )
    };
    let mut body = div().flex().flex_col().gap(pt(16.0)).w_full().max_w(pt(1080.0)).mx_auto().px(pt(24.0)).py(pt(20.0));
    body = body.child(
        div()
            .flex()
            .gap(pt(14.0))
            .child(
                start("spaces-open-folder", "folder-plus", "Open Folder…", "Any folder, or several, as a space")
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::Grotto(GrottoAct::ChooseFolders), window, cx))),
            )
            .child(
                start("spaces-new", "plus-circle", "New Space…", "A name, and the folders it opens")
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::Grotto(GrottoAct::NewSpace), window, cx))),
            ),
    );
    if board.spaces.is_empty() {
        return div().flex().flex_col().flex_1().min_w_0().h_full().child(head).child(body.child(empty_state(
            palette,
            "cave",
            "No spaces yet",
            "A space is a place of your own to work in: a notes folder, a scratch project, your dotfiles. It opens as a tab, like a pod: agents, terminals and files, with no project around it.",
            None,
        )));
    }
    body = body.child(div().text_size(pt(11.0)).font_weight(FontWeight::SEMIBOLD).text_color(palette.secondary()).child("RECENT"));
    // As many equal columns as there is room for, and the cards of a row one height.
    let mut grid = div().grid().grid_cols(space_columns(page_room(shell, window))).gap(pt(14.0)).w_full();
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
                .text_size(pt(16.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(space.name.clone())
                .into_any_element(),
        };
        let mut folders = div().flex().flex_col().gap(pt(5.0));
        for (index, folder) in space.folders.iter().enumerate() {
            let path = std::path::Path::new(folder);
            let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| folder.clone());
            // A folder that is a worktree the app knows says its branch.
            let branch = shell.snapshot.worktrees.get(folder).and_then(|worktree| worktree.branch.clone());
            let shown = folder.clone();
            folders = folders.child(
                div()
                    .flex()
                    .items_center()
                    .gap(pt(6.0))
                    .child(icon(if branch.is_some() { "branch" } else { "folder" }).size(pt(12.0)).text_color(palette.secondary()))
                    .child(div().flex_none().max_w(gpui::relative(0.5)).truncate().text_size(pt(12.5)).child(name))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(crate::terminal::FONT)
                            .text_size(pt(11.0))
                            .text_color(palette.secondary())
                            .child(branch.unwrap_or_else(|| abbreviated(folder))),
                    )
                    .child(
                        icon_button(palette, SharedString::from(format!("space-reveal-{id}-{index}")), "search", 13.0)
                            .size(pt(20.0))
                            .tip(palette, "Reveal in Finder")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.run(Act::RevealInFinder(shown.clone()), window, cx)
                            })),
                    ),
            );
        }
        let live = shell.snapshot.live_summary(space.folders.iter().map(String::as_str));
        grid = grid.child(
            card(palette, 12.0)
                .id(SharedString::from(format!("space-card-{id}")))
                .flex()
                .flex_col()
                .gap(pt(9.0))
                .min_w_0()
                .p(pt(14.0))
                .cursor_pointer()
                .hover(|style| style.border_color(palette.accent.opacity(0.5)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(pt(8.0))
                        .child(icon("cave").size(pt(16.0)).text_color(palette.accent))
                        .child(name)
                        .when(space.pinned, |this| this.child(icon("pin-fill").size(pt(13.0)).text_color(palette.secondary())))
                        .child(
                            icon_button(palette, SharedString::from(format!("space-more-{id}")), "more", 14.0)
                                .tip(palette, "More actions")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.run(Act::Grotto(GrottoAct::SpaceMenu(id)), window, cx)
                                })),
                        ),
                )
                .child(folders)
                // The foot keeps to the bottom of a card stretched to its row's height.
                .child(div().flex_1())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(pt(8.0))
                        .child(div().flex_1().min_w_0().map(|this| match crate::controls::live_label(shell, &live, 11.5) {
                            Some(running) => this.child(running),
                            None => this.truncate().text_size(pt(11.5)).text_color(palette.secondary()).children(opened),
                        }))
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
        .child(head)
        .child(div().id("spaces-scroll").flex_1().min_h_0().w_full().overflow_y_scroll().child(body.child(grid)))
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
                match view.stashed {
                    Some(_) => wide_button("bar-grotto-clipboard", "check", "Stashed", palette.accent),
                    None => wide_button("bar-grotto-clipboard", "clipboard", "Stash the Clipboard", palette.accent),
                }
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
                .child(icon_button(palette, "bar-grotto-keep", "send", 13.0).tip(palette, "Keep it in the stash").on_click(cx.listener(
                    move |this, _, _, cx| {
                        let text = keep.read(cx).text().to_string();
                        keep.update(cx, |input, cx| input.set_text("", cx));
                        if !text.trim().is_empty() {
                            this.keep_in_stash(text, cx);
                            this.flash_stashed(cx);
                        }
                    },
                ))),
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
            let copied = view.copied == Some(message.id);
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
                    .child(
                        div()
                            .flex_none()
                            .text_size(pt(11.0))
                            .text_color(if copied { palette.green() } else { palette.secondary() })
                            .child(if copied { "Copied".to_string() } else { age }),
                    )
                    .tip(palette, "Copy it back to the clipboard")
                    // The whole message, its files as files, as the stash's own Copy does.
                    .on_click(click(Act::Grotto(GrottoAct::Copy(message.id)), cx)),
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
                    .child(icon(if space.pinned { "pin-fill" } else { "cave" }).flex_none().size(pt(12.0)).text_color(palette.secondary()))
                    .child(div().flex_none().max_w(gpui::relative(0.5)).truncate().child(space.name.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(pt(11.0))
                            .font_family(crate::terminal::FONT)
                            .text_color(palette.tertiary())
                            .child(folders),
                    )
                    .children(crate::controls::live_label(
                        shell,
                        &shell.snapshot.live_summary(space.folders.iter().map(String::as_str)),
                        11.0,
                    ))
                    .on_click(click(Act::Grotto(GrottoAct::OpenSpace(space.id)), cx)),
            );
        }
        body = body.child(section_label(palette, "grid", "Spaces", "").px(pt(0.0))).child(rows);
    }
    body.into_any_element()
}

/// A file still being copied into the draft: a turning mark where it will be, still under
/// Reduce Motion.
fn importing_tile(shell: &Shell) -> gpui::Stateful<Div> {
    let palette = &shell.palette;
    let turn = shell.motion.phase(1.0) as f32 * std::f32::consts::TAU;
    div()
        .id("grotto-importing")
        .flex_none()
        .size(pt(56.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(pt(8.0))
        .bg(palette.primary(0.05))
        .child(
            icon("refresh")
                .size(pt(16.0))
                .text_color(palette.secondary())
                .with_transformation(gpui::Transformation::rotate(gpui::radians(turn))),
        )
        .tip(palette, "Bringing it in…")
}

pub fn page(shell: &Shell, window: &Window, cx: &mut Context<Shell>) -> Div {
    let content = match shell.grotto.board.section {
        Section::Stash => stash_page(shell, window, cx),
        Section::Spaces => spaces_page(shell, window, cx),
    };
    div()
        .flex()
        .size_full()
        .child(sidebar(shell, cx))
        .child(crate::splits::divider(shell, crate::splits::Split::Grotto, f32::INFINITY, cx))
        .child(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_file_says_its_kind_and_its_size() {
        let palette = Palette::standard();
        let file = |name: &str, kind: Kind| Attachment {
            id: Uuid::nil(),
            name: name.into(),
            kind,
            byte_count: 2_400_000,
            width: None,
            height: None,
        };
        let said = |attachment: &Attachment| (file_badge(&palette, attachment).0, file_detail(attachment));
        assert_eq!(said(&file("Plan.PDF", Kind::File)), ("PDF".into(), "PDF · 2.4 MB".into()));
        assert_eq!(said(&file("rows.numbers", Kind::File)), (String::new(), "NUMBERS · 2.4 MB".into()));
        // A name with a dot in it is not a kind of file, nor is a folder's.
        assert_eq!(said(&file("notes.of-monday", Kind::File)), (String::new(), "File · 2.4 MB".into()));
        assert_eq!(said(&file("acme.app", Kind::Folder)), (String::new(), "Folder · 2.4 MB".into()));
        // A document, a sheet and an archive are three colours.
        let tint = |name: &str| file_badge(&palette, &file(name, Kind::File)).1;
        assert!(tint("a.pdf") != tint("a.csv") && tint("a.csv") != tint("a.zip") && tint("a.pdf") != tint("a.zip"));
    }

    #[test]
    fn the_cards_of_spaces_fill_the_page_and_none_is_too_narrow_to_read() {
        for room in [300.0, 700.0, 900.0, 1180.0, 2400.0_f32] {
            let columns = space_columns(room) as f32;
            let each = (room.min(1080.0) - 48.0 - 14.0 * (columns - 1.0)) / columns;
            assert!(columns == 1.0 || each >= 300.0, "{room}: {each}");
            assert!(room < 700.0 || each < 460.0, "{room}: {each}");
        }
    }
}

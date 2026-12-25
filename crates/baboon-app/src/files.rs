//! A worktree's files: the tree under the sidebar's Files head, and the page that shows one —
//! source with line numbers, Markdown laid out natively, a picture, or the reason there is
//! nothing to show.
//!
//! Directories are listed and files read off the interface's thread. Only what is visible is
//! listed: a folder remembered open beneath a folded one is not read. A file is read under a
//! generation, and what was read is published only when it differs from what is shown.

use crate::changes::choice;
use crate::controls::{empty_state, pill_button};
use crate::editor::{Colors, Editor, EditorEvent};
use crate::icons::icon;
use crate::input::{InputEvent, TextInput};
use crate::markdown::{self, Block};
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::documents::{DocumentEdits, FilePreview, FilePreviewStore, PreviewKind};
use baboon_core::files::{self, FileEntry};
use baboon_core::panes::Page;
use gpui::{
    div, img, list, prelude::*, px, uniform_list, AnyElement, Context, Entity, FontWeight, Hsla, ImageFormat, ListAlignment, ListState,
    ObjectFit, SharedString,
};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

const ROW: f32 = 19.0;
/// How many files' places are remembered after their tabs close, as Monaco keeps 32 view states
/// a page.
pub const VIEW_STATES: usize = 32;

/// A file as the page shows it: what was read, cut once into what is drawn.
pub struct Doc {
    pub preview: Arc<FilePreview>,
    pub lines: Arc<Vec<SharedString>>,
    pub blocks: Arc<Vec<Block>>,
    /// Where the Markdown page is scrolled, and the heights it has measured.
    pub list: ListState,
    pub image: Option<gpui::ImageSource>,
}

/// A save that found its file changed on disk: the text it meant to write, kept for the answer.
#[derive(Debug, Clone, PartialEq)]
pub struct SaveConflict {
    pub path: String,
    pub text: String,
}

/// The name being typed for a new file or folder: a row that stands in the tree where the
/// thing will be, with a field in it, until it is named or given up on — an editor's explorer,
/// where a new file is made in the tree rather than in a window of its own.
pub struct NewEntry {
    pub worktree: String,
    /// The folder it will be made in.
    pub parent: String,
    pub directory: bool,
    pub input: Entity<TextInput>,
    /// Why the name typed could not be made.
    pub problem: Option<String>,
}

/// What reading a file gives, made off the interface's thread.
struct Read {
    preview: FilePreview,
    lines: Vec<SharedString>,
    blocks: Vec<Block>,
    image: Option<Picture>,
}

/// A picture as read behind the window: a drawing to rasterise, or pixels already decoded.
enum Picture {
    Drawing(Arc<gpui::Image>),
    Pixels(Arc<gpui::RenderImage>),
}

impl From<Picture> for gpui::ImageSource {
    fn from(picture: Picture) -> Self {
        match picture {
            Picture::Drawing(image) => gpui::ImageSource::Image(image),
            Picture::Pixels(pixels) => gpui::ImageSource::Render(pixels),
        }
    }
}

/// The longest side a picture in a pane is decoded to: enough for a
/// Retina pane, and a 12,000-pixel scan does not become half a gigabyte of pixels.
pub const PICTURE_SIDE: u32 = 2048;

fn image_format(path: &str) -> Option<ImageFormat> {
    let extension = path.rsplit_once('.')?.1.to_lowercase();
    Some(match extension.as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "webp" => ImageFormat::Webp,
        "gif" => ImageFormat::Gif,
        "svg" => ImageFormat::Svg,
        "bmp" => ImageFormat::Bmp,
        "tif" | "tiff" => ImageFormat::Tiff,
        "ico" => ImageFormat::Ico,
        _ => return None,
    })
}

fn read(store: &Mutex<FilePreviewStore>, path: &str) -> Read {
    let preview = store.lock().unwrap().load(path, false);
    let lines = match preview.kind {
        PreviewKind::Text { .. } | PreviewKind::Markdown => {
            preview.text.split('\n').map(|line| SharedString::from(line.trim_end_matches('\r').replace('\t', "    "))).collect()
        }
        _ => Vec::new(),
    };
    let blocks = if preview.kind == PreviewKind::Markdown && preview.allows_markdown_preview {
        // Link reference definitions are not part of what is read on the page.
        let body: Vec<&str> = preview.text.lines().filter(|line| !baboon_core::markdown::is_reference_definition(line)).collect();
        markdown::blocks(&body.join("\n"))
    } else {
        Vec::new()
    };
    // Decoded here, off the window's thread and at a bounded size; a drawing stays a drawing.
    let image = match (&preview.kind, &preview.image_data, image_format(path)) {
        (PreviewKind::Image, Some(data), Some(ImageFormat::Svg)) => {
            Some(Picture::Drawing(Arc::new(gpui::Image::from_bytes(ImageFormat::Svg, data.clone()))))
        }
        (PreviewKind::Image, Some(data), Some(_)) => {
            crate::stash_thumbs::decode_bytes(data, PICTURE_SIDE).map(|picture| Picture::Pixels(Arc::new(picture)))
        }
        _ => None,
    };
    Read { preview, lines, blocks, image }
}

/// The trees and the files open in panes.
#[derive(Default)]
pub struct Files {
    pub listings: HashMap<String, Arc<Vec<FileEntry>>>,
    /// Folders open in a tree, by absolute path.
    pub expanded: HashSet<String>,
    /// What git ignores in each worktree, relative to its root.
    pub ignored: HashMap<String, Arc<HashSet<String>>>,
    pub docs: HashMap<String, Doc>,
    /// Markdown files shown as their source.
    pub as_source: HashSet<String>,
    /// The editor of each text file a pane holds. An editor can go with its tab: what was
    /// typed and not saved is in `edits`, and a new editor starts from it.
    pub editors: HashMap<String, Entity<Editor>>,
    /// What has been typed and not saved. The user's work, never evicted.
    pub edits: DocumentEdits,
    /// Files being written right now: one write at a time each.
    saving: HashSet<String>,
    /// A save that found the file written since it was opened, waiting on the user's word.
    pub conflict: Option<SaveConflict>,
    /// Why the last save of a file did not happen, in words.
    pub problems: HashMap<String, String>,
    /// The file or folder being named in a tree.
    pub new_entry: Option<NewEntry>,
    /// A line to go to once a file opened from a link has its editor.
    pub reveals: HashMap<String, usize>,
    /// Where the reader was in the files whose editors went with their tabs, the most recent
    /// last: given back when the file opens again. At most `VIEW_STATES`; a place in a file is
    /// worth remembering, not worth growing for.
    pub views: std::collections::VecDeque<(String, crate::editor::ViewState)>,
    reading: HashSet<String>,
    pub(crate) generations: HashMap<String, u64>,
    store: Arc<Mutex<FilePreviewStore>>,
}

/// The directories of a tree whose rows are on screen, listed: the root, and each folder that
/// is open under a folder that is open.
fn list_visible(root: &str, expanded: &HashSet<String>) -> Vec<(String, Vec<FileEntry>)> {
    let mut out = Vec::new();
    let mut queue = vec![root.to_string()];
    while let Some(directory) = queue.pop() {
        let entries = files::list(&directory);
        queue.extend(entries.iter().filter(|entry| entry.is_directory && expanded.contains(&entry.path)).map(|entry| entry.path.clone()));
        out.push((directory, entries));
    }
    out
}

impl Shell {
    /// Reads a worktree's tree as far as it is open, and what git ignores in it.
    pub fn read_tree(&mut self, worktree: &str, cx: &mut Context<Self>) {
        self.read_folders(worktree, worktree, true, cx);
    }

    fn read_folders(&mut self, worktree: &str, from: &str, with_ignored: bool, cx: &mut Context<Self>) {
        let key = format!("tree:{from}");
        if !self.files.reading.insert(key.clone()) {
            return;
        }
        let (worktree, from, expanded) = (worktree.to_string(), from.to_string(), self.files.expanded.clone());
        cx.spawn(async move |this, cx| {
            let (root, at) = (worktree.clone(), from.clone());
            let (listed, ignored) = cx
                .background_executor()
                .spawn(async move { (list_visible(&at, &expanded), with_ignored.then(|| files::ignored_paths(&root))) })
                .await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                shell.files.reading.remove(&key);
                let mut changed = false;
                for (directory, entries) in listed {
                    if shell.files.listings.get(&directory).is_none_or(|old| **old != entries) {
                        shell.files.listings.insert(directory, Arc::new(entries));
                        changed = true;
                    }
                }
                if let Some(ignored) = ignored {
                    if shell.files.ignored.get(&worktree).is_none_or(|old| **old != ignored) {
                        shell.files.ignored.insert(worktree, Arc::new(ignored));
                        changed = true;
                    }
                }
                if changed {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Opens a file as a page and shows where it lives: its worktree's Files tree unfolds
    /// down to it, each folder on the way is listed, and the sidebar scrolls to its row once
    /// the row is there. A file outside the tab's worktrees just opens.
    pub fn reveal_file(&mut self, path: &str, beside: bool, cx: &mut Context<Self>) {
        let root = self.sidebar_paths().into_iter().find(|root| path.starts_with(&format!("{root}/")));
        if let Some(root) = root {
            use crate::workbench::sidebar::fold_key;
            self.folds.remove(&fold_key("collapsed", &root));
            self.folds.insert(fold_key("files", &root));
            // The folders down to the file, deepest first.
            let mut chain = Vec::new();
            let mut folder = path.rsplit_once('/').map(|(folder, _)| folder).unwrap_or(&root);
            while folder.len() > root.len() {
                chain.push(folder.to_string());
                folder = folder.rsplit_once('/').map(|(folder, _)| folder).unwrap_or(&root);
            }
            for folder in &chain {
                self.files.expanded.insert(folder.clone());
            }
            // The tree from its root, and each folder by itself in case the root is being read
            // already with the folders that were open before.
            self.read_tree(&root, cx);
            for folder in chain.iter().rev() {
                self.read_folders(&root, folder, false, cx);
            }
            *self.sidebar_reveal.borrow_mut() = Some(path.to_string());
        }
        self.load_file(path, cx);
        self.panes(|layout| layout.display(&Page::file(path), beside, false));
        cx.notify();
    }

    /// Opens or folds one folder of a tree; opening reads it, and what is open inside it.
    pub fn toggle_folder(&mut self, worktree: &str, folder: &str, cx: &mut Context<Self>) {
        if !self.files.expanded.remove(folder) {
            self.files.expanded.insert(folder.to_string());
            self.read_folders(worktree, folder, false, cx);
        }
    }

    /// Reads a file for its page. Asked again for a file already shown, it publishes only
    /// when the file is no longer what is on the page.
    pub fn load_file(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.files.reading.insert(path.to_string()) {
            return;
        }
        let generation = self.files.generations.entry(path.to_string()).or_default();
        *generation += 1;
        let (generation, at, store) = (*generation, path.to_string(), self.files.store.clone());
        cx.spawn(async move |this, cx| {
            let file = at.clone();
            let read = cx.background_executor().spawn(async move { read(&store, &file) }).await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                shell.files.reading.remove(&at);
                if shell.files.generations.get(&at) != Some(&generation) {
                    return;
                }
                if shell.files.docs.get(&at).is_some_and(|doc| *doc.preview == read.preview) {
                    return;
                }
                // A page already scrolled keeps its place when the file is written again.
                let list = match shell.files.docs.remove(&at) {
                    Some(old) if old.blocks.len() == read.blocks.len() => old.list,
                    _ => ListState::new(read.blocks.len(), ListAlignment::Top, px(800.0)),
                };
                let path = at.clone();
                shell.files.docs.insert(
                    at,
                    Doc {
                        preview: Arc::new(read.preview),
                        lines: Arc::new(read.lines),
                        blocks: Arc::new(read.blocks),
                        list,
                        image: read.image.map(Into::into),
                    },
                );
                shell.sync_editor(&path, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Drops what was read of files no pane holds any more, keeping where the reader was in each.
    pub fn forget_closed_files(&mut self, open: &HashSet<String>, cx: &gpui::App) {
        self.files.docs.retain(|path, _| open.contains(path));
        self.files.generations.retain(|path, _| open.contains(path));
        let closing: Vec<String> = self.files.editors.keys().filter(|path| !open.contains(*path)).cloned().collect();
        for path in closing {
            if let Some(editor) = self.files.editors.remove(&path) {
                let views = &mut self.files.views;
                views.retain(|(kept, _)| *kept != path);
                views.push_back((path, editor.read(cx).view_state()));
                while views.len() > VIEW_STATES {
                    views.pop_front();
                }
            }
        }
    }

    // MARK: A new file or folder

    /// Starts naming something in `parent`: the tree and the folder are unfolded so the row
    /// has somewhere to be, and the field takes the keyboard.
    pub fn start_new_entry(&mut self, worktree: &str, parent: &str, directory: bool, window: &mut gpui::Window, cx: &mut Context<Self>) {
        if self.folds.insert(crate::workbench::sidebar::fold_key("files", worktree)) {
            self.read_tree(worktree, cx);
        }
        if parent != worktree && self.files.expanded.insert(parent.to_string()) {
            self.read_folders(worktree, parent, false, cx);
        }
        let input = cx.new(|cx| TextInput::new(if directory { "Folder name" } else { "File name" }, cx));
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Submitted(name) => this.create_entry(name.clone(), window, cx),
            InputEvent::Cancelled => {
                this.files.new_entry = None;
                cx.notify();
            }
            // Typing again takes the complaint about the last name away.
            InputEvent::Changed(_) => {
                if this.files.new_entry.as_mut().and_then(|draft| draft.problem.take()).is_some() {
                    cx.notify();
                }
            }
        })
        .detach();
        window.focus(&gpui::Focusable::focus_handle(input.read(cx), cx), cx);
        self.files.new_entry =
            Some(NewEntry { worktree: worktree.to_string(), parent: parent.to_string(), directory, input, problem: None });
        cx.notify();
    }

    /// Makes what is being named. A name with folders in it (`models/user.rs`) makes them
    /// along the way; a file opens as a page, a folder unfolds. Nothing is ever made over
    /// something that is there: the row stays and says why.
    fn create_entry(&mut self, name: String, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let Some(draft) = &self.files.new_entry else { return };
        // Return on an empty field is a change of mind, not an error to be told about.
        if name.trim().is_empty() {
            self.files.new_entry = None;
            cx.notify();
            return;
        }
        let (worktree, parent, directory) = (draft.worktree.clone(), draft.parent.clone(), draft.directory);
        cx.spawn_in(window, async move |this, cx| {
            let within = parent.clone();
            let made = cx.background_executor().spawn(async move { files::create(&name, &within, directory) }).await;
            let _ = this.update_in(cx, |shell: &mut Shell, window, cx| {
                match made {
                    Ok(path) => {
                        shell.files.new_entry = None;
                        // Folders the name carried are unfolded down to what was made.
                        let mut folder = path.rsplit_once('/').map_or(String::new(), |(folder, _)| folder.to_string());
                        while folder.len() > parent.len() && folder.starts_with(&parent) {
                            shell.files.expanded.insert(folder.clone());
                            folder = folder.rsplit_once('/').map_or(String::new(), |(folder, _)| folder.to_string());
                        }
                        if directory {
                            shell.files.expanded.insert(path.clone());
                        }
                        shell.files.reading.remove(&format!("tree:{worktree}"));
                        shell.read_tree(&worktree, cx);
                        // A new file is an untracked change: the tree colours it and Changes lists it.
                        if shell.changes.contains_key(&worktree) {
                            shell.load_changes(&worktree, cx);
                        }
                        if !directory {
                            shell.run(Act::RevealFile { path, beside: false }, window, cx);
                        }
                    }
                    Err(error) => {
                        if let Some(draft) = shell.files.new_entry.as_mut() {
                            draft.problem = Some(error.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    // MARK: Editing and saving

    /// Brings a file's editor in line with what was just read of it: makes one for text, and
    /// puts the file's text in one that holds nothing unsaved. While a file is unsaved a read
    /// never replaces what is on screen; it is still made, for the stamp that says the file
    /// has been written since.
    fn sync_editor(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(doc) = self.files.docs.get(path) else { return };
        let preview = doc.preview.clone();
        if !matches!(preview.kind, PreviewKind::Text { .. } | PreviewKind::Markdown) {
            self.files.editors.remove(path);
            return;
        }
        // A saved buffer goes once the reader has read the same text back.
        self.files.edits.drop_if_saved(path, &preview.text);
        let held = self.files.edits.text(path).map(str::to_string);
        // Markdown read as source wraps at the pane's edge while it is within its budget; over
        // it, as code does, it runs on and scrolls sideways.
        let wraps = preview.kind == PreviewKind::Markdown && preview.allows_markdown_preview;
        if let Some(editor) = self.files.editors.get(path) {
            editor.update(cx, |editor, cx| {
                if held.is_none() {
                    editor.set_text(&preview.text, cx);
                }
                if editor.wrap != wraps {
                    editor.wrap = wraps;
                    cx.notify();
                }
            });
            return;
        }
        let text = held.unwrap_or_else(|| preview.text.clone());
        let editor = cx.new(|cx| {
            let mut editor = Editor::new(&text, cx);
            // Text the app could not write back unchanged, or could not lay out, is only read.
            editor.read_only = !preview.is_valid_utf8 || editor.too_wide();
            editor.language = baboon_core::syntax::Language::of(path);
            editor.wrap = wraps;
            editor
        });
        // A link's line wins over where the reader was; else the reader is put back there.
        let kept = self.files.views.iter().position(|(kept, _)| kept == path).and_then(|at| self.files.views.remove(at));
        if let Some(line) = self.files.reveals.remove(path) {
            editor.update(cx, |editor, cx| editor.go_to_line(line, cx));
        } else if let Some((_, state)) = kept {
            editor.update(cx, |editor, cx| editor.restore(&state, cx));
        }
        let at = path.to_string();
        cx.subscribe(&editor, move |shell: &mut Shell, editor, _: &EditorEvent, cx| shell.typed(&at, &editor, cx)).detach();
        self.files.editors.insert(path.to_string(), editor);
    }

    /// Opens what a link leads to: a file in the focused pane, at its line and as its source;
    /// a web address in the browser.
    pub fn open_link(&mut self, target: baboon_core::terminal_links::Target, cx: &mut Context<Self>) {
        self.open_link_in(target, false, cx);
    }

    /// As [`open_link`], for a file ⌘-clicked in a hosted terminal: it opens beside the
    /// terminal's pane and is shown in the file tree when it is in one of the tab's worktrees.
    pub fn open_terminal_link(&mut self, target: baboon_core::terminal_links::Target, cx: &mut Context<Self>) {
        self.open_link_in(target, true, cx);
    }

    fn open_link_in(&mut self, target: baboon_core::terminal_links::Target, from_terminal: bool, cx: &mut Context<Self>) {
        match target {
            baboon_core::terminal_links::Target::Url(url) => cx.open_url(&url),
            baboon_core::terminal_links::Target::File { path, line } => {
                if let Some(line) = line {
                    // A line is a line of the source, whatever the file's page would show.
                    self.files.as_source.insert(path.clone());
                    match self.files.editors.get(&path) {
                        Some(editor) => editor.update(cx, |editor, cx| editor.go_to_line(line, cx)),
                        None => {
                            self.files.reveals.insert(path.clone(), line);
                        }
                    }
                }
                if from_terminal {
                    self.reveal_file(&path, true, cx);
                } else {
                    self.load_file(&path, cx);
                    self.panes(|layout| layout.display(&Page::file(&path), false, false));
                    cx.notify();
                }
            }
        }
    }

    /// The editor's text changed. Only a change in *whether* the file is unsaved redraws
    /// anything of the shell's; the text changes with every keystroke.
    fn typed(&mut self, path: &str, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let Some(doc) = self.files.docs.get(path) else { return };
        if self.files.edits.edited(editor.read(cx).text(), path, &doc.preview.text, doc.preview.stamp) {
            self.files.problems.remove(path);
            cx.notify();
        }
    }

    /// The file the focused pane is showing, when it is showing one.
    pub fn focused_file(&self) -> Option<String> {
        self.selection.workbench.as_ref()?;
        match self.selection.layout_for(None).focused_page() {
            Page::File { path } => Some(path),
            _ => None,
        }
    }

    /// Something wrote the file after the text being edited was read: measured against the
    /// stamp the edits are based on, which is what a save will check.
    pub fn changed_on_disk(&self, path: &str) -> bool {
        let (Some(doc), Some(base)) = (self.files.docs.get(path), self.files.edits.base(path)) else { return false };
        self.files.edits.is_dirty(path) && doc.preview.stamp.is_some_and(|stamp| stamp != base)
    }

    /// Writes a file: what its editor holds, down to the last keystroke. Unless `force`, the
    /// file has to be as it was when its text was read; when it is not, the conflict asks
    /// rather than writing over what arrived meanwhile. One write at a time per file: a
    /// second ⌘S would otherwise expect the stamp from before the first, and conflict with
    /// itself.
    pub fn save_file(&mut self, path: &str, force: bool, cx: &mut Context<Self>) {
        if !force && !self.files.edits.is_dirty(path) {
            return;
        }
        let held = match (force, &self.files.conflict) {
            (true, Some(conflict)) if conflict.path == path => Some(conflict.text.clone()),
            _ => None,
        };
        let text = held
            .or_else(|| self.files.editors.get(path).map(|editor| editor.read(cx).text().to_string()))
            .or_else(|| self.files.edits.text(path).map(str::to_string));
        let Some(text) = text else { return };
        if !self.files.saving.insert(path.to_string()) {
            return;
        }
        let expecting = if force { None } else { self.files.edits.base(path) };
        let path = path.to_string();
        cx.spawn(async move |this, cx| {
            let (at, body) = (path.clone(), text.clone());
            let written = cx.background_executor().spawn(async move { files::write(&body, &at, expecting) }).await;
            let _ = this.update(cx, |shell: &mut Shell, cx| {
                shell.files.saving.remove(&path);
                match written {
                    Ok(stamp) => {
                        shell.files.edits.mark_saved(&path, &text, Some(stamp));
                        shell.files.problems.remove(&path);
                        if shell.files.conflict.as_ref().is_some_and(|conflict| conflict.path == path) {
                            shell.files.conflict = None;
                        }
                        // The reader reads it back (which lets the buffer go), and git is
                        // asked again: a saved file is a change.
                        shell.load_file(&path, cx);
                        let inside: Vec<String> =
                            shell.changes.keys().filter(|root| path.starts_with(&format!("{root}/"))).cloned().collect();
                        for root in inside {
                            shell.load_changes(&root, cx);
                        }
                    }
                    Err(files::FileWriteError::ChangedOnDisk(_)) => {
                        shell.files.conflict = Some(SaveConflict { path: path.clone(), text });
                    }
                    Err(error) => {
                        shell.files.problems.insert(path.clone(), error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Throws the unsaved edits away: the editor shows the file as it was last read, and the
    /// file is read again.
    pub fn revert_file(&mut self, path: &str, cx: &mut Context<Self>) {
        self.files.edits.discard(path);
        self.files.problems.remove(path);
        if self.files.conflict.as_ref().is_some_and(|conflict| conflict.path == path) {
            self.files.conflict = None;
        }
        if let (Some(editor), Some(doc)) = (self.files.editors.get(path), self.files.docs.get(path)) {
            let text = doc.preview.text.clone();
            editor.update(cx, |editor, cx| editor.set_text(&text, cx));
        }
        self.load_file(path, cx);
        cx.notify();
    }
}

// MARK: The tree's rows

/// One row of a tree, in the order it is listed.
#[derive(Debug, Clone, PartialEq)]
pub struct TreeRow {
    pub entry: FileEntry,
    pub level: usize,
    /// A folder: whether it is open. A file: `None`.
    pub open: Option<bool>,
    pub ignored: bool,
    /// Path under the worktree.
    pub relative: String,
}

/// A tree's rows as far as it is open and read. `None` until its root has been listed.
pub fn tree_rows(files: &Files, worktree: &str) -> Option<Vec<TreeRow>> {
    let root = files.listings.get(worktree)?;
    let ignored = files.ignored.get(worktree);
    let mut out = Vec::new();
    // Depth first, each folder's rows directly under it.
    let mut stack: Vec<(Arc<Vec<FileEntry>>, usize, usize)> = vec![(root.clone(), 0, 0)];
    while let Some((entries, index, level)) = stack.pop() {
        let Some(entry) = entries.get(index) else { continue };
        stack.push((entries.clone(), index + 1, level));
        let relative = entry.path.strip_prefix(worktree).unwrap_or(&entry.path).trim_start_matches('/').to_string();
        let is_ignored = ignored.is_some_and(|ignored| files::is_ignored(&relative, entry.is_directory, ignored));
        let open = entry.is_directory.then(|| files.expanded.contains(&entry.path));
        out.push(TreeRow { entry: entry.clone(), level, open, ignored: is_ignored, relative });
        if open == Some(true) {
            if let Some(children) = files.listings.get(&entry.path) {
                stack.push((children.clone(), 0, level + 1));
            }
        }
    }
    Some(out)
}

/// The explorer's icons: the bundled Material Icon Theme and which of its pictures are at
/// hand. The folder is listed once, when the theme is read, so that drawing a row never asks
/// the disk whether a picture exists. Owner: the shell, for as long as the app runs; nothing
/// is evicted, since the theme does not change under a running app.
pub struct FileIcons {
    theme: baboon_core::file_icons::Theme,
    available: HashSet<String>,
}

impl FileIcons {
    /// The theme in a `file-icons` folder; none when the app was built without it.
    pub fn at(root: &std::path::Path) -> Option<FileIcons> {
        let theme = baboon_core::file_icons::Theme::at(root)?;
        let available = std::fs::read_dir(theme.icons_directory.as_ref()?)
            .ok()?
            .filter_map(|entry| entry.ok()?.file_name().to_str()?.strip_suffix(".svg").map(str::to_string))
            .collect();
        Some(FileIcons { theme, available })
    }

    /// The picture for a file or a folder by its name, when the theme has one.
    pub fn picture(&self, name: &str, directory: bool, open: bool) -> Option<std::path::PathBuf> {
        let icon = if directory { self.theme.icon_name_for_folder(name, open) } else { self.theme.icon_name_for_file(name) };
        self.available.contains(icon).then(|| self.theme.icons_directory.as_ref().map(|folder| folder.join(format!("{icon}.svg"))))?
    }
}

/// What stands for a file or a folder in a row, a tab or a page's head: the icon theme's
/// picture, as an editor's explorer shows it; without the theme, a glyph and a colour by kind.
pub fn entry_icon(shell: &Shell, name: &str, directory: bool, open: bool, size: f32, dim: bool) -> AnyElement {
    let palette = &shell.palette;
    let fade = if dim { 0.5 } else { 1.0 };
    if let Some(picture) = shell.file_icons.as_ref().and_then(|icons| icons.picture(name, directory, open)) {
        return gpui::img(picture).flex_none().size(pt(size + 2.0)).opacity(fade).into_any_element();
    }
    if directory {
        return icon("folder").size(pt(size)).text_color(palette.blue().opacity(fade)).into_any_element();
    }
    let (glyph, tint) = file_glyph(palette, name);
    icon(glyph).size(pt(size)).text_color(tint.opacity(fade)).into_any_element()
}

/// The glyph and colour that stand for a kind of file.
pub fn file_glyph(palette: &Palette, name: &str) -> (&'static str, Hsla) {
    use baboon_core::file_icons::Tint;
    let (symbol, tint) = baboon_core::file_icons::fallback_for_file(name);
    let glyph = match symbol {
        "photo" => "photo",
        "terminal" => "terminal",
        "globe" => "globe",
        "lock" => "lock",
        "doc.text" | "doc.richtext" => "file-text",
        "curlybraces" | "curlybraces.square" | "swift" | "chevron.left.forwardslash.chevron.right" => "code",
        _ => "file",
    };
    let colour = match tint {
        Tint::Orange => palette.orange(),
        Tint::Blue => palette.blue(),
        Tint::Yellow => palette.yellow(),
        Tint::Purple => palette.purple(),
        Tint::Green | Tint::Teal => palette.green(),
        Tint::Red => palette.red(),
        Tint::Gray | Tint::Secondary => palette.secondary(),
    };
    (glyph, colour)
}

// MARK: The page

fn size_text(bytes: u64) -> String {
    match bytes {
        0..=1023 => format!("{bytes} bytes"),
        1024..=1_048_575 => format!("{:.1} KB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

/// The file's page: a head that names it, then what it holds.
/// Under this the head keeps to glyphs, and leaves the count of lines out.
const TIGHT: f32 = 620.0;

pub fn page(shell: &Shell, path: &str, worktrees: &[baboon_core::models::Worktree], width: f32, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let name = path.rsplit('/').next().unwrap_or(path).to_string();
    let root = worktrees
        .iter()
        .map(|worktree| worktree.path.as_str())
        .filter(|root| path.starts_with(&format!("{root}/")))
        .max_by_key(|root| root.len());
    let within = root.map_or(path, |root| &path[root.len() + 1..]).to_string();
    // What git says of the file, once its worktree's changes have been read.
    let status = root
        .and_then(|root| shell.changes.get(root))
        .and_then(|state| state.list.as_ref())
        .and_then(|list| list.files.iter().find(|file| file.path == within).map(|file| file.status));
    let tight = width < TIGHT;
    let dirty = shell.files.edits.is_dirty(path);
    let mut head = crate::controls::page_head(palette)
        .overflow_hidden()
        .children(crate::workbench::whose(shell, worktrees, path, cx))
        .child(entry_icon(shell, &name, false, false, 18.0, false))
        .child(crate::controls::head_titles(palette, name.clone(), Some(within).filter(|within| *within != name).map(SharedString::from)))
        .children(status.map(|status| crate::changes::status_tag(palette, status)))
        // The editor's dot: this file has been typed into and not saved.
        .children(dirty.then(|| div().flex_none().size(pt(8.0)).rounded_full().bg(palette.accent)))
        // Something has written the file since: saving will ask before it goes over that.
        .children(shell.changed_on_disk(path).then(|| icon("warning").flex_none().size(pt(12.0)).text_color(palette.orange())))
        .child(div().flex_1());

    let Some(doc) = shell.files.docs.get(path) else {
        // A page restored with the window has nothing read yet: ask once, after this frame.
        let (weak, at) = (cx.entity().downgrade(), path.to_string());
        cx.defer(move |cx| {
            let _ = weak.update(cx, |shell, cx| shell.load_file(&at, cx));
        });
        return div()
            .flex()
            .flex_col()
            .size_full()
            .child(head)
            .child(empty_state(palette, "file", &name, "Reading…", None).size_full())
            .into_any_element();
    };
    let preview = &doc.preview;
    let is_markdown = preview.kind == PreviewKind::Markdown;
    // A page is laid out from what was read; with unsaved source behind it, the source shows.
    let previewing = is_markdown && preview.allows_markdown_preview && !shell.files.as_source.contains(path) && !dirty;
    let editor = shell.files.editors.get(path).cloned();
    if !tight && matches!(preview.kind, PreviewKind::Text { .. } | PreviewKind::Markdown) {
        // What is on screen is counted: the editor's text when there is one.
        let (count, too_wide) = match &editor {
            Some(editor) => {
                let editor = editor.read(cx);
                let text = editor.text();
                (if text.is_empty() { 0 } else { editor.buffer.line_count() - usize::from(text.ends_with('\n')) }, editor.too_wide())
            }
            None => (if preview.text.is_empty() { 0 } else { doc.lines.len() - usize::from(preview.text.ends_with('\n')) }, false),
        };
        head = head.child(div().flex_none().text_size(pt(11.5)).text_color(palette.tertiary()).child(format!(
            "{count} {}{}",
            if count == 1 { "line" } else { "lines" },
            if !preview.is_valid_utf8 {
                " · not UTF-8, read-only"
            } else if too_wide {
                " · a very long line, read-only"
            } else {
                ""
            }
        )));
    }
    if let Some(stamp) = preview.stamp.filter(|_| matches!(preview.kind, PreviewKind::Image | PreviewKind::Binary | PreviewKind::TooLarge))
    {
        head = head.child(div().flex_none().text_size(pt(11.5)).text_color(palette.tertiary()).child(size_text(stamp.size)));
    }
    if is_markdown {
        if preview.allows_markdown_preview {
            let mut modes = crate::controls::segmented_well(palette);
            for (wanted, id, title, glyph) in
                [(true, "file-mode-preview", "Preview", "file-text"), (false, "file-mode-source", "Source", "code")]
            {
                let at = path.to_string();
                modes = modes.child(choice(palette, id, title, glyph, previewing == wanted, tight).on_click(cx.listener(
                    move |this, _, window, cx| this.run(Act::ShowMarkdownSource { path: at.clone(), source: !wanted }, window, cx),
                )));
            }
            head = head.child(modes);
        } else {
            // Over the budget of what is laid out natively: say so rather than quietly differ.
            head = head
                .child(div().flex_none().text_size(pt(11.5)).text_color(palette.orange()).child("Too long to preview · shown as source"));
        }
    }

    if let Some(problem) = shell.files.problems.get(path) {
        head = head
            .child(div().flex_none().max_w(pt(320.0)).truncate().text_size(pt(11.5)).text_color(palette.orange()).child(problem.clone()));
    }
    // Only while there is something to save: the dot is the mark, and a button that can never
    // act is noise on every other file.
    if dirty {
        let (save, revert) = (path.to_string(), path.to_string());
        head = head
            .child(
                pill_button(palette, "file-save", None, "Save", true)
                    .on_click(cx.listener(move |this, _, window, cx| this.run(Act::SaveFile(Some(save.clone())), window, cx))),
            )
            .child(
                pill_button(palette, "file-revert", None, "Revert", false)
                    .on_click(cx.listener(move |this, _, window, cx| this.run(Act::RevertFile(revert.clone()), window, cx))),
            );
    }
    if !matches!(preview.kind, PreviewKind::Missing(_)) {
        let at = path.to_string();
        head = head.child(
            pill_button(palette, "file-open-cursor", Some("window"), if tight { "" } else { "Open in Cursor" }, false)
                .tip(palette, "Open this file in Cursor")
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::OpenFileInCursor(at.clone()), window, cx))),
        );
    }
    let (at, base) = (path.to_string(), root.map(str::to_string));
    head = head.child(
        crate::controls::icon_button(palette, "file-more", "more", 14.0)
            .tip(palette, "More: reveal this file in Finder, copy its path")
            .on_click(cx.listener(move |this, _, window, cx| {
                let items = crate::pod_menu::finder(&at, base.as_deref());
                this.open_menu(window.mouse_position(), items, cx);
            })),
    );
    // A save that found the file written since it was opened asks here, on its page.
    let conflict = shell.files.conflict.as_ref().filter(|conflict| conflict.path == path).map(|_| {
        let over = path.to_string();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(10.0))
            .w_full()
            .px(pt(12.0))
            .py(pt(8.0))
            .bg(palette.orange().opacity(0.12))
            .border_b_1()
            .border_color(palette.orange().opacity(0.35))
            .child(icon("warning").flex_none().size(pt(13.0)).text_color(palette.orange()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(pt(2.0))
                    .child(div().text_size(pt(12.5)).font_weight(FontWeight::SEMIBOLD).child(format!("{name} has changed on disk")))
                    .child(div().text_size(pt(11.5)).text_color(palette.secondary()).child(
                        "Something wrote this file after it was opened here — an agent, most likely. Saving puts what is on screen over what is there now; the version on disk is gone. Cancel to look at it first.",
                    )),
            )
            .child(
                pill_button(palette, "file-save-anyway", None, "Save Anyway", true)
                    .on_click(cx.listener(move |this, _, window, cx| this.run(Act::SaveAnyway(over.clone()), window, cx))),
            )
            .child(
                pill_button(palette, "file-conflict-cancel", None, "Cancel", false)
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::DismissConflict, window, cx))),
            )
    });

    let body: AnyElement = match &preview.kind {
        PreviewKind::Missing(reason) => {
            empty_state(palette, "warning", "This file is not there", reason, None).size_full().into_any_element()
        }
        PreviewKind::Binary => {
            empty_state(palette, "file", "Binary file", "This file is not text, so there is nothing to read here.", None)
                .size_full()
                .into_any_element()
        }
        PreviewKind::TooLarge => {
            empty_state(palette, "file", "Too large to show", "This file is over the limit of what is read into a pane.", None)
                .size_full()
                .into_any_element()
        }
        PreviewKind::Image => match &doc.image {
            Some(image) => div()
                .flex()
                .size_full()
                .items_center()
                .justify_center()
                .p(pt(24.0))
                .child(img(image.clone()).max_w_full().max_h_full().object_fit(ObjectFit::Contain))
                .into_any_element(),
            None => empty_state(palette, "photo", "No preview for this kind of picture", "Open it in another app to see it.", None)
                .size_full()
                .into_any_element(),
        },
        PreviewKind::Markdown if previewing => {
            let (blocks, palette) = (doc.blocks.clone(), palette.clone());
            // Links and pictures are found from the document's own folder.
            let folder = path.rsplit_once('/').map(|(folder, _)| folder.to_string());
            let within = markdown::Page {
                key: SharedString::from(format!("md-{path}")),
                open: Some(Shell::link_opener(folder.clone(), cx)),
                base: folder,
            };
            div()
                .flex()
                .size_full()
                .justify_center()
                .text_size(pt(markdown::DOCUMENT))
                .line_height(pt(23.0))
                .child(
                    list(doc.list.clone(), move |index, _, _| {
                        div()
                            .w_full()
                            .px(pt(32.0))
                            .child(markdown::document_block_in(&palette, &blocks[index], &within, index))
                            .into_any_element()
                    })
                    // A centred reading column, as wide as a page reads well.
                    .max_w(pt(880.0))
                    .size_full()
                    .py(pt(24.0)),
                )
                .into_any_element()
        }
        PreviewKind::Text { .. } | PreviewKind::Markdown => {
            if let Some(editor) = &editor {
                let colors = Colors {
                    ground: palette.editor,
                    numbers: palette.tertiary(),
                    caret: palette.accent,
                    selection: palette.accent.opacity(0.28),
                    current_line: palette.primary(0.045),
                    syntax: crate::editor::syntax_colors(palette),
                    found: palette.yellow().opacity(0.3),
                    bar: palette.editor,
                    text: palette.text(),
                    quiet: palette.secondary(),
                    line: palette.primary(0.12),
                };
                editor.update(cx, |editor, _| editor.colors = colors);
                div()
                    .size_full()
                    .bg(palette.editor)
                    .font_family(crate::terminal::FONT)
                    .text_size(pt(12.0))
                    .text_color(palette.text())
                    .child(editor.clone())
                    .into_any_element()
            } else if preview.text.is_empty() {
                empty_state(palette, "file", "Empty file", "There is nothing in this file yet.", None).size_full().into_any_element()
            } else {
                let (lines, palette) = (doc.lines.clone(), palette.clone());
                // A file that ends in a newline has no last, empty line to number.
                let count = lines.len() - usize::from(preview.text.ends_with('\n'));
                let digits = count.to_string().len().max(3) as f32;
                uniform_list("file-lines", count, move |range, _, _| {
                    range
                        .map(|index| {
                            div()
                                .flex()
                                .items_center()
                                .w_full()
                                .h(pt(ROW))
                                .child(
                                    div()
                                        .flex_none()
                                        .w(pt(digits * 7.6 + 26.0))
                                        .pr(pt(14.0))
                                        .text_right()
                                        .text_color(palette.tertiary())
                                        .child((index + 1).to_string()),
                                )
                                .child(div().flex_1().min_w_0().whitespace_nowrap().child(lines[index].clone()))
                        })
                        .collect()
                })
                .size_full()
                .font_family(crate::terminal::FONT)
                .text_size(pt(12.0))
                .into_any_element()
            }
        }
    };
    div()
        .flex()
        .flex_col()
        .size_full()
        .child(head)
        .children(conflict)
        .child(div().flex_1().min_h_0().w_full().overflow_hidden().child(body))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(label: &str) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("baboon-app-files-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("src/deep/er")).unwrap();
        std::fs::create_dir_all(folder.join("docs")).unwrap();
        for (path, text) in [
            ("README.md", "# hi\n"),
            ("src/main.rs", "fn main() {}\n"),
            ("src/deep/one.rs", ""),
            ("src/deep/er/two.rs", ""),
            ("docs/guide.md", ""),
        ] {
            std::fs::write(folder.join(path), text).unwrap();
        }
        folder
    }

    fn shown(files: &Files, root: &str) -> Vec<String> {
        tree_rows(files, root)
            .unwrap()
            .iter()
            .map(|row| format!("{}{}{}", "  ".repeat(row.level), row.relative, if row.open == Some(true) { " ▾" } else { "" }))
            .collect()
    }

    #[test]
    fn only_folders_open_under_open_folders_are_listed() {
        let folder = folder("visible");
        let root = folder.to_str().unwrap().to_string();
        let mut files = Files::default();
        assert_eq!(tree_rows(&files, &root), None, "nothing until the root is read");
        // `er` is remembered open, but `deep` above it is not: it is not read.
        files.expanded = [format!("{root}/src"), format!("{root}/src/deep/er")].into();
        let listed = list_visible(&root, &files.expanded);
        let mut directories: Vec<&str> = listed.iter().map(|(directory, _)| &directory[root.len()..]).collect();
        directories.sort();
        assert_eq!(directories, ["", "/src"]);
        for (directory, entries) in listed {
            files.listings.insert(directory, Arc::new(entries));
        }
        assert_eq!(
            shown(&files, &root),
            ["docs", "src ▾", "  src/deep", "  src/main.rs", "README.md"],
            "folders first, a folder's rows under it"
        );
        // Opening `deep` reads it and, with it, the folder open inside it.
        files.expanded.insert(format!("{root}/src/deep"));
        let mut under: Vec<String> = list_visible(&format!("{root}/src/deep"), &files.expanded)
            .into_iter()
            .map(|(directory, _)| directory[root.len()..].to_string())
            .collect();
        under.sort();
        assert_eq!(under, ["/src/deep", "/src/deep/er"]);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn ignored_rows_are_marked_by_what_git_ignores() {
        let folder = folder("ignored");
        let root = folder.to_str().unwrap().to_string();
        let mut files = Files { expanded: [format!("{root}/src")].into(), ..Default::default() };
        for (directory, entries) in list_visible(&root, &files.expanded) {
            files.listings.insert(directory, Arc::new(entries));
        }
        files.ignored.insert(root.clone(), Arc::new(["docs/".to_string(), "src/main.rs".to_string()].into()));
        let ignored: Vec<String> =
            tree_rows(&files, &root).unwrap().into_iter().filter(|row| row.ignored).map(|row| row.relative).collect();
        assert_eq!(ignored, ["docs", "src/main.rs"]);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_file_reads_into_what_its_page_draws() {
        let folder = folder("read");
        let store = Mutex::new(FilePreviewStore::default());
        std::fs::write(folder.join("a.rs"), "fn a() {\n\tlet x = 1;\r\n}\n").unwrap();
        let source = read(&store, folder.join("a.rs").to_str().unwrap());
        assert_eq!(source.lines, ["fn a() {", "    let x = 1;", "}", ""], "tabs widened, carriage returns dropped");
        assert!(source.blocks.is_empty() && source.image.is_none());
        std::fs::write(folder.join("b.md"), "# Title\n\nSee [the guide][g].\n\n[g]: https://example.com\n").unwrap();
        let page = read(&store, folder.join("b.md").to_str().unwrap());
        assert_eq!(page.preview.kind, PreviewKind::Markdown);
        assert_eq!(page.blocks.len(), 2, "a heading and a paragraph; the reference definition is not a paragraph");
        let missing = read(&store, folder.join("nope.txt").to_str().unwrap());
        assert!(matches!(missing.preview.kind, PreviewKind::Missing(_)));
        assert_eq!(image_format("a/b.PNG"), Some(ImageFormat::Png));
        assert_eq!(image_format("a/b.heic"), None);
        let _ = std::fs::remove_dir_all(&folder);
    }
}

//! The file tree in the Workbench sidebar and the editing that happens from it: folders listed
//! as they unfold, re-read while they show (agents write files as they go), ignored paths
//! dimmed, a new file or folder named in the tree, and what was typed into a file saved.
//!
//! This is the state and what each action does to it. Every read of the disk here is a plain
//! call: the window runs them on a worker and publishes the result, sharing one read per
//! folder; nothing here belongs on the thread that draws. Everything
//! that touches the disk goes through `files` — which never creates over something already
//! there and saves in place — and what is typed and not yet saved is `DocumentEdits`, which is
//! never evicted.

use crate::changes::{ChangedFile, Status};
use crate::documents::DocumentEdits;
use crate::files::{self, FileEntry, FileStamp, FileWriteError};
use crate::scripts::{self, Package, Script};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// How far a worktree's file tree is unfolded, as the three states one button cycles through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileTreeFold {
    /// Every folder closed.
    Collapsed,
    /// The top-level folders open, nothing deeper.
    TopLevel,
    /// Every folder open (ignored ones aside).
    Expanded,
}

impl FileTreeFold {
    pub fn next(self) -> FileTreeFold {
        match self {
            FileTreeFold::Collapsed => FileTreeFold::TopLevel,
            FileTreeFold::TopLevel => FileTreeFold::Expanded,
            FileTreeFold::Expanded => FileTreeFold::Collapsed,
        }
    }

    /// What a click does from here (the icon and tooltip show the *next* state).
    pub fn action_title(self) -> &'static str {
        match self.next() {
            FileTreeFold::Collapsed => "Fold every folder",
            FileTreeFold::TopLevel => "Open the top-level folders",
            FileTreeFold::Expanded => "Open every folder (ignored ones aside)",
        }
    }

    pub fn action_icon(self) -> &'static str {
        match self.next() {
            FileTreeFold::Collapsed => "arrow.down.right.and.arrow.up.left",
            FileTreeFold::TopLevel => "list.bullet.indent",
            FileTreeFold::Expanded => "arrow.up.left.and.arrow.down.right",
        }
    }
}

impl FileTreeFold {
    /// The glyph of what a click does from here, by the names the window's icons go by.
    pub fn action_glyph(self) -> &'static str {
        match self.next() {
            FileTreeFold::Collapsed => "collapse",
            FileTreeFold::TopLevel => "list-indent",
            FileTreeFold::Expanded => "expand",
        }
    }

    /// Where a tree stands, from the folders open anywhere: nothing of this worktree open,
    /// only top-level folders, or deeper.
    pub fn of<'a>(expanded: impl IntoIterator<Item = &'a String>, worktree_path: &str) -> FileTreeFold {
        let prefix = format!("{worktree_path}/");
        let mut open = expanded.into_iter().filter_map(|folder| folder.strip_prefix(&prefix)).peekable();
        if open.peek().is_none() {
            return FileTreeFold::Collapsed;
        }
        if open.any(|relative| relative.contains('/')) {
            FileTreeFold::Expanded
        } else {
            FileTreeFold::TopLevel
        }
    }

    /// The folders to open for this fold and every listing read on the way, in one walk: the
    /// top-level folders, or every folder git does not ignore, up to `limit` of them. Reads
    /// the disk; meant for a thread that is not the window's.
    pub fn walk(self, worktree_path: &str, ignored: &HashSet<String>, limit: usize) -> (HashSet<String>, Vec<(String, Vec<FileEntry>)>) {
        let prefix = format!("{worktree_path}/");
        let mut folders: HashSet<String> = HashSet::new();
        let mut listings: Vec<(String, Vec<FileEntry>)> = Vec::new();
        if self == FileTreeFold::Collapsed {
            return (folders, listings);
        }
        let deep = self == FileTreeFold::Expanded;
        let mut queue = vec![worktree_path.to_string()];
        while folders.len() < limit {
            let Some(directory) = queue.pop() else { break };
            let entries = files::list(&directory);
            if directory == worktree_path || deep {
                for entry in entries.iter().filter(|entry| entry.is_directory && !entry.is_symlink) {
                    if files::is_ignored(&entry.path[prefix.len()..], true, ignored) {
                        continue;
                    }
                    folders.insert(entry.path.clone());
                    if deep {
                        queue.push(entry.path.clone());
                    }
                }
            }
            listings.push((directory, entries));
        }
        (folders, listings)
    }
}

/// How far the whole sidebar is unfolded, as the three states one button cycles through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarFold {
    /// Some list under a repository is open.
    Expanded,
    /// Every repository open, every list under it folded.
    TreesFolded,
    /// Every repository folded.
    Collapsed,
}

impl SidebarFold {
    pub fn of(every_repository_folded: bool, any_list_open: bool) -> SidebarFold {
        match (every_repository_folded, any_list_open) {
            (true, _) => SidebarFold::Collapsed,
            (false, true) => SidebarFold::Expanded,
            (false, false) => SidebarFold::TreesFolded,
        }
    }

    pub fn next(self) -> SidebarFold {
        match self {
            SidebarFold::Expanded => SidebarFold::TreesFolded,
            SidebarFold::TreesFolded => SidebarFold::Collapsed,
            SidebarFold::Collapsed => SidebarFold::Expanded,
        }
    }

    /// What a click does from here (the glyph and the tooltip show the next state).
    pub fn action_title(self) -> &'static str {
        match self.next() {
            SidebarFold::Expanded => "Expand everything",
            SidebarFold::TreesFolded => "Fold the trees, keep every repository open",
            SidebarFold::Collapsed => "Fold every repository",
        }
    }

    pub fn action_glyph(self) -> &'static str {
        match self.next() {
            SidebarFold::Expanded => "expand",
            SidebarFold::TreesFolded => "fold-rows",
            SidebarFold::Collapsed => "collapse",
        }
    }
}

/// The name being typed for a new file or folder: the row that stands in the tree where the
/// thing will be, with a field in it, until it is named or given up on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewEntryDraft {
    pub id: Uuid,
    /// The folder it will be made in.
    pub parent: String,
    pub is_directory: bool,
    /// The worktree the folder belongs to, for the tree and the changes to be re-read.
    pub worktree_path: String,
}

/// A save asked for from outside the page that shows the file — ⌘S, the File menu. The page
/// takes it, asks its editor for exactly what it holds, and writes that.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SaveRequest {
    pub path: String,
    pub token: Uuid,
}

/// A save that found the file written since it was opened, waiting on the user's word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveConflict {
    pub id: Uuid,
    pub path: String,
    pub text: String,
}

/// What naming a new entry came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Created {
    /// The draft was no longer the one being named, or the field was empty: a change of mind.
    Nothing,
    /// A folder, now unfolded; the sidebar scrolls to `folder:<path>`.
    Folder(String),
    /// A file, for the caller to open as a page (and the changes to be re-read: a new file is
    /// an untracked change).
    File(String),
}

/// What a save came to.
#[derive(Debug, Clone, PartialEq)]
pub enum Saved {
    /// Written; the changes of the file's worktree want re-reading.
    Written(FileStamp),
    /// Another write of this file is under way: ⌘S twice in a row would otherwise send two
    /// writes that both expect the stamp from before the first, and the second would come back
    /// as a conflict with itself.
    Busy,
    /// The file was written by something else since it was opened; `save_conflict` asks.
    Conflict,
    Failed(String),
}

#[derive(Default)]
pub struct Explorer {
    pub expanded_file_trees: HashSet<String>,
    pub expanded_folders: HashSet<String>,
    pub expanded_scripts: HashSet<String>,
    pub expanded_script_packages: HashSet<String>,
    pub package_scripts: HashMap<String, Vec<Package>>,
    pub directory_listings: HashMap<String, Vec<FileEntry>>,
    /// What git ignores in each worktree, and when that was last read.
    pub ignored_paths: HashMap<String, HashSet<String>>,
    ignored_read_at: HashMap<String, f64>,
    trees_read_at: HashMap<String, f64>,
    pub changes_as_tree: bool,
    pub collapsed_change_folders: HashSet<String>,
    pub new_entry: Option<NewEntryDraft>,
    /// The row the sidebar should scroll to.
    pub sidebar_reveal: Option<String>,
    pub edits: DocumentEdits,
    saving: HashSet<String>,
    pub save_request: Option<SaveRequest>,
    pub save_conflict: Option<SaveConflict>,
}

fn toggle(set: &mut HashSet<String>, key: &str) -> bool {
    if !set.remove(key) {
        set.insert(key.to_string());
        return true;
    }
    false
}

fn parent_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

impl Explorer {
    /// Folders opened past this many stop the "open every folder" walk; a tree that size is not
    /// something to read in a sidebar.
    pub const FILE_TREE_OPEN_LIMIT: usize = 1500;
    /// A tree read this recently is not read again on navigation.
    pub const TREE_FRESHNESS: f64 = 30.0;
    /// Git's ignore rules are asked for at most this often per worktree.
    pub const IGNORED_FRESHNESS: f64 = 15.0;

    // MARK: Scripts

    /// Opens or folds a worktree's Scripts section, reading it the first time it is opened.
    pub fn toggle_scripts(&mut self, worktree_path: &str) {
        if toggle(&mut self.expanded_scripts, worktree_path) && !self.package_scripts.contains_key(worktree_path) {
            self.refresh_scripts(worktree_path);
        }
    }

    /// Reads every `package.json` in the worktree that has scripts; true when what was found
    /// differs from what was known.
    pub fn refresh_scripts(&mut self, worktree_path: &str) -> bool {
        let found = scripts::scan(worktree_path);
        if self.package_scripts.get(worktree_path) == Some(&found) {
            return false;
        }
        self.package_scripts.insert(worktree_path.to_string(), found);
        true
    }

    /// Opens or folds one package's scripts inside the Scripts section.
    pub fn toggle_script_package(&mut self, directory: &str) {
        toggle(&mut self.expanded_script_packages, directory);
    }

    /// What running a script hosts: the folder its `package.json` is in, the command a
    /// developer would type, and the terminal's title.
    pub fn script_run(script: &Script, package: &Package) -> (String, String, String) {
        (package.directory.clone(), package.runner.command(&script.name), format!("{} · {}", script.name, package.label()))
    }

    // MARK: The tree

    pub fn toggle_file_tree(&mut self, worktree_path: &str, runs_git: bool, now: f64) {
        if toggle(&mut self.expanded_file_trees, worktree_path) {
            self.refresh_file_tree(worktree_path, runs_git, now, true);
        }
    }

    pub fn toggle_folder(&mut self, path: &str) {
        if toggle(&mut self.expanded_folders, path) {
            self.load_directory(path);
        }
    }

    /// Unfolds the tree and every folder down to a file, so the row for it is there.
    pub fn reveal_in_file_tree(&mut self, path: &str, worktree_path: &str, runs_git: bool, now: f64) {
        self.expanded_file_trees.insert(worktree_path.to_string());
        let prefix = format!("{worktree_path}/");
        let mut folder = parent_of(path);
        while folder.len() > worktree_path.len() && folder.starts_with(&prefix) {
            self.expanded_folders.insert(folder.to_string());
            folder = parent_of(folder);
        }
        self.refresh_file_tree(worktree_path, runs_git, now, true);
    }

    pub fn toggle_change_folder(&mut self, key: &str) {
        toggle(&mut self.collapsed_change_folders, key);
    }

    /// Where a worktree's tree stands: nothing open, only top-level folders open, or deeper.
    pub fn file_tree_fold(&self, worktree_path: &str) -> FileTreeFold {
        FileTreeFold::of(&self.expanded_folders, worktree_path)
    }

    /// Folds the tree shut, or opens its top-level folders, or every folder git does not ignore
    /// (up to the limit), listing each on the way in one walk.
    pub fn set_file_tree_fold(&mut self, fold: FileTreeFold, worktree_path: &str) {
        let prefix = format!("{worktree_path}/");
        self.expanded_folders.retain(|folder| !folder.starts_with(&prefix));
        let none = HashSet::new();
        let ignored = self.ignored_paths.get(worktree_path).unwrap_or(&none);
        let (folders, listings) = fold.walk(worktree_path, ignored, Self::FILE_TREE_OPEN_LIMIT);
        self.expanded_folders.extend(folders);
        self.directory_listings.extend(listings);
    }

    /// Lists one folder; true when the listing changed.
    pub fn load_directory(&mut self, path: &str) -> bool {
        let entries = files::list(path);
        if self.directory_listings.get(path) == Some(&entries) {
            return false;
        }
        self.directory_listings.insert(path.to_string(), entries);
        true
    }

    /// Re-reads a worktree's root and every folder unfolded under it, and what git ignores
    /// there. False when the tree was read too recently to read again (`force` aside). The
    /// working changes the tree's colours come from are the caller's to refresh alongside.
    pub fn refresh_file_tree(&mut self, worktree_path: &str, runs_git: bool, now: f64, force: bool) -> bool {
        if !force && self.trees_read_at.get(worktree_path).is_some_and(|last| now - last < Self::TREE_FRESHNESS) {
            return false;
        }
        // Stamped before the read, so an event arriving during it can still invalidate the tree.
        self.trees_read_at.insert(worktree_path.to_string(), now);
        for folder in files::visible_directories(worktree_path, &self.directory_listings, &self.expanded_folders) {
            self.load_directory(&folder);
        }
        let stale = self.ignored_read_at.get(worktree_path).is_none_or(|last| now - last >= Self::IGNORED_FRESHNESS);
        if runs_git && (!self.ignored_paths.contains_key(worktree_path) || stale) {
            self.ignored_read_at.insert(worktree_path.to_string(), now);
            self.ignored_paths.insert(worktree_path.to_string(), files::ignored_paths(worktree_path));
        }
        true
    }

    /// A watcher said the tree moved: the next navigation reads it again.
    pub fn invalidate_file_tree(&mut self, worktree_path: &str) {
        self.trees_read_at.remove(worktree_path);
        self.ignored_read_at.remove(worktree_path);
    }

    /// The working-tree status of each changed file (by path relative to the worktree) and the
    /// folders that hold one, for colouring the tree the way an editor does.
    pub fn file_statuses(changes: &[ChangedFile]) -> (HashMap<String, Status>, HashSet<String>) {
        let mut statuses = HashMap::new();
        let mut folders = HashSet::new();
        for file in changes.iter().filter(|file| file.status != Status::Deleted) {
            statuses.insert(file.path.clone(), file.status);
            let mut parent = parent_of(&file.path);
            while !parent.is_empty() {
                folders.insert(parent.to_string());
                parent = parent_of(parent);
            }
        }
        (statuses, folders)
    }

    /// The worktree a file belongs to, of those the Workbench covers.
    pub fn worktree_containing<'a>(path: &str, worktrees: &'a [String]) -> Option<&'a str> {
        worktrees.iter().map(String::as_str).find(|root| path == *root || path.strip_prefix(root).is_some_and(|rest| rest.starts_with('/')))
    }

    // MARK: A new file or folder

    /// Starts naming something in `parent`: the folder is unfolded so the row has somewhere to
    /// be, and the sidebar scrolls to it.
    pub fn start_new_entry(&mut self, parent: &str, is_directory: bool, worktree_path: &str) -> Uuid {
        self.expanded_file_trees.insert(worktree_path.to_string());
        if parent != worktree_path {
            self.expanded_folders.insert(parent.to_string());
        }
        let id = Uuid::new_v4();
        self.new_entry = Some(NewEntryDraft { id, parent: parent.to_string(), is_directory, worktree_path: worktree_path.to_string() });
        self.sidebar_reveal = Some(format!("new-entry:{parent}"));
        self.load_directory(parent);
        id
    }

    /// Gives up on a draft — Escape, or the field losing the keyboard. By id, so a draft that
    /// has already been replaced by another does not take the new one with it.
    pub fn cancel_new_entry(&mut self, id: Uuid) {
        if self.new_entry.as_ref().is_some_and(|draft| draft.id == id) {
            self.new_entry = None;
        }
    }

    /// Makes what is being named. A name with folders in it (`models/user.swift`) makes them
    /// along the way, as an editor's explorer does; a folder unfolds, a file is the caller's
    /// to open.
    pub fn create_new_entry(&mut self, id: Uuid, name: &str) -> Result<Created, FileWriteError> {
        let Some(draft) = self.new_entry.take_if(|draft| draft.id == id) else { return Ok(Created::Nothing) };
        // Return on an empty field is a change of mind, not an error to be told about.
        if name.trim().is_empty() {
            return Ok(Created::Nothing);
        }
        let path = files::create(name, &draft.parent, draft.is_directory)?;
        self.load_directory(&draft.parent);
        if !draft.is_directory {
            return Ok(Created::File(path));
        }
        self.expanded_folders.insert(path.clone());
        self.sidebar_reveal = Some(format!("folder:{path}"));
        self.load_directory(&path);
        Ok(Created::Folder(path))
    }

    // MARK: Saving

    /// Whether ⌘S has anything to do for the file the focused pane shows.
    pub fn can_save(&self, focused_document: Option<&str>) -> bool {
        focused_document.is_some_and(|path| self.edits.is_dirty(path))
    }

    /// ⌘S: the page showing the file takes this and answers with what its editor holds, so what
    /// is written is exactly what is on screen, down to the last keystroke.
    pub fn save_focused_document(&mut self, focused_document: Option<&str>) -> bool {
        let Some(path) = focused_document.filter(|path| self.edits.is_dirty(path)) else { return false };
        self.save_request = Some(SaveRequest { path: path.to_string(), token: Uuid::new_v4() });
        true
    }

    /// Takes the stamp a write should expect, marking the file as being saved; `None` when a
    /// write of it is already under way. The window calls this, writes on a worker with
    /// `files::write`, and hands the answer to `finish_write`.
    pub fn begin_write(&mut self, path: &str, force: bool) -> Option<Option<FileStamp>> {
        if !self.saving.insert(path.to_string()) {
            return None;
        }
        Some(if force { None } else { self.edits.base(path) })
    }

    pub fn finish_write(&mut self, path: &str, text: &str, result: Result<FileStamp, FileWriteError>) -> Saved {
        self.saving.remove(path);
        match result {
            Ok(stamp) => {
                self.edits.mark_saved(path, text, Some(stamp));
                self.save_conflict.take_if(|conflict| conflict.path == path);
                Saved::Written(stamp)
            }
            Err(FileWriteError::ChangedOnDisk(_)) => {
                self.save_conflict = Some(SaveConflict { id: Uuid::new_v4(), path: path.to_string(), text: text.to_string() });
                Saved::Conflict
            }
            Err(error) => Saved::Failed(error.to_string()),
        }
    }

    /// Writes a file. Unless `force`, the file has to be as it was when its text was read; when
    /// it is not, `save_conflict` asks the user rather than writing over what arrived meanwhile.
    pub fn write(&mut self, text: &str, path: &str, force: bool) -> Saved {
        let Some(expecting) = self.begin_write(path, force) else { return Saved::Busy };
        let result = files::write(text, path, expecting);
        self.finish_write(path, text, result)
    }

    /// Throws the unsaved edits away, for the file to be read again.
    pub fn revert_document(&mut self, path: &str) {
        self.edits.discard(path);
        self.save_conflict.take_if(|conflict| conflict.path == path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn worktree(label: &str) -> String {
        let folder = std::env::temp_dir().join(format!("baboon-explorer-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        for sub in ["src/models/deep", "docs", "node_modules/x"] {
            std::fs::create_dir_all(folder.join(sub)).unwrap();
        }
        std::fs::write(folder.join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(folder.join("README.md"), "# Hi\n").unwrap();
        std::fs::canonicalize(&folder).unwrap().to_string_lossy().to_string()
    }

    fn names(explorer: &Explorer, directory: &str) -> Vec<String> {
        explorer
            .directory_listings
            .get(directory)
            .map(|entries| entries.iter().map(|entry| entry.name.clone()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn the_tree_unfolds_folds_and_is_read_only_as_far_as_it_shows() {
        let root = worktree("tree");
        let mut explorer = Explorer::default();
        explorer.toggle_file_tree(&root, false, 100.0);
        assert_eq!(names(&explorer, &root), ["docs", "node_modules", "src", "README.md"]);
        assert!(!explorer.directory_listings.contains_key(&format!("{root}/src")), "a folded folder is not read");

        explorer.toggle_folder(&format!("{root}/src"));
        assert_eq!(names(&explorer, &format!("{root}/src")), ["models", "main.rs"]);
        assert_eq!(explorer.file_tree_fold(&root), FileTreeFold::TopLevel);

        // Agents write files as they go: a refresh re-reads what shows, and only when stale.
        std::fs::write(format!("{root}/src/new.rs"), "").unwrap();
        assert!(!explorer.refresh_file_tree(&root, false, 110.0, false), "read ten seconds ago");
        assert!(!names(&explorer, &format!("{root}/src")).contains(&"new.rs".to_string()));
        explorer.invalidate_file_tree(&root);
        assert!(explorer.refresh_file_tree(&root, false, 111.0, false));
        assert!(names(&explorer, &format!("{root}/src")).contains(&"new.rs".to_string()));
        assert!(explorer.refresh_file_tree(&root, false, 200.0, false), "and again once the window has passed");

        // Revealing a file opens every folder down to it.
        explorer.reveal_in_file_tree(&format!("{root}/src/models/deep/x.rs"), &root, false, 300.0);
        assert!(explorer.expanded_folders.contains(&format!("{root}/src/models/deep")));
        assert!(explorer.directory_listings.contains_key(&format!("{root}/src/models")));
        assert_eq!(explorer.file_tree_fold(&root), FileTreeFold::Expanded);

        // The three states of the fold button.
        explorer.set_file_tree_fold(FileTreeFold::Collapsed, &root);
        assert_eq!(explorer.file_tree_fold(&root), FileTreeFold::Collapsed);
        explorer.ignored_paths.insert(root.clone(), HashSet::from(["node_modules/".to_string()]));
        explorer.set_file_tree_fold(FileTreeFold::TopLevel, &root);
        let mut open: Vec<&str> = explorer.expanded_folders.iter().map(|folder| &folder[root.len() + 1..]).collect();
        open.sort();
        assert_eq!(open, ["docs", "src"], "ignored folders stay shut");
        explorer.set_file_tree_fold(FileTreeFold::Expanded, &root);
        assert!(explorer.expanded_folders.contains(&format!("{root}/src/models/deep")));
        assert!(!explorer.expanded_folders.iter().any(|folder| folder.contains("node_modules")));
        assert_eq!(FileTreeFold::Collapsed.next().next().next(), FileTreeFold::Collapsed);
        assert_eq!(
            (FileTreeFold::Expanded.action_title(), FileTreeFold::Collapsed.action_icon()),
            ("Fold every folder", "list.bullet.indent")
        );

        explorer.toggle_file_tree(&root, false, 400.0);
        assert!(!explorer.expanded_file_trees.contains(&root));
        explorer.toggle_change_folder("src");
        explorer.toggle_change_folder("src");
        assert!(explorer.collapsed_change_folders.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn changed_files_colour_their_folders_and_a_file_knows_its_worktree() {
        let file =
            |path: &str, status: Status| ChangedFile { path: path.into(), status, previous_path: None, staged: false, unstaged: true };
        let (files, folders) = Explorer::file_statuses(&[
            file("src/a/b.rs", Status::Modified),
            file("gone/x.rs", Status::Deleted),
            file("new.md", Status::Untracked),
        ]);
        assert_eq!(files.len(), 2);
        assert_eq!(files["src/a/b.rs"], Status::Modified);
        assert_eq!(folders, HashSet::from(["src/a".to_string(), "src".to_string()]), "a deleted file colours nothing");

        let roots = ["/w/api".to_string(), "/w/api-2".to_string()];
        assert_eq!(Explorer::worktree_containing("/w/api-2/src/x.rs", &roots), Some("/w/api-2"), "a shared prefix is not containment");
        assert_eq!(Explorer::worktree_containing("/w/api", &roots), Some("/w/api"));
        assert_eq!(Explorer::worktree_containing("/elsewhere/x", &roots), None);
    }

    #[test]
    fn scripts_are_read_when_first_opened_and_run_where_their_package_is() {
        let root = worktree("scripts");
        std::fs::write(format!("{root}/package.json"), r#"{"name":"app","scripts":{"dev":"vite","test":"vitest"}}"#).unwrap();
        let mut explorer = Explorer::default();
        explorer.toggle_scripts(&root);
        let package = explorer.package_scripts[&root][0].clone();
        assert_eq!(package.scripts.iter().map(|script| script.name.as_str()).collect::<Vec<_>>(), ["dev", "test"]);
        assert!(!explorer.refresh_scripts(&root), "nothing changed, nothing published");
        let (directory, command, title) = Explorer::script_run(&package.scripts[0], &package);
        assert_eq!((directory.as_str(), title.as_str()), (root.as_str(), "dev · app"));
        assert!(command.ends_with("dev"), "{command}");
        explorer.toggle_script_package(&root);
        assert!(explorer.expanded_script_packages.contains(&root));
        explorer.toggle_scripts(&root);
        assert!(explorer.expanded_scripts.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_new_file_or_folder_is_named_in_the_tree() {
        let root = worktree("new");
        let src = format!("{root}/src");
        let mut explorer = Explorer::default();
        let first = explorer.start_new_entry(&src, false, &root);
        assert!(explorer.expanded_file_trees.contains(&root) && explorer.expanded_folders.contains(&src));
        assert_eq!(explorer.sidebar_reveal.as_deref(), Some(format!("new-entry:{src}").as_str()));

        // A draft replaced by another is not taken down by the first one's cancel.
        let second = explorer.start_new_entry(&src, false, &root);
        explorer.cancel_new_entry(first);
        assert_eq!(explorer.new_entry.as_ref().map(|draft| draft.id), Some(second));
        assert_eq!(explorer.create_new_entry(first, "stale.rs"), Ok(Created::Nothing));

        let made = explorer.create_new_entry(second, "models/user.rs").unwrap();
        assert_eq!(made, Created::File(format!("{src}/models/user.rs")));
        assert!(Path::new(&format!("{src}/models/user.rs")).is_file() && explorer.new_entry.is_none());

        let folder = explorer.start_new_entry(&root, true, &root);
        assert!(!explorer.expanded_folders.contains(&root), "the root is the tree itself");
        assert_eq!(explorer.create_new_entry(folder, "notes").unwrap(), Created::Folder(format!("{root}/notes")));
        assert!(explorer.expanded_folders.contains(&format!("{root}/notes")) && names(&explorer, &root).contains(&"notes".to_string()));

        // An empty name is a change of mind; a name already taken is said.
        let empty = explorer.start_new_entry(&root, false, &root);
        assert_eq!(explorer.create_new_entry(empty, "  "), Ok(Created::Nothing));
        let taken = explorer.start_new_entry(&root, false, &root);
        assert!(matches!(explorer.create_new_entry(taken, "README.md"), Err(FileWriteError::Exists(_))));
        assert_eq!(std::fs::read_to_string(format!("{root}/README.md")).unwrap(), "# Hi\n", "never created over what is there");
        let outside = explorer.start_new_entry(&src, false, &root);
        assert!(explorer.create_new_entry(outside, "../escape.rs").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_save_writes_what_was_typed_and_asks_when_the_file_changed_underneath() {
        let root = worktree("save");
        let path = format!("{root}/README.md");
        let mut explorer = Explorer::default();
        assert!(!explorer.can_save(Some(&path)) && !explorer.save_focused_document(Some(&path)), "nothing typed, nothing to save");

        explorer.edits.edited("# Hi\nmore\n", &path, "# Hi\n", FileStamp::of(Path::new(&path)));
        assert!(explorer.can_save(Some(&path)) && !explorer.can_save(None));
        assert!(explorer.save_focused_document(Some(&path)));
        assert_eq!(explorer.save_request.as_ref().map(|request| request.path.as_str()), Some(path.as_str()));

        // One write at a time per file.
        assert!(explorer.begin_write(&path, false).is_some());
        assert_eq!(explorer.write("x", &path, false), Saved::Busy);
        let stamp = files::write("# Hi\nmore\n", &path, explorer.edits.base(&path)).unwrap();
        assert_eq!(explorer.finish_write(&path, "# Hi\nmore\n", Ok(stamp)), Saved::Written(stamp));
        assert!(!explorer.edits.is_dirty(&path));

        // Something else writes the file; what is typed after is a question, not an overwrite.
        explorer.edits.edited("# Mine\n", &path, "# Hi\nmore\n", Some(stamp));
        std::fs::write(&path, "# Theirs, and longer\n").unwrap();
        assert_eq!(explorer.write("# Mine\n", &path, false), Saved::Conflict);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# Theirs, and longer\n");
        assert_eq!(explorer.save_conflict.as_ref().map(|conflict| conflict.text.as_str()), Some("# Mine\n"));
        assert!(explorer.edits.is_dirty(&path), "what was typed is kept while the question stands");

        // The user's word: overwrite…
        assert!(matches!(explorer.write("# Mine\n", &path, true), Saved::Written(_)));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# Mine\n");
        assert!(explorer.save_conflict.is_none() && !explorer.edits.is_dirty(&path));
        // …or take theirs.
        explorer.edits.edited("# Typed\n", &path, "# Mine\n", FileStamp::of(Path::new(&path)));
        std::fs::write(&path, "# Theirs again, longer still\n").unwrap();
        assert_eq!(explorer.write("# Typed\n", &path, false), Saved::Conflict);
        explorer.revert_document(&path);
        assert!(explorer.save_conflict.is_none() && !explorer.edits.is_dirty(&path));
        assert!(matches!(explorer.write("x", &format!("{root}/no/such/folder/file.txt"), true), Saved::Failed(_)));
        let _ = std::fs::remove_dir_all(&root);
    }
}

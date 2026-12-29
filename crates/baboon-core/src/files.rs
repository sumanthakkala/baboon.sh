//! A worktree's folders, read one level at a time, and the three things the app writes into
//! one: a new file, a new folder, and what was typed into a file.
//!
//! Reading: the explorer lists a folder when it is opened, never the whole tree, and
//! `node_modules` costs nothing until someone opens it.
//!
//! Writing: nothing here deletes, renames, moves or replaces; a file that is already there is
//! never created over. A save writes the file **in place** — the same inode, opened and
//! truncated — and not through a temporary file renamed over it. An atomic write is safer
//! against a crash half-way, but it replaces the file: a symlink would become a regular file,
//! a hard link would come apart, and the mode would be whatever a new file gets. What the save
//! guards against instead is the likely thing in a worktree with agents in it: the file having
//! been written by someone else since it was read.

use crate::shell;
use crate::time::seconds_of;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// A file's identity for invalidation: size, modification time and inode. Size alone misses a
/// replacement of the same length; this is a pragmatic stamp, not a content hash. One type: it
/// invalidates cached reads and it is what a save checks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FileStamp {
    pub size: u64,
    pub modified: f64,
    pub inode: u64,
}

impl FileStamp {
    /// The stamp of the file at `path` now, following a link, or `None` when nothing is there.
    pub fn of(path: &Path) -> Option<FileStamp> {
        let info = std::fs::metadata(path).ok()?;
        Some(FileStamp { size: info.len(), modified: info.modified().map(seconds_of).unwrap_or(0.0), inode: info.ino() })
    }
}

// MARK: Order

/// Names the way Finder orders them: case ignored and runs of digits compared as numbers
/// ("2.txt" before "10.txt"). Ties fall back to the exact text so the order is total.
pub fn natural_compare(a: &str, b: &str) -> Ordering {
    let (left, right): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let (mut i, mut j) = (0, 0);
    while i < left.len() && j < right.len() {
        if left[i].is_ascii_digit() && right[j].is_ascii_digit() {
            let run = |text: &[char], from: usize| text[from..].iter().take_while(|c| c.is_ascii_digit()).count();
            let (m, n) = (run(&left, i), run(&right, j));
            let digits =
                |text: &[char], from: usize, count: usize| text[from..from + count].iter().skip_while(|c| **c == '0').collect::<String>();
            let (x, y) = (digits(&left, i, m), digits(&right, j, n));
            let order = x.len().cmp(&y.len()).then_with(|| x.cmp(&y));
            if order != Ordering::Equal {
                return order;
            }
            i += m;
            j += n;
            continue;
        }
        let order = left[i].to_lowercase().cmp(right[j].to_lowercase());
        if order != Ordering::Equal {
            return order;
        }
        i += 1;
        j += 1;
    }
    (left.len() - i).cmp(&(right.len() - j)).then_with(|| a.cmp(b))
}

// MARK: The tree

/// One entry of a directory.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FileEntry {
    /// Absolute path.
    pub path: String,
    pub name: String,
    pub is_directory: bool,
    pub is_symlink: bool,
}

/// Names never shown: git's own storage and Finder's droppings.
pub const HIDDEN: [&str; 2] = [".git", ".DS_Store"];

/// The entries of one directory: folders first, then files, each by name the way Finder
/// orders them. Blocking; call off the UI thread.
pub fn list(directory: &str) -> Vec<FileEntry> {
    let Ok(children) = std::fs::read_dir(directory) else { return Vec::new() };
    let mut entries = Vec::new();
    for child in children.flatten() {
        let name = child.file_name().to_string_lossy().into_owned();
        if HIDDEN.contains(&name.as_str()) {
            continue;
        }
        let kind = child.file_type().ok();
        let is_symlink = kind.is_some_and(|kind| kind.is_symlink());
        // A link to a folder lists as a folder, as the explorer shows it.
        let is_directory = if is_symlink {
            std::fs::metadata(child.path()).is_ok_and(|info| info.is_dir())
        } else {
            kind.is_some_and(|kind| kind.is_dir())
        };
        // Named under the path asked for, not a resolved one: a listing under a symlinked part
        // (/var → /private/var) must still share the tree's prefix, or the fold state and the
        // ignored-path checks stop matching.
        entries.push(FileEntry { path: format!("{}/{name}", directory.trim_end_matches('/')), name, is_directory, is_symlink });
    }
    sorted(entries)
}

/// The directories whose rows are actually visible. A remembered expansion beneath a collapsed
/// ancestor is deliberately skipped.
pub fn visible_directories(root: &str, listings: &HashMap<String, Vec<FileEntry>>, expanded: &HashSet<String>) -> Vec<String> {
    let mut result = vec![root.to_string()];
    let mut visited: HashSet<String> = [root.to_string()].into();
    let mut index = 0;
    while index < result.len() {
        let directory = result[index].clone();
        index += 1;
        for entry in listings.get(&directory).map(Vec::as_slice).unwrap_or(&[]) {
            if entry.is_directory && expanded.contains(&entry.path) && visited.insert(entry.path.clone()) {
                result.push(entry.path.clone());
            }
        }
    }
    result
}

pub fn sorted(mut entries: Vec<FileEntry>) -> Vec<FileEntry> {
    entries.sort_by(|a, b| b.is_directory.cmp(&a.is_directory).then_with(|| natural_compare(&a.name, &b.name)));
    entries
}

/// Paths git ignores in a worktree, relative to its root; a directory ends in `/`. One call
/// for the whole tree: git reports an ignored folder once rather than every file under it.
pub fn ignored_paths(worktree_path: &str) -> HashSet<String> {
    let Some(data) = shell::git_data(
        &["ls-files", "--others", "--ignored", "--exclude-standard", "--directory", "-z"],
        worktree_path,
        30,
        usize::MAX - 1,
    ) else {
        return HashSet::new();
    };
    let Ok(text) = String::from_utf8(data) else { return HashSet::new() };
    text.split('\0').filter(|path| !path.is_empty()).map(str::to_string).collect()
}

/// Whether `relative_path` is ignored: itself, or anything it sits under.
pub fn is_ignored(relative_path: &str, is_directory: bool, ignored: &HashSet<String>) -> bool {
    if ignored.is_empty() {
        return false;
    }
    if ignored.contains(relative_path) || (is_directory && ignored.contains(&format!("{relative_path}/"))) {
        return true;
    }
    let mut parent = relative_path;
    while let Some(slash) = parent.rfind('/') {
        parent = &parent[..slash];
        if ignored.contains(&format!("{parent}/")) {
            return true;
        }
    }
    false
}

// MARK: Writing

/// Why a file was not made or not saved, in words for whoever asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileWriteError {
    NoName,
    BadName(String),
    Outside(String),
    Exists(String),
    ChangedOnDisk(String),
    Failed(String),
}

fn last(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

impl std::fmt::Display for FileWriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FileWriteError::NoName => write!(f, "Give the file a name."),
            FileWriteError::BadName(name) => write!(f, "“{name}” is not a name a file can have."),
            FileWriteError::Outside(name) => write!(f, "“{name}” would land outside the folder."),
            FileWriteError::Exists(path) => write!(f, "{} is already there.", last(path)),
            FileWriteError::ChangedOnDisk(path) => write!(f, "{} has changed on disk since it was opened.", last(path)),
            FileWriteError::Failed(reason) => write!(f, "{reason}"),
        }
    }
}

/// Makes a file or a folder named `name` inside `parent`, and returns its path.
///
/// The name may carry folders — `models/user.swift` makes `models` on the way, as an editor's
/// "New File" does — but it may not leave `parent`: no leading slash, no `..`, no `.`.
pub fn create(name: &str, parent: &str, is_directory: bool) -> Result<String, FileWriteError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(FileWriteError::NoName);
    }
    if trimmed.starts_with('/') {
        return Err(FileWriteError::Outside(trimmed.to_string()));
    }
    let parts: Vec<&str> = trimmed.split('/').filter(|part| !part.is_empty()).collect();
    if parts.is_empty() {
        return Err(FileWriteError::NoName);
    }
    for part in &parts {
        if *part == "." || *part == ".." {
            return Err(FileWriteError::Outside(trimmed.to_string()));
        }
        if part.contains('\0') {
            return Err(FileWriteError::BadName(trimmed.to_string()));
        }
    }
    let parent = parent.trim_end_matches('/');
    let path = format!("{parent}/{}", parts.join("/"));
    // Belt and braces: whatever the name did, the result is under the folder it was typed in.
    if !path.starts_with(&format!("{parent}/")) {
        return Err(FileWriteError::Outside(trimmed.to_string()));
    }
    if std::fs::symlink_metadata(&path).is_ok() {
        return Err(FileWriteError::Exists(path));
    }
    let folder = if is_directory { Path::new(&path) } else { Path::new(&path).parent().unwrap_or(Path::new(parent)) };
    std::fs::create_dir_all(folder).map_err(|error| FileWriteError::Failed(format!("The folder could not be made: {error}")))?;
    if !is_directory {
        // `create_new`: never over something that appeared in the meantime.
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|_| FileWriteError::Failed(format!("{} could not be made.", last(&path))))?;
    }
    Ok(path)
}

/// Saves `text` over the file at `path`, in place, and returns the file's stamp afterwards.
///
/// With `expecting` set, the save is refused when the file is no longer the one that was
/// read: something else — an agent, most likely — has written it since, and the caller asks
/// which version wins. Pass `None` to write regardless (the answer to that question).
pub fn write(text: &str, path: &str, expecting: Option<FileStamp>) -> Result<FileStamp, FileWriteError> {
    if expecting.is_some() && FileStamp::of(Path::new(path)) != expecting {
        return Err(FileWriteError::ChangedOnDisk(path.to_string()));
    }
    // Not atomic: in place, so a symlink, a hard link and the file's mode all survive the save.
    std::fs::write(path, text.as_bytes()).map_err(|error| FileWriteError::Failed(format!("{} could not be saved: {error}", last(path))))?;
    Ok(FileStamp::of(Path::new(path)).unwrap_or(FileStamp { size: text.len() as u64, modified: crate::time::now_seconds(), inode: 0 }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn scratch(name: &str) -> String {
        let folder = std::env::temp_dir().join(format!("baboon-files-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("src")).unwrap();
        folder.to_string_lossy().into_owned()
    }

    #[test]
    fn a_listing_hides_git_sorts_folders_first_and_numbers_naturally() {
        let root = scratch("tree");
        for folder in [".git", "z-folder", "A"] {
            std::fs::create_dir_all(format!("{root}/{folder}")).unwrap();
        }
        std::fs::remove_dir(format!("{root}/src")).unwrap();
        for name in ["b.txt", "10.txt", "2.txt", ".DS_Store", ".env"] {
            std::fs::write(format!("{root}/{name}"), "").unwrap();
        }
        std::os::unix::fs::symlink(format!("{root}/A"), format!("{root}/link")).unwrap();
        let listed = list(&root);
        assert_eq!(
            listed.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["A", "link", "z-folder", ".env", "2.txt", "10.txt", "b.txt"]
        );
        assert_eq!(
            listed.iter().take(3).map(|e| (e.is_directory, e.is_symlink)).collect::<Vec<_>>(),
            [(true, false), (true, true), (true, false)]
        );
        assert_eq!(listed[0].path, format!("{root}/A"));
        assert!(list("/nowhere/at/all").is_empty());
        assert_eq!(natural_compare("File2", "file10"), Ordering::Less);
        assert_eq!(natural_compare("a", "a1"), Ordering::Less);
        assert_eq!(natural_compare("a02", "a2"), Ordering::Less, "equal as numbers, ordered by their text so the order is total");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ignored_paths_cover_what_is_under_an_ignored_folder_and_collapsed_ancestors_hide_their_descendants() {
        let ignored: HashSet<String> = ["node_modules/", "dist/", ".env"].map(String::from).into();
        assert!(is_ignored("node_modules/react/index.js", false, &ignored));
        assert!(is_ignored("dist", true, &ignored));
        assert!(is_ignored(".env", false, &ignored));
        assert!(!is_ignored("src/index.ts", false, &ignored));
        assert!(!is_ignored("distribution/a.md", false, &ignored));
        assert!(!is_ignored("anything", true, &HashSet::new()));

        let folder = |path: &str| FileEntry { path: path.into(), name: last(path).into(), is_directory: true, is_symlink: false };
        let listings: HashMap<String, Vec<FileEntry>> =
            [("/repo".to_string(), vec![folder("/repo/src")]), ("/repo/src".to_string(), vec![folder("/repo/src/nested")])].into();
        assert_eq!(visible_directories("/repo", &listings, &["/repo/src/nested".to_string()].into()), ["/repo"]);
        assert_eq!(
            visible_directories("/repo", &listings, &["/repo/src".to_string(), "/repo/src/nested".to_string()].into()),
            ["/repo", "/repo/src", "/repo/src/nested"]
        );

        // What git itself says is ignored, one entry for a whole folder.
        let root = scratch("ignored");
        let git =
            |args: &[&str]| assert!(std::process::Command::new("git").args(args).current_dir(&root).output().unwrap().status.success());
        git(&["init", "-q"]);
        std::fs::write(format!("{root}/.gitignore"), "node_modules/\n*.log\n").unwrap();
        std::fs::create_dir_all(format!("{root}/node_modules/react")).unwrap();
        std::fs::write(format!("{root}/node_modules/react/index.js"), "").unwrap();
        std::fs::write(format!("{root}/build.log"), "").unwrap();
        std::fs::write(format!("{root}/src/kept.ts"), "").unwrap();
        let found = ignored_paths(&root);
        assert_eq!(found, ["node_modules/", "build.log"].map(String::from).into());
        assert!(ignored_paths("/nowhere/at/all").is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_name_can_carry_folders_cannot_leave_its_folder_and_nothing_is_made_over_what_is_there() {
        let root = scratch("create");
        let file = create("notes.md", &root, false).unwrap();
        assert_eq!(file, format!("{root}/notes.md"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "", "a new file is empty");
        let nested = create("models/deep/user.swift", &format!("{root}/src"), false).unwrap();
        assert_eq!(nested, format!("{root}/src/models/deep/user.swift"));
        assert!(Path::new(&format!("{root}/src/models/deep")).is_dir(), "the folders on the way are made");
        assert!(Path::new(&create("views", &format!("{root}/src"), true).unwrap()).is_dir());

        std::fs::write(&file, "kept").unwrap();
        assert_eq!(create("notes.md", &root, false), Err(FileWriteError::Exists(file.clone())), "an existing file is never truncated");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "kept");
        assert_eq!(FileWriteError::Exists(file.clone()).to_string(), "notes.md is already there.");

        for name in ["../escape.txt", "/etc/passwd", "a/../../escape.txt", ".", "  "] {
            assert!(create(name, &format!("{root}/src"), false).is_err(), "“{name}” is not a name");
        }
        assert!(!Path::new(&format!("{root}/escape.txt")).exists());
        assert_eq!(create("", &root, false), Err(FileWriteError::NoName));
        assert_eq!(create("a\0b", &root, false), Err(FileWriteError::BadName("a\0b".into())));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_save_goes_in_place_through_a_symlink_and_refuses_a_file_written_since() {
        let root = scratch("save");
        let target = format!("{root}/src/real.swift");
        std::fs::write(&target, "one\n").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640)).unwrap();
        let link = format!("{root}/link.swift");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let inode = FileStamp::of(Path::new(&target)).unwrap().inode;
        write("two\n", &link, None).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "two\n", "the file the link points at is what was written");
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "the link is still a link, not a copy of the file");
        assert_eq!(FileStamp::of(Path::new(&target)).unwrap().inode, inode, "the same file, written in place");
        assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o640, "its mode is its own");

        let path = format!("{root}/src/main.swift");
        std::fs::write(&path, "first\n").unwrap();
        let read = FileStamp::of(Path::new(&path)).unwrap();
        // Linux times a file by its clock's ticks, a few milliseconds each. No one saves that soon.
        std::thread::sleep(std::time::Duration::from_millis(50));
        // Nothing has happened to it: the save goes through and gives back the new stamp.
        let after = write("mine!\n", &path, Some(read)).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "mine!\n");
        assert_ne!(after, read);
        // An agent replaces it while the editor holds the old text.
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, "theirs\n").unwrap();
        assert_eq!(write("mine again\n", &path, Some(after)), Err(FileWriteError::ChangedOnDisk(path.clone())));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "theirs\n", "and their version is still there");
        // Told to anyway, it writes.
        write("mine again\n", &path, None).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "mine again\n");
        assert!(matches!(write("x", &format!("{root}/no/such/folder/f"), None), Err(FileWriteError::Failed(_))));
        let _ = std::fs::remove_dir_all(&root);
    }
}

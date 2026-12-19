//! What a worktree has changed, read from git.
//!
//! Two scopes: the working tree against HEAD (staged and unstaged, as `git status` sees it)
//! and the whole branch against its base (what a pull request would contain).
//!
//! Git's status letter is not a content version — another edit can leave a file `M` — so what
//! a diff is keyed by is kept apart from this list by whoever shows it.

use crate::models::{compare_names, WorktreeStatus};
use crate::{git, shell};
use std::path::Path;

// MARK: Models

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    Untracked,
    Conflicted,
    TypeChanged,
}

impl Status {
    /// Git's letter.
    pub fn letter(self) -> &'static str {
        match self {
            Status::Modified => "M",
            Status::Added => "A",
            Status::Deleted => "D",
            Status::Renamed => "R",
            Status::Copied => "C",
            Status::Untracked => "?",
            Status::Conflicted => "U",
            Status::TypeChanged => "T",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Status::Modified => "Modified",
            Status::Added => "Added",
            Status::Deleted => "Deleted",
            Status::Renamed => "Renamed",
            Status::Copied => "Copied",
            Status::Untracked => "Untracked",
            Status::Conflicted => "Conflict",
            Status::TypeChanged => "Type changed",
        }
    }
}

/// One changed file in a worktree.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChangedFile {
    /// Path relative to the worktree root.
    pub path: String,
    pub status: Status,
    /// Where a renamed or copied file came from.
    pub previous_path: Option<String>,
    /// Whether the change is in the index.
    pub staged: bool,
    /// Whether the working tree differs from the index. A file can be both: part staged, part not.
    pub unstaged: bool,
}

impl ChangedFile {
    pub fn file_name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    pub fn directory(&self) -> &str {
        self.path.rsplit_once('/').map(|(directory, _)| directory).unwrap_or("")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineKind {
    Context,
    Added,
    Removed,
    HunkHeader,
    Meta,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Line {
    pub id: usize,
    pub kind: LineKind,
    pub text: String,
    pub old_number: Option<usize>,
    pub new_number: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Hunk {
    pub id: usize,
    pub header: String,
    pub lines: Vec<Line>,
}

/// One row of a side-by-side view: the old file's line on the left, the new file's on the
/// right. A context line is on both sides; a run of removed lines is paired with the run of
/// added lines that follows it, and whichever run is longer leaves blanks on the other side.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SideBySideRow {
    pub id: usize,
    pub left: Option<Line>,
    pub right: Option<Line>,
    /// The hunk header, when the row is the seam between two hunks.
    pub header: Option<String>,
}

/// A file's diff, parsed into hunks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct FileDiff {
    pub path: String,
    pub hunks: Vec<Hunk>,
    pub is_binary: bool,
}

impl FileDiff {
    /// A diff that is not shown, and the sentence that says why: drawn in place of the lines.
    pub fn saying(path: &str, why: String) -> FileDiff {
        FileDiff { path: path.to_string(), hunks: vec![Hunk { id: 0, header: why, lines: Vec::new() }], is_binary: false }
    }

    fn count(&self, kind: LineKind) -> usize {
        self.hunks.iter().map(|hunk| hunk.lines.iter().filter(|line| line.kind == kind).count()).sum()
    }

    pub fn added(&self) -> usize {
        self.count(LineKind::Added)
    }

    pub fn removed(&self) -> usize {
        self.count(LineKind::Removed)
    }

    /// The hunks laid out side by side, in order.
    pub fn side_by_side(&self) -> Vec<SideBySideRow> {
        /// Pairs off a change's removed and added lines, then the markers said within it.
        fn flush(rows: &mut Vec<SideBySideRow>, removed: &mut Vec<Line>, added: &mut Vec<Line>, notes: &mut Vec<Line>) {
            for index in 0..removed.len().max(added.len()) {
                rows.push(SideBySideRow {
                    id: rows.len(),
                    left: removed.get(index).cloned(),
                    right: added.get(index).cloned(),
                    header: None,
                });
            }
            for note in notes.drain(..) {
                rows.push(SideBySideRow { id: rows.len(), left: None, right: None, header: Some(note.text) });
            }
            removed.clear();
            added.clear();
        }
        let mut rows = Vec::new();
        let (mut removed, mut added, mut notes) = (Vec::new(), Vec::new(), Vec::new());
        for (index, hunk) in self.hunks.iter().enumerate() {
            for line in &hunk.lines {
                match line.kind {
                    LineKind::Removed => {
                        // A removed line after added ones starts a new change; pair off the last one.
                        if !added.is_empty() {
                            flush(&mut rows, &mut removed, &mut added, &mut notes);
                        }
                        removed.push(line.clone());
                    }
                    LineKind::Added => added.push(line.clone()),
                    LineKind::Context => {
                        flush(&mut rows, &mut removed, &mut added, &mut notes);
                        rows.push(SideBySideRow { id: rows.len(), left: Some(line.clone()), right: Some(line.clone()), header: None });
                    }
                    LineKind::HunkHeader => {
                        flush(&mut rows, &mut removed, &mut added, &mut notes);
                        // The first hunk's header is the file's start; later ones mark a skipped stretch.
                        if index > 0 || self.hunks.len() > 1 {
                            rows.push(SideBySideRow { id: rows.len(), left: None, right: None, header: Some(line.text.clone()) });
                        }
                    }
                    // "No newline at end of file" is said of the line before it. Within a change
                    // it waits for the change to be paired off: the old last line still faces the
                    // new one, rather than every removed line being set apart from every added one.
                    LineKind::Meta => {
                        notes.push(line.clone());
                        if removed.is_empty() && added.is_empty() {
                            flush(&mut rows, &mut removed, &mut added, &mut notes);
                        }
                    }
                }
            }
            flush(&mut rows, &mut removed, &mut added, &mut notes);
        }
        rows
    }

    /// The longest line on either side, in characters, for sizing a pane that does not wrap.
    pub fn longest_line(&self) -> usize {
        self.hunks.iter().flat_map(|hunk| &hunk.lines).map(|line| line.text.chars().count()).max().unwrap_or(0)
    }
}

/// Which two versions of a file a diff compares.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DiffSide {
    /// HEAD against the index.
    Staged,
    /// The index against the working tree.
    Unstaged,
    /// The merge base with `base` against HEAD.
    Branch { base: Option<String> },
    /// One commit against its first parent (or against nothing, for a root commit).
    Commit { hash: String, parent: Option<String> },
}

impl DiffSide {
    pub fn title(&self) -> String {
        match self {
            DiffSide::Staged => "Staged".into(),
            DiffSide::Unstaged => "Unstaged".into(),
            DiffSide::Branch { base } => format!("Branch vs {}", base.as_deref().unwrap_or("base")),
            DiffSide::Commit { hash, .. } => hash.chars().take(8).collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChangeScope {
    /// What the working tree and index hold that HEAD does not.
    Working,
    /// Everything on the branch since it left its base.
    Branch,
}

impl ChangeScope {
    pub fn title(self) -> &'static str {
        match self {
            ChangeScope::Working => "Uncommitted",
            ChangeScope::Branch => "Branch",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorktreeChanges {
    pub scope: ChangeScope,
    pub files: Vec<ChangedFile>,
    /// The base the branch scope was diffed against.
    pub base: Option<String>,
    pub error: Option<String>,
}

// MARK: File lists

/// Staged, unstaged and untracked files.
pub fn working(worktree_path: &str) -> WorktreeChanges {
    working_snapshot(worktree_path).0
}

/// The working-tree list and the worktree counts from the same porcelain snapshot, so the
/// sidebar count and the list cannot disagree and navigation does not start a second
/// `git status`.
pub fn working_snapshot(worktree_path: &str) -> (WorktreeChanges, Option<WorktreeStatus>) {
    let _trace = crate::trace::span(c"Changes refresh");
    let mut out = WorktreeChanges { scope: ChangeScope::Working, files: Vec::new(), base: None, error: None };
    match shell::git_checked(&["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all"], worktree_path, 30) {
        Ok(result) => {
            out.files = parse_status_v2(&result.stdout);
            let mut status = git::parse_status(&result.stdout.replace('\0', "\n"));
            status.changed_files = out.files.len() as u64;
            (out, Some(status))
        }
        Err(error) => {
            out.error = Some(error.to_string());
            (out, None)
        }
    }
}

/// Files that differ between the base and HEAD (three-dot: since the merge base).
pub fn branch(worktree_path: &str, configured: Option<&str>) -> WorktreeChanges {
    let base = configured.map(str::to_string).unwrap_or_else(|| git::resolve_base(worktree_path, ""));
    let mut out = WorktreeChanges { scope: ChangeScope::Branch, files: Vec::new(), base: Some(base.clone()), error: None };
    match shell::git_checked(&["diff", "--name-status", "--no-color", "-z", "--find-renames", &format!("{base}...HEAD")], worktree_path, 60)
    {
        Ok(result) => out.files = parse_name_status(&result.stdout),
        Err(error) => out.error = Some(error.to_string()),
    }
    out
}

// MARK: Diffs

/// Enough context that git hands over the whole file as one hunk. A diff viewer shows the
/// change where it is in the file, and scrolling away from it reads the rest.
pub const FULL_CONTEXT: &str = "-U999999";

/// The tree with nothing in it: what a root commit is compared against.
pub const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// The most of git's answer a diff reads: both sides at their limit, and room for the marks.
/// Past it the diff is not shown at all, rather than shown cut short as if it were whole.
pub const DIFF_OUTPUT_LIMIT: usize = 2 * DIFF_LIMIT + 1024 * 1024;

/// One side of a file's change, with the whole file as context.
pub fn diff(worktree_path: &str, file: &ChangedFile, side: &DiffSide) -> FileDiff {
    diff_within(worktree_path, file, side, DIFF_OUTPUT_LIMIT)
}

fn diff_within(worktree_path: &str, file: &ChangedFile, side: &DiffSide, limit: usize) -> FileDiff {
    let paths: Vec<&str> = [file.previous_path.as_deref(), Some(file.path.as_str())].into_iter().flatten().collect();
    let range;
    let mut arguments: Vec<&str> = match side {
        DiffSide::Unstaged if file.status == Status::Untracked => {
            vec!["diff", "--no-color", "--no-index", FULL_CONTEXT, "--", "/dev/null", &file.path]
        }
        DiffSide::Unstaged => vec!["diff", "--no-color", FULL_CONTEXT, "--", &file.path],
        DiffSide::Staged => vec!["diff", "--cached", "--no-color", FULL_CONTEXT, "--find-renames", "HEAD", "--"],
        DiffSide::Branch { base } => {
            range = format!("{}...HEAD", base.as_deref().unwrap_or("HEAD"));
            vec!["diff", "--no-color", FULL_CONTEXT, "--find-renames", &range, "--"]
        }
        DiffSide::Commit { hash, parent } => {
            vec!["diff", "--no-color", FULL_CONTEXT, "--find-renames", parent.as_deref().unwrap_or(EMPTY_TREE), hash, "--"]
        }
    };
    if !matches!(side, DiffSide::Unstaged) {
        arguments.extend(paths);
    }
    // `--no-index` exits 1 when the files differ, which is the whole point; only a missing git
    // or a bad path is an error worth showing.
    // A diff that could not be read whole says so: an empty one would read as "no lines
    // differ", and a cut one as a smaller change than there is.
    let result = match shell::run_raw("git", &arguments, Some(worktree_path), std::time::Duration::from_secs(60), limit) {
        Ok(result) => result,
        Err(error) => return FileDiff::saying(&file.path, format!("Git could not compare this file: {error}")),
    };
    if result.timed_out {
        return FileDiff::saying(&file.path, "Git took over a minute to compare this file, so the diff is not shown.".to_string());
    }
    if result.stdout.len() > limit {
        let mib = limit / (1024 * 1024);
        return FileDiff::saying(&file.path, format!("This change is larger than {mib} MiB, too large to show here."));
    }
    let stdout = String::from_utf8_lossy(&result.stdout);
    if stdout.is_empty() && !result.stderr.is_empty() && result.exit_code > 1 {
        return FileDiff::saying(&file.path, result.stderr.trim().to_string());
    }
    parse_unified_diff(&stdout, &file.path)
}

/// A file's diff in a list's scope: in the working tree, the unstaged side when there is one.
pub fn diff_in_scope(worktree_path: &str, file: &ChangedFile, scope: ChangeScope, base: Option<&str>) -> FileDiff {
    match scope {
        ChangeScope::Working => diff(worktree_path, file, if file.unstaged { &DiffSide::Unstaged } else { &DiffSide::Staged }),
        ChangeScope::Branch => diff(worktree_path, file, &DiffSide::Branch { base: base.map(str::to_string) }),
    }
}

// MARK: Both versions of a file

/// The old and the new text of a file, for an editor that computes the diff itself. An empty
/// side means the file did not exist there (added, deleted, untracked).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Contents {
    pub original: String,
    pub modified: String,
    pub is_binary: bool,
    pub too_large: bool,
}

/// What a diff view takes per side.
pub const DIFF_LIMIT: usize = 16 * 1024 * 1024;

pub fn contents(worktree_path: &str, file: &ChangedFile, side: &DiffSide) -> Contents {
    let old_path = file.previous_path.as_deref().unwrap_or(&file.path);
    let mut out = Contents::default();
    let blob = |revision: &str, path: &str| shell::git_data(&["show", &format!("{revision}:{path}")], worktree_path, 60, DIFF_LIMIT);
    let mut text = |data: Option<Vec<u8>>| -> String {
        let Some(data) = data else { return String::new() };
        if data.len() > DIFF_LIMIT {
            out.too_large = true;
            return String::new();
        }
        if data[..data.len().min(8192)].contains(&0) {
            out.is_binary = true;
            return String::new();
        }
        String::from_utf8(data).unwrap_or_else(|_| {
            out.is_binary = true;
            String::new()
        })
    };
    let working_copy = || -> Option<Vec<u8>> {
        use std::io::Read;
        let handle = std::fs::File::open(Path::new(worktree_path).join(&file.path)).ok()?;
        let mut data = Vec::new();
        handle.take(DIFF_LIMIT as u64 + 1).read_to_end(&mut data).ok()?;
        Some(data)
    };
    let gone = file.status == Status::Deleted;
    let (original, modified) = match side {
        DiffSide::Unstaged => (
            if file.status == Status::Untracked { String::new() } else { text(blob("", &file.path)) },
            if gone { String::new() } else { text(working_copy()) },
        ),
        DiffSide::Staged => (
            if file.status == Status::Added { String::new() } else { text(blob("HEAD", old_path)) },
            if gone { String::new() } else { text(blob("", &file.path)) },
        ),
        DiffSide::Branch { base } => {
            let base = base.as_deref().unwrap_or("HEAD");
            let merge_base = shell::git(&["merge-base", base, "HEAD"], worktree_path, 30)
                .ok()
                .map(|r| r.stdout.trim().to_string())
                .filter(|m| !m.is_empty());
            let from = merge_base.as_deref().unwrap_or(base);
            (text(blob(from, old_path)), if gone { String::new() } else { text(blob("HEAD", &file.path)) })
        }
        DiffSide::Commit { hash, parent } => (
            parent.as_deref().map(|parent| text(blob(parent, old_path))).unwrap_or_default(),
            if gone { String::new() } else { text(blob(hash, &file.path)) },
        ),
    };
    out.original = original;
    out.modified = modified;
    out
}

// MARK: Staging

fn checked(arguments: &[&str], worktree_path: &str, timeout: u64) -> Result<(), String> {
    shell::git_checked(arguments, worktree_path, timeout).map(|_| ()).map_err(|error| error.to_string())
}

/// Stages the named files, or everything when none are named.
pub fn stage(files: &[&str], worktree_path: &str) -> Result<(), String> {
    let mut arguments = vec!["add", "-A"];
    if !files.is_empty() {
        arguments.push("--");
        arguments.extend(files);
    }
    checked(&arguments, worktree_path, 60)
}

/// Commits what is staged; with `stage_everything`, stages the whole working tree first — what
/// "Commit" means when nothing was staged by hand.
pub fn commit(message: &str, worktree_path: &str, stage_everything: bool) -> Result<(), String> {
    if stage_everything {
        checked(&["add", "-A"], worktree_path, 60)?;
    }
    // The message goes in on a file rather than an argument: a body with blank lines and
    // quotes survives, and nothing is interpreted by a shell (there is no shell here).
    let file = std::env::temp_dir().join(format!("baboon-commit-{}.txt", uuid::Uuid::new_v4()));
    std::fs::write(&file, message).map_err(|error| error.to_string())?;
    let result = checked(&["commit", "-q", "--file", &file.to_string_lossy()], worktree_path, 120);
    let _ = std::fs::remove_file(&file);
    result
}

/// The stat summary and a size-bounded patch of what a commit would take: the staged change
/// when there is one, else the whole working tree.
pub fn commit_preview(worktree_path: &str, staged: bool, budget: usize) -> (String, String) {
    let scope: &[&str] = if staged { &["--cached"] } else { &[] };
    let run = |tail: &[&str], timeout: u64| {
        let arguments: Vec<&str> = ["diff"].iter().chain(scope).chain(tail).copied().collect();
        shell::git_raw(&arguments, worktree_path, timeout).map(|r| r.stdout).unwrap_or_default()
    };
    let stat = run(&["--stat"], 30);
    let mut patch = run(&["-U3", "--no-color"], 60);
    if patch.chars().count() > budget {
        patch = patch.chars().take(budget).collect::<String>() + "\n… (diff truncated)";
    }
    (stat.trim().to_string(), patch)
}

pub fn unstage(files: &[&str], worktree_path: &str) -> Result<(), String> {
    if files.is_empty() {
        return checked(&["reset", "-q"], worktree_path, 60);
    }
    let mut arguments = vec!["restore", "--staged", "--"];
    arguments.extend(files);
    checked(&arguments, worktree_path, 60)
}

/// Throws away the working-tree change to one file. An untracked file is deleted.
pub fn discard(file: &ChangedFile, worktree_path: &str) -> Result<(), String> {
    if file.status == Status::Untracked {
        checked(&["clean", "-f", "--", &file.path], worktree_path, 60)
    } else {
        checked(&["restore", "--", &file.path], worktree_path, 60)
    }
}

// MARK: Commits

/// Files a commit changed against its first parent (or the empty tree for a root commit).
pub fn files_of_commit(hash: &str, parent: Option<&str>, worktree_path: &str) -> Vec<ChangedFile> {
    shell::git_checked(
        &["diff", "--name-status", "--no-color", "-z", "--find-renames", parent.unwrap_or(EMPTY_TREE), hash],
        worktree_path,
        60,
    )
    .map(|result| parse_name_status(&result.stdout))
    .unwrap_or_default()
}

// MARK: As a tree

/// One row of the changed files shown as the folder tree they sit in, the way an editor's
/// "View as Tree" does: folders first, files under them, and a folder holding one folder and
/// nothing else folded into a single row ("src/app/api").
#[derive(Debug, Clone, PartialEq)]
pub enum TreeRow {
    Folder { path: String, name: String, level: usize },
    File { file: ChangedFile, level: usize },
}

#[derive(Default)]
struct Node {
    folders: std::collections::HashMap<String, Node>,
    files: Vec<ChangedFile>,
}

/// The rows of the tree, in display order. `collapsed` holds the folder paths folded shut.
pub fn tree_rows(files: &[ChangedFile], collapsed: &std::collections::HashSet<String>) -> Vec<TreeRow> {
    let mut root = Node::default();
    for file in files {
        let parts: Vec<&str> = file.path.split('/').filter(|part| !part.is_empty()).collect();
        let mut node = &mut root;
        for part in &parts[..parts.len().saturating_sub(1)] {
            node = node.folders.entry(part.to_string()).or_default();
        }
        node.files.push(file.clone());
    }
    let mut out = Vec::new();
    walk(&root, "", 0, collapsed, &mut out);
    out
}

fn walk(node: &Node, path: &str, level: usize, collapsed: &std::collections::HashSet<String>, out: &mut Vec<TreeRow>) {
    let mut names: Vec<&String> = node.folders.keys().collect();
    names.sort_by(|a, b| crate::files::natural_compare(a, b));
    for name in names {
        let mut child = &node.folders[name];
        let mut shown = name.clone();
        let mut full = if path.is_empty() { name.clone() } else { format!("{path}/{name}") };
        // A folder holding one folder and nothing else reads as one row with the two names.
        while child.files.is_empty() && child.folders.len() == 1 {
            let (only_name, only) = child.folders.iter().next().expect("one folder");
            shown = format!("{shown}/{only_name}");
            full = format!("{full}/{only_name}");
            child = only;
        }
        out.push(TreeRow::Folder { path: full.clone(), name: shown, level });
        if !collapsed.contains(&full) {
            walk(child, &full, level + 1, collapsed, out);
        }
    }
    let mut files: Vec<&ChangedFile> = node.files.iter().collect();
    files.sort_by(|a, b| crate::files::natural_compare(a.file_name(), b.file_name()));
    out.extend(files.into_iter().map(|file| TreeRow::File { file: file.clone(), level }));
}

// MARK: Parsing

fn sorted(mut files: Vec<ChangedFile>) -> Vec<ChangedFile> {
    files.sort_by(|a, b| compare_names(&a.path, &b.path));
    files
}

/// Parses `git status --porcelain=v2 -z`.
pub fn parse_status_v2(text: &str) -> Vec<ChangedFile> {
    let fields: Vec<&str> = text.split('\0').collect();
    let mut out = Vec::new();
    let mut index = 0;
    let flags = |xy: &str| {
        let xy: Vec<char> = xy.chars().collect();
        (xy.first().is_some_and(|x| *x != '.'), xy.get(1).is_some_and(|y| *y != '.'), xy)
    };
    while index < fields.len() {
        let record = fields[index];
        index += 1;
        match record.chars().next() {
            Some('1') => {
                // 1 XY sub mH mI mW hH hI path
                let parts: Vec<&str> = record.splitn(9, ' ').collect();
                if parts.len() != 9 || parts[1].is_empty() {
                    continue;
                }
                let (staged, unstaged, xy) = flags(parts[1]);
                out.push(ChangedFile { path: parts[8].to_string(), status: status_of(&xy), previous_path: None, staged, unstaged });
            }
            Some('2') => {
                // 2 XY sub mH mI mW hH hI Xscore path <NUL> origPath
                let parts: Vec<&str> = record.splitn(10, ' ').collect();
                if parts.len() != 10 || parts[1].is_empty() {
                    continue;
                }
                let (staged, unstaged, _) = flags(parts[1]);
                let original = fields.get(index).map(|field| field.to_string());
                index += 1;
                let status = if parts[8].starts_with('C') { Status::Copied } else { Status::Renamed };
                out.push(ChangedFile { path: parts[9].to_string(), status, previous_path: original, staged, unstaged });
            }
            Some('u') => {
                // u XY sub m1 m2 m3 mW h1 h2 h3 path
                let parts: Vec<&str> = record.splitn(11, ' ').collect();
                if parts.len() != 11 {
                    continue;
                }
                out.push(ChangedFile {
                    path: parts[10].to_string(),
                    status: Status::Conflicted,
                    previous_path: None,
                    staged: false,
                    unstaged: true,
                });
            }
            Some('?') => {
                let path: String = record.chars().skip(2).collect();
                out.push(ChangedFile { path, status: Status::Untracked, previous_path: None, staged: false, unstaged: true });
            }
            _ => {}
        }
    }
    sorted(out)
}

fn status_of(xy: &[char]) -> Status {
    let code = if xy[0] != '.' { xy[0] } else { xy.get(1).copied().unwrap_or('.') };
    match code {
        'A' => Status::Added,
        'D' => Status::Deleted,
        'R' => Status::Renamed,
        'C' => Status::Copied,
        'T' => Status::TypeChanged,
        'U' => Status::Conflicted,
        _ => Status::Modified,
    }
}

/// Parses `git diff --name-status -z`.
pub fn parse_name_status(text: &str) -> Vec<ChangedFile> {
    let fields: Vec<&str> = text.split('\0').filter(|field| !field.is_empty()).collect();
    let mut out = Vec::new();
    let mut index = 0;
    let file = |path: &str, status: Status, previous: Option<&str>| ChangedFile {
        path: path.to_string(),
        status,
        previous_path: previous.map(str::to_string),
        staged: true,
        unstaged: false,
    };
    while index + 1 < fields.len() {
        let code = fields[index].chars().next().unwrap_or('M');
        let path = fields[index + 1];
        index += 2;
        match code {
            'R' | 'C' => {
                let Some(new_path) = fields.get(index) else { break };
                index += 1;
                out.push(file(new_path, if code == 'R' { Status::Renamed } else { Status::Copied }, Some(path)));
            }
            'A' => out.push(file(path, Status::Added, None)),
            'D' => out.push(file(path, Status::Deleted, None)),
            'T' => out.push(file(path, Status::TypeChanged, None)),
            'U' => out.push(file(path, Status::Conflicted, None)),
            _ => out.push(file(path, Status::Modified, None)),
        }
    }
    sorted(out)
}

/// Parses one file's unified diff into hunks with old and new line numbers.
pub fn parse_unified_diff(text: &str, path: &str) -> FileDiff {
    let mut diff = FileDiff { path: path.to_string(), ..FileDiff::default() };
    let mut hunk: Option<Hunk> = None;
    let (mut old_line, mut new_line, mut line_id) = (0usize, 0usize, 0usize);
    let lines: Vec<&str> = text.split('\n').collect();
    let last = lines.len().saturating_sub(1);
    for (index, line) in lines.iter().enumerate() {
        if line.starts_with("@@") {
            diff.hunks.extend(hunk.take());
            (old_line, new_line) = hunk_numbers(line);
            line_id += 1;
            let header = Line { id: line_id, kind: LineKind::HunkHeader, text: line.to_string(), old_number: None, new_number: None };
            hunk = Some(Hunk { id: diff.hunks.len(), header: line.to_string(), lines: vec![header] });
            continue;
        }
        let Some(open) = hunk.as_mut() else {
            if line.starts_with("Binary files") {
                diff.is_binary = true;
            }
            continue; // diff --git, index, ---, +++ headers
        };
        line_id += 1;
        let rest: String = line.chars().skip(1).collect();
        if line.starts_with('+') {
            open.lines.push(Line { id: line_id, kind: LineKind::Added, text: rest, old_number: None, new_number: Some(new_line) });
            new_line += 1;
        } else if line.starts_with('-') {
            open.lines.push(Line { id: line_id, kind: LineKind::Removed, text: rest, old_number: Some(old_line), new_number: None });
            old_line += 1;
        } else if line.starts_with('\\') {
            open.lines.push(Line { id: line_id, kind: LineKind::Meta, text: line.to_string(), old_number: None, new_number: None });
        } else if line.is_empty() && (index == last || lines[last].is_empty()) {
            // The trailing newline of the output. (An empty line is taken
            // for it whenever the output ends in one: git writes an empty context line as a
            // single space, so a truly empty line is never a line of the file.)
            continue;
        } else {
            open.lines.push(Line {
                id: line_id,
                kind: LineKind::Context,
                text: rest,
                old_number: Some(old_line),
                new_number: Some(new_line),
            });
            old_line += 1;
            new_line += 1;
        }
    }
    diff.hunks.extend(hunk);
    diff
}

fn hunk_numbers(header: &str) -> (usize, usize) {
    let parts: Vec<&str> = header.split(' ').filter(|part| !part.is_empty()).collect();
    let start = |token: &str| token.get(1..).and_then(|body| body.split(',').next()).and_then(|first| first.parse().ok()).unwrap_or(0);
    if parts.len() < 3 {
        return (0, 0);
    }
    (start(parts[1]), start(parts[2]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    #[test]
    fn status_v2_and_name_status_parse() {
        let status = [
            "1 .M N... 100644 100644 100644 abc abc src/a.ts",
            "1 A. N... 000000 100644 100644 000 abc src/new.ts",
            "2 R. N... 100644 100644 100644 abc abc R100 src/renamed.ts",
            "src/old.ts",
            "u UU N... 100644 100644 100644 100644 a b c src/conflict.ts",
            "? notes.md",
            "! ignored.log",
            "1 MM N... 100644 100644 100644 abc abc a name with spaces.txt",
        ]
        .join("\0")
            + "\0";
        let files = parse_status_v2(&status);
        let of = |path: &str| files.iter().find(|file| file.path == path).unwrap();
        assert_eq!(
            files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
            ["a name with spaces.txt", "notes.md", "src/a.ts", "src/conflict.ts", "src/new.ts", "src/renamed.ts"]
        );
        assert_eq!((of("src/a.ts").status, of("src/a.ts").staged, of("src/a.ts").unstaged), (Status::Modified, false, true));
        assert_eq!((of("src/new.ts").status, of("src/new.ts").staged, of("src/new.ts").unstaged), (Status::Added, true, false));
        assert_eq!((of("src/renamed.ts").status, of("src/renamed.ts").previous_path.as_deref()), (Status::Renamed, Some("src/old.ts")));
        assert_eq!(of("src/conflict.ts").status, Status::Conflicted);
        assert_eq!(of("notes.md").status, Status::Untracked);
        assert_eq!((of("a name with spaces.txt").staged, of("a name with spaces.txt").unstaged), (true, true));
        assert_eq!((of("src/a.ts").file_name(), of("src/a.ts").directory(), of("notes.md").directory()), ("a.ts", "src", ""));

        let names = ["M", "src/a.ts", "A", "src/b.ts", "R090", "src/old.ts", "src/new.ts", "D", "gone.ts"].join("\0");
        let branch = parse_name_status(&names);
        assert_eq!(branch.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["gone.ts", "src/a.ts", "src/b.ts", "src/new.ts"]);
        assert_eq!(branch[3].previous_path.as_deref(), Some("src/old.ts"));
        assert_eq!(branch[0].status, Status::Deleted);
    }

    #[test]
    fn a_unified_diff_parses_into_hunks_with_line_numbers_and_lays_out_side_by_side() {
        let text = "diff --git a/a.txt b/a.txt\nindex 1..2 100644\n--- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,4 @@\n one\n-two\n+TWO\n+two and a half\n three\n\\ No newline at end of file\n";
        let diff = parse_unified_diff(text, "a.txt");
        assert_eq!(diff.hunks.len(), 1);
        let lines = &diff.hunks[0].lines;
        use LineKind::*;
        assert_eq!(lines.iter().map(|l| l.kind).collect::<Vec<_>>(), [HunkHeader, Context, Removed, Added, Added, Context, Meta]);
        assert_eq!((lines[1].old_number, lines[1].new_number), (Some(1), Some(1)));
        assert_eq!((lines[2].old_number, lines[2].new_number), (Some(2), None));
        assert_eq!((lines[3].old_number, lines[3].new_number), (None, Some(2)));
        assert_eq!((lines[5].old_number, lines[5].new_number), (Some(3), Some(4)));
        assert_eq!((diff.added(), diff.removed(), diff.longest_line()), (2, 1, 27));

        let rows = diff.side_by_side();
        let shape: Vec<(Option<&str>, Option<&str>, bool)> = rows
            .iter()
            .map(|row| (row.left.as_ref().map(|l| l.text.as_str()), row.right.as_ref().map(|l| l.text.as_str()), row.header.is_some()))
            .collect();
        assert_eq!(
            shape,
            [
                (Some("one"), Some("one"), false),
                (Some("two"), Some("TWO"), false),
                (None, Some("two and a half"), false),
                (Some("three"), Some("three"), false),
                (None, None, true)
            ],
            "one hunk: no header row; the removed line pairs with the first added one"
        );
        assert!(parse_unified_diff("Binary files a/x.png and b/x.png differ\n", "x.png").is_binary);
        assert_eq!(parse_unified_diff("", "x").hunks.len(), 0);
    }

    #[test]
    fn the_tree_puts_folders_first_folds_single_chains_and_hides_what_is_collapsed() {
        let file =
            |path: &str| ChangedFile { path: path.into(), status: Status::Modified, previous_path: None, staged: false, unstaged: true };
        let folder = |path: &str, name: &str, level| TreeRow::Folder { path: path.into(), name: name.into(), level };
        let leaf = |path: &str, level| TreeRow::File { file: file(path), level };
        let files = [file("src/app/api/route.ts"), file("src/app/api/util.ts"), file("README.md"), file("src/index.ts")];
        assert_eq!(
            tree_rows(&files, &Default::default()),
            [
                folder("src", "src", 0),
                folder("src/app/api", "app/api", 1),
                leaf("src/app/api/route.ts", 2),
                leaf("src/app/api/util.ts", 2),
                leaf("src/index.ts", 1),
                leaf("README.md", 0)
            ]
        );
        let collapsed = ["src".to_string()].into();
        assert_eq!(tree_rows(&[file("src/a.ts"), file("src/b.ts"), file("x.md")], &collapsed), [folder("src", "src", 0), leaf("x.md", 0)]);
    }

    struct Repo(PathBuf);

    impl Repo {
        fn new(name: &str) -> Repo {
            let folder = std::env::temp_dir().join(format!("baboon-changes-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();
            let repo = Repo(folder);
            repo.git(&["init", "-q", "-b", "main"]);
            repo.git(&["config", "user.name", "t"]);
            repo.git(&["config", "user.email", "t@example.invalid"]);
            repo.git(&["config", "commit.gpgsign", "false"]);
            repo
        }

        fn git(&self, args: &[&str]) -> String {
            let out = Command::new("git").args(args).current_dir(&self.0).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).into_owned()
        }

        fn write(&self, name: &str, text: &str) {
            std::fs::write(self.0.join(name), text).unwrap();
        }

        fn path(&self) -> String {
            self.0.to_string_lossy().into_owned()
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Ten thousand lines, a tenth of them changed and staged, another tenth changed on top:
    /// each side's diff and both versions come back whole, with the counts the edits made.
    /// A last line changed in a file with no newline at its end: git says so after each side,
    /// and the old line still faces the new one, git's two markers after them.
    #[test]
    fn a_change_to_a_last_line_with_no_newline_is_paired_side_by_side() {
        let text = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n one\n-two\n\\ No newline at end of file\n+TWO\n\\ No newline at end of file\n";
        let rows = parse_unified_diff(text, "a.txt").side_by_side();
        let shape: Vec<(Option<&str>, Option<&str>, Option<&str>)> = rows
            .iter()
            .map(|row| (row.left.as_ref().map(|l| l.text.as_str()), row.right.as_ref().map(|l| l.text.as_str()), row.header.as_deref()))
            .collect();
        assert_eq!(
            shape,
            [
                (Some("one"), Some("one"), None),
                (Some("two"), Some("TWO"), None),
                (None, None, Some("\\ No newline at end of file")),
                (None, None, Some("\\ No newline at end of file")),
            ]
        );
        assert!(rows.iter().enumerate().all(|(index, row)| row.id == index));
    }

    #[test]
    fn ten_thousand_line_staged_and_unstaged_diffs_complete_with_their_counts() {
        let repo = Repo::new("large-sides");
        let lines: Vec<String> = (1..=10_000)
            .map(|i| format!("export const value{i} = {{ id: {i}, label: 'original', data: '{}' }};", "x".repeat(80)))
            .collect();
        let edit = |lines: &[String], every: usize, word: &str| -> Vec<String> {
            lines.iter().enumerate().map(|(i, line)| if i % 10 == every { line.replace("original", word) } else { line.clone() }).collect()
        };
        let staged = edit(&lines, 0, "staged");
        let working = edit(&staged, 5, "working");
        let (original, staged, working) = (lines.join("\n"), staged.join("\n"), working.join("\n"));
        repo.write("large.ts", &original);
        repo.git(&["add", "large.ts"]);
        repo.git(&["commit", "-q", "-m", "fixture"]);
        repo.write("large.ts", &staged);
        repo.git(&["add", "large.ts"]);
        repo.write("large.ts", &working);
        let file = ChangedFile { path: "large.ts".into(), status: Status::Modified, previous_path: None, staged: true, unstaged: true };
        for (side, old, new) in [(DiffSide::Staged, &original, &staged), (DiffSide::Unstaged, &staged, &working)] {
            let both = contents(&repo.path(), &file, &side);
            assert!(!both.too_large && !both.is_binary);
            assert_eq!((&both.original, &both.modified), (old, new), "{side:?}");
            let diff = diff(&repo.path(), &file, &side);
            assert_eq!((diff.added(), diff.removed()), (1_000, 1_000), "{side:?}");
            let of_the_file = diff
                .hunks
                .iter()
                .flat_map(|hunk| &hunk.lines)
                .filter(|line| !matches!(line.kind, LineKind::Meta | LineKind::HunkHeader))
                .count();
            assert_eq!(of_the_file, 11_000, "the whole file as context: 9,000 the same, 1,000 out, 1,000 in");
        }
    }

    /// An eight-megabyte file with every line changed: git's answer holds both sides, more than
    /// either side's limit, and is read whole. Past what a diff reads, it says so instead of
    /// showing part of the change as if it were all of it.
    #[test]
    fn a_dense_eight_megabyte_diff_is_read_whole_and_a_larger_one_says_why_it_is_not_shown() {
        let repo = Repo::new("dense");
        let original: String = (1..=10_000)
            .map(|i| format!("{{\"id\": {i}, \"state\": \"original\", \"data\": \"{}\"}}", "x".repeat(800)))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(original.len() > 8 * 1024 * 1024 && original.len() < DIFF_LIMIT);
        repo.write("wide.jsonl", &original);
        repo.git(&["add", "."]);
        repo.git(&["commit", "-q", "-m", "fixture"]);
        repo.write("wide.jsonl", &original.replace("original", "modified"));
        let file = ChangedFile { path: "wide.jsonl".into(), status: Status::Modified, previous_path: None, staged: false, unstaged: true };
        let whole = diff(&repo.path(), &file, &DiffSide::Unstaged);
        assert_eq!((whole.added(), whole.removed()), (10_000, 10_000));
        let last = whole.hunks.last().and_then(|hunk| hunk.lines.iter().rev().find_map(|line| line.new_number));
        assert_eq!(last, Some(10_000), "down to the last line");
        // The same answer against a smaller allowance is not shown, and says why.
        let over = diff_within(&repo.path(), &file, &DiffSide::Unstaged, 4 * 1024 * 1024);
        assert_eq!((over.added(), over.removed()), (0, 0));
        assert_eq!(over.hunks[0].header, "This change is larger than 4 MiB, too large to show here.");
    }

    #[test]
    fn working_changes_diffs_and_both_versions_against_a_real_repository() {
        let repo = Repo::new("working");
        repo.write("a.txt", "one\ntwo\n");
        repo.write("gone.txt", "bye\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-q", "-m", "init"]);
        repo.write("a.txt", "one\nTWO\n");
        repo.write("b.txt", "new\n");
        std::fs::remove_file(repo.0.join("gone.txt")).unwrap();

        let (changes, status) = working_snapshot(&repo.path());
        assert_eq!(changes.error, None);
        assert_eq!(
            changes.files.iter().map(|f| (f.path.as_str(), f.status)).collect::<Vec<_>>(),
            [("a.txt", Status::Modified), ("b.txt", Status::Untracked), ("gone.txt", Status::Deleted)]
        );
        assert_eq!(status.unwrap().changed_files, 3, "the count and the list come from one snapshot");

        let modified = diff_in_scope(&repo.path(), &changes.files[0], ChangeScope::Working, None);
        assert_eq!((modified.added(), modified.removed()), (1, 1));
        let untracked = diff_in_scope(&repo.path(), &changes.files[1], ChangeScope::Working, None);
        assert_eq!((untracked.added(), untracked.removed()), (1, 0), "an untracked file diffs against nothing");

        let both = contents(&repo.path(), &changes.files[0], &DiffSide::Unstaged);
        assert_eq!((both.original.as_str(), both.modified.as_str()), ("one\ntwo\n", "one\nTWO\n"));
        let fresh = contents(&repo.path(), &changes.files[1], &DiffSide::Unstaged);
        assert_eq!((fresh.original.as_str(), fresh.modified.as_str()), ("", "new\n"));
        let deleted = contents(&repo.path(), &changes.files[2], &DiffSide::Unstaged);
        assert_eq!((deleted.original.as_str(), deleted.modified.as_str()), ("bye\n", ""));

        // Staged against HEAD, and the index against a further edit.
        stage(&["a.txt"], &repo.path()).unwrap();
        repo.write("a.txt", "one\nTWO\nthree\n");
        let file = working(&repo.path()).files.into_iter().find(|f| f.path == "a.txt").unwrap();
        assert!(file.staged && file.unstaged);
        let staged = contents(&repo.path(), &file, &DiffSide::Staged);
        assert_eq!((staged.original.as_str(), staged.modified.as_str()), ("one\ntwo\n", "one\nTWO\n"));
        let unstaged = contents(&repo.path(), &file, &DiffSide::Unstaged);
        assert_eq!((unstaged.original.as_str(), unstaged.modified.as_str()), ("one\nTWO\n", "one\nTWO\nthree\n"));
        let preview = commit_preview(&repo.path(), true, 40);
        assert!(preview.0.contains("a.txt") && preview.1.ends_with("… (diff truncated)"), "{preview:?}");

        // Unstage, discard: the tracked file goes back, the untracked one goes.
        unstage(&["a.txt"], &repo.path()).unwrap();
        assert!(!working(&repo.path()).files.iter().any(|f| f.staged));
        for file in working(&repo.path()).files {
            discard(&file, &repo.path()).unwrap();
        }
        assert!(working(&repo.path()).files.is_empty());
        assert_eq!(std::fs::read_to_string(repo.0.join("a.txt")).unwrap(), "one\ntwo\n");
        assert!(working("/nowhere/at/all").error.is_some());
    }

    #[test]
    fn binary_and_oversized_sides_say_so() {
        let repo = Repo::new("limits");
        repo.write("a.txt", "one\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-q", "-m", "init"]);
        repo.write("image.bin", "\u{0}\u{1}\u{2}");
        std::fs::write(repo.0.join("wide.txt"), vec![65u8; DIFF_LIMIT + 1]).unwrap();
        let file =
            |path: &str| ChangedFile { path: path.into(), status: Status::Untracked, previous_path: None, staged: false, unstaged: true };
        let binary = contents(&repo.path(), &file("image.bin"), &DiffSide::Unstaged);
        assert!(binary.is_binary && !binary.too_large && binary.modified.is_empty());
        let wide = contents(&repo.path(), &file("wide.txt"), &DiffSide::Unstaged);
        assert!(wide.too_large && !wide.is_binary && wide.modified.is_empty());
        // In the index it is the same: only the limit plus an overflow sentinel is kept.
        repo.git(&["add", "wide.txt"]);
        let kept = shell::git_data(&["show", ":wide.txt"], &repo.path(), 30, DIFF_LIMIT).unwrap();
        assert_eq!(kept.len(), DIFF_LIMIT + 1);
        let staged = ChangedFile { status: Status::Added, staged: true, unstaged: false, ..file("wide.txt") };
        assert!(contents(&repo.path(), &staged, &DiffSide::Staged).too_large);
    }

    #[test]
    fn commits_take_what_is_staged_or_everything_and_a_branch_lists_what_it_changed() {
        let repo = Repo::new("commit");
        repo.write("base.txt", "base\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-q", "-m", "init"]);
        repo.git(&["checkout", "-q", "-b", "work"]);

        // Nothing staged: everything goes in, untracked files included.
        repo.write("a.txt", "one\ntwo\n");
        repo.write("b.txt", "new\n");
        commit("feat: two files", &repo.path(), true).unwrap();
        assert_eq!(repo.git(&["status", "--porcelain"]), "");
        let mut names: Vec<String> = repo.git(&["show", "--name-only", "--format=", "HEAD"]).lines().map(str::to_string).collect();
        names.sort();
        assert_eq!(names, ["a.txt", "b.txt"]);

        // Something staged: only that, and what was left unstaged stays.
        repo.write("a.txt", "one\n");
        repo.write("c.txt", "later\n");
        repo.git(&["add", "a.txt"]);
        commit("fix: only a", &repo.path(), false).unwrap();
        assert_eq!(repo.git(&["show", "--name-only", "--format=", "HEAD"]).trim(), "a.txt");
        assert!(repo.git(&["status", "--porcelain"]).contains("c.txt"));

        // A subject, a blank line and a body with quotes and a backtick: git gets it verbatim.
        let message =
            "refactor: hand the message to git on a file\n\nA body with \"quotes\", a `backtick` and a $dollar.\n\n- and a bullet";
        commit(message, &repo.path(), true).unwrap();
        assert_eq!(repo.git(&["log", "-1", "--pretty=%B"]).trim(), message);
        assert!(!commit("chore: nothing", &repo.path(), false).unwrap_err().is_empty(), "an empty commit is refused, and it says why");

        // The branch against its base, and one commit against its parent.
        repo.git(&["mv", "b.txt", "moved.txt"]);
        commit("move it", &repo.path(), true).unwrap();
        let branch = branch(&repo.path(), Some("main"));
        assert_eq!(branch.base.as_deref(), Some("main"));
        assert_eq!(
            branch.files.iter().map(|f| (f.path.as_str(), f.status)).collect::<Vec<_>>(),
            [("a.txt", Status::Added), ("c.txt", Status::Added), ("moved.txt", Status::Added)]
        );
        let head = repo.git(&["rev-parse", "HEAD"]).trim().to_string();
        let parent = repo.git(&["rev-parse", "HEAD~1"]).trim().to_string();
        let moved = files_of_commit(&head, Some(&parent), &repo.path());
        assert_eq!((moved.len(), moved[0].status, moved[0].previous_path.as_deref()), (1, Status::Renamed, Some("b.txt")));
        let side = DiffSide::Commit { hash: head.clone(), parent: Some(parent) };
        assert_eq!(
            contents(&repo.path(), &moved[0], &side),
            Contents { original: "new\n".into(), modified: "new\n".into(), ..Contents::default() }
        );
        let root = repo.git(&["rev-list", "--max-parents=0", "HEAD"]).trim().to_string();
        assert_eq!(files_of_commit(&root, None, &repo.path())[0].status, Status::Added);
        let whole = diff(
            &repo.path(),
            &ChangedFile { path: "a.txt".into(), status: Status::Added, previous_path: None, staged: true, unstaged: false },
            &DiffSide::Branch { base: Some("main".into()) },
        );
        assert_eq!((whole.added(), whole.removed()), (1, 0));
        assert_eq!(DiffSide::Commit { hash: head, parent: None }.title().len(), 8);
    }
}

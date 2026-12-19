//! Commit history and its graph layout.
//!
//! `git log` supplies the commits in the order they are drawn (newest first, children before
//! parents); `layout` assigns each a lane so parents and children connect with as few
//! crossings as a single pass allows — the same lane-reuse scheme `git log --graph` and most
//! GUIs use.

use crate::{git, shell};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    /// HEAD and the base it branched from: the branch's own commits and where they joined.
    Branch,
    /// Every local and remote branch, and tags.
    All,
}

impl Scope {
    pub fn title(self) -> &'static str {
        match self {
            Scope::Branch => "This branch",
            Scope::All => "All branches",
        }
    }
}

/// How many commits a page holds. The graph is drawn lazily, so this is a read bound.
pub const PAGE_SIZE: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefKind {
    Local,
    Remote,
    Tag,
    Head,
}

/// A ref pointing at a commit.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Ref {
    pub name: String,
    pub kind: RefKind,
    /// The checked-out branch.
    pub is_head: bool,
}

/// One commit.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Commit {
    pub hash: String,
    pub parents: Vec<String>,
    pub author: String,
    /// Seconds since 1970.
    pub date: i64,
    pub refs: Vec<Ref>,
    pub subject: String,
}

impl Commit {
    pub fn short(&self) -> String {
        self.hash.chars().take(8).collect()
    }

    pub fn is_merge(&self) -> bool {
        self.parents.len() > 1
    }

    pub fn first_parent(&self) -> Option<&str> {
        self.parents.first().map(String::as_str)
    }
}

/// One row of the drawn graph: the commit, its lane, and the lines crossing the row.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GraphRow {
    pub commit: Commit,
    /// The lane the commit's dot sits in.
    pub column: usize,
    /// Lanes that run straight through this row from top to bottom.
    pub pass_through: Vec<usize>,
    /// Lanes arriving from above that end at this commit.
    pub into_node: Vec<usize>,
    /// Lanes leaving this commit downward, one per parent.
    pub out_of_node: Vec<usize>,
    /// How many lanes the row needs, so every row can share one width.
    pub lane_count: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CommitHistory {
    pub scope: Scope,
    pub commits: Vec<Commit>,
    pub rows: Vec<GraphRow>,
    /// The checked-out commit.
    pub head: Option<String>,
    pub base: Option<String>,
    /// More commits exist beyond the page that was read.
    pub may_have_more: bool,
    pub error: Option<String>,
}

const FORMAT: &str = "--format=%H%x1f%P%x1f%an%x1f%at%x1f%D%x1f%s%x1e";

pub fn read(worktree_path: &str, scope: Scope, limit: usize) -> CommitHistory {
    let _trace = crate::trace::span(c"Commit history");
    let mut out = CommitHistory { scope, commits: Vec::new(), rows: Vec::new(), head: None, base: None, may_have_more: false, error: None };
    let revisions: Vec<String> = match scope {
        Scope::Branch => {
            let base = git::resolve_base(worktree_path, "");
            out.base = Some(base.clone());
            vec!["HEAD".into(), base]
        }
        Scope::All => ["--branches", "--remotes", "--tags", "HEAD"].map(String::from).to_vec(),
    };
    // A local branch may be called `someone/demo-50`; only a ref under a remote's name is remote.
    let remotes: HashSet<String> = shell::git_checked(&["remote"], worktree_path, 10)
        .map(|r| r.stdout.split('\n').filter(|line| !line.is_empty()).map(str::to_string).collect())
        .unwrap_or_default();
    let count = limit.to_string();
    let log = |revisions: &[String]| {
        let mut arguments = vec!["log", "--date-order", "-n", &count, FORMAT];
        arguments.extend(revisions.iter().map(String::as_str));
        shell::git_checked(&arguments, worktree_path, 60)
    };
    let take = |out: &mut CommitHistory, text: &str| {
        let commits = parse_log(text, &remotes);
        out.rows = layout(&commits);
        out.may_have_more = commits.len() >= limit;
        out.commits = commits;
    };
    match log(&revisions) {
        Ok(result) => {
            take(&mut out, &result.stdout);
            out.head = shell::git_checked(&["rev-parse", "HEAD"], worktree_path, 10).ok().map(|r| r.stdout.trim().to_string());
        }
        // A base that does not exist (no remote yet) still has a HEAD to show.
        Err(error) => match (scope, log(&["HEAD".to_string()])) {
            (Scope::Branch, Ok(result)) => take(&mut out, &result.stdout),
            _ => out.error = Some(error.to_string()),
        },
    }
    out
}

// MARK: Parsing

pub fn parse_log(text: &str, remotes: &HashSet<String>) -> Vec<Commit> {
    text.split('\u{1e}')
        .filter(|record| !record.is_empty())
        .filter_map(|record| {
            let fields: Vec<&str> = record.splitn(6, '\u{1f}').collect();
            if fields.len() != 6 {
                return None;
            }
            let hash = fields[0].trim();
            if hash.chars().count() < 7 {
                return None;
            }
            Some(Commit {
                hash: hash.to_string(),
                parents: fields[1].split(' ').filter(|parent| !parent.is_empty()).map(str::to_string).collect(),
                author: fields[2].to_string(),
                date: fields[3].parse::<f64>().map(|seconds| seconds as i64).unwrap_or(0),
                refs: parse_refs(fields[4], remotes),
                subject: fields[5].trim().to_string(),
            })
        })
        .collect()
}

/// `HEAD -> main, origin/main, tag: v1.0` as refs.
pub fn parse_refs(text: &str, remotes: &HashSet<String>) -> Vec<Ref> {
    text.split(',')
        .filter_map(|raw| {
            let mut name = raw.trim_matches(' ');
            if name.is_empty() {
                return None;
            }
            let mut kind = RefKind::Local;
            let mut is_head = false;
            if let Some(branch) = name.strip_prefix("HEAD -> ") {
                is_head = true;
                name = branch;
            } else if name == "HEAD" {
                return Some(Ref { name: name.to_string(), kind: RefKind::Head, is_head: true });
            }
            if let Some(tag) = name.strip_prefix("tag: ") {
                kind = RefKind::Tag;
                name = tag;
            } else if name.split('/').find(|part| !part.is_empty()).is_some_and(|first| remotes.contains(first)) {
                kind = RefKind::Remote;
            }
            Some(Ref { name: name.to_string(), kind, is_head })
        })
        .collect()
}

// MARK: Layout

/// Assigns lanes. `lanes[i]` is the hash expected next in lane `i`.
///
/// A commit takes the first lane that is waiting for it (and closes any other lane waiting
/// for it too: those are branches that forked from it). Its first parent inherits its lane,
/// so a branch runs straight; further parents — a merge — take the lane already waiting for
/// them or the first free one.
pub fn layout(commits: &[Commit]) -> Vec<GraphRow> {
    let mut lanes: Vec<Option<&str>> = Vec::new();
    let mut rows = Vec::with_capacity(commits.len());
    for commit in commits {
        let incoming = lanes.clone();
        let mut outgoing = lanes;
        let hash = Some(commit.hash.as_str());
        let column = if let Some(index) = incoming.iter().position(|lane| *lane == hash) {
            index
        } else if let Some(free) = incoming.iter().position(Option::is_none) {
            outgoing[free] = hash;
            free
        } else {
            outgoing.push(hash);
            incoming.len()
        };
        let mut row = GraphRow {
            commit: commit.clone(),
            column,
            pass_through: Vec::new(),
            into_node: Vec::new(),
            out_of_node: Vec::new(),
            lane_count: 1,
        };
        for (index, lane) in incoming.iter().enumerate() {
            if *lane == hash {
                row.into_node.push(index);
                outgoing[index] = None;
            }
        }
        if column < outgoing.len() {
            outgoing[column] = None;
        }
        for (order, parent) in commit.parents.iter().enumerate() {
            let parent = Some(parent.as_str());
            if let Some(existing) = outgoing.iter().position(|lane| *lane == parent) {
                row.out_of_node.push(existing);
            } else if order == 0 {
                outgoing[column] = parent;
                row.out_of_node.push(column);
            } else if let Some(free) = outgoing.iter().position(Option::is_none) {
                outgoing[free] = parent;
                row.out_of_node.push(free);
            } else {
                outgoing.push(parent);
                row.out_of_node.push(outgoing.len() - 1);
            }
        }
        row.pass_through =
            incoming.iter().enumerate().filter(|(_, lane)| lane.is_some() && **lane != hash).map(|(index, _)| index).collect();
        while outgoing.last() == Some(&None) {
            outgoing.pop();
        }
        row.lane_count = incoming.len().max(outgoing.len()).max(column + 1);
        rows.push(row);
        lanes = outgoing;
    }
    rows
}

/// A lane's colour, stable down the whole lane, as `RRGGBB`.
pub const LANE_COLORS: [&str; 8] = ["4C8DFF", "F28C38", "2FBF71", "C86DD7", "E5484D", "12B5CB", "E3B341", "F06292"];

pub fn lane_color(lane: i64) -> &'static str {
    LANE_COLORS[lane.rem_euclid(LANE_COLORS.len() as i64) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn commit(hash: &str, parents: &[&str]) -> Commit {
        Commit {
            hash: hash.into(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            author: "t".into(),
            date: 0,
            refs: Vec::new(),
            subject: hash.into(),
        }
    }

    #[test]
    fn a_branch_gets_its_own_lane_and_merges_back() {
        // main: A ← B ← C (merge of B and F); feature: F ← A. Newest first, F dated after B.
        let rows = layout(&[commit("C", &["B", "F"]), commit("F", &["A"]), commit("B", &["A"]), commit("A", &[])]);
        assert_eq!(rows.iter().map(|r| r.column).collect::<Vec<_>>(), [0, 1, 0, 1]);
        assert_eq!(rows[0].out_of_node, [0, 1], "the merge sends its first parent down its own lane and the second into a new one");
        assert_eq!(rows[1].into_node, [1]);
        assert_eq!(rows[1].pass_through, [0], "main runs past the feature commit");
        assert_eq!(rows[2].out_of_node, [1], "B's parent A is already expected in lane 1, so B's line joins it");
        assert_eq!(rows[3].into_node, [1]);
        assert!(rows[3].out_of_node.is_empty(), "a root has no parent");
        assert!(rows.iter().all(|r| (1..=2).contains(&r.lane_count)));
        assert_eq!((lane_color(0), lane_color(8), lane_color(-1)), ("4C8DFF", "4C8DFF", "F06292"));
    }

    #[test]
    fn a_log_and_its_refs_parse() {
        let record = [
            "abc1234567",
            "def0000000 fed0000000",
            "Someone",
            "1757000000",
            "HEAD -> someone/demo-1, origin/someone/demo-1, tag: v1.0",
            "Fix it",
        ]
        .join("\u{1f}")
            + "\u{1e}";
        let remotes: HashSet<String> = ["origin".to_string()].into();
        let commits = parse_log(&(record + "\nshort\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}x\u{1e}broken\u{1e}"), &remotes);
        assert_eq!(commits.len(), 1, "a record with a short hash or missing fields is dropped");
        let c = &commits[0];
        assert_eq!(c.parents, ["def0000000", "fed0000000"]);
        assert!(c.is_merge());
        assert_eq!(
            (c.subject.as_str(), c.date, c.short().as_str(), c.first_parent()),
            ("Fix it", 1_757_000_000, "abc12345", Some("def0000000"))
        );
        assert_eq!(c.refs.iter().map(|r| r.kind).collect::<Vec<_>>(), [RefKind::Local, RefKind::Remote, RefKind::Tag]);
        assert_eq!(c.refs.iter().map(|r| r.is_head).collect::<Vec<_>>(), [true, false, false]);
        assert_eq!(c.refs[0].name, "someone/demo-1", "a slash in a local branch name does not make it remote");
        assert_eq!(parse_refs("HEAD", &remotes), [Ref { name: "HEAD".into(), kind: RefKind::Head, is_head: true }]);
    }

    #[test]
    fn a_real_repository_reads_its_branch_and_every_branch() {
        let folder = std::env::temp_dir().join(format!("baboon-history-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let git =
            |args: &[&str]| assert!(Command::new("git").args(args).current_dir(&folder).output().unwrap().status.success(), "{args:?}");
        git(&["init", "-q", "-b", "main"]);
        for (name, value) in [("user.name", "t"), ("user.email", "t@example.invalid"), ("commit.gpgsign", "false")] {
            git(&["config", name, value]);
        }
        // Each commit a minute after the one before, by a date of its own: commits made within
        // the same second are listed in no order a test can rely on.
        let made = std::cell::Cell::new(0);
        let commit = |message: &str| {
            std::fs::write(folder.join(format!("{message}.txt")), message).unwrap();
            git(&["add", "."]);
            made.set(made.get() + 1);
            let date = format!("2026-01-01T00:{:02}:00Z", made.get());
            let done = Command::new("git")
                .args(["commit", "-q", "-m", message])
                .env("GIT_AUTHOR_DATE", &date)
                .env("GIT_COMMITTER_DATE", &date)
                .current_dir(&folder)
                .output()
                .unwrap();
            assert!(done.status.success(), "commit {message}");
        };
        commit("one");
        git(&["tag", "v1"]);
        git(&["checkout", "-q", "-b", "work"]);
        git(&["checkout", "-q", "main"]);
        commit("elsewhere");
        git(&["checkout", "-q", "work"]);
        commit("two");
        commit("three");
        let path = folder.to_string_lossy().into_owned();

        // HEAD and the base it branched from.
        let branch = read(&path, Scope::Branch, PAGE_SIZE);
        assert_eq!(branch.error, None);
        let subjects: Vec<&str> = branch.commits.iter().map(|c| c.subject.as_str()).collect();
        assert_eq!(subjects[0], "three", "{subjects:?}");
        assert!(
            ["two", "one", "elsewhere"].iter().all(|subject| subjects.contains(subject)),
            "the branch and the base it left: {subjects:?}"
        );
        assert_eq!(branch.rows.len(), branch.commits.len());
        assert!(branch.commits[0].refs.iter().any(|r| r.is_head && r.name == "work"));

        let all = read(&path, Scope::All, PAGE_SIZE);
        assert_eq!(all.commits.len(), 4);
        assert_eq!(all.head.as_deref(), Some(branch.commits[0].hash.as_str()));
        assert!(all.commits.iter().any(|c| c.refs.iter().any(|r| r.kind == RefKind::Tag && r.name == "v1")));
        assert!(all.rows.iter().any(|r| r.lane_count == 2), "two branches, two lanes");
        assert!(!all.may_have_more);
        assert!(read(&path, Scope::All, 2).may_have_more);
        assert!(read("/nowhere/at/all", Scope::All, 5).error.is_some());
        let _ = std::fs::remove_dir_all(&folder);
    }
}

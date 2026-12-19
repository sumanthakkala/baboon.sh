//! What a worktree's card on the Overview says that is worked out rather than read: the colour
//! that stands for the worktree, and the line under "Changes".

use crate::changes::ChangedFile;
use crate::models::WorktreeStatus;

/// The colours that stand for a pod's worktrees, by position in the pod: a glance says which
/// repository a card, a section or a chip belongs to.
pub const TINTS: [u32; 7] = [0x4C8DFF, 0xC86DD7, 0x12B5CB, 0xF28C38, 0x2FBF71, 0xF06292, 0xE3B341];

pub fn tint(index: usize) -> u32 {
    TINTS[index % TINTS.len()]
}

/// The Changes link's line: the working tree, and only that. What is pushed and what is not
/// belongs to the branch, on the line above.
pub fn changes_line(status: Option<&WorktreeStatus>, working: &[ChangedFile]) -> String {
    let Some(status) = status else { return "Not read yet".into() };
    if status.changed_files == 0 {
        return "Working tree clean".into();
    }
    let staged = working.iter().filter(|file| file.staged).count();
    let unstaged = working.iter().filter(|file| file.unstaged).count();
    let mut parts: Vec<String> = Vec::new();
    if staged > 0 {
        parts.push(format!("{staged} staged"));
    }
    if unstaged > 0 {
        parts.push(format!("{unstaged} unstaged"));
    }
    if parts.is_empty() {
        let count = status.changed_files;
        parts.push(format!("{count} uncommitted file{}", if count == 1 { "" } else { "s" }));
    }
    parts.join(" · ")
}

/// The line about commits the base lacks, or nothing when there are none.
pub fn commits_line(status: &WorktreeStatus) -> Option<String> {
    let count = status.commits_on_branch;
    (count > 0).then(|| {
        format!("{count} commit{} {} does not have", if count == 1 { "" } else { "s" }, status.base.as_deref().unwrap_or("the base"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_changes_line_speaks_of_the_working_tree_alone() {
        assert_eq!(changes_line(None, &[]), "Not read yet");
        let clean = WorktreeStatus { ahead: 3, commits_on_branch: 2, ..Default::default() };
        assert_eq!(changes_line(Some(&clean), &[]), "Working tree clean");
        // The list has not been read yet: the count the status holds is what there is.
        let dirty = WorktreeStatus { changed_files: 1, ..Default::default() };
        assert_eq!(changes_line(Some(&dirty), &[]), "1 uncommitted file");
        let more = WorktreeStatus { changed_files: 4, ..Default::default() };
        assert_eq!(changes_line(Some(&more), &[]), "4 uncommitted files");
    }

    #[test]
    fn commits_the_base_lacks_are_counted_against_its_name() {
        assert_eq!(commits_line(&WorktreeStatus::default()), None);
        let one = WorktreeStatus { commits_on_branch: 1, base: Some("origin/main".into()), ..Default::default() };
        assert_eq!(commits_line(&one).as_deref(), Some("1 commit origin/main does not have"));
        let two = WorktreeStatus { commits_on_branch: 2, ..Default::default() };
        assert_eq!(commits_line(&two).as_deref(), Some("2 commits the base does not have"));
    }

    #[test]
    fn tints_go_round() {
        assert_eq!((tint(0), tint(7), tint(8)), (0x4C8DFF, 0x4C8DFF, 0xC86DD7));
    }
}

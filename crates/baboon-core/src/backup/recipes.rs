//! Takes a repository's recipe without writing to it, and rebuilds the repository from one.
//!
//! Taking is reads only — the app writes nothing into a repository but files a user made — so
//! no temporary refs: the objects the remotes lack are found with `rev-list --objects
//! <branches, tags, stashes, detached heads> --not --remotes` and packed straight to a file
//! with `pack-objects`. A worktree's uncommitted work is two patches (staged, and not) and
//! copies of its untracked files and git-ignored `.env*` files.
//!
//! Rebuilding never touches a repository that already exists past adding what it lacks: a
//! missing branch, a missing worktree. A new one is `git init`, the remotes added and fetched,
//! the pack indexed, every branch and tag put back where it was, the upstreams set, the
//! worktrees added on their branches, and each one's work applied.

use super::{bytes_short, PathRemap, Ref, Remote, RepoRecipe, Stash, WorktreeRecipe};
use crate::shell;
use std::collections::BTreeSet;
use std::path::Path;

/// An untracked file larger than this is listed, not copied: a build product or a dump that
/// slipped past `.gitignore`.
pub const UNTRACKED_FILE_LIMIT: u64 = 256 << 20;
/// A patch past this is not kept: cut short it would not apply.
const PATCH_LIMIT: usize = 512 << 20;

fn git(arguments: &[&str], at: &str, timeout: u64) -> Result<String, String> {
    match shell::git(arguments, at, timeout) {
        Ok(result) if result.ok() => Ok(result.stdout.trim().to_string()),
        Ok(result) => Err(format!("git {}: {}", arguments.first().unwrap_or(&""), result.output().trim())),
        Err(error) => Err(format!("git {}: {error}", arguments.first().unwrap_or(&""))),
    }
}

fn git_data(arguments: &[&str], at: &str) -> Option<Vec<u8>> {
    shell::git_data(arguments, at, 600, PATCH_LIMIT).filter(|data| data.len() <= PATCH_LIMIT)
}

fn some(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_string())
}

// MARK: Taking

pub fn take(
    name: &str,
    project: Option<&str>,
    path: &str,
    key: &str,
    folder: &Path,
    log: &mut dyn FnMut(&str),
) -> Result<RepoRecipe, String> {
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let mut recipe = RepoRecipe {
        key: key.to_string(),
        name: name.to_string(),
        project: project.map(str::to_string),
        path: path.to_string(),
        ..Default::default()
    };

    for line in git(&["remote", "-v"], path, 300)?.lines() {
        let parts: Vec<&str> = line.split(['\t', ' ']).filter(|part| !part.is_empty()).collect();
        if parts.len() >= 3 && parts[2] == "(fetch)" {
            recipe.remotes.push(Remote { name: parts[0].to_string(), url: parts[1].to_string() });
        }
    }

    let format = "--format=%(refname:short)%09%(objectname)%09%(upstream:remotename)%09%(upstream:remoteref)";
    for line in git(&["for-each-ref", format, "refs/heads"], path, 300)?.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() >= 2 {
            recipe.branches.push(Ref {
                name: fields[0].to_string(),
                sha: fields[1].to_string(),
                upstream_remote: fields.get(2).and_then(|field| some(field)),
                upstream_merge: fields.get(3).and_then(|field| some(field)),
            });
        }
    }
    for line in git(&["for-each-ref", "--format=%(refname:short)%09%(objectname)", "refs/tags"], path, 300)?.lines() {
        if let Some((name, sha)) = line.split_once('\t').filter(|(name, sha)| !name.is_empty() && !sha.is_empty()) {
            recipe.tags.push(Ref { name: name.to_string(), sha: sha.to_string(), ..Default::default() });
        }
    }
    // Newest first, as `git stash list` has them.
    for line in git(&["stash", "list", "--format=%H%x09%gs"], path, 300).unwrap_or_default().lines() {
        if let Some((sha, message)) = line.split_once('\t') {
            recipe.stashes.push(Stash { sha: sha.to_string(), message: message.to_string() });
        }
    }

    let worktrees = crate::git::list_worktrees(path, name).map_err(|error| error.to_string())?;
    for (index, worktree) in worktrees.iter().enumerate().filter(|(_, worktree)| !worktree.is_prunable) {
        let worktree_key = if worktree.is_main { "main".to_string() } else { format!("wt{index}") };
        let mut taken = WorktreeRecipe {
            path: worktree.path.clone(),
            is_main: worktree.is_main,
            branch: worktree.branch.clone(),
            head: worktree.head.clone(),
            is_locked: worktree.is_locked,
            key: worktree_key.clone(),
            ..Default::default()
        };
        let work = folder.join(&worktree_key);
        std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
        if let Some(staged) = git_data(&["diff", "--binary", "--cached"], &worktree.path).filter(|data| !data.is_empty()) {
            std::fs::write(work.join("staged.patch"), staged).map_err(|e| e.to_string())?;
            taken.has_staged_patch = true;
        }
        if let Some(unstaged) = git_data(&["diff", "--binary"], &worktree.path).filter(|data| !data.is_empty()) {
            std::fs::write(work.join("unstaged.patch"), unstaged).map_err(|e| e.to_string())?;
            taken.has_unstaged_patch = true;
        }
        let mut names: BTreeSet<String> = git_data(&["ls-files", "--others", "--exclude-standard", "-z"], &worktree.path)
            .unwrap_or_default()
            .split(|byte| *byte == 0)
            .filter(|name| !name.is_empty())
            .map(|name| String::from_utf8_lossy(name).into_owned())
            .collect();
        names.extend(crate::git::ignored_env_files(&worktree.path));
        for file in names {
            let source = Path::new(&worktree.path).join(&file);
            let size = std::fs::symlink_metadata(&source).map(|info| info.len()).unwrap_or(0);
            if size > UNTRACKED_FILE_LIMIT {
                taken.skipped.push(file);
                continue;
            }
            let target = work.join("files").join(&file);
            let copied =
                target.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())).and_then(|_| super::homes::copy_tree(&source, &target));
            match copied {
                Ok(()) => taken.files.push(file),
                Err(_) => taken.skipped.push(file),
            }
        }
        if !taken.skipped.is_empty() {
            log(&format!(
                "{name}: left out {} untracked file(s) over {} MB or unreadable",
                taken.skipped.len(),
                UNTRACKED_FILE_LIMIT >> 20
            ));
        }
        recipe.worktrees.push(taken);
    }

    // The objects only this Mac has: every branch, tag, stash and detached head, less what
    // any remote has. Without remotes that is the whole history.
    let mut tips: BTreeSet<String> = recipe.branches.iter().chain(&recipe.tags).map(|reference| reference.sha.clone()).collect();
    tips.extend(recipe.stashes.iter().map(|stash| stash.sha.clone()));
    tips.extend(recipe.worktrees.iter().filter(|worktree| worktree.branch.is_none()).map(|worktree| worktree.head.clone()));
    if !tips.is_empty() {
        let pack = folder.join("objects.pack");
        let script = r#"out="$1"; shift; printf '%s\n' "$@" | git rev-list --objects --stdin --not --remotes | git pack-objects -q --stdout > "$out""#;
        let pack_path = pack.to_string_lossy().into_owned();
        let mut arguments = vec!["-c", script, "sh", pack_path.as_str()];
        arguments.extend(tips.iter().map(String::as_str));
        let result = shell::run("/bin/sh", &arguments, Some(path), std::time::Duration::from_secs(3600)).map_err(|e| e.to_string())?;
        if !result.ok() {
            return Err(format!("git pack-objects: {}", result.output().trim()));
        }
        let bytes = std::fs::metadata(&pack).map(|info| info.len()).unwrap_or(0);
        // An empty pack is a 32-byte header and checksum: nothing to keep.
        if bytes > 32 {
            recipe.has_pack = true;
            recipe.pack_bytes = bytes as i64;
        } else {
            let _ = std::fs::remove_file(&pack);
        }
    }
    Ok(recipe)
}

// MARK: Rebuilding

/// What rebuilding one repository came to, for the operation's log.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    pub lines: Vec<String>,
    pub problems: Vec<String>,
}

struct Teller<'a> {
    out: Outcome,
    log: &'a mut dyn FnMut(&str),
}

impl Teller<'_> {
    fn say(&mut self, line: impl Into<String>) {
        let line = line.into();
        (self.log)(&line);
        self.out.lines.push(line);
    }

    fn problem(&mut self, line: impl Into<String>) {
        let line = line.into();
        (self.log)(&format!("⚠︎ {line}"));
        self.out.problems.push(line);
    }
}

fn last_name(path: &str) -> String {
    Path::new(path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string())
}

pub fn restore(recipe: &RepoRecipe, folder: &Path, remap: Option<&PathRemap>, log: &mut dyn FnMut(&str)) -> Outcome {
    let mut teller = Teller { out: Outcome::default(), log };
    if let Err(error) = rebuild(recipe, folder, remap, &mut teller) {
        teller.problem(error);
    }
    teller.out
}

fn rebuild(recipe: &RepoRecipe, folder: &Path, remap: Option<&PathRemap>, teller: &mut Teller) -> Result<(), String> {
    let moved = |path: &str| remap.map(|remap| remap.path(path)).unwrap_or_else(|| path.to_string());
    let path = moved(&recipe.path);
    let existed = crate::git::is_git_repo(Path::new(&path));
    if existed {
        teller.say(format!("{} is already at {path}; adding only what it lacks", recipe.name));
    } else {
        std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
        git(&["init", "-q"], &path, 300)?;
        for remote in &recipe.remotes {
            git(&["remote", "add", &remote.name, &remote.url], &path, 300)?;
        }
        teller.say(format!("Created {path}"));
    }
    for remote in &recipe.remotes {
        teller.say(format!("Fetching {} ({})…", remote.name, remote.url));
        // No `--prune`: in a repository that was already here, its remote-tracking refs are
        // its own business.
        match shell::git(&["fetch", "--tags", &remote.name], &path, 3600) {
            Ok(fetched) if fetched.ok() => {}
            Ok(fetched) => teller.problem(format!("could not fetch {}: {}", remote.name, fetched.output().lines().last().unwrap_or(""))),
            Err(error) => teller.problem(format!("could not fetch {}: {error}", remote.name)),
        }
    }
    if recipe.has_pack {
        let packs = Path::new(&path).join(git(&["rev-parse", "--git-path", "objects/pack"], &path, 300)?);
        let unique = uuid::Uuid::new_v4().simple().to_string();
        let target = packs.join(format!("pack-baboon-restore-{}.pack", &unique[..8]));
        std::fs::create_dir_all(&packs).map_err(|e| e.to_string())?;
        std::fs::copy(folder.join("objects.pack"), &target).map_err(|e| e.to_string())?;
        git(&["index-pack", &target.to_string_lossy()], &path, 3600)?;
        teller.say(format!("Restored {} of local commits and stashes", bytes_short(recipe.pack_bytes)));
    }
    let mut made = 0;
    for (reference, is_branch) in recipe.branches.iter().map(|branch| (branch, true)).chain(recipe.tags.iter().map(|tag| (tag, false))) {
        let full = format!("{}{}", if is_branch { "refs/heads/" } else { "refs/tags/" }, reference.name);
        if git(&["rev-parse", "--verify", "-q", &full], &path, 300).is_ok() {
            continue;
        }
        // `-e` on the object itself: a tag may point at a tag object, not a commit.
        if git(&["cat-file", "-e", &reference.sha], &path, 300).is_err() {
            let short: String = reference.sha.chars().take(8).collect();
            teller.problem(format!("{} points at {short}, which neither a remote nor the backup has", reference.name));
            continue;
        }
        git(&["update-ref", &full, &reference.sha], &path, 300)?;
        if let (true, Some(remote), Some(merge)) = (is_branch, &reference.upstream_remote, &reference.upstream_merge) {
            let _ = git(&["config", &format!("branch.{}.remote", reference.name), remote], &path, 300);
            let _ = git(&["config", &format!("branch.{}.merge", reference.name), merge], &path, 300);
        }
        made += 1;
    }
    if made > 0 {
        teller.say(format!("Put back {made} branch(es) and tag(s)"));
    }
    if !existed {
        for remote in &recipe.remotes {
            let _ = shell::git(&["remote", "set-head", &remote.name, "--auto"], &path, 60);
        }
    }

    for worktree in &recipe.worktrees {
        let at = moved(&worktree.path);
        if worktree.is_main {
            if !existed {
                match &worktree.branch {
                    Some(branch) => git(&["checkout", "-q", "-f", branch], &path, 300)?,
                    None => git(&["checkout", "-q", "-f", "--detach", &worktree.head], &path, 300)?,
                };
                apply_work(worktree, &at, folder, teller);
            }
            continue;
        }
        if Path::new(&at).exists() {
            teller.say(format!("{} is already there; left as it is", last_name(&at)));
            continue;
        }
        if let Some(parent) = Path::new(&at).parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let added = match &worktree.branch {
            Some(branch) => shell::git(&["worktree", "add", "-q", &at, branch], &path, 600),
            None => shell::git(&["worktree", "add", "-q", "--detach", &at, &worktree.head], &path, 600),
        }
        .map_err(|e| e.to_string())?;
        if !added.ok() {
            teller.problem(format!("worktree {at}: {}", added.output().trim()));
            continue;
        }
        if worktree.is_locked {
            let _ = git(&["worktree", "lock", &at], &path, 300);
        }
        let on = worktree.branch.clone().unwrap_or_else(|| worktree.head.chars().take(8).collect());
        teller.say(format!("Worktree {} on {on}", last_name(&at)));
        apply_work(worktree, &at, folder, teller);
    }

    // Oldest first, so the newest ends up as stash@{0}, as it was.
    let present: BTreeSet<String> =
        git(&["stash", "list", "--format=%H"], &path, 300).unwrap_or_default().lines().map(str::to_string).collect();
    for stash in recipe.stashes.iter().rev().filter(|stash| !present.contains(&stash.sha)) {
        match shell::git(&["stash", "store", "-m", &stash.message, &stash.sha], &path, 60) {
            Ok(stored) if stored.ok() => {}
            Ok(stored) => teller.problem(format!("stash “{}”: {}", stash.message, stored.output().trim())),
            Err(error) => teller.problem(format!("stash “{}”: {error}", stash.message)),
        }
    }
    if !recipe.stashes.is_empty() {
        teller.say(format!("{} stash(es)", recipe.stashes.len()));
    }
    Ok(())
}

fn apply_work(worktree: &WorktreeRecipe, path: &str, folder: &Path, teller: &mut Teller) {
    let work = folder.join(&worktree.key);
    for (name, index, present) in
        [("staged.patch", true, worktree.has_staged_patch), ("unstaged.patch", false, worktree.has_unstaged_patch)]
    {
        if !present {
            continue;
        }
        let patch = work.join(name).to_string_lossy().into_owned();
        let mut arguments = vec!["apply", "--binary", "--whitespace=nowarn"];
        if index {
            arguments.push("--index");
        }
        arguments.push(&patch);
        match shell::git(&arguments, path, 600) {
            Ok(result) if result.ok() => {}
            Ok(result) => teller.problem(format!("{}: {name} did not apply — {}", last_name(path), result.output().trim())),
            Err(error) => teller.problem(format!("{}: {name} did not apply — {error}", last_name(path))),
        }
    }
    let mut copied = 0;
    for name in &worktree.files {
        let target = Path::new(path).join(name);
        if std::fs::symlink_metadata(&target).is_ok() {
            continue;
        }
        let placed = target
            .parent()
            .map(std::fs::create_dir_all)
            .unwrap_or(Ok(()))
            .and_then(|_| super::homes::copy_tree(&work.join("files").join(name), &target));
        match placed {
            Ok(()) => copied += 1,
            Err(error) => teller.problem(format!("{name}: {error}")),
        }
    }
    let changed = usize::from(worktree.has_staged_patch) + usize::from(worktree.has_unstaged_patch);
    if changed + copied > 0 {
        teller.say(format!("  uncommitted work: {changed} patch(es), {copied} untracked file(s)"));
    }
    if !worktree.skipped.is_empty() {
        let first: Vec<&str> = worktree.skipped.iter().take(5).map(String::as_str).collect();
        teller.say(format!("  not in the backup (too large): {}{}", first.join(", "), if worktree.skipped.len() > 5 { "…" } else { "" }));
    }
}

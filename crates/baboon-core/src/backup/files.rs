//! Puts unpacked files into place under the home folder, merging rather than replacing: a
//! file this Mac lacks is placed, one the backup has newer replaces this Mac's, one this Mac
//! has newer is kept. The staging folder is on the same volume as the home folder, so placing
//! is a rename. Configuration files (`.zshrc`, `.gitconfig`) that differ keep this Mac's copy
//! beside the restored one as `<name>.before-baboon-restore`.
//!
//! Under another home folder (`PathRemap`) the paths written inside files move too: Claude
//! Code's project folders are renamed to the new home's spelling, the small JSON and TOML files
//! that name folders are rewritten, and a Codex rollout's first line — the session's `cwd`,
//! which is how a session is found for a folder — is rewritten as the file is placed.

use super::archive::Cancel;
use super::PathRemap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stats {
    pub placed: usize,
    pub replaced: usize,
    pub kept: usize,
    pub failed: Vec<String>,
}

impl Stats {
    pub fn summary(&self) -> String {
        let mut parts = vec![format!("{} placed", self.placed)];
        if self.replaced > 0 {
            parts.push(format!("{} replaced with newer", self.replaced));
        }
        if self.kept > 0 {
            parts.push(format!("{} newer here, kept", self.kept));
        }
        if !self.failed.is_empty() {
            parts.push(format!("{} failed", self.failed.len()));
        }
        parts.join(", ")
    }

    pub fn add(&mut self, other: Stats) {
        self.placed += other.placed;
        self.replaced += other.replaced;
        self.kept += other.kept;
        self.failed.extend(other.failed);
    }
}

/// Files whose text names folders, rewritten under another home (home-relative).
pub const PATH_BEARING_FILES: [&str; 7] = [
    ".claude.json",
    ".claude/settings.json",
    ".claude/settings.local.json",
    ".codex/config.toml",
    ".local/share/crush/projects.json",
    ".factory/sessions-index.json",
    ".factory/settings.json",
];

/// Merges `staged/<relative>` for each of `paths` into `home/<relative>`.
pub fn merge(paths: &[String], staged: &Path, home: &Path, remap: Option<&PathRemap>, configuration_files: bool, cancel: &Cancel) -> Stats {
    let mut stats = Stats::default();
    for path in paths {
        let root = staged.join(path);
        let Ok(info) = std::fs::symlink_metadata(&root) else { continue };
        if !info.is_dir() {
            place(&root, path, home, remap, configuration_files, &mut stats);
            continue;
        }
        // Listed first: placing moves a file out of the folder being walked.
        let mut found: Vec<(String, PathBuf)> = Vec::new();
        super::homes::walk(&root, path, &mut |relative, item, info| {
            if !info.is_dir() {
                found.push((relative.to_string(), item.to_path_buf()));
            }
            true
        });
        for (relative, item) in found {
            if cancel.is_set() {
                return stats;
            }
            place(&item, &relative, home, remap, configuration_files, &mut stats);
        }
    }
    stats
}

/// The home-relative path a restored file goes to: Claude Code's per-folder directories
/// renamed for the new home.
pub fn destination(relative: &str, remap: Option<&PathRemap>) -> String {
    let Some(remap) = remap else { return relative.to_string() };
    let mut parts: Vec<String> = relative.split('/').map(str::to_string).collect();
    // `.claude/projects/<folder>`, `.config/claude/projects/<folder>`, and Droid's
    // `.factory/sessions/<folder>`, all named the same way.
    let names: Vec<&str> = parts.iter().map(String::as_str).collect();
    let folder = match names.as_slice() {
        [".claude", "projects", _, ..] | [".factory", "sessions", _, ..] => Some(2),
        [".config", "claude", "projects", _, ..] => Some(3),
        _ => None,
    };
    if let Some(index) = folder {
        parts[index] = remap.claude_folder(&parts[index]);
    }
    parts.join("/")
}

fn place(source: &Path, relative: &str, home: &Path, remap: Option<&PathRemap>, configuration: bool, stats: &mut Stats) {
    let target = home.join(destination(relative, remap));
    let placed = (|| -> std::io::Result<Option<bool>> {
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let exists = std::fs::symlink_metadata(&target).is_ok();
        if exists {
            if configuration {
                if same_contents(source, &target) {
                    return Ok(None);
                }
                let aside = PathBuf::from(format!("{}.before-baboon-restore", target.display()));
                remove(&aside);
                std::fs::rename(&target, &aside)?;
            } else {
                if modified(source) <= modified(&target) {
                    return Ok(None);
                }
                remove(&target);
            }
        }
        move_item(source, &target)?;
        if let Some(remap) = remap {
            rewrite(&target, relative, remap);
        }
        Ok(Some(exists))
    })();
    match placed {
        Ok(None) => stats.kept += 1,
        Ok(Some(true)) => stats.replaced += 1,
        Ok(Some(false)) => stats.placed += 1,
        Err(error) => stats.failed.push(format!("{relative}: {error}")),
    }
}

fn same_contents(a: &Path, b: &Path) -> bool {
    matches!((std::fs::read(a), std::fs::read(b)), (Ok(a), Ok(b)) if a == b)
}

fn remove(path: &Path) {
    match std::fs::symlink_metadata(path) {
        Ok(info) if info.is_dir() => drop(std::fs::remove_dir_all(path)),
        Ok(_) => drop(std::fs::remove_file(path)),
        Err(_) => {}
    }
}

/// A rename, or across volumes a copy and a removal.
pub(crate) fn move_item(source: &Path, target: &Path) -> std::io::Result<()> {
    if std::fs::rename(source, target).is_ok() {
        return Ok(());
    }
    super::homes::copy_tree(source, target)?;
    remove(source);
    Ok(())
}

/// The path-bearing text in a placed file, moved to the new home.
fn rewrite(file: &Path, relative: &str, remap: &PathRemap) {
    if PATH_BEARING_FILES.contains(&relative) {
        let Ok(text) = std::fs::read_to_string(file) else { return };
        let moved = remap.text(&text);
        if moved != text {
            let _ = write_in_place(&moved, file);
        }
        return;
    }
    let name = file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    if (relative.starts_with(".codex/sessions/") || relative.starts_with(".codex/archived_sessions/"))
        && name.starts_with("rollout-")
        && name.ends_with(".jsonl")
    {
        rewrite_first_line(file, remap);
    }
}

/// Replaces the first line of `file` (a Codex rollout's `session_meta`) with its remapped
/// text, streaming the rest across unchanged.
pub fn rewrite_first_line(file: &Path, remap: &PathRemap) {
    let Ok(input) = std::fs::File::open(file) else { return };
    let mut reader = std::io::BufReader::with_capacity(64 << 10, input);
    let mut head = Vec::new();
    // A first line past 8 MiB is no session header.
    let limit = (8 << 20) + 1;
    match std::io::Read::take(&mut reader, limit).read_until(b'\n', &mut head) {
        Ok(_) if head.last() == Some(&b'\n') => {}
        _ => return,
    }
    head.pop();
    let line = String::from_utf8_lossy(&head).into_owned();
    let moved = remap.text(&format!("{line}\n"));
    let moved = moved.strip_suffix('\n').unwrap_or(&moved);
    if moved == line {
        return;
    }
    let name = file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let temporary = file.with_file_name(format!(".{name}.baboon-restore"));
    let date = std::fs::symlink_metadata(file).and_then(|info| info.modified()).ok();
    let written = (|| -> std::io::Result<()> {
        let mut output = std::fs::File::create(&temporary)?;
        output.write_all(moved.as_bytes())?;
        output.write_all(b"\n")?;
        std::io::copy(&mut reader, &mut output)?;
        output.flush()?;
        std::fs::rename(&temporary, file)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
        return;
    }
    set_modified(file, date);
}

/// Writes `text` into the existing file, keeping its inode and mode — the way a save does —
/// rather than replacing it.
fn write_in_place(text: &str, file: &Path) -> std::io::Result<()> {
    let date = std::fs::symlink_metadata(file).and_then(|info| info.modified()).ok();
    let mut handle = std::fs::OpenOptions::new().write(true).truncate(true).open(file)?;
    handle.write_all(text.as_bytes())?;
    drop(handle);
    set_modified(file, date);
    Ok(())
}

fn set_modified(file: &Path, date: Option<SystemTime>) {
    if let (Some(date), Ok(handle)) = (date, std::fs::OpenOptions::new().write(true).open(file)) {
        let _ = handle.set_modified(date);
    }
}

fn modified(path: &Path) -> f64 {
    std::fs::symlink_metadata(path).and_then(|info| info.modified()).map(crate::time::seconds_of).unwrap_or(f64::NEG_INFINITY)
}

/// A restored SQLite database: placed when this Mac has none or an older one, and the old
/// one's `-wal` and `-shm` removed with it — a write-ahead log left beside a different
/// database file would be replayed into it.
pub fn place_sqlite(source: &Path, relative: &str, home: &Path, remap: Option<&PathRemap>) -> bool {
    let target = home.join(destination(relative, remap));
    if target.exists() && modified(source) <= modified(&target) {
        return false;
    }
    if let Some(parent) = target.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", target.display()));
    }
    move_item(source, &target).is_ok()
}

//! What a pane reads to show a file: bounded, cached by the file's stamp, and decided once
//! off the UI thread. Also what was typed into a file and not saved.
//!
//! Caches here have an owner (the store), a key (the path, or the diff request), an
//! invalidation rule (the stamp, or the request's version), and two bounds: an entry count
//! and an estimated byte cost. `DocumentEdits` is deliberately **not** a cache.

use crate::changes::{self, ChangedFile, Contents, DiffSide};
use crate::files::FileStamp;
use crate::markdown::{self, budget, Chunk};
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::io::Read;
use std::path::Path;

/// A small recency cache bounded by entry count and estimated bytes.
pub struct CostLimitedCache<K, V> {
    count_limit: usize,
    cost_limit: usize,
    entries: HashMap<K, (V, usize, u64)>,
    clock: u64,
    total_cost: usize,
}

impl<K: Hash + Eq + Clone, V: Clone> CostLimitedCache<K, V> {
    pub fn new(count_limit: usize, cost_limit: usize) -> Self {
        CostLimitedCache { count_limit, cost_limit, entries: HashMap::new(), clock: 0, total_cost: 0 }
    }

    pub fn count(&self) -> usize {
        self.entries.len()
    }

    pub fn total_cost(&self) -> usize {
        self.total_cost
    }

    pub fn value(&mut self, key: &K) -> Option<V> {
        let entry = self.entries.get_mut(key)?;
        self.clock = self.clock.wrapping_add(1);
        entry.2 = self.clock;
        Some(entry.0.clone())
    }

    /// An entry that costs more than the whole cache is not kept — and neither is the one it
    /// would have replaced.
    pub fn insert(&mut self, value: V, key: K, cost: usize) {
        self.remove(&key);
        if cost > self.cost_limit || self.count_limit == 0 {
            return;
        }
        while self.entries.len() >= self.count_limit || self.total_cost + cost > self.cost_limit {
            let Some(oldest) = self.entries.iter().min_by_key(|(_, entry)| entry.2).map(|(key, _)| key.clone()) else { break };
            self.remove(&oldest);
        }
        self.clock = self.clock.wrapping_add(1);
        self.entries.insert(key, (value, cost, self.clock));
        self.total_cost += cost;
    }

    pub fn remove(&mut self, key: &K) {
        if let Some(old) = self.entries.remove(key) {
            self.total_cost -= old.1;
        }
    }
}

// MARK: Languages

/// Suffixes that say what a copy of a file is for rather than what is in it:
/// `config.json.example` is JSON, `docker-compose.yml.dist` is YAML.
const COPY_SUFFIXES: [&str; 20] = [
    "example",
    "sample",
    "template",
    "tmpl",
    "tpl",
    "dist",
    "default",
    "local",
    "dev",
    "development",
    "prod",
    "production",
    "staging",
    "test",
    "int",
    "bak",
    "orig",
    "old",
    "legacy",
    "backup",
];

/// A name's extension: nothing for a dotfile or a trailing dot.
fn extension(name: &str) -> &str {
    match name.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < name.len() => &name[dot + 1..],
        _ => "",
    }
}

/// The editor language for a path, from its name.
pub fn language(path: &str) -> &'static str {
    language_for_name(&path.rsplit('/').next().unwrap_or(path).to_lowercase())
}

fn language_for_name(name: &str) -> &'static str {
    // Env files, however they are suffixed: .env, .env.example, .env.local.template, prod.env.
    if name == ".env" || name.starts_with(".env.") || name.ends_with(".env") {
        return "dotenv";
    }
    match name {
        "dockerfile" | "containerfile" => return "dockerfile",
        "podfile" | "fastfile" | "gemfile" | "rakefile" | "brewfile" | "vagrantfile" | "appfile" => return "ruby",
        ".gitignore" | ".dockerignore" | ".npmignore" | ".prettierignore" | ".eslintignore" | ".gitattributes" | ".gitkeep"
        | ".vercelignore" | ".slugignore" | "codeowners" => return "shell",
        ".npmrc" | ".yarnrc" | ".nvmrc" | ".node-version" | ".python-version" | ".ruby-version" | ".tool-versions" | ".gitconfig"
        | ".gitmodules" | ".flake8" | ".pylintrc" | ".coveragerc" | "cargo.lock" | "poetry.lock" | "pipfile" => return "ini",
        ".prettierrc" | ".swcrc" | ".babelrc" | ".eslintrc" | ".stylelintrc" | ".jshintrc" | ".lintstagedrc" | ".watchmanconfig"
        | "flake.lock" => return "json",
        ".cursorrules" | ".windsurfrules" | "license" | "changelog" => return "markdown",
        "yarn.lock" | ".yarnrc.yml" | ".clang-format" => return "yaml",
        ".zshrc" | ".bashrc" | ".bash_profile" | ".zprofile" | ".profile" | ".envrc" => return "shell",
        _ => {}
    }
    let ext = extension(name);
    // A copy's suffix comes off and the rest says what it is (config.json.example → json).
    if COPY_SUFFIXES.contains(&ext) && name.chars().count() > ext.chars().count() + 1 {
        let rest = &name[..name.len() - ext.len() - 1];
        if rest.contains('.') {
            let found = language_for_name(rest);
            if found != "plaintext" {
                return found;
            }
        }
    }
    match ext {
        "env" => "dotenv",
        "jsonl" | "ndjson" | "geojson" | "har" | "code-workspace" => "json",
        "snap" => "javascript",
        "iml" | "csproj" | "fsproj" | "vcxproj" | "props" | "targets" | "resx" | "nuspec" | "wsdl" | "xaml" => "xml",
        "mdc" => "markdown",
        "swift" => "swift",
        "ts" | "mts" | "cts" | "tsx" => "typescript",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "json" | "jsonc" | "webmanifest" => "json",
        "md" | "markdown" | "mdx" => "markdown",
        "yml" | "yaml" => "yaml",
        "py" | "pyi" => "python",
        "sh" | "zsh" | "bash" | "command" | "zshrc" | "bashrc" => "shell",
        "html" | "htm" | "xhtml" | "vue" => "html",
        "css" => "css",
        "scss" => "scss",
        "less" => "less",
        "sql" => "sql",
        "go" => "go",
        "rs" => "rust",
        "rb" | "erb" => "ruby",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "c" | "h" => "c",
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" | "mm" => "cpp",
        "m" => "objective-c",
        "cs" => "csharp",
        "fs" | "fsx" => "fsharp",
        "php" => "php",
        "pl" | "pm" => "perl",
        "lua" => "lua",
        "dart" => "dart",
        "scala" => "scala",
        "r" => "r",
        "ps1" | "psm1" => "powershell",
        "bat" | "cmd" => "bat",
        "xml" | "plist" | "xib" | "storyboard" | "svg" | "xsd" | "xsl" | "entitlements" => "xml",
        "toml" | "ini" | "cfg" | "conf" | "properties" | "editorconfig" => "ini",
        "graphql" | "gql" => "graphql",
        "proto" => "protobuf",
        "tf" | "hcl" => "hcl",
        "pug" | "jade" => "pug",
        "hbs" | "handlebars" => "handlebars",
        "twig" => "twig",
        _ => "plaintext",
    }
}

// MARK: File previews

#[derive(Debug, Clone, PartialEq)]
pub enum PreviewKind {
    Markdown,
    Image,
    Text { language: &'static str },
    Binary,
    TooLarge,
    Missing(String),
}

/// What the file explorer shows for a file, read once and cached by path and stamp.
#[derive(Debug, Clone, PartialEq)]
pub struct FilePreview {
    pub kind: PreviewKind,
    pub text: String,
    /// An image's bytes as read; decoding and thumbnailing belong to whoever draws it.
    pub image_data: Option<Vec<u8>>,
    /// What the file was when this was read: what a save checks before it writes.
    pub stamp: Option<FileStamp>,
    /// Whether the text is exactly the file's bytes. Invalid UTF-8 is shown with replacement
    /// characters, and saving that would rewrite the bytes — so such a file is read-only.
    pub is_valid_utf8: bool,
    /// Decided once, here, so no view scans a large Markdown source to choose its mode.
    pub allows_markdown_preview: bool,
    /// The document cut into runs for the lazy page, when it is Markdown within budget.
    pub markdown_runs: Vec<Chunk>,
}

impl FilePreview {
    fn of(kind: PreviewKind, stamp: Option<FileStamp>) -> FilePreview {
        FilePreview {
            kind,
            text: String::new(),
            image_data: None,
            stamp,
            is_valid_utf8: true,
            allows_markdown_preview: true,
            markdown_runs: Vec::new(),
        }
    }
}

/// The runs of a Markdown document within budget, or `None` when the document or any run is
/// over it. Both bounds are checked without building anything first.
pub fn markdown_runs(data: &[u8]) -> Option<Vec<Chunk>> {
    if data.len() > budget::DOCUMENT_BYTES || data.iter().filter(|byte| **byte == b'\n').count() + 1 > budget::DOCUMENT_LINES {
        return None;
    }
    let chunks = markdown::chunks(&String::from_utf8_lossy(data), 48, false);
    let fits = |chunk: &Chunk| {
        chunk.text.len() <= budget::RUN_BYTES && chunk.text.bytes().filter(|byte| *byte == b'\n').count() < budget::RUN_LINES
    };
    chunks.iter().all(fits).then_some(chunks)
}

pub const MARKDOWN_EXTENSIONS: [&str; 5] = ["md", "markdown", "mdx", "mdown", "mkd"];
pub const IMAGE_EXTENSIONS: [&str; 12] = ["png", "jpg", "jpeg", "gif", "webp", "heic", "heif", "bmp", "tiff", "tif", "ico", "svg"];
pub const IMAGE_LIMIT: usize = 20 * 1024 * 1024;

/// Reads and caches file previews. Owned by whoever reads for the panes; call off the UI thread.
pub struct FilePreviewStore {
    /// Each with the file's stamp, and when it was read.
    cache: CostLimitedCache<String, (FileStamp, f64, FilePreview)>,
}

/// Linux times a file by its clock's ticks, up to 10 ms each: what is read this soon after a write
/// may be written again without the stamp showing it, so it is not kept as an answer.
const SETTLED_SECONDS: f64 = 0.05;

impl Default for FilePreviewStore {
    fn default() -> Self {
        FilePreviewStore { cache: CostLimitedCache::new(32, 24 * 1024 * 1024) }
    }
}

impl FilePreviewStore {
    pub fn load(&mut self, path: &str, force: bool) -> FilePreview {
        let _trace = crate::trace::span(c"File preview");
        let Some(stamp) = FileStamp::of(Path::new(path)) else {
            self.cache.remove(&path.to_string());
            return FilePreview::of(PreviewKind::Missing("The file is not there any more.".into()), None);
        };
        if !force {
            let same = |(previous, read_at, _): &(FileStamp, f64, FilePreview)| {
                *previous == stamp && (read_at - stamp.modified).abs() > SETTLED_SECONDS
            };
            if let Some((.., preview)) = self.cache.value(&path.to_string()).filter(same) {
                return preview;
            }
        }
        let read_at = crate::time::now_seconds();
        let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
        let ext = extension(&name);
        let is_image = IMAGE_EXTENSIONS.contains(&ext);
        let limit = if is_image { IMAGE_LIMIT } else { changes::DIFF_LIMIT };
        let mut preview = FilePreview::of(PreviewKind::TooLarge, Some(stamp));
        if stamp.size as usize <= limit {
            // A file may grow after the stat; never read an unbounded file into the cache.
            let mut data = Vec::new();
            match std::fs::File::open(path).and_then(|file| file.take(limit as u64 + 1).read_to_end(&mut data)) {
                Err(_) => preview.kind = PreviewKind::Missing("The file could not be read.".into()),
                Ok(_) if data.len() > limit => {}
                Ok(_) if is_image => {
                    preview.kind = PreviewKind::Image;
                    preview.image_data = Some(data);
                }
                Ok(_) if data.iter().take(8192).any(|byte| *byte == 0) => preview.kind = PreviewKind::Binary,
                Ok(_) => {
                    let is_markdown = MARKDOWN_EXTENSIONS.contains(&ext);
                    preview.kind = if is_markdown { PreviewKind::Markdown } else { PreviewKind::Text { language: language(path) } };
                    if is_markdown {
                        match markdown_runs(&data) {
                            Some(runs) => preview.markdown_runs = runs,
                            None => preview.allows_markdown_preview = false,
                        }
                    }
                    // Decoded strictly first: text the app could not write back byte for byte
                    // is shown (lossily) but never edited.
                    match String::from_utf8(data) {
                        Ok(exact) => preview.text = exact,
                        Err(error) => {
                            preview.text = String::from_utf8_lossy(error.as_bytes()).into_owned();
                            preview.is_valid_utf8 = false;
                        }
                    }
                }
            }
        }
        // The runs carry a second copy of a Markdown document's text, and count as such.
        let cost = preview.text.len()
            + preview.markdown_runs.iter().map(|run| run.text.len()).sum::<usize>()
            + preview.image_data.as_ref().map(Vec::len).unwrap_or(0);
        self.cache.insert((stamp, read_at, preview.clone()), path.to_string(), cost);
        preview
    }

    pub fn cached_bytes(&self) -> usize {
        self.cache.total_cost()
    }
}

// MARK: Diff contents

/// One diff request: the file, the side, and the content revision it was asked at. Git's
/// status letter is not a content version — another edit can stay `M` — so the revision is
/// part of the key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiffKey {
    pub worktree_path: String,
    pub file: ChangedFile,
    pub side: DiffSide,
    pub version: String,
}

/// Caches both complete sides of a diff. A request abandoned while git ran (`still_wanted`
/// says no) is returned to its caller but not kept.
pub struct DiffContentStore {
    cache: CostLimitedCache<DiffKey, Contents>,
}

impl Default for DiffContentStore {
    fn default() -> Self {
        DiffContentStore { cache: CostLimitedCache::new(32, 24 * 1024 * 1024) }
    }
}

impl DiffContentStore {
    pub fn load(&mut self, key: &DiffKey, still_wanted: impl Fn() -> bool) -> Contents {
        let _trace = crate::trace::span(c"Diff contents");
        if let Some(cached) = self.cache.value(key) {
            return cached;
        }
        let fresh = changes::contents(&key.worktree_path, &key.file, &key.side);
        if still_wanted() {
            self.cache.insert(fresh.clone(), key.clone(), fresh.original.len() + fresh.modified.len());
        }
        fresh
    }

    pub fn count(&self) -> usize {
        self.cache.count()
    }
}

// MARK: Unsaved edits

struct Buffer {
    text: String,
    /// What the file held when it was last read or saved; `text != saved` is "unsaved".
    saved: String,
    /// The file as it was then; a save refuses to write over anything else.
    base: Option<FileStamp>,
}

/// What has been typed into files and not yet saved.
///
/// This is the user's work, not a cache: nothing here is evicted. An entry leaves when its
/// file is saved and read back, or when the user discards it — never by a bound. What bounds
/// it is that only an edited file has an entry, and every buffer came through the preview
/// store's read limit. Every mutating call says whether the *set of unsaved paths* changed,
/// which is all a view may be redrawn for; the text changes with every keystroke.
#[derive(Default)]
pub struct DocumentEdits {
    dirty_paths: HashSet<String>,
    buffers: HashMap<String, Buffer>,
}

impl DocumentEdits {
    pub fn dirty_paths(&self) -> &HashSet<String> {
        &self.dirty_paths
    }

    pub fn is_dirty(&self, path: &str) -> bool {
        self.dirty_paths.contains(path)
    }

    /// The text the user has in the editor for `path`, when it differs from what was read.
    pub fn text(&self, path: &str) -> Option<&str> {
        self.buffers.get(path).map(|buffer| buffer.text.as_str())
    }

    /// The stamp the buffer's edits are based on: what a save checks against.
    pub fn base(&self, path: &str) -> Option<FileStamp> {
        self.buffers.get(path).and_then(|buffer| buffer.base)
    }

    /// The editor's text changed. `saved_text` and `stamp` describe the file as it was read
    /// for this editor; they are taken only when the buffer is new, so a later read cannot
    /// move the point "unsaved" is measured from.
    pub fn edited(&mut self, text: &str, path: &str, saved_text: &str, stamp: Option<FileStamp>) -> bool {
        if let Some(buffer) = self.buffers.get_mut(path) {
            buffer.text = text.to_string();
            let dirty = buffer.text != buffer.saved;
            return self.publish(path, dirty);
        }
        if text == saved_text {
            return false;
        }
        self.buffers.insert(path.to_string(), Buffer { text: text.to_string(), saved: saved_text.to_string(), base: stamp });
        self.publish(path, true)
    }

    /// The file now holds `text`. Typing that happened while the write was in flight stays
    /// unsaved; otherwise the buffer is kept until the reader has read the file back.
    pub fn mark_saved(&mut self, path: &str, text: &str, stamp: Option<FileStamp>) -> bool {
        let Some(buffer) = self.buffers.get_mut(path) else { return false };
        buffer.saved = text.to_string();
        buffer.base = stamp;
        let dirty = buffer.text != buffer.saved;
        self.publish(path, dirty)
    }

    /// Drops a saved buffer once the reader has read the same text back from the file.
    pub fn drop_if_saved(&mut self, path: &str, disk_text: &str) -> bool {
        match self.buffers.get(path) {
            Some(buffer) if buffer.text == buffer.saved && buffer.text == disk_text => {
                self.buffers.remove(path);
                self.publish(path, false)
            }
            _ => false,
        }
    }

    /// Throws away what was typed into `path`.
    pub fn discard(&mut self, path: &str) -> bool {
        self.buffers.remove(path).is_some() && self.publish(path, false)
    }

    fn publish(&mut self, path: &str, dirty: bool) -> bool {
        if dirty {
            self.dirty_paths.insert(path.to_string())
        } else {
            self.dirty_paths.remove(path)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> String {
        let folder = std::env::temp_dir().join(format!("baboon-documents-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder.to_string_lossy().into_owned()
    }

    #[test]
    fn the_cache_evicts_by_bytes_and_recency() {
        let mut cache: CostLimitedCache<String, String> = CostLimitedCache::new(3, 8);
        let key = |name: &str| name.to_string();
        cache.insert(key("a"), key("a"), 3);
        cache.insert(key("b"), key("b"), 3);
        assert_eq!(cache.value(&key("a")), Some(key("a")));
        cache.insert(key("c"), key("c"), 3);
        assert_eq!(cache.value(&key("b")), None);
        assert_eq!(cache.value(&key("a")), Some(key("a")));
        assert!(cache.total_cost() <= 8);
        cache.insert(key("too large"), key("a"), 9);
        assert_eq!(cache.value(&key("a")), None, "an oversized replacement must not leave the old document");
        assert_eq!(cache.count(), 1);
    }

    #[test]
    fn a_language_comes_from_the_name_however_it_is_suffixed() {
        let lang = |name: &str| language(&format!("/r/{name}"));
        for name in [".env", ".env.example", ".env.local", ".env.local.template", ".env.prod", "prod.env", ".ENV.test"] {
            assert_eq!(lang(name), "dotenv", "{name}");
        }
        let expected = [
            ("config.json.example", "json"),
            ("docker-compose.yml.dist", "yaml"),
            ("settings.py.bak", "python"),
            ("app.template", "plaintext"),
            ("notes.txt", "plaintext"),
            (".gitignore", "shell"),
            (".npmrc", "ini"),
            (".prettierrc", "json"),
            (".cursorrules", "markdown"),
            ("yarn.lock", "yaml"),
            ("Cargo.lock", "ini"),
            ("events.jsonl", "json"),
            ("Button.test.tsx.snap", "javascript"),
            ("Dockerfile", "dockerfile"),
            ("main.swift", "swift"),
            ("index.test.ts", "typescript"),
            ("lib.rs", "rust"),
            ("trailing.", "plaintext"),
        ];
        for (name, language) in expected {
            assert_eq!(lang(name), language, "{name}");
        }
    }

    #[test]
    fn a_preview_follows_the_file_and_knows_what_it_cannot_show() {
        let root = scratch("preview");
        let mut store = FilePreviewStore::default();
        let file = format!("{root}/preview.swift");
        std::fs::write(&file, "old text").unwrap();
        let first = store.load(&file, false);
        assert_eq!((first.text.as_str(), &first.kind), ("old text", &PreviewKind::Text { language: "swift" }));
        assert_eq!(first.stamp, FileStamp::of(Path::new(&file)));
        // Replaced by a file of the same size: the inode says so.
        std::fs::remove_file(&file).unwrap();
        std::fs::write(&file, "new text").unwrap();
        assert_eq!(store.load(&file, false).text, "new text");
        std::fs::remove_file(&file).unwrap();
        assert!(matches!(store.load(&file, false).kind, PreviewKind::Missing(_)), "a deleted file does not stay cached");

        let empty = format!("{root}/empty.swift");
        std::fs::write(&empty, "").unwrap();
        let preview = store.load(&empty, false);
        assert_eq!(
            (&preview.kind, preview.text.as_str()),
            (&PreviewKind::Text { language: "swift" }, ""),
            "an empty file is a valid preview"
        );

        let large = format!("{root}/large.txt");
        std::fs::File::create(&large).unwrap().set_len(changes::DIFF_LIMIT as u64 + 1).unwrap();
        let preview = store.load(&large, false);
        assert_eq!((&preview.kind, preview.text.as_str()), (&PreviewKind::TooLarge, ""), "rejected before it is read");

        std::fs::write(format!("{root}/blob.bin"), [1u8, 0, 2]).unwrap();
        assert_eq!(store.load(&format!("{root}/blob.bin"), false).kind, PreviewKind::Binary);
        std::fs::write(format!("{root}/pixel.PNG"), [137u8, 80, 78, 71, 0, 0]).unwrap();
        let image = store.load(&format!("{root}/pixel.PNG"), false);
        assert_eq!((image.kind, image.image_data.map(|data| data.len())), (PreviewKind::Image, Some(6)));

        std::fs::write(format!("{root}/latin.txt"), [b'c', b'a', b'f', 0xE9]).unwrap();
        let latin = store.load(&format!("{root}/latin.txt"), false);
        assert_eq!((latin.text.as_str(), latin.is_valid_utf8), ("caf\u{FFFD}", false), "shown, and never to be saved back");
        assert!(store.cached_bytes() > 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_written_twice_in_one_tick_of_the_clock_shows_what_was_written_last() {
        let root = scratch("tick");
        let mut store = FilePreviewStore::default();
        let file = format!("{root}/notes.txt");
        let written = |text: &str, at: std::time::SystemTime| {
            std::fs::write(&file, text).unwrap();
            std::fs::File::options().write(true).open(&file).unwrap().set_modified(at).unwrap();
        };
        let now = std::time::SystemTime::now();
        written("old text", now);
        assert_eq!(store.load(&file, false).text, "old text");
        written("new text", now);
        assert_eq!(store.load(&file, false).text, "new text", "the same file, size and time");
        // One that has long been as it is comes from the cache.
        let before = now - std::time::Duration::from_secs(3600);
        written("one", before);
        assert_eq!(store.load(&file, false).text, "one");
        written("two", before);
        assert_eq!(store.load(&file, false).text, "one");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn markdown_is_cut_into_runs_within_budget_and_opens_as_source_over_it() {
        assert!(markdown_runs(&vec![65u8; budget::DOCUMENT_BYTES + 1]).is_none(), "too many bytes");
        assert!(markdown_runs(&vec![10u8; budget::DOCUMENT_LINES]).is_none(), "too many lines");
        assert!(markdown_runs(&vec![10u8; budget::RUN_LINES + 1]).is_none(), "one run nothing can cut is too long");
        assert_eq!(markdown_runs(b"# Title\n\nHello").map(|runs| runs.len()), Some(1));

        let root = scratch("markdown");
        let mut store = FilePreviewStore::default();
        let mut text = String::new();
        for section in 0..40 {
            text +=
                &format!("## Section {section}\n\n{}\n", (0..10).map(|i| format!("Line {i} of prose.\n")).collect::<Vec<_>>().join("\n"));
        }
        std::fs::write(format!("{root}/long.md"), &text).unwrap();
        let preview = store.load(&format!("{root}/long.md"), false);
        assert_eq!(preview.kind, PreviewKind::Markdown);
        assert!(preview.allows_markdown_preview && preview.markdown_runs.len() > 10);
        assert_eq!(preview.markdown_runs.iter().map(|run| run.text.as_str()).collect::<Vec<_>>().join("\n"), text);

        std::fs::write(format!("{root}/fence.md"), format!("```\n{}```\n", "x\n".repeat(budget::RUN_LINES + 10))).unwrap();
        let over = store.load(&format!("{root}/fence.md"), false);
        assert_eq!((over.kind, over.allows_markdown_preview, over.markdown_runs.len()), (PreviewKind::Markdown, false, 0));
        assert!(!over.text.is_empty(), "the source is still there to show");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn typing_makes_a_file_unsaved_and_a_save_or_typing_it_back_makes_it_saved_again() {
        let mut edits = DocumentEdits::default();
        let path = "/repo/src/main.swift";
        let stamp = Some(FileStamp { size: 5, modified: 1.0, inode: 7 });
        assert!(!edits.edited("hello", path, "hello", stamp), "the same text is not a change");
        assert_eq!((edits.is_dirty(path), edits.text(path)), (false, None), "and buys no buffer");
        assert!(edits.edited("hello!", path, "hello", stamp), "the unsaved set changed");
        assert_eq!((edits.is_dirty(path), edits.text(path), edits.base(path)), (true, Some("hello!"), stamp));
        // A later read must not become the thing unsaved is measured against.
        assert!(
            !edits.edited("hello!!", path, "something an agent wrote", Some(FileStamp { size: 99, modified: 2.0, inode: 8 })),
            "another keystroke publishes nothing"
        );
        assert_eq!(edits.base(path), stamp, "the buffer keeps the stamp it began with");
        assert!(edits.edited("hello", path, "hello", stamp));
        assert!(!edits.is_dirty(path), "typed back to what is on disk: nothing to save");
        assert!(edits.dirty_paths().is_empty());

        let mut edits = DocumentEdits::default();
        edits.edited("one", path, "", None);
        // The write of "one" was in flight while "one two" was typed.
        edits.edited("one two", path, "", None);
        edits.mark_saved(path, "one", Some(FileStamp { size: 3, modified: 3.0, inode: 1 }));
        assert_eq!((edits.is_dirty(path), edits.text(path)), (true, Some("one two")), "what was typed while it saved is still unsaved");
        edits.mark_saved(path, "one two", Some(FileStamp { size: 7, modified: 4.0, inode: 1 }));
        assert_eq!((edits.is_dirty(path), edits.text(path)), (false, Some("one two")), "kept until the reader has read it back");
        edits.drop_if_saved(path, "something else");
        assert!(edits.text(path).is_some());
        edits.drop_if_saved(path, "one two");
        assert_eq!(edits.text(path), None, "and then there is nothing to keep");
        edits.edited("more", path, "one two", None);
        assert!(edits.discard(path));
        assert!(!edits.discard(path), "nothing left to throw away");
        assert_eq!((edits.is_dirty(path), edits.text(path)), (false, None));
    }
}

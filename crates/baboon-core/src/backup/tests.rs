//! The backup file written, encrypted, read back and unpacked in part; paths moved from one
//! home to another and files merged into a home; a repository taken as a recipe and rebuilt;
//! and the whole round trip from one "Mac" to another. Every folder here is disposable: the
//! real home, data folder and keychain are never read or written.

use super::archive::{self, Cancel, Failure, Source};
use super::run::{self, Finish, Machine};
use super::*;
use crate::engine::Engine;
use crate::secrets::{MemorySecrets, Secrets};
use std::path::{Path, PathBuf};

/// A folder of this test's own, as the kernel spells it (`/private/var/…`, which is how git
/// and a directory walk report it), removed when dropped.
struct Root(PathBuf);

impl Root {
    fn new(label: &str) -> Root {
        let folder = std::env::temp_dir().join(format!("baboon-backup-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        Root(std::fs::canonicalize(&folder).unwrap())
    }

    fn at(&self, path: &str) -> PathBuf {
        self.0.join(path)
    }

    fn text(&self, path: &str) -> String {
        self.at(path).to_string_lossy().into_owned()
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write(text: &str, file: &Path) {
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

fn write_dated(text: &str, file: &Path, seconds: u64) {
    write(text, file);
    let date = std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
    std::fs::OpenOptions::new().write(true).open(file).unwrap().set_modified(date).unwrap();
}

fn read(file: &Path) -> Option<String> {
    std::fs::read_to_string(file).ok()
}

fn git(arguments: &[&str], at: &str) -> String {
    let mut all = vec!["-c", "user.name=t", "-c", "user.email=t@t"];
    all.extend(arguments);
    let result = crate::shell::git(&all, at, 60).unwrap();
    assert!(result.ok(), "git {arguments:?}: {}", result.output());
    result.stdout.trim().to_string()
}

fn sqlite(database: &Path, sql: &str) -> String {
    let result =
        crate::shell::run("/usr/bin/sqlite3", &[&database.to_string_lossy(), sql], None, std::time::Duration::from_secs(30)).unwrap();
    assert!(result.ok(), "{}", result.output());
    result.stdout.trim().to_string()
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| item.to_string()).collect()
}

// MARK: The file

/// A manifest root and a home with a folder to keep and one to leave out.
fn sources(root: &Root) -> Vec<Source> {
    let manifest = Manifest { home: "/Users/someone".into(), sections: vec![Section::Claude], ..Default::default() };
    write(&serde_json::to_string(&manifest).unwrap(), &root.at("m/.baboon-backup/manifest.json"));
    write("payload", &root.at("d/.baboon-backup/repos/001-x/main/staged.patch"));
    write("{\"a\":1}\n", &root.at("home/.claude/projects/-Users-someone-p/s.jsonl"));
    write("cached", &root.at("home/.claude/cache/c.bin"));
    write("not the cache", &root.at("home/.claude/cache2/keep.bin"));
    write("nested", &root.at("home/.config/claude/settings.json"));
    vec![
        Source::new(&root.at("m"), ".baboon-backup"),
        Source::new(&root.at("d"), ".baboon-backup"),
        Source::excluding(&root.at("home"), ".claude", |path| path.starts_with(".claude/cache/") || path == ".claude/cache"),
        Source::new(&root.at("home"), ".config/claude"),
    ]
}

#[test]
fn an_encrypted_file_reads_its_manifest_and_refuses_a_wrong_passphrase() {
    let root = Root::new("encrypted");
    let file = root.at("b.baboonbackup");
    archive::write(&sources(&root), &file, "a decent passphrase", &Cancel::new(), |_| {}).unwrap();
    assert!(archive::is_encrypted(&file));
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600, "only this user reads a backup");
    let manifest = archive::read_manifest(&file, "a decent passphrase").unwrap();
    assert_eq!((manifest.home.as_str(), manifest.sections.as_slice()), ("/Users/someone", [Section::Claude].as_slice()));
    assert_eq!(archive::read_manifest(&file, "not it at all"), Err(Failure::WrongPassphrase));
    assert_eq!(archive::read_manifest(&file, ""), Err(Failure::NeedsPassphrase));
    assert_eq!(
        archive::extract(&file, "not it at all", &root.at("never"), &Cancel::new(), &strings(&[".claude"]), &[]),
        Err(Failure::WrongPassphrase)
    );
    // A short passphrase works too: the key is derived here, not by the archive.
    let short = root.at("s.baboonbackup");
    archive::write(&sources(&root), &short, "12345678", &Cancel::new(), |_| {}).unwrap();
    assert_eq!(archive::read_manifest(&short, "12345678").unwrap().home, "/Users/someone");
    // Two files with one passphrase share nothing: each has a salt of its own.
    assert_ne!(std::fs::read(&short).unwrap()[12..28], std::fs::read(&file).unwrap()[12..28]);
    // What is not a backup says so.
    write("just some text, long enough to have a header's worth of bytes", &root.at("junk.baboonbackup"));
    assert_eq!(archive::read_manifest(&root.at("junk.baboonbackup"), ""), Err(Failure::NotABackup));
    assert!(matches!(archive::read_manifest(&root.at("missing.baboonbackup"), ""), Err(Failure::CannotOpen(_))));
    // A file from a newer build says that, rather than failing to decode.
    write(r#"{"format":7,"sections":[]}"#, &root.at("n/.baboon-backup/manifest.json"));
    archive::write(&[Source::new(&root.at("n"), ".baboon-backup")], &root.at("newer.baboonbackup"), "", &Cancel::new(), |_| {}).unwrap();
    assert_eq!(archive::read_manifest(&root.at("newer.baboonbackup"), ""), Err(Failure::NewerFormat(7)));
}

#[test]
fn an_unencrypted_extract_keeps_only_what_is_asked_for_and_never_the_excluded_folder() {
    let root = Root::new("plain");
    let file = root.at("b.baboonbackup");
    // A pipe in the folder: a live thing, never read (reading one would never end).
    let _ = sources(&root);
    let pipe = std::ffi::CString::new(root.text("home/.claude/agent.pipe")).unwrap();
    // SAFETY: the path is a NUL-terminated string.
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
    let mut seen = Vec::new();
    archive::write(&sources(&root), &file, "", &Cancel::new(), |path| seen.push(path.to_string())).unwrap();
    assert_eq!(seen, [".baboon-backup", ".baboon-backup", ".claude", ".config/claude"]);
    assert!(!archive::is_encrypted(&file));
    let out = root.at("out");
    let count = archive::extract(
        &file,
        "",
        &out,
        &Cancel::new(),
        &strings(&[".claude", ".config/claude", archive::MANIFEST_PATH]),
        &strings(&[".claude/cache2"]),
    )
    .unwrap();
    assert!(out.join(".claude/projects/-Users-someone-p/s.jsonl").exists());
    assert!(!out.join(".claude/cache").exists(), "left out when written");
    assert!(!out.join(".claude/agent.pipe").exists(), "a pipe is not data");
    assert!(!out.join(".claude/cache2").exists(), "left out when read");
    assert!(!out.join(".baboon-backup/repos").exists(), "not asked for");
    assert!(out.join(archive::MANIFEST_PATH).exists());
    assert_eq!(read(&out.join(".config/claude/settings.json")).as_deref(), Some("nested"), "a folder two levels down keeps its place");
    assert!(count >= 6, "{count} entries");
    // The folder that only begins with the same letters was written: exclusion is by whole names.
    let all = root.at("all");
    archive::extract(&file, "", &all, &Cancel::new(), &strings(&[".claude"]), &[]).unwrap();
    assert_eq!(read(&all.join(".claude/cache2/keep.bin")).as_deref(), Some("not the cache"));
    assert!(!all.join(".baboon-backup").exists());
}

#[test]
fn a_cancelled_write_leaves_no_file_and_the_key_is_the_standard_one() {
    let root = Root::new("cancelled");
    let file = root.at("b.baboonbackup");
    let cancel = Cancel::new();
    cancel.set();
    assert_eq!(archive::write(&sources(&root), &file, "", &cancel, |_| {}), Err(Failure::Cancelled));
    assert!(!file.exists());
    // Stopped part way through, too: the walk is cut and the partial file removed.
    let stop = Cancel::new();
    let stopper = stop.clone();
    assert_eq!(
        archive::write(&sources(&root), &file, "passphrase", &stop, move |path| if path == ".claude" {
            stopper.set()
        }),
        Err(Failure::Cancelled)
    );
    assert!(!file.exists());
    archive::write(&sources(&root), &file, "", &Cancel::new(), |_| {}).unwrap();
    assert_eq!(archive::extract(&file, "", &root.at("out"), &cancel, &strings(&[".claude"]), &[]), Err(Failure::Cancelled));

    // PBKDF2-HMAC-SHA256, checked against the published vectors.
    assert_eq!(archive::hex(&archive::derive("password", b"salt", 1)), "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b");
    assert_eq!(
        archive::hex(&archive::derive("password", b"salt", 4096)),
        "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a"
    );
    assert_eq!(archive::anchored(".claude/a+b (1).json"), r"^\.claude/a\+b \(1\)\.json(/|$)");
    assert_eq!(archive::normalized("././.claude/x"), ".claude/x");
    assert_eq!(Failure::NewerFormat(3).to_string(), "This backup was made by a newer Baboon (format 3). Update Baboon to restore it.");
}

#[test]
fn a_manifest_reads_and_writes_in_the_backup_format() {
    // One as stored (sorted keys, ISO dates, absent optionals left out).
    let text = r#"{"appVersion":"0.8.3","createdAt":"2026-10-19T08:30:00Z","format":1,"home":"/Users/ann","homeEntries":[".claude",".zshrc"],"machine":"Ann's Mac",
      "postgres":{"databases":[{"bytes":8192,"file":"shop.dump","name":"shop","owner":"ann"}],"hasGlobals":true,"host":"localhost","installKind":"postgresApp","port":5432,"serverMajor":15,"serverVersion":"15.4"},
      "repos":[{"branches":[{"name":"main","sha":"abc","upstreamMerge":"refs/heads/main","upstreamRemote":"origin"}],"hasPack":true,"key":"000-app","name":"app","packBytes":512,"path":"/Users/ann/Projects/app","project":"P",
        "remotes":[{"name":"origin","url":"git@github.com:o/app.git"}],"stashes":[{"message":"On main: wip","sha":"def"}],"tags":[{"name":"v1","sha":"abc"}],
        "worktrees":[{"files":[".env.local"],"hasStagedPatch":true,"hasUnstagedPatch":false,"head":"abc","isLocked":false,"isMain":true,"key":"main","path":"/Users/ann/Projects/app","skipped":[],"branch":"main"}]}],
      "secrets":{"github-token":"t"},"sections":["baboon","secrets","claude","dotfiles","repos","postgres"],"sqliteSnapshots":[],
      "toolchain":{"apps":["Cursor.app"],"brewCasks":[],"brewFormulae":["gh"],"brewTaps":[],"gitUserName":"Ann","npmGlobals":[],"tools":[{"name":"git","path":"/usr/bin/git","version":"git version 2.39"}]},
      "uncompressedBytes":123456,"userName":"ann"}"#;
    let manifest: Manifest = serde_json::from_str(text).unwrap();
    assert_eq!(
        manifest.sections,
        [Section::Baboon, Section::Secrets, Section::Claude, Section::Dotfiles, Section::Repos, Section::Postgres]
    );
    assert!(manifest.has_baboon());
    let repo = &manifest.repos[0];
    assert_eq!(
        (repo.branches[0].upstream_remote.as_deref(), repo.has_pack, repo.pack_bytes, repo.worktrees[0].is_main),
        (Some("origin"), true, 512, true)
    );
    let postgres = manifest.postgres.as_ref().unwrap();
    assert_eq!(
        (postgres.install_kind, postgres.server_major, postgres.databases[0].file.as_deref()),
        (PostgresInstallKind::PostgresApp, 15, Some("shop.dump"))
    );
    assert_eq!(manifest.toolchain.tool("git").map(|tool| tool.path.as_str()), Some("/usr/bin/git"));
    assert_eq!((manifest.toolchain.git_user_name.as_deref(), manifest.toolchain.git_user_email.as_deref()), (Some("Ann"), None));
    // Written back with the same names, the absent left out, and read again to the same value.
    let written = serde_json::to_value(&manifest).unwrap();
    assert_eq!(written["repos"][0]["worktrees"][0]["hasStagedPatch"], true);
    assert_eq!(written["postgres"]["installKind"], "postgresApp");
    assert!(written["toolchain"].get("gitUserEmail").is_none() && written["postgres"].get("user").is_none());
    assert_eq!(serde_json::from_value::<Manifest>(written).unwrap(), manifest);
    // A new one carries a date every build reads: no fractions of a second.
    let fresh = Manifest::default();
    assert_eq!((fresh.format, fresh.created_at.len(), fresh.created_at.ends_with('Z')), (1, 20, true));
    assert_eq!(
        (Section::Repos.title(), Section::Secrets.symbol(), ExistingDatabase::Beside.title()),
        ("Repositories and worktrees", "key", "Restore beside it (name_restored)")
    );
    assert_eq!(
        (bytes_short(12), bytes_short(1_500), bytes_short(340_000_000), bytes_short(-4)),
        ("12 bytes".into(), "1.5 KB".into(), "340 MB".into(), "0 bytes".into())
    );
}

// MARK: Another home, and files merged into one

#[test]
fn a_remap_moves_whole_prefixes_only() {
    let remap = PathRemap::new("/Users/ann", "/Users/bo").unwrap();
    assert_eq!(remap.path("/Users/ann/Projects/x"), "/Users/bo/Projects/x");
    assert_eq!(remap.path("/Users/ann"), "/Users/bo");
    assert_eq!(remap.path("/Users/anna/x"), "/Users/anna/x");
    assert_eq!(
        remap.text(r#"{"a":"/Users/ann/x","b":"/Users/anna/y","c":"\/Users\/ann\/z","d":"/Users/ann"}"#),
        r#"{"a":"/Users/bo/x","b":"/Users/anna/y","c":"\/Users\/bo\/z","d":"/Users/bo"}"#
    );
    assert_eq!(remap.claude_folder("-Users-ann-Projects-x"), "-Users-bo-Projects-x");
    assert_eq!(remap.claude_folder("-Users-ann"), "-Users-bo");
    assert_eq!(remap.claude_folder("-Users-anna-Projects-x"), "-Users-anna-Projects-x");
    assert_eq!(PathRemap::new("/Users/ann", "/Users/ann/"), None, "the same home moves nothing");
    assert_eq!(PathRemap::new("", "/Users/bo"), None);
    let long = PathRemap::new("/Users/ann", &format!("/Users/{}", "b".repeat(240))).unwrap();
    assert_eq!(long.claude_folder("-Users-ann-Projects-x"), "-Users-ann-Projects-x", "a name too long to make keeps the old one");
    assert_eq!(files::destination(".claude/projects/-Users-ann-p/1.jsonl", Some(&remap)), ".claude/projects/-Users-bo-p/1.jsonl");
    assert_eq!(
        files::destination(".config/claude/projects/-Users-ann-p/1.jsonl", Some(&remap)),
        ".config/claude/projects/-Users-bo-p/1.jsonl"
    );
    assert_eq!(files::destination(".factory/sessions/-Users-ann-p/1.jsonl", Some(&remap)), ".factory/sessions/-Users-bo-p/1.jsonl");
    assert_eq!(files::destination(".claude/memory/-Users-ann-p", Some(&remap)), ".claude/memory/-Users-ann-p");
    assert_eq!(files::destination(".claude/projects/-Users-ann-p/1.jsonl", None), ".claude/projects/-Users-ann-p/1.jsonl");
}

#[test]
fn a_merge_places_the_missing_keeps_the_newer_here_and_replaces_the_older() {
    let root = Root::new("merge");
    let (staged, home) = (root.at("staged"), root.at("home"));
    let (old, new) = (1_700_000_000, 1_800_000_000);
    write("backup", &staged.join(".claude/a.txt"));
    write_dated("backup-old", &staged.join(".claude/b.txt"), old);
    write_dated("here-new", &home.join(".claude/b.txt"), new);
    write_dated("backup-new", &staged.join(".claude/c.txt"), new);
    write_dated("here-old", &home.join(".claude/c.txt"), old);
    let stats = files::merge(&strings(&[".claude", ".missing"]), &staged, &home, None, false, &Cancel::new());
    assert_eq!(read(&home.join(".claude/a.txt")).as_deref(), Some("backup"));
    assert_eq!(read(&home.join(".claude/b.txt")).as_deref(), Some("here-new"));
    assert_eq!(read(&home.join(".claude/c.txt")).as_deref(), Some("backup-new"));
    assert_eq!((stats.placed, stats.kept, stats.replaced, stats.failed.len()), (1, 1, 1, 0));
    assert_eq!(stats.summary(), "1 placed, 1 replaced with newer, 1 newer here, kept");

    // Configuration that differs keeps this Mac's copy beside the restored one; the same is kept.
    write("restored", &staged.join(".zshrc"));
    write("mine", &home.join(".zshrc"));
    write("same", &staged.join(".gitconfig"));
    write("same", &home.join(".gitconfig"));
    let stats = files::merge(&strings(&[".zshrc", ".gitconfig"]), &staged, &home, None, true, &Cancel::new());
    assert_eq!(read(&home.join(".zshrc")).as_deref(), Some("restored"));
    assert_eq!(read(&home.join(".zshrc.before-baboon-restore")).as_deref(), Some("mine"));
    assert!(!home.join(".gitconfig.before-baboon-restore").exists());
    assert_eq!((stats.replaced, stats.kept), (1, 1));

    // Stopped: nothing more is placed.
    write("late", &staged.join(".codex/x.txt"));
    let stopped = Cancel::new();
    stopped.set();
    assert_eq!(files::merge(&strings(&[".codex"]), &staged, &home, None, false, &stopped), files::Stats::default());
    assert!(!home.join(".codex/x.txt").exists());
}

#[test]
fn under_another_home_claude_folders_codex_rollouts_and_settings_move() {
    let root = Root::new("moved");
    let (staged, home) = (root.at("staged"), root.at("home"));
    let remap = PathRemap::new("/Users/ann", "/Users/bo").unwrap();
    write("{}\n", &staged.join(".claude/projects/-Users-ann-p/1.jsonl"));
    write(r#"{"projects":{"/Users/ann/p":{"allowedTools":[]}}}"#, &staged.join(".claude.json"));
    let meta = r#"{"type":"session_meta","payload":{"cwd":"/Users/ann/p"}}"#;
    let reply = r#"{"type":"message","text":"/Users/ann/p stays in a reply"}"#;
    write_dated(&format!("{meta}\n{reply}\n"), &staged.join(".codex/sessions/2026/10/01/rollout-x.jsonl"), 1_700_000_000);
    write(&format!("{meta}\n"), &staged.join(".codex/sessions/2026/10/01/notes.jsonl"));
    write("no newline at all /Users/ann/p", &staged.join(".codex/archived_sessions/rollout-y.jsonl"));
    files::merge(&strings(&[".claude", ".claude.json", ".codex"]), &staged, &home, Some(&remap), false, &Cancel::new());
    assert!(home.join(".claude/projects/-Users-bo-p/1.jsonl").exists());
    assert_eq!(read(&home.join(".claude.json")).as_deref(), Some(r#"{"projects":{"/Users/bo/p":{"allowedTools":[]}}}"#));
    let rollout = home.join(".codex/sessions/2026/10/01/rollout-x.jsonl");
    let text = read(&rollout).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines, [r#"{"type":"session_meta","payload":{"cwd":"/Users/bo/p"}}"#, reply], "only the first line moves");
    assert!(text.ends_with('\n'));
    assert_eq!(crate::time::seconds_of(rollout.metadata().unwrap().modified().unwrap()), 1_700_000_000.0, "and the file keeps its date");
    assert!(!rollout.with_file_name(".rollout-x.jsonl.baboon-restore").exists());
    assert_eq!(
        read(&home.join(".codex/sessions/2026/10/01/notes.jsonl")).as_deref(),
        Some(format!("{meta}\n").as_str()),
        "not a rollout: as it was"
    );
    assert_eq!(read(&home.join(".codex/archived_sessions/rollout-y.jsonl")).as_deref(), Some("no newline at all /Users/ann/p"));
}

#[test]
fn secrets_and_snapshots_are_left_out_of_the_walk() {
    let none = HashSet::new();
    let snapshot = HashSet::from([".codex/state_5.sqlite".to_string()]);
    let part = homes::part(Section::Codex).unwrap();
    assert!(homes::excludes(".codex/auth.json", part, false, &none));
    assert!(!homes::excludes(".codex/auth.json", part, true, &none));
    assert!(homes::excludes(".codex/packages/x", part, true, &none));
    assert!(!homes::excludes(".codex/packages-of-mine", part, true, &none));
    assert!(homes::excludes(".codex/state_5.sqlite", part, true, &snapshot));
    assert!(homes::excludes(".codex/state_5.sqlite-wal", part, true, &snapshot));
    assert!(!homes::excludes(".codex/sessions/a.jsonl", part, true, &snapshot));
    assert_eq!(homes::section_of(".config/gh/hosts.yml"), Some(Section::Dotfiles));
    assert_eq!(homes::section_of(".config/claude/projects/x"), Some(Section::Claude));
    assert_eq!(homes::section_of(".claude.json"), Some(Section::Claude));
    assert_eq!(homes::section_of(".config/other"), None);

    // Measured: what is there, less what is skipped; without sign-ins, less the logins.
    let root = Root::new("measure");
    let home = root.at("home");
    write("12345", &home.join(".codex/sessions/a.jsonl"));
    write("login", &home.join(".codex/auth.json"));
    write(&"x".repeat(4096), &home.join(".codex/packages/big.bin"));
    write("not a database", &home.join(".codex/fake.sqlite"));
    sqlite(&home.join(".codex/state.sqlite"), "create table t(x);");
    let measured = homes::measure(part, &home, false);
    assert_eq!((measured.present.clone(), measured.sqlite.clone()), (strings(&[".codex"]), strings(&[".codex/state.sqlite"])));
    assert_eq!(measured.files, 3, "the session, the database and the file that only looks like one");
    assert_eq!(homes::measure(part, &home, true).files, 4, "and the login with sign-ins");
    assert_eq!(homes::measure(homes::part(Section::Crush).unwrap(), &home, true), homes::Measure::default());
    write("[user]\n", &home.join(".gitconfig"));
    write("key", &home.join(".ssh/id_ed25519"));
    assert_eq!(homes::present_dotfiles(&home, true), [".gitconfig", ".ssh"]);
    assert_eq!(homes::present_dotfiles(&home, false), [".gitconfig"]);
    assert_eq!(homes::directory_size(&home.join(".codex/sessions")), 5);
}

#[test]
fn a_sqlite_snapshot_is_consistent_and_placing_it_drops_the_old_log() {
    let root = Root::new("sqlite");
    let (staged, home) = (root.at("staged"), root.at("home"));
    let database = home.join(".codex/state.sqlite");
    std::fs::create_dir_all(database.parent().unwrap()).unwrap();
    sqlite(&database, "pragma journal_mode=wal; create table t(x); insert into t values (42);");
    assert!(homes::is_sqlite(&database));
    assert!(!homes::is_sqlite(&root.at("nothing")));
    let copy = staged.join(".codex/state.sqlite");
    homes::snapshot_sqlite(&database, &copy).unwrap();
    assert!(homes::snapshot_sqlite(&root.at("nothing.sqlite"), &root.at("copy.sqlite")).is_err());
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
    std::fs::OpenOptions::new().write(true).open(&copy).unwrap().set_modified(later).unwrap();
    write("stale", &home.join(".codex/state.sqlite-wal"));
    assert!(files::place_sqlite(&copy, ".codex/state.sqlite", &home, None));
    assert!(!home.join(".codex/state.sqlite-wal").exists());
    assert_eq!(sqlite(&database, "select x from t"), "42");
    // One this Mac has newer stays.
    write("older", &copy);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&copy)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000))
        .unwrap();
    assert!(!files::place_sqlite(&copy, ".codex/state.sqlite", &home, None));
    assert_eq!(sqlite(&database, "select x from t"), "42");
}

// MARK: A repository as a recipe

/// A repository with a remote, a tag, a branch never pushed in a worktree holding work of each
/// kind, and a stash; under `ann`.
fn repository(root: &Root) -> (String, String) {
    let origin = root.text("origin.git");
    let repo = root.text("ann/Projects/app");
    let worktree = root.text("ann/Projects/app.worktrees/app.feature");
    std::fs::create_dir_all(&origin).unwrap();
    git(&["init", "-q", "--bare", "-b", "main"], &origin);
    std::fs::create_dir_all(&repo).unwrap();
    git(&["init", "-q", "-b", "main"], &repo);
    write("hello\n", Path::new(&format!("{repo}/README.md")));
    write(".env*\n", Path::new(&format!("{repo}/.gitignore")));
    git(&["add", "."], &repo);
    git(&["commit", "-q", "-m", "first"], &repo);
    git(&["remote", "add", "origin", &origin], &repo);
    git(&["push", "-q", "-u", "origin", "main"], &repo);
    git(&["tag", "v1"], &repo);
    // A branch with a commit that was never pushed, checked out in a worktree.
    git(&["worktree", "add", "-q", "-b", "feature", &worktree], &repo);
    write("local only\n", Path::new(&format!("{worktree}/feature.txt")));
    git(&["add", "."], &worktree);
    git(&["commit", "-q", "-m", "not pushed"], &worktree);
    // Uncommitted work of each kind.
    write("hello\nstaged line\n", Path::new(&format!("{worktree}/README.md")));
    git(&["add", "README.md"], &worktree);
    write("local only\nunstaged line\n", Path::new(&format!("{worktree}/feature.txt")));
    write("scratch\n", Path::new(&format!("{worktree}/notes/todo.md")));
    write("SECRET=1\n", Path::new(&format!("{worktree}/.env.local")));
    // A stash in the main checkout.
    write("hello\nstashed\n", Path::new(&format!("{repo}/README.md")));
    git(&["stash", "push", "-q", "-m", "wip on main"], &repo);
    (repo, worktree)
}

#[test]
fn a_recipe_rebuilds_the_repository_and_its_work_under_another_home() {
    let root = Root::new("recipe");
    let (repo, _) = repository(&root);
    let before = git(&["for-each-ref"], &repo);
    let folder = root.at("backup/000-app");
    let recipe = recipes::take("app", Some("P"), &repo, "000-app", &folder, &mut |_| {}).unwrap();
    assert_eq!(git(&["for-each-ref"], &repo), before, "taking a recipe writes no ref");
    let mut branches: Vec<&str> = recipe.branches.iter().map(|branch| branch.name.as_str()).collect();
    branches.sort();
    assert_eq!(branches, ["feature", "main"]);
    let main = recipe.branches.iter().find(|branch| branch.name == "main").unwrap();
    assert_eq!((main.upstream_remote.as_deref(), main.upstream_merge.as_deref()), (Some("origin"), Some("refs/heads/main")));
    assert_eq!(recipe.remotes, [Remote { name: "origin".into(), url: root.text("origin.git") }]);
    assert_eq!(recipe.tags.iter().map(|tag| tag.name.as_str()).collect::<Vec<_>>(), ["v1"]);
    assert_eq!(recipe.stashes.iter().map(|stash| stash.message.as_str()).collect::<Vec<_>>(), ["On main: wip on main"]);
    assert!(recipe.has_pack && recipe.pack_bytes > 32, "the unpushed commit and the stash are only here");
    let worktree = recipe.worktrees.iter().find(|worktree| !worktree.is_main).unwrap();
    assert!(worktree.has_staged_patch && worktree.has_unstaged_patch);
    assert_eq!(worktree.files, [".env.local", "notes/todo.md"]);
    assert_eq!((worktree.branch.as_deref(), worktree.key.as_str()), (Some("feature"), "wt1"));
    assert_eq!(recipe.worktrees.iter().find(|worktree| worktree.is_main).map(|main| main.key.as_str()), Some("main"));
    assert!(recipes::take("gone", None, &root.text("nowhere"), "001-gone", &root.at("backup/001-gone"), &mut |_| {}).is_err());

    // The repository is gone from this "Mac"; it comes back under another home.
    let remap = PathRemap::new(&root.text("ann"), &root.text("bo"));
    let mut said = Vec::new();
    let outcome = recipes::restore(&recipe, &folder, remap.as_ref(), &mut |line| said.push(line.to_string()));
    assert_eq!(outcome.problems, Vec::<String>::new(), "{said:?}");
    assert_eq!(said, outcome.lines);
    assert!(
        outcome.lines[0].starts_with("Created ") && outcome.lines.iter().any(|line| line == "Worktree app.feature on feature"),
        "{said:?}"
    );
    assert!(
        outcome.lines.iter().any(|line| line == "  uncommitted work: 2 patch(es), 2 untracked file(s)")
            && outcome.lines.last().map(String::as_str) == Some("1 stash(es)"),
        "{said:?}"
    );
    let (new_repo, new_worktree) = (root.text("bo/Projects/app"), root.text("bo/Projects/app.worktrees/app.feature"));
    assert_eq!(git(&["log", "--format=%s", "feature"], &new_repo).lines().next(), Some("not pushed"));
    assert_eq!(git(&["rev-parse", "--abbrev-ref", "HEAD"], &new_worktree), "feature");
    assert_eq!(git(&["rev-parse", "--abbrev-ref", "HEAD"], &new_repo), "main");
    assert_eq!(git(&["diff", "--cached", "--name-only"], &new_worktree), "README.md");
    assert_eq!(git(&["diff", "--name-only"], &new_worktree), "feature.txt");
    assert_eq!(read(Path::new(&format!("{new_worktree}/notes/todo.md"))).as_deref(), Some("scratch\n"));
    assert_eq!(read(Path::new(&format!("{new_worktree}/.env.local"))).as_deref(), Some("SECRET=1\n"));
    assert_eq!(git(&["stash", "list", "--format=%gs"], &new_repo), "On main: wip on main");
    assert_eq!(git(&["tag"], &new_repo), "v1");
    assert_eq!(git(&["rev-parse", "--abbrev-ref", "main@{upstream}"], &new_repo), "origin/main");

    // Restoring again changes nothing that is there.
    let again = recipes::restore(&recipe, &folder, remap.as_ref(), &mut |_| {});
    assert_eq!(again.problems, Vec::<String>::new());
    assert!(
        again.lines[0].contains("is already at") && again.lines.iter().any(|line| line == "app.feature is already there; left as it is"),
        "{:?}",
        again.lines
    );
    assert_eq!(git(&["stash", "list"], &new_repo).lines().count(), 1);
}

// MARK: Postgres

/// Dump and restore against a Postgres server of its own: `initdb` into a temporary folder,
/// started on a spare port, stopped and removed afterwards. Skipped where no Postgres tools are
/// installed. The user's own server is never touched.
#[test]
fn postgres_dumps_and_restores_beside_an_existing_database() {
    use super::postgres::{self, Problem, Tools};
    let kind = PostgresInstallKind::Homebrew;
    let found = [
        Tools { path: "/a".into(), major: 14, kind },
        Tools { path: "/b".into(), major: 17, kind },
        Tools { path: "/c".into(), major: 15, kind },
    ];
    assert_eq!(postgres::lowest_at_least(&found, 15).map(|tools| tools.path), Some("/c".into()), "the lowest that is not older");
    assert_eq!(postgres::lowest_at_least(&found, 18), None);
    assert_eq!(postgres::major_in("/Applications/Postgres.app/Contents/Versions/15/bin/pg_dump"), Some(15));
    assert_eq!(postgres::major_in("/opt/homebrew/Cellar/postgresql@16/16.4/bin/pg_dump"), Some(16));
    assert_eq!(postgres::major_in("/opt/homebrew/Cellar/libpq/17.2/bin/pg_dump"), Some(17));
    assert_eq!(postgres::major_in("/usr/local/bin/pg_dump"), None);
    assert_eq!(
        Problem::ToolsTooOld { server: 16, newest: 14 }.message(),
        "The server is PostgreSQL 16, and the newest pg_dump here is 14."
    );
    assert_eq!(Problem::NotRunning("refused\nmore".into()).message(), "No Postgres server answered at localhost:5432. refused");

    let Some(tools) = postgres::tool_directories()
        .into_iter()
        // The client's package has an initdb as well, and no server for it to start.
        .filter(|tools| ["initdb", "postgres"].iter().all(|name| crate::shell::is_executable(Path::new(&format!("{}/{name}", tools.path)))))
        .max_by_key(|tools| tools.major)
    else {
        eprintln!("skipped: no Postgres server on this Mac");
        return;
    };
    // A short path: the server's socket lives here, and a socket's path is at most 104 bytes.
    let folder = PathBuf::from(format!("/tmp/bbn-pg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let (data, port) = (folder.join("data").to_string_lossy().into_owned(), 54331u16);
    let tool = |name: &str, arguments: &[&str]| {
        crate::shell::run(&format!("{}/{name}", tools.path), arguments, None, std::time::Duration::from_secs(120)).unwrap()
    };
    struct Stop(String, String, PathBuf);
    impl Drop for Stop {
        fn drop(&mut self) {
            let _ = crate::shell::run(
                &format!("{}/pg_ctl", self.0),
                &["-D", &self.1, "-m", "immediate", "stop"],
                None,
                std::time::Duration::from_secs(60),
            );
            let _ = std::fs::remove_dir_all(&self.2);
        }
    }
    let _stop = Stop(tools.path.clone(), data.clone(), folder.clone());
    let user = std::env::var("USER").unwrap_or_else(|_| "postgres".into());
    let made = tool("initdb", &["-D", &data, "-A", "trust", "-U", &user]);
    assert!(made.ok(), "{}", made.output());
    let options = format!("-p {port} -k {} -c listen_addresses=localhost", folder.display());
    let started = tool("pg_ctl", &["-D", &data, "-o", &options, "-w", "start", "-l", &folder.join("log").to_string_lossy()]);
    assert!(started.ok(), "{}", started.output());
    let port_text = port.to_string();
    let sql = |database: &str, query: &str| {
        tool("psql", &["-h", "localhost", "-p", &port_text, "-d", database, "-X", "-A", "-t", "-c", query]).stdout.trim().to_string()
    };
    tool("createdb", &["-h", "localhost", "-p", &port_text, "shop"]);
    sql("shop", "create table orders(id int); insert into orders values (1),(2),(3);");

    let server = postgres::discover("localhost", port).expect("the server answers");
    assert_eq!(server.major, tools.major);
    assert!(server
        .databases
        .iter()
        .any(|database| database.name == "shop" && database.owner.as_deref() == Some(user.as_str()) && database.bytes > 0));
    assert!(!server.databases.iter().any(|database| database.name.starts_with("template")));
    assert!(matches!(postgres::discover("localhost", 54332), Err(Problem::NotRunning(_))));
    let (dump, globals) = (folder.join("shop.dump"), folder.join("globals.sql"));
    postgres::dump_globals(&server, &globals).unwrap();
    postgres::dump("shop", &server, &dump).unwrap();
    assert!(postgres::dump("no_such_database", &server, &folder.join("none.dump")).is_err());

    assert_eq!(postgres::restore_globals(&globals, &server), None, "existing roles are not errors");
    assert!(postgres::exists("shop", &server) && !postgres::exists("shop_restored", &server));
    postgres::restore(&dump, "shop_restored", Some(&user), false, &server).unwrap();
    assert_eq!(sql("shop_restored", "select count(*) from orders"), "3");
    sql("shop", "delete from orders");
    postgres::restore(&dump, "shop", None, true, &server).unwrap();
    assert_eq!(sql("shop", "select count(*) from orders"), "3");
    assert!(
        postgres::restore(&dump, "shop", Some("nobody_here"), false, &server).is_err(),
        "never over a database that is there unless asked to replace it"
    );
}

// MARK: What a Mac lacks

#[test]
fn setup_says_what_is_missing_and_the_command_that_brings_it() {
    use super::setup::{self, Fix, Status};
    let set = |items: &[&str]| items.iter().map(|item| item.to_string()).collect::<HashSet<String>>();
    let chain = Toolchain {
        brew_taps: strings(&["charmbracelet/tap", "homebrew/core"]),
        brew_formulae: strings(&["gh", "charmbracelet/tap/crush", "jq"]),
        brew_casks: strings(&["cursor", "ghostty"]),
        npm_globals: strings(&["@openai/codex", "typescript"]),
        ..Default::default()
    };
    // `leaves` names a tapped formula in full; `list` names it short.
    let all = setup::brew_packages(&chain, &set(&["gh", "crush", "jq"]), &set(&["cursor", "ghostty"]), &set(&[]));
    assert_eq!((all.status, all.detail.as_str(), all.fix), (Status::Ok, "All 5 installed", None));
    let some = setup::brew_packages(&chain, &set(&["gh"]), &set(&["cursor"]), &set(&["homebrew/core"]));
    assert_eq!((some.status, some.detail.as_str()), (Status::Missing, "3 missing: charmbracelet/tap/crush, jq, ghostty"));
    assert_eq!(
        some.fix,
        Some(Fix::Terminal {
            title: "Install 3".into(),
            command: "brew tap charmbracelet/tap ; brew install charmbracelet/tap/crush jq ; brew install --cask ghostty".into()
        })
    );
    assert_eq!(setup::npm_packages(&chain, &set(&["typescript", "@openai/codex", "npm"]), true, true).status, Status::Ok);
    let npm = setup::npm_packages(&chain, &set(&["typescript"]), false, true);
    assert_eq!(
        npm.fix,
        Some(Fix::Terminal { title: "Install Node and them".into(), command: "brew install node && npm install -g @openai/codex".into() })
    );
    assert_eq!(setup::npm_packages(&chain, &set(&[]), true, false).fix.map(|fix| fix.title().to_string()), Some("Install 2".into()));

    // An agent's CLI: by its own installer, by npm, or with the Homebrew packages.
    let tool = |name: &str, path: &str| Tool { name: name.into(), path: path.into(), version: "1.0".into() };
    let claude = setup::agent_tool(&tool("claude", "/Users/ann/.local/bin/claude"), None, true);
    assert_eq!(
        (claude.id.as_str(), claude.status, claude.detail.as_str()),
        ("tool.claude", Status::Missing, "Was at /Users/ann/.local/bin/claude (1.0)")
    );
    assert_eq!(claude.fix, Some(Fix::Terminal { title: "Install".into(), command: setup::CLAUDE_INSTALL.into() }));
    assert_eq!(
        setup::agent_tool(&tool("codex", "/Users/ann/.npm-global/bin/codex"), None, true).fix,
        Some(Fix::Terminal { title: "Install".into(), command: "npm install -g @openai/codex".into() })
    );
    assert_eq!(setup::agent_tool(&tool("codex", "/Users/ann/.npm-global/bin/codex"), None, false).fix, None);
    assert_eq!(setup::agent_tool(&tool("crush", "/opt/homebrew/bin/crush"), None, true).fix, None, "the Homebrew packages bring it");
    let here = setup::agent_tool(&tool("droid", "/x/droid"), Some("/usr/local/bin/droid"), true);
    assert_eq!((here.status, here.detail.as_str(), here.fix), (Status::Ok, "At /usr/local/bin/droid", None));

    // Room: what is chosen, the packs, and a gigabyte to work in.
    let manifest = Manifest {
        uncompressed_bytes: 3_000_000_000,
        repos: vec![RepoRecipe { pack_bytes: 500_000_000, ..Default::default() }],
        ..Default::default()
    };
    let chosen = HashSet::from([Section::Claude, Section::Repos]);
    let enough = setup::disk(10_000_000_000, &manifest, &chosen);
    assert_eq!(
        (enough.status, enough.detail.as_str(), enough.blocks.len()),
        (Status::Ok, "10 GB free; about 4.6 GB needed, more for the repositories' history", 0)
    );
    let short = setup::disk(2_000_000_000, &manifest, &chosen);
    assert_eq!((short.status, short.blocks), (Status::Missing, chosen.clone()));
    assert!(setup::free_space(&std::env::temp_dir()).is_some_and(|free| free > 0));

    // Postgres: running and new enough, too old, or not answering.
    let record = PostgresRecord {
        host: "localhost".into(),
        port: 5432,
        user: None,
        server_version: "15.4".into(),
        server_major: 15,
        install_kind: PostgresInstallKind::Homebrew,
        has_globals: true,
        databases: vec![],
    };
    let server = |major: i64| postgres::Server {
        host: "localhost".into(),
        port: 5432,
        user: None,
        version: format!("{major}.1"),
        major,
        install_kind: PostgresInstallKind::Homebrew,
        bin_directory: "/bin".into(),
        databases: vec![],
    };
    let running = setup::postgres_check(&record, &Ok(server(16)), false, false, true);
    assert_eq!(
        (running.status, running.title.as_str(), running.detail.as_str()),
        (Status::Ok, "PostgreSQL 16", "Running at localhost:5432")
    );
    let old = setup::postgres_check(&record, &Ok(server(14)), false, false, true);
    assert_eq!((old.status, old.detail.as_str()), (Status::Missing, "This Mac runs 14; the dumps are from 15"));
    assert_eq!(
        old.fix,
        Some(Fix::Terminal {
            title: "Install PostgreSQL 15".into(),
            command: "brew install postgresql@15 && brew services start postgresql@15".into()
        })
    );
    assert_eq!(old.blocks, HashSet::from([Section::Postgres]));
    let down = Err(postgres::Problem::NoTools);
    assert_eq!(setup::postgres_check(&record, &down, true, true, true).fix, Some(Fix::StartPostgres(PostgresInstallKind::PostgresApp, 15)));
    assert_eq!(setup::postgres_check(&record, &down, false, true, true).fix, Some(Fix::StartPostgres(PostgresInstallKind::Homebrew, 15)));
    assert_eq!(setup::postgres_check(&record, &down, false, false, false).fix, None, "nothing to install it with");
    let app = PostgresRecord { install_kind: PostgresInstallKind::PostgresApp, ..record.clone() };
    assert_eq!(
        setup::postgres_check(&app, &down, false, false, true).fix.map(|fix| fix.title().to_string()),
        Some("Install Postgres.app".into())
    );

    assert_eq!(setup::host_of("https://github.com/o/r.git"), "github.com");
    assert_eq!(setup::host_of("ssh://git@gitlab.example.com:2222/o/r.git"), "gitlab.example.com");
    assert_eq!(setup::host_of("git@github.com:o/r.git"), "github.com");
    assert_eq!(setup::host_of("/Users/ann/origin.git"), "/Users/ann/origin.git");
    assert_eq!(setup::known_cask("Cursor.app"), Some("cursor"));
    assert_eq!(setup::known_cask("Unknown.app"), None);

    // A fix is a command file Terminal opens; nothing is run here.
    let root = Root::new("setup");
    let file = setup::write_terminal_command("brew install gh", "Install \"gh\"/now", &root.at("Setup")).unwrap();
    assert_eq!(file.file_name().unwrap().to_string_lossy(), "Install \"gh\"-now.command");
    let script = read(&file).unwrap();
    assert!(script.starts_with("#!/bin/zsh -l\necho \"Baboon setup: Install 'gh'/now\"\necho\nbrew install gh\nstatus=$?\n"), "{script}");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o755);

    // The Git identity is read from the home it is asked about, never this user's.
    write("[user]\n\tname = Ann Example\n", &root.at("home/.gitconfig"));
    assert_eq!(setup::git_identity("user.name", &root.at("home")).as_deref(), Some("Ann Example"));
    assert_eq!(setup::git_identity("user.email", &root.at("home")), None);
}

// MARK: The whole round trip

/// A "Mac" with agent sessions, a database, a configuration file, Baboon's data and a project
/// with a repository and a worktree, backed up encrypted, then restored on a second "Mac"
/// under another home.
#[test]
fn one_mac_is_backed_up_and_restored_on_another_under_another_home() {
    let root = Root::new("e2e");
    let (ann, bo) = (root.at("ann"), root.at("bo"));
    let (ann_data, bo_data) = (root.at("ann-data"), root.at("bo-data"));
    let projects = ann.join("Projects");
    let repo = root.text("ann/Projects/app");
    let origin = root.text("origin.git");

    // The agents' folders.
    let folder = crate::sessions::claude_project_folder(&repo);
    write(&format!("{{\"cwd\":\"{repo}\"}}\n"), &ann.join(format!(".claude/projects/{folder}/s1.jsonl")));
    write("cache", &ann.join(".claude/cache/x"));
    write("login", &ann.join(".claude/.credentials.json"));
    write(&format!("{{\"projects\":{{\"{repo}\":{{}}}}}}"), &ann.join(".claude.json"));
    write(
        &format!("{{\"type\":\"session_meta\",\"payload\":{{\"cwd\":\"{repo}\"}}}}\n{{\"type\":\"x\"}}\n"),
        &ann.join(".codex/sessions/2026/10/01/rollout-1.jsonl"),
    );
    write(&"x".repeat(4096), &ann.join(".codex/packages/big.bin"));
    sqlite(&ann.join(".codex/state.sqlite"), "pragma journal_mode=wal; create table t(x); insert into t values ('kept');");
    write("export EDITOR=vim\n", &ann.join(".zshrc"));
    write("[user]\n\tname = Ann Example\n\temail = ann@example.com\n", &ann.join(".gitconfig"));
    // Baboon's data folder.
    write("{\"id\":\"m1\"}\n", &ann_data.join("Stash/stash.jsonl"));
    write("{}", &ann_data.join("session-ties.json"));
    write("old", &ann_data.join("Before Restore 2026-01-01/state.json"));
    // A repository with a worktree holding a commit never pushed and an untracked file.
    std::fs::create_dir_all(&origin).unwrap();
    git(&["init", "-q", "--bare", "-b", "main"], &origin);
    std::fs::create_dir_all(&repo).unwrap();
    git(&["init", "-q", "-b", "main"], &repo);
    write("hi\n", Path::new(&format!("{repo}/README.md")));
    git(&["add", "."], &repo);
    git(&["commit", "-q", "-m", "one"], &repo);
    git(&["remote", "add", "origin", &origin], &repo);
    git(&["push", "-q", "-u", "origin", "main"], &repo);
    let worktree = root.text("ann/Projects/app.worktrees/app.feature");
    git(&["worktree", "add", "-q", "-b", "feature", &worktree], &repo);
    write("wip\n", Path::new(&format!("{worktree}/wip.txt")));
    git(&["add", "."], &worktree);
    git(&["commit", "-q", "-m", "local"], &worktree);
    write("draft\n", Path::new(&format!("{worktree}/draft.md")));

    let places = Places { home: ann.clone(), data: ann_data.clone() };
    let mut engine = Engine::open(&ann_data).unwrap();
    engine.state.projects.push(crate::models::Project::new("P", &projects.to_string_lossy()));
    let machine =
        Machine { capture: Box::new(|apps| setup::capture_identity(apps, &ann)), postgres: Box::new(|_| Err(postgres::Problem::NoTools)) };
    let keychain = MemorySecrets::with(&[(crate::secrets::GITHUB_ACCOUNT, "ghp_example")]);

    let catalog = engine.backup_catalog(&places, &machine);
    assert!(catalog
        .home(Section::Claude)
        .is_some_and(|home| home.files == 3 && home.detail == "Transcripts of 1 folders, memory, settings, skills and plugins"));
    assert!(catalog.home(Section::Codex).is_some() && catalog.home(Section::Crush).is_none());
    assert_eq!(catalog.dotfiles, [".gitconfig", ".zshrc"]);
    assert_eq!(catalog.repos, [RepoCandidate { name: "app".into(), project: Some("P".into()), path: repo.clone(), worktrees: 2 }]);
    assert_eq!(
        (catalog.postgres.clone(), catalog.postgres_problem.as_deref()),
        (None, Some("No Postgres tools (psql, pg_dump) were found on this Mac."))
    );
    assert!(catalog.baboon_bytes > 0);

    let file = root.at("b.baboonbackup");
    let all = [Section::Baboon, Section::Secrets, Section::Claude, Section::Codex, Section::Dotfiles, Section::Repos];
    let choice = BackupChoice {
        sections: HashSet::from(all),
        repos: HashSet::from([repo.clone()]),
        databases: HashSet::new(),
        passphrase: "correct horse".into(),
        destination: file.clone(),
    };
    let mut changes = 0;
    let backup = engine.run_backup(&choice, &catalog, &places, &keychain, &machine, &Cancel::new(), Some(&mut |_| changes += 1));
    assert!(!backup.has_failures(), "{}", backup.transcript());
    assert_eq!(
        backup.steps.iter().map(|step| step.title.as_str()).collect::<Vec<_>>(),
        [
            "Tools on this Mac",
            "Baboon — pods, tabs, settings and chats",
            "Agent sessions and configuration",
            "Repositories and worktrees",
            "Writing b.baboonbackup"
        ]
    );
    assert_eq!(backup.finish, Some(Finish::ShowInFinder(file.clone())));
    assert_eq!((backup.title.as_str(), backup.done_title.as_str()), ("Backing up", "Backup written"));
    assert!(changes > 10, "the sheet is told of every change");
    assert!(
        backup.steps[1].log.contains(&"Tokens: github-token".to_string()) && backup.steps[1].log[0] == "1 project(s), 0 pod(s), 2 file(s)",
        "{}",
        backup.transcript()
    );
    assert!(
        backup.steps[2].log.iter().any(|line| line.starts_with("Codex: ") && line.ends_with("1 database(s) snapshotted")),
        "{}",
        backup.transcript()
    );
    assert!(backup.steps[4].log.contains(&"Checked: the file opens and lists 6 part(s)".to_string()));
    let leftovers: Vec<_> = std::fs::read_dir(&root.0)
        .unwrap()
        .flatten()
        .filter(|item| item.file_name().to_string_lossy().starts_with(".baboon-backup-"))
        .collect();
    assert!(leftovers.is_empty(), "the staging folder is gone");

    // The other Mac.
    let there = Places { home: bo.clone(), data: bo_data.clone() };
    assert_eq!(run::read_backup(&file, "wrong horse"), Err(Failure::WrongPassphrase));
    let manifest = run::read_backup(&file, "correct horse").unwrap();
    assert_eq!(manifest.home, ann.to_string_lossy());
    assert_eq!(manifest.sections.iter().copied().collect::<HashSet<_>>(), HashSet::from(all));
    assert_eq!(
        (manifest.toolchain.git_user_name.as_deref(), manifest.sqlite_snapshots.as_slice()),
        (Some("Ann Example"), [".codex/state.sqlite".to_string()].as_slice())
    );
    assert_eq!(manifest.home_entries, [".claude", ".claude.json", ".codex", ".gitconfig", ".zshrc"]);
    assert_eq!(manifest.secrets.as_ref().and_then(|secrets| secrets.get("github-token")).map(String::as_str), Some("ghp_example"));

    // Everything but the sign-ins first: the logins inside the folders stay in the file.
    let new_keychain = MemorySecrets::default();
    let mut sections: HashSet<Section> = manifest.sections.iter().copied().collect();
    sections.remove(&Section::Secrets);
    let restore_choice = RestoreChoice {
        sections,
        repos: HashSet::from([repo.clone()]),
        databases: HashSet::new(),
        existing_database: ExistingDatabase::Skip,
    };
    let restore =
        run::run_restore(&file, "correct horse", &manifest, &restore_choice, &there, &new_keychain, &Machine::bare(), &Cancel::new(), None);
    assert!(!restore.has_failures(), "{}", restore.transcript());
    assert_eq!(
        restore.steps.iter().map(|step| step.title.as_str()).collect::<Vec<_>>(),
        [
            "Unpacking",
            "Shell and Git configuration",
            "Agent sessions and settings",
            "Repositories and worktrees",
            "Baboon — pods, tabs, settings and chats"
        ]
    );
    assert_eq!((restore.finish.clone(), restore.subject.as_str()), (Some(Finish::Relaunch), "b.baboonbackup"));
    assert!(restore.steps[0].log[0].starts_with("Made under ") && restore.steps[0].log[0].ends_with("with paths moved"));
    assert_eq!(new_keychain.get(crate::secrets::GITHUB_ACCOUNT), None);

    let new_repo = root.text("bo/Projects/app");
    assert!(bo.join(format!(".claude/projects/{}/s1.jsonl", crate::sessions::claude_project_folder(&new_repo))).exists());
    assert!(!bo.join(".claude/cache").exists());
    assert!(!bo.join(".claude/.credentials.json").exists(), "without sign-ins a login is not restored");
    assert_eq!(read(&bo.join(".claude.json")), Some(format!("{{\"projects\":{{\"{new_repo}\":{{}}}}}}")));
    let rollout = read(&bo.join(".codex/sessions/2026/10/01/rollout-1.jsonl")).unwrap();
    assert!(rollout.starts_with(&format!("{{\"type\":\"session_meta\",\"payload\":{{\"cwd\":\"{new_repo}\"}}}}")), "{rollout}");
    assert!(!bo.join(".codex/packages").exists());
    assert_eq!(sqlite(&bo.join(".codex/state.sqlite"), "select x from t"), "kept");
    assert_eq!(read(&bo.join(".zshrc")).as_deref(), Some("export EDITOR=vim\n"));
    assert_eq!(setup::git_identity("user.email", &bo).as_deref(), Some("ann@example.com"));

    let pending = bo_data.join(crate::persistence::PENDING_RESTORE_NAME);
    let restored: crate::models::PersistedState = serde_json::from_str(&read(&pending.join("state.json")).unwrap()).unwrap();
    assert_eq!(restored.projects.iter().map(|project| project.root_path.clone()).collect::<Vec<_>>(), [root.text("bo/Projects")]);
    assert!(pending.join("Stash/stash.jsonl").exists());
    assert!(!pending.join("session-ties.json").exists(), "process ties mean nothing on another Mac");
    assert!(!pending.join("Before Restore 2026-01-01").exists(), "nor an earlier restore's leftovers");

    let new_worktree = root.text("bo/Projects/app.worktrees/app.feature");
    assert_eq!(git(&["log", "--format=%s", "-1"], &new_worktree), "local");
    assert_eq!(read(Path::new(&format!("{new_worktree}/draft.md"))).as_deref(), Some("draft\n"));
    let leftovers: Vec<_> = std::fs::read_dir(&bo)
        .unwrap()
        .flatten()
        .filter(|item| item.file_name().to_string_lossy().starts_with(".baboon-restore-"))
        .collect();
    assert!(leftovers.is_empty(), "the staging folder is gone");
    // The next launch takes the pending state up.
    assert!(crate::persistence::apply_pending_restore(&bo_data).is_some());
    assert_eq!(Engine::open(&bo_data).unwrap().state.projects.len(), 1);

    // The sign-ins alone, afterwards: the tokens go to the keychain handed in, the login to its folder.
    let only = RestoreChoice {
        sections: HashSet::from([Section::Secrets, Section::Claude]),
        repos: HashSet::new(),
        databases: HashSet::new(),
        existing_database: ExistingDatabase::Skip,
    };
    let signed = run::run_restore(&file, "correct horse", &manifest, &only, &there, &new_keychain, &Machine::bare(), &Cancel::new(), None);
    assert!(!signed.has_failures(), "{}", signed.transcript());
    assert_eq!(
        signed.steps.iter().map(|step| step.title.as_str()).collect::<Vec<_>>(),
        ["Unpacking", "Agent sessions and settings", "Sign-ins"]
    );
    assert_eq!((signed.finish.clone(), signed.steps[2].log.as_slice()), (None, ["1 token(s) put in the keychain".to_string()].as_slice()));
    assert_eq!(new_keychain.get(crate::secrets::GITHUB_ACCOUNT).as_deref(), Some("ghp_example"));
    assert_eq!(read(&bo.join(".claude/.credentials.json")).as_deref(), Some("login"));

    // A wrong passphrase stops at the first step and says the rest was not restored; stopped
    // before it starts, every step says so.
    let refused = run::run_restore(&file, "wrong horse", &manifest, &only, &there, &new_keychain, &Machine::bare(), &Cancel::new(), None);
    assert_eq!(refused.steps[0].status, crate::engine::StepStatus::Failed("That passphrase does not open this backup.".into()));
    assert!(refused.steps[1..]
        .iter()
        .all(|step| step.status == crate::engine::StepStatus::Failed("Not restored: the backup could not be unpacked".into())));
    let stopped = Cancel::new();
    stopped.set();
    let aborted = engine.run_backup(&choice, &catalog, &places, &keychain, &machine, &stopped, None);
    assert!(
        aborted.steps.iter().all(|step| step.status == crate::engine::StepStatus::Failed("Aborted".into())) && aborted.finish.is_none()
    );

    // Without a passphrase nothing is encrypted, and so no sign-in is taken.
    let open = BackupChoice { passphrase: String::new(), destination: root.at("open.baboonbackup"), ..choice.clone() };
    let plain = engine.run_backup(&open, &catalog, &places, &keychain, &machine, &Cancel::new(), None);
    assert!(!plain.has_failures(), "{}", plain.transcript());
    let listed = run::read_backup(&open.destination, "").unwrap();
    assert!(listed.secrets.is_none() && !listed.sections.contains(&Section::Secrets));
    archive::extract(&open.destination, "", &root.at("opened"), &Cancel::new(), &strings(&[".claude"]), &[]).unwrap();
    assert!(!root.at("opened/.claude/.credentials.json").exists(), "a login never goes into a file anyone can read");
}

/// Run by hand between two builds: with `BABOON_BACKUP_PROBE_OUT` set, a
/// file is written there (passphrase "probe passphrase") for the other to read; with
/// `BABOON_BACKUP_PROBE_IN`, a file the other wrote is read and unpacked.
#[test]
#[ignore]
fn two_builds_read_each_others_files_probe() {
    if let Ok(out) = std::env::var("BABOON_BACKUP_PROBE_OUT") {
        let root = Root::new("probe-out");
        archive::write(&sources(&root), Path::new(&out), "probe passphrase", &Cancel::new(), |_| {}).unwrap();
        archive::write(&sources(&root), Path::new(&format!("{out}.plain")), "", &Cancel::new(), |_| {}).unwrap();
    }
    if let Ok(file) = std::env::var("BABOON_BACKUP_PROBE_IN") {
        let root = Root::new("probe-in");
        for (file, passphrase) in [(file.clone(), "probe passphrase"), (format!("{file}.plain"), "")] {
            let manifest = archive::read_manifest(Path::new(&file), passphrase).unwrap();
            assert_eq!(manifest.home, "/Users/other");
            let out = root.at(if passphrase.is_empty() { "plain" } else { "sealed" });
            let count = archive::extract(Path::new(&file), passphrase, &out, &Cancel::new(), &strings(&[".claude"]), &[]).unwrap();
            assert_eq!(read(&out.join(".claude/projects/p/s.jsonl")).as_deref(), Some("from other\n"));
            println!("read {file}: home {}, {count} entries", manifest.home);
        }
    }
}

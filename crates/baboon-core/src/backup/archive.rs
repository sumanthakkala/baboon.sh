//! The backup file: an Apple Archive, LZFSE-compressed, and by default encrypted (Apple
//! Encrypted Archive, AES-CTR with HMAC). The
//! archive's own passphrase mode wants at least 20 characters, so the key is derived here
//! instead — PBKDF2-SHA256 over the passphrase and a random salt, which travels in the
//! container's authenticated header — and given to the symmetric-key mode. A wrong passphrase
//! fails the header's authentication; it never yields garbage.
//!
//! The format is macOS's, and so are the tools that speak it: `/usr/bin/aa` archives each
//! source as a raw stream (an archive is a run of entries with nothing around them, so the
//! streams are simply written one after another) into `/usr/bin/aea encrypt`, or `aa convert`
//! for a file without a passphrase. The key reaches `aea` in a file only this user can read,
//! removed as soon as the tool has ended — never on a command line, which any process can see.
//!
//! The manifest is the first entry, so `read_manifest` reads the head of the stream and stops,
//! and a restore says what a file holds before anything is unpacked. Writes and reads block:
//! run them off the window's thread. `Cancel` is how a caller stops one under way.

use super::Manifest;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub const FILE_EXTENSION: &str = "baboonbackup";
pub const MANIFEST_PATH: &str = ".baboon-backup/manifest.json";
pub const MINIMUM_PASSPHRASE: usize = 8;
/// OWASP's 2023 figure for PBKDF2-HMAC-SHA256.
pub const KDF_ROUNDS: u32 = 600_000;

const AA: &str = "/usr/bin/aa";
const AEA: &str = "/usr/bin/aea";
/// The fields kept per entry: type, path, link target, data, owner, mode, flags, times.
const FIELDS: &str = "typ,pat,lnk,dev,dat,uid,gid,mod,flg,mtm,btm,ctm";
/// How much of the stream's head is read for the manifest. It is the first entry and a few
/// hundred kilobytes at most.
const MANIFEST_HEAD: u64 = 8 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    CannotOpen(String),
    WrongPassphrase,
    NeedsPassphrase,
    NotABackup,
    NewerFormat(i64),
    Cancelled,
    /// What an archive tool said when it failed.
    Tool(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::CannotOpen(path) => write!(f, "Could not open {path}."),
            Failure::WrongPassphrase => write!(f, "That passphrase does not open this backup."),
            Failure::NeedsPassphrase => write!(f, "This backup is encrypted; enter its passphrase."),
            Failure::NotABackup => write!(f, "This file is not a Baboon backup."),
            Failure::NewerFormat(n) => write!(f, "This backup was made by a newer Baboon (format {n}). Update Baboon to restore it."),
            Failure::Cancelled => write!(f, "Cancelled."),
            Failure::Tool(message) => write!(f, "{message}"),
        }
    }
}

/// Set to stop a write or a read under way, from any thread.
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn new() -> Cancel {
        Cancel::default()
    }

    /// A cancel that is the flag of an operation's Abort: setting either is setting both.
    pub fn sharing(flag: Arc<AtomicBool>) -> Cancel {
        Cancel(flag)
    }

    pub fn is_set(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    pub fn set(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// A predicate over a path relative to a source's `base`.
pub type Exclude = Box<dyn Fn(&str) -> bool + Send>;

/// One directory tree to put in the archive: `path` under `base`, kept under that relative
/// path. `exclude` answers, for a path relative to `base`, whether to leave it out (a folder
/// left out is not descended into).
pub struct Source {
    pub base: PathBuf,
    pub path: String,
    pub exclude: Exclude,
}

impl Source {
    pub fn new(base: &Path, path: &str) -> Source {
        Source { base: base.to_path_buf(), path: path.to_string(), exclude: Box::new(|_| false) }
    }

    pub fn excluding(base: &Path, path: &str, exclude: impl Fn(&str) -> bool + Send + 'static) -> Source {
        Source { base: base.to_path_buf(), path: path.to_string(), exclude: Box::new(exclude) }
    }

    /// What the walk leaves out: what `exclude` says, and anything that is a live thing rather
    /// than data — a socket or a pipe is never restored, and reading one would never end.
    fn left_out(&self) -> Vec<String> {
        let mut out = Vec::new();
        super::homes::walk(&self.base.join(&self.path), &self.path, &mut |relative, _, info| {
            use std::os::unix::fs::FileTypeExt;
            let kind = info.file_type();
            let special = kind.is_socket() || kind.is_fifo() || kind.is_char_device() || kind.is_block_device();
            if special || (self.exclude)(relative) {
                out.push(relative.to_string());
                return false;
            }
            true
        });
        out
    }
}

// MARK: Writing

/// Writes `sources` in order — the manifest's folder first — into a new file at `to`,
/// encrypted when `passphrase` is not empty. A partial file is removed on failure.
pub fn write(sources: &[Source], to: &Path, passphrase: &str, cancel: &Cancel, mut progress: impl FnMut(&str)) -> Result<(), Failure> {
    let _ = std::fs::remove_file(to);
    if cancel.is_set() {
        return Err(Failure::Cancelled);
    }
    let destination = to.to_string_lossy().into_owned();
    let key = if passphrase.is_empty() { None } else { Some(KeyFile::new(passphrase, &random_salt())?) };
    let mut sink = match &key {
        None => tool(AA, &["convert", "-a", "lzfse", "-o", &destination]),
        Some(key) => {
            let salt = format!("hex:{}", hex(&key.salt));
            tool(AEA, &["encrypt", "-profile", "1", "-a", "lzfse", "-key", &key.path(), "-auth-data-value", &salt, "-o", &destination])
        }
    }
    .stdin(Stdio::piped())
    .stdout(Stdio::null())
    .stderr(Stdio::piped())
    .spawn()
    .map_err(|_| Failure::CannotOpen(destination.clone()))?;
    let sink_errors = drain(sink.stderr.take());
    let mut into = sink.stdin.take();

    let result = (|| -> Result<(), Failure> {
        for source in sources {
            if cancel.is_set() {
                return Err(Failure::Cancelled);
            }
            progress(&source.path);
            let mut arguments: Vec<String> =
                ["archive", "-d", &source.base.to_string_lossy(), "-subdir", &source.path, "-a", "raw", "-include-field", FIELDS]
                    .map(String::from)
                    .to_vec();
            for path in source.left_out() {
                arguments.extend(["-exclude-regex".to_string(), anchored(&path)]);
            }
            let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
            let mut walker = tool(AA, &arguments)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| Failure::Tool(e.to_string()))?;
            let errors = drain(walker.stderr.take());
            let copied = copy(walker.stdout.take(), into.as_mut(), cancel);
            if copied.is_err() {
                let _ = walker.kill();
            }
            let status = walker.wait();
            copied?;
            if !status.is_ok_and(|status| status.success()) {
                return Err(Failure::Tool(said(errors, &format!("{} could not be archived", source.path))));
            }
        }
        Ok(())
    })();
    drop(into.take());
    if result.is_err() {
        let _ = sink.kill();
    }
    let status = sink.wait();
    let result = result.and_then(|_| {
        if status.is_ok_and(|status| status.success()) {
            Ok(())
        } else {
            Err(Failure::Tool(said(sink_errors, "the backup file could not be written")))
        }
    });
    match &result {
        Ok(()) => {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o600));
        }
        Err(_) => drop(std::fs::remove_file(to)),
    }
    if cancel.is_set() && result.is_err() {
        Err(Failure::Cancelled)
    } else {
        result
    }
}

/// One tool's output into the next one's input, a megabyte at a time, stopping when asked.
fn copy(from: Option<impl Read>, into: Option<&mut impl Write>, cancel: &Cancel) -> Result<(), Failure> {
    let (Some(mut from), Some(into)) = (from, into) else { return Err(Failure::Tool("the archive tools could not be joined".into())) };
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        if cancel.is_set() {
            return Err(Failure::Cancelled);
        }
        match from.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(count) => into.write_all(&buffer[..count]).map_err(|e| Failure::Tool(e.to_string()))?,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(Failure::Tool(error.to_string())),
        }
    }
}

// MARK: Reading

/// Whether the file at `file` is encrypted, read from its first bytes.
pub fn is_encrypted(file: &Path) -> bool {
    let mut head = [0u8; 4];
    std::fs::File::open(file).and_then(|mut file| file.read_exact(&mut head)).is_ok() && &head == b"AEA1"
}

/// The salt an encrypted file carries in its header: the container's authentication data.
fn salt_of(file: &Path) -> Option<Vec<u8>> {
    let mut head = [0u8; 12];
    let mut file = std::fs::File::open(file).ok()?;
    file.read_exact(&mut head).ok()?;
    let length = u32::from_le_bytes([head[8], head[9], head[10], head[11]]) as usize;
    if length == 0 || length > 1024 {
        return None;
    }
    let mut salt = vec![0u8; length];
    file.read_exact(&mut salt).ok()?;
    Some(salt)
}

/// The tool that turns the file back into the plain archive stream, on its standard output.
struct Decoder {
    child: Child,
    errors: std::thread::JoinHandle<String>,
    encrypted: bool,
    _key: Option<KeyFile>,
}

impl Decoder {
    fn start(file: &Path, passphrase: &str) -> Result<Decoder, Failure> {
        let path = file.to_string_lossy().into_owned();
        if !file.is_file() {
            return Err(Failure::CannotOpen(path));
        }
        let encrypted = is_encrypted(file);
        let key = match encrypted {
            true if passphrase.is_empty() => return Err(Failure::NeedsPassphrase),
            true => Some(KeyFile::new(passphrase, &salt_of(file).ok_or(Failure::NotABackup)?)?),
            false => None,
        };
        let mut child = match &key {
            Some(key) => tool(AEA, &["decrypt", "-key", &key.path(), "-i", &path]),
            None => tool(AA, &["convert", "-i", &path, "-a", "raw"]),
        }
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| Failure::CannotOpen(path))?;
        let errors = drain(child.stderr.take());
        Ok(Decoder { child, errors, encrypted, _key: key })
    }

    /// Why the tool gave nothing, once it has ended.
    fn failure(self) -> Failure {
        let said = self.errors.join().unwrap_or_default();
        if self.encrypted && (said.contains("unlock") || said.contains("HMAC")) {
            Failure::WrongPassphrase
        } else {
            Failure::NotABackup
        }
    }
}

/// The manifest, from the head of the stream alone.
pub fn read_manifest(file: &Path, passphrase: &str) -> Result<Manifest, Failure> {
    let mut decoder = Decoder::start(file, passphrase)?;
    let mut head = Vec::new();
    if let Some(stream) = decoder.child.stdout.take() {
        let _ = stream.take(MANIFEST_HEAD).read_to_end(&mut head);
    }
    // The rest of the file is not wanted: the tool is stopped where it stands.
    let _ = decoder.child.kill();
    let _ = decoder.child.wait();
    if head.is_empty() {
        return Err(decoder.failure());
    }
    let scratch = Scratch::new().map_err(|e| Failure::Tool(e.to_string()))?;
    let stream = scratch.0.join("head.aar");
    std::fs::write(&stream, &head).map_err(|e| Failure::Tool(e.to_string()))?;
    let out = scratch.0.join("out");
    std::fs::create_dir_all(&out).map_err(|e| Failure::Tool(e.to_string()))?;
    // The head ends mid-entry more often than not, and the tool says so; what came before is out.
    let _ = tool(AA, &["extract", "-i", &stream.to_string_lossy(), "-d", &out.to_string_lossy(), "-include-path", MANIFEST_PATH])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let found = std::fs::read(out.join(MANIFEST_PATH)).map_err(|_| Failure::NotABackup)?;
    // The format first, so a newer file says so rather than failing to decode.
    let probe: serde_json::Value = serde_json::from_slice(&found).map_err(|_| Failure::NotABackup)?;
    match probe.get("format").and_then(serde_json::Value::as_i64) {
        Some(format) if format > Manifest::CURRENT_FORMAT => return Err(Failure::NewerFormat(format)),
        _ => {}
    }
    if !probe.is_object() || probe.get("sections").is_none() {
        return Err(Failure::NotABackup);
    }
    serde_json::from_value(probe).map_err(|_| Failure::NotABackup)
}

/// Unpacks into `directory` every entry at or under one of `include` (paths relative to the
/// archive's root, as written), less those at or under one of `exclude`. Answers the number of
/// files and folders written.
pub fn extract(
    file: &Path,
    passphrase: &str,
    directory: &Path,
    cancel: &Cancel,
    include: &[String],
    exclude: &[String],
) -> Result<usize, Failure> {
    std::fs::create_dir_all(directory).map_err(|_| Failure::CannotOpen(directory.to_string_lossy().into_owned()))?;
    let mut decoder = Decoder::start(file, passphrase)?;
    let mut arguments: Vec<String> = vec!["extract".into(), "-d".into(), directory.to_string_lossy().into_owned()];
    for path in include {
        arguments.extend(["-include-regex".to_string(), anchored(path)]);
    }
    for path in exclude {
        arguments.extend(["-exclude-regex".to_string(), anchored(path)]);
    }
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let stream = decoder.child.stdout.take().map(Stdio::from).unwrap_or_else(Stdio::null);
    let mut extractor = match tool(AA, &arguments).stdin(stream).stdout(Stdio::null()).stderr(Stdio::piped()).spawn() {
        Ok(child) => child,
        Err(error) => {
            let _ = decoder.child.kill();
            let _ = decoder.child.wait();
            return Err(Failure::Tool(error.to_string()));
        }
    };
    let errors = drain(extractor.stderr.take());
    let unpacked = loop {
        if cancel.is_set() {
            let _ = extractor.kill();
            let _ = decoder.child.kill();
            let _ = extractor.wait();
            let _ = decoder.child.wait();
            return Err(Failure::Cancelled);
        }
        match extractor.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(20)),
            Err(_) => break false,
        }
    };
    let decoded = decoder.child.wait().is_ok_and(|status| status.success());
    if !decoded {
        return Err(decoder.failure());
    }
    if !unpacked {
        return Err(Failure::Tool(said(errors, "the backup could not be unpacked")));
    }
    let mut count = 0;
    super::homes::walk(directory, "", &mut |_, _, _| {
        count += 1;
        true
    });
    Ok(count)
}

// MARK: Pieces

#[cfg(target_os = "macos")]
extern "C" {
    /// CommonCrypto's, in the system library.
    fn CCKeyDerivationPBKDF(
        algorithm: u32,
        password: *const libc::c_char,
        password_length: usize,
        salt: *const u8,
        salt_length: usize,
        prf: u32,
        rounds: u32,
        derived: *mut u8,
        derived_length: usize,
    ) -> i32;
}

/// The key for a passphrase: PBKDF2-HMAC-SHA256.
pub fn key(passphrase: &str, salt: &[u8]) -> [u8; 32] {
    derive(passphrase, salt, KDF_ROUNDS)
}

#[cfg(target_os = "linux")]
pub(crate) fn derive(passphrase: &str, salt: &[u8], rounds: u32) -> [u8; 32] {
    let mut out = [0u8; 32];
    // Fails only for lengths no buffer here has.
    let _ = openssl::pkcs5::pbkdf2_hmac(passphrase.as_bytes(), salt, rounds as usize, openssl::hash::MessageDigest::sha256(), &mut out);
    out
}

#[cfg(target_os = "macos")]
pub(crate) fn derive(passphrase: &str, salt: &[u8], rounds: u32) -> [u8; 32] {
    const PBKDF2: u32 = 2;
    const HMAC_SHA256: u32 = 3;
    let mut out = [0u8; 32];
    // SAFETY: every pointer is to a live buffer of the length given beside it.
    unsafe {
        CCKeyDerivationPBKDF(
            PBKDF2,
            passphrase.as_ptr().cast(),
            passphrase.len(),
            salt.as_ptr(),
            salt.len(),
            HMAC_SHA256,
            rounds,
            out.as_mut_ptr(),
            out.len(),
        );
    }
    out
}

/// Random bytes from the kernel.
fn fill_random(buffer: &mut [u8]) {
    #[cfg(target_os = "macos")]
    // SAFETY: the buffer is as long as the count.
    unsafe {
        libc::arc4random_buf(buffer.as_mut_ptr().cast(), buffer.len())
    };
    #[cfg(target_os = "linux")]
    {
        use std::io::Read;
        // No system this runs on is without it; a key made of anything else would be worse than none.
        std::fs::File::open("/dev/urandom").and_then(|mut file| file.read_exact(buffer)).expect("the kernel's random bytes");
    }
}

fn random_salt() -> [u8; 16] {
    let mut salt = [0u8; 16];
    fill_random(&mut salt);
    salt
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// An archive path without the `./` the archive may give it.
pub fn normalized(path: &str) -> &str {
    let mut path = path;
    while let Some(rest) = path.strip_prefix("./") {
        path = rest;
    }
    path
}

/// The expression that matches `path` and everything under it, and nothing that merely begins
/// with the same letters.
pub(crate) fn anchored(path: &str) -> String {
    let mut out = String::from("^");
    for character in path.chars() {
        if "\\.^$*+?()[]{}|".contains(character) {
            out.push('\\');
        }
        out.push(character);
    }
    out + "(/|$)"
}

fn tool(program: &str, arguments: &[&str]) -> Command {
    let mut command = Command::new(program);
    command.args(arguments).env_clear().envs(crate::shell::child_environment());
    command
}

fn drain(stream: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut stream) = stream {
            let mut bytes = Vec::new();
            let _ = stream.by_ref().take(64 << 10).read_to_end(&mut bytes);
            let _ = std::io::copy(&mut stream, &mut std::io::sink());
            text = String::from_utf8_lossy(&bytes).into_owned();
        }
        text
    })
}

fn said(errors: std::thread::JoinHandle<String>, otherwise: &str) -> String {
    let text = errors.join().unwrap_or_default();
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    if lines.is_empty() {
        otherwise.to_string()
    } else {
        format!("{otherwise}: {}", lines.join("; "))
    }
}

/// A folder of this process's own, readable by this user alone, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> std::io::Result<Scratch> {
        use std::os::unix::fs::DirBuilderExt;
        let mut random = [0u8; 8];
        // SAFETY: the buffer is eight bytes and so is the count.
        fill_random(&mut random);
        let folder = std::env::temp_dir().join(format!("baboon-archive-{}-{}", std::process::id(), hex(&random)));
        std::fs::DirBuilder::new().mode(0o700).create(&folder)?;
        Ok(Scratch(folder))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The derived key where the encryption tool reads it: a file in a private folder, gone when
/// this is dropped.
struct KeyFile {
    scratch: Scratch,
    salt: Vec<u8>,
}

impl KeyFile {
    fn new(passphrase: &str, salt: &[u8]) -> Result<KeyFile, Failure> {
        use std::os::unix::fs::OpenOptionsExt;
        let scratch = Scratch::new().map_err(|e| Failure::Tool(e.to_string()))?;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(scratch.0.join("key"))
            .map_err(|e| Failure::Tool(e.to_string()))?;
        file.write_all(&key(passphrase, salt)).map_err(|e| Failure::Tool(e.to_string()))?;
        Ok(KeyFile { scratch, salt: salt.to_vec() })
    }

    fn path(&self) -> String {
        self.scratch.0.join("key").to_string_lossy().into_owned()
    }
}

//! The stash: a thread with yourself — text, links, code, images and files dropped in to keep,
//! then copied or dragged back out. Kept in the app's data folder, never in a repository.
//!
//! **Owner.** One `Store` per stash folder, held by `Stash`; every read and write of the log and
//! of the kept files happens there, in order.
//!
//! **Layout.** `<data>/Stash/stash.jsonl` is an append-only log, one record a line: a message as
//! it now stands (sent, edited or pinned — the latest line for an id wins), or the deletion of
//! one. A send is one appended line, never a rewrite of the history. `files/<attachment id>/<name>`
//! holds each attachment's bytes, a copy (a clone on APFS, so a big file costs no second copy of
//! its blocks) made when it was attached.
//!
//! **Invalidation.** None needed: nothing else writes here. A line cut short by a crash is the
//! last one; the load drops it and truncates the log back to the last whole line so the next
//! append starts clean.
//!
//! **Lifetime and limits.** Messages are kept until deleted — the stash is the user's, not a
//! cache. The log is compacted (rewritten with the live messages only) when superseded lines
//! outnumber live ones, so edits and deletes cannot grow it without bound. Attachments are
//! bounded per file (`MAX_ATTACHMENT_BYTES`). Files no live message refers to — attached to a
//! draft that was never sent, or left by a delete that was cut short — are swept at load.

use crate::models::upper_uuid;
#[cfg(target_os = "macos")]
use crate::shell;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::time::Duration;
use uuid::Uuid;

/// A file larger than this is refused rather than copied: the stash is for things to hand
/// around, and a copy of a disk image in Application Support is never what was meant.
pub const MAX_ATTACHMENT_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Dates in the log are seconds since 2001, as the number they are: ISO 8601 drops the fraction
/// of a second, and two messages sent within one second would come back in either order.
const REFERENCE_DATE: f64 = 978_307_200.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Image,
    File,
    Folder,
}

impl Kind {
    fn raw(self) -> &'static str {
        match self {
            Kind::Image => "image",
            Kind::File => "file",
            Kind::Folder => "folder",
        }
    }
}

/// A file kept with a message. The bytes are a copy, in `files/<id>/<name>`, so the original can
/// move or go and the stash still has it — and so dragging it back out gives a file with its
/// own name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub id: Uuid,
    pub name: String,
    pub kind: Kind,
    pub byte_count: u64,
    /// Pixel size, for images, so a thumbnail's box is right before it is decoded.
    pub width: Option<u64>,
    pub height: Option<u64>,
}

impl Attachment {
    pub fn is_image(&self) -> bool {
        self.kind == Kind::Image
    }

    fn to_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("id".into(), json!(upper_uuid::string(&self.id)));
        out.insert("name".into(), json!(self.name));
        out.insert("kind".into(), json!(self.kind.raw()));
        out.insert("byteCount".into(), json!(self.byte_count));
        if let Some(width) = self.width {
            out.insert("width".into(), json!(width));
        }
        if let Some(height) = self.height {
            out.insert("height".into(), json!(height));
        }
        Value::Object(out)
    }

    fn from_json(json: &Value) -> Option<Attachment> {
        Some(Attachment {
            id: Uuid::parse_str(json["id"].as_str()?).ok()?,
            name: json["name"].as_str()?.to_string(),
            kind: match json["kind"].as_str()? {
                "image" => Kind::Image,
                "file" => Kind::File,
                "folder" => Kind::Folder,
                _ => return None,
            },
            byte_count: json["byteCount"].as_u64()?,
            width: json["width"].as_u64(),
            height: json["height"].as_u64(),
        })
    }
}

/// One message in the stash: Markdown text and the files dropped with it.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub id: Uuid,
    /// When it was sent, in seconds since 1970.
    pub date: f64,
    /// Markdown, as typed: `**bold**`, `_italic_`, `~~struck~~`, `` `code` ``, fences, lists, quotes.
    pub text: String,
    pub attachments: Vec<Attachment>,
    pub edited_at: Option<f64>,
    pub pinned: bool,
}

impl Message {
    pub fn new(text: &str, attachments: Vec<Attachment>, date: f64) -> Message {
        Message { id: Uuid::new_v4(), date, text: text.to_string(), attachments, edited_at: None, pinned: false }
    }

    /// Whether the message matches a search: its text, or a file's name.
    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim_matches(|c| c == ' ' || c == '\t').to_lowercase();
        query.is_empty()
            || self.text.to_lowercase().contains(&query)
            || self.attachments.iter().any(|a| a.name.to_lowercase().contains(&query))
    }

    fn to_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("id".into(), json!(upper_uuid::string(&self.id)));
        out.insert("date".into(), json!(self.date - REFERENCE_DATE));
        out.insert("text".into(), json!(self.text));
        out.insert("attachments".into(), Value::Array(self.attachments.iter().map(Attachment::to_json).collect()));
        if let Some(edited) = self.edited_at {
            out.insert("editedAt".into(), json!(edited - REFERENCE_DATE));
        }
        out.insert("pinned".into(), json!(self.pinned));
        Value::Object(out)
    }

    /// Read leniently: the id is required, everything else has a default — but an
    /// attachment that cannot be read makes the whole message unreadable.
    fn from_json(json: &Value, now: f64) -> Option<Message> {
        let attachments = match &json["attachments"] {
            Value::Null => Vec::new(),
            Value::Array(list) => list.iter().map(Attachment::from_json).collect::<Option<Vec<_>>>()?,
            _ => return None,
        };
        Some(Message {
            id: Uuid::parse_str(json["id"].as_str()?).ok()?,
            date: json["date"].as_f64().map(|d| d + REFERENCE_DATE).unwrap_or(now),
            text: json["text"].as_str().unwrap_or("").to_string(),
            attachments,
            edited_at: json["editedAt"].as_f64().map(|d| d + REFERENCE_DATE),
            pinned: json["pinned"].as_bool().unwrap_or(false),
        })
    }
}

// MARK: The store

/// The stash on disk, and the only thing that touches it.
pub struct Store {
    pub directory: PathBuf,
    /// Lines in the log, and the live messages they leave.
    line_count: usize,
    live: HashMap<Uuid, Message>,
    /// Where each message first appears in the log: two sent within the same instant keep the
    /// order they were sent in.
    sequence: HashMap<Uuid, usize>,
    /// Attachment ids of a draft not yet sent: kept from the sweep while the app runs.
    pending: HashSet<Uuid>,
}

impl Store {
    pub fn new(directory: &Path) -> Store {
        Store { directory: directory.to_path_buf(), line_count: 0, live: HashMap::new(), sequence: HashMap::new(), pending: HashSet::new() }
    }

    pub fn log_path(&self) -> PathBuf {
        self.directory.join("stash.jsonl")
    }

    pub fn files_directory(&self) -> PathBuf {
        self.directory.join("files")
    }

    fn folder_of(&self, id: &Uuid) -> PathBuf {
        self.files_directory().join(upper_uuid::string(id))
    }

    pub fn path_of(&self, attachment: &Attachment) -> PathBuf {
        self.folder_of(&attachment.id).join(&attachment.name)
    }

    // MARK: Reading

    /// Every live message, oldest first. Repairs a torn last line and sweeps unreferenced files.
    pub fn load(&mut self, now: f64) -> Result<Vec<Message>, String> {
        std::fs::create_dir_all(self.files_directory()).map_err(|e| e.to_string())?;
        self.live.clear();
        self.sequence.clear();
        self.line_count = 0;
        if let Ok(data) = std::fs::read(self.log_path()) {
            let mut end = data.len();
            if !data.is_empty() && data.last() != Some(&b'\n') {
                // A write cut short: keep what ends in a newline, and cut the file back to it.
                end = data.iter().rposition(|b| *b == b'\n').map(|i| i + 1).unwrap_or(0);
                if let Ok(file) = std::fs::OpenOptions::new().write(true).open(self.log_path()) {
                    let _ = file.set_len(end as u64);
                }
            }
            for line in data[..end].split(|b| *b == b'\n').filter(|line| !line.is_empty()) {
                let Ok(record) = serde_json::from_slice::<Value>(line) else { continue };
                let Some(record) = Record::from_json(&record, now) else { continue };
                self.line_count += 1;
                if let Some(message) = record.put {
                    self.remember(message);
                }
                if let Some(id) = record.delete {
                    self.live.remove(&id);
                }
            }
        }
        self.sweep_files();
        Ok(self.ordered())
    }

    fn remember(&mut self, message: Message) {
        let next = self.sequence.len();
        self.sequence.entry(message.id).or_insert(next);
        self.live.insert(message.id, message);
    }

    fn ordered(&self) -> Vec<Message> {
        let mut out: Vec<Message> = self.live.values().cloned().collect();
        out.sort_by(|a, b| a.date.total_cmp(&b.date).then(self.sequence.get(&a.id).cmp(&self.sequence.get(&b.id))));
        out
    }

    // MARK: Writing

    /// Records a message as it now stands: a new one, or an edit, pin or unpin of one.
    pub fn put(&mut self, message: &Message) -> Result<(), String> {
        self.append(&Record { put: Some(message.clone()), delete: None })?;
        for attachment in &message.attachments {
            self.pending.remove(&attachment.id);
        }
        self.remember(message.clone());
        self.compact_if_worth_it()
    }

    /// Deletes a message and the files it kept.
    pub fn delete(&mut self, id: &Uuid) -> Result<(), String> {
        if !self.live.contains_key(id) {
            return Ok(());
        }
        self.append(&Record { put: None, delete: Some(*id) })?;
        if let Some(message) = self.live.remove(id) {
            for attachment in &message.attachments {
                let _ = std::fs::remove_dir_all(self.folder_of(&attachment.id));
            }
        }
        self.compact_if_worth_it()
    }

    fn append(&mut self, record: &Record) -> Result<(), String> {
        let mut line = crate::json::sorted(record.to_json()).to_string().into_bytes();
        line.push(b'\n');
        std::fs::create_dir_all(&self.directory).map_err(|e| e.to_string())?;
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(self.log_path()).map_err(|e| e.to_string())?;
        file.write_all(&line).map_err(|e| e.to_string())?;
        self.line_count += 1;
        Ok(())
    }

    /// Rewrites the log with the live messages alone once the superseded lines outnumber them.
    /// The log is the app's own file, so an atomic replace is the right write here.
    fn compact_if_worth_it(&mut self) -> Result<(), String> {
        if self.line_count <= 64 || self.line_count <= self.live.len() * 2 {
            return Ok(());
        }
        let mut data = Vec::new();
        for message in self.ordered() {
            data.extend(crate::json::sorted(Record { put: Some(message), delete: None }.to_json()).to_string().into_bytes());
            data.push(b'\n');
        }
        let temporary = self.directory.join(format!(".stash.jsonl.{}", std::process::id()));
        std::fs::write(&temporary, data).and_then(|()| std::fs::rename(&temporary, self.log_path())).map_err(|e| e.to_string())?;
        self.line_count = self.live.len();
        Ok(())
    }

    /// Removes attachment folders no message and no draft refers to.
    fn sweep_files(&self) {
        let Ok(entries) = std::fs::read_dir(self.files_directory()) else { return };
        let referenced: HashSet<Uuid> =
            self.live.values().flat_map(|m| m.attachments.iter().map(|a| a.id)).chain(self.pending.iter().copied()).collect();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            // Only folders named as an id are the stash's to remove.
            if Uuid::parse_str(&name).is_ok_and(|id| name.len() == 36 && !referenced.contains(&id)) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }

    // MARK: Attachments

    /// Copies a file or folder in, for a draft. The original is left where it is.
    pub fn import_item(&mut self, source: &Path) -> Result<Attachment, String> {
        let name = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let Ok(metadata) = std::fs::metadata(source) else { return Err(format!("{name} is not there any more.")) };
        let is_folder = metadata.is_dir();
        let size = if is_folder { folder_size(source, MAX_ATTACHMENT_BYTES) } else { metadata.len() };
        if size > MAX_ATTACHMENT_BYTES {
            return Err(format!("{name} is larger than 2 GB, the most the stash keeps of one file."));
        }
        let attachment = Attachment {
            id: Uuid::new_v4(),
            name: safe_name(&name),
            kind: if is_folder { Kind::Folder } else { Kind::File },
            byte_count: size,
            width: None,
            height: None,
        };
        let target = self.path_of(&attachment);
        std::fs::create_dir_all(self.folder_of(&attachment.id)).map_err(|e| e.to_string())?;
        let copied = if is_folder { copy_folder(source, &target) } else { std::fs::copy(source, &target).map(|_| ()) };
        if let Err(error) = copied {
            let _ = std::fs::remove_dir_all(self.folder_of(&attachment.id));
            return Err(error.to_string());
        }
        self.pending.insert(attachment.id);
        Ok(if is_folder { attachment } else { describing_image(attachment, &target) })
    }

    /// Keeps bytes that came from the pasteboard (a screenshot, an image copied from a page).
    pub fn import_data(&mut self, data: &[u8], name: &str) -> Result<Attachment, String> {
        if data.len() as u64 > MAX_ATTACHMENT_BYTES {
            return Err("That is larger than the stash keeps of one file.".into());
        }
        let attachment = Attachment {
            id: Uuid::new_v4(),
            name: safe_name(name),
            kind: Kind::File,
            byte_count: data.len() as u64,
            width: None,
            height: None,
        };
        let target = self.path_of(&attachment);
        std::fs::create_dir_all(self.folder_of(&attachment.id)).map_err(|e| e.to_string())?;
        std::fs::write(&target, data).map_err(|e| e.to_string())?;
        self.pending.insert(attachment.id);
        Ok(describing_image(attachment, &target))
    }

    /// Lets go of a draft's attachment that was taken off before sending.
    pub fn discard(&mut self, attachment: &Attachment) {
        self.pending.remove(&attachment.id);
        let _ = std::fs::remove_dir_all(self.folder_of(&attachment.id));
    }
}

/// One line of the log.
struct Record {
    put: Option<Message>,
    delete: Option<Uuid>,
}

impl Record {
    fn to_json(&self) -> Value {
        let mut out = Map::new();
        if let Some(message) = &self.put {
            out.insert("put".into(), message.to_json());
        }
        if let Some(id) = &self.delete {
            out.insert("delete".into(), json!(upper_uuid::string(id)));
        }
        Value::Object(out)
    }

    fn from_json(json: &Value, now: f64) -> Option<Record> {
        if !json.is_object() {
            return None;
        }
        let put = match &json["put"] {
            Value::Null => None,
            message => Some(Message::from_json(message, now)?),
        };
        let delete = match &json["delete"] {
            Value::Null => None,
            id => Some(Uuid::parse_str(id.as_str()?).ok()?),
        };
        Some(Record { put, delete })
    }
}

/// Copies an attachment back out to where it was asked for (Save As): a file as a file, a
/// folder with what is in it. Never over something already there.
pub fn save_copy(source: &Path, target: &Path) -> Result<(), String> {
    if target.symlink_metadata().is_ok() {
        return Err(format!("“{}” is already there.", target.file_name().unwrap_or_default().to_string_lossy()));
    }
    let done = if source.is_dir() { copy_folder(source, target) } else { std::fs::copy(source, target).map(|_| ()) };
    done.map_err(|error| format!("It could not be saved: {error}"))
}

fn copy_folder(source: &Path, target: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(target)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let (from, to) = (entry.path(), target.join(entry.file_name()));
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_folder(&from, &to)?;
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(std::fs::read_link(&from)?, &to)?;
        } else {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// A folder's bytes, counted until `limit` is passed. A link counts as itself, not what it
/// points at.
pub fn folder_size(folder: &Path, limit: u64) -> u64 {
    let mut total = 0u64;
    let mut queue = vec![folder.to_path_buf()];
    while let Some(next) = queue.pop() {
        let Ok(entries) = std::fs::read_dir(&next) else { continue };
        for entry in entries.flatten() {
            let Ok(metadata) = entry.metadata() else { continue };
            if metadata.is_dir() {
                queue.push(entry.path());
            } else {
                total += metadata.len();
            }
            if total > limit {
                return total;
            }
        }
    }
    total
}

/// A name that is one path component: no slashes, never `.` or `..`, never empty. A dotfile
/// keeps its dot.
pub fn safe_name(name: &str) -> String {
    let cleaned: String = name.replace(['/', ':'], "-").trim().chars().take(200).collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "file".into()
    } else {
        cleaned
    }
}

/// Marks an attachment as an image, with its pixel size, when the system can read one from the
/// file's header — without decoding the picture.
fn describing_image(attachment: Attachment, file: &Path) -> Attachment {
    let Some((mut width, mut height)) = image_size(file) else { return attachment };
    // EXIF orientations 5–8 are turned a quarter: the thumbnail is drawn upright.
    if std::fs::read(file).ok().and_then(|data| exif_orientation(&data)).is_some_and(|o| o >= 5) {
        std::mem::swap(&mut width, &mut height);
    }
    Attachment { kind: Kind::Image, width: Some(width), height: Some(height), ..attachment }
}

/// A picture's pixel size, read by the system's image tool from the header; `None` for what is
/// not a picture (a PDF has a size and is not one).
pub fn image_size(file: &Path) -> Option<(u64, u64)> {
    // Most of what is attached is not a picture: the first bytes rule those out without a process.
    let mut head = [0u8; 16];
    let count = std::fs::File::open(file).and_then(|mut f| std::io::Read::read(&mut f, &mut head)).ok()?;
    if !looks_like_image(&head[..count]) {
        return None;
    }
    native_image_size(file)
}

#[cfg(target_os = "linux")]
fn native_image_size(file: &Path) -> Option<(u64, u64)> {
    let (width, height) = image::ImageReader::open(file).ok()?.with_guessed_format().ok()?.into_dimensions().ok()?;
    Some((width.into(), height.into()))
}

#[cfg(target_os = "macos")]
fn native_image_size(file: &Path) -> Option<(u64, u64)> {
    let path = file.to_string_lossy();
    let result =
        shell::run("/usr/bin/sips", &["-g", "pixelWidth", "-g", "pixelHeight", "-g", "format", &path], None, Duration::from_secs(20))
            .ok()?;
    let value = |key: &str| {
        result
            .stdout
            .split('\n')
            .find_map(|line| line.trim().strip_prefix(key)?.strip_prefix(": ").map(str::to_string))
            .filter(|v| v != "<nil>")
    };
    if value("format")? == "pdf" {
        return None;
    }
    Some((value("pixelWidth")?.parse().ok()?, value("pixelHeight")?.parse().ok()?))
}

/// Whether a file's first bytes are those of a picture format the system reads.
fn looks_like_image(head: &[u8]) -> bool {
    let starts = |magic: &[u8]| head.starts_with(magic);
    starts(b"\x89PNG") || starts(b"\xFF\xD8\xFF") || starts(b"GIF8") || starts(b"BM") || starts(b"II*\0") || starts(b"MM\0*")
        || starts(b"\0\0\x01\0") || starts(b"icns") || starts(b"8BPS")
        || (starts(b"RIFF") && head.get(8..12) == Some(b"WEBP"))
        // HEIC, AVIF and JPEG 2000 are boxes: a size, then the box's name.
        || head.get(4..8).is_some_and(|name| name == b"ftyp" || name == b"jP  ")
}

/// The EXIF orientation of a JPEG (1–8), read from its header.
pub fn exif_orientation(data: &[u8]) -> Option<u16> {
    if !data.starts_with(b"\xFF\xD8") {
        return None;
    }
    let mut at = 2;
    while at + 4 <= data.len() && data[at] == 0xFF {
        let (marker, length) = (data[at + 1], u16::from_be_bytes([data[at + 2], data[at + 3]]) as usize);
        let body = data.get(at + 4..at + 2 + length)?;
        if marker == 0xE1 && body.starts_with(b"Exif\0\0") {
            let tiff = &body[6..];
            let little = match tiff.get(..2)? {
                b"II" => true,
                b"MM" => false,
                _ => return None,
            };
            let u16_at = |i: usize| {
                tiff.get(i..i + 2).map(|b| if little { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) })
            };
            let u32_at = |i: usize| {
                tiff.get(i..i + 4).map(|b| {
                    if little {
                        u32::from_le_bytes([b[0], b[1], b[2], b[3]])
                    } else {
                        u32::from_be_bytes([b[0], b[1], b[2], b[3]])
                    }
                })
            };
            let directory = u32_at(4)? as usize;
            for entry in 0..u16_at(directory)? as usize {
                let offset = directory + 2 + entry * 12;
                if u16_at(offset)? == 0x0112 {
                    return u16_at(offset + 8);
                }
            }
            return None;
        }
        // The picture itself follows a start-of-scan; no header comes after it.
        if marker == 0xDA {
            return None;
        }
        at += 2 + length;
    }
    None
}

// MARK: The thread

/// What the thread lists, in order: the introduction at the very beginning, a way to earlier
/// messages when some are held back, a divider per day, and the messages — each marked whether
/// it continues the run above it.
#[derive(Debug, Clone, PartialEq)]
pub enum ThreadRow<'a> {
    Intro,
    /// How many messages are held back above.
    Earlier(usize),
    /// The first moment of a day.
    Day(f64),
    Message {
        message: &'a Message,
        continued: bool,
    },
}

/// Slack folds a message into the one before when it follows within five minutes.
pub const RUN_GAP: f64 = 5.0 * 60.0;

/// How many of the latest messages are laid out at first, and how many more each time the top
/// is asked for.
pub const THREAD_PAGE: usize = 150;

pub fn thread_rows<'a>(messages: &[&'a Message], limit: usize, calendar: crate::usage::Calendar) -> Vec<ThreadRow<'a>> {
    let shown = &messages[messages.len().saturating_sub(limit)..];
    let mut out = vec![if shown.len() == messages.len() { ThreadRow::Intro } else { ThreadRow::Earlier(messages.len() - shown.len()) }];
    let mut previous: Option<&Message> = None;
    for message in shown.iter().copied() {
        let day = calendar.start_of_day(message.date);
        let new_day = previous.is_none_or(|before| calendar.start_of_day(before.date) != day);
        if new_day {
            out.push(ThreadRow::Day(day));
        }
        let continued = !new_day && previous.is_some_and(|before| message.date - before.date < RUN_GAP);
        out.push(ThreadRow::Message { message, continued });
        previous = Some(message);
    }
    out
}

/// "Today", "Yesterday", "Monday, September 21st" — and the year when it is not this one.
pub fn day_title(day: f64, now: f64, calendar: crate::usage::Calendar) -> String {
    let (that, today) = (calendar.start_of_day(day), calendar.start_of_day(now));
    if that == today {
        return "Today".to_string();
    }
    if that == calendar.add_days(today, -1) {
        return "Yesterday".to_string();
    }
    let ((year, month, number), (this_year, _, _)) = (calendar.year_month_day(day), calendar.year_month_day(now));
    let suffix = match (number % 100, number % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    // Sakamoto: the day of the week of a date, Sunday 0.
    const SHIFT: [i64; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if month < 3 { year - 1 } else { year };
    let weekday = (y + y / 4 - y / 100 + y / 400 + SHIFT[(month - 1).clamp(0, 11) as usize] + number).rem_euclid(7);
    let mut title = format!(
        "{}, {} {number}{suffix}",
        crate::zones::WEEKDAYS[weekday as usize],
        crate::zones::MONTHS[(month - 1).clamp(0, 11) as usize]
    );
    if year != this_year {
        title.push_str(&format!(", {year}"));
    }
    title
}

/// What a picture pasted with no name is called: "Pasted image 2026-09-10 at 18.05.28.png",
/// on this Mac's clock.
pub fn pasted_image_name(seconds: f64) -> String {
    let at = seconds as libc::time_t;
    // SAFETY: `tm` is plain data that `localtime_r` fills in; both pointers are valid for the call.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&at, &mut tm) };
    format!(
        "Pasted image {:04}-{:02}-{:02} at {:02}.{:02}.{:02}.png",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

// MARK: The stash as the screen sees it

/// The messages, the draft being written, and the actions on them. Every change shows at once
/// and is written behind it, in the order it was made.
pub struct Stash {
    pub store: Store,
    pub messages: Vec<Message>,
    pub loaded: bool,
    /// What went wrong last, for the page to say; cleared by the next successful read.
    pub error_message: Option<String>,
    /// The composer's text. Kept here rather than in the view so it survives leaving the tab.
    pub draft: String,
    /// Files attached to the draft, already copied into the stash.
    pub draft_attachments: Vec<Attachment>,
}

fn trim_newlines(text: &str) -> &str {
    text.trim_matches('\n')
}

fn is_blank(text: &str) -> bool {
    text.chars().all(|c| c == ' ' || c == '\t')
}

impl Stash {
    pub fn new(directory: &Path) -> Stash {
        Stash {
            store: Store::new(directory),
            messages: Vec::new(),
            loaded: false,
            error_message: None,
            draft: String::new(),
            draft_attachments: Vec::new(),
        }
    }

    /// Reads the stash the first time a surface wants it.
    pub fn load_if_needed(&mut self, now: f64) {
        if !self.loaded {
            self.reload(now);
        }
    }

    /// Reads the log again.
    pub fn reload(&mut self, now: f64) {
        match self.store.load(now) {
            Ok(read) => {
                self.messages = read;
                self.error_message = None;
            }
            Err(error) => self.error_message = Some(format!("The stash could not be read: {error}")),
        }
        self.loaded = true;
    }

    pub fn path_of(&self, attachment: &Attachment) -> PathBuf {
        self.store.path_of(attachment)
    }

    pub fn can_send(&self) -> bool {
        !self.draft_attachments.is_empty() || !self.draft.trim().is_empty()
    }

    /// Sends the draft. False when there is nothing to send yet.
    pub fn send(&mut self, now: f64) -> bool {
        if !self.can_send() {
            return false;
        }
        let text = trim_newlines(&self.draft);
        let message = Message::new(if is_blank(text) { "" } else { text }, std::mem::take(&mut self.draft_attachments), now);
        self.draft.clear();
        self.add(message);
        true
    }

    /// Adds a finished message: the draft sent, or the clipboard stashed from the menu bar.
    pub fn add(&mut self, message: Message) {
        let written = self.store.put(&message);
        self.messages.push(message);
        self.note(written);
    }

    /// An edit of a message's text. An edit that empties a message with no files deletes it.
    pub fn edit(&mut self, id: &Uuid, text: &str, now: f64) {
        let Some(index) = self.messages.iter().position(|m| m.id == *id) else { return };
        let trimmed = trim_newlines(text);
        if is_blank(trimmed) && self.messages[index].attachments.is_empty() {
            return self.delete(id);
        }
        if self.messages[index].text == trimmed {
            return;
        }
        self.messages[index].text = trimmed.to_string();
        self.messages[index].edited_at = Some(now);
        let written = self.store.put(&self.messages[index]);
        self.note(written);
    }

    pub fn set_pinned(&mut self, id: &Uuid, pinned: bool) {
        let Some(index) = self.messages.iter().position(|m| m.id == *id && m.pinned != pinned) else { return };
        self.messages[index].pinned = pinned;
        let written = self.store.put(&self.messages[index]);
        self.note(written);
    }

    pub fn delete(&mut self, id: &Uuid) {
        let Some(index) = self.messages.iter().position(|m| m.id == *id) else { return };
        self.messages.remove(index);
        let written = self.store.delete(id);
        self.note(written);
    }

    fn note(&mut self, written: Result<(), String>) {
        if let Err(error) = written {
            self.error_message = Some(format!("The stash could not be saved: {error}"));
        }
    }

    /// Copies files in for the draft: from the + button, a drop, or a paste of copied files.
    pub fn attach(&mut self, paths: &[PathBuf]) {
        for path in paths {
            match self.store.import_item(path) {
                Ok(attachment) => self.draft_attachments.push(attachment),
                Err(error) => self.error_message = Some(error),
            }
        }
    }

    /// Keeps pasted image bytes (a screenshot on the clipboard) for the draft.
    pub fn attach_data(&mut self, data: &[u8], name: &str) {
        match self.store.import_data(data, name) {
            Ok(attachment) => self.draft_attachments.push(attachment),
            Err(error) => self.error_message = Some(error),
        }
    }

    pub fn remove_draft_attachment(&mut self, attachment: &Attachment) {
        self.draft_attachments.retain(|a| a.id != attachment.id);
        self.store.discard(attachment);
    }

    /// Stashes a picture's bytes (a screenshot on the clipboard) as a message of its own.
    pub fn stash_data(&mut self, data: &[u8], name: &str, now: f64) -> bool {
        match self.store.import_data(data, name) {
            Ok(attachment) => {
                self.add(Message::new("", vec![attachment], now));
                true
            }
            Err(error) => {
                self.error_message = Some(error);
                false
            }
        }
    }

    /// Stashes copied files as a message of their own. False when none could be kept.
    pub fn stash_files(&mut self, paths: &[PathBuf], now: f64) -> bool {
        let mut attachments = Vec::new();
        for path in paths {
            match self.store.import_item(path) {
                Ok(attachment) => attachments.push(attachment),
                Err(error) => self.error_message = Some(error),
            }
        }
        if attachments.is_empty() {
            return false;
        }
        self.add(Message::new("", attachments, now));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thread_groups_runs_and_marks_days() {
        let calendar = crate::usage::Calendar::Fixed(0);
        let day = 1_700_000_000.0;
        let said = |text: &str, at: f64| Message::new(text, Vec::new(), at);
        let messages = [said("a", day), said("b", day + 60.0), said("c", day + 60.0 + RUN_GAP + 1.0), said("d", day + 86_400.0)];
        let all: Vec<&Message> = messages.iter().collect();
        let shape: Vec<String> = thread_rows(&all, 10, calendar)
            .iter()
            .map(|row| match row {
                ThreadRow::Intro => "intro".to_string(),
                ThreadRow::Earlier(hidden) => format!("earlier {hidden}"),
                ThreadRow::Day(_) => "day".to_string(),
                ThreadRow::Message { message, continued } => format!("{}{}", message.text, if *continued { "+" } else { "" }),
            })
            .collect();
        assert_eq!(shape, ["intro", "day", "a", "b+", "c", "day", "d"]);
        assert_eq!(thread_rows(&all, 2, calendar).first(), Some(&ThreadRow::Earlier(2)), "held back");
        assert_eq!(thread_rows(&[], 2, calendar), [ThreadRow::Intro]);

        // 2026-09-21 is a Monday; 2026-12-01, 2024-01-03 and 2026-11-12 as seconds since 1970.
        let (sept21, dec1, jan3, nov12) = (1_789_948_800.0, 1_796_083_200.0, 1_704_240_000.0, 1_794_441_600.0);
        assert_eq!(day_title(sept21, dec1, calendar), "Monday, September 21st");
        assert_eq!(day_title(jan3, sept21, calendar), "Wednesday, January 3rd, 2024");
        assert_eq!(day_title(nov12, sept21, calendar), "Thursday, November 12th");
        assert_eq!(day_title(sept21 + 3_600.0, sept21 + 80_000.0, calendar), "Today");
        assert_eq!(day_title(sept21 - 10.0, sept21 + 80_000.0, calendar), "Yesterday");
    }

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let path = std::env::temp_dir().join(format!("baboon-stash-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Scratch(path)
        }

        fn stash(&self) -> PathBuf {
            self.0.join("Stash")
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn texts(messages: &[Message]) -> Vec<&str> {
        messages.iter().map(|m| m.text.as_str()).collect()
    }

    /// A PNG's first bytes: enough of a header for its size to be read.
    fn png(width: u32, height: u32) -> Vec<u8> {
        fn crc(bytes: &[u8]) -> u32 {
            let mut crc = !0u32;
            for byte in bytes {
                crc ^= *byte as u32;
                for _ in 0..8 {
                    crc = if crc & 1 == 1 { 0xEDB8_8320 ^ (crc >> 1) } else { crc >> 1 };
                }
            }
            !crc
        }
        fn chunk(out: &mut Vec<u8>, name: &[u8; 4], body: &[u8]) {
            out.extend((body.len() as u32).to_be_bytes());
            let mut tagged = name.to_vec();
            tagged.extend(body);
            out.extend(&tagged);
            out.extend(crc(&tagged).to_be_bytes());
        }
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut header = Vec::new();
        header.extend(width.to_be_bytes());
        header.extend(height.to_be_bytes());
        header.extend([8, 0, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &header);
        // One stored (uncompressed) deflate block per the whole picture: a filter byte and the
        // grey pixels of each row.
        let raw: Vec<u8> = (0..height).flat_map(|_| std::iter::once(0u8).chain(std::iter::repeat_n(128u8, width as usize))).collect();
        let mut data = vec![0x78, 0x01, 0x01];
        data.extend((raw.len() as u16).to_le_bytes());
        data.extend((!(raw.len() as u16)).to_le_bytes());
        data.extend(&raw);
        let (mut a, mut b) = (1u32, 0u32);
        for byte in &raw {
            a = (a + *byte as u32) % 65521;
            b = (b + a) % 65521;
        }
        data.extend(((b << 16) | a).to_be_bytes());
        chunk(&mut out, b"IDAT", &data);
        chunk(&mut out, b"IEND", &[]);
        out
    }

    #[test]
    fn the_log_keeps_sends_edits_and_deletes_across_reads() {
        let scratch = Scratch::new("log");
        let mut store = Store::new(&scratch.stash());
        store.load(0.0).unwrap();
        let mut first = Message::new("one", vec![], 10.0);
        let second = Message::new("two", vec![], 20.0);
        store.put(&first).unwrap();
        store.put(&second).unwrap();
        first.text = "one, edited".into();
        first.pinned = true;
        first.edited_at = Some(30.5);
        store.put(&first).unwrap();

        let reread = Store::new(&scratch.stash()).load(0.0).unwrap();
        assert_eq!(texts(&reread), ["one, edited", "two"], "an edit replaces in place; order is by date");
        assert_eq!(reread[0], first, "everything about a message comes back");
        store.delete(&second.id).unwrap();
        store.delete(&second.id).unwrap();
        let after = Store::new(&scratch.stash()).load(0.0).unwrap();
        assert_eq!(after.iter().map(|m| m.id).collect::<Vec<_>>(), [first.id]);

        // Two sent in the same instant keep the order they were sent in.
        let (a, b, c) = (Message::new("a", vec![], 50.0), Message::new("b", vec![], 50.0), Message::new("c", vec![], 50.0));
        for message in [&a, &b, &c] {
            store.put(message).unwrap();
        }
        assert_eq!(texts(&Store::new(&scratch.stash()).load(0.0).unwrap()), ["one, edited", "a", "b", "c"]);
    }

    #[test]
    fn the_log_is_written_in_one_format_and_read_leniently() {
        let scratch = Scratch::new("format");
        let mut store = Store::new(&scratch.stash());
        store.load(0.0).unwrap();
        let id = Uuid::parse_str("0a0b0c0d-0000-4000-8000-000000000001").unwrap();
        let file = Attachment { id, name: "a.png".into(), kind: Kind::Image, byte_count: 3, width: Some(4), height: Some(2) };
        let message = Message {
            id,
            date: REFERENCE_DATE + 1.5,
            text: "see https://x.dev/a".into(),
            attachments: vec![file],
            edited_at: None,
            pinned: false,
        };
        store.put(&message).unwrap();
        let written = std::fs::read_to_string(store.log_path()).unwrap();
        assert_eq!(
            written,
            "{\"put\":{\"attachments\":[{\"byteCount\":3,\"height\":2,\"id\":\"0A0B0C0D-0000-4000-8000-000000000001\",\"kind\":\"image\",\"name\":\"a.png\",\"width\":4}],\"date\":1.5,\"id\":\"0A0B0C0D-0000-4000-8000-000000000001\",\"pinned\":false,\"text\":\"see https://x.dev/a\"}}\n",
            "sorted keys, slashes as they are, dates as seconds since 2001"
        );
        // Whole-number dates, and keys this build does not know.
        let other = "{\"put\":{\"attachments\":[],\"date\":20,\"editedAt\":21,\"id\":\"0A0B0C0D-0000-4000-8000-000000000002\",\"later\":true,\"pinned\":true,\"text\":\"from elsewhere\"}}\n{\"delete\":\"0A0B0C0D-0000-4000-8000-000000000001\"}\nnot json\n{\"put\":{\"text\":\"no id\"}}\n";
        std::fs::write(store.log_path(), format!("{written}{other}")).unwrap();
        let read = Store::new(&scratch.stash()).load(99.0).unwrap();
        assert_eq!(read.len(), 1);
        assert_eq!(
            (read[0].text.as_str(), read[0].date, read[0].edited_at, read[0].pinned),
            ("from elsewhere", REFERENCE_DATE + 20.0, Some(REFERENCE_DATE + 21.0), true)
        );
    }

    #[test]
    fn a_torn_last_line_is_dropped_and_the_next_append_starts_clean() {
        let scratch = Scratch::new("torn");
        let mut store = Store::new(&scratch.stash());
        store.load(0.0).unwrap();
        store.put(&Message::new("kept", vec![], 1.0)).unwrap();
        let mut log = std::fs::OpenOptions::new().append(true).open(store.log_path()).unwrap();
        log.write_all(b"{\"put\":{\"id\":").unwrap(); // a crash mid-write
        drop(log);

        let mut fresh = Store::new(&scratch.stash());
        assert_eq!(texts(&fresh.load(0.0).unwrap()), ["kept"]);
        fresh.put(&Message::new("after", vec![], 2.0)).unwrap();
        assert_eq!(
            texts(&Store::new(&scratch.stash()).load(0.0).unwrap()),
            ["kept", "after"],
            "the torn line was cut away, not glued to the next one"
        );

        // A log that is one torn line and nothing else.
        std::fs::write(fresh.log_path(), b"{\"put\"").unwrap();
        assert!(Store::new(&scratch.stash()).load(0.0).unwrap().is_empty());
        assert_eq!(std::fs::read(fresh.log_path()).unwrap(), b"");
    }

    #[test]
    fn edits_do_not_grow_the_log_without_bound() {
        let scratch = Scratch::new("compact");
        let mut store = Store::new(&scratch.stash());
        store.load(0.0).unwrap();
        let mut message = Message::new("v0", vec![], 1.0);
        for n in 1..=300 {
            message.text = format!("v{n}");
            store.put(&message).unwrap();
        }
        let lines = std::fs::read_to_string(store.log_path()).unwrap().lines().count();
        assert!(lines < 130, "compaction keeps superseded lines from outnumbering live ones for long: {lines}");
        assert_eq!(texts(&Store::new(&scratch.stash()).load(0.0).unwrap()), ["v300"]);
    }

    #[test]
    fn files_are_copied_in_described_and_swept_when_nothing_keeps_them() {
        let scratch = Scratch::new("files");
        let mut store = Store::new(&scratch.stash());
        store.load(0.0).unwrap();

        let picture = scratch.0.join("shot.png");
        std::fs::write(&picture, png(40, 20)).unwrap();
        let image = store.import_item(&picture).unwrap();
        assert_eq!((image.kind, image.width, image.height), (Kind::Image, Some(40), Some(20)));
        assert!(store.path_of(&image).exists());
        assert_eq!(store.path_of(&image).file_name().unwrap(), "shot.png", "it keeps its own name, for dragging back out");

        let notes = scratch.0.join(".env.local");
        std::fs::write(&notes, "A=1").unwrap();
        let file = store.import_item(&notes).unwrap();
        assert_eq!((file.kind, file.name.as_str(), file.byte_count), (Kind::File, ".env.local", 3), "a dotfile keeps its dot");

        let project = scratch.0.join("project");
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::write(project.join("a.txt"), "x").unwrap();
        std::fs::write(project.join("src/b.txt"), "yz").unwrap();
        let kept = store.import_item(&project).unwrap();
        assert_eq!((kept.kind, kept.byte_count), (Kind::Folder, 3));
        assert_eq!(std::fs::read_to_string(store.path_of(&kept).join("src/b.txt")).unwrap(), "yz");

        let pasted = store.import_data(&png(3, 5), "a/b:c.png").unwrap();
        assert_eq!((pasted.kind, pasted.name.as_str(), pasted.width, pasted.height), (Kind::Image, "a-b-c.png", Some(3), Some(5)));
        store.discard(&pasted);
        assert!(!store.path_of(&pasted).exists());
        assert_eq!(store.import_item(&scratch.0.join("gone.txt")).unwrap_err(), "gone.txt is not there any more.");

        // While the app runs, a draft's files are not swept by a reload.
        store.load(0.0).unwrap();
        assert!(store.path_of(&file).exists());

        store.put(&Message::new("", vec![image.clone()], 1.0)).unwrap();
        // A new session: the draft's files were never sent, so nothing keeps them.
        let stray = store.files_directory().join("not-an-id");
        std::fs::create_dir_all(&stray).unwrap();
        let read = Store::new(&scratch.stash()).load(0.0).unwrap();
        assert!(store.path_of(&image).exists(), "a sent file stays");
        assert!(!store.path_of(&file).exists(), "a draft's file nobody sent is swept");
        assert!(!store.path_of(&kept).exists());
        assert!(stray.exists(), "only folders named as an id are the stash's to remove");

        let mut session = Store::new(&scratch.stash());
        session.load(0.0).unwrap();
        session.delete(&read[0].id).unwrap();
        assert!(!store.path_of(&image).exists(), "deleting a message deletes the copies it kept");
        assert!(picture.exists(), "and never the original");
    }

    #[test]
    fn names_stay_one_component_and_pictures_are_told_from_the_rest() {
        assert_eq!(safe_name("a/b:c.txt"), "a-b-c.txt");
        assert_eq!(safe_name(".."), "file");
        assert_eq!(safe_name("  "), "file");
        assert_eq!(safe_name(&"x".repeat(300)).len(), 200);
        assert!(
            looks_like_image(b"\x89PNG\r\n\x1a\n") && looks_like_image(b"\0\0\0\x18ftypheic") && looks_like_image(b"RIFF\0\0\0\0WEBPVP8 ")
        );
        assert!(!looks_like_image(b"%PDF-1.7") && !looks_like_image(b"hello") && !looks_like_image(b""));

        // A JPEG header with an EXIF orientation of 6 (turned a quarter), in both byte orders.
        let exif = |little: bool| {
            let mut tiff: Vec<u8> = if little { b"II*\0\x08\0\0\0\x01\0".to_vec() } else { b"MM\0*\0\0\0\x08\0\x01".to_vec() };
            tiff.extend(if little { [0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0] } else { [0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0] });
            let mut body = b"Exif\0\0".to_vec();
            body.extend(tiff);
            let mut out = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0, 0xFF, 0xE1];
            out.extend(((body.len() + 2) as u16).to_be_bytes());
            out.extend(body);
            out
        };
        assert_eq!((exif_orientation(&exif(true)), exif_orientation(&exif(false))), (Some(6), Some(6)));
        assert_eq!(exif_orientation(&png(1, 1)), None);
        assert_eq!(exif_orientation(&[0xFF, 0xD8, 0xFF, 0xDA, 0, 2]), None);
        assert_eq!(exif_orientation(&[0xFF, 0xD8, 0xFF, 0xE1, 0xFF]), None, "a header cut short is not read past its end");
        let name = pasted_image_name(1_780_000_000.0);
        assert!(
            name.starts_with("Pasted image 2026-05-2")
                && name.ends_with(".png")
                && name.len() == "Pasted image 2026-05-28 at 20.26.40.png".len(),
            "{name}"
        );
    }

    #[test]
    fn sending_editing_and_deleting_reach_the_disk_in_order() {
        let scratch = Scratch::new("model");
        let mut stash = Stash::new(&scratch.stash());
        stash.load_if_needed(0.0);
        assert!(stash.loaded && !stash.can_send() && !stash.send(1.0));
        stash.draft = "  \n".into();
        assert!(!stash.can_send());

        stash.draft = "\nfirst  \n".into();
        assert!(stash.send(1.0));
        assert_eq!((stash.draft.as_str(), texts(&stash.messages)), ("", vec!["first  "]), "the lines around it go, the spaces stay");
        stash.draft = "second".into();
        stash.send(2.0);
        let (first, second) = (stash.messages[0].id, stash.messages[1].id);

        stash.edit(&first, "first, edited\n", 3.0);
        assert_eq!((stash.messages[0].text.as_str(), stash.messages[0].edited_at), ("first, edited", Some(3.0)));
        stash.edit(&first, "first, edited", 4.0);
        assert_eq!(stash.messages[0].edited_at, Some(3.0), "an edit that changes nothing is not one");
        stash.set_pinned(&second, true);
        stash.set_pinned(&second, true);
        assert!(
            stash.messages[1].pinned
                && stash.messages[1].matches(" SEC ")
                && !stash.messages[1].matches("first")
                && stash.messages[1].matches("")
        );

        let mut again = Stash::new(&scratch.stash());
        again.reload(0.0);
        assert_eq!(again.messages, stash.messages);

        // An edit that empties a message with no files deletes it; one with files keeps them.
        stash.edit(&second, "  ", 5.0);
        assert_eq!(texts(&stash.messages), ["first, edited"]);
        let note = scratch.0.join("note.txt");
        std::fs::write(&note, "hello").unwrap();
        stash.attach(&[note.clone(), scratch.0.join("missing.txt")]);
        assert_eq!(stash.error_message.as_deref(), Some("missing.txt is not there any more."));
        stash.attach_data(b"bytes", "clip.bin");
        assert_eq!(stash.draft_attachments.len(), 2);
        let dropped = stash.draft_attachments[1].clone();
        stash.remove_draft_attachment(&dropped);
        assert!(stash.can_send() && !stash.path_of(&dropped).exists());
        assert!(stash.send(6.0));
        let with_file = stash.messages[1].clone();
        assert_eq!((with_file.text.as_str(), with_file.attachments.len(), with_file.matches("NOTE")), ("", 1, true));
        stash.edit(&with_file.id, "", 7.0);
        assert_eq!(stash.messages.len(), 2, "it has a file: it stays");

        assert!(stash.stash_files(std::slice::from_ref(&note), 8.0));
        assert!(!stash.stash_files(&[scratch.0.join("missing.txt")], 9.0));
        stash.delete(&first);
        again.reload(0.0);
        assert_eq!(again.messages, stash.messages);
        assert_eq!(again.messages.len(), 2);
        assert_eq!(again.error_message, None);
        assert_eq!(std::fs::read_to_string(again.path_of(&again.messages[1].attachments[0])).unwrap(), "hello");
    }
}

/// The letters on the stash's avatar: the first of the name's first two words; a question mark for no name.
pub fn initials(name: &str) -> String {
    let letters: String = name.split_whitespace().take(2).filter_map(|word| word.chars().next()).collect();
    if letters.is_empty() {
        "?".to_string()
    } else {
        letters.to_uppercase()
    }
}

#[cfg(test)]
mod initials_tests {
    use super::initials;

    #[test]
    fn the_first_letters_of_two_words() {
        assert_eq!(initials("Ada Byron Lovelace"), "AB");
        assert_eq!(initials("  grace  "), "G");
        assert_eq!(initials("élan vital"), "ÉV");
        assert_eq!(initials(""), "?");
    }
}

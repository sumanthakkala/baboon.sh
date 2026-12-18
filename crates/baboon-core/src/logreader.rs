//! What a session's log says about it as a whole — how often its context was compacted, how
//! full the context is, what it has spent since it began, the model and reasoning effort in use
//! — read the append-aware way, so a scan every two seconds costs one `stat` per log and a look
//! at what was written since.
//!
//! The whole file is read once, when first seen; after that only the bytes appended, from the
//! end of the last complete line. The inode and size are the identity: a smaller file, or
//! another inode under the same path, is read again from the start. Every line is checked for a
//! few marker byte strings (the filter that makes a 300 MB log affordable) and decoded only
//! when one is there:
//!
//!  - a **counting** marker (a compaction) is decoded and tallied on the spot;
//!  - a **latest** marker (the record that carries the context usage, model and effort) is only
//!    remembered — the last such line of the pass is decoded once, at the end, since only the
//!    newest one matters. A first sight of a log with a thousand replies decodes one.
//!
//! The spend is the exception that proves the rule: every call ever made has to be added up,
//! and that is still not a decode. The same marker match hands the line to `jsonbytes`, which
//! lifts four numbers and an id out of the bytes where they lie.
//!
//! What each harness writes:
//!
//!  - **Claude Code**: a `system` record of subtype `compact_boundary` per compaction, with
//!    `compactMetadata`, and — since long before that record existed — the summary as a `user`
//!    message flagged `isCompactSummary` (the count is the larger tally, so old and new logs
//!    agree). Every `assistant` record carries the model, the session's reasoning `effort`, and
//!    `message.usage`. One API call is written as one record per content block, each repeating
//!    that usage, so the spend counts a call once by its `requestId`. The window is not
//!    recorded; `spend::assumed_window` supplies it.
//!  - **Codex**: a `compacted` record per compaction; a `token_count` event after every call
//!    with the call's usage, the running total and `model_context_window`; a `turn_context`
//!    record per turn with the model and `effort`; in newer versions a `token_usage_record` per
//!    response.
//!  - **Droid**: no compaction, usage or effort records the app knows; nothing is read.

use crate::jsonbytes::{self as bytes, search};
use crate::pricing::Tokens;
use crate::process::Provider;
use crate::spend::{assumed_window, CompactionRecord, ContextUsage, SessionContext, SessionSpend, SessionTotals, SpendShare};
use crate::time::parse_iso;
use serde_json::Value;
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tally {
    pub compactions: i64,
    /// Seconds since 1970.
    pub last_compaction: Option<f64>,
    pub last_compaction_record: Option<CompactionRecord>,
    /// The highest context a compaction reported, a floor for the window.
    pub compaction_ceiling: Option<i64>,
    pub usage: Option<ContextUsage>,
    /// The window the harness reported, when it does.
    pub window: Option<i64>,
    pub totals: Option<SessionTotals>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Every call the log records, added up — the ones a compaction folded away included.
    pub spend: SessionSpend,

    // The identity of what has been read, so the next read starts where this one stopped.
    pub inode: u64,
    pub size: u64,
    /// Bytes consumed: the end of the last complete line.
    pub offset: u64,
    boundaries: i64,
    summaries: i64,

    // What the spend has to carry from one pass to the next, since a call can be written across
    // an append boundary.
    /// The last few calls counted, by request id: a call is several records and each of them
    /// repeats the call's usage, so a short memory of what was just counted is enough to count
    /// it once. Eight, so several subagents writing into one log at the same time still find
    /// their own previous record.
    recent_requests: Vec<u64>,
    /// Codex's running counter as the last event left it, for the increase the next one adds.
    codex_totals: Option<RunningTotals>,
    /// Codex says what it spent two ways, and they do not always agree, so both are kept and
    /// the better one is published at the end of each pass. `counter_spend` is what the running
    /// counter added up to; `response_spend` is the sum of the per-response records, which is
    /// what the session really spent.
    counter_spend: SpendShare,
    response_spend: SpendShare,
    /// The model the latest turn named, for pricing calls as they are read. Claude Code writes
    /// the model on the call itself; Codex writes it in a record of its own, before the turn.
    turn_model: Option<String>,
    /// When the log itself was created, in seconds since 1970, and whether a record written
    /// after that has been seen. Together they tell an inherited prefix — the history a resumed
    /// session copies out of the session it continues — from the session's own work.
    pub created_at: i64,
    pub saw_own_record: bool,
}

/// Codex's running token counter at one `token_count` event. It only grows, until a session
/// restarts it; the spend is what each event adds to the one before it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct RunningTotals {
    input: i64,
    cached: i64,
    cache_write: i64,
    output: i64,
    reasoning: i64,
}

impl RunningTotals {
    /// What the counter is measured by. The cached and written parts are inside `input`.
    fn total(&self) -> i64 {
        self.input + self.output
    }

    fn subtracting(&self, other: &RunningTotals) -> RunningTotals {
        RunningTotals {
            input: (self.input - other.input).max(0),
            cached: (self.cached - other.cached).max(0),
            cache_write: (self.cache_write - other.cache_write).max(0),
            output: (self.output - other.output).max(0),
            reasoning: (self.reasoning - other.reasoning).max(0),
        }
    }

    /// Split the way the app bills them: `input` is the uncached, unwritten part only.
    fn tokens(&self) -> Tokens {
        Tokens {
            input: (self.input - self.cached - self.cache_write).max(0),
            cache_read: self.cached,
            cache_write: self.cache_write,
            output: self.output,
            reasoning: self.reasoning,
        }
    }
}

type Object = serde_json::Map<String, Value>;

struct Counting {
    needle: &'static [u8],
    /// Tallies the record when it is the real thing; false when the marker was a false hit.
    count: fn(&Object, &mut Tally) -> bool,
}

struct Latest {
    needle: &'static [u8],
    /// Lines carrying any of these are not candidates (a subagent's side chain, a synthetic record).
    excluding: &'static [&'static [u8]],
    /// Adds what the line spent to the tally, from its bytes, without decoding it. Called for
    /// every line carrying the needle, in the order they were written — the ones `excluding`
    /// keeps out of the context reading included, since a subagent's call is not this session's
    /// context but is certainly its spend.
    spend: Option<fn(&[u8], &mut Tally)>,
    /// Applies the record; false when it was not the real thing after all.
    apply: fn(&Object, &mut Tally) -> bool,
}

/// A marker that is only ever a spend: no context reading hangs off it.
struct Spending {
    needle: &'static [u8],
    add: fn(&[u8], &mut Tally),
}

struct Plan {
    counting: &'static [Counting],
    latest: &'static [Latest],
    spending: &'static [Spending],
    /// Run at the end of every pass, for a harness that records the same thing twice and has to
    /// be asked which telling to believe.
    resolve: Option<fn(&mut Tally)>,
}

// MARK: The bytes each harness's numbers lie behind

mod claude {
    pub const ASSISTANT: &[u8] = b"\"type\":\"assistant\"";
    pub const SYNTHETIC: &[u8] = b"\"model\":\"<synthetic>\"";
    pub const SIDECHAIN: &[u8] = b"\"isSidechain\":true";
    pub const CACHE_READ: &[u8] = b"\"cache_read_input_tokens\":";
    pub const INPUT: &[u8] = b"\"input_tokens\":";
    pub const CACHE_CREATION: &[u8] = b"\"cache_creation_input_tokens\":";
    pub const OUTPUT: &[u8] = b"\"output_tokens\":";
    pub const THINKING: &[u8] = b"\"thinking_tokens\":";
    pub const HOUR_CACHE: &[u8] = b"\"ephemeral_1h_input_tokens\":";
    pub const MODEL: &[u8] = b"\"model\":\"";
    pub const REQUEST_ID: &[u8] = b"\"requestId\":\"";
    pub const MESSAGE_ID: &[u8] = b"\"id\":\"msg_";
    pub const TIMESTAMP: &[u8] = b"\"timestamp\":\"";
    /// The usage object's numbers all lie within a couple of hundred bytes of the cache-read
    /// key the line was found by, and the window is what keeps a tool call's arguments from
    /// being read as a reply's usage. Measured over every log on the author's Mac: 67 bytes
    /// back to the first sibling key, 216 forward to the last.
    pub const BACK: isize = 256;
    pub const FORWARD: isize = 768;
    /// How far before its log's own creation a record may be stamped and still be taken as
    /// written into it as it happened. A session is resumed minutes or hours after the one it
    /// continues stopped, never a minute; the slack is there for a clock, not for a gap.
    pub const CLOCK_SLACK: i64 = 60;
}

mod codex {
    pub const TOKEN_COUNT: &[u8] = b"\"type\":\"token_count\"";
    pub const TURN_CONTEXT: &[u8] = b"\"type\":\"turn_context\"";
    pub const RUNNING_TOTALS: &[u8] = b"\"total_token_usage\":{";
    pub const CALL_TOTALS: &[u8] = b"\"last_token_usage\":{";
    pub const INPUT: &[u8] = b"\"input_tokens\":";
    pub const CACHED: &[u8] = b"\"cached_input_tokens\":";
    pub const CACHE_WRITE: &[u8] = b"\"cache_write_input_tokens\":";
    pub const OUTPUT: &[u8] = b"\"output_tokens\":";
    pub const REASONING: &[u8] = b"\"reasoning_output_tokens\":";
    pub const MODEL: &[u8] = b"\"model\":\"";
    pub const USAGE_RECORD: &[u8] = b"\"type\":\"token_usage_record\"";
    /// The record's own call. Its two running totals are `turn_token_usage` and
    /// `thread_token_usage`, and neither matches this needle: the byte before `usage` there is
    /// an underscore, not the quote a key opens with.
    pub const CALL_USAGE: &[u8] = b"\"usage\":{";
    pub const RESPONSE_ID: &[u8] = b"\"response_id\":\"";
}

fn remember(tally: &mut Tally, call: u64) {
    tally.recent_requests.push(call);
    if tally.recent_requests.len() > 8 {
        tally.recent_requests.remove(0);
    }
}

// MARK: What one line spent

/// Claude Code: one reply record. The call is counted once — the several records of one call
/// each repeat its usage — and lands in the share it belongs to: a subagent's side chain in
/// `subagents`, a record older than the log file itself in `carried`, everything else in `own`.
fn claude_spend(line: &[u8], tally: &mut Tally) {
    let whole = bytes::whole(line);
    // A locally synthesised record (an interruption's notice) never reached the API; a line
    // that is not an assistant record never had usage of its own.
    if bytes::find(line, claude::ASSISTANT, whole.clone()).is_none() || bytes::find(line, claude::SYNTHETIC, whole.clone()).is_some() {
        return;
    }
    let Some(anchor) = bytes::find(line, claude::CACHE_READ, whole.clone()) else { return };
    let Some(call) = bytes::digest(line, &[claude::REQUEST_ID, claude::MESSAGE_ID], whole.clone()) else { return };
    if tally.recent_requests.contains(&call) {
        return;
    }
    let window = (anchor as isize - claude::BACK)..(anchor as isize + claude::FORWARD);
    let read = |key: &[u8]| bytes::int(line, key, window.clone()).unwrap_or(0);
    let (input, cache_write, cache_read, output) =
        (read(claude::INPUT), read(claude::CACHE_CREATION), read(claude::CACHE_READ), read(claude::OUTPUT));
    if input + cache_write + cache_read + output <= 0 {
        return;
    }
    remember(tally, call);

    let tokens = Tokens { input, cache_read, cache_write, output, reasoning: read(claude::THINKING) };
    let hour_cache = read(claude::HOUR_CACHE);
    let model = bytes::string(line, claude::MODEL, whole.clone(), 64);
    let model = model.as_deref();

    // A subagent's call is a subagent's call whenever it was written; only the session's own
    // chain can have been inherited, since only the session's own chain is copied forward.
    if bytes::find(line, claude::SIDECHAIN, whole.clone()).is_some() {
        tally.spend.subagents.record(tokens, model, hour_cache);
        return;
    }
    if !tally.saw_own_record && tally.created_at > 0 {
        if let Some(written) = bytes::seconds(line, claude::TIMESTAMP, whole) {
            if written < tally.created_at - claude::CLOCK_SLACK {
                tally.spend.carried.record(tokens, model, hour_cache);
                return;
            }
        }
    }
    tally.saw_own_record = true;
    tally.spend.own.record(tokens, model, hour_cache);
}

/// One of the counters inside a Codex record. Each holds numbers only, so the first closing
/// brace after the key ends the object — and bounds every number read from it.
fn codex_totals(line: &[u8], key: &[u8], range: Range<isize>) -> Option<RunningTotals> {
    let anchor = bytes::find(line, key, range.clone())?;
    let end = bytes::find(line, b"}", (anchor + key.len()) as isize..range.end)?;
    let object = anchor as isize..end as isize;
    let read = |key: &[u8]| bytes::int(line, key, object.clone()).unwrap_or(0);
    Some(RunningTotals {
        input: read(codex::INPUT),
        cached: read(codex::CACHED),
        cache_write: read(codex::CACHE_WRITE),
        output: read(codex::OUTPUT),
        reasoning: read(codex::REASONING),
    })
}

/// Codex: one `token_count` event. The running counter is the truth — what it adds over the
/// event before it is what the call spent — which keeps the sum right when the counter is
/// restarted (a compaction, a resumed rollout), where the event's own `last_token_usage` is the
/// only honest figure left. At the first event, whatever the counter already holds beyond that
/// call is a history the session was forked from: spent once, elsewhere.
fn codex_spend(line: &[u8], tally: &mut Tally) {
    let whole = bytes::whole(line);
    let Some(totals) = codex_totals(line, codex::RUNNING_TOTALS, whole.clone()) else { return };
    let call = codex_totals(line, codex::CALL_TOTALS, whole).unwrap_or_default();
    let model = tally.turn_model.clone();
    let spent = match tally.codex_totals {
        Some(previous) if totals.total() >= previous.total() => totals.subtracting(&previous),
        Some(_) => call,
        None => {
            // The first event: its counter holds this call and, in a forked session, everything
            // the session it was forked from had spent. Whatever is not this call is inherited.
            let inherited = totals.subtracting(&call);
            if inherited.total() > 0 {
                tally.spend.carried.record(inherited.tokens(), model.as_deref(), 0);
                call
            } else {
                totals
            }
        }
    };
    tally.codex_totals = Some(totals);
    if spent.total() <= 0 {
        return;
    }
    tally.saw_own_record = true;
    tally.counter_spend.record(spent.tokens(), model.as_deref(), 0);
}

/// Codex: one `token_usage_record`, the newer shape — one record per response, carrying exactly
/// what that call cost. Preferred over the running counter wherever it appears, because in
/// newer Codex `total_token_usage` restarts at a turn, and the increase-over-the-last-event
/// rule then reads a two-turn session as one turn.
fn codex_response_spend(line: &[u8], tally: &mut Tally) {
    let whole = bytes::whole(line);
    // A record is written once, but a ring costs nothing and a repeat must not count twice. The
    // usage is checked first: a record without one says nothing and is not remembered.
    let Some(usage) = codex_totals(line, codex::CALL_USAGE, whole.clone()) else { return };
    if let Some(response) = bytes::digest(line, &[codex::RESPONSE_ID], whole) {
        if tally.recent_requests.contains(&response) {
            return;
        }
        remember(tally, response);
    }
    if usage.total() <= 0 {
        return;
    }
    tally.saw_own_record = true;
    let model = tally.turn_model.clone();
    tally.response_spend.record(usage.tokens(), model.as_deref(), 0);
}

fn codex_turn_model(line: &[u8], tally: &mut Tally) {
    if let Some(model) = bytes::string(line, codex::MODEL, bytes::whole(line), 64) {
        tally.turn_model = Some(model);
    }
}

// MARK: What a decoded record says

/// A count as Foundation reads one: any JSON number, truncated.
fn int(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(number) => number.as_i64().or_else(|| number.as_f64().map(|f| f as i64)),
        Value::Bool(flag) => Some(i64::from(*flag)),
        _ => None,
    }
}

fn text<'a>(object: &'a Object, key: &str) -> Option<&'a str> {
    object.get(key).and_then(Value::as_str).filter(|t| !t.is_empty())
}

fn stamp(record: &Object) -> Option<f64> {
    record.get("timestamp").and_then(Value::as_str).and_then(parse_iso)
}

fn claude_boundary(record: &Object, tally: &mut Tally) -> bool {
    if record.get("type").and_then(Value::as_str) != Some("system")
        || record.get("subtype").and_then(Value::as_str) != Some("compact_boundary")
    {
        return false;
    }
    tally.boundaries += 1;
    let meta = record.get("compactMetadata").and_then(Value::as_object);
    let before = meta.and_then(|m| int(m.get("preTokens")));
    tally.last_compaction_record = Some(CompactionRecord {
        trigger: meta.and_then(|m| m.get("trigger")).and_then(Value::as_str).map(str::to_string),
        before,
        after: meta.and_then(|m| int(m.get("postTokens"))),
        dropped_so_far: meta.and_then(|m| int(m.get("cumulativeDroppedTokens"))),
    });
    if let Some(before) = before {
        tally.compaction_ceiling = Some(tally.compaction_ceiling.unwrap_or(0).max(before));
    }
    true
}

fn claude_summary(record: &Object, tally: &mut Tally) -> bool {
    if record.get("type").and_then(Value::as_str) != Some("user") || record.get("isCompactSummary").and_then(Value::as_bool) != Some(true) {
        return false;
    }
    tally.summaries += 1;
    true
}

fn claude_latest(record: &Object, tally: &mut Tally) -> bool {
    if record.get("type").and_then(Value::as_str) != Some("assistant") || record.get("isSidechain").and_then(Value::as_bool) == Some(true) {
        return false;
    }
    let Some(message) = record.get("message").and_then(Value::as_object) else { return false };
    let model = text(message, "model");
    if model == Some("<synthetic>") {
        return false;
    }
    if let Some(model) = model {
        tally.model = Some(model.to_string());
    }
    let effort = record.get("effort").and_then(Value::as_str).or_else(|| record.get("perTurnEffort").and_then(Value::as_str));
    if let Some(effort) = effort.filter(|e| !e.is_empty()) {
        tally.effort = Some(effort.to_string());
    }
    let Some(usage) = message.get("usage").and_then(Value::as_object) else { return true };
    let count = |key: &str| int(usage.get(key)).unwrap_or(0);
    let (input, creation, read, output) =
        (count("input_tokens"), count("cache_creation_input_tokens"), count("cache_read_input_tokens"), count("output_tokens"));
    let thinking = int(usage.get("output_tokens_details").and_then(Value::as_object).and_then(|d| d.get("thinking_tokens"))).unwrap_or(0);
    let used = input + creation + read;
    if used <= 0 {
        return false;
    }
    tally.usage = Some(ContextUsage { used, input, cached: read, cache_creation: creation, output, thinking, at: stamp(record) });
    true
}

fn codex_compacted(record: &Object, tally: &mut Tally) -> bool {
    if record.get("type").and_then(Value::as_str) != Some("compacted") {
        return false;
    }
    tally.boundaries += 1;
    true
}

fn codex_token_count(record: &Object, tally: &mut Tally) -> bool {
    if record.get("type").and_then(Value::as_str) != Some("event_msg") {
        return false;
    }
    let Some(payload) = record.get("payload").and_then(Value::as_object) else { return false };
    if payload.get("type").and_then(Value::as_str) != Some("token_count") {
        return false;
    }
    let Some(info) = payload.get("info").and_then(Value::as_object) else { return false };
    if let Some(window) = int(info.get("model_context_window")).filter(|w| *w > 0) {
        tally.window = Some(window);
    }
    if let Some(last) = info.get("last_token_usage").and_then(Value::as_object) {
        let count = |key: &str| int(last.get(key)).unwrap_or(0);
        let (input, cached, output, reasoning) =
            (count("input_tokens"), count("cached_input_tokens"), count("output_tokens"), count("reasoning_output_tokens"));
        // The context is what the model was given: `input_tokens`, which already includes the
        // cached part. The reply is kept apart, as for Claude Code.
        if input > 0 {
            tally.usage = Some(ContextUsage {
                used: input,
                input: (input - cached).max(0),
                cached,
                cache_creation: 0,
                output,
                thinking: reasoning,
                at: stamp(record),
            });
        }
    }
    if let Some(total) = info.get("total_token_usage").and_then(Value::as_object) {
        let count = |key: &str| int(total.get(key)).unwrap_or(0);
        tally.totals = Some(SessionTotals {
            input: count("input_tokens"),
            cached: count("cached_input_tokens"),
            output: count("output_tokens"),
            reasoning: count("reasoning_output_tokens"),
            total: count("total_tokens"),
        });
    }
    true
}

fn codex_turn_context(record: &Object, tally: &mut Tally) -> bool {
    if record.get("type").and_then(Value::as_str) != Some("turn_context") {
        return false;
    }
    let Some(payload) = record.get("payload").and_then(Value::as_object) else { return false };
    if let Some(model) = text(payload, "model") {
        tally.model = Some(model.to_string());
    }
    if let Some(effort) = text(payload, "effort") {
        tally.effort = Some(effort.to_string());
    }
    true
}

/// The per-response records when the rollout has them, the running counter when it is all
/// there is (every Codex before September 2026).
fn codex_resolve(tally: &mut Tally) {
    tally.spend.own = if tally.response_spend.requests > 0 { tally.response_spend } else { tally.counter_spend };
}

static CLAUDE: Plan = Plan {
    counting: &[
        Counting { needle: b"\"compact_boundary\"", count: claude_boundary },
        Counting { needle: b"\"isCompactSummary\":true", count: claude_summary },
    ],
    // A subagent's call is its own context, not this session's; a synthetic record (an
    // interruption) carries no model call. Neither is a candidate — and both are still handed to
    // the spend, which counts the one and not the other.
    latest: &[Latest {
        needle: claude::CACHE_READ,
        excluding: &[claude::SIDECHAIN, claude::SYNTHETIC],
        spend: Some(claude_spend),
        apply: claude_latest,
    }],
    spending: &[],
    resolve: None,
};

static CODEX: Plan = Plan {
    counting: &[Counting { needle: b"\"type\":\"compacted\"", count: codex_compacted }],
    latest: &[
        Latest { needle: codex::TOKEN_COUNT, excluding: &[], spend: Some(codex_spend), apply: codex_token_count },
        // The turn's model is read as the line goes past, so the calls that follow it are priced
        // with the model that made them, and once more at the end for the session.
        Latest { needle: codex::TURN_CONTEXT, excluding: &[], spend: Some(codex_turn_model), apply: codex_turn_context },
    ],
    spending: &[Spending { needle: codex::USAGE_RECORD, add: codex_response_spend }],
    resolve: Some(codex_resolve),
};

fn plan(provider: Provider) -> Option<&'static Plan> {
    match provider {
        Provider::ClaudeCode => Some(&CLAUDE),
        Provider::Codex => Some(&CODEX),
        Provider::Droid | Provider::Crush => None,
    }
}

fn decode(line: &[u8]) -> Option<Object> {
    match serde_json::from_slice::<Value>(line).ok()? {
        Value::Object(object) => Some(object),
        _ => None,
    }
}

/// Tallies the complete lines at the front of `pending`, remembers the last two lines of each
/// "latest" kind, drops what it consumed and returns how many bytes that was. A trailing partial
/// line stays for the next chunk.
fn consume(pending: &mut Vec<u8>, plan: &Plan, tally: &mut Tally, latest: &mut [Vec<Vec<u8>>]) -> usize {
    let mut last_ranges: Vec<Vec<Range<usize>>> = vec![Vec::new(); plan.latest.len()];
    let mut offset = 0;
    while offset < pending.len() {
        let Some(length) = pending[offset..].iter().position(|b| *b == b'\n') else { break };
        if length > 1 {
            let line = &pending[offset..offset + length];
            for marker in plan.counting {
                if search(line, marker.needle).is_none() {
                    continue;
                }
                let Some(record) = decode(line) else { continue };
                if !(marker.count)(&record, tally) {
                    continue;
                }
                if let Some(date) = stamp(&record) {
                    tally.last_compaction = Some(tally.last_compaction.map_or(date, |known| known.max(date)));
                }
                break;
            }
            for marker in plan.spending {
                if search(line, marker.needle).is_some() {
                    (marker.add)(line, tally);
                }
            }
            for (index, marker) in plan.latest.iter().enumerate() {
                if search(line, marker.needle).is_none() {
                    continue;
                }
                // The spend is added as the line goes past, in the order it was written; only
                // the context reading waits for the end of the pass.
                if let Some(spend) = marker.spend {
                    spend(line, tally);
                }
                if marker.excluding.iter().any(|needle| search(line, needle).is_some()) {
                    continue;
                }
                let ranges = &mut last_ranges[index];
                if ranges.len() == 2 {
                    ranges.remove(0);
                }
                ranges.push(offset..offset + length);
            }
        }
        offset += length + 1;
    }
    // Copies per kind per chunk, never per hit: the last two lines of each kind seen so far.
    for (index, ranges) in last_ranges.into_iter().enumerate() {
        for range in ranges {
            latest[index].push(pending[range].to_vec());
        }
        let extra = latest[index].len().saturating_sub(2);
        latest[index].drain(..extra);
    }
    pending.drain(..offset);
    offset
}

/// The tally for `file`, brought up to date from `previous` (the last tally for the same path)
/// by reading only what was appended, or from nothing when the file is new, replaced or shorter
/// than what was read.
pub fn tally(file: &Path, provider: Provider, previous: Option<&Tally>) -> Tally {
    let Some(plan) = plan(provider) else { return Tally::default() };
    let Some(info) = std::fs::metadata(file).ok().filter(|m| m.is_file()) else { return previous.cloned().unwrap_or_default() };
    let (inode, size) = (info.ino(), info.size());
    let mut tally = match previous {
        Some(previous) if previous.inode == inode && size >= previous.offset => {
            if size == previous.size {
                return previous.clone();
            }
            previous.clone()
        }
        _ => Tally { inode, created_at: info.created().map(|t| crate::time::seconds_of(t) as i64).unwrap_or(0), ..Tally::default() },
    };
    tally.size = size;
    if size <= tally.offset {
        return tally;
    }
    let Ok(mut handle) = std::fs::File::open(file) else { return tally };
    if handle.seek(SeekFrom::Start(tally.offset)).is_err() {
        return tally;
    }

    let mut pending: Vec<u8> = Vec::new();
    let mut latest: Vec<Vec<Vec<u8>>> = vec![Vec::new(); plan.latest.len()];
    let mut chunk = vec![0u8; 4 << 20];
    loop {
        let got = match handle.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(got) => got,
        };
        pending.extend_from_slice(&chunk[..got]);
        let used = consume(&mut pending, plan, &mut tally, &mut latest);
        tally.offset += used as u64;
        if tally.offset + pending.len() as u64 >= size {
            break;
        }
    }
    // The newest line of each kind, decoded once; the one before it only if the newest turns
    // out not to apply.
    for (index, lines) in latest.iter().enumerate() {
        for line in lines.iter().rev() {
            if decode(line).is_some_and(|record| (plan.latest[index].apply)(&record, &mut tally)) {
                break;
            }
        }
    }
    tally.compactions = tally.boundaries.max(tally.summaries);
    if let Some(resolve) = plan.resolve {
        resolve(&mut tally);
    }
    tally.size = size.max(tally.offset);
    tally
}

/// What the tally says the session has spent.
///
/// One correction the reader cannot make on its own, and only for Claude Code, whose logs carry
/// no mark of having been resumed: the reader calls a record older than the log file itself
/// inherited and keeps it out of the total so a pod listing both sessions does not count it
/// twice. When *every* record is older than the file, though, nothing was resumed: the file
/// itself was copied there (a new Mac, a restored backup), and its history is its own.
pub fn spend_of(tally: &Tally, provider: Provider) -> SessionSpend {
    let mut spend = tally.spend;
    if provider == Provider::ClaudeCode && !tally.saw_own_record && !spend.carried.is_empty() {
        spend.own += spend.carried;
        spend.carried = SpendShare::default();
    }
    spend
}

/// The session's context from its tally: the harness's usage with the window it reported, else
/// the one assumed for the model.
pub fn context_of(tally: &Tally, provider: Provider) -> Option<SessionContext> {
    let usage = tally.usage?;
    Some(match tally.window {
        Some(window) => SessionContext { usage, window: Some(window), window_reported: true, totals: tally.totals },
        None => SessionContext {
            usage,
            window: assumed_window(provider, tally.model.as_deref(), tally.compaction_ceiling),
            window_reported: false,
            totals: tally.totals,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    struct Log(std::path::PathBuf);

    impl Log {
        fn new(name: &str) -> Log {
            let path = std::env::temp_dir().join(format!("baboon-log-{}-{name}.jsonl", std::process::id()));
            let _ = std::fs::remove_file(&path);
            std::fs::write(&path, b"").unwrap();
            Log(path)
        }

        fn append(&self, text: &str) {
            let mut file = std::fs::OpenOptions::new().append(true).open(&self.0).unwrap();
            file.write_all(text.as_bytes()).unwrap();
        }

        fn line(&self, text: &str) {
            self.append(&format!("{text}\n"));
        }
    }

    impl Drop for Log {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    /// A stamp after any file this test makes: the record was written into the log as it happened.
    const NOW: &str = "2099-01-01T00:00:00.000Z";
    const LONG_AGO: &str = "2020-01-01T00:00:00.000Z";

    fn reply(request: &str, input: i64, read: i64, output: i64, extra: &str, stamp: &str) -> String {
        format!(
            r#"{{"type":"assistant","timestamp":"{stamp}","requestId":"{request}","effort":"high"{extra},"message":{{"model":"claude-opus-5","id":"msg_{request}","content":[{{"type":"text","text":"it said \"input_tokens\":999"}}],"usage":{{"input_tokens":{input},"cache_creation_input_tokens":20,"cache_read_input_tokens":{read},"output_tokens":{output},"output_tokens_details":{{"thinking_tokens":3}},"cache_creation":{{"ephemeral_1h_input_tokens":20}}}}}}}}"#
        )
    }

    #[test]
    fn claude_counts_a_call_once_and_reads_only_what_was_appended() {
        let log = Log::new("claude");
        // One call written as two records (one per content block), then another call.
        log.line(&reply("req_1", 10, 1_000, 50, "", NOW));
        log.line(&reply("req_1", 10, 1_000, 50, "", NOW));
        log.line(&reply("req_2", 30, 2_000, 70, "", NOW));
        let first = tally(&log.0, Provider::ClaudeCode, None);
        assert_eq!(first.spend.own.requests, 2);
        assert_eq!(first.spend.own.tokens, Tokens { input: 40, cache_read: 3_000, cache_write: 40, output: 120, reasoning: 6 });
        assert!(!first.spend.own.unpriced && first.spend.own.cost_usd > 0.0);
        assert_eq!(first.model.as_deref(), Some("claude-opus-5"));
        assert_eq!(first.effort.as_deref(), Some("high"));
        let usage = first.usage.unwrap();
        assert_eq!(
            (usage.used, usage.input, usage.cached, usage.cache_creation, usage.output, usage.thinking),
            (2_050, 30, 2_000, 20, 70, 3)
        );
        assert_eq!(context_of(&first, Provider::ClaudeCode).unwrap().window, Some(1_000_000));
        assert!(!context_of(&first, Provider::ClaudeCode).unwrap().window_reported);

        // Unchanged: the same tally, nothing read.
        assert_eq!(tally(&log.0, Provider::ClaudeCode, Some(&first)), first);

        // A record still being written is left for the next pass, and then counted once.
        let next = reply("req_3", 5, 100, 9, "", NOW);
        log.append(&next[..40]);
        let partial = tally(&log.0, Provider::ClaudeCode, Some(&first));
        assert_eq!(partial.spend.own.requests, 2);
        assert_eq!(partial.offset, first.offset);
        log.append(&format!("{}\n", &next[40..]));
        let second = tally(&log.0, Provider::ClaudeCode, Some(&partial));
        assert_eq!(second.spend.own.requests, 3);
        assert_eq!(second.usage.unwrap().used, 125);
        // The same call repeated across the append boundary is still one call.
        log.line(&next);
        assert_eq!(tally(&log.0, Provider::ClaudeCode, Some(&second)).spend.own.requests, 3);
    }

    #[test]
    fn claude_keeps_subagents_synthetic_records_and_inherited_history_apart() {
        let log = Log::new("shares");
        log.line(&reply("old_1", 100, 100, 100, "", LONG_AGO));
        log.line(&reply("own_1", 1, 10, 1, "", NOW));
        // Once the session's own work has been seen, an old stamp is no longer inherited.
        log.line(&reply("old_2", 2, 20, 2, "", LONG_AGO));
        log.line(&reply("side_1", 7, 70, 7, r#","isSidechain":true"#, NOW));
        log.line(r#"{"type":"assistant","requestId":"syn","message":{"model":"<synthetic>","usage":{"input_tokens":5,"cache_read_input_tokens":5,"output_tokens":5}}}"#);
        log.line(r#"{"type":"user","message":{"content":"a tool said \"cache_read_input_tokens\":5"},"toolUseResult":{"usage":{"cache_read_input_tokens":9,"input_tokens":9}}}"#);
        let read = tally(&log.0, Provider::ClaudeCode, None);
        assert_eq!(read.spend.carried.requests, 1);
        assert_eq!(read.spend.own.requests, 2);
        assert_eq!(read.spend.subagents.requests, 1);
        assert_eq!(read.spend.total().requests, 3, "carried history is in no total");
        // The context is the session's own last call, not the subagent's that came after it.
        assert_eq!(read.usage.unwrap().used, 2 + 20 + 20);

        // A log whose every record is older than the file was copied there: its history is its own.
        let copied = Log::new("copied");
        copied.line(&reply("a", 100, 100, 100, "", LONG_AGO));
        let read = tally(&copied.0, Provider::ClaudeCode, None);
        assert_eq!((read.spend.carried.requests, read.spend.own.requests), (1, 0));
        let spend = spend_of(&read, Provider::ClaudeCode);
        assert_eq!((spend.carried.requests, spend.own.requests), (0, 1));
    }

    #[test]
    fn compactions_are_the_larger_count_and_raise_the_window() {
        let log = Log::new("compact");
        log.line(r#"{"type":"user","isCompactSummary":true,"timestamp":"2026-09-01T10:00:00.000Z","message":{"content":"summary"}}"#);
        log.line(r#"{"type":"system","subtype":"compact_boundary","timestamp":"2026-09-01T10:00:01.000Z","compactMetadata":{"trigger":"auto","preTokens":450000,"postTokens":20000,"cumulativeDroppedTokens":430000}}"#);
        log.line(r#"{"type":"user","message":{"content":"I typed \"compact_boundary\" myself"}}"#);
        log.line(r#"{"type":"user","isCompactSummary":true,"timestamp":"2026-09-02T10:00:00.000Z","message":{"content":"summary"}}"#);
        log.line(&reply("r", 10, 100, 5, "", NOW).replace("claude-opus-5", "claude-opus-4-5"));
        let read = tally(&log.0, Provider::ClaudeCode, None);
        assert_eq!(read.compactions, 2);
        assert_eq!(read.last_compaction, parse_iso("2026-09-02T10:00:00.000Z"));
        assert_eq!(
            read.last_compaction_record,
            Some(CompactionRecord {
                trigger: Some("auto".into()),
                before: Some(450_000),
                after: Some(20_000),
                dropped_so_far: Some(430_000)
            })
        );
        assert_eq!(context_of(&read, Provider::ClaudeCode).unwrap().window, Some(500_000), "a compaction above the window raises it");
    }

    fn token_count(total_in: i64, total_out: i64, last_in: i64, last_out: i64) -> String {
        format!(
            r#"{{"timestamp":"{NOW}","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{total_in},"cached_input_tokens":0,"output_tokens":{total_out},"reasoning_output_tokens":0,"total_tokens":{}}},"last_token_usage":{{"input_tokens":{last_in},"cached_input_tokens":40,"output_tokens":{last_out},"reasoning_output_tokens":2,"total_tokens":{}}},"model_context_window":272000}}}}}}"#,
            total_in + total_out,
            last_in + last_out
        )
    }

    #[test]
    fn codex_adds_what_the_counter_gains_and_survives_a_restart_and_a_fork() {
        let log = Log::new("codex");
        log.line(r#"{"type":"turn_context","payload":{"model":"gpt-5.5","effort":"xhigh"}}"#);
        // A forked session: the first counter holds 1,000 more than this call.
        log.line(&token_count(1_100, 10, 100, 10));
        log.line(&token_count(1_400, 30, 300, 20));
        // The counter restarts below where it was: the call's own figure is all that is left.
        log.line(&token_count(500, 5, 500, 5));
        log.line(r#"{"type":"compacted","timestamp":"2026-09-01T10:00:00Z","payload":{}}"#);
        let read = tally(&log.0, Provider::Codex, None);
        assert_eq!(read.spend.carried.tokens.total(), 1_000);
        assert_eq!(read.spend.own.requests, 3);
        assert_eq!(read.spend.own.tokens.total(), 110 + 320 + 505);
        assert!(!read.spend.own.unpriced);
        assert_eq!((read.model.as_deref(), read.effort.as_deref(), read.compactions), (Some("gpt-5.5"), Some("xhigh"), 1));
        let context = context_of(&read, Provider::Codex).unwrap();
        assert_eq!(
            (context.usage.used, context.usage.input, context.usage.cached, context.window, context.window_reported),
            (500, 460, 40, Some(272_000), true)
        );
        assert_eq!(context.totals.unwrap().total, 505);
        // Codex says for itself what was inherited; nothing is folded back.
        assert_eq!(spend_of(&read, Provider::Codex).carried.tokens.total(), 1_000);
    }

    #[test]
    fn codex_prefers_its_per_response_records_to_a_counter_that_restarts_each_turn() {
        let log = Log::new("codex-records");
        let record = |id: &str, input: i64, output: i64| {
            format!(
                r#"{{"type":"event_msg","payload":{{"type":"token_usage_record","response_id":"{id}","usage":{{"input_tokens":{input},"cached_input_tokens":10,"output_tokens":{output}}},"turn_token_usage":{{"input_tokens":9999,"output_tokens":9999}},"thread_token_usage":{{"input_tokens":9999,"output_tokens":9999}}}}}}"#
            )
        };
        log.line(r#"{"type":"turn_context","payload":{"model":"gpt-5.5"}}"#);
        log.line(&record("resp_1", 100, 10));
        log.line(&token_count(100, 10, 100, 10));
        log.line(&record("resp_2", 200, 20));
        log.line(&record("resp_2", 200, 20));
        // A new turn: the counter starts again, so the counter rule alone would lose the first turn's 110.
        log.line(&token_count(200, 20, 200, 20));
        let read = tally(&log.0, Provider::Codex, None);
        assert_eq!(read.spend.own.requests, 2);
        assert_eq!(read.spend.own.tokens, Tokens { input: 280, cache_read: 20, cache_write: 0, output: 30, reasoning: 0 });
    }

    #[test]
    fn a_replaced_or_shortened_log_is_read_again_and_droid_reads_nothing() {
        let log = Log::new("replaced");
        log.line(&reply("a", 1, 10, 1, "", NOW));
        log.line(&reply("b", 1, 10, 1, "", NOW));
        let first = tally(&log.0, Provider::ClaudeCode, None);
        assert_eq!(first.spend.own.requests, 2);
        std::fs::write(&log.0, format!("{}\n", reply("c", 1, 10, 1, "", NOW))).unwrap();
        let again = tally(&log.0, Provider::ClaudeCode, Some(&first));
        assert_eq!(again.spend.own.requests, 1);
        assert_eq!(tally(&log.0, Provider::Droid, None), Tally::default());
        // A log that has gone keeps what was known.
        std::fs::remove_file(&log.0).unwrap();
        assert_eq!(tally(&log.0, Provider::ClaudeCode, Some(&again)), again);
        std::fs::write(&log.0, b"").unwrap();
    }
}

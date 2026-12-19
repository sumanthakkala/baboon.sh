//! Silicon Burn's numbers: what the coding CLIs' own logs say was spent, per day, per session
//! and per project, and the scoreboard worked out from the days.
//!
//! Everything here is local file reading — no network, no credentials, nothing sent anywhere.
//! Each CLI writes one JSON object per line per event, so the reader maps a file, walks its
//! newlines, rejects the lines that cannot matter with a byte search, and only then pays for a
//! JSON parse. `RecordCache` keeps the usage metadata of each unchanged file, so a periodic
//! refresh does not decode the same history again. Usage scanning reparses a *changed* file in
//! full: this is not an append index.
//!
//!  - **Claude Code** `~/.claude/projects/<encoded cwd>/<session>.jsonl` — one `assistant`
//!    record per content block, each carrying the same `message.usage`, so a request is counted
//!    once by `message.id` + `requestId`, across files as well.
//!  - **Codex** `~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl` — `token_count` events whose
//!    `total_token_usage` accumulates, so a contribution is the increase between events. The
//!    same events carry the plan's rate limits.
//!  - **Droid** `~/.factory/sessions/<encoded cwd>/<session>.jsonl` — turns and model ids, no
//!    token counts anywhere.
//!  - **Crush** `<project>/.crush/crush.db` — each assistant message is a turn; a session's
//!    running cost is counted once, on its last turn.

use crate::crush;
use crate::documents::CostLimitedCache;
use crate::files::FileStamp;
use crate::jsonbytes;
use crate::pricing::{self, Tokens};
use crate::process::Provider;
use crate::time;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

// MARK: Calendar

/// Whose days these are. Local days in the app; a fixed offset where a test needs the same
/// answer on every Mac.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Calendar {
    Local,
    /// Seconds east of UTC.
    Fixed(i64),
}

impl Calendar {
    fn broken(at: f64) -> libc::tm {
        let at = at.floor() as libc::time_t;
        // SAFETY: `tm` is plain data that `localtime_r` fills in; both pointers are valid for the call.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        unsafe { libc::localtime_r(&at, &mut tm) };
        tm
    }

    fn midnight(mut tm: libc::tm) -> f64 {
        (tm.tm_hour, tm.tm_min, tm.tm_sec, tm.tm_isdst) = (0, 0, 0, -1);
        // SAFETY: `tm` is a valid, initialised struct; `mktime` normalises it in place.
        unsafe { libc::mktime(&mut tm) as f64 }
    }

    /// The first moment of the day `at` falls in.
    pub fn start_of_day(self, at: f64) -> f64 {
        match self {
            Calendar::Local => Calendar::midnight(Calendar::broken(at)),
            Calendar::Fixed(offset) => ((at + offset as f64) / 86_400.0).floor() * 86_400.0 - offset as f64,
        }
    }

    /// The start of the day `days` after the day that starts at `day` (before, when negative):
    /// by the calendar, so a 23-hour day is still one day.
    pub fn add_days(self, day: f64, days: i64) -> f64 {
        match self {
            Calendar::Local => {
                let mut tm = Calendar::broken(day);
                tm.tm_mday += days as libc::c_int;
                Calendar::midnight(tm)
            }
            Calendar::Fixed(_) => day + days as f64 * 86_400.0,
        }
    }

    pub fn year_month_day(self, at: f64) -> (i64, i64, i64) {
        match self {
            Calendar::Local => {
                let tm = Calendar::broken(at);
                (tm.tm_year as i64 + 1900, tm.tm_mon as i64 + 1, tm.tm_mday as i64)
            }
            Calendar::Fixed(offset) => time::civil_from_days(((at + offset as f64) / 86_400.0).floor() as i64),
        }
    }
}

// MARK: Aggregates

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelUsage {
    pub model: String,
    pub tokens: Tokens,
    pub requests: i64,
    pub cost_usd: f64,
    /// No price is known for the model, so its cost is missing rather than zero.
    pub unpriced: bool,
}

impl ModelUsage {
    fn named(model: &str) -> ModelUsage {
        ModelUsage { model: model.to_string(), ..ModelUsage::default() }
    }

    fn absorb(&mut self, other: &ModelUsage) {
        self.tokens += other.tokens;
        self.requests += other.requests;
        self.cost_usd += other.cost_usd;
        self.unpriced = self.unpriced || other.unpriced;
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DayUsage {
    /// Start of the local day, seconds since 1970.
    pub day: f64,
    pub tokens: Tokens,
    pub requests: i64,
    pub cost_usd: f64,
    pub models: Vec<ModelUsage>,
}

impl DayUsage {
    pub fn on(day: f64) -> DayUsage {
        DayUsage { day, ..DayUsage::default() }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionUsage {
    pub id: String,
    /// Folder the session ran in, as a name rather than a path.
    pub project: String,
    /// Droid and Crush record a title for their sessions; the others do not.
    pub title: Option<String>,
    pub last_activity: f64,
    pub tokens: Tokens,
    pub requests: i64,
    pub cost_usd: f64,
    pub models: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectUsage {
    pub name: String,
    pub tokens: Tokens,
    pub requests: i64,
    pub cost_usd: f64,
    pub sessions: i64,
}

/// One quota window a provider reports. `percent_used` is 0–100 as the vendor reports it,
/// never derived from tokens.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LimitWindow {
    pub id: String,
    pub label: String,
    pub percent_used: f64,
    pub resets_at: Option<f64>,
    /// Set when a window is scoped to one model, or otherwise needs a word.
    pub detail: Option<String>,
}

impl LimitWindow {
    pub fn percent_left(&self) -> f64 {
        (100.0 - self.percent_used).max(0.0)
    }
}

/// Pay-as-you-go spend on top of the plan (Anthropic's Extra usage, Codex credits).
#[derive(Debug, Clone, PartialEq)]
pub struct ExtraUsage {
    pub enabled: bool,
    pub used: f64,
    pub limit: f64,
    pub currency: String,
}

impl ExtraUsage {
    pub fn utilization(&self) -> f64 {
        if self.limit > 0.0 {
            (self.used / self.limit).min(1.0)
        } else {
            0.0
        }
    }

    /// Budget not yet spent; never negative, so an overrun reads as an empty gauge.
    pub fn remaining(&self) -> f64 {
        (self.limit - self.used).max(0.0)
    }
}

/// What a plan's quota endpoint gave: its windows, its name, and pay-as-you-go spend on top.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlanLimits {
    pub limits: Vec<LimitWindow>,
    pub plan_name: Option<String>,
    pub extra: Option<ExtraUsage>,
}

/// Foundation's `Date.distantPast`, which the file holds for "never".
pub const DISTANT_PAST: f64 = -62_135_769_600.0;

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderUsage {
    pub provider: Provider,
    /// False when the CLI's log directory does not exist at all.
    pub detected: bool,
    /// Log files inside the scanned window.
    pub file_count: i64,
    /// Ascending by day, one entry per day that had activity.
    pub days: Vec<DayUsage>,
    /// Most recent first, capped by the scanner.
    pub sessions: Vec<SessionUsage>,
    pub projects: Vec<ProjectUsage>,
    pub limits: Vec<LimitWindow>,
    pub plan_name: Option<String>,
    pub extra: Option<ExtraUsage>,
    /// Set when the limits could not be read; the local token figures are still good.
    pub limits_error: Option<String>,
    pub scanned_at: f64,
}

impl ProviderUsage {
    pub fn new(provider: Provider) -> ProviderUsage {
        ProviderUsage {
            provider,
            detected: false,
            file_count: 0,
            days: Vec::new(),
            sessions: Vec::new(),
            projects: Vec::new(),
            limits: Vec::new(),
            plan_name: None,
            extra: None,
            limits_error: None,
            scanned_at: DISTANT_PAST,
        }
    }

    pub fn has_activity(&self) -> bool {
        !self.days.is_empty()
    }
}

/// Everything the Silicon Burn tab draws, and the only thing kept between launches, so the tab
/// paints at once on the next one instead of waiting for a rescan.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub providers: Vec<ProviderUsage>,
    pub generated_at: f64,
}

impl Default for Snapshot {
    fn default() -> Snapshot {
        Snapshot { providers: Vec::new(), generated_at: DISTANT_PAST }
    }
}

impl Snapshot {
    pub fn is_empty(&self) -> bool {
        self.providers.iter().all(|p| !p.has_activity())
    }

    pub fn provider(&self, id: Provider) -> Option<&ProviderUsage> {
        self.providers.iter().find(|p| p.provider == id)
    }

    fn provider_mut(&mut self, id: Provider) -> Option<&mut ProviderUsage> {
        self.providers.iter_mut().find(|p| p.provider == id)
    }
}

// MARK: The file's JSON

/// Foundation counts the years before 1582 on the Julian calendar, so its "never" is written
/// as the first day of year 1 though it is two days before that day here. Written and read back
/// as the same thing.
fn date_json(at: f64) -> Value {
    if at <= DISTANT_PAST {
        return json!("0001-01-01T00:00:00Z");
    }
    json!(time::from_unix(at.floor() as i64))
}

fn date_from(value: Option<&Value>) -> Option<f64> {
    time::parse_iso(value?.as_str()?).map(|at| if at < DISTANT_PAST + 366.0 * 86_400.0 { DISTANT_PAST } else { at })
}

fn tokens_json(tokens: Tokens) -> Value {
    json!({ "input": tokens.input, "cacheRead": tokens.cache_read, "cacheWrite": tokens.cache_write, "output": tokens.output, "reasoning": tokens.reasoning })
}

fn tokens_from(value: Option<&Value>) -> Tokens {
    let count = |key: &str| value.and_then(|v| v.get(key)).and_then(Value::as_i64).unwrap_or(0);
    Tokens {
        input: count("input"),
        cache_read: count("cacheRead"),
        cache_write: count("cacheWrite"),
        output: count("output"),
        reasoning: count("reasoning"),
    }
}

fn text(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

fn list<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    value.get(key).and_then(Value::as_array).into_iter().flatten()
}

fn number(value: &Value, key: &str) -> f64 {
    value.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

fn whole(value: &Value, key: &str) -> i64 {
    value.get(key).and_then(Value::as_i64).unwrap_or(0)
}

fn put(object: &mut Value, key: &str, value: Option<Value>) {
    if let (Some(object), Some(value)) = (object.as_object_mut(), value) {
        object.insert(key.to_string(), value);
    }
}

impl ModelUsage {
    fn to_json(&self) -> Value {
        json!({ "model": self.model, "tokens": tokens_json(self.tokens), "requests": self.requests, "costUSD": self.cost_usd, "unpriced": self.unpriced })
    }

    fn from_json(value: &Value) -> Option<ModelUsage> {
        Some(ModelUsage {
            model: text(value, "model")?,
            tokens: tokens_from(value.get("tokens")),
            requests: whole(value, "requests"),
            cost_usd: number(value, "costUSD"),
            unpriced: value.get("unpriced").and_then(Value::as_bool).unwrap_or(false),
        })
    }
}

impl LimitWindow {
    pub fn to_json(&self) -> Value {
        let mut out = json!({ "id": self.id, "label": self.label, "percentUsed": self.percent_used });
        put(&mut out, "resetsAt", self.resets_at.map(date_json));
        put(&mut out, "detail", self.detail.as_ref().map(|d| json!(d)));
        out
    }

    fn from_json(value: &Value) -> Option<LimitWindow> {
        Some(LimitWindow {
            id: text(value, "id")?,
            label: text(value, "label")?,
            percent_used: number(value, "percentUsed"),
            resets_at: date_from(value.get("resetsAt")),
            detail: text(value, "detail"),
        })
    }
}

impl ExtraUsage {
    pub fn to_json(&self) -> Value {
        json!({ "enabled": self.enabled, "used": self.used, "limit": self.limit, "currency": self.currency })
    }

    fn from_json(value: &Value) -> Option<ExtraUsage> {
        Some(ExtraUsage {
            enabled: value.get("enabled")?.as_bool()?,
            used: number(value, "used"),
            limit: number(value, "limit"),
            currency: text(value, "currency")?,
        })
    }
}

impl ProviderUsage {
    pub fn to_json(&self) -> Value {
        let days: Vec<Value> = self
            .days
            .iter()
            .map(|d| {
                json!({ "day": date_json(d.day), "tokens": tokens_json(d.tokens), "requests": d.requests, "costUSD": d.cost_usd,
                    "models": d.models.iter().map(ModelUsage::to_json).collect::<Vec<_>>() })
            })
            .collect();
        let sessions: Vec<Value> = self
            .sessions
            .iter()
            .map(|s| {
                let mut out = json!({ "id": s.id, "project": s.project, "lastActivity": date_json(s.last_activity),
                    "tokens": tokens_json(s.tokens), "requests": s.requests, "costUSD": s.cost_usd, "models": s.models });
                put(&mut out, "title", s.title.as_ref().map(|t| json!(t)));
                out
            })
            .collect();
        let projects: Vec<Value> = self
            .projects
            .iter()
            .map(|p| json!({ "name": p.name, "tokens": tokens_json(p.tokens), "requests": p.requests, "costUSD": p.cost_usd, "sessions": p.sessions }))
            .collect();
        let mut out = json!({
            "provider": self.provider.raw(), "detected": self.detected, "fileCount": self.file_count,
            "days": days, "sessions": sessions, "projects": projects,
            "limits": self.limits.iter().map(LimitWindow::to_json).collect::<Vec<_>>(),
            "scannedAt": date_json(self.scanned_at),
        });
        put(&mut out, "planName", self.plan_name.as_ref().map(|p| json!(p)));
        put(&mut out, "extra", self.extra.as_ref().map(ExtraUsage::to_json));
        put(&mut out, "limitsError", self.limits_error.as_ref().map(|e| json!(e)));
        out
    }

    fn from_json(value: &Value) -> Option<ProviderUsage> {
        let mut out = ProviderUsage::new(Provider::from_raw(value.get("provider")?.as_str()?)?);
        out.detected = value.get("detected").and_then(Value::as_bool).unwrap_or(false);
        out.file_count = whole(value, "fileCount");
        out.days = list(value, "days")
            .filter_map(|d| {
                Some(DayUsage {
                    day: date_from(d.get("day"))?,
                    tokens: tokens_from(d.get("tokens")),
                    requests: whole(d, "requests"),
                    cost_usd: number(d, "costUSD"),
                    models: list(d, "models").filter_map(ModelUsage::from_json).collect(),
                })
            })
            .collect();
        out.sessions = list(value, "sessions")
            .filter_map(|s| {
                Some(SessionUsage {
                    id: text(s, "id")?,
                    project: text(s, "project").unwrap_or_default(),
                    title: text(s, "title"),
                    last_activity: date_from(s.get("lastActivity"))?,
                    tokens: tokens_from(s.get("tokens")),
                    requests: whole(s, "requests"),
                    cost_usd: number(s, "costUSD"),
                    models: list(s, "models").filter_map(Value::as_str).map(str::to_string).collect(),
                })
            })
            .collect();
        out.projects = list(value, "projects")
            .filter_map(|p| {
                Some(ProjectUsage {
                    name: text(p, "name")?,
                    tokens: tokens_from(p.get("tokens")),
                    requests: whole(p, "requests"),
                    cost_usd: number(p, "costUSD"),
                    sessions: whole(p, "sessions"),
                })
            })
            .collect();
        out.limits = list(value, "limits").filter_map(LimitWindow::from_json).collect();
        out.plan_name = text(value, "planName");
        out.extra = value.get("extra").and_then(ExtraUsage::from_json);
        out.limits_error = text(value, "limitsError");
        out.scanned_at = date_from(value.get("scannedAt")).unwrap_or(DISTANT_PAST);
        Some(out)
    }
}

impl Snapshot {
    pub fn to_json(&self) -> Value {
        json!({ "providers": self.providers.iter().map(ProviderUsage::to_json).collect::<Vec<_>>(), "generatedAt": date_json(self.generated_at) })
    }

    pub fn from_json(value: &Value) -> Snapshot {
        Snapshot {
            providers: list(value, "providers").filter_map(ProviderUsage::from_json).collect(),
            generated_at: date_from(value.get("generatedAt")).unwrap_or(DISTANT_PAST),
        }
    }

    /// The file the snapshot is kept in: beside the state file, never inside it — it is large
    /// and derived.
    pub fn path(dir: &Path) -> PathBuf {
        dir.join("silicon-burn.json")
    }

    /// The name the file had before the tab was renamed: read once so the first launch after
    /// does not paint an empty tab, and dropped by the next save.
    fn legacy_path(dir: &Path) -> PathBuf {
        dir.join("ai-spend.json")
    }

    /// The saved snapshot, or an empty one when there is none or it cannot be read.
    pub fn load(dir: &Path) -> Snapshot {
        std::fs::read(Snapshot::path(dir))
            .or_else(|_| std::fs::read(Snapshot::legacy_path(dir)))
            .ok()
            .and_then(|data| serde_json::from_slice::<Value>(&data).ok())
            .map(|value| Snapshot::from_json(&value))
            .unwrap_or_default()
    }

    /// Written whole to a temporary file and moved into place.
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let temporary = dir.join(format!(".silicon-burn.json.{}", std::process::id()));
        std::fs::write(&temporary, crate::json::to_vec(&self.to_json()).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        std::fs::rename(&temporary, Snapshot::path(dir)).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(Snapshot::legacy_path(dir));
        Ok(())
    }
}

// MARK: Windows over the daily series

/// A total over the last N days, plus how it splits by model. Days are whole local days, so
/// "today" is one day and "7 days" is today and the six before it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WindowTotals {
    pub days: i64,
    pub tokens: Tokens,
    pub requests: i64,
    pub cost_usd: f64,
    /// At least one model in the window had no known price.
    pub has_unpriced_models: bool,
    pub models: Vec<ModelUsage>,
}

impl WindowTotals {
    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty() && self.requests == 0
    }
}

fn by_tokens_then_name(models: &mut [ModelUsage]) {
    models.sort_by(|a, b| b.tokens.total().cmp(&a.tokens.total()).then_with(|| a.model.cmp(&b.model)));
}

/// Sums the last `days` local days ending today, newest-inclusive.
pub fn totals(series: &[DayUsage], days: i64, now: f64, calendar: Calendar) -> WindowTotals {
    let today = calendar.start_of_day(now);
    let start = calendar.add_days(today, -(days.max(1) - 1));
    let mut out = WindowTotals { days, ..WindowTotals::default() };
    let mut by_model: BTreeMap<String, ModelUsage> = BTreeMap::new();
    for entry in series.iter().filter(|e| e.day >= start && e.day <= today) {
        out.tokens += entry.tokens;
        out.requests += entry.requests;
        out.cost_usd += entry.cost_usd;
        for model in &entry.models {
            by_model.entry(model.model.clone()).or_insert_with(|| ModelUsage::named(&model.model)).absorb(model);
        }
    }
    out.models = by_model.into_values().collect();
    by_tokens_then_name(&mut out.models);
    out.has_unpriced_models = out.models.iter().any(|m| m.unpriced);
    out
}

/// One entry per day across the window, zero-filled, oldest first — what the bars draw.
pub fn series(days_with_activity: &[DayUsage], days: i64, now: f64, calendar: Calendar) -> Vec<DayUsage> {
    let today = calendar.start_of_day(now);
    (0..days.max(1))
        .rev()
        .map(|back| {
            let day = calendar.add_days(today, -back);
            days_with_activity.iter().find(|e| e.day == day).cloned().unwrap_or_else(|| DayUsage::on(day))
        })
        .collect()
}

/// Today measured against the days before it: the share it is above or below the average of
/// the previous `days` calendar days, as a fraction (0.23 = today is 23% ahead). `None` when no
/// earlier day carried anything — an arrow would be about a division by zero, not the work.
pub fn trend_today(
    days_with_activity: &[DayUsage],
    days: i64,
    metric: impl Fn(&DayUsage) -> f64,
    now: f64,
    calendar: Calendar,
) -> Option<f64> {
    let window = series(days_with_activity, days + 1, now, calendar);
    let (today, before) = window.split_last()?;
    if before.is_empty() {
        return None;
    }
    let sum: f64 = before.iter().map(&metric).sum();
    (sum > 0.0).then(|| metric(today) / (sum / before.len() as f64) - 1.0)
}

pub fn entry_for(days_with_activity: &[DayUsage], day: f64, calendar: Calendar) -> Option<&DayUsage> {
    let key = calendar.start_of_day(day);
    days_with_activity.iter().find(|e| e.day == key)
}

/// Several providers' series as one, so the overview can chart the whole machine.
pub fn merged(all: &[&[DayUsage]]) -> Vec<DayUsage> {
    let mut by_day: BTreeMap<i64, (DayUsage, BTreeMap<String, ModelUsage>)> = BTreeMap::new();
    for entry in all.iter().flat_map(|list| list.iter()) {
        let (day, models) = by_day.entry(entry.day as i64).or_insert_with(|| (DayUsage::on(entry.day), BTreeMap::new()));
        day.tokens += entry.tokens;
        day.requests += entry.requests;
        day.cost_usd += entry.cost_usd;
        for model in &entry.models {
            models.entry(model.model.clone()).or_insert_with(|| ModelUsage::named(&model.model)).absorb(model);
        }
    }
    by_day
        .into_values()
        .map(|(mut day, models)| {
            day.models = models.into_values().collect();
            by_tokens_then_name(&mut day.models);
            day
        })
        .collect()
}

// MARK: Token Billionaire

/// The ladder a day's token count climbs. A billion tokens inside one day is the bar worth
/// clearing; the ranks below it exist so the counter says something on an ordinary day and the
/// ones above it exist because somebody will get there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TokenRank {
    Novice,
    Thousandaire,
    Millionaire,
    Decamillionaire,
    Centimillionaire,
    Billionaire,
    Decabillionaire,
    Centibillionaire,
    Trillionaire,
}

impl TokenRank {
    pub const ALL: [TokenRank; 9] = [
        TokenRank::Novice,
        TokenRank::Thousandaire,
        TokenRank::Millionaire,
        TokenRank::Decamillionaire,
        TokenRank::Centimillionaire,
        TokenRank::Billionaire,
        TokenRank::Decabillionaire,
        TokenRank::Centibillionaire,
        TokenRank::Trillionaire,
    ];

    /// Tokens in a single day at or above which the rank is held.
    pub fn threshold(self) -> i64 {
        match self {
            TokenRank::Novice => 0,
            other => {
                1_000
                    * 10i64.pow(match other {
                        TokenRank::Thousandaire => 0,
                        TokenRank::Millionaire => 3,
                        TokenRank::Decamillionaire => 4,
                        TokenRank::Centimillionaire => 5,
                        TokenRank::Billionaire => 6,
                        TokenRank::Decabillionaire => 7,
                        TokenRank::Centibillionaire => 8,
                        _ => 9,
                    })
            }
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            TokenRank::Novice => "Warming Up",
            TokenRank::Thousandaire => "Token Thousandaire",
            TokenRank::Millionaire => "Token Millionaire",
            TokenRank::Decamillionaire => "Token Decamillionaire",
            TokenRank::Centimillionaire => "Token Centimillionaire",
            TokenRank::Billionaire => "Token Billionaire",
            TokenRank::Decabillionaire => "Token Decabillionaire",
            TokenRank::Centibillionaire => "Token Centibillionaire",
            TokenRank::Trillionaire => "Token Trillionaire",
        }
    }

    /// The symbol the rank wears, by its SF Symbols name.
    pub fn badge(self) -> &'static str {
        match self {
            TokenRank::Novice => "moon.zzz",
            TokenRank::Thousandaire => "leaf",
            TokenRank::Millionaire => "flame",
            TokenRank::Decamillionaire => "bolt",
            TokenRank::Centimillionaire => "bolt.fill",
            _ => "crown.fill",
        }
    }

    pub fn for_day_tokens(tokens: i64) -> TokenRank {
        TokenRank::ALL.into_iter().rev().find(|rank| tokens >= rank.threshold()).unwrap_or(TokenRank::Novice)
    }

    pub fn next(self) -> Option<TokenRank> {
        TokenRank::ALL.get(self as usize + 1).copied()
    }
}

/// The Token Billionaire scoreboard, worked out from a daily series. One local day is the
/// unit: a billion tokens between midnight and midnight makes the day a billionaire day.
#[derive(Debug, Clone, PartialEq)]
pub struct TokenBillionaire {
    pub today_tokens: i64,
    /// Tokens still to spend today to clear a billion; zero once cleared.
    pub tokens_to_go: i64,
    /// 0–1 of the way to a billion today, capped at 1.
    pub progress: f64,
    pub rank: TokenRank,
    /// Days in the scanned history that cleared a billion.
    pub billionaire_days: i64,
    /// Consecutive billionaire days ending today (or yesterday, if today is still young).
    pub current_streak: i64,
    pub longest_streak: i64,
    pub best_day: Option<DayUsage>,
    pub lifetime_tokens: i64,
    pub days_covered: i64,
    /// Tokens per hour so far today, and where that lands by midnight.
    pub pace_per_hour: f64,
    pub projected_today: i64,
    /// `None` once today is already a billionaire day, or when nothing has been spent yet.
    pub projected_arrival: Option<f64>,
}

impl Default for TokenBillionaire {
    fn default() -> TokenBillionaire {
        TokenBillionaire {
            today_tokens: 0,
            tokens_to_go: 0,
            progress: 0.0,
            rank: TokenRank::Novice,
            billionaire_days: 0,
            current_streak: 0,
            longest_streak: 0,
            best_day: None,
            lifetime_tokens: 0,
            days_covered: 0,
            pace_per_hour: 0.0,
            projected_today: 0,
            projected_arrival: None,
        }
    }
}

impl TokenBillionaire {
    pub const THRESHOLD: i64 = 1_000_000_000;

    pub fn is_billionaire_today(&self) -> bool {
        self.today_tokens >= Self::THRESHOLD
    }

    pub fn average_per_active_day(&self) -> i64 {
        if self.days_covered > 0 {
            self.lifetime_tokens / self.days_covered
        } else {
            0
        }
    }

    /// The headline under the counter — the one line that says where the day stands.
    pub fn headline(&self) -> String {
        if self.is_billionaire_today() {
            let over = self.today_tokens - Self::THRESHOLD;
            return if over > 0 {
                format!("You are a Token Billionaire today, {} over the line.", format::tokens(over))
            } else {
                "You are a Token Billionaire today.".to_string()
            };
        }
        if self.today_tokens == 0 {
            return "A billion tokens to go. The day has not started.".to_string();
        }
        format!("{} more tokens today to become a Token Billionaire.", format::tokens(self.tokens_to_go))
    }

    pub fn compute(days: &[DayUsage], now: f64, calendar: Calendar) -> TokenBillionaire {
        let mut out = TokenBillionaire::default();
        if days.is_empty() {
            return out;
        }
        let today = calendar.start_of_day(now);
        let mut sorted: Vec<&DayUsage> = days.iter().collect();
        sorted.sort_by(|a, b| a.day.total_cmp(&b.day));

        out.today_tokens = sorted.iter().rev().find(|d| d.day == today).map(|d| d.tokens.total()).unwrap_or(0);
        out.tokens_to_go = (Self::THRESHOLD - out.today_tokens).max(0);
        out.progress = (out.today_tokens as f64 / Self::THRESHOLD as f64).min(1.0);
        out.rank = TokenRank::for_day_tokens(out.today_tokens);
        out.billionaire_days = sorted.iter().filter(|d| d.tokens.total() >= Self::THRESHOLD).count() as i64;
        out.lifetime_tokens = sorted.iter().map(|d| d.tokens.total()).sum();
        out.days_covered = sorted.len() as i64;
        // The first of equals.
        out.best_day = sorted
            .iter()
            .fold(None::<&DayUsage>, |best, d| match best {
                Some(best) if best.tokens.total() >= d.tokens.total() => Some(best),
                _ => Some(d),
            })
            .cloned();

        // Streaks run over calendar days, so a quiet day breaks one even with no entry for it.
        let (mut longest, mut run, mut cursor) = (0, 0, None::<f64>);
        for entry in sorted.iter().filter(|d| d.tokens.total() >= Self::THRESHOLD) {
            run = if cursor.is_some_and(|previous| calendar.add_days(previous, 1) == entry.day) { run + 1 } else { 1 };
            cursor = Some(entry.day);
            longest = longest.max(run);
        }
        out.longest_streak = longest;
        // The current streak still counts if today has not cleared the bar yet but yesterday did.
        if cursor.is_some_and(|last| last == today || last == calendar.add_days(today, -1)) {
            out.current_streak = run;
        }

        // Pace: tokens so far today over hours elapsed today, projected to midnight.
        let elapsed = now - today;
        if elapsed > 60.0 && out.today_tokens > 0 {
            out.pace_per_hour = out.today_tokens as f64 / (elapsed / 3600.0);
            out.projected_today = (out.pace_per_hour * 24.0).round() as i64;
            // A crossing time is only worth naming while it is still today's.
            if !out.is_billionaire_today() && out.pace_per_hour > 0.0 {
                let hours_needed = out.tokens_to_go as f64 / out.pace_per_hour;
                if hours_needed.is_finite() && hours_needed > 0.0 {
                    let arrival = now + hours_needed * 3600.0;
                    if arrival < calendar.add_days(today, 1) {
                        out.projected_arrival = Some(arrival);
                    }
                }
            }
        }
        out
    }
}

// MARK: Formatting

/// Shared number formatting for the tab. Tokens are abbreviated because the interesting digits
/// are the leading ones; money keeps cents until it stops mattering.
pub mod format {
    use super::Calendar;

    fn trim(value: f64) -> String {
        let rounded = (value * 10.0).round() / 10.0;
        if rounded == rounded.round() {
            format!("{rounded:.0}")
        } else {
            format!("{rounded:.1}")
        }
    }

    pub fn tokens(value: i64) -> String {
        let n = value as f64;
        match n.abs() {
            a if a >= 1e12 => trim(n / 1e12) + "T",
            a if a >= 1e9 => trim(n / 1e9) + "B",
            a if a >= 1e6 => trim(n / 1e6) + "M",
            a if a >= 1e3 => trim(n / 1e3) + "K",
            _ => value.to_string(),
        }
    }

    /// One rung of the ladder a session's and a pod's token figures are read on: `842`, `1.2k`,
    /// `319k`, `1.5M`, `104M`, `1.5B`, `1.2T`. A decimal below ten of a unit and none above
    /// it, so a figure is three or four characters and the unit carries the magnitude.
    pub fn short(value: i64) -> String {
        if value < 1_000 {
            return value.to_string();
        }
        let n = value as f64;
        // The largest unit the count still fills, judged on what will be printed: 999,500,000
        // rounds to 1000M, which is a billion, so it takes the B rung.
        let mut rung = (1e3, "k");
        for candidate in [(1e3, "k"), (1e6, "M"), (1e9, "B"), (1e12, "T")] {
            if n / candidate.0 >= 0.9995 {
                rung = candidate;
            }
        }
        let scaled = n / rung.0;
        if scaled < 9.95 {
            format!("{scaled:.1}{}", rung.1)
        } else {
            format!("{scaled:.0}{}", rung.1)
        }
    }

    /// The rung with the exact count after it, where there is room to read: `1.5B (1,463,815,676)`.
    pub fn detailed(value: i64) -> String {
        if value < 1_000 {
            exact(value)
        } else {
            format!("{} ({})", short(value), exact(value))
        }
    }

    /// The full number with thousands separators, for tooltips and the places that want it exact.
    pub fn exact(value: i64) -> String {
        let digits = value.unsigned_abs().to_string();
        let mut out = String::new();
        for (index, digit) in digits.chars().enumerate() {
            if index > 0 && (digits.len() - index).is_multiple_of(3) {
                out.push(',');
            }
            out.push(digit);
        }
        if value < 0 {
            out.insert(0, '-');
        }
        out
    }

    pub fn money(value: f64, currency: &str) -> String {
        let symbol = match currency {
            "USD" => "$".to_string(),
            "CAD" => "CA$".to_string(),
            other => format!("{other} "),
        };
        if value == 0.0 {
            symbol + "0.00"
        } else if value.abs() >= 1000.0 {
            symbol + &exact(value.round() as i64)
        } else if value.abs() >= 1.0 {
            format!("{symbol}{value:.2}")
        } else {
            format!("{symbol}{value:.3}")
        }
    }

    pub fn percent(value: f64) -> String {
        if value >= 10.0 {
            format!("{value:.0}%")
        } else {
            format!("{value:.1}%")
        }
    }

    /// "resets in 3h 12m" / "resets in 4d 2h" — the shape a quota window wants.
    pub fn countdown(to: f64, now: f64) -> String {
        let seconds = to - now;
        if seconds <= 0.0 {
            return "resetting".to_string();
        }
        let minutes = (seconds / 60.0) as i64;
        let hours = minutes / 60;
        if minutes < 60 {
            format!("resets in {minutes}m")
        } else if hours < 24 {
            format!("resets in {hours}h {}m", minutes % 60)
        } else {
            format!("resets in {}d {}h", hours / 24, hours % 24)
        }
    }

    /// "Today", "Yesterday", "Sep 3", or "Sep 3, 2025" for another year.
    pub fn day(date: f64, now: f64, calendar: Calendar) -> String {
        const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
        let (that, today) = (calendar.start_of_day(date), calendar.start_of_day(now));
        if that == today {
            return "Today".to_string();
        }
        if that == calendar.add_days(today, -1) {
            return "Yesterday".to_string();
        }
        let ((year, month, day), (this_year, _, _)) = (calendar.year_month_day(date), calendar.year_month_day(now));
        let name = MONTHS[(month - 1).clamp(0, 11) as usize];
        if year == this_year {
            format!("{name} {day}")
        } else {
            format!("{name} {day}, {year}")
        }
    }

    pub fn time(date: f64) -> String {
        crate::time::local_short_time(date)
    }
}

// MARK: Settings

/// How far back the tab looks. Bounds the scan as well as the charts, because the scanners skip
/// log files last written before the window starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryWindow {
    Week = 7,
    Month = 30,
    Quarter = 90,
}

impl HistoryWindow {
    pub const ALL: [HistoryWindow; 3] = [HistoryWindow::Week, HistoryWindow::Month, HistoryWindow::Quarter];

    pub fn days(self) -> i64 {
        self as i64
    }

    pub fn title(self) -> &'static str {
        match self {
            HistoryWindow::Week => "7 days",
            HistoryWindow::Month => "30 days",
            HistoryWindow::Quarter => "90 days",
        }
    }

    pub fn from_days(days: i64) -> Option<HistoryWindow> {
        HistoryWindow::ALL.into_iter().find(|w| w.days() == days)
    }
}

/// What the Silicon Burn sidebar is pointing at, as it is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Overview,
    Provider(Provider),
}

impl Page {
    pub fn storage_key(self) -> &'static str {
        match self {
            Page::Overview => "overview",
            Page::Provider(id) => id.raw(),
        }
    }

    /// An unknown key is the Overview.
    pub fn from_storage_key(key: &str) -> Page {
        Provider::from_raw(key).map(Page::Provider).unwrap_or(Page::Overview)
    }
}

/// The settings Silicon Burn reads, out of the app's settings as they are stored.
#[derive(Debug, Clone, PartialEq)]
pub struct BurnSettings {
    pub disabled: Vec<String>,
    pub window: HistoryWindow,
    /// Ask Anthropic for the Claude plan's session and weekly windows.
    pub claude_limits: bool,
    pub page: Page,
}

impl BurnSettings {
    pub fn from_json(settings: Option<&Value>) -> BurnSettings {
        let get = |key: &str| settings.and_then(|s| s.get(key));
        BurnSettings {
            disabled: get("disabledAIProviders")
                .and_then(Value::as_array)
                .map(|l| l.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default(),
            window: get("aiHistoryWindow").and_then(Value::as_i64).and_then(HistoryWindow::from_days).unwrap_or(HistoryWindow::Month),
            claude_limits: get("claudeLimitsEnabled").and_then(Value::as_bool).unwrap_or(true),
            page: Page::from_storage_key(get("siliconBurnPage").and_then(Value::as_str).unwrap_or("overview")),
        }
    }

    fn write_into(&self, settings: &mut Map<String, Value>) {
        settings.insert("disabledAIProviders".into(), json!(self.disabled));
        settings.insert("aiHistoryWindow".into(), json!(self.window.days()));
        settings.insert("claudeLimitsEnabled".into(), json!(self.claude_limits));
        settings.insert("siliconBurnPage".into(), json!(self.page.storage_key()));
    }

    pub fn is_enabled(&self, id: Provider) -> bool {
        !self.disabled.iter().any(|raw| raw == id.raw())
    }

    /// Switching off twice leaves one entry.
    pub fn set_enabled(&mut self, id: Provider, enabled: bool) {
        self.disabled.retain(|raw| raw != id.raw());
        if !enabled {
            self.disabled.push(id.raw().to_string());
        }
    }

    /// The providers Silicon Burn scans and lists, in catalog order.
    pub fn enabled(&self) -> Vec<Provider> {
        Provider::ALL.into_iter().filter(|id| self.is_enabled(*id)).collect()
    }
}

// MARK: Records

/// One request (or, where no tokens are recorded, one turn) as a log gave it.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub date: Option<f64>,
    pub model: String,
    pub tokens: Tokens,
    pub cache_write_1h: i64,
    pub session_id: String,
    pub project: Option<String>,
    pub title: Option<String>,
    pub deduplication_key: Option<String>,
    /// What the CLI itself says this was spent, when it keeps the money rather than the tokens
    /// (Crush). Taken as it is, never worked out again from a price list.
    pub recorded_cost_usd: Option<f64>,
}

impl Event {
    fn estimated_cost(&self) -> usize {
        let len = |text: &Option<String>| text.as_ref().map(String::len).unwrap_or(0);
        256 + self.model.len() + self.session_id.len() + len(&self.project) + len(&self.title) + len(&self.deduplication_key)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Limits {
    pub date: f64,
    pub windows: Vec<LimitWindow>,
    pub plan: Option<String>,
    pub credits: Option<ExtraUsage>,
}

/// What one log file contributes: usage metadata only, never prompts or message bodies.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileRecords {
    pub events: Vec<Event>,
    pub newest_limits: Option<Limits>,
}

impl FileRecords {
    pub fn estimated_cost(&self) -> usize {
        1024 + self.events.iter().map(Event::estimated_cost).sum::<usize>()
    }
}

/// The usage records of each log file as last parsed. Owner: whoever scans (`Burn` in the app;
/// a test makes its own). Key: provider and path. Valid while the file's stamp (size,
/// modification time, inode) is the one it was parsed at — a replacement of the same size, a
/// truncation and a deletion all move it. Bounded by entry count and by an estimate that
/// includes the strings, not by the size of the logs; an evicted file is simply parsed again.
/// A file that changes during its parse is returned but not kept.
pub struct RecordCache {
    entries: CostLimitedCache<(Provider, String), (FileStamp, Arc<FileRecords>)>,
    /// Files parsed, rather than taken from here, since this was made.
    pub parsed_files: usize,
}

impl Default for RecordCache {
    fn default() -> RecordCache {
        RecordCache::new(512, 32 * 1024 * 1024)
    }
}

impl RecordCache {
    pub fn new(count_limit: usize, cost_limit: usize) -> RecordCache {
        RecordCache { entries: CostLimitedCache::new(count_limit, cost_limit), parsed_files: 0 }
    }

    pub fn count(&self) -> usize {
        self.entries.count()
    }

    pub fn estimated_cost(&self) -> usize {
        self.entries.total_cost()
    }

    pub fn read(&mut self, file: &Path, provider: Provider, parse: impl FnOnce() -> FileRecords) -> Arc<FileRecords> {
        let key = (provider, file.to_string_lossy().into_owned());
        let before = FileStamp::of(file);
        if let (Some(before), Some((stamp, records))) = (before, self.entries.value(&key)) {
            if stamp == before {
                return records;
            }
        }
        self.entries.remove(&key);
        self.parsed_files += 1;
        let records = Arc::new(parse());
        // A writer may append to or replace the log during the scan. This snapshot is returned,
        // but never kept as a complete parse of the newer file.
        if let Some(before) = before.filter(|before| FileStamp::of(file) == Some(*before)) {
            let cost = records.estimated_cost();
            self.entries.insert((before, records.clone()), key, cost);
        }
        records
    }
}

// MARK: Reading lines

/// A file's bytes without a copy of them: a 300 MB history is walked, not loaded.
struct Mapped {
    start: *mut libc::c_void,
    len: usize,
}

impl Mapped {
    fn open(path: &Path) -> Option<Mapped> {
        use std::os::fd::AsRawFd;
        let file = std::fs::File::open(path).ok()?;
        let len = file.metadata().ok()?.len() as usize;
        if len == 0 {
            return None;
        }
        // SAFETY: a private read-only mapping of a file we hold open for the call; the mapping
        // outlives the descriptor, as mmap allows.
        let start = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_PRIVATE, file.as_raw_fd(), 0) };
        (start != libc::MAP_FAILED).then_some(Mapped { start, len })
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: `start` is a live mapping of `len` readable bytes until `drop`.
        unsafe { std::slice::from_raw_parts(self.start as *const u8, self.len) }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: the mapping made in `open`, unmapped once.
        unsafe { libc::munmap(self.start, self.len) };
    }
}

/// Calls `body` once per line. With needles, a line holding none of them is skipped before any
/// parsing — the cheap filter that makes a large history affordable. No needles visits every
/// line. Filtering is an optimisation only: the caller still checks the parsed record's type,
/// so a quoted word inside message content cannot add usage.
pub fn for_each_line(path: &Path, needles: &[&[u8]], mut body: impl FnMut(&[u8])) {
    // A file that cannot be mapped (a filesystem without it) is read instead.
    let read;
    let mapped = Mapped::open(path);
    let data: &[u8] = match &mapped {
        Some(mapped) => mapped.bytes(),
        None => {
            read = std::fs::read(path).unwrap_or_default();
            &read
        }
    };
    let mut offset = 0;
    while offset < data.len() {
        let rest = &data[offset..];
        // SAFETY: `rest` is `rest.len()` readable bytes.
        let newline = unsafe { libc::memchr(rest.as_ptr() as *const libc::c_void, 0x0A, rest.len()) };
        let length = if newline.is_null() { rest.len() } else { newline as usize - rest.as_ptr() as usize };
        if length > 1 {
            let line = &rest[..length];
            if needles.is_empty() || needles.iter().any(|needle| jsonbytes::search(line, needle).is_some()) {
                body(line);
            }
        }
        offset += length + 1;
    }
}

fn object(line: &[u8]) -> Option<Value> {
    serde_json::from_slice::<Value>(line).ok().filter(Value::is_object)
}

/// The logs are not schema-stable across CLI versions: a count may arrive as an integer, a
/// float or a string. These read whatever is there rather than dropping the record.
fn int(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::Number(n)) => n.as_i64().unwrap_or_else(|| n.as_f64().unwrap_or(0.0) as i64),
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        _ => 0,
    }
}

fn double(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

fn filled<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn last_component(path: &str) -> String {
    Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string())
}

fn stem(file: &Path) -> String {
    file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Claude Code and Droid name a session folder after the working directory with every
/// separator replaced by a dash, which cannot be reversed. The last segment is close enough for
/// a label, and both formats also carry the real `cwd` inside, which wins when present.
fn decode_encoded_path(encoded: &str) -> String {
    encoded
        .strip_prefix('-')
        .unwrap_or(encoded)
        .split('-')
        .rfind(|part| !part.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| encoded.to_string())
}

fn folder_name(file: &Path) -> String {
    file.parent().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

// MARK: Parsing one file

fn parse_claude(file: &Path) -> FileRecords {
    let mut records = FileRecords::default();
    let mut file_keys: HashSet<String> = HashSet::new();
    let session_id = stem(file);
    for_each_line(file, &[b"\"usage\""], |line| {
        let Some(record) = object(line) else { return };
        if record.get("type").and_then(Value::as_str) != Some("assistant") {
            return;
        }
        let Some(message) = record.get("message").filter(|m| m.is_object()) else { return };
        let Some(usage) = message.get("usage").filter(|u| u.is_object()) else { return };
        // Claude Code logs a placeholder model for locally-synthesised messages (interrupts,
        // notices); they never hit the API and never cost anything.
        let model = message.get("model").and_then(Value::as_str).unwrap_or("");
        if model.is_empty() || model == "<synthetic>" {
            return;
        }
        let id = message.get("id").and_then(Value::as_str).or_else(|| record.get("uuid").and_then(Value::as_str)).unwrap_or("");
        let key = format!("{id}|{}", record.get("requestId").and_then(Value::as_str).unwrap_or(""));
        if !file_keys.insert(key.clone()) {
            return;
        }
        let tokens = Tokens {
            input: int(usage.get("input_tokens")),
            cache_read: int(usage.get("cache_read_input_tokens")),
            cache_write: int(usage.get("cache_creation_input_tokens")),
            output: int(usage.get("output_tokens")),
            reasoning: int(usage.get("output_tokens_details").and_then(|d| d.get("thinking_tokens"))),
        };
        records.events.push(Event {
            date: record.get("timestamp").and_then(Value::as_str).and_then(time::parse_iso),
            model: model.to_string(),
            tokens,
            // The one-hour cache is billed at twice input where the five-minute cache is billed
            // at 1.25x, so the split has to survive as far as the cost function.
            cache_write_1h: int(usage.get("cache_creation").and_then(|c| c.get("ephemeral_1h_input_tokens"))),
            session_id: session_id.clone(),
            project: filled(&record, "cwd").map(last_component),
            title: None,
            deduplication_key: Some(key),
            recorded_cost_usd: None,
        });
    });
    records
}

/// The five counters Codex keeps. `input_tokens` includes the cached and cache-written parts
/// and `output_tokens` includes reasoning, so the split subtracts before it adds.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct CodexTotals {
    input: i64,
    cached: i64,
    cache_write: i64,
    output: i64,
    reasoning: i64,
}

impl CodexTotals {
    fn new(raw: Option<&Value>) -> CodexTotals {
        let Some(raw) = raw.filter(|r| r.is_object()) else { return CodexTotals::default() };
        CodexTotals {
            input: int(raw.get("input_tokens")),
            cached: int(raw.get("cached_input_tokens")),
            cache_write: int(raw.get("cache_write_input_tokens")),
            output: int(raw.get("output_tokens")),
            reasoning: int(raw.get("reasoning_output_tokens")),
        }
    }

    fn total(&self) -> i64 {
        self.input + self.output
    }

    fn subtracting(&self, other: &CodexTotals) -> CodexTotals {
        CodexTotals {
            input: (self.input - other.input).max(0),
            cached: (self.cached - other.cached).max(0),
            cache_write: (self.cache_write - other.cache_write).max(0),
            output: (self.output - other.output).max(0),
            reasoning: (self.reasoning - other.reasoning).max(0),
        }
    }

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

fn parse_codex(file: &Path) -> FileRecords {
    let mut records = FileRecords::default();
    let mut file_limits: Option<(f64, Value)> = None;
    let (mut session_id, mut project, mut model) = (stem(file), String::new(), String::new());
    // `total_token_usage` accumulates across the session, so each event's contribution is its
    // increase over the previous one. A drop means the session restarted its count (a
    // compaction or a resumed rollout); the event's own `last_token_usage` is then the only
    // honest delta available.
    let mut previous: Option<CodexTotals> = None;

    // Transcript and tool output can dwarf the usage events: rejected as bytes before a parse
    // allocates maps and strings for message bodies nobody reads.
    for_each_line(file, &[b"\"session_meta\"", b"\"turn_context\"", b"\"token_count\""], |line| {
        let Some(record) = object(line) else { return };
        let payload = record.get("payload").filter(|p| p.is_object());
        match record.get("type").and_then(Value::as_str) {
            Some("session_meta") => {
                if let Some(payload) = payload {
                    if let Some(id) =
                        payload.get("id").and_then(Value::as_str).or_else(|| payload.get("session_id").and_then(Value::as_str))
                    {
                        session_id = id.to_string();
                    }
                    if let Some(cwd) = filled(payload, "cwd") {
                        project = last_component(cwd);
                    }
                }
                return;
            }
            Some("turn_context") => {
                if let Some(payload) = payload {
                    if let Some(name) = filled(payload, "model") {
                        model = name.to_string();
                    }
                    if let Some(cwd) = filled(payload, "cwd").filter(|_| project.is_empty()) {
                        project = last_component(cwd);
                    }
                }
                return;
            }
            _ => {}
        }
        let Some(payload) = payload.filter(|p| p.get("type").and_then(Value::as_str) == Some("token_count")) else { return };
        let date = record.get("timestamp").and_then(Value::as_str).and_then(time::parse_iso);
        if let (Some(limits), Some(date)) = (payload.get("rate_limits").filter(|l| l.is_object()), date) {
            if file_limits.as_ref().is_none_or(|(newest, _)| date > *newest) {
                file_limits = Some((date, limits.clone()));
            }
        }
        let Some(info) = payload.get("info").filter(|i| i.is_object()) else { return };
        let Some(date) = date else { return };
        let totals = CodexTotals::new(info.get("total_token_usage"));
        let delta = match previous {
            Some(before) if totals.total() >= before.total() => totals.subtracting(&before),
            Some(_) => CodexTotals::new(info.get("last_token_usage")),
            None => totals,
        };
        previous = Some(totals);
        if delta.total() <= 0 {
            return;
        }
        records.events.push(Event {
            date: Some(date),
            model: if model.is_empty() { "unknown".to_string() } else { model.clone() },
            tokens: delta.tokens(),
            cache_write_1h: 0,
            session_id: session_id.clone(),
            project: Some(project.clone()),
            title: None,
            deduplication_key: None,
            recorded_cost_usd: None,
        });
    });
    if let Some((date, payload)) = file_limits {
        let (windows, plan, credits) = codex_limits(&payload);
        records.newest_limits = Some(Limits { date, windows, plan, credits });
    }
    records
}

/// Each word with its first letter upper-case and the rest lower, as Foundation's `capitalized`.
fn capitalized(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut start = true;
    for c in text.chars() {
        if c.is_alphanumeric() {
            out.extend(if start { c.to_uppercase().collect::<Vec<_>>() } else { c.to_lowercase().collect() });
            start = false;
        } else {
            out.push(c);
            start = true;
        }
    }
    out
}

fn codex_window_label(minutes: i64) -> String {
    match minutes {
        0 => "Usage".to_string(),
        m if m < 60 => format!("{m}-minute limit"),
        m if m < 1440 => format!("{}-hour limit", m / 60),
        10080 => "Weekly limit".to_string(),
        43200 => "Monthly limit".to_string(),
        m => format!("{}-day limit", m / 1440),
    }
}

/// Turns a `rate_limits` block into the windows the gauges draw. Codex names its windows by
/// length in minutes rather than by role, so the label comes from that.
pub fn codex_limits(payload: &Value) -> (Vec<LimitWindow>, Option<String>, Option<ExtraUsage>) {
    let mut limits = Vec::new();
    for name in ["primary", "secondary"] {
        let Some(window) = payload.get(name).filter(|w| w.is_object()) else { continue };
        let Some(percent) = double(window.get("used_percent")) else { continue };
        limits.push(LimitWindow {
            id: name.to_string(),
            label: codex_window_label(int(window.get("window_minutes"))),
            percent_used: percent,
            resets_at: double(window.get("resets_at")),
            detail: None,
        });
    }
    let plan = payload.get("plan_type").and_then(Value::as_str).map(capitalized);
    let credits = payload.get("credits").filter(|c| c.is_object()).and_then(|block| {
        let balance = double(block.get("balance")).unwrap_or(0.0);
        let has = block.get("has_credits").and_then(Value::as_bool).unwrap_or(false);
        (has || balance > 0.0).then(|| ExtraUsage { enabled: has, used: 0.0, limit: balance, currency: "USD".to_string() })
    });
    (limits, plan, credits)
}

fn parse_droid(file: &Path) -> FileRecords {
    let mut records = FileRecords::default();
    let (mut session_id, mut project, mut title) = (stem(file), decode_encoded_path(&folder_name(file)), None::<String>);
    for_each_line(file, &[], |line| {
        let Some(record) = object(line) else { return };
        match record.get("type").and_then(Value::as_str) {
            Some("session_start") => {
                if let Some(id) = record.get("id").and_then(Value::as_str) {
                    session_id = id.to_string();
                }
                if let Some(cwd) = filled(&record, "cwd") {
                    project = last_component(cwd);
                }
                title = filled(&record, "title").map(str::to_string);
            }
            Some("message") => {
                let Some(message) = record.get("message").filter(|m| m.get("role").and_then(Value::as_str) == Some("assistant")) else {
                    return;
                };
                let Some(date) = record.get("timestamp").and_then(Value::as_str).and_then(time::parse_iso) else { return };
                // No usage block exists anywhere in a Factory log, so a turn is all there is to
                // count: zero tokens, one request.
                records.events.push(Event {
                    date: Some(date),
                    model: filled(message, "modelId").unwrap_or("unknown").to_string(),
                    tokens: Tokens::default(),
                    cache_write_1h: 0,
                    session_id: session_id.clone(),
                    project: Some(project.clone()),
                    title: title.clone(),
                    deduplication_key: None,
                    recorded_cost_usd: None,
                });
            }
            _ => {}
        }
    });
    records
}

// MARK: Accumulation

/// Gathers requests into the per-day, per-session and per-project totals a provider page shows.
struct Accumulator {
    calendar: Calendar,
    session_limit: usize,
    by_day: BTreeMap<i64, (DayUsage, BTreeMap<String, ModelUsage>)>,
    by_session: HashMap<String, (SessionUsage, BTreeSet<String>)>,
    by_project: HashMap<String, (ProjectUsage, HashSet<String>)>,
}

impl Accumulator {
    fn new(calendar: Calendar, session_limit: usize) -> Accumulator {
        Accumulator { calendar, session_limit, by_day: BTreeMap::new(), by_session: HashMap::new(), by_project: HashMap::new() }
    }

    fn add_event(&mut self, event: &Event) {
        if let Some(date) = event.date {
            self.add(date, event, event.project.as_deref().unwrap_or(""));
        }
    }

    fn add(&mut self, date: f64, event: &Event, project: &str) {
        let (model, tokens) = (event.model.as_str(), event.tokens);
        let cost = event.recorded_cost_usd.or_else(|| pricing::cost(model, tokens, event.cache_write_1h));
        let money = cost.unwrap_or(0.0);
        let day = self.calendar.start_of_day(date);
        let project = if project.is_empty() { "—" } else { project };

        let (entry, models) = self.by_day.entry(day as i64).or_insert_with(|| (DayUsage::on(day), BTreeMap::new()));
        entry.tokens += tokens;
        entry.requests += 1;
        entry.cost_usd += money;
        let model_entry = models.entry(model.to_string()).or_insert_with(|| ModelUsage::named(model));
        model_entry.tokens += tokens;
        model_entry.requests += 1;
        model_entry.cost_usd += money;
        // One unpriced request taints the model's cost for the whole window, which is the point:
        // the tab must never present a partial total as a complete one.
        model_entry.unpriced = model_entry.unpriced || cost.is_none();

        let (session, session_models) = self.by_session.entry(event.session_id.clone()).or_insert_with(|| {
            let new = SessionUsage {
                id: event.session_id.clone(),
                project: project.to_string(),
                title: event.title.clone(),
                last_activity: date,
                ..SessionUsage::default()
            };
            (new, BTreeSet::new())
        });
        session.tokens += tokens;
        session.requests += 1;
        session.cost_usd += money;
        session.last_activity = session.last_activity.max(date);
        if session.title.is_none() {
            session.title = event.title.clone();
        }
        if session.project == "—" {
            session.project = project.to_string();
        }
        session_models.insert(model.to_string());

        let (project_entry, project_sessions) = self
            .by_project
            .entry(project.to_string())
            .or_insert_with(|| (ProjectUsage { name: project.to_string(), ..ProjectUsage::default() }, HashSet::new()));
        project_entry.tokens += tokens;
        project_entry.requests += 1;
        project_entry.cost_usd += money;
        project_sessions.insert(event.session_id.clone());
    }

    fn finish(self, out: &mut ProviderUsage) {
        out.days = self
            .by_day
            .into_values()
            .map(|(mut day, models)| {
                day.models = models.into_values().collect();
                by_tokens_then_name(&mut day.models);
                day
            })
            .collect();
        let mut sessions: Vec<SessionUsage> = self
            .by_session
            .into_values()
            .map(|(mut session, models)| {
                session.models = models.into_iter().collect();
                session
            })
            .collect();
        sessions.sort_by(|a, b| b.last_activity.total_cmp(&a.last_activity).then_with(|| a.id.cmp(&b.id)));
        sessions.truncate(self.session_limit);
        out.sessions = sessions;
        let mut projects: Vec<ProjectUsage> = self
            .by_project
            .into_values()
            .map(|(mut project, sessions)| {
                project.sessions = sessions.len() as i64;
                project
            })
            .collect();
        projects.sort_by(|a, b| {
            b.tokens.total().cmp(&a.tokens.total()).then_with(|| b.requests.cmp(&a.requests)).then_with(|| a.name.cmp(&b.name))
        });
        out.projects = projects;
    }
}

// MARK: The scanner

/// Reads the logs for one window. Where the homes are is given, never read from the
/// environment here: a test points them at disposable folders.
pub struct Scanner<'a> {
    /// Only files written inside the window are opened; padded by a day so a session that
    /// started just before the window and is still being appended to is not skipped.
    pub window_days: i64,
    /// Recent sessions kept per provider for the "Sessions" list.
    pub session_limit: usize,
    pub now: f64,
    pub calendar: Calendar,
    pub home: PathBuf,
    /// `CLAUDE_CONFIG_DIR`, which may list several folders with commas, and `CODEX_HOME`.
    pub claude_config: Option<String>,
    pub codex_home: Option<String>,
    /// Crush's global data folder (see `crush::global_data_directory`).
    pub crush_global: PathBuf,
    pub cache: Option<&'a mut RecordCache>,
}

impl<'a> Scanner<'a> {
    pub fn new(home: &Path, window_days: i64, now: f64) -> Scanner<'a> {
        Scanner {
            window_days,
            session_limit: 40,
            now,
            calendar: Calendar::Local,
            home: home.to_path_buf(),
            claude_config: None,
            codex_home: None,
            crush_global: crush::global_data_directory(home, None, None),
            cache: None,
        }
    }

    /// The homes as this process's environment names them.
    pub fn with_environment(mut self) -> Scanner<'a> {
        let variable = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        self.claude_config = variable("CLAUDE_CONFIG_DIR");
        self.codex_home = variable("CODEX_HOME");
        self.crush_global =
            crush::global_data_directory(&self.home, variable("CRUSH_GLOBAL_DATA").as_deref(), variable("XDG_DATA_HOME").as_deref());
        self
    }

    fn cutoff(&self) -> f64 {
        self.calendar.add_days(self.calendar.start_of_day(self.now), -(self.window_days + 1))
    }

    /// Scans every requested provider. Providers are independent, so one unreadable log
    /// directory never costs the others their numbers.
    pub fn scan(&mut self, providers: &[Provider]) -> Vec<ProviderUsage> {
        let _trace = crate::trace::span(c"Usage history");
        providers
            .iter()
            .map(|provider| match provider {
                Provider::ClaudeCode => self.scan_claude(),
                Provider::Codex => self.scan_codex(),
                Provider::Droid => self.scan_droid(),
                Provider::Crush => self.scan_crush(),
            })
            .collect()
    }

    fn started(&self, provider: Provider) -> ProviderUsage {
        ProviderUsage { scanned_at: self.now, ..ProviderUsage::new(provider) }
    }

    fn read(&mut self, file: &Path, provider: Provider, parse: fn(&Path) -> FileRecords) -> Arc<FileRecords> {
        match self.cache.as_deref_mut() {
            Some(cache) => cache.read(file, provider, || parse(file)),
            None => Arc::new(parse(file)),
        }
    }

    /// Claude Code honours `CLAUDE_CONFIG_DIR`, and older installs used `~/.config/claude`. All
    /// of them are scanned; the deduplication makes an overlap harmless.
    fn claude_roots(&self) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = self
            .claude_config
            .iter()
            .flat_map(|configured| configured.split(','))
            .map(|part| Path::new(part.trim()).join("projects"))
            .collect();
        roots.push(self.home.join(".claude/projects"));
        roots.push(self.home.join(".config/claude/projects"));
        roots
    }

    pub fn scan_claude(&mut self) -> ProviderUsage {
        let mut out = self.started(Provider::ClaudeCode);
        let roots: Vec<PathBuf> = self.claude_roots().into_iter().filter(|root| root.exists()).collect();
        if roots.is_empty() {
            return out;
        }
        out.detected = true;
        let mut acc = Accumulator::new(self.calendar, self.session_limit);
        // One API request is logged once per content block; the id pair identifies the request.
        let mut seen: HashSet<String> = HashSet::new();
        for root in roots {
            for file in self.jsonl_files(&root, 2) {
                out.file_count += 1;
                let mut project = decode_encoded_path(&folder_name(&file));
                let records = self.read(&file, Provider::ClaudeCode, parse_claude);
                // Deduplicated while folding, across files and cache hits alike. Even an
                // unreadable timestamp claims the key.
                for event in &records.events {
                    let Some(key) = &event.deduplication_key else { continue };
                    if !seen.insert(key.clone()) {
                        continue;
                    }
                    let Some(date) = event.date else { continue };
                    if let Some(cwd) = &event.project {
                        project = cwd.clone();
                    }
                    acc.add(date, event, &project);
                }
            }
        }
        acc.finish(&mut out);
        out
    }

    pub fn scan_codex(&mut self) -> ProviderUsage {
        let mut out = self.started(Provider::Codex);
        let root = self.codex_home.as_ref().map(PathBuf::from).unwrap_or_else(|| self.home.join(".codex")).join("sessions");
        if !root.exists() {
            return out;
        }
        out.detected = true;
        let mut acc = Accumulator::new(self.calendar, self.session_limit);
        let mut newest: Option<Limits> = None;
        for file in self.jsonl_files(&root, 5) {
            out.file_count += 1;
            let records = self.read(&file, Provider::Codex, parse_codex);
            records.events.iter().for_each(|event| acc.add_event(event));
            if let Some(limits) = &records.newest_limits {
                if newest.as_ref().is_none_or(|n| limits.date > n.date) {
                    newest = Some(limits.clone());
                }
            }
        }
        acc.finish(&mut out);
        if let Some(limits) = newest {
            (out.limits, out.plan_name, out.extra) = (limits.windows, limits.plan, limits.credits);
        }
        out
    }

    pub fn scan_droid(&mut self) -> ProviderUsage {
        let mut out = self.started(Provider::Droid);
        let root = self.home.join(".factory/sessions");
        if !root.exists() {
            return out;
        }
        out.detected = true;
        let mut acc = Accumulator::new(self.calendar, self.session_limit);
        for file in self.jsonl_files(&root, 2) {
            out.file_count += 1;
            let records = self.read(&file, Provider::Droid, parse_droid);
            records.events.iter().for_each(|event| acc.add_event(event));
        }
        acc.finish(&mut out);
        out
    }

    /// Crush's databases, from its project registry. Each assistant message written inside the
    /// window is one turn (zero tokens: none are recorded). A session's cost is Crush's own
    /// figure — its sub-agents' included — counted once, on the last turn of the session and
    /// its sub-agents, the only date the database gives it. A session that began before the
    /// window and was active in it therefore brings its whole cost into the window.
    ///
    /// Not through the record cache: that is keyed by one file's stamp, and a database changes
    /// in its write-ahead log first. The query reads only the window's messages' four columns.
    pub fn scan_crush(&mut self) -> ProviderUsage {
        let mut out = self.started(Provider::Crush);
        if !self.crush_global.exists() {
            return out;
        }
        out.detected = true;
        let cutoff = self.cutoff();
        let mut acc = Accumulator::new(self.calendar, self.session_limit);
        let mut seen: HashSet<PathBuf> = HashSet::new();
        for project in crush::registered_projects(&self.crush_global) {
            let database = project.database();
            if !seen.insert(database.clone()) {
                continue;
            }
            let Some(stamp) = crush::stamp(&database) else { continue };
            let newest = stamp.database.modified.max(stamp.wal.map(|w| w.modified).unwrap_or(f64::MIN));
            if newest < cutoff {
                continue;
            }
            let Some((sessions, messages)) = crush::assistant_messages(&database, cutoff) else { continue };
            out.file_count += 1;

            let by_id: HashMap<&str, &crush::Session> = sessions.iter().map(|s| (s.id.as_str(), s)).collect();
            let root = |id: &str| {
                let mut current = by_id.get(id).copied()?;
                for _ in 0..16 {
                    let Some(next) = current.parent_id.as_deref().and_then(|parent| by_id.get(parent).copied()) else { break };
                    current = next;
                }
                Some(current)
            };
            let name = last_component(&project.path);
            let mut events: Vec<Event> = Vec::new();
            let mut last_index: HashMap<&str, usize> = HashMap::new();
            for (session_id, model, at) in &messages {
                let Some(session) = root(session_id) else { continue };
                last_index.insert(session.id.as_str(), events.len());
                events.push(Event {
                    date: Some(*at),
                    model: model.clone().filter(|m| !m.is_empty()).unwrap_or_else(|| "unknown".to_string()),
                    tokens: Tokens::default(),
                    cache_write_1h: 0,
                    session_id: session.id.clone(),
                    project: Some(name.clone()),
                    title: crush::title(&session.title),
                    deduplication_key: None,
                    recorded_cost_usd: Some(0.0),
                });
            }
            for (session_id, index) in last_index {
                events[index].recorded_cost_usd = Some(by_id.get(session_id).map(|s| s.cost).unwrap_or(0.0));
            }
            events.iter().for_each(|event| acc.add_event(event));
        }
        acc.finish(&mut out);
        out
    }

    /// Every `.jsonl` under `root` written inside the window. `max_depth` keeps the walk out of
    /// the caches and browser profiles that sit next to these log directories; hidden files and
    /// folders are passed over.
    fn jsonl_files(&self, root: &Path, max_depth: usize) -> Vec<PathBuf> {
        fn walk(folder: &Path, level: usize, max_depth: usize, cutoff: f64, files: &mut Vec<PathBuf>) {
            let Ok(entries) = std::fs::read_dir(folder) else { return };
            let mut entries: Vec<_> = entries.flatten().collect();
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                if entry.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                let path = entry.path();
                let Ok(info) = std::fs::metadata(&path) else { continue };
                if info.is_dir() {
                    if level < max_depth {
                        walk(&path, level + 1, max_depth, cutoff, files);
                    }
                } else if path.extension().is_some_and(|ext| ext == "jsonl")
                    && info.modified().map(time::seconds_of).is_ok_and(|modified| modified >= cutoff)
                {
                    files.push(path);
                }
            }
        }
        let mut files = Vec::new();
        walk(root, 1, max_depth, self.cutoff(), &mut files);
        files
    }
}

// MARK: The tab's state

/// What Silicon Burn holds between scans: the snapshot on screen and the records behind it.
/// A scan reads files and belongs on a thread that is not the window's; this is the state it
/// is taken from and published into.
#[derive(Default)]
pub struct Burn {
    pub snapshot: Snapshot,
    pub records: RecordCache,
    /// When Anthropic was last asked for the Claude plan's windows.
    pub last_limits_fetch: Option<f64>,
}

impl Burn {
    /// The snapshot the last launch left, so the tab has something to paint before a scan.
    pub fn load(dir: &Path) -> Burn {
        Burn { snapshot: Snapshot::load(dir), ..Burn::default() }
    }

    /// Whether a refresh would read anything: `max_age` keeps coming back to the tab from
    /// re-reading a few hundred megabytes for nothing; Refresh forces.
    pub fn is_stale(&self, force: bool, max_age: f64, now: f64) -> bool {
        force || now - self.snapshot.generated_at >= max_age
    }

    /// Reads every enabled provider's logs and publishes the result. Quota windows come from
    /// elsewhere (Codex's own logs, Anthropic's endpoint) and outlive a scan, so a fresh scan
    /// inherits what the last fetch found rather than blanking them. False when nothing was read.
    pub fn refresh(&mut self, settings: &BurnSettings, scanner: Scanner, force: bool, max_age: f64) -> bool {
        let now = scanner.now;
        if !self.is_stale(force, max_age, now) {
            return false;
        }
        let providers = settings.enabled();
        if providers.is_empty() {
            self.snapshot = Snapshot { providers: Vec::new(), generated_at: now };
            return true;
        }
        let mut scanner = Scanner { window_days: settings.window.days(), cache: Some(&mut self.records), ..scanner };
        let scanned = scanner.scan(&providers);
        self.publish(scanned, now);
        true
    }

    /// Takes a scan's result, keeping the limits the previous snapshot had where the scan
    /// brought none.
    pub fn publish(&mut self, scanned: Vec<ProviderUsage>, now: f64) {
        let providers = scanned
            .into_iter()
            .map(|mut provider| {
                if let Some(previous) = self.snapshot.provider(provider.provider).filter(|_| provider.limits.is_empty()) {
                    provider.limits = previous.limits.clone();
                    provider.plan_name = previous.plan_name.clone().or(provider.plan_name);
                    provider.extra = previous.extra.clone().or(provider.extra);
                    provider.limits_error = previous.limits_error.clone();
                }
                provider
            })
            .collect();
        self.snapshot = Snapshot { providers, generated_at: now };
    }

    /// Whether Anthropic should be asked now for the Claude plan's windows. Codex needs no
    /// equivalent — its limits ride along in the logs the scanner already read.
    pub fn wants_claude_limits(&self, settings: &BurnSettings, force: bool, max_age: f64, now: f64) -> bool {
        settings.claude_limits
            && settings.is_enabled(Provider::ClaudeCode)
            && self.snapshot.provider(Provider::ClaudeCode).is_some_and(|p| p.detected)
            && (force || self.last_limits_fetch.is_none_or(|last| now - last >= max_age))
    }

    /// What asking Anthropic gave. A failure is a note on the Claude page; the local token and
    /// cost figures are unaffected.
    pub fn take_claude_limits(&mut self, result: Result<PlanLimits, String>, now: f64) {
        self.last_limits_fetch = Some(now);
        let Some(provider) = self.snapshot.provider_mut(Provider::ClaudeCode) else { return };
        match result {
            Ok(found) => {
                (provider.limits, provider.plan_name, provider.extra, provider.limits_error) =
                    (found.limits, found.plan_name, found.extra, None);
            }
            Err(error) => provider.limits_error = Some(error),
        }
    }

    /// Switching the limits off takes the gauges off the Claude page.
    pub fn clear_claude_limits(&mut self) {
        if let Some(provider) = self.snapshot.provider_mut(Provider::ClaudeCode) {
            (provider.limits, provider.plan_name, provider.extra, provider.limits_error) = (Vec::new(), None, None, None);
        }
    }

    /// The providers the sidebar lists, always in catalog order so the list does not reshuffle
    /// as scans land; one never scanned is listed as not detected.
    pub fn providers(&self, settings: &BurnSettings) -> Vec<ProviderUsage> {
        settings.enabled().into_iter().map(|id| self.snapshot.provider(id).cloned().unwrap_or_else(|| ProviderUsage::new(id))).collect()
    }

    /// Every enabled provider's days as one series — what the Overview charts and the Token
    /// Billionaire counter are worked out from.
    pub fn combined_days(&self, settings: &BurnSettings) -> Vec<DayUsage> {
        let providers = self.providers(settings);
        merged(&providers.iter().map(|p| p.days.as_slice()).collect::<Vec<_>>())
    }
}

impl crate::Engine {
    pub fn burn_settings(&self) -> BurnSettings {
        BurnSettings::from_json(self.state.extra.get("settings"))
    }

    /// Changes Silicon Burn's settings, saving only when something changed. True when it did.
    pub fn update_burn_settings(&mut self, change: impl FnOnce(&mut BurnSettings)) -> bool {
        let before = self.burn_settings();
        let mut after = before.clone();
        change(&mut after);
        if after == before {
            return false;
        }
        let settings = self.state.extra.entry("settings".to_string()).or_insert_with(|| json!({}));
        let Some(settings) = settings.as_object_mut() else { return false };
        after.write_into(settings);
        self.save_quietly();
        true
    }

    /// Switches a provider on or off. Leaving the page of a provider that was just switched off
    /// would strand the sidebar, so it goes back to the Overview.
    pub fn set_ai_provider(&mut self, id: Provider, enabled: bool) -> bool {
        self.update_burn_settings(|settings| {
            settings.set_enabled(id, enabled);
            if !enabled && settings.page == Page::Provider(id) {
                settings.page = Page::Overview;
            }
        })
    }
}

#[cfg(test)]
mod tests;

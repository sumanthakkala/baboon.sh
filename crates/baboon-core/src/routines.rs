//! Routines: the user's named, per-project runs of a skill, by hand or on a schedule.
//!
//! Here is everything about one that is not the run itself: the record as the settings keep
//! it, the schedule's arithmetic, the message a run sends, and what the half-minute look at
//! the schedules decides. A run is the real CLI in a hosted terminal — never an API call — so
//! starting one is handed in by whoever owns the terminals.

use crate::engine::Engine;
use crate::models::Project;
use crate::time::{civil_from_days, days_from_civil, from_unix, parse_iso};
use serde_json::{json, Map, Value};
use uuid::Uuid;

/// The calendar a schedule is read in: the Mac's own, or a fixed offset from UTC for a test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Local,
    Fixed(i64),
}

impl Zone {
    /// The calendar day `seconds` falls on.
    pub fn day(self, seconds: i64) -> (i64, i64, i64) {
        match self {
            Zone::Fixed(offset) => civil_from_days((seconds + offset).div_euclid(86_400)),
            Zone::Local => {
                let mut tm: libc::tm = unsafe { std::mem::zeroed() };
                let at = seconds as libc::time_t;
                // SAFETY: both pointers are to values that live for the call.
                unsafe { libc::localtime_r(&at, &mut tm) };
                (i64::from(tm.tm_year) + 1900, i64::from(tm.tm_mon) + 1, i64::from(tm.tm_mday))
            }
        }
    }

    /// The moment a wall-clock time on a calendar day is.
    pub fn at(self, (year, month, day): (i64, i64, i64), hour: i64, minute: i64) -> i64 {
        match self {
            Zone::Fixed(offset) => days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 - offset,
            Zone::Local => {
                let mut tm: libc::tm = unsafe { std::mem::zeroed() };
                tm.tm_year = (year - 1900) as libc::c_int;
                tm.tm_mon = (month - 1) as libc::c_int;
                tm.tm_mday = day as libc::c_int;
                tm.tm_hour = hour as libc::c_int;
                tm.tm_min = minute as libc::c_int;
                // Whether daylight time holds that day is the system's to say.
                tm.tm_isdst = -1;
                // SAFETY: `tm` is a valid, initialised value.
                unsafe { libc::mktime(&mut tm) }
            }
        }
    }
}

/// 1 for Sunday to 7 for Saturday, as the settings write a weekday.
fn weekday(day: (i64, i64, i64)) -> i64 {
    (days_from_civil(day.0, day.1, day.2) + 4).rem_euclid(7) + 1
}

fn shifted(day: (i64, i64, i64), by: i64) -> (i64, i64, i64) {
    civil_from_days(days_from_civil(day.0, day.1, day.2) + by)
}

// MARK: The schedule

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Say it is time, and wait for the user.
    Remind,
    /// Start the run.
    Run,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule {
    pub enabled: bool,
    pub hour: i64,
    pub minute: i64,
    /// 1 for Sunday to 7 for Saturday.
    pub weekdays: Vec<i64>,
    pub mode: Mode,
}

impl Default for Schedule {
    fn default() -> Schedule {
        Schedule { enabled: false, hour: 9, minute: 0, weekdays: vec![2, 3, 4, 5, 6], mode: Mode::Remind }
    }
}

impl Schedule {
    /// How late an occurrence can still be acted on: one missed while the Mac slept through the
    /// morning still happens; yesterday's does not happen today.
    pub const GRACE: i64 = 12 * 3600;

    pub fn from_json(value: &Value) -> Schedule {
        let Some(object) = value.as_object() else { return Schedule::default() };
        let number = |key: &str, otherwise: i64, most: i64| object.get(key).and_then(Value::as_i64).unwrap_or(otherwise).clamp(0, most);
        Schedule {
            enabled: object.get("enabled").and_then(Value::as_bool).unwrap_or(false),
            hour: number("hour", 9, 23),
            minute: number("minute", 0, 59),
            weekdays: match object.get("weekdays").and_then(Value::as_array) {
                Some(days) => days.iter().filter_map(Value::as_i64).filter(|d| (1..=7).contains(d)).collect(),
                None => vec![2, 3, 4, 5, 6],
            },
            mode: if object.get("mode").and_then(Value::as_str) == Some("run") { Mode::Run } else { Mode::Remind },
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "enabled": self.enabled, "hour": self.hour, "minute": self.minute, "weekdays": self.weekdays,
            "mode": if self.mode == Mode::Run { "run" } else { "remind" },
        })
    }

    fn time_on(&self, day: (i64, i64, i64), zone: Zone) -> Option<i64> {
        self.weekdays.contains(&weekday(day)).then(|| zone.at(day, self.hour, self.minute))
    }

    /// The latest scheduled time at or before `now`, within the last week.
    pub fn occurrence_at_or_before(&self, now: i64, zone: Zone) -> Option<i64> {
        let today = zone.day(now);
        (0..=7).filter_map(|back| self.time_on(shifted(today, -back), zone)).find(|at| *at <= now)
    }

    /// The next scheduled time after `now`.
    pub fn next_after(&self, now: i64, zone: Zone) -> Option<i64> {
        if !self.enabled {
            return None;
        }
        let today = zone.day(now);
        (0..=7).filter_map(|ahead| self.time_on(shifted(today, ahead), zone)).find(|at| *at > now)
    }

    /// The occurrence to act on now: the latest one, not yet handled, and not too long ago.
    pub fn due(&self, now: i64, handled: Option<i64>, zone: Zone) -> Option<i64> {
        if !self.enabled || self.weekdays.is_empty() {
            return None;
        }
        let at = self.occurrence_at_or_before(now, zone)?;
        if handled.is_some_and(|handled| handled >= at) || now - at > Self::GRACE {
            return None;
        }
        Some(at)
    }

    pub fn time(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }

    /// "Weekdays at 09:00".
    pub fn summary(&self) -> String {
        const SYMBOLS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        let mut days = self.weekdays.clone();
        days.sort();
        days.dedup();
        let when = match days.as_slice() {
            [] => return "No days chosen".into(),
            [1, 2, 3, 4, 5, 6, 7] => "Every day".to_string(),
            [2, 3, 4, 5, 6] => "Weekdays".to_string(),
            [1, 7] => "Weekends".to_string(),
            // Monday first, as a work week reads.
            _ => {
                [2, 3, 4, 5, 6, 7, 1].iter().filter(|d| days.contains(d)).map(|d| SYMBOLS[(*d - 1) as usize]).collect::<Vec<_>>().join(", ")
            }
        };
        format!("{when} at {}", self.time())
    }
}

// MARK: The record

fn agent_title(agent: &str) -> &'static str {
    match agent {
        "codex" => "Codex",
        "droid" => "Droid",
        "crush" => "Crush",
        _ => "Claude Code",
    }
}

/// One routine as the settings keep it. Keys this build does not know are carried through a
/// save unchanged.
#[derive(Debug, Clone, PartialEq)]
pub struct Routine {
    pub id: Uuid,
    pub name: String,
    pub project_id: Uuid,
    /// The repository whose main checkout it runs in; the project's first when unset or gone.
    pub repo_name: Option<String>,
    /// `claudeCode`, `codex`, `droid` or `crush`.
    pub agent: String,
    pub skill_id: Option<String>,
    /// `/plugin:skill` or `$skill`; empty for a message of the user's own.
    pub invocation: String,
    pub skill_name: Option<String>,
    pub prompt: String,
    pub schedule: Schedule,
    /// The latest occurrence already acted on, in seconds since 1970.
    pub handled_through: Option<i64>,
    /// The occurrence a reminder is standing for.
    pub due: Option<i64>,
    pub last_run_at: Option<i64>,
    pub last_terminal: Option<String>,
    pub last_session_id: Option<String>,
    pub last_run_scheduled: bool,
    /// What the card says about the last attempt, when there is something to say.
    pub note: Option<String>,
    extra: Map<String, Value>,
}

const KEYS: [&str; 17] = [
    "id",
    "name",
    "projectID",
    "repoName",
    "agent",
    "skillID",
    "invocation",
    "skillName",
    "prompt",
    "schedule",
    "handledThrough",
    "due",
    "lastRunAt",
    "lastTerminal",
    "lastSessionID",
    "lastRunScheduled",
    "note",
];

impl Routine {
    pub fn new(name: &str, project_id: Uuid) -> Routine {
        Routine {
            id: Uuid::new_v4(),
            name: name.to_string(),
            project_id,
            repo_name: None,
            agent: "claudeCode".into(),
            skill_id: None,
            invocation: String::new(),
            skill_name: None,
            prompt: "{invocation}".into(),
            schedule: Schedule::default(),
            handled_through: None,
            due: None,
            last_run_at: None,
            last_terminal: None,
            last_session_id: None,
            last_run_scheduled: false,
            note: None,
            extra: Map::new(),
        }
    }

    /// A record that cannot be read (no project) is `None`: dropped, not a reason to lose the rest.
    pub fn from_json(value: &Value) -> Option<Routine> {
        let object = value.as_object()?;
        let text = |key: &str| object.get(key).and_then(Value::as_str).map(str::to_string);
        let date = |key: &str| object.get(key).and_then(Value::as_str).and_then(parse_iso).map(|t| t as i64);
        let agent = text("agent")
            .filter(|a| ["codex", "claudeCode", "droid", "crush"].contains(&a.as_str()))
            .unwrap_or_else(|| "claudeCode".into());
        Some(Routine {
            id: text("id").and_then(|id| Uuid::parse_str(&id).ok()).unwrap_or_else(Uuid::new_v4),
            name: text("name").unwrap_or_else(|| "Routine".into()),
            project_id: Uuid::parse_str(object.get("projectID")?.as_str()?).ok()?,
            repo_name: text("repoName"),
            agent,
            skill_id: text("skillID"),
            invocation: text("invocation").unwrap_or_default(),
            skill_name: text("skillName"),
            prompt: text("prompt").unwrap_or_else(|| "{invocation}".into()),
            schedule: Schedule::from_json(object.get("schedule").unwrap_or(&Value::Null)),
            handled_through: date("handledThrough"),
            due: date("due"),
            last_run_at: date("lastRunAt"),
            last_terminal: text("lastTerminal"),
            last_session_id: text("lastSessionID"),
            last_run_scheduled: object.get("lastRunScheduled").and_then(Value::as_bool).unwrap_or(false),
            note: text("note"),
            extra: object.iter().filter(|(key, _)| !KEYS.contains(&key.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect(),
        })
    }

    pub fn to_json(&self) -> Value {
        let mut out = self.extra.clone();
        let mut set = |key: &str, value: Value| {
            if !value.is_null() {
                out.insert(key.to_string(), value);
            }
        };
        let date = |at: Option<i64>| at.map(from_unix).map(Value::String).unwrap_or(Value::Null);
        set("id", json!(self.id.to_string().to_uppercase()));
        set("name", json!(self.name));
        set("projectID", json!(self.project_id.to_string().to_uppercase()));
        set("repoName", json!(self.repo_name));
        set("agent", json!(self.agent));
        set("skillID", json!(self.skill_id));
        set("invocation", json!(self.invocation));
        set("skillName", json!(self.skill_name));
        set("prompt", json!(self.prompt));
        set("schedule", self.schedule.to_json());
        set("handledThrough", date(self.handled_through));
        set("due", date(self.due));
        set("lastRunAt", date(self.last_run_at));
        set("lastTerminal", json!(self.last_terminal));
        set("lastSessionID", json!(self.last_session_id));
        set("lastRunScheduled", json!(self.last_run_scheduled));
        set("note", json!(self.note));
        Value::Object(out)
    }

    /// "/kit:standup · Claude Code".
    pub fn what_it_runs(&self) -> String {
        let what =
            if !self.invocation.is_empty() { self.invocation.as_str() } else { self.skill_name.as_deref().unwrap_or("Your own message") };
        format!("{what} · {}", agent_title(&self.agent))
    }
}

// MARK: The message

/// What a routine's message can say about where and when it runs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Subject {
    pub project: String,
    pub repo: String,
    pub path: String,
    pub repos: Vec<String>,
    pub root: String,
    pub last_run: Option<i64>,
}

pub const PLACEHOLDERS: [(&str, &str); 8] = [
    ("{invocation}", "the skill: /plugin:skill or $skill"),
    ("{project}", "the project's name"),
    ("{repo}", "the repository it runs in"),
    ("{path}", "that repository's folder"),
    ("{repos}", "every repository folder of the project"),
    ("{root}", "the project's root folder"),
    ("{today}", "today, YYYY-MM-DD"),
    ("{since}", "the day of the last run (yesterday before the first), YYYY-MM-DD"),
];

pub fn day_text(seconds: i64, zone: Zone) -> String {
    let (year, month, day) = zone.day(seconds);
    format!("{year:04}-{month:02}-{day:02}")
}

/// The message with its placeholders filled in.
pub fn render(template: &str, invocation: &str, subject: &Subject, now: i64, zone: Zone) -> String {
    let since = match subject.last_run {
        Some(at) => day_text(at, zone),
        None => {
            let (year, month, day) = shifted(zone.day(now), -1);
            format!("{year:04}-{month:02}-{day:02}")
        }
    };
    let values = [
        ("{invocation}", invocation.to_string()),
        ("{project}", subject.project.clone()),
        ("{repo}", subject.repo.clone()),
        ("{path}", subject.path.clone()),
        ("{repos}", subject.repos.join(" ")),
        ("{root}", subject.root.clone()),
        ("{today}", day_text(now, zone)),
        ("{since}", since),
    ];
    // Every placeholder is replaced in the template as written, never in a value put in.
    let mut out = String::new();
    let mut rest = template;
    'scan: while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        for (key, value) in &values {
            if rest.starts_with(key) {
                out.push_str(value);
                rest = &rest[key.len()..];
                continue 'scan;
            }
        }
        out.push('{');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out.trim().to_string()
}

// MARK: In the settings

/// What the half-minute look decided about one routine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// A reminder: "Time for <name>", waiting on the user.
    Due { id: Uuid, title: String, body: String },
    /// A scheduled run started, or could not.
    Ran { id: Uuid, title: String, body: String },
    /// The last run was still at work, so this one did not start; said on the card only.
    Skipped { id: Uuid },
}

impl Engine {
    /// Every routine in the settings, in their order. A record that cannot be read is left out.
    pub fn routines(&self) -> Vec<Routine> {
        let list = self.state.extra.get("settings").and_then(|s| s.get("routines")).and_then(Value::as_array);
        list.map(|items| items.iter().filter_map(Routine::from_json).collect()).unwrap_or_default()
    }

    pub fn routine(&self, id: Uuid) -> Option<Routine> {
        self.routines().into_iter().find(|r| r.id == id)
    }

    pub fn routines_in(&self, project: Uuid) -> Vec<Routine> {
        self.routines().into_iter().filter(|r| r.project_id == project).collect()
    }

    pub fn due_routine_count(&self) -> usize {
        self.routines().iter().filter(|r| r.due.is_some()).count()
    }

    fn write_routines(&mut self, routines: &[Routine]) {
        let settings = self.state.extra.entry("settings".to_string()).or_insert_with(|| json!({}));
        if let Some(settings) = settings.as_object_mut() {
            settings.insert("routines".into(), Value::Array(routines.iter().map(Routine::to_json).collect()));
        }
        self.save_quietly();
    }

    /// Changes one routine; nothing is written when nothing changed.
    fn update_routine(&mut self, id: Uuid, change: impl FnOnce(&mut Routine)) {
        let mut routines = self.routines();
        let Some(index) = routines.iter().position(|r| r.id == id) else { return };
        let before = routines[index].clone();
        change(&mut routines[index]);
        if routines[index] != before {
            self.write_routines(&routines);
        }
    }

    /// Saves an edited routine, new or not. A schedule that changed is handled through now:
    /// a time already past today does not fire the moment it is saved.
    pub fn save_routine(&mut self, edited: &Routine, now: i64) {
        let mut routine = edited.clone();
        routine.name = Some(routine.name.trim()).filter(|n| !n.is_empty()).unwrap_or("Routine").to_string();
        let mut routines = self.routines();
        let previous = routines.iter().position(|r| r.id == routine.id);
        if previous.map(|i| &routines[i].schedule) != Some(&routine.schedule) {
            routine.handled_through = Some(now);
            if !routine.schedule.enabled {
                routine.due = None;
            }
        }
        match previous {
            Some(index) if routines[index] == routine => return,
            Some(index) => routines[index] = routine,
            None => routines.push(routine),
        }
        self.write_routines(&routines);
    }

    /// A copy with its schedule off: two routines never fire for one intention.
    pub fn duplicate_routine(&mut self, id: Uuid) -> Option<Uuid> {
        let mut routines = self.routines();
        let original = routines.iter().find(|r| r.id == id)?.clone();
        let mut copy = Routine::new(&format!("{} copy", original.name), original.project_id);
        copy.repo_name = original.repo_name;
        copy.agent = original.agent;
        copy.skill_id = original.skill_id;
        copy.invocation = original.invocation;
        copy.skill_name = original.skill_name;
        copy.prompt = original.prompt;
        copy.schedule = Schedule { enabled: false, ..original.schedule };
        let made = copy.id;
        routines.push(copy);
        self.write_routines(&routines);
        Some(made)
    }

    pub fn delete_routine(&mut self, id: Uuid) {
        let mut routines = self.routines();
        let before = routines.len();
        routines.retain(|r| r.id != id);
        if routines.len() != before {
            self.write_routines(&routines);
        }
    }

    /// Takes a reminder down without running.
    pub fn skip_due_routine(&mut self, id: Uuid) {
        self.update_routine(id, |r| {
            r.due = None;
            r.note = Some("Skipped".into());
        });
    }

    /// Where a routine runs: its project, the repository and that repository's main checkout.
    pub fn routine_place(&self, routine: &Routine) -> Option<(&Project, String, String)> {
        let project = self.state.projects.iter().find(|p| p.id == routine.project_id)?;
        let repo = routine.repo_name.as_deref().and_then(|name| project.repo(name)).or(project.repos.first())?;
        Some((project, repo.name.clone(), project.repo_path(&repo.name)))
    }

    /// The message a run sends.
    pub fn routine_prompt(&self, routine: &Routine, now: i64, zone: Zone) -> String {
        let Some((project, repo, path)) = self.routine_place(routine) else { return routine.prompt.clone() };
        let subject = Subject {
            project: project.name.clone(),
            repo,
            path,
            repos: project.repos.iter().map(|r| project.repo_path(&r.name)).collect(),
            root: project.root_path.clone(),
            last_run: routine.last_run_at,
        };
        render(&routine.prompt, &routine.invocation, &subject, now, zone)
    }

    /// Why a routine cannot run as it stands, or `None`.
    pub fn routine_unavailable_reason(&self, routine: &Routine) -> Option<String> {
        let Some((project, repo, _)) = self.routine_place(routine) else {
            let known = self.state.projects.iter().any(|p| p.id == routine.project_id);
            return Some(if known { "Its project has no repositories" } else { "Its project is no longer in Baboon.sh" }.to_string());
        };
        if let Some(wanted) = routine.repo_name.as_deref().filter(|wanted| *wanted != repo) {
            return Some(format!("{wanted} is no longer one of {}'s repositories", project.name));
        }
        if routine.invocation.is_empty() && render(&routine.prompt, "", &Subject::default(), 0, Zone::Fixed(0)).is_empty() {
            return Some("It has no skill and no message".into());
        }
        None
    }

    /// Why a run cannot start right now even though the routine is sound: its folder is gone,
    /// or the repository's own copy of a plugin lacks the skill, which would open a session
    /// that only says "Unknown command". Looks at the disk, so not for a view.
    pub fn routine_start_problem(&self, routine: &Routine, places: &crate::skills::Places) -> Option<String> {
        let (_, _, path) = self.routine_place(routine)?;
        if !std::path::Path::new(&path).exists() {
            return Some(format!("{path} is not there"));
        }
        (routine.agent == "claudeCode").then(|| crate::skills::claude_skill_problem(&routine.invocation, &path, places)).flatten()
    }

    /// Records a run that started: by hand or by the schedule.
    pub fn routine_started(&mut self, id: Uuid, terminal: &str, session: Option<&str>, scheduled: bool, now: i64) {
        self.update_routine(id, |r| {
            r.last_run_at = Some(now);
            r.last_terminal = Some(terminal.to_string());
            r.last_session_id = session.map(str::to_string);
            r.last_run_scheduled = scheduled;
            r.due = None;
            r.note = None;
        });
    }

    /// Records why a run did not start, for the card.
    pub fn routine_refused(&mut self, id: Uuid, message: &str) {
        self.update_routine(id, |r| r.note = Some(format!("Could not start: {message}")));
    }

    /// The half-minute look. Each occurrence is acted on once: a reminder stands until the user
    /// answers it; a run starts unless the last one is still at work. `busy` says whether a
    /// routine's last run is, and `run` starts one in the background, answering why it could
    /// not when it could not.
    pub fn check_routine_schedules(
        &mut self,
        now: i64,
        zone: Zone,
        busy: &dyn Fn(&Routine) -> bool,
        run: &mut dyn FnMut(&mut Engine, &Routine) -> Option<String>,
    ) -> Vec<Notice> {
        let mut notices = Vec::new();
        for routine in self.routines() {
            let Some(at) = routine.schedule.due(now, routine.handled_through, zone) else { continue };
            let project = self.state.projects.iter().find(|p| p.id == routine.project_id).map(|p| p.name.clone()).unwrap_or_default();
            let about = [project, routine.what_it_runs()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ");
            match routine.schedule.mode {
                Mode::Remind => {
                    self.update_routine(routine.id, |r| {
                        r.handled_through = Some(at);
                        r.due = Some(at);
                        r.note = None;
                    });
                    notices.push(Notice::Due { id: routine.id, title: format!("Time for {}", routine.name), body: about });
                }
                Mode::Run => {
                    self.update_routine(routine.id, |r| r.handled_through = Some(at));
                    if busy(&routine) {
                        let time = routine.schedule.time();
                        self.update_routine(routine.id, |r| {
                            r.note = Some(format!("Skipped the {time} run: the last run was still at work"))
                        });
                        notices.push(Notice::Skipped { id: routine.id });
                        continue;
                    }
                    let failure = match self.routine_unavailable_reason(&routine) {
                        Some(reason) => Some(reason),
                        None => run(self, &routine),
                    };
                    if let Some(reason) = &failure {
                        self.routine_refused(routine.id, reason);
                    }
                    notices.push(Notice::Ran {
                        id: routine.id,
                        title: if failure.is_none() {
                            format!("{} started", routine.name)
                        } else {
                            format!("{} could not start", routine.name)
                        },
                        body: failure.unwrap_or(about),
                    });
                }
            }
        }
        notices
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UTC: Zone = Zone::Fixed(0);

    fn at(text: &str) -> i64 {
        parse_iso(text).unwrap() as i64
    }

    fn weekdays_at_nine() -> Schedule {
        Schedule { enabled: true, ..Schedule::default() }
    }

    #[test]
    fn an_occurrence_is_due_once_and_only_within_its_grace() {
        let schedule = weekdays_at_nine();
        // 2026-09-28 is a Monday.
        assert_eq!(weekday((2026, 9, 28)), 2);
        assert_eq!(schedule.due(at("2026-09-28T08:59:00Z"), None, UTC), None, "Friday's nine o'clock is long past its grace");
        assert_eq!(schedule.due(at("2026-09-28T09:00:00Z"), None, UTC), Some(at("2026-09-28T09:00:00Z")));
        assert_eq!(
            schedule.due(at("2026-09-28T20:59:00Z"), None, UTC),
            Some(at("2026-09-28T09:00:00Z")),
            "missed while the Mac slept, still today's"
        );
        assert_eq!(schedule.due(at("2026-09-28T21:00:01Z"), None, UTC), None, "twelve hours on, it is let go");
        assert_eq!(schedule.due(at("2026-09-28T10:00:00Z"), Some(at("2026-09-28T09:00:00Z")), UTC), None, "acted on once");
        assert_eq!(schedule.due(at("2026-09-29T09:30:00Z"), Some(at("2026-09-28T09:00:00Z")), UTC), Some(at("2026-09-29T09:00:00Z")));
        assert_eq!(schedule.due(at("2026-09-27T09:30:00Z"), None, UTC), None, "not on a Sunday");
        assert_eq!(Schedule { enabled: false, ..schedule.clone() }.due(at("2026-09-28T09:30:00Z"), None, UTC), None);
        assert_eq!(Schedule { weekdays: vec![], ..schedule.clone() }.due(at("2026-09-28T09:30:00Z"), None, UTC), None);

        assert_eq!(
            schedule.occurrence_at_or_before(at("2026-09-27T12:00:00Z"), UTC),
            Some(at("2026-09-25T09:00:00Z")),
            "Friday's, seen from Sunday"
        );
        assert_eq!(schedule.next_after(at("2026-09-25T09:00:00Z"), UTC), Some(at("2026-09-28T09:00:00Z")), "over the weekend");
        assert_eq!(schedule.next_after(at("2026-09-28T08:00:00Z"), UTC), Some(at("2026-09-28T09:00:00Z")));
        assert_eq!(Schedule { enabled: false, ..schedule }.next_after(at("2026-09-28T08:00:00Z"), UTC), None);
    }

    #[test]
    fn the_schedule_is_read_in_the_calendar_it_is_given() {
        // Nine in the morning five and a half hours ahead of UTC is 03:30 UTC.
        let east = Zone::Fixed(5 * 3600 + 1800);
        let schedule = weekdays_at_nine();
        assert_eq!(schedule.due(at("2026-09-28T03:29:00Z"), None, east), None);
        assert_eq!(schedule.due(at("2026-09-28T03:30:00Z"), None, east), Some(at("2026-09-28T03:30:00Z")));
        // Late Sunday in UTC is already Monday there.
        assert_eq!(east.day(at("2026-09-27T20:00:00Z")), (2026, 9, 28));
        assert_eq!(day_text(at("2026-09-27T20:00:00Z"), east), "2026-09-28");
        // The Mac's own calendar agrees with itself: a time made on a day falls on that day.
        let noon = Zone::Local.at((2026, 9, 28), 12, 0);
        assert_eq!(Zone::Local.day(noon), (2026, 9, 28));
        assert_eq!(Zone::Local.at((2026, 9, 28), 12, 30) - noon, 1800);
    }

    #[test]
    fn a_schedule_reads_what_the_settings_hold_and_says_itself_in_words() {
        assert_eq!(Schedule::from_json(&Value::Null), Schedule::default());
        let read = Schedule::from_json(&json!({ "enabled": true, "hour": 31, "minute": -4, "weekdays": [0, 1, 7, 9], "mode": "run" }));
        assert_eq!(read, Schedule { enabled: true, hour: 23, minute: 0, weekdays: vec![1, 7], mode: Mode::Run });
        assert_eq!(Schedule::from_json(&read.to_json()), read);
        assert_eq!(Schedule::from_json(&json!({ "mode": "sometimes" })).mode, Mode::Remind);
        assert_eq!(read.summary(), "Weekends at 23:00");
        assert_eq!(Schedule::default().summary(), "Weekdays at 09:00");
        assert_eq!(Schedule { weekdays: vec![7, 6, 5, 4, 3, 2, 1], ..Schedule::default() }.summary(), "Every day at 09:00");
        assert_eq!(Schedule { weekdays: vec![1, 4, 2], hour: 7, minute: 5, ..Schedule::default() }.summary(), "Mon, Wed, Sun at 07:05");
        assert_eq!(Schedule { weekdays: vec![], ..Schedule::default() }.summary(), "No days chosen");
    }

    #[test]
    fn a_message_has_its_placeholders_filled_in() {
        let subject = Subject {
            project: "Demo".into(),
            repo: "api".into(),
            path: "/p/api".into(),
            repos: vec!["/p/api".into(), "/p/web".into()],
            root: "/p".into(),
            last_run: None,
        };
        let now = at("2026-09-28T09:00:00Z");
        let template = "  {invocation} for {project}/{repo} at {path}\nall: {repos} under {root}; {today} since {since} {unknown} {\n";
        assert_eq!(
            render(template, "/kit:standup", &subject, now, UTC),
            "/kit:standup for Demo/api at /p/api\nall: /p/api /p/web under /p; 2026-09-28 since 2026-09-27 {unknown} {"
        );
        let ran = Subject { last_run: Some(at("2026-09-25T17:00:00Z")), ..subject.clone() };
        assert_eq!(render("{since}", "", &ran, now, UTC), "2026-09-25");
        // A value that looks like a placeholder is not filled in again.
        let odd = Subject { project: "{repo}".into(), ..subject };
        assert_eq!(render("{project}", "", &odd, now, UTC), "{repo}");
        assert_eq!(render("{invocation}", "", &Subject::default(), now, UTC), "");
        assert_eq!(PLACEHOLDERS.len(), 8);
    }

    #[test]
    fn a_record_round_trips_and_keeps_what_it_does_not_know() {
        let stored = json!({
            "id": "0A0A0A0A-0000-4000-8000-000000000001", "name": "Standup", "projectID": "11111111-1111-1111-1111-111111111111",
            "repoName": "api", "agent": "codex", "invocation": "$standup", "prompt": "{invocation} since {since}",
            "schedule": { "enabled": true, "hour": 8, "minute": 30, "weekdays": [2, 4], "mode": "run" },
            "handledThrough": "2026-09-28T08:30:00Z", "lastRunAt": "2026-09-28T08:30:05Z", "lastRunScheduled": true,
            "somethingNewer": { "kept": true }
        });
        let routine = Routine::from_json(&stored).unwrap();
        assert_eq!((routine.name.as_str(), routine.agent.as_str(), routine.schedule.hour), ("Standup", "codex", 8));
        assert_eq!((routine.handled_through, routine.due, routine.last_run_scheduled), (Some(at("2026-09-28T08:30:00Z")), None, true));
        assert_eq!(routine.what_it_runs(), "$standup · Codex");
        assert_eq!(routine.to_json(), stored, "what was read is what is written, the unknown key with it");

        let bare = Routine::from_json(&json!({ "projectID": "11111111-1111-1111-1111-111111111111", "agent": "somethingElse" })).unwrap();
        assert_eq!((bare.name.as_str(), bare.agent.as_str(), bare.prompt.as_str()), ("Routine", "claudeCode", "{invocation}"));
        assert_eq!(bare.what_it_runs(), "Your own message · Claude Code");
        assert!(Routine::from_json(&json!({ "name": "No project" })).is_none());
        assert!(Routine::from_json(&json!("text")).is_none());
    }

    struct Home(std::path::PathBuf);

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const PROJECT: &str = "11111111-1111-1111-1111-111111111111";

    fn engine(label: &str, repos: &[&str]) -> (Engine, Home) {
        let home = std::env::temp_dir().join(format!("baboon-routines-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let state = json!({
            "settings": { "themeID": "ember", "routines": [{ "name": "Unreadable" }] },
            "selectedProjectID": PROJECT,
            "projects": [{
                "id": PROJECT, "name": "Demo", "rootPath": "/p", "createdAt": "2026-12-18T00:00:00Z", "worktreesSuffix": ".worktrees",
                "repos": repos.iter().map(|name| json!({ "name": name })).collect::<Vec<_>>()
            }],
            "pods": []
        });
        std::fs::write(home.join("state.json"), serde_json::to_vec(&state).unwrap()).unwrap();
        (Engine::open(&home).unwrap(), Home(home))
    }

    fn saved(home: &Home) -> Value {
        serde_json::from_slice(&std::fs::read(home.0.join("state.json")).unwrap()).unwrap()
    }

    #[test]
    fn a_run_is_refused_when_its_folder_is_gone_and_review_settings_keep_their_neighbours() {
        let (mut engine, home) = engine("start", &["api"]);
        let routine = Routine::new("Standup", Uuid::parse_str(PROJECT).unwrap());
        let places = crate::skills::Places::at(&home.0);
        assert_eq!(engine.routine_start_problem(&routine, &places).as_deref(), Some("/p/api is not there"));

        let written = std::fs::metadata(home.0.join("state.json")).unwrap().modified().unwrap();
        engine.update_review_settings(|_| {});
        assert_eq!(std::fs::metadata(home.0.join("state.json")).unwrap().modified().unwrap(), written, "no change, no write");
        engine.update_review_settings(|review| {
            review.seen = crate::review_settings::Settings::appending(&["acme/api#1@5".into()], &review.seen);
            review.badge = false;
        });
        let stored = saved(&home);
        assert_eq!(stored["settings"]["review"]["seen"], json!(["acme/api#1@5"]));
        assert_eq!(stored["settings"]["review"]["addOns"][0]["id"], "verdict");
        assert_eq!(stored["settings"]["themeID"], "ember");
        assert!(!engine.review_settings().badge);
    }

    #[test]
    fn saving_a_schedule_never_fires_a_time_already_past() {
        let (mut engine, home) = engine("save", &["api", "web"]);
        assert!(engine.routines().is_empty(), "a record that cannot be read is left out");
        let project = Uuid::parse_str(PROJECT).unwrap();
        let mut routine = Routine::new("  ", project);
        routine.invocation = "/kit:standup".into();
        routine.schedule = weekdays_at_nine();
        let now = at("2026-09-28T10:00:00Z");
        engine.save_routine(&routine, now);
        let kept = engine.routine(routine.id).unwrap();
        assert_eq!((kept.name.as_str(), kept.handled_through), ("Routine", Some(now)));
        assert_eq!(kept.schedule.due(now + 60, kept.handled_through, UTC), None, "nine was before the save");
        assert_eq!(saved(&home)["settings"]["routines"][0]["schedule"]["hour"], 9);
        assert_eq!(saved(&home)["settings"]["themeID"], "ember", "the other settings are untouched");

        // The same again writes nothing; a new name leaves the schedule's mark alone.
        let written = std::fs::metadata(home.0.join("state.json")).unwrap().modified().unwrap();
        engine.save_routine(&kept, now + 500);
        assert_eq!(std::fs::metadata(home.0.join("state.json")).unwrap().modified().unwrap(), written);
        let mut renamed = kept.clone();
        renamed.name = "Standup".into();
        engine.save_routine(&renamed, now + 900);
        assert_eq!(engine.routine(routine.id).unwrap().handled_through, Some(now));

        // Switching the schedule off takes a standing reminder down.
        let mut off = engine.routine(routine.id).unwrap();
        off.due = Some(now);
        off.schedule.enabled = false;
        engine.save_routine(&off, now + 1000);
        assert_eq!(engine.routine(routine.id).unwrap().due, None);

        let copy = engine.duplicate_routine(routine.id).unwrap();
        let copy = engine.routine(copy).unwrap();
        assert_eq!((copy.name.as_str(), copy.schedule.enabled, copy.invocation.as_str()), ("Standup copy", false, "/kit:standup"));
        assert_eq!(engine.routines_in(project).len(), 2);
        engine.delete_routine(routine.id);
        assert_eq!(engine.routines().iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["Standup copy"]);
        assert_eq!(engine.duplicate_routine(routine.id), None);
    }

    #[test]
    fn where_a_routine_runs_and_why_it_cannot() {
        let (mut engine, _home) = engine("place", &["api", "web"]);
        let project = Uuid::parse_str(PROJECT).unwrap();
        let mut routine = Routine::new("Standup", project);
        routine.invocation = "/kit:standup".into();
        routine.repo_name = Some("web".into());
        routine.prompt = "{invocation} in {repo} of {project} ({repos})".into();
        let (_, repo, path) = engine.routine_place(&routine).unwrap();
        assert_eq!((repo.as_str(), path.as_str()), ("web", "/p/web"));
        assert_eq!(engine.routine_prompt(&routine, 0, UTC), "/kit:standup in web of Demo (/p/api /p/web)");
        assert_eq!(engine.routine_unavailable_reason(&routine), None);

        routine.repo_name = Some("gone".into());
        assert_eq!(engine.routine_place(&routine).unwrap().1, "api", "the project's first stands in");
        assert_eq!(engine.routine_unavailable_reason(&routine).as_deref(), Some("gone is no longer one of Demo's repositories"));
        routine.repo_name = None;
        routine.invocation.clear();
        assert_eq!(engine.routine_unavailable_reason(&routine), None, "words around the placeholders are a message");
        routine.prompt = " {invocation} ".into();
        assert_eq!(engine.routine_unavailable_reason(&routine).as_deref(), Some("It has no skill and no message"));
        routine.prompt = "Summarise yesterday".into();
        assert_eq!(engine.routine_unavailable_reason(&routine), None, "a message of the user's own is enough");
        routine.project_id = Uuid::new_v4();
        assert_eq!(engine.routine_unavailable_reason(&routine).as_deref(), Some("Its project is no longer in Baboon.sh"));

        let (empty, _other) = super::tests::engine("place-empty", &[]);
        let nowhere = Routine::new("x", project);
        assert_eq!(empty.routine_unavailable_reason(&nowhere).as_deref(), Some("Its project has no repositories"));
        engine.skip_due_routine(Uuid::new_v4());
    }

    #[test]
    fn the_schedule_reminds_once_runs_once_and_never_doubles_a_run_at_work() {
        let (mut engine, _home) = engine("check", &["api"]);
        let project = Uuid::parse_str(PROJECT).unwrap();
        let before = at("2026-09-27T12:00:00Z");
        let mut remind = Routine::new("Standup", project);
        remind.invocation = "/kit:standup".into();
        remind.schedule = weekdays_at_nine();
        let mut runs = Routine::new("Sweep", project);
        runs.invocation = "$sweep".into();
        runs.agent = "codex".into();
        runs.schedule = Schedule { mode: Mode::Run, ..weekdays_at_nine() };
        let mut quiet = Routine::new("Off", project);
        quiet.invocation = "/x".into();
        for routine in [&remind, &runs, &quiet] {
            engine.save_routine(routine, before);
        }

        let never = |_: &Routine| false;
        let mut started: Vec<String> = Vec::new();
        let now = at("2026-09-28T09:00:20Z");
        let notices = engine.check_routine_schedules(now, UTC, &never, &mut |engine, routine| {
            started.push(engine.routine_prompt(routine, now, UTC));
            engine.routine_started(routine.id, "T-1", Some("s-1"), true, now);
            None
        });
        assert_eq!(
            notices,
            [
                Notice::Due { id: remind.id, title: "Time for Standup".into(), body: "Demo · /kit:standup · Claude Code".into() },
                Notice::Ran { id: runs.id, title: "Sweep started".into(), body: "Demo · $sweep · Codex".into() }
            ]
        );
        assert_eq!(started, ["$sweep"]);
        let nine = at("2026-09-28T09:00:00Z");
        let reminded = engine.routine(remind.id).unwrap();
        assert_eq!((reminded.due, reminded.handled_through), (Some(nine), Some(nine)));
        let ran = engine.routine(runs.id).unwrap();
        assert_eq!(
            (ran.last_run_at, ran.last_terminal.as_deref(), ran.last_run_scheduled, ran.handled_through),
            (Some(now), Some("T-1"), true, Some(nine))
        );
        assert_eq!(engine.due_routine_count(), 1);

        // Half a minute later: nothing again.
        let again = engine.check_routine_schedules(now + 30, UTC, &never, &mut |_, _| panic!("already acted on"));
        assert!(again.is_empty());
        engine.skip_due_routine(remind.id);
        assert_eq!((engine.due_routine_count(), engine.routine(remind.id).unwrap().note.as_deref()), (0, Some("Skipped")));

        // Tuesday: the last run is still at work, so the run is skipped and said on the card.
        let tuesday = at("2026-09-29T09:00:10Z");
        let busy = |routine: &Routine| routine.name == "Sweep";
        let notices = engine.check_routine_schedules(tuesday, UTC, &busy, &mut |_, _| panic!("never doubled"));
        assert_eq!(notices.len(), 2);
        assert_eq!(notices[1], Notice::Skipped { id: runs.id });
        assert_eq!(engine.routine(runs.id).unwrap().note.as_deref(), Some("Skipped the 09:00 run: the last run was still at work"));
        assert!(engine.check_routine_schedules(tuesday + 30, UTC, &never, &mut |_, _| panic!("that occurrence is spent")).is_empty());

        // Wednesday: the run cannot start; the reason is the notice and the card's note.
        let wednesday = at("2026-09-30T09:00:10Z");
        let notices = engine.check_routine_schedules(wednesday, UTC, &never, &mut |_, _| Some("/p/api is not there".into()));
        assert_eq!(notices[1], Notice::Ran { id: runs.id, title: "Sweep could not start".into(), body: "/p/api is not there".into() });
        assert_eq!(engine.routine(runs.id).unwrap().note.as_deref(), Some("Could not start: /p/api is not there"));
    }
}

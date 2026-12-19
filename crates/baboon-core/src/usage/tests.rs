//! The tab is only as good as its arithmetic, and the arithmetic is the part that is easy to get
//! quietly wrong: Claude logs the same request several times, Codex logs a running total rather
//! than a delta, and both hide the cache split inside sub-objects. Each of these covers one way
//! the numbers could come out plausible and false.

use super::*;

struct Home(PathBuf);

impl Home {
    fn new(label: &str) -> Home {
        let folder = std::env::temp_dir().join(format!("baboon-usage-{}-{label}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        Home(folder)
    }

    fn write(&self, lines: &[&str], relative: &str) -> PathBuf {
        let path = self.0.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        path
    }

    fn scanner<'a>(&self) -> Scanner<'a> {
        Scanner { calendar: Calendar::Fixed(0), ..Scanner::new(&self.0, 30, NOW) }
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 2026-09-03T20:00:00Z.
const NOW: f64 = 1_788_465_600.0;
const UTC: Calendar = Calendar::Fixed(0);

fn set_modified(path: &Path, seconds: f64) {
    let at = libc::timeval { tv_sec: seconds as libc::time_t, tv_usec: ((seconds.fract()) * 1e6) as libc::suseconds_t };
    let name = std::ffi::CString::new(path.to_string_lossy().as_bytes()).unwrap();
    // SAFETY: a valid C string and an array of two timevals, as `utimes` takes.
    assert_eq!(unsafe { libc::utimes(name.as_ptr(), [at, at].as_ptr()) }, 0);
}

fn claude(request: &str, message: &str, at: &str, usage: &str, more: &str) -> String {
    format!(
        r#"{{"type":"assistant","timestamp":"{at}","requestId":"{request}"{more},"message":{{"id":"{message}","model":"claude-opus-5","usage":{usage}}}}}"#
    )
}

fn codex(at: &str, total: i64, cached: i64, output: i64, last: i64) -> String {
    format!(
        r#"{{"type":"event_msg","timestamp":"{at}","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{},"cached_input_tokens":{cached},"cache_write_input_tokens":0,"output_tokens":{output},"reasoning_output_tokens":0,"total_tokens":{total}}},"last_token_usage":{{"input_tokens":{},"cached_input_tokens":{cached},"cache_write_input_tokens":0,"output_tokens":{output},"reasoning_output_tokens":0,"total_tokens":{last}}}}}}}}}"#,
        total - output,
        last - output
    )
}

const TURN: &str =
    r#"{"type":"turn_context","timestamp":"2026-09-03T09:59:00.000Z","payload":{"model":"gpt-5.6-sol","cwd":"/Users/me/api"}}"#;

// MARK: Claude Code

#[test]
fn claude_counts_a_request_once_however_often_it_is_logged() {
    let home = Home::new("claude");
    let usage = r#"{"input_tokens":100,"cache_read_input_tokens":1000,"cache_creation_input_tokens":50,"output_tokens":20,"output_tokens_details":{"thinking_tokens":7},"cache_creation":{"ephemeral_1h_input_tokens":50}}"#;
    let block = claude("req_1", "msg_1", "2026-09-03T10:00:00.000Z", usage, r#","cwd":"/Users/me/work/api""#);
    home.write(
        &[
            &block,
            &block,
            &block,
            // A second request, logged with whole seconds.
            &claude("req_2", "msg_2", "2026-09-03T11:00:00Z", r#"{"input_tokens":"10","output_tokens":5.0}"#, ""),
            // Never hit the API; not an assistant record; a user quoting the word.
            r#"{"type":"assistant","timestamp":"2026-09-03T11:30:00Z","requestId":"req_3","message":{"id":"msg_3","model":"<synthetic>","usage":{"input_tokens":999}}}"#,
            r#"{"type":"user","timestamp":"2026-09-03T11:31:00Z","message":{"content":"what does \"usage\" mean","usage":{"input_tokens":999}}}"#,
            "not json at all \"usage\"",
        ],
        ".claude/projects/-Users-me-work-api/sess-a.jsonl",
    );
    // The same request again in a resumed session's file, under the old config folder.
    home.write(&[&block], ".config/claude/projects/-Users-me-work-api/sess-b.jsonl");
    // A subagent's log is deeper than a session's and is not this session's.
    home.write(
        &[&claude("req_9", "msg_9", "2026-09-03T12:00:00Z", r#"{"input_tokens":5000}"#, "")],
        ".claude/projects/-Users-me-work-api/sess-a/subagents/agent.jsonl",
    );

    let out = home.scanner().scan_claude();
    assert!(out.detected);
    assert_eq!((out.file_count, out.days.len()), (2, 1));
    let day = &out.days[0];
    assert_eq!(day.requests, 2, "one per API call, not one per content block");
    assert_eq!(day.tokens, Tokens { input: 110, cache_read: 1000, cache_write: 50, output: 25, reasoning: 7 });
    assert_eq!(day.day, 1_788_393_600.0);
    assert_eq!(out.sessions.iter().map(|s| (s.id.as_str(), s.project.as_str(), s.requests)).collect::<Vec<_>>(), [("sess-a", "api", 2)]);
    assert_eq!(out.projects.iter().map(|p| (p.name.as_str(), p.sessions)).collect::<Vec<_>>(), [("api", 1)]);

    // The one-hour cache is priced at twice input: dearer than the same tokens in the short cache.
    let short = pricing::cost("claude-opus-5", Tokens { cache_write: 50, ..Tokens::default() }, 0).unwrap();
    let long = pricing::cost("claude-opus-5", Tokens { cache_write: 50, ..Tokens::default() }, 50).unwrap();
    assert!(long > short);
    let first =
        pricing::cost("claude-opus-5", Tokens { input: 100, cache_read: 1000, cache_write: 50, output: 20, reasoning: 7 }, 50).unwrap();
    let second = pricing::cost("claude-opus-5", Tokens { input: 10, output: 5, ..Tokens::default() }, 0).unwrap();
    assert!((day.cost_usd - (first + second)).abs() < 1e-12);

    // Without a cwd in the record, the folder's last segment names the project.
    let bare = Home::new("claude-bare");
    bare.write(
        &[&claude("r", "m", "2026-09-03T10:00:00Z", r#"{"input_tokens":1}"#, "")],
        "elsewhere/projects/-Users-me-work-billing/s.jsonl",
    );
    let mut scanner = bare.scanner();
    assert!(!scanner.scan_claude().detected, "a provider that never ran reports nothing rather than zero");
    scanner.claude_config = Some(format!("/nowhere, {}", bare.0.join("elsewhere").display()));
    assert_eq!(scanner.scan_claude().projects[0].name, "billing");
}

// MARK: Codex

#[test]
fn codex_differences_its_running_total_and_splits_the_cache_out_of_input() {
    let home = Home::new("codex");
    home.write(
        &[
            TURN,
            &codex("2026-09-03T10:00:00.000Z", 100, 0, 10, 100),
            &codex("2026-09-03T10:01:00.000Z", 300, 0, 30, 200),
            &codex("2026-09-03T10:02:00.000Z", 600, 0, 60, 300),
        ],
        ".codex/sessions/2026/09/03/rollout-a.jsonl",
    );
    let out = home.scanner().scan_codex();
    assert_eq!((out.days.len(), out.days[0].tokens.total(), out.days[0].requests), (1, 600, 3), "the final running total, not 100+300+600");
    assert_eq!(out.days[0].models[0].model, "gpt-5.6-sol");
    assert_eq!((out.sessions[0].id.as_str(), out.projects[0].name.as_str()), ("rollout-a", "api"));

    // A compaction or a resumed rollout restarts the total: the event's own last usage is the delta.
    home.write(
        &[TURN, &codex("2026-09-03T10:00:00.000Z", 500, 0, 50, 500), &codex("2026-09-03T10:01:00.000Z", 120, 0, 20, 120)],
        ".codex/sessions/2026/09/03/rollout-a.jsonl",
    );
    assert_eq!(home.scanner().scan_codex().days[0].tokens.total(), 620);

    // `input_tokens` includes the cached part; adding it on top would count every cache hit twice.
    home.write(
        &[
            r#"{"type":"session_meta","payload":{"id":"sess-9","cwd":"/Users/me/web"}}"#,
            &codex("2026-09-03T10:00:00.000Z", 1100, 800, 100, 1100),
        ],
        ".codex/sessions/2026/09/03/rollout-a.jsonl",
    );
    let out = home.scanner().scan_codex();
    assert_eq!(out.days[0].tokens, Tokens { input: 200, cache_read: 800, cache_write: 0, output: 100, reasoning: 0 });
    assert_eq!(
        (out.sessions[0].id.as_str(), out.sessions[0].project.as_str(), out.days[0].models[0].model.as_str()),
        ("sess-9", "web", "unknown")
    );
    assert!(out.days[0].models[0].unpriced, "no price for a model nobody named");

    // CODEX_HOME moves the lot.
    let mut elsewhere = home.scanner();
    elsewhere.codex_home = Some("/nowhere/at/all".into());
    assert!(!elsewhere.scan_codex().detected);
}

#[test]
fn codex_reads_plan_limits_from_the_newest_event() {
    let home = Home::new("limits");
    let limits = r#""rate_limits":{"limit_id":"codex","primary":{"used_percent":42.0,"window_minutes":10080,"resets_at":1788886292},"secondary":{"used_percent":7.5,"window_minutes":300,"resets_at":1788800000},"credits":{"has_credits":true,"unlimited":false,"balance":"25"},"plan_type":"pro"}"#;
    let event = |at: &str, limits: &str| {
        format!(
            r#"{{"type":"event_msg","timestamp":"{at}","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":10,"output_tokens":5,"total_tokens":15}},"last_token_usage":{{"total_tokens":15}}}},{limits}}}}}"#
        )
    };
    home.write(&[TURN, &event("2026-09-03T10:00:00.000Z", limits)], ".codex/sessions/2026/09/03/rollout-a.jsonl");
    home.write(
        &[&event("2026-09-02T10:00:00.000Z", r#""rate_limits":{"primary":{"used_percent":99,"window_minutes":30},"plan_type":"go team"}"#)],
        ".codex/sessions/2026/09/02/rollout-b.jsonl",
    );
    let out = home.scanner().scan_codex();
    assert_eq!(out.plan_name.as_deref(), Some("Pro"));
    assert_eq!(
        out.limits.iter().map(|l| (l.id.as_str(), l.label.as_str(), l.percent_used)).collect::<Vec<_>>(),
        [("primary", "Weekly limit", 42.0), ("secondary", "5-hour limit", 7.5)]
    );
    assert_eq!((out.limits[0].percent_left(), out.limits[0].resets_at), (58.0, Some(1_788_886_292.0)));
    assert_eq!(out.extra, Some(ExtraUsage { enabled: true, used: 0.0, limit: 25.0, currency: "USD".into() }));

    let (windows, plan, credits) = codex_limits(
        &json!({ "primary": { "used_percent": "12.5", "window_minutes": 4320 }, "secondary": { "window_minutes": 5 }, "plan_type": "go team", "credits": { "has_credits": false, "balance": 0 } }),
    );
    assert_eq!((windows.len(), windows[0].label.as_str(), windows[0].percent_used), (1, "3-day limit", 12.5));
    assert_eq!((plan.as_deref(), credits), (Some("Go Team"), None));
    assert_eq!([0, 30, 43200].map(codex_window_label), ["Usage", "30-minute limit", "Monthly limit"]);
}

// MARK: Droid and Crush

#[test]
fn droid_counts_turns_and_crush_counts_turns_and_its_own_money() {
    let home = Home::new("droid");
    home.write(
        &[
            r#"{"type":"session_start","id":"sess-1","timestamp":"2026-09-03T09:00:00.000Z","title":"Fix the metering","cwd":"/Users/me/api"}"#,
            r#"{"type":"message","timestamp":"2026-09-03T10:00:00.000Z","message":{"role":"user","content":[]}}"#,
            r#"{"type":"message","timestamp":"2026-09-03T10:00:05.000Z","message":{"role":"assistant","modelId":"claude-opus-5","content":[]}}"#,
            r#"{"type":"message","timestamp":"2026-09-03T10:01:00.000Z","message":{"role":"assistant","modelId":"","content":[]}}"#,
            r#"{"type":"message","message":{"role":"assistant","modelId":"claude-opus-5"}}"#,
        ],
        ".factory/sessions/-Users-me-api/file.jsonl",
    );
    let out = home.scanner().scan_droid();
    assert_eq!((out.days[0].requests, out.days[0].tokens.total(), out.days[0].cost_usd), (2, 0, 0.0), "turns, and no tokens to call free");
    assert_eq!(
        out.sessions.iter().map(|s| (s.id.as_str(), s.title.as_deref(), s.project.as_str(), s.models.clone())).collect::<Vec<_>>(),
        [("sess-1", Some("Fix the metering"), "api", vec!["claude-opus-5".to_string(), "unknown".to_string()])]
    );

    // Crush: nothing registered is detected-but-empty; a registered database is its turns and cost.
    assert!(!home.scanner().scan_crush().detected);
    let project = home.0.join("app.fix");
    assert!(crush::write_fixture(&project.join(".crush").join("crush.db")));
    let global = home.0.join(".local/share/crush");
    std::fs::create_dir_all(&global).unwrap();
    std::fs::write(
        global.join("projects.json"),
        json!({ "projects": [{ "path": project, "data_dir": "" }, { "path": project, "data_dir": "" }] }).to_string(),
    )
    .unwrap();
    let mut scanner = Scanner { window_days: 36_500, calendar: UTC, ..Scanner::new(&home.0, 30, time::now_seconds()) };
    let out = scanner.scan_crush();
    assert!(out.detected);
    assert_eq!(out.file_count, 1, "a database listed twice is read once");
    assert_eq!(out.days.iter().map(|d| d.requests).sum::<i64>(), 5, "four replies of the session and one of its sub-agent");
    assert!((out.days.iter().map(|d| d.cost_usd).sum::<f64>() - 0.47).abs() < 1e-9, "the session's own figure, counted once");
    assert_eq!(
        out.sessions.iter().map(|s| (s.id.as_str(), s.title.as_deref())).collect::<Vec<_>>(),
        [("8474d852-1d0b-428f-b127-8f4bbe8460cf", Some("Fix the login redirect"))]
    );
    assert_eq!(out.projects[0].name, "app.fix");
    assert!(out.days.iter().all(|d| d.models.iter().all(|m| !m.unpriced)), "a recorded cost is a price");
}

// MARK: The window and the cache

#[test]
fn files_older_than_the_window_are_skipped_and_hidden_ones_never_opened() {
    let home = Home::new("window");
    let old = home.write(&[TURN, &codex("2026-07-01T10:00:00Z", 100, 0, 10, 100)], ".codex/sessions/2026/07/01/old.jsonl");
    set_modified(&old, NOW - 40.0 * 86_400.0);
    let edge = home.write(&[TURN, &codex("2026-08-03T10:00:00Z", 50, 0, 10, 50)], ".codex/sessions/2026/08/03/edge.jsonl");
    set_modified(&edge, NOW - 31.0 * 86_400.0);
    home.write(&[TURN, &codex("2026-09-03T10:00:00Z", 70, 0, 10, 70)], ".codex/sessions/2026/09/03/.hidden.jsonl");
    home.write(&[TURN, &codex("2026-09-03T10:00:00Z", 70, 0, 10, 70)], ".codex/sessions/2026/09/03/notes.txt");
    home.write(&[TURN, &codex("2026-09-03T10:00:00Z", 70, 0, 10, 70)], ".codex/sessions/a/b/c/d/e/too-deep.jsonl");
    let out = home.scanner().scan_codex();
    assert_eq!((out.file_count, out.days.len(), out.days[0].tokens.total()), (1, 1, 50), "padded by a day, and no further");
}

#[test]
fn the_cache_reuses_history_and_reparses_only_what_changed() {
    let home = Home::new("cache");
    let path = ".codex/sessions/2026/09/03/a.jsonl";
    let first = codex("2026-09-03T10:00:00Z", 100, 0, 10, 100);
    let file = home.write(&[&first], path);
    home.write(&[r#"{"type":"session_start","id":"droid"}"#], ".factory/sessions/p/b.jsonl");
    let mut cache = RecordCache::default();
    let scan = |cache: &mut RecordCache| Scanner { cache: Some(cache), ..home.scanner() }.scan(&Provider::ALL);
    let initial = scan(&mut cache);
    assert_eq!(initial, home.scanner().scan(&Provider::ALL));
    assert_eq!(initial, scan(&mut cache));
    assert_eq!((cache.parsed_files, cache.count()), (2, 2), "unchanged logs are not parsed again");
    assert!(cache.estimated_cost() > 2048);

    use std::io::Write;
    let mut handle = std::fs::OpenOptions::new().append(true).open(&file).unwrap();
    writeln!(handle, "{}", codex("2026-09-03T10:01:00Z", 240, 0, 20, 140)).unwrap();
    drop(handle);
    let refreshed = scan(&mut cache);
    assert_eq!(refreshed, home.scanner().scan(&Provider::ALL));
    assert_eq!(refreshed.iter().find(|p| p.provider == Provider::Codex).unwrap().days[0].tokens.total(), 240);
    assert_eq!(cache.parsed_files, 3, "only the changed file is parsed again");

    // A replacement of the same size and time is a different file; so is a truncated one, and a
    // deleted one is gone.
    let mut cache = RecordCache::default();
    let codex_only = |cache: &mut RecordCache| Scanner { cache: Some(cache), ..home.scanner() }.scan_codex();
    home.write(&[&first], path);
    let modified = FileStamp::of(&file).unwrap().modified;
    assert_eq!(codex_only(&mut cache).days[0].tokens.total(), 100);
    let replacement = home.0.join("replacement");
    std::fs::write(&replacement, first.replace("90", "80") + "\n").unwrap();
    std::fs::rename(&replacement, &file).unwrap();
    set_modified(&file, modified);
    assert_eq!(codex_only(&mut cache).days[0].tokens.total(), 90);
    std::fs::write(&file, "").unwrap();
    assert!(codex_only(&mut cache).days.is_empty(), "an empty file is a valid file with nothing in it");
    std::fs::remove_file(&file).unwrap();
    assert_eq!(codex_only(&mut cache).file_count, 0);
    assert_eq!(cache.parsed_files, 3);
}

#[test]
fn cached_records_still_deduplicate_regroup_and_survive_eviction() {
    let home = Home::new("regroup");
    let line = claude("r", "m", "2026-09-03T10:00:00Z", r#"{"input_tokens":10}"#, "");
    let a = home.write(&[&line], ".claude/projects/p/a.jsonl");
    home.write(&[&line], ".config/claude/projects/p/b.jsonl");
    let mut cache = RecordCache::default();
    let scan = |cache: &mut RecordCache| Scanner { cache: Some(cache), ..home.scanner() }.scan_claude();
    let first = scan(&mut cache);
    assert_eq!(first.days[0].requests, 1);
    assert_eq!(first, scan(&mut cache));
    assert_eq!(cache.parsed_files, 2);
    std::fs::remove_file(a).unwrap();
    assert_eq!(scan(&mut cache).days[0].requests, 1, "a surviving cache hit still contributes");

    // The same cached records under another calendar and another session limit.
    home.write(&[&codex("2026-09-03T00:30:00Z", 100, 0, 10, 100)], ".codex/sessions/2026/09/03/a.jsonl");
    home.write(&[&codex("2026-09-03T06:00:00Z", 200, 0, 20, 200)], ".codex/sessions/2026/09/03/b.jsonl");
    let mut cache = RecordCache::default();
    assert_eq!(Scanner { cache: Some(&mut cache), ..home.scanner() }.scan_codex().days.len(), 1);
    let west = |cache: Option<&mut RecordCache>| {
        Scanner { cache, calendar: Calendar::Fixed(-4 * 3600), session_limit: 1, ..home.scanner() }.scan_codex()
    };
    let refreshed = west(Some(&mut cache));
    assert_eq!((refreshed.days.len(), refreshed.sessions.len()), (2, 1));
    assert_eq!(refreshed.sessions[0].id, "b", "the most recent one is the one kept");
    assert_eq!(refreshed, west(None));
    assert_eq!(cache.parsed_files, 2);

    // A cache with room for one file gives the same totals; it only parses more.
    let mut small = RecordCache::new(1, 32 * 1024 * 1024);
    let with_small = |cache: &mut RecordCache| Scanner { cache: Some(cache), ..home.scanner() }.scan_codex();
    let expected = home.scanner().scan_codex();
    assert_eq!(with_small(&mut small), expected);
    assert_eq!(with_small(&mut small), expected);
    assert_eq!((small.count(), small.parsed_files), (1, 4), "an evicted file is simply parsed again");
    let mut none = RecordCache::new(8, 16);
    assert_eq!(with_small(&mut none), expected);
    assert_eq!(none.count(), 0, "records dearer than the whole cache are not kept");
}

// MARK: Windows over the series

fn day(back: i64, tokens: i64, cost: f64) -> DayUsage {
    let input = Tokens { input: tokens, ..Tokens::default() };
    DayUsage {
        day: UTC.add_days(UTC.start_of_day(NOW), -back),
        tokens: input,
        requests: 1,
        cost_usd: cost,
        models: vec![ModelUsage { model: "claude-opus-5".into(), tokens: input, requests: 1, cost_usd: cost, unpriced: false }],
    }
}

#[test]
fn windows_cover_whole_days_ending_today() {
    let days = [day(0, 10, 1.0), day(3, 20, 2.0), day(40, 100, 10.0)];
    let total = |n: i64| totals(&days, n, NOW, UTC);
    assert_eq!([total(1).tokens.total(), total(7).tokens.total(), total(30).tokens.total()], [10, 30, 30], "the 40-day-old day is outside");
    assert!((total(90).cost_usd - 13.0).abs() < 0.001);
    assert!(total(1).models.len() == 1 && !total(1).is_empty() && totals(&[], 7, NOW, UTC).is_empty());

    assert_eq!(
        series(&[day(0, 10, 0.0), day(2, 20, 0.0)], 5, NOW, UTC).iter().map(|d| d.tokens.total()).collect::<Vec<_>>(),
        [0, 0, 20, 0, 10],
        "oldest first, today last"
    );
    assert_eq!(entry_for(&days, NOW - 3.0 * 86_400.0, UTC).map(|d| d.tokens.total()), Some(20));

    let five = Tokens { input: 5, ..Tokens::default() };
    let other = [DayUsage {
        day: UTC.start_of_day(NOW),
        tokens: five,
        requests: 1,
        cost_usd: 1.0,
        models: vec![ModelUsage { model: "gpt-5.6-sol".into(), tokens: five, requests: 1, cost_usd: 1.0, unpriced: true }],
    }];
    let both = merged(&[&other, &[day(0, 10, 2.0)], &[day(1, 7, 0.0)]]);
    assert_eq!(both.iter().map(|d| d.tokens.total()).collect::<Vec<_>>(), [7, 15], "ascending by day");
    assert!((both[1].cost_usd - 3.0).abs() < 0.001);
    assert_eq!(both[1].models.iter().map(|m| m.model.as_str()).collect::<Vec<_>>(), ["claude-opus-5", "gpt-5.6-sol"], "most tokens first");
    // An unpriced model taints the window, so the tab can say the figure is incomplete.
    assert!(totals(&both, 1, NOW, UTC).has_unpriced_models && !totals(&days, 90, NOW, UTC).has_unpriced_models);

    // Today against the average of the days before it.
    let tokens = |d: &DayUsage| d.tokens.total() as f64;
    let form = [day(0, 150, 9.0), day(1, 100, 1.0), day(2, 100, 1.0)];
    let ahead = trend_today(&form, 2, tokens, NOW, UTC).unwrap();
    assert!((ahead - 0.5).abs() < 1e-9);
    assert!(trend_today(&[day(0, 50, 0.0), day(1, 100, 0.0)], 1, tokens, NOW, UTC).unwrap() < 0.0, "behind the average reads negative");
    assert_eq!(trend_today(&[day(0, 50, 0.0)], 7, tokens, NOW, UTC), None, "nothing earlier, nothing to compare");
    let by_cost = trend_today(&form, 2, |d| d.cost_usd, NOW, UTC).unwrap();
    assert!((by_cost - 8.0).abs() < 1e-9, "cost and tokens are measured separately");
}

#[test]
fn the_local_calendar_keeps_days_whole() {
    let today = Calendar::Local.start_of_day(NOW);
    assert!(today <= NOW && NOW - today < 25.0 * 3600.0);
    assert_eq!(Calendar::Local.start_of_day(today), today);
    let tomorrow = Calendar::Local.add_days(today, 1);
    assert!((23.0 * 3600.0..=25.0 * 3600.0).contains(&(tomorrow - today)));
    assert_eq!(Calendar::Local.add_days(tomorrow, -1), today);
    assert_eq!(Calendar::Fixed(-4 * 3600).start_of_day(NOW), 1_788_408_000.0, "midnight in a zone four hours west");
}

// MARK: Token Billionaire

#[test]
fn a_billion_tokens_in_a_day_and_the_streaks_of_them() {
    let billion = |back: i64| day(back, 1_200_000_000, 0.0);
    let stats = TokenBillionaire::compute(&[billion(0)], NOW, UTC);
    assert!(stats.is_billionaire_today());
    assert_eq!((stats.rank, stats.tokens_to_go, stats.progress), (TokenRank::Billionaire, 0, 1.0));
    assert_eq!(stats.headline(), "You are a Token Billionaire today, 200M over the line.");
    assert_eq!(stats.projected_arrival, None);

    let short = TokenBillionaire::compute(&[day(0, 250_000_000, 0.0)], NOW, UTC);
    assert_eq!((short.rank, short.tokens_to_go, short.progress), (TokenRank::Centimillionaire, 750_000_000, 0.25));
    assert_eq!(short.headline(), "750M more tokens today to become a Token Billionaire.");
    assert_eq!(TokenBillionaire::compute(&[day(1, 5, 0.0)], NOW, UTC).headline(), "A billion tokens to go. The day has not started.");
    assert_eq!(TokenBillionaire::compute(&[], NOW, UTC), TokenBillionaire::default());

    // Today, yesterday and the day before; a gap; two more.
    let stats = TokenBillionaire::compute(&[billion(0), billion(1), billion(2), billion(4), billion(5)], NOW, UTC);
    assert_eq!((stats.billionaire_days, stats.current_streak, stats.longest_streak), (5, 3, 3));
    // A streak survives a today that is still young.
    let stats = TokenBillionaire::compute(&[billion(1), billion(2)], NOW, UTC);
    assert_eq!((stats.current_streak, stats.is_billionaire_today()), (2, false));
    assert_eq!(TokenBillionaire::compute(&[billion(2), billion(3)], NOW, UTC).current_streak, 0);

    let stats = TokenBillionaire::compute(&[day(0, 10, 0.0), day(1, 5_000_000_000, 0.0), day(2, 100, 0.0)], NOW, UTC);
    assert_eq!(stats.best_day.as_ref().map(|d| d.tokens.total()), Some(5_000_000_000));
    assert_eq!(
        (stats.lifetime_tokens, stats.days_covered, stats.billionaire_days, stats.average_per_active_day()),
        (5_000_000_110, 3, 1, 1_666_666_703)
    );

    // 20:00 with 900M spent: the rest arrives before midnight. With 10M, it does not.
    let reachable = TokenBillionaire::compute(&[day(0, 900_000_000, 0.0)], NOW, UTC);
    assert!(reachable.projected_arrival.is_some_and(|at| at > NOW && at < UTC.add_days(UTC.start_of_day(NOW), 1)));
    assert_eq!(reachable.pace_per_hour, 45_000_000.0);
    let unreachable = TokenBillionaire::compute(&[day(0, 10_000_000, 0.0)], NOW, UTC);
    assert_eq!((unreachable.projected_arrival, unreachable.projected_today), (None, 12_000_000), "the midnight projection still stands");

    assert_eq!(
        [0, 5_000, 2_000_000, 999_999_999, 1_000_000_000, 42_000_000_000, 2_000_000_000_000].map(TokenRank::for_day_tokens),
        [
            TokenRank::Novice,
            TokenRank::Thousandaire,
            TokenRank::Millionaire,
            TokenRank::Centimillionaire,
            TokenRank::Billionaire,
            TokenRank::Decabillionaire,
            TokenRank::Trillionaire
        ]
    );
    assert_eq!(
        TokenRank::ALL.map(TokenRank::threshold),
        [0, 1_000, 1_000_000, 10_000_000, 100_000_000, 1_000_000_000, 10_000_000_000, 100_000_000_000, 1_000_000_000_000]
    );
    assert_eq!((TokenRank::Novice.next(), TokenRank::Trillionaire.next()), (Some(TokenRank::Thousandaire), None));
    assert_eq!(
        (TokenRank::Billionaire.title(), TokenRank::Billionaire.badge(), TokenRank::Novice.badge()),
        ("Token Billionaire", "crown.fill", "moon.zzz")
    );
}

#[test]
fn a_sessions_tokens_are_read_on_one_ladder() {
    assert_eq!(
        [842, 1_200, 9_949, 9_950, 319_340, 1_500_000, 104_000_000, 999_499_999, 999_500_000, 1_463_815_676, 1_200_000_000_000]
            .map(format::short),
        ["842", "1.2k", "9.9k", "10k", "319k", "1.5M", "104M", "999M", "1.0B", "1.5B", "1.2T"]
    );
    assert_eq!(format::detailed(999), "999");
    assert_eq!(format::detailed(1_463_815_676), "1.5B (1,463,815,676)");
}

#[test]
fn numbers_are_written_the_way_the_tab_shows_them() {
    assert_eq!(
        [999, 1_500, 12_400_000, 1_000_000_000, 2_350_000_000, 3_000_000_000_000].map(format::tokens),
        ["999", "1.5K", "12.4M", "1B", "2.4B", "3T"]
    );
    assert_eq!([0, 999, 1_000, 1_234_567, -45_678].map(format::exact), ["0", "999", "1,000", "1,234,567", "-45,678"]);
    assert_eq!([0.0, 0.0421, 12.5, 1234.6].map(|v| format::money(v, "USD")), ["$0.00", "$0.042", "$12.50", "$1,235"]);
    assert_eq!((format::money(3.0, "CAD"), format::money(3.0, "EUR")), ("CA$3.00".to_string(), "EUR 3.00".to_string()));
    assert_eq!([4.25, 42.4].map(format::percent), ["4.2%", "42%"]);
    assert_eq!(
        [-5.0, 600.0, 3.0 * 3600.0 + 12.0 * 60.0, 4.0 * 86_400.0 + 7200.0].map(|after| format::countdown(NOW + after, NOW)),
        ["resetting", "resets in 10m", "resets in 3h 12m", "resets in 4d 2h"]
    );
    let back = |days: f64| format::day(NOW - days * 86_400.0, NOW, UTC);
    assert_eq!([back(0.0), back(1.0), back(2.0), back(300.0)], ["Today", "Yesterday", "Sep 1", "Nov 7, 2025"]);
}

// MARK: The snapshot, the settings and the tab's state

#[test]
fn the_snapshot_survives_the_round_trip_to_disk() {
    let home = Home::new("snapshot");
    assert_eq!(Snapshot::load(&home.0), Snapshot::default());
    assert_eq!(Snapshot::default().to_json(), json!({ "providers": [], "generatedAt": "0001-01-01T00:00:00Z" }));

    let mut claude = ProviderUsage {
        detected: true,
        file_count: 3,
        days: vec![day(0, 10, 1.5)],
        scanned_at: NOW,
        ..ProviderUsage::new(Provider::ClaudeCode)
    };
    claude.sessions = vec![SessionUsage {
        id: "s".into(),
        project: "api".into(),
        title: None,
        last_activity: NOW,
        tokens: Tokens { input: 10, ..Tokens::default() },
        requests: 1,
        cost_usd: 1.5,
        models: vec!["claude-opus-5".into()],
    }];
    claude.projects = vec![ProjectUsage {
        name: "api".into(),
        tokens: Tokens { input: 10, ..Tokens::default() },
        requests: 1,
        cost_usd: 1.5,
        sessions: 1,
    }];
    claude.limits = vec![LimitWindow {
        id: "seven_day".into(),
        label: "Weekly".into(),
        percent_used: 12.5,
        resets_at: Some(NOW + 3600.0),
        detail: Some("Fable".into()),
    }];
    (claude.plan_name, claude.limits_error) = (Some("Max".into()), Some("offline".into()));
    claude.extra = Some(ExtraUsage { enabled: true, used: 5.0, limit: 20.0, currency: "USD".into() });
    let snapshot = Snapshot { providers: vec![claude, ProviderUsage::new(Provider::Droid)], generated_at: NOW };
    snapshot.save(&home.0).unwrap();
    assert_eq!(Snapshot::load(&home.0), snapshot);
    assert!(!snapshot.is_empty() && Snapshot::default().is_empty());
    let extra = snapshot.providers[0].extra.clone().unwrap();
    assert_eq!((extra.utilization(), extra.remaining()), (0.25, 15.0));

    // The keys and dates are the file's format.
    let written: Value = serde_json::from_slice(&std::fs::read(Snapshot::path(&home.0)).unwrap()).unwrap();
    assert_eq!(written["generatedAt"], "2026-09-03T20:00:00Z");
    assert_eq!(
        written["providers"][0]["days"][0],
        json!({ "day": "2026-09-03T00:00:00Z", "tokens": { "input": 10, "cacheRead": 0, "cacheWrite": 0, "output": 0, "reasoning": 0 }, "requests": 1, "costUSD": 1.5,
        "models": [{ "model": "claude-opus-5", "tokens": { "input": 10, "cacheRead": 0, "cacheWrite": 0, "output": 0, "reasoning": 0 }, "requests": 1, "costUSD": 1.5, "unpriced": false }] })
    );
    assert_eq!(
        written["providers"][0]["limits"][0],
        json!({ "id": "seven_day", "label": "Weekly", "percentUsed": 12.5, "resetsAt": "2026-09-03T21:00:00Z", "detail": "Fable" })
    );
    assert_eq!(
        written["providers"][1],
        json!({ "provider": "droid", "detected": false, "fileCount": 0, "days": [], "sessions": [], "projects": [], "limits": [], "scannedAt": "0001-01-01T00:00:00Z" })
    );
    assert!(written["providers"][0]["sessions"][0].get("title").is_none(), "an absent title is left out");

    // The file's old name is read once and dropped by the next save.
    std::fs::rename(Snapshot::path(&home.0), home.0.join("ai-spend.json")).unwrap();
    assert_eq!(Snapshot::load(&home.0), snapshot);
    snapshot.save(&home.0).unwrap();
    assert!(!home.0.join("ai-spend.json").exists());

    std::fs::write(Snapshot::path(&home.0), "{ not json").unwrap();
    assert_eq!(Snapshot::load(&home.0), Snapshot::default(), "an unreadable file is an empty tab, not an error");
}

#[test]
fn providers_are_on_unless_switched_off_and_the_page_is_remembered() {
    let mut settings = BurnSettings::from_json(None);
    assert_eq!(
        (settings.enabled(), settings.window, settings.claude_limits, settings.page),
        (Provider::ALL.to_vec(), HistoryWindow::Month, true, Page::Overview)
    );
    settings.set_enabled(Provider::Droid, false);
    settings.set_enabled(Provider::Droid, false);
    assert_eq!(settings.disabled, ["droid"], "switching off twice leaves one entry");
    assert!(!settings.is_enabled(Provider::Droid) && !settings.enabled().contains(&Provider::Droid));
    settings.set_enabled(Provider::Droid, true);
    assert!(settings.disabled.is_empty());

    let stored = json!({ "disabledAIProviders": ["codex", "gone"], "aiHistoryWindow": 90, "claudeLimitsEnabled": false, "siliconBurnPage": "claudeCode" });
    let settings = BurnSettings::from_json(Some(&stored));
    assert_eq!(
        (settings.window, settings.claude_limits, settings.page),
        (HistoryWindow::Quarter, false, Page::Provider(Provider::ClaudeCode))
    );
    assert_eq!(settings.enabled(), [Provider::ClaudeCode, Provider::Droid, Provider::Crush]);
    assert_eq!(BurnSettings::from_json(Some(&json!({ "aiHistoryWindow": 12, "siliconBurnPage": "aiSpend" }))).window, HistoryWindow::Month);
    assert_eq!(
        (Page::from_storage_key("nonsense"), Page::Provider(Provider::Crush).storage_key(), Page::Overview.storage_key()),
        (Page::Overview, "crush", "overview")
    );
    assert_eq!(HistoryWindow::ALL.map(|w| (w.days(), w.title())), [(7, "7 days"), (30, "30 days"), (90, "90 days")]);

    // Through the engine: saved with the rest of the settings, and only when something changed.
    let (mut engine, _home) = crate::board::tests::engine("burn-settings", false);
    assert!(!engine.update_burn_settings(|_| {}));
    assert!(engine.update_burn_settings(|s| s.page = Page::Provider(Provider::Codex)));
    assert!(engine.set_ai_provider(Provider::Codex, false));
    let settings = engine.burn_settings();
    assert_eq!(
        (settings.page, settings.disabled.clone()),
        (Page::Overview, vec!["codex".to_string()]),
        "the page of a provider switched off is left"
    );
    let reopened = crate::Engine::open(engine.data_dir()).unwrap();
    assert_eq!(reopened.burn_settings(), settings);
}

#[test]
fn a_refresh_reads_when_stale_and_keeps_the_limits_a_scan_did_not_bring() {
    let home = Home::new("burn");
    home.write(&[&claude("r", "m", "2026-09-03T10:00:00Z", r#"{"input_tokens":10}"#, "")], ".claude/projects/p/a.jsonl");
    home.write(&[TURN, &codex("2026-09-03T10:00:00Z", 100, 0, 10, 100)], ".codex/sessions/2026/09/03/a.jsonl");
    let mut settings = BurnSettings::from_json(None);
    let mut burn = Burn::load(&home.0);
    assert!(burn.refresh(&settings, home.scanner(), false, 90.0), "nothing saved yet is stale");
    assert_eq!(
        burn.snapshot.providers.iter().map(|p| (p.provider, p.detected)).collect::<Vec<_>>(),
        [(Provider::Codex, true), (Provider::ClaudeCode, true), (Provider::Droid, false), (Provider::Crush, false)]
    );
    assert_eq!(burn.records.parsed_files, 2);
    assert!(
        !burn.refresh(&settings, Scanner { now: NOW + 60.0, ..home.scanner() }, false, 90.0),
        "fresh enough: coming back to the tab reads nothing"
    );
    assert!(burn.refresh(&settings, Scanner { now: NOW + 60.0, ..home.scanner() }, true, 90.0), "Refresh forces");
    assert_eq!((burn.records.parsed_files, burn.snapshot.generated_at), (2, NOW + 60.0), "and unchanged logs still are not parsed");
    assert_eq!(burn.combined_days(&settings)[0].tokens.total(), 110);

    // Anthropic's windows outlive a scan; a failure is a note beside them.
    assert!(burn.wants_claude_limits(&settings, false, 120.0, NOW));
    let weekly = LimitWindow { id: "seven_day".into(), label: "Weekly".into(), percent_used: 40.0, resets_at: None, detail: None };
    burn.take_claude_limits(Ok(PlanLimits { limits: vec![weekly.clone()], plan_name: Some("Max".into()), extra: None }), NOW);
    assert!(!burn.wants_claude_limits(&settings, false, 120.0, NOW + 60.0) && burn.wants_claude_limits(&settings, true, 120.0, NOW + 60.0));
    assert!(burn.wants_claude_limits(&settings, false, 120.0, NOW + 121.0));
    burn.take_claude_limits(Err("The request timed out.".into()), NOW + 121.0);
    assert!(burn.refresh(&settings, Scanner { now: NOW + 200.0, ..home.scanner() }, true, 90.0));
    let page = burn.snapshot.provider(Provider::ClaudeCode).unwrap();
    assert_eq!(
        (page.limits.clone(), page.plan_name.as_deref(), page.limits_error.as_deref()),
        (vec![weekly], Some("Max"), Some("The request timed out."))
    );
    burn.clear_claude_limits();
    let page = burn.snapshot.provider(Provider::ClaudeCode).unwrap();
    assert!(page.limits.is_empty() && page.plan_name.is_none() && page.limits_error.is_none());

    // Off, or the provider off, or never detected: Anthropic is not asked.
    settings.claude_limits = false;
    assert!(!burn.wants_claude_limits(&settings, true, 120.0, NOW));
    settings.claude_limits = true;
    settings.set_enabled(Provider::ClaudeCode, false);
    assert!(!burn.wants_claude_limits(&settings, true, 120.0, NOW));
    assert!(burn.refresh(&settings, Scanner { now: NOW + 300.0, ..home.scanner() }, true, 90.0));
    assert_eq!(
        burn.providers(&settings).iter().map(|p| p.provider).collect::<Vec<_>>(),
        [Provider::Codex, Provider::Droid, Provider::Crush],
        "catalog order, the one switched off gone"
    );

    // Everything switched off is an empty tab, stamped now.
    settings.disabled = Provider::ALL.iter().map(|p| p.raw().to_string()).collect();
    assert!(burn.refresh(&settings, Scanner { now: NOW + 400.0, ..home.scanner() }, true, 90.0));
    assert_eq!(burn.snapshot, Snapshot { providers: Vec::new(), generated_at: NOW + 400.0 });
}

#[test]
fn the_token_ladder_reads_in_one_unit_at_a_time() {
    use super::format::{detailed, short};
    let cases = [
        (0, "0"),
        (842, "842"),
        (1_000, "1.0k"),
        (1_200, "1.2k"),
        (10_000, "10k"),
        (319_340, "319k"),
        (1_500_000, "1.5M"),
        (104_600_000, "105M"),
        (900_000_000, "900M"),
        (1_463_815_676, "1.5B"),
        (84_216_964, "84M"),
        (2_500_000_000_000, "2.5T"),
        // A count that would print as four digits of the smaller unit takes the larger rung.
        (999_500_000, "1.0B"),
        (999_499_999, "999M"),
        (999_950, "1.0M"),
    ];
    for (tokens, read) in cases {
        assert_eq!(short(tokens), read, "{tokens}");
    }
    // The detail: the rung, then the exact count, for the places that are read not glanced at.
    assert_eq!(detailed(1_463_815_676), "1.5B (1,463,815,676)");
    assert_eq!(detailed(842), "842", "a count that is already exact is not repeated");
}

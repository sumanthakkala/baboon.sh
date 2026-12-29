//! The Claude plan's quota windows — the five-hour session, the week, any per-model weekly cap,
//! and Extra usage — from Anthropic.
//!
//! Why this one service reaches the network at all: Claude Code's session logs record tokens but
//! never quota, so "how much of the session is left" exists in exactly one place, the same
//! `GET /api/oauth/usage` the CLI itself calls. The request is read-only, goes to the user's own
//! account, and carries the OAuth token Claude Code already stored on this Mac — this app never
//! asks for a credential of its own and never writes one. It is a switch in Settings → Silicon
//! Burn, and with it off the Claude page still shows every local token and cost figure.
//!
//! Codex needs none of this: its rate limits ride along in the session logs the scanner reads.

use crate::http::{self, Request};
use crate::time;
use crate::usage::{ExtraUsage, LimitWindow, PlanLimits};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

pub const API: &str = "https://api.anthropic.com";
/// The endpoint is gated behind the OAuth beta the CLI uses.
const BETA_HEADER: &str = "oauth-2025-04-20";

/// Claude Code's own sign-in, as it stored it.
#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub access_token: String,
    pub subscription_type: Option<String>,
}

fn number(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

fn date(value: Option<&Value>) -> Option<f64> {
    value?.as_str().filter(|text| !text.is_empty()).and_then(time::parse_iso)
}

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

fn label(kind: &str, model: Option<&str>) -> String {
    match kind {
        "session" => "Session (5 hours)".to_string(),
        "weekly_all" => "Weekly limit".to_string(),
        "weekly_scoped" => model.map(|m| format!("Weekly limit — {m}")).unwrap_or_else(|| "Weekly limit (scoped)".to_string()),
        "monthly" | "monthly_all" => "Monthly limit".to_string(),
        other => capitalized(&other.replace('_', " ")),
    }
}

fn money(value: Option<&Value>) -> Option<(f64, String)> {
    let block = value.filter(|v| v.is_object())?;
    let minor = number(block.get("amount_minor"))?;
    let exponent = number(block.get("exponent")).unwrap_or(2.0);
    Some((minor / 10f64.powf(exponent), block.get("currency").and_then(Value::as_str).unwrap_or("USD").to_string()))
}

/// Anthropic reports the same windows twice: the older top-level `five_hour` / `seven_day`
/// keys, and a newer `limits` array that also carries per-model caps. The array wins where it
/// exists, because it is the only shape that names which model a weekly cap applies to.
pub fn parse(json: &Value, plan_name: Option<&str>) -> PlanLimits {
    let mut out = PlanLimits { limits: Vec::new(), plan_name: plan_name.map(capitalized), extra: None };
    let entries = json.get("limits").and_then(Value::as_array).filter(|list| !list.is_empty());
    if let Some(entries) = entries {
        for entry in entries {
            let Some(percent) = number(entry.get("percent")) else { continue };
            let kind = entry.get("kind").and_then(Value::as_str).unwrap_or("limit");
            let scoped = entry.get("scope").and_then(|s| s.get("model")).and_then(|m| m.get("display_name")).and_then(Value::as_str);
            out.limits.push(LimitWindow {
                id: format!("{kind}{}", scoped.map(|m| format!("-{m}")).unwrap_or_default()),
                label: label(kind, scoped),
                percent_used: percent,
                resets_at: date(entry.get("resets_at")),
                detail: scoped.map(|m| format!("{m} only")),
            });
        }
    } else {
        for (key, label) in [
            ("five_hour", "Session (5 hours)"),
            ("seven_day", "Weekly limit"),
            ("seven_day_opus", "Weekly limit (Opus)"),
            ("seven_day_sonnet", "Weekly limit (Sonnet)"),
        ] {
            let Some(window) = json.get(key).filter(|w| w.is_object()) else { continue };
            let Some(percent) = number(window.get("utilization")) else { continue };
            out.limits.push(LimitWindow {
                id: key.to_string(),
                label: label.to_string(),
                percent_used: percent,
                resets_at: date(window.get("resets_at")),
                detail: None,
            });
        }
    }

    if let Some(extra) = json.get("extra_usage").filter(|e| e.is_object()) {
        // The `extra_usage` block is in minor units for the limit and major for the amount
        // used, so the `spend` block is preferred where it exists — it states its own exponent
        // instead of leaving the scale to be guessed.
        let spend = json.get("spend").filter(|s| s.is_object());
        let stated = spend.and_then(|spend| Some((spend, money(spend.get("used"))?, money(spend.get("limit"))?)));
        out.extra = Some(match stated {
            Some((spend, (used, currency), (limit, _))) => {
                ExtraUsage { enabled: spend.get("enabled").and_then(Value::as_bool).unwrap_or(false), used, limit, currency }
            }
            None => ExtraUsage {
                enabled: extra.get("is_enabled").and_then(Value::as_bool).unwrap_or(false),
                used: number(extra.get("used_credits")).unwrap_or(0.0),
                limit: number(extra.get("monthly_limit")).unwrap_or(0.0) / 100.0,
                currency: extra.get("currency").and_then(Value::as_str).unwrap_or("USD").to_string(),
            },
        });
    }
    out
}

/// The sign-in out of what Claude Code stored, and when it runs out (milliseconds since 1970).
pub fn decode(data: &[u8]) -> Option<(Token, Option<f64>)> {
    let root: Value = serde_json::from_slice(data).ok()?;
    let oauth = root.get("claudeAiOauth").filter(|o| o.is_object())?;
    let access = oauth.get("accessToken").and_then(Value::as_str).filter(|t| !t.is_empty())?;
    let token = Token {
        access_token: access.to_string(),
        subscription_type: oauth.get("subscriptionType").and_then(Value::as_str).map(str::to_string),
    };
    Some((token, number(oauth.get("expiresAt"))))
}

/// What the login keychain holds under Claude Code's name, through the `security` tool. Never
/// called by a test.
pub fn read_keychain() -> Option<Vec<u8>> {
    // On Linux Claude Code keeps them in its file alone.
    if !cfg!(target_os = "macos") {
        return None;
    }
    let out = std::process::Command::new("/usr/bin/security")
        .args(["find-generic-password", "-s", "Claude Code-credentials", "-w"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

/// Claude Code keeps its OAuth tokens in the login keychain, and older versions kept them in
/// `~/.claude/.credentials.json`. The file is tried first because reading it can never raise a
/// keychain dialog; `keychain` is asked only when the file has no live token.
pub fn credentials(home: &Path, now: f64, keychain: impl FnOnce() -> Option<Vec<u8>>) -> Option<Token> {
    let from_file = std::fs::read(home.join(".claude/.credentials.json")).ok().and_then(|data| decode(&data));
    if let Some((token, expires)) = from_file {
        if expires.is_none_or(|millis| millis / 1000.0 > now) {
            return Some(token);
        }
    }
    keychain().and_then(|data| decode(&data)).map(|(token, _)| token)
}

/// Asks Anthropic (at `api`; a test names a stand-in) for the plan's windows. Blocks for as
/// long as the request does: call it off the window's thread.
pub fn fetch(api: &str, token: Option<&Token>) -> Result<PlanLimits, String> {
    let token = token.ok_or_else(|| crate::say::said("No Claude Code sign-in found on this Mac. Run `claude` once, then refresh."))?;
    let mut request = Request::get(format!("{api}/api/oauth/usage"))
        .header("Authorization", &format!("Bearer {}", token.access_token))
        .header("Accept", "application/json")
        .header("anthropic-beta", BETA_HEADER)
        .header("User-Agent", "claude-code/2.1.0");
    request.timeout = Duration::from_secs(20);
    let response = http::send(&request)?;
    match response.status {
        200 => {}
        401 => return Err("Claude Code's saved token has expired. Run `claude` once to refresh it, then reload.".into()),
        429 => return Err("Anthropic is rate limiting the usage endpoint. It will be tried again on the next refresh.".into()),
        status => return Err(format!("Anthropic returned HTTP {status} for the usage endpoint.")),
    }
    let json = response.json().filter(Value::is_object).ok_or("Anthropic's usage response could not be read.")?;
    Ok(parse(&json, token.subscription_type.as_deref()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::standin::StandIn;
    use serde_json::json;

    #[test]
    fn the_limits_array_names_the_windows_and_the_model_a_cap_is_for() {
        let json = json!({ "limits": [
            { "kind": "session", "group": "session", "percent": 5, "resets_at": "2026-09-04T02:49:59.820206+00:00", "scope": null },
            { "kind": "weekly_all", "group": "weekly", "percent": 47, "resets_at": "2026-09-04T08:59:59.820230+00:00", "scope": null },
            { "kind": "weekly_scoped", "group": "weekly", "percent": 69, "resets_at": "2026-09-04T08:59:59.820482+00:00", "scope": { "model": { "id": null, "display_name": "Fable" } } },
            { "kind": "weekly_scoped", "percent": "3" }, { "kind": "monthly_all", "percent": 1 }, { "kind": "burst_window", "percent": 2 }, { "kind": "no_percent" },
        ] });
        let result = parse(&json, Some("max"));
        assert_eq!(result.plan_name.as_deref(), Some("Max"));
        assert_eq!(
            result.limits.iter().map(|l| (l.id.as_str(), l.label.as_str(), l.percent_used)).collect::<Vec<_>>(),
            [
                ("session", "Session (5 hours)", 5.0),
                ("weekly_all", "Weekly limit", 47.0),
                ("weekly_scoped-Fable", "Weekly limit — Fable", 69.0),
                ("weekly_scoped", "Weekly limit (scoped)", 3.0),
                ("monthly_all", "Monthly limit", 1.0),
                ("burst_window", "Burst Window", 2.0),
            ]
        );
        assert_eq!((result.limits[2].detail.as_deref(), result.limits[0].detail.as_deref()), (Some("Fable only"), None));
        assert!(result.limits[0].resets_at.is_some_and(|at| (at - 1_788_490_199.820206).abs() < 0.001));

        // The older flat keys are still what some accounts get back.
        let flat = json!({ "five_hour": { "utilization": 12.5, "resets_at": "2026-09-04T02:49:59Z" }, "seven_day": { "utilization": 47.0, "resets_at": "2026-09-04T08:59:59Z" },
            "seven_day_opus": { "utilization": 80.0, "resets_at": null }, "limits": [] });
        let result = parse(&flat, None);
        assert_eq!(
            result.limits.iter().map(|l| l.label.as_str()).collect::<Vec<_>>(),
            ["Session (5 hours)", "Weekly limit", "Weekly limit (Opus)"]
        );
        assert_eq!((result.limits[0].percent_used, result.limits[2].resets_at, result.plan_name), (12.5, None, None));

        // Nothing in, nothing out: no limits rather than zeroed ones.
        let empty = parse(&json!({}), None);
        assert!(empty.limits.is_empty() && empty.extra.is_none());
    }

    #[test]
    fn extra_usage_is_read_at_its_stated_scale() {
        let json = json!({ "limits": [],
            "extra_usage": { "is_enabled": false, "monthly_limit": 28000, "used_credits": 0.0, "currency": "CAD" },
            "spend": { "used": { "amount_minor": 1250, "currency": "CAD", "exponent": 2 }, "limit": { "amount_minor": 28000, "currency": "CAD", "exponent": 2 }, "enabled": true } });
        let extra = parse(&json, None).extra.unwrap();
        assert_eq!(extra, ExtraUsage { enabled: true, used: 12.5, limit: 280.0, currency: "CAD".into() });
        assert!((extra.utilization() - 12.5 / 280.0).abs() < 1e-9);
        // Without the spend block, the limit is in cents and the amount used is not.
        let older =
            parse(&json!({ "extra_usage": { "is_enabled": true, "monthly_limit": 5000, "used_credits": 7.25 } }), None).extra.unwrap();
        assert_eq!(older, ExtraUsage { enabled: true, used: 7.25, limit: 50.0, currency: "USD".into() });
    }

    #[test]
    fn the_sign_in_is_claude_codes_own_and_the_answer_is_said_in_words() {
        let home = std::env::temp_dir().join(format!("baboon-claude-limits-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        let stored = |token: &str, expires: f64| {
            json!({ "claudeAiOauth": { "accessToken": token, "subscriptionType": "max", "expiresAt": expires } }).to_string().into_bytes()
        };
        let now = 1_788_465_600.0;

        // No file: the keychain is asked. A live file: it is not. An expired file: it is again.
        assert_eq!(credentials(&home, now, || None), None);
        assert_eq!(
            credentials(&home, now, || Some(stored("from-keychain", 0.0))).map(|t| t.access_token).as_deref(),
            Some("from-keychain")
        );
        std::fs::write(home.join(".claude/.credentials.json"), stored("from-file", (now + 60.0) * 1000.0)).unwrap();
        let token = credentials(&home, now, || panic!("a live file never raises a keychain dialog")).unwrap();
        assert_eq!(token, Token { access_token: "from-file".into(), subscription_type: Some("max".into()) });
        std::fs::write(home.join(".claude/.credentials.json"), stored("stale", (now - 60.0) * 1000.0)).unwrap();
        assert_eq!(credentials(&home, now, || Some(stored("fresh", 0.0))).map(|t| t.access_token).as_deref(), Some("fresh"));
        assert_eq!(decode(br#"{"claudeAiOauth":{"accessToken":""}}"#), None);
        let _ = std::fs::remove_dir_all(&home);

        let server = StandIn::serve(|asked| match asked.header("authorization") {
            Some("Bearer good") => (200, "application/json", r#"{"five_hour":{"utilization":12.5}}"#.to_string()),
            Some("Bearer old") => (401, "application/json", "{}".to_string()),
            Some("Bearer busy") => (429, "application/json", "{}".to_string()),
            Some("Bearer odd") => (200, "application/json", "[1]".to_string()),
            _ => (500, "text/plain", "no".to_string()),
        });
        let with = |access: &str| fetch(&server.url, Some(&Token { access_token: access.into(), subscription_type: Some("pro".into()) }));
        let good = with("good").unwrap();
        assert_eq!((good.plan_name.as_deref(), good.limits[0].label.as_str()), (Some("Pro"), "Session (5 hours)"));
        assert_eq!(with("old").unwrap_err(), "Claude Code's saved token has expired. Run `claude` once to refresh it, then reload.");
        assert_eq!(with("busy").unwrap_err(), "Anthropic is rate limiting the usage endpoint. It will be tried again on the next refresh.");
        assert_eq!(with("odd").unwrap_err(), "Anthropic's usage response could not be read.");
        assert_eq!(with("other").unwrap_err(), "Anthropic returned HTTP 500 for the usage endpoint.");
        assert_eq!(
            fetch(&server.url, None).unwrap_err(),
            crate::say::said("No Claude Code sign-in found on this Mac. Run `claude` once, then refresh.")
        );
        let asked = server.asked();
        assert_eq!(
            (asked[0].path(), asked[0].header("anthropic-beta"), asked[0].header("user-agent")),
            ("/api/oauth/usage", Some("oauth-2025-04-20"), Some("claude-code/2.1.0"))
        );
        assert_eq!(asked.len(), 5, "no sign-in, no request");
    }
}

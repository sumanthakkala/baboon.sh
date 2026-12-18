//! What sessions have spent, and how full their context is — the values the log reader fills
//! and the pod totals are added up from.

use crate::pricing::{self, Tokens};
use crate::process::Provider;
use std::ops::{Add, AddAssign};

/// One share of what was spent: the tokens, the calls that made them, and what those calls
/// would have cost at list rates.
///
/// `unpriced` is true once a call named a model with no published price, so a cost that is
/// short of its tokens says so rather than passing for the whole. `tokens_unrecorded` is true
/// once a share came from a harness that keeps its money but not its tokens (Crush): its cost
/// is the CLI's own figure, and its zero tokens are a blank in the record.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SpendShare {
    pub tokens: Tokens,
    pub requests: i64,
    pub cost_usd: f64,
    pub unpriced: bool,
    pub tokens_unrecorded: bool,
}

impl SpendShare {
    pub fn is_empty(&self) -> bool {
        self.requests == 0 && self.tokens.is_empty() && self.cost_usd == 0.0
    }

    pub fn record(&mut self, tokens: Tokens, model: Option<&str>, cache_write_1h: i64) {
        self.tokens += tokens;
        self.requests += 1;
        match model.and_then(|model| pricing::cost(model, tokens, cache_write_1h)) {
            Some(cost) => self.cost_usd += cost,
            None => self.unpriced = true,
        }
    }
}

impl Add for SpendShare {
    type Output = SpendShare;
    fn add(self, other: SpendShare) -> SpendShare {
        SpendShare {
            tokens: self.tokens + other.tokens,
            requests: self.requests + other.requests,
            cost_usd: self.cost_usd + other.cost_usd,
            unpriced: self.unpriced || other.unpriced,
            tokens_unrecorded: self.tokens_unrecorded || other.tokens_unrecorded,
        }
    }
}

impl AddAssign for SpendShare {
    fn add_assign(&mut self, other: SpendShare) {
        *self = *self + other;
    }
}

/// Everything one session has spent since it began — every call it has made, including the
/// ones a compaction later folded away.
///
/// Three shares, because they answer different questions and must not be added blindly:
/// `own` — the calls this session made; `subagents` — the calls its subagents made (real tokens
/// on the same bill, but not this session's context); `carried` — records the log inherited
/// from the session it was resumed from, already counted under that session and so kept out of
/// every total.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SessionSpend {
    pub own: SpendShare,
    pub subagents: SpendShare,
    pub carried: SpendShare,
}

impl SessionSpend {
    /// What the session cost: its own calls and its subagents'.
    pub fn total(&self) -> SpendShare {
        self.own + self.subagents
    }

    pub fn is_empty(&self) -> bool {
        self.own.is_empty() && self.subagents.is_empty()
    }
}

impl Add for SessionSpend {
    type Output = SessionSpend;
    fn add(self, other: SessionSpend) -> SessionSpend {
        SessionSpend { own: self.own + other.own, subagents: self.subagents + other.subagents, carried: self.carried + other.carried }
    }
}

impl AddAssign for SessionSpend {
    fn add_assign(&mut self, other: SessionSpend) {
        *self = *self + other;
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProviderSpend {
    pub provider: Provider,
    pub spend: SessionSpend,
    pub sessions: i64,
}

/// What a pod (or any set of worktrees) has spent, with the sessions behind it: the total, the
/// split by provider, and how many sessions each provider contributed. Arithmetic over sessions
/// already found — nothing here reads a file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PodSpend {
    pub spend: SessionSpend,
    /// In the providers' own order (Codex, Claude Code, Droid, Crush), those with sessions only.
    pub providers: Vec<ProviderSpend>,
    pub sessions: i64,
}

impl PodSpend {
    pub fn of<'a>(sessions: impl IntoIterator<Item = (Provider, &'a SessionSpend)>) -> PodSpend {
        let mut out = PodSpend::default();
        for (provider, spend) in sessions {
            out.spend += *spend;
            out.sessions += 1;
            match out.providers.iter_mut().find(|entry| entry.provider == provider) {
                Some(entry) => {
                    entry.spend += *spend;
                    entry.sessions += 1;
                }
                None => out.providers.push(ProviderSpend { provider, spend: *spend, sessions: 1 }),
            }
        }
        out.providers.sort_by_key(|entry| entry.provider.order());
        out
    }

    /// Several worktrees' spends as one: the same figure `of` gives for all their sessions.
    pub fn merged(parts: &[PodSpend]) -> PodSpend {
        let mut out = PodSpend::default();
        for part in parts {
            out.spend += part.spend;
            out.sessions += part.sessions;
            for entry in &part.providers {
                match out.providers.iter_mut().find(|sum| sum.provider == entry.provider) {
                    Some(sum) => {
                        sum.spend += entry.spend;
                        sum.sessions += entry.sessions;
                    }
                    None => out.providers.push(*entry),
                }
            }
        }
        out.providers.sort_by_key(|entry| entry.provider.order());
        out
    }
}

/// How full a session's context is, as the harness last reported it: the tokens the model was
/// given on its latest call, and what they were made of.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContextUsage {
    /// The prompt the model was given on its latest call, in tokens — the one meaning for every
    /// harness. Claude Code: fresh input plus what was written to and read from the cache;
    /// Codex: the call's `input_tokens`, cached part included.
    pub used: i64,
    /// Input the model had not seen before.
    pub input: i64,
    /// Input served from the prompt cache.
    pub cached: i64,
    /// Input written to the cache on this call (Claude Code only).
    pub cache_creation: i64,
    /// The reply's output tokens, thinking included.
    pub output: i64,
    /// The thinking (reasoning) tokens within `output`.
    pub thinking: i64,
    /// Seconds since 1970.
    pub at: Option<f64>,
}

/// What the session has cost so far, when the harness keeps a running total (Codex does).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionTotals {
    pub input: i64,
    pub cached: i64,
    pub output: i64,
    pub reasoning: i64,
    pub total: i64,
}

/// One compaction, as Claude Code describes it in the log.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompactionRecord {
    /// `auto` or `manual`.
    pub trigger: Option<String>,
    /// Tokens in the context before and after.
    pub before: Option<i64>,
    pub after: Option<i64>,
    /// Tokens dropped by every compaction of the session so far.
    pub dropped_so_far: Option<i64>,
}

/// A session's context, as its log tells it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SessionContext {
    pub usage: ContextUsage,
    /// The context window in tokens: reported by the harness (Codex), or assumed from the model
    /// (Claude Code does not record it).
    pub window: Option<i64>,
    pub window_reported: bool,
    pub totals: Option<SessionTotals>,
}

impl SessionContext {
    /// How full the window is, 0…1, when the window is known.
    pub fn fraction(&self) -> Option<f64> {
        let window = self.window.filter(|w| *w > 0)?;
        Some((self.usage.used as f64 / window as f64).min(1.0))
    }
}

/// Claude Code's window for `model`: a million for the Claude 5 family and for a model asked for
/// with `[1m]`, two hundred thousand otherwise — and, when the log's own compactions happened
/// above that (`ceiling`), the next round figure that holds them. `None` for every other
/// harness, which either reports its window or has none the app knows.
pub fn assumed_window(provider: Provider, model: Option<&str>, ceiling: Option<i64>) -> Option<i64> {
    if provider != Provider::ClaudeCode {
        return None;
    }
    let model = model.map(str::to_lowercase).filter(|m| !m.is_empty())?;
    let mut window = 200_000;
    // `^claude-[a-z]+-5(-|$)`
    let five = model.strip_prefix("claude-").is_some_and(|rest| {
        let family: String = rest.chars().take_while(char::is_ascii_lowercase).collect();
        !family.is_empty() && rest[family.len()..].strip_prefix("-5").is_some_and(|tail| tail.is_empty() || tail.starts_with('-'))
    });
    if model.contains("[1m]") || five {
        window = 1_000_000;
    }
    if let Some(ceiling) = ceiling {
        if ceiling as f64 > window as f64 * 1.1 {
            window = [200_000, 500_000, 1_000_000, 2_000_000, 5_000_000].into_iter().find(|w| *w >= ceiling).unwrap_or(ceiling);
        }
    }
    Some(window)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_is_assumed_from_the_model_and_raised_by_what_the_log_shows() {
        let claude = Provider::ClaudeCode;
        assert_eq!(assumed_window(claude, Some("claude-opus-4-5"), None), Some(200_000));
        assert_eq!(assumed_window(claude, Some("claude-fable-5"), None), Some(1_000_000));
        assert_eq!(assumed_window(claude, Some("claude-opus-5-1"), None), Some(1_000_000));
        assert_eq!(assumed_window(claude, Some("claude-sonnet-50"), None), Some(200_000));
        assert_eq!(assumed_window(claude, Some("claude-sonnet-4-6[1m]"), None), Some(1_000_000));
        assert_eq!(assumed_window(claude, Some("claude-opus-4-5"), Some(210_000)), Some(200_000), "within a tenth is the same window");
        assert_eq!(assumed_window(claude, Some("claude-opus-4-5"), Some(400_000)), Some(500_000));
        assert_eq!(assumed_window(claude, Some("claude-opus-4-5"), Some(9_000_000)), Some(9_000_000));
        assert_eq!(assumed_window(claude, None, None), None);
        assert_eq!(assumed_window(Provider::Codex, Some("gpt-5.5"), None), None);
    }

    #[test]
    fn a_pod_adds_its_sessions_by_provider_and_leaves_carried_history_out_of_the_total() {
        let mut a = SessionSpend::default();
        a.own.record(Tokens { input: 100, output: 10, ..Default::default() }, Some("claude-opus-5"), 0);
        a.carried.record(Tokens { input: 5_000, ..Default::default() }, Some("claude-opus-5"), 0);
        let mut b = SessionSpend::default();
        b.subagents.record(Tokens { input: 7, ..Default::default() }, Some("no-such-model"), 0);
        let none = SessionSpend::default();
        let pod = PodSpend::of([(Provider::ClaudeCode, &a), (Provider::Codex, &b), (Provider::ClaudeCode, &none)]);
        assert_eq!(pod.sessions, 3);
        assert_eq!(pod.spend.total().tokens.total(), 117);
        assert!(pod.spend.total().unpriced, "a call with no price makes the money a floor");
        let order: Vec<(Provider, i64)> = pod.providers.iter().map(|p| (p.provider, p.sessions)).collect();
        assert_eq!(order, [(Provider::Codex, 1), (Provider::ClaudeCode, 2)]);
        assert_eq!(PodSpend::merged(&[pod.clone(), PodSpend::default(), pod.clone()]).sessions, 6);
    }
}

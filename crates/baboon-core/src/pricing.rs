//! Published list prices for the models the local logs name, and the arithmetic that turns one
//! request's token split into dollars.
//!
//! What this is and is not: the CLIs log tokens, never money, so every figure is an estimate at
//! API list rates. On a subscription the same work is covered by the plan — the number answers
//! "what would this have cost on the API". A model with no entry here still counts its tokens;
//! its cost is withheld rather than zeroed.
//!
//! Rates are per token (list price ÷ 1M). Sources: Anthropic and OpenAI pricing pages.

use std::ops::{Add, AddAssign};
use std::sync::LazyLock;

/// One request's tokens, split the way they are billed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tokens {
    pub input: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    pub output: i64,
    /// Thinking tokens, already counted inside `output`. Reported, never added.
    pub reasoning: i64,
}

impl Tokens {
    pub fn total(&self) -> i64 {
        self.input + self.cache_read + self.cache_write + self.output
    }

    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }
}

impl Add for Tokens {
    type Output = Tokens;
    fn add(self, other: Tokens) -> Tokens {
        Tokens {
            input: self.input + other.input,
            cache_read: self.cache_read + other.cache_read,
            cache_write: self.cache_write + other.cache_write,
            output: self.output + other.output,
            reasoning: self.reasoning + other.reasoning,
        }
    }
}

impl AddAssign for Tokens {
    fn add_assign(&mut self, other: Tokens) {
        *self = *self + other;
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    /// Writing to the short (5-minute) cache. Anthropic charges 1.25x input; OpenAI's newer
    /// models charge it separately, and the older ones fold it into plain input.
    pub cache_write: f64,
    /// Writing to the one-hour cache — Anthropic only, 2x input.
    pub cache_write_1h: f64,
    /// Input tokens in a single request above which the long-context rates apply.
    pub long_context_threshold: Option<i64>,
    /// Anthropic charges the premium only when the model actually ran with the 1M window,
    /// which Claude Code marks in the model name; OpenAI charges it on size alone.
    pub long_context_needs_variant_marker: bool,
    pub long_input_multiplier: f64,
    pub long_output_multiplier: f64,
}

const M: f64 = 1_000_000.0;

/// Anthropic's shape: cache writes are 1.25x (5m) and 2x (1h) the input rate, reads are a tenth
/// of it unless the model says otherwise.
fn anthropic(input: f64, output: f64, cache_read: Option<f64>, long_context: bool) -> Price {
    Price {
        input: input / M,
        output: output / M,
        cache_read: cache_read.unwrap_or(input * 0.1) / M,
        cache_write: input * 1.25 / M,
        cache_write_1h: input * 2.0 / M,
        long_context_threshold: long_context.then_some(200_000),
        long_context_needs_variant_marker: true,
        long_input_multiplier: 2.0,
        long_output_multiplier: 1.5,
    }
}

/// OpenAI's shape: cache reads are a tenth of input; a cache write costs plain input unless the
/// model prices it separately.
fn open_ai(input: f64, output: f64, cache_write: Option<f64>, long_context_above: Option<i64>) -> Price {
    let write = cache_write.unwrap_or(input);
    Price {
        input: input / M,
        output: output / M,
        cache_read: input * 0.1 / M,
        cache_write: write / M,
        cache_write_1h: write / M,
        long_context_threshold: long_context_above,
        long_context_needs_variant_marker: false,
        long_input_multiplier: 2.0,
        long_output_multiplier: 1.5,
    }
}

/// Keys longest first, so `gpt-5.1-codex-max` never resolves against `gpt-5.1`.
static TABLE: LazyLock<Vec<(&'static str, Price)>> = LazyLock::new(|| {
    let long = Some(272_000);
    let mut table = vec![
        // Anthropic — Claude Code, and Droid when it routes to Claude.
        ("claude-fable-5-1", anthropic(10.0, 50.0, Some(0.25), true)),
        ("claude-mythos-5-1", anthropic(10.0, 50.0, Some(0.25), true)),
        ("claude-fable-5", anthropic(10.0, 50.0, Some(1.0), true)),
        ("claude-mythos-5", anthropic(10.0, 50.0, Some(1.0), true)),
        ("claude-opus-5", anthropic(5.0, 25.0, None, true)),
        ("claude-opus-4-8", anthropic(5.0, 25.0, None, true)),
        ("claude-opus-4-7", anthropic(5.0, 25.0, None, true)),
        ("claude-opus-4-6", anthropic(5.0, 25.0, None, true)),
        ("claude-opus-4-5", anthropic(5.0, 25.0, None, false)),
        ("claude-opus-4-1", anthropic(15.0, 75.0, None, false)),
        ("claude-opus-4", anthropic(15.0, 75.0, None, false)),
        ("claude-sonnet-5", anthropic(2.0, 10.0, None, true)),
        ("claude-sonnet-4-6", anthropic(3.0, 15.0, None, true)),
        ("claude-sonnet-4-5", anthropic(3.0, 15.0, None, false)),
        ("claude-sonnet-4", anthropic(3.0, 15.0, None, false)),
        ("claude-haiku-4-5", anthropic(1.0, 5.0, None, false)),
        ("claude-3-5-haiku", anthropic(0.8, 4.0, None, false)),
        // OpenAI — Codex. Long context above 272K on the models that price it separately.
        ("gpt-5.6-sol", open_ai(5.0, 30.0, Some(6.25), long)),
        ("gpt-5.6-terra", open_ai(2.0, 12.0, Some(2.5), long)),
        ("gpt-5.6-luna", open_ai(0.2, 1.2, Some(0.25), long)),
        ("gpt-5.5-pro", open_ai(30.0, 180.0, None, None)),
        ("gpt-5.5", open_ai(5.0, 30.0, None, long)),
        ("gpt-5.4-pro", open_ai(30.0, 180.0, None, None)),
        ("gpt-5.4-mini", open_ai(0.75, 4.5, None, None)),
        ("gpt-5.4-nano", open_ai(0.2, 1.25, None, None)),
        ("gpt-5.4", open_ai(2.5, 15.0, None, long)),
        ("gpt-5.3-codex-spark", open_ai(0.0, 0.0, None, None)),
        ("gpt-5.3-codex", open_ai(1.75, 14.0, None, None)),
        ("gpt-5.2-pro", open_ai(21.0, 168.0, None, None)),
        ("gpt-5.2-codex", open_ai(1.75, 14.0, None, None)),
        ("gpt-5.2", open_ai(1.75, 14.0, None, None)),
        ("gpt-5.1-codex-mini", open_ai(0.25, 2.0, None, None)),
        ("gpt-5.1-codex-max", open_ai(1.25, 10.0, None, None)),
        ("gpt-5.1-codex", open_ai(1.25, 10.0, None, None)),
        ("gpt-5.1", open_ai(1.25, 10.0, None, None)),
        ("gpt-5-codex", open_ai(1.25, 10.0, None, None)),
        ("gpt-5-pro", open_ai(15.0, 120.0, None, None)),
        ("gpt-5-mini", open_ai(0.25, 2.0, None, None)),
        ("gpt-5-nano", open_ai(0.05, 0.4, None, None)),
        ("gpt-5", open_ai(1.25, 10.0, None, None)),
        ("o3", open_ai(2.0, 8.0, None, None)),
        ("o4-mini", open_ai(1.1, 4.4, None, None)),
    ];
    table.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(b.0)));
    table
});

fn exact(name: &str) -> Option<Price> {
    TABLE.iter().find(|(key, _)| *key == name).map(|(_, price)| *price)
}

/// The logged id, trimmed and lower-cased, decorations kept: "opus-5[1m]" and "opus-5" bill
/// differently.
pub fn normalize(model: &str) -> String {
    model.trim_matches(|c: char| c.is_whitespace()).to_lowercase()
}

/// True when the model ran in a long-context configuration by name alone. Claude Code marks
/// these with a `[1m]` suffix.
pub fn is_long_context_variant(model: &str) -> bool {
    normalize(model).contains("[1m]")
}

/// "claude-opus-4-5-20251101" -> "claude-opus-4-5"; also drops a "[1m]" marker.
fn stripping_date_suffix(name: &str) -> Option<String> {
    let base = name.split('[').next().unwrap_or(name);
    let parts: Vec<&str> = base.split('-').filter(|p| !p.is_empty()).collect();
    if let Some(last) = parts.last() {
        if last.chars().count() == 8 && last.chars().all(char::is_numeric) {
            return Some(parts[..parts.len() - 1].join("-"));
        }
    }
    (base != name).then(|| base.to_string())
}

/// Resolves a logged model name to a price. Handles the two decorations the logs add: the
/// `[1m]` long-context marker Claude Code appends, and dated snapshot suffixes.
pub fn price(model: &str) -> Option<Price> {
    let name = normalize(model);
    if let Some(found) = exact(&name) {
        return Some(found);
    }
    if let Some(found) = stripping_date_suffix(&name).and_then(|dateless| exact(&dateless)) {
        return Some(found);
    }
    // Fall back to the longest known name the model starts with, which catches unreleased point
    // versions ("claude-opus-5-1") without pretending an unknown family is priced.
    TABLE.iter().find(|(key, _)| name.starts_with(key)).map(|(_, price)| *price)
}

/// What one request would cost at list rates. `cache_write_1h` is the slice of the cache write
/// that went to the one-hour cache; the rest is billed at the short-cache rate. `None` when the
/// model has no published price, so callers report the tokens and leave the money blank.
pub fn cost(model: &str, tokens: Tokens, cache_write_1h: i64) -> Option<f64> {
    let price = price(model)?;
    // Long context is priced per request: crossing the threshold reprices the whole request, it
    // does not only surcharge the tokens above the line.
    let prompt = tokens.input + tokens.cache_read + tokens.cache_write;
    let over = price.long_context_threshold.is_some_and(|threshold| prompt > threshold);
    let long = over && (!price.long_context_needs_variant_marker || is_long_context_variant(model));
    let (in_mul, out_mul) = if long { (price.long_input_multiplier, price.long_output_multiplier) } else { (1.0, 1.0) };
    let write_1h = cache_write_1h.max(0).min(tokens.cache_write);
    let write_5m = tokens.cache_write - write_1h;
    Some(
        tokens.input as f64 * price.input * in_mul
            + tokens.cache_read as f64 * price.cache_read * in_mul
            + write_5m as f64 * price.cache_write * in_mul
            + write_1h as f64 * price.cache_write_1h * in_mul
            + tokens.output as f64 * price.output * out_mul,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn names_resolve_through_their_decorations() {
        assert!(price("claude-opus-4-5-20251101").is_some());
        assert_eq!(price("Claude-Opus-5[1m] "), price("claude-opus-5"));
        assert_eq!(price("claude-opus-5-1"), price("claude-opus-5"), "an unreleased point version takes its family's price");
        assert_eq!(price("gpt-5.4-mini-2026"), exact("gpt-5.4-mini"), "the longest known name wins");
        assert_ne!(price("gpt-5.4-mini-2026"), exact("gpt-5.4"));
        assert_eq!(price("some-new-model"), None);
    }

    #[test]
    fn a_request_is_priced_by_what_its_tokens_were() {
        let tokens = Tokens { input: 1_000, cache_read: 10_000, cache_write: 2_000, output: 500, reasoning: 100 };
        // Opus 5: $5 in, $25 out, read a tenth, write 1.25x and 2x for the hour cache.
        let expected = (1_000.0 * 5.0 + 10_000.0 * 0.5 + 1_500.0 * 6.25 + 500.0 * 10.0 + 500.0 * 25.0) / M;
        assert!(close(cost("claude-opus-5", tokens, 500).unwrap(), expected));
        assert_eq!(cost("unknown", tokens, 0), None);
    }

    #[test]
    fn long_context_reprices_the_whole_request() {
        let tokens = Tokens { input: 250_000, cache_read: 0, cache_write: 0, output: 1_000, reasoning: 0 };
        let plain = (250_000.0 * 5.0 + 1_000.0 * 25.0) / M;
        // Anthropic: only when the model ran with the 1M window, which its name says.
        assert!(close(cost("claude-opus-5", tokens, 0).unwrap(), plain));
        assert!(close(cost("claude-opus-5[1m]", tokens, 0).unwrap(), (250_000.0 * 10.0 + 1_000.0 * 37.5) / M));
        // OpenAI: on size alone, above 272K.
        let big = Tokens { input: 300_000, ..tokens };
        assert!(close(cost("gpt-5.5", big, 0).unwrap(), (300_000.0 * 10.0 + 1_000.0 * 45.0) / M));
        assert!(close(cost("gpt-5.5", tokens, 0).unwrap(), (250_000.0 * 5.0 + 1_000.0 * 30.0) / M));
    }
}

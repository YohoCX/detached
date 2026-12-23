//! What a model's tokens cost: the providers' price lists and the owner's own prices.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::run_record::Metrics;

/// Date of the official provider price lists in `BUILTIN_PRICES`.
pub const BUILTIN_PRICES_AS_OF: &str = "2026-12-23";

/// USD per million tokens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ModelPrice {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BuiltinPrice {
    pub id: &'static str,
    pub base: ModelPrice,
    /// Optional long-context tier: `(prompt_tokens_threshold, price)` applied when prompt > threshold.
    pub long: Option<(u64, ModelPrice)>,
}

impl BuiltinPrice {
    pub const fn price_for_prompt(&self, prompt_tokens: Option<u64>) -> ModelPrice {
        match (prompt_tokens, self.long) {
            (Some(tokens), Some((limit, long))) if tokens > limit => long,
            _ => self.base,
        }
    }
}

pub(super) const fn mp(input: f64, output: f64, cache_read: f64, cache_write: f64) -> ModelPrice {
    ModelPrice {
        input,
        output,
        cache_read,
        cache_write,
    }
}

const fn flat(
    id: &'static str,
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write: f64,
) -> BuiltinPrice {
    BuiltinPrice {
        id,
        base: mp(input, output, cache_read, cache_write),
        long: None,
    }
}

const fn tiered(id: &'static str, base: ModelPrice, limit: u64, long: ModelPrice) -> BuiltinPrice {
    BuiltinPrice {
        id,
        base,
        long: Some((limit, long)),
    }
}

/// Built-in model rates (USD per 1M tokens) as of `BUILTIN_PRICES_AS_OF`.
pub const BUILTIN_PRICES: &[BuiltinPrice] = &[
    flat("claude-fable-5-2", 8.0, 40.0, 0.20, 10.0),
    flat("claude-mythos-5-2", 8.0, 40.0, 0.20, 10.0),
    flat("claude-fable-5-1", 10.0, 50.0, 0.25, 12.50),
    flat("claude-mythos-5-1", 10.0, 50.0, 0.25, 12.50),
    flat("claude-fable-5", 10.0, 50.0, 1.0, 12.50),
    flat("claude-opus-5-6", 4.0, 20.0, 0.20, 5.0),
    flat("claude-opus-5-5", 4.0, 20.0, 0.20, 5.0),
    flat("claude-opus-5", 5.0, 25.0, 0.50, 6.25),
    flat("claude-opus-4-8", 5.0, 25.0, 0.50, 6.25),
    flat("claude-opus-4-7", 5.0, 25.0, 0.50, 6.25),
    flat("claude-opus-4-6", 5.0, 25.0, 0.50, 6.25),
    flat("claude-opus-4-5", 5.0, 25.0, 0.50, 6.25),
    flat("claude-sonnet-5-6", 2.0, 10.0, 0.10, 2.50),
    flat("claude-sonnet-5-5", 2.0, 10.0, 0.10, 2.50),
    flat("claude-sonnet-5", 2.0, 10.0, 0.20, 2.50),
    flat("claude-sonnet-4-6", 3.0, 15.0, 0.30, 3.75),
    tiered(
        "claude-haiku-5-5",
        mp(0.10, 0.50, 0.01, 0.125),
        100_000,
        mp(0.50, 2.50, 0.05, 0.625),
    ),
    flat("claude-haiku-4-5", 1.0, 5.0, 0.10, 1.25),
    flat("gpt-6.3-astra", 8.0, 40.0, 0.40, 0.0),
    tiered(
        "gpt-6.2-astra",
        mp(8.0, 40.0, 0.40, 0.0),
        272_000,
        mp(16.0, 60.0, 0.80, 0.0),
    ),
    tiered(
        "gpt-6.2-sol",
        mp(2.0, 10.0, 0.10, 0.0),
        272_000,
        mp(4.0, 15.0, 0.20, 0.0),
    ),
    tiered(
        "gpt-5.6-sol",
        mp(5.0, 30.0, 0.50, 0.0),
        272_000,
        mp(10.0, 45.0, 1.00, 0.0),
    ),
    flat("gpt-5.3-codex", 1.75, 14.0, 0.175, 0.0),
    flat("gemini-4-carbon", 4.0, 20.0, 0.20, 0.0),
    flat("gemini-4-neon", 3.0, 15.0, 0.15, 0.0),
    flat("gemini-4-hydrogen", 1.50, 7.50, 0.075, 0.0),
    flat("gemini-pro-orchestrator-neon", 3.0, 15.0, 0.15, 0.0),
    flat("gemini-pro-orchestrator", 4.0, 20.0, 0.20, 0.0),
];

pub fn lookup_builtin(model: &str) -> Option<&'static BuiltinPrice> {
    let mut s = model.trim().to_ascii_lowercase();
    if s.is_empty() || s.starts_with('<') {
        return None;
    }
    if s.ends_with(']')
        && let Some(i) = s.rfind('[')
    {
        s.truncate(i);
        let len = s.trim_end().len();
        s.truncate(len);
    }
    let mut cur = s.as_str();
    loop {
        if let Some(found) = find_builtin_exact(cur) {
            return Some(found);
        }
        match strip_model_suffix(cur) {
            Some(next) => cur = next,
            None => return find_builtin_older(cur),
        }
    }
}

fn find_builtin_exact(id: &str) -> Option<&'static BuiltinPrice> {
    let canonical = match id {
        "opus" => "claude-opus-5-6",
        "sonnet" => "claude-sonnet-5-6",
        "haiku" => "claude-haiku-5-5",
        "fable" => "claude-fable-5-2",
        "mythos" => "claude-mythos-5-2",
        _ => id,
    };
    BUILTIN_PRICES.iter().find(|p| p.id == canonical)
}

/// An id without its version, and the version: `gpt-6.2-sol` is `gpt sol` and 6, 2.
fn family(id: &str) -> (Vec<&str>, Vec<u32>) {
    let (version, name): (Vec<_>, Vec<_>) = id
        .split(['-', '.'])
        .partition(|part| part.bytes().all(|b| b.is_ascii_digit()));
    (
        name,
        version.iter().filter_map(|n| n.parse().ok()).collect(),
    )
}

/// The newest model of the same family that is older than `id`.
fn find_builtin_older(id: &str) -> Option<&'static BuiltinPrice> {
    let (name, version) = family(id);
    BUILTIN_PRICES
        .iter()
        .map(|p| (family(p.id), p))
        .filter(|((n, v), _)| *n == name && *v < version)
        .max_by(|((_, a), _), ((_, b), _)| a.cmp(b))
        .map(|(_, p)| p)
}

fn strip_model_suffix(s: &str) -> Option<&str> {
    for suffix in ["-high", "-low", "-medium", "-xhigh"] {
        if let Some(head) = s.strip_suffix(suffix) {
            return Some(head);
        }
    }
    if let Some((head, tail)) = s.rsplit_once('-')
        && tail.len() == 8
        && tail.bytes().all(|b| b.is_ascii_digit())
    {
        return Some(head);
    }
    let b = s.as_bytes();
    if b.len() > 11
        && b[b.len() - 11] == b'-'
        && b[b.len() - 6] == b'-'
        && b[b.len() - 3] == b'-'
        && b[b.len() - 10..b.len() - 6].iter().all(u8::is_ascii_digit)
        && b[b.len() - 5..b.len() - 3].iter().all(u8::is_ascii_digit)
        && b[b.len() - 2..].iter().all(u8::is_ascii_digit)
    {
        return Some(&s[..s.len() - 11]);
    }
    None
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pricing {
    /// User overrides: model id -> USD per million tokens. Overrides win over `BUILTIN_PRICES`.
    pub models: BTreeMap<String, ModelPrice>,
}

impl Pricing {
    pub fn price_for(&self, model: &str, prompt_tokens: Option<u64>) -> Option<ModelPrice> {
        if let Some(&price) = self.models.get(model) {
            return Some(price);
        }
        let builtin = lookup_builtin(model)?;
        Some(match self.models.get(builtin.id) {
            Some(&price) => price,
            None => builtin.price_for_prompt(prompt_tokens),
        })
    }

    pub fn estimate(&self, metrics: &Metrics) -> Option<f64> {
        // TurnRecord metrics sum tokens across all requests in a turn, so apply the base tier.
        self.estimate_with_prompt(metrics, None)
    }

    pub fn estimate_request(&self, metrics: &Metrics) -> Option<f64> {
        let prompt = metrics
            .tokens
            .map_or(0, |(i, _)| i)
            .saturating_add(metrics.cache_read.unwrap_or(0))
            .saturating_add(metrics.cache_write.unwrap_or(0));
        self.estimate_with_prompt(metrics, Some(prompt))
    }

    fn estimate_with_prompt(&self, metrics: &Metrics, prompt: Option<u64>) -> Option<f64> {
        let model = metrics.model.as_deref()?;
        if metrics.tokens.is_none() && metrics.cache_read.is_none() && metrics.cache_write.is_none()
        {
            return None;
        }
        let price = self.price_for(model, prompt)?;
        let (input, output) = metrics.tokens.unwrap_or_default();
        let cache_read = metrics.cache_read.unwrap_or(0);
        let cache_write = metrics.cache_write.unwrap_or(0);
        let cost = (input as f64 * price.input
            + output as f64 * price.output
            + cache_read as f64 * price.cache_read
            + cache_write as f64 * price.cache_write)
            / 1_000_000.0;
        (cost.is_finite() && cost >= 0.0).then_some(cost)
    }
}

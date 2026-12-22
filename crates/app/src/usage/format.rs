//! Tokens, cost and time as Usage and History write them.

use detached_core::limits::reset_time;
use detached_core::usage::{Totals, WindowShare};

const PERIODS_MOST: usize = 10;

pub fn tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.2}M", n as f64 / 1_000_000.0)
    } else if n >= 10_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else if n >= 1_000 {
        format!("{},{:03}", n / 1_000, n % 1_000)
    } else {
        n.to_string()
    }
}

fn usd(v: f64) -> String {
    if v >= 0.01 || v == 0.0 {
        format!("${v:.2}")
    } else {
        format!("${v:.4}")
    }
}

/// None where nothing is known of the cost.
pub(super) fn spent(t: &Totals) -> Option<f64> {
    match (t.reported_cost, t.estimated_cost) {
        (None, None) => None,
        (reported, estimated) => Some(reported.unwrap_or(0.) + estimated.unwrap_or(0.)),
    }
}

/// The whole cost, `~` when a part of it is counted from prices.
pub fn cost(t: &Totals) -> String {
    let about = if t.estimated_cost.is_some() { "~" } else { "" };
    spent(t).map_or_else(|| "—".into(), |sum| format!("{about}{}", usd(sum)))
}

/// Where the cost comes from.
pub fn cost_source(t: &Totals) -> String {
    match (t.reported_cost, t.estimated_cost) {
        (Some(r), Some(e)) => format!("{} reported, ~{} from prices", usd(r), usd(e)),
        (Some(_), None) => "reported by the agent".into(),
        (None, Some(_)) => "counted from prices".into(),
        (None, None) => "no cost and no prices".into(),
    }
}

pub(super) fn cache(t: &Totals) -> u64 {
    (t.cache_read_tokens).saturating_add(t.cache_write_tokens)
}

fn uncached(t: &Totals) -> &'static str {
    match t.input_includes_cache_turns {
        0 => "uncached",
        _ => "uncached*",
    }
}

pub(super) fn tokens_split(t: &Totals) -> String {
    let (input, output) = (tokens(t.prompt_tokens()), tokens(t.output_tokens));
    match cache(t) {
        0 => format!("{input} in · {output} out"),
        cache => format!(
            "{input} in · {output} out ({} {}, {} cache)",
            tokens(t.input_tokens),
            uncached(t),
            tokens(cache),
        ),
    }
}

/// Whether some turns did not say what of their input came from the cache.
fn unsure(t: &Totals) -> bool {
    t.cache_unrecorded_turns + t.input_includes_cache_turns > 0
}

pub(super) fn input_cell(t: &Totals) -> String {
    let star = if unsure(t) { "*" } else { "" };
    format!("{}{star}", tokens(t.prompt_tokens()))
}

pub(super) fn cache_cell(t: &Totals) -> String {
    match (cache(t), unsure(t)) {
        (0, true) => "—".into(),
        (n, true) => format!("{}*", tokens(n)),
        (n, false) => tokens(n),
    }
}

pub(super) fn input_tip(t: &Totals) -> Option<String> {
    let cache = cache(t);
    let split = (cache > 0).then(|| {
        format!(
            "{} {} + {} cache",
            tokens(t.input_tokens),
            uncached(t),
            tokens(cache)
        )
    });
    lines(split, t)
}

pub(super) fn cache_tip(t: &Totals) -> Option<String> {
    let split = (cache(t) > 0).then(|| {
        let (read, write) = (tokens(t.cache_read_tokens), tokens(t.cache_write_tokens));
        format!("{read} read / {write} write")
    });
    lines(split, t)
}

fn lines(first: Option<String>, t: &Totals) -> Option<String> {
    let lines: Vec<_> = first.into_iter().chain(gaps(t)).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn gaps(t: &Totals) -> impl Iterator<Item = String> {
    let gap = |n: u64, text: String| (n > 0).then_some(text);
    let (unrecorded, included) = (t.cache_unrecorded_turns, t.input_includes_cache_turns);
    [
        gap(
            unrecorded,
            format!("Cache not recorded for {unrecorded} turn(s)."),
        ),
        gap(
            included,
            format!("Input includes cache for {included} older turn(s), not recorded separately."),
        ),
    ]
    .into_iter()
    .flatten()
}

pub(super) fn footnote(t: &Totals) -> Option<String> {
    unsure(t).then(|| format!("* {}", gaps(t).collect::<Vec<_>>().join(" ")))
}

pub(super) fn share(s: &WindowShare) -> String {
    match s.count() {
        0 | 1 => format!("{:.1}%", s.latest()),
        n => format!(
            "{:.1}% latest · {:.1}% max ({n} periods)",
            s.latest(),
            s.max()
        ),
    }
}

pub(super) fn share_tip(s: &WindowShare) -> String {
    let periods = s.periods.iter().rev().take(PERIODS_MOST);
    let mut lines: Vec<_> = periods
        .map(|(&reset, percent)| format!("{percent:.1}% (reset {})", reset_time(reset)))
        .collect();
    let rest = s.count().saturating_sub(PERIODS_MOST);
    if rest > 0 {
        lines.push(format!(
            "… and {} before",
            ui::fmt::count(rest, "period", "periods")
        ));
    }
    lines.join("\n")
}

pub(super) fn time(ms: u64) -> String {
    let secs = ms / 1_000;
    match (secs / 3_600, secs % 3_600 / 60, secs % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, s) => format!("{m}m {s}s"),
        (h, m, _) => format!("{h}h {m}m"),
    }
}

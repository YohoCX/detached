//! Tokens, cost and time as Usage and History write them.

use detached_core::limits::reset_time;
use detached_core::usage::{Totals, WindowShare};
use kit::fmt::tokens;

const PERIODS_MOST: usize = 10;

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

/// Whether some turns in `t` have no known cost.
fn partial(t: &Totals) -> bool {
    t.turns_without_cost() > 0 || !t.unpriced_models.is_empty()
}

/// The whole cost, `~` when a part is from prices and `+` when a part has no known cost.
pub fn cost(t: &Totals) -> String {
    if let Some(sum) = spent(t) {
        let about = if t.estimated_cost.is_some() { "~" } else { "" };
        let plus = if partial(t) { " +" } else { "" };
        format!("{about}{}{plus}", usd(sum))
    } else if t.unknown_cost_turns > 0 {
        "cost unknown".into()
    } else {
        "—".into()
    }
}

/// What part of `t` has no known cost, if any.
pub(super) fn cost_missing(t: &Totals) -> Option<String> {
    let mut parts = Vec::new();
    if t.unknown_cost_turns > 0 {
        parts.push(format!(
            "{} cost unknown",
            kit::fmt::count(t.unknown_cost_turns as usize, "turn", "turns")
        ));
    }
    if !t.unpriced_models.is_empty() {
        parts.push(format!("not counted: {}", t.unpriced_models.join(", ")));
    } else if t.unpriced_turns > 0 {
        parts.push(format!(
            "{} without a price",
            kit::fmt::count(t.unpriced_turns as usize, "turn", "turns")
        ));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// Where the cost comes from, plus any unpriced models or unknown-cost turns.
pub fn cost_source(t: &Totals) -> String {
    let mut parts = Vec::new();
    match (t.reported_cost, t.estimated_cost) {
        (Some(r), Some(e)) => parts.push(format!("{} reported, ~{} from prices", usd(r), usd(e))),
        (Some(_), None) => parts.push("reported by the agent".into()),
        (None, Some(_)) => parts.push("counted from prices".into()),
        (None, None) if t.unknown_cost_turns > 0 => {
            parts.push(format!(
                "cache missing for {}",
                kit::fmt::count(t.unknown_cost_turns as usize, "older turn", "older turns")
            ));
        }
        (None, None) if !t.unpriced_models.is_empty() => {}
        (None, None) => parts.push("no cost and no prices".into()),
    }
    if spent(t).is_some() {
        if let Some(missing) = cost_missing(t) {
            parts.push(missing);
        }
    } else if !t.unpriced_models.is_empty() {
        parts.push(format!("not counted: {}", t.unpriced_models.join(", ")));
    }
    parts.join(" · ")
}

/// Local date and 24-hour time, e.g. `21 Dec, 18:40`.
pub(super) fn as_of_date(ms: i64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let tm = detached_core::os::local(ms.div_euclid(1_000));
    let month = MONTHS[tm.tm_mon.clamp(0, 11) as usize];
    format!(
        "{} {}, {:02}:{:02}",
        tm.tm_mday, month, tm.tm_hour, tm.tm_min
    )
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
            kit::fmt::count(rest, "period", "periods")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_cost_marks_the_sum_with_plus_and_names_what_is_missing() {
        let mut t = Totals {
            estimated_cost: Some(4.20),
            ..Totals::default()
        };
        assert_eq!(cost(&t), "~$4.20");
        assert_eq!(cost_missing(&t), None);

        t.unpriced_turns = 1;
        t.unpriced_models = vec!["custom-x".into()];
        assert_eq!(cost(&t), "~$4.20 +");
        assert_eq!(cost_missing(&t).as_deref(), Some("not counted: custom-x"));
        assert!(cost_source(&t).contains("not counted: custom-x"));

        t.unknown_cost_turns = 2;
        assert_eq!(cost(&t), "~$4.20 +");
        assert_eq!(
            cost_missing(&t).as_deref(),
            Some("2 turns cost unknown · not counted: custom-x")
        );
    }
}

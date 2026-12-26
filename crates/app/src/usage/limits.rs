//! What is left of an agent's limits, in words.

use detached_core::backend::Limit;
use detached_core::limits::covers;
use kit::fmt::capitalize;

use crate::util::span;

/// The part of a limit past which its color asks for attention, in percent.
const LOW: f64 = 90.;
/// Seconds after which what was read is called old.
const OLD: i64 = 30 * 60;

pub(crate) struct Left {
    /// In percent, of the limit that is reached first.
    pub part: f64,
    pub low: bool,
    pub old: bool,
    /// That limit in a line, and all of them.
    pub line: String,
    pub all: Vec<String>,
}

/// What `agent` has left for `models`; none when nothing that still holds is known.
pub(crate) fn left(
    agent: &str,
    limits: &[Limit],
    models: &[Option<&str>],
    now: i64,
) -> Option<Left> {
    let limits: Vec<_> = limits.iter().filter(|l| !l.disabled).cloned().collect();
    let first = nearest(&limits, models, now).filter(|l| !ended(l, now))?;
    let line = |l: &Limit| told(agent, l, covers_any(l, models), now);
    Some(Left {
        part: 100. - first.used.clamp(0., 100.),
        low: first.used >= LOW,
        old: age(first, now).is_some(),
        line: line(first),
        all: limits.iter().map(line).collect(),
    })
}

fn ended(limit: &Limit, now: i64) -> bool {
    limit.resets.is_some_and(|at| at as i64 / 1000 <= now)
}

fn age(limit: &Limit, now: i64) -> Option<i64> {
    Some(now - limit.read_at as i64 / 1000).filter(|age| *age > OLD)
}

fn covers_any(limit: &Limit, models: &[Option<&str>]) -> bool {
    models.iter().any(|model| covers(limit, *model))
}

/// The most used one that counts any of `models`; another, or one whose reset has passed, only
/// when there is no better.
fn nearest<'a>(limits: &'a [Limit], models: &[Option<&str>], now: i64) -> Option<&'a Limit> {
    let fits = |l: &Limit| (covers_any(l, models), !ended(l, now));
    limits.iter().max_by(|a, b| {
        let by_use = a.used.total_cmp(&b.used);
        fits(a).cmp(&fits(b)).then(by_use)
    })
}

/// A limit's name, with its models' when it is not of those in use.
fn label(limit: &Limit, in_use: bool) -> String {
    let name = match limit.name.as_str() {
        "5h" => "5-hour",
        name => name,
    };
    if in_use || !matches!(name, "5-hour" | "Week") {
        return name.into();
    }
    let of: Vec<_> = limit.of.iter().map(|f| capitalize(f)).collect();
    format!("{} {name}", of.join(" and "))
}

/// All that is known of a limit, in a line.
fn told(agent: &str, limit: &Limit, in_use: bool, now: i64) -> String {
    let name = label(limit, in_use);
    let (ended, used) = (ended(limit, now), limit.used.clamp(0., 100.));
    let stale = if ended { ", stale ·" } else { "," };
    let left = 100. - used;
    let mut line = format!("{agent} · {name}{stale} {left:.0}% left · {used:.0}% used");
    match limit.resets {
        Some(_) if ended => line += " · Reset time passed",
        Some(at) => line += &format!(" · Resets in {}", span(at as i64 / 1000 - now)),
        None => {}
    }
    if let Some(age) = age(limit, now) {
        line += &format!(" · Data from {} ago", span(age));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limit(name: &str, used: f64, resets: Option<u64>) -> Limit {
        Limit {
            name: name.into(),
            used,
            resets,
            read_at: 1_000_000,
            of: vec![],
            disabled: false,
        }
    }

    #[test]
    fn what_was_read_is_old_after_half_an_hour() {
        let week = limit("Week", 42., None);
        for (minutes, old) in [(29, None), (30, None), (31, Some(31 * 60))] {
            assert_eq!(age(&week, 1000 + minutes * 60), old);
        }
    }

    #[test]
    fn the_limit_that_ends_first_is_shown_and_a_passed_one_only_alone() {
        assert!(nearest(&[], &[None], 0).is_none());
        let (day, week) = (limit("5h", 41., None), limit("Week", 83., Some(50_000)));
        let both = [day, week];
        assert_eq!(nearest(&both, &[None], 10).unwrap().name, "Week");
        assert_eq!(nearest(&both, &[None], 60).unwrap().name, "5h");
        assert_eq!(nearest(&both[1..], &[None], 60).unwrap().name, "Week");
    }

    #[test]
    fn nearest_follows_the_models_in_use_and_tip_names_other_groups() {
        let mut gemini = limit("Week", 69., Some(4_600_000));
        gemini.of = vec!["gemini".into()];
        let mut claude = limit("Claude and GPT models", 100., Some(4_600_000));
        claude.of = vec!["claude".into(), "gpt".into()];
        let both = [gemini, claude];
        assert_eq!(nearest(&both, &[None], 1000).unwrap().name, "Week");
        assert_eq!(
            nearest(&both, &[Some("gemini-4-neon")], 1000).unwrap().name,
            "Week"
        );
        assert_eq!(
            nearest(&both, &[Some("claude-opus-5-6")], 1000)
                .unwrap()
                .name,
            "Claude and GPT models"
        );
        assert_eq!(
            nearest(
                &both,
                &[Some("gemini-4-neon"), Some("claude-opus-5-6")],
                1000
            )
            .unwrap()
            .name,
            "Claude and GPT models"
        );
        assert!(
            told("Antigravity", &both[0], false, 1000).starts_with("Antigravity · Gemini Week,")
        );
        assert!(
            told("Antigravity", &both[1], false, 1000)
                .starts_with("Antigravity · Claude and GPT models,")
        );
    }

    #[test]
    fn a_limit_is_told_in_a_line() {
        let week = limit("Week", 90., Some(4_600_000));
        assert_eq!(
            told("Claude", &week, true, 1000),
            "Claude · Week, 10% left · 90% used · Resets in 1 h 0 min"
        );
        assert_eq!(
            told("Codex", &week, true, 1000 + 14 * 86_400),
            "Codex · Week, stale · 10% left · 90% used · Reset time passed · Data from 14 d 0 h ago"
        );
    }
}

//! At the foot of the menu, the limits of the agents that are near their end.

use detached_core::adapters::{Provider, QUOTA_PROVIDERS};
use detached_core::backend::Limit;
use gpui_kit::{App, IntoElement, Pixels, SharedString, Window};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::On;
use kit::patterns::{ListRow, list_row, meter};
use kit::tokens::{HAIR, space, text, window as width};

use super::Shell;
use crate::actions;
use crate::util::{now, span};

/// The part of a limit past which the menu shows it, in percent.
const SHOWN: f64 = 70.;
const LOW: f64 = 90.;
/// Seconds after which what was read is called old.
const OLD: i64 = 30 * 60;

fn ended(limit: &Limit, now: i64) -> bool {
    limit.resets.is_some_and(|at| at as i64 / 1000 <= now)
}

fn age(limit: &Limit, now: i64) -> Option<i64> {
    Some(now - limit.read_at as i64 / 1000).filter(|age| *age > OLD)
}

/// The most used one; one whose reset has passed only when there is no other.
fn nearest(limits: &[Limit], now: i64) -> Option<&Limit> {
    let most = |live: bool| {
        let shown = limits.iter().filter(|l| !live || !ended(l, now));
        shown.max_by(|a, b| a.used.total_cmp(&b.used))
    };
    most(true).or_else(|| most(false))
}

/// All that is known of a limit, in a line.
fn told(agent: &str, limit: &Limit, now: i64) -> String {
    let name = match limit.name.as_str() {
        "5h" => "5-hour",
        name => name,
    };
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

fn text_width(words: &str, size: Pixels, window: &Window, cx: &App) -> Pixels {
    let words = SharedString::from(words.to_owned());
    let mut run = window.text_style().to_run(words.len());
    run.font = gpui_kit::font(kit::theme(cx).font.clone());
    window
        .text_system()
        .shape_line(words, size, &[run], None)
        .width()
}

fn row(
    provider: &Provider,
    limits: &[Limit],
    now: i64,
    window: &Window,
    cx: &App,
) -> Option<ListRow> {
    let limit = nearest(limits, now)?;
    let (id, name) = (provider.id, provider.short_name);
    let left = 100. - limit.used.clamp(0., 100.);
    let word = format!("{left:.0}% left");
    let tone = match limit.used >= LOW {
        _ if age(limit, now).is_some() => Tone::Faint,
        true => Tone::Waits,
        false => Tone::Dim,
    };
    let lines: Vec<_> = limits.iter().map(|l| told(name, l, now)).collect();
    let inner = width::rail() - space::SM * 4.;
    let name_w = text_width(name, text::small(), window, cx);
    let word_w = text_width(&word, text::tiny(), window, cx);
    let available = inner - name_w - word_w - space::ROW - space::SM - HAIR * 2.;
    let bar = meter(
        SharedString::from(format!("rail.meter.{id}")),
        word.clone(),
        left as f32 / 100.,
    )
    .tone(tone)
    .fit(available);
    Some(
        list_row(SharedString::from(format!("rail.limit.{id}")), name)
            .on(On::Ground)
            .says(format!("{name} {word}"))
            .tip(lines.join("\n"))
            .trailing(bar)
            .on_click(|_, window, cx| actions::dispatch(window, cx, "panel.usage")),
    )
}

impl Shell {
    pub(super) fn limits(&self, window: &Window, cx: &App) -> Vec<impl IntoElement + use<>> {
        let Some(all) = self.quota.read(cx).value.as_ref() else {
            return vec![];
        };
        let (scope, now) = (Workspace::get(cx).scope().id().clone(), now());
        QUOTA_PROVIDERS
            .into_iter()
            .filter(|p| kernel::session::limits::supported(p, &scope, cx))
            .filter_map(|provider| {
                let limits = all.current(provider.id);
                let near = |l: &Limit| l.used >= SHOWN && !ended(l, now);
                (limits.iter().any(near)).then(|| row(provider, limits, now, window, cx))?
            })
            .collect()
    }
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
        assert!(nearest(&[], 0).is_none());
        let (day, week) = (limit("5h", 41., None), limit("Week", 83., Some(50_000)));
        let both = [day, week];
        assert_eq!(nearest(&both, 10).unwrap().name, "Week");
        assert_eq!(nearest(&both, 60).unwrap().name, "5h");
        assert_eq!(nearest(&both[1..], 60).unwrap().name, "Week");
    }

    #[test]
    fn a_limit_is_told_in_a_line() {
        let week = limit("Week", 90., Some(4_600_000));
        assert_eq!(
            told("Claude", &week, 1000),
            "Claude · Week, 10% left · 90% used · Resets in 1 h 0 min"
        );
        assert_eq!(
            told("Codex", &week, 1000 + 14 * 86_400),
            "Codex · Week, stale · 10% left · 90% used · Reset time passed · Data from 14 d 0 h ago"
        );
    }
}

//! The sums, the days and the shares of the limits.

use detached_core::adapters::PROVIDERS;
use detached_core::usage::{DayRow, Report, Totals, provider_label};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, relative,
};
use kit::basis::{column, row, small, tiny, title};
use kit::controls::tip;
use kit::fmt::{count, tokens, took_ms};
use kit::theme::Tone;
use kit::tokens::{DOT, HAIR, bars, radius, space, width};

use super::format::{cost, cost_missing, cost_source, share, share_tip, tokens_split};
use super::view::MachineNote;
use crate::util::{at, now};

/// How wide a day may be, in letters.
const BAR_MOST: usize = 6;

fn ink(provider: &str, cx: &App) -> Hsla {
    let n = PROVIDERS
        .iter()
        .position(|p| p.id == provider)
        .unwrap_or(PROVIDERS.len());
    kit::colors(cx).data(n)
}

pub(super) fn sums(t: &Totals, notes: &[MachineNote], cx: &App) -> AnyElement {
    let sum = |id: &'static str, name: &'static str, value: String, more: String| {
        column()
            .id(id)
            .test_support()
            .aria_label(format!("{name}: {value}"))
            .aria_description(more.clone())
            .tooltip(tip(more.clone()))
            .flex_1()
            .min_w_0()
            .gap(space::XS)
            .child(tiny(name).dim())
            .child(title(value))
            .child(tiny(more).faint().wraps())
    };
    let cards = row()
        .id("usage.header")
        .items_start()
        .gap(space::LG)
        .child(sum(
            "usage.total.tokens",
            "Tokens",
            tokens(t.total_tokens()),
            tokens_split(t),
        ))
        .child(sum("usage.total.cost", "Cost", cost(t), cost_source(t)))
        .child(sum(
            "usage.total.turns",
            "Turns",
            t.turns.to_string(),
            "of all agents".into(),
        ))
        .child(sum(
            "usage.total.time",
            "Agent time",
            took_ms(t.duration_ms),
            "while a turn ran".into(),
        ));
    column()
        .gap(space::SM)
        .pb(space::LG)
        .border_b(HAIR)
        .border_color(line(cx))
        .child(cards)
        .children(machines(notes))
        .into_any_element()
}

/// The machines whose numbers are old or not there.
pub(super) fn machines(notes: &[MachineNote]) -> Option<impl IntoElement + use<>> {
    let words = |note: &MachineNote| match note {
        MachineNote::Counting {
            name,
            saved_at_ms: Some(saved_at_ms),
        } => format!("{name}: counting (as of {})", at(saved_at_ms / 1000, now())),
        MachineNote::Counting {
            name,
            saved_at_ms: None,
        } => format!("{name}: counting"),
        MachineNote::AsOf { name, saved_at_ms } => {
            format!("{name}: as of {}", at(saved_at_ms / 1000, now()))
        }
        MachineNote::Missing { name, why: None } => format!("{name} could not be reached"),
        MachineNote::Missing {
            name,
            why: Some(why),
        } => format!("{name}: {why}"),
    };
    let line = notes.iter().map(words).collect::<Vec<_>>().join(" · ");
    (!line.is_empty()).then(|| {
        div()
            .id("usage.machines.note")
            .test_support()
            .aria_label(line.clone())
            .tooltip(tip(line.clone()))
            .min_w_0()
            .child(tiny(line).tone(Tone::Waits))
    })
}

fn line(cx: &App) -> Hsla {
    Tone::Ink.color(cx).opacity(0.1)
}

/// None when no day has a turn.
pub(super) fn days(report: &Report, cx: &App) -> Option<AnyElement> {
    let (first, last) = (report.by_day.first()?, report.by_day.last()?);
    let most = report.by_day.iter().map(|d| d.totals.total_tokens()).max();
    let agents = report.by_provider.iter().map(|agent| {
        row()
            .gap(space::XS)
            .child(div().size(DOT).rounded_full().bg(ink(&agent.key, cx)))
            .child(tiny(agent.label.clone()).dim())
    });
    let head = row()
        .justify_between()
        .child(small("Tokens by day").strong())
        .child(
            row()
                .id("usage.chart.legend")
                .test_support()
                .gap(space::MD)
                .children(agents),
        );
    let span = match first.day == last.day {
        true => first.day.clone(),
        false => format!("{} to {}", first.day, last.day),
    };
    let days = report.each_day();
    let bars = days.iter().enumerate();
    let bars = bars.map(|(n, day)| bar(n, day, report, most.unwrap_or(1).max(1), cx));
    let chart = column()
        .id("usage.chart")
        .test_support()
        .child(head)
        .child(
            row()
                .id("usage.chart.bars")
                .test_support()
                .w_full()
                .h(bars::HIGH)
                .items_end()
                .gap(space::XS / 2.)
                .overflow_x_scroll()
                .border_b(HAIR)
                .border_color(line(cx))
                .children(bars),
        )
        .child(tiny(span).faint());
    Some(chart.into_any_element())
}

fn bar(n: usize, day: &DayRow, report: &Report, most: u64, cx: &App) -> AnyElement {
    let total = day.totals.total_tokens();
    let part = |n: u64, of: u64| relative((n as f32 / of.max(1) as f32).clamp(0.02, 1.));
    let mut words = if day.totals.turns > 0 {
        format!(
            "{}: {} tokens · {} · {}",
            day.day,
            tokens(total),
            cost(&day.totals),
            count(day.totals.turns as usize, "turn", "turns"),
        )
    } else {
        format!("{}: 0 tokens", day.day)
    };
    if let Some(missing) = cost_missing(&day.totals) {
        words += &format!("\n{missing}");
    }
    let mut parts = vec![];
    for agent in &report.by_provider {
        if let Some(agent_totals) = day.by_provider.get(&agent.key) {
            let spent = agent_totals.total_tokens();
            if spent > 0 {
                words += &format!(
                    "\n{}: {} · {}",
                    provider_label(&agent.key),
                    tokens(spent),
                    cost(agent_totals)
                );
                parts.push(div().w_full().h(part(spent, total)).bg(ink(&agent.key, cx)));
            }
        }
    }
    div()
        .id(("usage.day", n))
        .test_support()
        .aria_label(format!("{} {}", day.day, tokens(total)))
        .aria_description(words.clone())
        .tooltip(tip(words))
        .flex_1()
        .min_w(bars::LEAST)
        .max_w(width::letters(BAR_MOST))
        .h_full()
        .flex()
        .flex_col()
        .justify_end()
        .when(total > 0, |d| {
            d.child(
                div()
                    .w_full()
                    .h(part(total, most))
                    .rounded_t(radius::JOINT)
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .children(parts),
            )
        })
        .into_any_element()
}

/// None when no agent said what its turns took of a limit.
pub(super) fn limits(report: &Report, _: &App) -> Option<AnyElement> {
    let shares: Vec<_> = report
        .by_provider
        .iter()
        .flat_map(|agent| (agent.totals.limit_share.iter()).map(move |(w, s)| (&agent.label, w, s)))
        .enumerate()
        .map(|(n, (agent, window, s))| {
            let words: SharedString = format!("{agent} · {window}: {}", share(s)).into();
            row()
                .id(("usage.limit", n))
                .test_support()
                .aria_label(words.clone())
                .tooltip(tip(share_tip(s)))
                .child(small(words).dim())
        })
        .collect();
    (!shares.is_empty()).then(|| {
        column()
            .id("usage.limits")
            .test_support()
            .gap(space::XS)
            .child(small("Part of the limits").strong())
            .children(shares)
            .into_any_element()
    })
}

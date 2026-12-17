use detached_core::adapters::Provider;
use detached_core::backend::Limit;
use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    App, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, relative,
};

use super::theme::{mono, quota, rail};
use super::util::{now, span};
use super::{pressable, radius, space, text, theme};

#[derive(Clone, Copy)]
pub enum QuotaLayout {
    Inline,
    Menu { shown_inline: bool },
}

fn window_name(limit: &Limit) -> &str {
    if limit.name == "5h" {
        "5-hour"
    } else {
        &limit.name
    }
}

fn window_meta(limit: &Limit, now: i64) -> (f64, bool, Option<String>, Option<String>) {
    let (used, low, age) = measurement(limit, now);
    let resets = limit.resets.map(|r| {
        let seconds = r as i64 / 1000 - now;
        if seconds <= 0 {
            "Reset time passed".into()
        } else {
            format!("Resets in {}", span(seconds))
        }
    });
    let stale = age.map(|age| format!("Data from {} ago", span(age)));
    (used, low, resets, stale)
}

fn tip_line(label: &str, used: f64, resets: Option<&str>, stale: Option<&str>) -> String {
    let left = 100. - used;
    let mut tip = format!("{label}, {left:.0}% left · {used:.0}% used");
    if let Some(reset) = resets {
        tip += &format!(" · {reset}");
    }
    if let Some(stale) = stale {
        tip += &format!(" · {stale}");
    }
    tip
}

fn tightest<'a>(windows: &[(&'a Provider, &'a Limit)]) -> Option<(&'a Provider, &'a Limit)> {
    windows.iter().copied().reduce(|best, next| {
        if next.1.used.clamp(0., 100.) > best.1.used.clamp(0., 100.) {
            next
        } else {
            best
        }
    })
}

pub fn quota_summary(
    windows: &[(&Provider, &Limit)],
    cx: &App,
) -> Option<ObservedElement<Stateful<Div>>> {
    let (provider, limit) = tightest(windows)?;
    let t = theme(cx);
    let now = now();
    let (used, low, _) = measurement(limit, now);
    let left = 100. - used;
    let name = window_name(limit);
    let multi_provider = windows.iter().any(|(p, _)| p.id != provider.id);
    let shown = if multi_provider {
        format!("{} · {name}", provider.name)
    } else {
        name.to_owned()
    };
    let tip = windows
        .iter()
        .map(|(p, l)| {
            let (u, _, resets, stale) = window_meta(l, now);
            tip_line(
                &format!("{} · {}", p.name, window_name(l)),
                u,
                resets.as_deref(),
                stale.as_deref(),
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let id = format!("rail.limit.{}.{}", provider.id, limit.name);
    let aria_label = format!("{} · {name} {left:.0}% left", provider.name);
    let fill = div()
        .id("rail.meter.fill")
        .test_support()
        .h_full()
        .w(relative(left as f32 / 100.))
        .rounded(radius::PILL)
        .bg(if low { t.wait_dot } else { t.fg.opacity(0.72) });
    Some(
        pressable(SharedString::from(id))
            .test_support()
            .aria_label(SharedString::from(aria_label))
            .aria_description(SharedString::from(tip.clone()))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .h(rail::meta_row())
            .gap(space::SM)
            .px(space::SM)
            .rounded(radius::ITEM)
            .text_size(text::label())
            .text_color(t.muted)
            .child(div().flex_1().min_w_0().truncate().child(shown))
            .child(
                div()
                    .flex_none()
                    .w(quota::WIDTH)
                    .h(quota::HEIGHT)
                    .rounded(radius::PILL)
                    .bg(t.line)
                    .overflow_hidden()
                    .child(fill),
            )
            .child(
                div()
                    .flex_none()
                    .font_family(mono(cx))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if low { t.wait } else { t.fg })
                    .child(format!("{left:.0}% left")),
            ),
    )
}

pub fn quota_meter(limit: &Limit, layout: QuotaLayout, cx: &App) -> impl IntoElement + use<> {
    let t = theme(cx);
    let (used, low, resets, stale) = window_meta(limit, now());
    let left = 100. - used;
    let name = window_name(limit);
    let id = match layout {
        QuotaLayout::Menu { shown_inline: true } => format!("chat.more.limit.{}", limit.name),
        _ => format!("chat.limit.{}", limit.name),
    };
    let tip = tip_line(name, used, resets.as_deref(), stale.as_deref());
    let age_id = SharedString::from(format!("{id}.age"));
    let data_age = |cx: &App| {
        stale.clone().map(|label| {
            super::page::labeled(age_id.clone(), label)
                .min_w_0()
                .truncate()
                .text_size(text::label())
                .text_color(theme(cx).muted)
        })
    };
    let aria_label = format!("{} {left:.0}% left", limit.name);
    let number = div()
        .flex_none()
        .text_color(if low { t.wait } else { t.fg })
        .child(format!("{left:.0}% left"));
    let track = div()
        .flex_none()
        .h(quota::HEIGHT)
        .rounded(radius::PILL)
        .bg(t.line)
        .overflow_hidden()
        .child(
            div()
                .id("chat.meter.fill")
                .test_support()
                .h_full()
                .w(relative(left as f32 / 100.))
                .rounded(radius::PILL)
                .bg(if low { t.wait_dot } else { t.fg.opacity(0.72) }),
        );
    let row = div()
        .id(SharedString::from(id))
        .test_support()
        .aria_label(SharedString::from(aria_label))
        .aria_description(SharedString::from(tip.clone()))
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .flex()
        .flex_none()
        .text_color(t.muted);
    match layout {
        QuotaLayout::Inline => {
            row.items_center()
                .gap(space::XS)
                .text_size(text::small())
                .whitespace_nowrap()
                .child(
                    div()
                        .min_w_0()
                        .max_w(quota::inline_name_max())
                        .truncate()
                        .child(limit.name.clone()),
                )
                .child(
                    super::metric(format!("{left:.0}% left"), quota::inline_metric(), cx)
                        .text_color(if stale.is_some() {
                            t.muted
                        } else if low {
                            t.wait
                        } else {
                            t.fg
                        }),
                )
        }
        QuotaLayout::Menu { shown_inline } => {
            let meta = (resets.is_some() || stale.is_some()).then(|| {
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(space::MD)
                    .min_w_0()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .children(resets.map(|text| div().min_w_0().truncate().child(text)))
                    .children(data_age(cx))
            });
            row.flex_col()
                .min_w_0()
                .w_full()
                .gap(space::XXS)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(space::MD)
                        .min_w_0()
                        .child(div().min_w_0().truncate().child(name.to_owned()))
                        .when(!shown_inline, |row| {
                            row.child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(space::SM)
                                    .child(number.font_family(mono(cx)))
                                    .child(track.w(quota::WIDTH)),
                            )
                        }),
                )
                .children(meta)
        }
    }
}

fn measurement(limit: &Limit, now: i64) -> (f64, bool, Option<i64>) {
    let used = limit.used.clamp(0., 100.);
    let age = now - limit.read_at as i64 / 1000;
    (used, used >= 90., (age > 30 * 60).then_some(age))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amber_and_stale_use_separate_thresholds() {
        let mut limit = Limit {
            name: "Week".into(),
            used: 89.99,
            resets: None,
            read_at: 1_000_000,
        };
        assert_eq!(measurement(&limit, 2800), (89.99, false, None));
        limit.used = 90.;
        assert_eq!(measurement(&limit, 2801), (90., true, Some(1801)));
        for (used, low) in [(42., false), (90., true)] {
            limit.used = used;
            for (minutes, age) in [(29, None), (30, None), (31, Some(31 * 60))] {
                assert_eq!(measurement(&limit, 1000 + minutes * 60), (used, low, age));
            }
        }
    }

    #[test]
    fn tightest_picks_lowest_remaining_and_keeps_first_on_tie() {
        use detached_core::adapters::{ANTIGRAVITY, CLAUDE};
        let a = Limit {
            name: "5h".into(),
            used: 31.,
            resets: None,
            read_at: 1_000_000,
        };
        let b = Limit {
            name: "Week".into(),
            used: 47.,
            resets: None,
            read_at: 1_000_000,
        };
        let c = Limit {
            name: "Week".into(),
            used: 47.,
            resets: None,
            read_at: 1_000_000,
        };
        assert!(tightest(&[]).is_none());
        let (p, l) = tightest(&[(&ANTIGRAVITY, &a), (&ANTIGRAVITY, &b), (&CLAUDE, &c)]).unwrap();
        assert_eq!((p.id, l.name.as_str()), (ANTIGRAVITY.id, "Week"));
        let over = Limit {
            name: "5h".into(),
            used: 120.,
            resets: None,
            read_at: 1_000_000,
        };
        let (p, l) = tightest(&[(&ANTIGRAVITY, &b), (&CLAUDE, &over)]).unwrap();
        assert_eq!((p.id, l.name.as_str()), (CLAUDE.id, "5h"));
        assert_eq!(
            tip_line("Claude Agent · Week", 90., Some("Resets in 1h"), None),
            "Claude Agent · Week, 10% left · 90% used · Resets in 1h"
        );
    }
}

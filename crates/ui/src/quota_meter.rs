use gpui_kit::base::{ObservedElement, TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    App, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, relative,
};

use super::theme::{mono, quota, rail};
use super::util::{now, span};
use super::{pressable, radius, space, text, theme};

#[derive(Clone, Copy, Debug)]
pub struct QuotaWindow<'a> {
    pub name: &'a str,
    pub used: f64,
    pub resets: Option<u64>,
    pub read_at: u64,
}

#[derive(Clone, Copy)]
pub enum QuotaLayout {
    Inline,
    Menu { shown_inline: bool },
}

fn window_name<'a>(limit: QuotaWindow<'a>) -> &'a str {
    if limit.name == "5h" {
        "5-hour"
    } else {
        limit.name
    }
}

fn window_meta(
    limit: QuotaWindow<'_>,
    now: i64,
) -> (f64, bool, bool, Option<String>, Option<String>) {
    let (used, low, age) = measurement(limit, now);
    let mut expired = false;
    let resets = limit.resets.map(|r| {
        let seconds = r as i64 / 1000 - now;
        if seconds <= 0 {
            expired = true;
            "Reset time passed".into()
        } else {
            format!("Resets in {}", span(seconds))
        }
    });
    let old = age.map(|age| format!("Data from {} ago", span(age)));
    (used, low, expired, resets, old)
}

fn tip_line(
    label: &str,
    used: f64,
    expired: bool,
    resets: Option<&str>,
    old: Option<&str>,
) -> String {
    let left = 100. - used;
    let mut tip = if expired {
        format!("{label}, stale · {left:.0}% left · {used:.0}% used")
    } else {
        format!("{label}, {left:.0}% left · {used:.0}% used")
    };
    if let Some(reset) = resets {
        tip += &format!(" · {reset}");
    }
    if let Some(old) = old {
        tip += &format!(" · {old}");
    }
    tip
}

/// The window that ends first by use; one whose reset has passed only when there is no other.
fn pick_window<'a>(windows: &[QuotaWindow<'a>], now: i64) -> Option<QuotaWindow<'a>> {
    let live = |w: &QuotaWindow| w.resets.is_none_or(|at| at as i64 / 1000 > now);
    let most_used = |live_only: bool| {
        let shown = windows.iter().copied().filter(|w| !live_only || live(w));
        shown.max_by(|a, b| a.used.total_cmp(&b.used))
    };
    most_used(true).or_else(|| most_used(false))
}

pub fn quota_summary(
    id: &str,
    name: &str,
    windows: &[QuotaWindow<'_>],
    cx: &App,
) -> Option<ObservedElement<Stateful<Div>>> {
    let now = now();
    let limit = pick_window(windows, now)?;
    let t = theme(cx);
    let (used, low, expired, _, old) = window_meta(limit, now);
    let left = 100. - used;
    let lines: Vec<SharedString> = windows
        .iter()
        .copied()
        .map(|l| {
            let (u, _, exp, resets, old) = window_meta(l, now);
            SharedString::from(tip_line(
                &format!("{name} · {}", window_name(l)),
                u,
                exp,
                resets.as_deref(),
                old.as_deref(),
            ))
        })
        .collect();
    let tip = SharedString::from(
        lines
            .iter()
            .map(SharedString::as_ref)
            .collect::<Vec<_>>()
            .join("\n"),
    );
    let row_id = format!("rail.limit.{id}");
    let value = if expired {
        "stale".to_owned()
    } else {
        format!("{left:.0}% left")
    };
    let aria_label = format!("{name} {value}");
    let track = (!expired).then(|| {
        let fill = div()
            .id(SharedString::from(format!("rail.meter.fill.{id}")))
            .test_support()
            .h_full()
            .w(relative(left as f32 / 100.))
            .rounded(radius::PILL)
            .bg(if old.is_some() {
                t.muted.opacity(0.5)
            } else if low {
                t.wait_dot
            } else {
                t.fg.opacity(0.72)
            });
        div()
            .flex_none()
            .w(quota::WIDTH)
            .h(quota::HEIGHT)
            .rounded(radius::PILL)
            .bg(t.line)
            .overflow_hidden()
            .child(fill)
    });
    Some(
        pressable(SharedString::from(row_id))
            .test_support()
            .aria_label(SharedString::from(aria_label))
            .aria_description(tip)
            .tooltip(move |window, cx| {
                let lines = lines.clone();
                Tooltip::element(move |_, _| {
                    div().flex().flex_col().gap(space::XXS).children(
                        lines
                            .iter()
                            .map(|line| div().child(line.clone().test_text(line.clone()))),
                    )
                })
                .build(window, cx)
            })
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .h(rail::meta_row())
            .gap(space::SM)
            .px(space::SM)
            .rounded(radius::ITEM)
            .text_size(text::label())
            .text_color(t.muted)
            .when(expired, |r| r.opacity(0.6))
            .child(div().flex_1().min_w_0().truncate().child(name.to_owned()))
            .children(track)
            .child(
                div()
                    .flex_none()
                    .font_family(mono(cx))
                    .font_weight(if expired {
                        FontWeight::NORMAL
                    } else {
                        FontWeight::SEMIBOLD
                    })
                    .text_color(if expired || old.is_some() {
                        t.muted
                    } else if low {
                        t.wait
                    } else {
                        t.fg
                    })
                    .child(value),
            ),
    )
}

pub fn quota_meter(
    limit: QuotaWindow<'_>,
    layout: QuotaLayout,
    cx: &App,
) -> impl IntoElement + use<> {
    let t = theme(cx);
    let (used, low, expired, resets, stale) = window_meta(limit, now());
    let left = 100. - used;
    let name = window_name(limit);
    let id = match layout {
        QuotaLayout::Menu { shown_inline: true } => format!("chat.more.limit.{}", limit.name),
        _ => format!("chat.limit.{}", limit.name),
    };
    let tip = tip_line(name, used, expired, resets.as_deref(), stale.as_deref());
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
                        .child(limit.name.to_owned()),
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

fn measurement(limit: QuotaWindow<'_>, now: i64) -> (f64, bool, Option<i64>) {
    let used = limit.used.clamp(0., 100.);
    let age = now - limit.read_at as i64 / 1000;
    (used, used >= 90., (age > 30 * 60).then_some(age))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amber_and_stale_use_separate_thresholds() {
        let mut limit = QuotaWindow {
            name: "Week",
            used: 89.99,
            resets: None,
            read_at: 1_000_000,
        };
        assert_eq!(measurement(limit, 2800), (89.99, false, None));
        limit.used = 90.;
        assert_eq!(measurement(limit, 2801), (90., true, Some(1801)));
        for (used, low) in [(42., false), (90., true)] {
            limit.used = used;
            for (minutes, age) in [(29, None), (30, None), (31, Some(31 * 60))] {
                assert_eq!(measurement(limit, 1000 + minutes * 60), (used, low, age));
            }
        }
    }

    #[test]
    fn the_window_that_ends_first_is_shown_and_a_passed_one_only_alone() {
        let win = |name, used, resets| QuotaWindow {
            name,
            used,
            resets,
            read_at: 1_000_000,
        };
        assert!(pick_window(&[], 0).is_none());
        let (day, week) = (win("5h", 41., None), win("Week", 83., Some(50_000)));
        assert_eq!(pick_window(&[day, week], 10).unwrap().name, "Week");
        assert_eq!(pick_window(&[day, week], 60).unwrap().name, "5h");
        assert_eq!(pick_window(&[week], 60).unwrap().name, "Week");

        assert_eq!(
            tip_line("Claude · Week", 90., false, Some("Resets in 1h"), None),
            "Claude · Week, 10% left · 90% used · Resets in 1h"
        );
        assert_eq!(
            tip_line(
                "Codex · Week",
                88.,
                true,
                Some("Reset time passed"),
                Some("Data from 14 d 0 h ago")
            ),
            "Codex · Week, stale · 12% left · 88% used · Reset time passed · Data from 14 d 0 h ago"
        );
    }
}

use detached_core::adapters::Provider;
use detached_core::backend::Limit;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    App, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, relative,
};

use super::theme::{mono, quota};
use super::util::{now, span};
use super::{radius, space, text, theme};

#[derive(Clone, Copy)]
pub enum QuotaLayout<'a> {
    Rail(&'a Provider),
    Inline,
    Menu { shown_inline: bool },
}

pub fn quota_meter(limit: &Limit, layout: QuotaLayout<'_>, cx: &App) -> impl IntoElement + use<> {
    let t = theme(cx);
    let now = now();
    let (used, low, age) = measurement(limit, now);
    let left = 100. - used;
    let name = if limit.name == "5h" {
        "5-hour"
    } else {
        &limit.name
    };
    let (id, label) = match layout {
        QuotaLayout::Rail(provider) => (
            format!("rail.limit.{}.{}", provider.id, limit.name),
            format!("{} · {name}", provider.name),
        ),
        QuotaLayout::Menu { shown_inline: true } => {
            (format!("chat.more.limit.{}", limit.name), name.into())
        }
        _ => (format!("chat.limit.{}", limit.name), name.into()),
    };
    let resets = limit.resets.map(|r| {
        let seconds = r as i64 / 1000 - now;
        if seconds <= 0 {
            "Reset time passed".into()
        } else {
            format!("Resets in {}", span(seconds))
        }
    });
    let mut tip = format!("{label}, {left:.0}% left · {used:.0}% used");
    if let Some(reset) = &resets {
        tip += &format!(" · {reset}");
    }
    let stale = age.map(|age| format!("Data from {} ago", span(age)));
    if let Some(stale) = &stale {
        tip += &format!(" · {stale}");
    }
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
    let aria_label = match layout {
        QuotaLayout::Rail(_) => format!("{label} {left:.0}% left"),
        _ => format!("{} {left:.0}% left", limit.name),
    };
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
                .id(if matches!(layout, QuotaLayout::Rail(_)) {
                    "rail.meter.fill"
                } else {
                    "chat.meter.fill"
                })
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
        QuotaLayout::Rail(_) => row
            .flex_col()
            .min_w_0()
            .overflow_hidden()
            .gap(space::XXS)
            .px(space::SM)
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap(space::XS)
                    .text_size(text::label())
                    .child(div().min_w_0().truncate().child(label))
                    .child(
                        number
                            .font_family(mono(cx))
                            .font_weight(FontWeight::SEMIBOLD),
                    ),
            )
            .child(track.w_full())
            .children(data_age(cx)),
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
                        .child(div().min_w_0().truncate().child(label))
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
}

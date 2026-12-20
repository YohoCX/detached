use detached_core::backend::Limit;
use gpui_kit::base::{ObservedElement, TestSupportExt, TestTextExt};
use gpui_kit::{
    Anchor, AnyElement, App, Div, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, relative,
};
use kernel::session::Session;
use ui::fmt::tokens;
use ui::theme::chat as size;
use ui::{self, DrawnMenu, Icon, space, text, theme};

use super::BarFit;

pub(super) struct PickerSpec {
    pub(super) id: &'static str,
    pub(super) title: &'static str,
    pub(super) value: String,
    pub(super) tip: Option<String>,
    pub(super) menu: Option<DrawnMenu>,
}

pub(super) fn is_low_limit(l: &Limit) -> bool {
    l.used.clamp(0., 100.) >= 90.
}

pub(super) fn ctx_badge(
    used: u64,
    max: u64,
    high_ctx: bool,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    let t = theme(cx);
    let pct = (used * 100 / max) as f32;
    let short = format!("{pct:.0}%");
    let full = SharedString::from(format!("{} / {} ({pct:.0}%)", tokens(used), tokens(max)));
    let tip = SharedString::from(format!("Context: {full}"));
    div()
        .id("chat.ctx")
        .test_support()
        .aria_label(full)
        .aria_description(tip.clone())
        .tooltip(ui::tooltip::for_text(tip))
        .flex()
        .flex_none()
        .items_center()
        .justify_end()
        .min_w(size::ctx_min())
        .h(size::control())
        .font_family(theme::mono(cx))
        .whitespace_nowrap()
        .text_color(if high_ctx { t.warning } else { t.muted })
        .child(short.clone().test_text(short))
}

pub(super) fn usage_meter(s: &Session, cx: &App) -> Option<Div> {
    let (used, max) = s.usage.filter(|(_, max)| *max > 0)?;
    let pct = (used * 100 / max) as f32;
    let label = format!("Context {pct:.0}%");
    let parts_desc: Vec<_> = (s.parts.iter())
        .map(|p| format!("{} {}", p.name, tokens(p.tokens)))
        .collect();
    let row = div()
        .id("chat.usage")
        .test_support()
        .aria_label(label)
        .aria_description(SharedString::from(parts_desc.join(", ")))
        .flex()
        .items_center()
        .justify_between()
        .gap(space::SM)
        .min_w_0()
        .child(div().flex_none().whitespace_nowrap().child("Context"))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(space::SM)
                .child(
                    number(format!("{pct:.0}%"), pct >= 85., cx)
                        .flex_none()
                        .font_family(theme::mono(cx))
                        .whitespace_nowrap(),
                )
                .child(meter(pct, pct >= 85., cx)),
        );
    let counts = div()
        .min_w_0()
        .w_full()
        .truncate()
        .text_size(text::label())
        .font_family(theme::mono(cx))
        .child(format!("{} of {}", tokens(used), tokens(max)));
    let parts = s.parts.iter().enumerate().map(|(i, p)| {
        let count = tokens(p.tokens);
        let tip = SharedString::from(format!("{} {count}", p.name));
        div()
            .id(("chat.usage.part", i))
            .test_support()
            .aria_label(tip.clone())
            .tooltip(ui::tooltip::for_text(tip))
            .flex()
            .items_center()
            .justify_between()
            .gap(space::SM)
            .min_w_0()
            .w_full()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(p.name.clone().test_text(p.name.clone())),
            )
            .child(
                div()
                    .flex_none()
                    .font_family(theme::mono(cx))
                    .whitespace_nowrap()
                    .child(count.clone().test_text(count)),
            )
    });
    Some(
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .w_full()
            .gap(space::XXS)
            .child(row)
            .child(counts)
            .children(parts),
    )
}

pub(super) fn provider_info_row(
    info: String,
    aria: String,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    let t = theme(cx);
    let tip = SharedString::from(info.clone());
    div()
        .id("chat.more.provider")
        .test_support()
        .aria_label(SharedString::from(aria))
        .aria_description(tip.clone())
        .tooltip(ui::tooltip::for_text(tip))
        .min_w_0()
        .w_full()
        .truncate()
        .text_size(text::label())
        .text_color(t.muted)
        .child(info.clone().test_text(info))
}

pub(super) fn bar_meters(
    limits: &[Limit],
    fallback_limit: Option<&str>,
    fit: &BarFit,
    provider_info: Option<ObservedElement<Stateful<Div>>>,
    usage: Option<Div>,
    cx: &App,
) -> (Vec<AnyElement>, bool, Div) {
    let t = theme(cx);
    let in_bar = |l: &Limit| {
        is_low_limit(l)
            && match l.name.as_str() {
                "Week" => fit.show_week,
                "5h" => fit.show_5h,
                name if fit.show_fallback && fallback_limit == Some(name) => true,
                _ => false,
            }
    };
    let windows = limits
        .iter()
        .filter(|l| in_bar(l))
        .map(|l| crate::util::quota_meter(l, ui::QuotaLayout::Inline, cx).into_any_element())
        .collect();
    let hidden_limit_warn = limits.iter().any(|l| !in_bar(l) && is_low_limit(l));
    let more_warn = (fit.high_ctx && !fit.show_ctx) || hidden_limit_warn;
    let menu_limits = limits.iter().filter_map(|l| {
        let shown_inline = in_bar(l);
        (!shown_inline || l.resets.is_some())
            .then(|| crate::util::quota_meter(l, ui::QuotaLayout::Menu { shown_inline }, cx))
    });
    let meters = div()
        .flex()
        .flex_col()
        .min_w_0()
        .w_full()
        .gap(size::GAP)
        .text_size(text::small())
        .text_color(t.muted)
        .children(provider_info)
        .children(usage)
        .children(menu_limits);
    (windows, more_warn, meters)
}

pub(super) fn more_button(more_warn: bool, cx: &App) -> ObservedElement<Stateful<Div>> {
    ui::titled(
        ui::icon_button("chat.more", Icon::More.size(theme::control::ICON), cx)
            .relative()
            .when(more_warn, |b| {
                b.child(
                    div()
                        .id("chat.more.alert")
                        .test_support()
                        .aria_label("Context or quota warning")
                        .absolute()
                        .top(space::XS)
                        .right(space::XS)
                        .child(ui::signal_dot(ui::Signal::Wait, cx)),
                )
            }),
        "More",
    )
    .test_support()
}

/// A picker in the bar: its value only, with its title and details in `aria_label` and hover tooltip.
pub(super) fn picker(spec: PickerSpec, window: &mut Window, cx: &mut App) -> AnyElement {
    let PickerSpec {
        id,
        title,
        value,
        tip,
        menu,
    } = spec;
    let t = theme(cx);
    // Only a model's name is long enough to need cutting.
    let shrink = id == "chat.model";
    let hover: SharedString = match tip {
        Some(detail) => format!("{title}: {value} · {detail}").into(),
        None => format!("{title}: {value}").into(),
    };
    let value_el = div()
        .min_w_0()
        .truncate()
        .text_color(t.fg)
        .child(value.clone().test_text(value.clone()));
    let trigger = ui::icon_button(id, value_el, cx)
        .role(Role::Button)
        .aria_label(title)
        .aria_description(SharedString::from(value))
        .tooltip(ui::tooltip::for_text(hover))
        .h(size::control())
        .px(size::CONTROL_PAD)
        .whitespace_nowrap()
        .when(shrink, |b| {
            b.flex_shrink(1.)
                .min_w_0()
                .overflow_hidden()
                .max_w(size::model_max())
        })
        .children(menu.is_some().then(|| Icon::Down.size(size::CHEVRON)));
    match menu {
        Some(menu) => (menu.button(
            SharedString::from(format!("{id}.menu")),
            trigger.test_support(),
            window,
            cx,
        ))
        .anchor(Anchor::BottomLeft)
        .map(|m| match shrink {
            true => m.flex_shrink(1.).min_w_0(),
            false => m.flex_none(),
        })
        .into_any_element(),
        None => ui::disabled(trigger, true)
            .test_support()
            .into_any_element(),
    }
}

/// A meter's number: `fg`, or `warning` when it runs low.
fn number(n: String, low: bool, cx: &App) -> Div {
    let t = theme(cx);
    div()
        .text_color(if low { t.warning } else { t.fg })
        .child(n)
}

/// A 48px bar `fill` percent full, in `warning` when it runs low: low is a caution, not a failure.
fn meter(fill: f32, low: bool, cx: &App) -> Div {
    let t = theme(cx);
    div()
        .flex_none()
        .w(theme::quota::WIDTH)
        .h(theme::quota::HEIGHT)
        .rounded_full()
        .bg(t.line)
        .overflow_hidden()
        .child(
            div()
                .id("chat.meter.fill")
                .h_full()
                .w(relative(fill.clamp(0., 100.) / 100.))
                .rounded_full()
                .bg(if low { t.warning } else { t.accent }),
        )
}

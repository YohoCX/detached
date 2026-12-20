use detached_core::adapters::Provider;
use detached_core::backend::{Choice, Limit};
use gpui_kit::base::ObservedElement;
use gpui_kit::{App, Div, ElementId, IntoElement, SharedString, Stateful};
use kernel::session::resources::Usage;

pub fn option_chip(
    id: impl Into<ElementId>,
    option: &Choice,
    selected: bool,
    multi: bool,
    key: Option<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    ui::option_chip(
        id,
        option.label.clone(),
        &option.description,
        selected,
        multi,
        key,
        cx,
    )
}

pub fn format_usage(u: &Usage) -> String {
    ui::format_usage(
        u.process.cpu_percent,
        u.process.memory_bytes,
        u.process.partial,
        u.shared,
    )
}

fn quota_window(l: &Limit) -> ui::QuotaWindow<'_> {
    ui::QuotaWindow {
        name: &l.name,
        used: l.used,
        resets: l.resets,
        read_at: l.read_at,
    }
}

pub fn quota_meter(limit: &Limit, layout: ui::QuotaLayout, cx: &App) -> impl IntoElement + use<> {
    ui::quota_meter(quota_window(limit), layout, cx)
}

pub fn quota_summary(
    provider: &Provider,
    limits: &[Limit],
    cx: &App,
) -> Option<ObservedElement<Stateful<Div>>> {
    let name = provider
        .name
        .strip_suffix(" Agent")
        .unwrap_or(provider.name);
    let windows: Vec<_> = limits.iter().map(quota_window).collect();
    ui::quota_summary(provider.id, name, &windows, cx)
}

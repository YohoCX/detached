//! What the agents spent, a tab of History, and the prices in Settings.

mod chart;
mod format;
mod settings;
mod table;
mod view;

pub use format::{cost, cost_source, tokens};
pub use view::{Machine, Picked, UsageView};

use gpui_kit::App;

pub fn register(cx: &mut App) {
    crate::settings::register_page(
        cx,
        "usage",
        "Usage",
        crate::settings::Group::Agents,
        settings::page,
    );
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "usage-report",
            since: "0.9.4",
            welcome: false,
            order: 10,
            title: "Usage report",
            steps: vec![
                crate::tour::Step {
                    target: "usage.period",
                    title: "Usage report",
                    body: "Usage in History has the tokens, turns, time and cost by agent, model, repository, mission and chat. Pick a period or your own dates here.",
                    chord: Some(crate::tour::Chord::Action("panel.usage")),
                    prepare: Some(|w, cx| {
                        crate::tour::prepare_screen("history.page", "panel.usage", w, cx)
                    }),
                },
                crate::tour::Step {
                    target: "usage.export",
                    title: "Save as CSV",
                    body: "Saves the table in sight to a folder of your choice.",
                    chord: None,
                    prepare: Some(|w, cx| {
                        crate::tour::prepare_screen("history.page", "panel.usage", w, cx)
                    }),
                },
                crate::tour::Step {
                    target: "usage.price.add",
                    title: "Per-model pricing",
                    body: "Built-in model prices estimate costs automatically. Override any seen model's USD per million token rates in Settings › Usage.",
                    chord: None,
                    prepare: Some(|w, cx| crate::tour::prepare_settings("usage", w, cx)),
                },
            ],
        },
    );
}

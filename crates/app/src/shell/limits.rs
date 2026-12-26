//! At the foot of the menu, what is left of the agents' limits.

use detached_core::adapters::{Provider, QUOTA_PROVIDERS};
use detached_core::chat_settings::Preset;
use detached_core::sessions::MAIN;
use gpui_kit::{App, IntoElement, SharedString};
use kernel::calls::ScopeId;
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::On;
use kit::patterns::{ListRow, list_row, meter};

use super::Shell;
use crate::pages;
use crate::usage::{self, Left};
use crate::util::now;

/// Models used by open missions on `provider`, else the provider's default model.
fn models_in_use(
    provider: &str,
    scope: &ScopeId,
    preset: &Preset,
    cx: &App,
) -> Vec<Option<String>> {
    let ws = Workspace::get(cx);
    let open = |id: &str| id == MAIN || ws.sessions().iter().any(|s| s.visible() && s.id == id);
    let mut models = Vec::new();
    for chat in kernel::chat::all(scope, cx) {
        let chat = chat.read(cx);
        if chat.provider.id != provider || !chat.owner().is_none_or(|(_, id)| open(id)) {
            continue;
        }
        let raw = chat
            .current()
            .and_then(|s| s.read(cx).option("model"))
            .or(chat.model.as_deref());
        let resolved = raw
            .and_then(|m| preset.resolve(provider, Some(m)))
            .or_else(|| preset.model(provider))
            .map(str::to_owned);
        if !models.contains(&resolved) {
            models.push(resolved);
        }
    }
    if models.is_empty() {
        models.push(preset.model(provider).map(str::to_owned));
    }
    models
}

fn row(provider: &Provider, left: Left) -> ListRow {
    let (id, name) = (provider.id, provider.short_name);
    let word = format!("{:.0}% left", left.part);
    let tone = match left.low {
        _ if left.old => Tone::Faint,
        true => Tone::Waits,
        false => Tone::Dim,
    };
    let bar = meter(
        SharedString::from(format!("rail.meter.{id}")),
        word.clone(),
        left.part as f32 / 100.,
    )
    .tone(tone);
    list_row(SharedString::from(format!("rail.limit.{id}")), name)
        .on(On::Ground)
        .says(format!("{name} {word}"))
        .tip(left.all.join("\n"))
        .trailing(bar)
        .on_click(|_, window, cx| pages::open(pages::USAGE, window, cx))
}

impl Shell {
    pub(super) fn limits(&self, cx: &App) -> Vec<impl IntoElement + use<>> {
        let Some(all) = self.quota.read(cx).value.as_ref() else {
            return vec![];
        };
        let (scope, now) = (Workspace::get(cx).scope().id().clone(), now());
        let preset = Settings::in_scope(cx, &scope)
            .map(Preset::read)
            .unwrap_or_default();
        QUOTA_PROVIDERS
            .into_iter()
            .filter(|p| kernel::session::limits::supported(p, &scope, cx))
            .filter_map(|provider| {
                let owned = models_in_use(provider.id, &scope, &preset, cx);
                let models: Vec<Option<&str>> = owned.iter().map(Option::as_deref).collect();
                let left =
                    usage::left(provider.short_name, all.current(provider.id), &models, now)?;
                Some(row(provider, left))
            })
            .collect()
    }
}

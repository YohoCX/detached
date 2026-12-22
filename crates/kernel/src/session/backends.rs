//! The backend that a provider's sessions run on.

use detached_core::adapters::{self, Provider};
use detached_core::backend::{self, Backend};
use detached_core::state::AppState;
use gpui::App;

use crate::settings::Settings;

pub(crate) fn backend_for(core: &AppState, provider: &Provider) -> &'static dyn Backend {
    backend(backend_name_for(core, provider))
}

pub(super) fn backend_name_for(core: &AppState, provider: &Provider) -> backend::Name {
    let config: adapters::Config = core
        .get_settings()
        .block(adapters::BLOCK)
        .unwrap_or_default();
    config.backend(provider)
}

pub(super) fn configured_name(provider: &Provider, cx: &App) -> backend::Name {
    let config: adapters::Config = Settings::get(cx).block(adapters::BLOCK).unwrap_or_default();
    config.backend(provider)
}

pub(super) fn backend(name: backend::Name) -> &'static dyn Backend {
    match name {
        backend::Name::Acp => detached_acp::backend(),
        backend::Name::Direct => backend::direct(),
        backend::Name::Codex => backend::codex(),
    }
}

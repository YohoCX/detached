use detached_core::adapters::{self, Config};
use detached_core::chat_settings::Preset;
use gpui::App;

use super::exec::{AgentModelSnap, AgentSnap};
use crate::agents::Agents;
use crate::calls::ScopeId;
use crate::settings::Settings;

/// Snapshot of every known agent's readiness, last-listed models and whether it reports limits.
pub(super) fn snap(cx: &App, scope: &ScopeId) -> Option<Vec<AgentSnap>> {
    let agents = Agents::known(cx, scope).filter(|a| a.loaded())?;
    let settings = Settings::in_scope(cx, scope);
    let config: Config = settings
        .and_then(|s| s.block(adapters::BLOCK))
        .unwrap_or_default();
    let preset = settings.map(Preset::read).unwrap_or_default();
    let rows = agents
        .rows
        .iter()
        .map(|row| {
            let p = row.provider;
            let why = agents.hindrance(p, &config).map(|h| h.why(p));
            let models = preset
                .models(p.id)
                .iter()
                .map(|m| AgentModelSnap {
                    id: m.value.clone(),
                    label: if m.label.is_empty() {
                        m.value.clone()
                    } else {
                        m.label.clone()
                    },
                    efforts: if m.efforts.is_empty() {
                        preset.efforts(p.id).to_vec()
                    } else {
                        m.efforts.clone()
                    },
                })
                .collect();
            AgentSnap {
                provider: p.id.into(),
                name: p.name.into(),
                ready: why.is_none(),
                why,
                models,
                limits_supported: crate::session::limits::supported(p, scope, cx),
            }
        })
        .collect();
    Some(rows)
}

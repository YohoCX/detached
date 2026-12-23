use detached_core::adapters::{self, Cli, Config, LoginStatus};
use detached_core::chat_settings::Preset;
use gpui::App;

use super::exec::{AgentModelSnap, AgentSnap};
use crate::agents::{Agents, Row, State};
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
            let why = why_not(row, agents, &config);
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

fn why_not(row: &Row, agents: &Agents, config: &Config) -> Option<String> {
    let p = row.provider;
    if !config.shows(p) {
        return Some("Off in Settings".into());
    }
    if let State::Failed(e) = &row.state {
        return Some(e.clone());
    }
    let part = p.adapter().unwrap_or_default();
    match row.state {
        State::Downloading { .. } => return Some(format!("Downloading {part}")),
        State::Verifying => return Some(format!("Verifying {part}")),
        _ => {}
    }
    let Some(cli) = &row.cli else {
        return Some(match config.cli.get(p.id) {
            Some(path) => format!("Nothing at {path}"),
            None => "Not installed".into(),
        });
    };
    let Some(version) = &cli.version else {
        return Some(format!("{} printed no version", cli.path.display()));
    };
    let catalog = agents.catalog.as_ref();
    let verdict = match row.verdict(config, catalog) {
        Some(Cli::Ok) | None => adapters::check_own_cli(p, catalog, version),
        Some(other) => other,
    };
    match verdict {
        Cli::Old(need) => {
            return Some(format!("{version} is older than {need}: update {}", p.cli));
        }
        Cli::Blocked => {
            return Some(format!(
                "{version} does not work well here: update {}",
                p.cli
            ));
        }
        Cli::Ok => {}
    }
    if config.adapter(p).is_some() && row.installed.current.is_none() {
        return Some(format!("Needs {part}"));
    }
    if cli.login == LoginStatus::LoggedOut {
        return Some("Not logged in".into());
    }
    None
}

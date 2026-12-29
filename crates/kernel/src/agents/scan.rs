//! Looks which agents are on this computer.

use super::*;

pub(super) type Scan = Vec<(Installed, Option<CliInfo>)>;

/// What is installed and which CLI each provider has, probed in parallel; one that is off is only
/// looked for, never run.
pub(super) fn scan(core: &AppState, fresh: bool) -> (Scan, bool) {
    let settings = core.get_settings();
    let config: Config = settings.block(BLOCK).unwrap_or_default();
    let env = core.env();
    let probe = |p: &'static Provider| {
        let setting = config.cli.get(p.id).map(String::as_str);
        let mut limits_updated = false;
        let cli = adapters::find_cli(p, setting, &env).map(|path| {
            if !config.shows(p) {
                return CliInfo {
                    path,
                    version: None,
                    login: LoginStatus::Unknown,
                };
            }
            let version = core.cli_version(p, &path, &env, None, fresh).ok();
            let login = version.as_ref().map_or(LoginStatus::Unknown, |_| {
                let (status, limits) = adapters::login_probe(p, &path, &env);
                if !limits.is_empty() {
                    let preset = detached_core::chat_settings::Preset::read(&settings);
                    let account = preset.providers.get(p.id).and_then(|c| c.account.as_ref());
                    let _ = detached_core::limits::select(core, p.id, account);
                    if detached_core::limits::record(core, p.id, account, &limits).is_ok() {
                        limits_updated = true;
                    }
                }
                status
            });
            CliInfo {
                path,
                version,
                login,
            }
        });
        let installed = p.adapter().map_or_else(Installed::default, |a| {
            adapters::installed(&core.data_dir, a)
        });
        ((installed, cli), limits_updated)
    };
    let probe_ref = &probe;
    let results: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = PROVIDERS
            .iter()
            .map(|&p| scope.spawn(move || probe_ref(p)))
            .collect();
        handles
            .into_iter()
            .map(|h| match h.join() {
                Ok(row) => row,
                Err(panic) => std::panic::resume_unwind(panic),
            })
            .collect()
    });
    let mut rows = Vec::with_capacity(results.len());
    let mut limits_updated = false;
    for (row, updated) in results {
        rows.push(row);
        limits_updated |= updated;
    }
    (rows, limits_updated)
}

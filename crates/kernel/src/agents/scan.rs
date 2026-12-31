//! Looks which agents are on this computer.

use detached_core::chat_settings::Preset;
use detached_core::limits;

use super::*;

pub(super) type Scan = Vec<(Installed, Option<CliInfo>, bool)>;

/// What is installed and which CLI each provider has, probed in parallel; one that is off is only
/// looked for, never run.
pub(super) fn scan(core: &AppState, fresh: bool) -> (Scan, bool) {
    let settings = core.get_settings();
    let config: Config = settings.block(BLOCK).unwrap_or_default();
    let preset = Preset::read(&settings);
    let env = core.env();
    let probe = |p: &'static Provider| {
        let setting = config.cli.get(p.id).map(String::as_str);
        let (mut limits_updated, mut switched) = (false, false);
        let cli = adapters::resolve_cli(p, setting, &env).map(|found| match found {
            adapters::ResolvedCli::UnreadableShim(path) => CliInfo {
                path,
                version: None,
                login: LoginStatus::Unknown,
                unreadable_shim: true,
            },
            adapters::ResolvedCli::Ready { path, .. } => {
                let ver = || core.cli_version(p, &path, &env, None, fresh).ok();
                let version = config.shows(p).then(ver).flatten();
                let login = version.as_ref().map_or(LoginStatus::Unknown, |_| {
                    let (status, probed, limits) = adapters::login_probe(p, &path, &env);
                    let saved = preset.providers.get(p.id).and_then(|c| c.account.as_ref());
                    let account = probed.as_ref().or(saved);
                    if probed.as_ref().is_some_and(|a| saved != Some(a)) {
                        switched = saved.is_some();
                        limits_updated |= limits::select(core, p.id, account).is_ok();
                    }
                    if !limits.is_empty() {
                        let _ = limits::select(core, p.id, account);
                        limits_updated |= limits::record(core, p.id, account, &limits).is_ok();
                    }
                    status
                });
                CliInfo {
                    path,
                    version,
                    login,
                    unreadable_shim: false,
                }
            }
        });
        let installed = p.adapter().map(|a| adapters::installed(&core.data_dir, a));
        (
            (installed.unwrap_or_default(), cli, switched),
            limits_updated,
        )
    };
    let (rows, updated): (Vec<_>, Vec<_>) = std::thread::scope(|scope| {
        let probe = &probe;
        PROVIDERS
            .map(|p| scope.spawn(move || probe(p)))
            .into_iter()
            .map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .unzip()
    });
    (rows, updated.into_iter().any(|u| u))
}

pub(super) fn auth_failure(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    [
        "not logged in",
        "please run /login",
        "authentication_error",
        "invalid bearer token",
        "invalid api key",
        "unauthorized",
        "login required",
        "session expired",
        "token expired",
        "re-authenticate",
        "http 401",
        "status 401",
        "api error: 401",
    ]
    .iter()
    .any(|p| t.contains(p))
}

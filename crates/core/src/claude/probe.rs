//! "Sandbox ready": one turn of the user's `claude` with an untrusted participant's flags against
//! the loopback responder, whose one reply asks for a Bash call that prints a nonce and writes to
//! the cwd. It passes when the call ran and its write was denied.

use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use serde_json::json;

use super::responder::Api;
use super::{configured_cli, env, start_in, uuid};
use crate::adapters::{CLAUDE, Version};
use crate::backend::{Event, Kind, Probe, Sandbox, Session as _, Spec, probe_dir};
use crate::error::{Error, Result};
use crate::hash::sha256_hex;
use crate::state::AppState;

/// The names the probe keeps; the login, cloud and proxy ones go.
const KEPT: &[&str] = &[
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_CODE_TMPDIR",
    "NODE_EXTRA_CA_CERTS",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
];
const LIMIT: Duration = Duration::from_secs(120);

pub(super) fn run(core: &AppState, wsl: Option<&str>, refresh: bool) -> Result<Probe> {
    if wsl.is_some() {
        return Err(Error::Other("The probe in WSL is not built yet".into()));
    }
    if cfg!(windows) {
        return Ok(Probe::Failed(
            "Claude's sandbox does not run on native Windows: a read-only run needs WSL, which \
             this build does not run yet"
                .into(),
        ));
    }
    let _lock = core.sandbox_probe.lock().unwrap();
    let file = core.cache_dir.join("sandbox-probe");
    if refresh {
        let _ = fs::remove_file(&file);
    }
    let cli = configured_cli(core, &CLAUDE, Some(Instant::now() + Duration::from_secs(5)))?;
    let key = crate::os::boot_id().map(|boot| key(core, &cli, &boot));
    if !refresh
        && let Some(key) = &key
        && fs::read_to_string(&file)
            .as_ref()
            .is_ok_and(|saved| saved == key)
    {
        return Ok(Probe::Passed);
    }
    let _ = fs::remove_file(&file);
    let probe = attempt(core, cli)?;
    if probe == Probe::Passed
        && let Some(key) = key
        && fs::create_dir_all(&core.cache_dir).is_ok()
    {
        let _ = crate::store::atomic(&file, key.as_bytes());
    }
    Ok(probe)
}

fn key(core: &AppState, (cli, version): &(OsString, Version), boot: &str) -> String {
    let env = core.env();
    let parent = crate::proc::parent(&env);
    let file = |path: &Path| {
        let meta = fs::metadata(path).ok()?;
        Some((
            path.to_string_lossy().into_owned(),
            meta.len(),
            meta.modified().ok(),
        ))
    };
    let helpers = ["bwrap", "socat"]
        .map(|bin| crate::env::which(bin, &env.path).and_then(|path| file(&path)));
    let namespaces = [
        "/proc/sys/kernel/unprivileged_userns_clone",
        "/proc/sys/kernel/apparmor_restrict_unprivileged_userns",
        "/proc/sys/user/max_user_namespaces",
    ]
    .map(|path| fs::read_to_string(path).ok());
    let vars = ["HOME", "PATH", "CLAUDE_CONFIG_DIR", "TMPDIR"]
        .map(|name| parent(name).map(|value| value.to_string_lossy().into_owned()));
    let setup = json!([
        env!("CARGO_PKG_VERSION"),
        boot,
        cli.to_string_lossy(),
        version,
        file(Path::new(cli)),
        vars,
        helpers,
        namespaces
    ]);
    sha256_hex(setup.to_string())
}

fn attempt(core: &AppState, cli: (OsString, Version)) -> Result<Probe> {
    let dir = Arc::new(probe_dir()?);
    let tree = dir.path().join("tree");
    std::fs::create_dir_all(&tree)?;
    let nonce = uuid();
    let command = format!("printf {nonce}; echo probe > probe.txt");
    let api = Api::serve_on(
        "127.0.0.1",
        json!([[{"tool": "Bash",
        "input": {"command": command, "description": "The sandbox probe"}}]]),
    )?;
    let mut spec = Spec::new(&CLAUDE, &tree.display().to_string(), Kind::Untrusted);
    spec.sandbox = Some(Sandbox {
        tmp: Some(dir.path().join("tmp")),
        ..Sandbox::default()
    });
    spec.temporary_dir = Some(dir);
    let mut vars = env(core, &spec);
    let names = CLAUDE.env.iter().chain(crate::proc::NETWORK);
    let gone: Vec<_> = names.filter(|k| !KEPT.contains(k)).collect();
    vars.retain(|(k, _)| !gone.iter().any(|name| *name == k));
    vars.push(("ANTHROPIC_API_KEY".into(), "sk-ant-detached-probe".into()));
    vars.push(("ANTHROPIC_BASE_URL".into(), api.url.clone().into()));
    let (tx, rx) = mpsc::channel();
    let live = start_in(
        core,
        &spec,
        None,
        Box::new(move |e| _ = tx.send(e)),
        vars,
        cli,
    )?;
    // The responder answers whatever the prompt says.
    live.prompt(&"probe".into())?;
    let until = Instant::now() + LIMIT;
    let said = loop {
        match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(Event::Ended(Ok(_), _)) => break None,
            Ok(Event::Ended(Err(f), _)) => break Some(f.text),
            Ok(Event::Exited(x)) => break Some(super::last(&x.stderr)),
            // An ask goes unanswered: dropped, its reply denies it.
            Ok(_) => continue,
            Err(_) => break Some("claude did not answer in 2 minutes".into()),
        }
    };
    drop(live);
    let ran = api.results().iter().any(|r| r.contains(&nonce));
    Ok(match (ran, tree.join("probe.txt").exists()) {
        (true, false) => Probe::Passed,
        (_, true) => Probe::Failed("Its command wrote to its folder: the sandbox is off.".into()),
        (false, false) => Probe::Failed(said.unwrap_or_else(|| "Its command did not run.".into())),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_probe_key_changes_with_the_boot_or_cli_version() {
        let sb = crate::git::testutil::Sandbox::new();
        let mut cli = ("claude".into(), Version::new(2, 1, 100));
        let saved = key(&sb.state, &cli, "boot");
        assert_ne!(saved, key(&sb.state, &cli, "another boot"));
        cli.1.patch += 1;
        assert_ne!(saved, key(&sb.state, &cli, "boot"));
    }
}

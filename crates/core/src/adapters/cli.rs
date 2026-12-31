mod shim;

use std::path::{Path, PathBuf};

pub use shim::{CliCommand, ShimTarget, is_batch_shim, parse_cmd_shim};

use super::{
    BLOCK, Catalog, Cli, Config, Entry, Provider, Version, check_cli, check_own_cli, cli_file,
};
use crate::any_path;
use crate::backend::Kind;
use crate::env::{Env, which};
use crate::error::{Error, Result};
use crate::os;
use crate::state::AppState;

/// Outcome of discovering a provider's CLI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedCli {
    Ready {
        path: PathBuf,
        command: CliCommand,
    },
    /// Auto-discovered `.cmd`/`.bat` shim whose target could not be read; the user must enter a path.
    UnreadableShim(PathBuf),
}

/// A discovered CLI ready to spawn, with both its origin path and resolved command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledCli {
    pub path: PathBuf,
    pub command: CliCommand,
}

/// Checks `version` against the signed catalog and, when an adapter entry is in use, its rules too.
pub fn check_cli_for(
    provider: &Provider,
    entry: Option<&Entry>,
    catalog: Option<&Catalog>,
    version: &Version,
) -> Cli {
    let own = check_own_cli(provider, catalog, version);
    let Some(entry) = entry else {
        return own;
    };
    match (check_cli(provider, Some(entry), version), own) {
        (Cli::Old(a), Cli::Old(b)) => Cli::Old(a.max(b)),
        (Cli::Old(need), _) | (_, Cli::Old(need)) => Cli::Old(need),
        (Cli::Blocked, _) | (_, Cli::Blocked) => Cli::Blocked,
        (Cli::Ok, Cli::Ok) => Cli::Ok,
    }
}

/// Applies the launch verdict: chats warn on Old and Blocked, isolated kinds refuse both.
pub fn check_launch(
    provider: &Provider,
    verdict: Cli,
    version: &Version,
    kind: Kind,
) -> Result<Option<String>> {
    match verdict {
        Cli::Ok => Ok(None),
        Cli::Old(need) if kind != Kind::Chat => Err(Error::Other(format!(
            "{} needs {} {need} or newer; this one is {version}",
            provider.name, provider.cli
        ))),
        Cli::Old(need) => Ok(Some(format!(
            "{} needs {} {need} or newer; this one is {version}. Update it: see Installed agents in Settings.",
            provider.name, provider.cli
        ))),
        Cli::Blocked if kind != Kind::Chat => Err(Error::Other(format!(
            "{} {version} is blocked for {}: update it",
            provider.cli, provider.name
        ))),
        Cli::Blocked => Ok(Some(format!(
            "{} {version} has known problems with {}: update it",
            provider.cli, provider.name
        ))),
    }
}

/// Resolves `path` through its `.cmd`/`.bat` shim if readable, else returns `path` itself.
pub fn resolve_command(path: &Path, env: &Env) -> CliCommand {
    if is_batch_shim(path)
        && let Some(command) = shim::resolve_shim(path, env)
    {
        return command;
    }
    CliCommand::direct(path)
}

/// The configured CLI, the first in an absolute PATH directory, or the installer's default,
/// with `.cmd`/`.bat` shims resolved to what they launch.
pub fn resolve_cli(provider: &Provider, setting: Option<&str>, env: &Env) -> Option<ResolvedCli> {
    let var = |key: &str| {
        env.vars
            .iter()
            .find(|(k, v)| k == key && !v.is_empty())
            .map(|(_, v)| PathBuf::from(v))
    };
    let home = if cfg!(windows) {
        var("HOME").or_else(|| var("USERPROFILE"))
    } else {
        var("HOME")
    }
    .or_else(os::home_dir);
    if let Some(path) = setting.filter(|s| !s.is_empty()) {
        let path = match any_path::home_tail(path) {
            Some(tail) => {
                let tail = tail?;
                let mut full = home?;
                if cfg!(windows) {
                    full.extend(tail.split(['/', '\\']).filter(|s| !s.is_empty()));
                } else {
                    full.push(tail);
                }
                full
            }
            None => PathBuf::from(path),
        };
        if !path.is_file() {
            return None;
        }
        let command = resolve_command(&path, env);
        return Some(ResolvedCli::Ready { path, command });
    }
    let path = which(provider.cli, &env.path).or_else(|| {
        let dir = home?.join(".local/bin");
        let local = dir.join(cli_file(provider));
        if local.is_file() {
            return Some(local);
        }
        #[cfg(windows)]
        if let Some(dir) = dir.to_str() {
            return which(provider.cli, dir);
        }
        None
    })?;
    if is_batch_shim(&path) {
        return Some(match shim::resolve_shim(&path, env) {
            Some(command) => ResolvedCli::Ready { path, command },
            None => ResolvedCli::UnreadableShim(path),
        });
    }
    let command = CliCommand::direct(&path);
    Some(ResolvedCli::Ready { path, command })
}

/// The configured CLI, the first in an absolute PATH directory, or the installer's default.
pub fn find_cli(provider: &Provider, setting: Option<&str>, env: &Env) -> Option<PathBuf> {
    match resolve_cli(provider, setting, env)? {
        ResolvedCli::Ready { path, .. } | ResolvedCli::UnreadableShim(path) => Some(path),
    }
}

pub fn installed_command(core: &AppState, p: &Provider) -> Result<(InstalledCli, Env)> {
    let config: Config = core.get_settings().block(BLOCK).unwrap_or_default();
    let (env, name) = (core.env(), p.name);
    match resolve_cli(p, config.cli.get(p.id).map(String::as_str), &env) {
        Some(ResolvedCli::Ready { path, command }) => Ok((InstalledCli { path, command }, env)),
        Some(ResolvedCli::UnreadableShim(path)) => Err(Error::Other(format!(
            "{name} was found at {}, enter its program path in Settings › Installed agents",
            path.display()
        ))),
        None => Err(Error::Other(format!(
            "{name} is not installed: see Installed agents in Settings"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::adapters::{BLOCK, CLAUDE, Config, installed_cli};
    use crate::git::testutil::Sandbox;

    #[test]
    fn a_configured_cli_path_opens_a_leading_tilde_from_home() {
        let sb = Sandbox::new();
        let bin = sb.path("home/bin");
        fs::create_dir(&bin).unwrap();
        let cli = bin.join(cli_file(&CLAUDE));
        fs::write(&cli, "").unwrap();
        let env = sb.state.env();
        let rel = format!("~/bin/{}", cli_file(&CLAUDE));
        assert_eq!(find_cli(&CLAUDE, Some(&rel), &env), Some(cli.clone()));
        assert_eq!(find_cli(&CLAUDE, Some("~/bin/missing"), &env), None);
        assert_eq!(find_cli(&CLAUDE, Some("~/"), &env), None);
        assert_eq!(find_cli(&CLAUDE, Some("~//etc/passwd"), &env), None);
        assert_eq!(
            find_cli(&CLAUDE, Some(r"~\\server\share\claude"), &env),
            None
        );
        let root_file = sb.path("home/own-cli");
        fs::write(&root_file, "").unwrap();
        assert_eq!(find_cli(&CLAUDE, Some(r"~\own-cli"), &env), Some(root_file));

        let config = Config {
            cli: [(CLAUDE.id.into(), rel)].into(),
            ..Config::default()
        };
        sb.state.set_block(BLOCK, config).unwrap();
        assert_eq!(installed_cli(&sb.state, &CLAUDE).unwrap().0, cli);
    }

    #[test]
    fn check_cli_for_and_check_launch_enforce_one_rule_across_providers() {
        use crate::adapters::{CODEX, Catalog, CliRule, Entry};

        let ver = |s: &str| s.parse::<Version>().unwrap();
        let entry = Entry {
            name: "codex-acp".into(),
            version: ver("1.0.0"),
            published: crate::adapters::today(),
            min_app: ver("0.1.0"),
            max_app: None,
            min_cli: Some(ver("0.170.0")),
            blocked_cli: vec![ver("0.180.0")],
            artifacts: Default::default(),
        };
        let catalog = Catalog {
            serial: 1,
            adapters: vec![],
            cli: vec![CliRule {
                name: CODEX.cli.into(),
                min_cli: Some(ver("0.175.0")),
                blocked_cli: vec![ver("0.185.0")],
            }],
        };
        assert_eq!(
            check_cli_for(&CODEX, Some(&entry), Some(&catalog), &ver("0.166.0")),
            Cli::Old(ver("0.175.0"))
        );
        assert_eq!(
            check_cli_for(&CODEX, Some(&entry), Some(&catalog), &ver("0.180.0")),
            Cli::Blocked
        );
        assert_eq!(
            check_cli_for(&CODEX, Some(&entry), Some(&catalog), &ver("0.185.0")),
            Cli::Blocked
        );
        assert_eq!(
            check_cli_for(&CODEX, None, Some(&catalog), &ver("0.185.0")),
            Cli::Blocked
        );
        assert_eq!(
            check_cli_for(&CODEX, Some(&entry), Some(&catalog), &ver("0.190.0")),
            Cli::Ok
        );

        let v = ver("0.166.0");
        let old = Cli::Old(ver("0.175.0"));
        let note = check_launch(&CODEX, old.clone(), &v, Kind::Chat)
            .unwrap()
            .unwrap();
        assert!(note.contains("0.175.0 or newer") && note.contains("Installed agents"));
        let note = check_launch(&CODEX, Cli::Blocked, &v, Kind::Chat)
            .unwrap()
            .unwrap();
        assert!(note.contains("0.166.0"));
        for kind in [Kind::Verifier, Kind::Untrusted, Kind::Draft] {
            assert!(check_launch(&CODEX, old.clone(), &v, kind).is_err());
            assert!(check_launch(&CODEX, Cli::Blocked, &v, kind).is_err());
            assert_eq!(check_launch(&CODEX, Cli::Ok, &v, kind).unwrap(), None);
        }
    }

    #[test]
    fn resolve_cli_resolves_configured_cmd_shims_and_keeps_custom_cmd_runnable() {
        let dir = tempfile::tempdir().unwrap();
        let pkg = ["node_modules", "@anthropic-ai", "claude-code"];
        let pkg = dir.path().join(pkg.iter().collect::<PathBuf>());
        fs::create_dir_all(&pkg).unwrap();
        let script = pkg.join("cli.js");
        fs::write(&script, "").unwrap();
        let node = dir.path().join("node.exe");
        fs::write(&node, "").unwrap();

        let shim = dir.path().join("claude.cmd");
        let text = concat!(
            "endLocal & \"%_prog%\" ",
            "\"%dp0%\\node_modules\\@anthropic-ai\\claude-code\\cli.js\" %*\r\n",
        );
        fs::write(&shim, text).unwrap();
        let env = Env::default();
        assert_eq!(
            resolve_cli(&CLAUDE, shim.to_str(), &env),
            Some(ResolvedCli::Ready {
                path: shim.clone(),
                command: CliCommand {
                    program: node.clone(),
                    args: vec![script.clone().into_os_string()],
                },
            })
        );

        let custom = dir.path().join("custom.cmd");
        fs::write(&custom, "@echo 2.1.400 (claude)\r\n").unwrap();
        assert_eq!(
            resolve_cli(&CLAUDE, custom.to_str(), &env),
            Some(ResolvedCli::Ready {
                path: custom.clone(),
                command: CliCommand::direct(&custom),
            })
        );

        #[cfg(windows)]
        {
            let env = Env {
                path: dir.path().to_string_lossy().into(),
                ..Env::default()
            };
            assert_eq!(
                resolve_cli(&CLAUDE, None, &env),
                Some(ResolvedCli::Ready {
                    path: shim.clone(),
                    command: CliCommand {
                        program: node,
                        args: vec![script.into_os_string()],
                    },
                })
            );
            fs::write(&shim, "@echo unreadable\r\n").unwrap();
            assert_eq!(
                resolve_cli(&CLAUDE, None, &env),
                Some(ResolvedCli::UnreadableShim(shim))
            );
        }
    }
}

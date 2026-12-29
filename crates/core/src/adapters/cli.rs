use std::path::PathBuf;

use super::{Catalog, Cli, Entry, Provider, Version, check_cli, check_own_cli, cli_file};
use crate::any_path;
use crate::backend::Kind;
use crate::env::{Env, which};
use crate::error::{Error, Result};
use crate::os;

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

/// The configured CLI, the first in an absolute PATH directory, or the installer's default.
pub fn find_cli(provider: &Provider, setting: Option<&str>, env: &Env) -> Option<PathBuf> {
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
        return path.is_file().then_some(path);
    }
    which(provider.cli, &env.path).or_else(|| {
        let local = home?.join(".local/bin").join(cli_file(provider));
        local.is_file().then_some(local)
    })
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
}

use std::path::PathBuf;

use super::{Provider, cli_file};
use crate::any_path;
use crate::env::{Env, which};
use crate::os;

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
}

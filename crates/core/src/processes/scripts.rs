use std::collections::BTreeMap;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use ignore::overrides::OverrideBuilder;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Agents, Definition, create, entry, gate};
use crate::error::{Error, Result};
use crate::git;
use crate::settings::repo_defaults::At;
use crate::state::AppState;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub folder: String,
    pub command: String,
    pub script: String,
}

/// The nearest package manager declaration or lockfile applies to a nested package.
fn manager(
    repo: &Path,
    folder: &Path,
    packages: &BTreeMap<PathBuf, Value>,
) -> Option<&'static str> {
    const MANAGERS: [(&str, &[&str]); 4] = [
        ("npm", &["package-lock.json", "npm-shrinkwrap.json"]),
        ("pnpm", &["pnpm-lock.yaml"]),
        ("yarn", &["yarn.lock"]),
        ("bun", &["bun.lock", "bun.lockb"]),
    ];
    for dir in folder.ancestors() {
        if let Some(value) = packages.get(dir).and_then(|p| p.get("packageManager")) {
            let declared = value.as_str()?.split('@').next()?;
            return MANAGERS
                .into_iter()
                .map(|(m, _)| m)
                .find(|m| *m == declared);
        }
        let mut locked = MANAGERS.into_iter().filter(|(_, names)| {
            names.iter().any(|name| {
                repo.join(dir)
                    .join(name)
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file())
            })
        });
        if let Some((first, _)) = locked.next() {
            return locked.next().is_none().then_some(first);
        }
    }
    Some("npm")
}

/// Reads package scripts without loading a package manager or evaluating the manifest.
pub fn candidates(repo: &Path) -> Result<Vec<Candidate>> {
    std::fs::read_dir(repo)?;
    let mut skip = OverrideBuilder::new(repo);
    let skip = skip
        .add("!node_modules/")
        .and_then(|b| b.build())
        .map_err(|e| Error::Other(e.to_string()))?;
    let mut packages = BTreeMap::new();
    for item in git::files::walker(repo)
        .hidden(true)
        .overrides(skip)
        .build()
        .flatten()
    {
        if item.file_name() != "package.json" || !item.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let path = item.path();
        let Some(folder) = path.parent().and_then(|dir| dir.strip_prefix(repo).ok()) else {
            continue;
        };
        let Ok(file) = File::open(path) else {
            continue;
        };
        let Ok(data) = serde_json::from_reader(BufReader::new(file)) else {
            continue;
        };
        packages.insert(folder.to_owned(), data);
    }
    let mut found = Vec::new();
    for (folder, package) in &packages {
        let Some(manager) = manager(repo, folder, &packages) else {
            continue;
        };
        let Some(folder) = folder.to_str() else {
            continue;
        };
        for name in ["typecheck", "lint", "test"] {
            if let Some(script) = package["scripts"][name]
                .as_str()
                .filter(|s| !s.trim().is_empty())
            {
                found.push(Candidate {
                    folder: git::files::slashed(folder),
                    command: format!("{manager} run {name}"),
                    script: script.into(),
                });
            }
        }
    }
    Ok(found)
}

pub fn create_check<'a>(
    state: &AppState,
    repo: impl Into<At<'a>>,
    preview: Candidate,
) -> Result<()> {
    let repo = repo.into();
    if !candidates(repo.path)?.contains(&preview) {
        return Err(Error::Other(
            "The package script changed. Preview it again.".into(),
        ));
    }
    if entry(state, repo, gate::NAME)?.is_some() {
        return Err(Error::Other(
            "A check already exists. Review it in Processes.".into(),
        ));
    }
    let def = Definition {
        name: gate::NAME.into(),
        folder: preview.folder,
        command: preview.command,
        agents: Agents::Start,
        ..Definition::default()
    };
    create(state, repo, &def)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;
    use std::fs;

    #[test]
    fn missing_gate_lists_only_existing_package_scripts_and_never_defines_or_runs_one() {
        let sb = Sandbox::new();
        let many = sb.clone_pair("many");
        let web = many.join("apps/web");
        fs::create_dir_all(&web).unwrap();
        fs::write(
            many.join("package.json"),
            r#"{"packageManager":"pnpm@9.0.0"}"#,
        )
        .unwrap();
        fs::write(web.join("package.json"), r#"{"scripts":{"test":"touch ran","typecheck":"tsc --noEmit","lint":"eslint .","dev":"serve"}}"#).unwrap();
        let dependency = many.join("node_modules/dependency");
        fs::create_dir_all(&dependency).unwrap();
        fs::write(
            dependency.join("package.json"),
            r#"{"scripts":{"lint":"touch ran"}}"#,
        )
        .unwrap();
        let one = sb.clone_pair("one");
        fs::write(
            one.join("package.json"),
            r#"{"scripts":{"lint":"touch ran","test":false}}"#,
        )
        .unwrap();
        fs::write(one.join("yarn.lock"), "").unwrap();
        let none = sb.clone_pair("none");
        fs::write(
            none.join("package.json"),
            r#"{"scripts":{"build":"build","test":" "}}"#,
        )
        .unwrap();
        for (repo, expected) in [
            (
                &many,
                vec![
                    ("apps/web", "pnpm run typecheck"),
                    ("apps/web", "pnpm run lint"),
                    ("apps/web", "pnpm run test"),
                ],
            ),
            (&one, vec![("", "yarn run lint")]),
            (&none, vec![]),
        ] {
            let found = candidates(repo).unwrap();
            assert_eq!(
                found
                    .iter()
                    .map(|c| (c.folder.as_str(), c.command.as_str()))
                    .collect::<Vec<_>>(),
                expected
            );
            assert_eq!(
                gate::status(&sb.state, repo, "main", "").unwrap(),
                gate::Status::Unconfigured
            );
            let why = gate::run(&sb.state, repo, sb.state.ops.id())
                .unwrap_err()
                .to_string();
            assert!(why.contains("Gate unavailable") && why.contains(&repo.display().to_string()));
            assert_eq!(why.matches("Candidate in").count(), expected.len());
            for (folder, cmd) in expected {
                assert!(why.contains(&format!("{}: {cmd}", repo.join(folder).display())));
                assert!(!repo.join(folder).join("ran").exists());
            }
            assert!(super::super::list(&sb.state, repo).unwrap().is_empty());
            assert!(!repo.join(".detached/processes").exists());
            assert!(!repo.join(".git/detached/local/processes").exists());
        }
    }

    #[test]
    fn creating_a_preview_rechecks_the_script_manager_and_existing_definition() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("repo");
        let manifest = repo.join("package.json");
        fs::write(&manifest, r#"{"scripts":{"test":"touch before"}}"#).unwrap();
        let offered = candidates(&repo).unwrap().pop().unwrap();
        assert_eq!(offered.command, "npm run test");
        fs::write(&manifest, r#"{"scripts":{"test":"touch after"}}"#).unwrap();
        assert!(create_check(&sb.state, &repo, offered).is_err());
        assert!(entry(&sb.state, &repo, gate::NAME).unwrap().is_none());
        fs::write(repo.join("bun.lock"), "").unwrap();
        let bun = candidates(&repo).unwrap().pop().unwrap();
        assert_eq!(bun.command, "bun run test");
        fs::write(repo.join("yarn.lock"), "").unwrap();
        assert!(candidates(&repo).unwrap().is_empty());
        assert!(create_check(&sb.state, &repo, bun.clone()).is_err());
        fs::write(
            &manifest,
            r#"{"packageManager":"bun@1.2.0","scripts":{"test":"touch after"}}"#,
        )
        .unwrap();
        create_check(&sb.state, &repo, bun.clone()).unwrap();
        let path = entry(&sb.state, &repo, gate::NAME)
            .unwrap()
            .unwrap()
            .item
            .path;
        let before = fs::read(&path).unwrap();
        assert!(create_check(&sb.state, &repo, bun).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(!repo.join("before").exists() && !repo.join("after").exists());
    }

    #[test]
    fn broken_package_json_is_skipped_and_valid_scripts_remain() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("repo");
        fs::create_dir_all(repo.join("fixtures/bad")).unwrap();
        fs::create_dir_all(repo.join("apps/web")).unwrap();
        fs::write(repo.join("fixtures/bad/package.json"), "{not json").unwrap();
        fs::write(
            repo.join("apps/web/package.json"),
            r#"{"scripts":{"test":"vitest"}}"#,
        )
        .unwrap();
        fs::write(repo.join("pnpm-lock.yaml"), "").unwrap();

        let found = candidates(&repo).unwrap();
        assert_eq!(
            found
                .iter()
                .map(|c| (c.folder.as_str(), c.command.as_str()))
                .collect::<Vec<_>>(),
            vec![("apps/web", "pnpm run test")]
        );

        let only_bad = sb.clone_pair("only_bad");
        fs::write(only_bad.join("package.json"), "{").unwrap();
        assert!(candidates(&only_bad).unwrap().is_empty());
        assert!(candidates(&sb.path("missing")).is_err());
    }
}

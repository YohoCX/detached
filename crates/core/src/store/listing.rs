use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{Files, Item, Kind, RepoStore, Scope, accepted, hash, read, real_root};
use crate::error::Result;
use crate::state::AppState;

/// A store item or scope folder that could not be read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fault {
    pub kind: Kind,
    pub scope: Scope,
    /// Empty when the scope folder itself failed to open.
    pub name: String,
    pub path: PathBuf,
    pub reason: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub overridden: bool,
}

fn scopes(kind: Kind) -> &'static [Scope] {
    match kind {
        Kind::Roles | Kind::Modes => &[Scope::Local, Scope::Shared, Scope::Personal],
        _ => &[Scope::Local, Scope::Shared],
    }
}

impl RepoStore {
    fn scope_dir(&self, state: &AppState, kind: Kind, scope: Scope) -> PathBuf {
        let root = match scope {
            Scope::Local => self.local.join("local"),
            Scope::Shared => self.shared.clone(),
            Scope::Personal => {
                real_root(&state.config_dir).unwrap_or_else(|_| state.config_dir.clone())
            }
        };
        root.join(kind.dir())
    }

    fn list_scope(
        &self,
        state: &AppState,
        kind: Kind,
        scope: Scope,
        seen: &mut BTreeSet<String>,
    ) -> Result<Vec<std::result::Result<Item, Fault>>> {
        let probe = self.path(state, kind, scope, "probe")?;
        let dir = probe.parent().unwrap();
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e.into()),
        };
        let mut names = entries
            .map(|e| Ok(e?.file_name()))
            .collect::<Result<Vec<_>>>()?;
        names.sort();
        let mut out = vec![];
        for raw in names {
            if raw == ".detached-trash" {
                continue;
            }
            let name = match raw.into_string() {
                Ok(name) => name,
                Err(os) => {
                    let name = os.to_string_lossy().into_owned();
                    let overridden = !seen.insert(name.clone());
                    out.push(Err(Fault {
                        kind,
                        scope,
                        path: dir.join(&name),
                        name,
                        reason: "Invalid item name".into(),
                        overridden,
                    }));
                    continue;
                }
            };
            let overridden = !seen.insert(name.clone());
            match self.item(state, kind, scope, &name) {
                Ok(mut item) => {
                    item.overridden = overridden;
                    out.push(Ok(item));
                }
                Err(e) => out.push(Err(Fault {
                    kind,
                    scope,
                    path: dir.join(&name),
                    name,
                    reason: e.to_string(),
                    overridden,
                })),
            }
        }
        Ok(out)
    }

    pub fn list(
        &self,
        state: &AppState,
        kind: Kind,
    ) -> Result<Vec<std::result::Result<Item, Fault>>> {
        let mut out = vec![];
        let mut seen = BTreeSet::new();
        for &scope in scopes(kind) {
            out.extend(self.list_scope(state, kind, scope, &mut seen)?);
        }
        Ok(out)
    }

    /// Lists every readable item of `kind` across its scopes, collecting folder and item faults.
    pub fn list_all(&self, state: &AppState, kind: Kind) -> (Vec<Item>, Vec<Fault>) {
        let (mut items, mut faults) = (vec![], vec![]);
        let mut seen = BTreeSet::new();
        for &scope in scopes(kind) {
            match self.list_scope(state, kind, scope, &mut seen) {
                Ok(entries) => {
                    for entry in entries {
                        match entry {
                            Ok(item) => items.push(item),
                            Err(fault) => faults.push(fault),
                        }
                    }
                }
                Err(e) => faults.push(Fault {
                    kind,
                    scope,
                    name: String::new(),
                    path: self.scope_dir(state, kind, scope),
                    reason: e.to_string(),
                    overridden: false,
                }),
            }
        }
        (items, faults)
    }

    /// The active item `name` of `kind`, refusing it when faulty without falling back.
    pub fn find(&self, state: &AppState, kind: Kind, name: &str) -> Result<Option<Item>> {
        for &scope in scopes(kind) {
            let path = self.path(state, kind, scope, name)?;
            match fs::symlink_metadata(&path) {
                Ok(_) => return self.item(state, kind, scope, name).map(Some),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(None)
    }

    pub fn load(
        &self,
        state: &AppState,
        kind: Kind,
        name: &str,
        builtin: Option<Files>,
    ) -> Result<Option<Files>> {
        for &scope in scopes(kind) {
            let path = self.path(state, kind, scope, name)?;
            match fs::symlink_metadata(&path) {
                Ok(_) => {
                    let (files, links) = read(&path, false)?;
                    let digest = hash(&files, &links);
                    let trusted = scope == Scope::Personal || accepted(state, &path, &digest);
                    return Ok(trusted.then_some(files));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(builtin)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::git::testutil::Sandbox;
    use crate::git::worktree::{self, RECIPE};
    use crate::playbooks;
    use crate::processes::{self, Unusable};
    use crate::testutil::{symlink_dir, symlink_file};

    fn file(text: &str) -> Files {
        [(PathBuf::new(), text.as_bytes().to_vec())].into()
    }

    fn put(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn list_and_load_isolate_faulty_items_without_falling_back() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("repo");
        let store = RepoStore::open(&sb.state, &repo).unwrap();
        let outside = sb.path("outside");
        put(&outside.join("secret.md"), "secret");

        store
            .write(&sb.state, Kind::Roles, "mine.md", &file("mine"))
            .unwrap();
        let local_bad = store.local.join("local/roles/override.md");
        symlink_file(outside.join("secret.md"), &local_bad).unwrap();
        put(&store.shared.join("roles/good.md"), "good");
        put(&store.shared.join("roles/override.md"), "shared");
        symlink_file(outside.join("secret.md"), store.shared.join("roles/bad.md")).unwrap();

        let listed = store.list(&sb.state, Kind::Roles).unwrap();
        let summary: Vec<_> = listed
            .iter()
            .map(|e| match e {
                Ok(i) => (true, i.scope, i.name.as_str(), i.overridden),
                Err(f) => (false, f.scope, f.name.as_str(), f.overridden),
            })
            .collect();
        assert_eq!(
            summary,
            [
                (true, Scope::Local, "mine.md", false),
                (false, Scope::Local, "override.md", false),
                (false, Scope::Shared, "bad.md", false),
                (true, Scope::Shared, "good.md", false),
                (true, Scope::Shared, "override.md", true),
            ]
        );
        for item in listed.iter().filter_map(|e| e.as_ref().ok()) {
            if item.scope == Scope::Shared {
                store.accept(&sb.state, item).unwrap();
            }
        }
        assert_eq!(
            store.load(&sb.state, Kind::Roles, "good.md", None).unwrap(),
            Some(file("good"))
        );
        assert!(
            store
                .load(&sb.state, Kind::Roles, "bad.md", Some(file("builtin")))
                .is_err()
        );
        assert!(
            store
                .load(&sb.state, Kind::Roles, "override.md", Some(file("builtin")))
                .is_err()
        );
        assert_eq!(
            store
                .load(&sb.state, Kind::Roles, "missing.md", Some(file("builtin")))
                .unwrap(),
            Some(file("builtin"))
        );

        store
            .write(&sb.state, Kind::Modes, "local.md", &file("local"))
            .unwrap();
        symlink_dir(&outside, store.shared.join("modes")).unwrap();
        assert!(store.list(&sb.state, Kind::Modes).is_err());
        let (items, faults) = store.list_all(&sb.state, Kind::Modes);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "local.md");
        assert_eq!(faults.len(), 1);
        assert_eq!(
            (faults[0].scope, faults[0].name.as_str(), &faults[0].path),
            (Scope::Shared, "", &store.shared.join("modes"))
        );
        assert_eq!(
            store
                .load(&sb.state, Kind::Modes, "local.md", None)
                .unwrap(),
            Some(file("local"))
        );
        assert!(
            store
                .load(&sb.state, Kind::Modes, "review.md", Some(file("builtin")))
                .is_err()
        );

        put(
            &store.shared.join("processes/web.toml"),
            "command = \"echo ok\"\n",
        );
        let web = store
            .item(&sb.state, Kind::Processes, Scope::Shared, "web.toml")
            .unwrap();
        store.accept(&sb.state, &web).unwrap();
        symlink_file(
            outside.join("secret.md"),
            store.shared.join("processes/bad.toml"),
        )
        .unwrap();
        let procs = processes::list(&sb.state, &repo).unwrap();
        assert!(procs.iter().any(|e| e.name == "web" && e.def.is_ok()));
        assert!(
            procs
                .iter()
                .any(|e| e.name == "bad" && matches!(e.def, Err(Unusable::Broken(_))))
        );
        assert!(processes::get(&sb.state, &repo, "web").is_ok());
        assert!(processes::get(&sb.state, &repo, "bad").is_err());

        store
            .write(
                &sb.state,
                Kind::Recipes,
                RECIPE,
                &file("copies = [\".env\"]\n"),
            )
            .unwrap();
        fs::create_dir_all(store.shared.join("recipes")).unwrap();
        symlink_file(
            outside.join("secret.md"),
            store.shared.join("recipes/other.toml"),
        )
        .unwrap();
        assert_eq!(worktree::recipe(&sb.state, &repo).unwrap().copies, [".env"]);
        fs::create_dir_all(store.shared.join("playbooks")).unwrap();
        symlink_file(
            outside.join("secret.md"),
            store.shared.join("playbooks/bad.md"),
        )
        .unwrap();
        symlink_file(
            outside.join("secret.md"),
            store.shared.join("playbooks/work.md"),
        )
        .unwrap();
        store
            .write(&sb.state, Kind::Playbooks, "good.md", &file("# Good\nDo."))
            .unwrap();
        let listed = playbooks::list(Some(&sb.state), Some(&repo), None, false).unwrap();
        assert!(listed.iter().any(|p| p.name == "good"));
        assert!(playbooks::load("good", Some((&sb.state, &repo))).is_ok());
        assert!(playbooks::load("work", Some((&sb.state, &repo))).is_err());
    }
}

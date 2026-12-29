use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{RepoStore, Scope, atomic, component, copy_move, no_links, read, trash_dir, writable};
use crate::error::{Error, Result};
use crate::state::AppState;

const MAX_PRIVATE_NAME: usize = 120;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivateItem {
    pub kind: String,
    pub name: String,
    pub scope: Scope,
    pub path: PathBuf,
    #[serde(default)]
    pub overridden: bool,
}

fn check_private_name(name: &str) -> Result<()> {
    if name.is_empty() {
        return Err(Error::Other("Name cannot be empty".into()));
    }
    if name.chars().count() > MAX_PRIVATE_NAME {
        return Err(Error::Other(format!(
            "Name can be at most {MAX_PRIVATE_NAME} characters"
        )));
    }
    if name.contains(['/', '\\']) || name.chars().any(char::is_control) {
        return Err(Error::Other(
            "Name cannot contain slashes or control characters".into(),
        ));
    }
    if name == "." || name == ".." {
        return Err(Error::Other("Name is not valid".into()));
    }
    component(Path::new(name))
}

impl RepoStore {
    fn private_path(&self, kind: &str, scope: Scope, name: &str) -> Result<PathBuf> {
        check_private_name(kind)?;
        check_private_name(name)?;
        writable(scope)?;
        let root = match scope {
            Scope::Local => self.local.join("local"),
            Scope::Shared => self.shared.clone(),
            Scope::Personal => unreachable!("checked by writable"),
        };
        let path = root.join("private").join(kind).join(name);
        no_links(&path)?;
        Ok(path)
    }

    pub fn list_private(&self, kind: &str) -> Result<Vec<PrivateItem>> {
        check_private_name(kind)?;
        let mut items = Vec::new();
        let mut seen = BTreeSet::new();
        for scope in [Scope::Local, Scope::Shared] {
            let probe = self.private_path(kind, scope, "probe")?;
            let Some(dir) = probe.parent() else {
                continue;
            };
            let entries = match fs::read_dir(dir) {
                Ok(entries) => entries,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            let mut names = entries
                .map(|e| Ok(e?.file_name()))
                .collect::<Result<Vec<_>>>()?;
            names.sort();
            for name in names {
                let Ok(name) = name.into_string() else {
                    continue;
                };
                if check_private_name(&name).is_err() {
                    continue;
                }
                let Ok(path) = self.private_path(kind, scope, &name) else {
                    continue;
                };
                if !path.is_file() {
                    continue;
                }
                let overridden = !seen.insert(name.clone());
                items.push(PrivateItem {
                    kind: kind.into(),
                    name,
                    scope,
                    path,
                    overridden,
                });
            }
        }
        Ok(items)
    }

    /// An empty file; one that is there already is left as it is.
    pub fn new_private(&self, state: &AppState, kind: &str, name: &str) -> Result<PathBuf> {
        let mut all = self.list_private(kind)?.into_iter();
        if all.any(|file| file.name.eq_ignore_ascii_case(name)) {
            return Err(Error::Other(format!("{name} is there already")));
        }
        self.write_private(state, kind, name, "")
    }

    pub fn write_private(
        &self,
        state: &AppState,
        kind: &str,
        name: &str,
        text: &str,
    ) -> Result<PathBuf> {
        crate::knowledge::require_writable(state, &self.repo)?;
        check_private_name(kind)?;
        check_private_name(name)?;
        let lock = state.locks.get(&self.local);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let local = self.private_path(kind, Scope::Local, name)?;
        let shared = self.private_path(kind, Scope::Shared, name)?;
        let target = if local.try_exists()? || !shared.try_exists()? {
            local
        } else {
            shared
        };
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        no_links(&target)?;
        if target.try_exists()? {
            let old = fs::read(&target)?;
            if !old.is_empty() && old != text.as_bytes() {
                let trash = trash_dir(&self.local.join("trash"))?;
                fs::write(trash.path().join(name), old)?;
                let _ = trash.keep();
            }
        }
        atomic(&target, text.as_bytes())?;
        Ok(target)
    }

    pub fn move_private(
        &self,
        state: &AppState,
        kind: &str,
        name: &str,
        to: Scope,
    ) -> Result<PathBuf> {
        crate::knowledge::require_writable(state, &self.repo)?;
        check_private_name(kind)?;
        check_private_name(name)?;
        writable(to)?;
        let from = match to {
            Scope::Local => Scope::Shared,
            Scope::Shared => Scope::Local,
            Scope::Personal => unreachable!("checked by writable"),
        };
        let lock = state.locks.get(&self.local);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let src = self.private_path(kind, from, name)?;
        let dst = self.private_path(kind, to, name)?;
        if !src.try_exists()? {
            return Err(Error::Other(format!("{name} does not exist")));
        }
        if dst.try_exists()? {
            return Err(Error::Other(format!("{name} already exists there")));
        }
        let (files, links) = read(&src, false)?;
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        copy_move(&src, &dst, &files, &links, &self.local.join("trash"))?;
        Ok(dst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;

    #[test]
    fn a_private_file_written_over_leaves_its_old_text_in_the_trash() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("repo");
        let store = RepoStore::open(&sb.state, &repo).unwrap();
        store.new_private(&sb.state, "Requests", "a.http").unwrap();
        for text in ["GET http://a\n", "GET http://a\n", "GET http://b\n"] {
            store
                .write_private(&sb.state, "Requests", "a.http", text)
                .unwrap();
        }
        let kept: Vec<_> = fs::read_dir(store.local.join("trash"))
            .unwrap()
            .map(|e| fs::read_to_string(e.unwrap().path().join("a.http")).unwrap())
            .collect();
        assert_eq!(kept, ["GET http://a\n"]);
    }

    #[test]
    fn private_items_write_list_share_make_local_and_check_names() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("repo");
        let store = RepoStore::open(&sb.state, &repo).unwrap();

        for bad in ["", "a/b", "a\\b", "..", ".", "bad\nname", &*"a".repeat(121)] {
            assert!(check_private_name(bad).is_err(), "{bad:?}");
        }
        assert!(check_private_name(&"a".repeat(120)).is_ok());

        let local = store
            .write_private(&sb.state, "Requests", "users.http", "GET http://a\n")
            .unwrap();
        assert!(local.starts_with(store.local.join("local/private/Requests")));
        assert_eq!(fs::read_to_string(&local).unwrap(), "GET http://a\n");

        let listed = store.list_private("Requests").unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].scope, Scope::Local);
        assert_eq!(listed[0].name, "users.http");

        let shared = store
            .move_private(&sb.state, "Requests", "users.http", Scope::Shared)
            .unwrap();
        assert!(shared.starts_with(store.shared.join("private/Requests")));
        assert!(!local.exists());
        assert_eq!(
            store.list_private("Requests").unwrap()[0].scope,
            Scope::Shared
        );

        assert!(
            store
                .new_private(&sb.state, "Requests", "Users.http")
                .is_err()
        );
        assert_eq!(fs::read_to_string(&shared).unwrap(), "GET http://a\n");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&shared, shared.with_file_name("link.http")).unwrap();
        assert_eq!(store.list_private("Requests").unwrap().len(), 1);

        let updated = store
            .write_private(&sb.state, "Requests", "users.http", "GET http://b\n")
            .unwrap();
        assert_eq!(updated, shared);
        assert_eq!(fs::read_to_string(&shared).unwrap(), "GET http://b\n");

        let back = store
            .move_private(&sb.state, "Requests", "users.http", Scope::Local)
            .unwrap();
        assert_eq!(back, local);
        assert!(!shared.exists());
        assert_eq!(
            store.list_private("Requests").unwrap()[0].scope,
            Scope::Local
        );
    }
}

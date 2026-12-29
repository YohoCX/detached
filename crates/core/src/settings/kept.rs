//! What is chosen for a repository, kept under the path of a checkout.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::git::discovery;
use crate::os::real as norm;

/// What `all` has for `repo`: first of this checkout, then of the main one of its repository.
pub fn kept<'a, T>(all: &'a BTreeMap<String, T>, repo: &Path) -> impl Iterator<Item = &'a T> {
    let real = norm(repo);
    let main = discovery::worktree_of(&real, &real.join(".git")).map(PathBuf::from);
    [Some(repo.to_owned()), main]
        .into_iter()
        .flatten()
        .filter_map(|path| at(all, &path))
}

/// What `all` has under `path`, however it is spelled there.
pub(super) fn at<'a, T>(all: &'a BTreeMap<String, T>, path: &Path) -> Option<&'a T> {
    path.to_str().and_then(|path| all.get(path)).or_else(|| {
        let path = norm(path);
        let same = |(k, _): &(&String, _)| norm(Path::new(k)) == path;
        all.iter().find(same).map(|(_, value)| value)
    })
}

/// Sets what `all` has under `path`, in place of what other spellings of it have.
pub(super) fn put<T>(all: &mut BTreeMap<String, T>, path: String, value: Option<T>) {
    let real = norm(Path::new(&path));
    all.retain(|k, _| norm(Path::new(k)) != real);
    if let Some(value) = value {
        all.insert(path, value);
    }
}

/// Gives `to` what `from` has, unless it has its own.
pub(super) fn copy<T: Clone>(all: &mut BTreeMap<String, T>, from: &str, to: &str) {
    if at(all, Path::new(to)).is_none()
        && let Some(value) = at(all, Path::new(from)).cloned()
    {
        all.insert(to.to_owned(), value);
    }
}

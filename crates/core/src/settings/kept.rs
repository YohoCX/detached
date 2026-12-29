//! What is chosen for a repository, kept under the path of a checkout.

use std::collections::BTreeMap;
use std::path::Path;

use super::repo_defaults::{checkouts, main_checkout, norm};

/// What `all` has for `repo`: first of this checkout, then of the main one of its repository.
pub fn kept<'a, T>(all: &'a BTreeMap<String, T>, repo: &Path) -> impl Iterator<Item = &'a T> {
    let mut found: Vec<_> = repo
        .to_str()
        .and_then(|repo| all.get(repo))
        .into_iter()
        .collect();
    if !all.is_empty() {
        let (own, main) = checkouts(repo);
        let real: Vec<_> = all.iter().map(|(k, v)| (norm(Path::new(k)), v)).collect();
        for at in [own, main] {
            found.extend(real.iter().find(|(k, _)| *k == at).map(|(_, v)| *v));
        }
    }
    found.into_iter()
}

/// The key for what is chosen from now on for the repository of `repo`, and those of `all` that
/// other checkouts and spellings of it have.
pub(super) fn keys<T>(all: &BTreeMap<String, T>, repo: String) -> (String, Vec<String>) {
    let main = main_checkout(Path::new(&repo));
    let key = match norm(Path::new(&repo)) == main {
        true => repo,
        false => main.to_string_lossy().into_owned(),
    };
    let of = |k: &&String| **k != key && main_checkout(Path::new(k)) == main;
    let others = all.keys().filter(of).cloned().collect();
    (key, others)
}

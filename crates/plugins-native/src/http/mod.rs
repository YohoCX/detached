//! Runs `.http` and `.rest` files (`detached-http`). Requests are sent by Detached, which alone knows the secrets.

mod fill;
mod form;
mod parse;
mod read;
mod run;
mod script;
mod server;
mod tools;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

type Values = BTreeMap<String, String>;

/// What scripts kept by `client.global.set`, by repository and environment.
#[derive(Default)]
struct State(BTreeMap<(PathBuf, String), Values>);

pub fn run() {
    server::serve(io::stdin().lock(), io::stdout().lock());
}

impl State {
    fn kept(&self, file: &Path, environment: &str) -> Values {
        let place = (repository(file), environment.to_owned());
        self.0.get(&place).cloned().unwrap_or_default()
    }

    fn keep(&mut self, file: &Path, environment: &str, values: Values) {
        let place = (repository(file), environment.to_owned());
        self.0.insert(place, values);
    }

    /// The names kept in any environment.
    fn names(&self, file: &Path) -> BTreeSet<&String> {
        let repository = repository(file);
        let kept = self.0.iter().filter(|((of, _), _)| *of == repository);
        kept.flat_map(|(_, values)| values.keys()).collect()
    }
}

/// The nearest `.git`; also for a private file, which lies inside of it.
fn git_dir(file: &Path) -> Option<PathBuf> {
    file.ancestors().find_map(|dir| {
        let inside = dir.file_name().is_some_and(|name| name == ".git");
        let git = if inside {
            dir.to_owned()
        } else {
            dir.join(".git")
        };
        git.exists().then_some(git)
    })
}

/// One for all worktrees of a repository and for its private files.
fn repository(file: &Path) -> PathBuf {
    let Some(git) = git_dir(file) else {
        return file.parent().unwrap_or(file).to_owned();
    };
    let linked = fs::read_to_string(&git).ok().and_then(|text| {
        let dir = git.with_file_name(text.strip_prefix("gitdir:")?.trim());
        let worktrees = dir.parent()?;
        worktrees
            .ends_with("worktrees")
            .then(|| worktrees.parent().map(Path::to_owned))?
    });
    let git = linked.unwrap_or(git);
    fs::canonicalize(&git).unwrap_or(git)
}

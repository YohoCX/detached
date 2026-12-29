use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::{Progress, cancelled, generation, hookless_cancel, saved_recipe, shell};
use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::locked_common;
use crate::git::runner::{Kind, out};
use crate::state::{AppState, Cancel};
use crate::{os, plugins, secrets};

pub(crate) struct Remove<'a> {
    pub force: bool,
    pub expected: Option<(&'a Path, &'a str)>,
    pub provider: Option<&'a plugins::Provider>,
    pub before_remove: Option<&'a dyn Fn() -> Result<()>>,
}

/// Runs the recipe's teardown in the linked worktree `path`, then removes it with hooks off, and
/// the empty managed folders; the branch stays. Changes, submodules and teardown failures require
/// `force`; git-ignored files do not. A lock always stops removal.
pub fn remove(
    state: &AppState,
    repo: &Path,
    path: &Path,
    force: bool,
    expected: Option<(&Path, &str)>,
    cancel: &Cancel,
    progress: Progress,
) -> Result<()> {
    remove_with_provider(
        state,
        repo,
        path,
        Remove {
            force,
            expected,
            provider: None,
            before_remove: None,
        },
        cancel,
        progress,
    )
}

pub(crate) fn remove_with_provider(
    state: &AppState,
    repo: &Path,
    path: &Path,
    opts: Remove<'_>,
    cancel: &Cancel,
    progress: Progress,
) -> Result<()> {
    let Remove {
        force,
        expected,
        provider,
        before_remove,
    } = opts;
    crate::knowledge::require_writable(state, repo)?;
    crate::knowledge::require_writable(state, path)?;
    cancelled(cancel)?;
    let env = state.env();
    let preview = cleanup_with_provider(state, repo, path, provider)?;
    let canonical = path.canonicalize()?;
    if expected
        .is_some_and(|(git, id)| git != preview.git_dir || generation(git).as_deref() != Some(id))
    {
        return Err(Error::Other(format!(
            "{} has a different worktree registration",
            path.display()
        )));
    }
    if preview.detached {
        return Err(Error::Other(format!(
            "{} has a detached HEAD. Check out a branch before removing it.",
            path.display()
        )));
    }
    if preview.locked {
        return Err(Error::Other(format!(
            "{} is locked; git worktree unlock frees it",
            path.display()
        )));
    }
    if !force && !preview.clean() {
        return Err(Error::DirtyWorktree(format!(
            "{} has changes, submodules or ignored repositories. Remove anyway discards them.",
            path.display()
        )));
    }
    let teardown = preview.teardown.and_then(|script| {
        if let Some(p) = &preview.provider {
            plugins::execute(state, p, plugins::Cmd::Teardown, path, None, cancel)?
                .success()
                .map(drop)
        } else if let Some(script) = script {
            shell(state, path, &script, cancel, progress)
        } else {
            Ok(())
        }
    });
    match teardown {
        Err(Error::Cancelled) => return Err(Error::Cancelled),
        Err(e) if !force || provider.is_some() => {
            return Err(Error::Other(format!("Teardown: {e}")));
        }
        Err(e) => progress(&format!("Teardown: {e}")),
        Ok(()) => {}
    }
    cancelled(cancel)?;
    if let Some(before) = before_remove {
        before()?;
    }
    state.leaving(&canonical);
    let to = path.to_string_lossy();
    let mut args = vec!["worktree", "remove"];
    args.extend(force.then_some("--force"));
    args.push(&to);
    // From the shared git dir: Windows cannot delete a folder that is git's cwd.
    locked_common(state, repo, || {
        let current = crate::git::git_dir(&env, path)?;
        if os::canonical(&current)? != preview.git_dir
            || expected.is_some_and(|(git, id)| generation(git).as_deref() != Some(id))
        {
            return Err(Error::Other(format!(
                "{} has a different worktree registration",
                path.display()
            )));
        }
        if out(&env, path, &["branch", "--show-current"], Kind::Read)?
            .trim()
            .is_empty()
        {
            return Err(Error::Other(format!(
                "{} has a detached HEAD. Check out a branch before removing it.",
                path.display()
            )));
        }
        match hookless_cancel(&env, &preview.common, &args, cancel) {
            Err(error) if matches!(preview.git_dir.try_exists(), Ok(false)) => {
                Err(Error::PartialWorktreeRemoval(format!(
                    "Git removed the worktree registration for {}; files may remain. Its branch was kept. {error}",
                    canonical.display()
                )))
            }
            result => result,
        }
    })?;
    if let Err(e) = secrets::clear_worktree(state, &canonical) {
        progress(&format!("Could not clear worktree overrides: {e}"));
    }
    let _ = crate::chat_index::archive_paths(state, &[path.to_path_buf(), os::real(&canonical)]);
    tidy(path);
    Ok(())
}

/// Removes the managed folders above `path` that are empty now.
fn tidy(path: &Path) {
    let above = path.ancestors().skip(1);
    if let Some(root) = above
        .clone()
        .find(|a| a.file_name() == Some(OsStr::new("worktrees")))
    {
        for dir in above.take_while(|d| *d != root) {
            if fs::remove_dir(dir).is_err() {
                break;
            }
        }
    }
}

#[derive(Debug, serde::Serialize, Deserialize)]
pub struct Cleanup {
    pub changes: usize,
    pub untracked: usize,
    pub ignored: Vec<String>,
    /// Ignored entries that are git repositories: a removal would delete their history.
    #[serde(default)]
    pub ignored_repos: Vec<String>,
    /// Files the recipe copied that are not as in the main checkout.
    #[serde(default)]
    pub edited: Vec<String>,
    pub submodules: bool,
    pub locked: bool,
    pub detached: bool,
    #[serde(with = "crate::error::result_message")]
    pub teardown: Result<Option<String>>,
    #[serde(skip)]
    provider: Option<plugins::Plugin>,
    #[serde(skip)]
    common: PathBuf,
    #[serde(skip)]
    git_dir: PathBuf,
}

impl Cleanup {
    pub fn clean(&self) -> bool {
        !self.locked
            && !self.detached
            && !self.submodules
            && self.ignored_repos.is_empty()
            && self.changes == 0
            && self.untracked == 0
    }

    /// What git ignores and goes with the worktree, in words; files first, as folders are made again
    /// more often.
    pub fn goes(&self) -> Option<String> {
        let ignored = self
            .ignored
            .iter()
            .filter(|e| !self.ignored_repos.contains(e));
        let (files, folders): (Vec<_>, Vec<_>) = ignored
            .map(String::as_str)
            .partition(|entry| !entry.ends_with('/'));
        let all = [files, folders].concat();
        let (n, more) = match all.len() {
            0 => return None,
            1 => ("1 ignored path".into(), ""),
            n => (format!("{n} ignored paths"), if n > 3 { ", …" } else { "" }),
        };
        let named = all[..all.len().min(3)].join(", ");
        Some(format!("{n} ({named}{more})"))
    }
}

pub fn cleanup(state: &AppState, repo: &Path, path: &Path) -> Result<Cleanup> {
    cleanup_with_provider(state, repo, path, None)
}

pub(crate) fn cleanup_with_provider(
    state: &AppState,
    repo: &Path,
    path: &Path,
    provider_id: Option<&plugins::Provider>,
) -> Result<Cleanup> {
    let env = state.env();
    let dirs = out(
        &env,
        path,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-dir",
            "--git-common-dir",
        ],
        Kind::Read,
    )?;
    let mut dirs = dirs.lines().map(Path::new);
    let (Some(git), Some(common)) = (dirs.next(), dirs.next()) else {
        return Err(Error::Other(format!(
            "{} is not a worktree",
            path.display()
        )));
    };
    if !path.join(".git").is_file() || git == common {
        return Err(Error::Other(format!(
            "{} is a main checkout",
            path.display()
        )));
    }
    let expected = crate::git::git_common_dir(&env, repo)?;
    if os::canonical(common)? != os::canonical(&expected)? {
        return Err(Error::Other(format!(
            "{} belongs to a different repository",
            path.display()
        )));
    }
    let status = out(
        &env,
        path,
        &[
            "status",
            "--porcelain",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=none",
            "--no-renames",
        ],
        Kind::Read,
    )?;
    let (untracked, changes): (Vec<_>, Vec<_>) = status
        .split_terminator('\0')
        .partition(|l| l.starts_with("?? "));
    let mut provider = None;
    let mut edited = vec![];
    let teardown = saved_recipe(state, repo, provider_id).map(|r| {
        edited = r.copies;
        edited.retain(|file| {
            let now = fs::read(path.join(file)).ok();
            now.is_some() && now != fs::read(repo.join(file)).ok()
        });
        provider = r.provider;
        r.teardown
    });
    let ignored = ignored_paths(&env, path)?;
    let ignored_repos = find_ignored_repos(path, &ignored);
    Ok(Cleanup {
        changes: changes.len(),
        untracked: untracked.len(),
        ignored,
        ignored_repos,
        edited,
        submodules: git.join("modules").is_dir(),
        locked: git.join("locked").exists(),
        detached: out(&env, path, &["branch", "--show-current"], Kind::Read)?
            .trim()
            .is_empty(),
        teardown,
        provider,
        common: common.into(),
        git_dir: os::canonical(git)?,
    })
}

fn ignored_paths(env: &Env, path: &Path) -> Result<Vec<String>> {
    let ignored = out(
        env,
        path,
        &[
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
        ],
        Kind::Read,
    )?;
    Ok(ignored.split_terminator('\0').map(String::from).collect())
}

fn find_ignored_repos(root: &Path, ignored: &[String]) -> Vec<String> {
    let mut stack: Vec<PathBuf> = ignored
        .iter()
        .map(|entry| entry.trim_end_matches('/'))
        .filter(|entry| !entry.is_empty())
        .map(|entry| root.join(entry))
        .filter(|dir| fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()))
        .collect();
    let mut repos = Vec::new();
    while let Some(dir) = stack.pop() {
        if dir
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|n| matches!(n, "node_modules" | "target" | ".git"))
        {
            continue;
        }
        if fs::symlink_metadata(dir.join(".git")).is_ok() {
            if let Ok(rel) = dir.strip_prefix(root) {
                let mut s = crate::git::files::slashed(&rel.to_string_lossy());
                if !s.ends_with('/') {
                    s.push('/');
                }
                repos.push(s);
            }
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(entry.path());
            }
        }
    }
    repos.sort();
    repos.dedup();
    repos
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::super::tests::{new, rm, sandbox, set_recipe};
    use super::cleanup;
    use crate::error::Error;

    #[test]
    fn a_locked_or_submodule_worktree_is_refused_before_its_teardown() {
        let (sb, repo) = sandbox();
        let torn = sb.path("torn");
        let teardown = format!("teardown = 'echo down> \"{}\"'\n", torn.display());
        set_recipe(&sb, &repo, &teardown);
        let path = new(&sb, &repo, "feat").unwrap();
        sb.git(&repo, &["worktree", "lock", &path.display().to_string()]);
        let error = rm(&sb, &repo, &path, true).unwrap_err().to_string();
        assert!(error.contains("is locked"), "{error}");
        sb.git(&repo, &["worktree", "unlock", &path.display().to_string()]);
        let git = sb.git(&path, &["rev-parse", "--path-format=absolute", "--git-dir"]);
        fs::create_dir(Path::new(&git).join("modules")).unwrap();
        let error = rm(&sb, &repo, &path, false).unwrap_err().to_string();
        assert!(error.contains("submodules"), "{error}");
        assert!(!torn.exists());
        rm(&sb, &path, &path, true).unwrap();
        assert!(torn.exists());
        assert!(!path.exists());
    }

    #[test]
    fn a_dirty_worktree_is_not_removed_without_force() {
        let (sb, repo) = sandbox();
        sb.git(&repo, &["config", "status.showUntrackedFiles", "no"]);
        let path = new(&sb, &repo, "feat").unwrap();
        fs::write(path.join("draft.txt"), "wip").unwrap();
        let error = rm(&sb, &repo, &path, false).unwrap_err().to_string();
        assert!(error.contains("has changes"), "{error}");
        assert!(path.join("draft.txt").exists());
        rm(&sb, &repo, &path, true).unwrap();
        assert!(!path.exists());
        assert_eq!(sb.git(&repo, &["branch", "--list", "feat"]), "feat");
    }

    #[test]
    fn nested_ignored_repo_at_depth_three_blocks_worktree_removal() {
        let (sb, repo) = sandbox();
        sb.commit(&repo, ".gitignore", "ignored/\n", "ignore");
        let path = new(&sb, &repo, "feat").unwrap();

        let nested = path.join("ignored").join("a").join("b").join("subrepo");
        fs::create_dir_all(&nested).unwrap();
        sb.git(&nested, &["init", "-q"]);
        fs::create_dir_all(
            path.join("ignored")
                .join("node_modules")
                .join("pkg")
                .join(".git"),
        )
        .unwrap();
        fs::create_dir_all(path.join("ignored").join("target").join("dep").join(".git")).unwrap();

        let preview = cleanup(&sb.state, &repo, &path).unwrap();
        assert_eq!(preview.ignored_repos, ["ignored/a/b/subrepo/"]);
        assert!(!preview.clean());

        let err = rm(&sb, &repo, &path, false).unwrap_err();
        assert!(matches!(err, Error::DirtyWorktree(_)), "{err:?}");
        assert!(err.to_string().contains("ignored repositories"), "{err}");
        assert!(nested.join(".git").exists());

        fs::remove_dir_all(&nested).unwrap();
        let after = cleanup(&sb.state, &repo, &path).unwrap();
        assert!(after.ignored_repos.is_empty(), "{:?}", after.ignored_repos);
        assert!(after.clean());
    }
}

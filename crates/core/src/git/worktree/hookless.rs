use std::path::Path;

use crate::env::Env;
use crate::error::Result;
use crate::git::remotes::lfs_cred;
use crate::git::runner::{Kind, Opts, run};
use crate::state::{AppState, Cancel};

/// Runs git with `core.hooksPath` at an empty folder, so no hook of the repo or a branch runs.
pub(crate) fn hookless(env: &Env, repo: &Path, args: &[&str]) -> Result<()> {
    hookless_with(env, repo, args, Opts::default())
}

/// `hookless` stopped when `cancel` is set.
pub(crate) fn hookless_cancel(
    env: &Env,
    repo: &Path,
    args: &[&str],
    cancel: &Cancel,
) -> Result<()> {
    let opts = Opts {
        cancel: Some(cancel),
        ..Default::default()
    };
    hookless_with(env, repo, args, opts)
}

/// `hookless` for a call that checks out `target`, whose LFS files may need the account's token.
pub(crate) fn hookless_checkout(
    state: &AppState,
    repo: &Path,
    args: &[&str],
    target: &str,
    cancel: &Cancel,
) -> Result<()> {
    let cred = lfs_cred(state, repo, target)?;
    let opts = Opts {
        cred: cred.as_ref(),
        cancel: Some(cancel),
        ..Default::default()
    };
    hookless_with(&state.env(), repo, args, opts)
}

pub(crate) fn hookless_with(env: &Env, repo: &Path, args: &[&str], opts: Opts) -> Result<()> {
    let none = tempfile::tempdir()?;
    let hooks = format!("core.hooksPath={}", none.path().display());
    let args = [&["-c", &hooks][..], args].concat();
    run(env, repo, &args, Kind::Write, opts)?.ok().map(drop)
}

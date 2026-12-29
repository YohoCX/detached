use std::path::Path;

use crate::env::Env;
use crate::error::Result;
use crate::git::remotes::lfs_cred;
use crate::git::runner::{Cred, Kind, Opts, run};
use crate::state::AppState;

/// Runs git with `core.hooksPath` at an empty folder, so no hook of the repo or a branch runs.
pub(crate) fn hookless(env: &Env, repo: &Path, args: &[&str]) -> Result<()> {
    hookless_with(env, repo, args, None)
}

/// `hookless` for a call that checks out `target`, whose LFS files may need the account's token.
pub(crate) fn hookless_checkout(
    state: &AppState,
    repo: &Path,
    args: &[&str],
    target: &str,
) -> Result<()> {
    hookless_with(&state.env(), repo, args, lfs_cred(state, repo, target)?)
}

fn hookless_with(env: &Env, repo: &Path, args: &[&str], cred: Option<Cred>) -> Result<()> {
    let none = tempfile::tempdir()?;
    let hooks = format!("core.hooksPath={}", none.path().display());
    let args = [&["-c", &hooks][..], args].concat();
    let opts = Opts {
        cred: cred.as_ref(),
        ..Default::default()
    };
    run(env, repo, &args, Kind::Write, opts)?.ok().map(drop)
}

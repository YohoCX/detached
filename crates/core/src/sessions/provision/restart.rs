//! A mission's branch with no work of its own yet starts again from another place.

use super::*;
use crate::git::arg;
use crate::git::remotes::lfs_cred;
use crate::git::runner::{Kind, Opts, out, run};

/// The member as it is while its worktree moves to `base`: provisioning goes on from there.
pub(super) fn plan(
    core: &AppState,
    ws: &str,
    set: &Workset,
    at: usize,
    base: &str,
) -> Result<Member> {
    let member = &set.members[at];
    let refuse = |why: &str| Err(Error::Other(format!("{}: {why}", member.path)));
    let branch = member.branch.as_deref().unwrap_or_default();
    let (env, tree) = (core.env(), Path::new(&member.path));
    if out(&env, tree, &["branch", "--show-current"], Kind::Read)?.trim() != branch {
        return refuse("another branch is checked out in it");
    }
    let changed = ["status", "--porcelain", "--untracked-files=no"];
    if !out(&env, tree, &changed, Kind::Read)?.trim().is_empty() {
        return refuse("commit its changes or put them away first");
    }
    let own = [
        "rev-list",
        "--count",
        "HEAD",
        "--not",
        &format!("--exclude={branch}"),
        "--branches",
        &format!("--exclude=*/{branch}"),
        "--remotes",
    ];
    if out(&env, tree, &own, Kind::Read)?.trim() != "0" {
        return refuse("its branch has commits of its own, start another one");
    }
    let tasks = tasks::list(core, ws, &set.id)?;
    if tasks.running().next().is_some() {
        return refuse("a task of the mission is running");
    }
    let repo = Path::new(&member.repo);
    worktree::sha(&env, repo, arg(base)?)?;
    let mut steps = member.steps.clone();
    steps.push(format!("Starts again from {base}").into());
    Ok(Member {
        steps,
        base: Some(base.into()),
        comparison_base: Some(comparison_base(core, repo, Some(base), Ok(None))),
        base_sha: String::new(),
        stage: Stage::Adding,
        ..member.clone()
    })
}

/// Git refuses when a file it does not track is in the way.
pub(super) fn switch(core: &AppState, member: &Member) -> Result<Option<String>> {
    let (Some(branch), Some(base)) = (&member.branch, &member.base) else {
        return Ok(None);
    };
    let env = core.env();
    let to = worktree::sha(&env, Path::new(&member.repo), base)?;
    let head = to.trim().to_owned();
    let args = ["switch", "--no-track", "-C", branch, &head];
    let tree = Path::new(&member.path);
    let cred = lfs_cred(core, tree, &head)?;
    let opts = Opts {
        cred: cred.as_ref(),
        ..Default::default()
    };
    run(&env, tree, &args, Kind::Write, opts)?.ok()?;
    Ok(Some(head))
}

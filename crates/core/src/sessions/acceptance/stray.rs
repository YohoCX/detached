//! A checkout that stands on no branch, and whether a mission has commits of its own.

use std::path::Path;

use crate::env::Env;
use crate::git::runner::{Kind, out};
use crate::git::status;

/// The commit of a checkout on no branch, and whether nothing in it is uncommitted.
pub(super) fn on_no_branch(env: &Env, checkout: &Path) -> Option<(String, bool)> {
    let st = status::summary(env, checkout).ok()?;
    let stray = st.branch.is_none() && st.in_progress.is_none();
    Some((st.head.filter(|_| stray)?, st.changes.is_empty()))
}

pub(super) fn on_a_branch(env: &Env, repo: &Path, sha: &str) -> bool {
    let args = ["for-each-ref", "--count=1", "--contains", sha];
    let places = ["refs/heads", "refs/remotes"];
    out(env, repo, &[&args[..], &places].concat(), Kind::Read).is_ok_and(|refs| !refs.is_empty())
}

/// Whether `checkout` ever got commits of its own, or of another branch than `target`.
pub(super) fn worked(env: &Env, checkout: &Path, target: Option<&str>) -> bool {
    let own = |line: &str| {
        let mut words = line.split([' ', ':']);
        match words.next() {
            Some("commit" | "cherry-pick" | "revert" | "am") => true,
            Some("merge") => words.next().is_some_and(|from| {
                !from.starts_with("origin/") && from != "@{u}" && Some(from) != target
            }),
            _ => false,
        }
    };
    let args = ["log", "-g", "--format=%gs", "HEAD"];
    out(env, checkout, &args, Kind::Read).is_ok_and(|log| log.lines().any(own))
}

/// `worked`, of a worktree of `repo`.
pub fn has_work(env: &Env, repo: &Path, worktree: &Path) -> bool {
    let target = ["symbolic-ref", "-q", "--short", "HEAD"];
    let target = out(env, repo, &target, Kind::Read);
    worked(env, worktree, target.ok().as_deref().map(str::trim))
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::super::{Merge, review};

    #[test]
    fn a_checkout_on_no_branch_is_judged_by_its_commit() {
        let (sb, ws, set, repo, tree) = fixture();
        let look = || review(&sb.state, &ws, &set).pop().unwrap();
        let is = |merge: Merge, loose: bool| {
            let row = look();
            assert_eq!((row.merge, row.loose), (Ok(merge), loose));
        };
        sb.git(&tree, &["checkout", "-q", "--detach"]);
        is(Merge::NoCommits, false);

        let others = sb.commit(&repo, "others", "one", "others");
        sb.git(&repo, &["push", "-q", "origin", "main"]);
        sb.git(&tree, &["reset", "-q", "--hard", &others]);
        is(Merge::NoCommits, false);

        std::fs::write(tree.join("mine"), "text").unwrap();
        assert!(look().loose, "its file is not committed");
        let mine = sb.commit(&tree, "mine", "one", "mine");
        let row = look();
        assert!(
            row.loose && row.merge.is_err(),
            "its commit is on no branch"
        );
        sb.git(&repo, &["branch", "kept", &mine]);
        assert!(!look().loose);

        sb.git(&repo, &["push", "-q", "origin", "kept:main"]);
        is(Merge::AlreadyMerged, false);
        assert!(look().merged);
    }

    #[test]
    fn a_branch_that_only_took_in_its_target_has_no_commits() {
        let (sb, ws, set, repo, tree) = fixture();
        sb.commit(&repo, "others", "one", "others");
        sb.git(&tree, &["merge", "-q", "main"]);
        assert_eq!(review(&sb.state, &ws, &set)[0].merge, Ok(Merge::NoCommits));
    }
}

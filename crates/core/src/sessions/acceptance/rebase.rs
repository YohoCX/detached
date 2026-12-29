use std::path::Path;

use super::ancestor;
use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::runner::{Kind, Opts, out};
use crate::git::worktree;
use crate::state::Cancel;

/// The commit `source` becomes on top of `head`, made in a worktree of its own.
pub(super) fn prepare(
    env: &Env,
    repo: &Path,
    source: &str,
    head: &str,
    cancel: &Cancel,
) -> Result<String> {
    let tmp = tempfile::tempdir()?;
    let path = tmp
        .path()
        .to_str()
        .ok_or_else(|| Error::Other("Invalid temporary worktree path.".into()))?;
    if let Err(error) = worktree::hookless_cancel(
        env,
        repo,
        &["worktree", "add", "--detach", "-q", "--", path, source],
        cancel,
    ) {
        worktree::cancelled(cancel)?;
        return Err(error);
    }
    let result = (|| {
        worktree::cancelled(cancel)?;
        if let Err(error) = worktree::hookless_with(
            env,
            tmp.path(),
            &[
                "-c",
                "rerere.enabled=false",
                "-c",
                "notes.rewrite.rebase=false",
                // Not `--no-update-refs`, which git before 2.38 refuses.
                "-c",
                "rebase.updateRefs=false",
                "rebase",
                "--no-autosquash",
                "--no-autostash",
                "--no-gpg-sign",
                "--rebase-merges",
                "--no-fork-point",
                head,
            ],
            Opts {
                cancel: Some(cancel),
                ..Opts::default()
            },
        ) {
            worktree::cancelled(cancel)?;
            let conflicts = out(
                env,
                tmp.path(),
                &["diff", "--name-only", "--diff-filter=U"],
                Kind::Read,
            )?;
            if conflicts.is_empty() {
                return Err(error);
            }
            return Err(Error::Other(format!(
                "Rebase conflict in {}. Resolve it on the session branch and review again.",
                conflicts.lines().collect::<Vec<_>>().join(", ")
            )));
        }
        let sha = worktree::sha(env, tmp.path(), "HEAD")?;
        if !ancestor(env, repo, head, &sha)? {
            return Err(Error::Other(
                "Rebased commits do not extend the reviewed target.".into(),
            ));
        }
        Ok(sha)
    })();
    if let Err(cleanup) =
        worktree::hookless(env, repo, &["worktree", "remove", "--force", "--", path])
    {
        crate::logger::again(
            "acceptance",
            format!("Could not remove temporary rebase worktree {path}: {cleanup}"),
        );
    }
    result
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::Ordering;
    use std::thread;

    use super::*;
    use crate::git::testutil::Sandbox;

    fn fake_git(sb: &Sandbox, name: &str, body: &str) -> Env {
        let mut env = sb.state.env();
        let wrapper = sb.path(name);
        let script = format!(
            "#!/bin/sh\nREAL='{}'\n{body}\nexec \"$REAL\" \"$@\"\n",
            env.git.display()
        );
        std::fs::write(&wrapper, script).unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        env.git = wrapper;
        env
    }

    #[test]
    fn prepare_honours_cancel_and_never_masks_its_result_with_cleanup() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let base = sb.git(&repo, &["rev-parse", "HEAD"]);
        let main_sha = sb.commit(&repo, "main.txt", "main\n", "main");
        sb.git(&repo, &["checkout", "-qb", "topic", &base]);
        let topic_sha = sb.commit(&repo, "topic.txt", "topic\n", "topic");
        sb.git(&repo, &["checkout", "-qb", "conflict", &base]);
        let conflict_sha = sb.commit(&repo, "main.txt", "conflict\n", "conflict");
        sb.git(&repo, &["checkout", "-q", "main"]);

        let started = sb.path("rebase-started");
        let finished = sb.path("rebase-finished");
        let slow = fake_git(
            &sb,
            "slow-git",
            &format!(
                "case \" $* \" in\n\
                 *\" rebase \"*)\n\
                   trap 'exit 143' TERM\n\
                   : > '{0}.tmp' && mv '{0}.tmp' '{0}'\n\
                   sleep 5 &\n\
                   wait $!\n\
                   : > '{1}'\n\
                   ;;\n\
                 esac",
                started.display(),
                finished.display()
            ),
        );
        let cancel = Cancel::default();
        let (c, s) = (cancel.clone(), started.clone());
        let stopper = thread::spawn(move || {
            crate::testutil::eventually("rebase started", || s.exists());
            c.store(true, Ordering::SeqCst);
        });
        let cancelled = prepare(&slow, &repo, &topic_sha, &main_sha, &cancel);
        stopper.join().unwrap();
        assert!(matches!(cancelled, Err(Error::Cancelled)), "{cancelled:?}");
        assert!(
            !finished.exists(),
            "git rebase ran to completion despite cancel"
        );

        let add_started = sb.path("add-started");
        let add_finished = sb.path("add-finished");
        let slow_add = fake_git(
            &sb,
            "slow-add-git",
            &format!(
                "case \" $* \" in\n\
                 *\" worktree add \"*)\n\
                   trap 'exit 143' TERM\n\
                   : > '{0}.tmp' && mv '{0}.tmp' '{0}'\n\
                   sleep 5 &\n\
                   wait $!\n\
                   : > '{1}'\n\
                   ;;\n\
                 esac",
                add_started.display(),
                add_finished.display()
            ),
        );
        let cancel = Cancel::default();
        let (c, s) = (cancel.clone(), add_started.clone());
        let stopper = thread::spawn(move || {
            crate::testutil::eventually("worktree add started", || s.exists());
            c.store(true, Ordering::SeqCst);
        });
        let cancelled = prepare(&slow_add, &repo, &topic_sha, &main_sha, &cancel);
        stopper.join().unwrap();
        assert!(matches!(cancelled, Err(Error::Cancelled)), "{cancelled:?}");
        assert!(
            !add_finished.exists(),
            "git worktree add ran to completion despite cancel"
        );

        let broken_cleanup = fake_git(
            &sb,
            "broken-cleanup-git",
            "case \" $* \" in\n\
             *\" worktree remove \"*) echo 'fake cleanup failure' >&2; exit 1 ;;\n\
             esac",
        );
        let sha = prepare(
            &broken_cleanup,
            &repo,
            &topic_sha,
            &main_sha,
            &Cancel::default(),
        )
        .expect("cleanup error must not hide a good rebase");
        assert!(ancestor(&sb.state.env(), &repo, &main_sha, &sha).unwrap());

        let err = prepare(
            &broken_cleanup,
            &repo,
            &conflict_sha,
            &main_sha,
            &Cancel::default(),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("Rebase conflict in main.txt."), "{err}");
        sb.git(&repo, &["worktree", "prune"]);
    }
}

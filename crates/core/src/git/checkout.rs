//! Smart checkout: when local changes block a switch, they are stashed, carried over and the stash
//! dropped, or kept when it does not apply; git runs by `runner`'s rules.

use std::path::Path;

use crate::env::Env;
use crate::error::Result;
use crate::git::remotes::lfs_cred;
use crate::git::runner::{Kind, Opts, Output, out, run};
use crate::git::{arg, locked};
use crate::state::AppState;
use crate::types::{CheckoutResult, CheckoutTarget};

const OVERWRITTEN: &str = "your local changes to the following files would be overwritten";

pub fn checkout(state: &AppState, repo: &Path, target: &CheckoutTarget) -> Result<CheckoutResult> {
    crate::knowledge::require_writable(state, repo)?;
    locked(state, repo, || {
        let env = state.env();
        let before = head(&env, repo)?;
        let mut r = smart(state, repo, target, &before)?;
        if let Some(left) = left_behind(&env, repo, &before) {
            match &mut r {
                CheckoutResult::Switched { warning } | CheckoutResult::Carried { warning } => {
                    *warning = Some(left + warning.as_deref().unwrap_or_default());
                }
                CheckoutResult::StashKept { error, .. } => error.insert_str(0, &left),
                CheckoutResult::Refused { .. } => {}
            }
        }
        Ok(r)
    })
}

/// The branch HEAD is on, or its commit.
fn head(env: &Env, repo: &Path) -> Result<String> {
    let read = |args: &[&str]| run(env, repo, args, Kind::Read, Opts::default());
    let mut o = read(&["symbolic-ref", "-q", "HEAD"])?;
    if o.code != 0 {
        o = read(&["rev-parse", "HEAD"])?;
    }
    Ok(o.text().trim().into())
}

/// Says which commits a switch away from the detached `before` left on no branch.
fn left_behind(env: &Env, repo: &Path, before: &str) -> Option<String> {
    if before.starts_with("refs/") {
        return None;
    }
    let args = [
        "rev-list",
        "--count",
        before,
        "--not",
        "HEAD",
        "--branches",
        "--remotes",
        "--tags",
    ];
    let n = out(env, repo, &args, Kind::Read).ok()?;
    let (are, it) = match n.trim() {
        "0" => return None,
        "1" => ("commit is", "it"),
        _ => ("commits are", "them"),
    };
    Some(format!(
        "{} {are} on no branch now, the last is {}. Make a branch from it to keep {it}.\n",
        n.trim(),
        before.get(..10)?
    ))
}

fn smart(
    state: &AppState,
    repo: &Path,
    target: &CheckoutTarget,
    before: &str,
) -> Result<CheckoutResult> {
    let env = state.env();
    let read = |args: &[&str]| -> Result<String> {
        let o = run(&env, repo, args, Kind::Read, Opts::default())?;
        Ok(o.text().trim().to_string())
    };
    // `want` is what `head` returns once the switch is done.
    let (to, flag, want) = match target {
        CheckoutTarget::Local { name } => (arg(name)?.into(), None, format!("refs/heads/{name}")),
        CheckoutTarget::Remote { remote, name } => (
            format!("{}/{}", arg(remote)?, arg(name)?),
            Some("--track"),
            format!("refs/heads/{name}"),
        ),
        CheckoutTarget::Rev { sha } => (
            arg(sha)?.to_string(),
            Some("--detach"),
            read(&["rev-parse", "-q", "--verify", &format!("{sha}^{{commit}}")])?,
        ),
    };
    let args: Vec<&str> = ["switch"].into_iter().chain(flag).chain([&*to]).collect();
    let cred = lfs_cred(state, repo, &to)?;
    // A failing post-checkout hook makes switch exit non-zero after HEAD has moved.
    let switch = || -> Result<(bool, Output)> {
        let opts = Opts {
            cred: cred.as_ref(),
            ..Default::default()
        };
        let o = run(&env, repo, &args, Kind::Write, opts)?;
        Ok((
            o.code == 0 || (before != want && head(&env, repo)? == want),
            o,
        ))
    };
    let warning = |o: Output| (o.code != 0).then_some(o.stderr);

    let (done, first) = switch()?;
    if done {
        return Ok(CheckoutResult::Switched {
            warning: warning(first),
        });
    }
    if !first.stderr.to_lowercase().contains(OVERWRITTEN) {
        return Ok(CheckoutResult::Refused {
            error: first.stderr,
        });
    }

    let from = match before.strip_prefix("refs/heads/") {
        Some(b) => b.to_string(),
        None => out(&env, repo, &["rev-parse", "--short", "HEAD"], Kind::Read)?
            .trim()
            .into(),
    };
    let message = format!("detached: {from} -> {to} {}", now());
    let old = stash_ref(&env, repo)?;
    let push = ["stash", "push", "--include-untracked", "-m", &message];
    let pushed = run(&env, repo, &push, Kind::Write, Opts::default());
    let Some(id) = stash_ref(&env, repo)?.filter(|id| Some(id) != old.as_ref()) else {
        pushed?;
        return Ok(CheckoutResult::Refused {
            error: first.stderr,
        });
    };
    // The changes are only in the stash now, so whatever fails names it.
    let carried = pushed.and_then(|_| {
        let (done, second) = switch()?;
        carry(&env, repo, (&id, &message), done, second)
    });
    Ok(carried.unwrap_or_else(|e| CheckoutResult::StashKept {
        on_original_branch: head(&env, repo).map_or(true, |head| head == before),
        stash: id,
        stash_message: message,
        conflicts: vec![],
        error: e.to_string(),
    }))
}

/// Re-applies the stash on the target, or back on the original branch when the switch failed.
fn carry(
    env: &Env,
    repo: &Path,
    (id, message): (&str, &str),
    done: bool,
    switched: Output,
) -> Result<CheckoutResult> {
    let applied = apply(env, repo, id)?;
    if applied.code == 0 {
        let left = drop_stash(env, repo, id)
            .err()
            .map(|e| format!("The stash \"{message}\" stays too: {e}\n"))
            .unwrap_or_default();
        let told = left
            + if switched.code == 0 {
                ""
            } else {
                &switched.stderr
            };
        return Ok(if done {
            CheckoutResult::Carried {
                warning: Some(told).filter(|t| !t.is_empty()),
            }
        } else {
            CheckoutResult::Refused { error: told }
        });
    }
    let unmerged = out(
        env,
        repo,
        &["diff", "--name-only", "--diff-filter=U", "-z"],
        Kind::Read,
    )?;
    // The merge's CONFLICT lines go to stdout.
    let apply_error = applied.text() + &applied.stderr;
    Ok(CheckoutResult::StashKept {
        stash: id.into(),
        stash_message: message.into(),
        conflicts: unmerged
            .split('\0')
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect(),
        on_original_branch: !done,
        error: if done {
            apply_error
        } else {
            switched.stderr + &apply_error
        },
    })
}

fn stash_ref(env: &Env, repo: &Path) -> Result<Option<String>> {
    let o = run(
        env,
        repo,
        &["rev-parse", "-q", "--verify", "refs/stash"],
        Kind::Read,
        Opts::default(),
    )?;
    Ok((o.code == 0).then(|| o.text().trim().to_string()))
}

fn apply(env: &Env, repo: &Path, id: &str) -> Result<Output> {
    let o = run(
        env,
        repo,
        &["stash", "apply", "--index", id],
        Kind::Write,
        Opts::default(),
    )?;
    if o.code != 0 && o.stderr.to_lowercase().contains("conflicts in index") {
        return run(
            env,
            repo,
            &["stash", "apply", id],
            Kind::Write,
            Opts::default(),
        );
    }
    Ok(o)
}

/// Drops by id: another stash may have been pushed on top meanwhile.
fn drop_stash(env: &Env, repo: &Path, id: &str) -> Result<()> {
    let list = out(env, repo, &["stash", "list", "--format=%H"], Kind::Read)?;
    if let Some(n) = list.lines().position(|h| h == id) {
        out(
            env,
            repo,
            &["stash", "drop", "-q", &format!("stash@{{{n}}}")],
            Kind::Write,
        )?;
    }
    Ok(())
}

fn now() -> String {
    let tm = crate::os::local(crate::os::now());
    format!(
        "{}-{:02}-{:02} {:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;
    use crate::types::CheckoutResult::*;
    use std::path::PathBuf;

    fn lines(first: &str, last: &str) -> String {
        format!("{first}\n2\n3\n4\n5\n6\n7\n8\n9\n{last}\n")
    }

    /// `work` on main with `f` = `on_main`; branch `other` has `f` = `on_other`.
    fn setup(sb: &Sandbox, on_main: &str, on_other: &str) -> PathBuf {
        let work = sb.clone_pair("work");
        sb.commit(&work, "f", on_main, "main f");
        sb.git(&work, &["switch", "-qc", "other"]);
        sb.commit(&work, "f", on_other, "other f");
        sb.git(&work, &["switch", "-q", "main"]);
        work
    }

    fn go(sb: &Sandbox, repo: &Path, name: &str) -> CheckoutResult {
        checkout(
            &sb.state,
            repo,
            &CheckoutTarget::Local { name: name.into() },
        )
        .unwrap()
    }

    fn branch(sb: &Sandbox, repo: &Path) -> String {
        sb.git(repo, &["branch", "--show-current"])
    }

    fn stashes(sb: &Sandbox, repo: &Path) -> String {
        sb.git(repo, &["stash", "list", "--format=%s"])
    }

    fn read(repo: &Path, f: &str) -> String {
        std::fs::read_to_string(repo.join(f)).unwrap()
    }

    #[test]
    fn plain_switch_lets_git_carry_compatible_changes() {
        let sb = Sandbox::new();
        let work = setup(&sb, "a\n", "b\n");
        std::fs::write(work.join("loose"), "x\n").unwrap();
        assert_eq!(go(&sb, &work, "other"), Switched { warning: None });
        assert_eq!(
            (branch(&sb, &work), read(&work, "loose")),
            ("other".into(), "x\n".into())
        );
    }

    #[test]
    fn stashes_switches_and_reapplies() {
        let sb = Sandbox::new();
        let work = setup(&sb, &lines("1", "10"), &lines("1", "ten"));
        std::fs::write(work.join("f"), lines("one", "10")).unwrap();
        std::fs::write(work.join("untracked"), "u\n").unwrap();
        assert_eq!(go(&sb, &work, "other"), Carried { warning: None });
        assert_eq!(branch(&sb, &work), "other");
        assert_eq!(read(&work, "f"), lines("one", "ten"));
        assert_eq!(read(&work, "untracked"), "u\n");
        assert_eq!(stashes(&sb, &work), "");
    }

    #[test]
    fn retries_without_index_on_conflicts_in_index() {
        let sb = Sandbox::new();
        let work = setup(&sb, &lines("1", "10"), &lines("1", "ten"));
        sb.git(&work, &["switch", "-q", "other"]);
        sb.commit(&work, "n", "same\n", "n");
        sb.git(&work, &["switch", "-q", "main"]);
        std::fs::write(work.join("f"), lines("one", "10")).unwrap();
        std::fs::write(work.join("n"), "same\n").unwrap();
        sb.git(&work, &["add", "n"]);
        // `stash apply --index` fails with "n: already exists in index ... conflicts in index".
        assert_eq!(go(&sb, &work, "other"), Carried { warning: None });
        assert_eq!(read(&work, "f"), lines("one", "ten"));
        assert_eq!(stashes(&sb, &work), "");
    }

    #[test]
    fn keeps_the_stash_when_it_conflicts_on_the_target() {
        let sb = Sandbox::new();
        let work = setup(&sb, "a\n", "b\n");
        std::fs::write(work.join("f"), "staged\n").unwrap();
        sb.git(&work, &["add", "f"]);
        let StashKept {
            stash,
            stash_message,
            conflicts,
            on_original_branch,
            error,
        } = go(&sb, &work, "other")
        else {
            panic!("expected StashKept");
        };
        assert_eq!(
            (conflicts, on_original_branch),
            (vec!["f".to_string()], false)
        );
        assert!(error.contains("CONFLICT"), "{error}");
        assert!(
            stash_message.starts_with("detached: main -> other "),
            "{stash_message}"
        );
        assert_eq!(sb.git(&work, &["rev-parse", "refs/stash"]), stash);
        assert_eq!(branch(&sb, &work), "other");
    }

    #[test]
    fn drops_its_own_stash_when_another_is_pushed_in_between() {
        let sb = Sandbox::new();
        let work = setup(&sb, &lines("1", "10"), &lines("1", "ten"));
        let marker = sb.path("marker");
        let body = format!(
            "[ -e '{m}' ] && exit 0\ntouch '{m}'\necho x > unrelated\ngit stash push -q -u -m unrelated -- unrelated",
            m = crate::testutil::sh_path(&marker)
        );
        sb.hook(&work, "post-checkout", &body);
        std::fs::write(work.join("f"), lines("one", "10")).unwrap();
        assert_eq!(go(&sb, &work, "other"), Carried { warning: None });
        assert_eq!(stashes(&sb, &work), "On other: unrelated");
        assert_eq!(read(&work, "f"), lines("one", "ten"));
    }

    #[test]
    fn nothing_to_stash_reports_the_original_error() {
        let sb = Sandbox::new();
        let work = setup(&sb, "a\n", "b\n");
        // Invisible to stash, yet git refuses to overwrite it.
        sb.git(&work, &["update-index", "--skip-worktree", "f"]);
        std::fs::write(work.join("f"), "local\n").unwrap();
        let Refused { error } = go(&sb, &work, "other") else {
            panic!()
        };
        assert!(error.to_lowercase().contains(OVERWRITTEN), "{error}");
        assert_eq!(branch(&sb, &work), "main");
        assert_eq!(stash_ref(&sb.state.env(), &work).unwrap(), None);
    }

    #[test]
    fn failed_second_switch_restores_changes_on_the_original_branch() {
        let sb = Sandbox::new();
        let work = setup(&sb, "a\n", "b\n");
        // Once the stash exists, check `other` out in another worktree, so the next switch refuses.
        let body = format!(
            "git rev-parse -q --verify refs/stash >/dev/null || exit 0\n[ -e '{m}' ] && exit 0\ntouch '{m}'\n\
             unset GIT_INDEX_FILE GIT_DIR GIT_WORK_TREE\ngit worktree add -q '{wt}' other >/dev/null 2>&1",
            m = crate::testutil::sh_path(&sb.path("marker")),
            wt = crate::testutil::sh_path(&sb.path("wt"))
        );
        sb.hook(&work, "post-index-change", &body);
        std::fs::write(work.join("f"), "local\n").unwrap();
        std::fs::write(work.join("untracked"), "u\n").unwrap();
        let Refused { error } = go(&sb, &work, "other") else {
            panic!()
        };
        // Git before 2.42 says "already checked out".
        assert!(
            error.contains("already used by worktree") || error.contains("already checked out"),
            "{error}"
        );
        assert_eq!(branch(&sb, &work), "main");
        assert_eq!(
            (read(&work, "f"), read(&work, "untracked")),
            ("local\n".into(), "u\n".into())
        );
        assert_eq!(stashes(&sb, &work), "");
    }

    #[test]
    fn leaving_commits_on_no_branch_is_said() {
        let sb = Sandbox::new();
        let work = setup(&sb, "a\n", "b\n");
        let sha = sb.git(&work, &["rev-parse", "HEAD"]);
        let target = CheckoutTarget::Rev { sha };
        checkout(&sb.state, &work, &target).unwrap();
        assert_eq!(go(&sb, &work, "main"), Switched { warning: None });
        checkout(&sb.state, &work, &target).unwrap();
        sb.commit(&work, "f", "mine\n", "mine");
        let mine = sb.git(&work, &["rev-parse", "HEAD"]);
        let Switched { warning: Some(w) } = go(&sb, &work, "main") else {
            panic!("the commit was left without a word")
        };
        assert!(w.starts_with("1 commit ") && w.contains(&mine[..10]), "{w}");
    }

    #[test]
    fn a_stash_is_named_when_git_fails_after_it() {
        let sb = Sandbox::new();
        let work = setup(&sb, "a\n", "b\n");
        // After the switch git cannot read the repository.
        let body = "echo broken > \"$(git rev-parse --git-dir)/HEAD\"";
        sb.hook(&work, "post-checkout", body);
        std::fs::write(work.join("f"), "local\n").unwrap();
        let target = CheckoutTarget::Local {
            name: "other".into(),
        };
        let r = checkout(&sb.state, &work, &target);
        std::fs::write(work.join(".git/HEAD"), "ref: refs/heads/other\n").unwrap();
        let stash = sb.git(&work, &["rev-parse", "refs/stash"]);
        assert!(
            matches!(&r, Ok(StashKept { stash: s, .. }) if *s == stash),
            "{r:?}"
        );
        assert_eq!(sb.git(&work, &["show", "refs/stash:f"]), "local");
    }

    #[test]
    fn failing_post_checkout_hook_still_counts_as_switched() {
        let sb = Sandbox::new();
        let work = setup(&sb, "a\n", "b\n");
        sb.hook(&work, "post-checkout", "echo hook says no >&2\nexit 1");
        let Switched { warning: Some(w) } = go(&sb, &work, "other") else {
            panic!()
        };
        assert!(w.contains("hook says no"), "{w}");
        assert_eq!(branch(&sb, &work), "other");
    }

    #[test]
    fn untracked_overwrite_and_unknown_branch_are_refused_as_is() {
        let sb = Sandbox::new();
        let work = setup(&sb, "a\n", "b\n");
        sb.git(&work, &["switch", "-q", "other"]);
        sb.commit(&work, "n", "theirs\n", "n");
        sb.git(&work, &["switch", "-q", "main"]);
        std::fs::write(work.join("n"), "mine\n").unwrap();
        let Refused { error } = go(&sb, &work, "other") else {
            panic!()
        };
        assert!(
            error.contains("untracked working tree files would be overwritten"),
            "{error}"
        );
        let Refused { error } = go(&sb, &work, "nope") else {
            panic!()
        };
        assert!(error.contains("invalid reference: nope"), "{error}");
        assert_eq!(
            (branch(&sb, &work), stashes(&sb, &work)),
            ("main".into(), "".into())
        );
        assert_eq!(read(&work, "n"), "mine\n");
    }

    #[test]
    fn remote_target_creates_a_tracking_branch() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        sb.git(&work, &["push", "-q", "origin", "main:feature/x"]);
        let target = CheckoutTarget::Remote {
            remote: "origin".into(),
            name: "feature/x".into(),
        };
        assert_eq!(
            checkout(&sb.state, &work, &target).unwrap(),
            Switched { warning: None }
        );
        assert_eq!(branch(&sb, &work), "feature/x");
        assert_eq!(
            sb.git(&work, &["rev-parse", "--abbrev-ref", "@{u}"]),
            "origin/feature/x"
        );
    }

    #[test]
    fn rev_target_detaches_through_the_same_steps() {
        let sb = Sandbox::new();
        let work = setup(&sb, &lines("1", "10"), &lines("1", "ten"));
        let other = sb.git(&work, &["rev-parse", "other"]);
        let rev = |sha: &str| {
            let target = CheckoutTarget::Rev { sha: sha.into() };
            checkout(&sb.state, &work, &target).unwrap()
        };
        std::fs::write(work.join("f"), lines("one", "10")).unwrap();
        assert_eq!(rev(&other[..10]), Carried { warning: None });
        assert_eq!(
            (branch(&sb, &work), sb.git(&work, &["rev-parse", "HEAD"])),
            ("".into(), other)
        );
        assert_eq!(read(&work, "f"), lines("one", "ten"));
        sb.git(&work, &["reset", "-q", "--hard"]);
        sb.hook(&work, "post-checkout", "exit 1");
        assert!(matches!(rev("main"), Switched { warning: Some(_) }));
        assert_eq!(branch(&sb, &work), "");
        let Refused { error } = rev("0000000") else {
            panic!()
        };
        assert!(error.contains("invalid reference"), "{error}");
    }

    #[test]
    fn hook_background_job_does_not_hold_the_result_or_the_lock() {
        use std::time::{Duration, Instant};
        let sb = Sandbox::new();
        let work = setup(&sb, "a\n", "b\n");
        let ticks = sb.path("ticks");
        let body = format!(
            "( for i in $(seq 20); do echo \"tick $i\" >&2 && echo $i >> '{}'; sleep 0.25; done ) &",
            crate::testutil::sh_path(&ticks)
        );
        sb.hook(&work, "post-checkout", &body);
        // The job runs 5 s, well past `runner::DRAIN` (1 s) and the 3 s limit below.
        let start = Instant::now();
        assert_eq!(go(&sb, &work, "other"), Switched { warning: None });
        let took = start.elapsed();
        assert!(
            took < crate::testutil::scaled(Duration::from_secs(3)),
            "{took:?}"
        );
        assert!(sb.state.locks.get(&work).try_lock().is_ok());
        let count = || std::fs::read_to_string(&ticks).map_or(0, |t| t.lines().count());
        let deadline = Instant::now() + Duration::from_secs(30);
        while count() < 20 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(count(), 20);
    }
}

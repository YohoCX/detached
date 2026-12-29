mod own;

use std::path::Path;

pub use own::{own_commit_subjects, own_commit_subjects_for_branches};

use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::remotes::network;
use crate::git::runner::{Kind, Opts, out, run};
use crate::git::status::{commits, parse_commit};
use crate::git::{arg, locked};
use crate::state::{AppState, Cancel};
use crate::types::*;

const FORMAT: &str = "--format=%(refname)%1f%(upstream:short)%1f%(upstream:track,nobracket)%1f%(HEAD)%1f\
                      %(objectname)%1f%(subject)%1f%(authorname)%1f%(committerdate:unix)";

pub(super) fn split_remote<'a>(full: &'a str, remotes: &[&'a str]) -> Option<(&'a str, &'a str)> {
    // Remote names may contain `/`: take the longest that prefixes the ref.
    remotes
        .iter()
        .copied()
        .filter_map(|r| Some((r, full.strip_prefix(r)?.strip_prefix('/')?)))
        .max_by_key(|(r, _)| r.len())
}

pub fn list(state: &AppState, repo: &Path) -> Result<Branches> {
    let env = state.env();
    let remote_text = out(&env, repo, &["remote"], Kind::Read)?;
    let remotes: Vec<&str> = remote_text.lines().collect();
    let text = out(
        &env,
        repo,
        &["for-each-ref", FORMAT, "refs/heads", "refs/remotes"],
        Kind::Read,
    )?;
    let mut b = Branches {
        local: vec![],
        remote: vec![],
    };
    for line in text.lines() {
        let f: Vec<&str> = line.splitn(5, '\x1f').collect();
        let [refname, upstream, track, head, commit] = f[..] else {
            continue;
        };
        let Some(last_commit) = parse_commit(commit) else {
            continue;
        };
        if let Some(name) = refname.strip_prefix("refs/heads/") {
            let count = |key: &str| {
                track
                    .split(", ")
                    .find_map(|p| p.strip_prefix(key)?.parse().ok())
                    .unwrap_or(0)
            };
            b.local.push(LocalBranch {
                name: name.into(),
                upstream: (!upstream.is_empty()).then(|| upstream.into()),
                upstream_gone: track == "gone",
                ahead: count("ahead "),
                behind: count("behind "),
                current: head == "*",
                last_commit,
            });
        } else if let Some(full) = refname.strip_prefix("refs/remotes/") {
            let split = split_remote(full, &remotes);
            if let Some((remote, name)) = split.filter(|(_, n)| *n != "HEAD") {
                b.remote.push(RemoteBranch {
                    remote: remote.into(),
                    name: name.into(),
                    last_commit,
                });
            }
        }
    }
    Ok(b)
}

pub fn create(state: &AppState, repo: &Path, name: &str, start: &str) -> Result<()> {
    crate::knowledge::require_writable(state, repo)?;
    let env = state.env();
    let valid = ["check-ref-format", "--branch", arg(name)?];
    if run(&env, repo, &valid, Kind::Read, Opts::default())?.code != 0 {
        return Err(Error::Other(format!("{name:?} is not a valid branch name")));
    }
    arg(start)?;
    locked(state, repo, || {
        out(&env, repo, &["branch", name, start], Kind::Write)
    })?;
    Ok(())
}

pub fn set_upstream(
    state: &AppState,
    repo: &Path,
    branch: &str,
    upstream: Option<&str>,
) -> Result<()> {
    crate::knowledge::require_writable(state, repo)?;
    arg(branch)?;
    let set = upstream
        .map(arg)
        .transpose()?
        .map(|u| format!("--set-upstream-to={u}"));
    let flag = set.as_deref().unwrap_or("--unset-upstream");
    locked(state, repo, || {
        out(&state.env(), repo, &["branch", flag, branch], Kind::Write)
    })?;
    Ok(())
}

pub fn delete(state: &AppState, repo: &Path, name: &str, force: bool) -> Result<DeleteResult> {
    crate::knowledge::require_writable(state, repo)?;
    arg(name)?;
    let env = state.env();
    locked(state, repo, || {
        let flag = if force { "-D" } else { "-d" };
        let o = run(
            &env,
            repo,
            &["branch", flag, name],
            Kind::Write,
            Opts::default(),
        )?;
        if o.code != 0 && !force && o.stderr.to_lowercase().contains("not fully merged") {
            let branch = format!("refs/heads/{name}");
            let but = format!("--exclude={name}");
            let args = [
                &[&branch, "--not", &but, "--branches"][..],
                &["--remotes", "--tags"],
            ];
            let commits = commits(&env, repo, &args.concat())?;
            if commits.is_empty() {
                out(&env, repo, &["branch", "-D", name], Kind::Write)?;
                return Ok(DeleteResult::Deleted);
            }
            return Ok(DeleteResult::NotMerged { commits });
        }
        o.ok().map(|_| DeleteResult::Deleted)
    })
}

/// How many commits of `rev` no branch and no tag holds, and neither `but`: a revision, or an
/// `--exclude=<branch>` that is not to count.
pub(crate) fn unheld(env: &Env, repo: &Path, rev: &str, but: &str) -> Result<usize> {
    let args = [
        "rev-list",
        "--count",
        rev,
        "--not",
        but,
        "--branches",
        "--remotes",
        "--tags",
    ];
    let n = out(env, repo, &args, Kind::Read)?;
    n.trim()
        .parse()
        .map_err(|e| Error::Other(format!("git rev-list: {e}")))
}

/// Deletes `name` on the server while it stands where the last fetch saw it. Without `force` commits
/// that only it holds are named instead.
pub fn delete_remote(
    state: &AppState,
    repo: &Path,
    (remote, name): (&str, &str),
    force: bool,
    cancel: &Cancel,
    progress: &(dyn Fn(&str) + Sync),
) -> Result<DeleteResult> {
    crate::knowledge::require_writable(state, repo)?;
    let env = state.env();
    let mut args = vec!["push", arg(remote)?, "--delete", arg(name)?];
    let tracking = format!("refs/remotes/{remote}/{name}");
    let verify = ["rev-parse", "-q", "--verify", &tracking];
    let seen = run(&env, repo, &verify, Kind::Read, Opts::default())?;
    let lease = (seen.code == 0).then(|| {
        format!(
            "--force-with-lease=refs/heads/{name}:{}",
            seen.text().trim()
        )
    });
    if lease.is_some() && !force {
        let but = format!("--exclude={remote}/{name}");
        let args = [
            &tracking,
            "--not",
            "--branches",
            "--tags",
            &but,
            "--remotes",
        ];
        let commits = commits(&env, repo, &args)?;
        if !commits.is_empty() {
            return Ok(DeleteResult::NotMerged { commits });
        }
    }
    if let Some(lease) = &lease {
        args.insert(1, lease);
    }
    let gone = network(state, repo, &args, Some(remote), cancel, progress);
    match gone {
        Err(Error::Git { stderr, .. }) if stderr.contains("stale info") => Err(Error::Other(
            format!("{name} has moved on {remote}. Fetch and look again."),
        )),
        gone => gone.map(|_| DeleteResult::Deleted),
    }
}

pub fn prune(
    state: &AppState,
    repo: &Path,
    cancel: &Cancel,
    progress: &(dyn Fn(&str) + Sync),
) -> Result<()> {
    crate::knowledge::require_writable(state, repo)?;
    let sync = crate::git::pull::sync_lock(state, repo)?;
    let _sync = sync.lock().unwrap_or_else(|e| e.into_inner());
    network(
        state,
        repo,
        &["fetch", "--prune", "--all"],
        None,
        cancel,
        progress,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;

    fn names(b: &Branches) -> (Vec<String>, Vec<String>) {
        (
            b.local.iter().map(|l| l.name.clone()).collect(),
            b.remote
                .iter()
                .map(|r| format!("{}/{}", r.remote, r.name))
                .collect(),
        )
    }

    #[test]
    fn lists_local_with_tracking_and_remote_without_head() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let other = sb.clone_pair("other");
        sb.git(&work, &["switch", "-qc", "gone"]);
        sb.git(&work, &["push", "-qu", "origin", "gone"]);
        sb.git(&work, &["switch", "-q", "main"]);
        sb.git(&other, &["push", "-q", "origin", "--delete", "gone"]);
        sb.commit(&other, "g", "1\n", "remote");
        sb.git(&other, &["push", "-q"]);
        sb.commit(&work, "h", "1\n", "local");
        sb.git(&work, &["fetch", "-q", "--prune"]);

        let b = list(&sb.state, &work).unwrap();
        assert_eq!(
            names(&b),
            (
                vec!["gone".into(), "main".into()],
                vec!["origin/main".into()]
            )
        );
        let gone = &b.local[0];
        assert_eq!(
            (gone.upstream.as_deref(), gone.upstream_gone, gone.current),
            (Some("origin/gone"), true, false)
        );
        let main = &b.local[1];
        assert_eq!(
            (
                main.upstream.as_deref(),
                main.ahead,
                main.behind,
                main.current
            ),
            (Some("origin/main"), 1, 1, true)
        );
        assert_eq!(main.last_commit.subject, "local");
        assert_eq!(b.remote[0].last_commit.subject, "remote");
    }

    #[test]
    fn create_checkout_and_tracking() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        create(&sb.state, &work, "topic", "origin/main").unwrap();
        create(&sb.state, &work, "plain", "main").unwrap();
        let plain = CheckoutTarget::Local {
            name: "plain".into(),
        };
        crate::git::checkout::checkout(&sb.state, &work, &plain).unwrap();
        let b = list(&sb.state, &work).unwrap();
        let get = |n: &str| b.local.iter().find(|l| l.name == n).unwrap().clone();
        assert_eq!(get("topic").upstream.as_deref(), Some("origin/main"));
        assert!(get("plain").current);
        assert_eq!(get("plain").upstream, None);

        set_upstream(&sb.state, &work, "plain", Some("origin/main")).unwrap();
        set_upstream(&sb.state, &work, "topic", None).unwrap();
        let b = list(&sb.state, &work).unwrap();
        let get = |n: &str| {
            b.local
                .iter()
                .find(|l| l.name == n)
                .unwrap()
                .upstream
                .clone()
        };
        assert_eq!(
            (get("plain").as_deref(), get("topic")),
            (Some("origin/main"), None)
        );
        assert!(create(&sb.state, &work, "plain", "main").is_err());
    }

    #[test]
    fn delete_lists_commits_not_in_upstream_or_head() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        sb.git(&work, &["switch", "-qc", "topic"]);
        sb.commit(&work, "t", "1\n", "topic 1");
        sb.commit(&work, "t", "2\n", "topic 2");
        sb.git(&work, &["switch", "-qc", "tracked"]);
        sb.git(&work, &["push", "-qu", "origin", "tracked"]);
        sb.commit(&work, "t", "3\n", "unpushed");
        sb.git(&work, &["branch", "--no-track", "held", "origin/tracked"]);
        sb.git(&work, &["switch", "-q", "topic"]);
        sb.commit(&work, "t", "4\n", "topic 3");
        sb.git(&work, &["switch", "-q", "main"]);

        let subjects = |r: DeleteResult| match r {
            DeleteResult::NotMerged { commits } => {
                commits.into_iter().map(|c| c.subject).collect::<Vec<_>>()
            }
            DeleteResult::Deleted => panic!("deleted"),
        };
        assert_eq!(
            subjects(delete(&sb.state, &work, "topic", false).unwrap()),
            ["topic 3"]
        );
        assert_eq!(
            delete(&sb.state, &work, "held", false).unwrap(),
            DeleteResult::Deleted
        );
        assert_eq!(
            subjects(delete(&sb.state, &work, "tracked", false).unwrap()),
            ["unpushed"]
        );
        assert_eq!(
            delete(&sb.state, &work, "topic", true).unwrap(),
            DeleteResult::Deleted
        );
        sb.git(&work, &["branch", "merged"]);
        assert_eq!(
            delete(&sb.state, &work, "merged", false).unwrap(),
            DeleteResult::Deleted
        );
        assert!(matches!(
            delete(&sb.state, &work, "main", true),
            Err(Error::Git { .. })
        ));
        assert_eq!(
            names(&list(&sb.state, &work).unwrap()).0,
            ["main", "tracked"]
        );
    }

    #[test]
    fn delete_remote_branch_and_prune() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let other = sb.clone_pair("other");
        for b in ["one", "two"] {
            sb.git(&work, &["push", "-q", "origin", &format!("main:{b}")]);
        }
        sb.git(&other, &["fetch", "-q"]);
        let lines = std::sync::Mutex::new(vec![]);
        let progress = |l: &str| lines.lock().unwrap().push(l.to_string());
        let gone = |name, force| {
            let at = ("origin", name);
            delete_remote(&sb.state, &other, at, force, &Cancel::default(), &progress)
        };
        gone("one", false).unwrap();
        assert_eq!(
            names(&list(&sb.state, &other).unwrap()).1,
            ["origin/main", "origin/two"]
        );

        sb.git(&work, &["fetch", "-q"]);
        assert_eq!(
            names(&list(&sb.state, &work).unwrap()).1,
            ["origin/main", "origin/one", "origin/two"]
        );
        prune(&sb.state, &work, &Cancel::default(), &progress).unwrap();
        assert_eq!(
            names(&list(&sb.state, &work).unwrap()).1,
            ["origin/main", "origin/two"]
        );

        sb.git(&work, &["switch", "-qc", "two"]);
        sb.commit(&work, "t", "1\n", "seen by nobody else");
        sb.git(&work, &["push", "-q", "origin", "two"]);
        let moved = gone("two", true).unwrap_err().to_string();
        assert!(moved.contains("has moved on origin"), "{moved}");
        sb.git(&other, &["fetch", "-q"]);
        let DeleteResult::NotMerged { commits } = gone("two", false).unwrap() else {
            panic!("deleted without a word");
        };
        assert_eq!(commits[0].subject, "seen by nobody else");
        assert_eq!(gone("two", true).unwrap(), DeleteResult::Deleted);
    }

    #[test]
    fn names_that_git_would_read_as_options_are_rejected() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        sb.git(&work, &["branch", "feature"]);
        assert!(create(&sb.state, &work, "-D", "feature").is_err());
        assert!(create(&sb.state, &work, "a..b", "main").is_err());
        assert!(delete(&sb.state, &work, "-f", false).is_err());
        assert!(set_upstream(&sb.state, &work, "feature", Some("--unset-upstream")).is_err());
        assert!(
            names(&list(&sb.state, &work).unwrap())
                .0
                .contains(&"feature".to_string())
        );
    }

    #[test]
    fn prune_holds_sync_lock_while_fetching() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let other = sb.clone_pair("other");
        sb.commit(&other, "g", "1\n", "remote");
        sb.git(&other, &["push", "-q"]);
        let (started_tx, started) = std::sync::mpsc::channel();
        let (release, release_rx) = std::sync::mpsc::channel::<()>();
        let (started_tx, release_rx) = (
            std::sync::Mutex::new(started_tx),
            std::sync::Mutex::new(release_rx),
        );
        std::thread::scope(|s| {
            let pruning = s.spawn(|| {
                let held = |_: &str| {
                    if started_tx.lock().unwrap().send(()).is_ok() {
                        release_rx.lock().unwrap().recv().ok();
                    }
                };
                prune(&sb.state, &work, &Cancel::default(), &held).unwrap();
            });
            started.recv().unwrap();
            let busy = crate::git::pull::auto_fetch(&sb.state, &work, &Cancel::default());
            assert!(busy.unwrap().is_none());
            assert!(
                crate::git::pull::sync_lock(&sb.state, &work)
                    .unwrap()
                    .try_lock()
                    .is_err()
            );
            assert!(sb.state.locks.get(&work).try_lock().is_ok());
            drop(release);
            pruning.join().unwrap();
        });

        sb.git(&other, &["push", "-q", "origin", "main:gone"]);
        sb.git(&work, &["fetch", "-q"]);
        let (started_tx, started) = std::sync::mpsc::channel();
        let (release, release_rx) = std::sync::mpsc::channel::<()>();
        let (started_tx, release_rx) = (
            std::sync::Mutex::new(started_tx),
            std::sync::Mutex::new(release_rx),
        );
        std::thread::scope(|s| {
            let deleting = s.spawn(|| {
                let held = |_: &str| {
                    if started_tx.lock().unwrap().send(()).is_ok() {
                        release_rx.lock().unwrap().recv().ok();
                    }
                };
                delete_remote(
                    &sb.state,
                    &work,
                    ("origin", "gone"),
                    true,
                    &Cancel::default(),
                    &held,
                )
                .unwrap()
            });
            started.recv().unwrap();
            assert!(sb.state.locks.get(&work).try_lock().is_ok());
            drop(release);
            assert_eq!(deleting.join().unwrap(), DeleteResult::Deleted);
        });
    }
}

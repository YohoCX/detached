use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, TryLockError};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::locked;
use crate::git::remotes::{lfs_cred, network};
use crate::git::runner::{Kind, Opts, out, run};
use crate::git::status;
use crate::settings::Settings;
use crate::settings::repo_defaults;
use crate::state::{AppState, Cancel};
use crate::types::PullResult;

pub(crate) const BLOCK: &str = "git";
const FETCH_PERIOD: u32 = 300;

#[derive(Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Config {
    auto_fetch_seconds: u32,
    /// Repos by path that fetch by themselves, or do not, unlike `auto_fetch_seconds` says.
    auto_fetch_repos: BTreeMap<String, bool>,
    #[serde(flatten)]
    other: BTreeMap<String, Value>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            auto_fetch_seconds: FETCH_PERIOD,
            auto_fetch_repos: BTreeMap::new(),
            other: BTreeMap::new(),
        }
    }
}

/// The answers of single repositories that earlier versions kept here.
pub(crate) fn own(settings: &Settings) -> BTreeMap<String, bool> {
    let config = settings.block::<Config>(BLOCK).unwrap_or_default();
    config.auto_fetch_repos
}

pub(crate) fn forget(settings: &mut Settings, repo: &str) -> Result<()> {
    if let Some(mut config) = settings.block::<Config>(BLOCK)
        && config.auto_fetch_repos.remove(repo).is_some()
    {
        let config = serde_json::to_value(config)?;
        settings.other.insert(BLOCK.into(), config);
    }
    Ok(())
}

pub fn auto_fetch_seconds(settings: &Settings) -> u32 {
    settings
        .block::<Config>(BLOCK)
        .unwrap_or_default()
        .auto_fetch_seconds
}

/// Seconds between two fetches of the repos that fetch by themselves; 0 when none does.
pub fn auto_fetch_period(settings: &Settings) -> u32 {
    let config = settings.block::<Config>(BLOCK).unwrap_or_default();
    match config.auto_fetch_seconds {
        0 if config.auto_fetch_repos.values().any(|on| *on)
            || repo_defaults::any_fetch_on(settings) =>
        {
            FETCH_PERIOD
        }
        seconds => seconds,
    }
}

pub(crate) fn sync_lock(state: &AppState, repo: &Path) -> Result<Arc<Mutex<()>>> {
    crate::git::common_lock(&state.sync_locks, &state.env(), repo)
}

/// The checked out branch; None when detached.
fn current(env: &Env, repo: &Path) -> Result<Option<String>> {
    let args = ["symbolic-ref", "-q", "HEAD"];
    let head = run(env, repo, &args, Kind::Read, Opts::default())?;
    Ok((head.code == 0).then(|| head.text().trim().to_owned()))
}

/// The branch's upstream remote and whether its remote-tracking branch is gone.
fn upstream_of(env: &Env, repo: &Path, head: &str) -> Result<(Option<String>, bool)> {
    let fmt = [
        "for-each-ref",
        "--format=%(upstream:remotename)%1f%(upstream:track,nobracket)",
        head,
    ];
    let text = out(env, repo, &fmt, Kind::Read)?;
    let (remote, track) = text
        .trim_end_matches(['\r', '\n'])
        .split_once('\x1f')
        .unwrap_or(("", ""));
    Ok((
        (!remote.is_empty()).then(|| remote.to_owned()),
        track == "gone",
    ))
}

/// The current branch's upstream remote; None when detached or not tracking.
fn upstream_remote(env: &Env, repo: &Path) -> Result<Option<String>> {
    let Some(head) = current(env, repo)? else {
        return Ok(None);
    };
    Ok(upstream_of(env, repo, &head)?.0)
}

/// Fetches the upstream remote, or every remote when the branch tracks none. Only the common
/// git dir's fetch lock is held: git locks the refs it updates, and the checkout stays free.
pub fn fetch(
    state: &AppState,
    repo: &Path,
    cancel: &Cancel,
    progress: &(dyn Fn(&str) + Sync),
) -> Result<()> {
    let sync = sync_lock(state, repo)?;
    let _guard = sync.lock().unwrap_or_else(|e| e.into_inner());
    let remote = upstream_remote(&state.env(), repo)?;
    let args = ["fetch", remote.as_deref().unwrap_or("--all")];
    network(state, repo, &args, remote.as_deref(), cancel, progress).map(drop)
}

/// How an auto-fetch ended.
#[derive(Debug)]
pub struct AutoFetch {
    /// A remote's branch or a tag is not what it was, also when one of several remotes failed.
    pub moved: bool,
    pub result: Result<()>,
}

/// None when another fetch of the repository is running.
pub(crate) fn auto_fetch(
    state: &AppState,
    repo: &Path,
    cancel: &Cancel,
) -> Result<Option<AutoFetch>> {
    let sync = sync_lock(state, repo)?;
    let _sync = match sync.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(e)) => e.into_inner(),
        Err(TryLockError::WouldBlock) => return Ok(None),
    };
    let refs = || {
        let format = "--format=%(objectname) %(refname)";
        let args = ["for-each-ref", format, "refs/remotes", "refs/tags"];
        out(&state.env(), repo, &args, Kind::Read)
    };
    let before = refs()?;
    let args = [
        "fetch",
        "--all",
        "--no-write-fetch-head",
        "--no-recurse-submodules",
    ];
    let result = network(state, repo, &args, None, cancel, &|_| {}).map(drop);
    Ok(Some(AutoFetch {
        moved: refs()? != before,
        result,
    }))
}

/// Fetch, then fast-forward only; a diverged branch is reported and left alone.
pub fn pull(
    state: &AppState,
    repo: &Path,
    cancel: &Cancel,
    progress: &(dyn Fn(&str) + Sync),
) -> Result<PullResult> {
    let env = state.env();
    if let Some(op) = status::in_progress(&env, repo)? {
        return Err(Error::Other(op.unfinished().into()));
    }
    let Some(branch) = current(&env, repo)? else {
        return Err(Error::Other("not on a branch".into()));
    };
    let Some(remote) = upstream_of(&env, repo, &branch)?.0 else {
        return Ok(PullResult::NoUpstream);
    };
    {
        let sync = sync_lock(state, repo)?;
        let _guard = sync.lock().unwrap_or_else(|e| e.into_inner());
        let args = ["fetch", remote.as_str()];
        network(state, repo, &args, Some(&remote), cancel, progress)?;
    }
    locked(state, repo, || {
        if let Some(op) = status::in_progress(&env, repo)? {
            return Err(Error::Other(op.unfinished().into()));
        }
        if current(&env, repo)?.as_deref() != Some(branch.as_str()) {
            return Err(Error::Other(
                "The branch changed while its commits were fetched. Pull again.".into(),
            ));
        }
        let counts = ["rev-list", "--left-right", "--count", "HEAD...@{u}"];
        let counts = run(&env, repo, &counts, Kind::Read, Opts::default())?;
        let text = match counts.ok() {
            Ok(counts) => counts.text(),
            Err(err) => {
                let (remote, gone) = upstream_of(&env, repo, &branch)?;
                if gone {
                    return Err(Error::Other("its branch is gone from the server".into()));
                }
                if remote.is_none() {
                    return Ok(PullResult::NoUpstream);
                }
                return Err(err);
            }
        };
        let mut n = text
            .split_whitespace()
            .map(|s| s.parse::<u32>().unwrap_or(0));
        match (n.next().unwrap_or(0), n.next().unwrap_or(0)) {
            (_, 0) => return Ok(PullResult::UpToDate),
            (ahead, behind) if ahead > 0 => return Ok(PullResult::Diverged { ahead, behind }),
            _ => {}
        }
        let head =
            || out(&env, repo, &["rev-parse", "HEAD"], Kind::Read).map(|s| s.trim().to_string());
        let from = head()?;
        let cred = lfs_cred(state, repo, "@{u}")?;
        let opts = Opts {
            cred: cred.as_ref(),
            ..Default::default()
        };
        if cancel.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        run(
            &env,
            repo,
            &["merge", "--ff-only", "@{u}"],
            Kind::Write,
            opts,
        )?
        .ok()?;
        Ok(PullResult::FastForwarded { from, to: head()? })
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::git::testutil::Sandbox;

    fn pull_now(sb: &Sandbox, repo: &Path) -> Result<PullResult> {
        pull(&sb.state, repo, &Cancel::default(), &|_| {})
    }

    #[test]
    fn auto_fetch_settings_default_to_300_and_keep_other_git_settings() {
        let sb = Sandbox::new();
        assert_eq!(auto_fetch_seconds(&sb.state.get_settings()), 300);
        let saved = json!({"future": true, "autoFetchSeconds": 0, "autoFetchRepos": {"/a": true}});
        sb.state.set_block(BLOCK, saved).unwrap();
        sb.state.update(|s| forget(s, "/a")).unwrap();
        let settings = Settings::load(&sb.state.config_dir);
        assert_eq!(auto_fetch_seconds(&settings), 0);
        assert!(own(&settings).is_empty());
        assert_eq!(settings.block::<Value>(BLOCK).unwrap()["future"], true);
    }

    #[test]
    fn auto_fetch_skips_a_busy_worktree_and_leaves_head_and_fetch_head_alone() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let other = sb.clone_pair("other");
        let linked = sb.path("linked");
        sb.git(
            &work,
            &["worktree", "add", "-b", "topic", linked.to_str().unwrap()],
        );
        let head = sb.git(&work, &["rev-parse", "HEAD"]);
        let next = sb.commit(&other, "f", "new", "remote");
        sb.git(&other, &["push", "-q"]);
        let fetch_head = work.join(".git/FETCH_HEAD");
        std::fs::write(&fetch_head, "previous fetch\n").unwrap();

        let lock = sync_lock(&sb.state, &linked).unwrap();
        let busy = lock.lock().unwrap();
        let fetch = || auto_fetch(&sb.state, &work, &Cancel::default()).unwrap();
        assert!(fetch().is_none());
        assert_eq!(sb.git(&work, &["rev-parse", "origin/main"]), head);
        drop(busy);
        assert!(fetch().is_some_and(|f| f.moved && f.result.is_ok()));
        assert_eq!(sb.git(&work, &["rev-parse", "origin/main"]), next);
        assert_eq!(sb.git(&work, &["rev-parse", "HEAD"]), head);
        assert_eq!(
            std::fs::read_to_string(fetch_head).unwrap(),
            "previous fetch\n"
        );
        assert!(fetch().is_some_and(|f| !f.moved && f.result.is_ok()));

        sb.commit(&other, "f", "newer", "remote");
        sb.git(&other, &["push", "-q"]);
        let missing = sb.path("missing.git").display().to_string();
        sb.git(&work, &["remote", "add", "gone", &missing]);
        assert!(fetch().is_some_and(|f| f.moved && f.result.is_err()));
        assert!(fetch().is_some_and(|f| !f.moved && f.result.is_err()));
    }

    #[test]
    fn fast_forwards_and_then_is_up_to_date() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let other = sb.clone_pair("other");
        let from = sb.git(&work, &["rev-parse", "HEAD"]);
        let to = sb.commit(&other, "g", "1\n", "remote");
        sb.git(&other, &["push", "-q"]);
        assert_eq!(
            pull_now(&sb, &work).unwrap(),
            PullResult::FastForwarded {
                from,
                to: to.clone()
            }
        );
        assert_eq!(sb.git(&work, &["rev-parse", "HEAD"]), to);
        assert_eq!(pull_now(&sb, &work).unwrap(), PullResult::UpToDate);
    }

    #[test]
    fn a_pull_preserves_local_edits_and_reports_a_checkout_without_upstream() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let editor = sb.clone_pair("editor");
        let head = sb.git(&work, &["rev-parse", "HEAD"]);
        sb.commit(&editor, "f", "incoming\n", "remote");
        sb.git(&editor, &["push", "-q"]);
        let file = work.join("f");
        std::fs::write(&file, "local\n").unwrap();
        assert!(matches!(pull_now(&sb, &work), Err(Error::Git { .. })));
        assert_eq!(sb.git(&work, &["rev-parse", "HEAD"]), head);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "local\n");
        assert!(sb.git(&work, &["stash", "list"]).is_empty());
        sb.git(&work, &["switch", "-qc", "local-only"]);
        assert_eq!(pull_now(&sb, &work).unwrap(), PullResult::NoUpstream);
    }

    /// The server is slow, and a person switches meanwhile.
    #[test]
    fn a_pull_leaves_the_branch_one_switched_to_alone() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let other = sb.clone_pair("other");
        sb.commit(&other, "f", "new", "Later");
        sb.git(&other, &["push", "-q"]);
        sb.git(&work, &["branch", "-q", "--track", "spike", "origin/main"]);
        let before = sb.git(&work, &["rev-parse", "HEAD"]);
        let at = work.display().to_string().replace('\\', "/");
        let slow = format!("git -C '{at}' switch -q spike; git-upload-pack");
        sb.git(&work, &["config", "remote.origin.uploadpack", &slow]);
        let error = pull_now(&sb, &work).unwrap_err().to_string();
        assert!(error.contains("The branch changed"), "{error}");
        for branch in ["main", "spike"] {
            assert_eq!(sb.git(&work, &["rev-parse", branch]), before);
        }
    }

    #[test]
    fn diverged_is_reported_and_left_untouched_despite_a_post_merge_hook() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let other = sb.clone_pair("other");
        sb.commit(&other, "g", "1\n", "remote");
        sb.git(&other, &["push", "-q"]);
        let local = sb.commit(&work, "h", "1\n", "local");
        let ran = sb.path("post-merge-ran");
        sb.hook(
            &work,
            "post-merge",
            &format!("touch '{}'", crate::testutil::sh_path(&ran)),
        );
        assert_eq!(
            pull_now(&sb, &work).unwrap(),
            PullResult::Diverged {
                ahead: 1,
                behind: 1
            }
        );
        assert_eq!(sb.git(&work, &["rev-parse", "HEAD"]), local);
        assert!(!ran.exists());
    }

    #[test]
    fn broken_remote_is_an_error_and_no_upstream_is_reported() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let head = sb.git(&work, &["rev-parse", "HEAD"]);
        sb.git(
            &work,
            &["remote", "set-url", "origin", "/nonexistent/repo.git"],
        );
        assert!(matches!(pull_now(&sb, &work), Err(Error::Git { .. })));
        assert_eq!(sb.git(&work, &["rev-parse", "HEAD"]), head);
        sb.git(&work, &["switch", "-qc", "local-only"]);
        assert_eq!(pull_now(&sb, &work).unwrap(), PullResult::NoUpstream);
    }

    #[test]
    fn fetch_without_upstream_fetches_every_remote() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let other = sb.clone_pair("other");
        sb.git(&other, &["push", "-q", "origin", "main:new"]);
        sb.git(&work, &["switch", "-q", "--detach"]);
        fetch(&sb.state, &work, &Cancel::default(), &|_| {}).unwrap();
        sb.git(&work, &["rev-parse", "--verify", "origin/new"]);
    }

    #[test]
    fn a_held_fetch_blocks_other_fetches_but_not_the_checkout() {
        use std::sync::mpsc;
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let other = sb.clone_pair("other");
        sb.commit(&other, "g", "1\n", "remote");
        sb.git(&other, &["push", "-q"]);
        let (started_tx, started) = mpsc::channel();
        let (release, release_rx) = mpsc::channel::<()>();
        let (started_tx, release_rx) = (Mutex::new(started_tx), Mutex::new(release_rx));
        std::thread::scope(|s| {
            let fetching = s.spawn(|| {
                let held = |_: &str| {
                    if started_tx.lock().unwrap().send(()).is_ok() {
                        release_rx.lock().unwrap().recv().ok();
                    }
                };
                fetch(&sb.state, &work, &Cancel::default(), &held).unwrap();
            });
            started.recv().unwrap();
            let busy = auto_fetch(&sb.state, &work, &Cancel::default()).unwrap();
            assert!(busy.is_none());
            assert!(sync_lock(&sb.state, &work).unwrap().try_lock().is_err());
            crate::git::snapshot::snapshot(&sb.state, &work).unwrap();
            assert!(sb.state.locks.get(&work).try_lock().is_ok());
            drop(release);
            fetching.join().unwrap();
        });
        sb.git(&work, &["rev-parse", "--verify", "-q", "origin/main"]);
    }

    #[test]
    fn pull_refuses_gone_upstream_detached_head_and_unfinished_operations() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let other = sb.clone_pair("other");

        sb.git(&work, &["switch", "-qc", "gone"]);
        sb.git(&work, &["push", "-qu", "origin", "gone"]);
        sb.git(&other, &["push", "-q", "origin", "--delete", "gone"]);
        sb.git(&work, &["fetch", "-q", "--prune"]);
        let err = pull_now(&sb, &work).unwrap_err().to_string();
        assert!(err.contains("gone from the server"), "{err}");

        sb.git(&work, &["switch", "-q", "--detach"]);
        let err = pull_now(&sb, &work).unwrap_err().to_string();
        assert!(err.contains("not on a branch"), "{err}");

        sb.git(&work, &["switch", "-q", "main"]);
        sb.git(&work, &["switch", "-qc", "side"]);
        sb.commit(&work, "f", "side\n", "side");
        sb.git(&work, &["switch", "-q", "main"]);
        sb.commit(&work, "f", "main\n", "main");
        assert_ne!(
            run(
                &sb.state.env(),
                &work,
                &["merge", "side"],
                Kind::Write,
                Opts::default(),
            )
            .unwrap()
            .code,
            0
        );
        let err = pull_now(&sb, &work).unwrap_err().to_string();
        assert!(err.contains("a merge is not finished"), "{err}");
        sb.git(&work, &["merge", "--abort"]);

        assert_ne!(
            run(
                &sb.state.env(),
                &work,
                &["rebase", "side"],
                Kind::Write,
                Opts::default(),
            )
            .unwrap()
            .code,
            0
        );
        let err = pull_now(&sb, &work).unwrap_err().to_string();
        assert!(err.contains("a rebase is not finished"), "{err}");
        sb.git(&work, &["rebase", "--abort"]);

        sb.git(&work, &["switch", "-qc", "local-only"]);
        assert_eq!(pull_now(&sb, &work).unwrap(), PullResult::NoUpstream);
    }
}

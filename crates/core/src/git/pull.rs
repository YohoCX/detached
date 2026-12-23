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
use crate::git::status::status;
use crate::settings::Settings;
use crate::settings::repo_defaults::{self, ExceptionEdit};
use crate::state::{AppState, Cancel};
use crate::types::{PullResult, RepoStatus};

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

pub fn auto_fetches(settings: &Settings, repo: &str) -> bool {
    if let Some(own) = repo_defaults::effective_at(settings, Path::new(repo)) {
        return own.fetch.value;
    }
    let config = settings.block::<Config>(BLOCK).unwrap_or_default();
    let all = config.auto_fetch_seconds > 0;
    *config.auto_fetch_repos.get(repo).unwrap_or(&all)
}

pub fn set_auto_fetches(state: &AppState, repo: String, on: bool) -> Result<Settings> {
    if let Some((ws, repo)) = repo_defaults::place(&state.get_settings(), Path::new(&repo)) {
        let edit = ExceptionEdit::Fetch(Some(on));
        return repo_defaults::edit_exception(state, &ws, &repo, edit);
    }
    state.change_block(BLOCK, |config: &mut Config| {
        if on == (config.auto_fetch_seconds > 0) {
            config.auto_fetch_repos.remove(&repo);
        } else {
            config.auto_fetch_repos.insert(repo, on);
        }
    })
}

pub fn set_auto_fetch_seconds(state: &AppState, seconds: u32) -> Result<Settings> {
    state.change_block(BLOCK, |config: &mut Config| {
        config.auto_fetch_seconds = seconds
    })
}

pub(crate) fn sync_lock(state: &AppState, repo: &Path) -> Result<Arc<Mutex<()>>> {
    crate::git::common_lock(&state.sync_locks, &state.env(), repo)
}

/// The current branch's upstream remote; None when detached or not tracking.
fn upstream_remote(env: &Env, repo: &Path) -> Result<Option<String>> {
    let head = run(
        env,
        repo,
        &["symbolic-ref", "-q", "HEAD"],
        Kind::Read,
        Opts::default(),
    )?;
    if head.code != 0 {
        return Ok(None);
    }
    let head = head.text();
    let fmt = [
        "for-each-ref",
        "--format=%(upstream:remotename)",
        head.trim(),
    ];
    let remote = out(env, repo, &fmt, Kind::Read)?.trim().to_string();
    Ok((!remote.is_empty()).then_some(remote))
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

/// False when another fetch of the repository is running.
pub(crate) fn auto_fetch(state: &AppState, repo: &Path, cancel: &Cancel) -> Result<bool> {
    let sync = sync_lock(state, repo)?;
    let _sync = match sync.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(e)) => e.into_inner(),
        Err(TryLockError::WouldBlock) => return Ok(false),
    };
    let args = [
        "fetch",
        "--all",
        "--no-write-fetch-head",
        "--no-recurse-submodules",
    ];
    network(state, repo, &args, None, cancel, &|_| {}).map(|_| true)
}

/// Fetch, then fast-forward only; a diverged branch is reported and left alone.
pub fn pull(
    state: &AppState,
    repo: &Path,
    cancel: &Cancel,
    progress: &(dyn Fn(&str) + Sync),
) -> Result<PullResult> {
    pull_with_status(state, repo, None, cancel, progress)
}

pub(crate) fn pull_with_status(
    state: &AppState,
    repo: &Path,
    expected: Option<&RepoStatus>,
    cancel: &Cancel,
    progress: &(dyn Fn(&str) + Sync),
) -> Result<PullResult> {
    let env = state.env();
    let verify = || {
        let Some(expected) = expected else {
            return Ok(());
        };
        let actual = status(&env, repo)?;
        if actual.in_progress.is_none()
            && actual.head == expected.head
            && actual.branch == expected.branch
            && actual.upstream == expected.upstream
            && actual.changes == expected.changes
            && !actual.changes.iter().any(|c| c.conflicted)
        {
            Ok(())
        } else {
            Err(Error::Other(
                "The checkout changed. Review its status before pulling again.".into(),
            ))
        }
    };
    verify()?;
    let Some(remote) = upstream_remote(&env, repo)? else {
        return Ok(PullResult::NoUpstream);
    };
    {
        let sync = sync_lock(state, repo)?;
        let _guard = sync.lock().unwrap_or_else(|e| e.into_inner());
        let args = ["fetch", remote.as_str()];
        network(state, repo, &args, Some(&remote), cancel, progress)?;
    }
    locked(state, repo, || {
        let counts = ["rev-list", "--left-right", "--count", "HEAD...@{u}"];
        let counts = run(&env, repo, &counts, Kind::Read, Opts::default())?;
        let result = if counts.code == 0 {
            let text = counts.text();
            let mut n = text
                .split_whitespace()
                .map(|s| s.parse::<u32>().unwrap_or(0));
            match (n.next().unwrap_or(0), n.next().unwrap_or(0)) {
                (_, 0) => Some(PullResult::UpToDate),
                (ahead, behind) if ahead > 0 => Some(PullResult::Diverged { ahead, behind }),
                _ => None,
            }
        } else {
            Some(PullResult::NoUpstream)
        };
        if let Some(result) = result {
            verify()?;
            return Ok(result);
        }
        let head =
            || out(&env, repo, &["rev-parse", "HEAD"], Kind::Read).map(|s| s.trim().to_string());
        let from = head()?;
        let cred = lfs_cred(state, repo, "@{u}")?;
        let opts = Opts {
            cred: cred.as_ref(),
            ..Default::default()
        };
        verify()?;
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
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::git::testutil::Sandbox;

    fn pull_now(sb: &Sandbox, repo: &Path) -> Result<PullResult> {
        pull(&sb.state, repo, &Cancel::default(), &|_| {})
    }

    #[test]
    fn auto_fetch_settings_default_to_300_and_keep_other_git_settings() {
        let sb = Sandbox::new();
        assert_eq!(auto_fetch_seconds(&sb.state.get_settings()), 300);
        sb.state
            .set_block(BLOCK, serde_json::json!({"future": true}))
            .unwrap();
        set_auto_fetch_seconds(&sb.state, 0).unwrap();
        let settings = Settings::load(&sb.state.config_dir);
        assert_eq!(auto_fetch_seconds(&settings), 0);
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
        assert!(!fetch());
        assert_eq!(sb.git(&work, &["rev-parse", "origin/main"]), head);
        drop(busy);
        assert!(fetch());
        assert_eq!(sb.git(&work, &["rev-parse", "origin/main"]), next);
        assert_eq!(sb.git(&work, &["rev-parse", "HEAD"]), head);
        assert_eq!(
            std::fs::read_to_string(fetch_head).unwrap(),
            "previous fetch\n"
        );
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
    fn a_confirmed_pull_leaves_both_branches_unchanged_if_checkout_moves_during_fetch() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let other = sb.clone_pair("other");
        let original = sb.git(&work, &["rev-parse", "HEAD"]);
        sb.git(&work, &["branch", "--track", "alternate", "origin/main"]);
        sb.commit(&other, "g", "1\n", "first remote change");
        sb.git(&other, &["push", "-q"]);
        sb.git(&work, &["fetch", "-q"]);
        let expected = status(&sb.state.env(), &work).unwrap();
        assert_eq!(expected.behind, 1);
        let remote = sb.commit(&other, "g", "2\n", "second remote change");
        sb.git(&other, &["push", "-q"]);

        let switched = AtomicBool::new(false);
        let result = pull_with_status(
            &sb.state,
            &work,
            Some(&expected),
            &Cancel::default(),
            &|_| {
                if !switched.swap(true, Ordering::Relaxed) {
                    sb.git(&work, &["switch", "-q", "alternate"]);
                }
            },
        );
        assert!(switched.load(Ordering::Relaxed));
        assert!(matches!(result, Err(Error::Other(e)) if e.contains("checkout changed")));
        assert_eq!(sb.git(&work, &["branch", "--show-current"]), "alternate");
        assert_eq!(sb.git(&work, &["rev-parse", "main"]), original);
        assert_eq!(sb.git(&work, &["rev-parse", "alternate"]), original);
        assert_eq!(sb.git(&work, &["rev-parse", "origin/main"]), remote);
    }

    #[test]
    fn confirmed_pull_preserves_local_edits_and_reports_a_checkout_without_upstream() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let editor = sb.clone_pair("editor");
        let head = sb.git(&work, &["rev-parse", "HEAD"]);
        sb.commit(&editor, "f", "incoming\n", "remote");
        sb.git(&editor, &["push", "-q"]);
        let file = work.join("f");
        std::fs::write(&file, "local\n").unwrap();
        let confirm = || {
            let expected = status(&sb.state.env(), &work).unwrap();
            pull_with_status(
                &sb.state,
                &work,
                Some(&expected),
                &Cancel::default(),
                &|_| {},
            )
        };
        assert!(matches!(confirm(), Err(Error::Git { .. })));
        assert_eq!(sb.git(&work, &["rev-parse", "HEAD"]), head);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "local\n");
        assert!(sb.git(&work, &["stash", "list"]).is_empty());
        sb.git(&work, &["switch", "-qc", "local-only"]);
        assert_eq!(confirm().unwrap(), PullResult::NoUpstream);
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
            assert!(!auto_fetch(&sb.state, &work, &Cancel::default()).unwrap());
            assert!(sync_lock(&sb.state, &work).unwrap().try_lock().is_err());
            crate::git::snapshot::snapshot(&sb.state, &work).unwrap();
            assert!(sb.state.locks.get(&work).try_lock().is_ok());
            drop(release);
            fetching.join().unwrap();
        });
        sb.git(&work, &["rev-parse", "--verify", "-q", "origin/main"]);
    }
}

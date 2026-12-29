//! Agent turns: the worktree as a git tree behind a private ref, and a restore to one.
//!
//! Refs point at trees, not commits, so `git log --all` and the graph never show them.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::env::Env;
use crate::error::Result;
use crate::git::runner::{Kind, Opts, out, run};
use crate::git::{arg, common_lock, copy_index, git_common_dir, git_dir, locked};
use crate::state::AppState;

pub(crate) const REFS: &str = "refs/detached/turns/";
const KEEP: usize = 200;
/// Paths per `checkout-index`, well under any command line limit.
const CHUNK: usize = 500;
const GITLINK: &str = "160000";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Skip {
    /// Created in the turn and changed since: removing it would lose that.
    Edited,
    /// On disk but ignored now, so there is no copy to undo with.
    Ignored,
    Submodule,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub path: String,
    /// Absent from the tree restored to.
    pub remove: bool,
    /// Differs from the end of the turn.
    pub edited: bool,
    pub skip: Option<Skip>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Restore {
    pub to: String,
    /// The tree at the end of the turn.
    pub end: String,
    /// The worktree before the restore.
    pub undo: String,
    pub changes: Vec<Change>,
}

/// A copy of the repo's index under its git dir, removed on drop.
struct TempIndex(PathBuf);

impl TempIndex {
    fn new(env: &Env, repo: &Path, seeded: bool) -> Result<TempIndex> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = git_dir(env, repo)?;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(
            "detached-{}-{nanos}-{seq}.index",
            std::process::id()
        ));
        if seeded && dir.join("index").is_file() {
            copy_index(&dir.join("index"), &path)?;
        }
        Ok(TempIndex(path))
    }

    fn run(&self, env: &Env, repo: &Path, args: &[&str]) -> Result<String> {
        let opts = Opts {
            index: Some(&self.0),
            ..Default::default()
        };
        Ok(run(env, repo, args, Kind::Write, opts)?.ok()?.text())
    }
}

impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Stores the worktree, ignored files left out, and returns its tree.
pub fn snapshot(state: &AppState, repo: &Path) -> Result<String> {
    snapshot_after(state, repo, None)
}

/// As `snapshot`, skipping ref creation when the tree still matches `previous`.
pub fn snapshot_after(state: &AppState, repo: &Path, previous: Option<&str>) -> Result<String> {
    crate::knowledge::require_writable(state, repo)?;
    locked(state, repo, || {
        take_with(state, &state.env(), repo, previous, || {})
    })
}

/// Stores the worktree if its directory still exists, returning `None` when it is gone.
pub fn snapshot_if_present(state: &AppState, repo: &Path) -> Result<Option<String>> {
    super::if_present(repo, || snapshot(state, repo))
}

fn take(state: &AppState, env: &Env, repo: &Path) -> Result<String> {
    take_with(state, env, repo, None, || {})
}

fn take_with(
    state: &AppState,
    env: &Env,
    repo: &Path,
    previous: Option<&str>,
    on_prune_lock: impl FnOnce(),
) -> Result<String> {
    let index = TempIndex::new(env, repo, true)?;
    index.run(env, repo, &["add", "-A"])?;
    let tree = index.run(env, repo, &["write-tree"])?.trim().to_string();
    if previous == Some(tree.as_str()) {
        return Ok(tree);
    }
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let name = format!("{REFS}{millis:013}-{}", &tree[..12]);
    let lock = common_lock(&state.snapshot_locks, env, repo)?;
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    on_prune_lock();
    out(env, repo, &["update-ref", &name, &tree], Kind::Write)?;
    if may_need_prune(env, repo) {
        let refs = out(
            env,
            repo,
            &["for-each-ref", "--format=%(refname)", REFS],
            Kind::Read,
        )?;
        let refs: Vec<_> = refs.lines().collect();
        let old = &refs[..refs.len().saturating_sub(KEEP)];
        if !old.is_empty() {
            let batch: String = old.iter().map(|r| format!("delete {r}\n")).collect();
            let opts = Opts {
                input: Some(batch.into_bytes()),
                ..Default::default()
            };
            run(env, repo, &["update-ref", "--stdin"], Kind::Write, opts)?.ok()?;
        }
    }
    Ok(tree)
}

fn may_need_prune(env: &Env, repo: &Path) -> bool {
    let Ok(common) = git_common_dir(env, repo) else {
        return true;
    };
    if common.join("reftable").is_dir() {
        return true;
    }
    match fs::read_dir(common.join("refs").join("detached").join("turns")) {
        Ok(dir) => {
            if dir.take(KEEP + 1).count() > KEEP {
                return true;
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return true,
    }
    match fs::read(common.join("packed-refs")) {
        Ok(bytes) => bytes.windows(REFS.len()).any(|w| w == REFS.as_bytes()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => true,
    }
}

/// What restoring the worktree to `to` changes, given `end`, the tree at the end of the turn.
/// Takes a snapshot first, to undo with.
pub fn plan(state: &AppState, repo: &Path, to: &str, end: &str) -> Result<Restore> {
    crate::knowledge::require_writable(state, repo)?;
    locked(state, repo, || {
        plan_unlocked(state, &state.env(), repo, to, end)
    })
}

fn plan_unlocked(state: &AppState, env: &Env, repo: &Path, to: &str, end: &str) -> Result<Restore> {
    let undo = take(state, env, repo)?;
    let (t, e, now) = (
        entries(env, repo, to)?,
        entries(env, repo, end)?,
        entries(env, repo, &undo)?,
    );
    // On a disk that ignores case, the file `p` under the name it has now.
    let renamed = |p: &String| {
        let real = |p: &String| crate::os::canonical(&repo.join(p)).ok();
        let same = |k: &&String| k.to_lowercase() == p.to_lowercase() && real(k) == real(p);
        now.keys().find(same)
    };
    let paths: BTreeSet<&String> = t.keys().chain(now.keys()).collect();
    let mut changes: Vec<Change> = paths
        .into_iter()
        .filter_map(|p| {
            let (was, is) = (t.get(p), now.get(p));
            if was == is {
                return None;
            }
            let edited = is != e.get(p);
            let skip = if [was, is]
                .into_iter()
                .flatten()
                .any(|(mode, _)| mode == GITLINK)
            {
                Some(Skip::Submodule)
            } else if was.is_some()
                && is.is_none()
                && repo.join(p).symlink_metadata().is_ok()
                && !holds_only(repo, p, &now)
            {
                match renamed(p) {
                    Some(k) => (now.get(k) != e.get(k)).then_some(Skip::Edited),
                    None => Some(Skip::Ignored),
                }
            } else if was.is_none() && edited {
                Some(Skip::Edited)
            } else {
                None
            };
            Some(Change {
                path: p.clone(),
                remove: was.is_none(),
                edited,
                skip,
            })
        })
        .collect();
    // A file does not come back over one that stays, whose folder or name it takes.
    let inside = |a: &str, b: &str| a.strip_prefix(b).is_some_and(|rest| rest.starts_with('/'));
    let stay: Vec<_> = (changes.iter().filter(|c| c.skip.is_some()))
        .map(|c| c.path.clone())
        .collect();
    for c in changes.iter_mut().filter(|c| c.skip.is_none() && !c.remove) {
        if stay
            .iter()
            .any(|s| inside(s, &c.path) || inside(&c.path, s))
        {
            c.skip = Some(Skip::Edited);
        }
    }
    Ok(Restore {
        to: to.into(),
        end: end.into(),
        undo,
        changes,
    })
}

/// Whether `folder` is one, with nothing in it but `files`.
fn holds_only<T>(repo: &Path, folder: &str, files: &BTreeMap<String, T>) -> bool {
    fs::read_dir(repo.join(folder)).is_ok_and(|mut all| {
        all.all(|e| {
            e.is_ok_and(|e| {
                let path = format!("{folder}/{}", e.file_name().to_string_lossy());
                let is_folder = e.file_type().is_ok_and(|t| t.is_dir());
                files.contains_key(&path) || is_folder && holds_only(repo, &path, files)
            })
        })
    })
}

/// Applies `r`, all but what it skips, and returns the worktree's tree after it; None, with nothing
/// applied, when the worktree changed since `r` was planned.
pub fn apply(state: &AppState, repo: &Path, r: &Restore) -> Result<Option<String>> {
    crate::knowledge::require_writable(state, repo)?;
    locked(state, repo, || apply_unlocked(state, &state.env(), repo, r))
}

fn apply_unlocked(state: &AppState, env: &Env, repo: &Path, r: &Restore) -> Result<Option<String>> {
    if take(state, env, repo)? != r.undo {
        return Ok(None);
    }
    let todo = || r.changes.iter().filter(|c| c.skip.is_none());
    let index = TempIndex::new(env, repo, false)?;
    index.run(env, repo, &["read-tree", arg(&r.to)?])?;
    // Before the writes: a folder may stand where a file was, or one file has changed its case.
    for c in todo().filter(|c| c.remove) {
        match fs::remove_file(repo.join(&c.path)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    let writes: Vec<&str> = todo()
        .filter(|c| !c.remove)
        .map(|c| c.path.as_str())
        .collect();
    for chunk in writes.chunks(CHUNK) {
        let args = [&["checkout-index", "-f", "--"], chunk].concat();
        index.run(env, repo, &args)?;
    }
    take(state, env, repo).map(Some)
}

/// Path to (mode, object) for every file in `tree`.
fn entries(env: &Env, repo: &Path, tree: &str) -> Result<BTreeMap<String, (String, String)>> {
    let text = out(
        env,
        repo,
        &["ls-tree", "-r", "-z", "--full-tree", arg(tree)?],
        Kind::Read,
    )?;
    Ok(text
        .split('\0')
        .filter_map(|line| {
            let (meta, path) = line.split_once('\t')?;
            let mut m = meta.split(' ');
            let (mode, _, oid) = (m.next()?, m.next()?, m.next()?);
            Some((path.to_string(), (mode.to_string(), oid.to_string())))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;

    fn repo(sb: &Sandbox) -> PathBuf {
        let r = sb.path("r");
        fs::create_dir(&r).unwrap();
        sb.git(&r, &["init", "-q"]);
        fs::write(r.join(".gitignore"), "*.log\n").unwrap();
        sb.commit(&r, "a.txt", "a\n", "initial");
        r
    }

    fn read(r: &Path, p: &str) -> Option<String> {
        fs::read_to_string(r.join(p)).ok()
    }

    /// A turn: a snapshot, `edit`, a snapshot.
    fn turn(sb: &Sandbox, r: &Path, edit: impl FnOnce()) -> (String, String) {
        let start = snapshot(&sb.state, r).unwrap();
        edit();
        (start, snapshot(&sb.state, r).unwrap())
    }

    #[test]
    fn a_snapshot_keeps_untracked_files_leaves_the_index_and_hides_from_the_log() {
        let sb = Sandbox::new();
        let r = repo(&sb);
        fs::write(r.join("new.txt"), "n\n").unwrap();
        fs::write(r.join("x.log"), "ignored\n").unwrap();
        let tree = snapshot(&sb.state, &r).unwrap();
        let files = sb.git(&r, &["ls-tree", "-r", "--name-only", &tree]);
        assert_eq!(
            files.lines().collect::<Vec<_>>(),
            [".gitignore", "a.txt", "new.txt"]
        );
        assert!(
            sb.git(&r, &["status", "--porcelain"])
                .contains("?? new.txt"),
            "the index is the repo's"
        );
        assert_eq!(
            sb.git(&r, &["log", "--all", "--oneline"]).lines().count(),
            1
        );
        let dir = r.join(".git");
        assert!(!fs::read_dir(dir).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("detached-")
        }));
    }

    #[test]
    fn restore_undoes_a_bash_edit_and_removes_what_the_turn_created() {
        let sb = Sandbox::new();
        let r = repo(&sb);
        let (start, end) = turn(&sb, &r, || {
            fs::write(r.join("a.txt"), "by the agent\n").unwrap();
            fs::create_dir_all(r.join("src")).unwrap();
            fs::write(r.join("src/made.rs"), "x\n").unwrap();
        });
        let plan = plan(&sb.state, &r, &start, &end).unwrap();
        let paths: Vec<_> = plan
            .changes
            .iter()
            .map(|c| (c.path.as_str(), c.remove, c.edited, c.skip))
            .collect();
        assert_eq!(
            paths,
            [
                ("a.txt", false, false, None),
                ("src/made.rs", true, false, None)
            ]
        );
        let after = apply(&sb.state, &r, &plan).unwrap().unwrap();
        assert_eq!(read(&r, "a.txt").as_deref(), Some("a\n"));
        assert!(read(&r, "src/made.rs").is_none());
        assert_eq!(after, start);

        let undo = super::plan(&sb.state, &r, &plan.undo, &after).unwrap();
        apply(&sb.state, &r, &undo).unwrap().unwrap();
        assert_eq!(read(&r, "a.txt").as_deref(), Some("by the agent\n"));
        assert_eq!(read(&r, "src/made.rs").as_deref(), Some("x\n"));
    }

    #[test]
    fn a_file_whose_name_changed_only_its_case_gets_its_name_and_text_back() {
        let sb = Sandbox::new();
        let r = repo(&sb);
        let files = || {
            let names = fs::read_dir(&r).unwrap();
            let names = names.map(|f| f.unwrap().file_name().into_string().unwrap());
            names
                .filter(|name| name.ends_with(".tsx"))
                .map(|name| (read(&r, &name).unwrap(), name))
                .collect::<Vec<_>>()
        };
        sb.commit(&r, "Button.tsx", "old\n", "a button");
        let (start, end) = turn(&sb, &r, || {
            sb.git(&r, &["mv", "Button.tsx", "button.tsx"]);
            fs::write(r.join("button.tsx"), "new\n").unwrap();
        });
        let undone = plan(&sb.state, &r, &start, &end).unwrap();
        apply(&sb.state, &r, &undone).unwrap().unwrap();
        assert_eq!(files(), [("old\n".into(), "Button.tsx".into())]);
    }

    #[test]
    fn a_later_edit_of_a_file_whose_name_changed_its_case_is_kept() {
        let sb = Sandbox::new();
        let r = repo(&sb);
        sb.commit(&r, "Button.tsx", "old\n", "a button");
        let (start, end) = turn(&sb, &r, || {
            sb.git(&r, &["mv", "Button.tsx", "button.tsx"]);
        });
        fs::write(r.join("button.tsx"), "mine\n").unwrap();
        let undone = plan(&sb.state, &r, &start, &end).unwrap();
        apply(&sb.state, &r, &undone).unwrap().unwrap();
        assert_eq!(read(&r, "button.tsx").as_deref(), Some("mine\n"));
    }

    #[test]
    fn an_edit_of_the_same_size_in_the_second_of_the_last_commit_is_seen() {
        let sb = Sandbox::new();
        let r = repo(&sb);
        // Else the time of the change of the file's record gives the edit away.
        sb.git(&r, &["config", "core.trustctime", "false"]);
        let at = |f: &Path| {
            let file = fs::File::options().write(true).open(f).unwrap();
            file.set_modified(UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000))
        };
        let file = r.join("a.txt");
        fs::write(&file, "old\n").unwrap();
        at(&file).unwrap();
        sb.git(&r, &["add", "a.txt"]);
        at(&r.join(".git/index")).unwrap();
        fs::write(&file, "new\n").unwrap();
        at(&file).unwrap();
        let tree = snapshot(&sb.state, &r).unwrap();
        assert_eq!(
            sb.git(&r, &["show", &format!("{tree}:a.txt")]).trim(),
            "new"
        );
    }

    #[test]
    fn a_user_edit_after_the_turn_is_flagged_and_a_changed_new_file_kept() {
        let sb = Sandbox::new();
        let r = repo(&sb);
        let (start, end) = turn(&sb, &r, || {
            fs::write(r.join("a.txt"), "agent\n").unwrap();
            fs::write(r.join("made.txt"), "agent\n").unwrap();
        });
        fs::write(r.join("a.txt"), "user\n").unwrap();
        fs::write(r.join("made.txt"), "user\n").unwrap();
        let plan = plan(&sb.state, &r, &start, &end).unwrap();
        let paths: Vec<_> = plan
            .changes
            .iter()
            .map(|c| (c.path.as_str(), c.edited, c.skip))
            .collect();
        assert_eq!(
            paths,
            [
                ("a.txt", true, None),
                ("made.txt", true, Some(Skip::Edited))
            ]
        );
        apply(&sb.state, &r, &plan).unwrap().unwrap();
        assert_eq!(read(&r, "a.txt").as_deref(), Some("a\n"));
        assert_eq!(read(&r, "made.txt").as_deref(), Some("user\n"));
    }

    #[test]
    fn a_file_comes_back_where_a_folder_stands_and_goes_again() {
        let sb = Sandbox::new();
        let r = repo(&sb);
        let (start, end) = turn(&sb, &r, || {
            fs::remove_file(r.join("a.txt")).unwrap();
            fs::create_dir(r.join("a.txt")).unwrap();
            fs::write(r.join("a.txt/b.txt"), "b\n").unwrap();
        });
        let back = plan(&sb.state, &r, &start, &end).unwrap();
        assert_eq!(apply(&sb.state, &r, &back).unwrap(), Some(start.clone()));
        assert_eq!(read(&r, "a.txt").as_deref(), Some("a\n"));
        let again = plan(&sb.state, &r, &end, &start).unwrap();
        assert_eq!(apply(&sb.state, &r, &again).unwrap(), Some(end));
        assert_eq!(read(&r, "a.txt/b.txt").as_deref(), Some("b\n"));
    }

    #[test]
    fn a_file_does_not_come_back_over_what_would_be_lost() {
        for lost in ["a.txt/x.log", "a.txt/mine.txt"] {
            let sb = Sandbox::new();
            let r = repo(&sb);
            let (start, end) = turn(&sb, &r, || {
                fs::remove_file(r.join("a.txt")).unwrap();
                fs::create_dir(r.join("a.txt")).unwrap();
                fs::write(r.join("a.txt/b.txt"), "b\n").unwrap();
            });
            fs::write(r.join(lost), "keep\n").unwrap();
            let back = plan(&sb.state, &r, &start, &end).unwrap();
            apply(&sb.state, &r, &back).unwrap().unwrap();
            assert_eq!(read(&r, lost).as_deref(), Some("keep\n"));
        }
    }

    #[test]
    fn a_plan_the_worktree_moved_on_from_applies_nothing() {
        let sb = Sandbox::new();
        let r = repo(&sb);
        let (start, end) = turn(&sb, &r, || {
            fs::write(r.join("a.txt"), "agent\n").unwrap();
            fs::write(r.join("made.txt"), "agent\n").unwrap();
        });
        let stale = plan(&sb.state, &r, &start, &end).unwrap();
        fs::write(r.join("a.txt"), "user\n").unwrap();
        fs::write(r.join("made.txt"), "user\n").unwrap();
        assert_eq!(apply(&sb.state, &r, &stale).unwrap(), None);
        assert_eq!(read(&r, "a.txt").as_deref(), Some("user\n"));
        assert_eq!(read(&r, "made.txt").as_deref(), Some("user\n"));
        let fresh = plan(&sb.state, &r, &stale.to, &stale.end).unwrap();
        assert!(apply(&sb.state, &r, &fresh).unwrap().is_some());
        assert_eq!(read(&r, "made.txt").as_deref(), Some("user\n"));
    }

    #[test]
    fn ignored_files_are_left_and_a_file_that_became_ignored_is_skipped() {
        let sb = Sandbox::new();
        let r = repo(&sb);
        fs::write(r.join("secret.txt"), "old\n").unwrap();
        fs::write(r.join("x.log"), "old\n").unwrap();
        let (start, end) = turn(&sb, &r, || {
            fs::write(r.join(".gitignore"), "*.log\nsecret.txt\n").unwrap();
            fs::write(r.join("secret.txt"), "new\n").unwrap();
            fs::write(r.join("x.log"), "new\n").unwrap();
        });
        let plan = plan(&sb.state, &r, &start, &end).unwrap();
        let paths: Vec<_> = plan
            .changes
            .iter()
            .map(|c| (c.path.as_str(), c.skip))
            .collect();
        assert_eq!(
            paths,
            [(".gitignore", None), ("secret.txt", Some(Skip::Ignored))]
        );
        apply(&sb.state, &r, &plan).unwrap().unwrap();
        assert_eq!(read(&r, ".gitignore").as_deref(), Some("*.log\n"));
        assert_eq!(read(&r, "secret.txt").as_deref(), Some("new\n"));
        assert_eq!(read(&r, "x.log").as_deref(), Some("new\n"));
    }

    #[test]
    fn old_snapshots_are_pruned() {
        let sb = Sandbox::new();
        let r = repo(&sb);
        let env = sb.state.env();
        let batch: String = (0..KEEP + 2)
            .map(|i| format!("create {REFS}{i:013}-x HEAD^{{tree}}\n"))
            .collect();
        run(
            &env,
            &r,
            &["update-ref", "--stdin"],
            Kind::Write,
            Opts {
                input: Some(batch.into_bytes()),
                ..Default::default()
            },
        )
        .unwrap()
        .ok()
        .unwrap();
        snapshot(&sb.state, &r).unwrap();
        let refs = sb.git(&r, &["for-each-ref", "--format=%(refname)", REFS]);
        assert_eq!(refs.lines().count(), KEEP);
        assert!(!refs.contains(&format!("{REFS}{:013}-x", 2)));
    }

    #[test]
    fn snapshot_plan_and_restore_wait_for_the_repo_lock() {
        use std::sync::mpsc::{self, RecvTimeoutError};
        use std::time::Duration;

        fn run_locked<T: Send>(
            sb: &Sandbox,
            r: &Path,
            write: &str,
            f: impl FnOnce() -> T + Send,
        ) -> T {
            let lock = sb.state.locks.get(r);
            let guard = lock.lock().unwrap();
            let (ready_tx, ready_rx) = mpsc::channel();
            let (done_tx, done_rx) = mpsc::channel();
            std::thread::scope(|s| {
                s.spawn(move || {
                    ready_tx.send(()).unwrap();
                    done_tx.send(f()).unwrap();
                });
                ready_rx.recv().unwrap();
                assert!(matches!(
                    done_rx.recv_timeout(Duration::from_millis(50)),
                    Err(RecvTimeoutError::Timeout)
                ));
                fs::write(r.join("a.txt"), write).unwrap();
                drop(guard);
                done_rx.recv().unwrap()
            })
        }

        let sb = Sandbox::new();
        let r = repo(&sb);
        let r_str = r.to_string_lossy();
        let show = |tree: &str| sb.git(&r, &["show", &format!("{tree}:a.txt")]);
        let (start, end) = turn(&sb, &r, || {
            fs::write(r.join("a.txt"), "agent\n").unwrap();
        });
        let stale = crate::api::plan_restore(&sb.state, &r_str, &start, &end).unwrap();

        let applied = run_locked(&sb, &r, "pulled\n", || {
            crate::api::restore(&sb.state, &r_str, &stale).unwrap()
        });
        assert_eq!(applied, None);
        assert_eq!(read(&r, "a.txt").as_deref(), Some("pulled\n"));
        assert!(sb.state.locks.get(&r).try_lock().is_ok());

        let fresh = run_locked(&sb, &r, "switched\n", || {
            crate::api::plan_restore(&sb.state, &r_str, &start, &end).unwrap()
        });
        assert_eq!(show(&fresh.undo), "switched");
        assert!(sb.state.locks.get(&r).try_lock().is_ok());

        let tree = run_locked(&sb, &r, "latest\n", || {
            crate::api::snapshot(&sb.state, &r_str).unwrap()
        });
        assert_eq!(show(&tree), "latest");
        assert!(sb.state.locks.get(&r).try_lock().is_ok());
    }

    #[test]
    fn snapshot_if_present_skips_removed_checkout_without_error() {
        let sb = Sandbox::new();
        let main = repo(&sb);
        let tree = sb.path("linked");
        sb.git(
            &main,
            &["worktree", "add", "-qb", "topic", tree.to_str().unwrap()],
        );
        assert!(snapshot_if_present(&sb.state, &tree).unwrap().is_some());
        sb.git(&main, &["worktree", "remove", tree.to_str().unwrap()]);
        assert_eq!(snapshot_if_present(&sb.state, &tree).unwrap(), None);
    }

    #[test]
    fn snapshot_if_present_handles_vanish_after_check_and_surfaces_existing_dir_errors() {
        let sb = Sandbox::new();
        let main = repo(&sb);
        let tree = sb.path("linked");
        sb.git(
            &main,
            &["worktree", "add", "-qb", "topic", tree.to_str().unwrap()],
        );

        let result = crate::git::if_present(&tree, || {
            sb.git(&main, &["worktree", "remove", tree.to_str().unwrap()]);
            snapshot(&sb.state, &tree)
        });
        assert_eq!(result.unwrap(), None);

        let not_a_repo = sb.path("plain");
        fs::create_dir(&not_a_repo).unwrap();
        assert!(snapshot_if_present(&sb.state, &not_a_repo).is_err());
    }

    #[test]
    fn may_need_prune_handles_non_utf8_packed_refs() {
        let sb = Sandbox::new();
        let r = repo(&sb);
        let packed = r.join(".git").join("packed-refs");
        let mut bytes = b"# pack-refs with: peeled fully-peeled sorted\n".to_vec();
        bytes.extend_from_slice(b"0000000000000000000000000000000000000000 refs/heads/\xff\n");
        bytes
            .extend_from_slice(b"0000000000000000000000000000000000000000 refs/detached/turns/1\n");
        fs::write(&packed, &bytes).unwrap();
        assert!(may_need_prune(&sb.state.env(), &r));
    }

    #[test]
    fn snapshot_prune_serializes_across_worktrees_of_one_repo() {
        let sb = Sandbox::new();
        let main = repo(&sb);
        let linked = sb.path("linked");
        sb.git(
            &main,
            &["worktree", "add", "-qb", "topic", linked.to_str().unwrap()],
        );
        let env = sb.state.env();
        assert!(!std::sync::Arc::ptr_eq(
            &sb.state.locks.get(&main),
            &sb.state.locks.get(&linked)
        ));
        assert!(std::sync::Arc::ptr_eq(
            &common_lock(&sb.state.snapshot_locks, &env, &main).unwrap(),
            &common_lock(&sb.state.snapshot_locks, &env, &linked).unwrap()
        ));

        let (entered_tx, entered) = std::sync::mpsc::channel();
        let (release, release_rx) = std::sync::mpsc::channel::<()>();
        let (state, env_ref, main_ref) = (&sb.state, &env, &main);
        std::thread::scope(|s| {
            let taking = s.spawn(move || {
                take_with(state, env_ref, main_ref, None, || {
                    entered_tx.send(()).unwrap();
                    let _ = release_rx.recv();
                })
                .unwrap();
            });
            entered.recv().unwrap();
            assert!(
                common_lock(&sb.state.snapshot_locks, &env, &linked)
                    .unwrap()
                    .try_lock()
                    .is_err()
            );
            drop(release);
            taking.join().unwrap();
        });

        let tree = sb.git(&main, &["rev-parse", "HEAD^{tree}"]);
        let mut batch = String::new();
        for i in 0..KEEP + 5 {
            use std::fmt::Write;
            writeln!(batch, "create {REFS}0000000000000-{i:012} {tree}").unwrap();
        }
        run(
            &env,
            &main,
            &["update-ref", "--stdin"],
            Kind::Write,
            Opts {
                input: Some(batch.into_bytes()),
                ..Default::default()
            },
        )
        .unwrap()
        .ok()
        .unwrap();
        sb.git(&main, &["pack-refs", "--all"]);

        let start = std::sync::Barrier::new(2);
        std::thread::scope(|s| {
            let t = s.spawn(|| {
                start.wait();
                snapshot(&sb.state, &linked).unwrap()
            });
            start.wait();
            snapshot(&sb.state, &main).unwrap();
            t.join().unwrap();
        });
        let remaining = out(
            &env,
            &main,
            &["for-each-ref", "--format=%(refname)", REFS],
            Kind::Read,
        )
        .unwrap();
        assert_eq!(remaining.lines().count(), KEEP);
    }
}

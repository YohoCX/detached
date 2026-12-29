use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use crate::env::Env;
use crate::error::Result;
use crate::git::runner::{Kind, out};
use crate::git::{git_common_dir, git_dir};
use crate::types::{CommitSummary, FileChange, InProgress, RepoStatus};

const CACHE_CAP: usize = 512;

static LAST_COMMITS: LazyLock<Mutex<HashMap<PathBuf, CommitSummary>>> =
    LazyLock::new(Default::default);

#[cfg(test)]
thread_local! {
    static LOG_SPAWNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The fields `parse_commit` reads.
const SUMMARY_FORMAT: &str = "--format=%H%x1f%s%x1f%an%x1f%ct";

pub fn parse_commit(s: &str) -> Option<CommitSummary> {
    let mut f = s.split('\x1f');
    Some(CommitSummary {
        sha: f.next()?.into(),
        subject: f.next()?.into(),
        author: f.next()?.into(),
        time: f.next()?.trim().parse().ok()?,
    })
}

pub fn commits(env: &Env, repo: &Path, args: &[&str]) -> Result<Vec<CommitSummary>> {
    let text = out(
        env,
        repo,
        &[&["log", SUMMARY_FORMAT], args].concat(),
        Kind::Read,
    )?;
    Ok(text.lines().filter_map(parse_commit).collect())
}

fn last_commit(env: &Env, repo: &Path, head: &str) -> Result<Option<CommitSummary>> {
    if let Some(c) = LAST_COMMITS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(repo)
        .filter(|c| c.sha == head)
        .cloned()
    {
        return Ok(Some(c));
    }
    #[cfg(test)]
    LOG_SPAWNS.with(|n| n.set(n.get() + 1));
    let commit = commits(env, repo, &["-1", head])?.pop();
    if let Some(c) = &commit {
        let mut cache = LAST_COMMITS.lock().unwrap_or_else(|e| e.into_inner());
        if cache.len() >= CACHE_CAP && !cache.contains_key(repo) {
            cache.clear();
        }
        cache.insert(repo.to_path_buf(), c.clone());
    }
    Ok(commit)
}

pub fn status(env: &Env, repo: &Path) -> Result<RepoStatus> {
    read_status(env, repo, true)
}

/// Status without the HEAD commit summary or upstream counts, for callers that only inspect
/// branch, head and changes.
pub(crate) fn summary(env: &Env, repo: &Path) -> Result<RepoStatus> {
    read_status(env, repo, false)
}

fn read_status(env: &Env, repo: &Path, with_commit: bool) -> Result<RepoStatus> {
    let ab = if with_commit {
        "--ahead-behind"
    } else {
        "--no-ahead-behind"
    };
    let args = [
        "status",
        "--porcelain=v2",
        "--branch",
        ab,
        "-z",
        "--untracked-files=all",
    ];
    let mut st = parse_status(&out(env, repo, &args, Kind::Read)?);
    if with_commit && let Some(head) = &st.head {
        st.last_commit = last_commit(env, repo, head)?;
        if st.branch.is_some()
            && (st.upstream.is_none() || st.upstream_gone)
            && git_common_dir(env, repo).is_ok_and(|common| has_remote(&common))
        {
            let rev = ["rev-list", "-1", head.as_str(), "--not", "--remotes"];
            st.unpushed = out(env, repo, &rev, Kind::Read)
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false);
        }
    }
    st.in_progress = in_progress(env, repo)?;
    Ok(st)
}

pub(crate) fn in_progress(env: &Env, repo: &Path) -> Result<Option<InProgress>> {
    let dir = git_dir(env, repo)?;
    Ok([
        ("rebase-merge", InProgress::Rebase),
        ("rebase-apply", InProgress::Rebase),
        ("MERGE_HEAD", InProgress::Merge),
        ("CHERRY_PICK_HEAD", InProgress::CherryPick),
        ("REVERT_HEAD", InProgress::Revert),
        ("BISECT_LOG", InProgress::Bisect),
    ]
    .into_iter()
    .find(|(f, _)| dir.join(f).exists())
    .map(|(_, s)| s))
}

/// Whether git config under `common` defines a remote with a URL.
fn has_remote(common: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(common.join("config")) else {
        return false;
    };
    let mut in_remote = false;
    for line in text.lines().map(str::trim) {
        if let Some(section) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            let mut parts = section.trim().splitn(2, char::is_whitespace);
            let kind = parts.next().unwrap_or("");
            let name = parts.next().map(str::trim).unwrap_or("");
            in_remote = kind.eq_ignore_ascii_case("remote")
                && name.starts_with('"')
                && name.ends_with('"')
                && name.len() >= 2;
        } else if in_remote
            && let Some((key, val)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("url")
            && !val.trim().is_empty()
        {
            return true;
        }
    }
    false
}

impl InProgress {
    pub const fn badge(&self) -> &'static str {
        match self {
            Self::Merge => "MERGING",
            Self::Rebase => "REBASING",
            Self::CherryPick => "CHERRY-PICKING",
            Self::Revert => "REVERTING",
            Self::Bisect => "BISECTING",
        }
    }

    /// A merge or a rebase left in the middle.
    pub const fn unfinished(&self) -> &'static str {
        match self {
            Self::Merge => "a merge is not finished",
            Self::Rebase => "a rebase is not finished",
            Self::CherryPick => "a cherry-pick is not finished",
            Self::Revert => "a revert is not finished",
            Self::Bisect => "a bisect is not finished",
        }
    }
}

fn parse_status(text: &str) -> RepoStatus {
    let mut st = RepoStatus {
        branch: None,
        head: None,
        upstream: None,
        upstream_gone: false,
        unpushed: false,
        ahead: 0,
        behind: 0,
        changes: vec![],
        last_commit: None,
        in_progress: None,
    };
    // `n` space-separated fields: XY first, the path (which may hold spaces) last.
    let entry = |rest: &str, n: usize| {
        let v: Vec<&str> = rest.splitn(n, ' ').collect();
        (v.len() == n).then(|| (v[0].to_string(), v[n - 1].to_string()))
    };
    let mut fields = text.split('\0');
    let mut compared = false;
    while let Some(f) = fields.next() {
        let (xy, path, orig_path, conflicted) = match f.split_once(' ') {
            Some(("#", header)) => {
                match header.split_once(' ') {
                    Some(("branch.oid", v)) => st.head = (v != "(initial)").then(|| v.into()),
                    Some(("branch.head", v)) => st.branch = (v != "(detached)").then(|| v.into()),
                    Some(("branch.upstream", v)) => st.upstream = Some(v.into()),
                    Some(("branch.ab", v)) => {
                        compared = true;
                        for n in v.split(' ') {
                            match n.split_at_checked(1) {
                                Some(("+", a)) => st.ahead = a.parse().unwrap_or(0),
                                Some(("-", b)) => st.behind = b.parse().unwrap_or(0),
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
                continue;
            }
            Some(("1", rest)) => match entry(rest, 8) {
                Some((xy, path)) => (xy, path, None, false),
                None => continue,
            },
            Some(("2", rest)) => match entry(rest, 9) {
                Some((xy, path)) => (xy, path, fields.next().map(String::from), false),
                None => continue,
            },
            Some(("u", rest)) => match entry(rest, 10) {
                Some((xy, path)) => (xy, path, None, true),
                None => continue,
            },
            Some(("?", path)) => ("??".into(), path.into(), None, false),
            _ => continue,
        };
        let mut xy = xy.chars();
        st.changes.push(FileChange {
            path,
            orig_path,
            index: xy.next().unwrap_or('.'),
            worktree: xy.next().unwrap_or('.'),
            conflicted,
        });
    }
    st.upstream_gone = st.head.is_some() && st.upstream.is_some() && !compared;
    st
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;

    #[test]
    fn branch_upstream_ahead_behind_and_last_commit() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let other = sb.clone_pair("other");
        sb.commit(&other, "g", "1\n", "remote 1");
        sb.commit(&other, "g", "2\n", "remote 2");
        sb.git(&other, &["push", "-q"]);
        std::fs::write(work.join("h"), "x\n").unwrap();
        sb.git(&work, &["add", "h"]);
        let mut dated = sb.state.env();
        dated.vars.extend([
            ("GIT_AUTHOR_DATE".into(), "1700000000 +0000".into()),
            ("GIT_COMMITTER_DATE".into(), "1700000000 +0000".into()),
        ]);
        out(&dated, &work, &["commit", "-qm", "local work"], Kind::Write).unwrap();
        let head = sb.git(&work, &["rev-parse", "HEAD"]);
        sb.git(&work, &["fetch", "-q"]);
        sb.git(&work, &["config", "status.aheadBehind", "false"]);

        let st = status(&sb.state.env(), &work).unwrap();
        assert_eq!(st.branch.as_deref(), Some("main"));
        assert_eq!(st.head.as_deref(), Some(head.as_str()));
        assert_eq!(st.upstream.as_deref(), Some("origin/main"));
        assert_eq!((st.ahead, st.behind), (1, 2));
        assert!(!st.upstream_gone);
        assert!(st.changes.is_empty());
        let last = st.last_commit.unwrap();
        assert_eq!(
            (last.sha, last.subject.as_str(), last.author.as_str()),
            (head, "local work", "Test")
        );
        assert_eq!(last.time, 1_700_000_000);
        assert_eq!(st.in_progress, None);

        sb.git(&work, &["update-ref", "-d", "refs/remotes/origin/main"]);
        let st = status(&sb.state.env(), &work).unwrap();
        assert_eq!(st.upstream.as_deref(), Some("origin/main"));
        assert!(st.upstream_gone);
    }

    #[test]
    fn rename_untracked_and_modified() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        sb.commit(&work, "keep", "k\n", "keep");
        sb.git(&work, &["mv", "f", "renamed f"]);
        std::fs::write(work.join("keep"), "changed\n").unwrap();
        std::fs::write(work.join("new file.txt"), "n\n").unwrap();

        let st = status(&sb.state.env(), &work).unwrap();
        let change = |path: &str| st.changes.iter().find(|c| c.path == path).unwrap();
        let r = change("renamed f");
        assert_eq!(
            (r.index, r.worktree, r.orig_path.as_deref()),
            ('R', '.', Some("f"))
        );
        assert_eq!((change("keep").index, change("keep").worktree), ('.', 'M'));
        assert_eq!(
            (
                change("new file.txt").index,
                change("new file.txt").worktree
            ),
            ('?', '?')
        );
        assert_eq!(st.changes.len(), 3);
    }

    #[test]
    fn merge_conflict_shows_conflicted_file_and_merge_in_progress() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        sb.git(&work, &["switch", "-qc", "side"]);
        sb.commit(&work, "f", "side\n", "side");
        sb.git(&work, &["switch", "-q", "main"]);
        sb.commit(&work, "f", "main\n", "main");
        let env = sb.state.env();
        assert_ne!(
            crate::git::runner::run(
                &env,
                &work,
                &["merge", "side"],
                Kind::Write,
                Default::default()
            )
            .unwrap()
            .code,
            0
        );

        let st = status(&env, &work).unwrap();
        assert_eq!(st.in_progress, Some(InProgress::Merge));
        assert_eq!(InProgress::Merge.badge(), "MERGING");
        assert_eq!(InProgress::Rebase.badge(), "REBASING");
        assert_eq!(InProgress::CherryPick.badge(), "CHERRY-PICKING");
        assert_eq!(InProgress::Revert.badge(), "REVERTING");
        assert_eq!(InProgress::Bisect.badge(), "BISECTING");
        let c = &st.changes[0];
        assert_eq!(
            (c.path.as_str(), c.index, c.worktree, c.conflicted),
            ("f", 'U', 'U', true)
        );
    }

    #[test]
    fn empty_and_detached_repos() {
        let sb = Sandbox::new();
        sb.git(sb.dir.path(), &["init", "-q", "empty"]);
        let st = status(&sb.state.env(), &sb.path("empty")).unwrap();
        assert_eq!(
            (st.branch.as_deref(), st.head, st.last_commit),
            (Some("main"), None, None)
        );

        let work = sb.clone_pair("work");
        sb.git(&work, &["switch", "-q", "--detach"]);
        let st = status(&sb.state.env(), &work).unwrap();
        assert_eq!((st.branch, st.upstream), (None, None));
        assert!(st.head.is_some());
    }

    #[test]
    fn unchanged_head_reuses_cached_last_commit() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let env = sb.state.env();

        LOG_SPAWNS.with(|n| n.set(0));
        let first = status(&env, &work).unwrap();
        assert_eq!(LOG_SPAWNS.with(std::cell::Cell::get), 1);
        assert!(first.last_commit.is_some());

        std::fs::write(work.join("dirty.txt"), "x\n").unwrap();
        let second = status(&env, &work).unwrap();
        assert_eq!(LOG_SPAWNS.with(std::cell::Cell::get), 1);
        assert_eq!(second.last_commit, first.last_commit);
        assert_eq!(second.changes.len(), 1);

        let head = sb.commit(&work, "next.txt", "y\n", "next commit");
        let third = status(&env, &work).unwrap();
        assert_eq!(LOG_SPAWNS.with(std::cell::Cell::get), 2);
        assert_eq!(third.head.as_deref(), Some(head.as_str()));
        assert_eq!(
            third.last_commit.as_ref().map(|c| c.subject.as_str()),
            Some("next commit")
        );
    }

    #[test]
    fn unpushed_marks_untracked_branch_with_remote_commits_only() {
        let sb = Sandbox::new();
        let env = sb.state.env();

        let local = sb.path("local");
        std::fs::create_dir(&local).unwrap();
        sb.git(&local, &["init", "-q"]);
        sb.commit(&local, "a.txt", "a\n", "local only");
        assert!(!status(&env, &local).unwrap().unpushed);

        sb.git(
            &local,
            &["remote", "add", "origin", "https://example.invalid/r.git"],
        );
        assert!(status(&env, &local).unwrap().unpushed);

        let work = sb.clone_pair("work");
        assert!(!status(&env, &work).unwrap().unpushed);

        sb.git(&work, &["switch", "-qc", "feat"]);
        assert!(!status(&env, &work).unwrap().unpushed);

        sb.commit(&work, "b.txt", "b\n", "feature commit");
        assert!(status(&env, &work).unwrap().unpushed);

        sb.git(&work, &["switch", "-q", "--detach"]);
        assert!(!status(&env, &work).unwrap().unpushed);

        sb.git(&work, &["switch", "-q", "feat"]);
        sb.git(&work, &["push", "-q", "-u", "origin", "feat"]);
        let pushed = status(&env, &work).unwrap();
        assert!(!pushed.unpushed && pushed.ahead == 0);

        sb.commit(&work, "c.txt", "c\n", "after gone");
        sb.git(&work, &["update-ref", "-d", "refs/remotes/origin/feat"]);
        let gone = status(&env, &work).unwrap();
        assert!(gone.upstream_gone && gone.unpushed);
    }
}

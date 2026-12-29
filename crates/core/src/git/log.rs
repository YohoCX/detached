//! Streamed `git log` with lanes, and the commit queries around it.

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::arg;
use crate::git::diff::literal;
use crate::git::graph::Graph;
use crate::git::runner::{Kind, Opts, out, run};
use crate::git::status::commits;
use crate::state::Cancel;
use crate::types::*;

const BATCH: usize = 500;
const FLUSH: Duration = Duration::from_millis(200);
const CAP: usize = 100_000;

/// Streams `query`'s rows in batches, then `Done` (or `Error`).
pub fn log(
    env: &Env,
    repo: &Path,
    query: &LogQuery,
    query_id: u64,
    cancel: &Cancel,
    emit: &(dyn Fn(LogEvent) + Sync),
) {
    let done = |truncated| LogEvent::Done {
        query_id,
        truncated,
    };
    emit(match stream(env, repo, query, query_id, cancel, emit) {
        Ok(truncated) => done(truncated),
        Err(Error::Cancelled) => done(false),
        Err(e) => LogEvent::Error {
            query_id,
            error: e.to_string(),
        },
    });
}

struct Batch<'a> {
    query_id: u64,
    hash: Option<String>,
    graph: Option<Graph>,
    rows: Vec<LogRow>,
    read: usize,
    cap: usize,
    flush_after: Duration,
    truncated: bool,
    last: Instant,
    cancel: &'a Cancel,
    emit: &'a (dyn Fn(LogEvent) + Sync),
}

impl Batch<'_> {
    fn push(&mut self, line: &[u8]) -> bool {
        if self.cancel.load(Ordering::SeqCst) {
            return false;
        }
        if let Some(h) = &self.hash
            && !line.starts_with(h.as_bytes())
        {
            self.flush_if_due();
            return true;
        }
        if self.read == self.cap {
            self.truncated = true;
            return false;
        }
        let Some(mut row) = parse(line) else {
            return true;
        };
        self.read += 1;
        if let Some(g) = &mut self.graph {
            g.place(&mut row);
        }
        self.rows.push(row);
        if self.rows.len() >= BATCH || self.last.elapsed() >= self.flush_after {
            self.flush();
        }
        !self.cancel.load(Ordering::SeqCst)
    }

    fn flush_if_due(&mut self) {
        if !self.rows.is_empty()
            && !self.truncated
            && self.last.elapsed() >= self.flush_after
            && !self.cancel.load(Ordering::SeqCst)
        {
            self.flush();
        }
    }

    fn flush(&mut self) {
        if !self.rows.is_empty() {
            let rows = std::mem::take(&mut self.rows);
            self.last = Instant::now();
            (self.emit)(LogEvent::Rows {
                query_id: self.query_id,
                rows,
            });
        }
    }
}

fn is_single_file(env: &Env, repo: &Path, refs: &LogRefs, path: &str) -> bool {
    if path.is_empty()
        || path == "."
        || path.ends_with(['/', '\\'])
        || path.starts_with(':')
        || path.contains(['*', '?'])
    {
        return false;
    }
    if let Ok(meta) = std::fs::symlink_metadata(repo.join(path)) {
        return !meta.is_dir();
    }
    let rev = match refs {
        LogRefs::Branch { name } => name.as_str(),
        _ => "HEAD",
    };
    let Ok(rev) = arg(rev) else {
        return false;
    };
    out(
        env,
        repo,
        &["cat-file", "-t", &format!("{rev}:{path}")],
        Kind::Read,
    )
    .map(|t| t.trim() != "tree")
    .unwrap_or(true)
}

fn log_args(
    env: &Env,
    repo: &Path,
    q: &LogQuery,
    cancel: &Cancel,
) -> Result<(Vec<String>, Option<usize>, Option<String>, bool)> {
    let ranged = matches!(&q.refs, LogRefs::Lines { .. });
    let follow = !ranged
        && q.path
            .as_deref()
            .is_some_and(|p| is_single_file(env, repo, &q.refs, p));
    let mut args = vec!["log".into()];
    if !follow {
        args.push("--date-order".into());
    }
    args.push(format!("--format={LOG_FORMAT}"));
    let head = match &q.refs {
        LogRefs::All => {
            args.extend(["--branches", "--remotes", "--tags"].map(Into::into));
            Some(args.len())
        }
        LogRefs::Head => Some(args.len()),
        LogRefs::Branch { name } => {
            args.push(arg(name)?.into());
            None
        }
        LogRefs::Lines {
            revision,
            start,
            end,
            text_version,
        } => {
            let path = q
                .path
                .as_deref()
                .ok_or_else(|| Error::Other("Line history needs a file".into()))?;
            if *start == 0 || start > end || !super::files::relative_path(Path::new(path)) {
                return Err(Error::Other("Invalid line history range".into()));
            }
            let read = |args: &[&str]| -> Result<String> {
                let opts = Opts {
                    cancel: Some(cancel),
                    ..Default::default()
                };
                Ok(run(env, repo, args, Kind::Read, opts)?.ok()?.text())
            };
            let oid = read(&[
                "rev-parse",
                "--verify",
                &format!("{}^{{commit}}", arg(revision)?),
            ])?;
            let spec = format!("{}:{path}", oid.trim());
            let size = read(&["cat-file", "-s", &spec])?;
            if size
                .trim()
                .parse::<u64>()
                .ok()
                .is_none_or(|n| n > super::diff::MAX_SIZE)
            {
                return Err(Error::Other(
                    "The committed file is too large for line history".into(),
                ));
            }
            let blob = read(&["cat-file", "--filters", &spec])?;
            if super::diff::text_version(&blob.replace("\r\n", "\n")) != *text_version {
                return Err(Error::Other(
                    "Open the committed version of the file to view its line history".into(),
                ));
            }
            args.extend([
                "--no-patch".into(),
                "-L".into(),
                format!("{start},{end}:{path}"),
                oid.trim().into(),
            ]);
            None
        }
    };
    if head.is_some() {
        args.push("HEAD".into());
    }
    let text = q.text.as_deref().filter(|t| !ranged && !t.is_empty());
    let author = q.author.as_deref().filter(|a| !ranged && !a.is_empty());
    // Hex text is taken as a hash only, even when it is also a word ("defaced").
    let hash = text
        .filter(|t| (7..=40).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase);
    if let (Some(t), None) = (text, &hash) {
        args.extend(["-i".into(), "-F".into(), format!("--grep={t}")]);
    }
    if let Some(a) = author {
        args.extend(["-F".into(), format!("--author={a}")]);
    }
    if !ranged {
        if follow {
            args.push("--follow".into());
        } else if q.path.is_some() {
            args.push("--parents".into());
        }
        args.push("--".into());
        args.extend(q.path.clone());
    }
    Ok((args, head, hash, follow))
}

/// Whether the cap cut the history short.
fn stream(
    env: &Env,
    repo: &Path,
    q: &LogQuery,
    query_id: u64,
    cancel: &Cancel,
    emit: &(dyn Fn(LogEvent) + Sync),
) -> Result<bool> {
    stream_with(env, repo, q, query_id, cancel, (CAP, FLUSH), emit)
}

fn stream_with(
    env: &Env,
    repo: &Path,
    q: &LogQuery,
    query_id: u64,
    cancel: &Cancel,
    (cap, flush_after): (usize, Duration),
    emit: &(dyn Fn(LogEvent) + Sync),
) -> Result<bool> {
    let (args, head, hash, follow) = log_args(env, repo, q, cancel)?;
    let ranged = matches!(&q.refs, LogRefs::Lines { .. });
    let text = q.text.as_deref().filter(|t| !ranged && !t.is_empty());
    let author = q.author.as_deref().filter(|a| !ranged && !a.is_empty());
    let graph = (!ranged && !follow && text.is_none() && author.is_none()).then(Graph::default);
    let st = Mutex::new(Batch {
        query_id,
        hash,
        graph,
        rows: Vec::new(),
        read: 0,
        cap,
        flush_after,
        truncated: false,
        last: Instant::now(),
        cancel,
        emit,
    });
    let on_line = |l: &[u8]| st.lock().unwrap().push(l);
    let on_tick = || st.lock().unwrap().flush_if_due();
    let mut args: Vec<&str> = args.iter().map(String::as_str).collect();
    let run_log = |args: &[&str]| -> Result<()> {
        let opts = Opts {
            cancel: Some(cancel),
            lines: Some(&on_line),
            tick: Some(&on_tick),
            read_limit: Some(Duration::MAX),
            ..Default::default()
        };
        let output = run(env, repo, args, Kind::Read, opts)?;
        if cancel.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        output.ok().map(drop)
    };
    if let Err(error) = run_log(&args) {
        let flush_err = |err: Error| {
            if !matches!(err, Error::Cancelled) {
                st.lock().unwrap().flush();
            }
            Err(err)
        };
        let Some(head) = head.filter(|_| !cancel.load(Ordering::SeqCst)) else {
            return flush_err(error);
        };
        let unborn = out(
            env,
            repo,
            &[
                "status",
                "--porcelain=v2",
                "--branch",
                "--untracked-files=no",
            ],
            Kind::Read,
        )
        .is_ok_and(|status| status.lines().any(|line| line == "# branch.oid (initial)"));
        if !unborn {
            return flush_err(error);
        }
        if matches!(q.refs, LogRefs::Head) {
            return Ok(false);
        }
        // An unborn checkout can still have other local or remote refs.
        args.remove(head);
        if let Err(error) = run_log(&args) {
            return flush_err(error);
        }
    }
    let mut batch = st.into_inner().unwrap();
    batch.flush();
    Ok(batch.truncated)
}

/// One `LOG_FORMAT` line.
fn parse(l: &[u8]) -> Option<LogRow> {
    let l = String::from_utf8_lossy(l);
    let f: Vec<&str> = l.splitn(7, '\x1f').collect();
    let [sha, parents, author, email, time, refs, subject] = f[..] else {
        return None;
    };
    let words = |s: &str, sep| {
        s.split(sep)
            .filter(|w: &&str| !w.is_empty())
            .map(String::from)
            .collect()
    };
    Some(LogRow {
        sha: sha.into(),
        parents: words(parents, " "),
        author: author.into(),
        email: email.into(),
        time: time.parse().ok()?,
        refs: words(refs, ", "),
        subject: subject.into(),
        column: 0,
        color: 0,
        top: vec![],
        bottom: vec![],
    })
}

pub fn commit_details(env: &Env, repo: &Path, sha: &str) -> Result<CommitDetails> {
    let format = "--format=%H%x00%P%x00%an%x00%ae%x00%at%x00%cn%x00%ce%x00%ct%x00%B";
    let s = out(
        env,
        repo,
        &["log", "-1", format, arg(sha)?, "--"],
        Kind::Read,
    )?;
    let f: Vec<&str> = s.splitn(9, '\0').collect();
    let [
        sha,
        parents,
        author,
        author_email,
        at,
        committer,
        committer_email,
        ct,
        message,
    ] = f[..]
    else {
        return Err(Error::Other(format!("no commit {sha}")));
    };
    Ok(CommitDetails {
        sha: sha.into(),
        parents: parents.split_whitespace().map(String::from).collect(),
        author: author.into(),
        author_email: author_email.into(),
        author_time: at.parse().unwrap_or_default(),
        committer: committer.into(),
        committer_email: committer_email.into(),
        committer_time: ct.parse().unwrap_or_default(),
        message: message.trim_end().into(),
    })
}

/// First-line subjects for whichever `shas` exist in `repo`.
pub fn commit_subjects(env: &Env, repo: &Path, shas: &[String]) -> Result<Vec<(String, String)>> {
    let valid: Vec<&str> = shas
        .iter()
        .map(String::as_str)
        .filter(|s| s.len() >= 7 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .collect();
    if valid.is_empty() {
        return Ok(vec![]);
    }
    let parse = |text: &str| {
        text.lines()
            .filter_map(|line| {
                let (sha, subject) = line.split_once('\0')?;
                Some((sha.into(), subject.into()))
            })
            .collect::<Vec<_>>()
    };
    let mut args = vec![
        "rev-list",
        "--no-walk",
        "--ignore-missing",
        "--format=%H%x00%s",
    ];
    args.extend(&valid);
    if let Ok(text) = out(env, repo, &args, Kind::Read) {
        return Ok(parse(&text));
    }
    let mut found = Vec::new();
    for sha in valid {
        if let Ok(text) = out(
            env,
            repo,
            &["log", "-1", "--format=%H%x00%s", sha, "--"],
            Kind::Read,
        ) {
            found.extend(parse(&text));
        }
    }
    Ok(found)
}

/// `git branch -a --contains`, without the detached HEAD entry and symbolic refs like `origin/HEAD`.
pub fn branches_containing(env: &Env, repo: &Path, sha: &str) -> Result<Vec<String>> {
    let args = [
        "branch",
        "-a",
        "--contains",
        arg(sha)?,
        "--format=%(refname:short)\t%(symref)",
    ];
    Ok(out(env, repo, &args, Kind::Read)?
        .lines()
        .filter_map(|l| l.strip_suffix('\t'))
        .filter(|b| !b.starts_with('('))
        .map(String::from)
        .collect())
}

pub fn merge_base(env: &Env, repo: &Path, a: &str, b: &str) -> Result<String> {
    let o = run(
        env,
        repo,
        &["merge-base", arg(a)?, arg(b)?],
        Kind::Read,
        Opts::default(),
    )?;
    if o.code == 1 {
        return Err(Error::Other(format!("{a} and {b} have no common commit")));
    }
    Ok(o.ok()?.text().trim().into())
}

pub fn range_log(env: &Env, repo: &Path, base: &str, head: &str) -> Result<Vec<CommitSummary>> {
    commits(
        env,
        repo,
        &[&format!("{}..{}", arg(base)?, arg(head)?), "--"],
    )
}

pub fn hunk_ranges(
    env: &Env,
    repo: &Path,
    base: &str,
    head: &str,
    path: &str,
    orig_path: Option<&str>,
) -> Result<Vec<Hunk>> {
    let mut args = vec![
        "diff",
        "-U3",
        "-M",
        "--diff-algorithm=myers",
        arg(base)?,
        arg(head)?,
        "--",
    ];
    let paths: Vec<_> = orig_path.into_iter().chain([path]).map(literal).collect();
    args.extend(paths.iter().map(String::as_str));
    Ok(out(env, repo, &args, Kind::Read)?
        .lines()
        .filter_map(hunk)
        .collect())
}

/// `@@ -1,3 +1,4 @@`; a missing count is 1.
fn hunk(l: &str) -> Option<Hunk> {
    let (old, new) = l
        .strip_prefix("@@ -")?
        .split_once(" @@")?
        .0
        .split_once(" +")?;
    let range = |s: &str| -> Option<(u32, u32)> {
        let (start, n) = s.split_once(',').unwrap_or((s, "1"));
        Some((start.parse().ok()?, n.parse().ok()?))
    };
    let ((old_start, old_lines), (new_start, new_lines)) = (range(old)?, range(new)?);
    Some(Hunk {
        old_start,
        old_lines,
        new_start,
        new_lines,
    })
}

#[cfg(test)]
mod tests;

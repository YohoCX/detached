//! Each participant's tree: a trusted run's pinned worktree and finders' worktrees under the data
//! tier, an untrusted run's export from raw Git objects under the per-user untrusted root, and what
//! a run's end does with them.

use std::fs;
use std::path::{Path, PathBuf};

use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::runner::{self, Cred, Kind, Opts, out};
use crate::git::{locked, locked_pair, worktree};
use crate::state::AppState;

pub const PREFIX: &str = "detached-run";

/// A trusted run's trees: `data/trees/trusted/<run>/`.
pub fn trusted_root(core: &AppState, run: &str) -> PathBuf {
    core.data_dir.join("trees/trusted").join(run)
}

/// Refuses a run or a Fix when a branch named `prefix` keeps git from making refs under it.
pub fn check_prefix(env: &Env, repo: &Path, prefix: &str) -> Result<()> {
    let r = runner::run(
        env,
        repo,
        &[
            "rev-parse",
            "--verify",
            "-q",
            &format!("refs/heads/{prefix}"),
        ],
        Kind::Read,
        Opts::default(),
    )?;
    match r.code {
        0 => Err(Error::Other(format!(
            "A branch named {prefix} exists, so git cannot make the {prefix}/… branches. Rename it to go on."
        ))),
        _ => Ok(()),
    }
}

/// The run's pinned tree: a detached worktree at `sha`, made with hooks off.
pub fn pinned(core: &AppState, repo: &Path, run: &str, sha: &str) -> Result<PathBuf> {
    let path = trusted_root(core, run).join("pinned");
    add(core, repo, &["worktree", "add", "--detach", &s(&path), sha])?;
    Ok(path)
}

/// A finder's worktree on its own branch at `sha`.
pub fn finder(
    core: &AppState,
    repo: &Path,
    run: &str,
    who: &str,
    sha: &str,
) -> Result<(PathBuf, String)> {
    let path = trusted_root(core, run).join("finders").join(who);
    let branch = format!("{PREFIX}/{run}/{who}");
    add(
        core,
        repo,
        &["worktree", "add", "-b", &branch, &s(&path), sha],
    )?;
    Ok((path, branch))
}

fn add(core: &AppState, repo: &Path, args: &[&str]) -> Result<()> {
    crate::knowledge::require_writable(core, repo)?;
    let env = core.env();
    locked(core, repo, || worktree::hookless(&env, repo, args))
}

fn s(p: &Path) -> String {
    p.display().to_string()
}

/// Removes a worktree, changes and all.
pub fn remove(core: &AppState, repo: &Path, path: &Path) -> Result<()> {
    crate::knowledge::require_writable(core, repo)?;
    let env = core.env();
    let p = s(path);
    locked(core, repo, || {
        worktree::hookless(&env, repo, &["worktree", "remove", "--force", &p])
    })?;
    _ = fs::remove_dir_all(path);
    Ok(())
}

/// Removes a trusted run's folder as far as it is empty: a finder's tree with changes stays.
pub fn prune(core: &AppState, run: &str) {
    let root = trusted_root(core, run);
    _ = fs::remove_dir(root.join("finders"));
    _ = fs::remove_dir(root);
}

/// What a run's end leaves of a finder.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Left {
    /// No commits and no changes: worktree and branch removed.
    Nothing,
    /// Commits and a clean tree: the branch kept.
    Branch,
    /// Uncommitted changes: the worktree and the branch kept.
    Dirty,
}

/// A finder's tree at the run's end, against the subject's `sha`.
pub fn finish(core: &AppState, repo: &Path, path: &Path, branch: &str, sha: &str) -> Result<Left> {
    let env = core.env();
    let dirty = !out(
        &env,
        path,
        &["status", "--porcelain", "--untracked-files=all"],
        Kind::Read,
    )?
    .trim()
    .is_empty();
    if dirty {
        return Ok(Left::Dirty);
    }
    let head = out(&env, path, &["rev-parse", "HEAD"], Kind::Read)?;
    remove(core, repo, path)?;
    if head.trim() != sha {
        return Ok(Left::Branch);
    }
    locked(core, repo, || {
        worktree::hookless(&env, repo, &["branch", "-D", branch])
    })?;
    Ok(Left::Nothing)
}

/// Fast-forwards the local branch `subject` to the finder's `branch`, with hooks off: refused when
/// the subject's worktree is dirty or it is not a fast-forward. Nothing is pushed.
pub fn merge(core: &AppState, repo: &Path, subject: &str, branch: &str) -> Result<()> {
    merge_at(core, repo, subject, branch, None)
}

pub(super) fn merge_at(
    core: &AppState,
    repo: &Path,
    subject: &str,
    branch: &str,
    head: Option<&str>,
) -> Result<()> {
    merge_with(core, repo, subject, branch, head, || {})
}

fn merge_with(
    core: &AppState,
    repo: &Path,
    subject: &str,
    branch: &str,
    head: Option<&str>,
    on_tree_lock: impl FnOnce(),
) -> Result<()> {
    crate::knowledge::require_writable(core, repo)?;
    let env = core.env();
    let mut on_tree_lock = Some(on_tree_lock);
    for _ in 0..4 {
        let checked_out = checkout_of(&env, repo, subject)?;
        let target = checked_out.as_deref().unwrap_or(repo);
        let merged = locked_pair(core, repo, target, || {
            let current = checkout_of(&env, repo, subject)?;
            if current.as_deref().map(crate::os::real)
                != checked_out.as_deref().map(crate::os::real)
            {
                return Ok(false);
            }
            let to = out(
                &env,
                repo,
                &["rev-parse", "--verify", &format!("refs/heads/{branch}")],
                Kind::Read,
            )?;
            let from = out(
                &env,
                repo,
                &["rev-parse", "--verify", &format!("refs/heads/{subject}")],
                Kind::Read,
            )?;
            let (to, from) = (to.trim(), from.trim());
            if head.is_some_and(|head| head != to) {
                return Err(Error::Other(
                    "The Fix commit changed. Review it again.".into(),
                ));
            }
            let ff = runner::run(
                &env,
                repo,
                &["merge-base", "--is-ancestor", from, to],
                Kind::Read,
                Opts::default(),
            )?;
            if ff.code != 0 {
                return Err(Error::Other(format!(
                    "{branch} is not a fast-forward of {subject}: merge it with git"
                )));
            }
            match &current {
                Some(tree) => {
                    if let Some(hook) = on_tree_lock.take() {
                        hook();
                    }
                    let st = out(&env, tree, &["status", "--porcelain"], Kind::Read)?;
                    if !st.trim().is_empty() {
                        return Err(Error::Other(format!(
                            "{subject}'s worktree has changes: commit or stash them first"
                        )));
                    }
                    worktree::hookless(&env, tree, &["merge", "--ff-only", "-q", to])?;
                }
                None => {
                    let r = format!("refs/heads/{subject}");
                    worktree::hookless(
                        &env,
                        repo,
                        &["update-ref", "-m", "detached: merge finder", &r, to, from],
                    )?;
                }
            }
            Ok(true)
        })?;
        if merged {
            return Ok(());
        }
    }
    Err(Error::Other(format!(
        "{subject}'s checkout changed while merging. Try again."
    )))
}

/// The worktree that has `branch` checked out.
fn checkout_of(env: &Env, repo: &Path, branch: &str) -> Result<Option<PathBuf>> {
    let list = out(env, repo, &["worktree", "list", "--porcelain"], Kind::Read)?;
    let mut tree = None;
    for line in list.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            tree = Some(PathBuf::from(p));
        } else if line == format!("branch refs/heads/{branch}") {
            return Ok(tree);
        }
    }
    Ok(None)
}

/// Deletes a kept finder branch and its worktree, if it kept one.
pub fn discard(core: &AppState, repo: &Path, branch: &str) -> Result<()> {
    crate::knowledge::require_writable(core, repo)?;
    let env = core.env();
    if let Some(tree) = checkout_of(&env, repo, branch)? {
        remove(core, repo, &tree)?;
    }
    locked(core, repo, || {
        worktree::hookless(&env, repo, &["branch", "-D", branch])
    })
}

/// A worktree's own state for the verifiers' check: HEAD, the index's entries and the status with
/// untracked files, ignored ones left out.
pub fn state(env: &Env, tree: &Path) -> Result<String> {
    let run = |args: &[&str]| out(env, tree, args, Kind::Read);
    Ok([
        run(&["rev-parse", "HEAD"])?,
        run(&["ls-files", "-s"])?,
        run(&["status", "--porcelain", "--untracked-files=all"])?,
    ]
    .concat())
}

/// git with hooks, global and system config off, for reading a hostile subject.
fn bare(env: &Env, repo: &Path, args: &[&str], input: Option<Vec<u8>>) -> Result<Vec<u8>> {
    bare_limited(env, repo, args, input, None)
}

fn bare_limited(
    env: &Env,
    repo: &Path,
    args: &[&str],
    input: Option<Vec<u8>>,
    max_stdout: Option<usize>,
) -> Result<Vec<u8>> {
    let none = tempfile::tempdir()?;
    let cred = Cred {
        args: vec![
            "-c".into(),
            format!("core.hooksPath={}", none.path().display()),
        ],
        env: vec![
            ("GIT_CONFIG_GLOBAL".into(), null()),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            ("GIT_LFS_SKIP_SMUDGE".into(), "1".into()),
        ],
    };
    let opts = Opts {
        cred: Some(&cred),
        input,
        max_stdout,
        ..Opts::default()
    };
    Ok(runner::run(env, repo, args, Kind::Write, opts)?
        .ok()?
        .stdout)
}

fn null() -> String {
    match cfg!(windows) {
        true => "NUL".into(),
        false => "/dev/null".into(),
    }
}

const DIFF_LIMIT: usize = 16 * 1024 * 1024;

/// `base`..`head`'s diff of `paths` or of everything, from raw blobs: no textconv, no external
/// diff, no filter, hooks and the user's config off.
pub fn diff(env: &Env, repo: &Path, base: &str, head: &str, paths: &[&str]) -> Result<String> {
    let (base, head) = (crate::git::arg(base)?, crate::git::arg(head)?);
    let mut args = vec![
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        base,
        head,
        "--",
    ];
    args.extend(paths);
    match bare_limited(env, repo, &args, None, Some(DIFF_LIMIT)) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(Error::OutputLimit { .. }) => Err(Error::Other(
            "Diff is too large (exceeds 16 MiB); select a narrower path.".into(),
        )),
        Err(e) => Err(e),
    }
}

/// Resolves the commits named in read results.
pub fn revision(env: &Env, repo: &Path, name: &str) -> Result<String> {
    let name = format!("{}^{{commit}}", crate::git::arg(name)?);
    let bytes = bare(
        env,
        repo,
        &["rev-parse", "--verify", "--end-of-options", &name],
        None,
    )?;
    Ok(String::from_utf8_lossy(&bytes).trim().into())
}

const READ_LIMIT: u64 = 256 * 1024;

fn read_bytes(env: &Env, repo: &Path, rev: Option<&str>, path: &str) -> Result<Option<Vec<u8>>> {
    use std::io::Read;
    if !crate::git::files::working_file(repo, path) {
        return Err(Error::Other(
            "Use a file path inside the selected repository.".into(),
        ));
    }
    let bytes = if let Some(rev) = rev {
        let spec = format!("{}:{path}", crate::git::arg(rev)?);
        let size = match bare(env, repo, &["cat-file", "-s", &spec], None) {
            Ok(size) => String::from_utf8_lossy(&size)
                .trim()
                .parse::<u64>()
                .unwrap_or(READ_LIMIT + 1),
            Err(Error::Git { .. }) => return Ok(None),
            Err(e) => return Err(e),
        };
        if size > READ_LIMIT {
            return Err(Error::Other(
                "File exceeds the read tool's 256 KiB limit.".into(),
            ));
        }
        bare(env, repo, &["cat-file", "blob", &spec], None)?
    } else {
        let full_path = repo.join(path);
        let metadata = match fs::symlink_metadata(&full_path) {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if metadata.is_symlink() {
            fs::read_link(&full_path)?
                .display()
                .to_string()
                .into_bytes()
        } else if metadata.is_file() {
            let root = repo.canonicalize()?;
            let full_path = full_path.canonicalize()?;
            if !full_path.starts_with(root) {
                return Err(Error::Other(
                    "File is outside the selected repository.".into(),
                ));
            }
            let mut bytes = Vec::new();
            fs::File::open(full_path)?
                .take(READ_LIMIT + 1)
                .read_to_end(&mut bytes)?;
            bytes
        } else {
            return Ok(None);
        }
    };
    if bytes.len() as u64 > READ_LIMIT {
        return Err(Error::Other(
            "File exceeds the read tool's 256 KiB limit.".into(),
        ));
    }
    Ok(Some(bytes))
}

pub fn read_text(env: &Env, repo: &Path, rev: Option<&str>, path: &str) -> Result<Option<String>> {
    read_bytes(env, repo, rev, path)?
        .map(|bytes| {
            String::from_utf8(bytes)
                .map_err(|_| Error::Other("This file is not UTF-8 text.".into()))
        })
        .transpose()
}

/// A patch between raw Git blobs and the working files, without filters or external diff.
pub fn working_diff(env: &Env, repo: &Path, base: &str, path: Option<&str>) -> Result<String> {
    let status = crate::git::status::status(env, repo)?;
    let base = revision(env, repo, base)?;
    let mut names = std::collections::BTreeSet::new();
    for file in &status.changes {
        names.insert(file.path.clone());
        names.extend(file.orig_path.clone());
    }
    if let Some(head) = status.head.filter(|head| head != &base) {
        let changed = bare(
            env,
            repo,
            &[
                "diff",
                "--name-only",
                "-z",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                &base,
                &head,
                "--",
            ],
            None,
        )?;
        names.extend(
            String::from_utf8_lossy(&changed)
                .split_terminator('\0')
                .map(String::from),
        );
    }
    let selected = Path::new(path.unwrap_or(""));
    let snapshots = tempfile::tempdir()?;
    let left = snapshots.path().join("before");
    let right = snapshots.path().join("after");
    fs::create_dir(&left)?;
    fs::create_dir(&right)?;
    let mut total = 0;
    for name in names
        .iter()
        .filter(|name| Path::new(name).starts_with(selected))
    {
        let old = read_bytes(env, repo, Some(&base), name)?;
        let new = read_bytes(env, repo, None, name)?;
        for (root, bytes) in [(&left, old), (&right, new)] {
            if let Some(bytes) = bytes {
                total += bytes.len();
                if total > 2 * 1024 * 1024 {
                    return Err(Error::Other(
                        "Select a narrower path to read the working diff.".into(),
                    ));
                }
                let file = root.join(name);
                if let Some(parent) = file.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(file, bytes)?;
            }
        }
    }
    let patch = runner::run(
        env,
        snapshots.path(),
        &[
            "diff",
            "--no-index",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--",
            "before",
            "after",
        ],
        Kind::Read,
        Opts::default(),
    )?;
    if !matches!(patch.code, 0 | 1) {
        patch.ok()?;
        return Ok(String::new());
    }
    let text = String::from_utf8_lossy(&patch.stdout);
    Ok(text
        .split_inclusive('\n')
        .map(|line| {
            if line.starts_with("diff --git ")
                || line.starts_with("--- ")
                || line.starts_with("+++ ")
            {
                line.replace("a/before/", "a/").replace("b/after/", "b/")
            } else {
                line.to_owned()
            }
        })
        .collect())
}

/// The commits of `range`, newest first: sha, author and subject.
pub fn log(env: &Env, repo: &Path, range: &str, limit: usize) -> Result<Vec<[String; 3]>> {
    let n = format!("-{limit}");
    let args = [
        "log",
        &n,
        "--format=%H%x00%an%x00%s",
        crate::git::arg(range)?,
        "--",
    ];
    let text = String::from_utf8_lossy(&bare(env, repo, &args, None)?).into_owned();
    let rows = text.lines().filter_map(|l| {
        let mut f = l.splitn(3, '\0').map(String::from);
        Some([f.next()?, f.next()?, f.next()?])
    });
    Ok(rows.collect())
}

/// Lines of `rev`'s files that match `pattern`, read from raw blobs: path, line and text.
pub fn search(
    env: &Env,
    repo: &Path,
    rev: &str,
    pattern: &str,
    limit: usize,
) -> Result<Vec<(String, u32, String)>> {
    let rev = crate::git::arg(rev)?;
    let args = [
        "grep",
        "-n",
        "-I",
        "--no-textconv",
        "--no-color",
        "-e",
        pattern,
        rev,
        "--",
    ];
    let text = match bare(env, repo, &args, None) {
        Ok(out) => String::from_utf8_lossy(&out).into_owned(),
        // No match is git grep's exit 1.
        Err(Error::Git { code: 1, .. }) => String::new(),
        Err(e) => return Err(e),
    };
    let rows = text.lines().take(limit).filter_map(|l| {
        let l = l.strip_prefix(rev)?.strip_prefix(':')?;
        let (path, rest) = l.split_once(':')?;
        let (line, text) = rest.split_once(':')?;
        Some((path.into(), line.parse().ok()?, text.into()))
    });
    Ok(rows.collect())
}

pub fn search_worktree(
    env: &Env,
    repo: &Path,
    pattern: &str,
    limit: usize,
) -> Result<Vec<(String, u32, String)>> {
    let args = [
        "grep",
        "-n",
        "-I",
        "-z",
        "--full-name",
        "--untracked",
        "--exclude-standard",
        "--no-textconv",
        "--no-color",
        "-e",
        pattern,
        "--",
    ];
    let bytes = match bare(env, repo, &args, None) {
        Ok(bytes) => bytes,
        Err(Error::Git { code: 1, .. }) => return Ok(vec![]),
        Err(e) => return Err(e),
    };
    let mut remaining = bytes.as_slice();
    let mut rows = Vec::new();
    while !remaining.is_empty() && rows.len() < limit {
        let Some(path_end) = remaining.iter().position(|byte| *byte == 0) else {
            break;
        };
        let path = String::from_utf8_lossy(&remaining[..path_end]);
        remaining = &remaining[path_end + 1..];
        let Some(line_end) = remaining.iter().position(|byte| *byte == 0) else {
            break;
        };
        let line = String::from_utf8_lossy(&remaining[..line_end]).parse();
        remaining = &remaining[line_end + 1..];
        let text_end = remaining
            .iter()
            .position(|byte| *byte == b'\n')
            .unwrap_or(remaining.len());
        if let Ok(line) = line {
            rows.push((
                path.into_owned(),
                line,
                String::from_utf8_lossy(&remaining[..text_end]).into_owned(),
            ));
        }
        remaining = &remaining[(text_end + 1).min(remaining.len())..];
    }
    Ok(rows)
}

/// A tree entry: mode, object id, size and path.
pub struct Entry {
    pub mode: String,
    pub oid: String,
    pub size: u64,
    pub path: String,
}

/// The entries of `sha`'s tree under `paths` (all when empty), as git stores them.
pub fn entries(env: &Env, repo: &Path, sha: &str, paths: &[&str]) -> Result<Vec<Entry>> {
    let mut args = vec!["ls-tree", "-r", "-z", "-l", "--full-tree", sha, "--"];
    args.extend(paths);
    let raw = bare(env, repo, &args, None)?;
    let entries = raw
        .split(|b| *b == 0)
        .filter(|e| !e.is_empty())
        .filter_map(|e| {
            let e = String::from_utf8_lossy(e);
            let (meta, path) = e.split_once('\t')?;
            let mut m = meta.split_whitespace();
            let (mode, _, oid, size) = (m.next()?, m.next()?, m.next()?, m.next()?);
            Some(Entry {
                mode: mode.into(),
                oid: oid.into(),
                size: size.parse().unwrap_or(0),
                path: path.into(),
            })
        });
    Ok(entries.collect())
}

/// The raw bytes of `oids`, read in batches without any filter.
pub fn blobs(env: &Env, repo: &Path, oids: &[&str]) -> Result<Vec<Vec<u8>>> {
    let mut all = vec![];
    for chunk in oids.chunks(256) {
        let input = chunk
            .iter()
            .map(|o| format!("{o}\n"))
            .collect::<String>()
            .into_bytes();
        let out = bare(env, repo, &["cat-file", "--batch"], Some(input))?;
        let mut rest = &out[..];
        for _ in chunk {
            let nl = rest.iter().position(|b| *b == b'\n').ok_or_else(torn)?;
            let head = String::from_utf8_lossy(&rest[..nl]);
            let size: usize = head
                .rsplit(' ')
                .next()
                .and_then(|n| n.parse().ok())
                .ok_or_else(torn)?;
            let body = rest.get(nl + 1..nl + 1 + size).ok_or_else(torn)?;
            all.push(body.to_vec());
            rest = rest.get(nl + 2 + size..).unwrap_or_default();
        }
    }
    Ok(all)
}

fn torn() -> Error {
    Error::Other("git cat-file answered short".into())
}

/// Writes `sha`'s tree into the empty folder `dest` from raw objects: no checkout, no filter, no
/// `.git`; executable bits and symlinks as git stores them, a submodule an empty folder.
#[cfg(unix)]
pub fn export(
    env: &Env,
    repo: &Path,
    sha: &str,
    dest: &Path,
    cancelled: &dyn Fn() -> bool,
) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, symlink};
    let all = entries(env, repo, sha, &[])?;
    fs::create_dir_all(dest)?;
    for e in all.iter().filter(|e| e.mode == "160000") {
        dir(dest, &e.path)?;
        fs::create_dir(dest.join(&e.path))?;
    }
    let files: Vec<&Entry> = all.iter().filter(|e| e.mode != "160000").collect();
    // A batch at a time, so a cancel stops it between batches.
    for batch in files.chunks(256) {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let oids: Vec<&str> = batch.iter().map(|e| e.oid.as_str()).collect();
        for (e, body) in batch.iter().zip(blobs(env, repo, &oids)?) {
            let parent = dir(dest, &e.path)?;
            let path = parent.join(Path::new(&e.path).file_name().unwrap_or_default());
            match e.mode.as_str() {
                "120000" => symlink(String::from_utf8_lossy(&body).as_ref(), &path)?,
                mode => {
                    let perm = if mode == "100755" { 0o755 } else { 0o644 };
                    let mut f = fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .mode(perm)
                        .open(&path)?;
                    f.write_all(&body)?;
                }
            }
        }
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn export(_: &Env, _: &Path, _: &str, _: &Path, _: &dyn Fn() -> bool) -> Result<()> {
    Err(Error::Other(
        "An untrusted run needs WSL here, which this build does not run yet".into(),
    ))
}

#[cfg(unix)]
/// `rel`'s parent under `dest`, made as plain folders: a path that leaves `dest`, names `.git` or
/// goes through a link is refused.
fn dir(dest: &Path, rel: &str) -> Result<PathBuf> {
    let bad = || Error::Other(format!("The subject's tree has an unsafe path: {rel}"));
    let parts: Vec<&str> = rel.split('/').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == "." || *p == ".." || p.eq_ignore_ascii_case(".git"))
    {
        return Err(bad());
    }
    let mut at = dest.to_path_buf();
    for p in &parts[..parts.len() - 1] {
        at.push(p);
        match fs::symlink_metadata(&at) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Err(bad()),
            Err(_) => fs::create_dir(&at)?,
        }
    }
    Ok(at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;

    fn repo(sb: &Sandbox) -> PathBuf {
        let repo = sb.path("r");
        fs::create_dir(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        sb.commit(&repo, "a.txt", "a\n", "init");
        repo
    }

    #[test]
    fn finders_keep_branches_with_commits_and_trees_with_changes() {
        let sb = Sandbox::new();
        let repo = repo(&sb);
        let sha = sb.git(&repo, &["rev-parse", "HEAD"]);
        let st = &sb.state;
        let pin = pinned(st, &repo, "run1", &sha).unwrap();
        assert!(pin.join("a.txt").is_file());
        let [(idle, b1), (work, b2), (dirty, b3)] =
            ["idle", "work", "dirty"].map(|w| finder(st, &repo, "run1", w, &sha).unwrap());
        sb.commit(&work, "b.txt", "b\n", "work");
        fs::write(dirty.join("c.txt"), "c").unwrap();
        assert_eq!(finish(st, &repo, &idle, &b1, &sha).unwrap(), Left::Nothing);
        assert_eq!(finish(st, &repo, &work, &b2, &sha).unwrap(), Left::Branch);
        assert_eq!(finish(st, &repo, &dirty, &b3, &sha).unwrap(), Left::Dirty);
        let branches = sb.git(&repo, &["branch", "--format=%(refname:short)"]);
        assert!(!branches.contains("idle") && branches.contains(&b2) && branches.contains(&b3));
        assert!(!idle.exists() && !work.exists() && dirty.exists());
        merge(st, &repo, "main", &b2).unwrap();
        assert!(
            sb.path("r/b.txt").is_file(),
            "main's checkout moved with it"
        );
        let second = finder(st, &repo, "run2", "x", &sha).unwrap();
        sb.commit(&second.0, "d.txt", "d\n", "other");
        let e = merge(st, &repo, "main", &second.1).unwrap_err();
        assert!(e.to_string().contains("not a fast-forward"));
        discard(st, &repo, &b3).unwrap();
        assert!(!dirty.exists());
        remove(st, &repo, &pin).unwrap();
        assert!(!pin.exists());
    }

    #[test]
    fn a_branch_named_like_the_prefix_refuses_the_run() {
        let sb = Sandbox::new();
        let repo = repo(&sb);
        check_prefix(&sb.state.env(), &repo, PREFIX).unwrap();
        sb.git(&repo, &["branch", PREFIX]);
        assert!(check_prefix(&sb.state.env(), &repo, PREFIX).is_err());
    }

    #[test]
    fn a_dirty_subject_worktree_refuses_the_merge() {
        let sb = Sandbox::new();
        let repo = repo(&sb);
        let sha = sb.git(&repo, &["rev-parse", "HEAD"]);
        let (tree, b) = finder(&sb.state, &repo, "run", "w", &sha).unwrap();
        sb.commit(&tree, "b.txt", "b\n", "work");
        fs::write(repo.join("a.txt"), "changed").unwrap();
        assert!(
            merge(&sb.state, &repo, "main", &b)
                .unwrap_err()
                .to_string()
                .contains("changes")
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_export_runs_no_filter_or_hook_and_keeps_modes_and_links() {
        use std::os::unix::fs::PermissionsExt;
        let sb = Sandbox::new();
        let repo = repo(&sb);
        let marker = sb.path("filter-ran");
        let filter = format!("sh -c 'touch {}; cat'", marker.display());
        sb.git(&repo, &["config", "filter.lfs.smudge", &filter]);
        sb.git(&repo, &["config", "filter.lfs.process", &filter]);
        fs::write(repo.join(".gitattributes"), "*.bin filter=lfs\n").unwrap();
        fs::write(
            repo.join("x.bin"),
            "version https://git-lfs.github.com/spec/v1\n",
        )
        .unwrap();
        fs::write(repo.join("run.sh"), "#!/bin/sh\n").unwrap();
        fs::set_permissions(repo.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink("a.txt", repo.join("link")).unwrap();
        sb.git(&repo, &["add", "-A"]);
        sb.git(&repo, &["commit", "-qm", "more"]);
        sb.hook(
            &repo,
            "post-checkout",
            &format!("touch {}", marker.display()),
        );
        _ = fs::remove_file(&marker);
        let sha = sb.git(&repo, &["rev-parse", "HEAD"]);
        let dest = sb.path("export");
        export(&sb.state.env(), &repo, &sha, &dest, &|| false).unwrap();
        assert!(matches!(
            export(&sb.state.env(), &repo, &sha, &sb.path("stopped"), &|| true),
            Err(Error::Cancelled)
        ));
        assert!(!marker.exists(), "no filter or hook ran");
        assert!(
            fs::read_to_string(dest.join("x.bin"))
                .unwrap()
                .starts_with("version https://git-lfs")
        );
        assert_eq!(
            fs::metadata(dest.join("run.sh"))
                .unwrap()
                .permissions()
                .mode()
                & 0o111,
            0o111
        );
        assert_eq!(
            fs::read_link(dest.join("link")).unwrap(),
            Path::new("a.txt")
        );
        assert!(!dest.join(".git").exists());
        let list = sb.git(&repo, &["worktree", "list"]);
        assert!(!list.contains("export"), "{list}");
    }

    #[cfg(unix)]
    #[test]
    fn reviewer_reads_take_raw_blobs_with_no_textconv_or_filter() {
        let sb = Sandbox::new();
        let repo = repo(&sb);
        let base = sb.git(&repo, &["rev-parse", "HEAD"]);
        let marker = sb.path("ran");
        let tool = format!("sh -c 'touch {}; cat'", marker.display());
        for (k, v) in [
            ("diff.lfs.textconv", &tool),
            ("filter.lfs.smudge", &tool),
            ("filter.lfs.clean", &"cat".to_string()),
        ] {
            sb.git(&repo, &["config", k, v]);
        }
        fs::write(repo.join(".gitattributes"), "*.bin filter=lfs diff=lfs\n").unwrap();
        fs::write(
            repo.join("x.bin"),
            "version https://git-lfs.github.com/spec/v1\noid sha256:abc\n",
        )
        .unwrap();
        sb.git(&repo, &["add", "-A"]);
        sb.git(&repo, &["commit", "-qm", "lfs"]);
        _ = fs::remove_file(&marker);
        let head = sb.git(&repo, &["rev-parse", "HEAD"]);
        let env = sb.state.env();
        let d = diff(&env, &repo, &base, &head, &["x.bin"]).unwrap();
        assert!(d.contains("+oid sha256:abc"), "{d}");
        let found = search(&env, &repo, &head, "sha256", 10).unwrap();
        assert_eq!(
            found,
            [("x.bin".to_string(), 2, "oid sha256:abc".to_string())]
        );
        assert!(
            search(&env, &repo, &head, "nowhere", 10)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            log(&env, &repo, &format!("{base}..{head}"), 5).unwrap()[0][2],
            "lfs"
        );
        assert!(!marker.exists(), "no textconv or filter ran");
        assert!(diff(&env, &repo, "--output=/tmp/x", &head, &[]).is_err());
    }

    #[test]
    fn merge_locks_linked_subject_worktree_and_handles_same_worktree() {
        let sb = Sandbox::new();
        let main = repo(&sb);
        let default_branch = sb.git(&main, &["branch", "--show-current"]);
        let linked = sb.path("linked");
        sb.git(
            &main,
            &[
                "worktree",
                "add",
                "-qb",
                "subject",
                linked.to_str().unwrap(),
            ],
        );
        sb.git(&main, &["switch", "-qc", "finder", "subject"]);
        sb.commit(&main, "fix.txt", "fixed\n", "fix");
        let tip = sb.git(&main, &["rev-parse", "HEAD"]);
        sb.git(&main, &["switch", "-q", &default_branch]);

        let (entered_tx, entered) = std::sync::mpsc::channel();
        let (release, release_rx) = std::sync::mpsc::channel::<()>();
        let (state, main_ref) = (&sb.state, &main);
        std::thread::scope(|s| {
            let merging = s.spawn(move || {
                merge_with(state, main_ref, "subject", "finder", None, || {
                    entered_tx.send(()).unwrap();
                    let _ = release_rx.recv();
                })
                .unwrap();
            });
            entered.recv().unwrap();
            assert!(sb.state.locks.get(&main).try_lock().is_err());
            assert!(sb.state.locks.get(&linked).try_lock().is_err());
            drop(release);
            merging.join().unwrap();
        });
        assert_eq!(sb.git(&linked, &["rev-parse", "HEAD"]), tip);

        merge(&sb.state, &main, &default_branch, "finder").unwrap();
        assert_eq!(sb.git(&main, &["rev-parse", "HEAD"]), tip);

        sb.git(&linked, &["switch", "-qc", "finder2", &default_branch]);
        sb.commit(&linked, "fix2.txt", "fixed2\n", "fix2");
        let tip2 = sb.git(&linked, &["rev-parse", "HEAD"]);
        sb.git(&linked, &["switch", "-q", "subject"]);
        let (entered_tx, entered) = std::sync::mpsc::channel();
        let (release, release_rx) = std::sync::mpsc::channel::<()>();
        let (state, linked_ref, branch_ref) = (&sb.state, &linked, default_branch.as_str());
        std::thread::scope(|s| {
            let merging = s.spawn(move || {
                merge_with(state, linked_ref, branch_ref, "finder2", None, || {
                    entered_tx.send(()).unwrap();
                    let _ = release_rx.recv();
                })
                .unwrap();
            });
            entered.recv().unwrap();
            assert!(sb.state.locks.get(&main).try_lock().is_err());
            assert!(sb.state.locks.get(&linked).try_lock().is_err());
            drop(release);
            merging.join().unwrap();
        });
        assert_eq!(sb.git(&main, &["rev-parse", "HEAD"]), tip2);
    }
}

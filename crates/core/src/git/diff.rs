//! Change lists and the content of one side of a diff.

use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::Mutex;

use crate::base64;
use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::remotes::lfs_cred;
use crate::git::runner::{Kind, Opts, out, run};
use crate::git::{arg, status};
use crate::hash::sha256;
use crate::state::AppState;
use crate::types::{CompareBase, Content, FileChange, FileDiff, Side, WorkingLineCounts};

pub(super) const MAX_SIZE: u64 = 5 * 1024 * 1024;

fn tree(side: &Side) -> Option<&str> {
    match side {
        Side::Head => Some("HEAD"),
        Side::Rev { rev } => Some(rev),
        _ => None,
    }
}

fn literal(path: &str) -> String {
    format!(":(literal){path}")
}

pub fn working_line_counts(env: &Env, repo: &Path) -> Result<WorkingLineCounts> {
    line_counts(env, repo, "HEAD")
}

pub(crate) fn line_counts(env: &Env, repo: &Path, base: &str) -> Result<WorkingLineCounts> {
    let text = out(
        env,
        repo,
        &[
            "diff",
            "--numstat",
            "-z",
            "--find-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--diff-algorithm=histogram",
            "--ignore-submodules=all",
            arg(base)?,
            "--",
        ],
        Kind::Read,
    )?;
    let mut fields = text.split_terminator('\0');
    let mut counts = WorkingLineCounts::new();
    while let Some(record) = fields.next() {
        let mut columns = record.splitn(3, '\t');
        let (Some(added), Some(removed), Some(mut path)) =
            (columns.next(), columns.next(), columns.next())
        else {
            continue;
        };
        if path.is_empty() {
            // A rename has two extra NUL-delimited paths, source then destination.
            let (Some(_), Some(destination)) = (fields.next(), fields.next()) else {
                break;
            };
            path = destination;
        }
        counts.insert(
            path.to_owned(),
            added.parse().ok().zip(removed.parse().ok()),
        );
    }
    let new = ["ls-files", "--others", "--exclude-standard", "-z"];
    let new = out(env, repo, &new, Kind::Read)?;
    for path in new.split_terminator('\0').take(COUNTED) {
        counts.insert(path.to_owned(), lines(&repo.join(path)));
    }
    Ok(counts)
}

/// How many files git does not know are read for their lines, and how large they may be.
const COUNTED: usize = 500;
const COUNTED_BYTES: u64 = 1 << 20;

/// The lines of a new text file, as added.
fn lines(path: &Path) -> Option<(usize, usize)> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > COUNTED_BYTES {
        return None;
    }
    let text = std::fs::read(path).ok()?;
    (!text.contains(&0)).then(|| (text.split_inclusive(|b| *b == b'\n').count(), 0))
}

pub(crate) fn default_base(env: &Env, repo: &Path) -> Result<String> {
    let exists = |r: &str| {
        let o = run(
            env,
            repo,
            &["rev-parse", "-q", "--verify", r],
            Kind::Read,
            Opts::default(),
        );
        o.is_ok_and(|o| o.code == 0)
    };
    let head = ["symbolic-ref", "-q", "refs/remotes/origin/HEAD"];
    let origin = run(env, repo, &head, Kind::Read, Opts::default())?;
    Some(origin.text().trim().to_string())
        .filter(|b| !b.is_empty())
        .or_else(|| {
            [
                "refs/remotes/origin/dev",
                "refs/remotes/origin/main",
                "refs/remotes/origin/master",
                "refs/heads/dev",
                "refs/heads/main",
                "refs/heads/master",
            ]
            .into_iter()
            .find(|b| exists(b))
            .map(String::from)
        })
        .ok_or_else(|| Error::Other("no default branch found; type one to compare with".into()))
}

/// `base`, or the remote's default branch, with its merge base against HEAD.
pub fn compare_base(env: &Env, repo: &Path, base: Option<&str>) -> Result<CompareBase> {
    let reference = match base {
        Some(b) => arg(b)?.to_string(),
        None => default_base(env, repo)?,
    };
    let merge_base = out(env, repo, &["merge-base", &reference, "HEAD"], Kind::Read)?
        .trim()
        .to_string();
    let range = format!("{reference}...HEAD");
    let counts = out(
        env,
        repo,
        &["rev-list", "--left-right", "--count", &range],
        Kind::Read,
    )?;
    let mut n = counts.split_whitespace().map(|n| n.parse().unwrap_or(0));
    let (behind, ahead) = (n.next().unwrap_or(0), n.next().unwrap_or(0));
    Ok(CompareBase {
        base: base
            .unwrap_or_else(|| {
                reference
                    .strip_prefix("refs/remotes/")
                    .or_else(|| reference.strip_prefix("refs/heads/"))
                    .unwrap_or(&reference)
            })
            .to_owned(),
        merge_base,
        ahead,
        behind,
    })
}

pub fn list_changes(env: &Env, repo: &Path, from: &Side, to: &Side) -> Result<Vec<FileChange>> {
    use Side::*;
    if from == to {
        return Ok(vec![]);
    }
    let keep: Option<fn(&FileChange) -> bool> = match (from, to) {
        (Head, Worktree) => Some(|_| true),
        (Index, Worktree) => Some(|c| c.worktree != '.'),
        (Head, Index) => Some(|c| !matches!(c.index, '.' | '?')),
        _ => None,
    };
    if let Some(keep) = keep {
        let changes = status::status(env, repo)?.changes;
        return Ok(changes.into_iter().filter(keep).collect());
    }
    let mut args = vec!["diff", "--name-status", "-z", "-M"];
    match (tree(from), tree(to)) {
        (Some(a), Some(b)) => args.extend([arg(a)?, arg(b)?]),
        (Some(a), None) => {
            if *to == Index {
                args.push("--cached");
            }
            args.push(arg(a)?);
        }
        (None, Some(b)) => {
            args.push("-R");
            if *from == Index {
                args.push("--cached");
            }
            args.push(arg(b)?);
        }
        (None, None) => args.push("-R"),
    }
    args.push("--");
    Ok(parse_name_status(&out(env, repo, &args, Kind::Read)?))
}

/// `X\0path\0` or, for renames and copies, `R100\0old\0new\0`. The letter goes in `index`.
fn parse_name_status(text: &str) -> Vec<FileChange> {
    let mut fields = text.split('\0');
    let mut v = vec![];
    while let Some(s) = fields.next() {
        let Some(letter) = s.chars().next() else {
            continue;
        };
        let Some(first) = fields.next() else { break };
        let (path, orig_path) = match letter {
            'R' | 'C' => (fields.next().unwrap_or_default(), Some(first.into())),
            _ => (first, None),
        };
        v.push(FileChange {
            path: path.into(),
            orig_path,
            index: letter,
            worktree: '.',
            conflicted: letter == 'U',
        });
    }
    v
}

pub fn file_diff(
    state: &AppState,
    repo: &Path,
    path: &str,
    orig_path: Option<&str>,
    left: &Side,
    right: &Side,
) -> Result<FileDiff> {
    Ok(FileDiff {
        left: content(state, repo, left, orig_path.unwrap_or(path))?,
        right: content(state, repo, right, path)?,
    })
}

pub fn content(state: &AppState, repo: &Path, side: &Side, path: &str) -> Result<Content> {
    if !super::files::relative_path(Path::new(path)) {
        return Ok(Content::Missing);
    }
    let env = state.env();
    if *side == Side::Worktree {
        return worktree(&env, repo, path);
    }
    if *side == Side::Index {
        let ls = out(
            &env,
            repo,
            &["ls-files", "-s", "-z", "--", &literal(path)],
            Kind::Read,
        )?;
        // `<mode> <sha> <stage>\t<path>`
        let meta: Vec<&str> = ls
            .split('\t')
            .next()
            .unwrap_or_default()
            .split(' ')
            .collect();
        return match meta[..] {
            [_, _, stage] if stage != "0" => worktree(&env, repo, path),
            ["160000", sha, _] => Ok(Content::Submodule { commit: sha.into() }),
            [_, sha, _] => {
                if let Ok(size) = out(&env, repo, &["cat-file", "-s", sha], Kind::Read)
                    && let Ok(size) = size.trim().parse::<u64>()
                    && size > MAX_SIZE
                {
                    return Ok(Content::TooLarge { size });
                }
                blob(state, repo, "HEAD", &format!(":0:{path}"))
            }
            _ => Ok(Content::Missing),
        };
    }
    let rev = arg(tree(side).unwrap_or_default())?;
    let o = run(
        &env,
        repo,
        &["ls-tree", "-l", "-z", rev, "--", path],
        Kind::Read,
        Opts::default(),
    )?;
    // An unborn HEAD has no tree yet.
    if *side == Side::Head && o.code != 0 {
        return Ok(Content::Missing);
    }
    let text = o.ok()?.text();
    // `<mode> <type> <sha> <size>\t<path>`, size padded with spaces.
    let Some((meta, _)) = text
        .split('\0')
        .filter_map(|e| e.split_once('\t'))
        .find(|(_, p)| *p == path)
    else {
        return Ok(Content::Missing);
    };
    match meta.split_whitespace().collect::<Vec<_>>()[..] {
        ["160000", _, sha, ..] => Ok(Content::Submodule { commit: sha.into() }),
        [_, "blob", _, size] => match size.parse::<u64>() {
            Ok(size) if size > MAX_SIZE => Ok(Content::TooLarge { size }),
            _ => blob(state, repo, rev, &format!("{rev}:{path}")),
        },
        _ => Ok(Content::Missing),
    }
}

/// `cat-file --filters` applies eol, `ident`, LFS and other smudge filters like a checkout.
fn blob(state: &AppState, repo: &Path, target: &str, spec: &str) -> Result<Content> {
    let cred = lfs_cred(state, repo, target)?;
    let opts = Opts {
        cred: cred.as_ref(),
        max_stdout: Some(MAX_SIZE as usize + 1),
        ..Default::default()
    };
    let o = match run(
        &state.env(),
        repo,
        &["cat-file", "--filters", spec],
        Kind::Read,
        opts,
    ) {
        Ok(o) => o.ok()?,
        Err(Error::OutputLimit { .. }) => return Ok(Content::TooLarge { size: MAX_SIZE + 1 }),
        Err(e) => return Err(e),
    };
    Ok(classify(o.stdout))
}

/// An image at `rev` or in the worktree as a data URL, for markdown previews; None when it is not one.
pub fn image(
    state: &AppState,
    repo: &Path,
    rev: Option<&str>,
    path: &str,
) -> Result<Option<String>> {
    let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    let mime = match ext.as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("avif") => "image/avif",
        Some("svg") => "image/svg+xml",
        Some("ico") => "image/x-icon",
        Some("bmp") => "image/bmp",
        _ => return Ok(None),
    };
    Ok(image_bytes(state, repo, rev, path)?
        .map(|bytes| format!("data:{mime};base64,{}", base64::encode(&bytes))))
}

pub fn image_bytes(
    state: &AppState,
    repo: &Path,
    rev: Option<&str>,
    path: &str,
) -> Result<Option<Vec<u8>>> {
    if !super::files::relative_path(Path::new(path)) {
        return Ok(None);
    }
    let bytes = match rev {
        None => {
            let path = Path::new(path);
            if !super::files::working_path(repo, path) {
                return Ok(None);
            }
            let (Ok(root), Ok(target)) =
                (fs::canonicalize(repo), fs::canonicalize(repo.join(path)))
            else {
                return Ok(None);
            };
            if !target
                .strip_prefix(&root)
                .is_ok_and(|path| super::files::working_path(&root, path))
            {
                return Ok(None);
            }
            return loose_image(&target);
        }
        Some(rev) => {
            let cred = lfs_cred(state, repo, arg(rev)?)?;
            let opts = Opts {
                cred: cred.as_ref(),
                max_stdout: Some(MAX_SIZE as usize + 1),
                ..Default::default()
            };
            let spec = format!("{rev}:{path}");
            let o = match run(
                &state.env(),
                repo,
                &["cat-file", "--filters", &spec],
                Kind::Read,
                opts,
            ) {
                Ok(o) => o,
                Err(Error::OutputLimit { .. }) => return Ok(None),
                Err(e) => return Err(e),
            };
            if o.code != 0 {
                return Ok(None);
            }
            o.stdout
        }
    };
    Ok((bytes.len() as u64 <= MAX_SIZE).then_some(bytes))
}

pub fn loose_image(path: &Path) -> Result<Option<Vec<u8>>> {
    if !fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= MAX_SIZE) {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_SIZE + 1)
        .read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= MAX_SIZE).then_some(bytes))
}

fn classify(bytes: Vec<u8>) -> Content {
    if bytes.len() as u64 > MAX_SIZE {
        return Content::TooLarge {
            size: bytes.len() as u64,
        };
    }
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return Content::Binary;
    }
    Content::Text {
        text: String::from_utf8(bytes)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()),
    }
}

/// A file outside any repo: UTF-8 text, else binary.
pub fn loose(path: &Path) -> Result<Content> {
    let meta = fs::metadata(path)?;
    if !meta.is_file() {
        return Err(Error::Other(format!("Not a file: {}", path.display())));
    }
    let size = meta.len();
    if size > MAX_SIZE {
        return Ok(Content::TooLarge { size });
    }
    let bytes = fs::read(path)?;
    Ok(match String::from_utf8(bytes) {
        Ok(text) if !text.as_bytes()[..text.len().min(8192)].contains(&0) => Content::Text { text },
        _ => Content::Binary,
    })
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub enum TextWrite {
    Saved(String),
    Conflict(Option<String>),
}

pub fn format_text(old: &str, text: &str) -> String {
    let mut out = text.replace("\r\n", "\n");
    if old.ends_with('\n') && !out.ends_with('\n') {
        out.push('\n');
    }
    if old.contains("\r\n") {
        out = out.replace('\n', "\r\n");
    }
    out
}

/// Writes text with the file's line endings and final newline.
pub fn write_text(path: &Path, text: &str) -> Result<String> {
    match save_text(path, text, None)? {
        TextWrite::Saved(text) => Ok(text),
        TextWrite::Conflict(_) => unreachable!("an unconditional save has no conflict"),
    }
}

pub fn text_version(text: &str) -> [u8; 32] {
    sha256(text)
}

pub fn save_text_in(
    state: &AppState,
    path: &Path,
    text: &str,
    base: Option<Option<[u8; 32]>>,
) -> Result<TextWrite> {
    crate::knowledge::require_writable(state, path)?;
    save_text(path, text, base)
}

fn write_atomic(path: &Path, bytes: &[u8], perms: Option<fs::Permissions>) -> Result<()> {
    if perms.as_ref().is_some_and(fs::Permissions::readonly) {
        return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied).into());
    }
    let mut tmp = match tempfile::NamedTempFile::new_in(crate::store::parent_dir(path)) {
        Ok(tmp) => tmp,
        Err(e) if perms.is_some() && e.kind() == std::io::ErrorKind::PermissionDenied => {
            fs::write(path, bytes)?;
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    };
    std::io::Write::write_all(&mut tmp, bytes)?;
    if let Some(perms) = perms {
        tmp.as_file().set_permissions(perms)?;
    }
    crate::store::persist_atomic(tmp, path)
}

pub fn save_text(path: &Path, text: &str, base: Option<Option<[u8; 32]>>) -> Result<TextWrite> {
    static SAVES: Mutex<()> = Mutex::new(());
    let _guard = SAVES.lock().unwrap_or_else(|e| e.into_inner());
    let refuse = |why: &str| Err(Error::Other(format!("not saved: {why}")));
    // A link is saved through to the file it names, so the link stays.
    let real = match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_symlink() => match crate::os::canonical(path) {
            Ok(real) => real,
            Err(_) => return refuse("the path is not a regular file"),
        },
        _ => path.to_path_buf(),
    };
    let meta = match fs::metadata(&real) {
        Ok(meta) if !meta.is_file() => return refuse("the path is not a regular file"),
        Ok(meta) if base.is_some() && meta.len() > MAX_SIZE => {
            return refuse("the file on disk is too large");
        }
        Ok(meta) => Some(meta),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let old = match &meta {
        Some(_) => match String::from_utf8(fs::read(&real)?) {
            Ok(old) if !old.as_bytes()[..old.len().min(8192)].contains(&0) => Some(old),
            _ => return refuse("the file on disk is not text"),
        },
        None => None,
    };
    let out = format_text(old.as_deref().unwrap_or_default(), text);
    if let Some(base) = base {
        if old.as_deref() == Some(&out) {
            return Ok(TextWrite::Saved(out));
        }
        if old.as_deref().map(text_version) != base {
            return Ok(TextWrite::Conflict(old));
        }
    }
    match meta {
        // Other names of a hardlinked file must see the change.
        Some(meta) if crate::os::is_hardlinked(&real, &meta) => fs::write(&real, &out)?,
        meta => write_atomic(&real, out.as_bytes(), meta.map(|m| m.permissions()))?,
    }
    Ok(TextWrite::Saved(out))
}

fn worktree(env: &Env, repo: &Path, path: &str) -> Result<Content> {
    if !super::files::working_path(repo, Path::new(path)) {
        return Ok(Content::Missing);
    }
    let full = repo.join(path);
    let Ok(meta) = fs::symlink_metadata(&full) else {
        return Ok(Content::Missing);
    };
    if meta.is_dir() {
        // Without its own `.git`, rev-parse would answer for the parent repo.
        if !full.join(".git").exists() {
            return Ok(Content::Missing);
        }
        return Ok(match out(env, &full, &["rev-parse", "HEAD"], Kind::Read) {
            Ok(sha) => Content::Submodule {
                commit: sha.trim().into(),
            },
            Err(_) => Content::Missing,
        });
    }
    if meta.is_symlink() {
        let target = fs::read_link(&full)?;
        return Ok(Content::Text {
            text: target.to_string_lossy().into_owned(),
        });
    }
    if !meta.is_file() {
        return Ok(Content::Missing);
    }
    if meta.len() > MAX_SIZE {
        return Ok(Content::TooLarge { size: meta.len() });
    }
    let content = classify(fs::read(&full)?);
    let unmerged = out(
        env,
        repo,
        &["ls-files", "-u", "-z", "--", &literal(path)],
        Kind::Read,
    )?;
    Ok(match content {
        Content::Text { text } if !unmerged.is_empty() => Content::Conflicted { text },
        c => c,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;
    use std::path::PathBuf;

    fn side(rev: &str) -> Side {
        Side::Rev { rev: rev.into() }
    }

    fn text(c: Content) -> String {
        match c {
            Content::Text { text } => text,
            c => panic!("not text: {c:?}"),
        }
    }

    fn summary(changes: &[FileChange]) -> Vec<(String, char, char, Option<String>)> {
        let mut v: Vec<_> = changes
            .iter()
            .map(|c| (c.path.clone(), c.index, c.worktree, c.orig_path.clone()))
            .collect();
        v.sort();
        v
    }

    fn row(path: &str, x: char, y: char) -> (String, char, char, Option<String>) {
        (path.into(), x, y, None)
    }

    #[test]
    fn working_counts_distinguish_a_rename_binary_and_untracked_file() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("work");
        sb.git(&repo, &["mv", "f", "renamed file"]);
        std::fs::write(repo.join("image.bin"), [0, 42]).unwrap();
        std::fs::write(repo.join("tracked.txt"), "first\n").unwrap();
        sb.git(&repo, &["add", "image.bin", "tracked.txt"]);
        std::fs::write(repo.join("tracked.txt"), "first\nsecond\n").unwrap();
        std::fs::write(repo.join("untracked"), "new\n").unwrap();
        let counts = working_line_counts(&sb.state.env(), &repo).unwrap();
        assert_eq!(counts.len(), 4);
        assert_eq!(counts["untracked"], Some((1, 0)));
        assert_eq!(counts["renamed file"], Some((0, 0)));
        assert_eq!(counts["image.bin"], None);
        assert_eq!(counts["tracked.txt"], Some((2, 0)));
    }

    #[test]
    fn counts_from_a_base_include_committed_and_worktree_edits() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("work");
        sb.commit(&repo, "tracked.txt", "committed\n", "topic");
        std::fs::write(repo.join("tracked.txt"), "committed\nworking\n").unwrap();
        let env = sb.state.env();
        let counts = line_counts(&env, &repo, "HEAD^").unwrap();
        assert_eq!(counts["tracked.txt"], Some((2, 0)));
        let counts = working_line_counts(&env, &repo).unwrap();
        assert_eq!(counts["tracked.txt"], Some((1, 0)));
    }

    #[test]
    fn worktree_index_and_head_changes() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        std::fs::write(work.join("f"), "changed\n").unwrap();
        std::fs::write(work.join("g"), "staged\n").unwrap();
        sb.git(&work, &["add", "g"]);
        std::fs::write(work.join("u"), "untracked\n").unwrap();
        let env = sb.state.env();
        let list = |a, b| summary(&list_changes(&env, &work, &a, &b).unwrap());

        assert_eq!(
            list(Side::Head, Side::Worktree),
            [row("f", '.', 'M'), row("g", 'A', '.'), row("u", '?', '?')]
        );
        assert_eq!(
            list(Side::Index, Side::Worktree),
            [row("f", '.', 'M'), row("u", '?', '?')]
        );
        assert_eq!(list(Side::Head, Side::Index), [row("g", 'A', '.')]);
        assert_eq!(list(Side::Head, Side::Head), []);
    }

    #[test]
    fn two_revs_with_a_rename_and_a_rev_against_the_worktree() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let a = sb.commit(&work, "doc.txt", "one\ntwo\nthree\nfour\n", "doc");
        sb.git(&work, &["mv", "doc.txt", "moved.txt"]);
        sb.commit(&work, "h", "h\n", "move");
        let b = sb.git(&work, &["rev-parse", "HEAD"]);
        let env = sb.state.env();

        let changes = list_changes(&env, &work, &side(&a), &side(&b)).unwrap();
        assert_eq!(
            summary(&changes),
            [
                row("h", 'A', '.'),
                ("moved.txt".into(), 'R', '.', Some("doc.txt".into()))
            ]
        );

        std::fs::write(work.join("f"), "changed\n").unwrap();
        let changes = list_changes(&env, &work, &side(&b), &Side::Worktree).unwrap();
        assert_eq!(summary(&changes), [row("f", 'M', '.')]);
        let reversed = list_changes(&env, &work, &Side::Worktree, &side(&a)).unwrap();
        assert_eq!(
            summary(&reversed),
            [
                ("doc.txt".into(), 'R', '.', Some("moved.txt".into())),
                row("f", 'M', '.'),
                row("h", 'D', '.'),
            ]
        );
        assert!(list_changes(&env, &work, &side("--output=x"), &Side::Worktree).is_err());
    }

    #[test]
    fn diff_sides_of_a_modified_renamed_and_missing_file() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        std::fs::write(work.join("f"), "worktree\n").unwrap();
        let d = file_diff(&sb.state, &work, "f", None, &Side::Head, &Side::Worktree).unwrap();
        assert_eq!(
            (text(d.left), text(d.right)),
            ("initial\n".into(), "worktree\n".into())
        );

        sb.git(&work, &["add", "f"]);
        sb.git(&work, &["mv", "f", "g"]);
        let d = file_diff(&sb.state, &work, "g", Some("f"), &Side::Head, &Side::Index).unwrap();
        assert_eq!(
            (text(d.left), text(d.right)),
            ("initial\n".into(), "worktree\n".into())
        );

        let d = file_diff(&sb.state, &work, "g", None, &Side::Head, &Side::Worktree).unwrap();
        assert_eq!(d.left, Content::Missing);
        let d = file_diff(&sb.state, &work, "f", None, &side("HEAD"), &Side::Worktree).unwrap();
        assert_eq!(d.right, Content::Missing);
        assert_eq!(
            content(&sb.state, &work, &Side::Index, "f").unwrap(),
            Content::Missing
        );
    }

    #[test]
    fn filters_apply_to_rev_and_index_sides() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        sb.commit(
            &work,
            ".gitattributes",
            "* ident\n*.txt eol=crlf\n",
            "attrs",
        );
        sb.commit(&work, "a.txt", "$Id$\nline\n", "ident");
        let sha = sb.git(&work, &["rev-parse", "HEAD:a.txt"]);
        let want = format!("$Id: {sha} $\r\nline\r\n");
        assert_eq!(
            text(content(&sb.state, &work, &Side::Head, "a.txt").unwrap()),
            want
        );
        assert_eq!(
            text(content(&sb.state, &work, &Side::Index, "a.txt").unwrap()),
            want
        );
        std::fs::remove_file(work.join("a.txt")).unwrap();
        sb.git(&work, &["checkout", "--", "a.txt"]);
        assert_eq!(
            text(content(&sb.state, &work, &Side::Worktree, "a.txt").unwrap()),
            want
        );
    }

    #[test]
    fn conflicted_binary_and_too_large() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        sb.git(&work, &["switch", "-qc", "side"]);
        sb.commit(&work, "f", "side\n", "side");
        sb.git(&work, &["switch", "-q", "main"]);
        sb.commit(&work, "f", "main\n", "main");
        let env = sb.state.env();
        run(
            &env,
            &work,
            &["merge", "side"],
            Kind::Write,
            Opts::default(),
        )
        .unwrap();
        for s in [Side::Worktree, Side::Index] {
            match content(&sb.state, &work, &s, "f").unwrap() {
                Content::Conflicted { text } => {
                    assert!(text.contains("<<<<<<<") && text.contains("side\n"))
                }
                c => panic!("{c:?}"),
            }
        }
        assert_eq!(
            text(content(&sb.state, &work, &Side::Head, "f").unwrap()),
            "main\n"
        );
        sb.git(&work, &["merge", "--abort"]);

        std::fs::write(work.join("bin"), b"abc\0def").unwrap();
        sb.git(&work, &["add", "bin"]);
        sb.git(&work, &["commit", "-qm", "bin"]);
        let big = vec![b'x'; MAX_SIZE as usize + 1];
        std::fs::write(work.join("big"), &big).unwrap();
        sb.git(&work, &["add", "big"]);
        sb.git(&work, &["commit", "-qm", "big"]);
        for s in [Side::Head, Side::Index, Side::Worktree] {
            assert_eq!(
                content(&sb.state, &work, &s, "bin").unwrap(),
                Content::Binary
            );
            assert_eq!(
                content(&sb.state, &work, &s, "big").unwrap(),
                Content::TooLarge { size: MAX_SIZE + 1 }
            );
        }
    }

    #[test]
    fn submodule_gitlink_shows_its_commit() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let sub: PathBuf = work.join("sub");
        sb.git(&work, &["init", "-q", "sub"]);
        let old = sb.commit(&sub, "x", "1\n", "one");
        sb.git(&work, &["add", "sub"]);
        sb.git(&work, &["commit", "-qm", "add sub"]);
        let new = sb.commit(&sub, "x", "2\n", "two");

        let d = file_diff(&sb.state, &work, "sub", None, &Side::Head, &Side::Worktree).unwrap();
        assert_eq!(
            d.left,
            Content::Submodule {
                commit: old.clone()
            }
        );
        assert_eq!(d.right, Content::Submodule { commit: new });
        assert_eq!(
            content(&sb.state, &work, &Side::Index, "sub").unwrap(),
            Content::Submodule { commit: old }
        );
    }

    #[test]
    fn unborn_head_is_missing() {
        let sb = Sandbox::new();
        sb.git(sb.dir.path(), &["init", "-q", "empty"]);
        let repo = sb.path("empty");
        std::fs::write(repo.join("a"), "a\n").unwrap();
        assert_eq!(
            content(&sb.state, &repo, &Side::Head, "a").unwrap(),
            Content::Missing
        );
    }

    #[test]
    fn compare_base_finds_the_default_branch_and_lists_only_this_branchs_changes() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let other = sb.clone_pair("other");
        sb.git(&work, &["switch", "-qc", "feature"]);
        sb.commit(&work, "a", "1\n", "a");
        sb.commit(&work, "b", "1\n", "b");
        sb.commit(&other, "on-main", "1\n", "main moves on");
        sb.git(&other, &["push", "-q", "origin", "main"]);
        sb.git(&work, &["fetch", "-q"]);
        std::fs::write(work.join("a"), "2\n").unwrap();

        let env = sb.state.env();
        sb.git(&work, &["branch", "origin/dev"]);
        sb.git(&work, &["tag", "origin/main"]);
        sb.git(
            &work,
            &[
                "update-ref",
                "refs/remotes/origin/release",
                "refs/heads/main",
            ],
        );
        sb.git(
            &work,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/release",
            ],
        );
        let c = compare_base(&env, &work, None).unwrap();
        assert_eq!(
            (c.base.as_str(), c.ahead, c.behind),
            ("origin/release", 2, 0)
        );
        let rev = Side::Rev { rev: c.merge_base };
        let mut paths: Vec<String> = list_changes(&env, &work, &rev, &Side::Worktree)
            .unwrap()
            .into_iter()
            .map(|c| c.path)
            .collect();
        paths.sort();
        assert_eq!(paths, ["a", "b"]);
        sb.git(
            &work,
            &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
        );
        let c = compare_base(&env, &work, None).unwrap();
        assert_eq!((c.base.as_str(), c.ahead, c.behind), ("origin/main", 2, 1));
        assert!(compare_base(&env, &work, Some("-x")).is_err());
        assert!(compare_base(&env, &work, Some("nope")).is_err());
    }

    #[test]
    fn images_as_data_urls() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        std::fs::create_dir(work.join("img")).unwrap();
        sb.commit(&work, "img/a.svg", "<svg/>", "svg");
        std::fs::write(work.join("img/a.svg"), "<svg></svg>").unwrap();
        let img = |rev, path| image(&sb.state, &work, rev, path).unwrap();
        assert_eq!(
            img(Some("HEAD"), "img/a.svg").unwrap(),
            "data:image/svg+xml;base64,PHN2Zy8+"
        );
        assert_eq!(
            img(None, "img/a.svg").unwrap(),
            "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4="
        );
        assert_eq!(img(Some("HEAD"), "img/b.png"), None);
        assert_eq!(img(None, "img"), None);
        assert_eq!(img(None, "img/../img/a.svg"), None);
        assert_eq!(img(None, "/etc/a.svg"), None);
        assert!(image(&sb.state, &work, Some("-x"), "img/a.svg").is_err());
    }
    #[test]
    fn worktree_images_stay_in_the_selected_checkout() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let nested = work.join("nested");
        fs::create_dir(&nested).unwrap();
        let rev = sb.commit(&work, "nested/image.svg", "<svg/>", "svg");
        sb.git(&work, &["rm", "nested/image.svg"]);
        sb.git(&work, &["commit", "-qm", "remove svg"]);
        sb.git(
            &work,
            &["worktree", "add", "--detach", nested.to_str().unwrap()],
        );
        fs::write(nested.join("image.svg"), "<svg></svg>").unwrap();
        fs::write(work.join("local.svg"), "<svg/>").unwrap();

        let img = |rev, path| image(&sb.state, &work, rev, path).unwrap();
        let svg = Some("data:image/svg+xml;base64,PHN2Zy8+".into());
        assert_eq!(img(None, "nested/image.svg"), None);
        assert_eq!(img(Some(&rev), "nested/image.svg"), svg);
        assert_eq!(img(None, "local.svg"), svg);
        assert!(
            image(&sb.state, &nested, None, "image.svg")
                .unwrap()
                .is_some()
        );

        crate::testutil::symlink_file("nested/image.svg", work.join("into.svg")).unwrap();
        crate::testutil::symlink_file("../local.svg", nested.join("out.svg")).unwrap();
        crate::testutil::symlink_file("local.svg", work.join("alias.svg")).unwrap();
        assert_eq!(img(None, "into.svg"), None);
        assert_eq!(img(None, "nested/out.svg"), None);
        assert_eq!(img(None, "alias.svg"), svg);
    }

    #[test]
    fn repo_reads_keep_symlinks_at_the_checkout_boundary_and_skip_special_files() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let outside = sb.path("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("secret.svg"), "<svg/>").unwrap();
        crate::testutil::symlink_dir(&outside, work.join("linked")).unwrap();
        crate::testutil::symlink_file(outside.join("secret.svg"), work.join("linked.svg")).unwrap();
        let read = |path| content(&sb.state, &work, &Side::Worktree, path).unwrap();
        assert_eq!(read("linked/secret.svg"), Content::Missing);
        assert_eq!(
            read("linked.svg"),
            Content::Text {
                text: outside.join("secret.svg").display().to_string(),
            }
        );
        assert_eq!(
            image_bytes(&sb.state, &work, None, "linked.svg").unwrap(),
            None
        );
        assert_eq!(read(".git/config"), Content::Missing);
        #[cfg(unix)]
        {
            let pipe = work.join("pipe");
            let fifo = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
            // SAFETY: a NUL-terminated path.
            assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
            assert_eq!(read("pipe"), Content::Missing);
            assert!(loose(&pipe).is_err());
        }
    }

    #[test]
    fn a_checked_save_keeps_a_changed_or_deleted_file_and_accepts_an_already_written_edit() {
        let sb = Sandbox::new();
        let file = sb.path("notes.txt");
        fs::write(&file, "newer\r\n").unwrap();
        let base = Some(Some(text_version("old\r\n")));

        assert!(matches!(
            save_text(&file, "edit", base).unwrap(),
            TextWrite::Conflict(Some(text)) if text == "newer\r\n"
        ));
        assert_eq!(fs::read_to_string(&file).unwrap(), "newer\r\n");
        fs::remove_file(&file).unwrap();
        assert!(matches!(
            save_text(&file, "edit", base).unwrap(),
            TextWrite::Conflict(None)
        ));
        assert!(!file.exists());

        assert!(matches!(
            save_text(&file, "edit", Some(None)).unwrap(),
            TextWrite::Saved(text) if text == "edit"
        ));
        assert!(matches!(
            save_text(&file, "edit", base).unwrap(),
            TextWrite::Saved(text) if text == "edit"
        ));
    }

    #[test]
    fn write_text_keeps_crlf_and_the_final_newline() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("f");
        std::fs::write(&f, "a\r\nb\r\n").unwrap();
        assert_eq!(write_text(&f, "a\nx\nb").unwrap(), "a\r\nx\r\nb\r\n");
        assert_eq!(std::fs::read(&f).unwrap(), b"a\r\nx\r\nb\r\n");
        std::fs::write(&f, "a\nb").unwrap();
        assert_eq!(write_text(&f, "a\nc").unwrap(), "a\nc");
        std::fs::write(&f, [0xff, 0xfe]).unwrap();
        assert!(write_text(&f, "x").is_err());
        assert_eq!(std::fs::read(&f).unwrap(), [0xff, 0xfe]);
    }

    #[test]
    fn save_text_keeps_hardlinks() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        let hard = dir.path().join("b.txt");
        fs::write(&file, "old\n").unwrap();
        fs::hard_link(&file, &hard).unwrap();
        save_text(&file, "new", None).unwrap();
        assert_eq!(fs::read_to_string(&hard).unwrap(), "new\n");
    }

    #[cfg(unix)]
    #[test]
    fn save_text_keeps_permissions_and_hardlinks() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("script.sh");
        fs::write(&file, "#!/bin/sh\necho old\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        let orig_ino = fs::metadata(&file).unwrap().ino();

        let saved = save_text(&file, "#!/bin/sh\necho new", None).unwrap();
        assert!(matches!(saved, TextWrite::Saved(t) if t == "#!/bin/sh\necho new\n"));
        assert_eq!(fs::read_to_string(&file).unwrap(), "#!/bin/sh\necho new\n");
        assert_ne!(fs::metadata(&file).unwrap().ino(), orig_ino);
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o755
        );

        let hard = dir.path().join("hard.sh");
        fs::hard_link(&file, &hard).unwrap();
        let ino = fs::metadata(&file).unwrap().ino();
        save_text(&file, "#!/bin/sh\necho both", None).unwrap();
        assert_eq!(fs::metadata(&file).unwrap().ino(), ino);
        assert_eq!(fs::read_to_string(&hard).unwrap(), "#!/bin/sh\necho both\n");
    }

    #[test]
    fn save_text_refuses_read_only_files() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ro.txt");
        fs::write(&file, "old\n").unwrap();
        let orig = fs::metadata(&file).unwrap().permissions();
        let mut ro = orig.clone();
        ro.set_readonly(true);
        fs::set_permissions(&file, ro).unwrap();

        let err = save_text(&file, "new", None).unwrap_err();
        assert!(matches!(
            err,
            Error::Io(e) if e.kind() == std::io::ErrorKind::PermissionDenied
        ));
        assert_eq!(fs::read_to_string(&file).unwrap(), "old\n");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);

        fs::set_permissions(&file, orig).unwrap();
    }

    #[test]
    fn save_text_keeps_symlink_and_writes_target() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("real.txt");
        let link = dir.path().join("link.txt");
        fs::write(&target, "old\n").unwrap();
        #[cfg(unix)]
        fs::set_permissions(&target, std::os::unix::fs::PermissionsExt::from_mode(0o750)).unwrap();
        crate::testutil::symlink_file(&target, &link).unwrap();

        let saved = save_text(&link, "new", None).unwrap();
        assert!(matches!(saved, TextWrite::Saved(t) if t == "new\n"));
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read_link(&link).unwrap(), target);
        assert_eq!(fs::read_to_string(&target).unwrap(), "new\n");
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&target).unwrap().permissions())
                & 0o777,
            0o750
        );

        let broken = dir.path().join("broken.txt");
        crate::testutil::symlink_file(dir.path().join("missing.txt"), &broken).unwrap();
        assert!(save_text(&broken, "new", None).is_err());
        assert!(fs::symlink_metadata(&broken).unwrap().is_symlink());
    }

    #[test]
    fn loose_files_are_text_binary_or_too_large() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("f");
        std::fs::write(&f, "hi").unwrap();
        assert_eq!(loose(&f).unwrap(), Content::Text { text: "hi".into() });
        std::fs::write(&f, [0xff, 0xfe]).unwrap();
        assert_eq!(loose(&f).unwrap(), Content::Binary);
        std::fs::write(&f, vec![b'x'; MAX_SIZE as usize + 1]).unwrap();
        assert_eq!(loose(&f).unwrap(), Content::TooLarge { size: MAX_SIZE + 1 });
    }

    #[test]
    fn loose_images_read_bytes_up_to_the_viewer_limit() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("image.png");
        assert_eq!(loose_image(dir.path()).unwrap(), None);
        assert_eq!(loose_image(&file).unwrap(), None);
        fs::write(&file, [0xff, 0x00]).unwrap();
        assert_eq!(loose_image(&file).unwrap(), Some(vec![0xff, 0x00]));
        fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .unwrap()
            .set_len(MAX_SIZE + 1)
            .unwrap();
        assert_eq!(loose_image(&file).unwrap(), None);
    }

    #[test]
    fn smudged_blob_exceeding_max_size_is_refused_without_reading_it_whole() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        // git buffers a filter's whole output itself; the cap keeps us from reading it all.
        let smudge = "sh -c \"dd if=/dev/zero bs=65536 count=400 2>/dev/null\"";
        sb.git(&work, &["config", "filter.huge.smudge", smudge]);
        sb.commit(&work, ".gitattributes", "*.big filter=huge\n", "attrs");
        sb.commit(&work, "ptr.big", "pointer\n", "ptr");

        for side in [Side::Head, Side::Index] {
            assert_eq!(
                content(&sb.state, &work, &side, "ptr.big").unwrap(),
                Content::TooLarge { size: MAX_SIZE + 1 }
            );
        }
        assert_eq!(
            image_bytes(&sb.state, &work, Some("HEAD"), "ptr.big").unwrap(),
            None
        );
    }
}

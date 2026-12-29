//! Change lists and the content of one side of a diff.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;

use crate::base64;
use crate::capped::CapMap;
use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::remotes::lfs_cred;
use crate::git::runner::{Kind, Opts, out, run};
use crate::git::{arg, git_dir, status};
use crate::hash::sha256;
use crate::state::AppState;
use crate::types::{Content, FileChange, FileDiff, Side, WorkingLineCounts};

type IndexStamp = (Option<SystemTime>, u64, u64);
type UnmergedCache = CapMap<PathBuf, (IndexStamp, HashMap<String, u8>), 256>;

static UNMERGED: LazyLock<Mutex<UnmergedCache>> = LazyLock::new(Default::default);

pub(super) const MAX_SIZE: u64 = 5 * 1024 * 1024;

fn tree(side: &Side) -> Option<&str> {
    match side {
        Side::Head => Some("HEAD"),
        Side::Rev { rev } => Some(rev),
        _ => None,
    }
}

pub(super) fn literal(path: &str) -> String {
    format!(":(literal){path}")
}

pub fn working_line_counts(env: &Env, repo: &Path) -> Result<WorkingLineCounts> {
    line_counts(env, repo, "HEAD")
}

pub(crate) fn line_counts(env: &Env, repo: &Path, base: &str) -> Result<WorkingLineCounts> {
    let numstat = |base: &str| {
        let args = [
            "diff",
            "--numstat",
            "-z",
            "--find-renames",
            "--diff-algorithm=histogram",
            "--ignore-submodules=all",
            arg(base)?,
            "--",
        ];
        out(env, repo, &args, Kind::Read)
    };
    let text = match numstat(base) {
        Err(_) if base == "HEAD" && unborn(env, repo) => {
            let empty = ["hash-object", "-t", "tree", "--stdin"];
            numstat(out(env, repo, &empty, Kind::Read)?.trim())
        }
        text => text,
    }?;
    let mut fields = text.split_terminator('\0');
    let mut counts = WorkingLineCounts::new();
    while let Some(record) = fields.next() {
        let [added, removed, mut path] = record.splitn(3, '\t').collect::<Vec<_>>()[..] else {
            continue;
        };
        if path.is_empty() {
            // A rename has two extra NUL-delimited paths, source then destination.
            let (Some(_), Some(destination)) = (fields.next(), fields.next()) else {
                break;
            };
            path = destination;
        }
        let count = added.parse().ok().zip(removed.parse().ok());
        counts.insert(path.to_owned(), count);
    }
    // Between two commits the files on the disk do not count.
    if base.contains("..") {
        return Ok(counts);
    }
    let new = ["ls-files", "--others", "--exclude-standard", "-z"];
    let new = out(env, repo, &new, Kind::Read)?;
    for path in new.split_terminator('\0').take(COUNTED) {
        counts.insert(path.to_owned(), lines(&repo.join(path)));
    }
    Ok(counts)
}

fn unborn(env: &Env, repo: &Path) -> bool {
    let head = ["rev-parse", "--verify", "--quiet", "HEAD"];
    out(env, repo, &head, Kind::Read).is_err()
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

pub fn list_changes(env: &Env, repo: &Path, from: &Side, to: &Side) -> Result<Vec<FileChange>> {
    list_changes_with(env, repo, from, to, None)
}

pub fn list_changes_with(
    env: &Env,
    repo: &Path,
    from: &Side,
    to: &Side,
    cached: Option<Vec<FileChange>>,
) -> Result<Vec<FileChange>> {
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
        let changes = match cached {
            Some(changes) => changes,
            None => status::summary(env, repo)?.changes,
        };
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
    // Read before the diff, so a file added or committed meanwhile is in one of the two.
    let mut new = match (from, to) {
        (Rev { .. }, Worktree) => match cached {
            Some(changes) => changes,
            None => status::status(env, repo)?.changes,
        },
        _ => vec![],
    };
    new.retain(|c| c.conflicted || c.index == '?');
    let changes = parse_name_status(&out(env, repo, &args, Kind::Read)?);
    let known: HashSet<String> = new.iter().map(|c| c.path.clone()).collect();
    new.extend(changes.into_iter().filter(|c| !known.contains(&c.path)));
    Ok(new)
}

/// Files changed on `head` since its merge-base with `base`.
pub(crate) fn list_branch_changes(
    env: &Env,
    repo: &Path,
    base: &str,
    head: &str,
) -> Result<Vec<FileChange>> {
    if base == head {
        return Ok(vec![]);
    }
    let range = format!("{}...{}", arg(base)?, arg(head)?);
    let args = ["diff", "--name-status", "-z", "-M", &range, "--"];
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
    let path = path.trim_end_matches('/');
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
        [_, "tree", ..] => Ok(Content::Folder),
        [_, "blob", _, size] => match size.parse::<u64>() {
            Ok(size) if size > MAX_SIZE => Ok(Content::TooLarge { size }),
            _ => blob(state, repo, rev, &format!("{rev}:{path}")),
        },
        _ => Ok(Content::Missing),
    }
}

/// Whether git keeps the lines of `path` without the CRLF that a checkout gives them.
pub(super) fn git_made_crlf(env: &Env, repo: &Path, path: &str, side: &Side) -> Result<bool> {
    let spec = match tree(side) {
        Some(rev) => format!("{}:{path}", arg(rev)?),
        None => format!(":0:{path}"),
    };
    let raw = out(env, repo, &["cat-file", "blob", &spec], Kind::Read)?;
    Ok(!raw.contains("\r\n"))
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
    match String::from_utf8(bytes) {
        Ok(text) => Content::Text { text, fixed: None },
        Err(e) => Content::Text {
            text: String::from_utf8_lossy(e.as_bytes()).into_owned(),
            fixed: Some("It is not UTF-8, so it can only be read.".into()),
        },
    }
}

/// A file outside any repo: UTF-8 text, else binary.
pub fn loose(path: &Path) -> Result<Content> {
    let meta = fs::metadata(path)?;
    if meta.is_dir() {
        return Ok(Content::Folder);
    }
    if !meta.is_file() {
        return Err(Error::Other(format!("Not a file: {}", path.display())));
    }
    let size = meta.len();
    if size > MAX_SIZE {
        return Ok(Content::TooLarge { size });
    }
    let bytes = fs::read(path)?;
    Ok(match String::from_utf8(bytes) {
        Ok(text) if !text.as_bytes()[..text.len().min(8192)].contains(&0) => {
            Content::Text { text, fixed: None }
        }
        _ => Content::Binary,
    })
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub enum TextWrite {
    Saved(String),
    Conflict(Option<String>),
}

/// `text` as a save writes it over `old`: with its line endings, unless they are mixed, and with
/// its final newline.
pub fn format_text(old: &str, text: &str) -> String {
    let crlf = old.matches("\r\n").count();
    let mixed = crlf > 0 && crlf < old.matches('\n').count();
    let mut out = match mixed {
        true => text.into(),
        false => text.replace("\r\n", "\n"),
    };
    if !out.is_empty() && old.ends_with('\n') && !out.ends_with('\n') {
        out.push('\n');
    }
    if crlf > 0 && !mixed {
        out = out.replace('\n', "\r\n");
    }
    out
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
        meta => {
            // Its folder may have gone with it.
            if base == Some(None) && real.ancestors().any(|dir| dir.join(".git").exists()) {
                fs::create_dir_all(crate::store::parent_dir(&real))?;
            }
            write_atomic(&real, out.as_bytes(), meta.map(|m| m.permissions()))?
        }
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
            return Ok(Content::Folder);
        }
        return Ok(match out(env, &full, &["rev-parse", "HEAD"], Kind::Read) {
            Ok(sha) => Content::Submodule {
                commit: sha.trim().into(),
            },
            Err(_) => Content::Folder,
        });
    }
    if meta.is_symlink() {
        let target = fs::read_link(&full)?;
        return Ok(Content::Text {
            text: target.to_string_lossy().into_owned(),
            fixed: Some("It is a link, so it can only be read.".into()),
        });
    }
    if !meta.is_file() {
        return Ok(Content::Missing);
    }
    if meta.len() > MAX_SIZE {
        return Ok(Content::TooLarge { size: meta.len() });
    }
    let content = match fs::read(&full) {
        Ok(bytes) => classify(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Content::Missing),
        Err(e) => return Err(e.into()),
    };
    let Content::Text { text, fixed } = content else {
        return Ok(content);
    };
    let key = if path.contains('\\') {
        Cow::Owned(path.replace('\\', "/"))
    } else {
        Cow::Borrowed(path)
    };
    Ok(match unmerged_stages(env, repo, &key)? {
        Some(stages) => Content::Conflicted {
            text,
            deleted: (stages & 1 != 0) && (stages & 6 != 6),
        },
        None => Content::Text { text, fixed },
    })
}

fn custom_index(env: &Env) -> bool {
    env.vars.iter().any(|(k, _)| {
        k.eq_ignore_ascii_case("GIT_INDEX_FILE")
            || k.eq_ignore_ascii_case("GIT_DIR")
            || k.eq_ignore_ascii_case("GIT_COMMON_DIR")
            || k.eq_ignore_ascii_case("GIT_WORK_TREE")
    })
}

#[cfg(unix)]
fn index_stamp(meta: &fs::Metadata) -> IndexStamp {
    use std::os::unix::fs::MetadataExt;
    (meta.modified().ok(), meta.len(), meta.ino())
}

#[cfg(not(unix))]
fn index_stamp(meta: &fs::Metadata) -> IndexStamp {
    (meta.modified().ok(), meta.len(), 0)
}

fn parse_unmerged(text: &str) -> HashMap<String, u8> {
    let mut map = HashMap::new();
    for entry in text.split('\0') {
        let Some((meta, path)) = entry.split_once('\t') else {
            continue;
        };
        let bit = match meta.rsplit(' ').next() {
            Some("1") => 1,
            Some("2") => 2,
            Some("3") => 4,
            _ => continue,
        };
        *map.entry(path.to_owned()).or_insert(0) |= bit;
    }
    map
}

fn unmerged_stages(env: &Env, repo: &Path, path: &str) -> Result<Option<u8>> {
    if custom_index(env) {
        let text = out(
            env,
            repo,
            &["ls-files", "-u", "-z", "--", &literal(path)],
            Kind::Read,
        )?;
        return Ok(parse_unmerged(&text).get(path).copied());
    }
    let git = git_dir(env, repo)?;
    let stamp = match fs::metadata(git.join("index")) {
        Ok(meta) => index_stamp(&meta),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if let Some((cached, map)) = UNMERGED.lock().unwrap_or_else(|e| e.into_inner()).get(&git)
        && *cached == stamp
    {
        return Ok(map.get(path).copied());
    }
    let text = out(env, repo, &["ls-files", "-u", "-z"], Kind::Read)?;
    let map = parse_unmerged(&text);
    let stages = map.get(path).copied();
    UNMERGED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(git, (stamp, map));
    Ok(stages)
}

#[cfg(test)]
mod tests;

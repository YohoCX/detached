//! Trial three-way merges via `git merge-tree --write-tree` in an isolated temporary object store.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use imara_diff::{Algorithm, Diff, InternedInput};
use serde::{Deserialize, Serialize};
use tempfile::TempDir;

use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::runner::{Kind, Opts, run};

const MAX_MERGE_OUT: usize = 4 * 1024 * 1024;
const MAX_BLOB_BYTES: usize = 2 * 1024 * 1024;
const MAX_BATCH_BYTES: usize = 16 * 1024 * 1024;
const LS_TREE_MAX_PATHS: usize = 128;
const LS_TREE_MAX_BYTES: usize = 16 * 1024;

/// A file whose trial merge conflicted, with 1-based line numbers of colliding hunks in `ours`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Conflict {
    pub path: String,
    /// Empty for binary, delete, rename, or directory/file conflicts without text markers.
    #[serde(default)]
    pub lines: Vec<usize>,
}

impl Conflict {
    pub fn hunks(&self) -> usize {
        self.lines.len().max(1)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeResult {
    pub clean: bool,
    pub conflicts: Vec<Conflict>,
}

struct LoadedBlobs {
    oids: HashMap<String, String>,
    data: HashMap<String, Vec<u8>>,
}

impl LoadedBlobs {
    fn get(&self, path: &str) -> Option<&[u8]> {
        self.oids
            .get(path)
            .and_then(|oid| self.data.get(oid))
            .map(Vec::as_slice)
    }
}

struct ParsedConflict {
    proj: String,
    proj_starts: Vec<usize>,
    ours_path: Option<String>,
}

/// Temporary object store backed by the repository's objects as a read-only alternate.
pub struct TempObjects {
    _dir: TempDir,
    root: PathBuf,
    env: Env,
    next_index: usize,
}

impl TempObjects {
    pub fn new(env: &Env, repo: &Path) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let root = crate::os::canonical(dir.path()).unwrap_or_else(|_| dir.path().to_path_buf());
        let objects = root.join("objects");
        fs::create_dir(&objects)?;

        let common = super::git_common_dir(env, repo)?;
        let sep = if cfg!(windows) { ";" } else { ":" };
        let mut alternates = vec![quote_alternate(&common.join("objects"))];
        if let Some((_, v)) = env
            .vars
            .iter()
            .rev()
            .find(|(k, _)| k.eq_ignore_ascii_case("GIT_ALTERNATE_OBJECT_DIRECTORIES"))
            && !v.is_empty()
        {
            alternates.push(v.clone());
        }
        let joined = alternates.join(sep);

        const OVERRIDDEN: &[&str] = &[
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_NO_LAZY_FETCH",
            "GIT_AUTHOR_NAME",
            "GIT_AUTHOR_EMAIL",
            "GIT_COMMITTER_NAME",
            "GIT_COMMITTER_EMAIL",
        ];
        let mut isolated = env.clone();
        isolated
            .vars
            .retain(|(k, _)| !OVERRIDDEN.iter().any(|o| k.eq_ignore_ascii_case(o)));
        isolated.vars.extend([
            ("GIT_OBJECT_DIRECTORY".into(), objects.display().to_string()),
            ("GIT_ALTERNATE_OBJECT_DIRECTORIES".into(), joined),
            ("GIT_NO_LAZY_FETCH".into(), "1".into()),
            ("GIT_AUTHOR_NAME".into(), "detached".into()),
            ("GIT_AUTHOR_EMAIL".into(), "detached@local".into()),
            ("GIT_COMMITTER_NAME".into(), "detached".into()),
            ("GIT_COMMITTER_EMAIL".into(), "detached@local".into()),
        ]);

        Ok(Self {
            _dir: dir,
            root,
            env: isolated,
            next_index: 0,
        })
    }

    /// Captures uncommitted and untracked changes in `worktree` as a temporary commit on `head`.
    pub fn snapshot_worktree(&mut self, worktree: &Path, head: &str) -> Result<String> {
        let head = super::arg(head)?;
        self.next_index += 1;
        let index = self.root.join(format!("index-{}", self.next_index));
        if let Ok(gd) = super::git_dir(&self.env, worktree) {
            let real_index = gd.join("index");
            if real_index.is_file() {
                let _ = super::copy_index(&real_index, &index);
            }
        }
        let git = |args: &[&str], index: Option<&Path>| {
            let opts = Opts {
                index,
                ..Default::default()
            };
            run(&self.env, worktree, args, Kind::Read, opts)?.ok()
        };
        let tree = git(&["-c", "core.splitIndex=false", "add", "-A"], Some(&index))
            .and_then(|_| git(&["-c", "core.splitIndex=false", "write-tree"], Some(&index)));
        let _ = fs::remove_file(&index);
        let tree = tree?.text();
        let args = [
            "-c",
            "commit.gpgSign=false",
            "commit-tree",
            tree.trim(),
            "-p",
            head,
            "-m",
            "wip",
        ];
        Ok(git(&args, None)?.text().trim().to_owned())
    }

    /// Runs `git merge-tree --write-tree` between `ours` and `theirs` without touching `.git`.
    pub fn check(&self, repo: &Path, ours: &str, theirs: &str) -> Result<MergeResult> {
        let ours = super::arg(ours)?;
        let theirs = super::arg(theirs)?;
        let args = [
            "-c",
            "merge.conflictStyle=merge",
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            "-z",
            ours,
            theirs,
        ];
        let out = run(
            &self.env,
            repo,
            &args,
            Kind::Read,
            Opts {
                max_stdout: Some(MAX_MERGE_OUT),
                ..Default::default()
            },
        )?;
        match out.code {
            0 => Ok(MergeResult {
                clean: true,
                conflicts: vec![],
            }),
            1 => {
                let (tree, paths) = parse_merge_output(&out.stdout)?;
                let conflicts = self.extract_conflicts(repo, &tree, paths, ours, theirs)?;
                Ok(MergeResult {
                    clean: false,
                    conflicts,
                })
            }
            code => Err(Error::Git {
                code,
                stderr: out.stderr,
            }),
        }
    }

    fn extract_conflicts(
        &self,
        repo: &Path,
        tree: &str,
        paths: Vec<String>,
        ours: &str,
        theirs: &str,
    ) -> Result<Vec<Conflict>> {
        let mut conflicts: Vec<Conflict> = paths
            .into_iter()
            .map(|path| Conflict {
                path,
                lines: vec![],
            })
            .collect();
        if conflicts.is_empty() {
            return Ok(conflicts);
        }
        let path_refs: Vec<&str> = conflicts.iter().map(|c| c.path.as_str()).collect();
        let merged = self.load_blobs(repo, tree, &path_refs)?;
        let mut parsed = Vec::new();
        for (idx, c) in conflicts.iter().enumerate() {
            if let Some(blob) = merged.get(&c.path) {
                let pc = parse_conflict_projection(blob, ours, theirs);
                if !pc.proj_starts.is_empty() {
                    parsed.push((idx, pc));
                }
            }
        }
        if parsed.is_empty() {
            return Ok(conflicts);
        }

        let ours_paths: Vec<&str> = parsed
            .iter()
            .map(|(idx, pc)| {
                pc.ours_path
                    .as_deref()
                    .unwrap_or(conflicts[*idx].path.as_str())
            })
            .collect();
        let ours_blobs = self.load_blobs(repo, ours, &ours_paths)?;
        for (idx, pc) in parsed {
            let ours_path = pc
                .ours_path
                .as_deref()
                .unwrap_or(conflicts[idx].path.as_str());
            let lines = match ours_blobs.get(ours_path) {
                Some(blob) => map_to_ours_lines(blob, &pc.proj, &pc.proj_starts),
                None => pc.proj_starts.into_iter().map(|i| i + 1).collect(),
            };
            conflicts[idx].lines = lines;
        }
        Ok(conflicts)
    }

    fn load_blobs(&self, repo: &Path, tree_ish: &str, paths: &[&str]) -> Result<LoadedBlobs> {
        let meta = self.resolve_blobs(repo, tree_ish, paths)?;
        let data = {
            let mut oids = Vec::new();
            let mut seen = HashSet::new();
            let mut total = 0usize;
            for &path in paths {
                if let Some((oid, size)) = meta.get(path)
                    && *size <= MAX_BLOB_BYTES
                    && total.saturating_add(*size) <= MAX_BATCH_BYTES
                    && seen.insert(oid.as_str())
                {
                    total = total.saturating_add(*size);
                    oids.push(oid.as_str());
                }
            }
            self.read_blobs(repo, &oids)?
        };
        let oids = meta.into_iter().map(|(p, (oid, _))| (p, oid)).collect();
        Ok(LoadedBlobs { oids, data })
    }

    fn resolve_blobs(
        &self,
        repo: &Path,
        tree_ish: &str,
        paths: &[&str],
    ) -> Result<HashMap<String, (String, usize)>> {
        let mut unique: Vec<&str> = paths.to_vec();
        unique.sort_unstable();
        unique.dedup();
        if unique.is_empty() {
            return Ok(HashMap::new());
        }
        let mut found = HashMap::with_capacity(unique.len());
        let mut i = 0usize;
        while i < unique.len() {
            let start = i;
            let mut bytes = 0usize;
            while i < unique.len() && i - start < LS_TREE_MAX_PATHS {
                let len = unique[i].len() + 1;
                if i > start && bytes + len > LS_TREE_MAX_BYTES {
                    break;
                }
                bytes += len;
                i += 1;
            }
            let chunk = &unique[start..i];
            let mut args: Vec<&str> = Vec::with_capacity(8 + chunk.len());
            args.extend([
                "--literal-pathspecs",
                "ls-tree",
                "-r",
                "-l",
                "-z",
                "--full-tree",
                tree_ish,
                "--",
            ]);
            args.extend_from_slice(chunk);
            let opts = Opts {
                max_stdout: Some(MAX_MERGE_OUT),
                ..Default::default()
            };
            let out = run(&self.env, repo, &args, Kind::Read, opts)?.ok()?;
            for entry in out.stdout.split(|&b| b == 0).filter(|e| !e.is_empty()) {
                if let Some((path, oid, size)) = parse_ls_tree_blob(entry)
                    && unique.binary_search(&path.as_str()).is_ok()
                {
                    found.insert(path, (oid, size));
                }
            }
        }
        Ok(found)
    }

    fn read_blobs(&self, repo: &Path, oids: &[&str]) -> Result<HashMap<String, Vec<u8>>> {
        if oids.is_empty() {
            return Ok(HashMap::new());
        }
        let mut input = Vec::with_capacity(oids.len() * 41);
        for oid in oids {
            input.extend_from_slice(oid.as_bytes());
            input.push(b'\n');
        }
        let opts = Opts {
            input: Some(input),
            max_stdout: Some(MAX_BATCH_BYTES + oids.len() * 128),
            ..Default::default()
        };
        let batch = run(&self.env, repo, &["cat-file", "--batch"], Kind::Read, opts)?.ok()?;
        let mut blobs = HashMap::with_capacity(oids.len());
        let mut pos = 0usize;
        let buf = &batch.stdout;
        for &oid in oids {
            let Some(rel_nl) = buf[pos..].iter().position(|&b| b == b'\n') else {
                break;
            };
            let header = std::str::from_utf8(&buf[pos..pos + rel_nl])
                .unwrap_or("")
                .trim_end_matches('\r');
            pos += rel_nl + 1;
            let Some((_, size)) = parse_blob_meta(header) else {
                continue;
            };
            if pos.saturating_add(size) > buf.len() {
                break;
            }
            blobs.insert(oid.to_owned(), buf[pos..pos + size].to_vec());
            pos += size;
            if buf.get(pos) == Some(&b'\n') {
                pos += 1;
            }
        }
        Ok(blobs)
    }
}

fn quote_alternate(path: &Path) -> String {
    let s = path.display().to_string();
    let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

fn parse_merge_output(stdout: &[u8]) -> Result<(String, Vec<String>)> {
    let mut parts = stdout.split(|&b| b == 0);
    let tree = parts
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::Other("git merge-tree returned no tree oid".into()))?;
    let tree = String::from_utf8_lossy(tree).into_owned();
    let mut paths: Vec<String> = parts
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect();
    paths.sort();
    paths.dedup();
    Ok((tree, paths))
}

fn parse_ls_tree_blob(entry: &[u8]) -> Option<(String, String, usize)> {
    let tab = entry.iter().position(|&b| b == b'\t')?;
    let meta = std::str::from_utf8(&entry[..tab]).ok()?;
    let mut parts = meta.split_whitespace();
    let (mode, kind, oid, size) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || kind != "blob" || mode == "120000" {
        return None;
    }
    let path = String::from_utf8_lossy(&entry[tab + 1..]).into_owned();
    Some((path, oid.to_owned(), size.parse().ok()?))
}

fn parse_blob_meta(line: &str) -> Option<(&str, usize)> {
    let mut parts = line.split(' ');
    let (oid, kind, size) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || kind != "blob" {
        return None;
    }
    Some((oid, size.parse().ok()?))
}

fn parse_conflict_projection(blob: &[u8], ours: &str, theirs: &str) -> ParsedConflict {
    let mut parsed = ParsedConflict {
        proj: String::new(),
        proj_starts: Vec::new(),
        ours_path: None,
    };
    if blob.contains(&0) {
        return parsed;
    }
    let text = String::from_utf8_lossy(blob);
    #[derive(Clone, Copy)]
    enum State<'a> {
        Outside,
        Ours(usize, usize, Option<&'a str>),
        Theirs(usize, usize, Option<&'a str>),
    }
    let mut state = State::Outside;
    let mut proj_line = 0usize;
    for line in text.lines() {
        match state {
            State::Outside => {
                if let Some((width, path)) = marker_match(line, b'<', ours) {
                    state = State::Ours(proj_line, width, path);
                } else {
                    parsed.proj.push_str(line);
                    parsed.proj.push('\n');
                    proj_line += 1;
                }
            }
            State::Ours(start, width, path) => {
                if line.len() == width && line.bytes().all(|b| b == b'=') {
                    state = State::Theirs(start, width, path);
                } else {
                    parsed.proj.push_str(line);
                    parsed.proj.push('\n');
                    proj_line += 1;
                }
            }
            State::Theirs(start, width, path) => {
                if marker_match(line, b'>', theirs).is_some_and(|(w, _)| w == width) {
                    parsed.proj_starts.push(start);
                    if parsed.ours_path.is_none() {
                        parsed.ours_path = path.map(str::to_owned);
                    }
                    state = State::Outside;
                }
            }
        }
    }
    parsed
}

fn marker_match<'a>(line: &'a str, ch: u8, label: &str) -> Option<(usize, Option<&'a str>)> {
    let width = line.bytes().take_while(|&b| b == ch).count();
    if width < 7 {
        return None;
    }
    let tail = line[width..].strip_prefix(' ')?.strip_prefix(label)?;
    if tail.is_empty() {
        Some((width, None))
    } else {
        tail.strip_prefix(':')
            .map(|p| (width, (!p.is_empty()).then_some(p)))
    }
}

fn normalize_lines(blob: &[u8]) -> String {
    let text = String::from_utf8_lossy(blob);
    let mut out = String::with_capacity(text.len() + 1);
    for line in text.lines() {
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn map_to_ours_lines(ours: &[u8], proj: &str, proj_starts: &[usize]) -> Vec<usize> {
    if ours.contains(&0) || proj_starts.is_empty() {
        return proj_starts.iter().map(|&i| i + 1).collect();
    }
    let ours_norm = normalize_lines(ours);
    let input = InternedInput::new(ours_norm.as_str(), proj);
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    diff.postprocess_lines(&input);
    let mut hunks = diff.hunks().peekable();
    let (mut before_at, mut after_at) = (0usize, 0usize);
    let mut mapped = Vec::with_capacity(proj_starts.len());
    for &idx in proj_starts {
        while let Some(h) = hunks.peek() {
            let a1 = h.after.end as usize;
            if idx >= a1 {
                before_at = h.before.end as usize;
                after_at = a1;
                hunks.next();
            } else {
                break;
            }
        }
        let ours_idx = match hunks.peek() {
            Some(h) if idx >= h.after.start as usize => {
                let b0 = h.before.start as usize;
                let b1 = h.before.end as usize;
                b0 + (idx - h.after.start as usize).min(b1.saturating_sub(b0))
            }
            _ => before_at + (idx - after_at),
        };
        mapped.push(ours_idx + 1);
    }
    mapped
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::git::testutil::Sandbox;

    fn check(env: &Env, repo: &Path, ours: &str, theirs: &str) -> Result<MergeResult> {
        TempObjects::new(env, repo)?.check(repo, ours, theirs)
    }

    fn sample_lines() -> Vec<String> {
        (1..=20).map(|n| format!("line {n}")).collect()
    }

    fn text(lines: &[String]) -> String {
        format!("{}\n", lines.join("\n"))
    }

    fn edited(base: &[String], edits: &[(usize, &str)]) -> String {
        let mut lines = base.to_vec();
        for &(line, value) in edits {
            lines[line - 1] = value.into();
        }
        text(&lines)
    }

    fn conflict(path: &str, lines: &[usize]) -> Conflict {
        Conflict {
            path: path.into(),
            lines: lines.to_vec(),
        }
    }

    fn add_worktree(sb: &Sandbox, repo: &Path, branch: &str) -> PathBuf {
        let path = sb.path(branch);
        sb.git(
            repo,
            &["worktree", "add", "-qb", branch, path.to_str().unwrap()],
        );
        path
    }

    fn object_files(dir: &Path) -> BTreeSet<PathBuf> {
        let mut out = BTreeSet::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(cur) = stack.pop() {
            for entry in fs::read_dir(&cur).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    out.insert(path);
                }
            }
        }
        out
    }

    #[test]
    fn distinguishes_clean_same_file_and_multi_hunk_conflicts_without_mutating_objects() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let base = sample_lines();
        sb.commit(&repo, "shared.txt", &text(&base), "base");

        let alpha = add_worktree(&sb, &repo, "alpha");
        let clean = add_worktree(&sb, &repo, "clean");
        let same_file = add_worktree(&sb, &repo, "same-file");
        let colliding = add_worktree(&sb, &repo, "conflict");

        sb.commit(
            &alpha,
            "shared.txt",
            &edited(&base, &[(2, "line 2 alpha"), (15, "line 15 alpha")]),
            "alpha",
        );
        sb.commit(&clean, "other.txt", "clean\n", "clean");
        sb.commit(
            &same_file,
            "shared.txt",
            &edited(&base, &[(20, "line 20 same")]),
            "same",
        );
        sb.commit(
            &colliding,
            "shared.txt",
            &edited(&base, &[(2, "line 2 conflict"), (15, "line 15 conflict")]),
            "conflict",
        );

        let objects_dir = repo.join(".git").join("objects");
        let before = object_files(&objects_dir);
        let env = sb.state.env();

        assert!(check(&env, &repo, "alpha", "clean").unwrap().clean);
        assert!(check(&env, &repo, "alpha", "same-file").unwrap().clean);
        let res = check(&env, &repo, "alpha", "conflict").unwrap();
        assert!(!res.clean);
        assert_eq!(res.conflicts, [conflict("shared.txt", &[2, 15])]);
        assert_eq!(object_files(&objects_dir), before);
    }

    #[test]
    fn dirty_worktree_snapshot_ignores_gpg_sign_and_split_index() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let a = add_worktree(&sb, &repo, "a");
        let b = add_worktree(&sb, &repo, "b");
        sb.git(&repo, &["config", "commit.gpgSign", "true"]);
        sb.git(&repo, &["config", "gpg.program", "detached-missing-gpg"]);
        sb.git(&repo, &["config", "core.splitIndex", "true"]);
        sb.git(&a, &["update-index", "--split-index"]);
        fs::write(a.join("wip.txt"), "one\n").unwrap();
        fs::write(b.join("wip.txt"), "two\n").unwrap();

        let head = sb.git(&repo, &["rev-parse", "HEAD"]);
        let git_dir = repo.join(".git");
        let before = object_files(&git_dir);

        let mut temp = TempObjects::new(&sb.state.env(), &repo).unwrap();
        let oa = temp.snapshot_worktree(&a, &head).unwrap();
        let ob = temp.snapshot_worktree(&b, &head).unwrap();
        let res = temp.check(&repo, &oa, &ob).unwrap();
        assert!(!res.clean);
        assert_eq!(res.conflicts, [conflict("wip.txt", &[1])]);
        assert_eq!(object_files(&git_dir), before);
    }

    #[test]
    fn reports_exact_conflict_lines_for_paths_with_spaces() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let base = sample_lines();
        fs::create_dir_all(repo.join("docs")).unwrap();
        sb.commit(&repo, "docs/design doc.md", &text(&base), "base");

        let a = add_worktree(&sb, &repo, "a");
        let b = add_worktree(&sb, &repo, "b");
        sb.commit(
            &a,
            "docs/design doc.md",
            &edited(&base, &[(2, "line 2 a"), (15, "line 15 a")]),
            "a",
        );
        sb.commit(
            &b,
            "docs/design doc.md",
            &edited(&base, &[(2, "line 2 b"), (15, "line 15 b")]),
            "b",
        );

        let res = check(&sb.state.env(), &repo, "a", "b").unwrap();
        assert!(!res.clean);
        assert_eq!(res.conflicts, [conflict("docs/design doc.md", &[2, 15])]);
    }

    #[test]
    fn maps_conflict_lines_back_to_ours_when_theirs_inserts_or_deletes_above() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let base = sample_lines();
        sb.commit(&repo, "shared.txt", &text(&base), "base");

        let ours = add_worktree(&sb, &repo, "ours");
        let theirs_ins = add_worktree(&sb, &repo, "theirs-ins");
        let theirs_del = add_worktree(&sb, &repo, "theirs-del");

        sb.commit(
            &ours,
            "shared.txt",
            &edited(&base, &[(15, "line 15 ours")]),
            "ours",
        );

        let mut ins_lines = base.clone();
        ins_lines[14] = "line 15 theirs".into();
        ins_lines.splice(1..1, (1..=5).map(|n| format!("extra {n}")));
        sb.commit(&theirs_ins, "shared.txt", &text(&ins_lines), "theirs ins");

        let mut del_lines = base;
        del_lines[14] = "line 15 theirs".into();
        del_lines.drain(1..6);
        sb.commit(&theirs_del, "shared.txt", &text(&del_lines), "theirs del");

        let env = sb.state.env();
        assert_eq!(
            check(&env, &repo, "ours", "theirs-ins").unwrap().conflicts,
            [conflict("shared.txt", &[15])]
        );
        assert_eq!(
            check(&env, &repo, "ours", "theirs-del").unwrap().conflicts,
            [conflict("shared.txt", &[15])]
        );
        assert_eq!(
            check(&env, &repo, "theirs-ins", "ours").unwrap().conflicts,
            [conflict("shared.txt", &[20])]
        );
        assert_eq!(
            check(&env, &repo, "theirs-del", "ours").unwrap().conflicts,
            [conflict("shared.txt", &[10])]
        );
    }

    #[test]
    fn quotes_alternate_paths_and_disables_lazy_fetch() {
        assert_eq!(
            quote_alternate(Path::new(r#"C:\work\a "b"\objects"#)),
            r#""C:\\work\\a \"b\"\\objects""#
        );
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let temp = TempObjects::new(&sb.state.env(), &repo).unwrap();
        assert!(
            temp.env
                .vars
                .iter()
                .any(|(k, v)| k == "GIT_NO_LAZY_FETCH" && v == "1")
        );
        let alt = temp
            .env
            .vars
            .iter()
            .find(|(k, _)| k == "GIT_ALTERNATE_OBJECT_DIRECTORIES")
            .map(|(_, v)| v.as_str())
            .unwrap();
        assert!(alt.starts_with('"') && alt.ends_with('"'));
    }

    #[test]
    fn parses_conflict_markers_across_hunks_crlf_widths_and_renames() {
        let blob = concat!(
            "a\r\n",
            "b\r\n",
            "<<<<<<< ours\r\n",
            "ours 3\r\n",
            "=======\r\n",
            "theirs 3a\r\n",
            "theirs 3b\r\n",
            ">>>>>>> theirs\r\n",
            "d\r\n",
            "<<<<<<<<<< ours:old.txt\r\n",
            "==========\r\n",
            "theirs deletion\r\n",
            ">>>>>>>>>> theirs:new.txt\r\n",
        );
        let parsed = parse_conflict_projection(blob.as_bytes(), "ours", "theirs");
        assert_eq!(parsed.proj_starts, vec![2, 4]);
        assert_eq!(parsed.ours_path.as_deref(), Some("old.txt"));
        assert_eq!(
            map_to_ours_lines(
                b"a\r\nb\r\nours 3\r\nd\r\n",
                &parsed.proj,
                &parsed.proj_starts,
            ),
            vec![3, 5]
        );
        assert!(
            parse_conflict_projection(b"\0binary<<<<<<< ours\n", "ours", "theirs")
                .proj_starts
                .is_empty()
        );
    }
}

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use super::{MARKDOWN, OPAQUE, SETTINGS, is_markdown, over, refuse_link};
use crate::council::tree;
use crate::env::Env;
use crate::error::{Error, Result};

const MAX_HOPS: usize = 40;
// Links may form a DAG, so the walk is bounded by directories entered, not only by cycles.
const MAX_DIRS: usize = 4096;

type ScanResult<T> = std::result::Result<T, String>;

pub(super) struct TreeFile {
    pub path: String,
    pub oid: String,
    pub size: u64,
}

enum DiskTarget {
    Missing,
    File(PathBuf),
    Dir(PathBuf),
}

fn push_disk_target(queue: &mut VecDeque<String>, target: &Path) -> bool {
    if target.as_os_str().is_empty() || target.is_absolute() {
        return false;
    }
    let mut parts = Vec::new();
    for c in target.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => parts.push("..".to_owned()),
            Component::Normal(s) => match s.to_str() {
                Some(name) => parts.push(name.to_owned()),
                None => return false,
            },
            Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    for part in parts.into_iter().rev() {
        queue.push_front(part);
    }
    true
}

fn push_git_target(queue: &mut VecDeque<String>, target: &str) -> bool {
    let b = target.as_bytes();
    let drive = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
    if target.is_empty() || target.starts_with('/') || target.starts_with('\\') || drive {
        return false;
    }
    let parts: Vec<&str> = target
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    for part in parts.into_iter().rev() {
        queue.push_front(part.to_owned());
    }
    true
}

fn join_rel(repo: &Path, parts: &[String]) -> PathBuf {
    let mut path = repo.to_path_buf();
    for part in parts {
        path.push(part);
    }
    path
}

fn resolve_disk(root_canon: &Path, repo: &Path, logical: &str) -> ScanResult<DiskTarget> {
    let mut cur: Vec<String> = Vec::new();
    let mut queue: VecDeque<String> = logical.split('/').map(String::from).collect();
    let mut hops = 0usize;
    while let Some(comp) = queue.pop_front() {
        match comp.as_str() {
            "" | "." => continue,
            ".." => {
                if cur.pop().is_none() {
                    return Err(refuse_link(logical));
                }
            }
            name => {
                if cur.is_empty() && name.eq_ignore_ascii_case(".git") {
                    return Err(refuse_link(logical));
                }
                let mut path = join_rel(repo, &cur);
                path.push(name);
                let meta = match fs::symlink_metadata(&path) {
                    Ok(m) => m,
                    Err(e) if e.kind() == ErrorKind::NotFound => return Ok(DiskTarget::Missing),
                    Err(e) => return Err(e.to_string()),
                };
                if meta.file_type().is_symlink() {
                    hops += 1;
                    if hops > MAX_HOPS {
                        return Err(refuse_link(logical));
                    }
                    let target = fs::read_link(&path).map_err(|e| e.to_string())?;
                    if !push_disk_target(&mut queue, &target) {
                        return Err(refuse_link(logical));
                    }
                } else if meta.is_dir() {
                    cur.push(name.to_owned());
                } else if meta.is_file() {
                    if !queue.is_empty() {
                        return Ok(DiskTarget::Missing);
                    }
                    if !path.canonicalize().is_ok_and(|p| p.starts_with(root_canon)) {
                        return Err(refuse_link(logical));
                    }
                    return Ok(DiskTarget::File(path));
                } else {
                    return Ok(DiskTarget::Missing);
                }
            }
        }
    }
    let dir = join_rel(repo, &cur);
    if !dir.canonicalize().is_ok_and(|p| p.starts_with(root_canon)) {
        return Err(refuse_link(logical));
    }
    Ok(DiskTarget::Dir(dir))
}

struct DiskWalk<'a> {
    root: &'a Path,
    repo: &'a Path,
    md_only: bool,
    active: HashSet<PathBuf>,
    dirs: usize,
}

impl DiskWalk<'_> {
    fn walk(
        &mut self,
        logical_dir: &str,
        real_dir: &Path,
        out: &mut Vec<String>,
    ) -> ScanResult<()> {
        self.dirs += 1;
        if self.dirs > MAX_DIRS {
            return Err(too_many(logical_dir));
        }
        let canon = real_dir.canonicalize().map_err(|e| e.to_string())?;
        if !canon.starts_with(self.root) || !self.active.insert(canon.clone()) {
            return Err(refuse_link(logical_dir));
        }
        let mut names = Vec::new();
        for entry in fs::read_dir(real_dir).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
        names.sort();
        let res = (|| -> ScanResult<()> {
            for name in names {
                let logical = format!("{logical_dir}/{name}");
                match resolve_disk(self.root, self.repo, &logical)? {
                    DiskTarget::Missing => {}
                    DiskTarget::File(_) => {
                        if !self.md_only || is_markdown(&name) {
                            out.push(logical);
                        }
                    }
                    DiskTarget::Dir(sub) => self.walk(&logical, &sub, out)?,
                }
            }
            Ok(())
        })();
        self.active.remove(&canon);
        res
    }
}

pub(super) fn scan_disk(repo: &Path) -> Result<(Vec<String>, Vec<String>)> {
    if !repo.exists() {
        return Ok((Vec::new(), Vec::new()));
    }
    let root_canon = repo.canonicalize()?;
    let mut files = Vec::new();
    for p in SETTINGS.iter().chain(&[".mcp.json"]) {
        if let DiskTarget::File(_) = resolve_disk(&root_canon, repo, p).map_err(Error::Other)? {
            files.push((*p).to_owned());
        }
    }
    for dir in MARKDOWN {
        if let DiskTarget::Dir(real_dir) =
            resolve_disk(&root_canon, repo, dir).map_err(Error::Other)?
        {
            let mut walk = DiskWalk {
                root: &root_canon,
                repo,
                md_only: true,
                active: HashSet::new(),
                dirs: 0,
            };
            walk.walk(dir, &real_dir, &mut files)
                .map_err(Error::Other)?;
        }
    }
    let size = |f: &String| fs::metadata(repo.join(f)).map_or(0, |m| m.len());
    let mut refused = Vec::new();
    for dir in OPAQUE {
        match resolve_disk(&root_canon, repo, dir) {
            Err(why) => refused.push(why),
            Ok(DiskTarget::Missing) => {}
            Ok(DiskTarget::File(path)) => {
                if fs::metadata(path).map_or(0, |m| m.len()) > 1 << 20 {
                    refused.push(over(dir));
                } else {
                    files.push((*dir).to_owned());
                }
            }
            Ok(DiskTarget::Dir(real_dir)) => {
                let mut found = Vec::new();
                let mut walk = DiskWalk {
                    root: &root_canon,
                    repo,
                    md_only: false,
                    active: HashSet::new(),
                    dirs: 0,
                };
                match walk.walk(dir, &real_dir, &mut found) {
                    Err(why) => refused.push(why),
                    Ok(()) if found.iter().map(size).sum::<u64>() > 1 << 20 => {
                        refused.push(over(dir));
                    }
                    Ok(()) => files.extend(found),
                }
            }
        }
    }
    Ok((files, refused))
}

#[derive(Clone)]
struct TreeEntry {
    mode: String,
    kind: String,
    oid: String,
    size: u64,
}

enum TreeTarget {
    Missing,
    File { oid: String, size: u64 },
    Dir { rel: String, tree_oid: String },
}

struct TreeResolver<'a> {
    env: &'a Env,
    repo: &'a Path,
    sha: &'a str,
    trees: HashMap<String, BTreeMap<String, TreeEntry>>,
    links: HashMap<String, String>,
    active: HashSet<String>,
    dirs: usize,
}

impl<'a> TreeResolver<'a> {
    fn new(env: &'a Env, repo: &'a Path, sha: &'a str) -> Self {
        Self {
            env,
            repo,
            sha,
            trees: HashMap::new(),
            links: HashMap::new(),
            active: HashSet::new(),
            dirs: 0,
        }
    }

    fn list_tree(&mut self, tree_spec: &str) -> Result<&BTreeMap<String, TreeEntry>> {
        if !self.trees.contains_key(tree_spec) {
            let raw = tree::bare(
                self.env,
                self.repo,
                &["ls-tree", "-z", "-l", "--end-of-options", tree_spec],
                None,
            )?;
            let mut map = BTreeMap::new();
            for chunk in raw.split(|b| *b == 0).filter(|c| !c.is_empty()) {
                let s = String::from_utf8_lossy(chunk);
                let Some((meta, name)) = s.split_once('\t') else {
                    continue;
                };
                let mut m = meta.split_whitespace();
                let (Some(mode), Some(kind), Some(oid), Some(size)) =
                    (m.next(), m.next(), m.next(), m.next())
                else {
                    continue;
                };
                map.insert(
                    name.to_owned(),
                    TreeEntry {
                        mode: mode.to_owned(),
                        kind: kind.to_owned(),
                        oid: oid.to_owned(),
                        size: size.parse().unwrap_or(0),
                    },
                );
            }
            self.trees.insert(tree_spec.to_owned(), map);
        }
        Ok(&self.trees[tree_spec])
    }

    fn read_link(&mut self, oid: &str) -> Result<String> {
        if let Some(target) = self.links.get(oid) {
            return Ok(target.clone());
        }
        let body = tree::blobs(self.env, self.repo, &[oid])?
            .into_iter()
            .next()
            .ok_or_else(|| Error::Other("git cat-file answered short".into()))?;
        let target = String::from_utf8_lossy(&body).into_owned();
        self.links.insert(oid.to_owned(), target.clone());
        Ok(target)
    }

    fn resolve(&mut self, logical: &str) -> Result<ScanResult<TreeTarget>> {
        let mut cur: Vec<(String, String)> = Vec::new();
        let mut queue: VecDeque<String> = logical.split('/').map(String::from).collect();
        let mut hops = 0usize;
        while let Some(comp) = queue.pop_front() {
            match comp.as_str() {
                "" | "." => continue,
                ".." => {
                    if cur.pop().is_none() {
                        return Ok(Err(refuse_link(logical)));
                    }
                }
                name => {
                    if cur.is_empty() && name.eq_ignore_ascii_case(".git") {
                        return Ok(Err(refuse_link(logical)));
                    }
                    let parent = cur
                        .last()
                        .map_or(self.sha, |(_, oid)| oid.as_str())
                        .to_owned();
                    let Some(entry) = self.list_tree(&parent)?.get(name).cloned() else {
                        return Ok(Ok(TreeTarget::Missing));
                    };
                    if entry.mode == "120000" {
                        hops += 1;
                        if hops > MAX_HOPS {
                            return Ok(Err(refuse_link(logical)));
                        }
                        let target = self.read_link(&entry.oid)?;
                        if !push_git_target(&mut queue, &target) {
                            return Ok(Err(refuse_link(logical)));
                        }
                    } else if entry.kind == "tree" {
                        cur.push((name.to_owned(), entry.oid));
                    } else if entry.kind == "blob" {
                        if !queue.is_empty() {
                            return Ok(Ok(TreeTarget::Missing));
                        }
                        return Ok(Ok(TreeTarget::File {
                            oid: entry.oid,
                            size: entry.size,
                        }));
                    } else {
                        return Ok(Ok(TreeTarget::Missing));
                    }
                }
            }
        }
        let rel = cur
            .iter()
            .map(|(n, _)| n.as_str())
            .collect::<Vec<_>>()
            .join("/");
        let tree_oid = cur
            .last()
            .map_or(self.sha, |(_, oid)| oid.as_str())
            .to_owned();
        Ok(Ok(TreeTarget::Dir { rel, tree_oid }))
    }

    fn walk_dir(
        &mut self,
        logical_dir: &str,
        rel_dir: &str,
        tree_oid: &str,
        md_only: bool,
        out: &mut Vec<TreeFile>,
    ) -> Result<ScanResult<()>> {
        self.dirs += 1;
        if self.dirs > MAX_DIRS {
            return Ok(Err(too_many(logical_dir)));
        }
        if !self.active.insert(rel_dir.to_owned()) {
            return Ok(Err(refuse_link(logical_dir)));
        }
        let names: Vec<String> = self.list_tree(tree_oid)?.keys().cloned().collect();
        for name in names {
            let logical = format!("{logical_dir}/{name}");
            match self.resolve(&logical)? {
                Err(why) => {
                    self.active.remove(rel_dir);
                    return Ok(Err(why));
                }
                Ok(TreeTarget::Missing) => {}
                Ok(TreeTarget::File { oid, size }) => {
                    if !md_only || is_markdown(&name) {
                        out.push(TreeFile {
                            path: logical,
                            oid,
                            size,
                        });
                    }
                }
                Ok(TreeTarget::Dir { rel, tree_oid }) => {
                    if let Err(why) = self.walk_dir(&logical, &rel, &tree_oid, md_only, out)? {
                        self.active.remove(rel_dir);
                        return Ok(Err(why));
                    }
                }
            }
        }
        self.active.remove(rel_dir);
        Ok(Ok(()))
    }
}

pub(super) fn scan_tree(env: &Env, repo: &Path, sha: &str) -> Result<(Vec<TreeFile>, Vec<String>)> {
    let mut resolver = TreeResolver::new(env, repo, sha);
    let mut files = Vec::new();
    for p in SETTINGS.iter().chain(&[".mcp.json"]) {
        if let TreeTarget::File { oid, size } = resolver.resolve(p)?.map_err(Error::Other)? {
            files.push(TreeFile {
                path: (*p).to_owned(),
                oid,
                size,
            });
        }
    }
    for dir in MARKDOWN {
        if let TreeTarget::Dir { rel, tree_oid } = resolver.resolve(dir)?.map_err(Error::Other)? {
            resolver.active.clear();
            resolver.dirs = 0;
            resolver
                .walk_dir(dir, &rel, &tree_oid, true, &mut files)?
                .map_err(Error::Other)?;
        }
    }
    let mut refused = Vec::new();
    for dir in OPAQUE {
        match resolver.resolve(dir)? {
            Err(why) => refused.push(why),
            Ok(TreeTarget::Missing) => {}
            Ok(TreeTarget::File { oid, size }) => {
                if size > 1 << 20 {
                    refused.push(over(dir));
                } else {
                    files.push(TreeFile {
                        path: (*dir).to_owned(),
                        oid,
                        size,
                    });
                }
            }
            Ok(TreeTarget::Dir { rel, tree_oid }) => {
                let mut found = Vec::new();
                resolver.active.clear();
                resolver.dirs = 0;
                match resolver.walk_dir(dir, &rel, &tree_oid, false, &mut found)? {
                    Err(why) => refused.push(why),
                    Ok(()) if found.iter().map(|f| f.size).sum::<u64>() > 1 << 20 => {
                        refused.push(over(dir));
                    }
                    Ok(()) => files.extend(found),
                }
            }
        }
    }
    Ok((files, refused))
}

fn too_many(dir: &str) -> String {
    format!("{dir} has over {MAX_DIRS} directories: the scan refuses it")
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::super::{FILE, Project, load, trust};
    use crate::git::testutil::Sandbox;

    #[test]
    fn project_and_at_follow_in_repo_symlinks_and_refuse_escaping_ones_alike() {
        use std::fs;
        use std::path::Path;

        use super::super::{at, project};
        use crate::adapters::{CLAUDE, CODEX};
        use crate::testutil::{remove_dir_symlink, symlink_dir, symlink_file};

        let write = |r: &Path, p: &str, text: &str| {
            fs::create_dir_all(r.join(p).parent().unwrap()).unwrap();
            fs::write(r.join(p), text).unwrap();
        };

        let sb = Sandbox::new();
        let outer = sb.path("outside.json");
        fs::write(&outer, r#"{"env":{"LEAK":"1"}}"#).unwrap();
        let r = sb.path("repo");
        fs::create_dir_all(r.join(".claude/skills/x")).unwrap();
        sb.git(&r, &["init", "-q"]);
        sb.git(&r, &["config", "core.symlinks", "true"]);

        // In-repo file and directory symlinks are followed identically by project() and at().
        write(&r, "shared/settings.json", r#"{"env":{"A":"1"}}"#);
        write(
            &r,
            "shared/skills/s/SKILL.md",
            "---\nname: s\nallowed-tools: Bash\n---\nbody\n",
        );
        write(&r, "shared/codex/config.toml", "model = \"x\"\n");
        symlink_file("../shared/settings.json", r.join(".claude/settings.json")).unwrap();
        symlink_dir(
            "../../../shared/skills/s",
            r.join(".claude/skills/x/linked"),
        )
        .unwrap();
        symlink_dir("shared/codex", r.join(".codex")).unwrap();
        sb.git(&r, &["add", "-A"]);
        sb.git(&r, &["commit", "-qm", "in-repo-links"]);

        let env = sb.state.env();
        let head = sb.git(&r, &["rev-parse", "HEAD"]);
        let on_disk = project(&env, &r).unwrap();
        let at_sha = at(&env, &r, &head).unwrap();
        assert_eq!(on_disk, at_sha);
        assert!(on_disk.refused.is_empty());
        assert!(on_disk.items.contains(&"Environment: A".to_owned()));
        assert!(
            on_disk
                .items
                .contains(&".claude/skills/x/linked/SKILL.md: allowed-tools: Bash".to_owned())
        );
        assert!(
            on_disk
                .items
                .contains(&".codex/config.toml: unparsed".to_owned())
        );

        // Escaping symlink in .codex refuses CODEX alone in both project() and at().
        symlink_file("../../../outside.json", r.join("shared/codex/escape.json")).unwrap();
        sb.git(&r, &["add", "-A"]);
        sb.git(&r, &["commit", "-qm", "codex-escape"]);
        let head = sb.git(&r, &["rev-parse", "HEAD"]);
        for scan in [project(&env, &r).unwrap(), at(&env, &r, &head).unwrap()] {
            assert!(scan.refuses(CLAUDE.trust).is_none());
            assert!(scan.refuses(CODEX.trust).unwrap().contains("link"));
        }
        fs::remove_file(r.join("shared/codex/escape.json")).unwrap();

        // Escaping symlink in .claude fails both project() and at().
        fs::remove_file(r.join(".claude/settings.json")).unwrap();
        symlink_file("../../outside.json", r.join(".claude/settings.json")).unwrap();
        sb.git(&r, &["add", "-A"]);
        sb.git(&r, &["commit", "-qm", "claude-escape"]);
        let head = sb.git(&r, &["rev-parse", "HEAD"]);
        assert!(project(&env, &r).unwrap_err().to_string().contains("link"));
        assert!(
            at(&env, &r, &head)
                .unwrap_err()
                .to_string()
                .contains("link")
        );

        // Symlink targeting .GIT (case-insensitively) is refused by both project() and at().
        fs::remove_file(r.join(".claude/settings.json")).unwrap();
        symlink_file("../.GIT/config", r.join(".claude/settings.json")).unwrap();
        sb.git(&r, &["add", "-A"]);
        sb.git(&r, &["commit", "-qm", "git-dir-case"]);
        let head = sb.git(&r, &["rev-parse", "HEAD"]);
        assert!(project(&env, &r).unwrap_err().to_string().contains("link"));
        assert!(
            at(&env, &r, &head)
                .unwrap_err()
                .to_string()
                .contains("link")
        );

        // Directory symlink cycle inside the repo fails both project() and at().
        fs::remove_file(r.join(".claude/settings.json")).unwrap();
        symlink_file("../shared/settings.json", r.join(".claude/settings.json")).unwrap();
        symlink_dir("..", r.join(".claude/skills/x/loop")).unwrap();
        sb.git(&r, &["add", "-A"]);
        sb.git(&r, &["commit", "-qm", "cycle"]);
        let head = sb.git(&r, &["rev-parse", "HEAD"]);
        assert!(project(&env, &r).unwrap_err().to_string().contains("link"));
        assert!(
            at(&env, &r, &head)
                .unwrap_err()
                .to_string()
                .contains("link")
        );

        // A symlink DAG is refused by its directory count instead of being walked 2^n times.
        remove_dir_symlink(r.join(".claude/skills/x/loop")).unwrap();
        for i in 0..16 {
            fs::create_dir_all(r.join(format!("dag/l{i}"))).unwrap();
            for name in ["a", "b"] {
                symlink_dir(format!("../l{}", i + 1), r.join(format!("dag/l{i}/{name}"))).unwrap();
            }
        }
        write(&r, "dag/l16/end.md", "x");
        symlink_dir("../../dag/l0", r.join(".claude/skills/dag")).unwrap();
        sb.git(&r, &["add", "-A"]);
        sb.git(&r, &["commit", "-qm", "dag"]);
        let head = sb.git(&r, &["rev-parse", "HEAD"]);
        assert!(
            project(&env, &r)
                .unwrap_err()
                .to_string()
                .contains("directories")
        );
        assert!(
            at(&env, &r, &head)
                .unwrap_err()
                .to_string()
                .contains("directories")
        );
    }

    #[test]
    fn trust_writes_serialize_on_the_cross_process_file_lock() {
        let sb = Sandbox::new();
        let dir = sb.path("cfg");
        let lock_path = dir.join(format!(".{FILE}.lock"));
        let held = crate::store::file_lock(&lock_path).unwrap();

        let p_b = Project {
            fingerprint: "b file\n".into(),
            ..Default::default()
        };
        let (done_tx, done_rx) = mpsc::channel();
        let dir_ref = &dir;
        let p_b_ref = &p_b;
        std::thread::scope(|s| {
            let t = s.spawn(move || {
                trust(dir_ref, "repo-b", p_b_ref).unwrap();
                done_tx.send(()).unwrap();
            });
            // Simulate another process updating agent-trust.json while holding the lock.
            crate::store::atomic(&dir.join(FILE), br#"{"repo-a":"a file\n"}"#).unwrap();
            assert!(done_rx.try_recv().is_err());
            drop(held);
            let limit = crate::testutil::scaled(Duration::from_secs(5));
            done_rx.recv_timeout(limit).unwrap();
            t.join().unwrap();
        });

        let all = load(&dir);
        assert_eq!(all.get("repo-a").map(String::as_str), Some("a file\n"));
        assert_eq!(all.get("repo-b").map(String::as_str), Some("b file\n"));
    }
}

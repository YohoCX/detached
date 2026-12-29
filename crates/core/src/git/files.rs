//! File lists for the tree and quick open.

use std::collections::HashMap;
use std::path::{Component, Path};
use std::sync::atomic::Ordering;

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use ignore::{Match, WalkBuilder};

use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::runner::{Kind, Opts, run};
use crate::git::status;
use crate::git::{arg, git_common_dir};
use crate::state::Cancel;
use crate::types::{FileChange, FileEntry};

/// A working-tree walk with git's ignore rules.
pub fn walker(repo: &Path) -> WalkBuilder {
    let mut b = WalkBuilder::new(repo);
    b.hidden(false)
        .parents(false)
        .ignore(false)
        .filter_entry(|e| {
            e.depth() == 0
                || (e.file_name() != ".git"
                    && !e
                        .file_type()
                        .is_some_and(|t| t.is_dir() && checkout(e.path())))
        });
    b
}

fn checkout(dir: &Path) -> bool {
    dir.join(".git").symlink_metadata().is_ok()
}

pub(super) fn relative_path(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|c| matches!(c, Component::Normal(name) if name != ".git"))
}

pub(super) fn working_path(repo: &Path, path: &Path) -> bool {
    if !relative_path(path) {
        return false;
    }
    let mut dir = repo.to_path_buf();
    let mut parts = path.components().peekable();
    while let Some(part) = parts.next() {
        dir.push(part);
        if parts.peek().is_some() && (dir.is_symlink() || checkout(&dir)) {
            return false;
        }
    }
    true
}

pub fn working_file(repo: &Path, path: &str) -> bool {
    working_path(repo, Path::new(path)) && !checkout(&repo.join(path))
}

pub fn revision_file(env: &Env, repo: &Path, rev: &str, path: &str) -> Result<bool> {
    let spec = format!("{}:{path}", arg(rev)?);
    let got = run(
        env,
        repo,
        &["cat-file", "-t", &spec],
        Kind::Read,
        Opts::default(),
    )?;
    Ok(got.code == 0 && got.stdout.trim_ascii() == b"blob")
}

/// Working-tree files (None) or the files at `rev`, sorted.
pub fn paths(env: &Env, repo: &Path, rev: Option<&str>) -> Result<Vec<String>> {
    paths_with(env, repo, rev, None)
}

pub(crate) fn paths_with(
    env: &Env,
    repo: &Path,
    rev: Option<&str>,
    cancel: Option<&Cancel>,
) -> Result<Vec<String>> {
    let cancelled = || cancel.is_some_and(|c| c.load(Ordering::Relaxed));
    if cancelled() {
        return Err(Error::Cancelled);
    }
    let mut v: Vec<String> = match rev {
        Some(rev) => run(
            env,
            repo,
            &["ls-tree", "-r", "-z", "--name-only", arg(rev)?],
            Kind::Read,
            Opts {
                cancel,
                ..Default::default()
            },
        )?
        .ok()?
        .text()
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(String::from)
        .collect(),
        None => {
            let mut found = vec![];
            for e in walker(repo).build().flatten() {
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                if e.file_type().is_some_and(|t| !t.is_dir())
                    && let Some(path) = e.path().strip_prefix(repo).ok().and_then(Path::to_str)
                {
                    found.push(slashed(path));
                }
            }
            found
        }
    };
    v.sort_unstable();
    Ok(v)
}

/// Git's separator, so walk paths match status paths on Windows too.
pub fn slashed(p: &str) -> String {
    if cfg!(windows) {
        p.replace('\\', "/")
    } else {
        p.to_string()
    }
}

/// The last segment of a disk path, which may use `\` on Windows.
pub fn folder_name(p: &str) -> &str {
    p.split(['/', '\\']).rfind(|s| !s.is_empty()).unwrap_or(p)
}

pub fn list_files(env: &Env, repo: &Path, rev: Option<&str>) -> Result<Vec<FileEntry>> {
    let files = paths(env, repo, rev)?;
    let changes = match rev {
        Some(_) => vec![],
        None => status::summary(env, repo)?.changes,
    };
    Ok(file_entries(files, &changes))
}

fn file_entries(files: Vec<String>, changes: &[FileChange]) -> Vec<FileEntry> {
    let by_path: HashMap<&str, &FileChange> =
        changes.iter().map(|c| (c.path.as_str(), c)).collect();
    files
        .into_iter()
        .map(|path| {
            let change = by_path.get(path.as_str()).map(|c| (*c).clone());
            FileEntry {
                path,
                change,
                ignored: false,
                lazy: false,
            }
        })
        .collect()
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TreeSettings {
    pub hidden: Vec<String>,
    #[serde(flatten)]
    pub other: std::collections::BTreeMap<String, serde_json::Value>,
}

impl TreeSettings {
    pub fn matcher(&self) -> impl Fn(&str) -> bool + use<> {
        let rules: Vec<_> = self.hidden.iter().filter_map(|p| rule(p).ok()).collect();
        move |path| {
            rules
                .iter()
                .any(|g| path.split('/').any(|n| g.matched(n, false).is_ignore()))
        }
    }
}

/// A hidden name as a gitignore line, where `!` and `#` start a name, not a negation or comment.
pub fn rule(pattern: &str) -> Result<Gitignore> {
    if pattern.contains('/') {
        return Err(Error::Other(format!("'{pattern}': a name, not a path")));
    }
    let mut b = GitignoreBuilder::new("");
    let line = match pattern.starts_with(['!', '#']) {
        true => format!("\\{pattern}"),
        false => pattern.to_string(),
    };
    let invalid = |e: ignore::Error| Error::Other(e.to_string());
    b.add_line(None, &line).map_err(invalid)?;
    b.build().map_err(invalid)
}

/// The pattern that fits `name` alone.
pub fn literal_name(name: &str) -> String {
    let mut pattern = String::new();
    for c in name.chars() {
        if matches!(c, '\\' | '*' | '?' | '[' | ']' | '{' | '}' | ' ') {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern
}

/// Hides the file or folder named `name` in every repository.
pub fn hide(state: &crate::state::AppState, name: &str) -> Result<()> {
    change_hidden(state, literal_name(name), true)
}

pub fn change_hidden(state: &crate::state::AppState, pattern: String, add: bool) -> Result<()> {
    if add {
        rule(&pattern)?;
    }
    state.change_block("files", |settings: &mut TreeSettings| {
        if !add {
            settings.hidden.retain(|p| p != &pattern);
        } else if !pattern.is_empty() && !settings.hidden.contains(&pattern) {
            settings.hidden.push(pattern);
        }
    })?;
    Ok(())
}

pub fn tree(env: &Env, repo: &Path, rev: Option<&str>) -> Result<Vec<FileEntry>> {
    tree_with_changes(env, repo, rev, None)
}

pub fn tree_with_changes(
    env: &Env,
    repo: &Path,
    rev: Option<&str>,
    changes: Option<&[FileChange]>,
) -> Result<Vec<FileEntry>> {
    if rev.is_some() {
        return list_files(env, repo, rev);
    }
    let owned;
    let changes = match changes {
        Some(changes) => changes,
        None => {
            owned = status::summary(env, repo)?.changes;
            &owned
        }
    };
    let by_path: HashMap<&str, &FileChange> =
        changes.iter().map(|c| (c.path.as_str(), c)).collect();
    let mut ignores = vec![Gitignore::global().0];
    if let Ok(common) = git_common_dir(env, repo) {
        let exclude = common.join("info").join("exclude");
        if exclude.is_file() {
            let mut b = GitignoreBuilder::new(repo);
            let _ = b.add(exclude);
            if let Ok(gi) = b.build() {
                ignores.push(gi);
            }
        }
    }
    let mut entries = Vec::new();
    visit_tree(repo, repo, false, &mut ignores, &by_path, &mut entries)?;
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(entries)
}

fn is_ignored(ignores: &[Gitignore], path: &Path, is_dir: bool) -> bool {
    for gi in ignores.iter().rev() {
        match gi.matched(path, is_dir) {
            Match::Ignore(_) => return true,
            Match::Whitelist(_) => return false,
            Match::None => {}
        }
    }
    false
}

fn visit_tree(
    repo: &Path,
    dir: &Path,
    dot: bool,
    ignores: &mut Vec<Gitignore>,
    by_path: &HashMap<&str, &FileChange>,
    entries: &mut Vec<FileEntry>,
) -> Result<()> {
    let read = match std::fs::read_dir(dir) {
        Ok(read) => read,
        Err(e) if dir == repo => return Err(e.into()),
        Err(_) => return Ok(()),
    };
    let mut items = Vec::new();
    let mut has_gitignore = false;
    for e in read.flatten() {
        if e.file_name() == ".gitignore" {
            has_gitignore = true;
        }
        items.push(e);
    }
    if has_gitignore {
        ignores.push(Gitignore::new(dir.join(".gitignore")).0);
    }
    visit_items(repo, items, dot, ignores, by_path, entries);
    if has_gitignore {
        ignores.pop();
    }
    Ok(())
}

fn visit_items(
    repo: &Path,
    items: Vec<std::fs::DirEntry>,
    dot: bool,
    ignores: &mut Vec<Gitignore>,
    by_path: &HashMap<&str, &FileChange>,
    entries: &mut Vec<FileEntry>,
) {
    for e in items {
        let name = e.file_name();
        if name == ".git" {
            continue;
        }
        let path = e.path();
        let Ok(ft) = e.file_type() else {
            continue;
        };
        let is_dir = ft.is_dir();
        if is_dir && checkout(&path) {
            continue;
        }
        let dot = dot || name.to_string_lossy().starts_with('.');
        let ignored = is_ignored(ignores, &path, is_dir);
        if ignored && !dot {
            continue;
        }
        let Some(rel) = path.strip_prefix(repo).ok().and_then(Path::to_str) else {
            continue;
        };
        let relative = slashed(rel);
        if is_dir {
            entries.push(FileEntry {
                path: format!("{relative}/"),
                change: None,
                ignored,
                lazy: ignored,
            });
            if !ignored {
                let _ = visit_tree(repo, &path, dot, ignores, by_path, entries);
            }
        } else if ignored {
            entries.push(FileEntry {
                path: relative,
                change: None,
                ignored: true,
                lazy: false,
            });
        } else {
            let change = by_path.get(relative.as_str()).map(|c| (*c).clone());
            entries.push(FileEntry {
                path: relative,
                change,
                ignored: false,
                lazy: false,
            });
        }
    }
}

/// One level beneath an ignored folder; descendants stay lazy.
pub fn children(repo: &Path, dir: &str) -> Result<Vec<FileEntry>> {
    let path = Path::new(dir);
    if !relative_path(path) {
        return Err(Error::Other("Invalid tree directory".into()));
    }
    let mut folder = repo.to_path_buf();
    for part in path.components() {
        folder.push(part);
        if !folder.symlink_metadata()?.is_dir() || checkout(&folder) {
            return Ok(vec![]);
        }
    }
    let mut entries = vec![];
    for e in std::fs::read_dir(folder)?.flatten() {
        let name = e.file_name();
        if name == ".git" {
            continue;
        }
        let path = format!("{dir}/{}", name.to_string_lossy());
        let Ok(ft) = e.file_type() else {
            continue;
        };
        let lazy = ft.is_dir();
        if lazy && checkout(&e.path()) {
            continue;
        }
        entries.push(FileEntry {
            path: if lazy { format!("{path}/") } else { path },
            change: None,
            ignored: true,
            lazy,
        });
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;

    #[test]
    fn a_folder_is_named_by_its_last_segment() {
        assert_eq!(folder_name("/home/me/dev/"), "dev");
        assert_eq!(folder_name(r"C:\me\dev\"), "dev");
    }

    #[test]
    fn worktree_listing_respects_gitignore_and_carries_status() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        sb.commit(&work, ".gitignore", "target/\n*.log\n", "ignore");
        std::fs::create_dir_all(work.join("target/debug")).unwrap();
        std::fs::write(work.join("target/debug/x"), "").unwrap();
        std::fs::write(work.join("a.log"), "").unwrap();
        std::fs::write(work.join("f"), "changed\n").unwrap();
        std::fs::create_dir(work.join("new")).unwrap();
        std::fs::write(work.join("new/n.rs"), "").unwrap();

        let files = list_files(&sb.state.env(), &work, None).unwrap();
        let summary: Vec<_> = files
            .iter()
            .map(|e| (e.path.as_str(), e.change.as_ref().map(|c| c.worktree)))
            .collect();
        assert_eq!(
            summary,
            [
                (".gitignore", None),
                ("f", Some('M')),
                ("new/n.rs", Some('?'))
            ]
        );
    }

    #[test]
    fn dot_entries_include_ignored_folders_lazily_and_names_are_hidden_as_written() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        sb.commit(
            &work,
            ".gitignore",
            ".claude/worktrees/\n.revmux/tasks/\ntarget/\n*.log\n",
            "ignore",
        );
        for path in [
            ".claude/worktrees/x/file",
            ".revmux/tasks/a.json",
            ".revmux/notes.md",
            "target/debug/big",
            "build.log",
            ".hidden.log",
            ".revmux/inside.log",
        ] {
            let path = work.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        std::fs::create_dir(work.join(".empty")).unwrap();
        let env = sb.state.env();
        let entries = tree(&env, &work, None).unwrap();
        for path in [".claude/worktrees/", ".revmux/tasks/"] {
            let e = entries.iter().find(|e| e.path == path).unwrap();
            assert!(e.ignored && e.lazy);
        }
        let notes = entries
            .iter()
            .find(|e| e.path == ".revmux/notes.md")
            .unwrap();
        assert!(!notes.ignored);
        assert_eq!(notes.change.as_ref().unwrap().worktree, '?');
        assert!(entries.iter().any(|e| e.path == ".empty/"));
        assert!(entries.iter().any(|e| e.path == ".hidden.log" && e.ignored));
        assert!(
            entries
                .iter()
                .any(|e| e.path == ".revmux/inside.log" && e.ignored)
        );
        assert!(!entries.iter().any(|e| e.path.starts_with("target")
            || e.path == "build.log"
            || e.path.ends_with("a.json")
            || e.path == ".claude/worktrees/x/file"));
        let kids = children(&work, ".claude/worktrees").unwrap();
        assert_eq!(kids.len(), 1);
        assert_eq!(kids[0].path, ".claude/worktrees/x/");
        assert!(kids[0].lazy && kids[0].ignored);
        let quick = paths(&env, &work, None).unwrap();
        assert!(
            !quick
                .iter()
                .any(|p| p.contains("worktrees") || p.contains("tasks") || p.ends_with(".log"))
        );
        for name in [".claude", ".claude", ".config[old] *"] {
            hide(&sb.state, name).unwrap();
        }
        let saved = crate::settings::Settings::load(&sb.state.config_dir)
            .block::<TreeSettings>("files")
            .unwrap();
        assert_eq!(saved.hidden, [".claude", r".config\[old\]\ \*"]);
        let hidden = saved.matcher();
        assert!(hidden(".config[old] *") && !hidden(".configo *") && !hidden(".config[old] x"));
        assert!(rule("[z-a]").is_err() && rule("dist/").is_err() && rule("!a").is_ok());
    }

    #[test]
    fn each_checkout_is_walked_from_its_own_root() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        sb.commit(&work, ".gitignore", ".cache/\n", "ignore");
        let linked = sb.path("linked");
        sb.git(
            &work,
            &["worktree", "add", "--detach", linked.to_str().unwrap()],
        );
        sb.git(&linked, &["clone", "-q", work.to_str().unwrap(), "nested"]);
        for path in [".cache/a", "nested/.cache/a"] {
            let path = linked.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        assert!(matches!(
            crate::git::diff::content(
                &sb.state,
                &linked,
                &crate::types::Side::Worktree,
                "nested/f"
            )
            .unwrap(),
            crate::types::Content::Missing
        ));
        let ignored = linked.join(".cache/inside");
        sb.git(
            &work,
            &["worktree", "add", "--detach", ignored.to_str().unwrap()],
        );
        let env = sb.state.env();
        let entries = tree(&env, &linked, None).unwrap();
        assert!(
            entries
                .iter()
                .any(|e| e.path == ".cache/" && e.ignored && e.lazy)
        );
        assert!(entries.iter().all(|e| !e.path.starts_with("nested/")));
        assert_eq!(
            paths(&env, &linked.join("nested"), None).unwrap(),
            [".gitignore", "f"]
        );
        assert_eq!(children(&linked, ".cache").unwrap()[0].path, ".cache/a");
        assert!(children(&linked, ".cache/inside").unwrap().is_empty());
        let old: FileEntry = serde_json::from_str(r#"{"path":"f","change":null}"#).unwrap();
        assert!(!old.ignored && !old.lazy);
    }

    #[test]
    fn listing_at_a_rev() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let first = sb.git(&work, &["rev-parse", "HEAD"]);
        std::fs::create_dir(work.join("src")).unwrap();
        sb.commit(&work, "src/main.rs", "fn main() {}\n", "main");
        let env = sb.state.env();
        let at = |rev| paths(&env, &work, Some(rev)).unwrap();
        assert_eq!(at("HEAD"), ["f", "src/main.rs"]);
        assert_eq!(at(&first), ["f"]);
        assert!(
            list_files(&env, &work, Some("HEAD"))
                .unwrap()
                .iter()
                .all(|e| e.change.is_none())
        );
        assert!(paths(&env, &work, Some("-x")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_subdirectory_does_not_abort_the_tree() {
        use std::os::unix::fs::PermissionsExt;

        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        struct Restore(std::path::PathBuf);
        impl Drop for Restore {
            fn drop(&mut self) {
                let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
            }
        }
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        sb.commit(&work, "ok.txt", "ok\n", "ok");
        let locked = work.join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::write(locked.join("secret.txt"), "x").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let _restore_sub = Restore(locked.clone());

        let env = sb.state.env();
        let entries = tree(&env, &work, None).unwrap();
        assert!(entries.iter().any(|e| e.path == "ok.txt"));
        assert!(entries.iter().any(|e| e.path == "locked/"));
        assert!(!entries.iter().any(|e| e.path == "locked/secret.txt"));
        assert!(children(&work, "locked").is_err());

        let unreadable_root = sb.path("unreadable");
        std::fs::create_dir(&unreadable_root).unwrap();
        std::fs::set_permissions(&unreadable_root, std::fs::Permissions::from_mode(0o000)).unwrap();
        let _restore_root = Restore(unreadable_root.clone());
        assert!(tree_with_changes(&env, &unreadable_root, None, Some(&[])).is_err());
    }
}

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use crate::types::RepoInfo;

const DEPTH: u32 = 3;

/// Repos in and up to 3 levels below each folder, sorted by path; the first folder wins a duplicate.
pub fn discover(folders: &[String], excluded: &[String]) -> Vec<RepoInfo> {
    let mut repos = BTreeMap::new();
    for f in folders {
        let f = f.trim_end_matches('/');
        walk(Path::new(f), 0, f, excluded, &mut repos);
    }
    repos.into_values().collect()
}

fn walk(
    dir: &Path,
    depth: u32,
    folder: &str,
    excluded: &[String],
    out: &mut BTreeMap<String, RepoInfo>,
) {
    let path = dir.to_string_lossy().into_owned();
    if excluded.contains(&path) {
        return;
    }
    let dot_git = dir.join(".git");
    if dot_git.exists() {
        let name = dir
            .strip_prefix(folder)
            .ok()
            .and_then(Path::to_str)
            .filter(|p| !p.is_empty())
            .map(super::files::slashed)
            .or_else(|| dir.file_name().map(|n| n.to_string_lossy().into()))
            .unwrap_or_else(|| path.clone());
        out.entry(path.clone()).or_insert(RepoInfo {
            path,
            name,
            folder: folder.into(),
            worktree_of: worktree_of(dir, &dot_git),
            read_only: false,
        });
        return;
    }
    if depth == DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with('.')
            && name != "node_modules"
            && e.file_type().is_ok_and(|t| t.is_dir())
        {
            walk(&e.path(), depth + 1, folder, excluded, out);
        }
    }
}

/// A linked worktree's `.git` file reads `gitdir: <main>/.git/worktrees/<name>`.
pub(crate) fn worktree_of(dir: &Path, dot_git: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dot_git).ok()?;
    let gitdir = dir.join(text.strip_prefix("gitdir:")?.trim());
    let common = gitdir
        .parent()
        .filter(|p| p.ends_with("worktrees"))?
        .parent()?;
    let main = common.parent().filter(|_| common.ends_with(".git"))?;
    // Lexically, since `gitdir` may be relative (`git worktree add --relative-paths`).
    let mut norm = PathBuf::new();
    for c in main.components() {
        match c {
            Component::ParentDir => drop(norm.pop()),
            Component::CurDir => {}
            c => norm.push(c),
        }
    }
    Some(norm.to_string_lossy().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn walks_three_levels_and_skips_what_it_should() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let rel = |p: &str| p.split('/').collect::<PathBuf>();
        let repo = |p: &str| fs::create_dir_all(root.join(rel(p)).join(".git")).unwrap();
        repo("a");
        repo("a/nested"); // inside a repo: not listed
        repo("x/y/z");
        repo("x/y/z2/deep"); // 4 levels below the root, 3 below `x`
        repo("node_modules/pkg");
        repo(".hidden/r");
        repo("excluded");
        fs::create_dir_all(root.join(rel("x/wt"))).unwrap();
        fs::write(root.join(rel("x/wt/.git")), "gitdir: /elsewhere\n").unwrap();

        let root_s = root.to_str().unwrap().to_string();
        let x = root.join("x").to_str().unwrap().to_string();
        let excluded = vec![root.join("excluded").to_str().unwrap().to_string()];
        let found: Vec<(PathBuf, String)> = discover(&[root_s.clone(), format!("{x}/")], &excluded)
            .into_iter()
            .map(|r| {
                (
                    Path::new(&r.path).strip_prefix(root).unwrap().to_path_buf(),
                    r.folder,
                )
            })
            .collect();
        let want = [
            (rel("a"), &root_s),
            (rel("x/wt"), &root_s),
            (rel("x/y/z"), &root_s),
            (rel("x/y/z2/deep"), &x),
        ];
        assert_eq!(found, want.map(|(p, f)| (p, f.clone())));
        assert!(
            discover(std::slice::from_ref(&root_s), &excluded)
                .iter()
                .all(|r| !r.path.ends_with("deep"))
        );
    }

    #[test]
    fn a_folder_that_is_a_repo_counts() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join(".git")).unwrap();
        let f = tmp.path().to_str().unwrap().to_string();
        let repos = discover(std::slice::from_ref(&f), &[]);
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0].path, f);
    }

    #[test]
    fn names_are_paths_below_the_folder_and_worktrees_point_at_their_main_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("app/api/.git/worktrees/wt")).unwrap();
        fs::create_dir_all(root.join("app/web/.git")).unwrap();
        fs::create_dir_all(root.join("api-wt")).unwrap();
        let abs = root.join("app/api/.git/worktrees/wt");
        fs::write(
            root.join("api-wt/.git"),
            format!("gitdir: {}\n", abs.display()),
        )
        .unwrap();
        fs::create_dir_all(root.join("rel-wt")).unwrap();
        fs::write(
            root.join("rel-wt/.git"),
            "gitdir: ../app/api/.git/worktrees/wt\n",
        )
        .unwrap();
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(
            root.join("sub/.git"),
            "gitdir: ../app/web/.git/modules/sub\n",
        )
        .unwrap();

        let root_s = root.to_str().unwrap().to_string();
        let api = root.join("app").join("api").to_string_lossy().into_owned();
        let got: Vec<(String, Option<String>)> = discover(std::slice::from_ref(&root_s), &[])
            .into_iter()
            .map(|r| (r.name, r.worktree_of))
            .collect();
        assert_eq!(
            got,
            [
                ("api-wt".into(), Some(api.clone())),
                ("app/api".into(), None),
                ("app/web".into(), None),
                ("rel-wt".into(), Some(api)),
                ("sub".into(), None),
            ]
        );
    }
}

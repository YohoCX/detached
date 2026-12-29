use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::git::files::folder_name;
use crate::git::worktree::{Linked, linked, root};
use crate::state::AppState;

const DEPTH: u32 = 3;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RepoInfo {
    /// Absolute path; also the repo's id in every command.
    pub path: String,
    pub name: String,
    /// The added folder it was found under.
    pub folder: String,
    /// For a linked worktree, the main repo's path.
    pub worktree_of: Option<String>,
    /// Marked read-only as a knowledge base repo in its workspace.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    /// A linked worktree that is locked, or that a mission of another workspace has.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
}

impl RepoInfo {
    /// Itself, unless its workspace only reads it.
    pub fn writable(self) -> Result<Self, String> {
        match self.read_only {
            true => Err(format!(
                "{} is a read-only knowledge base repository.",
                self.name
            )),
            false => Ok(self),
        }
    }

    /// The checkout at `path`, named by its folder.
    pub fn at(path: &str) -> Self {
        Self {
            path: path.into(),
            name: folder_name(path).into(),
            folder: String::new(),
            worktree_of: None,
            read_only: false,
            held: false,
        }
    }
}

/// Repos in and up to 3 levels below each folder, sorted by path; the first folder wins a duplicate.
pub fn discover(folders: &[String], excluded: &[String]) -> Vec<RepoInfo> {
    let mut repos = BTreeMap::new();
    for f in folders {
        let f = crate::any_path::trimmed(f);
        walk(Path::new(f), 0, f, excluded, &mut repos);
    }
    repos.into_values().collect()
}

/// Adds the linked worktrees of the mains in `repos` that the folder scan missed, points each at
/// its main and names it by its path below its main's root or, in a folder named alike, its branch.
pub fn add_linked(state: &AppState, repos: &mut Vec<RepoInfo>, excluded: &[String]) {
    let _ = add_linked_trees(state, repos, excluded);
}

/// Like `add_linked`, also returning the linked worktrees found per canonical main repository.
pub fn add_linked_trees(
    state: &AppState,
    repos: &mut Vec<RepoInfo>,
    excluded: &[String],
) -> HashMap<PathBuf, Vec<Linked>> {
    let mut found = HashMap::new();
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.into());
    let env = state.env();
    let mut mains = vec![];
    for r in repos.iter().filter(|r| r.worktree_of.is_none()) {
        let p = Path::new(&r.path);
        if let Some(git) = super::resolve_git_dir(&env, p) {
            if git.join("worktrees").is_dir() {
                mains.push(r.clone());
            } else {
                found.insert(crate::os::real(p), vec![]);
            }
        }
    }
    if mains.is_empty() {
        return found;
    }
    let known: Vec<_> = repos.iter().map(|r| canon(Path::new(&r.path))).collect();
    for main in mains {
        let Ok(trees) = linked(&env, Path::new(&main.path)) else {
            continue;
        };
        let root = canon(&root(
            &state.data_dir,
            Path::new(&main.path),
            Path::new(&main.folder),
        ));
        for tree in trees.iter().filter(|t| t.prunable.is_none()) {
            let real = canon(&tree.path);
            let below = real.strip_prefix(&root).ok();
            let name = below.map(|p| super::files::slashed(&p.to_string_lossy()));
            match known.iter().position(|k| *k == real) {
                Some(i) => {
                    repos[i].worktree_of = Some(main.path.clone());
                    repos[i].name = name.unwrap_or(repos[i].name.clone());
                    repos[i].held = tree.locked.is_some();
                }
                None => {
                    let path = tree.path.display().to_string();
                    if !excluded.contains(&path) {
                        let at = RepoInfo::at(&path);
                        let alike = at.name == folder_name(&main.path);
                        let own = tree.branch.clone().filter(|_| alike);
                        repos.push(RepoInfo {
                            name: name.or(own).unwrap_or(at.name),
                            folder: main.folder.clone(),
                            worktree_of: Some(main.path.clone()),
                            held: tree.locked.is_some(),
                            ..at
                        });
                    }
                }
            }
        }
        found.insert(crate::os::real(Path::new(&main.path)), trees);
    }
    found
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
        let worktree_of = worktree_of(dir, &dot_git);
        let real = |path: &str| crate::os::real(Path::new(path));
        if let Some(main) = worktree_of.as_deref().map(real)
            && excluded.iter().any(|path| real(path) == main)
        {
            return;
        }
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
            worktree_of,
            read_only: false,
            held: false,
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

/// Puts folders before the names that several main checkouts share, until they differ.
pub fn tell_apart(repos: &mut [RepoInfo]) {
    let mut alike = true;
    while alike {
        let mut said = HashMap::new();
        for r in repos.iter().filter(|r| r.worktree_of.is_none()) {
            *said.entry(r.name.to_lowercase()).or_insert(0) += 1;
        }
        alike = false;
        for r in repos.iter_mut().filter(|r| r.worktree_of.is_none()) {
            // The path may be of a machine with another system.
            let folders = r.path.rsplit(['/', '\\']);
            let folder = (folders.filter(|s| !s.is_empty())).nth(r.name.split('/').count());
            if said[&r.name.to_lowercase()] > 1
                && let Some(folder) = folder
            {
                r.name = format!("{folder}/{}", r.name);
                alike = true;
            }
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
    Some(crate::os::lexical(main).to_string_lossy().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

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

    #[test]
    fn worktrees_leave_the_list_with_their_repository() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("api/.git/worktrees/wt")).unwrap();
        for (tree, main) in [("near", root.join("api")), ("far", "/elsewhere/web".into())] {
            fs::create_dir_all(root.join(tree)).unwrap();
            let git = format!("gitdir: {}/.git/worktrees/wt\n", main.display());
            fs::write(root.join(tree).join(".git"), git).unwrap();
        }
        let folder = [root.to_string_lossy().into_owned()];
        let found = |excluded: &[String]| {
            let found = discover(&folder, excluded).into_iter();
            found.map(|r| r.name).collect::<Vec<_>>()
        };
        assert_eq!(found(&[]), ["api", "far", "near"]);
        let api = root.join("api").to_string_lossy().into_owned();
        assert_eq!(found(&[api]), ["far"]);
    }

    #[test]
    fn worktrees_of_a_repository_whose_git_is_a_file_are_listed() {
        let sb = crate::git::testutil::Sandbox::new();
        let [main, tree] = ["work/api", "trees/side"].map(|p| sb.path(p));
        fs::create_dir_all(&main).unwrap();
        fs::create_dir_all(sb.path("kept")).unwrap();
        let git = sb.path("kept/api.git").display().to_string();
        sb.git(&main, &["init", "-q", "--separate-git-dir", &git]);
        sb.commit(&main, "a.txt", "a", "a");
        let at = tree.display().to_string();
        sb.git(&main, &["worktree", "add", "-qb", "side", &at]);
        let work = sb.path("work").display().to_string();
        let (_, repos) = sb.state.add_folder_in(None, work, false).unwrap();
        let listed: Vec<_> = (repos.iter())
            .map(|r| (crate::os::real(Path::new(&r.path)), r.worktree_of.clone()))
            .collect();
        let real = crate::os::real(&tree);
        let of = Some(main.display().to_string());
        assert_eq!(listed, [(crate::os::real(&main), None), (real, of)]);
    }

    #[test]
    fn main_checkouts_of_one_name_get_folders_until_they_differ() {
        let repo = |path: &str, name: &str, worktree_of: Option<&str>| RepoInfo {
            path: path.into(),
            name: name.into(),
            folder: String::new(),
            worktree_of: worktree_of.map(Into::into),
            read_only: false,
            held: false,
        };
        let mut repos = [
            repo("/a/shop/v1/api", "api", None),
            repo("/b/shop/v1/api", "api", None),
            repo("/c/billing/Api", "Api", None),
            repo("/c/web", "web", None),
            repo("/trees/api", "api", Some("/c/billing/Api")),
            repo(r"C:\work\shop\web", "web", None),
        ];
        tell_apart(&mut repos);
        let names = repos.map(|r| r.name);
        let want = [
            "a/shop/v1/api",
            "b/shop/v1/api",
            "billing/Api",
            "c/web",
            "api",
            "shop/web",
        ];
        assert_eq!(names, want);
    }

    #[test]
    fn linked_worktrees_under_nested_branches_keep_forward_slashes() {
        let sb = crate::git::testutil::Sandbox::new();
        let folder = sb.path("repos");
        let repo = folder.join("api");
        fs::create_dir_all(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        sb.commit(&repo, "a.txt", "a\n", "init");
        let tree = crate::git::worktree::place(&sb.state.data_dir, &repo, &folder, "feat/login");
        fs::create_dir_all(tree.parent().unwrap()).unwrap();
        sb.git(
            &repo,
            &[
                "worktree",
                "add",
                "-qb",
                "feat/login",
                tree.to_str().unwrap(),
            ],
        );
        let folder_s = folder.to_str().unwrap().to_string();
        let mut repos = discover(&[folder_s], &[]);
        add_linked(&sb.state, &mut repos, &[]);
        let wt = repos.iter().find(|r| r.worktree_of.is_some()).unwrap();
        assert_eq!(wt.name, "feat/login");
    }

    #[test]
    fn find_repos_reports_unreadable_chosen_folder_while_list_repos_continues() {
        let sb = crate::git::testutil::Sandbox::new();
        let missing = sb.path("missing");
        assert!(
            crate::api::find_repos(missing.to_str().unwrap())
                .unwrap_err()
                .to_string()
                .contains("There is no folder")
        );
        let file = sb.path("not-a-dir");
        fs::write(&file, "x").unwrap();
        assert!(
            crate::api::find_repos(file.to_str().unwrap())
                .unwrap_err()
                .to_string()
                .contains("There is no folder")
        );

        let outer = sb.path("outer");
        fs::create_dir_all(outer.join("ok/.git")).unwrap();
        let found = crate::api::find_repos(outer.to_str().unwrap()).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "ok");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            struct Restore(PathBuf);
            impl Drop for Restore {
                fn drop(&mut self) {
                    let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
                }
            }

            let locked = sb.path("locked");
            fs::create_dir_all(locked.join("hidden/.git")).unwrap();
            let _restore_locked = Restore(locked.clone());
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();

            // Skip permission assertions when running as a user that bypasses mode 000 (e.g. root).
            if fs::read_dir(&locked).is_err() {
                let err = crate::api::find_repos(locked.to_str().unwrap())
                    .unwrap_err()
                    .to_string();
                assert!(!err.contains("There is no folder"), "{err}");

                let secret = outer.join("secret");
                fs::create_dir_all(secret.join("nested/.git")).unwrap();
                let _restore_secret = Restore(secret.clone());
                fs::set_permissions(&secret, fs::Permissions::from_mode(0o000)).unwrap();
                let found = crate::api::find_repos(outer.to_str().unwrap()).unwrap();
                assert_eq!(found.len(), 1);
                assert_eq!(found[0].name, "ok");

                let ws = crate::api::save_workspace(&sb.state, "Mixed".into(), None).unwrap();
                crate::api::add_folder(&sb.state, Some(ws.clone()), locked.display().to_string())
                    .unwrap();
                crate::api::add_folder(&sb.state, Some(ws.clone()), outer.display().to_string())
                    .unwrap();
                let listed = crate::api::list_repos(&sb.state, &ws);
                assert_eq!(listed.len(), 1);
                assert_eq!(listed[0].name, "ok");
            }
        }
    }
}

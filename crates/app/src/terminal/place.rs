//! Where a terminal opens when nobody said where.

use detached_core::sessions::MAIN;
use detached_core::types::RepoInfo;
use gpui_kit::App;
use kernel::workspace::Workspace;

/// The mission's checkouts; on Home the main ones, without the worktrees of missions.
pub(crate) fn checkouts(cx: &App) -> Vec<RepoInfo> {
    let w = Workspace::get(cx);
    let home = w.session_id() == MAIN;
    w.session_checkouts()
        .filter(|r| !home || r.worktree_of.is_none())
        .cloned()
        .collect()
}

/// The folder of `repos` together, or the first of them where they share none.
pub(crate) fn folder_of(repos: &[RepoInfo]) -> Option<String> {
    common_folder(repos).or_else(|| Some(repos.first()?.path.clone()))
}

/// The nearest folder that holds all of `repos`; one alone is its own.
pub(crate) fn common_folder(repos: &[RepoInfo]) -> Option<String> {
    let mut paths = repos.iter().map(|r| r.path.as_str());
    let first = paths.next()?;
    let held = paths.try_fold(first, |mut held, path| {
        while !holds(held, path) {
            held = &held[..held.rfind(['/', '\\'])?];
        }
        Some(held)
    })?;
    // A bare root or drive is no place to work in.
    held.contains(['/', '\\']).then(|| held.to_owned())
}

fn holds(folder: &str, path: &str) -> bool {
    let rest = path.strip_prefix(folder);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '\\']))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repos(paths: &[&str]) -> Vec<RepoInfo> {
        let repo = |path: &&str| RepoInfo {
            path: (*path).into(),
            name: String::new(),
            folder: String::new(),
            worktree_of: None,
            read_only: false,
            held: false,
        };
        paths.iter().map(repo).collect()
    }

    #[test]
    fn the_folder_is_the_nearest_that_holds_all() {
        for (paths, held) in [
            (&["/w/api"][..], "/w/api"),
            (&["/w/api", "/w/web"], "/w"),
            (&["/w/api", "/w/api-docs"], "/w"),
            (&["/w/api", "/w/tools/cli", "/w/tools/fmt"], "/w"),
            (&["/w", "/w/tools/cli"], "/w"),
            (&[r"C:\w\api", r"C:\w\web"], r"C:\w"),
        ] {
            assert_eq!(folder_of(&repos(paths)).as_deref(), Some(held), "{paths:?}");
        }
        for apart in [
            ["/w/api", "/else/notes"],
            [r"C:\w\api", r"D:\web"],
            [r"C:\api", r"C:\web"],
        ] {
            let repos = repos(&apart);
            assert_eq!(common_folder(&repos), None);
            assert_eq!(folder_of(&repos).as_deref(), Some(apart[0]));
        }
        assert_eq!(folder_of(&[]), None);
    }
}

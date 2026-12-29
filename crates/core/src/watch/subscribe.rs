use std::path::Path;

use notify::RecursiveMode;

use super::{State, Watches};

/// Directories to watch. Off Linux, skips non-recursive watches covered by a recursive ancestor
/// so Windows holds no extra directory handle inside a watched folder.
pub(super) fn want(state: &State) -> Watches {
    want_for(state, cfg!(target_os = "linux"))
}

fn want_for(state: &State, per_dir: bool) -> Watches {
    let mut want = state.git.clone();
    for (path, &mode) in &state.work {
        if mode == RecursiveMode::Recursive {
            want.insert(path.clone(), mode);
        } else {
            want.entry(path.clone()).or_insert(mode);
        }
    }
    for (_, dir) in &state.dirs {
        if dir.is_dir() {
            want.insert(dir.clone(), RecursiveMode::Recursive);
        }
    }
    let mut add_parent = |path: &Path| {
        let Some(parent) = path.ancestors().skip(1).find(|p| p.is_dir()) else {
            return;
        };
        let covered = !per_dir
            && want
                .iter()
                .any(|(root, mode)| *mode == RecursiveMode::Recursive && parent.starts_with(root));
        if !covered {
            want.entry(parent.to_path_buf())
                .or_insert(RecursiveMode::NonRecursive);
        }
    };
    for (_, path) in &state.files {
        add_parent(path);
    }
    for (_, dir) in &state.dirs {
        if !dir.is_dir() {
            add_parent(dir);
        }
    }
    want
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::PathBuf;

    use notify::RecursiveMode;

    use super::*;
    use crate::git::discovery::discover;
    use crate::git::testutil::Sandbox;
    use crate::store::{Kind, RepoStore, Scope};
    use crate::watch::{State, Watcher};

    #[test]
    fn recursive_ancestor_covers_file_watch_off_linux() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        let skill = ws.join("repo/.detached/skills/check");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&skill).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let inside_file = skill.join("SKILL.md");
        let outside_file = outside.join("notes.md");

        let mut state = State::default();
        state.git.insert(ws.clone(), RecursiveMode::Recursive);
        state
            .files
            .push((inside_file.display().to_string(), inside_file));
        state
            .files
            .push((outside_file.display().to_string(), outside_file));

        let recursive = want_for(&state, false);
        assert_eq!(recursive.get(&ws), Some(&RecursiveMode::Recursive));
        assert!(!recursive.contains_key(&skill));
        assert_eq!(recursive.get(&outside), Some(&RecursiveMode::NonRecursive));

        let per_dir = want_for(&state, true);
        assert_eq!(per_dir.get(&skill), Some(&RecursiveMode::NonRecursive));
        assert_eq!(per_dir.get(&outside), Some(&RecursiveMode::NonRecursive));
    }

    #[test]
    fn moving_a_skill_whose_file_is_watched_succeeds_under_a_live_watcher() {
        let sb = Sandbox::new();
        let ws = sb.path("ws");
        let repo = ws.join("repo");
        fs::create_dir_all(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        let store = RepoStore::open(&sb.state, &repo).unwrap();
        let files = [
            (PathBuf::from("SKILL.md"), b"skill".to_vec()),
            (PathBuf::from("scripts/run.sh"), b"echo ok".to_vec()),
        ]
        .into();
        store
            .set_default(&sb.state, Kind::Skills, Scope::Shared)
            .unwrap();
        store
            .write(&sb.state, Kind::Skills, "check", &files)
            .unwrap();
        let shared = store
            .list(&sb.state, Kind::Skills)
            .unwrap()
            .remove(0)
            .unwrap();
        store.accept(&sb.state, &shared).unwrap();

        let repos = discover(&[ws.display().to_string()], &[]);
        let repo_str = crate::os::canonical(&repo).unwrap().display().to_string();
        let watched_file: BTreeSet<String> =
            [shared.path.join("SKILL.md").display().to_string()].into();

        let watcher = Watcher::new(|_| {}).unwrap();
        watcher.set_with_files(&repos, std::slice::from_ref(&repo_str), &watched_file);
        if !cfg!(target_os = "linux") {
            let watched = &watcher.0.state.lock().unwrap().watched;
            assert!(!watched.contains_key(&shared.path));
        }

        store.move_item(&sb.state, &shared).unwrap();
        assert!(!shared.path.exists());
        let local = store
            .list(&sb.state, Kind::Skills)
            .unwrap()
            .remove(0)
            .unwrap();
        assert_eq!(local.scope, Scope::Local);

        let local_watch: BTreeSet<String> =
            [local.path.join("SKILL.md").display().to_string()].into();
        watcher.set_with_files(&repos, std::slice::from_ref(&repo_str), &local_watch);
        if !cfg!(target_os = "linux") {
            let watched = &watcher.0.state.lock().unwrap().watched;
            assert!(!watched.contains_key(&local.path));
        }

        store.move_item(&sb.state, &local).unwrap();
        assert!(!local.path.exists());
        let back = store
            .list(&sb.state, Kind::Skills)
            .unwrap()
            .remove(0)
            .unwrap();
        assert_eq!(back.scope, Scope::Shared);
    }
}

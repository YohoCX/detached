use std::fs;

use super::*;
use crate::git::testutil::Sandbox;
use crate::sessions::{adopt, archive};

fn file_with_edits(edits: &[(usize, &str)]) -> String {
    let mut lines: Vec<String> = (1..=20).map(|n| format!("line {n}")).collect();
    for &(line, value) in edits {
        lines[line - 1] = value.into();
    }
    format!("{}\n", lines.join("\n"))
}

#[test]
fn sandbox_three_branches_clean_same_file_and_real_conflict() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    sb.commit(&repo, "shared.txt", &file_with_edits(&[]), "base");
    sb.git(&repo, &["push", "-q", "origin", "main"]);
    let repos = [repo.display().to_string()];
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    sb.state
        .add_folder(Some(ws.clone()), repos[0].clone())
        .unwrap();

    let make = |branch: &str| {
        let path = sb.path(branch);
        sb.git(
            &repo,
            &["worktree", "add", "-qb", branch, path.to_str().unwrap()],
        );
        path
    };
    let alpha_dir = make("alpha");
    let clean_dir = make("clean");
    let same_dir = make("same-file");
    let conflict_dir = make("conflict");

    sb.commit(
        &alpha_dir,
        "shared.txt",
        &file_with_edits(&[(2, "line 2 alpha")]),
        "alpha",
    );
    sb.commit(&clean_dir, "other.txt", "clean\n", "clean");
    sb.commit(
        &same_dir,
        "shared.txt",
        &file_with_edits(&[(19, "line 19 same")]),
        "same",
    );
    sb.commit(
        &conflict_dir,
        "shared.txt",
        &file_with_edits(&[(2, "line 2 conflict")]),
        "conflict",
    );

    let adopt_dir = |name: &str, path: &Path| {
        adopt(&sb.state, &ws, name, &[path.display().to_string()]).unwrap()
    };
    let alpha = adopt_dir("Alpha", &alpha_dir);
    let clean = adopt_dir("Clean", &clean_dir);
    let same = adopt_dir("SameFile", &same_dir);
    let conflict = adopt_dir("Conflict", &conflict_dir);

    // Clean and same-file branches merge cleanly against every peer.
    assert!(overlaps(&sb.state, &clean.id, &repos).unwrap().is_empty());
    assert!(overlaps(&sb.state, &same.id, &repos).unwrap().is_empty());

    // Alpha reports only the real hunk conflict with Conflict, not Clean or SameFile.
    assert_eq!(
        overlaps(&sb.state, &alpha.id, &repos).unwrap(),
        [Overlap {
            repo: alpha.members[0].repo.clone(),
            session: "Conflict".into(),
            session_id: Some(conflict.id.clone()),
            workspace: Some(ws.clone()),
            paths: vec!["shared.txt".into()],
            conflicts: vec![Conflict {
                path: "shared.txt".into(),
                lines: vec![2],
            }],
            merge_order: vec![
                "Clean".into(),
                "SameFile".into(),
                "Alpha".into(),
                "Conflict".into(),
            ],
        }]
    );
    assert_eq!(
        overlaps(&sb.state, &conflict.id, &repos).unwrap(),
        [Overlap {
            repo: conflict.members[0].repo.clone(),
            session: "Alpha".into(),
            session_id: Some(alpha.id.clone()),
            workspace: Some(ws.clone()),
            paths: vec!["shared.txt".into()],
            conflicts: vec![Conflict {
                path: "shared.txt".into(),
                lines: vec![2],
            }],
            merge_order: vec![
                "Clean".into(),
                "SameFile".into(),
                "Alpha".into(),
                "Conflict".into(),
            ],
        }]
    );
}

#[test]
fn merge_order_places_non_conflicting_leaves_before_a_conflict_hub() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    sb.commit(&repo, "shared.txt", &file_with_edits(&[]), "base");
    sb.git(&repo, &["push", "-q", "origin", "main"]);
    let repos = [repo.display().to_string()];
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    sb.state
        .add_folder(Some(ws.clone()), repos[0].clone())
        .unwrap();

    let make = |branch: &str| {
        let path = sb.path(branch);
        sb.git(
            &repo,
            &["worktree", "add", "-qb", branch, path.to_str().unwrap()],
        );
        path
    };
    let hub_dir = make("hub");
    let leaf_a_dir = make("leaf-a");
    let leaf_b_dir = make("leaf-b");

    sb.commit(
        &hub_dir,
        "shared.txt",
        &file_with_edits(&[(2, "line 2 hub"), (19, "line 19 hub")]),
        "hub",
    );
    sb.commit(
        &leaf_a_dir,
        "shared.txt",
        &file_with_edits(&[(2, "line 2 leaf a")]),
        "leaf a",
    );
    sb.commit(
        &leaf_b_dir,
        "shared.txt",
        &file_with_edits(&[(19, "line 19 leaf b")]),
        "leaf b",
    );

    let adopt_dir = |name: &str, path: &Path| {
        adopt(&sb.state, &ws, name, &[path.display().to_string()]).unwrap()
    };
    let hub = adopt_dir("Hub", &hub_dir);
    let _leaf_a = adopt_dir("LeafA", &leaf_a_dir);
    let _leaf_b = adopt_dir("LeafB", &leaf_b_dir);

    let rows = overlaps(&sb.state, &hub.id, &repos).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].session, "LeafA");
    assert_eq!(
        rows[0].conflicts,
        [Conflict {
            path: "shared.txt".into(),
            lines: vec![2],
        }]
    );
    assert_eq!(rows[1].session, "LeafB");
    assert_eq!(
        rows[1].conflicts,
        [Conflict {
            path: "shared.txt".into(),
            lines: vec![19],
        }]
    );
    assert_eq!(rows[0].merge_order, ["LeafA", "LeafB", "Hub"]);
    assert_eq!(rows[1].merge_order, ["LeafA", "LeafB", "Hub"]);
}

#[test]
fn conflicts_include_commits_uncommitted_edits_and_renames_and_drop_on_archive() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    let repos = [repo.display().to_string()];
    let checkout = |workspace: &str, branch: &str| {
        let ws = sb.state.save_workspace(workspace.into(), None).unwrap();
        sb.state
            .add_folder(Some(ws.clone()), repos[0].clone())
            .unwrap();
        let path = sb.path(branch);
        let dest = path.to_str().unwrap();
        sb.git(&repo, &["worktree", "add", "-qb", branch, dest]);
        (ws, path)
    };
    let (ws, left) = checkout("Office", "left");
    let (other_ws, right) = checkout("Home", "right");
    sb.git(&left, &["mv", "f", "new name"]);
    sb.git(&left, &["commit", "-qm", "rename"]);
    sb.commit(&left, "both.txt", "left\n", "left");
    sb.commit(&right, "both.txt", "right\n", "right");
    fs::write(right.join("f"), "staged").unwrap();
    sb.git(&right, &["add", "f"]);
    fs::write(right.join("new name"), "untracked").unwrap();
    for path in [&left, &right] {
        fs::write(path.join("scratch.txt"), "untracked").unwrap();
    }
    let upstream = sb.commit(&repo, "upstream.txt", "upstream\n", "upstream");
    sb.git(
        &repo,
        &["update-ref", "refs/remotes/origin/main", &upstream],
    );

    let adopt = |ws: &str, name: &str, path: &Path| {
        adopt(&sb.state, ws, name, &[path.display().to_string()]).unwrap()
    };
    let left = adopt(&ws, "Left", &left);
    let right = adopt(&other_ws, "Right", &right);
    let left_head = sb.git(Path::new(&left.members[0].path), &["rev-parse", "HEAD"]);
    sb.git(
        &repo,
        &["update-ref", "refs/remotes/origin/main", &left_head],
    );

    let rows = overlaps(&sb.state, &left.id, &repos).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].repo, left.members[0].repo);
    assert_eq!(rows[0].session, "Right");
    assert!(rows[0].conflicts.contains(&Conflict {
        path: "both.txt".into(),
        lines: vec![1],
    }));
    assert!(rows[0].conflicts.iter().any(|c| c.path == "new name"));
    assert!(!rows[0].paths.iter().any(|p| p == "scratch.txt"));
    assert_eq!(rows[0].merge_order, ["Left", "Right"]);

    archive(&sb.state, &other_ws, &right.id).unwrap();
    assert!(overlaps(&sb.state, &left.id, &repos).unwrap().is_empty());
}

#[test]
fn a_file_in_the_place_of_the_others_folder_overlaps() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    let repos = [repo.display().to_string()];
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    (sb.state.add_folder(Some(ws.clone()), repos[0].clone())).unwrap();
    let make = |branch: &str, file: &str| {
        let path = sb.path(branch);
        let dest = path.to_str().unwrap();
        sb.git(&repo, &["worktree", "add", "-qb", branch, dest]);
        fs::create_dir_all(path.join(file).parent().unwrap()).unwrap();
        sb.commit(&path, file, branch, "work");
        adopt(&sb.state, &ws, branch, &[dest.to_owned()]).unwrap()
    };
    let file = make("file", "notes");
    let folder = make("folder", "notes/today.txt");
    for session in [&file, &folder] {
        let rows = overlaps(&sb.state, &session.id, &repos).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].paths, ["notes"]);
    }
}

#[test]
fn matching_paths_in_separate_repositories_do_not_overlap() {
    let sb = Sandbox::new();
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    let make = |name: &str| {
        let repo = sb.clone_pair(name);
        sb.state
            .add_folder(Some(ws.clone()), repo.display().to_string())
            .unwrap();
        let path = sb.path(&format!("{name}-topic"));
        let dest = path.to_str().unwrap();
        sb.git(&repo, &["worktree", "add", "-qb", "topic", dest]);
        fs::write(path.join("f"), name).unwrap();
        adopt(&sb.state, &ws, name, &[path.display().to_string()]).unwrap()
    };
    let left = make("api");
    let right = make("web");
    let repos = [left.members[0].repo.clone(), right.members[0].repo.clone()];
    assert!(overlaps(&sb.state, &left.id, &repos).unwrap().is_empty());
}

#[test]
fn overlaps_skips_merge_tree_for_non_conflicting_peers() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    sb.commit(&repo, "shared.txt", &file_with_edits(&[]), "base");
    sb.git(&repo, &["push", "-q", "origin", "main"]);
    let repos = [repo.display().to_string()];
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    sb.state
        .add_folder(Some(ws.clone()), repos[0].clone())
        .unwrap();

    let make = |name: &str, file: &str, content: &str| {
        let path = sb.path(name);
        sb.git(
            &repo,
            &["worktree", "add", "-qb", name, path.to_str().unwrap()],
        );
        sb.commit(&path, file, content, name);
        adopt(&sb.state, &ws, name, &[path.display().to_string()]).unwrap()
    };
    let current = make("Current", "shared.txt", &file_with_edits(&[(2, "cur")]));
    make("Clash1", "shared.txt", &file_with_edits(&[(2, "c1")]));
    make("Clash2", "shared.txt", &file_with_edits(&[(2, "c2")]));
    for i in 0..7 {
        let name = format!("Peer{i}");
        make(&name, &format!("peer-{i}.txt"), &format!("{name}\n"));
    }

    let trace = sb.path("git.trace");
    sb.state
        .env
        .write()
        .unwrap()
        .vars
        .push(("GIT_TRACE".into(), trace.display().to_string()));
    let rows = overlaps(&sb.state, &current.id, &repos).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].merge_order.len(), 10);
    assert_eq!(
        rows[0].merge_order[..7],
        [
            "Peer0", "Peer1", "Peer2", "Peer3", "Peer4", "Peer5", "Peer6"
        ]
    );
    let ran = fs::read_to_string(&trace).unwrap_or_default();
    let merges = ran
        .lines()
        .filter(|l| l.contains("built-in: git merge-tree"))
        .count();
    assert!(merges <= 3, "{merges} merge-tree runs:\n{ran}");
}

#[test]
fn overlaps_runs_no_git_when_no_peer_shares_the_repo() {
    let sb = Sandbox::new();
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    let make = |repo: &Path, name: &str| {
        let path = sb.path(name);
        sb.git(
            repo,
            &["worktree", "add", "-qb", name, path.to_str().unwrap()],
        );
        adopt(&sb.state, &ws, name, &[path.display().to_string()]).unwrap()
    };
    let api = sb.clone_pair("api");
    let web = sb.clone_pair("web");
    let repos = [api.display().to_string(), web.display().to_string()];
    for repo in &repos {
        sb.state.add_folder(Some(ws.clone()), repo.clone()).unwrap();
    }
    let solo = make(&api, "solo");
    let _other = make(&web, "other");
    let old = make(&api, "old");
    archive(&sb.state, &ws, &old.id).unwrap();

    let trace = sb.path("git.trace");
    sb.state
        .env
        .write()
        .unwrap()
        .vars
        .push(("GIT_TRACE".into(), trace.display().to_string()));
    assert!(overlaps(&sb.state, &solo.id, &repos).unwrap().is_empty());
    let ran = fs::read_to_string(&trace).unwrap_or_default();
    assert!(
        !ran.contains("built-in: "),
        "overlaps ran git without a peer:\n{ran}"
    );
}

#[test]
fn a_mission_on_a_newer_main_is_not_told_of_what_main_changed() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    for file in ["a.txt", "b.txt"] {
        sb.commit(&repo, file, &file_with_edits(&[]), file);
    }
    let repos = [repo.display().to_string()];
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    sb.state
        .add_folder(Some(ws.clone()), repos[0].clone())
        .unwrap();
    let mission = |name: &str| {
        let dir = sb.path(name);
        let at = dir.to_str().unwrap();
        sb.git(&repo, &["worktree", "add", "-qb", name, at]);
        let set = adopt(&sb.state, &ws, name, &[at.into()]).unwrap();
        (dir, set.id)
    };
    let (old, _) = mission("old");
    for file in ["a.txt", "b.txt"] {
        sb.commit(&old, file, &file_with_edits(&[(2, "old")]), "old");
    }
    sb.commit(&repo, "a.txt", &file_with_edits(&[(2, "main")]), "main");
    sb.git(&repo, &["push", "-q", "origin", "main"]);

    let (new, id) = mission("new");
    let told = || overlaps(&sb.state, &id, &repos).unwrap();
    fs::write(new.join("c.txt"), "c").unwrap();
    assert!(told().is_empty());
    sb.git(&new, &["mv", "b.txt", "moved.txt"]);
    sb.commit(&new, "moved.txt", &file_with_edits(&[(2, "new")]), "new");
    let told = told();
    assert_eq!(told.len(), 1);
    let paths = &told[0].paths;
    assert!(!paths.contains(&"a.txt".into()), "{paths:?}");
    assert!(!paths.is_empty());
}

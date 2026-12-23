use detached_core::sessions::Workset;
use detached_core::types::FileChange;

use super::*;

fn repo(path: &str, folder: &str) -> RepoInfo {
    RepoInfo {
        path: path.into(),
        name: folder_name(path).into(),
        folder: folder.into(),
        worktree_of: None,
        read_only: false,
    }
}

fn status() -> RepoStatus {
    RepoStatus {
        branch: Some("main".into()),
        head: Some("0123456789".into()),
        upstream: Some("origin/main".into()),
        upstream_gone: false,
        ahead: 0,
        behind: 0,
        changes: vec![],
        last_commit: None,
        in_progress: None,
    }
}

#[test]
fn state_words_and_tones_follow_the_rules() {
    let desc = |s: RepoStatus, wt: bool, name: &str, merged: bool| {
        describe_status(Some(Ok(&s)), None, None, wt, name, merged, false)
    };

    let clean = desc(status(), false, "cli", false);
    assert_eq!(clean.branch.unwrap().text, "main");
    assert_eq!(clean.state, None);
    assert!(!clean.needs_hand);

    let behind = desc(
        RepoStatus {
            behind: 35,
            ..status()
        },
        false,
        "api",
        false,
    );
    assert_eq!(behind.state.as_ref().unwrap().text, "35 to pull");
    assert_eq!(behind.state.unwrap().tone, Tone::Dim);
    assert!(!behind.needs_hand);

    let ahead = desc(
        RepoStatus {
            ahead: 2,
            ..status()
        },
        false,
        "api",
        false,
    );
    assert_eq!(ahead.state.unwrap().text, "2 to push");

    let changed = desc(
        RepoStatus {
            changes: vec![FileChange {
                path: "a".into(),
                orig_path: None,
                index: 'M',
                worktree: '.',
                conflicted: false,
            }],
            ..status()
        },
        false,
        "web",
        false,
    );
    assert_eq!(changed.state.unwrap().text, "1 change");

    let conflict = desc(
        RepoStatus {
            changes: vec![FileChange {
                path: "a".into(),
                orig_path: None,
                index: 'U',
                worktree: 'U',
                conflicted: true,
            }],
            ..status()
        },
        false,
        "api",
        false,
    );
    assert_eq!(conflict.state.as_ref().unwrap().text, "conflicts");
    assert_eq!(conflict.state.unwrap().tone, Tone::Bad);
    assert!(conflict.needs_hand);

    let rebase = desc(
        RepoStatus {
            in_progress: Some(InProgress::Rebase),
            ..status()
        },
        true,
        "wt",
        false,
    );
    assert_eq!(rebase.state.as_ref().unwrap().text, "rebase stopped");
    assert!(rebase.needs_hand);

    let main_detached = desc(
        RepoStatus {
            branch: None,
            ..status()
        },
        false,
        "infra",
        false,
    );
    assert_eq!(main_detached.branch.as_ref().unwrap().text, "no branch");
    assert_eq!(main_detached.branch.unwrap().tone, Tone::Waits);
    assert!(main_detached.needs_hand);

    let wt_detached = desc(
        RepoStatus {
            branch: None,
            ..status()
        },
        true,
        "wt",
        false,
    );
    assert_eq!(wt_detached.branch.as_ref().unwrap().text, "no branch");
    assert_eq!(wt_detached.branch.unwrap().tone, Tone::Dim);
    assert!(!wt_detached.needs_hand);

    let wt_merged = desc(
        RepoStatus {
            branch: Some("try-forms".into()),
            ..status()
        },
        true,
        "try-forms",
        true,
    );
    assert_eq!(wt_merged.branch, None);
    assert_eq!(wt_merged.state.unwrap().text, "merged and clean");

    let fetch_err = describe_status(
        Some(Ok(&status())),
        None,
        Some("remote unreachable"),
        false,
        "api",
        false,
        false,
    );
    assert_eq!(fetch_err.state.as_ref().unwrap().text, "fetch failed");
    assert_eq!(fetch_err.state.unwrap().tone, Tone::Bad);
    assert!(fetch_err.needs_hand);
}

#[test]
fn merged_into_detects_main_and_upstream_without_counting_self() {
    let s = |v: &[&str]| v.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
    assert!(is_merged_into(
        &s(&["main", "try-forms"]),
        "try-forms",
        Some("main"),
        None
    ));
    assert!(!is_merged_into(
        &s(&["try-forms"]),
        "try-forms",
        Some("main"),
        None
    ));
    assert!(is_merged_into(
        &s(&["origin/release", "fix"]),
        "fix",
        Some("release"),
        Some("origin/release")
    ));
}

#[test]
fn detects_worktree_owners() {
    let set: Workset = serde_json::from_value(serde_json::json!({
        "id": "s1",
        "name": "Login by link",
        "created": 1,
        "members": [{
            "repo": "/ws/web",
            "path": "/wt/fix-login",
            "branch": "fix-login",
            "base_sha": "abc",
            "state": "ready",
        }],
    }))
    .unwrap();
    assert_eq!(
        worktree_owner("/wt/fix-login", Some("fix-login"), &[set], None, |a, b| a
            == b),
        Owner::Mission("Login by link".into())
    );
    assert_eq!(
        worktree_owner("/wt/fix", Some("detached-task/s/1"), &[], None, |a, b| a
            == b),
        Owner::Agent
    );
    assert_eq!(
        worktree_owner("/wt/fix", Some("detached-fix/r/f1"), &[], None, |a, b| a
            == b),
        Owner::Agent
    );
    assert_eq!(
        worktree_owner("/data/trees/trusted/r/pinned", None, &[], None, |a, b| a
            == b),
        Owner::Agent
    );
    assert_eq!(
        worktree_owner("/wt/try-forms", Some("try-forms"), &[], None, |a, b| a == b),
        Owner::Hand
    );
}

#[test]
fn groups_include_read_only_orphan_worktrees_and_match_worktrees_by_same_path() {
    let ws = settings::Workspace {
        id: "w1".into(),
        name: "Default".into(),
        folders: vec!["/ws".into(), "/kb".into()],
        active: true,
        ..Default::default()
    };
    let mut kb_docs = repo("/kb/docs", "/kb");
    kb_docs.read_only = true;
    let mut kb_specs = repo("/kb/specs", "/kb");
    kb_specs.read_only = true;
    let main = repo("/ws/app", "/ws");
    let alias_wt = RepoInfo {
        path: "/ws/app-wt".into(),
        name: "app-wt".into(),
        folder: "/ws".into(),
        worktree_of: Some("/private/ws/app".into()),
        read_only: false,
    };
    let orphan_wt = RepoInfo {
        path: "/ws/fix-login".into(),
        name: "fix-login".into(),
        folder: "/ws".into(),
        worktree_of: Some("/outside/acme/api".into()),
        read_only: false,
    };
    let all = [kb_docs, kb_specs, main, alias_wt, orphan_wt];
    fn norm(p: &str) -> &str {
        p.strip_prefix("/private").unwrap_or(p)
    }
    let grouped = groups(
        &all,
        Some(&ws),
        &[],
        None,
        |a, b| norm(a) == norm(b),
        |_| None,
    );

    let kb = grouped.iter().find(|g| g.name == "kb").expect("kb group");
    let kb_names: Vec<_> = kb
        .rows
        .iter()
        .map(|r| (r.name.as_str(), r.read_only))
        .collect();
    assert_eq!(kb_names, [("docs", true), ("specs", true)]);

    let other = grouped
        .iter()
        .find(|g| g.kind == Kind::Other)
        .expect("other group");
    let app_row = other.rows.iter().find(|r| r.name == "app").expect("app");
    assert!(!app_row.external);
    assert_eq!(
        app_row
            .worktrees
            .iter()
            .map(|w| w.name.as_str())
            .collect::<Vec<_>>(),
        ["app-wt"]
    );
    let api_row = other
        .rows
        .iter()
        .find(|r| r.name == "api")
        .expect("orphan repo");
    assert!(api_row.external);
    assert_eq!(
        api_row
            .worktrees
            .iter()
            .map(|w| w.name.as_str())
            .collect::<Vec<_>>(),
        ["fix-login"]
    );
}

#[test]
fn can_fast_forward_excludes_diverged_in_progress_detached_and_gone() {
    assert!(!can_fast_forward(&status()));
    assert!(can_fast_forward(&RepoStatus {
        behind: 2,
        ..status()
    }));
    assert!(!can_fast_forward(&RepoStatus {
        ahead: 1,
        behind: 2,
        ..status()
    }));
    assert!(!can_fast_forward(&RepoStatus {
        behind: 2,
        in_progress: Some(InProgress::Rebase),
        ..status()
    }));
    assert!(!can_fast_forward(&RepoStatus {
        behind: 2,
        in_progress: Some(InProgress::Merge),
        ..status()
    }));
    assert!(!can_fast_forward(&RepoStatus {
        behind: 2,
        branch: None,
        ..status()
    }));
    assert!(!can_fast_forward(&RepoStatus {
        behind: 2,
        upstream_gone: true,
        ..status()
    }));
}

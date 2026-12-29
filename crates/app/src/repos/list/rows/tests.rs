use detached_core::types::{FileChange, InProgress};

use super::*;

fn repo(path: &str, folder: &str) -> RepoInfo {
    RepoInfo {
        path: path.into(),
        name: folder_name(path).into(),
        folder: folder.into(),
        worktree_of: None,
        read_only: false,
        held: false,
    }
}

fn status() -> RepoStatus {
    RepoStatus {
        branch: Some("main".into()),
        head: Some("0123456789".into()),
        upstream: Some("origin/main".into()),
        upstream_gone: false,
        unpushed: false,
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
        describe_status(Some(Ok(&s)), None, wt, name, merged, false)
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
    assert_eq!(changed.state.unwrap().text, "1 file not committed");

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
    assert_eq!(
        conflict.state.as_ref().unwrap().text,
        "1 file has conflicts"
    );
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
    assert_eq!(
        rebase.state.as_ref().unwrap().text,
        "a rebase is not finished"
    );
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
            upstream: None,
            unpushed: true,
            ..status()
        },
        true,
        "try-forms",
        true,
    );
    assert_eq!(wt_merged.branch, None);
    assert_eq!(wt_merged.state.unwrap().text, "merged and clean");

    let not_pushed = desc(
        RepoStatus {
            branch: Some("feat".into()),
            upstream: None,
            unpushed: true,
            ..status()
        },
        false,
        "api",
        false,
    );
    assert_eq!(not_pushed.state.unwrap().text, "not pushed");

    let fetch_err = describe_status(
        Some(Ok(&status())),
        Some(&SyncError::AutoFetch("remote unreachable".into())),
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
    assert!(is_merged_into(
        &s(&["dev", "feat"]),
        "feat",
        Some("other"),
        None
    ));
    assert!(is_merged_into(
        &s(&["origin/dev", "feat"]),
        "feat",
        Some("other"),
        None
    ));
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
        held: false,
    };
    let orphan_wt = RepoInfo {
        path: "/ws/fix-login".into(),
        name: "fix-login".into(),
        folder: "/ws".into(),
        worktree_of: Some("/outside/acme/api".into()),
        read_only: false,
        held: false,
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

#[test]
fn error_label_matches_source_and_shows_on_busy_or_dirty_repos() {
    let pull_err = SyncError::Diverged("Diverged (↑1 ↓1), not updated".into());
    let fetch_err = SyncError::AutoFetch("remote unreachable".into());
    let dirty = RepoStatus {
        behind: 2,
        changes: vec![FileChange {
            path: "a".into(),
            orig_path: None,
            index: 'M',
            worktree: '.',
            conflicted: false,
        }],
        ..status()
    };
    let rebase = RepoStatus {
        in_progress: Some(InProgress::Rebase),
        ..status()
    };
    let conflict = RepoStatus {
        changes: vec![FileChange {
            path: "a".into(),
            orig_path: None,
            index: 'U',
            worktree: 'U',
            conflicted: true,
        }],
        ..status()
    };
    let clean = status();

    let cases = [
        (
            Some(Err("fatal: not a git repository")),
            Some(&fetch_err),
            error_summary("fatal: not a git repository"),
        ),
        (
            Some(Ok(&clean)),
            Some(&pull_err),
            error_summary(pull_err.text()),
        ),
        (
            Some(Ok(&dirty)),
            Some(&pull_err),
            error_summary(pull_err.text()),
        ),
        (
            Some(Ok(&rebase)),
            Some(&pull_err),
            error_summary(pull_err.text()),
        ),
        (Some(Ok(&rebase)), Some(&fetch_err), "fetch failed".into()),
        (
            Some(Ok(&conflict)),
            Some(&pull_err),
            "1 file has conflicts".into(),
        ),
    ];
    for (st, sync, expected) in cases {
        let badge = describe_status(st, sync, false, "api", false, false)
            .state
            .unwrap();
        assert_eq!(badge.text, expected);
        assert_eq!(badge.tone, Tone::Bad);
    }
}

#[test]
fn removed_group_skips_exclusions_outside_workspace_folders() {
    let ws = settings::Workspace {
        id: "w1".into(),
        name: "Default".into(),
        folders: vec!["/ws".into()],
        excluded_repos: vec!["/ws/kept".into(), "/gone/orphan".into()],
        active: true,
        ..Default::default()
    };
    let grouped = groups(&[], Some(&ws), &[], None, |a, b| a == b, |_| None);
    let removed = grouped
        .iter()
        .find(|g| g.kind == Kind::Removed)
        .expect("removed group");
    let paths: Vec<_> = removed.rows.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(paths, ["/ws/kept"]);
}

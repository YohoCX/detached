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
fn groups_by_last_common_folder_with_two_or_more_and_puts_rest_under_other_folders() {
    let repos = [
        repo("/ws/acme/api", "/ws"),
        repo("/ws/acme/web", "/ws"),
        repo("/ws/acme/infra", "/ws"),
        repo("/ws/tools/cli", "/ws"),
        repo("/ws/tools/fmt", "/ws"),
        repo("/else/notes", "/else/notes"),
    ];
    let grouped = group_repos(&repos);
    let summary: Vec<(&str, Vec<String>)> = grouped
        .iter()
        .map(|g| {
            (
                g.name.as_str(),
                g.repos
                    .iter()
                    .map(|r| format!("{}{}", r.parent, r.name))
                    .collect(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("acme", vec!["api".into(), "infra".into(), "web".into()]),
            ("tools", vec!["cli".into(), "fmt".into()]),
            ("Other folders", vec!["notes".into()]),
        ]
    );
}

#[test]
fn two_repos_of_the_same_name_in_two_groups_keep_short_names_and_in_one_group_show_parent() {
    let two_groups = [
        repo("/ws/acme/api", "/ws"),
        repo("/ws/acme/web", "/ws"),
        repo("/ws/beta/api", "/ws"),
        repo("/ws/beta/web", "/ws"),
    ];
    let grouped = group_repos(&two_groups);
    assert_eq!(grouped[0].name, "acme");
    assert_eq!(grouped[0].repos[0].parent, "");
    assert_eq!(grouped[0].repos[0].name, "api");
    assert_eq!(grouped[1].name, "beta");
    assert_eq!(grouped[1].repos[0].parent, "");
    assert_eq!(grouped[1].repos[0].name, "api");

    let one_group = [
        repo("/ws/acme/v1/api", "/ws"),
        repo("/ws/acme/v2/api", "/ws"),
        repo("/solo-a/tool", "/solo-a/tool"),
        repo("/solo-b/tool", "/solo-b/tool"),
    ];
    let grouped = group_repos(&one_group);
    assert_eq!(grouped[0].name, "acme");
    let names: Vec<_> = grouped[0]
        .repos
        .iter()
        .map(|r| format!("{}{}", r.parent, r.name))
        .collect();
    assert_eq!(names, ["v1/api", "v2/api"]);
    assert_eq!(grouped[1].name, "Other folders");
    let others: Vec<_> = grouped[1]
        .repos
        .iter()
        .map(|r| format!("{}{}", r.parent, r.name))
        .collect();
    assert_eq!(others, ["solo-a/tool", "solo-b/tool"]);
}

#[test]
fn solo_repos_in_same_folder_share_a_group() {
    let repos = [
        repo("/code/a", "/code/a"),
        repo("/code/b", "/code/b"),
        repo("/else/c", "/else/c"),
    ];
    let grouped = group_repos(&repos);
    assert_eq!(grouped[0].name, "code");
    assert!(grouped[0].repos.iter().all(|r| r.solo));
    assert_eq!(grouped[1].name, "Other folders");
    assert_eq!(grouped[1].repos[0].name, "c");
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

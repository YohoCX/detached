use std::fs;
use std::path::PathBuf;

use super::*;
use crate::git::testutil::Sandbox;
use crate::processes::{self, Definition};
use crate::sessions::{self, Job};
use crate::state::Cancel;

pub(super) fn fixture() -> (Sandbox, String, Workset, PathBuf, PathBuf) {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api").canonicalize().unwrap();
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    sb.state
        .add_folder(Some(ws.clone()), repo.display().to_string())
        .unwrap();
    let tree = sb.path("topic");
    sb.git(
        &repo,
        &["worktree", "add", "-qb", "topic", tree.to_str().unwrap()],
    );
    let set = sessions::adopt(&sb.state, &ws, "Topic", &[tree.display().to_string()]).unwrap();
    (sb, ws, set, repo, tree)
}

fn perform(sb: &Sandbox, ws: &str, id: &str, row: &Selection, action: Action) -> Outcome {
    let job = Job {
        ws,
        id,
        repo: &row.repo,
        cancel: &Cancel::default(),
        progress: &|_| {},
    };
    apply(&sb.state, job, row, &action)
}

fn rows(sb: &Sandbox, ws: &str, set: &Workset) -> Vec<Row> {
    review(&sb.state, ws, set)
}

#[test]
fn without_a_server_work_goes_to_the_local_default_branch() {
    let sb = Sandbox::new();
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    for (name, target) in [("api", "main"), ("web", "trunk")] {
        let repo = sb.clone_pair(name).canonicalize().unwrap();
        sb.git(&repo, &["remote", "remove", "origin"]);
        sb.git(&repo, &["branch", "-qM", target]);
        let folder = repo.display().to_string();
        sb.state.add_folder(Some(ws.clone()), folder).unwrap();
        let start = |branch: &str| {
            let tree = sb.path(&format!("{name}-{branch}"));
            sb.git(
                &repo,
                &["worktree", "add", "-qb", branch, tree.to_str().unwrap()],
            );
            let paths = [tree.display().to_string()];
            let set = sessions::adopt(&sb.state, &ws, branch, &paths).unwrap();
            sb.commit(&tree, branch, "one", "first");
            (set, tree)
        };
        let (set, tree) = start("topic");
        let (mut old, old_tree) = start("old");
        // A mission of 0.11.2 kept no base it could use.
        old.members[0].comparison_base = Some(ComparisonBase::Selected {
            reference: "origin/HEAD".into(),
            sha: Err("unknown revision".into()),
        });

        let row = rows(&sb, &ws, &set).pop().unwrap();
        assert_eq!(row.target.as_deref(), Ok(target));
        assert_eq!(row.commit.as_ref().unwrap().ahead, Ok(1));
        assert!(row.can_merge() && !row.merged, "{row:?}");
        let selected = row.selection().unwrap();
        let merged = perform(&sb, &ws, &set.id, &selected, Action::Merge);
        assert_eq!(merged, Outcome::Merged);
        let sha = sb.git(&tree, &["rev-parse", "HEAD"]);
        assert_eq!(sb.git(&repo, &["rev-parse", target]), sha);
        assert_eq!(rows(&sb, &ws, &set)[0].merge, Ok(Merge::AlreadyMerged));
        std::fs::write(tree.join("notes"), "later").unwrap();
        assert!(rows(&sb, &ws, &set)[0].merged);

        let row = rows(&sb, &ws, &old).pop().unwrap();
        assert_eq!(row.target.as_deref(), Ok(target));
        assert!(row.can_rebase(), "{row:?}");
        sb.git(&old_tree, &["rebase", "-q", target]);
        let head = sb.git(&old_tree, &["rev-parse", "HEAD"]);
        sb.git(&repo, &["merge", "-q", "--ff-only", &head]);
        assert_eq!(rows(&sb, &ws, &old)[0].merge, Ok(Merge::AlreadyMerged));
    }
}

#[test]
fn merges_only_the_reviewed_commit_and_refreshes_the_result() {
    let (sb, ws, set, repo, tree) = fixture();
    let base = sb.git(&repo, &["rev-parse", "HEAD"]);
    sb.commit(&tree, "first", "one", "first");
    let preview = rows(&sb, &ws, &set).pop().unwrap();
    assert_eq!(base_sha(&preview.base).unwrap(), base);
    assert_eq!(preview.target.as_deref(), Ok("main"));
    assert!(preview.can_merge());

    let second = sb.commit(&tree, "second", "two", "second");
    let old = preview.selection().unwrap();
    assert!(
        matches!(perform(&sb, &ws, &set.id, &old, Action::Merge), Outcome::Failed(e)
        if e.contains("reviewed checkout or base changed"))
    );
    assert_eq!(sb.git(&repo, &["rev-parse", "HEAD"]), base);

    sb.git(&repo, &["update-ref", "refs/remotes/origin/main", &second]);
    let preview = rows(&sb, &ws, &set).pop().unwrap();
    assert!(preview.merged, "its server has it");
    assert_eq!(preview.commit.as_ref().unwrap().ahead, Ok(2));
    assert!(matches!(
        perform(
            &sb,
            &ws,
            &set.id,
            &preview.selection().unwrap(),
            Action::Merge
        ),
        Outcome::Merged
    ));
    assert_eq!(sb.git(&repo, &["rev-parse", "HEAD"]), second);
    assert_eq!(sb.git(&sb.path("origin.git"), &["rev-parse", "main"]), base);
    assert_eq!(rows(&sb, &ws, &set)[0].merge, Ok(Merge::AlreadyMerged));
}

#[test]
fn work_in_the_local_target_goes_to_its_server() {
    let (sb, ws, set, _, tree) = fixture();
    let sha = sb.commit(&tree, "first", "one", "first");
    let selected = rows(&sb, &ws, &set)[0].selection().unwrap();
    let push = |row: &Selection| perform(&sb, &ws, &set.id, row, Action::Push);
    assert!(matches!(push(&selected), Outcome::Failed(_)));
    perform(&sb, &ws, &set.id, &selected, Action::Merge);
    let selected = rows(&sb, &ws, &set)[0].selection().unwrap();
    assert_eq!(push(&selected), Outcome::Pushed);
    assert_eq!(sb.git(&sb.path("origin.git"), &["rev-parse", "main"]), sha);
}

#[test]
fn ordinary_accept_refuses_dirty_and_diverged_targets() {
    let (sb, ws, set, repo, tree) = fixture();
    sb.commit(&tree, "topic", "topic", "topic");
    let preview = rows(&sb, &ws, &set).pop().unwrap().selection().unwrap();
    fs::write(repo.join("draft"), "keep").unwrap();
    assert!(matches!(
        perform(&sb, &ws, &set.id, &preview, Action::Merge),
        Outcome::Failed(_)
    ));
    assert_eq!(fs::read_to_string(repo.join("draft")).unwrap(), "keep");
    fs::remove_file(repo.join("draft")).unwrap();
    let diverged = sb.commit(&repo, "main", "main", "main advanced");
    let preview = rows(&sb, &ws, &set).pop().unwrap();
    assert!(!preview.can_merge() && preview.can_rebase());
    assert!(matches!(
        perform(
            &sb,
            &ws,
            &set.id,
            &preview.selection().unwrap(),
            Action::Merge
        ),
        Outcome::Failed(_)
    ));
    assert_eq!(sb.git(&repo, &["rev-parse", "HEAD"]), diverged);
}

fn parallel(path: &str) -> (Sandbox, String, Workset, PathBuf, PathBuf, String) {
    let (sb, ws, first, repo, first_tree) = fixture();
    let tree = sb.path("second");
    sb.git(
        &repo,
        &["worktree", "add", "-qb", "second", tree.to_str().unwrap()],
    );
    let second = sessions::adopt(&sb.state, &ws, "Second", &[tree.display().to_string()]).unwrap();
    let head = sb.commit(&first_tree, "f", "first session", "first");
    sb.commit(&tree, path, "second session", "second");
    let preview = rows(&sb, &ws, &first)[0].selection().unwrap();
    assert_eq!(
        perform(&sb, &ws, &first.id, &preview, Action::Merge),
        Outcome::Merged
    );
    (sb, ws, second, repo, tree, head)
}

#[test]
fn rebase_accepts_a_second_session_on_the_reviewed_target() {
    let (sb, ws, set, repo, tree, head) = parallel("extra");
    let row = rows(&sb, &ws, &set).pop().unwrap();
    assert!(row.can_rebase() && !row.can_merge());
    sb.git(&repo, &["branch", "keep", "second"]);
    sb.git(&repo, &["config", "rebase.updateRefs", "true"]);
    let selected = row.selection().unwrap();
    assert_eq!(
        perform(&sb, &ws, &set.id, &selected, Action::Rebase),
        Outcome::Merged
    );
    assert_eq!(sb.git(&repo, &["rev-parse", "HEAD^"]), head);
    assert_eq!(sb.git(&repo, &["rev-parse", "keep"]), selected.commit.sha);
    assert_eq!(
        sb.git(&repo, &["rev-parse", "HEAD"]),
        sb.git(&tree, &["rev-parse", "HEAD"])
    );
    assert_eq!(rows(&sb, &ws, &set)[0].merge, Ok(Merge::AlreadyMerged));
    for checkout in [&tree, &repo] {
        assert_eq!(
            fs::read_to_string(checkout.join("f")).unwrap(),
            "first session"
        );
        assert_eq!(
            fs::read_to_string(checkout.join("extra")).unwrap(),
            "second session"
        );
        assert!(sb.git(checkout, &["status", "--porcelain"]).is_empty());
    }
}

#[test]
fn rebase_updates_an_unchecked_target_without_switching_the_main_checkout() {
    let (sb, ws, set, repo, tree, head) = parallel("extra");
    sb.git(&repo, &["checkout", "--detach", "-q"]);
    fs::write(repo.join("draft"), "keep").unwrap();
    let selected = rows(&sb, &ws, &set)[0].selection().unwrap();
    assert_eq!(
        perform(&sb, &ws, &set.id, &selected, Action::Rebase),
        Outcome::Merged
    );
    assert_eq!(sb.git(&repo, &["rev-parse", "HEAD"]), head);
    assert_eq!(
        sb.git(&repo, &["rev-parse", "main"]),
        sb.git(&tree, &["rev-parse", "HEAD"])
    );
    assert_eq!(fs::read_to_string(repo.join("draft")).unwrap(), "keep");
}

#[test]
fn a_conflicting_second_session_leaves_both_checkouts_clean() {
    let (sb, ws, set, repo, tree, head) = parallel("f");
    let selected = rows(&sb, &ws, &set)[0].selection().unwrap();
    let trees = sb.git(&repo, &["worktree", "list", "--porcelain"]);
    assert!(
        matches!(perform(&sb, &ws, &set.id, &selected, Action::Rebase), Outcome::Failed(e) if e.contains("Rebase conflict in f."))
    );
    assert_eq!(sb.git(&repo, &["worktree", "list", "--porcelain"]), trees);
    assert_eq!(sb.git(&repo, &["rev-parse", "HEAD"]), head);
    assert_eq!(sb.git(&tree, &["rev-parse", "HEAD"]), selected.commit.sha);
    assert!(rows(&sb, &ws, &set)[0].can_rebase());
    assert_eq!(fs::read_to_string(repo.join("f")).unwrap(), "first session");
    assert_eq!(
        fs::read_to_string(tree.join("f")).unwrap(),
        "second session"
    );
}

#[test]
fn cancel_and_edits_during_preparation_discard_the_rebase() {
    let (sb, ws, set, repo, tree, head) = parallel("extra");
    let selected = rows(&sb, &ws, &set)[0].selection().unwrap();
    let trees = sb.git(&repo, &["worktree", "list", "--porcelain"]);
    for edit in [None, Some(&tree), Some(&repo)] {
        let cancel = Cancel::default();
        let progress = |message: &str| {
            if message == "Rebase prepared" {
                if let Some(path) = edit {
                    fs::write(path.join("draft"), "keep").unwrap();
                    sb.git(path, &["add", "draft"]);
                } else {
                    cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            }
        };
        let job = Job {
            ws: &ws,
            id: &set.id,
            repo: &selected.repo,
            cancel: &cancel,
            progress: &progress,
        };
        assert!(matches!(
            apply(&sb.state, job, &selected, &Action::Rebase),
            Outcome::Failed(_)
        ));
        assert_eq!(sb.git(&repo, &["worktree", "list", "--porcelain"]), trees);
        assert_eq!(sb.git(&tree, &["rev-parse", "HEAD"]), selected.commit.sha);
        assert_eq!(sb.git(&repo, &["rev-parse", "HEAD"]), head);
        if let Some(path) = edit {
            assert!(!rows(&sb, &ws, &set)[0].can_rebase());
            assert_eq!(fs::read_to_string(path.join("draft")).unwrap(), "keep");
            assert_eq!(sb.git(path, &["show", ":draft"]), "keep");
            sb.git(path, &["rm", "-f", "--", "draft"]);
        }
    }
    sb.commit(&repo, "new", "later", "advanced");
    assert!(
        matches!(perform(&sb, &ws, &set.id, &selected, Action::Rebase), Outcome::Failed(e) if e.contains("target changed"))
    );
    assert_eq!(sb.git(&tree, &["rev-parse", "HEAD"]), selected.commit.sha);
}

#[test]
fn a_rebased_commit_needs_its_own_gate_and_acceptance() {
    let (sb, ws, set, repo, tree, head) = parallel("extra");
    crate::council::marks::mark_repo(&sb.state, repo.to_str().unwrap()).unwrap();
    processes::save(
        &sb.state,
        &tree,
        &Definition {
            name: gate::NAME.into(),
            command: "exit 0".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let row = rows(&sb, &ws, &set).pop().unwrap();
    assert!(!row.can_rebase());
    let selected = row.selection().unwrap();
    assert!(matches!(
        perform(&sb, &ws, &set.id, &selected, Action::Rebase),
        Outcome::Failed(_)
    ));
    assert!(matches!(
        perform(&sb, &ws, &set.id, &selected, Action::Check),
        Outcome::Checked { passed: true, .. }
    ));
    assert!(matches!(
        perform(&sb, &ws, &set.id, &selected, Action::Rebase),
        Outcome::Rebased { .. }
    ));
    assert_eq!(sb.git(&repo, &["rev-parse", "HEAD"]), head);
    let row = rows(&sb, &ws, &set).pop().unwrap();
    assert_eq!(row.gate, Ok(gate::Status::Needed));
    let rebased = row.selection().unwrap();
    assert_ne!(selected.commit.sha, rebased.commit.sha);
    assert!(matches!(
        perform(&sb, &ws, &set.id, &rebased, Action::Check),
        Outcome::Checked { passed: true, .. }
    ));
    assert_eq!(
        perform(&sb, &ws, &set.id, &rebased, Action::Merge),
        Outcome::Merged
    );
    assert_eq!(sb.git(&repo, &["rev-parse", "HEAD"]), rebased.commit.sha);
}

#[test]
fn a_changed_head_or_definition_needs_a_new_check() {
    let (sb, ws, set, repo, tree) = fixture();
    crate::council::marks::mark_repo(&sb.state, repo.to_str().unwrap()).unwrap();
    sb.commit(&tree, "topic", "topic", "topic");
    let mut def = Definition {
        name: gate::NAME.into(),
        command: "exit 0".into(),
        ..Default::default()
    };
    processes::save(&sb.state, &tree, &def).unwrap();
    let preview = rows(&sb, &ws, &set).pop().unwrap();
    assert_eq!(preview.gate, Ok(gate::Status::Needed));
    assert_eq!(preview.gate_log, None);
    assert!(!preview.can_merge());
    let selected = preview.selection().unwrap();
    assert!(matches!(
        perform(&sb, &ws, &set.id, &selected, Action::Merge),
        Outcome::Failed(_)
    ));
    assert!(matches!(
        perform(&sb, &ws, &set.id, &selected, Action::Check),
        Outcome::Checked { passed: true, .. }
    ));
    let passed = &rows(&sb, &ws, &set)[0];
    assert!(passed.can_merge());
    assert!(passed.gate_log.is_some());

    def.command = "echo error && exit 1".into();
    processes::save(&sb.state, &tree, &def).unwrap();
    assert_eq!(rows(&sb, &ws, &set)[0].gate, Ok(gate::Status::Needed));
    assert!(matches!(
        perform(&sb, &ws, &set.id, &selected, Action::Check),
        Outcome::Checked { passed: false, .. }
    ));
    let failed = &rows(&sb, &ws, &set)[0];
    assert!(matches!(&failed.gate, Ok(gate::Status::Failed(e)) if e.contains("error")));
    assert!(failed.gate_log.is_some());

    sb.commit(&tree, "another", "another", "more work");
    assert_eq!(rows(&sb, &ws, &set)[0].gate, Ok(gate::Status::Needed));
}

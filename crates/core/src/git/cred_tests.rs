//! Which git calls carry the account token, by `runner`'s rules: hooks see it only when LFS is in play.

use std::path::{Path, PathBuf};

use crate::accounts;
use crate::git::checkout::checkout;
use crate::git::pull::pull;
use crate::git::testutil::Sandbox;
use crate::git::worktree;
use crate::state::Cancel;
use crate::types::{AccountInput, CheckoutResult, CheckoutTarget, Provider};

/// A clone with an https remote that matches a stored account, and a hook that records `WB_*` env.
fn setup(sb: &Sandbox, hook: &str) -> (PathBuf, PathBuf) {
    let work = sb.clone_pair("work");
    sb.git(
        &work,
        &["remote", "add", "gh", "https://git.example.com/team/x.git"],
    );
    accounts::save(
        &sb.state,
        AccountInput {
            id: None,
            provider: Provider::GitlabSelfHosted,
            base_url: "https://git.example.com".into(),
            username: "oauth2".into(),
            label: "test".into(),
            token: Some("s3cret".into()),
        },
    )
    .unwrap();
    let log = sb.path("hook-env");
    sb.hook(
        &work,
        hook,
        &format!(
            "{{ echo ran; env | grep '^WB_'; }} >> '{}'; true",
            crate::testutil::sh_path(&log)
        ),
    );
    (work, log)
}

fn seen(log: &Path) -> String {
    std::fs::read_to_string(log).unwrap_or_default()
}

fn switch(sb: &Sandbox, repo: &Path, name: &str) {
    let r = checkout(
        &sb.state,
        repo,
        &CheckoutTarget::Local { name: name.into() },
    )
    .unwrap();
    assert!(matches!(r, CheckoutResult::Switched { .. }), "{r:?}");
}

#[test]
fn hooks_get_no_token_without_lfs() {
    let sb = Sandbox::new();
    let (work, log) = setup(&sb, "post-checkout");
    sb.git(&work, &["branch", "b"]);
    switch(&sb, &work, "b");
    assert_eq!(seen(&log), "ran\n");
}

#[test]
fn switching_to_a_commit_that_adds_lfs_gets_the_token() {
    let sb = Sandbox::new();
    let (work, log) = setup(&sb, "post-checkout");
    sb.git(&work, &["switch", "-q", "-c", "lfs"]);
    sb.commit(&work, ".gitattributes", "*.bin filter=lfs\n", "track bin");
    sb.git(&work, &["switch", "-q", "main"]);
    std::fs::remove_file(&log).ok();
    switch(&sb, &work, "lfs");
    assert!(seen(&log).contains("WB_TOKEN_0=s3cret"), "{}", seen(&log));
}

#[test]
fn a_new_worktree_gets_the_token_when_its_branch_has_lfs() {
    let sb = Sandbox::new();
    let (work, _) = setup(&sb, "post-checkout");
    let log = sb.path("filter-env");
    let filter = format!(
        "{{ env | grep '^WB_' >> '{}'; cat; }}",
        crate::testutil::sh_path(&log)
    );
    for name in ["lfs", "other"] {
        sb.git(
            &work,
            &["config", &format!("filter.{name}.smudge"), &filter],
        );
        sb.git(&work, &["switch", "-q", "-c", name, "main"]);
        let attributes = format!("*.bin filter={name}\n");
        sb.commit(&work, ".gitattributes", &attributes, "attributes");
        sb.commit(&work, "a.bin", "big", "a file");
    }
    sb.git(&work, &["switch", "-q", "main"]);
    let add = |branch| {
        std::fs::write(&log, "").unwrap();
        let path = sb.path(&format!("tree-{branch}"));
        let target = worktree::Add {
            repo: &work,
            path: &path,
            branch,
            base: None,
            recipe: &worktree::Recipe::default(),
            existing: true,
        };
        let steps = worktree::Steps {
            cancel: &Cancel::default(),
            progress: &|_| {},
            record: &|_| Ok(()),
        };
        worktree::add(&sb.state, target, &steps, &|_| Ok(()), None).unwrap();
        assert_eq!(std::fs::read_to_string(path.join("a.bin")).unwrap(), "big");
        seen(&log)
    };
    assert_eq!(add("other"), "");
    assert!(add("lfs").contains("WB_TOKEN_0=s3cret"));
}

#[test]
fn a_fast_forward_that_first_adds_lfs_gets_the_token() {
    let sb = Sandbox::new();
    let (work, log) = setup(&sb, "post-merge");
    let other = sb.clone_pair("other");
    sb.commit(&other, ".gitattributes", "*.bin filter=lfs\n", "track bin");
    sb.git(&other, &["push", "-q", "origin", "main"]);
    pull(&sb.state, &work, &Cancel::default(), &|_| {}).unwrap();
    assert!(seen(&log).contains("WB_TOKEN_0=s3cret"), "{}", seen(&log));
}

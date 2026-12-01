mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::*;
use detached_core::sessions;
use detached_forge_fake::{Kind, Project, Seed};
use gpui_kit::{ClipboardItem, TestAppContext, px, size};

fn member(sb: &Sandbox, name: &str, commit: bool) -> (PathBuf, PathBuf) {
    let bare = sb.path(&format!("{name}.git"));
    let repo = sb.path(&format!("repos/{name}"));
    let tree = sb.path(&format!("{name}-worktree"));
    let seed = sb.path(&format!("{name}-seed"));
    let root = sb.dir.path();
    sb.git(root, &["init", "-q", "--bare", bare.to_str().unwrap()]);
    sb.git(
        root,
        &[
            "clone",
            "-q",
            bare.to_str().unwrap(),
            seed.to_str().unwrap(),
        ],
    );
    sb.commit(&seed, "readme", "base", "base");
    sb.git(&seed, &["push", "-q", "origin", "main"]);
    sb.git(
        root,
        &[
            "clone",
            "-q",
            bare.to_str().unwrap(),
            repo.to_str().unwrap(),
        ],
    );
    sb.git(
        &repo,
        &["worktree", "add", "-qb", "topic", tree.to_str().unwrap()],
    );
    if commit {
        sb.commit(&tree, "work", "topic", "work");
    }
    (repo, tree)
}

fn adopt(sb: &Sandbox, trees: &[&Path]) {
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    let paths = trees
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>();
    sessions::adopt(&sb.state, &ws, "Topic", &paths).unwrap();
}

#[gpui_kit::test]
fn a_commit_message_draft_can_be_copied_until_the_staged_tree_changes(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let (_, tree) = member(sb, "api", false);
        adopt(sb, &[&tree]);
        let config = claude(sb, &detached_core::testutil::claude::fake());
        fs::write(
            config.join("fake.json"),
            r#"{"prompt_script":"say Describe staged edits"}"#,
        )
        .unwrap();
        fs::write(tree.join("readme"), "staged").unwrap();
        sb.git(&tree, &["add", "readme"]);
    });
    let tree = app.sb.path("api-worktree");
    let head = app.sb.git(&tree, &["rev-parse", "HEAD"]);
    app.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("Typed message".into())));
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("rail.review");
    wait_until(app, |app| app.find(("review.draft", 0usize)).is_some());
    app.click(("review.draft", 0usize));
    wait_until(app, |app| app.find(("review.draft.copy", 0usize)).is_some());
    assert_eq!(
        app.find(("review.draft.text", 0usize)).unwrap().label(),
        Some("Describe staged edits")
    );
    assert_eq!(
        app.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("Typed message")
    );
    app.click(("review.draft.copy", 0usize));
    assert_eq!(
        app.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("Describe staged edits")
    );
    assert_eq!(app.sb.git(&tree, &["rev-parse", "HEAD"]), head);

    fs::write(tree.join("readme"), "restaged").unwrap();
    app.sb.git(&tree, &["add", "readme"]);
    app.click("review.refresh");
    wait_until(app, |app| {
        app.find(("review.draft.stale", 0usize)).is_some()
    });
    assert!(app.find(("review.draft.copy", 0usize)).is_none());
}

#[gpui_kit::test]
fn review_shows_each_repo_and_requires_a_second_key_to_merge_two(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let (_, api) = member(sb, "api", true);
        let (_, web) = member(sb, "web", true);
        adopt(sb, &[&api, &web]);
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("rail.review");
    wait_until(app, |app| app.find("review.merge").is_some());
    for i in 0..2usize {
        for (id, text) in [
            ("review.base", "origin/HEAD"),
            ("review.commit", "↑1"),
            ("review.gate", "No check configured"),
            ("review.result", "Fast-forward to main"),
        ] {
            assert!(app.find((id, i)).unwrap().label().unwrap().contains(text));
        }
    }

    app.press("a");
    wait_until(app, |app| app.find("review.confirmation").is_some());
    for name in ["api", "web"] {
        let main = app.sb.path(&format!("repos/{name}"));
        assert_eq!(app.sb.git(&main, &["rev-list", "--count", "HEAD"]), "1");
    }
    app.press("enter");
    wait_until(app, |app| {
        (0..2usize).all(|i| {
            app.find(("review.result", i))
                .is_some_and(|e| e.label() == Some("Already merged"))
        })
    });
    for name in ["api", "web"] {
        let main = app.sb.path(&format!("repos/{name}"));
        assert_eq!(app.sb.git(&main, &["rev-list", "--count", "HEAD"]), "2");
        assert_eq!(
            app.sb.git(
                &app.sb.path(&format!("{name}.git")),
                &["rev-list", "--count", "main"]
            ),
            "1"
        );
    }
}

#[gpui_kit::test]
fn explicit_publish_pushes_ahead_members_and_reuses_their_merge_requests(cx: &mut TestAppContext) {
    let mut server = None;
    let app = &mut open_app_with(cx, |sb| {
        let projects = ["api", "web", "empty"].map(|name| Project {
            forge: Kind::Gitlab,
            path: format!("group/{name}"),
            default_branch: "main".into(),
            mrs: vec![],
            pipelines: vec![],
            issues: vec![],
            git: Some(sb.path(&format!("{name}.git")).display().to_string()),
        });
        let trees = ["api", "web", "empty"].map(|name| member(sb, name, name != "empty"));
        let fake = forge(
            sb,
            Seed {
                user: "tester".into(),
                projects: projects.to_vec(),
            },
        );
        for ((repo, _), project) in trees.iter().zip(projects) {
            let fetch = format!("{}/{}.git", fake.gitlab(), project.path);
            let push = project.git.unwrap();
            sb.git(repo, &["remote", "set-url", "origin", &fetch]);
            sb.git(repo, &["remote", "set-url", "--push", "origin", &push]);
        }
        adopt(sb, &trees.each_ref().map(|(_, tree)| tree.as_path()));
        server = Some(fake);
    });
    let server = server.unwrap();
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("rail.review");
    wait_until(app, |app| app.find("review.publish").is_some());
    app.click("review.publish");
    wait_until(app, |app| app.find("review.confirmation").is_some());
    assert!(server.writes().is_empty());
    for name in ["api", "web", "empty"] {
        let bare = app.sb.path(&format!("{name}.git"));
        assert_eq!(app.sb.git(&bare, &["branch", "--list"]), "* main");
    }
    app.click("review.confirm");
    wait_until(app, |app| {
        (0..3usize)
            .filter(|&i| app.find(("review.mr", i)).is_some())
            .count()
            == 2
    });
    for name in ["api", "web"] {
        let bare = app.sb.path(&format!("{name}.git"));
        let tree = app.sb.path(&format!("{name}-worktree"));
        assert_eq!(
            app.sb.git(&bare, &["rev-parse", "topic"]),
            app.sb.git(&tree, &["rev-parse", "HEAD"])
        );
    }
    assert_eq!(
        app.sb.git(&app.sb.path("empty.git"), &["branch", "--list"]),
        "* main"
    );
    let created = || {
        server
            .writes()
            .iter()
            .filter(|w| w.method == "POST" && w.path.ends_with("/merge_requests"))
            .count()
    };
    assert_eq!(created(), 2);

    app.click("review.publish");
    app.click("review.confirm");
    wait_until(app, |app| app.find("review.publish").is_some());
    assert_eq!(created(), 2);
}

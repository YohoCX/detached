mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::*;
use detached_core::sessions;
use detached_forge_fake::{Kind, Project, Seed};
use gpui_kit::{ClipboardItem, TestAppContext, VisualTestContext, px, size};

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
    adopt_as(sb, "Topic", trees);
}

fn adopt_as(sb: &Sandbox, name: &str, trees: &[&Path]) {
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    let paths = trees
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>();
    sessions::adopt(&sb.state, &ws, name, &paths).unwrap();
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
    assert_eq!(
        app.find(("review.status", 0usize)).unwrap().label(),
        Some("1 changed")
    );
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
fn a_clean_session_needs_commits_ahead_of_its_base_to_count_as_ready(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let (_, tree) = member(sb, "api", false);
        adopt(sb, &[&tree]);
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("rail.review");
    wait_until(app, |app| {
        app.find(("review.result", 0usize))
            .is_some_and(|e| e.label() == Some("No commits ahead"))
    });
    assert_eq!(
        app.find(("review.status", 0usize)).unwrap().label(),
        Some("clean")
    );
    assert!(app.find("rail.review.count").is_none());

    let tree = detached_core::os::canonical(&app.sb.path("api-worktree")).unwrap();
    app.sb.commit(&tree, "work", "topic", "work");
    app.update(|_, cx| kernel::invalidate::status(cx, tree.to_str().unwrap()).detach());
    wait_until(app, |app| {
        app.find(("review.status", 0usize))
            .is_some_and(|e| e.label() == Some("ready"))
            && app
                .find("rail.review.count")
                .is_some_and(|e| e.label() == Some("1"))
    });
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
            ("review.council", "No run"),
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

#[gpui_kit::test]
fn host_review_fast_forwards_then_rebases_the_second_session_with_confirmation(
    cx: &mut TestAppContext,
) {
    use std::sync::Arc;

    use kernel::remote::{LinkState, Remote};

    let host = cx.new_app();
    let sb = Sandbox::new();
    let (repo, tree) = member(&sb, "api", true);
    let reviewed = sb.git(&tree, &["rev-parse", "HEAD"]);
    sb.state
        .add_folder(None, repo.display().to_string())
        .unwrap();
    adopt(&sb, &[&tree]);
    let second = sb.path("second");
    sb.git(
        &repo,
        &["worktree", "add", "-qb", "second", second.to_str().unwrap()],
    );
    sb.commit(&second, "extra", "second session", "second");
    adopt_as(&sb, "Second", &[&second]);
    let home = sb.state.get_settings().workspaces[0].id.clone();
    let Sandbox { dir: _host, state } = sb;
    host.update(|cx| kernel::init(Arc::new(state), cx));

    let mut app = open_app_with(cx, |sb| {
        let (_, checkout) = member(sb, "api", true);
        adopt(sb, &[&checkout]);
    });
    let remote =
        host.read(|server| app.update(|_, cx| Remote::loopback("home".into(), home, server, cx)));
    wait_until(&mut app, |app| {
        app.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let scope = app.update(|_, cx| remote.read(cx).scope().id().clone());
    app.workspace(|w, cx| w.switch_scope(&scope, cx));
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("rail.review");
    let select = |app: &mut VisualTestContext, name: &str| {
        let index = (0..2usize)
            .find(|&i| {
                app.find(("review.session", i))
                    .is_some_and(|row| row.label() == Some(name))
            })
            .unwrap();
        app.click(("review.session", index));
    };
    wait_until(&mut app, |app| {
        app.find(("review.session", 1usize)).is_some()
    });
    select(&mut app, "Topic");
    wait_until(&mut app, |app| app.find("review.merge").is_some());
    app.click("review.merge");
    wait_until(&mut app, |app| {
        app.find(("review.result", 0usize))
            .is_some_and(|row| row.label() == Some("Already merged"))
    });
    assert_eq!(app.sb.git(&repo, &["rev-parse", "HEAD"]), reviewed);

    select(&mut app, "Second");
    wait_until(&mut app, |app| app.find("review.rebase").is_some());
    assert!(app.find("review.merge").is_none());
    app.press("a");
    assert!(app.find("review.confirmation").is_none());
    app.click("review.rebase");
    app.click("review.cancel");
    assert_eq!(app.sb.git(&repo, &["rev-parse", "HEAD"]), reviewed);
    app.click("review.rebase");
    app.click("review.confirm");
    wait_until(&mut app, |app| {
        app.find(("review.result", 0usize))
            .is_some_and(|row| row.label() == Some("Already merged"))
    });
    assert_eq!(app.sb.git(&repo, &["rev-parse", "HEAD^"]), reviewed);
    assert_eq!(
        app.sb.git(&repo, &["rev-parse", "HEAD"]),
        app.sb.git(&second, &["rev-parse", "HEAD"])
    );
    assert_eq!(
        app.sb
            .git(&app.sb.path("repos/api"), &["rev-list", "--count", "HEAD"]),
        "1"
    );
}

#[gpui_kit::test]
fn review_drafts_from_the_host_index(cx: &mut TestAppContext) {
    use std::sync::Arc;

    use kernel::remote::{LinkState, Remote};

    let host = cx.new_app();
    let sb = Sandbox::new();
    let (repo, tree) = member(&sb, "api", false);
    sb.state
        .add_folder(None, repo.display().to_string())
        .unwrap();
    adopt(&sb, &[&tree]);
    let config = claude(&sb, &detached_core::testutil::claude::fake());
    fs::write(
        config.join("fake.json"),
        r#"{"prompt_script":"say Describe host edits"}"#,
    )
    .unwrap();
    fs::write(tree.join("readme"), "staged on host").unwrap();
    sb.git(&tree, &["add", "readme"]);
    let home = sb.state.get_settings().workspaces[0].id.clone();
    let Sandbox { dir: _host, state } = sb;
    host.update(|cx| kernel::init(Arc::new(state), cx));

    let mut app = open_app_with(cx, |_| {});
    let remote =
        host.read(|server| app.update(|_, cx| Remote::loopback("home".into(), home, server, cx)));
    wait_until(&mut app, |app| {
        app.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let scope = app.update(|_, cx| remote.read(cx).scope().id().clone());
    app.workspace(|w, cx| w.switch_scope(&scope, cx));
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("rail.review");
    wait_until(&mut app, |app| app.find(("review.draft", 0usize)).is_some());
    app.click(("review.draft", 0usize));
    wait_until(&mut app, |app| {
        app.find(("review.draft.copy", 0usize)).is_some()
    });
    assert_eq!(
        app.find(("review.draft.text", 0usize)).unwrap().label(),
        Some("Describe host edits")
    );
}

fn selected(app: &mut VisualTestContext) -> Option<String> {
    (0..3usize)
        .filter_map(|i| app.find(("review.session", i)))
        .find(|e| e.selected() == Some(true))
        .and_then(|e| e.label().map(str::to_owned))
}

#[gpui_kit::test]
fn the_queue_steps_with_j_and_k_and_skip_sends_a_session_to_the_end(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        for name in ["api", "web", "docs"] {
            let (_, tree) = member(sb, name, true);
            adopt_as(sb, name, &[&tree]);
        }
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("rail.review");
    wait_until(app, |app| app.find("review.merge").is_some());
    let order = |app: &mut VisualTestContext| {
        (0..3usize)
            .map(|i| {
                app.find(("review.session", i))
                    .unwrap()
                    .label()
                    .unwrap()
                    .to_owned()
            })
            .collect::<Vec<_>>()
    };
    // Review opens on the first session that turned ready, which varies with load.
    app.click(("review.session", 0usize));
    wait_until(app, |app| selected(app) == Some(order(app)[0].clone()));
    let first = order(app);
    app.press("j");
    wait_until(app, |app| selected(app).as_ref() == Some(&first[1]));
    app.press("k");
    wait_until(app, |app| selected(app).as_ref() == Some(&first[0]));
    app.press("k");
    wait_until(app, |app| selected(app).as_ref() == Some(&first[2]));
    app.press("j");

    app.press("s");
    wait_until(app, |app| selected(app).as_ref() == Some(&first[1]));
    assert_eq!(order(app), [&*first[1], &first[2], &first[0]]);
    wait_until(app, |app| app.find(("review.file", 0usize)).is_some());
    assert!(app.find("review.diff").is_some());
}

#[gpui_kit::test]
fn c_opens_the_sessions_changes_for_diff_notes(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let (_, tree) = member(sb, "api", true);
        fs::write(tree.join("readme"), "edited").unwrap();
        adopt(sb, &[&tree]);
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("rail.review");
    wait_until(app, |app| app.find(("review.base", 0usize)).is_some());
    let id = app.update(|_, cx| {
        kernel::workspace::Workspace::get(cx).sessions()[0]
            .id
            .clone()
    });
    app.press("c");
    wait_until(app, |app| app.find("room.changes.diff").is_some());
    assert!(app.find("review.page").is_none());
    assert_eq!(app.workspace(|w, _| w.session_id().to_owned()), id);
}

#[gpui_kit::test]
fn a_repo_without_an_upstream_says_it_has_no_base(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let (repo, tree) = member(sb, "api", true);
        sb.git(&repo, &["remote", "remove", "origin"]);
        adopt(sb, &[&tree]);
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("rail.review");
    wait_until(app, |app| app.find(("review.base", 0usize)).is_some());
    assert_eq!(
        app.find(("review.base", 0usize)).unwrap().label(),
        Some("No base: the repo has no upstream")
    );
    assert_eq!(
        app.find(("review.result", 0usize)).unwrap().label(),
        Some("Needs a base")
    );
    assert!(app.find("review.merge").is_none());
}

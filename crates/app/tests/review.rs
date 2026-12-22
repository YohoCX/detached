use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::common::*;
use detached_core::sessions;
use detached_core::store::{Kind as ItemKind, RepoStore, Scope};
use detached_forge_fake::{Kind, Project, Seed};
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ClipboardItem, ElementId, TestAppContext, VisualTestContext, px, size};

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

fn heads(sb: &Sandbox, reference: &str) -> [String; 2] {
    ["api", "web"].map(|name| {
        sb.git(
            &sb.path(&format!("repos/{name}")),
            &["rev-parse", reference],
        )
    })
}

fn label(app: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    app.find(id)
        .and_then(|element| element.label().map(String::from))
}

fn assert_availability(app: &mut VisualTestContext, available: usize) -> String {
    let count = format!("{available}/2 repos can merge");
    wait_until(app, |app| {
        label(app, "review.availability").is_some_and(|s| s.starts_with(&count))
    });
    let summary = label(app, "review.availability").unwrap();
    if app.find("review.queue").is_some() {
        assert_eq!(
            label(app, ("review.availability", 0usize)),
            Some(summary.clone())
        );
    }
    if available == 0 {
        assert!(app.find("review.merge").is_none());
        assert!(app.find("review.merge.hint").is_none());
    } else {
        let action = label(app, "review.merge").unwrap();
        if available == 1 {
            assert!(action.starts_with("Accept & merge "));
            assert!(action.contains("1 excluded"));
        } else {
            assert!(action.contains("Accept & merge (2 repos)"));
        }
        assert_eq!(label(app, "review.merge.hint").as_deref(), Some("A"));
    }
    summary
}

fn open_from_overview(app: &mut VisualTestContext, available: usize) -> String {
    app.simulate_resize(size(px(1400.), px(900.)));
    let count = format!("{available}/2 repos can merge");
    wait_until(app, |app| {
        app.find("overview.ready.0")
            .is_some_and(|e| e.description().is_some_and(|s| s.contains(&count)))
    });
    let card = app
        .find("overview.ready.0")
        .unwrap()
        .description()
        .unwrap()
        .to_owned();
    assert!(
        label(app, "overview.summary")
            .unwrap()
            .contains("1 ready for review")
    );
    app.click("overview.ready.0");
    wait_until(app, |app| {
        label(app, "mission.peek.gate").is_some_and(|s| s.starts_with(&count))
    });
    let peek = label(app, "mission.peek.gate").unwrap();
    assert!(card.contains(&peek));
    assert!(
        label(app, "mission.peek.accept")
            .unwrap()
            .contains("Open Review")
    );
    app.click("mission.peek.accept");
    assert_eq!(assert_availability(app, available), peek);
    assert_eq!(
        label(app, ("review.status", 0usize)).as_deref(),
        Some("Ready for review")
    );
    peek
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
            .is_some_and(|e| e.label() == Some("Ready for review"))
            && app
                .find("rail.review.count")
                .is_some_and(|e| e.label() == Some("1"))
    });
}

#[gpui_kit::test]
fn review_explains_both_blockers_in_overview_and_keeps_a_from_merging(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let trees = ["api", "web"].map(|name| {
            let (main, tree) = member(sb, name, true);
            fs::write(main.join("owner-draft"), "keep").unwrap();
            let check = RepoStore::open(&sb.state, &tree)
                .unwrap()
                .path(&sb.state, ItemKind::Processes, Scope::Local, "check.toml")
                .unwrap();
            fs::create_dir_all(check.parent().unwrap()).unwrap();
            fs::write(check, "command = 'git status'").unwrap();
            tree
        });
        adopt(sb, &trees.each_ref().map(PathBuf::as_path));
    });
    let before = heads(&app.sb, "main");
    let peek = open_from_overview(app, 0);
    assert!(peek.contains("Accept the check in Settings → Sharing"));
    assert!(peek.contains("main checkout changed or moved"));
    assert!(peek.contains("commit or stash changes"));
    for i in 0..2usize {
        assert_eq!(
            label(app, ("review.gate", i)).as_deref(),
            Some("check.toml needs acceptance")
        );
        assert_eq!(
            label(app, ("review.result", i)).as_deref(),
            Some("main's checkout has changes or has moved.")
        );
        let steps = label(app, ("review.nextSteps", i)).unwrap();
        assert!(steps.contains("Sharing") && steps.contains("main checkout"));
    }
    assert!(app.find("review.publish").is_some());
    app.press("a");
    assert!(app.find("review.confirmation").is_none());
    assert_eq!(heads(&app.sb, "main"), before);
    for name in ["api", "web"] {
        let main = app.sb.path(&format!("repos/{name}"));
        assert_eq!(
            fs::read_to_string(main.join("owner-draft")).unwrap(),
            "keep"
        );
        app.sb.git(&main, &["stash", "push", "-u"]);
    }
    app.click("review.refresh");
    wait_until(app, |app| {
        (0..2usize)
            .all(|i| label(app, ("review.result", i)).as_deref() == Some("Merge blocked by check"))
    });
    assert_eq!(
        assert_availability(app, 0),
        "0/2 repos can merge · Accept the check in Settings → Sharing"
    );
    let before_current = app.workspace(|w, _| w.current().map(String::from));
    let checkout = app.workspace(|w, _| w.sessions()[0].members[0].path.clone());
    let expected_local = detached_core::store::RepoStore::open(&app.sb.state, Path::new(&checkout))
        .unwrap()
        .local
        .display()
        .to_string();
    app.click(("review.sharing", 0usize));
    wait_until(app, |app| {
        app.find("sharing.processes.check.toml.Local.accept")
            .is_some()
    });
    assert_eq!(
        label(app, "sharing.local").as_deref(),
        Some(expected_local.as_str())
    );
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        before_current
    );
    app.click("sharing.backToReview");
    wait_until(app, |app| app.find(("review.sharing", 0usize)).is_some());
    assert!(app.find("sharing.backToReview").is_none());
    assert_eq!(
        assert_availability(app, 0),
        "0/2 repos can merge · Accept the check in Settings → Sharing"
    );
}

#[gpui_kit::test]
fn click_and_a_each_merge_only_the_available_repository(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let (_, api) = member(sb, "api", true);
        let (main, web) = member(sb, "web", true);
        fs::write(main.join("draft"), "keep").unwrap();
        adopt(sb, &[&api, &web]);
    });
    let before = heads(&app.sb, "main");
    let topic = heads(&app.sb, "topic");
    let summary = open_from_overview(app, 1);
    assert!(summary.contains("main checkout"));
    app.click("review.merge");
    assert_availability(app, 0);
    assert_eq!(
        heads(&app.sb, "main"),
        [topic[0].clone(), before[1].clone()]
    );
    let web = app.sb.path("repos/web");
    assert_eq!(
        fs::read_to_string(app.sb.path("repos/api/work")).unwrap(),
        "topic"
    );
    assert!(!web.join("work").exists());
    assert_eq!(fs::read_to_string(web.join("draft")).unwrap(), "keep");
    app.sb.git(&web, &["stash", "push", "-u"]);
    app.click("review.refresh");
    assert_availability(app, 1);
    app.press("a");
    assert_availability(app, 0);
    assert_eq!(heads(&app.sb, "main"), topic);
    assert_eq!(heads(&app.sb, "origin/main"), before);
}

#[gpui_kit::test]
fn overview_keeps_the_merge_summary_while_the_preview_reloads(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let (_, api) = member(sb, "api", true);
        let (_, web) = member(sb, "web", true);
        adopt(sb, &[&api, &web]);
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    let count = "2/2 repos can merge";
    wait_until(app, |app| {
        app.find("overview.ready.0")
            .is_some_and(|e| e.description().is_some_and(|s| s.contains(count)))
    });
    let card = app.update(|w, cx| {
        let ws = kernel::workspace::Workspace::get(cx);
        let (scope, set) = (ws.scope().clone(), ws.sessions()[0].clone());
        let preview = kernel::workset::acceptance::preview(cx, scope, &set);
        preview.update(cx, |p, cx| p.refresh(cx));
        assert!(preview.read(cx).loading());
        w.render_frame(cx);
        w.try_find("overview.ready.0")
            .and_then(|e| e.description().map(String::from))
    });
    assert!(card.unwrap().contains(count));
}

#[gpui_kit::test]
fn an_incomplete_preview_never_offers_the_loaded_repo_as_a_merge(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let (_, api) = member(sb, "api", true);
        let (_, web) = member(sb, "web", true);
        adopt(sb, &[&api, &web]);
    });
    let before = heads(&app.sb, "main");
    open_from_overview(app, 2);
    app.press("a");
    assert!(app.find("review.confirmation").is_some());
    app.update(|_, cx| {
        let w = kernel::workspace::Workspace::get(cx);
        let (scope, set) = (w.scope().clone(), w.sessions()[0].clone());
        kernel::workset::acceptance::preview(cx, scope, &set)
            .update(cx, |preview, cx| preview.edit(|rows| rows.truncate(1), cx));
    });
    assert!(
        label(app, "review.availability")
            .unwrap()
            .contains("unknown")
    );
    assert!(app.find(("review.availability", 0usize)).is_none());
    assert!(app.find("review.merge").is_none());
    assert!(app.find("review.merge.hint").is_none());
    assert!(app.find("review.confirm").is_none());
    app.press("enter");
    assert!(app.find("review.confirmation").is_some());
    app.click("review.cancel");
    app.press("a");
    assert!(app.find("review.confirmation").is_none());
    assert_eq!(heads(&app.sb, "main"), before);

    app.click("rail.overview");
    let next = "Open Review to check merge availability";
    assert!(
        app.find("overview.ready.0")
            .unwrap()
            .description()
            .unwrap()
            .ends_with(next)
    );
    app.click("overview.ready.0");
    assert_eq!(label(app, "mission.peek.gate").as_deref(), Some(next));
}

#[gpui_kit::test]
fn review_shows_each_repo_and_requires_a_second_key_to_merge_two(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let (_, api) = member(sb, "api", true);
        let (_, web) = member(sb, "web", true);
        adopt(sb, &[&api, &web]);
    });
    open_from_overview(app, 2);
    let before = heads(&app.sb, "main");
    let topic = heads(&app.sb, "topic");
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

    app.click("review.merge");
    assert!(app.find("review.confirmation").is_some());
    assert!(app.find("review.merge.hint").is_none());
    assert_eq!(heads(&app.sb, "main"), before);
    app.click("review.cancel");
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
    assert_eq!(heads(&app.sb, "main"), topic);
    let next = ["api", "web"].map(|name| {
        app.sb.commit(
            &app.sb.path(&format!("{name}-worktree")),
            "work",
            "updated",
            "follow-up",
        )
    });
    app.click("review.refresh");
    assert_availability(app, 2);
    app.click("review.merge");
    assert_eq!(heads(&app.sb, "main"), topic);
    app.click("review.confirm");
    assert_availability(app, 0);
    assert_eq!(heads(&app.sb, "main"), next);
    assert_eq!(heads(&app.sb, "origin/main"), before);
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
    let second_head = sb.git(&second, &["rev-parse", "HEAD"]);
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
    wait_until_or(
        &mut app,
        |app| app.update(|_, cx| remote.read(cx).state() == &LinkState::Online),
        |app| {
            format!(
                "link={:?}",
                app.update(|_, cx| remote.read(cx).state().clone())
            )
        },
    );
    let scope = app.update(|_, cx| remote.read(cx).scope().id().clone());
    let repo_path = repo.display().to_string();
    let review_state = |app: &mut VisualTestContext| {
        let head = app.update(|_, cx| {
            kernel::repo::Repo::get_in(cx, &scope, &repo_path)
                .and_then(|r| r.status()?.head.clone())
        });
        format!(
            "selected={:?}, merge={}, rebase={}, confirm={}, cancel={}, confirmation={}, result0={:?}, avail={:?}, head={head:?}",
            selected(app),
            app.find("review.merge").is_some(),
            app.find("review.rebase").is_some(),
            app.find("review.confirm").is_some(),
            app.find("review.cancel").is_some(),
            app.find("review.confirmation").is_some(),
            app.find(("review.result", 0usize))
                .and_then(|e| e.label().map(str::to_owned)),
            app.find("review.availability")
                .and_then(|e| e.label().map(str::to_owned)),
        )
    };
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
    wait_until_or(
        &mut app,
        |app| app.find(("review.session", 1usize)).is_some(),
        review_state,
    );
    select(&mut app, "Topic");
    wait_until_or(
        &mut app,
        |app| app.find("review.merge").is_some(),
        review_state,
    );
    app.click("review.merge");
    // Wait for Topic's acceptance run and the host's head update on repos/api so its On::Head
    // event cannot arrive late and clear Second's preview mid-confirmation.
    wait_until_or(
        &mut app,
        |app| {
            let head_synced = app.update(|_, cx| {
                kernel::repo::Repo::get_in(cx, &scope, &repo_path)
                    .and_then(|r| r.status()?.head.clone())
                    .as_deref()
                    == Some(reviewed.as_str())
            });
            head_synced
                && app
                    .find(("review.result", 0usize))
                    .is_some_and(|row| row.label() == Some("Already merged"))
                && app
                    .find("review.availability")
                    .is_some_and(|a| a.label() != Some("Acceptance in progress"))
        },
        review_state,
    );
    assert_eq!(app.sb.git(&repo, &["rev-parse", "HEAD"]), reviewed);

    select(&mut app, "Second");
    wait_until_or(
        &mut app,
        |app| selected(app).as_deref() == Some("Second") && app.find("review.rebase").is_some(),
        review_state,
    );
    assert!(app.find("review.merge").is_none());
    app.press("a");
    assert!(app.find("review.confirmation").is_none());
    wait_until_or(
        &mut app,
        |app| app.find("review.rebase").is_some(),
        review_state,
    );
    app.click("review.rebase");
    wait_until_or(
        &mut app,
        |app| app.find("review.cancel").is_some(),
        review_state,
    );
    assert_eq!(app.sb.git(&second, &["rev-parse", "HEAD"]), second_head);
    app.click("review.cancel");
    wait_until_or(
        &mut app,
        |app| app.find("review.confirmation").is_none() && app.find("review.rebase").is_some(),
        review_state,
    );
    assert_eq!(app.sb.git(&repo, &["rev-parse", "HEAD"]), reviewed);
    assert_eq!(app.sb.git(&second, &["rev-parse", "HEAD"]), second_head);
    app.click("review.rebase");
    wait_until_or(
        &mut app,
        |app| app.find("review.confirm").is_some(),
        review_state,
    );
    app.click("review.confirm");
    // The preview can read the merge before the run ends, which must not outlive the test.
    wait_until_or(
        &mut app,
        |app| {
            app.find(("review.result", 0usize))
                .is_some_and(|row| row.label() == Some("Already merged"))
                && app
                    .find("review.availability")
                    .is_some_and(|a| a.label() != Some("Acceptance in progress"))
        },
        review_state,
    );
    assert_eq!(app.sb.git(&repo, &["rev-parse", "HEAD^"]), reviewed);
    assert_ne!(app.sb.git(&second, &["rev-parse", "HEAD"]), second_head);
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
fn remote_review_keeps_confirmation_until_reconnected_and_sends_once(cx: &mut TestAppContext) {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::Arc;
    use std::time::Duration;

    use detached_core::error::Error;
    use detached_core::sessions::acceptance::Action;
    use futures::channel::mpsc;
    use futures::future::select;
    use futures::{StreamExt, pin_mut};
    use gpui_kit::{Modifiers, Task};
    use kernel::calls::{self, Call, Pipe};
    use kernel::remote::{LinkState, Remote};

    let host = cx.new_app();
    let sb = Sandbox::new();
    let repos = ["api", "web"].map(|name| member(&sb, name, true));
    for (repo, _) in &repos {
        sb.state
            .add_folder(None, repo.display().to_string())
            .unwrap();
    }
    adopt(&sb, &repos.each_ref().map(|(_, tree)| tree.as_path()));
    let before = heads(&sb, "main");
    let topic = heads(&sb, "topic");
    let home = sb.state.get_settings().workspaces[0].id.clone();
    let Sandbox { dir: _host, state } = sb;
    host.update(|cx| kernel::init(Arc::new(state), cx));

    let online = Rc::new(Cell::new(true));
    let feeds = Rc::new(RefCell::new(Vec::<Task<()>>::new()));
    let writes = Rc::new(RefCell::new(Vec::new()));
    let (tx, mut rx) = mpsc::unbounded::<Pipe>();
    let (served, accepted) = (feeds.clone(), writes.clone());
    let _accept = host.update(|cx| {
        kernel::spawn(cx, async move |cx| {
            while let Some(mut downstream) = rx.next().await {
                let accepted = accepted.clone();
                let task = cx.update(|cx| {
                    kernel::spawn(cx, async move |cx| {
                        let Some(frame) = downstream.rx.next().await else {
                            return;
                        };
                        let mut request: serde_json::Value =
                            serde_json::from_slice(&frame[4..]).unwrap();
                        if let Ok(Call::AcceptSession { rows, action, .. }) =
                            serde_json::from_value(request["start"]["call"].take())
                        {
                            accepted.borrow_mut().push((rows, action));
                        }
                        let (mut upstream, pipe) = Pipe::pair();
                        let _handler = cx.update(|cx| calls::serve_local(cx, pipe));
                        upstream.tx.try_send(frame).unwrap();
                        let toward_host = downstream.rx.map(Ok).forward(upstream.tx);
                        let toward_client = upstream.rx.map(Ok).forward(downstream.tx);
                        pin_mut!(toward_host, toward_client);
                        let _ = select(toward_host, toward_client).await;
                    })
                });
                served.borrow_mut().push(task);
            }
        })
    });
    let app = &mut open_app(cx);
    let connected = online.clone();
    let remote = app.update(|_, cx| {
        let remote = Remote::connect(
            "review-host".into(),
            home,
            move || {
                std::future::ready(if connected.get() {
                    open_test_pipe(&tx)
                } else {
                    Err(Error::Other("offline".into()))
                })
            },
            cx,
        );
        detached_app::remote::register_host("Review host".into(), remote.clone(), cx);
        remote
    });
    let state = |app: &mut VisualTestContext| app.update(|_, cx| remote.read(cx).state().clone());
    wait_until(app, |app| state(app) == LinkState::Online);
    app.update(|_, cx| detached_app::remote::switch_to_host(remote.clone(), cx));
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("rail.review");
    assert_availability(app, 2);
    app.click("review.merge");
    let prompt = label(app, "review.confirmation").unwrap();
    assert!(prompt.contains("api (topic → main)"), "{prompt}");
    assert!(prompt.contains("web (topic → main)"), "{prompt}");
    let current_heads = |sb: &Sandbox| {
        repos
            .each_ref()
            .map(|(repo, _)| sb.git(repo, &["rev-parse", "main"]))
    };
    assert_eq!(current_heads(&app.sb), before);

    online.set(false);
    feeds.borrow_mut().clear();
    wait_until(app, |app| {
        state(app) == LinkState::Reconnecting && app.find("shell.linkBanner").is_some()
    });
    let button = app.find("review.confirm").unwrap();
    assert!(button.visible());
    assert_eq!(button.disabled(), Some(true));
    assert_eq!(
        label(app, "review.confirm.offline").as_deref(),
        Some("Connection lost. Reconnect to confirm these repositories.")
    );
    let former_button = button.bounds().center();
    app.click("review.confirm");
    app.press("enter");
    assert_eq!(
        label(app, "review.confirmation").as_deref(),
        Some(prompt.as_str())
    );
    assert!(writes.borrow().is_empty());
    assert_eq!(current_heads(&app.sb), before);

    app.executor().advance_clock(Duration::from_secs(30));
    wait_until(app, |app| {
        state(app) == LinkState::Down && app.find("shell.hostDown").is_some()
    });
    assert!(app.find("review.confirmation").is_none());
    assert!(app.find("review.confirm").is_none());
    app.simulate_click(former_button, Modifiers::none());
    app.press("enter");
    assert!(app.find("shell.hostDown").is_some());
    assert!(writes.borrow().is_empty());
    assert_eq!(current_heads(&app.sb), before);

    online.set(true);
    app.click("shell.hostDown.retry");
    wait_until(app, |app| {
        state(app) == LinkState::Online
            && app
                .find("review.confirm")
                .is_some_and(|button| button.disabled().is_none())
    });
    assert_eq!(
        label(app, "review.confirmation").as_deref(),
        Some(prompt.as_str())
    );
    assert!(app.find("review.confirm.offline").is_none());
    assert!(writes.borrow().is_empty());
    app.click("review.confirm");
    app.press("enter");
    wait_until(app, |app| {
        (0..2usize).all(|i| label(app, ("review.result", i)).as_deref() == Some("Already merged"))
    });
    let writes = writes.borrow();
    assert_eq!(writes.len(), 1);
    assert!(writes[0].1 == Action::Merge);
    let mut targets: Vec<_> = writes[0]
        .0
        .iter()
        .map(|row| row.checkout.as_str())
        .collect();
    targets.sort_unstable();
    let expected = repos.each_ref().map(|(_, tree)| tree.to_str().unwrap());
    assert_eq!(targets, expected);
    assert_eq!(current_heads(&app.sb), topic);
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
    wait_until(app, |app| {
        label(app, ("review.session", 0usize))
            .is_some_and(|first| selected(app).as_deref() == Some(first.as_str()))
    });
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

#[gpui_kit::test]
fn review_layout_stays_stable_with_long_names_narrow_width_and_130_text(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        let (_, api) = member(sb, "very-long-backend-service-repository", true);
        let (_, web) = member(sb, "very-long-frontend-dashboard-repository", true);
        let (_, extra) = member(sb, "extra-service-repository", true);
        adopt_as(
            sb,
            "Very long review session title that must truncate inside the queue card",
            &[&api, &web],
        );
        adopt_as(sb, "Second review session", &[&extra]);
    });
    app.simulate_resize(size(px(1800.), px(900.)));
    app.click("rail.review");
    let target = "Very long review session title that must truncate inside the queue card";
    wait_until(app, |app| {
        (0..2usize).any(|i| label(app, ("review.session", i)).as_deref() == Some(target))
    });
    let target_ix = (0..2usize)
        .find(|&i| label(app, ("review.session", i)).as_deref() == Some(target))
        .unwrap();
    app.click(("review.session", target_ix));
    wait_until(app, |app| {
        app.find("review.merge").is_some()
            && app.find(("review.availability", target_ix)).is_some()
            && app.find("review.diff").is_some()
    });
    assert!(app.find("review.toggleDetails").is_none());

    // Queue card clips inside queue and keeps stable 2-line height across None <-> Some.
    let queue_b = app.find("review.queue").unwrap().bounds();
    let card_loaded = app.find(("review.session", target_ix)).unwrap().bounds();
    assert!(card_loaded.right() <= queue_b.right() + px(1.));
    let card_unloaded = app.update(|w, cx| {
        let ws = kernel::workspace::Workspace::get(cx);
        let scope = ws.scope().clone();
        let set = ws
            .sessions()
            .iter()
            .find(|s| s.name == target)
            .unwrap()
            .clone();
        let preview = kernel::workset::acceptance::preview(cx, scope, &set);
        let saved = preview.update(cx, |p, cx| {
            let v = p.value.take();
            cx.notify();
            v
        });
        w.render_frame(cx);
        assert!(w.try_find(("review.availability", target_ix)).is_none());
        let card = w.find(("review.session", target_ix)).bounds();
        preview.update(cx, |p, cx| {
            p.value = saved;
            cx.notify();
        });
        w.render_frame(cx);
        card
    });
    assert_eq!(card_unloaded.size.height, card_loaded.size.height);
    wait_until(app, |app| app.find("review.diff").is_some());

    let actions_h = app.find("review.actions").unwrap().bounds().size.height;

    // Confirmation keeps stable height and buttons inside detail on one row.
    app.click("review.merge");
    wait_until(app, |app| app.find("review.confirmation").is_some());
    let detail_b = app.find("review.detail").unwrap().bounds();
    let confirm_bar = app.find("review.confirmation").unwrap().bounds();
    let cancel_b = app.find("review.cancel").unwrap().bounds();
    let confirm_b = app.find("review.confirm").unwrap().bounds();
    assert!((confirm_bar.size.height - actions_h).abs() <= px(2.));
    assert!((cancel_b.origin.y - confirm_b.origin.y).abs() <= px(2.));
    assert!(confirm_b.right() <= detail_b.right() + px(1.));
    app.click("review.cancel");
    wait_until(app, |app| app.find("review.actions").is_some());

    // Refresh disables instead of unmounting and keeps diff position stable.
    // Measured in one update: later loads may still move the diff before the refresh.
    let (refresh_disabled, diff_top, diff_top_reloading) = app.update(|w, cx| {
        w.render_frame(cx);
        let diff_top = w.find("review.diff").bounds().origin.y;
        let ws = kernel::workspace::Workspace::get(cx);
        let scope = ws.scope().clone();
        let set = ws
            .sessions()
            .iter()
            .find(|s| s.name == target)
            .unwrap()
            .clone();
        let preview = kernel::workset::acceptance::preview(cx, scope, &set);
        preview.update(cx, |p, cx| p.refresh(cx));
        assert!(preview.read(cx).loading());
        w.render_frame(cx);
        let refresh = w.try_find("review.refresh").and_then(|e| e.disabled());
        let diff_y = w.find("review.diff").bounds().origin.y;
        (refresh, diff_top, diff_y)
    });
    assert_eq!(refresh_disabled, Some(true));
    assert_eq!(diff_top_reloading, diff_top);
    wait_until(app, |app| {
        app.find("review.refresh")
            .is_some_and(|b| b.disabled().is_none())
    });

    // At 1280px + 130% text, center >= 960px yet detail beside queue < detail_min(), so it stacks.
    app.simulate_resize(size(px(1280.), px(800.)));
    wait_until(app, |app| app.find("review.toggleDetails").is_some());
    let queue_narrow = app.find("review.queue").unwrap().bounds();
    let detail_narrow = app.find("review.detail").unwrap().bounds();
    assert!(queue_narrow.bottom() <= detail_narrow.top() + px(2.));

    app.click("review.toggleDetails");
    wait_until(app, |app| app.find("review.table").is_some());
    let table_b = app.find("review.table").unwrap().bounds();
    let base_b = app.find(("review.base", 0usize)).unwrap().bounds();
    let result_b = app.find(("review.result", 0usize)).unwrap().bounds();
    assert!((base_b.origin.y - result_b.origin.y).abs() <= px(4.));
    assert!(result_b.right() <= table_b.right() + px(1.));
    assert!(result_b.size.height < px(36.));

    // One-step shrink narrower than queue width still flips narrow instead of collapsing detail to 0px.
    app.simulate_resize(size(px(1800.), px(900.)));
    wait_until(app, |app| app.find("review.toggleDetails").is_none());
    app.simulate_resize(size(px(340.), px(800.)));
    wait_until(app, |app| app.find("review.toggleDetails").is_some());
    let queue_tiny = app.find("review.queue").unwrap().bounds();
    let detail_tiny = app.find("review.detail").unwrap().bounds();
    assert!(queue_tiny.bottom() <= detail_tiny.top() + px(2.));
}

#[gpui_kit::test]
fn review_actions_and_confirmation_stay_reachable_at_720x480_with_large_text(
    cx: &mut TestAppContext,
) {
    let app = &mut open_app_with(cx, |sb| {
        let (_, r1) = member(sb, "backend-api-service", true);
        let (_, r2) = member(sb, "frontend-dashboard-web", true);
        let (_, r3) = member(sb, "worker-queue-processor", true);
        let (_, r4) = member(sb, "shared-protocol-types", true);
        adopt_as(
            sb,
            "Multi-repo review session for reachability",
            &[&r1, &r2, &r3, &r4],
        );
    });
    app.click("rail.review");
    wait_until(app, |app| app.find("review.merge").is_some());
    // Single-session review hides the queue, so narrow mode triggers at 720x480 with large text.
    compact_large_text(app);
    wait_until(app, |app| app.find("review.toggleDetails").is_some());
    app.click("review.toggleDetails");
    wait_until(app, |app| app.find("review.table").is_some());
    assert_reachable(app, "review.rework");
    assert_reachable(app, "review.merge");

    app.click("review.merge");
    wait_until(app, |app| app.find("review.confirmation").is_some());
    assert_reachable(app, "review.cancel");
    assert_reachable(app, "review.confirm");
}

#[gpui_kit::test]
fn review_hides_single_session_queue_and_compacts_multi_session_rows_with_tooltip(
    cx: &mut TestAppContext,
) {
    let app = &mut open_app_with(cx, |sb| {
        let (_, api) = member(sb, "api", true);
        adopt_as(sb, "Solo", &[&api]);
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("rail.review");
    wait_until(app, |app| app.find("review.merge").is_some());
    assert!(app.find("review.queue").is_none());
    assert!(app.find("review.hint.review.rework").is_some());
    assert!(app.find("review.hint.review.next").is_none());
    assert!(app.find("review.hint.review.skip").is_none());
    assert_eq!(
        label(app, ("review.status", 0usize)).as_deref(),
        Some("Ready for review")
    );
    let page = app.find("review.page").unwrap().bounds();
    let detail = app.find("review.detail").unwrap().bounds();
    assert!(detail.left() <= page.left() + ui::space::MD + px(1.));

    let app = &mut open_app_with(cx, |sb| {
        let (repo, api_a) = member(sb, "api", false);
        sb.commit(&api_a, "shared_module_state.rs", "a\n", "alpha");
        let api_b = sb.path("api-worktree-b");
        sb.git(
            &repo,
            &["worktree", "add", "-qb", "topic-b", api_b.to_str().unwrap()],
        );
        sb.commit(&api_b, "shared_module_state.rs", "b\n", "beta");
        adopt_as(sb, "Alpha", &[&api_a]);
        adopt_as(sb, "Beta", &[&api_b]);
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("rail.review");
    wait_until(app, |app| {
        app.find("review.queue").is_some()
            && app.find(("review.availability", 0usize)).is_some()
            && app.find(("review.overlap", 0usize)).is_some()
    });
    // Whichever loaded first is picked at the start.
    app.click(("review.session", 0usize));
    assert!(app.find("review.hint.review.next").is_some());
    assert!(app.find("review.hint.review.skip").is_some());
    assert_eq!(
        label(app, "review.queue.header").as_deref(),
        Some("Queue · 1 of 2")
    );
    let header = app.find("review.queue.header").unwrap().bounds();
    assert!(
        header.size.height <= px(25.),
        "queue header should stay compact: {:?}",
        header.size.height
    );
    let row = app.find(("review.session", 0usize)).unwrap().bounds();
    let status = app.find(("review.status", 0usize)).unwrap().bounds();
    let avail = app.find(("review.availability", 0usize)).unwrap().bounds();
    let overlap = app.find(("review.overlap", 0usize)).unwrap().bounds();
    assert!(
        row.size.height < px(64.),
        "2-line row too tall: {:?}",
        row.size.height
    );
    assert!(status.bottom() <= avail.top() + px(4.));
    assert!(
        avail.size.width > px(20.),
        "availability should not be starved by overlap pill: {:?}",
        avail.size.width
    );
    assert!(overlap.size.width > px(20.));
    assert!(
        overlap.left() >= avail.right(),
        "overlap pill should follow availability: avail={avail:?} overlap={overlap:?}"
    );

    app.update(|w, cx| w.hover(("review.availability", 0usize), cx));
    settle(app);
    app.executor().advance_clock(Duration::from_secs(1));
    settle(app);
    let row_name = label(app, ("review.session", 0usize)).unwrap();
    let row_avail = label(app, ("review.availability", 0usize)).unwrap();
    app.update(|w, cx| {
        w.render_frame(cx);
        assert!(texts(w).iter().any(|t| {
            t.visible()
                && t.path().contains(&"tooltip-popup".into())
                && t.text().contains(&row_name)
                && t.text().contains(&row_avail)
                && t.text().contains("Overlap: shared_module_state.rs")
        }));
    });
}

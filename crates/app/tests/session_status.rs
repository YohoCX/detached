mod common;

use std::path::Path;
use std::time::Duration;

use common::*;
use detached_core::{api, sessions};
use detached_forge_fake::Status;
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, SharedString, TestAppContext, VisualTestContext};
use kernel::{blocking, invalidate};

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|e| e.label().map(String::from))
}

fn checkout(app: &TestApp, name: &str) -> String {
    let main = app.sb.forge_dir().join(name);
    let path = app.sb.root().join(format!("{name}-feature"));
    app.sb.git(&main, &["switch", "-q", "main"]);
    app.sb.git(
        &main,
        &["worktree", "add", path.to_str().unwrap(), "feature"],
    );
    // The app lists the long path; Windows' temp dir is the 8.3 one (RUNNER~1).
    detached_core::os::canonical(&path)
        .unwrap()
        .display()
        .to_string()
}

fn open_session(app: &mut TestApp, paths: &[String]) {
    let workspace = app.workspace(|w, _| w.id().unwrap().to_string());
    let set = sessions::adopt(&app.sb.state, &workspace, "Feature", paths).unwrap();
    app.update(|_, cx| invalidate::rescan(cx));
    let session = SharedString::from(format!("sessions.row.{}", set.id));
    wait_until(app, |cx| cx.find(session.clone()).is_some());
    app.click(session);
    app.click("room.lens.council");
}

#[gpui_kit::test]
fn a_named_session_reports_partial_status_until_both_repos_are_checked(cx: &mut TestAppContext) {
    let mut session = String::new();
    let mut app = open_app_with(cx, |sb| {
        let trees = ["api", "web"].map(|name| {
            let main = repo(sb, name);
            let path = sb.path(&format!("{name}-work")).display().to_string();
            sb.git(&main, &["worktree", "add", "-b", "topic", &path]);
            path
        });
        let workspace = &sb.state.get_settings().workspaces[0].id;
        session = sessions::adopt(&sb.state, workspace, "Topic", &trees)
            .unwrap()
            .id;
    });
    app.simulate_resize(gpui_kit::size(gpui_kit::px(1400.), gpui_kit::px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session}")));
    wait_until(&mut app, |cx| {
        label(cx, "overview.changeNote").as_deref() == Some("No changes")
            && cx.update(|_, cx| !invalidate::rescanning(cx))
    });
    let path = app.workspace(|w, _| w.session_repos()[1].path.clone());
    let clean = app.repo(&path, |r, cx| {
        let clean = r.status.take().unwrap();
        cx.notify();
        clean
    });
    assert_eq!(
        label(&mut app, "overview.changePending").as_deref(),
        Some("Loading changes… · 1/2 checked")
    );
    assert!(app.find("overview.changeNote").is_none());
    app.repo(&path, |r, cx| {
        r.status = Some(Err("Cannot read index".into()));
        cx.notify();
    });
    assert_eq!(
        label(&mut app, "overview.changeUnavailable").as_deref(),
        Some("Some changes are unavailable · 1/2 checked")
    );
    assert!(app.find("overview.changeNote").is_none());
    app.click("rail.review");
    assert_eq!(
        label(&mut app, ("review.status", 0usize)).as_deref(),
        Some("1/2 checked")
    );
    app.repo(&path, |r, cx| {
        r.status = Some(clean);
        cx.notify();
    });
    wait_until(&mut app, |cx| {
        label(cx, ("review.status", 0usize)).as_deref() == Some("clean")
    });
}

#[gpui_kit::test]
fn named_overview_shows_each_checkout_and_creates_an_mr_for_the_clicked_repo(
    cx: &mut TestAppContext,
) {
    let (mut app, forge, mut seed) = open_forge(cx);
    seed.projects[0].mrs[0].draft = true;
    seed.projects[1].mrs.clear();
    seed.projects[1].pipelines[0].status = Status::Failed;
    forge.reset(seed);

    let paths = ["gitlab", "github"].map(|name| {
        let main = app.sb.forge_dir().join(name);
        let path = checkout(&app, name);
        let base = app.sb.commit(&main, "base.txt", "base\n", "Advance base");
        app.sb
            .git(&main, &["update-ref", "refs/remotes/origin/main", &base]);
        app.sb
            .commit(Path::new(&path), "local.txt", "local\n", "Local work");
        path
    });
    open_session(&mut app, &paths);
    assert_eq!(
        label(&mut app, "overview.repositories").as_deref(),
        Some("Repositories")
    );

    let index = |app: &mut TestApp, path: &str| {
        app.workspace(|w, _| {
            w.session_repos()
                .iter()
                .position(|r| r.path == path)
                .unwrap()
        })
    };
    let [gitlab, github] = paths.each_ref().map(|path| index(&mut app, path));
    for (ix, name, pipeline) in [
        (gitlab, "gitlab", "Pipeline #100 · success"),
        (github, "github", "Pipeline #200 · failed"),
    ] {
        wait_until(&mut app, |cx| {
            label(cx, ("overview.repo.base", ix)).as_deref() == Some("Base origin/HEAD · ↑2 ↓1")
                && label(cx, ("overview.repo.pipeline", ix)).as_deref() == Some(pipeline)
        });
        assert_eq!(
            label(&mut app, ("overview.repo.name", ix)).as_deref(),
            Some(name)
        );
        assert_eq!(
            label(&mut app, ("overview.repo.branch", ix)).as_deref(),
            Some("feature")
        );
        assert_eq!(
            label(&mut app, ("overview.repo.upstream", ix)).as_deref(),
            Some("Upstream origin/feature · ↑1 ↓0")
        );
    }
    wait_until(&mut app, |cx| {
        label(cx, ("overview.repo.mr", gitlab)).as_deref() == Some("!1 · Draft · Add feature")
            && label(cx, ("overview.repo.createMr", github)).as_deref() == Some("Create MR")
    });
    assert!(app.find(("overview.repo.createMr", gitlab)).is_none());

    app.workspace(|w, cx| w.set_current(Some(paths[0].clone()), cx));
    let main = app.sb.forge_dir().join("github");
    let newer = app
        .sb
        .commit(&main, "new-base.txt", "new\n", "Advance origin");
    app.sb
        .git(&main, &["update-ref", "refs/remotes/origin/main", &newer]);
    app.sb.commit(
        Path::new(&paths[1]),
        "more.txt",
        "more\n",
        "More local work",
    );
    app.update(|_, cx| invalidate::status(cx, &paths[1]).detach());
    wait_until(&mut app, |cx| {
        label(cx, ("overview.repo.base", github)).as_deref() == Some("Base origin/HEAD · ↑3 ↓1")
            && label(cx, ("overview.repo.upstream", github)).as_deref()
                == Some("Upstream origin/feature · ↑2 ↓0")
            && label(cx, ("overview.repo.createMr", github)).is_some()
    });
    app.click(("overview.repo.createMr", github));
    wait_until(&mut app, |cx| {
        label(cx, "mr.from").as_deref() == Some("owner/app:feature into owner/app")
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(paths[1].clone())
    );

    app.press("escape");
    app.sb
        .git(Path::new(&paths[1]), &["switch", "-qc", "other"]);
    app.update(|_, cx| invalidate::status(cx, &paths[1]).detach());
    wait_until(&mut app, |cx| {
        label(cx, ("overview.repo.branch", github)).as_deref() == Some("other")
    });
    assert_eq!(
        label(&mut app, ("overview.repo.branch", gitlab)).as_deref(),
        Some("feature")
    );
}

#[gpui_kit::test]
fn changing_the_mr_remote_updates_the_overview_link_and_reopened_page(cx: &mut TestAppContext) {
    let (mut app, forge, mut seed) = open_forge(cx);
    let mut parent = seed.projects[0].clone();
    parent.path = "group/parent".into();
    parent.mrs[0].source = Some(seed.projects[0].path.clone());
    parent.mrs[0].title = "Parent feature".into();
    seed.projects.push(parent);
    forge.reset(seed);
    let path = checkout(&app, "gitlab");
    app.sb.git(
        Path::new(&path),
        &[
            "remote",
            "add",
            "parent",
            &format!("{}/group/parent.git", forge.gitlab()),
        ],
    );
    open_session(&mut app, std::slice::from_ref(&path));

    let row = ("overview.repo.mr", 0usize);
    wait_until(&mut app, |cx| {
        label(cx, row).as_deref() == Some("!1 · Open · Add feature")
    });
    app.click(row);
    assert_eq!(
        app.workspace(|w, _| w.shown().cloned()),
        Some(kernel::doc::Doc::Mr {
            repo: path.clone(),
            number: 1
        })
    );
    wait_until(&mut app, |cx| {
        label(cx, "mr.title").as_deref() == Some("Add feature")
    });
    app.click("doc.session-overview");

    let set_remote = |app: &mut TestApp, remote: Option<&'static str>| {
        let repo = path.clone();
        app.update(|_, cx| {
            let core = kernel::core(cx).clone();
            blocking::run(cx, move || {
                api::set_mr_remote(&core, repo, remote.map(String::from)).unwrap()
            })
            .detach()
        });
        wait_until(app, |cx| {
            cx.settings(|s| s.mr_remotes.get(&path).map(String::as_str) == remote)
        });
    };
    set_remote(&mut app, Some("parent"));
    assert_ne!(
        label(&mut app, row).as_deref(),
        Some("!1 · Open · Add feature")
    );
    wait_until(&mut app, |cx| {
        label(cx, row).as_deref() == Some("!1 · Open · Parent feature")
    });
    app.click(row);
    wait_until(&mut app, |cx| {
        label(cx, "mr.title").as_deref() == Some("Parent feature")
    });

    app.workspace(|w, cx| w.set_current(Some(path.clone()), cx));
    open_tab(&mut app, "tool.MRs");
    let shows = |cx: &mut VisualTestContext, title: &str| {
        label(cx, ("mr", 1u64)).is_some_and(|s| s.contains(title))
    };
    wait_until(&mut app, |cx| shows(cx, "Parent feature"));
    set_remote(&mut app, None);
    wait_until(&mut app, |cx| shows(cx, "Add feature"));
}

#[gpui_kit::test]
fn the_base_label_keeps_the_creation_error_when_the_ref_is_restored(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge(cx);
    let path = checkout(&app, "gitlab");
    let main = app.sb.forge_dir().join("gitlab");
    app.sb
        .git(&main, &["update-ref", "-d", "refs/remotes/origin/main"]);
    open_session(&mut app, std::slice::from_ref(&path));

    let base = ("overview.repo.base", 0usize);
    let unavailable = |cx: &mut VisualTestContext| {
        label(cx, base).as_deref() == Some("Base origin/HEAD · comparison unavailable")
    };
    wait_until(&mut app, unavailable);
    app.sb
        .git(&main, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    app.sb
        .commit(Path::new(&path), "work.txt", "work\n", "Local work");
    app.update(|_, cx| invalidate::status(cx, &path).detach());
    wait_until(&mut app, |cx| {
        unavailable(cx)
            && label(cx, ("overview.repo.upstream", 0usize)).as_deref()
                == Some("Upstream origin/feature · ↑1 ↓0")
    });
    app.update(|w, cx| w.hover(base, cx));
    settle(&app);
    app.executor().advance_clock(Duration::from_millis(500));
    settle(&app);
    wait_until(&mut app, |cx| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            texts(w)
                .iter()
                .any(|t| t.visible() && t.text().contains("Needed a single revision"))
        })
    });
}

#[gpui_kit::test]
fn a_failed_forge_refresh_keeps_the_failed_badge_until_fresh_success(cx: &mut TestAppContext) {
    let (mut app, forge, mut seed) = open_forge(cx);
    seed.projects[0].pipelines[0].status = Status::Failed;
    forge.reset(seed.clone());
    let path = checkout(&app, "gitlab");
    open_session(&mut app, std::slice::from_ref(&path));
    app.workspace(|w, cx| w.set_current(Some(path.clone()), cx));

    let mr = ("overview.repo.mr", 0usize);
    let pipeline = ("overview.repo.pipeline", 0usize);
    wait_until(&mut app, |cx| {
        label(cx, mr).is_some()
            && label(cx, pipeline).as_deref() == Some("Pipeline #100 · failed")
            && label(cx, "pipeline.badge").is_some()
    });
    let (current_mr, pipelines) = app.update(|_, cx| {
        let scope = kernel::workspace::Workspace::get(cx).scope().clone();
        (
            kernel::forge::current_mr(cx, scope, &path, "feature\0origin/feature"),
            kernel::forge::loaded_pipelines(cx, &path).unwrap(),
        )
    });
    let loaded_at = |app: &mut VisualTestContext| {
        app.update(|_, cx| {
            let (mr, pipelines) = (current_mr.read(cx), pipelines.read(cx));
            if mr.loading() || pipelines.loading() {
                return None;
            }
            mr.at.zip(pipelines.at)
        })
    };
    wait_until(&mut app, |app| loaded_at(app).is_some());
    let (mr_at, pipeline_at) = loaded_at(&mut app).unwrap();
    // The title bar can load pipelines for the main checkout during boot.
    forge.reset(seed.clone());
    app.executor().advance_clock(Duration::from_secs(30));
    app.update(|_, cx| invalidate::activated(cx));
    wait_until(&mut app, |app| {
        loaded_at(app).is_some_and(|(mr, pipeline)| mr > mr_at && pipeline > pipeline_at)
    });
    assert_eq!(
        forge
            .requests()
            .iter()
            .filter(|r| r.path == "/gitlab/api/v4/projects/group/app/pipelines")
            .count(),
        1
    );

    let core = app.update(|_, cx| kernel::core(cx).clone());
    let account = api::list_accounts(&core)
        .unwrap()
        .into_iter()
        .find(|a| a.label == "Fake GitLab")
        .unwrap();
    let token = core.tokens.get(&account.id).unwrap().unwrap();
    core.tokens.delete(&account.id).unwrap();
    app.executor().advance_clock(Duration::from_secs(30));
    app.update(|_, cx| invalidate::activated(cx));
    wait_until(&mut app, |cx| {
        label(cx, ("overview.repo.mrError", 0usize)).as_deref()
            == Some("MR: No token stored for Fake GitLab")
            && label(cx, ("overview.repo.pipelineError", 0usize)).as_deref()
                == Some("Pipeline: No token stored for Fake GitLab")
    });
    assert!(app.find(mr).is_none());
    assert!(app.find(("overview.repo.createMr", 0usize)).is_none());
    assert!(app.find(pipeline).is_none());
    assert!(app.find("mr.chip").is_none());
    let badge = app
        .find("pipeline.badge")
        .expect("last known failed pipeline");
    assert!(badge.label().unwrap().contains("failed · stale"));
    assert!(
        badge
            .description()
            .unwrap()
            .contains("Could not refresh: No token stored for Fake GitLab")
    );

    core.tokens.set(&account.id, &token).unwrap();
    seed.projects[0].pipelines[0].status = Status::Success;
    forge.reset(seed);
    app.executor().advance_clock(Duration::from_secs(30));
    app.update(|_, cx| invalidate::activated(cx));
    wait_until(&mut app, |cx| {
        label(cx, pipeline).as_deref() == Some("Pipeline #100 · success")
            && label(cx, "pipeline.badge").as_deref() == Some("✓success")
    });
}

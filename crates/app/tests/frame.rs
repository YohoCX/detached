use std::path::PathBuf;
use std::time::Duration;

use crate::common::*;
use detached_app::keymap;
use detached_core::api;
use detached_core::types::{FileChange, VerifyResult};
use detached_forge_fake::Seed;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, TestAppContext, VisualTestContext, px, size};
use kernel::invalidate;
use kernel::repo::Repo;

/// Whether the toggle `id` is on; None when it is not drawn.
fn on(cx: &mut VisualTestContext, id: &'static str) -> Option<bool> {
    cx.find(id).and_then(|e| e.checked())
}

#[gpui_kit::test]
fn history_is_a_page_beside_the_menu(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| drop(repo(sb, "api")));
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("page.history");
    app.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.within("shell.page").find("history.page").visible());
        assert!(w.find("page.history").selected() == Some(true));
        assert!(w.find("rail").visible());
        assert!(w.try_find("mission.page").is_none());
    });
    open_all(app);
    assert!(app.find("history.page").is_none());
    assert_eq!(app.find("page.history").unwrap().selected(), Some(false));
}

#[gpui_kit::test]
fn keymap_json_rebinds_and_unbinds_chords(cx: &mut TestAppContext) {
    let keymap = r#"{"panel.log": "Cmd+Shift+L", "panel.project": ""}"#;
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        std::fs::write(sb.state.config_dir.join("keymap.json"), keymap).unwrap()
    });
    cx.press("secondary-9");
    assert_eq!(on(cx, "doc.log"), None, "the default chord is free");
    cx.press("secondary-shift-l");
    assert_eq!(on(cx, "doc.log"), Some(true));
    cx.press("secondary-1");
    assert!(cx.find("files.tabs").is_none(), "the chord is unbound");
}

fn names(cx: &mut VisualTestContext) -> Vec<String> {
    cx.workspace(|w, cx| w.view(cx).repos().iter().map(|r| r.name.clone()).collect())
}

#[gpui_kit::test]
fn sandbox_repos_show_in_the_workspace(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "app");
    });
    assert_eq!(names(cx), ["app"]);
    let branch = cx.update(|_, cx| Repo::current(cx)?.status()?.branch.clone());
    assert_eq!(branch.as_deref(), Some("main"));

    repo(&cx.sb, "lib");
    cx.update(|_, cx| invalidate::rescan(cx));
    wait_until(cx, |cx| names(cx) == ["app", "lib"]);
}

#[gpui_kit::test]
fn the_apps_accounts_reach_the_fake_forge(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let user = "tester".to_string();
    let seed = Seed {
        user: user.clone(),
        projects: vec![],
    };
    let forge = forge(&cx.sb, seed);
    let core = cx.update(|_, cx| kernel::core(cx).clone());
    let accounts = api::list_accounts(&core).unwrap();
    assert_eq!(accounts.len(), 2);
    let ok = VerifyResult::Ok { user };
    for a in accounts {
        assert_eq!(api::verify_account(&core, &a.id).unwrap(), ok);
    }
    let paths: Vec<_> = forge.requests().into_iter().map(|r| r.path).collect();
    assert_eq!(paths, ["/gitlab/api/v4/user", "/ghe/api/v3/user"]);
}

#[gpui_kit::test]
#[should_panic(expected = "wait_until timed out after 30s")]
fn wait_until_gives_up_after_30_s(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    wait_until(cx, |cx| {
        cx.executor().advance_clock(Duration::from_secs(30));
        false
    });
}

#[gpui_kit::test]
fn the_e2e_layout_lists_its_repos_with_their_branch_state(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let sb = &cx.sb;
    let path = |p: PathBuf| p.display().to_string();
    let [app, wt, api, web, lib] =
        ["app", "app-wt", "group/api", "group/web", "lib"].map(|n| path(sb.repo(n)));
    let solo = path(sb.solo());
    let branches = sb.git(&sb.repo("app"), &["branch", "--format=%(refname:short)"]);
    assert_eq!(branches, "main\nother\nspike\nwt");
    assert_eq!(sb.git(&sb.solo(), &["ls-files"]).lines().count(), 46);

    let repos = cx.workspace(|w, cx| w.view(cx).repos().to_vec());
    let paths: Vec<_> = repos.iter().map(|r| &r.path).collect();
    assert_eq!(paths, [&solo, &app, &wt, &api, &web, &lib]);
    // Windows: names hold `\` and the worktree's link is unchecked (docs/TECHDEBT.md).
    if cfg!(unix) {
        let names: Vec<_> = repos.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(
            names,
            ["solo", "app", "app-wt", "group/api", "group/web", "lib"]
        );
        assert_eq!(repos[2].worktree_of.as_ref(), Some(&app));
    }
    let mut status = |p: &str| {
        cx.update(|_, cx| Repo::get(cx, p)?.status().cloned())
            .unwrap()
    };
    let (a, w, l, m) = (status(&api), status(&web), status(&lib), status(&app));
    assert_eq!(
        (a.branch.as_deref(), a.ahead, a.behind),
        (Some("main"), 0, 1)
    );
    assert_eq!(
        (w.branch.as_deref(), w.ahead, w.behind),
        (Some("main"), 1, 1)
    );
    assert_eq!((l.branch.as_deref(), l.upstream), (Some("feature"), None));
    let change = |c: &FileChange| (c.path.clone(), c.orig_path.clone(), c.index, c.worktree);
    let renamed = ("src/new.ts".into(), Some("src/old.ts".into()), 'R', '.');
    let modified = ("README.md".into(), None, '.', 'M');
    let untracked = ("notes.txt".into(), None, '?', '?');
    let changes: Vec<_> = m.changes.iter().map(change).collect();
    assert_eq!(changes, [modified, renamed, untracked]);
}

#[gpui_kit::test]
fn open_forge_seeds_the_fake_from_the_forge_repos(cx: &mut TestAppContext) {
    let (mut app, forge, seed) = open_forge(cx);
    let cx = &mut app;
    assert_eq!(names(cx), ["github", "gitlab"]);
    let core = cx.update(|_, cx| kernel::core(cx).clone());
    let mounts = [
        ("gitlab", forge.gitlab(), "group/app/-"),
        ("github", forge.ghe(), "owner/app"),
    ];
    for ((dir, base, project), p) in mounts.into_iter().zip(&seed.projects) {
        let repo = cx.sb.forge_dir().join(dir);
        let mr = &p.mrs[0];
        assert_eq!(cx.sb.git(&repo, &["rev-parse", "@{u}"]), mr.head_sha);
        assert_eq!(cx.sb.git(&repo, &["rev-parse", "origin/main"]), mr.base_sha);
        assert_eq!(p.pipelines[0].sha, mr.head_sha);
        let url = api::commit_url(&core, &repo.display().to_string(), &mr.head_sha).unwrap();
        assert_eq!(
            url,
            Some(format!("{base}/{project}/commit/{}", mr.head_sha))
        );
    }
}

/// The panic hook's reports, in the config dir the app boots from.
#[gpui_kit::test]
fn a_crash_report_newer_than_the_last_noticed_raises_a_notice_once(cx: &mut TestAppContext) {
    let (seen, new) = (
        "2026-01-01T00-00-00.000Z.txt",
        "2026-01-02T00-00-00.000Z.txt",
    );
    let mut app = open_app_with(cx, |sb| {
        let dir = &sb.state.config_dir;
        write(&dir.join("crashes"), [(seen, "old"), (new, "new")]);
        let ui = format!(r#"{{"crash.seen": "{seen}"}}"#);
        std::fs::write(dir.join("ui.json"), ui).unwrap();
    });
    let file = app.sb.state.config_dir.join("crashes").join(new);
    let cx = &mut app.cx;
    wait_until(cx, |cx| cx.activity(|s, _| !s.notices.is_empty()));
    let n = cx.activity(|s, _| s.notices[0].clone());
    assert_eq!(n.title, "Detached hit an error in its last run");
    assert_eq!(n.open, Some(file));
    let open = cx.update(|w, cx| {
        w.render_frame(cx);
        w.within(("notice", n.id as usize)).try_find("open")
    });
    assert!(open.is_some(), "an Open button");

    let again = cx.update(|_, cx| kernel::crash::check(cx));
    cx.foreground_executor().block_test(again);
    settle(cx);
    assert_eq!(cx.activity(|s, _| s.notices.len()), 1, "noticed once");
}

#[gpui_kit::test]
fn a_notice_stands_over_the_foot_of_the_panel(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| drop(repo(sb, "api")));
    open_all(cx);
    wait_until(cx, |cx| cx.find("mission.foot").is_some());
    cx.activity(|s, cx| s.say("Fetched", false, cx));
    settle(cx);
    let id = cx.activity(|s, _| s.notices[0].id as usize);
    let card = cx.find(("notice", id)).unwrap().bounds();
    assert!(card.bottom() <= cx.find("mission.foot").unwrap().bounds().top());
}

#[gpui_kit::test]
fn an_error_lands_in_the_log_and_moves_nothing(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let page = cx.find("shell.page").unwrap().bounds();
    cx.activity(|s, cx| s.say("Boom", true, cx));
    settle(cx);
    assert_eq!(cx.find("shell.page").unwrap().bounds(), page);
    let card = cx.find("notices").unwrap().bounds();
    assert!(card.left() > page.center().x && card.top() > page.center().y);

    cx.update(|_, cx| detached_app::settings::open(cx, "updates"));
    wait_until(cx, |cx| cx.find("settings.log.open").is_some());
    cx.click("settings.log.open");
    wait_until(cx, |cx| cx.find("settings.log.sheet").is_some());
    assert_eq!(
        label(cx, ("settings.log.row", 0usize)).as_deref(),
        Some("Boom"),
        "kept in the log"
    );
}

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|e| e.label().map(String::from))
}

#[gpui_kit::test]
fn the_line_over_the_window_and_the_menu_s_foot_and_jobs_fit_at_130_percent(
    cx: &mut TestAppContext,
) {
    use kernel::activity::Op;

    let long_ws = "Very Long Workspace Name That Would Overflow A Narrow Title Bar";
    let long_repo = "very-long-repository-name-for-status-bar-overflow-testing";
    let app = &mut open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        sb.state.save_workspace(long_ws.into(), Some(ws)).unwrap();
        repo(sb, long_repo);
    });
    app.simulate_resize(size(px(1200.), px(700.)));

    let menu = app.find("rail").unwrap().bounds();
    let top = app.find("workspaces").unwrap().bounds();
    let new = app.find("menu.new").unwrap().bounds();
    assert!(top.right() <= app.find("menu.search").unwrap().bounds().left());
    assert!((top.center().y - new.center().y).abs() < px(2.));
    assert!(top.bottom() <= menu.top() && new.right() <= px(1200.));
    let machine = app.find("menu.machine").unwrap().bounds();
    let settings = app.find("rail.settings").unwrap().bounds();
    assert!((machine.center().y - settings.center().y).abs() < px(2.));
    assert!(machine.right() <= settings.left());
    assert!(settings.right() <= menu.right());

    let repo_path = app.workspace(|w, cx| w.view(cx).repos()[0].path.clone());
    app.activity(|a, cx| {
        a.ops.push(Op {
            id: 101,
            tag: None,
            repo: repo_path.clone(),
            label: "Fetching".into(),
            line: "Counting objects: 100% (999/999), very long progress line".into(),
            recent: vec![],
        });
        a.ops.push(Op {
            id: 102,
            tag: None,
            repo: repo_path.clone(),
            label: "Pulling".into(),
            line: String::new(),
            recent: vec![],
        });
        cx.notify();
    });
    settle(app);
    let more = |app: &mut VisualTestContext| {
        app.update(|w, _| {
            gpui_kit::base::test_support::texts(w)
                .iter()
                .any(|t| t.text() == "+1 more" && t.visible())
        })
    };
    assert!(more(app));
    assert!(app.find(("op.cancel", 101usize)).is_some());
    assert!(app.find(("op.cancel", 102usize)).is_none());

    let bar_b = app.find(("op", 101usize)).unwrap().bounds();
    assert!(bar_b.left() >= menu.left() && bar_b.right() <= menu.right());
    assert!(bar_b.bottom() <= settings.top());
    assert!(app.find(("op.cancel", 101usize)).unwrap().visible());
}

#[gpui_kit::test]
fn first_frame_renders_while_env_detection_is_still_running(cx: &mut TestAppContext) {
    use std::sync::{Arc, mpsc};

    use detached_app::{actions, shell};
    use detached_core::settings::Settings;
    use detached_core::state::AppState;
    use kernel::ui_state;
    use kernel::workspace::Workspace;

    let sb = Sandbox::new();
    let folder = sb.path("repos");
    std::fs::create_dir(&folder).unwrap();
    api::add_folder(&sb.state, None, folder.display().to_string()).unwrap();
    repo(&sb, "api");
    let dir = sb.state.config_dir.clone();
    let detected = sb.state.env();
    let process_env = detached_core::env::Env::from_process(None);
    let core = Arc::new(AppState::new(
        dir.clone(),
        Settings::load(&dir),
        process_env,
        sb.state.tokens.clone(),
    ));
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let limit = detached_core::testutil::scaled(Duration::from_secs(10));
    let (ui, _) = ui_state::load(&dir);
    cx.executor().allow_parking();
    let keys = cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
        cx.set_app_identity("com.w-devs.detached", "Detached");
        actions::init(cx);
        ui_state::install(ui, cx);
        kernel::init_with_env(
            core.clone(),
            move |_| {
                let _ = started_tx.send(());
                let _ = release_rx.recv();
                detected
            },
            cx,
        );
        let keys = keymap::load(core.clone(), cx);
        detached_app::register(cx);
        keys
    });
    cx.foreground_executor().block_test(keys);
    started_rx.recv_timeout(limit).unwrap();

    let window = cx.update(shell::open).expect("the window opens");
    let mut cx = VisualTestContext::from_window(window, cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("shell.page").visible());
        assert!(w.find("menu.new").visible());
        assert!(kernel::core(cx).env_pending());
        assert!(
            Workspace::get(cx)
                .repos()
                .iter()
                .all(|r| Repo::get(cx, &r.path).is_none_or(|r| r.status.is_none()))
        );
    });

    release_tx.send(()).unwrap();
    wait_until(&mut cx, |cx| {
        cx.update(|_, cx| {
            let w = Workspace::get(cx);
            !kernel::core(cx).env_pending()
                && w.repos().len() == 1
                && w.repos()
                    .iter()
                    .all(|r| Repo::get(cx, &r.path).is_some_and(|r| r.status.is_some()))
        })
    });
}

#[gpui_kit::test]
fn a_page_behind_more_is_kept_in_the_menu_and_goes_back(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    assert!(app.find("page.docs").is_none());
    app.click("menu.more");
    let turn = |app: &mut VisualTestContext| {
        app.update(|w, cx| w.right_click("page.docs", cx));
        settle(app);
        let word = app.find("keep").unwrap().label().map(String::from);
        app.click("keep");
        word.unwrap()
    };
    assert_eq!(turn(app), "Keep in the menu");
    app.click("menu.more");
    assert!(app.find("page.docs").is_some());
    assert!(app.find("page.pipelines").is_none());
    assert_eq!(turn(app), "Move to More");
    assert!(app.find("page.docs").is_none());
}

#[gpui_kit::test]
fn less_folds_the_menu_and_keeps_only_the_open_page(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    let word = |app: &mut VisualTestContext| {
        let more = app.find("menu.more").unwrap();
        more.label().map(String::from).unwrap()
    };
    app.click("menu.more");
    app.click("page.docs");
    assert_eq!(word(app), "Less");
    app.click("menu.more");
    assert_eq!(word(app), "More");
    assert!(app.find("page.docs").is_some());
    assert!(app.find("page.pipelines").is_none());
    app.click("page.today");
    assert!(app.find("page.docs").is_none());
}

use std::path::PathBuf;
use std::time::Duration;

use crate::common::*;
use detached_app::keymap;
use detached_core::api;
use detached_core::types::{FileChange, VerifyResult};
use detached_forge_fake::Seed;
use gpui_kit::base::test_support::{TextSnapshot, texts};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, TestAppContext, VisualTestContext, px, size};
use kernel::invalidate;
use kernel::repo::Repo;

/// Whether the toggle `id` is on; None when it is not drawn.
fn on(cx: &mut VisualTestContext, id: &'static str) -> Option<bool> {
    cx.find(id).and_then(|e| e.checked())
}

#[gpui_kit::test]
fn archive_uses_the_live_center_and_keeps_the_shell(cx: &mut TestAppContext) {
    use kernel::doc::Doc;

    let app = &mut open_app_with(cx, |sb| drop(repo(sb, "api")));
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("sessions.archive");
    app.update(|w, cx| {
        w.render_frame(cx);
        let center = w.within("shell.center");
        assert!(center.find("sessions.archive.page").visible());
        assert!(center.find("archive.tab").checked() == Some(true));
        assert!(w.find("sessions.archive").selected() == Some(true));
        for id in [
            "shell.rail",
            "session.explorer",
            "sync.pull",
            "rail.settings",
        ] {
            assert!(w.find(id).visible(), "{id}");
        }
        for id in [
            "zone.left",
            "zone.right",
            "zone.bottom",
            "top.chat",
            "switcher",
            "zone.left.pane",
            "zone.right.pane",
            "zone.bottom.pane",
        ] {
            assert!(w.try_find(id).is_none(), "{id}");
        }
    });
    assert_eq!(
        app.workspace(|w, _| w.shown().cloned()),
        Some(Doc::SessionArchive)
    );
    assert_eq!(app.workspace(|w, _| w.session_repos().len()), 1);
    app.click("doc.session-overview");
    assert_eq!(on(app, "sessions.archive"), Some(false));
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
    cx.click("tree.changes");
    assert_eq!(on(cx, "tree.changes"), Some(true));
    cx.press("secondary-1");
    assert_eq!(
        on(cx, "tree.changes"),
        Some(true),
        "the unbound chord leaves Changes open"
    );
}

fn names(cx: &mut VisualTestContext) -> Vec<String> {
    cx.workspace(|w, _| w.repos().iter().map(|r| r.name.clone()).collect())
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

    let repos = cx.workspace(|w, _| w.repos().to_vec());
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

#[gpui_kit::test]
fn cmd_2_folds_the_sessions_list(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let folding = |cx: &mut VisualTestContext| {
        cx.find("sessions.fold")
            .unwrap()
            .label()
            .unwrap()
            .to_string()
    };
    let bounds = |cx: &mut VisualTestContext| cx.find("sessions.fold").unwrap().bounds();
    let open = |cx: &mut VisualTestContext| cx.find("sessions").is_some();
    let fold = bounds(cx);
    assert_eq!(folding(cx), "Hide sessions");
    assert_fold_tip(cx, "sessions.fold", "Hide sessions", "panel.sessions");
    assert!(open(cx));
    cx.press("secondary-2");
    assert_eq!(folding(cx), "Show sessions");
    assert!(!open(cx));
    assert!(cx.find("shell.rail").is_some());
    assert_fold_tip(cx, "sessions.fold", "Show sessions", "panel.sessions");
    cx.press("secondary-2");
    assert_eq!(folding(cx), "Hide sessions");
    assert!(open(cx));
    assert_eq!(bounds(cx), fold);
}

fn reveal(cx: &mut VisualTestContext, ix: usize) {
    cx.update(|w, cx| w.hover(("overview.repository", ix), cx));
    settle(cx);
}

fn assert_fold_tip(cx: &mut VisualTestContext, id: &'static str, title: &str, action: &str) {
    cx.update(|w, cx| w.hover(id, cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        let chord = keymap::chord_for(action, cx);
        assert!(!chord.is_empty());
        assert!(
            texts(w).iter().any(|t| {
                t.visible()
                    && t.path().contains(&"tooltip-popup".into())
                    && t.text().starts_with(title)
                    && t.text().contains(&chord)
            }),
            "missing tooltip for {title} with {chord}"
        );
    });
}

#[gpui_kit::test]
fn the_explorer_fold_tooltip_shows_the_configured_chord(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let keymap = r#"{"panel.project":"Cmd+Shift+1","panel.changes":"Cmd+Shift+0"}"#;
        std::fs::write(sb.state.config_dir.join("keymap.json"), keymap).unwrap();
    });
    cx.click("sessions.row.main");
    assert_fold_tip(cx, "explorer.fold", "Hide files", "panel.project");
    cx.click("explorer.fold");
    assert_fold_tip(cx, "explorer.fold", "Show files", "panel.project");
    cx.click("explorer.fold");
    cx.click("tree.changes");
    cx.click("explorer.fold");
    assert_eq!(
        cx.find("explorer.fold")
            .and_then(|e| e.label().map(String::from))
            .as_deref(),
        Some("Show changes")
    );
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
fn an_error_lands_in_events_and_its_message_goes_after_10_s(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let label = |cx: &mut VisualTestContext, id: &'static str| {
        cx.find(id).and_then(|e| e.label().map(String::from))
    };
    assert!(
        cx.find("status.bar").is_none(),
        "empty status bar collapses"
    );
    let initial_page = cx.find("overview.page").unwrap().bounds();
    cx.activity(|s, cx| s.say("Boom", true, cx));
    assert!(cx.find("status.events").is_none());
    assert!(
        label(cx, "title.rightRail").is_some_and(|l| l.contains("1 unread")),
        "unread indicator moves onto title.rightRail"
    );
    let center = cx.find("shell.center").unwrap().bounds();
    let status = cx.find("status.bar").unwrap().bounds();
    assert_eq!(
        cx.find("overview.page").unwrap().bounds(),
        initial_page,
        "the status does not shift layout"
    );
    assert!(status.bottom() <= center.top(), "in the title bar");
    cx.executor().advance_clock(Duration::from_secs(11));
    settle(cx);
    assert!(cx.find("status.message").is_none(), "gone after 10 s");
    assert!(cx.find("status.bar").is_none(), "nothing left to say");

    open_tab(cx, "bottom.Events");
    assert_eq!(on(cx, "bottom.Events"), Some(true));
    let row = cx
        .find(("events.row", 0usize))
        .and_then(|e| e.label().map(String::from));
    assert_eq!(row.as_deref(), Some("Boom"), "kept in Events");
    assert!(
        label(cx, "title.rightRail").is_some_and(|l| !l.contains("unread")),
        "read"
    );
    cx.click("events.clear");
    assert!(cx.find("status.bar").is_none());
}

#[gpui_kit::test]
fn the_overview_opens_branches_for_its_repository_beside_a_status_message(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    cx.click("sessions.row.main");
    let api = cx.sb.repo("group/api").display().to_string();
    let solo = cx.sb.solo().display().to_string();
    let name = cx.workspace(|w, cx| {
        w.set_current(Some(solo.clone()), cx);
        w.name_of(&api).to_string()
    });
    let (ix, _) = (0usize..)
        .map_while(|i| cx.find(("overview.repository", i)).map(|row| (i, row)))
        .find(|(_, row)| row.label() == Some(name.as_str()))
        .expect("the Overview lists the repository");
    for (id, title) in [
        ("overview.pull", "Preview pull"),
        ("overview.switch", "Switch branch"),
        ("overview.log", "Open repository log"),
    ] {
        assert_eq!(label(cx, (id, ix)).as_deref(), Some(title));
        assert!(painted(cx, title).is_none());
        reveal(cx, ix);
        cx.update(|w, cx| w.hover((id, ix), cx));
        settle(cx);
        cx.executor().advance_clock(Duration::from_millis(500));
        settle(cx);
        assert!(painted(cx, title).is_some(), "missing {title} tooltip");
    }
    cx.activity(|s, cx| s.say("Fetched", false, cx));
    assert!(
        cx.find("status.message")
            .is_some_and(|message| message.visible())
    );
    reveal(cx, ix);
    cx.click(("overview.switch", ix));
    assert!(cx.find("branches.picker").is_some());
    assert_eq!(
        cx.find("branches.repo").unwrap().label(),
        Some(name.as_str())
    );
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(solo)
    );
}

#[gpui_kit::test]
fn checkout_hover_actions_are_reachable_by_keyboard_without_hover(cx: &mut TestAppContext) {
    use gpui_kit::base::test_support::snapshots;
    use gpui_kit::point;
    use kernel::doc::Doc;
    use ui::space;

    let app = &mut open_app_with(cx, layout);
    app.simulate_resize(size(px(1440.), px(900.)));
    app.click("sessions.row.main");
    let target = app.sb.repo("group/api").display().to_string();
    let solo = app.sb.solo().display().to_string();
    let name = app.workspace(|w, cx| {
        w.set_current(Some(solo.clone()), cx);
        w.name_of(&target).to_string()
    });
    let ix = app.workspace(|w, _| {
        w.session_repos()
            .iter()
            .position(|repo| repo.path == target)
            .unwrap()
    });
    let choose = |app: &mut VisualTestContext, id: &'static str, name: &'static str| {
        app.update(|w, cx| w.hover("overview.repositories", cx));
        let action = app.find((id, ix)).unwrap().bounds();
        app.press("f");
        let code = app
            .update(|w, cx| {
                w.render_frame(cx);
                snapshots(w).into_iter().find_map(|label| {
                    let point = label.bounds().origin + point(space::LG, space::MD);
                    if label.visible()
                        && label.description() == Some(name)
                        && action.contains(&point)
                    {
                        label.label().map(String::from)
                    } else {
                        None
                    }
                })
            })
            .unwrap_or_else(|| panic!("missing keyboard label for {name} on {target}"));
        for key in code.chars() {
            app.press(&key.to_string());
        }
    };
    choose(app, "overview.log", "Open repository log");
    wait_until(app, |app| {
        app.workspace(|w, _| {
            w.shown()
                == Some(&Doc::Log {
                    repo: target.clone(),
                })
        })
    });

    app.click("rail.session.main");
    app.update(|w, cx| w.hover("overview.repositories", cx));
    assert!(!app.find(("overview.log", ix)).unwrap().visible());
    let mut visited = Vec::new();
    while !app.find(("overview.log", ix)).unwrap().visible() {
        let focus = app.update(|w, cx| w.focused(cx));
        assert!(
            !visited.contains(&focus),
            "Tab must reveal checkout hover actions without mouse hover"
        );
        visited.push(focus);
        app.press("tab");
    }

    choose(app, "overview.switch", "Switch branch");
    wait_until(app, |app| app.find("branches.picker.filter").is_some());
    assert_eq!(
        app.find("branches.repo").unwrap().label(),
        Some(name.as_str())
    );
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(solo)
    );
}

#[gpui_kit::test]
fn the_overview_keeps_checkout_problems_visible_and_folds_only_verified_clean_ones(
    cx: &mut TestAppContext,
) {
    use detached_core::git::runner::{Kind, Opts, run};

    let cx = &mut open_app_with(cx, |sb| {
        let conflict = sb.clone_pair("repos/conflict");
        sb.git(&conflict, &["switch", "-qc", "side"]);
        sb.commit(&conflict, "f", "side\n", "side");
        sb.git(&conflict, &["switch", "-q", "main"]);
        sb.commit(&conflict, "f", "main\n", "main");
        let merge = run(
            &sb.state.env(),
            &conflict,
            &["merge", "side"],
            Kind::Write,
            Opts::default(),
        )
        .unwrap();
        assert_eq!(merge.code, 1);
        let dirty = sb.clone_pair("repos/dirty");
        std::fs::write(dirty.join("f"), "local edit\n").unwrap();
        std::fs::write(dirty.join("new"), "new file\n").unwrap();
        sb.clone_pair("repos/clean");
        let detached = sb.clone_pair("repos/detached");
        sb.git(&detached, &["switch", "-q", "--detach"]);
        let gone = sb.clone_pair("repos/gone");
        sb.git(&gone, &["update-ref", "-d", "refs/remotes/origin/main"]);
        repo(sb, "local");
    });
    cx.click("sessions.row.main");
    let [clean, conflict, detached, dirty, gone, local] =
        ["clean", "conflict", "detached", "dirty", "gone", "local"]
            .map(|name| checkout_index(cx, name));

    assert!(cx.find("overview.addFolder").is_none());
    assert_eq!(
        label(cx, "overview.clean").as_deref(),
        Some("Up to date · 1")
    );
    assert!(cx.find(("overview.repository", clean)).is_none());
    assert_eq!(
        label(cx, ("overview.operation", conflict)).as_deref(),
        Some("Merge in progress")
    );
    assert_eq!(
        label(cx, ("overview.conflict", conflict)).as_deref(),
        Some("1 conflict")
    );
    assert!(cx.find(("overview.switch", conflict)).is_none());
    assert!(cx.find("overview.column.local").is_some());
    let counts = [
        (conflict, "1 file", "1 changed file"),
        (dirty, "2 files", "2 changed files"),
    ];
    for (ix, short, full) in counts {
        assert_eq!(label(cx, ("overview.status", ix)).as_deref(), Some(full));
        assert!(painted(cx, short).is_some());
    }
    let line_height = cx
        .find(("overview.status", detached))
        .unwrap()
        .bounds()
        .size
        .height;
    assert!(cx.find(("overview.sync", dirty)).is_none());
    let dirty_upstream = cx.find(("overview.upstream", dirty)).unwrap();
    let dirty_log = cx.find(("overview.log", dirty)).unwrap().bounds();
    assert!(
        dirty_upstream.bounds().right() > dirty_log.left()
            && dirty_log.size.height >= ui::theme::control::height() - px(1.),
        "upstream reclaims the actions column and hover slot keeps row height: up={:?} log={dirty_log:?}",
        dirty_upstream.bounds()
    );
    assert_eq!(dirty_upstream.label(), Some("origin/main"));
    assert_eq!(
        dirty_upstream.description(),
        Some("Up to date with origin/main")
    );
    cx.update(|w, cx| w.hover(("overview.upstream", dirty), cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    settle(cx);
    assert!(
        painted(cx, "Up to date with origin/main").is_some(),
        "upstream tooltip should carry moved sync status"
    );
    let top =
        |cx: &mut VisualTestContext, i| cx.find(("overview.repository", i)).unwrap().bounds().top();
    assert!(top(cx, conflict) < top(cx, dirty));
    let left = |cx: &mut VisualTestContext, i| {
        let name = cx.find(("overview.repository", i)).unwrap().bounds();
        name.left()
    };
    assert_eq!(
        left(cx, dirty),
        left(cx, local),
        "names line up with and without a chevron"
    );
    assert!(
        label(cx, ("overview.branch", detached))
            .unwrap()
            .starts_with("Detached HEAD")
    );
    assert_eq!(
        label(cx, ("overview.upstream", local)).as_deref(),
        Some("No upstream")
    );
    assert_eq!(
        label(cx, ("overview.upstream", gone)).as_deref(),
        Some("origin/main")
    );
    assert!(label(cx, ("overview.sync", gone)).unwrap().contains("gone"));
    let gone_sync = cx.find(("overview.sync", gone)).unwrap().bounds();
    let gone_up = cx.find(("overview.upstream", gone)).unwrap().bounds();
    assert!(
        (gone_sync.top() - gone_up.top()).abs() <= px(4.)
            && gone_sync.right() <= gone_up.left() + px(1.),
        "sync and upstream share one line: sync={gone_sync:?} up={gone_up:?}"
    );

    cx.simulate_resize(size(px(400.), px(900.)));
    wait_until(cx, |cx| cx.find("overview.column.local").is_none());
    let local_path = cx.sb.path("repos/local").display().to_string();
    for (status, shown) in [
        (None, "Loading status…"),
        (
            Some(Err("Could not read checkout".into())),
            "Status unavailable",
        ),
    ] {
        cx.repo(&local_path, |repo, cx| {
            repo.status = status;
            cx.notify();
        });
        assert_eq!(
            label(cx, ("overview.status", local)).as_deref(),
            Some(shown)
        );
        for (ix, _, full) in counts {
            assert_eq!(label(cx, ("overview.status", ix)).as_deref(), Some(full));
            let bounds = painted(cx, full).expect(full).bounds();
            assert_eq!(bounds.size.height, line_height);
            assert!(bounds.right() <= cx.find(("overview.upstream", ix)).unwrap().bounds().left());
        }
    }

    cx.click("overview.clean");
    assert!(cx.find(("overview.repository", clean)).is_some());
    assert_eq!(cx.find("overview.clean").unwrap().expanded(), Some(true));
    cx.click("overview.clean");
    assert!(cx.find(("overview.repository", clean)).is_none());

    let path = cx.workspace(|w, _| w.session_repos()[conflict].path.clone());
    let file = format!("overview.file.{path}/f");
    assert!(cx.find(file.clone()).is_none());
    cx.click(("overview.repository", conflict));
    cx.click(file);
    wait_until(cx, |cx| cx.find("viewer.conflict").is_some());
}

#[gpui_kit::test]
fn the_overview_previews_pull_and_rechecks_the_checkout_before_updating(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let checkout = sb.clone_pair("repos/pull");
        let seed = sb.path("seed");
        sb.commit(&seed, "new", "incoming\n", "incoming");
        sb.git(&seed, &["push", "-q"]);
        sb.git(&checkout, &["fetch", "-q"]);
        std::fs::write(checkout.join("f"), "local edit\n").unwrap();
    });
    app.click("sessions.row.main");
    let checkout = app.sb.path("repos/pull");
    let path = checkout.display().to_string();
    let original = app.sb.git(&checkout, &["rev-parse", "HEAD"]);
    let ix = checkout_index(app, "pull");

    reveal(app, ix);
    app.click(("overview.pull", ix));
    let (_, preview) = cx.pending_prompt().expect("a native Pull confirmation");
    assert!(preview.contains("main is 1 commit behind origin/main"));
    assert!(preview.contains("fast-forward"));
    assert!(preview.contains("local edits"));
    cx.simulate_prompt_answer("Cancel");
    settle(app);
    assert_eq!(app.sb.git(&checkout, &["rev-parse", "HEAD"]), original);

    reveal(app, ix);
    app.click(("overview.pull", ix));
    app.sb.git(&checkout, &["switch", "-qc", "different"]);
    app.sb.git(&checkout, &["branch", "-u", "origin/main"]);
    cx.simulate_prompt_answer("Pull");
    wait_until(app, |cx| {
        cx.activity(|a, _| {
            a.message
                .as_ref()
                .is_some_and(|m| m.text.contains("checkout changed"))
        })
    });
    assert_eq!(app.sb.git(&checkout, &["rev-parse", "HEAD"]), original);

    app.sb.git(&checkout, &["switch", "-q", "main"]);
    app.update(|_, cx| invalidate::status(cx, &path).detach());
    wait_until(app, |cx| {
        cx.repo(&path, |r, _| {
            r.status().and_then(|s| s.branch.as_deref()) == Some("main")
        })
    });
    reveal(app, ix);
    app.click(("overview.pull", ix));
    cx.simulate_prompt_answer("Pull");
    wait_until(app, |cx| {
        cx.repo(&path, |r, _| {
            r.outcome
                .as_ref()
                .is_some_and(|o| o.ok && o.text.starts_with("Fast-forwarded"))
        })
    });
    assert_eq!(
        app.sb.git(&checkout, &["rev-parse", "HEAD"]),
        app.sb.git(&checkout, &["rev-parse", "origin/main"])
    );
    assert_eq!(
        std::fs::read_to_string(checkout.join("f")).unwrap(),
        "local edit\n"
    );
}

fn checkout_index(cx: &mut VisualTestContext, name: &str) -> usize {
    cx.workspace(|w, _| {
        w.session_repos()
            .iter()
            .position(|r| r.name == name)
            .expect("a listed checkout")
    })
}

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|e| e.label().map(String::from))
}

fn painted(cx: &mut VisualTestContext, text: &str) -> Option<TextSnapshot> {
    cx.update(|w, cx| {
        w.render_frame(cx);
        texts(w)
            .into_iter()
            .find(|t| t.visible() && t.text() == text)
    })
}

fn event_rows(cx: &mut VisualTestContext) -> Vec<String> {
    (0usize..)
        .map_while(|i| label(cx, ("events.row", i)))
        .collect()
}

fn filter_events(cx: &mut VisualTestContext, segment: usize) {
    cx.update(|w, cx| w.within("events.filter").click(segment, cx));
    settle(cx);
}

#[gpui_kit::test]
fn events_clear_only_the_filtered_level_and_keep_unread_neighbors(cx: &mut TestAppContext) {
    use kernel::activity::Level;

    let empty = "The event log is empty. It shows events from the current run.";
    let app = &mut open_app(cx);
    open_tab(app, "bottom.Events");
    assert!(app.find("events.filter").is_none());
    assert!(painted(app, empty).is_some());
    app.activity(|a, cx| a.record(Level::Warn, "warning 1", cx));
    filter_events(app, 2);
    open_tab(app, "tab.repos");
    app.activity(|a, cx| {
        a.record(Level::Error, "error 1", cx);
        a.record(Level::Warn, "warning 2", cx);
    });
    assert!(label(app, "title.rightRail").is_some_and(|l| l.contains("2 unread")));
    open_tab(app, "bottom.Events");
    assert_eq!(event_rows(app), ["warning 2", "warning 1"]);
    assert!(label(app, "title.rightRail").is_some_and(|l| l.contains("1 unread")));
    app.activity(|a, cx| {
        a.record(Level::Error, "error 2", cx);
        a.record(Level::Warn, "warning 3", cx);
    });
    assert_eq!(event_rows(app), ["warning 3", "warning 2", "warning 1"]);
    assert!(label(app, "title.rightRail").is_some_and(|l| l.contains("2 unread")));
    app.click("events.clear");
    assert_eq!(
        label(app, ("menu.item", 0usize)).as_deref(),
        Some("Clear warnings (3)")
    );
    assert_eq!(
        label(app, ("menu.item", 1usize)).as_deref(),
        Some("Clear all (5)…")
    );
    app.click(("menu.item", 0usize));
    assert!(event_rows(app).is_empty());
    assert!(painted(app, "No warnings. Other events are in All.").is_some());
    app.click("events.clear");
    assert_eq!(
        app.find(("menu.item", 0usize)).unwrap().disabled(),
        Some(true)
    );
    assert_eq!(
        label(app, ("menu.item", 1usize)).as_deref(),
        Some("Clear all (2)…")
    );
    app.click(("menu.item", 1usize));
    cx.simulate_prompt_answer("Cancel");
    settle(app);
    assert_eq!(app.find("events.clear").unwrap().focused(), Some(true));
    assert!(label(app, "title.rightRail").is_some_and(|l| l.contains("2 unread")));

    filter_events(app, 0);
    assert_eq!(event_rows(app), ["error 2", "error 1"]);
    assert!(label(app, "title.rightRail").is_some_and(|l| !l.contains("unread")));
    filter_events(app, 1);
    app.click("events.clear");
    assert_eq!(
        label(app, ("menu.item", 0usize)).as_deref(),
        Some("Clear errors (2)")
    );
    app.click(("menu.item", 0usize));
    assert!(app.find("events.filter").is_none());
    assert!(label(app, "title.rightRail").is_some_and(|l| !l.contains("unread")));
    assert!(painted(app, empty).is_some());

    app.activity(|a, cx| a.record(Level::Warn, "another warning", cx));
    assert!(painted(app, "No errors. Other events are in All.").is_some());
    app.click("events.clear");
    app.click(("menu.item", 1usize));
    assert_eq!(cx.pending_prompt().unwrap().0, "Clear all events (1)?");
    cx.simulate_prompt_answer("Clear all");
    settle(app);
    assert!(painted(app, empty).is_some());
    assert!(label(app, "title.rightRail").is_some_and(|l| !l.contains("unread")));
}

#[gpui_kit::test]
fn events_confirm_clear_all_from_the_keyboard_and_keep_later_arrivals(cx: &mut TestAppContext) {
    use kernel::activity::Level;

    let app = &mut open_app(cx);
    app.activity(|a, cx| {
        a.record(Level::Warn, "same warning", cx);
        a.record(Level::Error, "old error", cx);
    });
    open_tab(app, "bottom.Events");
    filter_events(app, 2);
    let mut visited = Vec::new();
    while app.find("events.clear").unwrap().focused() != Some(true) {
        let focus = app.update(|w, cx| w.focused(cx));
        assert!(!visited.contains(&focus), "Tab must reach Clear");
        visited.push(focus);
        app.press("tab");
    }
    app.press("enter");
    app.press("down");
    app.press("enter");
    let (title, detail) = cx.pending_prompt().expect("Clear all asks before removal");
    assert_eq!(title, "Clear all events (2)?");
    assert!(detail.contains("hidden by the filter"));
    cx.simulate_prompt_answer("Cancel");
    settle(app);
    assert_eq!(app.find("events.clear").unwrap().focused(), Some(true));
    assert_eq!(app.activity(|a, _| a.log.len()), 2);
    assert_eq!(event_rows(app), ["same warning"]);

    app.press("enter");
    app.press("down");
    app.press("enter");
    app.activity(|a, cx| {
        a.record(Level::Warn, "same warning", cx);
        a.record(Level::Error, "new error", cx);
    });
    cx.simulate_prompt_answer("Clear all");
    settle(app);
    assert_eq!(event_rows(app), ["same warning"]);
    assert!(label(app, "title.rightRail").is_some_and(|l| l.contains("1 unread")));
    filter_events(app, 0);
    assert_eq!(event_rows(app), ["new error", "same warning"]);
}

#[gpui_kit::test]
fn title_bar_left_rail_footer_and_status_bar_stay_bounded_at_narrow_130_percent(
    cx: &mut TestAppContext,
) {
    use gpui_kit::point;
    use kernel::activity::{Level, Op};

    let long_ws = "Very Long Workspace Name That Would Overflow A Narrow Title Bar";
    let long_repo = "very-long-repository-name-for-status-bar-overflow-testing";
    let app = &mut open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        sb.state.save_workspace(long_ws.into(), Some(ws)).unwrap();
        repo(sb, long_repo);
    });
    app.simulate_resize(size(px(900.), px(700.)));
    if app.find("sessions").is_none() {
        app.click("sessions.fold");
        wait_until(app, |cx| cx.find("sessions").is_some());
    }
    let grip = app.find("grip.session.list").unwrap().bounds().center();
    app.update(|w, cx| w.drag(grip, grip - point(px(120.), px(0.)), cx));
    settle(app);

    let ws_b = app.find("workspaces").unwrap().bounds();
    assert!(ws_b.size.width <= px(180. * 1.3 + 2.));
    let needs_b = app.find("title.needs").unwrap().bounds();
    let mission_b = app.find("title.newMission").unwrap().bounds();
    assert!((needs_b.center().y - mission_b.center().y).abs() < px(2.));
    assert!(mission_b.right() <= px(900.));

    let rail_b = app.find("sessions").unwrap().bounds();
    let archive_b = app.find("sessions.archive").unwrap().bounds();
    let settings_b = app.find("rail.settings").unwrap().bounds();
    assert!((archive_b.center().y - settings_b.center().y).abs() < px(2.));
    assert!(archive_b.right() <= settings_b.left() + px(1.));
    assert!(settings_b.right() <= rail_b.right() + px(1.));

    let repo_path = app.workspace(|w, _| w.repos()[0].path.clone());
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
        a.record(Level::Warn, "first warning", cx);
        cx.notify();
    });
    settle(app);
    assert_eq!(label(app, "status.ops.more").as_deref(), Some("+1 op"));
    assert!(app.find(("op.cancel", 101usize)).is_some());
    assert!(app.find(("op.cancel", 102usize)).is_none());

    let bar_b = app.find("status.bar").unwrap().bounds();
    assert!(bar_b.left() >= app.find("workspaces").unwrap().bounds().right());
    assert!(bar_b.right() <= app.find("title.needs").unwrap().bounds().left());
    assert!(app.find(("op.cancel", 101usize)).unwrap().visible());
    let rr1 = app.find("title.rightRail").unwrap();
    assert!(rr1.label().is_some_and(|l| l.contains("1 unread")));
    app.activity(|a, cx| {
        for i in 0..11 {
            a.record(Level::Warn, format!("warning {i}"), cx);
        }
    });
    settle(app);
    let rr12 = app.find("title.rightRail").unwrap();
    assert!(rr12.label().is_some_and(|l| l.contains("12 unread")));
    assert_eq!(rr12.bounds().size.width, rr1.bounds().size.width);
    assert!(app.find("title.newMission").unwrap().bounds().right() <= px(900.));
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
        assert!(w.find("shell.center").visible());
        assert!(w.find("title.newMission").visible());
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

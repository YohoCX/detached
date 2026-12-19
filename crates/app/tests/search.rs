use std::path::Path;

use crate::common::*;
use detached_app::actions::{self, Group};
use detached_app::keymap;
use detached_core::types::RepoInfo;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, Modifiers, Role, TestAppContext, VisualTestContext, point, px};
use kernel::activity::{Activity, Level, Notice};
use kernel::doc::{Doc, Location};
use kernel::repo::Repo;

/// The sandbox layout with `app` current; returns its path.
fn open(cx: &mut TestAppContext) -> (TestApp, String) {
    let mut app = open_app_with(cx, layout);
    let repo = app.sb.repo("app").display().to_string();
    let r = repo.clone();
    app.workspace(|w, cx| w.set_current(Some(r), cx));
    (app, repo)
}

fn row(i: usize) -> ElementId {
    ("palette.row", i).into()
}

/// The drawn rows' paths and details, top to bottom.
fn rows(cx: &mut VisualTestContext) -> Vec<(String, String)> {
    cx.update(|w, cx| {
        w.render_frame(cx);
        (0..60)
            .filter_map(|i| w.try_find(row(i)))
            .map(|e| {
                (
                    e.label().unwrap_or_default().into(),
                    e.description().unwrap_or_default().into(),
                )
            })
            .collect()
    })
}

/// The selected row's index and path.
fn selected(cx: &mut VisualTestContext) -> Option<(usize, String)> {
    cx.update(|w, cx| {
        w.render_frame(cx);
        (0..detached_app::actions::ACTIONS.len()).find_map(|i| {
            let e = w.try_find(row(i)).filter(|e| e.selected() == Some(true))?;
            Some((i, e.label()?.to_string()))
        })
    })
}

fn title(cx: &mut VisualTestContext) -> Option<String> {
    cx.find("palette").and_then(|e| e.label().map(String::from))
}

fn placeholder(cx: &mut VisualTestContext) -> Option<String> {
    cx.find("palette.query")
        .and_then(|e| e.placeholder().map(String::from))
}

fn scope_label(cx: &mut VisualTestContext, id: &'static str) -> Option<String> {
    cx.find(id).and_then(|e| e.label().map(String::from))
}

/// Types `query` and waits for the first row to be `first`.
fn search(cx: &mut VisualTestContext, query: &str, first: &str) {
    cx.input(query);
    wait_until(cx, |cx| {
        cx.find(row(0)).is_some_and(|e| e.label() == Some(first))
    });
}

const VCS: &str = "secondary-shift-g";

/// Two lone Shift taps.
fn double_shift(cx: &mut VisualTestContext) {
    for _ in 0..2 {
        cx.simulate_modifiers_change(Modifiers::shift());
        cx.simulate_modifiers_change(Modifiers::none());
    }
    settle(cx);
}

fn shown(cx: &mut VisualTestContext) -> Option<Doc> {
    cx.workspace(|w, _| w.shown().cloned())
}

fn file(repo: &str, rev: Option<&str>, path: &str) -> Option<Doc> {
    Some(Doc::File(Location {
        repo: repo.into(),
        rev: rev.map(String::from),
        path: path.into(),
        line: None,
        doc: None,
    }))
}

#[gpui_kit::test]
fn chat_history_names_its_session_and_global_matches_keep_their_sources(cx: &mut TestAppContext) {
    use detached_core::{chat_index, sessions};
    use gpui_kit::{SharedString, size};

    let prefix = "Итоги проверки навигации в истории ".repeat(8);
    let [first, second] = ["черника", "янтарь"].map(|end| format!("{prefix}{end}"));
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let main = repo(sb, "desktop");
        let tree = sb.path("review").display().to_string();
        sb.git(&main, &["worktree", "add", "-b", "review", &tree]);
        let ws = &sb.state.get_settings().workspaces[0].id;
        session = sessions::adopt(&sb.state, ws, "Review", std::slice::from_ref(&tree))
            .unwrap()
            .id;
        let main = main.display().to_string();
        for (id, owner, cwd, title) in [
            ("a", session.as_str(), &tree, &first),
            ("b", session.as_str(), &tree, &second),
            ("c", sessions::MAIN, &main, &first),
        ] {
            chat_index::place(
                &sb.state,
                id,
                cwd,
                chat_index::Home {
                    workspace: ws.clone(),
                    session: owner.into(),
                    provider: Some("claude".into()),
                    title: Some(title.clone()),
                    ..Default::default()
                },
            )
            .unwrap();
        }
    });
    app.simulate_resize(size(px(1440.), px(900.)));
    app.click(SharedString::from(format!("sessions.expand.{session}")));
    let earlier = SharedString::from(format!("sessions.earlier.{session}"));
    wait_until(app, |cx| cx.find(earlier.clone()).is_some());
    app.click(earlier);
    assert_eq!(title(app).as_deref(), Some("Chat history · Review"));
    assert_eq!(placeholder(app).as_deref(), Some("Search chats"));
    assert_eq!(
        rows(app),
        [
            (first.clone(), String::new()),
            (second.clone(), String::new())
        ]
    );
    search(app, "янтарь", &second);
    assert!(app.find(row(1)).is_none());
    assert_eq!(selected(app), Some((0, second)));
    assert_eq!(title(app).as_deref(), Some("Chat history · Review"));
    app.press("escape");

    app.update(|w, cx| actions::dispatch(w, cx, "session.switch"));
    search(app, "черника", &first);
    assert_eq!(title(app).as_deref(), Some("Switch Session or Tab"));
    let mut matches = rows(app);
    matches.sort();
    assert_eq!(
        matches,
        [
            (first.clone(), "Main checkouts · Earlier chat".into()),
            (first, "Review · Earlier chat".into()),
        ]
    );
}

#[gpui_kit::test]
fn loopback_search_opens_the_host_file_and_match_line(cx: &mut TestAppContext) {
    use std::sync::Arc;

    use detached_core::api;
    use kernel::remote::{LinkState, Remote};
    use kernel::workspace::Workspace;

    let host = cx.new_app();
    let sb = Sandbox::new();
    let path = repo(&sb, "project").canonicalize().unwrap();
    sb.commit(&path, "host-report.txt", "header\nremote match\n", "report");
    let repo = path.display().to_string();
    let (workspace, _) = api::add_folder_in(&sb.state, None, repo.clone()).unwrap();
    let Sandbox { dir: _host, state } = sb;
    host.update(|cx| kernel::init(Arc::new(state), cx));

    let cx = &mut open_app_with(cx, |sb| {
        let path = sb.path("repos/project");
        std::fs::create_dir(&path).unwrap();
        sb.git(&path, &["init", "-q"]);
        sb.commit(&path, "client-report.txt", "local match\n", "report");
    });
    let remote = host
        .read(|server| cx.update(|_, cx| Remote::loopback("host".into(), workspace, server, cx)));
    wait_until(cx, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let client = cx.sb.path("repos/project");
    let scope = cx.update(|_, cx| {
        kernel::core(cx).env.write().unwrap().vars.extend([
            ("GIT_DIR".into(), client.join(".git").display().to_string()),
            ("GIT_WORK_TREE".into(), client.display().to_string()),
        ]);
        remote.read(cx).scope().id().clone()
    });
    cx.workspace(|w, cx| {
        w.switch_scope(&scope, cx);
        w.set_current(Some(repo.clone()), cx);
    });
    cx.update(|_, cx| {
        Repo::update(cx, &repo, |r, cx| {
            r.tree_ref = Some("HEAD".into());
            cx.notify();
        });
    });

    cx.press("secondary-shift-o");
    search(cx, "report", "host-report.txt");
    cx.update(|w, cx| {
        w.press("enter", cx);
        w.press("secondary-shift-f", cx);
    });
    settle(cx);
    assert_eq!(shown(cx), file(&repo, Some("HEAD"), "host-report.txt"));
    assert_eq!(
        cx.update(|_, cx| Workspace::get(cx).scope().id().clone()),
        scope
    );
    cx.input("remote match");
    wait_status(cx, "1 match in 1 file");
    assert_eq!(headers(cx), ["host-report.txt"]);
    let code = ElementId::from("viewer.code");
    wait_until(cx, |cx| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("input-state")
                .into_iter()
                .any(|e| e.path().contains(&code) && e.value() == Some("header\nremote match\n"))
        })
    });
    assert!(focused(cx, "find.text"));
    cx.press("enter");
    assert!(matches!(shown(cx), Some(Doc::File(loc))
        if loc.repo == repo && loc.rev.as_deref() == Some("HEAD") && loc.line == Some(2)));
}

/// Waits for the viewer's editor to hold `text` and take focus.
fn opened(cx: &mut VisualTestContext, text: &str) {
    let code = ElementId::from("viewer.code");
    wait_until(cx, |cx| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("input-state").into_iter().any(|e| {
                e.path().contains(&code)
                    && e.focused() == Some(true)
                    && e.value().is_some_and(|v| v.contains(text))
            })
        })
    });
}

#[gpui_kit::test]
fn go_to_file_filters_moves_by_keyboard_under_a_resting_mouse_opens_and_ignores_case(
    cx: &mut TestAppContext,
) {
    let (mut app, repo) = open(cx);
    let cx = &mut app;
    cx.press("secondary-shift-o");
    assert_eq!(title(cx).as_deref(), Some("Go to File"));
    let query = cx.find("palette.query").unwrap();
    assert_eq!(query.bounds().size.height, px(34.));
    pick_repo(cx, "palette.repo", "app");
    assert_eq!(scope_label(cx, "palette.repo").as_deref(), Some("app"));
    search(cx, "comp", "src/components/comp-01.ts");
    cx.press("up");
    let last = selected(cx).unwrap();
    assert_eq!(last.0, 39, "40 rows, Up wraps to the last");
    assert!(cx.find(row(40)).is_none());
    cx.press("down");
    assert_eq!(selected(cx).unwrap().0, 0);

    cx.update(|w, cx| w.hover("palette.list", cx));
    settle(cx);
    let start = selected(cx).unwrap().0;
    assert!(start > 0, "the pointer selects the row under it");
    let center = cx.find("palette.list").unwrap().bounds().center();
    for _ in 0..20 {
        cx.press("down");
    }
    // Content scrolled under the resting pointer; a move to the same place does not select.
    cx.simulate_mouse_move(center, None, Modifiers::none());
    assert_eq!(selected(cx).unwrap().0, start + 20);
    for _ in 0..3 {
        cx.press("up");
    }
    let (i, path) = selected(cx).unwrap();
    assert_eq!(i, start + 17);
    cx.press("enter");
    assert_eq!(title(cx), None);
    assert_eq!(shown(cx), file(&repo, None, &path));
    opened(cx, "export const c");

    cx.press("secondary-shift-o");
    search(cx, "COMP-07", "src/components/comp-07.ts");
}

#[gpui_kit::test]
fn go_to_file_again_toggles_all_repositories(cx: &mut TestAppContext) {
    let (mut app, _) = open(cx);
    let cx = &mut app;
    cx.press("secondary-shift-o");
    assert_eq!(
        scope_label(cx, "palette.repo").as_deref(),
        Some("All repos")
    );
    assert_eq!(
        placeholder(cx).as_deref(),
        Some("File name in Main checkouts")
    );
    search(cx, "readme", "README.md");
    let mut details: Vec<_> = rows(cx).into_iter().map(|r| r.1).collect();
    details.sort();
    let mut names = cx.workspace(|w, _| {
        w.session_repos()
            .iter()
            .map(|r| r.name.clone())
            .collect::<Vec<_>>()
    });
    names.sort();
    assert_eq!(details, names);

    cx.press("secondary-shift-o");
    assert_eq!(title(cx).as_deref(), Some("Go to File"));
    assert_eq!(scope_label(cx, "palette.repo").as_deref(), Some("app"));
    assert_eq!(placeholder(cx).as_deref(), Some("Files in app"));
    wait_until(cx, |cx| rows(cx).len() == 1);
    assert_eq!(rows(cx), [("README.md".into(), "app".into())]);
    // The query field keeps focus after the click.
    cx.input("x");
    wait_until(cx, |cx| cx.find(row(0)).is_none());
    cx.press("escape");
    assert_eq!(title(cx), None);
}

#[gpui_kit::test]
fn go_to_file_searches_the_tree_ref_and_lists_recent_files(cx: &mut TestAppContext) {
    let (mut app, repo) = open(cx);
    let cx = &mut app;
    cx.repo(&repo, |r, cx| {
        r.tree_ref = Some("other".into());
        cx.notify();
    });
    cx.press("secondary-shift-o");
    pick_repo(cx, "palette.repo", "app");
    search(cx, "readme", "README.md");
    assert_eq!(rows(cx)[0].1, "app @ other");
    cx.press("enter");
    assert_eq!(shown(cx), file(&repo, Some("other"), "README.md"));
    wait_until(cx, |cx| cx.find("markdown").is_some());
    cx.press("secondary-shift-o");
    search(cx, "index", "src/index.ts");
    cx.press("enter");
    opened(cx, "export {}");

    cx.press("secondary-shift-o");
    let recent: [(String, String); 2] =
        ["src/index.ts", "README.md"].map(|p| (p.into(), "app @ other".into()));
    wait_until(cx, |cx| rows(cx) == recent);
    cx.press("secondary-e");
    assert_eq!(title(cx).as_deref(), Some("Recent Files"));
    wait_until(cx, |cx| rows(cx) == recent);
    cx.press("up");
    assert_eq!(selected(cx).unwrap().0, 1, "Up from the first row wraps");
    cx.input("read");
    assert_eq!(rows(cx), recent[1..]);
    assert_eq!(selected(cx).unwrap().0, 0, "typing resets the selection");

    // A mode change keeps the query: an empty one would list src/index.ts first.
    cx.press("secondary-shift-o");
    assert_eq!(title(cx).as_deref(), Some("Go to File"));
    wait_until(cx, |cx| {
        cx.find(row(0))
            .is_some_and(|e| e.label() == Some("README.md"))
    });
    cx.update(|w, cx| w.click_at("scrim", point(px(10.), px(10.)), cx));
    settle(cx);
    assert_eq!(title(cx), None);
}

#[gpui_kit::test]
fn keymap_opens_each_palette_and_settings(cx: &mut TestAppContext) {
    let (mut app, _) = open(cx);
    let cx = &mut app;
    double_shift(cx);
    assert_eq!(title(cx).as_deref(), Some("Search Everywhere"));
    cx.press("escape");
    assert_eq!(title(cx), None);
    let chords = [
        ("secondary-shift-a", "Find Action"),
        (VCS, "VCS Operations"),
        ("secondary-e", "Recent Files"),
    ];
    for (key, mode) in chords {
        cx.press(key);
        assert_eq!(title(cx).as_deref(), Some(mode));
        cx.press("escape");
        assert_eq!(title(cx), None);
    }
    cx.press("secondary-,");
    assert!(cx.find("settings").unwrap().visible());
}

#[gpui_kit::test]
fn escaping_the_session_switcher_restores_editor_focus(cx: &mut TestAppContext) {
    let (mut app, _) = open(cx);
    let app = &mut app;
    app.press("secondary-shift-o");
    search(app, "index.ts", "src/index.ts");
    app.press("enter");
    opened(app, "export {}");
    let before = shown(app);
    assert!(matches!(&before, Some(Doc::File(location)) if location.path == "src/index.ts"));

    app.press(if cfg!(target_os = "macos") {
        "secondary-k"
    } else {
        "ctrl-shift-k"
    });
    assert_eq!(title(app).as_deref(), Some("Switch Session or Tab"));
    app.input("main");
    assert!(focused(app, "palette.query"));
    app.press("escape");
    assert_eq!(title(app), None);
    assert_eq!(shown(app), before);
    assert!(app.update(|w, cx| {
        w.render_frame(cx);
        w.within("viewer.code").find("input-state").focused() == Some(true)
    }));
}

#[gpui_kit::test]
fn find_action_opens_the_switcher_with_an_empty_query_and_preserves_escape_focus(
    cx: &mut TestAppContext,
) {
    let (mut app, _) = open(cx);
    let app = &mut app;
    app.press("secondary-shift-o");
    search(app, "index.ts", "src/index.ts");
    app.press("enter");
    opened(app, "export {}");
    let before = shown(app);

    app.press("secondary-shift-a");
    search(app, "Switch Session or Tab", "Switch Session or Tab");
    app.press("enter");
    assert_eq!(title(app).as_deref(), Some("Switch Session or Tab"));
    assert_eq!(app.find("palette.query").unwrap().value(), Some(""));
    assert!(
        rows(app)
            .iter()
            .any(|(label, detail)| label == "Main checkouts" && detail == "Session")
    );
    app.press("escape");
    assert_eq!(title(app), None);
    assert_eq!(shown(app), before);
    opened(app, "export {}");
}

#[gpui_kit::test]
fn search_everywhere_lists_files_then_branches_then_actions_and_enter_on_a_branch_checks_it_out(
    cx: &mut TestAppContext,
) {
    let (mut app, repo) = open(cx);
    let cx = &mut app;
    double_shift(cx);
    assert_eq!(scope_label(cx, "palette.repo"), None);
    cx.input("fe");
    wait_until(cx, |cx| rows(cx).iter().any(|(p, _)| p == "feature.txt"));
    wait_until(cx, |cx| rows(cx).iter().any(|r| r.1 == "Checkout"));
    let rows = rows(cx);
    let repos: Vec<_> =
        cx.workspace(|w, _| w.session_repos().iter().map(|r| r.name.clone()).collect());
    let kind = |detail: &str| {
        if repos.iter().any(|name| name == detail) {
            "file"
        } else if detail == "Checkout" {
            "branch"
        } else {
            "action"
        }
    };
    let mut kinds: Vec<_> = rows.iter().map(|r| kind(&r.1)).collect();
    kinds.dedup();
    assert_eq!(kinds, ["file", "branch", "action"]);
    let branches: Vec<_> = rows
        .iter()
        .filter(|r| r.1 == "Checkout")
        .map(|r| r.0.as_str())
        .collect();
    assert!(branches.contains(&"feature"), "{branches:?}");

    cx.press("escape");
    double_shift(cx);
    search(cx, "spike", "spike");
    cx.press("enter");
    assert_eq!(title(cx), None);
    let branch = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| Repo::get(cx, &repo)?.status()?.branch.clone())
    };
    wait_until(cx, |cx| branch(cx).as_deref() == Some("spike"));
    let app_repo = cx.sb.repo("app");
    assert_eq!(
        cx.sb.git(&app_repo, &["symbolic-ref", "--short", "HEAD"]),
        "spike"
    );

    // A remote branch with no local one checks out a new local branch tracking it.
    cx.sb.git(
        &app_repo,
        &["update-ref", "refs/remotes/origin/topic", "main"],
    );
    double_shift(cx);
    search(cx, "origin/topic", "origin/topic");
    cx.press("enter");
    wait_until(cx, |cx| branch(cx).as_deref() == Some("topic"));
    let upstream = cx
        .sb
        .git(&app_repo, &["rev-parse", "--abbrev-ref", "topic@{u}"]);
    assert_eq!(upstream, "origin/topic");
}

#[gpui_kit::test]
fn find_action_runs_the_chosen_one_and_reopens_at_the_top(cx: &mut TestAppContext) {
    let (mut app, _) = open(cx);
    let cx = &mut app;
    cx.click("sessions.row.main");
    cx.click("tree.changes");
    assert_eq!(cx.find("tree.changes").unwrap().checked(), Some(true));
    cx.press("secondary-shift-a");
    search(cx, "project tree", "Project Tree");
    let chord = cx.update(|_, cx| keymap::chord_for("panel.project", cx));
    let first = cx.find(row(0)).unwrap();
    assert_eq!(first.description(), Some(chord.as_str()));
    assert_eq!(first.disabled(), None);
    cx.press("enter");
    assert_eq!(title(cx), None);
    assert_eq!(cx.find("tree.files").unwrap().checked(), Some(true));

    // Reopened, the list starts at the top again.
    cx.press("secondary-shift-a");
    cx.press("up");
    assert!(cx.find(row(0)).is_none(), "Up wraps to the last row");
    cx.press("escape");
    cx.press("secondary-shift-a");
    assert_eq!(selected(cx).unwrap().0, 0);

    cx.press(VCS);
    let vcs: Vec<String> = actions::ACTIONS
        .iter()
        .filter(|a| a.group == Group::Vcs && a.id != "vcs.popup")
        .map(|a| a.title.into())
        .collect();
    let pull = cx.update(|_, cx| keymap::chord_for("vcs.update", cx));
    assert_eq!(rows(cx)[0], ("Update Project (Pull)".into(), pull));
    for (i, title) in vcs.into_iter().enumerate() {
        assert_eq!(selected(cx), Some((i, title)));
        cx.press("down");
    }
    assert_eq!(selected(cx).unwrap().0, 0);
}

#[gpui_kit::test]
fn unavailable_find_action_retains_the_query_and_focus(cx: &mut TestAppContext) {
    let (mut app, _) = open(cx);
    app.press("secondary-shift-a");
    app.input("fo");
    let entries = rows(&mut app);
    let forward = entries
        .iter()
        .position(|(name, _)| name == "Forward")
        .unwrap();
    let neighbor = entries
        .iter()
        .position(|(name, _)| name == "Focus Pane Left")
        .unwrap();
    assert_eq!(app.find(row(forward)).unwrap().disabled(), Some(true));
    assert_eq!(app.find(row(neighbor)).unwrap().disabled(), None);
    for _ in 0..forward {
        app.press("down");
    }
    assert_eq!(selected(&mut app), Some((forward, "Forward".into())));
    app.press("enter");
    assert_eq!(rows(&mut app), entries);
    assert_eq!(app.find("palette.query").unwrap().value(), Some("fo"));
    assert!(focused(&mut app, "palette.query"));
    assert!(
        app.find(row(forward))
            .unwrap()
            .description()
            .unwrap()
            .contains("Unavailable in this view")
    );
    app.click(row(neighbor));
    assert_eq!(title(&mut app), None);
}

#[gpui_kit::test]
fn quick_look_without_a_preview_target_keeps_find_action_open(cx: &mut TestAppContext) {
    let mut app = open_app(cx);
    app.press("secondary-shift-a");
    search(&mut app, "Quick Look / Peek", "Quick Look / Peek");
    assert_eq!(app.find(row(0)).unwrap().disabled(), Some(true));
    app.press("enter");
    assert!(focused(&mut app, "palette.query"));
    assert!(app.find("mission.peek").is_none() && app.find("ql.peek").is_none());
}

#[gpui_kit::test]
fn find_action_stays_inside_the_window_and_scrolls_its_list(cx: &mut TestAppContext) {
    let (mut app, _) = open(cx);
    let cx = &mut app;
    cx.update(|w, _| w.resize(gpui_kit::size(px(1000.), px(500.))));
    cx.press("secondary-shift-a");
    let palette = cx.find("palette").unwrap().bounds();
    let height = cx.update(|w, _| w.viewport_size().height);
    assert!(palette.bottom() <= height, "{palette:?} in {height:?}");
    cx.press("up");
    let (last, _) = selected(cx).expect("the last row is drawn");
    assert!(last > 10);
    let row = cx.find(row(last)).unwrap().bounds();
    assert!(row.bottom() <= palette.bottom(), "{row:?} in {palette:?}");
}

fn empty(cx: &mut VisualTestContext) -> Option<String> {
    cx.find("palette.empty")
        .and_then(|e| e.label().map(String::from))
}

#[gpui_kit::test]
fn recent_files_persist_and_an_empty_go_to_file_lists_the_current_repos(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        layout(sb);
        let at = |repo: &Path, path: &str| {
            let repo = repo.display().to_string();
            serde_json::json!({"repo": repo, "rev": null, "path": path, "line": null, "doc": null})
        };
        let recent = [
            at(&sb.repo("lib"), "feature.txt"),
            at(&sb.root().join("gone"), "gone.txt"),
            at(&sb.repo("app"), "README.md"),
        ];
        let ui = serde_json::json!({ "nav.recent": recent });
        std::fs::write(sb.state.config_dir.join("ui.json"), ui.to_string()).unwrap();
    });
    let repo = app.sb.repo("app").display().to_string();
    app.workspace(|w, cx| w.set_current(Some(repo), cx));
    let cx = &mut app;
    let row = |path: &str, repo: &str| (path.to_string(), repo.to_string());

    cx.press("secondary-shift-o");
    let both = [row("feature.txt", "lib"), row("README.md", "app")];
    wait_until(cx, |cx| rows(cx) == both);
    cx.press("secondary-shift-o");
    wait_until(cx, |cx| rows(cx) == [row("README.md", "app")]);
    cx.press("secondary-e");
    wait_until(cx, |cx| rows(cx) == both);

    cx.press("secondary-shift-o");
    search(cx, "index", "src/index.ts");
    cx.press("enter");
    opened(cx, "export {}");
    let recent = cx.workspace(|w, _| w.scope().id().ui_key("nav.recent", &[]));
    cx.update(|_, cx| kernel::ui_state::flush(cx));
    let saved = std::fs::read_to_string(cx.sb.state.config_dir.join("ui.json")).unwrap();
    let saved: serde_json::Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(saved[recent][0]["path"], "src/index.ts");

    let solo = cx.sb.solo().display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(solo), cx));
    cx.press("secondary-shift-o");
    assert_eq!(empty(cx).as_deref(), Some("No recent files"));
    cx.input("zzzz");
    assert_eq!(empty(cx).as_deref(), Some("Nothing found"));
}

#[gpui_kit::test]
fn working_tree_recents_stop_at_checkout_boundaries_on_offer_and_open(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        layout(sb);
        let repo = sb.repo("app");
        let nested = repo.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("only.txt"), "nested content").unwrap();
        std::fs::create_dir(repo.join("later")).unwrap();
        std::fs::write(repo.join("later/file.txt"), "plain content").unwrap();
        sb.git(&nested, &["init", "-q"]);
        let at = |path: &str| serde_json::json!({"repo": repo, "path": path});
        let ui = serde_json::json!({"nav.recent": [at("nested/only.txt"), at("later/file.txt")]});
        std::fs::write(sb.state.config_dir.join("ui.json"), ui.to_string()).unwrap();
    });
    let repo = app.sb.repo("app");
    let cx = &mut app;
    cx.press("secondary-shift-o");
    wait_until(cx, |cx| {
        rows(cx) == [("later/file.txt".into(), "app".into())]
    });
    let before = shown(cx);
    cx.sb.git(&repo.join("later"), &["init", "-q"]);
    cx.press("enter");
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            Activity::global(cx)
                .read(cx)
                .message
                .as_ref()
                .is_some_and(|m| m.text == "The recent file is outside the current session.")
        })
    });
    assert_eq!(shown(cx), before);
}

#[gpui_kit::test]
fn an_empty_pane_opens_palettes_from_its_hints_and_shows_their_chords(cx: &mut TestAppContext) {
    let (mut app, _) = open(cx);
    let cx = &mut app;
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "pane.splitRight"));
    settle(cx);
    let hints = [
        ("file.goto", "Go to File"),
        ("search.everywhere", "Search Everywhere"),
    ];
    for (i, (id, palette)) in hints.into_iter().enumerate() {
        let chord = cx.update(|_, cx| keymap::chord_for(id, cx));
        assert!(!chord.is_empty());
        assert_eq!(
            cx.find(("dock.hint", i)).unwrap().description(),
            Some(chord.as_str())
        );
        cx.click(("dock.hint", i));
        assert_eq!(title(cx).as_deref(), Some(palette));
        cx.press("escape");
    }
    cx.click(("dock.hint", 2usize));
    assert!(find_open(cx));
    cx.press("escape");

    cx.press("secondary-shift-o");
    search(cx, "readme", "README.md");
    cx.press("enter");
    wait_until(cx, |cx| cx.find("markdown").is_some());
    assert!(
        cx.find(("dock.hint", 0usize)).is_none(),
        "no hints under a document"
    );
}

/// The sandbox layout, then `seed`, with `solo` current; returns its path.
fn open_solo(cx: &mut TestAppContext, seed: impl FnOnce(&Sandbox)) -> (TestApp, String) {
    let mut app = open_app_with(cx, |sb| {
        layout(sb);
        seed(sb);
    });
    let repo = app.sb.solo().display().to_string();
    let r = repo.clone();
    app.workspace(|w, cx| w.set_current(Some(r), cx));
    (app, repo)
}

#[derive(Debug, PartialEq)]
enum Found {
    File(String),
    Match {
        text: String,
        hits: Vec<String>,
        on: bool,
    },
}

/// The drawn rows of Find in Files by index.
fn found(cx: &mut VisualTestContext) -> Vec<(usize, Found)> {
    cx.update(|w, cx| {
        w.render_frame(cx);
        (0..100)
            .filter_map(|i| {
                if let Some(e) = w.try_find(("find.file", i)) {
                    return Some((i, Found::File(e.label()?.into())));
                }
                let e = w.try_find(("find.match", i))?;
                let marks = w.within(("find.match", i)).find_all_by_role(Role::Mark);
                let hits = marks.iter().filter_map(|h| h.label().map(String::from));
                let found = Found::Match {
                    text: e.label()?.into(),
                    hits: hits.collect(),
                    on: e.selected() == Some(true),
                };
                Some((i, found))
            })
            .collect()
    })
}

fn headers(cx: &mut VisualTestContext) -> Vec<String> {
    let names = found(cx).into_iter().filter_map(|(_, f)| match f {
        Found::File(name) => Some(name),
        _ => None,
    });
    names.collect()
}

fn hits(cx: &mut VisualTestContext) -> Vec<String> {
    let hits = found(cx).into_iter().flat_map(|(_, f)| match f {
        Found::Match { hits, .. } => hits,
        _ => vec![],
    });
    hits.collect()
}

/// The selected match's row.
fn picked(cx: &mut VisualTestContext) -> Option<usize> {
    let on = |(i, f): &(usize, Found)| matches!(f, Found::Match { on: true, .. }).then_some(*i);
    found(cx).iter().find_map(on)
}

/// The row of `file`'s first match.
fn match_of(cx: &mut VisualTestContext, file: &str) -> usize {
    let header = found(cx)
        .into_iter()
        .find(|(_, f)| *f == Found::File(file.into()));
    header.unwrap().0 + 1
}

fn status(cx: &mut VisualTestContext) -> Option<String> {
    cx.find("find.status")
        .and_then(|e| e.label().map(String::from))
}

fn wait_status(cx: &mut VisualTestContext, text: &str) {
    wait_until(cx, |cx| status(cx).as_deref() == Some(text));
}

fn find_open(cx: &mut VisualTestContext) -> bool {
    cx.find("find").is_some()
}

#[gpui_kit::test]
fn find_in_files_groups_by_file_highlights_and_a_new_query_replaces_the_old_one(
    cx: &mut TestAppContext,
) {
    let (mut app, _) = open_solo(cx, |sb| {
        let data = (0..20).map(|i| (format!("data/item-{i}.txt"), format!("{i} alpha\n")));
        sb.commit_files(&sb.solo(), "alpha", data);
    });
    let cx = &mut app;
    cx.press("secondary-shift-f");
    assert_eq!(
        cx.find("find").and_then(|e| e.label().map(String::from)),
        Some("Find in Files".into())
    );
    pick_repo(cx, "find.repo", "solo");
    assert!(cx.find("find.scope").is_none());
    let text = cx.find("find.text").unwrap();
    assert_eq!(text.placeholder(), Some("Text to find"));
    assert_eq!(text.focused(), Some(true));
    assert_eq!(text.bounds().size.height, px(32.));
    let glob = cx.find("find.glob").unwrap();
    assert_eq!(glob.bounds().size.height, px(28.));

    // The find for "alpha" stops after its first matches until the next query cancels it.
    let hold = &detached_core::search::find::HOLD;
    hold.lock().unwrap().push("alpha".into());
    cx.input("alpha");
    wait_until(cx, |cx| !headers(cx).is_empty());
    let line = status(cx).unwrap();
    assert!(line.starts_with("Searching… "), "{line}");
    let first = headers(cx).remove(0);
    let item = first
        .strip_prefix("item-")
        .and_then(|s| s.strip_suffix(".txt"));
    assert!(item.is_some_and(|n| n.parse::<u32>().is_ok()), "{first}");
    assert_eq!(hits(cx)[0], "alpha");

    cx.press("secondary-a");
    cx.input("beta-");
    wait_status(cx, "2 matches in 2 files");
    let mut names = headers(cx);
    names.sort();
    assert_eq!(names, ["beta-a.txt", "beta-b.txt"]);
    assert_eq!(hits(cx), ["beta-", "beta-"]);
    let alpha = |f: &Found| matches!(f, Found::Match { text, .. } if text.contains("alpha"));
    assert!(!found(cx).iter().any(|(_, f)| alpha(f)));
    hold.lock().unwrap().retain(|t| t != "alpha");
}

#[gpui_kit::test]
fn find_in_files_opens_the_selected_match_at_its_line_and_keeps_the_text(cx: &mut TestAppContext) {
    let (mut app, solo) = open_solo(cx, |_| {});
    let cx = &mut app;
    let at = |path: &str, line| {
        Some(Doc::File(Location {
            repo: solo.clone(),
            rev: None,
            path: path.into(),
            line: Some(line),
            doc: None,
        }))
    };
    cx.press("secondary-shift-f");
    cx.input("beta-");
    wait_status(cx, "2 matches in 2 files");
    assert_eq!(picked(cx), Some(1), "the first match");
    cx.press("up");
    assert_eq!(picked(cx), Some(1), "no wrap");
    cx.press("down");
    assert_eq!(picked(cx), Some(3), "past the second file's header");
    cx.press("down");
    assert_eq!(picked(cx), Some(3), "no wrap");
    let a = match_of(cx, "beta-a.txt");
    cx.update(|w, cx| w.hover(("find.match", a), cx));
    assert_eq!(picked(cx), Some(a), "the pointer selects");
    cx.click(("find.match", a));
    assert!(!find_open(cx));
    assert_eq!(shown(cx), at("data/beta-a.txt", 1));
    opened(cx, "beta-42");

    cx.press("secondary-shift-f");
    let text = cx.find("find.text").unwrap();
    assert_eq!(text.value(), Some("beta-"));
    wait_status(cx, "2 matches in 2 files");
    let b = match_of(cx, "beta-b.txt");
    if b == 3 {
        cx.press("down");
    }
    assert_eq!(picked(cx), Some(b));
    cx.press("enter");
    assert!(!find_open(cx));
    assert_eq!(shown(cx), at("data/beta-b.txt", 2));
    opened(cx, "beta-7");

    // The kept text is selected, so typing replaces it.
    cx.press("secondary-shift-f");
    cx.input("beta-7");
    assert_eq!(cx.find("find.text").unwrap().value(), Some("beta-7"));
    wait_status(cx, "1 match in 1 file");
    cx.press("escape");
    assert!(!find_open(cx));
}

/// The drawn match rows' texts, sorted.
fn texts(cx: &mut VisualTestContext) -> Vec<String> {
    let mut texts: Vec<_> = (found(cx).into_iter())
        .filter_map(|(_, f)| match f {
            Found::Match { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    texts.sort();
    texts
}

fn focused(cx: &mut VisualTestContext, id: &'static str) -> bool {
    cx.find(id).and_then(|e| e.focused()) == Some(true)
}

fn toggled(cx: &mut VisualTestContext, id: &'static str) -> Option<bool> {
    cx.find(id).and_then(|e| e.checked())
}

/// The drawn file headers' repo names and match counts, sorted.
fn counts(cx: &mut VisualTestContext) -> Vec<String> {
    let mut counts: Vec<String> = cx.update(|w, cx| {
        w.render_frame(cx);
        (0..100)
            .filter_map(|i: usize| w.try_find(("find.file", i)))
            .map(|e| e.description().unwrap().into())
            .collect()
    });
    counts.sort();
    counts
}

fn note(cx: &mut VisualTestContext) -> Option<String> {
    cx.find("find.note")
        .and_then(|e| e.label().map(String::from))
}

/// Replaces the focused input's text.
fn retype(cx: &mut VisualTestContext, text: &str) {
    cx.press("secondary-a");
    cx.input(text);
}

#[gpui_kit::test]
fn find_at_a_ref_matches_a_regex_on_the_same_lines_as_the_working_tree(cx: &mut TestAppContext) {
    let (mut app, solo) = open_solo(cx, |_| {});
    let cx = &mut app;
    cx.press("secondary-shift-f");
    cx.click("find.regex");
    assert_eq!(toggled(cx, "find.regex"), Some(true));
    cx.input(r"beta-\d+");
    wait_status(cx, "2 matches in 2 files");
    let worktree = texts(cx);
    assert_eq!(worktree, ["beta-42 first", "beta-7 second"]);
    cx.press("escape");

    // Stands in for the tree ref input.
    cx.repo(&solo, |r, cx| {
        r.tree_ref = Some("main".into());
        cx.notify();
    });
    cx.press("secondary-shift-f");
    pick_repo(cx, "find.repo", "solo");
    let scope = cx.find("find.scope").unwrap();
    assert_eq!(scope.label(), Some("solo @ main"));
    wait_status(cx, "2 matches in 2 files");
    assert_eq!(texts(cx), worktree);
    cx.press("enter");
    let Some(Doc::File(at)) = shown(cx) else {
        panic!("no file shown");
    };
    assert_eq!(at.rev.as_deref(), Some("main"));
}

#[gpui_kit::test]
fn find_options_mask_all_repositories_errors_and_the_cap(cx: &mut TestAppContext) {
    let (mut app, solo) = open_solo(cx, |sb| {
        let opts = "gamma\nGamma\ngammas\n".to_string();
        write(
            &sb.solo(),
            [("opts.txt", opts), ("big.txt", "omega\n".repeat(10_001))],
        );
    });
    let cx = &mut app;
    cx.press("secondary-shift-f");
    pick_repo(cx, "find.repo", "solo");
    cx.input("gamma");
    wait_status(cx, "3 matches in 1 file");
    cx.click("find.case");
    assert_eq!(toggled(cx, "find.case"), Some(true));
    assert!(
        focused(cx, "find.text"),
        "a toggle keeps focus in the input"
    );
    wait_status(cx, "2 matches in 1 file");
    cx.click("find.word");
    assert!(focused(cx, "find.text"));
    wait_status(cx, "1 match in 1 file");
    assert_eq!(texts(cx), ["gamma"]);
    cx.click("find.case");
    cx.click("find.word");
    assert_eq!(toggled(cx, "find.word"), Some(false));
    wait_status(cx, "3 matches in 1 file");

    pick_repo(cx, "find.repo", "All repos");
    assert_eq!(scope_label(cx, "find.repo").as_deref(), Some("All repos"));
    assert!(focused(cx, "find.text"));
    let scope = cx.find("find.scope").unwrap();
    let repository_count = cx.workspace(|w, _| w.session_repos().len());
    let all_scope = format!("Working trees · {repository_count} repositories");
    assert_eq!(scope.label(), Some(all_scope.as_str()));
    retype(cx, "upstream");
    let mut want: Vec<String> = cx.workspace(|w, _| {
        let has = |r: &&RepoInfo| Path::new(&r.path).join("CHANGELOG.md").exists();
        let repos = w.session_repos().iter().filter(has);
        repos.map(|r| format!("{} 1", r.name)).collect()
    });
    want.sort();
    assert!(want.len() > 1, "{want:?}");
    let n = want.len();
    wait_status(cx, &format!("{n} matches in {n} files"));
    assert_eq!(counts(cx), want, "each header names its repo");
    pick_repo(cx, "find.repo", "solo");
    assert!(cx.find("find.scope").is_none());

    cx.click("find.regex");
    retype(cx, "(");
    wait_until(cx, |cx| note(cx).is_some());
    let error = note(cx).unwrap();
    assert!(error.contains("unclosed group"), "{error}");
    assert_eq!(status(cx).as_deref(), Some("0 matches in 0 files"));
    cx.click("find.regex");

    retype(cx, "omega");
    wait_status(cx, "10000 matches in 1 file");
    assert_eq!(
        note(cx).as_deref(),
        Some("Results truncated at 10,000 matches. Narrow the search.")
    );

    retype(cx, "beta-");
    wait_status(cx, "2 matches in 2 files");
    assert_eq!(note(cx), None);
    cx.click("find.glob");
    assert!(focused(cx, "find.glob"));
    cx.input("!*-b.txt");
    wait_status(cx, "1 match in 1 file");
    assert_eq!(headers(cx), ["beta-a.txt"]);
    // The mask shares the text's keys.
    cx.press("enter");
    assert!(!find_open(cx));
    let at = Location {
        repo: solo,
        rev: None,
        path: "data/beta-a.txt".into(),
        line: Some(1),
        doc: None,
    };
    assert_eq!(shown(cx), Some(Doc::File(at)));

    cx.press("secondary-shift-f");
    let glob = cx.find("find.glob").unwrap();
    assert_eq!(
        glob.value(),
        Some("!*-b.txt"),
        "the options last the session"
    );
    wait_status(cx, "1 match in 1 file");
}

#[gpui_kit::test]
fn notices_stay_usable_over_find_in_files(cx: &mut TestAppContext) {
    let (mut app, _) = open_solo(cx, |_| {});
    let cx = &mut app;
    cx.press("secondary-shift-f");
    let id = cx.activity(|s, cx| {
        let n = Notice {
            level: Level::Warn,
            title: "Fetch all: 1 not updated".into(),
            ..Notice::default()
        };
        s.notify(n, cx)
    });
    let notice = ElementId::from(("notice", id as usize));
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.within(notice).click("close", cx)
    });
    settle(cx);
    assert!(cx.activity(|s, _| s.notices.is_empty()));
    assert!(find_open(cx));
}

#[gpui_kit::test]
fn palette_and_find_rows_stay_bounded_at_narrow_130_percent(cx: &mut TestAppContext) {
    let long_repo = "very-long-repository-name-for-layout-stability-testing";
    let long_file =
        "nested/very_long_filename_that_must_truncate_without_clipping_hit_count_in_narrow_view.rs";
    let mut app = open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        let r = repo(sb, long_repo);
        write(&r, [(long_file, "needle_stability_token\n")]);
        sb.git(&r, &["add", "."]);
        sb.git(&r, &["commit", "-qm", "seed long file"]);
    });
    let repo_path = app.sb.repo(long_repo).display().to_string();
    app.workspace(|w, cx| w.set_current(Some(repo_path), cx));
    app.simulate_resize(gpui_kit::size(px(640.), px(600.)));

    // Palette File row and trailing detail stay inside row bounds at narrow width + 130%.
    app.press("secondary-shift-o");
    search(&mut app, "very_long_filename", long_file);
    let file_row = app.find(row(0)).unwrap().bounds();
    let detail_b = app.find(("palette.row.detail", 0usize)).unwrap().bounds();
    assert!(
        detail_b.size.width > px(0.) && detail_b.right() <= file_row.right() + px(0.5),
        "palette file detail clipped: {detail_b:?} in {file_row:?}"
    );
    app.press("escape");

    // Disabled action selection keeps row/title/kbd bounds stable and shows palette.hint only then.
    app.press("secondary-shift-a");
    assert!(app.find("palette.hint").is_none());
    app.input("fo");
    let entries = rows(&mut app);
    let forward = entries
        .iter()
        .position(|(name, _)| name == "Forward")
        .unwrap();
    let row_before = app.find(row(forward)).unwrap().bounds();
    let title_before = app.find(("palette.row.title", forward)).unwrap().bounds();
    let kbd_before = app.find(("palette.row.kbd", forward)).unwrap().bounds();
    for _ in 0..forward {
        app.press("down");
    }
    let row_after = app.find(row(forward)).unwrap().bounds();
    let title_after = app.find(("palette.row.title", forward)).unwrap().bounds();
    let kbd_after = app.find(("palette.row.kbd", forward)).unwrap().bounds();
    assert!(
        (row_before.size.height - row_after.size.height).abs() <= px(0.5),
        "row height shifted on disabled action: {row_before:?} vs {row_after:?}"
    );
    assert!(
        (title_before.size.width - title_after.size.width).abs() <= px(0.5)
            && (kbd_before.origin.x - kbd_after.origin.x).abs() <= px(0.5)
            && (kbd_before.size.width - kbd_after.size.width).abs() <= px(0.5),
        "disabled action shifted on select: title {title_before:?}->{title_after:?}, kbd {kbd_before:?}->{kbd_after:?}"
    );
    assert_eq!(
        app.find("palette.hint")
            .and_then(|e| e.label().map(String::from))
            .as_deref(),
        Some("Unavailable in this view")
    );
    app.press("escape");

    // Mode::Everywhere also shows the unavailable hint when selecting a disabled action.
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "search.everywhere"));
    app.input("Forward");
    let entries = rows(&mut app);
    let forward = entries
        .iter()
        .position(|(name, _)| name == "Forward")
        .unwrap();
    for _ in 0..forward {
        app.press("down");
    }
    assert_eq!(
        app.find("palette.hint")
            .and_then(|e| e.label().map(String::from))
            .as_deref(),
        Some("Unavailable in this view")
    );
    app.press("escape");

    // Find in Files header row and hit-count stay inside row with long filename + long repo name.
    app.press("secondary-shift-f");
    if app.find("find.repo").is_some()
        && scope_label(&mut app, "find.repo").as_deref() != Some("All repos")
    {
        pick_repo(&mut app, "find.repo", "All repos");
    }
    retype(&mut app, "needle_stability_token");
    wait_status(&mut app, "1 match in 1 file");
    let find_row = app.find(("find.file", 0usize)).unwrap().bounds();
    let count_b = app.find(("find.file.count", 0usize)).unwrap().bounds();
    assert!(
        count_b.size.width > px(0.) && count_b.right() <= find_row.right() + px(0.5),
        "find.file count clipped: {count_b:?} in {find_row:?}"
    );
}

#[gpui_kit::test]
fn search_repo_picker_sync_and_everywhere_cross_repo_branch_checkout(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        let api = repo(sb, "api");
        sb.commit(&api, "shared.txt", "token_both\n", "api");
        sb.git(&api, &["branch", "api-only"]);
        let web = repo(sb, "web");
        sb.commit(&web, "shared.txt", "token_both\n", "web");
        sb.git(&web, &["checkout", "-q", "-b", "web-only"]);
        sb.commit(&web, "only_on_branch.txt", "branch_only\n", "web branch");
        sb.git(&web, &["checkout", "-q", "main"]);
    });
    let api = app.sb.path("repos/api").display().to_string();
    let web = app.sb.path("repos/web").display().to_string();
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    let cx = &mut app;

    // Browse `web-only` ref on `web` while `current()` remains `api`.
    cx.repo(&web, |r, cx| {
        r.tree_ref = Some("web-only".into());
        cx.notify();
    });

    // Find in Files: pick `web`, searches `web @ web-only` without changing `current()`.
    cx.press("secondary-shift-f");
    pick_repo(cx, "find.repo", "web");
    assert_eq!(
        cx.find("find.scope").unwrap().label(),
        Some("web @ web-only")
    );
    cx.input("branch_only");
    wait_status(cx, "1 match in 1 file");
    assert_eq!(headers(cx), ["only_on_branch.txt"]);
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );
    // Canceling `find.repo` via Escape leaves the modal open; a second Escape closes Find.
    cx.click("find.repo");
    settle(cx);
    assert!(cx.find(("menu.item", 0usize)).is_some());
    cx.press("escape");
    settle(cx);
    assert!(cx.find(("menu.item", 0usize)).is_none());
    assert!(cx.find("find").is_some());
    cx.press("escape");
    settle(cx);
    assert!(cx.find("find").is_none());

    // Go to File inherits the synced `web` scope (and `web`'s `tree_ref`) without changing `current()`.
    cx.press("secondary-shift-o");
    assert_eq!(scope_label(cx, "palette.repo").as_deref(), Some("web"));
    assert_eq!(placeholder(cx).as_deref(), Some("Files in web"));
    search(cx, "only_on_branch", "only_on_branch.txt");
    assert_eq!(
        rows(cx),
        [("only_on_branch.txt".into(), "web @ web-only".into())]
    );
    // Canceling `palette.repo` via Escape leaves the modal open; a second Escape closes Go to File.
    cx.click("palette.repo");
    settle(cx);
    assert!(cx.find(("menu.item", 0usize)).is_some());
    cx.press("escape");
    settle(cx);
    assert!(cx.find(("menu.item", 0usize)).is_none());
    assert!(cx.find("palette").is_some());
    cx.press("escape");
    settle(cx);
    assert!(cx.find("palette").is_none());

    // Search Everywhere lists `web`'s `web-only` branch and checks it out on `web`, keeping `current() == api`.
    double_shift(cx);
    search(cx, "web-only", "web-only");
    assert_eq!(rows(cx)[0].1, "Checkout");
    cx.press("enter");
    wait_until(cx, |cx| {
        cx.update(|_, cx| Repo::get(cx, &web)?.status()?.branch.clone())
            .as_deref()
            == Some("web-only")
    });
    assert_eq!(
        cx.sb
            .git(&cx.sb.path("repos/web"), &["branch", "--show-current"]),
        "web-only"
    );
    assert_eq!(
        cx.sb
            .git(&cx.sb.path("repos/api"), &["branch", "--show-current"]),
        "main"
    );
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(api)
    );
}

#[gpui_kit::test]
fn palette_list_and_history_actions_stay_reachable_at_720x480_with_large_text(
    cx: &mut TestAppContext,
) {
    use detached_core::chat_index::{self, Home};
    use gpui_kit::{SharedString, size};

    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let main = repo(sb, "app");
        let tree = sb.path("app-hist").display().to_string();
        sb.git(&main, &["worktree", "add", "-b", "hist", &tree]);
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let set =
            detached_core::sessions::adopt(&sb.state, &ws, "Hist", std::slice::from_ref(&tree))
                .unwrap();
        session = set.id;
        chat_index::created_in(&sb.state, "chat-long-history", "codex", Some(&tree)).unwrap();
        chat_index::place(
            &sb.state,
            "chat-long-history",
            &tree,
            Home {
                workspace: ws,
                session: session.clone(),
                provider: Some("codex".into()),
                title: Some("Very long conversation title ".repeat(12)),
                ..Home::default()
            },
        )
        .unwrap();
    });

    // 1. Open palette history action dialog from sessions rail, then test at 720x480 +3 text.
    app.simulate_resize(size(px(1440.), px(900.)));
    app.click(SharedString::from(format!("sessions.expand.{session}")));
    let earlier = SharedString::from(format!("sessions.earlier.{session}"));
    wait_until(app, |cx| cx.find(earlier.clone()).is_some());
    app.click(earlier);
    wait_until(app, |cx| {
        cx.find(("palette.chat.actions", 0usize)).is_some()
    });
    app.click(("palette.chat.actions", 0usize));
    wait_until(app, |cx| {
        cx.find(("palette.history.action", 2usize)).is_some()
    });

    compact_large_text(app);
    assert_reachable(app, ("palette.history.action", 0usize));
    assert_reachable(app, ("palette.history.action", 2usize));
    app.click(("palette.history.action", 2usize));
    wait_until(app, |cx| cx.find("palette.history.note").is_some());
    assert_reachable(app, ("palette.history.action", 0usize));
    assert_reachable(app, ("palette.history.action", 1usize));
    app.press("escape");
    app.press("escape");
    wait_until(app, |cx| cx.find("palette").is_none());

    // 2. Find Action hides palette.hint on enabled rows and flexes palette.list when it appears.
    app.press("secondary-shift-p");
    assert!(app.find("palette.hint").is_none());
    for _ in 0..detached_app::actions::ACTIONS.len() {
        if app.find("palette.hint").is_some() {
            break;
        }
        app.press("down");
    }
    assert!(app.find("palette.hint").is_some());
    assert_reachable(app, "palette.list");
    assert_reachable(app, "palette.hint");
}

#[gpui_kit::test]
fn vcs_popup_and_find_action_sections_mod_digits_apps_and_switcher_ctrl_np(
    cx: &mut TestAppContext,
) {
    let (mut app, _) = open(cx);
    let cx = &mut app;
    cx.click("sessions.row.main");

    // Git operations (Mod+Shift+G): sections, Tab switches, Ctrl+N/P moves, Mod+1 acts.
    cx.press(VCS);
    assert_eq!(title(cx).as_deref(), Some("VCS Operations"));
    assert_eq!(
        cx.find(("palette.section", 0usize)).unwrap().label(),
        Some("All")
    );
    assert_eq!(
        cx.find(("palette.section", 1usize)).unwrap().label(),
        Some("Sync")
    );
    assert_eq!(
        cx.find(("palette.section", 2usize)).unwrap().label(),
        Some("Branches")
    );
    cx.press("tab");
    assert_eq!(
        cx.find(("palette.section", 1usize)).unwrap().selected(),
        Some(true)
    );
    cx.press("ctrl-n");
    assert_eq!(selected(cx).map(|(i, _)| i), Some(1));
    cx.press("ctrl-p");
    assert_eq!(selected(cx).map(|(i, _)| i), Some(0));
    cx.press("tab");
    assert_eq!(
        cx.find(("palette.section", 2usize)).unwrap().selected(),
        Some(true)
    );
    // Mod+1 in Branches section runs row 0 (Checkout Branch…); with 2 repos, Enter picks the checkout.
    cx.press("secondary-1");
    wait_until(cx, |cx| {
        cx.find("branches.picker").is_some()
            || title(cx).as_deref() == Some("Choose checkout for branch")
    });
    if title(cx).as_deref() == Some("Choose checkout for branch") {
        cx.press("enter");
        wait_until(cx, |cx| cx.find("branches.picker").is_some());
    }
    cx.press("escape");

    // Find Action (Mod+Shift+P): Apps section reaches dock `+` apps and opens them as dock tabs.
    cx.press("secondary-shift-p");
    assert_eq!(title(cx).as_deref(), Some("Find Action"));
    assert_eq!(
        cx.find(("palette.section", 1usize)).unwrap().label(),
        Some("Apps")
    );
    cx.press("tab");
    assert_eq!(
        cx.find(("palette.section", 1usize)).unwrap().selected(),
        Some(true)
    );
    cx.input("Council");
    wait_until(cx, |cx| {
        cx.find(row(0))
            .is_some_and(|e| e.label() == Some("Council"))
    });
    cx.press("enter");
    assert_eq!(title(cx), None);
    wait_until(cx, |cx| cx.find("council.list").is_some());

    // Session switcher (Mod+K): Ctrl+N / Ctrl+P move selection, Mod+1 picks row 0.
    cx.press("secondary-k");
    assert_eq!(title(cx).as_deref(), Some("Switch Session or Tab"));
    assert_eq!(selected(cx).map(|(i, _)| i), Some(0));
    cx.press("ctrl-n");
    assert_eq!(selected(cx).map(|(i, _)| i), Some(1));
    cx.press("ctrl-p");
    assert_eq!(selected(cx).map(|(i, _)| i), Some(0));
    cx.press("secondary-1");
    assert_eq!(title(cx), None);
}

#[gpui_kit::test]
fn checkout_picker_shortens_paths_and_shows_full_path_on_hover(cx: &mut TestAppContext) {
    let (mut app, _) = open(cx);
    let cx = &mut app;
    cx.update(|w, cx| actions::dispatch(w, cx, "vcs.checkout"));
    assert_eq!(title(cx).as_deref(), Some("Choose checkout for branch"));
    let items = rows(cx);
    let (ix, (name, detail)) = items
        .iter()
        .enumerate()
        .find(|(_, (name, _))| name == "app")
        .unwrap();
    let full = cx.sb.repo("app").display().to_string();
    let expected = detached_app::util::shorten_home(
        &cx.sb.repo("app").parent().unwrap().display().to_string(),
    );
    assert_eq!(name, "app");
    assert_eq!(detail, &expected);
    assert!(!detail.ends_with("/app") && !detail.ends_with("\\app"));
    let row_bounds = cx.find(row(ix)).unwrap().bounds();
    assert_eq!(row_bounds.size.height, px(30.));
    assert!(cx.find(("palette.row.detail", ix)).is_some());

    cx.update(|w, cx| w.hover(row(ix), cx));
    settle(cx);
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            gpui_kit::base::test_support::texts(w).iter().any(|t| {
                t.visible() && t.path().contains(&"tooltip-popup".into()) && t.text() == full
            }),
            "missing full-path tooltip {full}"
        );
    });
}

#[gpui_kit::test]
fn palette_merges_source_into_header_and_hides_empty_hint_footer(cx: &mut TestAppContext) {
    let (mut app, _) = open(cx);
    let cx = &mut app;
    cx.press("secondary-shift-o");
    let source = cx.find("palette.source").unwrap().bounds();
    let picker = cx.find("palette.repo").unwrap().bounds();
    let query = cx.find("palette.query").unwrap().bounds();
    assert_eq!(query.size.height, px(34.));
    assert!(
        source.bottom() <= query.top()
            && source.origin.y < picker.bottom()
            && picker.origin.y < source.bottom(),
        "source {source:?} should share header row with picker {picker:?} above query {query:?}"
    );
    cx.press("escape");

    cx.press(VCS);
    assert!(cx.find("palette.hint").is_none());
    cx.press("escape");

    cx.press("secondary-shift-a");
    assert!(cx.find("palette.hint").is_none());
    cx.input("fo");
    let entries = rows(cx);
    let forward = entries
        .iter()
        .position(|(name, _)| name == "Forward")
        .unwrap();
    let enabled = entries
        .iter()
        .position(|(name, _)| name == "Focus Pane Left")
        .unwrap();
    for _ in 0..forward {
        cx.press("down");
    }
    assert_eq!(
        cx.find("palette.hint")
            .and_then(|e| e.label().map(String::from))
            .as_deref(),
        Some("Unavailable in this view")
    );
    let step = if enabled > forward { "down" } else { "up" };
    for _ in 0..enabled.abs_diff(forward) {
        cx.press(step);
    }
    assert!(cx.find("palette.hint").is_none());
}

#[gpui_kit::test]
fn find_merges_scope_into_header_omits_redundant_scope_and_raises_modal_height(
    cx: &mut TestAppContext,
) {
    let (mut app, solo) = open_solo(cx, |_| {});
    let cx = &mut app;
    cx.simulate_resize(gpui_kit::size(px(1200.), px(900.)));
    cx.press("secondary-shift-f");
    assert_eq!(cx.find("find").unwrap().bounds().size.height, px(680.));
    assert_eq!(cx.find("find.text").unwrap().bounds().size.height, px(32.));

    // All repos: find.scope shares the header row with find.repo above find.text.
    pick_repo(cx, "find.repo", "All repos");
    let scope = cx.find("find.scope").unwrap().bounds();
    let picker = cx.find("find.repo").unwrap().bounds();
    let input = cx.find("find.text").unwrap().bounds();
    assert!(
        scope.bottom() <= input.top()
            && scope.origin.y < picker.bottom()
            && picker.origin.y < scope.bottom(),
        "scope {scope:?} should share header row with picker {picker:?} above input {input:?}"
    );

    // Single repo at working tree: redundant find.scope is hidden while find.repo shows it.
    pick_repo(cx, "find.repo", "solo");
    assert!(cx.find("find.scope").is_none());

    // Single repo at a tree ref: find.scope returns in the header with the ref.
    cx.repo(&solo, |r, cx| {
        r.tree_ref = Some("main".into());
        cx.notify();
    });
    assert_eq!(
        cx.find("find.scope")
            .and_then(|e| e.label().map(String::from))
            .as_deref(),
        Some("solo @ main")
    );
}

#[gpui_kit::test]
fn find_keeps_scope_in_header_for_single_repo_workspace(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        let _ = repo(sb, "only");
    });
    app.press("secondary-shift-f");
    assert!(app.find("find.repo").is_none());
    assert_eq!(
        app.find("find.scope")
            .and_then(|e| e.label().map(String::from))
            .as_deref(),
        Some("only · Working tree")
    );
}

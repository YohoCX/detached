use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::common::*;
use detached_app::{actions, settings, shell};
use detached_core::api;
use detached_core::sessions;
use detached_core::types::{AccountInput, Provider};
use detached_forge_fake::{Forge, Seed};
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    ElementId, Pixels, Role, ScrollDelta, TestAppContext, VisualTestContext, point, px, size,
};
use kernel::activity::{Activity, Level, Message, Notice};
use kernel::doc::Doc;
use kernel::remote::{LinkState, Remote};
use kernel::repo::Repo;
use kernel::ui_state;
use kernel::workspace::Workspace;
use ui::menu;

/// A sidebar row as drawn: a repo's path (None for a header or folder), its label, its branch and
/// where its name starts.
#[derive(Debug)]
struct Row {
    id: ElementId,
    path: Option<String>,
    label: String,
    status: String,
    x: Pixels,
}

fn rows(cx: &mut VisualTestContext) -> Vec<Row> {
    cx.update(|w, cx| {
        w.render_frame(cx);
        (0usize..)
            .map_while(|i| {
                let id = ElementId::from(("sidebar.row", i));
                let row = w.try_find(id.clone())?;
                let repo = row.role() == Some(Role::ListItem);
                let path = repo.then(|| {
                    row.description()
                        .and_then(|d| d.lines().next())
                        .unwrap_or_default()
                        .into()
                });
                let status = repo
                    .then(|| w.within(id.clone()).try_find("status"))
                    .flatten();
                let name = w.within(id.clone()).try_find("name");
                Some(Row {
                    id,
                    path,
                    label: row.label().unwrap_or_default().into(),
                    status: status
                        .and_then(|s| s.label().map(String::from))
                        .unwrap_or_default(),
                    x: name.map_or(row.bounds().origin.x, |n| n.bounds().origin.x),
                })
            })
            .collect()
    })
}

fn open_repositories(cx: &mut VisualTestContext) {
    open_tab(cx, "tab.repos");
}

fn path(p: impl AsRef<Path>) -> String {
    p.as_ref().display().to_string()
}

fn paths(cx: &mut VisualTestContext) -> Vec<String> {
    rows(cx).into_iter().filter_map(|r| r.path).collect()
}

fn row(cx: &mut VisualTestContext, repo: &str) -> Row {
    rows(cx)
        .into_iter()
        .find(|r| r.path.as_deref() == Some(repo))
        .unwrap_or_else(|| panic!("no row for {repo}"))
}

fn click_in(cx: &mut VisualTestContext, row: &ElementId, id: &'static str) {
    cx.update(|w, cx| {
        w.hover(row.clone(), cx);
        w.within(row.clone()).click(id, cx)
    });
    settle(cx);
}

fn menu_items(cx: &mut VisualTestContext) -> Vec<String> {
    (0usize..)
        .map_while(|i| cx.find(("menu.item", i)))
        .filter_map(|row| row.label().map(String::from))
        .collect()
}

fn pick_menu_item(cx: &mut VisualTestContext, label: &str) {
    let item = (0usize..)
        .map_while(|i| cx.find(("menu.item", i)))
        .position(|row| row.label() == Some(label))
        .unwrap_or_else(|| panic!("no menu item {label:?}; got {:?}", menu_items(cx)));
    cx.click(("menu.item", item));
}

#[gpui_kit::test]
fn adding_a_folder_lists_nested_repos_worktrees_under_their_repo_and_branch_state(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, layout);
    open_repositories(cx);
    let [app, wt, api, web, lib] =
        ["app", "app-wt", "group/api", "group/web", "lib"].map(|n| path(cx.sb.repo(n)));
    let solo = path(cx.sb.solo());
    assert_eq!(paths(cx), [api.as_str(), &web, &app, &wt, &lib, &solo]);
    let rows_now = rows(cx);
    let headers: Vec<_> = rows_now.iter().filter(|r| r.path.is_none()).collect();
    let headers: Vec<_> = headers.iter().map(|r| &r.label).collect();
    assert_eq!(headers, ["ws", "group"]);
    assert_eq!(row(cx, &api).label, "api");
    assert_eq!(row(cx, &web).label, "web");
    // Git for Windows may spell the worktree's linked path differently.
    if cfg!(unix) {
        let names: Vec<_> = rows_now
            .iter()
            .filter(|r| r.path.is_some())
            .map(|r| &r.label)
            .collect();
        assert_eq!(names, ["api", "web", "app", "app-wt", "lib", "solo"]);
        assert!(row(cx, &wt).x > row(cx, &app).x, "the worktree is indented");
    }
    assert_eq!(row(cx, &api).status, "main ↓1");
    assert_eq!(row(cx, &web).status, "main ↑1 ↓1");
    assert_eq!(row(cx, &lib).status, "feature");

    if cfg!(unix) {
        let app_row = row(cx, &app).id;
        let toggle = cx.update(|w, _| w.within(app_row.clone()).find("worktrees"));
        assert_eq!(toggle.label(), Some("Hide 1 worktree"));
        cx.update(|w, cx| w.within(app_row.clone()).click("worktrees", cx));
        assert_eq!(paths(cx), [api.as_str(), &web, &app, &lib, &solo]);
    }
    let ws = rows(cx).into_iter().find(|r| r.path.is_none()).unwrap();
    cx.click(ws.id);
    assert_eq!(paths(cx), [solo]);
}

#[gpui_kit::test]
fn a_refused_watch_is_visible_in_the_window(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let main = sb.clone_pair("outside");
        let wt = sb.path("repos/wt");
        sb.git(
            &main,
            &["worktree", "add", "-qb", "wt", wt.to_str().unwrap()],
        );
    });
    // The worktree's common `.git/refs` lives outside the watched workspace folder on Windows too.
    std::fs::remove_dir_all(cx.sb.path("outside/.git/refs")).unwrap();
    cx.update(|_, cx| kernel::invalidate::watch(cx));
    wait_until(cx, |cx| {
        let id = cx.activity(|a, _| {
            a.notices
                .iter()
                .find(|n| n.title == "File watching is incomplete")
                .map(|n| n.id as usize)
        });
        id.is_some_and(|id| cx.find(("notice", id)).is_some_and(|n| n.visible()))
    });
}

#[gpui_kit::test]
fn a_worktree_deleted_on_disk_drops_out_when_the_window_gets_focus(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    open_repositories(cx);
    let [app, api, web, lib] =
        ["app", "group/api", "group/web", "lib"].map(|n| path(cx.sb.repo(n)));
    let solo = path(cx.sb.solo());
    std::fs::remove_dir_all(cx.sb.repo("app-wt")).unwrap();
    cx.deactivate_window();
    cx.update(|w, _| w.activate_window());
    wait_until(cx, |cx| {
        paths(cx) == [api.as_str(), &web, &app, &lib, &solo]
    });
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            let mut repos = Workspace::get(cx).repos().iter();
            repos.all(|r| Repo::get(cx, &r.path).is_some_and(|r| r.status().is_some()))
        })
    });
}

#[gpui_kit::test]
fn the_empty_state_adds_folders_and_creates_default(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        layout(sb);
        let id = api::get_settings(&sb.state).workspaces[0].id.clone();
        api::remove_workspace(&sb.state, id).unwrap();
    });
    assert!(cx.settings(|s| s.workspaces.is_empty()));
    assert!(cx.workspace(|w, _| w.session_repos().is_empty()));
    cx.click("overview.main");
    cx.click("overview.addFolder");
    pick_menu_item(cx, "Add folder…");
    let picked = vec![cx.sb.ws(), cx.sb.solo()];
    cx.simulate_path_prompt_response(|o| {
        assert!(o.directories && o.multiple && !o.files);
        Some(picked)
    });
    wait_until(cx, |cx| cx.workspace(|w, _| w.session_repos().len() == 5));
    let (ws, solo) = (path(cx.sb.ws()), path(cx.sb.solo()));
    // The settings snapshot reloads after the workspace takes the folders.
    wait_until(cx, |cx| {
        cx.settings(|s| s.workspaces.first().is_some_and(|w| w.folders.len() == 2))
    });
    let w = cx.settings(|s| s.workspaces.clone());
    assert_eq!(w.len(), 1);
    assert_eq!((w[0].name.as_str(), w[0].active), ("Default", true));
    assert_eq!(w[0].folders, [ws, solo]);
}

#[gpui_kit::test]
fn the_main_checkouts_menu_adds_a_folder(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "app");
        sb.clone_pair("extra");
    });
    cx.click("sessions.row.main");
    cx.click("session.more");
    pick_menu_item(cx, "Add folder…");
    let extra = cx.sb.path("extra");
    cx.simulate_path_prompt_response(|o| {
        assert!(o.directories && o.multiple && !o.files);
        Some(vec![extra])
    });
    wait_until(cx, |cx| cx.workspace(|w, _| w.session_repos().len() == 2));
}

#[gpui_kit::test]
fn forge_repos_listed_with_the_seeded_upstreams(cx: &mut TestAppContext) {
    let (mut app, forge, seed) = open_forge(cx);
    let cx = &mut app;
    open_repositories(cx);
    let addr = forge.url().trim_start_matches("http://").to_string();
    let mut conn = TcpStream::connect(addr).unwrap();
    conn.write_all(b"GET /health HTTP/1.1\r\nHost: fake\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut reply = String::new();
    conn.read_to_string(&mut reply).unwrap();
    assert!(reply.ends_with(r#"{"projects":2}"#), "{reply}");
    for (dir, p) in [("gitlab", &seed.projects[0]), ("github", &seed.projects[1])] {
        let repo = cx.sb.forge_dir().join(dir);
        let id = row(cx, &path(&repo)).id;
        assert!(cx.find(id).unwrap().visible());
        assert_eq!(cx.sb.git(&repo, &["rev-parse", "@{u}"]), p.mrs[0].head_sha);
    }
}

#[gpui_kit::test]
fn collapsing_persists_in_ui_json(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    open_repositories(cx);
    let ws = path(cx.sb.ws());
    let header = rows(cx).into_iter().find(|r| r.path.is_none()).unwrap();
    cx.click(header.id);
    let saved = cx.update(|_, cx| ui_state::get::<Vec<String>>("sidebar.collapsed", cx));
    assert_eq!(saved, Some(vec![ws.clone()]));
    cx.update(|_, cx| ui_state::flush(cx));
    let file = std::fs::read_to_string(cx.sb.state.config_dir.join("ui.json")).unwrap();
    assert!(file.contains("sidebar.collapsed"), "{file}");
    cx.click("doc.session-overview");
    open_repositories(cx);
    assert_eq!(
        paths(cx),
        [path(cx.sb.solo())],
        "a new sidebar keeps it collapsed"
    );
}

fn row_named(cx: &mut VisualTestContext, label: &str) -> Row {
    rows(cx)
        .into_iter()
        .find(|r| r.label == label)
        .unwrap_or_else(|| panic!("no row {label}"))
}

#[gpui_kit::test]
fn repos_nest_under_their_folders_and_a_folder_of_one_folder_shares_its_row(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        for n in ["console/api", "console/web", "deep/er/x", "top"] {
            repo(sb, n);
        }
    });
    open_repositories(cx);
    let labels: Vec<_> = rows(cx).into_iter().map(|r| r.label).collect();
    let tree = ["repos", "console", "api", "web", "deep/er", "x", "top"];
    assert_eq!(labels, tree);
    let deep = path(cx.sb.path("repos").join("deep").join("er"));
    let id = row_named(cx, "deep/er").id;
    assert_eq!(cx.find(id).unwrap().description(), Some(deep.as_str()));
    let x = |cx: &mut VisualTestContext, label| row_named(cx, label).x;
    assert!(x(cx, "api") > x(cx, "console"), "a repo sits in its folder");
    assert_eq!(x(cx, "console"), x(cx, "top"));
}

#[gpui_kit::test]
fn a_folded_folder_sums_its_changes_and_stays_folded_after_a_reopen(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        layout(sb);
        write(&sb.repo("group/api"), [("a.txt", "a"), ("b.txt", "b")]);
        write(&sb.repo("group/web"), [("c.txt", "c")]);
        api::add_folder(&sb.state, None, path(sb.repo("group/../group/api"))).unwrap();
    });
    open_repositories(cx);
    let [api, lib, group] = ["group/api", "lib", "group"].map(|n| path(cx.sb.repo(n)));
    let alias = path(cx.sb.repo("group/../group/api"));
    cx.workspace(|w, _| {
        assert!(w.repos().iter().any(|r| r.path == alias));
        assert_eq!(w.repo(&alias), w.repo(&api));
    });
    let id = row_named(cx, "group").id;
    let inside = |cx: &mut VisualTestContext, el: &'static str| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            let e = w.within(id.clone()).try_find(el);
            e.and_then(|e| e.label().map(String::from))
        })
    };
    assert_eq!(inside(cx, "dirty"), None, "open, its repos show their own");
    cx.click(id.clone());
    assert!(!paths(cx).contains(&api));
    assert_eq!(inside(cx, "dirty").as_deref(), Some("3"));
    let saved = cx.update(|_, cx| ui_state::get::<Vec<String>>("sidebar.collapsed", cx));
    assert_eq!(saved, Some(vec![group]));

    cx.update(|w, _| w.remove_window());
    settle(cx);
    let w = cx.cx.cx.update(shell::open).unwrap();
    let again = &mut VisualTestContext::from_window(w, &cx.cx.cx);
    open_repositories(again);
    wait_until(again, |cx| paths(cx).contains(&lib));
    assert!(!paths(again).contains(&api), "still folded");
}

#[gpui_kit::test]
fn new_chat_here_on_a_folder_or_a_repo_and_a_folder_s_hover_button_open_a_chat_on_it(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, layout);
    let lib = path(cx.sb.repo("lib"));
    let shown = |cx: &mut VisualTestContext| match cx.workspace(|w, _| w.shown().cloned()) {
        Some(Doc::Chat { repo, .. }) => Some(repo),
        _ => None,
    };
    for (label, folder) in [("group", cx.sb.repo("group")), ("ws", cx.sb.ws())] {
        open_repositories(cx);
        let id = row_named(cx, label).id;
        cx.update(|w, cx| w.right_click(id, cx));
        cx.update(|w, cx| assert!(menu::pick("New chat here", w, cx)));
        settle(cx);
        assert_eq!(shown(cx), Some(path(folder)));
    }
    open_repositories(cx);
    let id = row(cx, &lib).id;
    cx.update(|w, cx| w.right_click(id, cx));
    cx.update(|w, cx| assert!(menu::pick("New chat here", w, cx)));
    settle(cx);
    assert_eq!(shown(cx), Some(lib));
    open_repositories(cx);
    let ws = row_named(cx, "ws").id;
    click_in(cx, &ws, "newChat");
    assert_eq!(shown(cx), Some(path(cx.sb.ws())));
}

#[gpui_kit::test]
fn a_repo_menu_has_no_open_in_zed(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    open_repositories(cx);
    let lib = path(cx.sb.repo("lib"));
    let id = row(cx, &lib).id;
    cx.update(|w, cx| w.right_click(id, cx));
    cx.update(|w, cx| assert!(!menu::pick("Open in Zed", w, cx)));
    cx.update(|w, cx| assert!(menu::pick("Copy Path", w, cx)));
}

#[gpui_kit::test]
fn the_hover_x_excludes_a_nested_repo_and_removes_a_solo_folder(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    open_repositories(cx);
    let (lib, solo, ws) = (
        path(cx.sb.repo("lib")),
        path(cx.sb.solo()),
        path(cx.sb.ws()),
    );
    let id = row(cx, &lib).id;
    let x = cx.update(|w, _| w.within(id.clone()).find("remove"));
    assert!(!x.visible(), "shown only on hover");
    // The rows change with the listing, before the workspaces load.
    click_in(cx, &id, "remove");
    wait_until(cx, |cx| {
        cx.settings(|s| {
            s.workspaces
                .first()
                .is_some_and(|w| w.excluded_repos == [lib.as_str()])
        })
    });
    wait_until(cx, |cx| !paths(cx).contains(&lib));

    let id = row(cx, &solo).id;
    click_in(cx, &id, "remove");
    wait_until(cx, |cx| {
        cx.settings(|s| {
            s.workspaces
                .first()
                .is_some_and(|w| w.folders == [ws.as_str()])
        })
    });
    wait_until(cx, |cx| !paths(cx).contains(&solo));

    let current_before = cx.workspace(|w, _| w.current().map(String::from));
    let api = path(cx.sb.repo("group/api"));
    let id = row(cx, &api).id;
    cx.update(|w, cx| w.right_click(id, cx));
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        current_before,
        "right click leaves Workspace::current() unchanged"
    );
}

fn said(cx: &mut VisualTestContext) -> Option<Message> {
    cx.activity(|s, _| s.message.clone())
}

fn says(cx: &mut VisualTestContext, text: &str, error: bool) {
    let want = Some(Message {
        text: text.into(),
        error,
    });
    wait_until_or(
        cx,
        |cx| said(cx) == want,
        |cx| format!("want={want:?}, said={:?}", said(cx)),
    );
}

fn outcome(cx: &mut VisualTestContext, repo: &str) -> Option<String> {
    cx.update(|_, cx| {
        Repo::get(cx, repo)?
            .outcome
            .as_ref()
            .map(|o| o.text.clone())
    })
}

#[gpui_kit::test]
fn fetch_all_and_pull_all_report_per_repo_and_the_diverged_repo_is_left_as_it_was(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, layout);
    let [app, api, web, lib] =
        ["app", "group/api", "group/web", "lib"].map(|n| path(cx.sb.repo(n)));
    let solo = path(cx.sb.solo());
    let rev =
        |cx: &TestApp, repo: &str, rev: &str| cx.sb.git(&cx.sb.repo(repo), &["rev-parse", rev]);
    let web_head = rev(cx, "group/web", "HEAD");

    cx.click("sync.fetch");
    says(cx, "Fetched 5 of 5 repositories", false);
    for repo in [&app, &api, &web, &solo] {
        assert_eq!(outcome(cx, repo).as_deref(), Some("Fetched"), "{repo}");
    }

    cx.click("sync.pull");
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Pull");
    says(cx, "Pulled 4 of 5 repositories", true);
    let ff = outcome(cx, &api).unwrap();
    let (from, to) = ff
        .strip_prefix("Fast-forwarded ")
        .and_then(|s| s.split_once(".."))
        .unwrap_or_else(|| panic!("{ff}"));
    for sha in [from, to] {
        assert!(
            sha.len() == 7 && sha.chars().all(|c| c.is_ascii_hexdigit()),
            "{ff}"
        );
    }
    let diverged = "Diverged (↑1 ↓1), not updated";
    assert_eq!(outcome(cx, &web).as_deref(), Some(diverged));
    assert_eq!(outcome(cx, &app).as_deref(), Some("Up to date"));
    assert_eq!(outcome(cx, &lib).as_deref(), Some("No upstream"));
    let notices = cx.activity(|s, _| s.notices.clone());
    let errors = notices.iter().filter(|n| n.level == Level::Error);
    let titles: Vec<_> = errors.map(|n| n.title.as_str()).collect();
    assert_eq!(titles, ["Pulled 4 of 5 repositories"]);

    cx.executor().advance_clock(Duration::from_secs(6));
    settle(cx);
    assert_eq!(outcome(cx, &api), None, "a success fades");
    assert_eq!(outcome(cx, &web).as_deref(), Some(diverged));
    assert_eq!(
        rev(cx, "group/api", "HEAD"),
        rev(cx, "group/api", "origin/main")
    );
    assert_eq!(rev(cx, "group/web", "HEAD"), web_head);
}

#[gpui_kit::test]
fn fetch_reports_a_short_red_failure_and_keeps_the_git_details_in_events(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let broken = repo(sb, "repo-1");
        repo(sb, "repo-2");
        let missing = sb.path("bare/repo-1.git");
        sb.git(
            &broken,
            &["remote", "add", "origin", missing.to_str().unwrap()],
        );
    });
    cx.click("sync.fetch");
    says(cx, "Fetched 1 of 2 repositories", true);
    let missing = cx.sb.path("bare/repo-1.git");
    let missing = missing.to_str().unwrap();
    cx.activity(|a, _| {
        let notice = a.notices.last().unwrap();
        assert_eq!(notice.level, Level::Error);
        assert_eq!(notice.title, "Fetched 1 of 2 repositories");
        assert_eq!(
            notice.body.as_deref(),
            Some("repo-1: the remote is unreachable")
        );
        let entries: Vec<_> = a.log.iter().filter(|e| e.text.contains("repo-1")).collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].level, Level::Error);
        assert!(entries[0].text.contains(missing));
    });
    open_repositories(cx);
    let id = rows(cx)
        .into_iter()
        .find(|r| r.label == "repo-1")
        .unwrap()
        .id;
    cx.click(id);
    assert!(cx.update(|w, cx| actions::run(w, cx, "vcs.fetch")));
    let title = "Fetch failed for repo-1: the remote is unreachable";
    says(cx, title, true);
    let notice = cx.activity(|a, _| a.notices.last().cloned()).unwrap();
    assert_eq!(notice.level, Level::Error);
    assert_eq!(notice.title, title);
    assert!(notice.body.is_none());
    assert!(
        cx.find(("notice", notice.id as usize))
            .is_some_and(|e| e.visible())
    );
    cx.activity(|a, _| {
        let entries: Vec<_> = a.log.iter().filter(|e| e.text.starts_with(title)).collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].level, Level::Error);
        assert!(entries[0].text.contains(missing));
    });
}

#[gpui_kit::test]
fn fetch_update_and_prune_run_on_the_current_repo_and_say_how_it_went(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    open_repositories(cx);
    let app = path(cx.sb.repo("app"));
    let id = row(cx, &app).id;
    cx.click(id);
    assert!(cx.update(|w, cx| actions::run(w, cx, "vcs.fetch")));
    says(cx, "app: Fetched", false);
    cx.press("secondary-shift-p");
    cx.input("update project");
    wait_until(cx, |cx| {
        cx.find(("palette.row", 0usize))
            .is_some_and(|row| row.label() == Some("Update Project (Pull)"))
    });
    cx.press("enter");
    says(cx, "app: Up to date", false);
    assert!(cx.update(|w, cx| actions::run(w, cx, "vcs.prune")));
    says(cx, "app: pruned stale remote branches", false);
}

#[gpui_kit::test]
fn without_repositories_the_title_bar_offers_no_branch_and_no_sync(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |_| {});
    cx.click("sessions.row.main");
    for id in ["branches", "sync.fetch", "sync.pull"] {
        assert!(cx.find(id).is_none(), "{id}");
    }
    assert!(cx.find("workspaces").is_some());
}

#[gpui_kit::test]
fn sync_labels_stay_short_in_a_named_session_and_its_archive(cx: &mut TestAppContext) {
    let mut session = String::new();
    let cx = &mut open_app_with(cx, |sb| {
        let repo = repo(sb, "app");
        let tree = path(sb.path("work"));
        sb.git(&repo, &["worktree", "add", "-b", "work", &tree]);
        let workspace = &sb.state.get_settings().workspaces[0].id;
        session = sessions::adopt(&sb.state, workspace, "Work", &[tree])
            .unwrap()
            .id;
    });
    cx.simulate_resize(size(px(1400.), px(900.)));
    let assert_labels = |cx: &mut VisualTestContext, fetch, pull| {
        for (id, expected) in [("sync.fetch", fetch), ("sync.pull", pull)] {
            assert_eq!(label(cx, id), expected);
        }
    };
    cx.workspace(|w, cx| w.switch_session(&session, cx));
    assert!(cx.workspace(|w, _| w.session_name() == "Work"));
    assert_labels(cx, "Fetch", "Pull…");
    cx.click("sessions.archive");
    assert_labels(cx, "Fetch", "Pull…");
}

#[gpui_kit::test]
fn the_bulk_buttons_count_while_a_sync_runs_and_start_no_second_one(cx: &mut TestAppContext) {
    // Takes connections and never answers, so a fetch from it runs until cancelled.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/r.git", silent.local_addr().unwrap());
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "a");
        let hang = repo(sb, "hang");
        sb.git(&hang, &["remote", "add", "origin", &url]);
        sb.git(&hang, &["config", "remote.origin.proxy", ""]);
    });
    let label = |cx: &mut VisualTestContext, id: &'static str| {
        cx.find(id).unwrap().label().unwrap().to_string()
    };
    assert_eq!(label(cx, "sync.fetch"), "Fetch");
    cx.click("sync.fetch");
    wait_until(cx, |cx| label(cx, "sync.fetch") == "1/2");
    assert_eq!(label(cx, "sync.pull"), "Pull…");
    cx.click("sync.pull");
    cx.click("sync.fetch");
    let ops = cx.activity(|s, _| s.ops.iter().map(|o| o.id).collect::<Vec<_>>());
    assert_eq!(ops.len(), 1, "both buttons are disabled");
    assert_eq!(label(cx, "sync.fetch"), "1/2");

    cx.activity(|_, cx| Activity::cancel_op(ops[0], cx));
    says(cx, "Fetched 1 of 2 repositories", true);
    assert_eq!(label(cx, "sync.fetch"), "Fetch");
    let n = cx.activity(|s, _| s.notices.last().cloned()).unwrap();
    let text = (n.title.as_str(), n.body.as_deref());
    assert_eq!(
        text,
        ("Fetched 1 of 2 repositories", Some("hang: cancelled"))
    );
}

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> String {
    let e = cx.find(id);
    e.and_then(|e| e.label().map(String::from))
        .unwrap_or_default()
}

const LOCAL_PLACE: &str = if cfg!(target_os = "macos") {
    "This Mac"
} else {
    "This machine"
};

fn local_pill(name: &str) -> String {
    format!("{LOCAL_PLACE} / {name}")
}

/// The Places picker's workspace rows: id, name and whether it is selected.
fn workspace_rows(cx: &mut VisualTestContext) -> Vec<(ElementId, String, bool)> {
    cx.update(|w, cx| {
        w.render_frame(cx);
        (0usize..12)
            .filter_map(|i| {
                let id = ElementId::from(("places.row", i));
                let e = w.try_find(id.clone())?;
                let label = e.label()?.to_string();
                if label.starts_with("+ ") || label == "Connect a device…" {
                    return None;
                }
                Some((id, label, e.selected() == Some(true)))
            })
            .collect()
    })
}

fn workspace_row(cx: &mut VisualTestContext, name: &str) -> ElementId {
    let mut rows = workspace_rows(cx).into_iter();
    rows.find(|r| r.1 == name)
        .unwrap_or_else(|| panic!("no workspace {name}"))
        .0
}

fn names(cx: &mut VisualTestContext) -> Vec<String> {
    workspace_rows(cx).into_iter().map(|r| r.1).collect()
}

fn id_of(cx: &mut VisualTestContext, name: &str) -> String {
    let all = cx.settings(|s| s.workspaces.clone());
    all.into_iter().find(|w| w.name == name).unwrap().id
}

#[gpui_kit::test]
fn the_switcher_swaps_the_sidebar_a_rename_keeps_the_id_and_a_delete_leaves_the_projects(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, layout);
    open_repositories(cx);
    let (lib, solo) = (path(cx.sb.repo("lib")), path(cx.sb.solo()));
    let id = row(cx, &solo).id;
    cx.click(id);
    assert_eq!(label(cx, "workspaces"), local_pill("Default"));
    cx.press("secondary-o");
    assert!(cx.find("places").is_some());
    assert!(cx.find("overlay.back").is_none());
    cx.click("places.machine.more.local");
    cx.update(|w, cx| assert!(menu::pick("New workspace…", w, cx)));
    wait_until(cx, |cx| cx.find("places.new.input").is_some());
    cx.input("Home");
    cx.press("enter");
    wait_until(cx, |cx| label(cx, "workspaces") == local_pill("Home"));
    assert!(cx.find("places").is_none(), "a new one is switched to");
    assert!(
        cx.find("overview.page").is_some(),
        "workspace switch lands on Overview"
    );
    open_repositories(cx);
    wait_until(cx, |cx| paths(cx).is_empty());
    assert_eq!(label(cx, "sidebar.empty"), "No repositories yet.");

    cx.click("sidebar.add");
    pick_menu_item(cx, "Add folder…");
    let picked = vec![cx.sb.repo("lib")];
    cx.simulate_path_prompt_response(|_| Some(picked));
    wait_until(cx, |cx| paths(cx) == [lib.as_str()]);
    let home = id_of(cx, "Home");
    let folders = cx.settings(|s| {
        s.workspaces
            .iter()
            .map(|w| w.folders.len())
            .collect::<Vec<_>>()
    });
    assert_eq!(folders, [2, 1], "the folder went to the current workspace");

    cx.click("workspaces");
    let default = workspace_row(cx, "Default");
    cx.click(default);
    wait_until(cx, |cx| label(cx, "workspaces") == local_pill("Default"));
    assert!(
        cx.find("overview.page").is_some(),
        "switching workspace lands on Overview"
    );
    open_repositories(cx);
    wait_until(cx, |cx| paths(cx).len() == 6);
    assert_eq!(label(cx, "workspaces"), local_pill("Default"));
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(solo),
        "its current repo is back"
    );

    // Rename Home via row "⋯" menu after moving selection down.
    cx.press("secondary-o");
    assert_eq!(
        cx.find(("places.row", 0usize)).unwrap().selected(),
        Some(true)
    );
    cx.press("down");
    assert_eq!(
        cx.find(("places.row", 1usize)).unwrap().selected(),
        Some(true)
    );
    cx.click(("places.more", 1usize));
    cx.update(|w, cx| assert!(menu::pick("Rename…", w, cx)));
    let input = cx.find("places.rename.input").unwrap();
    assert_eq!(input.label(), Some("Workspace name"));
    assert_eq!(input.value(), Some("Home"));
    cx.input("Family");
    cx.press("enter");
    wait_until(cx, |cx| names(cx) == ["Default", "Family"]);
    assert_eq!(id_of(cx, "Family"), home, "a rename keeps the id");

    // Delete Family via row "⋯" menu, cancel once, then confirm.
    cx.click(("places.more", 1usize));
    cx.update(|w, cx| assert!(menu::pick("Delete…", w, cx)));
    assert!(cx.find("places.delete.confirm").is_some());
    cx.click("places.delete.cancel");
    assert_eq!(names(cx), ["Default", "Family"]);
    cx.click(("places.more", 1usize));
    cx.update(|w, cx| assert!(menu::pick("Delete…", w, cx)));
    cx.click("places.delete.confirm");
    wait_until(cx, |cx| names(cx) == ["Default"]);
    cx.press("escape");
    assert!(cx.sb.repo("lib").join(".git").exists());
    open_repositories(cx);
    assert!(paths(cx).contains(&lib), "Default still lists lib");
}

#[gpui_kit::test]
fn deleting_the_current_workspace_switches_to_another(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        layout(sb);
        api::save_workspace(&sb.state, "Empty".into(), None).unwrap();
    });
    cx.click("workspaces");
    let empty = workspace_row(cx, "Empty");
    cx.click(empty);
    wait_until(cx, |cx| {
        label(cx, "workspaces") == local_pill("Empty") && cx.workspace(|w, _| w.repos().is_empty())
    });
    cx.press("secondary-o");
    // Cursor opens on the current workspace (Empty).
    cx.press("shift-f10");
    cx.update(|w, cx| assert!(menu::pick("Delete…", w, cx)));
    cx.click("places.delete.confirm");
    wait_until(cx, |cx| {
        label(cx, "workspaces") == local_pill("Default")
            && cx.workspace(|w, _| w.repos().len() == 6)
    });
}

#[gpui_kit::test]
fn places_opens_on_current_workspace_filters_across_levels_and_takes_tab_from_session_switcher(
    cx: &mut TestAppContext,
) {
    let mut sess_id = String::new();
    let cx = &mut open_app_with(cx, |sb| {
        layout(sb);
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let tree = sb.path("alpha-tree");
        let app = sb.repo("app");
        sb.git(
            &app,
            &["worktree", "add", "-b", "alpha", tree.to_str().unwrap()],
        );
        sess_id = sessions::adopt(&sb.state, &ws, "Alpha work", &[tree.display().to_string()])
            .unwrap()
            .id;
        api::save_workspace(&sb.state, "Home".into(), None).unwrap();
    });
    let selected_name =
        |cx: &mut VisualTestContext| workspace_rows(cx).into_iter().find(|r| r.2).map(|r| r.1);
    cx.press("secondary-o");
    assert_eq!(selected_name(cx).as_deref(), Some("Default"));
    let home = workspace_row(cx, "Home");
    cx.click(home);
    wait_until(cx, |cx| label(cx, "workspaces") == local_pill("Home"));

    // Leader H opens Places on the current workspace (Home).
    cx.press("secondary-shift-space");
    cx.press("h");
    assert!(cx.find("places").is_some());
    assert_eq!(selected_name(cx).as_deref(), Some("Home"));
    // Cancel rename via Back returns to Places; Mod+O closes Places even from a sub-sheet.
    cx.press("f2");
    assert!(cx.find("places.rename.input").is_some());
    cx.click("places.rename.cancel");
    assert!(cx.find("places.rename.input").is_none());
    assert!(cx.find("places").is_some());
    cx.press("f2");
    assert!(cx.find("places.rename.input").is_some());
    cx.press("secondary-o");
    assert!(cx.find("places.rename.input").is_none());
    assert!(cx.find("places").is_none());

    // Filter across levels matches a loaded session in its own Sessions group even while on Home.
    cx.press("secondary-o");
    cx.input("Alpha work");
    wait_until(cx, |cx| {
        cx.find("places.group.sessions").is_some()
            && cx
                .find(("places.row", 0usize))
                .and_then(|e| e.label().map(str::to_owned))
                .as_deref()
                == Some("Alpha work")
    });
    cx.press("enter");
    wait_until(cx, |cx| {
        label(cx, "workspaces") == local_pill("Default")
            && cx.workspace(|w, _| w.session_id() == sess_id)
    });
    assert!(cx.find("session.overview").is_some());

    // Tab in Mod+K session switcher hands over to Places; Esc returns focus to the trigger.
    let before = cx.update(|w, cx| w.focused(cx));
    assert!(before.is_some());
    cx.press("secondary-k");
    wait_until(cx, |cx| cx.find("palette").is_some());
    cx.press("tab");
    wait_until(cx, |cx| cx.find("places").is_some());
    assert!(cx.find("palette").is_none());
    cx.press("escape");
    wait_until(cx, |cx| cx.find("places").is_none());
    assert_eq!(
        cx.update(|w, cx| w.focused(cx)),
        before,
        "Esc after Tab handover must restore the original focus trigger"
    );

    // Tab in Mod+K session switcher also hands the query over to Places at the session level.
    cx.press("secondary-k");
    wait_until(cx, |cx| cx.find("palette").is_some());
    cx.input("Home");
    cx.press("tab");
    wait_until(cx, |cx| cx.find("places").is_some());
    assert!(cx.find("palette").is_none());
    assert_eq!(cx.find("places.filter").unwrap().value(), Some("Home"));
    assert!(
        cx.find(("places.row", 0usize))
            .and_then(|e| e.label().map(str::to_owned))
            .is_some_and(|l| l.contains("Home"))
    );
    cx.press("enter");
    wait_until(cx, |cx| label(cx, "workspaces") == local_pill("Home"));
}

#[gpui_kit::test]
fn duplicate_workspace_name_is_said_in_red_and_f2_renames(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    cx.press("secondary-o");
    cx.click("places.machine.more.local");
    cx.update(|w, cx| assert!(menu::pick("New workspace…", w, cx)));
    wait_until(cx, |cx| cx.find("places.new.input").is_some());
    cx.input("Default");
    cx.press("enter");
    says(cx, "Workspace Default already exists", true);

    cx.click("places.new.cancel");
    assert!(cx.find("places").is_some());
    cx.press("f2");
    wait_until(cx, |cx| cx.find("places.rename.input").is_some());
    cx.input("Main");
    cx.press("enter");
    wait_until(cx, |cx| names(cx) == ["Main"]);
    assert_eq!(label(cx, "workspaces"), local_pill("Main"));
}

fn select(cx: &mut TestApp, repo: &str) -> String {
    let repo = path(cx.sb.repo(repo));
    let current = repo.clone();
    cx.workspace(|w, cx| w.set_current(Some(current), cx));
    repo
}

fn switch_branch(cx: &mut VisualTestContext) {
    if cx.find("session.overview").is_none() {
        cx.click("sessions.row.main");
    }
    let index = cx.workspace(|w, _| {
        w.session_repos()
            .iter()
            .position(|r| Some(r.path.as_str()) == w.current())
            .expect("current repository is a member")
    });
    if cx.find(("overview.repository", index)).is_none() {
        cx.click("overview.clean");
    }
    let repo = ("overview.repository", index);
    let switch = ("overview.switch", index);
    wait_until_or(
        cx,
        |cx| cx.find(repo).is_some() && cx.find(switch).is_some(),
        |cx| {
            format!(
                "repo={}, switch={}",
                cx.find(repo).is_some(),
                cx.find(switch).is_some()
            )
        },
    );
    let row = cx.find(repo).unwrap().bounds();
    let viewport = cx.find("session.overview").unwrap().bounds();
    if row.bottom() > viewport.bottom() || row.top() < viewport.top() {
        let dy = viewport.center().y - row.center().y;
        cx.update(|w, cx| {
            w.scroll(
                "session.overview",
                ScrollDelta::Pixels(point(px(0.), dy)),
                cx,
            );
        });
        settle(cx);
    }
    cx.update(|w, cx| w.hover(repo, cx));
    wait_until_or(
        cx,
        |cx| cx.find(switch).is_some_and(|button| button.visible()),
        |cx| {
            format!(
                "switch={:?}",
                cx.find(switch).map(|b| (b.visible(), b.bounds()))
            )
        },
    );
    cx.click(switch);
    wait_until_or(cx, |cx| cx.find("branches.picker").is_some(), picker_state);
}

fn current_branch(cx: &mut VisualTestContext) -> Option<String> {
    cx.update(|_, cx| Repo::current(cx)?.status()?.branch.clone())
}

#[gpui_kit::test]
fn a_host_folder_and_checkout_change_only_the_host_and_show_a_notice(cx: &mut TestAppContext) {
    let host = cx.new_app();
    let sandbox = Sandbox::new();
    let host_repo = sandbox.root().join("home").join("project");
    std::fs::create_dir(&host_repo).unwrap();
    sandbox.git(&host_repo, &["init", "-q"]);
    sandbox.commit(&host_repo, "README.md", "host\n", "initial");
    sandbox.git(&host_repo, &["branch", "topic"]);
    let home = api::save_workspace(&sandbox.state, "Home".into(), None).unwrap();
    let Sandbox { dir: _host, state } = sandbox;
    let core = Arc::new(state);
    host.update(|cx| kernel::init(core.clone(), cx));

    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "project");
    });
    let local = cx.update(|_, cx| Workspace::get(cx).local_id().clone());
    let remote = host.read(|server| {
        cx.update(|_, cx| Remote::loopback("host".into(), home.clone(), server, cx))
    });
    wait_until(cx, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let scope = cx.update(|_, cx| remote.read(cx).scope().id().clone());
    cx.workspace(|w, cx| w.switch_scope(&scope, cx));
    cx.click("workspaces");
    cx.click("places.machine.more.host");
    cx.update(|w, cx| assert!(menu::pick("New workspace…", w, cx)));
    wait_until(cx, |cx| cx.find("places.new.input").is_some());
    cx.input("Remote work");
    cx.press("enter");
    wait_until(cx, |cx| label(cx, "workspaces").contains("Remote work"));
    let work = cx.workspace(|w, _| w.id().unwrap().to_owned());

    open_repositories(cx);
    cx.click("sidebar.add");
    pick_menu_item(cx, "Add folder…");
    let host_path = path(&host_repo);
    wait_until(cx, |cx| cx.find(host_path.clone()).is_some());
    cx.click(host_path.clone());
    wait_until(cx, |cx| {
        cx.find("repos.addHostFolder").is_some_and(|button| {
            button.disabled().is_none()
                && button
                    .label()
                    .is_some_and(|label| label.ends_with(&host_path))
        })
    });
    cx.update(|w, cx| w.click_at("repos.folderPath", point(px(20.), px(15.)), cx));
    cx.press("secondary-a");
    cx.input(&format!("{host_path}/does-not-exist"));
    assert_eq!(
        cx.find("repos.addHostFolder").unwrap().disabled(),
        Some(true)
    );
    cx.click("repos.addHostFolder");
    assert!(api::list_repos(&core, &work).is_empty());
    cx.click("repos.browseHostFolder");
    assert!(cx.find("repos.addHostFolder").is_none());
    assert!(api::list_repos(&core, &work).is_empty());

    cx.update(|w, cx| w.click_at("repos.folderPath", point(px(20.), px(15.)), cx));
    cx.press("secondary-a");
    cx.input(&host_path);
    cx.click("repos.browseHostFolder");
    wait_until(cx, |cx| {
        cx.find("repos.addHostFolder")
            .is_some_and(|button| button.disabled().is_none())
    });
    cx.click("repos.addHostFolder");
    wait_until(cx, |cx| paths(cx) == [host_path.as_str()]);
    let project = row(cx, &host_path).id;
    cx.click(project);

    cx.update(|window, cx| actions::dispatch(window, cx, "vcs.checkout"));
    wait_until(cx, |cx| cx.find("branches.picker").is_some());
    search(cx, "topic", "topic");
    cx.press("enter");
    wait_until(cx, |cx| current_branch(cx).as_deref() == Some("topic"));
    wait_until(cx, |cx| {
        cx.activity(|activity, _| {
            activity
                .notices
                .iter()
                .any(|n| n.title == "Checked out topic" && n.level == Level::Info)
        })
    });

    assert!(api::list_repos(&core, &home).is_empty());
    assert_eq!(api::list_repos(&core, &work)[0].path, host_path);
    assert_eq!(
        api::repo_status(&core, &host_path)
            .unwrap()
            .branch
            .as_deref(),
        Some("topic")
    );
    assert_eq!(cx.settings(|s| s.workspaces.len()), 1);
    assert_eq!(
        cx.sb
            .git(&cx.sb.path("repos/project"), &["branch", "--show-current"]),
        "main"
    );
    host.read(|cx| assert_eq!(Workspace::get(cx).id(), Some(home.as_str())));
    cx.workspace(|w, cx| w.switch_scope(&local, cx));
    wait_until(cx, |cx| label(cx, "workspaces") == local_pill("Default"));
}

#[gpui_kit::test]
fn a_host_session_pull_checks_each_checkout_again_after_the_prompt(cx: &mut TestAppContext) {
    let host = cx.new_app();
    let sandbox = Sandbox::new();
    let project = sandbox.clone_pair("project");
    let editor = sandbox.clone_pair("editor");
    let before = sandbox.git(&project, &["rev-parse", "HEAD"]);
    sandbox.commit(&editor, "g", "incoming\n", "remote");
    sandbox.git(&editor, &["push", "-q"]);
    let repo_path = path(&project);
    api::add_folder(&sandbox.state, None, repo_path.clone()).unwrap();
    let home = sandbox.state.get_settings().workspaces[0].id.clone();
    let Sandbox { dir: _host, state } = sandbox;
    let core = Arc::new(state);
    host.update(|cx| kernel::init(core.clone(), cx));

    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "project");
    });
    let remote =
        host.read(|server| cx.update(|_, cx| Remote::loopback("host".into(), home, server, cx)));
    wait_until(cx, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let scope = cx.update(|_, cx| remote.read(cx).scope().id().clone());
    cx.workspace(|w, cx| w.switch_scope(&scope, cx));
    cx.click("sync.fetch");
    says(cx, "Fetched 1 of 1 repositories", false);
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            Repo::get(cx, &repo_path)
                .and_then(Repo::status)
                .is_some_and(|s| s.behind == 1)
        })
    });
    cx.click("sync.pull");
    assert!(cx.has_pending_prompt());
    let (_, preview) = cx.pending_prompt().unwrap();
    assert!(preview.contains("1 commit behind"));
    std::fs::write(project.join("local"), "new since preview\n").unwrap();
    cx.simulate_prompt_answer("Pull");
    says(cx, "Pulled 0 of 1 repositories", true);
    assert!(
        outcome(cx, &repo_path)
            .unwrap()
            .contains("checkout changed")
    );
    assert_eq!(
        api::repo_status(&core, &repo_path).unwrap().head,
        Some(before)
    );
}

/// Labels of the rows with ids `(id, 0..)`, and whether each is selected.
fn listed(cx: &mut VisualTestContext, id: &'static str) -> Vec<(String, bool)> {
    cx.update(|w, cx| {
        w.render_frame(cx);
        (0usize..)
            .map_while(|i| w.try_find((id, i)))
            .map(|e| {
                (
                    e.label().unwrap_or_default().into(),
                    e.selected() == Some(true),
                )
            })
            .collect()
    })
}

fn labels(cx: &mut VisualTestContext, id: &'static str) -> Vec<String> {
    listed(cx, id).into_iter().map(|r| r.0).collect()
}

fn picked(cx: &mut VisualTestContext) -> Option<String> {
    listed(cx, "branches.picker.row")
        .into_iter()
        .find(|r| r.1)
        .map(|r| r.0)
}

fn picker_state(cx: &mut VisualTestContext) -> String {
    let notices: Vec<_> = cx.activity(|a, _| a.notices.iter().map(|n| n.title.clone()).collect());
    format!(
        "picker={}, repo={:?}, sections={:?}, rows={:?}, picked={:?}, branch={:?}, name={:?}, menu={:?}, notices={notices:?}",
        cx.find("branches.picker").is_some(),
        cx.find("branches.repo")
            .and_then(|e| e.label().map(str::to_owned)),
        labels(cx, "branches.picker.section"),
        labels(cx, "branches.picker.row"),
        picked(cx),
        current_branch(cx),
        cx.find("branches.name").map(|e| e.focused()),
        menu_items(cx),
    )
}

/// Filters the branches picker by `query` and waits until `branch` is the selected row.
fn search(cx: &mut VisualTestContext, query: &str, branch: &str) {
    wait_until_or(
        cx,
        |cx| cx.find("branches.picker.filter").is_some(),
        picker_state,
    );
    if cx
        .find("branches.picker.filter")
        .is_some_and(|f| f.focused() != Some(true))
    {
        cx.press("/");
    }
    cx.input(query);
    wait_until_or(cx, |cx| picked(cx).as_deref() == Some(branch), picker_state);
}

fn branch_of(cx: &TestApp, repo: &str) -> String {
    cx.sb.git(&cx.sb.repo(repo), &["branch", "--show-current"])
}

fn has_branch(cx: &TestApp, repo: &str, branch: &str) -> bool {
    !cx.sb
        .git(&cx.sb.repo(repo), &["branch", "--list", branch])
        .is_empty()
}

fn last_error(cx: &mut VisualTestContext) -> Option<Notice> {
    cx.activity(|s, _| s.notices.iter().rfind(|n| n.level == Level::Error).cloned())
}

#[gpui_kit::test]
fn checkout_over_conflicting_local_changes_keeps_the_stash_and_names_it(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let app = select(cx, "app");
    switch_branch(cx);
    search(cx, "other", "other");
    cx.press("enter");
    assert!(cx.find("branches.picker").is_none());
    wait_until(cx, |cx| last_error(cx).is_some());
    let n = last_error(cx).unwrap();
    let title = "Checked out other, your changes did not apply cleanly";
    assert_eq!(n.title, title);
    let body = n.body.as_deref().unwrap();
    assert!(
        body.contains("Stash kept: detached: main -> other"),
        "{body}"
    );
    assert_eq!(n.repo.as_deref(), Some(app.as_str()));
    assert_eq!(n.files, ["README.md"]);
    assert!(cx.find(("notice", n.id as usize)).unwrap().visible());
    says(cx, title, true);
    wait_until(cx, |cx| current_branch(cx).as_deref() == Some("other"));
    let stashes = cx.sb.git(&cx.sb.repo("app"), &["stash", "list"]);
    assert!(stashes.contains("detached: main -> other"), "{stashes}");
}

#[gpui_kit::test]
fn deleting_an_unmerged_branch_lists_its_commits_and_asks_first(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    open_repositories(cx);
    select(cx, "app");
    // The VCS palette is V3's: its Delete Branch runs this action.
    assert!(cx.update(|w, cx| actions::run(w, cx, "vcs.deleteBranch")));
    settle(cx);
    assert_eq!(label(cx, "branches.picker"), "Delete Branch");
    search(cx, "spike", "spike");
    cx.press("enter");
    wait_until(cx, |cx| {
        label(cx, "overlay.panel") == "spike is not fully merged"
    });
    let commits = labels(cx, "branches.commit");
    assert!(
        commits.iter().any(|c| c.contains("spike work")),
        "{commits:?}"
    );
    assert!(has_branch(cx, "app", "spike"));
    assert_eq!(cx.find("branches.cancel").unwrap().focused(), Some(true));
    assert_ne!(cx.find("branches.force").unwrap().focused(), Some(true));
    cx.press("enter");
    assert!(cx.find("branches.picker").is_some());
    assert!(has_branch(cx, "app", "spike"));
    cx.press("escape");
    cx.click("rail.review");
    assert!(cx.find("review.page").is_some());
    assert!(cx.update(|w, cx| actions::run(w, cx, "vcs.deleteBranch")));
    settle(cx);
    assert!(cx.find("branches.picker").is_some());
    search(cx, "spike", "spike");
    cx.press("enter");
    wait_until(cx, |cx| {
        label(cx, "overlay.panel") == "spike is not fully merged"
    });
    assert_eq!(cx.find("branches.cancel").unwrap().focused(), Some(true));
    cx.press("enter");
    assert!(cx.find("branches.picker").is_some());
    assert!(has_branch(cx, "app", "spike"));
    cx.press("enter");
    wait_until(cx, |cx| {
        label(cx, "overlay.panel") == "spike is not fully merged"
    });
    cx.click("branches.force");
    says(cx, "Deleted branch spike", false);
    assert!(!has_branch(cx, "app", "spike"));
}

#[gpui_kit::test]
fn a_new_branch_named_dash_d_is_refused_and_its_start_branch_survives(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    select(cx, "app");
    switch_branch(cx);
    search(cx, "other", "other");
    cx.press("right");
    let items = labels(cx, "branches.actions.row");
    let i = items.iter().position(|l| l == "New branch from here…");
    cx.click((
        "branches.actions.row",
        i.unwrap_or_else(|| panic!("{items:?}")),
    ));
    assert_eq!(
        cx.find("branches.name").unwrap().placeholder(),
        Some("Branch name")
    );
    cx.input("-D");
    cx.click("branches.create");

    wait_until(cx, |cx| last_error(cx).is_some());
    let n = last_error(cx).unwrap();
    assert_eq!(n.title, "Branch operation failed");
    let body = n.body.unwrap_or_default();
    assert!(body.contains(r#"invalid name: "-D""#), "{body}");
    assert!(has_branch(cx, "app", "other"));
}

#[gpui_kit::test]
fn enter_checks_out_the_first_matching_branch(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    select(cx, "lib");
    switch_branch(cx);
    search(cx, "main", "main");
    cx.press("enter");
    wait_until(cx, |cx| current_branch(cx).as_deref() == Some("main"));
    assert_eq!(branch_of(cx, "lib"), "main");
}

fn upstream(cx: &TestApp, repo: &str, branch: &str) -> String {
    let rev = format!("{branch}@{{u}}");
    cx.sb
        .git(&cx.sb.repo(repo), &["rev-parse", "--abbrev-ref", &rev])
}

#[gpui_kit::test]
fn the_current_branch_opens_its_menu_whose_keys_clamp_run_and_go_back(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    select(cx, "lib");
    switch_branch(cx);
    wait_until(cx, |cx| picked(cx).is_some());
    cx.press("/");
    cx.input("zzz");
    assert!(picked(cx).is_none());
    for _ in 0..3 {
        cx.press("backspace");
    }
    search(cx, "feature", "feature");
    cx.press("enter");
    assert_eq!(label(cx, "branches.actions"), "feature");
    let items = ["New branch from here…", "Set Tracking Branch…"];
    assert_eq!(labels(cx, "branches.actions.row"), items);
    cx.press("left");
    assert_eq!(
        cx.find("branches.picker.filter").unwrap().value(),
        Some("feature")
    );
    cx.press("right");
    for _ in 0..3 {
        cx.press("down");
    }
    let selected = listed(cx, "branches.actions.row")
        .into_iter()
        .position(|i| i.1);
    assert_eq!(selected, Some(1));

    cx.press("enter");
    assert_eq!(label(cx, "branches.track"), "Tracking branch for feature");
    cx.input("main");
    assert_eq!(labels(cx, "branches.track.row"), ["origin/main"]);
    cx.press("enter");
    let tracks = |cx: &mut VisualTestContext| {
        let row = cx.find(("branches.picker.row", 0usize));
        row.and_then(|r| r.description().map(String::from))
    };
    wait_until(cx, |cx| tracks(cx).as_deref() == Some("origin/main"));
    assert_eq!(upstream(cx, "lib", "feature"), "origin/main");
    assert_eq!(picked(cx).as_deref(), Some("feature"));
    cx.press("right");
    let items = labels(cx, "branches.actions.row");
    let unset = items.iter().position(|l| l == "Unset Tracking Branch");
    cx.click((
        "branches.actions.row",
        unset.unwrap_or_else(|| panic!("{items:?}")),
    ));
    wait_until(cx, |cx| picked(cx).is_some() && tracks(cx).is_none());
    cx.press("escape");
    assert!(cx.find("branches.picker").is_none());
    assert_eq!(branch_of(cx, "lib"), "feature");
}

#[gpui_kit::test]
fn new_branch_opens_the_form_and_an_unticked_checkout_leaves_head(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    open_repositories(cx);
    select(cx, "lib");
    assert!(cx.update(|w, cx| actions::run(w, cx, "vcs.newBranch")));
    settle(cx);
    assert_eq!(label(cx, "overlay.panel"), "New branch from feature");
    assert_eq!(cx.find("branches.name").unwrap().focused(), Some(true));
    assert_eq!(cx.find("branches.checkout").unwrap().checked(), Some(true));
    cx.click("branches.checkout");
    assert_eq!(cx.find("branches.checkout").unwrap().checked(), Some(false));
    cx.click("branches.name");
    cx.input("topic");
    cx.press("enter");
    says(cx, "Created branch topic", false);
    assert!(cx.find("branches.name").is_none());
    assert!(has_branch(cx, "lib", "topic"));
    assert_eq!(branch_of(cx, "lib"), "feature");
}

#[gpui_kit::test]
fn recent_lists_the_branch_left_and_a_remote_branch_checks_out_tracking_it(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        layout(sb);
        let lib = sb.repo("lib");
        sb.git(&lib, &["push", "-q", "origin", "HEAD:refs/heads/topic"]);
        sb.git(&lib, &["fetch", "-q"]);
    });
    select(cx, "lib");
    switch_branch(cx);
    search(cx, "main", "main");
    cx.press("enter");
    // Checkout refreshes Repo::status before finish_checkout records Recent and posts its notice.
    wait_until_or(
        cx,
        |cx| {
            current_branch(cx).as_deref() == Some("main")
                && cx.activity(|a, _| a.notices.iter().any(|n| n.title == "Checked out main"))
        },
        picker_state,
    );

    switch_branch(cx);
    wait_until_or(cx, |cx| picked(cx).is_some(), picker_state);
    assert_eq!(
        labels(cx, "branches.picker.section"),
        ["Recent", "Local", "Remote"]
    );
    assert_eq!(labels(cx, "branches.picker.row"), ["feature"]);
    cx.press("tab");
    assert_eq!(labels(cx, "branches.picker.row"), ["feature", "main"]);
    cx.press("tab");
    assert_eq!(
        labels(cx, "branches.picker.row"),
        ["origin/main", "origin/topic"]
    );
    cx.press("p");
    assert!(cx.find("branches.picker").is_none());
    says(cx, "lib: pruned stale remote branches", false);

    switch_branch(cx);
    search(cx, "topic", "origin/topic");
    cx.press("enter");
    wait_until_or(
        cx,
        |cx| {
            current_branch(cx).as_deref() == Some("topic")
                && cx.activity(|a, _| a.notices.iter().any(|n| n.title == "Checked out topic"))
        },
        picker_state,
    );
    assert_eq!(upstream(cx, "lib", "topic"), "origin/topic");
}

#[gpui_kit::test]
fn deleting_a_remote_branch_asks_first_then_runs_as_an_op(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        layout(sb);
        let lib = sb.repo("lib");
        sb.git(&lib, &["push", "-q", "origin", "HEAD:refs/heads/topic"]);
        sb.git(&lib, &["fetch", "-q"]);
    });
    select(cx, "lib");
    switch_branch(cx);
    search(cx, "topic", "origin/topic");
    cx.press("right");
    let items = ["Checkout", "New branch from here…", "Delete on Remote…"];
    assert_eq!(labels(cx, "branches.actions.row"), items);
    cx.click(("branches.actions.row", 2usize));
    assert_eq!(label(cx, "overlay.panel"), "Delete topic on origin?");
    assert_eq!(cx.find("branches.cancel").unwrap().focused(), Some(true));
    assert_ne!(cx.find("branches.confirm").unwrap().focused(), Some(true));
    cx.press("enter");
    assert_eq!(label(cx, "branches.actions"), "origin/topic");
    cx.click(("branches.actions.row", 2usize));
    cx.press("tab");
    assert_eq!(cx.find("branches.confirm").unwrap().focused(), Some(true));
    cx.press("enter");
    assert!(cx.find("branches.picker").is_none());
    says(cx, "Deleted origin/topic on the remote", false);
    let origin = cx.sb.root().join("origin.git");
    assert_eq!(cx.sb.git(&origin, &["branch", "--list", "topic"]), "");
}

/// Opens `select` again when a reload made it anew, closed, before the option showed.
fn click_option(cx: &mut VisualTestContext, select: impl Into<ElementId>, option: &str) {
    let (select, option) = (
        select.into(),
        ElementId::Name(format!("option:{option}").into()),
    );
    wait_until(cx, |cx| {
        cx.find(select.clone()).is_some() && {
            cx.click(select.clone());
            cx.find(option.clone()).is_some()
        }
    });
    cx.click(option);
}

/// Account row `i`'s check state.
fn check_of(cx: &mut VisualTestContext, i: usize) -> String {
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.try_find(("accounts.row", i))?;
        let state = w.within(("accounts.row", i)).try_find("state");
        state.and_then(|s| s.label().map(String::from))
    })
    .unwrap_or_default()
}

fn in_account(cx: &mut VisualTestContext, i: usize, id: &'static str) {
    click_in(cx, &ElementId::from(("accounts.row", i)), id);
}

fn type_into(cx: &mut VisualTestContext, id: &'static str, text: &str) {
    cx.click(id);
    cx.input(text);
}

fn requested(fake: &Forge, path: &str) -> bool {
    fake.requests().iter().any(|r| r.path == path)
}

/// The app over a fake forge whose accounts are Fake GitLab and Fake GitHub, with Settings open.
fn open_accounts(cx: &mut TestAppContext) -> (TestApp, Forge) {
    let mut fake = None;
    let seed = || Seed {
        user: "tester".into(),
        projects: vec![],
    };
    let mut app = open_app_with(cx, |sb| fake = Some(forge(sb, seed())));
    app.update(|_, cx| settings::open(cx, "accounts"));
    wait_until(&mut app, |cx| labels(cx, "accounts.row").len() == 2);
    (app, fake.unwrap())
}

#[gpui_kit::test]
fn settings_saves_from_either_window_reach_the_host(cx: &mut TestAppContext) {
    let mut host_app = cx.new_app();
    let sandbox = Sandbox::new();
    let home = api::save_workspace(&sandbox.state, "Home".into(), None).unwrap();
    let fake = Forge::start().unwrap();
    fake.reset(Seed {
        user: "tester".into(),
        projects: vec![],
    });
    let mut host = boot_app(&mut host_app, &sandbox);
    let mut client = open_app(cx);
    let remote = host_app.read(|server| {
        client.update(|_, cx| Remote::loopback("home".into(), home.clone(), server, cx))
    });
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let scope = client.update(|_, cx| remote.read(cx).scope().id().clone());
    client.workspace(|w, cx| w.switch_scope(&scope, cx));
    host.update(|_, cx| settings::open(cx, "accounts"));
    client.update(|_, cx| settings::open(cx, "accounts"));
    client.click("accounts.add");
    click_option(&mut client, "accounts.provider", "GitLab self-hosted");
    type_into(&mut client, "accounts.base", &fake.gitlab());
    type_into(&mut client, "accounts.user", "tester");
    type_into(&mut client, "accounts.label", "Home forge");
    type_into(&mut client, "accounts.token", "gitlab-token");
    client.click("accounts.save");
    wait_until(&mut client, |cx| check_of(cx, 0) == "Token ok: tester");
    wait_until(&mut host, |cx| labels(cx, "accounts.row") == ["Home forge"]);
    let account = api::list_accounts(&sandbox.state).unwrap().remove(0);
    assert_eq!(
        sandbox.state.tokens.get(&account.id).unwrap().as_deref(),
        Some("gitlab-token")
    );
    assert_eq!(client.sb.state.tokens.get(&account.id).unwrap(), None);
    assert!(api::list_accounts(&client.sb.state).unwrap().is_empty());

    in_account(&mut host, 0, "edit");
    type_into(&mut host, "accounts.label", " updated");
    host.click("accounts.save");
    wait_until(&mut client, |cx| {
        labels(cx, "accounts.row") == ["Home forge updated"]
    });
    in_account(&mut client, 0, "verify");
    wait_until(&mut client, |cx| check_of(cx, 0) == "Token ok: tester");

    host.click("settings.nav.git");
    client.click("settings.nav.git");
    let seconds = "settings.autoFetchSeconds";
    wait_until(&mut host, |cx| {
        cx.find(seconds)
            .is_some_and(|field| field.value() == Some("300"))
    });
    host.click(seconds);
    host.press("secondary-a");
    host.input("0");
    host.click("settings.applyAutoFetch");
    wait_until(&mut client, |cx| {
        cx.find(seconds)
            .is_some_and(|field| field.value() == Some("0"))
    });
    assert_eq!(
        client.settings(detached_core::git::pull::auto_fetch_seconds),
        300
    );
}

#[gpui_kit::test]
fn settings_opens_from_its_chord_and_the_strip_and_closes_on_escape_close_and_the_scrim(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app(cx);
    cx.press("secondary-,");
    assert!(cx.find("settings").unwrap().visible());
    cx.press("escape");
    assert!(cx.find("settings").is_none());
    cx.click("rail.settings");
    assert!(cx.find("settings").is_some());
    cx.click("settings.close");
    assert!(cx.find("settings").is_none());
    cx.click("rail.settings");
    cx.update(|w, cx| w.click_at("settings.scrim", point(px(4.), px(4.)), cx));
    settle(cx);
    assert!(cx.find("settings").is_none());

    cx.update(|_, cx| settings::open(cx, "git"));
    wait_until(cx, |cx| cx.find("settings.env").is_some());
    let env = label(cx, "settings.env");
    assert!(
        env.starts_with("git version ") && env.contains(" · "),
        "{env}"
    );
    assert!(cx.find("settings.git").unwrap().visible());
}

#[gpui_kit::test]
fn an_account_saved_with_a_token_is_checked_against_the_forge_and_a_bad_token_fails(
    cx: &mut TestAppContext,
) {
    let (mut app, fake) = open_accounts(cx);
    let cx = &mut app;
    assert_eq!(labels(cx, "accounts.row"), ["Fake GitLab", "Fake GitHub"]);
    cx.click("accounts.add");
    click_option(cx, "accounts.provider", "GitLab self-hosted");
    assert_eq!(cx.find("accounts.base").unwrap().value(), Some(""));
    type_into(cx, "accounts.base", &fake.gitlab());
    type_into(cx, "accounts.user", "tester");
    type_into(cx, "accounts.token", "gitlab-token");
    cx.click("accounts.save");
    wait_until(cx, |cx| check_of(cx, 2) == "Token ok: tester");
    assert!(cx.find("accounts.form").is_none());
    assert_eq!(labels(cx, "accounts.row")[2], fake.gitlab());
    assert!(requested(&fake, "/gitlab/api/v4/user"));

    in_account(cx, 1, "verify");
    wait_until(cx, |cx| check_of(cx, 1) == "Token ok: tester");
    assert!(requested(&fake, "/ghe/api/v3/user"));

    in_account(cx, 0, "edit");
    type_into(cx, "accounts.token", "nope");
    cx.press("enter");
    wait_until(cx, |cx| {
        check_of(cx, 0) == "Check failed (401): Unauthorized"
    });
}

#[gpui_kit::test]
fn an_edit_without_a_token_keeps_it_remove_asks_first_and_the_provider_fixes_the_base(
    cx: &mut TestAppContext,
) {
    let (mut app, _fake) = open_accounts(cx);
    let cx = &mut app;
    in_account(cx, 1, "edit");
    let token = cx.find("accounts.token").unwrap();
    let keep = "Leave empty to keep the stored token";
    assert_eq!(token.placeholder(), Some(keep));
    type_into(cx, "accounts.label", " at work");
    cx.click("accounts.save");
    wait_until(cx, |cx| {
        labels(cx, "accounts.row")[1] == "Fake GitHub at work"
    });
    assert_eq!(check_of(cx, 1), "", "no token, no check");
    in_account(cx, 1, "verify");
    wait_until(cx, |cx| check_of(cx, 1) == "Token ok: tester");

    in_account(cx, 0, "remove");
    assert_eq!(labels(cx, "accounts.row").len(), 2);
    in_account(cx, 0, "cancel");
    in_account(cx, 0, "remove");
    in_account(cx, 0, "confirm");
    wait_until(cx, |cx| {
        labels(cx, "accounts.row") == ["Fake GitHub at work"]
    });

    let base = |cx: &mut VisualTestContext| {
        let base = cx.find("accounts.base").unwrap();
        base.value().unwrap_or_default().to_string()
    };
    cx.click("accounts.add");
    type_into(cx, "accounts.base", "x");
    assert_eq!(base(cx), "https://github.com", "locked");
    assert_eq!(
        cx.find("accounts.user").unwrap().placeholder(),
        Some("Your login")
    );
    let token = cx.find("accounts.token").unwrap();
    assert_eq!(token.placeholder(), Some("Personal access token"));
    click_option(cx, "accounts.provider", "GitLab.com");
    type_into(cx, "accounts.base", "x");
    assert_eq!(base(cx), "https://gitlab.com", "locked");
    assert_eq!(
        cx.find("accounts.user").unwrap().placeholder(),
        Some("oauth2")
    );
    click_option(cx, "accounts.provider", "GitHub Enterprise");
    assert_eq!(base(cx), "");
    type_into(cx, "accounts.base", "https://ghe.example.com");
    assert_eq!(base(cx), "https://ghe.example.com");
    cx.click("accounts.cancel");
    assert!(cx.find("accounts.form").is_none());
}

#[gpui_kit::test]
fn the_settings_close_button_stands_clear_of_each_page_s_own_button(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    for (page, button) in [
        ("accounts", "accounts.add"),
        ("chat", "chat.defaults.save"),
        ("remote", "settings.remote.setup"),
        ("env", "env.new"),
        ("plugins", "plugins.catalog.browse"),
    ] {
        cx.update(|_, cx| settings::open(cx, page));
        wait_until(cx, |cx| cx.find(button).is_some());
        let button = cx.find(button).unwrap().bounds();
        let close = cx.find("settings.close").unwrap().bounds();
        assert!(
            button.right() < close.left(),
            "{page}: {button:?} {close:?}"
        );
    }
}

#[gpui_kit::test]
fn settings_opened_over_a_popup_takes_the_clicks(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let app = path(cx.sb.repo("app"));
    cx.workspace(|w, cx| w.set_current(Some(app), cx));
    wait_until(cx, |cx| ready(cx, "branches"));
    cx.click("branches");
    wait_until(cx, |cx| cx.find("branches.picker").is_some());
    cx.press("secondary-,");
    assert!(cx.find("branches.picker").is_none());
    cx.click("settings.close");
    assert!(cx.find("settings").is_none());
}

/// Saves a GitHub account labeled Mine through core.
fn save_mine(cx: &mut VisualTestContext) {
    let input = AccountInput {
        id: None,
        provider: Provider::Github,
        base_url: "https://github.com".into(),
        username: "me".into(),
        label: "Mine".into(),
        token: None,
    };
    let core = cx.update(|_, cx| kernel::core(cx).clone());
    api::save_account(&core, input).unwrap();
}

#[gpui_kit::test]
fn focus_coming_into_accounts_reloads_them(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    // Focus events need an active window.
    cx.update(|w, _| w.activate_window());
    cx.update(|_, cx| settings::open(cx, "accounts"));
    wait_until(cx, |cx| cx.find("accounts.empty").is_some());
    save_mine(cx);
    cx.click("accounts.add");
    cx.click("accounts.user");
    wait_until(cx, |cx| labels(cx, "accounts.row") == ["Mine"]);
}

#[gpui_kit::test]
fn an_applied_git_path_shows_its_env_and_settings_load_what_they_can_with_it_broken(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, layout);
    open_repositories(cx);
    let lib = path(cx.sb.repo("lib"));
    let id = row(cx, &lib).id;
    click_in(cx, &id, "remove");
    wait_until(cx, |cx| !paths(cx).contains(&lib));
    select(cx, "app");
    save_mine(cx);
    cx.update(|_, cx| settings::open(cx, "git"));
    wait_until(cx, |cx| cx.find("settings.env").is_some());
    let git = path(cx.sb.root().join("no-git"));
    type_into(cx, "settings.gitPath", &git);
    cx.click("settings.apply");
    wait_until(cx, |cx| label(cx, "settings.env") == format!(" · {git}"));

    cx.click("settings.close");
    cx.update(|_, cx| settings::open(cx, "git"));
    let field = |cx: &mut VisualTestContext| {
        let f = cx.find("settings.gitPath");
        f.and_then(|f| f.value().map(String::from))
    };
    wait_until(cx, |cx| field(cx) == Some(git.clone()));
    cx.click("settings.nav.accounts");
    assert_eq!(labels(cx, "accounts.row"), ["Mine"]);
    cx.click("settings.nav.workspace");
    assert_eq!(label(cx, ("settings.excluded", 0usize)), lib);
    cx.click(("settings.nav.project", 0usize));
    wait_until(cx, |cx| said(cx).is_some_and(|s| s.error));
}

#[gpui_kit::test]
fn git_settings_turn_auto_fetch_off(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.update(|_, cx| settings::open(cx, "git"));
    let field = "settings.autoFetchSeconds";
    wait_until(app, |app| {
        app.find(field).is_some_and(|e| e.value() == Some("300"))
    });
    app.click(field);
    app.press("secondary-a");
    app.input("0");
    app.click("settings.applyAutoFetch");
    wait_until(app, |app| {
        app.update(|_, cx| {
            detached_core::git::pull::auto_fetch_seconds(kernel::settings::Settings::get(cx)) == 0
        })
    });
    app.click("settings.close");
    app.update(|_, cx| settings::open(cx, "git"));
    wait_until(app, |app| {
        app.find(field).is_some_and(|e| e.value() == Some("0"))
    });
}

#[gpui_kit::test]
fn an_unreadable_accounts_file_is_said_in_accounts_and_in_the_status_bar(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    std::fs::write(cx.sb.state.config_dir.join("accounts.json"), "{").unwrap();
    cx.update(|_, cx| settings::open(cx, "accounts"));
    wait_until(cx, |cx| cx.find("accounts.error").is_some());
    let said = said(cx).unwrap();
    assert!(said.error);
    assert_eq!(label(cx, "accounts.error"), said.text);
    cx.click("settings.nav.git");
    assert!(cx.find("settings.env").is_some());
}

#[gpui_kit::test]
fn a_repo_removed_from_the_list_is_restored_from_settings(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    open_repositories(cx);
    let api = path(cx.sb.repo("group/api"));
    let id = row(cx, &api).id;
    click_in(cx, &id, "remove");
    wait_until(cx, |cx| !paths(cx).contains(&api));
    cx.press("secondary-,");
    cx.click("settings.nav.workspace");
    wait_until(cx, |cx| label(cx, ("settings.excluded", 0usize)) == api);
    let restore = ElementId::from(("settings.excluded", 0usize));
    click_in(cx, &restore, "restore");
    wait_until(cx, |cx| paths(cx).contains(&api));
    wait_until(cx, |cx| cx.find(("settings.excluded", 0usize)).is_none());
}

#[gpui_kit::test]
fn the_account_for_a_repo_persists_and_its_merge_requests_name_the_automatic_account(
    cx: &mut TestAppContext,
) {
    let (mut app, _fake, _) = open_forge(cx);
    let cx = &mut app;
    let gitlab = path(cx.sb.forge_dir().join("gitlab"));
    let current = gitlab.clone();
    cx.workspace(|w, cx| w.set_current(Some(current), cx));
    cx.update(|_, cx| settings::open(cx, "repository"));
    let value = |cx: &mut VisualTestContext, id: ElementId| {
        let e = cx.find(id);
        e.and_then(|e| e.value().map(String::from))
    };
    let account = ElementId::from(("settings.account", 0usize));
    wait_until(cx, |cx| value(cx, account.clone()).is_some());
    assert_eq!(value(cx, account.clone()).as_deref(), Some("Fake GitLab"));
    let chosen = |cx: &mut VisualTestContext| {
        let (core, repo) = (cx.update(|_, cx| kernel::core(cx).clone()), gitlab.clone());
        api::get_settings(&core).repo_accounts.get(&repo).cloned()
    };
    assert_eq!(chosen(cx), None, "found, not chosen");
    click_option(cx, account.clone(), "Fake GitLab");
    let core = cx.update(|_, cx| kernel::core(cx).clone());
    let id = api::list_accounts(&core).unwrap()[0].id.clone();
    wait_until(cx, |cx| chosen(cx).as_ref() == Some(&id));
    click_option(cx, account.clone(), "Automatic");
    wait_until(cx, |cx| chosen(cx).is_none());

    let remote = value(cx, "settings.mrRemote".into());
    assert_eq!(remote.as_deref(), Some("Automatic (origin)"));
    let host = value(cx, ("settings.forgeAccount", 0usize).into());
    assert_eq!(host.as_deref(), Some("Automatic (Fake GitLab)"));
}

#[gpui_kit::test]
fn the_settings_nav_shows_one_page_and_keymap_lists_each_action_with_its_chord(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app(cx);
    cx.press("secondary-,");
    let on = |cx: &mut VisualTestContext, id: &'static str| cx.find(id).unwrap().selected();
    assert_eq!(on(cx, "settings.nav.appearance"), Some(true));
    assert!(cx.find("settings.appearance").is_some());
    cx.click("settings.nav.keymap");
    assert_eq!(on(cx, "settings.nav.keymap"), Some(true));
    assert_eq!(on(cx, "settings.nav.appearance"), Some(false));
    assert!(
        cx.find("settings.appearance").is_none(),
        "one page at a time"
    );
    let row = cx.find("keymap.app.settings").unwrap();
    let chord = if cfg!(target_os = "macos") {
        "⌘,"
    } else {
        "Ctrl+,"
    };
    assert_eq!(
        (row.label(), row.description()),
        (Some("Settings…"), Some(chord))
    );
    assert_eq!(cx.find("keymap.vcs.fetch").unwrap().description(), Some(""));
    let file = path(cx.sb.state.config_dir.join("keymap.json"));
    assert_eq!(label(cx, "settings.keymapFile"), file);
    cx.update(|_, cx| settings::open(cx, "git"));
    assert_eq!(on(cx, "settings.nav.git"), Some(true));
}

#[gpui_kit::test]
fn the_sidebar_filter_keeps_matching_repos_in_their_folders_and_escape_clears_it(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        for n in ["console/api", "console/web", "top"] {
            repo(sb, n);
        }
    });
    open_repositories(cx);
    let shown = |cx: &mut VisualTestContext| -> Vec<String> {
        rows(cx).into_iter().map(|r| r.label).collect()
    };
    let all = ["repos", "console", "api", "web", "top"];
    assert_eq!(shown(cx), all);
    type_into(cx, "sidebar.filter", "WEB");
    assert_eq!(shown(cx), ["repos", "console", "web"]);
    cx.input("x");
    assert!(shown(cx).is_empty());
    assert_eq!(label(cx, "sidebar.empty"), "No repository matches.");
    cx.press("escape");
    assert_eq!(shown(cx), all);
}

#[gpui_kit::test]
fn branch_trigger_stays_visible_without_shift_and_sync_tooltip_names_session_scope(
    cx: &mut TestAppContext,
) {
    let mut session = String::new();
    let mut app_path = String::new();
    let cx = &mut open_app_with(cx, |sb| {
        std::fs::write(
            sb.state.config_dir.join("keymap.json"),
            r#"{"vcs.fetchAll": "Cmd+Alt+F", "vcs.pullAll": "Cmd+Alt+P"}"#,
        )
        .unwrap();
        let app = sb.clone_pair("app");
        app_path = path(&app);
        api::add_folder(&sb.state, None, app_path.clone()).unwrap();
        sb.commit(&app, "ahead.txt", "1\n", "ahead");
        let tree = path(sb.path("work"));
        sb.git(&app, &["worktree", "add", "-b", "work", &tree]);
        let workspace = &sb.state.get_settings().workspaces[0].id;
        session = sessions::adopt(&sb.state, workspace, "Work", &[tree])
            .unwrap()
            .id;
    });
    cx.simulate_resize(size(px(1400.), px(900.)));
    cx.workspace(|w, cx| w.set_current(Some(app_path.clone()), cx));
    wait_until(cx, |cx| {
        cx.find("branches")
            .is_some_and(|e| e.visible() && e.label() == Some("main ↑1"))
    });
    let before = cx.find("branches").unwrap().bounds();
    cx.click("branches");
    wait_until(cx, |cx| cx.find("branches.picker").is_some());
    assert_eq!(
        cx.find("branches").unwrap().bounds(),
        before,
        "opening branches picker must not shift the trigger"
    );
    cx.press("escape");

    cx.workspace(|w, cx| w.switch_session(&session, cx));
    settle(cx);
    let fetch_tip = cx
        .find("sync.fetch")
        .unwrap()
        .description()
        .unwrap()
        .to_string();
    let pull_tip = cx
        .find("sync.pull")
        .unwrap()
        .description()
        .unwrap()
        .to_string();
    assert_eq!(fetch_tip, "Fetch 1 repository in Work");
    assert_eq!(pull_tip, "Pull 1 repository in Work");
}

#[gpui_kit::test]
fn branches_and_workspaces_popups_stay_bounded_with_long_names_and_many_entries(
    cx: &mut TestAppContext,
) {
    let long_branch = "feature/very-long-branch-name-that-would-overflow-the-branches-popup-header";
    let long_author = "Alexandria Bartholomew-Constantinople-Longauthorname";
    let long_subject =
        "Implement a very long commit subject line that should truncate cleanly next to author";
    let cx = &mut open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        let r = repo(sb, "app");
        sb.git(&r, &["checkout", "-q", "-b", long_branch]);
        std::fs::write(r.join("work.txt"), "1\n").unwrap();
        sb.git(&r, &["add", "work.txt"]);
        sb.git(
            &r,
            &[
                "-c",
                &format!("user.name={long_author}"),
                "-c",
                "user.email=long@example.com",
                "commit",
                "-q",
                "-m",
                long_subject,
            ],
        );
        sb.git(&r, &["checkout", "-q", "main"]);
        for i in 0..24 {
            api::save_workspace(
                &sb.state,
                format!("Workspace {i:02} with a very long display name"),
                None,
            )
            .unwrap();
        }
    });
    let app_path = path(cx.sb.path("repos/app"));
    cx.workspace(|w, cx| w.set_current(Some(app_path), cx));
    cx.simulate_resize(size(px(900.), px(520.)));

    // Branches picker actions & not-merged sheet keep summary and commit rows inside the overlay.
    cx.click("branches");
    wait_until(cx, |cx| cx.find("branches.picker").is_some());
    search(cx, "very-long", long_branch);
    cx.press("right");
    wait_until(cx, |cx| cx.find("branches.summary").is_some());
    let panel = cx.find("overlay.panel").unwrap().bounds();
    let summary = cx.find("branches.summary").unwrap().bounds();
    assert!(summary.size.width > px(40.));
    assert!(summary.right() <= panel.right() + px(1.));

    let items = labels(cx, "branches.actions.row");
    let del = items.iter().position(|l| l == "Delete").unwrap();
    cx.click(("branches.actions.row", del));
    wait_until(cx, |cx| cx.find(("branches.commit", 0usize)).is_some());
    let panel = cx.find("overlay.panel").unwrap().bounds();
    let commit = cx.find(("branches.commit", 0usize)).unwrap().bounds();
    let subject = cx.find(("branches.subject", 0usize)).unwrap().bounds();
    let author = cx.find(("branches.author", 0usize)).unwrap().bounds();
    assert!(commit.right() <= panel.right() + px(1.));
    assert!(subject.size.width > px(40.));
    assert!(author.size.width <= ui::theme::repos::author_max() + px(1.));
    assert!(author.right() <= commit.right() + px(1.));
    cx.press("escape");
    wait_until(cx, |cx| cx.find("branches.picker").is_none());

    // Places popover caps height at 70% of viewport and pins its footer inside the viewport.
    cx.click("workspaces");
    wait_until(cx, |cx| cx.find("places").is_some());
    let ws_popup = cx.find("places").unwrap().bounds();
    let footer = cx.find("places.footer").unwrap().bounds();
    assert!(ws_popup.bottom() <= px(520.));
    assert!(ws_popup.size.height <= px(520. * 0.7 + 2.));
    assert!(footer.bottom() <= px(520.));
    let row0 = cx.find(("places.row", 0usize)).unwrap().bounds();
    assert!(row0.right() <= ws_popup.right() + px(1.));
}

#[gpui_kit::test]
fn branches_picker_open_for_top_bar_prefix_and_sidebar_menu_keep_current_repo(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        let api = repo(sb, "api");
        sb.git(&api, &["branch", "api-feat"]);
        let web = repo(sb, "web");
        sb.git(&web, &["branch", "web-feat"]);
    });
    let api = path(cx.sb.path("repos/api"));
    let web = path(cx.sb.path("repos/web"));
    cx.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    wait_until_or(
        cx,
        |cx| {
            cx.find("branches")
                .and_then(|e| e.label().map(String::from))
                .as_deref()
                == Some("api · main")
        },
        |cx| {
            format!(
                "branches={:?}",
                cx.find("branches")
                    .and_then(|e| e.label().map(str::to_owned))
            )
        },
    );

    // Open `branches.repo`: Escape closes only the dropdown, second Escape closes the picker.
    cx.click("branches");
    wait_until_or(
        cx,
        |cx| cx.find("branches.repo").is_some() && picked(cx).is_some(),
        picker_state,
    );
    assert_eq!(cx.find("branches.repo").unwrap().label(), Some("api"));
    cx.click("branches.repo");
    wait_until_or(
        cx,
        |cx| cx.find(("menu.item", 0usize)).is_some(),
        picker_state,
    );
    cx.press("escape");
    settle(cx);
    assert!(cx.find(("menu.item", 0usize)).is_none());
    assert!(cx.find("branches.picker").is_some());
    cx.press("escape");
    settle(cx);
    assert!(cx.find("branches.picker").is_none());

    // Keyboard navigation in `branches.repo` picks `web`.
    cx.click("branches");
    wait_until_or(
        cx,
        |cx| cx.find("branches.repo").is_some() && picked(cx).is_some(),
        picker_state,
    );
    cx.click("branches.repo");
    wait_until_or(
        cx,
        |cx| cx.find(("menu.item", 0usize)).is_some(),
        picker_state,
    );
    cx.press("down");
    cx.press("down");
    cx.press("enter");
    settle(cx);
    assert_eq!(cx.find("branches.repo").unwrap().label(), Some("web"));
    wait_until_or(
        cx,
        |cx| labels(cx, "branches.picker.row").contains(&"web-feat".to_string()),
        picker_state,
    );
    pick_repo(cx, "branches.repo", "web");
    search(cx, "web-feat", "web-feat");
    cx.press("enter");
    wait_until_or(
        cx,
        |cx| {
            cx.update(|_, cx| Repo::get(cx, &web)?.status()?.branch.clone())
                .as_deref()
                == Some("web-feat")
                && cx.activity(|a, _| a.notices.iter().any(|n| n.title == "Checked out web-feat"))
        },
        |cx| {
            format!(
                "web_branch={:?}, {}",
                cx.update(|_, cx| Repo::get(cx, &web).and_then(|r| r.status()?.branch.clone())),
                picker_state(cx)
            )
        },
    );
    assert_eq!(
        cx.sb
            .git(&cx.sb.path("repos/web"), &["branch", "--show-current"]),
        "web-feat"
    );
    assert_eq!(
        cx.sb
            .git(&cx.sb.path("repos/api"), &["branch", "--show-current"]),
        "main"
    );
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );

    // Right-clicking `web` in Repositories and opening Branches… targets `web` without switching `current()`.
    open_repositories(cx);
    let id = row(cx, &web).id;
    cx.update(|w, cx| w.right_click(id, cx));
    settle(cx);
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );
    cx.update(|w, cx| assert!(menu::pick("Branches…", w, cx)));
    wait_until_or(cx, |cx| cx.find("branches.repo").is_some(), picker_state);
    assert_eq!(cx.find("branches.repo").unwrap().label(), Some("web"));
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );
    wait_until_or(
        cx,
        |cx| labels(cx, "branches.picker.row").contains(&"main".to_string()),
        picker_state,
    );
    search(cx, "main", "main");
    cx.press("enter");
    wait_until_or(
        cx,
        |cx| {
            cx.update(|_, cx| Repo::get(cx, &web)?.status()?.branch.clone())
                .as_deref()
                == Some("main")
        },
        |cx| {
            format!(
                "web_branch={:?}, {}",
                cx.update(|_, cx| Repo::get(cx, &web).and_then(|r| r.status()?.branch.clone())),
                picker_state(cx)
            )
        },
    );
    assert_eq!(
        cx.sb
            .git(&cx.sb.path("repos/web"), &["branch", "--show-current"]),
        "main"
    );
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(api)
    );
}

#[gpui_kit::test]
fn host_folders_and_branches_not_merged_pin_actions_at_720x480_with_large_text(
    cx: &mut TestAppContext,
) {
    let host = cx.new_app();

    // 1. Branches not-merged popup with many unmerged commits pins Cancel / Delete anyway.
    let cx = &mut open_app_with(cx, |sb| {
        let app = repo(sb, "app");
        sb.git(&app, &["checkout", "-qb", "many-commits"]);
        for i in 0..20 {
            sb.commit(
                &app,
                &format!("f{i}.txt"),
                &format!("{i}\n"),
                &format!("unmerged commit {i}"),
            );
        }
        sb.git(&app, &["checkout", "-q", "main"]);
    });
    compact_large_text(cx);
    assert!(cx.update(|w, cx| actions::run(w, cx, "vcs.deleteBranch")));
    settle(cx);
    search(cx, "many-commits", "many-commits");
    cx.press("enter");
    wait_until(cx, |cx| {
        label(cx, "overlay.panel") == "many-commits is not fully merged"
    });
    assert_reachable(cx, "branches.cancel");
    assert_reachable(cx, "branches.force");
    cx.press("escape");

    // 2. Host folder picker sheet with many folders pins Add this folder.
    let host_sb = Sandbox::new();
    let host_home = host_sb.root().join("home");
    for i in 0..20 {
        std::fs::create_dir_all(host_home.join(format!("folder-{i:02}"))).unwrap();
    }
    let home = api::save_workspace(&host_sb.state, "Home".into(), None).unwrap();
    let Sandbox {
        dir: _host_dir,
        state,
    } = host_sb;
    let core = Arc::new(state);
    host.update(|cx| kernel::init(core.clone(), cx));
    let remote = host.read(|server| {
        cx.update(|_, cx| Remote::loopback("host".into(), home.clone(), server, cx))
    });
    wait_until(cx, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let scope = cx.update(|_, cx| remote.read(cx).scope().id().clone());
    cx.workspace(|w, cx| w.switch_scope(&scope, cx));
    open_repositories(cx);
    cx.click("sidebar.add");
    pick_menu_item(cx, "Add folder…");
    wait_until(cx, |cx| cx.find("repos.addHostFolder").is_some());
    assert_reachable(cx, "repos.addHostFolder");
}

#[gpui_kit::test]
fn branches_picker_opens_on_mod_b_and_leader_b_with_sections_keys_and_mod_digits(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        let app = repo(sb, "app");
        sb.git(&app, &["branch", "alpha"]);
        sb.git(&app, &["branch", "beta"]);
    });
    let app = path(cx.sb.path("repos/app"));
    cx.workspace(|w, cx| w.set_current(Some(app), cx));

    // Mod+B opens and toggles closed; Leader B opens again.
    cx.press("secondary-b");
    wait_until_or(cx, |cx| picked(cx).is_some(), picker_state);
    assert_eq!(labels(cx, "branches.picker.section"), ["Local", "Remote"]);
    assert_eq!(labels(cx, "branches.picker.row"), ["alpha", "beta", "main"]);
    cx.press("secondary-b");
    assert!(cx.find("branches.picker").is_none());

    cx.press("secondary-shift-space");
    cx.press("b");
    wait_until_or(cx, |cx| picked(cx).is_some(), picker_state);

    // j/k and Ctrl+N/P move selection; → drills into actions and ← returns.
    assert_eq!(picked(cx).as_deref(), Some("alpha"));
    cx.press("j");
    assert_eq!(picked(cx).as_deref(), Some("beta"));
    cx.press("ctrl-p");
    assert_eq!(picked(cx).as_deref(), Some("alpha"));
    cx.press("ctrl-n");
    assert_eq!(picked(cx).as_deref(), Some("beta"));
    cx.press("right");
    assert_eq!(label(cx, "branches.actions"), "beta");
    cx.press("left");
    assert!(cx.find("branches.picker").is_some());

    // `n` creates a new branch; `d` deletes the selected branch; Mod+3 picks row 3.
    cx.press("n");
    wait_until_or(
        cx,
        |cx| {
            cx.find("branches.name")
                .is_some_and(|e| e.focused() == Some(true))
        },
        picker_state,
    );
    cx.input("gamma");
    cx.press("enter");
    wait_until_or(
        cx,
        |cx| current_branch(cx).as_deref() == Some("gamma") && cx.find("branches.name").is_none(),
        picker_state,
    );

    cx.press("secondary-b");
    wait_until_or(cx, |cx| picked(cx).is_some(), picker_state);
    // Recent has `main`; Tab switches to Local: ["alpha", "beta", "gamma", "main"].
    assert_eq!(
        labels(cx, "branches.picker.section"),
        ["Recent", "Local", "Remote"]
    );
    assert_eq!(picked(cx).as_deref(), Some("main"));
    cx.press("tab");
    assert_eq!(picked(cx).as_deref(), Some("alpha"));
    cx.press("d");
    says(cx, "Deleted branch alpha", false);
    wait_until_or(
        cx,
        |cx| labels(cx, "branches.picker.row") == ["beta", "gamma", "main"],
        picker_state,
    );
    assert!(
        cx.sb
            .git(&cx.sb.path("repos/app"), &["branch", "--list", "alpha"])
            .is_empty()
    );

    // Mod+3 picks "main" directly.
    cx.press("secondary-3");
    wait_until_or(
        cx,
        |cx| {
            current_branch(cx).as_deref() == Some("main")
                && cx.activity(|a, _| a.notices.iter().any(|n| n.title == "Checked out main"))
        },
        picker_state,
    );
}

#[gpui_kit::test]
fn workspaces_detail_inspect_and_rail_count_exclude_worktrees(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let api = repo(sb, "console/api");
        repo(sb, "console/web");
        let sick = repo(sb, "sick-leave");
        let wt1 = sb.path("wt/api-1");
        let wt2 = sb.path("wt/api-2");
        let wt3 = sb.path("wt/sick-1");
        sb.git(
            &api,
            &["worktree", "add", "-b", "a1", wt1.to_str().unwrap()],
        );
        sb.git(
            &api,
            &["worktree", "add", "-b", "a2", wt2.to_str().unwrap()],
        );
        sb.git(
            &sick,
            &["worktree", "add", "-b", "s1", wt3.to_str().unwrap()],
        );

        let detached = sb.path("detached");
        std::fs::create_dir_all(&detached).unwrap();
        sb.git(&detached, &["init", "-q"]);
        sb.commit(&detached, "README.md", "detached\n", "initial");
        let other = api::save_workspace(&sb.state, "Detached".into(), None).unwrap();
        api::add_folder_in(&sb.state, Some(other), detached.display().to_string()).unwrap();
    });
    wait_until(cx, |cx| cx.workspace(|w, _| w.repos().len() == 6));

    let desc = |cx: &mut VisualTestContext, id: ElementId| {
        cx.find(id)
            .and_then(|e| e.description().map(String::from))
            .unwrap_or_default()
    };
    let repos_root = detached_app::util::shorten_home(&path(cx.sb.path("repos")));
    let sick_path = path(cx.sb.path("repos/sick-leave"));
    let default_id = cx.workspace(|w, _| w.scope().id().workspace.clone());

    assert_eq!(label(cx, "rail.repos.count"), "3");
    assert_eq!(desc(cx, "rail.repos".into()), "3 repos · 3 worktrees");

    cx.press("secondary-o");
    wait_until(cx, |cx| cx.find("places").is_some());
    assert!(cx.find("overlay.back").is_none());
    let pill_b = cx.find("workspaces").unwrap().bounds();
    let popup_b = cx.find("places").unwrap().bounds();
    assert!(
        popup_b.top() >= pill_b.bottom(),
        "places popover anchors under the pill"
    );
    assert!(
        popup_b.size.height < px(420.),
        "compact popover fits content instead of an empty modal, got {:?}",
        popup_b.size.height
    );
    assert_eq!(label(cx, ("places.row", 0usize)), "Default");
    assert_eq!(desc(cx, ("places.row", 0usize).into()), "3 repos");
    assert_eq!(label(cx, ("places.row", 1usize)), "Detached");
    assert_eq!(desc(cx, ("places.row", 1usize).into()), "1 repo");
    for hint in ["places.key.enter", "places.key.drill", "places.key.esc"] {
        assert!(cx.find(hint).is_some(), "missing footer hint {hint}");
    }
    for old_hint in [
        "places.key.c",
        "places.key.n",
        "places.key.r",
        "places.key.d",
    ] {
        assert!(
            cx.find(old_hint).is_none(),
            "unexpected footer hint {old_hint}"
        );
    }

    cx.press("right");
    wait_until(cx, |cx| {
        labels(cx, "places.section") == ["Sessions", "Folders", "Repositories"]
    });
    cx.press("tab");
    assert_eq!(label(cx, ("places.row", 0usize)), repos_root);
    assert_eq!(
        desc(cx, ("places.row", 0usize).into()),
        "3 repos · 3 worktrees"
    );

    cx.press("tab");
    assert_eq!(
        labels(cx, "places.row"),
        ["console/api", "console/web", "sick-leave"]
    );
    assert!(
        desc(cx, ("places.row", 0usize).into()).ends_with(" · 2 worktrees"),
        "got {}",
        desc(cx, ("places.row", 0usize).into())
    );
    assert!(
        !desc(cx, ("places.row", 1usize).into()).contains("worktree"),
        "got {}",
        desc(cx, ("places.row", 1usize).into())
    );
    assert!(
        desc(cx, ("places.row", 2usize).into()).ends_with(" · 1 worktree"),
        "got {}",
        desc(cx, ("places.row", 2usize).into())
    );

    cx.press("/");
    cx.input("sick-leave");
    wait_until(cx, |cx| labels(cx, "places.row") == ["sick-leave"]);
    cx.press("escape");
    wait_until(cx, |cx| cx.find("places").is_none());

    cx.press("secondary-o");
    wait_until(cx, |cx| cx.find("places").is_some());
    cx.press("down");
    cx.press("enter");
    wait_until(cx, |cx| cx.workspace(|w, _| w.repos().len() == 1));
    assert_eq!(label(cx, "rail.repos.count"), "1");

    cx.press("secondary-o");
    wait_until(cx, |cx| cx.find("places").is_some());
    cx.press("up");
    cx.press("right");
    wait_until(cx, |cx| {
        labels(cx, "places.section") == ["Sessions", "Folders", "Repositories"]
    });
    cx.press("tab");
    cx.press("tab");
    cx.press("/");
    cx.input("sick-leave");
    wait_until(cx, |cx| labels(cx, "places.row") == ["sick-leave"]);
    cx.press("enter");
    wait_until(cx, |cx| {
        cx.workspace(|w, _| {
            w.scope().id().workspace == default_id
                && w.session_id() == sessions::MAIN
                && w.current() == Some(sick_path.as_str())
        })
    });
    assert!(cx.find("overview.page").is_none());

    // Mod+1..Mod+9 pick visible rows in Places without leaking to window shortcuts.
    cx.press("secondary-o");
    wait_until(cx, |cx| cx.find("places").is_some());
    cx.press("secondary-9");
    assert!(
        cx.find("places").is_some(),
        "out-of-range Mod+digit stays in Places instead of leaking"
    );
    cx.press("secondary-2");
    wait_until(cx, |cx| cx.workspace(|w, _| w.repos().len() == 1));
    assert!(cx.find("places").is_none());
    cx.press("secondary-o");
    wait_until(cx, |cx| cx.find("places").is_some());
    cx.press("secondary-1");
    wait_until(cx, |cx| {
        cx.workspace(|w, _| w.scope().id().workspace == default_id && w.repos().len() == 6)
    });
    assert!(cx.find("places").is_none());
}

#[gpui_kit::test]
fn sidebar_uses_dense_rows_slim_toolbar_and_relative_branch_width(cx: &mut TestAppContext) {
    let medium = "feature/wider-branch-label-display";
    let huge = "feature/extremely-long-branch-name-that-exceeds-forty-percent-of-even-a-very-wide-repositories-tab-1234567890";
    let cx = &mut open_app_with(cx, |sb| {
        let a = repo(sb, "a-medium");
        sb.git(&a, &["checkout", "-q", "-b", medium]);
        let b = repo(sb, "b-huge");
        sb.git(&b, &["checkout", "-q", "-b", huge]);
        repo(sb, "c-short");
    });
    cx.simulate_resize(size(px(1400.), px(900.)));
    open_repositories(cx);
    let a = path(cx.sb.path("repos/a-medium"));
    let b = path(cx.sb.path("repos/b-huge"));
    let c = path(cx.sb.path("repos/c-short"));
    wait_until(cx, |cx| row(cx, &a).status == medium);

    assert_eq!(
        cx.find("sidebar.toolbar").unwrap().bounds().size.height,
        ui::theme::repos::toolbar()
    );
    let row_a = row(cx, &a).id;
    let row_b = row(cx, &b).id;
    let row_c = row(cx, &c).id;
    let (a_bounds, a_status, b_bounds, b_status) = cx.update(|w, cx| {
        w.render_frame(cx);
        (
            w.find(row_a.clone()).bounds(),
            w.within(row_a.clone()).find("status").bounds(),
            w.find(row_b.clone()).bounds(),
            w.within(row_b.clone()).find("status").bounds(),
        )
    });
    assert_eq!(a_bounds.size.height, ui::theme::repos::row());
    assert!(
        a_status.size.width > px(96.),
        "wide tab must not cap branch label at 96px: {a_status:?}"
    );
    assert!(
        b_status.size.width <= b_bounds.size.width * ui::theme::repos::STATUS_MAX_FRAC + px(2.),
        "huge branch must stay within 40% of row: {b_status:?} vs {b_bounds:?}"
    );

    cx.update(|w, cx| w.hover(row_c.clone(), cx));
    settle(cx);
    assert!(
        cx.update(|w, _| w.within(row_c.clone()).find("remove").visible()),
        "hover actions stay visible on a short-branch row"
    );
}

#[gpui_kit::test]
fn knowledge_row_moves_read_only_to_tooltip_without_badge(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "docs");
    });
    let docs = path(cx.sb.path("repos/docs"));
    open_repositories(cx);
    let docs_row = row(cx, &docs).id;
    cx.update(|w, cx| w.right_click(docs_row, cx));
    cx.update(|w, cx| assert!(menu::pick("Use as knowledge base", w, cx)));
    wait_until(cx, |cx| cx.find("sidebar.knowledge").is_some());

    let docs_row = row(cx, &docs).id;
    let desc = cx
        .find(docs_row.clone())
        .and_then(|e| e.description().map(String::from))
        .unwrap_or_default();
    assert_eq!(desc.lines().next(), Some(docs.as_str()));
    assert!(desc.contains("Read-only knowledge base"), "{desc}");
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            !texts(w)
                .iter()
                .any(|t| t.visible() && t.path().contains(&docs_row) && t.text() == "Read only"),
            "knowledge row must not repeat a Read only badge"
        );
    });
    cx.update(|w, cx| w.hover("sidebar.knowledge", cx));
    settle(cx);
    cx.update(|w, cx| w.hover(docs_row.clone(), cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        let visible: Vec<_> = texts(w)
            .into_iter()
            .filter(|t| t.visible())
            .map(|t| t.text().to_string())
            .collect();
        assert!(
            visible.iter().any(|t| t.contains("Read-only knowledge base")),
            "hovering the knowledge row must show Read-only knowledge base in its tooltip; got {visible:?}"
        );
    });
}

#[gpui_kit::test]
fn branches_picker_hides_empty_recent_and_moves_current_to_signal_tooltip(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let app = repo(sb, "app");
        sb.git(&app, &["branch", "alpha"]);
    });
    let app = path(cx.sb.path("repos/app"));
    cx.workspace(|w, cx| w.set_current(Some(app), cx));

    cx.press("secondary-b");
    wait_until_or(cx, |cx| picked(cx).is_some(), picker_state);
    assert_eq!(labels(cx, "branches.picker.section"), ["Local", "Remote"]);
    let rows = labels(cx, "branches.picker.row");
    let main_ix = rows.iter().position(|r| r == "main").unwrap();
    let main_row = ElementId::from(("branches.picker.row", main_ix));

    let signal_label = cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            !texts(w)
                .iter()
                .any(|t| t.visible() && t.text() == "current"),
            "current branch row must not repeat 'current' text beside ready dot"
        );
        w.within(main_row.clone())
            .find("signal")
            .label()
            .map(String::from)
    });
    assert_eq!(signal_label.as_deref(), Some("Current branch"));

    cx.executor().advance_clock(Duration::from_millis(200));
    settle(cx);
    cx.update(|w, cx| w.hover(main_row.clone(), cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        let visible: Vec<_> = texts(w)
            .into_iter()
            .filter(|t| t.visible())
            .map(|t| t.text().to_string())
            .collect();
        assert!(
            visible.iter().any(|t| t == "Current branch"),
            "hovering the current branch row must show Current branch tooltip; got {visible:?}"
        );
    });

    cx.click(main_row);
    assert_eq!(label(cx, "branches.actions"), "main");
    assert_eq!(
        labels(cx, "branches.actions.row")
            .first()
            .map(String::as_str),
        Some("New branch from here…")
    );
}

#[gpui_kit::test]
fn add_folder_menu_offers_knowledge_base_and_adds_read_only(cx: &mut TestAppContext) {
    const MENU: [&str; 2] = ["Add folder…", "Add knowledge base folder…"];
    let cx = &mut open_app_with(cx, |sb| {
        let id = api::get_settings(&sb.state).workspaces[0].id.clone();
        api::remove_workspace(&sb.state, id).unwrap();
        sb.clone_pair("kb_one/docs");
        sb.clone_pair("kb_two/specs");
    });
    let docs = path(cx.sb.path("kb_one/docs"));
    let specs = path(cx.sb.path("kb_two/specs"));

    cx.click("overview.main");
    cx.click("overview.addFolder");
    assert_eq!(menu_items(cx), MENU);
    cx.press("escape");

    cx.click("session.more");
    let more = menu_items(cx);
    for item in MENU {
        assert!(more.iter().any(|l| l == item), "{more:?}");
    }
    cx.press("escape");

    open_repositories(cx);
    assert!(cx.find("sidebar.addKnowledge").is_none());
    let kb_one = cx.sb.path("kb_one");
    let kb_two = cx.sb.path("kb_two");
    cx.click("sidebar.addFolder");
    assert_eq!(menu_items(cx), MENU);
    pick_menu_item(cx, "Add knowledge base folder…");
    cx.simulate_path_prompt_response(|o| {
        assert!(o.directories && o.multiple && !o.files);
        Some(vec![kb_one])
    });
    // The first folder makes a workspace and switches to it, which resets the dock.
    let state = cx.update(|_, cx| kernel::core(cx).clone());
    wait_until(cx, |cx| {
        let made = api::get_settings(&state)
            .workspaces
            .first()
            .map(|w| w.id.clone());
        cx.workspace(|w, _| {
            w.is_read_only(&docs) && Some(&w.scope().id().workspace) == made.as_ref()
        })
    });
    settle(cx);

    open_repositories(cx);
    cx.click("sidebar.add");
    assert_eq!(menu_items(cx), MENU);
    pick_menu_item(cx, "Add knowledge base folder…");
    cx.simulate_path_prompt_response(|o| {
        assert!(o.directories && o.multiple && !o.files);
        Some(vec![kb_two])
    });
    wait_until(cx, |cx| cx.workspace(|w, _| w.is_read_only(&specs)));
}

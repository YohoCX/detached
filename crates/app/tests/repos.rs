use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::common::*;
use detached_app::{actions, pages, settings, shell, util::shorten_home};
use detached_core::api;
use detached_core::sessions;
use detached_core::types::{AccountInput, Provider};
use detached_forge_fake::{Forge, Seed};
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, SharedString, TestAppContext, VisualTestContext, px, size};
use kernel::activity::{Level, Notice};
use kernel::remote::{LinkState, Remote};
use kernel::repo::Repo;
use kernel::ui_state;
use kernel::workspace::Workspace;

#[path = "repos/menus.rs"]
mod menus;

fn path(p: impl AsRef<Path>) -> String {
    p.as_ref().display().to_string()
}

fn paths(cx: &mut VisualTestContext) -> Vec<String> {
    listed_repos(cx).into_iter().map(|r| r.0).collect()
}

fn row(cx: &mut VisualTestContext, repo: &str) -> ElementId {
    let row = listed_repos(cx).into_iter().find(|r| r.0 == repo);
    row.unwrap_or_else(|| panic!("no row for {repo}")).2
}

fn click_in(cx: &mut VisualTestContext, row: &ElementId, id: &'static str) {
    cx.update(|w, cx| {
        w.hover(row.clone(), cx);
        w.within(row.clone()).click(id, cx)
    });
    settle(cx);
}

/// What a row says beside its name: branch and state.
fn facts(cx: &mut VisualTestContext, repo: &str) -> Vec<String> {
    let row = row(cx, repo);
    let ElementId::NamedInteger(_, n) = row.clone() else {
        panic!("{row:?}")
    };
    cx.update(|w, cx| {
        w.render_frame(cx);
        let row = w.within(row);
        let said = |id: &'static str| row.try_find((id, n as usize))?.label().map(String::from);
        ["branch", "state"]
            .into_iter()
            .filter_map(said)
            .filter(|f| !f.is_empty())
            .collect()
    })
}

fn owner(cx: &mut VisualTestContext, repo: &str) -> Option<String> {
    let row = row(cx, repo);
    let ElementId::NamedInteger(_, n) = row.clone() else {
        panic!("{row:?}")
    };
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.within(row)
            .try_find(("owner", n as usize))?
            .label()
            .map(String::from)
    })
}

fn worktrees_toggle(cx: &mut VisualTestContext, repo: &str) -> ElementId {
    let row = row(cx, repo);
    let ElementId::NamedInteger(_, n) = row else {
        panic!("{row:?}")
    };
    ElementId::from(("worktrees", n as usize))
}

fn git_may_fail(sb: &Sandbox, repo: &Path, args: &[&str]) {
    let env = sb.state.env();
    let out = std::process::Command::new(&env.git)
        .current_dir(repo)
        .envs(env.vars.iter().map(|(k, v)| (k, v)))
        .args(args)
        .output()
        .unwrap();
    assert!(!out.status.success(), "expected git {args:?} to stop");
}

/// Types a folder in the window that adds repositories and looks in it.
fn look_in(cx: &mut VisualTestContext, folder: &str) {
    cx.click("add.folder");
    cx.press("secondary-a");
    cx.input(folder);
    cx.press("enter");
    wait_until(cx, |cx| {
        cx.find("add.go")
            .is_some_and(|b| b.disabled() != Some(true))
    });
}

fn menu_items(cx: &mut VisualTestContext) -> Vec<String> {
    (0usize..)
        .map_while(|i| cx.find(("menu.item", i)))
        .filter_map(|row| row.label().map(String::from))
        .collect()
}

#[gpui_kit::test]
fn the_page_lists_repositories_by_folder_with_their_state(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        layout(sb);
        write(&sb.repo("lib"), [("new.txt", "a"), ("b.txt", "b")]);
    });
    open_repositories(cx);
    let [app, wt, api, web, lib] =
        ["app", "app-wt", "group/api", "group/web", "lib"].map(|n| path(cx.sb.repo(n)));
    let solo = path(cx.sb.solo());
    // Git for Windows may spell the worktree's linked path differently.
    if cfg!(unix) {
        assert_eq!(paths(cx), [api.as_str(), &web, &app, &lib, &solo]);
    }
    assert_eq!(facts(cx, &api), ["main", "1 to pull"]);
    assert_eq!(facts(cx, &web), ["main", "1 to pull, 1 to push"]);
    assert_eq!(facts(cx, &lib), ["feature", "2 files not committed"]);
    assert_eq!(facts(cx, &solo), ["main", "1 to push"]);
    let toggle = worktrees_toggle(cx, &app);
    assert_eq!(label(cx, toggle.clone()), "1 worktree");
    cx.click(toggle);
    if cfg!(unix) {
        assert_eq!(paths(cx), [api.as_str(), &web, &app, &wt, &lib, &solo]);
    }
}

#[gpui_kit::test]
fn a_click_opens_the_page_of_that_repository(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    open_repositories(cx);
    let lib = path(cx.sb.repo("lib"));
    let id = row(cx, &lib);
    cx.click(id);
    assert!(cx.find("repository.page").is_some());
    assert_eq!(label(cx, "repository.branch"), "feature");
    assert_eq!(current_repo(cx), Some(lib));
}

#[gpui_kit::test]
fn the_tabs_of_a_repository_show_what_is_in_it(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    open_repositories(cx);
    let lib = path(cx.sb.repo("lib"));
    let id = row(cx, &lib);
    cx.click(id);
    for (tab, shown) in [
        ("files", "tree.files"),
        ("changes", "changes.base"),
        ("log", "log.list"),
        ("branches", "branches.local"),
        ("processes", "processes.empty"),
        ("docs", "docs.app"),
    ] {
        cx.click(format!("repository.tab.{tab}"));
        wait_until(cx, |cx| cx.find(shown).is_some());
    }
    let titles = |cx: &mut VisualTestContext| {
        cx.update(|w, _| texts(w).iter().filter(|t| t.text() == "Docs").count())
    };
    assert_eq!(titles(cx), 1, "the tab alone says it is Docs");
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
    let toggle = worktrees_toggle(cx, &app);
    cx.click(toggle);
    assert_eq!(paths(cx).len(), 6);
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
fn with_nothing_here_pages_lead_to_the_first_repository_and_mission(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        layout(sb);
        let id = api::get_settings(&sb.state).workspaces[0].id.clone();
        api::remove_workspace(&sb.state, id).unwrap();
    });
    cx.click("page.history");
    wait_until(cx, |cx| cx.find("history.new").is_some());
    cx.click("history.new");
    wait_until(cx, |cx| cx.find("today.addRepo").is_some());

    assert!(cx.find("today.repositories").is_none());
    cx.click("menu.more");
    cx.click("page.processes");
    wait_until(cx, |cx| cx.find("processes.add-repository").is_some());
    cx.click("processes.add-repository");
    wait_until(cx, |cx| cx.find("add.sheet").is_some());
    // A typed folder is looked in by a button too, not by Enter alone.
    let lib = path(cx.sb.repo("lib"));
    cx.click("add.folder");
    cx.input(&lib);
    cx.click("add.look");
    wait_until(cx, |cx| cx.find(("found", 0usize)).is_some());
    assert!(cx.find("add.look").is_none() && cx.find("add.choose").is_some());
    cx.click("add.go");
    wait_until(cx, |cx| paths(cx) == [lib.as_str()]);
    cx.click("page.today");
    wait_until(cx, |cx| cx.find("today.repositories").is_some());
}

#[gpui_kit::test]
fn the_first_folder_makes_a_workspace_and_unticked_repositories_stay_out(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        layout(sb);
        let id = api::get_settings(&sb.state).workspaces[0].id.clone();
        api::remove_workspace(&sb.state, id).unwrap();
    });
    assert!(cx.settings(|s| s.workspaces.is_empty()));
    open_repositories(cx);
    assert!(paths(cx).is_empty());
    cx.click("add");
    cx.click("add.choose");
    let picked = vec![cx.sb.ws()];
    cx.simulate_path_prompt_response(|o| {
        assert!(o.directories && !o.multiple && !o.files);
        Some(picked)
    });
    wait_until(cx, |cx| cx.find(("found", 3usize)).is_some());
    let lib = path(cx.sb.repo("lib"));
    let found = (0usize..9).filter_map(|n| Some((n, cx.find(("found", n))?.label()?.to_owned())));
    let (n, _) = found
        .collect::<Vec<_>>()
        .into_iter()
        .find(|(_, l)| l == "lib")
        .unwrap();
    cx.click(("found", n));
    cx.click("add.go");
    wait_until(cx, |cx| {
        cx.settings(|s| {
            let w = s.workspaces.first();
            w.is_some_and(|w| w.name == "Default" && w.excluded_repos == [lib.as_str()])
        })
    });
    let ws = path(cx.sb.ws());
    assert_eq!(cx.settings(|s| s.workspaces[0].folders.clone()), [ws]);
}

#[gpui_kit::test]
fn a_link_is_cloned_into_the_chosen_folder_and_its_page_opens(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "app");
        sb.clone_pair("extra");
    });
    open_repositories(cx);
    cx.click("add");
    cx.click(("option", 1usize));
    assert_eq!(cx.find("add.go").unwrap().disabled(), Some(true));
    cx.click("add.link");
    let link = format!("file://{}", path(cx.sb.path("extra")));
    cx.input(&link);
    cx.click("add.go");
    let cloned = path(cx.sb.path("repos").join("extra"));
    wait_until(cx, |cx| cx.find("repository.page").is_some());
    assert_eq!(current_repo(cx), Some(cloned));
    assert!(cx.find("add.sheet").is_none());

    open_repositories(cx);
    cx.click("add");
    cx.click(("option", 1usize));
    cx.click("add.link");
    cx.input(&link);
    cx.click("add.go");
    wait_until(cx, |cx| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            texts(w)
                .iter()
                .any(|t| t.text().contains("is there already"))
        })
    });
}

#[gpui_kit::test]
fn the_menu_of_all_repositories_opens_the_window_that_adds(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "app");
    });
    open_all(cx);
    cx.click("mission.more");
    cx.click("add-repositories");
    assert!(cx.find("add.sheet").is_some());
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
        let id = row(cx, &path(&repo));
        assert!(cx.find(id).unwrap().visible());
        assert_eq!(cx.sb.git(&repo, &["rev-parse", "@{u}"]), p.mrs[0].head_sha);
    }
}

#[gpui_kit::test]
fn a_folded_folder_counts_its_repositories_and_stays_folded(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    open_repositories(cx);
    let ws = path(cx.sb.ws());
    let [api, web] = ["group/api", "group/web"].map(|n| path(cx.sb.repo(n)));
    let solo = path(cx.sb.solo());
    cx.update(|w, cx| w.within(ws.clone()).click("fold", cx));
    settle(cx);
    assert_eq!(paths(cx), [api.as_str(), &web, &solo]);
    cx.update(|_, cx| ui_state::flush(cx));
    let file = std::fs::read_to_string(cx.sb.state.config_dir.join("ui.json")).unwrap();
    assert!(file.contains("repos.folded"), "{file}");
    cx.update(|w, _| w.remove_window());
    settle(cx);
    let w = cx.cx.cx.update(shell::open).unwrap();
    let again = &mut VisualTestContext::from_window(w, &cx.cx.cx);
    open_repositories(again);
    wait_until(again, |cx| paths(cx) == [api.as_str(), &web, &solo]);
}

#[gpui_kit::test]
fn a_mission_starts_from_the_menu_of_a_repository_and_from_its_page(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let lib = path(cx.sb.repo("lib"));
    open_repositories(cx);
    pick_for_repo(cx, &lib, "new-mission");
    let picked = |cx: &mut TestApp, name: &str| {
        let id = SharedString::from(format!("today.repo.{name}"));
        cx.find(id).and_then(|e| e.checked()) == Some(true)
    };
    assert!(picked(cx, "lib"));
    open_repositories(cx);
    let api = path(cx.sb.repo("group/api"));
    let id = row(cx, &api);
    cx.click(id);
    cx.click("repository.mission");
    assert!(picked(cx, "group/api"));
}

#[gpui_kit::test]
fn a_removed_repository_can_be_put_back_and_a_solo_one_goes_with_its_folder(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, layout);
    open_repositories(cx);
    let (lib, solo, ws) = (
        path(cx.sb.repo("lib")),
        path(cx.sb.solo()),
        path(cx.sb.ws()),
    );
    select(cx, "app");
    let current = current_repo(cx);
    pick_for_repo(cx, &lib, "remove");
    let excluded = |cx: &mut VisualTestContext| {
        cx.settings(|s| s.workspaces.first().map(|w| w.excluded_repos.clone()))
    };
    wait_until(cx, |cx| excluded(cx) == Some(vec![lib.clone()]));
    wait_until(cx, |cx| !paths(cx).contains(&lib));

    pick_for_repo(cx, &solo, "remove");
    wait_until(cx, |cx| {
        cx.settings(|s| {
            s.workspaces
                .first()
                .is_some_and(|w| w.folders == [ws.as_str()])
        })
    });
    wait_until(cx, |cx| !paths(cx).contains(&solo));
    let told = |cx: &mut VisualTestContext| cx.activity(|a, _| a.notices.last().cloned()).unwrap();
    wait_until(cx, |cx| told(cx).title == "solo is off the list");
    let notice = ElementId::from(("notice", told(cx).id as usize));
    cx.update(|w, cx| w.within(notice).click("notice.act", cx));
    wait_until(cx, |cx| paths(cx).contains(&solo));
    assert_eq!(current_repo(cx), current);

    cx.update(|w, cx| w.within("removed").click("fold", cx));
    wait_until(cx, |cx| paths(cx).contains(&lib));
    let id = row(cx, &lib);
    let ElementId::NamedInteger(_, n) = id.clone() else {
        panic!()
    };
    cx.update(|w, cx| {
        w.hover(id.clone(), cx);
        w.within(id.clone()).click(("put-back", n as usize), cx)
    });
    wait_until(cx, |cx| excluded(cx) == Some(vec![]));
    wait_until(cx, |cx| paths(cx).contains(&lib));
    wait_until(cx, |cx| facts(cx, &lib) == ["feature"]);
}

#[gpui_kit::test]
fn pull_all_pulls_only_the_ones_behind_and_goes_when_none_is(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        layout(sb);
        api::exclude_repo(
            &sb.state,
            api::get_settings(&sb.state).workspaces[0].id.clone(),
            path(sb.repo("group/web")),
        )
        .unwrap();
    });
    open_repositories(cx);
    let api = path(cx.sb.repo("group/api"));
    assert_eq!(facts(cx, &api), ["main", "1 to pull"]);
    assert_eq!(label(cx, "pull-all"), "Pull 1");

    cx.update(|w, cx| detached_app::repos::open(&api, w, cx));
    wait_until(cx, |cx| cx.find("repository.pull").is_some());
    assert_eq!(label(cx, "repository.state"), "1 to pull");
    open_repositories(cx);
    cx.click("pull-all");
    says(cx, "Pulled 1 of 1 repositories", false);
    wait_until(cx, |cx| facts(cx, &api) == ["main"]);
    wait_until(cx, |cx| {
        cx.find("pull-all")
            .is_some_and(|b| b.disabled() == Some(true) && b.label() == Some("Pull"))
    });
}

fn said(cx: &mut VisualTestContext) -> Option<Message> {
    cx.activity(|s, _| s.message())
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

    open_all(cx);
    cx.click("sync.fetch");
    says(cx, "Fetched 5 of 5 repositories", false);
    for repo in [&app, &api, &web, &solo] {
        assert_eq!(outcome(cx, repo).as_deref(), Some("Fetched"), "{repo}");
    }

    cx.click("sync.pull");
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
    open_all(cx);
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
    let broken = listed_repos(cx).into_iter().find(|r| r.1 == "repo-1");
    cx.click(broken.unwrap().2);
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
    let id = row(cx, &app);
    cx.click(id);
    assert!(cx.update(|w, cx| actions::run(w, cx, "vcs.fetch")));
    says(cx, "app: Fetched", false);
    cx.press("secondary-shift-p");
    cx.input("update project");
    wait_until(cx, |cx| {
        cx.find(("palette.row", 0usize))
            .is_some_and(|row| row.label() == Some("Update project (pull)"))
    });
    cx.press("enter");
    says(cx, "app: Up to date", false);
    assert!(cx.update(|w, cx| actions::run(w, cx, "vcs.prune")));
    says(cx, "app: pruned stale remote branches", false);
}

#[gpui_kit::test]
fn without_repositories_the_title_bar_offers_no_branch_and_no_sync(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |_| {});
    cx.update(|w, cx| pages::open(pages::MISSION, w, cx));
    for id in ["branches", "sync.fetch", "sync.pull"] {
        assert!(cx.find(id).is_none(), "{id}");
    }
    assert!(cx.find("workspaces").is_some());
}

#[gpui_kit::test]
fn sync_labels_stay_short_in_a_mission(cx: &mut TestAppContext) {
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
    assert!(cx.workspace(|w, cx| w.view(cx).session_name() == "Work"));
    assert_labels(cx, "Fetch", "Pull");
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
    open_all(cx);
    let label = |cx: &mut VisualTestContext, id: &'static str| {
        cx.find(id).unwrap().label().unwrap().to_string()
    };
    assert_eq!(label(cx, "sync.fetch"), "Fetch");
    cx.click("sync.fetch");
    wait_until(cx, |cx| label(cx, "sync.fetch") == "1/2");
    assert_eq!(label(cx, "sync.pull"), "Pull");
    cx.click("sync.pull");
    cx.click("sync.fetch");
    let ops = cx.activity(|s, _| s.ops.iter().map(|o| o.id).collect::<Vec<_>>());
    assert_eq!(ops.len(), 1, "both buttons are disabled");
    assert_eq!(label(cx, "sync.fetch"), "1/2");

    cx.click(("op.cancel", ops[0] as usize));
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

/// The names of all workspaces, in the open list of them.
fn names(cx: &mut VisualTestContext) -> Vec<String> {
    let rows = labels(cx, "places.row").into_iter();
    rows.skip_while(|l| l == HERE)
        .take_while(|l| l != "New workspace" && l != "Connect a machine…")
        .collect()
}

/// The lit row of the list of workspaces.
fn place_lit(cx: &mut VisualTestContext) -> Option<String> {
    let mut rows = listed(cx, "places.row").into_iter();
    rows.find(|r| r.1).map(|r| r.0)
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
    let id = row(cx, &solo);
    cx.click(id);
    assert_eq!(label(cx, "workspaces"), "Default");
    cx.press("secondary-o");
    assert!(cx.find("places").is_some());
    pick_place(cx, HERE);
    pick_place(cx, "New workspace…");
    cx.input("Home");
    cx.press("enter");
    wait_until(cx, |cx| label(cx, "workspaces") == "Home");
    assert!(cx.find("places").is_none(), "a new one is switched to");
    assert!(cx.find("today").is_some(), "workspace switch lands on Home");
    open_repositories(cx);
    wait_until(cx, |cx| paths(cx).is_empty());
    cx.click("add");
    look_in(cx, &lib);
    cx.click("add.go");
    wait_until(cx, |cx| paths(cx) == [lib.as_str()]);
    let home = id_of(cx, "Home");
    // The folder went to the current workspace.
    wait_until(cx, |cx| {
        cx.settings(|s| s.workspaces.iter().map(|w| w.folders.len()).eq([2, 1]))
    });

    cx.click("workspaces");
    pick_place(cx, "Default");
    wait_until(cx, |cx| label(cx, "workspaces") == "Default");
    assert!(
        cx.find("today").is_some(),
        "switching workspace lands on Home"
    );
    open_repositories(cx);
    wait_until(cx, |cx| paths(cx).len() == 5);
    assert_eq!(label(cx, "workspaces"), "Default");
    assert_eq!(current_repo(cx), Some(solo), "its current repo is back");

    cx.press("secondary-o");
    assert_eq!(place_lit(cx).as_deref(), Some("Default"));
    in_place(cx, "Home", "Rename…");
    let name = text_in(cx, "places.name.field").unwrap();
    assert_eq!(name.value(), Some("Home"));
    cx.input("Family");
    cx.press("enter");
    wait_until(cx, |cx| cx.find("places.name").is_none());
    cx.press("secondary-o");
    assert_eq!(names(cx), ["Default", "Family"]);
    assert_eq!(id_of(cx, "Family"), home, "a rename keeps the id");

    in_place(cx, "Family", "Delete…");
    cx.click("places.delete.cancel");
    assert_eq!(names(cx), ["Default", "Family"]);
    in_place(cx, "Family", "Delete…");
    cx.click("places.delete.go");
    wait_until(cx, |cx| cx.settings(|s| s.workspaces.len() == 1));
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
    pick_place(cx, "Empty");
    wait_until(cx, |cx| {
        label(cx, "workspaces") == "Empty" && cx.workspace(|w, cx| w.view(cx).repos().is_empty())
    });
    cx.press("secondary-o");
    // The list opens at the workspace in use.
    cx.press("right");
    pick_place(cx, "Delete…");
    cx.click("places.delete.go");
    wait_until(cx, |cx| {
        label(cx, "workspaces") == "Default" && cx.workspace(|w, cx| w.view(cx).repos().len() == 6)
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
    cx.press("secondary-o");
    assert_eq!(place_lit(cx).as_deref(), Some("Default"));
    pick_place(cx, "Home");
    wait_until(cx, |cx| label(cx, "workspaces") == "Home");

    // Leader H opens Places on the current workspace (Home).
    cx.leader("h");
    assert!(cx.find("places").is_some());
    assert_eq!(place_lit(cx).as_deref(), Some("Home"));
    // Cancel goes back to the list; the chord closes the sheet too.
    in_place(cx, "Home", "Rename…");
    cx.click("places.name.cancel");
    assert!(cx.find("places.name").is_none());
    in_place(cx, "Home", "Rename…");
    cx.press("secondary-o");
    assert!(cx.find("places.name").is_none());
    assert!(cx.find("places").is_none());

    // Filter across levels matches a loaded session in its own Sessions group even while on Home.
    cx.press("secondary-o");
    cx.input("Alpha work");
    wait_until(cx, |cx| {
        labels(cx, "places.group") == ["Missions"]
            && cx
                .find(("places.row", 0usize))
                .and_then(|e| e.label().map(str::to_owned))
                .as_deref()
                == Some("Alpha work")
    });
    cx.press("enter");
    wait_until(cx, |cx| {
        label(cx, "workspaces") == "Default"
            && cx.workspace(|w, cx| w.view(cx).session_id() == sess_id)
    });
    assert!(cx.update(|w, cx| detached_app::pages::is_open(detached_app::pages::MISSION, w, cx)));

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
    assert_eq!(text_in(cx, "chooser.find").unwrap().value(), Some("Home"));
    assert_eq!(label(cx, ("places.row", 0usize)), HERE);
    assert_eq!(label(cx, ("places.row", 1usize)), "Home");
    assert_eq!(place_lit(cx).as_deref(), Some("Home"));
    cx.press("enter");
    wait_until(cx, |cx| label(cx, "workspaces") == "Home");
}

#[gpui_kit::test]
fn a_name_that_is_taken_is_said_and_the_sheet_stays(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    cx.press("secondary-o");
    pick_place(cx, HERE);
    pick_place(cx, "New workspace…");
    cx.input("Default");
    cx.press("enter");
    says(cx, "Workspace Default already exists", true);
    assert!(cx.find("places.name").is_some());

    cx.click("places.name.cancel");
    in_place(cx, "Default", "Rename…");
    cx.input("Main");
    cx.press("enter");
    wait_until(cx, |cx| label(cx, "workspaces") == "Main");
}

fn select(cx: &mut TestApp, repo: &str) -> String {
    let repo = path(cx.sb.repo(repo));
    let current = repo.clone();
    cx.workspace(|w, cx| w.set_current(Some(current), cx));
    repo
}

fn current_repo(cx: &mut VisualTestContext) -> Option<String> {
    cx.workspace(|w, cx| w.view(cx).current().map(String::from))
}

/// Opens the list of branches from the page of the current repository.
fn switch_branch(cx: &mut VisualTestContext) {
    let repo = current_repo(cx).unwrap();
    cx.update(|w, cx| detached_app::repos::open(&repo, w, cx));
    wait_until(cx, |cx| {
        cx.find("repository.branch")
            .is_some_and(|b| b.disabled() != Some(true))
    });
    cx.click("repository.branch");
    wait_until_or(cx, |cx| cx.find("branches.picker").is_some(), picker_state);
}

fn current_branch(cx: &mut VisualTestContext) -> Option<String> {
    cx.update(|_, cx| Repo::current(cx)?.status()?.branch.clone())
}

/// The row of a folder to walk into.
fn place(cx: &mut VisualTestContext, name: &str) -> Option<ElementId> {
    let mut ids = (0usize..20).map(|n| ElementId::from(("place", n)));
    ids.find(|id| cx.find(id.clone()).is_some_and(|p| p.label() == Some(name)))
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
    cx.update(|_, cx| detached_app::remote::register_host("Studio".into(), remote.clone(), cx));
    cx.click("workspaces");
    pick_place(cx, "Home");
    cx.press("secondary-o");
    pick_place(cx, "Studio");
    pick_place(cx, "New workspace…");
    cx.input("Remote work");
    cx.press("enter");
    wait_until(cx, |cx| label(cx, "workspaces") == "Remote work");
    let work = cx.workspace(|w, cx| w.view(cx).id().unwrap().to_owned());

    open_repositories(cx);
    cx.click("add");
    let host_path = path(&host_repo);
    wait_until(cx, |cx| place(cx, "project").is_some());
    let project = place(cx, "project").unwrap();
    cx.click(project);
    wait_until(cx, |cx| cx.find("add.go").unwrap().disabled() != Some(true));
    cx.click("add.folder");
    cx.input("/does-not-exist");
    assert_eq!(cx.find("add.go").unwrap().disabled(), Some(true));
    cx.press("enter");
    wait_until(cx, |cx| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            let texts = texts(w);
            texts
                .iter()
                .any(|t| t.text().starts_with("There is no folder"))
        })
    });
    assert_eq!(cx.find("add.go").unwrap().disabled(), Some(true));
    assert!(api::list_repos(&core, &work).is_empty());

    look_in(cx, &host_path);
    cx.click("add.go");
    wait_until(cx, |cx| paths(cx) == [host_path.as_str()]);
    let project = row(cx, &host_path);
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
    wait_until(cx, |cx| label(cx, "workspaces") == "Default");
}

#[gpui_kit::test]
fn a_sessions_pull_on_a_host_goes_at_once(cx: &mut TestAppContext) {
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
    open_all(cx);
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
    says(cx, "Pulled 1 of 1 repositories", false);
    let head = api::repo_status(&core, &repo_path).unwrap().head;
    assert_ne!(head, Some(before));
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
        labels(cx, "branches.picker.group"),
        labels(cx, "branches.picker.row"),
        picked(cx),
        current_branch(cx),
        text_in(cx, "branches.name").map(|e| e.focused()),
        menu_items(cx),
    )
}

/// Filters the branches picker by `query` and waits until `branch` is the selected row.
fn search(cx: &mut VisualTestContext, query: &str, branch: &str) {
    wait_until_or(
        cx,
        |cx| text_in(cx, "chooser.find").and_then(|f| f.focused()) == Some(true),
        picker_state,
    );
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
    // The VCS palette is V3's: its Delete runs this action.
    assert!(cx.update(|w, cx| actions::run(w, cx, "vcs.deleteBranch")));
    settle(cx);
    assert_eq!(label(cx, "branches.picker"), "Delete a branch");
    search(cx, "spike", "spike");
    cx.press("enter");
    wait_until(cx, |cx| {
        label(cx, "branches.notMerged") == "spike is not fully merged"
    });
    let commits = labels(cx, "branches.commit");
    assert!(
        commits.iter().any(|c| c.contains("spike work")),
        "{commits:?}"
    );
    assert!(has_branch(cx, "app", "spike"));
    // The keyboard begins on Cancel, so Enter deletes nothing.
    cx.press("enter");
    assert!(cx.find("branches.picker").is_some());
    assert!(has_branch(cx, "app", "spike"));
    cx.press("escape");
    open_repositories(cx);
    assert!(cx.update(|w, cx| actions::run(w, cx, "vcs.deleteBranch")));
    settle(cx);
    assert!(cx.find("branches.picker").is_some());
    search(cx, "spike", "spike");
    cx.press("enter");
    wait_until(cx, |cx| {
        label(cx, "branches.notMerged") == "spike is not fully merged"
    });
    cx.click("branches.notMerged.cancel");
    assert!(has_branch(cx, "app", "spike"));
    search(cx, "spike", "spike");
    cx.press("enter");
    wait_until(cx, |cx| {
        label(cx, "branches.notMerged") == "spike is not fully merged"
    });
    cx.click("branches.notMerged.go");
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
    let items = labels(cx, "branches.picker.row");
    let i = items.iter().position(|l| l == "New branch from here…");
    cx.click((
        "branches.picker.row",
        i.unwrap_or_else(|| panic!("{items:?}")),
    ));
    assert_eq!(
        text_in(cx, "branches.name").unwrap().placeholder(),
        Some("Branch name")
    );
    cx.input("-D");
    cx.click("branches.create");

    let refused = r#"invalid name: "-D""#;
    wait_until(cx, |cx| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            texts(w).iter().any(|t| t.text().contains(refused))
        })
    });
    assert!(last_error(cx).is_none(), "said in the sheet alone");
    assert!(has_branch(cx, "app", "other"));
}

#[gpui_kit::test]
fn the_branches_of_a_repository_are_made_checked_out_and_deleted_on_its_tab(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, layout);
    let app = select(cx, "app");
    cx.update(|w, cx| detached_app::repos::open_tab(&app, "branches", w, cx));
    let there = |cx: &mut VisualTestContext, name: &str| {
        cx.find(format!("branches.local:{name}")).is_some()
    };
    wait_until(cx, |cx| there(cx, "spike"));

    cx.click("branches.add");
    cx.input("topic");
    cx.click("branches.create");
    wait_until(cx, |cx| there(cx, "topic"));
    wait_until(cx, |cx| current_branch(cx).as_deref() == Some("topic"));
    assert!(cx.find("branches.picker").is_none());

    // Git moved it outside of the app, and the tab follows.
    cx.sb.git(&cx.sb.repo("app"), &["branch", "outside"]);
    cx.update(|_, cx| kernel::invalidate::status(cx, &app))
        .detach();
    wait_until(cx, |cx| there(cx, "outside"));

    cx.click("branches.find");
    cx.input("spi");
    wait_until(cx, |cx| !there(cx, "topic"));
    cx.update(|w, cx| w.right_click("branches.local:spike", cx));
    settle(cx);
    cx.click("branches.act.delete");
    wait_until(cx, |cx| {
        label(cx, "branches.notMerged") == "spike is not fully merged"
    });
    cx.click("branches.notMerged.go");
    wait_until(cx, |cx| !there(cx, "spike"));
    assert!(!has_branch(cx, "app", "spike"));
    assert!(cx.find("branches.picker").is_none(), "it stays on the tab");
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
    cx.input("zzz");
    assert_eq!(labels(cx, "branches.picker.row"), ["New branch “zzz”…"]);
    for _ in 0..3 {
        cx.press("backspace");
    }
    search(cx, "feature", "feature");
    cx.press("enter");
    assert_eq!(label(cx, "branches.picker"), "feature");
    let items = ["New branch from here…", "Set tracking branch…"];
    assert_eq!(labels(cx, "branches.picker.row"), items);
    cx.press("left");
    assert_eq!(
        text_in(cx, "chooser.find").unwrap().value(),
        Some("feature")
    );
    cx.press("right");
    cx.press("down");
    let selected = listed(cx, "branches.picker.row")
        .into_iter()
        .position(|i| i.1);
    assert_eq!(selected, Some(1));

    cx.press("enter");
    assert_eq!(label(cx, "branches.picker"), "Tracking branch for feature");
    cx.input("main");
    assert_eq!(labels(cx, "branches.picker.row"), ["origin/main"]);
    cx.press("enter");
    let tracks = |cx: &mut VisualTestContext| {
        let lib = cx.workspace(|w, cx| w.view(cx).session_current().map(String::from));
        cx.update(|_, cx| Repo::get(cx, &lib?)?.status()?.upstream.clone())
    };
    wait_until_or(
        cx,
        |cx| tracks(cx).as_deref() == Some("origin/main"),
        picker_state,
    );
    assert_eq!(upstream(cx, "lib", "feature"), "origin/main");
    let told = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            let row = w.try_find(("branches.picker.row", 0usize))?;
            row.description().map(String::from)
        })
    };
    wait_until_or(cx, |cx| told(cx).is_some(), picker_state);
    assert_eq!(picked(cx).as_deref(), Some("feature"));
    // The menu keeps what it opened with, which the list may read a moment later.
    let unset = |cx: &mut VisualTestContext| {
        let items = labels(cx, "branches.picker.row");
        items.iter().position(|l| l == "Unset tracking branch")
    };
    wait_until(cx, |cx| {
        cx.press("right");
        let there = unset(cx).is_some();
        if !there {
            cx.press("left");
        }
        there
    });
    let at = unset(cx).unwrap();
    cx.click(("branches.picker.row", at));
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
    assert_eq!(label(cx, "branches.new"), "New branch from feature");
    assert_eq!(text_in(cx, "branches.name").unwrap().focused(), Some(true));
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
        labels(cx, "branches.picker.group"),
        ["Recent", "Local", "Remote", "More"]
    );
    let rows = labels(cx, "branches.picker.row");
    let named = ["feature", "main", "feature", "origin/main", "origin/topic"];
    assert_eq!(rows[..5], named);
    assert_eq!(rows[5..], ["New branch…", "Prune remote branches"]);
    for first in ["main", "origin/main", "New branch…"] {
        cx.press("tab");
        assert_eq!(picked(cx).as_deref(), Some(first));
    }
    cx.press("down");
    cx.press("enter");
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
    let items = ["Checkout", "New branch from here…", "Delete on the remote…"];
    assert_eq!(labels(cx, "branches.picker.row"), items);
    cx.click(("branches.picker.row", 2usize));
    assert_eq!(
        label(cx, "branches.deleteRemote"),
        "Delete topic on origin?"
    );
    cx.press("enter");
    assert_eq!(label(cx, "branches.picker"), "Branches");
    search(cx, "topic", "origin/topic");
    cx.press("right");
    cx.click(("branches.picker.row", 2usize));
    cx.click("branches.deleteRemote.go");
    assert!(cx.find("branches.picker").is_none());
    says(cx, "Deleted origin/topic on the remote", false);
    let origin = cx.sb.root().join("origin.git");
    assert_eq!(cx.sb.git(&origin, &["branch", "--list", "topic"]), "");
}

/// Opens `select` again when a reload made it anew, closed, before the option showed.
fn click_option(cx: &mut VisualTestContext, select: impl Into<ElementId>, option: &str) {
    let select = select.into();
    let offered = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            let menu = w.within(("menu", 0usize));
            (0usize..8).find(|n| {
                let shown = menu.try_find(("option", *n));
                shown.is_some_and(|e| e.label() == Some(option))
            })
        })
    };
    wait_until(cx, |cx| {
        cx.find(select.clone()).is_some() && {
            cx.click(select.clone());
            offered(cx).is_some()
        }
    });
    let n = offered(cx).unwrap();
    cx.update(|w, cx| w.within(("menu", 0usize)).click(("option", n), cx));
    settle(cx);
}

/// What account row `i` says of its token.
fn check_of(cx: &mut VisualTestContext, i: usize) -> String {
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.try_find(("accounts.row", i))?;
        let state = w.within(("accounts.row", i)).try_find("state");
        state.and_then(|s| Some(s.label()?.split_once(" · ")?.1.to_owned()))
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
    click_option(&mut client, "accounts.service", "GitLab self-hosted");
    type_into(&mut client, "accounts.address", &fake.gitlab());
    type_into(&mut client, "accounts.label", "Home forge");
    type_into(&mut client, "accounts.token", "gitlab-token");
    client.click("accounts.save");
    wait_until(&mut client, |cx| check_of(cx, 0) == "Signed in as tester");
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
    wait_until(&mut client, |cx| check_of(cx, 0) == "Signed in as tester");
}

#[gpui_kit::test]
fn settings_opens_from_its_chord_and_the_strip_and_closes_on_escape_and_back(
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
}

#[gpui_kit::test]
fn an_account_saved_with_a_token_is_checked_against_the_forge_and_a_bad_token_fails(
    cx: &mut TestAppContext,
) {
    let (mut app, fake) = open_accounts(cx);
    let cx = &mut app;
    assert_eq!(labels(cx, "accounts.row"), ["Fake GitLab", "Fake GitHub"]);
    cx.click("accounts.add");
    click_option(cx, "accounts.service", "GitLab self-hosted");
    assert_eq!(text_in(cx, "accounts.address").unwrap().value(), Some(""));
    type_into(cx, "accounts.address", &fake.gitlab());
    type_into(cx, "accounts.token", "nope");
    cx.click("accounts.save");
    wait_until(cx, |cx| cx.find("accounts.fault").is_some());
    assert_eq!(labels(cx, "accounts.row").len(), 2, "nothing is saved");
    cx.click("accounts.token");
    cx.press("secondary-a");
    cx.input("gitlab-token");
    cx.press("enter");
    wait_until(cx, |cx| check_of(cx, 2) == "Signed in as tester");
    assert!(cx.find("accounts.save").is_none());
    assert_eq!(labels(cx, "accounts.row")[2], fake.gitlab());
    assert!(requested(&fake, "/gitlab/api/v4/user"));
    wait_until(cx, |cx| check_of(cx, 1) == "Signed in as tester");
    assert!(requested(&fake, "/ghe/api/v3/user"));
}

#[gpui_kit::test]
fn an_account_whose_token_died_marks_the_menu_until_it_has_a_new_one(cx: &mut TestAppContext) {
    let mut fake = None;
    let mut app = open_app_with(cx, |sb| {
        fake = Some(forge(
            sb,
            Seed {
                user: "tester".into(),
                projects: vec![],
            },
        ));
        let id = api::list_accounts(&sb.state).unwrap()[0].id.clone();
        sb.state.tokens.set(&id, "dead").unwrap();
    });
    let cx = &mut app;
    let marked = |cx: &mut VisualTestContext| {
        cx.update(|w, _| {
            let nav = w.within("settings.nav");
            let mut all = nav.elements().into_iter();
            all.any(|e| e.label() == Some("A token no longer works"))
        })
    };
    cx.update(|_, cx| settings::open(cx, "accounts"));
    wait_until(cx, |cx| check_of(cx, 0) == "The token no longer works");
    wait_until(cx, marked);
    in_account(cx, 0, "newToken");
    type_into(cx, "accounts.token", "gitlab-token");
    cx.click("accounts.save");
    wait_until(cx, |cx| check_of(cx, 0) == "Signed in as tester");
    wait_until(cx, |cx| !marked(cx));
}

#[gpui_kit::test]
fn an_edit_without_a_token_keeps_it_remove_asks_first_and_the_service_fixes_the_address(
    cx: &mut TestAppContext,
) {
    let (mut app, _fake) = open_accounts(cx);
    let cx = &mut app;
    in_account(cx, 1, "edit");
    let token = text_in(cx, "accounts.token").unwrap();
    assert_eq!(token.placeholder(), Some("Empty keeps the one it has"));
    type_into(cx, "accounts.label", " at work");
    cx.click("accounts.save");
    wait_until(cx, |cx| {
        labels(cx, "accounts.row")[1] == "Fake GitHub at work"
    });
    wait_until(cx, |cx| check_of(cx, 1) == "Signed in as tester");

    in_account(cx, 0, "remove");
    assert_eq!(labels(cx, "accounts.row").len(), 2);
    cx.click("accounts.sure.cancel");
    in_account(cx, 0, "remove");
    cx.click("accounts.sure.go");
    wait_until(cx, |cx| {
        labels(cx, "accounts.row") == ["Fake GitHub at work"]
    });

    cx.click("accounts.add");
    assert!(cx.find("accounts.address").is_none(), "GitHub has one");
    click_option(cx, "accounts.service", "GitHub Enterprise");
    type_into(cx, "accounts.address", "http://ghe.example.com");
    type_into(cx, "accounts.token", "t");
    cx.click("accounts.save");
    assert_eq!(
        label(cx, "accounts.fault"),
        "The address starts with https://"
    );
    // Escape keeps the words for the next time, Cancel does not.
    cx.press("escape");
    cx.click("accounts.add");
    let address = text_in(cx, "accounts.address").unwrap();
    assert_eq!(address.value(), Some("http://ghe.example.com"));
    cx.click("accounts.cancel");
    cx.click("accounts.add");
    assert!(cx.find("accounts.address").is_none());
    assert_eq!(cx.find("accounts.save").unwrap().disabled(), Some(true));
}

#[gpui_kit::test]
fn settings_opened_over_a_popup_takes_the_clicks(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let app = path(cx.sb.repo("app"));
    open_all(cx);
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
    cx.click("accounts.add");
    save_mine(cx);
    cx.click("accounts.token");
    wait_until(cx, |cx| labels(cx, "accounts.row") == ["Mine"]);
}

#[gpui_kit::test]
fn settings_load_what_they_can_with_git_broken(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    open_repositories(cx);
    let lib = path(cx.sb.repo("lib"));
    pick_for_repo(cx, &lib, "remove");
    wait_until(cx, |cx| !paths(cx).contains(&lib));
    select(cx, "app");
    save_mine(cx);
    let core = cx.update(|_, cx| kernel::core(cx).clone());
    let git = path(cx.sb.root().join("no-git"));
    api::set_git_path(&core, Some(git)).unwrap();
    cx.update(|_, cx| settings::open(cx, "accounts"));
    wait_until(cx, |cx| labels(cx, "accounts.row") == ["Mine"]);
    cx.click("settings.group.repositories");
    cx.click("settings.nav.workspace");
    wait_until(cx, |cx| {
        label(cx, ("settings.excluded", 0usize)) == shorten_home(&lib)
    });
    cx.update(|w, cx| {
        w.within(("settings.workspace.repo", 0usize))
            .click("open", cx)
    });
    wait_until(cx, |cx| said(cx).is_some_and(|s| s.error));
}

#[gpui_kit::test]
fn a_repository_can_stop_fetching_by_itself(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let app = path(cx.sb.repo("app"));
    let api = path(cx.sb.repo("group/api"));
    cx.update(|_, cx| settings::open(cx, "repositories"));
    wait_until(cx, |cx| cx.find("repos.exceptions.add").is_some());
    reveal_setting(cx, "repos.exceptions.add");
    cx.click("repos.exceptions.add");
    wait_until(cx, |cx| {
        cx.find(("repos.exceptions.pick", 0usize)).is_some()
    });
    let app_idx = (0usize..8)
        .find(|&i| {
            cx.find(("repos.exceptions.pick", i))
                .and_then(|e| e.label().map(str::to_owned))
                .as_deref()
                == Some("app")
        })
        .unwrap();
    cx.click(("repos.exceptions.pick", app_idx));
    wait_until(cx, |cx| {
        cx.find(("repos.exception.fetch", 0usize))
            .is_some_and(|e| e.checked() == Some(true))
    });
    reveal(cx, "settings.body", ("repos.exception.fetch", 0usize));
    cx.click(("repos.exception.fetch", 0usize));
    wait_until(cx, |cx| {
        let (app_on, api_on) = cx.update(|_, cx| {
            let s = kernel::settings::Settings::get(cx);
            (
                detached_core::git::pull::auto_fetches(s, &app),
                detached_core::git::pull::auto_fetches(s, &api),
            )
        });
        !app_on
            && api_on
            && cx
                .find(("repos.exception.fetch", 0usize))
                .is_some_and(|e| e.checked() == Some(false))
    });
}

#[gpui_kit::test]
fn an_unreadable_accounts_file_is_said_in_accounts_and_in_a_notice(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    std::fs::write(cx.sb.state.config_dir.join("accounts.json"), "{").unwrap();
    cx.update(|_, cx| settings::open(cx, "accounts"));
    wait_until(cx, |cx| cx.find("accounts.error").is_some());
    let said = said(cx).unwrap();
    assert!(said.error);
    assert_eq!(label(cx, "accounts.error"), said.text);
    cx.click("settings.group.repositories");
    cx.click("settings.nav.workspace");
    assert!(cx.find("settings.workspace").is_some());
}

#[gpui_kit::test]
fn a_repo_removed_from_the_list_is_restored_from_settings(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    open_repositories(cx);
    let api = path(cx.sb.repo("group/api"));
    pick_for_repo(cx, &api, "remove");
    wait_until(cx, |cx| !paths(cx).contains(&api));
    cx.press("secondary-,");
    cx.click("settings.group.repositories");
    cx.click("settings.nav.workspace");
    wait_until(cx, |cx| {
        label(cx, ("settings.excluded", 0usize)) == shorten_home(&api)
    });
    let restore = ElementId::from(("settings.excluded", 0usize));
    click_in(cx, &restore, "restore");
    wait_until(cx, |cx| cx.find(("settings.excluded", 0usize)).is_none());
    cx.click("settings.close");
    wait_until(cx, |cx| paths(cx).contains(&api));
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
    assert_eq!(label(cx, "settings.keymapFile"), shorten_home(&file));
    cx.update(|_, cx| settings::open(cx, "updates"));
    assert_eq!(on(cx, "settings.nav.updates"), Some(true));
}

#[gpui_kit::test]
fn many_repositories_are_found_by_name_and_escape_clears_it(cx: &mut TestAppContext) {
    let names = [
        "a",
        "b",
        "c",
        "d",
        "e",
        "f",
        "g",
        "catalog/api",
        "catalog/web",
    ];
    let cx = &mut open_app_with(cx, |sb| {
        for n in names {
            repo(sb, n);
        }
    });
    open_repositories(cx);
    let shown = |cx: &mut VisualTestContext| -> Vec<String> {
        listed_repos(cx).into_iter().map(|r| r.1).collect()
    };
    assert_eq!(shown(cx).len(), names.len());
    type_into(cx, "repositories.find", "CATALOG/W");
    assert_eq!(shown(cx), ["web"]);
    cx.input("x");
    assert!(shown(cx).is_empty());
    cx.press("escape");
    assert_eq!(shown(cx).len(), names.len());
    type_into(cx, "repositories.find", "web ctlg");
    assert_eq!(shown(cx), ["web"], "as everywhere else");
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
    open_all(cx);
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
    open_all(cx);
    cx.simulate_resize(size(px(900.), px(520.)));

    // Branches picker actions & not-merged sheet keep summary and commit rows inside the overlay.
    cx.click("branches");
    wait_until(cx, |cx| cx.find("branches.picker").is_some());
    search(cx, "very-long", long_branch);
    cx.press("right");
    let commit = ("branches.picker.group", 0usize);
    wait_until(cx, |cx| label(cx, commit).contains("Implement a very long"));
    let panel = cx.find("branches.picker").unwrap().bounds();
    let summary = cx.find(commit).unwrap().bounds();
    assert!(summary.size.width > px(40.));
    assert!(summary.right() <= panel.right() + px(1.));

    let items = labels(cx, "branches.picker.row");
    let del = items.iter().position(|l| l == "Delete").unwrap();
    cx.click(("branches.picker.row", del));
    wait_until(cx, |cx| cx.find(("branches.commit", 0usize)).is_some());
    let panel = cx.find("branches.notMerged").unwrap().bounds();
    let commit = cx.find(("branches.commit", 0usize)).unwrap().bounds();
    assert!(commit.right() <= panel.right() + px(1.));
    cx.press("escape");
    wait_until(cx, |cx| cx.find("branches.picker").is_some());
    cx.press("escape");
    wait_until(cx, |cx| cx.find("branches.picker").is_none());

    cx.press("secondary-o");
    let list = cx.find("places").unwrap().bounds();
    assert!(list.bottom() <= px(520.));
    let first = cx.find(("places.row", 0usize)).unwrap().bounds();
    assert!(first.right() <= list.right() + px(1.));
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
    open_all(cx);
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
    wait_until_or(cx, |cx| cx.find(("repo", 1usize)).is_some(), picker_state);
    cx.press("escape");
    assert!(cx.find(("repo", 1usize)).is_none());
    assert!(cx.find("branches.picker").is_some());
    cx.press("escape");
    assert!(cx.find("branches.picker").is_none());

    // Keyboard navigation in `branches.repo` picks `web`.
    cx.click("branches");
    wait_until_or(
        cx,
        |cx| cx.find("branches.repo").is_some() && picked(cx).is_some(),
        picker_state,
    );
    cx.click("branches.repo");
    wait_until_or(cx, |cx| cx.find(("repo", 1usize)).is_some(), picker_state);
    cx.press("down");
    cx.press("down");
    cx.press("enter");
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
    assert_eq!(current_repo(cx), Some(api.clone()));

    // The menu of `web` opens its branches without making it the current one.
    open_repositories(cx);
    pick_for_repo(cx, &web, "branches");
    wait_until_or(cx, |cx| cx.find("branches.repo").is_some(), picker_state);
    assert_eq!(cx.find("branches.repo").unwrap().label(), Some("web"));
    assert_eq!(current_repo(cx), Some(api.clone()));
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
    assert_eq!(current_repo(cx), Some(api));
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
        label(cx, "branches.notMerged") == "many-commits is not fully merged"
    });
    assert_reachable(cx, "branches.notMerged.cancel");
    assert_reachable(cx, "branches.notMerged.go");
    cx.press("escape");
    wait_until(cx, |cx| cx.find("branches.picker").is_some());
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
    cx.click("add");
    wait_until(cx, |cx| cx.find(("place", 19usize)).is_some());
    assert_reachable(cx, "add.go");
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
    assert_eq!(labels(cx, "branches.picker.group"), ["Local", "More"]);
    assert_eq!(
        labels(cx, "branches.picker.row")[..3],
        ["main", "alpha", "beta"]
    );
    cx.press("secondary-b");
    assert!(cx.find("branches.picker").is_none());

    cx.leader("b");
    wait_until_or(cx, |cx| picked(cx).is_some(), picker_state);

    // The arrows and Ctrl+N/P move selection; → drills into actions and ← returns.
    assert_eq!(picked(cx).as_deref(), Some("main"));
    cx.press("down");
    assert_eq!(picked(cx).as_deref(), Some("alpha"));
    cx.press("ctrl-p");
    assert_eq!(picked(cx).as_deref(), Some("main"));
    cx.press("ctrl-n");
    assert_eq!(picked(cx).as_deref(), Some("alpha"));
    cx.press("right");
    assert_eq!(label(cx, "branches.picker"), "alpha");
    cx.press("left");
    assert_eq!(label(cx, "branches.picker"), "Branches");

    // A name nothing has makes a new branch.
    search(cx, "gamma", "New branch “gamma”…");
    cx.press("enter");
    wait_until_or(
        cx,
        |cx| text_in(cx, "branches.name").is_some_and(|e| e.focused() == Some(true)),
        picker_state,
    );
    assert_eq!(text_in(cx, "branches.name").unwrap().value(), Some("gamma"));
    cx.press("enter");
    wait_until_or(
        cx,
        |cx| current_branch(cx).as_deref() == Some("gamma") && cx.find("branches.name").is_none(),
        picker_state,
    );

    cx.press("secondary-b");
    wait_until_or(cx, |cx| picked(cx).is_some(), picker_state);
    // Recent has `main`; Tab switches to Local: ["gamma", "alpha", "beta", "main"].
    assert_eq!(
        labels(cx, "branches.picker.group"),
        ["Recent", "Local", "More"]
    );
    assert_eq!(picked(cx).as_deref(), Some("main"));
    cx.press("tab");
    assert_eq!(picked(cx).as_deref(), Some("gamma"));
    cx.press("down");
    cx.press("right");
    let acts = labels(cx, "branches.picker.row");
    let delete = acts.iter().position(|l| l == "Delete").unwrap();
    cx.press(&format!("secondary-{}", delete + 1));
    says(cx, "Deleted branch alpha", false);
    wait_until_or(
        cx,
        |cx| labels(cx, "branches.picker.row")[..4] == ["main", "gamma", "beta", "main"],
        picker_state,
    );
    assert!(
        cx.sb
            .git(&cx.sb.path("repos/app"), &["branch", "--list", "alpha"])
            .is_empty()
    );

    // Mod+4 picks "main" of the local ones directly.
    cx.press("secondary-4");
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
fn workspaces_detail_and_inspect_exclude_worktrees(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let api = repo(sb, "catalog/api");
        repo(sb, "catalog/web");
        let late = repo(sb, "late-order");
        let wt1 = sb.path("wt/api-1");
        let wt2 = sb.path("wt/api-2");
        let wt3 = sb.path("wt/late-1");
        sb.git(
            &api,
            &["worktree", "add", "-b", "a1", wt1.to_str().unwrap()],
        );
        sb.git(
            &api,
            &["worktree", "add", "-b", "a2", wt2.to_str().unwrap()],
        );
        sb.git(
            &late,
            &["worktree", "add", "-b", "s1", wt3.to_str().unwrap()],
        );

        let detached = sb.path("detached");
        std::fs::create_dir_all(&detached).unwrap();
        sb.git(&detached, &["init", "-q"]);
        sb.commit(&detached, "README.md", "detached\n", "initial");
        let other = api::save_workspace(&sb.state, "Detached".into(), None).unwrap();
        api::add_folder_in(&sb.state, Some(other), detached.display().to_string()).unwrap();
    });
    wait_until(cx, |cx| cx.workspace(|w, cx| w.view(cx).repos().len() == 6));

    let desc = |cx: &mut VisualTestContext, id: ElementId| {
        cx.find(id)
            .and_then(|e| e.description().map(String::from))
            .unwrap_or_default()
    };
    let late_path = path(cx.sb.path("repos/late-order"));
    let default_id = cx.workspace(|w, cx| w.view(cx).scope().id().workspace.clone());

    cx.press("secondary-o");
    wait_until(cx, |cx| cx.find("places").is_some());
    assert_eq!(label(cx, ("places.row", 0usize)), HERE);
    assert_eq!(label(cx, ("places.row", 1usize)), "Default");
    assert_eq!(desc(cx, ("places.row", 1usize).into()), "3 repositories");
    assert_eq!(label(cx, ("places.row", 2usize)), "Detached");
    assert_eq!(desc(cx, ("places.row", 2usize).into()), "1 repository");

    let groups = ["Missions", "Repositories", "This workspace"];
    cx.press("right");
    wait_until(cx, |cx| labels(cx, "places.group") == groups);
    assert_eq!(
        labels(cx, "places.row"),
        [
            "All repositories",
            "New mission…",
            "catalog/api",
            "catalog/web",
            "late-order",
            "Rename…",
            "Delete…"
        ]
    );
    wait_until_or(
        cx,
        |cx| desc(cx, ("places.row", 2usize).into()).ends_with("2 worktrees"),
        |cx| desc(cx, ("places.row", 2usize).into()),
    );
    assert!(
        !desc(cx, ("places.row", 3usize).into()).contains("worktree"),
        "got {}",
        desc(cx, ("places.row", 3usize).into())
    );
    assert!(
        desc(cx, ("places.row", 4usize).into()).ends_with("1 worktree"),
        "got {}",
        desc(cx, ("places.row", 4usize).into())
    );

    cx.input("late-order");
    wait_until(cx, |cx| labels(cx, "places.row") == ["late-order"]);
    cx.press("escape");
    wait_until(cx, |cx| cx.find("places").is_none());

    cx.press("secondary-o");
    wait_until(cx, |cx| cx.find("places").is_some());
    cx.press("down");
    cx.press("enter");
    wait_until(cx, |cx| cx.workspace(|w, cx| w.view(cx).repos().len() == 1));

    cx.press("secondary-o");
    wait_until(cx, |cx| cx.find("places").is_some());
    cx.press("up");
    cx.press("right");
    wait_until(cx, |cx| labels(cx, "places.group") == groups);
    cx.input("late-order");
    wait_until(cx, |cx| labels(cx, "places.row") == ["late-order"]);
    cx.press("enter");
    wait_until(cx, |cx| {
        cx.workspace(|w, cx| {
            w.view(cx).scope().id().workspace == default_id
                && w.view(cx).session_id() == sessions::MAIN
                && w.view(cx).current() == Some(late_path.as_str())
        })
    });
    assert!(cx.find("today").is_none());

    // Mod+1..Mod+9 pick visible rows in Places without leaking to window shortcuts.
    cx.press("secondary-o");
    wait_until(cx, |cx| cx.find("places").is_some());
    cx.press("secondary-9");
    assert!(
        cx.find("places").is_some(),
        "out-of-range Mod+digit stays in Places instead of leaking"
    );
    cx.press("secondary-3");
    wait_until(cx, |cx| cx.workspace(|w, cx| w.view(cx).repos().len() == 1));
    assert!(cx.find("places").is_none());
    cx.press("secondary-o");
    wait_until(cx, |cx| cx.find("places").is_some());
    cx.press("secondary-2");
    wait_until(cx, |cx| {
        cx.workspace(|w, cx| {
            w.view(cx).scope().id().workspace == default_id && w.view(cx).repos().len() == 6
        })
    });
    assert!(cx.find("places").is_none());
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
    assert_eq!(labels(cx, "branches.picker.group"), ["Local", "More"]);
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
            .find("Current branch")
            .label()
            .map(String::from)
    });
    assert_eq!(signal_label.as_deref(), Some("Current branch"));

    cx.executor().advance_clock(Duration::from_millis(200));
    settle(cx);
    cx.update(|w, cx| w.within(main_row.clone()).hover("Current branch", cx));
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
    assert_eq!(label(cx, "branches.picker"), "main");
    assert_eq!(
        labels(cx, "branches.picker.row")
            .first()
            .map(String::as_str),
        Some("New branch from here…")
    );
}

#[gpui_kit::test]
fn a_folder_added_for_agents_to_read_is_read_only(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "app");
        sb.clone_pair("kb/docs");
    });
    let docs = path(cx.sb.path("kb/docs"));
    let kb = path(cx.sb.path("kb"));
    open_repositories(cx);
    cx.click("add");
    look_in(cx, &kb);
    cx.click("add.read-only");
    cx.click("add.go");
    wait_until(cx, |cx| {
        cx.workspace(|w, cx| w.view(cx).is_read_only(&docs))
    });
    wait_until(cx, |cx| paths(cx).contains(&docs));
}

#[gpui_kit::test]
fn two_repositories_named_api_in_two_groups_and_in_the_picker(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "acme/api");
        let web = repo(sb, "acme/web");
        repo(sb, "acme/v1/svc");
        repo(sb, "acme/v2/svc");
        repo(sb, "beta/api");
        repo(sb, "beta/web");
        let wt = sb.path("wt/fix-login");
        sb.git(
            &web,
            &["worktree", "add", "-qb", "fix-login", wt.to_str().unwrap()],
        );
        let notes = sb.path("notes");
        std::fs::create_dir_all(&notes).unwrap();
        sb.git(&notes, &["init", "-q"]);
        sb.commit(&notes, "README.md", "notes\n", "initial");
        api::add_folder(&sb.state, None, path(&notes)).unwrap();
    });
    open_repositories(cx);

    let acme_api = path(cx.sb.path("repos/acme/api"));
    let beta_api = path(cx.sb.path("repos/beta/api"));
    let v1_svc = path(cx.sb.path("repos/acme/v1/svc"));
    let v2_svc = path(cx.sb.path("repos/acme/v2/svc"));
    let notes = path(cx.sb.path("notes"));

    let listed = listed_repos(cx);
    let name_of = |p: &str| {
        listed
            .iter()
            .find(|r| r.0 == p)
            .map(|r| r.1.clone())
            .unwrap_or_else(|| panic!("missing {p} in {listed:?}"))
    };
    assert_eq!(name_of(&acme_api), "api");
    assert_eq!(name_of(&beta_api), "api");
    assert_eq!(name_of(&v1_svc), "v1/svc");
    assert_eq!(name_of(&v2_svc), "v2/svc");
    assert_eq!(listed.last().map(|r| r.0.as_str()), Some(notes.as_str()));
    assert_eq!(label(cx, "other-folders"), "Other folders");

    open_all(cx);
    cx.workspace(|w, cx| w.set_current(Some(acme_api.clone()), cx));
    cx.click("branches");
    wait_until_or(
        cx,
        |cx| cx.find("branches.repo").is_some() && picked(cx).is_some(),
        picker_state,
    );
    assert_eq!(label(cx, "branches.repo"), "acme/api");
    cx.click("branches.repo");
    wait_until_or(cx, |cx| cx.find(("repo", 1usize)).is_some(), picker_state);
    let shown: Vec<String> = (1usize..12)
        .filter_map(|i| cx.find(("repo", i))?.label().map(String::from))
        .collect();
    assert_eq!(
        shown,
        [
            "api",
            "v1/svc",
            "v2/svc",
            "web",
            "fix-login",
            "api",
            "web",
            "notes"
        ]
    );
    let (groups_seen, web_x, fix_x, fix_texts) = cx.update(|w, cx| {
        w.render_frame(cx);
        let all = texts(w);
        let seen = |s: &str| all.iter().any(|t| t.visible() && t.text() == s);
        let [web_id, fix_id] = [4usize, 5].map(|i| ElementId::from(("repo", i)));
        let left_of = |id: &ElementId, text: &str| {
            all.iter()
                .find(|t| t.path().contains(id) && t.text() == text)
                .unwrap()
                .bounds()
                .left()
        };
        let fix_texts: Vec<_> = all
            .iter()
            .filter(|t| t.path().contains(&fix_id))
            .map(|t| t.text().to_string())
            .collect();
        (
            seen("acme") && seen("beta") && seen("Other folders"),
            left_of(&web_id, "web"),
            left_of(&fix_id, "fix-login"),
            fix_texts,
        )
    });
    assert!(groups_seen && fix_x > web_x);
    assert_eq!(fix_texts, ["fix-login"]);

    cx.click(("repo", 5usize));
    wait_until_or(
        cx,
        |cx| label(cx, "branches.repo") == "acme/web · fix-login",
        picker_state,
    );
}

#[gpui_kit::test]
fn worktrees_fold_remember_what_was_opened_and_open_for_trouble(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let api = repo(sb, "acme/api");
        for name in ["wt-a", "wt-b"] {
            let wt = sb.path(&format!("wt/{name}"));
            sb.git(
                &api,
                &["worktree", "add", "-qb", name, wt.to_str().unwrap()],
            );
        }
        let web = repo(sb, "acme/web");
        let bad = sb.path("wt/wt-bad");
        sb.git(
            &web,
            &["worktree", "add", "-qb", "wt-bad", bad.to_str().unwrap()],
        );
        sb.commit(&web, "README.md", "main line\n", "main edit");
        sb.commit(&bad, "README.md", "branch line\n", "branch edit");
        git_may_fail(sb, &bad, &["rebase", "main"]);
    });
    open_repositories(cx);

    let api = path(cx.sb.path("repos/acme/api"));
    let wt_a = path(cx.sb.path("wt/wt-a"));
    let wt_b = path(cx.sb.path("wt/wt-b"));
    let wt_bad = path(cx.sb.path("wt/wt-bad"));

    assert!(!paths(cx).contains(&wt_a));
    assert!(!paths(cx).contains(&wt_b));
    assert!(
        paths(cx).contains(&wt_bad),
        "troubled worktree opens by itself"
    );
    let stopped = "a rebase is not finished, 1 file has conflicts";
    assert_eq!(facts(cx, &wt_bad), ["no branch", stopped]);

    let toggle = worktrees_toggle(cx, &api);
    assert_eq!(label(cx, toggle.clone()), "2 worktrees");
    cx.click(toggle);
    assert!(paths(cx).contains(&wt_a) && paths(cx).contains(&wt_b));

    cx.press("left");
    assert!(!paths(cx).contains(&wt_a));
    cx.press("right");
    assert!(paths(cx).contains(&wt_a));

    cx.update(|_, cx| ui_state::flush(cx));
    let file = std::fs::read_to_string(cx.sb.state.config_dir.join("ui.json")).unwrap();
    assert!(file.contains("repos.open"), "{file}");

    cx.update(|w, _| w.remove_window());
    settle(cx);
    let w = cx.cx.cx.update(shell::open).unwrap();
    let again = &mut VisualTestContext::from_window(w, &cx.cx.cx);
    open_repositories(again);
    wait_until(again, |cx| {
        paths(cx).contains(&wt_a) && paths(cx).contains(&wt_b)
    });
}

#[gpui_kit::test]
fn state_words_owners_and_single_row_height(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        std::fs::create_dir_all(sb.path("repos/acme")).unwrap();
        let api = sb.clone_pair("repos/acme/api");
        let ahead = sb.clone_pair("repos/acme/ahead");
        let seed = sb.path("seed");
        sb.commit(&seed, "u1.txt", "1\n", "up 1");
        sb.commit(&seed, "u2.txt", "2\n", "up 2");
        sb.git(&seed, &["push", "-q", "origin", "main"]);
        sb.git(&api, &["fetch", "-q"]);
        sb.commit(&ahead, "a1.txt", "1\n", "local 1");
        sb.commit(&ahead, "a2.txt", "2\n", "local 2");

        let dirty = repo(sb, "acme/dirty");
        write(&dirty, [("edit.txt", "x")]);
        repo(sb, "acme/clean");
        let infra = repo(sb, "acme/infra");
        sb.git(&infra, &["checkout", "-q", "--detach", "HEAD"]);

        let web = repo(sb, "acme/web");
        let fix = sb.path("wt/fix-login");
        sb.git(
            &web,
            &["worktree", "add", "-qb", "fix-login", fix.to_str().unwrap()],
        );
        write(&fix, [("a.txt", "1")]);
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        sessions::adopt(&sb.state, &ws, "Login by link", &[path(&fix)]).unwrap();

        let detached = sb.path("wt/detached-wt");
        sb.git(
            &web,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                detached.to_str().unwrap(),
            ],
        );
    });
    open_repositories(cx);

    let api = path(cx.sb.path("repos/acme/api"));
    let ahead = path(cx.sb.path("repos/acme/ahead"));
    let dirty = path(cx.sb.path("repos/acme/dirty"));
    let clean = path(cx.sb.path("repos/acme/clean"));
    let infra = path(cx.sb.path("repos/acme/infra"));
    let web = path(cx.sb.path("repos/acme/web"));
    let fix = path(cx.sb.path("wt/fix-login"));
    let detached = path(cx.sb.path("wt/detached-wt"));

    assert_eq!(facts(cx, &api), ["main", "2 to pull"]);
    assert_eq!(facts(cx, &ahead), ["main", "2 to push"]);
    assert_eq!(facts(cx, &dirty), ["main", "1 file not committed"]);
    assert_eq!(facts(cx, &clean), ["main"]);
    assert_eq!(facts(cx, &infra), ["no branch"]);
    assert!(
        !paths(cx).contains(&detached),
        "worktree on no branch is ordinary and does not auto-open"
    );

    let toggle = worktrees_toggle(cx, &web);
    cx.click(toggle);
    assert_eq!(
        owner(cx, &fix).as_deref(),
        Some("the mission Login by link")
    );
    assert_eq!(
        facts(cx, &fix),
        ["1 file not committed"],
        "branch repeating worktree name is omitted"
    );
    assert_eq!(owner(cx, &detached).as_deref(), Some("by hand"));
    assert_eq!(facts(cx, &detached), ["no branch"]);

    let heights: Vec<_> = listed_repos(cx)
        .into_iter()
        .map(|(_, _, id)| cx.find(id).unwrap().bounds().size.height)
        .collect();
    assert!(heights.len() >= 8);
    assert!(
        heights.iter().all(|h| *h == heights[0]),
        "all rows keep one height: {heights:?}"
    );
}

#[gpui_kit::test]
fn needs_a_hand_switch_leaves_only_troubled_rows(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        std::fs::create_dir_all(sb.path("repos/acme")).unwrap();
        let behind = sb.clone_pair("repos/acme/behind");
        let seed = sb.path("seed");
        sb.commit(&seed, "u.txt", "1\n", "up");
        sb.git(&seed, &["push", "-q", "origin", "main"]);
        sb.git(&behind, &["fetch", "-q"]);

        repo(sb, "acme/clean");
        let detached = repo(sb, "acme/detached");
        sb.git(&detached, &["checkout", "-q", "--detach", "HEAD"]);
        repo(sb, "acme/broken");

        let web = repo(sb, "acme/web");
        let conflict = sb.path("wt/wt-conflict");
        sb.git(
            &web,
            &[
                "worktree",
                "add",
                "-qb",
                "wt-conflict",
                conflict.to_str().unwrap(),
            ],
        );
        sb.commit(&web, "README.md", "main\n", "main");
        sb.commit(&conflict, "README.md", "branch\n", "branch");
        git_may_fail(sb, &conflict, &["merge", "main"]);
    });
    open_repositories(cx);

    let clean = path(cx.sb.path("repos/acme/clean"));
    let behind = path(cx.sb.path("repos/acme/behind"));
    let detached = path(cx.sb.path("repos/acme/detached"));
    let broken = path(cx.sb.path("repos/acme/broken"));
    let web = path(cx.sb.path("repos/acme/web"));
    let conflict = path(cx.sb.path("wt/wt-conflict"));

    cx.repo(&broken, |r, cx| {
        r.auto_fetch_error = Some("remote unreachable".into());
        cx.notify();
    });
    wait_until(cx, |cx| {
        label(cx, "repositories.needs-hand") == "Needs a hand 3"
    });
    assert_eq!(facts(cx, &broken), ["main", "fetch failed"]);
    let stopped = "a merge is not finished, 1 file has conflicts";
    assert_eq!(facts(cx, &conflict), [stopped]);

    cx.click("repositories.needs-hand");
    let shown = paths(cx);
    assert!(shown.contains(&detached));
    assert!(shown.contains(&broken));
    assert!(shown.contains(&web));
    assert!(shown.contains(&conflict));
    assert!(!shown.contains(&clean));
    assert!(!shown.contains(&behind));

    cx.click("repositories.needs-hand");
    let all = paths(cx);
    assert!(all.contains(&clean) && all.contains(&behind));
}

#[gpui_kit::test]
fn merged_and_clean_sheet_removes_only_what_is_picked(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "acme/api");
        let web = repo(sb, "acme/web");
        for name in ["wt-one", "wt-two", "wt-unmerged"] {
            let wt = sb.path(&format!("wt/{name}"));
            sb.git(
                &web,
                &["worktree", "add", "-qb", name, wt.to_str().unwrap()],
            );
        }
        let unmerged = sb.path("wt/wt-unmerged");
        sb.commit(&unmerged, "wip.txt", "wip\n", "wip");
    });
    open_repositories(cx);

    let wt_one = cx.sb.path("wt/wt-one");
    let wt_two = cx.sb.path("wt/wt-two");
    let wt_unmerged = cx.sb.path("wt/wt-unmerged");

    wait_until(cx, |cx| {
        label(cx, "repositories.cleanup") == "2 worktrees are merged and clean"
    });
    assert!(wt_one.exists() && wt_two.exists() && wt_unmerged.exists());

    cx.click("repositories.cleanup.review");
    wait_until(cx, |cx| ready(cx, "trees.go"));
    assert!(wt_one.exists() && wt_two.exists());
    assert_eq!(label(cx, "trees.go"), "Remove 2");
    let says = label(cx, ("trees.row", 0usize));
    assert_eq!(says, "acme/web · wt-one, by hand: clean");

    cx.click(("trees.pick", 1usize));
    assert_eq!(label(cx, "trees.go"), "Remove 1");
    cx.click("trees.go");
    wait_until(cx, |cx| cx.find("trees.sheet").is_none());
    wait_until(cx, |_| !wt_one.exists());
    assert!(wt_two.exists(), "unpicked worktree stays");
    assert!(wt_unmerged.exists(), "unmerged worktree stays");
    wait_until(cx, |cx| {
        label(cx, "repositories.cleanup") == "1 worktree is merged and clean"
    });
}

#[gpui_kit::test]
fn pull_all_here_and_page_pull_count_only_fast_forwardable_repos(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        layout(sb);
        let mid = sb.repo("group/mid");
        sb.git(&sb.root(), &["clone", "-q", "origin.git", &path(&mid)]);
        sb.git(&mid, &["reset", "-q", "--hard", "HEAD~1"]);
        sb.git(&mid, &["switch", "-qc", "side"]);
        sb.commit(&mid, "side.txt", "side\n", "side");
        sb.git(&mid, &["switch", "-q", "main"]);
        sb.git(&mid, &["merge", "-q", "--no-ff", "--no-commit", "side"]);
    });
    open_repositories(cx);
    let [api, web, mid] = ["group/api", "group/web", "group/mid"].map(|n| path(cx.sb.repo(n)));
    let group_btn = SharedString::from(format!("folder:{}", path(cx.sb.repo("group"))));

    assert_eq!(label(cx, "pull-all"), "Pull 1");
    cx.click(group_btn.clone());
    wait_until(cx, |cx| cx.find("pull-folder").is_some());
    assert_eq!(label(cx, "pull-folder"), "Pull all here (1)");
    cx.click("pull-folder");
    says(cx, "Pulled 1 of 1 repositories", false);

    wait_until(cx, |cx| facts(cx, &api) == ["main"]);
    assert_eq!(facts(cx, &web), ["main", "1 to pull, 1 to push"]);
    let stopped = "a merge is not finished, 1 to pull, 1 file not committed";
    assert_eq!(facts(cx, &mid), ["main", stopped]);
    wait_until(cx, |cx| {
        cx.find("pull-all")
            .is_some_and(|b| b.disabled() == Some(true) && b.label() == Some("Pull"))
    });
    cx.click(group_btn);
    wait_until(cx, |cx| {
        cx.find("pull-folder")
            .is_some_and(|b| b.disabled() == Some(true) && b.label() == Some("Pull all here"))
    });
}

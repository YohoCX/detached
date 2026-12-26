use std::time::Duration;

use crate::common::*;
use detached_app::actions;
use detached_app::files::{self, DiffDoc, Side};
use detached_app::pages;
use detached_core::api;
use detached_core::types::{AccountInput, MrAction, Provider};
use detached_forge_fake::{Forge, Kind, Pipeline, Request, Status};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    ElementId, ScrollDelta, SharedString, TestAppContext, VisualContext, VisualTestContext,
    WindowVisibility, point, px,
};
use kernel::doc::Doc;
use kernel::invalidate;
use kernel::repo::Repo;
use serde_json::{Value, json};

#[path = "forge/mr_page.rs"]
mod mr_page;
#[path = "forge/pipelines.rs"]
mod pipelines;

/// Makes the forge repo `name` (`gitlab`, `github`) current.
fn show(cx: &mut VisualTestContext, name: &str) {
    cx.workspace(|w, cx| {
        let repo = w
            .view(cx)
            .repos()
            .iter()
            .find(|r| r.name == name)
            .unwrap()
            .path
            .clone();
        w.set_current(Some(repo), cx)
    });
    settle(cx);
}

fn repo_path(cx: &mut VisualTestContext, name: &str) -> String {
    cx.workspace(|w, cx| {
        w.view(cx)
            .repos()
            .iter()
            .find(|r| r.name == name)
            .unwrap()
            .path
            .clone()
    })
}

fn mr_tab_id(repo: &str, number: u64) -> SharedString {
    format!("doc.mr.{repo}.{number}").into()
}

fn pick_menu_item(cx: &mut VisualTestContext, name: &str) {
    let item = ["menu.item", "repo"]
        .into_iter()
        .flat_map(|prefix| (0usize..20).map(move |n| (prefix, n)))
        .find(|&id| label(cx, id).as_deref() == Some(name))
        .unwrap_or_else(|| panic!("menu item {name:?}"));
    cx.click(item);
}

fn shown_mr(cx: &mut VisualTestContext) -> Option<u64> {
    match cx.workspace(|w, cx| w.view(cx).shown().cloned()) {
        Some(Doc::Mr { number, .. }) => Some(number),
        _ => None,
    }
}

fn said(cx: &mut VisualTestContext) -> Option<String> {
    cx.activity(|s, _| s.message().map(|m| m.text))
}

fn click_in(cx: &mut VisualTestContext, scope: impl Into<ElementId>, id: impl Into<ElementId>) {
    let (scope, id) = (scope.into(), id.into());
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.within(scope).click(id, cx)
    });
    settle(cx);
}

/// Hovers a `list_row` so its hover actions are shown, then clicks `id` inside it.
fn click_action(cx: &mut VisualTestContext, row: impl Into<ElementId>, id: impl Into<ElementId>) {
    let (row, id) = (row.into(), id.into());
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.hover(row.clone(), cx);
        w.render_frame(cx);
        w.within(row).click(id, cx)
    });
    settle(cx);
}

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id)?.label().map(String::from)
}

fn label_in(
    cx: &mut VisualTestContext,
    scope: impl Into<ElementId>,
    id: impl Into<ElementId>,
) -> Option<String> {
    find_in(cx, scope, id)?.label().map(String::from)
}

fn value(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    let id = id.into();
    let typed = text_in(cx, id.clone()).or_else(|| cx.find(id))?;
    typed.value().map(String::from)
}

fn type_into(cx: &mut VisualTestContext, id: impl Into<ElementId>, text: &str) {
    cx.click(id);
    cx.input(text);
}

fn top(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> f32 {
    cx.find(id).unwrap().bounds().origin.y.into()
}

/// `id` in `scope`, shown and not disabled by an action in flight.
fn ready_in(
    cx: &mut VisualTestContext,
    scope: impl Into<ElementId>,
    id: impl Into<ElementId>,
) -> bool {
    find_in(cx, scope, id).is_some_and(|e| e.disabled() != Some(true))
}

fn wrote(forge: &Forge, path: &str, body: Option<Value>) -> bool {
    let hit = |w: &detached_forge_fake::Write| {
        w.method == "POST" && w.path == path && body.as_ref().is_none_or(|b| &w.body == b)
    };
    forge.writes().iter().any(hit)
}

/// A write of exactly `body`.
fn sent(forge: &Forge, method: &str, path: &str, body: Value) -> bool {
    let hit =
        |w: &detached_forge_fake::Write| w.method == method && w.path == path && w.body == body;
    forge.writes().iter().any(hit)
}

fn requested(forge: &Forge, path: &str) -> usize {
    forge.requests().iter().filter(|r| r.path == path).count()
}

fn line(i: usize) -> (&'static str, usize) {
    ("line", i)
}

/// Opens all runs of `repo` from Checks.
fn show_runs(cx: &mut VisualTestContext, repo: &str) {
    cx.click("tab.checks");
    let mut at = None;
    wait_until(cx, |cx| {
        at = (0usize..3).find(|&i| label(cx, ("checks.repo", i)).as_deref() == Some(repo));
        at.is_some()
    });
    cx.click(("checks.all", at.unwrap()));
}

/// Opens the page of pipelines and expands pipeline `id`.
fn open_pipeline(cx: &mut VisualTestContext, id: u64) {
    act(cx, "panel.pipelines");
    let row = ("pipeline", id);
    wait_until(cx, |cx| label(cx, row).is_some());
    assert_eq!(label(cx, row).as_deref(), Some("feature"));
    assert_eq!(label_in(cx, row, "status").as_deref(), Some("Passed"));
    cx.click(row);
    wait_until(cx, |cx| {
        label_in(cx, ("jobs", id), ("job", id + 1)).is_some()
    });
    assert!(label(cx, ("job", id + 1)).unwrap().contains("build"));
}

#[gpui_kit::test]
fn the_gitlab_list_row_opens_the_mr(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge(cx);
    let cx = &mut app;
    show(cx, "gitlab");
    act(cx, "panel.mergeRequests");
    let row = ("mr", 1u64);
    wait_until(cx, |cx| label(cx, row).is_some());
    assert_eq!(label(cx, row).as_deref(), Some("Add feature"));
    let texts = row_texts(cx, row);
    assert!(
        texts.iter().any(|t| t == "!1 · tester · feature → main"),
        "{texts:?}"
    );
    assert_eq!(cx.find(row).unwrap().selected(), Some(false));
    cx.click(row);
    wait_until(cx, |cx| {
        label(cx, "mr.title").as_deref() == Some("Add feature")
    });
    assert_eq!(
        shown_mr(cx),
        None,
        "a page of its own, not a tab of a mission"
    );
    act(cx, "nav.back");
    wait_until(cx, |cx| label(cx, row).is_some());

    let (core, repo) = cx.workspace(|w, cx| {
        (
            kernel::core(cx).clone(),
            w.view(cx).current().unwrap().to_string(),
        )
    });
    let head_sha = api::get_mr(&core, &repo, 1).unwrap().head_sha;
    api::mr_action(&core, &repo, 1, &MrAction::Approve { head_sha }).unwrap();
    cx.click("mrs.refresh");
    wait_until(cx, |cx| {
        label_in(cx, row, "approvals").as_deref() == Some("✓1")
    });
}

#[gpui_kit::test]
fn the_create_form_waits_for_a_status_not_read_yet(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge(cx);
    let cx = &mut app;
    let (gitlab, _) = on_topic(cx);
    cx.update(|_, cx| Repo::update(cx, &gitlab, |r, _| r.status = None));
    act(cx, "mr.create");
    pick_checkout(cx, "gitlab");
    wait_until(cx, |cx| cx.find("mr.form").is_some());
    let from = label(cx, ("mr.from", 0usize));
    assert_eq!(from.as_deref(), Some("group/app:topic into group/app"));
}

#[gpui_kit::test]
fn creates_an_mr_from_the_current_branch(cx: &mut TestAppContext) {
    let (mut app, forge, _) = open_forge(cx);
    let cx = &mut app;
    let repo = cx.sb.forge_dir().join("gitlab");
    cx.sb.git(&repo, &["switch", "-qc", "topic"]);
    cx.sb
        .commit_files(&repo, "topic work", [("topic.txt", "topic\n")]);
    cx.sb
        .git(&repo, &["update-ref", "refs/remotes/origin/topic", "HEAD"]);
    cx.sb.git(
        &repo,
        &["branch", "-q", "--set-upstream-to", "origin/topic"],
    );
    show(cx, "gitlab");
    cx.update(|_, cx| invalidate::rescan(cx));
    let path = repo.display().to_string();
    let upstream = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| Repo::get(cx, &path)?.status()?.upstream.clone())
    };
    // Until then the create button can show under the old branch, read after the switch.
    wait_until(cx, |cx| upstream(cx).as_deref() == Some("origin/topic"));

    act(cx, "panel.mergeRequests");
    act(cx, "mr.create");
    wait_until(cx, |cx| cx.find("mr.form").is_some());
    type_into(cx, "mr.description", "Half a thought");
    cx.press("escape");
    assert!(cx.find("mr.form").is_none(), "Escape closes the form");
    act(cx, "mr.create");
    wait_until(cx, |cx| cx.find("mr.form").is_some());
    let typed = value(cx, "mr.description");
    assert_eq!(typed.as_deref(), Some("Half a thought"), "kept by Escape");
    cx.click("mr.cancel");
    act(cx, "mr.create");
    wait_until(cx, |cx| cx.find("mr.form").is_some());
    let typed = value(cx, "mr.description");
    assert_eq!(typed.as_deref(), Some(""), "dropped by Cancel");
    let from = label(cx, ("mr.from", 0usize));
    assert_eq!(from.as_deref(), Some("group/app:topic into group/app"));
    assert_eq!(value(cx, "mr.title").as_deref(), Some("topic work"));
    assert_eq!(label(cx, ("mr.target", 0usize)).as_deref(), Some("main"));
    assert_eq!(text_in(cx, "mr.title").unwrap().focused(), Some(true));
    let draft = |cx: &mut VisualTestContext| cx.find("mr.draft").unwrap().checked();
    assert_eq!(draft(cx), Some(false));
    cx.click("mr.draft");
    assert_eq!(draft(cx), Some(true));
    cx.click("mr.draft");
    type_into(cx, "mr.description", "Why");
    cx.click("mr.submit");
    wait_until(cx, |cx| label(cx, "mr.number").as_deref() == Some("!2"));
    let body = json!({ "source_branch": "topic", "target_branch": "main", "title": "topic work", "description": "Why" });
    let api = "/gitlab/api/v4/projects/group/app/merge_requests";
    assert!(wrote(&forge, api, Some(body)), "{:?}", forge.writes());
    assert!(cx.find("mr.form").is_none());
    assert_eq!(label(cx, "mr.title").as_deref(), Some("topic work"));
}

#[gpui_kit::test]
fn an_ambiguous_host_says_so_and_settings_picks_the_account(cx: &mut TestAppContext) {
    let (mut app, forge, _) = open_forge(cx);
    let cx = &mut app;
    let core = cx.update(|_, cx| kernel::core(cx).clone());
    let second = AccountInput {
        id: None,
        provider: Provider::GitlabSelfHosted,
        base_url: forge.gitlab(),
        username: "other".into(),
        label: "Second GitLab".into(),
        token: Some("gitlab-token".into()),
    };
    api::save_account(&core, second).unwrap();
    show(cx, "gitlab");
    open_tab(cx, "tool.MRs");
    let ambiguous = |l: String| l.starts_with("Several accounts fit 127.0.0.1");
    wait_until(cx, |cx| label(cx, "mrs.setup").is_some_and(ambiguous));
    cx.click("forge.connect");
    let account = ("settings.forgeAccount", 0usize);
    wait_until(cx, |cx| cx.find(account).is_some());
    cx.click(account);
    cx.update(|w, cx| {
        w.render_frame(cx);
        let menu = w.within(("menu", 0usize));
        let named = |n: &usize| {
            let option = menu.try_find(("option", *n));
            option.is_some_and(|o| o.label() == Some("Fake GitLab"))
        };
        let n = (0..10usize).find(named).expect("the account is offered");
        w.within(("menu", 0usize)).click(("option", n), cx);
    });
    settle(cx);
    let repo = cx.workspace(|w, cx| w.view(cx).current().unwrap().to_string());
    wait_until(cx, |_| {
        api::get_settings(&core).forge_accounts.contains_key(&repo)
    });
    open_tab(cx, "tool.MRs");
    wait_until(cx, |cx| label(cx, ("mr", 1u64)).is_some());
    assert!(cx.find("mrs.setup").is_none());
}

#[gpui_kit::test]
fn the_mr_list_is_one_request_and_a_repo_returned_to_shows_its_cache(cx: &mut TestAppContext) {
    let (mut app, forge, _) = open_forge(cx);
    let cx = &mut app;
    show(cx, "gitlab");
    let graphql = Request {
        method: "POST".into(),
        path: "/gitlab/api/graphql".into(),
    };
    // Home asks for what waits for a review.
    wait_until(cx, |_| forge.requests().contains(&graphql));
    let before = forge.requests().len();
    open_tab(cx, "tool.MRs");
    let row = ("mr", 1u64);
    wait_until(cx, |cx| label(cx, row).is_some());
    let lists = forge.requests().split_off(before).into_iter();
    let lists: Vec<_> = lists.filter(|r| r.path == graphql.path).collect();
    assert_eq!(lists, std::slice::from_ref(&graphql));

    show(cx, "github");
    wait_until(cx, |cx| {
        row_texts(cx, row).iter().any(|t| t.starts_with("#1 · "))
    });
    forge.delay(3000);
    let back = forge.requests().len();
    show(cx, "gitlab");
    let texts = row_texts(cx, row);
    assert!(
        label(cx, row).as_deref() == Some("Add feature")
            && texts.iter().any(|t| t.starts_with("!1 · ")),
        "the cached list shows at once: {texts:?}"
    );
    wait_until(cx, |_| forge.requests()[back..].contains(&graphql));
}

#[gpui_kit::test]
fn mr_create_without_an_upstream_says_so(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| drop(repo(sb, "solo")));
    let cx = &mut app;
    assert!(cx.update(|w, cx| actions::run(w, cx, "mr.create")));
    let text = "Push this branch first, then create its merge request";
    wait_until(cx, |cx| said(cx).as_deref() == Some(text));
    assert!(cx.find("mr.new").is_none() && cx.find("mr.chip").is_none());
}

#[gpui_kit::test]
fn the_list_filters_searches_and_polls_every_60_s(cx: &mut TestAppContext) {
    let (mut app, forge, _) = open_forge(cx);
    let cx = &mut app;
    show(cx, "gitlab");
    wait_until(cx, |_| requested(&forge, "/gitlab/api/graphql") >= 1);
    let before = requested(&forge, "/gitlab/api/graphql");
    open_tab(cx, "tool.MRs");
    let row = ("mr", 1u64);
    wait_until(cx, |cx| label(cx, row).is_some());
    choose(cx, "mrs.filter", "Review requested");
    assert_eq!(value(cx, "mrs.filter").as_deref(), Some("Review requested"));
    let none = |cx: &mut VisualTestContext| label(cx, "mrs.note");
    wait_until(cx, |cx| none(cx).as_deref() == Some("No merge requests"));
    choose(cx, "mrs.filter", "Open");
    assert_eq!(value(cx, "mrs.filter").as_deref(), Some("Open"));
    assert!(label(cx, row).is_some(), "the Open list is cached");

    type_into(cx, "mrs.search", "feat");
    assert!(label(cx, row).is_some());
    cx.input("zz");
    assert!(label(cx, row).is_none());
    assert_eq!(none(cx).as_deref(), Some("No merge requests match"));

    let count = || requested(&forge, "/gitlab/api/graphql") - before;
    // Open, Review requested, Open again; the last may still be on its way.
    wait_until(cx, |_| count() == 3);
    let start = cx.executor().now();
    cx.executor().advance_clock(Duration::from_secs(60));
    wait_until(cx, |_| count() > 3);
    assert!(cx.executor().now() - start < Duration::from_secs(62));
    assert_eq!(count(), 4);
}

/// Shows MR 1 of the forge repo `name`, loaded.
fn open_mr(cx: &mut VisualTestContext, name: &str) {
    show(cx, name);
    let repo = cx.workspace(|w, cx| w.view(cx).current().unwrap().to_string());
    cx.workspace(|w, cx| w.show(Doc::Mr { repo, number: 1 }, cx));
    wait_until_or(
        cx,
        |cx| label(cx, "mr.title").is_some(),
        |cx| {
            format!(
                "name={name:?}, title={:?}, state={:?}, shown={:?}",
                label(cx, "mr.title"),
                label(cx, "mr.state"),
                cx.workspace(|w, cx| w.view(cx).shown().cloned()),
            )
        },
    );
}

const GL_MR: &str = "/gitlab/api/v4/projects/group/app/merge_requests/1";

/// Hovers line `n` on `side` ("old" or "new") of the MR's diff.
fn hover(cx: &mut VisualTestContext, side: &'static str, n: usize) {
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.hover(diff_line(side, n), cx)
    });
    settle(cx);
}

/// Whether line `n` on `side` shows the "+".
fn plus_at(cx: &mut VisualTestContext, side: &'static str, n: usize) -> bool {
    hover(cx, side, n);
    cx.find("diff.add").is_some()
}

/// Changes, then the file row `i`, until its diff shows line 1.
fn open_file(cx: &mut VisualTestContext, i: usize) {
    click_in(cx, "mr.tabs", ("option", 2usize));
    wait_until(cx, |cx| cx.find(("file", i)).is_some());
    cx.click(("file", i));
    wait_until(cx, |cx| cx.find(diff_line("new", 1)).is_some());
}

/// A line comment through the "+" on line `n` of `side`.
fn comment_at(cx: &mut VisualTestContext, side: &'static str, n: usize, text: &str) {
    hover(cx, side, n);
    cx.click("diff.add");
    assert!(find_in(cx, "mr.diff", "thread.text").is_some(), "the draft");
    cx.input(text);
}

#[gpui_kit::test]
fn the_live_frame_opens_failed_pipelines_and_merge_requests(cx: &mut TestAppContext) {
    let (mut app, _forge, _seed) = open_forge_setup(cx, |_, _, seed| {
        seed.projects[0].pipelines[0].status = Status::Failed;
    });
    let cx = &mut app;
    enter_room(cx, "main");
    show(cx, "gitlab");
    open_tab(cx, "tab.checks");
    wait_until(cx, |cx| {
        tab_state(cx, "tab.checks").is_some_and(|s| s.contains("#100: failed"))
    });
    show_runs(cx, "gitlab");
    wait_until(cx, |cx| {
        label_in(cx, ("pipeline", 100u64), "status").as_deref() == Some("Failed")
    });
    assert!(on_screen(cx, "bottom.Pipelines"));

    open_tab(cx, "tool.MRs");
    wait_until(cx, |cx| label(cx, ("mr", 1u64)).is_some());
    cx.click(("mr", 1u64));
    assert_eq!(shown_mr(cx), Some(1));
}

#[gpui_kit::test]
fn loopback_forge_routes_actions_and_resumes_a_live_job_log(cx: &mut TestAppContext) {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::Arc;

    use detached_core::error::Error;
    use detached_forge_fake::{Job, Mr, MrState, Project, Seed};
    use futures::StreamExt;
    use futures::channel::mpsc;
    use kernel::calls::{Pipe, serve_local};
    use kernel::remote::{LinkState, Remote};

    let host = cx.new_app();
    let sb = Sandbox::new();
    let forge = forge(
        &sb,
        Seed {
            user: "tester".into(),
            projects: vec![],
        },
    );
    let mut app = open_app_with(cx, |sb| {
        let repo = repo(sb, "project");
        let origin = format!("{}/group/app.git", forge.gitlab());
        sb.git(&repo, &["remote", "add", "origin", &origin]);
        sb.git(&repo, &["switch", "-qc", "feature"]);
        sb.git(
            &repo,
            &["update-ref", "refs/remotes/origin/feature", "HEAD"],
        );
        sb.git(&repo, &["branch", "--set-upstream-to", "origin/feature"]);
    });
    let path = app.sb.path("repos/project").canonicalize().unwrap();
    let repo = path.display().to_string();
    let base = sb.git(&path, &["rev-parse", "HEAD"]);
    let head = sb.commit(&path, "feature.txt", "remote feature\n", "host feature");
    sb.git(
        &path,
        &["update-ref", "refs/remotes/origin/feature", "HEAD"],
    );
    let cx = &mut app;
    forge.reset(Seed {
        user: "tester".into(),
        projects: vec![Project {
            forge: Kind::Gitlab,
            path: "group/app".into(),
            default_branch: "main".into(),
            mrs: vec![Mr {
                number: 1,
                title: "Host feature".into(),
                description: "Review this change".into(),
                author: "tester".into(),
                state: MrState::Open,
                draft: false,
                source_branch: "review".into(),
                target_branch: "main".into(),
                base_sha: base,
                head_sha: head.clone(),
                source: None,
            }],
            pipelines: vec![Pipeline {
                id: 100,
                r#ref: "feature".into(),
                sha: head,
                status: Status::Running,
                jobs: vec![Job {
                    id: 101,
                    name: "build".into(),
                    stage: "build".into(),
                    status: Status::Running,
                    log: "host λ\n".into(),
                }],
                source: Some("merge_request_event".into()),
            }],
            issues: vec![],
            git: None,
        }],
    });
    api::mr_action(
        &sb.state,
        &repo,
        1,
        &MrAction::Comment {
            body: "Host thread".into(),
        },
    )
    .unwrap();
    let (workspace, _) = api::add_folder_in(&sb.state, None, repo.clone()).unwrap();
    let Sandbox { dir: _host, state } = sb;
    host.update(|cx| kernel::init(Arc::new(state), cx));

    let (tx, mut pipes) = mpsc::unbounded();
    let served = Rc::new(RefCell::new(Vec::new()));
    let routes = served.clone();
    let _server = host.update(|cx| {
        kernel::spawn(cx, async move |cx| {
            while let Some(pipe) = pipes.next().await {
                routes
                    .borrow_mut()
                    .push(cx.update(|cx| serve_local(cx, pipe)));
            }
        })
    });
    let disconnected = Rc::new(Cell::new(false));
    let deny_open = disconnected.clone();
    let remote = cx.update(|_, cx| {
        Remote::connect(
            "home".into(),
            workspace,
            move || {
                if deny_open.get() {
                    return std::future::ready(Err(Error::Other(
                        "loopback temporarily offline".into(),
                    )));
                }
                let (client, host) = Pipe::pair();
                std::future::ready(
                    tx.unbounded_send(host)
                        .map(|()| client)
                        .map_err(|_| Error::Other("loopback host closed".into())),
                )
            },
            cx,
        )
    });
    let online = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    };
    wait_until(cx, online);

    show(cx, "project");
    open_tab(cx, "tool.MRs");
    wait_until(cx, |cx| cx.find("mrs.setup").is_some());
    let scope = cx.update(|_, cx| remote.read(cx).scope().id().clone());
    cx.workspace(|w, cx| {
        w.switch_scope(&scope, cx);
        w.set_current(Some(repo.clone()), cx);
    });

    open_tab(cx, "tool.MRs");
    let row = ("mr", 1u64);
    wait_until(cx, |cx| {
        label(cx, row).is_some_and(|s| s.contains("Host feature"))
    });
    cx.click(row);
    wait_until(cx, |cx| {
        label(cx, "mr.title").as_deref() == Some("Host feature")
    });
    assert_eq!(
        label_in(cx, ("thread", 0usize), ("note", 0usize)).as_deref(),
        Some("Host thread")
    );
    click_in(cx, "mr.tabs", ("option", 1usize));
    wait_until(cx, |cx| {
        label(cx, ("commit", 0usize)).is_some_and(|s| s.ends_with("host feature"))
    });
    click_in(cx, "mr.tabs", ("option", 3usize));
    let pipeline = ("pipeline", 100u64);
    wait_until(cx, |cx| cx.find(pipeline).is_some());
    let job = ("job", 101u64);
    wait_until(cx, |cx| cx.find(job).is_some());
    cx.click(job);
    wait_until(cx, |cx| label(cx, line(0)).as_deref() == Some("host λ"));
    assert!(cx.find("job.following").is_some());
    cx.click("job.open");
    assert_eq!(
        cx.opened_url(),
        Some(format!("{}/group/app/-/jobs/101", forge.gitlab()))
    );

    disconnected.set(true);
    drop(served.borrow_mut().remove(0));
    wait_until(cx, |cx| !online(cx));
    cx.executor().advance_clock(Duration::from_secs(3));
    wait_until(cx, |cx| {
        label(cx, "job.retrying").as_deref() == Some("Retrying on the host…")
    });
    assert_eq!(label(cx, line(0)).as_deref(), Some("host λ"));
    forge.append(
        Kind::Gitlab,
        "group/app",
        101,
        "resumed\n",
        Some(Status::Success),
    );
    disconnected.set(false);
    cx.update(|_, cx| remote.read(cx).retry());
    cx.executor().advance_clock(Duration::from_secs(1));
    wait_until(cx, online);
    cx.executor().advance_clock(Duration::from_secs(3));
    wait_until(cx, |cx| label(cx, line(1)).as_deref() == Some("resumed"));
    assert_eq!(label(cx, line(0)).as_deref(), Some("host λ"));
    assert!(cx.find(line(2)).is_none());
    assert!(cx.find("job.following").is_none());

    open_mr(cx, "project");
    click_in(cx, "mr.tabs", ("option", 0usize));
    cx.click("mr.open");
    assert_eq!(
        cx.opened_url(),
        Some(format!("{}/group/app/-/merge_requests/1", forge.gitlab()))
    );
    cx.click("mr.approve");
    wait_until(cx, |cx| {
        label(cx, "mr.approve").as_deref() == Some("Unapprove")
    });
    assert!(wrote(&forge, &format!("{GL_MR}/approve"), None));

    cx.update(|window, cx| actions::dispatch(window, cx, "pipeline.run"));
    wait_until(cx, |cx| {
        label(cx, "run.branch").as_deref() == Some("feature") && ready(cx, "run.start")
    });
    cx.click("run.start");
    let project = "/gitlab/api/v4/projects/group/app";
    wait_until(cx, |cx| cx.find("run.branch").is_none());
    assert!(wrote(&forge, &format!("{project}/pipeline"), None));
    wait_until(cx, |cx| ready_in(cx, pipeline, "cancel"));
    click_action(cx, pipeline, "cancel");
    wait_until(cx, |_| {
        wrote(&forge, &format!("{project}/pipelines/100/cancel"), None)
    });
    wait_until(cx, |cx| find_in(cx, pipeline, "cancel").is_none());

    forge.append(
        Kind::Gitlab,
        "group/app",
        101,
        "failed\n",
        Some(Status::Failed),
    );
    cx.click(pipeline);
    wait_until(cx, |cx| ready_in(cx, job, "retry"));
    click_action(cx, job, "retry");
    wait_until(cx, |_| {
        wrote(&forge, &format!("{project}/jobs/101/retry"), None)
    });

    act(cx, "mr.create");
    wait_until(cx, |cx| {
        value(cx, "mr.title").as_deref() == Some("host feature")
    });
    type_into(cx, "mr.description", "Published from the client");
    cx.click("mr.submit");
    wait_until(cx, |cx| shown_mr(cx) == Some(2));
    assert!(wrote(
        &forge,
        &format!("{project}/merge_requests"),
        Some(json!({
            "source_branch": "feature", "target_branch": "main", "title": "host feature",
            "description": "Published from the client",
        }))
    ));

    open_mr(cx, "project");
    click_in(cx, "mr.tabs", ("option", 0usize));
    host.read(|cx| api::mr_action(kernel::core(cx), &repo, 1, &MrAction::Close))
        .unwrap();
    cx.click("merge.open");
    cx.click("merge.submit");
    wait_until(cx, |cx| {
        label(cx, "mr.failure").is_some_and(|why| why.contains("405"))
    });
}

#[gpui_kit::test]
fn the_checks_tab_says_that_a_run_goes_and_is_quiet_once_it_passed(cx: &mut TestAppContext) {
    let (mut app, forge, mut seed) = open_forge_setup(cx, |_, _, seed| {
        seed.projects[0].pipelines[0].status = Status::Running;
    });
    let cx = &mut app;
    enter_room(cx, "main");
    show(cx, "gitlab");

    open_tab(cx, "tab.checks");
    wait_until(cx, |cx| {
        label(cx, "mr.chip").as_deref() == Some("gitlab !1")
            && tab_state(cx, "tab.checks").is_some_and(|s| s.contains("#100: running"))
    });
    let gitlab = repo_path(cx, "gitlab");
    cx.click("mr.chip");
    wait_until(cx, |cx| cx.find(mr_tab_id(&gitlab, 1)).is_some());

    seed.projects[0].pipelines[0].status = Status::Success;
    forge.reset(seed);
    cx.executor().advance_clock(Duration::from_secs(30));
    cx.update(|_, cx| kernel::invalidate::activated(cx));
    wait_until(cx, |cx| tab_state(cx, "tab.checks").is_none());
}

#[gpui_kit::test]
fn forge_headers_merge_thread_and_run_form_stay_stable_at_narrow_130_text(cx: &mut TestAppContext) {
    use gpui_kit::size;

    let (mut app, forge, mut seed) = open_forge_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
    });
    let cx = &mut app;
    let long_file = "deep/nested/directory/structure/very_long_component_implementation_and_layout_stability_file.rs";
    let repo = cx.sb.root().join("forge/gitlab");
    cx.sb
        .commit_files(&repo, "long file", [(long_file, "line 1\n")]);
    let head = cx.sb.git(&repo, &["rev-parse", "HEAD"]);
    cx.sb
        .git(&repo, &["update-ref", "refs/remotes/origin/feature", &head]);
    seed.projects[0].mrs[0].head_sha = head.clone();
    seed.projects[0].pipelines[0].sha = head.clone();
    seed.projects[0].mrs[0].author =
        "alexandria-bartholomew-montgomery-the-third-long-username".into();
    seed.projects[0].mrs[0].title =
        "Refactor every pipeline and merge request layout with very long descriptive title".into();
    seed.projects[0].pipelines[0].jobs[0].name =
        "build-and-verify-all-platforms-with-integration-and-security-audit-suite".into();
    seed.projects[0].pipelines[0].jobs[0].stage =
        "very-long-stage-name-for-end-to-end-verification".into();
    forge.reset(seed.clone());

    cx.simulate_resize(size(px(920.), px(760.)));
    cx.update(|w, cx| pages::open(pages::MISSION, w, cx));
    settle(cx);
    show(cx, "gitlab");
    enter_room(cx, "main");

    // MrChip draft toggle keeps identical width.
    wait_until(cx, |cx| cx.find("mr.chip").is_some());
    let chip_ready_w = cx.find("mr.chip").unwrap().bounds().size.width;
    seed.projects[0].mrs[0].draft = true;
    forge.reset(seed.clone());
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.update(|_, cx| invalidate::activated(cx));
    wait_until(cx, |cx| {
        cx.find("mr.chip")
            .and_then(|e| e.description().map(str::to_owned))
            .is_some_and(|d| d.starts_with("Draft "))
    });
    let chip_draft_w = cx.find("mr.chip").unwrap().bounds().size.width;
    assert!((chip_draft_w - chip_ready_w).abs() <= px(1.));

    // MR page header/meta stay bounded at narrow 130% and merge submit stays on its row.
    seed.projects[0].mrs[0].draft = false;
    let base_sha = seed.projects[0].mrs[0].base_sha.clone();
    forge.reset(seed);
    api::mr_action(
        &cx.sb.state,
        repo.to_str().unwrap(),
        1,
        &MrAction::LineComment {
            body: "Check truncation".into(),
            path: long_file.into(),
            old_path: long_file.into(),
            old_line: None,
            new_line: Some(1),
            base_sha: base_sha.clone(),
            start_sha: base_sha,
            head_sha: head,
        },
    )
    .unwrap();
    cx.click("mr.chip");
    wait_until(cx, |cx| {
        cx.find("mr.open").is_some() && cx.find("merge.open").is_some()
    });
    let header_b = cx.find("mr.header").unwrap().bounds();
    let refresh_b = cx.find("mr.refresh").unwrap().bounds();
    let meta_b = cx.find("mr.meta").unwrap().bounds();
    let open_b = cx.find("mr.open").unwrap().bounds();
    assert!(refresh_b.right() <= header_b.right() + px(1.));
    assert!(open_b.right() <= meta_b.right() + px(1.));

    cx.click("merge.open");
    let submit_y = cx.find("merge.submit").unwrap().bounds().origin.y;
    cx.click("merge.delete");
    settle(cx);
    assert_eq!(cx.find("merge.submit").unwrap().bounds().origin.y, submit_y);
    cx.press("escape");

    // Changes file row truncates long basename/dir so the comment count pill stays inside the list.
    click_in(cx, "mr.tabs", ("option", 2usize));
    wait_until(cx, |cx| label(cx, "mr.files_head").is_some());
    let long_row = (0usize..10)
        .map(|i| ("file", i))
        .find(|&id| label(cx, id).as_deref() == Some(long_file))
        .expect("long file row");
    let row_b = cx.find(long_row).unwrap().bounds();
    let count_b = find_in(cx, long_row, "count").unwrap().bounds();
    let files_head = cx.find("mr.files_head").unwrap().bounds();
    assert!(row_b.right() <= files_head.right() + px(1.));
    assert!(count_b.right() <= files_head.right() + px(1.));

    // Cancel becomes Discard draft without shifting Reply.
    click_in(cx, "mr.tabs", ("option", 0usize));
    wait_until(cx, |cx| {
        find_in(cx, ("thread", 0usize), "thread.reply").is_some()
    });
    click_in(cx, ("thread", 0usize), "thread.reply");
    wait_until(cx, |cx| {
        find_in(cx, ("thread", 0usize), "thread.cancel").is_some()
    });
    let cancel_before = find_in(cx, ("thread", 0usize), "thread.cancel")
        .unwrap()
        .bounds();
    let send_before = find_in(cx, ("thread", 0usize), "thread.send")
        .unwrap()
        .bounds();
    click_in(cx, ("thread", 0usize), "thread.text");
    cx.input("draft text");
    settle(cx);
    let cancel_after = find_in(cx, ("thread", 0usize), "thread.cancel")
        .unwrap()
        .bounds();
    let send_after = find_in(cx, ("thread", 0usize), "thread.send")
        .unwrap()
        .bounds();
    assert!((cancel_after.right() - cancel_before.right()).abs() <= px(1.));
    assert!((send_after.origin.x - send_before.origin.x).abs() <= px(1.));

    // Job log header keeps trailing controls inside bounds with long job name.
    open_pipeline(cx, 100);
    cx.click("pipelines.run");
    wait_until(cx, |cx| cx.find("run.start").is_some());
    let run_form = cx.find("run.form").unwrap().bounds();
    let run_start = cx.find("run.start").unwrap().bounds();
    let run_cancel = cx.find("run.cancel").unwrap().bounds();
    assert!((run_start.origin.y - run_cancel.origin.y).abs() <= px(2.));
    assert!(run_cancel.right() <= run_form.right() + px(1.));
    cx.click("run.cancel");

    cx.click(("job", 101u64));
    wait_until(cx, |cx| {
        cx.find("job.header").is_some() && cx.find("job.open").is_some()
    });
    let jh = cx.find("job.header").unwrap().bounds();
    let jname = cx.find("job.name").unwrap().bounds();
    let jat = cx.find("job.at").unwrap().bounds();
    let jopen = cx.find("job.open").unwrap().bounds();
    assert!((jname.center().y - jat.center().y).abs() <= px(2.));
    assert!((jopen.center().y - jname.center().y).abs() <= px(2.));
    assert!(jat.right() <= jh.right() + px(1.));
    assert!(jopen.right() <= jh.right() + px(1.));
}

#[gpui_kit::test]
fn mr_list_filter_scales_and_keyboard_focus_keeps_row_height_stable(cx: &mut TestAppContext) {
    use gpui_kit::size;

    let (mut app, _forge, _seed) = open_forge_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
    });
    let cx = &mut app;
    cx.simulate_resize(size(px(1100.), px(760.)));
    show(cx, "gitlab");
    open_tab(cx, "tool.MRs");
    wait_until(cx, |cx| cx.find(("mr", 1u64)).is_some());

    // Filter scales with 130% text size.
    let filter_b = cx.find("mrs.filter").unwrap().bounds();
    assert!(
        filter_b.size.height >= px(34.),
        "mrs.filter must scale at 130%: {filter_b:?}"
    );

    let row_before = cx.find(("mr", 1u64)).unwrap().bounds();
    assert!(
        cx.find("mrs.footer").is_none(),
        "mrs.footer stays unmounted at rest"
    );
    assert!(cx.find("pipeline.explanation").is_none());

    // Tab to focus the MR row via keyboard; explanation overlays at bottom without shifting the row.
    cx.click("mrs.search");
    let mut visited = Vec::new();
    while cx.find("pipeline.explanation").is_none() {
        let focus = cx.update(|w, cx| w.focused(cx));
        assert!(!visited.contains(&focus), "Tab must reach MR row");
        visited.push(focus);
        cx.press("tab");
    }
    let row_after = cx.find(("mr", 1u64)).unwrap().bounds();
    let footer_after = cx.find("mrs.footer").unwrap().bounds();
    let explain = cx.find("pipeline.explanation").unwrap().bounds();
    assert_eq!(row_after.size.height, row_before.size.height);
    assert_eq!(row_after.origin.y, row_before.origin.y);
    assert!(explain.top() >= footer_after.top() - px(1.));
    assert!(explain.bottom() <= footer_after.bottom() + px(1.));
}

#[gpui_kit::test]
fn mr_list_repo_picker_all_repos_disambiguated_tabs_and_settings(cx: &mut TestAppContext) {
    let (mut app, forge, _) = open_forge_setup(cx, |_, _, seed| {
        // Give both repos the same job id so opening both job logs tests JobDocs::id disambiguation.
        seed.projects[1].pipelines[0].jobs[0].id = 101;
    });
    let cx = &mut app;
    show(cx, "gitlab");
    let (gitlab, github) = (repo_path(cx, "gitlab"), repo_path(cx, "github"));

    open_tab(cx, "tool.MRs");
    wait_until(cx, |cx| {
        label(cx, "mrs.repo").as_deref() == Some("gitlab")
            && label(cx, ("mr", 1u64)).as_deref() == Some("Add feature")
            && row_texts(cx, ("mr", 1u64))
                .iter()
                .any(|t| t.starts_with("!1 · "))
    });

    // Switch MrList to github without changing Workspace::current().
    cx.click("mrs.repo");
    pick_menu_item(cx, "github");
    wait_until(cx, |cx| {
        label(cx, "mrs.repo").as_deref() == Some("github")
            && row_texts(cx, ("mr", 1u64))
                .iter()
                .any(|t| t.starts_with("#1 · "))
    });
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(gitlab.clone())
    );

    // Opening MR 1 while pinned to github opens github's PR with disambiguated tab id & title.
    cx.click(("mr", 1u64));
    let gh_tab = mr_tab_id(&github, 1);
    let gl_tab = mr_tab_id(&gitlab, 1);
    wait_until(cx, |cx| {
        label(cx, gh_tab.clone()).as_deref() == Some("github · #1 Add feature")
    });
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(gitlab.clone())
    );

    // Switch MrList to "All repos": both MR 1s render with repo names and distinct element ids,
    // and already-watched github is not redundantly refetched.
    let gh_before_all = requested(&forge, "/ghe/api/graphql");
    cx.click("tool.MRs");
    cx.click("mrs.repo");
    pick_menu_item(cx, "All repos");
    wait_until(cx, |cx| {
        let a = row_texts(cx, ("mr", 1u64));
        let b = row_texts(cx, SharedString::from("mr.1.1"));
        let all = [a, b];
        all.iter()
            .any(|t| t.iter().any(|s| s.starts_with("gitlab · !1 · ")))
            && all
                .iter()
                .any(|t| t.iter().any(|s| s.starts_with("github · #1 · ")))
    });
    assert_eq!(requested(&forge, "/ghe/api/graphql"), gh_before_all);
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(gitlab.clone())
    );

    // Refresh in All repos mode refreshes both repos.
    let before_gl = requested(&forge, "/gitlab/api/graphql");
    let before_gh = requested(&forge, "/ghe/api/graphql");
    cx.click("mrs.refresh");
    wait_until(cx, |_| {
        requested(&forge, "/gitlab/api/graphql") > before_gl
            && requested(&forge, "/ghe/api/graphql") > before_gh
    });

    // Click gitlab's row in All repos mode: both MR 1 tabs coexist without ID collision.
    let gl_row: ElementId = if row_texts(cx, ("mr", 1u64))
        .iter()
        .any(|s| s.starts_with("gitlab · "))
    {
        ("mr", 1u64).into()
    } else {
        SharedString::from("mr.1.1").into()
    };
    cx.click(gl_row);
    wait_until(cx, |cx| {
        label(cx, gl_tab.clone()).as_deref() == Some("gitlab · !1 Add feature")
            && label(cx, gh_tab.clone()).as_deref() == Some("github · #1 Add feature")
    });
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(gitlab.clone())
    );

    // Open job 101 from both gitlab and github: JobDocs::id includes repo & project so both coexist.
    let job_tab = |repo: &str, host: &str, path: &str| {
        SharedString::from(format!("doc.job.{repo}.{host}:{path}.101"))
    };
    let host = forge.url();
    let host = host.strip_prefix("http://").unwrap();
    open_tab(cx, "bottom.Pipelines");
    wait_until(cx, |cx| cx.find(("pipeline", 100u64)).is_some());
    cx.click(("pipeline", 100u64));
    wait_until(cx, |cx| cx.find(("job", 101u64)).is_some());
    cx.click(("job", 101u64));
    let gl_job = job_tab(&gitlab, host, "group/app");
    wait_until(cx, |cx| cx.find(gl_job.clone()).is_some());

    cx.click("bottom.Pipelines");
    cx.click("pipelines.repo");
    pick_menu_item(cx, "github");
    wait_until(cx, |cx| cx.find(("pipeline", 200u64)).is_some());
    cx.click(("pipeline", 200u64));
    wait_until(cx, |cx| cx.find(("job", 101u64)).is_some());
    cx.click(("job", 101u64));
    let gh_job = job_tab(&github, host, "owner/app");
    wait_until(cx, |cx| {
        cx.find(gl_job.clone()).is_some() && cx.find(gh_job.clone()).is_some()
    });
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(gitlab)
    );
}

#[gpui_kit::test]
fn all_repositories_name_the_one_with_the_trouble_and_offer_to_connect(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge_setup(cx, |sb, _, _| {
        for account in api::list_accounts(&sb.state).unwrap() {
            api::remove_account(&sb.state, &account.id).unwrap();
        }
        repo(sb, "alone");
    });
    let cx = &mut app;
    let views = [
        ("panel.mergeRequests", "mrs", "merge requests"),
        ("panel.pipelines", "pipelines", "pipelines"),
    ];
    for (action, view, what) in views {
        act(cx, action);
        let picker = match view {
            "mrs" => "mrs.repo",
            _ => "pipelines.repo",
        };
        wait_until(cx, |cx| cx.find(picker).is_some());
        pick_repo(cx, picker, "All repos");
        wait_until(cx, |cx| cx.find("forge.connect").is_some());
        let says = label(cx, format!("{view}.setup")).unwrap();
        let of = ["gitlab", "github"]
            .map(|repo| format!("Connect GitLab or GitHub to see {what} of {repo}"));
        assert!(of.contains(&says), "{says}");
        cx.click("forge.connect");
        wait_until(cx, |cx| {
            cx.find("settings.accounts").is_some_and(|a| a.visible())
        });
        cx.press("escape");
    }
}

#[gpui_kit::test]
fn connect_without_an_account_opens_accounts_over_the_list_and_keeps_the_repository(
    cx: &mut TestAppContext,
) {
    let (mut app, _forge, _) = open_forge_setup(cx, |sb, _, _| {
        let accounts = api::list_accounts(&sb.state).unwrap();
        let github = accounts.iter().find(|a| a.label == "Fake GitHub").unwrap();
        api::remove_account(&sb.state, &github.id).unwrap();
    });
    let cx = &mut app;
    show(cx, "gitlab");
    let gitlab = repo_path(cx, "gitlab");

    act(cx, "panel.mergeRequests");
    wait_until(cx, |cx| cx.find("mrs.repo").is_some());
    cx.click("mrs.repo");
    pick_menu_item(cx, "github");
    wait_until(cx, |cx| cx.find("forge.connect").is_some());
    assert_eq!(
        label(cx, "mrs.setup").as_deref(),
        Some("Connect GitLab or GitHub to see merge requests")
    );
    assert_eq!(label(cx, "forge.connect").as_deref(), Some("Connect…"));
    assert!(cx.find("mrs.toolbar").is_none());
    cx.click("forge.connect");
    wait_until(cx, |cx| {
        cx.find("settings.accounts").is_some_and(|a| a.visible())
    });
    cx.press("escape");
    assert!(cx.find("settings").is_none_or(|s| !s.visible()));
    assert!(cx.find("mrs.setup").is_some());
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(gitlab)
    );
}

/// Puts both repositories on a pushed branch without a merge request, gitlab current; their paths.
fn on_topic(cx: &mut TestApp) -> (String, String) {
    for dir in ["gitlab", "github"] {
        let repo = cx.sb.forge_dir().join(dir);
        cx.sb.git(&repo, &["switch", "-qc", "topic"]);
        cx.sb
            .commit_files(&repo, &format!("{dir} topic"), [("topic.txt", "topic\n")]);
        cx.sb
            .git(&repo, &["update-ref", "refs/remotes/origin/topic", "HEAD"]);
        cx.sb.git(
            &repo,
            &["branch", "-q", "--set-upstream-to", "origin/topic"],
        );
    }
    show(cx, "gitlab");
    let (gitlab, github) = (repo_path(cx, "gitlab"), repo_path(cx, "github"));
    cx.update(|_, cx| invalidate::rescan(cx));
    wait_until(cx, |cx| {
        [&gitlab, &github].iter().all(|path| {
            cx.update(|_, cx| {
                Repo::get(cx, path)
                    .and_then(Repo::status)
                    .and_then(|s| s.upstream.clone())
                    .as_deref()
                    == Some("origin/topic")
            })
        })
    });
    (gitlab, github)
}

fn pick_checkout(cx: &mut VisualTestContext, name: &str) {
    wait_until(cx, |cx| row_of(cx, "palette.row", name).is_some());
    assert!(cx.find("mr.form").is_none() && cx.find("run.form").is_none());
    let row = row_of(cx, "palette.row", name).unwrap();
    cx.click(row);
}

#[gpui_kit::test]
fn mr_create_targets_focused_view_repo_and_offers_the_others_in_form(cx: &mut TestAppContext) {
    let (mut app, forge, _) = open_forge(cx);
    let cx = &mut app;
    let (gitlab, github) = on_topic(cx);

    // Focus MrList pinned to github while current repo stays gitlab.
    open_tab(cx, "tool.MRs");
    wait_until(cx, |cx| cx.find("mrs.repo").is_some());
    cx.click("mrs.repo");
    pick_menu_item(cx, "github");
    wait_until(cx, |cx| label(cx, "mrs.repo").as_deref() == Some("github"));

    // Global `mr.create` resolves via focused view (`github`), not `Workspace::current()` (`gitlab`).
    assert!(cx.update(|w, cx| actions::run(w, cx, "mr.create")));
    wait_until(cx, |cx| {
        label(cx, ("mr.from", 0usize)).as_deref() == Some("owner/app:topic into owner/app")
            && label(cx, ("mr.repo", 0usize)).as_deref() == Some("github")
    });
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(gitlab.clone())
    );

    // Another repository can go in its place; the title nobody typed is of the first one.
    let checked =
        |cx: &mut VisualTestContext, at: usize| cx.find(("mr.repo", at)).unwrap().checked();
    assert_eq!(label(cx, ("mr.repo", 1usize)).as_deref(), Some("gitlab"));
    assert_eq!(checked(cx, 1), Some(false));
    cx.click(("mr.repo", 1usize));
    cx.click(("mr.repo", 0usize));
    wait_until(cx, |cx| {
        label(cx, ("mr.from", 1usize)).as_deref() == Some("group/app:topic into group/app")
            && value(cx, "mr.title").as_deref() == Some("gitlab topic")
    });
    cx.click(("mr.repo", 1usize));
    cx.click(("mr.repo", 0usize));
    wait_until(cx, |cx| {
        value(cx, "mr.title").as_deref() == Some("github topic")
    });

    wait_until(cx, |cx| ready(cx, "mr.submit"));
    cx.click("mr.submit");
    wait_until(cx, |cx| cx.find(mr_tab_id(&github, 2)).is_some());
    assert!(
        wrote(
            &forge,
            "/ghe/api/v3/repos/owner/app/pulls",
            Some(json!({
                "head": "topic",
                "base": "main",
                "title": "github topic",
                "body": "",
                "draft": false,
            }))
        ),
        "{:?}",
        forge.writes()
    );
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(gitlab)
    );
}

#[gpui_kit::test]
fn one_form_opens_the_requests_of_several_repositories(cx: &mut TestAppContext) {
    let (mut app, forge, mut seed) = open_forge(cx);
    let cx = &mut app;
    on_topic(cx);
    let gitlab = cx.sb.forge_dir().join("gitlab");
    (cx.sb).git(&gitlab, &["update-ref", "refs/remotes/origin/next", "HEAD"]);
    act(cx, "mr.create");
    pick_checkout(cx, "gitlab");
    wait_until(cx, |cx| cx.find("mr.form").is_some());
    cx.click(("mr.repo", 1usize));
    cx.click(("mr.target", 0usize));
    pick_branch(cx, "next");
    assert_eq!(label(cx, ("mr.target", 0usize)).as_deref(), Some("next"));
    cx.click("mr.title");
    cx.press("secondary-a");
    cx.input("Both at once");
    wait_until(cx, |cx| ready(cx, "mr.submit"));
    seed.projects.pop();
    forge.reset(seed);
    cx.click("mr.submit");

    // What was refused stays with its reason and its words.
    wait_until(cx, |cx| cx.find(("mr.error", 0usize)).is_some());
    assert_eq!(label(cx, ("mr.repo", 0usize)), None, "one is left");
    let why = label(cx, ("mr.error", 0usize)).unwrap();
    assert!(why.contains("404"), "{why}");
    assert_eq!(value(cx, "mr.title").as_deref(), Some("Both at once"));
    let body = json!({ "source_branch": "topic", "target_branch": "next", "title": "Both at once", "description": "" });
    let api = "/gitlab/api/v4/projects/group/app/merge_requests";
    assert!(wrote(&forge, api, Some(body)), "{:?}", forge.writes());
}

#[gpui_kit::test]
fn mr_create_asks_checkout_from_all_repos_and_overview(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge(cx);
    let cx = &mut app;
    let (gitlab, _) = on_topic(cx);

    // With nothing in focus it asks which checkout to use.
    act(cx, "mr.create");
    pick_checkout(cx, "github");
    wait_until(cx, |cx| {
        label(cx, ("mr.from", 0usize)).as_deref() == Some("owner/app:topic into owner/app")
            && label(cx, ("mr.repo", 0usize)).as_deref() == Some("github")
    });
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(gitlab.clone())
    );
    cx.click("mr.cancel");
    wait_until(cx, |cx| cx.find("mr.form").is_none());

    // Focus MrList in "All repos" mode: mr.create asks which checkout to use.
    open_tab(cx, "tool.MRs");
    wait_until(cx, |cx| cx.find("mrs.repo").is_some());
    cx.click("mrs.repo");
    pick_menu_item(cx, "All repos");
    wait_until(cx, |cx| {
        label(cx, "mrs.repo").as_deref() == Some("All repos")
    });
    assert!(cx.update(|w, cx| actions::run(w, cx, "mr.create")));
    pick_checkout(cx, "github");
    wait_until(cx, |cx| {
        label(cx, ("mr.from", 0usize)).as_deref() == Some("owner/app:topic into owner/app")
            && label(cx, ("mr.repo", 0usize)).as_deref() == Some("github")
    });
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(gitlab.clone())
    );
    cx.click("mr.cancel");
    wait_until(cx, |cx| cx.find("mr.form").is_none());

    // Switch to Overview: mr.create also asks which checkout to use.
    cx.update(|w, cx| actions::dispatch(w, cx, "panel.overview"));
    settle(cx);
    assert!(cx.update(|w, cx| actions::run(w, cx, "mr.create")));
    pick_checkout(cx, "github");
    wait_until(cx, |cx| {
        label(cx, ("mr.from", 0usize)).as_deref() == Some("owner/app:topic into owner/app")
            && label(cx, ("mr.repo", 0usize)).as_deref() == Some("github")
    });
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(gitlab)
    );
}

#[gpui_kit::test]
fn the_page_of_merge_requests_creates_in_its_repository(cx: &mut TestAppContext) {
    let (mut app, forge, _) = open_forge(cx);
    let cx = &mut app;
    on_topic(cx);
    let form_of = |cx: &mut VisualTestContext, repo: &str| {
        wait_until(cx, |cx| {
            label(cx, ("mr.repo", 0usize)).as_deref() == Some(repo)
        });
        cx.click("mr.cancel");
        wait_until(cx, |cx| cx.find("mr.form").is_none());
    };

    act(cx, "panel.mergeRequests");
    pick_repo(cx, "mrs.repo", "github");
    cx.click("mrs.create");
    form_of(cx, "github");

    // The list has the keyboard: C creates, R reads again.
    act(cx, "panel.mergeRequests");
    cx.press("c");
    form_of(cx, "github");
    act(cx, "panel.mergeRequests");
    let before = requested(&forge, "/ghe/api/graphql");
    cx.press("r");
    wait_until(cx, |_| requested(&forge, "/ghe/api/graphql") > before);

    // In a field they are letters.
    cx.click("mrs.search");
    cx.press("c");
    cx.press("r");
    assert_eq!(value(cx, "mrs.search").as_deref(), Some("cr"));
    assert!(cx.find("mr.form").is_none());

    pick_repo(cx, "mrs.repo", "All repos");
    act(cx, "mr.create");
    pick_checkout(cx, "github");
    form_of(cx, "github");
}

#[gpui_kit::test]
fn a_mission_without_a_repository_lists_the_requests_of_the_workspace(cx: &mut TestAppContext) {
    let mut mission = String::new();
    let (mut app, _forge, _) = open_forge_setup(cx, |sb, _, _| {
        let made = detached_core::sessions::new_mission(&sb.state, None).unwrap();
        mission = made.1.id;
    });
    let cx = &mut app;
    enter_room(cx, &mission);
    assert!(cx.workspace(|w, cx| w.view(cx).session_repos().is_empty()));

    act(cx, "panel.mergeRequests");
    // One request of each repository, both with the number 1.
    wait_until(cx, |cx| {
        cx.find(("mr", 1u64)).is_some() && cx.find("mr.1.1").is_some()
    });
    assert_eq!(label(cx, "mrs.repo").as_deref(), Some("All repos"));
    act(cx, "mr.create");
    wait_until(cx, |cx| row_of(cx, "palette.row", "github").is_some());
    cx.press("escape");

    pick_repo(cx, "mrs.repo", "github");
    let row = ("mr", 1u64);
    wait_until(cx, |cx| {
        cx.find(row).is_some() && row_texts(cx, row).iter().any(|t| t.starts_with("#1 · "))
    });
    cx.click(row);
    wait_until(cx, |cx| cx.find("mr.approve").is_some());
    assert!(cx.find("page.over.back").is_some());
}

#[gpui_kit::test]
fn merge_requests_of_an_empty_workspace_lead_to_its_repositories(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    act(cx, "panel.mergeRequests");
    assert_eq!(label(cx, "mrs.note").as_deref(), Some("No repository"));
    cx.click("mrs.addRepo");
    assert!(cx.update(|w, cx| pages::is_open(pages::REPOSITORIES, w, cx)));
}

#[gpui_kit::test]
fn create_mr_sheet_pins_footer_and_submits_on_mod_enter_at_720x480_with_large_text(
    cx: &mut TestAppContext,
) {
    let (mut app, forge, _) = open_forge(cx);
    let cx = &mut app;
    let repo = cx.sb.forge_dir().join("gitlab");
    cx.sb.git(&repo, &["switch", "-qc", "topic-sheet"]);
    cx.sb
        .commit_files(&repo, "topic sheet work", [("sheet.txt", "ok\n")]);
    cx.sb.git(
        &repo,
        &["update-ref", "refs/remotes/origin/topic-sheet", "HEAD"],
    );
    cx.sb.git(
        &repo,
        &["branch", "-q", "--set-upstream-to", "origin/topic-sheet"],
    );
    show(cx, "gitlab");
    cx.update(|_, cx| invalidate::rescan(cx));
    let path = repo.display().to_string();
    wait_until(cx, |cx| {
        cx.update(|_, cx| Repo::get(cx, &path)?.status()?.upstream.clone())
            .as_deref()
            == Some("origin/topic-sheet")
    });

    compact_large_text(cx);
    assert!(cx.update(|w, cx| actions::run(w, cx, "mr.create")));
    // Two repositories are open, so it asks which one.
    let of = |cx: &mut VisualTestContext| row_of(cx, "palette.row", "gitlab");
    wait_until(cx, |cx| of(cx).is_some());
    let gitlab = of(cx).unwrap();
    cx.click(gitlab);
    wait_until(cx, |cx| cx.find("mr.form").is_some());
    assert_reachable(cx, "mr.cancel");
    assert_reachable(cx, "mr.submit");

    // Mod+Enter submits from any field.
    cx.press("secondary-enter");
    wait_until(cx, |cx| label(cx, "mr.number").as_deref() == Some("!2"));
    assert!(cx.find("mr.form").is_none());
    let api = "/gitlab/api/v4/projects/group/app/merge_requests";
    assert!(wrote(&forge, api, None), "{:?}", forge.writes());
}

#[gpui_kit::test]
fn pipelines_run_form_and_mr_bar_pin_actions_at_720x480_with_large_text(cx: &mut TestAppContext) {
    let (mut app, forge, mut seed) = open_forge(cx);
    let cx = &mut app;
    let long_desc = (1..=60)
        .map(|n| format!("Detailed paragraph line {n} explaining the merge request changes."))
        .collect::<Vec<_>>()
        .join("\n\n");
    seed.projects[0].mrs[0].description = long_desc.clone();
    seed.projects[1].mrs[0].description = long_desc;
    forge.reset(seed);

    // Queue an inline comment on the GitHub PR before shrinking the window.
    open_mr(cx, "github");
    open_file(cx, 1);
    wait_until(cx, |cx| plus_at(cx, "new", 3));
    comment_at(cx, "new", 3, "Check this");
    click_in(cx, "mr.diff", "thread.queue");
    cx.press("secondary-w");

    show(cx, "gitlab");
    wait_until(cx, |cx| cx.find("mr.chip").is_some());
    compact_large_text(cx);

    cx.click("mr.chip");
    wait_until(cx, |cx| cx.find("merge.open").is_some());
    assert_reachable(cx, "merge.open");
    assert_reachable(cx, "mr.approve");
    assert_reachable(cx, "mr.more");
    assert_reachable(cx, "mr.refresh");

    // GitHub PR with a pending inline review keeps merge and review actions reachable.
    cx.press("secondary-w");
    open_mr(cx, "github");
    wait_until(cx, |cx| cx.find("mr.review.submit").is_some());
    assert_reachable(cx, "merge.open");
    assert_reachable(cx, "mr.approve");
    assert_reachable(cx, "mr.review.discard");
    assert_reachable(cx, "mr.review.submit");
    assert_reachable(cx, "mr.more");
    let [head, body, bar] =
        ["mr.header", "mr.body", "mr.bar"].map(|id| cx.find(id).unwrap().bounds());
    assert!(
        body.size.height > px(16.),
        "the body keeps room to scroll: {body:?} between {head:?} and {bar:?}"
    );

    show(cx, "gitlab");
    open_pipeline(cx, 100);
    cx.click("pipelines.run");
    wait_until(cx, |cx| cx.find("run.add").is_some());
    for _ in 0..8 {
        cx.click("run.add");
    }
    settle(cx);
    assert_reachable(cx, "run.start");
    assert_reachable(cx, "run.cancel");
}

#[gpui_kit::test]
fn mrs_and_pipelines_open_their_pages_on_the_leader(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge(cx);
    let cx = &mut app;
    show(cx, "gitlab");
    // Without a mission open, leader opens the page, and an MR of it is a page too.
    cx.leader("m");
    assert!(cx.update(|w, cx| pages::is_open(pages::MERGE_REQUESTS, w, cx)));
    wait_until(cx, |cx| cx.find(("mr", 1u64)).is_some());
    cx.press("enter");
    wait_until(cx, |cx| cx.find("mr.approve").is_some());
    assert!(cx.update(|w, cx| pages::is_open("merge-request", w, cx)));
    open_all(cx);

    // With a mission open, leader floats Pipelines over it and drills into the job log inside.
    cx.leader("g");
    assert!(cx.update(|w, cx| pages::is_open(pages::MISSION, w, cx)));
    assert!(cx.update(|w, cx| pages::is_floating(w, cx)));
    wait_until(cx, |cx| cx.find(("pipeline", 100u64)).is_some());
    cx.click(("pipeline", 100u64));
    wait_until(cx, |cx| cx.find(("job", 101u64)).is_some());
    cx.click(("job", 101u64));
    wait_until(cx, |cx| {
        cx.find("page.over.back").is_some() && find_in(cx, "page.over", "job.header").is_some()
    });
    assert!(cx.update(|w, cx| pages::is_open(pages::MISSION, w, cx)));
}

#[gpui_kit::test]
fn mr_list_merges_toolbar_and_renders_one_line_rows_with_hover_tooltip(cx: &mut TestAppContext) {
    use gpui_kit::base::test_support::texts;
    use gpui_kit::{InputEvent, ScrollDelta, ScrollEvent, point, size};

    let (mut app, _forge, _seed) = open_forge_setup(cx, |_, _, seed| {
        let base = seed.projects[0].mrs[0].clone();
        for n in 2..=18u64 {
            let mut m = base.clone();
            m.number = n;
            m.title = format!("Change {n}");
            seed.projects[0].mrs.push(m);
        }
    });
    let cx = &mut app;
    cx.simulate_resize(size(px(1100.), px(420.)));
    show(cx, "gitlab");
    open_tab(cx, "tool.MRs");
    wait_until(cx, |cx| cx.find(("mr", 18u64)).is_some());

    let repo_b = cx.find("mrs.repo").unwrap().bounds();
    let refresh_b = cx.find("mrs.refresh").unwrap().bounds();
    assert!(
        (repo_b.center().y - refresh_b.center().y).abs() <= px(2.),
        "mrs.repo and mrs.refresh must sit on the head row: repo={repo_b:?} refresh={refresh_b:?}"
    );
    let bar = cx.find("mrs.toolbar").unwrap().bounds();
    let search_b = cx.find("mrs.search").unwrap().bounds();
    let filter_b = cx.find("mrs.filter").unwrap().bounds();
    for (id, b) in [("mrs.search", search_b), ("mrs.filter", filter_b)] {
        assert!(
            b.top() >= bar.top() - px(1.)
                && b.bottom() <= bar.bottom() + px(1.)
                && (b.center().y - search_b.center().y).abs() <= px(2.),
            "{id} must sit on one row in mrs.toolbar: item={b:?} search={search_b:?} bar={bar:?}"
        );
    }
    assert!(bar.top() >= repo_b.bottom() - px(1.));

    let row_b = cx.find(("mr", 18u64)).unwrap().bounds();
    assert!(
        row_b.size.height <= px(60.),
        "MR row must stay compact: {row_b:?}"
    );
    assert_eq!(
        label_in(cx, ("mr", 18u64), "pipeline").as_deref(),
        Some("CI passed")
    );
    cx.update(|w, cx| w.hover(("mr", 18u64), cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(texts(w).iter().any(|t| {
            t.visible() && t.text().contains("feature → main") && t.text().contains("CI passed")
        }));
    });

    cx.click("mrs.search");
    let mut visited = Vec::new();
    while cx.find("mrs.footer").is_none() {
        let focus = cx.update(|w, cx| w.focused(cx));
        assert!(!visited.contains(&focus), "Tab must reach MR row");
        visited.push(focus);
        cx.press("tab");
    }
    let rows_center = cx.find("mrs.rows").unwrap().bounds().center();
    cx.update(|w, cx| {
        w.dispatch_event(
            ScrollEvent {
                position: rows_center,
                delta: ScrollDelta::Pixels(point(px(0.), px(-2000.))),
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
        w.render_frame(cx);
    });
    settle(cx);
    let last = cx.find(("mr", 1u64)).unwrap().bounds();
    let footer = cx.find("mrs.footer").unwrap().bounds();
    assert!(
        last.bottom() <= footer.top() + px(1.),
        "last MR row must scroll clear of mrs.footer: last={last:?} footer={footer:?}"
    );
}

#[gpui_kit::test]
fn mr_list_page_fits_wide_and_narrow_clears_search_and_retries_errors(cx: &mut TestAppContext) {
    use detached_forge_fake::{Mr, MrState, Seed};
    use gpui_kit::{Role, size};

    let (mut app, forge, seed) = open_forge_setup(cx, |_, _, seed| {
        let base = seed.projects[0].mrs[0].clone();
        seed.projects[0].mrs.push(Mr {
            number: 2,
            title: "Work in progress".into(),
            draft: true,
            state: MrState::Open,
            ..base.clone()
        });
        seed.projects[0].mrs.push(Mr {
            number: 3,
            title: "Old change".into(),
            draft: false,
            state: MrState::Merged,
            ..base
        });
    });
    let cx = &mut app;
    show(cx, "gitlab");
    cx.simulate_resize(size(px(1200.), px(800.)));
    cx.update(|w, cx| pages::open(pages::MERGE_REQUESTS, w, cx));
    settle(cx);
    wait_until(cx, |cx| label(cx, ("mr", 1u64)).is_some());

    assert_eq!(cx.find("mrs.app").unwrap().role(), Some(Role::Main));
    assert_eq!(label(cx, "mrs.app").as_deref(), Some("Merge requests"));
    assert!(cx.find("mrs.toolbar").unwrap().bounds().size.width <= px(741.));
    for id in ["mrs.repo", "mrs.refresh", "mrs.search", "mrs.filter"] {
        assert_reachable(cx, id);
    }
    assert_reachable(cx, ("mr", 1u64));
    assert_eq!(label(cx, ("mr", 2u64)).as_deref(), Some("Work in progress"));
    assert!(row_texts(cx, ("mr", 2u64)).iter().any(|t| t == "Draft"));
    assert!(cx.find(("mr", 3u64)).is_none());

    choose(cx, "mrs.filter", "All states");
    wait_until(cx, |cx| {
        label(cx, ("mr", 3u64)).as_deref() == Some("Old change")
    });
    assert!(row_texts(cx, ("mr", 3u64)).iter().any(|t| t == "Merged"));
    choose(cx, "mrs.filter", "Open");
    wait_until(cx, |cx| cx.find(("mr", 3u64)).is_none());

    type_into(cx, "mrs.search", "nomatchzzz");
    assert_eq!(
        label(cx, "mrs.note").as_deref(),
        Some("No merge requests match")
    );
    assert_eq!(label(cx, "mrs.clear").as_deref(), Some("Clear search"));
    cx.click("mrs.clear");
    wait_until(cx, |cx| label(cx, ("mr", 1u64)).is_some());

    // Narrow panel width (348 px page).
    cx.simulate_resize(size(px(364.), px(600.)));
    settle(cx);
    for id in ["mrs.repo", "mrs.refresh", "mrs.search", "mrs.filter"] {
        assert_reachable(cx, id);
    }
    assert_reachable(cx, ("mr", 1u64));

    // Failed state shows the error with "Try again", and clicking it recovers.
    cx.simulate_resize(size(px(1200.), px(800.)));
    settle(cx);
    forge.reset(Seed {
        user: "tester".into(),
        projects: vec![],
    });
    cx.click("mrs.repo");
    pick_menu_item(cx, "github");
    wait_until(cx, |cx| cx.find("mrs.retry").is_some());
    assert_eq!(label(cx, "mrs.retry").as_deref(), Some("Try again"));
    assert!(label(cx, "mrs.note").is_some_and(|e| !e.is_empty()));

    forge.reset(seed);
    cx.click("mrs.retry");
    wait_until(cx, |cx| {
        label(cx, ("mr", 1u64)).as_deref() == Some("Add feature")
    });
    cx.click(("mr", 1u64));
    wait_until(cx, |cx| {
        label(cx, "mr.title").as_deref() == Some("Add feature")
    });
}

use std::time::Duration;

use crate::common::*;
use detached_app::actions;
use detached_app::files::{self, DiffDoc, Side};
use detached_core::api;
use detached_core::types::{AccountInput, MrAction, Provider};
use detached_forge_fake::{Forge, Kind, Pipeline, Request, Status};
use gpui_kit::test::{ElementSnapshot, TestWindowExt};
use gpui_kit::{
    ElementId, ScrollDelta, SharedString, TestAppContext, VisualContext, VisualTestContext,
    WindowVisibility, point, px,
};
use kernel::doc::Doc;
use kernel::invalidate;
use kernel::repo::Repo;
use serde_json::{Value, json};

/// Makes the forge repo `name` (`gitlab`, `github`) current.
fn show(cx: &mut VisualTestContext, name: &str) {
    cx.workspace(|w, cx| {
        let repo = w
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
    cx.workspace(|w, _| {
        w.repos()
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
    let item = (0usize..20)
        .map(|n| ("menu.item", n))
        .find(|&id| label(cx, id).as_deref() == Some(name))
        .unwrap_or_else(|| panic!("menu item {name:?}"));
    cx.click(item);
}

fn shown_mr(cx: &mut VisualTestContext) -> Option<u64> {
    match cx.workspace(|w, _| w.shown().cloned()) {
        Some(Doc::Mr { number, .. }) => Some(number),
        _ => None,
    }
}

fn said(cx: &mut VisualTestContext) -> Option<String> {
    cx.activity(|s, _| s.message.clone().map(|m| m.text))
}

/// `id` below `scope` in a fresh frame.
fn find_in(
    cx: &mut VisualTestContext,
    scope: impl Into<ElementId>,
    id: impl Into<ElementId>,
) -> Option<ElementSnapshot> {
    let (scope, id) = (scope.into(), id.into());
    cx.update(|w, cx| {
        w.render_frame(cx);
        let mut all = w.find_all(id).into_iter();
        all.find(|e| e.path().contains(&scope))
    })
}

fn click_in(cx: &mut VisualTestContext, scope: impl Into<ElementId>, id: impl Into<ElementId>) {
    let (scope, id) = (scope.into(), id.into());
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.within(scope).click(id, cx)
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
    cx.find(id)?.value().map(String::from)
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

fn pane_item(cx: &mut VisualTestContext, name: &str) {
    if cx.find("pane.new").is_none() {
        cx.click("sessions.row.main");
    }
    cx.click("pane.new");
    pick_pane_item(cx, name);
}

fn pick_pane_item(cx: &mut VisualTestContext, name: &str) {
    let item = (0usize..20)
        .map(|n| ("menu.item", n))
        .find(|&id| label(cx, id).as_deref() == Some(name))
        .expect("tool in New tab");
    cx.click(item);
}

/// Opens Pipelines in the current pane and expands pipeline `id`.
fn open_pipeline(cx: &mut VisualTestContext, id: u64) {
    pane_item(cx, "Pipelines");
    assert!(on_screen(cx, "bottom.Pipelines"));
    let row = ("pipeline", id);
    wait_until(cx, |cx| label(cx, row).is_some());
    let l = label(cx, row).unwrap();
    assert!(l.starts_with(&format!("✓#{id} feature ")), "{l}");
    click_in(cx, row, "toggle");
    wait_until(cx, |cx| {
        label_in(cx, ("jobs", id), ("job", id + 1)).is_some()
    });
    assert!(label(cx, ("job", id + 1)).unwrap().contains("build"));
}

#[gpui_kit::test]
fn gitlab_pipelines_jobs_retry_and_run_with_variables(cx: &mut TestAppContext) {
    let (mut app, forge, _) = open_forge(cx);
    let cx = &mut app;
    let api = "/gitlab/api/v4/projects/group/app";
    show(cx, "gitlab");
    open_pipeline(cx, 100);
    let (row, job) = (("pipeline", 100u64), ("job", 101u64));
    assert!(
        find_in(cx, ("jobs", 100u64), ("stage", 0usize)).is_none(),
        "single-job stage with same name as job omits redundant stage row"
    );
    assert!(label_in(cx, ("jobs", 100u64), job).is_some_and(|l| l.contains("build")));
    for b in ["retry-failed", "retry", "cancel"] {
        assert!(
            find_in(cx, row, b).is_none(),
            "a successful pipeline has no {b}"
        );
    }

    click_in(cx, job, "open");
    let shown = cx.workspace(|w, _| w.shown().cloned());
    assert!(matches!(shown, Some(Doc::Job { id: 101, .. })), "{shown:?}");

    click_in(cx, job, "retry");
    wait_until(cx, |_| {
        wrote(&forge, &format!("{api}/jobs/101/retry"), None)
    });
    wait_until(cx, |cx| ready_in(cx, job, "cancel"));

    cx.click("pipelines.run");
    wait_until(cx, |cx| {
        value(cx, "run.branch").as_deref() == Some("feature")
    });
    cx.click("run.add");
    type_into(cx, ("run.key", 0usize), "DEPLOY");
    type_into(cx, ("run.value", 0usize), "yes");
    cx.click("run.start");
    let body = json!({ "ref": "feature", "variables": [{ "key": "DEPLOY", "value": "yes" }] });
    wait_until(cx, |_| {
        wrote(&forge, &format!("{api}/pipeline"), Some(body.clone()))
    });
    wait_until(cx, |cx| cx.find("run.branch").is_none());

    let fresh = ("pipeline", 1001u64);
    wait_until(cx, |cx| {
        label(cx, fresh).is_some_and(|l| l.contains(" api · "))
    });
    assert!(
        top(cx, fresh) < top(cx, row),
        "the new pipeline is listed first"
    );
    click_in(cx, fresh, "cancel");
    wait_until(cx, |_| {
        wrote(&forge, &format!("{api}/pipelines/1001/cancel"), None)
    });
    wait_until(cx, |cx| ready_in(cx, fresh, "retry"));
    click_in(cx, fresh, "retry");
    wait_until(cx, |_| {
        wrote(&forge, &format!("{api}/pipelines/1001/retry"), None)
    });
}

#[gpui_kit::test]
fn github_runs_jobs_rerun_and_dispatch(cx: &mut TestAppContext) {
    let (mut app, forge, _) = open_forge(cx);
    let cx = &mut app;
    let api = "/ghe/api/v3/repos/owner/app/actions";
    show(cx, "github");
    open_pipeline(cx, 200);
    let (row, job) = (("pipeline", 200u64), ("job", 201u64));
    let stage = label_in(cx, ("jobs", 200u64), ("stage", 0usize));
    assert_eq!(stage.as_deref(), Some("✓CI"));
    assert!(find_in(cx, row, "retry").is_some());
    assert!(find_in(cx, row, "retry-failed").is_none());
    assert!(find_in(cx, job, "cancel").is_none());

    click_in(cx, job, "retry");
    wait_until(cx, |_| {
        wrote(&forge, &format!("{api}/jobs/201/rerun"), None)
    });
    wait_until(cx, |cx| label(cx, job).is_some_and(|l| l.starts_with("○")));

    cx.click("pipelines.run");
    wait_until(cx, |cx| value(cx, "run.workflow").as_deref() == Some("CI"));
    assert_eq!(value(cx, "run.branch").as_deref(), Some("feature"));
    cx.click("run.add");
    type_into(cx, ("run.key", 0usize), "level");
    type_into(cx, ("run.value", 0usize), "2");
    cx.click("run.start");
    let body = json!({ "ref": "feature", "inputs": { "level": "2" } });
    let dispatch = format!("{api}/workflows/1/dispatches");
    wait_until(cx, |_| wrote(&forge, &dispatch, Some(body.clone())));
    wait_until(cx, |cx| cx.find("run.branch").is_none());

    let fresh = ("pipeline", 1001u64);
    wait_until(cx, |cx| {
        label(cx, fresh).is_some_and(|l| l.contains(" workflow_dispatch · "))
    });
    click_in(cx, fresh, "cancel");
    wait_until(cx, |_| {
        wrote(&forge, &format!("{api}/runs/1001/cancel"), None)
    });
    wait_until(cx, |cx| ready_in(cx, fresh, "retry"));
    click_in(cx, fresh, "retry");
    wait_until(cx, |_| {
        wrote(&forge, &format!("{api}/runs/1001/rerun"), None)
    });
}

#[gpui_kit::test]
fn without_an_account_pipelines_say_so_open_settings_and_hide_the_badge(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge_setup(cx, |sb, _, _| {
        for account in api::list_accounts(&sb.state).unwrap() {
            api::remove_account(&sb.state, &account.id).unwrap();
        }
    });
    let cx = &mut app;

    show(cx, "gitlab");
    cx.update(|w, cx| detached_app::dock::open("log", w, cx));
    settle(cx);
    open_tab(cx, "bottom.Pipelines");
    let says = |e: &str| e.starts_with("No account for ") && e.ends_with("; add one in Settings.");
    wait_until(cx, |cx| {
        label(cx, "pipelines.setup").is_some_and(|e| says(&e))
    });
    assert!(cx.find("pipeline.badge").is_none());
    cx.click("pipelines.settings");
    wait_until(cx, |cx| cx.find("settings").is_some_and(|s| s.visible()));
    let page = cx.find("settings.project").unwrap();
    assert!(page.visible(), "the repo's page");
}

#[gpui_kit::test]
fn a_repo_off_any_forge_says_so_as_mrs_do_and_its_actions_only_hint(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, layout);
    let cx = &mut app;
    open_tab(cx, "bottom.Pipelines");
    let mut note = None;
    wait_until(cx, |cx| {
        note = label(cx, "pipelines.setup").filter(|n| !n.is_empty());
        note.is_some()
    });
    let off = note.as_deref().unwrap();
    assert!(cx.find("pipelines.error").is_none());
    assert_eq!(cx.find("pipelines.run").unwrap().disabled(), Some(true));
    cx.click("pipelines.run");
    assert!(cx.find("run.branch").is_none());
    assert_eq!(label(cx, "pipelines.note").as_deref(), Some(""));

    assert!(cx.update(|w, cx| actions::run(w, cx, "mr.create")));
    wait_until(cx, |cx| said(cx).as_deref() == Some(off));
    assert!(!cx.activity(|s, _| s.message.as_ref().unwrap().error));
    open_tab(cx, "tool.MRs");
    wait_until(cx, |cx| label(cx, "mrs.setup").as_deref() == Some(off));
}

#[gpui_kit::test]
fn pipeline_run_opens_the_panel_with_the_form(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge(cx);
    let cx = &mut app;
    show(cx, "gitlab");
    assert!(cx.update(|w, cx| actions::run(w, cx, "pipeline.run")));
    settle(cx);
    assert!(on_screen(cx, "bottom.Pipelines"));
    wait_until(cx, |cx| {
        value(cx, "run.branch").as_deref() == Some("feature")
    });
    cx.click("run.cancel");
    assert!(cx.find("run.branch").is_none());
}

#[gpui_kit::test]
fn a_running_pipeline_polls_every_5_s_while_shown(cx: &mut TestAppContext) {
    let (mut app, forge, mut seed) = open_forge_setup(cx, |_, _, seed| {
        seed.projects[0].pipelines[0].status = Status::Running;
    });
    let cx = &mut app;
    show(cx, "gitlab");
    open_tab(cx, "bottom.Pipelines");
    let shows = |cx: &mut VisualTestContext, glyph: &str| {
        let is = |l: Option<String>| l.is_some_and(|l| l.starts_with(glyph));
        is(label(cx, ("pipeline", 100u64)))
    };
    wait_until(cx, |cx| shows(cx, "●"));
    let count = || requested(&forge, "/gitlab/api/v4/projects/group/app/pipelines");
    assert_eq!(count(), 1);
    assert_eq!(label(cx, "pipeline.badge").as_deref(), Some("●running"));
    // The clock follows real time while the request runs; the next tick, at 10 s, would be a second request.
    let tick = |cx: &mut VisualTestContext| {
        let (n, start) = (count(), cx.executor().now());
        cx.executor().advance_clock(Duration::from_secs(5));
        wait_until(cx, |_| count() > n);
        assert!(cx.executor().now() - start < Duration::from_secs(10));
        assert_eq!(count(), n + 1);
    };
    // A tick that asks nothing: a Refresh after it is the only request, as the tick's would go first.
    let quiet = |cx: &mut VisualTestContext| {
        let n = count();
        cx.executor().advance_clock(Duration::from_secs(5));
        settle(cx);
        cx.click("pipelines.refresh");
        wait_until(cx, |_| count() > n);
        assert_eq!(count(), n + 1);
    };
    let window =
        |cx: &mut VisualTestContext, v| cx.simulate_window_visibility_change(cx.window_handle(), v);
    tick(cx);
    window(cx, WindowVisibility::Hidden);
    quiet(cx);
    window(cx, WindowVisibility::Visible);
    tick(cx);

    seed.projects[0].pipelines[0].status = Status::Failed;
    forge.reset(seed);
    cx.executor().advance_clock(Duration::from_secs(5));
    wait_until(cx, |cx| {
        shows(cx, "✕") && label(cx, "pipeline.badge").as_deref() == Some("✕failed")
    });
    assert_eq!(count(), 1);
    quiet(cx);
}

#[gpui_kit::test]
fn gitlab_job_log_colours_follows_and_stops(cx: &mut TestAppContext) {
    let (mut app, forge, _) = open_forge(cx);
    let cx = &mut app;
    show(cx, "gitlab");
    open_pipeline(cx, 100);
    let job = ("job", 101u64);
    click_in(cx, job, "open");
    let seeded = "built <img src=x onerror=alert(1)>";
    wait_until(cx, |cx| label(cx, line(0)).as_deref() == Some(seeded));
    assert_eq!(label(cx, "job.at").as_deref(), Some("group/app #101"));
    let built = find_in(cx, line(0), 0usize).unwrap();
    assert_eq!(
        (built.label(), built.description()),
        (Some("built"), Some("ansi-2"))
    );
    assert!(cx.find("job.following").is_none());

    click_in(cx, job, "retry");
    wait_until(cx, |cx| ready_in(cx, job, "cancel"));
    let trace = "/gitlab/api/v4/projects/group/app/jobs/101/trace";
    let n = requested(&forge, trace);
    click_in(cx, job, "open");
    let empty = label(cx, "job.empty");
    assert_eq!(empty.as_deref(), Some("Waiting for output…"));
    wait_until(cx, |_| requested(&forge, trace) > n);
    settle(cx);

    let (gitlab, app) = (Kind::Gitlab, "group/app");
    forge.append(
        gitlab,
        app,
        101,
        "\x1b[33mstep one\x1b[0m\n",
        Some(Status::Running),
    );
    cx.executor().advance_clock(Duration::from_secs(3));
    wait_until(cx, |cx| label(cx, line(0)).as_deref() == Some("step one"));
    assert_eq!(
        label(cx, "job.following").as_deref(),
        Some("Following live output…")
    );
    forge.append(gitlab, app, 101, "step two\n", Some(Status::Success));
    cx.executor().advance_clock(Duration::from_secs(3));
    wait_until(cx, |cx| label(cx, line(1)).as_deref() == Some("step two"));
    wait_until(cx, |cx| cx.find("job.following").is_none());
}

#[gpui_kit::test]
fn github_job_log_via_the_blob_redirect_and_steps_while_running(cx: &mut TestAppContext) {
    let (mut app, forge, _) = open_forge(cx);
    let cx = &mut app;
    show(cx, "github");
    open_pipeline(cx, 200);
    let job = ("job", 201u64);
    click_in(cx, job, "open");
    let seeded = "built <img src=x onerror=alert(1)>";
    wait_until(cx, |cx| label(cx, line(0)).as_deref() == Some(seeded));
    let logs = "/ghe/api/v3/repos/owner/app/actions/jobs/201/logs";
    assert_eq!(requested(&forge, logs), 1);

    click_in(cx, job, "retry");
    wait_until(cx, |cx| label(cx, job).is_some_and(|l| l.starts_with("○")));
    let refresh = "/ghe/api/v3/repos/owner/app/actions/runs/200/jobs";
    let n = requested(&forge, refresh);
    click_in(cx, job, "open");
    let note = "GitHub serves the log once the job has finished.";
    assert_eq!(label(cx, "job.steps").as_deref(), Some(note));
    let step = label_in(cx, "job.steps", ("step", 0usize));
    assert_eq!(step.as_deref(), Some("○Run"));
    cx.click("job.open");
    let url = format!("{}/ghe/owner/app/actions/runs/200/job/201", forge.url());
    assert_eq!(cx.opened_url(), Some(url));
    // The poll waits from the status read after each chunk.
    wait_until(cx, |_| requested(&forge, refresh) > n);
    settle(cx);

    let done = Some(Status::Success);
    forge.append(Kind::Ghe, "owner/app", 201, "rerun done\n", done);
    cx.executor().advance_clock(Duration::from_secs(5));
    wait_until(cx, |cx| label(cx, line(0)).as_deref() == Some("rerun done"));
    assert!(cx.find("job.steps").is_none());
}

#[gpui_kit::test]
fn clicking_a_section_head_folds_it(cx: &mut TestAppContext) {
    let (mut app, forge, mut seed) = open_forge(cx);
    let cx = &mut app;
    let s = |k: &str| format!("\x1b[0Ksection_{k}:1700000000:build\r\x1b[0K");
    let log = format!("{}Building\ninside\n{}\nafter\n", s("start"), s("end"));
    seed.projects[0].pipelines[0].jobs[0].log = log;
    forge.reset(seed);
    show(cx, "gitlab");
    open_pipeline(cx, 100);
    click_in(cx, ("job", 101u64), "open");
    wait_until(cx, |cx| label(cx, line(0)).as_deref() == Some("Building"));
    let shown = |cx: &mut VisualTestContext| [0, 1, 2].map(|i| label(cx, line(i)));
    let all = [
        Some("Building".into()),
        Some("inside".into()),
        Some("after".into()),
    ];
    assert_eq!(shown(cx), all);
    assert_eq!(cx.find(line(0)).unwrap().expanded(), Some(true));

    cx.click(line(0));
    assert_eq!(cx.find(line(0)).unwrap().expanded(), Some(false));
    assert_eq!(shown(cx), [all[0].clone(), None, all[2].clone()]);
    cx.click(line(0));
    assert_eq!(shown(cx), all);
}

#[gpui_kit::test]
fn a_followed_log_keeps_to_the_bottom_until_scrolled_up(cx: &mut TestAppContext) {
    let (mut app, forge, mut seed) = open_forge(cx);
    let cx = &mut app;
    let job = &mut seed.projects[0].pipelines[0].jobs[0];
    job.log = (1..=100).map(|i| format!("line {i}\n")).collect();
    job.status = Status::Running;
    forge.reset(seed);
    show(cx, "gitlab");
    open_pipeline(cx, 100);
    click_in(cx, ("job", 101u64), "open");
    wait_until(cx, |cx| cx.find(line(99)).is_some());
    assert!(cx.find(line(0)).is_none(), "the top has scrolled away");

    let (gitlab, app) = (Kind::Gitlab, "group/app");
    forge.append(gitlab, app, 101, "line 101\n", None);
    cx.executor().advance_clock(Duration::from_secs(3));
    wait_until(cx, |cx| cx.find(line(100)).is_some());

    let up = ScrollDelta::Pixels(point(px(0.), px(200.)));
    cx.update(|w, cx| w.scroll(line(90), up, cx));
    settle(cx);
    assert!(cx.find(line(100)).is_none());
    forge.append(gitlab, app, 101, "line 102\n", Some(Status::Success));
    cx.executor().advance_clock(Duration::from_secs(3));
    wait_until(cx, |cx| cx.find("job.following").is_none());
    assert!(
        cx.find(line(101)).is_none(),
        "it stays where it was scrolled"
    );
}

#[gpui_kit::test]
fn the_gitlab_list_row_opens_the_mr(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge(cx);
    let cx = &mut app;
    show(cx, "gitlab");
    pane_item(cx, "Merge requests");
    let row = ("mr", 1u64);
    wait_until(cx, |cx| label(cx, row).is_some());
    let l = label(cx, row).unwrap();
    assert!(
        l.starts_with("!1 Add feature feature → main tester "),
        "{l}"
    );
    assert_eq!(cx.find(row).unwrap().selected(), Some(false));
    cx.click(row);
    assert_eq!(shown_mr(cx), Some(1));
    assert_eq!(cx.find(row).unwrap().selected(), Some(true));

    let (core, repo) =
        cx.workspace(|w, cx| (kernel::core(cx).clone(), w.current().unwrap().to_string()));
    let head_sha = api::get_mr(&core, &repo, 1).unwrap().head_sha;
    api::mr_action(&core, &repo, 1, &MrAction::Approve { head_sha }).unwrap();
    cx.click("mrs.refresh");
    wait_until(cx, |cx| {
        label(cx, row).is_some_and(|l| l.contains(" tester ✓1 "))
    });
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

    pane_item(cx, "Merge requests");
    pane_item(cx, "Create merge request…");
    wait_until(cx, |cx| cx.find("mr.form").is_some());
    cx.press("escape");
    assert!(cx.find("mr.form").is_none(), "Escape closes the form");
    pane_item(cx, "Create merge request…");
    wait_until(cx, |cx| cx.find("mr.form").is_some());
    assert!(
        cx.find("overlay.panel").is_some(),
        "Create MR opens in an overlay sheet"
    );
    let from = label(cx, "mr.from");
    assert_eq!(from.as_deref(), Some("group/app:topic into group/app"));
    assert_eq!(value(cx, "mr.title").as_deref(), Some("topic work"));
    assert_eq!(value(cx, "mr.target").as_deref(), Some("main"));
    assert_eq!(cx.find("mr.title").unwrap().focused(), Some(true));
    let draft = |cx: &mut VisualTestContext| cx.find("mr.draft").unwrap().checked();
    assert_eq!(draft(cx), Some(false));
    cx.click("mr.draft");
    assert_eq!(draft(cx), Some(true));
    cx.click("mr.draft");
    type_into(cx, "mr.description", "Why");
    cx.click("mr.submit");
    wait_until(cx, |cx| shown_mr(cx) == Some(2));
    let body = json!({ "source_branch": "topic", "target_branch": "main", "title": "topic work", "description": "Why" });
    let api = "/gitlab/api/v4/projects/group/app/merge_requests";
    assert!(wrote(&forge, api, Some(body)), "{:?}", forge.writes());
    assert!(cx.find("mr.form").is_none());
    wait_until(cx, |cx| {
        label(cx, mr_tab_id(&path, 2)).as_deref() == Some("gitlab · !2 topic work")
    });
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
    cx.click("mrs.settings");
    let account = ElementId::from(("settings.forgeAccount", 0usize));
    let option = ElementId::Name("option:Fake GitLab".into());
    wait_until(cx, |cx| cx.find(account.clone()).is_some());
    wait_until(cx, |cx| {
        cx.find(account.clone()).is_some() && {
            cx.click(account.clone());
            cx.find(option.clone()).is_some()
        }
    });
    cx.click(option);
    let repo = cx.workspace(|w, _| w.current().unwrap().to_string());
    wait_until(cx, |_| {
        api::get_settings(&core).forge_accounts.contains_key(&repo)
    });
    cx.press("escape");
    assert!(cx.find("settings").is_none_or(|s| !s.visible()));
    cx.click("mrs.refresh");
    wait_until(cx, |cx| label(cx, ("mr", 1u64)).is_some());
    assert!(cx.find("mrs.setup").is_none());
}

#[gpui_kit::test]
fn the_mr_list_is_one_request_and_a_repo_returned_to_shows_its_cache(cx: &mut TestAppContext) {
    let (mut app, forge, _) = open_forge(cx);
    let cx = &mut app;
    show(cx, "gitlab");
    let before = forge.requests().len();
    open_tab(cx, "tool.MRs");
    let row = ("mr", 1u64);
    wait_until(cx, |cx| label(cx, row).is_some());
    let lists = forge.requests().split_off(before).into_iter();
    let lists: Vec<_> = lists.filter(|r| r.path == "/gitlab/api/graphql").collect();
    let graphql = Request {
        method: "POST".into(),
        path: "/gitlab/api/graphql".into(),
    };
    assert_eq!(lists, std::slice::from_ref(&graphql));

    show(cx, "github");
    wait_until(cx, |cx| {
        label(cx, row).is_some_and(|l| l.starts_with("#1 "))
    });
    forge.delay(3000);
    let back = forge.requests().len();
    show(cx, "gitlab");
    let l = label(cx, row).unwrap();
    assert!(
        l.starts_with("!1 Add feature "),
        "the cached list shows at once: {l}"
    );
    wait_until(cx, |_| forge.requests()[back..].contains(&graphql));
}

#[gpui_kit::test]
fn mr_create_without_an_upstream_says_so(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| drop(repo(sb, "solo")));
    let cx = &mut app;
    assert!(cx.update(|w, cx| actions::run(w, cx, "mr.create")));
    let text = "Create Merge Request needs a branch with an upstream";
    assert_eq!(said(cx).as_deref(), Some(text));
    assert!(cx.find("mr.new").is_none() && cx.find("mr.chip").is_none());
}

#[gpui_kit::test]
fn panel_merge_requests_opens_screen_and_shift_enter_opens_tab(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| drop(repo(sb, "solo")));
    let cx = &mut app;
    assert!(cx.update(|w, cx| actions::run(w, cx, "panel.mergeRequests")));
    settle(cx);
    assert!(cx.find("mrs.screen").is_some_and(|e| e.visible()));
    cx.press("shift-enter");
    settle(cx);
    assert!(cx.find("mrs.screen").is_none());
    assert!(on_screen(cx, "tool.MRs"));
    assert!(cx.find("mrs.refresh").is_some());
    cx.update(|w, cx| detached_app::dock::open("mrs", w, cx));
    settle(cx);
    assert!(on_screen(cx, "tool.MRs"));
}

#[gpui_kit::test]
fn the_list_filters_searches_and_polls_every_60_s(cx: &mut TestAppContext) {
    let (mut app, forge, _) = open_forge(cx);
    let cx = &mut app;
    show(cx, "gitlab");
    open_tab(cx, "tool.MRs");
    let row = ("mr", 1u64);
    wait_until(cx, |cx| label(cx, row).is_some());
    let pick = |cx: &mut VisualTestContext, keys: &[&str]| {
        cx.click("mrs.filter");
        keys.iter().for_each(|k| cx.press(k));
        value(cx, "mrs.filter")
    };
    let review = pick(cx, &["down", "down", "enter"]);
    assert_eq!(review.as_deref(), Some("Review requested"));
    let none = |cx: &mut VisualTestContext| label(cx, "mrs.note");
    wait_until(cx, |cx| none(cx).as_deref() == Some("No merge requests"));
    assert_eq!(pick(cx, &["up", "up", "enter"]).as_deref(), Some("Open"));
    assert!(label(cx, row).is_some(), "the Open list is cached");

    type_into(cx, "mrs.search", "feat");
    assert!(label(cx, row).is_some());
    cx.input("zz");
    assert!(label(cx, row).is_none());
    assert_eq!(none(cx).as_deref(), Some("No merge requests match"));

    let count = || requested(&forge, "/gitlab/api/graphql");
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
    let repo = cx.workspace(|w, _| w.current().unwrap().to_string());
    cx.workspace(|w, cx| w.show(Doc::Mr { repo, number: 1 }, cx));
    wait_until_or(
        cx,
        |cx| label(cx, "mr.title").is_some(),
        |cx| {
            format!(
                "name={name:?}, title={:?}, state={:?}, shown={:?}",
                label(cx, "mr.title"),
                label(cx, "mr.state"),
                cx.workspace(|w, _| w.shown().cloned()),
            )
        },
    );
}

const GL_MR: &str = "/gitlab/api/v4/projects/group/app/merge_requests/1";
const GH_PR: &str = "/ghe/api/v3/repos/owner/app/pulls/1";

#[gpui_kit::test]
fn gitlab_overview_comment_approve_squash_merge(cx: &mut TestAppContext) {
    let (mut app, forge, seed) = open_forge(cx);
    let cx = &mut app;
    let head = seed.projects[0].mrs[0].head_sha.clone();
    let note = (("thread", 0usize), ("note", 0usize));
    let mr_state = |cx: &mut VisualTestContext| {
        let approve = cx
            .find("mr.approve")
            .map(|e| (e.label().map(str::to_owned), e.disabled()));
        let submit = cx.find("merge.submit").map(|e| e.disabled());
        let writes: Vec<_> = forge
            .writes()
            .into_iter()
            .map(|w| (w.method, w.path, w.body))
            .collect();
        format!(
            "state={:?}, approve={approve:?}, submit={submit:?}, note={:?}, writes={writes:?}",
            label(cx, "mr.state"),
            label_in(cx, note.0, note.1),
        )
    };
    open_mr(cx, "gitlab");
    assert_eq!(label(cx, "mr.number").as_deref(), Some("!1"));
    assert_eq!(label(cx, "mr.title").as_deref(), Some("Add feature"));
    let gitlab = repo_path(cx, "gitlab");
    assert_eq!(
        label(cx, mr_tab_id(&gitlab, 1)).as_deref(),
        Some("gitlab · !1 Add feature")
    );
    assert_eq!(label(cx, "mr.state").as_deref(), Some("open"));
    let description = label(cx, "mr.description").unwrap();
    assert!(description.contains("Adds the feature."), "{description}");
    assert_eq!(label(cx, "merge.status").as_deref(), Some("Ready to merge"));
    assert!(cx.find(("thread", 0usize)).is_none());

    click_in(cx, "mr.comment", "thread.text");
    cx.input("Looks good");
    click_in(cx, "mr.comment", "thread.send");
    let notes = format!("{GL_MR}/notes");
    wait_until_or(
        cx,
        |_| sent(&forge, "POST", &notes, json!({ "body": "Looks good" })),
        mr_state,
    );
    // Detail reloads on On::Mrs before MrPage::act clears busy, so wait for buttons to re-enable.
    wait_until_or(
        cx,
        |cx| {
            label_in(cx, note.0, note.1).as_deref() == Some("Looks good")
                && cx
                    .find("mr.approve")
                    .is_some_and(|e| e.disabled() != Some(true))
        },
        mr_state,
    );

    cx.click("mr.approve");
    wait_until_or(
        cx,
        |cx| {
            cx.find("mr.approve")
                .is_some_and(|e| e.label() == Some("Unapprove") && e.disabled() != Some(true))
        },
        mr_state,
    );
    assert!(wrote(
        &forge,
        &format!("{GL_MR}/approve"),
        Some(json!({"sha": head}))
    ));
    let approved = label(cx, "mr.approved");
    assert_eq!(approved.as_deref(), Some("Approved by tester"));

    let picked = |cx: &mut VisualTestContext| {
        let squash = find_in(cx, "merge.method", 1usize).and_then(|e| e.checked());
        (squash, cx.find("merge.delete").and_then(|e| e.checked()))
    };
    let pick = |cx: &mut VisualTestContext| {
        click_in(cx, "merge.method", 1usize);
        cx.click("merge.delete");
        assert_eq!(picked(cx), (Some(true), Some(true)));
    };
    pick(cx);
    click_in(cx, "mr.tabs", 3usize);
    click_in(cx, "mr.tabs", 0usize);
    assert_eq!(
        picked(cx),
        (Some(false), Some(false)),
        "leaving Overview drops the choices"
    );
    pick(cx);
    cx.click("merge.submit");
    cx.simulate_prompt_answer("Merge and delete");
    let merge = json!({ "squash": true, "should_remove_source_branch": true, "sha": head });
    let path = format!("{GL_MR}/merge");
    wait_until_or(cx, |_| sent(&forge, "PUT", &path, merge.clone()), mr_state);
    wait_until_or(
        cx,
        |cx| label(cx, "mr.state").as_deref() == Some("merged"),
        mr_state,
    );
    assert!(cx.find("merge.submit").is_none() && cx.find("mr.close").is_none());
}

#[gpui_kit::test]
fn gitlab_reviewer_can_request_changes_without_posting_a_note(cx: &mut TestAppContext) {
    let (mut app, forge, mut seed) = open_forge(cx);
    seed.projects[0].mrs[0].author = "author".into();
    forge.reset(seed);
    let cx = &mut app;
    open_mr(cx, "gitlab");
    cx.click("mr.approve");
    wait_until(cx, |cx| {
        label(cx, "mr.approve").as_deref() == Some("Unapprove")
    });
    cx.click("mr.request_changes");
    wait_until(cx, |cx| {
        label(cx, "mr.approve").as_deref() == Some("Approve")
    });
    let writes = forge.writes();
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[1].path, "/gitlab/api/graphql");
    assert_eq!(
        writes[1].body["variables"],
        json!({
            "input": {"projectPath": "group/app", "iid": "1"}
        })
    );
}

#[gpui_kit::test]
fn github_request_changes_needs_text_approve_merge(cx: &mut TestAppContext) {
    let (mut app, forge, seed) = open_forge(cx);
    let cx = &mut app;
    let head = seed.projects[1].mrs[0].head_sha.clone();
    let reviews = format!("{GH_PR}/reviews");
    open_mr(cx, "github");
    assert_eq!(label(cx, "mr.number").as_deref(), Some("#1"));
    let posted = |forge: &Forge| forge.writes().iter().filter(|w| w.path == reviews).count();

    // A click that started an action would leave the page busy, so the next one would hang.
    cx.click("mr.request_changes");
    type_into(cx, "mr.review", "Please split this");
    cx.click("mr.request_changes");
    let body = json!({ "event": "REQUEST_CHANGES", "body": "Please split this" });
    wait_until(cx, |_| sent(&forge, "POST", &reviews, body.clone()));
    assert_eq!(posted(&forge), 1, "Request changes needs a text");
    let note = (("thread", 0usize), ("note", 0usize));
    wait_until(cx, |cx| {
        label_in(cx, note.0, note.1).as_deref() == Some("Please split this")
    });
    settle(cx);
    cx.click("mr.request_changes");

    cx.click("mr.approve");
    wait_until(cx, |cx| {
        label(cx, "mr.approved").as_deref() == Some("Approved by tester")
    });
    assert!(sent(
        &forge,
        "POST",
        &reviews,
        json!({ "event": "APPROVE", "commit_id": head })
    ));
    assert_eq!(
        posted(&forge),
        2,
        "the text cleared, so Request changes is off"
    );
    assert!(
        cx.find("mr.approve").is_none(),
        "Approve hides once approved"
    );

    cx.click("merge.submit");
    let merge = json!({ "merge_method": "merge", "sha": head });
    wait_until(cx, |_| {
        sent(&forge, "PUT", &format!("{GH_PR}/merge"), merge.clone())
    });
    wait_until(cx, |cx| label(cx, "mr.state").as_deref() == Some("merged"));
}

#[gpui_kit::test]
fn replies_and_resolves_a_gitlab_thread(cx: &mut TestAppContext) {
    let (mut app, forge, seed) = open_forge(cx);
    let cx = &mut app;
    show(cx, "gitlab");
    let (core, repo) =
        cx.workspace(|w, cx| (kernel::core(cx).clone(), w.current().unwrap().to_string()));
    let comment = MrAction::LineComment {
        body: "Why?".into(),
        path: "README.md".into(),
        old_path: "README.md".into(),
        old_line: None,
        new_line: Some(3),
        base_sha: seed.projects[0].mrs[0].base_sha.clone(),
        start_sha: seed.projects[0].mrs[0].base_sha.clone(),
        head_sha: seed.projects[0].mrs[0].head_sha.clone(),
    };
    api::mr_action(&core, &repo, 1, &comment).unwrap();
    open_mr(cx, "gitlab");
    let th = ("thread", 0usize);
    assert_eq!(
        label_in(cx, th, "thread.where").as_deref(),
        Some("README.md:3")
    );
    assert!(find_in(cx, th, "thread.outdated").is_none());
    assert_eq!(label_in(cx, th, ("note", 0usize)).as_deref(), Some("Why?"));

    click_in(cx, th, "thread.reply");
    assert!(find_in(cx, th, "thread.text").is_some());
    cx.press("escape");
    assert!(
        find_in(cx, th, "thread.text").is_none(),
        "Escape closes a reply"
    );
    click_in(cx, th, "thread.reply");
    let answer = "Because the seed is shared.\nThe other case remains independent.";
    cx.input(answer);
    cx.press("escape");
    assert_eq!(
        label_in(cx, th, "thread.reply").as_deref(),
        Some("Resume reply")
    );
    click_in(cx, th, "thread.reply");
    cx.press("secondary-enter");
    let reply = json!({ "body": answer });
    wait_until(cx, |_| {
        sent(
            &forge,
            "POST",
            &format!("{GL_MR}/discussions/1001/notes"),
            reply.clone(),
        )
    });
    wait_until(cx, |cx| {
        label_in(cx, th, ("note", 1usize)).as_deref() == Some(answer)
    });
    settle(cx);
    assert!(
        find_in(cx, th, "thread.text").is_none(),
        "a sent reply closes"
    );

    let resolve = format!("{GL_MR}/discussions/1001");
    click_in(cx, th, "thread.resolve");
    wait_until(cx, |cx| find_in(cx, th, "thread.resolved").is_some());
    assert!(sent(&forge, "PUT", &resolve, json!({ "resolved": true })));
    assert_eq!(
        label_in(cx, th, "thread.resolve").as_deref(),
        Some("Unresolve")
    );
    // The thread is busy until the page's reload has been handed back.
    settle(cx);
    click_in(cx, th, "thread.resolve");
    wait_until(cx, |cx| find_in(cx, th, "thread.resolved").is_none());
    assert!(sent(&forge, "PUT", &resolve, json!({ "resolved": false })));
}

#[gpui_kit::test]
fn draft_close_and_reopen(cx: &mut TestAppContext) {
    let (mut app, forge, _) = open_forge(cx);
    let cx = &mut app;
    open_mr(cx, "gitlab");
    assert!(cx.find("mr.draft_pill").is_none());
    cx.click("mr.set_draft");
    wait_until(cx, |cx| cx.find("mr.draft_pill").is_some());
    assert!(sent(
        &forge,
        "PUT",
        GL_MR,
        json!({ "title": "Draft: Add feature" })
    ));
    assert_eq!(label(cx, "mr.title").as_deref(), Some("Add feature"));
    assert_eq!(label(cx, "mr.set_draft").as_deref(), Some("Mark as ready"));
    let status = label(cx, "merge.status");
    assert_eq!(status.as_deref(), Some("Cannot merge: draft status"));

    // Close asks first; Cancel keeps it open.
    cx.click("mr.close");
    cx.click("mr.close.cancel");
    assert!(cx.find("mr.close.confirm").is_none() && cx.find("mr.close").is_some());
    cx.click("mr.close");
    cx.click("mr.close.confirm");
    wait_until(cx, |cx| label(cx, "mr.state").as_deref() == Some("closed"));
    assert!(sent(
        &forge,
        "PUT",
        GL_MR,
        json!({ "state_event": "close" })
    ));
    assert!(cx.find("merge.status").is_none() && cx.find("mr.close").is_none());
    cx.click("mr.reopen");
    wait_until(cx, |cx| label(cx, "mr.state").as_deref() == Some("open"));
    assert!(sent(
        &forge,
        "PUT",
        GL_MR,
        json!({ "state_event": "reopen" })
    ));
    assert!(cx.find("mr.reopen").is_none());
}

#[gpui_kit::test]
fn a_failed_action_shows_until_dismissed(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge(cx);
    let cx = &mut app;
    open_mr(cx, "gitlab");
    let (core, repo) =
        cx.workspace(|w, cx| (kernel::core(cx).clone(), w.current().unwrap().to_string()));
    api::mr_action(&core, &repo, 1, &MrAction::Close).unwrap();
    cx.click("merge.submit");
    wait_until(cx, |cx| cx.find("mr.failure").is_some());
    let failure = label(cx, "mr.failure").unwrap();
    assert!(failure.contains("405"), "{failure}");
    wait_until(cx, |cx| label(cx, "mr.state").as_deref() == Some("closed"));
    cx.click("mr.dismiss");
    assert!(cx.find("mr.failure").is_none());
}

#[gpui_kit::test]
fn the_pipelines_tab_lists_the_mr_heads_pipelines(cx: &mut TestAppContext) {
    let (mut app, forge, mut seed) = open_forge(cx);
    let cx = &mut app;
    let base = seed.projects[0].mrs[0].base_sha.clone();
    seed.projects[0].pipelines.push(Pipeline {
        id: 150,
        r#ref: "main".into(),
        sha: base,
        status: Status::Success,
        jobs: vec![],
        source: None,
    });
    forge.reset(seed);
    open_mr(cx, "gitlab");
    // The header's pipeline opens the tab, and the header stays on it.
    cx.click("mr.pipeline");
    wait_until(cx, |cx| label(cx, ("pipeline", 100u64)).is_some());
    assert!(label(cx, "mr.meta").is_some_and(|m| m.contains(" → ")));
    assert!(
        cx.find(("pipeline", 150u64)).is_none(),
        "main's pipeline is not the MR's"
    );
    assert!(cx.find("pipelines.run").is_none() && cx.find("pipelines.scope").is_none());
    let requests = || requested(&forge, &format!("{GL_MR}/pipelines"));
    assert_eq!(requests(), 1);
    cx.click(("pipeline", 100u64));
    wait_until(cx, |cx| cx.find(("job", 101u64)).is_some());
    open_tab(cx, "bottom.Pipelines");
    click_in(cx, "pipelines.scope", 1usize);
    let gitlab = repo_path(cx, "gitlab");
    cx.click(mr_tab_id(&gitlab, 1));
    assert!(cx.find(("job", 101u64)).is_some());
    assert_eq!(requests(), 1);
    click_in(cx, "mr.tabs", 0usize);
    assert!(cx.find(("pipeline", 100u64)).is_none());
    assert!(cx.find("mr.description").is_some());
}

#[gpui_kit::test]
fn the_changes_tab_lists_files_by_path_with_thread_badges(cx: &mut TestAppContext) {
    let (mut app, _forge, seed) = open_forge(cx);
    let cx = &mut app;
    show(cx, "gitlab");
    let (core, repo) =
        cx.workspace(|w, cx| (kernel::core(cx).clone(), w.current().unwrap().to_string()));
    let head = &seed.projects[0].mrs[0].head_sha;
    let comment = |old_line, new_line| MrAction::LineComment {
        body: "Hm".into(),
        path: "README.md".into(),
        old_path: "README.md".into(),
        old_line,
        new_line,
        base_sha: seed.projects[0].mrs[0].base_sha.clone(),
        start_sha: seed.projects[0].mrs[0].base_sha.clone(),
        head_sha: head.clone(),
    };
    for c in [comment(None, Some(3)), comment(Some(5), Some(5))] {
        api::mr_action(&core, &repo, 1, &c).unwrap();
    }
    open_mr(cx, "gitlab");
    click_in(cx, "mr.tabs", 2usize);
    wait_until(cx, |cx| label(cx, "mr.files_head").is_some());
    assert_eq!(label(cx, "mr.files_head").as_deref(), Some("3 files"));
    let files: Vec<_> = (0..3usize).map(|i| label(cx, ("file", i))).collect();
    let files: Vec<_> = files.iter().map(|f| f.as_deref().unwrap()).collect();
    assert_eq!(files, ["added.txt", "README.md", "src/new.ts"]);
    let readme = ("file", 1usize);
    assert_eq!(label_in(cx, readme, "count").as_deref(), Some("2"));
    assert!(find_in(cx, ("file", 2usize), "count").is_none());
    assert!(cx.find("mr.no_file").is_some());
    assert!(cx.find("mr.moved").is_none());

    cx.click(readme);
    assert!(cx.find("mr.no_file").is_none());
    assert_eq!(cx.find(readme).unwrap().selected(), Some(true));
    // Refresh drops the resolved files at once, so they show again only once resolved anew.
    cx.click("mr.refresh");
    wait_until(cx, |cx| label(cx, "mr.files_head").is_some());
    assert_eq!(cx.find(readme).unwrap().selected(), Some(true), "kept");
    assert!(cx.find("mr.no_file").is_none());
}

#[gpui_kit::test]
fn the_mr_diff_allows_switching_to_unified(cx: &mut TestAppContext) {
    let (mut app, _forge, _seed) = open_forge(cx);
    let cx = &mut app;
    open_mr(cx, "gitlab");
    click_in(cx, "mr.tabs", 2usize);
    wait_until(cx, |cx| label(cx, "mr.files_head").is_some());
    cx.click(("file", 1usize));
    wait_until(cx, |cx| find_in(cx, "diff.mode", 1usize).is_some());
    click_in(cx, "diff.mode", 1usize);
    assert_eq!(
        find_in(cx, "diff.mode", 1usize).and_then(|e| e.checked()),
        Some(true)
    );
    assert_eq!(
        cx.update(|_, cx| kernel::ui_state::get::<bool>("viewer.sideBySide", cx)),
        Some(false)
    );
}

#[gpui_kit::test]
fn the_commits_tab_lists_the_range_and_shows_details(cx: &mut TestAppContext) {
    let (mut app, _forge, seed) = open_forge(cx);
    let cx = &mut app;
    let head = &seed.projects[1].mrs[0].head_sha;
    open_mr(cx, "github");
    click_in(cx, "mr.tabs", 1usize);
    let first = ("commit", 0usize);
    wait_until(cx, |cx| cx.find(first).is_some());
    let want = format!("{} feature work", &head[..8]);
    assert_eq!(label(cx, first), Some(want));
    assert!(
        cx.find(("commit", 1usize)).is_none(),
        "only the MR's commit"
    );
    assert!(cx.find("mr.no_commit").is_some());
    cx.click(first);
    assert!(cx.find("mr.no_commit").is_none());
    assert_eq!(cx.find(first).unwrap().selected(), Some(true));
    wait_until(cx, |cx| {
        label(cx, "details.head").as_deref() == Some("3 files")
    });
    let subject = label(cx, "details.subject");
    assert_eq!(subject.as_deref(), Some("feature work"));
}

#[gpui_kit::test]
fn a_head_missing_here_is_fetched_and_its_failure_shows(cx: &mut TestAppContext) {
    let (mut app, forge, mut seed) = open_forge(cx);
    let cx = &mut app;
    seed.projects[0].mrs[0].head_sha = "0123456789abcdef0123456789abcdef01234567".into();
    forge.reset(seed);
    open_mr(cx, "gitlab");
    click_in(cx, "mr.tabs", 1usize);
    wait_until(cx, |cx| {
        label(cx, "mr.refs").is_some_and(|l| l != "Loading…")
    });
    let error = label(cx, "mr.refs").unwrap();
    assert_eq!(error, "the remote is unreachable");
    assert!(cx.activity(|a, _| a.log.iter().any(|entry| {
        entry.level == kernel::activity::Level::Error
            && entry.text.contains("/gitlab/group/app.git")
    })));
    assert!(cx.find(("commit", 0usize)).is_none());
}

/// Hovers line `n` on `side` ("old" or "new") of the MR's diff.
fn hover(cx: &mut VisualTestContext, side: &'static str, n: usize) {
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.within((side, n - 1)).hover("source", cx)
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
    click_in(cx, "mr.tabs", 2usize);
    wait_until(cx, |cx| cx.find(("file", i)).is_some());
    cx.click(("file", i));
    wait_until(cx, |cx| find_in(cx, ("new", 0usize), "source").is_some());
}

/// A line comment through the "+" on line `n` of `side`.
fn comment_at(cx: &mut VisualTestContext, side: &'static str, n: usize, text: &str) {
    hover(cx, side, n);
    cx.click("diff.add");
    assert!(find_in(cx, "mr.diff", "thread.text").is_some(), "the draft");
    cx.input(text);
}

#[gpui_kit::test]
fn gitlab_line_comments_go_under_their_lines_and_into_activity(cx: &mut TestAppContext) {
    let (mut app, forge, seed) = open_forge(cx);
    let cx = &mut app;
    let m = &seed.projects[0].mrs[0];
    let discussions = format!("{GL_MR}/discussions");
    let position = |old: Option<u32>, new: u32| {
        let mut p = json!({
            "position_type": "text", "base_sha": m.base_sha, "start_sha": m.base_sha,
            "head_sha": m.head_sha, "old_path": "README.md", "new_path": "README.md", "new_line": new,
        });
        if let Some(old) = old {
            p["old_line"] = old.into();
        }
        p
    };
    open_mr(cx, "gitlab");
    open_file(cx, 1);

    comment_at(cx, "new", 3, "Changed line");
    cx.press("secondary-enter");
    let body = json!({ "body": "Changed line", "position": position(None, 3) });
    wait_until(cx, |_| sent(&forge, "POST", &discussions, body.clone()));
    let zone = |cx: &mut VisualTestContext| label_in(cx, "mr.diff", ("note", 0usize));
    let draft = |cx: &mut VisualTestContext| find_in(cx, "mr.diff", "thread.text").is_some();
    wait_until(cx, |cx| {
        zone(cx).as_deref() == Some("Changed line") && !draft(cx)
    });
    let line = |cx: &mut VisualTestContext, n: usize| {
        find_in(cx, ("new", n - 1), "source").unwrap().bounds()
    };
    let note = find_in(cx, "mr.diff", ("note", 0usize)).unwrap().bounds();
    assert!(line(cx, 3).bottom() <= note.top() && note.bottom() <= line(cx, 4).top());

    comment_at(cx, "new", 7, "Dropped");
    cx.press("escape");
    assert!(!draft(cx), "Escape hides the saved draft");
    assert_eq!(said(cx).as_deref(), Some("Discussion draft saved"));
    hover(cx, "new", 7);
    cx.click("diff.add");
    assert_eq!(
        label_in(cx, "mr.diff", "thread.cancel").as_deref(),
        Some("Discard draft")
    );
    click_in(cx, "mr.diff", "thread.cancel");
    hover(cx, "new", 7);
    cx.click("diff.add");
    assert_eq!(
        label_in(cx, "mr.diff", "thread.cancel").as_deref(),
        Some("Cancel")
    );
    cx.press("escape");
    assert!(!draft(cx));
    comment_at(cx, "old", 5, "Unchanged line");
    click_in(cx, "mr.diff", "thread.send");
    let body = json!({ "body": "Unchanged line", "position": position(Some(5), 5) });
    wait_until(cx, |_| sent(&forge, "POST", &discussions, body.clone()));

    click_in(cx, "mr.tabs", 0usize);
    let at = |cx: &mut VisualTestContext, i: usize| label_in(cx, ("thread", i), "thread.where");
    wait_until(cx, |cx| at(cx, 1).is_some());
    assert_eq!(
        [at(cx, 0), at(cx, 1)].map(|w| w.unwrap()),
        ["README.md:3", "README.md:5"]
    );
}

#[gpui_kit::test]
fn github_takes_line_comments_inside_its_hunks_only(cx: &mut TestAppContext) {
    let (mut app, forge, seed) = open_forge(cx);
    let cx = &mut app;
    let head = &seed.projects[1].mrs[0].head_sha;
    open_mr(cx, "github");
    open_file(cx, 1);
    // The hunks load after the diff.
    wait_until(cx, |cx| plus_at(cx, "new", 6));
    assert!(!plus_at(cx, "new", 20) && !plus_at(cx, "new", 7));

    open_file(cx, 2);
    wait_until(cx, |cx| plus_at(cx, "old", 8));
    assert!(!plus_at(cx, "new", 2) && !plus_at(cx, "old", 2));
    comment_at(cx, "new", 9, "In the hunk");
    click_in(cx, "mr.diff", "thread.send");
    let body = json!({
        "body": "In the hunk", "commit_id": head, "path": "src/new.ts", "line": 9, "side": "RIGHT",
    });
    wait_until(cx, |_| {
        sent(&forge, "POST", &format!("{GH_PR}/comments"), body.clone())
    });
}

#[gpui_kit::test]
fn github_submits_inline_comments_in_one_review(cx: &mut TestAppContext) {
    let (mut app, forge, seed) = open_forge(cx);
    let cx = &mut app;
    let head = &seed.projects[1].mrs[0].head_sha;
    open_mr(cx, "github");

    open_file(cx, 1);
    wait_until(cx, |cx| plus_at(cx, "new", 3));
    comment_at(cx, "new", 3, "Verify the link");
    click_in(cx, "mr.diff", "thread.queue");
    open_file(cx, 2);
    wait_until(cx, |cx| plus_at(cx, "old", 8));
    comment_at(cx, "old", 8, "Keep this context");
    click_in(cx, "mr.diff", "thread.queue");
    assert!(forge.writes().is_empty());

    cx.click("mr.review.open");
    assert!(cx.find("mr.review.submit").is_some());
    cx.press("secondary-w");
    assert_eq!(shown_mr(cx), None);
    open_mr(cx, "github");
    assert!(cx.find("mr.review.submit").is_some());
    type_into(cx, "mr.review", "Two comments");
    cx.click("mr.review.submit");
    let body = json!({
        "event": "COMMENT", "commit_id": head, "body": "Two comments",
        "comments": [
            {"body": "Verify the link", "path": "README.md", "line": 3, "side": "RIGHT"},
            {"body": "Keep this context", "path": "src/new.ts", "line": 8, "side": "LEFT"},
        ],
    });
    wait_until(cx, |_| {
        sent(&forge, "POST", &format!("{GH_PR}/reviews"), body.clone())
    });
    wait_until(cx, |cx| cx.find("mr.review.submit").is_none());
    assert_eq!(forge.writes().len(), 1);
    wait_until(cx, |cx| {
        label_in(cx, ("thread", 1usize), "thread.where").is_some()
    });
}

#[gpui_kit::test]
fn a_closed_mr_takes_no_line_comments(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge(cx);
    let cx = &mut app;
    open_mr(cx, "gitlab");
    open_file(cx, 1);
    assert!(plus_at(cx, "new", 3));
    let (core, repo) =
        cx.workspace(|w, cx| (kernel::core(cx).clone(), w.current().unwrap().to_string()));
    api::mr_action(&core, &repo, 1, &MrAction::Close).unwrap();
    cx.click("mr.refresh");
    wait_until(cx, |cx| label(cx, "mr.state").as_deref() == Some("closed"));
    wait_until(cx, |cx| find_in(cx, ("new", 2usize), "source").is_some());
    assert!(!plus_at(cx, "new", 3));
}

#[gpui_kit::test]
fn the_mr_diff_takes_f7_and_go_to_line_from_the_viewer_while_shown(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge(cx);
    let cx = &mut app;
    show(cx, "gitlab");
    let repo = cx.workspace(|w, _| w.current().unwrap().to_string());
    let readme: String = (1..=30)
        .map(|i| match i {
            3 => "line 3 changed\n".into(),
            20 | 25 => format!("line {i} edited\n"),
            _ => format!("line {i}\n"),
        })
        .collect();
    std::fs::write(std::path::Path::new(&repo).join("README.md"), readme).unwrap();
    let worktree = DiffDoc {
        repo: repo.clone(),
        path: "README.md".into(),
        orig_path: None,
        left: Side::Head,
        right: Side::Worktree,
    };
    let shown = worktree.clone();
    cx.update(|_, cx| files::show_diff(cx, shown, true));
    wait_until(cx, |cx| current_line(cx) == "line 20 edited");

    cx.workspace(|w, cx| w.show(Doc::Mr { repo, number: 1 }, cx));
    wait_until(cx, |cx| label(cx, "mr.title").is_some());
    open_file(cx, 1);
    cx.press("secondary-l");
    assert!(
        find_in(cx, "mr.diff", "input-state").is_some(),
        "Go to Line in the MR's diff"
    );
    cx.input("20");
    cx.press("enter");
    assert_eq!(current_line(cx), "line 20");
    cx.press("f7");
    assert_eq!(
        current_line(cx),
        "line 3 changed",
        "wrapped to the MR's one change"
    );

    cx.update(|_, cx| files::show_diff(cx, worktree, true));
    // Showing it again reloads it, and an F7 before the load lands is lost; press until it moves.
    wait_until(cx, |cx| {
        if current_line(cx) == "line 20 edited" {
            cx.press("f7");
        }
        current_line(cx) == "line 25 edited"
    });
}

#[gpui_kit::test]
fn the_live_frame_opens_failed_pipelines_and_merge_requests(cx: &mut TestAppContext) {
    let (mut app, _forge, _seed) = open_forge_setup(cx, |_, _, seed| {
        seed.projects[0].pipelines[0].status = Status::Failed;
    });
    let cx = &mut app;
    show(cx, "gitlab");
    wait_until(cx, |cx| {
        label(cx, "pipeline.badge").as_deref() == Some("✕failed")
    });
    cx.click("pipeline.badge");
    wait_until(cx, |cx| {
        label(cx, ("pipeline", 100u64)).is_some_and(|l| l.starts_with("✕"))
    });
    assert!(on_screen(cx, "bottom.Pipelines"));

    pane_item(cx, "Merge requests");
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
    click_in(cx, "mr.tabs", 1usize);
    wait_until(cx, |cx| {
        label(cx, ("commit", 0usize)).is_some_and(|s| s.ends_with("host feature"))
    });
    click_in(cx, "mr.tabs", 3usize);
    let pipeline = ("pipeline", 100u64);
    wait_until(cx, |cx| cx.find(pipeline).is_some());
    click_in(cx, pipeline, "toggle");
    let job = ("job", 101u64);
    wait_until(cx, |cx| cx.find(job).is_some());
    click_in(cx, job, "open");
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
    click_in(cx, "mr.tabs", 0usize);
    cx.click("mr.open");
    assert_eq!(
        cx.opened_url(),
        Some(format!("{}/group/app/-/merge_requests/1", forge.gitlab()))
    );
    cx.click("mr.approve");
    wait_until(cx, |cx| {
        label(cx, "mr.approve").as_deref() == Some("Unapprove")
            && said(cx).as_deref() == Some("Merge request updated")
    });
    assert!(wrote(&forge, &format!("{GL_MR}/approve"), None));

    cx.update(|window, cx| actions::dispatch(window, cx, "pipeline.run"));
    wait_until(cx, |cx| {
        value(cx, "run.branch").as_deref() == Some("feature") && ready(cx, "run.start")
    });
    cx.click("run.start");
    let project = "/gitlab/api/v4/projects/group/app";
    wait_until(cx, |cx| cx.find("run.branch").is_none());
    assert!(wrote(&forge, &format!("{project}/pipeline"), None));
    wait_until(cx, |cx| ready_in(cx, pipeline, "cancel"));
    click_in(cx, pipeline, "cancel");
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
    click_in(cx, pipeline, "toggle");
    wait_until(cx, |cx| ready_in(cx, job, "retry"));
    click_in(cx, job, "retry");
    wait_until(cx, |_| {
        wrote(&forge, &format!("{project}/jobs/101/retry"), None)
    });
    wait_until(cx, |cx| said(cx).as_deref() == Some("Job updated"));

    let mr_id = mr_tab_id(&repo, 1);
    cx.update(|w, cx| {
        let mr = w.find(mr_id);
        let tabs = mr
            .path()
            .iter()
            .find(|id| matches!(id, ElementId::NamedInteger(name, _) if name == "tabs"))
            .unwrap()
            .clone();
        w.within(tabs).click("pane.new", cx);
    });
    settle(cx);
    pick_pane_item(cx, "Create merge request…");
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
    click_in(cx, "mr.tabs", 0usize);
    host.read(|cx| api::mr_action(kernel::core(cx), &repo, 1, &MrAction::Close))
        .unwrap();
    cx.click("merge.submit");
    wait_until(cx, |cx| {
        cx.activity(|a, _| {
            a.notices
                .iter()
                .any(|n| n.title == "Could not update merge request")
                && a.log.iter().any(|event| {
                    event.text.contains("Could not update merge request")
                        && event.text.contains("405")
                })
        })
    });
}

#[gpui_kit::test]
fn mr_chip_and_pipeline_badge_show_open_mr_and_running_success_ci(cx: &mut TestAppContext) {
    let (mut app, forge, mut seed) = open_forge_setup(cx, |_, _, seed| {
        seed.projects[0].pipelines[0].status = Status::Running;
    });
    let cx = &mut app;
    show(cx, "gitlab");

    wait_until(cx, |cx| {
        label(cx, "mr.chip").as_deref() == Some("!1 Add feature")
            && label(cx, "pipeline.badge").as_deref() == Some("●running")
    });
    let gitlab = repo_path(cx, "gitlab");
    cx.click("mr.chip");
    wait_until(cx, |cx| cx.find(mr_tab_id(&gitlab, 1)).is_some());

    seed.projects[0].pipelines[0].status = Status::Success;
    forge.reset(seed);
    cx.executor().advance_clock(Duration::from_secs(30));
    cx.update(|_, cx| kernel::invalidate::activated(cx));
    wait_until(cx, |cx| {
        label(cx, "pipeline.badge").as_deref() == Some("✓success")
    });
    cx.click("pipeline.badge");
    settle(cx);
    assert!(on_screen(cx, "bottom.Pipelines"));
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
    show(cx, "gitlab");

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
        cx.find("mr.open").is_some() && cx.find("merge.submit").is_some()
    });
    let header_b = cx.find("mr.header").unwrap().bounds();
    let refresh_b = cx.find("mr.refresh").unwrap().bounds();
    let meta_b = cx.find("mr.meta").unwrap().bounds();
    let open_b = cx.find("mr.open").unwrap().bounds();
    assert!(refresh_b.right() <= header_b.right() + px(1.));
    assert!(open_b.right() <= meta_b.right() + px(1.));

    let submit_y = cx.find("merge.submit").unwrap().bounds().origin.y;
    cx.click("merge.delete");
    settle(cx);
    assert_eq!(cx.find("merge.submit").unwrap().bounds().origin.y, submit_y);

    // Changes file row truncates long basename/dir so the comment count pill stays inside the list.
    click_in(cx, "mr.tabs", 2usize);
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

    // Thread cancel button keeps stable width across Cancel <-> Discard draft without shifting Reply.
    click_in(cx, "mr.tabs", 0usize);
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
    assert!((cancel_after.size.width - cancel_before.size.width).abs() <= px(1.));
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

    click_in(cx, ("job", 101u64), "open");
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

    // Filter width scales with 130% text size.
    let filter_b = cx.find("mrs.filter").unwrap().bounds();
    assert!(
        filter_b.size.width >= px(180.),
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
fn pipelines_projects_column_all_projects_manual_job_filters_and_run(cx: &mut TestAppContext) {
    use detached_forge_fake::Job as FakeJob;

    let (mut app, forge, _seed) = open_forge_setup(cx, |_, _, seed| {
        // GitLab: pipeline 100 (Success, feature) with a manual deploy job + pipeline 150 (Failed, main).
        seed.projects[0].pipelines[0].jobs.push(FakeJob {
            id: 102,
            name: "deploy".into(),
            stage: "release".into(),
            status: Status::Manual,
            log: String::new(),
        });
        let base = seed.projects[0].mrs[0].base_sha.clone();
        seed.projects[0].pipelines.push(Pipeline {
            id: 150,
            r#ref: "main".into(),
            sha: base,
            status: Status::Failed,
            jobs: vec![],
            source: None,
        });
        // GitHub: pipeline 200 (Running, feature).
        seed.projects[1].pipelines[0].status = Status::Running;
    });
    let cx = &mut app;
    show(cx, "gitlab");
    let gitlab_path = cx.workspace(|w, _| w.current().unwrap().to_string());
    let github_idx = cx.workspace(|w, _| {
        w.session_repos()
            .iter()
            .position(|r| r.name == "github")
            .unwrap()
    });
    let gitlab_idx = cx.workspace(|w, _| {
        w.session_repos()
            .iter()
            .position(|r| r.name == "gitlab")
            .unwrap()
    });

    pane_item(cx, "Pipelines");
    assert!(on_screen(cx, "bottom.Pipelines"));
    wait_until(cx, |cx| {
        cx.find("pipelines.projects").is_some()
            && label(cx, ("pipeline", 100u64)).is_some_and(|l| l.contains("Passed"))
    });
    // Projects column lists both repos with latest status and running count.
    wait_until(cx, |cx| {
        label(cx, ("pipelines.project", gitlab_idx)).is_some_and(|l| l.contains("Passed"))
            && label(cx, ("pipelines.project", github_idx))
                .is_some_and(|l| l.contains("Running") && l.contains("1 running"))
    });

    // Commit subject from local git shows in row 100, and manual job button appears without expanding.
    wait_until(cx, |cx| {
        label(cx, ("pipeline", 100u64)).is_some_and(|l| l.contains("feature work"))
            && ready_in(cx, ("pipeline", 100u64), ("pipeline.play", 102u64))
    });
    assert!(cx.find(("job", 102u64)).is_none(), "not expanded");
    click_in(cx, ("pipeline", 100u64), ("pipeline.play", 102u64));
    wait_until(cx, |_| {
        wrote(
            &forge,
            "/gitlab/api/v4/projects/group/app/jobs/102/play",
            None,
        )
    });

    // Pick github in the projects column: shows github's pipeline without changing current repo.
    cx.click(("pipelines.project", github_idx));
    wait_until(cx, |cx| label(cx, ("pipeline", 200u64)).is_some());
    assert!(cx.find(("pipeline", 100u64)).is_none());
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(gitlab_path.clone())
    );

    // Quick-run primary button on the picked non-current project hits github's dispatch API.
    assert_eq!(
        label(cx, "pipelines.runCurrent").as_deref(),
        Some("▶ Run feature")
    );
    cx.click("pipelines.runCurrent");
    wait_until(cx, |_| {
        wrote(
            &forge,
            "/ghe/api/v3/repos/owner/app/actions/workflows/1/dispatches",
            Some(json!({ "ref": "feature", "inputs": {} })),
        )
    });
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(gitlab_path.clone())
    );

    // "All projects" merges both repos with repo chips, and row actions hit the row's repo.
    cx.click("pipelines.project.all");
    wait_until(cx, |cx| {
        label(cx, ("pipeline", 100u64)).is_some_and(|l| l.contains("[gitlab]"))
            && label(cx, ("pipeline", 200u64)).is_some_and(|l| l.contains("[github]"))
    });
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(gitlab_path.clone())
    );

    // Status filter: Running shows 200 only, Failed shows neither on current branch, All restores both.
    click_in(cx, "pipelines.status", 1usize);
    assert!(cx.find(("pipeline", 200u64)).is_some());
    assert!(cx.find(("pipeline", 100u64)).is_none());
    click_in(cx, "pipelines.status", 2usize);
    assert!(cx.find(("pipeline", 200u64)).is_none());
    assert!(cx.find(("pipeline", 100u64)).is_none());
    click_in(cx, "pipelines.status", 0usize);
    assert!(cx.find(("pipeline", 100u64)).is_some());
    assert!(cx.find(("pipeline", 200u64)).is_some());

    // Cancel github's running pipeline from All projects -> hits github's API, current stays gitlab.
    click_in(cx, ("pipeline", 200u64), "cancel");
    wait_until(cx, |_| {
        wrote(
            &forge,
            "/ghe/api/v3/repos/owner/app/actions/runs/200/cancel",
            None,
        )
    });
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(gitlab_path.clone())
    );

    // Pick gitlab and test branch filter (All branches + pick specific branch "main").
    cx.click(("pipelines.project", gitlab_idx));
    click_in(cx, "pipelines.scope", 1usize);
    wait_until(cx, |cx| {
        cx.find(("pipeline", 100u64)).is_some() && cx.find(("pipeline", 150u64)).is_some()
    });
    cx.click("pipelines.branch");
    let main_item = (0usize..20)
        .map(|n| ("menu.item", n))
        .find(|&id| label(cx, id).as_deref() == Some("main"))
        .expect("main branch in menu");
    cx.click(main_item);
    wait_until(cx, |cx| {
        cx.find(("pipeline", 150u64)).is_some() && cx.find(("pipeline", 100u64)).is_none()
    });
    click_in(cx, "pipelines.scope", 0usize);
    wait_until(cx, |cx| {
        cx.find(("pipeline", 100u64)).is_some() && cx.find(("pipeline", 150u64)).is_none()
    });

    // Run… form: switch project to github, then back to gitlab, pick branch from searchable list,
    // submit variable, and verify only the KEY (never the value) is prefilled next time.
    cx.click("pipelines.run");
    wait_until(cx, |cx| {
        value(cx, "run.branch").as_deref() == Some("feature")
    });
    cx.click("run.project");
    let gh_item = (0usize..10)
        .map(|n| ("menu.item", n))
        .find(|&id| label(cx, id).as_deref() == Some("github"))
        .expect("github in run.project");
    cx.click(gh_item);
    wait_until(cx, |cx| value(cx, "run.workflow").as_deref() == Some("CI"));
    cx.click("run.project");
    let gl_item = (0usize..10)
        .map(|n| ("menu.item", n))
        .find(|&id| label(cx, id).as_deref() == Some("gitlab"))
        .expect("gitlab in run.project");
    cx.click(gl_item);
    wait_until(cx, |cx| {
        cx.find("run.workflow").is_none() && value(cx, "run.branch").as_deref() == Some("feature")
    });
    // Searchable branch dropdown: clear branch, toggle dropdown, pick "main".
    cx.click("run.branch");
    cx.press("secondary-a");
    cx.input("ma");
    wait_until(cx, |cx| {
        label(cx, ("run.branch.item", 0usize)).as_deref() == Some("main")
    });
    cx.click(("run.branch.item", 0usize));
    assert_eq!(value(cx, "run.branch").as_deref(), Some("main"));
    cx.click("run.add");
    type_into(cx, ("run.key", 0usize), "SECRET_KEY");
    type_into(cx, ("run.value", 0usize), "topsecret-val");
    cx.click("run.start");
    wait_until(cx, |_| {
        wrote(
            &forge,
            "/gitlab/api/v4/projects/group/app/pipeline",
            Some(
                json!({ "ref": "main", "variables": [{ "key": "SECRET_KEY", "value": "topsecret-val" }] }),
            ),
        )
    });
    wait_until(cx, |cx| cx.find("run.branch").is_none());

    // Reopen Run…: key is prefilled, value is empty, and ui.json never stored the secret value.
    cx.click("pipelines.run");
    wait_until(cx, |cx| {
        value(cx, ("run.key", 0usize)).as_deref() == Some("SECRET_KEY")
    });
    assert_eq!(value(cx, ("run.value", 0usize)).as_deref(), Some(""));
    cx.update(|_, cx| kernel::ui_state::flush(cx));
    let ui_json = std::fs::read_to_string(cx.sb.state.config_dir.join("ui.json")).unwrap();
    assert!(ui_json.contains("SECRET_KEY"), "{ui_json}");
    assert!(!ui_json.contains("topsecret-val"), "{ui_json}");
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(gitlab_path)
    );
}

#[gpui_kit::test]
fn pipelines_open_settings_from_other_project_targets_that_repo(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge_setup(cx, |sb, _, _| {
        let accounts = api::list_accounts(&sb.state).unwrap();
        let github = accounts.iter().find(|a| a.label == "Fake GitHub").unwrap();
        api::remove_account(&sb.state, &github.id).unwrap();
    });
    let cx = &mut app;
    show(cx, "gitlab");
    let gitlab = cx.workspace(|w, _| w.current().unwrap().to_string());
    let github_idx = cx.workspace(|w, _| {
        w.session_repos()
            .iter()
            .position(|r| r.name == "github")
            .unwrap()
    });
    pane_item(cx, "Pipelines");
    wait_until(cx, |cx| {
        cx.find(("pipelines.project", github_idx)).is_some()
    });
    cx.click(("pipelines.project", github_idx));
    wait_until(cx, |cx| cx.find("pipelines.settings").is_some());
    cx.click("pipelines.settings");
    wait_until(cx, |cx| cx.find("settings").is_some_and(|s| s.visible()));
    assert_eq!(
        cx.find("settings.project")
            .and_then(|e| e.label().map(String::from)),
        Some("Project · github".into())
    );
    // GitHub's account was removed while GitLab's remains, so `No account fits` proves Settings
    // targeted `github` rather than the current repo `gitlab`.
    wait_until(cx, |cx| {
        value(cx, ("settings.forgeAccount", 0usize)).as_deref() == Some("No account fits")
    });
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(gitlab)
    );
}

#[gpui_kit::test]
fn pipelines_branch_filter_reset_run_dropdown_nav_and_manual_job_unlock(cx: &mut TestAppContext) {
    use detached_forge_fake::Job as FakeJob;

    let (mut app, forge, mut seed) = open_forge_setup(cx, |_, _, seed| {
        seed.projects[0].pipelines[0].status = Status::Running;
        let base = seed.projects[0].mrs[0].base_sha.clone();
        seed.projects[0].pipelines.push(Pipeline {
            id: 150,
            r#ref: "main".into(),
            sha: base,
            status: Status::Failed,
            jobs: vec![],
            source: None,
        });
    });
    let cx = &mut app;
    show(cx, "gitlab");
    let gitlab_idx = cx.workspace(|w, _| {
        w.session_repos()
            .iter()
            .position(|r| r.name == "gitlab")
            .unwrap()
    });
    let github_idx = cx.workspace(|w, _| {
        w.session_repos()
            .iter()
            .position(|r| r.name == "github")
            .unwrap()
    });

    pane_item(cx, "Pipelines");
    wait_until(cx, |cx| {
        label(cx, ("pipeline", 100u64)).is_some_and(|l| l.contains("Running"))
    });
    // Running pipeline finishes and unlocks a manual job while collapsed: inline button appears.
    seed.projects[0].pipelines[0].status = Status::Manual;
    seed.projects[0].pipelines[0].jobs.push(FakeJob {
        id: 102,
        name: "deploy".into(),
        stage: "release".into(),
        status: Status::Manual,
        log: String::new(),
    });
    forge.reset(seed);
    cx.executor().advance_clock(Duration::from_secs(5));
    wait_until(cx, |cx| {
        find_in(cx, ("pipeline", 100u64), ("pipeline.play", 102u64)).is_some()
    });

    // Pick a specific branch: neither Current nor All segment is highlighted.
    cx.click("pipelines.branch");
    let main_item = (0usize..20)
        .map(|n| ("menu.item", n))
        .find(|&id| label(cx, id).as_deref() == Some("main"))
        .expect("main in branch menu");
    cx.click(main_item);
    wait_until(cx, |cx| {
        cx.find(("pipeline", 150u64)).is_some() && cx.find(("pipeline", 100u64)).is_none()
    });
    assert_eq!(
        find_in(cx, "pipelines.scope", 0usize).unwrap().checked(),
        Some(false)
    );
    assert_eq!(
        find_in(cx, "pipelines.scope", 1usize).unwrap().checked(),
        Some(false)
    );

    // Switching to another single repo clears the repo-specific branch filter.
    cx.click(("pipelines.project", github_idx));
    wait_until(cx, |cx| cx.find(("pipeline", 200u64)).is_some());
    assert_eq!(label(cx, "pipelines.branch").as_deref(), Some("Branch"));
    assert_eq!(
        find_in(cx, "pipelines.scope", 0usize).unwrap().checked(),
        Some(true)
    );

    // Switch back to gitlab and test RunForm branch dropdown toggle, outside click, and keyboard nav.
    cx.click(("pipelines.project", gitlab_idx));
    wait_until(cx, |cx| cx.find(("pipeline", 100u64)).is_some());
    cx.click("pipelines.run");
    wait_until(cx, |cx| {
        value(cx, "run.branch").as_deref() == Some("feature")
    });
    // Clicking the toggle chevron shows all branches immediately (not filtered on "feature").
    cx.click("run.branch.toggle");
    wait_until(cx, |cx| cx.find("run.branch.list").is_some());
    let listed: Vec<String> = (0usize..)
        .map_while(|i| label(cx, ("run.branch.item", i)))
        .collect();
    assert!(
        listed.iter().any(|b| b == "feature") && listed.iter().any(|b| b == "main"),
        "expected both feature and main without clearing field: {listed:?}"
    );
    // Clicking elsewhere dismisses the dropdown.
    cx.click("pipelines.note");
    assert!(cx.find("run.branch.list").is_none());

    // Toggling the chevron opens and closes cleanly.
    cx.click("run.branch.toggle");
    wait_until(cx, |cx| cx.find("run.branch.list").is_some());
    cx.click("run.branch.toggle");
    assert!(cx.find("run.branch.list").is_none());

    // Keyboard navigation (Down + Enter) picks a branch and closes the dropdown.
    cx.click("run.branch.toggle");
    wait_until(cx, |cx| cx.find("run.branch.list").is_some());
    let main_pos = (0usize..)
        .map_while(|i| label(cx, ("run.branch.item", i)))
        .position(|b| b == "main")
        .expect("main in run.branch.list");
    for _ in 0..=main_pos {
        cx.press("down");
    }
    cx.press("enter");
    assert_eq!(value(cx, "run.branch").as_deref(), Some("main"));
    assert!(cx.find("run.branch.list").is_none());
}

// Fails on Windows CI: see TECHDEBT.
#[cfg(unix)]
#[gpui_kit::test]
fn pipelines_run_prefers_configured_repo_and_reports_unconfigured_switch(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge_setup(cx, |sb, _, _| {
        let accounts = api::list_accounts(&sb.state).unwrap();
        let github = accounts.iter().find(|a| a.label == "Fake GitHub").unwrap();
        api::remove_account(&sb.state, &github.id).unwrap();
    });
    let cx = &mut app;
    show(cx, "github");
    pane_item(cx, "Pipelines");
    wait_until(cx, |cx| cx.find("pipelines.project.all").is_some());

    // In All projects mode, session_current() (github) has a setup problem, so Run… picks gitlab.
    cx.click("pipelines.project.all");
    wait_until(cx, |cx| cx.find(("pipeline", 100u64)).is_some());
    cx.click("pipelines.run");
    wait_until(cx, |cx| {
        value(cx, "run.project").as_deref() == Some("gitlab")
    });

    // Switching run.project to unconfigured github closes the form and surfaces the setup error.
    cx.click("run.project");
    let gh_item = (0usize..10)
        .map(|n| ("menu.item", n))
        .find(|&id| label(cx, id).as_deref() == Some("github"))
        .expect("github in run.project");
    cx.click(gh_item);
    wait_until(cx, |cx| {
        cx.find("run.form").is_none() && label(cx, "pipelines.note").is_some_and(|n| !n.is_empty())
    });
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

    pane_item(cx, "Merge requests");
    wait_until(cx, |cx| {
        label(cx, "mrs.repo").as_deref() == Some("gitlab")
            && label(cx, ("mr", 1u64)).is_some_and(|l| l.starts_with("!1 Add feature "))
    });

    // Switch MrList to github without changing Workspace::current().
    cx.click("mrs.repo");
    pick_menu_item(cx, "github");
    wait_until(cx, |cx| {
        label(cx, "mrs.repo").as_deref() == Some("github")
            && label(cx, ("mr", 1u64)).is_some_and(|l| l.starts_with("#1 Add feature "))
    });
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(gitlab.clone())
    );

    // Opening MR 1 while pinned to github opens github's PR with disambiguated tab id & title.
    cx.click(("mr", 1u64));
    let gh_tab = mr_tab_id(&github, 1);
    let gl_tab = mr_tab_id(&gitlab, 1);
    wait_until(cx, |cx| {
        label(cx, gh_tab.clone()).as_deref() == Some("github · !1 Add feature")
    });
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(gitlab.clone())
    );

    // Switch MrList to "All repos": both MR 1s render with repo chips and distinct element ids,
    // and already-watched github is not redundantly refetched.
    let gh_before_all = requested(&forge, "/ghe/api/graphql");
    cx.click("tool.MRs");
    cx.click("mrs.repo");
    pick_menu_item(cx, "All repos");
    wait_until(cx, |cx| {
        let a = label(cx, ("mr", 1u64));
        let b = label(cx, SharedString::from("mr.1.1"));
        let labels = [a, b];
        labels
            .iter()
            .any(|l| l.as_deref().is_some_and(|l| l.contains("[gitlab]")))
            && labels
                .iter()
                .any(|l| l.as_deref().is_some_and(|l| l.contains("[github]")))
    });
    assert_eq!(requested(&forge, "/ghe/api/graphql"), gh_before_all);
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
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
    let gl_row: ElementId = if label(cx, ("mr", 1u64))
        .as_deref()
        .is_some_and(|l| l.contains("[gitlab]"))
    {
        ("mr", 1u64).into()
    } else {
        SharedString::from("mr.1.1").into()
    };
    cx.click(gl_row);
    wait_until(cx, |cx| {
        label(cx, gl_tab.clone()).as_deref() == Some("gitlab · !1 Add feature")
            && label(cx, gh_tab.clone()).as_deref() == Some("github · !1 Add feature")
    });
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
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
    click_in(cx, ("pipeline", 100u64), "toggle");
    wait_until(cx, |cx| find_in(cx, ("job", 101u64), "open").is_some());
    click_in(cx, ("job", 101u64), "open");
    let gl_job = job_tab(&gitlab, host, "group/app");
    wait_until(cx, |cx| cx.find(gl_job.clone()).is_some());

    let github_idx = cx.workspace(|w, _| {
        w.session_repos()
            .iter()
            .position(|r| r.name == "github")
            .unwrap()
    });
    cx.click("bottom.Pipelines");
    cx.click(("pipelines.project", github_idx));
    wait_until(cx, |cx| cx.find(("pipeline", 200u64)).is_some());
    click_in(cx, ("pipeline", 200u64), "toggle");
    wait_until(cx, |cx| find_in(cx, ("job", 101u64), "open").is_some());
    click_in(cx, ("job", 101u64), "open");
    let gh_job = job_tab(&github, host, "owner/app");
    wait_until(cx, |cx| {
        cx.find(gl_job.clone()).is_some() && cx.find(gh_job.clone()).is_some()
    });
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(gitlab)
    );
}

#[gpui_kit::test]
fn mr_list_open_settings_targets_picked_repo_without_changing_current(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge_setup(cx, |sb, _, _| {
        let accounts = api::list_accounts(&sb.state).unwrap();
        let github = accounts.iter().find(|a| a.label == "Fake GitHub").unwrap();
        api::remove_account(&sb.state, &github.id).unwrap();
    });
    let cx = &mut app;
    show(cx, "gitlab");
    let gitlab = repo_path(cx, "gitlab");

    pane_item(cx, "Merge requests");
    wait_until(cx, |cx| cx.find("mrs.repo").is_some());
    cx.click("mrs.repo");
    pick_menu_item(cx, "github");
    wait_until(cx, |cx| cx.find("mrs.settings").is_some());
    cx.click("mrs.settings");
    wait_until(cx, |cx| cx.find("settings").is_some_and(|s| s.visible()));
    assert_eq!(
        cx.find("settings.project")
            .and_then(|e| e.label().map(String::from)),
        Some("Project · github".into())
    );
    wait_until(cx, |cx| {
        value(cx, ("settings.forgeAccount", 0usize)).as_deref() == Some("No account fits")
    });
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(gitlab)
    );
}

#[gpui_kit::test]
fn pipeline_badge_shows_worst_across_session_repos_and_opens_that_repo(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge_setup(cx, |_, _, seed| {
        // Current repo (gitlab) passes; other repo (github) failed.
        seed.projects[0].pipelines[0].status = Status::Success;
        seed.projects[1].pipelines[0].status = Status::Failed;
    });
    let cx = &mut app;
    show(cx, "gitlab");
    let gitlab = repo_path(cx, "gitlab");

    let desc = |cx: &mut VisualTestContext| {
        cx.find("pipeline.badge")
            .and_then(|e| e.description().map(String::from))
            .unwrap_or_default()
    };
    // Each repo's pipelines land on their own; the tooltip lists both once both have.
    wait_until(cx, |cx| {
        let d = desc(cx);
        d.contains("gitlab") && d.contains("github")
    });
    assert_eq!(label(cx, "pipeline.badge").as_deref(), Some("✕failed"));

    cx.click("pipeline.badge");
    settle(cx);
    assert!(on_screen(cx, "bottom.Pipelines"));
    wait_until(cx, |cx| {
        cx.find(("pipeline", 200u64)).is_some() && cx.find(("pipeline", 100u64)).is_none()
    });
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(gitlab)
    );
}

#[gpui_kit::test]
fn mr_create_targets_focused_view_repo_and_switches_repo_in_form(cx: &mut TestAppContext) {
    let (mut app, forge, _) = open_forge(cx);
    let cx = &mut app;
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

    // Focus MrList pinned to github while current repo stays gitlab.
    pane_item(cx, "Merge requests");
    wait_until(cx, |cx| cx.find("mrs.repo").is_some());
    cx.click("mrs.repo");
    pick_menu_item(cx, "github");
    wait_until(cx, |cx| label(cx, "mrs.repo").as_deref() == Some("github"));

    // Global `mr.create` resolves via focused view (`github`), not `Workspace::current()` (`gitlab`).
    assert!(cx.update(|w, cx| actions::run(w, cx, "mr.create")));
    wait_until(cx, |cx| {
        label(cx, "mr.from").as_deref() == Some("owner/app:topic into owner/app")
            && label(cx, "mr.repo").as_deref() == Some("github")
    });
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(gitlab.clone())
    );

    // Switch target repo in place inside the Create MR form to gitlab, then back to github.
    cx.click("mr.repo");
    pick_menu_item(cx, "gitlab");
    wait_until(cx, |cx| {
        label(cx, "mr.from").as_deref() == Some("group/app:topic into group/app")
            && value(cx, "mr.title").as_deref() == Some("gitlab topic")
    });
    cx.click("mr.repo");
    pick_menu_item(cx, "github");
    wait_until(cx, |cx| {
        label(cx, "mr.from").as_deref() == Some("owner/app:topic into owner/app")
            && value(cx, "mr.title").as_deref() == Some("github topic")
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
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(gitlab)
    );
}

#[gpui_kit::test]
fn mr_create_asks_checkout_from_all_repos_and_overview(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge(cx);
    let cx = &mut app;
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

    let pick_checkout = |cx: &mut VisualTestContext, name: &str| {
        wait_until(cx, |cx| {
            (0..4usize).any(|i| label(cx, ("palette.row", i)).as_deref() == Some(name))
        });
        assert!(cx.find("mr.form").is_none());
        let row = (0..4usize)
            .find(|&i| label(cx, ("palette.row", i)).as_deref() == Some(name))
            .expect("checkout row");
        cx.click(("palette.row", row));
    };

    // Pane '+' -> "Create merge request…" from Session Overview tab asks which checkout to use.
    pane_item(cx, "Create merge request…");
    pick_checkout(cx, "github");
    wait_until(cx, |cx| {
        label(cx, "mr.from").as_deref() == Some("owner/app:topic into owner/app")
            && label(cx, "mr.repo").as_deref() == Some("github")
    });
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(gitlab.clone())
    );
    cx.click("mr.cancel");
    wait_until(cx, |cx| cx.find("mr.form").is_none());

    // Focus MrList in "All repos" mode: mr.create asks which checkout to use.
    pane_item(cx, "Merge requests");
    wait_until(cx, |cx| cx.find("mrs.repo").is_some());
    cx.click("mrs.repo");
    pick_menu_item(cx, "All repos");
    wait_until(cx, |cx| {
        label(cx, "mrs.repo").as_deref() == Some("All repos")
    });
    assert!(cx.update(|w, cx| actions::run(w, cx, "mr.create")));
    pick_checkout(cx, "github");
    wait_until(cx, |cx| {
        label(cx, "mr.from").as_deref() == Some("owner/app:topic into owner/app")
            && label(cx, "mr.repo").as_deref() == Some("github")
    });
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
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
        label(cx, "mr.from").as_deref() == Some("owner/app:topic into owner/app")
            && label(cx, "mr.repo").as_deref() == Some("github")
    });
    assert_eq!(
        cx.workspace(|w, _| w.current().map(String::from)),
        Some(gitlab)
    );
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

    pane_item(cx, "Merge requests");
    compact_large_text(cx);
    assert!(cx.update(|w, cx| actions::run(w, cx, "mr.create")));
    wait_until(cx, |cx| cx.find("mr.form").is_some());
    assert!(cx.find("overlay.panel").is_some());
    assert_reachable(cx, "mr.cancel");
    assert_reachable(cx, "mr.submit");

    // Mod+Enter triggers Layer::primary to submit the MR form.
    cx.press("secondary-enter");
    wait_until(cx, |cx| shown_mr(cx) == Some(2));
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
    wait_until(cx, |cx| cx.find("merge.submit").is_some());
    assert_reachable(cx, "merge.submit");
    assert_reachable(cx, "mr.approve");
    assert_reachable(cx, "mr.set_draft");
    assert_reachable(cx, "mr.close");
    assert_reachable(cx, "mr.refresh");

    // GitHub PR with a pending inline review keeps merge and review actions reachable.
    cx.press("secondary-w");
    open_mr(cx, "github");
    wait_until(cx, |cx| cx.find("mr.review.submit").is_some());
    assert_reachable(cx, "merge.submit");
    assert_reachable(cx, "mr.approve");
    assert_reachable(cx, "mr.review.discard");
    assert_reachable(cx, "mr.review.submit");
    assert_reachable(cx, "mr.set_draft");
    assert_reachable(cx, "mr.close");
    let body_h = cx.find("overlay.sheet.body").unwrap().bounds().size.height;
    assert!(
        body_h > px(20.),
        "mr.overview body retains scroll space: {body_h:?}"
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
fn mrs_and_pipelines_screens_open_on_leader_move_act_and_open_tabs(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge(cx);
    let cx = &mut app;
    show(cx, "gitlab");

    // Leader M opens Merge Requests screen, holds Interest so MRs load, j/k/Ctrl+N/P move, Enter opens MR.
    cx.press("secondary-shift-space");
    cx.press("m");
    assert!(
        cx.find("mrs.screen").is_some(),
        "Leader M must open mrs.screen"
    );
    wait_until(cx, |cx| cx.find(("mrs.screen.row", 1usize)).is_some());
    assert_eq!(
        cx.find(("mrs.screen.row", 0usize)).unwrap().selected(),
        Some(true)
    );
    cx.press("j");
    assert_eq!(
        cx.find(("mrs.screen.row", 1usize)).unwrap().selected(),
        Some(true)
    );
    cx.press("ctrl-p");
    assert_eq!(
        cx.find(("mrs.screen.row", 0usize)).unwrap().selected(),
        Some(true)
    );
    cx.press("enter");
    assert!(cx.find("mrs.screen").is_none());
    wait_until(cx, |cx| cx.find("mr.approve").is_some());

    // Leader M + Shift+Enter opens the Merge Requests dock app tab.
    cx.press("secondary-shift-space");
    cx.press("m");
    wait_until(cx, |cx| cx.find("mrs.screen").is_some());
    cx.press("shift-enter");
    assert!(cx.find("mrs.screen").is_none());
    assert!(on_screen(cx, "tool.MRs"));

    // Leader G opens Pipelines screen, holds Interest so pipelines load, moves and drills into jobs.
    cx.press("secondary-shift-space");
    cx.press("g");
    wait_until(cx, |cx| cx.find(("pipelines.screen.row", 0usize)).is_some());
    cx.press("ctrl-n");
    cx.press("ctrl-p");
    cx.press("right");
    wait_until(cx, |cx| cx.find(("pipelines.jobs.row", 0usize)).is_some());
    cx.press("enter");
    assert!(cx.find("pipelines.jobs").is_none());
    wait_until(cx, |cx| {
        matches!(
            cx.workspace(|w, _| w.shown().cloned()),
            Some(Doc::Job { .. })
        )
    });

    // Leader G + Shift+Enter opens the Pipelines dock app tab.
    cx.press("secondary-shift-space");
    cx.press("g");
    wait_until(cx, |cx| cx.find("pipelines.screen").is_some());
    cx.press("shift-enter");
    assert!(cx.find("pipelines.screen").is_none());
    assert!(on_screen(cx, "bottom.Pipelines"));
}

#[gpui_kit::test]
fn pipelines_projects_collapse_fold_empty_and_rows_inline_single_job_stages(
    cx: &mut TestAppContext,
) {
    use detached_forge_fake::Job as FakeJob;
    use gpui_kit::base::test_support::texts;

    let (mut app, _forge, _seed) = open_forge_setup(cx, |_, _, seed| {
        // GitLab pipeline 100: distinct single-job (verify/lint), multi-job (deploy), and matching
        // single-job without duration (build/build, Pending).
        seed.projects[0].pipelines[0].jobs = vec![
            FakeJob {
                id: 101,
                name: "lint".into(),
                stage: "verify".into(),
                status: Status::Success,
                log: String::new(),
            },
            FakeJob {
                id: 102,
                name: "staging".into(),
                stage: "deploy".into(),
                status: Status::Success,
                log: String::new(),
            },
            FakeJob {
                id: 103,
                name: "prod".into(),
                stage: "deploy".into(),
                status: Status::Manual,
                log: String::new(),
            },
            FakeJob {
                id: 104,
                name: "build".into(),
                stage: "build".into(),
                status: Status::Pending,
                log: String::new(),
            },
        ];
        // GitHub has zero pipelines so it folds behind the empty-projects toggle.
        seed.projects[1].pipelines.clear();
    });
    let cx = &mut app;
    show(cx, "gitlab");
    let gitlab_idx = cx.workspace(|w, _| {
        w.session_repos()
            .iter()
            .position(|r| r.name == "gitlab")
            .unwrap()
    });
    let github_idx = cx.workspace(|w, _| {
        w.session_repos()
            .iter()
            .position(|r| r.name == "github")
            .unwrap()
    });

    pane_item(cx, "Pipelines");
    wait_until(cx, |cx| {
        cx.find("pipelines.projects").is_some()
            && cx.find("pipelines.projects.empty").is_some()
            && cx.find(("pipeline", 100u64)).is_some()
    });

    assert!(cx.find("grip.pipelines.projects").is_some());
    let proj_b = cx.find(("pipelines.project", gitlab_idx)).unwrap().bounds();
    assert!(
        proj_b.size.height <= px(32.),
        "project row must be one line: {proj_b:?}"
    );
    assert!(cx.find(("pipelines.project", github_idx)).is_none());
    cx.click("pipelines.projects.empty");
    assert!(cx.find(("pipelines.project", github_idx)).is_some());

    cx.update(|w, cx| w.hover(("pipelines.project", gitlab_idx), cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(texts(w).iter().any(|t| {
            t.visible() && t.path().contains(&"tooltip-popup".into()) && t.text().contains("Passed")
        }));
    });

    assert_eq!(
        cx.find("pipelines.projects.toggle").unwrap().role(),
        Some(gpui_kit::Role::Button)
    );
    assert!(cx.find("pipelines.repo").is_none());
    cx.update(|w, cx| w.hover("pipelines.projects.toggle", cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(texts(w).iter().any(|t| {
            t.visible() && t.path().contains(&"tooltip-popup".into()) && t.text() == "Hide projects"
        }));
    });
    cx.click("pipelines.projects.toggle");
    assert!(cx.find("pipelines.projects").is_none());
    assert!(cx.find("pipelines.repo").is_some());
    cx.click("pipelines.projects.toggle");
    assert!(cx.find("pipelines.projects").is_some());
    assert!(cx.find("pipelines.repo").is_none());

    let pipe_b = cx.find(("pipeline", 100u64)).unwrap().bounds();
    assert!(
        pipe_b.size.height <= px(36.),
        "pipeline row must be one line: {pipe_b:?}"
    );
    let sha = label(cx, ("pipeline", 100u64)).unwrap();
    cx.update(|w, cx| w.within(("pipeline", 100u64)).hover("toggle", cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(texts(w).iter().any(|t| {
            t.visible()
                && t.path().contains(&"tooltip-popup".into())
                && t.text().contains("Passed")
                && t.text().contains("#100")
        }));
    });
    assert!(sha.contains("Passed"));

    click_in(cx, ("pipeline", 100u64), "toggle");
    wait_until(cx, |cx| cx.find(("job", 104u64)).is_some());
    let s0 = find_in(cx, ("jobs", 100u64), ("stage", 0usize))
        .unwrap()
        .bounds();
    let j101 = find_in(cx, ("jobs", 100u64), ("job", 101u64))
        .unwrap()
        .bounds();
    assert!(
        s0.top() >= j101.top() - px(1.) && s0.bottom() <= j101.bottom() + px(1.),
        "single-job stage must sit inline inside its job row: stage={s0:?} job={j101:?}"
    );
    let s1 = find_in(cx, ("jobs", 100u64), ("stage", 1usize))
        .unwrap()
        .bounds();
    let j102 = find_in(cx, ("jobs", 100u64), ("job", 102u64))
        .unwrap()
        .bounds();
    assert!(
        s1.bottom() <= j102.top() + px(1.),
        "multi-job stage keeps its header above jobs: stage={s1:?} job={j102:?}"
    );
    assert!(
        find_in(cx, ("jobs", 100u64), ("stage", 2usize)).is_none(),
        "matching single-job stage must suppress duplicate prefix"
    );

    cx.update(|w, cx| w.within(("job", 101u64)).hover("open", cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(texts(w).iter().any(|t| {
            t.visible()
                && t.path().contains(&"tooltip-popup".into())
                && t.text() == "verify / lint · success · 1m 00s"
        }));
    });
    cx.update(|w, cx| w.within(("job", 104u64)).hover("open", cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(texts(w).iter().any(|t| {
            t.visible()
                && t.path().contains(&"tooltip-popup".into())
                && t.text() == "build · pending"
        }));
    });

    cx.press("secondary-shift-space");
    cx.press("g");
    wait_until(cx, |cx| cx.find(("pipelines.screen.job", 104u64)).is_some());
    assert!(cx.find(("pipelines.screen.stage", 0usize)).is_none());
    assert!(cx.find(("pipelines.screen.stage", 2usize)).is_none());
    let screen_stage = cx.find(("pipelines.screen.stage", 1usize)).unwrap();
    let screen_j102 = cx.find(("pipelines.screen.job", 102u64)).unwrap().bounds();
    assert_eq!(screen_stage.label(), Some("deploy"));
    assert!(screen_stage.bounds().bottom() <= screen_j102.top() + px(1.));
    assert_eq!(
        label(cx, ("pipelines.screen.job", 101u64)).as_deref(),
        Some("verify / lint · success")
    );
    assert_eq!(
        label(cx, ("pipelines.screen.job", 104u64)).as_deref(),
        Some("build · pending")
    );
    cx.update(|w, cx| w.hover(("pipelines.screen.job", 101u64), cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(texts(w).iter().any(|t| {
            t.visible()
                && t.path().contains(&"tooltip-popup".into())
                && t.text() == "verify / lint · success"
        }));
    });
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

    let bar = cx.find("mrs.toolbar").unwrap().bounds();
    let first = cx.find("mrs.repo").unwrap().bounds();
    for id in ["mrs.repo", "mrs.search", "mrs.filter", "mrs.refresh"] {
        let b = cx.find(id).unwrap().bounds();
        assert!(
            b.top() >= bar.top() - px(1.)
                && b.bottom() <= bar.bottom() + px(1.)
                && (b.center().y - first.center().y).abs() <= px(2.),
            "{id} must sit on one row in mrs.toolbar: item={b:?} first={first:?} bar={bar:?}"
        );
    }

    let row_b = cx.find(("mr", 18u64)).unwrap().bounds();
    assert!(
        row_b.size.height <= px(36.),
        "MR row must be one line: {row_b:?}"
    );
    assert_eq!(
        label_in(cx, ("mr", 18u64), "pipeline").as_deref(),
        Some("CI success")
    );
    cx.update(|w, cx| w.hover(("mr", 18u64), cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(texts(w).iter().any(|t| {
            t.visible()
                && t.path().contains(&"tooltip-popup".into())
                && t.text().contains("feature → main")
                && t.text().contains("CI success")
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
fn mr_overview_hides_empty_description_and_activity_and_inlines_merge_target(
    cx: &mut TestAppContext,
) {
    let (mut app, forge, _seed) = open_forge_setup(cx, |_, _, seed| {
        seed.projects[0].mrs[0].description = String::new();
    });
    let cx = &mut app;
    open_mr(cx, "gitlab");

    assert!(
        cx.find("mr.description").is_none(),
        "empty MR description must not render a box"
    );
    assert!(
        cx.find("mr.activity").is_none(),
        "empty activity section must stay hidden"
    );
    let meta = label(cx, "mr.meta").unwrap();
    assert!(
        meta.contains(" → ") && !meta.contains("wants to merge"),
        "{meta}"
    );
    assert_eq!(label(cx, "mr.open").as_deref(), Some("Open in browser"));
    assert_eq!(
        cx.find("mr.open").unwrap().role(),
        Some(gpui_kit::Role::Button)
    );
    cx.update(|w, cx| w.hover("mr.open", cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(gpui_kit::base::test_support::texts(w).iter().any(|t| {
            t.visible()
                && t.path().contains(&"tooltip-popup".into())
                && t.text() == "Open in browser"
        }));
    });

    let status_b = cx.find("merge.status").unwrap().bounds();
    let target_b = cx.find("merge.target").unwrap().bounds();
    assert!(
        (status_b.center().y - target_b.center().y).abs() <= px(2.),
        "merge.target must sit inline with merge.status: status={status_b:?} target={target_b:?}"
    );
    let target = label(cx, "merge.target").unwrap();
    assert!(
        !target.contains("→"),
        "merge.target must not repeat branches: {target}"
    );

    click_in(cx, "mr.comment", "thread.text");
    cx.input("First note");
    click_in(cx, "mr.comment", "thread.send");
    let notes = format!("{GL_MR}/notes");
    wait_until(cx, |_| {
        sent(&forge, "POST", &notes, json!({ "body": "First note" }))
    });
    wait_until(cx, |cx| cx.find("mr.activity").is_some());
}

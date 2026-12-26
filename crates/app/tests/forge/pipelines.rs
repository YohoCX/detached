//! Pipeline list, run/dispatch, polling, badges, project column, and job log tests.

use super::*;

fn desc(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id)?.description().map(String::from)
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

    cx.click(job);
    wait_until(cx, |cx| label(cx, "job.name").as_deref() == Some("build"));
    cx.press("escape");
    click_action(cx, job, "retry");
    wait_until(cx, |_| {
        wrote(&forge, &format!("{api}/jobs/101/retry"), None)
    });
    wait_until(cx, |cx| ready_in(cx, job, "cancel"));

    cx.click("pipelines.run");
    wait_until(cx, |cx| {
        label(cx, "run.branch").as_deref() == Some("feature")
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
        desc(cx, fresh).is_some_and(|d| d.contains(" api · "))
    });
    assert!(
        top(cx, fresh) < top(cx, row),
        "the new pipeline is listed first"
    );
    click_action(cx, fresh, "cancel");
    wait_until(cx, |_| {
        wrote(&forge, &format!("{api}/pipelines/1001/cancel"), None)
    });
    wait_until(cx, |cx| ready_in(cx, fresh, "retry"));
    click_action(cx, fresh, "retry");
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
    assert_eq!(stage.as_deref(), Some("CI"));
    assert!(find_in(cx, row, "retry").is_some());
    assert!(find_in(cx, row, "retry-failed").is_none());
    assert!(find_in(cx, job, "cancel").is_none());

    click_action(cx, job, "retry");
    wait_until(cx, |_| {
        wrote(&forge, &format!("{api}/jobs/201/rerun"), None)
    });
    wait_until(cx, |cx| {
        label_in(cx, job, "status").as_deref() == Some("Waiting")
    });

    cx.click("pipelines.run");
    wait_until(cx, |cx| value(cx, "run.workflow").as_deref() == Some("CI"));
    assert_eq!(label(cx, "run.branch").as_deref(), Some("feature"));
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
        desc(cx, fresh).is_some_and(|d| d.contains(" workflow_dispatch · "))
    });
    click_action(cx, fresh, "cancel");
    wait_until(cx, |_| {
        wrote(&forge, &format!("{api}/runs/1001/cancel"), None)
    });
    wait_until(cx, |cx| ready_in(cx, fresh, "retry"));
    click_action(cx, fresh, "retry");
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
    wait_until(cx, |cx| {
        label(cx, "pipelines.setup").as_deref() == Some("Connect GitLab or GitHub to see pipelines")
    });
    assert_eq!(label(cx, "forge.connect").as_deref(), Some("Connect…"));
    assert!(tab_state(cx, "bottom.Pipelines").is_none());
    assert!(tab_state(cx, "doc.session-overview").is_none());
    cx.click("forge.connect");
    wait_until(cx, |cx| {
        cx.find("settings.accounts").is_some_and(|a| a.visible())
    });
}

#[gpui_kit::test]
fn a_repo_off_any_forge_says_so_as_mrs_do_and_creating_one_hints_at_it(cx: &mut TestAppContext) {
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
    assert!(
        cx.find("pipelines.run").is_none(),
        "there is nothing to run"
    );
    assert!(cx.find("pipelines.note").is_none());

    let upstream = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| Repo::current(cx)?.status()?.upstream.clone())
    };
    wait_until(cx, |cx| upstream(cx).is_some());
    assert!(cx.update(|w, cx| actions::run(w, cx, "mr.create")));
    let hinted = |cx: &mut VisualTestContext| said(cx).as_deref() == Some(off);
    wait_until_or(cx, hinted, |cx| {
        let repo = cx.update(|_, cx| detached_app::dock::active_repo(cx));
        format!("{:?} in {repo:?}, not {off:?}", said(cx))
    });
    assert!(!cx.activity(|s, _| s.message().as_ref().unwrap().error));
    open_tab(cx, "tool.MRs");
    wait_until(cx, |cx| label(cx, "mrs.setup").as_deref() == Some(off));
    assert!(cx.find("mrs.create").is_none());
}

#[gpui_kit::test]
fn pipeline_run_opens_the_panel_with_the_form(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge(cx);
    let cx = &mut app;
    enter_room(cx, "main");
    show(cx, "gitlab");
    act(cx, "pipeline.run");
    pick_checkout(cx, "gitlab");
    settle(cx);
    assert!(on_screen(cx, "bottom.Pipelines"));
    wait_until(cx, |cx| {
        label(cx, "run.branch").as_deref() == Some("feature")
    });
    cx.click("run.cancel");
    assert!(cx.find("run.branch").is_none());
}

#[gpui_kit::test]
fn the_branch_of_a_run_is_picked_while_pipelines_float_over_the_mission(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge(cx);
    let cx = &mut app;
    open_all(cx);
    cx.leader("g");
    assert!(cx.update(|w, cx| pages::is_floating(w, cx)));
    wait_until(cx, |cx| ready(cx, "pipelines.run"));
    cx.click("pipelines.run");
    wait_until(cx, |cx| label(cx, "run.branch").is_some());
    cx.click("run.branch");
    pick_branch(cx, "main");
    assert_eq!(label(cx, "run.branch").as_deref(), Some("main"));
}

#[gpui_kit::test]
fn pipelines_of_the_whole_workspace_show_while_the_mission_has_no_repository(
    cx: &mut TestAppContext,
) {
    let mut mission = String::new();
    let (mut app, _forge, _) = open_forge_setup(cx, |sb, _, _| {
        let made = detached_core::sessions::new_mission(&sb.state, None).unwrap();
        mission = made.1.id;
    });
    let cx = &mut app;
    enter_room(cx, &mission);
    act(cx, "panel.pipelines");
    wait_until(cx, |cx| cx.find(("pipeline", 100u64)).is_some());
    assert_eq!(label(cx, "pipelines.repo").as_deref(), Some("All repos"));
}

#[gpui_kit::test]
fn pipeline_run_on_the_page_is_for_the_project_picked_there(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge(cx);
    let cx = &mut app;
    show(cx, "gitlab");
    act(cx, "panel.pipelines");
    wait_until(cx, |cx| cx.find("pipelines.repo").is_some());
    let form_of_github = |cx: &mut VisualTestContext| {
        wait_until(cx, |cx| {
            value(cx, "run.project").as_deref() == Some("github")
        });
        assert!(cx.update(|w, cx| pages::is_open(pages::PIPELINES, w, cx)));
        cx.click("run.cancel");
    };

    pick_repo(cx, "pipelines.repo", "github");
    act(cx, "pipeline.run");
    form_of_github(cx);

    pick_repo(cx, "pipelines.repo", "All repos");
    act(cx, "pipeline.run");
    pick_checkout(cx, "github");
    form_of_github(cx);
}

#[gpui_kit::test]
fn the_keyboard_walks_the_runs_and_the_jobs_of_an_open_one(cx: &mut TestAppContext) {
    use detached_forge_fake::Job as FakeJob;

    let (mut app, forge, _) = open_forge_setup(cx, |_, _, seed| {
        let runs = &mut seed.projects[0].pipelines;
        let sha = runs[0].sha.clone();
        let job = |id| FakeJob {
            id,
            name: format!("test {id}"),
            stage: "test".into(),
            status: Status::Success,
            log: "done\n".into(),
        };
        runs.push(Pipeline {
            id: 50,
            r#ref: "feature".into(),
            sha,
            status: Status::Success,
            jobs: (51..100).map(job).collect(),
            source: None,
        });
    });
    let cx = &mut app;
    let in_view = |cx: &mut VisualTestContext, id: (&'static str, u64)| {
        cx.find(id).is_some_and(|e| e.visible())
    };
    show(cx, "gitlab");
    act(cx, "panel.pipelines");
    wait_until(cx, |cx| cx.find(("pipeline", 50u64)).is_some());

    // Enter unfolds the last run, the arrows go on into its jobs.
    cx.press("end");
    cx.press("enter");
    wait_until(cx, |cx| cx.find(("job", 51u64)).is_some());
    cx.press("end");
    settle(cx);
    assert!(in_view(cx, ("job", 99u64)));
    assert!(!in_view(cx, ("pipeline", 50u64)));
    cx.press("up");
    cx.press("enter");
    wait_until(cx, |cx| find_in(cx, "page.over", "job.header").is_some());

    // Back at the first run, which Enter folds again.
    cx.press("escape");
    cx.press("home");
    settle(cx);
    assert!(in_view(cx, ("pipeline", 100u64)));
    cx.press("enter");
    wait_until(cx, |cx| cx.find(("job", 101u64)).is_some());
    cx.press("enter");
    assert!(cx.find(("job", 101u64)).is_none());

    let before = requested(&forge, "/gitlab/api/v4/projects/group/app/pipelines");
    cx.press("r");
    wait_until(cx, |_| {
        requested(&forge, "/gitlab/api/v4/projects/group/app/pipelines") > before
    });
    cx.press("n");
    wait_until(cx, |cx| cx.find("run.form").is_some());

    // In a field they are letters.
    cx.click("run.add");
    cx.click(("run.key", 0usize));
    cx.press("n");
    cx.press("r");
    assert_eq!(value(cx, ("run.key", 0usize)).as_deref(), Some("nr"));
}

#[gpui_kit::test]
fn a_running_pipeline_polls_every_5_s_while_shown(cx: &mut TestAppContext) {
    let (mut app, forge, mut seed) = open_forge_setup(cx, |_, _, seed| {
        seed.projects[0].pipelines[0].status = Status::Running;
    });
    let cx = &mut app;
    show(cx, "gitlab");
    open_tab(cx, "bottom.Pipelines");
    let shows = |cx: &mut VisualTestContext, status: &str| {
        label_in(cx, ("pipeline", 100u64), "status").as_deref() == Some(status)
    };
    wait_until(cx, |cx| shows(cx, "Running"));
    let count = || requested(&forge, "/gitlab/api/v4/projects/group/app/pipelines");
    assert_eq!(count(), 1);
    let state = |cx: &mut VisualTestContext| tab_state(cx, "doc.session-overview");
    wait_until(cx, |cx| {
        state(cx).is_some_and(|s| s.contains("#100: running"))
    });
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
        shows(cx, "Failed") && state(cx).is_some_and(|s| s.contains("#100: failed"))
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
    cx.click(job);
    let seeded = "built <img src=x onerror=alert(1)>";
    wait_until(cx, |cx| label(cx, line(0)).as_deref() == Some(seeded));
    assert_eq!(label(cx, "job.at").as_deref(), Some("group/app #101"));
    let built = find_in(cx, line(0), 0usize).unwrap();
    assert_eq!(
        (built.label(), built.description()),
        (Some("built"), Some("ansi-2"))
    );
    assert!(cx.find("job.following").is_none());

    act(cx, "panel.pipelines");
    click_action(cx, job, "retry");
    wait_until(cx, |cx| ready_in(cx, job, "cancel"));
    let trace = "/gitlab/api/v4/projects/group/app/jobs/101/trace";
    let n = requested(&forge, trace);
    cx.click(job);
    let empty = label_in(cx, "page.over", "job.empty");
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
    wait_until(cx, |cx| {
        label_in(cx, "page.over", line(0)).as_deref() == Some("step one")
    });
    assert_eq!(
        label_in(cx, "page.over", "job.following").as_deref(),
        Some("Following live output…")
    );
    forge.append(gitlab, app, 101, "step two\n", Some(Status::Success));
    cx.executor().advance_clock(Duration::from_secs(3));
    wait_until(cx, |cx| {
        label_in(cx, "page.over", line(1)).as_deref() == Some("step two")
    });
    wait_until(cx, |cx| find_in(cx, "page.over", "job.following").is_none());
}

#[gpui_kit::test]
fn github_job_log_via_the_blob_redirect_and_steps_while_running(cx: &mut TestAppContext) {
    let (mut app, forge, _) = open_forge(cx);
    let cx = &mut app;
    show(cx, "github");
    open_pipeline(cx, 200);
    let job = ("job", 201u64);
    cx.click(job);
    let seeded = "built <img src=x onerror=alert(1)>";
    wait_until(cx, |cx| label(cx, line(0)).as_deref() == Some(seeded));
    let logs = "/ghe/api/v3/repos/owner/app/actions/jobs/201/logs";
    assert_eq!(requested(&forge, logs), 1);

    act(cx, "panel.pipelines");
    click_action(cx, job, "retry");
    wait_until(cx, |cx| {
        label_in(cx, job, "status").as_deref() == Some("Waiting")
    });
    let refresh = "/ghe/api/v3/repos/owner/app/actions/runs/200/jobs";
    let n = requested(&forge, refresh);
    cx.click(job);
    let note = "GitHub serves the log once the job has finished.";
    assert_eq!(
        label_in(cx, "page.over", "job.steps").as_deref(),
        Some(note)
    );
    let step = ("step", 0usize);
    assert_eq!(label_in(cx, "page.over", step).as_deref(), Some("Run"));
    assert_eq!(label_in(cx, step, "status").as_deref(), Some("Waiting"));
    click_in(cx, "page.over", "job.open");
    let url = format!("{}/ghe/owner/app/actions/runs/200/job/201", forge.url());
    assert_eq!(cx.opened_url(), Some(url));
    // The poll waits from the status read after each chunk.
    wait_until(cx, |_| requested(&forge, refresh) > n);
    settle(cx);

    let done = Some(Status::Success);
    forge.append(Kind::Ghe, "owner/app", 201, "rerun done\n", done);
    cx.executor().advance_clock(Duration::from_secs(5));
    wait_until(cx, |cx| {
        label_in(cx, "page.over", line(0)).as_deref() == Some("rerun done")
    });
    assert!(find_in(cx, "page.over", "job.steps").is_none());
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
    cx.click(("job", 101u64));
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
fn the_log_of_a_failed_job_shows_only_what_failed(cx: &mut TestAppContext) {
    let (mut app, forge, mut seed) = open_forge(cx);
    let cx = &mut app;
    let job = &mut seed.projects[0].pipelines[0].jobs[0];
    job.log = "building\nok 1; 0 failed\nerror: no such file\n  --> src/a.rs:3\nbye\n".into();
    job.status = Status::Failed;
    forge.reset(seed);
    show(cx, "gitlab");
    open_pipeline(cx, 100);
    cx.click(("job", 101u64));
    wait_until(cx, |cx| cx.find("job.failures").is_some());
    let shown = |cx: &mut VisualTestContext| {
        let lines = (0..5).filter(|i| cx.find(line(*i)).is_some());
        lines.collect::<Vec<_>>()
    };
    wait_until(cx, |cx| shown(cx) == [0, 1, 2, 3, 4]);

    cx.click("job.failures");
    assert_eq!(shown(cx), [2, 3]);
    cx.click("job.failures");
    assert_eq!(shown(cx), [0, 1, 2, 3, 4]);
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
    cx.click(("job", 101u64));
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
    let gitlab_path = cx.workspace(|w, cx| w.view(cx).current().unwrap().to_string());

    act(cx, "panel.pipelines");
    wait_until(cx, |cx| {
        label(cx, "pipelines.repo").as_deref() == Some("gitlab")
            && label_in(cx, ("pipeline", 100u64), "status").as_deref() == Some("Passed")
    });

    // Commit subject from local git shows in row 100, and manual job button appears without expanding.
    wait_until(cx, |cx| {
        row_texts(cx, ("pipeline", 100u64))
            .iter()
            .any(|t| t == "feature work")
            && ready_in(cx, ("pipeline", 100u64), ("pipeline.play", 102u64))
    });
    assert!(cx.find(("job", 102u64)).is_none(), "not expanded");
    click_action(cx, ("pipeline", 100u64), ("pipeline.play", 102u64));
    wait_until(cx, |_| {
        wrote(
            &forge,
            "/gitlab/api/v4/projects/group/app/jobs/102/play",
            None,
        )
    });

    // Pick github in the repo menu: shows github's pipeline without changing current repo.
    cx.click("pipelines.repo");
    pick_menu_item(cx, "github");
    wait_until(cx, |cx| label(cx, ("pipeline", 200u64)).is_some());
    assert!(cx.find(("pipeline", 100u64)).is_none());
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(gitlab_path.clone())
    );

    // Run… on the picked non-current repo dispatches github's workflow without changing current repo.
    cx.click("pipelines.run");
    wait_until(cx, |cx| {
        value(cx, "run.workflow").as_deref() == Some("CI")
            && label(cx, "run.branch").as_deref() == Some("feature")
    });
    cx.click("run.start");
    wait_until(cx, |_| {
        wrote(
            &forge,
            "/ghe/api/v3/repos/owner/app/actions/workflows/1/dispatches",
            Some(json!({ "ref": "feature", "inputs": {} })),
        )
    });
    wait_until(cx, |cx| cx.find("run.form").is_none());
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(gitlab_path.clone())
    );

    // "All repos" merges both repos with repo prefixes, and row actions hit the row's repo.
    cx.click("pipelines.repo");
    pick_menu_item(cx, "All repos");
    wait_until(cx, |cx| {
        label(cx, ("pipeline", 100u64)).as_deref() == Some("gitlab · feature")
            && label(cx, ("pipeline", 200u64)).as_deref() == Some("github · feature")
    });
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(gitlab_path.clone())
    );

    // Status filter: Running shows 200 only, Failed shows neither on current branch, All restores both.
    click_in(cx, "pipelines.status", ("option", 1usize));
    assert!(cx.find(("pipeline", 200u64)).is_some());
    assert!(cx.find(("pipeline", 100u64)).is_none());
    click_in(cx, "pipelines.status", ("option", 2usize));
    assert!(cx.find(("pipeline", 200u64)).is_none());
    assert!(cx.find(("pipeline", 100u64)).is_none());
    click_in(cx, "pipelines.status", ("option", 0usize));
    assert!(cx.find(("pipeline", 100u64)).is_some());
    assert!(cx.find(("pipeline", 200u64)).is_some());

    // Cancel github's running pipeline from All repos -> hits github's API, current stays gitlab.
    click_action(cx, ("pipeline", 200u64), "cancel");
    wait_until(cx, |_| {
        wrote(
            &forge,
            "/ghe/api/v3/repos/owner/app/actions/runs/200/cancel",
            None,
        )
    });
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(gitlab_path.clone())
    );

    // Pick gitlab and test branch filter (All branches + pick specific branch "main").
    cx.click("pipelines.repo");
    pick_menu_item(cx, "gitlab");
    cx.click("pipelines.branch");
    pick_branch(cx, "All branches");
    wait_until(cx, |cx| {
        cx.find(("pipeline", 100u64)).is_some() && cx.find(("pipeline", 150u64)).is_some()
    });
    cx.click("pipelines.branch");
    pick_branch(cx, "main");
    wait_until(cx, |cx| {
        cx.find(("pipeline", 150u64)).is_some() && cx.find(("pipeline", 100u64)).is_none()
    });
    cx.click("pipelines.branch");
    pick_branch(cx, "Current branch");
    wait_until(cx, |cx| {
        cx.find(("pipeline", 100u64)).is_some() && cx.find(("pipeline", 150u64)).is_none()
    });

    // Run… sheet: switch repo to github, then back to gitlab, pick branch from searchable list,
    // submit variable, and verify only the KEY (never the value) is prefilled next time.
    cx.click("pipelines.run");
    wait_until(cx, |cx| {
        label(cx, "run.branch").as_deref() == Some("feature")
    });
    choose(cx, "run.project", "github");
    wait_until(cx, |cx| value(cx, "run.workflow").as_deref() == Some("CI"));
    choose(cx, "run.project", "gitlab");
    wait_until(cx, |cx| {
        cx.find("run.workflow").is_none() && label(cx, "run.branch").as_deref() == Some("feature")
    });
    cx.click("run.branch");
    cx.input("ma");
    wait_until(cx, |cx| {
        branches_offered(cx).first().is_some_and(|b| b == "main")
    });
    cx.click(("branch.pick.row", 0usize));
    assert_eq!(label(cx, "run.branch").as_deref(), Some("main"));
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
        cx.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(gitlab_path)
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

    act(cx, "panel.pipelines");
    wait_until(cx, |cx| {
        label_in(cx, ("pipeline", 100u64), "status").as_deref() == Some("Running")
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

    // Pick a specific branch, then verify switching repos resets it back to Current.
    cx.click("pipelines.branch");
    pick_branch(cx, "main");
    wait_until(cx, |cx| {
        cx.find(("pipeline", 150u64)).is_some() && cx.find(("pipeline", 100u64)).is_none()
    });
    assert_eq!(label(cx, "pipelines.branch").as_deref(), Some("main"));

    cx.click("pipelines.repo");
    pick_menu_item(cx, "github");
    wait_until(cx, |cx| cx.find(("pipeline", 200u64)).is_some());
    assert_eq!(
        label(cx, "pipelines.branch").as_deref(),
        Some("Current branch")
    );

    // Switch back to gitlab and test RunForm branch dropdown toggle, outside click, and keyboard nav.
    cx.click("pipelines.repo");
    pick_menu_item(cx, "gitlab");
    wait_until(cx, |cx| cx.find(("pipeline", 100u64)).is_some());
    cx.click("pipelines.run");
    wait_until(cx, |cx| {
        label(cx, "run.branch").as_deref() == Some("feature")
    });
    // Every branch is offered, whatever the form has now.
    cx.click("run.branch");
    wait_until(cx, |cx| branches_offered(cx).len() >= 2);
    let offered = branches_offered(cx);
    assert!(
        offered.iter().any(|b| b == "feature") && offered.iter().any(|b| b == "main"),
        "{offered:?}"
    );

    // Escape leaves the form as it was.
    cx.press("escape");
    assert!(cx.find("branch.pick").is_none());
    assert_eq!(label(cx, "run.branch").as_deref(), Some("feature"));

    // The list opens at the branch of the form; an arrow and Enter pick another.
    let at = |name: &str| offered.iter().position(|b| b == name).unwrap();
    let (from, to) = (at("feature"), at("main"));
    cx.click("run.branch");
    wait_until(cx, |cx| branches_offered(cx) == offered);
    for _ in 0..from.abs_diff(to) {
        cx.press(if from < to { "down" } else { "up" });
    }
    cx.press("enter");
    assert!(cx.find("branch.pick").is_none());
    assert_eq!(label(cx, "run.branch").as_deref(), Some("main"));

    // A tag is not in the list, but can be typed.
    cx.click("run.branch");
    cx.input("v1.0");
    cx.press("enter");
    assert_eq!(label(cx, "run.branch").as_deref(), Some("v1.0"));
    assert!(ready(cx, "run.start"));
}

#[gpui_kit::test]
fn pipelines_run_prefers_configured_repo_and_reports_unconfigured_switch(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge_setup(cx, |sb, _, _| {
        let accounts = api::list_accounts(&sb.state).unwrap();
        let github = accounts.iter().find(|a| a.label == "Fake GitHub").unwrap();
        api::remove_account(&sb.state, &github.id).unwrap();
    });
    let cx = &mut app;
    show(cx, "github");
    act(cx, "panel.pipelines");
    wait_until(cx, |cx| cx.find("pipelines.repo").is_some());

    // In All repos mode, session_current() (github) has a setup problem, so Run… picks gitlab.
    cx.click("pipelines.repo");
    pick_menu_item(cx, "All repos");
    wait_until(cx, |cx| cx.find(("pipeline", 100u64)).is_some());
    cx.click("pipelines.run");
    wait_until(cx, |cx| {
        value(cx, "run.project").as_deref() == Some("gitlab")
    });

    // Switching run.project to unconfigured github closes the form and surfaces the setup error.
    choose(cx, "run.project", "github");
    wait_until(cx, |cx| {
        cx.find("run.form").is_none() && label(cx, "pipelines.note").is_some_and(|n| !n.is_empty())
    });
}

#[gpui_kit::test]
fn the_checks_tab_says_the_worst_across_repositories_and_opens_its_runs(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge_setup(cx, |_, _, seed| {
        // Current repo (gitlab) passes; other repo (github) failed.
        seed.projects[0].pipelines[0].status = Status::Success;
        seed.projects[1].pipelines[0].status = Status::Failed;
        seed.projects[1].pipelines[0].jobs[0].status = Status::Failed;
    });
    let cx = &mut app;
    enter_room(cx, "main");
    show(cx, "gitlab");
    let gitlab = repo_path(cx, "gitlab");
    open_tab(cx, "tab.checks");

    // Each repo's pipelines land on their own; the words list both once both have.
    let both = "github: Pipeline #200: failed\ngitlab: Pipeline #100: passed";
    wait_until(cx, |cx| {
        tab_state(cx, "tab.checks").as_deref() == Some(both)
    });
    // A newer run of another workflow that passed does not hide the one that failed.
    let github = repo_path(cx, "github");
    cx.update(|_, cx| {
        let scope = kernel::workspace::Workspace::get(cx).scope().id();
        let list = kernel::forge::loaded_pipelines_in(cx, scope, &github, Some(1)).unwrap();
        list.update(cx, |list, cx| {
            let runs = list.value.as_mut().unwrap();
            let mut other = runs[0].clone();
            (other.id, other.workflow_id) = (201, Some(2));
            other.status = detached_core::types::PipelineStatus::Success;
            runs.insert(0, other);
            cx.notify();
        });
    });
    settle(cx);
    assert_eq!(tab_state(cx, "tab.checks").as_deref(), Some(both));

    cx.click("doc.session-overview");
    show_runs(cx, "github");
    assert!(on_screen(cx, "bottom.Pipelines"));
    wait_until(cx, |cx| {
        cx.find(("pipeline", 200u64)).is_some() && cx.find(("pipeline", 100u64)).is_none()
    });

    // A failed run names its failed job and opens its log.
    wait_until(cx, |cx| {
        let texts = row_texts(cx, ("pipeline", 200u64));
        texts.iter().any(|t| t.starts_with("build failed"))
    });
    click_action(cx, ("pipeline", 200u64), "pipeline.log");
    wait_until(cx, |cx| cx.find("job.header").is_some());
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(gitlab)
    );
}

#[gpui_kit::test]
fn the_checks_tab_reads_the_runs_of_the_open_merge_request(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge_setup(cx, |_, _, seed| {
        // GitLab does not list the runs of a merge request under its branch.
        let runs = &mut seed.projects[0].pipelines;
        let mut asked = runs[0].clone();
        (asked.id, asked.status) = (150, Status::Failed);
        asked.r#ref = "refs/merge-requests/1/head".into();
        asked.jobs.clear();
        runs.insert(0, asked);
    });
    let cx = &mut app;
    enter_room(cx, "main");
    show(cx, "gitlab");
    open_tab(cx, "tab.checks");
    wait_until(cx, |cx| {
        tab_state(cx, "tab.checks").is_some_and(|s| s.contains("gitlab: Pipeline #150: failed"))
    });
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

    act(cx, "panel.pipelines");
    wait_until(cx, |cx| cx.find(("pipeline", 100u64)).is_some());
    assert!(cx.find("pipelines.projects").is_none());
    assert!(cx.find("pipelines.repo").is_some());

    let pipe_b = cx.find(("pipeline", 100u64)).unwrap().bounds();
    assert!(
        pipe_b.size.height <= px(60.),
        "pipeline row must stay compact: {pipe_b:?}"
    );
    assert_eq!(
        label_in(cx, ("pipeline", 100u64), "status").as_deref(),
        Some("Passed")
    );
    cx.update(|w, cx| w.hover(("pipeline", 100u64), cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            texts(w).iter().any(|t| {
                t.visible() && t.text().contains("Passed") && t.text().contains("#100")
            })
        );
    });

    cx.click(("pipeline", 100u64));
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

    cx.update(|w, cx| w.hover(("job", 101u64), cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            texts(w)
                .iter()
                .any(|t| { t.visible() && t.text() == "verify / lint · passed · 1m 00s" })
        );
    });
    cx.update(|w, cx| w.hover(("job", 104u64), cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            texts(w)
                .iter()
                .any(|t| { t.visible() && t.text() == "build · waiting" })
        );
    });
}

#[gpui_kit::test]
fn pipelines_page_fits_wide_and_narrow_skips_dot_clears_filter_and_retries_errors(
    cx: &mut TestAppContext,
) {
    use detached_app::pages;
    use detached_forge_fake::Seed;
    use gpui_kit::{Role, size};

    let (mut app, forge, seed) = open_forge_setup(cx, |_, _, seed| {
        let sha = seed.projects[0].pipelines[0].sha.clone();
        seed.projects[0].pipelines.push(Pipeline {
            id: 105,
            r#ref: "feature".into(),
            sha,
            status: Status::Skipped,
            jobs: vec![],
            source: None,
        });
    });
    let cx = &mut app;
    show(cx, "gitlab");
    cx.simulate_resize(size(px(1200.), px(800.)));
    cx.update(|w, cx| pages::open(pages::PIPELINES, w, cx));
    settle(cx);
    wait_until(cx, |cx| {
        cx.find(("pipeline", 100u64)).is_some() && cx.find(("pipeline", 105u64)).is_some()
    });

    assert_eq!(cx.find("pipelines.app").unwrap().role(), Some(Role::Main));
    assert_eq!(label(cx, "pipelines.app").as_deref(), Some("Pipelines"));
    assert!(cx.find("pipelines.toolbar").unwrap().bounds().size.width <= px(741.));
    for id in [
        "pipelines.repo",
        "pipelines.refresh",
        "pipelines.run",
        "pipelines.status",
        "pipelines.branch",
    ] {
        assert_reachable(cx, id);
    }
    assert_reachable(cx, ("pipeline", 100u64));
    assert_eq!(
        label_in(cx, ("pipeline", 100u64), "status").as_deref(),
        Some("Passed")
    );
    assert_eq!(
        label_in(cx, ("pipeline", 105u64), "status").as_deref(),
        Some("Skipped")
    );

    // Filter to Failed -> calm empty state with "Show all" button restores rows.
    click_in(cx, "pipelines.status", ("option", 2usize));
    assert_eq!(
        label(cx, "pipelines.note").as_deref(),
        Some("No matching pipelines")
    );
    assert_eq!(label(cx, "pipelines.clear").as_deref(), Some("Show all"));
    cx.click("pipelines.clear");
    wait_until(cx, |cx| cx.find(("pipeline", 100u64)).is_some());

    // Narrow panel width (348 px page).
    cx.simulate_resize(size(px(364.), px(600.)));
    settle(cx);
    for id in [
        "pipelines.repo",
        "pipelines.refresh",
        "pipelines.run",
        "pipelines.status",
        "pipelines.branch",
    ] {
        assert_reachable(cx, id);
    }
    assert_reachable(cx, ("pipeline", 100u64));

    // Failed state shows the error with "Try again", and clicking it recovers.
    cx.simulate_resize(size(px(1200.), px(800.)));
    settle(cx);
    forge.reset(Seed {
        user: "tester".into(),
        projects: vec![],
    });
    cx.click("pipelines.repo");
    pick_menu_item(cx, "github");
    // Runs already caches github's current-branch feed; All branches forces a fresh failing load.
    cx.click("pipelines.branch");
    pick_branch(cx, "All branches");
    wait_until(cx, |cx| cx.find("pipelines.retry").is_some());
    assert_eq!(label(cx, "pipelines.retry").as_deref(), Some("Try again"));
    assert!(label(cx, "pipelines.error").is_some_and(|e| !e.is_empty()));

    forge.reset(seed);
    cx.click("pipelines.retry");
    wait_until(cx, |cx| cx.find(("pipeline", 200u64)).is_some());
}

//! Pipeline list, run/dispatch, polling, badges, project column, and job log tests.

use super::*;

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

    cx.click("bottom.Pipelines");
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
    assert!(tab_state(cx, "bottom.Pipelines").is_none());
    assert!(tab_state(cx, "doc.session-overview").is_none());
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
    let state = |cx: &mut VisualTestContext| tab_state(cx, "doc.session-overview");
    assert!(state(cx).is_some_and(|s| s.contains("#100: running")));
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
        shows(cx, "✕") && state(cx).is_some_and(|s| s.contains("#100: failed"))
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

    cx.click("bottom.Pipelines");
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

    cx.click("bottom.Pipelines");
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
        Some("github".into())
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
fn the_checks_tab_says_the_worst_across_repositories_and_opens_its_runs(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge_setup(cx, |_, _, seed| {
        // Current repo (gitlab) passes; other repo (github) failed.
        seed.projects[0].pipelines[0].status = Status::Success;
        seed.projects[1].pipelines[0].status = Status::Failed;
    });
    let cx = &mut app;
    enter_room(cx, "main");
    show(cx, "gitlab");
    let gitlab = repo_path(cx, "gitlab");
    open_tab(cx, "tab.checks");

    // Each repo's pipelines land on their own; the words list both once both have.
    let both = "github: Pipeline #200: failed\ngitlab: Pipeline #100: success";
    wait_until(cx, |cx| {
        tab_state(cx, "tab.checks").as_deref() == Some(both)
    });

    cx.click("doc.session-overview");
    show_runs(cx, "github");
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
        assert!(
            texts(w)
                .iter()
                .any(|t| t.visible() && t.text() == "verify / lint · success")
        );
    });
}

//! Runs of the server and their logs, on GitLab and on GitHub.

use detached_forge_fake::{Forge, Job, Kind, Pipeline, Seed, Status};
use gpui_kit::{point, px};
use kernel::workspace::Workspace;
use serde_json::json;

use crate::common;
use crate::hand::{Look, Person, Place, everywhere};
use crate::reviews::{self, sent};

const GITLAB: (Kind, &str) = (Kind::Gitlab, "group/app");
const GITHUB: (Kind, &str) = (Kind::Ghe, "owner/app");

/// Adds to each repository a run that goes on, with a job held for a person, and on `main` one that
/// failed. Their numbers are the same in both, and their logs name the repository.
fn runs(seed: &mut Seed) {
    let job = |id, name: &str, status, log: String| Job {
        id,
        name: name.into(),
        stage: name.into(),
        status,
        log,
        downstream: false,
    };
    for (project, of) in seed.projects.iter_mut().zip(["gitlab", "github"]) {
        let sha = project.pipelines[0].sha.clone();
        let run = |id, on: &str, status, jobs| Pipeline {
            id,
            r#ref: on.into(),
            sha: sha.clone(),
            status,
            jobs,
            source: None,
        };
        let test = job(111, "test", Status::Running, format!("{of} tests\n"));
        let deploy = job(112, "deploy", Status::Manual, String::new());
        let log = format!("{of} lints\nerror: no such file\nbye\n");
        let lint = job(51, "lint", Status::Failed, log);
        let runs = [
            run(110, "feature", Status::Running, vec![test, deploy]),
            run(50, "main", Status::Failed, vec![lint]),
        ];
        project.pipelines.splice(..0, runs);
    }
}

fn servers(place: Place) -> (Person, Forge) {
    let (mut me, forge, _) = reviews::servers(place, runs);
    me.goes_to("More");
    me.goes_to("Pipelines");
    me.sees("feature work");
    (me, forge)
}

fn picks(me: &mut Person, now: &str, repo: &str) {
    me.press(now);
    me.press(repo);
    me.sees("feature work");
}

everywhere!(a_run_is_stopped_and_started_again, |place| {
    let (me, forge) = &mut servers(place);
    picks(me, "github", "gitlab");
    me.press("Start deploy");
    me.sees_no("Start deploy");
    me.press("Cancel");
    me.sees("Cancelled");
    me.press("Retry");
    me.press("Cancel");
    me.sees("Cancelled");
    picks(me, "gitlab", "github");
    me.press("Cancel");
    me.sees("Cancelled");
    me.press("Current branch");
    me.press_line("main");
    me.press("Retry");
    me.comes_to("the server is asked for each", |_| {
        let done = forge.writes().into_iter().map(|w| w.path);
        done.map(|path| path[path.len() - 14..].to_owned()).eq([
            "/jobs/112/play",
            "nes/110/cancel",
            "ines/110/retry",
            "nes/110/cancel",
            "uns/110/cancel",
            "/runs/50/rerun",
        ])
    });
});

everywhere!(a_run_that_failed_in_another_one_leads_to_it, |place| {
    let (mut me, _forge, _) = reviews::servers(place, |seed| {
        runs(seed);
        let run = &mut seed.projects[0].pipelines[0];
        let mut child = run.jobs[0].clone();
        (child.id, child.status, child.downstream) = (113, Status::Failed, true);
        (child.name, child.stage) = ("child".into(), "child".into());
        run.status = Status::Failed;
        run.jobs.push(child);
    });
    me.goes_to("More");
    me.goes_to("Pipelines");
    picks(&mut me, "github", "gitlab");
    me.sees("child failed");
    me.press("child");
    let child = "/gitlab/group/app/-/pipelines/113";
    me.comes_to("the other run was not opened", |_| true);
    assert!(me.cx.opened_url().unwrap().ends_with(child));
});

everywhere!(a_new_run_goes_out_as_the_form_says, |place| {
    let (me, forge) = &mut servers(place);
    me.press("Run…");
    me.press("Repository");
    me.press("gitlab");
    me.press("Add variable");
    me.goes_into("Key");
    me.types("TOKEN");
    me.goes_into("Value");
    me.types("hush-hush");
    me.key("escape");
    me.press("Run…");
    me.sees("Inputs");
    me.press("Repository");
    me.press("gitlab");
    me.finds_written("hush-hush");
    me.press_by("Add variable", "feature");
    me.press_line("main");
    forge.delay(1000);
    me.press("Run");
    me.key("escape");
    me.sees_no("Run pipeline");
    let variable = json!({ "key": "TOKEN", "value": "hush-hush" });
    let run = json!({ "ref": "main", "variables": [variable] });
    me.comes_to("the run goes out", |_| {
        sent(forge, "/pipeline") == [run.clone()]
    });
    forge.delay(0);
    me.comes_to("the button is back", |look| look.buttons("Run…") == 1);
    me.comes_to_rest();
    let kept = |me: &mut Person| {
        me.finds_written("TOKEN");
        let look = me.stands_still();
        let mut values = look.things.iter().filter_map(|e| e.value());
        assert!(!values.any(|v| v.contains("hush")), "a secret was kept");
    };
    me.press("Run…");
    me.press("Repository");
    me.press("gitlab");
    kept(me);
    me.restarts();
    me.goes_to("Pipelines");
    picks(me, "github", "gitlab");
    me.press("Run…");
    kept(me);
    me.press("Repository");
    me.press("github");
    me.press("Add input");
    me.goes_into("Key");
    me.types("level");
    me.goes_into("Value");
    me.types("9");
    me.cannot_as("Run", "Choose a workflow first");
    me.press("Workflow");
    me.press("CI");
    me.press("Run");
    me.sees_no("Run pipeline");
    let run = json!({ "ref": "feature", "inputs": { "level": "9" } });
    assert_eq!(sent(forge, "/dispatches"), [run]);
    me.press("Run…");
    me.press("Repository");
    me.press("github");
    me.sees("Inputs");
    me.sees("CI");
});

everywhere!(
    a_variable_of_the_last_run_goes_out_only_with_a_value,
    |place| {
        let (me, forge) = &mut servers(place);
        picks(me, "github", "gitlab");
        let runs = |me: &mut Person| {
            me.press("Run");
            me.sees_no("Run pipeline");
            sent(forge, "/pipeline").pop().unwrap()["variables"].clone()
        };
        me.press("Run…");
        me.press("Add variable");
        me.goes_into("Key");
        me.types("DEPLOY_ENV");
        me.goes_into("Value");
        me.types("stage");
        let stage = json!([{ "key": "DEPLOY_ENV", "value": "stage" }]);
        assert_eq!(runs(me), stage);
        for _ in 0..2 {
            me.press("Run…");
            me.finds_written("DEPLOY_ENV");
            assert_eq!(runs(me), json!([]));
        }
        me.press("Run…");
        me.press_by("Run", "Remove");
        me.press("Add variable");
        me.goes_into("Key");
        me.types("DEPLOY_ENV");
        assert_eq!(runs(me), json!([{ "key": "DEPLOY_ENV", "value": "" }]));
    }
);

everywhere!(a_log_is_followed_to_its_end, |place| {
    let (me, forge) = &mut servers(place);
    let says = |of: (Kind, &str), line: &str, status| {
        forge.append(of.0, of.1, 111, &format!("{line}\n"), status);
    };
    me.press("Running");
    me.press("feature");
    me.press("test");
    me.sees("GitHub serves the log once the job has finished");
    me.sees_no("github tests");
    says(GITHUB, "all good", Some(Status::Success));
    me.sees("all good");
    me.press("Close");
    picks(me, "github", "gitlab");
    me.press("feature");
    me.press("test");
    me.sees("gitlab tests");
    me.sees("Following live output");
    says(GITLAB, "one more", None);
    me.sees("one more");
    if place == Place::OtherMachine {
        me.loses_the_line();
        me.sees("Retrying on the host");
        says(GITLAB, "while away", None);
        me.has_the_line_again();
        me.sees("while away");
    }
    let of = |word, end| format!("\x1b[0Ksection_{word}:1700000000:build\r\x1b[0K{end}");
    says(GITLAB, &of("start", "Building"), None);
    says(GITLAB, "deep inside", None);
    says(GITLAB, &of("end", ""), None);
    me.sees("deep inside");
    me.press("Building");
    me.sees_no("deep inside");
    says(GITLAB, "all done", Some(Status::Success));
    me.sees("all done");
    me.sees_no("Following live output");
});

everywhere!(the_list_shows_the_runs_one_looks_for, |place| {
    let (me, _forge) = &mut servers(place);
    picks(me, "github", "All repos");
    me.press("Current branch");
    me.press("All branches");
    me.sees("github · main");
    me.press("Failed");
    me.sees_no("gitlab · feature");
    me.press("gitlab · main");
    me.press("lint");
    me.sees("gitlab lints");
    me.press("Only failures");
    me.sees_no("gitlab lints");
    me.sees("no such file");
    me.press("Close");
    me.press("Running");
    me.sees_no("gitlab · main");
    me.press("All");
    me.sees("gitlab · main");
    picks(me, "All repos", "gitlab");
    me.press("All branches");
    me.press_line("main");
    me.sees_no("Start deploy");
    picks(me, "gitlab", "github");
    me.sees("Current branch");
});

everywhere!(checks_tell_the_worst_of_every_repository, |place| {
    let (mut me, forge, mut seed) = reviews::servers(place, |seed| {
        let gitlab = &mut seed.projects[0].pipelines;
        // GitLab does not list the runs of a request under its branch.
        let mut asked = gitlab[0].clone();
        (asked.id, asked.status) = (150, Status::Failed);
        asked.r#ref = "refs/merge-requests/1/head".into();
        (asked.jobs[0].id, asked.jobs[0].status) = (151, Status::Failed);
        gitlab.insert(0, asked);
        let github = &mut seed.projects[1].pipelines[0];
        github.status = Status::Running;
        github.jobs[0].status = Status::Running;
    });
    me.press("New chat");
    me.sees("1 failed, 1 running");
    me.press("gitlab build");
    me.sees("group/app #151");
    me.press("Checkouts");
    let run = &mut seed.projects[1].pipelines[0];
    (run.status, run.jobs[0].status) = (Status::Success, Status::Success);
    forge.reset(seed);
    me.waits(5);
    me.sees("1 failed, 1 passed");
    me.goes_to("More");
    me.goes_to("Merge requests");
    me.press("Add feature");
    me.sees("Approve");
    me.press_by("Changes", "Pipelines");
    me.press("build");
    me.sees("built");
});

#[test]
fn the_keyboard_walks_the_runs_and_their_jobs() {
    let (me, _forge) = &mut servers(Place::Here);
    me.press_by("Retry", "feature");
    me.sees("build");
    me.key("end");
    me.key("enter");
    me.sees("built");
    me.key("escape");
    me.sees_no("built");
    me.key("home");
    me.key("enter");
    me.sees("deploy");
    me.key("enter");
    me.sees_no("deploy");
    me.key("n");
    me.sees("Run pipeline");
    me.key("escape");
    me.press_by("Retry", "feature");
    me.sees_no("build");
    me.key("enter");
    me.sees("build");
}

everywhere!(
    a_form_for_another_repository_leaves_the_first_one_as_it_was,
    |place| {
        let (me, _forge) = &mut servers(place);
        me.press("Run…");
        me.press("Repository");
        me.press_item("gitlab");
        me.press("Add variable");
        me.goes_into("Value");
        me.types("hush-hush");
        me.press("Repository");
        me.press_item("github");
        me.sees("Inputs");
        me.press("Repository");
        me.press_item("gitlab");
        me.finds_written("hush-hush");
    }
);

everywhere!(the_workflow_one_picks_is_run, |place| {
    let (me, forge) = &mut servers(place);
    me.press("Run…");
    me.press("Workflow");
    me.press("Nightly");
    me.press("Run");
    let runs = |w: &str| forge.writes().iter().any(|write| write.path.ends_with(w));
    me.comes_to("it was not run", |_| runs("workflows/2/dispatches"));
    assert!(!runs("workflows/1/dispatches"));
});

#[test]
fn a_page_found_in_the_palette_has_the_keyboard() {
    let (me, _forge) = &mut servers(Place::Here);
    me.goes_to("Home");
    me.press("Search or run a command");
    me.types("Pipelines");
    me.key("enter");
    me.sees("feature work");
    me.key("n");
    me.sees("Run pipeline");
}

#[test]
fn a_log_one_reads_stays_where_it_is() {
    let (me, forge) = &mut servers(Place::Here);
    let says = |line: &str| forge.append(GITLAB.0, GITLAB.1, 111, line, None);
    let lines: Vec<_> = (100..200).map(|n| format!("line {n}\n")).collect();
    says(&lines.concat());
    picks(me, "github", "gitlab");
    me.press("Running");
    me.press("feature");
    me.press("test");
    me.sees("line 199");
    says("line 200\n");
    me.sees("line 200");
    me.sees_no("line 100");
    let at = me.place_of("line 190");
    me.rolls(at, point(px(0.), px(100.)));
    me.sees_no("line 200");
    let done = Some(Status::Success);
    forge.append(GITLAB.0, GITLAB.1, 111, "line 201\n", done);
    me.waits(3);
    me.sees_no("Following live output");
    me.stands_still();
    me.sees_no("line 201");
    me.sees("line 190");
    me.rolls(at, point(px(0.), px(-900.)));
    me.sees("line 201");
}

everywhere!(a_permanent_job_log_error_stops_retrying, |place| {
    let (mut me, forge, seed) = reviews::servers(place, runs);
    me.goes_to("More");
    me.goes_to("Pipelines");
    me.sees("feature work");
    picks(&mut me, "github", "gitlab");
    me.press("Running");
    me.press("feature");
    me.press("test");
    me.sees("gitlab tests");
    me.sees("Following live output");

    let trace_hits = || {
        forge
            .requests()
            .into_iter()
            .filter(|r| r.path.ends_with("/jobs/111/trace"))
            .count()
    };
    let mut missing = seed.clone();
    missing.projects[0].pipelines[0]
        .jobs
        .retain(|j| j.id != 111);
    forge.reset(missing);
    me.waits(4);
    me.sees("404");
    me.sees_no("Retrying");
    let hits = trace_hits();
    me.waits(15);
    assert_eq!(trace_hits(), hits, "404 should not keep retrying");

    forge.reset(seed);
    let accounts = detached_core::api::list_accounts(&me.sb.state).unwrap();
    let gitlab = accounts
        .iter()
        .find(|a| a.provider == detached_core::types::Provider::GitlabSelfHosted)
        .unwrap();
    me.sb.state.tokens.set(&gitlab.id, "dead").unwrap();
    me.press("Try again");
    me.sees("401");
    me.sees_no("Retrying");
    let hits = trace_hits();
    me.waits(15);
    assert_eq!(trace_hits(), hits, "401 should not keep retrying");
});

fn trace_proxy(
    upstream: String,
    fail_trace: std::sync::Arc<std::sync::atomic::AtomicUsize>,
) -> (
    std::net::SocketAddr,
    std::sync::Arc<std::sync::atomic::AtomicBool>,
    std::thread::JoinHandle<()>,
) {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let halt = stop.clone();
    let handle = std::thread::spawn(move || {
        for conn in listener.incoming() {
            if halt.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut client) = conn else { continue };
            let (fails, upstream) = (fail_trace.clone(), upstream.clone());
            std::thread::spawn(move || {
                let mut reader = BufReader::new(client.try_clone().unwrap());
                let (mut head, mut first, mut content_len) = (Vec::new(), String::new(), 0usize);
                if reader.read_line(&mut first).unwrap_or(0) == 0 {
                    return;
                }
                head.extend_from_slice(first.as_bytes());
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':')
                        && k.eq_ignore_ascii_case("content-length")
                    {
                        content_len = v.trim().parse().unwrap_or(0);
                    }
                    head.extend_from_slice(line.as_bytes());
                    if line == "\r\n" {
                        break;
                    }
                }
                let mut body = vec![0; content_len];
                if content_len > 0 && reader.read_exact(&mut body).is_err() {
                    return;
                }
                let path = first.split_whitespace().nth(1).unwrap_or("");
                if path.ends_with("/jobs/111/trace")
                    && fails
                        .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                        .is_ok()
                {
                    let msg = r#"{"message":"502 Bad Gateway"}"#;
                    let _ = write!(
                        client,
                        "HTTP/1.1 502 Bad Gateway\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{msg}",
                        msg.len()
                    );
                    return;
                }
                let Ok(mut up) = TcpStream::connect(&upstream) else {
                    return;
                };
                let _ = up.write_all(&head);
                let _ = up.write_all(&body);
                let _ = std::io::copy(&mut up, &mut client);
            });
        }
    });
    (addr, stop, handle)
}

#[test]
fn a_local_job_log_retries_transient_errors_with_backoff() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let fail_trace = Arc::new(AtomicUsize::new(0));
    let mut proxy = None;
    let mut forge_out = None;
    let mut me = Person::at(Place::Here, |sb| {
        let (forge, mut seed) = crate::common::make_forge(sb, &sb.path("repos"));
        runs(&mut seed);
        forge.reset(seed);
        let upstream = forge.url().trim_start_matches("http://").to_owned();
        let (addr, stop, handle) = trace_proxy(upstream, fail_trace.clone());
        let proxy_gitlab = format!("http://{addr}/gitlab");
        let accounts = detached_core::api::list_accounts(&sb.state).unwrap();
        let gl = accounts
            .iter()
            .find(|a| a.provider == detached_core::types::Provider::GitlabSelfHosted)
            .unwrap();
        detached_core::api::save_account(
            &sb.state,
            detached_core::types::AccountInput {
                id: Some(gl.id.clone()),
                provider: gl.provider.clone(),
                base_url: proxy_gitlab.clone(),
                username: gl.username.clone(),
                label: gl.label.clone(),
                token: None,
            },
        )
        .unwrap();
        sb.git(
            &sb.path("repos/gitlab"),
            &[
                "remote",
                "set-url",
                "origin",
                &format!("{proxy_gitlab}/group/app.git"),
            ],
        );
        proxy = Some((addr, stop, handle));
        forge_out = Some(forge);
    });
    let forge = forge_out.unwrap();
    let (addr, stop, handle) = proxy.unwrap();
    me.goes_to("More");
    me.goes_to("Pipelines");
    me.sees("feature work");
    picks(&mut me, "github", "gitlab");
    me.press("Running");
    me.press("feature");
    me.press("test");
    me.sees("gitlab tests");
    me.sees("Following live output");

    fail_trace.store(2, Ordering::SeqCst);
    me.waits(4);
    me.sees("Retrying…");
    me.sees_no("Retrying on the host");
    forge.append(
        GITLAB.0,
        GITLAB.1,
        111,
        "back after blip\n",
        Some(Status::Success),
    );
    me.waits(4);
    me.comes_to("second transient failure did not happen", |_| {
        fail_trace.load(Ordering::SeqCst) == 0
    });
    // Backoff doubled from 3s to 6s, so 3s later it has not retried yet.
    me.waits(3);
    me.sees("Retrying…");
    me.sees_no("back after blip");
    me.waits(4);
    me.sees("back after blip");
    me.sees_no("Following live output");

    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = handle.join();
}

everywhere!(try_again_repeats_a_failed_pipeline_action, |place| {
    let (mut me, forge, seed) = reviews::servers(place, runs);
    me.goes_to("More");
    me.goes_to("Pipelines");
    me.sees("feature work");
    me.sees("Cancel");
    me.stands_still();

    let mut empty = seed.clone();
    empty.projects.clear();
    forge.reset(empty.clone());
    me.press("Run…");
    me.sees("404");
    forge.reset(seed.clone());
    me.press("Try again");
    me.sees("Run pipeline");
    assert!(
        forge
            .requests()
            .iter()
            .any(|r| r.path.ends_with("/actions/workflows")),
        "Try again did not reopen Run…: {:?}",
        forge.requests()
    );
    me.key("escape");
    me.sees_no("Run pipeline");

    picks(&mut me, "github", "gitlab");
    let mut missing = seed.clone();
    missing.projects[0].pipelines.retain(|p| p.id != 110);
    let mut cancelled = seed.clone();
    cancelled.projects[0].pipelines[0].status = Status::Cancelled;

    for (button, path, restore) in [
        ("Start deploy", "/jobs/112/play", seed.clone()),
        ("Cancel", "/pipelines/110/cancel", seed.clone()),
        ("Retry", "/pipelines/110/retry", cancelled),
    ] {
        me.sees(button);
        me.stands_still();
        forge.reset(missing.clone());
        me.press(button);
        me.sees("404");
        forge.reset(restore);
        me.press("Try again");
        match button {
            "Start deploy" => me.comes_to("Start deploy did not run", |l| {
                let live = l.called("Cancel");
                l.buttons("Start deploy") == 0 && live.iter().any(|e| e.disabled() != Some(true))
            }),
            "Cancel" => me.sees("Cancelled"),
            _ => {
                me.sees("Cancel");
                me.sees_no("Cancelled");
            }
        }
        assert!(
            forge.writes().iter().any(|w| w.path.ends_with(path)),
            "Try again after {button} only refreshed: {:?}",
            forge.requests()
        );
    }

    me.sees("Cancel");
    me.stands_still();
    forge.reset(empty);
    me.press("Refresh");
    me.sees("404");
    forge.reset(seed);
    me.press("Try again");
    me.sees_no("404");
    me.sees("feature work");
});

everywhere!(
    a_run_that_starts_late_leaves_another_repository_alone,
    |place| {
        let (me, forge) = &mut servers(place);
        picks(me, "github", "gitlab");
        forge.breaks(true);
        forge.holds(Some("/play"));
        me.press("Start deploy");
        picks(me, "gitlab", "github");
        me.press("Run…");
        me.press("Add input");
        me.goes_into("Key");
        me.types("level");
        forge.holds(None);
        me.sees("Could not update job");
        me.finds_written("level");
    }
);

#[test]
fn run_again_retries_only_failed_workflows_and_all_when_all_passed() {
    let (mut me, forge, mut seed) = reviews::servers(Place::Here, |seed| {
        let github = &mut seed.projects[1].pipelines;
        let sha = github[0].sha.clone();
        let lint = Job {
            id: 203,
            name: "lint".into(),
            stage: "lint".into(),
            status: Status::Failed,
            log: "lint failed\n".into(),
            downstream: false,
        };
        github.push(Pipeline {
            id: 202,
            r#ref: "feature".into(),
            sha,
            status: Status::Failed,
            jobs: vec![lint],
            source: None,
        });
    });
    me.press("New chat");
    me.key("secondary-i");
    me.sees("lint");
    let github = me.cx.update(|_, cx| {
        let w = Workspace::get(cx);
        let scope = w.scope().id().clone();
        let github = w
            .session_repos()
            .iter()
            .find(|r| r.path.ends_with("github"))
            .expect("github repo")
            .path
            .clone();
        let res = kernel::forge::loaded_pipelines_in(cx, &scope, &github, Some(1))
            .expect("github pipelines loaded");
        res.update(cx, |r, cx| {
            for run in r.value.as_mut().expect("pipelines value") {
                run.workflow_id = Some(run.id);
            }
            cx.notify();
        });
        github
    });
    me.sees("build");
    me.sees("lint");
    me.press("Run again");
    me.comes_to("failed workflow was not retried", |_| {
        forge
            .writes()
            .iter()
            .any(|w| w.path.ends_with("/runs/202/rerun-failed-jobs"))
    });
    me.stands_still();
    let paths: Vec<_> = forge.writes().into_iter().map(|w| w.path).collect();
    assert!(
        !paths.iter().any(|p| p.ends_with("/runs/200/rerun")),
        "passing workflow was re-run: {paths:?}"
    );
    seed.projects[1].pipelines.truncate(1);
    forge.reset(seed);
    me.cx.update(|_, cx| {
        let scope = Workspace::get(cx).scope().id().clone();
        if let Some(res) = kernel::forge::loaded_pipelines_in(cx, &scope, &github, Some(1)) {
            res.update(cx, |r, cx| r.refresh(cx));
        }
    });
    me.sees_no("lint");
    me.sees("build");
    me.press("Run again");
    me.comes_to("wholly green workflow was not re-run", |_| {
        forge
            .writes()
            .iter()
            .any(|w| w.path.ends_with("/runs/200/rerun"))
    });
}

#[test]
fn a_log_over_the_page_scrolls_with_the_keyboard() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let mut topic = crate::common::mission::topic(sb, &["api"]);
        topic.open_mr(sb, 0, 142, &[("lint", Status::Success)]);
        let log = (0..120).map(|n| format!("line {n:03} {}\n", "x".repeat(400)));
        topic.seed.projects[0].pipelines[0].jobs[0].log = log.collect();
        topic.forge.reset(topic.seed.clone());
        of = Some(topic);
    });
    let left = |look: &Look| {
        let mut lines = look.things.iter();
        let line = lines.find(|e| e.label().is_some_and(|l| l.starts_with("line 119 ")))?;
        Some(line.bounds().left())
    };
    me.goes_to("Retry payments");
    me.orders("Pipelines");
    me.sees("Current branch");
    me.sees("Back off twice as long");
    me.key("enter");
    me.sees("lint");
    me.key("down");
    me.key("enter");
    me.sees("line 119");
    for (key, seen, gone) in [
        ("home", "line 000", "line 119"),
        ("pagedown", "line 040", "line 000"),
        ("pageup", "line 000", "line 119"),
        ("end", "line 119", "line 000"),
    ] {
        me.key(key);
        me.sees(seen);
        me.sees_no(gone);
    }
    let start = me.until("no last line", left);
    me.key("right");
    me.comes_to("Right shows no more of a line", |l| left(l) < Some(start));
    me.key("left");
    me.comes_to("Left does not go back", |l| left(l) == Some(start));
    me.key("left");
    me.sees("Current branch");
}

everywhere!(
    a_branch_that_is_nowhere_else_runs_a_pipeline_of_main,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let (forge, _) = common::make_forge(sb, &sb.path("repos"));
            sb.git(&sb.path("repos/gitlab"), &["switch", "-qc", "local-only"]);
            of = Some(forge);
        });
        let forge = of.unwrap();
        me.goes_to("More");
        me.goes_to("Pipelines");
        me.press("Run…");
        me.press("Repository");
        me.press("gitlab");
        me.sees("Add variable");
        me.press_by("Add variable", "local-only");
        me.press_line("main");
        me.press("Run");
        me.sees_no("Run pipeline");
        let run = json!({ "ref": "main", "variables": [] });
        assert_eq!(sent(&forge, "/pipeline"), [run]);
    }
);

everywhere!(running_for_an_unconfigured_repository_says_why, |place| {
    let (mut me, _forge, _) = reviews::servers(place, runs);
    let gitlab = me.sb.path("repos/gitlab");
    me.sb.git(&gitlab, &["remote", "remove", "origin"]);
    me.goes_to("More");
    me.goes_to("Pipelines");
    me.sees("feature work");
    me.press("Run…");
    me.press("Repository");
    me.press("gitlab");
    me.sees_no("Run pipeline");
    me.sees("gitlab has no account or no remote to run pipelines with");
});

everywhere!(run_pipeline_says_why_it_cannot_start, |place| {
    let (me, _forge) = &mut servers(place);
    let gitlab = me.sb.path("repos/gitlab");
    me.sb.git(&gitlab, &["checkout", "-q", "--detach"]);
    me.goes_to("Repositories");
    me.sees("no branch");
    me.goes_to("Pipelines");
    me.press("github");
    me.press("gitlab");
    me.sees("This branch is not pushed");
    me.press("Run…");
    me.sees("Run pipeline");
    me.cannot_as("Run", "Choose a branch");
});

#[test]
fn a_run_says_that_it_reads_and_why_it_cannot_start() {
    let (me, _forge) = &mut servers(Place::Here);
    let hold = me.has_no_free_thread();
    me.press("Run…");
    me.cannot_as("Run…", "Busy");
    drop(hold);
    me.sees("Run pipeline");
    me.key("escape");
    me.sees_no("Run pipeline");

    let hold = me.has_no_free_thread();
    me.press("Cancel");
    me.cannot_as("Run…", "Another action is running");
    assert_eq!(me.stands_still().times("Another action is running"), 0);
    me.key("n");
    me.sees("Another action is running");
    drop(hold);
    me.sees("Cancelled");
}

everywhere!(jobs_stay_when_their_server_goes_down, |place| {
    let (me, forge) = &mut servers(place);
    picks(me, "github", "All repos");
    me.press("Current branch");
    me.press("All branches");
    me.press("gitlab · main");
    me.sees("lint");
    forge.fail("/jobs");
    me.press("Refresh");
    me.sees("500");
    let look = me.stands_still();
    assert!(look.things.iter().any(|e| e.label() == Some("lint")));
});

#[test]
fn finished_expanded_run_stops_refetching_jobs_and_missing_subject_loads_after_fetch() {
    let (mut me, forge, mut seed) = reviews::servers(Place::Here, runs);
    let gitlab = me.sb.path("repos/gitlab");
    let other = me.sb.path("other");
    me.sb.git(
        me.sb.dir.path(),
        &[
            "clone",
            "-q",
            &gitlab.display().to_string(),
            &other.display().to_string(),
        ],
    );
    let unseen_sha = me
        .sb
        .commit(&other, "later.txt", "later\n", "Fetched later subject");
    seed.projects[0].pipelines[1].sha = unseen_sha;
    forge.reset(seed);

    me.goes_to("More");
    me.goes_to("Pipelines");
    picks(&mut me, "github", "All repos");
    me.press("Current branch");
    me.press("All branches");
    me.press("gitlab · main");
    me.sees("lint");
    me.stands_still();
    me.sees_no("Fetched later subject");

    let asks = |suffix: &str| {
        forge
            .requests()
            .into_iter()
            .filter(|r| r.path.ends_with(suffix))
            .count()
    };
    let jobs_before = asks("/pipelines/50/jobs");
    assert!(jobs_before >= 1);
    let runs_before = asks("/pipelines");
    me.waits(16);
    me.comes_to("active pipeline did not poll", |_| {
        asks("/pipelines") > runs_before
    });
    me.stands_still();
    assert_eq!(
        asks("/pipelines/50/jobs"),
        jobs_before,
        "finished expanded pipeline re-fetched jobs during active poll"
    );

    me.sb
        .git(&gitlab, &["fetch", "-q", &other.display().to_string()]);
    me.press("Refresh");
    me.sees("Fetched later subject");
}

everywhere!(
    stopped_and_skipped_pipelines_are_not_told_as_passed,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let mut topic = common::mission::topic(sb, &["api"]);
            topic.open_mr(sb, 0, 142, &[("lint", Status::Cancelled)]);
            topic.seed.projects[0].pipelines[0].status = Status::Cancelled;
            topic.forge.reset(topic.seed.clone());
            of = Some(topic);
        });
        let mut topic = of.unwrap();
        let set = |topic: &mut common::mission::Topic, status: Status| {
            let p = &mut topic.seed.projects[0].pipelines[0];
            p.status = status;
            p.jobs[0].status = status;
            topic.forge.reset(topic.seed.clone());
        };
        me.goes_to("Retry payments");
        me.sees("Checks were cancelled");
        me.sees_no("Checks passed");
        me.press("What else can be done");
        me.press("Open !142");
        me.sees("Can be merged, but its pipeline was cancelled");
        me.comes_to("Merge stays enabled", |look| {
            look.called("Merge…")
                .first()
                .is_some_and(|e| e.disabled() != Some(true))
        });
        me.sees_no("Ready to merge");
        me.goes_to("Home");
        me.sees("Nothing needs you");
        assert_eq!(me.stands_still().times("Ready to ship"), 0);

        set(&mut topic, Status::Manual);
        me.goes_to("Retry payments");
        me.press_tab("Mission");
        me.press("What else can be done");
        me.press("Look again");
        me.sees("Checks start by hand");
        me.sees_no("Checks passed");
        me.goes_to("Home");
        me.sees("Nothing needs you");
        assert_eq!(me.stands_still().times("Ready to ship"), 0);

        set(&mut topic, Status::Skipped);
        me.goes_to("Retry payments");
        me.press_tab("Mission");
        me.press("What else can be done");
        me.press("Look again");
        me.sees("Ready to merge");
        me.sees_no("Checks passed");
        me.goes_to("Home");
        me.sees("Ready to ship");
    }
);

everywhere!(
    allowed_to_fail_job_warns_and_own_check_failure_badges_tabs,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let mut topic = common::mission::topic(sb, &["api"]);
            common::mark_trusted(sb, &topic.repos[0]);
            topic.open_mr(
                sb,
                0,
                142,
                &[("lint", Status::Success), ("optional", Status::Failed)],
            );
            topic.seed.projects[0].pipelines[0].status = Status::Success;
            topic.forge.reset(topic.seed.clone());
            topic.forge.set_allow_failure("group/api", 14201, true);
            let def = detached_core::processes::Definition {
                name: detached_core::processes::gate::NAME.into(),
                command: "echo own-check-boom && exit 1".into(),
                agents: detached_core::processes::Agents::Start,
                ..Default::default()
            };
            detached_core::processes::save(&sb.state, &topic.repos[0], &def).unwrap();
            of = Some(topic);
        });
        let _topic = of;
        me.goes_to("Retry payments");
        me.shows_the_panel();
        me.press_tab("Mission");
        me.sees("Checks passed, ready to merge");
        me.sees("1 not run, 1 passed");
        let look = me.stands_still();
        assert_eq!(look.times("1 failed"), 0, "{}", look.describe());
        assert!(
            !look.says("Repository's check: failed"),
            "{}",
            look.describe()
        );

        me.press("Add a tool");
        me.press_item("Checks");
        me.sees("allowed to fail");
        assert!(!me.stands_still().says("Repository's check: failed"));

        me.press_tab("Mission");
        me.press("Run all");
        me.sees("1 failed, 1 passed");
        me.comes_to(
            "Mission and Checks tabs show local check failure badge",
            |look| {
                ["Mission", "Checks"].into_iter().all(|name| {
                    let tab = look
                        .things
                        .iter()
                        .find(|e| e.role() == Some(gpui_kit::Role::Tab) && e.label() == Some(name));
                    tab.is_some_and(|tab| {
                        look.things.iter().any(|e| {
                            e.visible()
                                && e.path().starts_with(tab.path())
                                && e.label() == Some("Repository's check: failed")
                        })
                    })
                })
            },
        );
    }
);

#[test]
fn failed_job_recovers_metadata_after_jobs_failure_and_hides_fold_arrows_in_only_failures() {
    let section = "\x1b[0Ksection_start:1700000000:build\r\x1b[0Kerror: build step\n\
                   inside build\n\
                   \x1b[0Ksection_end:1700000000:build\r\x1b[0K\n";
    let (mut me, forge, _) = reviews::servers(Place::Here, |seed| {
        runs(seed);
        seed.projects[0].pipelines[1].jobs[0].log = section.into();
    });
    me.goes_to("More");
    me.goes_to("Pipelines");
    me.sees("feature work");
    picks(&mut me, "github", "gitlab");
    let (repo, project) = me.cx.read(|cx| {
        let w = Workspace::get(cx);
        let scope = w.scope().id();
        let repo = w
            .repos()
            .iter()
            .find(|r| r.path.ends_with("gitlab"))
            .expect("gitlab repo")
            .path
            .clone();
        let res = kernel::forge::loaded_pipelines_in(cx, scope, &repo, None)
            .expect("gitlab pipelines loaded");
        let project = res.read(cx).value.as_ref().unwrap()[0].project.clone();
        (repo, project)
    });

    // Opening a failed job while pipeline_jobs fails surfaces an error and recovers on retry.
    forge.fail("/pipelines/50/jobs");
    let doc = kernel::doc::Doc::Job {
        repo,
        project,
        pipeline: Some(50),
        id: 51,
        name: "lint".into(),
    };
    me.cx
        .update(|_, cx| Workspace::global(cx).update(cx, |w, cx| w.show(doc, cx)));
    me.sees("error: build step");
    me.sees("500");
    me.sees("Try again");
    me.sees_no("Only failures");

    forge.fail("");
    me.press("Try again");
    me.sees_no("500");
    me.sees("Only failures");
    me.sees("Open in browser");
    me.sees("inside build");

    // In Only failures mode, matched section headers have no dead fold button.
    me.press("Only failures");
    me.sees("error: build step");
    me.sees_no("inside build");
    let look = me.stands_still();
    let header = look
        .things
        .iter()
        .find(|e| e.label() == Some("error: build step"))
        .expect("section header line");
    assert_ne!(
        header.role(),
        Some(gpui_kit::Role::Button),
        "section fold arrow should be hidden in Only failures mode{}",
        look.describe()
    );

    me.press("Only failures");
    me.sees("inside build");
    me.press("error: build step");
    me.sees_no("inside build");
}

everywhere!(
    reopening_a_job_log_keeps_its_filter_and_retries_errors,
    |place| {
        let (mut me, forge, seed) = reviews::servers(place, |seed| {
            let gitlab = &mut seed.projects[0].pipelines[0];
            gitlab.status = Status::Failed;
            gitlab.jobs[0].status = Status::Failed;
            gitlab.jobs[0].log = "gitlab lints\nerror: no such file\nbye\n".into();
            gitlab.jobs.push(Job {
                id: 102,
                name: "unit".into(),
                stage: "test".into(),
                status: Status::Failed,
                log: "unit start\nerror: unit boom\n".into(),
                downstream: false,
            });
        });
        me.sizes(1600., 900.);
        me.press("New chat");
        me.sees("gitlab build");
        me.press("gitlab build");
        me.sees("gitlab lints");
        me.press("Only failures");
        me.sees_no("gitlab lints");
        me.sees("no such file");
        let hits = |id: u64| {
            let suffix = format!("/jobs/{id}/trace");
            forge
                .requests()
                .into_iter()
                .filter(|r| r.path.ends_with(&suffix))
                .count()
        };
        let before = hits(101);
        me.press_tab("Checkouts");
        me.press("gitlab build");
        me.sees("no such file");
        me.sees_no("gitlab lints");
        me.stands_still();
        assert_eq!(hits(101), before);

        let mut missing = seed.clone();
        missing.projects[0].pipelines[0]
            .jobs
            .retain(|j| j.id != 102);
        me.press_tab("Checkouts");
        me.sees("gitlab unit");
        forge.reset(missing);
        me.press("gitlab unit");
        me.sees("404");
        forge.reset(seed);
        me.press_tab("Checkouts");
        me.press("gitlab unit");
        me.sees("unit boom");
        me.sees_no("404");
    }
);

#[test]
fn a_late_run_form_does_not_pop_after_leaving_pipelines() {
    let (me, _forge) = &mut servers(Place::Here);
    let held = me.work_waits();
    me.press("Run…");
    me.goes_to("Home");
    me.sees("Nothing needs you");
    drop(held);
    let look = me.stands_still();
    assert_eq!(
        look.times("Run pipeline"),
        0,
        "late Run pipeline sheet popped over Home{}",
        look.describe()
    );
}

everywhere!(
    running_checks_update_as_jobs_end_and_failed_jobs_recover_on_retry,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let mut topic = common::mission::topic(sb, &["api"]);
            topic.open_mr(
                sb,
                0,
                142,
                &[
                    ("build", Status::Running),
                    ("lint", Status::Running),
                    ("test", Status::Running),
                ],
            );
            topic.seed.projects[0].pipelines[0].jobs[1].log = "error: bad lint\n".into();
            topic.forge.reset(topic.seed.clone());
            of = Some(topic);
        });
        let mut topic = of.unwrap();
        let jobs_hits = |forge: &Forge| {
            forge
                .requests()
                .into_iter()
                .filter(|r| r.path.ends_with("/jobs"))
                .count()
        };
        me.goes_to("Retry payments");
        me.shows_the_panel();
        me.press_tab("Mission");
        me.sees("Checks are running, 0 of 3");

        topic.seed.projects[0].pipelines[0].jobs[0].status = Status::Success;
        topic.forge.reset(topic.seed.clone());
        me.waits(5);
        me.sees("Checks are running, 1 of 3");

        topic.seed.projects[0].pipelines[0].jobs[1].status = Status::Failed;
        topic.forge.reset(topic.seed.clone());
        me.waits(5);
        me.sees("lint failed");
        me.comes_to("Fix it is offered", |look| look.buttons("Fix it") == 1);

        topic.seed.projects[0].pipelines[0].jobs[2].status = Status::Success;
        topic.seed.projects[0].pipelines[0].status = Status::Failed;
        topic.forge.reset(topic.seed.clone());
        me.waits(5);
        me.comes_to("pipeline end is read", |_| {
            topic
                .forge
                .requests()
                .iter()
                .any(|r| r.path.contains("/pipelines") && !r.path.ends_with("/jobs"))
                && jobs_hits(&topic.forge) > 0
        });
        me.stands_still();
        let ended = jobs_hits(&topic.forge);
        me.waits(65);
        me.stands_still();
        assert_eq!(
            jobs_hits(&topic.forge),
            ended,
            "finished pipeline kept polling jobs"
        );

        let mut broken = topic.seed.projects[0].pipelines[0].clone();
        broken.id = 1430;
        topic.seed.projects[0].pipelines[0] = broken;
        topic.forge.reset(topic.seed.clone());
        topic.forge.fail("/pipelines/1430/jobs");
        me.press("What else can be done");
        me.press("Look again");
        me.sees("The checks could not be read");
        me.comes_to("Try again is offered on the card", |look| {
            look.buttons("Try again") == 1
        });
        assert_eq!(me.stands_still().times("A check failed"), 0);

        me.press("Add a tool");
        me.press_item("Checks");
        me.sees("500");
        me.comes_to("Try again is offered in Checks", |look| {
            look.buttons("Try again") == 1
        });

        topic.forge.fail("");
        me.press_tab("Mission");
        me.press("Try again");
        me.sees("lint failed");
        me.sees_no("The checks could not be read");

        let mut slow = topic.seed.projects[0].pipelines[0].clone();
        slow.id = 1440;
        topic.seed.projects[0].pipelines[0] = slow;
        topic.forge.reset(topic.seed.clone());
        topic.forge.holds(Some("/pipelines/1440/jobs"));
        me.press("What else can be done");
        me.press("Look again");
        me.sees("A check failed");
        me.press("Fix it");
        me.cannot("Fix it");
        topic.forge.holds(None);
        me.sees("The check `lint` failed in api");
        me.sees("error: bad lint");
        assert_eq!(me.stands_still().times("The check `pipeline` failed"), 0);
    }
);

everywhere!(
    branch_filtering_asks_the_forge_and_names_an_unpushed_branch,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let (forge, mut seed) = common::make_forge(sb, &sb.path("repos"));
            let job = |id, name: &str| Job {
                id,
                name: name.into(),
                stage: name.into(),
                status: Status::Failed,
                log: format!("{name} failed\n"),
                downstream: false,
            };
            for (project, job_name) in seed.projects.iter_mut().zip(["gl-lint", "gh-lint"]) {
                let sha = project.pipelines[0].sha.clone();
                let mut list: Vec<Pipeline> = (1..=25)
                    .map(|n| Pipeline {
                        id: 300 + n,
                        r#ref: "other".into(),
                        sha: sha.clone(),
                        status: Status::Success,
                        jobs: vec![],
                        source: None,
                    })
                    .collect();
                list.push(Pipeline {
                    id: 50,
                    r#ref: "main".into(),
                    sha,
                    status: Status::Failed,
                    jobs: vec![job(51, job_name)],
                    source: None,
                });
                project.pipelines = list;
            }
            forge.reset(seed);
            sb.git(&sb.path("repos/gitlab"), &["switch", "-qc", "local-only"]);
            of = Some(forge);
        });
        let _forge = of.unwrap();
        me.goes_to("More");
        me.goes_to("Pipelines");
        me.press("Current branch");
        me.press_line("main");
        me.sees("gh-lint failed");
        me.sees_no("No matching pipelines");

        me.press("github");
        me.press("gitlab");
        me.sees("This branch is not pushed");
        me.sees_no("other");
        me.press("All branches");
        me.sees("other");
        me.press("All branches");
        me.press_line("main");
        me.sees("gl-lint failed");
        me.sees_no("No matching pipelines");
    }
);

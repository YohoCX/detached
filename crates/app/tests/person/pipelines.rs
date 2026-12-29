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
    picks(me, "github", "gitlab");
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

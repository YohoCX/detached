//! Runs of the server and their logs, on GitLab and on GitHub.

use detached_forge_fake::{Forge, Job, Kind, Pipeline, Seed, Status};
use gpui_kit::{point, px};
use serde_json::json;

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
    me.press("Run");
    me.sees_no("Run pipeline");
    let variable = json!({ "key": "TOKEN", "value": "hush-hush" });
    let run = json!({ "ref": "main", "variables": [variable] });
    assert_eq!(sent(forge, "/pipeline"), [run]);
    me.restarts();
    me.goes_to("Pipelines");
    picks(me, "github", "gitlab");
    me.press("Run…");
    me.finds_written("TOKEN");
    let look = me.stands_still();
    let mut values = look.things.iter().filter_map(|e| e.value());
    assert!(!values.any(|v| v.contains("hush")), "a secret was kept");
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

#[test]
fn a_floating_log_scrolls_with_the_keyboard() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let mut topic = crate::common::mission::topic(sb, &["api"]);
        topic.open_mr(sb, 0, 142, &[("lint", Status::Success)]);
        let long = "x".repeat(400);
        let log: String = (0..120).map(|n| format!("line {n:03} {long}\n")).collect();
        topic.seed.projects[0].pipelines[0].jobs[0].log = log;
        topic.forge.reset(topic.seed.clone());
        of = Some(topic);
    });
    let _topic = of;
    let left_of = |look: &Look| {
        look.things
            .iter()
            .find(|e| e.label().is_some_and(|l| l.starts_with("line 119 ")))
            .map(|e| e.bounds().left())
    };

    me.goes_to("Retry payments");
    me.orders("Pipelines");
    me.sees("Current branch");
    me.key("enter");
    me.sees("lint");
    me.key("down");
    me.key("enter");
    me.sees("line 119");
    me.sees_no("line 000");
    me.key("home");
    me.sees("line 000");
    me.sees_no("line 119");
    me.key("down");
    me.key("down");
    me.sees_no("line 000");
    me.key("up");
    me.key("up");
    me.sees("line 000");
    me.key("pagedown");
    me.sees_no("line 000");
    me.key("pageup");
    me.sees("line 000");
    me.key("end");
    me.sees("line 119");
    me.sees_no("line 000");
    let start = me.until("no line 119", left_of);
    me.key("right");
    let once = me.until("Right did not scroll the log right", |l| {
        left_of(l).filter(|&x| x < start)
    });
    me.key("right");
    let twice = me.until("Right did not scroll further right", |l| {
        left_of(l).filter(|&x| x < once)
    });
    me.key("left");
    me.comes_to("Left did not scroll left while staying open", |l| {
        left_of(l).is_some_and(|x| x > twice && x < start)
    });
    me.key("left");
    me.comes_to("Left did not return to the left edge", |l| {
        left_of(l).is_some_and(|x| (x - start).abs() < px(1.))
    });
    me.key("left");
    me.sees("Current branch");
    me.sees_no("line 119");

    me.press("Open as a page");
    me.sees("lint");
    me.key("enter");
    me.sees("line 119");
    me.key("home");
    me.sees("line 000");
    me.key("left");
    me.stands_still();
    me.sees("line 000");
    me.key("escape");
    me.sees_no("line 000");

    me.goes_to("Retry payments");
    me.orders("Checks");
    me.press("lint");
    me.sees("line 119");
    me.key("home");
    me.sees("line 000");
}

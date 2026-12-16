use std::collections::BTreeMap;
use std::path::Path;

use crate::common::*;
use detached_core::council::record::{Disposition, End, Event, Gate, Record, Started, Subject};
use detached_core::council::run;
use detached_core::host::{Class, Finding as HostFinding, Judged, Severity, Verdict};
use detached_core::sessions;
use detached_forge_fake::{Job, Pipeline, Status};
use gpui_kit::{ElementId, TestAppContext, VisualTestContext, px, size};
use kernel::activity::Level;
use kernel::calls::{CouncilAction, CouncilRef};
use kernel::doc::Doc;
use kernel::waiting::Waiting;

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|e| e.label().map(String::from))
}

fn seed_council_run(
    sb: &Sandbox,
    repo: &Path,
    task: &str,
    round: &str,
    branch: &str,
    at_ms: i64,
    findings: &[(&str, &str, &str, u32)],
) {
    seed_council_run_for(sb, repo, repo, task, round, branch, at_ms, findings);
}

#[allow(clippy::too_many_arguments)]
fn seed_council_run_for(
    sb: &Sandbox,
    storage_repo: &Path,
    subject_repo: &Path,
    task: &str,
    round: &str,
    branch: &str,
    at_ms: i64,
    findings: &[(&str, &str, &str, u32)],
) {
    let head = sb.git(storage_repo, &["rev-parse", "HEAD"]);
    let dir = run::dir(&sb.state, storage_repo, task, round).unwrap();
    let rec = Record::create(&dir).unwrap();
    rec.append(
        at_ms,
        &Event::RunStarted(Box::new(Started {
            subject: Subject {
                repo: subject_repo.display().to_string(),
                branch: branch.into(),
                remote: false,
                base: "main".into(),
                base_sha: head.clone(),
                head_sha: head,
                of: Default::default(),
            },
            mode: "review".into(),
            trusted: true,
            seats: vec![],
            prompts: BTreeMap::new(),
            cli: None,
            schema: 1,
            limits: vec![],
            priors: vec![],
            untrusted: false,
            budget: None,
            codex: false,
            ask: None,
            depth: Default::default(),
            session: None,
            lenses: vec![],
        })),
    )
    .unwrap();
    for (idx, &(id, title, file, line)) in findings.iter().enumerate() {
        let step = at_ms + 1 + (idx as i64 * 2);
        rec.append(
            step,
            &Event::Finding {
                participant: "bugs".into(),
                id: id.into(),
                finding: HostFinding {
                    severity: Severity::Major,
                    class: Class::Correctness,
                    title: title.into(),
                    body: format!("Details for {title}"),
                    fix: Some("fix();".into()),
                    file: file.into(),
                    line,
                    end_line: None,
                    quote: "let x = 1;".into(),
                    lenses: vec!["bugs".into()],
                },
                unverified: None,
            },
        )
        .unwrap();
        rec.append(
            step + 1,
            &Event::Verdict {
                participant: "verify".into(),
                model: "sonnet".into(),
                verdict: Verdict {
                    finding: id.into(),
                    verdict: Judged::Confirmed,
                    quote: "let x = 1;".into(),
                    body: None,
                    same_as: None,
                },
                earlier: vec![],
            },
        )
        .unwrap();
    }
    rec.append(
        at_ms + 100,
        &Event::RunEnded(End::Done {
            gate: Some(Gate::Block),
        }),
    )
    .unwrap();
}

#[gpui_kit::test]
fn findings_of_one_run_make_one_event_and_clicking_opens_run_and_file_at_line(
    cx: &mut TestAppContext,
) {
    let mut repo_path = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "api");
        write(
            &r,
            [("src/lib.rs", "fn a() {}\nfn b() {}\nfn target() {}\n")],
        );
        sb.git(&r, &["add", "."]);
        sb.git(&r, &["commit", "-qm", "add lib"]);
        let now = detached_core::council::record::now();
        seed_council_run(
            sb,
            &r,
            "review-api",
            "01-review",
            "feat-auth",
            now,
            &[
                ("f1-1", "Missing auth check", "src/lib.rs", 3),
                ("f1-2", "Unchecked error", "src/lib.rs", 2),
                ("f1-3", "Leaked token", "src/lib.rs", 1),
            ],
        );
        repo_path = r.display().to_string();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.update(|_, cx| kernel::council::refresh(cx, &repo_path));
    app.click("rail.overview");
    app.click("title.rightRail");

    wait_until(app, |cx| {
        label(cx, ("right.event", 0usize))
            .is_some_and(|l| l.contains("Council review of api (feat-auth): 3 findings"))
    });
    assert!(
        app.find(("right.event", 1usize)).is_none(),
        "three findings in one run must collapse into one rail event"
    );

    // Clicking the council run event opens that council run on the Findings view.
    app.click(("right.event", 0usize));
    wait_until(app, |cx| {
        cx.workspace(|w, _| {
            matches!(
                w.shown(),
                Some(Doc::Council { repo, task, round })
                    if repo == &repo_path && task == "review-api" && round == "01-review"
            )
        }) && cx.find("council.detail.location").is_some()
    });

    // Clicking the finding's location opens its file at the finding's line.
    app.click("council.detail.location");
    wait_until(app, |cx| {
        cx.workspace(|w, _| {
            matches!(
                w.shown(),
                Some(Doc::File(loc))
                    if loc.repo == repo_path && loc.path == "src/lib.rs" && loc.line == Some(3)
            )
        })
    });
}

#[gpui_kit::test]
fn dismiss_removes_event_and_stays_dismissed_after_reload(cx: &mut TestAppContext) {
    let mut repo_path = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "api");
        let now = detached_core::council::record::now();
        seed_council_run(
            sb,
            &r,
            "review-api",
            "01-review",
            "feat-dismiss",
            now,
            &[("f1-1", "Check bounds", "src/main.rs", 10)],
        );
        repo_path = r.display().to_string();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    let config_dir = app.sb.state.config_dir.clone();
    app.update(|_, cx| kernel::council::refresh(cx, &repo_path));
    app.click("rail.overview");
    app.click("title.rightRail");

    wait_until(app, |cx| {
        label(cx, ("right.event", 0usize))
            .is_some_and(|l| l.contains("Council review of api (feat-dismiss): 1 finding"))
    });

    app.click(("right.event.dismiss", 0usize));
    wait_until(app, |cx| {
        cx.find(("right.event", 0usize)).is_none() && cx.find("right.empty").is_some()
    });

    // Simulate reload by re-initializing ui_state from disk and refreshing council rounds.
    app.update(|w, cx| {
        kernel::ui_state::init(&config_dir, cx);
        kernel::council::refresh(cx, &repo_path);
        w.refresh();
    });
    settle(app);
    assert!(
        app.find(("right.event", 0usize)).is_none(),
        "dismissed event must stay hidden after reload"
    );
    assert!(app.find("right.empty").is_some());
}

#[gpui_kit::test]
fn resolved_council_event_goes_away_when_findings_are_dismissed(cx: &mut TestAppContext) {
    let mut repo_path = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "api");
        let now = detached_core::council::record::now();
        seed_council_run(
            sb,
            &r,
            "review-api",
            "01-review",
            "feat-resolve",
            now,
            &[
                ("f1-1", "First issue", "src/a.rs", 4),
                ("f1-2", "Second issue", "src/b.rs", 8),
            ],
        );
        repo_path = r.display().to_string();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.update(|_, cx| kernel::council::refresh(cx, &repo_path));
    app.click("rail.overview");
    app.click("title.rightRail");

    wait_until(app, |cx| {
        label(cx, ("right.event", 0usize))
            .is_some_and(|l| l.contains("Council review of api (feat-resolve): 2 findings"))
    });

    // Dispose one finding: count updates to 1 finding.
    let run_ref = CouncilRef {
        repo: repo_path.clone(),
        task: "review-api".into(),
        run: "01-review".into(),
    };
    app.update(|_, cx| {
        let scope = kernel::workspace::Workspace::get(cx).scope().clone();
        scope
            .council_action(
                cx,
                run_ref.clone(),
                CouncilAction::Dispose {
                    finding: "f1-1".into(),
                    disposition: Disposition::Dismissed,
                    reason: Some("Handled upstream".into()),
                },
            )
            .detach();
    });
    wait_until(app, |cx| {
        label(cx, ("right.event", 0usize))
            .is_some_and(|l| l.contains("Council review of api (feat-resolve): 1 finding"))
    });

    // Dispose the last finding: the council event resolves itself and disappears.
    app.update(|_, cx| {
        let scope = kernel::workspace::Workspace::get(cx).scope().clone();
        scope
            .council_action(
                cx,
                run_ref,
                CouncilAction::Dispose {
                    finding: "f1-2".into(),
                    disposition: Disposition::Deferred,
                    reason: None,
                },
            )
            .detach();
    });
    wait_until(app, |cx| {
        cx.find(("right.event", 0usize)).is_none() && cx.find("right.empty").is_some()
    });
}

#[gpui_kit::test]
fn clear_removes_only_read_events_and_old_logs_fold_while_open_findings_stay(
    cx: &mut TestAppContext,
) {
    let mut repo_path = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "api");
        let five_days_ago_ms = detached_core::council::record::now() - (5 * 24 * 60 * 60 * 1000i64);
        seed_council_run(
            sb,
            &r,
            "old-review",
            "01-review",
            "stale-branch",
            five_days_ago_ms,
            &[("f1-1", "Old warning", "src/old.rs", 12)],
        );
        repo_path = r.display().to_string();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.update(|_, cx| kernel::council::refresh(cx, &repo_path));
    app.click("rail.overview");
    app.click("title.rightRail");

    // An old unresolved council finding stays visible without unfolding All.
    wait_until(app, |cx| {
        label(cx, ("right.event", 0usize))
            .is_some_and(|l| l.contains("Council review of api (stale-branch): 1 finding"))
    });
    app.click(("right.event.dismiss", 0usize));
    wait_until(app, |cx| cx.find(("right.event", 0usize)).is_none());

    // An old log event (> 3 days) folds under All.
    let five_days_ago = detached_core::council::record::now() / 1000 - (5 * 24 * 60 * 60);
    app.activity(|a, cx| {
        a.record(Level::Info, "Old background note", cx);
        if let Some(entry) = a.log.last_mut() {
            entry.at = five_days_ago;
        }
    });
    wait_until(app, |cx| {
        label(cx, "right.empty").is_some_and(|l| l.contains("1 older under All"))
    });
    assert!(app.find(("right.event", 0usize)).is_none());

    // Clicking All unfolds the older log event, and clicking again folds it back.
    app.click("right.events.all");
    wait_until(app, |cx| {
        label(cx, ("right.event", 0usize)).as_deref() == Some("Old background note")
    });
    app.click("right.events.all");
    wait_until(app, |cx| cx.find(("right.event", 0usize)).is_none());

    // Record two recent log events, read one by clicking it, then Clear removes only the read one.
    app.activity(|a, cx| {
        a.record(Level::Warn, "First warning", cx);
        a.record(Level::Error, "Second error", cx);
    });
    wait_until(app, |cx| {
        cx.find(("right.event", 0usize)).is_some() && cx.find(("right.event", 1usize)).is_some()
    });
    assert!(app.find("right.events.clear").is_none());

    let first_idx = (0..2usize)
        .find(|&i| label(app, ("right.event", i)).as_deref() == Some("First warning"))
        .unwrap();
    app.click(("right.event", first_idx));
    wait_until(app, |cx| cx.find("right.events.clear").is_some());
    app.press("escape");
    app.click("right.events.clear");

    wait_until(app, |cx| {
        label(cx, ("right.event", 0usize)).as_deref() == Some("Second error")
            && cx.find(("right.event", 1usize)).is_none()
    });
}

#[gpui_kit::test]
fn worktree_council_runs_do_not_duplicate_and_open_owning_checkout(cx: &mut TestAppContext) {
    let mut main_path = String::new();
    let mut tree_path = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let main = repo(sb, "api");
        sb.git(&main, &["update-ref", "refs/remotes/origin/HEAD", "HEAD"]);
        let tree = sb.path("api-feat");
        sb.git(
            &main,
            &["worktree", "add", "-b", "feat", &tree.display().to_string()],
        );
        let tree = detached_core::os::canonical(&tree).unwrap();
        write(&tree, [("src/wt.rs", "fn wt() {}\n")]);
        sb.git(&tree, &["add", "."]);
        sb.git(&tree, &["commit", "-qm", "worktree file"]);
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        sessions::adopt(&sb.state, &ws, "Feat", &[tree.display().to_string()]).unwrap();

        let now = detached_core::council::record::now();
        seed_council_run(
            sb,
            &tree,
            "wt-review",
            "01-review",
            "feat",
            now,
            &[("f1-1", "Worktree finding", "src/wt.rs", 1)],
        );
        // Simulate a historical run whose worktree was removed; it must still appear once.
        let removed = sb.path("api-removed");
        seed_council_run_for(
            sb,
            &main,
            &removed,
            "old-wt-review",
            "01-review",
            "removed-branch",
            now - 10_000,
            &[("f1-1", "Removed worktree finding", "src/old.rs", 1)],
        );
        main_path = main.display().to_string();
        tree_path = tree.display().to_string();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.update(|_, cx| {
        kernel::council::refresh(cx, &main_path);
        kernel::council::refresh(cx, &tree_path);
    });
    app.click("rail.overview");
    app.click("title.rightRail");

    // Wait until both checkouts have loaded rounds so any duplication would be visible.
    wait_until(app, |cx| {
        cx.update(|_, cx| {
            Waiting::get(cx).rounds(&main_path, cx).is_some()
                && Waiting::get(cx).rounds(&tree_path, cx).is_some()
        }) && label(cx, ("right.event", 0usize))
            .is_some_and(|l| l.contains("Council review of api (feat): 1 finding"))
            && label(cx, ("right.event", 1usize))
                .is_some_and(|l| l.contains("Council review of api (removed-branch): 1 finding"))
    });
    assert!(
        app.find(("right.event", 2usize)).is_none(),
        "council runs must not duplicate across main repo and worktree"
    );

    // Clicking the worktree run opens Council and finding files on the worktree checkout.
    app.click(("right.event", 0usize));
    wait_until(app, |cx| {
        cx.workspace(|w, _| {
            matches!(
                w.shown(),
                Some(Doc::Council { repo, task, round })
                    if repo == &tree_path && task == "wt-review" && round == "01-review"
            )
        }) && cx.find("council.detail.location").is_some()
    });
    app.click("council.detail.location");
    wait_until(app, |cx| {
        cx.workspace(|w, _| {
            matches!(
                w.shown(),
                Some(Doc::File(loc))
                    if loc.repo == tree_path && loc.path == "src/wt.rs" && loc.line == Some(1)
            )
        })
    });

    // Return to Overview (where the right rail is open) and dismiss each run.
    app.click("rail.overview");
    app.click(("right.event.dismiss", 0usize));
    wait_until(app, |cx| {
        label(cx, ("right.event", 0usize))
            .is_some_and(|l| l.contains("Council review of api (removed-branch): 1 finding"))
            && cx.find(("right.event", 1usize)).is_none()
    });
    app.click(("right.event.dismiss", 0usize));
    wait_until(app, |cx| {
        cx.find(("right.event", 0usize)).is_none() && cx.find("right.empty").is_some()
    });
}

#[gpui_kit::test]
fn old_failing_latest_pipeline_stays_visible_while_superseded_or_green_folds(
    cx: &mut TestAppContext,
) {
    let (mut app, forge, mut seed) = open_forge(cx);
    app.simulate_resize(size(px(1400.), px(900.)));

    let gl_repo = app.sb.forge_dir().join("gitlab");
    let head_sha = app.sb.git(&gl_repo, &["rev-parse", "origin/feature"]);
    let failed_5100 = Pipeline {
        id: 5100,
        r#ref: "feature".into(),
        sha: head_sha.clone(),
        status: Status::Failed,
        jobs: vec![Job {
            id: 5101,
            name: "test".into(),
            stage: "test".into(),
            status: Status::Failed,
            log: "FAILED old_test\n".into(),
        }],
        source: None,
    };
    seed.projects[0].pipelines = vec![failed_5100.clone()];
    forge.reset(seed.clone());

    let gl_path = app.workspace(|w, cx| {
        let path = w
            .repos()
            .iter()
            .find(|r| r.name == "gitlab")
            .unwrap()
            .path
            .clone();
        w.set_current(Some(path.clone()), cx);
        path
    });
    app.click("rail.overview");
    app.click("title.rightRail");
    app.update(|_, cx| {
        if let Some(res) = kernel::forge::loaded_pipelines(cx, &gl_path) {
            res.update(cx, |r, cx| r.refresh(cx));
        }
    });
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| {
            kernel::forge::loaded_pipelines(cx, &gl_path).is_some_and(|r| {
                r.read(cx)
                    .value
                    .as_ref()
                    .is_some_and(|v| v.iter().any(|p| p.id == 5100))
            })
        })
    });
    let five_days_ago = detached_core::council::record::now() / 1000 - (5 * 24 * 60 * 60);
    app.update(|w, cx| {
        if let Some(res) = kernel::forge::loaded_pipelines(cx, &gl_path) {
            res.update(cx, |r, cx| {
                if let Some(list) = &mut r.value {
                    for p in list {
                        p.created = five_days_ago;
                        p.started = Some(five_days_ago);
                        p.finished = Some(five_days_ago);
                    }
                }
                cx.notify();
            });
        }
        w.refresh();
    });

    // Latest pipeline is failing: visible without unfolding even though it is 5 days old.
    wait_until(&mut app, |cx| {
        label(cx, ("right.event", 0usize)).is_some_and(|l| l.contains("CI failed · #5100"))
    });
    assert!(app.find("right.empty").is_none());

    // A newer green pipeline supersedes #5100: the old failure now folds under All.
    let green_5102 = Pipeline {
        id: 5102,
        r#ref: "feature".into(),
        sha: head_sha.clone(),
        status: Status::Success,
        jobs: vec![Job {
            id: 5103,
            name: "test".into(),
            stage: "test".into(),
            status: Status::Success,
            log: "ok\n".into(),
        }],
        source: None,
    };
    seed.projects[0].pipelines = vec![green_5102.clone(), failed_5100];
    forge.reset(seed.clone());
    app.update(|_, cx| {
        if let Some(res) = kernel::forge::loaded_pipelines(cx, &gl_path) {
            res.update(cx, |r, cx| r.refresh(cx));
        }
    });
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| {
            kernel::forge::loaded_pipelines(cx, &gl_path).is_some_and(|r| {
                r.read(cx)
                    .value
                    .as_ref()
                    .is_some_and(|v| v.iter().any(|p| p.id == 5102))
            })
        })
    });
    let four_days_ago = five_days_ago + 24 * 60 * 60;
    app.update(|w, cx| {
        if let Some(res) = kernel::forge::loaded_pipelines(cx, &gl_path) {
            res.update(cx, |r, cx| {
                if let Some(list) = &mut r.value {
                    for p in list {
                        let ts = if p.id == 5102 {
                            four_days_ago
                        } else {
                            five_days_ago
                        };
                        p.created = ts;
                        p.started = Some(ts);
                        p.finished = Some(ts);
                    }
                }
                cx.notify();
            });
        }
        w.refresh();
    });

    wait_until(&mut app, |cx| {
        label(cx, "right.empty").is_some_and(|l| l.contains("1 older under All"))
    });
    assert!(app.find(("right.event", 0usize)).is_none());

    app.click("right.events.all");
    wait_until(&mut app, |cx| {
        label(cx, ("right.event", 0usize)).is_some_and(|l| l.contains("CI failed · #5100"))
    });

    // A branch with only an old green pipeline shows no failing CI event.
    seed.projects[0].pipelines = vec![green_5102];
    forge.reset(seed);
    app.update(|_, cx| {
        if let Some(res) = kernel::forge::loaded_pipelines(cx, &gl_path) {
            res.update(cx, |r, cx| r.refresh(cx));
        }
    });
    wait_until(&mut app, |cx| {
        cx.find(("right.event", 0usize)).is_none()
            && label(cx, "right.empty").is_some_and(|l| !l.contains("older under All"))
    });
}

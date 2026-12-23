use super::*;
use crate::git::testutil::Sandbox;
use crate::sessions::plan_loop::Step;

#[test]
fn plan_state_projects_saved_attempts_into_the_common_git_dir() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    let linked = sb.path("linked");
    sb.git(
        &repo,
        &["worktree", "add", "-qb", "stage", linked.to_str().unwrap()],
    );
    let plan = Plan {
        agent: Default::default(),
        repo: linked.display().to_string(),
        branch: "stage".into(),
        request_id: None,
        budget: Some(500),
        plugins: None,
        steps: ["First change", "Second change"]
            .map(|item| Step {
                item: item.into(),
                check: "Check the change".into(),
                paths: vec![],
            })
            .into(),
    };
    let store = Store::open(&sb.state, &linked).unwrap();
    let main = Store::open(&sb.state, &repo).unwrap();
    let start = sb.git(&linked, &["rev-parse", "HEAD"]);
    let path = repo.join(".git/detached/loop/plan/STATE");
    let initial = store.write_plan_state("plan", &plan, &start).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), initial);
    assert!(initial.contains("Completed 0 of 2 steps"));
    assert!(initial.contains("Token budget — 0 of 500 reported tokens used"));
    assert!(initial.contains("Next step 1 — First change"));

    let mut record = StepRecord {
        id: PlanStep::record_id("plan", 1),
        finished_at_ms: 1,
        metrics: Metrics {
            tokens: Some((100, 10)),
            limit_share: vec![LimitShare {
                window: "5h".into(),
                percent: 1.5,
                resets_at_ms: 42,
            }],
            ..Metrics::default()
        },
        gate: Some(GateResult::Failed),
        step: Some(PlanStep {
            plan: "plan".into(),
            index: 1,
            item: "First change".into(),
            branch: plan.branch.clone(),
            base_sha: start.clone(),
            worker: None,
            attempts: 1,
            report: Some(StepReport {
                sha: "1".repeat(40),
                summary: "Changed the code".into(),
            }),
            failure: Some("The check failed.\nFull output".into()),
            log_id: None,
        }),
    };
    store.save_step(&record).unwrap();
    let failed = main.write_plan_state("plan", &plan, &start).unwrap();
    assert!(failed.contains(&format!("Verified HEAD {start}")));
    assert!(failed.contains("Completed 0 of 2 steps"));
    assert!(failed.contains("Token budget — 110 of 500 reported tokens used"));
    assert!(failed.contains("Step 1 (attempt 1) — First change\nThe check failed."));
    assert!(!failed.contains(&"1".repeat(40)));
    assert!(!failed.contains("Full output"));
    assert_eq!(
        store
            .write_plan_state("another-plan", &plan, &start)
            .unwrap(),
        initial.replacen("Plan plan", "Plan another-plan", 1)
    );

    let step = record.step.as_mut().unwrap();
    step.failure = None;
    step.attempts = 2;
    let sha = "2".repeat(40);
    step.report.as_mut().unwrap().sha = sha.clone();
    record.gate = Some(GateResult::Passed);
    record.metrics.limit_share[0].percent = 2.5;
    store.save_step(&record).unwrap();
    let passed = main.write_plan_state("plan", &plan, &start).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), passed);
    assert!(passed.contains(&format!("Verified HEAD {sha}")));
    assert!(passed.contains("Completed 1 of 2 steps"));
    assert!(passed.contains("Next step 2 — Second change"));
    assert!(passed.contains("5h — 2.50%"));
    assert!(!passed.contains("The check failed"));
    fs::remove_file(&path).unwrap();
    assert_eq!(
        main.write_plan_state("plan", &plan, &start).unwrap(),
        passed
    );
    assert!(store.write_plan_state("../escape", &plan, &start).is_err());
    store.save_plan("plan", &plan).unwrap();
    let active = main.active_plans::<Plan>().unwrap().pop().unwrap().unwrap();
    assert_eq!(active, ("plan".into(), plan));
    main.finish_plan("plan").unwrap();
    assert!(store.active_plans::<Plan>().unwrap().is_empty());
    assert_eq!(fs::read_to_string(&path).unwrap(), passed);
    assert_eq!(sb.git(&linked, &["status", "--porcelain"]), "");
}

#[test]
fn shares_require_both_samples_in_the_same_window() {
    let limit = |name: &str, used, resets| Limit {
        name: name.into(),
        used,
        resets,
        read_at: 0,
        of: vec![],
        disabled: false,
    };
    let before = [
        limit("5h", 12., Some(1)),
        limit("Week", 41., Some(2)),
        limit("Opus", 8., None),
        limit("Sonnet", 10., Some(3)),
    ];
    let after = [
        limit("5h", 14.5, Some(1)),
        limit("Week", 1., Some(4)),
        limit("Opus", 9., None),
        limit("Sonnet", 9., Some(3)),
    ];
    assert_eq!(
        LimitShare::between(&before, &after),
        [LimitShare {
            window: "5h".into(),
            percent: 2.5,
            resets_at_ms: 1,
        }]
    );
}

#[test]
fn estimates_use_five_matching_completed_runs_per_measurement() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    let store = Store::open(&sb.state, &repo).unwrap();
    let scope = Scope {
        items: 1,
        files: 2,
        repos: 1,
        owner_decisions: 0,
        fits_context: true,
    };
    let sample = |n: u64| TurnRecord {
        id: format!("worker-{n}"),
        session: format!("session-{n}"),
        provider: "claude".into(),
        kind: TurnKind::Worker,
        finished_at_ms: n as i64,
        metrics: Metrics {
            model: Some("actual-model".into()),
            duration_ms: n * 1_000,
            limit_share: ["5h", "Week", "Week"]
                .into_iter()
                .filter(|w| *w == "5h" || n < MIN_ESTIMATE_RUNS as u64)
                .map(|window| LimitShare {
                    window: window.into(),
                    percent: n as f64,
                    resets_at_ms: n,
                })
                .collect(),
            ..Metrics::default()
        },
        outcome: TurnOutcome::Stopped(StopReason::EndTurn),
        cost: None,
        cost_per_turn: true,
        scope: Some(scope),
        effort: Some("high".into()),
        mission: None,
    };
    let estimate = || {
        store
            .estimate(scope, "claude", "actual-model", Some("high"))
            .unwrap()
    };
    for n in 1..MIN_ESTIMATE_RUNS as u64 {
        store.save_turn(&sample(n)).unwrap();
    }
    for skip in [
        TurnRecord {
            scope: None,
            ..sample(6)
        },
        TurnRecord {
            scope: Some(Scope { files: 3, ..scope }),
            ..sample(7)
        },
        TurnRecord {
            provider: "codex".into(),
            ..sample(8)
        },
        TurnRecord {
            effort: Some("low".into()),
            ..sample(9)
        },
        TurnRecord {
            outcome: TurnOutcome::Interrupted,
            ..sample(10)
        },
    ] {
        store.save_turn(&skip).unwrap();
    }
    let mut other_model = sample(11);
    other_model.metrics.model = Some("other-model".into());
    store.save_turn(&other_model).unwrap();
    let early = estimate();
    assert_eq!(early.samples, 4);
    assert_eq!(early.duration_ms, None);
    assert!(early.limit_share.is_empty());

    store.save_turn(&sample(5)).unwrap();
    let ready = estimate();
    assert_eq!(ready.samples, 5);
    assert_eq!(ready.duration_ms, Some(3_000));
    assert_eq!(ready.limit_share, [("5h".into(), 3.0)].into());
    store.save_turn(&sample(100)).unwrap();
    assert_eq!(estimate().duration_ms, Some(3_500));
}

#[test]
fn turns_and_steps_follow_the_common_git_dir_and_a_step_can_be_updated() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    let linked = sb.path("linked");
    sb.git(
        &repo,
        &["worktree", "add", "-qb", "linked", linked.to_str().unwrap()],
    );
    let store = Store::open(&sb.state, &linked).unwrap();
    let main = Store::open(&sb.state, &repo).unwrap();
    assert!(main.steps().unwrap().is_empty());
    let metrics = Metrics {
        model: Some("actual-model".into()),
        tokens: Some((100, 10)),
        cache_read: None,
        cache_write: None,
        duration_ms: 1500,
        limit_share: vec![LimitShare {
            window: "Week".into(),
            percent: 1.5,
            resets_at_ms: 42,
        }],
    };
    let turn = TurnRecord {
        id: "turn-1".into(),
        session: "session-1".into(),
        provider: "claude".into(),
        kind: TurnKind::Chat,
        finished_at_ms: 4,
        metrics: metrics.clone(),
        outcome: TurnOutcome::Stopped(StopReason::EndTurn),
        cost: Some(0.01),
        cost_per_turn: true,
        scope: None,
        effort: None,
        mission: None,
    };
    store.save_turn(&turn).unwrap();
    let mut step = StepRecord {
        id: "plan-1-step-1".into(),
        finished_at_ms: 8,
        metrics,
        gate: None,
        step: None,
    };
    store.save_step(&step).unwrap();
    step.gate = Some(GateResult::Failed);
    store.save_step(&step).unwrap();
    assert_eq!(main.turns().unwrap(), [turn]);
    assert_eq!(main.steps().unwrap(), [step.clone()]);
    step.id = "../outside".into();
    assert!(store.save_step(&step).is_err());
    assert!(!linked.join(".detached").exists());
}

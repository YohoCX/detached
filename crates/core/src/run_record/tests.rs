use super::*;
use crate::git::testutil::Sandbox;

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
fn turns_follow_the_common_git_dir() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    let linked = sb.path("linked");
    sb.git(
        &repo,
        &["worktree", "add", "-qb", "linked", linked.to_str().unwrap()],
    );
    let store = Store::open(&sb.state, &linked).unwrap();
    let main = Store::open(&sb.state, &repo).unwrap();
    assert!(main.turns().unwrap().is_empty());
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
    let mut turn = TurnRecord {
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
    assert_eq!(main.turns().unwrap(), [turn.clone()]);
    turn.id = "../outside".into();
    assert!(store.save_turn(&turn).is_err());
    assert!(!linked.join(".detached").exists());
}

#[test]
fn a_record_that_cannot_be_read_hides_no_other() {
    let sb = Sandbox::new();
    let store = Store::open(&sb.state, &sb.clone_pair("repo")).unwrap();
    let turn: TurnRecord = serde_json::from_value(serde_json::json!({
        "id": "whole", "session": "s", "provider": "claude", "kind": "chat", "finished_at_ms": 1,
        "metrics": Metrics::default(), "outcome": TurnOutcome::Stopped(StopReason::EndTurn), "cost": null,
    }))
    .unwrap();
    store.save_turn(&turn).unwrap();
    for (id, text) in [("torn", ""), ("newer", r#"{"id": 7}"#)] {
        fs::write(store.record_path("turns", id).unwrap(), text).unwrap();
    }
    assert_eq!(store.turns().unwrap(), [turn]);
}

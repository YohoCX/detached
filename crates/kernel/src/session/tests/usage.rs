//! Turn usage, turn kind persistence, and limit-share attribution.

use detached_core::run_record::TurnKind;

use super::*;

#[gpui::test]
fn acp_multi_step_usage_accumulates_cost_and_turn_usage_wins(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Acp);
    let s = open(&f, Kind::Chat, cx);
    let run_ask = |cx: &mut TestAppContext, updates: Vec<Update>| {
        let from = s.read_with(cx, |s, _| s.items.len());
        s.update(cx, |s, cx| s.prompt("ask".into(), cx));
        wait_until(cx, |cx| asked(&s, from, cx).is_some());
        let id = cx.read(|cx| asked(&s, from, cx).unwrap().0);
        s.update(cx, |s, cx| {
            for u in updates {
                s.update(u, cx);
            }
            s.answer(&id, Answer::Once, cx).unwrap();
        });
        wait_until(cx, |cx| s.read(cx).state == State::Idle);
    };
    let usage = |c: f64| Update::Usage {
        used: 100,
        size: 1_000,
        cost: Some(c),
        parts: vec![],
    };

    // Multi-step cumulative UsageUpdate within turn 1 ($0.02 -> $0.05 -> $0.11 = $0.11).
    run_ask(cx, vec![usage(0.02), usage(0.05), usage(0.11)]);
    assert_eq!(s.read_with(cx, |s, _| s.cost), Some(0.11));

    // Multi-step cumulative UsageUpdate within turn 2 ($0.14 -> $0.20 = $0.09 delta).
    run_ask(cx, vec![usage(0.14), usage(0.20)]);
    assert_eq!(s.read_with(cx, |s, _| s.cost), Some(0.20));

    // Once TurnUsage reports an authoritative cost, later Usage updates do not overwrite it.
    run_ask(
        cx,
        vec![
            usage(0.25),
            Update::TurnUsage {
                tokens: Some((50, 10)),
                cache_read: None,
                cache_write: None,
                cost: Some(0.07),
            },
            usage(0.99),
        ],
    );

    let store = run_record::Store::open(&f.core, Path::new(&f.repo)).unwrap();
    wait_until(cx, |_| store.turns().is_ok_and(|t| t.len() == 3));
    let mut turns = store.turns().unwrap();
    turns.sort_by_key(|t| t.finished_at_ms);
    let costs: Vec<f64> = turns.iter().map(|t| t.cost.unwrap()).collect();
    assert!((costs[0] - 0.11).abs() < 1e-9, "{costs:?}");
    assert!((costs[1] - 0.09).abs() < 1e-9, "{costs:?}");
    assert!((costs[2] - 0.07).abs() < 1e-9, "{costs:?}");
}

#[gpui::test]
fn council_and_draft_turns_persist_their_turn_kind(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let seat = Seat {
        who: crate::host::Identity {
            subject: None,
            can: &[],
            council: Some(crate::host::Scope {
                run: "run-1".into(),
                participant: "p1".into(),
                finding: None,
            }),
            session: None,
            workset: None,
            repos: None,
            repo: Some(f.repo.clone()),
            plugin_skills: false,
            plugins: false,
        },
        accept: Some(f.repo.clone()),
    };
    let council = cx.update(|cx| Session::open_as(f.spec(Kind::Chat), None, Some(seat), cx));
    wait_until(cx, |cx| council.read(cx).state == State::Idle);
    assert_eq!(turn(&council, "say verdict", cx), "verdict");
    let repo_store = run_record::Store::open(&f.core, Path::new(&f.repo)).unwrap();
    wait_until(cx, |_| {
        repo_store
            .turns()
            .is_ok_and(|t| t.iter().any(|r| r.kind == TurnKind::Council))
    });

    let scratch = f.dir.path().join("not-a-repo");
    std::fs::create_dir_all(&scratch).unwrap();
    let draft_spec = Spec::new(f.provider, scratch.to_str().unwrap(), Kind::Draft);
    let draft = open_spec(draft_spec, None, cx);
    assert_eq!(turn(&draft, "say subject", cx), "subject");
    let global_store = run_record::Store::open_global(&f.core).unwrap();
    wait_until(cx, |_| {
        global_store
            .turns()
            .is_ok_and(|t| t.iter().any(|r| r.kind == TurnKind::Draft))
    });
}

#[gpui::test]
fn overlapping_turns_claim_non_overlapping_limit_shares(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let fake_json = f.dir.path().join("claude-config/fake.json");
    let limit = |percent| {
        json!({
            "five_hour": {"utilization": percent, "resets_at": "2099-01-01T00:00:00Z"}
        })
    };
    let write_fake = |before, after| {
        std::fs::write(
            &fake_json,
            json!({
                "rate_limits": limit(before),
                "rate_limits_after": limit(after),
            })
            .to_string(),
        )
        .unwrap();
    };

    write_fake(10., 15.);
    let a = open(&f, Kind::Chat, cx);
    write_fake(10., 17.);
    let b = open(&f, Kind::Chat, cx);

    let from_a = a.read_with(cx, |s, _| s.items.len());
    let from_b = b.read_with(cx, |s, _| s.items.len());
    a.update(cx, |s, cx| s.prompt("ask; say A".into(), cx));
    b.update(cx, |s, cx| s.prompt("ask; say B".into(), cx));
    wait_until(cx, |cx| {
        asked(&a, from_a, cx).is_some() && asked(&b, from_b, cx).is_some()
    });

    let id_a = cx.read(|cx| asked(&a, from_a, cx).unwrap().0);
    a.update(cx, |s, cx| s.answer(&id_a, Answer::Once, cx).unwrap());
    wait_until(cx, |cx| a.read(cx).state == State::Idle);

    let id_b = cx.read(|cx| asked(&b, from_b, cx).unwrap().0);
    b.update(cx, |s, cx| s.answer(&id_b, Answer::Once, cx).unwrap());
    wait_until(cx, |cx| b.read(cx).state == State::Idle);

    let share_a = a.read_with(cx, |s, _| {
        let run = s.last_run().unwrap();
        assert!(run.cost_per_turn);
        run.metrics.limit_share[0].percent
    });
    let share_b = b.read_with(cx, |s, _| {
        let run = s.last_run().unwrap();
        assert!(run.cost_per_turn);
        run.metrics.limit_share[0].percent
    });
    assert!((share_a - 5.0).abs() < 1e-6, "got {share_a}");
    assert!((share_b - 2.0).abs() < 1e-6, "got {share_b}");
}

#[gpui::test]
fn antigravity_turn_records_limit_share_and_thought_tokens(cx: &mut TestAppContext) {
    use detached_core::adapters::ANTIGRAVITY;
    let f = boot_fake(cx, Fake::Acp);
    let fake = detached_acp::testutil::fake().display().to_string();
    let home = f.dir.path().join("agy-home");
    std::fs::create_dir_all(&home).unwrap();
    {
        let mut env = f.core.env.write().unwrap();
        env.vars.retain(|(k, _)| k != "HOME" && k != "USERPROFILE");
        env.vars.push(("HOME".into(), home.display().to_string()));
        env.vars
            .push(("USERPROFILE".into(), home.display().to_string()));
    }
    let mut cfg: Config = f.core.get_settings().block(BLOCK).unwrap_or_default();
    cfg.cli.insert(ANTIGRAVITY.id.into(), fake);
    cfg.antigravity = true;
    f.core.set_block(BLOCK, cfg).unwrap();

    let mut spec = Spec::new(&ANTIGRAVITY, &f.repo, Kind::Chat);
    spec.mode = Mode::Auto.as_str().into();
    let s = open_spec(spec, None, cx);
    wait_until(cx, |cx| s.read(cx).limits.is_some());

    std::fs::write(
        home.join("fake-usage.json"),
        json!({
            "status": "SUCCESS",
            "groups": [{
                "displayName": "Gemini Models",
                "buckets": [{
                    "bucketId": "gemini-5h",
                    "window": "5h",
                    "remainingFraction": 0.60,
                    "resetTime": "2099-01-01T00:00:00Z"
                }]
            }]
        })
        .to_string(),
    )
    .unwrap();

    assert_eq!(turn(&s, "think-tokens 40; say reasoned", cx), "reasoned");
    s.read_with(cx, |s, _| {
        let run = s.last_run().unwrap();
        assert_eq!(run.metrics.tokens, Some((100, 50)));
        assert_eq!(run.metrics.limit_share.len(), 1);
        assert_eq!(run.metrics.limit_share[0].window, "5h");
        assert!((run.metrics.limit_share[0].percent - 9.0).abs() < 1e-6);
    });
}

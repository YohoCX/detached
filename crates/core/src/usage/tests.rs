use std::fs;

use super::prices::mp;
use super::*;
use crate::backend::StopReason;
use crate::git::testutil::Sandbox;
use crate::run_record::{LimitShare, Metrics, Store, TurnOutcome};

fn turn(
    id: &str,
    provider: &str,
    kind: TurnKind,
    model: Option<&str>,
    finished_at_ms: i64,
    tokens: Option<(u64, u64)>,
    cost: Option<f64>,
) -> TurnRecord {
    TurnRecord {
        id: id.into(),
        session: format!("sess-{id}"),
        provider: provider.into(),
        kind,
        finished_at_ms,
        metrics: Metrics {
            model: model.map(String::from),
            tokens,
            cache_read: None,
            cache_write: None,
            duration_ms: 1_500,
            limit_share: vec![LimitShare {
                window: "5h".into(),
                percent: 2.0,
                resets_at_ms: 9_999,
            }],
        },
        outcome: TurnOutcome::Stopped(StopReason::EndTurn),
        cost,
        cost_per_turn: true,
        scope: None,
        effort: None,
        mission: None,
    }
}

#[test]
fn aggregates_periods_and_breakdowns_with_session_titles_and_csv() {
    let sb = Sandbox::new();
    let ws = sb.path("ws");
    let repo = ws.join("alpha");
    fs::create_dir_all(&repo).unwrap();
    sb.git(&repo, &["init", "-q"]);
    sb.commit(&repo, "a.txt", "hi\n", "init");
    sb.state.add_folder(None, ws.display().to_string()).unwrap();
    chat_index::retitle(&sb.state, "sess-t1", "Refactor auth").unwrap();

    let now = 1_765_000_000_000i64; // 2025-12-06 UTC
    let today = day_start_ms(now) + 3_600_000;
    let five_days_ago = today - 5 * DAY_MS;
    let twenty_days_ago = today - 20 * DAY_MS;
    let old = today - 45 * DAY_MS;

    let store = Store::open(&sb.state, &repo).unwrap();
    let mut t1 = turn(
        "t1",
        "claude",
        TurnKind::Mission,
        Some("claude-sonnet-4"),
        today,
        Some((1_000, 500)),
        Some(0.05),
    );
    t1.metrics.cache_read = Some(200);
    t1.metrics.cache_write = Some(100);
    store.save_turn(&t1).unwrap();
    let mut t2 = turn(
        "t2",
        "codex",
        TurnKind::Worker,
        Some("gpt-5"),
        five_days_ago,
        Some((2_000, 400)),
        None,
    );
    t2.metrics.cache_read = Some(600);
    store.save_turn(&t2).unwrap();
    store
        .save_turn(&turn(
            "t3",
            "claude",
            TurnKind::Council,
            Some("claude-sonnet-4"),
            twenty_days_ago,
            Some((500, 100)),
            Some(0.01),
        ))
        .unwrap();
    store
        .save_turn(&turn(
            "t4",
            "claude",
            TurnKind::Step,
            Some("claude-sonnet-4"),
            old,
            Some((9_000, 1_000)),
            Some(0.20),
        ))
        .unwrap();

    let r_today = report_at(&sb.state, Period::Today, now).unwrap();
    assert_eq!(r_today.totals.turns, 1);
    assert_eq!(r_today.totals.input_tokens, 1_000);
    assert_eq!(r_today.totals.output_tokens, 500);
    assert_eq!(r_today.totals.cache_read_tokens, 200);
    assert_eq!(r_today.totals.cache_write_tokens, 100);
    assert_eq!(r_today.totals.total_tokens(), 1_800);
    assert_eq!(r_today.by_session[0].title, "Refactor auth");

    let r_7d = report_at(&sb.state, Period::Days7, now).unwrap();
    assert_eq!(r_7d.totals.turns, 2);
    assert_eq!(r_7d.by_provider.len(), 2);
    assert_eq!(r_7d.by_day.len(), 2);
    let days = r_7d.each_day();
    assert!(days.len() > 2, "the days between them are there too");
    assert_eq!(days.first(), r_7d.by_day.first());
    assert_eq!(days.last(), r_7d.by_day.last());
    assert_eq!(days[1].totals.turns, 0);
    assert_eq!(
        r_7d.totals.limit_share.get("5h").map(WindowShare::latest),
        Some(4.0)
    );

    let r_30d = report_at(&sb.state, Period::Days30, now).unwrap();
    assert_eq!(r_30d.totals.turns, 3);

    let r_all = report_at(&sb.state, Period::All, now).unwrap();
    assert_eq!(r_all.totals.turns, 4);
    assert_eq!(r_all.by_kind.len(), 4);

    let custom = Period::Custom {
        start_ms: twenty_days_ago,
        end_ms: five_days_ago,
    };
    let r_custom = report_at(&sb.state, custom, now).unwrap();
    assert_eq!(r_custom.totals.turns, 2);

    let csv = r_7d.csv(GroupBy::Provider);
    assert!(csv.starts_with(
        "group,key,label,turns,input_tokens,output_tokens,cache_read_tokens,cache_write_tokens,total_tokens,duration_ms,reported_cost_usd,estimated_cost_usd,turns_without_cost\n"
    ));
    assert!(csv.contains("provider,codex,Codex,1,2000,400,600,0,3000,1500,,,1\n"));
    assert!(
        csv.contains("provider,claude,Claude Agent,1,1000,500,200,100,1800,1500,0.050000,,0\n")
    );
}

#[test]
fn old_records_without_cache_or_kind_fields_load() {
    let sb = Sandbox::new();
    let dir = sb.state.data_dir.join("runs/turns");
    fs::create_dir_all(&dir).unwrap();
    let mut legacy = serde_json::json!({
        "id": "legacy-1",
        "session": "s-old",
        "provider": "claude",
        "finished_at_ms": 1_765_000_000_000i64,
        "metrics": {
            "model": "claude-3-5-sonnet",
            "tokens": [300, 50],
            "duration_ms": 900,
            "limit_share": []
        },
        "outcome": {"stopped": "end_turn"},
        "cost": 0.02
    });
    fs::write(dir.join("run-legacy-1.json"), legacy.to_string()).unwrap();

    let rep = report_at(&sb.state, Period::All, 1_765_000_000_000).unwrap();
    assert_eq!(rep.totals.turns, 1);
    assert_eq!(rep.totals.input_tokens, 300);
    assert_eq!(rep.totals.output_tokens, 50);
    assert_eq!(rep.totals.cache_read_tokens, 0);
    assert_eq!(rep.totals.cache_write_tokens, 0);
    assert_eq!(rep.by_kind[0].key, "chat");
    assert_eq!(rep.by_repo[0].label, "Global");
    assert_eq!(rep.totals.unknown_cost_turns, 0);

    (legacy["id"], legacy["cost"]) = ("legacy-2".into(), serde_json::Value::Null);
    fs::write(dir.join("run-legacy-2.json"), legacy.to_string()).unwrap();
    let rep = report_at(&sb.state, Period::All, 1_765_000_000_000).unwrap();
    assert_eq!(rep.totals.unknown_cost_turns, 1);
}

#[test]
fn costs_separate_reported_estimated_and_unpriced_models() {
    let sb = Sandbox::new();
    let store = Store::open_global(&sb.state).unwrap();
    let at = 1_765_000_000_000i64;
    // Reported cost only (no built-in price for this model)
    store
        .save_turn(&turn(
            "r1",
            "claude",
            TurnKind::Chat,
            Some("reported-only"),
            at,
            Some((1_000_000, 0)),
            Some(1.25),
        ))
        .unwrap();
    // Estimated cost only (user sets override for unknown model)
    let mut r2 = turn(
        "r2",
        "codex",
        TurnKind::Chat,
        Some("priced-model"),
        at,
        Some((1_000_000, 500_000)),
        None,
    );
    r2.metrics.cache_read = Some(2_000_000);
    r2.metrics.cache_write = Some(1_000_000);
    store.save_turn(&r2).unwrap();
    // Neither reported nor priced
    store
        .save_turn(&turn(
            "r3",
            "antigravity",
            TurnKind::Chat,
            Some("unpriced-model"),
            at,
            Some((500, 100)),
            None,
        ))
        .unwrap();

    // Unknown models stay unpriced until configured.
    let before = report_at(&sb.state, Period::All, at).unwrap();
    assert_eq!(before.totals.reported_cost, Some(1.25));
    assert_eq!(before.totals.estimated_cost, None);

    let mut pricing = Pricing::default();
    pricing.models.insert(
        "priced-model".into(),
        ModelPrice {
            input: 3.0,
            output: 15.0,
            cache_read: 0.3,
            cache_write: 3.75,
        },
    );
    sb.state.edit_usage_pricing(|p| *p = pricing).unwrap();

    let after = report_at(&sb.state, Period::All, at).unwrap();
    assert_eq!(after.totals.reported_cost, Some(1.25));
    // 3.0 + 7.5 + 0.6 + 3.75 = 14.85
    let est = after.totals.estimated_cost.unwrap();
    assert!((est - 14.85).abs() < 1e-9, "got {est}");

    let by_model = |k: &str| after.by_model.iter().find(|r| r.key == k).unwrap();
    assert_eq!(by_model("reported-only").totals.reported_cost, Some(1.25));
    assert_eq!(by_model("reported-only").totals.estimated_cost, None);
    assert_eq!(by_model("priced-model").totals.reported_cost, None);
    assert!((by_model("priced-model").totals.estimated_cost.unwrap() - 14.85).abs() < 1e-9);
    assert_eq!(by_model("unpriced-model").totals.reported_cost, None);
    assert_eq!(by_model("unpriced-model").totals.estimated_cost, None);
}

#[test]
fn repo_less_turns_use_global_store_and_cache_by_mtime() {
    let sb = Sandbox::new();
    let non_repo = sb.path("scratch-not-a-repo");
    fs::create_dir_all(&non_repo).unwrap();
    let s1 = Store::open(&sb.state, &non_repo).unwrap();
    let s2 = Store::open(&sb.state, Path::new("")).unwrap();
    let missing = Store::open(&sb.state, &sb.path("does-not-exist")).unwrap();
    let at = 1_765_000_000_000i64;

    s1.save_turn(&turn(
        "g1",
        "claude",
        TurnKind::Chat,
        Some("m1"),
        at,
        Some((100, 20)),
        None,
    ))
    .unwrap();
    s2.save_turn(&turn(
        "g2",
        "claude",
        TurnKind::Draft,
        Some("m1"),
        at + 1,
        Some((50, 10)),
        None,
    ))
    .unwrap();
    assert_eq!(missing.turns().unwrap().len(), 2);

    let first = report_at(&sb.state, Period::All, at + 1).unwrap();
    assert_eq!(first.totals.turns, 2);
    assert_eq!(first.by_repo.len(), 1);
    assert_eq!(first.by_repo[0].label, "Global");

    // Second call hits the mtime cache and returns identical results.
    let second = report_at(&sb.state, Period::All, at + 1).unwrap();
    assert_eq!(first, second);
    assert_eq!(sb.state.usage.entries.lock().unwrap().len(), 2);
}

#[test]
fn from_dates_orders_reversed_dates_keeping_both_boundary_days() {
    let forward = Period::from_dates("2026-12-05", "2026-12-10").unwrap();
    let reversed = Period::from_dates("2026-12-10", "2026-12-05").unwrap();
    assert_eq!(reversed, forward);
    let Period::Custom { start_ms, end_ms } = reversed else {
        panic!("expected custom period");
    };
    assert_eq!(day_key(start_ms), "2026-12-05");
    assert_eq!(day_key(end_ms), "2026-12-10");
    assert_eq!(day_key(start_ms - 1), "2026-12-04");
    assert_eq!(day_key(end_ms + 1), "2026-12-11");
}

#[test]
fn sources_deduplicates_linked_worktrees_to_main_repo() {
    let sb = Sandbox::new();
    let ws = sb.path("ws");
    let main = ws.join("alpha");
    let wt = ws.join("alpha-wt");
    fs::create_dir_all(&main).unwrap();
    sb.git(&main, &["init", "-q"]);
    sb.commit(&main, "a.txt", "hi\n", "init");
    sb.git(
        &main,
        &["worktree", "add", "-qb", "wt", wt.to_str().unwrap()],
    );
    sb.state.add_folder(None, ws.display().to_string()).unwrap();

    let srcs = sources(&sb.state).unwrap();
    let repo_srcs: Vec<_> = srcs.iter().filter(|s| !s.repo_key.is_empty()).collect();
    assert_eq!(repo_srcs.len(), 1);
    assert_eq!(repo_srcs[0].repo_label, "alpha");
}

#[test]
fn builtin_matching_handles_exact_aliases_suffixes_and_unknown() {
    assert_eq!(BUILTIN_PRICES_AS_OF, "2026-12-23");
    // Exact ids, including fable-5's $1 cache read vs fable-5-1's $0.25.
    assert_eq!(
        lookup_builtin("claude-fable-5").unwrap().price.cache_read,
        1.0
    );
    assert_eq!(
        lookup_builtin("claude-fable-5-1").unwrap().price.cache_read,
        0.25
    );
    assert_eq!(
        lookup_builtin("claude-opus-5-6").unwrap().price,
        mp(4.0, 20.0, 0.20, 5.0)
    );
    assert_eq!(
        lookup_builtin("claude-sonnet-5-6").unwrap().price,
        mp(2.0, 10.0, 0.10, 2.50)
    );
    assert_eq!(
        lookup_builtin("gemini-pro-orchestrator-neon")
            .unwrap()
            .price,
        lookup_builtin("gemini-4-neon").unwrap().price
    );
    assert_eq!(
        lookup_builtin("gemini-pro-orchestrator").unwrap().price,
        lookup_builtin("gemini-4-carbon").unwrap().price
    );
    assert_eq!(lookup_builtin("gpt-5.3-codex").unwrap().price.input, 1.75);
    assert_eq!(
        lookup_builtin("gemini-4-hydrogen").unwrap().price.output,
        7.5
    );

    // CLI aliases resolve to the newest of each family.
    for (alias, want) in [
        ("opus", "claude-opus-5-6"),
        ("sonnet", "claude-sonnet-5-6"),
        ("haiku", "claude-haiku-5-5"),
        ("fable", "claude-fable-5-2"),
        ("mythos", "claude-mythos-5-2"),
        ("OPUS", "claude-opus-5-6"),
    ] {
        assert_eq!(lookup_builtin(alias).map(|b| b.id), Some(want), "{alias}");
    }

    // Dated, [1m] context, effort suffixes, and newer-in-family fallback.
    for (raw, want) in [
        ("claude-opus-5-5-20261101", "claude-opus-5-5"),
        ("claude-opus-5-5[1m]", "claude-opus-5-5"),
        ("claude-opus-5-5-20261101[1m]", "claude-opus-5-5"),
        ("opus[1m]", "claude-opus-5-6"),
        ("claude-sonnet-4-6 [1m]", "claude-sonnet-4-6"),
        ("gemini-4-neon-high", "gemini-4-neon"),
        ("gemini-4-neon-low", "gemini-4-neon"),
        ("gemini-4-neon-medium", "gemini-4-neon"),
        (
            "gemini-pro-orchestrator-neon-high",
            "gemini-pro-orchestrator-neon",
        ),
        ("gpt-5.3-codex-2026-01-15", "gpt-5.3-codex"),
        ("claude-opus-5-7", "claude-opus-5-6"),
        ("claude-opus-5-7-20270101[1m]", "claude-opus-5-6"),
        ("claude-opus-5-6-20261120", "claude-opus-5-6"),
        ("claude-opus-6", "claude-opus-5-6"),
        ("claude-opus-5-1", "claude-opus-5"),
        ("claude-opus-5-0", "claude-opus-5"),
        ("claude-sonnet-5-7", "claude-sonnet-5-6"),
        ("gpt-6.4-astra", "gpt-6.3-astra"),
        ("gemini-5-neon-high", "gemini-4-neon"),
    ] {
        assert_eq!(lookup_builtin(raw).map(|b| b.id), Some(want), "{raw}");
    }

    // Synthetic, unknown, and older-than-list models stay unpriced.
    for unknown in [
        "",
        "<synthetic>",
        "codex-auto-review",
        "unknown-model",
        "claude-opus-4-4",
        "claude-nova-6",
        "gpt-7-luna",
        "claude-sonnet-4",
        "gpt-5",
    ] {
        assert!(lookup_builtin(unknown).is_none(), "{unknown}");
    }
}

#[test]
fn an_override_of_a_base_id_prices_its_aliases_and_suffixed_ids() {
    let rate = mp(1.0, 2.0, 0.5, 0.25);
    let pricing = Pricing {
        models: BTreeMap::from([("claude-opus-5-6".to_string(), rate)]),
    };
    for model in [
        "opus",
        "claude-opus-5-6-20261223",
        "claude-opus-5-6[1m]",
        "claude-opus-5-7",
    ] {
        assert_eq!(pricing.price_for(model), Some(rate), "{model}");
    }
    let own = mp(9.0, 9.0, 9.0, 9.0);
    let pricing = Pricing {
        models: BTreeMap::from([("claude-opus-5-6".to_string(), rate), ("opus".into(), own)]),
    };
    assert_eq!(pricing.price_for("opus"), Some(own));
}

#[test]
fn reported_cost_wins_over_estimate_and_override_wins_over_builtin() {
    let sb = Sandbox::new();
    let store = Store::open_global(&sb.state).unwrap();
    let at = 1_765_000_000_000i64;

    // Reported cost present on a built-in model -> only reported_cost is recorded.
    store
        .save_turn(&turn(
            "rep",
            "claude",
            TurnKind::Chat,
            Some("claude-opus-5-5"),
            at,
            Some((1_000_000, 0)),
            Some(1.50),
        ))
        .unwrap();
    // No reported cost on a built-in model -> estimated from built-in ($2 in + $10 out).
    store
        .save_turn(&turn(
            "est",
            "codex",
            TurnKind::Chat,
            Some("gpt-6.2-sol"),
            at,
            Some((1_000_000, 1_000_000)),
            None,
        ))
        .unwrap();
    // Synthetic stays unpriced.
    store
        .save_turn(&turn(
            "syn",
            "claude",
            TurnKind::Chat,
            Some("<synthetic>"),
            at,
            Some((1_000_000, 0)),
            None,
        ))
        .unwrap();

    assert_eq!(
        seen_models(&sb.state).unwrap(),
        vec!["<synthetic>", "claude-opus-5-5", "gpt-6.2-sol"]
    );

    let before = report_at(&sb.state, Period::All, at).unwrap();
    assert_eq!(before.totals.reported_cost, Some(1.50));
    assert!((before.totals.estimated_cost.unwrap() - 12.0).abs() < 1e-9);
    let opus_row = before
        .by_model
        .iter()
        .find(|r| r.key == "claude-opus-5-5")
        .unwrap();
    assert_eq!(opus_row.totals.reported_cost, Some(1.50));
    assert_eq!(opus_row.totals.estimated_cost, None);
    let syn_row = before
        .by_model
        .iter()
        .find(|r| r.key == "<synthetic>")
        .unwrap();
    assert_eq!(syn_row.totals.reported_cost, None);
    assert_eq!(syn_row.totals.estimated_cost, None);

    // User override beats built-in table, while reported cost still wins on the Claude turn.
    let mut pricing = Pricing::default();
    pricing
        .models
        .insert("gpt-6.2-sol".into(), mp(20.0, 30.0, 0.0, 0.0));
    pricing
        .models
        .insert("claude-opus-5-5".into(), mp(99.0, 99.0, 0.0, 0.0));
    sb.state.edit_usage_pricing(|p| *p = pricing).unwrap();

    let after = report_at(&sb.state, Period::All, at).unwrap();
    assert_eq!(after.totals.reported_cost, Some(1.50));
    assert!((after.totals.estimated_cost.unwrap() - 50.0).abs() < 1e-9);
}

#[test]
fn repairs_legacy_claude_cumulative_costs_and_keeps_per_turn_records() {
    let sb = Sandbox::new();
    let dir = sb.state.data_dir.join("runs/turns");
    fs::create_dir_all(&dir).unwrap();
    let now = 1_765_000_000_000i64;
    let today = day_start_ms(now) + 3_600_000;
    let old = today - 10 * DAY_MS;

    let write_legacy = |id: &str, session: &str, at: i64, cost: f64| {
        let json = serde_json::json!({
            "id": id,
            "session": session,
            "provider": "claude",
            "finished_at_ms": at,
            "metrics": { "model": "claude-opus-5-5", "tokens": [50, 20], "duration_ms": 100, "limit_share": [] },
            "outcome": {"stopped": "end_turn"},
            "cost": cost
        });
        fs::write(dir.join(format!("run-{id}.json")), json.to_string()).unwrap();
    };

    // Session A: monotonic cumulative cost -> sum must be max (90.66), not 201.77.
    for (i, c) in [2.06, 9.10, 9.66, 90.29, 90.66].into_iter().enumerate() {
        write_legacy(&format!("a{i}"), "sess-a", today + i as i64, c);
    }
    // Session B: counter drop to 0 then restart -> 1.25 + 0.0 + 1.11 + 0.39 = 2.75.
    for (i, c) in [1.25, 0.0, 1.11, 1.50].into_iter().enumerate() {
        write_legacy(&format!("b{i}"), "sess-b", today + 10 + i as i64, c);
    }
    // Session C: spans period boundary (10.0 ten days ago, 12.0 today -> today is 2.0).
    write_legacy("c0", "sess-c", old, 10.0);
    write_legacy("c1", "sess-c", today + 20, 12.0);

    // Session D: new per-turn records (0.50 + 0.50 = 1.00).
    let store = Store::open_global(&sb.state).unwrap();
    for i in 0..2 {
        let mut rec = turn(
            &format!("d{i}"),
            "claude",
            TurnKind::Chat,
            Some("claude-opus-5-5"),
            today + 30 + i,
            Some((50, 20)),
            Some(0.50),
        );
        rec.session = "sess-d".into();
        store.save_turn(&rec).unwrap();
    }

    let all = report_at(&sb.state, Period::All, now).unwrap();
    let all_cost = all.totals.reported_cost.unwrap();
    assert!(
        (all_cost - (90.66 + 2.75 + 12.0 + 1.0)).abs() < 1e-6,
        "got {all_cost}"
    );

    let rep_today = report_at(&sb.state, Period::Today, now).unwrap();
    let today_cost = rep_today.totals.reported_cost.unwrap();
    assert!(
        (today_cost - (90.66 + 2.75 + 2.0 + 1.0)).abs() < 1e-6,
        "got {today_cost}"
    );
}

#[test]
fn groups_limit_shares_by_reset_period_and_caps_each_period_at_100() {
    let sb = Sandbox::new();
    let store = Store::open_global(&sb.state).unwrap();
    let at = 1_765_000_000_000i64;
    for (id, resets_at_ms, percent) in [
        ("p1a", 1_000u64, 80.0),
        ("p1b", 1_000, 50.0),
        ("p2a", 2_000, 25.0),
        ("p2b", 2_000, 16.0),
    ] {
        let mut rec = turn(id, "claude", TurnKind::Chat, None, at, Some((10, 5)), None);
        rec.metrics.limit_share = vec![LimitShare {
            window: "5h".into(),
            percent,
            resets_at_ms,
        }];
        store.save_turn(&rec).unwrap();
    }
    let rep = report_at(&sb.state, Period::All, at).unwrap();
    let share = rep.totals.limit_share.get("5h").unwrap();
    assert_eq!(share.count(), 2);
    assert_eq!(share.latest(), 41.0);
    assert_eq!(share.max(), 100.0);
}

#[test]
fn tracks_prompt_tokens_and_unrecorded_cache_by_provider() {
    let sb = Sandbox::new();
    let store = Store::open_global(&sb.state).unwrap();
    let at = 1_765_000_000_000i64;

    let mut claude_new = turn(
        "c1",
        "claude",
        TurnKind::Chat,
        None,
        at,
        Some((100, 50)),
        None,
    );
    claude_new.metrics.cache_read = Some(9_000);
    claude_new.metrics.cache_write = Some(900);
    store.save_turn(&claude_new).unwrap();

    let claude_old = turn(
        "c2",
        "claude",
        TurnKind::Chat,
        None,
        at,
        Some((200, 40)),
        None,
    );
    store.save_turn(&claude_old).unwrap();

    let codex_old = turn(
        "x1",
        "codex",
        TurnKind::Chat,
        None,
        at,
        Some((50_000, 1_000)),
        None,
    );
    store.save_turn(&codex_old).unwrap();

    let rep = report_at(&sb.state, Period::All, at).unwrap();
    let claude = rep.by_provider.iter().find(|r| r.key == "claude").unwrap();
    assert_eq!(claude.totals.prompt_tokens(), 10_200);
    assert_eq!(claude.totals.cache_unrecorded_turns, 1);
    assert_eq!(claude.totals.input_includes_cache_turns, 0);

    let codex = rep.by_provider.iter().find(|r| r.key == "codex").unwrap();
    assert_eq!(codex.totals.prompt_tokens(), 50_000);
    assert_eq!(codex.totals.cache_unrecorded_turns, 0);
    assert_eq!(codex.totals.input_includes_cache_turns, 1);
}

#[test]
fn cache_prunes_deleted_entries_and_recovers_a_poisoned_lock() {
    let sb = Sandbox::new();
    let store = Store::open_global(&sb.state).unwrap();
    let at = 1_765_000_000_000i64;
    for id in ["fresh", "deleted"] {
        store
            .save_turn(&turn(
                id,
                "claude",
                TurnKind::Chat,
                Some("claude-opus-5-5"),
                at,
                Some((100, 50)),
                Some(0.1),
            ))
            .unwrap();
    }

    let initial = report_at(&sb.state, Period::All, at).unwrap();
    assert_eq!(initial.totals.turns, 2);
    assert_eq!(sb.state.usage.entries.lock().unwrap().len(), 2);

    let dir = sb.state.data_dir.join("runs/turns");
    let fresh_path = dir.join("run-fresh.json");
    let deleted_path = dir.join("run-deleted.json");
    fs::remove_file(&deleted_path).unwrap();

    std::thread::scope(|s| {
        let _ = s
            .spawn(|| {
                let _guard = sb.state.usage.entries.lock().unwrap();
                panic!("poison");
            })
            .join();
    });
    assert!(sb.state.usage.entries.is_poisoned());

    let after = report_at(&sb.state, Period::All, at).unwrap();
    assert_eq!(after.totals.turns, 1);
    assert!(fresh_path.is_file());
    assert_eq!(
        sb.state
            .usage
            .entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len(),
        1
    );
}

#[test]
fn merges_reports_deduplicating_turn_ids_caches_remote_and_lists_unpriced_models() {
    let sb_a = Sandbox::new();
    let sb_b = Sandbox::new();
    let now = crate::utc::rfc3339_ms("2026-12-20T12:00:00Z").unwrap();
    let old_day = now - 10 * DAY_MS;

    let mut shared = turn(
        "shared-1",
        "claude",
        TurnKind::Chat,
        Some("claude-sonnet-5-5"),
        now,
        Some((1_000, 500)),
        Some(0.10),
    );
    shared.metrics.cache_read = Some(200);
    let mut only_a = turn(
        "only-a",
        "codex",
        TurnKind::Chat,
        Some("mystery-model"),
        now,
        Some((2_000, 300)),
        None,
    );
    only_a.metrics.cache_read = Some(0);
    let mut only_b = turn(
        "only-b",
        "codex",
        TurnKind::Chat,
        Some("gpt-6.2-sol"),
        old_day,
        Some((1_000_000, 0)),
        None,
    );
    only_b.metrics.cache_read = Some(0);

    let store_a = Store::open_global(&sb_a.state).unwrap();
    store_a.save_turn(&shared).unwrap();
    store_a.save_turn(&only_a).unwrap();

    let store_b = Store::open_global(&sb_b.state).unwrap();
    store_b.save_turn(&shared).unwrap();
    store_b.save_turn(&only_b).unwrap();

    let rep_a = report_at(&sb_a.state, Period::Days30, now).unwrap();
    let rep_b = report_at(&sb_b.state, Period::Days30, now).unwrap();
    assert_eq!(rep_a.totals.unpriced_models, vec!["mystery-model"]);
    assert!(rep_b.totals.unpriced_models.is_empty());

    let merged = merge_reports(&[rep_a, rep_b.clone()], &Pricing::default());
    assert_eq!(merged.totals.turns, 3, "shared-1 must be counted once");
    assert_eq!(merged.totals.reported_cost, Some(0.10));
    assert!((merged.totals.estimated_cost.unwrap() - 2.0).abs() < 1e-9);
    assert_eq!(merged.totals.unpriced_models, vec!["mystery-model"]);

    // Disk cache stores remote host's report with its date and filters narrower periods offline.
    save_remote_report(&sb_a.state, "studio", Period::Days30, &rep_b, now).unwrap();
    let exact = load_remote_report(&sb_a.state, "studio", Period::Days30, now).unwrap();
    assert_eq!(exact.saved_at_ms, now);
    assert_eq!(exact.report.totals.turns, 2);

    let subset = load_remote_report(&sb_a.state, "studio", Period::Today, now).unwrap();
    assert_eq!(subset.saved_at_ms, now);
    assert_eq!(subset.report.totals.turns, 1);
    assert_eq!(subset.report.totals.reported_cost, Some(0.10));

    // Two days on, what it gave has no turn of that day; the wider report is newer than its own.
    let later = now + 2 * DAY_MS;
    let today = rep_b.filter_period(Period::Today, now, &Pricing::default());
    save_remote_report(
        &sb_a.state,
        "studio",
        Period::Today,
        &today.unwrap(),
        now - 1,
    )
    .unwrap();
    let stale = load_remote_report(&sb_a.state, "studio", Period::Today, later).unwrap();
    assert_eq!((stale.saved_at_ms, stale.report.totals.turns), (now, 0));
    assert_eq!(
        load_remote_report(&sb_a.state, "other", Period::Today, now),
        None
    );
}

#[test]
fn an_older_hosts_report_counts_by_its_rows_without_the_estimate_it_got_wrong() {
    let (a, b) = (Sandbox::new(), Sandbox::new());
    let now = crate::utc::rfc3339_ms("2026-12-20T12:00:00Z").unwrap();
    let save = |sb: &Sandbox, id, provider, model, cost| {
        let kind = TurnKind::Chat;
        let turn = turn(id, provider, kind, model, now, Some((1_000_000, 0)), cost);
        let store = Store::open_global(&sb.state).unwrap();
        store.save_turn(&turn).unwrap();
        report_at(&sb.state, Period::Today, now).unwrap()
    };
    let new = save(&a, "new", "claude", None, Some(1.));
    save(&b, "old-1", "claude", None, Some(2.));
    let mut old = save(&b, "old-2", "codex", Some("gpt-6.2-sol"), None);
    old.turns.clear();
    assert!(old.totals.estimated_cost.is_some());
    let mut sent = serde_json::to_value(&old).unwrap();
    sent["totals"]
        .as_object_mut()
        .unwrap()
        .remove("unknown_cost_turns");
    let old: Report = serde_json::from_value(sent).unwrap();

    let merged = merge_reports(&[new, old.clone()], &Pricing::default());
    let t = &merged.totals;
    assert_eq!((t.turns, t.unknown_cost_turns), (3, 1));
    assert_eq!((t.reported_cost, t.estimated_cost), (Some(3.), None));
    assert_eq!((merged.by_day.len(), merged.by_day[0].totals.turns), (1, 3));

    save_remote_report(&a.state, "old", Period::Today, &old, now).unwrap();
    let turns = |period, at| {
        let cached = load_remote_report(&a.state, "old", period, at);
        cached.map(|c| c.report.totals.turns)
    };
    assert_eq!(turns(Period::Today, now), Some(2));
    assert_eq!(turns(Period::Today, now + DAY_MS), Some(0));
    assert_eq!(turns(Period::Days7, now), None);
}

#[test]
fn usage_days_follow_local_time() {
    const CHILD: &str = "DETACHED_TEST_USAGE_TZ";
    fn ms(s: &str) -> i64 {
        crate::utc::rfc3339_ms(s).unwrap()
    }
    let save = |sb: &Sandbox, entries: &[(&str, &str)]| {
        let store = Store::open_global(&sb.state).unwrap();
        for &(id, at) in entries {
            let t = turn(
                id,
                "claude",
                TurnKind::Chat,
                None,
                ms(at),
                Some((100, 50)),
                None,
            );
            store.save_turn(&t).unwrap();
        }
    };
    #[cfg(unix)]
    let check_dst = |cases: &[(&str, &str, &str, &str)]| {
        for &(day, noon, start, end) in cases {
            let (start_ms, end_ms) = (ms(start), ms(end));
            assert_eq!(Period::Today.bounds(ms(noon)), Some((start_ms, end_ms)));
            assert_eq!(
                Period::from_dates(day, day).unwrap(),
                Period::Custom { start_ms, end_ms }
            );
        }
    };
    match std::env::var(CHILD).ok().as_deref() {
        None => {
            crate::testutil::again(|cmd| _ = cmd.env(CHILD, "msk").env("TZ", "MSK-3"));
            #[cfg(unix)]
            for (tag, tz) in [
                ("est", "EST5EDT,M3.2.0,M11.1.0"),
                ("eet", "EET-2EEST,M3.5.0/0,M10.5.0/1"),
            ] {
                crate::testutil::again(|cmd| _ = cmd.env(CHILD, tag).env("TZ", tz));
            }
        }
        Some("msk") => {
            let now = ms("2026-12-06T22:00:00Z");
            assert_eq!(day_key(now), "2026-12-07");
            assert_eq!(day_key(ms("2026-12-06T20:30:00Z")), "2026-12-06");
            let sb = Sandbox::new();
            save(
                &sb,
                &[("y", "2026-12-06T20:30:00Z"), ("t", "2026-12-06T21:30:00Z")],
            );
            let rep = report_at(&sb.state, Period::Today, now).unwrap();
            assert_eq!(rep.totals.turns, 1);
            assert_eq!(rep.turns[0].id, "t");
            assert_eq!(rep.by_day[0].day, "2026-12-07");
            let week = report_at(&sb.state, Period::Days7, now).unwrap();
            let days: Vec<_> = week.each_day().into_iter().map(|d| d.day).collect();
            assert_eq!(days, ["2026-12-06", "2026-12-07"]);
            assert_eq!(
                Period::from_dates("2026-12-07", "2026-12-07").unwrap(),
                Period::Custom {
                    start_ms: ms("2026-12-06T21:00:00Z"),
                    end_ms: ms("2026-12-07T20:59:59.999Z"),
                }
            );
        }
        #[cfg(unix)]
        Some("est") => {
            assert_eq!(day_key(ms("2026-01-15T00:30:00Z")), "2026-01-14");
            assert_eq!(day_key(ms("2026-07-01T04:00:00Z")), "2026-07-01");
            assert_eq!(day_key(ms("2026-07-01T03:59:59.999Z")), "2026-06-30");
            check_dst(&[
                (
                    "2026-03-08",
                    "2026-03-08T12:00:00Z",
                    "2026-03-08T05:00:00Z",
                    "2026-03-09T03:59:59.999Z",
                ),
                (
                    "2026-11-01",
                    "2026-11-01T12:00:00Z",
                    "2026-11-01T04:00:00Z",
                    "2026-11-02T04:59:59.999Z",
                ),
            ]);
            let sb = Sandbox::new();
            save(
                &sb,
                &[("a", "2026-01-15T00:30:00Z"), ("b", "2026-01-17T00:30:00Z")],
            );
            let rep = report_at(&sb.state, Period::All, ms("2026-01-17T12:00:00Z")).unwrap();
            let days: Vec<_> = rep.each_day().into_iter().map(|d| d.day).collect();
            assert_eq!(days, ["2026-01-14", "2026-01-15", "2026-01-16"]);
        }
        #[cfg(unix)]
        Some("eet") => check_dst(&[
            (
                "2026-03-29",
                "2026-03-29T12:00:00Z",
                "2026-03-28T22:00:00Z",
                "2026-03-29T20:59:59.999Z",
            ),
            (
                "2026-10-25",
                "2026-10-25T12:00:00Z",
                "2026-10-24T21:00:00Z",
                "2026-10-25T21:59:59.999Z",
            ),
        ]),
        Some(other) => panic!("unexpected {CHILD}={other}"),
    }
}

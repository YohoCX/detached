use std::cell::{Cell, RefCell};
use std::fs;
use std::rc::Rc;

use crate::common::*;
use detached_app::appearance::{Mode, set_mode};
use detached_app::remote;
use detached_core::adapters::CLAUDE;
use detached_core::backend::{Limit, StopReason};
use detached_core::error::Error;
use detached_core::limits;
use detached_core::run_record::{LimitShare, Metrics, Store, TurnKind, TurnOutcome, TurnRecord};
use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, TestAppContext, VisualTestContext, px, size};
use kernel::calls;
use kernel::remote::{LinkState, Remote};

const DAY_MS: i64 = 86_400_000;

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id)?.label().map(String::from)
}

fn open_usage(app: &mut VisualTestContext) {
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "panel.usage"));
}

fn pick_period(app: &mut VisualTestContext, index: usize) {
    app.update(|w, cx| w.within("usage.period").click(("option", index), cx));
}

fn seed_turn(
    id: &str,
    provider: &str,
    finished_at_ms: i64,
    input: u64,
    output: u64,
    cost: Option<f64>,
) -> TurnRecord {
    TurnRecord {
        id: id.into(),
        session: format!("sess-{id}"),
        provider: provider.into(),
        kind: TurnKind::Chat,
        finished_at_ms,
        metrics: Metrics {
            model: Some(format!("{provider}-model")),
            tokens: Some((input, output)),
            cache_read: Some(50),
            cache_write: None,
            duration_ms: 2_000,
            limit_share: vec![LimitShare {
                window: "5h".into(),
                percent: 3.0,
                resets_at_ms: 99,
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

#[gpui_kit::test]
fn quota_line_opens_usage_screen_filters_periods_and_exports_csv(cx: &mut TestAppContext) {
    let now = detached_core::os::now_ms() as i64;
    let mut app = open_app_with(cx, |sb| {
        let r = repo(sb, "alpha");
        let store = Store::open(&sb.state, &r).unwrap();
        store
            .save_turn(&seed_turn("today", "claude", now, 1_000, 200, Some(0.12)))
            .unwrap();
        store
            .save_turn(&seed_turn(
                "week",
                "codex",
                now - 10 * DAY_MS,
                2_000,
                300,
                None,
            ))
            .unwrap();
        let global = Store::open_global(&sb.state).unwrap();
        global
            .save_turn(&seed_turn(
                "old",
                "claude",
                now - 45 * DAY_MS,
                4_000,
                500,
                Some(0.40),
            ))
            .unwrap();
        let window = Limit {
            name: "Week".into(),
            used: 72.,
            resets: None,
            read_at: detached_core::os::now_ms(),
        };
        limits::record(&sb.state, CLAUDE.id, None, std::slice::from_ref(&window)).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));

    // Clicking the left rail's quota line opens the Usage screen.
    wait_until(&mut app, |app| label(app, "rail.limit.claude").is_some());
    app.click("rail.limit.claude");
    wait_until(&mut app, |app| {
        label(app, "usage.total.turns").as_deref() == Some("Turns: 2")
    });

    // Default 30d period shows both recent turns and provider rows.
    assert_eq!(
        label(&mut app, "usage.total.tokens").as_deref(),
        Some("Tokens: 3.6k")
    );
    assert!(
        label(&mut app, ("usage.row", 0usize))
            .unwrap()
            .contains("Codex")
    );
    assert!(
        label(&mut app, ("usage.row", 1usize))
            .unwrap()
            .contains("Claude Agent")
    );

    // Period picker filters down to Today (1 turn) and up to All (3 turns).
    pick_period(&mut app, 0);
    wait_until(&mut app, |app| {
        label(app, "usage.total.turns").as_deref() == Some("Turns: 1")
    });
    assert!(
        label(&mut app, ("usage.row", 0usize))
            .unwrap()
            .contains("Claude Agent")
    );
    assert!(app.find(("usage.row", 1usize)).is_none());

    // Export CSV writes the filtered rows into the chosen folder.
    let export_dir = app.sb.path("exports");
    fs::create_dir_all(&export_dir).unwrap();
    app.click("usage.export");
    wait_until(&mut app, |_| cx.did_prompt_for_paths());
    let dest = export_dir.clone();
    cx.simulate_path_prompt_response(move |_| Some(vec![dest]));
    let csv_path = export_dir.join("detached-usage-today-provider.csv");
    wait_until(&mut app, |_| csv_path.exists());
    let csv = fs::read_to_string(&csv_path).unwrap();
    assert!(csv.contains("group,key,label,turns,"), "{csv}");
    assert!(
        csv.contains("provider,claude,Claude Agent,1,1000,200,50,0,1250"),
        "{csv}"
    );
    assert!(!csv.contains("codex"), "{csv}");

    // Switching to All includes the 45-day-old global turn; light and dark render cleanly.
    pick_period(&mut app, 3);
    wait_until(&mut app, |app| {
        label(app, "usage.total.turns").as_deref() == Some("Turns: 3")
    });
    for mode in [Mode::Light, Mode::Dark] {
        app.update(|_, cx| set_mode(mode, cx));
        assert!(app.find("usage.chart").is_some());
    }
}

#[gpui_kit::test]
fn settings_lists_seen_models_with_builtin_prices_and_overrides_change_report_cost(
    cx: &mut TestAppContext,
) {
    let now = detached_core::os::now_ms() as i64;
    let mut app = open_app_with(cx, |sb| {
        let store = Store::open_global(&sb.state).unwrap();
        let mut sol = seed_turn("sol", "codex", now, 1_000_000, 500_000, None);
        sol.metrics.model = Some("gpt-6.2-sol".into());
        sol.metrics.cache_read = None;
        store.save_turn(&sol).unwrap();

        let mut unknown = seed_turn("unk", "codex", now, 100_000, 10_000, None);
        unknown.metrics.model = Some("codex-auto-review".into());
        unknown.metrics.cache_read = None;
        store.save_turn(&unknown).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));

    // Open Usage screen: built-in gpt-6.2-sol price ($2/M in + $10/M out) estimates $7.00.
    open_usage(&mut app);
    wait_until(&mut app, |app| {
        label(app, "usage.total.cost").as_deref() == Some("Cost: ~$7.00")
    });

    // Open Settings › Usage: seen models appear with built-in price and unpriced status.
    app.click("usage.pricing");
    wait_until(&mut app, |app| {
        label(app, ("usage.price.row", 0usize)).as_deref() == Some("codex-auto-review")
            && label(app, ("usage.price.row", 1usize)).as_deref() == Some("gpt-6.2-sol")
    });
    let unk_desc = app
        .find(("usage.price.about", 0usize))
        .unwrap()
        .label()
        .unwrap()
        .to_owned();
    assert!(unk_desc.contains("No price"), "{unk_desc}");
    let sol_desc = app
        .find(("usage.price.about", 1usize))
        .unwrap()
        .label()
        .unwrap()
        .to_owned();
    assert!(
        sol_desc.contains("in $2.00")
            && sol_desc.contains("out $10.00")
            && sol_desc.contains("built-in"),
        "{sol_desc}"
    );

    // Inline Override on gpt-6.2-sol (row 1): $20/M in + $40/M out -> $40.00 estimated.
    app.click(("usage.price.override", 1usize));
    wait_until(&mut app, |app| {
        app.find("usage.price.inline.input").is_some()
    });
    app.click("usage.price.inline.input");
    app.press("secondary-a");
    app.input("20");
    app.click("usage.price.inline.output");
    app.press("secondary-a");
    app.input("40");
    app.click("usage.price.inline.save");
    wait_until(&mut app, |app| {
        app.find(("usage.price.reset", 1usize)).is_some()
    });
    let overridden_desc = app
        .find(("usage.price.about", 1usize))
        .unwrap()
        .label()
        .unwrap()
        .to_owned();
    assert!(
        overridden_desc.contains("in $20.00") && overridden_desc.contains("yours"),
        "{overridden_desc}"
    );

    // Close Settings, reopen Usage, and check the report reflects the overridden cost.
    app.press("escape");
    assert!(app.find("settings").is_none());
    open_usage(&mut app);
    wait_until(&mut app, |app| {
        label(app, "usage.total.cost").as_deref() == Some("Cost: ~$40.00")
    });

    // Reopen Settings › Usage and Reset to built-in; report returns to $7.00.
    app.click("usage.pricing");
    wait_until(&mut app, |app| {
        app.find(("usage.price.reset", 1usize)).is_some()
    });
    app.click(("usage.price.reset", 1usize));
    wait_until(&mut app, |app| {
        app.find(("usage.price.reset", 1usize)).is_none()
    });
    app.press("escape");
    open_usage(&mut app);
    wait_until(&mut app, |app| {
        label(app, "usage.total.cost").as_deref() == Some("Cost: ~$7.00")
    });
}

#[gpui_kit::test]
fn an_alias_row_shows_the_override_of_its_base_id(cx: &mut TestAppContext) {
    let now = detached_core::os::now_ms() as i64;
    let mut app = open_app_with(cx, |sb| {
        let store = Store::open_global(&sb.state).unwrap();
        for model in ["claude-opus-5-5", "opus"] {
            let mut turn = seed_turn(model, "claude", now, 1_000, 100, None);
            turn.metrics.model = Some(model.into());
            store.save_turn(&turn).unwrap();
        }
        let rate = detached_core::usage::ModelPrice {
            input: 3.0,
            output: 4.0,
            cache_read: 0.5,
            cache_write: 0.5,
        };
        let models = [("claude-opus-5-5".to_string(), rate)].into();
        (sb.state)
            .set_usage_pricing(detached_core::usage::Pricing { models })
            .unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    open_usage(&mut app);
    wait_until(&mut app, |app| app.find("usage.pricing").is_some());
    app.click("usage.pricing");
    wait_until(&mut app, |app| {
        label(app, ("usage.price.row", 1usize)).as_deref() == Some("opus")
    });
    let desc = app
        .find(("usage.price.about", 1usize))
        .unwrap()
        .label()
        .unwrap()
        .to_owned();
    assert!(
        desc.contains("in $3.00") && desc.contains("yours (claude-opus-5-5)"),
        "{desc}"
    );
}

#[gpui_kit::test]
fn usage_screen_shows_whole_prompt_cache_notes_and_per_period_limit_shares(
    cx: &mut TestAppContext,
) {
    let now = detached_core::os::now_ms() as i64;
    let mut app = open_app_with(cx, |sb| {
        let store = Store::open_global(&sb.state).unwrap();

        // New Claude turn with heavy cache: Input must show whole prompt (10.1k), Cache 10.0k.
        let mut c_new = seed_turn("c-new", "claude", now - 1_000, 100, 50, Some(1.00));
        c_new.metrics.cache_read = Some(9_000);
        c_new.metrics.cache_write = Some(1_000);
        c_new.metrics.limit_share = vec![LimitShare {
            window: "5h".into(),
            percent: 41.0,
            resets_at_ms: 2_000,
        }];
        store.save_turn(&c_new).unwrap();

        // Older Claude turn without cache fields + earlier limit period over 100% when summed.
        let mut c_old = seed_turn("c-old", "claude", now - 2_000, 200, 40, Some(0.50));
        c_old.metrics.cache_read = None;
        c_old.cost_per_turn = false;
        c_old.metrics.limit_share = vec![
            LimitShare {
                window: "5h".into(),
                percent: 80.0,
                resets_at_ms: 1_000,
            },
            LimitShare {
                window: "5h".into(),
                percent: 50.0,
                resets_at_ms: 1_000,
            },
        ];
        store.save_turn(&c_old).unwrap();

        // Older Codex turn whose input includes cache (cache_read/write omitted).
        let mut x_old = seed_turn("x-old", "codex", now - 3_000, 50_000, 1_000, None);
        x_old.metrics.cache_read = None;
        x_old.cost_per_turn = false;
        x_old.metrics.limit_share = vec![];
        store.save_turn(&x_old).unwrap();

        // Antigravity turn without cache fields (cache == 0, cache_unrecorded_turns == 1).
        let mut a_no_cache = seed_turn("a-nc", "antigravity", now - 4_000, 500, 100, None);
        a_no_cache.metrics.cache_read = None;
        a_no_cache.metrics.cache_write = None;
        a_no_cache.metrics.limit_share = vec![];
        store.save_turn(&a_no_cache).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    open_usage(&mut app);
    wait_until(&mut app, |app| {
        label(app, "usage.total.turns").as_deref() == Some("Turns: 4")
    });

    // Tokens header marks uncached* when old Codex records are mixed in.
    let tokens_desc = app
        .find("usage.total.tokens")
        .unwrap()
        .description()
        .unwrap()
        .to_owned();
    assert!(tokens_desc.contains("uncached*"), "{tokens_desc}");

    // Limit share shows per-period latest (41.0%) and capped max (100.0%), never 171%.
    let limit = label(&mut app, ("usage.limit", 0usize)).unwrap();
    assert!(
        limit.contains("41.0% latest")
            && limit.contains("100.0% max")
            && limit.contains("2 periods"),
        "{limit}"
    );

    // Row 0 is Codex (50.0k input includes cache, cache shown as "—").
    let codex_desc = app
        .find(("usage.row", 0usize))
        .unwrap()
        .description()
        .unwrap()
        .to_owned();
    assert!(
        codex_desc.contains("in 50.0k*") && codex_desc.contains("cache —"),
        "{codex_desc}"
    );

    // Row 1 is Claude Agent (whole prompt 10.3k*, cache 10.0k* due to unrecorded turn).
    let claude_desc = app
        .find(("usage.row", 1usize))
        .unwrap()
        .description()
        .unwrap()
        .to_owned();
    assert!(
        claude_desc.contains("in 10.3k*") && claude_desc.contains("cache 10.0k*"),
        "{claude_desc}"
    );

    // Row 2 is Antigravity (only unrecorded non-Codex cache -> input still marked with *).
    let agy_desc = app
        .find(("usage.row", 2usize))
        .unwrap()
        .description()
        .unwrap()
        .to_owned();
    assert!(
        agy_desc.contains("in 500*") && agy_desc.contains("cache —"),
        "{agy_desc}"
    );

    // Table footnote calls out both unrecorded cache (without "older") and old Codex input.
    let note = label(&mut app, "usage.cache.note").unwrap();
    assert!(
        note.contains("Cache not recorded for 2 turn(s).")
            && note.contains("Input includes cache for 1 older turn(s)"),
        "{note}"
    );
}

#[gpui_kit::test]
fn all_machines_is_default_merges_deduplicates_and_uses_cached_report_when_offline(
    cx: &mut TestAppContext,
) {
    let now = detached_core::os::now_ms() as i64;
    let mut host = cx.new_app();
    let mut studio = open_app_with(&mut host, |sb| {
        let store = Store::open_global(&sb.state).unwrap();
        store
            .save_turn(&seed_turn("shared", "claude", now, 1_000, 200, Some(0.10)))
            .unwrap();
        store
            .save_turn(&seed_turn("studio-only", "codex", now, 2_000, 400, None))
            .unwrap();
    });
    let studio_ws = studio.workspace(|w, _| w.local_id().workspace.clone());

    let mut client = open_app_with(cx, |sb| {
        let store = Store::open_global(&sb.state).unwrap();
        store
            .save_turn(&seed_turn("shared", "claude", now, 1_000, 200, Some(0.10)))
            .unwrap();
        store
            .save_turn(&seed_turn(
                "local-only",
                "claude",
                now,
                500,
                100,
                Some(0.05),
            ))
            .unwrap();
    });
    client.simulate_resize(size(px(1400.), px(900.)));

    let online = Rc::new(Cell::new(true));
    let served = Rc::new(RefCell::new(Vec::new()));
    let (tx, mut rx) = mpsc::unbounded();
    let _accept = host.update(|cx| {
        let served = served.clone();
        kernel::spawn(cx, async move |cx| {
            while let Some(pipe) = rx.next().await {
                served
                    .borrow_mut()
                    .push(cx.update(|cx| calls::serve_local(cx, pipe)));
            }
        })
    });

    let remote_studio = client.update(|_, cx| {
        let online = online.clone();
        let remote = Remote::connect(
            "studio-usage".into(),
            studio_ws.clone(),
            move || {
                let pipe = if online.get() {
                    open_test_pipe(&tx)
                } else {
                    Err(Error::Other("Test link is down".into()))
                };
                std::future::ready(pipe)
            },
            cx,
        );
        remote::register_host("Studio".into(), remote.clone(), cx);
        let missing = Remote::connect(
            "never-usage".into(),
            studio_ws,
            || std::future::ready(Err(Error::Other("Offline".into()))),
            cx,
        );
        remote::register_host("Never".into(), missing, cx);
        remote
    });
    wait_until(&mut client, |app| {
        app.update(|_, cx| remote_studio.read(cx).state() == &LinkState::Online)
    });

    open_usage(&mut client);
    wait_until(&mut client, |app| {
        label(app, "usage.total.turns").as_deref() == Some("Turns: 3")
    });
    assert_eq!(
        client.find("usage.machine").unwrap().value(),
        Some("All machines")
    );
    assert_eq!(
        label(&mut client, "usage.scope").as_deref(),
        Some("Work done in Detached")
    );
    assert!(client.find("usage.chart.legend").is_some());
    assert_eq!(
        label(&mut client, "usage.machines.note").as_deref(),
        Some("Never: missing")
    );

    // Take Studio offline and refresh: cached report counts with its date, Never stays missing.
    online.set(false);
    served.borrow_mut().clear();
    wait_until(&mut client, |app| {
        app.update(|_, cx| remote_studio.read(cx).state() != &LinkState::Online)
    });
    client.click("usage.refresh");
    wait_until(&mut client, |app| {
        label(app, "usage.machines.note")
            .is_some_and(|s| s.contains("Studio: as of ") && s.contains("Never: missing"))
    });
    assert_eq!(
        label(&mut client, "usage.total.turns").as_deref(),
        Some("Turns: 3")
    );

    // Back online, Studio's own numbers come without a click.
    studio.update(|_, cx| {
        let store = Store::open_global(kernel::core(cx)).unwrap();
        let turn = seed_turn("studio-new", "codex", now, 10, 10, None);
        store.save_turn(&turn).unwrap();
    });
    online.set(true);
    wait_until(&mut client, |app| {
        label(app, "usage.total.turns").as_deref() == Some("Turns: 4")
    });
    assert_eq!(
        label(&mut client, "usage.machines.note").as_deref(),
        Some("Never: missing")
    );
}

#[gpui_kit::test]
fn usage_backfills_old_records_shows_unknown_cost_and_unpriced_models(cx: &mut TestAppContext) {
    let now = detached_core::os::now_ms() as i64;
    let old_at = 1_796_896_810_000i64; // 2026-12-10T10:00:10Z
    let claude_sess = "sess-old-claude";
    let codex_sess = "00000000-0000-0000-0000-000000000042";
    let gone_sess = "00000000-0000-0000-0000-000000000099";

    let mut app = open_app_with(cx, |sb| {
        let claude_dir = sb.path("claude");
        let codex_dir = sb.path("codex");
        fs::create_dir_all(claude_dir.join("projects/p")).unwrap();
        fs::create_dir_all(codex_dir.join("sessions/2026/12/10")).unwrap();
        {
            let mut env = sb.state.env.write().unwrap();
            env.vars
                .push(("CLAUDE_CONFIG_DIR".into(), claude_dir.display().to_string()));
            env.vars
                .push(("CODEX_HOME".into(), codex_dir.display().to_string()));
        }

        let claude_log = serde_json::json!({
            "type": "assistant",
            "timestamp": "2026-12-10T10:00:08Z",
            "message": {
                "id": "m1",
                "usage": {
                    "input_tokens": 1_000,
                    "output_tokens": 500,
                    "cache_read_input_tokens": 40_000,
                    "cache_creation_input_tokens": 2_000
                }
            }
        });
        fs::write(
            claude_dir
                .join("projects/p")
                .join(format!("{claude_sess}.jsonl")),
            format!("{claude_log}\n"),
        )
        .unwrap();

        let codex_log = serde_json::json!({
            "timestamp": "2026-12-10T10:00:09Z",
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "info": {
                    "total_token_usage": {
                        "input_tokens": 500_000,
                        "cached_input_tokens": 450_000,
                        "output_tokens": 10_000
                    },
                    "last_token_usage": {
                        "input_tokens": 500_000,
                        "cached_input_tokens": 450_000,
                        "output_tokens": 10_000
                    }
                }
            }
        });
        fs::write(
            codex_dir
                .join("sessions/2026/12/10")
                .join(format!("rollout-2026-12-10T10-00-00-{codex_sess}.jsonl")),
            format!("{codex_log}\n"),
        )
        .unwrap();

        let store = Store::open_global(&sb.state).unwrap();
        let mut c_old = seed_turn("c-old", "claude", old_at, 1_000, 500, None);
        c_old.session = claude_sess.into();
        c_old.metrics.model = Some("claude-sonnet-5-5".into());
        c_old.metrics.cache_read = None;
        c_old.cost_per_turn = false;
        c_old.metrics.duration_ms = 5_000;
        store.save_turn(&c_old).unwrap();

        let mut x_old = seed_turn("x-old", "codex", old_at, 500_000, 10_000, None);
        x_old.session = codex_sess.into();
        x_old.metrics.model = Some("gpt-6.2-sol".into());
        x_old.metrics.cache_read = None;
        x_old.cost_per_turn = false;
        x_old.metrics.duration_ms = 5_000;
        store.save_turn(&x_old).unwrap();

        let mut x_gone = seed_turn("x-gone", "codex", old_at, 100_000, 5_000, None);
        x_gone.session = gone_sess.into();
        x_gone.metrics.model = Some("gpt-6.2-sol".into());
        x_gone.metrics.cache_read = None;
        x_gone.cost_per_turn = false;
        store.save_turn(&x_gone).unwrap();

        let mut unpriced = seed_turn("unp", "antigravity", now, 5_000, 1_000, None);
        unpriced.metrics.model = Some("custom-unpriced-v1".into());
        unpriced.metrics.cache_read = Some(0);
        store.save_turn(&unpriced).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));

    open_usage(&mut app);
    pick_period(&mut app, 3);
    // Wait until background backfill finishes and refreshes Usage: total tokens include filled 42k Claude cache.
    wait_until(&mut app, |app| {
        label(app, "usage.total.turns").as_deref() == Some("Turns: 4")
            && label(app, "usage.total.cost").as_deref() == Some("Cost: ~$0.26")
            && app
                .find("usage.total.cost")
                .and_then(|e| e.description().map(String::from))
                .is_some_and(|d| {
                    d.contains("not counted: custom-unpriced-v1")
                        && d.contains("1 turn cost unknown")
                })
    });
    assert_eq!(
        label(&mut app, "usage.total.tokens").as_deref(),
        Some("Tokens: 664.5k")
    );

    // Switch to Chats grouping to verify the unfillable record shows tokens and `cost unknown`.
    app.update(|w, cx| w.within("usage.group").click(("option", 5usize), cx));
    wait_until(&mut app, |app| {
        (0..4usize).any(|i| {
            label(app, ("usage.row", i))
                .is_some_and(|s| s.contains("105.0k tokens") && s.contains("cost unknown"))
        })
    });
}

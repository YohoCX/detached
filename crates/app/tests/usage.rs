use std::fs;

use crate::common::*;
use detached_core::adapters::CLAUDE;
use detached_core::backend::{Limit, StopReason};
use detached_core::limits;
use detached_core::run_record::{LimitShare, Metrics, Store, TurnKind, TurnOutcome, TurnRecord};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, TestAppContext, VisualTestContext, px, size};

const DAY_MS: i64 = 86_400_000;

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id)?.label().map(String::from)
}

fn pick_period(app: &mut VisualTestContext, index: usize) {
    app.update(|w, cx| w.within("usage.period").click(index, cx));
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
        scope: None,
        effort: None,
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
            used: 42.,
            resets: None,
            read_at: detached_core::os::now_ms(),
        };
        limits::record(&sb.state, CLAUDE.id, None, std::slice::from_ref(&window)).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));

    // Clicking the left rail's quota line opens the Usage screen.
    wait_until(&mut app, |app| {
        label(app, "rail.limit.claude.Week").is_some()
    });
    app.click("rail.limit.claude.Week");
    wait_until(&mut app, |app| {
        label(app, "usage.total.turns").as_deref() == Some("Turns: 2")
    });

    // Default 30d period shows both recent turns and provider rows.
    assert_eq!(
        label(&mut app, "usage.total.tokens").as_deref(),
        Some("Tokens: 3,600")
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
    for mode in [ui::theme::Mode::Light, ui::theme::Mode::Dark] {
        app.update(|w, cx| ui::theme::set_mode(mode, w, cx));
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
    app.update(detached_app::usage::open_screen);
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
        .find(("usage.price.row", 0usize))
        .unwrap()
        .description()
        .unwrap()
        .to_owned();
    assert!(unk_desc.contains("Unpriced"), "{unk_desc}");
    let sol_desc = app
        .find(("usage.price.row", 1usize))
        .unwrap()
        .description()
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
        .find(("usage.price.row", 1usize))
        .unwrap()
        .description()
        .unwrap()
        .to_owned();
    assert!(
        overridden_desc.contains("in $20.00") && overridden_desc.contains("overridden"),
        "{overridden_desc}"
    );

    // Close Settings, reopen Usage, and check the report reflects the overridden cost.
    app.press("escape");
    app.update(detached_app::usage::open_screen);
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
    app.update(detached_app::usage::open_screen);
    wait_until(&mut app, |app| {
        label(app, "usage.total.cost").as_deref() == Some("Cost: ~$7.00")
    });

    // Pick a seen model from the select (no free-text model id) and save an override.
    app.click("usage.pricing");
    wait_until(&mut app, |app| app.find("usage.price.model").is_some());
    app.click("usage.price.model");
    wait_until(&mut app, |app| app.find("option:gpt-6.2-sol").is_some());
    app.click("option:gpt-6.2-sol");
    app.click("usage.price.input");
    app.press("secondary-a");
    app.input("10");
    app.click("usage.price.output");
    app.press("secondary-a");
    app.input("20");
    app.click("usage.price.add");
    wait_until(&mut app, |app| {
        app.find(("usage.price.reset", 1usize)).is_some()
    });
    app.press("escape");
    app.update(detached_app::usage::open_screen);
    wait_until(&mut app, |app| {
        label(app, "usage.total.cost").as_deref() == Some("Cost: ~$20.00")
    });

    // Inline override and reset on the selected model refresh the form rates.
    app.click("usage.pricing");
    wait_until(&mut app, |app| {
        label(app, ("usage.price.row", 0usize)).as_deref() == Some("codex-auto-review")
    });
    app.click(("usage.price.override", 0usize));
    wait_until(&mut app, |app| {
        app.find("usage.price.inline.input").is_some()
    });
    app.click("usage.price.inline.input");
    app.press("secondary-a");
    app.input("5");
    app.click("usage.price.inline.save");
    wait_until(&mut app, |app| {
        app.find("usage.price.input")
            .is_some_and(|e| e.value() == Some("5.00"))
    });
    app.click(("usage.price.reset", 0usize));
    wait_until(&mut app, |app| {
        app.find("usage.price.input")
            .is_some_and(|e| e.value() == Some(""))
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
    app.update(detached_app::usage::open_screen);
    wait_until(&mut app, |app| app.find("usage.pricing").is_some());
    app.click("usage.pricing");
    wait_until(&mut app, |app| {
        label(app, ("usage.price.row", 1usize)).as_deref() == Some("opus")
    });
    let desc = app
        .find(("usage.price.row", 1usize))
        .unwrap()
        .description()
        .unwrap()
        .to_owned();
    assert!(
        desc.contains("in $3.00") && desc.contains("overridden (claude-opus-5-5)"),
        "{desc}"
    );
}

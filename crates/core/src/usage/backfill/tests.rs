use serde_json::json;

use super::*;
use crate::backend::StopReason;
use crate::git::testutil::Sandbox;
use crate::run_record::{Store, TurnKind, TurnOutcome};
use crate::usage::{Period, report_at};

const CODEX: &str = "00000000-0000-0000-0000-000000000001";
const GONE: &str = "00000000-0000-0000-0000-000000000099";

fn at(time: &str) -> i64 {
    utc::rfc3339_ms(&format!("2026-12-17T10:{time}Z")).unwrap()
}

/// A turn of ten seconds as the versions before the cache saved it.
fn old(id: &str, provider: &str, session: &str, end: &str, tokens: (u64, u64)) -> TurnRecord {
    let model = match provider {
        "claude" => "claude-sonnet-5-5",
        _ => "gpt-6.2-sol",
    };
    TurnRecord {
        id: id.into(),
        session: session.into(),
        provider: provider.into(),
        kind: TurnKind::Chat,
        finished_at_ms: at(end),
        metrics: Metrics {
            model: Some(model.into()),
            tokens: Some(tokens),
            duration_ms: 10_000,
            ..Metrics::default()
        },
        outcome: TurnOutcome::Stopped(StopReason::EndTurn),
        cost: None,
        cost_per_turn: false,
        scope: None,
        effort: None,
        mission: None,
    }
}

/// A line of Claude's log: input, output, cache read and written.
fn said(time: &str, id: &str, [input, output, read, write]: [u64; 4]) -> Value {
    json!({
        "type": "assistant", "isSidechain": false, "timestamp": format!("2026-12-17T10:{time}Z"),
        "message": {"id": id, "usage": {"input_tokens": input, "output_tokens": output,
            "cache_read_input_tokens": read, "cache_creation_input_tokens": write}}
    })
}

/// A line of Codex's log: input, output and cached input, in all and of the last call.
fn counted(time: &str, total: [u64; 3], last: [u64; 3]) -> Value {
    let usage = |[input, output, cached]: [u64; 3]| json!({"input_tokens": input, "output_tokens": output, "cached_input_tokens": cached});
    json!({
        "type": "event_msg", "timestamp": format!("2026-12-17T10:{time}Z"),
        "payload": {"type": "token_count",
            "info": {"total_token_usage": usage(total), "last_token_usage": usage(last)}}
    })
}

fn write(path: &Path, rows: &[Value]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let text: String = rows.iter().map(|row| format!("{row}\n")).collect();
    fs::write(path, text).unwrap();
}

fn agents(sb: &Sandbox, claude: &[Value], codex: &[Value]) {
    let mut env = sb.state.env.write().unwrap();
    for (var, dir) in [("CLAUDE_CONFIG_DIR", "claude"), ("CODEX_HOME", "codex")] {
        let dir = sb.path(dir).display().to_string();
        env.vars.push((var.into(), dir));
    }
    write(&sb.path("claude/projects/p/chat.jsonl"), claude);
    let log = format!("codex/sessions/2026/12/17/rollout-2026-12-17T10-00-00-{CODEX}.jsonl");
    write(&sb.path(&log), codex);
}

/// What each saved turn holds: tokens, cache read and written.
fn cache(turns: &[TurnRecord], id: &str) -> (Option<(u64, u64)>, Option<u64>, Option<u64>) {
    let m = &turns.iter().find(|t| t.id == id).unwrap().metrics;
    (m.tokens, m.cache_read, m.cache_write)
}

#[test]
fn old_turns_get_their_cache_once_in_the_repository_and_in_the_summaries() {
    let sb = Sandbox::new();
    let mut side = said("00:06.000", "side", [7, 7, 7, 7]);
    side["isSidechain"] = true.into();
    let claude = [
        said("00:05.000", "m1", [100, 1, 4_000, 500]),
        side,
        said("00:06.000", "m1", [100, 40, 4_000, 500]),
        said("00:09.000", "m2", [50, 20, 6_000, 0]),
        said("00:12.000", "m3", [3, 9, 70, 0]),
    ];
    let codex = [
        // A resumed chat: its first total holds the calls of before.
        counted("00:05.000", [90_000, 900, 80_000], [20_000, 400, 18_000]),
        counted(
            "00:08.000",
            [120_000, 1_500, 107_000],
            [30_000, 600, 27_000],
        ),
        counted(
            "00:09.000",
            [120_000, 1_500, 107_000],
            [30_000, 600, 27_000],
        ),
    ];
    agents(&sb, &claude, &codex);
    let repo = sb.path("repo");
    fs::create_dir_all(&repo).unwrap();
    sb.git(&repo, &["init", "-q"]);
    let ws = sb.dir.path().display().to_string();
    sb.state.add_folder(None, ws).unwrap();
    let store = Store::open(&sb.state, &repo).unwrap();
    let mut kept = old("kept", "claude", "chat", "00:20.000", (999, 9));
    kept.metrics.cache_read = Some(1);
    for turn in [
        old("c1", "claude", "chat", "00:10.000", (150, 60)),
        old("c2", "claude", "chat", "00:13.000", (3, 9)),
        kept,
        old("x1", "codex", CODEX, "00:10.000", (50_000, 1_000)),
        old("gone", "codex", GONE, "00:10.000", (80_000, 2_000)),
    ] {
        store.save_turn(&turn).unwrap();
    }
    let mut files = saved_turns(&sb.state).unwrap();
    let kept: Vec<_> = (files.remove(&("claude".into(), "chat".into())).unwrap())
        .into_iter()
        .filter(|(_, turn)| turn.id == "kept")
        .map(|(path, _)| (fs::read(&path).unwrap(), path))
        .collect();
    assert_eq!(kept.len(), 2);

    let before = report_at(&sb.state, Period::All, 0).unwrap().totals;
    assert_eq!((before.unknown_cost_turns, before.turns), (4, 5));
    assert_eq!(backfill_once(&sb.state).unwrap(), 6);
    let turns = store.turns().unwrap();
    assert_eq!(turns.len(), 5);
    let summaries: Vec<_> = saved_turns(&sb.state)
        .unwrap()
        .into_values()
        .flatten()
        .filter(|(path, _)| path.starts_with(summary::dir(&sb.state).unwrap()))
        .map(|(_, turn)| turn)
        .collect();
    for turns in [&turns, &summaries] {
        assert_eq!(
            cache(turns, "c1"),
            (Some((150, 60)), Some(10_000), Some(500))
        );
        assert_eq!(cache(turns, "c2"), (Some((3, 9)), Some(70), Some(0)));
        assert_eq!(
            cache(turns, "x1"),
            (Some((5_000, 1_000)), Some(45_000), None)
        );
        assert_eq!(cache(turns, "gone"), (Some((80_000, 2_000)), None, None));
    }
    for (bytes, path) in kept {
        assert_eq!(fs::read(path).unwrap(), bytes);
    }

    let report = report_at(&sb.state, Period::All, 0).unwrap();
    assert_eq!(report.totals.unknown_cost_turns, 1);
    let cost = |id| {
        let chat = report.by_session.iter().find(|s| s.id == id).unwrap();
        chat.totals.estimated_cost
    };
    assert!((cost(CODEX).unwrap() - 0.0245).abs() < 1e-9);
    assert_eq!(cost(GONE), None);

    let late = old("late", "codex", CODEX, "00:10.000", (50_000, 1_000));
    store.save_turn(&late).unwrap();
    assert_eq!(backfill_once(&sb.state).unwrap(), 0);
}

#[test]
fn a_run_that_was_cut_goes_on_and_a_turn_that_does_not_add_up_stays_as_it_was() {
    let sb = Sandbox::new();
    let claude = [
        said("00:05.000", "m1", [100, 40, 4_000, 0]),
        said("00:15.000", "m2", [30, 5, 5_000, 0]),
        said("00:16.000", "m3", [30, 5, 6_000, 0]),
    ];
    let codex = [
        counted("00:05.000", [500, 50, 400], [500, 50, 400]),
        // The count starts anew after a compaction.
        counted("00:15.000", [200, 20, 100], [200, 20, 100]),
    ];
    agents(&sb, &claude, &codex);
    let store = Store::open_global(&sb.state).unwrap();
    let mut done = old("c1", "claude", "chat", "00:10.000", (100, 40));
    done.metrics.cache_read = Some(4_000);
    let turns = [
        done,
        old("c2", "claude", "chat", "00:20.000", (30, 5)),
        old("x1", "codex", CODEX, "00:10.000", (500, 51)),
        old("x2", "codex", CODEX, "00:20.000", (200, 20)),
    ];
    for turn in &turns {
        store.save_turn(turn).unwrap();
    }
    assert_eq!(backfill_once(&sb.state).unwrap(), 1);
    let saved = store.turns().unwrap();
    for turn in &turns[..3] {
        assert!(saved.contains(turn), "{}", turn.id);
    }
    assert_eq!(cache(&saved, "x2"), (Some((100, 20)), Some(100), None));
}

#[test]
fn a_file_that_changed_or_went_meanwhile_is_left_alone() {
    let sb = Sandbox::new();
    let turn = old("t", "claude", "chat", "00:10.000", (1, 1));
    let filled = Metrics {
        cache_read: Some(5),
        ..turn.metrics.clone()
    };
    let path = sb.path("run-t.json");
    let mut now = turn.clone();
    now.cost = Some(1.);
    let bytes = serde_json::to_vec(&now).unwrap();
    fs::write(&path, &bytes).unwrap();
    assert!(!fill(&path, &turn, &filled).unwrap());
    assert_eq!(fs::read(&path).unwrap(), bytes);
    fs::remove_file(&path).unwrap();
    assert!(fill(&path, &turn, &filled).is_err());
    assert!(!path.exists());
}

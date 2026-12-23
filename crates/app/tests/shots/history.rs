//! History with missions of a few weeks: the list, a mission that is read, a deleted one, Usage.

use std::path::Path;

use detached_core::backend::StopReason;
use detached_core::git::testutil::Sandbox;
use detached_core::os::now_ms;
use detached_core::run_record::{Metrics, Store, TurnKind, TurnOutcome, TurnRecord};
use detached_core::state::Cancel;
use detached_core::{chat_index, sessions};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, HeadlessAppContext};
use serde_json::json;

use super::{save, shows, wait_until};

const DAY_MS: i64 = 86_400_000;
/// Name, repository, days since its last turn, its state and spending.
const MISSIONS: [(&str, &str, i64, &str, u64, f64); 7] = [
    (
        "Faster search in long lists",
        "search",
        0,
        "live",
        1_840_000,
        6.42,
    ),
    (
        "Sign in with a passkey",
        "accounts",
        1,
        "live",
        920_000,
        3.1,
    ),
    (
        "Move billing to the new API",
        "billing",
        3,
        "archived",
        7_310_000,
        24.75,
    ),
    ("Flaky tests in CI", "search", 6, "archived", 410_000, 1.28),
    (
        "Docs for the public API",
        "docs",
        9,
        "deleted",
        230_000,
        0.64,
    ),
    (
        "Rename accounts to profiles",
        "accounts",
        16,
        "deleted",
        3_050_000,
        9.87,
    ),
    (
        "Try a smaller image",
        "billing",
        24,
        "archived",
        88_000,
        0.19,
    ),
];

pub fn seed(sb: &Sandbox, claude: &Path) {
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    let store = Store::open_global(&sb.state).unwrap();
    for (n, (name, repo, days, state, tokens, cost)) in MISSIONS.into_iter().enumerate() {
        let main = sb.path(&format!("repos/{repo}"));
        if !main.exists() {
            std::fs::create_dir_all(&main).unwrap();
            sb.git(&main, &["init", "-q"]);
            sb.commit(&main, "README.md", "hello\n", "initial");
        }
        let tree = sb.path(&format!("trees/{n}"));
        let path = tree.display().to_string();
        sb.git(
            &main,
            &["worktree", "add", "-q", "-b", &format!("work-{n}"), &path],
        );
        let set = sessions::adopt(&sb.state, &ws, name, std::slice::from_ref(&path)).unwrap();
        let at = now_ms() as i64 - days * DAY_MS;
        for part in 0..3 {
            let turn = TurnRecord {
                id: format!("{n}-{part}"),
                session: format!("chat-{n}"),
                provider: if n % 3 == 1 { "codex" } else { "claude" }.into(),
                kind: TurnKind::Chat,
                finished_at_ms: at - part * DAY_MS,
                metrics: Metrics {
                    model: Some(
                        if n % 3 == 1 {
                            "gpt-6.2-sol"
                        } else {
                            "claude-opus-5"
                        }
                        .into(),
                    ),
                    tokens: Some((tokens / 3, tokens / 60)),
                    cache_read: Some(tokens / 4),
                    cache_write: None,
                    duration_ms: 240_000,
                    limit_share: vec![],
                },
                outcome: TurnOutcome::Stopped(StopReason::EndTurn),
                cost: Some(cost / 3.),
                cost_per_turn: true,
                scope: None,
                effort: None,
                mission: Some(set.id.clone()),
            };
            store.save_turn(&turn).unwrap();
        }
        if state != "live" {
            transcript(sb, claude, &tree, n);
            sessions::archive(&sb.state, &ws, &set.id).unwrap();
        }
        if state == "deleted" {
            sessions::delete_checkouts(&sb.state, &ws, &set.id, &Cancel::default()).unwrap();
            sessions::delete_record(&sb.state, &ws, &set.id).unwrap();
        }
    }
}

fn transcript(sb: &Sandbox, claude: &Path, tree: &Path, n: usize) {
    let real = detached_core::os::canonical(tree).unwrap();
    let plain = |c: char| if c.is_ascii_alphanumeric() { c } else { '-' };
    let project: String = real.display().to_string().chars().map(plain).collect();
    let id = format!("38d60b10-15d8-4def-a954-2ffb2854210{n}");
    let line = |uuid: &str, parent: Option<&str>, role: &str, content: serde_json::Value| {
        json!({"type": role, "uuid": uuid, "parentUuid": parent, "sessionId": id,
               "message": {"role": role, "content": content}})
        .to_string()
    };
    let text = "Billing now calls the new API everywhere.\n\n- **Invoices** and refunds moved, the \
                old client is gone.\n- Retries keep their `Idempotency-Key`.\n\n```rust\nlet key = \
                invoice.idempotency_key();\nclient.post(\"/v2/invoices\").key(key).send()?;\n```\n\n\
                All 214 tests pass.";
    let read = json!([{"type": "tool_use", "id": "t", "name": "Read", "input": {"file_path": "README.md"}}]);
    let result = json!([{"type": "tool_result", "tool_use_id": "t", "content": "hello"}]);
    let lines = [
        line(
            "a",
            None,
            "user",
            "Move billing to the new API, one endpoint at a time.".into(),
        ),
        line("b", Some("a"), "assistant", read),
        line("c", Some("b"), "user", result),
        line(
            "d",
            Some("c"),
            "assistant",
            json!([{"type": "text", "text": text}]),
        ),
        line(
            "e",
            Some("d"),
            "user",
            "Good. What about refunds in flight?".into(),
        ),
        line(
            "f",
            Some("e"),
            "assistant",
            json!([{"type": "text",
            "text": "They finish on the old one: the switch looks at when a refund was opened."}]),
        ),
    ];
    let dir = claude.join("projects").join(project);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{id}.jsonl")), lines.join("\n") + "\n").unwrap();
    chat_index::created_in(&sb.state, &id, "claude", tree.to_str()).unwrap();
}

pub fn draw(cx: &mut HeadlessAppContext, window: AnyWindowHandle, out: &Path) {
    let act = |cx: &mut HeadlessAppContext, action: &str| {
        cx.update_window(window, |_, w, cx| {
            detached_app::actions::dispatch(w, cx, action)
        })
        .unwrap();
    };
    let open = |cx: &mut HeadlessAppContext, name: &str| {
        let row = (0usize..MISSIONS.len())
            .find(|n| shows(cx, window, ("history.mission", *n).into(), name))
            .unwrap();
        cx.update_window(window, |_, w, cx| w.click(("history.mission", row), cx))
            .unwrap();
    };
    act(cx, "session.archive");
    wait_until(cx, |cx| {
        shows(cx, window, "history.total".into(), "7 missions")
    });
    save(cx, window, out, "history");
    open(cx, "Docs for the public API");
    save(cx, window, out, "history-deleted");
    act(cx, "session.archive");
    open(cx, "Move billing");
    wait_until(cx, |cx| {
        shows(cx, window, ("archive.message", 2usize).into(), "Billing")
    });
    save(cx, window, out, "history-read");
    act(cx, "panel.usage");
    wait_until(cx, |cx| shows(cx, window, "usage.total.turns".into(), "21"));
    save(cx, window, out, "history-usage");
}

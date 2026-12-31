#[cfg(unix)]
use std::io::BufRead;
use std::sync::mpsc::Receiver;
#[cfg(unix)]
use std::time::Instant;

use super::asks::{always_rule, canonical};
use super::prompt::content;
use super::*;
use crate::adapters::testutil::Fixture;
use crate::adapters::{BLOCK, CLAUDE, CliRule};
use crate::backend::{self as b, Cause, Part, Probe};
use crate::git::testutil::Sandbox;

struct Run {
    sb: Sandbox,
    repo: String,
}

/// A sandbox with a repo and `fake_claude` as Claude's CLI; the manifest's names are its own
/// folder or empty, so nothing of the caller's login or cloud reaches it.
fn boot() -> Run {
    let Sandbox { dir, mut state } = Sandbox::new();
    let repo = dir.path().join("repo");
    let config = dir.path().join("claude-config");
    for d in [&repo, &config] {
        std::fs::create_dir_all(d).unwrap();
    }
    let env = state.env.get_mut().unwrap();
    env.vars
        .push(("CLAUDE_CONFIG_DIR".into(), config.display().to_string()));
    for k in CLAUDE.env.iter().chain(crate::proc::NETWORK) {
        if !env.vars.iter().any(|(n, _)| n == k) {
            env.vars.push((k.to_string(), String::new()));
        }
    }
    let fake = crate::testutil::claude::fake().display().to_string();
    let agents = adapters::Config {
        cli: [(CLAUDE.id.into(), fake)].into(),
        codex: false,
        ..adapters::Config::default()
    };
    state.set_block(BLOCK, agents).unwrap();
    let repo = repo.display().to_string();
    Run {
        sb: Sandbox { dir, state },
        repo,
    }
}

type Open = (Box<dyn backend::Session>, Receiver<Event>);

fn open(run: &Run, spec: &Spec) -> Result<Open> {
    let (tx, rx) = mpsc::channel();
    let s = backend().open(&run.sb.state, spec, Box::new(move |e| _ = tx.send(e)))?;
    Ok((s, rx))
}

fn chat(run: &Run) -> Spec {
    Spec::new(&CLAUDE, &run.repo, Kind::Chat)
}

#[test]
fn a_session_chat_passes_its_checkout_flags_at_open_and_resume() {
    let mut spec = Spec::new(&CLAUDE, "/scratch", Kind::Chat);
    spec.session_chat = true;
    spec.trusted = true;
    spec.extra_dirs = vec!["/checkouts/api".into(), "/checkouts/web".into()];
    for resume in [false, true] {
        let args = flags(&spec, "test-id", resume, BTreeSet::new()).unwrap();
        let added: Vec<_> = args
            .windows(2)
            .filter(|a| a[0] == "--add-dir")
            .map(|a| a[1].as_str())
            .collect();
        assert_eq!(added, ["/checkouts/api", "/checkouts/web"]);
        assert_eq!(after(&args, "--setting-sources"), Some("user,project"));
        assert_eq!(
            after(&args, "--append-system-prompt"),
            spec.instructions().as_deref()
        );
    }
    spec.trusted = false;
    let args = flags(&spec, "test-id", false, BTreeSet::new()).unwrap();
    assert_eq!(after(&args, "--setting-sources"), Some("user"));
    assert!(!args.iter().any(|a| a == "--add-dir"));
}

#[test]
fn knowledge_roots_pass_add_dir_deny_rules_and_prompt_context() {
    let run = boot();
    let kb = run.sb.path("kb-docs");
    std::fs::create_dir_all(&kb).unwrap();
    let kb_str = kb.display().to_string();
    let mut spec = chat(&run);
    spec.trusted = true;
    spec.knowledge = vec![backend::KnowledgeRoot {
        name: "kb-docs".into(),
        path: kb_str.clone(),
    }];
    let s = open(&run, &spec).unwrap();
    let (argv, _) = turn(&s, "argv");
    drop(s);

    let args: Vec<String> = serde_json::from_str(&argv).expect("argv json");
    assert!(
        args.windows(2)
            .any(|w| w[0] == "--add-dir" && w[1] == kb_str),
        "{args:?}"
    );
    let rule = rule_path(&kb);
    let disallowed = args
        .iter()
        .find(|a| a.starts_with("--disallowedTools="))
        .expect("disallowedTools");
    for tool in ["Edit", "Write", "MultiEdit", "NotebookEdit"] {
        assert!(
            disallowed.contains(&format!("{tool}({rule}/**)")),
            "{disallowed}"
        );
    }
    assert!(
        disallowed.contains(&format!("Bash(rm *{kb_str}*)")),
        "{disallowed}"
    );
    let prompt = after(&args, "--append-system-prompt").expect("system prompt");
    assert!(
        prompt.contains(&format!("Knowledge base, read only: kb-docs — {kb_str}")),
        "{prompt}"
    );
}

/// Events until `end` holds for the text said so far and one event, which is kept.
fn until(rx: &Receiver<Event>, end: impl Fn(&str, &Event) -> bool) -> (String, Vec<Event>) {
    let (mut said, mut all) = (String::new(), vec![]);
    loop {
        let e = rx.recv_timeout(WAIT).expect("an event");
        if let Event::Update(Update::Text(t)) = &e {
            said.push_str(t);
        }
        let done = end(&said, &e);
        all.push(e);
        if done {
            return (said, all);
        }
    }
}

fn turn(s: &Open, prompt: &str) -> (String, Vec<Event>) {
    s.0.prompt(&prompt.into()).unwrap();
    until(&s.1, |_, e| matches!(e, Event::Ended(..)))
}

#[test]
fn an_unknown_frame_and_an_unsupported_request_leave_the_session_running() {
    let run = boot();
    let s = open(&run, &chat(&run)).unwrap();
    let (said, events) = turn(&s, "lack get_context_usage;noise;say still here");
    assert_eq!(said, "noise error still here");
    let lacks = |e: &Event| matches!(e, Event::Update(Update::Lacks(Piece::Context)));
    assert!(events.iter().any(lacks));
    assert!(matches!(events.last(), Some(Event::Ended(Ok(_), _))));
    let (said, events) = turn(&s, "say again");
    assert_eq!(said, "again");
    let usage = |e: &Event| matches!(e, Event::Update(Update::Usage { .. }));
    assert!(!events.iter().any(usage));
}

#[test]
fn a_context_usage_the_cli_answers_late_does_not_hold_back_the_end_of_the_turn() {
    let run = boot();
    let config = run.sb.dir.path().join("claude-config");
    std::fs::write(config.join("fake.json"), r#"{"context_wait":"go"}"#).unwrap();
    let s = open(&run, &chat(&run)).unwrap();
    let (said, events) = turn(&s, "say done");
    assert_eq!(said, "done");
    assert!(matches!(events.last(), Some(Event::Ended(Ok(_), _))));
    std::fs::write(config.join("go"), "").unwrap();
    let (_, events) = until(&s.1, |_, e| {
        matches!(e, Event::Update(Update::Usage { .. }))
    });
    assert!(!events.iter().any(|e| matches!(e, Event::Ended(..))));
}

#[test]
fn a_turn_the_cli_begins_before_the_last_one_ended_is_announced_after_it() {
    let run = boot();
    let config = run.sb.dir.path().join("claude-config");
    std::fs::write(config.join("fake.json"), r#"{"context_wait":"go"}"#).unwrap();
    std::fs::write(config.join("own"), "").unwrap();
    let s = open(&run, &chat(&run)).unwrap();
    let (_, events) = turn(&s, "say a\nfake-own: say b");
    let began = |e: &Event| matches!(e, Event::Update(Update::TurnBegan));
    assert!(!events.iter().any(began));
    let (_, events) = until(&s.1, |_, e| matches!(e, Event::Ended(..)));
    assert!(events.first().is_some_and(began));
    std::fs::write(config.join("go"), "").unwrap();
}

#[test]
fn overlapping_turn_ends_drain_in_wire_order_with_turn_began_between_them() {
    let (tx, rx) = mpsc::channel();
    let mut st = State {
        sink: Some(Box::new(move |e| _ = tx.send(e))),
        ..State::default()
    };
    st.ending.push_back(Ending {
        id: 1,
        done: None,
        began: true,
    });
    st.ending.push_back(Ending {
        id: 2,
        done: None,
        began: false,
    });
    let mk = |tokens| {
        Ok(Turn {
            stop: StopReason::EndTurn,
            tokens: Some((tokens, 1)),
            cache_read: None,
            cache_write: None,
        })
    };
    st.end(2, mk(200), TurnConfig::default());
    assert!(rx.try_recv().is_err());
    st.end(1, mk(100), TurnConfig::default());
    let events: Vec<_> = rx.try_iter().collect();
    assert_eq!(events.len(), 3);
    assert!(matches!(
        &events[0],
        Event::Ended(
            Ok(Turn {
                tokens: Some((100, 1)),
                ..
            }),
            _
        )
    ));
    assert!(matches!(&events[1], Event::Update(Update::TurnBegan)));
    assert!(matches!(
        &events[2],
        Event::Ended(
            Ok(Turn {
                tokens: Some((200, 1)),
                ..
            }),
            _
        )
    ));
}

#[test]
fn a_result_without_an_assistant_message_reports_the_init_model_and_failed_turn_usage() {
    let run = boot();
    std::fs::write(
        run.sb.dir.path().join("claude-config/fake.json"),
        r#"{"actual_model":"claude-opus-routed"}"#,
    )
    .unwrap();
    let mut spec = chat(&run);
    spec.model = Some("opus".into());
    let s = open(&run, &spec).unwrap();
    let (_, events) = turn(&s, "fail before an answer");
    assert!(events.iter().any(|e| matches!(
        e,
        Event::Update(Update::TurnUsage {
            tokens: Some((100, 10)),
            ..
        })
    )));
    assert!(matches!(events.last(), Some(Event::Ended(Err(_), config))
        if config.model.as_deref() == Some("claude-opus-routed")));
}

#[test]
fn only_a_passing_api_failure_is_transient() {
    let run = boot();
    let s = open(&run, &chat(&run)).unwrap();
    let cause = |step: &str| match turn(&s, step).1.last() {
        Some(Event::Ended(Err(f), _)) => f.cause,
        _ => panic!("the turn did not fail"),
    };
    let transient = Some(Cause::Transient);
    assert_eq!(cause("api-error 529 API Error: Overloaded"), transient);
    assert_eq!(cause("api-error 503 upstream"), transient);
    assert_eq!(cause("fail API Error: Connection error."), transient);
    assert_eq!(cause("fail Request timed out"), transient);
    assert_eq!(cause("api-error 401 Invalid API key"), None);
    assert_eq!(
        cause("api-error 400 API Error: overloaded prompt is too long"),
        None
    );
    assert_eq!(cause("fail Prompt is too long"), None);
    assert_eq!(cause("fail Credit balance is too low"), None);
}

#[test]
fn a_rate_limit_reset_is_attached_to_its_failed_turn_only() {
    let run = boot();
    let s = open(&run, &chat(&run)).unwrap();
    let (_, events) = turn(&s, "limited-until 1800000000");
    assert!(matches!(events.last(), Some(Event::Ended(Err(f), _))
        if f.cause == Some(Cause::RateLimited { resets: 1_800_000_000_000 })));
    let (_, events) = turn(&s, "fail again");
    assert!(matches!(events.last(), Some(Event::Ended(Err(f), _)) if f.cause.is_none()));
    assert_eq!(
        rejected_reset(&json!({"status": "allowed_warning", "resetsAt": 1800000000})),
        None
    );
}

#[test]
fn a_refused_effort_switch_keeps_the_effort_the_turn_used() {
    let run = boot();
    std::fs::write(
        run.sb.dir.path().join("claude-config/fake.json"),
        r#"{"effort_ack_after_prompt":true}"#,
    )
    .unwrap();
    let mut spec = chat(&run);
    spec.effort = Some("low".into());
    let s = open(&run, &spec).unwrap();
    turn(&s, "lack apply_flag_settings");
    s.0.set(Setting::Effort("high".into())).unwrap();
    let (said, events) = turn(&s, "effort");
    assert_eq!(said, "effort low");
    assert!(matches!(events.last(), Some(Event::Ended(Ok(_), config))
        if config.effort.as_deref() == Some("low")));
}

#[test]
fn a_cli_gone_mid_turn_ends_its_own_session_and_no_other() {
    let run = boot();
    let (a, b) = (
        open(&run, &chat(&run)).unwrap(),
        open(&run, &chat(&run)).unwrap(),
    );
    a.0.prompt(&"die".into()).unwrap();
    let (_, events) = until(&a.1, |_, e| matches!(e, Event::Exited(_) | Event::Closed));
    let Some(Event::Exited(x)) = events.last() else {
        panic!("not an exit");
    };
    assert_eq!(x.code, Some(3));
    assert!(x.stderr.contains("died mid-turn"), "{}", x.stderr);
    assert_eq!(turn(&b, "say still here").0, "still here");
}

/// Elsewhere the leash holds the output open for as long as the CLI lives.
#[cfg(windows)]
#[test]
fn a_cli_that_lives_on_without_its_output_is_ended() {
    let run = boot();
    let s = open(&run, &chat(&run)).unwrap();
    s.0.prompt(&"mute;hang".into()).unwrap();
    until(&s.1, |_, e| matches!(e, Event::Exited(_)));
}

#[test]
fn a_model_the_cli_does_not_offer_is_refused() {
    let run = boot();
    let mut spec = chat(&run);
    spec.model = Some("nonsense".into());
    let e = open(&run, &spec).err().unwrap().to_string();
    assert!(e.contains("nonsense"), "{e}");
    let s = open(&run, &chat(&run)).unwrap();
    assert!(s.0.set(Setting::Model("nonsense".into())).is_err());
    s.0.set(Setting::Model("haiku".into())).unwrap();
    let (_, events) = until(&s.1, |_, e| matches!(e, Event::Update(Update::Config(_))));
    let Some(Event::Update(Update::Config(config))) = events.last() else {
        unreachable!()
    };
    assert!(config.iter().any(|c| c.id == "model" && c.value == "haiku"));
    assert_eq!(turn(&s, "model").0, "haiku default");
}

#[test]
fn a_mode_ack_reports_the_cli_s_refusal() {
    let run = boot();
    std::fs::write(
        run.sb.dir.path().join("claude-config/fake.json"),
        r#"{"refuse_mode":"default"}"#,
    )
    .unwrap();
    let mut spec = chat(&run);
    spec.mode = "auto".into();
    let s = open(&run, &spec).unwrap();
    let (ack, result) = mpsc::channel();
    s.0.set_with_ack(
        Setting::Mode("ask".into()),
        Some(Box::new(move |r| _ = ack.send(r))),
    )
    .unwrap();
    assert_eq!(
        result.recv_timeout(WAIT).unwrap().unwrap_err(),
        "unsupported_request: set_permission_mode"
    );
    assert_eq!(turn(&s, "model").0, "default auto");
}

#[test]
fn a_mode_claude_does_not_offer_is_refused() {
    let run = boot();
    for bad in ["nonsense", "dontAsk", "", "full", "bypassPermissions"] {
        let mut spec = chat(&run);
        spec.mode = bad.into();
        let e = open(&run, &spec).err().unwrap().to_string();
        assert!(e.contains("no mode") && e.contains(bad), "{bad:?}: {e}");
        assert!(flags(&spec, "s1", false, Default::default()).is_err());
    }
    for full in ["full", "bypassPermissions"] {
        let mut untrusted = Spec::new(&CLAUDE, &run.repo, Kind::Untrusted);
        untrusted.mode = full.into();
        assert!(flags(&untrusted, "s1", false, Default::default()).is_err());

        let mut trusted_chat = chat(&run);
        (trusted_chat.trusted, trusted_chat.mode) = (true, full.into());
        let a = flags(&trusted_chat, "s1", false, Default::default()).unwrap();
        assert_eq!(after(&a, "--permission-mode"), Some("bypassPermissions"));

        let mut verifier = Spec::new(&CLAUDE, &run.repo, Kind::Verifier);
        verifier.mode = full.into();
        let a = flags(&verifier, "s1", false, Default::default()).unwrap();
        assert_eq!(after(&a, "--permission-mode"), Some("bypassPermissions"));
    }

    let s = open(&run, &chat(&run)).unwrap();
    let Ok(Event::Opened(opened)) = s.1.recv() else {
        panic!("not opened");
    };
    let modes = opened.config.iter().find(|c| c.id == "mode").unwrap();
    assert_eq!(modes.values, ["auto", "edits", "plan", "ask"]);

    for bad in ["nonsense", "dontAsk", "", "full", "bypassPermissions"] {
        let e = s.0.set(Setting::Mode(bad.into())).unwrap_err().to_string();
        assert!(e.contains("no mode") && e.contains(bad), "{bad:?}: {e}");
    }
    assert_eq!(turn(&s, "model").0, "default default");

    s.0.set(Setting::Mode("edits".into())).unwrap();
    let (_, events) = until(&s.1, |_, e| matches!(e, Event::Update(Update::Config(_))));
    let Some(Event::Update(Update::Config(config))) = events.last() else {
        unreachable!()
    };
    assert!(config.iter().any(|c| c.id == "mode" && c.value == "edits"));
    assert_eq!(turn(&s, "model").0, "default acceptEdits");

    s.0.set(Setting::Mode("default".into())).unwrap();
    let (_, events) = until(&s.1, |_, e| matches!(e, Event::Update(Update::Config(_))));
    let Some(Event::Update(Update::Config(config))) = events.last() else {
        unreachable!()
    };
    assert!(config.iter().any(|c| c.id == "mode" && c.value == "ask"));
    assert_eq!(turn(&s, "model").0, "default default");

    let mut trusted = chat(&run);
    trusted.trusted = true;
    let s = open(&run, &trusted).unwrap();
    s.0.set(Setting::Mode("full".into())).unwrap();
    let (_, events) = until(&s.1, |_, e| matches!(e, Event::Update(Update::Config(_))));
    let Some(Event::Update(Update::Config(config))) = events.last() else {
        unreachable!()
    };
    assert!(config.iter().any(|c| c.id == "mode" && c.value == "full"));
    assert_eq!(turn(&s, "model").0, "default bypassPermissions");
}

#[test]
fn a_claude_below_the_floor_or_blocked_warns_a_chat_and_refuses_a_participant() {
    let run = boot();
    let catalog = Fixture::new();
    let rule = |min: &str, blocked: &[&str]| CliRule {
        name: CLAUDE.cli.into(),
        min_cli: Some(min.parse().unwrap()),
        blocked_cli: blocked.iter().map(|v| v.parse().unwrap()).collect(),
    };
    let fetch = || adapters::fetch(&catalog.url(), &catalog.key, &run.sb.state.data_dir).unwrap();
    catalog.publish_cli(1, &[rule("2.1.500", &[])]);
    fetch();
    let (_, rx) = open(&run, &chat(&run)).unwrap();
    let Ok(Event::Opened(o)) = rx.recv() else {
        panic!("not opened");
    };
    let note = o.note.unwrap();
    assert!(
        note.contains("2.1.500 or newer")
            && note.contains("2.1.400")
            && note.contains("Installed agents"),
        "{note}"
    );
    let verifier = Spec::new(&CLAUDE, &run.repo, Kind::Verifier);
    let e = open(&run, &verifier).err().unwrap().to_string();
    assert!(e.contains("2.1.500 or newer"), "{e}");
    catalog.publish_cli(2, &[rule("2.1.300", &["2.1.400"])]);
    fetch();
    let (_, rx) = open(&run, &chat(&run)).unwrap();
    let Ok(Event::Opened(o)) = rx.recv() else {
        panic!("not opened");
    };
    assert!(o.note.is_some_and(|n| n.contains("2.1.400")));
    let participant = Spec::new(&CLAUDE, &run.repo, Kind::Untrusted);
    let e = open(&run, &participant).err().unwrap().to_string();
    assert!(e.contains("blocked"), "{e}");
}

#[test]
fn the_host_tools_answer_on_the_session_s_own_pipes_with_nothing_in_argv() {
    let run = boot();
    let mut spec = chat(&run);
    let tools = |m: Value| json!({"jsonrpc": "2.0", "id": m["id"], "result": {"tools": []}});
    spec.tools = Some(Arc::new(tools));
    let s = open(&run, &spec).unwrap();
    let listed: Value = serde_json::from_str(&turn(&s, "mcp").0).unwrap();
    assert_eq!(listed["result"], json!({"tools": []}));
    let argv: Vec<String> = serde_json::from_str(&turn(&s, "argv").0).unwrap();
    assert!(
        argv.windows(2)
            .any(|w| w == ["--allowedTools", "mcp__detached-host__*"])
    );
    assert!(!argv.iter().any(|a| a.contains("http")), "{argv:?}");
}

#[test]
fn a_waiting_host_tool_call_neither_stops_the_reader_nor_outlives_the_cli() {
    let run = boot();
    let (called, ended) = mpsc::channel();
    let tools = move |_: Value| {
        called.send(()).unwrap();
        while !crate::backend::call_ended() {
            thread::yield_now();
        }
        called.send(()).unwrap();
        json!({})
    };
    let mut spec = chat(&run);
    spec.tools = Some(Arc::new(tools));
    let s = open(&run, &spec).unwrap();
    s.0.prompt(&"mcp-die".into()).unwrap();
    until(&s.1, |_, e| matches!(e, Event::Exited(_)));
    ended.recv_timeout(WAIT).unwrap();
    ended.recv_timeout(WAIT).unwrap();
}

#[test]
fn a_stdout_line_that_is_not_utf8_does_not_end_the_reader() {
    let run = boot();
    let s = open(&run, &chat(&run)).unwrap();
    assert_eq!(turn(&s, "bad;say fine").0, "fine");
}

/// Whether a process of the session `id` runs: its CLI, the leash or the child, which carries no
/// id and is checked by pid.
#[cfg(unix)]
fn left(id: &str, child: u32) -> bool {
    let pgrep = std::process::Command::new("pgrep")
        .args(["-f", id])
        .output();
    crate::testutil::alive(child) || pgrep.is_ok_and(|o| !o.stdout.is_empty())
}

/// The fake ignores interrupt and EOF while its command runs.
#[cfg(unix)]
fn busy(run: &Run, step: &str) -> (Open, String, [u32; 2]) {
    let s = open(run, &chat(run)).unwrap();
    let Ok(Event::Opened(o)) = s.1.recv() else {
        panic!("not opened");
    };
    s.0.prompt(&format!("{step};hang").into()).unwrap();
    let two = |said: &str, _: &Event| said.split_whitespace().count() == 2 && said.ends_with(' ');
    let (said, _) = until(&s.1, two);
    let (cli, child) = said.trim().split_once(' ').unwrap();
    (s, o.id, [cli.parse().unwrap(), child.parse().unwrap()])
}

#[cfg(unix)]
#[test]
fn a_close_with_a_command_in_front_leaves_nothing_and_signals_term_before_kill() {
    let run = boot();
    let ((s, rx), id, [_, child]) = busy(&run, "spawn");
    let began = Instant::now();
    drop(s);
    let (_, events) = until(&rx, |_, e| matches!(e, Event::Closed | Event::Exited(_)));
    assert!(matches!(events.last(), Some(Event::Closed)));
    // The 2 s after stdin closed, then SIGTERM, which the CLI passes on to its command.
    let took = began.elapsed();
    assert!(
        took >= Duration::from_secs(2)
            && took < crate::testutil::scaled(GRACE + Duration::from_secs(2)),
        "{took:?}"
    );
    crate::testutil::eventually("the command ends with its CLI", || !left(&id, child));
}

#[cfg(unix)]
#[test]
fn a_close_kills_a_command_deaf_to_term_once_the_grace_is_over() {
    let run = boot();
    let ((s, rx), id, [_, child]) = busy(&run, "deaf");
    let began = Instant::now();
    drop(s);
    let (_, events) = until(&rx, |_, e| matches!(e, Event::Closed | Event::Exited(_)));
    assert!(matches!(events.last(), Some(Event::Closed)));
    let took = began.elapsed();
    crate::testutil::eventually("the command ends with its CLI", || !left(&id, child));
    assert!(took >= Duration::from_secs(2) + GRACE, "{took:?}");
}

#[cfg(unix)]
#[test]
fn a_kill_ends_a_turn_deaf_to_interrupt_and_its_command_at_once() {
    let run = boot();
    let ((s, rx), id, [_, child]) = busy(&run, "deaf");
    s.cancel();
    let began = Instant::now();
    s.kill();
    let (_, events) = until(&rx, |_, e| matches!(e, Event::Closed | Event::Exited(_)));
    assert!(matches!(events.last(), Some(Event::Closed)));
    assert!(began.elapsed() < crate::testutil::scaled(GRACE));
    crate::testutil::eventually("the command ends with its CLI", || !left(&id, child));
}

#[cfg(unix)]
#[test]
fn closing_stdin_cleans_up_a_new_child_in_its_own_session() {
    let run = boot();
    let open = open(&run, &chat(&run)).unwrap();
    let (said, _) = turn(&open, "deaf");
    let child = said.split_whitespace().last().unwrap().parse().unwrap();
    assert!(crate::testutil::alive(child));
    let (session, rx) = open;
    drop(session);
    until(&rx, |_, event| matches!(event, Event::Closed));
    assert!(!crate::testutil::alive(child));
}

#[cfg(unix)]
#[test]
fn host_exit_ends_claude_and_a_command_deaf_to_term() {
    crate::testutil::check_agent_host_exit(|| {
        let run = boot();
        let (s, _, pids) = busy(&run, "deaf");
        ((run, s), pids.to_vec())
    });
}

/// WSL hangs up on the leash when its `wsl.exe` is killed.
#[cfg(unix)]
#[test]
fn a_hang_up_on_the_leash_ends_the_session() {
    let run = boot();
    let (_s, id, [_, child]) = busy(&run, "spawn");
    let me = std::process::id().to_string();
    let out = std::process::Command::new("pgrep")
        .args(["-P", &me, "-f", &id])
        .output()
        .unwrap();
    let leash = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap();
    // SAFETY: a signal to the leash this test started.
    unsafe { libc::kill(leash, libc::SIGHUP) };
    crate::testutil::eventually("the session ends on the hang-up", || !left(&id, child));
}

#[cfg(unix)]
#[test]
fn the_wsl_leash_kills_a_detached_descendant_when_its_parent_dies() {
    check_wsl_leash("parent");
}

#[cfg(unix)]
#[test]
fn the_wsl_leash_kills_a_detached_descendant_on_hup() {
    check_wsl_leash("hup");
}

#[cfg(unix)]
#[test]
fn the_wsl_leash_cleans_up_the_cli_s_group_and_detached_child_on_normal_exit() {
    check_wsl_leash("exit");
}

#[cfg(unix)]
fn check_wsl_leash(end: &str) {
    crate::testutil::need_perl();
    #[cfg(target_os = "linux")]
    let (leash, cli, ready_word) = (
        WSL_LEASH.to_string(),
        r#"if [ "$1" = exit ]; then sleep "$2" & fi
perl -MPOSIX=setsid -e '
    my ($end, $timeout) = @ARGV;
    pipe(my $r, my $w) or die $!;
    my $pid = fork(); die $! unless defined $pid;
    if ($pid) { close $w; <$r>; exit 0; }
    close $r;
    $| = 1;
    $SIG{ALRM} = sub { print "survived\n"; exit 1; };
    alarm $timeout;
    $SIG{TERM} = "IGNORE" if $end eq "exit";
    setsid() >= 0 or die $!;
    close $w;
    sleep $timeout + 1;
' "$@"
echo ready
cat >/dev/null
echo eof
exit 37"#,
        "ready",
    );
    // Non-Linux fallback exercises the POSIX sh polling branch (macOS lacks PR_SET_CHILD_SUBREAPER).
    #[cfg(not(target_os = "linux"))]
    let (leash, cli, ready_word) = (
        format!(
            r#"setsid() {{ exec perl -MPOSIX=setsid -e 'setsid() >= 0 or die $!; exec @ARGV' -- "$@"; }}
sleep() {{
    if [ -n "$snapshot" ] && [ -z "$sampled" ]; then
        sampled=1
        echo sampled
        if [ "{end}" = exit ]; then
            while kill -0 "$pid" 2>/dev/null; do command sleep 0.02; done
        fi
    else
        command sleep "$@"
    fi
}}
{WSL_LEASH}"#
        ),
        r#"if [ "$1" = exit ]; then sleep "$2" & fi
perl -MPOSIX=setsid -e '
    my ($end, $timeout) = @ARGV;
    $| = 1;
    $SIG{ALRM} = sub { print "survived\n"; exit 1; };
    alarm $timeout;
    $SIG{TERM} = "IGNORE" if $end eq "exit";
    setsid() >= 0 or die $!;
    sleep $timeout + 1;
' "$@" &
cat >/dev/null
echo eof
exit 37"#,
        "sampled",
    );
    let timeout = crate::testutil::scaled(Duration::from_secs(15));
    let deadline = Instant::now() + timeout;
    let mut command = Command::new("/bin/sh");
    if end == "parent" {
        command.args([
            "-c",
            "exec 3<&0; \"$@\" <&3 3<&- & exec 3<&-; wait \"$!\"",
            "host",
            "/bin/sh",
        ]);
    }
    // sh cannot trap a signal ignored on entry, as a runner that ignores SIGHUP passes on.
    // SAFETY: signal() is async-signal-safe between fork and exec.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut command, || {
            libc::signal(libc::SIGHUP, libc::SIG_DFL);
            Ok(())
        })
    };
    let mut host = command
        .args([
            "-c",
            &leash,
            "leash",
            "/bin/sh",
            "-c",
            cli,
            "cli",
            end,
            &(timeout.as_secs() + 5).to_string(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let stdin = host.stdin.take().unwrap();
    let stdout = BufReader::new(host.stdout.take().unwrap());
    let (send, lines) = mpsc::channel();
    thread::spawn(move || {
        for line in stdout.lines() {
            if send.send(line.unwrap()).is_err() {
                break;
            }
        }
    });
    let next = || lines.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    let ready = next();
    if end == "parent" {
        host.kill().unwrap();
        host.wait().unwrap();
    } else if end == "hup" {
        // SAFETY: a signal to the leash this test started.
        assert_eq!(unsafe { libc::kill(host.id() as i32, libc::SIGHUP) }, 0);
    }
    assert_eq!(
        ready.unwrap_or_else(|e| panic!("waiting for the leash fixture ({end}): {e}")),
        ready_word
    );
    if end == "exit" {
        drop(stdin);
        assert_eq!(next().unwrap(), "eof");
    }
    assert_eq!(
        next(),
        Err(mpsc::RecvTimeoutError::Disconnected),
        "a child still holds stdout after {end}"
    );
    let status = host.wait().unwrap();
    if end == "exit" {
        assert_eq!(status.code(), Some(37));
    }
}

#[test]
fn a_rule_key_does_not_hang_on_the_order_of_the_input_s_fields() {
    let input: Value =
        serde_json::from_str(r#"{"b": {"d": 1, "c": [{"f": 2, "e": 3}]}, "a": 0}"#).unwrap();
    assert_eq!(
        canonical(json!(["Probe", input])),
        r#"["Probe",{"a":0,"b":{"c":[{"e":3,"f":2}],"d":1}}]"#
    );
}

#[test]
fn a_wsl_place_runs_wsl_exe_before_the_leash_and_names_the_env_through_wslenv() {
    let run = boot();
    let mut spec = chat(&run);
    spec.wsl = Some("Ubuntu".into());
    let (program, args) = command(
        &spec,
        adapters::CliCommand::direct("claude"),
        flags(&spec, "s1", false, Default::default()).unwrap(),
    );
    assert_eq!(program, PathBuf::from("wsl.exe"));
    let front = [
        "-d", "Ubuntu", "--cd", &run.repo, "-e", "sh", "-c", WSL_LEASH, "leash", "claude",
    ];
    assert_eq!(args[..front.len()], front.map(OsString::from));
    assert_eq!(
        args[front.len()..front.len() + BASE.len()],
        BASE.iter().map(OsString::from).collect::<Vec<_>>()
    );
    assert_eq!(
        args[args.len() - 2..],
        ["--session-id", "s1"].map(OsString::from)
    );
    let vars = env(&run.sb.state, &spec);
    let wslenv = vars.iter().find(|(k, _)| k == "WSLENV").unwrap();
    let wslenv: Vec<&str> = wslenv.1.to_str().unwrap().split(':').collect();
    assert_eq!(
        wslenv.len(),
        CLAUDE.env.len() + crate::proc::NETWORK.len() + 1
    );
    assert!(wslenv.contains(&"ENABLE_CLAUDEAI_MCP_SERVERS/u"));
    for k in [
        "CLAUDE_CONFIG_DIR/up",
        "CLAUDE_CODE_TMPDIR/up",
        "NODE_EXTRA_CA_CERTS/up",
    ] {
        assert!(wslenv.contains(&k), "{k} in {wslenv:?}");
    }
    assert!(wslenv.contains(&"ANTHROPIC_API_KEY/u"));
    assert!(vars.iter().any(|(k, v)| k == "WSL_UTF8" && v == "1"));
    assert!(vars.iter().any(|(k, _)| k == "PATH"));
    spec.wsl = None;
    assert!(!env(&run.sb.state, &spec).iter().any(|(k, _)| k == "WSLENV"));

    let shim = adapters::CliCommand {
        program: PathBuf::from(r"C:\node\node.exe"),
        args: vec![OsString::from(
            r"C:\npm\node_modules\@anthropic-ai\claude-code\cli.js",
        )],
    };
    let (program, args) = command(
        &spec,
        shim,
        flags(&spec, "s1", false, Default::default()).unwrap(),
    );
    assert_eq!(program, PathBuf::from(r"C:\node\node.exe"));
    assert_eq!(
        args[0],
        OsString::from(r"C:\npm\node_modules\@anthropic-ai\claude-code\cli.js")
    );
    assert_eq!(args[1], OsString::from(BASE[0]));
}

#[test]
fn a_council_s_participant_keeps_its_prompt_cache_for_five_minutes_and_a_chat_does_not() {
    let run = boot();
    let mut spec = chat(&run);
    let has = |spec: &Spec| {
        let vars = env(&run.sb.state, spec);
        vars.contains(&("FORCE_PROMPT_CACHING_5M".into(), "1".into()))
    };
    assert!(!has(&spec));
    spec.council = true;
    assert!(has(&spec));
    spec.wsl = Some("Ubuntu".into());
    let vars = env(&run.sb.state, &spec);
    let passed = vars.iter().find(|(k, _)| k == "WSLENV").unwrap();
    let passed = passed.1.to_str().unwrap();
    assert!(passed.contains("FORCE_PROMPT_CACHING_5M/u"), "{passed}");
}

#[test]
fn a_distro_gets_the_user_s_skills_through_the_plugin_unless_its_cli_reads_their_folder() {
    let run = boot();
    let mut spec = chat(&run);
    spec.skills = vec![Skill {
        name: "mine".into(),
        source: Source::User,
        repo: None,
        plugin: None,
        path: run.sb.path("claude-config/skills/mine"),
        description: None,
        hash: None,
        trusted: true,
        disabled: false,
        error: None,
        overridden: None,
    }];
    let passed = |spec: &Spec, env: &[(String, OsString)]| skills(spec, env).0.len();
    let env = env(&run.sb.state, &spec);
    assert_eq!(passed(&spec, &env), 0);
    spec.wsl = Some("Ubuntu".into());
    assert_eq!(passed(&spec, &env), 0);
    let env: Vec<_> = env
        .into_iter()
        .filter(|(k, _)| k != "CLAUDE_CONFIG_DIR")
        .collect();
    assert_eq!(passed(&spec, &env), 1);
}

#[test]
fn plugin_skill_copies_into_session_plugin_dir_for_chat_only_without_add_dir() {
    let run = boot();
    let plugin_root = run.sb.path("plugins/outline");
    let skill_dir = plugin_root.join("skills/find-docs");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(plugin_root.join("plugin.toml"), "detached = 1\n").unwrap();
    std::fs::write(skill_dir.join("SKILL.md"), "Search Outline.").unwrap();
    let mut spec = chat(&run);
    spec.skills = vec![Skill {
        name: "find-docs".into(),
        source: Source::Plugin,
        repo: None,
        plugin: Some(crate::skills::PluginSource {
            id: "outline".into(),
            name: "Outline".into(),
        }),
        path: skill_dir,
        description: Some("Search Outline".into()),
        hash: None,
        trusted: true,
        disabled: false,
        error: None,
        overridden: None,
    }];
    let env = env(&run.sb.state, &spec);
    let (pass, off) = skills(&spec, &env);
    assert_eq!(pass.len(), 1);
    let dir = plugin(&run.sb.state, "sess-1", &pass).unwrap().unwrap();
    assert!(dir.path().join("skills/find-docs/SKILL.md").is_file());
    assert!(!dir.path().join("plugin.toml").exists());
    let args = flags(&spec, "sess-1", false, off).unwrap();
    assert!(!args.iter().any(|a| a == "--add-dir"));

    for kind in [Kind::Verifier, Kind::Untrusted, Kind::Draft] {
        let mut restricted = spec.clone();
        restricted.kind = kind;
        let (pass, _) = skills(&restricted, &env);
        assert!(pass.is_empty(), "{kind:?} should not receive plugin skills");
    }

    let user_skill = run.sb.path("claude-config/skills/find-docs");
    let agents_skill = run.sb.path("agents/skills/find-docs");
    let mut verifier = spec.clone();
    verifier.kind = Kind::Verifier;
    verifier.skills.push(Skill {
        name: "find-docs".into(),
        source: Source::User,
        repo: None,
        plugin: None,
        path: user_skill.clone(),
        description: None,
        hash: None,
        trusted: true,
        disabled: false,
        error: None,
        overridden: Some(Source::Plugin),
    });
    verifier.skills.push(Skill {
        name: "find-docs".into(),
        source: Source::Agents,
        repo: None,
        plugin: None,
        path: agents_skill,
        description: None,
        hash: None,
        trusted: true,
        disabled: false,
        error: None,
        overridden: Some(Source::Plugin),
    });
    let (pass, off) = skills(&verifier, &env);
    assert!(pass.is_empty());
    assert!(off.is_empty());

    verifier.skills[1].disabled = true;
    let (pass, off) = skills(&verifier, &env);
    assert_eq!(off.into_iter().collect::<Vec<_>>(), vec!["find-docs"]);
    assert_eq!(pass.len(), 1);
    assert_eq!(pass[0].source, Source::Agents);
}

#[test]
fn a_claude_that_cannot_talk_says_it_is_not_supported_and_names_the_terminal_and_the_floor() {
    let run = boot();
    let bin = tempfile::tempdir().unwrap();
    let cli = adapters::testutil::fake_cli(bin.path(), "2.1.400");
    let agents = adapters::Config {
        cli: [(CLAUDE.id.into(), cli.display().to_string())].into(),
        codex: false,
        ..adapters::Config::default()
    };
    run.sb.state.set_block(BLOCK, agents).unwrap();
    let e = open(&run, &chat(&run)).err().unwrap().to_string();
    for part in [
        "claude 2.1.400 is not supported yet",
        "terminal tab",
        "2.1.322",
        "DISABLE_AUTOUPDATER",
    ] {
        assert!(e.contains(part), "{part:?} in {e}");
    }
}

#[test]
fn a_claude_that_exits_at_start_says_why_and_not_that_it_is_unsupported() {
    let run = boot();
    let held = std::fs::File::create(run.sb.dir.path().join("claude-config/held.live")).unwrap();
    held.lock().unwrap();
    let resumed = backend().resume(&run.sb.state, &chat(&run), "held", Box::new(|_| {}));
    let e = resumed.err().unwrap().to_string();
    assert!(e.contains("session held is open in another process"), "{e}");
    assert!(!e.contains("not supported"), "{e}");
}

#[test]
fn a_denied_call_stays_denied_with_its_reason() {
    let run = boot();
    let s = open(&run, &chat(&run)).unwrap();
    let (_, events) = turn(&s, "deny");
    let tools: Vec<&Tool> = (events.iter())
        .filter_map(|e| match e {
            Event::Update(Update::Tool(t)) => Some(&**t),
            _ => None,
        })
        .collect();
    let [call, denied, result] = &tools[..] else {
        panic!("{tools:?}");
    };
    assert_eq!(call.kind.as_deref(), Some("Bash"));
    assert_eq!(denied.status.as_deref(), Some("denied"));
    assert_eq!(denied.output, Some(json!("needs approval")));
    assert_eq!((&result.status, &result.output), (&None, &None));
}

#[test]
fn a_config_change_the_cli_reports_is_blocked_and_asks_for_a_trust_recheck() {
    let run = boot();
    let mut spec = chat(&run);
    spec.trusted = true;
    let s = open(&run, &spec).unwrap();
    let (said, events) = turn(&s, "config .claude/commands/hi.md x;config .mcp.json {}");
    assert_eq!(said, "config block config unreported ");
    let recheck = |e: &&Event| matches!(e, Event::Update(Update::Trust));
    assert_eq!(events.iter().filter(recheck).count(), 1);
}

#[test]
fn an_act_on_the_list_waits_for_the_owner_in_every_mode() {
    let run = boot();
    let state = &run.sb.state;
    let core = AppState::new(
        state.config_dir.clone(),
        Default::default(),
        state.env(),
        state.tokens.clone(),
    );
    let guard = Guard::new(Arc::new(core), Default::default(), "mission".into());
    let guard = Arc::new(guard);
    let mut spec = chat(&run);
    spec.guard = Some(guard.clone());
    (spec.mode, spec.trusted) = ("full".into(), true);
    let s = open(&run, &spec).unwrap();
    let (said, events) = turn(&s, "bash cargo test");
    assert_eq!(said, "ran cargo test ");
    assert!(!events.iter().any(|e| matches!(e, Event::Ask(..))));

    let answered = |answer: backend::Answer| {
        s.0.prompt(&"bash make deploy".into()).unwrap();
        let mut said = String::new();
        loop {
            match s.1.recv_timeout(WAIT).unwrap() {
                Event::Ask(ask, reply) => {
                    assert_eq!(ask.danger.unwrap().what, "make deploy");
                    assert_eq!(ask.always.as_deref(), Some("deploy"));
                    reply.send(answer.clone());
                }
                Event::Update(Update::Text(t)) => said.push_str(&t),
                Event::Ended(..) => return said,
                _ => {}
            }
        }
    };
    assert_eq!(answered(backend::Answer::Allow), "ran make deploy ");
    let why = backend::Answer::Refuse("Not today.".into());
    assert_eq!(answered(why), "refused make deploy: Not today. ");
}

/// The value after `flag` in `args`.
fn after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let i = args.iter().position(|a| a == flag)?;
    args.get(i + 1).map(String::as_str)
}

#[test]
fn a_sandbox_and_a_run_s_mcp_file_go_into_one_settings_flag_and_the_read_rules() {
    let run = boot();
    let secret = run.sb.path("home/.ssh");
    let mut spec = Spec::new(&CLAUDE, &run.repo, Kind::Untrusted);
    spec.sandbox = Some(b::Sandbox {
        deny_read: vec![secret.clone()],
        deny_write: vec![],
        tmp: Some(run.sb.path("tmp/p1")),
    });
    let off = ["x".to_string()].into();
    let a = flags(&spec, "s1", false, off).unwrap();
    assert_eq!(a.iter().filter(|f| *f == "--settings").count(), 1);
    let settings: Value = serde_json::from_str(after(&a, "--settings").unwrap()).unwrap();
    let sb = &settings["sandbox"];
    assert_eq!(sb["filesystem"]["denyRead"], json!([secret]));
    assert_eq!(sb["network"]["strictAllowlist"], true);
    assert_eq!(settings["skillOverrides"]["x"], "off");
    assert_eq!(after(&a, "--tools"), Some("Read,Grep,Glob,Bash"));
    assert_eq!(after(&a, "--setting-sources"), Some(""));
    let denied = a
        .iter()
        .find(|f| f.starts_with("--disallowedTools="))
        .unwrap();
    let real = crate::os::canonical(&run.sb.path("home"))
        .unwrap()
        .join(".ssh");
    let real = real.to_string_lossy().replace('\\', "/");
    #[cfg(windows)]
    let real = format!("/{}{}", real[..1].to_lowercase(), &real[2..]);
    assert!(denied.contains(&format!("Read(/{real}/**)")), "{denied}");
    assert!(!denied.contains('~'), "{denied}");
    let tmp = env(&run.sb.state, &spec);
    let tmp = tmp.iter().find(|(k, _)| k == "CLAUDE_CODE_TMPDIR").unwrap();
    assert_eq!(PathBuf::from(&tmp.1), run.sb.path("tmp/p1"));

    let mut verifier = Spec::new(&CLAUDE, &run.repo, Kind::Verifier);
    verifier.mode = "bypassPermissions".into();
    let a = flags(&verifier, "s2", false, Default::default()).unwrap();
    assert_eq!(after(&a, "--tools"), Some("Read,Grep,Glob,Bash"));
    assert_eq!(after(&a, "--setting-sources"), Some("user"));
    assert!(a.contains(&"--strict-mcp-config".into()) && !a.contains(&"--settings".into()));
    verifier.sandbox = Some(b::Sandbox {
        deny_write: vec![run.sb.path("common")],
        ..b::Sandbox::default()
    });
    let a = flags(&verifier, "s2", false, Default::default()).unwrap();
    let settings: Value = serde_json::from_str(after(&a, "--settings").unwrap()).unwrap();
    assert!(
        settings["sandbox"]["network"].is_null(),
        "an unlisted host becomes a request"
    );
    assert_eq!(
        settings["sandbox"]["filesystem"]["denyWrite"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    let mut finder = chat(&run);
    finder.trusted = true;
    let a = flags(&finder, "s3", false, Default::default()).unwrap();
    assert!(a.contains(&"--strict-mcp-config".into()) && after(&a, "--mcp-config").is_none());
    assert_eq!(after(&a, "--setting-sources"), Some("user,project,local"));
    let vars = env(&run.sb.state, &finder);
    assert!(vars.contains(&("ENABLE_CLAUDEAI_MCP_SERVERS".into(), "false".into())));
}

#[test]
fn the_probe_passes_only_when_its_write_is_denied_and_reaches_its_responder_whatever_the_env() {
    let mut run = boot();
    if cfg!(windows) {
        let probe = backend().probe(&run.sb.state, None).unwrap();
        assert!(matches!(probe, Probe::Failed(e) if e.contains("WSL")));
        return;
    }
    let env = run.sb.state.env.get_mut().unwrap();
    for (k, v) in [
        ("CLAUDE_CODE_USE_BEDROCK", "1"),
        ("CLAUDE_CODE_USE_VERTEX", "1"),
        ("ANTHROPIC_BASE_URL", "http://127.0.0.1:9"),
    ] {
        env.vars.retain(|(n, _)| n != k);
        env.vars.push((k.into(), v.into()));
    }
    let fake = |sandbox: &str, refresh: bool| {
        let config = run.sb.path("claude-config/fake.json");
        std::fs::write(config, json!({"sandbox": sandbox}).to_string()).unwrap();
        if refresh {
            backend().reprobe(&run.sb.state, None).unwrap()
        } else {
            backend().probe(&run.sb.state, None).unwrap()
        }
    };
    assert_eq!(fake("works", false), Probe::Passed);
    if crate::os::boot_id().is_some() {
        assert_eq!(fake("off", false), Probe::Passed);
    }
    assert!(matches!(fake("off", true), Probe::Failed(e) if e.contains("wrote")));
    assert!(matches!(fake("unavailable", false), Probe::Failed(_)));
    assert_eq!(fake("works", false), Probe::Passed);
}

#[test]
fn a_prompt_with_parts_is_a_block_list_and_one_without_is_a_string() {
    assert_eq!(content(&"hi".into()), json!("hi"));
    let file = |text: Option<&str>| Part::File {
        path: "/a/b.txt".into(),
        text: text.map(String::from),
    };
    let image = Part::Image {
        mime: "image/png".into(),
        data: vec![1, 2, 3],
    };
    let prompt = Prompt {
        text: "look".into(),
        parts: vec![image, file(Some("x")), file(None)],
        ..Default::default()
    };
    let blocks = content(&prompt);
    assert_eq!(blocks[0], json!({"type": "text", "text": "look"}));
    let source = json!({"type": "base64", "media_type": "image/png", "data": "AQID"});
    assert_eq!(blocks[1], json!({"type": "image", "source": source}));
    assert!(blocks[2]["text"].as_str().unwrap().contains("```\nx\n```"));
    assert!(blocks[3]["text"].as_str().unwrap().contains("/a/b.txt"));
    let bare = Prompt {
        text: String::new(),
        parts: vec![file(None)],
        ..Default::default()
    };
    assert_eq!(content(&bare).as_array().unwrap().len(), 1);
}

#[test]
fn the_cli_gets_a_prompt_s_parts_as_content_blocks() {
    let run = boot();
    let s = open(&run, &chat(&run)).unwrap();
    let image = Part::Image {
        mime: "image/png".into(),
        data: vec![1, 2, 3],
    };
    let file = Part::File {
        path: "/a/b.txt".into(),
        text: Some("x".into()),
    };
    let prompt = Prompt {
        text: "parts".into(),
        parts: vec![image, file],
        ..Default::default()
    };
    s.0.prompt(&prompt).unwrap();
    let (said, _) = until(&s.1, |_, e| matches!(e, Event::Ended(..)));
    assert_eq!(said, "text,image:image/png,text");
}

#[test]
fn always_rule_names_what_it_allows_for_each_tool() {
    let (key, always) = always_rule("Bash", &json!({"command": "echo a\nb", "timeout": 1000}));
    assert_eq!(key, Some(json!(["Bash", "echo a\nb"]).to_string()));
    assert_eq!(
        always.as_deref(),
        Some("this exact command in this session")
    );

    let (key, always) = always_rule("Bash", &json!({"timeout": 1000}));
    assert_eq!(key, Some(r#"["Bash",{"timeout":1000}]"#.into()));
    assert_eq!(
        always.as_deref(),
        Some("this exact Run call with the same input in this session")
    );

    let (key, always) = always_rule("Write", &json!({"b": 2, "a": 1}));
    assert_eq!(key, Some(r#"["Write",{"a":1,"b":2}]"#.into()));
    assert_eq!(
        always.as_deref(),
        Some("this exact Write call with the same input in this session")
    );

    assert_eq!(
        always_rule("AskUserQuestion", &json!({"questions": []})),
        (None, None)
    );
}

/// Steers `text` into the running turn: whether the session took it, and where its outcome goes.
fn steer(s: &Open, text: &str) -> (bool, Receiver<b::SteerOutcome>) {
    let (tx, rx) = mpsc::channel();
    let took = s.0.steer(&text.into(), Box::new(move |o| _ = tx.send(o)));
    (took.unwrap(), rx)
}

fn ended(events: &[Event]) -> usize {
    events
        .iter()
        .filter(|e| matches!(e, Event::Ended(..)))
        .count()
}

#[test]
fn a_steer_between_steps_joins_the_running_turn() {
    let run = boot();
    let s = open(&run, &chat(&run)).unwrap();
    s.0.prompt(&"queued; say done".into()).unwrap();
    let (took, outcome) = steer(&s, "say steered");
    assert!(took);
    let (said, events) = until(&s.1, |_, e| matches!(e, Event::Ended(..)));
    assert_eq!(outcome.try_recv(), Ok(b::SteerOutcome::Accepted));
    assert_eq!((said.as_str(), ended(&events)), ("donesteered", 1));
    assert_eq!(turn(&s, "say again").0, "again");
}

#[test]
fn a_steer_the_turn_ended_before_taking_runs_on_in_the_same_turn_once() {
    let run = boot();
    let s = open(&run, &chat(&run)).unwrap();
    s.0.prompt(&"queued".into()).unwrap();
    let (_, outcome) = steer(&s, "say carried");
    let (said, events) = until(&s.1, |_, e| matches!(e, Event::Ended(..)));
    assert_eq!(outcome.try_recv(), Ok(b::SteerOutcome::Accepted));
    assert!(matches!(events.last(), Some(Event::Ended(Ok(t), _)) if t.stop == StopReason::EndTurn));
    assert_eq!((said.as_str(), ended(&events)), ("carried", 1));
    let (said, events) = turn(&s, "say again");
    assert_eq!((said.as_str(), ended(&events)), ("again", 1));
}

#[test]
fn stop_with_a_steer_in_flight_stops_the_turn_it_starts() {
    let run = boot();
    let s = open(&run, &chat(&run)).unwrap();
    s.0.prompt(&"queued stall".into()).unwrap();
    let (_, outcome) = steer(&s, "stall");
    until(
        &s.1,
        |_, e| matches!(e, Event::Update(Update::Tool(t)) if t.id == "t-stall"),
    );
    s.0.cancel();
    let (_, events) = until(&s.1, |_, e| matches!(e, Event::Ended(..)));
    assert_eq!(outcome.try_recv(), Ok(b::SteerOutcome::Accepted));
    assert!(
        matches!(events.last(), Some(Event::Ended(Ok(t), _)) if t.stop == StopReason::Cancelled)
    );
    assert_eq!(ended(&events), 1);
    assert_eq!(turn(&s, "say again").0, "again");
}

#[test]
fn a_steer_unconfirmed_when_the_cli_exits_is_unknown() {
    let run = boot();
    let s = open(&run, &chat(&run)).unwrap();
    s.0.prompt(&"queued die".into()).unwrap();
    let (_, outcome) = steer(&s, "say lost");
    let (said, events) = until(&s.1, |_, e| matches!(e, Event::Exited(_)));
    assert_eq!(outcome.try_recv(), Ok(b::SteerOutcome::Unknown));
    assert_eq!((said.as_str(), ended(&events)), ("", 0));
}

#[test]
fn an_idle_session_a_slash_command_or_a_claude_without_replay_leaves_a_steer_to_the_queue() {
    let run = boot();
    let s = open(&run, &chat(&run)).unwrap();
    assert!(!steer(&s, "say idle").0);
    s.0.prompt(&"queued; say done".into()).unwrap();
    assert!(!steer(&s, "/compact").0);
    assert!(steer(&s, "say steered").0);
    until(&s.1, |_, e| matches!(e, Event::Ended(..)));

    // A fresh app: the version probe is cached per binary for an app's life.
    let run = boot();
    std::fs::write(
        run.sb.dir.path().join("claude-config/fake-version"),
        "2.1.300",
    )
    .unwrap();
    let s = open(&run, &chat(&run)).unwrap();
    s.0.prompt(&"argv".into()).unwrap();
    assert!(!steer(&s, "say steered").0);
    let (said, _) = until(&s.1, |_, e| matches!(e, Event::Ended(..)));
    assert!(!said.contains("--replay-user-messages"), "{said}");
}

#[test]
fn a_turns_usage_is_the_sum_of_its_results() {
    let cached = json!({
        "input_tokens": 100,
        "output_tokens": 10,
        "cache_read_input_tokens": 420,
        "cache_creation_input_tokens": 180,
    });
    let plain = json!({"input_tokens": 50, "output_tokens": 5});
    assert_eq!(
        result_usage(std::slice::from_ref(&plain)),
        (Some((50, 5)), None, None)
    );
    assert_eq!(
        result_usage(&[cached, plain]),
        (Some((150, 15)), Some(420), Some(180))
    );
    assert_eq!(result_usage(&[json!({})]), (None, None, None));
}

#[test]
fn turn_usage_reports_per_turn_cost_increments_and_restarts_on_drop() {
    let run = boot();
    let s = open(&run, &chat(&run)).unwrap();
    let costs = |events: &[Event]| {
        let turn_cost = events.iter().find_map(|e| match e {
            Event::Update(Update::TurnUsage { cost, .. }) => *cost,
            _ => None,
        });
        let total_cost = events.iter().find_map(|e| match e {
            Event::Update(Update::Usage { cost, .. }) => *cost,
            _ => None,
        });
        (turn_cost, total_cost)
    };
    for expected_total in [0.01, 0.02, 0.03] {
        let (_, events) = turn(&s, "say ok");
        let (per_turn, total) = costs(&events);
        assert!((per_turn.unwrap() - 0.01).abs() < 1e-9, "{per_turn:?}");
        assert!((total.unwrap() - expected_total).abs() < 1e-9, "{total:?}");
    }
    drop(s);

    std::fs::write(
        run.sb.dir.path().join("claude-config/fake.json"),
        json!({"turn_costs": [1.25, 2.0, 0.0, 1.11, 1.50]}).to_string(),
    )
    .unwrap();
    let s = open(&run, &chat(&run)).unwrap();
    for expected in [1.25, 0.75, 0.0, 1.11, 0.39] {
        let (_, events) = turn(&s, "say ok");
        let (per_turn, _) = costs(&events);
        assert!(
            (per_turn.unwrap() - expected).abs() < 1e-9,
            "got {per_turn:?}, want {expected}"
        );
    }
}

fn flags(spec: &Spec, id: &str, resume: bool, off: BTreeSet<String>) -> Result<Vec<String>> {
    flags_in(spec, &[], id, resume, off)
}

#[test]
fn wsl_paths_translate_via_wslpath_without_assuming_mnt() {
    let run = boot();
    let mut spec = chat(&run);
    let win = Path::new(r"C:\Users\me\AppData\Local\detached\plugin");
    assert_eq!(
        wsl::mounted_with(&spec, win, |_, _| panic!("no WSL")).unwrap(),
        r"C:\Users\me\AppData\Local\detached\plugin"
    );

    spec.wsl = Some("Ubuntu".into());
    let posix = Path::new("/home/me/repo");
    assert_eq!(
        wsl::mounted_with(&spec, posix, |_, _| panic!("already posix")).unwrap(),
        "/home/me/repo"
    );

    let got = wsl::mounted_with(&spec, win, |distro, raw| {
        assert_eq!(distro, "Ubuntu");
        assert_eq!(raw, r"C:\Users\me\AppData\Local\detached\plugin");
        Ok("/drives/c/Users/me/AppData/Local/detached/plugin\r\n".into())
    })
    .unwrap();
    assert_eq!(got, "/drives/c/Users/me/AppData/Local/detached/plugin");

    let verbatim = Path::new(r"\\?\D:\work\my repo");
    let got = wsl::mounted_with(&spec, verbatim, |_, raw| {
        assert_eq!(raw, r"D:\work\my repo");
        Ok("/d/work/my repo\n".into())
    })
    .unwrap();
    assert_eq!(got, "/d/work/my repo");

    let unc = Path::new(r"\\?\UNC\server\share\dir");
    let got = wsl::mounted_with(&spec, unc, |_, raw| {
        assert_eq!(raw, r"\\server\share\dir");
        Ok("/mnt/share/dir\n".into())
    })
    .unwrap();
    assert_eq!(got, "/mnt/share/dir");

    assert!(wsl::mounted_with(&spec, win, |_, _| Ok("\n".into())).is_err());
    assert!(wsl::mounted_with(&spec, win, |_, _| Err(Error::Other("boom".into()))).is_err());
}

#[test]
fn list_changed_sends_mcp_reconnect_after_initialize_and_tools_list_response() {
    use crate::host::{PluginHost, PluginTool, Role};

    struct HookPlugins {
        warm_cb: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
        fire_sync: AtomicBool,
    }

    impl PluginHost for HookPlugins {
        fn list(&self) -> Vec<PluginTool> {
            vec![]
        }

        fn list_cached(&self) -> Vec<PluginTool> {
            vec![]
        }

        fn warm(&self, on_change: Arc<dyn Fn() + Send + Sync>) {
            if self.fire_sync.load(Ordering::SeqCst) {
                on_change();
                on_change();
            }
            *self.warm_cb.lock().unwrap() = Some(on_change);
        }

        fn call(
            &self,
            _prefix: &str,
            _tool: &str,
            _args: Value,
        ) -> std::result::Result<Value, String> {
            Ok(json!({"content": [], "isError": false}))
        }
    }

    let run = boot();
    let config = run.sb.dir.path().join("claude-config");
    let log = config.join("fake.log");
    std::fs::write(config.join("fake.json"), r#"{"init_wait":"go"}"#).unwrap();

    let plugins = Arc::new(HookPlugins {
        warm_cb: Mutex::new(None),
        fire_sync: AtomicBool::new(false),
    });
    let srv = crate::host::server_with(Role::Chat, Some(plugins.clone()), |_| Ok(Value::Null));
    let _ = srv(json!({"id": 0, "method": "tools/list"}));
    let notify = plugins.warm_cb.lock().unwrap().take().unwrap();

    let mut spec = chat(&run);
    spec.model = Some("opus".into());
    spec.tools = Some(srv);

    let read_log = || std::fs::read_to_string(&log).unwrap_or_default();
    let s = thread::scope(|scope| {
        let opening = scope.spawn(|| open(&run, &spec));
        crate::testutil::eventually("initialize in flight", || {
            read_log().lines().any(|l| l == "initialize")
        });
        // Two notifications while initialize is still in flight coalesce until open completes.
        notify();
        notify();
        std::fs::write(config.join("go"), "").unwrap();
        opening.join().unwrap().unwrap()
    });

    let want = format!("mcp_reconnect:{SERVER}:model=opus");
    crate::testutil::eventually("post-init mcp_reconnect", || {
        read_log().lines().any(|l| l == want)
    });
    let lines: Vec<String> = read_log().lines().map(String::from).collect();
    assert_eq!(
        lines
            .iter()
            .filter(|l| l.starts_with("mcp_reconnect:"))
            .count(),
        1,
        "{lines:?}"
    );
    assert!(lines.contains(&want), "{lines:?}");

    // Notifications emitted synchronously inside tools/list wait until after mcp_response is queued.
    plugins.fire_sync.store(true, Ordering::SeqCst);
    let _ = turn(&s, "mcp");
    crate::testutil::eventually("post-list mcp_reconnect", || {
        read_log().lines().filter(|l| *l == want).count() == 2
    });
    let lines: Vec<String> = read_log().lines().map(String::from).collect();
    let resp_pos = lines.iter().position(|l| l == "mcp_response").unwrap();
    let second_pos = lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| (l == &want).then_some(i))
        .nth(1)
        .unwrap();
    assert!(resp_pos < second_pos, "{lines:?}");

    // An async notification while idle triggers another reconnect.
    notify();
    crate::testutil::eventually("idle mcp_reconnect", || {
        read_log().lines().filter(|l| *l == want).count() == 3
    });
}

#[test]
fn a_full_fable_window_holds_fable_and_not_opus() {
    let windows = limits(&json!({
        "five_hour": {"utilization": 25.0, "resets_at": "2099-01-01T05:00:00Z"},
        "seven_day": {"utilization": 40.0, "resets_at": "2099-01-07T00:00:00Z"},
        "seven_day_opus": {"utilization": 50.0, "resets_at": "2099-01-07T00:00:00Z"},
        "model_scoped": [
            {"display_name": "Fable", "utilization": 100.0, "resets_at": "2099-01-07T00:00:00Z"},
            {"display_name": "Disabled", "disabled": true, "utilization": 100.0}
        ]
    }));
    let active: Vec<_> = windows.iter().filter(|w| !w.disabled).collect();
    let names: Vec<_> = active.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(names, ["5h", "Week", "Opus", "Fable"]);
    assert!(active[0].of.is_empty());
    assert!(active[1].of.is_empty());
    assert_eq!(active[2].of, ["opus"]);
    assert_eq!(active[3].of, ["fable"]);
    assert!(windows.iter().any(|w| w.name == "Disabled" && w.disabled));

    let now = 1_700_000_000_000;
    assert!(crate::limits::used_up(
        &windows,
        Some("claude-fable-5-2"),
        now
    ));
    assert!(crate::limits::used_up(&windows, Some("fable"), now));
    assert!(!crate::limits::used_up(
        &windows,
        Some("claude-opus-5-6"),
        now
    ));
    assert!(!crate::limits::used_up(&windows, Some("opus"), now));
    assert!(!crate::limits::used_up(&windows, None, now));
}

#[test]
fn a_refused_switch_without_ack_reports_refusal_and_a_closed_session_errors() {
    let run = boot();
    std::fs::write(
        run.sb.dir.path().join("claude-config/fake.json"),
        r#"{"lacks":["set_model","apply_flag_settings","set_permission_mode"]}"#,
    )
    .unwrap();
    let mut spec = chat(&run);
    spec.mode = "auto".into();
    spec.effort = Some("low".into());
    let s = open(&run, &spec).unwrap();
    s.0.set(Setting::Model("haiku".into())).unwrap();
    s.0.set(Setting::Effort("high".into())).unwrap();
    s.0.set(Setting::Mode("ask".into())).unwrap();
    let (said, events) = turn(&s, "model; effort");
    assert_eq!(said, "default autoeffort low");
    let refused: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::Update(Update::Refused(why)) => Some(why.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(refused.len(), 3, "{refused:?}");
    assert!(refused[0].contains("set_model"), "{refused:?}");
    assert!(refused[1].contains("apply_flag_settings"), "{refused:?}");
    assert!(refused[2].contains("set_permission_mode"), "{refused:?}");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Update(Update::Lacks(Piece::Effort))))
    );
    s.0.kill();
    until(&s.1, |_, e| matches!(e, Event::Closed | Event::Exited(_)));
    assert!(s.0.set(Setting::Model("haiku".into())).is_err());
}

#[test]
fn a_refused_stop_task_reports_a_note_and_only_unsupported_drops_the_piece() {
    let run = boot();
    std::fs::write(
        run.sb.dir.path().join("claude-config/fake.json"),
        r#"{"refuse_stop":"task still busy"}"#,
    )
    .unwrap();
    let s = open(&run, &chat(&run)).unwrap();
    s.0.stop_task("t1");
    let (said, events) = turn(&s, "say ok");
    assert_eq!(said, "ok");
    let notes: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::Update(Update::Note(text)) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        notes.iter().any(|n| n.contains("task still busy")),
        "{notes:?}"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::Update(Update::Lacks(Piece::StopTask))))
    );
    drop(s);

    std::fs::write(
        run.sb.dir.path().join("claude-config/fake.json"),
        r#"{"lacks":["stop_task"]}"#,
    )
    .unwrap();
    let s = open(&run, &chat(&run)).unwrap();
    s.0.stop_task("t1");
    let (said, events) = turn(&s, "say ok");
    assert_eq!(said, "ok");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Update(Update::Lacks(Piece::StopTask))))
    );
    assert!(events.iter().any(|e| matches!(
        e,
        Event::Update(Update::Note(text)) if text.contains("unsupported_request: stop_task")
    )));
}

#[test]
fn a_context_usage_that_comes_after_the_next_turn_is_not_told() {
    let run = boot();
    let config = run.sb.dir.path().join("claude-config");
    std::fs::write(config.join("fake.json"), r#"{"context_wait":"go"}"#).unwrap();
    let s = open(&run, &chat(&run)).unwrap();
    turn(&s, "say one");
    s.0.prompt(&"say two".into()).unwrap();
    std::fs::write(config.join("go"), "").unwrap();
    let used = |e: &Event| matches!(e, Event::Update(Update::Usage { .. }));
    let (_, events) = until(&s.1, |_, e| matches!(e, Event::Ended(..)));
    assert_eq!(events.iter().filter(|e| used(e)).count(), 1);
}

#[test]
fn a_steer_carried_past_a_result_adds_to_the_turns_usage() {
    let run = boot();
    let s = open(&run, &chat(&run)).unwrap();
    let tokens = |events: &[Event]| {
        events.iter().find_map(|e| match e {
            Event::Ended(Ok(t), _) => t.tokens,
            _ => None,
        })
    };
    s.0.prompt(&"queued".into()).unwrap();
    steer(&s, "say carried");
    let (_, events) = until(&s.1, |_, e| matches!(e, Event::Ended(..)));
    assert_eq!(tokens(&events), Some((200, 20)));
    let (_, events) = turn(&s, "say again");
    assert_eq!(tokens(&events), Some((100, 10)));
}

#[test]
fn cancel_releases_a_held_steer_result_and_errors_do_not_hold() {
    use crate::backend::Session as _;

    let run = boot();
    let (tx, rx) = mpsc::channel();
    let live = start(
        &run.sb.state,
        &chat(&run),
        None,
        Box::new(move |e| _ = tx.send(e)),
    )
    .unwrap();
    live.prompt(&"fake: queued\nfake-own: say own".into())
        .unwrap();
    let (ack_tx, outcome) = mpsc::channel();
    assert!(
        live.steer(&"say steered".into(), Box::new(move |o| _ = ack_tx.send(o)))
            .unwrap()
    );
    crate::testutil::eventually("result held for unreplayed steer", || {
        live.0.state.lock().unwrap().held.is_some()
    });
    let limit = crate::testutil::scaled(Duration::from_secs(5));
    let before = std::time::Instant::now();
    live.cancel();
    let ended = loop {
        if let Event::Ended(r, _) = rx.recv_timeout(limit).expect("cancel released held result") {
            break r;
        }
    };
    assert!(
        before.elapsed() < limit,
        "cancel waited {:?}",
        before.elapsed()
    );
    assert!(matches!(ended, Ok(t) if t.stop == StopReason::Cancelled));
    assert_eq!(outcome.recv_timeout(limit), Ok(b::SteerOutcome::Unknown));
    assert!(live.0.proc.running());
    live.kill();

    let (tx, rx) = mpsc::channel();
    let live = start(
        &run.sb.state,
        &chat(&run),
        None,
        Box::new(move |e| _ = tx.send(e)),
    )
    .unwrap();
    live.prompt(&"fake: queued fail boom\nfake-own: say own".into())
        .unwrap();
    let (ack_tx, outcome) = mpsc::channel();
    assert!(
        live.steer(&"say never".into(), Box::new(move |o| _ = ack_tx.send(o)))
            .unwrap()
    );
    let ended = loop {
        if let Event::Ended(r, _) = rx.recv_timeout(limit).expect("errored result did not hold") {
            break r;
        }
    };
    assert!(matches!(ended, Err(f) if f.text == "boom"));
    assert_eq!(outcome.recv_timeout(limit), Ok(b::SteerOutcome::Unknown));
    live.kill();
}

#[test]
fn a_cancelled_control_request_emits_ask_gone_and_sends_no_response() {
    let run = boot();
    let config = run.sb.dir.path().join("claude-config");
    let s = open(&run, &chat(&run)).unwrap();
    s.0.prompt(&"cancel-ask gate; wait done; say after".into())
        .unwrap();
    let (ask, reply) = loop {
        match s.1.recv_timeout(WAIT).unwrap() {
            Event::Ask(ask, reply) => break (ask, reply),
            Event::Ended(..) | Event::Closed | Event::Exited(_) => panic!("ended before ask"),
            _ => {}
        }
    };
    std::fs::write(config.join("gate"), "").unwrap();
    let gone = loop {
        match s.1.recv_timeout(WAIT).unwrap() {
            Event::AskGone(id) => break id,
            Event::Ended(..) | Event::Closed | Event::Exited(_) => panic!("ended before ask_gone"),
            _ => {}
        }
    };
    assert_eq!(gone, ask.tool.id);
    drop(reply);
    std::fs::write(config.join("done"), "").unwrap();
    let (said, _) = until(&s.1, |_, e| matches!(e, Event::Ended(..)));
    assert_eq!(said, "after");
    let log = std::fs::read_to_string(config.join("fake.log")).unwrap_or_default();
    assert!(
        !log.contains("control_response:fake-cancel-"),
        "sent response for cancelled ask: {log}"
    );
}

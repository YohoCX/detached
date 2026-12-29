use detached_core::adapters::CouncilStart;
use detached_core::backend::{Kind as Chat, Spec};
use detached_core::host::{CouncilAct, CouncilOver};

use super::*;
use crate::council::launch;
use crate::session::{Session, State as Run};

fn act(repo: Option<&str>) -> CouncilAct {
    CouncilAct {
        mode: "dialectic".into(),
        over: CouncilOver::Question("Why?".into()),
        repo: repo.map(Into::into),
        intent: Some("pick a cache".into()),
        focus: Some("costs".into()),
        criteria: None,
        paths: vec![],
        depth: None,
        lenses: vec![],
        who: Default::default(),
    }
}

fn free(f: &Fixture, cx: &mut TestAppContext) {
    f.core
        .change_block(BLOCK, |c: &mut Config| c.council = CouncilStart::Free)
        .unwrap();
    cx.update(crate::settings::refresh);
    wait_for(cx, LONG, |cx| {
        let c: Config = crate::settings::Settings::get(cx)
            .block(BLOCK)
            .unwrap_or_default();
        c.council == CouncilStart::Free
    });
}

fn chat(f: &Fixture, cx: &mut TestAppContext) -> Entity<Session> {
    f.list(cx);
    let spec = Spec::new(&CLAUDE, &f.repo, Chat::Chat);
    let chat = cx.update(|cx| Session::open(spec, None, cx));
    wait_for(cx, LONG, |cx| chat.read(cx).state == Run::Idle);
    chat
}

fn launched(
    chat: &Entity<Session>,
    act: CouncilAct,
    cx: &mut TestAppContext,
) -> gpui::Task<Result<serde_json::Value, String>> {
    cx.update(|cx| launch::start(cx, chat.clone(), act))
}

fn call_launch(
    chat: &Entity<Session>,
    act: CouncilAct,
    cx: &mut TestAppContext,
) -> serde_json::Value {
    let t = launched(chat, act, cx);
    cx.foreground_executor().block_test(t).unwrap()
}

#[gpui::test]
fn a_council_starts_in_a_repo_of_the_asking_session_alone(cx: &mut TestAppContext) {
    let f = boot(cx);
    let chat = chat(&f, cx);
    let task = launched(&chat, act(Some("/elsewhere")), cx);
    cx.executor().allow_parking();
    let said = cx.foreground_executor().block_test(task).unwrap_err();
    assert!(
        said.starts_with("/elsewhere is not a repo of this session."),
        "{said}"
    );
    assert!(said.contains(&f.repo), "{said}");
}

#[gpui::test]
fn an_agent_that_asks_for_one_that_is_off_is_told_why_and_nothing_starts(cx: &mut TestAppContext) {
    let f = boot(cx);
    let chat = chat(&f, cx);
    free(&f, cx);
    let who = serde_json::from_value(json!({"agents": {"judge": {"provider": "codex"}}}));
    let act = CouncilAct {
        who: who.unwrap(),
        ..act(None)
    };
    let task = launched(&chat, act, cx);
    cx.executor().allow_parking();
    let said = cx.foreground_executor().block_test(task).unwrap_err();
    assert_eq!(said, "Codex is off in Settings › Installed agents.");
    assert!(cx.update(|cx| live::all(cx).is_empty()));
}

#[gpui::test]
fn a_council_does_not_start_after_its_turn_was_stopped(cx: &mut TestAppContext) {
    let f = boot(cx);
    let chat = chat(&f, cx);
    free(&f, cx);
    chat.update(cx, |s, cx| s.prompt("wait go".into(), cx));
    wait_for(cx, LONG, |cx| chat.read(cx).state == Run::Running);
    let task = launched(&chat, act(None), cx);
    chat.update(cx, |s, cx| s.cancel(cx));
    cx.executor().allow_parking();
    let said = cx.foreground_executor().block_test(task).unwrap_err();
    assert!(said.starts_with("Cancelled"), "{said}");
    assert!(cx.update(|cx| live::all(cx).is_empty()));
}

#[gpui::test]
fn a_council_s_result_reaches_its_asker_s_inbox_and_a_repeat_call_reuses_the_run(
    cx: &mut TestAppContext,
) {
    let f = boot(cx);
    trust(&f);
    mode(
        &f,
        "review",
        &["find", "merge", "verify"],
        &["f1", "f2", "f3"],
    );
    let both = format!("fake: {};{}", finding(1, LINE), done());
    role(&f, "f1", &both);
    role(&f, "f2", &both);
    role(&f, "f3", &format!("fake: {}", done()));
    let group = json!({"action": "report_group", "args": {"ids": ["f1-1", "f2-1"]}});
    role(&f, "merge", &format!("fake: act {group};{}", done()));
    let confirm = format!("fake: {};{}", verdict("f1-1", "confirmed"), done());
    role(&f, "verifier", &confirm);
    let chat = chat(&f, cx);
    free(&f, cx);
    crate::session::tests::turn(&chat, "pong", cx);
    let id = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let review = CouncilAct {
        mode: "review".into(),
        over: CouncilOver::Branch {
            branch: "feat".into(),
            base: None,
        },
        ..act(None)
    };
    cx.executor().allow_parking();
    let first = launched(&chat, review.clone(), cx);
    let first = cx.foreground_executor().block_test(first).unwrap();
    let run = first["run"].as_str().unwrap().to_string();
    assert!(first["next"].as_str().unwrap().contains("inbox"), "{first}");
    let key = format!("council:{run}");
    wait_for(cx, LONG, |cx| {
        crate::inbox::Messages::get(cx)
            .inbox(&id)
            .iter()
            .any(|m| m.id == key)
    });
    let text = cx.read(|cx| {
        let all = crate::inbox::Messages::get(cx).inbox(&id).to_vec();
        all.into_iter().find(|m| m.id == key).unwrap().text
    });
    assert!(
        text.starts_with(&format!("Council {run} (Review `feat`): Done.")),
        "{text}"
    );
    assert!(text.contains("confirmed: 1 (1 major)\n"), "{text}");
    assert!(text.contains("major a.txt:1 x is one\n"), "{text}");
    assert!(
        text.ends_with(&format!("Details: councils(run: \"{run}\")")),
        "{text}"
    );
    let task = first["task"].as_str().unwrap();
    let state = State::replay(&record::read(&record_dir(&f, task, &run)).unwrap());
    let started = state.started.unwrap();
    assert_eq!(started.depth, detached_core::council::mode::Depth::Standard);
    assert_eq!(started.ask.unwrap().focus, "costs");
    let finders = state.participants.iter().filter(|p| p.stage == Stage::Find);
    assert_eq!(finders.count(), 2, "standard seats the mode's first two");
    // The result woke the chat; wait for that turn to settle before launching again.
    wait_for(cx, LONG, |cx| {
        let s = chat.read(cx);
        s.state == Run::Idle && s.wake_due.is_none()
    });
    let again = call_launch(&chat, review.clone(), cx);
    assert_eq!(
        (again["reused"].as_bool(), again["run"].as_str()),
        (Some(true), Some(run.as_str()))
    );
    assert!(
        again["result"].as_str().unwrap().contains("confirmed: 1"),
        "{again}"
    );
    assert!(
        again["next"]
            .as_str()
            .unwrap()
            .contains(&format!("councils(run: \"{run}\")")),
        "{again}"
    );
    let dir = record_dir(&f, task, &run);
    wait_for(cx, LONG, |_| {
        record::read(&dir)
            .ok()
            .and_then(|e| State::replay(&e).ended)
            .is_some()
    });
    cx.update(live::clear_owners);
    let recorded = call_launch(&chat, review.clone(), cx);
    let result = recorded["result"].as_str().unwrap();
    let next = recorded["next"].as_str().unwrap();
    assert_eq!(
        (recorded["reused"].as_bool(), recorded["run"].as_str()),
        (Some(true), Some(run.as_str()))
    );
    assert!(
        result.contains("confirmed: 1") && !result.contains("councils"),
        "{recorded}"
    );
    assert!(
        next.contains("whole") && !next.contains("councils"),
        "{recorded}"
    );
    let deep = CouncilAct {
        depth: Some(detached_core::council::mode::Depth::Deep),
        ..review
    };
    let other = launched(&chat, deep, cx);
    let other = cx.foreground_executor().block_test(other).unwrap();
    assert!(
        other["reused"].is_null() && other["run"] != json!(run),
        "{other}"
    );
    let p = cx.read(|cx| {
        live::all(cx)
            .into_iter()
            .find(|p| p.read(cx).run != run)
            .unwrap()
    });
    ended(&p, cx);
}

#[gpui::test]
fn reuse_checks_ask_subject_base_health_and_concurrent_calls_start_one_run(
    cx: &mut TestAppContext,
) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find"], &["f1", "f2", "f3"]);
    mode(
        &f,
        "dialectic",
        &["find", "rebut", "synthesize"],
        &["thesis", "antithesis"],
    );
    role(&f, "f1", &format!("fake: {}", done()));
    role(&f, "f2", &format!("fake: {}", done()));
    role(&f, "f3", &format!("fake: {}", done()));
    role(&f, "thesis", &format!("fake: {}", done()));
    role(&f, "antithesis", &format!("fake: {}", done()));
    role(&f, "rebuttal", &format!("fake: {}", done()));
    role(
        &f,
        "judge",
        &format!(
            "fake: act {};{}",
            json!({"action": "report_synthesis", "args": {"recommendation": "pick A", "why": "faster"}}),
            done()
        ),
    );
    let chat = chat(&f, cx);
    free(&f, cx);
    crate::session::tests::turn(&chat, "pong", cx);
    cx.executor().allow_parking();

    // Two concurrent identical calls start one run.
    let base_act = CouncilAct {
        mode: "review".into(),
        over: CouncilOver::Branch {
            branch: "feat".into(),
            base: Some("main".into()),
        },
        ..act(None)
    };
    let a = launched(&chat, base_act.clone(), cx);
    let b = launched(&chat, base_act.clone(), cx);
    let (ra, rb) = cx
        .foreground_executor()
        .block_test(futures::future::join(a, b));
    let (ra, rb) = (ra.unwrap(), rb.unwrap());
    assert_eq!(ra["run"], rb["run"], "{ra} vs {rb}");
    assert_ne!(
        ra["reused"].is_null(),
        rb["reused"].is_null(),
        "one started, one reused: {ra} / {rb}"
    );
    assert_eq!(cx.read(|cx| live::all(cx).len()), 1);
    let sid = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let finish = |id: &str, cx: &mut TestAppContext| {
        let p = cx.read(|cx| {
            live::all(cx)
                .into_iter()
                .find(|p| p.read(cx).run == id)
                .unwrap()
        });
        ended(&p, cx);
        let key = format!("council:{id}");
        wait_for(cx, LONG, |cx| {
            crate::inbox::Messages::get(cx)
                .inbox(&sid)
                .iter()
                .any(|m| m.id == key)
        });
        wait_for(cx, LONG, |cx| {
            let s = chat.read(cx);
            s.state == Run::Idle && s.wake_due.is_none()
        });
    };
    let run1 = ra["run"].as_str().unwrap().to_string();
    finish(&run1, cx);

    // Explicit effective lenses ["f1", "f2"] at standard depth match default standard ["f1", "f2"].
    let same_lenses = CouncilAct {
        lenses: vec!["f1".into(), "f2".into()],
        ..base_act.clone()
    };
    let r = call_launch(&chat, same_lenses, cx);
    assert_eq!(
        (r["reused"].as_bool(), r["run"].as_str()),
        (Some(true), Some(run1.as_str()))
    );

    // Different ask does not reuse.
    let diff_ask = CouncilAct {
        focus: Some("security".into()),
        ..base_act.clone()
    };
    let r = call_launch(&chat, diff_ask, cx);
    assert!(r["reused"].is_null() && r["run"] != json!(run1), "{r}");
    finish(r["run"].as_str().unwrap(), cx);

    // Neither do other participants, whose run is then reused by the same call.
    let who = serde_json::from_value(json!({"agents": {"f2": {"model": "haiku"}}})).unwrap();
    let diff_who = CouncilAct {
        who,
        ..base_act.clone()
    };
    let r = call_launch(&chat, diff_who.clone(), cx);
    assert!(r["reused"].is_null() && r["run"] != json!(run1), "{r}");
    finish(r["run"].as_str().unwrap(), cx);
    let again = call_launch(&chat, diff_who, cx);
    assert_eq!((&again["reused"], &again["run"]), (&json!(true), &r["run"]));

    // Different base SHA does not reuse.
    let diff_base = CouncilAct {
        over: CouncilOver::Branch {
            branch: "feat".into(),
            base: Some("feat".into()),
        },
        ..base_act.clone()
    };
    let r = call_launch(&chat, diff_base, cx);
    assert!(r["reused"].is_null() && r["run"] != json!(run1), "{r}");
    finish(r["run"].as_str().unwrap(), cx);

    // Two questions with the same 40-char prefix do not collide.
    let prefix = "a".repeat(42);
    let q1 = CouncilAct {
        over: CouncilOver::Question(format!("{prefix}-one")),
        ..act(None)
    };
    let q2 = CouncilAct {
        over: CouncilOver::Question(format!("{prefix}-two")),
        ..act(None)
    };
    let rq1 = call_launch(&chat, q1, cx);
    finish(rq1["run"].as_str().unwrap(), cx);
    let rq2 = call_launch(&chat, q2, cx);
    assert!(rq2["reused"].is_null() && rq2["run"] != rq1["run"], "{rq2}");
    finish(rq2["run"].as_str().unwrap(), cx);

    // A cancelled/degraded/incomplete run is never reused.
    let chat2 = self::chat(&f, cx);
    crate::session::tests::turn(&chat2, "pong", cx);
    let fresh = CouncilAct {
        focus: Some("cancel-me".into()),
        ..base_act.clone()
    };
    role(&f, "f1", "fake: wait go");
    let started = call_launch(&chat2, fresh.clone(), cx);
    let cancel_id = started["run"].as_str().unwrap().to_string();
    let pc = cx.read(|cx| {
        live::all(cx)
            .into_iter()
            .find(|p| p.read(cx).run == cancel_id)
            .unwrap()
    });
    pc.update(cx, |p, cx| p.cancel(cx));
    role(&f, "f1", &format!("fake: {}", done()));
    let after = call_launch(&chat, fresh, cx);
    assert!(
        after["reused"].is_null() && after["run"] != json!(cancel_id),
        "cancelled run must not be reused: {after}"
    );
    wait_for(cx, LONG, |cx| {
        matches!(pc.read(cx).phase, Phase::Ended | Phase::Failed(_))
    });
    finish(after["run"].as_str().unwrap(), cx);
    // A recorded degraded/incomplete run is never reused.
    cx.update(live::clear_owners);
    let dir = record_dir(&f, "feat", "degraded-1");
    let rec = record::Record::create(&dir).unwrap();
    let head_sha = git(&f, &["rev-parse", "feat"]).trim().to_string();
    let base_sha = git(&f, &["merge-base", "main", "feat"]).trim().to_string();
    let degraded_act = CouncilAct {
        focus: Some("degraded-check".into()),
        ..base_act.clone()
    };
    let s_deg = detached_core::council::run::start_of(&f.core, &degraded_act, &f.repo).unwrap();
    let started_deg = record::Started {
        subject: record::Subject {
            repo: f.repo.clone(),
            branch: "feat".into(),
            remote: false,
            base: "main".into(),
            base_sha,
            head_sha,
            of: Default::default(),
        },
        mode: "review".into(),
        trusted: true,
        seats: vec![
            detached_core::council::mode::Seat {
                role: "f1".into(),
                model: "opus".into(),
                provider: "claude".into(),
                effort: "medium".into(),
            },
            detached_core::council::mode::Seat {
                role: "f2".into(),
                model: "opus".into(),
                provider: "claude".into(),
                effort: "medium".into(),
            },
        ],
        prompts: Default::default(),
        cli: None,
        schema: record::SCHEMA,
        limits: vec![],
        priors: vec![],
        untrusted: false,
        budget: None,
        codex: false,
        ask: s_deg.ask,
        depth: s_deg.depth,
        lenses: vec![],
        session: None,
        who: Default::default(),
    };
    rec.append(1, &record::Event::RunStarted(Box::new(started_deg)))
        .unwrap();
    rec.append(
        2,
        &record::Event::RunEnded(End::Done {
            gate: Some(Gate::Incomplete),
        }),
    )
    .unwrap();
    let r = call_launch(&chat, degraded_act, cx);
    assert!(
        r["reused"].is_null() && r["run"] != json!("degraded-1"),
        "incomplete recorded run must not be reused: {r}"
    );
    finish(r["run"].as_str().unwrap(), cx);

    // A stopped turn cannot reuse a live run or mutate its askers or wake.
    let live_act = CouncilAct {
        focus: Some("live-cancel-check".into()),
        ..base_act
    };
    role(&f, "f1", "fake: wait go");
    role(&f, "f2", "fake: wait go");
    let running = call_launch(&chat2, live_act.clone(), cx);
    let running_id = running["run"].as_str().unwrap().to_string();
    let live_p = cx.read(|cx| {
        live::all(cx)
            .into_iter()
            .find(|p| p.read(cx).run == running_id)
            .unwrap()
    });
    wait_for(cx, LONG, |cx| live_p.read(cx).phase == Phase::Running);
    cx.update(|cx| crate::inbox::set_wake(cx, &sid, false));
    wait_for(cx, LONG, |cx| {
        !crate::inbox::Messages::get(cx).saved.wake.contains(&sid)
    });
    chat.update(cx, |s, cx| s.prompt("wait go".into(), cx));
    wait_for(cx, LONG, |cx| chat.read(cx).state == Run::Running);
    let stopped = launched(&chat, live_act, cx);
    chat.update(cx, |s, cx| s.cancel(cx));
    let err = cx.foreground_executor().block_test(stopped).unwrap_err();
    assert!(err.starts_with("Cancelled"), "{err}");
    assert!(
        live_p.read_with(cx, |p, _| !p.askers.contains(&sid)),
        "cancelled turn must not attach asker"
    );
    assert!(
        !cx.read(|cx| crate::inbox::Messages::get(cx).saved.wake.contains(&sid)),
        "cancelled turn must not enable wake"
    );
    live_p.update(cx, |p, cx| p.cancel(cx));
    ended(&live_p, cx);
}

#[gpui::test]
fn dialectic_reuse_matches_configured_seats_when_a_provider_lacks_cli(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    f.core
        .change_block(BLOCK, |c: &mut Config| {
            c.claude = true;
            c.codex = true;
            c.antigravity = true;
            c.cli.insert("codex".into(), "/nowhere/codex".into());
            c.cli
                .insert("antigravity".into(), "/nowhere/antigravity".into());
        })
        .unwrap();
    mode(
        &f,
        "dialectic",
        &["find", "rebut", "synthesize"],
        &["thesis", "antithesis", "challenger"],
    );
    let noted = |note: &str| {
        let done = json!({"action": "done", "args": {"nothing_found": false, "note": note}});
        format!("fake: act {done}")
    };
    role(&f, "thesis", &noted("FOR"));
    role(&f, "antithesis", &noted("AGAINST"));
    role(&f, "challenger", &noted("THIRD"));
    role(
        &f,
        "rebuttal",
        &noted("POSITION: agree\nOBJECTION: none\nAgree."),
    );
    role(
        &f,
        "judge",
        &format!(
            "fake: act {};{}",
            json!({"action": "report_synthesis", "args": {"recommendation": "pick A", "why": "faster"}}),
            done()
        ),
    );
    let chat = chat(&f, cx);
    free(&f, cx);
    crate::session::tests::turn(&chat, "pong", cx);
    let sid = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    cx.executor().allow_parking();

    let first = call_launch(&chat, act(None), cx);
    let run = first["run"].as_str().unwrap().to_string();
    let task = first["task"].as_str().unwrap().to_string();
    let p = cx.read(|cx| {
        live::all(cx)
            .into_iter()
            .find(|p| p.read(cx).run == run)
            .unwrap()
    });
    ended(&p, cx);
    let key = format!("council:{run}");
    wait_for(cx, LONG, |cx| {
        crate::inbox::Messages::get(cx)
            .inbox(&sid)
            .iter()
            .any(|m| m.id == key)
    });
    wait_for(cx, LONG, |cx| {
        let s = chat.read(cx);
        s.state == Run::Idle && s.wake_due.is_none()
    });
    let dir = record_dir(&f, &task, &run);
    let state = State::replay(&record::read(&dir).unwrap());
    assert!(
        !state
            .participants
            .iter()
            .any(|p| p.status == Status::Degraded),
        "first run must finish healthy: {:?}",
        state.participants
    );
    let started = state.started.unwrap();
    let seats: Vec<&str> = started.seats.iter().map(|s| s.role.as_str()).collect();
    assert_eq!(seats, ["thesis", "antithesis"]);

    let again = call_launch(&chat, act(None), cx);
    assert_eq!(
        (again["reused"].as_bool(), again["run"].as_str()),
        (Some(true), Some(run.as_str())),
        "live repeat must reuse: {again}"
    );
    assert_eq!(cx.read(|cx| live::all(cx).len()), 1);

    cx.update(live::clear_owners);
    let recorded = call_launch(&chat, act(None), cx);
    assert_eq!(
        (recorded["reused"].as_bool(), recorded["run"].as_str()),
        (Some(true), Some(run.as_str())),
        "recorded repeat must reuse: {recorded}"
    );
}

#[gpui::test]
fn a_paused_council_notifies_its_asker_once(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find"], &["f1", "f2", "f3"]);
    role(
        &f,
        "f1",
        &format!(
            "fake: wait f1go;first rl fail 429 rate limit exceeded;wait p4go;first p4 out-of-usage;{}",
            done()
        ),
    );
    role(
        &f,
        "f2",
        &format!("fake: wait p2go;first p2 out-of-usage;{}", done()),
    );
    role(
        &f,
        "f3",
        &format!("fake: wait p3go;first p3 out-of-usage;{}", done()),
    );
    let chat = chat(&f, cx);
    let chat2 = cx.update(|cx| Session::open(Spec::new(&CLAUDE, &f.repo, Chat::Chat), None, cx));
    wait_for(cx, LONG, |cx| chat2.read(cx).state == Run::Idle);
    free(&f, cx);
    crate::session::tests::turn(&chat, "pong", cx);
    crate::session::tests::turn(&chat2, "pong", cx);
    let sid = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let paused_act = CouncilAct {
        mode: "review".into(),
        over: CouncilOver::Branch {
            branch: "feat".into(),
            base: None,
        },
        depth: Some(detached_core::council::mode::Depth::Deep),
        ..act(None)
    };
    cx.executor().allow_parking();
    let started = call_launch(&chat, paused_act.clone(), cx);
    let run = started["run"].as_str().unwrap().to_string();
    let p = cx.read(|cx| {
        live::all(cx)
            .into_iter()
            .find(|p| p.read(cx).run == run)
            .unwrap()
    });
    // Wait until all three finders are running before triggering the backoff and pauses.
    wait_for(cx, LONG, |cx| {
        let p = p.read(cx);
        p.live.len() == 3
            && p.live.iter().all(|l| {
                l.session
                    .as_ref()
                    .is_some_and(|s| s.read(cx).state == Run::Running)
            })
    });
    let cfg = f.dir.path().join("claude-config");
    std::fs::write(cfg.join("f1go"), "").unwrap();
    // Auto-backoff pause does not notify askers.
    wait_for(cx, LONG, |cx| {
        p.read(cx)
            .state
            .paused
            .as_deref()
            .is_some_and(|r| r.contains("backing off"))
    });
    assert!(
        !cx.read(|cx| {
            crate::inbox::Messages::get(cx)
                .inbox(&sid)
                .iter()
                .any(|m| m.id.contains(":paused"))
        }),
        "auto-backoff must not send manual pause notice"
    );
    // Manual pause from f2 replaces the backoff reason and notifies once.
    std::fs::write(cfg.join("p2go"), "").unwrap();
    let first_key = format!("council:{run}:paused:1");
    wait_for(cx, LONG, |cx| {
        crate::inbox::Messages::get(cx)
            .inbox(&sid)
            .iter()
            .any(|m| m.id == first_key)
    });
    assert!(p.read_with(cx, |p, _| {
        p.state
            .paused
            .as_deref()
            .is_some_and(|r| r.contains("out of extra usage"))
    }));
    // Second manual pause from f3 while already paused sends no duplicate notice.
    std::fs::write(cfg.join("p3go"), "").unwrap();
    wait_for(cx, LONG, |cx| {
        cfg.join("p3").exists()
            && p.read(cx)
                .live
                .iter()
                .find(|l| l.name == "f3")
                .is_some_and(|l| {
                    l.session
                        .as_ref()
                        .is_some_and(|s| s.read(cx).state == Run::Idle)
                })
    });
    let pause_ids = |cx: &mut TestAppContext| -> Vec<String> {
        cx.read(|cx| {
            crate::inbox::Messages::get(cx)
                .inbox(&sid)
                .iter()
                .filter(|m| m.id.contains(":paused"))
                .map(|m| m.id.clone())
                .collect()
        })
    };
    assert_eq!(pause_ids(cx), [first_key.as_str()]);
    // A manually paused run blocks a duplicate launch until the owner resumes it.
    let runs_before = cx.read(|cx| live::all(cx).len());
    let task = launched(&chat2, paused_act, cx);
    let err = cx.foreground_executor().block_test(task).unwrap_err();
    assert!(
        err.contains(&run) && err.contains("paused until the owner presses Go on"),
        "{err}"
    );
    assert_eq!(cx.read(|cx| live::all(cx).len()), runs_before);
    // Resuming and pausing again delivers a second notice with a distinct id.
    std::fs::write(cfg.join("p4go"), "").unwrap();
    p.update(cx, |p, cx| p.resume(cx));
    let second_key = format!("council:{run}:paused:2");
    wait_for(cx, LONG, |cx| {
        crate::inbox::Messages::get(cx)
            .inbox(&sid)
            .iter()
            .any(|m| m.id == second_key)
    });
    assert_eq!(pause_ids(cx), [first_key, second_key]);
    // Cancelling delivers the final council:<run> summary.
    p.update(cx, |p, cx| p.cancel(cx));
    ended(&p, cx);
    let final_key = format!("council:{run}");
    wait_for(cx, LONG, |cx| {
        crate::inbox::Messages::get(cx)
            .inbox(&sid)
            .iter()
            .any(|m| m.id == final_key)
    });
    let final_text = cx.read(|cx| {
        crate::inbox::Messages::get(cx)
            .inbox(&sid)
            .iter()
            .find(|m| m.id == final_key)
            .unwrap()
            .text
            .clone()
    });
    assert!(final_text.contains("Cancelled"), "{final_text}");
}

#[test]
fn summary_formats_brainstorm_dialectic_triage_pre_existing_and_truncation() {
    use detached_core::council::record::{Event, Started, Subject};
    use detached_core::host::{
        Answer, Class, Finding, Idea, Judged, Outcome, Rank, Severity, Synthesis, Verdict,
    };
    let start = |mode: &str| {
        Event::RunStarted(Box::new(Started {
            subject: Subject {
                repo: "/r".into(),
                branch: "main".into(),
                remote: false,
                base: "main".into(),
                base_sha: "a".repeat(40),
                head_sha: "a".repeat(40),
                of: Default::default(),
            },
            mode: mode.into(),
            trusted: true,
            seats: vec![],
            prompts: Default::default(),
            cli: None,
            schema: record::SCHEMA,
            limits: vec![],
            priors: vec![],
            untrusted: false,
            budget: None,
            codex: false,
            ask: None,
            depth: Default::default(),
            lenses: vec![],
            session: None,
            who: Default::default(),
        }))
    };

    // Brainstorm: ranked clusters, no findings counts.
    let bs = State::replay(&[
        (1, start("brainstorm")),
        (
            2,
            Event::Idea {
                participant: "smallest".into(),
                id: "i1".into(),
                idea: Idea {
                    title: "Cache in SQLite".into(),
                    body: "b".into(),
                },
            },
        ),
        (
            3,
            Event::Idea {
                participant: "bold".into(),
                id: "i2".into(),
                idea: Idea {
                    title: "Cache in SQLite WAL".into(),
                    body: "b".into(),
                },
            },
        ),
        (
            4,
            Event::Group {
                participant: "cluster".into(),
                ids: vec!["i1".into(), "i2".into()],
            },
        ),
        (
            5,
            Event::Rank {
                participant: "ranker".into(),
                rank: Rank {
                    idea: "i1".into(),
                    value: 5,
                    cost: 2,
                    reason: "fast and simple".into(),
                },
            },
        ),
        (6, Event::RunEnded(End::Done { gate: None })),
    ]);
    let s = live::summary("b1", "Brainstorm “cache”", &bs, None, false);
    assert!(s.contains("ideas: 1\n"), "{s}");
    assert!(
        s.contains("- Cache in SQLite (+1 similar) (value 5/5, cost 2/5 — fast and simple)"),
        "{s}"
    );
    assert!(!s.contains("confirmed:") && !s.contains("rejected:"), "{s}");

    // Dialectic: recommendation + why, no findings counts.
    let dia = State::replay(&[
        (1, start("dialectic")),
        (
            2,
            Event::Synthesis {
                participant: "judge".into(),
                synthesis: Synthesis {
                    recommendation: "Use disk cache".into(),
                    why: "RAM grows unbounded at 100k files".into(),
                },
            },
        ),
        (3, Event::RunEnded(End::Done { gate: None })),
    ]);
    let s = live::summary("d1", "Dialectic “cache”", &dia, None, true);
    assert!(s.contains("recommends: Use disk cache\n"), "{s}");
    assert!(
        s.contains("why: RAM grows unbounded at 100k files\n"),
        "{s}"
    );
    assert!(!s.contains("confirmed:") && !s.contains("rejected:"), "{s}");

    // Triage: outcome + matching reasoning, no findings counts.
    let tri = State::replay(&[
        (1, start("triage")),
        (
            2,
            Event::Outcome {
                participant: "synthesizer".into(),
                outcome: Outcome {
                    recommend: Answer::Split,
                    accept: "a".into(),
                    decline: "d".into(),
                    defer: "df".into(),
                    ask_author: "aa".into(),
                    split: "touches two unrelated subsystems".into(),
                    duplicate: "dup".into(),
                },
            },
        ),
        (3, Event::RunEnded(End::Done { gate: None })),
    ]);
    let s = live::summary("t1", "Triage !7", &tri, None, true);
    assert!(s.contains("recommends: split\n"), "{s}");
    assert!(s.contains("why: touches two unrelated subsystems\n"), "{s}");
    assert!(!s.contains("confirmed:") && !s.contains("rejected:"), "{s}");

    // Review: pre_existing counted separately from rejected, and truncation reports remainder.
    let mut events = vec![(1, start("review"))];
    let push_finding =
        |events: &mut Vec<(i64, Event)>, at: i64, id: &str, title: &str, v: Judged| {
            events.push((
                at,
                Event::Finding {
                    participant: "f1".into(),
                    id: id.into(),
                    finding: Finding {
                        severity: Severity::Major,
                        class: Class::Correctness,
                        title: title.into(),
                        body: "b".into(),
                        fix: None,
                        file: "src/module.rs".into(),
                        line: at as u32,
                        end_line: None,
                        quote: "q".into(),
                        lenses: vec!["bugs".into()],
                    },
                    unverified: None,
                },
            ));
            events.push((
                at + 1,
                Event::Verdict {
                    participant: "v1".into(),
                    model: "sonnet".into(),
                    verdict: Verdict {
                        finding: id.into(),
                        verdict: v,
                        quote: "q".into(),
                        body: None,
                        same_as: None,
                    },
                    earlier: vec![],
                },
            ));
        };
    push_finding(&mut events, 10, "pre", "old issue", Judged::PreExisting);
    push_finding(&mut events, 12, "rej", "false positive", Judged::Rejected);
    for i in 0..40 {
        let title = format!("confirmed problem number {i} {}", "x".repeat(40));
        push_finding(
            &mut events,
            20 + i * 2,
            &format!("c{i}"),
            &title,
            Judged::Confirmed,
        );
    }
    events.push((200, Event::RunEnded(End::Done { gate: None })));
    let rev = State::replay(&events);
    let s = live::summary("r1", "Review `feat`", &rev, None, false);
    assert!(s.contains("pre_existing: 1 (1 major)\n"), "{s}");
    assert!(s.contains("rejected: 1 (1 major)\n"), "{s}");
    assert!(s.contains("… and ") && s.contains(" more\n"), "{s}");
    assert!(s.len() <= 2048, "len {}", s.len());
}

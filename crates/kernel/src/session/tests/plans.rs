//! Plan loop execution, checkpoints, quota waits, and recovery.

use super::*;

#[cfg(unix)]
#[gpui::test]
fn a_plan_launch_fails_if_its_first_checkpoint_cannot_be_saved(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", cx);
    let plan = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree",
        "steps": [{"item": "fake: wait pending", "check": "true"}]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&plan), cx);
    chat.update(cx, |s, cx| s.prompt(act_prompt(&plan), cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    let store = run_record::Store::open(&f.core, Path::new(&checkout)).unwrap();
    let plans = store.plan_store().unwrap();
    std::fs::create_dir_all(plans.parent().unwrap()).unwrap();
    std::fs::write(plans, "").unwrap();
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    let response = cx.read(|cx| said_from(&chat, 0, cx));
    assert!(response.contains("error: "), "{response}");
    cx.read(|cx| {
        assert!(!plan_loop::busy(cx, &checkout));
        assert!(
            !chat
                .read(cx)
                .items
                .iter()
                .any(|i| matches!(i, Item::Act(Act::Loop(_))))
        );
        let (ws, owner) = chat.read(cx).who.workset.as_ref().unwrap();
        assert!(
            sessions::tasks::list(&f.core, ws, owner)
                .unwrap()
                .tasks
                .is_empty()
        );
    });
}

#[cfg(unix)]
#[gpui::test]
fn a_plan_step_s_act_on_the_list_waits_for_the_owner(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (owner, checkout) = plan_room(&f, "true", cx);
    let mut spec = Spec::new(f.provider, &checkout, Kind::Chat);
    spec.mode = Mode::Auto.as_str().into();
    let chat = cx.update(|cx| Session::open_in_workset(spec, None, vec![], owner, cx));
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    let launch = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree",
        "steps": [{"item": "fake: bash dropdb shop", "check": "true"}],
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&launch), cx);
    chat.update(cx, |s, cx| s.prompt(act_prompt(&launch), cx));
    let step = |cx: &App| {
        all(cx).find(|s| {
            let s = s.read(cx);
            matches!(s.worker, Some(Worker::Step(_))) && !s.replies.is_empty()
        })
    };
    wait_until(cx, |cx| step(cx).is_some());
    let worker = cx.read(step).unwrap();
    let ask = worker.read_with(cx, |s, _| s.replies.keys().next().unwrap().clone());
    assert!(cx.read(|cx| crate::waiting::Waiting::get(cx).ask(&ask).is_some()));
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    let heard = turn(&chat, "status", cx);
    assert!(heard.contains("Waits for the owner's answer"), "{heard}");
    let answer = json!({"action": "answer", "args": {"ask": ask, "allow": true}});
    let said = turn(&chat, &act_prompt(&answer), cx);
    assert!(said.contains("waits for that answer"), "{said}");
    assert!(!worker.read_with(cx, |s, _| s.replies.is_empty()));
}

#[cfg(unix)]
#[gpui::test]
fn a_plan_retries_a_failed_gate_in_place_then_dispatches_a_fresh_worker(cx: &mut TestAppContext) {
    use detached_core::run_record::GateResult;

    let f = boot_fake(cx, Fake::Claude);
    let repo = Path::new(&f.repo);
    let (chat, checkout) = plan_chat(
        &f,
        r#"if [ ! -p ../release-gate ]; then mkfifo ../release-gate && read -r go < ../release-gate; fi
test "$(cat result.txt)" = good || { echo 'error: result is not good'; exit 7; }"#,
        cx,
    );
    let checkout = checkout.as_str();
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let launch = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "budget": 200, "steps": [
            {"item": "fake: write result.txt bad; commit first; report-step First attempt\n\
             fake-resume: write result.txt good; commit repair; report-step Fixed first result",
                "check": "result.txt contains good"},
            {"item": "fake: wait loop-second; write second.txt done; commit second; report-step Added second result",
                "check": "second.txt exists"},
        ]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&launch), cx);
    let prompt = act_prompt(&launch);
    chat.update(cx, |s, cx| s.prompt(prompt, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    assert!(!Path::new(checkout).join("result.txt").exists());
    assert!(!repo.join(".git/detached/loop").exists());
    answer_plan(&chat, Answer::Once, cx);
    let gate = f.dir.path().join("release-gate");
    wait_until(cx, |cx| {
        gate.exists() && !all(cx).any(|s| s.read(cx).busy())
    });
    assert!(cx.read(crate::keep_awake::requested));
    std::fs::write(gate, "go\n").unwrap();
    wait_until(cx, |cx| {
        chat.read(cx).state == State::Idle
            && inbox::Messages::get(cx)
                .inbox(&conductor)
                .iter()
                .any(|m| m.report && m.text.contains("error: result is not good"))
    });
    let store = run_record::Store::open(&f.core, repo).unwrap();
    let failed = store.steps().unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].gate, Some(GateResult::Failed));
    let first = failed[0].step.as_ref().unwrap();
    let first_worker = first.worker.as_deref().unwrap();
    assert_eq!(first.attempts, 1);
    let state_path = repo
        .join(".git/detached/loop")
        .join(&first.plan)
        .join("STATE");
    let paused = std::fs::read_to_string(&state_path).unwrap();
    assert!(paused.contains("Completed 0 of 2 steps"));
    assert!(paused.contains(&format!("Verified HEAD {}", first.base_sha)));
    assert!(paused.contains("The check failed."));
    assert!(!Path::new(checkout).join("second.txt").exists());
    let resume = json!({"action": "resume_loop", "args": {"plan": first.plan, "hint": "Fix the first result."}});
    assert!(turn(&chat, &format!("act {resume}"), cx).contains(r#""resuming":true"#));
    wait_until(cx, |cx| {
        inbox::Messages::get(cx)
            .inbox(&conductor)
            .iter()
            .any(|m| m.report && m.text.contains("budget of 200 tokens"))
    });
    assert!(!Path::new(checkout).join("second.txt").exists());
    let prompt = format!("act {resume}");
    chat.update(cx, |s, cx| s.prompt(prompt.clone(), cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Rejected, cx);
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    assert_eq!(store.steps().unwrap().len(), 1);
    chat.update(cx, |s, cx| s.prompt(prompt, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| {
        all(cx).any(|worker| {
            let s = worker.read(cx);
            s.is_worker()
                && s.turn_at().is_some()
                && s.items.iter().any(|i| {
                    matches!(i, Item::User(p)
                if p.contains("Completed 1 of 2 steps") && p.contains("Fixed first result"))
                })
        })
    });
    let advancing = std::fs::read_to_string(&state_path).unwrap();
    let checkpoint = std::fs::read_to_string(state_path.with_file_name("active.json")).unwrap();
    assert!(checkpoint.contains("Dispatched") && checkpoint.contains("loop-second"));
    let section = format!("\nSTATE\n{}\n\nPrevious report", advancing.trim_end());
    assert!(cx.update(|cx| all(cx).any(|worker| {
        worker
            .read(cx)
            .items
            .iter()
            .any(|i| matches!(i, Item::User(p) if p.contains(&section)))
    })));
    std::fs::write(f.dir.path().join("claude-config/loop-second"), "").unwrap();
    wait_until(cx, |cx| {
        inbox::Messages::get(cx)
            .inbox(&conductor)
            .iter()
            .any(|m| m.report && m.text.contains("passed step 2 of 2"))
    });
    let mut records = store.steps().unwrap();
    records.sort_by_key(|r| r.step.as_ref().unwrap().index);
    assert_eq!(records.len(), 2);
    assert!(records.iter().all(|r| r.gate == Some(GateResult::Passed)));
    let first = records[0].step.as_ref().unwrap();
    let second = records[1].step.as_ref().unwrap();
    assert_eq!(first.attempts, 2);
    assert_eq!(first.worker.as_deref(), Some(first_worker));
    assert_eq!(records[0].metrics.tokens, Some((200, 20)));
    assert_ne!(first.worker, second.worker);
    assert_eq!(first.report.as_ref().unwrap().sha, second.base_sha);
    let finished = std::fs::read_to_string(state_path).unwrap();
    assert!(finished.contains("Completed 2 of 2 steps"));
    assert!(finished.contains(&format!(
        "Verified HEAD {}",
        second.report.as_ref().unwrap().sha
    )));
    assert_eq!(
        std::fs::read_to_string(Path::new(checkout).join("second.txt")).unwrap(),
        "done"
    );
    let (ws, id) = chat.read_with(cx, |s, _| s.who.workset.clone().unwrap());
    let by = format!("loop:{}", first.plan);
    wait_until(cx, |_| {
        sessions::tasks::list(&f.core, &ws, &id).is_ok_and(|list| {
            list.tasks.len() == 2
                && list
                    .tasks
                    .iter()
                    .all(|t| t.done() && t.by.as_deref() == Some(&by))
        })
    });
}

/// A step that rewrites a trusted settings file without changing its items keeps running.
#[cfg(unix)]
#[gpui::test]
fn a_step_whose_trust_file_bytes_moved_with_the_same_items_goes_on(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (owner, checkout) = plan_room(&f, "true", cx);
    let hook = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"echo hi"}]}]}}"#;
    let settings = Path::new(&checkout).join(".claude/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(&settings, hook).unwrap();
    let id = ["-c", "user.name=T", "-c", "user.email=t@example.com"];
    let git = |args: &[&str]| {
        let args = [&id[..], args].concat();
        detached_core::git::runner::out(
            &f.core.env(),
            Path::new(&checkout),
            &args,
            detached_core::git::runner::Kind::Write,
        )
        .unwrap();
    };
    git(&["add", "-A"]);
    git(&["commit", "-qm", "settings"]);
    let project = detached_core::trust::project(&f.core.env(), Path::new(&checkout)).unwrap();
    detached_core::trust::trust(&f.core.config_dir, &checkout, &project).unwrap();
    let root = sessions::chat_root(&f.core, &owner.0, &owner.1)
        .unwrap()
        .join("chat");
    let spec = Spec::new(f.provider, root.to_str().unwrap(), Kind::Chat);
    let chat = cx.update(|cx| Session::open_in_workset(spec, None, vec![], owner, cx));
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    let plan = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "steps": [{
            "item": format!("fake: write .claude/settings.json  {hook}; wait go; commit moved; report-step Done"),
            "check": "Check the result"
        }]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&plan), cx);
    let prompt = act_prompt(&plan);
    chat.update(cx, |s, cx| s.prompt(prompt, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| {
        all(cx).any(|s| {
            let s = s.read(cx);
            s.is_worker()
                && (s.access.trees.first()).is_some_and(|t| t.fingerprint != project.fingerprint)
        })
    });
    assert!(cx.read(|cx| all(cx).all(|s| s.read(cx).state != State::Ended(End::Trust))));
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    wait_until(cx, |cx| {
        inbox::Messages::get(cx)
            .inbox(&conductor)
            .iter()
            .any(|m| m.report && m.text.contains("passed step 1 of 1"))
    });
}

#[cfg(unix)]
#[gpui::test]
fn a_plan_checkpoints_when_a_running_steps_trust_is_revoked(cx: &mut TestAppContext) {
    use detached_core::council::marks;
    use detached_core::settings::repo_defaults::{self, ExceptionEdit, TrustSetting};

    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "echo checked > ../gate-ran", cx);
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let plan = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "steps": [{
            "item": "fake: bash echo orchestrated; wait trusted; write result.txt done; commit result; report-step Done",
            "check": "Check the result"
        }]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&plan), cx);
    let prompt = act_prompt(&plan);
    chat.update(cx, |s, cx| s.prompt(prompt, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| {
        all(cx).any(|s| {
            let s = s.read(cx);
            s.is_worker()
                && s.items
                    .iter()
                    .any(|i| matches!(i, Item::Text(t) if t.contains("ran echo orchestrated")))
        })
    });
    let set_trust = |cx: &mut TestAppContext, trusted| {
        let (core, repo) = (f.core.clone(), f.repo.clone());
        let change = cx.update(|cx| {
            blocking::run(cx, move || {
                if trusted {
                    marks::mark_repo(&core, &repo)
                } else {
                    let ws = core.get_settings().workspaces[0].id.clone();
                    let no = ExceptionEdit::Trust(Some(TrustSetting::untrusted()));
                    repo_defaults::edit_exception(&core, &ws, &repo, no).map(drop)
                }
            })
        });
        cx.foreground_executor().block_test(change).unwrap();
    };
    set_trust(cx, false);
    let reported = |cx: &App, text: &str| {
        inbox::Messages::get(cx)
            .inbox(&conductor)
            .iter()
            .any(|m| m.report && m.text.contains(text))
    };
    wait_until(cx, |cx| {
        reported(cx, "paused at a checkpoint") && chat.read(cx).state == State::Idle
    });
    let store = run_record::Store::open(&f.core, Path::new(&checkout)).unwrap();
    assert!(store.steps().unwrap().is_empty());
    let (id, saved) = store.active_plans::<Value>().unwrap().remove(0).unwrap();
    assert!(
        saved[1]["checkpoint"]
            .as_str()
            .unwrap()
            .contains("trusted checkout")
    );
    assert!(!f.dir.path().join("gate-ran").exists());
    assert!(!Path::new(&checkout).join("result.txt").exists());

    set_trust(cx, true);
    let resume = format!(
        "act {}",
        json!({"action": "resume_loop", "args": {"plan": id}})
    );
    chat.update(cx, |s, cx| s.prompt(resume, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    assert!(chat.read_with(
        cx,
        |s, _| matches!(s.items.last(), Some(Item::Ask { tool, .. })
        if tool.input.as_ref().is_some_and(|input| input["resume_reason"].is_string()))
    ));
    answer_plan(&chat, Answer::Once, cx);
    std::fs::write(f.dir.path().join("claude-config/trusted"), "").unwrap();
    wait_until(cx, |cx| reported(cx, "passed step 1 of 1"));
    assert!(f.dir.path().join("gate-ran").exists());
}

#[cfg(unix)]
#[gpui::test]
fn a_confirmed_resume_accepts_a_branch_moved_outside_the_plan(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", cx);
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let git = |args: &[&str]| {
        use detached_core::git::runner::{Kind, out};
        out(&f.core.env(), Path::new(&f.repo), args, Kind::Write).unwrap();
    };
    git(&["branch", "kept"]);
    let plan = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "steps": [{
            "item": "fake: wait moved; write result.txt done; commit result; report-step Done",
            "check": "Check the result"
        }]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&plan), cx);
    let prompt = act_prompt(&plan);
    chat.update(cx, |s, cx| s.prompt(prompt, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| all(cx).any(|s| s.read(cx).is_worker()));
    git(&["tag", "fetched"]);
    git(&["update-ref", "refs/remotes/origin/fetched", "HEAD"]);
    git(&["branch", "-D", "kept"]);
    std::fs::write(f.dir.path().join("claude-config/moved"), "").unwrap();
    let reported = |cx: &App, text: &str| {
        inbox::Messages::get(cx)
            .inbox(&conductor)
            .iter()
            .any(|m| m.report && m.text.contains(text))
    };
    wait_until(cx, |cx| {
        reported(cx, "Branch kept moved") && chat.read(cx).state == State::Idle
    });
    let store = run_record::Store::open(&f.core, Path::new(&checkout)).unwrap();
    let (id, _) = store.active_plans::<Value>().unwrap().remove(0).unwrap();
    let resume = format!(
        "act {}",
        json!({"action": "resume_loop", "args": {"plan": id}})
    );
    chat.update(cx, |s, cx| s.prompt(resume, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| reported(cx, "passed step 1 of 1"));
}

#[cfg(unix)]
#[gpui::test]
fn a_stalled_plan_requires_approval_and_hard_stops_at_five_attempts(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "echo 'error: still broken'; exit 7", cx);
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let plan = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "steps": [{
            "item": "fake: write result.txt bad; commit first; report-step First attempt\n\
                     fake-resume: report-step Retried",
            "check": "Check result.txt"
        }]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&plan), cx);
    let prompt = act_prompt(&plan);
    chat.update(cx, |s, cx| s.prompt(prompt, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    let store = run_record::Store::open(&f.core, Path::new(&checkout)).unwrap();
    let report_count = |cx: &App| {
        inbox::Messages::get(cx)
            .inbox(&conductor)
            .iter()
            .filter(|m| m.report)
            .count()
    };
    wait_until(cx, |cx| {
        report_count(cx) == 1 && chat.read(cx).state == State::Idle
    });
    let first = store.steps().unwrap()[0].step.clone().unwrap();
    let resume = format!(
        "act {}",
        json!({"action": "resume_loop", "args": {"plan": first.plan}})
    );

    for count in 2..=3 {
        assert!(turn(&chat, &resume, cx).contains(r#""resuming":true"#));
        wait_until(cx, |cx| report_count(cx) == count);
    }
    let step = store.steps().unwrap()[0].step.clone().unwrap();
    assert_eq!(step.worker, first.worker);
    assert!(
        step.failure
            .unwrap()
            .starts_with("The stage diff was unchanged twice.")
    );
    chat.update(cx, |s, cx| s.prompt(resume.clone(), cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| {
        report_count(cx) == 4 && chat.read(cx).state == State::Idle
    });
    assert!(turn(&chat, &resume, cx).contains(r#""resuming":true"#));
    wait_until(cx, |cx| {
        report_count(cx) == 5 && !plan_loop::busy(cx, &checkout)
    });
    let stopped = store.steps().unwrap()[0].step.clone().unwrap();
    assert_eq!(stopped.attempts, 5);
    assert!(
        stopped
            .failure
            .unwrap()
            .contains("hard limit of 5 attempts")
    );
    assert!(turn(&chat, &resume, cx).contains("no paused step"));
}

#[cfg(unix)]
#[gpui::test]
fn a_plan_waits_for_its_quota_reset_then_yields_to_chat(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "test -f result.txt", cx);
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let reset = detached_core::council::record::now() / 1000 + 600;
    let plan = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "steps": [{
            "item": format!("fake: limited-until {reset}\n\
                fake-resume: first unknown-reset fail rate limit exceeded; write result.txt done; \
                commit result; report-step Added result"),
            "check": "result.txt exists"
        }]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&plan), cx);
    let prompt = act_prompt(&plan);
    chat.update(cx, |s, cx| s.prompt(prompt, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    let reported = |cx: &App, text: &str| {
        inbox::Messages::get(cx)
            .inbox(&conductor)
            .iter()
            .any(|m| m.report && m.text.contains(text))
    };
    wait_until(cx, |cx| {
        reported(cx, "Waiting for the reset") && !all(cx).any(|s| s.read(cx).busy())
    });
    assert!(cx.read(crate::keep_awake::requested));
    for mode in [KeepAwake::Off, KeepAwake::Auto] {
        let edit = cx.read(|cx| {
            Scope::local(String::new()).edit_agents(cx, crate::agents::Edit::KeepAwake(mode))
        });
        cx.foreground_executor().block_test(edit).unwrap();
        wait_until(cx, |cx| {
            crate::keep_awake::requested(cx) == (mode == KeepAwake::Auto)
        });
    }
    let store = run_record::Store::open(&f.core, Path::new(&checkout)).unwrap();
    let first = store.steps().unwrap()[0].step.clone().unwrap();
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(300));
    cx.run_until_parked();
    assert_eq!(store.steps().unwrap()[0].step.as_ref().unwrap().attempts, 1);
    let other = open(&f, Kind::Chat, cx);
    other.update(cx, |s, cx| s.prompt("wait chat-first".into(), cx));
    wait_until(cx, |cx| other.read(cx).turn_at().is_some());
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(305));
    cx.run_until_parked();
    assert!(cx.update(|cx| !all(cx).any(|s| s.read(cx).is_worker() && s.read(cx).busy())));
    assert!(!f.dir.path().join("claude-config/unknown-reset").exists());

    std::fs::write(f.dir.path().join("claude-config/chat-first"), "").unwrap();
    wait_until(cx, |cx| reported(cx, "rate limit exceeded"));
    let paused = store.steps().unwrap()[0].step.clone().unwrap();
    assert_eq!(paused.attempts, 2);
    assert_eq!(paused.worker, first.worker);
    cx.executor().advance_clock(Duration::from_secs(3600));
    cx.run_until_parked();
    assert_eq!(store.steps().unwrap()[0].step.as_ref().unwrap().attempts, 2);
    let resume = format!(
        "act {}",
        json!({"action": "resume_loop", "args": {"plan": first.plan}})
    );
    assert!(turn(&chat, &resume, cx).contains(r#""resuming":true"#));
    wait_until(cx, |cx| reported(cx, "passed step 1 of 1"));
    let passed = store.steps().unwrap()[0].step.clone().unwrap();
    assert_eq!(passed.attempts, 3);
    assert_eq!(passed.worker, first.worker);
    wait_until(cx, |cx| !crate::keep_awake::requested(cx));
}

#[cfg(unix)]
#[gpui::test]
fn a_plan_does_not_wait_for_a_chat_that_waits_for_the_owner(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", cx);
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let other = open(&f, Kind::Chat, cx);
    other.update(cx, |s, cx| s.prompt("fake: bash touch asked".into(), cx));
    wait_until(cx, |cx| !other.read(cx).replies.is_empty());
    let plan = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "steps": [{
            "item": "fake: write result.txt done; commit result; report-step Done",
            "check": "Check the result"
        }]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&plan), cx);
    let prompt = act_prompt(&plan);
    chat.update(cx, |s, cx| s.prompt(prompt, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| {
        inbox::Messages::get(cx)
            .inbox(&conductor)
            .iter()
            .any(|m| m.report && m.text.contains("passed step 1 of 1"))
    });
    assert!(other.read_with(cx, |s, _| s.busy() && !s.replies.is_empty()));
}

#[cfg(unix)]
#[gpui::test]
fn usage_limits_do_not_count_toward_the_hard_limit_of_attempts(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "test -f result.txt", cx);
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let limited = (2..=5)
        .map(|n| format!("first q{n} fail rate limit exceeded; "))
        .collect::<String>();
    let plan = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "steps": [{
            "item": format!("fake: fail rate limit exceeded\n\
                fake-resume: {limited}write result.txt done; commit result; report-step Added result"),
            "check": "result.txt exists"
        }]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&plan), cx);
    let prompt = act_prompt(&plan);
    chat.update(cx, |s, cx| s.prompt(prompt, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    let reports = |cx: &App, text: &str| {
        inbox::Messages::get(cx)
            .inbox(&conductor)
            .iter()
            .filter(|m| m.report && m.text.contains(text))
            .count()
    };
    let store = run_record::Store::open(&f.core, Path::new(&checkout)).unwrap();
    wait_until(cx, |cx| reports(cx, "rate limit exceeded") == 1);
    let plan = store.steps().unwrap()[0].step.clone().unwrap().plan;
    let resume = format!(
        "act {}",
        json!({"action": "resume_loop", "args": {"plan": plan}})
    );
    for count in 1..=5 {
        wait_until(cx, |cx| {
            reports(cx, "rate limit exceeded") == count && chat.read(cx).state == State::Idle
        });
        assert!(turn(&chat, &resume, cx).contains(r#""resuming":true"#));
    }
    wait_until(cx, |cx| reports(cx, "passed step 1 of 1") == 1);
    assert_eq!(store.steps().unwrap()[0].step.as_ref().unwrap().attempts, 6);
}

#[cfg(unix)]
#[gpui::test]
fn a_plan_sleeps_to_a_reset_reported_by_an_earlier_chat(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    std::fs::write(
        f.dir.path().join("claude-config/fake.json"),
        r#"{"lacks":["get_usage"]}"#,
    )
    .unwrap();
    let (chat, checkout) = plan_chat(&f, "true", cx);
    let (conductor, account) =
        chat.read_with(cx, |s, _| (s.id.clone().unwrap(), s.account.clone()));
    let now = council_record::now() as u64;
    let reset = now + 600_000;
    quota::record(
        &f.core,
        f.provider.id,
        account.as_ref(),
        &[Limit {
            name: "5h".into(),
            used: 100.,
            resets: Some(reset),
            read_at: now,
            of: vec![],
            disabled: false,
        }],
    )
    .unwrap();
    let launch = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "steps": [{
            "item": "fake: fail rate limit exceeded",
            "check": "true"
        }]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&launch), cx);
    chat.update(cx, |s, cx| s.prompt(act_prompt(&launch), cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| {
        inbox::Messages::get(cx).inbox(&conductor).iter().any(|m| {
            m.report
                && m.text
                    .contains(&format!("Waiting for the reset at {reset}"))
        })
    });
}

/// A two-step plan whose first worker commits but ends without `report_step`, paused.
#[cfg(unix)]
fn paused_plan(f: &Fixture, cx: &mut TestAppContext) -> (Entity<Session>, String, String, String) {
    let (chat, checkout) = plan_chat(f, "true", cx);
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let plan = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "steps": [
            {"item": "fake: write result.txt done; commit result", "check": "result.txt exists"},
            {"item": "fake: write second.txt done; commit second; report-step Second", "check": "true"},
        ]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&plan), cx);
    chat.update(cx, |s, cx| s.prompt(act_prompt(&plan), cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| {
        chat.read(cx).state == State::Idle && reported(cx, &conductor, "without report_step")
    });
    let store = run_record::Store::open(&f.core, Path::new(&checkout)).unwrap();
    let id = store.active_plans::<Value>().unwrap().remove(0).unwrap().0;
    let git = |args: &[&str]| {
        use detached_core::git::runner::{Kind, out};
        out(&f.core.env(), Path::new(&checkout), args, Kind::Read).unwrap()
    };
    let sha = git(&["rev-parse", "HEAD"]).trim().to_owned();
    (chat, id, checkout, sha)
}

#[cfg(unix)]
#[gpui::test]
fn resume_with_a_commit_accepts_a_step_that_is_already_done(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, id, _, sha) = paused_plan(&f, cx);
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let bad = json!({"action": "resume_loop", "args": {"plan": id, "commit": "1".repeat(40)}});
    assert!(turn(&chat, &act_prompt(&bad), cx).contains(r#""resuming":true"#));
    let reports = |cx: &App| {
        inbox::Messages::get(cx)
            .inbox(&conductor)
            .iter()
            .filter(|m| m.report && m.text.contains("paused at step 1"))
            .count()
    };
    wait_until(cx, |cx| reports(cx) == 2);

    let good = json!({"action": "resume_loop", "args": {"plan": id, "commit": sha, "hint": "Done by hand"}});
    assert!(turn(&chat, &act_prompt(&good), cx).contains(r#""accepting""#));
    wait_until(cx, |cx| reported(cx, &conductor, "passed step 2 of 2"));
    assert!(cx.read(|cx| reported(cx, &conductor, "passed step 1 of 2 at")));
}

#[cfg(unix)]
#[gpui::test]
fn stop_loop_frees_the_checkout_of_a_paused_plan(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, id, checkout, _) = paused_plan(&f, cx);
    assert!(cx.read(|cx| plan_loop::busy(cx, &checkout)));
    let held = cx.read(|cx| plan_loop::holder(cx, &checkout)).unwrap();
    assert!(held.contains(&format!("Plan {id} is paused")) && held.contains("stop_loop"));
    let stop = json!({"action": "stop_loop", "args": {"plan": id}});
    chat.update(cx, |s, cx| s.prompt(act_prompt(&stop), cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    assert!(!cx.read(|cx| plan_loop::busy(cx, &checkout)));
}

#[cfg(unix)]
#[gpui::test]
fn a_plan_step_retries_a_transient_api_error_and_passes_on_the_first_attempt(
    cx: &mut TestAppContext,
) {
    use detached_core::run_record::GateResult;

    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "test -f result.txt", cx);
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let plan = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "steps": [
            {
                "item": "fake: first once api-error 529 API Error: Overloaded\n\
                         fake-resume: write result.txt done; commit first; report-step Recovered step",
                "check": "result.txt exists"
            },
        ]
    }});
    approve_chat_assignments(&chat, std::slice::from_ref(&plan), cx);
    chat.update(cx, |s, cx| s.prompt(act_prompt(&plan), cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    answer_plan(&chat, Answer::Once, cx);
    wait_until(cx, |cx| {
        all(cx).any(|s| {
            let s = s.read(cx);
            s.is_worker() && s.retry_at.is_some()
        })
    });
    assert!(!cx.read(|cx| reported(cx, &conductor, "paused")));
    cx.executor().advance_clock(Duration::from_secs(30));
    wait_until(cx, |cx| reported(cx, &conductor, "passed step 1 of 1"));
    let store = run_record::Store::open(&f.core, Path::new(&f.repo)).unwrap();
    let steps = store.steps().unwrap();
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].gate, Some(GateResult::Passed));
    assert_eq!(steps[0].step.as_ref().unwrap().attempts, 1);
}

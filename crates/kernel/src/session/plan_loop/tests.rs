use super::*;

#[cfg(unix)]
#[gpui::test]
fn auto_mode_resumes_a_budget_pause_and_a_trust_checkpoint_still_waits(
    cx: &mut gpui::TestAppContext,
) {
    use detached_core::backend::Setting;

    use super::super::Answer as SessionAnswer;
    use super::super::tests::{Fake, boot_fake, plan_chat, turn};
    use crate::wait_until;

    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", cx);
    chat.update(cx, |s, _| s.set(Setting::Mode(Mode::Auto.as_str().into())))
        .unwrap();
    wait_until(cx, |cx| chat.read(cx).option("mode") == Some("auto"));
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    let pause = |cx: &mut gpui::TestAppContext, plan: &str, trust: bool| {
        let (reply, resumed) = oneshot::channel();
        let (stop, _) = oneshot::channel();
        let step = PlanStep {
            plan: plan.into(),
            index: 1,
            item: String::new(),
            branch: String::new(),
            base_sha: String::new(),
            worker: None,
            attempts: 1,
            report: None,
            failure: None,
            log_id: None,
        };
        let control = Control {
            workspace: String::new(),
            view: StepView {
                repo: checkout.clone(),
                workset: String::new(),
                conductor: conductor.clone(),
                total: 1,
                step,
                state: StepState::Paused("Paused.".into()),
            },
            stop: Some(stop),
            resume: Some(Pause {
                reply,
                approval: Some("Paused.".into()),
                step: false,
                trust,
            }),
            ended: vec![],
            worker: None,
            gate: None,
            workers: HashSet::new(),
            _run: Task::ready(()),
        };
        cx.update(|cx| {
            cx.global_mut::<Sessions>()
                .loops
                .insert(plan.into(), control)
        });
        resumed
    };
    let resume = |plan: &str| {
        let act = json!({"action": "resume_loop", "args": {"plan": plan}});
        format!("act {act}")
    };

    let mut budget = pause(cx, "budget", false);
    assert!(turn(&chat, &resume("budget"), cx).contains(r#""resuming":true"#));
    assert_eq!(budget.try_recv().unwrap().unwrap().plan, "budget");
    chat.read_with(cx, |s, _| {
        assert!(s.items.iter().any(|i| matches!(i,
            Item::Ask { answer: SessionAnswer::Auto, tool, .. } if tool.id == KIND)));
    });

    let mut trust = pause(cx, "trust", true);
    chat.update(cx, |s, cx| s.prompt(resume("trust"), cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    assert_eq!(trust.try_recv(), Ok(None));
    chat.update(cx, |s, cx| {
        let ask = s.replies.keys().next().unwrap().clone();
        s.answer(&ask, SessionAnswer::Once, cx).unwrap();
    });
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    assert_eq!(trust.try_recv().unwrap().unwrap().plan, "trust");
}

#[cfg(unix)]
#[gpui::test]
fn stop_loop_ends_its_own_session_s_plan_outside_a_turn_and_refuses_another_s(
    cx: &mut gpui::TestAppContext,
) {
    use detached_core::backend::Setting;

    use super::super::tests::{Fake, boot_fake, plan_chat};
    use crate::wait_until;

    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", cx);
    chat.update(cx, |s, _| s.set(Setting::Mode(Mode::Auto.as_str().into())))
        .unwrap();
    wait_until(cx, |cx| chat.read(cx).option("mode") == Some("auto"));
    let (workspace, workset) = chat.read_with(cx, |s, _| s.who.workset.clone().unwrap());
    let plan = |cx: &mut gpui::TestAppContext, id: &str, workset: &str, repo: &str| {
        let step = PlanStep {
            plan: id.into(),
            index: 2,
            item: String::new(),
            branch: String::new(),
            base_sha: String::new(),
            worker: None,
            attempts: 1,
            report: None,
            failure: None,
            log_id: None,
        };
        let (stop, _) = oneshot::channel();
        let control = Control {
            workspace: workspace.clone(),
            view: StepView {
                repo: repo.into(),
                workset: workset.into(),
                conductor: "someone".into(),
                total: 3,
                step,
                state: StepState::Paused("Paused.".into()),
            },
            stop: Some(stop),
            resume: None,
            ended: vec![],
            worker: None,
            gate: None,
            workers: HashSet::new(),
            _run: Task::ready(()),
        };
        cx.update(|cx| cx.global_mut::<Sessions>().loops.insert(id.into(), control));
    };
    plan(cx, "mine", &workset, &checkout);
    plan(cx, "theirs", "other", "/elsewhere");
    let stop = |cx: &mut gpui::TestAppContext, id: &str| {
        let (chat, act) = (chat.clone(), StopLoop { plan: id.into() });
        cx.update(|cx| stop_plan(cx, chat, act))
    };
    let theirs = stop(cx, "theirs");
    let refused = cx.foreground_executor().block_test(theirs);
    assert_eq!(
        refused,
        Err("Plan theirs belongs to session other, not this one.".into())
    );
    assert!(chat.read_with(cx, |s, _| s.turn_at().is_none()));
    assert!(cx.read(|cx| {
        holder(cx, &checkout)
            .unwrap()
            .contains("Plan mine is paused at step 2 of 3")
    }));
    let stopped = stop(cx, "mine");
    wait_until(cx, |cx| {
        cx.global::<Sessions>().loops["mine"].view.state == StepState::Stopping
    });
    cx.update(|cx| cx.global_mut::<Sessions>().loops.remove("mine"));
    let done = cx.foreground_executor().block_test(stopped).unwrap();
    assert_eq!(done, json!({"plan": "mine", "stopped": true}));
    assert!(!cx.read(|cx| busy(cx, &checkout)));
}

#[cfg(unix)]
#[gpui::test]
fn archiving_waits_for_a_background_task_and_a_loop_in_any_phase(cx: &mut gpui::TestAppContext) {
    use super::super::tests::{Fake, boot_fake, plan_chat};
    use crate::workspace::Workspace;

    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", cx);
    let (workspace, id) = chat.read_with(cx, |s, _| s.who.workset.clone().unwrap());
    let (scope, set) = cx.read(|cx| {
        let w = Workspace::get(cx);
        let scope = w.local_id().clone();
        let set = w.sessions_in(&scope).iter().find(|s| s.id == id).cloned();
        (scope, set.unwrap())
    });
    let blocker = |cx: &mut gpui::TestAppContext| {
        cx.read(|cx| crate::workset::blocker(&scope, &set, None, cx))
    };
    assert_eq!(blocker(cx), None);

    let council = cx.update(|cx| {
        crate::council::live::start(
            detached_core::council::run::Start {
                repo: checkout.clone(),
                branch: "main".into(),
                remote: false,
                base: "main".into(),
                mode: "review".into(),
                untrusted: false,
                budget: None,
                codex: false,
                roles: vec![],
                over: Default::default(),
                head: None,
                ..Default::default()
            },
            cx,
        )
    });
    assert!(blocker(cx).unwrap().contains("Council"));
    assert!(
        cx.read(crate::workset::running_work)
            .iter()
            .any(|w| w.contains("Council"))
    );
    council.update(cx, |c, _| c.phase = crate::council::live::Phase::Ended);
    assert_eq!(blocker(cx), None);

    let task = backend::Task {
        id: "bg".into(),
        description: "npm run watch".into(),
    };
    chat.update(cx, |s, _| s.tasks.push(task));
    assert!(blocker(cx).unwrap().contains("background task"));
    chat.update(cx, |s, _| s.tasks.clear());

    let step = PlanStep {
        plan: "p".into(),
        index: 2,
        item: String::new(),
        branch: String::new(),
        base_sha: String::new(),
        worker: None,
        attempts: 1,
        report: None,
        failure: None,
        log_id: None,
    };
    let control = Control {
        workspace,
        view: StepView {
            repo: checkout,
            workset: id,
            conductor: String::new(),
            total: 3,
            step,
            state: StepState::Sleeping(0),
        },
        stop: None,
        resume: None,
        worker: None,
        ended: vec![],
        gate: None,
        workers: HashSet::new(),
        _run: Task::ready(()),
    };
    cx.update(|cx| {
        cx.global_mut::<Sessions>()
            .loops
            .insert("p".into(), control)
    });
    assert!(blocker(cx).unwrap().contains("step 2 of 3; stop it first"));
    assert!(
        cx.read(crate::workset::running_work)
            .iter()
            .any(|w| w.contains("step 2 of 3"))
    );
}

#[cfg(unix)]
#[gpui::test]
fn a_dropped_loop_reports_and_recovers_once_on_a_new_host(cx: &mut gpui::TestAppContext) {
    use std::fs;

    use detached_core::sessions;
    use detached_core::state::AppState;

    use super::super::Answer as SessionAnswer;
    use super::super::tests::{Fake, act_prompt, approve_fixture_mission, boot_fake, plan_room};
    use crate::calls::{AskAnswer, ChatAction, OpenChat, WriteOutcome};
    use crate::chat;
    use crate::inbox::{MessageAction, Messages};
    use crate::remote::{LinkState, Remote};
    use crate::wait_until;
    use crate::workspace::Workspace;
    let _client = crate::boot(cx);
    let mut host = cx.new_app();
    let f = boot_fake(&mut host, Fake::Claude);
    // Manual mode, so the loop's card waits for the remote answer.
    detached_core::chat_settings::Preset::save(&f.core, |p| {
        p.choices(detached_core::adapters::CLAUDE.id).mode = Some("ask".into())
    })
    .unwrap();
    let ((workspace, workset), checkout) = plan_room(&f, "echo checked >> ../gate-runs", &mut host);
    let folder = sessions::chat_root(&f.core, &workspace, &workset)
        .unwrap()
        .join("conductor")
        .display()
        .to_string();
    let connect = |host: &gpui::TestAppContext, cx: &mut gpui::TestAppContext| {
        let remote = host.read(|server| {
            cx.update(|cx| Remote::loopback("home".into(), workspace.clone(), server, cx))
        });
        wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let scope = cx.read(|cx| remote.read(cx).scope().clone());
        (remote, scope)
    };
    let (remote, scope) = connect(&host, cx);
    let executor = cx.foreground_executor().clone();
    let launch = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "loop-tree", "budget": 1, "steps": [
            {"item": "fake: wait release-step; write result.txt done; commit Result; report-step Checked result",
                "check": "Check the result"},
            {"item": "Second step", "check": "Check the second result"}
        ]
    }});
    approve_fixture_mission(
        &f.core,
        &(workspace.clone(), workset.clone()),
        std::slice::from_ref(&launch),
    );
    let prompt = act_prompt(&launch);
    let chat = executor
        .block_test(cx.read(|cx| {
            scope.open_chat(
                cx,
                OpenChat::New {
                    workset: workset.clone(),
                    repo: Some(folder.clone()),
                    prompt: Some(("launch".into(), prompt.into())),
                },
            )
        }))
        .unwrap();
    let ask = |cx: &App| {
        let chat = chat::by_id(scope.id(), &chat.id, cx)?;
        let session = chat.read(cx).current()?.read(cx);
        let id = session.items.iter().find_map(|item| match item {
            Item::Ask { id, tool, .. } if tool.id == KIND => Some(id.clone()),
            _ => None,
        })?;
        Some((session.entry_id().to_owned(), session.id.clone()?, id))
    };
    wait_until(cx, |cx| ask(cx).is_some());
    let (entry, conductor, id) = cx.read(ask).unwrap();
    cx.update(|cx| inbox::join(cx, &conductor, Some("Local".into())));
    let messages = |entry, action| {
        executor.block_test(cx.read(|cx| {
            scope.chat_action(cx, chat.id.clone(), ChatAction::Messages { entry, action })
        }))
    };
    assert!(matches!(
        messages("old".into(), MessageAction::NewGroup),
        WriteOutcome::Refused(_)
    ));
    assert!(matches!(
        messages(entry.clone(), MessageAction::NewGroup),
        WriteOutcome::Confirmed(())
    ));
    executor
        .block_test(
            cx.read(|cx| {
                scope.answer_ask(cx, entry, id, AskAnswer::Permission(SessionAnswer::Once))
            }),
        )
        .unwrap();

    wait_until(cx, |cx| {
        plans(scope.id(), cx).any(|p| p.state == StepState::Working && p.step.worker.is_some())
    });
    let (plan, worker) = cx.read(|cx| {
        let view = plans(scope.id(), cx).next().unwrap();
        (view.step.plan.clone(), view.step.worker.clone().unwrap())
    });
    drop(remote);
    wait_until(&mut host, |cx| crate::remote::subscribed(cx).is_empty());
    fs::write(f.dir.path().join("claude-config/release-step"), "").unwrap();
    wait_until(&mut host, |cx| {
        Messages::get(cx).inbox(&conductor).len() == 1
    });
    let store = Store::open(&f.core, Path::new(&checkout)).unwrap();
    let records = store.steps().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].gate, Some(GateResult::Passed));

    let (remote, _) = connect(&host, cx);
    let paused = |cx: &App| {
        plans(scope.id(), cx).any(|p| {
            p.step.plan == plan
                && p.step.index == 1
                && matches!(&p.state, StepState::Paused(reason) if reason.contains("budget"))
                && p.step
                    .report
                    .as_ref()
                    .is_some_and(|r| r.summary == "Checked result")
        })
    };
    wait_until(cx, paused);
    let expected = host.read(|cx| Messages::get(cx).inbox(&conductor).to_vec());
    cx.read(|cx| {
        let view = Messages::in_scope(scope.id(), cx).unwrap();
        assert_eq!(view.inbox(&conductor), expected);
        let group = view.group(&conductor).unwrap();
        assert_eq!(group.name, "Group 1");
        assert!(group.members.contains(&worker));
        assert_eq!(Messages::get(cx).group(&conductor).unwrap().name, "Local");
        assert!(plans(Workspace::get(cx).local_id(), cx).next().is_none());
    });

    drop(remote);
    wait_until(&mut host, |cx| crate::remote::subscribed(cx).is_empty());
    drop(host);
    let mut host = cx.new_app();
    let core = Arc::new(AppState::new(
        f.core.config_dir.clone(),
        f.core.get_settings(),
        f.core.env(),
        f.core.tokens.clone(),
    ));
    assert_eq!(f.core.data_dir, core.data_dir);
    host.update(|cx| crate::init(core, cx));
    let (_remote, scope) = connect(&host, cx);
    wait_until(&mut host, |cx| {
        cx.global::<Sessions>()
            .loops
            .get(&plan)
            .is_some_and(|c| c.resume.is_some())
    });
    wait_until(cx, paused);
    let reopened = executor
        .block_test(cx.read(|cx| {
            scope.open_chat(
                cx,
                OpenChat::Resume {
                    workset,
                    repo: folder,
                    provider: detached_core::adapters::CLAUDE.id.into(),
                    id: conductor.clone(),
                },
            )
        }))
        .unwrap();
    wait_until(cx, |cx| chat::by_id(scope.id(), &reopened.id, cx).is_some());
    let stop = cx.read(|cx| {
        let chat = chat::by_id(scope.id(), &reopened.id, cx).unwrap();
        assert!(chat.read(cx).can_stop(cx));
        assert_eq!(
            Messages::in_scope(scope.id(), cx)
                .unwrap()
                .inbox(&conductor),
            expected,
        );
        let entry = chat
            .read(cx)
            .current()
            .unwrap()
            .read(cx)
            .entry_id()
            .to_owned();
        scope.chat_action(cx, reopened.id, ChatAction::Stop { entry })
    });
    assert!(matches!(
        executor.block_test(stop),
        WriteOutcome::Confirmed(())
    ));
    wait_until(cx, |cx| plans(scope.id(), cx).next().is_none());
    assert_eq!(store.steps().unwrap(), records);
    assert_eq!(
        fs::read_to_string(f.dir.path().join("gate-runs")).unwrap(),
        "checked\n",
    );
    cx.read(|cx| {
        assert_eq!(
            Messages::in_scope(scope.id(), cx)
                .unwrap()
                .inbox(&conductor),
            expected,
        );
    });
}

#[cfg(unix)]
#[gpui::test]
fn recovery_reuses_a_landed_steps_completed_gate(cx: &mut gpui::TestAppContext) {
    replay(cx, false);
}

#[cfg(unix)]
#[gpui::test]
fn recovery_backs_up_dirty_edits_and_dispatches_the_step_again(cx: &mut gpui::TestAppContext) {
    replay(cx, true);
}

#[cfg(unix)]
fn replay(cx: &mut gpui::TestAppContext, dirty: bool) {
    use std::fs;

    use detached_core::adapters::CLAUDE;
    use detached_core::git::runner::{Kind, out};
    use detached_core::processes::gate;
    use detached_core::sessions::plan_loop::Step;
    use detached_core::state::Cancel;

    use super::super::tests::{Fake, boot_fake, plan_chat};
    use crate::workset::tasks;

    let f = boot_fake(cx, Fake::Claude);
    crate::wait_until(cx, |cx| !cx.global::<Sessions>().recovering_plans);
    let (chat, repo) = plan_chat(&f, "echo checked >> ../gate-runs", cx);
    let git = |args: &[&str], kind| out(&f.core.env(), Path::new(&repo), args, kind).unwrap();
    let start = git(&["rev-parse", "HEAD"], Kind::Read).trim().to_owned();
    let (owner, conductor) = chat.read_with(cx, |s, _| {
        (s.who.workset.clone().unwrap(), s.id.clone().unwrap())
    });
    let launch = Launch {
        plan: Plan {
            agent: Default::default(),
            repo: repo.clone(),
            branch: "loop-tree".into(),
            steps: vec![Step {
                item: "fake: write result.txt rerun; commit Rerun; report-step Reran".into(),
                check: "Check the result".into(),
                paths: vec![],
            }],
            request_id: None,
            budget: None,
            plugins: None,
        },
        owner,
        conductor: conductor.clone(),
        provider: CLAUDE.id.into(),
        model: None,
        effort: None,
        start: start.clone(),
        mission_revision: None,
        plugins: PluginFilter::default(),
    };
    let store = Store::open(&f.core, Path::new(&repo)).unwrap();
    let mut p = Progress::first("plan", &launch);
    p.baseline = Some(launch.plan.guard(&f.core, &launch.owner, &CLAUDE).unwrap());
    p.step.attempts = 1;
    p.phase = Phase::Dispatched {
        id: "dispatch".into(),
        head: start,
        attempt: Attempt::default(),
    };
    store.save_plan("plan", &(&launch, p)).unwrap();
    let started = cx.update(|cx| {
        tasks::plan_started(
            cx,
            launch.owner.clone(),
            "plan",
            vec![launch.plan.steps[0].item.clone()],
        )
    });
    let original_tasks = cx.foreground_executor().block_test(started);
    let checked = if dirty {
        fs::write(Path::new(&repo).join("abandoned.txt"), "unfinished").unwrap();
        None
    } else {
        git(&["commit", "--allow-empty", "-m", "Landed"], Kind::Write);
        let sha = git(&["rev-parse", "HEAD"], Kind::Read).trim().to_owned();
        let gate = gate::run_once_on(
            &f.core,
            Path::new(&repo),
            "loop-tree",
            &sha,
            "dispatch",
            &Cancel::default(),
        )
        .unwrap();
        Some((sha, gate.log_id))
    };

    cx.update(recover);
    crate::wait_until(cx, |cx| !busy(cx, &repo));
    let (ws, owner) = &launch.owner;
    let tasks = detached_core::sessions::tasks::list(&f.core, ws, owner)
        .unwrap()
        .tasks;
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].id, original_tasks[0]);
    let records = store.steps().unwrap();
    assert_eq!(records.len(), 1);
    let record = &records[0];
    assert_eq!(record.gate, Some(GateResult::Passed));
    let step = record.step.as_ref().unwrap();
    let report = step.report.as_ref().unwrap();
    if let Some((sha, log_id)) = checked {
        assert_eq!((&report.sha, report.summary.as_str()), (&sha, "Landed"));
        assert_eq!(step.log_id.as_deref(), Some(log_id.as_str()));
        assert!(step.worker.is_none());
    } else {
        assert_eq!(report.summary, "Reran");
        assert!(step.worker.is_some());
        assert!(!Path::new(&repo).join("abandoned.txt").exists());
        let refs = git(
            &[
                "for-each-ref",
                "--format=%(refname)",
                "refs/detached/loop/dispatch/",
            ],
            Kind::Read,
        );
        let tree = refs.lines().find(|name| name.ends_with("/tree")).unwrap();
        assert_eq!(
            git(&["show", &format!("{tree}:abandoned.txt")], Kind::Read),
            "unfinished"
        );
    }
    assert_eq!(
        fs::read_to_string(f.dir.path().join("gate-runs")).unwrap(),
        "checked\n"
    );
    assert!(
        store
            .active_plans::<(Launch, Progress)>()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        cx.update(|cx| inbox::Messages::get(cx).inbox(&conductor).len()),
        1
    );
}

#[test]
fn unchanged_failures_trigger_patience_even_when_the_diff_changes() {
    let mut patience = Patience::default();
    for (tree, failing_set, stalled) in [
        ("a", Some("x"), false),
        ("b", Some("x"), false),
        ("c", None, false),
        ("d", None, false),
        ("e", None, false),
        ("f", Some("x"), false),
        ("g", Some("x"), false),
        ("h", Some("x"), true),
    ] {
        let reason = patience.observe(Some(tree.into()), failing_set.map(String::from));
        assert_eq!(
            reason,
            stalled.then_some("The gate's failing set was unchanged twice.")
        );
    }
}

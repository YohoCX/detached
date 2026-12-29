//! What waits for the owner in every mode, and the routine that does not ask.

use detached_core::asks::{self, Danger, Record, Row, Rule};

use super::resilience::{conductor, work};
use super::*;
use crate::waiting::Waiting;

const WAITS: &str = "Waits for the owner's answer";

fn git(dir: &str, args: &[&str]) {
    let done = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(done.status.success(), "{args:?}: {done:?}");
}

/// A server for `repo` with its main branch, and `repo` on `feat` pushed there.
fn served(f: &Fixture) {
    let server = f.dir.path().join("server.git");
    let server = server.to_str().unwrap();
    git(&f.repo, &["init", "-q", "--bare", server]);
    git(&f.repo, &["branch", "-M", "main"]);
    git(&f.repo, &["remote", "add", "origin", server]);
    git(&f.repo, &["push", "-q", "origin", "main"]);
    git(&f.repo, &["remote", "set-head", "origin", "main"]);
    git(&f.repo, &["switch", "-qc", "feat"]);
    git(&f.repo, &["push", "-qu", "origin", "feat"]);
}

/// Someone else's commit on `branch` of the server, which `dir` does not have.
fn theirs(dir: &str, branch: &str) {
    let [name, email] = ["user.name=Other", "user.email=other@example.com"];
    let commit = ["commit", "-q", "--allow-empty", "-m", "theirs"];
    git(dir, &[&["-c", name, "-c", email], &commit[..]].concat());
    git(dir, &["push", "-q", "origin", branch]);
    git(dir, &["reset", "-q", "--hard", "HEAD~1"]);
}

fn chat(f: &Fixture, mode: Mode, cx: &mut TestAppContext) -> Entity<Session> {
    let mut spec = f.spec(Kind::Chat);
    spec.mode = mode.as_str().into();
    open_spec(spec, None, cx)
}

fn waits(s: &Entity<Session>, prompt: &str, cx: &mut TestAppContext) -> (String, Danger) {
    s.update(cx, |s, cx| s.prompt(prompt.into(), cx));
    wait_until(cx, |cx| {
        !s.read(cx).replies.is_empty() || s.read(cx).state == State::Idle
    });
    s.read_with(cx, |s, _| {
        let Some(Item::Ask {
            id,
            answer: Answer::Waiting,
            danger: Some(danger),
            ..
        }) = s.items.last()
        else {
            panic!("{prompt} did not ask: {:?}", s.items.last());
        };
        (id.clone(), danger.as_ref().clone())
    })
}

fn answer(s: &Entity<Session>, id: &str, answer: Answer, cx: &mut TestAppContext) -> String {
    let from = s.read_with(cx, |s, _| s.items.len());
    s.update(cx, |s, cx| s.answer(id, answer, cx)).unwrap();
    // A worker closes soon after its last turn.
    wait_until(cx, |cx| s.read(cx).state != State::Running);
    said(s, from, cx)
}

#[gpui::test]
fn routine_work_never_asks(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    served(&f);
    for mode in [Mode::Auto, Mode::Full] {
        let s = chat(&f, mode, cx);
        for command in [
            "git add -A && git commit -m 'Fix it'",
            "git push",
            "git push --force-with-lease",
            "gh pr create --fill",
            "cargo test",
            "npm install",
            "rm -rf target",
        ] {
            let said = turn(&s, &format!("bash {command}"), cx);
            assert_eq!(said.trim(), format!("ran {command}"));
        }
        assert!(s.read_with(cx, |s, _| {
            !s.items.iter().any(|i| matches!(i, Item::Ask { .. }))
        }));
    }
}

#[gpui::test]
fn a_command_on_the_list_waits_for_the_owner_in_every_mode(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    served(&f);
    theirs(&f.repo, "feat");
    for mode in [Mode::Auto, Mode::Full, Mode::Ask] {
        let s = chat(&f, mode, cx);
        for (command, row) in [
            ("git push origin feat:main", Row::Main),
            ("git push --force", Row::Lost),
            ("dropdb shop", Row::Lost),
            ("docker stop db", Row::Foreign),
            ("gh pr review 1 --approve", Row::Name),
        ] {
            let (id, danger) = waits(&s, &format!("bash {command}"), cx);
            assert_eq!((danger.row, &*danger.what), (row, command), "{mode:?}");
            assert!(!danger.why.is_empty());
            assert!(cx.read(|cx| Waiting::get(cx).ask(&id).is_some()));
            let said = answer(&s, &id, Answer::Rejected, cx);
            assert!(!said.contains("ran "), "{said}");
        }
    }
}

#[gpui::test]
fn always_names_the_act_and_a_row_can_be_done_without_asking(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    served(&f);
    let s = chat(&f, Mode::Auto, cx);
    let push = "bash git push origin feat:main";
    let (id, danger) = waits(&s, push, cx);
    let text = danger.always.unwrap().text();
    assert!(text.starts_with("push to main in "), "{text}");
    answer(&s, &id, Answer::Always, cx);
    wait_until(cx, |cx| {
        let rules = asks::Rules::read(crate::settings::Settings::get(cx));
        rules.always.len() == 1
    });
    assert!(turn(&s, push, cx).contains("ran git push"));

    let stop = "bash docker stop db";
    let (id, _) = waits(&s, stop, cx);
    answer(&s, &id, Answer::Once, cx);
    asks::set_row(&f.core, Row::Foreign, Rule::Do).unwrap();
    assert!(turn(&s, stop, cx).contains("ran docker stop db"));
    assert!(asks::set_row(&f.core, Row::Access, Rule::Do).is_err());
}

#[gpui::test]
fn an_act_that_always_asks_refuses_always(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    detached_core::secrets::save(&f.core, "qa", &[("KEY".into(), "fixture".into())]).unwrap();
    let s = chat(&f, Mode::Full, cx);
    let act = json!({"action": "define", "args":
        {"repo": f.repo, "name": "dev", "command": "true", "profile": "qa"}});
    assert!(turn(&s, &act_prompt(&act), cx).contains("Saved"));
    detached_core::secrets::set_open_to_agents(&f.core, false).unwrap();
    let (id, danger) = waits(&s, &act_prompt(&act), cx);
    assert_eq!((danger.row, danger.always), (Row::Access, None));
    let refused = s.update(cx, |s, cx| s.answer(&id, Answer::Always, cx));
    assert!(refused.is_err());
    assert!(answer(&s, &id, Answer::Once, cx).contains("Saved"));

    let act = json!({"action": "define", "args":
        {"repo": f.repo, "name": "ship", "command": "make deploy"}});
    let (id, danger) = waits(&s, &act_prompt(&act), cx);
    assert_eq!((danger.row, &*danger.what), (Row::Main, "make deploy"));
    assert!(answer(&s, &id, Answer::Rejected, cx).contains("Declined"));
}

#[gpui::test]
fn an_agent_s_change_of_a_process_keeps_what_it_leaves_out(cx: &mut TestAppContext) {
    use detached_core::processes::{self, Definition};
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    detached_core::secrets::save(&f.core, "qa", &[("KEY".into(), "fixture".into())]).unwrap();
    detached_core::secrets::set_open_to_agents(&f.core, false).unwrap();
    let mut def = Definition {
        name: "dev".into(),
        command: "old".into(),
        folder: "web".into(),
        profile: Some("qa".into()),
        ready: Some("up".into()),
        ..Default::default()
    };
    processes::save(&f.core, Path::new(&f.repo), &def).unwrap();
    let s = chat(&f, Mode::Full, cx);
    let act = json!({"action": "define", "args":
        {"repo": f.repo, "name": "dev", "command": "new", "folder": "web"}});
    let (id, danger) = waits(&s, &act_prompt(&act), cx);
    assert_eq!(danger.row, Row::Access);
    s.read_with(cx, |s, _| {
        let tool = s.items.iter().find_map(|item| match item {
            Item::Ask { id: card, tool, .. } if *card == id => Some(tool),
            _ => None,
        });
        let tool = tool.unwrap();
        assert!(tool.title.as_ref().unwrap().starts_with("Change the"));
        let shown = json!({"repo": f.repo, "name": "dev", "command": "new"});
        assert_eq!(tool.input, Some(shown));
    });
    assert!(answer(&s, &id, Answer::Once, cx).contains("Saved"));
    def.command = "new".into();
    let saved = || processes::get(&f.core, Path::new(&f.repo), "dev").unwrap();
    assert_eq!(saved(), def);
    let act = json!({"action": "define", "args": {"repo": f.repo, "name": "dev",
        "command": "new", "folder": "", "profile": "", "ready": ""}});
    assert!(turn(&s, &act_prompt(&act), cx).contains("Saved"));
    (def.folder, def.profile, def.ready) = Default::default();
    assert_eq!(saved(), def);
}

#[gpui::test]
fn a_worker_s_force_push_waits_for_the_owner_and_not_for_its_lead(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (lead, checkout) = conductor(&f, cx);
    served(&f);
    git(&checkout, &["push", "-qu", "origin", "worker-tree"]);
    theirs(&checkout, "worker-tree");
    let act = work(&checkout, "fake: bash git push --force");
    let result = turn_json(&lead, &act_prompt(&act), cx);
    let id = result["worker"].as_str().unwrap().to_owned();
    let find = |cx: &App| {
        all(cx).find(|s| {
            let s = s.read(cx);
            s.id.as_deref() == Some(&*id) && !s.replies.is_empty()
        })
    };
    wait_until(cx, |cx| find(cx).is_some());
    let worker = cx.read(find).unwrap();
    let ask = worker.read_with(cx, |s, _| s.replies.keys().next().unwrap().clone());
    assert!(cx.read(|cx| Waiting::get(cx).ask(&ask).is_some()));
    let told = |cx: &App| {
        let id = lead.read(cx).id.clone().unwrap();
        inbox::Messages::get(cx)
            .inbox(&id)
            .iter()
            .any(|m| m.text.contains("waits for permission"))
    };
    assert!(!cx.read(told));
    // It cannot answer and is not woken, but must not report the worker as at work.
    assert!(lead.read_with(cx, |s, _| {
        s.state == State::Idle && !s.items.contains(&Item::Woken)
    }));
    let heard = turn(&lead, "status", cx);
    assert!(heard.contains(WAITS), "{heard}");
    assert!(!turn(&lead, "again", cx).contains(WAITS));
    let answered = json!({"action": "answer", "args": {"ask": ask, "allow": true}});
    let refused = turn(&lead, &act_prompt(&answered), cx);
    assert!(refused.contains("waits for that answer"), "{refused}");
    assert!(worker.read_with(cx, |s, _| s.replies.contains_key(&ask)));
    assert!(answer(&worker, &ask, Answer::Rejected, cx).contains("refused"));
}

#[cfg(unix)]
#[gpui::test]
fn a_plan_task_worker_stopping_at_an_owner_ask_tells_the_lead_once_on_its_next_turn(
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, Fake::Claude);
    let (owner, _) = plan_room(&f, "true", cx);
    let root = sessions::chat_root(&f.core, &owner.0, &owner.1).unwrap();
    let mut spec = Spec::new(f.provider, root.join("chat").to_str().unwrap(), Kind::Chat);
    spec.mode = Mode::Auto.as_str().into();
    let lead = cx.update(|cx| Session::open_in_workset(spec, None, vec![], owner.clone(), cx));
    wait_until(cx, |cx| lead.read(cx).state == State::Idle);

    let track = json!({
        "action": "track",
        "args": {
            "items": [{
                "title": "Clean database",
                "paths": ["a.txt"],
                "brief": "fake: bash dropdb shop; bash dropdb shop2; write a.txt 1; commit done; report-step Cleaned"
            }]
        }
    });
    turn(&lead, &act_prompt(&track), cx);

    let find_worker = |cx: &App| {
        all(cx).find(|s| {
            let s = s.read(cx);
            s.is_worker() && !s.replies.is_empty()
        })
    };
    wait_until(cx, |cx| find_worker(cx).is_some());
    let worker = cx.read(find_worker).unwrap();
    let ask = worker.read_with(cx, |s, _| s.replies.keys().next().unwrap().clone());
    assert!(cx.read(|cx| Waiting::get(cx).ask(&ask).is_some()));
    assert!(lead.read_with(cx, |s, _| {
        s.state == State::Idle && !s.items.contains(&Item::Woken)
    }));

    let heard = turn(&lead, "status", cx);
    assert!(
        heard.contains(&format!("{WAITS}: Clean database")),
        "{heard}"
    );
    assert!(!turn(&lead, "again", cx).contains(WAITS));

    worker.update(cx, |s, cx| s.answer(&ask, Answer::Once, cx).unwrap());
    let second = |s: &Session| s.replies.keys().next().cloned();
    wait_until(cx, |cx| second(worker.read(cx)).is_some());
    let ask = worker.read_with(cx, |s, _| second(s).unwrap());
    assert!(turn(&lead, "now", cx).contains(WAITS), "it waits again");

    worker.update(cx, |s, cx| s.answer(&ask, Answer::Once, cx).unwrap());
    wait_until(cx, |_| {
        sessions::tasks::list(&f.core, &owner.0, &owner.1)
            .unwrap()
            .task(1)
            .is_some_and(|t| t.state == sessions::tasks::State::Done)
    });
}

#[cfg(unix)]
#[gpui::test]
fn stopping_a_process_asks_unless_the_chat_started_it(cx: &mut TestAppContext) {
    use detached_core::processes::{self, Agents, Definition};
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    for name in ["ours", "mine"] {
        let def = Definition {
            name: name.into(),
            command: "sleep 60".into(),
            agents: Agents::Start,
            ..Default::default()
        };
        processes::save(&f.core, Path::new(&f.repo), &def).unwrap();
    }
    let s = chat(&f, Mode::Full, cx);
    let act = |op: &str, name: &str| {
        act_prompt(&json!({"action": "proc", "args": {"op": op, "repo": f.repo, "name": name}}))
    };
    let started = cx.update(|cx| crate::proc::start(cx, &f.repo, "ours", false));
    cx.foreground_executor().block_test(started).unwrap();
    let runs = |name: &str, cx: &App| {
        crate::proc::running_local(cx)
            .iter()
            .any(|r| r.name == name)
    };
    wait_until(cx, |cx| runs("ours", cx));
    let (id, danger) = waits(&s, &act("stop", "ours"), cx);
    assert_eq!(danger.row, Row::Foreign);
    assert!(answer(&s, &id, Answer::Rejected, cx).contains("Declined"));
    assert!(cx.read(|cx| runs("ours", cx)));

    turn(&s, &act("start", "mine"), cx);
    wait_until(cx, |cx| runs("mine", cx));
    wait_until(cx, |cx| {
        let guard = s.read(cx).spec.guard.clone().unwrap();
        let pid = crate::proc::running_local(cx)
            .into_iter()
            .find(|r| r.name == "mine")
            .unwrap()
            .pid;
        guard.owns(pid)
    });
    turn(&s, &act("stop", "mine"), cx);
    wait_until(cx, |cx| !runs("mine", cx));
    let stopped = cx.update(|cx| {
        let who = s.read(cx).who.clone();
        let stop = json!({"op": "stop", "repo": f.repo, "name": "ours"});
        crate::proc::act(cx, &who, &serde_json::from_value(stop).unwrap())
    });
    cx.foreground_executor().block_test(stopped).unwrap();
}

#[gpui::test]
fn a_mission_drops_what_it_made_without_asking(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (lead, _) = conductor(&f, cx);
    let (ws, id) = lead.read_with(cx, |s, _| s.who.workset.clone().unwrap());
    let drop = "bash dropdb shop";
    let (ask, _) = waits(&lead, drop, cx);
    answer(&lead, &ask, Answer::Rejected, cx);
    turn(&lead, "bash createdb shop", cx);
    let made = Record::of(&f.core, &ws, &id).unwrap();
    wait_until(cx, |_| made.has(asks::Kind::Database, "shop"));
    assert!(turn(&lead, drop, cx).contains("ran dropdb shop"));
}

/// A repository `docs` that agents only read, with a page in it.
fn only_read(f: &Fixture) -> String {
    let docs = f.dir.path().join("docs");
    std::fs::create_dir_all(docs.join(".git")).unwrap();
    std::fs::write(docs.join("a.md"), "a").unwrap();
    let docs = docs.display().to_string();
    detached_core::knowledge::add_folder(&f.core, None, docs.clone(), true).unwrap();
    docs
}

#[gpui::test]
fn what_is_only_read_is_written_in_no_mode(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let docs = only_read(&f);
    for mode in [Mode::Auto, Mode::Full] {
        let s = chat(&f, mode, cx);
        let said = turn(&s, &format!("bash rm {docs}/a.md"), cx);
        let why = "docs is a read-only knowledge base repository.";
        assert!(said.contains(why), "{said}");
        let read = format!("cat {docs}/a.md");
        assert!(turn(&s, &format!("bash {read}"), cx).contains(&format!("ran {read}")));
    }
}

#[gpui::test]
fn asks_reach_the_chat_in_the_order_they_came(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    served(&f);
    let mut spec = f.spec(Kind::Chat);
    let kb = only_read(&f);
    spec.guard = cx.update(|cx| guard::guard(&spec, &crate::host::Identity::owner(), cx));
    let (tx, asked) = std::sync::mpsc::channel();
    let mut events = guard::guarded(
        &spec,
        Box::new(move |e| {
            if let Event::Ask(ask, _) = e {
                _ = tx.send((ask.tool.id, ask.danger.is_some()));
            }
        }),
    );
    let (said, answers) = std::sync::mpsc::channel();
    // Only the first has a repository to read before it goes on.
    let barred = format!("rm {kb}/a.md");
    for (id, command) in [
        ("a", "git push origin main"),
        ("b", "ls"),
        ("barred", &barred),
        ("c", "make"),
    ] {
        let said = said.clone();
        let tool = backend::Tool {
            id: id.into(),
            input: Some(json!({"command": command})),
            ..Default::default()
        };
        let ask = Box::new(backend::Ask::action(tool, None));
        let reply = backend::Reply::new(move |answer| _ = said.send((id, answer)));
        events(Event::Ask(ask, reply));
    }
    let asked: Vec<_> = (0..3).map(|_| asked.recv().unwrap()).collect();
    let came = [("a", true), ("b", false), ("c", false)];
    assert_eq!(asked, came.map(|(id, danger)| (id.to_string(), danger)));
    let refused = answers.iter().find_map(|(id, answer)| match answer {
        backend::Answer::Refuse(why) => Some((id, why)),
        _ => None,
    });
    let why = "docs is a read-only knowledge base repository.".into();
    assert_eq!(refused, Some(("barred", why)));
}

#[gpui::test]
fn terminal_and_cancel_events_wait_for_in_flight_guard_checks(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    served(&f);
    let mut spec = f.spec(Kind::Chat);
    spec.guard = cx.update(|cx| guard::guard(&spec, &crate::host::Identity::owner(), cx));

    let (tx, rx) = std::sync::mpsc::channel();
    let mut events = guard::guarded(
        &spec,
        Box::new(move |e| {
            let tag = match e {
                Event::Ask(ask, _) => format!("ask:{}", ask.tool.id),
                Event::AskGone(id) => format!("gone:{id}"),
                Event::Ended(..) => "ended".into(),
                Event::Closed => "closed".into(),
                Event::Exited(_) => "exited".into(),
                _ => return,
            };
            _ = tx.send(tag);
        }),
    );
    let ask = |id: &str| {
        let tool = backend::Tool {
            id: id.into(),
            input: Some(json!({"command": "git push origin main"})),
            ..Default::default()
        };
        Event::Ask(
            Box::new(backend::Ask::action(tool, None)),
            backend::Reply::new(|_| {}),
        )
    };
    let end = || {
        Event::Ended(
            Ok(backend::Turn {
                stop: backend::StopReason::EndTurn,
                tokens: None,
                cache_read: None,
                cache_write: None,
            }),
            backend::TurnConfig::default(),
        )
    };
    events(ask("a1"));
    events(end());
    events(ask("a2"));
    events(Event::AskGone("a2".into()));
    events(ask("a3"));
    events(Event::Closed);
    events(ask("a4"));
    events(Event::Exited(backend::Exit {
        code: Some(1),
        stderr: String::new(),
    }));
    let got: Vec<_> = (0..8).map(|_| rx.recv().unwrap()).collect();
    assert_eq!(
        got,
        [
            "ask:a1", "ended", "ask:a2", "gone:a2", "ask:a3", "closed", "ask:a4", "exited"
        ]
    );

    // Through a real Session: an Ended after a slow guard check leaves no zombie ask,
    // while an idle session still accepts a background ask until AskGone clears it.
    let s = chat(&f, Mode::Ask, cx);
    s.update(cx, |s, _| s.state = State::Running);
    let tx = cx.read(|cx| cx.global::<Sessions>().tx.clone());
    let mut stream = guard::guarded(&spec, super::super::events::events(s.downgrade(), None, tx));
    stream(ask("late"));
    stream(end());
    wait_until(cx, |cx| s.read(cx).state == State::Idle);
    assert!(s.read_with(cx, |s, _| s.replies.is_empty()));
    assert!(!cx.read(|cx| Waiting::get(cx).has_ask(s.entity_id())));
    assert!(s.read_with(cx, |s, _| {
        s.items.iter().any(|i| {
            matches!(
                i,
                Item::Ask { tool, answer: Answer::Gone, .. } if tool.id == "late"
            )
        })
    }));

    stream(ask("bg"));
    wait_until(cx, |cx| !s.read(cx).replies.is_empty());
    assert!(cx.read(|cx| Waiting::get(cx).has_ask(s.entity_id())));
    stream(Event::AskGone("bg".into()));
    wait_until(cx, |cx| s.read(cx).replies.is_empty());
    assert!(!cx.read(|cx| Waiting::get(cx).has_ask(s.entity_id())));
}

#[gpui::test]
fn codex_server_request_resolved_clears_waiting_ask_before_turn_ends(cx: &mut TestAppContext) {
    let f = boot_codex(cx);
    let mut spec = f.spec(Kind::Chat);
    spec.mode = Mode::Ask.as_str().into();
    let s = open_spec(spec, None, cx);
    let home = f.core.data_dir.join("codex-home");
    let resolve = std::fs::File::create(home.join("resolve")).unwrap();
    resolve.lock().unwrap();
    let done = std::fs::File::create(home.join("done")).unwrap();
    done.lock().unwrap();
    s.update(cx, |s, cx| s.prompt("resolve-ask".into(), cx));
    wait_until(cx, |cx| !s.read(cx).replies.is_empty());
    assert!(cx.read(|cx| Waiting::get(cx).has_ask(s.entity_id())));

    drop(resolve);
    wait_until(cx, |cx| s.read(cx).replies.is_empty());
    assert_eq!(state(&s, cx), State::Running);
    assert!(!cx.read(|cx| Waiting::get(cx).has_ask(s.entity_id())));
    assert!(s.read_with(cx, |s, _| {
        s.items.iter().any(|i| {
            matches!(
                i,
                Item::Ask {
                    answer: Answer::Gone,
                    ..
                }
            )
        })
    }));

    drop(done);
    wait_until(cx, |cx| s.read(cx).state == State::Idle);
    assert_eq!(said(&s, 0, cx), "resolved");
}

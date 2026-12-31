//! Session rooms, mirroring, assembly, workers, missions, and finishing.

use detached_core::settings::WorkLimit;

use super::*;
use crate::resource::Interest;

#[gpui::test]
fn a_session_chat_rechecks_added_checkout_trust_and_reads_only_its_session(
    cx: &mut TestAppContext,
) {
    use detached_core::git::runner::{Kind as Git, out};

    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let ws = cx.update(|cx| Workspace::get(cx).id().unwrap().to_string());
    let checkout = f.dir.path().join("topic");
    out(
        &f.core.env(),
        Path::new(&f.repo),
        &["worktree", "add", "-b", "topic", checkout.to_str().unwrap()],
        Git::Write,
    )
    .unwrap();
    let set = sessions::adopt(&f.core, &ws, "Topic", &[checkout.to_str().unwrap().into()]).unwrap();
    let member = &set.members[0].path;
    let cwd = sessions::chat_root(&f.core, &ws, &set.id)
        .unwrap()
        .join("conversation");
    let spec = Spec::new(f.provider, cwd.to_str().unwrap(), Kind::Chat);
    let open = |past, cx: &mut TestAppContext| {
        let s = cx.update(|cx| {
            Session::open_in_workset(spec.clone(), past, vec![], (ws.clone(), set.id.clone()), cx)
        });
        wait_until(cx, |cx| s.read(cx).state == State::Idle);
        s
    };
    let other = open_spec(f.spec(Kind::Chat), None, cx);
    let s = open(None, cx);
    let id = s.read_with(cx, |s, _| s.id.clone().unwrap());
    let added = |s: &Entity<Session>, cx: &mut TestAppContext| {
        let args: Vec<String> = serde_json::from_str(&turn(s, "argv", cx)).unwrap();
        args.windows(2)
            .filter(|a| a[0] == "--add-dir")
            .map(|a| a[1].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(added(&s, cx), std::slice::from_ref(member));
    let query = r#"query { workspace { repos { path } current { path } } sessions { id } }"#;
    let got: Value = serde_json::from_str(&turn(&s, query, cx)).unwrap();
    assert_eq!(
        got["data"],
        json!({"workspace": {"repos": [{"path": member}], "current": {"path": member}},
               "sessions": [{"id": id}]})
    );
    drop(other);

    turn(&s, "write brief.md Remember this", cx);
    assert_eq!(
        std::fs::read_to_string(cwd.join("brief.md")).unwrap(),
        "Remember this"
    );
    s.read_with(cx, |s, _| {
        assert!(
            !s.items
                .iter()
                .any(|i| matches!(i, Item::Changes { .. } | Item::Error(_)))
        );
    });
    let settings = checkout.join(".claude/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(settings, r#"{"permissions":{"allow":["Bash(*)"]}}"#).unwrap();
    assert_eq!(turn(&s, "say should wait", cx), "");
    assert_eq!(state(&s, cx), State::Ended(End::Trust));
    let resumed = open(Some(id), cx);
    assert!(added(&resumed, cx).is_empty());
    let got: Value = serde_json::from_str(&turn(&resumed, query, cx)).unwrap();
    assert_eq!(got["data"]["workspace"]["repos"], json!([{"path": member}]));
}

#[gpui::test]
fn headless_chats_mirror_two_worksets_and_keep_their_session_chain(cx: &mut TestAppContext) {
    use crate::chat::{self, State as ChatState};
    use crate::remote::{LinkState, Remote};

    let _client = crate::boot(cx);
    let mut host = cx.new_app();
    let f = boot_fake(&mut host, Fake::Claude);
    f.list(&mut host);
    let ws = host.read(|cx| Workspace::get(cx).id().unwrap().to_owned());
    let [(first_set, first_repo), (second_set, second_repo)] = ["first", "second"].map(|name| {
        let (_, set) = sessions::new_mission(&f.core, Some(&ws)).unwrap();
        let repo = sessions::chat_root(&f.core, &ws, &set.id)
            .unwrap()
            .join(name)
            .display()
            .to_string();
        let id = set.id.clone();
        host.update(|cx| {
            Workspace::global(cx).update(cx, |w, cx| w.session_saved(&ws, set, false, cx))
        });
        (id, repo)
    });
    let first = host.update(|cx| {
        chat::local(
            ws.clone(),
            first_set.clone(),
            first_repo.clone(),
            0,
            vec![],
            cx,
        )
    });
    let (client_id, local) = cx.update(|cx| {
        let workspace = Workspace::get(cx).local_id().workspace.clone();
        let local = chat::local(
            workspace,
            sessions::MAIN.into(),
            first_repo.clone(),
            0,
            vec![],
            cx,
        );
        (local.read(cx).id().to_owned(), local)
    });

    assert!(first.update(&mut host, |c, cx| c.send("say first turn", cx)));
    wait_until(&mut host, |cx| first.read(cx).state(cx) == ChatState::Done);

    let first_id = host.read(|cx| first.read(cx).id().to_owned());
    let remote =
        host.read(|server| cx.update(|cx| Remote::loopback("home".into(), ws.clone(), server, cx)));
    wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    let scope = cx.read(|cx| remote.read(cx).scope().id().clone());
    let (mirror, earlier) = cx.read(|cx| {
        let mirror = chat::find(&scope, &first_set, &first_repo, 0, cx).unwrap();
        let earlier = mirror.read(cx).current().unwrap().clone();
        assert_ne!(mirror.read(cx).id(), client_id);
        assert_eq!(local.read(cx).repo, mirror.read(cx).repo);
        assert!(local.read(cx).current().is_none());
        (mirror, earlier)
    });

    let run = host.read(|cx| first.read(cx).current().unwrap().clone());
    run.update(&mut host, Session::end);
    assert!(first.update(&mut host, |c, cx| c.send("say resumed turn", cx)));
    let second = host.update(|cx| {
        chat::local(
            ws.clone(),
            second_set.clone(),
            second_repo.clone(),
            0,
            vec![],
            cx,
        )
    });
    second
        .update(&mut host, |c, cx| {
            c.set(Setting::Mode(Mode::Ask.as_str().into()), cx)
        })
        .unwrap();
    let command = format!("echo first line\necho {}", "full input ".repeat(30));
    let input = json!({"command": command, "description": "All of the input"});
    assert!(second.update(&mut host, |c, cx| c.send(format!("ask Bash {input}"), cx)));
    wait_until(&mut host, |cx| {
        first.read(cx).state(cx) == ChatState::Done
            && second.read(cx).state(cx) == ChatState::Waiting
    });

    let feed = |c: &chat::Chat, cx: &App| {
        c.feed(cx)
            .map(|(at, item)| (at, item.clone()))
            .collect::<Vec<_>>()
    };
    let (expected_first, expected_second, entries) = host.read(|cx| {
        let first = first.read(cx);
        let ids = first
            .sessions
            .iter()
            .map(|s| s.read(cx).entry_id().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);
        (feed(first, cx), feed(second.read(cx), cx), ids)
    });
    let second_id = host.read(|cx| second.read(cx).id().to_owned());
    wait_until(cx, |cx| {
        feed(mirror.read(cx), cx) == expected_first
            && chat::by_id(&scope, &second_id, cx)
                .is_some_and(|chat| feed(chat.read(cx), cx) == expected_second)
    });
    let mirrored_second = cx.read(|cx| {
        let c = mirror.read(cx);
        assert_eq!(chat::by_id(&scope, &first_id, cx).as_ref(), Some(&mirror));
        assert_eq!(c.sessions[0], earlier);
        assert_eq!(
            c.sessions
                .iter()
                .map(|s| s.read(cx).entry_id())
                .collect::<Vec<_>>(),
            entries
        );
        assert!(
            c.sessions
                .iter()
                .all(|s| s.read(cx).is_passive() && s.read(cx).is_mirror())
        );
        assert!(all(cx).next().is_none());

        let second = chat::find(&scope, &second_set, &second_repo, 0, cx).unwrap();
        let c = second.read(cx);
        assert_eq!(c.owner(), Some((ws.as_str(), second_set.as_str())));
        assert_eq!(c.state(cx), ChatState::Waiting);
        let run = c.current().unwrap().read(cx);
        assert_eq!(run.spec.repo, second_repo);
        assert!(run.items.iter().any(|item| matches!(
            item,
            Item::Ask { id, tool, always: Some(always), answer: Answer::Waiting, .. }
                if tool.input.as_ref() == Some(&input)
                    && **always == *"this exact command in this session"
                    && run.ask_rule(id).is_none()
        )));
        second
    });
    assert!(!mirrored_second.update(cx, |c, cx| c.send("say on client", cx)));
    drop(remote);
    wait_until(&mut host, |cx| crate::remote::subscribed(cx).is_empty());
    let remote =
        host.read(|server| cx.update(|cx| Remote::loopback("home".into(), ws, server, cx)));
    wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    cx.read(|cx| {
        assert_eq!(chat::by_id(&scope, &first_id, cx).as_ref(), Some(&mirror));
        assert_eq!(mirror.read(cx).sessions[0], earlier);
        assert_eq!(feed(mirror.read(cx), cx), expected_first);
        assert_eq!(feed(mirrored_second.read(cx), cx), expected_second);
    });

    host.update(|cx| chat::close(&first, cx));
    wait_until(cx, |cx| chat::by_id(&scope, &first_id, cx).is_none());
    cx.read(|cx| assert_eq!(chat::by_id(&scope, &second_id, cx), Some(mirrored_second)));
    let interrupted = host.update(|cx| {
        let run = second.read(cx).current().unwrap().clone();
        chat::close(&second, cx);
        run.read(cx).last_run().unwrap().clone()
    });
    assert_eq!(interrupted.outcome, TurnOutcome::Interrupted);
    let store = run_record::Store::open(&f.core, Path::new(&second_repo)).unwrap();
    wait_until(&mut host, |_| {
        store
            .turns()
            .is_ok_and(|turns| turns.len() == 3 && turns.contains(&interrupted))
    });
    drop(remote);
    wait_until(&mut host, |cx| crate::remote::subscribed(cx).is_empty());
}

#[gpui::test]
fn remote_chat_commands_race_by_ask_id_and_reject_an_old_restore(cx: &mut TestAppContext) {
    use crate::calls::{AskAnswer, ChatAction, ChatQuery, OpenChat, WriteOutcome};
    use crate::chat::{self, State as ChatState};
    use crate::remote::{LinkState, Remote};
    use crate::waiting::Waiting;

    let _client = crate::boot(cx);
    let mut other = cx.new_app();
    let _other = crate::boot(&mut other);
    let mut host = cx.new_app();
    let f = boot_fake(&mut host, Fake::Claude);
    f.list(&mut host);
    let ws = host.read(|cx| Workspace::get(cx).id().unwrap().to_owned());
    let connect = |client: &mut TestAppContext| {
        let remote = host.read(|server| {
            client.update(|cx| Remote::loopback("home".into(), ws.clone(), server, cx))
        });
        wait_until(client, |cx| remote.read(cx).state() == &LinkState::Online);
        let scope = client.read(|cx| remote.read(cx).scope().clone());
        (remote, scope)
    };
    let (remote, first) = connect(cx);
    let (_remote_other, second) = connect(&mut other);
    let executor = cx.foreground_executor().clone();

    let mission = executor
        .block_test(cx.read(|cx| first.open_chat(cx, OpenChat::Mission)))
        .unwrap();
    assert_ne!(mission.workset, sessions::MAIN);
    wait_until(&mut other, |cx| {
        Workspace::get(cx)
            .sessions_in(second.id())
            .iter()
            .any(|s| s.id == mission.workset)
            && chat::by_id(second.id(), &mission.id, cx).is_some()
    });
    let opened = executor
        .block_test(cx.read(|cx| {
            first.open_chat(
                cx,
                OpenChat::New {
                    workset: sessions::MAIN.into(),
                    repo: Some(f.repo.clone()),
                    prompt: None,
                },
            )
        }))
        .unwrap();
    host.update(|cx| {
        let scope = crate::calls::ScopeId::local(ws.clone());
        let chat = chat::by_id(&scope, &opened.id, cx).unwrap();
        chat.update(cx, |c, cx| {
            c.set(Setting::Mode(Mode::Ask.as_str().into()), cx)
        })
    })
    .unwrap();
    let prompt = Prompt {
        text: r#"parts;ask Bash {"command":"echo ready"};write remote.txt made;say finished"#
            .into(),
        parts: vec![Part::File {
            path: "brief.txt".into(),
            text: Some("Keep this on the host.".into()),
        }],
        ..Default::default()
    };
    let send = || ChatAction::Prompt {
        receipt: "prompt-id".into(),
        prompt: prompt.clone(),
        waits: false,
    };
    let done = executor.block_test(cx.read(|cx| first.chat_action(cx, opened.id.clone(), send())));
    assert!(matches!(done, WriteOutcome::Confirmed(())));
    let ask = |scope: &crate::calls::ScopeId, cx: &App| {
        Waiting::get(cx)
            .entries()
            .find_map(|entry| match &entry.kind {
                crate::waiting::Kind::Ask { id, session, .. }
                    if entry.scope.as_ref() == Some(scope) =>
                {
                    Some((
                        session.upgrade()?.read(cx).entry_id().to_owned(),
                        id.clone(),
                    ))
                }
                _ => None,
            })
    };
    wait_until(cx, |cx| ask(first.id(), cx).is_some());
    let pending = cx.read(|cx| ask(first.id(), cx).unwrap());
    let mirror = cx.read(|cx| chat::by_id(first.id(), &opened.id, cx).unwrap());
    assert_eq!(
        cx.read(|cx| mirror.read(cx).prompt_state("prompt-id", cx)),
        Some(PromptState::Sent)
    );
    drop(remote);
    cx.update(|_| {});
    assert!(!first.is_connected());
    host.read(|cx| {
        let scope = crate::calls::ScopeId::local(ws.clone());
        assert_eq!(
            chat::by_id(&scope, &opened.id, cx)
                .unwrap()
                .read(cx)
                .state(cx),
            ChatState::Waiting
        );
    });

    let (_reconnected, first) = connect(cx);
    assert_eq!(cx.read(|cx| ask(first.id(), cx)), Some(pending.clone()));
    assert_eq!(
        cx.read(|cx| chat::by_id(first.id(), &opened.id, cx)),
        Some(mirror.clone())
    );
    let done = executor.block_test(cx.read(|cx| first.chat_action(cx, opened.id.clone(), send())));
    assert!(matches!(done, WriteOutcome::Confirmed(())));

    let (entry, id) = pending;
    let answer = |scope: &crate::calls::Scope, cx: &App, permission| {
        scope.answer_ask(
            cx,
            entry.clone(),
            id.clone(),
            AskAnswer::Permission(permission),
        )
    };
    let first_answer = cx.read(|cx| answer(&first, cx, Answer::Always));
    let second_answer = other.read(|cx| answer(&second, cx, Answer::Rejected));
    let (a, b) = executor.block_test(async { futures::join!(first_answer, second_answer) });
    assert_ne!(a.is_ok(), b.is_ok());
    assert!(
        (a.and(b))
            .unwrap_err()
            .to_string()
            .contains("no longer waiting")
    );
    assert!(
        executor
            .block_test(cx.read(|cx| answer(&first, cx, Answer::Once)))
            .is_err()
    );
    wait_until(cx, |cx| {
        mirror.read(cx).state(cx) == ChatState::Done && ask(first.id(), cx).is_none()
    });

    let (entry, change) = cx.read(|cx| {
        let chat = mirror.read(cx);
        assert_eq!(
            chat.feed(cx)
                .filter(|(_, i)| matches!(i, Item::User(s) if s == &prompt.text))
                .count(),
            1
        );
        assert!(chat.feed(cx).any(
            |(_, i)| matches!(i, Item::Attached(chips) if chips[0].name == "File 1 · brief.txt")
        ));
        chat.feed(cx)
            .find_map(|((k, _), item)| match item {
                Item::Changes { id, .. } => {
                    Some((chat.sessions[k].read(cx).entry_id().to_owned(), id.clone()))
                }
                _ => None,
            })
            .unwrap()
    });
    let restore = |scope: &crate::calls::Scope, cx: &App, action| {
        scope.chat_action(
            cx,
            opened.id.clone(),
            ChatAction::Restore {
                entry: entry.clone(),
                change: change.clone(),
                action,
            },
        )
    };
    let preview = |cx: &App| {
        mirror.read(cx).feed(cx).find_map(|(_, i)| match i {
            Item::Changes {
                back: Back::Planned { id, .. },
                ..
            } => Some(id.clone()),
            _ => None,
        })
    };
    let call = |cx: &TestAppContext, action| {
        executor.block_test(cx.read(|cx| restore(&first, cx, action)))
    };
    assert!(matches!(
        call(cx, RestoreAction::Plan),
        WriteOutcome::Confirmed(())
    ));
    wait_until(cx, |cx| preview(cx).is_some());
    let old = cx.read(preview).unwrap();
    let cancel = other.read(|cx| restore(&second, cx, RestoreAction::Cancel(old.clone())));
    assert!(matches!(
        executor.block_test(cancel),
        WriteOutcome::Confirmed(())
    ));
    assert!(matches!(
        call(cx, RestoreAction::Plan),
        WriteOutcome::Confirmed(())
    ));
    wait_until(cx, |cx| preview(cx).is_some_and(|new| new != old));
    let new = cx.read(preview).unwrap();
    assert!(matches!(
        call(cx, RestoreAction::Confirm(old)),
        WriteOutcome::Refused(_)
    ));
    let file = Path::new(&f.repo).join("remote.txt");
    assert!(file.is_file());
    let other_file = Path::new(&f.repo).join("unrelated.txt");
    std::fs::write(&other_file, "new edit").unwrap();
    assert!(matches!(
        call(cx, RestoreAction::Confirm(new.clone())),
        WriteOutcome::Refused(_)
    ));
    assert!(file.is_file());
    wait_until(cx, |cx| preview(cx).is_some_and(|latest| latest != new));
    let latest = cx.read(preview).unwrap();
    assert!(matches!(
        call(cx, RestoreAction::Confirm(latest)),
        WriteOutcome::Confirmed(())
    ));
    assert!(!file.exists());
    assert_eq!(std::fs::read_to_string(other_file).unwrap(), "new edit");

    let history = executor
        .block_test(cx.read(|cx| {
            first.chat_history(
                cx,
                ChatQuery::Past {
                    provider: "claude".into(),
                    repo: f.repo.clone(),
                },
            )
        }))
        .unwrap();
    assert!(
        history
            .iter()
            .any(|p| p.owned && p.cwd.as_deref() == Some(&f.repo))
    );
}

#[gpui::test]
fn a_named_chat_keeps_its_workspace_and_stop_clears_its_assembly_ask(cx: &mut TestAppContext) {
    use detached_core::sessions::{self, Request};

    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let ws = cx.update(|cx| Workspace::get(cx).id().unwrap().to_string());
    let repo = sessions::assembly_repositories(&f.core, &ws)
        .unwrap()
        .remove(0)
        .path;
    let request = Request {
        repo: repo.clone(),
        branch: "mission/topic".into(),
        base: None,
    };
    let set =
        detached_core::testutil::mission(&f.core, &ws, "Mission", std::slice::from_ref(&request))
            .unwrap();
    let cwd = sessions::chat_root(&f.core, &ws, &set.id)
        .unwrap()
        .join("chat");
    let spec = Spec::new(f.provider, cwd.to_str().unwrap(), Kind::Chat);
    let chat = cx.update(|cx| Session::open_in_workset(spec, None, vec![], (ws, set.id), cx));
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    assert!(turn(&chat, "mcp", cx).contains("As the mission conductor"));
    let q = r#"query { workspace { repos { path } } playbook(name: "work") }"#;
    let got: Value = serde_json::from_str(&turn(&chat, q, cx)).unwrap();
    assert_eq!(got["data"]["workspace"]["repos"], json!([]));
    assert!(
        got["data"]["playbook"]
            .as_str()
            .unwrap()
            .contains("Never estimate time")
    );
    let other = f.core.save_workspace("Other".into(), None).unwrap();
    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(other.clone(), cx)));
    wait_until(cx, |cx| Workspace::get(cx).id() == Some(other.as_str()));

    let list = r#"act {"action":"assemble","args":{"repos":[]}}"#;
    let got: Value = serde_json::from_str(&turn(&chat, list, cx)).unwrap();
    assert_eq!(got["repos"][0]["repo"], repo);
    let unscoped = open(&f, Kind::Chat, cx);
    assert!(turn(&unscoped, list, cx).contains("Only a named session's chat"));

    let args = json!({"action": "assemble", "args": {"repos": [{"repo": repo}]}});
    chat.update(cx, |s, cx| s.prompt(format!("act {args}"), cx));
    wait_until(cx, |cx| {
        matches!(
            chat.read(cx).items.last(),
            Some(Item::Ask {
                answer: Answer::Waiting,
                ..
            })
        )
    });
    chat.update(cx, |s, cx| {
        let Some(Item::Ask {
            id, always: None, ..
        }) = s.items.last()
        else {
            panic!("Expected a one-time ask")
        };
        let id = id.clone();
        s.cancel(cx);
        assert!(s.answer(&id, Answer::Once, cx).is_err());
    });
    assert!(!Path::new(&set.members[0].path).exists());
}

#[gpui::test]
fn approved_assembly_reopens_the_chat_and_continues_once(cx: &mut TestAppContext) {
    assembling_chat_continues(Mode::Ask, None, cx);
}

#[gpui::test]
fn auto_approved_assembly_reopens_the_chat_and_continues_once(cx: &mut TestAppContext) {
    assembling_chat_continues(Mode::Auto, None, cx);
}

#[gpui::test]
fn queued_user_prompt_takes_priority_when_assembly_reopens_the_chat(cx: &mut TestAppContext) {
    assembling_chat_continues(Mode::Ask, Some("owner's next prompt"), cx);
}

fn assembly_chat(
    cx: &mut TestAppContext,
) -> (
    Fixture,
    String,
    sessions::Workset,
    std::path::PathBuf,
    Entity<crate::chat::Chat>,
) {
    let f = boot_fake(cx, Fake::Claude);
    assembly_chat_in(f, cx)
}

fn assembly_chat_in(
    f: Fixture,
    cx: &mut TestAppContext,
) -> (
    Fixture,
    String,
    sessions::Workset,
    std::path::PathBuf,
    Entity<crate::chat::Chat>,
) {
    f.list(cx);
    let ws = cx.update(|cx| Workspace::get(cx).id().unwrap().to_string());
    let request = sessions::Request {
        repo: f.repo.clone(),
        branch: "mission/continue".into(),
        base: None,
    };
    let set =
        detached_core::testutil::mission(&f.core, &ws, "Continue", std::slice::from_ref(&request))
            .unwrap();
    let cwd = sessions::chat_root(&f.core, &ws, &set.id)
        .unwrap()
        .join("chat");
    let chat = cx.update(|cx| {
        crate::chat::local(
            ws.clone(),
            set.id.clone(),
            cwd.to_str().unwrap().into(),
            1,
            vec![],
            cx,
        )
    });
    (f, ws, set, cwd, chat)
}

fn assembling_chat_continues(mode: Mode, queued: Option<&str>, cx: &mut TestAppContext) {
    let (f, _, set, _, chat) = assembly_chat(cx);
    let args = json!({"action": "assemble", "args": {"repos": [{"repo": f.repo}]}});
    let prompt = format!("act {args}");
    chat.update(cx, |chat, cx| {
        chat.set(Setting::Mode(mode.as_str().into()), cx).unwrap();
        assert!(chat.send(prompt.clone(), cx));
    });
    let first = chat.read_with(cx, |chat, _| chat.current().unwrap().clone());
    if mode == Mode::Ask {
        wait_until(cx, |cx| {
            asked(&first, 0, cx).is_some_and(|(_, answer)| answer == Answer::Waiting)
        });
        let (id, _) = cx.read(|cx| asked(&first, 0, cx).unwrap());
        chat.update(cx, |chat, cx| {
            if let Some(queued) = queued {
                assert!(chat.send(queued, cx));
            }
            chat.answer(&id, Answer::Once, cx).unwrap();
        });
    }
    wait_until(cx, |cx| {
        chat.read(cx)
            .current()
            .is_some_and(|current| current != &first && current.read(cx).state == State::Idle)
    });
    chat.read_with(cx, |chat, cx| {
        let reopened = chat.current().unwrap().read(cx);
        assert_eq!(reopened.id, first.read(cx).id);
        let checkout = std::slice::from_ref(&set.members[0].path);
        assert_eq!(reopened.repos(cx), checkout);
        assert_eq!(reopened.access.dirs, checkout);
        let feed: Vec<_> = chat.feed(cx).map(|(_, item)| item).collect();
        for text in [prompt.as_str(), queued.unwrap_or(CONTINUE_ASSEMBLY)] {
            assert_eq!(
                feed.iter()
                    .filter(|i| matches!(i, Item::User(t) if t == text))
                    .count(),
                1
            );
        }
        if queued.is_some() {
            assert!(
                !feed
                    .iter()
                    .any(|i| matches!(i, Item::User(t) if t == CONTINUE_ASSEMBLY))
            );
        }
        assert!(
            feed.iter()
                .any(|i| matches!(i, Item::Note(t) if t == "1 of 1 worktrees ready."))
        );
        assert!(feed.iter().any(|i| matches!(
            i,
            Item::End {
                stop: Some(StopReason::EndTurn),
                ..
            }
        )));
    });
}

#[cfg(unix)]
#[gpui::test]
fn direct_codex_continues_after_assembly_and_runs_commands_with_its_own_scratch(
    cx: &mut TestAppContext,
) {
    let f = boot_codex(cx);
    let gradle = f.dir.path().join("owner-gradle");
    let android = f.dir.path().join("owner-android");
    let java = f.dir.path().join("owner-java");
    f.core.env.write().unwrap().vars.extend([
        ("GRADLE_USER_HOME".into(), gradle.display().to_string()),
        ("ANDROID_HOME".into(), android.display().to_string()),
        ("JAVA_HOME".into(), java.display().to_string()),
    ]);
    let (f, _, set, _, chat) = assembly_chat_in(f, cx);
    chat.update(cx, |c, cx| {
        c.set_provider(&CODEX, cx);
        c.set(Setting::Mode(Mode::Auto.as_str().into()), cx)
            .unwrap();
        assert!(c.send("scratch environment", cx));
    });
    let first = chat.read_with(cx, |c, _| c.current().unwrap().clone());
    wait_until(cx, |cx| first.read(cx).state == State::Idle);
    let check = |output: String| {
        let vars: Vec<_> = output.lines().collect();
        assert_eq!(vars.len(), 6, "{output:?}");
        assert_eq!(vars[0], vars[1]);
        assert_eq!(vars[0], vars[2]);
        assert_eq!(vars[3], gradle.to_str().unwrap());
        assert_eq!(vars[4], android.to_str().unwrap());
        assert_eq!(vars[5], java.to_str().unwrap());
        let scratch = std::path::PathBuf::from(vars[0]);
        assert!(scratch.starts_with(f.core.data_dir.join("agent-tmp")));
        assert!(scratch.is_dir());
        scratch
    };
    let old = check(said(&first, 0, cx));
    let act = json!({"action": "assemble", "args": {"repos": [{"repo": f.repo}]}});
    chat.update(cx, |c, cx| assert!(c.send(format!("act {act}"), cx)));
    let went_on = |item: &Item| matches!(item, Item::User(text) if text == CONTINUE_ASSEMBLY);
    wait_until(cx, |cx| {
        let c = chat.read(cx);
        c.feed(cx).any(|(_, item)| went_on(item))
            && c.current()
                .is_some_and(|current| current != &first && current.read(cx).state == State::Idle)
    });
    let reopened = chat.read_with(cx, |c, _| c.current().unwrap().clone());
    assert_eq!(
        reopened.read_with(cx, |s, _| s.id.clone()),
        first.read_with(cx, |s, _| s.id.clone())
    );
    reopened.read_with(cx, |s, cx| {
        assert_eq!(s.repos(cx), vec![set.members[0].path.clone()])
    });
    assert_ne!(check(turn(&reopened, "scratch environment", cx)), old);
    assert!(!old.exists());
    chat.read_with(cx, |c, cx| {
        assert_eq!(c.feed(cx).filter(|(_, item)| went_on(item)).count(), 1);
    });
}

#[cfg(unix)]
#[gpui::test]
fn direct_codex_auto_keeps_its_repo_gradle_cache_between_processes(cx: &mut TestAppContext) {
    let f = boot_codex(cx);
    let mut env = f.core.env.write().unwrap();
    env.vars.retain(|(key, _)| key != "GRADLE_USER_HOME");
    env.vars.push(("GRADLE_USER_HOME".into(), String::new()));
    env.login = Arc::new(vec![]);
    drop(env);
    let mut spec = f.spec(Kind::Chat);
    spec.mode = Mode::Auto.as_str().into();
    let first = open_spec(spec.clone(), None, cx);
    let cache_path = |output: String| std::path::PathBuf::from(output.lines().nth(3).unwrap());
    let cache = cache_path(turn(&first, "scratch environment", cx));
    assert!(cache.starts_with(f.core.cache_dir.canonicalize().unwrap().join("gradle-auto")));
    turn(&first, "gradle store", cx);
    first.update(cx, Session::end);

    let next = open_spec(spec, None, cx);
    assert_eq!(cache_path(turn(&next, "scratch environment", cx)), cache);
    assert_eq!(turn(&next, "gradle load", cx), "cached");

    let logfile = f.core.data_dir.join("codex-home/frames.jsonl");
    let frames: Vec<Value> = std::fs::read_to_string(logfile)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let request = frames
        .iter()
        .rev()
        .find(|frame| frame["method"] == "turn/start")
        .unwrap();
    assert_eq!(
        request["params"]["sandboxPolicy"]["writableRoots"],
        json!([cache])
    );
}

#[gpui::test]
fn assembly_does_not_continue_after_an_independent_trust_change(cx: &mut TestAppContext) {
    use detached_core::host::{AssembleAct, AssembleRepo};

    let (f, ws, set, cwd, chat) = assembly_chat(cx);
    chat.update(cx, |c, cx| {
        c.set(Setting::Mode(Mode::Ask.as_str().into()), cx)
    })
    .unwrap();
    chat.update(cx, |c, cx| assert!(c.send("ask", cx)));
    let first = chat.read_with(cx, |c, _| c.current().unwrap().clone());
    wait_until(cx, |cx| {
        asked(&first, 0, cx).is_some_and(|(_, answer)| answer == Answer::Waiting)
    });
    chat.update(cx, |c, cx| {
        let next = Prompt::from("owner's next prompt");
        let next = Submission::new(next, Some("owner".into()));
        assert!(c.submit(next, cx).is_ok());
    });
    let act = AssembleAct {
        branch: None,
        repos: vec![AssembleRepo {
            repo: f.repo.clone(),
            branch: None,
            base: None,
        }],
        scope: None,
    };
    let plan = sessions::preview_assembly(&f.core, &ws, &set.id, &act).unwrap();
    first.update(cx, |s, cx| {
        let at = s.turn_at().unwrap();
        let op = blocking::QueryId::new(cx);
        let id = op.id;
        s.start_assembly(
            op,
            plan.worktrees.iter().map(|row| row.path.clone()).collect(),
        );
        let assembled = f
            .core
            .op(id, |cancel| {
                sessions::assemble(&f.core, &ws, &set.id, &act, &plan, cancel, &|_| {})
            })
            .unwrap();
        assert_eq!(assembled.members[0].stage, sessions::Stage::Ready);
        std::fs::create_dir_all(cwd.join(".claude")).unwrap();
        std::fs::write(
            cwd.join(".claude/settings.json"),
            r#"{"permissions":{"allow":["Bash(*)"]}}"#,
        )
        .unwrap();
        s.finish_assembly(id, at, true);
    });
    wait_until(cx, |cx| first.read(cx).state == State::Ended(End::Trust));
    chat.read_with(cx, |c, cx| {
        assert_eq!(c.current(), Some(&first));
        assert_eq!(c.prompt_state("owner", cx), Some(PromptState::Returned));
        assert!(!c.feed(cx).any(|(_, item)| matches!(item, Item::User(t) if t == CONTINUE_ASSEMBLY || t == "owner's next prompt")));
    });
}

#[gpui::test]
fn an_agent_goes_on_when_its_turn_ends_before_its_mission_is_put_together(cx: &mut TestAppContext) {
    use detached_core::host::{AssembleAct, AssembleRepo};

    // The files can be there and the app not know it yet.
    for files_first in [true, false] {
        let (f, ws, set, _, chat) = assembly_chat(cx);
        chat.update(cx, |c, cx| {
            c.set(Setting::Mode(Mode::Ask.as_str().into()), cx).unwrap();
            assert!(c.send("ask", cx));
        });
        let first = chat.read_with(cx, |c, _| c.current().unwrap().clone());
        wait_until(cx, |cx| {
            asked(&first, 0, cx).is_some_and(|(_, answer)| answer == Answer::Waiting)
        });
        let act = AssembleAct {
            branch: None,
            repos: vec![AssembleRepo {
                repo: f.repo.clone(),
                branch: None,
                base: None,
            }],
            scope: None,
        };
        let plan = sessions::preview_assembly(&f.core, &ws, &set.id, &act).unwrap();
        let (op, at) = first.update(cx, |s, cx| {
            let (op, at) = (blocking::QueryId::new(cx), s.turn_at().unwrap());
            let id = op.id;
            let paths = plan.worktrees.iter().map(|row| row.path.clone()).collect();
            s.start_assembly(op, paths);
            (id, at)
        });
        let assemble = || {
            let made = f.core.op(op, |cancel| {
                sessions::assemble(&f.core, &ws, &set.id, &act, &plan, cancel, &|_| {})
            });
            assert_eq!(made.unwrap().members[0].stage, sessions::Stage::Ready);
        };
        if files_first {
            assemble();
        }
        let (id, _) = cx.read(|cx| asked(&first, 0, cx).unwrap());
        chat.update(cx, |c, cx| c.answer(&id, Answer::Once, cx).unwrap());
        wait_until(cx, |cx| first.read(cx).turn_at().is_none());
        cx.run_until_parked();
        if !files_first {
            assemble();
        }
        first.update(cx, |s, _| s.finish_assembly(op, at, true));
        wait_until(cx, |cx| {
            let now = chat.read(cx).current().unwrap();
            now != &first && now.read(cx).state == State::Idle
        });
        chat.read_with(cx, |c, cx| {
            let told = |item: &Item| matches!(item, Item::User(t) if t == CONTINUE_ASSEMBLY);
            assert_eq!(c.feed(cx).filter(|(_, item)| told(item)).count(), 1);
        });
    }
}

#[gpui::test]
fn a_worker_takes_the_conductor_s_mode_and_the_asked_provider_model_and_effort(
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, Fake::Claude);
    let mut spec = f.spec(Kind::Chat);
    spec.mode = Mode::Auto.as_str().into();
    let s = open_spec(spec, None, cx);
    wait_until(cx, |cx| s.read(cx).state == State::Idle);
    s.read_with(cx, |s, cx| {
        let spec = |agent| super::work::spec(s, &f.repo, &agent, cx);
        assert_eq!(spec(Default::default()).unwrap().mode, Mode::Auto.as_str());
        let agent = |provider: &str, model: &str| AgentChoice {
            provider: Some(provider.into()),
            model: Some(model.into()),
            effort: Some("low".into()),
        };
        let chosen = spec(agent("claude", "opus")).unwrap();
        assert_eq!(
            (chosen.model, chosen.effort),
            (Some("opus".into()), Some("low".into()))
        );
        assert!(
            spec(agent("gemini", "pro"))
                .err()
                .unwrap()
                .contains("No provider gemini")
        );
        assert!(
            spec(agent("antigravity", "pro"))
                .err()
                .unwrap()
                .contains("is off")
        );
    });
}

#[gpui::test]
fn a_worker_uses_its_worktree_and_group_and_keeps_its_final_report(cx: &mut TestAppContext) {
    use detached_core::adapters::CouncilStart;
    use detached_core::council::marks;
    use detached_core::git::runner::{Kind as Git, out};
    use detached_core::inbox::Store;

    use crate::remote::{LinkState, Remote};
    use crate::settings::Settings;

    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let ws = cx.update(|cx| Workspace::get(cx).id().unwrap().to_string());
    let checkout = f.dir.path().join("worker-tree");
    out(
        &f.core.env(),
        Path::new(&f.repo),
        &[
            "worktree",
            "add",
            "-b",
            "worker-tree",
            checkout.to_str().unwrap(),
        ],
        Git::Write,
    )
    .unwrap();
    let set = sessions::adopt(&f.core, &ws, "Work", &[checkout.to_str().unwrap().into()]).unwrap();
    let member = &set.members[0];
    marks::mark_repo(&f.core, &member.repo).unwrap();
    let root = sessions::chat_root(&f.core, &ws, &set.id)
        .unwrap()
        .join("chat");
    let spec = Spec::new(f.provider, root.to_str().unwrap(), Kind::Chat);
    let chat = cx.update(|cx| {
        Session::open_in_workset(spec, None, vec![], (ws.clone(), set.id.clone()), cx)
    });
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    let conductor = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    cx.update(|cx| inbox::join(cx, &conductor, Some("Team".into())));
    let set_policy = |cx: &mut TestAppContext, policy| {
        let set = cx.update(|cx| crate::agents::set_council(cx, policy));
        assert!(cx.foreground_executor().block_test(set));
        wait_until(cx, |cx| {
            Settings::get(cx)
                .block::<Config>(BLOCK)
                .is_some_and(|c| c.council == policy)
        });
    };
    let scope = run_record::Scope {
        items: 1,
        files: 1,
        repos: 1,
        owner_decisions: 0,
        fits_context: true,
    };
    let dispatch = |brief| {
        json!({"action": "work", "args": {
            "repo": member.path, "brief": brief, "scope": scope
        }})
    };
    let first = dispatch("fake: bash echo worker; write result.txt updated; say Worker finished.");
    let stop = dispatch("fake: wait never");
    let prompt = act_prompt(&first);
    set_policy(cx, CouncilStart::Never);
    assert!(turn(&chat, &prompt, cx).contains("does not let agents start workers"));
    assert!(!checkout.join("result.txt").exists());

    let limit = |most, cx: &mut TestAppContext| {
        let core = f.core.clone();
        let limit = WorkLimit::Most(most);
        let save = cx.update(|cx| crate::blocking::run(cx, move || limit.save(&core)));
        cx.foreground_executor().block_test(save).unwrap();
        wait_until(cx, |cx| {
            WorkLimit::read(crate::settings::Settings::get(cx)) == limit
        });
    };
    limit(0, cx);
    assert!(turn(&chat, &prompt, cx).contains("The user lets 0 workers and participants"));
    limit(1, cx);
    let result: Value = turn_json(&chat, &prompt, cx);
    let id = result["worker"].as_str().unwrap();
    assert_ne!(id, conductor);
    assert_eq!(result["repo"], member.path);
    assert_eq!(result["estimate"]["samples"], 0);
    assert!(result["estimate"]["duration_ms"].is_null());
    wait_until(cx, |cx| {
        all(cx).any(|s| {
            s.read(cx).id.as_deref() == Some(id) && waiting::Waiting::get(cx).has_ask(s.entity_id())
        })
    });
    let worker = cx.update(|cx| {
        all(cx)
            .find(|s| s.read(cx).id.as_deref() == Some(id))
            .unwrap()
    });
    let store = Store::open(&f.core).unwrap();
    let saved = store.load().unwrap();
    assert_eq!(saved.groups[0].name, "Team");
    assert_eq!(saved.groups[0].members, [conductor.as_str(), id]);
    assert!(saved.wake.contains(&conductor));
    assert!(!checkout.join("result.txt").exists());
    cx.update(|cx| inbox::join(cx, &conductor, Some("Review".into())));
    wait_until(cx, |cx| {
        inbox::Messages::get(cx)
            .group(&conductor)
            .is_some_and(|g| g.name == "Review")
    });
    worker.update(cx, |s, cx| {
        assert_eq!(s.repos(cx), std::slice::from_ref(&member.path));
        let ask = s.replies.keys().next().unwrap().clone();
        s.answer(&ask, Answer::Once, cx).unwrap();
    });
    wait_until(cx, |cx| worker.read(cx).state == State::Ended(End::Closed));
    let saved = store.load().unwrap();
    let reports = &saved.inboxes[&conductor].messages;
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].from, id);
    assert!(reports[0].report && reports[0].text.contains("\nWorker finished.\n"));
    assert!(
        reports[0]
            .text
            .contains("Local changes before dispatch: none")
    );
    wait_until(cx, |cx| {
        let c = chat.read(cx);
        c.items.contains(&Item::Woken) && c.state == State::Idle && c.wake_due.is_none()
    });
    assert_eq!(
        std::fs::read_to_string(checkout.join("result.txt")).unwrap(),
        "updated"
    );
    assert!(!Path::new(&f.repo).join("result.txt").exists());
    worker.read_with(cx, |s, _| {
        assert_eq!(s.last_run().unwrap().scope, Some(scope));
        assert!(
            s.items
                .iter()
                .any(|i| matches!(i, Item::Changes { repo, .. } if *repo == member.path))
        );
    });
    let runs = run_record::Store::open(&f.core, Path::new(&member.repo)).unwrap();
    wait_until(cx, |_| {
        runs.turns().is_ok_and(|t| {
            t.iter()
                .any(|run| run.session == id && run.scope == Some(scope))
        })
    });

    let result: Value = turn_json(&chat, &act_prompt(&stop), cx);
    let stopped = result["worker"].as_str().unwrap();
    assert_eq!(result["estimate"]["samples"], 1);
    wait_until(cx, |cx| {
        all(cx).any(|s| s.read(cx).id.as_deref() == Some(stopped) && s.read(cx).turn_at().is_some())
    });
    let mut client = cx.new_app();
    let _client = crate::boot(&mut client);
    let remote =
        cx.read(|server| client.update(|cx| Remote::loopback("home".into(), ws, server, cx)));
    wait_until(&mut client, |cx| {
        remote.read(cx).state() == &LinkState::Online
    });
    let route = client.read(|cx| remote.read(cx).scope().clone());
    let mirrored = |cx: &App| {
        inbox::workers(route.id(), cx).find(|s| s.read(cx).id.as_deref() == Some(stopped))
    };
    wait_until(&mut client, |cx| mirrored(cx).is_some());
    let load = client.update(|cx| crate::workset::load::get(cx, route.clone(), &set.id));
    let _held = client.update(|cx| Interest::new(load.clone(), cx));
    wait_until(&mut client, |cx| load.read(cx).value.is_some());
    client.read(|cx| {
        let load = load.read(cx).value.as_ref().unwrap();
        let worker = mirrored(cx).unwrap().read(cx).entry_id();
        let known = cfg!(any(target_os = "macos", target_os = "linux"));
        assert_eq!(load.of.len(), 2);
        assert_eq!(load.of[worker].is_some(), known);
        assert_eq!(load.all.is_some(), known);
    });
    let done = client.read(|cx| {
        let worker = mirrored(cx).unwrap();
        assert!(worker.read(cx).is_mirror());
        route.stop_agent(cx, worker.read(cx).entry_id().into())
    });
    client.foreground_executor().block_test(done).unwrap();
    wait_until(cx, |cx| {
        inbox::Messages::get(cx)
            .inbox(&conductor)
            .iter()
            .any(|m| m.from == stopped && m.report && m.text.contains("stopped"))
    });
    wait_until(&mut client, |cx| mirrored(cx).is_none());
}

#[cfg(unix)]
fn auto_card(s: &Session, kind: &str) -> bool {
    s.items.iter().any(|i| {
        matches!(i, Item::Ask { tool, answer: Answer::Auto, .. } if tool.kind.as_deref() == Some(kind))
    })
}

#[cfg(unix)]
#[gpui::test]
fn auto_mode_starts_a_worker_from_any_session_chat_and_ask_mode_waits(cx: &mut TestAppContext) {
    use detached_core::adapters::CouncilStart;

    let f = boot_fake(cx, Fake::Claude);
    let (owner, checkout) = plan_room(&f, "true", cx);
    let set = cx.update(|cx| crate::agents::set_council(cx, CouncilStart::Ask));
    assert!(cx.foreground_executor().block_test(set));
    let mut spec = Spec::new(f.provider, &checkout, Kind::Chat);
    spec.mode = Mode::Auto.as_str().into();
    let chat = cx.update(|cx| Session::open_in_workset(spec, None, vec![], owner, cx));
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    assert!(!chat.read_with(cx, |s, _| s.spec.session_chat));
    let _held = hold_sessions(cx);
    let work = json!({"action": "work", "args": {"repo": checkout, "brief": "fake: say Worker finished."}});
    let prompt = format!("act {work}");

    let result: Value = turn_json(&chat, &prompt, cx);
    let id = result["worker"].as_str().unwrap();
    chat.read_with(cx, |s, _| {
        assert!(auto_card(s, work::KIND) && s.replies.is_empty())
    });
    let worker = cx.update(|cx| all(cx).find(|s| s.read(cx).id.as_deref() == Some(id)));
    assert_eq!(
        worker.unwrap().read_with(cx, |s, _| s.spec.mode.clone()),
        "auto"
    );

    chat.update(cx, |s, _| s.set(Setting::Mode(Mode::Ask.as_str().into())))
        .unwrap();
    wait_until(cx, |cx| chat.read(cx).option("mode") == Some("ask"));
    let from = chat.read_with(cx, |s, _| s.items.len());
    chat.update(cx, |s, cx| s.prompt(prompt, cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    chat.update(cx, |s, cx| {
        let ask = s.replies.keys().next().unwrap().clone();
        s.answer(&ask, Answer::Rejected, cx).unwrap();
    });
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    assert!(said(&chat, from, cx).contains("Declined by the user."));
}

#[gpui::test]
fn define_goes_by_the_mode_and_a_closed_environment_waits_for_the_owner(cx: &mut TestAppContext) {
    define_in_mode(Mode::Auto, cx);
}

#[gpui::test]
fn define_waits_for_the_owner_in_ask_and_shared_check_needs_acceptance(cx: &mut TestAppContext) {
    define_in_mode(Mode::Ask, cx);
}

#[gpui::test]
fn define_in_full_still_waits_for_closed_environments(cx: &mut TestAppContext) {
    define_in_mode(Mode::Full, cx);
}

fn define_in_mode(mode: Mode, cx: &mut TestAppContext) {
    use detached_core::processes::{self, Agents, Definition, gate};
    use detached_core::store::{Kind as StoreKind, RepoStore, Scope as StoreScope};
    use std::fs;

    let f = boot_fake(
        cx,
        if mode == Mode::Full {
            Fake::Acp
        } else {
            Fake::Claude
        },
    );
    let repo = Path::new(&f.repo);
    let (manifest, command) = match mode {
        Mode::Auto => (
            json!({"packageManager":"pnpm@9.0.0",
            "scripts":{"typecheck":"tsc --noEmit","lint":"eslint .","test":"node --test"}}),
            "pnpm run typecheck",
        ),
        Mode::Ask => (json!({"scripts":{"test":"node --test"}}), "yarn run test"),
        Mode::Full => (json!({"scripts":{"build":"tsc"}}), "owner-check"),
        _ => unreachable!(),
    };
    fs::write(repo.join("package.json"), manifest.to_string()).unwrap();
    if mode == Mode::Ask {
        fs::write(repo.join("yarn.lock"), "").unwrap();
    }
    detached_core::secrets::save(&f.core, "qa", &[("SUITE".into(), "fixture".into())]).unwrap();
    detached_core::secrets::set_open_to_agents(&f.core, false).unwrap();
    f.list(cx);
    let store = RepoStore::open(&f.core, repo).unwrap();
    let bytes = |name: &str| {
        [StoreScope::Local, StoreScope::Shared].map(|scope| {
            let path = store
                .path(
                    &f.core,
                    StoreKind::Processes,
                    scope,
                    &format!("{name}.toml"),
                )
                .unwrap();
            match fs::read(path) {
                Ok(bytes) => Some(bytes),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => panic!("{e}"),
            }
        })
    };
    let mut spec = f.spec(Kind::Chat);
    spec.mode = mode.as_str().into();
    let chat = open_spec(spec, None, cx);
    let define = |name: &str, more: Value| {
        let mut args = json!({"repo": f.repo, "name": name, "command": command, "ready": "up"});
        args.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        format!("act {}", json!({"action": "define", "args": args}))
    };
    let decide = |name: &str, more: Value, answer: Answer, cx: &mut TestAppContext| {
        let before = bytes(name);
        let from = chat.read_with(cx, |s, _| s.items.len());
        chat.update(cx, |s, cx| s.prompt(define(name, more), cx));
        wait_until(cx, |cx| {
            !chat.read(cx).replies.is_empty() || chat.read(cx).state == State::Idle
        });
        let id = chat.read_with(cx, |s, _| {
            let (id, _) = s.replies.iter().next().expect("owner decision required");
            assert!(s.items[from..].iter().any(|item| matches!(item,
                Item::Ask { id: card, tool, answer: Answer::Waiting, .. }
                    if card == id && tool.kind.as_deref() == Some(crate::proc::DEFINE)
                    && tool.input.as_ref().unwrap()["name"] == name)));
            id.clone()
        });
        assert_eq!(bytes(name), before, "while waiting in {mode:?}");
        chat.update(cx, |s, cx| s.answer(&id, answer, cx)).unwrap();
        wait_until(cx, |cx| chat.read(cx).state == State::Idle);
        chat.read_with(cx, |s, _| {
            let tool = s.items[from..]
                .iter()
                .find_map(|item| match item {
                    Item::Ask {
                        id: card,
                        tool,
                        answer: actual,
                        ..
                    } if card == &id && *actual == answer => Some(tool),
                    _ => None,
                })
                .unwrap();
            assert_eq!(tool.input.as_ref().unwrap()["repo"], f.repo);
            let receipt = tool.output.as_ref().unwrap();
            assert!(receipt["at"].is_i64());
            assert_eq!(receipt["mode"], mode.label());
            assert!(receipt["result"].is_string());
        });
        if answer == Answer::Rejected {
            assert_eq!(bytes(name), before, "after rejection in {mode:?}");
        }
        said(&chat, from, cx)
    };

    let name = "check-preview";
    assert_eq!(bytes(name), [None, None]);
    if mode == Mode::Ask {
        assert!(decide(name, json!({}), Answer::Once, cx).contains("Saved"));
    } else {
        assert!(turn(&chat, &define(name, json!({})), cx).contains("Saved"));
        chat.read_with(cx, |s, _| {
            assert!(s.items.iter().any(|item| matches!(item,
                Item::Ask { tool, answer: Answer::Auto, .. } if tool.kind.as_deref() == Some(crate::proc::DEFINE)
                    && tool.output.as_ref().unwrap()["mode"] == mode.label())));
        });
    }
    let plain = processes::get(&f.core, repo, name).unwrap();
    assert_eq!(
        (plain.agents, plain.ready.as_deref(), plain.command.as_str()),
        (Agents::Start, Some("up"), command)
    );
    let replaced = json!({"command": "replacement"});
    if mode == Mode::Ask {
        assert!(decide(name, replaced, Answer::Rejected, cx).contains("Declined"));
    } else {
        assert!(turn(&chat, &define(name, replaced), cx).contains("Saved"));
        assert_eq!(
            processes::get(&f.core, repo, name).unwrap().command,
            "replacement"
        );
    }
    assert!(decide("env", json!({"profile": "qa"}), Answer::Rejected, cx).contains("Declined"));
    assert_eq!(bytes("env"), [None, None]);
    for (name, agents) in [("db", Agents::Closed), ("logs", Agents::Read)] {
        let def = Definition {
            name: name.into(),
            command: "owner-command".into(),
            agents,
            ..Default::default()
        };
        processes::save(&f.core, repo, &def).unwrap();
        let before = bytes(name);
        let from = chat.read_with(cx, |s, _| s.items.len());
        assert!(turn(&chat, &define(name, json!({})), cx).contains("The owner closed"));
        assert_eq!(bytes(name), before);
        assert!(chat.read_with(cx, |s, _| {
            !s.items[from..]
                .iter()
                .any(|i| matches!(i, Item::Ask { .. }))
        }));
    }
    assert!(turn(&chat, &define("bad", json!({"ready": "("})), cx).contains("readiness pattern"));
    assert_eq!(bytes("bad"), [None, None]);

    if mode == Mode::Auto {
        let defaults = store.local.join("sharing.json");
        fs::write(&defaults, "{").unwrap();
        let failed = decide("unsaved", json!({"profile":"qa"}), Answer::Once, cx);
        assert!(failed.contains("Could not save the definition") && failed.contains("owner"));
        assert_eq!(bytes("unsaved"), [None, None]);
        fs::remove_file(defaults).unwrap();
    }
    if mode == Mode::Ask {
        store
            .set_default(&f.core, StoreKind::Processes, StoreScope::Shared)
            .unwrap();
    }
    assert_eq!(bytes(gate::NAME), [None, None]);
    let saved = if mode == Mode::Ask {
        assert!(decide(gate::NAME, json!({}), Answer::Rejected, cx).contains("Declined"));
        decide(gate::NAME, json!({}), Answer::Once, cx)
    } else {
        turn(&chat, &define(gate::NAME, json!({})), cx)
    };
    let item = processes::entry(&f.core, repo, gate::NAME)
        .unwrap()
        .unwrap();
    let written = bytes(gate::NAME);
    if mode == Mode::Ask {
        assert!(saved.contains("Awaiting acceptance in Sharing"));
        assert_eq!(item.item.scope, StoreScope::Shared);
        assert!(!item.item.trusted && item.def.is_err());
        assert!(written[0].is_none() && written[1].is_some());
        let pending = turn(
            &chat,
            &define(gate::NAME, json!({"command":"replacement"})),
            cx,
        );
        assert!(pending.contains("Accept it on the Sharing page"));
        assert_eq!(bytes(gate::NAME), written);
        store.accept(&f.core, &item.item).unwrap();
        assert_eq!(bytes(gate::NAME), written);
    } else {
        assert!(saved.contains("Local definition"));
        assert!(written[0].is_some() && written[1].is_none());
    }
    assert_eq!(
        processes::get(&f.core, repo, gate::NAME).unwrap().command,
        command
    );
    let replaced = json!({"command": "replacement"});
    if mode == Mode::Ask {
        assert!(decide(gate::NAME, replaced, Answer::Once, cx).contains("Saved"));
    } else {
        assert!(turn(&chat, &define(gate::NAME, replaced), cx).contains("Saved"));
    }
    assert_ne!(bytes(gate::NAME), written);
    let edited = processes::get(&f.core, repo, gate::NAME).unwrap();
    assert_eq!(
        (edited.command.as_str(), edited.agents),
        ("replacement", Agents::Start)
    );
}

#[cfg(unix)]
#[gpui::test]
fn a_mission_keeps_its_tasks_and_names_itself_once(cx: &mut TestAppContext) {
    use crate::resource::Interest;
    use crate::workset::tasks;

    let f = boot_fake(cx, Fake::Claude);
    let (chat, _) = plan_chat(&f, "true", cx);
    let (_, adopted) = chat.read_with(cx, |s, _| s.who.workset.clone().unwrap());
    let _held = cx.update(|cx| {
        let scope = Workspace::get(cx).scope().clone();
        Interest::new(tasks::get(cx, scope), cx)
    });
    let add =
        json!({"action": "track", "args": {"items": [{"title": "Parse"}, {"title": "Test"}]}});
    assert!(turn(&chat, &format!("act {add}"), cx).contains(r#""title":"Parse""#));
    wait_until(cx, |cx| tasks::progress(cx, &adopted) == Some((0, 2)));
    let tick =
        json!({"action": "track", "args": {"items": [{"id": 2, "done": true}], "remove": [1]}});
    turn(&chat, &format!("act {tick}"), cx);
    wait_until(cx, |cx| tasks::progress(cx, &adopted) == Some((1, 1)));
    let acts = |cx: &mut TestAppContext| {
        chat.read_with(cx, |s, _| {
            s.items.iter().filter(|i| matches!(i, Item::Act(_))).count()
        })
    };
    let before = acts(cx);
    let read = json!({"action": "track", "args": {}});
    assert!(turn(&chat, &format!("act {read}"), cx).contains(r#""title":"Test""#));
    assert_eq!(acts(cx), before);
    let unknown = json!({"action": "track", "args": {"remove": [7]}});
    assert!(turn(&chat, &format!("act {unknown}"), cx).contains("No task 7"));
    let name = json!({"action": "name", "args": {"name": "Faster search"}});
    assert!(turn(&chat, &format!("act {name}"), cx).contains("keep its name"));

    let ws = cx.update(|cx| Workspace::get(cx).id().unwrap().to_string());
    let (_, mission) = sessions::new_mission(&f.core, Some(&ws)).unwrap();
    let root = sessions::chat_root(&f.core, &ws, &mission.id)
        .unwrap()
        .join("chat");
    let spec = Spec::new(f.provider, root.to_str().unwrap(), Kind::Chat);
    let owner = (ws.clone(), mission.id.clone());
    let conductor = cx.update(|cx| Session::open_in_workset(spec, None, vec![], owner, cx));
    wait_until(cx, |cx| conductor.read(cx).state == State::Idle);
    let named = json!({"action": "name", "args": {"name": "Faster search", "branch": "search"}});
    assert!(turn(&conductor, &format!("act {named}"), cx).contains("Faster search"));
    let row = conductor.read_with(cx, |s, _| {
        let mut acts = s.items.iter().filter(|i| matches!(i, Item::Act(_)));
        json!(acts.next())
    });
    assert_eq!(row, json!({"Act": name}), "0.11.3 reads no branch here");
    wait_until(cx, |cx| {
        Workspace::get(cx)
            .sessions()
            .iter()
            .any(|s| s.id == mission.id && s.name == "Faster search")
    });
    let again = json!({"action": "name", "args": {"name": "Other"}});
    assert!(turn(&conductor, &format!("act {again}"), cx).contains("Other"));
    wait_until(cx, |cx| {
        Workspace::get(cx)
            .sessions()
            .iter()
            .any(|s| s.id == mission.id && s.name == "Other")
    });
    sessions::rename(&f.core, &ws, &mission.id, "Owner's").unwrap();
    let refused = json!({"action": "name", "args": {"name": "Third"}});
    assert!(turn(&conductor, &format!("act {refused}"), cx).contains("keep its name"));
    let got = sessions::get(&f.core, &ws, &mission.id).unwrap();
    assert_eq!(got.name, "Owner's");
}

#[cfg(unix)]
#[gpui::test]
fn archiving_a_session_ends_its_chats(cx: &mut TestAppContext) {
    use crate::calls::{EditSession, OpenChat};
    use crate::chat;

    let f = boot_fake(cx, Fake::Claude);
    let ((workspace, workset), _) = plan_room(&f, "true", cx);
    let folder = sessions::chat_root(&f.core, &workspace, &workset)
        .unwrap()
        .join("chat")
        .display()
        .to_string();
    let scope = Scope::local(workspace.clone());
    let executor = cx.foreground_executor().clone();
    let open = OpenChat::New {
        workset: workset.clone(),
        repo: Some(folder),
        prompt: None,
    };
    executor
        .block_test(cx.read(|cx| scope.open_chat(cx, open)))
        .unwrap();
    let mine = |cx: &App| {
        chat::all(scope.id(), cx)
            .filter(|c| c.read(cx).owned_by(&workspace, &workset))
            .count()
    };
    assert_eq!(cx.read(mine), 1);
    executor
        .block_test(cx.read(|cx| scope.edit_session(cx, EditSession::Archive(workset.clone()))))
        .unwrap();
    assert_eq!(cx.read(mine), 0);
}

#[gpui::test]
fn chat_checkouts_sync_when_session_scope_updates(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let ws = cx.update(|cx| Workspace::get(cx).id().unwrap().to_string());
    let api = RepoInfo {
        path: f.repo.clone(),
        name: "api".into(),
        folder: f.dir.path().display().to_string(),
        worktree_of: None,
        read_only: false,
        held: false,
    };
    let web = RepoInfo {
        path: f.dir.path().join("web").display().to_string(),
        name: "web".into(),
        folder: f.dir.path().display().to_string(),
        worktree_of: None,
        read_only: false,
        held: false,
    };
    let chat = cx.update(|cx| {
        crate::chat::local(
            ws,
            detached_core::sessions::MAIN.into(),
            f.repo.clone(),
            0,
            vec![api.clone()],
            cx,
        )
    });
    let session = open_spec(f.spec(Kind::Chat), None, cx);
    chat.update(cx, |c, cx| c.attach_worker(session.clone(), cx));
    session.update(cx, |s, cx| s.scope(vec![api.clone(), web.clone()], cx));
    cx.run_until_parked();
    assert_eq!(
        chat.read_with(cx, |c, _| c.checkouts.clone()),
        vec![api, web]
    );
}

#[cfg(unix)]
#[gpui::test]
fn a_mirrored_turn_carries_its_start_time(cx: &mut TestAppContext) {
    use crate::chat::{self, State as ChatState};
    use crate::remote::{LinkState, Remote};

    let _client = crate::boot(cx);
    let mut host = cx.new_app();
    let f = boot_fake(&mut host, Fake::Claude);
    f.list(&mut host);
    let ws = host.read(|cx| Workspace::get(cx).id().unwrap().to_owned());
    let local = host.update(|cx| {
        chat::local(
            ws.clone(),
            sessions::MAIN.into(),
            f.repo.clone(),
            0,
            vec![],
            cx,
        )
    });

    let remote =
        host.read(|server| cx.update(|cx| Remote::loopback("home".into(), ws.clone(), server, cx)));
    wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    let scope = cx.read(|cx| remote.read(cx).scope().id().clone());

    local
        .update(&mut host, |c, cx| {
            c.set(Setting::Mode(Mode::Ask.as_str().into()), cx)
        })
        .unwrap();
    let input = json!({"command": "echo hi"});
    assert!(local.update(&mut host, |c, cx| c.send(format!("ask Bash {input}"), cx)));
    wait_until(&mut host, |cx| {
        local.read(cx).state(cx) == ChatState::Waiting
            && local
                .read(cx)
                .current()
                .is_some_and(|s| s.read(cx).turn_began_ms().is_some())
    });
    let began = host.read(|cx| {
        local
            .read(cx)
            .current()
            .unwrap()
            .read(cx)
            .turn_began_ms()
            .unwrap()
    });
    assert!(began > 0);
    wait_until(cx, |cx| {
        chat::find(&scope, sessions::MAIN, &f.repo, 0, cx)
            .and_then(|c| c.read(cx).current().cloned())
            .and_then(|s| s.read(cx).turn_began_ms())
            == Some(began)
    });

    let run = host.read(|cx| local.read(cx).current().unwrap().clone());
    run.update(&mut host, |s, cx| {
        let ask = s.replies.keys().next().unwrap().clone();
        s.answer(&ask, Answer::Once, cx).unwrap();
    });
    wait_until(&mut host, |cx| local.read(cx).state(cx) == ChatState::Done);
    wait_until(cx, |cx| {
        chat::find(&scope, sessions::MAIN, &f.repo, 0, cx)
            .and_then(|c| c.read(cx).current().cloned())
            .is_some_and(|s| s.read(cx).turn_began_ms().is_none())
    });
}

#[cfg(unix)]
#[gpui::test]
fn turn_snapshot_skips_a_checkout_removed_during_the_turn_without_error(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", cx);
    chat.update(cx, |s, cx| s.prompt("wait removed; say done".into(), cx));
    wait_until(cx, |cx| {
        let s = chat.read(cx);
        s.state == State::Running && s.turn.is_some()
    });
    std::fs::remove_dir_all(&checkout).unwrap();
    std::fs::write(f.dir.path().join("claude-config/removed"), "").unwrap();
    wait_until(cx, |cx| {
        matches!(chat.read(cx).state, State::Idle | State::Ended(_))
    });
    assert!(!Path::new(&checkout).exists());
    let errors: Vec<_> = chat.read_with(cx, |s, _| {
        s.items
            .iter()
            .filter_map(|i| match i {
                Item::Error(t) => Some(t.clone()),
                _ => None,
            })
            .collect()
    });
    assert!(errors.is_empty(), "unexpected snapshot errors: {errors:?}");
}

#[cfg(unix)]
#[gpui::test]
fn finish_session_action_refuses_dirty_and_removes_clean_worktree_and_archives(
    cx: &mut TestAppContext,
) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", cx);
    let (ws, id) = chat.read_with(cx, |s, _| s.who.workset.clone().unwrap());
    chat.update(cx, |s, cx| {
        s.set(Setting::Mode(Mode::Auto.as_str().into())).unwrap();
        cx.notify();
    });

    std::fs::write(Path::new(&checkout).join("wip.txt"), "uncommitted").unwrap();
    let act = json!({"action": "finish_session", "args": {}});
    let refused = turn(&chat, &act_prompt(&act), cx);
    assert!(refused.contains("uncommitted"), "{refused}");
    assert!(Path::new(&checkout).exists());
    assert!(sessions::get(&f.core, &ws, &id).unwrap().archived.is_none());

    std::fs::remove_file(Path::new(&checkout).join("wip.txt")).unwrap();
    chat.update(cx, |s, cx| s.prompt(act_prompt(&act), cx));
    wait_until(cx, |cx| matches!(chat.read(cx).state, State::Ended(_)));
    assert!(!Path::new(&checkout).exists());
    assert!(sessions::get(&f.core, &ws, &id).unwrap().archived.is_some());
    chat.read_with(cx, |s, _| {
        assert!(
            !s.items.iter().any(|i| matches!(i, Item::Error(_))),
            "unexpected error: {:?}",
            s.items
        );
        assert!(
            !s.items
                .iter()
                .any(|i| matches!(i, Item::Note(t) if t.contains("checkouts or agent settings"))),
            "unexpected trust note: {:?}",
            s.items
        );
    });
}

#[cfg(unix)]
#[gpui::test]
fn finish_session_force_asks_user_before_discarding_uncommitted_work(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", cx);
    let (ws, id) = chat.read_with(cx, |s, _| s.who.workset.clone().unwrap());
    chat.update(cx, |s, cx| {
        s.set(Setting::Mode(Mode::Full.as_str().into())).unwrap();
        cx.notify();
    });
    std::fs::write(Path::new(&checkout).join("wip.txt"), "discard me").unwrap();
    let forced = json!({"action": "finish_session", "args": {"force": true}});
    chat.update(cx, |s, cx| s.prompt(act_prompt(&forced), cx));
    wait_until(cx, |cx| !chat.read(cx).replies.is_empty());
    assert!(Path::new(&checkout).exists());
    chat.update(cx, |s, cx| {
        let ask = s.replies.keys().next().unwrap().clone();
        s.answer(&ask, Answer::Once, cx).unwrap();
    });
    wait_until(cx, |cx| matches!(chat.read(cx).state, State::Ended(_)));
    assert!(!Path::new(&checkout).exists());
    assert!(sessions::get(&f.core, &ws, &id).unwrap().archived.is_some());
}

#[cfg(unix)]
#[gpui::test]
fn finish_session_stops_what_goes_on_in_the_mission_unless_a_command_holds_it(
    cx: &mut TestAppContext,
) {
    use detached_core::processes::{self, Definition};

    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", cx);
    let (ws, id) = chat.read_with(cx, |s, _| s.who.workset.clone().unwrap());
    let def = Definition {
        name: "dev".into(),
        command: "sleep 60".into(),
        ..Default::default()
    };
    processes::save(&f.core, Path::new(&f.repo), &def).unwrap();
    let started = cx.update(|cx| crate::proc::start(cx, &checkout, "dev", false));
    cx.foreground_executor().block_test(started).unwrap();
    let runs = |cx: &App| !crate::proc::running_local(cx).is_empty();
    wait_until(cx, runs);
    let root = sessions::chat_root(&f.core, &ws, &id).unwrap();
    let spec = Spec::new(f.provider, root.join("other").to_str().unwrap(), Kind::Chat);
    let other =
        cx.update(|cx| Session::open_in_workset(spec, None, vec![], (ws.clone(), id.clone()), cx));
    other.update(cx, |s, cx| s.prompt("stall".into(), cx));
    wait_until(cx, |cx| other.read(cx).turn_at().is_some());
    chat.update(cx, |s, _| {
        s.set(Setting::Mode(Mode::Auto.as_str().into())).unwrap()
    });

    let act = act_prompt(&json!({"action": "finish_session", "args": {}}));
    let hold = |by: fn(&[&str], &App) -> Option<String>, cx: &mut TestAppContext| {
        cx.update(|cx| crate::workset::register_shell_blocker(cx, by))
    };
    hold(|_, _| Some("vim".into()), cx);
    let refused = turn(&chat, &format!("background server; {act}"), cx);
    assert!(refused.contains("vim is running"), "{refused}");
    assert!(cx.read(runs) && state(&other, cx) == State::Running);
    assert!(chat.read_with(cx, |s, _| !s.tasks.is_empty()));

    hold(|_, _| None, cx);
    chat.update(cx, |s, cx| s.prompt(act, cx));
    wait_until(cx, |cx| matches!(chat.read(cx).state, State::Ended(_)));
    assert!(!cx.read(runs));
    assert_eq!(state(&other, cx), State::Ended(End::Closed));
    assert!(!Path::new(&checkout).exists());
    assert!(sessions::get(&f.core, &ws, &id).unwrap().archived.is_some());
}

#[cfg(unix)]
#[gpui::test]
fn finishing_suppresses_trust_recheck_until_cleared(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    let s = open(&f, Kind::Chat, cx);
    s.update(cx, |s, cx| s.prompt("stall".into(), cx));
    wait_until(cx, |cx| s.read(cx).state == State::Running);
    s.update(cx, |s, cx| {
        s.set_finishing(true);
        let mut found = s.access.clone();
        found.trees.clear();
        s.recheck(Some(found), cx);
    });
    assert_eq!(state(&s, cx), State::Running);
    s.read_with(cx, |s, _| {
        assert!(s.ending.is_none());
        assert!(!s.items.iter().any(|i| matches!(i, Item::Note(_))));
    });
    s.update(cx, |s, cx| {
        s.set_finishing(false);
        let mut found = s.access.clone();
        found.trees.clear();
        s.recheck(Some(found), cx);
    });
    wait_until(cx, |cx| matches!(s.read(cx).state, State::Ended(_)));
    assert_eq!(state(&s, cx), State::Ended(End::Trust));
}

#[cfg(unix)]
#[gpui::test]
fn finish_session_blocks_on_own_background_task_even_when_unprojected(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = plan_chat(&f, "true", cx);
    let (ws, id) = chat.read_with(cx, |s, _| s.who.workset.clone().unwrap());
    chat.update(cx, |s, cx| {
        s.set(Setting::Mode(Mode::Auto.as_str().into())).unwrap();
        s.tasks.push(backend::Task {
            id: "bg-1".into(),
            description: "cargo test".into(),
        });
        cx.notify();
    });
    let act = json!({"action": "finish_session", "args": {}});
    let log = f.dir.path().join("claude-config/fake.log");
    let refused = |chat: &Entity<Session>, stops: usize, cx: &mut TestAppContext| {
        let from = chat.read_with(cx, |s, _| s.items.len());
        chat.update(cx, |s, cx| s.prompt(act_prompt(&act), cx));
        wait_until(cx, |_| {
            std::fs::read_to_string(&log).is_ok_and(|log| log.matches("stop_task").count() == stops)
        });
        // The agent knows no such task, so the wait for its end runs out.
        let limit = std::time::Duration::from_secs(30);
        cx.executor().advance_clock(limit);
        wait_until(cx, |cx| chat.read(cx).state != State::Running);
        said(chat, from, cx)
    };
    let said = refused(&chat, 1, cx);
    assert!(said.contains("background task"), "{said}");
    assert!(Path::new(&checkout).exists());

    // A session in a workspace not loaded in Workspace still checks blockers via plan.set.
    let other = detached_core::api::save_workspace(&f.core, "Other".into(), None).unwrap();
    f.core
        .add_folder(Some(other.clone()), f.repo.clone())
        .unwrap();
    let other_wt = f.dir.path().join("other-tree");
    detached_core::git::runner::out(
        &f.core.env(),
        Path::new(&f.repo),
        &[
            "worktree",
            "add",
            "-b",
            "other-tree",
            other_wt.to_str().unwrap(),
        ],
        detached_core::git::runner::Kind::Write,
    )
    .unwrap();
    let other_set = sessions::adopt(
        &f.core,
        &other,
        "Other session",
        &[other_wt.display().to_string()],
    )
    .unwrap();
    assert!(cx.read(|cx| {
        Workspace::get(cx)
            .sessions_in(&crate::calls::ScopeId::local(other.clone()))
            .is_empty()
    }));
    let root = sessions::chat_root(&f.core, &other, &other_set.id)
        .unwrap()
        .join("chat");
    let spec = Spec::new(f.provider, root.to_str().unwrap(), Kind::Chat);
    let other_chat = cx.update(|cx| {
        Session::open_in_workset(
            spec,
            None,
            vec![],
            (other.clone(), other_set.id.clone()),
            cx,
        )
    });
    wait_until(cx, |cx| other_chat.read(cx).state == State::Idle);
    other_chat.update(cx, |s, cx| {
        s.set(Setting::Mode(Mode::Auto.as_str().into())).unwrap();
        s.tasks.push(backend::Task {
            id: "bg-2".into(),
            description: "sleep".into(),
        });
        cx.notify();
    });
    let said = refused(&other_chat, 2, cx);
    assert!(said.contains("background task"), "{said}");
    assert!(other_wt.exists());
    assert!(
        sessions::get(&f.core, &other, &other_set.id)
            .unwrap()
            .archived
            .is_none()
    );
    assert!(sessions::get(&f.core, &ws, &id).unwrap().archived.is_none());
}

#[gpui::test]
fn a_lead_opens_with_the_second_opinion_of_the_settings(cx: &mut TestAppContext) {
    use detached_core::chat_settings::{Preset, SecondOpinion};

    let f = boot_fake(cx, Fake::Claude);
    Preset::save(&f.core, |p| p.second_opinion = SecondOpinion::Always).unwrap();
    let (chat, _) = resilience::conductor(&f, cx);
    chat.read_with(cx, |s, _| {
        assert_eq!(s.spec.second_opinion, SecondOpinion::Always);
    });
}

#[gpui::test]
fn workers_start_one_after_another_without_an_approval(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let (chat, checkout) = resilience::conductor(&f, cx);
    let worker = |cx: &mut TestAppContext| {
        let args = json!({"repo": checkout, "brief": "look around"});
        let work = act_prompt(&json!({"action": "work", "args": args}));
        turn_json(&chat, &work, cx)["worker"].clone()
    };
    let reported = |n: usize, cx: &mut TestAppContext| {
        wait_until(cx, |cx| {
            let id = chat.read(cx).id.clone().unwrap();
            let inbox = inbox::Messages::get(cx).inbox(&id);
            inbox.iter().filter(|m| m.report).count() == n && chat.read(cx).state == State::Idle
        })
    };
    let one = worker(cx);
    reported(1, cx);
    let two = worker(cx);
    assert!(two.is_string() && two != one, "{two}");
    reported(2, cx);
}

#[gpui::test]
fn archiving_session_during_turn_raises_no_activity_or_chat_errors(cx: &mut TestAppContext) {
    use detached_core::git::runner::{Kind as Git, out};

    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let (ws, scope) = cx.read(|cx| {
        let w = Workspace::get(cx);
        (w.id().unwrap().to_owned(), w.local_id().clone())
    });
    let wt_a = f.dir.path().join("api-a");
    out(
        &f.core.env(),
        Path::new(&f.repo),
        &[
            "worktree",
            "add",
            "-qb",
            "feat/archive-race",
            wt_a.to_str().unwrap(),
        ],
        Git::Write,
    )
    .unwrap();
    let checkout = detached_core::os::canonical(&wt_a)
        .unwrap()
        .display()
        .to_string();
    let set = sessions::adopt(
        &f.core,
        &ws,
        "Archive race",
        std::slice::from_ref(&checkout),
    )
    .unwrap();
    cx.update(|cx| {
        Workspace::global(cx).update(cx, |w, cx| w.session_saved(&ws, set.clone(), true, cx));
        crate::invalidate::watch(cx);
    });
    wait_until(cx, |cx| {
        crate::invalidate::watching(cx)
            && crate::repo::Repo::get_in(cx, &scope, &checkout)
                .is_some_and(|r| r.status().is_some())
    });
    cx.update(|cx| {
        crate::repo::Repo::update_in(cx, &scope, &checkout, |r, cx| r.load_branch_names(cx));
    });
    wait_until(cx, |cx| {
        crate::repo::Repo::get_in(cx, &scope, &checkout).is_some_and(|r| r.branch_names.is_some())
    });

    let cwd = sessions::chat_root(&f.core, &ws, &set.id)
        .unwrap()
        .join("conductor");
    let spec = Spec::new(f.provider, cwd.to_str().unwrap(), Kind::Chat);
    let chat = cx.update(|cx| {
        Session::open_in_workset(spec, None, vec![], (ws.clone(), set.id.clone()), cx)
    });
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    chat.update(cx, |s, cx| {
        s.set(Setting::Mode(Mode::Auto.as_str().into())).unwrap();
        cx.notify();
    });

    let act = json!({"action": "finish_session", "args": {}});
    chat.update(cx, |s, cx| s.prompt(act_prompt(&act), cx));
    wait_until(cx, |cx| matches!(chat.read(cx).state, State::Ended(_)));
    assert!(!Path::new(&checkout).exists());
    assert!(
        sessions::get(&f.core, &ws, &set.id)
            .unwrap()
            .archived
            .is_some()
    );

    // Simulate late watcher ref/status events arriving for the removed worktree before close.
    let before = cx.read(|cx| {
        crate::repo::Repo::get_in(cx, &scope, &checkout).map_or(0, |r| r.branches_finished())
    });
    let refresh = cx.update(|cx| {
        crate::invalidate::refs(cx, &scope, &checkout);
        crate::invalidate::status_in(cx, &scope, &checkout)
    });
    cx.foreground_executor().block_test(refresh);
    wait_until(cx, |cx| {
        !crate::invalidate::rescanning(cx)
            && crate::blocking::idle(cx)
            && crate::repo::Repo::get_in(cx, &scope, &checkout)
                .is_none_or(|r| r.branches_finished() > before && !r.branches_loading())
    });
    cx.run_until_parked();

    cx.read(|cx| {
        let activity = crate::activity::Activity::global(cx).read(cx);
        let errors: Vec<_> = activity
            .log
            .iter()
            .filter(|e| e.level == crate::activity::Level::Error)
            .map(|e| e.text.clone())
            .collect();
        assert!(errors.is_empty(), "unexpected Activity errors: {errors:?}");
        assert!(
            !chat
                .read(cx)
                .items
                .iter()
                .any(|i| matches!(i, Item::Error(_))),
            "unexpected chat errors: {:?}",
            chat.read(cx).items
        );
    });
}

#[gpui::test]
fn a_mission_asked_for_a_new_chat_gives_the_one_it_has(cx: &mut TestAppContext) {
    use crate::calls::{ChatAction, OpenChat, WriteOutcome};
    use crate::chat::{self, State as ChatState};

    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let scope = cx.read(|cx| Scope::local(Workspace::get(cx).id().unwrap().to_owned()));
    let executor = cx.foreground_executor().clone();
    let open = |open: OpenChat, cx: &mut TestAppContext| {
        executor
            .block_test(cx.read(|cx| scope.open_chat(cx, open)))
            .unwrap()
    };
    let mission = open(OpenChat::Mission, cx);
    let new = || OpenChat::New {
        workset: mission.workset.clone(),
        repo: None,
        prompt: None,
    };
    let count = |cx: &App| chat::all(scope.id(), cx).count();
    assert_eq!(open(new(), cx).id, mission.id);
    assert_eq!(cx.read(count), 1);

    let say = ChatAction::Prompt {
        receipt: "first".into(),
        prompt: "say hello".into(),
        waits: false,
    };
    let done = cx.read(|cx| scope.chat_action(cx, mission.id.clone(), say));
    assert!(matches!(
        executor.block_test(done),
        WriteOutcome::Confirmed(())
    ));
    let chat = cx.read(|cx| chat::by_id(scope.id(), &mission.id, cx).unwrap());
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Done);
    let said = cx.read(|cx| chat.read(cx).conversation(cx).map(String::from));
    assert!(said.is_some());
    let placed = |cx: &App| chat::placed(&scope.id().workspace, &mission.workset, cx).len();
    wait_until(cx, |cx| placed(cx) == 1);
    cx.update(|cx| chat::close(&chat, cx));
    assert_eq!(cx.read(count), 0);

    let back = open(new(), cx);
    assert_eq!(cx.read(count), 1);
    let chat = cx.read(|cx| chat::by_id(scope.id(), &back.id, cx).unwrap());
    let shows = said.unwrap();
    assert!(cx.read(|cx| chat.read(cx).shows(&shows, cx)));
}

#[gpui::test]
fn a_tab_left_without_its_chat_opens_it_again_unless_it_has_ended_or_lost_its_folder(
    cx: &mut TestAppContext,
) {
    use crate::calls::{ChatAction, OpenChat, TabChat, WriteOutcome};
    use crate::chat::{self, State as ChatState};

    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let scope = cx.read(|cx| Scope::local(Workspace::get(cx).id().unwrap().to_owned()));
    let executor = cx.foreground_executor().clone();
    let mission = executor
        .block_test(cx.read(|cx| scope.open_chat(cx, OpenChat::Mission)))
        .unwrap();
    let chat = cx.read(|cx| chat::by_id(scope.id(), &mission.id, cx).unwrap());
    let (repo, n) = cx.read(|cx| (chat.read(cx).repo.clone(), chat.read(cx).number));
    let tab = |cx: &mut TestAppContext| {
        let (workset, repo) = (mission.workset.clone(), repo.clone());
        let opened = cx.read(|cx| scope.open_tab(cx, workset, repo, n));
        cx.run_until_parked();
        let TabChat::Open(opened) = executor.block_test(opened).unwrap() else {
            return None;
        };
        cx.read(|cx| chat::by_id(scope.id(), &opened.id, cx))
    };
    assert_eq!(tab(cx), Some(chat.clone()));

    let say = ChatAction::Prompt {
        receipt: "first".into(),
        prompt: "say hello".into(),
        waits: false,
    };
    let done = cx.read(|cx| scope.chat_action(cx, mission.id.clone(), say));
    assert!(matches!(
        executor.block_test(done),
        WriteOutcome::Confirmed(())
    ));
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Done);
    let said = cx.read(|cx| chat.read(cx).conversation(cx).map(String::from));
    let said = said.unwrap();
    let placed = |cx: &App| chat::placed(&scope.id().workspace, &mission.workset, cx).len();
    wait_until(cx, |cx| placed(cx) == 1);
    cx.update(|cx| chat::close(&chat, cx));

    let back = tab(cx).unwrap();
    cx.read(|cx| {
        assert_eq!(
            (back.read(cx).repo.as_str(), back.read(cx).number),
            (repo.as_str(), n)
        );
        assert!(back.read(cx).shows(&said, cx));
    });

    cx.update(|cx| chat::close(&back, cx));
    let away = format!("{repo}-away");
    wait_until(cx, |_| std::fs::rename(&repo, &away).is_ok());
    let gone = cx.read(|cx| scope.open_tab(cx, mission.workset.clone(), repo.clone(), n));
    cx.run_until_parked();
    let gone = executor.block_test(gone);
    assert!(matches!(gone, Ok(TabChat::Gone(past)) if past.id == said));
    wait_until(cx, |cx| placed(cx) == 0);
    std::fs::rename(&away, &repo).unwrap();
    assert_eq!(tab(cx), None);
}

#[gpui::test]
fn work_that_cannot_begin_leaves_no_mission(cx: &mut TestAppContext) {
    use crate::calls::{OpenChat, Start};

    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let ws = cx.read(|cx| Workspace::get(cx).id().unwrap().to_owned());
    let scope = Scope::local(ws.clone());
    let missions = || sessions::list(&f.core, &ws).unwrap().sets.len();
    let before = missions();
    let start = Start {
        begin: sessions::Beginning {
            repos: vec![f.repo.clone()],
            branch: None,
            name: "Look around".into(),
            bases: Default::default(),
        },
        provider: f.provider.id.into(),
        model: None,
        effort: None,
        prompt: "  ".into(),
        receipt: None,
    };
    let begun = cx.read(|cx| scope.open_chat(cx, OpenChat::Start(Box::new(start))));
    let refused = cx.foreground_executor().clone().block_test(begun);
    let why = refused.err().unwrap().to_string();
    assert!(why.contains("Write a prompt"), "{why}");
    assert_eq!(missions(), before);
}

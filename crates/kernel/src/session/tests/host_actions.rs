//! Main-folder workspace chats, knowledge, and forge host actions.

use super::*;

#[gpui::test]
fn main_folder_chat_lists_repos_snapshots_touched_repos_and_skips_non_repo_folders(
    cx: &mut TestAppContext,
) {
    use detached_core::git::runner::{Kind as Git, out};

    let f = boot_fake(cx, Fake::Claude);
    let root = f.dir.path().join("work");
    let api = root.join("api");
    let web = root.join("web");
    for dir in [&api, &web] {
        std::fs::create_dir_all(dir).unwrap();
        out(&f.core.env(), dir, &["init", "-q"], Git::Write).unwrap();
        out(
            &f.core.env(),
            dir,
            &["config", "user.email", "test@example.com"],
            Git::Write,
        )
        .unwrap();
        out(
            &f.core.env(),
            dir,
            &["config", "user.name", "Test"],
            Git::Write,
        )
        .unwrap();
        std::fs::write(dir.join("README.md"), "base\n").unwrap();
        out(&f.core.env(), dir, &["add", "-A"], Git::Write).unwrap();
        out(&f.core.env(), dir, &["commit", "-qm", "init"], Git::Write).unwrap();
    }
    let ws = f.core.save_workspace("Work".into(), None).unwrap();
    f.core
        .add_folder(Some(ws.clone()), root.display().to_string())
        .unwrap();
    cx.read(Workspace::global)
        .update(cx, |w, cx| w.switch(ws.clone(), cx));
    wait_until(cx, |cx| {
        Workspace::get(cx).id() == Some(ws.as_str())
            && Workspace::get(cx).session_repos().len() == 2
    });
    let repos = cx.read(|cx| Workspace::get(cx).session_repos().to_vec());
    let root_str = root.display().to_string();
    let api_str = api.display().to_string();
    let web_str = web.display().to_string();

    let mut spec = Spec::new(&CLAUDE, &root_str, Kind::Chat);
    spec.session_repos = repos
        .iter()
        .map(|r| (r.name.clone(), r.path.clone()))
        .collect();
    let s = cx.update(|cx| {
        Session::open_in_workset(
            spec,
            None,
            repos.clone(),
            (ws.clone(), sessions::MAIN.into()),
            cx,
        )
    });
    wait_until(cx, |cx| s.read(cx).state == State::Idle);

    // System prompt names all session repos and snapshots cover only touched repos.
    turn(&s, "argv;write api/note.txt touched;say done", cx);
    let change_id = s.read_with(cx, |s, _| {
        let text: String = s
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        let args: Vec<String> = serde_json::Deserializer::from_str(&text)
            .into_iter::<Vec<String>>()
            .next()
            .expect("argv json")
            .expect("valid argv json");
        assert!(
            args.iter().any(|a| a == "--append-system-prompt"),
            "{args:?}"
        );
        assert!(args.iter().any(|a| a.contains(&api_str)), "{args:?}");
        assert!(args.iter().any(|a| a.contains(&web_str)), "{args:?}");
        let changes: Vec<_> = s
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Changes { id, repo, .. } => Some((id.clone(), repo.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert_eq!(changes[0].1, api_str);
        changes[0].0.clone()
    });
    assert!(api.join("note.txt").is_file());
    let plan = s.update(cx, |s, cx| s.restore(&change_id, RestoreAction::Plan, cx));
    cx.foreground_executor().block_test(plan).unwrap();
    let preview = s.read_with(cx, |s, _| {
        s.items
            .iter()
            .find_map(|i| match i {
                Item::Changes {
                    id,
                    back: Back::Planned { id: plan_id, .. },
                    ..
                } if *id == change_id => Some(plan_id.clone()),
                _ => None,
            })
            .expect("restore preview")
    });
    let apply = s.update(cx, |s, cx| {
        s.restore(&change_id, RestoreAction::Confirm(preview), cx)
    });
    cx.foreground_executor().block_test(apply).unwrap();
    assert!(!api.join("note.txt").exists());

    // A non-repo folder with no git repos inside skips snapshots cleanly without errors.
    let plain = f.dir.path().join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let plain_spec = Spec::new(&CLAUDE, &plain.display().to_string(), Kind::Chat);
    let plain_session = cx.update(|cx| {
        Session::open_scoped_with_plugins(plain_spec, None, vec![], PluginFilter::default(), cx)
    });
    wait_until(cx, |cx| plain_session.read(cx).state == State::Idle);
    turn(&plain_session, "say ok", cx);
    plain_session.read_with(cx, |s, _| {
        assert!(
            !s.items.iter().any(|i| matches!(i, Item::Error(_))),
            "non-repo folder should skip snapshots cleanly: {:?}",
            s.items
        );
    });
}

#[gpui::test]
fn multi_folder_main_chat_covers_sibling_repos_and_explicit_repo_chat_stays_scoped(
    cx: &mut TestAppContext,
) {
    use crate::chat::{self, State as ChatState};
    use detached_core::git::runner::{Kind as Git, out};

    let f = boot_fake(cx, Fake::Claude);
    let dir_a = f.dir.path().join("folder-a");
    let dir_b = f.dir.path().join("folder-b");
    let api = dir_a.join("api");
    let web = dir_b.join("web");
    for dir in [&api, &web] {
        std::fs::create_dir_all(dir).unwrap();
        out(&f.core.env(), dir, &["init", "-q"], Git::Write).unwrap();
        out(
            &f.core.env(),
            dir,
            &["config", "user.email", "test@example.com"],
            Git::Write,
        )
        .unwrap();
        out(
            &f.core.env(),
            dir,
            &["config", "user.name", "Test"],
            Git::Write,
        )
        .unwrap();
        std::fs::write(dir.join("README.md"), "base\n").unwrap();
        out(&f.core.env(), dir, &["add", "-A"], Git::Write).unwrap();
        out(&f.core.env(), dir, &["commit", "-qm", "init"], Git::Write).unwrap();
    }
    let ws = f.core.save_workspace("Multi".into(), None).unwrap();
    f.core
        .add_folder(Some(ws.clone()), dir_a.display().to_string())
        .unwrap();
    f.core
        .add_folder(Some(ws.clone()), dir_b.display().to_string())
        .unwrap();
    cx.read(Workspace::global)
        .update(cx, |w, cx| w.switch(ws.clone(), cx));
    wait_until(cx, |cx| {
        Workspace::get(cx).id() == Some(ws.as_str())
            && Workspace::get(cx).session_repos().len() == 2
    });
    let repos = cx.read(|cx| Workspace::get(cx).session_repos().to_vec());
    let api_str = api.display().to_string();
    let web_str = web.display().to_string();

    // Session-level Main chat falls back to `api` as cwd, grants `web` via extra_dirs, and
    // snapshots + restores edits made in sibling repo `web`.
    let main_chat = cx.update(|cx| {
        let c = chat::local(
            ws.clone(),
            sessions::MAIN.into(),
            api_str.clone(),
            0,
            repos.clone(),
            cx,
        );
        c.update(cx, |c, _| c.all_repos = true);
        c
    });
    let note = web.join("note.txt");
    main_chat.update(cx, |c, cx| {
        c.send(
            format!("argv;write {} touched;say done", note.display()),
            cx,
        );
    });
    wait_until(cx, |cx| main_chat.read(cx).state(cx) == ChatState::Done);
    let run = main_chat.read_with(cx, |c, _| c.current().unwrap().clone());
    let change_id = run.read_with(cx, |s, cx| {
        assert_eq!(s.spec.extra_dirs, vec![web_str.clone()]);
        let scoped = s.repos(cx);
        assert!(scoped.contains(&api_str), "{scoped:?}");
        assert!(scoped.contains(&web_str), "{scoped:?}");
        let text: String = s
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        let args: Vec<String> = serde_json::Deserializer::from_str(&text)
            .into_iter::<Vec<String>>()
            .next()
            .expect("argv json")
            .expect("valid argv json");
        assert!(
            args.windows(2)
                .any(|w| w[0] == "--add-dir" && w[1] == web_str),
            "{args:?}"
        );
        assert!(args.iter().any(|a| a.contains(&api_str)), "{args:?}");
        assert!(args.iter().any(|a| a.contains(&web_str)), "{args:?}");
        let changes: Vec<_> = s
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Changes { id, repo, .. } => Some((id.clone(), repo.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert_eq!(changes[0].1, web_str);
        changes[0].0.clone()
    });
    assert!(note.is_file());
    let plan = run.update(cx, |s, cx| s.restore(&change_id, RestoreAction::Plan, cx));
    cx.foreground_executor().block_test(plan).unwrap();
    let preview = run.read_with(cx, |s, _| {
        s.items
            .iter()
            .find_map(|i| match i {
                Item::Changes {
                    id,
                    back: Back::Planned { id: plan_id, .. },
                    ..
                } if *id == change_id => Some(plan_id.clone()),
                _ => None,
            })
            .expect("restore preview")
    });
    let apply = run.update(cx, |s, cx| {
        s.restore(&change_id, RestoreAction::Confirm(preview), cx)
    });
    cx.foreground_executor().block_test(apply).unwrap();
    assert!(!note.exists());

    // Explicit single-repo chat in Main stays scoped to its chosen checkout.
    let single_chat = cx.update(|cx| {
        chat::local(
            ws.clone(),
            sessions::MAIN.into(),
            web_str.clone(),
            0,
            repos,
            cx,
        )
    });
    single_chat.update(cx, |c, cx| {
        c.send("argv;say done", cx);
    });
    wait_until(cx, |cx| single_chat.read(cx).state(cx) == ChatState::Done);
    let single_run = single_chat.read_with(cx, |c, _| c.current().unwrap().clone());
    single_run.read_with(cx, |s, cx| {
        assert!(s.spec.session_repos.is_empty());
        assert!(s.spec.extra_dirs.is_empty());
        assert_eq!(s.repos(cx), vec![web_str.clone()]);
        let text: String = s
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        let args: Vec<String> = serde_json::Deserializer::from_str(&text)
            .into_iter::<Vec<String>>()
            .next()
            .expect("argv json")
            .expect("valid argv json");
        assert!(
            !args.iter().any(|a| a.contains("Session repositories")),
            "{args:?}"
        );
        assert!(!args.iter().any(|a| a.contains(&api_str)), "{args:?}");
    });
}

#[gpui::test]
fn chat_uses_active_workspace_knowledge_and_refuses_read_only_repo(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let docs = f.dir.path().join("docs");
    std::fs::create_dir_all(&docs).unwrap();
    let status = std::process::Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(&docs)
        .status()
        .unwrap();
    assert!(status.success());
    let docs_str = docs.display().to_string();

    // Workspace A has `f.repo` alone; Workspace B has `f.repo` + read-only `docs`.
    let core = cx.read(|cx| crate::core(cx).clone());
    let ws_b = core.save_workspace("Second".into(), None).unwrap();
    core.add_folder(Some(ws_b.clone()), f.repo.clone()).unwrap();
    detached_core::knowledge::add_folder(&core, Some(ws_b.clone()), docs_str.clone(), true)
        .unwrap();

    // Switch active workspace to B and open a chat on `f.repo`: must receive B's knowledge root.
    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(ws_b.clone(), cx)));
    wait_until(cx, |cx| {
        Workspace::get(cx).id() == Some(ws_b.as_str()) && Workspace::get(cx).repos().len() == 2
    });
    let session = open_spec(f.spec(Kind::Chat), None, cx);
    session.update(cx, |s, cx| s.prompt("argv".into(), cx));
    wait_until(cx, |cx| {
        session.read(cx).state == State::Idle
            && session
                .read(cx)
                .items
                .iter()
                .any(|i| matches!(i, Item::Text(t) if t.contains("--add-dir")))
    });
    let argv: String = session.read_with(cx, |s, _| {
        s.items
            .iter()
            .filter_map(|i| match i {
                Item::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect()
    });
    let args: Vec<String> = serde_json::from_str(&argv).unwrap();
    assert!(
        args.windows(2)
            .any(|w| w[0] == "--add-dir" && w[1] == docs_str),
        "{args:?}"
    );
    drop(session);

    // Opening a chat directly on the read-only repo fails with a read-only error.
    let ro = cx.update(|cx| Session::open(Spec::new(&CLAUDE, &docs_str, Kind::Chat), None, cx));
    wait_until(cx, |cx| matches!(ro.read(cx).state, State::Ended(_)));
    let State::Ended(End::Failed(why)) = state(&ro, cx) else {
        panic!("expected read-only failure, got {:?}", state(&ro, cx));
    };
    assert!(why.contains("read-only"), "{why}");
}

#[gpui::test]
fn forge_ops_run_against_the_fake_and_merge_waits_even_in_full_mode(cx: &mut TestAppContext) {
    use detached_core::types::{AccountInput, MrAction, Provider};
    use detached_forge_fake::{
        Forge, Issue as FakeIssue, Job as FakeJob, Kind as ForgeKind, Mr, MrState,
        Pipeline as FakePipeline, Project, Seed, Status as FakeStatus,
    };

    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let forge = Forge::start().unwrap();
    let repo = Path::new(&f.repo);
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(repo)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {:?}", out);
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let head = git(&["rev-parse", "HEAD"]);
    git(&[
        "remote",
        "add",
        "origin",
        &format!("{}/group/app.git", forge.gitlab()),
    ]);
    git(&["checkout", "-q", "-b", "feature"]);

    forge.reset(Seed {
        user: "tester".into(),
        projects: vec![Project {
            forge: ForgeKind::Gitlab,
            path: "group/app".into(),
            default_branch: "main".into(),
            mrs: vec![Mr {
                number: 1,
                title: "Fix review".into(),
                description: "Body".into(),
                author: "tester".into(),
                state: MrState::Open,
                draft: false,
                source_branch: "feature".into(),
                target_branch: "main".into(),
                base_sha: head.clone(),
                head_sha: head.clone(),
                source: None,
            }],
            pipelines: vec![FakePipeline {
                id: 30,
                r#ref: "feature".into(),
                sha: head.clone(),
                status: FakeStatus::Failed,
                jobs: vec![FakeJob {
                    id: 31,
                    name: "test".into(),
                    stage: "test".into(),
                    status: FakeStatus::Failed,
                    log: "boom\n".into(),
                    downstream: false,
                }],
                source: Some("push".into()),
            }],
            issues: vec![FakeIssue {
                number: 4,
                title: "Bug".into(),
                description: "Desc".into(),
                author: "ann".into(),
                comments: vec![],
            }],
            git: None,
        }],
    });
    api::save_account(
        &f.core,
        AccountInput {
            id: None,
            provider: Provider::GitlabSelfHosted,
            base_url: forge.gitlab(),
            username: "tester".into(),
            label: "GitLab".into(),
            token: Some("gitlab-token".into()),
        },
    )
    .unwrap();
    api::mr_action(
        &f.core,
        &f.repo,
        1,
        &MrAction::LineComment {
            body: "Please handle nil".into(),
            path: "a.rs".into(),
            old_path: "a.rs".into(),
            old_line: None,
            new_line: Some(1),
            base_sha: head.clone(),
            start_sha: head.clone(),
            head_sha: head.clone(),
        },
    )
    .unwrap();
    let thread_id = api::mr_threads(&f.core, &f.repo, 1).unwrap()[0].id.clone();

    let mut spec = f.spec(Kind::Chat);
    spec.mode = Mode::Full.as_str().into();
    let chat = open_spec(spec, None, cx);

    let act = |args: serde_json::Value| format!("act {}", json!({"action": "forge", "args": args}));

    // open_mr refuses clearly when the branch has not been pushed yet.
    let unpushed = turn(&chat, &act(json!({"op": "open_mr", "title": "New MR"})), cx);
    assert!(unpushed.contains("not pushed"), "{unpushed}");

    // Normal ops run automatically in Full mode: reply, resolve, retry_job, issue comment.
    let replied = turn(
        &chat,
        &act(json!({"op": "reply", "mr": 1, "thread": thread_id, "body": "Handled nil."})),
        cx,
    );
    assert!(replied.contains("\"ok\":true"), "{replied}");
    let resolved = turn(
        &chat,
        &act(json!({"op": "resolve", "mr": 1, "thread": thread_id})),
        cx,
    );
    assert!(resolved.contains("\"resolved\":true"), "{resolved}");
    let retried = turn(
        &chat,
        &act(json!({"op": "retry_job", "job": 31, "pipeline": 30})),
        cx,
    );
    assert!(retried.contains("\"job\":31"), "{retried}");
    let commented = turn(
        &chat,
        &act(json!({"op": "comment", "issue": 4, "body": "Fixed in !1"})),
        cx,
    );
    assert!(commented.contains("\"issue\":4"), "{commented}");

    let writes = forge.writes();
    assert!(writes.iter().any(
        |w| w.path.ends_with(&format!("/discussions/{thread_id}/notes"))
            && w.body["body"] == "Handled nil."
    ));
    assert!(
        writes
            .iter()
            .any(|w| w.path.ends_with(&format!("/discussions/{thread_id}"))
                && w.body["resolved"] == true)
    );
    assert!(writes.iter().any(|w| w.path.ends_with("/jobs/31/retry")));
    assert!(
        writes
            .iter()
            .any(|w| w.path.ends_with("/issues/4/notes") && w.body["body"] == "Fixed in !1")
    );

    // merge MUST wait for owner confirmation even in Full mode.
    let from = chat.read_with(cx, |s, _| s.items.len());
    chat.update(cx, |s, cx| {
        s.prompt(act(json!({"op": "merge", "mr": 1})), cx)
    });
    wait_until(cx, |cx| {
        !chat.read(cx).replies.is_empty() || chat.read(cx).state == State::Idle
    });
    let ask_id = chat.read_with(cx, |s, _| {
        let (id, _) = s
            .replies
            .iter()
            .next()
            .expect("merge must wait for confirmation even in Full mode");
        assert!(s.items[from..].iter().any(|item| matches!(
            item,
            Item::Ask { id: card, tool, answer: Answer::Waiting, .. }
                if card == id
                    && tool.kind.as_deref() == Some(crate::forge::ACT_KIND)
                    && tool.input.as_ref().unwrap()["op"] == "merge"
                    && tool.input.as_ref().unwrap()["delete_source_branch"] == false
        )));
        id.clone()
    });
    assert!(
        !forge.writes().iter().any(|w| w.path.ends_with("/merge")),
        "must not merge before owner allows"
    );
    chat.update(cx, |s, cx| s.answer(&ask_id, Answer::Once, cx))
        .unwrap();
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    let merge_write = forge
        .writes()
        .into_iter()
        .find(|w| w.path.ends_with("/merge_requests/1/merge"))
        .expect("merge recorded");
    assert_eq!(merge_write.body["should_remove_source_branch"], false);
    assert_eq!(merge_write.body["squash"], false);
}

#[gpui::test]
fn host_tools_hides_forge_from_workers_and_draft_chats(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = open(&f, Kind::Chat, cx);
    let me = chat.downgrade();
    let (tx, _rx) = mpsc::unbounded();
    let has_forge = |who: Identity| {
        let tools = super::host_tools(who, me.clone(), tx.clone(), None, None);
        let listed = tools(json!({"id": 1, "method": "tools/list"}))["result"]["tools"].clone();
        listed
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "detached_act")
            .is_some_and(|t| {
                t["inputSchema"]["properties"]["action"]["enum"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|a| a == "forge")
            })
    };
    assert!(has_forge(Identity::of(Kind::Chat, &f.repo)));
    assert!(!has_forge(Identity::fix()));
    assert!(!has_forge(Identity::of(Kind::Draft, &f.repo)));
    assert!(!has_forge(Identity::subject(&f.repo, None)));
}

#[gpui::test]
fn host_tools_advertises_only_actions_the_identity_can_run(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    let chat = open(&f, Kind::Chat, cx);
    let me = chat.downgrade();
    let (tx, _rx) = mpsc::unbounded();
    let mut session = Identity::of(Kind::Chat, &f.repo);
    session.workset = Some(("ws".into(), "s".into()));
    session.can = &[
        "proc",
        "define",
        "env",
        "gate",
        "send",
        "watch",
        "council",
        "assemble",
        "work",
        "answer",
        "finish_session",
        "title",
        "jira",
        "tracker",
        "forge",
    ];
    let mut mission = session.clone();
    mission.can = &[
        "proc",
        "define",
        "env",
        "gate",
        "send",
        "watch",
        "council",
        "assemble",
        "work",
        "answer",
        "track",
        "name",
        "finish",
        "finish_session",
        "title",
        "jira",
        "tracker",
        "forge",
    ];
    let mut step = Identity::fix();
    step.can = &["proc", "report_step", "ask_lead"];
    let scope = crate::host::Scope {
        run: "r1".into(),
        participant: "p1".into(),
        finding: None,
    };
    let cases = [
        ("chat", Identity::of(Kind::Chat, &f.repo)),
        ("session", session),
        ("mission", mission),
        ("worker", Identity::fix()),
        ("step", step),
        ("draft", Identity::of(Kind::Draft, &f.repo)),
        ("subject", Identity::subject(&f.repo, None)),
        (
            "finder",
            Identity::participant(&f.repo, scope, &["report_finding", "done"]),
        ),
    ];
    for (name, who) in cases {
        let (can, has_workset) = (who.can, who.workset.is_some());
        let tools = super::host_tools(who, me.clone(), tx.clone(), None, None);
        let listed = tools(json!({"id": 1, "method": "tools/list"}))["result"]["tools"].clone();
        let act = listed
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "detached_act");
        if can.is_empty() {
            assert!(
                act.is_none(),
                "{name} has no actions but advertised {act:?}"
            );
            continue;
        }
        let act = act.unwrap_or_else(|| panic!("{name} missing detached_act"));
        let actions: Vec<&str> = act["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap())
            .collect();
        let schemas = act["inputSchema"]["properties"]["args"]["anyOf"]
            .as_array()
            .unwrap();
        assert_eq!(
            schemas.len(),
            actions.len(),
            "{name} schema/action mismatch"
        );
        for a in &actions {
            assert!(
                can.contains(a),
                "{name} advertised forbidden {a:?} ({can:?})"
            );
            assert!(*a != "assemble" || has_workset, "{name} lacks workset");
        }
        let desc = act["description"].as_str().unwrap();
        assert_eq!(
            desc.contains("`assemble`"),
            actions.contains(&"assemble"),
            "{name}: {desc}"
        );
        assert!(
            can.contains(&"report_finding") || !desc.contains("Council reports"),
            "{name}: {desc}"
        );
        match name {
            "chat" => assert!(actions.contains(&"forge") && !actions.contains(&"assemble")),
            "session" => assert!(actions.contains(&"assemble") && actions.contains(&"work")),
            "mission" => {
                assert!(
                    actions.contains(&"assemble")
                        && actions.contains(&"track")
                        && !actions.contains(&"work")
                );
            }
            "finder" => assert_eq!(actions, vec!["report_finding", "done"]),
            _ => {}
        }
    }
}

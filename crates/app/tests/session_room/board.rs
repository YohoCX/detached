//! Conductor board, session rail, and council-isolation tests for the session room.

use super::*;

#[gpui_kit::test]
fn conductor_board_keys_mod7_planned_done_cap_and_narrow_stacking(cx: &mut TestAppContext) {
    use detached_app::chat::board::{self, Lane};
    use detached_core::adapters::{self, CouncilStart};
    use detached_core::chat_settings::Preset;
    use kernel::workset::{self, MissionStage};

    let mut session = String::new();
    let mut api = String::new();
    let mut web = String::new();
    let app = &mut open_app_with(cx, |sb| {
        api = worktree(sb, "api", "topic").display().to_string();
        web = worktree(sb, "web", "topic").display().to_string();
        let api_repo = detached_core::os::canonical(&sb.path("repos/api")).unwrap();
        let web_repo = detached_core::os::canonical(&sb.path("repos/web")).unwrap();
        let ws = &sb.state.get_settings().workspaces[0].id;
        session = sessions::adopt(&sb.state, ws, "Board mission", &[api.clone(), web.clone()])
            .unwrap()
            .id;
        claude(sb, &detached_core::testutil::claude::fake());
        sb.state
            .change_block(adapters::BLOCK, |cfg: &mut adapters::Config| {
                cfg.council = CouncilStart::Free
            })
            .unwrap();
        Preset::save(&sb.state, |p| p.choices("claude").mode = Some("ask".into())).unwrap();
        detached_core::council::marks::mark_repo(&sb.state, api_repo.to_str().unwrap()).unwrap();
        detached_core::council::marks::mark_repo(&sb.state, web_repo.to_str().unwrap()).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session}")));
    let scope = app.workspace(|w, _| w.scope().id().clone());

    let planned =
        serde_json::json!({"action":"work","args":{"repo":web,"brief":"Planned migration"}});
    let working = serde_json::json!({"action":"work","args":{"repo":api,"brief":"fake: wait board-work; say Done"}});
    let waiting = serde_json::json!({"action":"work","args":{"repo":web,"brief":"fake: question"}});
    approve_mission_fixture(app, &[planned, working.clone(), waiting.clone()]);
    app.update(|_, cx| {
        let scope_handle = kernel::workspace::Workspace::get(cx).scope().clone();
        workset::mission(cx, scope_handle, &session).update(cx, |r, cx| r.refresh(cx));
    });

    wait_until(app, |app| {
        app.update(|_, cx| {
            workset::mission_view(cx, &scope, &session)
                .is_some_and(|m| matches!(m.stage, MissionStage::Approved(_)))
        })
    });
    wait_until(app, |app| app.find("room.board.card.planned:0").is_some());
    assert_eq!(label(app, "room.mission.stage").as_deref(), Some("r1 ✓"));
    assert_eq!(
        app.find("room.details.toggle").and_then(|e| e.expanded()),
        Some(false)
    );

    // Dispatch a working worker and a waiting worker from the conductor chat.
    app.click("room.prompt.input");
    app.input(&format!(
        "act {}",
        working.to_string().replace(';', r"\u003b")
    ));
    app.click("room.prompt.send");
    let conductor_doc = app.workspace(|w, _| w.shown().cloned());
    let conductor_chat = app.update(|_, cx| match conductor_doc.as_ref() {
        Some(Doc::Chat { repo, n }) => chat::find(repo, *n, cx).unwrap(),
        other => panic!("expected conductor chat, got {other:?}"),
    });
    wait_until(app, |app| {
        app.update(|_, cx| {
            board::cards(&scope, &session, cx)
                .iter()
                .any(|c| c.lane == Lane::Working)
                && !conductor_chat.read(cx).busy(cx)
        })
    });
    let working_key = app.update(|_, cx| {
        board::cards(&scope, &session, cx)
            .into_iter()
            .find(|c| c.lane == Lane::Working)
            .unwrap()
            .key
    });
    let sent =
        app.update(|_, cx| conductor_chat.update(cx, |c, cx| c.send(format!("act {waiting}"), cx)));
    assert!(sent);
    wait_until(app, |app| {
        app.update(|_, cx| {
            board::cards(&scope, &session, cx)
                .iter()
                .any(|c| c.lane == Lane::NeedsYou && c.ask.as_deref() == Some("Which one?"))
        })
    });
    let waiting_key = app.update(|_, cx| {
        board::cards(&scope, &session, cx)
            .into_iter()
            .find(|c| c.lane == Lane::NeedsYou)
            .unwrap()
            .key
    });

    // Seed 9 Done reports (one with a very long id) to verify the 6-card cap, `o`, and >8 inbox count.
    let conv_id = app.update(|_, cx| {
        conductor_chat
            .read(cx)
            .conversation(cx)
            .unwrap()
            .to_string()
    });
    let long_worker = "z-done-worker-with-an-extremely-long-identifier-that-clamps-to-two-lines-inside-the-board-0123456789";
    for idx in 0..8 {
        let id = format!("a-done-{idx}");
        let body = format!("Report body {idx}");
        let task = app.update(|_, cx| kernel::inbox::report(cx, &id, &conv_id, body));
        app.foreground_executor().block_test(task).unwrap();
    }
    let long_task = app.update(|_, cx| {
        kernel::inbox::report(cx, long_worker, &conv_id, "Long worker report body".into())
    });
    app.foreground_executor().block_test(long_task).unwrap();

    // Mod+7 from the conductor chat opens the room and focuses the board.
    app.press("secondary-7");
    let working_id = SharedString::from(format!("room.board.card.{working_key}"));
    let waiting_id = SharedString::from(format!("room.board.card.{waiting_key}"));
    let long_id = SharedString::from(format!("room.board.card.{long_worker}"));
    wait_until(app, |app| {
        app.find("room.board").is_some()
            && app.find("room.board.card.planned:0").is_some()
            && app.find(working_id.clone()).is_some()
            && app.find(waiting_id.clone()).is_some()
            && app.find("room.board.done.more").is_some()
            && app.find("room.conductor.lastReport").is_some()
    });
    assert!(
        label(app, "room.conductor.counts").is_some_and(|l| l.contains("Inbox 9")),
        "inbox count reflects total messages before display cap: {:?}",
        label(app, "room.conductor.counts")
    );
    assert!(
        app.find(long_id.clone()).is_none(),
        "7th Done card is hidden until expanded"
    );

    // `o` expands Done to show all 7 cards.
    app.press("o");
    wait_until(app, |app| app.find(long_id.clone()).is_some());

    // Selected starts on the conductor's first card in Needs you; `a` opens Ask sheet for it.
    assert_eq!(
        app.find(waiting_id.clone()).and_then(|e| e.selected()),
        Some(true)
    );
    app.press("a");
    wait_until(app, |app| app.find("ask.sheet").is_some());
    app.press("escape");
    wait_until(app, |app| app.find("ask.sheet").is_none());

    // `l` moves right to Done; `j`/`k`/`g`/`G` move between Done cards; `Space` opens Quick Look.
    app.press("l");
    assert_eq!(
        app.find("room.board.card.a-done-0")
            .and_then(|e| e.selected()),
        Some(true)
    );
    app.press("j");
    assert_eq!(
        app.find("room.board.card.a-done-1")
            .and_then(|e| e.selected()),
        Some(true)
    );
    app.press("k");
    assert_eq!(
        app.find("room.board.card.a-done-0")
            .and_then(|e| e.selected()),
        Some(true)
    );
    app.press("shift-g");
    assert_eq!(
        app.find(long_id.clone()).and_then(|e| e.selected()),
        Some(true)
    );
    app.press("space");
    wait_until(app, |app| app.find("ql.peek").is_some());
    app.press("escape");
    wait_until(app, |app| app.find("ql.peek").is_none());
    app.press("g");
    assert_eq!(
        app.find("room.board.card.a-done-0")
            .and_then(|e| e.selected()),
        Some(true)
    );

    // `h` twice moves Done -> Needs you -> Working; `Enter` opens the worker's conversation.
    app.press("h");
    assert_eq!(
        app.find(waiting_id.clone()).and_then(|e| e.selected()),
        Some(true)
    );
    app.press("h");
    assert_eq!(
        app.find(working_id.clone()).and_then(|e| e.selected()),
        Some(true)
    );
    app.press("enter");
    wait_until(app, |app| {
        app.workspace(|w, _| w.shown().cloned()) != Some(Doc::SessionOverview)
            && app.workspace(|w, _| w.shown().cloned()) != conductor_doc
    });

    // Leader W returns to the room and focuses the board again.
    app.press("secondary-shift-space");
    app.press("w");
    wait_until(app, |app| app.find("room.board").is_some());

    // Navigate to Working and stop it with `s` + confirm.
    app.press("h");
    assert_eq!(
        app.find(working_id.clone()).and_then(|e| e.selected()),
        Some(true)
    );
    app.press("s");
    settle(app);
    assert!(app.has_pending_prompt());
    app.simulate_prompt_answer("Stop group");
    wait_until(app, |app| {
        app.update(|_, cx| {
            board::cards(&scope, &session, cx)
                .iter()
                .find(|c| c.key == working_key)
                .is_some_and(|c| c.lane == Lane::Done)
        })
    });

    // `i` focuses the prompt without inserting `i`, and `Escape` returns focus to the board.
    app.press("i");
    app.input("hello");
    assert_eq!(
        app.find("room.prompt.input")
            .and_then(|e| e.value().map(str::to_owned))
            .as_deref(),
        Some("hello")
    );
    app.press("escape");

    // Narrow width stacks the lanes in one list and clamps long worker titles, even when left_col
    // exceeds the room height.
    app.simulate_resize(size(px(680.), px(820.)));
    wait_until(app, |app| app.find("room.board.stacked").is_some());
    let board_bounds = app.find("room.board").unwrap().bounds();
    let long_title_id = SharedString::from(format!("room.board.card.title.{long_worker}"));
    let long_title = app.find(long_title_id.clone()).unwrap().bounds();
    assert!(
        long_title.right() <= board_bounds.right() + px(1.),
        "long worker title stays inside stacked board: {long_title:?} vs {board_bounds:?}"
    );
    assert!(
        long_title.size.height <= ui::theme::text::small() * 4.,
        "long worker title clamps to 2 lines: {long_title:?}"
    );
    app.simulate_resize(size(px(680.), px(420.)));
    wait_until(app, |app| {
        app.find("room.board.stacked").is_some()
            && app
                .find("session.room")
                .is_some_and(|e| e.bounds().size.height <= px(420.))
    });
    let room_bounds = app.find("session.room").unwrap().bounds();
    let left_bounds = app.find("room.leftCol").unwrap().bounds();
    let tall_left_board = app.find("room.board").unwrap().bounds();
    assert!(
        left_bounds.size.height >= room_bounds.size.height,
        "left_col should exceed room height to exercise narrow overflow: {left_bounds:?} vs {room_bounds:?}"
    );
    assert!(
        tall_left_board.size.height > px(100.),
        "stacked board keeps non-zero height when left_col exceeds room height: {tall_left_board:?}"
    );

    app.update(|_, cx| {
        for s in kernel::session::all(cx).collect::<Vec<_>>() {
            s.update(cx, |s, cx| s.cancel(cx));
        }
    });
}

#[gpui_kit::test]
fn conductor_board_multiple_conductors_chips_and_filtering(cx: &mut TestAppContext) {
    let mut session = String::new();
    let mut api = String::new();
    let app = &mut open_app_with(cx, |sb| {
        api = worktree(sb, "api", "topic").display().to_string();
        let ws = &sb.state.get_settings().workspaces[0].id;
        session = sessions::adopt(&sb.state, ws, "Multi conductor", &[api.clone()])
            .unwrap()
            .id;
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session}")));

    // Create two chats in the session and attach one worker report to each so both are conductors.
    for n in 0..2u32 {
        app.update(|_, cx| chat::ask(api.clone(), format!("pong {n}"), cx));
        wait_until(app, |app| {
            app.update(|_, cx| {
                chat::find(&api, n, cx).is_some_and(|c| c.read(cx).state(cx) == chat::State::Done)
            })
        });
    }
    let [c0, c1] = [0u32, 1].map(|n| {
        app.update(|_, cx| {
            chat::find(&api, n, cx)
                .unwrap()
                .read(cx)
                .conversation(cx)
                .unwrap()
                .to_string()
        })
    });
    let r0 =
        app.update(|_, cx| kernel::inbox::report(cx, "worker-alpha", &c0, "Alpha done".into()));
    let r1 = app.update(|_, cx| kernel::inbox::report(cx, "worker-beta", &c1, "Beta done".into()));
    app.foreground_executor().block_test(r0).unwrap();
    app.foreground_executor().block_test(r1).unwrap();

    app.click("doc.session-overview");
    wait_until(app, |app| app.find("room.board.done.more").is_some());
    assert!(
        app.find("room.board.card.worker-alpha").is_none(),
        "Done lane starts folded by default"
    );
    app.click("room.board.done.more");
    wait_until(app, |app| {
        app.find("room.board.card.worker-alpha").is_some()
            && app.find("room.board.card.worker-beta").is_some()
            && app.find("room.board.card.conductor.worker-alpha").is_some()
            && app.find("room.board.card.conductor.worker-beta").is_some()
    });
    let alpha_title = app
        .find("room.board.card.title.worker-alpha")
        .unwrap()
        .bounds();
    let alpha_status = app
        .find("room.board.card.status.worker-alpha")
        .unwrap()
        .bounds();
    assert!(
        (alpha_title.top() - alpha_status.top()).abs() <= px(4.),
        "Done items render on one line: title={alpha_title:?} status={alpha_status:?}"
    );

    // Clicking a conductor chip filters the lanes and last report to that conductor; Escape clears.
    app.click("room.board.card.conductor.worker-alpha");
    wait_until(app, |app| {
        app.find("room.board.filter").is_some()
            && app.find("room.board.card.worker-alpha").is_some()
            && app.find("room.board.card.worker-beta").is_none()
    });
    assert!(
        label(app, "room.conductor.lastReport").is_some_and(|l| l.contains("worker-a")),
        "filtered conductor summary shows alpha's report: {:?}",
        label(app, "room.conductor.lastReport")
    );
    app.press("escape");
    wait_until(app, |app| {
        app.find("room.board.filter").is_none() && app.find("room.board.card.worker-beta").is_some()
    });
    app.click("room.board.card.conductor.worker-beta");
    wait_until(app, |app| {
        app.find("room.board.filter").is_some()
            && app.find("room.board.card.worker-beta").is_some()
            && app.find("room.board.card.worker-alpha").is_none()
    });
    assert!(
        label(app, "room.conductor.lastReport").is_some_and(|l| l.contains("worker-b")),
        "filtered conductor summary shows beta's report: {:?}",
        label(app, "room.conductor.lastReport")
    );
    app.press("escape");
    wait_until(app, |app| {
        app.find("room.board.filter").is_none()
            && app.find("room.board.card.worker-alpha").is_some()
    });
}

#[gpui_kit::test]
fn archived_session_council_findings_do_not_leak_into_live_session_or_right_rail(
    cx: &mut TestAppContext,
) {
    use std::collections::BTreeMap;

    use detached_core::council::record::{End, Event, Gate, Record, Started, Subject};
    use detached_core::council::run;
    use detached_core::host::{Class, Finding as HostFinding, Judged, Severity, Verdict};

    let seed_finding = |sb: &Sandbox,
                        repo: &std::path::Path,
                        task: &str,
                        round: &str,
                        branch: &str,
                        title: &str,
                        session: Option<String>| {
        let head = sb.git(repo, &["rev-parse", "HEAD"]);
        let dir = run::dir(&sb.state, repo, task, round).unwrap();
        let rec = Record::create(&dir).unwrap();
        let now = detached_core::council::record::now();
        rec.append(
            now,
            &Event::RunStarted(Box::new(Started {
                subject: Subject {
                    repo: repo.display().to_string(),
                    branch: branch.into(),
                    remote: false,
                    base: "main".into(),
                    base_sha: head.clone(),
                    head_sha: head,
                    of: Default::default(),
                },
                mode: "review".into(),
                trusted: true,
                seats: vec![],
                prompts: BTreeMap::new(),
                cli: None,
                schema: 1,
                limits: vec![],
                priors: vec![],
                untrusted: false,
                budget: None,
                codex: false,
                ask: None,
                depth: Default::default(),
                lenses: vec![],
                session,
            })),
        )
        .unwrap();
        rec.append(
            now + 1,
            &Event::Finding {
                participant: "bugs".into(),
                id: "f1-1".into(),
                finding: HostFinding {
                    severity: Severity::Major,
                    class: Class::Correctness,
                    title: title.into(),
                    body: "Details".into(),
                    fix: None,
                    file: "src/lib.rs".into(),
                    line: 10,
                    end_line: None,
                    quote: "code()".into(),
                    lenses: vec!["bugs".into()],
                },
                unverified: None,
            },
        )
        .unwrap();
        rec.append(
            now + 2,
            &Event::Verdict {
                participant: "verify".into(),
                model: "sonnet".into(),
                verdict: Verdict {
                    finding: "f1-1".into(),
                    verdict: Judged::Confirmed,
                    quote: "code()".into(),
                    body: None,
                    same_as: None,
                },
                earlier: vec![],
            },
        )
        .unwrap();
        rec.append(
            now + 3,
            &Event::RunEnded(End::Done {
                gate: Some(Gate::Block),
            }),
        )
        .unwrap();
    };

    let mut live_id = String::new();
    let mut live_wt = PathBuf::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let old_wt = worktree(sb, "api", "archived-branch");
        let main = sb.path("repos/api");
        let cur_wt = sb.path("api-live-branch");
        sb.git(
            &main,
            &[
                "worktree",
                "add",
                "-b",
                "live-branch",
                &cur_wt.display().to_string(),
            ],
        );
        let cur_wt = detached_core::os::canonical(&cur_wt).unwrap();
        let old = sessions::adopt(&sb.state, &ws, "Old", &[old_wt.display().to_string()]).unwrap();
        let cur = sessions::adopt(&sb.state, &ws, "Live", &[cur_wt.display().to_string()]).unwrap();
        seed_finding(
            sb,
            &old_wt,
            "archived-task",
            "01-review",
            "archived-branch",
            "Archived session leak",
            Some(old.id.clone()),
        );
        seed_finding(
            sb,
            &old_wt,
            "legacy-archived",
            "01-review",
            "archived-branch",
            "Legacy archived leak",
            None,
        );
        sessions::archive(&sb.state, &ws, &old.id).unwrap();
        live_id = cur.id;
        live_wt = cur_wt;
    });

    app.click(SharedString::from(format!("sessions.row.{live_id}")));
    wait_until(app, |cx| cx.find("room.chip.council").is_some());
    let live_path = live_wt.display().to_string();
    app.update(|_, cx| kernel::council::refresh(cx, &live_path));
    wait_until(app, |cx| {
        cx.update(|_, cx| {
            kernel::council::loaded_rounds(cx, &live_path).is_some_and(|r| r.records.len() >= 2)
        })
    });

    assert_eq!(label(app, "room.chip.council").as_deref(), Some("Council"));
    app.press("secondary-5");
    assert!(app.find("room.council").is_some_and(|e| e.visible()));
    assert!(app.find(("room.council.row", 0usize)).is_none());
    app.press("escape");

    // Right rail also excludes the archived session's findings.
    app.click("title.rightRail");
    settle(app);
    assert!(
        !(0usize..12).any(
            |i| label(app, ("right.event", i)).is_some_and(|l| l.contains("Council review of"))
        ),
        "archived findings must not appear in right rail"
    );

    // Adding a finding to the live session appears in its Council screen, header count, and right rail.
    seed_finding(
        &app.sb,
        &live_wt,
        "live-task",
        "01-review",
        "live-branch",
        "Live session finding",
        Some(live_id.clone()),
    );
    app.update(|_, cx| kernel::council::refresh(cx, &live_path));
    wait_until(app, |cx| {
        label(cx, "room.chip.council").as_deref() == Some("1 finding")
    });
    app.press("secondary-5");
    wait_until(app, |cx| {
        label(cx, ("room.council.row", 0usize)).as_deref() == Some("Live session finding")
    });
    assert!(app.find(("room.council.row", 1usize)).is_none());
    app.press("escape");
    wait_until(app, |cx| {
        (0usize..12).any(|i| {
            label(cx, ("right.event", i))
                .is_some_and(|l| l.contains("Council review of") && l.contains("live-branch"))
        })
    });
    assert!(
        !(0usize..12).any(|i| label(app, ("right.event", i)).is_some_and(|l| {
            l.contains("archived-branch") || l.contains("Archived") || l.contains("Legacy")
        })),
        "only live session findings appear in right rail"
    );
}

#[gpui_kit::test]
fn board_card_shows_checkout_relative_file_for_worker_in_worktree(cx: &mut TestAppContext) {
    use detached_app::chat::board::{self, Lane};
    use detached_core::adapters::{self, CouncilStart};
    use detached_core::backend::Tool;
    use detached_core::chat_settings::Preset;
    use kernel::workset::{self, MissionStage};

    let mut session = String::new();
    let mut api = String::new();
    let app = &mut open_app_with(cx, |sb| {
        api = worktree(sb, "api", "feat-sick-leave").display().to_string();
        let api_repo = detached_core::os::canonical(&sb.path("repos/api")).unwrap();
        let ws = &sb.state.get_settings().workspaces[0].id;
        session = sessions::adopt(&sb.state, ws, "Short paths", &[api.clone()])
            .unwrap()
            .id;
        claude(sb, &detached_core::testutil::claude::fake());
        sb.state
            .change_block(adapters::BLOCK, |cfg: &mut adapters::Config| {
                cfg.council = CouncilStart::Free
            })
            .unwrap();
        Preset::save(&sb.state, |p| p.choices("claude").mode = Some("ask".into())).unwrap();
        detached_core::council::marks::mark_repo(&sb.state, api_repo.to_str().unwrap()).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session}")));
    let scope = app.workspace(|w, _| w.scope().id().clone());

    let working = serde_json::json!({
        "action": "work",
        "args": {"repo": api, "brief": "fake: wait path-work; say Done"}
    });
    approve_mission_fixture(app, std::slice::from_ref(&working));
    app.update(|_, cx| {
        let scope_handle = kernel::workspace::Workspace::get(cx).scope().clone();
        workset::mission(cx, scope_handle, &session).update(cx, |r, cx| r.refresh(cx));
    });
    wait_until(app, |app| {
        app.update(|_, cx| {
            workset::mission_view(cx, &scope, &session)
                .is_some_and(|m| matches!(m.stage, MissionStage::Approved(_)))
        })
    });

    app.click("room.prompt.input");
    app.input(&format!(
        "act {}",
        working.to_string().replace(';', r"\u003b")
    ));
    app.click("room.prompt.send");
    let conductor_doc = app.workspace(|w, _| w.shown().cloned());
    let conductor_chat = app.update(|_, cx| match conductor_doc.as_ref() {
        Some(Doc::Chat { repo, n }) => chat::find(repo, *n, cx).unwrap(),
        other => panic!("expected conductor chat, got {other:?}"),
    });
    wait_until(app, |app| {
        app.update(|_, cx| {
            board::cards(&scope, &session, cx)
                .iter()
                .any(|c| c.lane == Lane::Working)
                && !conductor_chat.read(cx).busy(cx)
        })
    });
    let worker_key = app.update(|_, cx| {
        board::cards(&scope, &session, cx)
            .into_iter()
            .find(|c| c.lane == Lane::Working)
            .unwrap()
            .key
    });

    let tail = std::path::Path::new(&api)
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/");
    let climbed = format!("File ../../../../../../../{tail}/docs/reviews/2026-12-16.md");
    let find_worker = |cx: &gpui_kit::App| {
        kernel::inbox::workers(&scope, cx)
            .find(|s| {
                let s = s.read(cx);
                s.id.as_deref() == Some(worker_key.as_str()) || s.entry_id() == worker_key
            })
            .unwrap()
    };
    app.update(|_, cx| {
        let worker = find_worker(cx);
        worker.update(cx, |s, cx| {
            s.items.push(Item::Tool(Tool {
                id: "read-review".into(),
                kind: Some("read".into()),
                title: Some(climbed.clone()),
                status: Some("in_progress".into()),
                ..Tool::default()
            }));
            cx.notify();
        });
    });

    app.press("secondary-7");
    let card_id = SharedString::from(format!("room.board.card.{worker_key}"));
    wait_until(app, |app| {
        app.find(card_id.clone())
            .and_then(|e| e.description().map(String::from))
            .is_some_and(|d| d.starts_with("File docs/reviews/2026-12-16.md") && !d.contains(".."))
    });

    let long_climbed = format!(
        "File ../../../../../../../{tail}/packages/console/web/src/features/sick-leave/components/SickLeaveFormModal.tsx"
    );
    app.update(|_, cx| {
        let worker = find_worker(cx);
        worker.update(cx, |s, cx| {
            s.items.push(Item::Tool(Tool {
                id: "read-long".into(),
                kind: Some("read".into()),
                title: Some(long_climbed.clone()),
                status: Some("in_progress".into()),
                ..Tool::default()
            }));
            cx.notify();
        });
    });
    wait_until(app, |app| {
        app.find(card_id.clone())
            .and_then(|e| e.description().map(String::from))
            .is_some_and(|d| {
                d.starts_with("File ")
                    && d.contains("SickLeaveFormModal.tsx")
                    && d.contains('…')
                    && !d.contains("..")
            })
    });

    app.update(|_, cx| {
        let worker = find_worker(cx);
        worker.update(cx, |s, cx| {
            s.items.push(Item::Tool(Tool {
                id: "run-gradle".into(),
                kind: Some("Bash".into()),
                title: Some("./gradlew test".into()),
                status: Some("in_progress".into()),
                ..Tool::default()
            }));
            cx.notify();
        });
    });
    wait_until(app, |app| {
        app.find(card_id.clone())
            .and_then(|e| e.description().map(String::from))
            .is_some_and(|d| d.starts_with("./gradlew test"))
    });
    settle(app);
    let after = app
        .find(card_id.clone())
        .and_then(|e| e.description().map(String::from));
    assert!(
        after
            .as_deref()
            .is_some_and(|d| d.starts_with("./gradlew test")),
        "after settle: {after:?}"
    );

    app.update(|_, cx| {
        for s in kernel::session::all(cx).collect::<Vec<_>>() {
            s.update(cx, |s, cx| s.cancel(cx));
        }
    });
}

#[gpui_kit::test]
fn session_rail_separates_workers_from_conductor_shows_task_name_tooltip_and_folds_done(
    cx: &mut TestAppContext,
) {
    use detached_app::chat::board::{self, Lane};
    use detached_core::adapters::{self, CouncilStart};
    use detached_core::chat_settings::Preset;
    use detached_core::sessions::tasks::{self, Edit, Item as TaskItem};
    use gpui_kit::base::test_support::texts;
    use kernel::workset::{self, MissionStage};

    let mut owner = (String::new(), String::new());
    let mut api = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        api = worktree(sb, "api", "topic").display().to_string();
        let api_repo = detached_core::os::canonical(&sb.path("repos/api")).unwrap();
        claude(sb, &detached_core::testutil::claude::fake());
        sb.state
            .change_block(adapters::BLOCK, |cfg: &mut adapters::Config| {
                cfg.council = CouncilStart::Free
            })
            .unwrap();
        Preset::save(&sb.state, |p| p.choices("claude").mode = Some("ask".into())).unwrap();
        detached_core::council::marks::mark_repo(&sb.state, api_repo.to_str().unwrap()).unwrap();
        let id = sessions::adopt(&sb.state, &ws, "Rail Mission", &[api.clone()])
            .unwrap()
            .id;
        owner = (ws, id);
    });
    let (ws, session) = owner;
    let scope = app.workspace(|w, _| w.scope().id().clone());
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session}")));
    wait_until(app, |app| app.find("room.leftCol").is_some());

    // Watches/Inbox line is hidden when both counts are 0, and Add a task input is hidden at rest.
    assert!(app.find("room.conductor.counts").is_none());
    assert!(app.find("tasks.add").is_none());
    assert!(app.find("overview.running").is_none());
    app.update(|w, cx| w.hover("tasks.header", cx));
    app.click("tasks.addToggle");
    wait_until(app, |app| app.find("tasks.add").is_some());
    app.press("escape");
    wait_until(app, |app| app.find("tasks.add").is_none());

    // Dispatch a worker whose brief is its task name.
    let worker_act = serde_json::json!({
        "action": "work",
        "args": {
            "repo": api,
            "brief": "fake: wait rail-worker-go; say Done"
        }
    });
    approve_mission_fixture(app, std::slice::from_ref(&worker_act));
    app.update(|_, cx| {
        let scope_handle = kernel::workspace::Workspace::get(cx).scope().clone();
        workset::mission(cx, scope_handle, &session).update(cx, |r, cx| r.refresh(cx));
    });
    wait_until(app, |app| {
        app.update(|_, cx| {
            workset::mission_view(cx, &scope, &session)
                .is_some_and(|m| matches!(m.stage, MissionStage::Approved(_)))
        })
    });

    app.click("room.prompt.input");
    app.input(&format!(
        "act {}",
        worker_act.to_string().replace(';', r"\u003b")
    ));
    app.click("room.prompt.send");
    let conductor_doc = app.workspace(|w, _| w.shown().cloned());
    let conductor_chat = app.update(|_, cx| match conductor_doc.as_ref() {
        Some(Doc::Chat { repo, n }) => chat::find(repo, *n, cx).unwrap(),
        other => panic!("expected conductor chat, got {other:?}"),
    });
    wait_until(app, |app| {
        app.update(|_, cx| {
            board::cards(&scope, &session, cx)
                .iter()
                .any(|c| c.lane == Lane::Working)
                && !conductor_chat.read(cx).busy(cx)
        })
    });
    let worker_key = app.update(|_, cx| {
        board::cards(&scope, &session, cx)
            .into_iter()
            .find(|c| c.lane == Lane::Working)
            .unwrap()
            .key
    });

    app.click("doc.session-overview");
    let worker_id = SharedString::from(format!("room.worker.{worker_key}"));
    wait_until(app, |app| app.find(worker_id.clone()).is_some());

    // Keyboard Tab reaches `tasks.addToggle` without hovering, and Enter opens the task input instead of a board card.
    app.update(|w, cx| w.hover("room.mission", cx));
    settle(app);
    let mut visited = Vec::new();
    while app.find("tasks.addToggle").and_then(|e| e.focused()) != Some(true) {
        let focus = app.update(|w, cx| w.focused(cx));
        assert!(
            !visited.contains(&focus),
            "Tab must reach tasks.addToggle without hovering"
        );
        visited.push(focus);
        app.press("tab");
    }
    app.press("enter");
    wait_until(app, |app| app.find("tasks.add").is_some());
    assert_eq!(
        app.workspace(|w, _| w.shown().cloned()),
        Some(Doc::SessionOverview)
    );
    app.press("escape");
    wait_until(app, |app| app.find("tasks.add").is_none());

    // Conductor is in its header row, Watches/Inbox stays hidden at 0, worker is named by its brief.
    assert!(app.find(("room.conductor", 0usize)).is_some());
    assert!(app.find("room.conductor.counts").is_none());
    let worker_label = label(app, worker_id.clone()).unwrap();
    assert!(
        worker_label.contains("fake: wait rail-worker-go"),
        "expected brief task name, got {worker_label:?}"
    );
    assert!(
        !worker_label.contains("Claude Agent worker"),
        "must not show generic provider worker name: {worker_label:?}"
    );

    // Hovering the worker row shows tooltip card with provider, repo & branch, and started time.
    let hover_tip = |app: &mut VisualTestContext, id: ElementId| -> Vec<String> {
        app.update(|w, cx| w.hover("room.mission", cx));
        settle(app);
        app.update(|w, cx| w.hover(id, cx));
        settle(app);
        app.executor().advance_clock(Duration::from_millis(500));
        settle(app);
        app.update(|w, cx| {
            w.render_frame(cx);
            texts(w)
                .into_iter()
                .filter(|t| t.visible())
                .map(|t| t.text().to_owned())
                .collect()
        })
    };
    let tip = hover_tip(app, worker_id.clone().into());
    assert!(
        tip.iter().any(|t| t.contains("Claude Agent")),
        "missing provider in tooltip: {tip:?}"
    );
    assert!(
        tip.iter().any(|t| t.contains("api") && t.contains("topic")),
        "missing repo/branch in tooltip: {tip:?}"
    );
    assert!(
        tip.iter().any(|t| t.starts_with("Started ")),
        "missing started time in tooltip: {tip:?}"
    );

    // Clicking the worker row opens the worker conversation.
    app.click(worker_id.clone());
    wait_until(app, |app| {
        app.workspace(|w, _| matches!(w.shown(), Some(Doc::Chat { .. })))
    });
    app.click("doc.session-overview");
    wait_until(app, |app| app.find(worker_id.clone()).is_some());

    // Linking a checklist task `by` the worker moves its state inline onto the task row without duplication.
    let edit = Edit {
        items: vec![TaskItem {
            title: Some("Ship prefix cleanup".into()),
            by: Some(worker_key.clone()),
            ..TaskItem::default()
        }],
        remove: vec![],
    };
    tasks::edit(&app.sb.state, &ws, &session, &edit).unwrap();
    app.update(|_, cx| kernel::invalidate::activated(cx));
    wait_until(app, |app| {
        label(app, "tasks.row.1").as_deref() == Some("Ship prefix cleanup")
            && app.find("tasks.by.1").is_some()
            && app.find(worker_id.clone()).is_none()
    });
    assert!(app.find("overview.running").is_none());
    let inline_tip = hover_tip(app, "tasks.by.1".into());
    assert!(
        inline_tip.iter().any(|t| t.contains("Ship prefix cleanup"))
            && inline_tip.iter().any(|t| t.contains("Claude Agent")),
        "inline task worker tooltip missing details: {inline_tip:?}"
    );
    app.click("tasks.by.1");
    wait_until(app, |app| {
        app.workspace(|w, _| matches!(w.shown(), Some(Doc::Chat { .. })))
    });
    app.click("doc.session-overview");
    wait_until(app, |app| app.find("tasks.by.1").is_some());

    // Completing the first task moves the live worker badge to a later open task with the same `by`.
    let edit = Edit {
        items: vec![
            TaskItem {
                id: Some(1),
                done: Some(true),
                ..TaskItem::default()
            },
            TaskItem {
                title: Some("Follow-up cleanup".into()),
                by: Some(worker_key.clone()),
                ..TaskItem::default()
            },
        ],
        remove: vec![],
    };
    tasks::edit(&app.sb.state, &ws, &session, &edit).unwrap();
    app.update(|_, cx| kernel::invalidate::activated(cx));
    wait_until(app, |app| {
        app.find("tasks.by.2")
            .is_some_and(|e| e.role() == Some(gpui_kit::Role::Button))
            && app
                .find("tasks.by.1")
                .is_some_and(|e| e.role() != Some(gpui_kit::Role::Button))
    });
    let active_tip = hover_tip(app, "tasks.by.2".into());
    assert!(
        active_tip.iter().any(|t| t.contains("Follow-up cleanup"))
            && active_tip.iter().any(|t| t.contains("Claude Agent")),
        "active task worker tooltip missing details: {active_tip:?}"
    );

    // Done workers (not linked to tasks) fold into an expandable "N done" line.
    let conv_id = app.update(|_, cx| {
        conductor_chat
            .read(cx)
            .conversation(cx)
            .unwrap()
            .to_string()
    });
    for (id, body) in [("done-w1", "First report"), ("done-w2", "Second report")] {
        let task = app.update(|_, cx| kernel::inbox::report(cx, id, &conv_id, body.into()));
        app.foreground_executor().block_test(task).unwrap();
    }
    wait_until(app, |app| {
        label(app, "room.workers.done").as_deref() == Some("2 done")
    });
    assert_eq!(
        app.find("room.workers.done").and_then(|e| e.expanded()),
        Some(false)
    );
    assert!(app.find("room.worker.done-w1").is_none());
    assert!(app.find("room.conductor.counts").is_some());

    app.click("room.workers.done");
    wait_until(app, |app| {
        app.find("room.worker.done-w1").is_some() && app.find("room.worker.done-w2").is_some()
    });
    assert_eq!(
        app.find("room.workers.done").and_then(|e| e.expanded()),
        Some(true)
    );

    // Clean up live worker.
    app.update(|_, cx| {
        for s in kernel::session::all(cx).collect::<Vec<_>>() {
            s.update(cx, |s, cx| s.cancel(cx));
        }
    });
}

#[gpui_kit::test]
fn session_rail_replaces_repo_cards_with_compact_line_and_conflict_warning(
    cx: &mut TestAppContext,
) {
    use detached_core::sessions::tasks::{self, Edit, Item as TaskItem};
    use detached_core::types::FileChange;
    use gpui_kit::base::test_support::texts;

    let mut owner = (String::new(), String::new());
    let mut paths = Vec::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = worktree(sb, "api", "topic");
        let web = worktree(sb, "web", "topic");
        paths = [api, web].map(|p| p.display().to_string()).to_vec();
        let id = sessions::adopt(&sb.state, &ws, "Repos Rail", &paths)
            .unwrap()
            .id;
        owner = (ws, id);
    });
    let (ws, session) = owner;
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session}")));
    wait_until(app, |app| {
        label(app, "overview.repositories").as_deref() == Some("2 repos · topic")
    });

    // Repository cards are gone and healthy repos emit no warning rows.
    assert!(app.find(("overview.repo", 0usize)).is_none());
    assert!(app.find(("overview.repo.name", 0usize)).is_none());
    assert!(app.find(("overview.repo.warning", 0usize)).is_none());
    assert!(app.find(("overview.repo.warning", 1usize)).is_none());

    // Hovering lists both repos and their state; clicking opens the Changes screen.
    app.update(|w, cx| w.hover("overview.repositories", cx));
    settle(app);
    app.executor().advance_clock(Duration::from_millis(500));
    settle(app);
    let drawn: Vec<String> = app.update(|w, cx| {
        w.render_frame(cx);
        texts(w)
            .into_iter()
            .filter(|t| t.visible())
            .map(|t| t.text().to_owned())
            .collect()
    });
    assert!(drawn.iter().any(|t| t == "api · topic"), "{drawn:?}");
    assert!(drawn.iter().any(|t| t == "web · topic"), "{drawn:?}");

    app.click("overview.repositories");
    wait_until(app, |app| app.find("room.changes").is_some());
    app.press("escape");
    wait_until(app, |app| app.find("room.changes").is_none());

    // A conflicted repo shows a compact warning row; clean sibling repo does not.
    let api_ix = app.workspace(|w, _| {
        w.session_repos()
            .iter()
            .position(|r| r.path == paths[0])
            .unwrap()
    });
    let web_ix = 1 - api_ix;
    // The conflict lives only in memory, so a status reload drops it; add it again after one.
    let conflict = |app: &mut VisualTestContext| {
        app.repo(&paths[0], |r, cx| {
            if let Some(Ok(status)) = r.status.as_mut()
                && !status.changes.iter().any(|c| c.conflicted)
            {
                status.changes.push(FileChange {
                    path: "conflict.rs".into(),
                    orig_path: None,
                    index: 'U',
                    worktree: 'U',
                    conflicted: true,
                });
            }
            cx.notify();
        })
    };
    conflict(app);
    wait_until(app, |app| {
        label(app, ("overview.repo.warning", api_ix)).as_deref() == Some("api · 1 conflict")
    });
    assert!(app.find(("overview.repo.warning", web_ix)).is_none());

    // Adding an MR task warns on repos lacking an upstream.
    let edit = Edit {
        items: vec![TaskItem {
            title: Some("MR to dev per repo".into()),
            ..TaskItem::default()
        }],
        remove: vec![],
    };
    tasks::edit(&app.sb.state, &ws, &session, &edit).unwrap();
    app.update(|_, cx| kernel::invalidate::activated(cx));
    wait_until(app, |app| {
        conflict(app);
        label(app, ("overview.repo.warning", web_ix)).as_deref() == Some("web · no upstream")
            && label(app, ("overview.repo.warning", api_ix))
                .as_deref()
                .is_some_and(|l| l.contains("1 conflict") && l.contains("no upstream"))
    });
}

#[gpui_kit::test]
fn board_empty_lanes_collapse_cards_are_two_lines_and_tooltip_carries_repo(
    cx: &mut TestAppContext,
) {
    use detached_app::chat::board::{self, Lane};
    use detached_core::adapters::{self, CouncilStart};
    use detached_core::chat_settings::Preset;
    use kernel::workset::{self, MissionStage};

    let mut session = String::new();
    let mut api = String::new();
    let app = &mut open_app_with(cx, |sb| {
        api = worktree(sb, "api", "topic").display().to_string();
        let api_repo = detached_core::os::canonical(&sb.path("repos/api")).unwrap();
        let ws = &sb.state.get_settings().workspaces[0].id;
        session = sessions::adopt(&sb.state, ws, "Compact Board", &[api.clone()])
            .unwrap()
            .id;
        claude(sb, &detached_core::testutil::claude::fake());
        sb.state
            .change_block(adapters::BLOCK, |cfg: &mut adapters::Config| {
                cfg.council = CouncilStart::Free
            })
            .unwrap();
        Preset::save(&sb.state, |p| p.choices("claude").mode = Some("ask".into())).unwrap();
        detached_core::council::marks::mark_repo(&sb.state, api_repo.to_str().unwrap()).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session}")));
    let scope = app.workspace(|w, _| w.scope().id().clone());

    let working = serde_json::json!({"action":"work","args":{"repo":api,"brief":"fake: wait compact-work; say Done"}});
    approve_mission_fixture(app, std::slice::from_ref(&working));
    app.update(|_, cx| {
        let scope_handle = kernel::workspace::Workspace::get(cx).scope().clone();
        workset::mission(cx, scope_handle, &session).update(cx, |r, cx| r.refresh(cx));
    });
    wait_until(app, |app| {
        app.update(|_, cx| {
            workset::mission_view(cx, &scope, &session)
                .is_some_and(|m| matches!(m.stage, MissionStage::Approved(_)))
        })
    });
    app.click("room.prompt.input");
    app.input(&format!(
        "act {}",
        working.to_string().replace(';', r"\u003b")
    ));
    app.click("room.prompt.send");
    let conductor_doc = app.workspace(|w, _| w.shown().cloned());
    let conductor_chat = app.update(|_, cx| match conductor_doc.as_ref() {
        Some(Doc::Chat { repo, n }) => chat::find(repo, *n, cx).unwrap(),
        other => panic!("expected conductor chat, got {other:?}"),
    });
    wait_until(app, |app| {
        app.update(|_, cx| {
            board::cards(&scope, &session, cx)
                .iter()
                .any(|c| c.lane == Lane::Working)
                && !conductor_chat.read(cx).busy(cx)
        })
    });
    let working_key = app.update(|_, cx| {
        board::cards(&scope, &session, cx)
            .into_iter()
            .find(|c| c.lane == Lane::Working)
            .unwrap()
            .key
    });
    let conv_id = app.update(|_, cx| {
        conductor_chat
            .read(cx)
            .conversation(cx)
            .unwrap()
            .to_string()
    });
    let rep =
        app.update(|_, cx| kernel::inbox::report(cx, "done-one", &conv_id, "Finished task".into()));
    app.foreground_executor().block_test(rep).unwrap();

    app.press("secondary-7");
    let card_id = SharedString::from(format!("room.board.card.{working_key}"));
    let title_id = SharedString::from(format!("room.board.card.title.{working_key}"));
    let status_id = SharedString::from(format!("room.board.card.status.{working_key}"));
    wait_until(app, |app| {
        app.find(card_id.clone()).is_some() && app.find("room.board.done.more").is_some()
    });

    let board_b = app.find("room.board").unwrap().bounds();
    let working_lane = app.find("room.board.lane.working").unwrap().bounds();
    let planned_pill = app.find("room.board.lane.planned").unwrap().bounds();
    let needs_pill = app.find("room.board.lane.needsYou").unwrap().bounds();
    assert!(
        planned_pill.size.height <= px(36.) && needs_pill.size.height <= px(36.),
        "empty lanes collapse to pills: planned={planned_pill:?} needs={needs_pill:?}"
    );
    assert!(
        working_lane.size.width > board_b.size.width * 0.75,
        "sole active lane claims board width: working={working_lane:?} board={board_b:?}"
    );
    assert!(
        app.find("room.board.card.done-one").is_none(),
        "Done stays folded by default"
    );

    let card_b = app.find(card_id.clone()).unwrap().bounds();
    let title_b = app.find(title_id).unwrap().bounds();
    let status_b = app.find(status_id).unwrap().bounds();
    assert!(
        title_b.bottom() <= status_b.top() + px(2.)
            && card_b.size.height <= ui::theme::text::small() * 4.5,
        "worker card stays 2 compact lines: card={card_b:?} title={title_b:?} status={status_b:?}"
    );

    app.update(|w, cx| w.hover(card_id.clone(), cx));
    settle(app);
    app.executor().advance_clock(Duration::from_millis(500));
    settle(app);
    assert!(
        painted_contains(app, "api · topic"),
        "card hover tooltip carries moved repo and branch metadata"
    );

    app.update(|_, cx| {
        for s in kernel::session::all(cx).collect::<Vec<_>>() {
            s.update(cx, |s, cx| s.cancel(cx));
        }
    });
}

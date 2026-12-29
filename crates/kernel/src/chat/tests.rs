use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use detached_core::adapters::ANTIGRAVITY;
use detached_core::backend::{Model, Part, Setting};
use detached_core::chat_index;
use detached_core::chat_settings::Preset;
use detached_core::git::testutil::Sandbox;
use gpui::TestAppContext;

use super::index::index;
use super::settings::stale_command_keys;
use super::*;
use crate::activity::Activity;
use crate::calls::{Machine, ScopeId};
use crate::wait_until;

#[test]
fn stale_command_cache_entries_are_pruned_while_live_and_opaque_keys_stay() {
    let sb = Sandbox::new();
    let live = sb.path("live");
    let gone = sb.path("gone");
    let gone_legacy = sb.path("gone-legacy");
    std::fs::create_dir_all(&live).unwrap();
    let gone_key = format!("antigravity\0{}", gone.display());
    let legacy_key = gone_legacy.display().to_string();
    let live_key = format!("claude\0{}", live.display());
    let keys = vec![
        gone_key.clone(),
        legacy_key.clone(),
        live_key.clone(),
        "unrelated repo".into(),
    ];
    let stale = stale_command_keys(keys);
    assert_eq!(stale, vec![gone_key, legacy_key]);
    assert!(stale_command_keys(vec![live_key, "unrelated repo".into()]).is_empty());
}

#[gpui::test]
fn a_gone_cwd_on_restart_is_archived_and_redirects_without_starting_an_agent(
    cx: &mut TestAppContext,
) {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    sb.state
        .add_folder(None, repo.display().to_string())
        .unwrap();
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    let wt = sb.path("wt");
    std::fs::create_dir_all(&wt).unwrap();
    let cwd = wt.display().to_string();
    chat_index::created_in(&sb.state, "orphan-1", ANTIGRAVITY.id, Some(&cwd)).unwrap();
    chat_index::place(
        &sb.state,
        "orphan-1",
        &cwd,
        Home {
            workspace: ws.clone(),
            session: MAIN.into(),
            provider: Some(ANTIGRAVITY.id.into()),
            tab: Some(0),
            title: Some("Console prefix".into()),
            ..Home::default()
        },
    )
    .unwrap();
    std::fs::remove_dir_all(&wt).unwrap();

    let state = Arc::new(sb.state);
    let _dir = sb.dir;
    cx.update(|cx| crate::init(state.clone(), cx));
    wait_until(cx, |cx| index(cx).is_some());

    assert!(chat_index::index(&state)["orphan-1"].archived);
    cx.read(|cx| assert!(placed(&ws, MAIN, cx).is_empty()));

    let chat = cx.update(|cx| local(ws.clone(), MAIN.into(), cwd.clone(), 0, vec![], cx));
    cx.update(|cx| restore(&chat, cx));
    let redirect = chat.update(cx, |c, _| c.take_archived_redirect()).unwrap();
    assert_eq!(redirect.id, "orphan-1");
    assert_eq!(redirect.provider.id, ANTIGRAVITY.id);
    assert_eq!(redirect.title, "Console prefix");
    assert!(chat.read_with(cx, |c, _| c.sessions.is_empty()));

    // Submitting on a gone folder never spawns a session.
    let sent = chat.update(cx, |c, cx| c.send("hello", cx));
    assert!(!sent);
    assert!(chat.read_with(cx, |c, _| c.sessions.is_empty()));
}

#[gpui::test]
fn rebind_archives_and_redirects_when_folder_vanishes_after_index_load(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    sb.state
        .add_folder(None, repo.display().to_string())
        .unwrap();
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    let wt = sb.path("wt");
    let wt_str = wt.display().to_string();
    sb.git(&repo, &["worktree", "add", "-qb", "active-wt", &wt_str]);
    let set =
        detached_core::sessions::adopt(&sb.state, &ws, "Active", std::slice::from_ref(&wt_str))
            .unwrap();
    let scratch = detached_core::sessions::chat_root(&sb.state, &ws, &set.id)
        .unwrap()
        .join("c1");
    std::fs::create_dir_all(&scratch).unwrap();
    let scratch_str = scratch.display().to_string();
    chat_index::created_in(&sb.state, "scratch-1", ANTIGRAVITY.id, Some(&scratch_str)).unwrap();
    chat_index::place(
        &sb.state,
        "scratch-1",
        &scratch_str,
        Home {
            workspace: ws.clone(),
            session: set.id.clone(),
            provider: Some(ANTIGRAVITY.id.into()),
            tab: Some(0),
            title: Some("Deleted scratch".into()),
            ..Home::default()
        },
    )
    .unwrap();

    let state = Arc::new(sb.state);
    let _dir = sb.dir;
    cx.update(|cx| crate::init(state.clone(), cx));
    wait_until(cx, |cx| index(cx).is_some());
    assert!(!chat_index::index(&state)["scratch-1"].archived);

    // Delete the scratch folder externally after Index has loaded.
    std::fs::remove_dir_all(&scratch).unwrap();

    let chat = cx.update(|cx| {
        local(
            ws.clone(),
            set.id.clone(),
            scratch_str.clone(),
            0,
            vec![],
            cx,
        )
    });
    cx.update(|cx| restore(&chat, cx));
    let redirect = chat.update(cx, |c, _| c.take_archived_redirect()).unwrap();
    assert_eq!(redirect.id, "scratch-1");
    assert!(!redirect.archived);
    wait_until(cx, |_| chat_index::index(&state)["scratch-1"].archived);
}

#[gpui::test]
fn restore_waits_for_in_flight_index_reload_after_unarchive(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    let cwd = repo.display().to_string();
    sb.state.add_folder(None, cwd.clone()).unwrap();
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    chat_index::created_in(&sb.state, "resumed-1", ANTIGRAVITY.id, Some(&cwd)).unwrap();
    chat_index::place(
        &sb.state,
        "resumed-1",
        &cwd,
        Home {
            workspace: ws.clone(),
            session: MAIN.into(),
            provider: Some(ANTIGRAVITY.id.into()),
            tab: Some(0),
            title: Some("Resumed chat".into()),
            ..Home::default()
        },
    )
    .unwrap();
    chat_index::archive(&sb.state, "resumed-1", true).unwrap();

    let state = Arc::new(sb.state);
    let _dir = sb.dir;
    cx.update(|cx| crate::init(state.clone(), cx));
    wait_until(cx, |cx| index(cx).is_some());
    cx.read(|cx| assert!(placed(&ws, MAIN, cx).is_empty()));

    // Unarchive on disk and trigger the async index reload right before restoring the tab.
    chat_index::archive(&state, "resumed-1", false).unwrap();
    let found = Rc::new(Cell::new(None));
    let chat = cx.update(|cx| {
        crate::session::history_changed(cx);
        let (found, ws_id) = (found.clone(), ws.clone());
        when_indexed(cx, move |cx| {
            found.set(Some(placed(&ws_id, MAIN, cx).len()))
        });
        let chat = local(ws.clone(), MAIN.into(), cwd.clone(), 0, vec![], cx);
        restore(&chat, cx);
        chat
    });
    wait_until(cx, |cx| chat.read(cx).shows("resumed-1", cx));
    assert_eq!(found.get(), Some(1));
}

#[gpui::test]
fn another_model_takes_its_usual_effort_before_the_first_message(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    cx.read(|cx| {
        Preset::save(crate::core(cx), |p| {
            let claude = p.choices("claude");
            claude.models = [("opus", 1), ("sonnet", 1), ("haiku", 0)]
                .map(|(value, efforts)| Model {
                    value: value.into(),
                    efforts: vec!["high".into(); efforts],
                    ..Model::default()
                })
                .into();
            claude.effort = Some("high".into());
        })
    })
    .unwrap();
    cx.update(crate::settings::refresh);
    wait_until(cx, |cx| {
        let saved = Preset::read(crate::settings::Settings::get(cx)).providers;
        saved.contains_key("claude")
    });
    let chat = cx.update(|cx| local("ws".into(), MAIN.into(), ".".into(), 0, vec![], cx));
    let set = |to: Setting, cx: &mut TestAppContext| {
        chat.update(cx, |c, cx| c.set(to, cx).unwrap());
        chat.read_with(cx, |c, _| c.effort.clone())
    };
    assert_eq!(
        set(Setting::Effort("low".into()), cx).as_deref(),
        Some("low")
    );
    assert_eq!(
        set(Setting::Model("sonnet".into()), cx).as_deref(),
        Some("high")
    );
    assert_eq!(
        set(Setting::Model("haiku".into()), cx),
        None,
        "it has no efforts"
    );
}

#[gpui::test]
fn failed_attachment_save_reports_status_error(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    let missing = sb.path("missing.txt");
    let state = Arc::new(sb.state);
    let _dir = sb.dir;
    cx.update(|cx| crate::init(state, cx));

    let chat = cx.update(|cx| {
        local(
            "ws".into(),
            MAIN.into(),
            repo.display().to_string(),
            0,
            vec![],
            cx,
        )
    });
    let mut prompt = Prompt {
        parts: vec![Part::File {
            path: missing,
            text: None,
        }],
        ..Prompt::default()
    };
    chat.update(cx, |c, cx| c.keep_attachments(&mut prompt, cx));
    wait_until(cx, |cx| {
        Activity::global(cx).read(cx).notices.iter().any(|n| {
            n.level == crate::activity::Level::Error && n.title.contains("chat attachment")
        })
    });
}

#[cfg(unix)]
#[gpui::test]
fn a_file_that_takes_long_to_copy_holds_up_no_save(cx: &mut TestAppContext) {
    let dir = crate::boot(cx);
    // Opening it waits for the one who writes there.
    let slow = dir.path().join("slow");
    let made = std::process::Command::new("mkfifo").arg(&slow).status();
    assert!(made.unwrap().success());
    let chat = cx.update(|cx| local("ws".into(), MAIN.into(), ".".into(), 0, vec![], cx));
    let mut prompt = Prompt::from("look");
    prompt.parts.push(Part::File {
        path: slow.clone(),
        text: None,
    });
    chat.update(cx, |c, cx| c.keep_attachments(&mut prompt, cx));
    let saved = cx.update(|cx| blocking::save(cx, || ()));
    wait_until(cx, |_| saved.is_ready());
    drop(std::fs::File::options().write(true).open(slow).unwrap());
}

#[gpui::test]
fn a_file_does_not_overwrite_the_copy_of_another(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let chat = cx.update(|cx| local("ws".into(), MAIN.into(), ".".into(), 0, vec![], cx));
    let mut copy = || {
        let picture = Part::Image {
            mime: "image/png".into(),
            data: vec![1],
        };
        let mut prompt = Prompt::from("look");
        prompt.parts.push(picture);
        chat.update(cx, |c, cx| c.keep_attachments(&mut prompt, cx));
        prompt.chips[0].saved.clone().unwrap()
    };
    // Neither is in the chat yet, so both are its first picture.
    assert_ne!(copy(), copy());
}

#[gpui::test]
fn chat_deltas_do_not_wake_chats_global_while_summary_changes_do(cx: &mut TestAppContext) {
    use std::cell::Cell;
    use std::rc::Rc;

    let _dir = crate::boot(cx);
    let ui_wakes = Rc::new(Cell::new(0usize));
    let host_wakes = Rc::new(Cell::new(0usize));
    let (ui_c, host_c) = (ui_wakes.clone(), host_wakes.clone());
    let (_ui_sub, _host_sub, chat) = cx.update(|cx| {
        let ui_sub = cx.observe_global::<Chats>(move |_| ui_c.set(ui_c.get() + 1));
        let host_sub = observe_host(cx, move || host_c.set(host_c.get() + 1));
        let chat = local("ws".into(), MAIN.into(), "/repo".into(), 0, vec![], cx);
        (ui_sub, host_sub, chat)
    });
    cx.run_until_parked();
    // Observers run inside `update`: counting before parking keeps boot's late jobs out.
    let (ui, host) = (ui_wakes.get(), host_wakes.get());

    // Unchanged summary (like a streaming text delta) wakes host projection, not UI Chats.
    chat.update(cx, |_, cx| cx.notify());
    assert_eq!(ui_wakes.get(), ui);
    assert!(host_wakes.get() > host);
    let (ui, host) = (ui_wakes.get(), host_wakes.get());

    // A summary change (topic/title) wakes both.
    chat.update(cx, |c, cx| {
        c.topic = Some("First prompt".into());
        cx.notify();
    });
    assert!(ui_wakes.get() > ui);
    assert!(host_wakes.get() > host);
}

#[gpui::test]
fn the_agent_picked_for_the_next_turn_sets_what_one_can_do(cx: &mut TestAppContext) {
    use detached_core::adapters::{self, CLAUDE, CODEX};
    use detached_core::backend::Config;

    use crate::calls::{ChatAction, Scope, WriteOutcome};

    let dir = crate::boot(cx);
    let repo = dir.path().display().to_string();
    cx.executor().allow_parking();
    let command = |name: &str| SlashCommand {
        name: name.into(),
        description: String::new(),
        hint: String::new(),
    };
    cx.read(|cx| {
        let core = crate::core(cx);
        let cli = [CLAUDE.id, CODEX.id].map(|id| (id.into(), format!("/nowhere/{id}")));
        let config = adapters::Config {
            cli: cli.into(),
            claude: true,
            codex: true,
            codex_acp: true,
            ..adapters::Config::default()
        };
        core.set_block(adapters::BLOCK, config).unwrap();
        Preset::save(core, |p| {
            let codex = p.choices(CODEX.id);
            codex.commands = Some(vec![command("compact")]);
            codex.models = vec![Model {
                value: "gpt-5.5".into(),
                ..Model::default()
            }];
        })
        .unwrap();
    });
    cx.update(crate::settings::refresh);
    wait_until(cx, |cx| {
        let known = Preset::read(crate::settings::Settings::get(cx)).providers;
        provider_config(cx).shows(&CODEX) && known.contains_key(CODEX.id)
    });

    let chat = cx.update(|cx| local("ws".into(), MAIN.into(), repo.clone(), 0, vec![], cx));
    let session = cx.update(|cx| Session::test_session(Spec::new(&CLAUDE, &repo, Kind::Chat), cx));
    session.update(cx, |s, _| {
        (s.state, s.id) = (Run::Idle, Some("s1".into()));
        (s.version, s.images) = (Some("2.1.0".into()), false);
        s.commands = Some(vec![command("review")]);
        s.config = vec![Config {
            id: "model".into(),
            value: "opus".into(),
            values: vec!["opus".into()],
        }];
    });
    chat.update(cx, |c, cx| c.attach_worker(session, cx));
    let id = chat.read_with(cx, |c, _| c.id().to_owned());
    let shows = |cx: &mut TestAppContext, receipt: &str| {
        let image = Part::Image {
            mime: "image/png".into(),
            data: vec![1, 2, 3],
        };
        let action = ChatAction::Prompt {
            receipt: receipt.into(),
            prompt: Prompt {
                text: "look".into(),
                parts: vec![image],
                ..Prompt::default()
            },
            waits: false,
        };
        let sent = cx.update(|cx| Scope::local("ws".into()).chat_action(cx, id.clone(), action));
        cx.foreground_executor().block_test(sent)
    };
    let refused = shows(cx, "r0");
    assert!(matches!(refused, WriteOutcome::Refused(e) if e.to_string().contains("no images")));

    chat.update(cx, |c, cx| {
        assert!(c.go_on_with(&CODEX, cx));
        c.set(Setting::Model("gpt-5.5".into()), cx).unwrap();
    });
    let commands = chat.read_with(cx, |c, cx| c.commands(cx)).unwrap();
    assert_eq!(commands, [command("compact")]);
    let saved = chat.update(cx, |c, cx| c.save_defaults(cx));
    let usual = |preset: Preset| {
        assert_eq!(preset.provider, CODEX.id);
        let model = &preset.providers[CODEX.id].model;
        assert_eq!(model.as_deref(), Some("gpt-5.5"));
    };
    // A mission begun before they are on the disk has them too.
    usual(cx.read(|cx| Preset::read(crate::settings::Settings::get(cx))));
    cx.foreground_executor().block_test(saved).unwrap();
    usual(cx.read(|cx| Preset::read(&crate::core(cx).get_settings())));
    let sent = shows(cx, "r1");
    assert!(matches!(sent, WriteOutcome::Confirmed(())), "{sent:?}");
}

#[gpui::test]
fn what_is_kept_of_a_mission_goes_with_it_on_any_machine(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    cx.update(|cx| {
        for machine in [Machine::Local, Machine::Host("desk".into())] {
            let scope = ScopeId {
                machine,
                workspace: "ws".into(),
            };
            for id in ["m1", "m10"] {
                ui_state::set(&scope.ui_key(DRAFT, &[id, "/api", "1"]), "Hi", cx);
                kept::keep_said(&scope, id, "Done", cx);
            }
            forget_mission(&scope, "m1", cx);
            let left: Vec<_> = ui_state::values(cx).map(|(key, _)| key.clone()).collect();
            assert!(
                left.len() == 2 && left.iter().all(|key| key.contains("m10")),
                "{left:?}"
            );
            forget_mission(&scope, "m10", cx);
            assert_eq!(ui_state::values(cx).count(), 0);
        }
    });
}

#[gpui::test]
fn end_chat_refuses_terminal_mode_and_stops_busy_agent_before_closing(cx: &mut TestAppContext) {
    use std::time::Duration;

    use detached_core::adapters::{BLOCK, CLAUDE, Config};
    use futures::FutureExt;

    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    sb.commit(&repo, "README.md", "hi\n", "init");
    let repo_str = repo.display().to_string();
    sb.state.add_folder(None, repo_str.clone()).unwrap();
    let fake = detached_core::testutil::claude::fake();
    sb.state
        .set_block(
            BLOCK,
            Config {
                cli: [(CLAUDE.id.into(), fake.display().to_string())].into(),
                codex: false,
                ..Config::default()
            },
        )
        .unwrap();
    let state = Arc::new(sb.state);
    let _dir = sb.dir;
    cx.update(|cx| crate::init(state.clone(), cx));
    wait_until(cx, |cx| {
        crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
    });
    let scope = cx.read(|cx| Workspace::get(cx).local_id().clone());
    let chat = cx.update(|cx| {
        local(
            scope.workspace.clone(),
            MAIN.into(),
            repo_str,
            0,
            vec![],
            cx,
        )
    });
    assert!(chat.update(cx, |c, cx| c.send("fake: say hi; hang", cx)));
    wait_until(cx, |cx| {
        let chat = chat.read(cx);
        chat.busy(cx) && chat.conversation(cx).is_some() && chat.last_said(cx) == Some("hi")
    });
    let conv_id = chat.read_with(cx, |c, cx| c.conversation(cx).unwrap().to_owned());
    let chat_id = chat.read_with(cx, |c, _| c.id().to_owned());
    let session = chat.read_with(cx, |c, _| c.current().unwrap().clone());

    chat.update(cx, |c, _| c.terminal = true);
    let err = cx
        .foreground_executor()
        .block_test(cx.update(|cx| end(&chat, cx)))
        .unwrap_err();
    assert!(err.to_string().contains("in a terminal"), "{err}");
    assert!(cx.read(|cx| by_id(&scope, &chat_id, cx).is_some()));

    chat.update(cx, |c, _| c.terminal = false);
    let mut done = cx.update(|cx| end(&chat, cx)).fuse();
    cx.run_until_parked();
    assert!(
        (&mut done).now_or_never().is_none(),
        "End chat must wait for the busy agent to stop"
    );
    cx.executor().advance_clock(Duration::from_secs(15));
    wait_until(cx, |cx| by_id(&scope, &chat_id, cx).is_none());
    cx.foreground_executor().block_test(done).unwrap();
    assert!(matches!(
        session.read_with(cx, |s, _| s.state.clone()),
        Run::Ended(_)
    ));
    assert!(cx.read(|cx| by_id(&scope, &chat_id, cx).is_none()));
    wait_until(cx, |_| {
        chat_index::index(&state)
            .get(&conv_id)
            .is_some_and(|e| e.archived)
    });
}

#[gpui::test]
fn cleared_folds_past_turns_using_cached_and_provider_commands(cx: &mut TestAppContext) {
    use detached_core::adapters::CLAUDE;
    use detached_core::backend::{StopReason, TurnConfig};

    let dir = crate::boot(cx);
    let repo = dir.path().display().to_string();
    let clear = SlashCommand {
        name: "clear".into(),
        description: String::new(),
        hint: String::new(),
    };
    let chat = cx.update(|cx| local("ws".into(), MAIN.into(), repo.clone(), 0, vec![], cx));
    let session = cx.update(|cx| Session::test_session(Spec::new(&CLAUDE, &repo, Kind::Chat), cx));
    let past_items = vec![
        Item::User("Earlier".into()),
        Item::Text("Old answer".into()),
        Item::PastTurn(TurnConfig::default()),
        Item::User("/clear".into()),
        Item::Text("Cleared".into()),
        Item::PastTurn(TurnConfig::default()),
        Item::User("After".into()),
        Item::Text("New answer".into()),
        Item::PastTurn(TurnConfig::default()),
    ];
    session.update(cx, |s, _| {
        s.state = Run::Idle;
        *s.items = past_items;
        s.commands = None;
    });
    chat.update(cx, |c, cx| c.attach_worker(session.clone(), cx));
    let cut = |cx: &TestAppContext| {
        chat.read_with(cx, |c, cx| {
            let feed: Vec<_> = c.feed(cx).collect();
            c.cleared(&feed, cx)
        })
    };

    assert_eq!(cut(cx), None);

    // Provider commands cached in Preset allow folding a passive reopened session.
    cx.read(|cx| {
        Preset::save(crate::core(cx), |p| {
            p.choices(CLAUDE.id).commands = Some(vec![clear.clone()]);
        })
    })
    .unwrap();
    cx.update(crate::settings::refresh);
    wait_until(cx, |cx| {
        Preset::read(crate::settings::Settings::get(cx))
            .providers
            .get(CLAUDE.id)
            .is_some_and(|c| c.commands.is_some())
    });
    assert_eq!(cut(cx), Some(3));

    // A live session whose own list omits /clear does not fold even when Preset has it.
    session.update(cx, |s, _| s.commands = Some(vec![]));
    assert_eq!(cut(cx), None);

    // Per-repo commands cached in ui_state fold a passive session even when Preset lacks /clear.
    cx.read(|cx| {
        Preset::save(crate::core(cx), |p| {
            p.choices(CLAUDE.id).commands = Some(vec![]);
        })
    })
    .unwrap();
    cx.update(crate::settings::refresh);
    wait_until(cx, |cx| {
        Preset::read(crate::settings::Settings::get(cx))
            .providers
            .get(CLAUDE.id)
            .and_then(|c| c.commands.as_ref())
            .is_some_and(Vec::is_empty)
    });
    session.update(cx, |s, _| s.commands = None);
    assert_eq!(cut(cx), None);
    let key = chat.read_with(cx, |c, _| c.command_key());
    cx.update(|cx| {
        let mut all = serde_json::Map::new();
        all.insert(key, serde_json::to_value([&clear]).unwrap());
        ui_state::set(COMMANDS, all, cx);
    });
    assert_eq!(cut(cx), Some(3));

    // Live cancelled /clear does not fold; completed live /clear still folds.
    session.update(cx, |s, _| {
        s.commands = Some(vec![clear]);
        *s.items = vec![
            Item::User("Earlier".into()),
            Item::Text("Old".into()),
            Item::End {
                stop: Some(StopReason::EndTurn),
                ms: 0,
                config: TurnConfig::default(),
                record: None,
            },
            Item::User("/clear".into()),
            Item::End {
                stop: Some(StopReason::Cancelled),
                ms: 0,
                config: TurnConfig::default(),
                record: None,
            },
        ];
    });
    assert_eq!(cut(cx), None);
    session.update(cx, |s, _| {
        if let Some(Item::End { stop, .. }) = s.items.last_mut() {
            *stop = Some(StopReason::EndTurn);
        }
    });
    assert_eq!(cut(cx), Some(3));
}

#[gpui::test]
fn resuming_a_past_chat_in_another_workspace_keeps_that_workspace_and_its_repos(
    cx: &mut TestAppContext,
) {
    use detached_core::adapters::CLAUDE;

    let sb = Sandbox::new();
    let api = sb.clone_pair("api");
    let web = sb.clone_pair("web");
    sb.state
        .add_folder(None, api.display().to_string())
        .unwrap();
    let ws_a = sb.state.get_settings().workspaces[0].id.clone();
    let ws_b = sb.state.save_workspace("Other".into(), None).unwrap();
    sb.state
        .add_folder(Some(ws_b.clone()), web.display().to_string())
        .unwrap();
    let state = Arc::new(sb.state);
    let _dir = sb.dir;
    cx.update(|cx| {
        crate::init(state, cx);
        crate::invalidate::relist(cx);
    });

    let scope_a = ScopeId::local(ws_a.clone());
    let scope_b = ScopeId::local(ws_b.clone());
    wait_until(cx, |cx| {
        let w = Workspace::get(cx);
        w.scope().id() == &scope_a && w.loaded() && !w.repos().is_empty()
    });
    let ws = cx.read(Workspace::global);
    ws.update(cx, |w, cx| w.switch(ws_b.clone(), cx));
    wait_until(cx, |cx| {
        let w = Workspace::get(cx);
        w.scope().id() == &scope_b && w.loaded() && !w.repos().is_empty()
    });
    ws.update(cx, |w, cx| w.switch(ws_a.clone(), cx));
    wait_until(cx, |cx| Workspace::get(cx).scope().id() == &scope_a);

    let web_str = web.display().to_string();
    let chat = cx.update(|cx| local(ws_b.clone(), MAIN.into(), web_str.clone(), 0, vec![], cx));
    chat.update(cx, |c, cx| c.open_past(&CLAUDE, "past-b".into(), cx));

    let session = chat.read_with(cx, |c, _| c.current().cloned().unwrap());
    assert_eq!(session.read_with(cx, |s, _| s.workspace().clone()), scope_b);

    let chat_id = chat.read_with(cx, |c, _| c.id().to_owned());
    let captured = cx.read(|cx| {
        let mut transcripts = crate::session::Transcripts::default();
        capture(&scope_b, &mut transcripts, cx)
    });
    let snap = serde_json::to_value(&captured[&chat_id]).unwrap();
    let repos: Vec<_> = snap["sessions"][0]["repos"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["name"].as_str())
        .collect();
    assert_eq!(repos, ["web"]);
}

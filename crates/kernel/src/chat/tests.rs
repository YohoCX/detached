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
        let saved = Preset::read(Settings::get(cx)).providers;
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

fn slash_cmd(name: &str) -> SlashCommand {
    SlashCommand {
        name: name.into(),
        description: String::new(),
        hint: String::new(),
    }
}

fn seed_claude_and_codex(cx: &mut TestAppContext) {
    use detached_core::adapters::{self, CLAUDE, CODEX};
    cx.read(|cx| {
        let core = crate::core(cx);
        let cli = [
            (CLAUDE.id.into(), "/nowhere/claude".into()),
            (CODEX.id.into(), "/nowhere/codex".into()),
        ]
        .into();
        let config = adapters::Config {
            cli,
            claude: true,
            codex: true,
            codex_acp: true,
            ..adapters::Config::default()
        };
        core.set_block(adapters::BLOCK, config).unwrap();
        Preset::save(core, |p| {
            p.choices(CLAUDE.id).commands = Some(vec![slash_cmd("review")]);
            let codex = p.choices(CODEX.id);
            codex.commands = Some(vec![slash_cmd("compact")]);
            codex.models = vec![Model {
                value: "gpt-5.5".into(),
                efforts: vec!["high".into()],
                ..Model::default()
            }];
        })
        .unwrap();
    });
    cx.update(crate::settings::refresh);
    wait_until(cx, |cx| {
        provider_config(cx).shows(&CODEX)
            && Preset::read(Settings::get(cx))
                .providers
                .contains_key(CODEX.id)
    });
}

#[gpui::test]
fn staged_next_agent_governs_commands_images_and_saved_defaults(cx: &mut TestAppContext) {
    use detached_core::adapters::{CLAUDE, CODEX};
    use detached_core::backend::Config as BackendConfig;

    use crate::calls::{ChatAction, Scope, WriteOutcome};

    let dir = crate::boot(cx);
    let repo = dir.path().display().to_string();
    cx.executor().allow_parking();
    seed_claude_and_codex(cx);

    let chat = cx.update(|cx| local("ws".into(), MAIN.into(), repo.clone(), 0, vec![], cx));
    let session = cx.update(|cx| Session::test_session(Spec::new(&CLAUDE, &repo, Kind::Chat), cx));
    session.update(cx, |s, _| {
        (s.state, s.id, s.version, s.images) =
            (Run::Idle, Some("s1".into()), Some("2.1.0".into()), false);
        s.commands = Some(vec![slash_cmd("review")]);
        s.config = [("model", "opus"), ("mode", "auto")]
            .map(|(id, val)| BackendConfig {
                id: id.into(),
                value: val.into(),
                values: vec![val.into()],
            })
            .into();
    });
    chat.update(cx, |c, cx| c.attach_worker(session, cx));

    let chat_id = chat.read_with(cx, |c, _| c.id().to_owned());
    let send_image = |cx: &mut TestAppContext, receipt: &str| {
        let prompt = Prompt {
            text: "look".into(),
            parts: vec![Part::Image {
                mime: "image/png".into(),
                data: vec![1, 2, 3],
            }],
            ..Prompt::default()
        };
        let action = ChatAction::Prompt {
            receipt: receipt.into(),
            prompt,
            waits: false,
        };
        let task =
            cx.update(|cx| Scope::local("ws".into()).chat_action(cx, chat_id.clone(), action));
        cx.foreground_executor().block_test(task)
    };
    assert!(
        matches!(send_image(cx, "r0"), WriteOutcome::Refused(e) if e.to_string().contains("no images"))
    );

    assert!(chat.update(cx, |c, cx| c.go_on_with(&CODEX, cx)));
    chat.update(cx, |c, cx| {
        c.set(Setting::Model("gpt-5.5".into()), cx).unwrap();
        c.set(Setting::Effort("high".into()), cx).unwrap();
        c.set(Setting::Mode("ask".into()), cx).unwrap();
    });

    let commands: Vec<String> = chat
        .read_with(cx, |c, cx| c.commands(cx))
        .unwrap()
        .into_iter()
        .map(|c| c.name)
        .collect();
    assert_eq!(commands, vec!["compact"]);

    let saved = chat.read_with(cx, |c, cx| c.save_defaults(cx));
    cx.foreground_executor().block_test(saved).unwrap();
    let preset = cx.read(|cx| Preset::read(&crate::core(cx).get_settings()));
    assert_eq!(preset.provider, CODEX.id);
    let codex = preset.providers.get(CODEX.id).unwrap();
    assert_eq!(codex.model.as_deref(), Some("gpt-5.5"));
    assert_eq!(codex.effort.as_deref(), Some("high"));
    assert_eq!(codex.mode.as_deref(), Some("ask"));

    let outcome = send_image(cx, "r1");
    assert!(
        matches!(outcome, WriteOutcome::Confirmed(())),
        "staged agent should accept images: {outcome:?}"
    );
    drop(dir);
}

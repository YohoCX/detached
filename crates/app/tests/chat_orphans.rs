use std::path::PathBuf;

use crate::common::*;
use detached_app::chat;
use detached_core::adapters::{ANTIGRAVITY, BLOCK, CLAUDE, Config};
use detached_core::chat_index::{self, Home};
use detached_core::{chat_settings, sessions};
use gpui_kit::{ElementId, TestAppContext, VisualTestContext};
use kernel::calls::EditSession;
use kernel::doc::Doc;
use kernel::workspace::Workspace;
use serde_json::json;

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id)?.label().map(str::to_owned)
}

fn configure_antigravity(sb: &Sandbox) {
    let fake = detached_core::testutil::bin("detached-fakes", "fake_acp");
    let claude_fake = detached_core::testutil::claude::fake()
        .display()
        .to_string();
    let config = Config {
        cli: [
            (CLAUDE.id.into(), claude_fake),
            (ANTIGRAVITY.id.into(), fake.display().to_string()),
        ]
        .into(),
        antigravity: true,
        ..Config::default()
    };
    sb.state.set_block(BLOCK, config).unwrap();
    sb.state
        .set_block(chat_settings::BLOCK, json!({"provider": "antigravity"}))
        .unwrap();
}

fn write_antigravity_transcript(sb: &Sandbox, id: &str, prompt: &str, reply: &str) {
    let logs = sb
        .path("home")
        .join(".gemini/antigravity-cli/brain")
        .join(id)
        .join(".system_generated/logs");
    std::fs::create_dir_all(&logs).unwrap();
    let rows = [
        json!({"type": "USER_INPUT", "content": format!("<USER_REQUEST>\n{prompt}\n</USER_REQUEST>")}),
        json!({"type": "PLANNER_RESPONSE", "step_index": 1, "content": reply}),
    ];
    let body = rows
        .iter()
        .map(serde_json::Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(logs.join("transcript_full.jsonl"), format!("{body}\n")).unwrap();
}

#[gpui_kit::test]
fn closing_session_and_removing_worktree_archives_antigravity_chat_and_keeps_it_readable(
    cx: &mut TestAppContext,
) {
    let mut session = String::new();
    let mut tree = String::new();
    let app = &mut open_app_with(cx, |sb| {
        layout(sb);
        configure_antigravity(sb);
        let wt = sb.root().join("console-prefix");
        tree = wt.display().to_string();
        sb.git(
            &sb.solo(),
            &["worktree", "add", "-b", "console-prefix", &tree],
        );
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let set = sessions::adopt(
            &sb.state,
            &ws,
            "Console prefix",
            std::slice::from_ref(&tree),
        )
        .unwrap();
        session = set.id;
    });

    app.workspace(|w, cx| w.switch_session(&session, cx));
    wait_until(app, |app| {
        app.workspace(|w, _| w.session_id() == session && !w.session_repos().is_empty())
    });

    app.update(|_, cx| chat::ask(tree.clone(), "say Console fixed".into(), cx));
    wait_until(app, |app| {
        app.update(|_, cx| {
            chat::find(&tree, 0, cx)
                .is_some_and(|c| c.read(cx).state(cx) == kernel::chat::State::Done)
        })
    });
    let id = app.update(|_, cx| {
        chat::find(&tree, 0, cx)
            .unwrap()
            .read(cx)
            .conversation(cx)
            .unwrap()
            .to_owned()
    });
    write_antigravity_transcript(&app.sb, &id, "say Console fixed", "Console fixed");

    let ws = app.workspace(|w, _| w.id().unwrap().to_owned());
    let scope = app.workspace(|w, _| w.scope().clone());
    let archive_task =
        app.update(|_, cx| scope.edit_session(cx, EditSession::Archive(session.clone())));
    app.foreground_executor().block_test(archive_task).unwrap();

    // Closing the session archives its antigravity chat in sessions.json and removes it from placed.
    assert!(chat_index::index(&app.sb.state)[&id].archived);
    wait_until(app, |app| {
        app.update(|_, cx| kernel::chat::placed(&ws, &session, cx).is_empty())
    });

    // Removing the worktree keeps it archived and readable read-only on the Archive page.
    let cancel = detached_core::state::Cancel::default();
    let job = sessions::Job {
        ws: &ws,
        id: &session,
        repo: &app.sb.solo().display().to_string(),
        cancel: &cancel,
        progress: &|_| {},
    };
    sessions::remove(&app.sb.state, job, false, false).unwrap();
    assert!(!PathBuf::from(&tree).exists());
    assert!(chat_index::index(&app.sb.state)[&id].archived);

    app.click("sessions.archive");
    wait_until(app, |app| {
        app.find(("sessions.archive.expand", 0usize)).is_some()
    });
    app.click(("sessions.archive.expand", 0usize));
    wait_until(app, |app| {
        label(app, ("archive.pastChat", 0usize)).is_some()
    });
    app.click(("archive.pastChat", 0usize));
    wait_until(app, |app| {
        app.find("archive.transcript").is_some()
            && label(app, ("archive.message", 1usize)).as_deref() == Some("Console fixed")
    });
}

#[gpui_kit::test]
fn reopening_a_chat_whose_folder_is_gone_opens_read_only_with_one_notice_and_prunes_commands(
    cx: &mut TestAppContext,
) {
    let mut gone = String::new();
    let id = "00000000-0000-0000-0000-000000000099".to_string();
    let app = &mut open_app_with(cx, |sb| {
        layout(sb);
        configure_antigravity(sb);
        let dir = sb.root().join("gone-worktree");
        gone = dir.display().to_string();
        write_antigravity_transcript(sb, &id, "Refactor prefix", "Prefix cleaned up");
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        std::fs::create_dir_all(&sb.state.data_dir).unwrap();
        std::fs::write(sb.state.data_dir.join(".chat-homes"), b"").unwrap();
        chat_index::created_in(&sb.state, &id, ANTIGRAVITY.id, Some(&gone)).unwrap();
        chat_index::place(
            &sb.state,
            &id,
            &gone,
            Home {
                workspace: ws,
                session: sessions::MAIN.into(),
                provider: Some(ANTIGRAVITY.id.into()),
                tab: Some(0),
                title: Some("Refactor prefix".into()),
                ..Home::default()
            },
        )
        .unwrap();
    });

    // On startup load, the orphan entry is archived on disk and excluded from live placed chats.
    let ws = app.workspace(|w, _| w.id().unwrap().to_owned());
    wait_until(app, |app| {
        app.update(|_, cx| {
            chat_index::index(kernel::core(cx))
                .get(&id)
                .is_some_and(|e| e.archived)
                && kernel::chat::placed(&ws, sessions::MAIN, cx).is_empty()
        })
    });

    // Reopening the chat whose folder is gone opens read-only from the archive with one notice.
    app.update(|_, cx| chat::resume(gone.clone(), &ANTIGRAVITY, id.clone(), cx));
    wait_until(app, |app| {
        app.find("archive.transcript").is_some()
            && label(app, ("archive.message", 1usize)).as_deref() == Some("Prefix cleaned up")
    });
    app.update(|_, cx| {
        assert!(matches!(
            Workspace::get(cx).shown(),
            Some(Doc::PastChat { id: shown, .. }) if shown == &id
        ));
        assert!(
            chat::open(cx).is_empty(),
            "gone-folder chat must never open a live chat or start an agent"
        );
        let activity = kernel::activity::Activity::global(cx).read(cx);
        let msg = activity.message.as_ref().expect("short notice shown");
        assert!(msg.text.contains("read-only from archive"));
        assert!(!msg.error);
        assert!(activity.log.is_empty());
    });

    // Restoring a saved Doc::Chat tab on a gone folder also redirects read-only without starting an agent.
    app.update(|_, cx| {
        Workspace::global(cx).update(cx, |w, cx| {
            w.show(
                Doc::Chat {
                    repo: gone.clone(),
                    n: 0,
                },
                cx,
            )
        });
    });
    wait_until(app, |app| {
        app.update(|_, cx| {
            matches!(
                Workspace::get(cx).shown(),
                Some(Doc::PastChat { id: shown, .. }) if shown == &id
            ) && chat::open(cx).is_empty()
        })
    });

    // Stale chat.commands entries for removed cwds are dropped on the next write.
    let solo = app.sb.solo().display().to_string();
    let stale_key = format!("antigravity\0{gone}");
    app.update(|_, cx| {
        kernel::ui_state::set(
            "chat.commands",
            json!({ stale_key.clone(): [{"name": "old", "description": "", "hint": ""}] }),
            cx,
        );
    });
    app.update(|_, cx| chat::ask(solo.clone(), "say hi".into(), cx));
    wait_until(app, |app| {
        app.update(|_, cx| {
            chat::find(&solo, 0, cx)
                .is_some_and(|c| c.read(cx).state(cx) == kernel::chat::State::Done)
        })
    });
    app.update(|_, cx| {
        let live = chat::find(&solo, 0, cx).unwrap();
        let current = live.read(cx).current().unwrap().clone();
        current.update(cx, |s, cx| {
            s.commands = Some(vec![]);
            cx.notify();
        });
    });
    wait_until(app, |app| {
        app.update(|_, cx| {
            let saved: serde_json::Value =
                kernel::ui_state::get("chat.commands", cx).unwrap_or_default();
            saved.get(&stale_key).is_none()
        })
    });
}

#[gpui_kit::test]
fn clicking_unmounted_saved_chat_tab_on_gone_folder_closes_it_and_opens_archive(
    cx: &mut TestAppContext,
) {
    let mut gone = String::new();
    let id = "00000000-0000-0000-0000-000000000088".to_string();
    let app = &mut open_app_with(cx, |sb| {
        layout(sb);
        configure_antigravity(sb);
        let dir = sb.root().join("gone-saved-tab");
        gone = dir.display().to_string();
        write_antigravity_transcript(sb, &id, "Saved tab prompt", "Saved tab reply");
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        std::fs::create_dir_all(&sb.state.data_dir).unwrap();
        std::fs::write(sb.state.data_dir.join(".chat-homes"), b"").unwrap();
        chat_index::created_in(&sb.state, &id, ANTIGRAVITY.id, Some(&gone)).unwrap();
        chat_index::place(
            &sb.state,
            &id,
            &gone,
            Home {
                workspace: ws.clone(),
                session: sessions::MAIN.into(),
                provider: Some(ANTIGRAVITY.id.into()),
                tab: Some(0),
                title: Some("Saved tab".into()),
                ..Home::default()
            },
        )
        .unwrap();
        let mut dock: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/dock-0.5.0.json")).unwrap();
        dock["center"]["children"][0]["children"] = json!([
            {
                "panel_name": "doc",
                "children": [],
                "info": {
                    "panel": {
                        "doc": Doc::SessionArchive,
                        "workspace": ws,
                        "session": sessions::MAIN,
                        "keep": true
                    }
                }
            },
            {
                "panel_name": "doc",
                "children": [],
                "info": {
                    "panel": {
                        "doc": Doc::Chat { repo: gone.clone(), n: 0 },
                        "workspace": ws,
                        "session": sessions::MAIN,
                        "keep": true
                    }
                }
            }
        ]);
        dock["center"]["children"][0]["info"]["tabs"]["active_index"] = json!(0);
        let key = format!("session.{ws}.{}.layout", sessions::MAIN);
        let ui = json!({
            key: {"dock": dock, "focus": 0},
        });
        write(&sb.state.config_dir, [("ui.json", ui.to_string())]);
    });

    app.click("sessions.row.main");
    app.click("sessions.fold");
    let row = gpui_kit::SharedString::from(format!("sessions.chat.{}.{gone}.0", sessions::MAIN));
    wait_until(app, |app| {
        app.find(row.clone()).is_some()
            && app.update(|_, cx| {
                chat_index::index(kernel::core(cx))
                    .get(&id)
                    .is_some_and(|e| e.archived)
            })
    });

    app.click(row.clone());
    wait_until(app, |app| {
        app.find(row.clone()).is_none()
            && app.find("archive.transcript").is_some()
            && label(app, ("archive.message", 1usize)).as_deref() == Some("Saved tab reply")
    });
    app.update(|_, cx| {
        assert!(matches!(
            Workspace::get(cx).shown(),
            Some(Doc::PastChat { id: shown, .. }) if shown == &id
        ));
        assert!(chat::open(cx).is_empty());
    });
}

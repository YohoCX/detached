//! The History page: missions of the past, their chats and what goes for good.

use std::sync::Arc;

use crate::common::*;
use crate::sessions::{checkout, label, session_menu, workspace};
use detached_app::panel;
use detached_core::drafts::Draft;
use detached_core::processes::{self, Definition};
use detached_core::{chat_index, sessions};
use gpui_kit::base::dock::{DockAreaState, PanelInfo, PanelState};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, SharedString, TestAppContext, VisualTestContext, px, size};
use kernel::calls::ScopeId;
use kernel::doc::{Doc, Location};
use kernel::remote::{LinkState, Remote};
use kernel::ui_state;
use serde_json::json;

pub fn history(cx: &mut VisualTestContext) {
    cx.click("page.history");
    wait_until(cx, |cx| cx.find("history.page").is_some());
}

/// The row of a mission by its name.
pub fn row(cx: &mut VisualTestContext, name: &str) -> Option<usize> {
    let mut names = (0usize..).map_while(|n| label(cx, ("history.mission", n)));
    names.position(|words| words.starts_with(name))
}

/// Picks `act` in the menu of a mission's row.
pub fn act(cx: &mut VisualTestContext, name: &str, act: &'static str) {
    wait_until(cx, |cx| row(cx, name).is_some());
    let n = row(cx, name).unwrap();
    cx.click(("history.more", n));
    cx.click(act);
}

/// The menu of the page, at its `act`; `inside` is a menu in it.
pub fn bulk(cx: &mut VisualTestContext, inside: Option<&'static str>, act: &'static str) {
    cx.click("history.more");
    if let Some(inside) = inside {
        cx.click(inside);
    }
    cx.click(act);
}

fn sheet(cx: &mut VisualTestContext) -> Vec<String> {
    (0usize..)
        .map_while(|n| label(cx, ("sessions.delete.line", n)))
        .collect()
}

fn filter(cx: &mut VisualTestContext, words: &str) {
    cx.update(|w, cx| w.within("history.search").click("input-state", cx));
    cx.press("secondary-a");
    cx.press("backspace");
    cx.input(words);
}

pub fn rollout(sb: &Sandbox, n: u64, path: &std::path::Path, title: &str) -> String {
    let id = format!("00000000-0000-0000-0000-{n:012}");
    let dir = sb.path("codex/archived_sessions");
    let file = format!("rollout-2026-11-23T12-00-00-{id}.jsonl");
    let meta = json!({"type": "session_meta", "payload": {"cwd": path}});
    let turn = json!({"type": "event_msg", "payload": {"type": "user_message", "message": title}});
    write(&dir, [(file.clone(), format!("{meta}\n{turn}\n"))]);
    std::fs::File::options()
        .write(true)
        .open(dir.join(file))
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(n))
        .unwrap();
    id
}

#[gpui_kit::test]
fn archive_shows_both_repos_despite_a_bad_rollout_and_hides_deleted_chats(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let home = sb.path("codex");
        sb.state
            .env
            .write()
            .unwrap()
            .vars
            .push(("CODEX_HOME".into(), home.display().to_string()));
        let api = repo(sb, "api");
        let web = repo(sb, "web");
        let archived = home.join("archived_sessions");
        let id = |n| format!("00000000-0000-0000-0000-{n:012}");
        rollout(sb, 1, &api, "API history");
        rollout(sb, 2, &web, "Web history");
        rollout(sb, 3, &web, "Deleted");
        write(
            &archived,
            [(
                format!("rollout-2026-11-23T12-00-00-{}.jsonl.zst", id(4)),
                "broken frame",
            )],
        );
        detached_core::chat_index::created(&sb.state, &id(3), "codex").unwrap();
        detached_core::chat_index::deleted(&sb.state, &id(3), "codex").unwrap();
    });
    history(cx);
    bulk(cx, None, "history.chats");
    wait_until(cx, |cx| {
        label(cx, ("archive.pastChat", 0usize)).as_deref() == Some("Web history")
            && label(cx, ("archive.pastChat", 1usize)).as_deref() == Some("API history")
            && label(cx, ("archive.error", 0usize)).is_some_and(|s| s.contains("000000000004"))
    });
    assert!(cx.find(("archive.pastChat", 2usize)).is_none());
    assert!(cx.find(("archive.error", 1usize)).is_none());
}

#[gpui_kit::test]
fn archive_reads_session_history_and_clears_only_legacy_chats(cx: &mut TestAppContext) {
    use detached_core::chat_index;
    let mut saved = String::new();
    let mut ids = vec![];
    let app = &mut open_app_with(cx, |sb| {
        sb.state
            .env
            .write()
            .unwrap()
            .vars
            .push(("CODEX_HOME".into(), sb.path("codex").display().to_string()));
        let member = checkout(sb, "api");
        let ws = workspace(sb);
        let set =
            sessions::adopt(&sb.state, &ws, "Release", &[member.display().to_string()]).unwrap();
        saved = set.id.clone();
        let (_, active) = sessions::new_mission(&sb.state, Some(&ws)).unwrap();
        let scratch = |id| {
            sessions::chat_root(&sb.state, &ws, id)
                .unwrap()
                .join("first")
        };
        let old = scratch(&saved);
        let live = scratch(&active.id);
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&live).unwrap();
        for (i, (path, title, archive)) in [
            (member, "Member history", false),
            (old, "Scratch history", false),
            (live, "Active mission history", true),
            (sb.path("repos/api"), "Legacy history", true),
        ]
        .into_iter()
        .enumerate()
        {
            let id = rollout(sb, i as u64 + 1, &path, title);
            chat_index::created_in(&sb.state, &id, "codex", path.to_str()).unwrap();
            chat_index::archive(&sb.state, &id, archive).unwrap();
            ids.push(id);
        }
        let checkout = sb.path("repos/api");
        for (n, owner_workspace, session, title) in [
            (5, ws.clone(), saved.clone(), "Release from shared checkout"),
            (6, ws.clone(), sessions::MAIN.into(), "Main history"),
            (
                7,
                sb.state.save_workspace("Other".into(), None).unwrap(),
                sessions::MAIN.into(),
                "Other history",
            ),
        ] {
            let id = rollout(sb, n, &checkout, title);
            let cwd = checkout.to_str().unwrap();
            chat_index::created_in(&sb.state, &id, "codex", Some(cwd)).unwrap();
            chat_index::archive(&sb.state, &id, true).unwrap();
            chat_index::place(
                &sb.state,
                &id,
                cwd,
                chat_index::Home {
                    workspace: owner_workspace,
                    session,
                    ..Default::default()
                },
            )
            .unwrap();
            ids.push(id);
        }
        sessions::archive(&sb.state, &ws, &saved).unwrap();
    });
    history(app);
    bulk(app, None, "history.chats");
    let chat = |cx: &mut VisualTestContext, i: usize| label(cx, ("archive.pastChat", i));
    wait_until(app, |cx| {
        chat(cx, 0).as_deref() == Some("Main history")
            && chat(cx, 1).as_deref() == Some("Legacy history")
    });
    assert!(chat(app, 2).is_none());
    app.click("archive.clear");
    app.click("history.sure.go");
    wait_until(app, |cx| cx.find("archive.clear").is_none());
    wait_until(app, |cx| chat(cx, 1).is_none());
    let index = chat_index::index(&app.sb.state);
    assert!(
        ids[..3]
            .iter()
            .chain(&ids[4..])
            .all(|id| index[id].owner.is_some())
    );
    assert!(index[&ids[3]].owner.is_none());
    app.click("history.back");

    let name = |cx: &mut VisualTestContext, words: &str| {
        cx.find("history.chat")
            .is_some_and(|e| e.value() == Some(words))
    };
    act(app, "Release", "history.read");
    wait_until(app, |cx| {
        name(cx, "Release from shared checkout")
            && label(cx, ("archive.message", 0usize)).as_deref()
                == Some("Release from shared checkout")
    });
    app.click("history.chat");
    app.click(("option", 1usize));
    wait_until(app, |cx| {
        label(cx, ("archive.message", 0usize)).as_deref() == Some("Scratch history")
    });
    assert!(app.find("archive.goOn").is_some());
    assert!(app.find("chat.send").is_none());
    assert!(
        sessions::get(&app.sb.state, &workspace(&app.sb), &saved)
            .unwrap()
            .archived
            .is_some()
    );
}

#[gpui_kit::test]
fn archive_keeps_legacy_tabs_and_opens_the_transcript_read_only(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let repo = repo(sb, "api");
        sb.commit_files(&repo, "notes", [("notes.txt", "A note\n")]);
        let root = claude(sb, &detached_core::testutil::claude::fake());
        sb.state
            .env
            .write()
            .unwrap()
            .vars
            .push(("CODEX_HOME".into(), sb.path("codex").display().to_string()));
        let real = detached_core::os::canonical(&repo).unwrap();
        let project: String = real
            .display()
            .to_string()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let id = "38d60b10-15d8-4def-a954-2ffb285421d1";
        write(
            &root.join("projects").join(project),
            [(
                format!("{id}.jsonl"),
                format!(
                    "{}\n{}\n{}\n{}\n",
                    json!({"type": "user", "uuid": "u", "parentUuid": null, "sessionId": id,
               "message": {"role": "user", "content": "What did we ship?"}}),
                    json!({"type": "assistant", "uuid": "a", "parentUuid": "u", "sessionId": id,
                    "message": {"role": "assistant", "content": [
                         {"type": "text", "text": "The API."},
                         {"type":"tool_use", "id":"tool", "name":"Read", "input":{"file_path":"notes.txt"}}
                    ]}}),
                    json!({"type": "user", "uuid":"r", "parentUuid":"a", "sessionId":id,
                        "message":{"role":"user", "content":[{"type":"tool_result", "tool_use_id":"tool",
                        "content":"Recorded release notes"}]}}),
                    json!({"type": "custom-title", "customTitle": "Release history", "sessionId": id}),
                ),
            )],
        );
        let file = Doc::File(Location {
            repo: repo.display().to_string(),
            rev: None,
            path: "README.md".into(),
            line: None,
            doc: None,
        });
        let mut layout: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/dock-0.5.0.json")).unwrap();
        layout["center"]["children"][0]["children"] = json!([
            {"panel_name": "doc", "children": [], "info": {"panel": {"doc": file, "keep": true}}}
        ]);
        layout["center"]["children"][0]["info"]["tabs"]["active_index"] = json!(0);
        let ui = json!({"dock.layout": layout, "future.key": {"keep": true}});
        write(&sb.state.config_dir, [("ui.json", ui.to_string())]);
        sb.state.set_block("future", json!({"option": 7})).unwrap();
    });
    assert!(cx.find("doc.file.README.md").is_none());
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "session.switch"));
    cx.input("Release history");
    assert!(
        !(0..8usize).any(|i| label(cx, ("palette.row", i)).as_deref() == Some("Release history"))
    );
    cx.press("escape");
    history(cx);
    bulk(cx, None, "history.chats");
    assert_eq!(
        label(cx, ("archive.savedTab", 0usize)).as_deref(),
        Some("README.md")
    );
    cx.click(("archive.savedTab", 0usize));
    wait_until(cx, |cx| cx.find("markdown").is_some());
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("markdown").visible());
    });
    assert!(cx.find("viewer.md").is_none(), "it is only read");
    crate::common::act(cx, "markdown.preview");
    let source = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            let editor = w.within("viewer.code").find("input-state");
            editor.value().map(String::from)
        })
    };
    let before = source(cx).unwrap();
    cx.input("do not save");
    assert_eq!(source(cx).as_deref(), Some(before.as_str()));
    history(cx);
    wait_until(cx, |cx| {
        label(cx, ("archive.pastChat", 0usize)).as_deref() == Some("Release history")
    });
    cx.click(("archive.pastChat", 0usize));
    wait_until(cx, |cx| {
        label(cx, ("archive.message", 1usize)).as_deref() == Some("The API.")
    });
    assert!(cx.find("archive.transcript").is_some());
    assert!(cx.find("chat.send").is_none());
    cx.click(("archive.work", 2usize));
    assert_eq!(
        label(cx, ("archive.step", 0usize)).as_deref(),
        Some("Read notes.txt")
    );
    let loc = Location {
        repo: cx.workspace(|w, cx| w.view(cx).repos()[0].path.clone()),
        rev: None,
        path: "notes.txt".into(),
        line: None,
        doc: None,
    };
    cx.update(|_, cx| detached_app::files::open(cx, loc));
    wait_until(cx, |cx| cx.find("doc.file.notes.txt").is_some());
    close_tab(cx, "doc.file.notes.txt");
    wait_until(cx, |cx| cx.find("doc.file.notes.txt").is_none());
    let future: Option<serde_json::Value> = cx.update(|_, cx| ui_state::get("future.key", cx));
    assert_eq!(future, Some(json!({"keep": true})));
    assert_eq!(
        cx.settings(|s| s.block::<serde_json::Value>("future")),
        Some(json!({"option": 7}))
    );
}

#[gpui_kit::test]
fn an_archived_council_task_opens_a_read_only_round_and_history_errors_are_visible(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        let repo = repo(sb, "api");
        let codex = sb.path("codex");
        std::fs::write(&codex, "").unwrap();
        sb.state
            .env
            .write()
            .unwrap()
            .vars
            .push(("CODEX_HOME".into(), codex.display().to_string()));
        let record = detached_core::council::record::Record::create(
            &repo.join(".git/detached/panels/topic/round"),
        )
        .unwrap();
        record
            .append(
                0,
                &detached_core::council::record::Event::Kept {
                    participant: "finder".into(),
                    branch: "kept".into(),
                    dirty: false,
                },
            )
            .unwrap();
        let doc = Doc::CouncilTask {
            repo: repo.display().to_string(),
            task: "topic".into(),
        };
        let mut layout: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/dock-0.5.0.json")).unwrap();
        layout["center"]["children"][0]["children"] = json!([
            {"panel_name": "doc", "children": [], "info": {"panel": {"doc": doc, "keep": true}}}
        ]);
        layout["center"]["children"][0]["info"]["tabs"]["active_index"] = json!(0);
        write(
            &sb.state.config_dir,
            [("ui.json", json!({"dock.layout": layout}).to_string())],
        );
    });
    history(cx);
    bulk(cx, None, "history.chats");
    wait_until(cx, |cx| {
        label(cx, ("archive.error", 0usize)).is_some_and(|s| s.contains("Codex"))
    });
    cx.click(("archive.savedTab", 0usize));
    wait_until(cx, |cx| cx.find("council.task.open.round").is_some());
    assert!(cx.find("council.task.next").is_none());
    cx.click("council.task.open.round");
    wait_until(cx, |cx| {
        label(cx, ("council.kept", 0usize)).as_deref() == Some("finder kept kept")
    });
    assert!(cx.find(("council.discard", 0usize)).is_none());
    assert!(cx.find(("council.merge", 0usize)).is_none());
    assert!(
        cx.sb
            .path("repos/api/.git/detached/council/topic/round/events.jsonl")
            .is_file()
    );
}

#[gpui_kit::test]
fn a_live_mission_is_deleted_from_its_menus_once_nothing_runs_in_it(cx: &mut TestAppContext) {
    let (mut ids, mut trees) = (vec![], vec![]);
    let app = &mut open_app_with(cx, |sb| {
        for name in ["web", "api"] {
            let tree = checkout(sb, name);
            let command = match cfg!(windows) {
                true => "ping -n 60 127.0.0.1 >NUL",
                false => "sleep 60",
            };
            let serve = Definition {
                name: "serve".into(),
                command: command.into(),
                ..Default::default()
            };
            processes::save(&sb.state, &tree, &serve).unwrap();
            let paths = [tree.display().to_string()];
            let set = sessions::adopt(&sb.state, &workspace(sb), name, &paths).unwrap();
            ids.push(set.id);
            trees.push(tree);
        }
    });
    let ws = workspace(&app.sb);
    let row_of = |id: &str| SharedString::from(format!("sessions.row.{id}"));
    let confirm = "sessions.delete.confirm";
    open_all(app);
    app.click("mission.more");
    wait_until(app, |cx| cx.find("session.adopt").is_some());
    assert!(app.find("delete").is_none(), "all repositories stay");
    app.press("escape");

    app.click(row_of(&ids[0]));
    let path = trees[0].display().to_string();
    app.update(|_, cx| kernel::proc::start(cx, &path, "serve", false).detach());
    let running = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            kernel::proc::get(cx, &path, "serve").is_some_and(|p| p.read(cx).running())
        })
    };
    wait_until(app, running);
    session_menu(app, "delete");
    wait_until(app, |cx| {
        cx.find(confirm).is_some_and(|e| e.disabled() != Some(true)) && !sheet(cx).is_empty()
    });
    let lines = sheet(app).join("\n");
    for words in [
        "the worktree",
        "chats go for good",
        "A line stays in History",
    ] {
        assert!(lines.contains(words), "{words}: {lines}");
    }
    app.click(confirm);
    assert!(app.find("sessions.delete.error").is_some());
    assert!(trees[0].exists() && sessions::get(&app.sb.state, &ws, &ids[0]).is_ok());
    app.update(|_, cx| kernel::proc::stop(cx, &path, "serve", false).detach());
    wait_until(app, |cx| !running(cx));
    app.click(confirm);
    wait_until(app, |cx| cx.find("sessions.delete").is_none());
    assert!(!trees[0].exists() && sessions::get(&app.sb.state, &ws, &ids[0]).is_err());
    wait_until(app, |cx| cx.find(row_of(&ids[0])).is_none());
    assert!(app.workspace(|w, cx| w.view(cx).session_id() == sessions::MAIN));

    app.update(|w, cx| w.right_click(row_of(&ids[1]), cx));
    wait_until(app, |cx| cx.find("delete").is_some());
    app.click("delete");
    wait_until(app, |cx| !sheet(cx).is_empty());
    app.click("sessions.delete.cancel");
    assert!(app.find("sessions.delete").is_none() && trees[1].exists());

    history(app);
    wait_until(app, |cx| {
        row(cx, "web").is_some_and(|n| {
            label(cx, ("history.mission", n)).is_some_and(|l| l.contains("Deleted"))
        })
    });
}

#[gpui_kit::test]
fn deleting_a_mission_names_unsaved_files_and_keeps_them_as_drafts(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        let tree = checkout(sb, "web");
        let paths = [tree.display().to_string()];
        let set = sessions::adopt(&sb.state, &workspace(sb), "web", &paths).unwrap();
        of = Some((set.id, tree));
    });
    let (id, tree) = of.unwrap();
    let written = |cx: &mut VisualTestContext| {
        find_in(cx, "viewer.code", "input-state").and_then(|e| e.value().map(String::from))
    };
    app.click(SharedString::from(format!("sessions.row.{id}")));
    let file = Doc::File(Location {
        repo: tree.display().to_string(),
        rev: None,
        path: "web-topic.txt".into(),
        line: None,
        doc: None,
    });
    app.update(|w, cx| panel::open_doc(file, w, cx));
    wait_until(app, |cx| {
        written(cx).as_deref() == Some("Session scope marker")
    });
    crate::common::act(app, "file.edit");
    app.press("secondary-a");
    app.input("Unsaved words");
    wait_until(app, |cx| written(cx).as_deref() == Some("Unsaved words"));

    session_menu(app, "delete");
    wait_until(app, |cx| {
        let lines = sheet(cx);
        lines
            .iter()
            .any(|l| l.starts_with("web-topic.txt is not saved"))
    });
    app.click("sessions.delete.confirm");
    wait_until(app, |_| !tree.exists());
    wait_until(app, |cx| {
        notice(cx, "web-topic.txt is kept as a draft").is_some()
    });
    let kept = notice(app, "web-topic.txt is kept as a draft").unwrap();
    app.update(|w, cx| w.within(kept).click("notice.act", cx));
    wait_until(app, |cx| written(cx).as_deref() == Some("Unsaved words"));
}

#[gpui_kit::test]
fn deleting_a_mission_not_opened_since_a_restart_names_its_drafts(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        let tree = checkout(sb, "web");
        let ws = workspace(sb);
        let set = sessions::adopt(&sb.state, &ws, "web", &[tree.display().to_string()]).unwrap();
        let tab = |name: &str| {
            let doc = Doc::Loose(tree.join(name).display().to_string());
            let tab = json!({"doc": doc, "keep": true, "workspace": ws, "session": set.id});
            PanelState {
                info: PanelInfo::panel(tab),
                ..PanelState::new("doc")
            }
        };
        let dock = DockAreaState {
            version: Some(2),
            ..DockAreaState::default()
        };
        let files = json!({"tabs": [tab("web-topic.txt"), tab("saved.txt")], "shown": 0});
        let layout = json!({"dock": dock, "focus": 0, "files": files});
        let ui = json!({format!("session.{ws}.{}.layout", set.id): layout});
        write(&sb.state.config_dir, [("ui.json", ui.to_string())]);
        let draft = Draft {
            text: "Unsaved words".into(),
            base: Some("Session scope marker".into()),
        };
        let key = ScopeId::local(ws).draft_key(tree.join("web-topic.txt"));
        key.save(&sb.state.data_dir, &draft).unwrap();
        of = Some((set.id, tree));
    });
    let (id, tree) = of.unwrap();
    let row = SharedString::from(format!("sessions.row.{id}"));
    wait_until(app, |cx| cx.find(row.clone()).is_some());
    app.update(|w, cx| w.right_click(row, cx));
    wait_until(app, |cx| cx.find("delete").is_some());
    app.click("delete");
    wait_until(app, |cx| !sheet(cx).is_empty());
    let lines = sheet(app).join("\n");
    assert!(lines.contains("web-topic.txt is not saved"), "{lines}");
    assert!(!lines.contains("saved.txt"), "{lines}");
    app.click("sessions.delete.confirm");
    wait_until(app, |cx| {
        notice(cx, "web-topic.txt is kept as a draft").is_some()
    });
    assert!(!tree.exists());
}

#[gpui_kit::test]
fn archive_previews_then_deletes_a_session_keeping_a_dirty_one(cx: &mut TestAppContext) {
    let mut ids = vec![];
    let mut trees = vec![];
    let app = &mut open_app_with(cx, |sb| {
        let ws = workspace(sb);
        // The list shows the newest first, and equal seconds by name: api is first either way.
        for name in ["web", "api"] {
            let tree = checkout(sb, name);
            let set = sessions::adopt(&sb.state, &ws, name, &[tree.display().to_string()]).unwrap();
            sessions::archive(&sb.state, &ws, &set.id).unwrap();
            ids.push(set.id);
            trees.push(tree);
        }
        std::fs::write(trees[0].join("draft"), "keep").unwrap();
    });
    let ws = workspace(&app.sb);
    history(app);
    act(app, "api", "history.delete");
    wait_until(app, |cx| ready(cx, "sessions.delete.confirm"));
    assert!(
        trees[0].exists() && trees[1].exists(),
        "the preview removes nothing"
    );
    app.click("sessions.delete.confirm");
    wait_until(app, |cx| {
        row(cx, "api").is_some_and(|n| {
            label(cx, ("history.mission", n)).is_some_and(|l| l.contains("Deleted"))
        })
    });
    assert!(sessions::get(&app.sb.state, &ws, &ids[1]).is_err());
    assert!(!trees[1].exists());
    assert!(sessions::get(&app.sb.state, &ws, &ids[0]).is_ok());

    act(app, "web", "history.delete");
    wait_until(app, |cx| sheet(cx).len() > 1);
    let lines = sheet(app);
    assert!(
        lines.iter().any(|l| l.contains("stays with its branch")),
        "{lines:?}"
    );
    assert!(
        app.find("sessions.delete.confirm").is_none(),
        "nothing goes"
    );
    app.click("sessions.delete.cancel");
    assert!(trees[0].join("draft").exists());

    // The line of a deleted mission says what it was, and goes when it is erased.
    let n = row(app, "api").unwrap();
    app.click(("history.mission", n));
    assert!(label(app, "history.when").is_some_and(|l| l.contains("deleted")));
    assert!(label(app, "history.where").is_some_and(|l| l.contains("api")));
    assert!(app.find("history.bringBack").is_none());
    app.click("history.erase");
    app.click("history.sure.go");
    wait_until(app, |cx| {
        row(cx, "web").is_some() && row(cx, "api").is_none()
    });
}

#[gpui_kit::test]
fn archive_delete_all_removes_shown_sessions_including_ignored_only_worktrees(
    cx: &mut TestAppContext,
) {
    let mut ids = vec![];
    let mut trees = vec![];
    let app = &mut open_app_with(cx, |sb| {
        let ws = workspace(sb);
        for name in ["alpha", "beta", "gamma"] {
            let tree = checkout(sb, name);
            if name == "alpha" {
                sb.commit(&tree, ".gitignore", "node_modules/\ndist/\n", "ignore");
                std::fs::create_dir_all(tree.join("node_modules/pkg")).unwrap();
                std::fs::write(tree.join("node_modules/pkg/index.js"), "").unwrap();
                std::fs::create_dir_all(tree.join("dist")).unwrap();
                std::fs::write(tree.join("dist/app.js"), "").unwrap();
            }
            let set = sessions::adopt(&sb.state, &ws, name, &[tree.display().to_string()]).unwrap();
            sessions::archive(&sb.state, &ws, &set.id).unwrap();
            ids.push(set.id);
            trees.push(tree);
        }
    });
    let ws = workspace(&app.sb);
    history(app);
    wait_until(app, |cx| row(cx, "gamma").is_some());

    // Only what the filters leave in the list is deleted.
    filter(app, "apa");
    wait_until(app, |cx| row(cx, "beta").is_none());
    bulk(app, Some("history.deleteOld"), "history.deleteAll");
    wait_until(app, |cx| ready(cx, "sessions.delete.confirm"));
    let lines = sheet(app);
    assert!(
        lines.iter().any(|l| l.contains("2 ignored paths")),
        "expected ignored count in confirmation: {lines:?}"
    );
    app.click("sessions.delete.confirm");
    let gone = |app: &mut TestApp, n: usize| {
        let TestApp { cx, sb } = app;
        wait_until(cx, |_| sessions::get(&sb.state, &ws, &ids[n]).is_err());
    };
    gone(app, 0);
    assert!(!trees[0].exists());
    assert!(sessions::get(&app.sb.state, &ws, &ids[1]).is_ok());
    assert!(sessions::get(&app.sb.state, &ws, &ids[2]).is_ok());
    wait_until(app, |cx| {
        label(cx, ("history.mission", 0usize)).is_some_and(|l| l.contains("Deleted"))
    });

    filter(app, "");
    wait_until(app, |cx| row(cx, "beta").is_some());
    bulk(app, Some("history.deleteOld"), "history.deleteAll");
    wait_until(app, |cx| ready(cx, "sessions.delete.confirm"));
    app.click("sessions.delete.confirm");
    gone(app, 1);
    gone(app, 2);
    assert!(!trees[1].exists() && !trees[2].exists());
}

#[gpui_kit::test]
fn of_several_deleted_the_one_that_fails_is_said_and_the_rest_goes(cx: &mut TestAppContext) {
    let mut ids = vec![];
    let app = &mut open_app_with(cx, |sb| {
        let ws = workspace(sb);
        for name in ["alpha", "beta"] {
            let tree = checkout(sb, name).display().to_string();
            let set = sessions::adopt(&sb.state, &ws, name, &[tree]).unwrap();
            sessions::archive(&sb.state, &ws, &set.id).unwrap();
            ids.push(set.id);
        }
    });
    let ws = workspace(&app.sb);
    history(app);
    wait_until(app, |cx| row(cx, "beta").is_some());
    bulk(app, Some("history.deleteOld"), "history.deleteAll");
    wait_until(app, |cx| ready(cx, "sessions.delete.confirm"));
    let missions = app.sb.state.data_dir.join("workspaces").join(&ws);
    std::fs::remove_dir_all(missions.join("sessions").join(&ids[0])).unwrap();
    app.click("sessions.delete.confirm");
    wait_until(app, |cx| cx.find("sessions.delete").is_none());
    assert!(notice(app, "no longer exists").is_some());
    assert!(sessions::get(&app.sb.state, &ws, &ids[1]).is_err());
}

#[gpui_kit::test]
fn archive_remove_all_worktrees_removes_clean_and_ignored_trees_and_keeps_sessions(
    cx: &mut TestAppContext,
) {
    let mut ids = vec![];
    let mut trees = vec![];
    let app = &mut open_app_with(cx, |sb| {
        let ws = workspace(sb);
        for name in ["web", "api"] {
            let tree = checkout(sb, name);
            if name == "web" {
                sb.commit(&tree, ".gitignore", "node_modules/\n", "ignore");
                std::fs::create_dir_all(tree.join("node_modules/pkg")).unwrap();
                std::fs::write(tree.join("node_modules/pkg/index.js"), "").unwrap();
            } else {
                std::fs::write(tree.join("draft.txt"), "keep").unwrap();
            }
            let set = sessions::adopt(&sb.state, &ws, name, &[tree.display().to_string()]).unwrap();
            sessions::archive(&sb.state, &ws, &set.id).unwrap();
            ids.push(set.id);
            trees.push(tree);
        }
    });
    let ws = workspace(&app.sb);
    history(app);
    wait_until(app, |cx| row(cx, "web").is_some());
    bulk(app, None, "history.removeAll");
    wait_until(app, |cx| ready(cx, "trees.go"));
    let says = [0usize, 1].map(|at| label(app, ("trees.row", at)).unwrap());
    let of = |name: &str| says.iter().find(|s| s.contains(name)).unwrap();
    let web = of("the mission web");
    assert!(web.contains("clean · 1 ignored path"), "{web}");
    assert!(of("the mission api").contains("untracked file"), "{says:?}");
    assert_eq!(label(app, "trees.go").as_deref(), Some("Remove 1"));
    app.click("trees.go");
    wait_until(app, |_| !trees[0].exists());
    assert!(trees[1].join("draft.txt").exists());
    assert!(sessions::get(&app.sb.state, &ws, &ids[0]).is_ok());
    assert!(sessions::get(&app.sb.state, &ws, &ids[1]).is_ok());
    wait_until(app, |cx| {
        label(cx, "trees.cancel").as_deref() == Some("Cancel")
    });
    app.click("trees.cancel");

    // What changed after it was looked at stays, with the reason and its changes told anew.
    std::fs::remove_file(trees[1].join("draft.txt")).unwrap();
    bulk(app, None, "history.removeAll");
    wait_until(app, |cx| ready(cx, "trees.go"));
    std::fs::write(trees[1].join("draft.txt"), "dirty again").unwrap();
    app.click("trees.go");
    let error = |cx: &mut VisualTestContext| {
        let rows = 0usize..2;
        rows.into_iter()
            .find_map(|at| label(cx, ("trees.error", at)))
    };
    wait_until(app, |cx| error(cx).is_some());
    assert!(error(app).unwrap().contains("has changes"));
    assert!(trees[1].exists());
}

#[gpui_kit::test]
fn missions_of_the_past_are_filtered_read_and_brought_back(cx: &mut TestAppContext) {
    let mut set = None;
    let app = &mut open_app_with(cx, |sb| {
        let ws = workspace(sb);
        for name in ["api", "web"] {
            let tree = checkout(sb, name);
            let made = sessions::adopt(
                &sb.state,
                &ws,
                &format!("{name} work"),
                &[tree.display().to_string()],
            )
            .unwrap();
            if name == "web" {
                sessions::archive(&sb.state, &ws, &made.id).unwrap();
                set = Some(made);
            }
        }
    });
    let set = set.unwrap();
    history(app);
    wait_until(app, |cx| {
        row(cx, "api work").is_some() && row(cx, "web work").is_some()
    });
    let words = label(app, "history.total").unwrap();
    assert!(words.starts_with("2 missions"), "{words}");
    assert!(
        app.find("history.machine").is_none(),
        "there is one machine"
    );

    let pick = |cx: &mut VisualTestContext, select: &'static str, n: usize| {
        cx.click(select);
        cx.click(("option", n));
    };
    pick(app, "history.state", 2);
    assert!(row(app, "api work").is_none() && row(app, "web work").is_some());
    pick(app, "history.state", 3);
    assert!(app.find(("history.mission", 0usize)).is_none());
    pick(app, "history.state", 0);
    pick(app, "history.repository", 1);
    assert!(row(app, "api work").is_some() && row(app, "web work").is_none());
    pick(app, "history.repository", 0);

    let n = row(app, "web work").unwrap();
    app.click(("history.mission", n));
    wait_until(app, |cx| cx.find("history.reader").is_some());
    history(app);
    assert!(
        app.find("history.reader").is_none(),
        "the menu goes to the list"
    );
    app.click(("history.mission", n));
    wait_until(app, |cx| cx.find("history.reader").is_some());
    assert!(label(app, "history.when").is_some_and(|l| l.contains("archived")));
    app.click("history.bringBack");
    wait_until(app, |cx| {
        cx.workspace(|w, cx| w.view(cx).session_id() == set.id)
    });
    assert!(app.find("history.page").is_none());

    history(app);
    wait_until(app, |cx| row(cx, "api work").is_some());
    let n = row(app, "api work").unwrap();
    app.click(("history.mission", n));
    wait_until(app, |cx| {
        cx.workspace(|w, cx| w.view(cx).session_name() == "api work")
    });
    assert!(app.find("history.page").is_none());
}

#[gpui_kit::test]
fn a_past_chat_goes_on_as_a_new_mission(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let repo = repo(sb, "api");
        let home = sb.path("codex").display().to_string();
        sb.state
            .env
            .write()
            .unwrap()
            .vars
            .push(("CODEX_HOME".into(), home));
        rollout(sb, 1, &repo, "How do we ship it?");
    });
    history(app);
    bulk(app, None, "history.chats");
    wait_until(app, |cx| cx.find(("archive.pastChat", 0usize)).is_some());
    app.click(("archive.pastChat", 0usize));
    wait_until(app, |cx| cx.find(("archive.message", 0usize)).is_some());
    app.click("archive.goOn");
    wait_until(app, |cx| {
        cx.workspace(|w, cx| w.view(cx).session_name() == "How do we ship it?")
    });
    let set = app.workspace(|w, cx| w.view(cx).session_id().to_owned());
    let chats = sessions::chat_root(&app.sb.state, &workspace(&app.sb), &set).unwrap();
    let chat = std::fs::read_dir(chats).unwrap().next().unwrap().unwrap();
    let text = std::fs::read_to_string(chat.path().join(kernel::calls::EARLIER)).unwrap();
    assert!(text.contains("How do we ship it?"), "{text}");
}

#[gpui_kit::test]
fn a_name_keeps_its_room_in_a_narrow_page(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let tree = checkout(sb, "api");
        let name = "Extremely Long Mission Name For A Narrow Page Of History";
        let trees = [tree.display().to_string()];
        let made = sessions::adopt(&sb.state, &workspace(sb), name, &trees).unwrap();
        sessions::archive(&sb.state, &workspace(sb), &made.id).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(640.)));
    history(app);
    wait_until(app, |cx| row(cx, "Extremely").is_some());
    for width in [860., 640.] {
        app.simulate_resize(size(px(width), px(640.)));
        settle(app);
        let mut bounds = |id: ElementId| app.find(id).unwrap().bounds();
        let page = bounds("history.page".into());
        let name = bounds(("history.mission", 0usize).into());
        let more = bounds(("history.more", 0usize).into());
        assert!(name.size.width >= px(100.), "{name:?}");
        assert!(more.right() <= page.right() + px(1.), "{more:?} {page:?}");
    }
}

#[gpui_kit::test]
fn missions_of_a_host_are_listed_and_read(cx: &mut TestAppContext) {
    let host = cx.new_app();
    let sb = Sandbox::new();
    let tree = checkout(&sb, "peer").display().to_string();
    sb.state
        .add_folder(None, sb.path("repos").display().to_string())
        .unwrap();
    let home = workspace(&sb);
    let set = sessions::adopt(&sb.state, &home, "Host mission", &[tree]).unwrap();
    let codex = ("CODEX_HOME".into(), sb.path("codex").display().to_string());
    sb.state.env.write().unwrap().vars.push(codex);
    let folder = sessions::chat_root(&sb.state, &home, &set.id)
        .unwrap()
        .join("first");
    std::fs::create_dir_all(&folder).unwrap();
    let past = rollout(&sb, 1, &folder, "Said on the host");
    chat_index::created_in(&sb.state, &past, "codex", folder.to_str()).unwrap();
    sessions::archive(&sb.state, &home, &set.id).unwrap();
    let Sandbox { dir: _host, state } = sb;
    let core = Arc::new(state);
    host.update(|cx| kernel::init(core.clone(), cx));

    let app = &mut open_app_with(cx, |sb| drop(repo(sb, "api")));
    app.simulate_resize(size(px(1400.), px(900.)));
    let remote = host.read(|server| {
        app.update(|_, cx| Remote::loopback("host".into(), home.clone(), server, cx))
    });
    wait_until(app, |app| {
        app.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let scope = app.update(|_, cx| remote.read(cx).scope().id().clone());
    app.workspace(|w, cx| w.switch_scope(&scope, cx));
    history(app);
    act(app, "Host mission", "history.read");
    assert!(app.find("history.reader").is_some());
    wait_until(app, |cx| {
        label(cx, ("archive.message", 0usize)).as_deref() == Some("Said on the host")
    });
    app.click("history.back");
    assert!(app.find("history.machine").is_some());

    act(app, "Host mission", "history.bringBack");
    wait_until(app, |_| {
        sessions::get(&core, &home, &set.id).is_ok_and(|s| s.archived.is_none())
    });
}

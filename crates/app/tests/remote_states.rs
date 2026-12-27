use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use crate::common::*;
use detached_app::remote;
use detached_core::api;
use detached_core::error::Error;
use futures::channel::mpsc;
use futures::{SinkExt, StreamExt};
use gpui_kit::{ElementId, TestAppContext, VisualTestContext};
use kernel::calls::{self, Pipe};
use kernel::remote::{LinkState, Remote, Version};

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|e| e.label().map(String::from))
}

fn desc(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|e| e.description().map(String::from))
}

/// What the menu's foot says of the machine: its name and how the link is.
fn machine(cx: &mut VisualTestContext) -> (String, String) {
    let (name, link) = (label(cx, "menu.machine"), desc(cx, "menu.machine"));
    (name.unwrap(), link.unwrap_or_default())
}

fn linked(name: &str, link: &str) -> (String, String) {
    (name.into(), link.into())
}

fn frame(value: &impl serde::Serialize) -> Vec<u8> {
    let mut bytes = vec![0; 4];
    serde_json::to_writer(&mut bytes, value).unwrap();
    let len = bytes.len() - 4;
    bytes[..4].copy_from_slice(&(len as u32).to_be_bytes());
    bytes
}

fn boot_host(
    cx: &mut TestAppContext,
    seed: impl FnOnce(&Sandbox),
) -> (TestAppContext, tempfile::TempDir, String) {
    let host = cx.new_app();
    let sb = Sandbox::new();
    let folder = sb.path("repos");
    std::fs::create_dir(&folder).unwrap();
    api::add_folder(&sb.state, None, folder.display().to_string()).unwrap();
    seed(&sb);
    let workspace = api::get_settings(&sb.state).workspaces[0].id.clone();
    let Sandbox { dir, state } = sb;
    let core = Arc::new(state);
    host.executor().allow_parking();
    host.update(|cx| kernel::init(core, cx));
    (host, dir, workspace)
}

#[gpui_kit::test]
fn interrupted_finish_resumes_the_hosts_journal_after_client_restart(cx: &mut TestAppContext) {
    check_lost_finish_reply(cx, false);
}

#[gpui_kit::test]
fn retry_after_a_lost_final_finish_reply_only_reads_the_completed_journal(cx: &mut TestAppContext) {
    check_lost_finish_reply(cx, true);
}

fn check_lost_finish_reply(cx: &mut TestAppContext, final_reply: bool) {
    use detached_core::sessions::{self, finish};

    let (mut session, mut name) = Default::default();
    let (host, _profile, ws) = boot_host(cx, |sb| {
        let workspace = sb.state.get_settings().workspaces[0].id.clone();
        let set = sessions::new_mission(&sb.state, Some(&workspace))
            .unwrap()
            .1;
        (session, name) = (set.id, set.name);
    });
    let host_core = host.read(|cx| kernel::core(cx).clone());
    let mut app = open_app(cx);
    let local_workspace = app.workspace(|w, cx| w.view(cx).scope().id().workspace.clone());
    let interrupt = Rc::new(Cell::new(false));
    let armed = interrupt.clone();
    let write_count = Rc::new(Cell::new(0));
    let writes = write_count.clone();
    let (pipes_tx, mut pipes_rx) = mpsc::unbounded::<(Pipe, bool)>();
    let _accept = host.update(|cx| {
        let writes = writes.clone();
        kernel::spawn(cx, async move |cx| {
            while let Some((mut pipe, arm)) = pipes_rx.next().await {
                if arm {
                    let writes = writes.clone();
                    cx.update(|cx| {
                        kernel::spawn(cx, async move |cx| {
                            let Some(start) = pipe.rx.next().await else {
                                return;
                            };
                            let request: serde_json::Value =
                                serde_json::from_slice(&start[4..]).unwrap();
                            let record_step =
                                request.pointer("/start/call/editFinish/Record").is_some();
                            if record_step {
                                writes.set(writes.get() + 1);
                            }
                            let (mut upstream, host) = Pipe::pair();
                            let _serving = cx.update(|cx| calls::serve_local(cx, host));
                            upstream.tx.send(start).await.unwrap();
                            while let Some(reply) = upstream.rx.next().await {
                                let response: serde_json::Value =
                                    serde_json::from_slice(&reply[4..]).unwrap();
                                // Lose the acknowledgement only after the host has journaled its first step.
                                if record_step
                                    && response
                                        .pointer("/reply/finishRecord")
                                        .is_some_and(|r| !final_reply || !r["completed"].is_null())
                                {
                                    break;
                                }
                                if pipe.tx.send(reply).await.is_err() {
                                    break;
                                }
                            }
                        })
                        .detach();
                    });
                } else {
                    cx.update(|cx| calls::serve_local(cx, pipe)).detach();
                }
            }
        })
    });
    let remote = app.update(|_, cx| {
        Remote::connect(
            "finish-host".into(),
            ws.clone(),
            move || {
                let (client, pipe) = Pipe::pair();
                std::future::ready(
                    pipes_tx
                        .unbounded_send((pipe, armed.get()))
                        .map(|()| client)
                        .map_err(|_| Error::Other("host closed".into())),
                )
            },
            cx,
        )
    });
    wait_until(&mut app, |app| {
        app.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    app.update(|_, cx| remote::switch_to_host(remote.clone(), cx));
    wait_until(&mut app, |app| {
        app.workspace(|w, cx| {
            w.view(cx)
                .sessions_in(w.view(cx).scope().id())
                .iter()
                .any(|s| s.id == session)
        })
    });
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "work.finishAll"));
    wait_until(&mut app, |app| app.find("work.finish.start").is_some());
    app.click("work.finish.words");
    app.click(("work.finish.summary", 0usize));
    app.input("Kept over a restart");
    interrupt.set(true);
    wait_until(&mut app, |app| ready(app, "work.finish.start"));
    app.click("work.finish.start");
    wait_until(&mut app, |app| app.find("work.finish.error").is_some());
    let before = finish::list(&host_core, &ws).unwrap().remove(0);
    if final_reply {
        assert!(before.completed.is_some());
        let total = write_count.get();
        assert_eq!(total, before.jobs.len());
        assert_eq!(
            label(&mut app, "work.finish.start").as_deref(),
            Some("Go on")
        );
        app.click("work.finish.start");
        wait_until(&mut app, |app| app.find("work.finish.start").is_none());
        assert!(app.find("work.finish.error").is_none());
        assert_eq!(
            write_count.get(),
            total,
            "Retry wrote a step already confirmed by the host"
        );
        let records = finish::list(&host_core, &ws).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].completed, before.completed);
        assert_eq!(records[0].id, before.id);
        return;
    }
    assert!(before.completed.is_none());
    assert_eq!(before.results.len(), 1);
    assert!(matches!(
        before.results.get(&format!("archive:{session}")),
        Some(finish::Outcome::Confirmed(_))
    ));
    assert!(
        sessions::get(&host_core, &ws, &session)
            .unwrap()
            .archived
            .is_some()
    );
    assert!(
        before
            .jobs
            .iter()
            .any(|job| matches!(job, finish::Job::Archive { session: id, .. } if *id == session))
    );
    let TestApp { cx: old_window, sb } = app;
    drop(old_window);
    drop(remote);
    let mut restarted = cx.new_app();
    let mut app = boot_app(&mut restarted, &sb);
    let online = host.read(|server| {
        app.update(|_, cx| Remote::loopback("finish-host".into(), ws.clone(), server, cx))
    });
    wait_until(&mut app, |app| {
        app.update(|_, cx| online.read(cx).state() == &LinkState::Online)
    });
    app.update(|_, cx| remote::switch_to_host(online.clone(), cx));
    history(&mut app);
    history_act(&mut app, &name, "history.read");
    wait_until(&mut app, |app| {
        label(app, "history.note").is_some_and(|note| note.contains("Kept over a restart"))
    });
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "work.finishAll"));
    wait_until(&mut app, |app| {
        label(app, "work.finish.start").as_deref() == Some("Go on")
    });
    wait_until(&mut app, |app| ready(app, "work.finish.start"));
    app.click("work.finish.start");
    wait_until(&mut app, |_| {
        finish::list(&host_core, &ws)
            .is_ok_and(|r| r.first().is_some_and(|r| r.completed.is_some()))
    });
    let records = finish::list(&host_core, &ws).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].id, before.id);
    assert!(
        sessions::get(&host_core, &ws, &session)
            .unwrap()
            .archived
            .is_some()
    );
    assert!(
        finish::list(&sb.state, &local_workspace)
            .unwrap()
            .is_empty()
    );
}

#[gpui_kit::test]
fn a_machine_that_has_not_answered_yet_is_said_to_connect(cx: &mut TestAppContext) {
    let mut cx = open_app_with(cx, |sb| {
        repo(sb, "local-app");
    });

    let held = Rc::new(RefCell::new(Vec::<Pipe>::new()));
    let hold = held.clone();
    let pending = cx.update(|_, cx| {
        let remote = Remote::connect(
            "pending-host".into(),
            "ws".into(),
            move || {
                let (client, server) = Pipe::pair();
                hold.borrow_mut().push(server);
                std::future::ready(Ok(client))
            },
            cx,
        );
        remote::register_host("Studio · linux".into(), remote.clone(), cx);
        remote
    });
    assert_eq!(
        cx.update(|_, cx| pending.read(cx).state().clone()),
        LinkState::Connecting
    );

    cx.press("secondary-o");
    let studio = row_of(&mut cx, "places.row", "Studio · linux").unwrap();
    assert!(
        desc(&mut cx, studio)
            .unwrap_or_default()
            .contains("Connecting")
    );
    cx.press("escape");
    cx.update(|_, cx| remote::switch_to_host(pending.clone(), cx));
    settle(&cx);

    assert_eq!(machine(&mut cx), linked("Studio · linux", "Connecting…"));
    assert!(
        label(&mut cx, "shell.linkBanner")
            .unwrap_or_default()
            .contains("Connecting to Studio · linux")
    );
    assert!(cx.find("shell.hostDown").is_none());
    assert!(cx.find("shell.hostRevoked").is_none());

    cx.click("page.today");
    assert!(cx.find("today.addRepo").is_none());
}

#[gpui_kit::test]
fn a_machine_of_another_protocol_shows_both_versions(cx: &mut TestAppContext) {
    let mut cx = open_app(cx);
    let old_version = Version {
        protocol: Version::current().protocol - 1,
        build: "0.7.0".into(),
        plugin_files: false,
        level: 0,
    };
    let (tx, mut rx) = mpsc::unbounded::<Pipe>();
    let reply = old_version.clone();
    let _accept_old = cx.update(|_, cx| {
        cx.spawn(async move |_| {
            while let Some(mut pipe) = rx.next().await {
                let _ = pipe.rx.next().await;
                let _ = pipe.tx.send(frame(&reply)).await;
            }
        })
    });
    let mismatch = cx.update(|_, cx| {
        let remote = Remote::connect(
            "home-old".into(),
            "ws".into(),
            move || std::future::ready(open_test_pipe(&tx)),
            cx,
        );
        remote::register_host("Home · old".into(), remote.clone(), cx);
        remote
    });
    wait_until(&mut cx, |cx| {
        cx.update(|_, cx| matches!(mismatch.read(cx).state(), LinkState::Incompatible { .. }))
    });
    cx.update(|_, cx| remote::switch_to_host(mismatch.clone(), cx));
    settle(&cx);
    assert_eq!(machine(&mut cx), linked("Home · old", "Version mismatch"));
    assert!(cx.find("shell.hostIncompatible").is_some());
    let versions = label(&mut cx, "shell.hostIncompatible.versions").unwrap_or_default();
    assert!(versions.contains(&Version::current().build), "{versions}");
    assert!(versions.contains("0.7.0"), "{versions}");
}

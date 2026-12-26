use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use crate::common::*;
use detached_app::remote::pair::{self, InviteTarget};
use detached_app::{chat, pages, remote, settings};
use detached_core::api;
use detached_core::error::Error;
use detached_core::git::files::TreeSettings;
use detached_core::sessions;
use detached_forge_fake::{Job, Pipeline, Status};
use detached_remote::SecretKey;
use futures::channel::mpsc;
use futures::{SinkExt, StreamExt};
use gpui_kit::base::test_support::texts;
use gpui_kit::test::{ElementSnapshot, TestWindowExt};
use gpui_kit::{
    AsyncApp, ElementId, SharedString, SystemNotificationResponse, TestAppContext,
    VisualTestContext, px, size,
};
use kernel::calls;
use kernel::doc::Doc;
use kernel::remote::devices::{self, Command};
use kernel::remote::{LinkState, Remote};
use kernel::waiting::{Kind, Waiting};
use kernel::workspace::Workspace;

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|el| el.label().map(String::from))
}

/// The line `name` of the Files tree.
fn tree_line(cx: &mut VisualTestContext, name: &str) -> Option<(usize, ElementSnapshot)> {
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.try_find("tree.files")?;
        let lines =
            (0usize..40).map_while(|i| Some((i, w.within("tree.files").try_find(("line", i))?)));
        lines
            .into_iter()
            .find(|(_, line)| line.label() == Some(name))
    })
}

fn click_line(cx: &mut VisualTestContext, name: &str) {
    let (i, _) = tree_line(cx, name).unwrap();
    cx.update(|w, cx| w.within("tree.files").click(("line", i), cx));
    settle(cx);
}

fn shows(cx: &mut VisualTestContext, words: &str) -> bool {
    cx.update(|w, cx| {
        w.render_frame(cx);
        texts(w)
            .iter()
            .any(|t| t.visible() && t.text().contains(words))
    })
}

#[gpui_kit::test]
fn pair_browse_edit_settings_and_reconnect_to_the_home_workspace(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let (mut home, _forge, _seed) = open_forge_setup(&mut host, |sb, _, seed| {
        let repo = sb.forge_dir().join("gitlab");
        seed.projects[0].pipelines = vec![Pipeline {
            id: 4812,
            r#ref: "feature".into(),
            sha: sb.git(&repo, &["rev-parse", "origin/feature"]),
            status: Status::Failed,
            jobs: vec![Job {
                id: 4813,
                name: "test".into(),
                stage: "test".into(),
                status: Status::Failed,
                log: "FAILED home::check\ntest result: FAILED.\n".into(),
            }],
            source: None,
        }];
    });
    let repo = detached_core::os::canonical(&home.sb.forge_dir().join("gitlab"))
        .unwrap()
        .display()
        .to_string();
    home.workspace(|w, cx| w.set_current(Some(repo.clone()), cx));
    home.update(|_, cx| kernel::invalidate::status(cx, &repo).detach());

    let mut client = open_app_with(cx, |sb| {
        crate::common::repo(sb, "office");
    });
    home.simulate_resize(size(px(1400.), px(900.)));
    client.simulate_resize(size(px(1400.), px(900.)));
    let enabled = home.update(|_, cx| devices::local(cx, Command::SetEnabled(true)));
    home.foreground_executor().block_test(enabled).unwrap();
    let host_id = SecretKey::generate().public().to_string();
    let client_id = SecretKey::generate().public().to_string();
    let online = Rc::new(Cell::new(true));
    let dials = Rc::new(Cell::new(0));
    let served = Rc::new(RefCell::new(Vec::new()));
    let (tx, mut rx) = mpsc::unbounded();
    let _accept = home.update(|w, cx| {
        let tasks = served.clone();
        let peer = client_id.clone();
        let accept = kernel::spawn(cx, async move |cx| {
            while let Some(pipe) = rx.next().await {
                let task = cx.update(|cx| calls::serve(cx, pipe, peer.clone()));
                tasks
                    .borrow_mut()
                    .retain(|task: &gpui_kit::Task<_>| !task.is_ready());
                tasks.borrow_mut().push(task);
            }
        });
        pair::open_invite_for(
            InviteTarget::Local {
                name: "Home".into(),
                host_id: Some(host_id.clone()),
                workspace: Workspace::get(cx).local_id().workspace.clone(),
            },
            w,
            cx,
        );
        accept
    });
    client.update(|_, cx| {
        remote::set_client_id(client_id, cx);
        let online = online.clone();
        let dials = dials.clone();
        pair::set_pipe_opener(
            move |_| {
                dials.set(dials.get() + 1);
                if !online.get() {
                    return Err(Error::Other("Test link is down".into()));
                }
                open_test_pipe(&tx)
            },
            cx,
        );
    });
    wait_until(&mut home, |cx| cx.find("remote.invite.code").is_some());
    let code = label(&mut home, "remote.invite.code").unwrap();
    client.update(|w, cx| detached_app::actions::dispatch(w, cx, "remote.connect"));
    settle(&client);
    client.click("remote.connect.computer");
    client.click("remote.connect.code");
    client.input(&code);
    client.click("remote.connect.continue");
    wait_until(&mut home, |cx| ready(cx, "remote.confirm.approve"));
    home.click("remote.confirm.approve");
    wait_until(&mut client, |cx| cx.find("remote.connect.open").is_some());
    client.click("remote.connect.open");
    client.workspace(|w, cx| w.set_current(Some(repo.clone()), cx));

    for app in [&mut home, &mut client] {
        act(app, "panel.pipelines");
        wait_until(app, |cx| cx.find(("pipeline", 4812u64)).is_some());
    }

    client.update(|_, cx| settings::open(cx, "files"));
    client.click("files.hidden.input");
    client.input("*.host");
    client.click("files.hidden.add");
    wait_until(&mut client, |cx| cx.find("files.hidden.remove.0").is_some());
    home.update(|_, cx| settings::open(cx, "files"));
    wait_until(&mut home, |cx| cx.find("files.hidden.remove.0").is_some());
    let local = detached_core::settings::Settings::load(&client.sb.state.config_dir);
    assert!(local.block::<TreeSettings>("files").is_none());
    client.update(|_, cx| settings::close(cx));
    home.update(|_, cx| settings::close(cx));

    act(&mut client, "panel.project");
    wait_until(&mut client, |cx| tree_line(cx, "README.md").is_some());
    let (link, previous_snapshot) = client.update(|_, cx| {
        let link = Remote::get(Workspace::get(cx).scope().id(), cx).unwrap();
        let previous_snapshot = link.read(cx).snapshot_gen();
        (link, previous_snapshot)
    });
    online.set(false);
    served.borrow_mut().clear();
    wait_until(&mut client, |cx| {
        cx.find("shell.linkBanner.retry").is_some()
    });
    click_line(&mut client, "README.md");
    settle(&client);
    assert!(client.find("markdown").is_none());

    let offline_dials = dials.get();
    wait_until(&mut client, |_| dials.get() > offline_dials);
    settle(&client);
    let before_retry = dials.get();
    client.update(|w, cx| {
        w.click("shell.linkBanner.retry", cx);
        online.set(true);
    });
    settle(&client);
    assert!(dials.get() > before_retry, "Retry now did not open a pipe");
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| {
            let link = link.read(cx);
            link.state() == &LinkState::Online && link.snapshot_gen() > previous_snapshot
        })
    });
    assert!(client.find("shell.linkBanner").is_none());
    wait_until(&mut client, |cx| cx.find("markdown").is_some());
    client.press("secondary-o");
    client.click(("places.row", 1usize));
    wait_until(&mut client, |cx| {
        cx.workspace(|w, cx| w.view(cx).scope().id().is_local())
    });
    assert_eq!(
        home.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(repo)
    );
}

#[gpui_kit::test]
fn a_mission_of_the_host_shows_its_docs_and_changes_on_both_machines(cx: &mut TestAppContext) {
    let mut session = String::new();
    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| {
        let root = repo(sb, "api");
        sb.commit_files(
            &root,
            "docs",
            [
                (
                    "docs/INDEX.md",
                    "- docs/guide.md — src — read when changing the source.\n",
                ),
                ("docs/guide.md", "# Guide\n\nHost documentation.\n"),
                ("src/main.rs", "fn old() {}\n"),
            ],
        );
        let tree = sb.path("topic");
        sb.git(
            &root,
            &["worktree", "add", "-b", "topic", tree.to_str().unwrap()],
        );
        write(&tree, [("src/main.rs", "fn from_host() {}\n")]);
        let workspace = &sb.state.get_settings().workspaces[0].id;
        session = sessions::adopt(
            &sb.state,
            workspace,
            "Host topic",
            &[tree.display().to_string()],
        )
        .unwrap()
        .id;
    });
    let workspace = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());
    let mut client = open_app(cx);
    let remote = host.read(|server| {
        client.update(|_, cx| {
            let remote = Remote::loopback("home".into(), workspace, server, cx);
            remote::register_host("Home".into(), remote.clone(), cx);
            remote
        })
    });
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    client.update(|_, cx| remote::switch_to_host(remote, cx));

    let row = SharedString::from(format!("sessions.row.{session}"));
    for app in [&mut home, &mut client] {
        app.simulate_resize(size(px(1400.), px(900.)));
        wait_until(app, |cx| cx.find(row.clone()).is_some());
        app.click(row.clone());
        act(app, "panel.docs");
        wait_until(app, |cx| shows(cx, "Read when changing the source."));
        act(app, "panel.changes");
        wait_until(app, |cx| shows(cx, "main.rs"));
    }
    let chats = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let scope = Workspace::get(cx).scope().id().clone();
            kernel::chat::all(&scope, cx).count()
        })
    };
    wait_until(&mut client, |cx| chats(cx) > 0);
    settle(&client);
    assert_eq!(chats(&mut client), 1, "the mission's own chat alone");
}

#[gpui_kit::test]
fn an_ask_of_a_hosts_other_agent_is_answered_over_the_box_of_a_client(cx: &mut TestAppContext) {
    let mut session = String::new();
    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| {
        let root = repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
        step_by_step(sb);
        let tree = sb.path("topic");
        let add = ["worktree", "add", "-b", "topic", tree.to_str().unwrap()];
        sb.git(&root, &add);
        let workspace = &sb.state.get_settings().workspaces[0].id;
        let trees = [tree.display().to_string()];
        session = sessions::adopt(&sb.state, workspace, "Host topic", &trees)
            .unwrap()
            .id;
    });
    let workspace = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());
    let mut client = open_app(cx);
    let remote = host.read(|server| {
        client.update(|_, cx| {
            let remote = Remote::loopback("home".into(), workspace, server, cx);
            remote::register_host("Home".into(), remote.clone(), cx);
            remote
        })
    });
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    client.update(|_, cx| remote::switch_to_host(remote, cx));
    let row = SharedString::from(format!("sessions.row.{session}"));
    for app in [&mut home, &mut client] {
        app.simulate_resize(size(px(1400.), px(900.)));
        wait_until(app, |cx| cx.find(row.clone()).is_some());
        app.click(row.clone());
        wait_until(app, |cx| {
            cx.workspace(|w, cx| !w.view(cx).session_repos().is_empty())
        });
    }
    let tree = home.workspace(|w, cx| w.view(cx).session_repos()[0].path.clone());
    let mut open = |prompt: &str| {
        home.update(|_, cx| chat::ask(tree.clone(), prompt.into(), cx));
        let doc = home.workspace(|w, cx| w.view(cx).shown().cloned()).unwrap();
        let Doc::Chat { repo, n } = &doc else {
            panic!("expected a chat");
        };
        (home.update(|_, cx| chat::find(repo, *n, cx).unwrap()), doc)
    };
    let (quiet, doc) = open("Look around");
    let (asks, _) = open(r#"ask Bash {"command":"dropdb shop"}"#);
    let state = |home: &mut VisualTestContext, of: &gpui_kit::Entity<chat::Chat>| {
        home.update(|_, cx| of.read(cx).state(cx))
    };
    wait_until(&mut home, |app| state(app, &quiet) == chat::State::Done);

    wait_until(&mut client, |app| {
        app.update(|_, cx| Waiting::get(cx).entries().count() == 1)
    });
    client.workspace(|w, cx| w.show(doc, cx));
    wait_until(&mut client, |app| app.find("chat.waiting").is_some());
    assert_eq!(
        label(&mut client, "chat.waiting").as_deref(),
        Some("Delete the database shop")
    );
    client.click("chat.waiting.allow.0");
    wait_until(&mut home, |app| state(app, &asks) == chat::State::Done);
    wait_until(&mut client, |app| app.find("chat.waiting").is_none());
    assert!(home.update(|_, cx| Waiting::get(cx).entries().next().is_none()));
}

#[gpui_kit::test]
fn remote_waiting_alert_opens_the_chat_and_reconnect_baselines_waiting(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| {
        repo(sb, "home");
        claude(sb, &detached_core::testutil::claude::fake());
        step_by_step(sb);
    });
    let mut client = open_app_with(cx, |sb| {
        repo(sb, "office");
        claude(sb, &detached_core::testutil::claude::fake());
        step_by_step(sb);
    });
    client.simulate_resize(size(px(1400.), px(900.)));
    let home_repo = home.workspace(|w, cx| w.view(cx).repos()[0].path.clone());
    let office_repo = client.workspace(|w, cx| w.view(cx).repos()[0].path.clone());
    let local = client.workspace(|w, cx| w.view(cx).local_id().clone());
    let workspace = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());
    let online = Rc::new(Cell::new(true));
    let served = Rc::new(RefCell::new(Vec::new()));
    let (tx, mut rx) = mpsc::unbounded();
    let _accept = host.update(|cx| {
        let served = served.clone();
        kernel::spawn(cx, async move |cx| {
            while let Some(pipe) = rx.next().await {
                served
                    .borrow_mut()
                    .push(cx.update(|cx| calls::serve_local(cx, pipe)));
            }
        })
    });
    start_alerts(&mut client, false);
    let remote = client.update(|_, cx| {
        let online = online.clone();
        let remote = Remote::connect(
            "home-key".into(),
            workspace,
            move || {
                let pipe = if online.get() {
                    open_test_pipe(&tx)
                } else {
                    Err(Error::Other("Test link is down".into()))
                };
                std::future::ready(pipe)
            },
            cx,
        );
        remote::register_host("Home · linux".into(), remote.clone(), cx);
        remote
    });
    let is_online = |app: &mut VisualTestContext| {
        app.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    };
    wait_until(&mut client, is_online);
    client.deactivate_window();

    home.update(|_, cx| chat::ask(home_repo.clone(), "Review deployment".into(), cx));
    let doc = home.workspace(|w, cx| w.view(cx).shown().cloned()).unwrap();
    let Doc::Chat { n, .. } = &doc else {
        panic!("expected the host chat");
    };
    let chat = home.update(|_, cx| chat::find(&home_repo, *n, cx).unwrap());
    wait_until(&mut home, |app| {
        app.update(|_, cx| chat.read(cx).state(cx) == chat::State::Done)
    });
    let ask = r#"ask Bash {"command":"echo secret command"}"#;
    home.update(|_, cx| chat.update(cx, |chat, cx| assert!(chat.send(ask, cx))));
    let alert = |app: &VisualTestContext| {
        app.shown_system_notifications()
            .into_iter()
            .filter(|n| n.title.starts_with("Home · linux — Review deployment"))
            .find(|n| n.tag.starts_with("waiting-chat:"))
    };
    wait_until(&mut client, |app| alert(app).is_some());
    let notice = alert(&client).unwrap();
    assert_eq!(notice.body, "Permission requested");
    assert_eq!(
        notice.tag.as_str(),
        home.update(|_, cx| format!(
            "waiting-chat:{}",
            serde_json::json!(["home-key", chat.read(cx).id()])
        ))
    );

    client.update(|w, cx| {
        w.activate_window();
        chat::ask(office_repo.clone(), ask.into(), cx);
    });
    client.click("page.today");
    wait_until(&mut client, |app| app.find("today.allow.1").is_some());
    assert_eq!(
        label(&mut client, "today.mission.1").as_deref(),
        Some("Home · linux › Default › All repositories")
    );
    assert_eq!(
        client.workspace(|w, cx| w.view(cx).scope().id().clone()),
        local
    );

    client.deactivate_window();
    client.simulate_system_notification_response(SystemNotificationResponse {
        tag: notice.tag,
        action_id: None,
    });
    wait_until(&mut client, |app| {
        app.find("chat").is_some()
            && app.update(|_, cx| {
                let w = Workspace::get(cx);
                w.scope().id() == remote.read(cx).scope().id() && w.shown() == Some(&doc)
            })
    });

    client.deactivate_window();
    online.set(false);
    served.borrow_mut().clear();
    wait_until(&mut client, |app| !is_online(app));
    home.update(|_, cx| chat::ask(home_repo.clone(), ask.into(), cx));
    let asks = |cx: &gpui_kit::App, remote: bool| {
        Waiting::get(cx)
            .entries()
            .filter(|entry| {
                entry.scope.is_some() == remote && matches!(entry.kind, Kind::Ask { .. })
            })
            .count()
    };
    wait_until(&mut home, |app| app.update(|_, cx| asks(cx, false) == 2));
    let before = client.shown_system_notifications().len();
    online.set(true);
    client.update(|_, cx| remote.read(cx).retry());
    wait_until(&mut client, |app| {
        is_online(app) && app.update(|_, cx| asks(cx, true) == 2)
    });
    settle(cx);
    assert_eq!(client.shown_system_notifications().len(), before);

    home.update(|_, cx| chat::ask(home_repo, ask.into(), cx));
    wait_until(&mut client, |app| {
        app.shown_system_notifications().len() > before
    });
}

#[gpui_kit::test]
fn a_chat_that_failed_on_a_host_waits_on_home_and_on_machines(cx: &mut TestAppContext) {
    use detached_core::chat_settings::Preset;

    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
        let ask = |p: &mut Preset| p.choices("claude").mode = Some("ask".into());
        Preset::save(&sb.state, ask).unwrap();
    });
    let (workspace, api) = home.workspace(|w, cx| {
        (
            w.view(cx).local_id().workspace.clone(),
            w.view(cx).repos()[0].path.clone(),
        )
    });
    let mut client = open_app(cx);
    let remote = host.read(|server| {
        client.update(|_, cx| {
            let remote = Remote::loopback("home".into(), workspace, server, cx);
            remote::register_host("Home".into(), remote.clone(), cx);
            remote
        })
    });
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    home.update(|_, cx| chat::ask(api, "die".into(), cx));
    client.update(|w, cx| pages::open(pages::MACHINES, w, cx));
    wait_until(&mut client, |cx| shows(cx, "1 waits for you, 1 repository"));
    client.click("page.today");
    wait_until(&mut client, |cx| cx.find("today.open.0").is_some());
    client.click("today.open.0");
    wait_until(&mut client, |cx| {
        let there = cx.workspace(|w, cx| !w.view(cx).scope().id().is_local());
        there && cx.find("chat").is_some()
    });
}

#[gpui_kit::test]
fn a_mission_starts_on_a_host_also_when_this_computer_has_no_agent(cx: &mut TestAppContext) {
    use detached_core::adapters::{BLOCK, Config};

    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    let workspace = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());
    let mut client = open_app_with(cx, |sb| {
        let config = Config {
            claude: false,
            ..Config::default()
        };
        sb.state.set_block(BLOCK, config).unwrap();
    });
    let remote = host.read(|server| {
        client.update(|_, cx| {
            let remote = Remote::loopback("home".into(), workspace, server, cx);
            remote::register_host("Home".into(), remote.clone(), cx);
            remote
        })
    });
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    client.update(|_, cx| remote::switch_to_host(remote, cx));
    client.click("page.today");
    wait_until(&mut client, |cx| cx.find("today.agent").is_some());
    assert!(client.find("today.noAgent").is_none());
    client.click("today.field");
    client.input("say from afar");
    client.click("today.start");
    let named = |cx: &mut VisualTestContext| {
        cx.workspace(|w, cx| {
            w.view(cx)
                .sessions()
                .iter()
                .any(|s| s.name.contains("from afar"))
        })
    };
    wait_until(&mut home, named);
    wait_until(&mut client, |cx| {
        cx.workspace(|w, cx| w.view(cx).session_name().contains("from afar"))
    });
}

#[gpui_kit::test]
fn long_host_chip_and_link_banner_stay_bounded_at_narrow_130_percent(cx: &mut TestAppContext) {
    let long_host = "very-long-production-build-host-cluster-node-01.internal.example.com";
    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| drop(repo(sb, "home")));
    let workspace = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());
    let mut client = open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        repo(sb, "office");
    });
    client.simulate_resize(size(px(900.), px(700.)));

    let online = Rc::new(Cell::new(true));
    let served = Rc::new(RefCell::new(Vec::new()));
    let (tx, mut rx) = mpsc::unbounded();
    let _accept = host.update(|cx| {
        let served = served.clone();
        kernel::spawn(cx, async move |cx| {
            while let Some(pipe) = rx.next().await {
                served
                    .borrow_mut()
                    .push(cx.update(|cx| calls::serve_local(cx, pipe)));
            }
        })
    });
    let remote = client.update(|_, cx| {
        let online = online.clone();
        let remote = Remote::connect(
            "long-host".into(),
            workspace,
            move || {
                let pipe = if online.get() {
                    open_test_pipe(&tx)
                } else {
                    Err(Error::Other("Test link is down".into()))
                };
                std::future::ready(pipe)
            },
            cx,
        );
        remote::register_host(long_host.into(), remote.clone(), cx);
        remote
    });
    wait_until(&mut client, |app| {
        app.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    client.update(|_, cx| remote::switch_to_host(remote, cx));
    settle(&client);
    // A narrow window shows the menu over the page.
    act(&mut client, "panel.sessions");
    wait_until(&mut client, |cx| {
        label(cx, "menu.machine").as_deref() == Some(long_host)
    });

    let host_b = client.find("menu.machine").unwrap().bounds();
    let settings_b = client.find("rail.settings").unwrap().bounds();
    let page_b = client.find("page.today").unwrap().bounds();
    assert!(host_b.right() <= settings_b.left());
    assert!((host_b.center().y - settings_b.center().y).abs() < px(2.));
    assert!(settings_b.right() <= page_b.right() + px(1.));

    online.set(false);
    served.borrow_mut().clear();
    wait_until(&mut client, |cx| {
        cx.find("shell.linkBanner.retry").is_some()
    });
    let banner = client.find("shell.linkBanner").unwrap();
    assert!(banner.label().is_some_and(|s| s.contains(long_host)));
    let banner_b = banner.bounds();
    let retry_b = client.find("shell.linkBanner.retry").unwrap().bounds();
    assert!(banner_b.right() <= px(900.) + px(1.));
    assert!(retry_b.right() <= banner_b.right() + px(1.));
    assert!((retry_b.center().y - banner_b.center().y).abs() < px(2.));
}

#[gpui_kit::test]
fn places_keyboard_navigates_local_to_inactive_host_second_workspace_session_and_lists_solo_host(
    cx: &mut TestAppContext,
) {
    let mut second_ws = String::new();
    let mut third_ws = String::new();
    let mut payment_session = String::new();
    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| {
        repo(sb, "api");
        second_ws = api::save_workspace(&sb.state, "Second".into(), None).unwrap();
        third_ws = api::save_workspace(&sb.state, "Third".into(), None).unwrap();
        let web = sb.clone_pair("web");
        api::add_folder_in(
            &sb.state,
            Some(second_ws.clone()),
            web.display().to_string(),
        )
        .unwrap();
        let tree = sb.path("payments-tree");
        sb.git(
            &web,
            &["worktree", "add", "-b", "payments", tree.to_str().unwrap()],
        );
        payment_session = sessions::adopt(
            &sb.state,
            &second_ws,
            "Payments",
            &[tree.display().to_string()],
        )
        .unwrap()
        .id;
    });
    let ws1 = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());

    let mut solo_host = cx.new_app();
    let mut solo = open_app_with(&mut solo_host, |sb| {
        repo(sb, "solo-repo");
    });
    let solo_ws = solo.workspace(|w, cx| w.view(cx).local_id().workspace.clone());

    let mut client = open_app_with(cx, |sb| {
        repo(sb, "local-repo");
    });
    let remote_studio = host.read(|server| {
        client.update(|_, cx| {
            let remote = Remote::loopback("studio".into(), ws1.clone(), server, cx);
            remote::register_host("Studio".into(), remote.clone(), cx);
            remote
        })
    });
    let remote_solo = solo_host.read(|server| {
        client.update(|_, cx| {
            let remote = Remote::loopback("solo".into(), solo_ws.clone(), server, cx);
            remote::register_host("Solo".into(), remote.clone(), cx);
            remote
        })
    });
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| {
            remote_studio.read(cx).state() == &LinkState::Online
                && remote_solo.read(cx).state() == &LinkState::Online
        })
    });
    // Client stays on Local: both hosts are inactive.
    assert!(client.update(|_, cx| Workspace::get(cx).scope().id().is_local()));

    // Open Places with Mod+O: local and both paired remote hosts + workspaces are visible at open.
    client.press("secondary-o");
    assert!(client.find("places").is_some());
    let read = |cx: &mut VisualTestContext, id: &'static str| -> Vec<String> {
        (0..12usize).map_while(|n| label(cx, (id, n))).collect()
    };
    assert!(read(&mut client, "places.group").is_empty());
    assert_eq!(
        read(&mut client, "places.row")[..10],
        [
            HERE,
            "Default",
            "New workspace",
            "Studio",
            "Default",
            "Second",
            "Third",
            "Solo",
            "Default",
            "Connect a machine…",
        ]
    );

    // Move to Studio's Second -> Right drills into Sessions -> Enter Payments.
    client.press("down");
    client.press("down");
    client.press("down");
    client.press("down");
    client.press("right");
    wait_until(&mut client, |cx| {
        label(cx, ("places.row", 0usize)).as_deref() == Some("Payments")
    });
    client.press("enter");

    wait_until(&mut client, |cx| {
        cx.update(|_, cx| {
            let w = Workspace::get(cx);
            w.scope().id().workspace == second_ws && w.session_id() == payment_session
        })
    });
    assert_eq!(label(&mut client, "workspaces").as_deref(), Some("Second"));

    // Switching ws2 -> ws1 -> ws2 keeps Hosts' active workspace in sync with ws2.
    client.press("secondary-o");
    assert_eq!(
        client.find(("places.row", 5usize)).unwrap().selected(),
        Some(true)
    );
    client.press("up");
    client.press("enter");
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| Workspace::get(cx).scope().id().workspace == ws1)
    });
    client.press("secondary-o");
    client.press("down");
    client.press("enter");
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| {
            Workspace::get(cx).scope().id().workspace == second_ws
                && remote::hosts(cx)
                    .iter()
                    .any(|h| h.id == "studio" && h.scope.workspace == second_ws)
        })
    });

    // A new mission in a workspace of a host is made there.
    client.update(|_, cx| remote::switch_to_local(cx));
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| Workspace::get(cx).scope().id().is_local())
    });
    let local_scope = client.workspace(|w, cx| w.view(cx).local_id().clone());
    let third_scope = calls::ScopeId {
        machine: calls::Machine::Host("studio".into()),
        workspace: third_ws.clone(),
    };
    let local_chats = client.update(|_, cx| kernel::chat::all(&local_scope, cx).count());
    client.press("secondary-o");
    client.press("down");
    client.press("down");
    client.press("down");
    client.press("down");
    client.press("down");
    client.press("right");
    wait_until(&mut client, |cx| {
        label(cx, ("places.row", 0usize)).as_deref() == Some("All repositories")
    });
    pick_place(&mut client, "New mission…");
    wait_until(&mut client, |cx| {
        cx.workspace(|w, cx| w.view(cx).scope().id() == &third_scope)
    });
    assert_eq!(
        client.update(|_, cx| kernel::chat::all(&local_scope, cx).count()),
        local_chats,
        "new session from remote Places must not open on Local"
    );
}

#[gpui_kit::test]
fn places_shows_down_host_workspaces_dimmed_and_connects_on_select(cx: &mut TestAppContext) {
    let mut second_ws = String::new();
    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| {
        repo(sb, "api");
        second_ws = api::save_workspace(&sb.state, "Staging".into(), None).unwrap();
    });
    let ws1 = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());
    let mut client = open_app_with(cx, |sb| {
        repo(sb, "office");
    });

    let online = Rc::new(Cell::new(true));
    let served = Rc::new(RefCell::new(Vec::new()));
    let (tx, mut rx) = mpsc::unbounded();
    let _accept = host.update(|cx| {
        let online = online.clone();
        let served = served.clone();
        kernel::spawn(cx, async move |cx| {
            while let Some(pipe) = rx.next().await {
                if online.get() {
                    served
                        .borrow_mut()
                        .push(cx.update(|cx| calls::serve_local(cx, pipe)));
                }
            }
        })
    });
    client.update(|_, cx| {
        let online = online.clone();
        let remote = Remote::connect(
            "studio-down".into(),
            ws1,
            move || {
                let pipe = if online.get() {
                    open_test_pipe(&tx)
                } else {
                    Err(Error::Other("Test link is down".into()))
                };
                std::future::ready(pipe)
            },
            cx,
        );
        remote::register_host("Studio".into(), remote, cx);
    });
    // Switching workspaces replaces Studio's registered Remote; poll the active host link.
    fn studio_state(cx: &mut VisualTestContext) -> Option<LinkState> {
        cx.update(|_, cx| {
            remote::hosts(cx)
                .into_iter()
                .find(|h| h.id == "studio-down")
                .map(|h| h.state)
        })
    }
    #[track_caller]
    fn wait_link(cx: &mut VisualTestContext, expected: LinkState) {
        wait_until_or(
            cx,
            |cx| studio_state(cx) == Some(expected.clone()),
            |cx| format!("waiting for {expected:?}, link={:?}", studio_state(cx)),
        );
    }
    wait_until_or(
        &mut client,
        |app| {
            app.update(|_, cx| {
                remote::hosts(cx).iter().any(|h| {
                    h.id == "studio-down" && h.state == LinkState::Online && h.workspaces.len() == 2
                })
            })
        },
        |cx| {
            format!(
                "waiting for Studio Online with 2 workspaces, link={:?}",
                studio_state(cx)
            )
        },
    );

    // Cross-machine filter finds Studio's Staging workspace directly from Local; Rename targets Studio.
    client.press("secondary-o");
    client.input("Staging");
    wait_until_or(
        &mut client,
        |cx| {
            label(cx, ("places.row", 0usize)).as_deref() == Some("Studio")
                && cx
                    .find(("places.row", 1usize))
                    .is_some_and(|e| e.label() == Some("Staging") && e.selected() == Some(true))
        },
        |cx| {
            format!(
                "waiting for Staging row, row0={:?}, row1={:?}, link={:?}",
                label(cx, ("places.row", 0usize)),
                label(cx, ("places.row", 1usize)),
                studio_state(cx)
            )
        },
    );
    client.press("right");
    pick_place(&mut client, "Rename…");
    let name = text_in(&mut client, "places.name.field").unwrap();
    assert_eq!(name.value(), Some("Staging"));
    client.click("places.name.cancel");
    client.input("Staging");
    wait_until_or(
        &mut client,
        |cx| {
            label(cx, ("places.row", 0usize)).as_deref() == Some("Studio")
                && cx
                    .find(("places.row", 1usize))
                    .is_some_and(|e| e.label() == Some("Staging") && e.selected() == Some(true))
        },
        |cx| {
            format!(
                "waiting for Staging row after cancel, row0={:?}, row1={:?}, link={:?}",
                label(cx, ("places.row", 0usize)),
                label(cx, ("places.row", 1usize)),
                studio_state(cx)
            )
        },
    );
    client.press("enter");
    wait_until_or(
        &mut client,
        |cx| cx.update(|_, cx| Workspace::get(cx).scope().id().workspace == second_ws),
        |cx| {
            format!(
                "waiting for workspace {second_ws:?}, active={:?}, link={:?}",
                cx.update(|_, cx| Workspace::get(cx).scope().id().clone()),
                studio_state(cx)
            )
        },
    );
    assert!(
        client.find("today").is_some(),
        "workspace switch from Places lands on Home"
    );

    // Switch back to Local, then take Studio down.
    client.update(|_, cx| remote::switch_to_local(cx));
    wait_until_or(
        &mut client,
        |cx| cx.update(|_, cx| Workspace::get(cx).scope().id().is_local()),
        |cx| {
            format!(
                "waiting for local scope, active={:?}, link={:?}",
                cx.update(|_, cx| Workspace::get(cx).scope().id().clone()),
                studio_state(cx)
            )
        },
    );
    online.set(false);
    served.borrow_mut().clear();
    wait_link(&mut client, LinkState::Reconnecting);
    client.executor().advance_clock(Duration::from_secs(30));
    wait_link(&mut client, LinkState::Down);

    // Offline host is one row until Right opens its last-known workspaces dimmed, claiming nothing.
    client.press("secondary-o");
    let studio = row_of(&mut client, "places.row", "Studio").unwrap();
    let says = client.find(studio).unwrap();
    assert!(says.description().is_some_and(|d| d.contains("Offline")));
    assert_eq!(row_of(&mut client, "places.row", "Staging"), None);
    client.press("down");
    client.press("down");
    client.press("right");
    wait_until(&mut client, |cx| {
        label(cx, ("places.row", 4usize)).as_deref() == Some("Default")
            && label(cx, ("places.row", 5usize)).as_deref() == Some("Staging")
    });
    assert_eq!(
        client
            .find(("places.row", 4usize))
            .and_then(|e| e.description().map(str::to_owned)),
        None
    );
    assert_eq!(
        client
            .find(("places.row", 5usize))
            .and_then(|e| e.description().map(str::to_owned)),
        None
    );
    assert_eq!(
        client.find(("places.row", 5usize)).unwrap().disabled(),
        None
    );
    client.press("down");
    client.press("down");
    client.press("enter");
    assert!(client.find("places").is_none());
    online.set(true);
    wait_until_or(
        &mut client,
        |cx| cx.update(|_, cx| Workspace::get(cx).scope().id().workspace == second_ws),
        |cx| {
            format!(
                "waiting for offline switch to {second_ws:?}, active={:?}, link={:?}",
                cx.update(|_, cx| Workspace::get(cx).scope().id().clone()),
                studio_state(cx)
            )
        },
    );
    assert_eq!(label(&mut client, "workspaces").as_deref(), Some("Staging"));

    // If reconnecting an offline workspace fails back to Down, a later recovery does not hijack the window.
    client.update(|_, cx| remote::switch_to_local(cx));
    wait_until_or(
        &mut client,
        |cx| cx.update(|_, cx| Workspace::get(cx).scope().id().is_local()),
        |cx| {
            format!(
                "waiting for local scope, active={:?}, link={:?}",
                cx.update(|_, cx| Workspace::get(cx).scope().id().clone()),
                studio_state(cx)
            )
        },
    );
    online.set(false);
    served.borrow_mut().clear();
    wait_link(&mut client, LinkState::Reconnecting);
    client.executor().advance_clock(Duration::from_secs(30));
    wait_link(&mut client, LinkState::Down);
    client.press("secondary-o");
    client.press("down");
    client.press("down");
    client.press("right");
    wait_until(&mut client, |cx| {
        label(cx, ("places.row", 5usize)).as_deref() == Some("Staging")
    });
    client.press("down");
    client.press("down");
    client.press("enter");
    assert!(client.find("places").is_none());
    client.executor().advance_clock(Duration::from_secs(30));
    wait_until_or(
        &mut client,
        |cx| {
            cx.update(|_, cx| {
                kernel::activity::Activity::global(cx)
                    .read(cx)
                    .message()
                    .as_ref()
                    .is_some_and(|m| m.error && m.text.contains("Studio"))
            })
        },
        |cx| {
            let msg = cx.update(|_, cx| {
                kernel::activity::Activity::global(cx)
                    .read(cx)
                    .message()
                    .as_ref()
                    .map(|m| (m.error, m.text.clone()))
            });
            format!(
                "waiting for Studio error, message={msg:?}, link={:?}",
                studio_state(cx)
            )
        },
    );
    online.set(true);
    wait_link(&mut client, LinkState::Online);
    settle(&client);
    assert!(
        client.update(|_, cx| Workspace::get(cx).scope().id().is_local()),
        "failed offline switch must not hijack the window when the host later returns"
    );
}

#[gpui_kit::test]
fn places_are_found_by_machine_and_missions_across_machines(cx: &mut TestAppContext) {
    let mut remote_ws = String::new();
    let mut remote_sess = String::new();
    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| {
        let api = repo(sb, "api");
        remote_ws = sb.state.get_settings().workspaces[0].id.clone();
        let tree = sb.path("billing-tree");
        sb.git(
            &api,
            &["worktree", "add", "-b", "billing", tree.to_str().unwrap()],
        );
        remote_sess = sessions::adopt(
            &sb.state,
            &remote_ws,
            "Billing",
            &[tree.display().to_string()],
        )
        .unwrap()
        .id;
        api::save_workspace(&sb.state, "Prod".into(), None).unwrap();
    });
    let ws1 = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());

    let mut client = open_app_with(cx, |sb| {
        repo(sb, "office");
    });
    let remote = host.read(|server| {
        client.update(|_, cx| {
            let r = Remote::loopback("studio".into(), ws1.clone(), server, cx);
            remote::register_host("Studio".into(), r.clone(), cx);
            r
        })
    });
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });

    client.press("secondary-o");
    assert_eq!(
        label(&mut client, ("places.row", 5usize)).as_deref(),
        Some("Prod")
    );

    // The name of a machine finds its workspaces.
    client.input("Studio");
    wait_until(&mut client, |cx| {
        label(cx, ("places.group", 0usize)).as_deref() != Some("Studio")
            && label(cx, ("places.row", 0usize)).as_deref() == Some("Studio")
            && label(cx, ("places.row", 1usize)).as_deref() == Some("Default")
            && label(cx, ("places.row", 2usize)).as_deref() == Some("Prod")
    });
    client.press("escape");

    // Switch to Studio so its sessions are loaded, then switch back to Local and filter "Billing".
    client.press("secondary-o");
    client.click(("places.row", 4usize));
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| Workspace::get(cx).scope().id().workspace == remote_ws)
    });
    client.update(|_, cx| remote::switch_to_local(cx));
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| Workspace::get(cx).scope().id().is_local())
    });

    client.press("secondary-o");
    client.input("Billing");
    wait_until(&mut client, |cx| {
        label(cx, ("places.group", 0usize)).as_deref() == Some("Missions")
            && label(cx, ("places.row", 0usize)).as_deref() == Some("Billing")
    });
    client.press("enter");
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| {
            let w = Workspace::get(cx);
            w.scope().id().workspace == remote_ws && w.session_id() == remote_sess
        })
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TreePipe {
    Pass,
    Fail,
    Hold,
}

async fn forward_pipe(cx: &AsyncApp, pipe: calls::Pipe, first: Vec<u8>) {
    let (upstream, server_pipe) = calls::Pipe::pair();
    let _server = cx.update(|cx| calls::serve_local(cx, server_pipe));
    let (mut to_server, mut from_client) = (upstream.tx, pipe.rx);
    let (mut from_server, mut to_client) = (upstream.rx, pipe.tx);
    let c2s = async move {
        if to_server.send(first).await.is_err() {
            return;
        }
        while let Some(frame) = from_client.next().await {
            if to_server.send(frame).await.is_err() {
                break;
            }
        }
    };
    let s2c = async move {
        while let Some(frame) = from_server.next().await {
            if to_client.send(frame).await.is_err() {
                break;
            }
        }
    };
    futures::future::join(c2s, s2c).await;
}

#[gpui_kit::test]
fn a_key_pressed_right_after_a_remote_reconnect_keeps_tree_selection_and_focus(
    cx: &mut TestAppContext,
) {
    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| {
        let api = repo(sb, "api");
        sb.commit(&api, "z_other.txt", "other\n", "other");
    });
    let ws1 = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());
    let mut client = open_app_with(cx, |sb| {
        repo(sb, "office");
    });
    client.simulate_resize(size(px(1400.), px(900.)));

    let online = Rc::new(Cell::new(false));
    let tree_pipe = Rc::new(Cell::new(TreePipe::Pass));
    let file_tree_seen = Rc::new(Cell::new(0usize));
    let held_trees = Rc::new(RefCell::new(Vec::new()));
    let served = Rc::new(RefCell::new(Vec::new()));
    let (tx, mut rx) = mpsc::unbounded::<calls::Pipe>();
    let _accept = host.update(|cx| {
        let online = online.clone();
        let tree_pipe = tree_pipe.clone();
        let file_tree_seen = file_tree_seen.clone();
        let held_trees = held_trees.clone();
        let served = served.clone();
        kernel::spawn(cx, async move |cx| {
            while let Some(mut pipe) = rx.next().await {
                if !online.get() {
                    continue;
                }
                let tree_pipe = tree_pipe.clone();
                let file_tree_seen = file_tree_seen.clone();
                let held_trees = held_trees.clone();
                let task = cx.update(|cx| {
                    kernel::spawn(cx, async move |cx| {
                        let Some(first) = pipe.rx.next().await else {
                            return;
                        };
                        let needle: &[u8] = b"\"call\":{\"fileTree\"";
                        if first.windows(needle.len()).any(|w| w == needle) {
                            file_tree_seen.set(file_tree_seen.get() + 1);
                            match tree_pipe.get() {
                                TreePipe::Fail => return,
                                TreePipe::Hold => {
                                    held_trees.borrow_mut().push((pipe, first));
                                    return;
                                }
                                TreePipe::Pass => {}
                            }
                        }
                        forward_pipe(cx, pipe, first).await;
                    })
                });
                served.borrow_mut().push(task);
            }
        })
    });
    let link = client.update(|_, cx| {
        let online = online.clone();
        let r = Remote::connect(
            "studio-key".into(),
            ws1,
            move || {
                let pipe = if online.get() {
                    open_test_pipe(&tx)
                } else {
                    Err(Error::Other("Test link is down".into()))
                };
                std::future::ready(pipe)
            },
            cx,
        );
        remote::register_host("Studio".into(), r.clone(), cx);
        r
    });
    let scope = client.update(|_, cx| link.read(cx).scope().clone());
    let scope_id = scope.id().clone();
    client.workspace(|w, cx| w.open_scope(scope, cx));
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| Workspace::get(cx).scope().id() == &scope_id)
    });
    act(&mut client, "panel.project");
    wait_until(&mut client, |cx| cx.find("tree.empty").is_some());

    // Focus the empty tree before the first snapshot; focus must survive into its lines.
    client.click("tree.empty");
    let focused = |cx: &mut VisualTestContext| {
        let tree = cx.find("tree.files").or_else(|| cx.find("tree.empty"));
        tree.and_then(|e| e.focused()) == Some(true)
    };
    assert!(focused(&mut client));
    online.set(true);
    client.update(|_, cx| link.read(cx).retry());
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| link.read(cx).state() == &LinkState::Online)
            && tree_line(cx, "README.md").is_some()
            && tree_line(cx, "z_other.txt").is_some()
    });
    assert!(focused(&mut client));
    // To the first file by the keyboard.
    client.press("down");
    client.press("down");

    // Fail one reconnect tree reload so listed.error is set alongside cached listed.value.
    online.set(false);
    served.borrow_mut().clear();
    wait_until(&mut client, |cx| {
        cx.find("shell.linkBanner.retry").is_some()
    });
    tree_pipe.set(TreePipe::Fail);
    let before_fail = file_tree_seen.get();
    let fail_snapshot = client.update(|_, cx| link.read(cx).snapshot_gen());
    online.set(true);
    client.update(|_, cx| link.read(cx).retry());
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| {
            let link = link.read(cx);
            link.state() == &LinkState::Online && link.snapshot_gen() > fail_snapshot
        }) && file_tree_seen.get() > before_fail
    });

    // Drop offline: cached rows return while listed.error remains set.
    online.set(false);
    served.borrow_mut().clear();
    wait_until(&mut client, |cx| {
        cx.find("shell.linkBanner.retry").is_some() && tree_line(cx, "README.md").is_some()
    });
    assert!(focused(&mut client));

    // Hold the reconnect FileTree RPC in flight (connected && listed.loading() with stale error).
    tree_pipe.set(TreePipe::Hold);
    let before_hold = file_tree_seen.get();
    let previous_snapshot = client.update(|_, cx| link.read(cx).snapshot_gen());
    online.set(true);
    client.update(|_, cx| link.read(cx).retry());
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| {
            let link = link.read(cx);
            link.state() == &LinkState::Online && link.snapshot_gen() > previous_snapshot
        }) && file_tree_seen.get() > before_hold
    });
    settle(&client);

    // While the reconnect listing is still loading, cached rows, focus and selection survive.
    assert!(focused(&mut client));
    client.press("down");

    // Release the held listing reload; selection and focus survive its completion too.
    tree_pipe.set(TreePipe::Pass);
    host.update(|cx| {
        for (pipe, first) in held_trees.borrow_mut().drain(..) {
            served.borrow_mut().push(kernel::spawn(cx, async move |cx| {
                forward_pipe(cx, pipe, first).await;
            }));
        }
    });
    settle(&client);
    assert!(focused(&mut client));
    client.press("enter");
    wait_until(&mut client, |cx| {
        cx.workspace(
            |w, cx| matches!(w.view(cx).shown(), Some(Doc::File(at)) if at.path == "z_other.txt"),
        )
    });
}

#[gpui_kit::test]
fn a_chat_that_a_restarted_host_lost_is_opened_there_again(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    let (workspace, api) = home.workspace(|w, cx| {
        (
            w.view(cx).local_id().workspace.clone(),
            w.view(cx).repos()[0].path.clone(),
        )
    });
    let mut client = open_app(cx);
    let remote = host.read(|server| {
        client.update(|_, cx| {
            let remote = Remote::loopback("home".into(), workspace, server, cx);
            remote::register_host("Home".into(), remote.clone(), cx);
            remote
        })
    });
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    home.update(|_, cx| chat::ask(api.clone(), "Review deployment".into(), cx));
    let doc = home.workspace(|w, cx| w.view(cx).shown().cloned()).unwrap();
    let Doc::Chat { n, .. } = doc else {
        panic!("expected the host chat");
    };
    let there = home.update(|_, cx| chat::find(&api, n, cx).unwrap());
    wait_until(&mut home, |cx| {
        cx.update(|_, cx| there.read(cx).state(cx) == chat::State::Done)
    });

    client.update(|_, cx| remote::switch_to_host(remote, cx));
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| kernel::chat::mirrors(cx).count() == 1)
    });
    client.update(|_, cx| chat::show(api.clone(), cx));
    wait_until(&mut client, |cx| cx.find("chat.input").is_some());
    client.click("chat.input");
    client.input("not sent yet");

    let lost = client.update(|_, cx| {
        kernel::chat::mirrors(cx)
            .next()
            .unwrap()
            .read(cx)
            .id()
            .to_owned()
    });
    home.update(|_, cx| kernel::chat::close(&there, cx));
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| {
            let mut chats = kernel::chat::mirrors(cx);
            chats.next().is_some_and(|c| c.read(cx).id() != lost)
        })
    });
    wait_until(&mut client, |cx| cx.find("chat.input").is_some());
    assert!(client.find("chat.late").is_none());
    let typed = text_in(&mut client, "chat.input").unwrap();
    assert_eq!(typed.value(), Some("not sent yet"));

    let agent = |home: &mut VisualTestContext, on: bool| {
        home.update(|_, cx| settings::open(cx, "agents"));
        home.click("agents.claude.enabled");
        home.update(|_, cx| settings::close(cx));
        wait_until(home, |cx| {
            cx.update(|_, cx| {
                let config = kernel::chat::provider_config_in(Workspace::get(cx).scope().id(), cx);
                config.shows(&detached_core::adapters::CLAUDE) == on
            })
        });
    };
    agent(&mut home, false);
    let back = home.update(|_, cx| chat::find(&api, n, cx).unwrap());
    home.update(|_, cx| kernel::chat::close(&back, cx));
    wait_until(&mut client, |cx| cx.find("chat.late.again").is_some());
    assert!(shows(&mut client, "Enable an agent"));
    agent(&mut home, true);
    client.click("chat.late.again");
    wait_until(&mut client, |cx| cx.find("chat.input").is_some());
}

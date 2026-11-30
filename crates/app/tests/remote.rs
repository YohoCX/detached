mod common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::*;
use detached_app::remote::pair::{self, InviteTarget};
use detached_app::{remote, settings};
use detached_core::error::Error;
use detached_core::git::files::TreeSettings;
use detached_core::sessions;
use detached_forge_fake::{Job, Pipeline, Status};
use detached_remote::SecretKey;
use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::{ElementId, SharedString, TestAppContext, VisualTestContext, px, size};
use kernel::calls::{self, Pipe};
use kernel::remote::devices::{self, Command};
use kernel::remote::{LinkState, Remote};
use kernel::workspace::Workspace;

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|el| el.label().map(String::from))
}

fn event(cx: &mut VisualTestContext, text: &str) -> Option<usize> {
    (0..8usize).find(|&i| label(cx, ("right.event", i)).is_some_and(|s| s.contains(text)))
}

#[gpui_kit::test]
fn pair_browse_edit_settings_and_reconnect_to_the_home_workspace(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let (mut home, forge, mut seed) = open_forge(&mut host);
    let repo = home.sb.forge_dir().join("gitlab");
    write(
        &repo,
        [
            (
                "docs/INDEX.md",
                "- docs/src.md — src — read when changing the source.\n",
            ),
            ("docs/src.md", "---\ncovers:\n  - src\n---\n# Source\n"),
        ],
    );
    home.sb.git(&repo, &["add", "docs"]);
    home.sb.git(&repo, &["commit", "-qm", "document source"]);
    home.sb.commit(&repo, "src/store.rs", "// host source\n", "change covered files");
    seed.projects[0].pipelines = vec![Pipeline {
        id: 4812,
        r#ref: "feature".into(),
        sha: home.sb.git(&repo, &["rev-parse", "HEAD"]),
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
    forge.reset(seed);
    let repo = repo.canonicalize().unwrap().display().to_string();
    home.workspace(|w, cx| w.set_current(Some(repo.clone()), cx));
    home.update(|_, cx| kernel::invalidate::status(cx, &repo).detach());

    let mut client = open_app_with(cx, |sb| {
        common::repo(sb, "office");
    });
    home.simulate_resize(size(px(1400.), px(900.)));
    client.simulate_resize(size(px(1400.), px(900.)));
    let enabled = home.update(|_, cx| devices::local(cx, Command::SetEnabled(true)));
    home.foreground_executor().block_test(enabled).unwrap();
    let host_id = SecretKey::generate().public().to_string();
    let client_id = SecretKey::generate().public().to_string();
    let online = Rc::new(Cell::new(true));
    let served = Rc::new(RefCell::new(Vec::new()));
    let (tx, mut rx) = mpsc::unbounded();
    home.update(|w, cx| {
        let tasks = served.clone();
        let peer = client_id.clone();
        cx.spawn(async move |cx| {
            while let Some(pipe) = rx.next().await {
                let task = cx.update(|cx| calls::serve(cx, pipe, peer.clone()));
                tasks
                    .borrow_mut()
                    .retain(|task: &gpui_kit::Task<_>| !task.is_ready());
                tasks.borrow_mut().push(task);
            }
        })
        .detach();
        pair::open_invite_for(
            InviteTarget::Local {
                name: "Home".into(),
                host_id: Some(host_id.clone()),
                workspace: Workspace::get(cx).local_id().workspace.clone(),
            },
            w,
            cx,
        );
    });
    client.update(|_, cx| {
        remote::set_client_id(client_id, cx);
        let online = online.clone();
        pair::set_pipe_opener(
            move |_| {
                if !online.get() {
                    return Err(Error::Other("Test link is down".into()));
                }
                let (client, server) = Pipe::pair();
                tx.unbounded_send(server).unwrap();
                Ok(client)
            },
            cx,
        );
    });
    wait_until(&mut home, |cx| cx.find("remote.invite.code").is_some());
    let code = label(&mut home, "remote.invite.code").unwrap();
    client.press("secondary-shift-c");
    client.click("remote.connect.code");
    client.input(&code);
    client.click("remote.connect.continue");
    assert_eq!(
        label(&mut client, "remote.connect.hostFingerprint"),
        label(&mut home, "remote.invite.fingerprint"),
    );
    client.click("remote.connect.knock");
    wait_until(&mut home, |cx| cx.find("remote.confirm.approve").is_some());
    home.click("remote.confirm.approve");
    wait_until(&mut client, |cx| cx.find("remote.connect.open").is_some());
    client.click("remote.connect.open");
    client.workspace(|w, cx| w.set_current(Some(repo.clone()), cx));

    for app in [&mut home, &mut client] {
        app.click("rail.overview");
        wait_until(app, |cx| event(cx, "CI failed").is_some() && event(cx, "Stale doc").is_some());
        let ci = event(app, "CI failed").unwrap();
        app.click(("right.event", ci));
        wait_until(app, |cx| {
            label(cx, "event.popover.ciCompressed").is_some_and(|s| s.contains("FAILED home::check"))
        });
        assert!(app.find("event.popover.ciSend").is_some());
        app.click("event.popover.ciBrowser");
        assert_eq!(
            app.opened_url(),
            Some(format!("{}/group/app/-/jobs/4813", forge.gitlab()))
        );
        let doc = event(app, "Stale doc").unwrap();
        app.click(("right.event", doc));
        assert!(
            label(app, "event.popover.docDetails")
                .is_some_and(|s| s.contains("change covered files"))
        );
        assert!(app.find("event.popover.update").is_some());
        app.press("escape");
    }

    let doc = event(&mut client, "Stale doc").unwrap();
    client.click(("right.event", doc));
    client.click("event.popover.ignore");
    wait_until(&mut client, |cx| event(cx, "Stale doc").is_none());
    assert!(event(&mut home, "Stale doc").is_some());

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

    client.click("sessions.row.main");
    let readme_row = |cx: &mut VisualTestContext| {
        (0..12usize).find(|&i| label(cx, ("tree.row", i)).as_deref() == Some("README.md"))
    };
    wait_until(&mut client, |cx| readme_row(cx).is_some());
    online.set(false);
    served.borrow_mut().clear();
    wait_until(&mut client, |cx| cx.find("shell.linkBanner.retry").is_some());
    let row = readme_row(&mut client).unwrap();
    client.click(("tree.row", row));
    client.press("space");
    wait_until(&mut client, |cx| cx.find("ql.placeholder").is_some());
    assert!(client.find("ql.markdown").is_none());
    client.press("escape");

    online.set(true);
    client.click("shell.linkBanner.retry");
    wait_until(&mut client, |cx| cx.find("shell.linkBanner").is_none());
    let row = readme_row(&mut client).unwrap();
    client.click(("tree.row", row));
    client.press("space");
    wait_until(&mut client, |cx| cx.find("ql.markdown").is_some());
    client.press("escape");
    client.press("secondary-shift-h");
    client.click(("workspaces.row", 0usize));
    wait_until(&mut client, |cx| cx.find("title.host").is_none());
    assert_eq!(home.workspace(|w, _| w.current().map(String::from)), Some(repo));
}

#[gpui_kit::test]
fn the_host_session_room_previews_clean_indexed_docs_and_working_changes(cx: &mut TestAppContext) {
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
    let workspace = home.workspace(|w, _| w.local_id().workspace.clone());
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
        wait_until(app, |cx| cx.find("room.lens.preview").is_some());
        app.click("room.lens.preview");
        wait_until(app, |cx| {
            cx.find("room.preview.markdown").is_some()
                && cx.find("room.preview.openSource").is_some()
        });
        app.click("room.preview.openSource");
        wait_until(app, |cx| cx.find("doc.file.guide.md").is_some());
        app.click("doc.session-overview");
        app.click("room.lens.changes");
        wait_until(app, |cx| {
            (0..8usize).any(|i| {
                label(cx, ("overview.preview.line", i)).is_some_and(|s| s.contains("from_host"))
            })
        });
    }
}

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use crate::common::*;
use detached_app::remote::{self, PathInfo, RELAY_BLOCK, RelayProbe, fingerprint_for};
use detached_app::{pages, settings};
use detached_core::api;
use detached_core::error::{Error, Result};
use detached_core::settings::Settings as CoreSettings;
use detached_core::state::Cancel;
use detached_core::update::Install;
use detached_core::update::testutil::{Server, keys};
use detached_remote::{PathKind, Relays, SecretKey, enrollment_code};
use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::test::{ScopedWindow, TestWindowExt};
use gpui_kit::{
    ElementId, Entity, ScrollDelta, SharedString, Task, TestAppContext, VisualTestContext, point,
    px,
};
use kernel::calls::{self, Pipe};
use kernel::remote::devices::{self, Access, Command, Reply};
use kernel::remote::{self as kremote, HostInfo, LinkState, NetEndpoint, Remote, knock};
use kernel::update::{HostInstaller, Update, serve_host};

fn says(cx: &mut VisualTestContext, id: impl Into<ElementId>, part: &str) -> bool {
    label(cx, id).is_some_and(|l| l.contains(part))
}

fn manage(host: &TestAppContext, command: Command) -> Reply {
    let task = host.update(|cx| devices::local(cx, command));
    host.foreground_executor().block_test(task).unwrap()
}

fn paired(host: &TestAppContext, endpoint: &str) -> bool {
    host.read(|cx| devices::snapshot(cx).unwrap().paired.contains_key(endpoint))
}

fn pair_device(host: &TestAppContext, app: &mut TestApp, endpoint: &str, name: &str) {
    let Reply::Invite(inv) = manage(host, Command::Invite) else {
        panic!("expected invite");
    };
    let (client_pipe, server_pipe) = Pipe::pair();
    let ep = endpoint.to_owned();
    let _serve = host.update(|cx| calls::serve(cx, server_pipe, ep));
    let name = name.to_owned();
    let task =
        app.update(|_, cx| cx.spawn(async move |cx| knock(client_pipe, inv.code, name, cx).await));
    let pairing = app.foreground_executor().block_test(task).unwrap();
    let knock = pairing.knock.id.clone();
    manage(host, Command::Approve { knock });
    app.foreground_executor()
        .block_test(pairing.wait(std::future::ready(true)))
        .unwrap();
}

/// Another machine the app is connected to.
struct Far {
    host: TestAppContext,
    remote: Entity<Remote>,
    id: String,
    me: String,
    config: std::path::PathBuf,
    /// Off while it restarts.
    up: Rc<Cell<bool>>,
    feeds: Rc<RefCell<Vec<Task<Result<()>>>>>,
    _dir: tempfile::TempDir,
    _accept: Task<()>,
}

fn far(cx: &mut TestAppContext, app: &mut TestApp, seed: impl FnOnce(&mut gpui_kit::App)) -> Far {
    let host = cx.new_app();
    let sb = Sandbox::new();
    let folder = sb.path("repos");
    std::fs::create_dir(&folder).unwrap();
    api::add_folder(&sb.state, None, folder.display().to_string()).unwrap();
    let config = sb.state.config_dir.clone();
    let home = api::get_settings(&sb.state).workspaces[0].id.clone();
    let Sandbox { dir, state } = sb;
    host.executor().allow_parking();
    let id = SecretKey::generate().public().to_string();
    let endpoint = id.clone();
    host.update(|cx| {
        kernel::init(Arc::new(state), cx);
        let info = move |_: &gpui_kit::App| HostInfo {
            endpoint_id: Some(endpoint.clone()),
            ..HostInfo::default()
        };
        kremote::serve_info(info, cx);
        seed(cx);
    });
    manage(&host, Command::SetEnabled(true));
    let me = SecretKey::generate().public().to_string();
    pair_device(&host, app, &me, "Office Mac");

    let (tx, mut rx) = mpsc::unbounded::<Pipe>();
    let feeds = Rc::new(RefCell::new(vec![]));
    let (served, peer) = (feeds.clone(), me.clone());
    let accept = host.update(|cx| {
        kernel::spawn(cx, async move |cx| {
            while let Some(pipe) = rx.next().await {
                let peer = peer.clone();
                let feed = cx.update(|cx| calls::serve(cx, pipe, peer));
                served.borrow_mut().push(feed);
            }
        })
    });
    let up = Rc::new(Cell::new(true));
    let (on, host_id, client) = (up.clone(), id.clone(), me.clone());
    let remote = app.update(|_, cx| {
        remote::set_client_id(client, cx);
        let open = move || {
            std::future::ready(match on.get() {
                true => open_test_pipe(&tx),
                false => Err(Error::Other("restarting".into())),
            })
        };
        let remote = Remote::connect(host_id, home, open, cx);
        remote::register_host("Home server".into(), remote.clone(), cx);
        remote
    });
    let far = Far {
        host,
        remote,
        id,
        me,
        config,
        up,
        feeds,
        _dir: dir,
        _accept: accept,
    };
    far.wait(app, LinkState::Online);
    far
}

impl Far {
    fn wait(&self, app: &mut TestApp, state: LinkState) {
        wait_until(app, |cx| {
            cx.update(|_, cx| self.remote.read(cx).state() == &state)
        });
    }

    fn relays(&self) -> Relays {
        CoreSettings::load(&self.config)
            .block(RELAY_BLOCK)
            .unwrap_or_default()
    }
}

fn open_machines(app: &mut TestApp) {
    app.update(|w, cx| pages::open(pages::MACHINES, w, cx));
    wait_until(app, |cx| cx.find("machines").is_some());
}

/// Gives `act` the last element of `path` and what holds it.
fn reach(mut at: ScopedWindow, path: &[ElementId], act: &mut dyn FnMut(ScopedWindow, ElementId)) {
    match path {
        [last] => act(at, last.clone()),
        [first, rest @ ..] => reach(at.within(first.clone()), rest, act),
        [] => {}
    }
}

/// Clicks what is at `path` on the Machines page, scrolled to when an edge hides it.
/// Presses the button that does it in the question `id`.
fn agree(app: &mut TestApp, id: &str) {
    let go = SharedString::from(format!("{id}.go"));
    wait_until(app, |cx| cx.find(go.clone()).is_some());
    app.click(go);
}

fn tap(app: &mut TestApp, path: &[ElementId]) {
    app.update(|w, cx| {
        let page = w.find("machines").bounds();
        let mut there = page;
        reach(w.within("machines"), path, &mut |at, id| {
            there = at.find(id).bounds();
        });
        if there.bottom() > page.bottom() {
            let up = page.center().y - there.center().y;
            let by = ScrollDelta::Pixels(point(px(0.), up));
            w.within("machines").scroll("body", by, cx);
            w.render_frame(cx);
        }
        reach(w.within("machines"), path, &mut |mut at, id| {
            at.click(id, cx)
        });
    });
}

/// The second machine on the page: the first is this one.
fn there() -> ElementId {
    ("machines.machine", 1usize).into()
}

struct Installer(Arc<Mutex<Vec<String>>>);

impl HostInstaller for Installer {
    fn install(&self, version: &str, _: &Cancel) -> Result<()> {
        self.0.lock().unwrap().push(format!("install {version}"));
        Err(Error::Other("Fake package manager refused".into()))
    }

    fn restart(&self) -> Result<()> {
        self.0.lock().unwrap().push("restart".into());
        Ok(())
    }
}

#[gpui_kit::test]
fn letting_others_in_starting_at_login_and_relays_change_at_once(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    let config = app.sb.state.config_dir.clone();
    let data = app.sb.state.data_dir.clone();
    let relays = || {
        CoreSettings::load(&config)
            .block::<Relays>(RELAY_BLOCK)
            .unwrap_or_default()
    };
    let logins = Arc::new(Mutex::new(vec![]));
    let enrolled = Arc::new(Mutex::new(vec![]));
    let relay = SecretKey::generate().public();
    let words = fingerprint_for(&relay.to_string());
    let (log, codes, shown) = (logins.clone(), enrolled.clone(), words.clone());
    app.update(|_, cx| {
        let login = move |on| {
            log.lock().unwrap().push(on);
            Ok(())
        };
        remote::set_start_at_login_runner(login, cx);
        let probe = move |_| {
            Ok(RelayProbe {
                id: relay,
                fingerprint: shown.clone(),
                latency_ms: 18,
            })
        };
        remote::set_relay_probe(probe, cx);
        let enroll = move |url: String, _: String, code: String, _: &mut _| {
            codes.lock().unwrap().push((url, code));
            Task::ready(Ok(()))
        };
        kremote::serve_relay_enroll(enroll, cx);
        settings::open(cx, "remote");
    });

    wait_until(app, |cx| says(cx, "network.access.state", "Off."));
    assert!(!data.join("remote-devices.json").exists());
    wait_until(app, |cx| ready(cx, "network.access"));
    reveal_setting(app, "network.access");
    app.click("network.access");
    wait_until(app, |cx| says(cx, "network.access.state", "On."));
    assert!(app.update(|_, cx| devices::snapshot(cx).unwrap().enabled));
    wait_until(app, |cx| ready(cx, "network.login"));
    app.click("network.login");
    wait_until(app, |_| *logins.lock().unwrap() == [true]);

    // Nobody is connected, so nothing asks.
    wait_until(app, |cx| ready(cx, "network.access"));
    app.click("network.access");
    wait_until(app, |cx| says(cx, "network.access.state", "Off."));

    reveal_setting(app, "network.public");
    wait_until(app, |cx| ready(cx, "network.public"));
    app.click("network.public");
    wait_until(app, |_| !relays().public);

    wait_until(app, |cx| ready(cx, "network.relay.add"));
    app.click("network.relay.add");
    app.input("not a code");
    reveal_setting(app, "network.relay.check");
    app.click("network.relay.check");
    assert!(says(app, "network.relay.fault", "dtch-srv-1"));
    let code = enrollment_code("relay.example.dev", &[0x42; 32]);
    app.press("secondary-a");
    app.input(&code);
    app.click("network.relay.check");
    wait_until(app, |cx| {
        says(cx, "network.relay.words", &words.join(" · "))
    });
    assert!(relays().owned.is_empty());
    reveal_setting(app, "network.relay.enroll");
    app.click("network.relay.enroll");
    wait_until(app, |cx| {
        cx.find(("network.relay", 0usize)).is_some() && cx.find("network.relay.code").is_none()
    });
    assert_eq!(
        *enrolled.lock().unwrap(),
        [("https://relay.example.dev/".to_owned(), code)]
    );
    assert_eq!(relays().owned.len(), 1);

    wait_until(app, |cx| ready(cx, "network.public"));
    app.update(|w, cx| w.within(("network.relay", 0usize)).click("remove", cx));
    app.click("network.sure.cancel");
    assert_eq!(relays().owned.len(), 1);
    app.update(|w, cx| w.within(("network.relay", 0usize)).click("remove", cx));
    app.click("network.sure.go");
    wait_until(app, |_| relays().owned.is_empty());
}

#[gpui_kit::test]
fn the_network_page_of_another_machine_changes_that_machine(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    let checks = Rc::new(Cell::new(0));
    let ran = checks.clone();
    let far = far(cx, app, |cx| {
        let check = move |_: &gpui_kit::App| {
            ran.set(ran.get() + 1);
            Task::ready(Ok(NetEndpoint {
                udp_v4: true,
                ..NetEndpoint::default()
            }))
        };
        kremote::serve_network_check(check, cx);
    });
    let relay = "https://relay.example.dev/";
    app.update(|_, cx| {
        remote::set_network_check(|cx| Task::ready(Ok(remote::client_network(cx))), cx);
        remote::set_direct_check(|_, _| Task::ready(Ok(String::new())), cx);
        let blocked = NetEndpoint {
            relay_latencies: [(relay.to_owned(), Some(18))].into(),
            ..NetEndpoint::default()
        };
        remote::set_client_network(Some(blocked), cx);
        let path = PathInfo {
            kind: PathKind::Relayed,
            latency_ms: Some(18),
        };
        remote::set_host_path(&far.id, Some(path), cx);
        remote::set_host_route(&far.id, Some(relay.into()), cx);
        remote::switch_to_host(far.remote.clone(), cx);
        settings::open(cx, "remote");
    });
    wait_until(app, |cx| says(cx, "settings.remote", "Home server"));

    reveal_setting(app, "network.check");
    app.click("network.check");
    wait_until(app, |cx| cx.find("network.verdict").is_some());
    assert_eq!(checks.get(), 1);
    assert!(says(app, "network.verdict", "here blocks direct traffic"));
    assert!(says(app, "network.check.here", "blocks"));
    assert_eq!(label(app, "network.check.there").as_deref(), Some("Open"));
    assert_eq!(
        label(app, ("network.check.relay", 0usize)).as_deref(),
        Some("18 ms")
    );

    reveal_setting(app, "network.public");
    wait_until(app, |cx| ready(cx, "network.public"));
    app.click("network.public");
    wait_until(app, |_| !far.relays().public);
    let mine = CoreSettings::load(&app.sb.state.config_dir);
    assert!(mine.block::<Relays>(RELAY_BLOCK).is_none());

    // It would cut this computer off, so it asks.
    reveal_setting(app, "network.access");
    wait_until(app, |cx| ready(cx, "network.access"));
    app.click("network.access");
    wait_until(app, |cx| cx.find("network.access.keep").is_some());
    app.click("network.access.keep");
    assert!(app.find("network.access.off").is_none());
    app.click("network.access");
    wait_until(app, |cx| cx.find("network.access.off").is_some());
    app.click("network.access.off");
    far.wait(app, LinkState::Refused(Access::Off));
    assert!(!far.host.read(|cx| devices::snapshot(cx).unwrap().enabled));
}

#[gpui_kit::test]
fn a_machine_shuts_others_out_and_forgets_this_one(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    let far = far(cx, app, |_| {});
    let lost = SecretKey::generate().public().to_string();
    pair_device(&far.host, app, &lost, "Lost laptop");
    open_machines(app);
    let row = |far: &Far, endpoint: &str| -> ElementId {
        let n = far.host.read(|cx| {
            let devices = devices::snapshot(cx).unwrap();
            devices.paired.keys().position(|k| k == endpoint).unwrap()
        });
        ("machine.may", n).into()
    };
    let listed = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            let second = ("machine.may", 1usize);
            w.within(there()).try_find(second).is_some()
        })
    };
    wait_until(app, listed);

    let other = row(&far, &lost);
    tap(app, &[there(), other.clone(), "shutOut".into()]);
    wait_until(app, |cx| cx.find("machine.shutOut.cancel").is_some());
    app.press("enter");
    wait_until(app, |cx| cx.find("machine.shutOut").is_none());
    assert!(paired(&far.host, &lost));
    tap(app, &[there(), other, "shutOut".into()]);
    agree(app, "machine.shutOut");
    // The page hears of it after the host; until then its rows have the old numbers.
    wait_until(app, |cx| !paired(&far.host, &lost) && !listed(cx));

    let mine = row(&far, &far.me);
    tap(app, &[there(), mine, "shutOut".into()]);
    agree(app, "machine.shutOut");
    far.wait(app, LinkState::Refused(Access::Revoked));
    wait_until(app, |cx| {
        cx.update(|w, _| {
            let state = w.within(there()).try_find("machine.state");
            state.is_some_and(|s| {
                s.label()
                    .is_some_and(|l| l.contains("shut this computer out"))
            })
        })
    });

    tap(app, &[there(), "forget".into()]);
    agree(app, "machine.remove");
    wait_until(app, |cx| {
        cx.find(("machines.machine", 1usize)).is_none()
            && cx.update(|_, cx| remote::hosts(cx).is_empty())
    });
}

#[gpui_kit::test]
fn a_machine_that_never_answered_is_not_called_empty(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.update(|_, cx| {
        let silent = || std::future::ready(Err(Error::Other("Refused".into())));
        let host = Remote::connect("machine-1".into(), "ws".into(), silent, cx);
        remote::register_host("Studio".into(), host, cx);
    });
    open_machines(app);
    let work = app.update(|w, _| {
        let row = w.within(there()).try_find("machine.row");
        row.and_then(|r| r.label().map(String::from))
    });
    let shows = "What is on it shows once it answers";
    assert_eq!(work.as_deref(), Some(shows));
}

#[gpui_kit::test]
fn a_machine_updates_and_restarts_after_a_yes(cx: &mut TestAppContext) {
    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", b"deb", &sign(b"deb"));
    let calls = Arc::new(Mutex::new(vec![]));
    let app = &mut open_app(cx);
    let (base, log) = (server.base.clone(), calls.clone());
    let far = far(cx, app, |cx| {
        Update::global(cx).update(cx, |update, _| {
            update.install = Some(Install::Deb);
            update.feed.base = base;
            update.feed.key = key;
        });
        serve_host(Installer(log), cx);
    });
    open_machines(app);
    let state = |cx: &mut VisualTestContext, part: &str| {
        cx.update(|w, _| {
            let state = w.within(there()).try_find("settings.hostUpdate.state");
            state.is_some_and(|s| s.label().is_some_and(|l| l.contains(part)))
        })
    };
    wait_until(app, |cx| state(cx, "9.9.9 is available"));

    tap(app, &[there(), "settings.hostUpdate.install".into()]);
    tap(app, &[there(), "settings.hostUpdate.cancel".into()]);
    assert!(calls.lock().unwrap().is_empty());
    tap(app, &[there(), "settings.hostUpdate.install".into()]);
    tap(app, &[there(), "settings.hostUpdate.accept".into()]);
    wait_until(app, |cx| state(cx, "Fake package manager refused"));
    assert_eq!(*calls.lock().unwrap(), ["install 9.9.9"]);

    tap(app, &[there(), "settings.hostUpdate.restart".into()]);
    tap(app, &[there(), "settings.hostUpdate.accept".into()]);
    wait_until(app, |_| calls.lock().unwrap().len() == 2);

    far.up.set(false);
    far.feeds.borrow_mut().clear();
    far.wait(app, LinkState::Reconnecting);
    far.up.set(true);
    app.update(|_, cx| far.remote.read(cx).retry());
    far.wait(app, LinkState::Online);
    wait_until(app, |cx| state(cx, "9.9.9 is available"));
}

#[gpui_kit::test]
fn access_stays_off_with_settings_of_an_older_version(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        sb.state
            .set_block("panels", serde_json::json!({ "cap": 2 }))
            .unwrap();
        let relays = Relays {
            public: false,
            owned: vec![],
        };
        sb.state.set_block(RELAY_BLOCK, relays).unwrap();
        let keys = sb.state.config_dir.join("keymap.json");
        std::fs::write(keys, r#"{"panel.panels": "Cmd+7"}"#).unwrap();
    });
    let data = app.sb.state.data_dir.clone();
    app.update(|_, cx| {
        assert!(kernel::core(cx).run_startup_chores());
        remote::install(true, cx);
        settings::open(cx, "remote");
    });
    wait_until(app, |cx| says(cx, "network.access.state", "Off."));
    assert_eq!(app.find("network.access").unwrap().checked(), Some(false));
    assert_eq!(app.find("network.public").unwrap().checked(), Some(false));
    assert!(!data.join("remote-devices.json").exists());
}

#[gpui_kit::test]
fn the_network_page_is_reachable_in_a_small_window_with_large_text(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    compact_large_text(app);
    app.update(|_, cx| settings::open(cx, "remote"));
    wait_until(app, |cx| ready(cx, "network.relay.add"));
    reveal_setting(app, "network.relay.add");
    app.click("network.relay.add");
    for id in [
        "network.relay.cancel",
        "network.relay.check",
        "network.check",
    ] {
        reveal_setting(app, id);
        assert_reachable(app, id);
    }
}

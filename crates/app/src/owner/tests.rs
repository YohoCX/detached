use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use detached_core::git::testutil::Sandbox;
#[cfg(unix)]
use detached_core::testutil::eventually;
use futures::channel::oneshot;
use gpui_kit::{TestAppContext, test::TestWindowExt};

use super::*;

fn boot_windowless(cx: &mut TestAppContext) -> (tempfile::TempDir, PathBuf) {
    boot_windowless_with(cx, |_| {})
}

fn boot_windowless_with(
    cx: &mut TestAppContext,
    seed: impl FnOnce(&detached_core::state::AppState),
) -> (tempfile::TempDir, PathBuf) {
    let Sandbox { dir, state } = Sandbox::new();
    seed(&state);
    let data = state.data_dir.clone();
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_quit_mode(gpui_kit::QuitMode::Explicit);
        cx.set_reduce_motion(true);
        crate::actions::init(cx);
        kernel::ui_state::init(dir.path(), cx);
        crate::keymap::bind(&BTreeMap::new(), cx);
        kernel::init(Arc::new(state), cx);
        crate::register(cx);
    });
    (dir, data)
}

fn send_show(cx: &mut TestAppContext, data: &Path, display: DisplayEnv) -> Result<()> {
    let data = data.to_path_buf();
    let run = std::thread::spawn(move || owner::show(&data, display));
    let start = Instant::now();
    while !run.is_finished() {
        assert!(
            start.elapsed() < detached_core::testutil::scaled(Duration::from_secs(10)),
            "show timed out"
        );
        let tick = cx.executor().timer(Duration::from_millis(10));
        cx.foreground_executor().block_test(tick);
    }
    run.join().unwrap()
}

type FakeDisplay = Rc<RefCell<Option<GraphicalEnvironment>>>;

fn install_fake_windowing(
    cx: &mut TestAppContext,
    fail: Option<&'static str>,
) -> (FakeDisplay, Rc<RefCell<Vec<&'static str>>>) {
    let display = Rc::new(RefCell::new(None));
    let log = Rc::new(RefCell::new(vec![]));
    let (w_read, w_set, log_set) = (display.clone(), display.clone(), log.clone());
    cx.update(|cx| {
        cx.global_mut::<Owner>().windowing = Windowing {
            environment: Rc::new(move |_| w_read.borrow().clone()),
            request: Rc::new(move |req, _| {
                let kind = match req {
                    WindowingRequest::Headless => "headless",
                    WindowingRequest::Windowed(_) => "windowed",
                };
                log_set.borrow_mut().push(kind);
                if let Some(msg) = fail {
                    return Task::ready(Err(Error::Other(msg.into())));
                }
                *w_set.borrow_mut() = match req {
                    WindowingRequest::Headless => None,
                    WindowingRequest::Windowed(env) => Some(env),
                };
                Task::ready(Ok(()))
            }),
        };
    });
    (display, log)
}

#[gpui_kit::test]
fn a_windowless_host_shows_on_ask_activates_when_open_and_returns_headless(
    cx: &mut TestAppContext,
) {
    let (_dir, data) = boot_windowless(cx);
    let bound = owner::bind(&owner::socket(&data)).unwrap();
    cx.update(|cx| {
        watch_window_close(true, cx);
        attach(bound, |_, _| Task::ready(Ok(Value::Null)), cx).unwrap();
    });
    let (windowed, log) = install_fake_windowing(cx, None);
    assert!(cx.update(|cx| cx.windows().is_empty()));

    let display = DisplayEnv {
        wayland_display: Some("wayland-1".into()),
        x11_display: Some(":1".into()),
        xdg_runtime_dir: Some("/run/user/1000".into()),
        ..DisplayEnv::default()
    };
    send_show(cx, &data, display.clone()).unwrap();
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
    assert!(windowed.borrow().is_some());
    assert_eq!(&*log.borrow(), &["windowed"]);
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    assert_eq!(
        cx.update(|cx| kernel::core(cx).env().display),
        Some(display.clone())
    );

    send_show(cx, &data, display.clone()).unwrap();
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
    assert_eq!(&*log.borrow(), &["windowed"]);

    let w = cx.update(|cx| cx.windows()[0]);
    cx.update(|cx| w.update(cx, |_, w, _| w.remove_window()))
        .unwrap();
    cx.run_until_parked();
    assert!(cx.update(|cx| cx.windows().is_empty()));
    assert!(windowed.borrow().is_none());
    assert!(cx.update(|cx| kernel::core(cx).env().display.is_none()));
    assert!(owner::bind(&owner::socket(&data)).is_err_and(|e| owner::is_in_use(&e)));
    assert_eq!(&*log.borrow(), &["windowed", "headless"]);

    send_show(cx, &data, display).unwrap();
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
    assert!(windowed.borrow().is_some());
    assert_eq!(&*log.borrow(), &["windowed", "headless", "windowed"]);
}

#[gpui_kit::test]
fn closing_the_last_window_can_keep_live_chats_in_the_background(cx: &mut TestAppContext) {
    let (_dir, data) = boot_windowless(cx);
    let bound = owner::bind(&owner::socket(&data)).unwrap();
    cx.update(|cx| {
        watch_window_close(false, cx);
        attach(bound, |_, _| Task::ready(Ok(Value::Null)), cx).unwrap();
    });
    let (windowed, _) = install_fake_windowing(cx, None);
    send_show(cx, &data, DisplayEnv::default()).unwrap();
    let handle = cx.update(|cx| {
        let chat = crate::chat::session("/x/api", 0, cx);
        chat.update(cx, |s, _| s.topic = Some("review login".into()));
        crate::shell::main_window(cx).unwrap()
    });
    let mut window = gpui_kit::VisualTestContext::from_window(handle, cx);
    assert!(!window.simulate_close());
    window.update(|w, cx| w.click("closing.cancel", cx));
    cx.run_until_parked();
    assert!(windowed.borrow().is_some());
    assert!(!window.simulate_close());
    window.update(|w, cx| w.click("closing.main", cx));
    cx.run_until_parked();
    assert!(windowed.borrow().is_none());
    send_show(cx, &data, DisplayEnv::default()).unwrap();
    assert!(cx.read(|cx| !crate::chat::live(cx).is_empty()));
}

#[gpui_kit::test]
fn a_failed_windowing_switch_returns_the_error_and_opens_no_window(cx: &mut TestAppContext) {
    let (_dir, data) = boot_windowless(cx);
    let bound = owner::bind(&owner::socket(&data)).unwrap();
    cx.update(|cx| attach(bound, |_, _| Task::ready(Ok(Value::Null)), cx).unwrap());
    let (windowed, log) = install_fake_windowing(cx, Some("cannot reach display"));

    let err = send_show(cx, &data, DisplayEnv::default())
        .unwrap_err()
        .to_string();
    assert!(err.contains("cannot reach display"), "{err}");
    assert!(windowed.borrow().is_none());
    assert!(cx.update(|cx| cx.windows().is_empty()));
    assert_eq!(&*log.borrow(), &["windowed"]);
}

#[gpui_kit::test]
fn concurrent_shows_while_headless_open_only_one_window(cx: &mut TestAppContext) {
    let (_dir, data) = boot_windowless(cx);
    let bound = owner::bind(&owner::socket(&data)).unwrap();
    cx.update(|cx| attach(bound, |_, _| Task::ready(Ok(Value::Null)), cx).unwrap());

    let (tx, rx) = oneshot::channel::<()>();
    let rx = Rc::new(RefCell::new(Some(rx)));
    let windowed = Rc::new(Cell::new(false));
    let calls = Rc::new(Cell::new(0));
    let (w_read, w_set, calls_set) = (windowed.clone(), windowed.clone(), calls.clone());
    cx.update(|cx| {
        cx.global_mut::<Owner>().windowing = Windowing {
            environment: Rc::new(move |_| w_read.get().then(GraphicalEnvironment::default)),
            request: Rc::new(move |req, cx| {
                calls_set.set(calls_set.get() + 1);
                let wait = rx.borrow_mut().take();
                let w_set = w_set.clone();
                cx.spawn(async move |_| {
                    if let Some(wait) = wait {
                        let _ = wait.await;
                    }
                    w_set.set(matches!(req, WindowingRequest::Windowed(_)));
                    Ok(())
                })
            }),
        };
    });

    let (a, b) = cx.update(|cx| {
        (
            show(DisplayEnv::default(), cx),
            show(DisplayEnv::default(), cx),
        )
    });
    cx.run_until_parked();
    assert_eq!(calls.get(), 1);
    tx.send(()).unwrap();
    cx.foreground_executor().block_test(a).unwrap();
    cx.foreground_executor().block_test(b).unwrap();
    assert_eq!(calls.get(), 1);
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
}

#[gpui_kit::test]
fn dropping_app_during_go_headless_resolves_transition_to_error(cx: &mut TestAppContext) {
    let mut secondary = cx.new_app();
    let (_dir, data) = boot_windowless(&mut secondary);
    let bound = owner::bind(&owner::socket(&data)).unwrap();
    secondary.update(|cx| attach(bound, |_, _| Task::ready(Ok(Value::Null)), cx).unwrap());

    let (_tx, rx) = oneshot::channel::<()>();
    let rx = Rc::new(RefCell::new(Some(rx)));
    secondary.update(|cx| {
        cx.global_mut::<Owner>().windowing = Windowing {
            environment: Rc::new(|_| Some(into_graphical(DisplayEnv::default()))),
            request: Rc::new(move |_, cx| {
                let wait = rx.borrow_mut().take();
                cx.spawn(async move |_| {
                    if let Some(wait) = wait {
                        let _ = wait.await;
                    }
                    Ok(())
                })
            }),
        };
    });

    let transition = secondary.update(|cx| {
        go_headless(cx);
        cx.global::<Owner>().transition.clone().unwrap()
    });
    secondary.run_until_parked();
    drop(secondary);

    let err = cx.foreground_executor().block_test(transition).unwrap_err();
    assert_eq!(err, kernel::app_closed().to_string());
}

#[cfg(unix)]
#[test]
fn a_graphical_launch_hands_off_and_a_restarted_host_reclaims_the_socket() {
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::mpsc;

    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let bound = claim_or_handoff(data, true, &[]).unwrap().unwrap();
    let (send, recv) = mpsc::channel();
    let server = bound
        .serve(
            Arc::default(),
            Box::new(move |_, ask| {
                send.send(ask).unwrap();
                Ok(Value::Null)
            }),
        )
        .unwrap();
    assert!(claim_or_handoff(data, true, &[]).is_err_and(|e| owner::is_in_use(&e)));
    let paths = [data.join("notes.md")];
    assert!(claim_or_handoff(data, false, &paths).unwrap().is_none());
    assert_eq!(recv.try_recv().unwrap(), Ask::Show(current_display()));
    assert_eq!(recv.try_recv().unwrap(), Ask::Open(paths.to_vec()));
    drop(server);

    let socket = owner::socket(data);
    drop(UnixListener::bind(&socket).unwrap());
    // A program that another test starts holds the listener until its exec.
    eventually("the closed socket is let go", || {
        UnixStream::connect(&socket).is_err()
    });
    assert!(socket.exists());
    let restarted = claim_or_handoff(data, true, &[]).unwrap().unwrap();
    assert_eq!(restarted.path(), socket);
}

#[gpui_kit::test]
fn keeping_work_in_the_background_survives_an_ask_window(cx: &mut TestAppContext) {
    use gpui_kit::{AppContext as _, Context, IntoElement, Render, WindowKind, WindowOptions, div};

    struct AskStub;
    impl Render for AskStub {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    let (_dir, data) = boot_windowless(cx);
    let bound = owner::bind(&owner::socket(&data)).unwrap();
    cx.update(|cx| {
        watch_window_close(false, cx);
        attach(bound, |_, _| Task::ready(Ok(Value::Null)), cx).unwrap();
    });
    let (windowed, _) = install_fake_windowing(cx, None);
    send_show(cx, &data, DisplayEnv::default()).unwrap();
    let handle = cx.update(|cx| {
        let chat = crate::chat::session("/x/api", 0, cx);
        chat.update(cx, |s, _| s.topic = Some("review login".into()));
        crate::shell::main_window(cx).unwrap()
    });
    let mut window = gpui_kit::VisualTestContext::from_window(handle, cx);
    assert!(!window.simulate_close());
    window.update(|w, cx| w.click("closing.main", cx));
    cx.run_until_parked();
    assert!(windowed.borrow().is_none());

    // An ask popup opens and closes after the user chose to keep running.
    *windowed.borrow_mut() = Some(GraphicalEnvironment::default());
    let ask = cx.update(|cx| {
        cx.open_window(
            WindowOptions {
                kind: WindowKind::PopUp,
                ..Default::default()
            },
            |_, cx| cx.new(|_| AskStub),
        )
        .unwrap()
    });
    cx.update(|cx| ask.update(cx, |_, w, _| w.remove_window()))
        .unwrap();
    cx.run_until_parked();
    assert!(windowed.borrow().is_none());

    // Opening a workspace window again clears the background choice.
    send_show(cx, &data, DisplayEnv::default()).unwrap();
    assert!(windowed.borrow().is_some());
    let main = cx.update(|cx| crate::shell::main_window(cx).unwrap());
    cx.update(|cx| main.update(cx, |_, w, _| w.remove_window()))
        .unwrap();
    cx.run_until_parked();
    assert!(windowed.borrow().is_some());
}

#[gpui_kit::test]
fn quitting_without_a_window_opens_one_when_work_is_running(cx: &mut TestAppContext) {
    let (_dir, data) = boot_windowless(cx);
    let bound = owner::bind(&owner::socket(&data)).unwrap();
    cx.update(|cx| {
        watch_window_close(false, cx);
        attach(bound, |_, _| Task::ready(Ok(Value::Null)), cx).unwrap();
    });
    let (windowed, log) = install_fake_windowing(cx, None);

    cx.update(crate::dock::quit);
    cx.run_until_parked();
    assert!(cx.update(|cx| cx.windows().is_empty()));
    assert!(log.borrow().is_empty());

    cx.update(|cx| {
        let chat = crate::chat::session("/x/api", 0, cx);
        chat.update(cx, |s, _| s.topic = Some("review login".into()));
        crate::dock::quit(cx);
    });
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
    assert!(windowed.borrow().is_some());
    let handle = cx.update(|cx| crate::shell::main_window(cx).unwrap());
    let mut window = gpui_kit::VisualTestContext::from_window(handle, cx);
    window.update(|w, cx| w.click("closing.cancel", cx));
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
}

#[gpui_kit::test]
fn a_windowless_run_leaves_a_crash_notice_for_the_first_window(cx: &mut TestAppContext) {
    let crash = "2026-01-02T00-00-00.000Z.txt";
    let (_dir, data) = boot_windowless_with(cx, |state| {
        let crashes = state.config_dir.join("crashes");
        std::fs::create_dir_all(&crashes).unwrap();
        std::fs::write(crashes.join(crash), "panic").unwrap();
    });
    let assert_unseen = |cx: &mut TestAppContext| {
        let done = cx.update(|cx| kernel::blocking::run(cx, || ()));
        cx.foreground_executor().block_test(done);
        cx.run_until_parked();
        assert_eq!(
            cx.read(|cx| kernel::ui_state::get::<String>("crash.seen", cx)),
            None
        );
        assert!(cx.read(|cx| {
            kernel::activity::Activity::global(cx)
                .read(cx)
                .notices
                .is_empty()
        }));
    };
    assert_unseen(cx);
    let check = cx.update(kernel::crash::check);
    cx.foreground_executor().block_test(check);
    assert_unseen(cx);

    let smoke = cx.update(crate::shell::open_smoke).unwrap();
    assert_unseen(cx);
    cx.update(|cx| smoke.update(cx, |_, w, _| w.remove_window()))
        .unwrap();
    cx.run_until_parked();

    let bound = owner::bind(&owner::socket(&data)).unwrap();
    cx.update(|cx| attach(bound, |_, _| Task::ready(Ok(Value::Null)), cx).unwrap());
    let _ = install_fake_windowing(cx, None);
    send_show(cx, &data, DisplayEnv::default()).unwrap();

    let start = Instant::now();
    let seen = |cx: &TestAppContext| {
        cx.read(|cx| kernel::ui_state::get::<String>("crash.seen", cx))
            .as_deref()
            == Some(crash)
    };
    while !seen(cx) {
        assert!(
            start.elapsed() < detached_core::testutil::scaled(Duration::from_secs(10)),
            "crash notice never appeared after opening the first window"
        );
        let tick = cx.executor().timer(Duration::from_millis(10));
        cx.foreground_executor().block_test(tick);
        cx.run_until_parked();
    }
    assert!(cx.read(|cx| {
        kernel::activity::Activity::global(cx)
            .read(cx)
            .notices
            .iter()
            .any(|n| n.title.contains("hit an error"))
    }));
}

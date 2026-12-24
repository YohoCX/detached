//! Routes owner socket requests to tab reads and env prompts, window handoff, and device recovery.

#[cfg(any(target_os = "linux", test))]
pub mod service;

use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc as reply;

use detached_core::error::{Error, Result};
#[cfg(unix)]
use detached_core::owner::Recovery;
use detached_core::owner::{self, Ask, Bound, DisplayEnv, Server, Tabs};
use detached_core::secrets;
use futures::channel::mpsc;
use futures::future::Shared;
use futures::lock::Mutex;
use futures::{FutureExt, StreamExt};
use gpui_kit::{App, Global, GraphicalEnvironment, Task, Window, WindowingRequest};
use kernel::blocking;
#[cfg(unix)]
use kernel::{activity::Activity, remote::devices};
use serde_json::Value;

type RequestWindowing = dyn Fn(WindowingRequest, &mut App) -> Task<Result<()>>;
type ReadEnvironment = dyn Fn(&App) -> Option<GraphicalEnvironment>;

#[derive(Clone)]
struct Windowing {
    environment: Rc<ReadEnvironment>,
    request: Rc<RequestWindowing>,
}

impl Default for Windowing {
    fn default() -> Self {
        Self {
            environment: Rc::new(App::graphical_environment),
            request: Rc::new(|req, cx| {
                let task = cx.request_windowing(req);
                cx.spawn(async move |_| task.await.map_err(|e| Error::Other(e.to_string())))
            }),
        }
    }
}

type Transition = Shared<Task<std::result::Result<(), String>>>;

type EnvApproval = Shared<Task<std::result::Result<(), &'static str>>>;

struct Owner {
    /// Each tab's answer to `env run`, asked once and shared while it waits.
    allowed: HashMap<(u64, String), EnvApproval>,
    /// One question at a time, as the next would take its place.
    asking: Arc<Mutex<()>>,
    /// Serializes windowing transitions (`Show` and returning to headless).
    transition: Option<Transition>,
    /// Coalesces concurrent `Show` asks into one window open.
    showing: Option<Transition>,
    windowing: Windowing,
    _server: Option<Server>,
}

impl Global for Owner {}

type Request = (Option<u64>, Ask, reply::Sender<Result<Value>>);

fn setup(
    socket: PathBuf,
    query: impl Fn(&str, &mut App) -> Task<Result<Value>> + 'static,
    cx: &mut App,
) -> (Arc<Tabs>, owner::Handler) {
    let tabs = Arc::new(Tabs::default());
    let (tx, mut rx) = mpsc::unbounded::<Request>();
    let closing = || Error::Other("Detached is closing.".into());
    let handle: owner::Handler = Box::new(move |tab, ask| {
        let (send, answer) = reply::channel();
        tx.unbounded_send((tab, ask, send)).map_err(|_| closing())?;
        answer.recv().map_err(|_| closing())?
    });
    kernel::pty::Ptys::get(cx).set_socket(socket, tabs.clone());
    cx.set_global(Owner {
        allowed: HashMap::new(),
        asking: Arc::default(),
        transition: None,
        showing: None,
        windowing: Windowing::default(),
        _server: None,
    });
    #[cfg(unix)]
    let epoch = detached_core::backend::random();
    kernel::spawn(cx, async move |cx| {
        while let Some((tab, ask, send)) = rx.next().await {
            let answer = cx.update(|cx| match (tab, ask) {
                (_, Ask::Q(q)) => query(&q, cx),
                (Some(tab), Ask::Env(profile)) => env(tab, profile, cx),
                #[cfg(unix)]
                (Some(_), Ask::Events { after }) => Task::ready(
                    serde_json::to_value(Activity::global(cx).read(cx).events(&epoch, after))
                        .map_err(Error::from),
                ),
                #[cfg(unix)]
                (Some(tab), Ask::Message(message)) => {
                    let sent = kernel::inbox::shell_send(cx, tab, message);
                    cx.spawn(async move |_| sent.await.map(Value::String))
                }
                #[cfg(unix)]
                (Some(tab), Ask::Peers { from }) => Task::ready(
                    kernel::inbox::shell_peers(cx, tab, from.as_deref())
                        .and_then(|peers| Ok(serde_json::to_value(peers)?)),
                ),
                #[cfg(unix)]
                (None, Ask::Events { .. } | Ask::Message(_) | Ask::Peers { .. }) => {
                    Task::ready(Err(Error::Other(owner::REFUSED.into())))
                }
                (_, Ask::Open(paths)) => {
                    crate::files::open_paths(cx, paths);
                    Task::ready(Ok(Value::Null))
                }
                (_, Ask::Show(display)) => {
                    let shown = show(display, cx);
                    cx.spawn(async move |_| shown.await.map(|()| Value::Null))
                }
                (_, Ask::PluginDev(dir)) => {
                    let linked = kernel::plugins::add_dev_local(
                        cx,
                        detached_core::plugins::Scope::Global,
                        dir,
                    );
                    cx.spawn(async move |_| {
                        let plugin = linked.await?;
                        Ok(serde_json::json!({
                            "id": plugin.manifest.id,
                            "name": plugin.manifest.name,
                            "dir": plugin.dir.display().to_string(),
                        }))
                    })
                }
                #[cfg(unix)]
                (_, Ask::Recovery(request)) => recover(request, cx),
                (None, Ask::Env(_)) => Task::ready(Err(Error::Other(owner::REFUSED.into()))),
            });
            cx.spawn(async move |_| send.send(answer.await).ok())
                .detach();
        }
    })
    .detach();
    (tabs, handle)
}

#[cfg(unix)]
fn recover(request: Recovery, cx: &mut App) -> Task<Result<Value>> {
    use devices::Command;

    let command = match request {
        Recovery::Devices => Command::List,
        Recovery::Invite => {
            use crate::remote::pair::{default_host_name, local_invitation};

            let workspace = kernel::workspace::Workspace::get(cx)
                .local_id()
                .workspace
                .clone();
            return kernel::spawn_or(
                cx,
                || Err(kernel::app_closed()),
                async move |cx| {
                    let (_, invitation) =
                        local_invitation(default_host_name(), None, workspace, cx).await?;
                    Ok(Value::String(invitation.encode()?))
                },
            );
        }
        Recovery::Pending { code } => {
            return Task::ready(
                devices::invite_status(cx, &code)
                    .and_then(|status| Ok(serde_json::to_value(status)?)),
            );
        }
        Recovery::Approve { knock } => Command::Approve { knock },
        Recovery::Deny { knock } => Command::Deny { knock },
        Recovery::Revoke { endpoint } => Command::Revoke { endpoint },
        Recovery::RemoteOn => Command::SetEnabled(true),
    };
    let task = devices::local(cx, command);
    cx.spawn(async move |_| Ok(serde_json::to_value(task.await?)?))
}

/// Serves an already-bound owner socket; `query` answers `detached-cli q`.
pub fn attach(
    bound: Bound,
    query: impl Fn(&str, &mut App) -> Task<Result<Value>> + 'static,
    cx: &mut App,
) -> Result<()> {
    let (tabs, handle) = setup(bound.path().to_path_buf(), query, cx);
    let server = bound.serve(tabs, handle)?;
    cx.global_mut::<Owner>()._server = Some(server);
    Ok(())
}

/// Opens the socket; `query` answers `detached-cli q`. Resolves once it listens.
pub fn start(
    query: impl Fn(&str, &mut App) -> Task<Result<Value>> + 'static,
    cx: &mut App,
) -> Task<Result<()>> {
    let socket = owner::socket(&kernel::core(cx).data_dir);
    let (tabs, handle) = setup(socket.clone(), query, cx);
    let serving = blocking::run(cx, move || owner::serve(&socket, tabs, handle));
    kernel::spawn_or(
        cx,
        || Err(kernel::app_closed()),
        async move |cx| {
            let server = serving.await.inspect_err(|e| {
                let message = match e {
                    Error::Io(err) if err.kind() == ErrorKind::AddrInUse => String::from(
                        "The detached-cli connection for this data folder is already in use. If another \
                     Detached instance is using this folder, quit it and relaunch this instance.",
                    ),
                    #[cfg(windows)]
                    Error::Io(err) if err.kind() == ErrorKind::PermissionDenied => format!(
                        "This instance could not start detached-cli support ({e}). Check whether another \
                     Detached instance is using this data folder or whether access is denied."
                    ),
                    _ => format!("This instance could not start detached-cli support ({e})."),
                };
                cx.update(|cx| kernel::activity::say(message, true, cx));
            })?;
            cx.update_global::<Owner, _>(|o, _| o._server = Some(server));
            Ok(())
        },
    )
}

/// The launcher's graphical session, sent with `Ask::Show`.
pub fn current_display() -> DisplayEnv {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        let env = GraphicalEnvironment::detect();
        let text = |v: Option<std::ffi::OsString>| v.and_then(|s| s.into_string().ok());
        DisplayEnv {
            wayland_display: text(env.wayland_display),
            x11_display: text(env.x11_display),
            xdg_runtime_dir: text(env.xdg_runtime_dir),
            activation_token: std::env::var("XDG_ACTIVATION_TOKEN")
                .ok()
                .filter(|s| !s.is_empty()),
            session_id: None,
        }
    }
    #[cfg(target_os = "windows")]
    {
        DisplayEnv {
            session_id: GraphicalEnvironment::detect().session_id,
            ..DisplayEnv::default()
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "windows")))]
    {
        DisplayEnv::default()
    }
}

fn into_graphical(env: DisplayEnv) -> GraphicalEnvironment {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        GraphicalEnvironment {
            wayland_display: env.wayland_display.map(Into::into),
            x11_display: env.x11_display.map(Into::into),
            xdg_runtime_dir: env.xdg_runtime_dir.map(Into::into),
            activation_token: env.activation_token,
        }
    }
    #[cfg(target_os = "windows")]
    {
        GraphicalEnvironment {
            session_id: env.session_id,
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "windows")))]
    {
        let _ = env;
        GraphicalEnvironment
    }
}

/// Syncs core's child-process display variables with GPUI's current graphical session.
pub fn sync_display(cx: &App) {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        let env = match cx.try_global::<Owner>() {
            Some(owner) => (owner.windowing.environment)(cx),
            None => cx.graphical_environment(),
        };
        let display = env.map(|env| {
            let text = |v: Option<std::ffi::OsString>| v.and_then(|s| s.into_string().ok());
            DisplayEnv {
                wayland_display: text(env.wayland_display),
                x11_display: text(env.x11_display),
                xdg_runtime_dir: text(env.xdg_runtime_dir),
                activation_token: None,
                session_id: None,
            }
        });
        kernel::core(cx).set_display(display);
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        let _ = cx;
    }
}

#[derive(Default)]
struct Closing {
    headless: bool,
    stay: bool,
}

impl Global for Closing {}

pub(crate) fn quits_on_close(cx: &App) -> bool {
    cx.try_global::<Closing>().is_none_or(|c| !c.headless)
}

pub(crate) fn stay_on_close(cx: &mut App) {
    cx.default_global::<Closing>().stay = true;
}

pub fn watch_window_close(keep_running: bool, cx: &mut App) {
    cx.set_quit_mode(gpui_kit::QuitMode::Explicit);
    cx.set_global(Closing {
        headless: keep_running,
        stay: false,
    });
    cx.on_window_closed(move |cx, _| {
        if cx.windows().is_empty() {
            if keep_running || std::mem::take(&mut cx.global_mut::<Closing>().stay) {
                go_headless(cx);
            } else {
                cx.quit();
            }
        } else if crate::shell::main_window(cx).is_none() {
            crate::shell::dismiss_alerts(cx);
        } else {
            cx.global_mut::<Closing>().stay = false;
        }
    })
    .detach();
}

fn activate_open(cx: &mut App) -> bool {
    let Some(window) = crate::shell::main_window(cx) else {
        return false;
    };
    let _ = window.update(cx, |_, w, _| w.activate_window());
    cx.activate(true);
    true
}

/// Activates an open window, or attaches to `display` and opens one.
pub fn show(display: DisplayEnv, cx: &mut App) -> Task<Result<()>> {
    if activate_open(cx) {
        return Task::ready(Ok(()));
    }
    if let Some(in_flight) = cx.try_global::<Owner>().and_then(|o| o.showing.clone()) {
        return cx.spawn(async move |_| in_flight.await.map_err(Error::Other));
    }
    let (prev, windowing) = match cx.try_global::<Owner>() {
        Some(o) => (o.transition.clone(), o.windowing.clone()),
        None => (None, Windowing::default()),
    };
    let task = kernel::spawn_or(
        cx,
        || Err(kernel::app_closed().to_string()),
        async move |cx| {
            if let Some(prev) = prev {
                let _ = prev.await;
            }
            let result = if cx.update(activate_open) {
                Ok(())
            } else {
                let windowed = cx.update(|cx| (windowing.environment)(cx).is_some());
                let switched = if windowed {
                    Ok(())
                } else {
                    let req = WindowingRequest::Windowed(into_graphical(display));
                    let switch = cx.update(|cx| (windowing.request)(req, cx));
                    switch.await.map_err(|e| e.to_string())
                };
                let opened = switched.and_then(|()| {
                    cx.update(|cx| {
                        sync_display(cx);
                        crate::shell::open(cx).map_err(|e| e.to_string())?;
                        cx.activate(true);
                        Ok(())
                    })
                });
                if !windowed && opened.is_err() {
                    cx.update(go_headless);
                }
                opened
            };
            cx.update(|cx| {
                if cx.has_global::<Owner>() {
                    cx.global_mut::<Owner>().showing = None;
                }
            });
            result
        },
    )
    .shared();
    if cx.has_global::<Owner>() {
        let o = cx.global_mut::<Owner>();
        o.transition = Some(task.clone());
        o.showing = Some(task.clone());
    }
    cx.spawn(async move |_| task.await.map_err(Error::Other))
}

/// Detaches from the display server once the last window closes on a windowless host.
pub fn go_headless(cx: &mut App) {
    let (prev, windowing) = match cx.try_global::<Owner>() {
        Some(o) => (o.transition.clone(), o.windowing.clone()),
        None => (None, Windowing::default()),
    };
    let task = kernel::spawn_or(
        cx,
        || Err(kernel::app_closed().to_string()),
        async move |cx| {
            if let Some(prev) = prev {
                let _ = prev.await;
            }
            let switch = cx.update(|cx| {
                if !cx.windows().is_empty() || (windowing.environment)(cx).is_none() {
                    return None;
                }
                Some((windowing.request)(WindowingRequest::Headless, cx))
            });
            if let Some(switch) = switch {
                if let Err(e) = switch.await {
                    eprintln!("detached: {e}");
                }
                cx.update(|cx| sync_display(cx));
            }
            Ok(())
        },
    )
    .shared();
    if cx.has_global::<Owner>() {
        cx.global_mut::<Owner>().transition = Some(task.clone());
    }
    cx.spawn(async move |_| {
        let _ = task.await;
    })
    .detach();
}

pub fn socket(cx: &App) -> Option<PathBuf> {
    kernel::pty::Ptys::socket(cx)
}

pub fn claim_or_handoff(data: &Path, headless: bool, paths: &[PathBuf]) -> Result<Option<Bound>> {
    let socket = owner::socket(data);
    let err = match owner::bind(&socket) {
        Ok(bound) => return Ok(Some(bound)),
        Err(e) if owner::is_in_use(&e) => e,
        Err(e) => return Err(e),
    };
    if headless {
        if !paths.is_empty() && owner::open(data, paths.to_vec()).is_ok() {
            return Ok(None);
        }
        return Err(err);
    }
    match owner::show(data, current_display()) {
        Ok(()) => {
            if !paths.is_empty() {
                owner::open(data, paths.to_vec())?;
            }
            Ok(None)
        }
        // A Detached from before 0.8.0 owns the socket and refuses `Show` as a CLI ask.
        Err(e) if e.to_string() == owner::REFUSED => Err(Error::Other(
            "An older Detached is running on this data directory; quit it and start again.".into(),
        )),
        Err(show_err) => match owner::bind(&socket) {
            // The previous owner exited between bind and connect.
            Ok(bound) => Ok(Some(bound)),
            Err(_) => Err(show_err),
        },
    }
}

fn env(tab: u64, profile: String, cx: &mut App) -> Task<Result<Value>> {
    let ptys = kernel::pty::Ptys::get(cx);
    let Some(cwd) = ptys.cwd(tab) else {
        return Task::ready(Err(Error::Other(owner::REFUSED.into())));
    };
    let key = (tab, profile.clone());
    let owner = cx.global_mut::<Owner>();
    owner.allowed.retain(|(tab, _), _| ptys.cwd(*tab).is_some());
    let allowed = match owner.allowed.get(&key) {
        Some(allowed) => allowed.clone(),
        None => {
            let allowed = ask(key.clone(), &cwd, cx).shared();
            cx.global_mut::<Owner>()
                .allowed
                .insert(key, allowed.clone());
            allowed
        }
    };
    let core = kernel::core(cx).clone();
    kernel::spawn_or(
        cx,
        || Err(kernel::app_closed()),
        async move |cx| {
            allowed.await.map_err(|e| Error::Other(e.into()))?;
            let values = cx
                .update(|cx| blocking::run(cx, move || secrets::values_for(&core, &profile, &cwd)));
            let values = values
                .await?
                .into_iter()
                .map(|(k, v)| (k, Value::String(v)));
            Ok(Value::Object(values.collect()))
        },
    )
}

fn ask(
    key: (u64, String),
    cwd: &std::path::Path,
    cx: &mut App,
) -> Task<std::result::Result<(), &'static str>> {
    let refused = "The owner did not allow it.";
    let turn = cx.global::<Owner>().asking.clone();
    let title = format!("Allow env profile {:?} in this terminal?", key.1);
    let says = format!(
        "This permission applies to this profile until the terminal closes.\nWorking directory: {}",
        cwd.display()
    );
    kernel::spawn_or(
        cx,
        move || Err(refused),
        async move |cx| {
            let _turn = turn.lock().await;
            let asked = cx.update(|cx| {
                let go = ("Allow this profile", |_: &mut Window, _: &mut App| ());
                let sheet = crate::window::confirm("env.allow", title, says, go);
                let ask = |_, w: &mut Window, cx: &mut App| sheet.answer(w, cx);
                crate::shell::main_window(cx).and_then(|w| w.update(cx, ask).ok())
            });
            let answer = match asked {
                None => Err("No window to ask in."),
                Some(yes) => yes.await.map_or(Err(refused), |_| Ok(())),
            };
            if answer.is_err() {
                cx.update_global::<Owner, _>(|o, _| o.allowed.remove(&key));
            }
            answer
        },
    )
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;
    use std::time::{Duration, Instant};

    use detached_core::git::testutil::Sandbox;
    use futures::channel::oneshot;
    use gpui_kit::{TestAppContext, test::TestWindowExt};

    use super::*;

    fn boot_windowless(cx: &mut TestAppContext) -> (tempfile::TempDir, PathBuf) {
        let Sandbox { dir, state } = Sandbox::new();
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
        use std::os::unix::net::UnixListener;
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
        assert!(socket.exists());
        let restarted = claim_or_handoff(data, true, &[]).unwrap().unwrap();
        assert_eq!(restarted.path(), socket);
    }
}

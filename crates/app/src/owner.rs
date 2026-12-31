//! Routes owner socket requests to tab reads and env prompts, window handoff, and device recovery.

#[cfg(any(target_os = "linux", test))]
pub mod service;

use std::collections::HashMap;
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
use kernel::calls::ScopeId;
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
    query: impl Fn(ScopeId, &str, &mut App) -> Task<Result<Value>> + 'static,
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
                (tab, Ask::Q(q)) => query(query_scope(tab, cx), &q, cx),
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
            use crate::remote::pair::{local_invitation, own_name};

            let workspace = kernel::workspace::Workspace::get(cx)
                .local_id()
                .workspace
                .clone();
            return kernel::spawn_or(
                cx,
                || Err(kernel::app_closed()),
                async move |cx| {
                    let (_, invitation) = local_invitation(own_name(), None, workspace, cx).await?;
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
    query: impl Fn(ScopeId, &str, &mut App) -> Task<Result<Value>> + 'static,
    cx: &mut App,
) -> Result<()> {
    let (tabs, handle) = setup(bound.path().to_path_buf(), query, cx);
    let server = bound.serve(tabs, handle)?;
    cx.global_mut::<Owner>()._server = Some(server);
    Ok(())
}

/// The launcher's graphical session, sent with `Ask::Show`.
pub fn current_display() -> DisplayEnv {
    let version = Some(env!("CARGO_PKG_VERSION").into());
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
            version,
        }
    }
    #[cfg(target_os = "windows")]
    {
        DisplayEnv {
            session_id: GraphicalEnvironment::detect().session_id,
            version,
            ..DisplayEnv::default()
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "windows")))]
    {
        DisplayEnv {
            version,
            ..DisplayEnv::default()
        }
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
                version: None,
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

pub(crate) fn clear_stay(cx: &mut App) {
    if cx.has_global::<Closing>() {
        cx.global_mut::<Closing>().stay = false;
    }
}

pub fn watch_window_close(keep_running: bool, cx: &mut App) {
    cx.set_quit_mode(gpui_kit::QuitMode::Explicit);
    cx.set_global(Closing {
        headless: keep_running,
        stay: false,
    });
    cx.on_window_closed(move |cx, _| {
        if cx.windows().is_empty() {
            if keep_running || cx.global::<Closing>().stay {
                go_headless(cx);
            } else {
                cx.quit();
            }
        } else if kernel::workspace::windows(cx).is_empty() {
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
    if let Some(version) = display.version.as_deref() {
        kernel::update::Update::global(cx).update(cx, |u, cx| u.note_installed(version, cx));
    }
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
                    detached_core::logger::again("app", e.to_string());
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

fn query_scope(tab: Option<u64>, cx: &App) -> ScopeId {
    tab.and_then(|tab| kernel::pty::Ptys::get(cx).tab_context(tab))
        .map(|(ws, _)| ws)
        .filter(|ws| !ws.is_empty())
        .map(ScopeId::local)
        .unwrap_or_else(|| kernel::workspace::Workspace::get(cx).local_id().clone())
}

fn env(tab: u64, profile: String, cx: &mut App) -> Task<Result<Value>> {
    let ptys = kernel::pty::Ptys::get(cx);
    if ptys.cwd(tab).is_none() {
        return Task::ready(Err(Error::Other(owner::REFUSED.into())));
    }
    let core = kernel::core(cx).clone();
    kernel::spawn_or(
        cx,
        || Err(kernel::app_closed()),
        async move |cx| {
            let probe = ptys.clone();
            let found = cx
                .update(|cx| blocking::run(cx, move || probe.tab_env(tab)))
                .await;
            let Some((workspace, cwd, is_shell)) = found else {
                return Err(Error::Other(owner::REFUSED.into()));
            };
            let allowed = cx.update(|cx| {
                let key = (tab, profile.clone());
                let owner = cx.global_mut::<Owner>();
                owner.allowed.retain(|(tab, _), _| ptys.cwd(*tab).is_some());
                if let Some(allowed) = owner.allowed.get(&key) {
                    return Some(allowed.clone());
                }
                if cx.windows().is_empty() && is_shell {
                    return None;
                }
                let allowed = ask(key.clone(), workspace.clone(), &cwd, is_shell, cx).shared();
                cx.global_mut::<Owner>()
                    .allowed
                    .insert(key, allowed.clone());
                Some(allowed)
            });
            if let Some(allowed) = allowed {
                allowed.await.map_err(|e| Error::Other(e.into()))?;
            }
            let values = cx.update(|cx| {
                blocking::run(cx, move || {
                    secrets::values_for(&core, &profile, (workspace.as_str(), &cwd))
                })
            });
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
    workspace: String,
    cwd: &std::path::Path,
    is_shell: bool,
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
                let target = (!workspace.is_empty())
                    .then(|| {
                        let scope = kernel::calls::ScopeId::local(workspace.clone());
                        let id = kernel::workspace::Workspace::window_of(&scope, cx)?;
                        crate::window::mains(cx)
                            .into_iter()
                            .find(|w| w.window_id() == id)
                    })
                    .flatten()
                    .or_else(|| crate::shell::main_window(cx));
                let Some(target) = target else {
                    return None;
                };
                let go = ("Allow this profile", |_: &mut Window, _: &mut App| ());
                let sheet = crate::window::confirm("env.allow", title, says, go);
                let ask = |_, w: &mut Window, cx: &mut App| sheet.answer(w, cx);
                target.update(cx, ask).ok()
            });
            let mut cache = true;
            let answer = match asked {
                Some(yes) => yes.await.map_or(Err(refused), |_| Ok(())),
                None if cx.update(|cx| cx.windows().is_empty()) => {
                    cache = false;
                    match is_shell {
                        true => Ok(()),
                        false => {
                            Err("No window is open to approve env run from an agent terminal.")
                        }
                    }
                }
                None => Err("No window is open to ask in."),
            };
            if answer.is_err() || !cache {
                cx.update_global::<Owner, _>(|o, _| o.allowed.remove(&key));
            }
            answer
        },
    )
}

#[cfg(test)]
mod tests;

//! Shells in live session tabs.

mod ghostty;
mod ime;
mod keys;
mod session;
mod shell;
mod view;

use std::collections::HashMap;
use std::path::PathBuf;

use detached_core::error::Error;
use detached_core::proc::pty::CommandBuilder;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, AnyView, AnyWindowHandle, App, AppContext, AsyncApp, Context, Entity, EntityId,
    FocusHandle, Global, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, WeakEntity, Window, div,
    prelude::FluentBuilder,
};

pub use ghostty::Rgb;
pub use session::{Grid, Session};
pub(crate) use session::{Started, start_plugin};

pub(crate) fn plugin(started: Started, cx: &mut App) -> Entity<Session> {
    let session = cx.new(|cx| Session::new(started, cx));
    track_plugin(&session, cx);
    session
}

pub(crate) fn hosted_plugin(
    cwd: PathBuf,
    scope: Scope,
    pty: HostedPty,
    cx: &mut App,
) -> std::io::Result<Entity<Session>> {
    let session = Session::attach_hosted(cwd, scope, pty, cx)?;
    track_plugin(&session, cx);
    Ok(session)
}

fn track_plugin(session: &Entity<Session>, cx: &mut App) {
    Terminals::global(cx).update(cx, |t, _| {
        t.plugins.retain(|s| s.upgrade().is_some());
        t.plugins.push(session.downgrade());
    });
}

use crate::actions::{self, Group, Registration};
use crate::dock::{self, DocKind};
use crate::keymap;
use kernel::calls::{HostedPty, Machine, Scope, ScopeId, WriteOutcome};
use kernel::doc::Doc;
use kernel::pty::Ptys;
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use ui::{self, radius, space, text, theme};

#[derive(Default)]
pub struct Terminals {
    pub docked: Vec<Entity<Session>>,
    plugins: Vec<WeakEntity<Session>>,
    subscriptions: HashMap<EntityId, Subscription>,
}

struct Global_(Entity<Terminals>);

impl Global for Global_ {}

impl Terminals {
    pub fn global(cx: &mut App) -> Entity<Terminals> {
        if let Some(g) = cx.try_global::<Global_>() {
            return g.0.clone();
        }
        let this = cx.new(|_| Terminals::default());
        cx.set_global(Global_(this.clone()));
        intercept(cx);
        this
    }

    /// A shell in `cwd` for a tab of its own, as one restored after a restart.
    pub fn open_docked(
        &mut self,
        cwd: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Session>> {
        let session = match Session::open(cwd, cx) {
            Ok(session) => session,
            Err(e) => {
                kernel::activity::say(format!("Cannot start the shell: {e}"), true, cx);
                return None;
            }
        };
        self.track(&session, window, cx);
        Some(session)
    }

    fn track(&mut self, session: &Entity<Session>, window: &mut Window, cx: &mut Context<Self>) {
        let sub = cx.subscribe_in(
            session,
            window,
            |this, s, _: &session::Exited, window, cx| this.close(s, window, cx),
        );
        self.subscriptions.insert(session.entity_id(), sub);
        self.docked.push(session.clone());
    }

    pub fn close(
        &mut self,
        session: &Entity<Session>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.subscriptions.remove(&session.entity_id());
        if let Some(i) = self.docked.iter().position(|s| s == session) {
            self.docked.remove(i);
            dock::close_terminal(document_id(session, cx), window, cx);
            cx.notify();
        }
    }
}

/// Types `line` into a shell in a new tab.
pub fn run(line: &str, window: &mut Window, cx: &mut App) {
    let cwd = dock::active_repo(cx).or_else(home);
    if let Some(cwd) = cwd
        && let Some(session) = open_local_tab(cwd, window, cx)
    {
        session.update(cx, |s, cx| s.write(format!("{line}\r").into_bytes(), cx));
    }
}

pub(crate) fn run_host_agent(
    scope: Scope,
    id: String,
    install: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let cwd = dock::active_repo(cx);
    open_hosted(scope, cwd, window, cx, move |scope, cx, cwd| {
        scope.open_agent_terminal(cx, cwd, id, install)
    });
}

fn open_hosted(
    scope: Scope,
    cwd: Option<String>,
    window: &mut Window,
    cx: &mut App,
    start: impl FnOnce(&Scope, &App, PathBuf) -> Task<WriteOutcome<HostedPty>> + 'static,
) {
    open_hosted_at(scope, cwd, window, cx, start, false);
}

fn open_hosted_at(
    scope: Scope,
    cwd: Option<String>,
    window: &mut Window,
    cx: &mut App,
    start: impl FnOnce(&Scope, &App, PathBuf) -> Task<WriteOutcome<HostedPty>> + 'static,
    below: bool,
) {
    let workset = Workspace::get(cx).session_id().to_owned();
    let window = window.window_handle();
    kernel::spawn(cx, async move |cx| {
        let result = async {
            let cwd = match cwd {
                Some(cwd) => cwd,
                None => cx.update(|cx| scope.folders(cx, None)).await?.path,
            };
            let done = cx.update(|cx| start(&scope, cx, PathBuf::from(&cwd)));
            let pty = match done.await {
                WriteOutcome::Confirmed(pty) => pty,
                WriteOutcome::Refused(error) => return Err(error),
                WriteOutcome::Unknown => {
                    return Err(Error::Other(
                        "The host did not confirm whether the terminal opened".into(),
                    ));
                }
            };
            let shown = window.update(cx, |_, window, cx| {
                let w = Workspace::get(cx);
                if w.scope().id() != scope.id() || w.session_id() != workset {
                    return Err(Error::Cancelled);
                }
                let session =
                    Session::attach_hosted(PathBuf::from(&cwd), scope.clone(), pty.clone(), cx)?;
                Terminals::global(cx).update(cx, |t, cx| t.track(&session, window, cx));
                if below {
                    dock::show_terminal_below(
                        Doc::Terminal {
                            id: document_id(&session, cx),
                            cwd,
                        },
                        window,
                        cx,
                    );
                } else {
                    show_tab(&session, cwd, window, cx);
                }
                Ok(())
            });
            match shown {
                Ok(Ok(())) => Ok(()),
                _ => {
                    cx.update(|cx| scope.close_pty(cx, &pty)).await;
                    shown.map_err(|_| Error::Cancelled)?
                }
            }
        }
        .await;
        if let Err(error) = result
            && !matches!(error, Error::Cancelled)
        {
            cx.update(|cx| kernel::activity::say(error.to_string(), true, cx));
        }
    })
    .detach();
}

pub(crate) fn open_tab(cwd: String, window: &mut Window, cx: &mut App) {
    open_current(Some(cwd), window, cx);
}

pub(crate) fn open_current(cwd: Option<String>, window: &mut Window, cx: &mut App) {
    let scope = Workspace::get(cx).scope().clone();
    let cwd = cwd
        .or_else(|| focused_cwd(Some(scope.id()), window, cx))
        .or_else(|| dock::active_repo(cx));
    if scope.id().is_local() {
        if let Some(cwd) = local_shell_folder(cwd, false, cx) {
            if Ptys::get(cx).broker_available() {
                open_hosted(scope, Some(cwd), window, cx, Scope::open_pty);
            } else {
                open_local_tab(cwd, window, cx);
            }
        }
    } else {
        let cwd = cwd.or_else(|| workspace_folders(scope.id(), cx).first().cloned());
        open_hosted(scope, cwd, window, cx, Scope::open_pty);
    }
}

fn open_default(window: &mut Window, cx: &mut App) {
    let local = Workspace::get(cx).scope().id().is_local();
    if !local && let Some(cwd) = focused_cwd(Some(Workspace::get(cx).scope().id()), window, cx) {
        return open_current(Some(cwd), window, cx);
    }
    if dock::repo_ambiguous(cx) {
        crate::search::choose_checkout(
            "Choose checkout for terminal",
            |repo, w, cx| {
                if Workspace::get(cx).scope().id().is_local() {
                    dock::terminal_below_in(Some(repo), w, cx);
                } else {
                    open_tab(repo, w, cx);
                }
            },
            window,
            cx,
        );
    } else if local {
        dock::terminal_below(window, cx);
    } else {
        open_current(None, window, cx);
    }
}

pub(crate) fn open_local(window: &mut Window, cx: &mut App) {
    if let Some(cwd) = focused_cwd(None, window, cx) {
        return open_local_in(Some(cwd), window, cx);
    }
    let local = Workspace::get(cx).scope().id().is_local();
    if local && dock::repo_ambiguous(cx) {
        crate::search::choose_checkout(
            "Choose checkout for terminal",
            |repo, w, cx| open_local_in(Some(repo), w, cx),
            window,
            cx,
        );
        return;
    }
    let repo = local.then(|| dock::active_repo(cx)).flatten();
    open_local_in(repo, window, cx);
}

fn open_local_in(repo: Option<String>, window: &mut Window, cx: &mut App) {
    let w = Workspace::get(cx);
    let remote = !w.scope().id().is_local();
    let scope = w.scope().clone();
    if let Some(cwd) = local_shell_folder(repo, remote, cx) {
        if !remote && Ptys::get(cx).broker_available() {
            open_hosted(scope, Some(cwd), window, cx, Scope::open_pty);
        } else {
            open_local_tab(cwd, window, cx);
        }
    }
}

pub(crate) fn open_local_below(cwd: String, window: &mut Window, cx: &mut App) {
    let scope = Workspace::get(cx).scope().clone();
    open_hosted_at(scope, Some(cwd), window, cx, Scope::open_pty, true);
}

pub(crate) fn local_shell_folder(
    preferred: Option<String>,
    remote: bool,
    cx: &mut App,
) -> Option<String> {
    let valid = |folder: &str| std::path::Path::new(folder).is_dir();
    if let Some(folder) = preferred.as_ref().filter(|folder| valid(folder)) {
        return Some(folder.clone());
    }
    let workspace = Workspace::get(cx).local_id();
    let folder = workspace_folders(workspace, cx)
        .iter()
        .find(|folder| valid(folder))
        .cloned()
        .map(|folder| (folder, "local workspace folder"))
        .or_else(|| {
            home()
                .filter(|folder| valid(folder))
                .map(|folder| (folder, "home folder"))
        });
    let Some((folder, source)) = folder else {
        kernel::activity::say("No available local terminal folder", true, cx);
        return None;
    };
    let reason = match (preferred, remote) {
        (Some(path), _) => format!("Checkout {path} is unavailable"),
        (None, true) => "The selected workspace is remote".into(),
        (None, false) => "No checkout is selected".into(),
    };
    kernel::activity::say(
        format!("{reason}. Terminal will use the {source} {folder}."),
        false,
        cx,
    );
    Some(folder)
}

fn workspace_folders<'a>(id: &ScopeId, cx: &'a App) -> &'a [String] {
    Settings::in_scope(cx, id)
        .and_then(|s| s.workspaces.iter().find(|ws| ws.id == id.workspace))
        .map_or(&[], |ws| &ws.folders)
}

fn home() -> Option<String> {
    std::env::home_dir().map(|p| p.display().to_string())
}

fn open_local_tab(cwd: String, window: &mut Window, cx: &mut App) -> Option<Entity<Session>> {
    let terminals = Terminals::global(cx);
    let session = terminals.update(cx, |t, cx| t.open_docked(PathBuf::from(&cwd), window, cx))?;
    show_tab(&session, cwd, window, cx);
    Some(session)
}

pub(crate) async fn run_command(
    command: CommandBuilder,
    cwd: String,
    window: AnyWindowHandle,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let folder = PathBuf::from(&cwd);
    let start = window
        .update(cx, |_, _, cx| {
            let ptys = Ptys::get(cx);
            let workspace = Workspace::get(cx).local_id().workspace.clone();
            let core = kernel::core(cx).clone();
            kernel::blocking::run(cx, move || {
                session::start_command(ptys, workspace, folder, command, core.display())
            })
        })
        .map_err(|e| e.to_string())?;
    let started = start.await.map_err(|e| e.to_string())?;
    let exited = started.exited.clone();
    let session = cx.update(|cx| cx.new(|cx| Session::new(started, cx)));
    let shown = window.update(cx, |_, window, cx| {
        Terminals::global(cx).update(cx, |t, cx| t.track(&session, window, cx));
        show_tab(&session, cwd, window, cx);
    });
    drop(session);
    let _ = exited.await;
    shown.map_err(|e| e.to_string())
}

fn document_id(session: &Entity<Session>, cx: &App) -> u64 {
    session
        .read(cx)
        .durable_doc
        .unwrap_or_else(|| session.entity_id().as_u64())
}

fn show_tab(session: &Entity<Session>, cwd: String, window: &mut Window, cx: &mut App) {
    dock::open_doc(
        Doc::Terminal {
            id: document_id(session, cx),
            cwd,
        },
        true,
        window,
        cx,
    );
}

/// The titles of the open shells.
pub fn live(cx: &App) -> Vec<String> {
    let Some(t) = cx.try_global::<Global_>() else {
        return vec![];
    };
    let t = t.0.read(cx);
    t.docked
        .iter()
        .map(|s| s.read(cx).title().to_string())
        .collect()
}

pub(crate) fn live_in(paths: &[&str], cx: &App) -> Option<String> {
    let terminals = cx.try_global::<Global_>()?.0.read(cx);
    terminals
        .docked
        .iter()
        .map(|s| s.read(cx))
        .find(|s| {
            s.host_target()
                .is_none_or(|(scope, _)| scope.id().is_local())
                && paths.iter().any(|p| s.cwd.starts_with(p))
        })
        .map(|s| s.title().to_owned())
}

pub(crate) fn docked(id: u64, cx: &App) -> bool {
    docked_session(id, cx).is_some()
}

fn docked_session(id: u64, cx: &App) -> Option<&Entity<Session>> {
    cx.try_global::<Global_>()?
        .0
        .read(cx)
        .docked
        .iter()
        .find(|s| document_id(s, cx) == id || s.entity_id().as_u64() == id)
}

pub(crate) fn is_hosted(id: u64, cx: &App) -> bool {
    docked_session(id, cx).is_some_and(|s| {
        s.read(cx)
            .host_target()
            .is_some_and(|(scope, _)| !scope.id().is_local())
    })
}

type Palette = std::sync::Arc<std::sync::Mutex<ghostty::Colors>>;

fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn register_emulator(cx: &mut App) -> Palette {
    let colors = std::sync::Arc::new(std::sync::Mutex::new(ghostty::Colors::get(cx)));
    if let Some(ptys) = cx.try_global::<Ptys>().cloned() {
        let active = colors.clone();
        ptys.set_snapshot_version(ghostty::snapshot_version());
        ptys.set_shell_scripts(shell::SCRIPTS);
        ptys.set_emulator(move |input| ghostty::host_emulator(input, active.clone()));
    }
    colors
}

#[cfg(target_os = "linux")]
fn broadcast_palette(colors: ghostty::Colors, cx: &App) {
    if let Some(ptys) = cx.try_global::<Ptys>().cloned()
        && ptys.broker_available()
        && let Ok(palette) = serde_json::to_vec(&colors)
    {
        kernel::blocking::run(cx, move || ptys.update_broker_palette(palette)).detach();
    }
}

#[cfg(target_os = "linux")]
pub fn run_broker(dir: PathBuf) {
    use gpui_kit::{QuitMode, WindowingRequest};

    gpui_kit::application()
        .with_windowing(WindowingRequest::Headless)
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            kernel::pty::init(cx);
            let colors = register_emulator(cx);
            kernel::pty::run_broker(dir, cx, move |data| {
                if let Ok(palette) = serde_json::from_slice(data) {
                    *lock(&colors) = palette;
                }
            });
        });
}

pub fn register(cx: &mut App) -> Vec<Registration> {
    let colors = register_emulator(cx);
    #[cfg(target_os = "linux")]
    broadcast_palette(*lock(&colors), cx);
    cx.observe_global::<gpui_kit::component::Theme>(move |cx| {
        let theme = ghostty::Colors::get(cx);
        *lock(&colors) = theme;
        #[cfg(target_os = "linux")]
        broadcast_palette(theme, cx);
    })
    .detach();
    dock::register_doc(cx, "terminal", TerminalDocs);
    vec![
        actions::register(cx, "panel.terminal", "Terminal", Group::View, open_default),
        actions::register(
            cx,
            "panel.terminalLocal",
            "New Local Terminal",
            Group::View,
            open_local,
        ),
    ]
}

/// A shell in a tab of its own.
struct TerminalDocs;

impl DocKind for TerminalDocs {
    fn category(&self, _: &Doc) -> &'static str {
        "code"
    }
    fn view(&self, doc: &mut Doc, _: bool, window: &mut Window, cx: &mut App) -> AnyView {
        let Doc::Terminal { id, cwd } = doc else {
            unreachable!()
        };
        let scope = Workspace::get(cx).scope().clone();
        let cwd = PathBuf::from(&*cwd);
        let session = match docked_session(*id, cx) {
            Some(s) => Some(s.clone()),
            None if scope.id().is_local() => {
                let durable = kernel::pty::Id::from_durable_id(*id)
                    .filter(|&id| Ptys::get(cx).can_restore(&scope.id().workspace, id));
                if let Some(id) = durable {
                    let session = Session::attach_hosted(cwd, scope, HostedPty::local(id), cx).ok();
                    if let Some(session) = &session {
                        Terminals::global(cx).update(cx, |t, cx| t.track(session, window, cx));
                    }
                    session
                } else {
                    Terminals::global(cx).update(cx, |t, cx| t.open_docked(cwd, window, cx))
                }
            }
            None => None,
        };
        match session {
            Some(s) => {
                *id = document_id(&s, cx);
                s.into()
            }
            None => cx.new(|_| UnavailableTerminal).into(),
        }
    }

    fn id(&self, doc: &Doc) -> SharedString {
        let Doc::Terminal { id, .. } = doc else {
            unreachable!()
        };
        format!("doc.terminal.{id}").into()
    }

    fn title(&self, _: &Doc, view: Option<&AnyView>, cx: &App) -> SharedString {
        match view.and_then(|v| v.clone().downcast::<Session>().ok()) {
            Some(s) => s.read(cx).title().to_string().into(),
            None => "Terminal".into(),
        }
    }

    fn tip(&self, doc: &Doc, cx: &App) -> Option<SharedString> {
        let Doc::Terminal { id, .. } = doc else {
            return None;
        };
        let session = docked_session(*id, cx)?.read(cx);
        session
            .memory
            .map(|mb| format!("{} · {mb} MB", session.title()).into())
    }

    fn badge(&self, doc: &Doc, cx: &App) -> Option<AnyElement> {
        let Doc::Terminal { id, .. } = doc else {
            return None;
        };
        let session = docked_session(*id, cx)?.read(cx);
        let (name, number, signal) = match session
            .host_target()
            .filter(|(scope, _)| !scope.id().is_local())
        {
            Some((scope, pty)) => {
                let Machine::Host(host) = &scope.id().machine else {
                    return None;
                };
                let name = crate::remote::host_name(host, cx);
                let slow = session.host_status().is_none()
                    && crate::remote::live_path(host, cx)
                        .and_then(|path| path.latency_ms)
                        .is_some_and(|ms| ms > 250);
                let signal = if session.host_status().is_some() {
                    ui::Signal::Neutral
                } else if slow {
                    ui::Signal::Wait
                } else {
                    ui::Signal::Ready
                };
                (
                    name,
                    Some(format!("PTY #{}", pty.id.as_u64())),
                    Some(signal),
                )
            }
            None if cfg!(target_os = "macos") => ("Mac · local", None, None),
            None => ("Local", None, None),
        };
        let label = number
            .as_ref()
            .map_or_else(|| name.to_owned(), |n| format!("{name} · {n}"));
        let t = theme(cx);
        Some(
            div()
                .id("terminal.scope")
                .test_support()
                .aria_label(label)
                .flex()
                .flex_none()
                .items_center()
                .gap(space::XS)
                .rounded(radius::PILL)
                .bg(t.hover)
                .px(space::XS)
                .text_color(t.muted)
                .text_size(text::label())
                .when_some(signal, |d, signal| d.child(ui::signal_dot(signal, cx)))
                .child(
                    div()
                        .min_w_0()
                        .max_w(space::XL * 6.)
                        .truncate()
                        .child(name.to_owned()),
                )
                .children(number)
                .into_any_element(),
        )
    }

    fn set_visible(&self, view: &AnyView, visible: bool, cx: &mut App) {
        if let Ok(s) = view.clone().downcast::<Session>() {
            s.update(cx, |s, cx| s.set_visible(visible, cx));
        }
    }

    fn activated(&self, view: &AnyView, window: &mut Window, cx: &mut App) {
        if let Some(focus) = self.input_focus(view, cx) {
            window.focus(&focus, cx);
        }
    }

    fn input_focus(&self, view: &AnyView, cx: &App) -> Option<FocusHandle> {
        let session = view.clone().downcast::<Session>().ok()?;
        Some(session.read(cx).focus.clone())
    }

    fn running(&self, _: &Doc, view: Option<&AnyView>, cx: &App) -> Option<String> {
        let s = view?.clone().downcast::<Session>().ok()?;
        let s = s.read(cx);
        s.running()
            .then(|| format!("A foreground command is running in {}.", s.title()))
    }

    /// Closing the tab ends its shell, once the dock is done removing it.
    fn removed(&self, view: &AnyView, window: &mut Window, cx: &mut App) {
        if let Ok(s) = view.clone().downcast::<Session>() {
            window.defer(cx, move |window, cx| {
                s.update(cx, |s, cx| s.close_hosted(cx));
                Terminals::global(cx).update(cx, |t, cx| t.close(&s, window, cx))
            });
        }
    }
}

struct UnavailableTerminal;

impl Render for UnavailableTerminal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .p(ui::GAP)
            .text_color(theme(cx).muted)
            .child("Cannot start a shell in this worktree.")
    }
}

/// None without a reading; a small shell reads as 1 MB.
pub(super) fn memory_mb(bytes: u64) -> Option<u64> {
    (bytes > 0).then(|| ((bytes + (1 << 19)) >> 20).max(1))
}

fn focused_terminal(window: &Window, cx: &App) -> Option<Entity<Session>> {
    let t = cx.try_global::<Global_>()?.0.read(cx);
    t.docked
        .iter()
        .cloned()
        .chain(t.plugins.iter().filter_map(WeakEntity::upgrade))
        .find(|s| s.read(cx).focus.is_focused(window))
}

fn focused_cwd(scope: Option<&ScopeId>, window: &Window, cx: &App) -> Option<String> {
    let t = cx.try_global::<Global_>()?.0.read(cx);
    t.docked
        .iter()
        .map(|s| s.read(cx))
        .find(|s| s.focus.is_focused(window) && s.same_scope(scope))
        .map(|s| s.cwd.display().to_string())
        .filter(|cwd| !cwd.is_empty())
}

pub(crate) fn is_focused(window: &Window, cx: &App) -> bool {
    focused_terminal(window, cx).is_some()
}

/// Every keystroke into a focused terminal goes to its shell before the app's bindings see it.
fn intercept(cx: &mut App) {
    let mac = cfg!(target_os = "macos");
    cx.intercept_keystrokes(move |e, window, cx| {
        if !e.context_stack.iter().any(|c| c.contains(view::CONTEXT)) {
            return;
        }
        if window.pending_input_keystrokes().is_some() {
            return;
        }
        let Some(session) = focused_terminal(window, cx) else {
            return;
        };
        let k = &e.keystroke;
        match keymap::terminal_key(k, cx) {
            keymap::TerminalKey::Pass => return,
            keymap::TerminalKey::Dispatch(id) => {
                keymap::DoubleShift::reset(cx);
                cx.stop_propagation();
                let window = window.window_handle();
                cx.defer(move |cx| {
                    window
                        .update(cx, |_, window, cx| actions::dispatch(window, cx, id))
                        .ok();
                });
                return;
            }
            keymap::TerminalKey::Shell => {}
        }
        let m = &k.modifiers;
        let clip = if mac {
            m.platform && !m.control && !m.alt && !m.shift
        } else {
            m.control && m.shift && !m.alt && !m.platform
        };
        // Cmd chords the app does not bind belong to the system: Cmd+Q, Cmd+H.
        if mac
            && m.platform
            && keymap::action_of(k, cx).is_none()
            && !(clip && matches!(k.key.as_str(), "c" | "v"))
        {
            return;
        }
        keymap::DoubleShift::reset(cx);
        cx.stop_propagation();
        session.update(cx, |s, cx| match k.key.as_str() {
            "c" if clip => {
                s.copy(cx);
            }
            "v" if clip => s.paste(cx),
            _ => {
                if let Some(bytes) = keys::bytes(k, s.mode()) {
                    s.input(bytes, cx);
                }
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    #[test]
    fn hides_no_reading_and_rounds_a_small_one_up() {
        assert_eq!(super::memory_mb(0), None);
        assert_eq!(super::memory_mb(300 << 10), Some(1));
        assert_eq!(super::memory_mb(3 << 20), Some(3));
        assert_eq!(super::memory_mb((3 << 20) + (100 << 10)), Some(3));
    }
}

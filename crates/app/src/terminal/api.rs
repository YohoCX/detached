//! What other verticals and tests call on `terminal`.

use std::collections::HashMap;
use std::path::PathBuf;

use detached_core::error::Error;
use detached_core::proc::pty::CommandBuilder;
use gpui_kit::{
    AnyWindowHandle, App, AppContext, AsyncApp, Context, Entity, EntityId, Global, Subscription,
    WeakEntity, Window,
};
use kernel::calls::{HostedPty, Scope, ScopeId, WriteOutcome};
use kernel::doc::Doc;
use kernel::pty::Ptys;
use kernel::settings::Settings;
use kernel::workspace::Workspace;

pub use super::ghostty::Rgb;
pub use super::session::{Exited, Grid, Session};
pub(crate) use super::session::{Started, start_plugin};
use super::{Global_, docked_session, document_id, input, session, show_tab};
use crate::dock;
pub(crate) use crate::dock::{
    DocTab as StripTab, click_terminal as click_strip, close_doc as close_strip_tab,
    close_other_terminals as close_other_strip, close_terminal, commit_rename,
    hide_terminal as hide_strip, pair_next_terminal, rename_input, render_rename_input,
    repo_ambiguous, select_terminal as select_strip, split_existing_terminal, start_rename,
    terminal_active, terminal_count, terminal_expanded as is_expanded,
    terminal_focused as strip_focused, terminal_open as is_open,
    terminal_running_hidden as running_hidden, terminal_split as is_split,
    terminal_tabs as strip_tabs, toggle_terminal_expanded as toggle_expanded, unsplit_terminal,
};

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

pub(super) fn track_plugin(session: &Entity<Session>, cx: &mut App) {
    Terminals::global(cx).update(cx, |t, _| {
        t.plugins.retain(|s| s.upgrade().is_some());
        t.plugins.push(session.downgrade());
    });
}

#[derive(Default)]
pub struct Terminals {
    pub docked: Vec<Entity<Session>>,
    pub(super) plugins: Vec<WeakEntity<Session>>,
    subscriptions: HashMap<EntityId, Subscription>,
}

impl Terminals {
    pub fn global(cx: &mut App) -> Entity<Terminals> {
        if let Some(g) = cx.try_global::<Global_>() {
            return g.0.clone();
        }
        let this = cx.new(|_| Terminals::default());
        cx.set_global(Global_(this.clone()));
        input::intercept(cx);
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

    pub(super) fn track(
        &mut self,
        session: &Entity<Session>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sub = cx.subscribe_in(
            session,
            window,
            |this, s, _: &session::Exited, window, cx| this.close(s, window, cx),
        );
        self.subscriptions.insert(session.entity_id(), sub);
        session.update(cx, |s, _| s.docked = true);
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
            close_terminal(document_id(session, cx), window, cx);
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

fn open_hosted(scope: Scope, cwd: Option<String>, window: &mut Window, cx: &mut App) {
    open_hosted_at(scope, cwd, window, cx, false);
}

fn open_hosted_at(
    scope: Scope,
    cwd: Option<String>,
    window: &mut Window,
    cx: &mut App,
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
            let done = cx.update(|cx| scope.open_pty(cx, PathBuf::from(&cwd)));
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
                    dock::open_doc(
                        Doc::terminal(document_id(&session, cx), cwd),
                        true,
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
        .or_else(|| active_strip_cwd(Some(scope.id()), cx))
        .or_else(|| dock::active_repo(cx));
    if scope.id().is_local() {
        if let Some(cwd) = local_shell_folder(cwd, false, cx) {
            if Ptys::get(cx).broker_available() {
                open_hosted(scope, Some(cwd), window, cx);
            } else {
                open_local_tab(cwd, window, cx);
            }
        }
    } else {
        let cwd = cwd.or_else(|| workspace_folders(scope.id(), cx).first().cloned());
        open_hosted(scope, cwd, window, cx);
    }
}

pub(crate) fn open_local(window: &mut Window, cx: &mut App) {
    pair_next_terminal(false, cx);
    if let Some(cwd) = focused_cwd(None, window, cx) {
        return open_local_in(Some(cwd), window, cx);
    }
    let local = Workspace::get(cx).scope().id().is_local();
    if local && dock::repo_ambiguous(cx) {
        crate::search::choose_checkout(
            "Open a terminal in",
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
            open_hosted(scope, Some(cwd), window, cx);
        } else {
            open_local_tab(cwd, window, cx);
        }
    }
}

pub(crate) fn open_local_below(cwd: String, window: &mut Window, cx: &mut App) {
    let scope = Workspace::get(cx).scope().clone();
    open_hosted_at(scope, Some(cwd), window, cx, true);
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
        .or_else(|| home().filter(|folder| valid(folder)));
    let Some(folder) = folder else {
        kernel::activity::say("There is no folder to open a terminal in.", true, cx);
        return None;
    };
    let reason = match (preferred, remote) {
        (Some(path), _) => format!("{path} is not there"),
        (None, true) => "This workspace is on another computer".into(),
        (None, false) => return Some(folder),
    };
    let words = format!("{reason}. The terminal opened in {folder}.");
    kernel::activity::say(words, false, cx);
    Some(folder)
}

fn workspace_folders<'a>(id: &ScopeId, cx: &'a App) -> &'a [String] {
    Settings::in_scope(cx, id)
        .and_then(|s| s.workspaces.iter().find(|ws| ws.id == id.workspace))
        .map_or(&[], |ws| &ws.folders)
}

pub(super) fn home() -> Option<String> {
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

/// The shells of this machine in the folders `paths`.
fn docked_in(paths: &[&str], cx: &App) -> Vec<Entity<Session>> {
    let Some(terminals) = cx.try_global::<Global_>() else {
        return vec![];
    };
    let docked = terminals.0.read(cx).docked.iter();
    let inside = docked.filter(|s| {
        let s = s.read(cx);
        s.host_target()
            .is_none_or(|(scope, _)| scope.id().is_local())
            && paths.iter().any(|p| s.cwd.starts_with(p))
    });
    inside.cloned().collect()
}

/// The command that runs in a terminal of `paths`; a shell at its prompt runs none.
pub(crate) fn running_in(paths: &[&str], cx: &App) -> Option<String> {
    docked_in(paths, cx).iter().find_map(|s| {
        let s = s.read(cx);
        let name = || s.running_command().unwrap_or_else(|| s.title().into());
        s.running().then(name)
    })
}

/// Closes the shells of folders that go away.
pub(crate) fn close_in(paths: &[&str], window: &mut Window, cx: &mut App) {
    for shell in docked_in(paths, cx) {
        Terminals::global(cx).update(cx, |t, cx| t.close(&shell, window, cx));
    }
}

pub(crate) fn docked(id: u64, cx: &App) -> bool {
    docked_session(id, cx).is_some()
}

pub(crate) fn is_hosted(id: u64, cx: &App) -> bool {
    docked_session(id, cx).is_some_and(|s| {
        s.read(cx)
            .host_target()
            .is_some_and(|(scope, _)| !scope.id().is_local())
    })
}

#[cfg(unix)]
pub fn run_broker(dir: PathBuf) {
    use gpui_kit::{QuitMode, WindowingRequest};

    gpui_kit::application()
        .with_windowing(WindowingRequest::Headless)
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            kernel::pty::init(cx);
            cx.set_global(kit::Theme::default());
            let colors = super::register_emulator(cx);
            kernel::pty::run_broker(dir, cx, move |data| {
                if let Ok(palette) = serde_json::from_slice(data) {
                    *super::lock(&colors) = palette;
                }
            });
        });
}

pub(crate) fn open_new(window: &mut Window, cx: &mut App) {
    pair_next_terminal(false, cx);
    open_another(window, cx);
}

fn open_another(window: &mut Window, cx: &mut App) {
    let scope = Workspace::get(cx).scope().id().clone();
    if let Some(cwd) =
        focused_cwd(Some(&scope), window, cx).or_else(|| active_strip_cwd(Some(&scope), cx))
    {
        return open_current(Some(cwd), window, cx);
    }
    if repo_ambiguous(cx) {
        crate::search::choose_checkout(
            "Open a terminal in",
            |repo, w, cx| open_current(Some(repo), w, cx),
            window,
            cx,
        );
    } else {
        open_current(None, window, cx);
    }
}

pub(crate) fn open_split(window: &mut Window, cx: &mut App) {
    if is_split(cx) {
        unsplit_terminal(window, cx);
    } else if terminal_count(cx) >= 2 {
        split_existing_terminal(window, cx);
    } else {
        pair_next_terminal(true, cx);
        open_another(window, cx);
    }
}

pub(super) fn focused_cwd(scope: Option<&ScopeId>, window: &Window, cx: &App) -> Option<String> {
    let t = cx.try_global::<Global_>()?.0.read(cx);
    t.docked
        .iter()
        .map(|s| s.read(cx))
        .find(|s| s.focus.is_focused(window) && s.same_scope(scope))
        .map(|s| s.cwd.display().to_string())
        .filter(|cwd| !cwd.is_empty())
}

/// The folder of the terminal in `tab`.
pub(crate) fn strip_folder(tab: &Entity<StripTab>, cx: &App) -> Option<String> {
    let Doc::Terminal { id, cwd, .. } = &tab.read(cx).doc else {
        return None;
    };
    let live = docked_session(*id, cx).map(|s| s.read(cx).cwd.display().to_string());
    live.or_else(|| Some(cwd.clone()))
        .filter(|cwd| !cwd.is_empty())
}

pub(super) fn active_strip_cwd(scope: Option<&ScopeId>, cx: &App) -> Option<String> {
    let tab = terminal_active(cx)?;
    let Doc::Terminal { id, .. } = tab.read(cx).doc else {
        return None;
    };
    let s = docked_session(id, cx)?.read(cx);
    s.same_scope(scope)
        .then(|| s.cwd.display().to_string())
        .filter(|cwd| !cwd.is_empty())
}

pub(crate) fn is_focused(window: &Window, cx: &App) -> bool {
    input::focused_session(window, cx).is_some()
}

pub(crate) type RemoteHostFn = fn(&App) -> Option<(String, bool)>;

#[derive(Default)]
struct Hooks {
    remote_host: Option<RemoteHostFn>,
}

impl Global for Hooks {}

pub(crate) fn register_remote_host(cx: &mut App, host: RemoteHostFn) {
    cx.default_global::<Hooks>().remote_host = Some(host);
}

pub(crate) fn remote_host(cx: &App) -> Option<(String, bool)> {
    cx.try_global::<Hooks>()?.remote_host?(cx)
}

#[cfg(test)]
pub(crate) fn has_remote_host(cx: &App) -> bool {
    cx.try_global::<Hooks>()
        .is_some_and(|h| h.remote_host.is_some())
}

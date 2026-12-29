//! The workspaces of every machine (Mod+O), and going to one of them.

mod list;
mod rows;
mod sheets;

use detached_core::error::{Error, Result};
use detached_core::sessions::MAIN;
use gpui_kit::{App, Entity, Task, Window};
use kernel::activity::{Notice, ToastAction};
use kernel::calls::{Machine, Scope, ScopeId};
use kernel::own::own;
use kernel::places as kplaces;
use kernel::remote::{LinkState, Remote};
use kernel::settings::Settings;
use kernel::workspace::Workspace;

pub(crate) use sheets::{delete_workspace, new_workspace, rename_workspace};

use super::Selection;
use crate::remote::{self, HostView, Hosts, machine_name};
use crate::util::{LOCAL_NAME, count_label, repo_counts};
use crate::{actions, shell, window};

const LIST: &str = "places";

/// Opens the list of workspaces, or closes it.
pub(crate) fn toggle(window: &mut Window, cx: &mut App) {
    match window::afloat(window, cx) {
        Some(name) if name.starts_with("places") => window::sink(window, cx),
        _ => list::show("", None, window, cx),
    }
}

/// What the search of missions hands over: `typed` is looked for in every workspace; with nothing
/// typed, the missions of this one.
pub(crate) fn open_sessions(typed: String, window: &mut Window, cx: &mut App) {
    let here = Workspace::get(cx).scope().id().clone();
    let within = typed.is_empty().then_some(&here);
    list::show(&typed, within, window, cx);
}

#[derive(Clone)]
enum Landing {
    Stay,
    Overview,
    Session(String),
    Repo(String),
    NewMission,
}

/// To a workspace of any machine, and there to `session` if given.
pub(crate) fn open(target: ScopeId, session: Option<String>, window: &mut Window, cx: &mut App) {
    let landing = session.map_or(Landing::Overview, Landing::Session);
    open_target(target, landing, Some(window), cx);
}

/// Connects to a newly created workspace `id` on `scope`'s machine and returns its live `Scope`.
pub(crate) fn ready_workspace(scope: &Scope, id: String, cx: &mut App) -> Task<Result<Scope>> {
    if scope.id().is_local() {
        return Task::ready(Ok(Scope::local(id)));
    }
    let remote = Remote::workspace(scope, id, cx);
    if remote.read(cx).state() == &LinkState::Online {
        remote::update_host_remote(remote.clone(), cx);
        return Task::ready(Ok(remote.read(cx).scope().clone()));
    }
    let (tx, rx) = futures::channel::oneshot::channel();
    let mut tx = Some(tx);
    let sub = cx.observe(&remote, move |remote, cx| {
        let state = remote.read(cx).state().clone();
        let outcome = match state {
            LinkState::Online => {
                remote::update_host_remote(remote.clone(), cx);
                Some(Ok(remote.read(cx).scope().clone()))
            }
            LinkState::Refused(access) => Some(Err(access.into())),
            LinkState::Down | LinkState::Incompatible { .. } => {
                let name = remote.read(cx).scope().called();
                Some(Err(Error::Other(format!("{name} cannot be reached now"))))
            }
            LinkState::Connecting | LinkState::Reconnecting => None,
        };
        if let Some(outcome) = outcome
            && let Some(tx) = tx.take()
        {
            let _ = tx.send(outcome);
        }
    });
    kernel::spawn_or(
        cx,
        || Err(kernel::app_closed()),
        async move |_| {
            let (_sub, _remote) = (sub, remote);
            rx.await.unwrap_or_else(|_| Err(kernel::app_closed()))
        },
    )
}

/// Switches to `target` without changing the active shell view (for folder additions).
pub(crate) fn switch_only(target: ScopeId, cx: &mut App) {
    open_target(target, Landing::Stay, None, cx);
}

fn open_target(target: ScopeId, landing: Landing, window: Option<&mut Window>, cx: &mut App) {
    own::<Selection>(cx).0.clear();
    if let Some(other) = window::elsewhere(&target, cx) {
        let open = |w: &mut Window, cx: &mut App| open_target(target, landing, Some(w), cx);
        return window::go_to(other, open, cx);
    }
    if target.is_local() {
        Workspace::global(cx).update(cx, |w, cx| {
            w.switch_scope(&target, cx);
            match &landing {
                Landing::Session(sid) => w.select_saved_session(&target, sid, cx),
                Landing::Repo(repo) => {
                    w.select_saved_session(&target, MAIN, cx);
                    if !w.view(cx).switching() && w.view(cx).scope().id() == &target {
                        w.set_current(Some(repo.clone()), cx);
                    }
                }
                _ => {}
            }
        });
        if let Some(window) = window {
            let defer = matches!(landing, Landing::NewMission | Landing::Repo(_)) && {
                let w = Workspace::get(cx);
                w.switching() || w.scope().id() != &target
            };
            if defer {
                let handle = window.window_handle();
                let ws = Workspace::global(cx);
                let target_obs = target;
                let selection = cx.observe(&ws, move |w, cx| {
                    let (switching, matched) = {
                        let w = w.read(cx);
                        (
                            w.view(cx).switching(),
                            w.view(cx).scope().id() == &target_obs,
                        )
                    };
                    if !switching && matched {
                        own::<Selection>(cx).0.clear();
                        if let Landing::Repo(repo) = &landing {
                            w.update(cx, |w, cx| w.set_current(Some(repo.clone()), cx));
                        }
                        let _ = handle.update(cx, |_, window, cx| {
                            apply_landing(&landing, window, cx);
                        });
                    } else if !switching {
                        own::<Selection>(cx).0.clear();
                    }
                });
                own::<Selection>(cx).0 = vec![selection];
            } else {
                apply_landing(&landing, window, cx);
            }
        }
        return;
    }
    let Some(host) = remote::host_for(&target, cx) else {
        kernel::activity::say("That machine is no longer connected", true, cx);
        return;
    };
    let next = link(&host, &target, cx);
    if next.read(cx).state() == &LinkState::Online {
        finish_remote(next, &target, &landing, cx);
        if let Some(window) = window {
            apply_landing(&landing, window, cx);
        }
        return;
    }
    if matches!(next.read(cx).state(), LinkState::Refused(_)) {
        kernel::activity::say(format!("Couldn't connect to {}.", host.name), true, cx);
        return;
    }
    let mut attempted = !matches!(
        next.read(cx).state(),
        LinkState::Down | LinkState::Incompatible { .. }
    );
    if matches!(
        next.read(cx).state(),
        LinkState::Down | LinkState::Reconnecting | LinkState::Incompatible { .. }
    ) {
        remote::retry_host(&host.id, cx);
    }
    kernel::activity::say(format!("Connecting to {}…", host.name), false, cx);
    let wait = window.map(|w| (w.window_handle(), window::Since::now(w, cx)));
    let host_name = host.name;
    let start_scope = Workspace::get(cx).scope().id().clone();
    let target_obs = target.clone();
    let target_ws = target.clone();
    // Until it is online only this observer holds the link of a workspace just made there.
    let held = next.clone();
    let selection = cx.observe(&next, move |_, cx| match held.read(cx).state() {
        LinkState::Online => {
            own::<Selection>(cx).0.clear();
            remote::update_host_remote(held.clone(), cx);
            if window::elsewhere(&target_obs, cx).is_some() {
                open_target(target_obs.clone(), landing.clone(), None, cx);
                return;
            }
            match wait.as_ref() {
                Some((win, since)) => {
                    _ = win.update(cx, |_, window, cx| {
                        if since.here(window, cx) {
                            open_target(target_obs.clone(), landing.clone(), Some(window), cx);
                        } else {
                            ready_notice(&target_obs, &host_name, &landing, cx);
                        }
                    });
                }
                None => open_target(target_obs.clone(), landing.clone(), None, cx),
            }
        }
        LinkState::Connecting | LinkState::Reconnecting => {
            attempted = true;
        }
        LinkState::Down | LinkState::Incompatible { .. } if attempted => {
            own::<Selection>(cx).0.clear();
            kernel::activity::say(format!("Couldn't connect to {host_name}."), true, cx);
        }
        LinkState::Refused(_) => {
            own::<Selection>(cx).0.clear();
            kernel::activity::say(format!("Couldn't connect to {host_name}."), true, cx);
        }
        LinkState::Down | LinkState::Incompatible { .. } => {}
    });
    let ws_sub = cx.observe(&Workspace::global(cx), move |w, cx| {
        let cur = w.read(cx).view(cx).scope().id();
        if cur != &start_scope && cur != &target_ws {
            own::<Selection>(cx).0.clear();
        }
    });
    own::<Selection>(cx).0 = vec![selection, ws_sub];
}

/// The link of a workspace of `host`.
fn link(host: &HostView, target: &ScopeId, cx: &mut App) -> Entity<Remote> {
    let base = host.remote.read(cx).scope().clone();
    match base.id() == target {
        true => host.remote.clone(),
        false => Remote::workspace(&base, target.workspace.clone(), cx),
    }
}

/// None for a machine that is not connected any more.
pub(crate) fn scope_of(target: &ScopeId, cx: &mut App) -> Option<Scope> {
    if target.is_local() {
        return Some(Scope::local(target.workspace.clone()));
    }
    let host = remote::host_for(target, cx)?;
    let link = link(&host, target, cx);
    remote::update_host_remote(link.clone(), cx);
    Some(link.read(cx).scope().clone())
}

/// Opens `target` in a window of its own.
fn open_beside(target: &ScopeId, cx: &mut App) {
    if let Some(scope) = scope_of(target, cx) {
        shell::open_beside(Some(scope), cx);
    }
}

fn finish_remote(remote: Entity<Remote>, target: &ScopeId, landing: &Landing, cx: &mut App) {
    remote::update_host_remote(remote.clone(), cx);
    remote::switch_to_host(remote, cx);
    match landing {
        Landing::Session(sid) => {
            Workspace::global(cx).update(cx, |w, cx| w.select_saved_session(target, sid, cx));
        }
        Landing::Repo(repo) => {
            Workspace::global(cx).update(cx, |w, cx| {
                w.select_saved_session(target, MAIN, cx);
                w.set_current(Some(repo.clone()), cx);
            });
        }
        _ => {}
    }
}

fn ready_notice(target: &ScopeId, host: &str, landing: &Landing, cx: &mut App) {
    let session = match landing {
        Landing::Session(sid) => Some(sid.clone()),
        _ => None,
    };
    let open = ToastAction::Place {
        scope: target.clone(),
        session,
    };
    let ws = workspace_name(&target.machine, &target.workspace, cx);
    let title = match ws.is_empty() {
        true => format!("{host} is ready"),
        false => format!("{ws} on {host} is ready"),
    };
    let notice = Notice {
        title,
        action: Some(("Open".into(), open)),
        duration_ms: Some(10_000),
        ..Notice::default()
    };
    kernel::activity::notify(notice, cx);
}

fn apply_landing(landing: &Landing, window: &mut Window, cx: &mut App) {
    if !matches!(landing, Landing::Stay) {
        crate::settings::close_in(window, cx);
    }
    match landing {
        Landing::Stay => {}
        Landing::Overview => shell::show_overview(window, cx),
        Landing::Session(_) | Landing::Repo(_) => shell::enter_session(window, cx),
        Landing::NewMission => actions::dispatch(window, cx, "mission.new"),
    }
}

fn host_by_id(host_id: &str, cx: &App) -> Option<HostView> {
    remote::host_for(
        &ScopeId {
            machine: Machine::Host(host_id.into()),
            workspace: String::new(),
        },
        cx,
    )
}

fn host_workspaces(host: &HostView, cx: &App) -> Vec<(String, String, Option<Vec<String>>)> {
    if host.state != LinkState::Down
        && let Some(s) = Settings::in_scope(cx, &host.scope)
    {
        return s
            .workspaces
            .iter()
            .map(|w| (w.id.clone(), w.name.clone(), Some(w.folders.clone())))
            .collect();
    }
    host.workspaces
        .iter()
        .map(|(id, name)| (id.clone(), name.clone(), None))
        .collect()
}

fn workspace_name(machine: &Machine, ws_id: &str, cx: &App) -> String {
    match machine {
        Machine::Local => Settings::get(cx)
            .workspaces
            .iter()
            .find(|w| w.id == ws_id)
            .map_or_else(|| ws_id.to_owned(), |w| w.name.clone()),
        Machine::Host(host_id) => host_by_id(host_id, cx)
            .and_then(|h| {
                host_workspaces(&h, cx)
                    .into_iter()
                    .find(|(id, _, _)| id == ws_id)
                    .map(|(_, name, _)| name)
            })
            .unwrap_or_else(|| ws_id.to_owned()),
    }
}

struct Activity {
    working: usize,
    waits: usize,
}

fn workspace_activity(target: &ScopeId, cx: &App) -> Activity {
    let (working, waits) = if Workspace::get(cx).scope().id() == target
        && let Some(counts) = super::api::workspace_activity(cx)
    {
        counts
    } else {
        kplaces::activity(cx, target)
    };
    Activity { working, waits }
}

fn workspace_detail(folders: Option<usize>, target: &ScopeId, cx: &App) -> Option<String> {
    let ws = Workspace::get(cx);
    if ws.loaded_in(target) {
        let (repos, _) = repo_counts(ws.repos_in(target));
        return Some(match repos {
            0 => "no repositories".into(),
            n => count_label(n, "repository", "repositories"),
        });
    }
    folders.map(|n| match n {
        0 => "no repositories".into(),
        n => count_label(n, "folder", "folders"),
    })
}

/// A terminal on `machine`.
fn open_terminal(machine: &Machine, window: &mut Window, cx: &mut App) {
    let (host, action) = match machine {
        Machine::Local => (None, "panel.terminalLocal"),
        Machine::Host(id) => {
            let host = host_by_id(id, cx).filter(|h| h.state == LinkState::Online);
            let Some(host) = host else { return };
            (Some(host.remote), "panel.terminal")
        }
    };
    let open = move |window: &mut Window, cx: &mut App| {
        shell::enter_session(window, cx);
        actions::dispatch(window, cx, action);
    };
    remote::go_to_machine(host, open, window, cx);
}

#[cfg(test)]
mod tests {
    use crate::util::shown_path;

    #[test]
    fn remote_display_path_strips_trailing_separators_except_roots() {
        assert_eq!(shown_path("/srv/app/", false), "/srv/app");
        assert_eq!(shown_path("/", false), "/");
        assert_eq!(shown_path(r"C:\dev\", false), r"C:\dev");
        assert_eq!(shown_path(r"C:\", false), r"C:\");
    }
}

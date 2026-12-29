//! Keeps the strips of terminals at the shells their machine has, whoever opened or closed them.

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::{App, Entity, Global, Task, WeakEntity, Window};
use kernel::blocking;
use kernel::calls::{HostedPty, Scope, ScopeId, WriteOutcome};
use kernel::doc::Doc;
use kernel::pty::{self, Ptys, Shell, Shells};
use kernel::workspace::Workspace;

use super::{Session, document_id};
use crate::dock::{
    DocTab, add_terminal, remove_doc, save_current, save_tab, terminal_opened, terminal_tabs,
    terminals_seen,
};

/// What was asked of the machines and their lists may not show yet.
#[derive(Default)]
struct Asked {
    /// Held by each shell that is being opened in a workspace.
    opening: HashMap<ScopeId, Rc<()>>,
    /// Opened here, before the host's feed includes it.
    opened: Vec<HostedPty>,
    ended: Vec<HostedPty>,
}

impl Global for Asked {}

/// The strips wait while this is held: the list may have a shell before its tab knows it.
pub(super) fn opening(scope: &ScopeId, cx: &mut App) -> Rc<()> {
    let opening = &mut cx.default_global::<Asked>().opening;
    opening.entry(scope.clone()).or_default().clone()
}

/// Keeps `shell` in its strip until the host's list includes it.
pub(super) fn remember_opened(shell: HostedPty, cx: &mut App) {
    cx.default_global::<Asked>().opened.push(shell);
}

/// The strips waited for a shell.
pub(super) fn settled(cx: &mut App) {
    _ = cx.default_global::<Shells>();
}

/// Why closing `doc` cannot reach its shell now; none for local shells or when connected.
pub(super) fn cant_close(doc: &Doc, scope: &ScopeId, cx: &App) -> Option<String> {
    let Doc::Terminal { id, .. } = doc else {
        return None;
    };
    if let Some(session) = super::docked_session(*id, cx) {
        let s = session.read(cx);
        if s.ended {
            return None;
        }
        let remote = s.away()?;
        return (!remote.is_connected()).then(|| format!("{} is not connected", remote.called()));
    }
    let shell = shell_of(doc)?;
    if shell.is_local() {
        return None;
    }
    match Workspace::get(cx).scope_in(scope) {
        Some(remote) if remote.is_connected() => None,
        Some(remote) => Some(format!("{} is not connected", remote.called())),
        None => Some("Its machine is not connected".into()),
    }
}

/// Ends `shell`. The strips forget it at once, and take it back when it could not be ended.
pub(super) fn end(scope: &Scope, shell: HostedPty, cx: &mut App) -> Task<()> {
    let machine = (!scope.id().is_local()).then(|| scope.called());
    let done = match scope.id().is_local() {
        // At once: the app may be closing.
        true => {
            let (ptys, id) = (Ptys::get(cx).clone(), shell.id);
            let workspace = scope.id().workspace.clone();
            let end = blocking::run(cx, move || ptys.close(&workspace, id));
            cx.spawn(async move |_| end.await.err().map(|e| e.to_string()))
        }
        false => {
            let end = scope.close_pty(cx, &shell);
            cx.spawn(async move |_| match end.await {
                WriteOutcome::Confirmed(()) => None,
                WriteOutcome::Refused(e) => Some(e.to_string()),
                WriteOutcome::Unknown => Some("the host did not confirm closing it".into()),
            })
        }
    };
    let asked = cx.default_global::<Asked>();
    asked.opened.retain(|s| !s.same(&shell));
    asked.ended.push(shell.clone());
    kernel::spawn(cx, async move |cx| {
        if let Some(why) = done.await {
            cx.update(|cx| {
                let ended = &mut cx.default_global::<Asked>().ended;
                ended.retain(|s| !s.same(&shell));
                if let Some(machine) = machine {
                    kernel::activity::say(format!("Still open on {machine}: {why}"), true, cx);
                }
                settled(cx);
            });
        }
    })
}

/// Names `shell` on its host; tells and reverts `tab` when the host does not confirm it.
pub(super) fn rename(
    scope: Option<Scope>,
    shell: HostedPty,
    tab: WeakEntity<DocTab>,
    title: Option<String>,
    was: Option<String>,
    cx: &mut App,
) {
    if let Some(scope) = &scope
        && !scope.id().is_local()
        && scope.is_connected()
        && pty::shells(scope.id(), cx).is_none()
    {
        return;
    }
    let done = match scope {
        Some(scope) => {
            let call = scope.name_pty(cx, &shell, title.clone());
            cx.spawn(async move |_| match call.await {
                WriteOutcome::Confirmed(()) => None,
                WriteOutcome::Refused(e) => Some(e.to_string()),
                WriteOutcome::Unknown => Some("the host did not confirm the rename".into()),
            })
        }
        None => Task::ready(Some("Its machine is not connected".into())),
    };
    kernel::spawn(cx, async move |cx| {
        let Some(why) = done.await else {
            return;
        };
        cx.update(|cx| {
            kernel::activity::say(format!("Could not rename terminal: {why}"), true, cx);
            if let Some(tab) = tab.upgrade() {
                let reverted = tab.update(cx, |tab, cx| {
                    let still =
                        matches!(&tab.doc, Doc::Terminal { title: now, .. } if *now == title);
                    if still {
                        tab.doc
                            .set_terminal_title(was.as_deref().unwrap_or_default());
                        cx.notify();
                    }
                    still
                });
                if reverted {
                    save_tab(&tab, cx);
                }
            }
            cx.refresh_windows();
        });
    })
    .detach();
}

/// The shell of a tab, once its machine has opened it.
pub(super) fn shell_of(doc: &Doc) -> Option<HostedPty> {
    let Doc::Terminal { id, hosted, .. } = doc else {
        return None;
    };
    let lasting = || pty::Id::from_durable_id(*id).map(HostedPty::local);
    hosted.clone().or_else(lasting)
}

/// The tab of `session` learns which shell it shows.
pub(super) fn opened(session: &Entity<Session>, cx: &mut App) {
    let of = session.entity_id().as_u64();
    let known = session.read(cx);
    let (id, folder) = (document_id(session, cx), known.cwd.display().to_string());
    let shell = known.host_target().map(|(_, pty)| pty.clone());
    terminal_opened(of, Doc::terminal(id, folder).hosted_by(shell), cx);
}

/// Shows the shells that others opened in the mission at hand and drops those that are gone.
pub(crate) fn catch_up(window: &mut Window, cx: &mut App) {
    let w = Workspace::get(cx);
    let (scope, mission) = (w.scope().id().clone(), w.session_id().to_owned());
    let Some(mut now) = pty::shells(&scope, cx) else {
        return;
    };
    let asked = cx.default_global::<Asked>();
    let opening = asked.opening.get(&scope);
    if opening.is_some_and(|held| Rc::strong_count(held) > 1) {
        return;
    }
    now.retain(|(shell, _)| !asked.ended.iter().any(|s| s.same(shell)));
    asked.opened.retain(|shell| find(&now, shell).is_none());
    let pending = asked.opened.clone();
    let (tabs, ..) = terminal_tabs(cx);
    let Some(before) = terminals_seen(now.clone(), cx) else {
        return;
    };
    let mut left = vec![];
    for tab in tabs {
        let Some(shell) = shell_of(&tab.read(cx).doc) else {
            continue;
        };
        let elsewhere = shell.is_local() != scope.is_local();
        // After a restart this machine's own strip begins anew in the same folders.
        let was = before
            .as_ref()
            .map_or(!scope.is_local(), |b| find(b, &shell).is_some());
        if !elsewhere
            && was
            && find(&now, &shell).is_none()
            && !pending.iter().any(|s| s.same(&shell))
        {
            remove_doc(tab, window, cx);
        } else {
            left.push((shell, tab));
        }
    }
    let mine = |(_, s): &&(HostedPty, Shell)| s.place.session.as_ref() == Some(&mission);
    for (shell, Shell { place, .. }) in now.iter().filter(mine) {
        let Some((_, tab)) = left.iter().find(|(s, _)| s.same(shell)) else {
            let own = shell.is_local() && shell.id.durable();
            let id = if own { shell.id.as_u64() } else { 0 };
            let doc = Doc::terminal(id, place.cwd.display().to_string());
            let mut doc = doc.hosted_by(Some(shell.clone()));
            doc.set_terminal_title(place.name.as_deref().unwrap_or_default());
            add_terminal(doc, cx);
            continue;
        };
        let named = before.as_ref().and_then(|b| find(b, shell));
        if named.and_then(|s| s.place.name.as_ref()) != place.name.as_ref() {
            let name = place.name.as_deref().unwrap_or_default();
            tab.update(cx, |tab, _| _ = tab.doc.set_terminal_title(name));
        }
    }
    save_current(cx);
    window.refresh();
}

fn find<'a>(list: &'a [(HostedPty, Shell)], shell: &HostedPty) -> Option<&'a Shell> {
    let found = list.iter().find(|(s, _)| s.same(shell));
    found.map(|(_, shell)| shell)
}

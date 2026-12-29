//! What cannot be undone in History: each says first what goes and what stays.

use detached_core::backend::{Kind, Past, Spec};
use detached_core::error::Error;
use detached_core::said::Refusal;
use detached_core::sessions::{self, Stage, Workset};
use gpui_kit::{App, Context, Window};
use kernel::calls::{EditSession, HistoryEdit, Scope};
use kernel::doc::Doc;
use kernel::session;
use kernel::workspace::Workspace;

use super::missions::Entry;
use super::{Archive, reach};
use crate::sessions::delete::{self, Mission};
use crate::sessions::provision;
use crate::settings;
use crate::window::confirm;

impl Archive {
    pub(super) fn ask_delete(&mut self, entries: Vec<Entry>, cx: &mut Context<Self>) {
        let Some((missions, skipped)) = partition(entries, cx) else {
            return;
        };
        let this = cx.weak_entity();
        let after = move |cx: &mut App| _ = this.update(cx, |this, cx| this.reload(cx));
        delete::ask(missions, skipped, after, cx);
    }

    pub(super) fn ask_erase(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        // The line is the machine's own, whatever workspace it was in.
        let shelf = self.shelves.iter();
        let shelf = shelf
            .map(|s| &s.machine.scope)
            .find(|s| s.id().machine == entry.scope.machine);
        let Some(scope) = shelf.cloned().filter(|scope| linked(scope, &entry, cx)) else {
            return;
        };
        let this = cx.weak_entity();
        let title = format!("Erase the line of {}?", entry.line.name);
        let says = "Its turns stay in Usage, without a name. This cannot be undone.";
        let go = move |_: &mut Window, cx: &mut App| {
            let done = scope.edit_session(cx, EditSession::EraseLine(entry.line.id.clone()));
            let (this, id) = (this.clone(), entry.line.id.clone());
            kernel::spawn(cx, async move |cx| {
                let done = done.await;
                cx.update(|cx| {
                    let erased = done.is_ok();
                    if let Err(e) = done {
                        kernel::activity::say(e.to_string(), true, cx);
                    }
                    _ = this.update(cx, |this, cx| {
                        this.open
                            .take_if(|o| erased && o.mission.as_ref() == Some(&id));
                        this.reload(cx);
                    });
                });
            })
            .detach();
        };
        confirm("history.sure", title, says, ("Erase", go)).show(window, cx);
    }

    pub(super) fn ask_clear(
        &mut self,
        scope: Scope,
        chats: Vec<Past>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = format!("Delete {}?", kit::fmt::count(chats.len(), "chat", "chats"));
        let says =
            "Chats that Detached started and nothing uses go for good, with what was said in them.";
        let go = move |window: &mut Window, cx: &mut App| {
            clear(scope.clone(), chats.clone(), window, cx);
        };
        confirm("history.sure", title, says, ("Delete", go)).show(window, cx);
    }

    pub(super) fn remove_trees(
        &mut self,
        entries: Vec<Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((missions, skipped)) = partition(entries, cx) {
            settings::remove_worktrees_of(missions, skipped, window, cx);
        }
    }

    pub(super) fn bring_back(
        &mut self,
        entry: &Entry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(scope) = at_hand(entry, cx) else {
            return;
        };
        if let Some(set) = workset(entry, cx) {
            return provision::resume(scope, set, window, cx);
        }
        let handle = window.window_handle();
        if scope.id().is_local() {
            let (core, ws, id) = (
                kernel::core(cx).clone(),
                scope.id().workspace.clone(),
                entry.line.id.clone(),
            );
            let loaded = kernel::blocking::run(cx, move || sessions::list(&core, &ws));
            kernel::spawn(cx, async move |cx| {
                let loaded = loaded.await;
                cx.update(|cx| match loaded {
                    Ok(listing) => match listing.sets.into_iter().find(|s| s.id == id) {
                        Some(set) => {
                            _ = handle.update(cx, |_, window, cx| {
                                provision::resume(scope, set, window, cx)
                            });
                        }
                        None => kernel::activity::say("This mission no longer exists.", true, cx),
                    },
                    Err(e) => kernel::activity::say(e.to_string(), true, cx),
                });
            })
            .detach();
            return;
        }
        let done = scope.edit_session(cx, EditSession::Resume(entry.line.id.clone()));
        let entry = entry.clone();
        kernel::spawn(cx, async move |cx| {
            let done = done.await;
            cx.update(|cx| match done {
                Ok(Some(set)) => provision::finish_resume(&scope, &set, cx),
                Ok(None) => {}
                Err(Error::Refused(Refusal::Recreate(_))) => {
                    _ = handle.update(cx, |_, window, cx| match workset(&entry, cx) {
                        Some(set) => provision::resume(scope, set, window, cx),
                        None => provision::resume_recreate(
                            scope,
                            entry.line.id.clone(),
                            entry.line.name.clone(),
                            window,
                            cx,
                        ),
                    });
                }
                Err(e) => kernel::activity::say(e.to_string(), true, cx),
            });
        })
        .detach();
    }
}

/// Why a mission cannot be changed now, or its workspace.
fn reach_or_why(entry: &Entry, cx: &App) -> Result<Scope, String> {
    let Some(scope) = reach(&entry.scope, cx) else {
        let (name, machine) = (&entry.line.name, &entry.machine);
        return Err(format!("{name}: open its workspace on {machine} first"));
    };
    if !scope.is_connected() {
        return Err(format!(
            "{}: {} is not connected",
            entry.line.name, entry.machine
        ));
    }
    Ok(scope)
}

/// Reachable missions and why the rest stay where they are; none when nothing is at hand.
fn partition(entries: Vec<Entry>, cx: &mut App) -> Option<(Vec<Mission>, Vec<String>)> {
    let (mut ok, mut skipped) = (vec![], vec![]);
    for entry in entries {
        match reach_or_why(&entry, cx) {
            Ok(scope) => ok.push((scope, entry.line.id, entry.line.name)),
            Err(why) => skipped.push(why),
        }
    }
    if ok.is_empty() {
        if let Some(why) = skipped.into_iter().next() {
            kernel::activity::say(format!("{why}."), true, cx);
        }
        return None;
    }
    Some((ok, skipped))
}

/// The workspace of a mission, or a notice why nothing in it can be changed now.
fn at_hand(entry: &Entry, cx: &mut App) -> Option<Scope> {
    let Some(scope) = reach(&entry.scope, cx) else {
        let (name, machine) = (&entry.line.name, &entry.machine);
        let words = format!("Open the workspace of {name} on {machine} first.");
        kernel::activity::say(words, true, cx);
        return None;
    };
    linked(&scope, entry, cx).then_some(scope)
}

fn linked(scope: &Scope, entry: &Entry, cx: &mut App) -> bool {
    let connected = scope.is_connected();
    if !connected {
        let words = format!("{} is not connected.", entry.machine);
        kernel::activity::say(words, true, cx);
    }
    connected
}

fn workset(entry: &Entry, cx: &App) -> Option<Workset> {
    let sets = Workspace::get(cx).sessions_in(&entry.scope).iter();
    sets.clone().find(|s| s.id == entry.line.id).cloned()
}

/// Whether a worktree of it is still there.
pub(super) fn has_trees(entry: &Entry, cx: &App) -> bool {
    let gone = |set: Workset| set.members.iter().all(|m| m.stage == Stage::Removed);
    !workset(entry, cx).is_some_and(gone)
}

fn clear(scope: Scope, chats: Vec<Past>, window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    kernel::spawn(cx, async move |cx| {
        for past in chats {
            let (repo, id) = (past.cwd.clone().unwrap_or_default(), past.id.clone());
            let done = cx.update(|cx| {
                if scope.id().is_local() {
                    // The folder may be gone, and the scope's edit looks for the chat in it.
                    let agent = crate::chat::provider(&past.provider);
                    return session::delete(Spec::new(agent, &repo, Kind::Chat), id, cx);
                }
                let edit = HistoryEdit {
                    provider: past.provider.clone(),
                    repo,
                    id,
                    archived: None,
                };
                scope.edit_chat_history(cx, edit)
            });
            if let Err(e) = done.await {
                cx.update(|cx| kernel::activity::say(e.to_string(), true, cx));
                continue;
            }
            if scope.id().is_local() {
                cx.update(|cx| crate::chat::forget(&past.id, cx));
            }
            _ = handle.update(cx, |_, window, cx| {
                let gone = |doc: &Doc| {
                    matches!(doc, Doc::PastChat { provider, id, .. }
                        if *provider == past.provider && *id == past.id)
                };
                crate::dock::close_docs(&scope.id().machine, gone, window, cx);
            });
        }
    })
    .detach();
}

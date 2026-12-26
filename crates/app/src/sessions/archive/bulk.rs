//! What cannot be undone in History: each says first what goes and what stays.

use detached_core::backend::{Kind, Past, Spec};
use detached_core::error::Result;
use detached_core::sessions::{Stage, Workset};
use gpui_kit::{App, Context, Task, Window};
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
        let Some(missions) = missions(entries, cx) else {
            return;
        };
        let this = cx.weak_entity();
        let after = move |cx: &mut App| _ = this.update(cx, |this, cx| this.reload(cx));
        delete::ask(missions, after, cx);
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
            _ = this.update(cx, |this, cx| {
                this.open = None;
                let done = scope.edit_session(cx, EditSession::EraseLine(entry.line.id.clone()));
                this.then_reload(done, cx);
            });
        };
        confirm("history.sure", title, says, ("Erase", go)).show(window, cx);
    }

    pub(super) fn ask_clear(
        &mut self,
        chats: Vec<Past>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scope = Workspace::get(cx).scope().clone();
        let this = cx.weak_entity();
        let title = format!("Delete {}?", kit::fmt::count(chats.len(), "chat", "chats"));
        let says =
            "Chats that Detached started and nothing uses go for good, with what was said in them.";
        let go = move |window: &mut Window, cx: &mut App| {
            _ = this.update(cx, |_, cx| clear(scope.clone(), chats.clone(), window, cx));
        };
        confirm("history.sure", title, says, ("Delete", go)).show(window, cx);
    }

    pub(super) fn remove_trees(
        &mut self,
        entries: Vec<Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(missions) = missions(entries, cx) {
            settings::remove_worktrees_of(missions, window, cx);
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
        let done = scope.edit_session(cx, EditSession::Resume(entry.line.id.clone()));
        let entry = entry.clone();
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let done = done.await;
            _ = this.update_in(cx, |this, window, cx| match done {
                Ok(_) => {
                    this.open = None;
                    cx.defer_in(window, move |_, window, cx| {
                        super::missions::enter(&entry, window, cx);
                    });
                }
                Err(e) => kernel::activity::say(e.to_string(), true, cx),
            });
        })
        .detach();
    }

    fn then_reload<T: 'static>(&self, done: Task<Result<T>>, cx: &mut Context<Self>) {
        kernel::spawn_entity(cx, async move |this, cx| {
            let done = done.await;
            _ = this.update(cx, |this, cx| {
                if let Err(e) = done {
                    kernel::activity::say(e.to_string(), true, cx);
                }
                this.reload(cx);
            });
        })
        .detach();
    }
}

/// The missions with their workspaces, or a notice why one cannot be changed now.
fn missions(entries: Vec<Entry>, cx: &mut App) -> Option<Vec<Mission>> {
    let mission = |entry: Entry| Some((at_hand(&entry, cx)?, entry.line.id, entry.line.name));
    entries.into_iter().map(mission).collect()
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

fn clear(scope: Scope, chats: Vec<Past>, window: &mut Window, cx: &mut Context<Archive>) {
    crate::spawn_entity_in(window, cx, async move |this, cx| {
        for past in chats {
            let (repo, id) = (past.cwd.clone().unwrap_or_default(), past.id.clone());
            let done = this.update(cx, |_, cx| {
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
            let Ok(done) = done else { break };
            let done = done.await;
            _ = this.update_in(cx, |_, window, cx| match done {
                Ok(()) if scope.id().is_local() => {
                    crate::chat::forget(&past.id, cx);
                    let gone = |doc: &Doc| {
                        matches!(doc, Doc::PastChat { provider, id, .. }
                            if *provider == past.provider && *id == past.id)
                    };
                    crate::dock::close_docs(gone, window, cx);
                }
                Ok(()) => {}
                Err(e) => kernel::activity::say(e.to_string(), true, cx),
            });
        }
    })
    .detach();
}

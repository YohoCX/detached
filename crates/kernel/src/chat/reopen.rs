//! Opens a conversation that no chat shows, in the place the index gives it.

use std::path::Path;

use detached_core::adapters::{self, Provider};
use detached_core::chat_index::{self, Home};
use detached_core::sessions::{self, Member};
use detached_core::state::AppState;
use detached_core::types::RepoInfo;
use gpui::{App, Context};

use super::kept::QUEUE;
use super::{Chat, registry};
use crate::blocking;
use crate::calls::ScopeId;
use crate::inbox::pending_report;
use crate::session;

struct Place {
    workspace: String,
    session: String,
    cwd: String,
    provider: &'static Provider,
    repos: Vec<RepoInfo>,
    home: Option<Home>,
    /// The highest number of a chat in its folder.
    reserved: Option<u32>,
}

fn place(core: &AppState, id: &str) -> Option<Place> {
    let mut index = chat_index::index(core);
    let entry = index.remove(id)?;
    let cwd = entry.cwd?;
    let settings = core.get_settings();
    let config: adapters::Config = settings.block(adapters::BLOCK).unwrap_or_default();
    let provider = adapters::PROVIDERS
        .into_iter()
        .find(|p| Some(p.id) == entry.owner.as_deref() && config.shows(p))?;
    if entry.archived {
        return None;
    }
    let home = entry
        .home
        .filter(|h| h.provider.as_deref().is_none_or(|p| p == provider.id));
    let (workspace, session) = if let Some(home) = &home {
        (home.workspace.clone(), home.session.clone())
    } else if let Some((ws, set)) = sessions::chat_owner(core, &cwd) {
        (ws.to_owned(), set.to_owned())
    } else {
        let real = |path: &str| detached_core::os::real(Path::new(path));
        let here = real(&cwd);
        let mut owners = settings.workspaces.iter().flat_map(|ws| {
            sessions::list(core, &ws.id)
                .into_iter()
                .flat_map(|l| l.sets)
                .filter(|s| {
                    let at_work = |m: &Member| m.state.usable() && real(&m.path) == here;
                    s.visible() && s.members.iter().any(at_work)
                })
                .map(|s| (ws.id.clone(), s.id))
        });
        let owner = owners.next()?;
        if owners.next().is_some() {
            return None;
        }
        owner
    };
    let repos = if session == sessions::MAIN {
        if !settings.workspaces.iter().any(|w| w.id == workspace) {
            return None;
        }
        core.list_repos(&workspace)
            .into_iter()
            .filter(|r| r.worktree_of.is_none())
            .collect()
    } else {
        if !sessions::get(core, &workspace, &session).ok()?.visible() {
            return None;
        }
        sessions::chat_repos(core, &workspace, &session).ok()?
    };
    let reserved = index
        .values()
        .filter(|e| e.cwd.as_ref() == Some(&cwd))
        .filter_map(|e| e.home.as_ref())
        .filter(|h| h.workspace == workspace && h.session == session)
        .filter_map(|h| h.tab)
        .max();
    Some(Place {
        workspace,
        session,
        cwd,
        provider,
        repos,
        home,
        reserved,
    })
}

/// Wakes a conversation with a report it has not seen.
pub(crate) fn open_conductor(cx: &App, id: String) {
    open(cx, id, pending_report, |chat, provider, id, home, cx| {
        chat.wake_past(provider, id, home, cx);
        chat.take_back(cx);
    });
}

/// Opens a conversation that was to go on by itself, and whose queue is kept under `key`.
pub(super) fn open_waiting(cx: &App, key: String, id: String) {
    open(
        cx,
        id,
        |_, _| true,
        move |chat, provider, id, _, cx| {
            if key != chat.ui_key(QUEUE) {
                chat.shelve(&key, &id, cx);
            }
            match chat.shows(&id, cx) {
                true => chat.take_back(cx),
                false => chat.open_past(provider, id, cx),
            }
        },
    );
}

/// Finds or makes the chat of `id` for `then`, unless a session has it or it is not `wanted`.
fn open(
    cx: &App,
    id: String,
    wanted: fn(&App, &str) -> bool,
    then: impl FnOnce(&mut Chat, &'static Provider, String, Option<Home>, &mut Context<Chat>) + 'static,
) {
    let absent = move |cx: &App, id: &str| {
        wanted(cx, id) && !session::all(cx).any(|s| s.read(cx).id.as_deref() == Some(id))
    };
    if !absent(cx, &id) {
        return;
    }
    let core = crate::core(cx).clone();
    let lookup = id.clone();
    let found = blocking::run(cx, move || place(&core, &lookup));
    crate::spawn(cx, async move |cx| {
        let Some(at) = found.await else {
            return;
        };
        cx.update(|cx| {
            if !absent(cx, &id) {
                return;
            }
            let scope = ScopeId::local(at.workspace.clone());
            let existing = super::all(&scope, cx)
                .find(|c| c.read(cx).shows(&id, cx))
                .cloned();
            let chat = existing.unwrap_or_else(|| {
                let free = |n: &u32| registry::is_free(&scope, &at.session, &at.cwd, *n, cx);
                let tab = at.home.as_ref().and_then(|h| h.tab).filter(free);
                let n = tab.unwrap_or_else(|| {
                    super::next_number(&scope, &at.cwd, cx)
                        .max(at.reserved.map_or(0, |n| n.saturating_add(1)))
                });
                super::local(at.workspace, at.session, at.cwd, n, at.repos, cx)
            });
            chat.update(cx, |c, cx| then(c, at.provider, id, at.home, cx));
        });
    })
    .detach();
}

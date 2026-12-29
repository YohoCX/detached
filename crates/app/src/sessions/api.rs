//! What other verticals call on `sessions`.

use std::collections::HashSet;

use detached_core::sessions::{MAIN, Workset};
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, Global, SharedString, Subscription, Window, WindowId,
};
use kernel::calls::ScopeId;
use kernel::chat::when_indexed;
use kernel::workspace::Workspace;

pub(crate) use super::base_pick::{pick_base, short};
pub(crate) use super::changes::show_all as show_changes;
pub(crate) use super::mission::checkouts::{checkout, has_work};
use super::mission::facts::Facts;
use super::mission::next::Act;
pub(crate) use super::state::{
    MissionState, chat_state, has_commits_ahead, is_ready, main_extra_state, mission_state,
};
use crate::dock::{chat_comes, chat_in_sight, focus_chat, restore as restore_dock};

pub(crate) fn archive_view(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| super::archive::Archive::new(window, cx)).into()
}

pub(crate) fn usage_view(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| super::archive::UsagePage::new(window, cx))
        .into()
}

pub(crate) fn open_archive(window: &mut Window, cx: &mut App) {
    super::archive::open(window, cx);
}

pub(crate) fn open_usage(window: &mut Window, cx: &mut App) {
    crate::pages::over(crate::pages::Page::new(crate::pages::USAGE), window, cx);
}

pub(crate) fn select(id: &str, window: &mut Window, cx: &mut App) {
    crate::window::enter_session(window, cx);
    Workspace::global(cx).update(cx, |w, cx| w.switch_session(id, cx));
}

/// Goes to the mission `id` with its tabs back, so that something can be opened there at once.
pub(crate) fn enter(id: &str, window: &mut Window, cx: &mut App) {
    select(id, window, cx);
    restore(window, cx);
}

pub(crate) fn open_finish(id: &str, window: &mut Window, cx: &mut App) {
    super::finish::open(Some(id.into()), window, cx);
}

/// Asks before the mission is deleted.
pub(crate) fn ask_delete(set: &Workset, cx: &mut App) {
    let scope = Workspace::get(cx).scope().clone();
    super::delete::ask(
        vec![(scope, set.id.clone(), set.name.clone())],
        vec![],
        |_| (),
        cx,
    );
}

/// Opens a mission on its chat and the tools it had.
pub(crate) fn resume(id: &str, window: &mut Window, cx: &mut App) {
    let there = Workspace::get(cx).session_id() == id;
    select(id, window, cx);
    open_bare(id, window, cx);
    if there {
        talk(window, cx);
    }
}

/// Goes to the chat of the mission `id` if it is the current one, first to one that waits.
pub(super) fn open_bare(id: &str, window: &mut Window, cx: &mut App) {
    if id == MAIN {
        return;
    }
    let scope = Workspace::get(cx).scope().id().clone();
    let since = crate::window::Since::now(window, cx);
    let at = window.window_handle().window_id();
    let id = id.to_owned();
    window.defer(cx, move |window, cx| {
        if !is_current(&scope, &id, cx) {
            return;
        }
        restore(window, cx);
        // One goes to a mission to talk to its agent.
        if chat_in_sight(cx).is_some() && is_open(at, &scope, &id, cx) && since.quiet(window, cx) {
            focus_chat(window, cx);
        }
        when_indexed(cx, move |cx| {
            let asks = crate::waiting::asks_in(&scope.workspace, &id, cx);
            if !is_open(at, &scope, &id, cx) || !since.quiet_in(cx) || asks.count() == 0 {
                return;
            }
            let chats = crate::chat::chats_of(&scope, &id, cx);
            let lead = chats
                .iter()
                .find(|c| c.conductor)
                .or_else(|| chats.iter().find(|c| c.worker.is_none()));
            if let Some(chat) = lead {
                chat.open(cx);
            }
        });
    });
}

/// Starts a chat in the current mission when it comes on the screen with none to talk in.
pub(crate) fn talk(window: &mut Window, cx: &mut App) {
    let w = Workspace::get(cx);
    let (scope, id) = (w.scope().id().clone(), w.session_id().to_owned());
    let since = crate::window::Since::now(window, cx);
    let at = window.window_handle().window_id();
    // By then the chat that one goes to there is shown.
    crate::spawn_window(window, cx, async move |cx| {
        _ = cx.update(|_, cx| {
            when_indexed(cx, move |cx| {
                // `restore` has asked for the chat it found, which may not stand in its place yet.
                if !is_current(&scope, &id, cx)
                    || !chat_comes(cx)
                    || crate::chat::chats_of(&scope, &id, cx)
                        .iter()
                        .any(|c| c.conductor)
                {
                    return;
                }
                if is_open(at, &scope, &id, cx) && since.quiet_in(cx) {
                    crate::chat::new_session_chat(cx);
                } else if since.page().is_some_and(|p| p.id == crate::pages::MISSION) {
                    crate::chat::add_session_chat(cx);
                }
            });
        });
    })
    .detach();
}

/// The missions whose chat waits for the index. Opened twice, it would close what stands over it.
#[derive(Default)]
struct Restores(HashSet<(WindowId, ScopeId, String)>);

impl Global for Restores {}

/// Brings back the tabs of the current mission, and its chat when they came without it.
pub(crate) fn restore(window: &mut Window, cx: &mut App) {
    restore_dock(window, cx);
    let w = Workspace::get(cx);
    let (scope, id) = (w.scope().id().clone(), w.session_id().to_owned());
    let since = crate::window::Since::now(window, cx);
    let at = window.window_handle().window_id();
    let key = (at, scope.clone(), id.clone());
    if !cx.default_global::<Restores>().0.insert(key.clone()) {
        return;
    }
    // The chats of a mission just brought back are archived until the index is read again.
    when_indexed(cx, move |cx| {
        cx.default_global::<Restores>().0.remove(&key);
        if !is_current(&scope, &id, cx) || !chat_comes(cx) {
            return;
        }
        let chats = crate::chat::chats_of(&scope, &id, cx);
        let Some(chat) = chats.into_iter().find(|c| c.conductor) else {
            return;
        };
        if is_open(at, &scope, &id, cx) && since.quiet_in(cx) {
            chat.open(cx);
        } else if since.page().is_some_and(|p| p.id == crate::pages::MISSION) {
            chat.add(cx);
        }
    });
}

fn is_current(scope: &ScopeId, id: &str, cx: &App) -> bool {
    let w = Workspace::get(cx);
    w.scope().id() == scope && w.session_id() == id
}

/// The person may have gone to a page before the index was read.
fn is_open(at: WindowId, scope: &ScopeId, id: &str, cx: &App) -> bool {
    is_current(scope, id, cx) && crate::pages::current_in(at, cx).id == crate::pages::MISSION
}

/// The next step of a mission that is not on screen, by the rule of its panel.
pub(crate) struct NextStep {
    facts: Entity<Facts>,
    _redraw: Subscription,
}

pub(crate) struct Step {
    pub words: SharedString,
    pub button: Option<&'static str>,
    /// It can be merged into local main branches, and no merge request is meant for it.
    pub local: bool,
    /// The merge request to merge first, by its repository and number.
    pub request: Option<(String, u64)>,
}

impl NextStep {
    pub fn of<V: 'static>(id: &str, cx: &mut Context<V>) -> Self {
        let facts = Facts::of(Some(id.to_owned()), cx);
        Self {
            _redraw: cx.observe(&facts, |_, _, cx| cx.notify()),
            facts,
        }
    }

    pub fn set_seen(&self, seen: bool, cx: &mut App) {
        self.facts.update(cx, |f, cx| f.set_seen(seen, cx));
    }

    /// None until it is known.
    pub fn get(&self, cx: &App) -> Option<Step> {
        let facts = self.facts.read(cx);
        let next = facts.next(cx).filter(|_| facts.looked(cx))?;
        let ready = next.act == Act::Ready;
        let mut of = next.of.iter().map(|&i| &facts.repos[i]);
        let request = of.find_map(|r| Some((r.path.clone(), r.mr(cx)?.number)));
        Some(Step {
            button: next.act.button().map(|(_, name, _)| name),
            local: ready && request.is_none(),
            request: request.filter(|_| ready),
            words: next.words,
        })
    }
}

pub(crate) fn shared_branch(set: &Workset) -> Option<&str> {
    let branch = set.members.first()?.branch.as_deref()?;
    set.members
        .iter()
        .all(|m| m.branch.as_deref() == Some(branch))
        .then_some(branch)
}

//! What waits for the person, in every workspace and on every machine.

use gpui_kit::{App, Global, Window};
use kernel::calls::{Machine, ScopeId};
use kernel::doc::Doc;
use kernel::waiting::{Entry, Waiting};
use kernel::workspace::Workspace;

use crate::sessions::attention::{self, Attention};
use crate::{chat, pages, sessions, waiting};

pub(crate) enum What {
    Entry(Box<Entry>),
    Stuck(Attention),
}

pub(crate) struct Need {
    pub(crate) key: String,
    /// The mission it is about.
    pub(super) of: Option<(ScopeId, String)>,
    pub(crate) what: What,
}

/// The current workspace first, a mission's needs together.
pub(crate) fn needs(cx: &App) -> Vec<Need> {
    let entries = Waiting::get(cx).entries().map(|entry| Need {
        key: waiting::key(entry),
        of: waiting::owner(entry, cx).map(|(ws, id)| {
            let scope = entry.scope.clone();
            (scope.unwrap_or_else(|| ScopeId::local(ws)), id)
        }),
        what: What::Entry(Box::new(entry.clone())),
    });
    let stuck = attention::pending(cx).into_iter().map(|a| Need {
        key: a.key(cx),
        of: Some((a.scope.clone(), a.session.clone())),
        what: What::Stuck(a.item),
    });
    let mut all: Vec<_> = entries.chain(stuck).collect();
    let here = Workspace::get(cx).scope().id();
    let place = |need: &Need| need.of.as_ref().map(|(scope, id)| scope.ui_key("", &[id]));
    all.sort_by_cached_key(|need| {
        let away = need.of.as_ref().is_none_or(|(scope, _)| scope != here);
        (away, place(need))
    });
    all
}

/// The page's title: how many missions wait.
pub(super) fn title(needs: &[Need]) -> String {
    let mut missions: Vec<_> = needs.iter().map(|need| &need.of).collect();
    missions.dedup();
    match missions.len() {
        0 => "Nothing needs you".into(),
        n => kit::fmt::count(n, "mission needs you", "missions need you"),
    }
}

/// A mission's name, with its place when that is not this workspace.
pub(super) fn mission(of: Option<&(ScopeId, String)>, cx: &App) -> String {
    let Some((scope, id)) = of else {
        return "No mission".into();
    };
    let w = Workspace::get(cx);
    let set = w.sessions().iter().find(|set| set.id == *id);
    match set.filter(|_| w.scope().id() == scope) {
        Some(set) => set.name.clone(),
        None => attention::mission_name(scope, id, cx),
    }
}

impl Need {
    /// The name of its mission.
    pub(crate) fn mission(&self, cx: &App) -> String {
        mission(self.of.as_ref(), cx)
    }

    pub(crate) fn scope(&self) -> Option<&ScopeId> {
        match &self.what {
            What::Entry(entry) => entry.scope.as_ref(),
            What::Stuck(_) => None,
        }
        .or(self.of.as_ref().map(|(scope, _)| scope))
    }

    /// Shows it where it waits, in another workspace or on another machine too.
    pub(crate) fn open(&self, cx: &mut App) {
        let stuck = match &self.what {
            What::Entry(entry) => return waiting::open(entry, cx),
            What::Stuck(stuck) => stuck,
        };
        let Some((scope, id)) = &self.of else { return };
        let doc = match stuck {
            Attention::Failed(chat) => return chat::show_chat(chat, cx),
            Attention::Task(_) => Doc::SessionOverview,
            Attention::Council(council) => {
                let c = council.read(cx);
                Doc::Council {
                    repo: c.repo.clone(),
                    task: c.task.clone(),
                    round: c.run.clone(),
                }
            }
        };
        if !chat::route(scope, cx).is_some_and(|scope| scope.is_connected()) {
            let gone = "The mission's machine cannot be reached";
            return kernel::activity::say(gone, true, cx);
        }
        if let Attention::Task(task) = stuck {
            sessions::answer_task(scope.clone(), id.clone(), task.id, cx);
        }
        chat::show_scoped(scope.clone(), id.clone(), doc, cx);
    }
}

#[derive(Default)]
struct Last {
    key: String,
    at: usize,
}

impl Global for Last {}

/// Goes to the next thing that waits, wherever it is, and around.
pub(crate) fn next(window: &mut Window, cx: &mut App) {
    let needs = needs(cx);
    if needs.is_empty() {
        cx.set_global(Last::default());
        return pages::open(pages::TODAY, window, cx);
    }
    let last = cx.default_global::<Last>();
    let at = match needs.iter().position(|need| need.key == last.key) {
        Some(at) => (at + 1) % needs.len(),
        None if last.at < needs.len() => last.at,
        None => 0,
    };
    let need = &needs[at];
    cx.set_global(Last {
        key: need.key.clone(),
        at,
    });
    need.open(cx);
}

pub(crate) fn count(cx: &App) -> usize {
    needs(cx).len()
}

/// How much of it waits on the machine of `scope`.
pub(super) fn count_on(scope: &ScopeId, cx: &App) -> usize {
    let here = &Machine::Local;
    let on = |need: &&Need| need.scope().map_or(here, |s| &s.machine) == &scope.machine;
    needs(cx).iter().filter(on).count()
}

//! What waits for the person, in every workspace and on every machine.

use gpui_kit::{App, Global, Window};
use kernel::calls::{ChatAction, ScopeId};
use kernel::doc::Doc;
use kernel::session::plan_loop::StepState;
use kernel::waiting::{Entry, Waiting};
use kernel::workspace::Workspace;

use crate::sessions::attention::{self, Attention, MissionAttention};
use crate::{chat, pages, panel, sessions, waiting};

pub(super) enum What {
    Entry(Box<Entry>),
    Stuck(Attention),
}

pub(super) struct Need {
    pub(super) key: String,
    /// The mission it is about.
    pub(super) of: Option<(ScopeId, String)>,
    pub(super) what: What,
}

/// The current workspace first, a mission's needs together.
pub(super) fn needs(cx: &App) -> Vec<Need> {
    let entries = Waiting::get(cx).entries().map(|entry| Need {
        key: waiting::key(entry),
        of: waiting::owner(entry, cx).map(|(ws, id)| {
            let scope = entry.scope.clone();
            (scope.unwrap_or_else(|| ScopeId::local(ws)), id)
        }),
        what: What::Entry(Box::new(entry.clone())),
    });
    // A plan that waits for a limit goes on by itself.
    let sleeps = |a: &MissionAttention| matches!(&a.item, Attention::Plan(p) if matches!(p.state, StepState::Sleeping(_)));
    let stuck = attention::pending(cx).into_iter().filter(|a| !sleeps(a));
    let stuck = stuck.map(|a| Need {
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
        1 => "1 mission needs you".into(),
        n => format!("{n} missions need you"),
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
    /// Shows it where it waits.
    pub(super) fn open(&self, window: &mut Window, cx: &mut App) {
        match &self.what {
            What::Entry(entry) => waiting::open(entry, cx),
            What::Stuck(Attention::Failed(chat)) => chat::show_chat(chat, cx),
            What::Stuck(Attention::Plan(plan)) => {
                let Some((scope, id)) = &self.of else { return };
                match lead(scope, &plan.conductor, cx) {
                    Some(chat) => chat::show_chat(&chat, cx),
                    None if Workspace::get(cx).scope().id() == scope => {
                        sessions::resume(id, window, cx);
                    }
                    None => {
                        let gone = "The mission's machine cannot be reached";
                        kernel::activity::say(gone, true, cx);
                    }
                }
            }
            What::Stuck(Attention::Task(_)) => {
                let Some((scope, id)) = &self.of else { return };
                if Workspace::get(cx).scope().id() == scope {
                    sessions::resume(id, window, cx);
                    sessions::open_mission(window, cx);
                }
            }
            What::Stuck(Attention::Council(council)) => {
                let Some((scope, id)) = &self.of else { return };
                if Workspace::get(cx).scope().id() != scope {
                    let gone = "The mission's machine cannot be reached";
                    kernel::activity::say(gone, true, cx);
                    return;
                }
                let c = council.read(cx);
                let doc = Doc::Council {
                    repo: c.repo.clone(),
                    task: c.task.clone(),
                    round: c.run.clone(),
                };
                sessions::resume(id, window, cx);
                panel::open_doc(doc, window, cx);
            }
        }
    }
}

/// The open chat that leads a plan.
pub(super) fn lead(
    scope: &ScopeId,
    conductor: &str,
    cx: &App,
) -> Option<gpui_kit::Entity<chat::Chat>> {
    kernel::chat::all(scope, cx)
        .find(|c| c.read(cx).shows(conductor, cx))
        .cloned()
}

pub(super) fn restart(chat: &gpui_kit::Entity<chat::Chat>, cx: &mut App) {
    if let Some(run) = chat.read(cx).current() {
        let entry = run.read(cx).entry_id().to_owned();
        chat::command(chat, ChatAction::Restart { entry }, cx);
    }
}

#[derive(Default)]
struct Last(String);

impl Global for Last {}

/// Goes to the next thing that waits, wherever it is, and around.
pub(crate) fn next(window: &mut Window, cx: &mut App) {
    let needs = needs(cx);
    let last = &cx.default_global::<Last>().0;
    let after = needs.iter().position(|need| need.key == *last);
    let at = after.map_or(0, |at| (at + 1) % needs.len());
    let Some(need) = needs.get(at) else {
        return pages::open(pages::TODAY, window, cx);
    };
    cx.set_global(Last(need.key.clone()));
    need.open(window, cx);
}

pub(crate) fn count(cx: &App) -> usize {
    needs(cx).len()
}

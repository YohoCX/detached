//! A conductor's proposal to finish its session, queued for the Finish work form of the desktop
//! that has its workspace open. Showing the form on a remote client through a host is not done: a
//! host without a window answers the agent at once.

use detached_core::host::FinishAct;
use detached_core::sessions::finish::Summary;
use futures::channel::oneshot;
use gpui::{App, BorrowAppContext, Global, Subscription, WeakEntity};

use crate::session::{Session, State};

/// `Ok` once the owner starts Finish; an unsent drop means the owner declined or cancelled.
pub type Answer = Result<(), String>;

pub struct Proposal {
    pub workspace: String,
    pub session: String,
    pub summary: Summary,
    pub done: oneshot::Sender<Answer>,
    from: WeakEntity<Session>,
}

#[derive(Default)]
struct Queue(Vec<Proposal>);

impl Global for Queue {}

struct Watched;

impl Global for Watched {}

pub(crate) fn propose(
    cx: &mut App,
    from: WeakEntity<Session>,
    workspace: String,
    session: String,
    act: FinishAct,
) -> oneshot::Receiver<Answer> {
    let (done, answer) = oneshot::channel();
    if !cx.has_global::<Watched>() {
        _ = done.send(Err(NO_FORM.into()));
        return answer;
    }
    let summary = Summary {
        goal: act.goal,
        outcome: act.result,
        checks: act.checks,
        remaining: act.remaining,
    };
    cx.update_default_global(|queue: &mut Queue, _| {
        queue.0.push(Proposal {
            workspace,
            session,
            summary,
            done,
            from,
        })
    });
    answer
}

pub const NO_FORM: &str = "The Finish work form can only be shown in a session open on a desktop. \
    Report your summary and leave finishing to the owner.";

/// The queued proposals of `workspace`, or of all when it is `None`; those whose session ended are dropped.
pub fn take(cx: &mut App, workspace: Option<&str>) -> Vec<Proposal> {
    let Some(queue) = cx.try_global::<Queue>() else {
        return vec![];
    };
    let mine = |p: &Proposal| workspace.is_none_or(|w| p.workspace == w);
    let live: Vec<bool> = queue.0.iter().map(|p| alive(p, cx)).collect();
    if !queue.0.iter().zip(&live).any(|(p, live)| mine(p) || !live) {
        return vec![];
    }
    cx.update_default_global(|queue: &mut Queue, _| {
        let all = std::mem::take(&mut queue.0);
        let (taken, kept): (Vec<_>, Vec<_>) = all
            .into_iter()
            .zip(live)
            .filter(|(_, live)| *live)
            .map(|(p, _)| p)
            .partition(|p| mine(p));
        queue.0 = kept;
        taken
    })
}

fn alive(p: &Proposal, cx: &App) -> bool {
    p.from
        .upgrade()
        .is_some_and(|s| !matches!(s.read(cx).state, State::Ended(_)))
}

/// The app watches the queue; without it a proposal is refused at once.
pub fn observe(cx: &mut App, mut changed: impl FnMut(&mut App) + 'static) -> Subscription {
    cx.set_global(Watched);
    cx.observe_global::<Queue>(move |cx| changed(cx))
}

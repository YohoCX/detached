//! A chat's guard: it tells the asks that only the owner answers, and keeps the record of what the
//! mission made.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};

use detached_core::asks::{Act, Allowed, Danger, Guard, Record, Row};
use detached_core::backend::{self, Event, Events, Kind, Reply, Spec, Update};
use detached_core::host::{Act as HostAct, Op, ProcAct};
use futures::channel::oneshot;
use gpui::{App, Entity, Task};

use super::Session;
use crate::blocking;
use crate::host::Identity;

/// A named session's chats share one record; another chat keeps its own while it is open.
pub(super) fn guard(spec: &Spec, who: &Identity, cx: &App) -> Option<Arc<Guard>> {
    if spec.kind != Kind::Chat {
        return None;
    }
    let core = crate::core(cx).clone();
    let (made, mark) = match &who.workset {
        Some((ws, id)) => (
            Record::of(&core, ws, id).unwrap_or_default(),
            format!("{ws}/{id}"),
        ),
        None => (Record::default(), backend::random()),
    };
    Some(Arc::new(Guard::new(core, made, mark)))
}

/// Passes a session's stream through its guard; asks are read on threads that may block, and go on
/// in the order they came.
pub(super) fn guarded(spec: &Spec, events: Events) -> Events {
    let Some(guard) = spec.guard.clone() else {
        return events;
    };
    let dir = PathBuf::from(&spec.repo);
    let events = Arc::new(Mutex::new(events));
    let send = |events: &Mutex<Events>, e| {
        events.lock().unwrap_or_else(PoisonError::into_inner)(e);
    };
    let mut last: Option<JoinHandle<()>> = None;
    Box::new(move |e| match e {
        Event::Ask(mut ask, reply) => {
            let (guard, dir, events) = (guard.clone(), dir.clone(), events.clone());
            let before = last.take();
            last = Some(thread::spawn(move || {
                let input = (ask.tool.input.as_ref())
                    .filter(|_| ask.danger.is_none() && ask.questions.is_empty());
                let act = input.map(|i| Act::read(i, &dir));
                if let Some(why) = act.as_ref().and_then(|act| guard.refuses(act)) {
                    _ = before.map(JoinHandle::join);
                    return reply.send(backend::Answer::Refuse(why));
                }
                let danger = act.and_then(|act| guard.check(&ask.tool.id, &act));
                if let Some(danger) = danger {
                    *ask = backend::Ask::of(ask.tool, danger);
                }
                _ = before.map(JoinHandle::join);
                send(&events, Event::Ask(ask, reply));
            }));
        }
        e => {
            if matches!(
                e,
                Event::Ended(..) | Event::Closed | Event::Exited(_) | Event::AskGone(_)
            ) {
                // Keep terminal and cancel events behind any ask check still running.
                _ = last.take().map(JoinHandle::join);
            } else if let Event::Update(Update::Tool(tool)) = &e {
                note(&guard, &dir, tool);
            }
            send(&events, e);
        }
    })
}

/// Follows a tool call for what it makes.
fn note(guard: &Guard, dir: &std::path::Path, tool: &backend::Tool) {
    match tool.status.as_deref() {
        Some("completed") => guard.ended(&tool.id, true),
        Some("failed") => guard.ended(&tool.id, false),
        Some("denied") => guard.denied(&tool.id),
        _ => {
            if let Some(input) = tool.input.as_ref().filter(|_| !guard.knows(&tool.id)) {
                guard.begin(&tool.id, &Act::read(input, dir));
            }
        }
    }
}

/// Saves what an `Always` allowed.
pub(super) fn allow(allowed: Allowed, cx: &mut App) {
    let core = crate::core(cx).clone();
    let saved = blocking::run(cx, move || detached_core::asks::allow(&core, allowed));
    crate::spawn(cx, async move |cx| {
        if let Err(e) = saved.await {
            cx.update(|cx| crate::activity::say(e.to_string(), true, cx));
        }
    })
    .detach();
}

/// An agent's act on a defined process; stopping one that its mission did not start asks first.
pub(super) fn process_act(
    cx: &mut App,
    me: Entity<Session>,
    who: Identity,
    mut act: ProcAct,
) -> Task<Result<String, String>> {
    let (scope, defaults, at, guard) = {
        let s = me.read(cx);
        let guard = s.spec.guard.clone();
        (s.workspace.clone(), s.repos(cx), s.turn_at(), guard)
    };
    let repo = who.resolve_repo(&scope, Some(&defaults), act.repo.as_deref(), cx);
    let running = repo.ok().and_then(|repo| {
        let mut all = crate::proc::running_local(cx).into_iter();
        Some(all.find(|r| r.repo == repo.path && r.name == act.name)?.pid)
    });
    let stops = running.filter(|_| act.op != Op::Start).zip(guard.clone());
    let own = stops.map(|(pid, guard)| blocking::run(cx, move || guard.owns(pid)));
    crate::spawn_or(
        cx,
        || Err(crate::app_closed().to_string()),
        async move |cx| {
            if let Some(own) = own
                && !own.await
            {
                let why = "This mission did not start it, and others may use it";
                let danger = Danger::new(Row::Foreign, "stop programs it did not start", why);
                let tool = backend::Tool {
                    id: backend::random(),
                    kind: Some("proc".into()),
                    title: Some(format!("Stop the process {}", act.name)),
                    input: Some(serde_json::json!(act)),
                    ..Default::default()
                };
                let (said, answer) = oneshot::channel();
                let reply = Reply::new(move |a| _ = said.send(a));
                cx.update(|cx| me.update(cx, |s, cx| s.ask_owner(tool, danger, reply, cx)));
                match answer.await {
                    Ok(backend::Answer::Allow) if cx.update(|cx| me.read(cx).same_turn(at)) => {}
                    Ok(backend::Answer::Reject) => return Err("Declined by the user.".into()),
                    _ => return Err("The turn ended before the process was stopped.".into()),
                }
            }
            let done =
                cx.update(|cx| crate::proc::act_in(cx, &scope, &who, Some(&defaults), &mut act));
            let said = done.await.map_err(|e| e.to_string())?;
            cx.update(|cx| {
                let started = crate::proc::running_local(cx)
                    .into_iter()
                    .find(|r| act.repo.as_ref() == Some(&r.repo) && r.name == act.name);
                if let (Some(run), Some(guard)) = (started, guard)
                    && act.op != Op::Stop
                {
                    blocking::run(cx, move || guard.started(run.pid)).detach();
                }
                me.update(cx, |s, cx| s.acted(HostAct::Proc(act), cx));
            });
            Ok(said)
        },
    )
}

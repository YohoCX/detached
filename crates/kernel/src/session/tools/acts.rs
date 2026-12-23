//! What each call of an agent does, answered on the main thread.

use std::path::Path;
use std::sync::mpsc::Sender;

use detached_core::error::Error;
use detached_core::host::{Act, Call, FinishAct, GateAct};
use detached_core::processes::gate;
use detached_core::sessions;
use gpui::{App, Entity, Task, WeakEntity};
use serde_json::{Value, json};

use super::super::{
    Job, Session, State, guard, mission, plan, plan_loop, retitle, work, worker_asks,
};
use crate::activity::{Notice, ToastSignal};
use crate::blocking;
use crate::calls::ScopeId;
use crate::host::Identity;
use crate::inbox;
use crate::workspace::Workspace;

const GONE: &str = "The session is gone.";
const MISSION_ONLY: &str = "Only a mission can do that.";

pub(super) type Said = Sender<Result<Value, String>>;

/// The job of a call `who` may make; `said` hears its answer.
pub(super) fn job(
    who: Identity,
    me: WeakEntity<Session>,
    call: Call,
    said: Said,
) -> Result<Job, String> {
    let act = match call {
        Call::Read(query) => return Ok(read(who, me, query, said)),
        Call::Act(Act::Assemble(act)) => {
            let can = who.can.contains(&"assemble");
            let (ws, id) = who
                .workset
                .filter(|_| can)
                .ok_or("Only a named session's chat can assemble it.")?;
            return Ok(run(me, said, move |cx, me| {
                crate::workset::assembly::start(cx, me, ws, id, act)
            }));
        }
        Call::Act(act) => act,
    };
    who.may(&act)?;
    Ok(match act {
        Act::Proc(p) => run(me, said, move |cx, me| {
            if super::role(&who) == super::tools::Role::Step && !me.read(cx).step_active() {
                return Task::ready(Err("The plan step is no longer running.".into()));
            }
            let done = guard::process_act(cx, me, who, p);
            cx.spawn(async move |_| done.await.map(Into::into))
        }),
        Act::Define(d) => run(me, said, move |cx, me| {
            let done = crate::proc::define(cx, &who, me, d);
            cx.spawn(async move |_| done.await.map(Into::into))
        }),
        Act::Forge(act) => run(me, said, move |cx, me| {
            crate::forge::act(cx, &who, me, *act)
        }),
        Act::Gate(check) => run(me, said, move |cx, me| run_gate(who, me, check, cx)),
        Act::Council(c) => run(me, said, move |cx, me| {
            crate::council::launch::start(cx, me, *c)
        }),
        Act::Work(act) => run(me, said, move |cx, me| work::start(cx, me, act)),
        Act::Answer(act) => run(me, said, move |cx, me| {
            Task::ready(worker_asks::answer(cx, &me, act))
        }),
        Act::Loop(plan) => run(me, said, move |cx, me| plan_loop::start(cx, me, plan)),
        Act::ResumeLoop(act) => run(me, said, move |cx, me| plan_loop::resume(cx, me, act)),
        Act::StopLoop(act) => run(me, said, move |cx, me| plan_loop::stop_plan(cx, me, act)),
        Act::ReportStep(report) => run(me, said, move |cx, me| {
            Task::ready(me.update(cx, |s, cx| plan_loop::report(s, cx, report)))
        }),
        Act::AskLead(ask) => run(me, said, move |cx, me| {
            Task::ready(me.update(cx, |s, cx| plan::ask_lead(s, cx, ask)))
        }),
        Act::Mission(proposal) => run(me, said, move |cx, me| mission::propose(cx, me, proposal)),
        Act::Finish(act) => {
            let set = who.workset.ok_or(MISSION_ONLY)?;
            finish(set, me, act, said)
        }
        Act::FinishSession(act) => {
            let (ws, id) = who
                .workset
                .ok_or("Only a named session's chat can finish the session.")?;
            run(me, said, move |cx, me| {
                crate::finish::finish_session(cx, me, ws, id, act)
            })
        }
        Act::Jira(act) => run(me, said, move |cx, me| crate::jira::act(cx, me, act, true)),
        Act::Tracker(act) => run(me, said, move |cx, me| crate::jira::act(cx, me, act, false)),
        act @ (Act::Track(_) | Act::Name(_)) => {
            let set = who.workset.ok_or(MISSION_ONLY)?;
            run(me, said, move |cx, me| conduct(set, me, act, cx))
        }
        act @ (Act::Send(_) | Act::Watch(_) | Act::Title(_)) => {
            run(me, said, move |cx, me| message(who, me, act, cx))
        }
        act => Box::new(move |cx| {
            me.update(cx, |s, cx| s.acted(act, cx)).ok();
            _ = said.send(Ok("Recorded.".into()));
        }),
    })
}

/// A job for the session that called, which hears what `act` comes to.
fn run(
    me: WeakEntity<Session>,
    said: Said,
    act: impl FnOnce(&mut App, Entity<Session>) -> Task<Result<Value, String>> + Send + 'static,
) -> Job {
    Box::new(move |cx| {
        let Some(me) = me.upgrade() else {
            _ = said.send(Err(GONE.into()));
            return;
        };
        let done = act(cx, me);
        cx.spawn(async move |_| _ = said.send(done.await)).detach();
    })
}

fn read(who: Identity, me: WeakEntity<Session>, query: String, said: Said) -> Job {
    Box::new(move |cx| {
        let read = match me.upgrade() {
            Some(session) => {
                let s = session.read(cx);
                let scope = s.workspace.clone();
                let who = Identity {
                    session: s.id.clone(),
                    repo: match s.repos(cx).as_slice() {
                        [sole] => Some(sole.clone()),
                        _ => None,
                    },
                    ..who
                };
                crate::host::query_in(cx, scope, &who, &query)
            }
            None => crate::host::query(cx, &who, &query),
        };
        cx.spawn(async move |_| _ = said.send(read.await.map_err(|e| e.to_string())))
            .detach();
    })
}

fn run_gate(
    who: Identity,
    me: Entity<Session>,
    mut check: GateAct,
    cx: &mut App,
) -> Task<Result<Value, String>> {
    if who.subject.is_some() {
        return Task::ready(Err("This session cannot gate.".into()));
    }
    let s = me.read(cx);
    let (scope, defaults) = (s.workspace.clone(), s.repos(cx));
    let ready = s.state == State::Running && !s.cancelled && s.gate_op.is_none();
    let repo = match who.resolve_repo(&scope, Some(&defaults), check.repo.as_deref(), cx) {
        Ok(r) if r.read_only => {
            let why = format!("{} is a read-only knowledge base repository.", r.name);
            return Task::ready(Err(why));
        }
        Ok(r) => r.path,
        Err(e) => return Task::ready(Err(e)),
    };
    if !ready {
        return Task::ready(Err("The session cannot start a check right now.".into()));
    }
    check.repo = Some(repo.clone());
    let op = blocking::QueryId::new(cx);
    let id = op.id;
    me.update(cx, |s, _| s.gate_op = Some(op));
    let (core, run_repo) = (crate::core(cx).clone(), repo.clone());
    let done = blocking::run(cx, move || gate::run(&core, Path::new(&run_repo), id));
    let me = me.downgrade();
    crate::spawn_or(cx, closed, async move |cx| {
        let done = done.await;
        cx.update(|cx| crate::invalidate::checked(cx, &scope, &repo));
        me.update(cx, |s, cx| {
            s.gate_op = None;
            if done.is_ok() && !s.cancelled {
                s.acted(Act::Gate(check), cx);
            }
        })
        .ok();
        let r = done.map_err(|e| e.to_string())?;
        let (path, log) = (json!(repo), json!(r.log_id));
        Ok(json!({
            "passed": r.exit_code == Some(0),
            "exitCode": r.exit_code,
            "summary": r.summary,
            "logPath": r.log_path.display().to_string(),
            "logQuery": format!(
                "{{ repo(path: {path}) {{ gateLog(id: {log}) {{ text nextOffset }} }} }}"
            ),
        }))
    })
}

fn finish((ws, id): (String, String), me: WeakEntity<Session>, act: FinishAct, said: Said) -> Job {
    Box::new(move |cx| {
        if Workspace::get(cx).id() != Some(ws.as_str()) {
            let text = "Waiting for the owner to finish this session when its workspace is open.";
            me.update(cx, |s, _| s.note(text.into())).ok();
            let notice = Notice {
                signal: Some(ToastSignal::Wait),
                title: "A session wants to finish".into(),
                body: Some(text.into()),
                ..Notice::default()
            };
            crate::activity::notify(notice, cx);
        }
        let answer = crate::finish::propose(cx, me, ws, id, act);
        cx.spawn(async move |_| {
            _ = said.send(match answer.await {
                Ok(Ok(())) => Ok(json!("finished")),
                Ok(Err(why)) => Err(why),
                Err(_) => {
                    Err("The owner declined or cancelled; the session is not finished.".into())
                }
            });
        })
        .detach();
    })
}

/// A lead's change to its list or the mission's name.
fn conduct(
    (ws, id): (String, String),
    me: Entity<Session>,
    act: Act,
    cx: &mut App,
) -> Task<Result<Value, String>> {
    let read = matches!(&act, Act::Track(e) if e.is_read());
    let weak = me.downgrade();
    let done = match &act {
        Act::Track(edit) => {
            let done = plan::track(cx, me, (ws, id), edit.clone());
            cx.spawn(async move |_| done.await.map(|t| json!(t)))
        }
        Act::Name(n) => {
            let (core, name) = (crate::core(cx).clone(), n.name.clone());
            let scope = ScopeId::local(ws.clone());
            let done = blocking::run(cx, move || sessions::name_mission(&core, &ws, &id, &name));
            crate::spawn_or(
                cx,
                || Err(crate::app_closed()),
                async move |cx| {
                    let name = done.await?;
                    cx.update(|cx| crate::workset::publish(&scope, None, cx));
                    Ok(json!(name))
                },
            )
        }
        _ => unreachable!("a lead's act"),
    };
    crate::spawn_or(cx, closed, async move |cx| {
        let done = done.await;
        if done.is_ok() && !read {
            weak.update(cx, |s, cx| s.acted(act, cx)).ok();
        }
        done.map_err(|e| e.to_string())
    })
}

fn message(
    who: Identity,
    me: Entity<Session>,
    mut act: Act,
    cx: &mut App,
) -> Task<Result<Value, String>> {
    let s = me.read(cx);
    let (scope, defaults) = (s.workspace.clone(), s.repos(cx));
    let Some(id) = s.id.clone() else {
        return Task::ready(Err(GONE.into()));
    };
    let done: Task<Result<String, Error>> = match &mut act {
        Act::Send(m) => inbox::send(cx, &id, m),
        Act::Watch(w) => Task::ready(inbox::watch_in(cx, &id, &scope, &who, Some(&defaults), w)),
        Act::Title(t) => retitle(id, t.title.clone(), cx),
        _ => unreachable!("a message, a watch or a title"),
    };
    let me = me.downgrade();
    crate::spawn_or(cx, closed, async move |cx| {
        let done = done.await;
        if done.is_ok() {
            me.update(cx, |s, cx| s.acted(act, cx)).ok();
        }
        done.map(Value::String).map_err(|e| e.to_string())
    })
}

fn closed<T>() -> Result<T, String> {
    Err(super::CLOSED.into())
}

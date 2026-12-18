//! An agent's call to start a Council: the person's setting says whether it asks first. The call
//! waits for the answer; a run on the same head, mode, depth and lenses is reused, and the result
//! goes to the asker's inbox when the run ends.

use std::path::Path;
use std::time::Duration;

use detached_core::adapters::{self, CLAUDE, CODEX, Config, CouncilStart};
use detached_core::backend::{self, Tool};
use detached_core::council::mode::Depth;
use detached_core::council::record::{End, Gate, Of, State, Status as RecStatus, Subject};
use detached_core::council::run::{self, Ask, Over, Start};
use detached_core::council::track;
use detached_core::host::CouncilAct;
use futures::channel::oneshot;
use gpui::{App, Entity, Task};
use serde_json::{Value, json};

use super::live::{self, Phase, Status as LiveStatus};
use crate::activity::Activity;
use crate::blocking::{self, FRAME};
use crate::doc::Doc;
use crate::resource::Interest;
use crate::session::Session;
use crate::settings::Settings;
use crate::workspace::Workspace;

/// The `kind` of the ask's tool, for the chat to draw as a Council's card.
pub const KIND: &str = "council";
const WAIT: Duration = Duration::from_secs(10);
const NEVER: &str = "The user does not let agents start a Council (Settings > Agents).";
const CANCELLED: &str = "Cancelled: the turn ended or was stopped before the Council started.";
const UNACCEPTED: &str =
    "The subject's agent settings are not accepted; ask the user to accept them in Council.";

fn config(cx: &App) -> Config {
    Settings::get(cx).block(adapters::BLOCK).unwrap_or_default()
}

/// The subject in full, for the card.
fn subject(s: &Start) -> String {
    match &s.over {
        Over::Branch => format!("Branch `{}` against `{}`", s.branch, s.base),
        Over::Mr(n) => format!("MR !{n}"),
        Over::Issue(n) => format!("Issue #{n}"),
        Over::Document(path) => format!("Document `{path}`"),
        Over::Question(q) => format!("Question: {q}"),
    }
}

struct Want<'a> {
    start: &'a Start,
    subject: &'a Subject,
    seats: &'a [String],
}

fn same_of(a: &Of, b: &Of) -> bool {
    match (a, b) {
        (Of::Branch, Of::Branch) => true,
        (Of::Mr { number: a, .. }, Of::Mr { number: b, .. }) => a == b,
        (Of::Issue { number: a, .. }, Of::Issue { number: b, .. }) => a == b,
        (Of::Document { path: a }, Of::Document { path: b }) => a == b,
        (Of::Question { text: a }, Of::Question { text: b }) => a == b,
        _ => false,
    }
}

fn degraded(st: &State) -> bool {
    st.participants
        .iter()
        .any(|p| p.status == RecStatus::Degraded)
}

fn healthy_done(st: &State) -> bool {
    matches!(
        st.ended,
        Some(End::Done {
            gate: None | Some(Gate::Ship | Gate::Block)
        })
    ) && !degraded(st)
}

fn same(
    w: &Want<'_>,
    mode: &str,
    depth: Depth,
    seats: &[String],
    ask: Option<&Ask>,
    subject: &Subject,
) -> bool {
    w.start.mode == mode
        && w.start.depth == depth
        && w.seats == seats
        && w.start.ask.as_ref() == ask
        && w.subject.base_sha == subject.base_sha
        && w.subject.head_sha == subject.head_sha
        && same_of(&w.subject.of, &subject.of)
}

/// Newest healthy live run matching `w`, attaching `asker` and wake when still running; errors on
/// a matching run paused for the owner so retries do not spawn a duplicate.
fn reuse_live(
    cx: &mut App,
    w: &Want<'_>,
    task: &str,
    asker: Option<&String>,
) -> Result<Option<(String, Option<String>)>, String> {
    let Some(p) = live::owners(cx)
        .iter()
        .rev()
        .find(|p| {
            let p = p.read(cx);
            if p.is_cancelled() || p.repo != w.start.repo || p.task != task {
                return false;
            }
            let paused = p.paused_for_owner()
                && matches!(p.phase, Phase::Preparing | Phase::Running)
                && p.state.ended.is_none();
            let healthy = !paused
                && !degraded(&p.state)
                && !p.live.iter().any(|l| l.status == LiveStatus::Degraded)
                && match p.phase {
                    Phase::Ended => healthy_done(&p.state),
                    Phase::Preparing | Phase::Running => p.state.ended.is_none(),
                    Phase::Ending | Phase::Failed(_) => false,
                };
            if !paused && !healthy {
                return false;
            }
            let (subject, seats) = match &p.state.started {
                Some(x) => (
                    &x.subject,
                    x.seats.iter().map(|s| s.role.clone()).collect::<Vec<_>>(),
                ),
                None => match &p.preview {
                    Some(sub) => (sub, p.seats.clone()),
                    None => return false,
                },
            };
            same(
                w,
                &p.start.mode,
                p.start.depth,
                &seats,
                p.start.ask.as_ref(),
                subject,
            )
        })
        .cloned()
    else {
        return Ok(None);
    };
    if p.read(cx).paused_for_owner() {
        let p = p.read(cx);
        let reason = p.state.paused.as_deref().unwrap_or("");
        return Err(format!(
            "Council {} is paused, waiting for owner to resume ({reason}).",
            p.run
        ));
    }
    let ended = p.read(cx).phase == Phase::Ended;
    if let Some(a) = asker {
        p.update(cx, |p, cx| p.add_asker(a.clone(), cx));
        if !ended {
            crate::inbox::set_wake(cx, a, true);
        }
    }
    let p = p.read(cx);
    let summary = ended.then(|| live::summary(&p.run, &p.title(), &p.state, None, true));
    Ok(Some((p.run.clone(), summary)))
}

fn reused_reply(s: &Start, id: String, result: Option<String>, is_live: bool) -> Value {
    let alike = format!("Same head, mode, depth and lenses as run {id}");
    let next = match (&result, is_live) {
        (Some(_), true) => format!(
            "{alike}, which ended: its result is in `result`, with details in councils(run: \"{id}\")."
        ),
        (Some(_), false) => {
            format!("{alike}, which ended: `result` in this reply is the whole of it.")
        }
        (None, _) => format!(
            "{alike}, still running: its result arrives in your inbox when it ends, \
             with details in councils(run: \"{id}\"). Do not poll."
        ),
    };
    json!({"reused": true, "run": id, "repo": s.repo, "task": run::task_of(s),
        "result": result, "next": next})
}

pub fn start(cx: &mut App, me: Entity<Session>, act: CouncilAct) -> Task<Result<Value, String>> {
    if config(cx).council == CouncilStart::Never {
        return Task::ready(Err(NEVER.into()));
    }
    let (scope, repo, name, at) = {
        let s = me.read(cx);
        let scope = s.workspace().clone();
        let defaults = s.repos(cx);
        let r = match s
            .who
            .resolve_repo(&scope, Some(&defaults), act.repo.as_deref(), cx)
        {
            Ok(r) if r.read_only => {
                return Task::ready(Err(format!(
                    "{} is a read-only knowledge base repository.",
                    r.name
                )));
            }
            Ok(r) => r,
            Err(e) => return Task::ready(Err(e)),
        };
        (scope, r.path, r.name, s.turn_at())
    };
    let core = crate::core(cx).clone();
    let codex = {
        let c = config(cx);
        c.shows(&CODEX) && !c.shows(&CLAUDE)
    };
    let at_repo = repo.clone();
    let made = blocking::run(cx, move || {
        let s = run::start_of(&core, &act, &at_repo)?;
        let seats = run::seats(&core, &s)?;
        Ok::<_, detached_core::error::Error>((s, seats))
    });
    let rounds = super::rounds_in(
        cx,
        crate::calls::Scope::local(scope.workspace.clone()),
        &repo,
        false,
    );
    let rounds = Interest::new(rounds, cx);
    let check = {
        let me = me.clone();
        move |cx: &mut App| match (me.read(cx).same_turn(at), config(cx).council) {
            (false, _) => Err(CANCELLED.to_string()),
            (_, CouncilStart::Never) => Err(NEVER.to_string()),
            (_, c) => Ok(c),
        }
    };
    crate::spawn_or(
        cx,
        || Err(CANCELLED.into()),
        async move |cx| {
            let (mut s, seats) = made.await.map_err(|e| e.to_string())?;
            s.codex = codex;
            let pv = cx.update(|cx| live::preview_in(scope.clone(), s.clone(), cx));
            let pv = pv.await.map_err(|e| e.to_string())?;
            s.head = Some(pv.subject.head_sha.clone());
            let task = run::task_of(&s);
            if let Some((id, result)) = cx.update(|cx| {
                check(cx)?;
                let sid = me.read(cx).id.clone();
                let want = Want {
                    start: &s,
                    subject: &pv.subject,
                    seats: &seats,
                };
                reuse_live(cx, &want, &task, sid.as_ref())
            })? {
                return Ok(reused_reply(&s, id, result, true));
            }
            let (repo_path, task_key) = (s.repo.clone(), task.clone());
            let recorded = cx.update(|cx| {
                let core = crate::core(cx).clone();
                blocking::run(cx, move || {
                    track::rounds(&core, Path::new(&repo_path), &task_key)
                })
            });
            if let Ok(recorded) = recorded.await {
                let want = Want {
                    start: &s,
                    subject: &pv.subject,
                    seats: &seats,
                };
                if let Some((run, st)) = recorded.iter().rev().find(|(_, st)| {
                    healthy_done(st)
                        && st.started.as_ref().is_some_and(|x| {
                            let got: Vec<String> = x.seats.iter().map(|s| s.role.clone()).collect();
                            same(&want, &x.mode, x.depth, &got, x.ask.as_ref(), &x.subject)
                        })
                }) {
                    cx.update(&check)?;
                    let result = live::summary(run, &live::title(&s), st, None, false);
                    return Ok(reused_reply(&s, run.clone(), Some(result), false));
                }
            }
            let unaccepted = !pv.accepted && !pv.items.is_empty();
            let blocked = unaccepted && pv.trust.trusted;
            if cx.update(&check)? == CouncilStart::Ask || blocked {
                let until = cx.background_executor().now() + WAIT;
                while !cx.update(|cx| rounds.loaded(cx).is_some())
                    && cx.background_executor().now() < until
                {
                    cx.background_executor().timer(FRAME).await;
                }
                let estimate = cx.update(|cx| {
                    let r = rounds.read(cx).value.as_ref();
                    r.and_then(|r| r.estimate(&s.mode))
                });
                let tool = Tool {
                    id: KIND.into(),
                    kind: Some(KIND.into()),
                    title: Some(live::title(&s)),
                    input: Some(
                        json!({"repo": name, "subject": subject(&s), "budget": s.budget,
                    "estimate": estimate, "trusted": pv.trust.trusted, "why": pv.trust.why,
                    "unaccepted": unaccepted, "blocked": blocked}),
                    ),
                    ..Default::default()
                };
                let (said, answer) = oneshot::channel();
                let reply = backend::Reply::new(move |a| _ = said.send(a));
                let always = (!blocked)
                    .then(|| "agents to start a Council without asking (Settings › Agents)".into());
                cx.update(|cx| {
                    me.update(cx, |m, cx| match blocked {
                        true => m.ask_user(tool, always, reply, cx),
                        false => m.ask_action(tool, always, reply, cx),
                    })
                });
                match answer.await {
                    Ok(backend::Answer::Allow) if blocked => return Err(UNACCEPTED.into()),
                    Ok(backend::Answer::Allow) => {}
                    Ok(backend::Answer::Reject) if blocked => return Err(UNACCEPTED.into()),
                    Ok(backend::Answer::Reject) => return Err("Declined by the user.".into()),
                    _ => return Err("The turn ended before the user answered.".into()),
                }
            }
            cx.update(|cx| {
            check(cx)?;
            let sid = me.read(cx).id.clone();
            let want = Want {
                start: &s,
                subject: &pv.subject,
                seats: &seats,
            };
            if let Some((id, result)) = reuse_live(cx, &want, &task, sid.as_ref())? {
                return Ok(reused_reply(&s, id, result, true));
            }
            let p = live::start_in(scope.clone(), s, cx);
            p.update(cx, |p, cx| {
                p.preview = Some(pv.subject);
                p.seats = seats;
                if let Some(a) = &sid {
                    p.add_asker(a.clone(), cx);
                }
            });
            let (repo, task, run) = {
                let p = p.read(cx);
                (p.repo.clone(), p.task.clone(), p.run.clone())
            };
            let title = p.read(cx).title();
            if let Some(a) = &sid {
                crate::inbox::set_wake(cx, a, true);
            }
            let asker = me.read(cx).spec.repo.clone();
            let w = Workspace::global(cx);
            if w.read(cx).scope().id() == &scope
                && matches!(w.read(cx).shown(), Some(Doc::Chat { repo, .. }) if *repo == asker)
            {
                let doc = Doc::Council {
                    repo: repo.clone(),
                    task: task.clone(),
                    round: run.clone(),
                };
                w.update(cx, |w, cx| w.show(doc, cx));
            } else {
                let said = format!("Council started: {title}");
                Activity::global(cx).update(cx, |a, cx| a.say(said, false, cx));
            }
            Ok(json!({"started": title, "repo": repo, "task": task, "run": run,
                "next": "Its result arrives in your inbox when the run ends. Do not poll `councils`."}))
        })
        },
    )
}

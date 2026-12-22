use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Duration;

use detached_core::backend;
use detached_core::error::Error;
use detached_core::host::{self as tools, Act, Call};
use detached_core::plugins::{Plugin, PluginFilter, Scope as PluginScope};
use detached_core::processes::gate;
use detached_core::sessions;
use detached_core::state::{AppState, Cancel};
use futures::channel::mpsc;
use gpui::{App, Task, WeakEntity};

use super::{Job, Session, State, mission, plan, plan_loop, retitle, work, worker_asks};
use crate::activity::{Level, Notice, ToastSignal};
use crate::blocking;
use crate::calls::ScopeId;
use crate::host::Identity;
use crate::inbox;
use crate::workspace::Workspace;

type PluginKey = (PluginScope, String, String);

#[derive(Default)]
pub(super) struct WarmState {
    warming: HashSet<PluginKey>,
    failed: HashSet<PluginKey>,
    closed: Cancel,
}

pub(super) struct SessionPlugins {
    pub(super) core: Arc<AppState>,
    pub(super) workspace: Option<String>,
    pub(super) filter: Arc<RwLock<PluginFilter>>,
    pub(super) cancel: Arc<Mutex<Cancel>>,
    pub(super) me: WeakEntity<Session>,
    pub(super) tx: mpsc::UnboundedSender<Job>,
    pub(super) warm: Arc<Mutex<WarmState>>,
}

impl Drop for SessionPlugins {
    fn drop(&mut self) {
        self.warm
            .lock()
            .unwrap()
            .closed
            .store(true, Ordering::SeqCst);
    }
}

impl SessionPlugins {
    fn active_plugins(&self) -> Vec<Plugin> {
        let Ok(all) = detached_core::plugins::list(&self.core, self.workspace.as_deref()) else {
            return vec![];
        };
        let filter = self.filter.read().unwrap().clone();
        let active: Vec<_> = all
            .into_iter()
            .filter(|p| {
                !p.shadowed
                    && p.state == detached_core::plugins::State::On
                    && p.manifest.mcp.is_some()
                    && filter.allows(&p.manifest.id)
            })
            .collect();
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for p in &active {
            *counts.entry(p.mcp_prefix()).or_default() += 1;
        }
        let dupes: HashSet<String> = counts
            .into_iter()
            .filter(|(_, n)| *n > 1)
            .map(|(prefix, _)| prefix.to_owned())
            .collect();
        active
            .into_iter()
            .filter(|p| !dupes.contains(p.mcp_prefix()))
            .collect()
    }

    fn list_with(&self, spawn: bool) -> Vec<tools::PluginTool> {
        let cancel = self.cancel.lock().unwrap().clone();
        let mut out = Vec::new();
        for p in &self.active_plugins() {
            let Some(mcp) = &p.manifest.mcp else {
                continue;
            };
            let listed = if spawn {
                detached_core::plugins::mcp::list_tools(&self.core, p, &cancel).ok()
            } else {
                detached_core::plugins::mcp::cached_tools(&self.core, p)
            };
            if let Some(listed) = listed {
                for tool in listed {
                    out.push(tools::PluginTool {
                        plugin: p.manifest.id.clone(),
                        prefix: p.mcp_prefix().to_owned(),
                        exposure: mcp.exposure,
                        tool,
                    });
                }
            }
        }
        out
    }
}

impl tools::PluginHost for SessionPlugins {
    fn list(&self) -> Vec<tools::PluginTool> {
        self.list_with(true)
    }

    fn list_cached(&self) -> Vec<tools::PluginTool> {
        self.list_with(false)
    }

    fn warm(&self, on_change: Arc<dyn Fn() + Send + Sync>) {
        let state = self.warm.clone();
        let closed = state.lock().unwrap().closed.clone();
        if closed.load(Ordering::SeqCst) {
            return;
        }
        for p in self.active_plugins() {
            if detached_core::plugins::mcp::cached_tools(&self.core, &p).is_some() {
                continue;
            }
            let key = (p.scope.clone(), p.manifest.id.clone(), p.hash.clone());
            if !state.lock().unwrap().warming.insert(key.clone()) {
                continue;
            }
            let (core, closed, warm_state, warm_key, on_change, tx) = (
                self.core.clone(),
                closed.clone(),
                state.clone(),
                key.clone(),
                on_change.clone(),
                self.tx.clone(),
            );
            let spawned = thread::Builder::new()
                .name("plugin-mcp-warm".into())
                .spawn(move || {
                    let res = detached_core::plugins::mcp::list_tools(&core, &p, &closed);
                    let mut st = warm_state.lock().unwrap();
                    st.warming.remove(&warm_key);
                    match res {
                        Ok(tools) => {
                            st.failed.remove(&warm_key);
                            drop(st);
                            if !tools.is_empty() && !closed.load(Ordering::SeqCst) {
                                on_change();
                            }
                        }
                        Err(Error::Cancelled) => {}
                        Err(err) => {
                            let first = st.failed.insert(warm_key);
                            drop(st);
                            if first && !closed.load(Ordering::SeqCst) {
                                notify_plugin_error(&p, err.to_string(), &tx);
                            }
                        }
                    }
                });
            if spawned.is_err() {
                state.lock().unwrap().warming.remove(&key);
            }
        }
    }

    fn call(
        &self,
        prefix: &str,
        tool: &str,
        arguments: serde_json::Value,
    ) -> std::result::Result<serde_json::Value, String> {
        let all = detached_core::plugins::list(&self.core, self.workspace.as_deref())
            .map_err(|e| e.to_string())?;
        let filter = self.filter.read().unwrap().clone();
        let (mut on, rest): (Vec<_>, Vec<_>) = all
            .into_iter()
            .filter(|p| !p.shadowed && p.manifest.mcp.is_some() && p.mcp_prefix() == prefix)
            .partition(|p| {
                p.state == detached_core::plugins::State::On && filter.allows(&p.manifest.id)
            });
        let plugin = if on.len() > 1 {
            return Err(format!("Multiple plugins use MCP prefix {prefix}"));
        } else if let Some(p) = on.pop() {
            p
        } else if let Some(p) = rest
            .iter()
            .find(|p| p.state == detached_core::plugins::State::On)
        {
            return Err(format!(
                "Plugin {} is off for this session",
                p.manifest.name
            ));
        } else if let Some(p) = rest.into_iter().next() {
            p
        } else {
            return Err(format!("Plugin {prefix} is missing"));
        };
        plugin.require_on().map_err(|e| e.to_string())?;
        let cancel = self.cancel.lock().unwrap().clone();
        if cancel.load(Ordering::SeqCst) {
            return Err(Error::Cancelled.to_string());
        }
        let info = detached_core::plugins::mcp::tool_info(&self.core, &plugin, tool, &cancel)
            .map_err(|e| e.to_string())?;
        if info.always_confirm || !info.read_only {
            self.confirm(&plugin, tool, &arguments, info.always_confirm, &cancel)?;
        }
        detached_core::plugins::mcp::call_tool(&self.core, &plugin, tool, arguments, &cancel)
            .map_err(|e| e.to_string())
    }
}

impl SessionPlugins {
    fn confirm(
        &self,
        plugin: &detached_core::plugins::Plugin,
        tool: &str,
        arguments: &serde_json::Value,
        always_confirm: bool,
        cancel: &Cancel,
    ) -> std::result::Result<(), String> {
        if cancel.load(Ordering::SeqCst) {
            return Err(Error::Cancelled.to_string());
        }
        let plugin_name = if plugin.manifest.name.is_empty() {
            plugin.manifest.id.clone()
        } else {
            plugin.manifest.name.clone()
        };
        let card = backend::Tool {
            id: backend::random(),
            kind: Some("Plugin".into()),
            title: Some(format!("{plugin_name}: {tool}")),
            input: Some(arguments.clone()),
            ..Default::default()
        };
        let (said, answer) = std::sync::mpsc::channel();
        let me = self.me.clone();
        let job: Job = Box::new(move |cx| {
            let Some(session) = me.upgrade() else {
                _ = said.send(Err("The session is gone.".into()));
                return;
            };
            let reply = backend::Reply::new(move |a| _ = said.send(Ok(a)));
            session.update(cx, |s, cx| {
                if s.cancelled || matches!(s.state, State::Ended(_)) {
                    return;
                }
                if always_confirm {
                    s.ask_user(card, None, reply, cx);
                } else {
                    s.ask_action(card, None, reply, cx);
                }
            });
        });
        let gone = || "Detached closed before it answered".to_string();
        self.tx.unbounded_send(job).map_err(|_| gone())?;
        loop {
            match answer.recv_timeout(Duration::from_millis(50)) {
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    if cancel.load(Ordering::SeqCst) =>
                {
                    return Err(Error::Cancelled.to_string());
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) if backend::call_ended() => {
                    return Err("The agent exited before the call finished".into());
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => return Err("The confirmation request ended.".into()),
                Ok(Ok(backend::Answer::Allow)) => return Ok(()),
                Ok(Ok(backend::Answer::Reject)) => return Err("Declined by the user.".into()),
                Ok(Ok(_)) => return Err("The confirmation request ended.".into()),
                Ok(Err(e)) => return Err(e),
            }
        }
    }
}

fn notify_plugin_error(plugin: &Plugin, error: String, tx: &mpsc::UnboundedSender<Job>) {
    let name = if plugin.manifest.name.is_empty() {
        plugin.manifest.id.clone()
    } else {
        plugin.manifest.name.clone()
    };
    let job: Job = Box::new(move |cx| {
        crate::activity::notify(
            Notice {
                level: Level::Warn,
                signal: Some(ToastSignal::Fail),
                title: format!("{name}: plugin tools failed"),
                body: Some(error),
                ..Notice::default()
            },
            cx,
        );
    });
    let _ = tx.unbounded_send(job);
}

fn role(who: &Identity) -> tools::Role {
    if who.can.contains(&"report_step") {
        tools::Role::Step
    } else if who.subject.is_some() || who.council.is_some() {
        tools::Role::Participant
    } else if !who.can.contains(&"forge") {
        tools::Role::Worker
    } else if who.can.contains(&"mission") {
        tools::Role::Mission
    } else if who.can.contains(&"work") {
        tools::Role::Session
    } else {
        tools::Role::Chat
    }
}

/// The host's tools as `who`: each call is answered on the main thread.
pub(super) fn host_tools(
    who: Identity,
    me: WeakEntity<Session>,
    tx: mpsc::UnboundedSender<Job>,
    core: Option<Arc<AppState>>,
    plugin_host: Option<Arc<dyn tools::PluginHost>>,
) -> backend::Tools {
    let role = role(&who);
    let answer = move |call| {
        let (said, answer) = std::sync::mpsc::channel();
        let (mut who, me) = (who.clone(), me.clone());
        let repos = match (&core, &who.workset) {
            (Some(core), Some((ws, id))) => {
                Some(sessions::chat_repos(core, ws, id).map_err(|e| e.to_string())?)
            }
            _ => None,
        };
        if let Some(repos) = &repos {
            who.repos = Some(repos.clone());
        }
        let caller = me.clone();
        let job: Job = match call {
            Call::Read(q) => Box::new(move |cx| {
                let session = me.upgrade();
                let read = match session {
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
                        crate::host::query_in(cx, scope, &who, &q)
                    }
                    None => crate::host::query(cx, &who, &q),
                };
                cx.spawn(async move |_| _ = said.send(read.await.map_err(|e| e.to_string())))
                    .detach();
            }),
            Call::Act(Act::Proc(mut p)) => {
                who.may(&Act::Proc(p.clone()))?;
                Box::new(move |cx| {
                    let Some(session) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let (scope, defaults, active) = {
                        let s = session.read(cx);
                        (s.workspace.clone(), s.repos(cx), s.step_active())
                    };
                    if role == tools::Role::Step && !active {
                        _ = said.send(Err("The plan step is no longer running.".into()));
                        return;
                    }
                    let done = crate::proc::act_in(cx, &scope, &who, Some(&defaults), &mut p);
                    crate::spawn(cx, async move |cx| {
                        let done = done.await;
                        if done.is_ok() {
                            me.update(cx, |s, cx| s.acted(Act::Proc(p), cx)).ok();
                        }
                        _ = said.send(
                            done.map(serde_json::Value::String)
                                .map_err(|e| e.to_string()),
                        );
                    })
                    .detach();
                })
            }
            Call::Act(Act::Define(d)) => {
                who.may(&Act::Define(d.clone()))?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = crate::proc::define(cx, &who, me, d);
                    cx.spawn(async move |_| _ = said.send(done.await.map(Into::into)))
                        .detach();
                })
            }
            Call::Act(Act::Forge(act)) => {
                who.may(&Act::Forge(act.clone()))?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = crate::forge::act(cx, &who, me, *act);
                    cx.spawn(async move |_| _ = said.send(done.await)).detach();
                })
            }
            Call::Act(Act::Gate(mut check)) => {
                who.may(&Act::Gate(check.clone()))?;
                Box::new(move |cx| {
                    let Some(session) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let (scope, defaults, ready) = {
                        let s = session.read(cx);
                        (
                            s.workspace.clone(),
                            s.repos(cx),
                            s.state == State::Running && !s.cancelled && s.gate_op.is_none(),
                        )
                    };
                    if who.subject.is_some() {
                        _ = said.send(Err("This session cannot gate.".into()));
                        return;
                    }
                    let repo = match who.resolve_repo(
                        &scope,
                        Some(&defaults),
                        check.repo.as_deref(),
                        cx,
                    ) {
                        Ok(r) if r.read_only => {
                            _ = said.send(Err(format!(
                                "{} is a read-only knowledge base repository.",
                                r.name
                            )));
                            return;
                        }
                        Ok(r) => r.path,
                        Err(e) => {
                            _ = said.send(Err(e));
                            return;
                        }
                    };
                    if !ready {
                        _ = said.send(Err("The session cannot start a check right now.".into()));
                        return;
                    }
                    check.repo = Some(repo.clone());
                    let op = blocking::QueryId::new(cx);
                    let id = op.id;
                    session.update(cx, |s, _| s.gate_op = Some(op));
                    let (core, run_repo) = (crate::core(cx).clone(), repo.clone());
                    let done =
                        blocking::run(cx, move || gate::run(&core, Path::new(&run_repo), id));
                    crate::spawn(cx, async move |cx| {
                        let done = done.await;
                        cx.update(|cx| crate::invalidate::checked(cx, &scope, &repo));
                        me.update(cx, |s, cx| {
                            s.gate_op = None;
                            if done.is_ok() && !s.cancelled {
                                s.acted(Act::Gate(check), cx);
                            }
                        })
                        .ok();
                        let result = done.map(|r| {
                            let path = serde_json::json!(repo);
                            let log = serde_json::json!(r.log_id);
                            serde_json::json!({
                                "passed": r.exit_code == Some(0),
                                "exitCode": r.exit_code,
                                "summary": r.summary,
                                "logPath": r.log_path.display().to_string(),
                                "logQuery": format!(
                                    "{{ repo(path: {path}) {{ gateLog(id: {log}) {{ text nextOffset }} }} }}"
                                ),
                            })
                        });
                        _ = said.send(result.map_err(|e| e.to_string()));
                    })
                    .detach();
                })
            }
            Call::Act(Act::Council(c)) => {
                who.may(&Act::Council(c.clone()))?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = crate::council::launch::start(cx, me, *c);
                    cx.spawn(async move |_| _ = said.send(done.await)).detach();
                })
            }
            Call::Act(Act::Assemble(act)) => {
                let (ws, id) = who
                    .workset
                    .filter(|_| who.can.contains(&"assemble"))
                    .ok_or("Only a named session's chat can assemble it.")?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = crate::workset::assembly::start(cx, me, ws, id, act);
                    cx.spawn(async move |_| _ = said.send(done.await)).detach();
                })
            }
            Call::Act(Act::Work(act)) => {
                who.may(&Act::Work(act.clone()))?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = work::start(cx, me, act);
                    cx.spawn(async move |_| _ = said.send(done.await)).detach();
                })
            }
            Call::Act(Act::Answer(act)) => {
                who.may(&Act::Answer(act.clone()))?;
                Box::new(move |cx| {
                    let me = me.upgrade().ok_or("The session is gone.".to_string());
                    _ = said.send(me.and_then(|me| worker_asks::answer(cx, &me, act)));
                })
            }
            Call::Act(Act::Loop(plan)) => {
                who.may(&Act::Loop(plan.clone()))?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = plan_loop::start(cx, me, plan);
                    cx.spawn(async move |_| _ = said.send(done.await)).detach();
                })
            }
            Call::Act(Act::ResumeLoop(act)) => {
                who.may(&Act::ResumeLoop(act.clone()))?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = plan_loop::resume(cx, me, act);
                    cx.spawn(async move |_| _ = said.send(done.await)).detach();
                })
            }
            Call::Act(Act::StopLoop(act)) => {
                who.may(&Act::StopLoop(act.clone()))?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = plan_loop::stop_plan(cx, me, act);
                    cx.spawn(async move |_| _ = said.send(done.await)).detach();
                })
            }
            Call::Act(Act::ReportStep(report)) => {
                who.may(&Act::ReportStep(report.clone()))?;
                Box::new(move |cx| {
                    let result = me
                        .upgrade()
                        .ok_or_else(|| "The session is gone.".to_string())
                        .and_then(|me| me.update(cx, |s, cx| plan_loop::report(s, cx, report)));
                    _ = said.send(result);
                })
            }
            Call::Act(Act::AskLead(ask)) => {
                who.may(&Act::AskLead(ask.clone()))?;
                Box::new(move |cx| {
                    let result = me
                        .upgrade()
                        .ok_or_else(|| "The session is gone.".to_string())
                        .and_then(|me| me.update(cx, |s, cx| plan::ask_lead(s, cx, ask)));
                    _ = said.send(result);
                })
            }
            Call::Act(Act::Mission(proposal)) => {
                who.may(&Act::Mission(proposal.clone()))?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        let _ = said.send(Err("The mission conversation is gone.".into()));
                        return;
                    };
                    let done = mission::propose(cx, me, proposal);
                    cx.spawn(async move |_| {
                        let _ = said.send(done.await);
                    })
                    .detach();
                })
            }
            Call::Act(Act::Finish(act)) => {
                who.may(&Act::Finish(act.clone()))?;
                let (ws, id) = who.workset.clone().ok_or("Only a mission can do that.")?;
                Box::new(move |cx| {
                    if Workspace::get(cx).id() != Some(ws.as_str()) {
                        let text = "Waiting for the owner to finish this session when its workspace is open.";
                        me.update(cx, |s, _| s.note(text.into())).ok();
                        crate::activity::notify(
                            Notice {
                                signal: Some(ToastSignal::Wait),
                                title: "A session wants to finish".into(),
                                body: Some(text.into()),
                                ..Notice::default()
                            },
                            cx,
                        );
                    }
                    let answer = crate::finish::propose(cx, me, ws, id, act);
                    cx.spawn(async move |_| {
                        _ = said.send(match answer.await {
                            Ok(Ok(())) => Ok(serde_json::json!("finished")),
                            Ok(Err(why)) => Err(why),
                            Err(_) => Err(
                                "The owner declined or cancelled; the session is not finished."
                                    .into(),
                            ),
                        });
                    })
                    .detach();
                })
            }
            Call::Act(Act::FinishSession(act)) => {
                who.may(&Act::FinishSession(act.clone()))?;
                let (ws, id) = who
                    .workset
                    .clone()
                    .ok_or("Only a named session's chat can finish the session.")?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = crate::finish::finish_session(cx, me, ws, id, act);
                    cx.spawn(async move |_| _ = said.send(done.await)).detach();
                })
            }
            Call::Act(Act::Jira(act)) => {
                who.may(&Act::Jira(act.clone()))?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = crate::jira::act(cx, me, act, true);
                    cx.spawn(async move |_| _ = said.send(done.await)).detach();
                })
            }
            Call::Act(Act::Tracker(act)) => {
                who.may(&Act::Tracker(act.clone()))?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = crate::jira::act(cx, me, act, false);
                    cx.spawn(async move |_| _ = said.send(done.await)).detach();
                })
            }
            Call::Act(act @ (Act::Track(_) | Act::Name(_))) => {
                who.may(&act)?;
                let (ws, id) = who.workset.clone().ok_or("Only a mission can do that.")?;
                let read = matches!(&act, Act::Track(e) if e.is_read());
                Box::new(move |cx| {
                    let Some(session) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = match &act {
                        Act::Track(edit) => {
                            let done = plan::track(cx, session, (ws, id), edit.clone());
                            cx.spawn(async move |_| done.await.map(|t| serde_json::json!(t)))
                        }
                        Act::Name(n) => {
                            let (core, name) = (crate::core(cx).clone(), n.name.clone());
                            let scope = ScopeId::local(ws.clone());
                            let done = blocking::run(cx, move || {
                                sessions::name_mission(&core, &ws, &id, &name)
                            });
                            crate::spawn_or(
                                cx,
                                || Err(crate::app_closed()),
                                async move |cx| {
                                    let name = done.await?;
                                    cx.update(|cx| crate::workset::publish(&scope, None, cx));
                                    Ok(serde_json::json!(name))
                                },
                            )
                        }
                        _ => unreachable!("matched above"),
                    };
                    crate::spawn(cx, async move |cx| {
                        let done = done.await;
                        if done.is_ok() && !read {
                            me.update(cx, |s, cx| s.acted(act, cx)).ok();
                        }
                        _ = said.send(done.map_err(|e| e.to_string()));
                    })
                    .detach();
                })
            }
            Call::Act(mut act @ (Act::Send(_) | Act::Watch(_) | Act::Title(_))) => {
                who.may(&act)?;
                Box::new(move |cx| {
                    let Some(session) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let (id, scope, defaults) = {
                        let s = session.read(cx);
                        (s.id.clone(), s.workspace.clone(), s.repos(cx))
                    };
                    let Some(id) = id else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = match &mut act {
                        Act::Send(m) => inbox::send(cx, &id, m),
                        Act::Watch(w) => {
                            Task::ready(inbox::watch_in(cx, &id, &scope, &who, Some(&defaults), w))
                        }
                        Act::Title(t) => retitle(id, t.title.clone(), cx),
                        _ => unreachable!("matched above"),
                    };
                    crate::spawn(cx, async move |cx| {
                        let done = done.await;
                        if done.is_ok() {
                            me.update(cx, |s, cx| s.acted(act, cx)).ok();
                        }
                        _ = said.send(
                            done.map(serde_json::Value::String)
                                .map_err(|e| e.to_string()),
                        );
                    })
                    .detach();
                })
            }
            Call::Act(act) => {
                who.may(&act)?;
                Box::new(move |cx| {
                    me.update(cx, |s, cx| s.acted(act, cx)).ok();
                    _ = said.send(Ok("Recorded.".into()));
                })
            }
        };
        let job = Box::new(move |cx: &mut App| {
            if let Some(repos) = repos {
                caller.update(cx, |s, cx| s.scope(repos, cx)).ok();
            }
            job(cx);
        });
        let gone = || "Detached closed before it answered".to_string();
        tx.unbounded_send(job).map_err(|_| gone())?;
        loop {
            match answer.recv_timeout(Duration::from_secs(1)) {
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) if backend::call_ended() => {
                    return Err("The agent exited before the call finished".into());
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => return Err(gone()),
                Ok(done) => return done,
            }
        }
    };
    tools::server_with(role, plugin_host, answer)
}

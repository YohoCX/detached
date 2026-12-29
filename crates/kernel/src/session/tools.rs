use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Duration;

use detached_core::asks::{Danger, Row};
use detached_core::backend;
use detached_core::error::Error;
use detached_core::host as tools;
use detached_core::plugins::{Plugin, PluginFilter, Scope as PluginScope};
use detached_core::sessions;
use detached_core::state::{AppState, Cancel};
use futures::channel::mpsc;
use gpui::{App, WeakEntity};

use super::{Job, Session, State};
use crate::activity::{Level, Notice, ToastSignal};
use crate::host::Identity;

mod acts;

const CLOSED: &str = "Detached closed before it answered";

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
    pub(super) repo: PathBuf,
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
        let mut ask =
            |secret: &str, origin: &str| self.ask_secret(&plugin, secret, origin, &cancel);
        let mut host = detached_core::plugins::host::Host::agent(
            &self.core,
            &plugin,
            &self.repo,
            self.workspace.as_deref(),
            &cancel,
            &mut ask,
        );
        let mut handle = |method: &str, params: serde_json::Value| host.handle(method, params);
        detached_core::plugins::mcp::call_tool_with_host(
            &self.core,
            &plugin,
            tool,
            arguments,
            &cancel,
            Some(&mut handle),
        )
        .map_err(|e| e.to_string())
    }
}

impl SessionPlugins {
    fn ask_secret(
        &self,
        plugin: &Plugin,
        secret: &str,
        origin: &str,
        cancel: &Cancel,
    ) -> detached_core::error::Result<bool> {
        if cancel.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        let what = format!("Send {secret} to {origin}");
        let _wait = self.core.plugin_files.enter(plugin, Some(what.clone()));
        let card = backend::Tool {
            id: backend::random(),
            kind: Some("Secret".into()),
            title: Some(what.clone()),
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
                let why = "Any agent in this repository may do so from now on";
                let danger = Danger::new(Row::Access, &what, why).what(&what);
                s.ask_owner(card, danger, reply, cx);
            });
        });
        let gone = || Error::Other(CLOSED.into());
        self.tx.unbounded_send(job).map_err(|_| gone())?;
        loop {
            match answer.recv_timeout(Duration::from_millis(50)) {
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    if cancel.load(Ordering::SeqCst) =>
                {
                    return Err(Error::Cancelled);
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) if backend::call_ended() => {
                    return Err(Error::Other(
                        "The agent exited before the call finished".into(),
                    ));
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => return Err(Error::Cancelled),
                Ok(Ok(backend::Answer::Allow)) => return Ok(true),
                Ok(Ok(backend::Answer::Reject | backend::Answer::Refuse(_))) => return Ok(false),
                Ok(Ok(_)) => return Err(Error::Cancelled),
                Ok(Err(e)) => return Err(Error::Other(e)),
            }
        }
    }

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
        let act = format!("use {tool} of {plugin_name}");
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
                    let why = "The plugin wants a yes each time";
                    s.ask_owner(card, Danger::new(Row::Plugins, &act, why), reply, cx);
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
    if who.can.is_empty() {
        tools::Role::Draft
    } else if who.can.contains(&"report_step") {
        tools::Role::Step
    } else if who.subject.is_some() || who.council.is_some() {
        tools::Role::Participant
    } else if !who.can.contains(&"forge") {
        tools::Role::Worker
    } else if who.can.contains(&"track") {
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
    let can = who.can;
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
        let job = acts::job(who, me, call, said)?;
        let job = Box::new(move |cx: &mut App| {
            if let Some(repos) = repos {
                caller.update(cx, |s, cx| s.scope(repos, cx)).ok();
            }
            job(cx);
        });
        tx.unbounded_send(job).map_err(|_| CLOSED)?;
        loop {
            match answer.recv_timeout(Duration::from_secs(1)) {
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) if backend::call_ended() => {
                    return Err("The agent exited before the call finished".into());
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => return Err(CLOSED.into()),
                Ok(done) => return done,
            }
        }
    };
    tools::server_for(role, Some(can), plugin_host, answer)
}

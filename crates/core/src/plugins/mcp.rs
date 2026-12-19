//! Blocking stdio MCP client and shared process pool for plugins.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::ChildStdin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use super::log::path as log_path;
use super::{Plugin, Scope, docs_spec, format_argv, log, mcp_spec, verify_docs, verify_mcp};
use crate::backend;
use crate::error::{Error, Result};
use crate::proc::{Proc, StderrSink};
use crate::state::{AppState, Cancel};

pub const MAX_PREFIX: usize = 16;
pub const MAX_EXPOSED_NAME: usize = 36;

const PROTOCOL_VERSION: &str = "2025-06-18";
pub(super) const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_BACKOFF: Duration = Duration::from_millis(200);
const MAX_BACKOFF: Duration = Duration::from_secs(30);
const STABLE_AFTER: Duration = Duration::from_secs(30);
const TICK: Duration = Duration::from_millis(50);
pub(super) const MAX_PAGES: usize = 16;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolInfo {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub input_schema: Value,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub always_confirm: bool,
}

#[derive(Serialize, Deserialize)]
struct DiskCache {
    hash: String,
    tools: Vec<ToolInfo>,
}

pub fn check_exposed_name(prefix: &str, tool: &str) -> Result<()> {
    let len = prefix.len() + 2 + tool.len();
    if len > MAX_EXPOSED_NAME {
        return Err(Error::Other(format!(
            "Tool name \"{prefix}__{tool}\" is {len} characters (max {MAX_EXPOSED_NAME}). Set a shorter [mcp] prefix or filter tools in [mcp] tools."
        )));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Service {
    Mcp,
    Docs,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    scope: Scope,
    id: String,
    service: Service,
}

#[derive(Default)]
struct Slot {
    server: Option<Arc<Server>>,
    hash: String,
    crashes: u32,
    backoff_until: Option<Instant>,
    cached_tools: Option<Vec<ToolInfo>>,
    generation: u64,
    starting: Option<Cancel>,
}

pub(crate) struct Pool {
    slots: Mutex<HashMap<Key, Arc<Mutex<Slot>>>>,
    timeout: RwLock<Duration>,
    backoff_base: RwLock<Duration>,
}

impl Default for Pool {
    fn default() -> Self {
        Self {
            slots: Default::default(),
            timeout: RwLock::new(DEFAULT_TIMEOUT),
            backoff_base: RwLock::new(DEFAULT_BACKOFF),
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.stop_all();
    }
}

impl Pool {
    fn slot(&self, scope: &Scope, id: &str, service: Service) -> Arc<Mutex<Slot>> {
        let key = Key {
            scope: scope.clone(),
            id: id.into(),
            service,
        };
        self.slots.lock().unwrap().entry(key).or_default().clone()
    }

    pub(crate) fn is_running(&self, scope: &Scope, id: &str) -> bool {
        let key = Key {
            scope: scope.clone(),
            id: id.into(),
            service: Service::Mcp,
        };
        let slot = self.slots.lock().unwrap().get(&key).cloned();
        slot.is_some_and(|slot| {
            let s = slot.lock().unwrap();
            s.server.as_ref().is_some_and(|srv| srv.alive()) || s.starting.is_some()
        })
    }

    pub(crate) fn stop(&self, scope: &Scope, id: &str) {
        let slots: Vec<_> = {
            let map = self.slots.lock().unwrap();
            [Service::Mcp, Service::Docs]
                .into_iter()
                .filter_map(|service| {
                    map.get(&Key {
                        scope: scope.clone(),
                        id: id.into(),
                        service,
                    })
                    .cloned()
                })
                .collect()
        };
        for slot in slots {
            let server = clear_slot(&mut slot.lock().unwrap());
            drop(server);
        }
    }

    pub(crate) fn stop_all(&self) {
        let all: Vec<_> = self.slots.lock().unwrap().drain().map(|(_, s)| s).collect();
        for slot in all {
            let server = clear_slot(&mut slot.lock().unwrap());
            drop(server);
        }
    }

    fn timeout(&self) -> Duration {
        *self.timeout.read().unwrap()
    }

    fn backoff_base(&self) -> Duration {
        *self.backoff_base.read().unwrap()
    }

    #[cfg(test)]
    pub(crate) fn set_timeout(&self, timeout: Duration) {
        *self.timeout.write().unwrap() = timeout;
    }

    #[cfg(test)]
    pub(crate) fn set_backoff_base(&self, base: Duration) {
        *self.backoff_base.write().unwrap() = base;
    }
}

fn clear_slot(slot: &mut Slot) -> Option<Arc<Server>> {
    slot.generation = slot.generation.wrapping_add(1);
    if let Some(stop) = slot.starting.take() {
        stop.store(true, Ordering::SeqCst);
    }
    slot.hash.clear();
    slot.crashes = 0;
    slot.backoff_until = None;
    slot.cached_tools = None;
    slot.server.take()
}

fn cache_path(state: &AppState, scope: &Scope, id: &str) -> PathBuf {
    let root = state.cache_dir.join("plugin-mcp");
    match scope {
        Scope::Global => root.join("global").join(format!("{id}.json")),
        Scope::Workspace(ws) => root.join("workspaces").join(ws).join(format!("{id}.json")),
    }
}

fn read_cache(state: &AppState, plugin: &Plugin) -> Option<Vec<ToolInfo>> {
    if plugin.hash.is_empty() {
        return None;
    }
    let bytes = std::fs::read(cache_path(state, &plugin.scope, &plugin.manifest.id)).ok()?;
    let entry: DiskCache = serde_json::from_slice(&bytes).ok()?;
    if entry.hash != plugin.hash {
        return None;
    }
    apply_manifest(plugin, entry.tools).ok()
}

fn write_cache(state: &AppState, plugin: &Plugin, tools: &[ToolInfo]) {
    if plugin.hash.is_empty() {
        return;
    }
    let path = cache_path(state, &plugin.scope, &plugin.manifest.id);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(bytes) = serde_json::to_vec(&DiskCache {
        hash: plugin.hash.clone(),
        tools: tools.to_vec(),
    }) {
        let _ = crate::store::atomic(&path, &bytes);
    }
}

pub(crate) fn clear_cache(state: &AppState, scope: &Scope, id: &str) {
    let _ = std::fs::remove_file(cache_path(state, scope, id));
}

fn apply_manifest(plugin: &Plugin, raw: Vec<ToolInfo>) -> Result<Vec<ToolInfo>> {
    apply_manifest_def(&plugin.manifest, raw)
}

pub(super) fn apply_manifest_def(
    manifest: &super::Manifest,
    raw: Vec<ToolInfo>,
) -> Result<Vec<ToolInfo>> {
    let mcp = manifest
        .mcp
        .as_ref()
        .ok_or_else(|| Error::Other(format!("{} has no MCP server", manifest.name)))?;
    let prefix = manifest.mcp_prefix();
    let mut out = Vec::new();
    for mut tool in raw {
        if let Some(allow) = &mcp.tools
            && !allow.iter().any(|name| name == &tool.name)
        {
            continue;
        }
        check_exposed_name(prefix, &tool.name)?;
        if mcp.always_confirm.iter().any(|name| name == &tool.name) {
            tool.always_confirm = true;
        }
        if tool.always_confirm {
            tool.read_only = false;
        }
        out.push(tool);
    }
    Ok(out)
}

fn fetch_live(
    state: &AppState,
    plugin: &Plugin,
    slot: &Arc<Mutex<Slot>>,
    cancel: &Cancel,
) -> Result<Vec<ToolInfo>> {
    let server = ensure_server(state, plugin, Service::Mcp, slot, cancel)?;
    let timeout = state.plugin_mcp.timeout();
    let raw = fetch_tools(&server, timeout, cancel).inspect_err(|e| {
        if !matches!(e, Error::Cancelled) {
            let r = log::redactions(state, &plugin.scope, &plugin.manifest.id);
            log::line(
                state,
                &plugin.scope,
                &plugin.manifest.id,
                &format!("mcp tools/list -> error: {e}"),
                &r,
            );
        }
        if !server.alive() {
            record_crash(slot, &server, state.plugin_mcp.backoff_base());
        }
    })?;
    let tools = apply_manifest(plugin, raw)?;
    {
        let mut s = slot.lock().unwrap();
        if s.server
            .as_ref()
            .is_some_and(|cur| Arc::ptr_eq(cur, &server))
        {
            s.cached_tools = Some(tools.clone());
        }
    }
    write_cache(state, plugin, &tools);
    Ok(tools)
}

fn cached_in_slot(
    state: &AppState,
    plugin: &Plugin,
    slot: &Arc<Mutex<Slot>>,
) -> Option<Vec<ToolInfo>> {
    {
        let s = slot.lock().unwrap();
        if s.hash == plugin.hash
            && s.server.as_ref().is_some_and(|srv| srv.alive())
            && let Some(tools) = &s.cached_tools
        {
            return Some(tools.clone());
        }
    }
    read_cache(state, plugin)
}

/// Lists tools from memory or disk cache only, without starting the server.
pub fn cached_tools(state: &AppState, plugin: &Plugin) -> Option<Vec<ToolInfo>> {
    verify_mcp(state, plugin).ok()?;
    let slot = state
        .plugin_mcp
        .slot(&plugin.scope, &plugin.manifest.id, Service::Mcp);
    cached_in_slot(state, plugin, &slot)
}

/// Lists tools from `plugin`'s MCP server, answering from the disk cache when valid.
pub fn list_tools(state: &AppState, plugin: &Plugin, cancel: &Cancel) -> Result<Vec<ToolInfo>> {
    verify_mcp(state, plugin)?;
    let slot = state
        .plugin_mcp
        .slot(&plugin.scope, &plugin.manifest.id, Service::Mcp);
    if let Some(tools) = cached_in_slot(state, plugin, &slot) {
        return Ok(tools);
    }
    fetch_live(state, plugin, &slot, cancel)
}

/// Resets backoff and lists tools live from `plugin`'s MCP server (for the Settings Test button).
pub fn test(state: &AppState, plugin: &Plugin, cancel: &Cancel) -> Result<Vec<ToolInfo>> {
    let slot = state
        .plugin_mcp
        .slot(&plugin.scope, &plugin.manifest.id, Service::Mcp);
    let dropped = {
        let mut s = slot.lock().unwrap();
        s.crashes = 0;
        s.backoff_until = None;
        s.cached_tools = None;
        if s.server.as_ref().is_some_and(|srv| !srv.alive()) || s.hash != plugin.hash {
            s.server.take()
        } else {
            None
        }
    };
    drop(dropped);
    fetch_live(state, plugin, &slot, cancel)
        .inspect_err(|_| clear_cache(state, &plugin.scope, &plugin.manifest.id))
}

/// Metadata for `tool`, using the memory or disk cache before starting the server.
pub fn tool_info(
    state: &AppState,
    plugin: &Plugin,
    tool: &str,
    cancel: &Cancel,
) -> Result<ToolInfo> {
    list_tools(state, plugin, cancel)?
        .into_iter()
        .find(|t| t.name == tool)
        .ok_or_else(|| Error::Other(format!("{} has no tool {tool}", plugin.manifest.name)))
}

/// Calls `tool` on `plugin`'s MCP server and returns the raw MCP `tools/call` result.
pub fn call_tool(
    state: &AppState,
    plugin: &Plugin,
    tool: &str,
    arguments: Value,
    cancel: &Cancel,
) -> Result<Value> {
    if cancel.load(Ordering::SeqCst) {
        return Err(Error::Cancelled);
    }
    let mcp = plugin
        .manifest
        .mcp
        .as_ref()
        .ok_or_else(|| Error::Other(format!("{} has no MCP server", plugin.manifest.name)))?;
    if let Some(allow) = &mcp.tools
        && !allow.iter().any(|name| name == tool)
    {
        return Err(Error::Other(format!(
            "{} does not expose tool {tool}",
            plugin.manifest.name
        )));
    }
    check_exposed_name(plugin.mcp_prefix(), tool)?;
    let slot = state
        .plugin_mcp
        .slot(&plugin.scope, &plugin.manifest.id, Service::Mcp);
    let server = ensure_server(state, plugin, Service::Mcp, &slot, cancel)?;
    let timeout = state.plugin_mcp.timeout();
    let params = json!({"name": tool, "arguments": arguments});
    let started = Instant::now();
    let result = server
        .request("tools/call", params, timeout, cancel, None)
        .inspect_err(|_| {
            if !server.alive() {
                record_crash(&slot, &server, state.plugin_mcp.backoff_base());
            }
        });
    let ms = started.elapsed().as_millis();
    match &result {
        Ok(_) => log::line(
            state,
            &plugin.scope,
            &plugin.manifest.id,
            &format!("mcp call {tool} -> ok ({ms}ms)"),
            &[],
        ),
        Err(e) if !matches!(e, Error::Cancelled) => {
            let r = log::redactions(state, &plugin.scope, &plugin.manifest.id);
            log::line(
                state,
                &plugin.scope,
                &plugin.manifest.id,
                &format!("mcp call {tool} -> error ({ms}ms): {e}"),
                &r,
            );
        }
        Err(_) => {}
    }
    result
}

/// Sends one JSON-RPC request to `plugin`'s stdio server for `service`, sharing `[mcp]` when configured.
pub(crate) fn request(
    state: &AppState,
    plugin: &Plugin,
    service: Service,
    method: &str,
    params: Value,
    cancel: &Cancel,
) -> Result<Value> {
    match service {
        Service::Mcp if plugin.manifest.mcp.is_none() => {
            return Err(Error::Other(format!(
                "{} has no MCP server",
                plugin.manifest.name
            )));
        }
        Service::Docs if plugin.manifest.docs.is_none() => {
            return Err(Error::Other(format!(
                "{} has no docs provider",
                plugin.manifest.name
            )));
        }
        _ => {}
    }
    let slot_service = match service {
        Service::Docs if plugin.manifest.docs_shares_mcp() => Service::Mcp,
        other => other,
    };
    let slot = state
        .plugin_mcp
        .slot(&plugin.scope, &plugin.manifest.id, slot_service);
    let server = ensure_server(state, plugin, slot_service, &slot, cancel)?;
    let timeout = state.plugin_mcp.timeout();
    server
        .request(method, params, timeout, cancel, None)
        .inspect_err(|_| {
            if !server.alive() {
                record_crash(&slot, &server, state.plugin_mcp.backoff_base());
            }
        })
}

fn ensure_server(
    state: &AppState,
    plugin: &Plugin,
    service: Service,
    slot: &Arc<Mutex<Slot>>,
    cancel: &Cancel,
) -> Result<Arc<Server>> {
    let label = match service {
        Service::Mcp => "mcp",
        Service::Docs => "docs",
    };
    let verified = match service {
        Service::Mcp => verify_mcp(state, plugin),
        Service::Docs => verify_docs(state, plugin),
    };
    if let Err(e) = verified {
        let r = log::redactions(state, &plugin.scope, &plugin.manifest.id);
        log::line(
            state,
            &plugin.scope,
            &plugin.manifest.id,
            &format!("{label} error: {e}"),
            &r,
        );
        let dropped = clear_slot(&mut slot.lock().unwrap());
        drop(dropped);
        return Err(e);
    }
    let timeout = state.plugin_mcp.timeout();
    let backoff_base = state.plugin_mcp.backoff_base();
    let deadline = Instant::now() + timeout;
    enum Step {
        Ready(Arc<Server>),
        Wait(Instant, &'static str),
        TimedOut,
        Start {
            generation: u64,
            stop: Cancel,
            left: Duration,
        },
    }
    loop {
        let mut dropped = None;
        let step = {
            let mut s = slot.lock().unwrap();
            let ready = if let Some(srv) = s.server.clone() {
                if srv.alive() && s.hash == plugin.hash {
                    Some(srv)
                } else {
                    if !srv.alive() {
                        record_crash_locked(&mut s, &srv, backoff_base);
                        dropped = Some(srv);
                    } else {
                        dropped = clear_slot(&mut s);
                    }
                    None
                }
            } else {
                None
            };
            if let Some(srv) = ready {
                Step::Ready(srv)
            } else if s.starting.is_some() {
                Step::Wait(Instant::now() + TICK, "MCP server timed out while starting")
            } else if let Some(until) = s.backoff_until
                && Instant::now() < until
            {
                Step::Wait(until, "MCP server timed out during restart backoff")
            } else {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    Step::TimedOut
                } else {
                    s.backoff_until = None;
                    let stop = Cancel::default();
                    s.starting = Some(stop.clone());
                    Step::Start {
                        generation: s.generation,
                        stop,
                        left,
                    }
                }
            }
        };
        drop(dropped);
        match step {
            Step::Ready(srv) => return Ok(srv),
            Step::Wait(until, msg) => wait_for(until, deadline, cancel, msg)?,
            Step::TimedOut => {
                return Err(Error::Other("MCP server timed out before starting".into()));
            }
            Step::Start {
                generation,
                stop,
                left,
            } => {
                let spec = match service {
                    Service::Mcp => mcp_spec(state, plugin, cancel, &stop),
                    Service::Docs => docs_spec(state, plugin, cancel, &stop),
                };
                let handshake = service == Service::Mcp;
                let started = match spec {
                    Ok((proc_spec, redact)) => {
                        let argv = format_argv(&proc_spec.program, &proc_spec.args);
                        log::line(
                            state,
                            &plugin.scope,
                            &plugin.manifest.id,
                            &format!("{label} start {argv}"),
                            &redact,
                        );
                        let sink = log::sink(state, &plugin.scope, &plugin.manifest.id);
                        let started = Server::start(
                            &proc_spec,
                            sink,
                            redact.clone(),
                            handshake,
                            left,
                            cancel,
                            &stop,
                        );
                        if let Err(e) = &started
                            && !matches!(e, Error::Cancelled)
                        {
                            log::line(
                                state,
                                &plugin.scope,
                                &plugin.manifest.id,
                                &format!("{label} start error: {e}"),
                                &redact,
                            );
                        }
                        Ok(started)
                    }
                    Err(e) => {
                        if !matches!(e, Error::Cancelled) {
                            let r = log::redactions(state, &plugin.scope, &plugin.manifest.id);
                            log::line(
                                state,
                                &plugin.scope,
                                &plugin.manifest.id,
                                &format!("{label} error: {e}"),
                                &r,
                            );
                        }
                        Err(e)
                    }
                };
                let mut stale = None;
                let outcome = {
                    let mut s = slot.lock().unwrap();
                    if s.starting
                        .as_ref()
                        .is_some_and(|cur| Arc::ptr_eq(cur, &stop))
                    {
                        s.starting = None;
                    }
                    match started {
                        Err(e) => Err(e),
                        Ok(started) => {
                            if s.generation != generation || stop.load(Ordering::SeqCst) {
                                if let Ok(srv) = started {
                                    stale = Some(srv);
                                }
                                Err(Error::Cancelled)
                            } else {
                                match started {
                                    Ok(srv) => {
                                        let srv = Arc::new(srv);
                                        s.server = Some(srv.clone());
                                        s.hash = plugin.hash.clone();
                                        s.cached_tools = None;
                                        Ok(srv)
                                    }
                                    Err(e) => {
                                        if !matches!(e, Error::Cancelled) && !backend::call_ended()
                                        {
                                            s.crashes = s.crashes.saturating_add(1);
                                            s.backoff_until = Some(
                                                Instant::now()
                                                    + backoff_delay(backoff_base, s.crashes),
                                            );
                                        }
                                        Err(e)
                                    }
                                }
                            }
                        }
                    }
                };
                drop(stale);
                return outcome;
            }
        }
    }
}

fn backoff_delay(base: Duration, crashes: u32) -> Duration {
    let factor = 1u32 << crashes.saturating_sub(1).min(7);
    base.saturating_mul(factor).min(MAX_BACKOFF)
}

fn record_crash(slot: &Arc<Mutex<Slot>>, server: &Arc<Server>, base: Duration) {
    let mut s = slot.lock().unwrap();
    if s.server
        .as_ref()
        .is_some_and(|cur| Arc::ptr_eq(cur, server))
    {
        record_crash_locked(&mut s, server, base);
    }
}

fn record_crash_locked(slot: &mut Slot, server: &Arc<Server>, base: Duration) {
    slot.server = None;
    slot.cached_tools = None;
    if server.started_at.elapsed() >= STABLE_AFTER {
        slot.crashes = 0;
    }
    slot.crashes = slot.crashes.saturating_add(1);
    slot.backoff_until = Some(Instant::now() + backoff_delay(base, slot.crashes));
}

fn wait_for(until: Instant, deadline: Instant, cancel: &Cancel, timeout_msg: &str) -> Result<()> {
    let target = until.min(deadline);
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        if backend::call_ended() {
            return Err(Error::Other(
                "The agent exited before the call finished".into(),
            ));
        }
        let now = Instant::now();
        if now >= target {
            if now >= deadline && until > deadline {
                return Err(Error::Other(timeout_msg.into()));
            }
            return Ok(());
        }
        thread::sleep((target - now).min(TICK));
    }
}

fn fetch_tools(server: &Server, timeout: Duration, cancel: &Cancel) -> Result<Vec<ToolInfo>> {
    let mut tools = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let params = match &cursor {
            Some(c) => json!({"cursor": c}),
            None => json!({}),
        };
        let result = server.request("tools/list", params, timeout, cancel, None)?;
        if let Some(items) = result["tools"].as_array() {
            for item in items {
                let Some(name) = item["name"].as_str() else {
                    continue;
                };
                let description = item["description"].as_str().unwrap_or_default().to_owned();
                let input_schema = item
                    .get("inputSchema")
                    .filter(|v| v.is_object())
                    .cloned()
                    .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
                let read_only = item["annotations"]["readOnlyHint"].as_bool() == Some(true);
                let destructive = item["annotations"]["destructiveHint"].as_bool() == Some(true);
                tools.push(ToolInfo {
                    name: name.to_owned(),
                    description,
                    input_schema,
                    read_only: read_only && !destructive,
                    always_confirm: destructive,
                });
            }
        }
        match result["nextCursor"].as_str().filter(|c| !c.is_empty()) {
            Some(next) => cursor = Some(next.to_owned()),
            None => break,
        }
    }
    Ok(tools)
}

type Waiters = Arc<Mutex<HashMap<u64, mpsc::Sender<Result<Value>>>>>;

pub(super) struct Server {
    proc: Proc,
    stdin: Mutex<Option<ChildStdin>>,
    pending: Waiters,
    dead: Arc<AtomicBool>,
    next_id: AtomicU64,
    started_at: Instant,
}

impl Drop for Server {
    fn drop(&mut self) {
        // Closing stdin lets a well-behaved stdio server exit cleanly before a kill.
        self.stdin.lock().unwrap().take();
        if self.proc.wait(Duration::from_millis(200)).is_none() {
            self.proc.kill();
        }
    }
}

impl Server {
    fn start(
        spec: &crate::proc::Spec,
        sink: StderrSink,
        redact: Vec<String>,
        handshake: bool,
        timeout: Duration,
        cancel: &Cancel,
        stop: &Cancel,
    ) -> Result<Self> {
        Self::start_inner(spec, Some(sink), redact, handshake, timeout, cancel, stop)
            .map(|(s, _)| s)
    }

    pub(super) fn start_with(
        spec: &crate::proc::Spec,
        sink: Option<StderrSink>,
        redact: Vec<String>,
        timeout: Duration,
        cancel: &Cancel,
        stop: &Cancel,
    ) -> Result<(Self, Value)> {
        Self::start_inner(spec, sink, redact, true, timeout, cancel, stop)
    }

    fn start_inner(
        spec: &crate::proc::Spec,
        sink: Option<StderrSink>,
        redact: Vec<String>,
        handshake: bool,
        timeout: Duration,
        cancel: &Cancel,
        stop: &Cancel,
    ) -> Result<(Self, Value)> {
        if cancel.load(Ordering::SeqCst) || stop.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        let mut proc = match sink {
            Some(sink) => Proc::spawn_logged(spec, redact, sink)?,
            None => Proc::spawn_redacted(spec, redact)?,
        };
        let stdin = proc
            .stdin
            .take()
            .ok_or_else(|| Error::Other("MCP server has no stdin".into()))?;
        let stdout = proc
            .stdout
            .take()
            .ok_or_else(|| Error::Other("MCP server has no stdout".into()))?;
        let pending: Waiters = Default::default();
        let dead = Arc::new(AtomicBool::new(false));
        let reader_pending = pending.clone();
        let reader_dead = dead.clone();
        thread::Builder::new()
            .name("plugin-mcp-stdout".into())
            .spawn(move || read_stdout(stdout, reader_pending, reader_dead))?;
        let server = Self {
            proc,
            stdin: Mutex::new(Some(stdin)),
            pending,
            dead,
            next_id: AtomicU64::new(1),
            started_at: Instant::now(),
        };
        let init_result = if handshake {
            let init = json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": "detached", "version": env!("CARGO_PKG_VERSION")},
            });
            let res = server.request("initialize", init, timeout, cancel, Some(stop))?;
            server.notify("notifications/initialized", None)?;
            res
        } else {
            Value::Null
        };
        Ok((server, init_result))
    }

    pub(super) fn finish(self) -> String {
        self.stdin.lock().unwrap().take();
        if self.proc.wait(Duration::from_millis(200)).is_none() {
            self.proc.kill();
        }
        self.proc.stderr_after_exit()
    }

    fn alive(&self) -> bool {
        !self.dead.load(Ordering::SeqCst) && self.proc.running()
    }

    fn write_line(&self, msg: &Value) -> Result<()> {
        let mut guard = self.stdin.lock().unwrap();
        let stdin = guard
            .as_mut()
            .ok_or_else(|| Error::Other("MCP server stdin is closed".into()))?;
        serde_json::to_writer(&mut *stdin, msg)?;
        stdin.write_all(b"\n")?;
        stdin.flush()?;
        Ok(())
    }

    fn notify(&self, method: &str, params: Option<Value>) -> Result<()> {
        let msg = match params {
            Some(p) => json!({"jsonrpc": "2.0", "method": method, "params": p}),
            None => json!({"jsonrpc": "2.0", "method": method}),
        };
        self.write_line(&msg)
    }

    pub(super) fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        cancel: &Cancel,
        stop: Option<&Cancel>,
    ) -> Result<Value> {
        if cancel.load(Ordering::SeqCst) || stop.is_some_and(|s| s.load(Ordering::SeqCst)) {
            return Err(Error::Cancelled);
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        {
            let mut waiters = self.pending.lock().unwrap();
            if self.dead.load(Ordering::SeqCst) {
                return Err(self.exit_error("MCP server is not running"));
            }
            waiters.insert(id, tx);
        }
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        if let Err(e) = self.write_line(&msg) {
            self.pending.lock().unwrap().remove(&id);
            return Err(self.exit_error(&format!("Failed to write to MCP server: {e}")));
        }
        let deadline = Instant::now() + timeout;
        loop {
            if cancel.load(Ordering::SeqCst) || stop.is_some_and(|s| s.load(Ordering::SeqCst)) {
                self.cancel_request(id);
                return Err(Error::Cancelled);
            }
            if backend::call_ended() {
                self.cancel_request(id);
                return Err(Error::Other(
                    "The agent exited before the call finished".into(),
                ));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                self.cancel_request(id);
                return Err(Error::Other(format!(
                    "MCP request {method} timed out after {}s",
                    timeout.as_secs().max(1)
                )));
            }
            match rx.recv_timeout(left.min(TICK)) {
                Ok(Ok(reply)) => {
                    if let Some(err) = reply.get("error") {
                        let msg = err["message"]
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| err.to_string());
                        return Err(Error::Other(msg));
                    }
                    return Ok(reply.get("result").cloned().unwrap_or(Value::Null));
                }
                Ok(Err(e)) => return Err(self.exit_error(&e.to_string())),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(self.exit_error("MCP server disconnected"));
                }
            }
        }
    }

    fn cancel_request(&self, id: u64) {
        self.pending.lock().unwrap().remove(&id);
        let _ = self.notify("notifications/cancelled", Some(json!({"requestId": id})));
    }

    fn exit_error(&self, base: &str) -> Error {
        let tail = if self.proc.running() {
            self.proc.stderr()
        } else {
            self.proc.stderr_after_exit()
        };
        let tail = tail.trim();
        if tail.is_empty() {
            Error::Other(base.into())
        } else {
            Error::Other(format!("{base}: {tail}"))
        }
    }
}

fn read_stdout(stdout: std::process::ChildStdout, pending: Waiters, dead: Arc<AtomicBool>) {
    let mut reader = BufReader::new(stdout);
    let mut buf = Vec::new();
    let mut reason = "MCP server exited unexpectedly";
    loop {
        buf.clear();
        let Ok(n @ 1..) = (&mut reader)
            .take(super::MAX + 1)
            .read_until(b'\n', &mut buf)
        else {
            break;
        };
        if n as u64 > super::MAX {
            reason = "MCP server response exceeded 8 MB";
            break;
        }
        if let Ok(msg) = serde_json::from_str::<Value>(String::from_utf8_lossy(&buf).trim())
            && msg.get("method").is_none()
            && let Some(id) = msg.get("id").and_then(Value::as_u64)
            && let Some(tx) = pending.lock().unwrap().remove(&id)
        {
            let _ = tx.send(Ok(msg));
        }
        if buf.capacity() > 64 * 1024 {
            buf = Vec::new();
        }
    }
    dead.store(true, Ordering::SeqCst);
    let waiters: Vec<_> = pending.lock().unwrap().drain().map(|(_, tx)| tx).collect();
    for tx in waiters {
        let _ = tx.send(Err(Error::Other(reason.into())));
    }
}

#[cfg(test)]
mod tests {
    use std::env::consts::EXE_SUFFIX;
    use std::fs;
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::git::testutil::Sandbox;
    use crate::plugins::{self, Cmd, Scope, accept, install, list, set_on, spec};
    use crate::secrets;

    fn setup(sb: &Sandbox, id: &str, toml: &str) -> Plugin {
        setup_in(sb, &Scope::Global, id, toml)
    }

    fn setup_in(sb: &Sandbox, scope: &Scope, id: &str, toml: &str) -> Plugin {
        let bin = sb.path("bin");
        fs::create_dir_all(&bin).unwrap();
        let mcp = bin.join(format!("fake-mcp{EXE_SUFFIX}"));
        if !mcp.exists() {
            fs::copy(crate::testutil::fake_mcp(), &mcp).unwrap();
        }
        let pg = bin.join(format!("pg-dev{EXE_SUFFIX}"));
        if !pg.exists() {
            fs::copy(crate::testutil::fake_pg(), &pg).unwrap();
        }
        sb.state.env.write().unwrap().path = bin.display().to_string();
        let tag = match scope {
            Scope::Global => format!("global-{id}"),
            Scope::Workspace(ws) => format!("ws-{ws}-{id}"),
        };
        let src = sb.path("src").join(tag);
        fs::create_dir_all(&src).unwrap();
        fs::write(
            src.join("plugin.toml"),
            format!("detached = 2\nid = \"{id}\"\nname = \"{id}\"\n{toml}"),
        )
        .unwrap();
        let p = install(&sb.state, &src, scope).unwrap();
        set_on(&sb.state, &p, true).unwrap();
        accept(&sb.state, &p).unwrap();
        let ws = match scope {
            Scope::Global => None,
            Scope::Workspace(ws) => Some(ws.as_str()),
        };
        list(&sb.state, ws)
            .unwrap()
            .into_iter()
            .find(|p| p.scope == *scope && p.manifest.id == id)
            .unwrap()
    }

    #[test]
    fn mcp_client_lists_calls_restarts_after_crash_and_times_out() {
        let sb = Sandbox::new();
        sb.state
            .plugin_mcp
            .set_backoff_base(Duration::from_millis(80));
        let p = setup(&sb, "demo", "[mcp]\nrun = [\"fake-mcp\"]\n");
        let cancel = Cancel::default();

        let tools = list_tools(&sb.state, &p, &cancel).unwrap();
        let names: Vec<_> = tools
            .iter()
            .map(|t| (t.name.as_str(), t.read_only))
            .collect();
        assert_eq!(names, [("read_item", true), ("write_item", false)]);

        let read = call_tool(&sb.state, &p, "read_item", json!({"key": "hello"}), &cancel).unwrap();
        assert_eq!(read["content"][0]["text"], "read:hello");
        assert_eq!(read["isError"], false);

        let wrote = call_tool(
            &sb.state,
            &p,
            "write_item",
            json!({"key": "k", "value": "v"}),
            &cancel,
        )
        .unwrap();
        assert_eq!(wrote["content"][0]["text"], "wrote:k=v");

        // Same server process is reused across calls.
        let pid1: u32 = call_tool(&sb.state, &p, "read_item", json!({"key": "pid"}), &cancel)
            .unwrap()["content"][0]["text"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        let pid2: u32 = call_tool(&sb.state, &p, "read_item", json!({"key": "pid"}), &cancel)
            .unwrap()["content"][0]["text"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(pid1, pid2);

        // Stderr log is written outside the plugin folder.
        let log = log_path(&sb.state, &p.scope, &p.manifest.id);
        crate::testutil::eventually("stderr log written", || {
            fs::read_to_string(&log)
                .map(|s| s.contains("fake_mcp ready"))
                .unwrap_or(false)
        });

        // Crash and automatic restart with backoff.
        let crashed = call_tool(&sb.state, &p, "read_item", json!({"key": "crash"}), &cancel);
        assert!(crashed.is_err());
        let start = Instant::now();
        let pid3: u32 = call_tool(&sb.state, &p, "read_item", json!({"key": "pid"}), &cancel)
            .unwrap()["content"][0]["text"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        assert_ne!(pid3, pid1);
        assert!(start.elapsed() >= Duration::from_millis(60));

        // Timeout honors configured duration and call_ended().
        sb.state.plugin_mcp.set_timeout(Duration::from_millis(200));
        let timed_out = call_tool(&sb.state, &p, "read_item", json!({"key": "hang"}), &cancel);
        assert!(timed_out.unwrap_err().to_string().contains("timed out"));

        sb.state.plugin_mcp.set_timeout(Duration::from_secs(10));
        let ended = Arc::new(AtomicBool::new(true));
        let aborted = backend::with_end(&ended, || {
            call_tool(&sb.state, &p, "read_item", json!({"key": "hang"}), &cancel)
        });
        assert!(aborted.unwrap_err().to_string().contains("agent exited"));

        // Disabling stops the running server.
        set_on(&sb.state, &p, false).unwrap();
        crate::testutil::eventually("mcp server stopped on disable", || {
            !crate::testutil::alive(pid3)
        });
    }

    #[test]
    fn secrets_reach_only_their_plugin_mcp_server_env() {
        let sb = Sandbox::new();
        let secret = "outline-secret-9988";
        let a = setup(
            &sb,
            "alpha",
            r#"[mcp]
run = ["fake-mcp"]

[[secrets]]
name = "API_TOKEN"
title = "API token"
required = true

[[secrets]]
name = "API_URL"
title = "API URL"
required = false
default = "https://default.example/api"

[[tabs]]
id = "t"
title = "T"
source = ["pg-dev", "env"]
"#,
        );
        let b = setup(&sb, "beta", "[mcp]\nrun = [\"fake-mcp\"]\n");
        let cancel = Cancel::default();

        // Missing required secret refuses to start.
        let err = list_tools(&sb.state, &a, &cancel).unwrap_err().to_string();
        assert!(err.contains("requires secret API_TOKEN"), "{err}");

        // Save secret for alpha.
        secrets::save_plugin(
            &sb.state,
            &Scope::Global,
            "alpha",
            &[("API_TOKEN".into(), Some(secret.into()))],
        )
        .unwrap();
        assert_eq!(
            secrets::plugin_names(&sb.state, &Scope::Global, "alpha").unwrap(),
            ["API_TOKEN"]
        );
        assert!(secrets::profiles(&sb.state).is_empty());

        // Plaintext secret stays out of settings.json and data/secrets.
        let settings = fs::read_to_string(sb.state.config_dir.join("settings.json")).unwrap();
        assert!(!settings.contains(secret));
        let raw = fs::read(sb.state.data_dir.join("secrets")).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains(secret));

        // Alpha's MCP server receives API_TOKEN and default API_URL.
        let tok = call_tool(
            &sb.state,
            &a,
            "read_item",
            json!({"key": "env:API_TOKEN"}),
            &cancel,
        )
        .unwrap();
        assert_eq!(tok["content"][0]["text"], secret);
        let url = call_tool(
            &sb.state,
            &a,
            "read_item",
            json!({"key": "env:API_URL"}),
            &cancel,
        )
        .unwrap();
        assert_eq!(url["content"][0]["text"], "https://default.example/api");

        // Secret printed to stderr is redacted in the plugin's log file.
        call_tool(
            &sb.state,
            &a,
            "read_item",
            json!({"key": "stderr_env:API_TOKEN"}),
            &cancel,
        )
        .unwrap();
        let log = log_path(&sb.state, &a.scope, &a.manifest.id);
        crate::testutil::eventually("redacted secret logged", || {
            fs::read_to_string(&log)
                .map(|s| s.contains("leaked: [redacted]"))
                .unwrap_or(false)
        });
        assert!(!fs::read_to_string(&log).unwrap().contains(secret));

        // Alpha's tab command does NOT receive API_TOKEN or API_URL.
        let tab_spec = spec(&sb.state, &a, Cmd::Source("t"), sb.dir.path()).unwrap();
        let tab_out = plugins::run(&tab_spec, &cancel).unwrap();
        let names: Vec<String> = serde_json::from_slice(&tab_out.stdout).unwrap();
        assert!(!names.iter().any(|n| n == "API_TOKEN"), "{names:?}");
        assert!(!names.iter().any(|n| n == "API_URL"), "{names:?}");

        // Beta's MCP server does NOT receive alpha's secret.
        let beta_tok = call_tool(
            &sb.state,
            &b,
            "read_item",
            json!({"key": "env:API_TOKEN"}),
            &cancel,
        )
        .unwrap();
        assert_eq!(beta_tok["content"][0]["text"], "");
    }

    #[test]
    fn stop_cancels_stalled_initialize_without_blocking() {
        let sb = Sandbox::new();
        let p = setup(
            &sb,
            "slow",
            "[mcp]\nrun = [\"fake-mcp\", \"--hang-init\"]\n",
        );
        let log = log_path(&sb.state, &p.scope, &p.manifest.id);
        let state = Arc::new(sb.state);
        let started_state = state.clone();
        let started_plugin = p.clone();
        let handle =
            thread::spawn(move || list_tools(&started_state, &started_plugin, &Cancel::default()));

        // The ready line can reach the log in more than one write.
        let read_pid = || {
            let log = fs::read_to_string(&log).ok()?;
            log.split("pid=")
                .nth(1)?
                .split_once('\n')?
                .0
                .trim()
                .parse::<u32>()
                .ok()
        };
        crate::testutil::eventually("stalled server spawned", || read_pid().is_some());
        let pid = read_pid().unwrap();

        let t0 = Instant::now();
        set_on(&state, &p, false).unwrap();
        assert!(
            t0.elapsed() < Duration::from_secs(2),
            "disabling blocked for {:?}",
            t0.elapsed()
        );

        let err = handle.join().unwrap().unwrap_err();
        assert!(matches!(err, Error::Cancelled), "{err}");
        crate::testutil::eventually("stalled mcp server exited", || !crate::testutil::alive(pid));
    }

    #[test]
    fn per_scope_servers_do_not_share_process_and_expand_plugin_dir() {
        let sb = Sandbox::new();
        let ws_a = sb.state.save_workspace("A".into(), None).unwrap();
        let ws_b = sb.state.save_workspace("B".into(), None).unwrap();
        let toml = r#"[mcp]
run = ["fake-mcp", "{plugin_dir}/server.py"]

[[secrets]]
name = "API_TOKEN"
title = "Token"
required = true
"#;
        let a = setup_in(&sb, &Scope::Workspace(ws_a.clone()), "shared", toml);
        let b = setup_in(&sb, &Scope::Workspace(ws_b.clone()), "shared", toml);
        secrets::save_plugin(
            &sb.state,
            &a.scope,
            "shared",
            &[("API_TOKEN".into(), Some("token-for-a".into()))],
        )
        .unwrap();
        secrets::save_plugin(
            &sb.state,
            &b.scope,
            "shared",
            &[("API_TOKEN".into(), Some("token-for-b".into()))],
        )
        .unwrap();
        let cancel = Cancel::default();
        let text = |p: &Plugin, key: &str| {
            call_tool(&sb.state, p, "read_item", json!({"key": key}), &cancel).unwrap()["content"]
                [0]["text"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        assert_ne!(text(&a, "pid"), text(&b, "pid"));
        assert_eq!(text(&a, "env:API_TOKEN"), "token-for-a");
        assert_eq!(text(&b, "env:API_TOKEN"), "token-for-b");
        assert_eq!(text(&a, "cwd"), a.dir.display().to_string());
        let args: Vec<String> = serde_json::from_str(&text(&a, "args")).unwrap();
        assert_eq!(args, [a.dir.join("server.py").display().to_string()]);
    }

    #[test]
    fn tools_allowlist_always_confirm_destructive_hint_and_name_cap() {
        let sb = Sandbox::new();
        let cancel = Cancel::default();
        let too_long = setup(
            &sb,
            "long-srv",
            "[mcp]\nrun = [\"fake-mcp\", \"--long-tool\"]\n",
        );
        let err = test(&sb.state, &too_long, &cancel).unwrap_err().to_string();
        assert!(err.contains("max 36"), "{err}");

        let filtered = setup(
            &sb,
            "filtered",
            r#"[mcp]
run = ["fake-mcp", "--with-destructive", "--long-tool"]
tools = ["read_item", "delete_item"]
always_confirm = ["read_item"]
"#,
        );
        let tools = test(&sb.state, &filtered, &cancel).unwrap();
        let summary: Vec<_> = tools
            .iter()
            .map(|t| (t.name.as_str(), t.read_only, t.always_confirm))
            .collect();
        assert_eq!(
            summary,
            [("read_item", false, true), ("delete_item", false, true)]
        );
        assert!(
            call_tool(
                &sb.state,
                &filtered,
                "write_item",
                json!({"key": "k", "value": "v"}),
                &cancel
            )
            .unwrap_err()
            .to_string()
            .contains("does not expose")
        );
    }

    #[test]
    fn disk_cache_answers_list_tools_without_spawning_until_first_call() {
        let sb = Sandbox::new();
        let cancel = Cancel::default();
        let p = setup(&sb, "cached", "[mcp]\nrun = [\"fake-mcp\"]\n");
        let tested = test(&sb.state, &p, &cancel).unwrap();
        assert_eq!(tested.len(), 2);

        // Stop the running server and delete its stderr log to detect any respawn.
        sb.state.stop_plugin_mcp();
        let log = log_path(&sb.state, &p.scope, &p.manifest.id);
        let _ = fs::remove_file(&log);

        // Both list_tools and tool_info answer from disk cache without spawning the server.
        assert_eq!(list_tools(&sb.state, &p, &cancel).unwrap(), tested);
        assert!(
            tool_info(&sb.state, &p, "read_item", &cancel)
                .unwrap()
                .read_only
        );
        assert!(
            !log.exists(),
            "server should not spawn while disk cache is valid"
        );

        // First tool call starts the server.
        let out = call_tool(&sb.state, &p, "read_item", json!({"key": "ok"}), &cancel).unwrap();
        assert_eq!(out["content"][0]["text"], "read:ok");
        crate::testutil::eventually("server spawned on first call", || log.exists());
    }

    #[test]
    fn mcp_binary_downloads_on_first_use_and_verifies_before_every_spawn() {
        let sb = Sandbox::new();
        let cancel = Cancel::default();
        let f = crate::plugins::catalog::testutil::Fixture::new();
        let bytes = fs::read(crate::testutil::fake_mcp()).unwrap();
        let bin = f.serve_binary("/fake-mcp-bin", &bytes);
        let platform = crate::update::platform();
        let toml = format!(
            "[mcp]\nrun = [\"{{binary}}\"]\n\n[mcp.binary.{platform}]\nurl = {:?}\nsha256 = {:?}\nsize = {}\n",
            bin.url, bin.sha256, bin.size
        );
        let p = setup(&sb, "prebuilt", &toml);
        let cached = crate::plugins::catalog::binary_path(&sb.state.data_dir, &bin.sha256).unwrap();
        assert!(!cached.exists());

        // First spawn downloads, verifies sha256, and serves MCP tools.
        let out = call_tool(&sb.state, &p, "read_item", json!({"key": "bin"}), &cancel).unwrap();
        assert_eq!(out["content"][0]["text"], "read:bin");
        assert!(cached.is_file());

        // Stopping and tampering with the cached binary refuses the next spawn.
        sb.state.stop_plugin_mcp();
        fs::write(&cached, b"tampered").unwrap();
        let err = test(&sb.state, &p, &cancel).unwrap_err();
        assert!(err.to_string().contains("verification"), "{err}");
    }

    #[test]
    fn stdio_reader_tolerates_invalid_utf8_and_drops_oversized_lines() {
        let sb = Sandbox::new();
        sb.state
            .plugin_mcp
            .set_backoff_base(Duration::from_millis(10));
        let p = setup(&sb, "limits", "[mcp]\nrun = [\"fake-mcp\"]\n");
        let cancel = Cancel::default();
        let call = |key: &str| call_tool(&sb.state, &p, "read_item", json!({"key": key}), &cancel);
        let pid = || -> u32 {
            call("pid").unwrap()["content"][0]["text"]
                .as_str()
                .unwrap()
                .parse()
                .unwrap()
        };

        let pid1 = pid();
        assert_eq!(
            call("invalid_utf8").unwrap()["content"][0]["text"],
            "bad:\u{FFFD}ok"
        );
        assert_eq!(pid(), pid1);

        let err = call("oversized").unwrap_err().to_string();
        assert!(err.contains("8 MB"), "{err}");
        crate::testutil::eventually("oversized server stopped", || !crate::testutil::alive(pid1));
        assert_ne!(pid(), pid1);
    }

    #[test]
    fn cancelling_a_tool_call_abandons_the_request_and_keeps_the_server_running() {
        let sb = Sandbox::new();
        let p = setup(&sb, "cancel", "[mcp]\nrun = [\"fake-mcp\"]\n");
        let Sandbox { dir: _dir, state } = sb;
        let state = Arc::new(state);
        let log = log_path(&state, &p.scope, &p.manifest.id);
        let pid = || -> u32 {
            call_tool(
                &state,
                &p,
                "read_item",
                json!({"key": "pid"}),
                &Cancel::default(),
            )
            .unwrap()["content"][0]["text"]
                .as_str()
                .unwrap()
                .parse()
                .unwrap()
        };
        let pid1 = pid();

        let cancel = Cancel::default();
        let worker_state = state.clone();
        let worker_plugin = p.clone();
        let flag = cancel.clone();
        let handle = thread::spawn(move || {
            call_tool(
                &worker_state,
                &worker_plugin,
                "read_item",
                json!({"key": "wait_cancel"}),
                &flag,
            )
        });
        crate::testutil::eventually("mcp call waiting", || {
            fs::read_to_string(&log)
                .map(|s| s.contains("fake_mcp waiting"))
                .unwrap_or(false)
        });
        cancel.store(true, Ordering::SeqCst);
        let err = handle.join().unwrap().unwrap_err();
        assert!(matches!(err, Error::Cancelled), "{err}");
        crate::testutil::eventually("mcp server notified of cancel", || {
            fs::read_to_string(&log)
                .map(|s| s.contains("fake_mcp cancelled"))
                .unwrap_or(false)
        });
        assert_eq!(pid(), pid1);
        state.stop_plugin_mcp();
    }
}

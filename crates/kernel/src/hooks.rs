//! Event hooks for consented plugins, observing kernel state transitions in desktop and headless modes.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use detached_core::council::record::{self as council_record, End as CouncilEnd, Gate};
use detached_core::error::Error;
use detached_core::host::Judged;
use detached_core::plugins::{self, Hook, Plugin, State};
use detached_core::sessions::finish::{Record as FinishRecord, Summary, Target as FinishTarget};
use detached_core::state::{AppState, Cancel};
use detached_core::types::{MergeRequest, MrFilter, MrState, Pipeline, PipelineStatus, Project};
use detached_core::{api, os};
use futures::channel::oneshot;
use gpui::{App, Global};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::activity::{Activity, Level, Notice, ToastAction, ToastSignal};
use crate::blocking;
use crate::calls::{ForgeView, ScopeId};
use crate::forge::Listed;
use crate::inbox;
use crate::invalidate;
use crate::resource::On;
use crate::workspace::Workspace;

const HOOK_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_CONCURRENT: usize = 4;
const DEDUP_CAP: usize = 1000;
const LOG_TAIL_BYTES: usize = 4096;
const MAX_FAILED_JOBS: usize = 10;
const DETAIL_CAP: usize = 240;

struct CapMap<K, V> {
    map: HashMap<K, V>,
    order: VecDeque<K>,
    cap: usize,
}

impl<K: Eq + Hash + Clone, V> CapMap<K, V> {
    fn new(cap: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            cap,
        }
    }

    fn get(&self, key: &K) -> Option<&V> {
        self.map.get(key)
    }

    fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        self.map.get_mut(key)
    }

    fn insert(&mut self, key: K, value: V) -> Option<V> {
        if let Some(slot) = self.map.get_mut(&key) {
            return Some(std::mem::replace(slot, value));
        }
        if self.map.len() >= self.cap
            && let Some(old) = self.order.pop_front()
        {
            self.map.remove(&old);
        }
        self.order.push_back(key.clone());
        self.map.insert(key, value)
    }

    fn insert_new(&mut self, key: K) -> bool
    where
        V: Default,
    {
        if self.map.contains_key(&key) {
            return false;
        }
        self.insert(key, V::default());
        true
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.len()
    }
}

enum SeenMr {
    Full(Box<MergeRequest>),
    MergedOnly,
}

impl SeenMr {
    fn merged(&self) -> bool {
        match self {
            Self::Full(mr) => mr.state == MrState::Merged,
            Self::MergedOnly => true,
        }
    }
}

struct QueuedHook {
    core: Arc<AppState>,
    workspace: String,
    repo: Option<String>,
    cwd: PathBuf,
    event: &'static str,
    plugin: Plugin,
    hook_id: String,
    stdin: Vec<u8>,
}

struct ActiveHook {
    scope: plugins::Scope,
    plugin_id: String,
    cancel: Cancel,
    done: oneshot::Receiver<()>,
}

struct Hooks {
    fired_pipelines: CapMap<(String, String, String, u64), ()>,
    seen_mrs: CapMap<(String, String, u64), SeenMr>,
    mr_primed: CapMap<(String, bool), ()>,
    mr_max_seen: CapMap<(String, String), u64>,
    fired_finishes: CapMap<String, ()>,
    running: usize,
    queue: VecDeque<QueuedHook>,
    active: HashMap<u64, ActiveHook>,
    next_id: u64,
    quitting: bool,
}

impl Default for Hooks {
    fn default() -> Self {
        Self {
            fired_pipelines: CapMap::new(DEDUP_CAP),
            seen_mrs: CapMap::new(DEDUP_CAP),
            mr_primed: CapMap::new(DEDUP_CAP),
            mr_max_seen: CapMap::new(DEDUP_CAP),
            fired_finishes: CapMap::new(DEDUP_CAP),
            running: 0,
            queue: VecDeque::new(),
            active: HashMap::new(),
            next_id: 0,
            quitting: false,
        }
    }
}

impl Hooks {
    fn bump_mr_max(&mut self, proj: (String, String), number: u64) {
        if let Some(cur) = self.mr_max_seen.get_mut(&proj) {
            *cur = (*cur).max(number);
        } else {
            self.mr_max_seen.insert(proj, number);
        }
    }
}

impl Global for Hooks {}

pub(crate) fn init(cx: &mut App) {
    cx.set_global(Hooks::default());
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HookOutput {
    notice: Option<HookNotice>,
    inbox: Option<HookInbox>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HookNotice {
    #[serde(default)]
    level: String,
    title: String,
    body: Option<String>,
    url: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HookInbox {
    session: String,
    text: String,
}

fn repo_name(repo: &str) -> String {
    Path::new(repo)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn repo_branch(workspace: &str, repo: &str, cx: &App) -> Option<String> {
    let scope = ScopeId::local(workspace.to_string());
    Workspace::try_get(cx)?
        .repo_in(&scope, repo)?
        .read(cx)
        .status
        .as_ref()?
        .as_ref()
        .ok()?
        .branch
        .clone()
}

fn event_base(
    event: &str,
    workspace: &str,
    repo: Option<&str>,
    branch: Option<&str>,
    sha: Option<&str>,
) -> serde_json::Map<String, Value> {
    let mut map = serde_json::Map::new();
    map.insert("event".into(), json!(event));
    map.insert("at".into(), json!(os::now()));
    if !workspace.is_empty() {
        map.insert("workspace".into(), json!(workspace));
    }
    if let Some(repo) = repo.filter(|r| !r.is_empty()) {
        map.insert("repo".into(), json!(repo));
        map.insert("repoName".into(), json!(repo_name(repo)));
    }
    if let Some(branch) = branch.filter(|b| !b.is_empty()) {
        map.insert("branch".into(), json!(branch));
    }
    if let Some(sha) = sha.filter(|s| !s.is_empty()) {
        map.insert("sha".into(), json!(sha));
    }
    map
}

fn matching_hooks(
    core: &AppState,
    ws: Option<&str>,
    event: &str,
    branch: Option<&str>,
) -> Vec<(Plugin, Hook)> {
    let Ok(all) = plugins::list(core, ws) else {
        return Vec::new();
    };
    all.into_iter()
        .filter(|p| !p.shadowed && p.state == State::On)
        .flat_map(|p| {
            let hooks: Vec<Hook> = p
                .manifest
                .hooks
                .iter()
                .filter(|h| h.matches(event, branch))
                .cloned()
                .collect();
            hooks.into_iter().map(move |h| (p.clone(), h))
        })
        .collect()
}

fn hook_cwd(core: &AppState, ws: Option<&str>, repo: Option<&str>) -> PathBuf {
    if let Some(repo) = repo.filter(|r| !r.is_empty()) {
        let p = PathBuf::from(repo);
        if p.is_dir() {
            return p;
        }
    }
    if let Some(ws) = ws
        && let Some(folder) = core
            .get_settings()
            .workspaces
            .iter()
            .find(|w| w.id == ws)
            .and_then(|w| w.folders.first())
    {
        let p = PathBuf::from(folder);
        if p.is_dir() {
            return p;
        }
    }
    core.data_dir.clone()
}

fn fire(
    workspace: &str,
    event: &'static str,
    repo: Option<&str>,
    branch: Option<&str>,
    payload: Value,
    cx: &mut App,
) {
    if cx.try_global::<Hooks>().is_none_or(|h| h.quitting) {
        return;
    }
    let core = crate::core(cx).clone();
    let ws = (!workspace.is_empty()).then(|| workspace.to_string());
    let ws_name = workspace.to_string();
    let repo_owned = repo.map(str::to_owned);
    let branch_owned = branch.map(str::to_owned);
    crate::spawn(cx, async move |cx| {
        let (c, w, r, b) = (
            core.clone(),
            ws.clone(),
            repo_owned.clone(),
            branch_owned.clone(),
        );
        let prepared = cx
            .update(|cx| {
                blocking::run(cx, move || {
                    let matches = matching_hooks(&c, w.as_deref(), event, b.as_deref());
                    if matches.is_empty() {
                        return None;
                    }
                    let cwd = hook_cwd(&c, w.as_deref(), r.as_deref());
                    Some((matches, cwd))
                })
            })
            .await;
        let Some((matches, cwd)) = prepared else {
            return;
        };
        cx.update(|cx| {
            enqueue_matches(core, ws_name, repo_owned, cwd, event, matches, payload, cx)
        });
    })
    .detach();
}

#[allow(clippy::too_many_arguments)]
fn enqueue_matches(
    core: Arc<AppState>,
    workspace: String,
    repo: Option<String>,
    cwd: PathBuf,
    event: &'static str,
    matches: Vec<(Plugin, Hook)>,
    payload: Value,
    cx: &mut App,
) {
    let Ok(stdin) = serde_json::to_vec(&payload) else {
        return;
    };
    if !cx.has_global::<Hooks>() {
        return;
    }
    {
        let hooks = cx.global_mut::<Hooks>();
        if hooks.quitting {
            return;
        }
        for (plugin, hook) in matches {
            hooks.queue.push_back(QueuedHook {
                core: core.clone(),
                workspace: workspace.clone(),
                repo: repo.clone(),
                cwd: cwd.clone(),
                event,
                plugin,
                hook_id: hook.id,
                stdin: stdin.clone(),
            });
        }
    }
    drain_queue(cx);
}

fn drain_queue(cx: &mut App) {
    loop {
        if !cx.has_global::<Hooks>() {
            return;
        }
        let next = {
            let hooks = cx.global_mut::<Hooks>();
            if hooks.quitting || hooks.running >= MAX_CONCURRENT {
                return;
            }
            let Some(job) = hooks.queue.pop_front() else {
                return;
            };
            hooks.running += 1;
            let id = hooks.next_id;
            hooks.next_id += 1;
            let cancel = Cancel::default();
            let (done_tx, done_rx) = oneshot::channel();
            hooks.active.insert(
                id,
                ActiveHook {
                    scope: job.plugin.scope.clone(),
                    plugin_id: job.plugin.manifest.id.clone(),
                    cancel: cancel.clone(),
                    done: done_rx,
                },
            );
            (id, cancel, done_tx, job)
        };
        spawn_hook(next.0, next.1, next.2, next.3, cx);
    }
}

fn spawn_hook(
    id: u64,
    cancel: Cancel,
    done_tx: oneshot::Sender<()>,
    job: QueuedHook,
    cx: &mut App,
) {
    crate::spawn(cx, async move |cx| {
        let (core_run, plugin_run, hook_id, cwd_run, stdin_run) = (
            job.core.clone(),
            job.plugin.clone(),
            job.hook_id.clone(),
            job.cwd.clone(),
            job.stdin,
        );
        let (res, duration_ms) = cx
            .update(|cx| {
                blocking::run(cx, move || {
                    let start = Instant::now();
                    let res = plugins::execute_hook(
                        &core_run,
                        &plugin_run,
                        &hook_id,
                        &cwd_run,
                        stdin_run,
                        HOOK_TIMEOUT,
                        &cancel,
                    );
                    let _ = done_tx.send(());
                    (res, start.elapsed().as_millis() as u64)
                })
            })
            .await;
        let quitting = cx.update(|cx| {
            let quitting = if cx.has_global::<Hooks>() {
                let hooks = cx.global_mut::<Hooks>();
                hooks.running = hooks.running.saturating_sub(1);
                hooks.active.remove(&id);
                hooks.quitting
            } else {
                true
            };
            drain_queue(cx);
            quitting
        });
        if quitting || matches!(res, Err(Error::Cancelled)) {
            return;
        }
        let (exit, detail) = cx
            .update(|cx| handle_output(&job.workspace, job.repo.as_deref(), &job.plugin, res, cx));
        let (core_log, scope_log, id_log, hook_log) = (
            job.core.clone(),
            job.plugin.scope.clone(),
            job.plugin.manifest.id.clone(),
            job.hook_id.clone(),
        );
        let event = job.event;
        let _ = cx
            .update(|cx| {
                blocking::run(cx, move || {
                    plugins::log_hook_run(
                        &core_log,
                        &scope_log,
                        &id_log,
                        plugins::HookRun {
                            event,
                            hook: &hook_log,
                            exit,
                            duration_ms,
                            detail: detail.as_deref(),
                        },
                    )
                })
            })
            .await;
        cx.update(|cx| match &job.plugin.scope {
            plugins::Scope::Global => invalidate::publish_local(cx, On::PluginLog),
            plugins::Scope::Workspace(ws) => {
                invalidate::publish(cx, &ScopeId::local(ws.clone()), [On::PluginLog].into())
            }
        });
    })
    .detach();
}

pub(crate) fn cancel_plugin(scope: &plugins::Scope, plugin_id: &str, cx: &mut App) {
    if !cx.has_global::<Hooks>() {
        return;
    }
    let hooks = cx.global_mut::<Hooks>();
    hooks
        .queue
        .retain(|job| &job.plugin.scope != scope || job.plugin.manifest.id != plugin_id);
    for active in hooks.active.values() {
        if &active.scope == scope && active.plugin_id == plugin_id {
            active.cancel.store(true, Ordering::SeqCst);
        }
    }
}

pub(crate) fn cancel_all(cx: &mut App) -> Vec<oneshot::Receiver<()>> {
    if !cx.has_global::<Hooks>() {
        return Vec::new();
    }
    let hooks = cx.global_mut::<Hooks>();
    hooks.quitting = true;
    hooks.queue.clear();
    hooks
        .active
        .drain()
        .map(|(_, active)| {
            active.cancel.store(true, Ordering::SeqCst);
            active.done
        })
        .collect()
}

fn handle_output(
    workspace: &str,
    repo: Option<&str>,
    plugin: &Plugin,
    res: detached_core::error::Result<plugins::Output>,
    cx: &mut App,
) -> (Option<i32>, Option<String>) {
    let out = match res {
        Ok(out) => out,
        Err(e) => return (None, Some(clip(&e.to_string(), DETAIL_CAP))),
    };
    let mut notes = Vec::new();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let trimmed = stdout.trim();
    if !trimmed.is_empty() {
        match serde_json::from_str::<HookOutput>(trimmed) {
            Ok(parsed) => {
                if let Some(notice) = parsed.notice {
                    route_notice(notice, cx);
                }
                if let Some(item) = parsed.inbox
                    && let Some(warn) = route_inbox(workspace, repo, &plugin.manifest.id, item, cx)
                {
                    notes.push(warn);
                }
            }
            Err(_) => notes.push(clip(trimmed, DETAIL_CAP)),
        }
    }
    let stderr = out.stderr.trim();
    if !stderr.is_empty() {
        notes.push(format!("stderr: {}", clip(stderr, DETAIL_CAP)));
    }
    let detail = (!notes.is_empty()).then(|| notes.join(" | "));
    (out.code, detail)
}

fn route_notice(n: HookNotice, cx: &mut App) {
    if n.title.trim().is_empty() {
        return;
    }
    let (level, signal) = match n.level.to_ascii_lowercase().as_str() {
        "warn" | "warning" => (Level::Warn, Some(ToastSignal::Wait)),
        "error" => (Level::Error, Some(ToastSignal::Fail)),
        _ => (Level::Info, None),
    };
    let action = n
        .url
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
        .map(|u| ("Open".into(), ToastAction::Url(u)));
    Activity::global(cx).update(cx, |a, cx| {
        a.notify(
            Notice {
                level,
                signal,
                title: n.title,
                body: n.body.filter(|b| !b.is_empty()),
                action,
                ..Notice::default()
            },
            cx,
        );
    });
}

fn route_inbox(
    workspace: &str,
    repo: Option<&str>,
    plugin_id: &str,
    item: HookInbox,
    cx: &mut App,
) -> Option<String> {
    if item.text.trim().is_empty() {
        return None;
    }
    let target = if item.session == "current" {
        match current_session_id(workspace, repo, cx) {
            Some(id) => id,
            None => return Some("inbox target \"current\" had no active session".into()),
        }
    } else if item.session.trim().is_empty() {
        return Some("inbox target session was empty".into());
    } else {
        item.session
    };
    let done = inbox::deliver_plugin(cx, plugin_id, target, item.text);
    cx.spawn(async move |_| {
        let _ = done.await;
    })
    .detach();
    None
}

fn current_session_id(workspace: &str, repo: Option<&str>, cx: &App) -> Option<String> {
    if let Some(w) = Workspace::try_get(cx)
        && w.scope().id().is_local()
        && let Some(crate::doc::Doc::Chat { repo: chat_repo, n }) = w.shown()
        && let Some(chat) = crate::chat::find(w.scope().id(), w.session_id(), chat_repo, *n, cx)
        && let Some(id) = chat.read(cx).current().and_then(|s| s.read(cx).id.clone())
    {
        return Some(id);
    }
    let live: Vec<_> = crate::session::all(cx)
        .filter_map(|s| {
            let s = s.read(cx);
            (s.workspace().is_local()
                && s.who.council.is_none()
                && !matches!(s.state, crate::session::State::Ended(_)))
            .then(|| {
                (
                    s.workspace().workspace.clone(),
                    s.spec.repo.clone(),
                    s.id.clone(),
                )
            })
        })
        .filter_map(|(ws, r, id)| Some((ws, r, id?)))
        .collect();
    if let Some(repo) = repo
        && let Some((_, _, id)) = live.iter().rev().find(|(_, r, _)| r == repo)
    {
        return Some(id.clone());
    }
    if !workspace.is_empty()
        && let Some((_, _, id)) = live.iter().rev().find(|(ws, _, _)| ws == workspace)
    {
        return Some(id.clone());
    }
    live.last().map(|(_, _, id)| id.clone())
}

fn clip(text: &str, max: usize) -> String {
    let single = text.replace(['\r', '\n'], " ");
    if single.len() <= max {
        single
    } else {
        format!("{}…", &single[..single.floor_char_boundary(max)])
    }
}

fn tail_utf8(text: &str, max: usize) -> String {
    let trimmed = text.trim();
    if trimmed.len() <= max {
        return trimmed.to_string();
    }
    let mut start = trimmed.len() - max;
    while !trimmed.is_char_boundary(start) {
        start += 1;
    }
    trimmed[start..].to_string()
}

pub(crate) fn session_started(
    workspace: &str,
    repo: &str,
    session_id: Option<&str>,
    workset: Option<&str>,
    provider: &str,
    worker: bool,
    cx: &mut App,
) {
    let branch = repo_branch(workspace, repo, cx);
    let mut map = event_base(
        "session.started",
        workspace,
        Some(repo),
        branch.as_deref(),
        None,
    );
    map.insert(
        "session".into(),
        json!({
            "id": session_id,
            "workset": workset,
            "provider": provider,
            "worker": worker,
        }),
    );
    fire(
        workspace,
        "session.started",
        Some(repo),
        branch.as_deref(),
        Value::Object(map),
        cx,
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn session_waiting(
    workspace: &str,
    repo: &str,
    session_id: Option<&str>,
    workset: Option<&str>,
    ask_id: &str,
    title: &str,
    question: bool,
    cx: &mut App,
) {
    let branch = repo_branch(workspace, repo, cx);
    let mut map = event_base(
        "session.waiting",
        workspace,
        Some(repo),
        branch.as_deref(),
        None,
    );
    map.insert(
        "session".into(),
        json!({
            "id": session_id,
            "workset": workset,
            "askId": ask_id,
            "title": title,
            "question": question,
        }),
    );
    fire(
        workspace,
        "session.waiting",
        Some(repo),
        branch.as_deref(),
        Value::Object(map),
        cx,
    );
}

pub(crate) fn session_finished(
    workspace: &str,
    repo: Option<&str>,
    session_id: Option<&str>,
    workset: Option<&str>,
    reason: Option<&str>,
    summary: Option<&Summary>,
    cx: &mut App,
) {
    let branch = repo.and_then(|r| repo_branch(workspace, r, cx));
    let mut map = event_base("session.finished", workspace, repo, branch.as_deref(), None);
    let mut session = serde_json::Map::new();
    if let Some(id) = session_id {
        session.insert("id".into(), json!(id));
    }
    if let Some(ws) = workset {
        session.insert("workset".into(), json!(ws));
    }
    if let Some(reason) = reason {
        session.insert("reason".into(), json!(reason));
    }
    if let Some(s) = summary {
        session.insert(
            "summary".into(),
            json!({
                "goal": s.goal,
                "outcome": s.outcome,
                "checks": s.checks,
                "remaining": s.remaining,
            }),
        );
    }
    map.insert("session".into(), Value::Object(session));
    fire(
        workspace,
        "session.finished",
        repo,
        branch.as_deref(),
        Value::Object(map),
        cx,
    );
}

pub(crate) fn finish_completed(workspace: &str, record: &FinishRecord, cx: &mut App) {
    if !cx
        .default_global::<Hooks>()
        .fired_finishes
        .insert_new(record.id.clone())
    {
        return;
    }
    let workset = match &record.target {
        FinishTarget::Session(id) => Some(id.as_str()),
        FinishTarget::Workspace => None,
    };
    let repo = workset.and_then(|id| {
        let scope = ScopeId::local(workspace.to_string());
        Workspace::try_get(cx)?
            .sessions_in(&scope)
            .iter()
            .find(|s| s.id == id)
            .and_then(|s| s.members.first())
            .map(|m| m.repo.clone())
    });
    session_finished(
        workspace,
        repo.as_deref(),
        None,
        workset,
        Some("finished"),
        Some(&record.summary),
        cx,
    );
}

fn mr_payload(event: &str, workspace: &str, repo: &str, mr: &MergeRequest) -> Value {
    let mut map = event_base(
        event,
        workspace,
        Some(repo),
        Some(&mr.source_branch),
        Some(&mr.head_sha),
    );
    map.insert(
        "mr".into(),
        json!({
            "number": mr.number,
            "title": mr.title,
            "author": mr.author,
            "sourceBranch": mr.source_branch,
            "targetBranch": mr.target_branch,
            "draft": mr.draft,
            "url": mr.web_url,
            "project": { "host": mr.target_project.host, "path": mr.target_project.path },
        }),
    );
    Value::Object(map)
}

pub(crate) fn mr_opened(workspace: &str, repo: &str, mr: &MergeRequest, cx: &mut App) {
    let hooks = cx.default_global::<Hooks>();
    hooks.bump_mr_max(
        (
            mr.target_project.host.clone(),
            mr.target_project.path.clone(),
        ),
        mr.number,
    );
    let key = (
        mr.target_project.host.clone(),
        mr.target_project.path.clone(),
        mr.number,
    );
    hooks
        .seen_mrs
        .insert(key, SeenMr::Full(Box::new(mr.clone())));
    let payload = mr_payload("mr.opened", workspace, repo, mr);
    fire(
        workspace,
        "mr.opened",
        Some(repo),
        Some(&mr.source_branch),
        payload,
        cx,
    );
}

pub(crate) fn mr_merged(workspace: &str, repo: &str, project: &Project, number: u64, cx: &mut App) {
    let hooks = cx.default_global::<Hooks>();
    hooks.bump_mr_max((project.host.clone(), project.path.clone()), number);
    let key = (project.host.clone(), project.path.clone(), number);
    let known = match hooks.seen_mrs.get_mut(&key) {
        Some(prev) if prev.merged() => return,
        Some(slot) => match std::mem::replace(slot, SeenMr::MergedOnly) {
            SeenMr::Full(mr) => Some(*mr),
            SeenMr::MergedOnly => return,
        },
        None => {
            hooks.seen_mrs.insert(key, SeenMr::MergedOnly);
            None
        }
    };
    if let Some(mr) = known {
        let payload = mr_payload("mr.merged", workspace, repo, &mr);
        fire(
            workspace,
            "mr.merged",
            Some(repo),
            Some(&mr.source_branch),
            payload,
            cx,
        );
        return;
    }
    let branch = repo_branch(workspace, repo, cx);
    let mut map = event_base("mr.merged", workspace, Some(repo), branch.as_deref(), None);
    map.insert(
        "mr".into(),
        json!({
            "number": number,
            "project": { "host": project.host, "path": project.path },
        }),
    );
    fire(
        workspace,
        "mr.merged",
        Some(repo),
        branch.as_deref(),
        Value::Object(map),
        cx,
    );
}

pub(crate) fn observe_forge(
    workspace: &str,
    repo: &str,
    filter: Option<&MrFilter>,
    view: &ForgeView,
    cx: &mut App,
) {
    match view {
        ForgeView::Pipelines(list) => observe_pipelines(workspace, repo, list, cx),
        ForgeView::Mrs(Listed::Mrs(mrs)) => observe_mrs(workspace, repo, filter, mrs, cx),
        ForgeView::CurrentMr(Some(mr)) => {
            observe_mrs(workspace, repo, None, std::slice::from_ref(mr), cx)
        }
        ForgeView::Mr(detail) => {
            observe_mrs(workspace, repo, None, std::slice::from_ref(&detail.mr), cx)
        }
        _ => {}
    }
}

fn observe_mrs(
    workspace: &str,
    repo: &str,
    filter: Option<&MrFilter>,
    mrs: &[MergeRequest],
    cx: &mut App,
) {
    let hooks = cx.default_global::<Hooks>();
    let can_detect_opened = match filter {
        Some(MrFilter::Open) => !hooks.mr_primed.insert_new((repo.to_string(), false)),
        Some(MrFilter::All) => !hooks.mr_primed.insert_new((repo.to_string(), true)),
        _ => false,
    };
    let mut prev_max: HashMap<(String, String), u64> = HashMap::new();
    for mr in mrs {
        let proj = (
            mr.target_project.host.clone(),
            mr.target_project.path.clone(),
        );
        prev_max
            .entry(proj.clone())
            .or_insert_with(|| hooks.mr_max_seen.get(&proj).copied().unwrap_or(0));
    }
    let mut opened = Vec::new();
    let mut merged = Vec::new();
    for mr in mrs {
        let proj = (
            mr.target_project.host.clone(),
            mr.target_project.path.clone(),
        );
        let max_before = prev_max.get(&proj).copied().unwrap_or(0);
        hooks.bump_mr_max(proj, mr.number);
        let key = (
            mr.target_project.host.clone(),
            mr.target_project.path.clone(),
            mr.number,
        );
        let next = if mr.state == MrState::Merged {
            SeenMr::MergedOnly
        } else {
            SeenMr::Full(Box::new(mr.clone()))
        };
        let prev = hooks.seen_mrs.insert(key, next);
        if can_detect_opened
            && prev.is_none()
            && mr.state == MrState::Open
            && mr.number > max_before
        {
            opened.push(mr.clone());
        } else if prev.is_some_and(|p| !p.merged()) && mr.state == MrState::Merged {
            merged.push(mr.clone());
        }
    }
    for mr in opened {
        let payload = mr_payload("mr.opened", workspace, repo, &mr);
        fire(
            workspace,
            "mr.opened",
            Some(repo),
            Some(&mr.source_branch),
            payload,
            cx,
        );
    }
    for mr in merged {
        let payload = mr_payload("mr.merged", workspace, repo, &mr);
        fire(
            workspace,
            "mr.merged",
            Some(repo),
            Some(&mr.source_branch),
            payload,
            cx,
        );
    }
}

pub(crate) fn observe_pipelines(workspace: &str, repo: &str, list: &[Pipeline], cx: &mut App) {
    let mut latest: BTreeMap<(&str, &str, &str, Option<u64>), &Pipeline> = BTreeMap::new();
    for p in list {
        let key = (
            p.project.host.as_str(),
            p.project.path.as_str(),
            p.ref_.as_str(),
            p.workflow_id,
        );
        latest
            .entry(key)
            .and_modify(|cur| {
                if (p.created, p.id) > (cur.created, cur.id) {
                    *cur = p;
                }
            })
            .or_insert(p);
    }
    let mut to_fire = Vec::new();
    {
        let hooks = cx.default_global::<Hooks>();
        for p in latest.into_values() {
            if p.status != PipelineStatus::Failed {
                continue;
            }
            let edge = (
                p.project.host.clone(),
                p.project.path.clone(),
                p.ref_.clone(),
                p.id,
            );
            if hooks.fired_pipelines.insert_new(edge) {
                to_fire.push(p.clone());
            }
        }
    }
    for pipeline in to_fire {
        fire_pipeline_failed(workspace.to_string(), repo.to_string(), pipeline, cx);
    }
}

fn fire_pipeline_failed(workspace: String, repo: String, pipeline: Pipeline, cx: &mut App) {
    if cx.try_global::<Hooks>().is_none_or(|h| h.quitting) {
        return;
    }
    let core = crate::core(cx).clone();
    let ws = (!workspace.is_empty()).then(|| workspace.clone());
    crate::spawn(cx, async move |cx| {
        let (c, w, r, p) = (core.clone(), ws.clone(), repo.clone(), pipeline.clone());
        let prepared = cx
            .update(|cx| {
                blocking::run(cx, move || {
                    let matches =
                        matching_hooks(&c, w.as_deref(), "pipeline.failed", Some(&p.ref_));
                    if matches.is_empty() {
                        return None;
                    }
                    let failed_jobs = fetch_failed_jobs(&c, &r, &p);
                    let cwd = hook_cwd(&c, w.as_deref(), Some(&r));
                    Some((matches, failed_jobs, cwd))
                })
            })
            .await;
        let Some((matches, failed_jobs, cwd)) = prepared else {
            return;
        };
        let mut map = event_base(
            "pipeline.failed",
            &workspace,
            Some(&repo),
            Some(&pipeline.ref_),
            Some(&pipeline.sha),
        );
        map.insert(
            "pipeline".into(),
            json!({
                "id": pipeline.id,
                "url": pipeline.web_url,
                "project": { "host": pipeline.project.host, "path": pipeline.project.path },
                "failedJobs": failed_jobs,
            }),
        );
        cx.update(|cx| {
            enqueue_matches(
                core,
                workspace,
                Some(repo),
                cwd,
                "pipeline.failed",
                matches,
                Value::Object(map),
                cx,
            )
        });
    })
    .detach();
}

fn fetch_failed_jobs(core: &AppState, repo: &str, pipeline: &Pipeline) -> Vec<Value> {
    let stages = api::pipeline_jobs(core, repo, &pipeline.project, pipeline.id).unwrap_or_default();
    let mut failed: Vec<(&str, &detached_core::types::Job)> = stages
        .iter()
        .flat_map(|s| s.jobs.iter().map(move |j| (s.name.as_str(), j)))
        .filter(|(_, j)| j.status == PipelineStatus::Failed && !j.allow_failure)
        .collect();
    if failed.is_empty() {
        failed = stages
            .iter()
            .flat_map(|s| s.jobs.iter().map(move |j| (s.name.as_str(), j)))
            .filter(|(_, j)| j.status == PipelineStatus::Failed)
            .collect();
    }
    failed
        .into_iter()
        .take(MAX_FAILED_JOBS)
        .map(|(stage, job)| {
            let log_tail = api::job_log(core, repo, &pipeline.project, job.id, 0)
                .ok()
                .map(|chunk| tail_utf8(&chunk.text, LOG_TAIL_BYTES))
                .unwrap_or_default();
            json!({
                "id": job.id,
                "name": job.name,
                "stage": stage,
                "logTail": log_tail,
            })
        })
        .collect()
}

pub(crate) fn issue_transitioned(
    workspace: &str,
    key: &str,
    transition_id: &str,
    account_id: Option<&str>,
    cx: &mut App,
) {
    let mut map = event_base("issue.transitioned", workspace, None, None, None);
    map.insert(
        "issue".into(),
        json!({
            "key": key,
            "transitionId": transition_id,
            "accountId": account_id,
        }),
    );
    fire(
        workspace,
        "issue.transitioned",
        None,
        None,
        Value::Object(map),
        cx,
    );
}

pub(crate) fn branch_created(workspace: &str, repo: &str, branch: &str, start: &str, cx: &mut App) {
    let mut map = event_base("branch.created", workspace, Some(repo), Some(branch), None);
    map.insert(
        "git".into(),
        json!({
            "branch": branch,
            "start": start,
        }),
    );
    fire(
        workspace,
        "branch.created",
        Some(repo),
        Some(branch),
        Value::Object(map),
        cx,
    );
}

pub(crate) fn council_finished(
    workspace: &str,
    repo: &str,
    run: &str,
    title: &str,
    state: &council_record::State,
    cx: &mut App,
) {
    let branch = state
        .started
        .as_ref()
        .map(|s| s.subject.branch.as_str())
        .filter(|b| !b.is_empty());
    let sha = state
        .started
        .as_ref()
        .map(|s| s.subject.head_sha.as_str())
        .filter(|s| !s.is_empty());
    let degraded = state
        .participants
        .iter()
        .any(|p| p.status == council_record::Status::Degraded);
    let outcome = match &state.ended {
        Some(CouncilEnd::Done { gate: None }) if degraded => "degraded",
        Some(CouncilEnd::Done { gate: None }) => "done",
        Some(CouncilEnd::Done { gate: Some(g) }) if degraded || *g == Gate::Incomplete => {
            "degraded"
        }
        Some(CouncilEnd::Done { gate: Some(_) }) => "done",
        Some(_) | None => "stopped",
    };
    let heads: Vec<_> = state.heads().collect();
    let count = |of: &[Judged]| {
        heads
            .iter()
            .filter(|f| {
                f.unverified.is_none()
                    && f.verdict
                        .as_ref()
                        .is_some_and(|(v, _)| of.contains(&v.verdict))
            })
            .count()
    };
    let confirmed = count(&[Judged::Confirmed]);
    let refined = count(&[Judged::Refined]);
    let pre_existing = count(&[Judged::PreExisting]);
    let rejected = count(&[Judged::Rejected, Judged::Immaterial]);
    let unverified = heads
        .len()
        .saturating_sub(confirmed + refined + pre_existing + rejected);

    let mut map = event_base("council.finished", workspace, Some(repo), branch, sha);
    map.insert(
        "council".into(),
        json!({
            "run": run,
            "title": title,
            "outcome": outcome,
            "verdicts": {
                "confirmed": confirmed,
                "refined": refined,
                "preExisting": pre_existing,
                "rejected": rejected,
                "unverified": unverified,
            },
        }),
    );
    fire(
        workspace,
        "council.finished",
        Some(repo),
        branch,
        Value::Object(map),
        cx,
    );
}

#[cfg(test)]
mod tests {
    use std::env::consts::EXE_SUFFIX;
    use std::fs;

    use detached_core::backend::Mode;
    use detached_core::git::testutil::Sandbox;
    use detached_core::plugins::{self, Scope as PluginScope};
    use detached_core::types::{AccountInput, Provider};
    use detached_forge_fake::{Forge, Job, Kind, Pipeline as FakePipeline, Project, Seed, Status};
    use gpui::TestAppContext;
    use serde_json::{Value, json};

    use super::*;
    use crate::inbox::{CAP, Messages, Wake};
    use crate::resource::Interest;
    use crate::{forge, wait_until};

    fn setup_fake_hook(sb: &Sandbox) {
        let bin = sb.path("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::copy(
            detached_core::testutil::fake_hook(),
            bin.join(format!("fake-hook{EXE_SUFFIX}")),
        )
        .unwrap();
        sb.state.env.write().unwrap().path = bin.display().to_string();
    }

    fn install_ready(sb: &Sandbox, id: &str, toml: &str, extra: &[(&str, &str)]) -> Plugin {
        let src = sb.path(&format!("src/{id}"));
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("plugin.toml"), toml).unwrap();
        for (name, body) in extra {
            fs::write(src.join(name), body).unwrap();
        }
        let installed = plugins::install(&sb.state, &src, &PluginScope::Global).unwrap();
        plugins::set_on(&sb.state, &installed, true).unwrap();
        plugins::accept(&sb.state, &installed).unwrap();
        plugins::active(&sb.state, None, id).unwrap()
    }

    #[gpui::test]
    fn pipeline_failure_fires_once_with_payload_routes_notice_and_inbox_and_logs(
        cx: &mut TestAppContext,
    ) {
        let sb = Sandbox::new();
        setup_fake_hook(&sb);
        let forge = Forge::start().unwrap();
        let repo = sb.path("repos/app");
        fs::create_dir_all(&repo).unwrap();
        sb.git(&repo, &["init", "-q", "-b", "main"]);
        sb.commit(&repo, "f", "x\n", "initial");
        let origin = format!("{}/group/app.git", forge.gitlab());
        sb.git(&repo, &["remote", "add", "origin", &origin]);
        let sha = sb.git(&repo, &["rev-parse", "HEAD"]);
        forge.reset(Seed {
            user: "tester".into(),
            projects: vec![Project {
                forge: Kind::Gitlab,
                path: "group/app".into(),
                default_branch: "main".into(),
                mrs: vec![],
                pipelines: vec![FakePipeline {
                    id: 42,
                    r#ref: "main".into(),
                    sha: sha.clone(),
                    status: Status::Failed,
                    jobs: vec![Job {
                        id: 99,
                        name: "cargo-test".into(),
                        stage: "test".into(),
                        status: Status::Failed,
                        log: "running 1 test\nthread 'pty::closes' panicked at src/pty.rs:10\n"
                            .into(),
                    }],
                    source: None,
                }],
                issues: vec![],
                git: None,
            }],
        });
        api::save_account(
            &sb.state,
            AccountInput {
                id: None,
                provider: Provider::GitlabSelfHosted,
                base_url: forge.gitlab(),
                username: "tester".into(),
                label: "GitLab".into(),
                token: Some("gitlab-token".into()),
            },
        )
        .unwrap();

        let reply = json!({
            "notice": {
                "level": "warn",
                "title": "Posted red CI #42",
                "body": "cargo-test failed",
                "url": "https://slack.example/ci/42"
            },
            "inbox": {
                "session": "sess-1",
                "text": "Pipeline #42 failed on main"
            }
        });
        let events_file = sb.path("ci-events.jsonl");
        let _plugin = install_ready(
            &sb,
            "ci-alert",
            &format!(
                r#"detached = 2
id = "ci-alert"
name = "CI Alert"

[[hooks]]
id = "red-ci"
on = ["pipeline.failed"]
branches = ["main", "release/*"]
run = ["fake-hook", "record", {:?}, "{{plugin_dir}}/reply.json"]
"#,
                events_file.display().to_string()
            ),
            &[("reply.json", &reply.to_string())],
        );

        let Sandbox { dir: _dir, state } = sb;
        let folder = repo.parent().unwrap().display().to_string();
        state.add_folder(None, folder).unwrap();
        let state = Arc::new(state);
        cx.update(|cx| crate::init(state.clone(), cx));
        wait_until(cx, |cx| Workspace::get(cx).current().is_some());

        let held = cx.update(|cx| {
            let current = Workspace::get(cx).current().unwrap().to_string();
            let scope = Workspace::get(cx).scope().clone();
            Interest::new(forge::pipelines(cx, scope, &current, None, false), cx)
        });
        wait_until(cx, |cx| {
            events_file.exists()
                && !Activity::global(cx).read(cx).notices.is_empty()
                && !Messages::get(cx).inbox("sess-1").is_empty()
                && !plugins::read_log(&state, &PluginScope::Global, "ci-alert")
                    .unwrap_or_default()
                    .is_empty()
        });

        let lines: Vec<String> = fs::read_to_string(&events_file)
            .unwrap()
            .lines()
            .map(String::from)
            .collect();
        assert_eq!(lines.len(), 1);
        let ev: Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(ev["event"], "pipeline.failed");
        assert_eq!(ev["repoName"], "app");
        assert_eq!(ev["branch"], "main");
        assert_eq!(ev["sha"], sha);
        assert_eq!(ev["pipeline"]["id"], 42);
        assert_eq!(ev["pipeline"]["failedJobs"][0]["name"], "cargo-test");
        assert_eq!(ev["pipeline"]["failedJobs"][0]["stage"], "test");
        assert!(
            ev["pipeline"]["failedJobs"][0]["logTail"]
                .as_str()
                .unwrap()
                .contains("panicked at")
        );

        cx.read(|cx| {
            let notices = &Activity::global(cx).read(cx).notices;
            let n = notices
                .iter()
                .find(|n| n.title == "Posted red CI #42")
                .unwrap();
            assert_eq!(n.level, Level::Warn);
            assert_eq!(n.body.as_deref(), Some("cargo-test failed"));
            assert_eq!(
                n.action,
                Some((
                    "Open".into(),
                    ToastAction::Url("https://slack.example/ci/42".into())
                ))
            );
            let msgs = Messages::get(cx).inbox("sess-1");
            assert_eq!(msgs.len(), 1);
            assert_eq!(msgs[0].from, "plugin:ci-alert");
            assert_eq!(msgs[0].text, "Pipeline #42 failed on main");
        });

        let log_lines = plugins::read_log(&state, &PluginScope::Global, "ci-alert").unwrap();
        assert_eq!(log_lines.len(), 1);
        assert!(
            log_lines[0].contains("pipeline.failed")
                && log_lines[0].contains("red-ci")
                && log_lines[0].contains("exit 0"),
            "{:?}",
            log_lines[0]
        );

        // A second refresh seeing the same failed pipeline must not fire the hook again.
        cx.update(|cx| held.refresh(cx));
        wait_until(cx, |cx| !held.read(cx).loading());

        // Trigger a sentinel pipeline failure so any duplicate #42 hook task would have run too.
        forge.reset(Seed {
            user: "tester".into(),
            projects: vec![Project {
                forge: Kind::Gitlab,
                path: "group/app".into(),
                default_branch: "main".into(),
                mrs: vec![],
                pipelines: vec![FakePipeline {
                    id: 43,
                    r#ref: "main".into(),
                    sha: sha.clone(),
                    status: Status::Failed,
                    jobs: vec![],
                    source: None,
                }],
                issues: vec![],
                git: None,
            }],
        });
        cx.update(|cx| held.refresh(cx));
        wait_until(cx, |_| {
            plugins::read_log(&state, &PluginScope::Global, "ci-alert")
                .unwrap_or_default()
                .len()
                >= 2
        });
        let ids: Vec<u64> = fs::read_to_string(&events_file)
            .unwrap()
            .lines()
            .map(|l| {
                serde_json::from_str::<Value>(l).unwrap()["pipeline"]["id"]
                    .as_u64()
                    .unwrap()
            })
            .collect();
        assert_eq!(ids, vec![42, 43]);
    }

    fn fake_mr(number: u64, branch: &str, state: MrState) -> MergeRequest {
        let project = detached_core::types::Project {
            host: "gitlab.example".into(),
            path: "group/app".into(),
        };
        MergeRequest {
            provider: Provider::GitlabSelfHosted,
            number,
            title: format!("MR #{number}"),
            description: String::new(),
            state,
            draft: false,
            author: "alice".into(),
            source_project: project.clone(),
            source_branch: branch.into(),
            target_project: project,
            target_branch: "main".into(),
            base_sha: "0000".into(),
            start_sha: String::new(),
            head_sha: format!("sha-{number}"),
            labels: vec![],
            reviewers: vec![],
            approved_by: vec![],
            approved: false,
            approvals_required: None,
            has_conflicts: false,
            blocking: None,
            merge_methods: vec![],
            can_delete_source_branch: true,
            auto_merge: false,
            pipeline: None,
            web_url: format!("https://gitlab.example/group/app/-/merge_requests/{number}"),
            project_url: "https://gitlab.example/group/app".into(),
            updated: 0,
        }
    }

    #[gpui::test]
    fn mr_filters_gate_opened_and_direct_merge_uses_seen_mr(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        setup_fake_hook(&sb);
        let repo = sb.path("repos/app");
        fs::create_dir_all(&repo).unwrap();
        sb.git(&repo, &["init", "-q", "-b", "main"]);
        sb.commit(&repo, "f", "x\n", "initial");
        let events_file = sb.path("mr-events.jsonl");
        let _plugin = install_ready(
            &sb,
            "mr-hook",
            &format!(
                r#"detached = 2
id = "mr-hook"
name = "MR Hook"

[[hooks]]
id = "opened"
on = ["mr.opened"]
run = ["fake-hook", "record", {0:?}, ""]

[[hooks]]
id = "release-merged"
on = ["mr.merged"]
branches = ["release/*"]
run = ["fake-hook", "record", {0:?}, ""]

[[hooks]]
id = "sentinel"
on = ["branch.created"]
run = ["fake-hook", "record", {0:?}, ""]
"#,
                events_file.display().to_string()
            ),
            &[],
        );
        let Sandbox { dir: _dir, state } = sb;
        let folder = repo.parent().unwrap().display().to_string();
        state.add_folder(None, folder).unwrap();
        let state = Arc::new(state);
        cx.update(|cx| crate::init(state.clone(), cx));
        wait_until(cx, |cx| Workspace::get(cx).current().is_some());

        let (ws, repo_str) = cx.read(|cx| {
            let w = Workspace::get(cx);
            (
                w.local_id().workspace.clone(),
                w.current().unwrap().to_string(),
            )
        });
        let mr10 = fake_mr(10, "feat/a", MrState::Open);
        let mr11 = fake_mr(11, "release/1.0", MrState::Open);
        let mr12 = fake_mr(12, "feat/b", MrState::Open);
        let mr13 = fake_mr(13, "feat/c", MrState::Open);
        let mr14 = fake_mr(14, "feat/d", MrState::Open);
        let mr15 = fake_mr(15, "feat/e", MrState::Open);
        let mr4 = fake_mr(4, "feat/old-page2", MrState::Open);
        let mr5 = fake_mr(5, "feat/old-branch", MrState::Open);
        let mr11_merged = fake_mr(11, "release/1.0", MrState::Merged);

        cx.update(|cx| {
            // Mine does not prime Open/All or fire mr.opened.
            observe_forge(
                &ws,
                &repo_str,
                Some(&MrFilter::Mine),
                &ForgeView::Mrs(Listed::Mrs(vec![mr10.clone()])),
                cx,
            );
            // First Open load primes without firing for existing MRs.
            observe_forge(
                &ws,
                &repo_str,
                Some(&MrFilter::Open),
                &ForgeView::Mrs(Listed::Mrs(vec![mr12.clone(), mr11.clone(), mr10.clone()])),
                cx,
            );
            // Single-MR load of an older open MR must never fire mr.opened.
            observe_forge(
                &ws,
                &repo_str,
                None,
                &ForgeView::CurrentMr(Some(mr5.clone())),
                cx,
            );
            // Subsequent Open refresh fires only for numbers > previous max (14, 13), not old #4.
            observe_forge(
                &ws,
                &repo_str,
                Some(&MrFilter::Open),
                &ForgeView::Mrs(Listed::Mrs(vec![
                    mr14.clone(),
                    mr13.clone(),
                    mr12.clone(),
                    mr11.clone(),
                    mr10.clone(),
                    mr4.clone(),
                ])),
                cx,
            );
            // Switching to All for the first time primes All without firing for #15.
            observe_forge(
                &ws,
                &repo_str,
                Some(&MrFilter::All),
                &ForgeView::Mrs(Listed::Mrs(vec![mr15.clone(), mr14.clone()])),
                cx,
            );
            // Direct merge of #11 while checked out on main matches release/* with full metadata.
            mr_merged(&ws, &repo_str, &mr11.target_project, 11, cx);
            // Subsequent forge poll seeing #11 Merged must not double-fire.
            observe_forge(
                &ws,
                &repo_str,
                Some(&MrFilter::All),
                &ForgeView::Mrs(Listed::Mrs(vec![mr11_merged.clone()])),
                cx,
            );
            branch_created(&ws, &repo_str, "sentinel", "main", cx);
        });

        wait_until(cx, |_| {
            plugins::read_log(&state, &PluginScope::Global, "mr-hook")
                .unwrap_or_default()
                .len()
                >= 4
        });
        let events: Vec<Value> = fs::read_to_string(&events_file)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let mut opened: Vec<u64> = events
            .iter()
            .filter(|e| e["event"] == "mr.opened")
            .map(|e| e["mr"]["number"].as_u64().unwrap())
            .collect();
        opened.sort_unstable();
        assert_eq!(opened, vec![13, 14]);

        let merged: Vec<&Value> = events
            .iter()
            .filter(|e| e["event"] == "mr.merged")
            .collect();
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0]["branch"], "release/1.0");
        assert_eq!(merged[0]["sha"], "sha-11");
        assert_eq!(merged[0]["mr"]["number"], 11);
        assert_eq!(merged[0]["mr"]["title"], "MR #11");
        assert_eq!(merged[0]["mr"]["author"], "alice");
        assert_eq!(merged[0]["mr"]["sourceBranch"], "release/1.0");
        assert_eq!(merged[0]["mr"]["targetBranch"], "main");
        assert_eq!(
            merged[0]["mr"]["url"],
            "https://gitlab.example/group/app/-/merge_requests/11"
        );
    }

    #[gpui::test]
    fn plugin_log_invalidates_remote_feeds_and_other_workspaces(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        setup_fake_hook(&sb);
        let events_file = sb.path("log-events.jsonl");
        let _plugin = install_ready(
            &sb,
            "global-hook",
            &format!(
                r#"detached = 2
id = "global-hook"
name = "Global Hook"

[[hooks]]
id = "on-branch"
on = ["branch.created"]
run = ["fake-hook", "record", {:?}, ""]
"#,
                events_file.display().to_string()
            ),
            &[],
        );
        let other_ws = sb.state.save_workspace("Other".into(), None).unwrap();
        let Sandbox { dir: _dir, state } = sb;
        let state = Arc::new(state);
        cx.update(|cx| crate::init(state.clone(), cx));
        wait_until(cx, crate::settings::loaded);

        let ws1 = cx.read(|cx| Workspace::get(cx).local_id().clone());
        let ws2_id = ScopeId::local(other_ws.clone());
        let (tx1, mut rx1) = futures::channel::mpsc::unbounded();
        let (tx2, mut rx2) = futures::channel::mpsc::unbounded();
        let (_c1, _c2, log_in_ws2) = cx.update(|cx| {
            let c1 =
                invalidate::watch_client(ws1.clone(), move |on| _ = tx1.unbounded_send(on), cx);
            let c2 =
                invalidate::watch_client(ws2_id.clone(), move |on| _ = tx2.unbounded_send(on), cx);
            let scope2 = crate::calls::Scope::local(other_ws.clone());
            let log = Interest::new(
                crate::plugins::log(cx, scope2, PluginScope::Global, "global-hook".into()),
                cx,
            );
            (c1, c2, log)
        });
        wait_until(cx, |cx| log_in_ws2.read(cx).value.is_some());
        assert!(cx.read(|cx| log_in_ws2.read(cx).value.as_deref().unwrap().is_empty()));

        cx.update(|cx| branch_created(&ws1.workspace, "/tmp/repo", "feat/y", "main", cx));
        wait_until(cx, |cx| {
            log_in_ws2
                .read(cx)
                .value
                .as_deref()
                .is_some_and(|lines| !lines.is_empty())
        });
        let got1: Vec<On> = std::iter::from_fn(|| rx1.try_recv().ok()).collect();
        let got2: Vec<On> = std::iter::from_fn(|| rx2.try_recv().ok()).collect();
        assert!(got1.contains(&On::PluginLog));
        assert!(got2.contains(&On::PluginLog));

        // Workspace-scoped publish must also forward On::PluginLog on that scope's feed.
        cx.update(|cx| invalidate::publish(cx, &ws1, [On::PluginLog].into()));
        let got1_scoped: Vec<On> = std::iter::from_fn(|| rx1.try_recv().ok()).collect();
        assert!(got1_scoped.contains(&On::PluginLog));
    }

    #[gpui::test]
    fn non_json_output_is_logged_and_plugin_inbox_respects_wake_cap(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        setup_fake_hook(&sb);
        let events_file = sb.path("plain-events.jsonl");
        let _plugin = install_ready(
            &sb,
            "plain-hook",
            &format!(
                r#"detached = 2
id = "plain-hook"
name = "Plain Hook"

[[hooks]]
id = "on-branch"
on = ["branch.created"]
run = ["fake-hook", "record", {:?}, "plain text line"]
"#,
                events_file.display().to_string()
            ),
            &[],
        );
        let Sandbox { dir: _dir, state } = sb;
        let state = Arc::new(state);
        cx.update(|cx| crate::init(state.clone(), cx));

        cx.update(|cx| branch_created("", "/tmp/repo", "feat/x", "main", cx));
        wait_until(cx, |_| {
            events_file.exists()
                && !plugins::read_log(&state, &PluginScope::Global, "plain-hook")
                    .unwrap_or_default()
                    .is_empty()
        });
        let logs = plugins::read_log(&state, &PluginScope::Global, "plain-hook").unwrap();
        assert!(logs[0].contains("plain text line"), "{logs:?}");
        assert!(cx.read(|cx| Activity::global(cx).read(cx).notices.is_empty()));

        for _ in 0..CAP {
            assert!(cx.update(|cx| inbox::spend(cx, "sess-cap", Wake::Plugin, Mode::Full)));
        }
        assert!(!cx.update(|cx| inbox::spend(cx, "sess-cap", Wake::Plugin, Mode::Full)));
    }

    #[gpui::test]
    fn concurrency_cap_limits_running_hooks_to_four_and_queues_rest(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        setup_fake_hook(&sb);
        let active_dir = sb.path("active");
        fs::create_dir_all(&active_dir).unwrap();
        let release = sb.path("release");
        let _plugin = install_ready(
            &sb,
            "gate-hook",
            &format!(
                r#"detached = 2
id = "gate-hook"
name = "Gate Hook"

[[hooks]]
id = "gated"
on = ["branch.created"]
run = ["fake-hook", "gate", {:?}, {:?}]
"#,
                active_dir.display().to_string(),
                release.display().to_string()
            ),
            &[],
        );
        let Sandbox { dir: _dir, state } = sb;
        let state = Arc::new(state);
        cx.update(|cx| crate::init(state.clone(), cx));

        for i in 0..6 {
            cx.update(|cx| branch_created("", "/tmp/repo", &format!("feat/{i}"), "main", cx));
        }

        let active_count = || {
            fs::read_dir(&active_dir)
                .map(|d| d.flatten().count())
                .unwrap_or(0)
        };
        wait_until(cx, |cx| {
            active_count() == MAX_CONCURRENT && cx.global::<Hooks>().queue.len() == 2
        });
        cx.read(|cx| {
            let hooks = cx.global::<Hooks>();
            assert_eq!(hooks.running, MAX_CONCURRENT);
            assert_eq!(hooks.queue.len(), 2);
        });

        fs::write(&release, "go").unwrap();
        wait_until(cx, |cx| {
            plugins::read_log(&state, &PluginScope::Global, "gate-hook")
                .unwrap_or_default()
                .len()
                == 6
                && cx.global::<Hooks>().running == 0
        });
        cx.read(|cx| {
            let hooks = cx.global::<Hooks>();
            assert!(hooks.queue.is_empty());
            assert!(hooks.active.is_empty());
        });
    }

    #[test]
    fn dedup_cap_map_evicts_oldest_entries() {
        let mut map: CapMap<usize, ()> = CapMap::new(DEDUP_CAP);
        for i in 0..(DEDUP_CAP + 25) {
            assert!(map.insert_new(i));
        }
        assert_eq!(map.len(), DEDUP_CAP);
        assert!(map.get(&0).is_none());
        assert!(map.get(&24).is_none());
        assert!(map.get(&25).is_some());
        assert!(!map.insert_new(DEDUP_CAP + 24));
        assert_eq!(map.len(), DEDUP_CAP);
    }

    #[gpui::test]
    fn cancel_all_stops_running_hooks_and_clears_queue(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        setup_fake_hook(&sb);
        let active_dir = sb.path("active");
        fs::create_dir_all(&active_dir).unwrap();
        let release = sb.path("release");
        let _plugin = install_ready(
            &sb,
            "gate-hook",
            &format!(
                r#"detached = 2
id = "gate-hook"
name = "Gate Hook"

[[hooks]]
id = "gated"
on = ["branch.created"]
run = ["fake-hook", "gate", {:?}, {:?}]
"#,
                active_dir.display().to_string(),
                release.display().to_string()
            ),
            &[],
        );
        let Sandbox { dir: _dir, state } = sb;
        let state = Arc::new(state);
        cx.update(|cx| crate::init(state.clone(), cx));

        for i in 0..=MAX_CONCURRENT {
            cx.update(|cx| branch_created("", "/tmp/repo", &format!("feat/{i}"), "main", cx));
        }

        let marker_pids = || -> Vec<u32> {
            fs::read_dir(&active_dir)
                .unwrap()
                .flatten()
                .filter_map(|e| e.file_name().to_str()?.parse().ok())
                .collect()
        };
        wait_until(cx, |cx| {
            let hooks = cx.global::<Hooks>();
            marker_pids().len() == MAX_CONCURRENT
                && hooks.running == MAX_CONCURRENT
                && hooks.queue.len() == 1
        });
        let pids = marker_pids();
        assert_eq!(pids.len(), MAX_CONCURRENT);
        assert!(pids.iter().all(|&pid| detached_core::testutil::alive(pid)));

        let waits = cx.update(cancel_all);
        assert_eq!(waits.len(), MAX_CONCURRENT);
        cx.executor().allow_parking();
        cx.foreground_executor()
            .block_test(futures::future::join_all(waits));
        wait_until(cx, |cx| {
            cx.global::<Hooks>().running == 0
                && pids.iter().all(|&pid| !detached_core::testutil::alive(pid))
        });
        cx.read(|cx| {
            let hooks = cx.global::<Hooks>();
            assert!(hooks.quitting);
            assert!(hooks.queue.is_empty());
            assert!(hooks.active.is_empty());
        });
        assert_eq!(marker_pids().len(), MAX_CONCURRENT);
        assert!(
            plugins::read_log(&state, &PluginScope::Global, "gate-hook")
                .unwrap_or_default()
                .is_empty()
        );
    }
}

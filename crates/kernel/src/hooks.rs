//! Event hooks for consented plugins, observing kernel state transitions in desktop and headless modes.

mod forge;
mod output;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use detached_core::capped::CapMap;
use detached_core::council::record::{self as council_record, Ending};
use detached_core::error::Error;
use detached_core::host::Judged;
use detached_core::os;
use detached_core::plugins::{self, Hook, Plugin, State};
use detached_core::sessions::finish::{Record as FinishRecord, Summary, Target as FinishTarget};
use detached_core::state::{AppState, Cancel};
use futures::channel::oneshot;
use gpui::{App, Global};
use serde_json::{Value, json};

pub(crate) use forge::{mr_merged, mr_opened, observe_forge};
pub(crate) use output::route_inbox;

use forge::SeenMr;
use output::handle_output;

use crate::blocking;
use crate::calls::ScopeId;
use crate::invalidate;
use crate::resource::On;
use crate::workspace::Workspace;

const HOOK_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_CONCURRENT: usize = 4;
const DEDUP_CAP: usize = 1000;

type Slot = (Cancel, oneshot::Sender<()>);

struct ActiveHook {
    scope: plugins::Scope,
    plugin_id: String,
    cancel: Cancel,
    done: oneshot::Receiver<()>,
}

#[derive(Default)]
struct Hooks {
    fired_pipelines: CapMap<(String, String, String, u64), (), DEDUP_CAP>,
    seen_mrs: CapMap<(String, String, u64), SeenMr, DEDUP_CAP>,
    /// Those whose `mr.opened` has run: a list may bring a request before its maker hears of it.
    opened_mrs: CapMap<(String, String, u64), (), DEDUP_CAP>,
    mr_primed: CapMap<(String, bool), (), DEDUP_CAP>,
    mr_max_seen: CapMap<(String, String), u64, DEDUP_CAP>,
    fired_finishes: CapMap<String, (), DEDUP_CAP>,
    active: Vec<ActiveHook>,
    queue: VecDeque<(plugins::Scope, String, oneshot::Sender<Slot>)>,
    quitting: bool,
}

impl Hooks {
    fn bump_mr_max(&mut self, proj: (String, String), number: u64) {
        let max = self
            .mr_max_seen
            .get(&proj)
            .copied()
            .unwrap_or(0)
            .max(number);
        self.mr_max_seen.insert(proj, max);
    }
}

impl Global for Hooks {}

pub(crate) fn init(cx: &mut App) {
    cx.set_global(Hooks::default());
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

pub(super) fn may_have_hooks(ws: Option<&str>, cx: &App) -> bool {
    !crate::settings::Settings::ready(cx)
        || plugins::has_enabled(crate::settings::Settings::get(cx), ws)
        || !crate::plugins::dev_dirs(cx).is_empty()
}

fn matching_hooks(
    core: &AppState,
    ws: Option<&str>,
    event: &str,
    branch: Option<&str>,
) -> Vec<(Plugin, Hook)> {
    if !plugins::has_enabled(&core.get_settings(), ws) && plugins::dev_dirs(core).is_empty() {
        return Vec::new();
    }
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
    let ws = (!workspace.is_empty()).then(|| workspace.to_string());
    if !may_have_hooks(ws.as_deref(), cx) {
        return;
    }
    let core = crate::core(cx).clone();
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
        run_matches(cx, core, ws_name, repo_owned, cwd, event, matches, payload).await;
    })
    .detach();
}

fn acquire_slot(
    scope: &plugins::Scope,
    plugin_id: &str,
    cx: &mut App,
) -> Option<oneshot::Receiver<Slot>> {
    if !cx.has_global::<Hooks>() {
        return None;
    }
    let hooks = cx.global_mut::<Hooks>();
    if hooks.quitting {
        return None;
    }
    let (tx, rx) = oneshot::channel();
    hooks.queue.push_back((scope.clone(), plugin_id.into(), tx));
    wake_queued(hooks);
    Some(rx)
}

fn wake_queued(hooks: &mut Hooks) {
    while !hooks.quitting && hooks.active.len() < MAX_CONCURRENT {
        let Some((scope, plugin_id, tx)) = hooks.queue.pop_front() else {
            break;
        };
        let cancel = Cancel::default();
        let (done_tx, done) = oneshot::channel();
        if tx.send((cancel.clone(), done_tx)).is_ok() {
            hooks.active.push(ActiveHook {
                scope,
                plugin_id,
                cancel,
                done,
            });
        }
    }
}

fn release_slot(cancel: &Cancel, cx: &mut App) -> bool {
    if !cx.has_global::<Hooks>() {
        return true;
    }
    let hooks = cx.global_mut::<Hooks>();
    hooks.active.retain(|a| !Arc::ptr_eq(&a.cancel, cancel));
    wake_queued(hooks);
    hooks.quitting
}

#[allow(clippy::too_many_arguments)]
async fn run_matches(
    cx: &mut gpui::AsyncApp,
    core: Arc<AppState>,
    workspace: String,
    repo: Option<String>,
    cwd: PathBuf,
    event: &'static str,
    matches: Vec<(Plugin, Hook)>,
    payload: Value,
) {
    let Ok(stdin) = serde_json::to_vec(&payload) else {
        return;
    };
    for (plugin, hook) in matches {
        let Some(rx) = cx.update(|cx| acquire_slot(&plugin.scope, &plugin.manifest.id, cx)) else {
            return;
        };
        let Ok((cancel, done_tx)) = rx.await else {
            continue;
        };
        if cancel.load(Ordering::SeqCst) {
            drop(done_tx);
            if cx.update(|cx| release_slot(&cancel, cx)) {
                return;
            }
            continue;
        }
        let (core_run, plugin_run, hook_id, cwd_run, stdin_run, cancel_run) = (
            core.clone(),
            plugin.clone(),
            hook.id.clone(),
            cwd.clone(),
            stdin.clone(),
            cancel.clone(),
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
                        &cancel_run,
                    );
                    let _ = done_tx.send(());
                    (res, start.elapsed().as_millis() as u64)
                })
            })
            .await;
        if cx.update(|cx| release_slot(&cancel, cx)) {
            return;
        }
        if matches!(res, Err(Error::Cancelled)) {
            continue;
        }
        let (exit, detail) =
            cx.update(|cx| handle_output(&workspace, repo.as_deref(), &plugin, res, cx));
        let (core_log, scope_log, id_log, hook_log) = (
            core.clone(),
            plugin.scope.clone(),
            plugin.manifest.id.clone(),
            hook.id.clone(),
        );
        let logged = cx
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
        if let Err(e) = logged {
            let plugin_id = plugin.manifest.id.clone();
            cx.update(|cx| {
                let text = format!("Could not write {plugin_id} hook log: {e}");
                crate::activity::background(text, cx);
            });
        }
        cx.update(|cx| match &plugin.scope {
            plugins::Scope::Global => invalidate::publish_local(cx, On::PluginLog),
            plugins::Scope::Workspace(ws) => {
                invalidate::publish(cx, &ScopeId::local(ws.clone()), [On::PluginLog].into())
            }
        });
    }
}

pub(crate) fn cancel_plugin(scope: &plugins::Scope, plugin_id: &str, cx: &mut App) {
    if !cx.has_global::<Hooks>() {
        return;
    }
    let hooks = cx.global_mut::<Hooks>();
    hooks
        .queue
        .retain(|(s, id, _)| s != scope || id != plugin_id);
    for active in &hooks.active {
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
        .drain(..)
        .map(|active| {
            active.cancel.store(true, Ordering::SeqCst);
            active.done
        })
        .collect()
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
    if cx
        .default_global::<Hooks>()
        .fired_finishes
        .insert(record.id.clone(), ())
        .is_some()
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
    let outcome = match state.ending() {
        Some(Ending::Done | Ending::Ship | Ending::Block) => "done",
        Some(Ending::Incomplete) => "degraded",
        _ => "stopped",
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

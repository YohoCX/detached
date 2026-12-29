//! `watch`: one message once a process is ready or a pipeline ended.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::forge::is_backoff;
use detached_core::host::WatchAct;
use detached_core::inbox::{Message, Saved, Watched};
use detached_core::types::{MergeRequest, MrState, Pipeline};
use gpui::{App, AppContext, Context, Entity, Task};
use serde::{Deserialize, Serialize};

use super::{DETACHED, Messages, Wake, deliver, save_in_background, set_wake, write};
use crate::calls::{Scope, ScopeId};
use crate::host::Identity;
use crate::repo::Repo;
use crate::resource::Interest;
use crate::{clock, forge, proc};

/// How often a pipeline watch reloads the branch's pipelines.
const POLL: Duration = Duration::from_secs(10);
/// How long a watch waits for a pipeline to come, in ms.
const PATIENCE: u64 = 60 * 60 * 1000;
/// How long a watch waits for a running pipeline to finish, in ms.
const MAX_RUN: u64 = 12 * PATIENCE;
/// How the ID of its message starts.
pub(super) const WATCH: &str = "watch:";

/// An active `watch` registered by an agent session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Watch {
    pub id: u64,
    pub watcher: String,
    pub repo: String,
    pub target: String,
}

/// `watcher`'s `watch`: one message into its inbox once the process is ready or the pipeline
/// ended.
pub fn watch(cx: &mut App, watcher: &str, who: &Identity, w: &WatchAct) -> Result<String> {
    let scope = who.scope(cx);
    watch_in(cx, watcher, &scope, who, None, &mut w.clone())
}

pub(crate) fn watch_in(
    cx: &mut App,
    watcher: &str,
    scope: &ScopeId,
    who: &Identity,
    defaults: Option<&[String]>,
    w: &mut WatchAct,
) -> Result<String> {
    let modes = usize::from(w.process.is_some())
        + usize::from(w.pipeline.is_some())
        + usize::from(w.stop.is_some());
    if modes > 1 {
        return Err(Error::Other(
            "Pass only one of `process`, `pipeline` or `stop`.".into(),
        ));
    }
    if let Some(stop) = w.stop.as_deref() {
        return stop_watch(cx, watcher, stop);
    }
    let found = who
        .resolve_repo(scope, defaults, w.repo.as_deref(), cx)
        .map_err(Error::Other)?;
    w.repo = Some(found.path.clone());
    let since = clock::now(cx);
    let n = Messages::global(cx).update(cx, |m, _| {
        m.next = (m.next + 1).max(since);
        m.next
    });
    let watched = Watched {
        watcher: watcher.into(),
        workspace: scope.workspace.clone(),
        repo: found.path,
        name: found.name,
        process: w.process.clone(),
        pipeline: w.pipeline.clone(),
        since,
        from: None,
        active: vec![],
    };
    match watched.process.clone() {
        Some(process) => watch_process(cx, n, watched, process),
        None => watch_pipeline(cx, n, watched),
    }
}

fn stop_watch(cx: &mut App, watcher: &str, raw: &str) -> Result<String> {
    let id = raw
        .parse::<u64>()
        .map_err(|_| Error::Other(format!("No watch {raw}.")))?;
    let removed = Messages::global(cx).update(cx, |m, cx| {
        let pos = m
            .local
            .watches
            .iter()
            .position(|w| w.id == id && w.watcher == watcher)?;
        let watch = m.local.watches.remove(pos);
        m.watches.remove(&id);
        cx.notify();
        Some(watch)
    });
    let Some(watch) = removed else {
        return Err(Error::Other(format!("No watch {raw}.")));
    };
    let kept = write(
        cx,
        move |saved| Ok(saved.watches.remove(&id).is_some()),
        None,
    );
    save_in_background(cx, kept);
    Ok(format!(
        "Stopped watching {} in {}.",
        watch.target, watch.repo
    ))
}

/// Goes on with the watches of the run before; a process of it is gone.
pub(super) fn restore(cx: &mut App, saved: HashMap<u64, Watched>) {
    for (n, w) in saved {
        let Some(process) = &w.process else {
            let watcher = w.watcher.clone();
            if let Err(e) = watch_pipeline(cx, n, w) {
                tell(cx, n, watcher, e.to_string());
            }
            continue;
        };
        let text = format!(
            "Detached was started again, so the process {process} in {} is no longer watched. See whether it runs, then call `watch` again if you still need it.",
            w.name
        );
        tell(cx, n, w.watcher, text);
    }
}

fn watch_process(cx: &mut App, n: u64, w: Watched, name: String) -> Result<String> {
    let repo = &w.name;
    let p = proc::get(cx, &w.repo, &name).filter(|p| p.read(cx).running());
    let p = p.ok_or_else(|| Error::Other(format!("{name} does not run in {repo}.")))?;
    let has_ready = p.read(cx).run.as_ref().map(|r| r.has_ready());
    let reply = match has_ready {
        Some(false) => format!(
            "{name} in {repo} is running and has no `ready` pattern (add one with `define`, or read its log). Watching for its exit only."
        ),
        _ => format!("Watching {name} in {repo}: one message once it is ready or ends."),
    };
    let said = format!("The process {name} in {repo}");
    let run = p.clone();
    let check = move |cx: &App| {
        let p = run.read(cx);
        if p.ready {
            return Some(format!("{said} is ready."));
        }
        match &p.state {
            proc::State::Running
                if has_ready.is_none() && p.run.as_ref().is_some_and(|r| !r.has_ready()) =>
            {
                Some(format!(
                    "{said} is running and has no `ready` pattern (add one with `define`, or read its log)."
                ))
            }
            proc::State::Stopped => Some(format!("{said} stopped.")),
            proc::State::Exited(code) => {
                let code = code.map_or("a signal".into(), |c| format!("code {c}"));
                Some(format!("{said} exited with {code}."))
            }
            proc::State::Failed(e) => Some(format!("{said} did not start: {e}")),
            _ => None,
        }
    };
    on_change(cx, n, w, format!("process: {name}"), &p, (), check);
    Ok(reply)
}

fn mr_key(scope: &ScopeId, repo: &str, cx: &App) -> Option<String> {
    let Some(st) = Repo::get_in(cx, scope, repo).and_then(Repo::status) else {
        return Some(String::new());
    };
    let (branch, upstream) = (st.branch.as_ref()?, st.upstream.as_ref()?);
    Some(format!("{branch}\0{upstream}"))
}

struct WatchedRuns {
    scope: Scope,
    repo: String,
    mr: Option<Interest<Option<MergeRequest>>>,
    runs: Option<(Option<u64>, Interest<Vec<Pipeline>>)>,
    _poll: Task<()>,
}

impl WatchedRuns {
    fn new(scope: Scope, repo: String, all: bool, cx: &mut App) -> Entity<Self> {
        cx.new(|cx: &mut Context<Self>| {
            // A new pipeline appears only on a reload, which nothing else asks for while none runs.
            let poll = crate::spawn_entity(cx, async move |this, cx| {
                loop {
                    cx.background_executor().timer(POLL).await;
                    let alive = this.update(cx, |this, cx| {
                        if let Some(mr) = &this.mr
                            && mr.read(cx).error.is_some()
                        {
                            mr.refresh(cx);
                        }
                        if let Some((_, runs)) = &this.runs {
                            runs.refresh(cx);
                        }
                    });
                    if alive.is_err() {
                        return;
                    }
                }
            });
            let mut this = Self {
                scope: scope.clone(),
                repo: repo.clone(),
                mr: None,
                runs: None,
                _poll: poll,
            };
            if !all && let Some(key) = mr_key(scope.id(), &repo, cx) {
                let mr = forge::current_mr(cx, scope, &repo, &key);
                this.mr = Some(Interest::observe_view(mr, true, Self::sync, cx));
                this.sync(cx);
            } else {
                this.attach(None, all, cx);
            }
            this
        })
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(mr) = self.mr.as_ref().and_then(|mr| mr.loaded(cx)) else {
            return;
        };
        if mr.value.is_none() && mr.error.is_none() {
            return;
        }
        if mr.error.as_deref().is_some_and(is_backoff) && self.runs.is_none() {
            return;
        }
        let open = mr
            .value
            .as_ref()
            .and_then(Option::as_ref)
            .filter(|mr| mr.state == MrState::Open)
            .map(|mr| mr.number);
        if self.runs.as_ref().is_none_or(|(n, _)| *n != open) {
            self.attach(open, false, cx);
        }
    }

    fn attach(&mut self, mr: Option<u64>, all: bool, cx: &mut Context<Self>) {
        let r = forge::pipelines(cx, self.scope.clone(), &self.repo, mr, all, None);
        self.runs = Some((mr, Interest::view(r, cx)));
    }
}

fn watch_pipeline(cx: &mut App, n: u64, w: Watched) -> Result<String> {
    let given = (w.pipeline.as_ref())
        .map(|p| {
            p.parse::<u64>()
                .map_err(|_| Error::Other(format!("No pipeline {p}.")))
        })
        .transpose()?;
    let which = given.map_or("its next pipeline to end".into(), |p| {
        format!("pipeline {p}")
    });
    let target = given.map_or_else(|| "pipeline".into(), |p| format!("pipeline #{p}"));
    let repo = w.name.clone();
    let reply = format!(
        "Watching {which} in {repo}: one message once it ends, or after an hour if none came."
    );
    let scope = Scope::local(w.workspace.clone());
    let watched = WatchedRuns::new(scope, w.repo.clone(), given.is_some(), cx);
    let start = Cell::new(w.from);
    let active = RefCell::new(w.active.clone());
    let last_load = Cell::new(None);
    let failures = Cell::new(0);
    let until = w.since.saturating_add(PATIENCE);
    let max_until = w.since.saturating_add(MAX_RUN);
    let runs = watched.clone();
    let check = move |cx: &App| {
        let watched = runs.read(cx);
        let Some((_, interest)) = &watched.runs else {
            let e = watched.mr.as_ref()?.loaded(cx)?.error.as_ref()?;
            return (is_backoff(e) && clock::now(cx) >= until)
                .then(|| format!("{repo}'s pipelines did not load: {e}"));
        };
        let r = interest.loaded(cx)?;
        let load = (interest.resource().entity_id(), r.at);
        if last_load.replace(Some(load)) == Some(load) {
            return None;
        }
        if let Some(e) = &r.error {
            if is_backoff(e) {
                return (clock::now(cx) >= until)
                    .then(|| format!("{repo}'s pipelines did not load: {e}"));
            }
            failures.set(failures.get() + 1);
            return (failures.get() >= 3).then(|| format!("{repo}'s pipelines did not load: {e}"));
        }
        failures.set(0);
        let list = r.value.as_ref()?;
        let mut wanted: Vec<_> = match given {
            Some(id) => list.iter().filter(|p| p.id == id).collect(),
            None => {
                let from = start.get().unwrap_or_else(|| {
                    let from = list.iter().map(|p| p.id).max().map_or(0, |id| id + 1);
                    let live: Vec<u64> = list
                        .iter()
                        .filter(|p| forge::active(&p.status))
                        .map(|p| p.id)
                        .collect();
                    start.set(Some(from));
                    *active.borrow_mut() = live.clone();
                    let keep = move |saved: &mut Saved| {
                        let Some(w) = saved.watches.get_mut(&n) else {
                            return Ok(false);
                        };
                        (w.from, w.active) = (Some(from), live);
                        Ok(true)
                    };
                    save_in_background(cx, write(cx, keep, None));
                    from
                });
                let live = active.borrow();
                list.iter()
                    .filter(|p| p.id >= from || live.contains(&p.id))
                    .collect()
            }
        };
        if wanted.is_empty() && clock::now(cx) >= until {
            let what = given.map_or("No new pipeline".into(), |id| format!("No pipeline {id}"));
            return Some(format!(
                "{what} came in {repo} within an hour, so it is no longer watched."
            ));
        }
        let running = wanted.iter().max_by_key(|p| p.id).copied();
        wanted.retain(|p| !forge::active(&p.status));
        if wanted.is_empty() {
            if let Some(p) = running
                && clock::now(cx) >= max_until
            {
                let (id, on) = (p.id, &p.ref_);
                return Some(format!(
                    "Pipeline {id} on {on} in {repo} did not finish within 12 hours, so it is no longer watched."
                ));
            }
            return None;
        }
        let p = wanted.into_iter().max_by_key(|p| p.id)?;
        let status = format!("{:?}", p.status).to_lowercase();
        let (id, on) = (p.id, &p.ref_);
        Some(format!("Pipeline {id} on {on} in {repo}: {status}."))
    };
    on_change(cx, n, w, target, &watched, watched.clone(), check);
    Ok(reply)
}

/// Delivers what `check` says, now or at a later change of `e`, once.
fn on_change<T: 'static>(
    cx: &mut App,
    n: u64,
    w: Watched,
    target: String,
    e: &Entity<T>,
    keep: impl Any,
    check: impl Fn(&App) -> Option<String> + 'static,
) {
    set_wake(cx, &w.watcher, true);
    let (to, fired) = (w.watcher.clone(), Rc::new(Cell::new(false)));
    let watch = Watch {
        id: n,
        watcher: w.watcher.clone(),
        repo: w.repo.clone(),
        target,
    };
    let kept = write(
        cx,
        move |saved| Ok(saved.watches.insert(n, w.clone()) != Some(w)),
        None,
    );
    save_in_background(cx, kept);
    let fire = Rc::new(move |cx: &mut App| {
        let Some(text) = check(cx).filter(|_| !fired.get()) else {
            return;
        };
        fired.set(true);
        tell(cx, n, to.clone(), text);
        cx.defer(move |cx| {
            Messages::global(cx).update(cx, |m, cx| {
                m.watches.remove(&n);
                m.local.watches.retain(|w| w.id != n);
                cx.notify();
            })
        });
    });
    let on = fire.clone();
    let sub = cx.observe(e, move |_, cx| on(cx));
    Messages::global(cx).update(cx, |m, cx| {
        m.watches.insert(n, Box::new((sub, keep)));
        m.local.watches.push(watch);
        cx.notify();
    });
    fire(cx);
}

/// The word of watch `n`, which ends with it, to `watcher`, whose chat may be closed by now.
fn tell(cx: &App, n: u64, watcher: String, text: String) {
    let message = Message::new(format!("{WATCH}{n}"), DETACHED.into(), text);
    let done = deliver(cx, watcher.clone(), Wake::Watch, message);
    crate::spawn(cx, async move |cx| {
        let done = done.await;
        cx.update(|cx| {
            save_in_background(cx, Task::ready(done));
            crate::chat::open_conductor(cx, watcher);
        });
    })
    .detach();
}

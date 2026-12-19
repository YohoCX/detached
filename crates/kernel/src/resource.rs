//! Values loaded through core and kept for the session, each reloaded by its policy while an
//! interest holds it.

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::time::{Duration, Instant};

use detached_core::error::Result;
use gpui::{
    AnyEntity, AnyWeakEntity, App, AppContext, Context, Entity, Global, Subscription, Task,
};
use serde::{Deserialize, Serialize};

use crate::blocking;
use crate::calls::{Machine, Scope, ScopeId};
use crate::invalidate::{self, WatchPath};

pub struct Policy<T> {
    /// Window activation reloads a value older than this; None leaves it to its other inputs.
    pub fresh_for: Option<Duration>,
    /// Reloads every period while the value meets the condition, an interest is held and the
    /// window shows.
    pub poll: Option<(Duration, When<T>)>,
}

/// Sees None before a load succeeded.
pub type When<T> = fn(Option<&T>) -> bool;

/// What else marks a resource stale.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum On {
    ChatHistory,
    Plugins,
    PluginLog,
    Skills,
    CouncilHistory(String),
    Limits,
    Fetched(String),
    MrRemote(String),
    Mrs(String),
    Pipelines(String),
    ProcessDefinitions(String),
    /// The repo's status loaded: its worktree may have changed.
    Status(String),
    /// The repo's head or branch moved.
    Head(String),
    /// The watcher saw a git ref change.
    Refs(String),
    File(String),
    /// A first read may have finished before the host installed its watch.
    RepoWatched(String),
    /// A session's task list changed.
    Tasks,
    /// A session's mission brief or approval changed.
    Mission,
    Jira,
    JiraIssue(String),
}

impl On {
    pub(crate) fn watch(&self) -> Option<WatchPath> {
        match self {
            Self::Status(path)
            | Self::Head(path)
            | Self::Fetched(path)
            | Self::MrRemote(path)
            | Self::Mrs(path)
            | Self::Pipelines(path)
            | Self::ProcessDefinitions(path)
            | Self::RepoWatched(path) => Some(WatchPath::Repo(path.clone())),
            Self::File(path) => Some(WatchPath::File(path.clone())),
            Self::ChatHistory
            | Self::CouncilHistory(_)
            | Self::Refs(_)
            | Self::Plugins
            | Self::PluginLog
            | Self::Skills
            | Self::Limits
            | Self::Tasks
            | Self::Mission
            | Self::Jira
            | Self::JiraIssue(_) => None,
        }
    }
}

type Load<T> = Box<dyn Fn(Option<&Scope>, &App) -> Task<Result<T>>>;

pub struct Resource<T> {
    pub value: Option<T>,
    /// The last load's error; the value stays.
    pub error: Option<String>,
    /// When the last load ended.
    pub at: Option<Instant>,
    /// Loads ended so far; one runs at a time.
    loads: u64,
    /// Last load whose result was kept (not discarded while in flight).
    applied: u64,
    /// The loads that must have ended for the last refresh to be served: a load already running
    /// when it came read before it.
    due: u64,
    scope: Option<Scope>,
    policy: Policy<T>,
    on: Vec<On>,
    load: Load<T>,
    loading: Option<Task<()>>,
    /// A refresh came while a load ran: another follows it.
    again: bool,
    /// The value was edited while a load ran, which read before the edit: its value is dropped.
    edited: bool,
    discard_load: bool,
    held: Rc<()>,
    polling: bool,
}

/// Keeps a resource loaded while it lives.
pub struct Interest<T> {
    resource: Entity<Resource<T>>,
    /// The loads that must have ended for this interest's own load.
    due: u64,
    _held: Rc<()>,
    _watch: Option<Entity<()>>,
    _redraw: Option<Subscription>,
}

/// What reaches every resource.
pub(crate) enum Input<'a> {
    Activated,
    On(On),
    Reset(On),
    Scoped(&'a ScopeId, &'a BTreeSet<On>),
    Machine(&'a Machine, On),
    Reconnected(&'a Scope),
    Revoked(&'a ScopeId),
}

type Apply = fn(AnyEntity, &Input<'_>, &mut App);
type Key = (Option<ScopeId>, String);

#[derive(Default)]
struct Resources(HashMap<Key, Entry>);

struct Entry {
    entity: AnyWeakEntity,
    apply: Apply,
    _retained: Option<AnyEntity>,
}

impl Global for Resources {}

/// The resource under `key` if something has already created it; never starts a load.
pub fn find<T: Send + 'static>(cx: &App, key: &str) -> Option<Entity<Resource<T>>> {
    cx.try_global::<Resources>()?
        .0
        .get(&(None, key.into()))
        .and_then(|entry| entry.entity.upgrade()?.downcast().ok())
}

pub fn find_named<T: Send + 'static>(
    cx: &App,
    scope: &ScopeId,
    key: &str,
) -> Option<Entity<Resource<T>>> {
    cx.try_global::<Resources>()?
        .0
        .get(&(Some(scope.clone()), key.into()))
        .and_then(|entry| entry.entity.upgrade()?.downcast().ok())
}

/// The resource under `key`, made by `make` the first time.
pub fn get<T: Send + 'static>(
    cx: &mut App,
    key: String,
    make: impl FnOnce() -> Resource<T>,
) -> Entity<Resource<T>> {
    get_key(cx, (None, key), true, make)
}

/// Shares a resource while a view holds an `Interest` in it.
pub fn get_for_view<T: Send + 'static>(
    cx: &mut App,
    key: String,
    make: impl FnOnce() -> Resource<T>,
) -> Entity<Resource<T>> {
    get_key(cx, (None, key), false, make)
}

/// Shares a resource and its named call loader within the captured workspace.
pub fn named<T: Send + 'static>(
    cx: &mut App,
    scope: Scope,
    key: String,
    policy: Policy<T>,
    on: Vec<On>,
    load: impl Fn(&Scope, &App) -> Task<Result<T>> + 'static,
) -> Entity<Resource<T>> {
    let key = (Some(scope.id().clone()), key);
    get_key(cx, key, true, || scoped(scope, policy, on, load))
}

/// Shares a named loader while a view holds the resource.
pub fn named_for_view<T: Send + 'static>(
    cx: &mut App,
    scope: Scope,
    key: String,
    policy: Policy<T>,
    on: Vec<On>,
    load: impl Fn(&Scope, &App) -> Task<Result<T>> + 'static,
) -> Entity<Resource<T>> {
    let key = (Some(scope.id().clone()), key);
    get_key(cx, key, false, || scoped(scope, policy, on, load))
}

fn scoped<T: Send + 'static>(
    scope: Scope,
    policy: Policy<T>,
    on: Vec<On>,
    load: impl Fn(&Scope, &App) -> Task<Result<T>> + 'static,
) -> Resource<T> {
    let task = move |scope: Option<&Scope>, cx: &App| load(scope.expect("named scope"), cx);
    let mut resource = Resource::with_task(policy, Box::new(task));
    resource.scope = Some(scope);
    resource.on = on;
    resource
}

fn get_key<T: Send + 'static>(
    cx: &mut App,
    key: Key,
    keep: bool,
    make: impl FnOnce() -> Resource<T>,
) -> Entity<Resource<T>> {
    if let Some(entity) = cx
        .default_global::<Resources>()
        .0
        .get(&key)
        .and_then(|entry| entry.entity.upgrade())
    {
        return entity.downcast().expect("one type per key");
    }
    let e = cx.new(|_| make());
    let apply: Apply = |e, input, cx| {
        if let Ok(e) = e.downcast::<Resource<T>>() {
            e.update(cx, |r, cx| r.input(input, cx));
        }
    };
    let entity = e.clone().into_any();
    let entry = Entry {
        entity: entity.downgrade(),
        apply,
        _retained: keep.then_some(entity),
    };
    if !keep {
        let (id, key) = (e.entity_id(), key.clone());
        cx.observe_release(&e, move |_, cx| {
            let entries = &mut cx.default_global::<Resources>().0;
            if entries
                .get(&key)
                .is_some_and(|entry| entry.entity.entity_id() == id)
            {
                entries.remove(&key);
            }
        })
        .detach();
    }
    cx.default_global::<Resources>().0.insert(key, entry);
    e
}

pub(crate) fn input(cx: &mut App, input: Input<'_>) {
    let all: Vec<_> = cx.try_global::<Resources>().map_or(vec![], |r| {
        r.0.iter()
            .filter(|((scope, _), _)| match &input {
                Input::Scoped(id, _) | Input::Revoked(id) => scope.as_ref() == Some(id),
                Input::Machine(machine, _) => {
                    scope.as_ref().is_some_and(|id| &id.machine == *machine)
                }
                Input::Reconnected(route) => scope.as_ref() == Some(route.id()),
                Input::Activated => true,
                Input::Reset(On::MrRemote(_)) | Input::On(On::ChatHistory) => {
                    scope.as_ref().is_none_or(ScopeId::is_local)
                }
                Input::On(_) | Input::Reset(_) => scope.is_none(),
            })
            .filter_map(|(_, entry)| Some((entry.entity.upgrade()?, entry.apply)))
            .collect()
    });
    for (e, apply) in all {
        apply(e, &input, cx);
    }
    if let Input::Revoked(id) = input
        && cx.has_global::<Resources>()
    {
        cx.global_mut::<Resources>()
            .0
            .retain(|(scope, _), _| scope.as_ref() != Some(id));
    }
}

impl<T: Send + 'static> Resource<T> {
    pub fn new<F>(policy: Policy<T>, load: impl Fn(&App) -> F + 'static) -> Self
    where
        F: FnOnce() -> Result<T> + Send + 'static,
    {
        Self::with_task(policy, Box::new(move |_, cx| blocking::run(cx, load(cx))))
    }

    pub(crate) fn from_task(
        policy: Policy<T>,
        load: impl Fn(&App) -> Task<Result<T>> + 'static,
    ) -> Self {
        Self::with_task(policy, Box::new(move |_, cx| load(cx)))
    }

    fn with_task(policy: Policy<T>, load: Load<T>) -> Self {
        Resource {
            value: None,
            error: None,
            at: None,
            loads: 0,
            applied: 0,
            due: 0,
            scope: None,
            policy,
            on: Vec::new(),
            load,
            loading: None,
            again: false,
            edited: false,
            discard_load: false,
            held: Rc::default(),
            polling: false,
        }
    }

    pub fn on(mut self, on: On) -> Self {
        self.on.push(on);
        self
    }

    pub fn loading(&self) -> bool {
        self.loading.is_some()
    }

    #[cfg(test)]
    pub(crate) fn loads(&self) -> u64 {
        self.loads
    }

    fn held(&self) -> bool {
        Rc::strong_count(&self.held) > 1
    }

    fn stale(&self, cx: &App) -> bool {
        self.policy.fresh_for.is_some_and(|fresh| {
            self.at
                .is_none_or(|at| cx.background_executor().now() - at >= fresh)
        })
    }

    /// Loads now, whatever its age; while a load runs, once it is done, every refresh meanwhile
    /// served by that one load. Dropping the running one instead would let refreshes that come
    /// faster than a load keep any from finishing.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.loading.is_some() {
            (self.again, self.due) = (true, self.loads + 2);
            return;
        }
        self.due = self.loads + 1;
        let done = (self.load)(self.scope.as_ref(), cx);
        self.loading = Some(crate::spawn_entity(cx, async move |this, cx| {
            let r = done.await;
            this.update(cx, |this, cx| {
                this.loading = None;
                this.loads += 1;
                if !std::mem::take(&mut this.discard_load) {
                    this.applied = this.loads;
                    this.at = Some(cx.background_executor().now());
                    match r {
                        Ok(_) if this.edited => {}
                        Ok(v) => (this.value, this.error) = (Some(v), None),
                        Err(e) => this.error = Some(e.to_string()),
                    }
                }
                this.edited = false;
                if std::mem::take(&mut this.again) {
                    this.refresh(cx);
                }
                this.poll(cx);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Changes the value at once, ahead of the write it stands for; the caller refreshes once that
    /// write is done.
    pub fn edit(&mut self, f: impl FnOnce(&mut T), cx: &mut Context<Self>) {
        if let Some(v) = &mut self.value {
            f(v);
        }
        self.edited = self.loading.is_some();
        cx.notify();
    }

    fn input(&mut self, input: &Input<'_>, cx: &mut Context<Self>) {
        let stale =
            match input {
                Input::Activated => self.stale(cx),
                Input::On(on) => self.on.contains(on),
                Input::Machine(_, on) => {
                    let stale = self.on.contains(on);
                    self.discard_load |= stale && self.loading();
                    stale
                }
                Input::Reset(on) => {
                    if !self.on.contains(on) {
                        return;
                    }
                    (self.value, self.error, self.at) = (None, None, None);
                    self.discard_load = self.loading();
                    cx.notify();
                    true
                }
                Input::Scoped(_, inputs) => {
                    let changed = |on: &On| {
                        inputs.contains(on)
                            || on.watch().is_some_and(|path| match path {
                                WatchPath::Repo(repo) => inputs.contains(&On::RepoWatched(repo)),
                                WatchPath::File(_) => false,
                            })
                    };
                    if !self.on.iter().any(changed) {
                        return;
                    }
                    if self.on.iter().any(|on| {
                        matches!(on, On::Head(_) | On::MrRemote(_)) && inputs.contains(on)
                    }) {
                        (self.value, self.error, self.at) = (None, None, None);
                        cx.notify();
                    }
                    self.discard_load = self.loading();
                    true
                }
                Input::Revoked(_) => {
                    (self.value, self.error, self.at) = (None, None, None);
                    self.again = false;
                    self.discard_load = self.loading();
                    cx.notify();
                    false
                }
                Input::Reconnected(scope) => {
                    self.scope = Some((*scope).clone());
                    self.discard_load = self.loading();
                    true
                }
            };
        if stale && self.held() {
            self.refresh(cx);
        }
    }

    /// Starts the policy's poll unless it runs; it stops at a tick that finds its conditions gone.
    fn poll(&mut self, cx: &mut Context<Self>) {
        let Some((every, when)) = self.policy.poll else {
            return;
        };
        let on = move |r: &Self| r.held() && when(r.value.as_ref());
        if self.polling || !on(self) {
            return;
        }
        self.polling = true;
        crate::spawn_entity(cx, async move |this, cx| {
            loop {
                cx.background_executor().timer(every).await;
                let go = this.update(cx, |r, cx| {
                    r.polling = on(r);
                    if r.polling && r.loading.is_none() && crate::invalidate::visible(cx) {
                        r.refresh(cx);
                    }
                    r.polling
                });
                if !go.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }
}

impl<T: Send + 'static> Interest<T> {
    /// Refreshes `resource`; activation and its poll reload it while this lives.
    pub fn new(resource: Entity<Resource<T>>, cx: &mut App) -> Self {
        Self::attach(resource, true, cx)
    }

    fn attach(resource: Entity<Resource<T>>, refresh: bool, cx: &mut App) -> Self {
        let (held, due, watch) = resource.update(cx, |r, cx| {
            let watch = r.scope.as_ref().and_then(|scope| {
                let paths: BTreeSet<_> = r.on.iter().filter_map(On::watch).collect();
                (!paths.is_empty()).then(|| invalidate::hold(scope.id().clone(), paths, cx))
            });
            if refresh || !r.held() || !r.loading() && r.stale(cx) {
                r.refresh(cx);
            }
            r.poll(cx);
            (r.held.clone(), r.due, watch)
        });
        Interest {
            resource,
            due,
            _held: held,
            _watch: watch,
            _redraw: None,
        }
    }

    /// An interest of the view `cx`, which redraws when the resource changes.
    pub fn view<V: 'static>(resource: Entity<Resource<T>>, cx: &mut Context<V>) -> Self {
        Self::view_with(resource, true, cx)
    }

    /// Joins a held resource, refreshing it if stale.
    pub fn shared_view<V: 'static>(resource: Entity<Resource<T>>, cx: &mut Context<V>) -> Self {
        Self::view_with(resource, false, cx)
    }

    pub fn observe_view<V: 'static>(
        resource: Entity<Resource<T>>,
        refresh: bool,
        mut on_change: impl FnMut(&mut V, &mut Context<V>) + 'static,
        cx: &mut Context<V>,
    ) -> Self {
        let redraw = cx.observe(&resource, move |this, _, cx| {
            on_change(this, cx);
            cx.notify();
        });
        Interest {
            _redraw: Some(redraw),
            ..Self::attach(resource, refresh, cx)
        }
    }

    fn view_with<V: 'static>(
        resource: Entity<Resource<T>>,
        refresh: bool,
        cx: &mut Context<V>,
    ) -> Self {
        let redraw = cx.observe(&resource, |_, _, cx| cx.notify());
        Interest {
            _redraw: Some(redraw),
            ..Self::attach(resource, refresh, cx)
        }
    }

    pub fn resource(&self) -> &Entity<Resource<T>> {
        &self.resource
    }

    pub fn read<'a>(&self, cx: &'a App) -> &'a Resource<T> {
        self.resource.read(cx)
    }

    /// The resource once a kept load that started after this interest was taken ended: a load
    /// already running then, or one discarded while in flight, never serves it.
    pub fn loaded<'a>(&self, cx: &'a App) -> Option<&'a Resource<T>> {
        let r = self.read(cx);
        (r.applied >= self.due).then_some(r)
    }

    /// For a Refresh button: loads now, whatever its age, or once the running load is done.
    pub fn refresh(&self, cx: &mut App) {
        self.resource.update(cx, |r, cx| r.refresh(cx));
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

    use detached_core::error::Error;
    use gpui::TestAppContext;

    use super::*;
    use crate::{invalidate, wait_until};

    /// A resource whose value counts its loads; a load fails while `fail` is set.
    fn counter(
        cx: &mut TestAppContext,
        policy: Policy<usize>,
    ) -> (Entity<Resource<usize>>, Arc<AtomicUsize>, Arc<AtomicBool>) {
        let (n, fail) = (
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicBool::new(false)),
        );
        let (loads, failing) = (n.clone(), fail.clone());
        let r = cx.update(|cx| {
            get(cx, "counter".into(), || {
                Resource::new(policy, move |_| {
                    let (n, fail) = (loads.clone(), failing.clone());
                    move || match fail.load(SeqCst) {
                        true => Err(Error::Other("down".into())),
                        false => Ok(n.fetch_add(1, SeqCst) + 1),
                    }
                })
            })
        });
        (r, n, fail)
    }

    fn interest(cx: &mut TestAppContext, r: &Entity<Resource<usize>>) -> Interest<usize> {
        let i = cx.update(|cx| Interest::new(r.clone(), cx));
        settle(cx, r);
        i
    }

    fn settle(cx: &mut TestAppContext, r: &Entity<Resource<usize>>) {
        wait_until(cx, |cx| !r.read(cx).loading());
    }

    fn value(cx: &mut TestAppContext, r: &Entity<Resource<usize>>) -> Option<usize> {
        r.read_with(cx, |r, _| r.value)
    }

    /// Moves the clock on and says whether that loaded `r`.
    fn advance(cx: &mut TestAppContext, r: &Entity<Resource<usize>>, secs: u64) -> bool {
        let before = value(cx, r);
        cx.executor().advance_clock(Duration::from_secs(secs));
        settle(cx, r);
        value(cx, r) != before
    }

    #[gpui::test]
    fn scoped_invalidations_discard_running_reads_and_leave_other_workspaces_alone(
        cx: &mut TestAppContext,
    ) {
        let _dir = crate::boot(cx);
        let counter = Rc::new(Cell::new(1));
        let make = |id: &str, cx: &mut App| {
            let n = counter.clone();
            named(
                cx,
                Scope::local(id.into()),
                "same key".into(),
                Policy {
                    fresh_for: None,
                    poll: None,
                },
                vec![On::Status("/same".into())],
                move |_, _| Task::ready(Ok(n.get())),
            )
        };
        let (a, b) = cx.update(|cx| (make("a", cx), make("b", cx)));
        assert_ne!(a, b);
        let held = interest(cx, &a);
        let _b = interest(cx, &b);
        let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = seen.clone();
        let _watch =
            cx.update(|cx| cx.observe(&a, move |a, cx| log.borrow_mut().push(a.read(cx).value)));
        let id = ScopeId::local("a".into());
        let changes = [On::Status("/same".into())].into();
        cx.update(|cx| {
            counter.set(2);
            held.refresh(cx);
            counter.set(3);
            input(cx, Input::Scoped(&id, &changes));
        });
        settle(cx, &a);
        assert_eq!(value(cx, &a), Some(3));
        assert_eq!(value(cx, &b), Some(1));
        assert!(!seen.borrow().contains(&Some(2)));
        drop(held);
        cx.update(|cx| {
            counter.set(4);
            input(cx, Input::Scoped(&id, &changes));
        });
        assert_eq!(value(cx, &a), Some(3));
    }

    #[gpui::test]
    fn an_interest_taken_while_a_load_runs_is_served_by_the_load_after_it(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let policy = Policy {
            fresh_for: None,
            poll: None,
        };
        let (r, ..) = counter(cx, policy);
        let _held = interest(cx, &r);
        r.update(cx, |r, cx| r.refresh(cx));
        let late = cx.update(|cx| Interest::new(r.clone(), cx));
        // At each change, the value and whether the late interest took it as its load.
        let seen = Rc::new(std::cell::RefCell::new(vec![]));
        let (log, due) = (seen.clone(), late.due);
        let _watch = cx.update(|cx| {
            cx.observe(late.resource(), move |r, cx| {
                let r = r.read(cx);
                log.borrow_mut().push((r.value, r.loads >= due));
            })
        });
        assert!(cx.read(|cx| late.loaded(cx).is_none()));
        settle(cx, &r);
        let seen = seen.borrow();
        assert!(
            seen.contains(&(Some(2), false)),
            "the running load landed unserving: {seen:?}"
        );
        assert!(!seen.contains(&(Some(2), true)), "{seen:?}");
        assert_eq!(
            cx.read(|cx| late.loaded(cx).map(|r| r.value)),
            Some(Some(3))
        );
    }

    #[gpui::test]
    fn a_shared_interest_joins_the_running_load(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let (r, n, _) = counter(
            cx,
            Policy {
                fresh_for: Some(Duration::from_secs(30)),
                poll: None,
            },
        );
        let (first, second) = cx.update(|cx| {
            (
                cx.new(|cx| Interest::shared_view(r.clone(), cx)),
                cx.new(|cx| Interest::shared_view(r.clone(), cx)),
            )
        });
        settle(cx, &r);
        assert_eq!(n.load(SeqCst), 1);
        assert_eq!(
            cx.read(|cx| second.read(cx).loaded(cx).unwrap().value),
            Some(1)
        );

        cx.executor().advance_clock(Duration::from_secs(30));
        let third = cx.new(|cx| Interest::shared_view(r.clone(), cx));
        settle(cx, &r);
        assert_eq!(
            cx.read(|cx| third.read(cx).loaded(cx).unwrap().value),
            Some(2)
        );

        drop((first, second, third));
        cx.update(|_| {});
        let fourth = cx.new(|cx| Interest::shared_view(r.clone(), cx));
        settle(cx, &r);
        assert_eq!(
            cx.read(|cx| fourth.read(cx).loaded(cx).unwrap().value),
            Some(3)
        );
    }

    #[gpui::test]
    fn refreshes_while_a_load_runs_end_in_one_more_load_after_it(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let policy = Policy {
            fresh_for: None,
            poll: None,
        };
        let (r, n, _) = counter(cx, policy);
        let _held = interest(cx, &r);
        r.update(cx, |r, cx| (0..10).for_each(|_| r.refresh(cx)));
        settle(cx, &r);
        assert_eq!(
            n.load(SeqCst),
            3,
            "the first, one of the ten, then one for the other nine"
        );
        assert_eq!(value(cx, &r), Some(3));
    }

    #[gpui::test]
    fn an_edit_while_a_load_runs_drops_that_load_s_value(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let policy = Policy {
            fresh_for: None,
            poll: None,
        };
        let (r, ..) = counter(cx, policy);
        let _held = interest(cx, &r);
        r.update(cx, |r, cx| {
            r.refresh(cx);
            r.edit(|v| *v = 10, cx);
        });
        settle(cx, &r);
        assert_eq!(value(cx, &r), Some(10), "the load read before the edit");
        r.update(cx, |r, cx| r.refresh(cx));
        settle(cx, &r);
        assert_eq!(value(cx, &r), Some(3));
    }

    #[gpui::test]
    fn activation_skips_a_resource_fresher_than_its_policy_and_refresh_never_skips(
        cx: &mut TestAppContext,
    ) {
        let _dir = crate::boot(cx);
        let fresh = Duration::from_secs(30);
        let policy = Policy {
            fresh_for: Some(fresh),
            poll: None,
        };
        let (r, ..) = counter(cx, policy);
        let held = interest(cx, &r);
        let activate = |cx: &mut TestAppContext| {
            let before = value(cx, &r);
            cx.update(invalidate::activated);
            settle(cx, &r);
            value(cx, &r) != before
        };
        cx.executor().advance_clock(fresh - Duration::from_secs(1));
        assert!(!activate(cx));
        cx.update(|cx| held.refresh(cx));
        settle(cx, &r);
        assert_eq!(value(cx, &r), Some(2), "a refresh does not skip");
        cx.executor().advance_clock(fresh);
        assert!(activate(cx));
        assert_eq!(value(cx, &r), Some(3));
        drop(held);
        cx.executor().advance_clock(fresh);
        assert!(!activate(cx), "nothing holds it");
    }

    #[gpui::test]
    fn activation_queues_a_reload_when_a_stale_resource_is_loading(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let (r, ..) = counter(
            cx,
            Policy {
                fresh_for: Some(Duration::ZERO),
                poll: None,
            },
        );
        let held = interest(cx, &r);
        cx.update(|cx| {
            held.refresh(cx);
            invalidate::activated(cx);
        });
        settle(cx, &r);
        assert_eq!(value(cx, &r), Some(3));
    }

    #[gpui::test]
    fn a_poll_ticks_while_an_interest_is_held_and_the_window_shows(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let policy = Policy {
            fresh_for: None,
            poll: Some((Duration::from_secs(5), |_| true)),
        };
        let (r, n, _) = counter(cx, policy);
        let held = interest(cx, &r);
        assert!(advance(cx, &r, 5));
        cx.update(|cx| invalidate::set_visible(cx, false));
        assert!(!advance(cx, &r, 5), "the window is hidden");
        cx.update(|cx| invalidate::set_visible(cx, true));
        assert!(advance(cx, &r, 5));
        drop(held);
        assert!(!advance(cx, &r, 5), "a dropped interest stops its poll");
        assert!(!advance(cx, &r, 5));
        assert_eq!(n.load(SeqCst), 3);
        let _held = interest(cx, &r);
        assert!(advance(cx, &r, 5), "a new interest polls again");
    }

    #[gpui::test]
    fn a_failed_refresh_keeps_the_last_value_and_the_error_beside_it(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let policy = Policy {
            fresh_for: None,
            poll: None,
        };
        let (r, _, fail) = counter(cx, policy);
        let held = interest(cx, &r);
        fail.store(true, SeqCst);
        cx.update(|cx| held.refresh(cx));
        settle(cx, &r);
        let got = r.read_with(cx, |r, _| (r.value, r.error.clone()));
        assert_eq!(got, (Some(1), Some("down".into())));
        fail.store(false, SeqCst);
        cx.update(|cx| held.refresh(cx));
        settle(cx, &r);
        let got = r.read_with(cx, |r, _| (r.value, r.error.clone()));
        assert_eq!(got, (Some(2), None));
    }

    #[gpui::test]
    fn named_view_resources_share_while_held_and_release_their_value(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let make = |cx: &mut App| {
            named_for_view(
                cx,
                Scope::local("workspace".into()),
                "file".into(),
                Policy {
                    fresh_for: None,
                    poll: None,
                },
                vec![],
                |_, _| Task::ready(Ok(1)),
            )
        };
        let first = cx.update(make);
        let held = interest(cx, &first);
        assert_eq!(cx.update(make), first);
        settle(cx, &first);
        assert_eq!(value(cx, &first), Some(1));
        let weak = first.downgrade();
        drop(first);
        assert!(weak.upgrade().is_some());
        drop(held);
        assert!(weak.upgrade().is_none());
        assert_ne!(cx.update(make).entity_id(), weak.entity_id());
    }

    #[gpui::test]
    fn resetting_a_held_resource_discards_the_cache_and_in_flight_load(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let (r, ..) = counter(
            cx,
            Policy {
                fresh_for: None,
                poll: None,
            },
        );
        let on = On::MrRemote("/r".into());
        r.update(cx, |r, _| r.on.push(on.clone()));
        let _held = interest(cx, &r);
        settle(cx, &r);
        assert_eq!(value(cx, &r), Some(1));

        let seen = Rc::new(std::cell::RefCell::new(vec![]));
        let log = seen.clone();
        let _watch =
            cx.update(|cx| cx.observe(&r, move |r, cx| log.borrow_mut().push(r.read(cx).value)));
        cx.update(|cx| {
            r.update(cx, |r, cx| r.refresh(cx));
            input(cx, Input::Reset(on));
            assert!(r.read(cx).value.is_none());
        });
        settle(cx, &r);
        assert!(!seen.borrow().contains(&Some(2)));
        assert_eq!(value(cx, &r), Some(3));
    }

    #[gpui::test]
    fn a_discarded_in_flight_load_does_not_satisfy_an_interest_before_its_reload(
        cx: &mut TestAppContext,
    ) {
        let _dir = crate::boot(cx);
        let counter = Rc::new(Cell::new(1));
        let n = counter.clone();
        let r = cx.update(|cx| {
            named(
                cx,
                Scope::local("ws".into()),
                "discarded".into(),
                Policy {
                    fresh_for: None,
                    poll: None,
                },
                vec![On::Plugins],
                move |_, _| Task::ready(Ok(n.get())),
            )
        });
        let (first, late) = cx.update(|cx| {
            let first = Interest::new(r.clone(), cx);
            let late = Interest::new(r.clone(), cx);
            counter.set(2);
            input(cx, Input::Machine(&Machine::Local, On::Plugins));
            (first, late)
        });
        let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = seen.clone();
        let (first_due, late_due) = (first.due, late.due);
        let _watch = cx.update(|cx| {
            cx.observe(&r, move |r, cx| {
                let r = r.read(cx);
                log.borrow_mut()
                    .push((r.value, r.applied >= first_due, r.applied >= late_due));
            })
        });
        settle(cx, &r);
        assert!(
            !seen
                .borrow()
                .iter()
                .any(|(v, f, l)| v.is_none() && (*f || *l)),
            "{:?}",
            seen.borrow()
        );
        assert_eq!(
            cx.read(|cx| first.loaded(cx).and_then(|r| r.value)),
            Some(2)
        );
        assert_eq!(cx.read(|cx| late.loaded(cx).and_then(|r| r.value)), Some(2));
    }

    #[gpui::test]
    fn view_scoped_get_and_named_evict_when_last_interest_drops(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let policy = Policy {
            fresh_for: None,
            poll: None,
        };
        let scope = Scope::local("ws".into());
        let named_res = cx.update(|cx| {
            named_for_view(
                cx,
                scope.clone(),
                "item:1".into(),
                policy,
                vec![],
                |_, _| Task::ready(Ok(1usize)),
            )
        });
        let first = cx.update(|cx| Interest::new(named_res.clone(), cx));
        let second = cx.update(|cx| Interest::new(named_res.clone(), cx));
        let weak_named = named_res.downgrade();
        drop(named_res);
        assert!(cx.read(|cx| find_named::<usize>(cx, scope.id(), "item:1").is_some()));
        drop(first);
        cx.update(|_| {});
        assert!(weak_named.upgrade().is_some());
        assert!(cx.read(|cx| find_named::<usize>(cx, scope.id(), "item:1").is_some()));
        drop(second);
        cx.update(|_| {});
        assert!(weak_named.upgrade().is_none());
        assert!(cx.read(|cx| find_named::<usize>(cx, scope.id(), "item:1").is_none()));

        let unscoped = cx.update(|cx| {
            get_for_view(cx, "docs:repo".into(), || {
                Resource::from_task(
                    Policy {
                        fresh_for: None,
                        poll: None,
                    },
                    |_| Task::ready(Ok(2usize)),
                )
            })
        });
        let held = cx.update(|cx| Interest::new(unscoped.clone(), cx));
        let weak_unscoped = unscoped.downgrade();
        drop(unscoped);
        assert!(cx.read(|cx| find::<usize>(cx, "docs:repo").is_some()));
        drop(held);
        cx.update(|_| {});
        assert!(weak_unscoped.upgrade().is_none());
        assert!(cx.read(|cx| find::<usize>(cx, "docs:repo").is_none()));
    }

    #[gpui::test]
    fn revoking_a_scope_drops_its_retained_resources(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let remote = Scope::local("remote-ws".into());
        let local = Scope::local("local-ws".into());
        let make = |scope: Scope, cx: &mut App| {
            named(
                cx,
                scope,
                "retained".into(),
                Policy {
                    fresh_for: None,
                    poll: None,
                },
                vec![],
                |_, _| Task::ready(Ok(1usize)),
            )
        };
        let remote_res = cx.update(|cx| make(remote.clone(), cx));
        let local_res = cx.update(|cx| make(local.clone(), cx));
        let weak = remote_res.downgrade();
        drop(remote_res);
        assert!(cx.read(|cx| find_named::<usize>(cx, remote.id(), "retained").is_some()));
        cx.update(|cx| input(cx, Input::Revoked(remote.id())));
        assert!(weak.upgrade().is_none());
        assert!(cx.read(|cx| find_named::<usize>(cx, remote.id(), "retained").is_none()));
        assert_eq!(
            cx.read(|cx| find_named::<usize>(cx, local.id(), "retained")),
            Some(local_res)
        );
    }
}

//! Values loaded through core and kept for the session, each reloaded by its policy while an
//! interest holds it.

mod evict;

use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::{Duration, Instant};

use detached_core::error::Result;
use gpui::{App, Context, Entity, Subscription, Task};
use serde::{Deserialize, Serialize};

use crate::blocking;
use crate::calls::{Machine, Scope, ScopeId};
use crate::invalidate::{self, WatchPath};

pub(crate) use evict::input;
pub use evict::{find, find_named, get, get_for_view, named, named_for_view};

pub struct Policy<T> {
    /// Window activation reloads a value older than this; None leaves it to its other inputs.
    pub fresh_for: Option<Duration>,
    /// Reloads every period while an interest is held and the window shows; a value that does not
    /// meet the condition, only every `IDLE.max(every * 5)`.
    pub poll: Option<(Duration, When<T>)>,
}

const IDLE: Duration = Duration::from_secs(60);

/// Sees None before a load succeeded.
pub type When<T> = fn(Option<&T>) -> bool;

/// What else marks a resource stale.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum On {
    ChatHistory,
    Turns,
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
    /// The repo's status loaded and is not what it was. Said on this machine only: older versions
    /// on the other end do not know it.
    #[serde(skip)]
    Changed(String),
    Head(String),
    /// The watcher saw a git ref change.
    Refs(String),
    /// The ref of the repo that changed, None when it is not known which. Said on this machine only.
    #[serde(skip)]
    Ref(String, Option<String>),
    File(String),
    /// A first read may have finished before the host installed its watch.
    RepoWatched(String),
    /// A session's task list changed; a 0.11.2 host also says `Mission`.
    #[serde(alias = "Mission")]
    Tasks,
    /// An environment profile or repository environment changed. Said on this machine only.
    #[serde(skip)]
    Environments,
    Jira,
    JiraIssue(String),
}

impl On {
    /// `Changed` on this machine; `Status` on a host, as older versions do not send `Changed`.
    pub fn status_changed(scope: &ScopeId, repo: impl Into<String>) -> Self {
        if scope.is_local() {
            Self::Changed(repo.into())
        } else {
            Self::Status(repo.into())
        }
    }

    pub(crate) fn watch(&self) -> Option<WatchPath> {
        match self {
            Self::Status(path)
            | Self::Changed(path)
            | Self::Head(path)
            | Self::Fetched(path)
            | Self::MrRemote(path)
            | Self::Mrs(path)
            | Self::Pipelines(path)
            | Self::ProcessDefinitions(path)
            | Self::RepoWatched(path) => Some(WatchPath::Repo(path.clone())),
            Self::File(path) => Some(WatchPath::File(path.clone())),
            Self::ChatHistory
            | Self::Turns
            | Self::CouncilHistory(_)
            | Self::Refs(_)
            | Self::Ref(..)
            | Self::Plugins
            | Self::PluginLog
            | Self::Skills
            | Self::Limits
            | Self::Tasks
            | Self::Environments
            | Self::Jira
            | Self::JiraIssue(_) => None,
        }
    }
    pub(crate) fn watches_tree(&self) -> bool {
        matches!(
            self,
            Self::Status(_) | Self::Changed(_) | Self::RepoWatched(_)
        )
    }
}

type Load<T> = Box<dyn Fn(Option<&Scope>, &App) -> Task<Result<T>>>;

/// What is known of a resource; a refresh takes away neither the value nor the error it had.
#[derive(Debug, PartialEq, Eq)]
pub enum Known<'a, T: ?Sized> {
    Reading,
    Failed(&'a str),
    /// The value, and why its last refresh failed.
    Is(&'a T, Option<&'a str>),
}

impl<'a, T: ?Sized> Known<'a, T> {
    pub fn error(self) -> Option<&'a str> {
        match self {
            Self::Failed(why) | Self::Is(_, Some(why)) => Some(why),
            Self::Reading | Self::Is(_, None) => None,
        }
    }
}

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
    /// The last load was thrown away: the next one is shown even if a change comes meanwhile, or
    /// changes that come faster than a load would keep any from being shown.
    thrown: bool,
    held: Rc<()>,
    polling: Option<Task<()>>,
}

/// Keeps a resource loaded while it lives.
pub struct Interest<T> {
    resource: Entity<Resource<T>>,
    /// The loads that must have ended for this interest's own load.
    due: u64,
    _held: Option<Rc<()>>,
    _watch: Option<Entity<()>>,
    _redraw: Option<Subscription>,
}

/// What reaches every resource.
pub(crate) enum Input<'a> {
    Activated,
    On(On),
    Reset(On),
    Scoped(&'a ScopeId, &'a BTreeSet<On>),
    Machine(&'a Machine, &'a BTreeSet<On>),
    Reconnected(&'a Scope),
    Revoked(&'a ScopeId),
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
            thrown: false,
            held: Rc::default(),
            polling: None,
        }
    }

    pub fn on(mut self, on: On) -> Self {
        self.on.push(on);
        self
    }

    pub fn loading(&self) -> bool {
        self.loading.is_some()
    }

    pub fn known(&self) -> Known<'_, T> {
        match (&self.value, &self.error) {
            (Some(value), why) => Known::Is(value, why.as_deref()),
            (None, Some(why)) => Known::Failed(why),
            (None, None) => Known::Reading,
        }
    }

    #[cfg(test)]
    pub(crate) fn loads(&self) -> u64 {
        self.loads
    }

    fn held(&self) -> bool {
        Rc::strong_count(&self.held) > 1
    }

    fn stale(&self, cx: &App) -> bool {
        self.policy
            .fresh_for
            .is_some_and(|fresh| self.value.is_none() || self.older(fresh, cx))
    }

    /// Whether a resource that had no holder may have missed updates and must reload when re-held.
    fn catches_up(&self, cx: &App) -> bool {
        self.value.is_none()
            || self.error.is_some()
            || self.discard_load
            || self.thrown
            || !self.on.is_empty()
            || self.policy.poll.is_some()
            || self.stale(cx)
    }

    fn older(&self, than: Duration, cx: &App) -> bool {
        let now = cx.background_executor().now();
        self.at.is_none_or(|at| now - at >= than)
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
                this.thrown = std::mem::take(&mut this.discard_load);
                if !this.thrown {
                    this.applied = this.loads;
                    this.at = Some(cx.background_executor().now());
                    match r {
                        Ok(_) if this.edited => {}
                        Ok(v) => (this.value, this.error) = (Some(v), None),
                        Err(_) if this.edited => {}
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
        let matches_on = |on: &On, inputs: &BTreeSet<On>| {
            inputs.contains(on)
                || matches!(on, On::JiraIssue(k) if k.is_empty())
                    && inputs.iter().any(|i| matches!(i, On::JiraIssue(_)))
        };
        let stale =
            match input {
                Input::Activated => self.stale(cx),
                Input::On(on) => self.on.contains(on),
                Input::Machine(_, inputs) => {
                    let stale = self.on.iter().any(|on| matches_on(on, inputs));
                    self.discard_load |= stale && self.loading() && !self.thrown;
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
                        matches_on(on, inputs)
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
                        self.thrown = false;
                        cx.notify();
                    }
                    self.discard_load |= self.loading() && !self.thrown;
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

    /// Updates the resource's polling policy, cancelling or starting the timer as needed.
    pub fn set_poll(&mut self, poll: Option<(Duration, When<T>)>, cx: &mut Context<Self>) {
        let same = match (self.policy.poll, poll) {
            (Some((a, _)), Some((b, _))) => a == b,
            (None, None) => true,
            _ => false,
        };
        self.policy.poll = poll;
        if !same {
            self.polling = None;
            self.poll(cx);
        }
    }

    /// Starts the policy's poll unless it runs; it stops at a tick that finds its conditions gone.
    fn poll(&mut self, cx: &mut Context<Self>) {
        let Some((every, _)) = self.policy.poll else {
            return;
        };
        if self.polling.is_some() || !self.held() {
            return;
        }
        self.polling = Some(crate::spawn_entity(cx, async move |this, cx| {
            loop {
                cx.background_executor().timer(every).await;
                let go = this.update(cx, |r, cx| {
                    let Some((_, when)) = r.policy.poll else {
                        r.polling = None;
                        return false;
                    };
                    let go = r.held();
                    let idle = IDLE.max(every * 5);
                    let due = when(r.value.as_ref()) || r.older(idle, cx);
                    if go && due && r.loading.is_none() && invalidate::visible(cx) {
                        r.refresh(cx);
                    }
                    if !go {
                        r.polling = None;
                    }
                    go
                });
                if !go.unwrap_or(false) {
                    return;
                }
            }
        }));
    }
}

impl<T: Send + 'static> Interest<T> {
    /// Refreshes `resource`; activation and its poll reload it while this lives.
    pub fn new(resource: Entity<Resource<T>>, cx: &mut App) -> Self {
        Self::attach(resource, true, cx)
    }

    fn attach(resource: Entity<Resource<T>>, refresh: bool, cx: &mut App) -> Self {
        let (held, due, watch) = resource.update(cx, |r, cx| {
            let watch = watch_of(r, cx);
            if refresh || !r.held() || !r.loading() && r.stale(cx) {
                r.refresh(cx);
            }
            r.poll(cx);
            (r.held.clone(), r.due, watch)
        });
        Interest {
            resource,
            due,
            _held: Some(held),
            _watch: watch,
            _redraw: None,
        }
    }

    /// Holds or lets go of the resource's watch and poll; the entity and its last value stay.
    pub fn hold(&mut self, seen: bool, cx: &mut App) {
        if seen == self._held.is_some() {
            return;
        }
        if !seen {
            self._held = None;
            self._watch = None;
            return;
        }
        let (held, due, watch) = self.resource.update(cx, |r, cx| {
            let watch = watch_of(r, cx);
            if !r.held() && r.catches_up(cx) || !r.loading() && r.stale(cx) {
                r.refresh(cx);
            }
            r.poll(cx);
            let due = match r.value.is_some() || r.error.is_some() {
                true => self.due,
                false => r.due,
            };
            (r.held.clone(), due, watch)
        });
        (self._held, self.due, self._watch) = (Some(held), due, watch);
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

    /// `Reading` until it is `loaded`.
    pub fn known<'a>(&self, cx: &'a App) -> Known<'a, T> {
        self.loaded(cx).map_or(Known::Reading, Resource::known)
    }

    /// For a Refresh button: loads now, whatever its age, or once the running load is done.
    pub fn refresh(&self, cx: &mut App) {
        self.resource.update(cx, |r, cx| r.refresh(cx));
    }
}

fn watch_of<T>(r: &Resource<T>, cx: &mut App) -> Option<Entity<()>> {
    r.scope.as_ref().and_then(|scope| {
        let paths: BTreeSet<_> = r.on.iter().filter_map(On::watch).collect();
        let trees: BTreeSet<_> =
            r.on.iter()
                .filter(|on| on.watches_tree())
                .filter_map(|on| match on.watch()? {
                    WatchPath::Repo(path) => Some(path),
                    WatchPath::File(_) => None,
                })
                .collect();
        (!paths.is_empty()).then(|| invalidate::hold_for(scope.id().clone(), paths, trees, cx))
    })
}

#[cfg(test)]
mod tests;

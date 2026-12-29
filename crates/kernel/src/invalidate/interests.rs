use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};

use gpui::{App, AppContext, Entity, EntityId, Global};
use serde::{Deserialize, Serialize};

use crate::calls::ScopeId;
use crate::resource::On;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) enum WatchPath {
    Repo(String),
    File(String),
}

impl WatchPath {
    pub(super) fn initial(&self) -> On {
        match self {
            Self::Repo(repo) => On::RepoWatched(repo.clone()),
            Self::File(file) => On::File(file.clone()),
        }
    }
}

pub(crate) type WatchSet = BTreeSet<WatchPath>;

#[derive(Default)]
pub(crate) struct Interests(HashMap<EntityId, WatchInterest>);

impl Global for Interests {}

pub(super) struct WatchInterest {
    pub(super) scope: ScopeId,
    pub(super) paths: WatchSet,
    pub(super) trees: BTreeSet<String>,
    pub(super) feed: Option<WatchFeed>,
}

pub(super) struct WatchFeed {
    pub(super) ready: RefCell<WatchSet>,
    pub(super) emit: Box<dyn Fn(On)>,
}

fn repo_trees(paths: &WatchSet) -> BTreeSet<String> {
    paths
        .iter()
        .filter_map(|p| match p {
            WatchPath::Repo(path) => Some(path.clone()),
            WatchPath::File(_) => None,
        })
        .collect()
}

fn register(
    scope: ScopeId,
    paths: WatchSet,
    trees: BTreeSet<String>,
    feed: Option<WatchFeed>,
    cx: &mut App,
) -> Entity<()> {
    let key = cx.new(|_| ());
    let id = key.entity_id();
    cx.observe_release(&key, move |_, cx| {
        cx.default_global::<Interests>().0.remove(&id);
    })
    .detach();
    cx.default_global::<Interests>().0.insert(
        id,
        WatchInterest {
            scope,
            paths,
            trees,
            feed,
        },
    );
    key
}

#[cfg(test)]
pub(crate) fn hold(scope: ScopeId, paths: WatchSet, cx: &mut App) -> Entity<()> {
    let trees = repo_trees(&paths);
    register(scope, paths, trees, None, cx)
}

pub(crate) fn hold_for(
    scope: ScopeId,
    paths: WatchSet,
    trees: BTreeSet<String>,
    cx: &mut App,
) -> Entity<()> {
    register(scope, paths, trees, None, cx)
}

pub(crate) fn watch_client(
    scope: ScopeId,
    emit: impl Fn(On) + 'static,
    cx: &mut App,
) -> Entity<()> {
    let feed = WatchFeed {
        ready: RefCell::default(),
        emit: Box::new(emit),
    };
    register(scope, WatchSet::new(), BTreeSet::new(), Some(feed), cx)
}

pub(crate) fn set_watches(key: &Entity<()>, paths: WatchSet, cx: &mut App) {
    let entry = &cx.global::<Interests>().0[&key.entity_id()];
    if entry.paths != paths {
        let entry = cx
            .global_mut::<Interests>()
            .0
            .get_mut(&key.entity_id())
            .expect("live watch registration");
        if let Some(feed) = &entry.feed {
            feed.ready.borrow_mut().retain(|path| paths.contains(path));
        }
        entry.trees = repo_trees(&paths);
        entry.paths = paths;
    }
}

pub(super) fn interests(cx: &App) -> impl Iterator<Item = &WatchInterest> {
    cx.try_global::<Interests>()
        .into_iter()
        .flat_map(|interests| interests.0.values())
}

pub(crate) fn held_watches(scope: &ScopeId, cx: &App) -> WatchSet {
    interests(cx)
        .filter(|entry| &entry.scope == scope)
        .flat_map(|entry| entry.paths.iter().cloned())
        .collect()
}

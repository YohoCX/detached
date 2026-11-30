use std::collections::{BTreeMap, HashSet};

use detached_core::docs::Docs;
use detached_core::sessions::{MAIN, Workset};
use detached_core::types::RepoInfo;
use gpui::{App, AppContext, Context, Entity, EntityId, Global, Subscription, WeakEntity};

use crate::council::{self, Rounds};
use crate::invalidate::RepoList;
use crate::resource::Interest;
use crate::session::Session;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub repo: String,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Ask {
        id: String,
        session: WeakEntity<Session>,
        title: String,
        question: bool,
    },
    Fix {
        task: String,
        round: String,
        finding: String,
        title: String,
    },
    Doc {
        path: String,
        title: String,
    },
}

type Place = (String, String);
pub(crate) type Checkouts = Vec<(RepoInfo, Place)>;

struct Checkout {
    info: RepoInfo,
    places: Vec<Place>,
    docs: Interest<Docs>,
    rounds: Interest<Rounds>,
    _updates: [Subscription; 2],
    entries: Vec<Entry>,
}

#[derive(Default)]
pub struct Waiting {
    asks: BTreeMap<String, Entry>,
    repos: BTreeMap<String, Checkout>,
}

struct Index(Entity<Waiting>);

impl Global for Index {}

pub(crate) fn init(cx: &mut App) {
    let index = cx.new(|_| Waiting::default());
    cx.set_global(Index(index));
}

impl Waiting {
    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<Index>().0.clone()
    }

    pub fn get(cx: &App) -> &Self {
        cx.global::<Index>().0.read(cx)
    }

    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.asks
            .values()
            .chain(self.repos.values().flat_map(|r| &r.entries))
    }

    pub fn ask(&self, id: &str) -> Option<&Entry> {
        self.asks.get(id)
    }

    pub fn has_ask(&self, owner: EntityId) -> bool {
        self.asks.values().any(|entry| {
            matches!(&entry.kind, Kind::Ask { session, .. } if session.entity_id() == owner)
        })
    }

    pub fn places(&self, repo: &str) -> &[(String, String)] {
        self.repos.get(repo).map_or(&[], |r| r.places.as_slice())
    }

    pub fn docs<'a>(&self, repo: &str, cx: &'a App) -> Option<&'a Docs> {
        let loaded = self.repos.get(repo)?.docs.loaded(cx)?;
        loaded.value.as_ref().filter(|_| loaded.error.is_none())
    }

    pub fn rounds<'a>(&self, repo: &str, cx: &'a App) -> Option<&'a Rounds> {
        let loaded = self.repos.get(repo)?.rounds.loaded(cx)?;
        loaded.value.as_ref().filter(|_| loaded.error.is_none())
    }

    pub fn checkouts<'a>(
        &'a self,
        workspace: &'a str,
        session: &'a str,
    ) -> impl Iterator<Item = &'a RepoInfo> + 'a {
        self.repos.values().filter_map(move |c| {
            c.places
                .iter()
                .any(|(ws, sid)| ws == workspace && sid == session)
                .then_some(&c.info)
        })
    }

    fn rebuild(&mut self, repo: &str, cx: &mut Context<Self>) {
        let Some(checkout) = self.repos.get_mut(repo) else {
            return;
        };
        let entry = |kind| Entry {
            repo: repo.into(),
            kind,
        };
        let mut entries = vec![];
        if let Some(rounds) = checkout
            .rounds
            .loaded(cx)
            .filter(|r| r.error.is_none())
            .and_then(|r| r.value.as_ref())
        {
            entries.extend(
                rounds
                    .ready_fixes(repo, cx)
                    .map(|(task, round, finding, title)| {
                        entry(Kind::Fix {
                            task: task.into(),
                            round: round.into(),
                            finding: finding.into(),
                            title: title.into(),
                        })
                    }),
            );
        }
        if let Some(docs) = checkout
            .docs
            .loaded(cx)
            .filter(|r| r.error.is_none())
            .and_then(|r| r.value.as_ref())
        {
            let mut seen = HashSet::new();
            entries.extend(
                docs.all
                    .iter()
                    .filter(|&d| !d.newer.is_empty() && seen.insert(d.path.as_str()))
                    .map(|d| {
                        entry(Kind::Doc {
                            path: d.path.clone(),
                            title: d.title.clone(),
                        })
                    }),
            );
        }
        if entries != checkout.entries {
            checkout.entries = entries;
            cx.notify();
        }
    }
}

pub(crate) fn ask_added(
    cx: &mut Context<Session>,
    id: String,
    repo: &str,
    title: String,
    question: bool,
) {
    let session = cx.weak_entity();
    Waiting::global(cx).update(cx, |index, cx| {
        let entry = Entry {
            repo: repo.into(),
            kind: Kind::Ask {
                id: id.clone(),
                session,
                title,
                question,
            },
        };
        index.asks.insert(id, entry);
        cx.notify();
    });
}

pub(crate) fn asks_removed<'a>(cx: &mut App, ids: impl IntoIterator<Item = &'a str>) {
    Waiting::global(cx).update(cx, |index, cx| {
        let mut changed = false;
        for id in ids {
            changed |= index.asks.remove(id).is_some();
        }
        if changed {
            cx.notify();
        }
    });
}

pub(crate) fn fix_changed(cx: &mut App, repo: &str) {
    Waiting::global(cx).update(cx, |index, cx| index.rebuild(repo, cx));
}

pub(crate) fn checkouts(workspace: &str, list: &RepoList, sets: &[Workset]) -> Checkouts {
    let mains = list.repos.iter().filter(|r| r.worktree_of.is_none());
    let place = |session: &str| (workspace.to_owned(), session.to_owned());
    let mut all = mains
        .clone()
        .map(|r| (r.clone(), place(MAIN)))
        .collect::<Vec<_>>();
    for set in sets.iter().filter(|s| s.visible()) {
        for m in set.members.iter().filter(|m| m.state.usable()) {
            if let Some(main) = mains
                .clone()
                .find(|r| r.path == m.repo || list.aliases.get(&r.path) == Some(&m.repo))
            {
                all.push((
                    RepoInfo {
                        path: m.path.clone(),
                        worktree_of: Some(m.repo.clone()),
                        ..main.clone()
                    },
                    place(&set.id),
                ));
            }
        }
    }
    all
}

pub(crate) fn set_checkouts(cx: &mut App, all: Checkouts) {
    let mut repos = BTreeMap::<_, (_, Vec<_>)>::new();
    for (info, place) in all {
        repos
            .entry(info.path.clone())
            .or_insert_with(|| (info, vec![]))
            .1
            .push(place);
    }
    Waiting::global(cx).update(cx, |index, cx| {
        let before = index.repos.len();
        index.repos.retain(|repo, _| repos.contains_key(repo));
        let mut changed = before != index.repos.len();
        for (repo, (info, mut places)) in repos {
            places.sort();
            places.dedup();
            if let Some(checkout) = index.repos.get_mut(&repo) {
                changed |= checkout.places != places;
                (checkout.info, checkout.places) = (info, places);
                continue;
            }
            let docs = crate::docs::get(cx, &repo);
            let rounds = council::rounds(cx, &repo);
            let updates = [
                cx.observe(&docs, {
                    let repo = repo.clone();
                    move |index, _, cx| {
                        index.rebuild(&repo, cx);
                        cx.notify();
                    }
                }),
                cx.observe(&rounds, {
                    let repo = repo.clone();
                    move |index, _, cx| {
                        index.rebuild(&repo, cx);
                        cx.notify();
                    }
                }),
            ];
            let docs = Interest::new(docs, cx);
            let rounds = Interest::new(rounds, cx);
            index.repos.insert(
                repo.clone(),
                Checkout {
                    info,
                    places,
                    docs,
                    rounds,
                    _updates: updates,
                    entries: vec![],
                },
            );
            index.rebuild(&repo, cx);
            changed = true;
        }
        if changed {
            cx.notify();
        }
    });
}

pub(crate) fn repos(cx: &App) -> impl Iterator<Item = &RepoInfo> {
    Waiting::get(cx).repos.values().map(|r| &r.info)
}

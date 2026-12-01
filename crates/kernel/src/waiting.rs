use std::collections::{BTreeMap, HashMap, HashSet};

use detached_core::docs::Docs;
use detached_core::sessions::{MAIN, Workset};
use detached_core::types::RepoInfo;
use gpui::{App, AppContext, Context, Entity, EntityId, Global, Subscription, WeakEntity};
use serde::{Deserialize, Serialize};

use crate::calls::ScopeId;
use crate::chat;
use crate::council::{self, Rounds, fixes};
use crate::invalidate::RepoList;
use crate::resource::Interest;
use crate::session::{self, Session};

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub repo: String,
    pub kind: Kind,
    pub scope: Option<ScopeId>,
    pub worksets: Vec<String>,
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
        review: FixReview,
    },
    Doc {
        path: String,
        title: String,
        details: DocDetails,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DocDetails {
    pub covers: Vec<String>,
    pub newer: usize,
    pub latest: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FixReview {
    pub branch: String,
    pub head: String,
    pub mergeable: bool,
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
    mirrors: HashMap<ScopeId, BTreeMap<String, Entry>>,
    mirror_sessions: HashMap<ScopeId, Vec<Entity<Session>>>,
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
            .chain(self.mirrors.values().flat_map(|entries| entries.values()))
    }

    pub fn ask(&self, id: &str) -> Option<&Entry> {
        self.asks
            .get(id)
            .or_else(|| self.mirrors.values().find_map(|entries| entries.get(id)))
    }

    pub fn ask_in(&self, scope: &ScopeId, id: &str) -> Option<&Entry> {
        if scope.is_local() {
            self.asks.get(id)
        } else {
            self.mirrors.get(scope)?.get(id)
        }
    }

    pub fn has_ask(&self, owner: EntityId) -> bool {
        self.entries().any(|entry| {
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
            scope: None,
            worksets: vec![],
        };
        let mut entries = vec![];
        if let Some(rounds) = checkout
            .rounds
            .loaded(cx)
            .filter(|r| r.error.is_none())
            .and_then(|r| r.value.as_ref())
        {
            entries.extend(rounds.ready_fixes(repo, cx).map(
                |(task, round, finding, title, review)| {
                    entry(Kind::Fix {
                        task: task.into(),
                        round: round.into(),
                        finding: finding.into(),
                        title: title.into(),
                        review,
                    })
                },
            ));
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
                            details: DocDetails {
                                covers: d.covers.clone(),
                                newer: d.newer.len(),
                                latest: d.newer[0].subject.clone(),
                            },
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
            scope: None,
            worksets: vec![],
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
            let scope = crate::calls::Scope::local(places[0].0.clone());
            let rounds = council::rounds_in(cx, scope, &repo, false);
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

pub(crate) fn ask_session(
    id: &str,
    scope: &ScopeId,
    entry: &str,
    cx: &App,
) -> Option<Entity<Session>> {
    let Kind::Ask { session, .. } = &Waiting::get(cx).asks.get(id)?.kind else {
        return None;
    };
    let s = session.upgrade()?;
    let run = s.read(cx);
    (run.workspace() == scope && run.entry_id() == entry).then_some(s)
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Snapshot {
    entries: BTreeMap<String, Row>,
    sessions: BTreeMap<String, session::Snapshot>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Row {
    repo: String,
    worksets: Vec<String>,
    kind: RowKind,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
enum RowKind {
    Ask {
        entry: String,
        title: String,
        question: bool,
    },
    Fix {
        task: String,
        round: String,
        finding: String,
        title: String,
        review: FixReview,
    },
    Doc {
        path: String,
        title: String,
        details: DocDetails,
    },
}

pub(crate) fn capture(scope: &ScopeId, cx: &App) -> Snapshot {
    let projected: HashSet<_> = chat::all(scope, cx)
        .flat_map(|chat| &chat.read(cx).sessions)
        .chain(fixes::sessions(scope, cx))
        .map(Entity::entity_id)
        .collect();
    let waiting = Waiting::get(cx);
    let mut entries = BTreeMap::new();
    let mut sessions = BTreeMap::new();
    for (id, entry) in &waiting.asks {
        let Kind::Ask {
            session,
            title,
            question,
            ..
        } = &entry.kind
        else {
            continue;
        };
        let Some(s) = session.upgrade() else { continue };
        let run = s.read(cx);
        if run.workspace() != scope {
            continue;
        }
        if !projected.contains(&s.entity_id()) {
            sessions
                .entry(run.entry_id().to_owned())
                .or_insert_with(|| session::Snapshot::capture(run, cx));
        }
        entries.insert(
            id.clone(),
            Row {
                repo: entry.repo.clone(),
                worksets: vec![run.who.workset.as_ref().map_or(MAIN, |(_, id)| id).into()],
                kind: RowKind::Ask {
                    entry: run.entry_id().into(),
                    title: title.clone(),
                    question: *question,
                },
            },
        );
    }
    for (repo, checkout) in &waiting.repos {
        let worksets: Vec<_> = checkout
            .places
            .iter()
            .filter(|(ws, _)| ws == &scope.workspace)
            .map(|(_, id)| id.clone())
            .collect();
        if worksets.is_empty() {
            continue;
        }
        for entry in &checkout.entries {
            let (id, kind) = match &entry.kind {
                Kind::Fix {
                    task,
                    round,
                    finding,
                    title,
                    review,
                } => (
                    serde_json::json!(["fix", repo, task, round, finding]).to_string(),
                    RowKind::Fix {
                        task: task.clone(),
                        round: round.clone(),
                        finding: finding.clone(),
                        title: title.clone(),
                        review: review.clone(),
                    },
                ),
                Kind::Doc {
                    path,
                    title,
                    details,
                } => (
                    serde_json::json!(["doc", repo, path]).to_string(),
                    RowKind::Doc {
                        path: path.clone(),
                        title: title.clone(),
                        details: details.clone(),
                    },
                ),
                Kind::Ask { .. } => continue,
            };
            entries.insert(
                id,
                Row {
                    repo: repo.clone(),
                    worksets: worksets.clone(),
                    kind,
                },
            );
        }
    }
    Snapshot { entries, sessions }
}

pub(crate) fn clear_scope(scope: &ScopeId, cx: &mut App) {
    Waiting::global(cx).update(cx, |waiting, cx| {
        waiting.mirror_sessions.remove(scope);
        if waiting.mirrors.remove(scope).is_some() {
            cx.notify();
        }
    });
}

pub(crate) fn project(scope: &ScopeId, snapshot: Snapshot, cx: &mut App) {
    let old: BTreeMap<_, _> = Waiting::get(cx)
        .mirrors
        .get(scope)
        .into_iter()
        .flat_map(|entries| entries.values())
        .filter_map(|e| match &e.kind {
            Kind::Ask { session, .. } => {
                let s = session.upgrade()?;
                Some((s.read(cx).entry_id().to_owned(), s))
            }
            _ => None,
        })
        .collect();
    let mut sessions: BTreeMap<_, _> = chat::all(scope, cx)
        .flat_map(|chat| &chat.read(cx).sessions)
        .chain(fixes::sessions(scope, cx))
        .map(|s| (s.read(cx).entry_id().to_owned(), s.clone()))
        .collect();
    let standalone: Vec<_> = snapshot
        .sessions
        .into_iter()
        .map(|(id, session)| {
            let s = session.project(scope, old.get(&id), cx);
            sessions.insert(id, s.clone());
            s
        })
        .collect();
    let entries: BTreeMap<_, _> = snapshot
        .entries
        .into_iter()
        .filter_map(|(id, row)| {
            let kind = match row.kind {
                RowKind::Ask {
                    entry,
                    title,
                    question,
                } => Kind::Ask {
                    id: id.clone(),
                    session: sessions.get(&entry)?.downgrade(),
                    title,
                    question,
                },
                RowKind::Fix {
                    task,
                    round,
                    finding,
                    title,
                    review,
                } => Kind::Fix {
                    task,
                    round,
                    finding,
                    title,
                    review,
                },
                RowKind::Doc {
                    path,
                    title,
                    details,
                } => Kind::Doc {
                    path,
                    title,
                    details,
                },
            };
            Some((
                id,
                Entry {
                    repo: row.repo,
                    kind,
                    scope: Some(scope.clone()),
                    worksets: row.worksets,
                },
            ))
        })
        .collect();
    Waiting::global(cx).update(cx, |waiting, cx| {
        if waiting.mirrors.get(scope) != Some(&entries) {
            waiting.mirrors.insert(scope.clone(), entries);
        }
        // Keep standalone ask sessions alive and refresh full cards even when their row is stable.
        waiting.mirror_sessions.insert(scope.clone(), standalone);
        cx.notify();
    });
}

use detached_core::error::Result;
use std::collections::{BTreeMap, HashMap, HashSet};

use detached_core::sessions::{MAIN, Workset};
use detached_core::types::RepoInfo;
use gpui::{App, AppContext, Context, Entity, EntityId, Global, Subscription, WeakEntity};
use serde::{Deserialize, Serialize};

use crate::calls::ScopeId;
use crate::chat;
use crate::council::owner::{council_owner, run_mission};
use crate::council::{self, Rounds, fixes, live};
use crate::doc::Doc;
use crate::invalidate::RepoList;
use crate::resource::Interest;
use crate::session::{self, Session};
use crate::ui_state;
use crate::workspace::Workspace;

const SEEN_COUNCILS: &str = "council.seen";
const SEEN_COUNCILS_MAX: usize = 200;

fn council_seen_key(repo: &str, task: &str, round: &str) -> String {
    format!("{repo}\0{task}\0{round}")
}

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
    Council {
        task: String,
        round: String,
        finding: String,
        count: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FixReview {
    pub branch: String,
    pub head: String,
    pub mergeable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oldest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

type Place = (String, String);
pub(crate) type Checkouts = Vec<(RepoInfo, Place)>;

struct Checkout {
    scope: ScopeId,
    path_key: String,
    info: RepoInfo,
    places: Vec<Place>,
    rounds: Interest<Rounds>,
    _update: Subscription,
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

    fn checkout(&self, repo: &str) -> Option<&Checkout> {
        self.repos
            .get(repo)
            .or_else(|| self.repos.values().find(|c| c.path_key == repo))
    }

    pub fn has_council(&self, scope: &ScopeId, repo: &str, task: &str, round: &str) -> bool {
        let same = |e: &Entry| matches!(&e.kind, Kind::Council { task: t, round: r, .. } if t == task && r == round);
        if scope.is_local() {
            return self
                .checkout(repo)
                .is_some_and(|c| c.entries.iter().any(same));
        }
        let key = self.checkout(repo).map(|c| c.path_key.as_str());
        self.mirrors
            .get(scope)
            .into_iter()
            .flat_map(BTreeMap::values)
            .any(|e| (e.repo == repo || key == Some(e.repo.as_str())) && same(e))
    }

    pub fn places(&self, repo: &str) -> &[(String, String)] {
        self.checkout(repo).map_or(&[], |r| r.places.as_slice())
    }

    pub(crate) fn workspaces_of(&self, scope: &ScopeId, repo: &str, cx: &App) -> Vec<String> {
        let key = Workspace::get(cx).path_key_in(scope, repo);
        self.repos
            .iter()
            .filter(|(path, c)| path.as_str() == repo || c.path_key == key)
            .flat_map(|(_, c)| c.places.iter().map(|(ws, _)| ws.clone()))
            .collect()
    }

    pub fn rounds<'a>(&self, repo: &str, cx: &'a App) -> Option<&'a Rounds> {
        let loaded = self.checkout(repo)?.rounds.loaded(cx)?;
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
        let scope = checkout.scope.clone();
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
            for (task, round, finding, title, review) in rounds.ready_fixes(&scope, repo, cx) {
                entries.push(entry(Kind::Fix {
                    task: task.into(),
                    round: round.into(),
                    finding: finding.into(),
                    title: title.into(),
                    review,
                }));
            }
            for (task, round, count, finding) in rounds.owner_findings(&scope, repo, cx) {
                if !ui_state::has(SEEN_COUNCILS, &council_seen_key(repo, task, round), cx) {
                    entries.push(entry(Kind::Council {
                        task: task.into(),
                        round: round.into(),
                        finding: finding.into(),
                        count,
                    }));
                }
            }
        }
        if entries != checkout.entries {
            checkout.entries = entries;
            cx.notify();
        }
    }
}

/// What waits in a mission, of its workers and Councils too.
pub fn waits_in<'a>(
    workspace: &'a str,
    session: &'a str,
    cx: &'a App,
) -> impl Iterator<Item = &'a Entry> {
    let entries = Waiting::get(cx).entries();
    entries.filter(move |entry| in_session(entry, workspace, session, cx))
}

pub fn asks_in<'a>(
    workspace: &'a str,
    session: &'a str,
    cx: &'a App,
) -> impl Iterator<Item = &'a Entry> {
    waits_in(workspace, session, cx).filter(|entry| matches!(entry.kind, Kind::Ask { .. }))
}

fn in_session(entry: &Entry, workspace: &str, session_id: &str, cx: &App) -> bool {
    let w = Workspace::get(cx);
    if let Some(scope) = &entry.scope {
        return w.scope().id() == scope
            && scope.workspace == workspace
            && entry.worksets.iter().any(|id| id == session_id);
    }
    if !w.scope().id().is_local() {
        return false;
    }
    let contains = |repo: &str| {
        (w.id() == Some(workspace)
            && w.session_id() == session_id
            && w.session_repos().iter().any(|r| r.path == repo))
            || Waiting::get(cx)
                .places(repo)
                .iter()
                .any(|(ws, session)| ws == workspace && session == session_id)
    };
    if let Kind::Ask { session, .. } = &entry.kind {
        let id = session.entity_id();
        if let Some(chat) = owning_chat(entry, id, cx) {
            return chat.read(cx).owned_by(workspace, session_id);
        }
        if let Some(run) = session.upgrade()
            && let Some((ws, sid)) = &run.read(cx).who.workset
        {
            return ws == workspace && sid == session_id;
        }
        if let Some((ws, sid)) = run_mission(id, cx) {
            return ws == workspace && sid == session_id;
        }
    }
    if let Kind::Council { task, round, .. } = &entry.kind
        && let Some((ws, id)) = council_owner(&entry.repo, task, round, cx)
    {
        return ws == workspace && id == session_id;
    }
    contains(&entry.repo)
}

pub fn owning_chat(entry: &Entry, id: EntityId, cx: &App) -> Option<Entity<chat::Chat>> {
    let owns =
        |chat: &&Entity<chat::Chat>| chat.read(cx).sessions.iter().any(|s| s.entity_id() == id);
    if let Some(scope) = &entry.scope {
        chat::all(scope, cx).find(owns).cloned()
    } else {
        chat::locals(cx).find(owns).cloned()
    }
}

/// The page of the Council round or fix that `id` works for.
pub fn council_doc(id: EntityId, cx: &App) -> Option<Doc> {
    for council in live::everywhere(cx) {
        let council = council.read(cx);
        if council
            .live
            .iter()
            .any(|p| p.session.as_ref().is_some_and(|s| s.entity_id() == id))
        {
            return Some(Doc::Council {
                repo: council.repo.clone(),
                task: council.task.clone(),
                round: council.run.clone(),
            });
        }
    }
    fixes::everywhere(cx).find_map(|fix| {
        let fix = fix.read(cx);
        let session = fix.session.as_ref()?;
        (session.entity_id() == id).then(|| Doc::Council {
            repo: fix.repo.clone(),
            task: fix.task.clone(),
            round: fix.run.clone(),
        })
    })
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

pub(crate) fn mark_council_seen(repo: &str, task: &str, round: &str, cx: &mut App) {
    let key = council_seen_key(repo, task, round);
    if !ui_state::has(SEEN_COUNCILS, &key, cx) {
        let mut seen: Vec<String> = ui_state::get(SEEN_COUNCILS, cx).unwrap_or_default();
        seen.push(key);
        let extra = seen.len().saturating_sub(SEEN_COUNCILS_MAX);
        seen.drain(..extra);
        ui_state::set(SEEN_COUNCILS, seen, cx);
    }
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
            if let Some(checkout) = index.repos.get_mut(&repo)
                && places.iter().any(|(ws, _)| ws == &checkout.scope.workspace)
            {
                let path_key = Workspace::get(cx)
                    .path_key_in(&checkout.scope, &repo)
                    .to_owned();
                changed |= checkout.places != places || checkout.path_key != path_key;
                (checkout.info, checkout.places, checkout.path_key) = (info, places, path_key);
                continue;
            }
            let scope = crate::calls::Scope::local(places[0].0.clone());
            let scope_id = scope.id().clone();
            let path_key = Workspace::get(cx).path_key_in(&scope_id, &repo).to_owned();
            let rounds = council::rounds_in(cx, scope, &repo, false);
            let update = cx.observe(&rounds, {
                let repo = repo.clone();
                move |index, _, cx| {
                    index.rebuild(&repo, cx);
                    cx.notify();
                }
            });
            let rounds = Interest::new(rounds, cx);
            index.repos.insert(
                repo.clone(),
                Checkout {
                    scope: scope_id,
                    path_key,
                    info,
                    places,
                    rounds,
                    _update: update,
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

pub(crate) fn session_wait_counts(scope: &ScopeId, cx: &App) -> HashMap<String, usize> {
    let waiting = Waiting::get(cx);
    let mut counts = HashMap::new();
    if scope.is_local() {
        for entry in waiting.asks.values() {
            let Kind::Ask { session, .. } = &entry.kind else {
                continue;
            };
            let Some(s) = session.upgrade() else { continue };
            let run = s.read(cx);
            if run.workspace() != scope {
                continue;
            }
            let id = owning_chat(entry, session.entity_id(), cx)
                .and_then(|c| c.read(cx).owner().map(|(_, id)| id.to_owned()))
                .or_else(|| run.who.workset.as_ref().map(|(_, id)| id.clone()))
                .or_else(|| run_mission(session.entity_id(), cx).map(|(_, id)| id))
                .unwrap_or_else(|| MAIN.into());
            *counts.entry(id).or_default() += 1;
        }
        for (repo, checkout) in &waiting.repos {
            let here = |(ws, _): &&Place| ws == &scope.workspace;
            let places: Vec<_> = checkout.places.iter().filter(here).collect();
            for entry in checkout.entries.iter().filter(|_| !places.is_empty()) {
                if let Kind::Council { task, round, .. } = &entry.kind
                    && let Some((ws, id)) = council_owner(repo, task, round, cx)
                {
                    if ws == scope.workspace {
                        *counts.entry(id).or_default() += 1;
                    }
                    continue;
                }
                for (_, id) in &places {
                    *counts.entry(id.clone()).or_default() += 1;
                }
            }
        }
    } else if let Some(entries) = waiting.mirrors.get(scope) {
        for entry in entries.values() {
            if entry.worksets.is_empty() {
                *counts.entry(MAIN.to_owned()).or_default() += 1;
            } else {
                for id in &entry.worksets {
                    *counts.entry(id.clone()).or_default() += 1;
                }
            }
        }
    }
    counts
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
    Council {
        #[serde(default)]
        task: String,
        #[serde(default)]
        round: String,
        #[serde(default)]
        finding: String,
        #[serde(default)]
        count: usize,
    },
    // An older host still sends its stale docs; they stay on the Docs page.
    #[serde(skip_serializing)]
    Doc(serde::de::IgnoredAny),
}

pub(crate) fn capture(
    scope: &ScopeId,
    transcripts: &mut session::Transcripts,
    cx: &App,
) -> Snapshot {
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
                .or_insert_with(|| transcripts.capture("waiting", run, cx));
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
                Kind::Council {
                    task,
                    round,
                    finding,
                    count,
                } => (
                    serde_json::json!(["council", repo, task, round]).to_string(),
                    RowKind::Council {
                        task: task.clone(),
                        round: round.clone(),
                        finding: finding.clone(),
                        count: *count,
                    },
                ),
                Kind::Ask { .. } => continue,
            };
            let row_worksets = if let Kind::Council { task, round, .. } = &entry.kind
                && let Some((ws, id)) = council_owner(repo, task, round, cx)
            {
                if ws != scope.workspace {
                    continue;
                }
                vec![id]
            } else {
                worksets.clone()
            };
            entries.insert(
                id,
                Row {
                    repo: repo.clone(),
                    worksets: row_worksets,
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

pub(crate) fn project(scope: &ScopeId, snapshot: Snapshot, cx: &mut App) -> Result<()> {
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
            let s = session.project(scope, old.get(&id), cx)?;
            sessions.insert(id, s.clone());
            Ok(s)
        })
        .collect::<Result<_>>()?;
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
                RowKind::Council {
                    task,
                    round,
                    finding,
                    count,
                } => Kind::Council {
                    task,
                    round,
                    finding,
                    count,
                },
                RowKind::Doc(_) => return None,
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
        waiting.mirror_sessions.insert(scope.clone(), standalone);
        cx.notify();
    });
    Ok(())
}

#[cfg(test)]
mod tests;

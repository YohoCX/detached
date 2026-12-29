use std::collections::btree_map::Entry as BTreeEntry;
use std::collections::{BTreeMap, HashMap, HashSet};

use detached_core::sessions::{MAIN, Workset};
use detached_core::types::RepoInfo;
use gpui::{App, Context, Subscription};

use super::{Entry, Kind, SEEN_COUNCILS, Waiting, council_seen_key};
use crate::calls::{Scope, ScopeId};
use crate::council::{self, Rounds};
use crate::invalidate::RepoList;
use crate::resource::{Interest, Known};
use crate::ui_state;
use crate::workspace::Workspace;

pub type Place = (String, String);
pub(crate) type Checkouts = Vec<(RepoInfo, Place)>;

pub(super) struct Checkout {
    pub(super) scope: ScopeId,
    pub(super) path_key: String,
    pub(super) info: RepoInfo,
    pub(super) places: Vec<Place>,
    pub(super) owner: String,
    pub(super) entries: Vec<Entry>,
}

pub(super) struct History {
    pub(super) scope: ScopeId,
    pub(super) info: RepoInfo,
    pub(super) rounds: Interest<Rounds>,
    pub(super) _update: Subscription,
}

fn build_entries(scope: &ScopeId, repo: &str, rounds: &Rounds, cx: &App) -> Vec<Entry> {
    let entry = |kind| Entry {
        repo: repo.into(),
        kind,
        scope: None,
        worksets: vec![],
    };
    let mut entries = vec![];
    for (task, round, finding, title, review) in rounds.ready_fixes(scope, repo, cx) {
        entries.push(entry(Kind::Fix {
            task: task.into(),
            round: round.into(),
            finding: finding.into(),
            title: title.into(),
            review,
        }));
    }
    for (task, round, count, finding) in rounds.owner_findings(scope, repo, cx) {
        if !ui_state::has(SEEN_COUNCILS, &council_seen_key(repo, task, round), cx) {
            entries.push(entry(Kind::Council {
                task: task.into(),
                round: round.into(),
                finding: finding.into(),
                count,
            }));
        }
    }
    entries
}

/// Drops marks for `repo` whose round is gone or no longer open or latest for its task.
fn pruned_seen(scope: &ScopeId, repo: &str, rounds: &Rounds, cx: &App) -> Option<Vec<String>> {
    if !rounds.errors.is_empty() {
        return None;
    }
    let mut seen: Vec<String> = ui_state::get(SEEN_COUNCILS, cx)?;
    let open: HashSet<(&str, &str)> = rounds
        .owner_findings(scope, repo, cx)
        .map(|(task, round, _, _)| (task, round))
        .collect();
    let prefix = format!("{repo}\0");
    let before = seen.len();
    seen.retain(|key| {
        let Some(rest) = key.strip_prefix(&prefix) else {
            return true;
        };
        let Some((task, round)) = rest.split_once('\0') else {
            return false;
        };
        open.contains(&(task, round))
            || rounds
                .tasks
                .get(task)
                .and_then(|t| t.rounds.last())
                .is_some_and(|last| last == round)
    });
    (seen.len() != before).then_some(seen)
}

impl Waiting {
    pub fn rounds<'a>(&self, repo: &str, cx: &'a App) -> Option<&'a Rounds> {
        let owner = &self.checkout(repo)?.owner;
        match self.histories.get(owner)?.rounds.known(cx) {
            Known::Is(rounds, _) => Some(rounds),
            Known::Reading | Known::Failed(_) => None,
        }
    }

    pub(super) fn rebuild(&mut self, repo: &str, cx: &mut Context<Self>) {
        let Some((key, owner)) = self
            .repos
            .get(repo)
            .map(|c| (repo.to_owned(), c.owner.clone()))
            .or_else(|| {
                self.repos
                    .iter()
                    .find(|(_, c)| c.path_key == repo)
                    .map(|(k, c)| (k.clone(), c.owner.clone()))
            })
        else {
            return;
        };
        if self.rebuild_checkout(&key, &owner, cx) {
            cx.notify();
        }
    }

    fn rebuild_owner(&mut self, owner: &str, cx: &mut Context<Self>) {
        let repos: Vec<String> = self
            .repos
            .iter()
            .filter(|(_, c)| c.owner == owner)
            .map(|(repo, _)| repo.clone())
            .collect();
        let mut changed = false;
        for repo in repos {
            changed |= self.rebuild_checkout(&repo, owner, cx);
        }
        if changed {
            cx.notify();
        }
    }

    fn rebuild_checkout(&mut self, repo: &str, owner: &str, cx: &mut Context<Self>) -> bool {
        let Some(scope) = self.repos.get(repo).map(|c| c.scope.clone()) else {
            return false;
        };
        let history = self.histories.get(owner).and_then(|h| h.rounds.loaded(cx));
        let (entries, pruned) = match history.map(|r| (r.known(), r.loading())) {
            Some((Known::Is(rounds, None), false)) => (
                build_entries(&scope, repo, rounds, cx),
                pruned_seen(&scope, repo, rounds, cx),
            ),
            Some((Known::Is(rounds, _), _)) => (build_entries(&scope, repo, rounds, cx), None),
            _ => (Vec::new(), None),
        };
        if let Some(seen) = pruned {
            ui_state::set(SEEN_COUNCILS, seen, cx);
        }
        let Some(checkout) = self.repos.get_mut(repo) else {
            return false;
        };
        if entries == checkout.entries {
            return false;
        }
        checkout.entries = entries;
        true
    }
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

type RepoPlaces = BTreeMap<String, (RepoInfo, Vec<Place>)>;

fn collect_owners(
    repos: &mut RepoPlaces,
    cx: &App,
) -> (
    BTreeMap<String, (ScopeId, RepoInfo)>,
    HashMap<String, String>,
) {
    let mut owners = BTreeMap::<String, (ScopeId, RepoInfo)>::new();
    let mut repo_owners = HashMap::<String, String>::new();
    let w = Workspace::get(cx);
    for (repo, (info, places)) in repos.iter_mut() {
        places.sort();
        places.dedup();
        let scope = ScopeId::local(places[0].0.clone());
        let raw = info.worktree_of.as_deref().unwrap_or(repo.as_str());
        let owner = w.path_key_in(&scope, raw).to_owned();
        repo_owners.insert(repo.clone(), owner.clone());
        if info.worktree_of.is_none()
            && let BTreeEntry::Vacant(slot) = owners.entry(owner)
        {
            slot.insert((scope, info.clone()));
        }
    }
    for (repo, (info, places)) in repos.iter() {
        let owner = repo_owners[repo].clone();
        if let BTreeEntry::Vacant(slot) = owners.entry(owner) {
            slot.insert((ScopeId::local(places[0].0.clone()), info.clone()));
        }
    }
    (owners, repo_owners)
}

pub(crate) fn set_checkouts(cx: &mut App, all: Checkouts) {
    let mut repos = RepoPlaces::new();
    for (info, place) in all {
        repos
            .entry(info.path.clone())
            .or_insert_with(|| (info, vec![]))
            .1
            .push(place);
    }
    Waiting::global(cx).update(cx, |index, cx| {
        let (owners, mut repo_owners) = collect_owners(&mut repos, cx);
        let before_repos = index.repos.len();
        index.repos.retain(|repo, _| repos.contains_key(repo));
        let before_histories = index.histories.len();
        index
            .histories
            .retain(|owner, _| owners.contains_key(owner));
        let mut changed =
            before_repos != index.repos.len() || before_histories != index.histories.len();
        for (owner, (scope_id, info)) in owners {
            if let Some(history) = index.histories.get_mut(&owner)
                && history.scope == scope_id
            {
                history.info = info;
                continue;
            }
            let scope = Scope::local(scope_id.workspace.clone());
            let rounds = council::rounds_in(cx, scope, &info.path, false);
            let update = cx.observe(&rounds, {
                let owner = owner.clone();
                move |index, _, cx| {
                    index.rebuild_owner(&owner, cx);
                    cx.notify();
                }
            });
            let rounds = Interest::new(rounds, cx);
            index.histories.insert(
                owner.clone(),
                History {
                    scope: scope_id,
                    info,
                    rounds,
                    _update: update,
                },
            );
            index.rebuild_owner(&owner, cx);
            changed = true;
        }
        for (repo, (info, places)) in repos {
            let owner = repo_owners.remove(&repo).unwrap();
            let scope = index
                .repos
                .get(&repo)
                .filter(|c| places.iter().any(|(ws, _)| ws == &c.scope.workspace))
                .map_or_else(|| ScopeId::local(places[0].0.clone()), |c| c.scope.clone());
            let path_key = Workspace::get(cx).path_key_in(&scope, &repo).to_owned();
            if let Some(checkout) = index.repos.get_mut(&repo) {
                let recheck = checkout.owner != owner
                    || checkout.scope != scope
                    || checkout.path_key != path_key;
                changed |= checkout.places != places || recheck;
                (
                    checkout.scope,
                    checkout.path_key,
                    checkout.info,
                    checkout.places,
                    checkout.owner,
                ) = (scope, path_key, info, places, owner);
                if recheck {
                    index.rebuild(&repo, cx);
                }
                continue;
            }
            index.repos.insert(
                repo.clone(),
                Checkout {
                    scope,
                    path_key,
                    info,
                    places,
                    owner,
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

pub(crate) fn watched_repos(cx: &App) -> impl Iterator<Item = (&ScopeId, &RepoInfo)> {
    Waiting::get(cx)
        .histories
        .values()
        .map(|h| (&h.scope, &h.info))
}

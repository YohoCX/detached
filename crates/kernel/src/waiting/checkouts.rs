use std::collections::btree_map::Entry as BTreeEntry;
use std::collections::{BTreeMap, HashMap};

use detached_core::sessions::{MAIN, Workset};
use detached_core::types::RepoInfo;
use gpui::{App, Context, Subscription};

use super::{Entry, Kind, SEEN_COUNCILS, Waiting, council_seen_key};
use crate::calls::{Scope, ScopeId};
use crate::council::{self, Rounds};
use crate::invalidate::RepoList;
use crate::resource::Interest;
use crate::ui_state;
use crate::workspace::Workspace;

pub(super) type Place = (String, String);
pub(crate) type Checkouts = Vec<(RepoInfo, Place)>;

pub(super) struct Checkout {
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

fn build_entries(repo: &str, rounds: &Rounds, cx: &App) -> Vec<Entry> {
    let entry = |kind| Entry {
        repo: repo.into(),
        kind,
        scope: None,
        worksets: vec![],
    };
    let mut entries = vec![];
    for (task, round, finding, title, review) in rounds.ready_fixes(repo, cx) {
        entries.push(entry(Kind::Fix {
            task: task.into(),
            round: round.into(),
            finding: finding.into(),
            title: title.into(),
            review,
        }));
    }
    for (task, round, count, finding) in rounds.owner_findings(repo, cx) {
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

impl Waiting {
    pub fn rounds<'a>(&self, repo: &str, cx: &'a App) -> Option<&'a Rounds> {
        let owner = &self.repos.get(repo)?.owner;
        let loaded = self.histories.get(owner)?.rounds.loaded(cx)?;
        loaded.value.as_ref().filter(|_| loaded.error.is_none())
    }

    pub(super) fn rebuild(&mut self, repo: &str, cx: &mut Context<Self>) {
        let Some(owner) = self.repos.get(repo).map(|c| c.owner.clone()) else {
            return;
        };
        if self.rebuild_checkout(repo, &owner, cx) {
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

    fn rebuild_checkout(&mut self, repo: &str, owner: &str, cx: &App) -> bool {
        let entries = self
            .histories
            .get(owner)
            .and_then(|h| h.rounds.loaded(cx))
            .filter(|r| r.error.is_none())
            .and_then(|r| r.value.as_ref())
            .map_or_else(Vec::new, |r| build_entries(repo, r, cx));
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

pub(crate) fn set_checkouts(cx: &mut App, all: Checkouts) {
    let mut repos = BTreeMap::<String, (RepoInfo, Vec<Place>)>::new();
    for (info, place) in all {
        repos
            .entry(info.path.clone())
            .or_insert_with(|| (info, vec![]))
            .1
            .push(place);
    }
    Waiting::global(cx).update(cx, |index, cx| {
        let mut owners = BTreeMap::<String, (ScopeId, RepoInfo)>::new();
        let mut repo_owners = HashMap::<String, String>::new();
        {
            let w = Workspace::get(cx);
            for (repo, (info, places)) in &mut repos {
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
            for (repo, (info, places)) in &repos {
                let owner = repo_owners[repo].clone();
                if let BTreeEntry::Vacant(slot) = owners.entry(owner) {
                    let scope = ScopeId::local(places[0].0.clone());
                    slot.insert((scope, info.clone()));
                }
            }
        }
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
            if let Some(checkout) = index.repos.get_mut(&repo) {
                let owner_changed = checkout.owner != owner;
                changed |= checkout.places != places || owner_changed;
                (checkout.info, checkout.places, checkout.owner) = (info, places, owner);
                if owner_changed {
                    index.rebuild(&repo, cx);
                }
                continue;
            }
            index.repos.insert(
                repo.clone(),
                Checkout {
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

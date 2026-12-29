//! The jobs that finish a mission, or every mission of a workspace.

use std::collections::{BTreeSet, HashSet};

use detached_core::sessions::finish::{Job, Record, Target};
use detached_core::sessions::{MAIN, MAIN_NAME, Workset};
use gpui_kit::{App, Entity};
use kernel::calls::ScopeId;
use kernel::session;
use kernel::workset::{Except, blocker};
use kernel::workspace::Workspace;

use super::drafts::{Unseen, doc_id, unsaved};

fn selected(target: &Target, session: &str) -> bool {
    match target {
        Target::Workspace => true,
        Target::Session(id) => id == session,
    }
}

pub(super) fn missions<'a>(scope: &ScopeId, target: &Target, cx: &'a App) -> Vec<&'a Workset> {
    let sets = Workspace::get(cx).sessions_in(scope).iter();
    sets.filter(|set| set.visible() && selected(target, &set.id))
        .collect()
}

pub(super) fn agents(scope: &ScopeId, cx: &App) -> Vec<Entity<session::Session>> {
    let mut seen = HashSet::new();
    kernel::inbox::workers(scope, cx)
        .chain(kernel::chat::all(scope, cx).flat_map(|chat| chat.read(cx).sessions.iter().cloned()))
        .filter(|entity| seen.insert(entity.entity_id()))
        .collect()
}

/// Whether its turn or a command it left in the background goes on.
pub(super) fn at_work(agent: &session::Session) -> bool {
    agent.busy() || !agent.tasks.is_empty()
}

fn drafts(scope: &ScopeId, target: &Target, unseen: &[Unseen], cx: &App) -> Vec<Job> {
    let tabs = unsaved(scope, |id| selected(target, id), cx);
    let tabs = tabs.iter().map(|tab| tab.read(cx));
    let tabs = tabs.map(|tab| Job::Draft {
        session: tab.session.clone().unwrap_or_default(),
        doc: doc_id(&tab.doc),
        title: tab.title(cx).to_string(),
    });
    let unseen = unseen.iter().map(|draft| Job::Draft {
        session: draft.session.clone(),
        doc: doc_id(&draft.doc),
        title: draft.name(),
    });
    tabs.chain(unseen).collect()
}

/// What a finish does not stop itself, by its mission.
pub(super) fn blockers(scope: &ScopeId, target: &Target, cx: &App) -> Vec<String> {
    let sets = missions(scope, target, cx).into_iter();
    sets.filter_map(|set| blocker(scope, set, None, Except::Finish, cx))
        .collect()
}

/// The missions of `target`, and of a whole workspace the place outside them too.
pub(super) fn sessions(scope: &ScopeId, target: &Target, cx: &App) -> Vec<String> {
    let sets = missions(scope, target, cx).into_iter();
    let main = (*target == Target::Workspace).then(|| MAIN.to_owned());
    sets.map(|set| set.id.clone()).chain(main).collect()
}

fn busy(scope: &ScopeId, target: &Target, cx: &App) -> Vec<Job> {
    let job = |entity: Entity<session::Session>| {
        let run = entity.read(cx);
        let id = run.who.workset.as_ref().map_or(MAIN, |(_, id)| id.as_str());
        let here = run.workspace() == scope && selected(target, id);
        (here && at_work(run)).then(|| Job::Agent {
            session: id.to_string(),
            entry: run.entry_id().to_string(),
            name: run.spec.provider.name.to_string(),
        })
    };
    agents(scope, cx).into_iter().filter_map(job).collect()
}

fn processes(scope: &ScopeId, target: &Target, cx: &App) -> Vec<Job> {
    let members = missions(scope, target, cx).into_iter();
    let mut repos: BTreeSet<&str> = members
        .flat_map(|set| set.members.iter().map(|m| m.path.as_str()))
        .collect();
    if *target == Target::Workspace {
        let main = Workspace::get(cx).repos_in(scope).iter();
        repos.extend(main.map(|repo| repo.path.as_str()));
    }
    let all = kernel::proc::all_in(cx, scope);
    let all = all.iter().map(|process| process.read(cx));
    all.filter(|p| p.running() && repos.contains(p.repo.as_str()))
        .map(|p| Job::Process {
            repo: p.repo.clone(),
            name: p.name.clone(),
        })
        .collect()
}

pub(super) fn jobs(scope: &ScopeId, target: &Target, unseen: &[Unseen], cx: &App) -> Vec<Job> {
    let sets = missions(scope, target, cx);
    let archive = sets.iter().map(|set| Job::Archive {
        session: set.id.clone(),
        name: set.name.clone(),
    });
    let tabs: BTreeSet<_> = sessions(scope, target, cx).into_iter().collect();
    drafts(scope, target, unseen, cx)
        .into_iter()
        .chain(busy(scope, target, cx))
        .chain(processes(scope, target, cx))
        .chain(archive)
        .chain(tabs.into_iter().map(|session| Job::Tabs { session }))
        .collect()
}

pub(super) fn label(job: &Job) -> String {
    match job {
        Job::Draft { title, .. } => format!("{title} is not saved"),
        Job::Agent { name, .. } => format!("{name} works"),
        Job::Process { name, .. } => format!("{name} runs"),
        Job::Archive { name, .. } => name.clone(),
        Job::Tabs { .. } => "Its tabs".into(),
    }
}

/// Which mission or repository `job` belongs to when finishing every mission of a workspace.
pub(super) fn owner(
    scope: &ScopeId,
    target: &Target,
    job: &Job,
    jobs: &[Job],
    cx: &App,
) -> Option<String> {
    if *target != Target::Workspace {
        return None;
    }
    let w = Workspace::get(cx);
    let sets = w.sessions_in(scope);
    match job {
        Job::Draft { session, .. } | Job::Agent { session, .. } | Job::Tabs { session } => {
            let archived = jobs.iter().find_map(|j| match j {
                Job::Archive { session: id, name } if id == session => Some(name.as_str()),
                _ => None,
            });
            let name = sets
                .iter()
                .find(|set| set.id == *session)
                .map(|set| set.name.as_str())
                .or(archived)
                .unwrap_or(MAIN_NAME);
            Some(name.to_owned())
        }
        Job::Process { repo, .. } => {
            let set = sets
                .iter()
                .find(|s| s.visible() && s.members.iter().any(|m| m.path == *repo))
                .or_else(|| {
                    let tree = |s: &&Workset| {
                        s.members
                            .iter()
                            .any(|m| m.path == *repo && m.path != m.repo)
                    };
                    sets.iter().find(tree)
                });
            let name = set.map_or_else(
                || w.name_of_in(scope, repo).to_owned(),
                |set| set.name.clone(),
            );
            Some(name)
        }
        Job::Archive { .. } => None,
    }
}

pub(super) fn last_pending(history: &[Record], target: &Target) -> Option<Record> {
    let mut last = history.iter().rev();
    last.find(|r| r.completed.is_none() && &r.target == target)
        .cloned()
}

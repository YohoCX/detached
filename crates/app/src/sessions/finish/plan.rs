//! The jobs that finish a mission, or every mission of a workspace.

use std::collections::{BTreeSet, HashSet};

use detached_core::sessions::finish::{Job, Record, Target};
use detached_core::sessions::{MAIN, Workset};
use gpui_kit::{App, Entity};
use kernel::calls::ScopeId;
use kernel::session::{self, plan_loop::StepState};
use kernel::workspace::Workspace;

use super::drafts::tab_id;
use crate::{dock, util};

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

fn drafts(scope: &ScopeId, target: &Target, cx: &App) -> Vec<Job> {
    let tabs = dock::tabs_in(scope, cx);
    let draft = |tab: &Entity<dock::DocTab>| {
        let tab = tab.read(cx);
        let session = tab.session.as_ref().filter(|id| selected(target, id))?;
        tab.unsaved(cx).then(|| Job::Draft {
            session: session.clone(),
            doc: tab_id(tab),
            title: tab.title(cx).to_string(),
        })
    };
    tabs.iter().filter_map(draft).collect()
}

fn busy(scope: &ScopeId, target: &Target, cx: &App) -> Vec<Job> {
    let job = |entity: Entity<session::Session>| {
        let run = entity.read(cx);
        let id = run.who.workset.as_ref().map_or(MAIN, |(_, id)| id.as_str());
        let leads = session::plan_loop::plans(scope, cx)
            .any(|p| run.id.as_ref() == Some(&p.conductor) && p.state != StepState::Stopping);
        let here = run.workspace() == scope && selected(target, id);
        (here && (run.busy() || leads)).then(|| Job::Agent {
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

pub(super) fn jobs(scope: &ScopeId, target: &Target, cx: &App) -> Vec<Job> {
    let sets = missions(scope, target, cx);
    let archive = sets.iter().map(|set| Job::Archive {
        session: set.id.clone(),
        name: set.name.clone(),
    });
    let main = (*target == Target::Workspace).then(|| MAIN.to_owned());
    let tabs: BTreeSet<_> = sets.iter().map(|s| s.id.clone()).chain(main).collect();
    drafts(scope, target, cx)
        .into_iter()
        .chain(busy(scope, target, cx))
        .chain(processes(scope, target, cx))
        .chain(archive)
        .chain(tabs.into_iter().map(|session| Job::Tabs { session }))
        .collect()
}

/// The steps of plans that still run.
pub(super) fn steps(scope: &ScopeId, target: &Target, cx: &App) -> Vec<String> {
    session::plan_loop::plans(scope, cx)
        .filter(|plan| selected(target, &plan.workset) && plan.state != StepState::Stopping)
        .map(|plan| {
            let item = util::short_text_paths(&plan.step.item, Some(&plan.repo), Some(64));
            format!("Step {} of a plan: {item}", plan.step.index + 1)
        })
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

pub(super) fn last_pending(history: &[Record], target: &Target) -> Option<Record> {
    let mut last = history.iter().rev();
    last.find(|r| r.completed.is_none() && &r.target == target)
        .cloned()
}

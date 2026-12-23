//! How the last runs of the mission's branches stand, for the tabs that show them.

use std::cmp::Reverse;
use std::collections::HashMap;

use detached_core::types::{Pipeline, PipelineStatus};
use gpui_kit::{App, AppContext, Context, Entity, Global, SharedString, Subscription, WeakEntity};
use kernel::calls::ScopeId;
use kernel::forge;
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::workspace::Workspace;
use kit::Tone;

use super::name;

type Stand = (Tone, SharedString);

/// The last run of each repository of the mission.
pub(crate) struct Runs {
    scope: ScopeId,
    latest: HashMap<String, Interest<Vec<Pipeline>>>,
    stand: Option<Stand>,
    _workspace: Subscription,
}

struct Watched(WeakEntity<Runs>);

impl Global for Watched {}

/// Follows the runs for as long as what it returns lives.
pub(crate) fn watch_runs(cx: &mut App) -> Entity<Runs> {
    let runs = cx.new(|cx| {
        let mut this = Runs {
            scope: Workspace::get(cx).scope().id().clone(),
            latest: HashMap::new(),
            stand: None,
            _workspace: Workspace::observe(cx, Runs::follow),
        };
        this.follow(cx);
        this
    });
    cx.set_global(Watched(runs.downgrade()));
    runs
}

/// The worst of them, when one failed or runs, and what each repository's stands at.
pub(crate) fn runs(cx: &App) -> Option<Stand> {
    let runs = cx.try_global::<Watched>()?.0.upgrade()?;
    runs.read(cx).stand.clone()
}

fn rank(status: &PipelineStatus) -> Option<u8> {
    match status {
        PipelineStatus::Failed => Some(0),
        PipelineStatus::Running => Some(1),
        PipelineStatus::Pending => Some(2),
        PipelineStatus::Success => Some(3),
        _ => None,
    }
}

fn words(run: &Pipeline, stale: Option<&str>) -> String {
    let status = name(&run.status);
    match stale {
        Some(why) => format!(
            "Last known pipeline #{}: {status}. Could not refresh: {why}",
            run.id
        ),
        None => format!("Pipeline #{}: {status}", run.id),
    }
}

impl Runs {
    fn follow(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let has_upstream = |path: &str| {
            let status = Repo::get(cx, path).and_then(Repo::status);
            status.is_some_and(|s| s.upstream.is_some())
        };
        let repos: Vec<_> = (w.session_repos().iter())
            .filter(|r| has_upstream(&r.path))
            .map(|r| r.path.clone())
            .collect();
        if self.scope != *scope.id() {
            self.scope = scope.id().clone();
            self.latest.clear();
        }
        self.latest.retain(|repo, _| repos.contains(repo));
        for repo in repos {
            self.latest.entry(repo).or_insert_with_key(|repo| {
                let list = forge::pipelines(cx, scope.clone(), repo, None, false);
                Interest::observe_view(list, false, Self::look, cx)
            });
        }
        self.look(cx);
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let stand = self.worst(cx);
        if self.stand != stand {
            self.stand = stand;
            cx.refresh_windows();
        }
    }

    fn worst(&self, cx: &App) -> Option<Stand> {
        let w = Workspace::get(cx);
        let several = w.session_repos().len() > 1;
        let mut lines = Vec::new();
        for repo in w.session_repos() {
            let Some(list) = self.latest.get(&repo.path).map(|list| list.read(cx)) else {
                continue;
            };
            let Some(run) = list.value.as_ref().and_then(|runs| runs.first()) else {
                continue;
            };
            let words = words(run, list.error.as_deref());
            let line = match several {
                true => format!("{}: {words}", repo.name),
                false => words,
            };
            lines.extend(rank(&run.status).map(|rank| (rank, Reverse(run.created), line)));
        }
        lines.sort();
        let tone = match lines.first()?.0 {
            0 => Tone::Bad,
            1 | 2 => Tone::Runs,
            _ => return None,
        };
        let lines: Vec<_> = lines.into_iter().map(|(.., line)| line).collect();
        Some((tone, lines.join("\n").into()))
    }
}

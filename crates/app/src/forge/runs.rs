//! How the last runs of the mission's branches stand, for the tabs that show them.

use std::collections::HashMap;

use detached_core::types::{MergeRequest, MrState, Pipeline, PipelineStatus};
use gpui_kit::{App, AppContext, Context, Entity, SharedString, Subscription, WeakEntity};
use kernel::calls::ScopeId;
use kernel::forge;
use kernel::own::{owned, set_own};
use kernel::resource::Interest;
use kernel::workspace::Workspace;
use kit::Tone;

use super::chip::branch_key;
use super::name;

type Stand = (Tone, SharedString);

struct Branch {
    key: String,
    mr: Interest<Option<MergeRequest>>,
    /// The runs of its open merge request, by its number, or its own when it has none.
    runs: Option<(Option<u64>, Interest<Vec<Pipeline>>)>,
}

/// The last runs of each repository of the mission.
pub(crate) struct Runs {
    scope: ScopeId,
    branches: HashMap<String, Branch>,
    stand: Option<Stand>,
    _workspace: Subscription,
}

/// Follows the runs for as long as what it returns lives.
pub(crate) fn watch_runs(cx: &mut App) -> Entity<Runs> {
    let runs = cx.new(|cx| {
        let mut this = Runs {
            scope: Workspace::get(cx).scope().id().clone(),
            branches: HashMap::new(),
            stand: None,
            _workspace: Workspace::observe(cx, Runs::follow),
        };
        this.follow(cx);
        this
    });
    set_own(runs.downgrade(), cx);
    runs
}

/// The worst of them, when one failed or runs, and what each repository's stands at.
pub(crate) fn runs(cx: &App) -> Option<Stand> {
    let runs = owned::<WeakEntity<Runs>>(cx)?.upgrade()?;
    runs.read(cx).stand.clone()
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
        let repos: HashMap<_, _> = (w.session_repos().iter())
            .filter_map(|r| Some((r.path.clone(), branch_key(&r.path, cx)?)))
            .collect();
        if self.scope != *scope.id() {
            self.scope = scope.id().clone();
            self.branches.clear();
        }
        self.branches
            .retain(|repo, b| repos.get(repo) == Some(&b.key));
        for (repo, key) in &repos {
            let branch = self.branches.entry(repo.clone()).or_insert_with(|| {
                let mr = forge::current_mr(cx, scope.clone(), repo, key);
                Branch {
                    key: key.clone(),
                    mr: Interest::observe_view(mr, false, Self::follow, cx),
                    runs: None,
                }
            });
            let Some(mr) = branch.mr.loaded(cx) else {
                continue;
            };
            if mr.value.is_none() && mr.error.is_none() {
                continue;
            }
            let mut open = mr.value.iter().flatten();
            let open = open.find(|mr| mr.state == MrState::Open);
            let of = open.map(|mr| mr.number);
            if branch.runs.as_ref().is_none_or(|(n, _)| *n != of) {
                let list = forge::pipelines(cx, scope.clone(), repo, of, false);
                branch.runs = Some((of, Interest::observe_view(list, false, Self::look, cx)));
            }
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
            let runs = self.branches.get(&repo.path).and_then(|b| b.runs.as_ref());
            let Some(list) = runs.map(|(_, list)| list.read(cx)) else {
                continue;
            };
            let runs = list.value.as_deref().unwrap_or_default();
            let Some(run) = forge::worst(&forge::last_runs(runs)) else {
                continue;
            };
            let words = words(run, list.error.as_deref());
            let line = match several {
                true => format!("{}: {words}", repo.name),
                false => words,
            };
            lines.push((run, line));
        }
        lines.sort_by_key(|(run, _)| forge::urgency(run));
        let tone = match &lines.first()?.0.status {
            PipelineStatus::Failed => Tone::Bad,
            PipelineStatus::Running | PipelineStatus::Pending => Tone::Runs,
            PipelineStatus::Cancelled | PipelineStatus::Manual => Tone::Waits,
            PipelineStatus::Success | PipelineStatus::Skipped => return None,
        };
        let lines: Vec<_> = lines.into_iter().map(|(_, line)| line).collect();
        Some((tone, lines.join("\n").into()))
    }
}

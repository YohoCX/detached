use std::cmp::Reverse;
use std::time::Duration;

use detached_core::said::{Hold, Setup};
use detached_core::types::{MergeRequest, MrFilter, Pipeline, PipelineStatus, Project, Stage};
use gpui::{App, Entity};
use serde::{Deserialize, Serialize};

use crate::calls::{ForgeRead, ForgeView, MrDetail, PipelineHosts, Scope, ScopeId};
use crate::resource::{self, On, Policy, Resource, When};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Listed {
    Mrs(Vec<MergeRequest>),
    Setup(Setup),
}

const FRESH: Duration = Duration::from_secs(30);

pub const MRS: Policy<Listed> = Policy {
    fresh_for: Some(FRESH),
    poll: Some((
        Duration::from_secs(60),
        |l| !matches!(l, Some(Listed::Mrs(mrs)) if mrs.is_empty()),
    )),
};

pub const PIPELINES: Policy<Vec<Pipeline>> = Policy {
    fresh_for: Some(FRESH),
    poll: Some((Duration::from_secs(5), |l| {
        l.is_some_and(|l| l.iter().any(|p| active(&p.status)))
    })),
};

pub const MR: Policy<Option<MergeRequest>> = Policy {
    fresh_for: Some(FRESH),
    poll: Some((Duration::from_secs(5 * 60), |_| true)),
};

pub const MR_DETAIL: Policy<MrDetail> = Policy {
    fresh_for: Some(FRESH),
    poll: Some((Duration::from_secs(5), |detail| {
        detail.is_some_and(|detail| {
            matches!(
                detail.mr.blocking,
                Some(Hold::Checking(_) | Hold::PipelineRuns(_))
            ) || detail.mr.pipeline.as_ref().is_some_and(active)
        })
    })),
};

pub fn active(s: &PipelineStatus) -> bool {
    matches!(s, PipelineStatus::Pending | PipelineStatus::Running)
}

/// The runs a branch stands by: the newest of each workflow at the newest commit.
pub fn last_runs(runs: &[Pipeline]) -> Vec<&Pipeline> {
    let newest = runs.iter().max_by_key(|p| (p.created, p.id));
    let mut last: Vec<&Pipeline> = Vec::new();
    for run in runs
        .iter()
        .filter(|p| Some(&p.sha) == newest.map(|n| &n.sha))
    {
        let same =
            |p: &&mut &Pipeline| p.workflow_id == run.workflow_id && p.project == run.project;
        match last.iter_mut().find(same) {
            Some(old) if (run.created, run.id) > (old.created, old.id) => *old = run,
            Some(_) => {}
            None => last.push(run),
        }
    }
    last
}

/// Orders runs by what a person has to know first: one that failed, then one that still runs.
pub fn urgency(run: &Pipeline) -> impl Ord + use<> {
    let rank = match run.status {
        PipelineStatus::Failed => 0,
        PipelineStatus::Running => 1,
        PipelineStatus::Pending => 2,
        PipelineStatus::Cancelled => 3,
        PipelineStatus::Manual => 4,
        PipelineStatus::Success => 5,
        PipelineStatus::Skipped => 6,
    };
    (rank, Reverse(run.created))
}

/// The run that says how these stand together.
pub fn worst<'a>(runs: &[&'a Pipeline]) -> Option<&'a Pipeline> {
    runs.iter().copied().min_by_key(|run| urgency(run))
}

pub fn mrs(cx: &mut App, scope: Scope, repo: &str, filter: MrFilter) -> Entity<Resource<Listed>> {
    let key = format!("mrs\0{repo}\0{filter:?}");
    let on = vec![On::MrRemote(repo.into()), On::Mrs(repo.into())];
    let repo = repo.to_string();
    resource::named(cx, scope, key, MRS, on, move |scope, cx| {
        scope.forge_read(
            cx,
            repo.clone(),
            ForgeRead::Mrs(filter.clone()),
            |view| match view {
                ForgeView::Mrs(list) => Some(list),
                _ => None,
            },
        )
    })
}

pub fn current_mr(
    cx: &mut App,
    scope: Scope,
    repo: &str,
    branch: &str,
) -> Entity<Resource<Option<MergeRequest>>> {
    let key = format!("mr\0{repo}\0{branch}");
    let on = vec![
        On::MrRemote(repo.into()),
        On::Fetched(repo.into()),
        On::Mrs(repo.into()),
    ];
    let repo = repo.to_string();
    resource::named_for_view(cx, scope, key, MR, on, move |scope, cx| {
        scope.forge_read(cx, repo.clone(), ForgeRead::CurrentMr, |view| match view {
            ForgeView::CurrentMr(mr) => Some(mr),
            _ => None,
        })
    })
}

pub fn mr(cx: &mut App, scope: Scope, repo: &str, number: u64) -> Entity<Resource<MrDetail>> {
    let key = format!("mr-detail\0{repo}\0{number}");
    let on = vec![On::MrRemote(repo.into()), On::Mrs(repo.into())];
    let repo = repo.to_string();
    resource::named_for_view(cx, scope, key, MR_DETAIL, on, move |scope, cx| {
        scope.forge_read(cx, repo.clone(), ForgeRead::Mr(number), |view| match view {
            ForgeView::Mr(detail) => Some(detail),
            _ => None,
        })
    })
}

pub fn loaded_mrs(cx: &App, scope: &crate::calls::ScopeId, repo: &str) -> Vec<MergeRequest> {
    let mut out = Vec::new();
    for filter in [
        MrFilter::Open,
        MrFilter::Mine,
        MrFilter::ReviewRequested,
        MrFilter::Assigned,
        MrFilter::All,
    ] {
        let key = format!("mrs\0{repo}\0{filter:?}");
        if let Some(res) = resource::find_named::<Listed>(cx, scope, &key)
            && let Some(Listed::Mrs(list)) = &res.read(cx).value
        {
            for mr in list {
                if !out.iter().any(|m: &MergeRequest| m.number == mr.number) {
                    out.push(mr.clone());
                }
            }
        }
    }
    if let Some(st) = crate::repo::Repo::get_in(cx, scope, repo).and_then(crate::repo::Repo::status)
        && let Some(branch) = &st.branch
    {
        // Views key current_mr by "{branch}\0{upstream}"; direct callers may key by "{branch}".
        let mut keys = Vec::with_capacity(2);
        if let Some(upstream) = &st.upstream {
            keys.push(format!("mr\0{repo}\0{branch}\0{upstream}"));
        }
        keys.push(format!("mr\0{repo}\0{branch}"));
        for key in keys {
            if let Some(res) = resource::find_named::<Option<MergeRequest>>(cx, scope, &key)
                && let Some(Some(mr)) = &res.read(cx).value
                && !out.iter().any(|m| m.number == mr.number)
            {
                out.push(mr.clone());
            }
        }
    }
    out
}

pub fn loaded_pipelines_in(
    cx: &App,
    scope: &ScopeId,
    repo: &str,
    mr: Option<u64>,
) -> Option<Entity<Resource<Vec<Pipeline>>>> {
    resource::find_named(cx, scope, &format!("pipelines\0{repo}\0{mr:?}\0false"))
}

pub fn pipelines(
    cx: &mut App,
    scope: Scope,
    repo: &str,
    mr: Option<u64>,
    all: bool,
    branch: Option<String>,
) -> Entity<Resource<Vec<Pipeline>>> {
    let branch = mr.is_none().then_some(branch).flatten();
    let all = mr.is_none() && (all || branch.is_some());
    let key = match &branch {
        Some(branch) => format!("pipelines\0{repo}\0branch\0{branch}"),
        None => format!("pipelines\0{repo}\0{mr:?}\0{all}"),
    };
    let mut on = vec![On::MrRemote(repo.into()), On::Pipelines(repo.into())];
    if mr.is_none() && !all {
        on.push(On::Head(repo.into()));
    }
    let repo = repo.to_string();
    let load = move |scope: &Scope, cx: &App| {
        scope.forge_read(
            cx,
            repo.clone(),
            ForgeRead::Pipelines {
                mr,
                all,
                branch: branch.clone(),
            },
            |view| match view {
                ForgeView::Pipelines(list) => Some(list),
                _ => None,
            },
        )
    };
    if mr.is_none() && !all {
        resource::named(cx, scope, key, PIPELINES, on, load)
    } else {
        resource::named_for_view(cx, scope, key, PIPELINES, on, load)
    }
}

pub fn pipeline_hosts(cx: &mut App, scope: Scope, repo: &str) -> Entity<Resource<PipelineHosts>> {
    let key = format!("pipeline-hosts\0{repo}");
    let on = vec![On::MrRemote(repo.into())];
    let repo = repo.to_string();
    let policy = Policy {
        fresh_for: Some(FRESH),
        poll: None,
    };
    resource::named_for_view(cx, scope, key, policy, on, move |scope, cx| {
        scope.forge_read(
            cx,
            repo.clone(),
            ForgeRead::PipelineHosts,
            |view| match view {
                ForgeView::PipelineHosts(hosts) => Some(hosts),
                _ => None,
            },
        )
    })
}

pub fn default_branch(cx: &mut App, scope: Scope, repo: &str) -> Entity<Resource<Option<String>>> {
    let key = format!("default-branch\0{repo}");
    let on = vec![On::MrRemote(repo.into())];
    let repo = repo.to_string();
    let policy = Policy {
        fresh_for: Some(FRESH),
        poll: None,
    };
    resource::named_for_view(cx, scope, key, policy, on, move |scope, cx| {
        scope.forge_read(
            cx,
            repo.clone(),
            ForgeRead::DefaultBranch,
            |view| match view {
                ForgeView::DefaultBranch(branch) => Some(branch),
                _ => None,
            },
        )
    })
}

fn jobs_key(repo: &str, project: &Project, pipeline: u64) -> String {
    format!(
        "pipeline-jobs\0{repo}\0{}\0{}\0{pipeline}",
        project.host, project.path
    )
}

pub fn loaded_jobs(
    cx: &App,
    scope: &ScopeId,
    repo: &str,
    project: &Project,
    pipeline: u64,
) -> Option<Entity<Resource<Vec<Stage>>>> {
    resource::find_named(cx, scope, &jobs_key(repo, project, pipeline))
}

pub fn jobs(
    cx: &mut App,
    scope: Scope,
    repo: &str,
    project: &Project,
    pipeline: u64,
    active: bool,
) -> Entity<Resource<Vec<Stage>>> {
    let key = jobs_key(repo, project, pipeline);
    let (repo, project) = (repo.to_string(), project.clone());
    let poll = active.then_some((Duration::from_secs(5), (|_| true) as When<Vec<Stage>>));
    let policy = Policy {
        fresh_for: None,
        poll,
    };
    let res = resource::named_for_view(cx, scope, key, policy, vec![], move |scope, cx| {
        scope.pipeline_jobs(cx, repo.clone(), project.clone(), pipeline)
    });
    res.update(cx, |r, cx| r.set_poll(poll, cx));
    res
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::resource::Interest;

    #[gpui::test]
    fn per_item_forge_resources_evict_when_their_interest_drops(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let scope = cx.read(|cx| crate::workspace::Workspace::get(cx).scope().clone());
        let repo = "/tmp/fake-repo";

        let mr = cx.update(|cx| current_mr(cx, scope.clone(), repo, "feat"));
        let mr_weak = mr.downgrade();
        let mr_held = cx.update(|cx| Interest::new(mr, cx));
        drop(mr_held);
        cx.update(|_| {});
        assert!(mr_weak.upgrade().is_none());

        let mr_pipe = cx.update(|cx| pipelines(cx, scope.clone(), repo, Some(7), false, None));
        let mr_pipe_weak = mr_pipe.downgrade();
        let mr_pipe_held = cx.update(|cx| Interest::new(mr_pipe, cx));
        drop(mr_pipe_held);
        cx.update(|_| {});
        assert!(mr_pipe_weak.upgrade().is_none());

        let all_pipe = cx.update(|cx| pipelines(cx, scope.clone(), repo, None, true, None));
        let all_pipe_weak = all_pipe.downgrade();
        let all_pipe_held = cx.update(|cx| Interest::new(all_pipe, cx));
        drop(all_pipe_held);
        cx.update(|_| {});
        assert!(all_pipe_weak.upgrade().is_none());

        let named_pipe =
            cx.update(|cx| pipelines(cx, scope.clone(), repo, None, false, Some("main".into())));
        let named_pipe_weak = named_pipe.downgrade();
        let named_pipe_held = cx.update(|cx| Interest::new(named_pipe, cx));
        drop(named_pipe_held);
        cx.update(|_| {});
        assert!(named_pipe_weak.upgrade().is_none());

        // Active-branch pipelines stay retained so `loaded_pipelines_in` can read them without an active view.
        let branch_pipe = cx.update(|cx| pipelines(cx, scope.clone(), repo, None, false, None));
        let branch_held = cx.update(|cx| Interest::new(branch_pipe, cx));
        drop(branch_held);
        cx.update(|_| {});
        assert!(cx.read(|cx| loaded_pipelines_in(cx, scope.id(), repo, None).is_some()));
    }

    #[test]
    fn urgency_ranks_cancelled_and_manual_above_success_and_skipped_below() {
        use PipelineStatus::*;
        let run = |status| Pipeline {
            id: 1,
            workflow_id: None,
            project: Project {
                host: "forge.test".into(),
                path: "team/api".into(),
            },
            status,
            ref_: "topic".into(),
            sha: "new".into(),
            source: "push".into(),
            created: 1,
            started: None,
            finished: None,
            web_url: String::new(),
            cancellable: false,
            retryable: false,
        };
        let order = [
            Failed, Running, Pending, Cancelled, Manual, Success, Skipped,
        ];
        for pair in order.windows(2) {
            assert!(
                urgency(&run(pair[0].clone())) < urgency(&run(pair[1].clone())),
                "{:?} should outrank {:?}",
                pair[0],
                pair[1]
            );
        }
        let (passed, cancelled, manual, skipped) =
            (run(Success), run(Cancelled), run(Manual), run(Skipped));
        assert_eq!(
            worst(&[&passed, &cancelled]).map(|p| &p.status),
            Some(&Cancelled)
        );
        assert_eq!(worst(&[&passed, &manual]).map(|p| &p.status), Some(&Manual));
        assert_eq!(
            worst(&[&passed, &skipped]).map(|p| &p.status),
            Some(&Success)
        );
    }
}

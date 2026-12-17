//! What the forge views share: a repo's MRs, its branch's MR and its pipelines.

use std::time::Duration;

use detached_core::types::{
    ForgeHosts, MergeRequest, MrFilter, Pipeline, PipelineStatus, Project, Stage,
};
use gpui::{App, Entity};
use serde::{Deserialize, Serialize};

use crate::calls::{ForgeRead, ForgeView, MrDetail, PipelineHosts, Scope};
use crate::resource::{self, On, Policy, Resource};
use crate::workspace::Workspace;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Listed {
    Mrs(Vec<MergeRequest>),
    Setup(String),
}

const FRESH: Duration = Duration::from_secs(30);

pub const MRS: Policy<Listed> = Policy {
    fresh_for: Some(FRESH),
    poll: Some((Duration::from_secs(60), |_| true)),
};

pub const PIPELINES: Policy<Vec<Pipeline>> = Policy {
    fresh_for: Some(FRESH),
    poll: Some((Duration::from_secs(5), |l| {
        l.is_some_and(|l| l.iter().any(|p| active(&p.status)))
    })),
};

pub const MR: Policy<Option<MergeRequest>> = Policy {
    fresh_for: Some(FRESH),
    poll: None,
};

pub fn active(s: &PipelineStatus) -> bool {
    matches!(s, PipelineStatus::Pending | PipelineStatus::Running)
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
    resource::named(cx, scope, key, MR, on, move |scope, cx| {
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
    let policy = Policy {
        fresh_for: None,
        poll: None,
    };
    resource::named_for_view(cx, scope, key, policy, on, move |scope, cx| {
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

pub fn loaded_pipelines(cx: &App, repo: &str) -> Option<Entity<Resource<Vec<Pipeline>>>> {
    resource::find_named(
        cx,
        Workspace::get(cx).scope().id(),
        &format!("pipelines\0{repo}\0None\0false"),
    )
}

pub fn pipelines(
    cx: &mut App,
    scope: Scope,
    repo: &str,
    mr: Option<u64>,
    all: bool,
) -> Entity<Resource<Vec<Pipeline>>> {
    let all = mr.is_none() && all;
    let key = format!("pipelines\0{repo}\0{mr:?}\0{all}");
    let on = vec![
        On::Head(repo.into()),
        On::MrRemote(repo.into()),
        On::Pipelines(repo.into()),
    ];
    let repo = repo.to_string();
    resource::named(cx, scope, key, PIPELINES, on, move |scope, cx| {
        scope.forge_read(
            cx,
            repo.clone(),
            ForgeRead::Pipelines { mr, all },
            |view| match view {
                ForgeView::Pipelines(list) => Some(list),
                _ => None,
            },
        )
    })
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

pub fn jobs(
    cx: &mut App,
    scope: Scope,
    repo: &str,
    project: &Project,
    pipeline: u64,
) -> Entity<Resource<Vec<Stage>>> {
    let key = format!(
        "pipeline-jobs\0{repo}\0{}\0{}\0{pipeline}",
        project.host, project.path
    );
    let (repo, project) = (repo.to_string(), project.clone());
    let policy = Policy {
        fresh_for: None,
        poll: None,
    };
    resource::named_for_view(cx, scope, key, policy, vec![], move |scope, cx| {
        scope.pipeline_jobs(cx, repo.clone(), project.clone(), pipeline)
    })
}

/// Why MRs cannot load for a repo; None when they can.
pub fn setup_problem(h: &ForgeHosts) -> Option<String> {
    let Some(remote) = &h.mr_remote else {
        return Some("Choose the remote that holds the merge requests in Settings.".into());
    };
    let Some(host) = h.hosts.iter().find(|x| x.remotes.contains(remote)) else {
        return Some(format!("Remote {remote} is not on a forge."));
    };
    match (&host.account_id, host.ambiguous) {
        (Some(_), _) => None,
        (None, true) => Some(format!(
            "Several accounts fit {}; choose one in Settings.",
            host.host
        )),
        (None, false) => Some(format!(
            "No account for {}; add one in Settings.",
            host.host
        )),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use detached_core::api;
    use detached_core::git::testutil::Sandbox;
    use detached_core::types::{AccountInput, HostAccount, MrAction, Provider};
    use detached_forge_fake::{
        Forge, Job, Kind, Mr, MrState, Pipeline as FakePipeline, Project, Seed, Status,
    };
    use gpui::TestAppContext;
    use serde_json::json;

    use super::*;
    use crate::calls::ForgeEdit;
    use crate::remote::{LinkState, Remote};
    use crate::resource::Interest;
    use crate::workspace::Workspace;
    use crate::{invalidate, wait_until};

    /// A resource under `policy` whose loads count up and return `value`'s current one, failing on
    /// None.
    fn counted<T: Clone + Send + 'static>(
        cx: &mut TestAppContext,
        policy: Policy<T>,
        value: &Arc<Mutex<Option<T>>>,
    ) -> (Interest<T>, Arc<Mutex<usize>>) {
        let n = Arc::new(Mutex::new(0));
        let (loads, value) = (n.clone(), value.clone());
        let r = cx.update(|cx| {
            resource::get(cx, "counted".into(), || {
                Resource::new(policy, move |_| {
                    let (n, value) = (loads.clone(), value.clone());
                    move || {
                        *n.lock().unwrap() += 1;
                        let value = value.lock().unwrap().clone();
                        value.ok_or(detached_core::error::Error::Other("down".into()))
                    }
                })
            })
        });
        let held = cx.update(|cx| Interest::new(r, cx));
        settle(cx, &held);
        (held, n)
    }

    fn settle<T: Send + 'static>(cx: &mut TestAppContext, held: &Interest<T>) {
        wait_until(cx, |cx| !held.read(cx).loading());
    }

    /// The loads `secs` on the clock start.
    fn tick<T: Send + 'static>(
        cx: &mut TestAppContext,
        held: &Interest<T>,
        n: &Arc<Mutex<usize>>,
        secs: u64,
    ) -> usize {
        let before = *n.lock().unwrap();
        cx.executor().advance_clock(Duration::from_secs(secs));
        settle(cx, held);
        *n.lock().unwrap() - before
    }

    fn pipeline(status: &str) -> Vec<Pipeline> {
        let p = json!({
            "id": 1, "project": { "host": "h", "path": "g/a" }, "status": status, "ref": "main",
            "sha": "abc", "source": "push", "created": 0, "started": null, "finished": null,
            "webUrl": "", "cancellable": false, "retryable": false,
        });
        vec![serde_json::from_value(p).unwrap()]
    }

    #[gpui::test]
    fn a_pipeline_polls_every_5_s_only_while_it_runs_held_and_shown(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let value = Arc::new(Mutex::new(Some(pipeline("running"))));
        let (held, n) = counted(cx, PIPELINES, &value);
        assert_eq!(tick(cx, &held, &n, 4), 0);
        assert_eq!(tick(cx, &held, &n, 1), 1);
        cx.update(|cx| invalidate::set_visible(cx, false));
        assert_eq!(tick(cx, &held, &n, 5), 0, "the window is hidden");
        cx.update(|cx| invalidate::set_visible(cx, true));
        *value.lock().unwrap() = Some(pipeline("success"));
        assert_eq!(tick(cx, &held, &n, 5), 1);
        assert_eq!(tick(cx, &held, &n, 5), 0, "it no longer runs");
        assert_eq!(tick(cx, &held, &n, 5), 0);
        *value.lock().unwrap() = Some(pipeline("pending"));
        cx.update(|cx| held.refresh(cx));
        settle(cx, &held);
        assert_eq!(tick(cx, &held, &n, 5), 1, "pending polls too");
        assert_eq!(*n.lock().unwrap(), 5);
    }

    #[gpui::test]
    fn the_mr_list_polls_every_60_s(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let value = Arc::new(Mutex::new(Some(Listed::Mrs(vec![]))));
        let (held, n) = counted(cx, MRS, &value);
        assert_eq!(tick(cx, &held, &n, 59), 0);
        assert_eq!(tick(cx, &held, &n, 1), 1);
        assert_eq!(tick(cx, &held, &n, 60), 1);
    }

    #[gpui::test]
    fn the_mr_list_polls_after_a_failed_first_load(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let value = Arc::new(Mutex::new(None));
        let (held, n) = counted(cx, MRS, &value);
        assert!(cx.read(|cx| held.read(cx).error.is_some()));
        *value.lock().unwrap() = Some(Listed::Mrs(vec![]));
        assert_eq!(tick(cx, &held, &n, 60), 1);
        assert!(cx.read(|cx| held.read(cx).value.is_some()));
    }

    #[gpui::test]
    fn pipelines_that_failed_to_load_do_not_poll(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let (held, n) = counted(cx, PIPELINES, &Arc::new(Mutex::new(None)));
        assert_eq!(tick(cx, &held, &n, 5), 0);
    }

    #[gpui::test]
    fn forge_reads_match_on_loopback_and_fetch_refreshes_the_branch_mr(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let forge = Forge::start().unwrap();
        let repo = sb.path("repos/app");
        std::fs::create_dir_all(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        sb.commit(&repo, "f", "x\n", "initial");
        let origin = format!("{}/group/app.git", forge.gitlab());
        sb.git(&repo, &["remote", "add", "origin", &origin]);
        sb.git(
            &repo,
            &["update-ref", "refs/remotes/origin/feature", "HEAD"],
        );
        sb.git(
            &repo,
            &["switch", "-c", "feature", "--track", "origin/feature"],
        );
        let sha = sb.git(&repo, &["rev-parse", "HEAD"]);
        let mr = Mr {
            number: 1,
            title: "Add feature".into(),
            description: String::new(),
            author: "tester".into(),
            state: MrState::Open,
            draft: false,
            source_branch: "feature".into(),
            target_branch: "main".into(),
            base_sha: sha.clone(),
            head_sha: sha.clone(),
            source: None,
        };
        let mut seed = Seed {
            user: "tester".into(),
            projects: vec![Project {
                forge: Kind::Gitlab,
                path: "group/app".into(),
                default_branch: "main".into(),
                mrs: vec![mr],
                pipelines: vec![FakePipeline {
                    id: 20,
                    r#ref: "feature".into(),
                    sha,
                    status: Status::Success,
                    jobs: vec![Job {
                        id: 21,
                        name: "build".into(),
                        stage: "test".into(),
                        status: Status::Running,
                        log: "one λ\n".into(),
                    }],
                    source: None,
                }],
                issues: vec![],
                git: None,
            }],
        };
        forge.reset(seed.clone());
        let account = AccountInput {
            id: None,
            provider: Provider::GitlabSelfHosted,
            base_url: forge.gitlab(),
            username: "tester".into(),
            label: "GitLab".into(),
            token: Some("gitlab-token".into()),
        };
        api::save_account(&sb.state, account).unwrap();
        let path = repo.to_str().unwrap();
        api::mr_action(
            &sb.state,
            path,
            1,
            &MrAction::Comment {
                body: "Review note".into(),
            },
        )
        .unwrap();
        let Sandbox { dir: _dir, state } = sb;
        let folder = repo.parent().unwrap().display().to_string();
        state.add_folder(None, folder).unwrap();
        cx.update(|cx| crate::init(Arc::new(state), cx));
        wait_until(cx, |cx| Workspace::get(cx).current().is_some());
        let mrs = cx.update(|cx| {
            let current = Workspace::get(cx).current().unwrap().to_string();
            let scope = Workspace::get(cx).scope().clone();
            Interest::new(super::mrs(cx, scope, &current, MrFilter::Open), cx)
        });
        settle(cx, &mrs);
        cx.read(|cx| match &mrs.read(cx).value {
            Some(Listed::Mrs(l)) => assert_eq!(l.iter().map(|m| m.number).collect::<Vec<_>>(), [1]),
            Some(Listed::Setup(s)) => panic!("{s}"),
            None => panic!("{:?}", mrs.read(cx).error),
        });
        let chip = cx.update(|cx| {
            let scope = Workspace::get(cx).scope().clone();
            Interest::new(current_mr(cx, scope, path, "feature"), cx)
        });
        settle(cx, &chip);
        assert_eq!(
            cx.read(|cx| chip.read(cx).value.as_ref()?.as_ref().map(|mr| mr.number)),
            Some(1)
        );
        let mut client = cx.new_app();
        let _client = crate::boot(&mut client);
        let local = cx.read(|cx| Workspace::get(cx).scope().clone());
        let remote = cx.read(|host| {
            client.update(|cx| {
                Remote::loopback("home".into(), local.id().workspace.clone(), host, cx)
            })
        });
        wait_until(&mut client, |cx| {
            remote.read(cx).state() == &LinkState::Online
        });
        let scope = client.read(|cx| remote.read(cx).scope().clone());
        let read = |cx: &mut TestAppContext, scope: &Scope, cursor| {
            let (list, detail, pipes) = cx.update(|cx| {
                (
                    Interest::new(super::mrs(cx, scope.clone(), path, MrFilter::Open), cx),
                    Interest::new(super::mr(cx, scope.clone(), path, 1), cx),
                    Interest::new(
                        super::pipelines(cx, scope.clone(), path, Some(1), false),
                        cx,
                    ),
                )
            });
            settle(cx, &list);
            settle(cx, &detail);
            settle(cx, &pipes);
            let (list, mr, threads, pipeline) = cx.read(|cx| {
                let detail = detail.read(cx).value.as_ref().unwrap();
                (
                    list.read(cx).value.clone().unwrap(),
                    detail.mr.clone(),
                    detail.threads.clone(),
                    pipes.read(cx).value.as_ref().unwrap()[0].clone(),
                )
            });
            let jobs = cx.update(|cx| {
                Interest::new(
                    super::jobs(cx, scope.clone(), path, &pipeline.project, pipeline.id),
                    cx,
                )
            });
            settle(cx, &jobs);
            let stages = cx.read(|cx| jobs.read(cx).value.clone().unwrap());
            let log =
                cx.read(|cx| scope.job_log(cx, path.into(), pipeline.project.clone(), 21, cursor));
            let chunk = cx.foreground_executor().block_test(log).unwrap();
            (list, mr, threads, pipeline, stages, chunk)
        };
        let home = read(cx, &local, 0);
        let mirror = read(&mut client, &scope, 0);
        assert_eq!(home, mirror);
        assert_eq!(home.2[0].notes[0].body, "Review note");
        assert_eq!(
            (home.5.text.as_str(), home.5.next, home.5.complete),
            ("one λ\n", 7, false)
        );
        forge.append(
            Kind::Gitlab,
            "group/app",
            21,
            "two\n",
            Some(Status::Success),
        );
        let next = read(&mut client, &scope, mirror.5.next).5;
        assert_eq!(
            (next.text.as_str(), next.next, next.complete),
            ("two\n", 11, true)
        );

        let review = |project| {
            let edit = ForgeEdit::Review {
                project,
                number: 1,
                action: MrAction::Approve {
                    head_sha: home.1.head_sha.clone(),
                },
            };
            let done = client.read(|cx| scope.edit_forge(cx, path.into(), edit));
            client.foreground_executor().block_test(done)
        };
        let project = home.1.target_project.clone();
        let stale = detached_core::types::Project {
            path: "group/old".into(),
            ..project.clone()
        };
        let approved = || {
            forge
                .writes()
                .iter()
                .any(|w| w.path.ends_with("/merge_requests/1/approve"))
        };
        assert!(
            review(stale)
                .unwrap_err()
                .to_string()
                .contains("project changed")
        );
        assert!(!approved());
        review(project).unwrap();
        assert!(approved());
        wait_until(cx, |cx| {
            chip.read(cx)
                .value
                .as_ref()
                .and_then(Option::as_ref)
                .is_some_and(|mr| mr.approved)
        });

        seed.projects[0].mrs.clear();
        forge.reset(seed);
        cx.update(|cx| {
            let scope = Workspace::get(cx).local_id().clone();
            invalidate::fetched(cx, &scope, path);
        });
        settle(cx, &chip);
        assert!(cx.read(|cx| matches!(chip.read(cx).value, Some(None))));
    }

    #[gpui::test]
    fn mr_comparison_fetches_missing_objects_on_the_host(cx: &mut TestAppContext) {
        let _client = crate::boot(cx);
        let sb = Sandbox::new();
        let forge = Forge::start().unwrap();
        let checkout = sb.clone_pair("host").canonicalize().unwrap();
        let seed = sb.path("seed");
        let base = sb.git(&checkout, &["rev-parse", "HEAD"]);
        let head = sb.commit(&seed, "review.txt", "review\n", "Review change");
        sb.git(
            &seed,
            &["push", "-q", "origin", "HEAD:refs/merge-requests/1/head"],
        );
        let bare = sb.path("origin.git");
        sb.git(&bare, &["update-server-info"]);
        sb.git(
            &checkout,
            &[
                "remote",
                "set-url",
                "origin",
                &format!("{}/group/app.git", forge.gitlab()),
            ],
        );
        let refs = sb.git(&checkout, &["for-each-ref"]);
        forge.reset(Seed {
            user: "tester".into(),
            projects: vec![Project {
                forge: Kind::Gitlab,
                path: "group/app".into(),
                default_branch: "main".into(),
                mrs: vec![Mr {
                    number: 1,
                    title: "Review change".into(),
                    description: String::new(),
                    author: "tester".into(),
                    state: MrState::Open,
                    draft: false,
                    source_branch: "review".into(),
                    target_branch: "main".into(),
                    base_sha: base.clone(),
                    head_sha: head.clone(),
                    source: None,
                }],
                pipelines: vec![],
                issues: vec![],
                git: Some(bare.display().to_string()),
            }],
        });
        api::save_account(
            &sb.state,
            AccountInput {
                id: None,
                provider: Provider::GitlabSelfHosted,
                base_url: forge.gitlab(),
                username: "tester".into(),
                label: "GitLab".into(),
                token: Some("gitlab-token".into()),
            },
        )
        .unwrap();
        let path = checkout.display().to_string();
        let mr = api::get_mr(&sb.state, &path, 1).unwrap();
        assert!(api::merge_base(&sb.state, &path, &base, &head).is_err());
        let (workspace, _) = api::add_folder_in(&sb.state, None, path.clone()).unwrap();
        let Sandbox { dir: _host, state } = sb;
        let core = Arc::new(state);
        let host = cx.new_app();
        host.update(|cx| crate::init(core.clone(), cx));
        let remote =
            host.read(|host| cx.update(|cx| Remote::loopback("home".into(), workspace, host, cx)));
        wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let scope = cx.read(|cx| remote.read(cx).scope().clone());
        let compare = |fetch| {
            let task = cx.read(|cx| scope.mr_comparison(cx, path.clone(), mr.clone(), fetch));
            cx.foreground_executor().block_test(task)
        };
        assert!(compare(false).is_err());
        let (diff, _) = compare(true).unwrap();
        assert_eq!((diff.base, diff.head), (base, head));
        assert_eq!(diff.files[0].path, "review.txt");
        let fetched = std::fs::read_to_string(checkout.join(".git/FETCH_HEAD")).unwrap();
        assert_eq!(
            fetched.split_whitespace().next(),
            Some(mr.head_sha.as_str())
        );
        let after = detached_core::git::runner::out(
            &core.env(),
            &checkout,
            &["for-each-ref"],
            detached_core::git::runner::Kind::Read,
        )
        .unwrap();
        assert_eq!(after.trim(), refs);
    }

    #[test]
    fn names_what_is_missing_to_load_mrs() {
        let h = |account: Option<&str>, ambiguous, remote: Option<&str>| ForgeHosts {
            mr_remote: remote.map(String::from),
            hosts: vec![HostAccount {
                host: "h".into(),
                remotes: vec!["origin".into()],
                account_id: account.map(String::from),
                ambiguous,
            }],
        };
        let says = |h: ForgeHosts| setup_problem(&h).unwrap_or_default();
        assert_eq!(setup_problem(&h(Some("a"), false, Some("origin"))), None);
        assert!(says(h(None, false, Some("origin"))).starts_with("No account for h"));
        assert!(says(h(None, true, Some("origin"))).starts_with("Several accounts fit h"));
        assert!(says(h(Some("a"), false, None)).starts_with("Choose the remote"));
        assert_eq!(
            says(h(Some("a"), false, Some("up"))),
            "Remote up is not on a forge."
        );
    }

    #[gpui::test]
    fn loaded_mrs_reads_current_mr_and_all_filters(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let forge = Forge::start().unwrap();
        let dir = sb.path("repos/app");
        std::fs::create_dir_all(&dir).unwrap();
        sb.git(&dir, &["init", "-q"]);
        sb.commit(&dir, "f", "x\n", "initial");
        let sha = sb.git(&dir, &["rev-parse", "HEAD"]);
        sb.git(
            &dir,
            &[
                "remote",
                "add",
                "origin",
                &format!("{}/group/app.git", forge.gitlab()),
            ],
        );
        sb.git(
            &dir,
            &["update-ref", "refs/remotes/origin/DET-101-login", "HEAD"],
        );
        sb.git(
            &dir,
            &[
                "switch",
                "-c",
                "DET-101-login",
                "--track",
                "origin/DET-101-login",
            ],
        );
        forge.reset(Seed {
            user: "tester".into(),
            projects: vec![Project {
                forge: Kind::Gitlab,
                path: "group/app".into(),
                default_branch: "main".into(),
                mrs: vec![
                    Mr {
                        number: 1,
                        title: "DET-101 Login".into(),
                        description: String::new(),
                        author: "tester".into(),
                        state: MrState::Open,
                        draft: false,
                        source_branch: "DET-101-login".into(),
                        target_branch: "main".into(),
                        base_sha: sha.clone(),
                        head_sha: sha.clone(),
                        source: None,
                    },
                    Mr {
                        number: 2,
                        title: "DET-102 Search".into(),
                        description: String::new(),
                        author: "tester".into(),
                        state: MrState::Open,
                        draft: false,
                        source_branch: "DET-102-search".into(),
                        target_branch: "main".into(),
                        base_sha: sha.clone(),
                        head_sha: sha,
                        source: None,
                    },
                ],
                pipelines: vec![],
                issues: vec![],
                git: None,
            }],
        });
        api::save_account(
            &sb.state,
            AccountInput {
                id: None,
                provider: Provider::GitlabSelfHosted,
                base_url: forge.gitlab(),
                username: "tester".into(),
                label: "GitLab".into(),
                token: Some("gitlab-token".into()),
            },
        )
        .unwrap();
        let Sandbox { dir: _dir, state } = sb;
        let folder = dir.parent().unwrap().display().to_string();
        state.add_folder(None, folder).unwrap();
        cx.update(|cx| crate::init(Arc::new(state), cx));
        wait_until(cx, |cx| Workspace::get(cx).current().is_some());
        let (path, scope) = cx.read(|cx| {
            let w = Workspace::get(cx);
            (w.current().unwrap().to_string(), w.scope().clone())
        });
        wait_until(cx, |cx| {
            crate::repo::Repo::get_in(cx, scope.id(), &path)
                .and_then(crate::repo::Repo::status)
                .and_then(|s| s.branch.as_deref())
                == Some("DET-101-login")
        });

        let cur = cx.update(|cx| {
            Interest::new(
                super::current_mr(cx, scope.clone(), &path, "DET-101-login"),
                cx,
            )
        });
        settle(cx, &cur);
        let nums: Vec<u64> = cx.read(|cx| {
            super::loaded_mrs(cx, scope.id(), &path)
                .into_iter()
                .map(|m| m.number)
                .collect()
        });
        assert_eq!(nums, vec![1]);

        let mine =
            cx.update(|cx| Interest::new(super::mrs(cx, scope.clone(), &path, MrFilter::Mine), cx));
        settle(cx, &mine);
        let mut nums: Vec<u64> = cx.read(|cx| {
            super::loaded_mrs(cx, scope.id(), &path)
                .into_iter()
                .map(|m| m.number)
                .collect()
        });
        nums.sort();
        assert_eq!(nums, vec![1, 2]);
    }
}

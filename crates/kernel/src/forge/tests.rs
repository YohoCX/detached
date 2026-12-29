use std::sync::{Arc, Mutex};
use std::time::Duration;

use detached_core::api;
use detached_core::git::testutil::Sandbox;
use detached_core::types::{
    self, AccountInput, HostAccount, MrAction, MrFilter, Pipeline, PipelineStatus, Provider,
};
use detached_forge_fake::{
    Forge, Job, Kind, Mr, MrState, Pipeline as FakePipeline, Project, Seed, Status,
};
use gpui::TestAppContext;
use serde_json::json;

use super::*;
use crate::calls::{ForgeEdit, Scope};
use crate::remote::{LinkState, Remote};
use crate::resource::{self, Interest, Policy, Resource};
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
fn a_pipeline_polls_every_5_s_while_it_runs_and_every_minute_after(cx: &mut TestAppContext) {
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
    *value.lock().unwrap() = Some(pipeline("pending"));
    assert_eq!(tick(cx, &held, &n, 50), 0);
    // The minute is over at the first tick or the second.
    assert!(tick(cx, &held, &n, 10) > 0, "another may have begun");
    assert_eq!(tick(cx, &held, &n, 5), 1, "pending polls too");
}

#[gpui::test]
fn an_empty_mr_list_polls_every_5_minutes(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let value = Arc::new(Mutex::new(Some(Listed::Mrs(vec![]))));
    let (held, n) = counted(cx, MRS, &value);
    assert_eq!(tick(cx, &held, &n, 299), 0);
    assert_eq!(tick(cx, &held, &n, 1), 1);
}

#[gpui::test]
fn the_mr_of_a_branch_polls_every_5_minutes(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let (held, n) = counted(cx, MR, &Arc::new(Mutex::new(Some(None))));
    assert_eq!(tick(cx, &held, &n, 299), 0);
    assert_eq!(tick(cx, &held, &n, 1), 1);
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
fn pipelines_that_failed_to_load_are_read_again_after_a_minute(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let (held, n) = counted(cx, PIPELINES, &Arc::new(Mutex::new(None)));
    assert_eq!(tick(cx, &held, &n, 55), 0);
    assert_eq!(tick(cx, &held, &n, 5), 1);
}

#[gpui::test]
fn a_silent_forge_holds_four_requests_and_local_reads_go_on(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let forge = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/gitlab", forge.local_addr().unwrap());
    let repo = sb.path("app");
    std::fs::create_dir(&repo).unwrap();
    sb.git(&repo, &["init", "-q"]);
    let origin = format!("{url}/group/app.git");
    sb.git(&repo, &["remote", "add", "origin", &origin]);
    let account = AccountInput {
        id: None,
        provider: Provider::GitlabSelfHosted,
        base_url: url,
        username: "tester".into(),
        label: "GitLab".into(),
        token: Some("gitlab-token".into()),
    };
    api::save_account(&sb.state, account).unwrap();
    let path = repo.display().to_string();
    let Sandbox { dir: _dir, state } = sb;
    state.add_folder(None, path.clone()).unwrap();
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| !invalidate::rescanning(cx));
    let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
    let numbers = 1..=2 * crate::blocking::THREADS as u64;
    let agent = crate::host::Identity::owner();
    let queries: Vec<_> = numbers
        .clone()
        .map(|n| format!("{{ repo(path: {path:?}) {{ mr(number: {n}) {{ title }} }} }}"))
        .map(|q| cx.update(|cx| crate::host::query(cx, &agent, &q)))
        .collect();
    forge.set_nonblocking(true).unwrap();
    let asked = std::cell::RefCell::new(vec![]);
    wait_until(cx, |_| {
        asked.borrow_mut().extend(forge.accept());
        asked.borrow().len() == 4
    });
    let mrs: Vec<_> = numbers
        .map(|n| cx.update(|cx| Interest::new(super::mr(cx, scope.clone(), &path, n), cx)))
        .collect();
    let status = cx.update(|cx| scope.status(cx, path.clone()));
    cx.foreground_executor().block_test(status).unwrap();
    assert!(forge.accept().is_err(), "a fifth request");
    drop((asked, forge));
    for mr in &mrs {
        settle(cx, mr);
        assert!(cx.read(|cx| mr.read(cx).error.is_some()));
    }
    for query in queries {
        let said = cx.foreground_executor().block_test(query).unwrap();
        assert!(said["errors"].is_array(), "{said}");
    }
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
                    downstream: false,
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
        client.update(|cx| Remote::loopback("home".into(), local.id().workspace.clone(), host, cx))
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
                    super::pipelines(cx, scope.clone(), path, Some(1), false, None),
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
                super::jobs(
                    cx,
                    scope.clone(),
                    path,
                    &pipeline.project,
                    pipeline.id,
                    active(&pipeline.status),
                ),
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
            fits: None,
        }],
    };
    let says = |h: ForgeHosts| setup_problem(&h).unwrap();
    let alone = ForgeHosts {
        mr_remote: None,
        hosts: vec![],
    };
    assert!(matches!(says(alone), Setup::NoRemote(_)));
    assert_eq!(setup_problem(&h(Some("a"), false, Some("origin"))), None);
    let none = says(h(None, false, Some("origin")));
    assert!(matches!(none, Setup::NoAccount(_)));
    assert_eq!(&*none, "No account for h; add one in Settings.");
    assert!(says(h(None, true, Some("origin"))).starts_with("Several accounts fit h"));
    assert!(says(h(Some("a"), false, None)).starts_with("Choose the remote"));
    assert_eq!(
        &*says(h(Some("a"), false, Some("up"))),
        "Remote up is not on GitLab or GitHub."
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

#[test]
fn open_mr_rechecks_branch_and_push_state_and_allows_fork_same_branch() {
    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let repo = sb.path("repos/app");
    std::fs::create_dir_all(&repo).unwrap();
    sb.git(&repo, &["init", "-q", "-b", "main"]);
    sb.commit(&repo, "f", "x\n", "initial");
    sb.git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            &format!("{}/group/app.git", forge.gitlab()),
        ],
    );
    sb.git(
        &repo,
        &[
            "remote",
            "add",
            "fork",
            &format!("{}/fork/app.git", forge.gitlab()),
        ],
    );
    sb.git(
        &repo,
        &["update-ref", "refs/remotes/origin/feature", "HEAD"],
    );
    sb.git(
        &repo,
        &["switch", "-c", "feature", "--track", "origin/feature"],
    );
    forge.reset(Seed {
        user: "tester".into(),
        projects: vec![
            Project {
                forge: Kind::Gitlab,
                path: "group/app".into(),
                default_branch: "main".into(),
                mrs: vec![],
                pipelines: vec![],
                issues: vec![],
                git: None,
            },
            Project {
                forge: Kind::Gitlab,
                path: "fork/app".into(),
                default_branch: "main".into(),
                mrs: vec![],
                pipelines: vec![],
                issues: vec![],
                git: None,
            },
        ],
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

    let path = repo.display().to_string();
    let open_act = |title: &str, target: Option<&str>| ForgeAct {
        op: ForgeOp::OpenMr,
        repo: None,
        mr: None,
        issue: None,
        thread: None,
        pipeline: None,
        job: None,
        title: Some(title.into()),
        description: None,
        target: target.map(String::from),
        draft: None,
        body: None,
        ref_: None,
        workflow: None,
        variables: None,
    };

    // Unpushed commit added while waiting for confirmation is rejected on execute.
    let prep = prepare_act(&sb.state, &path, "app", &open_act("Feat", None)).unwrap();
    sb.commit(&repo, "g", "y\n", "unpushed");
    let err = run_prepared(&sb.state, &path, prep, &mut None).unwrap_err();
    assert!(err.contains("unpushed"), "{err}");
    assert!(forge.writes().is_empty());

    // Switching to another pushed branch while waiting is rejected on execute.
    sb.git(
        &repo,
        &["update-ref", "refs/remotes/origin/feature", "HEAD"],
    );
    let prep = prepare_act(&sb.state, &path, "app", &open_act("Feat", None)).unwrap();
    sb.git(&repo, &["update-ref", "refs/remotes/origin/other", "HEAD"]);
    sb.git(&repo, &["switch", "-c", "other", "--track", "origin/other"]);
    let err = run_prepared(&sb.state, &path, prep, &mut None).unwrap_err();
    assert!(err.contains("changed"), "{err}");
    assert!(forge.writes().is_empty());

    // Fork MR with the same branch name as target (`fork/app:main` -> `group/app:main`) is allowed.
    sb.git(&repo, &["update-ref", "refs/remotes/fork/main", "HEAD"]);
    sb.git(&repo, &["switch", "-C", "main", "--track", "fork/main"]);
    assert!(
        prepare_act(
            &sb.state,
            &path,
            "app",
            &open_act("From fork", Some("main"))
        )
        .is_ok()
    );

    // What was asked for one project does not go to another that the remote names by then.
    let comment = ForgeAct {
        op: ForgeOp::Comment,
        mr: Some(1),
        body: Some("Looks right".into()),
        ..open_act("", None)
    };
    let prep = prepare_act(&sb.state, &path, "app", &comment).unwrap();
    let other = format!("{}/fork/app.git", forge.gitlab());
    sb.git(&repo, &["remote", "set-url", "origin", &other]);
    let err = run_prepared(&sb.state, &path, prep, &mut None).unwrap_err();
    assert!(err.contains("project changed"), "{err}");
    assert!(forge.writes().is_empty());
}

#[test]
fn a_branch_stands_by_the_newest_run_of_each_workflow_at_its_newest_commit() {
    use PipelineStatus::*;
    let run = |id: u64, sha: &str, workflow, status| Pipeline {
        id,
        workflow_id: Some(workflow),
        project: types::Project {
            host: "forge.test".into(),
            path: "team/api".into(),
        },
        status,
        ref_: "topic".into(),
        sha: sha.into(),
        source: "push".into(),
        created: id as i64,
        started: None,
        finished: None,
        web_url: String::new(),
        cancellable: false,
        retryable: false,
    };
    let stands = |runs: &[Pipeline]| {
        let last = last_runs(runs);
        let ids: Vec<_> = last.iter().map(|r| r.id).collect();
        (ids, worst(&last).map(|r| r.id))
    };
    let mut runs = vec![
        run(9, "new", 1, Success),
        run(8, "new", 2, Running),
        run(7, "new", 1, Failed),
        run(5, "old", 3, Failed),
    ];
    assert_eq!(stands(&runs), (vec![9, 8], Some(8)));
    runs[1].status = Failed;
    assert_eq!(stands(&runs), (vec![9, 8], Some(8)));
    runs[1].status = Skipped;
    assert_eq!(stands(&runs), (vec![9, 8], Some(9)));
    assert_eq!(stands(&[]), (vec![], None));
}

fn mr_detail(blocking: Option<&str>, pipeline: Option<&str>) -> crate::calls::MrDetail {
    serde_json::from_value(json!({
        "mr": {
            "provider": "gitlab", "number": 1, "title": "MR", "description": "", "state": "open",
            "draft": false, "author": "tester",
            "sourceProject": { "host": "h", "path": "g/a" }, "sourceBranch": "feature",
            "targetProject": { "host": "h", "path": "g/a" }, "targetBranch": "main",
            "baseSha": "aaa", "headSha": "bbb",
            "labels": [], "reviewers": [], "approvedBy": [], "approved": false,
            "blocking": blocking, "mergeMethods": [], "canDeleteSourceBranch": false,
            "autoMerge": false, "pipeline": pipeline, "webUrl": "", "projectUrl": "", "updated": 0,
        },
        "threads": [],
    }))
    .unwrap()
}

#[gpui::test]
fn mr_detail_polls_every_5_s_while_running_and_every_minute_when_idle(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let value = Arc::new(Mutex::new(Some(mr_detail(Some("checking"), None))));
    let (held, n) = counted(cx, MR_DETAIL, &value);
    assert_eq!(tick(cx, &held, &n, 4), 0);
    assert_eq!(tick(cx, &held, &n, 1), 1, "checking polls every 5 s");
    cx.update(|cx| invalidate::set_visible(cx, false));
    assert_eq!(tick(cx, &held, &n, 5), 0, "the window is hidden");
    cx.update(|cx| invalidate::set_visible(cx, true));
    *value.lock().unwrap() = Some(mr_detail(None, Some("running")));
    assert_eq!(tick(cx, &held, &n, 5), 1);
    assert_eq!(
        tick(cx, &held, &n, 5),
        1,
        "running pipeline polls every 5 s"
    );
    *value.lock().unwrap() = Some(mr_detail(Some("ci still running"), None));
    assert_eq!(tick(cx, &held, &n, 5), 1);
    assert_eq!(tick(cx, &held, &n, 5), 1, "pipeline hold polls every 5 s");
    *value.lock().unwrap() = Some(mr_detail(None, Some("success")));
    assert_eq!(tick(cx, &held, &n, 5), 1);
    assert_eq!(tick(cx, &held, &n, 5), 0, "idle MR stops fast polling");
    assert_eq!(tick(cx, &held, &n, 50), 0);
    // The minute is over at the first tick or the second.
    assert!(
        tick(cx, &held, &n, 10) > 0,
        "idle MR still polls every minute"
    );
}

#[gpui::test]
fn pipeline_jobs_poll_only_while_active_and_held(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let repo = sb.path("repos/app");
    std::fs::create_dir_all(&repo).unwrap();
    sb.git(&repo, &["init", "-q"]);
    sb.commit(&repo, "f", "x\n", "initial");
    let origin = format!("{}/group/app.git", forge.gitlab());
    sb.git(&repo, &["remote", "add", "origin", &origin]);
    let sha = sb.git(&repo, &["rev-parse", "HEAD"]);
    let mut seed = Seed {
        user: "tester".into(),
        projects: vec![Project {
            forge: Kind::Gitlab,
            path: "group/app".into(),
            default_branch: "main".into(),
            mrs: vec![],
            pipelines: vec![FakePipeline {
                id: 20,
                r#ref: "main".into(),
                sha,
                status: Status::Running,
                jobs: vec![Job {
                    id: 21,
                    name: "build".into(),
                    stage: "test".into(),
                    status: Status::Running,
                    log: String::new(),
                    downstream: false,
                }],
                source: None,
            }],
            issues: vec![],
            git: None,
        }],
    };
    forge.reset(seed.clone());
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
    let path = repo.to_str().unwrap().to_owned();
    let folder = repo.parent().unwrap().display().to_string();
    let Sandbox { dir: _dir, state } = sb;
    state.add_folder(None, folder).unwrap();
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| Workspace::get(cx).current().is_some());
    let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
    let project = types::Project {
        host: forge
            .gitlab()
            .trim_start_matches("http://")
            .split('/')
            .next()
            .unwrap()
            .into(),
        path: "group/app".into(),
    };
    let asks = || {
        forge
            .requests()
            .into_iter()
            .filter(|r| r.path.ends_with("/pipelines/20/jobs"))
            .count()
    };

    let res = cx.update(|cx| super::jobs(cx, scope.clone(), &path, &project, 20, true));
    let mut held = cx.update(|cx| Interest::new(res.clone(), cx));
    settle(cx, &held);
    cx.run_until_parked();
    assert_eq!(asks(), 1);
    assert_eq!(
        cx.read(|cx| held.read(cx).value.as_ref().unwrap()[0].jobs[0]
            .status
            .clone()),
        PipelineStatus::Running
    );

    seed.projects[0].pipelines[0].jobs[0].status = Status::Success;
    forge.reset(seed.clone());
    cx.executor().advance_clock(Duration::from_secs(4));
    cx.run_until_parked();
    settle(cx, &held);
    assert_eq!(asks(), 0);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    settle(cx, &held);
    assert_eq!(asks(), 1);
    assert_eq!(
        cx.read(|cx| held.read(cx).value.as_ref().unwrap()[0].jobs[0]
            .status
            .clone()),
        PipelineStatus::Success
    );

    // Stopping the run cancels polling even past the 60 s idle interval.
    cx.update(|cx| {
        super::jobs(cx, scope.clone(), &path, &project, 20, false);
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(65));
    cx.run_until_parked();
    settle(cx, &held);
    assert_eq!(asks(), 1);

    // Re-activating resumes polling; pausing the interest stops it.
    cx.update(|cx| {
        super::jobs(cx, scope.clone(), &path, &project, 20, true);
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(5));
    cx.run_until_parked();
    settle(cx, &held);
    assert_eq!(asks(), 2);
    cx.update(|cx| held.hold(false, cx));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(15));
    cx.run_until_parked();
    settle(cx, &held);
    assert_eq!(asks(), 2);

    drop((held, res));
    cx.update(|_| {});
    assert!(cx.read(|cx| super::loaded_jobs(cx, scope.id(), &path, &project, 20).is_none()));
}

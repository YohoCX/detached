use std::env::consts::EXE_SUFFIX;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use detached_core::api;
use detached_core::backend::Mode;
use detached_core::git::testutil::Sandbox;
use detached_core::plugins::{self, Plugin, Scope as PluginScope};
use detached_core::types::{AccountInput, MergeRequest, MrFilter, MrState, Provider};
use detached_forge_fake::{Forge, Job, Kind, Pipeline as FakePipeline, Project, Seed, Status};
use gpui::TestAppContext;
use serde_json::{Value, json};

use super::*;
use crate::activity::{Activity, Level, ToastAction};
use crate::calls::{ForgeView, ScopeId};
use crate::forge::Listed;
use crate::inbox::{self, CAP, Messages, Wake};
use crate::invalidate;
use crate::resource::{Interest, On};
use crate::workspace::Workspace;
use crate::{forge, wait_until};

fn setup_fake_hook(sb: &Sandbox) {
    let bin = sb.path("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::copy(
        detached_core::testutil::fake_hook(),
        bin.join(format!("fake-hook{EXE_SUFFIX}")),
    )
    .unwrap();
    sb.state.env.write().unwrap().path = bin.display().to_string();
}

fn install_ready(sb: &Sandbox, id: &str, toml: &str, extra: &[(&str, &str)]) -> Plugin {
    let src = sb.path(&format!("src/{id}"));
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("plugin.toml"), toml).unwrap();
    for (name, body) in extra {
        fs::write(src.join(name), body).unwrap();
    }
    let installed = plugins::install(&sb.state, &src, &PluginScope::Global).unwrap();
    plugins::set_on(&sb.state, &installed, true).unwrap();
    plugins::accept(&sb.state, &installed).unwrap();
    plugins::active(&sb.state, None, id).unwrap()
}

#[gpui::test]
fn pipeline_failure_fires_once_with_payload_routes_notice_and_inbox_and_logs(
    cx: &mut TestAppContext,
) {
    let sb = Sandbox::new();
    setup_fake_hook(&sb);
    let forge = Forge::start().unwrap();
    let repo = sb.path("repos/app");
    fs::create_dir_all(&repo).unwrap();
    sb.git(&repo, &["init", "-q", "-b", "main"]);
    sb.commit(&repo, "f", "x\n", "initial");
    let origin = format!("{}/group/app.git", forge.gitlab());
    sb.git(&repo, &["remote", "add", "origin", &origin]);
    let sha = sb.git(&repo, &["rev-parse", "HEAD"]);
    forge.reset(Seed {
        user: "tester".into(),
        projects: vec![Project {
            forge: Kind::Gitlab,
            path: "group/app".into(),
            default_branch: "main".into(),
            mrs: vec![],
            pipelines: vec![FakePipeline {
                id: 42,
                r#ref: "main".into(),
                sha: sha.clone(),
                status: Status::Failed,
                jobs: vec![Job {
                    id: 99,
                    name: "cargo-test".into(),
                    stage: "test".into(),
                    status: Status::Failed,
                    log: "running 1 test\nthread 'pty::closes' panicked at src/pty.rs:10\n".into(),
                }],
                source: None,
            }],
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

    let reply = json!({
        "notice": {
            "level": "warn",
            "title": "Posted red CI #42",
            "body": "cargo-test failed",
            "url": "https://slack.example/ci/42"
        },
        "inbox": {
            "session": "sess-1",
            "text": "Pipeline #42 failed on main"
        }
    });
    let events_file = sb.path("ci-events.jsonl");
    let _plugin = install_ready(
        &sb,
        "ci-alert",
        &format!(
            r#"detached = 2
id = "ci-alert"
name = "CI Alert"

[[hooks]]
id = "red-ci"
on = ["pipeline.failed"]
branches = ["main", "release/*"]
run = ["fake-hook", "record", {:?}, "{{plugin_dir}}/reply.json"]
"#,
            events_file.display().to_string()
        ),
        &[("reply.json", &reply.to_string())],
    );

    let Sandbox { dir: _dir, state } = sb;
    let folder = repo.parent().unwrap().display().to_string();
    state.add_folder(None, folder).unwrap();
    let state = Arc::new(state);
    cx.update(|cx| crate::init(state.clone(), cx));
    wait_until(cx, |cx| Workspace::get(cx).current().is_some());

    let held = cx.update(|cx| {
        let current = Workspace::get(cx).current().unwrap().to_string();
        let scope = Workspace::get(cx).scope().clone();
        Interest::new(forge::pipelines(cx, scope, &current, None, false), cx)
    });
    wait_until(cx, |cx| {
        events_file.exists()
            && !Activity::global(cx).read(cx).notices.is_empty()
            && !Messages::get(cx).inbox("sess-1").is_empty()
            && !plugins::read_log(&state, &PluginScope::Global, "ci-alert")
                .unwrap_or_default()
                .is_empty()
    });

    let lines: Vec<String> = fs::read_to_string(&events_file)
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    assert_eq!(lines.len(), 1);
    let ev: Value = serde_json::from_str(&lines[0]).unwrap();
    assert_eq!(ev["event"], "pipeline.failed");
    assert_eq!(ev["repoName"], "app");
    assert_eq!(ev["branch"], "main");
    assert_eq!(ev["sha"], sha);
    assert_eq!(ev["pipeline"]["id"], 42);
    assert_eq!(ev["pipeline"]["failedJobs"][0]["name"], "cargo-test");
    assert_eq!(ev["pipeline"]["failedJobs"][0]["stage"], "test");
    assert!(
        ev["pipeline"]["failedJobs"][0]["logTail"]
            .as_str()
            .unwrap()
            .contains("panicked at")
    );

    cx.read(|cx| {
        let notices = &Activity::global(cx).read(cx).notices;
        let n = notices
            .iter()
            .find(|n| n.title == "Posted red CI #42")
            .unwrap();
        assert_eq!(n.level, Level::Warn);
        assert_eq!(n.body.as_deref(), Some("cargo-test failed"));
        assert_eq!(
            n.action,
            Some((
                "Open".into(),
                ToastAction::Url("https://slack.example/ci/42".into())
            ))
        );
        let msgs = Messages::get(cx).inbox("sess-1");
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].from, "plugin:ci-alert");
        assert_eq!(msgs[0].text, "Pipeline #42 failed on main");
    });

    let log_lines = plugins::read_log(&state, &PluginScope::Global, "ci-alert").unwrap();
    assert_eq!(log_lines.len(), 1);
    assert!(
        log_lines[0].contains("pipeline.failed")
            && log_lines[0].contains("red-ci")
            && log_lines[0].contains("exit 0"),
        "{:?}",
        log_lines[0]
    );

    // A second refresh seeing the same failed pipeline must not fire the hook again.
    cx.update(|cx| held.refresh(cx));
    wait_until(cx, |cx| !held.read(cx).loading());

    // Trigger a sentinel pipeline failure so any duplicate #42 hook task would have run too.
    forge.reset(Seed {
        user: "tester".into(),
        projects: vec![Project {
            forge: Kind::Gitlab,
            path: "group/app".into(),
            default_branch: "main".into(),
            mrs: vec![],
            pipelines: vec![FakePipeline {
                id: 43,
                r#ref: "main".into(),
                sha: sha.clone(),
                status: Status::Failed,
                jobs: vec![],
                source: None,
            }],
            issues: vec![],
            git: None,
        }],
    });
    cx.update(|cx| held.refresh(cx));
    wait_until(cx, |_| {
        plugins::read_log(&state, &PluginScope::Global, "ci-alert")
            .unwrap_or_default()
            .len()
            >= 2
    });
    let ids: Vec<u64> = fs::read_to_string(&events_file)
        .unwrap()
        .lines()
        .map(|l| {
            serde_json::from_str::<Value>(l).unwrap()["pipeline"]["id"]
                .as_u64()
                .unwrap()
        })
        .collect();
    assert_eq!(ids, vec![42, 43]);
}

fn fake_mr(number: u64, branch: &str, state: MrState) -> MergeRequest {
    let project = detached_core::types::Project {
        host: "gitlab.example".into(),
        path: "group/app".into(),
    };
    MergeRequest {
        provider: Provider::GitlabSelfHosted,
        number,
        title: format!("MR #{number}"),
        description: String::new(),
        state,
        draft: false,
        author: "alice".into(),
        source_project: project.clone(),
        source_branch: branch.into(),
        target_project: project,
        target_branch: "main".into(),
        base_sha: "0000".into(),
        start_sha: String::new(),
        head_sha: format!("sha-{number}"),
        labels: vec![],
        reviewers: vec![],
        approved_by: vec![],
        approved: false,
        approvals_required: None,
        has_conflicts: false,
        blocking: None,
        merge_methods: vec![],
        can_delete_source_branch: true,
        auto_merge: false,
        pipeline: None,
        web_url: format!("https://gitlab.example/group/app/-/merge_requests/{number}"),
        project_url: "https://gitlab.example/group/app".into(),
        updated: 0,
    }
}

#[gpui::test]
fn mr_filters_gate_opened_and_direct_merge_uses_seen_mr(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    setup_fake_hook(&sb);
    let repo = sb.path("repos/app");
    fs::create_dir_all(&repo).unwrap();
    sb.git(&repo, &["init", "-q", "-b", "main"]);
    sb.commit(&repo, "f", "x\n", "initial");
    let events_file = sb.path("mr-events.jsonl");
    let _plugin = install_ready(
        &sb,
        "mr-hook",
        &format!(
            r#"detached = 2
id = "mr-hook"
name = "MR Hook"

[[hooks]]
id = "opened"
on = ["mr.opened"]
run = ["fake-hook", "record", {0:?}, ""]

[[hooks]]
id = "release-merged"
on = ["mr.merged"]
branches = ["release/*"]
run = ["fake-hook", "record", {0:?}, ""]

[[hooks]]
id = "sentinel"
on = ["branch.created"]
run = ["fake-hook", "record", {0:?}, ""]
"#,
            events_file.display().to_string()
        ),
        &[],
    );
    let Sandbox { dir: _dir, state } = sb;
    let folder = repo.parent().unwrap().display().to_string();
    state.add_folder(None, folder).unwrap();
    let state = Arc::new(state);
    cx.update(|cx| crate::init(state.clone(), cx));
    wait_until(cx, |cx| Workspace::get(cx).current().is_some());

    let (ws, repo_str) = cx.read(|cx| {
        let w = Workspace::get(cx);
        (
            w.local_id().workspace.clone(),
            w.current().unwrap().to_string(),
        )
    });
    let mr10 = fake_mr(10, "feat/a", MrState::Open);
    let mr11 = fake_mr(11, "release/1.0", MrState::Open);
    let mr12 = fake_mr(12, "feat/b", MrState::Open);
    let mr13 = fake_mr(13, "feat/c", MrState::Open);
    let mr14 = fake_mr(14, "feat/d", MrState::Open);
    let mr15 = fake_mr(15, "feat/e", MrState::Open);
    let mr4 = fake_mr(4, "feat/old-page2", MrState::Open);
    let mr5 = fake_mr(5, "feat/old-branch", MrState::Open);
    let mr11_merged = fake_mr(11, "release/1.0", MrState::Merged);

    cx.update(|cx| {
        // Mine does not prime Open/All or fire mr.opened.
        observe_forge(
            &ws,
            &repo_str,
            Some(&MrFilter::Mine),
            &ForgeView::Mrs(Listed::Mrs(vec![mr10.clone()])),
            cx,
        );
        // First Open load primes without firing for existing MRs.
        observe_forge(
            &ws,
            &repo_str,
            Some(&MrFilter::Open),
            &ForgeView::Mrs(Listed::Mrs(vec![mr12.clone(), mr11.clone(), mr10.clone()])),
            cx,
        );
        // Single-MR load of an older open MR must never fire mr.opened.
        observe_forge(
            &ws,
            &repo_str,
            None,
            &ForgeView::CurrentMr(Some(mr5.clone())),
            cx,
        );
        // Subsequent Open refresh fires only for numbers > previous max (14, 13), not old #4.
        observe_forge(
            &ws,
            &repo_str,
            Some(&MrFilter::Open),
            &ForgeView::Mrs(Listed::Mrs(vec![
                mr14.clone(),
                mr13.clone(),
                mr12.clone(),
                mr11.clone(),
                mr10.clone(),
                mr4.clone(),
            ])),
            cx,
        );
        // Switching to All for the first time primes All without firing for #15.
        observe_forge(
            &ws,
            &repo_str,
            Some(&MrFilter::All),
            &ForgeView::Mrs(Listed::Mrs(vec![mr15.clone(), mr14.clone()])),
            cx,
        );
        // Direct merge of #11 while checked out on main matches release/* with full metadata.
        mr_merged(&ws, &repo_str, &mr11.target_project, 11, cx);
        // Subsequent forge poll seeing #11 Merged must not double-fire.
        observe_forge(
            &ws,
            &repo_str,
            Some(&MrFilter::All),
            &ForgeView::Mrs(Listed::Mrs(vec![mr11_merged.clone()])),
            cx,
        );
        branch_created(&ws, &repo_str, "sentinel", "main", cx);
    });

    wait_until(cx, |_| {
        plugins::read_log(&state, &PluginScope::Global, "mr-hook")
            .unwrap_or_default()
            .len()
            >= 4
    });
    let events: Vec<Value> = fs::read_to_string(&events_file)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let mut opened: Vec<u64> = events
        .iter()
        .filter(|e| e["event"] == "mr.opened")
        .map(|e| e["mr"]["number"].as_u64().unwrap())
        .collect();
    opened.sort_unstable();
    assert_eq!(opened, vec![13, 14]);

    let merged: Vec<&Value> = events
        .iter()
        .filter(|e| e["event"] == "mr.merged")
        .collect();
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0]["branch"], "release/1.0");
    assert_eq!(merged[0]["sha"], "sha-11");
    assert_eq!(merged[0]["mr"]["number"], 11);
    assert_eq!(merged[0]["mr"]["title"], "MR #11");
    assert_eq!(merged[0]["mr"]["author"], "alice");
    assert_eq!(merged[0]["mr"]["sourceBranch"], "release/1.0");
    assert_eq!(merged[0]["mr"]["targetBranch"], "main");
    assert_eq!(
        merged[0]["mr"]["url"],
        "https://gitlab.example/group/app/-/merge_requests/11"
    );
}

#[gpui::test]
fn plugin_log_invalidates_remote_feeds_and_other_workspaces(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    setup_fake_hook(&sb);
    let events_file = sb.path("log-events.jsonl");
    let _plugin = install_ready(
        &sb,
        "global-hook",
        &format!(
            r#"detached = 2
id = "global-hook"
name = "Global Hook"

[[hooks]]
id = "on-branch"
on = ["branch.created"]
run = ["fake-hook", "record", {:?}, ""]
"#,
            events_file.display().to_string()
        ),
        &[],
    );
    let other_ws = sb.state.save_workspace("Other".into(), None).unwrap();
    let Sandbox { dir: _dir, state } = sb;
    let state = Arc::new(state);
    cx.update(|cx| crate::init(state.clone(), cx));
    wait_until(cx, crate::settings::loaded);

    let ws1 = cx.read(|cx| Workspace::get(cx).local_id().clone());
    let ws2_id = ScopeId::local(other_ws.clone());
    let (tx1, mut rx1) = futures::channel::mpsc::unbounded();
    let (tx2, mut rx2) = futures::channel::mpsc::unbounded();
    let (_c1, _c2, log_in_ws2) = cx.update(|cx| {
        let c1 = invalidate::watch_client(ws1.clone(), move |on| _ = tx1.unbounded_send(on), cx);
        let c2 = invalidate::watch_client(ws2_id.clone(), move |on| _ = tx2.unbounded_send(on), cx);
        let scope2 = crate::calls::Scope::local(other_ws.clone());
        let log = Interest::new(
            crate::plugins::log(cx, scope2, PluginScope::Global, "global-hook".into()),
            cx,
        );
        (c1, c2, log)
    });
    wait_until(cx, |cx| log_in_ws2.read(cx).value.is_some());
    assert!(cx.read(|cx| log_in_ws2.read(cx).value.as_deref().unwrap().is_empty()));

    cx.update(|cx| branch_created(&ws1.workspace, "/tmp/repo", "feat/y", "main", cx));
    wait_until(cx, |cx| {
        log_in_ws2
            .read(cx)
            .value
            .as_deref()
            .is_some_and(|lines| !lines.is_empty())
    });
    let got1: Vec<On> = std::iter::from_fn(|| rx1.try_recv().ok()).collect();
    let got2: Vec<On> = std::iter::from_fn(|| rx2.try_recv().ok()).collect();
    assert!(got1.contains(&On::PluginLog));
    assert!(got2.contains(&On::PluginLog));

    // Workspace-scoped publish must also forward On::PluginLog on that scope's feed.
    cx.update(|cx| invalidate::publish(cx, &ws1, [On::PluginLog].into()));
    let got1_scoped: Vec<On> = std::iter::from_fn(|| rx1.try_recv().ok()).collect();
    assert!(got1_scoped.contains(&On::PluginLog));
}

#[gpui::test]
fn non_json_output_is_logged_and_plugin_inbox_respects_wake_cap(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    setup_fake_hook(&sb);
    let events_file = sb.path("plain-events.jsonl");
    let _plugin = install_ready(
        &sb,
        "plain-hook",
        &format!(
            r#"detached = 2
id = "plain-hook"
name = "Plain Hook"

[[hooks]]
id = "on-branch"
on = ["branch.created"]
run = ["fake-hook", "record", {:?}, "plain text line"]
"#,
            events_file.display().to_string()
        ),
        &[],
    );
    let Sandbox { dir: _dir, state } = sb;
    let state = Arc::new(state);
    cx.update(|cx| crate::init(state.clone(), cx));

    cx.update(|cx| branch_created("", "/tmp/repo", "feat/x", "main", cx));
    wait_until(cx, |_| {
        events_file.exists()
            && !plugins::read_log(&state, &PluginScope::Global, "plain-hook")
                .unwrap_or_default()
                .is_empty()
    });
    let logs = plugins::read_log(&state, &PluginScope::Global, "plain-hook").unwrap();
    assert!(logs[0].contains("plain text line"), "{logs:?}");
    assert!(cx.read(|cx| Activity::global(cx).read(cx).notices.is_empty()));

    for _ in 0..CAP {
        assert!(cx.update(|cx| inbox::spend(cx, "sess-cap", Wake::Plugin, Mode::Full)));
    }
    assert!(!cx.update(|cx| inbox::spend(cx, "sess-cap", Wake::Plugin, Mode::Full)));
}

#[gpui::test]
fn failed_hook_inbox_delivery_reports_status_error(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let Sandbox { dir: _dir, state } = sb;
    let state = Arc::new(state);
    // Block `messages.json` with a directory so inbox writes fail on every platform.
    fs::create_dir_all(state.data_dir.join("messages.json")).unwrap();
    cx.update(|cx| crate::init(state, cx));
    wait_until(cx, |cx| !Activity::global(cx).read(cx).notices.is_empty());

    cx.update(|cx| {
        let warn = route_inbox(
            "",
            None,
            "ci-alert",
            plugins::PluginInbox {
                session: "sess-1".into(),
                text: "ping".into(),
            },
            cx,
        );
        assert!(warn.is_none());
    });
    wait_until(cx, |cx| {
        Activity::global(cx).read(cx).notices.iter().any(|n| {
            n.level == Level::Error && n.title.contains("Plugin ci-alert inbox delivery failed")
        })
    });
}

#[gpui::test]
fn a_failed_hook_log_write_leaves_a_quiet_row(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    setup_fake_hook(&sb);
    let events_file = sb.path("log-fail-events.jsonl");
    let _plugin = install_ready(
        &sb,
        "log-fail",
        &format!(
            r#"detached = 2
id = "log-fail"
name = "Log Fail"

[[hooks]]
id = "on-branch"
on = ["branch.created"]
run = ["fake-hook", "record", {:?}, ""]
"#,
            events_file.display().to_string()
        ),
        &[],
    );
    fs::create_dir_all(
        sb.state
            .cache_dir
            .join("plugins")
            .join("global")
            .join("log-fail.log"),
    )
    .unwrap();
    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));

    cx.update(|cx| branch_created("", "/tmp/repo", "feat/x", "main", cx));
    wait_until(cx, |cx| {
        crate::activity::quiet(cx, "Could not write log-fail hook log")
    });
    assert!(events_file.exists());
}

fn install_gate_hook(sb: &Sandbox) -> (PathBuf, PathBuf) {
    setup_fake_hook(sb);
    let active_dir = sb.path("active");
    fs::create_dir_all(&active_dir).unwrap();
    let release = sb.path("release");
    install_ready(
        sb,
        "gate-hook",
        &format!(
            "detached = 2\nid = \"gate-hook\"\nname = \"Gate Hook\"\n\
             [[hooks]]\nid = \"gated\"\non = [\"branch.created\"]\nrun = [\"fake-hook\", \"gate\", {:?}, {:?}]\n",
            active_dir.display().to_string(),
            release.display().to_string()
        ),
        &[],
    );
    (active_dir, release)
}

#[gpui::test]
fn concurrency_cap_limits_running_hooks_to_four_and_queues_rest(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let (active_dir, release) = install_gate_hook(&sb);
    let Sandbox { dir: _dir, state } = sb;
    let state = Arc::new(state);
    cx.update(|cx| crate::init(state.clone(), cx));

    for i in 0..6 {
        cx.update(|cx| branch_created("", "/tmp/repo", &format!("feat/{i}"), "main", cx));
    }

    let active_count = || {
        fs::read_dir(&active_dir)
            .map(|d| d.flatten().count())
            .unwrap_or(0)
    };
    wait_until(cx, |cx| {
        let hooks = cx.global::<Hooks>();
        active_count() == MAX_CONCURRENT
            && hooks.active.len() == MAX_CONCURRENT
            && hooks.queue.len() == 2
    });

    fs::write(&release, "go").unwrap();
    wait_until(cx, |cx| {
        let hooks = cx.global::<Hooks>();
        plugins::read_log(&state, &PluginScope::Global, "gate-hook")
            .unwrap_or_default()
            .len()
            == 6
            && hooks.active.is_empty()
            && hooks.queue.is_empty()
    });
}

#[gpui::test]
fn cancel_all_stops_running_hooks_and_clears_queue(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let (active_dir, _release) = install_gate_hook(&sb);
    let Sandbox { dir: _dir, state } = sb;
    let state = Arc::new(state);
    cx.update(|cx| crate::init(state.clone(), cx));

    for i in 0..=MAX_CONCURRENT {
        cx.update(|cx| branch_created("", "/tmp/repo", &format!("feat/{i}"), "main", cx));
    }

    let marker_pids = || -> Vec<u32> {
        fs::read_dir(&active_dir)
            .unwrap()
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.parse().ok())
            .collect()
    };
    wait_until(cx, |cx| {
        let hooks = cx.global::<Hooks>();
        marker_pids().len() == MAX_CONCURRENT
            && hooks.active.len() == MAX_CONCURRENT
            && hooks.queue.len() == 1
    });
    let pids = marker_pids();
    assert!(pids.iter().all(|&pid| detached_core::testutil::alive(pid)));

    let waits = cx.update(cancel_all);
    assert_eq!(waits.len(), MAX_CONCURRENT);
    cx.executor().allow_parking();
    cx.foreground_executor()
        .block_test(futures::future::join_all(waits));
    wait_until(cx, |_| {
        pids.iter().all(|&pid| !detached_core::testutil::alive(pid))
    });
    cx.read(|cx| {
        let hooks = cx.global::<Hooks>();
        assert!(hooks.quitting && hooks.queue.is_empty() && hooks.active.is_empty());
    });
    assert_eq!(marker_pids().len(), MAX_CONCURRENT);
    assert!(
        plugins::read_log(&state, &PluginScope::Global, "gate-hook")
            .unwrap_or_default()
            .is_empty()
    );
}

fn setup_fake_claude(sb: &Sandbox) {
    let dir = sb.path("claude-config");
    fs::create_dir_all(&dir).unwrap();
    sb.state
        .env
        .write()
        .unwrap()
        .vars
        .push(("CLAUDE_CONFIG_DIR".into(), dir.display().to_string()));
    let mut cli = std::collections::BTreeMap::new();
    cli.insert(
        detached_core::adapters::CLAUDE.id.into(),
        detached_core::testutil::claude::fake()
            .display()
            .to_string(),
    );
    sb.state
        .set_block(
            detached_core::adapters::BLOCK,
            detached_core::adapters::Config {
                cli,
                ..Default::default()
            },
        )
        .unwrap();
}

fn read_events(path: &std::path::Path) -> Vec<Value> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn run_agent_turn(
    session: &gpui::Entity<crate::session::Session>,
    prompt: &str,
    cx: &mut TestAppContext,
) -> String {
    let from = session.read_with(cx, |s, _| s.items.len());
    session.update(cx, |s, cx| s.prompt(prompt.into(), cx));
    wait_until(cx, |cx| {
        matches!(
            session.read(cx).state,
            crate::session::State::Idle | crate::session::State::Ended(_)
        )
    });
    session.read_with(cx, |s, _| {
        s.items[from..]
            .iter()
            .filter_map(|i| match i {
                crate::session::Item::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect()
    })
}

fn setup_mission_repo(
    sb: &Sandbox,
    forge: &Forge,
) -> (PathBuf, PathBuf, detached_core::sessions::Workset) {
    let bare = sb.path("app.git");
    let repo = sb.path("repos/app");
    let tree = sb.path("trees/app");
    let bare_str = bare.display().to_string();
    let tree_str = tree.display().to_string();
    sb.git(sb.dir.path(), &["init", "-q", "--bare", &bare_str]);
    fs::create_dir_all(&repo).unwrap();
    sb.git(&repo, &["init", "-q", "-b", "main"]);
    let origin = format!("{}/group/app.git", forge.gitlab());
    sb.git(&repo, &["remote", "add", "origin", &origin]);
    sb.git(&repo, &["remote", "set-url", "--push", "origin", &bare_str]);
    sb.commit(&repo, "f", "x\n", "initial");
    sb.git(&repo, &["push", "-q", "-u", "origin", "main"]);
    sb.git(&repo, &["remote", "set-head", "origin", "main"]);
    sb.git(&repo, &["worktree", "add", "-qb", "retry", &tree_str]);
    sb.commit(&tree, "a.txt", "a\n", "Mission work");
    sb.git(&repo, &["checkout", "-qb", "feat-agent"]);
    sb.commit(&repo, "b.txt", "b\n", "Agent work");
    sb.git(&repo, &["push", "-q", "-u", "origin", "feat-agent"]);
    forge.reset(Seed {
        user: "tester".into(),
        projects: vec![Project {
            forge: Kind::Gitlab,
            path: "group/app".into(),
            default_branch: "main".into(),
            mrs: vec![],
            pipelines: vec![],
            issues: vec![],
            git: Some(bare_str),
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
    let folder = repo.parent().unwrap().display().to_string();
    sb.state.add_folder(None, folder).unwrap();
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    let set = detached_core::sessions::adopt(&sb.state, &ws, "Retry", &[tree_str]).unwrap();
    (repo, tree, set)
}

fn install_record_hook(sb: &Sandbox, id: &str, events: &[&str], file: &std::path::Path) -> Plugin {
    let on = serde_json::to_string(events).unwrap();
    let toml = format!(
        "detached = 2\nid = {id:?}\nname = {id:?}\n\
         [[hooks]]\nid = \"rec\"\non = {on}\nrun = [\"fake-hook\", \"record\", {:?}, \"\"]\n",
        file.display().to_string()
    );
    install_ready(sb, id, &toml, &[])
}

fn wait_sentinel(
    ws: &str,
    repo: &str,
    name: &str,
    events_file: &std::path::Path,
    cx: &mut TestAppContext,
) {
    cx.update(|cx| branch_created(ws, repo, name, "main", cx));
    wait_until(cx, |cx| {
        let hooks = cx.global::<Hooks>();
        hooks.active.is_empty()
            && hooks.queue.is_empty()
            && read_events(events_file)
                .iter()
                .any(|e| e["event"] == "branch.created" && e["branch"] == name)
    });
}

fn open_agent_chat(
    repo: &str,
    workset: Option<(String, String)>,
    cx: &mut TestAppContext,
) -> gpui::Entity<crate::session::Session> {
    use crate::session::{Session, State as SessionState};
    use detached_core::adapters::CLAUDE;
    use detached_core::backend::{Kind as SessionKind, Spec};

    let mut spec = Spec::new(&CLAUDE, repo, SessionKind::Chat);
    spec.mode = Mode::Full.as_str().into();
    let chat = match workset {
        Some(owner) => {
            let repos = cx.read(|cx| Workspace::get(cx).repos().to_vec());
            cx.update(|cx| Session::open_in_workset(spec, None, repos, owner, cx))
        }
        None => cx.update(|cx| Session::open(spec, None, cx)),
    };
    wait_until(cx, |cx| chat.read(cx).state == SessionState::Idle);
    chat
}

fn allow_waiting_ask(chat: &gpui::Entity<crate::session::Session>, cx: &mut TestAppContext) {
    use crate::session::{Answer, Item as SessionItem, State as SessionState};

    let waiting = |s: &crate::session::Session| {
        s.items.iter().rev().find_map(|item| match item {
            SessionItem::Ask {
                id,
                answer: Answer::Waiting,
                ..
            } => Some(id.clone()),
            _ => None,
        })
    };
    wait_until(cx, |cx| {
        waiting(chat.read(cx)).is_some() || chat.read(cx).state == SessionState::Idle
    });
    let ask = chat.read_with(cx, |s, _| waiting(s).expect("merge ask"));
    chat.update(cx, |s, cx| s.answer(&ask, Answer::Once, cx))
        .unwrap();
    wait_until(cx, |cx| chat.read(cx).state == SessionState::Idle);
}

fn wait_mr_event(events_file: &std::path::Path, event: &str, mr: u64, cx: &mut TestAppContext) {
    wait_until(cx, |_| {
        read_events(events_file)
            .iter()
            .any(|e| e["event"] == event && e["mr"]["number"] == mr)
    });
}

#[gpui::test]
fn mission_publish_and_agent_forge_actions_fire_mr_hooks_once(cx: &mut TestAppContext) {
    use detached_core::sessions::acceptance::{self as core_acceptance, Action, Outcome};

    let sb = Sandbox::new();
    setup_fake_hook(&sb);
    setup_fake_claude(&sb);
    let forge = Forge::start().unwrap();
    let (_repo, _tree, set) = setup_mission_repo(&sb, &forge);
    let events_file = sb.path("act-mr-events.jsonl");
    let _plugin = install_record_hook(
        &sb,
        "mr-act-hook",
        &["mr.opened", "mr.merged", "branch.created"],
        &events_file,
    );
    let Sandbox { dir: _dir, state } = sb;
    let state = Arc::new(state);
    cx.update(|cx| crate::init(state.clone(), cx));
    wait_until(cx, |cx| {
        Workspace::get(cx).current().is_some() && !Workspace::get(cx).sessions().is_empty()
    });
    let (scope, scope_id, ws, repo_str) = cx.read(|cx| {
        let w = Workspace::get(cx);
        let id = w.local_id().clone();
        (
            w.scope().clone(),
            id.clone(),
            id.workspace,
            w.current().unwrap().to_string(),
        )
    });
    // Prime Open and All while empty so list reloads after publish/open/merge catch duplicates.
    let open_mrs =
        cx.update(|cx| Interest::new(forge::mrs(cx, scope.clone(), &repo_str, MrFilter::Open), cx));
    let all_mrs =
        cx.update(|cx| Interest::new(forge::mrs(cx, scope.clone(), &repo_str, MrFilter::All), cx));
    wait_until(cx, |cx| {
        open_mrs.read(cx).value.is_some() && all_mrs.read(cx).value.is_some()
    });

    let selection = core_acceptance::review(&state, &set)[0]
        .selection()
        .unwrap();
    let action = Action::Publish {
        title: "Mission MR".into(),
        text: String::new(),
        draft: false,
    };
    let publish = cx.update(|cx| {
        crate::workset::acceptance::start(
            cx,
            scope_id.clone(),
            set.id.clone(),
            vec![selection],
            action,
        )
    });
    cx.foreground_executor().block_test(publish).unwrap();
    let mission_mr = cx.read(|cx| {
        let run = crate::workset::acceptance::peek(cx, &scope_id, &set.id).unwrap();
        match &run.results[0].2 {
            Outcome::Published(Ok(mr)) => mr.number,
            other => panic!("expected published MR, got {other:?}"),
        }
    });
    wait_mr_event(&events_file, "mr.opened", mission_mr, cx);
    cx.update(|cx| open_mrs.refresh(cx));
    wait_until(cx, |cx| !open_mrs.read(cx).loading());
    wait_sentinel(&ws, &repo_str, "sentinel-1", &events_file, cx);

    let chat = open_agent_chat(&repo_str, None, cx);
    let act = |args: Value| format!("act {}", json!({"action": "forge", "args": args}));
    let out = run_agent_turn(
        &chat,
        &act(json!({"op": "open_mr", "title": "Agent MR"})),
        cx,
    );
    assert!(out.contains("\"title\":\"Agent MR\""), "{out}");
    let agent_mr = mission_mr + 1;
    wait_mr_event(&events_file, "mr.opened", agent_mr, cx);
    cx.update(|cx| open_mrs.refresh(cx));
    wait_until(cx, |cx| !open_mrs.read(cx).loading());

    chat.update(cx, |s, cx| {
        s.prompt(act(json!({"op": "merge", "mr": agent_mr})), cx)
    });
    allow_waiting_ask(&chat, cx);
    wait_mr_event(&events_file, "mr.merged", agent_mr, cx);

    cx.update(|cx| all_mrs.refresh(cx));
    wait_until(cx, |cx| !all_mrs.read(cx).loading());
    wait_sentinel(&ws, &repo_str, "sentinel-2", &events_file, cx);
    let events = read_events(&events_file);
    let count = |ev: &str, mr: u64| {
        events
            .iter()
            .filter(|e| e["event"] == ev && e["mr"]["number"] == mr)
            .count()
    };
    assert_eq!(count("mr.opened", mission_mr), 1);
    assert_eq!(count("mr.opened", agent_mr), 1);
    assert_eq!(count("mr.merged", agent_mr), 1);
}

#[gpui::test]
fn agent_tracker_transition_and_finish_session_fire_hooks_with_details(cx: &mut TestAppContext) {
    use detached_core::jira::{self as core_jira, JiraAccountInput, JiraFlavor};

    let sb = Sandbox::new();
    setup_fake_hook(&sb);
    setup_fake_claude(&sb);
    let forge = Forge::start().unwrap();
    let cloud = core_jira::save_account(
        &sb.state,
        JiraAccountInput {
            id: None,
            flavor: JiraFlavor::Cloud,
            base_url: forge.jira_cloud(),
            email: "dev@example.com".into(),
            label: "Cloud".into(),
            token: Some("jira-cloud-token".into()),
        },
    )
    .unwrap();
    let bare = sb.path("app.git");
    let repo = sb.path("repos/app");
    let tree = sb.path("trees/app");
    let (bare_str, tree_str) = (bare.display().to_string(), tree.display().to_string());
    sb.git(sb.dir.path(), &["init", "-q", "--bare", &bare_str]);
    fs::create_dir_all(&repo).unwrap();
    sb.git(&repo, &["init", "-q", "-b", "main"]);
    sb.git(&repo, &["remote", "add", "origin", &bare_str]);
    sb.commit(&repo, "f", "x\n", "initial");
    sb.git(&repo, &["push", "-q", "-u", "origin", "main"]);
    sb.git(&repo, &["worktree", "add", "-qb", "retry", &tree_str]);
    sb.state
        .add_folder(None, repo.parent().unwrap().display().to_string())
        .unwrap();
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    let set =
        detached_core::sessions::adopt(&sb.state, &ws, "Retry", std::slice::from_ref(&tree_str))
            .unwrap();

    let events_file = sb.path("act-other-events.jsonl");
    let _plugin = install_record_hook(
        &sb,
        "other-act-hook",
        &["issue.transitioned", "session.finished"],
        &events_file,
    );
    let Sandbox { dir: _dir, state } = sb;
    let state = Arc::new(state);
    cx.update(|cx| crate::init(state.clone(), cx));
    wait_until(cx, |cx| {
        Workspace::get(cx).current().is_some() && !Workspace::get(cx).sessions().is_empty()
    });
    let chat = open_agent_chat(&tree_str, Some((ws.clone(), set.id.clone())), cx);

    let moved = run_agent_turn(
        &chat,
        &format!(
            "act {}",
            json!({"action": "tracker", "args": {"op": "transition", "key": "DET-101", "to": "In Review"}})
        ),
        cx,
    );
    assert!(moved.contains("\"key\":\"DET-101\""), "{moved}");
    wait_until(cx, |_| {
        read_events(&events_file)
            .iter()
            .any(|e| e["event"] == "issue.transitioned" && e["issue"]["key"] == "DET-101")
    });
    let moved_ev = read_events(&events_file)
        .into_iter()
        .find(|e| e["event"] == "issue.transitioned")
        .unwrap();
    assert_eq!(moved_ev["issue"]["accountId"], cloud.id);
    assert!(
        !moved_ev["issue"]["transitionId"]
            .as_str()
            .unwrap_or_default()
            .is_empty()
    );

    let finished = run_agent_turn(
        &chat,
        &format!(
            "act {}",
            json!({
                "action": "finish_session",
                "args": {
                    "goal": "Retry failed payments",
                    "result": "Added backoff",
                    "checks": "cargo test",
                    "remaining": ""
                }
            })
        ),
        cx,
    );
    assert!(finished.contains("\"archived\":true"), "{finished}");
    wait_until(cx, |_| {
        read_events(&events_file)
            .iter()
            .any(|e| e["event"] == "session.finished")
    });
    let fin_ev = read_events(&events_file)
        .into_iter()
        .find(|e| e["event"] == "session.finished")
        .unwrap();
    assert_eq!(fin_ev["session"]["workset"], set.id);
    assert_eq!(
        fin_ev["session"]["summary"]["goal"],
        "Retry failed payments"
    );
    assert_eq!(fin_ev["session"]["summary"]["outcome"], "Added backoff");
    assert_eq!(fin_ev["session"]["summary"]["checks"], "cargo test");
}

#[gpui::test]
fn unsourced_jira_transition_fires_hook_with_resolved_account_id(cx: &mut TestAppContext) {
    use crate::calls::{JiraEdit, JiraRead, JiraView};
    use detached_core::jira::{self as core_jira, JiraAccountInput, JiraFlavor};

    let sb = Sandbox::new();
    setup_fake_hook(&sb);
    let forge = Forge::start().unwrap();
    let cloud = core_jira::save_account(
        &sb.state,
        JiraAccountInput {
            id: None,
            flavor: JiraFlavor::Cloud,
            base_url: forge.jira_cloud(),
            email: "dev@example.com".into(),
            label: "Cloud".into(),
            token: Some("jira-cloud-token".into()),
        },
    )
    .unwrap();
    let events_file = sb.path("ui-jira-events.jsonl");
    let _plugin = install_record_hook(&sb, "ui-jira-hook", &["issue.transitioned"], &events_file);
    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, crate::settings::loaded);

    let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
    let transitions = cx.read(|cx| {
        scope.jira_read(
            cx,
            JiraRead::Transitions {
                source: None,
                key: "DET-101".into(),
            },
            |view| match view {
                JiraView::Transitions(list) => Some(list),
                _ => None,
            },
        )
    });
    let transitions = cx.foreground_executor().block_test(transitions).unwrap();
    let to_review = transitions
        .iter()
        .find(|t| t.name == "In Review")
        .unwrap()
        .id
        .clone();

    let done = cx.read(|cx| {
        scope.edit_jira(
            cx,
            JiraEdit::Transition {
                source: None,
                key: "DET-101".into(),
                to: to_review.clone(),
            },
        )
    });
    cx.foreground_executor().block_test(done).unwrap();

    wait_until(cx, |_| !read_events(&events_file).is_empty());
    let events = read_events(&events_file);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["event"], "issue.transitioned");
    assert_eq!(events[0]["issue"]["key"], "DET-101");
    assert_eq!(events[0]["issue"]["transitionId"], to_review);
    assert_eq!(events[0]["issue"]["accountId"], cloud.id);
}

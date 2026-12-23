use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::super::files;
use super::super::mcp::Server;
use super::super::pipe::RpcCall;
use super::super::rpc::Daemon;
use super::super::run::run_with_stdin;
use super::super::{
    FileHandler, HOOK_EVENTS, MAX, Manifest, PluginInbox, PluginNotice, expand_plugin_dir,
    manifest, other, parse_output, program,
};
use super::{TestEnv, TestOptions, TestReport, test_env};
use crate::error::{Error, Result};
use crate::proc;
use crate::state::Cancel;
use crate::store;
use crate::tracker::{Board, IssueDetail, SearchPage, TrackerProject};

const RUN_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug)]
pub struct HookRunReport {
    pub id: String,
    pub code: Option<i32>,
    pub latency: Duration,
    pub stdout: String,
    pub stderr: String,
    pub notice: Option<PluginNotice>,
    pub inbox: Option<PluginInbox>,
}

#[derive(Clone, Debug)]
pub struct HookTestReport {
    pub event: String,
    pub runs: Vec<HookRunReport>,
}

#[derive(Clone, Debug)]
pub struct TrackerSmokeReport {
    pub user: String,
    pub projects: usize,
    pub issues: usize,
    pub sample_issue: Option<String>,
    pub boards: usize,
}

pub(super) fn test_hook(
    dir: &Path,
    event: &str,
    opts: &TestOptions,
    cancel: &Cancel,
) -> Result<TestReport> {
    if !HOOK_EVENTS.contains(&event) {
        return Err(other(format!(
            "Unknown hook event {event:?} (valid: {})",
            HOOK_EVENTS.join(", ")
        )));
    }
    let dir = crate::os::canonical(dir)?;
    let (files, links) = store::read_source(&dir, MAX)?;
    let m = manifest(&files, &links)?;
    let hooks: Vec<_> = m
        .hooks
        .iter()
        .filter(|h| h.on.iter().any(|e| e == event))
        .collect();
    if hooks.is_empty() {
        return Err(other(format!(
            "Plugin {} has no hook listening on {event}",
            m.id
        )));
    }

    let TestEnv { vars: env, redact } = test_env(&m, &opts.env)?;
    let path = env
        .iter()
        .find(|(k, _)| k == "PATH")
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    let payload = synthetic_event(event, &dir);
    let stdin = serde_json::to_vec(&payload)?;
    let timeout = opts.timeout.unwrap_or(RUN_TIMEOUT);
    let started = Instant::now();
    let mut runs = Vec::with_capacity(hooks.len());
    for hook in hooks {
        let spec = proc::Spec {
            program: program(&dir, &hook.run[0], &path)?,
            args: hook.run[1..]
                .iter()
                .map(|a| expand_plugin_dir(a, &dir))
                .collect(),
            cwd: dir.clone(),
            env: env.clone(),
            temporary_dir: None,
        };
        let run_start = Instant::now();
        let out = run_with_stdin(&spec, stdin.clone(), timeout, cancel)?;
        let latency = run_start.elapsed();
        let parsed = parse_output(&out.stdout);
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let stderr = crate::processes::redact_str(&out.stderr, &redact);
        runs.push(HookRunReport {
            id: hook.id.clone(),
            code: out.code,
            latency,
            stdout,
            stderr,
            notice: parsed.notice,
            inbox: parsed.inbox,
        });
    }
    let total_latency = started.elapsed();

    Ok(TestReport {
        plugin_id: m.id.clone(),
        prefix: m.mcp_prefix().to_owned(),
        server_name: None,
        server_version: None,
        protocol_version: None,
        init_latency: Duration::ZERO,
        op_latency: total_latency,
        total_latency,
        tools: Vec::new(),
        call: None,
        hook: Some(HookTestReport {
            event: event.to_owned(),
            runs,
        }),
        tracker: None,
        files: None,
        stderr: String::new(),
    })
}

pub(super) fn test_tracker_smoke(
    dir: &Path,
    opts: &TestOptions,
    cancel: &Cancel,
) -> Result<TestReport> {
    let dir = crate::os::canonical(dir)?;
    let (files, links) = store::read_source(&dir, MAX)?;
    let m = manifest(&files, &links)?;
    let run = m
        .tracker
        .as_ref()
        .and_then(|t| t.run.as_ref())
        .ok_or_else(|| other(format!("Plugin {} has no [tracker] section to test", m.id)))?;

    let TestEnv { vars: env, redact } = test_env(&m, &opts.env)?;
    let path = env
        .iter()
        .find(|(k, _)| k == "PATH")
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    let spec = proc::Spec {
        program: program(&dir, &run[0], &path)?,
        args: run[1..]
            .iter()
            .map(|a| expand_plugin_dir(a, &dir))
            .collect(),
        cwd: dir,
        env,
        temporary_dir: None,
    };
    let timeout = opts.timeout.unwrap_or(RUN_TIMEOUT);
    let started = Instant::now();
    let daemon = Daemon::spawn(&spec, String::new(), redact)?;
    let (init_latency, op_latency, tracker) = run_tracker_smoke(&daemon, started, timeout, cancel)?;
    let stderr = daemon.finish();
    let total_latency = started.elapsed();

    Ok(TestReport {
        plugin_id: m.id.clone(),
        prefix: m.mcp_prefix().to_owned(),
        server_name: None,
        server_version: None,
        protocol_version: None,
        init_latency,
        op_latency,
        total_latency,
        tools: Vec::new(),
        call: None,
        hook: None,
        tracker: Some(tracker),
        files: None,
        stderr,
    })
}

pub(super) fn test_files(
    dir: &Path,
    m: &Manifest,
    opts: &TestOptions,
    cancel: &Cancel,
) -> Result<TestReport> {
    let env_cfg = test_env(m, &opts.env)?;
    let timeout = opts.timeout.unwrap_or(RUN_TIMEOUT);
    let started = Instant::now();
    let (checked, stderr) = check_files(dir, m, None, &env_cfg, timeout, cancel)?;
    let total_latency = started.elapsed();
    Ok(TestReport {
        plugin_id: m.id.clone(),
        prefix: m.mcp_prefix().to_owned(),
        server_name: None,
        server_version: None,
        protocol_version: None,
        init_latency: Duration::ZERO,
        op_latency: total_latency,
        total_latency,
        tools: Vec::new(),
        call: None,
        hook: None,
        tracker: None,
        files: Some(checked),
        stderr,
    })
}

fn sample_file_path(h: &FileHandler) -> String {
    match h.names.first() {
        Some(name) => name.clone(),
        None => format!("sample.{}", h.extensions[0]),
    }
}

/// Reads an empty text with every `[[files]]`; how many there are, and what their processes wrote
/// to stderr.
pub(super) fn check_files(
    dir: &Path,
    m: &Manifest,
    mcp_server: Option<&Server>,
    env_cfg: &TestEnv,
    timeout: Duration,
    cancel: &Cancel,
) -> Result<(usize, String)> {
    let path_var = env_cfg
        .vars
        .iter()
        .find(|(k, _)| k == "PATH")
        .map(|(_, v)| v.as_os_str())
        .unwrap_or_default();
    let mut stderr = String::new();
    for h in &m.files {
        if cancel.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        let params = json!({ "path": sample_file_path(h), "text": "" });
        let val = if let Some(srv) = mcp_server
            && m.files_shares_mcp(h)
        {
            srv.request("files/read", params, timeout, cancel, None)?
        } else {
            let run = h
                .run
                .as_ref()
                .ok_or_else(|| other("[[files]] needs run or an [mcp] server"))?;
            let spec = proc::Spec {
                program: program(dir, &run[0], path_var)?,
                args: run[1..].iter().map(|a| expand_plugin_dir(a, dir)).collect(),
                cwd: dir.to_path_buf(),
                env: env_cfg.vars.clone(),
                temporary_dir: None,
            };
            let daemon = Daemon::spawn(&spec, String::new(), env_cfg.redact.clone())?;
            let res = daemon.call_with(
                RpcCall {
                    method: "files/read",
                    params,
                    timeout,
                    cancel,
                    alone: false,
                },
                None,
            );
            let err_out = daemon.finish();
            if !err_out.trim().is_empty() {
                if !stderr.is_empty() {
                    stderr.push('\n');
                }
                stderr.push_str(err_out.trim_end());
            }
            res?
        };
        files::parse_read_result(&val, "")?;
    }
    Ok((m.files.len(), stderr))
}

fn run_tracker_smoke(
    daemon: &Daemon,
    started: Instant,
    timeout: Duration,
    cancel: &Cancel,
) -> Result<(Duration, Duration, TrackerSmokeReport)> {
    let check_cancel = || -> Result<()> {
        if cancel.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        Ok(())
    };

    check_cancel()?;
    let verify = daemon.call("tracker/verify", json!({}), timeout)?;
    if verify["ok"].as_bool() != Some(true) {
        let msg = verify["error"]
            .as_str()
            .unwrap_or("tracker/verify returned ok = false");
        return Err(other(format!("tracker/verify failed: {msg}")));
    }
    let user = verify["user"].as_str().unwrap_or_default().to_owned();
    let init_latency = started.elapsed();

    let op_start = Instant::now();
    check_cancel()?;
    let raw_projects = daemon.call("tracker/projects", json!({}), timeout)?;
    let projects_val = raw_projects
        .get("projects")
        .filter(|v| v.is_array())
        .cloned()
        .ok_or_else(|| other("tracker/projects: missing `projects` array"))?;
    let projects: Vec<TrackerProject> = serde_json::from_value(projects_val)
        .map_err(|e| other(format!("tracker/projects: invalid response: {e}")))?;

    check_cancel()?;
    let raw_search = daemon.call(
        "tracker/search",
        json!({"query": "", "cursor": null, "limit": 10}),
        timeout,
    )?;
    let page: SearchPage = serde_json::from_value(raw_search)
        .map_err(|e| other(format!("tracker/search: invalid response: {e}")))?;

    let sample_issue = if let Some(first) = page.issues.first() {
        check_cancel()?;
        let raw_issue = daemon.call("tracker/issue", json!({"key": first.key}), timeout)?;
        let detail: IssueDetail = serde_json::from_value(raw_issue)
            .map_err(|e| other(format!("tracker/issue: invalid response: {e}")))?;
        if detail.issue.key != first.key {
            return Err(other(format!(
                "tracker/issue: expected key {}, got {}",
                first.key, detail.issue.key
            )));
        }
        Some(detail.issue.key)
    } else {
        None
    };

    check_cancel()?;
    let project_key = projects.first().map(|p| p.key.as_str());
    let raw_boards = daemon.call("tracker/boards", json!({"project": project_key}), timeout)?;
    let boards_val = raw_boards
        .get("boards")
        .filter(|v| v.is_array())
        .cloned()
        .ok_or_else(|| other("tracker/boards: missing `boards` array"))?;
    let boards: Vec<Board> = serde_json::from_value(boards_val)
        .map_err(|e| other(format!("tracker/boards: invalid response: {e}")))?;

    Ok((
        init_latency,
        op_start.elapsed(),
        TrackerSmokeReport {
            user,
            projects: projects.len(),
            issues: page.issues.len(),
            sample_issue,
            boards: boards.len(),
        },
    ))
}

fn synthetic_event(event: &str, dir: &Path) -> Value {
    let repo_name = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "repo".into());
    let mut map = serde_json::Map::new();
    map.insert("event".into(), json!(event));
    map.insert("at".into(), json!(crate::os::now()));
    map.insert("workspace".into(), json!("test"));
    map.insert("repo".into(), json!(dir.display().to_string()));
    map.insert("repoName".into(), json!(repo_name));
    map.insert("branch".into(), json!("main"));
    map.insert(
        "sha".into(),
        json!("0123456789abcdef0123456789abcdef01234567"),
    );
    if let Some((key, val)) = event_details(event) {
        map.insert(key.into(), val);
    }
    Value::Object(map)
}

fn event_details(event: &str) -> Option<(&'static str, Value)> {
    match event {
        "session.started" => Some((
            "session",
            json!({
                "id": "test-session",
                "workset": "test-workset",
                "provider": "test",
                "worker": false,
            }),
        )),
        "session.waiting" => Some((
            "session",
            json!({
                "id": "test-session",
                "workset": "test-workset",
                "askId": "ask-1",
                "title": "Approve command",
                "question": false,
            }),
        )),
        "session.finished" => Some((
            "session",
            json!({
                "id": "test-session",
                "workset": "test-workset",
                "reason": "finished",
                "summary": {
                    "goal": "Test goal",
                    "outcome": "Done",
                    "checks": [],
                    "remaining": [],
                },
            }),
        )),
        "mr.opened" | "mr.merged" => Some((
            "mr",
            json!({
                "number": 1,
                "title": "Test MR",
                "author": "tester",
                "sourceBranch": "feat/test",
                "targetBranch": "main",
                "draft": false,
                "url": "https://example.test/mr/1",
                "project": { "host": "example.test", "path": "group/repo" },
            }),
        )),
        "pipeline.failed" => Some((
            "pipeline",
            json!({
                "id": 1,
                "url": "https://example.test/pipelines/1",
                "project": { "host": "example.test", "path": "group/repo" },
                "failedJobs": [{
                    "id": 10,
                    "name": "test",
                    "stage": "test",
                    "logTail": "assertion failed",
                }],
            }),
        )),
        "issue.transitioned" => Some((
            "issue",
            json!({
                "key": "TEST-1",
                "transitionId": "in-progress",
                "accountId": null,
            }),
        )),
        "branch.created" => Some((
            "git",
            json!({
                "branch": "feat/test",
                "start": "main",
            }),
        )),
        "council.finished" => Some((
            "council",
            json!({
                "run": "run-1",
                "title": "Review",
                "outcome": "done",
                "verdicts": {
                    "confirmed": 1,
                    "refined": 0,
                    "preExisting": 0,
                    "rejected": 0,
                    "unverified": 0,
                },
            }),
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::env::consts::EXE_SUFFIX;
    use std::fs;
    use std::path::PathBuf;

    use serde_json::{Value, json};

    use super::super::tests::{path_with, put};
    use super::super::{TestOptions, test_plugin};
    use crate::plugins::{NoticeLevel, PluginInbox, PluginNotice};
    use crate::state::Cancel;

    #[test]
    fn test_hook_sends_synthetic_event_and_parses_notice_and_inbox() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::copy(
            crate::testutil::fake_hook(),
            bin.join(format!("fake-hook{EXE_SUFFIX}")),
        )
        .unwrap();
        let events_log = tmp.path().join("events.jsonl");
        let reply_file = tmp.path().join("reply.json");
        put(
            &reply_file,
            &json!({
                "notice": {"level": "warn", "title": "CI alert"},
                "inbox": {"session": "sess-1", "text": "Fix red job"},
            })
            .to_string(),
        );
        let plugin_dir = tmp.path().join("hook-demo");
        put(
            &plugin_dir.join("plugin.toml"),
            &format!(
                "detached = 2\n\
                 id = \"hook-demo\"\n\
                 name = \"Hook Demo\"\n\
                 [[hooks]]\n\
                 id = \"red-ci\"\n\
                 on = [\"pipeline.failed\"]\n\
                 branches = [\"release/*\"]\n\
                 run = [\"fake-hook\", \"record\", {:?}, {:?}]\n",
                events_log.display().to_string(),
                reply_file.display().to_string(),
            ),
        );

        let cancel = Cancel::default();
        let report = test_plugin(
            &plugin_dir,
            &TestOptions {
                env: vec![("PATH".into(), path_with(&bin))],
                hook: Some("pipeline.failed".into()),
                ..Default::default()
            },
            &cancel,
        )
        .unwrap();
        let hook = report.hook.expect("hook report");
        assert_eq!(hook.event, "pipeline.failed");
        assert_eq!(hook.runs.len(), 1);
        assert_eq!(hook.runs[0].id, "red-ci");
        assert_eq!(hook.runs[0].code, Some(0));
        assert_eq!(
            hook.runs[0].notice,
            Some(PluginNotice {
                level: NoticeLevel::Warn,
                title: "CI alert".into(),
                body: None,
                url: None,
            })
        );
        assert_eq!(
            hook.runs[0].inbox,
            Some(PluginInbox {
                session: "sess-1".into(),
                text: "Fix red job".into(),
            })
        );
        let logged: Value =
            serde_json::from_str(fs::read_to_string(&events_log).unwrap().trim()).unwrap();
        assert_eq!(logged["event"], "pipeline.failed");
        assert_eq!(logged["branch"], "main");
        assert_eq!(logged["pipeline"]["id"], 1);

        let bad_event = test_plugin(
            &plugin_dir,
            &TestOptions {
                hook: Some("not.an.event".into()),
                ..Default::default()
            },
            &cancel,
        )
        .unwrap_err()
        .to_string();
        assert!(bad_event.contains("Unknown hook event"), "{bad_event}");
    }

    #[test]
    fn test_tracker_smoke_exercises_fake_tracker_and_checks_modes() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::copy(
            crate::testutil::fake_tracker(),
            bin.join(format!("fake-tracker{EXE_SUFFIX}")),
        )
        .unwrap();
        let plugin_dir: PathBuf = tmp.path().join("tracker-demo");
        put(
            &plugin_dir.join("plugin.toml"),
            "detached = 2\n\
             id = \"tracker-demo\"\n\
             name = \"Tracker Demo\"\n\
             [tracker]\n\
             run = [\"fake-tracker\"]\n",
        );

        let cancel = Cancel::default();
        let report = test_plugin(
            &plugin_dir,
            &TestOptions {
                env: vec![("PATH".into(), path_with(&bin))],
                tracker_smoke: true,
                ..Default::default()
            },
            &cancel,
        )
        .unwrap();
        let tracker = report.tracker.expect("tracker smoke report");
        assert_eq!(tracker.user, "Alice Dev");
        assert_eq!(tracker.projects, 1);
        assert_eq!(tracker.issues, 2);
        assert_eq!(tracker.sample_issue.as_deref(), Some("ENG-1"));
        assert_eq!(tracker.boards, 1);

        let conflict = test_plugin(
            &plugin_dir,
            &TestOptions {
                hook: Some("pipeline.failed".into()),
                tracker_smoke: true,
                ..Default::default()
            },
            &cancel,
        )
        .unwrap_err()
        .to_string();
        assert!(conflict.contains("cannot be used together"), "{conflict}");
    }
}

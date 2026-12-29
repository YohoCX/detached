use super::*;
use crate::council::marks;
use crate::git::testutil::Sandbox;
use crate::processes::{Definition, save, start};

#[cfg(unix)]
#[test]
fn a_check_on_a_commit_cannot_push() {
    let sb = Sandbox::new();
    let repo = crate::os::canonical(&sb.clone_pair("repo")).unwrap();
    marks::mark_repo(&sb.state, repo.to_str().unwrap()).unwrap();
    let def = Definition {
        name: NAME.into(),
        command: "git push origin HEAD:refs/heads/leaked".into(),
        agents: Agents::Start,
        ..Default::default()
    };
    save(&sb.state, &repo, &def).unwrap();
    let head = sb.git(&repo, &["rev-parse", "HEAD"]);
    let ran = run_once_on(&sb.state, &repo, "main", &head, "push", &Cancel::default());
    let report = ran.unwrap();
    assert_ne!(report.exit_code, Some(0));
    let log = fs::read_to_string(report.log_path).unwrap();
    assert!(log.contains("transport 'file' not allowed"), "{log}");
    let origin = sb.path("origin.git");
    let refs = sb.git(&origin, &["for-each-ref", "--format=%(refname)"]);
    assert_eq!(refs, "refs/heads/main");
}

#[test]
fn a_check_runs_only_on_a_trusted_checkout_and_respects_agent_access() {
    let sb = Sandbox::new();
    let main = sb.clone_pair("repo");
    let checkout = sb.path("linked");
    let main = crate::os::canonical(&main).unwrap();
    sb.git(
        &main,
        &["worktree", "add", "-b", "topic", checkout.to_str().unwrap()],
    );
    let mut def = Definition {
        name: NAME.into(),
        command: "echo checked>gate-ran".into(),
        agents: Agents::Start,
        ..Default::default()
    };
    save(&sb.state, &main, &def).unwrap();
    let check = || run(&sb.state, &checkout, sb.state.ops.id());
    let marker = checkout.join("gate-ran");
    assert!(
        check()
            .unwrap_err()
            .to_string()
            .contains("Agents may not work here")
    );
    assert!(start(&sb.state, &checkout, &def, |_| {}).is_err());
    marks::mark_repo(&sb.state, main.to_str().unwrap()).unwrap();
    sb.git(&checkout, &["config", "branch.topic.remote", "origin"]);
    sb.git(
        &checkout,
        &["config", "branch.topic.merge", "refs/pull/5/head"],
    );
    assert!(
        check()
            .unwrap_err()
            .to_string()
            .contains("refs/pull/5/head")
    );
    sb.git(&checkout, &["config", "--unset", "branch.topic.merge"]);
    sb.git(&checkout, &["checkout", "--detach", "HEAD"]);
    assert!(check().unwrap_err().to_string().contains("detached HEAD"));
    sb.git(&checkout, &["checkout", "topic"]);
    def.agents = Agents::Read;
    save(&sb.state, &checkout, &def).unwrap();
    assert!(
        check()
            .unwrap_err()
            .to_string()
            .contains("The owner closed check to agents")
    );
    assert!(!marker.exists());

    def.agents = Agents::Start;
    save(&sb.state, &checkout, &def).unwrap();
    let op = sb.state.ops.id();
    sb.state.ops.cancel(op);
    assert!(matches!(
        run(&sb.state, &checkout, op),
        Err(Error::Cancelled)
    ));
    assert!(!marker.exists());
    assert_eq!(check().unwrap().exit_code, Some(0));
    assert!(marker.exists());
}

#[test]
fn a_damaged_record_of_a_check_asks_for_another_run() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    marks::mark_repo(&sb.state, repo.to_str().unwrap()).unwrap();
    let def = Definition {
        name: NAME.into(),
        command: "exit 0".into(),
        agents: Agents::Start,
        ..Default::default()
    };
    save(&sb.state, &repo, &def).unwrap();
    run(&sb.state, &repo, sb.state.ops.id()).unwrap();
    let head = sb.git(&repo, &["rev-parse", "HEAD"]);
    let status = || status(&sb.state, &repo, "main", &head);
    assert_eq!(status(), Ok(Status::Passed));
    let latest = log_dir(&sb.state, &repo).unwrap().join("latest.json");
    fs::write(latest, "{").unwrap();
    assert_eq!(status(), Ok(Status::Needed));
}

#[test]
fn a_failed_check_reports_early_failures_and_keeps_the_redacted_log() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    let name = repo.to_str().unwrap();
    marks::mark_repo(&sb.state, name).unwrap();
    crate::secrets::save(
        &sb.state,
        "gate",
        &[("CHECK_SECRET".into(), "gate-token-981".into())],
    )
    .unwrap();
    let noise = "routine progress ".repeat(6);
    let command = if cfg!(windows) {
        format!(
            "echo ordinary start\r\necho error: %CHECK_SECRET%\r\necho   at test.rs:3\r\n\
             for /L %%i in (1,1,2200) do @echo {noise}\r\necho ordinary end\r\nexit /b 7"
        )
    } else {
        format!(
            "echo 'ordinary start'; echo \"error: $CHECK_SECRET\"; echo '  at test.rs:3'; \
             i=0; while [ \"$i\" -lt 2200 ]; do echo '{noise}'; i=$((i+1)); done; \
             echo 'ordinary end'; exit 7"
        )
    };
    let mut def = Definition {
        name: NAME.into(),
        command,
        profile: Some("gate".into()),
        agents: Agents::Start,
        ..Default::default()
    };
    save(&sb.state, &repo, &def).unwrap();
    let check = run(&sb.state, &repo, sb.state.ops.id()).unwrap();
    assert_eq!(check.exit_code, Some(7));
    assert!(
        check.summary.contains("error: [redacted]"),
        "{}",
        check.summary
    );
    assert!(check.summary.contains("at test.rs:3"));
    assert!(!check.summary.contains("ordinary") && !check.summary.contains("routine"));
    let full = fs::read_to_string(&check.log_path).unwrap();
    assert!(full.contains("ordinary start") && full.contains("ordinary end"));
    assert_eq!(
        full.lines()
            .filter(|l| l.starts_with("routine progress"))
            .count(),
        2200
    );
    assert!(!full.contains("gate-token-981"));
    let head = sb.git(&repo, &["rev-parse", "HEAD"]);
    let (seen, log_id) = status_with_log(&sb.state, &repo, "main", &head).unwrap();
    assert!(matches!(seen, Status::Failed(_)));
    assert_eq!(log_id.as_deref(), Some(check.log_id.as_str()));
    let first = log(&sb.state, &repo, &check.log_id, 0).unwrap();
    let mut offset = first.next_offset;
    let mut pages = first.text;
    assert!(offset.is_some());
    while let Some(next) = offset {
        let page = log(&sb.state, &repo, &check.log_id, next).unwrap();
        assert!(page.next_offset.is_none_or(|end| end > next));
        pages.push_str(&page.text);
        offset = page.next_offset;
    }
    assert_eq!(pages, full);
    assert!(log(&sb.state, &repo, "../settings.json", 0).is_err());
    def.agents = Agents::Closed;
    save(&sb.state, &repo, &def).unwrap();
    assert!(log(&sb.state, &repo, &check.log_id, 0).is_err());
    assert!(
        owner_log(&sb.state, &repo, &check.log_id, 0)
            .unwrap()
            .text
            .contains("ordinary start")
    );
    assert!(owner_log(&sb.state, &repo, "../settings.json", 0).is_err());
}

#[test]
fn summary_keeps_tracebacks_and_bounds_unrecognized_output() {
    let cancel = Cancel::default();
    let text = b"spinning\nTraceback (most recent call last):\n\
                 \x20 File \"test.py\", line 3\nValueError: bad\nfinished\n";
    let (summary, _) = summarize(&text[..], &cancel).unwrap();
    assert_eq!(
        summary,
        "Traceback (most recent call last):\n  File \"test.py\", line 3\nValueError: bad"
    );
    let go = b"panic: bad\ngoroutine 7 [running]:\npkg.test()\n\tcheck.go:3\nfinished\n";
    let (summary, _) = summarize(&go[..], &cancel).unwrap();
    assert!(summary.contains("pkg.test()\n\tcheck.go:3"));
    assert!(!summary.contains("finished"));
    let line = format!("{}\n", "é".repeat(600));
    let verbose = format!("old\n{}last\n", line.repeat(13));
    let (tail, _) = summarize(verbose.as_bytes(), &cancel).unwrap();
    assert!(tail.ends_with("\nlast") && !tail.contains("old"));
    assert!(tail.len() < SUMMARY);
}

#[test]
fn the_failing_set_ignores_order_repetition_and_test_runner_timing() {
    let failures = |log: &str| summarize(log.as_bytes(), &Cancel::default()).unwrap().1;
    let first = failures(
        "test first ... FAILED\n--- FAIL: second (0.01s)\ntest result: FAILED. finished in 0.02s\n",
    );
    assert!(first.is_some());
    assert_eq!(
        first,
        failures(
            "--- FAIL: second (0.07s)\nassertion failed: 123\ntest first ... FAILED\ntest first ... FAILED\n"
        )
    );
    assert_ne!(first, failures("test first ... FAILED\n"));
    assert_eq!(failures("no diagnostics\n"), None);
    let truncated = format!("{}test first ... FAILED\n", "error: noisy\n".repeat(1024));
    assert_eq!(failures(&truncated), failures("test first ... FAILED\n"));
}

#[test]
fn a_review_check_that_dirties_the_worktree_fails_while_an_agent_check_reports() {
    let sb = Sandbox::new();
    let repo = crate::os::canonical(&sb.clone_pair("repo")).unwrap();
    marks::mark_repo(&sb.state, repo.to_str().unwrap()).unwrap();
    let def = Definition {
        name: NAME.into(),
        command: "echo dirty>made.txt".into(),
        agents: Agents::Start,
        ..Default::default()
    };
    save(&sb.state, &repo, &def).unwrap();
    let err = run_for_review(&sb.state, (&repo).into(), &Cancel::default())
        .unwrap_err()
        .to_string();
    assert!(err.contains("changed files in the worktree"), "{err}");
    assert!(err.contains("made.txt"), "{err}");
    let head = sb.git(&repo, &["rev-parse", "HEAD"]);
    assert_eq!(status(&sb.state, &repo, "main", &head), Ok(Status::Needed));
    let report = run(&sb.state, &repo, sb.state.ops.id()).unwrap();
    assert_eq!(report.exit_code, Some(0));
}

#[test]
fn summarize_ignores_zero_failed_lines_like_failed_lines() {
    let mut log = String::new();
    for i in 0..160 {
        log.push_str(&format!(
            "test result: ok. {i} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n"
        ));
    }
    log.push_str("error: real failure\n");
    assert_eq!(failed_lines(log.lines()), vec![160]);
    let (summary, _) = summarize(log.as_bytes(), &Cancel::default()).unwrap();
    assert!(!summary.contains("0 failed"), "{summary}");
    assert!(summary.contains("error: real failure"), "{summary}");
}

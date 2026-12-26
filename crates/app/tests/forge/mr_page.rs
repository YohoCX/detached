//! Merge request page overview, reviews, threads, tabs, and inline diff comment tests.

use super::*;

const GH_PR: &str = "/ghe/api/v3/repos/owner/app/pulls/1";

#[gpui_kit::test]
fn gitlab_overview_comment_approve_squash_merge(cx: &mut TestAppContext) {
    let (mut app, forge, seed) = open_forge(cx);
    let cx = &mut app;
    let head = seed.projects[0].mrs[0].head_sha.clone();
    let note = (("thread", 0usize), ("note", 0usize));
    let mr_state = |cx: &mut VisualTestContext| {
        let approve = cx
            .find("mr.approve")
            .map(|e| (e.label().map(str::to_owned), e.disabled()));
        let submit = cx.find("merge.open").map(|e| e.disabled());
        let writes: Vec<_> = forge
            .writes()
            .into_iter()
            .map(|w| (w.method, w.path, w.body))
            .collect();
        format!(
            "state={:?}, approve={approve:?}, submit={submit:?}, note={:?}, writes={writes:?}",
            label(cx, "mr.state"),
            label_in(cx, note.0, note.1),
        )
    };
    open_mr(cx, "gitlab");
    assert_eq!(label(cx, "mr.number").as_deref(), Some("!1"));
    assert_eq!(label(cx, "mr.title").as_deref(), Some("Add feature"));
    let gitlab = repo_path(cx, "gitlab");
    assert_eq!(
        label(cx, mr_tab_id(&gitlab, 1)).as_deref(),
        Some("gitlab · !1 Add feature")
    );
    assert_eq!(label(cx, "mr.state").as_deref(), Some("open"));
    let description = label(cx, "mr.description").unwrap();
    assert!(description.contains("Adds the feature."), "{description}");
    assert_eq!(label(cx, "merge.status").as_deref(), Some("Ready to merge"));
    assert!(cx.find(("thread", 0usize)).is_none());

    click_in(cx, "mr.comment", "thread.text");
    cx.input("Looks good");
    click_in(cx, "mr.comment", "thread.send");
    let notes = format!("{GL_MR}/notes");
    wait_until_or(
        cx,
        |_| sent(&forge, "POST", &notes, json!({ "body": "Looks good" })),
        mr_state,
    );
    // Detail reloads on On::Mrs before MrPage::act clears busy, so wait for buttons to re-enable.
    wait_until_or(
        cx,
        |cx| {
            label_in(cx, note.0, note.1).as_deref() == Some("Looks good")
                && cx
                    .find("mr.approve")
                    .is_some_and(|e| e.disabled() != Some(true))
        },
        mr_state,
    );

    cx.click("mr.approve");
    wait_until_or(
        cx,
        |cx| {
            cx.find("mr.approve")
                .is_some_and(|e| e.label() == Some("Unapprove") && e.disabled() != Some(true))
        },
        mr_state,
    );
    assert!(wrote(
        &forge,
        &format!("{GL_MR}/approve"),
        Some(json!({"sha": head}))
    ));
    let approved = label(cx, "mr.approved");
    assert_eq!(approved.as_deref(), Some("Approved by tester"));

    let picked = |cx: &mut VisualTestContext| {
        let squash = find_in(cx, "merge.method", ("option", 1usize)).and_then(|e| e.checked());
        (squash, cx.find("merge.delete").and_then(|e| e.checked()))
    };
    let pick = |cx: &mut VisualTestContext| {
        cx.click("merge.open");
        click_in(cx, "merge.method", ("option", 1usize));
        cx.click("merge.delete");
        assert_eq!(picked(cx), (Some(true), Some(true)));
    };
    pick(cx);
    cx.click("merge.cancel");
    assert!(cx.find("merge.sheet").is_none());
    cx.click("merge.open");
    assert_eq!(
        picked(cx),
        (Some(false), Some(false)),
        "the choices go with the sheet"
    );
    cx.press("escape");
    assert!(cx.find("merge.sheet").is_none(), "Escape closes the sheet");
    pick(cx);
    assert_eq!(label(cx, "merge.submit").as_deref(), Some("Merge"));
    cx.click("merge.submit");
    let merge = json!({ "squash": true, "should_remove_source_branch": true, "sha": head });
    let path = format!("{GL_MR}/merge");
    wait_until_or(cx, |_| sent(&forge, "PUT", &path, merge.clone()), mr_state);
    wait_until_or(
        cx,
        |cx| label(cx, "mr.state").as_deref() == Some("merged"),
        mr_state,
    );
    assert!(cx.find("merge.open").is_none() && cx.find("mr.more").is_none());
}

#[gpui_kit::test]
fn gitlab_reviewer_can_request_changes_without_posting_a_note(cx: &mut TestAppContext) {
    let (mut app, forge, mut seed) = open_forge(cx);
    seed.projects[0].mrs[0].author = "author".into();
    forge.reset(seed);
    let cx = &mut app;
    open_mr(cx, "gitlab");
    cx.click("mr.approve");
    wait_until(cx, |cx| {
        label(cx, "mr.approve").as_deref() == Some("Unapprove")
    });
    cx.click("mr.request_changes");
    wait_until(cx, |cx| {
        label(cx, "mr.approve").as_deref() == Some("Approve")
    });
    let writes = forge.writes();
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[1].path, "/gitlab/api/graphql");
    assert_eq!(
        writes[1].body["variables"],
        json!({
            "input": {"projectPath": "group/app", "iid": "1"}
        })
    );
}

#[gpui_kit::test]
fn github_request_changes_needs_text_approve_merge(cx: &mut TestAppContext) {
    let (mut app, forge, seed) = open_forge(cx);
    let cx = &mut app;
    let head = seed.projects[1].mrs[0].head_sha.clone();
    let reviews = format!("{GH_PR}/reviews");
    open_mr(cx, "github");
    assert_eq!(label(cx, "mr.number").as_deref(), Some("#1"));
    let posted = |forge: &Forge| forge.writes().iter().filter(|w| w.path == reviews).count();

    // A click that started an action would leave the page busy, so the next one would hang.
    cx.click("mr.request_changes");
    type_into(cx, "mr.review", "Please split this");
    cx.click("mr.request_changes");
    let body = json!({ "event": "REQUEST_CHANGES", "body": "Please split this" });
    wait_until(cx, |_| sent(&forge, "POST", &reviews, body.clone()));
    assert_eq!(posted(&forge), 1, "Request changes needs a text");
    let note = (("thread", 0usize), ("note", 0usize));
    wait_until(cx, |cx| {
        label_in(cx, note.0, note.1).as_deref() == Some("Please split this")
    });
    settle(cx);
    cx.click("mr.request_changes");

    cx.click("mr.approve");
    wait_until(cx, |cx| {
        label(cx, "mr.approved").as_deref() == Some("Approved by tester")
    });
    assert!(sent(
        &forge,
        "POST",
        &reviews,
        json!({ "event": "APPROVE", "commit_id": head })
    ));
    assert_eq!(
        posted(&forge),
        2,
        "the text cleared, so Request changes is off"
    );
    assert!(
        cx.find("mr.approve").is_none(),
        "Approve hides once approved"
    );

    cx.click("merge.open");
    cx.click("merge.submit");
    let merge = json!({ "merge_method": "merge", "sha": head });
    wait_until(cx, |_| {
        sent(&forge, "PUT", &format!("{GH_PR}/merge"), merge.clone())
    });
    wait_until(cx, |cx| label(cx, "mr.state").as_deref() == Some("merged"));
}

#[gpui_kit::test]
fn replies_and_resolves_a_gitlab_thread(cx: &mut TestAppContext) {
    let (mut app, forge, seed) = open_forge(cx);
    let cx = &mut app;
    show(cx, "gitlab");
    let (core, repo) = cx.workspace(|w, cx| {
        (
            kernel::core(cx).clone(),
            w.view(cx).current().unwrap().to_string(),
        )
    });
    let comment = MrAction::LineComment {
        body: "Why?".into(),
        path: "README.md".into(),
        old_path: "README.md".into(),
        old_line: None,
        new_line: Some(3),
        base_sha: seed.projects[0].mrs[0].base_sha.clone(),
        start_sha: seed.projects[0].mrs[0].base_sha.clone(),
        head_sha: seed.projects[0].mrs[0].head_sha.clone(),
    };
    api::mr_action(&core, &repo, 1, &comment).unwrap();
    open_mr(cx, "gitlab");
    let th = ("thread", 0usize);
    assert_eq!(
        label_in(cx, th, "thread.where").as_deref(),
        Some("README.md:3")
    );
    assert!(find_in(cx, th, "thread.outdated").is_none());
    assert_eq!(label_in(cx, th, ("note", 0usize)).as_deref(), Some("Why?"));

    click_in(cx, th, "thread.reply");
    assert!(find_in(cx, th, "thread.text").is_some());
    cx.press("escape");
    assert!(
        find_in(cx, th, "thread.text").is_none(),
        "Escape closes a reply"
    );
    click_in(cx, th, "thread.reply");
    let answer = "Because the seed is shared.\nThe other case remains independent.";
    cx.input(answer);
    cx.press("escape");
    assert_eq!(
        label_in(cx, th, "thread.reply").as_deref(),
        Some("Resume reply")
    );
    click_in(cx, th, "thread.reply");
    cx.press("secondary-enter");
    let reply = json!({ "body": answer });
    wait_until(cx, |_| {
        sent(
            &forge,
            "POST",
            &format!("{GL_MR}/discussions/1001/notes"),
            reply.clone(),
        )
    });
    wait_until(cx, |cx| {
        label_in(cx, th, ("note", 1usize)).as_deref() == Some(answer)
    });
    settle(cx);
    assert!(
        find_in(cx, th, "thread.text").is_none(),
        "a sent reply closes"
    );

    let resolve = format!("{GL_MR}/discussions/1001");
    click_in(cx, th, "thread.resolve");
    wait_until(cx, |cx| find_in(cx, th, "thread.resolved").is_some());
    assert!(sent(&forge, "PUT", &resolve, json!({ "resolved": true })));
    assert_eq!(
        label_in(cx, th, "thread.resolved").as_deref(),
        Some("Why?"),
        "one line"
    );
    assert!(find_in(cx, th, ("note", 0usize)).is_none());
    click_in(cx, th, "thread.resolved");
    click_in(cx, th, "thread.hide");
    assert!(find_in(cx, th, ("note", 0usize)).is_none());
    click_in(cx, th, "thread.resolved");
    assert!(find_in(cx, th, ("note", 1usize)).is_some());
    assert_eq!(
        label_in(cx, th, "thread.resolve").as_deref(),
        Some("Unresolve")
    );
    // The thread is busy until the page's reload has been handed back.
    settle(cx);
    click_in(cx, th, "thread.resolve");
    wait_until(cx, |cx| {
        label_in(cx, th, "thread.resolve").as_deref() == Some("Resolve")
    });
    assert!(find_in(cx, th, "thread.hide").is_none());
    assert!(sent(&forge, "PUT", &resolve, json!({ "resolved": false })));
}

#[gpui_kit::test]
fn draft_close_and_reopen(cx: &mut TestAppContext) {
    let (mut app, forge, _) = open_forge(cx);
    let cx = &mut app;
    open_mr(cx, "gitlab");
    assert!(cx.find("mr.draft_pill").is_none());
    cx.click("mr.more");
    cx.click("mr.set_draft");
    wait_until(cx, |cx| cx.find("mr.draft_pill").is_some());
    assert!(sent(
        &forge,
        "PUT",
        GL_MR,
        json!({ "title": "Draft: Add feature" })
    ));
    assert_eq!(label(cx, "mr.title").as_deref(), Some("Add feature"));
    cx.click("mr.more");
    assert_eq!(label(cx, "mr.set_draft").as_deref(), Some("Mark as ready"));
    cx.press("escape");
    let status = label(cx, "merge.status");
    assert_eq!(status.as_deref(), Some("Cannot merge: it is a draft"));

    // Reopen brings it back, so Close does not ask.
    cx.click("mr.more");
    cx.click("mr.close");
    wait_until(cx, |cx| label(cx, "mr.state").as_deref() == Some("closed"));
    assert!(sent(
        &forge,
        "PUT",
        GL_MR,
        json!({ "state_event": "close" })
    ));
    assert!(cx.find("merge.status").is_none() && cx.find("mr.more").is_none());
    cx.click("mr.reopen");
    wait_until(cx, |cx| label(cx, "mr.state").as_deref() == Some("open"));
    assert!(sent(
        &forge,
        "PUT",
        GL_MR,
        json!({ "state_event": "reopen" })
    ));
    assert!(cx.find("mr.reopen").is_none());
}

#[gpui_kit::test]
fn a_failed_action_shows_until_dismissed(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge(cx);
    let cx = &mut app;
    open_mr(cx, "gitlab");
    let (core, repo) = cx.workspace(|w, cx| {
        (
            kernel::core(cx).clone(),
            w.view(cx).current().unwrap().to_string(),
        )
    });
    api::mr_action(&core, &repo, 1, &MrAction::Close).unwrap();
    cx.click("merge.open");
    cx.click("merge.submit");
    wait_until(cx, |cx| cx.find("mr.failure").is_some());
    let failure = label(cx, "mr.failure").unwrap();
    assert!(failure.contains("405"), "{failure}");
    wait_until(cx, |cx| label(cx, "mr.state").as_deref() == Some("closed"));
    cx.click("mr.dismiss");
    assert!(cx.find("mr.failure").is_none());
}

#[gpui_kit::test]
fn the_pipelines_tab_lists_the_mr_heads_pipelines(cx: &mut TestAppContext) {
    let (mut app, forge, _) = open_forge_setup(cx, |_, _, seed| {
        let base = seed.projects[0].mrs[0].base_sha.clone();
        seed.projects[0].pipelines.push(Pipeline {
            id: 150,
            r#ref: "main".into(),
            sha: base,
            status: Status::Success,
            jobs: vec![],
            source: None,
        });
    });
    let cx = &mut app;
    open_mr(cx, "gitlab");
    // The header's pipeline opens the tab, and the header stays on it.
    cx.click("mr.pipeline");
    wait_until(cx, |cx| label(cx, ("pipeline", 100u64)).is_some());
    assert!(label(cx, "mr.meta").is_some_and(|m| m.contains(" → ")));
    assert!(
        cx.find(("pipeline", 150u64)).is_none(),
        "main's pipeline is not the MR's"
    );
    assert!(cx.find("pipelines.run").is_none() && cx.find("pipelines.branch").is_none());
    let requests = || requested(&forge, &format!("{GL_MR}/pipelines"));
    assert_eq!(requests(), 1);
    wait_until(cx, |cx| cx.find(("job", 101u64)).is_some());
    open_tab(cx, "bottom.Pipelines");
    cx.click("pipelines.branch");
    pick_branch(cx, "All branches");
    let gitlab = repo_path(cx, "gitlab");
    cx.click(mr_tab_id(&gitlab, 1));
    assert!(cx.find(("job", 101u64)).is_some());
    assert_eq!(requests(), 1);
    click_in(cx, "mr.tabs", ("option", 0usize));
    assert!(cx.find(("pipeline", 100u64)).is_none());
    assert!(cx.find("mr.description").is_some());
}

#[gpui_kit::test]
fn the_changes_tab_lists_files_by_path_with_thread_badges(cx: &mut TestAppContext) {
    let (mut app, _forge, seed) = open_forge(cx);
    let cx = &mut app;
    show(cx, "gitlab");
    let (core, repo) = cx.workspace(|w, cx| {
        (
            kernel::core(cx).clone(),
            w.view(cx).current().unwrap().to_string(),
        )
    });
    let head = &seed.projects[0].mrs[0].head_sha;
    let comment = |old_line, new_line| MrAction::LineComment {
        body: "Hm".into(),
        path: "README.md".into(),
        old_path: "README.md".into(),
        old_line,
        new_line,
        base_sha: seed.projects[0].mrs[0].base_sha.clone(),
        start_sha: seed.projects[0].mrs[0].base_sha.clone(),
        head_sha: head.clone(),
    };
    for c in [comment(None, Some(3)), comment(Some(5), Some(5))] {
        api::mr_action(&core, &repo, 1, &c).unwrap();
    }
    open_mr(cx, "gitlab");
    click_in(cx, "mr.tabs", ("option", 2usize));
    wait_until(cx, |cx| label(cx, "mr.files_head").is_some());
    assert_eq!(label(cx, "mr.files_head").as_deref(), Some("3 files"));
    let files: Vec<_> = (0..3usize).map(|i| label(cx, ("file", i))).collect();
    let files: Vec<_> = files.iter().map(|f| f.as_deref().unwrap()).collect();
    assert_eq!(files, ["added.txt", "README.md", "src/new.ts"]);
    let readme = ("file", 1usize);
    assert_eq!(label_in(cx, readme, "count").as_deref(), Some("2"));
    assert!(find_in(cx, ("file", 2usize), "count").is_none());
    let selected = |cx: &mut VisualTestContext, n: usize| {
        cx.find(("file", n)).unwrap().selected() == Some(true)
    };
    assert!(selected(cx, 0), "the first file shows at once");
    assert!(cx.find("mr.moved").is_none());

    cx.click(readme);
    assert!(selected(cx, 1));
    cx.press("down");
    assert!(selected(cx, 2) && !selected(cx, 1));
    cx.press("up");
    assert!(selected(cx, 1));
    // Refresh drops the resolved files at once, so they show again only once resolved anew.
    cx.click("mr.refresh");
    wait_until(cx, |cx| label(cx, "mr.files_head").is_some());
    assert!(selected(cx, 1), "kept");
}

#[gpui_kit::test]
fn the_mr_diff_allows_switching_to_unified(cx: &mut TestAppContext) {
    let (mut app, _forge, _seed) = open_forge(cx);
    let cx = &mut app;
    open_mr(cx, "gitlab");
    click_in(cx, "mr.tabs", ("option", 2usize));
    wait_until(cx, |cx| label(cx, "mr.files_head").is_some());
    cx.click(("file", 1usize));
    wait_until(cx, |cx| {
        find_in(cx, "diff.mode", ("option", 1usize)).is_some()
    });
    // A narrow one begins in one column, whatever a wide one has.
    let unified = |cx: &mut VisualTestContext| {
        find_in(cx, "diff.mode", ("option", 1usize)).and_then(|e| e.checked())
    };
    for (width, wanted) in [
        (1900., Some(false)),
        (900., Some(true)),
        (1900., Some(false)),
    ] {
        cx.simulate_resize(gpui_kit::size(px(width), px(900.)));
        wait_until(cx, |cx| unified(cx) == wanted);
    }
    click_in(cx, "diff.mode", ("option", 1usize));
    assert_eq!(
        find_in(cx, "diff.mode", ("option", 1usize)).and_then(|e| e.checked()),
        Some(true)
    );
    assert_eq!(
        cx.update(|_, cx| kernel::ui_state::get::<bool>("viewer.sideBySide", cx)),
        Some(false)
    );
}

#[gpui_kit::test]
fn the_commits_tab_lists_the_range_and_shows_details(cx: &mut TestAppContext) {
    let (mut app, _forge, seed) = open_forge(cx);
    let cx = &mut app;
    let head = &seed.projects[1].mrs[0].head_sha;
    open_mr(cx, "github");
    click_in(cx, "mr.tabs", ("option", 1usize));
    let first = ("commit", 0usize);
    wait_until(cx, |cx| cx.find(first).is_some());
    let want = format!("{} feature work", &head[..8]);
    assert_eq!(label(cx, first), Some(want));
    assert!(
        cx.find(("commit", 1usize)).is_none(),
        "only the MR's commit"
    );
    assert_eq!(cx.find(first).unwrap().selected(), Some(true));
    wait_until(cx, |cx| {
        label(cx, "details.head").as_deref() == Some("3 files")
    });
    let subject = label(cx, "details.subject");
    assert_eq!(subject.as_deref(), Some("feature work"));
}

#[gpui_kit::test]
fn a_head_missing_here_is_fetched_and_its_failure_shows(cx: &mut TestAppContext) {
    let (mut app, forge, mut seed) = open_forge(cx);
    let cx = &mut app;
    seed.projects[0].mrs[0].head_sha = "0123456789abcdef0123456789abcdef01234567".into();
    forge.reset(seed);
    open_mr(cx, "gitlab");
    click_in(cx, "mr.tabs", ("option", 1usize));
    wait_until(cx, |cx| {
        label(cx, "mr.refs").is_some_and(|l| l != "Loading…")
    });
    let error = label(cx, "mr.refs").unwrap();
    assert_eq!(error, "the remote is unreachable");
    assert!(cx.activity(|a, _| a.log.iter().any(|entry| {
        entry.level == kernel::activity::Level::Error
            && entry.text.contains("/gitlab/group/app.git")
    })));
    assert!(cx.find(("commit", 0usize)).is_none());
}

#[gpui_kit::test]
fn gitlab_line_comments_go_under_their_lines_and_into_activity(cx: &mut TestAppContext) {
    let (mut app, forge, seed) = open_forge(cx);
    let cx = &mut app;
    let m = &seed.projects[0].mrs[0];
    let discussions = format!("{GL_MR}/discussions");
    let position = |old: Option<u32>, new: u32| {
        let mut p = json!({
            "position_type": "text", "base_sha": m.base_sha, "start_sha": m.base_sha,
            "head_sha": m.head_sha, "old_path": "README.md", "new_path": "README.md", "new_line": new,
        });
        if let Some(old) = old {
            p["old_line"] = old.into();
        }
        p
    };
    open_mr(cx, "gitlab");
    open_file(cx, 1);

    comment_at(cx, "new", 3, "Changed line");
    cx.press("secondary-enter");
    let body = json!({ "body": "Changed line", "position": position(None, 3) });
    wait_until(cx, |_| sent(&forge, "POST", &discussions, body.clone()));
    let zone = |cx: &mut VisualTestContext| label_in(cx, "mr.diff", ("note", 0usize));
    let draft = |cx: &mut VisualTestContext| find_in(cx, "mr.diff", "thread.text").is_some();
    wait_until(cx, |cx| {
        zone(cx).as_deref() == Some("Changed line") && !draft(cx)
    });
    let line =
        |cx: &mut VisualTestContext, n: usize| cx.find(diff_line("new", n)).unwrap().bounds();
    let note = find_in(cx, "mr.diff", ("note", 0usize)).unwrap().bounds();
    assert!(line(cx, 3).bottom() <= note.top() && note.bottom() <= line(cx, 4).top());

    comment_at(cx, "new", 7, "Dropped");
    cx.press("escape");
    assert!(!draft(cx), "Escape hides the saved draft");
    hover(cx, "new", 7);
    cx.click("diff.add");
    assert_eq!(
        label_in(cx, "mr.diff", "thread.cancel").as_deref(),
        Some("Discard draft")
    );
    click_in(cx, "mr.diff", "thread.cancel");
    hover(cx, "new", 7);
    cx.click("diff.add");
    assert_eq!(
        label_in(cx, "mr.diff", "thread.cancel").as_deref(),
        Some("Cancel")
    );
    cx.press("escape");
    assert!(!draft(cx));
    comment_at(cx, "old", 5, "Unchanged line");
    click_in(cx, "mr.diff", "thread.send");
    let body = json!({ "body": "Unchanged line", "position": position(Some(5), 5) });
    wait_until(cx, |_| sent(&forge, "POST", &discussions, body.clone()));

    click_in(cx, "mr.tabs", ("option", 0usize));
    let at = |cx: &mut VisualTestContext, i: usize| label_in(cx, ("thread", i), "thread.where");
    wait_until(cx, |cx| at(cx, 1).is_some());
    assert_eq!(
        [at(cx, 0), at(cx, 1)].map(|w| w.unwrap()),
        ["README.md:3", "README.md:5"]
    );
}

#[gpui_kit::test]
fn github_takes_line_comments_inside_its_hunks_only(cx: &mut TestAppContext) {
    let (mut app, forge, seed) = open_forge(cx);
    let cx = &mut app;
    let head = &seed.projects[1].mrs[0].head_sha;
    open_mr(cx, "github");
    open_file(cx, 1);
    // The hunks load after the diff.
    wait_until(cx, |cx| plus_at(cx, "new", 6));
    assert!(!plus_at(cx, "new", 20) && !plus_at(cx, "new", 7));

    open_file(cx, 2);
    wait_until(cx, |cx| plus_at(cx, "old", 8));
    assert!(!plus_at(cx, "new", 2) && !plus_at(cx, "old", 2));
    comment_at(cx, "new", 9, "In the hunk");
    click_in(cx, "mr.diff", "thread.send");
    let body = json!({
        "body": "In the hunk", "commit_id": head, "path": "src/new.ts", "line": 9, "side": "RIGHT",
    });
    wait_until(cx, |_| {
        sent(&forge, "POST", &format!("{GH_PR}/comments"), body.clone())
    });
}

#[gpui_kit::test]
fn github_submits_inline_comments_in_one_review(cx: &mut TestAppContext) {
    let (mut app, forge, seed) = open_forge(cx);
    let cx = &mut app;
    let head = &seed.projects[1].mrs[0].head_sha;
    open_mr(cx, "github");

    open_file(cx, 1);
    wait_until(cx, |cx| plus_at(cx, "new", 3));
    comment_at(cx, "new", 3, "Verify the link");
    click_in(cx, "mr.diff", "thread.queue");
    open_file(cx, 2);
    wait_until(cx, |cx| plus_at(cx, "old", 8));
    comment_at(cx, "old", 8, "Keep this context");
    click_in(cx, "mr.diff", "thread.queue");
    assert!(forge.writes().is_empty());

    cx.click("mr.review.open");
    cx.click("mr.review.discard");
    cx.click("mr.review.sure.cancel");
    assert!(cx.find("mr.review.submit").is_some(), "nothing is dropped");
    cx.press("secondary-w");
    assert_eq!(shown_mr(cx), None);
    open_mr(cx, "github");
    assert!(cx.find("mr.review.submit").is_some());
    type_into(cx, "mr.review", "Two comments");
    cx.click("mr.review.submit");
    let body = json!({
        "event": "COMMENT", "commit_id": head, "body": "Two comments",
        "comments": [
            {"body": "Verify the link", "path": "README.md", "line": 3, "side": "RIGHT"},
            {"body": "Keep this context", "path": "src/new.ts", "line": 8, "side": "LEFT"},
        ],
    });
    wait_until(cx, |_| {
        sent(&forge, "POST", &format!("{GH_PR}/reviews"), body.clone())
    });
    wait_until(cx, |cx| cx.find("mr.review.submit").is_none());
    assert_eq!(forge.writes().len(), 1);
    wait_until(cx, |cx| {
        label_in(cx, ("thread", 1usize), "thread.where").is_some()
    });
}

#[gpui_kit::test]
fn a_closed_mr_takes_no_line_comments(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge(cx);
    let cx = &mut app;
    open_mr(cx, "gitlab");
    open_file(cx, 1);
    assert!(plus_at(cx, "new", 3));
    let (core, repo) = cx.workspace(|w, cx| {
        (
            kernel::core(cx).clone(),
            w.view(cx).current().unwrap().to_string(),
        )
    });
    api::mr_action(&core, &repo, 1, &MrAction::Close).unwrap();
    cx.click("mr.refresh");
    wait_until(cx, |cx| label(cx, "mr.state").as_deref() == Some("closed"));
    wait_until(cx, |cx| cx.find(diff_line("new", 3)).is_some());
    assert!(!plus_at(cx, "new", 3));
}

#[gpui_kit::test]
fn the_mr_diff_takes_f7_and_go_to_line_from_the_viewer_while_shown(cx: &mut TestAppContext) {
    let (mut app, _forge, _) = open_forge(cx);
    let cx = &mut app;
    show(cx, "gitlab");
    let repo = cx.workspace(|w, cx| w.view(cx).current().unwrap().to_string());
    let readme: String = (1..=30)
        .map(|i| match i {
            3 => "line 3 changed\n".into(),
            20 | 25 => format!("line {i} edited\n"),
            _ => format!("line {i}\n"),
        })
        .collect();
    std::fs::write(std::path::Path::new(&repo).join("README.md"), readme).unwrap();
    let worktree = DiffDoc {
        repo: repo.clone(),
        path: "README.md".into(),
        orig_path: None,
        left: Side::Head,
        right: Side::Worktree,
    };
    let shown = worktree.clone();
    cx.update(|_, cx| files::show_diff(cx, shown, true));
    wait_until(cx, |cx| current_line(cx) == "line 20 edited");

    cx.workspace(|w, cx| w.show(Doc::Mr { repo, number: 1 }, cx));
    wait_until(cx, |cx| label(cx, "mr.title").is_some());
    open_file(cx, 1);
    cx.press("secondary-l");
    assert!(
        find_in(cx, "mr.diff", "viewer.goto").is_some(),
        "Go to Line in the MR's diff"
    );
    cx.input("20");
    cx.press("enter");
    assert_eq!(current_line(cx), "line 20");
    cx.press("f7");
    assert_eq!(
        current_line(cx),
        "line 3 changed",
        "wrapped to the MR's one change"
    );

    cx.update(|_, cx| files::show_diff(cx, worktree, true));
    // Showing it again reloads it, and an F7 before the load lands is lost; press until it moves.
    wait_until(cx, |cx| {
        if current_line(cx) == "line 20 edited" {
            cx.press("f7");
        }
        current_line(cx) == "line 25 edited"
    });
}

#[gpui_kit::test]
fn mr_overview_hides_empty_description_and_activity(cx: &mut TestAppContext) {
    let (mut app, forge, _seed) = open_forge_setup(cx, |_, _, seed| {
        seed.projects[0].mrs[0].description = String::new();
    });
    let cx = &mut app;
    open_mr(cx, "gitlab");

    assert!(
        cx.find("mr.description").is_none(),
        "empty MR description must not render a box"
    );
    assert!(
        cx.find("mr.activity").is_none(),
        "empty activity section must stay hidden"
    );
    let meta = label(cx, "mr.meta").unwrap();
    assert!(
        meta.contains(" → ") && !meta.contains("wants to merge"),
        "{meta}"
    );
    assert_eq!(label(cx, "mr.open").as_deref(), Some("Open in browser"));
    assert_eq!(
        cx.find("mr.open").unwrap().role(),
        Some(gpui_kit::Role::Button)
    );
    cx.update(|w, cx| w.hover("mr.open", cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(gpui_kit::base::test_support::texts(w).iter().any(|t| {
            // The button itself has no words.
            t.visible() && t.text() == "Open in browser"
        }));
    });

    click_in(cx, "mr.comment", "thread.text");
    cx.input("First note");
    click_in(cx, "mr.comment", "thread.send");
    let notes = format!("{GL_MR}/notes");
    wait_until(cx, |_| {
        sent(&forge, "POST", &notes, json!({ "body": "First note" }))
    });
    wait_until(cx, |cx| cx.find("mr.activity").is_some());
}

#[gpui_kit::test]
fn a_narrow_page_says_how_the_request_stands_under_its_title(cx: &mut TestAppContext) {
    let (mut app, _forge, _seed) = open_forge(cx);
    let cx = &mut app;
    open_mr(cx, "gitlab");
    let bounds = |cx: &mut VisualTestContext| {
        ["mr.title", "mr.state"].map(|id| cx.find(id).map(|e| e.bounds()))
    };
    let under = |cx: &mut VisualTestContext| match bounds(cx) {
        [Some(title), Some(state)] => Some(state.top() >= title.bottom()),
        _ => None,
    };
    for (width, wanted) in [(1400., false), (440., true)] {
        cx.simulate_resize(gpui_kit::size(px(width), px(800.)));
        wait_until_or(
            cx,
            |cx| under(cx) == Some(wanted),
            |cx| format!("{width}: {:?}", bounds(cx)),
        );
    }
    assert_reachable(cx, "mr.pipeline");
    cx.click("mr.pipeline");
    cx.click("mr.more");
    cx.click("mr.close");
    wait_until(cx, |cx| label(cx, "mr.state").as_deref() == Some("closed"));
}

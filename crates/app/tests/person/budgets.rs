//! What the app may cost: how often it runs git when nothing happens, an agent works or a page
//! opens.

use detached_core::git::patch::FilePatch;
use detached_core::jira;
use detached_core::processes::{self, Definition};
use detached_core::sessions;
use detached_core::types::Side;
use detached_forge_fake::{JiraSeed, Kind, Status};
use kernel::doc::DiffDoc;
use kernel::plugins::files::PrivateGroup;
use kernel::ports::Port;
use kernel::repo::Repo;
use kernel::resource::find_named;
use kernel::workspace::Workspace;

use crate::common;
use crate::common::mission::topic;
use crate::hand::{Person, Place, everywhere};
use crate::work::begins_to;

/// Does it and waits for the end; git may run `most` times.
#[track_caller]
fn costs(me: &mut Person, most: usize, does: impl FnOnce(&mut Person)) {
    let before = me.gits().len();
    does(me);
    me.stands_still_for(1500);
    let ran = me.gits().split_off(before);
    let all = ran.join("\n");
    assert!(ran.len() <= most, "{} of {most}:\n{all}", ran.len());
}

everywhere!(git_runs_no_more_often_than_it_has_to, |place| {
    let me = &mut begins_to(place, "Mend it\nfake: say Mended", "{}");
    me.sees("Mended");
    me.comes_to_rest();
    me.waits(60);
    me.stands_still_for(1500);
    // The other machine has a window of its own; its Home asks for merge requests each minute, and
    // for the ones of its two branches each five.
    let asks = if place == Place::OtherMachine { 12 } else { 0 };
    costs(me, asks, |me| me.waits(60));
    // 35, and a round more on a machine that stands still between two writes.
    costs(me, 65, |me| {
        me.types("fake: write a.txt a; commit A; say Done");
        me.key("enter");
        me.sees("Done");
    });
    costs(me, 8, |me| {
        me.goes_to("Repositories");
        me.sees("web");
        me.goes_to("Home");
        me.goes_to("Repositories");
        me.sees("web");
    });
});

#[test]
fn the_palette_waits_for_a_pause_before_asking_for_files() {
    let me = &mut Person::at(Place::Here, |sb| {
        let api = common::pushed(sb, "api");
        sb.git(&api, &["checkout", "-qb", "api-next"]);
        sb.commit(&api, "next.txt", "only here\n", "Go on");
        sb.git(&api, &["checkout", "-q", "main"]);
    });
    me.goes_to("Repositories");
    me.press("api");
    me.press("Working tree");
    me.press_line("api-next");
    me.sees("next.txt");
    me.comes_to_rest();
    me.key("secondary-p");
    me.key("secondary-p");
    costs(me, 0, |me| {
        me.types("n");
        me.key("backspace");
    });
    me.types("next");
    me.sees("next.txt");
}

#[test]
fn a_save_with_twelve_missions_stays_within_budget() {
    let me = &mut Person::at(Place::Here, |sb| {
        let lines = |line: usize, words: &str| {
            (1..=20)
                .map(|n| match n == line {
                    true => format!("{words}\n"),
                    false => format!("line {n}\n"),
                })
                .collect::<String>()
        };
        let api = common::repo(sb, "api");
        sb.commit(&api, "shared.txt", &lines(0, ""), "base");
        let ws = common::mission::workspace(sb);
        for i in 0..12 {
            let name = format!("M{i:02}");
            let tree = sb.path(&name);
            let at = tree.display().to_string();
            sb.git(&api, &["worktree", "add", "-qb", &name, &at]);
            if i < 2 {
                sb.commit(&tree, "shared.txt", &lines(2, &name), &name);
            } else {
                sb.commit(&tree, &format!("peer-{i}.txt"), &name, &name);
            }
            sessions::adopt(&sb.state, &ws, &name, &[at]).unwrap();
        }
    });
    me.goes_to("M00");
    me.sees("What should we work on");
    me.sees("1 conflict in api");
    me.comes_to_rest();
    let before = me.gits().len();
    me.types("fake: in api; write a.txt a; say Done");
    me.key("enter");
    me.sees("Done");
    me.stands_still_for(1500);
    let ran = me.gits().split_off(before);
    let merges = ran.iter().filter(|c| c.contains("merge-tree")).count();
    let all = ran.join("\n");
    assert!(merges <= 4, "{merges} merge-tree runs:\n{all}");
    assert!(ran.len() <= 110, "{} of 110:\n{all}", ran.len());
}

#[test]
fn editing_an_unrelated_file_does_not_reload_open_file_or_diff_tabs() {
    let me = &mut Person::at(Place::Here, |sb| {
        let api = common::pushed(sb, "api");
        sb.commit(&api, "a.txt", "alpha\n", "add a");
        sb.commit(&api, "b.txt", "beta\n", "add b");
        std::fs::write(api.join("a.txt"), "alpha edited\n").unwrap();
        std::fs::write(api.join("b.txt"), "beta edited\n").unwrap();
    });
    me.goes_to("Repositories");
    me.press("api");
    me.press("a.txt");
    me.finds_written("alpha edited");
    me.key("secondary-d");
    me.sees("a.txt (diff)");
    me.comes_to_rest();

    let before = me.gits().len();
    me.writes("api", "b.txt", "beta edited again\n");
    let trace = me.sb.path("git.trace");
    me.comes_to("git ran after b.txt edit", |_| {
        std::fs::read_to_string(&trace).is_ok_and(|t| t.matches("built-in: ").count() > before)
    });
    me.comes_to_rest();
    let ran = me.gits().split_off(before);
    let all = ran.join("\n");
    assert!(
        ran.iter().any(|c| c.contains("status")) && !ran.iter().any(|c| c.contains("a.txt")),
        "editing b.txt should run status without reloading a.txt or its diff:\n{all}"
    );
    assert!(
        !ran.iter().any(|c| c.contains("for-each-ref")),
        "editing b.txt should not reload branches:\n{all}"
    );
}

#[test]
fn adding_a_repository_checks_only_the_picked_repo_without_git_status() {
    let me = &mut Person::at(Place::Here, |sb| {
        let api = common::pushed(sb, "api");
        let web = common::pushed(sb, "web");
        let ui = common::pushed(sb, "ui");
        let docs = common::pushed(sb, "docs");
        let ws = common::mission::workspace(sb);
        let add = |repo: &std::path::Path, dir: &str, branch: &str| {
            let at = sb.path(dir).display().to_string();
            sb.git(repo, &["worktree", "add", "-qb", branch, &at]);
            at
        };
        let work = add(&api, "work-api", "feat");
        sessions::adopt(&sb.state, &ws, "Work", &[work]).unwrap();
        let other = add(&api, "other-api", "other");
        sessions::adopt(&sb.state, &ws, "Other", &[other]).unwrap();
        add(&web, "web-feat", "feat");
        add(&ui, "ui-extra", "extra");
        add(&docs, "docs-extra", "extra");
    });
    me.press("Work");
    me.sees("What should we work on");
    me.comes_to_rest();
    let before = me.gits().len();
    me.menu_of("Work");
    me.press("Add a repository…");
    me.press("web");
    me.sees("Use the worktree at");
    me.stands_still_for(500);
    let ran = me.gits().split_off(before);
    let all = ran.join("\n");
    let statuses = ran.iter().filter(|c| c.starts_with("git status")).count();
    let worktrees = ran.iter().filter(|c| c.starts_with("git worktree")).count();
    assert_eq!(statuses, 0, "Add a repository ran git status:\n{all}");
    assert!(
        worktrees <= 2,
        "{worktrees} worktree calls for 1 picked repo:\n{all}"
    );
}

#[test]
fn connecting_to_another_machine_does_not_fetch_council_history_until_shown() {
    let mut of = None;
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        of = Some(common::mission::topic(sb, &["api"]));
        common::pushed(sb, "web");
    });
    let _topic = of;
    me.sees("Retry payments");
    me.comes_to_rest();
    let has = |cx: &gpui_kit::App, name: &str| {
        kernel::workspace::Workspace::get(cx)
            .repos()
            .iter()
            .find(|r| r.name == name)
            .and_then(|r| kernel::council::loaded_rounds(cx, &r.path))
            .is_some()
    };
    let loaded = me.cx.update(|_, cx| has(cx, "api") || has(cx, "web"));
    assert!(!loaded, "council history loaded before Councils was shown");
    me.press("Retry payments");
    me.shows_the_panel();
    me.press_tab("Mission");
    common::wait_until(&mut me.cx, |cx| cx.update(|_, cx| has(cx, "api")));
    assert!(
        !me.cx.update(|_, cx| has(cx, "web")),
        "unshown repository loaded council history"
    );
}

/// The words of a poll that finds nothing cost the server less often.
#[test]
fn home_asks_quiet_repositories_every_five_minutes() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let (forge, mut seed) = common::make_forge(sb, &sb.path("repos"));
        seed.projects[0].mrs[0].author = "maria".into();
        seed.projects[1].mrs.clear();
        forge.reset(seed);
        forge.ask_review(Kind::Gitlab, "group/app", 1, "tester");
        of = Some(forge);
    });
    let forge = of.unwrap();
    let asked = |path: &str| {
        let all = forge.requests();
        all.iter().filter(|r| r.path == path).count()
    };
    let (busy, quiet) = ("/gitlab/api/graphql", "/ghe/api/graphql");
    me.sees("Add feature");
    me.comes_to("the quiet one is not asked", |_| asked(quiet) > 0);
    me.stands_still();
    let (first, before) = (asked(busy), asked(quiet));
    for minute in 1..=4 {
        me.waits(60);
        me.comes_to("no poll in a minute", |_| asked(busy) >= first + minute);
    }
    me.stands_still();
    assert_eq!(asked(quiet), before);
    me.waits(61);
    me.comes_to("no poll in five minutes", |_| asked(quiet) > before);

    me.goes_to("History");
    me.waits(31);
    let before = asked(quiet);
    me.goes_to("Home");
    me.comes_to("Home shows what is old", |_| asked(quiet) > before);
}

#[test]
fn hidden_pages_stop_polling_and_archived_missions_drop_their_docks() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let (forge, mut seed) = common::make_forge(sb, &sb.path("repos"));
        for dir in ["repos/gitlab", "repos/github"] {
            sb.git(&sb.path(dir), &["branch", "--unset-upstream"]);
        }
        seed.projects[0].pipelines[0].status = Status::Running;
        seed.projects[0].pipelines[0].jobs[0].status = Status::Running;
        forge.reset(seed);
        let zeta = common::pushed(sb, "zeta");
        let tree = sb.path("retry").display().to_string();
        sb.git(&zeta, &["worktree", "add", "-qb", "retry", &tree]);
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        sessions::adopt(&sb.state, &ws, "Retry", &[tree]).unwrap();
        of = Some(forge);
    });
    let forge = of.unwrap();

    me.goes_to("More");
    me.goes_to("Merge requests");
    me.press("github");
    me.press("All repos");
    me.sees("gitlab · !1");
    me.goes_to("Pipelines");
    me.press("github");
    me.press("All repos");
    me.sees("feature work");

    me.goes_to("Home");
    me.stands_still();
    let before = forge.requests().len();
    me.waits(120);
    me.stands_still();
    assert_eq!(
        forge.requests().len(),
        before,
        "hidden Merge requests and Pipelines kept polling"
    );

    let hold = me.has_no_free_thread();
    me.goes_to("Merge requests");
    me.sees("gitlab · !1");
    drop(hold);
    me.waits(61);
    me.comes_to("visible Merge requests did not resume polling", |_| {
        forge.requests().len() > before
    });

    me.goes_to("Retry");
    me.shows_the_panel();
    me.press_tab("Files");
    me.press("README.md");
    me.sees("hello");
    let (ws_id, mission_id) = me.cx.read(|cx| {
        let w = Workspace::get(cx);
        (w.local_id().workspace.clone(), w.session_id().to_owned())
    });
    let held_tabs = |me: &mut Person| {
        me.cx.read(|cx| {
            detached_app::dock::tabs_of(&ws_id, cx)
                .into_iter()
                .filter(|t| t.read(cx).session.as_deref() == Some(mission_id.as_str()))
                .count()
        })
    };
    assert!(held_tabs(me) > 0);
    me.menu_of("Retry");
    me.press("Archive");
    me.sees("Retry is in History");
    me.stands_still();
    assert_eq!(
        held_tabs(me),
        0,
        "archived mission kept its dock layout mounted"
    );
}

#[test]
fn mission_services_poll_ports_only_while_seen_with_a_running_process() {
    let me = &mut Person::at(Place::Here, |sb| {
        let tree = topic(sb, &["api"]).trees.remove(0);
        let command = if cfg!(windows) {
            "ping -n 60 127.0.0.1 >NUL"
        } else {
            "sleep 60"
        };
        let worker = Definition {
            name: "worker".into(),
            command: command.into(),
            ..Default::default()
        };
        processes::save(&sb.state, &tree, &worker).unwrap();
    });
    let cx = me.cx.clone();
    let ports_at = || {
        cx.read(|cx| {
            let scope = Workspace::get(cx).scope().id().clone();
            find_named::<Vec<Port>>(cx, &scope, "ports")?.read(cx).at
        })
    };

    me.goes_to("Retry payments");
    me.shows_the_panel();
    me.press_tab("Mission");
    me.stands_still();
    me.waits(6);
    assert!(
        ports_at().is_none(),
        "mission Services polled ports with zero running processes"
    );

    me.key("secondary-6");
    me.press("Start");
    me.sees("Running");
    me.key("escape");
    me.sees("1 running");
    me.comes_to("ports did not load while service runs", |_| {
        ports_at().is_some()
    });

    me.goes_to("Home");
    me.stands_still();
    let before = ports_at();
    me.waits(9);
    me.stands_still();
    assert_eq!(
        ports_at(),
        before,
        "hidden mission Services kept polling ports"
    );

    me.goes_to("Retry payments");
    me.waits(4);
    me.comes_to("ports did not resume polling when mission returned", |_| {
        ports_at() > before
    });

    me.points_at("worker");
    me.press_by("worker", "Stop");
    me.sees_no("1 running");
    me.stands_still();
    let stopped = ports_at();
    me.waits(9);
    me.stands_still();
    assert!(
        ports_at().is_none() || ports_at() == stopped,
        "ports kept polling after service stopped"
    );
}

#[test]
fn docs_staleness_runs_git_log_only_when_head_moves_and_docs_is_seen() {
    let me = &mut Person::at(Place::Here, |sb| {
        let api = common::pushed(sb, "api");
        let doc = |p| format!("---\ncovers:\n  - {p}\n---\n# {p}\n\n## Purpose\nCovers {p}.\n");
        common::write(
            &api,
            [
                (
                    "docs/INDEX.md",
                    "- docs/a.md — src/a.rs — read when a.\n- docs/b.md — src/b.rs — read when b.\n",
                ),
                ("docs/a.md", &doc("src/a.rs")),
                ("docs/b.md", &doc("src/b.rs")),
                ("src/a.rs", "fn a() {}\n"),
                ("src/b.rs", "fn b() {}\n"),
            ],
        );
        sb.git(&api, &["add", "."]);
        sb.git(&api, &["commit", "-qm", "docs"]);
    });
    let git_logs = |me: &Person| {
        me.gits()
            .into_iter()
            .filter(|cmd| cmd.starts_with("git log "))
            .count()
    };

    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Docs");
    me.sees("Read when a.");
    me.comes_to_rest();

    let before = git_logs(me);
    me.writes("api", "src/a.rs", "fn a() { 1 }\n");
    me.comes_to_rest();
    me.comes_back();
    me.comes_to_rest();
    assert_eq!(
        git_logs(me),
        before,
        "docs ran git log when HEAD did not move"
    );

    me.goes_to("Home");
    me.stands_still();
    let away = git_logs(me);
    me.sb
        .commit(&me.sb.path("repos/api"), "src/a.rs", "fn a() { 2 }\n", "a");
    me.comes_back();
    me.comes_to_rest();
    assert!(
        git_logs(me) <= away + 1,
        "hidden Docs ran git log on commit while away"
    );

    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Docs");
    me.sees("stale");
}

#[test]
fn editing_one_file_leaves_hidden_tree_and_other_open_tabs_alone() {
    let me = &mut Person::at(Place::Here, |sb| {
        let api = common::pushed(sb, "api");
        common::write(&api, [("a.txt", "a0\n"), ("b.txt", "b0\n")]);
        sb.git(&api, &["add", "."]);
        sb.git(&api, &["commit", "-qm", "files"]);
        common::write(&api, [("a.txt", "a1\n"), ("b.txt", "b1\n")]);
    });

    me.goes_to("Repositories");
    me.press("api");
    me.press_twice("b.txt");
    me.finds_written("b1");
    me.press_twice("a.txt");
    me.finds_written("a1");
    me.key("secondary-d");
    me.sees("a.txt (diff)");
    me.sees("a0");
    me.press_tab("Files");
    me.press_tab("b.txt");
    me.finds_written("b1");
    me.comes_to_rest();

    let (scope, repo) = me.cx.read(|cx| {
        let w = Workspace::get(cx);
        (w.scope().id().clone(), w.repos()[0].path.clone())
    });
    let diff_doc = DiffDoc {
        repo: repo.clone(),
        path: "a.txt".into(),
        orig_path: None,
        left: Side::Head,
        right: Side::Worktree,
    };
    let cx = me.cx.clone();
    let tree_at = || {
        cx.read(|cx| {
            find_named::<Vec<PrivateGroup>>(cx, &scope, &format!("tree.private\0{repo}"))?
                .read(cx)
                .at
        })
    };
    let patch_at = || {
        cx.read(|cx| {
            find_named::<FilePatch>(cx, &scope, &format!("file.patch\0{diff_doc:?}"))?
                .read(cx)
                .at
        })
    };
    let tree_before = tree_at();
    let patch_before = patch_at();
    assert!(tree_before.is_some() && patch_before.is_some());

    me.waits(1);
    let before = me.gits().len();
    let task = me.cx.update(|_, cx| kernel::invalidate::status(cx, &repo));
    me.cx.foreground_executor().block_test(task);
    me.comes_to_rest();
    let ran = me.gits().split_off(before);
    assert!(
        !ran.iter().any(|c| c.contains("a.txt")),
        "On::Status reloaded unrelated a.txt:\n{}",
        ran.join("\n")
    );
    assert!(
        !ran.iter().any(|c| c.contains("b.txt")),
        "On::Status reloaded unchanged b.txt:\n{}",
        ran.join("\n")
    );
    assert_eq!(
        ran.iter().filter(|c| c.starts_with("git status")).count(),
        1,
        "On::Status reloaded tree when status did not change:\n{}",
        ran.join("\n")
    );
    assert_eq!(tree_at(), tree_before);
    assert_eq!(patch_at(), patch_before);

    let before = me.gits().len();
    me.writes("api", "b.txt", "b2\n");
    me.finds_written("b2");
    me.comes_to_rest();
    let ran = me.gits().split_off(before);
    assert!(
        !ran.iter().any(|c| c.contains("a.txt")),
        "editing b.txt reloaded unrelated a.txt:\n{}",
        ran.join("\n")
    );
    assert_eq!(tree_at(), tree_before);
    assert_eq!(patch_at(), patch_before);

    me.press("Hide the tree");
    me.stands_still();
    me.comes_to_rest();
    me.waits(1);
    me.writes("api", "c.txt", "c1\n");
    me.comes_to("status did not see c.txt", |_| {
        cx.read(|cx| {
            Repo::get(cx, &repo)
                .and_then(Repo::status)
                .is_some_and(|s| s.changes.iter().any(|c| c.path == "c.txt"))
        })
    });
    me.comes_to_rest();
    assert!(
        tree_at().is_none() || tree_at() == tree_before,
        "hidden tree reloaded when c.txt was added"
    );
    me.press("Show the tree");
    me.sees("c.txt");
}

#[test]
fn leaving_home_pauses_the_issue_menu_until_back() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let (forge, _) = common::make_forge(sb, &sb.path("repos"));
        forge.seed_jira(JiraSeed::sample());
        jira::save_account(&sb.state, crate::issues::account(&forge)).unwrap();
        of = Some(forge);
    });
    let forge = of.unwrap();
    let jira_hits = || {
        forge
            .requests()
            .into_iter()
            .filter(|r| r.path.starts_with("/jira-cloud/"))
            .count()
    };

    me.sees("From an issue");
    me.comes_to("issue menu did not load", |_| jira_hits() > 0);
    me.stands_still();

    me.goes_to("History");
    me.stands_still();
    let before = jira_hits();
    me.waits(65);
    me.comes_back();
    me.stands_still();
    assert_eq!(
        jira_hits(),
        before,
        "hidden Home Field refreshed Jira on window activation"
    );

    me.goes_to("Home");
    me.comes_to("Home did not refresh Jira on return", |_| {
        jira_hits() > before
    });
}

#[test]
fn mission_waits_for_mr_before_pipelines_and_ignores_local_commits() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let mut t = topic(sb, &["api"]);
        t.open_mr(sb, 0, 1, &[("test", Status::Success)]);
        of = Some(t);
    });
    let topic = of.unwrap();

    me.goes_to("Retry payments");
    me.shows_the_panel();
    me.press_tab("Mission");
    me.sees("Checks passed, ready to merge");
    me.stands_still();

    let reqs = topic.forge.requests();
    assert!(
        reqs.iter()
            .any(|r| r.path.ends_with("/merge_requests/1/pipelines")),
        "expected MR pipelines request: {reqs:?}"
    );
    assert!(
        !reqs
            .iter()
            .any(|r| r.path.ends_with("/pipelines") && !r.path.contains("/merge_requests/")),
        "mission fetched branch pipelines before current_mr settled: {reqs:?}"
    );

    me.comes_to_rest();
    let before = topic.forge.requests().len();
    let tree = topic.trees[0].clone();
    let tree_str = tree.display().to_string();
    me.sb.commit(&tree, "local.txt", "wip\n", "Local wip");
    let task = me
        .cx
        .update(|_, cx| kernel::invalidate::status(cx, &tree_str));
    me.cx.foreground_executor().block_test(task);
    let cx = me.cx.clone();
    me.comes_to("status did not see local commit", |_| {
        cx.read(|cx| {
            Repo::get(cx, &tree_str)
                .and_then(Repo::status)
                .is_some_and(|s| s.ahead == 1)
        })
    });
    me.comes_to_rest();
    let after = topic.forge.requests();
    assert_eq!(
        after.len(),
        before,
        "local unpushed commit hit the forge: {:?}",
        &after[before..]
    );
}

#[test]
fn a_read_only_turn_does_not_recheck_unchanged_repos() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let t = topic(sb, &["api", "web"]);
        let peer = sb.path("peer-api");
        let at = peer.display().to_string();
        sb.git(&t.repos[0], &["worktree", "add", "-qb", "peer", &at]);
        sb.commit(&peer, "src/retry.rs", "peer\n", "Peer change");
        sessions::adopt(&sb.state, &t.ws, "Peer", &[at]).unwrap();
        of = Some(t);
    });
    let _topic = of;
    me.sizes(1600., 1000.);
    me.goes_to("Retry payments");
    me.shows_the_panel();
    me.press_tab("Mission");
    me.sees("What should we work on");
    me.sees("1 conflict in api");
    me.press_field("Message");
    me.says("Start\nfake: say Ready");
    me.hears("Ready");
    me.cannot("Send");
    me.comes_to_rest();

    me.press_field("Message");
    let before = me.gits().len();
    me.says("Question\nfake: say Just answering");
    me.hears("Just answering");
    me.cannot("Send");
    me.stands_still_for(1500);
    me.comes_to_rest();
    let ran = me.gits().split_off(before);
    let all = ran.join("\n");
    let count = |cmd: &str| ran.iter().filter(|c| c.starts_with(cmd)).count();
    let merges = ran.iter().filter(|c| c.contains("merge-tree")).count();
    assert_eq!(count("git status"), 0, "ran git status:\n{all}");
    assert_eq!(count("git update-ref"), 2, "duplicate refs:\n{all}");
    assert_eq!(count("git diff"), 0, "ran git diff:\n{all}");
    assert_eq!(merges, 0, "read-only turn ran merge-tree:\n{all}");
}

#[test]
fn leaving_idle_home_stops_its_forge_and_plan_watchers_at_once() {
    use std::collections::BTreeMap;

    use detached_core::sessions::{Beginning, Planned};

    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let mut t = topic(sb, &["api"]);
        t.open_mr(sb, 0, 1, &[("test", Status::Running)]);
        of = Some(t);
    });
    let topic = of.unwrap();
    let (scope, repo) = me.cx.read(|cx| {
        let w = Workspace::get(cx);
        (w.scope().id().clone(), w.repos()[0].path.clone())
    });
    let plan_key = format!(
        "plan\0{:?}",
        Beginning {
            repos: vec![repo.clone()],
            branch: None,
            name: String::new(),
            bases: BTreeMap::new(),
        }
    );
    let cx = me.cx.clone();
    let plan_loads =
        || cx.read(|cx| find_named::<Planned>(cx, &scope, &plan_key).map(|r| r.read(cx).loads()));
    me.sees("New branch from main");
    me.comes_to("Home plan did not load", |_| {
        plan_loads().is_some_and(|n| n > 0)
    });
    me.comes_to("Home forge did not load", |_| {
        !topic.forge.requests().is_empty()
    });
    me.stands_still();

    me.goes_to("History");
    me.stands_still();
    let before_plan = plan_loads().unwrap();
    let before_forge = topic.forge.requests().len();

    // Within CALM (20 s): a commit and 10 s of polling must not wake hidden Home.
    me.sb
        .commit(&me.sb.path("repos/api"), "note.txt", "changed\n", "Change");
    let task = me.cx.update(|_, cx| kernel::invalidate::status(cx, &repo));
    me.cx.foreground_executor().block_test(task);
    me.waits(10);
    me.stands_still();
    assert_eq!(
        plan_loads().unwrap(),
        before_plan,
        "hidden Home reloaded its branch plan on a commit"
    );
    assert_eq!(
        topic.forge.requests().len(),
        before_forge,
        "hidden Home kept polling the forge within 20 s of leaving"
    );

    me.goes_to("Home");
    me.comes_to("Home did not refresh its plan on return", |_| {
        plan_loads().is_some_and(|n| n > before_plan)
    });
}

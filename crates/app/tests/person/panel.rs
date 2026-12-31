//! The tools of a mission beside its chat: its next step, tasks, agents, changes and checks.

use std::fs;

use detached_core::api;
use detached_core::git::testutil::Sandbox;
use detached_core::processes::{self, Agents, Definition, gate};
use detached_core::sessions::{self, tasks::Edit, tasks::State};
use detached_core::store::{self, RepoStore, Scope};
use detached_forge_fake::{Kind, Status};
use gpui_kit::MouseButton;
use gpui_kit::test::TestEventExt;
use kernel::workspace::Workspace;
use serde_json::{Value, json};

use crate::common;
use crate::common::mission::{Topic, topic};
use crate::hand::{Person, Place, everywhere};

/// The mission over `api` with its request !142 and these checks.
fn asked(sb: &Sandbox, checks: &[(&str, Status)]) -> Topic {
    let mut topic = topic(sb, &["api"]);
    topic.open_mr(sb, 0, 142, checks);
    topic
}

fn looks_again(me: &mut Person) {
    me.press("What else can be done");
    me.press("Look again");
}

everywhere!(what_holds_a_request_goes_to_the_agent, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let checks = [("test", Status::Success), ("lint", Status::Failed)];
        of = Some(asked(sb, &checks));
    });
    let mut topic = of.unwrap();
    me.press("Retry payments");
    me.sees("lint failed");
    me.press("Fix it");
    me.sees("Find out why, repair it and push");
    let conflicts = |topic: &Topic, on| {
        let forge = &topic.forge;
        forge.set_mr_meta(Kind::Gitlab, "group/api", 142, vec![], on, None);
    };
    conflicts(&topic, true);
    looks_again(me);
    me.sees("Conflict in api");
    me.press("Resolve");
    me.sees("resolve the conflicts");

    conflicts(&topic, false);
    topic.open_mr(&me.sb, 0, 142, &[("lint", Status::Success)]);
    looks_again(me);
    me.sees("Checks passed, ready to merge");
    // While it works only what needs a person is told.
    me.press_field("Message");
    me.types("fake: wait gate; say Pushed");
    me.key("enter");
    me.sees_no("Checks passed, ready to merge");
    fs::write(me.sb.path("claude/gate"), "").unwrap();
    me.sees("Checks passed, ready to merge");
});

everywhere!(a_task_waits_until_agents_may_work_there, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| of = Some(topic(sb, &["api"])));
    me.press("Retry payments");
    me.press("Add a task");
    me.key("escape");
    me.types("By hand");
    me.finds_written("By hand");
    me.press("Add a task");
    me.types("Parse");
    me.key("enter");
    me.sees("Agents may not work here");
    me.press("Let agents work here");
    me.sees("Its agent stopped without saying whether it is done");
    me.sees_no("Let agents work here");
});

everywhere!(tasks_are_put_in_order_ticked_off_and_removed, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api"]);
        for title in ["Parse", "Test", "Tell"] {
            topic.add_task(sb, title, State::Later);
        }
        of = Some(topic);
    });
    me.press("Retry payments");
    me.sees_over("Test", "Tell");
    me.drags_to("Parse", "Tell");
    me.sees_over("Tell", "Parse");
    me.menu_of("Test");
    me.sees("Move down");
    me.sees_no("Move up");
    me.press("It is done");
    me.sees("1 of 3");
    me.menu_of("Tell");
    me.press("Remove");
    me.sees("1 of 2");
    me.restarts();
    me.goes_to("Retry payments");
    me.sees("1 of 2");
    me.sees_no("Tell");
});

#[test]
fn reordering_a_task_uses_the_live_list() {
    let me = &mut Person::at(Place::Here, |sb| {
        let topic = topic(sb, &["api"]);
        for title in ["Parse", "Test", "Tell", "Ship"] {
            topic.add_task(sb, title, State::Later);
        }
    });
    // The agent takes a task out.
    let goes = |me: &mut Person, id: u32, title: &str| {
        let done = me.cx.update(|_, cx| {
            let w = Workspace::get(cx);
            let (scope, mission) = (w.scope().clone(), w.session_id().to_owned());
            kernel::workset::tasks::edit(cx, scope, mission, Edit::drop_task(id))
        });
        me.cx.foreground_executor().block_test(done).unwrap();
        me.comes_to("the task is still there", |look| look.times(title) == 0);
    };
    me.press("Retry payments");
    me.sees_over("Tell", "Ship");

    let from = me.place_of("Parse");
    let to = me.place_of("Test");
    let left = Some(MouseButton::Left);
    me.cx.update(|w, cx| {
        w.pointer_move(from, None, cx);
        w.pointer_down(from, MouseButton::Left, cx);
        w.pointer_move(to, left, cx);
    });
    goes(me, 3, "Tell");
    me.cx
        .update(|w, cx| w.pointer_up(to, MouseButton::Left, cx));
    me.sees_over("Test", "Parse");
    me.sees_over("Parse", "Ship");

    me.menu_of("Test");
    let down = me.place_of("Move down");
    goes(me, 1, "Parse");
    me.clicks(down, false);
    me.sees_over("Ship", "Test");
    assert_eq!(me.stands_still().times("No task"), 0);
}

everywhere!(what_was_folded_stays_folded_in_every_mission, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = asked(sb, &[("lint", Status::Success)]);
        topic.add_task(sb, "Parse", State::Done);
        of = Some(topic);
        crate::past::mission(sb, "web");
    });
    me.press("Retry payments");
    me.sees("1 passed");
    me.sees_no("Parse");
    me.press("Tasks");
    me.sees("Parse");
    me.sees("retry.rs");
    me.press_by("Tasks", "Changes");
    me.sees_no("retry.rs");
    me.goes_to("web work");
    me.sees("1 file");
    me.sees_no("notes.txt");
    me.restarts();
    me.goes_to("Retry payments");
    me.sees("1 file");
    me.sees_no("retry.rs");
    me.press_by("Tasks", "Changes");
    me.sees("retry.rs");
});

everywhere!(changes_of_two_repositories_are_read_and_noted, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api", "web"]);
        for n in 10..22 {
            fs::write(topic.trees[1].join(format!("new_{n}.rs")), "one\n").unwrap();
        }
        of = Some(topic);
    });
    me.sizes(1600., 1000.);
    me.press("Retry payments");
    me.sees("2 repositories, 14 files");
    me.sees_no("new_10.rs");
    me.press("web");
    me.sees("new_21.rs");
    me.press("Show the other repositories");
    me.press_by("api", "retry.rs");
    me.moves_over("1 added, 1 removed", "Write a note");
    me.press("Write a note");
    me.types("Cap it");
    me.key("escape");
    me.comes_to("the field stayed", |l| l.buttons("Add the note") == 0);
    me.sees("Send 1 note");
    me.press("new_10.rs");
    me.moves_over("1 added, 0 removed", "Write a note");
    me.press("Write a note");
    me.types("Say why");
    me.key("escape");
    me.press_by("api", "retry.rs");
    me.moves_over("1 added, 1 removed", "Write a note");
    me.press("Write a note");
    me.types(" at");
    me.press("Add the note");
    me.press_by("Remove", "Edit");
    me.types(" a minute");
    me.press("Add the note");
    me.sees("Send 2 notes");
    me.press("new_10.rs");
    me.moves_over("1 added, 0 removed", "Write a note");
    me.press("Write a note");
    me.press("Add the note");
    me.press("The notes");
    me.press("Cap it at a minute");
    me.sees("api / src / retry.rs");
    me.press("Send 2 notes");
    me.sees("Please address these notes on the changes");
    me.sees("Say why");
    me.sees_no("Send 2 notes");

    me.press("new_11.rs");
    me.moves_over("1 added, 0 removed", "Write a note");
    me.press("Write a note");
    me.types("Never mind");
    me.press("Add the note");
    me.press("The notes");
    me.press("Remove them all…");
    me.sees("Remove all notes?");
    me.press_by("Cancel", "Remove");
    me.sees_no("Never mind");
});

#[test]
fn notes_and_words_on_a_file_stay_until_the_other_machine_has_them() {
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        topic(sb, &["api"]);
    });
    me.sizes(1600., 1000.);
    me.press("Retry payments");
    me.press("retry.rs");
    me.moves_over("1 added, 1 removed", "Write a note");
    me.press("Write a note");
    me.types("Cap it at a minute");
    me.press("Add the note");
    me.sees("Send 1 note");
    me.loses_the_line();
    me.press("Send 1 note");
    me.comes_to_rest();
    me.has_the_line_again();
    me.press("Send 1 note");
    me.sees("Please address these notes on the changes");
    me.sees_no("Send 1 note");

    me.press_tab("Files");
    me.press("src");
    me.press("retry.rs");
    me.press_field("Ask to change this file");
    me.types("Wait longer");
    me.loses_the_line_at("enter");
    me.comes_to_rest();
    me.has_the_line_again();
    me.finds_written("Wait longer");
    me.press("Send to the chat");
    me.sees("Wait longer");
    me.comes_to("the words are still in the field", |look| {
        !look.holds("Wait longer")
    });
}

everywhere!(what_was_looked_at_is_marked_until_it_changes, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api", "web"]);
        fs::write(topic.trees[1].join("notes.md"), "One\n").unwrap();
        of = Some(topic);
    });
    let topic = of.unwrap();
    let unseen = |me: &mut Person, n| {
        me.comes_to("other files are seen", |look| {
            look.buttons("Mark as seen") == n
        });
    };
    me.sizes(1600., 1000.);
    me.press("Retry payments");
    me.sees("2 repositories, 3 files");
    me.press("notes.md");
    unseen(me, 3);
    me.press_by("api", "Mark as seen");
    unseen(me, 2);
    me.restarts();
    me.goes_to("Retry payments");
    me.sees("Mark as not seen");
    unseen(me, 2);
    fs::write(topic.trees[0].join("src/retry.rs"), "One\n").unwrap();
    unseen(me, 3);
    me.press_by("api", "src/retry.rs");
    me.comes_to("no diff", |look| look.buttons("Select old line 1") == 1);
    me.menu_of("src/retry.rs");
    me.press("Find in the diff");
    common::find_opens(&mut me.cx);
    me.press("notes.md");
    me.press("Open in a tab of its own");
    me.sees("notes.md (diff)");
});

everywhere!(checks_run_where_agents_may_work, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api", "web"]);
        let check = Definition {
            name: gate::NAME.into(),
            command: "true".into(),
            agents: Agents::Start,
            ..Definition::default()
        };
        for tree in &topic.trees {
            processes::save(&sb.state, tree, &check).unwrap();
        }
        common::mark_trusted(sb, &topic.repos[0]);
        of = Some(topic);
    });
    me.sizes(1600., 1000.);
    me.press("Retry payments");
    me.press("Run all");
    me.sees("1 not run, 1 passed");
    me.press("Let agents work here");
    me.press("Run all");
    me.sees("2 passed");
    me.sees_no("Run all");
});

everywhere!(a_check_that_may_not_run_says_why, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api"]);
        let check = Definition {
            name: gate::NAME.into(),
            command: "true".into(),
            agents: Agents::Start,
            ..Definition::default()
        };
        let tree = &topic.trees[0];
        processes::save(&sb.state, tree, &check).unwrap();
        common::mark_trusted(sb, &topic.repos[0]);
        let branch = sb.git(tree, &["branch", "--show-current"]);
        sb.git(tree, &["remote", "add", "fork", "."]);
        for (of, to) in [("remote", "fork"), ("merge", "refs/heads/main")] {
            sb.git(tree, &["config", &format!("branch.{branch}.{of}"), to]);
        }
        of = Some(topic);
    });
    me.sizes(1600., 1000.);
    me.press("Retry payments");
    me.sees("Agents may not work here: its upstream is refs/heads/main on fork.");
    me.sees_no("Run all");
    me.sees_no("Run it");
});

everywhere!(work_on_no_branch_waits_until_it_is_somewhere, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api", "web"]);
        for tree in &topic.trees {
            sb.git(tree, &["checkout", "-q", "--detach"]);
            sb.commit(tree, "mine", "one", "mine");
        }
        of = Some(topic);
    });
    let topic = of.unwrap();
    me.press("Retry payments");
    me.sees("api, web: the work is on no branch");
    let there = |me: &Person, at: usize| {
        let push = ["push", "-q", "origin", "HEAD:main"];
        me.sb.git(&topic.trees[at], &push);
    };
    there(me, 0);
    me.sees_no("api, web: the work");
    me.sees("web: the work is on no branch");
    there(me, 1);
    me.sees("Merged");
    me.finishes();
    me.sees("Nothing needs you");
});

everywhere!(what_the_main_branches_have_since_is_brought_in, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| of = Some(topic(sb, &["api", "web"])));
    let topic = of.unwrap();
    me.press("Retry payments");
    me.sees("2 repositories, 2 files");
    me.sees_no("behind");
    for (repo, new) in topic.repos.iter().zip([&["one"][..], &["one", "two"]]) {
        for n in new {
            me.sb.commit(repo, n, n, n);
        }
        me.sb.git(repo, &["push", "-q", "origin", "main"]);
    }
    me.sees("up to 2 behind");
    me.press("Ask the agent to bring in what is new");
    me.comes_to("it was not told of both", |look| {
        look.said("- api: `main`") == 1 && look.said("- web: `main`") == 1
    });
});

everywhere!(a_mission_says_which_other_conflicts_with_it, |place| {
    let me = &mut Person::at(place, |sb| {
        let lines = |line: usize, words: &str| {
            let rows = (1..=20).map(|n| match n == line {
                true => format!("{words}\n"),
                false => format!("line {n}\n"),
            });
            rows.collect::<String>()
        };
        let api = common::repo(sb, "api");
        sb.commit(&api, "shared.txt", &lines(0, ""), "base");
        let ws = common::mission::workspace(sb);
        for (name, line) in [("Alpha", 2), ("Beta", 19), ("Gamma", 2)] {
            let tree = sb.path(name);
            let at = tree.display().to_string();
            sb.git(&api, &["worktree", "add", "-qb", name, &at]);
            sb.commit(&tree, "shared.txt", &lines(line, name), name);
            sessions::adopt(&sb.state, &ws, name, &[at]).unwrap();
        }
    });
    me.press("Alpha");
    me.sees("Beta, Alpha, Gamma");
    me.sees("1 conflict in api");
    me.goes_to("Beta");
    me.sees("api · Beta");
    me.comes_to_rest();
    // Other lines of a file are no conflict.
    me.sees_no("Changed elsewhere too");

    if place == Place::OtherMachine {
        me.loses_the_line();
        me.waits(31);
        me.press("Read saved chats");
        me.comes_back();
        me.sees("Could not be compared");
        me.has_the_line_again();
        me.sees_no("Could not be compared");
    }
});

everywhere!(
    overlapping_missions_open_by_id_and_across_workspaces,
    |place| {
        let me = &mut Person::at(place, |sb| {
            let lines = |words: &str| {
                let rows = (1..=20).map(|n| match n == 2 {
                    true => format!("{words}\n"),
                    false => format!("line {n}\n"),
                });
                rows.collect::<String>()
            };
            let api = common::repo(sb, "api");
            sb.commit(&api, "shared.txt", &lines("line 2"), "base");
            let ws = common::mission::workspace(sb);
            let other = api::save_workspace(&sb.state, "Another".into(), None).unwrap();
            let repos = sb.path("repos").display().to_string();
            api::add_folder(&sb.state, Some(other.clone()), repos).unwrap();
            for (name, branch, in_ws) in [
                ("Twin", "first", &ws),
                ("Twin", "second", &ws),
                ("Far", "elsewhere", &other),
            ] {
                let tree = sb.path(branch);
                let at = tree.display().to_string();
                sb.git(&api, &["worktree", "add", "-qb", branch, &at]);
                sb.commit(&tree, "shared.txt", &lines(branch), branch);
                sessions::adopt(&sb.state, in_ws, name, &[at]).unwrap();
            }
        });
        me.sizes(1600., 1000.);
        me.goes_to("first");
        me.sees("api · first");
        me.sees("Changed elsewhere too");
        me.press_by("Changed elsewhere too", "Twin");
        me.sees("api · second");
        me.press("Far");
        me.sees("api · elsewhere");
    }
);

everywhere!(agents_say_what_they_use_and_one_is_stopped, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let mut topic = topic(sb, &["api"]);
        topic.open_mr(sb, 0, 142, &[("test", Status::Running)]);
        common::mark_trusted(sb, &topic.repos[0]);
        of = Some(topic);
    });
    let topic = of.unwrap();
    me.goes_to("Retry payments");
    me.sees("What should we work on");
    let repo = topic.trees[0].display().to_string();
    let act = |action: &str, args| {
        let act = json!({"action": action, "args": args}).to_string();
        format!("act {}", act.replace(';', "\\u003b"))
    };
    let watch = act("watch", json!({"repo": repo}));
    let brief = format!("Index the files\nfake: {watch}; wait never");
    let work = act("work", json!({"repo": repo, "brief": brief}));
    me.types(&format!("Share it out\nfake: {work}; say Shared"));
    me.key("enter");
    me.sees("1 at work");
    me.press("Add a tool");
    me.press_by("Checks", "Agents");
    // Windows does not tell what a process uses.
    me.sees(if cfg!(windows) { "not known" } else { "Memory" });
    me.sees("Index the files waits");
    me.press_by("Lead", "Stop");
    me.sees("stopped");
    me.sees("Index the files to Retry payments");
    me.sees("The worker stopped before it completed");
    me.sees_no("Checkout:");
});

everywhere!(
    what_waits_is_told_beside_the_chat_when_it_is_not_in_sight,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            common::step_by_step(sb);
            let topic = topic(sb, &["api"]);
            topic.add_task(sb, "Pick the currency", State::Waiting);
            of = Some(topic);
        });
        me.sizes(1600., 1000.);
        me.press("Retry payments");
        me.sees("Waits for you");
        me.press_field("Message");
        me.types("fake: ask; say Written");
        me.key("enter");
        me.sees("Allow once");
        let offers = |me: &mut Person, n| {
            me.comes_to("another number waits", |look| look.buttons("Answer") == n);
        };
        offers(me, 1);
        me.press("Add a tool");
        me.press("Over the whole window");
        me.sees("Write notes.txt?");
        offers(me, 2);
        me.press_by("Write notes.txt?", "Answer");
        me.press("Allow once");
        me.sees("Written");
        offers(me, 1);
        me.press("Answer");
        me.types("Euro");
        me.key("enter");
        me.sees_no("Waits for you");
    }
);

#[cfg(any(target_os = "macos", target_os = "linux"))]
everywhere!(councils_of_a_mission_stand_in_its_panel, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api"]);
        common::mark_trusted(sb, &topic.repos[0]);
        let done = r#"wait gate; act {"action": "done", "args": {"nothing_found": true}}"#;
        common::live_mode(sb, done, done);
        of = Some(topic);
    });
    me.sizes(1600., 1000.);
    me.press("Retry payments");
    me.press("Start a Council");
    me.press("Start");
    me.press_tab("Mission");
    me.sees("0 of 1 done");
    fs::write(me.sb.path("claude/gate"), "").unwrap();
    me.sees("nothing found");
});

everywhere!(a_check_that_cannot_run_says_why, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api"]);
        let store = RepoStore::open(&sb.state, &topic.trees[0]).unwrap();
        let file = store
            .path(
                &sb.state,
                store::Kind::Processes,
                Scope::Local,
                "check.toml",
            )
            .unwrap();
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "command = [1]\n").unwrap();
        for item in store.list(&sb.state, store::Kind::Processes).unwrap() {
            store.accept(&sb.state, &item.unwrap()).unwrap();
        }
        of = Some(topic);
    });
    me.sizes(1600., 1000.);
    me.press("Retry payments");
    me.sees("check.toml, line 1: invalid type");
    me.press("Repository's check");
    me.sees("Unavailable");
});

everywhere!(a_long_message_between_agents_unfolds_on_click, |place| {
    let mut of = None;
    let tail = "final-detail-beyond-clip";
    let long = format!("{} {tail}", "alpha beta gamma delta ".repeat(10));
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api"]);
        common::mark_trusted(sb, &topic.repos[0]);
        fs::write(sb.path("claude/long-report"), &long).unwrap();
        of = Some(topic);
    });
    let topic = of.unwrap();
    me.goes_to("Retry payments");
    me.sees("What should we work on");
    let repo = topic.trees[0].display().to_string();
    let work = json!({
        "action": "work",
        "args": {"repo": repo, "brief": "Check the logs\nfake: show long-report"}
    });
    me.says(&format!(
        "Share it out\nfake: act {work}; say Shared\nfake-wake: say Noted"
    ));
    me.sees("Noted");
    me.press("Add a tool");
    me.press_by("Checks", "Agents");
    me.sees("Check the logs to Retry payments");
    let row = |me: &mut Person| {
        let look = me.stands_still();
        let row = look.called("Check the logs to Retry payments")[0];
        (look.words(row), row.bounds().size.height)
    };
    let (folded, folded_h) = row(me);
    assert!(
        !folded.contains(tail),
        "long message starts folded: {folded}"
    );
    me.press("Check the logs to Retry payments");
    let (open, open_h) = row(me);
    assert!(
        open.contains(tail) && open_h > folded_h,
        "clicking unfolds the whole message: {open} ({folded_h:?} -> {open_h:?})"
    );
    me.press("Check the logs to Retry payments");
    let (again, again_h) = row(me);
    assert!(
        !again.contains(tail) && again_h == folded_h,
        "clicking again folds the message: {again} ({folded_h:?} -> {again_h:?})"
    );
});

everywhere!(a_note_being_written_stays_on_its_line, |place| {
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api"]);
        fs::write(topic.trees[0].join("new.rs"), "one\n").unwrap();
    });
    me.sizes(1600., 1000.);
    me.press("Retry payments");
    me.press("retry.rs");
    me.moves_over("1 added, 1 removed", "Write a note");
    me.press("Write a note");
    me.types("Cap it at a minute");
    me.sees("Send 1 note");
    me.press("new.rs");
    me.sees("1 added, 0 removed");
    me.moves_over("1 added, 0 removed", "Write a note");
    me.press("Write a note");
    me.types("Say why");
    me.sees("Send 2 notes");
    me.press("Cancel");
    me.sees("Send 1 note");
    me.press("retry.rs");
    me.sees("Cap it at a minute");
    me.restarts();
    me.goes_to("Retry payments");
    me.press("Send 1 note");
    me.sees("Please address these notes on the changes");
    me.sees("Cap it at a minute");
});

everywhere!(
    a_broken_check_opens_processes_for_its_own_repository,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let topic = topic(sb, &["api", "web"]);
            let store = RepoStore::open(&sb.state, &topic.trees[1]).unwrap();
            let file = store
                .path(
                    &sb.state,
                    store::Kind::Processes,
                    Scope::Local,
                    "check.toml",
                )
                .unwrap();
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, "command = [1]\n").unwrap();
            for item in store.list(&sb.state, store::Kind::Processes).unwrap() {
                store.accept(&sb.state, &item.unwrap()).unwrap();
            }
            of = Some(topic);
        });
        me.sizes(1600., 1000.);
        me.press("Retry payments");
        me.sees("check.toml, line 1: invalid type");
        me.press("Repository's check");
        me.sees("Processes · web");
        me.sees("Unavailable");
    }
);

#[test]
fn split_notes_and_commit_messages_use_their_own_buttons() {
    let me = &mut Person::at(Place::Here, |sb| {
        let topic = topic(sb, &["api", "web"]);
        for (tree, body) in topic
            .trees
            .iter()
            .zip(["fn from_api() {}\n", "fn from_web() {}\n"])
        {
            fs::write(tree.join("more.rs"), body).unwrap();
            sb.git(tree, &["add", "more.rs"]);
        }
    });
    me.sizes(1900., 1000.);
    me.press("Retry payments");
    me.press_tab("Changes");
    me.press_by("api", "src/retry.rs");
    me.comes_to("the two sides are not beside each other", |look| {
        let line = Some("pub fn delay(attempt: u32) -> u64 {");
        look.things.iter().filter(|e| e.label() == line).count() == 2
    });
    for (line, note) in [("old line 2", "Old note"), ("new line 2", "New note")] {
        me.points_at(&format!("Select {line}"));
        me.stands_still();
        me.press("Write a note");
        me.types(note);
        me.press("Add the note");
        me.sees(note);
    }
    // The right one of the two.
    let at = |me: &mut Person, name: &str| {
        let look = me.stands_still();
        let places = look.called(name).into_iter().map(|e| e.bounds().center());
        places
            .max_by(|a, b| a.x.partial_cmp(&b.x).unwrap())
            .unwrap()
    };
    let remove = at(me, "Remove");
    me.clicks(remove, false);
    me.sees_no("New note");
    me.sees("Old note");

    me.press_tab("Mission");
    me.press("What to do with the changes");
    me.press("Write a commit message");
    me.sees("fn from_api() {}");
    me.sees("fn from_web() {}");
    let look = me.stands_still();
    let copies = look.called("Copy").into_iter().map(|e| e.bounds().center());
    let mut copies: Vec<_> = copies.collect();
    copies.sort_by_key(|at| at.y);
    for (at, words) in copies
        .into_iter()
        .zip(["fn from_api() {}", "fn from_web() {}"])
    {
        me.clicks(at, false);
        me.has_copied(words);
    }
    me.comes_to_rest();
}

everywhere!(
    failed_checks_do_not_call_a_request_ready_to_merge,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let topic = asked(sb, &[("lint", Status::Success)]);
            topic.forge.fail("/pipelines");
            of = Some(topic);
        });
        let topic = of.unwrap();
        me.press("Retry payments");
        me.shows_the_panel();
        me.sees("!142");
        assert_eq!(me.stands_still().times("Ready to merge"), 0);
        me.sees("The checks could not be read");
        me.press("Add a tool");
        me.press_item("Checks");
        me.sees("500");
        assert_eq!(me.stands_still().times("No checks have run"), 0);
        topic.forge.fail("");
        me.press("Try again");
        me.sees("lint");
        me.sees_no("500");
        me.press_tab("Mission");
        me.sees("Checks passed, ready to merge");
        topic.forge.fail("/pipelines");
        looks_again(me);
        me.press_tab("Checks");
        me.sees("500");
        me.sees("lint");
    }
);

everywhere!(checks_need_an_account, |place| {
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api"]);
        let other = "https://code.example/team/api.git";
        sb.git(&topic.trees[0], &["remote", "set-url", "origin", other]);
    });
    me.press("Retry payments");
    me.shows_the_panel();
    me.press("Add a tool");
    me.press_item("Checks");
    me.sees("Connect GitLab or GitHub to see checks");
    assert_eq!(me.stands_still().times("No checks have run"), 0);
    me.press("Connect…");
    me.sees("Connections");
});

everywhere!(a_message_to_a_worker_names_the_worker, |place| {
    let mut api = Default::default();
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api"]);
        common::mark_trusted(sb, &topic.repos[0]);
        api = topic.trees[0].clone();
    });
    me.goes_to("Retry payments");
    me.sees("What should we work on");
    let act = |action: &str, args| {
        let act = json!({"action": action, "args": args}).to_string();
        format!("act {}", act.replace(';', "\\u003b"))
    };
    let brief = "Index the files\nfake: wait gate; say Indexed";
    let work = act("work", json!({"repo": api, "brief": brief}));
    me.says(&format!("Share it out\nfake: {work}; say Shared"));
    me.hears("Shared");
    me.sees("1 at work");
    let file = me.sb.state.data_dir.join("messages.json");
    let worker = me.until("the worker is not written down", |_| {
        let saved: Value = serde_json::from_slice(&fs::read(&file).ok()?).ok()?;
        saved["dispatches"].as_object()?.keys().next().cloned()
    });
    let send = act("send", json!({"to": worker, "text": "Check edge cases"}));
    me.says(&format!("Nudge it\nfake: {send}; say Nudged"));
    me.hears("Nudged");
    me.sees("To Worker · Index the files: Check edge cases");
});

#[test]
fn a_note_stays_with_its_line_in_every_comparison_until_the_line_changes() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let topic = topic(sb, &["api"]);
        let file = topic.trees[0].join("src/retry.rs");
        let text = fs::read_to_string(&file).unwrap();
        fs::write(&file, text.replace("    3\n", "    5\n")).unwrap();
        of = Some(file);
    });
    let file = of.unwrap();
    me.sizes(1600., 1000.);
    me.press("Retry payments");
    me.press_tab("Changes");
    me.press("Uncommitted");
    me.press("retry.rs");
    me.points_at("Select new line 6");
    me.press("Write a note");
    me.types("Raise the limit");
    me.press("Add the note");
    me.sees("Raise the limit");

    me.press("Uncommitted");
    me.press("Against main");
    me.press("retry.rs");
    me.sees("2 added, 2 removed");
    me.press_by("Remove", "Edit");
    me.types(" to ten");
    me.press("Add the note");
    me.sees("Raise the limit to ten");
    me.sees("Send 1 note");

    let text = fs::read_to_string(&file).unwrap();
    fs::write(&file, text.replace("    5\n", "    9999\n")).unwrap();
    me.sees("9999");
    me.sees_no("Raise the limit to ten");
    me.press("The notes");
    me.sees("Raise the limit to ten");
}

#[test]
fn fix_it_sends_every_failed_check_of_every_repository() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let mut topic = topic(sb, &["api", "web"]);
        let checks = [
            ("fmt", Status::Success),
            ("lint", Status::Failed),
            ("unit", Status::Failed),
        ];
        topic.open_mr(sb, 0, 142, &checks);
        topic.open_mr(sb, 1, 143, &[("typecheck", Status::Failed)]);
        of = Some(topic);
    });
    me.press("Retry payments");
    me.sees("3 failed, 1 passed");
    me.press("Fix it");
    me.sees("$ lint");
    let look = me.stands_still();
    let mut said = look.things.iter().filter(|e| e.visible());
    let sent = said.find_map(|e| e.label()?.strip_prefix("You: "));
    let sent = sent.unwrap();
    for words in ["$ lint", "$ unit", "$ typecheck", "web"] {
        assert!(sent.contains(words), "no {words} in {sent}");
    }
    assert!(!sent.contains("fmt"), "{sent}");
}

everywhere!(
    fix_it_sends_the_clean_tail_of_large_logs_and_guards_repeats,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let topic = asked(sb, &[("lint", Status::Failed)]);
            let fake = r#"{"prompt_script":"say Fixed"}"#;
            fs::write(sb.path("claude/fake.json"), fake).unwrap();
            let mut big = String::with_capacity(4_500_000);
            big.push_str("MIDDLE_MARKER_BEFORE_4MB\n");
            let pad = "\x1b[31mnoise padding line 0123456789abcdef0123456789abcdef\x1b[0m\n";
            while big.len() < 4_300_000 {
                big.push_str(pad);
            }
            big.push_str("\x1b[1;31merror: FINAL_TAIL_FAILURE\x1b[0m\n");
            topic
                .forge
                .append(Kind::Gitlab, "group/api", 14200, &big, None);
            of = Some(topic);
        });
        let topic = of.unwrap();
        me.press("Retry payments");
        me.sees("lint failed");

        topic.forge.fail("/trace");
        me.press("Fix it");
        me.sees("Could not read the log of lint in api");
        assert_eq!(
            me.stands_still().times("Find out why, repair it and push"),
            0
        );
        topic.forge.fail("");

        topic.forge.holds(Some("/trace"));
        me.press("Fix it");
        me.cannot("Fix it");
        topic.forge.holds(None);

        me.sees("FINAL_TAIL_FAILURE");
        let look = me.stands_still();
        let mut said = look.things.iter().filter(|e| e.visible());
        let sent = said.find_map(|e| e.label()?.strip_prefix("You: ")).unwrap();
        assert!(sent.contains("FINAL_TAIL_FAILURE"), "{sent}");
        assert!(!sent.contains("MIDDLE_MARKER_BEFORE_4MB"), "{sent}");
        assert!(!sent.contains('\x1b'), "raw ANSI escape in {sent:?}");
    }
);

everywhere!(
    a_repository_check_shows_when_dirty_or_running_and_opens_its_log,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let topic = topic(sb, &["api"]);
            common::mark_trusted(sb, &topic.repos[0]);
            let gate = sb.path("check-go");
            let path = gate.display().to_string();
            let command = if cfg!(windows) {
                format!(
                    "powershell -NoProfile -Command \"while (-not (Test-Path '{path}')) \
                     {{ Start-Sleep -Milliseconds 50 }}; Write-Output 'CHECK_LOG_FIRST_LINE'; \
                     Write-Output 'error: CHECK_LOG_FAIL_REASON'; exit 1\""
                )
            } else {
                format!(
                    "while [ ! -f '{path}' ]; do sleep 0.05; done; \
                     echo 'CHECK_LOG_FIRST_LINE'; echo 'error: CHECK_LOG_FAIL_REASON'; exit 1"
                )
            };
            let check = Definition {
                name: gate::NAME.into(),
                command,
                agents: Agents::Closed,
                ..Definition::default()
            };
            processes::save(&sb.state, &topic.trees[0], &check).unwrap();
            fs::write(topic.trees[0].join("dirty.txt"), "wip\n").unwrap();
            of = Some((topic, gate));
        });
        let (topic, gate) = of.unwrap();
        me.sizes(1600., 1000.);
        me.press("Retry payments");
        me.sees("Commit or stash changes before running the check.");
        me.sees_no("Run all");

        fs::remove_file(topic.trees[0].join("dirty.txt")).unwrap();
        me.sees("Run all");
        me.press("Run all");
        me.sees("running");
        me.sees_no("Run all");

        me.press("Add a tool");
        me.press_item("Checks");
        me.sees("running");
        me.sees_no("Run it");

        fs::write(&gate, "").unwrap();
        me.sees("CHECK_LOG_FAIL_REASON");
        me.press("Repository's check");
        me.sees("CHECK_LOG_FIRST_LINE");
        me.sees("CHECK_LOG_FAIL_REASON");

        me.press_tab("Mission");
        me.sees("Repository's check failed");
        me.press("Fix it");
        me.sees("The check `Repository's check` failed in api.");
        let sent = me.until("the log was not sent", |look| {
            let mut said = look.things.iter().filter(|e| e.visible());
            said.find_map(|e| Some(e.label()?.strip_prefix("You: ")?.to_owned()))
        });
        assert!(sent.contains("CHECK_LOG_FIRST_LINE"), "{sent}");
        assert!(sent.contains("CHECK_LOG_FAIL_REASON"), "{sent}");
    }
);

everywhere!(
    agents_messages_keep_the_leads_inbox_and_name_task_workers,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let topic = topic(sb, &["api"]);
            common::mark_trusted(sb, &topic.repos[0]);
            of = Some(topic);
        });
        let topic = of.unwrap();
        me.goes_to("Retry payments");
        me.sees("What should we work on");
        let repo = topic.trees[0].display().to_string();
        let act = |action: &str, args| {
            let act = json!({"action": action, "args": args}).to_string();
            format!("act {}", act.replace(';', "\\u003b"))
        };
        let track = act(
            "track",
            json!({"items": [{
                "title": "Parse invoices",
                "brief": "fake: wait never",
            }]}),
        );
        let work = act(
            "work",
            json!({"repo": repo, "brief": "Index the files\nfake: wait never"}),
        );
        me.says(&format!(
            "Start both\nfake: {track}; {work}; say Started\nfake-wake: say Noted"
        ));
        me.hears("Started");

        let file = me.sb.state.data_dir.join("messages.json");
        let (worker, task_worker) = me.until("the workers are not written down", |_| {
            let saved: Value = serde_json::from_slice(&fs::read(&file).ok()?).ok()?;
            let (worker, dispatch) = saved["dispatches"].as_object()?.iter().next()?;
            let lead = dispatch["conductor"].as_str()?;
            let members = saved["groups"].as_array()?.iter().find_map(|g| {
                let members = g["members"].as_array()?;
                members
                    .iter()
                    .any(|id| id.as_str() == Some(lead))
                    .then_some(members)
            })?;
            let task = members
                .iter()
                .filter_map(Value::as_str)
                .find(|&id| id != worker.as_str() && id != lead)?;
            Some((worker.clone(), task.to_owned()))
        });
        let sends: Vec<String> = (1..=9)
            .map(|n| act("send", json!({"to": worker, "text": format!("Note {n}")})))
            .collect();
        me.says(&format!("Send notes\nfake: {}; say Sent", sends.join("; ")));
        me.hears("Sent");

        let tell_task = act(
            "send",
            json!({"to": task_worker, "text": "Keep totals exact"}),
        );
        let audit = act(
            "work",
            json!({"repo": repo, "brief": "Audit rates\nfake: say All rates verified"}),
        );
        me.says(&format!("Audit\nfake: {tell_task}; {audit}; say Auditing"));
        me.sees("Noted");

        me.press("Add a tool");
        me.press_by("Checks", "Agents");
        me.sees("Retry payments · Start both to Parse invoices");
        assert_eq!(me.stands_still().times("Your task"), 0);
        me.sees("Audit rates to Retry payments");
    }
);

#[test]
fn fix_it_and_tell_notify_when_left_behind_or_switching() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        of = Some(asked(sb, &[("lint", Status::Failed)]));
        crate::past::mission(sb, "web");
    });
    let topic = of.unwrap();
    me.press("Retry payments");
    me.sees("lint failed");

    topic.forge.holds(Some("/trace"));
    me.press("Fix it");
    me.cannot("Fix it");
    me.goes_to("web work");
    me.sees("What should we work on");
    topic.forge.holds(None);
    me.sees("Nothing was sent: you left the mission while the log loaded");
    assert_eq!(
        me.stands_still().times("Find out why, repair it and push"),
        0
    );

    me.goes_to("Retry payments");
    topic
        .forge
        .set_mr_meta(Kind::Gitlab, "group/api", 142, vec![], true, None);
    looks_again(me);
    me.sees("Conflict in api");
    let fresh = api::save_workspace(&me.sb.state, "Fresh".into(), None).unwrap();
    let busy = me.has_no_free_thread();
    me.cx.update(|_, cx| {
        Workspace::global(cx).update(cx, |w, cx| {
            w.switch_scope(&kernel::calls::ScopeId::local(fresh), cx)
        });
    });
    me.press("Resolve");
    me.sees("Nothing was sent while switching workspaces");
    drop(busy);
}

everywhere!(
    back_in_a_mission_skips_another_missions_merge_request_and_job_log,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            of = Some(asked(sb, &[("lint", Status::Failed)]));
            let (_, tree) = crate::past::mission(sb, "web");
            sb.commit(&tree, "other.txt", "Second file\n", "Other");
        });
        let _topic = of.unwrap();

        me.goes_to("web work");
        me.shows_the_panel();
        me.press_tab("Files");
        me.press("notes.txt");
        me.finds_written("As it was");

        me.goes_to("Retry payments");
        me.sees("lint failed");
        me.press("!142");
        me.sees("Approve");
        me.press("Add a tool");
        me.press_item("Pipelines");
        me.press("Open the log of lint");
        me.sees("$ lint");

        me.goes_to("web work");
        me.press_tab("Files");
        me.press("other.txt");
        me.finds_written("Second file");
        me.key(crate::files::BACK);
        me.finds_written("As it was");
        let look = me.stands_still();
        assert_eq!(look.times("Approve"), 0);
        assert_eq!(look.times("$ lint"), 0);
    }
);

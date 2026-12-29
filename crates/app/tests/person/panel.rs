//! The tools of a mission beside its chat: its next step, tasks, agents, changes and checks.

use std::fs;

use detached_core::git::testutil::Sandbox;
use detached_core::processes::{self, Agents, Definition, gate};
use detached_core::sessions::{self, tasks::State};
use detached_core::store::{self, RepoStore, Scope};
use detached_forge_fake::{Kind, Status};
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
    me.types("Cap it at");
    me.press("Add the note");
    me.press_by("Remove", "Edit");
    me.types(" a minute");
    me.press("Add the note");
    me.sees("Send 1 note");
    me.press("new_10.rs");
    me.moves_over("1 added, 0 removed", "Write a note");
    me.press("Write a note");
    me.types("Say why");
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

fn conflict_missions(sb: &Sandbox) {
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
}

everywhere!(a_mission_says_which_other_conflicts_with_it, |place| {
    let me = &mut Person::at(place, conflict_missions);
    me.press("Alpha");
    me.sees("Beta, Alpha, Gamma");
    me.sees("1 conflict in api");
    me.goes_to("Beta");
    me.sees("api · Beta");
    me.comes_to_rest();
    // Other lines of a file are no conflict.
    me.sees_no("Changed elsewhere too");
});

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
    me.press("Stop all");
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
            store.accept(&sb.state, &item).unwrap();
        }
        of = Some(topic);
    });
    me.sizes(1600., 1000.);
    me.press("Retry payments");
    me.sees("check.toml, line 1: invalid type");
    me.press("Repository's check");
    me.sees("Unavailable");
});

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
        assert_eq!(me.stands_still().times("No checks have run"), 0);
        me.sees("The checks could not be read");
        topic.forge.fail("");
        me.press_tab("Mission");
        looks_again(me);
        me.sees("Checks passed, ready to merge");
        topic.forge.fail("/pipelines");
        looks_again(me);
        me.sees("The checks could not be read");
        assert_eq!(me.stands_still().times("Ready to merge"), 0);
        me.press_tab("Checks");
        me.sees("The checks could not be read");
    }
);

everywhere!(
    checks_tab_says_when_no_account_is_connected_and_retries_errors,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let mut topic = topic(sb, &["api"]);
            let url = sb.git(&topic.repos[0], &["remote", "get-url", "origin"]);
            topic.open_mr(sb, 0, 142, &[("lint", Status::Success)]);
            let other = "https://code.example/team/api.git";
            sb.git(&topic.trees[0], &["remote", "set-url", "origin", other]);
            of = Some((topic, url));
        });
        let (topic, url) = of.unwrap();
        me.press("Retry payments");
        me.shows_the_panel();
        me.press("Add a tool");
        me.press_item("Checks");
        me.sees("Connect GitLab or GitHub to see checks");
        assert_eq!(me.stands_still().times("No checks have run"), 0);
        me.press("Connect…");
        me.sees("Connections");
        me.press("Back");
        topic.forge.fail("/pipelines");
        me.sb
            .git(&topic.trees[0], &["remote", "set-url", "origin", &url]);
        me.sees("!142");
        me.sees("The checks could not be read");
        me.stands_still();
        topic.forge.fail("");
        me.press("Try again");
        me.sees("lint");
        me.sees_no("The checks could not be read");
    }
);

everywhere!(conflicts_that_could_not_be_compared_say_so, |place| {
    let me = &mut Person::at(place, conflict_missions);
    let at = ["rev-parse", "--path-format=absolute", "--git-path", "index"];
    let index = me.sb.git(&me.sb.path("Gamma"), &at);
    let whole = fs::read(&index).unwrap();
    fs::write(&index, "no index").unwrap();

    me.press("Alpha");
    me.shows_the_panel();
    me.sees("Changed elsewhere too");
    me.sees("Could not be compared");
    me.sees("Gamma:");
    me.press_by("Could not be compared", "Try again");
    me.sees("Could not be compared");

    fs::write(&index, &whole).unwrap();
    me.tries("Try again");
    me.sees("1 conflict in api");
    me.sees_no("Could not be compared");

    if place == Place::OtherMachine {
        me.goes_to("Beta");
        me.shows_the_panel();
        me.sees("api · Beta");
        me.comes_to_rest();
        me.sees_no("Changed elsewhere too");
        me.loses_the_line();
        me.waits(31);
        me.press("Read saved chats");
        me.comes_back();
        me.sees("Changed elsewhere too");
        me.sees("Could not be compared");
        me.sees("Try again");
        me.has_the_line_again();
        me.sees_no("Could not be compared");
        me.sees_no("Changed elsewhere too");
    }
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

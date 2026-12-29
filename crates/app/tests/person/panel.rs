//! The tools of a mission beside its chat: its next step, tasks, agents, changes and checks.

use std::fs;

use detached_core::api;
use detached_core::git::testutil::Sandbox;
use detached_core::processes::{self, Agents, Definition, gate};
use detached_core::sessions::{self, tasks::Edit, tasks::State};
use detached_core::store::{self, RepoStore, Scope};
use detached_forge_fake::{Kind, Status};
use gpui_kit::MouseButton;
use gpui_kit::test::{ElementSnapshot, TestEventExt};
use kernel::workspace::Workspace;
use serde_json::json;

use crate::common;
use crate::common::mission::{Topic, topic};
use crate::hand::{Look, Person, Place, everywhere};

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

#[test]
fn reordering_a_task_uses_the_live_list() {
    let me = &mut Person::at(Place::Here, |sb| {
        let topic = topic(sb, &["api"]);
        for title in ["Parse", "Test", "Tell", "Ship"] {
            topic.add_task(sb, title, State::Later);
        }
    });
    let drop_task = |me: &mut Person, id: u32, left: usize| {
        let (scope, session) = me.cx.read(|cx| {
            let w = Workspace::get(cx);
            (w.scope().clone(), w.session_id().to_owned())
        });
        let done = me.cx.update(|_, cx| {
            kernel::workset::tasks::edit(cx, scope.clone(), session.clone(), Edit::drop_task(id))
        });
        me.cx.foreground_executor().block_test(done).unwrap();
        common::wait_until(&mut me.cx, |cx| {
            cx.read(|cx| {
                kernel::workset::tasks::loaded(cx, scope.id(), &session)
                    .is_some_and(|l| l.tasks.len() == left)
            })
        });
    };
    me.press("Retry payments");
    me.sees_over("Tell", "Ship");

    // Drag Parse onto Test while Tell disappears before drop.
    let look = Look::of(&mut me.cx);
    let from = look.called("Parse")[0].bounds().center();
    let to = look.called("Test")[0].bounds().center();
    me.cx.update(|w, cx| {
        w.pointer_move(from, None, cx);
        w.pointer_down(from, MouseButton::Left, cx);
        w.pointer_move(to, Some(MouseButton::Left), cx);
    });
    drop_task(me, 3, 3);
    me.cx
        .update(|w, cx| w.pointer_up(to, MouseButton::Left, cx));
    common::settle(&me.cx);
    me.sees_over("Test", "Parse");
    me.sees_over("Parse", "Ship");
    assert_eq!(me.stands_still().times("No task"), 0);

    // Menu Move down on Test while Ship disappears before click.
    me.menu_of("Test");
    me.sees("Move down");
    let down = Look::of(&mut me.cx).called("Move down")[0]
        .bounds()
        .center();
    drop_task(me, 4, 2);
    me.cx.update(|w, cx| {
        w.pointer_move(down, None, cx);
        w.pointer_down(down, MouseButton::Left, cx);
        w.pointer_up(down, MouseButton::Left, cx);
    });
    common::settle(&me.cx);
    me.sees_over("Parse", "Test");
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
    me.press("retry.rs");
    me.press_field("Ask to change this file");
    me.types("Wait longer");
    me.loses_the_line_at("enter");
    me.comes_to_rest();
    me.has_the_line_again();
    me.finds_written("Wait longer");
    me.press("Send to the chat");
    me.sees("Wait longer");
    me.comes_to("the field is empty", |look| look.times("Wait longer") == 1);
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
                store.accept(&sb.state, &item).unwrap();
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
        for (tree, body) in [
            (&topic.trees[0], "fn from_api() {}\n"),
            (&topic.trees[1], "fn from_web() {}\n"),
        ] {
            fs::write(tree.join("more.rs"), body).unwrap();
            sb.git(tree, &["add", "more.rs"]);
        }
    });
    me.sizes(1900., 1000.);
    me.press("Retry payments");
    me.press_tab("Changes");
    me.press_by("api", "src/retry.rs");
    me.comes_to("not in split mode", |look| {
        let same = |e: &&ElementSnapshot| e.label() == Some("pub fn delay(attempt: u32) -> u64 {");
        look.things.iter().filter(same).count() == 2
    });

    me.points_at("Select old line 2");
    let old_x = me.until("no Write a note on old line 2", |look| {
        Some(look.called("Write a note").first()?.bounds().center().x)
    });
    me.press("Write a note");
    me.types("Old note");
    me.press("Add the note");
    me.sees("Old note");

    me.points_at("Select new line 2");
    me.comes_to("no Write a note on new line 2", |look| {
        let one = look.called("Write a note");
        one.first().is_some_and(|e| e.bounds().center().x > old_x)
    });
    me.press("Write a note");
    me.types("New note");
    me.press("Add the note");
    me.sees("Send 2 notes");

    let right_button = |me: &mut Person, name: &str| {
        let look = me.stands_still();
        let y = look.called("Remove")[0].bounds().center().y;
        let mut row: Vec<_> = look
            .called(name)
            .into_iter()
            .filter(|e| (e.bounds().center().y - y).abs() < e.bounds().size.height)
            .collect();
        assert_eq!(row.len(), 2, "{}", look.describe());
        row.sort_by_key(|e| e.bounds().origin.x);
        me.clicks(row[1].bounds().center(), false);
    };
    right_button(me, "Edit");
    me.finds_written("New note");
    me.types(" updated");
    me.press("Add the note");
    me.sees("New note updated");
    me.sees("Old note");

    right_button(me, "Remove");
    me.sees_no("New note updated");
    me.sees("Old note");

    me.press_tab("Mission");
    me.press("What to do with the changes");
    me.press("Write a commit message");
    me.sees("fn from_api() {}");
    me.sees("fn from_web() {}");
    let look = me.stands_still();
    let mut copies = look.called("Copy");
    assert_eq!(copies.len(), 2, "{}", look.describe());
    copies.sort_by_key(|e| e.bounds().origin.y);
    let copies = [copies[0].bounds().center(), copies[1].bounds().center()];
    me.clicks(copies[1], false);
    me.has_copied("fn from_web() {}");
    me.clicks(copies[0], false);
    me.has_copied("fn from_api() {}");
    me.comes_to_rest();
}

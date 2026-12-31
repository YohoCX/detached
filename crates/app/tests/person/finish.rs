//! A mission ends when the person says so to its agent, wherever that agent is.

use std::fs;

use detached_core::git::worktree::RECIPE;
use detached_core::store::{Kind, RepoStore};
use detached_core::{api, sessions};
use detached_forge_fake::Status;
use kernel::calls::EditSession;
use kernel::workspace::Workspace;

use crate::common::{self, mission::topic};
use crate::hand::{Person, everywhere};
use crate::past::mission;
use crate::terminals::says_42;

everywhere!(an_agent_told_to_finish_finishes, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| of = Some(topic(sb, &["api"])));
    me.press("Retry payments");
    me.sees("What should we work on");
    me.types("Finish the session\nfake: act {\"action\": \"finish\", \"args\": {\"result\": \"Payments wait longer\"}}");
    me.key("enter");
    me.sees("Nothing needs you");
    me.sees_no("Retry payments");
    me.press("History");
    me.press("Retry payments");
    me.sees("Payments wait longer");
});

everywhere!(a_shell_at_its_prompt_does_not_hold_a_mission, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| of = Some(topic(sb, &["api"])));
    me.press("Retry payments");
    me.press("Terminal");
    me.types(&says_42("answer"));
    me.key("enter");
    me.sees("answer-42");
    me.press("Search or run a command");
    me.types("Finish the mission");
    me.key("enter");
    me.sees("This is still left:");
    me.press("Finish");
    me.sees("Finished: Retry payments");
});

#[cfg(unix)]
everywhere!(a_shell_of_a_mission_holds_it_wherever_it_works, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| of = Some(topic(sb, &["api"])));
    me.press("Retry payments");
    me.press("Terminal");
    me.types(&format!("cd /; {}; sleep 60", says_42("gone")));
    me.key("enter");
    me.sees("gone-42");
    me.press_tab("sleep");
    me.press("Search or run a command");
    me.types("Finish the mission");
    me.key("enter");
    me.sees("This is still left:");
    me.press("Finish");
    me.sees("sleep is running in the terminal.");
});

everywhere!(
    finish_names_what_was_typed_in_a_tab_not_opened_since_a_restart,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let topic = topic(sb, &["api"]);
            for name in ["notes.txt", "other.txt"] {
                std::fs::write(topic.trees[0].join(name), "As it was").unwrap();
            }
            of = Some(topic);
        });
        me.press("Retry payments");
        me.press_tab("Files");
        me.press("notes.txt");
        me.finds_written("As it was");
        me.press("Edit");
        me.types("Wait longer. ");
        me.finds_written("Wait longer. ");
        me.press("other.txt");
        me.restarts();
        me.goes_to("Retry payments");
        me.press("Search or run a command");
        me.types("Finish the mission");
        me.key("enter");
        me.sees("This is still left:");
        me.sees("notes.txt is not saved");
        me.press("Finish");
        me.sees("Finished: Retry payments");
    }
);

everywhere!(
    a_mission_finished_unseen_tells_what_was_not_saved,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let topic = topic(sb, &["api"]);
            sb.commit(&topic.trees[0], "notes.txt", "As it was", "Notes");
            of = Some(topic);
        });
        me.press("Retry payments");
        me.press_tab("Files");
        me.press("notes.txt");
        me.finds_written("As it was");
        me.press("Edit");
        me.types("Wait longer. ");
        me.finds_written("Wait longer. ");
        me.press_tab("Changes");
        me.goes_to("Home");
        me.restarts();
        me.stands_still();
        let ends = EditSession::Archive(of.as_ref().unwrap().set.id.clone());
        let ended = (me.cx).update(|_, cx| Workspace::get(cx).scope().edit_session(cx, ends));
        me.cx.foreground_executor().block_test(ended).unwrap();
        me.sees("notes.txt is kept as a draft");
        me.press("Open");
        me.finds_written("Wait longer. ");
    }
);

everywhere!(what_was_typed_outlives_an_agent_that_finishes, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api"]);
        sb.commit(&topic.trees[0], "notes.txt", "As it was", "Notes");
        of = Some(topic);
    });
    me.press("Retry payments");
    me.press_tab("Files");
    me.press("notes.txt");
    me.finds_written("As it was");
    me.press("Edit");
    me.types("Wait longer. ");
    me.finds_written("Wait longer. ");
    me.goes_to("Retry payments");
    let act = r#"{"action": "finish", "args": {"result": "Payments wait longer"}}"#;
    me.types(&format!("Finish the session\nfake: wait go; act {act}"));
    me.key("enter");
    me.sees("Thinking");
    me.goes_to("Home");
    std::fs::write(me.sb.path("claude/go"), "").unwrap();
    me.sees("notes.txt is kept as a draft");
    me.press("Open");
    me.finds_written("Wait longer. ");
});

everywhere!(a_finish_that_goes_on_is_not_cut_off, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api"]);
        fs::write(topic.trees[0].join("notes.md"), "Two services retry.\n").unwrap();
        of = Some(topic);
    });
    me.press("Retry payments");
    me.menu_of("Retry payments");
    me.press("Finish…");
    me.sees("1 file not committed");
    me.press_and_at_once("Finish", &["escape"]);
    me.sees("Finished: Retry payments");
    me.sees_no("This is still left:");
    me.press("History");
    me.sees("Retry payments");
});

everywhere!(finish_says_what_is_left_and_keeps_it, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let mut topic = topic(sb, &["api", "web"]);
        topic.open_mr(sb, 0, 142, &[("test", Status::Success)]);
        topic.open_mr(sb, 1, 88, &[]);
        fs::write(topic.trees[0].join("notes.md"), "Two services retry.\n").unwrap();
        sb.commit(&topic.trees[1], "more", "more", "More");
        of = Some(topic);
    });
    let topic = of.unwrap();
    me.press("Retry payments");
    let left = |me: &mut Person| {
        me.menu_of("Retry payments");
        me.press("Finish…");
        me.sees("1 file not committed");
        me.sees("!142 is not merged");
        me.sees("1 commit not pushed");
        me.sees("!88 is not merged");
    };
    left(me);
    me.press("Cancel");
    me.sees_no("This is still left:");
    left(me);
    me.press("Finish");
    me.sees("Finished: Retry payments");
    assert!(topic.trees[0].join("notes.md").exists());
    me.comes_to("the clean worktree stays", |_| !topic.trees[1].exists());
    let kept = me
        .sb
        .git(&topic.repos[1], &["log", "-1", "--format=%s", "retry"]);
    assert_eq!(kept, "More");
});

everywhere!(a_request_is_named_also_when_git_failed_at_first, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let mut topic = topic(sb, &["api"]);
        topic.open_mr(sb, 0, 142, &[]);
        fs::write(topic.trees[0].join("notes.md"), "Two services retry.\n").unwrap();
        let at = ["rev-parse", "--path-format=absolute", "--git-path", "index"];
        let index = sb.git(&topic.trees[0], &at);
        let whole = fs::read(&index).unwrap();
        fs::write(&index, "no index").unwrap();
        of = Some((topic, index, whole));
    });
    let (_topic, index, whole) = of.unwrap();
    me.press("Retry payments");
    me.menu_of("Retry payments");
    me.press("Finish…");
    me.sees("Finish Retry payments");
    fs::write(index, whole).unwrap();
    me.sees("1 file not committed");
    me.sees("!142 is not merged");
});

everywhere!(finish_tells_what_it_could_not_read, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let mut topic = topic(sb, &["api"]);
        topic.open_mr(sb, 0, 142, &[("test", Status::Success)]);
        of = Some(topic);
    });
    let topic = of.unwrap();
    me.press("Retry payments");
    me.shows_the_panel();
    me.sees("Checks passed, ready to merge");
    topic.forge.fail("/merge_requests");
    me.restarts();
    // The threads of the other machine cannot be held.
    let busy = (place != Place::OtherMachine).then(|| me.has_no_free_thread());
    me.menu_of("Retry payments");
    me.press("Finish…");
    if busy.is_some() {
        me.waits(4);
        me.sees("Still looking at what is left…");
        assert_eq!(me.stands_still().times("Nothing is left"), 0);
    }
    drop(busy);
    me.sees("its merge request could not be read");
    me.press("Cancel");

    let at = ["rev-parse", "--path-format=absolute", "--git-path", "index"];
    fs::write(me.sb.git(&topic.trees[0], &at), "no index").unwrap();
    me.sees("Status unavailable");
    me.menu_of("Retry payments");
    me.press("Finish…");
    me.sees("its files could not be read");
    me.press("Cancel");
});

everywhere!(merged_work_is_finished_and_comes_back, |place| {
    let mut tree = std::path::PathBuf::new();
    let me = &mut Person::at(place, |sb| {
        let api = common::repo(sb, "api");
        tree = sb.path("topic");
        let at = tree.display().to_string();
        sb.git(&api, &["worktree", "add", "-qb", "topic", &at]);
        sb.commit(&tree, "notes.txt", "one", "Notes");
        let ws = common::mission::workspace(sb);
        detached_core::sessions::adopt(&sb.state, &ws, "Retry payments", &[at]).unwrap();
    });
    me.press("Retry payments");
    me.sees("What should we work on");
    me.types("fake: say It waits longer");
    me.key("enter");
    me.sees("It waits longer");
    me.menu_of("Retry payments");
    me.press("Finish…");
    me.sees("1 commit not merged");
    me.press("Cancel");
    me.goes_to("Home");
    me.press("Merge");
    me.sees("Merged topic into main");
    me.press("Retry payments");
    me.press("Finish");
    me.sees("Finished: Retry payments");
    me.comes_to("the worktree stays", |_| !tree.exists());
    me.goes_to("History");
    me.press("Retry payments");
    me.press("Bring back");
    me.sees("api: its worktree is made again from topic.");
    me.press_by("Cancel", "Bring back");
    me.sees("It waits longer");
    me.comes_to("the worktree is not made", |_| {
        tree.join("notes.txt").exists()
    });
});

everywhere!(a_finish_says_that_main_is_not_pushed, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        let at = sb.path("topic").display().to_string();
        sb.git(&api, &["worktree", "add", "-qb", "topic", &at]);
        sb.commit(&sb.path("topic"), "notes.txt", "one", "Notes");
        let ws = common::mission::workspace(sb);
        detached_core::sessions::adopt(&sb.state, &ws, "Retry payments", &[at]).unwrap();
    });
    me.press("Merge");
    me.sees("Merged topic into main");
    me.press("Retry payments");
    me.sees("What should we work on");
    me.menu_of("Retry payments");
    me.press("Finish…");
    me.sees("In main of api, 1 commit is not pushed.");
});

everywhere!(all_missions_of_one_workspace_are_finished, |place| {
    let me = &mut Person::at(place, |sb| {
        for name in ["api", "web"] {
            mission(sb, name);
        }
        let other = api::save_workspace(&sb.state, "Another".into(), None).unwrap();
        let theirs = common::repo(sb, "docs");
        api::add_folder(&sb.state, Some(other.clone()), theirs.display().to_string()).unwrap();
        detached_core::sessions::new_mission(&sb.state, Some(&other)).unwrap();
    });
    me.goes_to("History");
    me.press_by("Repository", "More");
    me.press("Finish every mission…");
    me.sees("Finish every mission of");
    me.sees("1 commit not merged");
    me.press("Finish");
    me.sees("Finished 2 missions.");
    me.sees("Live");
    me.press_by("Repository", "More");
    me.press("Finish every mission…");
    me.sees("There are no missions to finish.");
    me.cannot("Finish");
});

everywhere!(a_mission_whose_worktree_is_gone_is_finished, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api"]);
        fs::remove_dir_all(&topic.trees[0]).unwrap();
        of = Some(topic);
    });
    me.press("Retry payments");
    me.shows_the_panel();
    me.sees("api: worktree removed");
    me.menu_of("Retry payments");
    me.press("Finish…");
    me.sees("Nothing needs you");
    me.sees_no("Retry payments");
});

everywhere!(
    finish_every_mission_names_which_mission_each_running_agent_belongs_to,
    |place| {
        let me = &mut Person::at(place, |sb| {
            for name in ["api", "web"] {
                mission(sb, name);
            }
        });
        for (name, reply) in [
            ("api work", "Working on api"),
            ("web work", "Working on web"),
        ] {
            me.goes_to(name);
            me.sees("What should we work on");
            me.press_field("Message");
            me.says(&format!("Go\nfake: say {reply}; wait never"));
            me.sees(reply);
        }
        me.goes_to("History");
        me.press_by("Repository", "More");
        me.press("Finish every mission…");
        me.sees("Finish every mission of");
        me.sees("api work Claude Agent works");
        me.sees("web work Claude Agent works");
    }
);

everywhere!(two_missions_finished_at_once_are_both_finished, |place| {
    let me = &mut Person::at(place, |sb| {
        mission(sb, "api");
        mission(sb, "web");
    });
    for name in ["api work", "web work"] {
        me.goes_to(name);
        me.sees("What should we work on");
    }
    let held = me.work_waits();
    for name in ["web work", "api work"] {
        me.goes_to(name);
        me.orders("Finish the mission…");
    }
    drop(held);
    me.sees("Finish api work");
    me.sees("This is still left:");
    me.press("Finish");
    me.sees_no("Finishing…");
    me.sees("web work is not finished: something is left");
    me.press("Open");
    me.sees("Finish web work");
    me.sees("This is still left:");
    me.press("Finish");
    me.sees_no("Finishing…");
    me.goes_to("History");
    me.sees("api work");
    me.sees("web work");
});

everywhere!(
    finish_while_away_notifies_when_something_is_left_and_finishes_when_clean,
    |place| {
        let me = &mut Person::at(place, |sb| {
            mission(sb, "api");
            let ws = common::mission::workspace(sb);
            let (_, empty) = sessions::new_mission(&sb.state, Some(&ws)).unwrap();
            sessions::rename(&sb.state, &ws, &empty.id, "Clean work").unwrap();
        });
        me.goes_to("Clean work");
        me.sees("What should we work on");
        let held = me.work_waits();
        me.orders("Finish the mission…");
        me.goes_to("Repositories");
        drop(held);
        me.sees("Finished: Clean work");
        assert_eq!(me.stands_still().times("This is still left:"), 0);

        me.goes_to("api work");
        me.sees("What should we work on");
        let held = me.work_waits();
        me.orders("Finish the mission…");
        me.key("secondary-,");
        me.sees("Appearance");
        drop(held);
        me.sees("api work is not finished: something is left");
        assert_eq!(me.stands_still().times("This is still left:"), 0);
        me.press("Open");
        me.sees("Finish api work");
        me.sees("This is still left:");
        me.press("Finish");
        me.sees("Finished: api work");
    }
);

everywhere!(what_was_typed_opens_again_after_a_finish, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api"]);
        sb.commit(&topic.trees[0], "notes.txt", "As it was", "Notes");
        of = Some(topic);
    });
    me.press("Retry payments");
    me.press_tab("Files");
    me.press("notes.txt");
    me.finds_written("As it was");
    me.press("Edit");
    me.types("Wait longer. ");
    me.finds_written("Wait longer. ");
    me.menu_of("Retry payments");
    me.press("Finish…");
    me.sees("notes.txt is not saved");
    me.press("Finish");
    me.sees("notes.txt is kept as a draft");
    me.press("Open");
    me.finds_written("Wait longer. ");
});

#[cfg(unix)]
everywhere!(
    a_running_command_is_named_before_a_finish_stops_anything,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| of = Some(topic(sb, &["api"])));
        me.press("Retry payments");
        me.sees("What should we work on");
        me.types("Mend it\nfake: wait go; say Mended");
        me.key("enter");
        me.sees("Thinking");
        me.press("Terminal");
        me.types("sleep 600");
        me.key("enter");
        me.menu_of("Retry payments");
        me.press("Finish…");
        me.sees("end it first");
        me.press("Finish");
        me.sees("Still at work: ");
        me.press("Cancel");
        fs::write(me.sb.path("claude/go"), "").unwrap();
        me.goes_to("Retry payments");
        me.sees("Mended");
    }
);

everywhere!(a_finish_names_what_goes_with_the_worktree, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let api = common::repo(sb, "api");
        sb.commit(&api, ".gitignore", ".env\n*.log\n", "Leave these");
        fs::write(api.join(".env"), "KEY=1\n").unwrap();
        let files = [(std::path::PathBuf::new(), b"copies = [\".env\"]\n".to_vec())].into();
        let store = RepoStore::open(&sb.state, &api).unwrap();
        store
            .write(&sb.state, Kind::Recipes, RECIPE, &files)
            .unwrap();
        let tree = sb.path("topic");
        let at = tree.display().to_string();
        sb.git(&api, &["worktree", "add", "-qb", "topic", &at]);
        fs::write(tree.join(".env"), "KEY=2\n").unwrap();
        fs::write(tree.join("run.log"), "ran").unwrap();
        let ws = common::mission::workspace(sb);
        detached_core::sessions::adopt(&sb.state, &ws, "Retry payments", &[at]).unwrap();
        of = Some(tree);
    });
    me.menu_of("Retry payments");
    me.press("Finish…");
    me.sees(".env was changed there");
    me.press("Finish");
    me.sees("With the worktrees go api: 2 ignored paths (.env, run.log).");
    me.comes_to("the worktree stays", |_| !of.as_ref().unwrap().exists());
});

everywhere!(
    what_is_written_after_the_card_outlives_a_forced_finish,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let topic = topic(sb, &["api", "web"]);
            fs::write(topic.trees[0].join("draft.md"), "Not needed\n").unwrap();
            of = Some(topic);
        });
        let topic = of.unwrap();
        me.press("Retry payments");
        me.sees("What should we work on");
        me.says("Finish\nfake: act {\"action\": \"finish\", \"args\": {\"result\": \"Done\", \"force\": true}}; say Tried");
        me.sees("files will be discarded");
        let late = topic.trees[1].join("late.md");
        fs::write(&late, "Written while the card waited\n").unwrap();
        me.press("Allow once");
        me.hears("Tried");
        assert!(late.exists());
        me.sees("2 repos");
        me.says("Again\nfake: act {\"action\": \"finish\", \"args\": {\"result\": \"Done\", \"force\": true}}");
        me.sees("files will be discarded");
        me.press("Allow once");
        me.sees("Nothing needs you");
        assert!(!late.exists());
    }
);

everywhere!(finish_names_what_came_into_the_mission_meanwhile, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api", "web"]);
        let (ws, id) = (&topic.ws, &topic.set.id);
        let [api, web] = [0, 1].map(|at| topic.trees[at].clone());
        let web_repo = &topic.set.members[1].repo;
        sessions::drop_member(&sb.state, ws, id, web_repo).unwrap();
        fs::write(api.join("a.md"), "Kept\n").unwrap();
        fs::write(web.join("a.md"), "Kept\n").unwrap();
        fs::write(web.join("b.md"), "Kept\n").unwrap();
        of = Some(topic);
    });
    let topic = of.unwrap();
    me.menu_of("Retry payments");
    me.press("Finish…");
    me.sees("1 file not committed");
    me.sees_no("2 files not committed");
    let tree = topic.trees[1].display().to_string();
    me.another_saves(|core| {
        sessions::add_existing(core, &topic.ws, &topic.set.id, &tree).unwrap();
    });
    match place {
        Place::OtherMachine => me.over_there(Person::comes_back),
        _ => me.comes_back(),
    }
    me.sees("2 files not committed");
});

everywhere!(
    finish_every_mission_with_none_keeps_main_tabs_and_says_so,
    |place| {
        let me = &mut Person::at(place, |sb| {
            let api = common::repo(sb, "api");
            fs::write(api.join("notes.txt"), "As it was\n").unwrap();
        });
        me.sizes(1600., 1000.);
        me.goes_to("Home");
        me.press("New chat");
        me.sees("What should we work on");
        me.says("Hold\nfake: say Holding; wait never");
        me.sees("Holding");
        me.shows_the_panel();
        me.press_tab("Files");
        me.press("notes.txt");
        me.finds_written("As it was");

        me.orders("Finish every mission…");
        me.sees("Finish every mission of");
        me.sees("Claude Agent works");
        me.press("Finish");
        me.sees("Finished. Nothing went into History.");
        assert_eq!(me.stands_still().times("Finished 1 missions"), 0);

        me.goes_to("Hold");
        me.finds_written("As it was");
    }
);

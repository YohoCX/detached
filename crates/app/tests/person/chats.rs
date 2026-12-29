//! The menu of missions and chats, and what one does with a whole chat.

use crate::common;
use crate::hand::{Person, Place, everywhere, own};
use crate::work::{begins_over, begins_to};

/// Three missions, the last on top.
fn three(place: Place) -> Person {
    let mut me = Person::at(place, |sb| {
        common::step_by_step(sb);
        for repo in ["api", "docs", "web"] {
            common::pushed(sb, repo);
        }
    });
    for (repo, name) in [("api", "First"), ("docs", "Second"), ("web", "Third")] {
        begins(&mut me, repo, &format!("{name}\nfake: say {name} is done"));
        me.hears(&format!("{name} is done"));
    }
    me.sees("Working 0");
    me
}

/// Opens a new chat of all repositories and says `words` in it.
fn chats(me: &mut Person, words: &str) {
    me.goes_to("Home");
    me.press("New chat");
    me.sees("What should we work on");
    me.says(words);
}

/// Gives `words` to an agent of its own in `repo`.
fn begins(me: &mut Person, repo: &str, words: &str) {
    me.key("secondary-n");
    me.press(repo);
    me.key("secondary-n");
    me.types(words);
    me.key("enter");
}

everywhere!(missions_stand_in_the_order_one_gave_them, |place| {
    let me = &mut three(place);
    me.goes_to("Home");
    me.sees_over("Third", "Second");
    me.sees_over("Second", "First");
    me.drags_to("First", "Third");
    me.sees_over("First", "Third");
    me.sees_over("Third", "Second");
    me.restarts();
    me.sees_over("First", "Third");
    me.sees_over("Third", "Second");
    me.sees("First is done");
});

everywhere!(what_wants_the_person_stands_first, |place| {
    let me = &mut three(place);
    me.goes_to("First");
    me.says("Look\nfake: wait gate; ask");
    me.goes_to("Second");
    me.sees("Working 1");
    std::fs::write(me.sb.path("claude/gate"), "").unwrap();
    me.sees("Needs you 1");
    me.sees_over("First", "Third");
    me.press("Needs you 1");
    me.sees_no("Third");
    me.goes_to("Home");
    me.press("Not now");
    me.sees("Nothing waits for you");
    me.restarts();
    me.sees("Nothing waits for you");
    me.press("Show all");
    me.sees("Third");
});

everywhere!(an_archived_chat_comes_back_beside_another, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        common::pushed(sb, "web");
    });
    for name in ["Zebra", "Giraffe"] {
        chats(me, &format!("{name} question\nfake: say {name} answer"));
        me.sees(&format!("{name} answer"));
    }
    me.menu_of("Giraffe question");
    me.press("Archive conversation");
    me.sees("The conversation is archived");
    me.sees_no("Giraffe answer");
    me.press("Undo");
    me.sees("Giraffe answer");
});

everywhere!(a_chat_is_found_put_away_and_deleted, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        common::pushed(sb, "web");
    });
    for name in ["Zebra", "Giraffe"] {
        chats(
            me,
            &format!("{name} question\nfake: say {name} answer; hang"),
        );
        me.sees(&format!("{name} answer"));
    }
    let find = |me: &mut Person| {
        me.key("secondary-k");
        me.types("zebra");
    };
    find(me);
    me.key("enter");
    me.sees("Zebra answer");
    me.types("Not sent yet");
    me.menu_of("Zebra question");
    me.press("End chat");
    me.sees("Zebra question is in History");
    me.sees("Under Chats without a mission");
    me.press("Undo");
    me.sees("Zebra answer");
    me.finds_written("Not sent yet");
    me.menu_of("Zebra question");
    me.press("Archive conversation");
    me.sees("The conversation is archived");
    me.sees_no("Zebra answer");
    me.press("Undo");
    me.sees("Zebra answer");
    me.finds_written("Not sent yet");
    me.menu_of("Zebra question");
    me.press("Delete conversation");
    me.sees("Delete this conversation?");
    me.key("enter");
    me.sees_no("Delete this conversation?");
    me.menu_of("Zebra question");
    me.press("Delete conversation");
    me.press_by("Cancel", "Delete");
    me.sees_no("Zebra");
    let kept = me.sb.path("claude/projects");
    let left = || {
        let folders = std::fs::read_dir(&kept).unwrap();
        folders
            .flat_map(|f| std::fs::read_dir(f.unwrap().path()).unwrap())
            .count()
    };
    me.comes_to("what was said is still on the disk", |_| left() == 1);
    me.restarts();
    find(me);
    me.sees("New mission “zebra”");
    me.sees_no("Zebra question");
    me.sees("Giraffe question");
});

everywhere!(a_name_is_given_by_the_person_and_by_the_agent, |place| {
    let me = &mut three(place);
    me.goes_to("Second");
    me.menu_of("Second");
    me.press("Rename");
    me.key("secondary-a");
    me.types("Mine");
    me.key("enter");
    me.sees_no("Rename");
    let title = r#"act {"action":"title","args":{"title":"Its own"}}"#;
    chats(me, &format!("Zebra question\nfake: {title}; say Named"));
    me.hears("Named");
    me.restarts();
    for name in ["Its own", "Third", "Mine", "First"] {
        me.sees(name);
    }
    me.goes_to("Mine");
    me.comes_to("its chat is not open", |look| look.said("Second") == 1);
    me.sees_no("Zebra question");
});

everywhere!(a_chat_a_person_named_keeps_its_name, |place| {
    let me = &mut three(place);
    let title = r#"act {"action":"title","args":{"title":"Its own"}}"#;
    chats(me, "Zebra question\nfake: say Hello");
    me.hears("Hello");
    me.menu_of("Zebra question");
    me.press("Rename");
    me.key("secondary-a");
    me.types("Mine");
    me.key("enter");
    me.sees_no("Rename");
    me.press_field("Message");
    me.says(&format!("Again\nfake: {title}; say Named"));
    me.hears("Named");
    me.sees("The owner named this chat");
    me.sees("Mine");
    me.sees_no("Its own");
});

everywhere!(a_mission_is_put_away_while_its_agent_works, |place| {
    let me = &mut three(place);
    me.goes_to("Second");
    me.says("Look\nfake: say Looking; hang");
    me.hears("Looking");
    me.types("Half a thought");
    me.menu_of("Second");
    me.press("Archive");
    me.sees("Stopping…");
    me.waits(6);
    me.sees("Second is in History");
    me.sees_no("Looking");
    me.press("Undo");
    me.finds_written("Half a thought");
    me.key("secondary-a");
    me.says("Look\nfake: say Looking on; hang");
    me.hears("Looking on");
    me.menu_of("Second");
    me.press("Delete…");
    me.press_by("Cancel", "Delete");
    me.waits(6);
    me.sees_no("Delete Second?");
    me.restarts();
    me.sees("Third");
    me.sees_no("Second");
});

#[test]
fn keys_go_through_the_missions_that_are_shown() {
    let me = &mut three(Place::Here);
    me.goes_to("Home");
    me.sees_over("Third", "Second");
    me.goes_to("First");
    for (key, says) in [
        ("down", "Third"),
        ("down", "Second"),
        ("down", "First"),
        ("up", "Second"),
    ] {
        me.key(&format!("alt-{key}"));
        me.comes_to(&format!("{says} is not open"), |look| look.said(says) == 1);
    }
}

#[test]
fn a_chat_that_is_only_looked_at_starts_no_agent() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    me.press("New chat");
    me.sees("What should we work on");
    me.press_by("Search or run a command", "More");
    me.sees("It starts with your first message");
    me.restarts();
    let ran = me.sb.path("claude/fake.log");
    assert!(!ran.exists());
}

#[test]
fn a_mission_whose_folder_is_gone_is_still_read() {
    let me = &mut three(Place::Here);
    let tree = me.tree("feature/mission");
    me.goes_to("First");
    let next = me.closes();
    std::fs::remove_dir_all(tree).unwrap();
    me.opens(next);
    me.goes_to("First");
    me.sees("Worktree removed");
    me.says("Look\nfake: say Still here");
    me.hears("Still here");
    std::fs::remove_dir_all(me.sb.path("claude/projects")).unwrap();
    me.restarts();
    me.goes_to("Second");
    me.sees("The transcript is unavailable.");
}

everywhere!(
    a_chat_closed_while_its_next_agent_starts_keeps_its_talk,
    |place| {
        let words = "Retry payments\nfake: say From Claude";
        let me = &mut begins_over(place, words, "{}", |sb, _| common::codex(sb));
        me.hears("From Claude");
        me.press("Default model");
        me.press("Agent");
        me.press("Codex");
        me.sees("Codex goes on from your next message");
        let never = me.sb.path("codex-home/fake-never-opens");
        std::fs::write(&never, "").unwrap();
        me.says("And you?\nfake: say Both\nacp: say Both");
        me.sees("Starting Codex");
        match place {
            Place::OtherMachine => me.starts_anew_there(),
            _ => me.restarts(),
        }
        std::fs::remove_file(never).unwrap();
        me.goes_to("Retry payments");
        me.hears("From Claude");
        me.press("Send now");
        me.hears("Both");
        me.hears("From Claude");
        me.sees_no("The transcript is unavailable.");
    }
);

everywhere!(an_ended_chat_is_read_in_history_and_goes_on, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
    });
    chats(me, "Zebra question\nfake: say Zebra answer");
    me.hears("Zebra answer");
    me.says("Look\nfake: say Second answer");
    me.hears("Second answer");
    me.menu_of("Zebra question");
    me.press("End chat");
    me.press("History");
    me.press_by("Search or run a command", "More");
    me.press("Chats without a mission");
    me.stands_still();
    me.press_words("Zebra question");
    me.hears("Zebra answer");
    me.hears("Second answer");
    me.press("Back");
    me.menu_of_words("Zebra question");
    me.press("Unarchive conversation");
    me.sees("Every chat belongs to a mission");
    me.key("secondary-k");
    me.types("zebra");
    me.key("enter");
    me.hears("Second answer");
    me.says("Go on\nfake: session");
    me.sees("resumed ");
});

#[test]
fn an_ended_chat_of_a_machine_out_of_reach_is_read_once_it_is_back() {
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        common::pushed(sb, "api");
    });
    chats(me, "Zebra question\nfake: say Zebra answer");
    me.hears("Zebra answer");
    me.menu_of("Zebra question");
    me.press("End chat");
    me.press("History");
    me.press_by("Search or run a command", "More");
    me.press("Chats without a mission");
    me.stands_still();
    me.loses_the_line();
    me.press_words("Zebra question");
    me.sees("Retry");
    me.has_the_line_again();
    me.hears("Zebra answer");
}

#[test]
fn what_a_turn_used_is_counted_as_it_ends() {
    let me = &mut begins_to(Place::Here, "Retry payments\nfake: say Payments wait", "{}");
    me.hears("Payments wait");
    me.sees_no("Working 1");
    me.says("Look\nfake: wait gate; say Looked");
    me.press("History");
    me.sees("110 tokens");
    std::fs::write(me.sb.path("claude/gate"), "").unwrap();
    me.sees("220 tokens");
    me.goes_to("Usage");
    me.sees("2 turns");
}

#[test]
fn a_chat_over_all_repositories_knows_each() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        common::pushed(sb, "web");
    });
    chats(me, "Look\nfake: query { workspace { repos { path } } }");
    me.sees(&own("repos/api"));
    me.sees(&own("repos/web"));
}

everywhere!(what_is_written_in_a_new_chat_outlives_its_tab, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    let anew = |me: &mut Person| {
        me.goes_to("Home");
        me.press_by("Terminal", "New chat");
        me.sees("What should we work on");
    };
    anew(me);
    me.types("Half a task");
    me.finds_written("Half a task");
    me.key("secondary-w");
    me.comes_to("the tab stays", |look| !look.holds("Half a task"));
    anew(me);
    me.finds_written("Half a task");
    me.key("secondary-w");
    me.comes_to("the tab stays", |look| !look.holds("Half a task"));
    me.restarts();
    anew(me);
    me.finds_written("Half a task");
});

#[test]
fn what_is_written_to_a_chat_whose_folder_is_gone_waits_for_the_folder() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    chats(me, "Zebra question\nfake: say Zebra answer");
    me.hears("Zebra answer");
    me.restarts();
    me.key("secondary-k");
    me.types("zebra");
    me.key("enter");
    me.hears("Zebra answer");
    let (here, away) = (me.sb.path("repos"), me.sb.path("away"));
    me.until("the folder is held", |_| std::fs::rename(&here, &away).ok());
    me.says("Not sent yet");
    me.sees("What you wrote is kept with the chat");
    me.until("the folder is held", |_| std::fs::rename(&away, &here).ok());
    me.key("secondary-w");
    me.press("History");
    me.press_by("Search or run a command", "More");
    me.press("Chats without a mission");
    me.stands_still();
    me.menu_of_words("Zebra question");
    me.press("Unarchive conversation");
    me.stands_still();
    me.key("secondary-k");
    me.types("zebra");
    me.key("enter");
    me.finds_written("Not sent yet");
}

#[test]
fn what_is_written_over_an_ended_chat_goes_with_it() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    chats(me, "Zebra question\nfake: say Zebra answer");
    me.hears("Zebra answer");
    me.types("Not sent yet");
    me.finds_written("Not sent yet");
    me.menu_of("Zebra question");
    me.press("End chat");
    me.sees("Zebra question is in History");
    me.goes_to("Home");
    me.press("New chat");
    me.sees("What should we work on");
    let look = me.stands_still();
    assert!(!look.holds("Not sent yet"), "{}", look.describe());
}

#[test]
fn a_mission_is_dragged_only_among_those_that_stand_alike() {
    let me = &mut three(Place::Here);
    me.goes_to("First");
    me.says("Look\nfake: ask Bash {\"command\":\"echo hi\"}");
    me.sees("Allow once");
    me.goes_to("Second");
    me.sees("Needs you 1");
    me.sees_over("First", "Third");
    me.sees_over("Third", "Second");
    me.drags_to("Third", "First");
    me.stands_still();
    me.sees_over("Third", "Second");
    me.drags_to("Second", "Third");
    me.sees_over("Second", "Third");
    me.sees_over("First", "Second");
}

#[test]
fn alt_and_an_arrow_go_through_missions_and_chats() {
    let me = &mut three(Place::Here);
    for name in ["Zebra", "Giraffe"] {
        chats(me, &format!("{name} question\nfake: say {name} answer"));
        me.hears(&format!("{name} answer"));
    }
    let is_at = |me: &mut Person, name: &str| me.comes_to(name, |l| l.said(name) == 1);
    me.goes_to("Third");
    is_at(me, "Third");
    me.goes_to("Home");
    me.key("alt-down");
    is_at(me, "Third");

    me.goes_to("First");
    is_at(me, "First");
    let top = |me: &mut Person, name: &str| me.place_of(&format!("{name} question")).y;
    let last = match top(me, "Zebra") < top(me, "Giraffe") {
        true => "Giraffe answer",
        false => "Zebra answer",
    };
    me.keys_at_once(&["alt-down", "alt-down"]);
    me.hears(last);

    me.goes_to("First");
    me.says("Look\nfake: wait gate");
    me.press("Working 1");
    me.sees_no("Third");
    me.goes_to("Home");
    // The menu goes away, and its filter with it.
    me.key("secondary-2");
    me.key("alt-down");
    is_at(me, "First");
    me.key("alt-down");
    is_at(me, "Third");
}

everywhere!(an_empty_chat_is_there_once_and_can_be_ended, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    let listed = |me: &mut Person| {
        let edge = me.line("menu.edge").at.left();
        let look = me.stands_still();
        let all = look.called("New chat");
        all.iter().filter(|e| e.bounds().right() <= edge).count()
    };
    for _ in 0..3 {
        me.goes_to("Home");
        me.press_by("Terminal", "New chat");
        me.sees("What should we work on");
    }
    assert_eq!(listed(me), 1);
    me.menu_of("New chat");
    me.press("End chat");
    me.sees_no("What should we work on");
    assert_eq!(listed(me), 0);
});

everywhere!(a_chat_whose_folder_is_gone_is_still_read, |place| {
    // A chat over folders with nothing in common has one of its own.
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        let (web, apart) = (common::pushed(sb, "web"), sb.path("apart"));
        std::fs::create_dir(&apart).unwrap();
        std::fs::rename(web, apart.join("web")).unwrap();
        let ws = common::mission::workspace(sb);
        let apart = apart.display().to_string();
        sb.state.add_folder(Some(ws), apart).unwrap();
    });
    let list = me.sb.state.data_dir.join("sessions.json");
    chats(me, "Zebra\nfake: say Zebra answer");
    me.hears("Zebra answer");
    let folder = me.until("the chat is not written down", |_| {
        let all: serde_json::Value = serde_json::from_slice(&std::fs::read(&list).ok()?).ok()?;
        let one = all.as_object()?.values().find(|e| e["home"].is_object())?;
        Some(one["cwd"].as_str()?.to_owned())
    });
    me.menu_of("Zebra");
    me.press("End chat");
    me.sees("Zebra is in History");
    std::fs::remove_dir_all(folder).unwrap();
    me.press("Undo");
    me.hears("Zebra answer");
    me.sees("Go on in a new mission");
});

everywhere!(
    a_mission_s_only_chat_does_not_close_with_the_tab_key,
    |place| {
        let me = &mut begins_to(place, "Retry payments\nfake: say Payments wait", "{}");
        me.hears("Payments wait");
        me.press_field("Message");
        me.key("secondary-w");
        let look = me.stands_still();
        assert!(look.answers("Payments wait"), "{}", look.describe());
        assert!(!look.says("Opening the chat…"), "{}", look.describe());
    }
);

#[test]
fn end_chat_is_disabled_while_offline() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    chats(me, "Zebra question\nfake: say Zebra answer");
    me.hears("Zebra answer");
    me.loses_the_line();
    me.menu_of("Zebra question");
    me.cannot("End chat");
    me.sees("Its machine is not connected");
    me.key("escape");
    me.has_the_line_again();
    me.menu_of("Zebra question");
    me.press("End chat");
    me.sees("Zebra question is in History");
}

#[test]
fn end_chat_is_disabled_while_in_a_terminal() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    chats(me, "Mend it\nfake: say Done");
    me.hears("Done");
    me.sees_no("Working 1");
    me.press_by("/", "More");
    me.press("Continue in a terminal");
    me.sees("Opened in a terminal");
    me.sees("Close fake_claude");
    me.menu_of("Mend it");
    me.cannot("End chat");
    me.sees("The conversation is in a terminal now");
    me.key("escape");
    me.press("Close fake_claude");
    me.press_by("Cancel", "Close");
    me.sees_no("Opened in a terminal");
    me.menu_of("Mend it");
    me.press("End chat");
    me.sees("Mend it is in History");
}

#[test]
fn continuing_in_a_terminal_after_another_act_waits_in_the_strip() {
    let me = &mut Person::at(Place::Here, |sb| {
        _ = common::pushed(sb, "api");
        crate::past::mission(sb, "web");
    });
    chats(me, "Mend it\nfake: say Done");
    me.hears("Done");
    me.sees_no("Working 1");

    me.press_by("/", "More");
    let busy = me.has_no_free_thread();
    me.press("Continue in a terminal");
    me.sees("Opened in a terminal");
    me.menu_of("Mend it");
    me.cannot("End chat");
    me.key("escape");
    drop(busy);
    me.sees("Running in terminal");
    let look = me.stands_still();
    assert_eq!(look.buttons("Close fake_claude"), 0, "{}", look.describe());
    me.press("Terminal");
    me.sees("Close fake_claude");
    me.press("Close fake_claude");
    me.press_by("Cancel", "Close");
    me.sees_no("Opened in a terminal");

    me.press("Terminal");
    me.sees("Hide terminal");
    let before = me.cx.update(|_, cx| {
        detached_app::terminal::Terminals::global(cx)
            .read(cx)
            .docked
            .len()
    });
    me.press_by("/", "More");
    let busy = me.has_no_free_thread();
    me.press("Continue in a terminal");
    me.sees("Opened in a terminal");
    me.goes_to("web work");
    me.sees("web · topic-web");
    drop(busy);
    common::wait_until(&mut me.cx, |cx| {
        cx.update(|_, cx| {
            detached_app::terminal::Terminals::global(cx)
                .read(cx)
                .docked
                .len()
                > before
        })
    });
    let look = me.stands_still();
    assert_eq!(look.buttons("Close fake_claude"), 0, "{}", look.describe());
    assert!(!look.says("Running in terminal"), "{}", look.describe());
    me.goes_to("Mend it");
    me.sees("Close fake_claude");
    me.press("Close fake_claude");
    me.press_by("Cancel", "Close");
    me.sees_no("Opened in a terminal");
    me.menu_of("Mend it");
    me.press("End chat");
    me.sees("Mend it is in History");
}

#[test]
fn gone_folder_chat_does_not_open_in_another_mission_switched_to_meanwhile() {
    use gpui_kit::test::TestWindowExt;
    use kernel::workspace::Workspace;

    let mut api = std::path::PathBuf::new();
    let me = &mut Person::at(Place::Here, |sb| {
        api = common::pushed(sb, "api");
        crate::past::mission(sb, "web");
    });
    let api_str = api.display().to_string();
    me.cx
        .update(|_, cx| detached_app::chat::new_chat(api_str, cx));
    me.sees("What should we work on");
    me.press_field("Message");
    me.says("Zebra question\nfake: say Zebra answer");
    me.hears("Zebra answer");
    me.restarts();
    me.key("secondary-k");
    me.types("zebra");
    me.key("enter");
    me.hears("Zebra answer");

    std::fs::rename(&api, me.sb.path("away-api")).unwrap();
    let web_id = me.cx.read(|cx| {
        Workspace::get(cx)
            .sessions()
            .iter()
            .find(|s| s.name == "web work")
            .unwrap()
            .id
            .clone()
    });
    me.press_field("Message");
    me.types("Not sent yet");
    me.cx.update(|w, cx| {
        w.press("enter", cx);
        Workspace::global(cx).update(cx, |ws, cx| ws.switch_session(&web_id, cx));
    });
    common::settle(&me.cx);
    me.sees("What you wrote is kept with the chat");
    let look = me.stands_still();
    assert_eq!(look.times("Zebra answer"), 0, "{}", look.describe());
    assert_eq!(
        look.times("Folder is gone; opened read-only from History."),
        0,
        "{}",
        look.describe()
    );
    assert_eq!(
        me.cx.read(|cx| Workspace::get(cx).session_id().to_owned()),
        web_id
    );
}

#[test]
fn a_late_new_chat_leaves_what_one_types_and_settings_alone() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    let wait_host = |me: &mut Person, want: usize| {
        me.over_there(|host| {
            let cx = host.cx.clone();
            host.comes_to("the host did not open the chat", |_| {
                cx.read(|cx| {
                    let scope = kernel::workspace::Workspace::get(cx).scope().id();
                    kernel::chat::all(scope, cx).count() >= want
                })
            });
        });
        common::settle(&me.cx);
    };
    chats(me, "First\nfake: say First answer");
    me.hears("First answer");

    me.news_is_late();
    me.press_by("/", "More");
    me.press("New chat");
    me.press_field("Message");
    me.types("hello");
    wait_host(me, 2);
    me.news_comes();
    me.sees("New chat");
    me.sees("First answer");
    me.types(" world");
    me.finds_written("hello world");

    me.goes_to("New chat");
    me.sees("What should we work on");
    me.says("Second\nfake: say Second answer");
    me.hears("Second answer");

    me.news_is_late();
    me.press_by("/", "More");
    me.press("New chat");
    me.key("secondary-,");
    me.sees("Appearance");
    me.key("/");
    wait_host(me, 3);
    me.news_comes();
    me.stands_still();
    me.types("keys");
    me.finds_written("keys");
    me.key("escape");
    me.key("escape");
    me.sees("New chat");

    me.goes_to("New chat");
    me.sees("What should we work on");
    me.says("Third\nfake: say Third answer");
    me.hears("Third answer");

    me.news_is_late();
    me.press_by("/", "More");
    me.press("New chat");
    wait_host(me, 4);
    me.news_comes();
    me.sees("What should we work on");
    me.types("fresh");
    me.finds_written("fresh");
}

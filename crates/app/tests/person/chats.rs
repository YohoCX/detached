//! The menu of missions and chats, and what one does with a whole chat.

use crate::common;
use crate::hand::{Person, Place, everywhere, own};
use crate::work::begins_to;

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

everywhere!(an_empty_chat_stays_closed_when_ended, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    me.goes_to("Home");
    me.press("New chat");
    me.sees("What should we work on");
    me.menu_of("New chat");
    me.press("End chat");
    let edge = me.line("menu.edge").at;
    let look = me.stands_still();
    assert!(
        look.called("New chat")
            .iter()
            .all(|e| e.bounds().right() > edge.left()),
        "empty chat stayed in the list{}",
        look.describe()
    );
    assert_eq!(
        look.times("What should we work on"),
        0,
        "empty chat came back{}",
        look.describe()
    );
});

everywhere!(undo_after_archiving_opens_the_archived_chat, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    for name in ["Zebra", "Giraffe"] {
        chats(me, &format!("{name} question\nfake: say {name} answer"));
        me.hears(&format!("{name} answer"));
    }
    me.stands_still();
    me.menu_of("Giraffe question");
    me.press("Archive conversation");
    me.sees("The conversation is archived");
    me.sees_no("Giraffe answer");
    me.press_by("The conversation is archived", "Undo");
    me.hears("Giraffe answer");

    me.menu_of("Giraffe question");
    me.press("End chat");
    me.sees("Giraffe question is in History");
    me.press("History");
    me.press_by("Search or run a command", "More");
    me.press("Chats without a mission");
    me.stands_still();
    me.menu_of_words("Giraffe question");
    me.press("Unarchive conversation");
    me.sees("Every chat belongs to a mission");
    me.waits(11);
    me.goes_to("Zebra question");
    me.hears("Zebra answer");
    me.key("secondary-k");
    me.types("giraffe");
    me.sees("Giraffe question");
    me.key("shift-f10");
    me.press("Archive conversation");
    me.sees("The conversation is archived");
    me.press_by("The conversation is archived", "Undo");
    me.hears("Giraffe answer");
});

everywhere!(a_chat_whose_folder_is_gone_opens_read_only, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        let extra = sb.path("extra");
        std::fs::create_dir(&extra).unwrap();
        let web = common::pushed(sb, "web");
        std::fs::rename(&web, extra.join("web")).unwrap();
        let ws = sb
            .state
            .get_settings()
            .workspaces
            .last()
            .unwrap()
            .id
            .clone();
        sb.state
            .add_folder(Some(ws), extra.display().to_string())
            .unwrap();
    });

    let file = me.sb.state.data_dir.join("sessions.json");
    let placed = |skip: Option<&str>| {
        let bytes = std::fs::read(&file).ok()?;
        let all: std::collections::BTreeMap<String, detached_core::chat_index::Entry> =
            serde_json::from_slice(&bytes).ok()?;
        all.into_values().find_map(|e| {
            e.home
                .is_some()
                .then_some(e.cwd)
                .flatten()
                .filter(|cwd| Some(cwd.as_str()) != skip)
        })
    };

    begins(me, "api", "Zebra work\nfake: say Zebra answer");
    me.hears("Zebra answer");
    let zebra_folder = me.until("no placed chat folder", |_| placed(None));
    me.goes_to("Home");
    if place == Place::OtherMachine {
        std::fs::remove_dir_all(&zebra_folder).unwrap();
        me.starts_anew_there();
        me.restarts();
    } else {
        let next = me.closes();
        std::fs::remove_dir_all(&zebra_folder).unwrap();
        me.opens(next);
    }
    me.goes_to("Zebra work");
    me.hears("Zebra answer");
    me.sees("Go on in a new mission");

    chats(me, "Giraffe question\nfake: say Giraffe answer");
    me.hears("Giraffe answer");
    let giraffe_folder = me.until("no second chat folder", |_| placed(Some(&zebra_folder)));
    assert_ne!(std::path::Path::new(&giraffe_folder), me.sb.path("repos"));
    me.menu_of("Giraffe question");
    me.press("End chat");
    me.sees("Giraffe question is in History");
    std::fs::remove_dir_all(&giraffe_folder).unwrap();
    me.press("Undo");
    me.hears("Giraffe answer");
    me.sees("Go on in a new mission");
    me.sees_no("the Archive");
});

everywhere!(opening_a_new_chat_again_reuses_the_empty_one, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    for _ in 0..3 {
        me.goes_to("Home");
        me.press_by("Terminal", "New chat");
        me.sees("What should we work on");
        me.stands_still();
    }
    let edge = me.line("menu.edge").at;
    let look = me.stands_still();
    let empty = look
        .called("New chat")
        .into_iter()
        .filter(|e| e.bounds().right() <= edge.left())
        .count();
    assert_eq!(
        empty,
        1,
        "expected one empty chat in the list{}",
        look.describe()
    );
});

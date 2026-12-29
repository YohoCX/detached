//! What the keyboard does, and how its keys are changed.

use detached_core::sessions::tasks::State;

use crate::common;
use crate::hand::{Look, Person, Place, everywhere};

fn with_keys(keys: &str) -> Person {
    Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        std::fs::write(sb.state.config_dir.join("keymap.json"), keys).unwrap();
    })
}

#[test]
fn the_first_keys_tell_what_may_follow() {
    let me = &mut with_keys(r#"{"session.archive": "Ctrl+G Z K"}"#);
    me.key("secondary-shift-space");
    me.sees("Next that needs you");
    me.key("escape");
    me.sees_no("Next that needs you");
    me.key("ctrl-g");
    me.sees("Z K");
    me.key("z");
    me.key("k");
    me.sees("Missions show up here once you start one.");
}

/// The letters that stand at the control called `name`.
fn letters(look: &Look, name: &str) -> Option<String> {
    let mut all = look.things.iter();
    let hint = all.find(|e| {
        e.path()
            .last()
            .is_some_and(|id| id.to_string().starts_with("key-hint.label."))
            && e.description() == Some(name)
    });
    Some(hint?.label()?.to_owned())
}

#[test]
fn letters_press_what_is_in_sight() {
    let me = &mut with_keys("{}");
    me.key("f");
    let look = me.stands_still();
    for letter in letters(&look, "History").unwrap().chars() {
        me.key(&letter.to_string());
    }
    me.sees("Missions show up here once you start one.");
    me.key("secondary-n");
    me.types("f");
    me.finds_written("f");
    assert_eq!(letters(&me.stands_still(), "History"), None);
    me.goes_to("Machines");
    me.press("Connect a machine");
    me.comes_to("no sheet", |l| l.buttons("Close") > 0);
    me.key("f");
    me.comes_to("the sheet has no letters", |l| {
        letters(l, "Close").is_some()
    });
    assert_eq!(letters(&me.stands_still(), "History"), None);
    me.key("escape");
    let look = me.stands_still();
    assert!(letters(&look, "Close").is_none() && look.buttons("Close") > 0);
    me.key("escape");
    me.comes_to("the sheet stays", |l| l.buttons("Close") == 0);
}

#[test]
fn a_key_is_taken_from_another_command_and_given_back() {
    let me = &mut with_keys("{}");
    me.opens_settings("General", "Keys");
    me.press("Go to file");
    me.key("escape");
    me.sees_no("Press the new keys");
    me.press("Go to file");
    me.key("secondary-shift-p");
    me.press("Save");
    me.sees("Find action has");
    me.press("Use them here");
    me.sees_no("Find action has");
    me.press_by("Go to file", "Reset");
    me.sees("Find action");
    me.press_by("Find action", "Reset");
    me.sees_no("Reset");
    me.press("Go to file");
    me.key("ctrl-f12");
    me.press("Save");
    me.sees("Reset");
    me.press_by("Recent files", "terminal");
    me.sees("shell");
    me.restarts();
    me.key("secondary-p");
    me.key("ctrl-f12");
    me.sees("No recent files");
    me.key("escape");
    me.key("secondary-p");
    me.sees_no("No recent files");
    me.opens_settings("General", "Keys");
    me.sees("shell");
    me.press("Reset");
    me.sees_no("Reset");
    me.key("escape");
    me.key("secondary-p");
    me.sees("No recent files");
}

#[test]
fn keys_that_could_not_be_saved_are_told_of_with_the_page_closed() {
    let me = &mut with_keys("{}");
    me.opens_settings("General", "Keys");
    me.press("Go to file");
    me.key("ctrl-f12");
    let busy = me.saves_nothing();
    let file = me.sb.state.config_dir.join("keymap.json");
    std::fs::write(file, r#"{"file.recent": "F9"}"#).unwrap();
    me.press("Save");
    me.key("escape");
    me.key("escape");
    me.sees_no("Go to file");
    drop(busy);
    me.sees("Keymap changed on disk");
}

#[test]
fn keys_of_commands_that_are_gone_take_no_others_with_them() {
    let me = &mut with_keys(
        r#"{"terminal.fontIncrease": "Ctrl+F9", "terminal.fontDecrease": "", "terminal.fontReset": "Cmd+0",
            "session.archive": "Ctrl+F12", "terminal": {"app": ["terminal.fontReset", "file.recent"]}}"#,
    );
    me.key("ctrl-f12");
    me.sees("Missions show up here once you start one.");
    me.opens_settings("General", "Keys");
    me.press("Go to file");
    me.key("ctrl-f11");
    me.press("Save");
    me.sees("Reset");
    me.restarts();
    me.key("ctrl-f11");
    me.sees("No recent files");
    me.key("escape");
    me.key("ctrl-f12");
    me.sees("Missions show up here once you start one.");
}

everywhere!(a_command_is_for_the_repository_one_looks_at, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        common::pushed(sb, "web");
    });
    me.key("secondary-9");
    me.press_line("web");
    me.sees("Log · web");
    me.key("secondary-shift-p");
    me.types("Fetch");
    me.key("enter");
    me.sees("web: Fetched");
    // What is chosen in the panel stays.
    me.sees("api · main");
});

#[test]
fn a_letter_of_ones_own_stays_a_letter_where_one_writes() {
    let me = &mut with_keys(r#"{"file.goto": "K"}"#);
    me.key("k");
    me.sees("No recent files");
    me.key("escape");
    me.key("secondary-n");
    me.types("ok");
    me.finds_written("ok");
    me.key("secondary-shift-space");
    me.key("a");
    me.sees("Missions show up here once you start one.");
}

#[test]
fn a_shortcut_is_saved_and_cleared_with_the_keyboard() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    me.opens_settings("General", "Keys");
    me.press("Go to file");
    me.key("ctrl-f12");
    me.key("tab");
    me.key("enter");
    me.sees_no("No keys");
    me.sees("Reset");
    me.comes_to("the recorded key is not in the list", |l| {
        l.things.iter().any(|e| {
            e.label() == Some("Go to file")
                && e.description()
                    .is_some_and(|d| d.to_ascii_lowercase().contains("f12"))
        })
    });
    me.press("Go to file");
    me.key("tab");
    me.key("escape");
    me.sees_no("No keys");
    me.sees("Go to file");
    me.press("Go to file");
    me.key("tab");
    me.key("enter");
    me.sees_no("No keys");
    me.comes_to("the shortcut was not cleared", |l| {
        l.things
            .iter()
            .any(|e| e.label() == Some("Go to file") && e.description() == Some(""))
    });
}

#[test]
fn mission_tasks_are_walked_and_escaped_with_the_keyboard() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let t = common::mission::topic(sb, &["api"]);
        t.add_task(sb, "First task", State::Later);
        t.add_task(sb, "Second task", State::Later);
        of = Some(t);
    });
    me.press("Retry payments");
    me.shows_the_panel();
    me.sees("First task");
    me.sees("Second task");
    me.press("Add a task");
    me.types("Draft task");
    me.key("escape");
    me.comes_to("escape did not close the task field", |l| {
        !l.things.iter().any(|e| e.label() == Some("A task"))
    });
    me.sees_no("Draft task");
    me.press("First task");
    me.key("down");
    me.key("shift-f10");
    me.sees("Move up");
    me.sees("It is done");
    me.press_item("Move up");
    me.sees_over("Second task", "First task");
    me.press("Second task");
    me.key("tab");
    me.comes_to("task action is not reachable by keyboard", |l| {
        l.called("Start now")
            .iter()
            .any(|e| e.focused() == Some(true))
    });
    me.key("tab");
    me.comes_to("task menu button is not reachable by keyboard", |l| {
        l.called("More").iter().any(|e| e.focused() == Some(true))
    });
    me.drags_to("Second task", "First task");
    me.sees_over("First task", "Second task");
}

#[test]
fn letters_reach_the_mission_title_and_composer() {
    let me = &mut Person::at(Place::Here, |sb| {
        let t = common::mission::topic(sb, &["api"]);
        t.add_task(sb, "First task", State::Later);
    });
    me.press("Retry payments");
    me.shows_the_panel();
    me.key("secondary-2");
    me.press("First task");
    me.key("f");
    let look = me.stands_still();
    let title = letters(&look, "Retry payments").expect("mission title has no hint");
    assert!(letters(&look, "Message").is_some(), "composer has no hint");
    for letter in title.chars() {
        me.key(&letter.to_string());
    }
    me.comes_to("mission title hint did not start renaming", |l| {
        l.things
            .iter()
            .any(|e| e.label() == Some("Name of the mission") && e.focused() == Some(true))
    });
    me.key("escape");
    me.key("f");
    let look = me.stands_still();
    let box_hint = letters(&look, "Message").expect("composer has no hint");
    for letter in box_hint.chars() {
        me.key(&letter.to_string());
    }
    me.types("hello");
    me.finds_written("hello");
}

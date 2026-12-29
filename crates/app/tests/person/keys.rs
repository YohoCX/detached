//! What the keyboard does, and how its keys are changed.

use crate::common;
use crate::common::mission::topic;
use crate::files::BACK;
use crate::hand::{Look, Person, Place, everywhere};
use crate::past;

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
fn a_shortcut_for_council_survives_startup_migration() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| of = Some(topic(sb, &["api"])));
    let _topic = of;
    me.opens_settings("General", "Keys");
    me.press("Council");
    me.key("ctrl-f12");
    me.press("Save");
    me.sees("Reset");
    me.key("escape");
    let next = me.closes();
    me.sb.state.run_startup_chores();
    me.opens(next);
    me.press("Retry payments");
    me.sees("retry.rs");
    me.key("ctrl-f12");
    let look = me.stands_still();
    assert_eq!(
        look.called("Statistics of roles").len(),
        1,
        "Council shortcut should open Council{}",
        look.describe()
    );
}

#[test]
fn back_and_a_closed_tab_leave_the_keyboard_in_what_one_sees() {
    let me = &mut Person::at(Place::Here, |sb| _ = past::mission(sb, "api"));
    me.goes_to("api work");
    me.goes_to("Repositories");
    me.key(BACK);
    me.types("half ");
    me.finds_written("half ");
    me.shows_the_panel();
    me.press_tab("Files");
    me.press("notes.txt");
    me.finds_written("As it was");
    me.key("secondary-w");
    me.sees_no("Close notes.txt");
    me.key("down");
    me.key("enter");
    me.comes_to("the tree has no keyboard", |look| {
        look.says("Close notes.txt") || look.says("Close README.md")
    });
    me.press("Wide");
    me.key("secondary-t");
    me.key("secondary-t");
    me.key("secondary-w");
    me.sees("Pick a file in the tree.");
    me.press("Back to the chat");
    me.finds_written("half ");
}

#[test]
fn what_lay_over_the_page_gives_the_keyboard_back() {
    let me = &mut Person::at(Place::Here, |sb| _ = past::mission(sb, "api"));
    me.goes_to("api work");
    me.types("one ");
    me.key("secondary-p");
    me.key("secondary-,");
    me.press_tab("General");
    me.key("escape");
    me.types("two ");
    me.key("secondary-shift-f");
    me.press("Cc");
    me.key("escape");
    me.types("three ");
    me.key("secondary-shift-f");
    me.key("secondary-p");
    me.key("escape");
    me.key("escape");
    me.types("four");
    me.finds_written("one two three four");
}

#[test]
fn a_file_that_is_only_read_takes_the_keyboard() {
    let me = &mut Person::at(Place::Here, |sb| {
        let (_, tree) = past::mission(sb, "api");
        sb.commit(&tree, "plan.md", "# The plan\n", "Plan");
    });
    me.goes_to("api work");
    let files = [("plan.md", "The plan"), ("notes.txt", "As it was")];
    for (file, words) in files {
        me.key("secondary-p");
        me.types(file);
        me.press_line(file);
        me.comes_to("the file was not read", |look| {
            look.says(&format!("Close {file}")) && (look.says(words) || look.holds(words))
        });
        me.menu_of(&format!("Close {file}"));
        me.press("Keep open");
    }
    for (file, words) in files {
        me.press_tab(file);
        me.key("secondary-a");
        me.key("secondary-c");
        me.has_copied(words);
    }
}

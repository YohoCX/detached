//! What the keyboard does, and how its keys are changed.

use crate::common::mission::topic;
use crate::common::{self, Drive};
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
fn rebinding_find_here_takes_effect_in_chats_files_diffs_and_quick_look() {
    let me = &mut Person::at(Place::Here, |sb| {
        let api = common::pushed(sb, "api");
        sb.commit(&api, "notes.txt", "hello\n", "Add notes");
        std::fs::write(api.join("notes.txt"), "hello\nchanged\n").unwrap();
        let keys = r#"{"find.here": "Ctrl+F12", "file.goto": "Cmd+F"}"#;
        std::fs::write(sb.state.config_dir.join("keymap.json"), keys).unwrap();
    });
    let checks = |me: &mut Person, place: &str| {
        me.key("ctrl-f12");
        common::find_opens(&mut me.cx);
        me.key("secondary-f");
        common::wait_until(&mut me.cx, |cx| cx.find("palette.query").is_some());
        assert!(
            me.cx.find("find.words").is_none(),
            "rebound find.here still opened on Cmd/Ctrl+F in {place}"
        );
        me.key("escape");
        common::wait_until(&mut me.cx, |cx| cx.find("palette.query").is_none());
    };

    me.press("New chat");
    me.sees("What should we work on");
    me.says("Check\nfake: say Found in chat");
    me.hears("Found in chat");
    checks(me, "chat");

    me.goes_to("Repositories");
    me.press("api");
    me.press("notes.txt");
    me.finds_written("changed");
    checks(me, "file");

    me.press_tab("Changes");
    me.press("notes.txt");
    me.sees("changed");
    me.press("Open in a tab of its own");
    me.sees("1 of 1");
    checks(me, "diff");

    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Log");
    me.press("Add notes");
    me.key("space");
    me.sees("Open in a tab");
    me.sees("hello");
    checks(me, "Quick Look");
}

#[test]
fn keyboard_shortcuts_popup_matches_modifier_names_and_window_context() {
    let me = &mut Person::at(Place::Here, |sb| {
        let api = common::pushed(sb, "api");
        sb.commit(&api, "notes.txt", "hello\n", "Add notes");
    });
    let search = |me: &mut Person, words: &str| {
        me.key("secondary-a");
        me.key("backspace");
        me.types(words);
        me.stands_still()
    };

    me.key("secondary-/");
    me.sees("Keyboard shortcuts");
    for (typed, want) in [
        ("cmd+p", "Go to file"),
        ("double shift", "Search everywhere"),
        ("shift", "Search everywhere"),
    ] {
        let look = search(me, typed);
        assert!(
            look.buttons(want) > 0,
            "{typed:?} did not match {want:?}{}",
            look.describe()
        );
    }
    let on_home = search(me, "Find in the chat, file or diff");
    let row = on_home.called("Find in the chat, file or diff");
    assert!(
        row.len() == 1
            && row[0].disabled() == Some(true)
            && row[0].description() == Some("Not here"),
        "Find in the chat, file or diff should be unavailable on Home{}",
        on_home.describe()
    );
    me.key("escape");

    me.key("secondary-p");
    me.types("notes.txt");
    me.press_line("notes.txt");
    me.finds_written("hello");
    me.key("secondary-/");
    me.sees("Keyboard shortcuts");
    let in_file = search(me, "Find in the chat, file or diff");
    let row = in_file.called("Find in the chat, file or diff");
    assert!(
        row.len() == 1
            && row[0].disabled() != Some(true)
            && row[0].description() != Some("Not here"),
        "Find in the chat, file or diff should be available in a file{}",
        in_file.describe()
    );
}

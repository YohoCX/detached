//! What the keyboard does, and how its keys are changed.

use detached_core::sessions::tasks::State;
use gpui_kit::Role;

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
fn a_reset_clash_shows_inline_and_reclaims_the_default() {
    let me = &mut with_keys("{}");
    me.opens_settings("General", "Keys");
    me.press("Go to file");
    me.key("secondary-shift-p");
    me.press("Save");
    me.press("Use them here");
    me.sees_no("Find action has");

    me.press_by("Find action", "Reset");
    me.sees("Go to file has");
    let look = me.stands_still();
    let in_row =
        |path: &[gpui_kit::ElementId]| path.iter().any(|id| id.to_string() == "keymap.action.find");
    let has_alert = look
        .things
        .iter()
        .any(|e| e.role() == Some(Role::Alert) && e.visible() && in_row(e.path()));
    assert!(
        has_alert,
        "reset error did not appear inline{}",
        look.describe()
    );
    assert!(
        look.called("Use them here")
            .iter()
            .any(|e| in_row(e.path())),
        "Use them here did not appear inline{}",
        look.describe()
    );

    me.press("Use them here");
    me.sees_no("Go to file has");
    let look = me.stands_still();
    assert_eq!(look.buttons("Reset"), 1, "{}", look.describe());
    me.key("escape");
    me.key("secondary-shift-p");
    me.comes_to("Find action did not reclaim its default", |l| {
        l.buttons("Go to file") > 0
    });
}

#[test]
fn reserved_leader_and_multi_command_clashes_are_told_whole() {
    let me = &mut with_keys(r#"{"session.archive": "Ctrl+G A", "panel.docs": "Ctrl+G B"}"#);
    me.opens_settings("General", "Keys");
    let alert = |me: &mut Person| {
        me.until("no keymap error", |l| {
            l.things
                .iter()
                .find(|e| e.role() == Some(Role::Alert) && e.visible())
                .and_then(|e| e.label().map(str::to_owned))
        })
    };
    // The leader key alone cannot be bound or taken from its sequences.
    me.press("Go to file");
    me.key("secondary-shift-space");
    me.press("Save");
    assert!(!alert(me).is_empty());
    assert_eq!(me.stands_still().buttons("Use them here"), 0);
    me.press("Cancel");
    // A chord that clashes with several commands names every one of them.
    me.press("Go to file");
    me.key("ctrl-g");
    me.press("Save");
    let message = alert(me);
    assert!(
        message.contains("History") && message.contains("Docs"),
        "{message}"
    );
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
    let keys = |look: &Look, is: fn(&str) -> bool| {
        let mut rows = look.things.iter();
        rows.any(|e| e.label() == Some("Go to file") && e.description().is_some_and(is))
    };
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    me.opens_settings("General", "Keys");
    me.press("Go to file");
    me.key("ctrl-f12");
    me.key("tab");
    me.key("enter");
    me.sees("Reset");
    me.comes_to("the new keys are not kept", |l| {
        keys(l, |k| k.contains("f12"))
    });
    me.press("Go to file");
    me.key("tab");
    me.key("escape");
    me.sees_no("No keys");
    me.comes_to("Escape changed the keys", |l| {
        keys(l, |k| k.contains("f12"))
    });
    me.press("Go to file");
    me.press("No keys");
    me.comes_to("the keys are still there", |l| keys(l, str::is_empty));
}

#[test]
fn tasks_are_moved_and_a_new_one_is_left_with_the_keyboard() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let topic = topic(sb, &["api"]);
        topic.add_task(sb, "First task", State::Later);
        topic.add_task(sb, "Second task", State::Later);
        of = Some(topic);
    });
    me.press("Retry payments");
    me.shows_the_panel();
    me.press("Add a task");
    me.types("Draft task");
    me.key("escape");
    me.stands_still();
    me.finds_written("Draft task");
    me.press("First task");
    me.key("down");
    me.key("shift-f10");
    me.press_item("Move up");
    me.sees_over("Second task", "First task");
    me.press("Second task");
    me.walks_to("tab", "Start now");
    me.drags_to("Second task", "First task");
    me.sees_over("First task", "Second task");
}

#[test]
fn letters_reach_the_name_of_the_mission_and_the_message() {
    let me = &mut Person::at(Place::Here, |sb| {
        topic(sb, &["api"]).add_task(sb, "First task", State::Later);
    });
    me.press("Retry payments");
    me.shows_the_panel();
    for (name, field) in [
        ("Retry payments", "Name of the mission"),
        ("Message", "Message"),
    ] {
        me.press("First task");
        me.key("f");
        let look = me.stands_still();
        let code = letters(&look, name).unwrap_or_else(|| panic!("no letters at {name}"));
        code.chars().for_each(|c| me.key(&c.to_string()));
        me.comes_to(field, |l| {
            let mut fields = l.things.iter().filter(|e| e.label() == Some(field));
            fields.any(|e| e.focused() == Some(true))
        });
        me.key("escape");
    }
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
fn disabled_shortcuts_do_not_run() {
    let me = &mut Person::at(Place::Here, |sb| {
        let docs = common::pushed(sb, "docs");
        sb.commit(&docs, "README.md", "# Guide\n", "guide");
        sb.git(&docs, &["push", "-q"]);
        std::fs::write(
            sb.state.config_dir.join("keymap.json"),
            r#"{"session.rename": "Ctrl+F12"}"#,
        )
        .unwrap();
    });
    me.sees("Nothing needs you");
    me.key("ctrl-f12");
    me.sees("Rename the mission: Unavailable in this view");
    me.sees("Nothing needs you");
    me.key("secondary-s");
    me.stands_still();
    me.sees_no("Save:");
    me.sees_no("Save is not available");
    me.goes_to("Repositories");
    me.menu_of("docs");
    me.press("Read only");
    me.press("docs");
    me.press_tab("Files");
    me.press("README.md");
    me.sees("Guide");
    me.key("secondary-shift-e");
    me.sees("Edit file: Unavailable in this view");
    me.sees_no("# Guide");
}

#[test]
fn terminal_actions_stay_available_in_shortcuts_and_which_key() {
    let me = &mut with_keys(
        r#"{"terminal.find": "Ctrl+G F", "terminal": {"app": ["terminal.find", "keymap.sheet"]}}"#,
    );
    me.press("Terminal");
    me.sees("Close api");

    me.key("ctrl-g");
    me.sees("Find in terminal");
    me.key("escape");

    me.key("secondary-/");
    me.types("Find in terminal");
    me.comes_to("Find in terminal should be available", |l| {
        let found = l.called("Find in terminal");
        !found.is_empty() && found.iter().all(|e| e.disabled() != Some(true))
    });
    me.sees_no("Not here");
    me.key("enter");
    me.press_field("Find in terminal");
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
    // Away from the Mac a terminal keeps Ctrl+T for its shell.
    match cfg!(target_os = "macos") {
        true => me.key("secondary-t"),
        false => me.press("Hide terminal"),
    }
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

#[test]
fn another_key_finds_in_a_chat_a_file_and_quick_look() {
    let me = &mut Person::at(Place::Here, |sb| {
        let api = common::pushed(sb, "api");
        sb.commit(&api, "notes.txt", "hello\n", "Add notes");
        let keys = r#"{"find.here": "Ctrl+F12", "file.goto": "Cmd+F"}"#;
        std::fs::write(sb.state.config_dir.join("keymap.json"), keys).unwrap();
    });
    let finds = |me: &mut Person| {
        me.key("ctrl-f12");
        common::find_opens(&mut me.cx);
        me.key("secondary-f");
        me.sees("Go to file");
        me.key("escape");
        me.sees_no("Go to file");
    };
    me.press("New chat");
    me.says("Check\nfake: say Found in chat");
    me.hears("Found in chat");
    finds(me);

    me.goes_to("Repositories");
    me.press("api");
    me.press("notes.txt");
    me.finds_written("hello");
    finds(me);

    me.press_tab("Log");
    me.press("Add notes");
    me.key("space");
    me.sees("Open in a tab");
    me.sees("hello");
    finds(me);
}

#[test]
fn the_sheet_of_keys_finds_them_by_their_names() {
    const FIND: &str = "Find in the chat, file or diff";
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    me.key("secondary-/");
    me.sees("Keyboard shortcuts");
    let looks_for = |me: &mut Person, words: &str| {
        me.key("secondary-a");
        me.types(words);
    };
    let cmd = if cfg!(target_os = "macos") {
        "cmd p"
    } else {
        "ctrl p"
    };
    for (keys, action) in [(cmd, "Go to file"), ("double shift", "Search everywhere")] {
        looks_for(me, keys);
        me.comes_to(action, |look| look.buttons(action) == 1);
    }
    looks_for(me, FIND);
    me.cannot_as(FIND, "Not here");
}

#[test]
fn shortcuts_do_not_act_behind_settings_sheets_or_the_tour() {
    let me = &mut Person::at(Place::Here, |sb| {
        let (_, tree) = past::mission(sb, "api");
        sb.commit(&tree, "other.txt", "Other\n", "Other");
        past::mission(sb, "web");
    });
    me.sizes(1600., 1000.);
    me.goes_to("api work");
    me.shows_the_panel();
    me.press_tab("Files");
    for (file, words) in [("notes.txt", "As it was"), ("other.txt", "Other")] {
        me.press(file);
        me.finds_written(words);
        me.menu_of(&format!("Close {file}"));
        me.press("Keep open");
    }
    let prefixes = ["tab.", "tabs.", "pane.", "session.", "panel.", "nav."];
    let exact = [
        "chat.stop",
        "hints.open",
        "find.here",
        "menu.customize",
        "editor.gotoLine",
        "file.save",
        "file.edit",
        "markdown.preview",
        "vcs.lineHistory",
        "diff.next",
        "diff.prev",
    ];
    let blocked: Vec<_> = me.cx.read(|cx| {
        detached_app::actions::all(cx)
            .into_iter()
            .map(|(a, _)| a.id)
            .filter(|id| prefixes.iter().any(|p| id.starts_with(p)) || exact.contains(id))
            .collect()
    });
    let run = |me: &mut Person, id: &'static str| {
        me.cx.update(|w, cx| {
            let at = w.focused(cx).expect("window has focus");
            at.dispatch_action(&detached_app::actions::Run(id), w, cx);
        });
        common::settle(&me.cx);
    };
    let intact = |me: &mut Person, where_: &str| {
        let look = me.stands_still();
        let got = (
            look.buttons("Close notes.txt"),
            look.buttons("Close other.txt"),
            look.buttons("Hide terminal"),
        );
        assert_eq!(got, (1, 1, 0), "{where_}: changed{}", look.describe());
        let a = look.called("Close notes.txt")[0].bounds().left();
        let b = look.called("Close other.txt")[0].bounds().left();
        assert!(a < b, "{where_}: tab order changed{}", look.describe());
    };

    me.key("secondary-,");
    me.sees("Appearance");
    for key in [
        "secondary-w",
        "secondary-t",
        "secondary-shift-w",
        "secondary-l",
        "alt-down",
        BACK,
    ] {
        me.key(key);
    }
    blocked.iter().for_each(|id| run(me, id));
    me.key("escape");
    assert!(!me.stands_still().says("Appearance"), "Settings stayed");
    intact(me, "Settings");

    me.key("secondary-/");
    me.sees("Keyboard shortcuts");
    ["secondary-w", "secondary-shift-w"]
        .into_iter()
        .for_each(|k| me.key(k));
    me.key("escape");
    me.sees_no("Keyboard shortcuts");
    intact(me, "modal sheet");

    me.cx.update(detached_app::tour::start_welcome);
    me.sees("1 of 5");
    blocked.iter().for_each(|id| run(me, id));
    me.key("escape");
    me.sees_no("1 of 5");
    intact(me, "tour");

    me.goes_to("Home");
    me.sees("Nothing needs you");
    ["secondary-w", "secondary-shift-w"]
        .into_iter()
        .for_each(|k| me.key(k));
    me.goes_to("api work");
    intact(me, "Home");
}

#[test]
fn hidden_file_tabs_ignore_tab_and_editor_shortcuts() {
    let mut tree = std::path::PathBuf::new();
    let me = &mut Person::at(Place::Here, |sb| {
        tree = past::mission(sb, "api").1;
        let api = sb.path("repos/api");
        sb.commit(&api, "one.txt", "One\n", "One");
        sb.commit(&api, "two.txt", "Two\n", "Two");
    });
    me.sizes(1600., 1000.);
    let note = tree.join("notes.txt");
    let two = me.sb.path("repos/api/two.txt");

    me.goes_to("api work");
    me.shows_the_panel();
    me.press_tab("Files");
    me.press("notes.txt");
    me.finds_written("As it was");
    me.press("Edit");
    me.types("My ");
    me.sees("notes.txt, not saved");
    me.press("Hide the panel");
    me.key("secondary-s");
    assert_eq!(std::fs::read_to_string(&note).unwrap(), "As it was");
    me.key("secondary-l");
    me.types("still in chat");
    me.finds_written("still in chat");

    me.goes_to("Repositories");
    me.press("api");
    me.press("one.txt");
    me.finds_written("One");
    me.menu_of("Close one.txt");
    me.press("Keep open");
    me.press("two.txt");
    me.finds_written("Two");
    me.press("Edit");
    me.types("My ");
    me.sees("two.txt, not saved");
    me.press_tab("Log");
    me.sees("Two");
    for id in ["tab.close", "tabs.next", "tab.moveLeft", "file.save"] {
        if let Some(stroke) = me.cx.read(|cx| detached_app::keymap::keystroke_for(id, cx)) {
            me.key(&stroke);
        }
    }
    assert_eq!(std::fs::read_to_string(&two).unwrap(), "Two\n");
    assert_eq!(me.stands_still().buttons("Save"), 0);
    me.goes_into("Text or hash");
    me.key("secondary-l");
    me.types("One");
    me.finds_written("One");
    me.press_tab("Files");
    let look = me.stands_still();
    assert_eq!(
        (look.buttons("Close one.txt"), look.buttons("Close two.txt")),
        (1, 1),
        "hidden repository file tabs closed{}",
        look.describe()
    );
    let one_x = look.called("Close one.txt")[0].bounds().left();
    let two_x = look.called("Close two.txt")[0].bounds().left();
    assert!(one_x < two_x, "hidden tabs moved{}", look.describe());
}

#[test]
fn pane_focus_shortcuts_never_land_in_a_hidden_panel_or_chat() {
    let me = &mut Person::at(Place::Here, |sb| _ = past::mission(sb, "api"));
    me.sizes(1600., 1000.);
    me.goes_to("api work");
    let press_action = |me: &mut Person, id: &str| {
        let key = me
            .cx
            .read(|cx| detached_app::keymap::keystroke_for(id, cx))
            .unwrap_or_else(|| panic!("no binding for {id}"));
        me.key(&key);
    };

    me.shows_the_panel();
    me.press("Hide the panel");
    me.sees("Show the panel");
    for (id, ch) in [
        ("pane.next", "a"),
        ("pane.prev", "b"),
        ("pane.focusRight", "c"),
        ("pane.focusUp", "d"),
        ("pane.focusDown", "e"),
    ] {
        press_action(me, id);
        me.types(ch);
    }
    me.finds_written("abcde");

    me.press("Show the panel");
    me.press_tab("Files");
    me.press("notes.txt");
    me.finds_written("As it was");
    me.press("Wide");
    me.sees("Back to the chat");
    for id in ["pane.next", "pane.prev"] {
        press_action(me, id);
        me.types("ghost");
    }
    let look = me.stands_still();
    assert!(
        look.says("Back to the chat"),
        "pane.next/prev unhid the chat{}",
        look.describe()
    );
    press_action(me, "pane.focusLeft");
    me.sees_no("Back to the chat");
    me.types("f");
    me.finds_written("abcdef");
    assert!(!me.stands_still().holds("ghost"));
}

#[test]
fn navigation_labels_open_from_fields_terminals_and_shortcuts() {
    let me = &mut with_keys("{}");
    me.press("New chat");
    me.press_field("Message");
    me.key("secondary-shift-space");
    me.key("f");
    me.comes_to("labels did not open from text field", |l| {
        letters(l, "History").is_some()
    });
    me.key("escape");

    me.key("secondary-t");
    me.sees("Split");
    me.key("secondary-shift-space");
    me.key("f");
    me.comes_to("labels did not open from terminal", |l| {
        letters(l, "History").is_some()
    });
    me.key("escape");

    me.press_field("Message");
    me.key("secondary-/");
    me.sees("Keyboard shortcuts");
    me.types("Show navigation labels");
    me.key("enter");
    me.comes_to("labels did not open from Keyboard shortcuts", |l| {
        letters(l, "History").is_some()
    });
    me.key("escape");

    me.orders("Show navigation labels");
    me.comes_to("labels did not open from Find action", |l| {
        letters(l, "History").is_some()
    });
    me.key("escape");
}

#[test]
fn a_slow_shortcut_save_does_not_steal_focus_from_another_page() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    me.opens_settings("General", "Keys");
    me.press("Go to file");
    me.key("ctrl-f12");
    let held = me.saves_nothing();
    me.press("Save");
    me.goes_into("Search settings");
    me.types("app");
    drop(held);
    let cx = me.cx.clone();
    me.comes_to("shortcut did not save", |_| {
        cx.read(|cx| {
            detached_app::keymap::chord_for("file.goto", cx)
                .to_ascii_lowercase()
                .contains("f12")
        })
    });
    me.stands_still();
    me.types("ear");
    me.finds_written("appear");
}

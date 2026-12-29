//! The files of a repository, changed by hand.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};

use detached_core::git::testutil::Sandbox;

use gpui_kit::{Role, point, px};
use kernel::blocking;
use kernel::workspace::Workspace;

use crate::common;
use crate::hand::{Look, Person, Place, everywhere};
use crate::work::begins_to;

/// `api` with some texts.
fn seed(sb: &Sandbox) -> PathBuf {
    let api = common::pushed(sb, "api");
    let long: String = (1..=400).map(|n| format!("number {n}\n")).collect();
    let files = [
        ("notes.txt", "one\n"),
        ("other.txt", "other\n"),
        ("long.txt", &long),
    ];
    common::write(&api, files);
    sb.git(&api, &["add", "-A"]);
    sb.git(&api, &["commit", "-qm", "Begin"]);
    api
}

/// Opens `file` of `api` to write in it, and types.
fn writes_into(me: &mut Person, file: &str, words: &str) {
    me.press(file);
    me.press("Edit");
    me.types(words);
    me.finds_written(words);
}

fn opens(me: &mut Person) {
    me.goes_to("Repositories");
    me.press("api");
    me.sees("notes.txt");
}

fn holds(me: &Person, file: &str, text: &str) {
    let at = me.sb.path("repos/api").join(file);
    assert_eq!(fs::read_to_string(at).unwrap(), text);
}

everywhere!(a_file_is_read_then_written_and_saved, |place| {
    let me = &mut Person::at(place, |sb| _ = seed(sb));
    opens(me);
    me.press("notes.txt");
    me.finds_written("one");
    me.types("Not");
    me.key("secondary-shift-e");
    me.types("X");
    me.sees("notes.txt, not saved");
    me.key("escape");
    me.finds_written("Xone");
    me.key("backspace");
    me.sees_no("not saved");
    me.sees_no("Save");
    me.key("escape");
    me.types("Not");
    me.press("Edit");
    me.types("Now ");
    me.press("Save");
    me.sees_no("not saved");
    holds(me, "notes.txt", "Now one\n");
});

everywhere!(what_is_typed_during_a_save_is_saved_by_the_next, |place| {
    let me = &mut Person::at(place, |sb| _ = seed(sb));
    opens(me);
    writes_into(me, "notes.txt", "My ");
    me.press_and_at_once("Save", &["x", "secondary-s"]);
    let file = me.sb.path("repos/api/notes.txt");
    me.comes_to("the last words are not saved", |_| {
        std::fs::read_to_string(&file).unwrap() == "My xone\n"
    });
});

everywhere!(saving_shows_saving_while_the_write_waits, |place| {
    let me = &mut Person::at(place, |sb| _ = seed(sb));
    opens(me);
    writes_into(me, "notes.txt", "My ");
    let held = me.work_waits();
    me.press("Save");
    me.cannot("Saving…");
    drop(held);
    me.sees_no("Saving…");
    me.sees_no("not saved");
    holds(me, "notes.txt", "My one\n");
});

everywhere!(one_writes_where_one_has_read_to, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = seed(sb);
        let page: String = (1..=400).map(|n| format!("word {n}\n\n")).collect();
        common::write(&api, [("page.md", &page)]);
    });
    // Where a typed letter stands in the text; it is taken back.
    let writes_at = |me: &mut Person| {
        me.press("Edit");
        me.types("X");
        me.finds_written("X");
        let look = me.stands_still();
        let mut texts = look.things.iter().filter_map(|e| e.value());
        let line = texts.find_map(|t| t.lines().position(|l| l.contains('X')));
        me.key("backspace");
        me.key("escape");
        line.unwrap()
    };
    opens(me);
    for file in ["long.txt", "page.md"] {
        me.press(file);
        match file {
            "page.md" => me.sees("word 1"),
            _ => me.finds_written("number 1"),
        }
        let over = me.place_of("Edit") + point(px(0.), px(300.));
        me.rolls(over, point(px(0.), px(-1500.)));
        let line = writes_at(me);
        assert!((30..370).contains(&line), "{file}: {line}");
        assert_eq!(writes_at(me), line);
    }
});

everywhere!(what_changed_on_the_disk_meanwhile_is_not_lost, |place| {
    let me = &mut Person::at(place, |sb| _ = seed(sb));
    opens(me);
    me.press("notes.txt");
    me.finds_written("one");
    me.writes("api", "notes.txt", "two\n");
    me.finds_written("two");
    me.press("Edit");
    me.types("My ");
    me.finds_written("My two");
    me.writes("api", "notes.txt", "three\n");
    me.sees("The file changed on disk while you edited it.");
    me.press("Save");
    me.sees("Choose which version to keep");
    holds(me, "notes.txt", "three\n");
    me.press("Compare");
    me.sees("My two");
    me.sees("three");
    me.press("Back to my text");
    me.press("Keep mine");
    me.sees_no("The file changed on disk while you edited it.");
    me.key("secondary-s");
    me.sees_no("not saved");
    holds(me, "notes.txt", "My two\n");
    me.types("Not ");
    me.sees("not saved");
    me.writes("api", "notes.txt", "four\n");
    me.press("Take the one on disk");
    me.finds_written("four");
    me.sees_no("not saved");
    holds(me, "notes.txt", "four\n");
});

everywhere!(a_saved_text_is_not_called_unsaved, |place| {
    let me = &mut Person::at(place, |sb| _ = seed(sb));
    opens(me);
    me.press("notes.txt");
    me.press("Edit");
    me.finds_written("one");
    me.key("secondary-a");
    me.key("backspace");
    me.sees("notes.txt, not saved");
    me.key("secondary-s");
    me.sees_no("not saved");
    holds(me, "notes.txt", "");
    me.press("other.txt");
    me.press("Edit");
    me.finds_written("other");
    me.key("secondary-a");
    me.types("all");
    me.key("secondary-s");
    me.sees_no("not saved");
    holds(me, "other.txt", "all\n");
    me.types("X");
    me.sees("other.txt, not saved");
    me.key("backspace");
    me.sees_no("not saved");
});

#[test]
fn words_typed_before_a_file_is_read_are_not_taken_for_its_text() {
    let me = &mut Person::at(Place::Here, |sb| _ = seed(sb));
    opens(me);
    me.press("notes.txt");
    me.press("Edit");
    me.finds_written("one");
    let (go, held) = mpsc::channel::<()>();
    let held = Arc::new(Mutex::new(held));
    me.cx.update(|_, cx| {
        for _ in 0..blocking::THREADS {
            let held = held.clone();
            blocking::run(cx, move || _ = held.lock().unwrap().recv()).detach();
        }
    });
    me.press("other.txt");
    me.cx
        .update(|_, cx| Workspace::global(cx).update(cx, |_, cx| cx.notify()));
    me.press("Edit");
    me.types("Early ");
    drop(go);
    me.finds_written("other");
    me.types("My ");
    me.finds_written("My other");
    me.sees_no("The file changed on disk while you edited it.");
    me.key("secondary-s");
    me.sees_no("not saved");
    holds(me, "other.txt", "My other\n");
    holds(me, "notes.txt", "one\n");
}

everywhere!(a_file_that_went_with_its_folder_is_saved_again, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = seed(sb);
        common::write(&api, [("deep/down.txt", "one\n")]);
    });
    opens(me);
    me.press("deep");
    me.press("down.txt");
    me.press("Edit");
    me.types("My ");
    me.finds_written("My one");
    fs::remove_dir_all(me.sb.path("repos/api/deep")).unwrap();
    me.sees("The file was deleted on disk while you edited it.");
    me.press("Keep mine");
    me.key("secondary-s");
    me.sees_no("not saved");
    holds(me, "deep/down.txt", "My one\n");
});

everywhere!(
    dropping_unsaved_text_on_a_deleted_file_shows_it_is_gone,
    |place| {
        let me = &mut Person::at(place, |sb| {
            seed(sb);
            fs::write(sb.path("outside.txt"), "loose\n").unwrap();
        });
        opens(me);
        writes_into(me, "notes.txt", "My ");
        fs::remove_file(me.sb.path("repos/api/notes.txt")).unwrap();
        me.sees("The file was deleted on disk while you edited it.");
        me.press("Drop my text");
        me.sees("File not found: notes.txt");
        me.sees_no("not saved");
        let look = me.stands_still();
        assert_eq!(look.buttons("Edit"), 0, "{}", look.describe());
        assert_eq!(look.buttons("Save"), 0, "{}", look.describe());

        me.writes("api", "notes.txt", "back\n");
        me.finds_written("back");

        if place == Place::Here {
            let outside = me.sb.path("outside.txt");
            me.is_handed(std::slice::from_ref(&outside));
            me.press("Edit");
            me.types("My ");
            me.finds_written("My loose");
            fs::remove_file(&outside).unwrap();
            me.sees("The file was deleted on disk while you edited it.");
            me.press("Drop my text");
            me.sees("No file here");
            me.sees_no("not saved");
            let look = me.stands_still();
            assert_eq!(look.buttons("Edit"), 0, "{}", look.describe());
        }
    }
);

everywhere!(what_is_not_saved_is_asked_about_before_it_goes, |place| {
    let me = &mut Person::at(place, |sb| {
        seed(sb);
        let web = common::repo(sb, "web");
        sb.commit(&web, "notes.txt", "one\n", "Begin");
    });
    opens(me);
    writes_into(me, "notes.txt", "My ");
    me.key("secondary-w");
    me.sees("Save changes before closing?");
    me.press("Cancel");
    me.finds_written("My one");
    me.key("secondary-w");
    me.press("Discard");
    me.sees("Pick a file in the tree.");
    holds(me, "notes.txt", "one\n");
    writes_into(me, "notes.txt", "My ");
    me.goes_to("Repositories");
    me.press("web");
    writes_into(me, "notes.txt", "Your ");
    me.writes("web", "notes.txt", "two\n");
    me.sees("The file changed on disk while you edited it.");
    let closes = |me: &mut Person| assert!(!me.cx.simulate_close(), "nothing is asked");
    closes(me);
    me.sees("api · notes.txt");
    me.sees("web · notes.txt");
    me.press_by("Cancel", "Save");
    me.sees("Choose which version to keep");
    me.comes_to_rest();
    holds(me, "notes.txt", "My one\n");
    closes(me);
    me.sees_no("api · notes.txt");
    me.press("Discard");
    common::wait_until(&mut me.cx, |cx| cx.cx.read(|cx| cx.windows().is_empty()));
    assert_eq!(
        fs::read_to_string(me.sb.path("repos/web/notes.txt")).unwrap(),
        "two\n"
    );
});

/// Windows presses the button itself.
#[cfg(not(windows))]
#[test]
fn the_cross_the_app_draws_asks_as_the_one_of_the_system() {
    use gpui_kit::test::ElementSnapshot;
    use kit::frame::{Chrome, set_chrome};

    let me = &mut Person::at(Place::Here, |sb| _ = seed(sb));
    opens(me);
    writes_into(me, "notes.txt", "My ");
    me.cx.update(|_, cx| set_chrome(Some(Chrome::Controls), cx));
    for page in ["Home", "Settings"] {
        me.press(page);
        // It has no words.
        let cross = me.until("The cross of the window", |look| {
            let cross = |e: &&ElementSnapshot| e.path().ends_with(&["close".into()]);
            Some(look.things.iter().find(cross)?.bounds())
        });
        me.clicks(cross.center(), false);
        me.sees("Save changes before closing?");
        me.press("Cancel");
    }
    me.cx.update(|_, cx| set_chrome(None, cx));
}

everywhere!(what_is_not_saved_outlives_the_app, |place| {
    let me = &mut Person::at(place, |sb| _ = seed(sb));
    opens(me);
    writes_into(me, "notes.txt", "My ");
    me.restarts();
    holds(me, "notes.txt", "one\n");
    me.writes("api", "notes.txt", "two\n");
    me.goes_to("Repositories");
    me.press("api");
    me.finds_written("My one");
    me.sees("The file changed on disk while you edited it.");
    me.press("Keep mine");
    me.press("Save");
    me.sees_no("not saved");
    holds(me, "notes.txt", "My one\n");
    me.restarts();
    me.goes_to("Repositories");
    me.press("api");
    me.finds_written("My one");
    me.sees_no("not saved");
});

#[test]
fn files_of_the_computer_open_with_the_app() {
    let me = &mut Person::at(Place::Here, |sb| {
        crate::past::mission(sb, "api");
        let outside = sb.path("outside");
        fs::create_dir(&outside).unwrap();
        sb.git(&outside, &["init", "-q"]);
        common::write(&outside, [("in.txt", "in a repository\n")]);
        fs::write(sb.path("page.MARKDOWN"), "# Page\n\n[Gone](gone.md)").unwrap();
        fs::write(sb.path("dot.PPM"), b"P6\n1 1\n255\n\xff\x00\x00").unwrap();
    });
    let files = ["dot.PPM", "outside/in.txt", "page.MARKDOWN"].map(|f| me.sb.path(f));
    me.is_handed(&files);
    me.press_words("Gone");
    me.sees("There is no file");
    me.press("Edit");
    me.key("secondary-a");
    me.types("# Mine");
    me.press("Read");
    me.sees("Mine");
    me.press("Save");
    me.sees_no("not saved");
    assert_eq!(fs::read_to_string(&files[2]).unwrap(), "# Mine");
    fs::write(&files[2], "# Theirs").unwrap();
    me.sees("Theirs");
    me.press_tab("dot.PPM");
    let shown = |look: &Look| look.things.iter().any(|e| e.role() == Some(Role::Image));
    me.comes_to("no picture", shown);
    me.sees_no("Add ");
    me.press_tab("in.txt");
    me.press("Add outside");
    me.sees_no("Add outside");
    me.goes_to("Repositories");
    me.sees("outside");
    let empty = me.sb.path("empty.txt");
    fs::write(&empty, "").unwrap();
    me.is_handed(&[empty]);
    // There is nothing to read in it.
    me.comes_to_rest();
    me.types("Begin");
    me.finds_written("Begin");
    me.is_handed(&[me.sb.path("trees/api/notes.txt")]);
    me.finds_written("As it was");
    me.press("api work");
    me.press_tab("Files");
    me.sees_no("Pick a file in the tree.");
    me.finds_written("As it was");
}

#[test]
fn quitting_asks_of_live_work_first_then_of_what_is_not_saved() {
    let words = "Look\nfake: wait gate; say Looked";
    let me = &mut begins_to(Place::Here, words, "{}");
    me.sees("Working 1");
    me.goes_to("Repositories");
    me.press("api");
    me.press("README.md");
    me.press("Edit");
    me.types("My ");
    me.sees("not saved");
    let quits = |me: &mut Person| {
        me.cx.update(|_, cx| detached_app::dock::quit(cx));
        me.sees("Quit Detached and stop live work?");
    };
    quits(me);
    me.press("Cancel");
    me.sees("not saved");
    quits(me);
    me.press("Quit");
    me.press_by("Cancel", "Save");
    me.comes_to_rest();
    holds(me, "README.md", "My hello\n");
}

#[test]
fn closing_a_file_gives_the_keyboard_to_the_one_before() {
    let me = &mut Person::at(Place::Here, |sb| _ = seed(sb));
    opens(me);
    writes_into(me, "notes.txt", "My ");
    me.press("other.txt");
    me.finds_written("other");
    me.key("secondary-w");
    me.finds_written("My one");
    me.types("own ");
    me.finds_written("My own one");
}

#[test]
fn what_is_written_without_the_line_is_saved_once_it_is_back() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = seed(sb));
    opens(me);
    writes_into(me, "notes.txt", "My ");
    me.loses_the_line();
    me.sees("Reconnecting to Home");
    me.key("secondary-s");
    me.types("own ");
    me.finds_written("My own one");
    holds(me, "notes.txt", "one\n");
    me.has_the_line_again();
    me.finds_written("My own one");
    me.sees_no("Reconnecting to Home");
    me.key("secondary-s");
    me.sees_no("not saved");
    holds(me, "notes.txt", "My own one\n");
}

everywhere!(what_is_not_saved_outlives_a_crash, |place| {
    let me = &mut Person::at(place, |sb| _ = seed(sb));
    opens(me);
    writes_into(me, "notes.txt", "My ");
    me.waits(2);
    me.types("own ");
    me.key("backspace");
    me.waits(2);
    me.falls_over();
    holds(me, "notes.txt", "one\n");
    me.goes_to("Repositories");
    me.press("api");
    me.sees("notes.txt, not saved");
    me.finds_written("My ownone");
    me.key("secondary-w");
    me.press("Discard");
    me.sees("Pick a file in the tree.");
    me.waits(2);
    me.falls_over();
    me.goes_to("Repositories");
    me.press("api");
    me.press("notes.txt");
    me.finds_written("one");
    me.sees_no("not saved");
});

everywhere!(
    a_file_not_looked_at_since_a_restart_is_asked_about,
    |place| {
        let me = &mut Person::at(place, |sb| _ = seed(sb));
        opens(me);
        writes_into(me, "notes.txt", "My ");
        me.press("other.txt");
        me.finds_written("other");
        me.restarts();
        me.goes_to("Repositories");
        me.press("api");
        me.finds_written("other");
        me.sees("notes.txt, not saved");
        me.press("Close notes.txt");
        me.sees("Save changes before closing?");
        me.press_by("Cancel", "Save");
        me.sees_no("not saved");
        holds(me, "notes.txt", "My one\n");
    }
);

everywhere!(
    what_is_written_stays_when_its_repository_is_only_read,
    |place| {
        let me = &mut Person::at(place, |sb| _ = seed(sb));
        opens(me);
        writes_into(me, "notes.txt", "My ");
        me.press_tab("Settings");
        me.press("Read only");
        me.has_set("Read only", "on");
        me.press_tab("Files");
        me.press("Close notes.txt");
        me.press_by("Cancel", "Save");
        me.sees("notes.txt is not saved: its repository is read only.");
        me.finds_written("My one");
        me.press_tab("Settings");
        me.press("Read only");
        me.has_set("Read only", "off");
        me.press_tab("Files");
        me.press("Close notes.txt");
        me.press_by("Cancel", "Save");
        me.sees("Pick a file in the tree.");
        holds(me, "notes.txt", "My one\n");
    }
);

#[test]
fn quitting_names_running_processes_once_and_asks_about_ops_and_terminals() {
    let me = &mut Person::at(Place::Here, |sb| {
        crate::windows::three(sb);
        let api = sb.path("repos/api");
        let def = detached_core::processes::Definition {
            name: "serve".into(),
            command: crate::processes::SERVES.into(),
            ..Default::default()
        };
        detached_core::processes::save(&sb.state, &api, &def).unwrap();
    });
    me.key("secondary-shift-n");
    me.is_taken_to("Other");
    me.goes_to_the_window_of("Default");
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Processes");
    me.press("Start");
    me.sees("Running");
    me.cx.update(|_, cx| detached_app::dock::quit(cx));
    me.sees("Quit Detached and stop live work?");
    assert_eq!(me.stands_still().times("Process: serve"), 1);
    me.press("Cancel");
    me.press("Stop");
    me.sees_no("Running");

    let (go, held) = mpsc::channel::<()>();
    let op = me.cx.update(|_, cx| {
        kernel::activity::Activity::global(cx).update(cx, |a, cx| {
            a.run_op("api", "Clone", move |_, _, _| _ = held.recv(), cx)
        })
    });
    me.sees("Clone api");
    me.cx.update(|_, cx| detached_app::dock::quit(cx));
    me.sees("Quit Detached and stop live work?");
    me.sees("Clone · api");
    me.press("Cancel");
    drop(go);
    me.cx.foreground_executor().block_test(op);

    #[cfg(unix)]
    {
        me.goes_to_the_window_of("Other");
        me.closes_the_window();
        me.goes_to_the_window_of("Default");
        me.key("secondary-t");
        me.types(&crate::terminals::says_42("ok"));
        me.key("enter");
        me.sees("ok-42");
        me.cx.update(|_, cx| detached_app::dock::quit(cx));
        assert_eq!(
            me.stands_still().times("Quit Detached and stop live work?"),
            0
        );
        me.press_tab("api");
        me.types("sleep 60");
        me.key("enter");
        me.press_tab("sleep");
        assert!(
            !me.cx.simulate_close(),
            "last window closed with sleep running"
        );
        me.sees("Close the last window with work in progress?");
        me.sees("sleep");
        me.press("Cancel");
        // Hide the terminal panel so the Quit sheet is the only text naming `sleep`.
        me.press("Terminal");
        me.key("secondary-shift-n");
        me.is_taken_to("Other");
        me.goes_to_the_window_of("Default");
        me.cx.update(|_, cx| detached_app::dock::quit(cx));
        me.sees("Quit Detached and stop live work?");
        assert_eq!(me.stands_still().times("sleep"), 1);
        me.press("Cancel");
        me.press("Terminal");
        me.press_tab("sleep");
        me.key("ctrl-c");
        me.press_tab("api");
    }
}

#[test]
fn loose_file_add_repo_replaces_tab_with_draft_and_shows_reload_error_without_stealing_focus() {
    let me = &mut Person::at(Place::Here, |sb| {
        seed(sb);
        let outside = sb.path("outside");
        fs::create_dir(&outside).unwrap();
        sb.git(&outside, &["init", "-q"]);
        common::write(&outside, [("in.txt", "in a repository\n")]);
        fs::write(sb.path("loose.txt"), "initial loose\n").unwrap();
        fs::write(sb.path("slow.txt"), "slow loose\n").unwrap();
    });

    // A slow loose-file load does not steal focus once the person moved elsewhere.
    me.press("New chat");
    me.sees("What should we work on");
    me.shows_the_panel();
    me.press_tab("Files");
    me.tries("Show the tree");
    me.sees("notes.txt");
    let hold = me.has_no_free_thread();
    let slow = me.sb.path("slow.txt").display().to_string();
    me.cx.update(|_, cx| {
        Workspace::global(cx).update(cx, |w, cx| w.show(kernel::doc::Doc::Loose(slow), cx));
    });
    me.sees("Reading the file…");
    me.press("Working tree");
    me.types("xy");
    drop(hold);
    me.finds_written("slow loose");
    me.types("zw");
    me.finds_written("xyzw");
    me.key("escape");
    me.press_tab("slow.txt");
    me.key("secondary-w");

    // Reload turning into a binary file while unsaved shows an error banner over the draft.
    me.is_handed(&[me.sb.path("loose.txt")]);
    me.finds_written("initial loose");
    me.press("Edit");
    me.types("Mine ");
    me.finds_written("Mine initial loose");
    fs::write(me.sb.path("loose.txt"), b"\0\x01\x02\x03").unwrap();
    me.sees("Binary file");
    me.sees("Read it again");
    me.finds_written("Mine initial loose");
    me.key("secondary-w");
    me.press("Discard");

    // Add <repo> replaces the Loose tab in place and keeps its unsaved text.
    me.is_handed(&[me.sb.path("outside/in.txt")]);
    me.finds_written("in a repository");
    me.press("Edit");
    me.types("Unsaved ");
    me.sees("in.txt, not saved");
    me.press("Add outside");
    me.sees_no("Add outside");
    me.finds_written("Unsaved in a repository");
    me.sees("in.txt, not saved");
    let look = me.stands_still();
    let in_tabs = look
        .things
        .iter()
        .filter(|e| {
            e.role() == Some(Role::Tab) && e.label().is_some_and(|l| l.starts_with("in.txt"))
        })
        .count();
    assert_eq!(
        in_tabs,
        1,
        "Add repo left duplicate tabs{}",
        look.describe()
    );
    me.press("Save");
    me.sees_no("not saved");
    assert_eq!(
        fs::read_to_string(me.sb.path("outside/in.txt")).unwrap(),
        "Unsaved in a repository\n"
    );
}

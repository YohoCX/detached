//! The files of a repository, read.

use std::path::PathBuf;

use detached_app::files::REVEAL_LABEL;
use detached_core::git::testutil::Sandbox;

use gpui_kit::Role;

use crate::common;
use crate::common::mission::topic;
use crate::hand::{Look, Person, Place, everywhere, own};

const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"/>"#;
pub(crate) const BACK: &str = if cfg!(target_os = "macos") {
    "cmd-["
} else {
    "alt-left"
};
pub(crate) const FORWARD: &str = if cfg!(target_os = "macos") {
    "cmd-]"
} else {
    "alt-right"
};

fn guide() -> String {
    let filler = "A paragraph long enough for the guide to go out of sight.\n\n".repeat(80);
    format!(
        "# Guide\n\n[Last part](#usage)\n\n[Notes](../notes.txt)\n\n[Line 40](../notes.txt#L40)\n\n[Gone](gone.md)\n\n\
         [Web](https://example.com/x)\n\n[Script](javascript:alert(1))\n\n- [x] Ready\n\n\
         ```ts\nconst a = 1\n```\n\n```mermaid\ngraph TD; A-->\n```\n\n{filler}## Usage\n\nThe end\n"
    )
}

/// `api` with a branch `cap` of its own words, and work not committed.
fn seed(sb: &Sandbox) -> PathBuf {
    let api = common::pushed(sb, "api");
    let numbers: String = (1..=60).map(|n| format!("number {n}\n")).collect();
    common::write(
        &api,
        [
            (".gitignore", ".cache/\n"),
            ("docs/guide.md", &guide()),
            ("docs/logo.svg", SVG),
            ("notes.txt", &numbers),
            ("src/part_1.ts", "one\n"),
            ("src/part_10.ts", "ten\n"),
            ("src/part_2.spec.ts", "checks two\n"),
            ("src/part_2.ts", "two\n"),
        ],
    );
    let git = |args: &[&str]| _ = sb.git(&api, args);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "Begin"]);
    git(&["checkout", "-qb", "cap"]);
    sb.commit(&api, "src/cap.ts", "capped\n", "Cap");
    git(&["checkout", "-q", "main"]);
    common::write(
        &api,
        [
            (".cache/deep/big.log", "log\n"),
            ("src/part_1.ts", "one more\n"),
            ("later.txt", "later\n"),
        ],
    );
    api
}

fn opens(me: &mut Person) {
    me.goes_to("Repositories");
    me.press("api");
    me.sees("Pick a file in the tree.");
}

everywhere!(files_are_found_in_their_tree, |place| {
    let me = &mut Person::at(place, |sb| _ = seed(sb));
    opens(me);
    me.press("src");
    me.sees_over("part_1.ts", "part_2.ts");
    me.sees_over("part_2.ts", "part_10.ts");
    // Tests of a file are folded under it.
    me.sees_no("part_2.spec.ts");
    let press = |me: &mut Person, keys: &[&str]| keys.iter().for_each(|key| me.key(key));
    press(me, &["down", "down", "right"]);
    me.sees_over("part_2.spec.ts", "part_10.ts");
    press(me, &["left", "left", "left"]);
    me.sees_no("part_1.ts");
    press(me, &["right", "down", "enter"]);
    me.finds_written("one more");
    me.press("docs");
    me.key("shift-f10");
    me.press("Copy path");
    me.has_copied("docs");
    me.press_by("Working tree", "More");
    me.press("Related files under their main one");
    me.sees_over("part_2.spec.ts", "part_2.ts");
    me.press("part_2.ts");
    me.finds_written("two");
    me.sees("Not in git yet");

    me.press(".cache");
    me.press("deep");
    me.sees("big.log");
    me.writes("api", ".cache/deep/more.log", "log\n");
    me.writes("api", "last.txt", "last\n");
    me.sees("more.log");
    me.menu_of(".cache");
    me.press("Hide .cache in every repository");
    me.sees_no("big.log");
    me.writes("api", ".my notes", "mine\n");
    me.menu_of(".my notes");
    me.press("Hide .my notes in every repository");
    me.comes_to("hidden", |look| look.called(".my notes").is_empty());
    me.press_by(".my notes hidden in every repository", "Undo");
    me.comes_to("shown", |look| look.called(".my notes").len() == 1);
    me.restarts();
    me.goes_to("Repositories");
    me.press("api");
    me.sees("part_2.spec.ts");
    me.sees_no(".cache");
});

everywhere!(files_are_read_as_a_branch_or_a_commit_has_them, |place| {
    let me = &mut Person::at(place, |sb| _ = seed(sb));
    opens(me);
    me.press("src");
    me.press("Working tree");
    me.types("no-such");
    me.key("enter");
    me.sees("no-such");
    me.press("Back to the working tree");
    me.sees("later.txt");
    me.press("Working tree");
    me.types("cap");
    me.key("enter");
    me.press("cap.ts");
    me.finds_written("capped");
    me.types("not here");
    me.finds_written("capped");
    me.sees("api @ cap");
    me.sees_no("Edit");
    me.sees_no("later.txt");
    let first = me
        .sb
        .git(&me.sb.path("repos/api"), &["rev-parse", "origin/main"]);
    me.press_by("Back to the working tree", "cap");
    me.press_field("Find a branch, or write a tag or a commit");
    me.types(&first[..8]);
    me.key("enter");
    me.sees_no("notes.txt");
    me.press("Back to the working tree");
    me.sees("later.txt");
});

everywhere!(a_file_is_taken_out_of_the_app, |place| {
    let me = &mut Person::at(place, |sb| _ = seed(sb));
    opens(me);
    me.menu_of("notes.txt");
    me.press("Copy path");
    me.has_copied("notes.txt");
    me.menu_of("notes.txt");
    me.press("Copy full path");
    me.has_copied(&own("repos/api/notes.txt"));
    me.menu_of("notes.txt");
    if place == Place::OtherMachine {
        me.sees("Copy path");
        return me.sees_no(REVEAL_LABEL);
    }
    me.press(REVEAL_LABEL);
    me.finder_shows("notes.txt");
    me.press("later.txt");
    me.finds_written("later");
    me.key("secondary-shift-r");
    me.finder_shows("later.txt");
});

everywhere!(what_is_no_text_says_what_it_is, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = seed(sb);
        std::fs::write(api.join("part.bin"), b"\0\x01").unwrap();
        std::fs::write(api.join("big.txt"), "a".repeat(6 << 20)).unwrap();
    });
    opens(me);
    me.press("part.bin");
    me.sees("Binary file");
    me.press("big.txt");
    me.sees("File too large to show (6.0 MB)");
    me.press("docs");
    me.press("logo.svg");
    let shown = |look: &Look| look.things.iter().any(|e| e.role() == Some(Role::Image));
    me.comes_to("no picture", shown);
    me.press("Close logo.svg");
    me.writes("api", "docs/logo.svg", "broken");
    me.press("logo.svg");
    me.sees("Could not decode image");
});

everywhere!(a_page_of_words_is_read_with_its_links, |place| {
    let me = &mut Person::at(place, |sb| _ = seed(sb));
    opens(me);
    me.press("docs");
    me.press("guide.md");
    me.sees("Ready");
    me.sees_no("[x]");
    me.sees("const a = 1");
    me.sees("graph TD; A-->");
    me.press_words("Web");
    common::wait_until(&mut me.cx, |cx| {
        cx.opened_url().as_deref() == Some("https://example.com/x")
    });
    me.press_words("Script");
    me.sees("scheme javascript is not supported");
    me.press_words("Notes");
    me.finds_written("number 60");
    me.press("guide.md");
    me.press_words("Line 40");
    me.finds_written("number 60");
    me.key("shift-end");
    me.key("secondary-c");
    me.has_copied("number ");
    assert_eq!(
        me.cx
            .read_from_clipboard()
            .and_then(|c| c.text())
            .as_deref(),
        Some("number 40")
    );
    me.press("guide.md");
    me.press_words("Gone");
    me.sees("File not found: docs/gone.md");
    me.press("guide.md");
    me.sees_no("The end");
    me.press_words("Last part");
    me.sees("The end");
    me.sees_no("Ready");
    me.key("secondary-l");
    me.types("3");
    me.key("enter");
    me.finds_written("[x] Ready");
    me.press("Read");
    me.press("Edit");
    me.finds_written("[x] Ready");
    // The next one opens to be written too.
    me.press("README.md");
    me.finds_written("hello");
});

everywhere!(a_markdown_link_to_a_folder_says_it_is_a_folder, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = seed(sb);
        common::write(
            &api,
            [(
                "docs/links.md",
                "[Dir](../src)\n\n[Trailing](../src/)\n\n[Gone](gone.md)\n",
            )],
        );
        std::fs::create_dir(sb.path("sub")).unwrap();
        std::fs::write(sb.path("outside.md"), "[Sub](sub)\n").unwrap();
    });
    opens(me);
    me.press("docs");
    me.press("links.md");
    for label in ["Dir", "Trailing"] {
        me.press_words(label);
        me.sees("src is a folder");
        assert_eq!(me.stands_still().times("File not found"), 0);
        me.press("links.md");
    }
    me.press_words("Gone");
    me.sees("File not found: docs/gone.md");

    if place == Place::Here {
        me.is_handed(&[me.sb.path("outside.md")]);
        me.press_words("Sub");
        me.sees("is a folder");
        assert_eq!(me.stands_still().times("There is no file"), 0);
    }
});

everywhere!(one_goes_to_a_line_and_back_to_where_one_was, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api"]);
        let numbers: String = (1..=60).map(|n| format!("number {n}\n")).collect();
        common::write(
            &topic.trees[0],
            [("notes.txt", &*numbers), ("later.txt", "later\n")],
        );
        of = Some(topic);
    });
    me.press("Retry payments");
    me.press("Files");
    me.press("notes.txt");
    me.finds_written("number 60");
    me.key("secondary-l");
    me.types("nowhere");
    me.key("enter");
    me.sees("Use a line or line:column, such as 12:3.");
    me.key("secondary-a");
    me.types("40:8");
    me.key("enter");
    let at = |me: &mut Person, rest: &str| {
        me.key("shift-end");
        me.key("secondary-c");
        me.has_copied(rest);
    };
    at(me, "40");
    me.key("shift-f10");
    me.press("Find");
    me.types("number 7");
    me.finds_written("number 7");
    me.sees("1 of 1");
    me.key("escape");
    me.press("later.txt");
    me.finds_written("later");
    me.key(BACK);
    me.finds_written("number 60");
    at(me, "40");
    me.key(FORWARD);
    me.finds_written("later");
});

#[test]
fn a_file_read_late_leaves_the_keyboard_where_it_is() {
    let me = &mut Person::at(Place::Here, |sb| _ = seed(sb));
    opens(me);
    let api = me.sb.path("repos/api").display().to_string();
    let (started, release) = detached_core::testutil::hold_file_read(&api, "notes.txt");
    me.press("notes.txt");
    common::wait_until(&mut me.cx, |_| started.try_recv().is_ok());
    me.press("Working tree");
    me.types("ma");
    release.send(()).unwrap();
    me.finds_written("number 60");
    me.types("in");
    me.finds_written("main");
}

everywhere!(non_utf8_and_symlinks_open_read_only_without_edit, |place| {
    let mut linked = false;
    let me = &mut Person::at(place, |sb| {
        let api = seed(sb);
        std::fs::write(api.join("cp1251.txt"), b"\xcf\xf0\xe8\xe2\xe5\xf2\n").unwrap();
        linked = detached_core::testutil::symlink_file("notes.txt", api.join("alias.txt")).is_ok();
    });
    opens(me);
    me.press("cp1251.txt");
    me.finds_written("\u{FFFD}");
    let look = me.stands_still();
    assert_eq!(
        look.buttons("Edit"),
        0,
        "non-UTF-8 file must not offer Edit{}",
        look.describe()
    );
    assert!(
        look.times("UTF-8") > 0,
        "non-UTF-8 file must explain why it cannot be edited{}",
        look.describe()
    );
    if linked {
        me.press("alias.txt");
        me.finds_written("notes.txt");
        let look = me.stands_still();
        assert_eq!(
            look.buttons("Edit"),
            0,
            "symlink must not offer Edit{}",
            look.describe()
        );
        assert!(
            look.times("link") > 0,
            "symlink must explain why it cannot be edited{}",
            look.describe()
        );
    }
});

#[test]
fn historical_files_and_other_pages_do_not_reveal_on_disk() {
    let me = &mut Person::at(Place::Here, |sb| {
        let topic = topic(sb, &["api"]);
        let api = sb.path("repos/api");
        sb.git(&api, &["checkout", "-qb", "cap"]);
        sb.commit(&api, "src/cap.ts", "capped\n", "Cap");
        sb.git(&api, &["checkout", "-q", "main"]);
        common::write(
            &topic.trees[0],
            [("notes.txt", "notes\n"), ("later.txt", "later\n")],
        );
    });
    let no_reveal = |me: &mut Person| {
        me.key("secondary-shift-p");
        me.types(REVEAL_LABEL);
        me.cannot_as(REVEAL_LABEL, "Unavailable in this view");
        me.key("escape");
        me.key("secondary-shift-r");
        me.stands_still();
        assert!(!me.sb.path("shown").exists(), "unexpected reveal");
    };

    me.press("Retry payments");
    me.shows_the_panel();
    me.press_tab("Files");
    me.press("notes.txt");
    me.finds_written("notes");
    me.key("secondary-shift-r");
    me.finder_shows("notes.txt");

    me.goes_to("Home");
    me.sees("New chat");
    no_reveal(me);
    me.goes_to("Repositories");
    me.sees("api");
    no_reveal(me);
    me.goes_to("History");
    me.sees("1 mission ·");
    no_reveal(me);
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Log");
    no_reveal(me);

    me.goes_to("Retry payments");
    me.shows_the_panel();
    me.press_tab("Files");
    me.tries("Show the tree");
    me.press("Working tree");
    me.types("cap");
    me.key("enter");
    me.press("src");
    me.sees("cap.ts");

    me.menu_of("cap.ts");
    me.sees("Copy path");
    me.sees_no(REVEAL_LABEL);
    me.key("escape");

    let (from, to) = (me.place_of("cap.ts"), me.place_of("Message"));
    me.drags(from, to);
    me.stands_still();
    me.sees_no("File 1");

    me.press("cap.ts");
    me.finds_written("capped");
    me.tries("Hide the tree");
    me.menu_of("cap.ts");
    me.sees("Close");
    me.sees_no(REVEAL_LABEL);
    me.key("escape");
    no_reveal(me);

    me.tries("Show the tree");
    me.press("Back to the working tree");
    me.sees("later.txt");
    let (from, to) = (me.place_of("later.txt"), me.place_of("Message"));
    me.drags(from, to);
    me.sees("File 1 · later.txt");
}

#[test]
fn file_actions_match_what_is_open_and_goto_line_works_on_loose_files() {
    let me = &mut Person::at(Place::Here, |sb| {
        let api = seed(sb);
        sb.commit(&api, "part.bin", "\0\x01", "Bin");
        std::fs::write(api.join("part.bin"), b"\0\x02").unwrap();
        let numbers: String = (1..=60).map(|n| format!("number {n}\n")).collect();
        std::fs::write(sb.path("outside.txt"), numbers).unwrap();
        std::fs::write(sb.path("dot.ppm"), b"P6\n1 1\n255\n\xff\x00\x00").unwrap();
    });
    let unavailable = |me: &mut Person, action: &str| {
        me.key("secondary-shift-p");
        me.types(action);
        me.cannot_as(action, "Unavailable in this view");
        me.key("escape");
    };
    let image = |look: &Look| look.things.iter().any(|e| e.role() == Some(Role::Image));

    unavailable(me, "Show diff");

    me.is_handed(&[me.sb.path("dot.ppm"), me.sb.path("outside.txt")]);
    me.finds_written("number 60");
    unavailable(me, "Show diff");
    me.key("secondary-l");
    me.types("40:8");
    me.key("enter");
    me.key("shift-end");
    me.key("secondary-c");
    me.has_copied("40");

    me.press_tab("dot.ppm");
    me.comes_to("no picture", image);
    for action in ["Go to line", "Save", "Show diff"] {
        unavailable(me, action);
    }

    opens(me);
    me.press("docs");
    me.press("logo.svg");
    me.comes_to("no picture", image);
    for action in ["Go to line", "Save"] {
        unavailable(me, action);
    }

    me.press("part.bin");
    me.sees("Binary file");
    for action in ["Go to line", "Save"] {
        unavailable(me, action);
    }
    me.key("secondary-d");
    me.sees("part.bin (diff)");
    me.sees("Binary file");
    for action in ["Next change", "Previous change", "Go to line"] {
        unavailable(me, action);
    }
}

everywhere!(
    a_file_opens_as_the_tree_shows_it_until_another_is_read,
    |place| {
        let me = &mut Person::at(place, |sb| _ = seed(sb));
        opens(me);
        me.sees("later.txt");
        me.press("Working tree");
        me.types("cap");
        me.sees("cap");
        let held = me.work_waits();
        me.key("enter");
        me.sees("Back to the working tree");
        me.press("later.txt");
        drop(held);
        me.finds_written("later");
    }
);

everywhere!(back_and_forward_walk_files_on_a_repository_page, |place| {
    let me = &mut Person::at(place, |sb| {
        seed(sb);
        common::pushed(sb, "web");
    });
    // Record a file in another repository first to ensure repo history stays scoped to `api`.
    me.goes_to("Repositories");
    me.press("web");
    me.press("README.md");
    me.sees("hello");

    opens(me);
    me.press("notes.txt");
    me.finds_written("number 60");
    me.key("secondary-l");
    me.types("40:8");
    me.key("enter");
    let at = |me: &mut Person, rest: &str| {
        me.key("shift-end");
        me.key("secondary-c");
        me.has_copied(rest);
    };
    at(me, "40");
    me.press("later.txt");
    me.finds_written("later");

    me.key(BACK);
    me.finds_written("number 60");
    at(me, "40");
    me.key(FORWARD);
    me.finds_written("later");

    // Exhausting `api`'s file history returns to Repositories instead of jumping into `web`'s file.
    me.key(BACK);
    me.finds_written("number 60");
    me.key(BACK);
    me.key(BACK);
    me.sees("web");
    me.sees_no("Pick a file in the tree.");
});

everywhere!(
    reopening_the_open_file_or_going_back_keeps_where_one_was_reading,
    |place| {
        let me = &mut Person::at(place, |sb| _ = seed(sb));
        opens(me);
        me.press("notes.txt");
        me.finds_written("number 60");
        for _ in 0..20 {
            me.key("down");
        }
        let check = |me: &mut Person| {
            me.key("shift-end");
            me.key("secondary-c");
            me.has_copied("number 21");
            me.key("left");
        };
        check(me);
        // Clicking the already open file in the tree keeps the place instead of resetting to line 1.
        me.press_by("later.txt", "notes.txt");
        check(me);
        // Opening another file and going Back restores the read line even without Go to Line.
        me.press("later.txt");
        me.finds_written("later");
        me.key(BACK);
        me.finds_written("number 60");
        check(me);
    }
);

everywhere!(
    markdown_header_tracks_source_after_find_or_goto_and_read_only_markdown_returns_to_preview,
    |place| {
        let me = &mut Person::at(place, |sb| {
            let api = seed(sb);
            sb.commit(&api, "note.md", "# Note\n\n- [x] Ready\n", "Add note");
            sb.git(&api, &["checkout", "-q", "cap"]);
            sb.commit(&api, "note.md", "# Note\n\n- [x] Ready\n", "Cap note");
            sb.git(&api, &["checkout", "-q", "main"]);
        });
        let picked = |look: &Look, name: &str| {
            look.called(name).first().and_then(|e| e.checked()) == Some(true)
        };
        opens(me);
        me.press("note.md");
        me.sees("Ready");
        me.sees_no("[x]");
        assert!(picked(&me.stands_still(), "Read"));

        me.key("secondary-f");
        me.types("Ready");
        me.finds_written("[x] Ready");
        assert!(picked(&me.stands_still(), "Edit"));
        assert!(!picked(&me.stands_still(), "Read"));
        me.key("escape");
        me.press("Read");
        me.sees("Ready");
        me.sees_no("[x]");
        assert!(picked(&me.stands_still(), "Read"));

        me.key("secondary-l");
        me.types("3");
        me.key("enter");
        me.finds_written("[x] Ready");
        assert!(picked(&me.stands_still(), "Edit"));
        me.press("Read");
        me.sees_no("[x]");

        // Historical read-only Markdown offers Read | Source and returns to Preview after Find.
        me.key("secondary-w");
        me.press("Working tree");
        me.types("cap");
        me.key("enter");
        me.sees("Back to the working tree");
        me.sees_no("later.txt");
        me.press("note.md");
        me.sees("Ready");
        me.sees_no("[x]");
        me.comes_to("the older file is not there to read alone", |l| {
            picked(l, "Read") && l.called("Edit").is_empty() && !l.called("Source").is_empty()
        });

        me.key("secondary-f");
        me.types("Ready");
        me.finds_written("[x] Ready");
        assert!(picked(&me.stands_still(), "Source"));
        assert!(!picked(&me.stands_still(), "Read"));
        me.key("escape");
        me.press("Read");
        me.sees("Ready");
        me.sees_no("[x]");
        assert!(picked(&me.stands_still(), "Read"));
    }
);

#[test]
fn a_slow_file_load_does_not_steal_focus_from_home_settings_or_chat() {
    let mut outside = PathBuf::new();
    let me = &mut Person::at(Place::Here, |sb| {
        let (_, tree) = crate::past::mission(sb, "api");
        common::write(
            &tree,
            [
                ("alpha.txt", "alpha body\n"),
                ("beta.txt", "beta body\n"),
                ("gamma.txt", "gamma body\n"),
            ],
        );
        outside = sb.path("outside.txt");
        std::fs::write(&outside, "outside body\n").unwrap();
    });
    me.sizes(1600., 900.);
    me.goes_to("api work");
    me.shows_the_panel();
    me.press_tab("Files");
    me.sees("alpha.txt");

    let held = me.work_waits();
    me.press("alpha.txt");
    me.goes_to("Home");
    me.press_field("Message");
    drop(held);
    me.stands_still();
    me.types("stay home");
    me.finds_written("stay home");

    me.goes_to("api work");
    me.shows_the_panel();
    me.press_tab("Files");
    me.sees("beta.txt");
    let held = me.work_waits();
    me.press("beta.txt");
    me.key("secondary-,");
    me.sees("Appearance");
    me.key("/");
    drop(held);
    me.stands_still();
    me.types("alerts");
    me.finds_written("alerts");
    me.key("escape");
    me.key("escape");

    let held = me.work_waits();
    me.press("gamma.txt");
    me.press_field("Message");
    me.types("in chat ");
    drop(held);
    me.stands_still();
    me.types("still");
    me.finds_written("in chat still");

    let held = me.work_waits();
    let loose = outside.display().to_string();
    me.cx.update(|_, cx| {
        kernel::workspace::Workspace::global(cx)
            .update(cx, |w, cx| w.show(kernel::doc::Doc::Loose(loose), cx));
    });
    me.key("secondary-,");
    me.sees("Appearance");
    me.key("/");
    drop(held);
    me.stands_still();
    me.types("keys");
    me.finds_written("keys");
    me.key("escape");
    me.key("escape");
    me.finds_written("outside body");
}

#[test]
fn a_delayed_show_diff_does_not_open_in_another_workspace() {
    let me = &mut Person::at(Place::Here, |sb| {
        let api = seed(sb);
        let id = sb.state.save_workspace("Other".into(), None).unwrap();
        sb.state
            .add_folder(Some(id), api.display().to_string())
            .unwrap();
    });
    me.key("secondary-o");
    me.press_line("Other");
    opens(me);
    me.press("src");
    me.press("part_1.ts");
    me.finds_written("one more");
    let other_scope = me
        .cx
        .read(|cx| kernel::workspace::Workspace::get(cx).scope().id().clone());

    me.key("secondary-o");
    me.press_line("Default");
    opens(me);
    me.press("src");
    me.press("part_1.ts");
    me.finds_written("one more");
    let api_path = me.cx.read(|cx| {
        kernel::workspace::Workspace::get(cx).repos()[0]
            .path
            .clone()
    });

    me.cx.update(|_, cx| {
        assert!(kernel::repo::Repo::update(cx, &api_path, |r, _| r.status = None).is_some());
    });
    let held = me.work_waits();
    me.key("secondary-d");
    me.cx.update(|_, cx| {
        kernel::workspace::Workspace::global(cx)
            .update(cx, |w, cx| w.switch_scope(&other_scope, cx));
    });
    common::settle(&me.cx);
    drop(held);
    me.stands_still();

    me.cx.read(|cx| {
        let w = kernel::workspace::Workspace::get(cx);
        assert_eq!(w.scope().id(), &other_scope);
        assert!(
            matches!(w.shown(), Some(kernel::doc::Doc::File(loc)) if loc.path == "src/part_1.ts"),
            "delayed Show Diff replaced the file in Other: {:?}",
            w.shown()
        );
    });

    me.key("secondary-o");
    me.press_line("Default");
    me.goes_to("Repositories");
    me.press("api");
    me.finds_written("one more");
    me.cx.update(|_, cx| {
        assert!(kernel::repo::Repo::update(cx, &api_path, |r, _| r.status = None).is_some());
    });
    me.key("secondary-d");
    common::wait_until(&mut me.cx, |cx| {
        cx.read(|cx| {
            matches!(
                kernel::workspace::Workspace::get(cx).shown(),
                Some(kernel::doc::Doc::Diff(diff)) if diff.path == "src/part_1.ts"
            )
        })
    });
}

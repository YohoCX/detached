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
const FORWARD: &str = if cfg!(target_os = "macos") {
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
    me.finds_written("hello");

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

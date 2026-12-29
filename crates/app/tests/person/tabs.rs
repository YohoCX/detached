//! The tabs of a mission: its tools, its files and its terminals.

use gpui_kit::{Modifiers, Pixels, Point, point, px};

use crate::common;
use crate::files::BACK;
use crate::hand::{Person, Place, everywhere, own};
use crate::past;
use crate::terminals::says_42;
use crate::windows::three;

/// Where the tab `name` is taken with the mouse.
fn tab(me: &mut Person, name: &str) -> Point<Pixels> {
    let look = me.stands_still();
    let close = look.called(&format!("Close {name}"))[0].bounds();
    close.center() - point(px(30.), px(0.))
}

/// Waits until the open files are `files`, from the left.
fn stand(me: &mut Person, files: &[&str]) {
    me.comes_to(&format!("the tabs are not {files:?}"), |look| {
        let tabs = look.things.iter();
        let tabs = tabs.filter_map(|e| Some((e, e.label()?.strip_prefix("Close ")?)));
        let mut tabs: Vec<_> = tabs.map(|(e, name)| (e.bounds().left(), name)).collect();
        tabs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        tabs.into_iter()
            .map(|(_, name)| name)
            .eq(files.iter().copied())
    });
}

everywhere!(open_files_take_one_tab_until_one_is_kept, |place| {
    let me = &mut Person::at(place, |sb| {
        let (_, tree) = past::mission(sb, "api");
        for file in ["one.txt", "two.txt", "three.txt"] {
            sb.commit(&tree, file, &format!("Of {file}"), "Files");
        }
    });
    me.sizes(1600., 1000.);
    me.goes_to("api work");
    me.shows_the_panel();
    me.press_tab("Files");
    let files = ["one.txt", "two.txt", "three.txt"];
    let opens = |me: &mut Person, file: &str| {
        me.press_by("README.md", file);
        me.finds_written(&format!("Of {file}"));
    };
    opens(me, "one.txt");
    opens(me, "two.txt");
    stand(me, &["two.txt"]);
    for file in files {
        opens(me, file);
        me.menu_of(&format!("Close {file}"));
        me.press("Keep open");
    }
    stand(me, &files);
    me.orders("Move tab left");
    stand(me, &["one.txt", "three.txt", "two.txt"]);
    me.orders("Previous tab");
    me.finds_written("Of one.txt");
    me.orders("Next tab");
    me.finds_written("Of three.txt");
    let [from, to] = ["one.txt", "two.txt"].map(|file| tab(me, file));
    me.drags(from, to);
    stand(me, &["three.txt", "two.txt", "one.txt"]);
    me.restarts();
    me.goes_to("api work");
    stand(me, &["three.txt", "two.txt", "one.txt"]);
    me.menu_of("Close one.txt");
    me.press("Copy path");
    me.has_copied("one.txt");
    me.menu_of("Close one.txt");
    me.press("Close the others");
    stand(me, &["one.txt"]);
    me.finds_written("Of one.txt");
});

everywhere!(a_tool_stands_where_one_puts_it, |place| {
    let me = &mut Person::at(place, |sb| {
        past::mission(sb, "api");
        past::mission(sb, "web");
    });
    me.sizes(1600., 1000.);
    me.goes_to("api work");
    me.shows_the_panel();
    let adds = |me: &mut Person, tool: &str| {
        me.press("Add a tool");
        me.press(tool);
    };
    adds(me, "Docs");
    me.menu_of("Close Docs");
    me.press("Keep in every mission");
    me.goes_to("web work");
    me.shows_the_panel();
    me.press_tab("Docs");
    me.sees("web has no index of its docs.");
    me.key("secondary-w");
    me.sees("web has no index of its docs.");
    me.menu_of("Docs");
    me.press("Keep in every mission");
    me.press("Close Docs");
    adds(me, "Log");
    // A click that slips a little, off the edge of its tab, is still one.
    let files = me.stands_still().called("Files")[0].bounds();
    let edge = point(files.right() - px(1.), files.center().y);
    me.drags(edge, edge + point(px(3.), px(0.)));
    me.sees("notes.txt");
    let at = tab(me, "Log");
    let halves = |me: &mut Person| me.stands_still().buttons("Add a tool");
    // Let go over the menu it stays, and at the foot of the panel it stands under the others.
    me.drags(at, point(px(100.), px(400.)));
    assert_eq!(halves(me), 1);
    me.drags(at, point(at.x, px(900.)));
    me.line("dock");
    assert_eq!(halves(me), 2);
    me.sees_over("Files", "Close Log");
    me.tries("Add a tool");
    me.press("Processes");
    me.sees_over("Files", "Close Processes");
    me.tries("This half");
    me.press("Close");
    assert_eq!(halves(me), 1);
    me.sees("Files");
    adds(me, "Close");
    me.sees("Show the panel");
});

#[test]
fn closing_the_upper_half_keeps_the_lower_one() {
    let me = &mut Person::at(Place::Here, |sb| _ = past::mission(sb, "api"));
    me.sizes(1600., 1000.);
    me.goes_to("api work");
    me.shows_the_panel();
    for tool in ["Docs", "Log"] {
        me.press("Add a tool");
        me.press(tool);
    }
    let at = tab(me, "Log");
    me.drags(at, point(at.x, px(900.)));
    me.line("dock");
    me.sees_over("Close Docs", "Close Log");
    me.press_by("Close Docs", "This half");
    me.press_item("Close");
    me.comes_to("still two halves", |l| l.buttons("Add a tool") == 1);
    let look = me.stands_still();
    assert_eq!(
        (look.buttons("Close Docs"), look.buttons("Close Log")),
        (0, 1)
    );
}

everywhere!(the_page_of_a_repository_shows_its_own_files, |place| {
    let me = &mut Person::at(place, |sb| {
        for (repo, files) in [
            ("api", ["one.txt", "two.txt"]),
            ("web", ["old.txt", "new.txt"]),
        ] {
            let at = common::pushed(sb, repo);
            for file in files {
                sb.commit(&at, file, &format!("Of {file}"), "Files");
            }
        }
    });
    me.sizes(1600., 1000.);
    let looks_at = |me: &mut Person, repo: &str| {
        me.goes_to("Repositories");
        me.press(repo);
        me.press("Files");
    };
    let keeps = |me: &mut Person, file: &str| {
        me.press(file);
        me.finds_written(&format!("Of {file}"));
        me.menu_of(&format!("Close {file}"));
        me.press("Keep open");
    };
    looks_at(me, "api");
    keeps(me, "one.txt");
    looks_at(me, "web");
    keeps(me, "new.txt");
    looks_at(me, "api");
    keeps(me, "two.txt");
    stand(me, &["one.txt", "two.txt"]);
    me.orders("Move tab left");
    stand(me, &["two.txt", "one.txt"]);
    me.orders("Next tab");
    me.finds_written("Of one.txt");
});

#[test]
fn a_repository_tab_strip_keeps_dragged_tabs_and_leaves_other_repositories_alone() {
    let me = &mut Person::at(Place::Here, |sb| {
        for (repo, files) in [
            ("api", ["one.txt", "two.txt"]),
            ("web", ["old.txt", "new.txt"]),
        ] {
            let at = common::pushed(sb, repo);
            for file in files {
                sb.commit(&at, file, &format!("Of {file}"), "Files");
            }
        }
    });
    me.sizes(1600., 1000.);
    let looks_at = |me: &mut Person, repo: &str| {
        me.goes_to("Repositories");
        me.press(repo);
        me.press_tab("Files");
    };
    let keeps = |me: &mut Person, file: &str| {
        me.press(file);
        me.finds_written(&format!("Of {file}"));
        me.menu_of(&format!("Close {file}"));
        me.press("Keep open");
    };
    looks_at(me, "api");
    keeps(me, "one.txt");
    me.press("two.txt");
    me.finds_written("Of two.txt");
    looks_at(me, "web");
    keeps(me, "new.txt");
    me.press("old.txt");
    me.finds_written("Of old.txt");
    looks_at(me, "api");
    stand(me, &["one.txt", "two.txt"]);
    let [from, to] = ["two.txt", "one.txt"].map(|file| tab(me, file));
    me.drags(from, to);
    me.press("README.md");
    me.sees("hello");
    stand(me, &["two.txt", "one.txt", "README.md"]);
    me.press("Close README.md");
    stand(me, &["two.txt", "one.txt"]);
    me.finds_written("Of one.txt");
    me.menu_of("Close two.txt");
    me.press("Close the others");
    stand(me, &["two.txt"]);
    looks_at(me, "web");
    stand(me, &["new.txt", "old.txt"]);
}

#[test]
fn the_keys_step_through_the_changes_one_looks_at() {
    let lines = |word: &str| -> String {
        let line = |n| match n {
            5 | 150 => format!("{word} {n}\n"),
            _ => format!("{n}\n"),
        };
        (0..200).map(line).collect()
    };
    let me = &mut Person::at(Place::Here, |sb| {
        let (_, tree) = past::mission(sb, "api");
        for file in ["one.txt", "two.txt"] {
            sb.commit(&tree, file, &lines("was"), "Before");
            common::write(&tree, [(file, lines(file))]);
        }
    });
    me.sizes(1600., 1000.);
    me.goes_to("api work");
    me.shows_the_panel();
    me.press_tab("Changes");
    me.press("Uncommitted");
    for file in ["one.txt", "two.txt"] {
        me.press_tab("Changes");
        me.press(file);
        me.sees(&format!("{file} 5"));
        me.press("Open in a tab of its own");
        me.sees("1 of 2");
    }
    me.orders("Previous tab");
    me.sees("one.txt 5");
    me.key("f7");
    me.sees("one.txt 150");
    me.sees("2 of 2");
    me.orders("Next tab");
    me.sees("two.txt 5");
    me.sees("1 of 2");
}

#[test]
fn each_workspace_has_its_own_tabs_and_terminals() {
    let me = &mut Person::at(Place::Here, three);
    let goes = |me: &mut Person, name: &str| {
        // Off the Mac a shell takes Ctrl+O.
        me.press(if name == "Other" { "Default" } else { "Other" });
        me.press_line(name);
        me.comes_to(name, |look| look.buttons(name) > 0);
    };
    let opens = |me: &mut Person| {
        me.key("secondary-p");
        me.types("plan");
        me.press_line("plan.txt");
    };
    opens(me);
    me.finds_written(&own("repos/api"));
    me.press("Terminal");
    me.types(&says_42("mine"));
    me.key("enter");
    me.sees("mine-42");
    goes(me, "Other");
    opens(me);
    me.finds_written(&own("/web"));
    me.sees_no("mine-42");
    goes(me, "Default");
    me.key("secondary-1");
    me.finds_written(&own("repos/api"));
    me.sees("mine-42");
    me.goes_to("Repositories");
    me.press("api");
    me.sees("Worktrees");
    goes(me, "Other");
    me.key(BACK);
    me.sees("Needs a hand");
    me.sees_no("Worktrees");
    let deletes = |me: &mut Person| {
        me.key("secondary-o");
        me.menu_of("Default");
        me.press("Delete…");
        me.press("Delete");
    };
    deletes(me);
    me.sees("Close its terminals first: api");
    me.restarts();
    me.key("secondary-1");
    me.finds_written(&own("/web"));
    goes(me, "Default");
    me.key("secondary-1");
    me.finds_written(&own("repos/api"));
    me.press("Close api");
    goes(me, "Other");
    deletes(me);
    me.key("secondary-o");
    me.sees("2 workspaces");
}

#[test]
fn a_tool_follows_the_repository_until_one_picks_its_own() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        common::pushed(sb, "web");
    });
    me.sizes(1600., 1000.);
    let looks_at = |me: &mut Person, repo: &str| {
        me.goes_to("Repositories");
        me.press(repo);
        me.sees("Worktrees");
        me.orders("Log");
    };
    looks_at(me, "api");
    me.press("Add a tool");
    me.press("Docs");
    me.sees("api has no index of its docs.");
    looks_at(me, "web");
    me.press_tab("Docs");
    me.sees("web has no index of its docs.");
    me.press_by("Refresh docs", "web");
    me.press_by("Create index…", "web");
    looks_at(me, "api");
    me.press_tab("Docs");
    me.sees("web has no index of its docs.");
}

#[test]
fn tabs_open_with_enter_and_space() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        of = Some(common::mission::topic(sb, &["api", "web"]));
    });
    me.sizes(1600., 1000.);
    me.press("Retry payments");
    me.shows_the_panel();
    me.press_tab("Mission");
    me.sees("Tasks");
    me.walks_to("tab", "Files");
    me.key("enter");
    me.sees_no("Tasks");
    me.walks_to("shift-tab", "Changes");
    me.key("space");
    me.sees("Uncommitted");
    me.press("Terminal");
    me.types(&says_42("trees"));
    me.key("enter");
    me.sees("trees-42");
    me.press("New terminal");
    me.press_item("web");
    me.sees_no("trees-42");
    me.press_tab("Mission");
    me.walks_to("shift-tab", "trees");
    me.key("enter");
    me.sees("trees-42");
}

#[test]
fn ctrl_tab_goes_along_the_strip_at_hand() {
    let me = &mut Person::at(Place::Here, |sb| {
        let (_, tree) = past::mission(sb, "api");
        for file in ["one.txt", "two.txt"] {
            sb.commit(&tree, file, &format!("Of {file}"), "Files");
        }
    });
    me.sizes(1600., 1000.);
    me.goes_to("api work");
    me.shows_the_panel();
    me.press_tab("Files");
    for file in ["one.txt", "two.txt"] {
        me.press_by("README.md", file);
        me.finds_written(&format!("Of {file}"));
        me.menu_of(&format!("Close {file}"));
        me.press("Keep open");
    }

    me.goes_to("Home");
    me.sees("Nothing needs you");
    me.holding(Modifiers::control(), |me| me.key("ctrl-tab"));
    me.sees("Nothing needs you");

    me.goes_to("api work");
    me.press_by("README.md", "two.txt");
    me.finds_written("Of two.txt");
    me.holding(Modifiers::control(), |me| {
        me.key("ctrl-tab");
        me.sees("Switch tab");
    });
    me.finds_written("Of one.txt");

    // Without Ctrl nothing is let go of: it waits for Enter.
    me.orders("Switch tab");
    me.sees("Switch tab");
    me.holding(Modifiers::shift(), |_| {});
    me.sees("Switch tab");
    me.key("escape");

    me.press("Terminal");
    me.types(&says_42("first"));
    me.key("enter");
    me.sees("first-42");
    me.press("New terminal");
    me.types(&says_42("second"));
    me.key("enter");
    me.sees("second-42");
    me.holding(Modifiers::control(), |me| me.key("ctrl-tab"));
    me.sees("first-42");
}

#[test]
fn opening_in_a_hidden_panel_brings_it_into_sight() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let mut t = common::mission::topic(sb, &["api"]);
        t.open_mr(
            sb,
            0,
            142,
            &[("lint", detached_forge_fake::Status::Success)],
        );
        common::write(&t.trees[0], [("notes.txt", "Mission notes\n")]);
        sb.commit(&t.repos[0], "saved.md", "Saved hello\n", "Saved");
        let mut dock: serde_json::Value =
            serde_json::from_str(include_str!("../fixtures/dock-0.5.0.json")).unwrap();
        let doc = serde_json::json!({"File": {"repo": t.repos[0], "path": "saved.md"}});
        let panel = serde_json::json!({"panel": {"doc": doc, "keep": true}});
        dock["center"]["children"][0]["children"] =
            serde_json::json!([{"panel_name": "doc", "children": [], "info": panel}]);
        dock["center"]["children"][0]["info"]["tabs"]["active_index"] = serde_json::json!(0);
        let ui = serde_json::json!({"dock.layout": dock});
        common::write(&sb.state.config_dir, [("ui.json", ui.to_string())]);
        of = Some(t);
    });
    let _topic = of.unwrap();
    me.sizes(1600., 1000.);
    me.press("Retry payments");
    me.sees("What should we work on");
    me.shows_the_panel();
    me.sees("Checks passed, ready to merge");
    me.press("!142");
    me.sees("Waits twice as long after each failure.");
    me.press_tab("Files");
    me.press("notes.txt");
    me.finds_written("Mission notes");

    // Back to a non-file panel doc uncovers the hidden panel.
    me.press("Hide the panel");
    me.sees("Show the panel");
    me.key(BACK);
    me.sees("Hide the panel");
    me.sees("Waits twice as long after each failure.");

    // Back from another page to a mission keeps its hidden panel hidden.
    me.press("Hide the panel");
    me.sees("Show the panel");
    me.goes_to("Home");
    me.key(BACK);
    me.sees("Show the panel");

    // The split chord uncovers the hidden panel and opens the lower half.
    let split = match cfg!(target_os = "macos") {
        true => "secondary-\\",
        false => "ctrl-shift-space down",
    };
    split.split(' ').for_each(|key| me.key(key));
    me.sees("Hide the panel");
    me.line("dock");

    // Opening a saved tab from History uncovers a hidden panel.
    me.goes_to("Home");
    me.press("New chat");
    me.sees("What should we work on");
    me.shows_the_panel();
    me.press("Hide the panel");
    me.sees("Show the panel");
    me.goes_to("History");
    me.press_by("Repository", "More");
    me.press("Chats without a mission");
    me.press("saved.md");
    me.sees("Hide the panel");
    me.sees("Saved hello");
}

#[test]
fn second_tool_under_this_one_is_grey_when_two_halves_exist() {
    let me = &mut Person::at(Place::Here, |sb| _ = past::mission(sb, "api"));
    me.sizes(1600., 1000.);
    me.goes_to("api work");
    me.shows_the_panel();
    me.press("Add a tool");
    me.press("Second tool under this one");
    me.line("dock");

    me.press_by("Mission", "This half");
    me.cannot_as("Second tool under this one", "there are two already");
    me.key("escape");
    me.sees_no("Second tool under this one");

    me.press_by("Mission", "Add a tool");
    me.cannot_as("Second tool under this one", "there are two already");
    me.key("escape");
    me.sees_no("Second tool under this one");

    me.menu_of("Mission");
    me.cannot_as("Second tool under this one", "there are two already");
    me.key("escape");
    me.sees_no("Second tool under this one");

    me.key("secondary-shift-w");
    me.comes_to("still two halves", |l| l.buttons("Add a tool") == 1);
    me.press("Add a tool");
    me.sees("Second tool under this one");
    let look = me.stands_still();
    let enabled = look.called("Second tool under this one");
    assert!(!enabled.is_empty() && enabled.iter().all(|e| e.disabled() != Some(true)));
}

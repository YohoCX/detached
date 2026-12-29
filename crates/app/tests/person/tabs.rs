//! The tabs of a mission: its tools, its files and its terminals.

use gpui_kit::{Pixels, Point, Role, point, px};

use crate::common;
use crate::files::BACK;
use crate::hand::{Look, Person, Place, everywhere, own};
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
    let focused_tab = |l: &Look, name: &str| {
        l.things.iter().any(|e| {
            e.role() == Some(Role::Tab) && e.label() == Some(name) && e.focused() == Some(true)
        })
    };
    let step_to_tab = |me: &mut Person, dir: &str, name: &str| {
        for _ in 0..40 {
            if focused_tab(&me.stands_still_for(50), name) {
                return;
            }
            me.key(dir);
        }
        panic!("tab {name:?} could not be focused by keyboard");
    };
    me.press_tab("Mission");
    me.sees("Tasks");
    step_to_tab(me, "tab", "Files");
    me.key("enter");
    me.sees_no("Tasks");
    me.comes_to("Files tab did not open on Enter", |l| {
        l.things.iter().any(|e| {
            e.role() == Some(Role::Tab) && e.label() == Some("Files") && e.selected() == Some(true)
        })
    });
    step_to_tab(me, "shift-tab", "Changes");
    me.key("space");
    me.sees("Uncommitted");
    step_to_tab(me, "shift-tab", "Changes");
    me.key("left");
    me.sees("Tasks");
    me.comes_to("Left did not move focus to Mission tab", |l| {
        focused_tab(l, "Mission")
    });
    me.key("right");
    me.sees("Uncommitted");
    me.press("Terminal");
    me.types(&says_42("trees"));
    me.key("enter");
    me.sees("trees-42");
    me.press("New terminal");
    me.press_item("web");
    me.sees_no("trees-42");
    me.press_tab("Mission");
    step_to_tab(me, "shift-tab", "trees");
    me.key("enter");
    me.sees("trees-42");
    me.press_tab("Mission");
    step_to_tab(me, "shift-tab", "trees");
    me.key("right");
    me.sees_no("trees-42");
    me.key("left");
    me.sees("trees-42");
    me.comes_to("Left did not keep focus on trees tab", |l| {
        focused_tab(l, "trees")
    });
}

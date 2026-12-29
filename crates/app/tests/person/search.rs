//! Finding files, words, branches, pages and commands.

use std::fs;

use detached_core::git::testutil::Sandbox;
use gpui_kit::Role;
use kernel::workspace::Workspace;

use crate::common;
use crate::common::mission::topic;
use crate::hand::{Look, Person, Place, everywhere};
use crate::past;
use crate::work::{begins_over, begins_to};

/// Two repositories with files alike, each with a branch of its own.
fn two(sb: &Sandbox) {
    for name in ["api", "web"] {
        let at = common::pushed(sb, name);
        sb.commit(&at, "Retry.rs", "fn retry() {}\n// later\n", "Retry");
        let notes = format!("Retry in {name}\nretry-7 and retry-42\n");
        sb.commit(&at, "notes.txt", &notes, "Note it");
        sb.git(&at, &["checkout", "-qb", &format!("{name}-next")]);
        sb.commit(&at, "next.txt", "only here\n", "Go on");
        sb.git(&at, &["checkout", "-q", "main"]);
    }
}

everywhere!(a_file_is_opened_by_a_part_of_its_name, |place| {
    let me = &mut Person::at(place, |sb| {
        two(sb);
        let web = sb.path("repos/web");
        std::fs::create_dir(web.join("sub")).unwrap();
        sb.commit(&web, "sub/leaf.txt", "first\nsecond\n", "Sub");
    });
    me.key("secondary-p");
    me.sees("No recent files");
    me.types("RETRY");
    me.comes_to("not in both", |l| l.buttons("Retry.rs") == 2);
    me.key("enter");
    me.finds_written("fn retry()");
    me.key("secondary-p");
    me.types("notes");
    me.comes_to("not in both", |l| l.buttons("notes.txt") > 1);
    // The same keys again leave one repository.
    me.key("secondary-p");
    me.comes_to("still in both", |l| {
        let found = l.things.iter().filter(|e| e.label() == Some("notes.txt"));
        found
            .filter(|e| e.role() == Some(Role::ListBoxOption))
            .count()
            == 1
    });
    me.key("enter");
    me.finds_written("Retry in");
    me.restarts();
    me.key("secondary-e");
    me.sees_over("notes.txt", "Retry.rs");
    me.types("ret");
    // The list stays while the app reads how the repositories stand.
    me.cx
        .update(|_, cx| Workspace::global(cx).update(cx, |_, cx| cx.notify()));
    me.key("enter");
    me.finds_written("fn retry()");
    me.goes_to("Repositories");
    me.press("api");
    me.press("Working tree");
    me.press_line("api-next");
    me.sees("next.txt");
    me.key("secondary-p");
    // A branch is looked into only when it is the one repository.
    me.key("secondary-p");
    me.types("next");
    me.press_line("next.txt");
    me.finds_written("only here");
    me.key("secondary-p");
    me.key("secondary-p");
    me.types("Retry.rs:2:5");
    me.comes_to("Retry.rs:2:5 not found", |l| {
        let found = l.things.iter().filter(|e| e.label() == Some("Retry.rs"));
        found
            .filter(|e| e.role() == Some(Role::ListBoxOption))
            .count()
            == 2
    });
    me.key("enter");
    me.finds_written("fn retry()");
    me.key("shift-end");
    me.key("secondary-c");
    me.has_copied("// later");
    me.key("secondary-p");
    me.types(r"sub\leaf.txt:2");
    me.press_line("sub/leaf.txt");
    me.finds_written("first");
    me.key("shift-end");
    me.key("secondary-c");
    me.has_copied("second");
    let full = format!("{}:2", me.sb.path("repos/web/notes.txt").display());
    me.key("secondary-p");
    me.types(&full);
    me.press_line("notes.txt");
    me.finds_written("Retry in web");
    me.key("shift-end");
    me.key("secondary-c");
    me.has_copied("retry-7 and retry-42");
});

everywhere!(everything_is_found_in_one_place, |place| {
    let me = &mut Person::at(place, |sb| {
        two(sb);
        let web = sb.path("repos/web");
        sb.git(&web, &["push", "-q", "origin", "web-next:topic"]);
        sb.git(&web, &["fetch", "-q"]);
    });
    me.taps_shift_twice();
    me.press_line("History");
    me.sees("Missions show up here once you start one.");
    me.taps_shift_twice();
    me.types("limits and");
    me.press_line("Limits and prices");
    me.sees("Workers and Councils");
    me.key("escape");
    for (words, branch) in [("next", "web-next"), ("topic", "origin/topic")] {
        me.taps_shift_twice();
        me.types(words);
        me.press_line(branch);
        me.sees(&format!(
            "Checked out {}",
            branch.trim_start_matches("origin/")
        ));
    }
    let web = me.sb.path("repos/web");
    let from = me.sb.git(&web, &["rev-parse", "--abbrev-ref", "topic@{u}"]);
    assert_eq!(from, "origin/topic");
    let api = me.sb.path("repos/api");
    assert_eq!(me.sb.git(&api, &["branch", "--show-current"]), "main");
});

#[test]
fn a_command_that_cannot_be_done_now_says_so() {
    let me = &mut Person::at(Place::Here, two);
    me.key("secondary-shift-p");
    me.comes_to("no commands", |l| l.buttons("Go to file") > 0);
    assert_eq!(me.stands_still().buttons("Go to line"), 0);
    me.types("Go to line");
    me.sees("Unavailable in this view");
    me.key("enter");
    me.finds_written("Go to line");
    me.key("secondary-a");
    me.types("Search everywhere");
    me.key("enter");
    // The words were for the command.
    me.press_line("History");
    me.sees("Missions show up here once you start one.");
}

everywhere!(words_are_found_in_all_files, |place| {
    let me = &mut Person::at(place, two);
    me.key("secondary-shift-f");
    me.types("retry");
    me.sees("6 matches in 4 files");
    me.press("Cc");
    me.sees("4 matches in 4 files");
    me.press("Cc");
    me.key("secondary-a");
    me.types("retr");
    me.sees("6 matches in 4 files");
    me.press("W");
    me.sees("No matches");
    me.press("W");
    me.press(".*");
    me.key("secondary-a");
    me.types("(");
    me.sees("unclosed group");
    me.key("secondary-a");
    me.types("retry-\\d+");
    me.sees("2 matches in 2 files");
    me.key("down");
    me.key("enter");
    me.finds_written("Retry in web");
    me.key("secondary-shift-f");
    me.finds_written("retry-\\d+");
    me.types("later");
    me.sees("2 matches in 2 files");
});

everywhere!(a_mission_is_switched_to_by_its_name_or_its_chat, |place| {
    let me = &mut begins_to(place, "Mend it\nfake: say Mended", "{}");
    me.sees("Mended");
    me.goes_to("Home");
    me.key("secondary-k");
    me.types("mend");
    me.sees("Mend it · Lead");
    me.key("enter");
    me.sees("Mended");
    me.key("secondary-k");
    me.key("escape");
    me.types("more");
    me.finds_written("more");
});

#[test]
fn a_file_of_a_repository_inside_is_not_offered_again() {
    let me = &mut Person::at(Place::Here, |sb| {
        let api = common::pushed(sb, "api");
        std::fs::create_dir(api.join("inside")).unwrap();
        sb.commit(&api, "inside/plan.txt", "The plan", "Plan");
    });
    me.key("secondary-p");
    me.types("plan");
    me.press_line("plan.txt");
    me.finds_written("The plan");
    me.key("secondary-e");
    me.points_at("inside/plan.txt");
    let inside = me.sb.path("repos/api/inside");
    me.sb.git(&inside, &["init", "-q"]);
    me.key("enter");
    me.sees("The file is not in this mission.");
    me.key("secondary-e");
    me.sees("No recent files");
}

#[test]
fn what_git_can_do_stands_in_a_list_of_its_own() {
    let me = &mut Person::at(Place::Here, two);
    me.key("secondary-shift-g");
    me.sees("Sync");
    me.sees("Update project (pull)");
    // To the next group, whose first command asks where.
    me.key("tab");
    me.key("enter");
    me.press_line("web");
    me.sees("web-next");
}

everywhere!(what_opens_late_leaves_the_keyboard_to_the_search, |place| {
    let me = &mut Person::at(place, |sb| _ = past::mission(sb, "api"));
    me.press("api work");
    me.key("secondary-k");
    me.types("ap");
    me.sees("What should we work on in api work?");
    me.types("i");
    me.finds_written("api");
    me.key("escape");
    me.key("secondary-n");
    me.types("Mend it\nfake: say Done");
    me.key("enter");
    me.key("secondary-k");
    me.types("me");
    me.sees("Done");
    me.types("nd");
    me.finds_written("mend");
});

everywhere!(
    a_terminal_of_another_mission_stays_in_the_switcher_when_typed,
    |place| {
        let me = &mut Person::at(place, |sb| {
            past::mission(sb, "api");
            past::mission(sb, "web");
        });
        me.goes_to("api work");
        me.press("Terminal");
        me.types(&crate::terminals::says_42("srv"));
        me.key("enter");
        me.sees("srv-42");
        me.press("Search or run a command");
        me.types("Rename terminal tab");
        me.key("enter");
        me.types("deploy");
        me.key("enter");
        me.press_tab("deploy");
        me.goes_to("web work");
        me.sees_no("srv-42");
        me.key("secondary-k");
        me.sees("deploy");
        me.types("deploy");
        me.press_line("deploy");
        me.sees("srv-42");
        me.press_field("Message");
        me.key("secondary-k");
        me.types("deploy");
        me.press_line("deploy");
    }
);

#[test]
fn search_everywhere_finds_a_setting_when_another_page_title_matches() {
    let me = &mut Person::at(Place::Here, two);
    for (query, page, on_page) in [
        ("log", "Updates", "Command line"),
        ("agent", "New missions", "Second opinion"),
    ] {
        me.taps_shift_twice();
        me.types(query);
        me.press_line(page);
        me.sees(on_page);
        me.key("escape");
    }
}

everywhere!(a_chat_is_found_by_its_words_after_a_restart, |place| {
    let me = &mut begins_over(place, "Mend it\nfake: say First answer", "{}", |sb, _| {
        _ = past::mission(sb, "docs")
    });
    me.hears("First answer");
    me.stands_still();
    me.says("Check the quokka\nfake: say Xylophone");
    me.hears("Xylophone");
    me.stands_still();
    me.says("Wrap up\nfake: say All done");
    me.hears("All done");
    me.stands_still();
    me.goes_to("docs work");
    me.sees_no("Xylophone");
    me.sees_no("quokka");
    if place == Place::OtherMachine {
        me.starts_anew_there();
    }
    me.restarts();
    me.sees_no("Xylophone");
    me.key("secondary-k");
    me.types("quokka");
    me.comes_to("found by what was asked", |look| {
        look.things.iter().any(|e| {
            e.visible() && e.role() == Some(Role::ListBoxOption) && e.label() == Some("Mend it")
        })
    });
    me.key("secondary-a");
    me.types("xylophone");
    me.press_line("Mend it");
    me.hears("Xylophone");
    if place == Place::OtherMachine {
        me.is_older_there(Some(1));
        me.goes_to("docs work");
        me.key("secondary-k");
        me.types("xylophone");
        me.press_line("Mend it");
        me.hears("Xylophone");
        me.sees_no("Detached on that machine is older");
    }
});

#[test]
fn late_rows_keep_the_picked_item_under_enter() {
    let first = "First\nfake: say First ready; wait gate; ask";
    let me = &mut begins_over(Place::Here, first, "{}", |sb, _| common::step_by_step(sb));
    me.hears("First ready");
    me.key("secondary-n");
    me.types("Second\nfake: say Second ready");
    me.key("enter");
    me.hears("Second ready");
    me.goes_to("Home");
    me.key("secondary-k");
    me.sees("Missions");
    let lit = |look: &Look| {
        let mut rows = look.things.iter();
        rows.any(|e| {
            e.role() == Some(Role::ListBoxOption)
                && e.label() == Some("Second")
                && e.selected() == Some(true)
        })
    };
    for _ in 0..20 {
        me.key("down");
        if lit(&me.stands_still_for(50)) {
            break;
        }
    }
    me.comes_to("the arrows do not come to it", lit);
    fs::write(me.sb.path("claude/gate"), "").unwrap();
    me.sees("Permission requested");
    me.stands_still();
    me.comes_to("another row is lit", lit);
    me.key("enter");
    me.sees("Second ready");
}

#[test]
fn stale_results_do_not_open_on_a_new_query() {
    let me = &mut Person::at(Place::Here, two);
    me.key("secondary-shift-f");
    me.types("retry");
    me.sees("6 matches in 4 files");
    me.key("secondary-a");
    me.types("later");
    me.key("enter");
    me.sees("2 matches in 2 files");
    me.key("escape");
    me.sees_no("Retry.rs");

    me.taps_shift_twice();
    me.types("retry");
    me.sees("Retry.rs");
    me.key("secondary-a");
    me.types("no-such-file");
    me.key("enter");
    me.finds_written("no-such-file");
}

everywhere!(the_picker_says_what_is_searched_in_a_mission, |place| {
    let me = &mut Person::at(place, |sb| {
        let t = topic(sb, &["api", "web"]);
        sb.commit(&t.trees[0], "alpha.txt", "needle-alpha\n", "Alpha");
        sb.commit(&t.trees[1], "beta.txt", "needle-beta\n", "Beta");
        let docs = common::pushed(sb, "docs");
        sb.commit(&docs, "gamma.txt", "needle-gamma\n", "Gamma");
    });
    me.press("Retry payments");
    me.key("secondary-p");
    me.sees("Mission repos");
    me.types("beta");
    me.sees("beta.txt");
    me.key("secondary-p");
    me.sees("Nothing found");
    me.key("secondary-p");
    me.press("Mission repos");
    me.press_item("Mission repos");
    me.sees("beta.txt");
    me.press("Mission repos");
    me.press("All repos");
    me.key("secondary-a");
    me.types("gamma");
    me.sees("gamma.txt");
    me.key("escape");
    me.key("secondary-shift-f");
    me.types("needle-");
    me.sees("3 matches in 3 files");
    me.press("All repos");
    me.press("Mission repos");
    me.sees("2 matches in 2 files");
});

#[test]
fn opening_one_search_closes_the_other() {
    let me = &mut Person::at(Place::Here, two);
    me.key("secondary-shift-f");
    me.sees("Find in files");
    me.key("secondary-p");
    me.sees("Go to file");
    let look = me.stands_still();
    assert!(
        !look.says("Find in files"),
        "Find in files stayed open over Go to file{}",
        look.describe()
    );
    me.types("notes");
    me.finds_written("notes");
    me.key("escape");
    me.sees_no("Go to file");

    me.key("secondary-p");
    me.sees("Go to file");
    me.key("secondary-shift-f");
    me.sees("Find in files");
    let look = me.stands_still();
    assert!(
        !look.says("Go to file"),
        "Go to file stayed open under Find in files{}",
        look.describe()
    );
    me.types("retry");
    me.sees("6 matches in 4 files");
    me.key("escape");
    me.sees_no("Find in files");
    let look = me.stands_still();
    assert!(
        !look.says("Go to file"),
        "Go to file remained after closing Find in files{}",
        look.describe()
    );
}

#[test]
fn a_long_repo_menu_keeps_its_keys_in_palette_and_find() {
    let me = &mut Person::at(Place::Here, |sb| {
        for n in 1..=12 {
            common::repo(sb, &format!("item-{n:02}"));
        }
        for (name, line) in [("zebra-one", "needle-one\n"), ("zebra-two", "needle-two\n")] {
            let at = common::repo(sb, name);
            sb.commit(&at, "needle.txt", line, "Needle");
        }
    });
    let needle_rows = |l: &Look| {
        l.things
            .iter()
            .filter(|e| e.role() == Some(Role::ListBoxOption) && e.label() == Some("needle.txt"))
            .count()
    };
    let menu_has = |l: &Look, name: &str| {
        l.things.iter().any(|e| {
            e.visible()
                && matches!(e.role(), Some(Role::MenuItem | Role::MenuItemCheckBox))
                && e.label() == Some(name)
        })
    };

    me.key("secondary-p");
    me.types("needle");
    me.comes_to("two needle files", |l| needle_rows(l) == 2);
    me.press("All repos");
    me.comes_to("repo menu opened", |l| menu_has(l, "item-01"));
    me.key("escape");
    me.sees("Go to file");
    me.comes_to("repo menu closed", |l| !menu_has(l, "item-01"));
    me.press("All repos");
    me.comes_to("repo menu opened again", |l| menu_has(l, "item-01"));
    me.types("zebra");
    me.comes_to("repo menu filtered", |l| {
        !menu_has(l, "item-01") && menu_has(l, "zebra-one")
    });
    me.key("down");
    me.key("enter");
    me.comes_to("repo button switched to zebra-two", |l| {
        l.buttons("zebra-two") == 1
    });
    me.sees("Go to file");
    me.comes_to("one needle file", |l| needle_rows(l) == 1);
    me.key("escape");
    me.sees_no("Go to file");

    me.key("secondary-shift-f");
    me.types("needle-");
    me.sees("1 match in 1 file");
    me.sees("needle-two");
    me.press("zebra-two");
    me.comes_to("find repo menu opened", |l| menu_has(l, "item-01"));
    me.key("escape");
    me.sees("Find in files");
    me.comes_to("find repo menu closed", |l| !menu_has(l, "item-01"));
    me.press("zebra-two");
    me.comes_to("find repo menu opened again", |l| menu_has(l, "item-01"));
    me.types("zebra");
    me.comes_to("find repo menu filtered", |l| {
        !menu_has(l, "item-01") && menu_has(l, "zebra-one")
    });
    me.key("down");
    me.key("up");
    me.key("enter");
    me.comes_to("repo button switched to zebra-one", |l| {
        l.buttons("zebra-one") == 1
    });
    me.sees("Find in files");
    me.sees("1 match in 1 file");
    me.sees("needle-one");
    me.sees_no("needle-two");
    me.key("escape");
    me.sees_no("Find in files");
}

#[test]
fn loading_and_failed_searches_never_claim_empty_or_offer_new_mission() {
    let me = &mut Person::at(Place::Here, two);
    me.key("secondary-shift-f");
    me.types("zzzz-none");
    let look = Look::of(&mut me.cx);
    assert!(
        !look.says("No matches"),
        "Find showed No matches during debounce{}",
        look.describe()
    );
    me.sees("No matches");
    me.press(".*");
    me.key("secondary-a");
    me.types("(");
    me.sees("unclosed group");
    assert_eq!(me.stands_still().times("No matches"), 0);
    me.key("escape");

    // Seed one recent file so `nav::recent` checks it asynchronously on the blocking pool.
    me.key("secondary-p");
    me.types("Retry.rs");
    me.comes_to("Retry.rs did not show", |l| l.buttons("Retry.rs") > 0);
    me.key("enter");
    me.finds_written("fn retry()");
    let held = me.has_no_free_thread();
    me.key("secondary-p");
    me.sees("Loading…");
    assert_eq!(me.stands_still().times("No recent files"), 0);
    me.types("zzzz-none");
    me.sees("Searching…");
    assert_eq!(me.stands_still().times("Nothing found"), 0);
    drop(held);
    me.sees("Nothing found");
    me.key("escape");

    let me = &mut Person::at(Place::OtherMachine, two);
    me.loses_the_line();
    me.key("secondary-k");
    me.types("!123");
    me.sees_no("Looking up the merge request…");
    let look = me.stands_still();
    assert_eq!(look.times("New mission"), 0, "{}", look.describe());
}

#[test]
fn search_find_and_places_close_settings_when_navigating() {
    let me = &mut Person::at(Place::Here, |sb| {
        let (_, tree) = past::mission(sb, "api");
        sb.commit(&tree, "Retry.rs", "fn retry() {}\n", "Retry");
        sb.commit(&tree, "notes.txt", "retry-7\n", "Note");
        let other = detached_core::api::save_workspace(&sb.state, "Other".into(), None).unwrap();
        let dir = sb.path("other");
        fs::create_dir(&dir).unwrap();
        detached_core::api::add_folder(&sb.state, Some(other), dir.display().to_string()).unwrap();
    });

    me.opens_settings("General", "Appearance");
    me.sees("Change the text size");
    me.taps_shift_twice();
    me.types("Alerts");
    me.press_line("Alerts");
    me.sees("Never");

    me.taps_shift_twice();
    me.types("Machines");
    me.press_line("Machines");
    me.sees("Connect a machine");
    me.sees_no("Never");

    me.opens_settings("General", "Appearance");
    me.sees("Change the text size");
    me.taps_shift_twice();
    me.types("api work");
    me.press_line("api work");
    me.sees("What should we work on in api work?");
    me.sees_no("Change the text size");

    me.opens_settings("General", "Appearance");
    me.sees("Change the text size");
    // Away from the Mac the list of settings goes up by Ctrl+P.
    match cfg!(target_os = "macos") {
        true => me.key("secondary-p"),
        false => me.taps_shift_twice(),
    }
    me.types("Retry.rs");
    me.press_line("Retry.rs");
    me.finds_written("fn retry()");
    me.sees_no("Change the text size");

    me.opens_settings("General", "Appearance");
    me.sees("Change the text size");
    me.key("secondary-shift-f");
    me.types("retry-7");
    me.sees("1 match in 1 file");
    me.key("enter");
    me.finds_written("retry-7");
    me.sees_no("Change the text size");

    me.opens_settings("General", "Appearance");
    me.sees("Change the text size");
    me.key("secondary-o");
    me.press_line("Other");
    me.sees_no("Change the text size");
    common::wait_until(&mut me.cx, |cx| {
        cx.read(|cx| Workspace::get(cx).name(cx) == Some("Other"))
    });
}

everywhere!(
    a_failed_repo_reports_its_branches_while_other_repos_show,
    |place| {
        let me = &mut Person::at(place, two);
        let config = me.sb.path("repos/web/.git/config");
        let saved = fs::read(&config).unwrap();
        fs::write(&config, "[broken\n").unwrap();

        me.taps_shift_twice();
        me.types("api-next");
        me.sees("api-next");
        me.sees("Branches of web could not be read");
        me.key("secondary-a");
        me.types("web-next");
        me.sees("Branches of web could not be read");
        assert!(me.stands_still().called("web-next").is_empty());
        me.key("escape");

        fs::write(&config, saved).unwrap();
        me.taps_shift_twice();
        me.types("web-next");
        me.sees("web-next");
        me.sees_no("Branches of web could not be read");
    }
);

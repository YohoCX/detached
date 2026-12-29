//! Finding files, words, branches, pages and commands.

use detached_core::git::testutil::Sandbox;
use gpui_kit::Role;
use kernel::workspace::Workspace;

use crate::common;
use crate::hand::{Person, Place, everywhere};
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
    let me = &mut Person::at(place, two);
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

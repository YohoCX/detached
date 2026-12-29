//! Finding files, words, branches, pages and commands.

use std::env::consts::EXE_SUFFIX;
use std::fs;

use detached_core::git::testutil::Sandbox;
use detached_core::plugins::{self, Scope as PluginScope};
use detached_core::testutil::fake_mcp;
use gpui_kit::Role;
use kernel::workspace::Workspace;

use crate::common;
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

#[test]
fn late_rows_keep_the_picked_item_under_enter() {
    let first = "First\nfake: say First ready; wait gate1; ask; wait gate2; ask";
    let me = &mut begins_over(Place::Here, first, "{}", |sb, _| common::step_by_step(sb));
    me.hears("First ready");
    me.key("secondary-n");
    me.types("Second\nfake: say Second ready");
    me.key("enter");
    me.hears("Second ready");
    me.goes_to("Home");
    let lit = |look: &Look, name: &str| {
        look.things.iter().any(|e| {
            e.role() == Some(Role::ListBoxOption)
                && e.label() == Some(name)
                && e.selected() == Some(true)
        })
    };
    let top_lit = |look: &Look| {
        look.things
            .iter()
            .filter(|e| e.role() == Some(Role::ListBoxOption) && e.visible())
            .min_by(|a, b| a.bounds().top().partial_cmp(&b.bounds().top()).unwrap())
            .and_then(|e| e.selected())
            == Some(true)
    };
    let ask_in_palette = |me: &mut Person| {
        me.comes_to("the ask did not enter the palette", |look| {
            look.things.iter().any(|e| {
                e.role() == Some(Role::ListBoxOption)
                    && e.label()
                        .is_some_and(|l| l.contains("Permission requested"))
            })
        });
    };
    me.key("secondary-k");
    me.sees("Missions");
    std::fs::write(me.sb.path("claude/gate1"), "").unwrap();
    ask_in_palette(me);
    assert!(top_lit(&me.stands_still()));
    me.key("escape");
    me.press("Allow once");
    me.sees("Nothing needs you");
    me.key("secondary-k");
    me.sees("Second");
    let mut moved = false;
    for _ in 0..20 {
        me.key("down");
        if lit(&me.stands_still_for(50), "Second") {
            moved = true;
            break;
        }
    }
    assert!(moved, "arrows never reached Second");
    std::fs::write(me.sb.path("claude/gate2"), "").unwrap();
    ask_in_palette(me);
    assert!(
        lit(&me.stands_still(), "Second"),
        "late rows shifted selection off Second"
    );
    me.key("enter");
    me.sees("Second ready");
}

#[test]
fn stale_results_do_not_open_on_a_new_query() {
    let me = &mut Person::at(Place::Here, |sb| {
        two(sb);
        let bin = sb.path("bin");
        fs::create_dir(&bin).unwrap();
        fs::copy(fake_mcp(), bin.join(format!("fake-mcp{EXE_SUFFIX}"))).unwrap();
        let mut env = sb.state.env.write().unwrap();
        let paths = std::env::split_paths(&env.path).collect::<Vec<_>>();
        env.path = std::env::join_paths(std::iter::once(bin).chain(paths))
            .unwrap()
            .into_string()
            .unwrap();
        drop(env);
        let dir = sb.path("wiki");
        fs::create_dir_all(&dir).unwrap();
        let toml = "detached = 2\nid = \"wiki\"\nname = \"Wiki\"\n\n[docs]\nrun = [\"fake-mcp\"]\n";
        fs::write(dir.join("plugin.toml"), toml).unwrap();
        let p = plugins::install(&sb.state, &dir, &PluginScope::Global).unwrap();
        plugins::accept(&sb.state, &p).unwrap();
        plugins::set_on(&sb.state, &p, true).unwrap();
    });

    // Find in Files: Enter during debounce starts the new search instead of opening old rows.
    me.key("secondary-shift-f");
    me.types("retry");
    me.sees("6 matches in 4 files");
    me.key("secondary-a");
    me.types("later");
    me.key("enter");
    me.sees("2 matches in 2 files");
    me.key("escape");
    me.sees_no("Retry.rs");

    // Search Everywhere: old external doc hits clear immediately on a new query.
    me.taps_shift_twice();
    me.types("rate limit");
    me.sees("API Rate Limits");
    me.key("secondary-a");
    me.types("no-such-doc-xyz");
    me.key("enter");
    me.finds_written("no-such-doc-xyz");
    me.sees_no("Max 100 requests");
}

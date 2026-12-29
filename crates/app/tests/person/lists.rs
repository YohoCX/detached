//! What stands over the page for a moment: lists, a look at a commit, the keys and the workspaces.

use detached_core::api;
use detached_forge_fake::Status;

use crate::common::{self, mission::topic};
use crate::hand::{Person, Place, everywhere};
use crate::work::begins_to;

#[test]
fn a_list_over_a_mission_gives_the_keyboard_back() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let mut topic = topic(sb, &["api", "web"]);
        topic.open_mr(sb, 0, 142, &[("lint", Status::Success)]);
        of = Some(topic);
    });
    me.goes_to("Retry payments");
    me.press_field("Message");
    me.types("Half");
    for name in ["Issues", "Pipelines", "Ports", "Docs", "Processes", "Usage"] {
        me.orders(name);
        me.sees("Open as a page");
        me.key("escape");
        me.sees_no("Open as a page");
    }
    me.types(" a thought");
    me.finds_written("Half a thought");
    me.orders("Merge requests");
    me.sees("api · !142");
    me.types("zzz");
    me.sees("No merge requests match");
    // The first Esc clears the words, the next one closes the list.
    me.key("escape");
    me.sees("api · !142");
    me.types("pay");
    // A sheet stands in its place and gives it back.
    me.key("secondary-/");
    me.sees_no("Open as a page");
    me.key("escape");
    me.finds_written("pay");
    me.press("Open as a page");
    me.sees("api · !142");
    me.finds_written("pay");
    me.sees_no("Half a thought");
    me.goes_to("Retry payments");
    me.orders("Pipelines");
    me.sees("Current branch");
    me.key("enter");
    me.sees("lint");
    me.key("j");
    let backs: [fn(&mut Person); 2] = [|me| me.key("left"), |me| me.press("Back")];
    for back in backs {
        me.key("enter");
        me.sees("group/api #14200");
        back(me);
        me.sees("Current branch");
    }
    // Another mission puts it away.
    me.goes_to("Home");
    me.goes_to("Retry payments");
    me.sees_no("Current branch");
}

#[test]
fn a_commit_is_looked_through_without_opening_it() {
    let me = &mut Person::at(Place::Here, |sb| {
        let api = common::repo(sb, "api");
        for file in ["code.rs", "gone.rs"] {
            sb.commit(&api, file, "fn old() {}\n", "Before");
        }
        let now = [
            ("code.rs", "fn new() {}\n"),
            ("guide.md", "# Guide\n\nRead it.\n"),
        ];
        common::write(&api, now);
        std::fs::remove_file(api.join("gone.rs")).unwrap();
        sb.git(&api, &["add", "-A"]);
        sb.git(&api, &["commit", "-qm", "After"]);
    });
    me.sizes(1400., 900.);
    me.orders("Log");
    me.press("After");
    me.key("space");
    me.sees("1 / 4");
    me.sees("fn new() {}");
    me.key("right");
    me.sees("2 / 4");
    me.key("space");
    me.sees_no("2 / 4");
    me.press("After");
    me.press("code.rs");
    me.key("space");
    me.sees("api / code.rs");
    me.press("Full file");
    me.press("Show diff");
    me.key("j");
    me.sees("api / gone.rs");
    assert_eq!(me.stands_still().buttons("Full file"), 0);
    me.key("ctrl-n");
    me.sees("api / guide.md");
    me.press("Full file");
    me.sees("Read it.");
    me.key("k");
    me.key("left");
    me.key("enter");
    me.sees("Close code.rs");
}

#[test]
fn the_keys_are_found_by_name_and_by_key() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    me.goes_to("Machines");
    me.key("?");
    me.types("history");
    me.key("enter");
    me.sees("Missions show up here once you start one.");
    me.key("secondary-/");
    me.types(if cfg!(target_os = "macos") {
        "⌘9"
    } else {
        "Ctrl+9"
    });
    me.key("enter");
    me.sees("1 commit");
    me.key("secondary-/");
    me.key("ctrl-p");
    me.key("enter");
    me.sees("Click a row to record its keys");
}

#[test]
fn the_list_of_workspaces_says_what_works_and_what_is_away() {
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        common::pushed(sb, "api");
        api::save_workspace(&sb.state, "Open source".into(), None).unwrap();
    });
    me.key("secondary-n");
    me.types("Look around\nfake: hang");
    me.key("enter");
    me.sees("Thinking");
    me.key("secondary-o");
    me.sees("1 at work");
    me.types("Open");
    me.key("alt-enter");
    me.press("Rename…");
    me.key("secondary-a");
    me.types("Shared");
    me.key("enter");
    me.sees_no("Open source");
    me.key("secondary-o");
    me.sees("Shared");
    me.key("escape");
    me.loses_the_line();
    me.waits(60);
    me.sees("Home is unreachable");
    me.key("secondary-o");
    me.sees_no("Shared");
    me.press_line("Home");
    me.sees("Shared");
    me.press_line("Home");
    me.sees_no("Shared");
    me.press("More for Home");
    me.press("Rename…");
    me.key("secondary-a");
    me.types("Lab");
    me.key("enter");
    me.sees("Lab is unreachable");
}

everywhere!(a_mission_keeps_the_name_one_typed_and_left, |place| {
    let me = &mut begins_to(place, "Retry payments\nfake: say Payments wait", "{}");
    me.sees("Payments wait");
    me.comes_back();
    me.menu_of("Retry payments");
    me.press("Rename");
    me.types("Pay again");
    me.goes_to("Home");
    me.sees("Pay again");
    me.sees_no("Retry payments");
    me.menu_of("Pay again");
    me.press("Rename");
    me.key("secondary-a");
    me.key("backspace");
    me.key("enter");
    me.sees("Pay again");
});

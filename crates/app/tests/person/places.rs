//! Where to work next: the workspaces and missions of this computer and of the others.

use detached_core::api;

use crate::common;
use crate::hand::{Person, Place};
use crate::machines::comes_home;

/// At this computer, whose other machine has a workspace called Bank with a mission.
fn at_home() -> Person {
    let mut me = Person::at(Place::OtherMachine, |sb| {
        common::pushed(sb, "api");
        let folder = sb.path("bank");
        std::fs::create_dir(&folder).unwrap();
        std::fs::rename(common::pushed(sb, "rates"), folder.join("rates")).unwrap();
        let ws = api::save_workspace(&sb.state, "Bank".into(), None).unwrap();
        api::add_folder(&sb.state, Some(ws), folder.display().to_string()).unwrap();
    });
    me.key("secondary-o");
    me.press_line("Bank");
    me.stands_still();
    me.key("secondary-n");
    me.types("Round prices\nfake: say Rounded");
    me.key("enter");
    me.hears("Rounded");
    comes_home(&mut me);
    me
}

#[test]
fn places_of_other_machines_are_found_and_opened_by_keys() {
    let me = &mut at_home();
    me.key("secondary-o");
    me.types("Home");
    me.stands_still();
    me.key("down");
    me.key("down");
    me.key("enter");
    me.sees("Bank");
    me.sees("Round prices");
    comes_home(me);
    me.key("secondary-o");
    me.types("Round");
    me.press_line("Round prices");
    me.hears("Rounded");
    comes_home(me);
    me.key("secondary-o");
    me.types("Bank");
    me.stands_still();
    me.key("right");
    me.press_line("Rename…");
    me.key("secondary-a");
    me.types("Savings");
    me.key("enter");
    me.stands_still();
    me.key("escape");
    me.key("secondary-o");
    me.types("Savings");
    me.stands_still();
    me.key("right");
    me.press_line("New mission…");
    me.types("Close the year\nfake: say Closed");
    me.key("enter");
    me.hears("Closed");
    me.over_there(|me| {
        me.key("secondary-o");
        me.press_line("Savings");
        me.goes_to("Close the year");
        me.hears("Closed");
        me.key("secondary-o");
        me.press("More for Savings");
        me.press("Delete…");
        me.press("Delete");
    });
    comes_home(me);
    me.key("secondary-o");
    me.sees("Home");
    me.sees_no("Savings");
    me.press_line("Connect a machine…");
    me.sees("What do you want to connect?");
}

#[test]
fn a_workspace_of_a_machine_that_is_away_opens_once_it_answers() {
    let me = &mut at_home();
    me.loses_the_line();
    me.waits(60);
    me.key("secondary-o");
    me.press("More for Home");
    me.sees("Read the chats kept here");
    me.press("Rename…");
    me.key("secondary-a");
    me.types("Attic");
    me.key("enter");
    me.key("escape");
    me.key("secondary-o");
    me.sees_no("Bank");
    me.press_line("Attic");
    me.press_line("Bank");
    me.sees("Connecting to Attic…");
    me.waits(60);
    me.sees("Couldn't connect to Attic.");
    me.has_the_line_again();
    me.sees("Online");
    me.sees("Other devices cannot connect to it");
    me.loses_the_line();
    me.waits(60);
    me.key("secondary-o");
    me.press_line("Attic");
    me.press_line("Bank");
    me.sees("Connecting to Attic…");
    me.has_the_line_again();
    me.press("Round prices");
    me.hears("Rounded");
}

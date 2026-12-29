//! Two computers meet: a code from one, the same words on both, a yes on each side.

use detached_app::util::LOCAL_NAME;

use crate::common;
use crate::hand::Person;

/// Copies a new code of the machine beside.
fn code(me: &mut Person) -> String {
    let mut code = None;
    me.over_there(|me| {
        me.goes_to("Machines");
        me.press("Connect a machine");
        me.press("Let one connect to this computer");
        me.press("Copy the code");
        code = me.cx.read_from_clipboard().and_then(|c| c.text());
    });
    code.unwrap()
}

/// Gives `code` to this computer, which calls itself Laptop.
fn gives(me: &mut Person, code: &str) {
    me.goes_to("Machines");
    me.press("Connect a machine");
    me.press("A computer with Detached open");
    types(me, code);
}

fn types(me: &mut Person, code: &str) {
    me.key("secondary-a");
    me.types(code);
    me.press_field("Name");
    me.key("secondary-a");
    me.types("Laptop");
    me.press("Continue");
}

/// A new computer and one with a repository, which lets others in.
fn beside() -> Person {
    let mut me = Person::by_a_new_computer(|sb| _ = common::pushed(sb, "api"));
    me.over_there(|me| {
        me.goes_to("Machines");
        me.press("Connect a machine");
        me.press("Let one connect to this computer");
        me.sees("Other computers cannot connect to it now");
        me.press("Let them in");
        me.press("Copy the code");
        me.key("escape");
    });
    me
}

/// Both compare the words and say yes.
fn agree(me: &mut Person) {
    me.sees("Compare the words");
    me.over_there(|me| {
        me.sees("Laptop wants in");
        me.press("Same words");
        me.sees("Waiting for the same answer on Laptop");
    });
    me.press("Same words");
    me.press("Done");
}

fn restarts(me: &mut Person) {
    me.restarts();
    me.cx
        .update(|_, cx| detached_app::remote::install(false, cx));
}

/// The machine beside lets others in, or drops those who are connected.
fn lets_in(me: &mut Person, on: bool) {
    me.over_there(|me| {
        me.key("secondary-,");
        me.press("Connections");
        me.press("Network");
        me.press("Let other computers in");
        if !on {
            me.press("Turn off");
        }
        me.sees(if on { "On. " } else { "Off. " });
        me.key("escape");
    });
}

#[test]
fn two_computers_meet_by_a_code_and_the_same_words() {
    let me = &mut beside();
    let first = code(me);
    gives(me, "not a code");
    me.sees("This is not a code of Detached");
    me.goes_into("Code");
    types(me, &first);
    agree(me);
    me.over_there(|me| {
        me.sees("New device paired: Laptop");
        me.press("Revoke");
        me.sees("Nobody else connects to it yet");
    });
    me.sees("It has shut this computer out");
    let second = code(me);
    me.press("Connect again");
    me.press("A computer with Detached open");
    types(me, &second);
    agree(me);
    me.press("Open");
    me.goes_to("Repositories");
    me.sees("api");
    me.goes_to("Machines");
    me.press("Disconnect…");
    me.press("Disconnect");
    me.sees_no("Disconnect…");
    // It is known there, so a new code is enough.
    let again = code(me);
    gives(me, &again);
    me.press("Done");
    me.sees("Direct, ");
}

#[test]
fn a_computer_comes_back_until_it_is_shut_out() {
    let me = &mut beside();
    let first = code(me);
    gives(me, &first);
    agree(me);
    restarts(me);
    me.goes_to("Machines");
    me.sees("Direct, ");
    me.press("Open");
    me.key("secondary-,");
    me.press("Connections");
    me.press("Network");
    me.sees("Network of ");
    me.press("Let other computers in");
    me.press("Keep");
    me.press("Let other computers in");
    me.press("Turn off");
    me.key("escape");
    me.sees(" lets no other computers in");
    lets_in(me, true);
    me.sees("api");
    me.goes_to("Machines");
    me.press("Shut out…");
    me.press("Shut out");
    me.over_there(|me| me.sees("Nobody else connects to it yet"));
    me.sees("Access was taken away");
    me.press(&LOCAL_NAME.replace("This", "Work on this"));
    me.goes_to("Machines");
    me.sees("It has shut this computer out");
    me.press("Disconnect…");
    me.press("Disconnect");
    me.sees_no("It has shut this computer out");
    restarts(me);
    me.goes_to("Machines");
    me.sees("Other devices cannot connect to it");
    me.sees_no("Disconnect…");
}

#[test]
fn a_code_connects_nobody_when_the_words_differ_or_its_time_is_over() {
    let me = &mut beside();
    let first = code(me);
    gives(me, &first);
    me.sizes(720., 480.);
    me.press("They differ");
    me.sees("The words differ");
    me.over_there(|me| {
        me.sees("Nothing was connected");
        me.key("escape");
    });
    me.press("Another code");
    let second = code(me);
    me.types(&second);
    me.press("Continue");
    me.sees("Compare the words");
    me.over_there(|me| me.press("They differ"));
    me.sees("They said no");
    me.press("Another code");
    let third = code(me);
    me.types(&third);
    me.press("Continue");
    me.sees("Compare the words");
    me.key("escape");
    me.over_there(|me| {
        me.sees("Nothing was connected");
        me.key("escape");
    });
    let old = code(me);
    me.waits(301);
    me.over_there(|me| {
        me.sees("This one is over");
        me.press("New code");
        me.sees("The code works for 5 more minutes");
    });
    // What was typed is still there, to be typed over.
    me.press("Connect a machine");
    me.types(&old);
    me.press("Continue");
    me.sees("The code is over");
}

#[test]
fn history_keeps_the_missions_of_a_machine_that_is_off() {
    let me = &mut beside();
    me.over_there(|me| {
        me.key("secondary-n");
        me.types("Round prices\nfake: say Rounded");
        me.key("enter");
        me.hears("Rounded");
    });
    let first = code(me);
    gives(me, &first);
    agree(me);
    me.goes_to("History");
    me.sees("Round prices");
    lets_in(me, false);
    restarts(me);
    me.goes_to("Machines");
    me.sees("What is on it shows once it answers");
    me.goes_to("History");
    me.sees("Not connected: ");
    me.press_by("Live", "More");
    me.press("Read its chats");
    me.sees("is not connected, so its chats cannot be read now");
    lets_in(me, true);
    me.hears("Rounded");
}

#[test]
fn offline_remote_worktree_mission_loads_its_chats_after_reconnect() {
    let mut me = Person::by_a_new_computer(|sb| {
        let codex = ("CODEX_HOME".into(), sb.path("codex").display().to_string());
        sb.state.env.write().unwrap().vars.push(codex);
        let (_, tree) = crate::past::past(sb, "api");
        crate::past::said(sb, 1, &tree, "How do we ship it?");

        let other_dir = sb.path("other");
        std::fs::create_dir(&other_dir).unwrap();
        let web = other_dir.join("web");
        std::fs::rename(common::pushed(sb, "web"), &web).unwrap();
        let other = detached_core::api::save_workspace(&sb.state, "Other".into(), None).unwrap();
        detached_core::api::add_folder(
            &sb.state,
            Some(other.clone()),
            other_dir.display().to_string(),
        )
        .unwrap();
        let web_tree = sb.path("trees/web");
        let at = web_tree.display().to_string();
        sb.git(&web, &["worktree", "add", "-qb", "topic-web", &at]);
        let set = detached_core::sessions::adopt(&sb.state, &other, "web work", &[at]).unwrap();
        detached_core::sessions::archive(&sb.state, &other, &set.id).unwrap();
        crate::past::said(sb, 2, &web_tree, "In another workspace");
    });
    let me = &mut me;
    me.over_there(|me| {
        me.goes_to("Machines");
        me.press("Connect a machine");
        me.press("Let one connect to this computer");
        me.sees("Other computers cannot connect to it now");
        me.press("Let them in");
        me.press("Copy the code");
        me.key("escape");
    });
    let first = code(me);
    gives(me, &first);
    agree(me);
    me.goes_to("History");
    me.sees("api work");
    me.sees("web work");
    lets_in(me, false);
    me.sees("Not connected: ");
    me.cx.update(|_, cx| {
        kernel::core(cx)
            .change_block::<serde_json::Value>("remote_hosts", |hosts| {
                if let Some(map) = hosts.as_object_mut() {
                    for host in map.values_mut() {
                        if let Some(obj) = host.as_object_mut() {
                            obj.remove("workspaces");
                        }
                    }
                }
            })
            .unwrap();
    });
    restarts(me);
    me.goes_to("History");
    me.sees("Not connected: ");
    me.press("web work");
    assert_eq!(me.stands_still().times("another workspace"), 0);
    me.sees("is not connected, so its chats cannot be read now");
    me.press("Back");
    me.press("api work");
    me.sees("is not connected, so its chats cannot be read now");
    lets_in(me, true);
    me.sees("How do we ship it?");
    me.press("Back");
    me.press("web work");
    me.sees("In another workspace");
}

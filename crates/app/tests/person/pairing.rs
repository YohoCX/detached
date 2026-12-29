//! Two computers meet: a code from one, the same words on both, a yes on each side.

use detached_app::util::LOCAL_NAME;
use detached_core::remote::Invitation;
use kernel::calls::Pipe;
use kernel::remote::Pairing;
use kernel::remote::devices::{self, Command, Reply};

use crate::common;
use crate::hand::{Person, Place};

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
fn a_new_code_leaves_a_machine_the_name_one_gave_it() {
    let me = &mut beside();
    for again in [false, true] {
        let code = code(me);
        gives(me, &code);
        match again {
            true => me.press("Done"),
            false => agree(me),
        }
        me.over_there(|me| me.key("escape"));
        me.key("secondary-o");
        if !again {
            let own = detached_core::os::host_name().unwrap();
            me.press(&format!("More for {own}"));
            me.press("Rename…");
            me.key("secondary-a");
            me.types("Attic");
            me.key("enter");
            me.key("escape");
            me.key("secondary-o");
        }
        me.sees("Attic");
        me.key("escape");
    }
}

#[test]
fn a_computer_that_waits_is_told_of_when_the_code_is_closed() {
    let me = &mut beside();
    let first = code(me);
    me.over_there(|me| me.key("escape"));
    gives(me, &first);
    me.sees("Compare the words");
    me.over_there(|me| {
        me.goes_to("Home");
        me.sees("Laptop wants in");
        me.press("Compare");
        me.sees("All four the same?");
        me.key("escape");
        me.press("Compare");
        me.press("Same words");
        me.sees("Waiting for the same answer on Laptop");
    });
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

fn invite() -> String {
    let host = detached_remote::SecretKey::generate().public().to_string();
    detached_app::remote::pair::Invitation {
        name: "Home".into(),
        host,
        code: "123456".into(),
        workspace: "ws".into(),
        relays: vec![],
        addrs: vec![],
        grants: vec![],
        expires_at: None,
        ttl: None,
    }
    .encode()
    .unwrap()
}

#[test]
fn a_refused_connection_keeps_its_reason_instead_of_saying_it_did_not_answer() {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use detached_core::error::Error;

    let me = &mut Person::at(crate::hand::Place::Here, |_| ());
    let queue = Arc::new(Mutex::new(VecDeque::from([
        "Relay refused grant: 403",
        "Permission denied reading key",
        "This device already has a pending request",
        "The other machine did not answer in time",
        "The link to the other machine broke off",
    ])));
    me.cx.update(|_, cx| {
        detached_app::remote::pair::set_pipe_opener(
            move |_| {
                let msg = queue.lock().unwrap().pop_front().unwrap();
                Err(Error::Other(msg.into()))
            },
            cx,
        );
    });
    let raw = invite();
    gives(me, &raw);
    for (i, (title, body, absent)) in [
        (
            "It could not be connected",
            "Relay refused grant: 403",
            "It did not answer",
        ),
        (
            "It could not be connected",
            "Permission denied reading key",
            "They said no",
        ),
        (
            "It could not be connected",
            "This device already has a pending request",
            "It did not answer",
        ),
        (
            "It did not answer",
            "Check that the other computer is on",
            "It could not be connected",
        ),
        (
            "It did not answer",
            "Check that the other computer is on",
            "It could not be connected",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        if i > 0 {
            me.press("Another code");
            me.types(&raw);
            me.press("Continue");
        }
        me.sees(title);
        me.sees(body);
        me.sees_no(absent);
    }
}

fn frame(v: &impl serde::Serialize) -> Vec<u8> {
    let body = serde_json::to_vec(v).unwrap();
    let mut out = (body.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(&body);
    out
}

#[test]
fn a_host_that_drops_after_approving_does_not_retry_the_spent_code() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, SystemTime};

    use detached_core::error::Error;
    use detached_core::remote::Knock;

    let me = &mut Person::at(crate::hand::Place::Here, |_| ());
    let n = Arc::new(AtomicUsize::new(0));
    let pipes = Arc::new(Mutex::new(Vec::new()));
    me.cx.update(|_, cx| {
        detached_app::remote::pair::set_pipe_opener(
            move |_| {
                if n.fetch_add(1, Ordering::SeqCst) == 0 {
                    let (client, mut server) = Pipe::pair();
                    let knock: Result<Knock, String> = Ok(Knock {
                        id: "k1".into(),
                        endpoint: "e1".into(),
                        name: "Laptop".into(),
                        expires_at: SystemTime::now() + Duration::from_secs(300),
                        ttl: None,
                        host: None,
                        invite: None,
                    });
                    server.tx.try_send(frame(&knock)).unwrap();
                    server.tx.try_send(frame(&Ok::<(), String>(()))).unwrap();
                    pipes.lock().unwrap().push(server);
                    return Ok(client);
                }
                Err(Error::Link("The link to the other machine broke off"))
            },
            cx,
        );
    });
    let raw = invite();
    gives(me, &raw);
    me.sees("Opening Home");
    me.waits(35);
    me.sees_no("It did not answer");
    me.sees_no("Try again");
    me.press("Done");
    me.sees_no("Opening Home");
    me.sees("Home");
}

#[test]
fn a_machine_of_another_version_tells_both_versions_without_try_again() {
    use futures::channel::mpsc;
    use futures::{SinkExt, StreamExt};
    use kernel::calls::serve;
    use kernel::remote::Version;
    use serde_json::{Value, json};

    let me = &mut Person::at(crate::hand::Place::Here, |_| ());
    let (tx, mut rx) = mpsc::unbounded::<Pipe>();
    me.cx.update(|_, cx| {
        kernel::spawn(cx, async move |cx| {
            while let Some(mut mid) = rx.next().await {
                let Some(first) = mid.rx.next().await else {
                    continue;
                };
                let mut req: Value = serde_json::from_slice(&first[4..]).unwrap();
                req["knock"]["version"]["protocol"] = json!(Version::current().protocol - 1);
                req["knock"]["version"]["build"] = json!("0.10.0");
                let (mut fwd, server) = Pipe::pair();
                cx.update(|cx| serve(cx, server, "peer".into())).detach();
                if fwd.tx.send(frame(&req)).await.is_err() {
                    continue;
                }
                while let Some(reply) = fwd.rx.next().await {
                    if mid.tx.send(reply).await.is_err() {
                        break;
                    }
                }
            }
        })
        .detach();
        detached_app::remote::pair::set_pipe_opener(
            move |_| {
                let (client, server) = Pipe::pair();
                tx.unbounded_send(server).unwrap();
                Ok(client)
            },
            cx,
        );
    });
    let raw = invite();
    gives(me, &raw);
    me.sees("Not connected");
    let look = me.stands_still();
    assert!(look.times("The versions differ") > 0, "{}", look.describe());
    assert!(look.times("0.10.0") > 0, "{}", look.describe());
    assert!(
        look.times(&Version::current().build) > 0,
        "{}",
        look.describe()
    );
    assert_eq!(look.buttons("Try again"), 0, "{}", look.describe());
    assert_eq!(look.buttons("Another code"), 1, "{}", look.describe());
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

/// A device knocks at the machine beside with a code of its.
fn knocks(me: &mut Person, endpoint: &str, code: &str, name: &str) -> Pairing {
    let mut out = None;
    me.over_there(|host| {
        let (client, server) = Pipe::pair();
        let (endpoint, code, name) = (endpoint.to_owned(), code.to_owned(), name.to_owned());
        let knocked = host.cx.update(|_, cx| {
            kernel::calls::serve(cx, server, endpoint).detach();
            cx.spawn(async move |cx| kernel::remote::knock(client, code, name, cx).await)
        });
        out = Some(host.cx.foreground_executor().block_test(knocked).unwrap());
    });
    out.unwrap()
}

fn over_there(me: &mut Person, command: Command) -> Reply {
    let mut out = None;
    me.over_there(|host| {
        let done = host.cx.update(|_, cx| devices::local(cx, command));
        out = Some(host.cx.foreground_executor().block_test(done).unwrap());
    });
    out.unwrap()
}

#[test]
fn the_code_of_another_machine_waits_for_the_device_it_was_given_to() {
    let me = &mut Person::at(Place::OtherMachine, |_| ());
    over_there(me, Command::SetEnabled(true));
    let issues = |me: &mut Person| match over_there(me, Command::Invite) {
        Reply::Invite(invite) => invite.code,
        _ => panic!("no code"),
    };
    let code = issues(me);
    let desk = knocks(me, "desk", &code, "Desk");
    let knock = desk.knock.id.clone();
    over_there(me, Command::Approve { knock });
    let other = issues(me);

    let shows = |me: &mut Person| {
        me.press("Connect a machine");
        me.press("Let one connect to this computer");
        me.sees("Connect to Home");
        me.press("Copy the code");
        let copied = me.cx.read_from_clipboard().and_then(|c| c.text());
        Invitation::decode(&copied.unwrap()).unwrap().code
    };
    me.goes_to("Machines");
    let ours = shows(me);
    let _other = knocks(me, "other", &other, "Other laptop");
    let look = me.stands_still_for(500);
    assert_eq!(look.times("Other laptop wants in"), 0);
    let _ours = knocks(me, "tablet", &ours, "My tablet");
    me.sees("My tablet wants in");
    me.press("They differ");
    me.sees_no("My tablet wants in");

    let ours = shows(me);
    let _desk = knocks(me, "desk", &ours, "Desk");
    me.sees("Desk was already paired; reconnected");
    me.sees_no("Copy the code");
}

#[test]
fn paused_host_does_not_say_connected_now_or_ask_to_pair_again() {
    let me = &mut beside();
    let first = code(me);
    gives(me, &first);
    agree(me);
    me.goes_to("Machines");
    me.sees("Connected now");

    lets_in(me, false);
    me.sees("It lets nobody in now. Turn that on in its Settings, Network");
    let look = me.stands_still();
    assert_eq!(look.times("Connected now"), 0, "{}", look.describe());
    assert_eq!(look.buttons("Connect again"), 0, "{}", look.describe());
    assert_eq!(look.buttons("Try now"), 1, "{}", look.describe());

    me.press("Try now");
    let look = me.stands_still();
    assert_eq!(
        look.times("A computer with Detached open"),
        0,
        "{}",
        look.describe()
    );
    lets_in(me, true);
    me.sees("Connected now");
}

#[test]
fn offline_host_does_not_say_connected_now_on_its_devices() {
    let me = &mut Person::at(Place::OtherMachine, |_| ());
    over_there(me, Command::SetEnabled(true));
    let code = match over_there(me, Command::Invite) {
        Reply::Invite(invite) => invite.code,
        _ => panic!("no code"),
    };
    let desk = knocks(me, "desk", &code, "Desk");
    over_there(
        me,
        Command::Approve {
            knock: desk.knock.id,
        },
    );
    let mut held = None;
    me.over_there(|host| {
        let (mut client, server) = Pipe::pair();
        let ws = host.cx.read(|cx| {
            kernel::workspace::Workspace::get(cx)
                .local_id()
                .workspace
                .clone()
        });
        host.cx
            .update(|_, cx| kernel::calls::serve(cx, server, "desk".into()).detach());
        host.cx
            .foreground_executor()
            .block_test(kernel::subscribe(&mut client, ws))
            .unwrap();
        common::wait_until(&mut host.cx, |cx| {
            cx.read(|cx| devices::snapshot(cx).is_some_and(|d| d.online.contains("desk")))
        });
        held = Some(client);
    });
    crate::machines::comes_home(me);
    me.sees("Desk");
    me.sees("Connected now");
    me.loses_the_line();
    me.waits(60);
    me.sees("Does not answer");
    me.sees("Desk");
    assert_eq!(me.stands_still().times("Connected now"), 0);
    drop(held);
}

#[test]
fn revoking_a_remote_device_from_its_notice_tells_of_it_once() {
    let me = &mut beside();
    let first = code(me);
    gives(me, &first);
    agree(me);

    let invite = match over_there(me, Command::Invite) {
        Reply::Invite(invite) => invite.code,
        _ => panic!("expected invite"),
    };
    let desk = knocks(me, "desk", &invite, "Desk");
    over_there(
        me,
        Command::Approve {
            knock: desk.knock.id.clone(),
        },
    );
    me.over_there(|host| {
        host.cx
            .foreground_executor()
            .block_test(desk.wait(std::future::ready(true)))
            .unwrap();
    });

    let revoked = "Device revoked: Desk";
    me.sees("New device paired: Desk");
    me.press("Revoke");
    common::wait_until(&mut me.cx, |cx| {
        cx.read(|cx| {
            let remotes = kernel::remote::Remote::all(cx);
            let gone = !remotes.is_empty()
                && remotes.iter().all(|r| {
                    let devices = r.read(cx).devices();
                    devices.is_some_and(|d| !d.paired.contains_key("desk"))
                });
            let told = kernel::activity::Activity::global(cx)
                .read(cx)
                .notices
                .iter()
                .any(|n| n.title == revoked);
            gone && told
        })
    });
    let look = me.stands_still();
    let count = me.cx.read(|cx| {
        kernel::activity::Activity::global(cx)
            .read(cx)
            .notices
            .iter()
            .filter(|n| n.title == revoked)
            .count()
    });
    assert_eq!(count, 1);
    assert_eq!(look.times(revoked), 1, "{}", look.describe());
}

#[test]
fn another_code_keeps_whether_one_connects_a_computer_or_a_server() {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use detached_core::error::Error;

    let me = &mut Person::at(Place::Here, |_| ());
    let queue = Arc::new(Mutex::new(VecDeque::from([
        "The other machine did not answer in time",
        "Invitation expired",
        "The other machine did not answer in time",
        "Invitation expired",
    ])));
    me.cx.update(|_, cx| {
        detached_app::remote::pair::set_pipe_opener(
            move |_| {
                let msg = queue.lock().unwrap().pop_front().unwrap();
                Err(Error::Other(msg.into()))
            },
            cx,
        );
    });
    let raw = invite();
    me.goes_to("Machines");
    me.press("Connect a machine");
    for (choice, title, shown, absent) in [
        (
            "A server without a screen",
            "A server without a screen",
            "detached-cli pair",
            "There: Machines",
        ),
        (
            "A computer with Detached open",
            "A computer with Detached",
            "There: Machines",
            "detached-cli pair",
        ),
    ] {
        me.press(choice);
        me.goes_into("Code");
        me.types(&raw);
        me.press("Continue");
        me.sees("It did not answer");
        me.press("Try again");
        me.sees("The code is over");
        me.press("Another code");
        me.sees(title);
        me.sees(shown);
        me.sees_no(absent);
        me.press("Back");
    }
}

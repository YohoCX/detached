//! Another machine as it is seen from here.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};

use detached_app::remote;
use detached_core::accounts::store::TokenStore;
use detached_core::api;
use detached_core::error::{Error, Result};
use detached_core::processes;
use detached_core::state::Cancel;
use detached_core::update::Install;
use detached_core::update::testutil::{Server, keys};
use detached_remote::{EndpointAddr, OwnedRelay, PathKind, Relays, SecretKey, enrollment_code};
use gpui_kit::{App, SystemNotificationResponse, Task, VisualTestContext};
use kernel::remote::NetEndpoint;
use kernel::update::{HostInstaller, Update, serve_host};
use serde_json::json;

use crate::common;
use crate::hand::{Person, Place, everywhere};
use crate::work::{begins_over, begins_to};

#[test]
fn a_machine_that_is_away_tells_what_ran_in_all_its_workspaces() {
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        for name in ["Shop", "Bank"] {
            let folder = sb.path(name);
            std::fs::create_dir(&folder).unwrap();
            std::fs::rename(common::pushed(sb, name), folder.join(name)).unwrap();
            let ws = api::save_workspace(&sb.state, name.into(), None).unwrap();
            api::add_folder(&sb.state, Some(ws), folder.display().to_string()).unwrap();
        }
    });
    for (workspace, work) in [("Bank", "Round prices"), ("Shop", "Send letters")] {
        me.key("secondary-o");
        me.press_line(workspace);
        me.stands_still();
        me.key("secondary-n");
        me.types(&format!("{work}\nfake: hang"));
        me.key("enter");
        me.sees("Thinking");
    }
    me.loses_the_line_at("escape");
    me.sees("Reconnecting to Home");
    me.waits(60);
    me.sees("What was running there");
    me.sees("Send letters");
    me.sees("Round prices");
}

#[test]
fn one_writes_on_when_the_machine_is_back() {
    let words = "Retry payments\nfake: say Payments wait";
    let me = &mut begins_to(Place::OtherMachine, words, "{}");
    me.sees("Payments wait");
    me.loses_the_line();
    me.waits(60);
    me.sees("Home is unreachable");
    me.has_the_line_again();
    me.sees("Payments wait");
    me.stands_still();
    me.types("fake: say Refunds go");
    me.key("enter");
    me.sees("Refunds go");
}

#[test]
fn a_machine_out_of_reach_is_read_from_what_is_kept_and_tried_again() {
    let words = "Retry payments\nfake: say Payments wait";
    let me = &mut begins_to(Place::OtherMachine, words, "{}");
    me.hears("Payments wait");
    me.loses_the_line();
    me.waits(60);
    me.sees("Last seen ");
    me.press("Hide the menu");
    me.press("Read saved chats");
    me.sees("Home is unreachable. Chats and changes can be read, sending waits.");
    me.hears("Payments wait");
    me.press("Show status");
    me.sees("Read saved chats");
    me.press("Retry now");
    me.sees("Reconnecting to Home");
    me.has_the_line_again();
    me.sees_no("Reconnecting to Home");
    me.hears("Payments wait");
}

#[test]
fn retrying_a_machine_wakes_all_of_its_workspaces() {
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        for name in ["Shop", "Bank"] {
            let folder = sb.path(name);
            std::fs::create_dir(&folder).unwrap();
            std::fs::rename(common::pushed(sb, name), folder.join(name)).unwrap();
            let ws = api::save_workspace(&sb.state, name.into(), None).unwrap();
            api::add_folder(&sb.state, Some(ws), folder.display().to_string()).unwrap();
        }
    });
    me.key("secondary-o");
    me.press_line("Bank");
    me.stands_still();
    me.key("secondary-o");
    me.menu_of("Shop");
    me.press_item("Open in a new window");
    me.is_taken_to("Shop");
    me.loses_the_line();

    me.waits(65);
    me.sees("Home is unreachable");
    me.goes_to_the_window_of("Bank");
    me.sees("Home is unreachable");
    me.press("Retry now");
    me.sees("Reconnecting to Home");
    me.goes_to_the_window_of("Shop");
    assert!(me.stands_still().times("Reconnecting to Home") > 0);

    me.waits(65);
    me.sees("Home is unreachable");
    me.key("secondary-o");
    me.press("Connect");
    me.sees("Reconnecting to Home");
    me.goes_to_the_window_of("Bank");
    assert!(me.stands_still().times("Reconnecting to Home") > 0);

    me.waits(65);
    me.sees("Home is unreachable");
    me.goes_to_the_window_of("Shop");
    me.sees("Home is unreachable");
    comes_home(me);
    me.press("Try now");
    me.sees("Connecting again");
    me.goes_to_the_window_of("Bank");
    assert!(me.stands_still().times("Reconnecting to Home") > 0);
}

#[test]
fn what_a_machine_out_of_reach_has_to_do_waits_for_it() {
    let resets = detached_core::os::now_ms() / 1000 + 5000;
    let words = format!("Mend it\nfake: limited-until {resets}");
    let me = &mut begins_to(Place::OtherMachine, &words, "{}");
    me.sees("Try now");
    me.loses_the_line();
    me.cannot("Try now");
    me.has_the_line_again();
    me.press("Try now");
    me.sees_no("Try now");
}

#[test]
fn a_notice_that_a_machine_is_away_goes_when_it_is_back() {
    let me = &mut begins_to(Place::OtherMachine, "Mend it\nfake: say Mended", "{}");
    me.sees("Mended");
    me.loses_the_line();
    me.press("Search or run a command");
    me.types("Fetch");
    me.key("enter");
    me.sees("Home cannot be reached now");
    me.has_the_line_again();
    me.sees_no("Home cannot be reached now");
}

everywhere!(
    a_chat_read_in_history_grows_while_its_agent_works,
    |place| {
        let me = &mut begins_to(place, "Count the pages\nfake: say First answer", "{}");
        me.hears("First answer");
        me.stands_still();
        me.says("Go on\nfake: wait go; say Second answer");
        me.press("History");
        me.press_by("Live", "More");
        me.press("Read its chats");
        me.hears("First answer");
        // The menu says the last answer too.
        me.press("Hide the menu");
        std::fs::write(me.sb.path("claude/go"), "").unwrap();
        me.hears("Second answer");
    }
);

/// Goes back to this computer, away from the other machine.
pub(crate) fn comes_home(me: &mut Person) {
    me.key("secondary-o");
    me.types("This");
    me.stands_still();
    me.key("down");
    me.key("enter");
    me.goes_to("Machines");
}

/// Waits for the last word of the system and gives how to open it.
fn is_told(me: &mut Person, words: &str) -> SystemNotificationResponse {
    let last = |cx: &mut VisualTestContext| cx.shown_system_notifications().pop();
    common::wait_until_or(
        &mut me.cx,
        |cx| last(cx).is_some_and(|t| format!("{}: {}", t.title, t.body) == words),
        |cx| format!("{:?}", last(cx)),
    );
    SystemNotificationResponse {
        tag: last(&mut me.cx).unwrap().tag,
        action_id: None,
    }
}

#[test]
fn what_a_machine_wants_is_told_here() {
    let words = "Watch it\nfake: wait go; ask Bash {\"command\":\"echo hi\"}; wait on";
    let me = &mut begins_over(Place::OtherMachine, words, "{}", |sb, _| {
        common::step_by_step(sb)
    });
    me.sees("Thinking");
    common::start_alerts(&mut me.cx, false);
    comes_home(me);
    me.looks_away();
    std::fs::write(me.sb.path("claude/go"), "").unwrap();
    me.sees("1 waits for you, ");
    let asks = is_told(me, "Home — Watch it: Permission requested");
    me.cx.simulate_system_notification_response(asks);
    me.press("Allow once");
    me.sees("picked allow");
    comes_home(me);
    me.looks_away();
    std::fs::write(me.sb.path("claude/on"), "").unwrap();
    is_told(me, "Home — Watch it: Claude Agent is done");
    let told = me.cx.shown_system_notifications().len();
    me.loses_the_line();
    me.waits(60);
    me.has_the_line_again();
    me.sees("Online");
    assert_eq!(me.cx.shown_system_notifications().len(), told);
    me.over_there(|me| {
        me.goes_to("Watch it");
        me.says("fake: fail out of credit");
    });
    is_told(me, "Home — Watch it: Claude Agent failed");
    me.goes_to("Home");
    me.sees("out of credit");
    me.press("Open");
    me.hears("picked allow");
}

#[test]
fn what_an_agent_asked_while_the_line_was_down_is_told_once() {
    let words = "Watch it\nfake: wait go; ask Bash {\"command\":\"echo hi\"}";
    let me = &mut begins_over(Place::OtherMachine, words, "{}", |sb, _| {
        common::step_by_step(sb)
    });
    me.sees("Thinking");
    common::start_alerts(&mut me.cx, false);
    comes_home(me);
    me.looks_away();
    let line_breaks = |me: &mut Person| {
        me.loses_the_line();
        me.waits(60);
        me.over_there(|me| {
            me.goes_to("Watch it");
            me.sees("Allow once");
        });
        me.has_the_line_again();
        me.sees("Online");
    };
    std::fs::write(me.sb.path("claude/go"), "").unwrap();
    line_breaks(me);
    is_told(me, "Home — Watch it: Permission requested");
    let told = me.cx.shown_system_notifications().len();
    line_breaks(me);
    assert_eq!(me.cx.shown_system_notifications().len(), told);
}

#[test]
fn an_older_machine_says_what_it_cannot_do() {
    let me = &mut begins_to(Place::OtherMachine, "Count\nfake: say Hi; wait never", "{}");
    me.hears("Hi");
    me.press_by("/", "More");
    me.press("Restart the agent");
    me.sees("Restarted on ");
    me.says("fake: say Again; wait never");
    me.sees("Again");
    me.is_older_there(Some(0));
    me.stands_still();
    me.press_by("/", "More");
    me.sees("once it is done");
    me.key("escape");
    me.key("secondary-n");
    me.cannot("New branch");
    me.points_at("New branch");
    me.sees("Update Detached on that machine");
    me.key("secondary-,");
    me.press("Agents");
    me.press("Asks you first");
    me.sees("Detached there is older, so this does not change from here");
    me.cannot("Ask");
    me.loses_the_line();
    me.sees("It is not connected, so nothing changes here until it is back");
    me.is_older_there(None);
    me.sees_no("nothing changes here");
    me.sees_no("Detached there is older");
}

#[test]
fn a_machine_on_0_11_3_lacks_only_what_came_later() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    me.is_older_there(Some(1));
    me.key("secondary-,");
    me.press("Agents");
    me.sees_no("Detached there is older");
    me.opens_settings("Connections", "Environments");
    me.press("Agents set environments");
    me.sees("Detached on that machine is older and cannot do this. Update it there.");
}

#[test]
fn settings_of_a_machine_are_changed_on_it() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    let hidden = |me: &mut Person| {
        me.key("secondary-,");
        me.press("Repositories");
        me.press("Hidden files");
        me.sees("The file tree leaves them out in every repository");
    };
    hidden(me);
    me.sees("On Home");
    me.goes_into("A name to hide");
    me.types("*.host");
    me.press("Hide");
    me.sees("*.host");
    me.over_there(|me| {
        hidden(me);
        me.sees("*.host");
    });
    me.key("escape");
    comes_home(me);
    hidden(me);
    me.sees_no("On Home");
    me.sees_no("*.host");
}

#[test]
fn settings_say_that_their_machine_is_away() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    me.key("secondary-,");
    let away = "It is not connected, so nothing changes here until it is back";
    let pages = [
        ("Agents", "Installed"),
        ("Connections", "Accounts"),
        ("Repositories", "Hidden files"),
        ("Connections", "Environments"),
    ];
    for (group, page) in pages {
        me.press_tab(group);
        me.press_page(page);
        me.sees("On Home");
        me.sees_no(away);
        me.loses_the_line();
        me.sees(away);
        me.has_the_line_again();
        me.sees_no(away);
    }
}

#[test]
fn a_relay_added_as_its_form_closes_is_kept() {
    let me = &mut Person::by_a_new_computer(|_| ());
    let old = SecretKey::generate().public();
    let mut last = None;
    for id in [old, SecretKey::generate().public()] {
        let words = remote::fingerprint_for(&id.to_string());
        let fingerprint = words.clone();
        me.cx.update(|_, cx| {
            let probe = move |_| {
                Ok(remote::RelayProbe {
                    id,
                    fingerprint: fingerprint.clone(),
                    latency_ms: 18,
                })
            };
            remote::set_relay_probe(probe, cx);
            let enroll = |_, _, _, _: &mut _| Task::ready(Ok(()));
            kernel::remote::serve_relay_enroll(enroll, cx);
        });
        me.opens_settings("Connections", "Network");
        me.press("Add your own");
        me.types(&enrollment_code("relay.example.dev", &[0x42; 32]));
        me.key("enter");
        me.sees(&words[0]);
        me.press_and_at_once("Same words", &["escape", "escape"]);
        last = Some(id);
    }
    // The server was made anew at the same address.
    let kept = me.cx.update(|_, cx| kernel::core(cx).clone());
    me.comes_to("the new relay is not kept", |_| {
        let kept = kept.get_settings();
        let kept = kept.block::<serde_json::Value>(remote::RELAY_BLOCK);
        let owned = kept.unwrap_or_default()["owned"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        owned.len() == 1 && owned[0].to_string().contains(&last.unwrap().to_string())
    });
}

#[test]
fn others_are_let_in_and_relays_added_in_the_settings() {
    let me = &mut Person::by_a_new_computer(|_| ());
    let id = SecretKey::generate().public();
    let words = remote::fingerprint_for(&id.to_string());
    let fingerprint = words.clone();
    let (starts, started) = channel();
    let (enrolls, enrolled) = channel();
    me.cx.update(|_, cx| {
        let probe = move |_| {
            Ok(remote::RelayProbe {
                id,
                fingerprint: fingerprint.clone(),
                latency_ms: 18,
            })
        };
        remote::set_relay_probe(probe, cx);
        let login = move |on| {
            starts.send(on).unwrap();
            Ok(())
        };
        remote::set_start_at_login_runner(login, cx);
        let enroll = move |url: String, _: String, code: String, _: &mut _| {
            enrolls.send((url, code)).unwrap();
            Task::ready(Ok(()))
        };
        kernel::remote::serve_relay_enroll(enroll, cx);
    });
    me.key("secondary-,");
    me.press("Connections");
    me.press("Network");
    me.press("Let other computers in");
    me.sees("On. None has connected yet");
    me.press("Start at login");
    me.comes_to("it starts at login", |_| started.try_recv() == Ok(true));
    me.press("Let other computers in");
    me.sees("Off. A new one needs a code");
    me.press("Add your own");
    me.types("not a code");
    me.press("Continue");
    me.sees("dtch-srv-1");
    me.goes_into("Code");
    me.key("secondary-a");
    let code = enrollment_code("relay.example.dev", &[0x42; 32]);
    me.types(&code);
    me.press("Continue");
    me.sees(&words[0]);
    me.press("Same words");
    me.comes_to("it is enrolled", |_| {
        enrolled.try_recv() == Ok(("https://relay.example.dev/".into(), code.clone()))
    });
    me.sees("Remove");
    me.restarts();
    me.key("secondary-,");
    me.press("Connections");
    me.press("Network");
    me.press("Remove");
    me.press_by("Cancel", "Remove");
    me.sees_no("relay.example.dev");
}

#[test]
fn the_network_page_of_a_machine_changes_that_machine() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    let relay = "https://relay.example.dev/";
    me.over_there(|me| {
        let open = |_: &App| {
            Task::ready(Ok(NetEndpoint {
                udp_v4: true,
                ..NetEndpoint::default()
            }))
        };
        me.cx
            .update(|_, cx| kernel::remote::serve_network_check(open, cx));
    });
    me.cx.update(|_, cx| {
        remote::set_network_check(|cx| Task::ready(Ok(remote::client_network(cx))), cx);
        remote::set_direct_check(|_, _| Task::ready(Ok(String::new())), cx);
        let blocked = NetEndpoint {
            relay_latencies: [(relay.to_owned(), Some(18))].into(),
            ..NetEndpoint::default()
        };
        remote::set_client_network(Some(blocked), cx);
        remote::set_host_route("home", Some(relay.into()), cx);
        let kind = PathKind::Relayed;
        let latency_ms = Some(18);
        remote::set_host_path("home", Some(remote::PathInfo { kind, latency_ms }), cx);
    });
    me.key("secondary-,");
    me.press("Connections");
    me.press("Network");
    me.sees("Network of Home");
    me.press("Check now");
    me.sees("Through relay.example.dev, 18 ms");
    me.sees("The network here blocks direct traffic");
    me.sees("Its network blocks direct traffic (UDP)");
    me.sees("Open");
    me.press("Public relays");
    me.press("Turn off");
    me.press("Let other computers in");
    me.sees("On. None has connected yet");
    let set = |me: &mut Person| {
        me.key("secondary-,");
        me.press("Connections");
        me.press("Network");
        let look = me.stands_still();
        ["Let other computers in", "Public relays"].map(|n| look.called(n)[0].checked())
    };
    me.over_there(|me| assert_eq!(set(me), [Some(true), Some(false)]));
    me.key("escape");
    comes_home(me);
    assert_eq!(set(me), [Some(false), Some(true)]);
}

#[test]
fn removing_the_last_relay_of_another_machine_asks_first() {
    let id = SecretKey::generate().public();
    let seed = Relays {
        public: true,
        owned: vec![OwnedRelay {
            url: "https://relay.example.dev/".parse().unwrap(),
            id,
        }],
    };
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        common::pushed(sb, "api");
        let value = serde_json::to_value(&seed).unwrap();
        sb.state.set_block(remote::RELAY_BLOCK, value).unwrap();
    });
    let wait_public = |me: &mut Person, on: bool| {
        me.comes_to(&format!("Public relays was not {on}"), |l| {
            l.called("Public relays").first().and_then(|e| e.checked()) == Some(on)
        });
    };
    me.opens_settings("Connections", "Network");
    me.sees("Network of Home");
    // Another relay remains, so turning off Public relays saves at once.
    me.press("Public relays");
    me.sees_no("Keep");
    wait_public(me, false);
    // Only the owned relay remains: removing it warns that Home may be cut off.
    me.press("Remove");
    me.sees("Cancel");
    let look = me.stands_still();
    assert!(
        look.times("Only someone at Home") > 0,
        "missing cutoff warning{}",
        look.describe()
    );
    me.press("Cancel");
    me.sees("relay.example.dev");
    // With Public relays back on, removing the owned relay does not warn of cutting Home off.
    me.press("Public relays");
    wait_public(me, true);
    me.press("Remove");
    me.sees("Cancel");
    me.sees_no("Only someone at Home");
    me.press_by("Cancel", "Remove");
    me.sees_no("relay.example.dev");
    // Only Public relays remain on Home: turning it off asks first.
    me.press("Public relays");
    me.sees("Only someone at Home");
    me.press("Keep");
    me.sees_no("Only someone at Home");
    wait_public(me, true);
    me.press("Public relays");
    me.press("Turn off");
    wait_public(me, false);
    // Turning off the last relay on this computer does not ask.
    me.key("escape");
    comes_home(me);
    me.opens_settings("Connections", "Network");
    me.press("Public relays");
    me.sees_no("Keep");
    wait_public(me, false);
}

#[test]
fn a_machine_updates_and_restarts_after_a_yes() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", b"deb", &sign(b"deb"));
    let (calls, called) = channel();
    let base = server.base.clone();
    me.over_there(|me| {
        me.cx.update(|_, cx| {
            Update::global(cx).update(cx, |update, _| {
                update.install = Some(Install::Deb);
                update.feed.base = base;
                update.feed.key = key;
            });
            serve_host(Installer(calls), cx);
        })
    });
    me.goes_to("Machines");
    me.press("Check now");
    me.sees("9.9.9 is available");
    me.press("Update");
    me.sees("Running turns and processes on it end; terminals stay");
    me.press("Cancel");
    assert!(called.try_recv().is_err());
    me.press("Update");
    me.press("Update and restart");
    me.sees("Fake package manager refused");
    assert_eq!(called.try_recv(), Ok("install"));
    me.press("Restart");
    me.sees("Running turns and processes on it end; terminals stay");
    me.press_by("Cancel", "Restart");
    me.comes_to("it restarts", |_| called.try_recv() == Ok("restart"));
}

struct Installer(Sender<&'static str>);

impl HostInstaller for Installer {
    fn install(&self, _: &str, _: &Cancel) -> Result<()> {
        self.0.send("install").unwrap();
        Err(Error::Other("Fake package manager refused".into()))
    }

    fn restart(&self) -> Result<()> {
        self.0.send("restart").unwrap();
        Ok(())
    }
}

#[test]
fn files_of_a_machine_are_read_and_saved_after_the_line_broke() {
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        let api = common::pushed(sb, "api");
        common::write(&api, [("src/a.txt", "alpha")]);
    });
    me.goes_to("Repositories");
    me.press("api");
    me.press("src");
    me.sees("a.txt");
    me.loses_the_line();
    me.waits(15);
    me.sees("Reconnecting to Home");
    me.writes("api", "b.txt", "beta");
    me.has_the_line_again();
    me.sees("b.txt");
    me.key("down");
    me.key("enter");
    me.finds_written("alpha");
    me.press("Edit");
    me.key("secondary-a");
    me.types("gamma");
    me.key("secondary-s");
    let file = me.sb.path("repos/api/src/a.txt");
    me.comes_to("the file is saved there", |_| {
        std::fs::read_to_string(&file).unwrap().contains("gamma")
    });
}

#[test]
fn a_machine_that_started_anew_has_its_chats_again() {
    let words = "Round prices\nfake: say Rounded";
    let me = &mut begins_to(Place::OtherMachine, words, "{}");
    me.hears("Rounded");
    me.stands_still();
    me.press_field("Message");
    me.types("fake: say Not lost");
    me.starts_anew_there();
    me.press("Send");
    me.hears("Not lost");
    me.stands_still();
    me.over_there(|me| {
        me.key("secondary-,");
        me.press("Agents");
        me.press("Use Claude Agent");
        me.stands_still();
    });
    me.starts_anew_there();
    me.sees("Home did not open this chat: Enable an agent to open a chat");
    me.over_there(|me| {
        me.key("secondary-,");
        me.press("Agents");
        me.press("Use Claude Agent");
        me.stands_still();
    });
    me.press("Try again");
    me.hears("Not lost");
}

#[test]
fn an_older_machine_removes_only_a_worktree_without_changes() {
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        let api = common::pushed(sb, "api");
        for name in ["clean", "draft"] {
            let tree = sb.path(name);
            let at = tree.display().to_string();
            sb.git(&api, &["worktree", "add", "-qb", name, &at]);
        }
        common::write(&sb.path("draft"), [("notes.txt", "wip")]);
    });
    me.is_older_there(Some(0));
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Worktrees");
    me.press_by("draft", "Remove…");
    me.sees("Update Detached on that machine");
    me.press("Remove the worktree");
    me.sees("has changes");
    me.press("Cancel");
    assert!(me.sb.path("draft/notes.txt").exists());
    me.press_by("clean", "Remove…");
    me.press("Remove the worktree");
    me.sees_no("Update Detached on that machine");
    assert!(!me.sb.path("clean").exists());
}

#[test]
fn work_begins_there_also_when_this_computer_has_no_agent() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    comes_home(me);
    me.key("secondary-,");
    me.press("Agents");
    me.press("Use Claude Agent");
    me.stands_still();
    me.key("escape");
    me.press("Open");
    me.key("secondary-n");
    me.types("Mend it\nfake: say Mended");
    me.key("enter");
    me.hears("Mended");
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn findings_read_here_wait_no_more_on_either_side() {
    let (me, _topic) = &mut crate::council::finds(Place::OtherMachine);
    me.press("Start a Council");
    me.press("Start");
    me.goes_to("Home");
    me.sees("1 mission needs you");
    me.over_there(|me| me.sees("1 mission needs you"));
    me.press("Open");
    me.sees("new · open");
    me.over_there(|me| me.sees("Nothing needs you"));
    me.goes_to("Home");
    me.sees("Nothing needs you");
}

#[test]
fn nobody_is_let_in_after_an_update_from_an_older_version() {
    let me = &mut Person::at(Place::Here, |sb| {
        let relays = json!({"public": false, "owned": []});
        sb.state.set_block(remote::RELAY_BLOCK, relays).unwrap();
        sb.state.set_block("panels", json!({"cap": 2})).unwrap();
        let keys = sb.state.config_dir.join("keymap.json");
        std::fs::write(keys, r#"{"panel.panels": "Cmd+7"}"#).unwrap();
    });
    me.cx.update(|_, cx| {
        assert!(kernel::core(cx).run_startup_chores());
        remote::install(true, cx);
    });
    me.key("secondary-,");
    me.press("Connections");
    me.press("Network");
    me.sees("Off. A new one needs a code");
    let look = me.stands_still();
    for name in ["Let other computers in", "Public relays"] {
        assert_eq!(look.called(name)[0].checked(), Some(false), "{name}");
    }
    assert!(!me.sb.state.data_dir.join("remote-devices.json").exists());
}

#[test]
fn a_page_opened_while_its_machine_is_away_is_read_when_it_is_back() {
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        let api = common::pushed(sb, "api");
        let def = processes::Definition {
            name: "greeter".into(),
            command: "echo hi".into(),
            ..Default::default()
        };
        processes::save(&sb.state, &api, &def).unwrap();
    });
    for (tab, words) in [
        ("Log", "initial"),
        ("Branches", "origin/main"),
        ("Processes", "greeter"),
        ("Sharing", "Given to agents here"),
    ] {
        me.goes_to("Repositories");
        me.press("api");
        me.loses_the_line();
        me.waits(15);
        me.press_tab(tab);
        me.sees("Home cannot be reached now");
        me.has_the_line_again();
        me.sees(words);
        me.sees_no("Home cannot be reached now");
    }
}

#[test]
fn a_local_fault_says_so_instead_of_blaming_the_other_machine() {
    const LOCKED: &str = "Keychain: locked";
    struct LockedTokens(Arc<AtomicUsize>);
    impl TokenStore for LockedTokens {
        fn get(&self, _: &str) -> Result<Option<String>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(Error::Other(LOCKED.into()))
        }
        fn set(&self, _: &str, _: &str) -> Result<()> {
            Err(Error::Other(LOCKED.into()))
        }
        fn delete(&self, _: &str) -> Result<()> {
            Err(Error::Other(LOCKED.into()))
        }
    }

    let hits = Arc::new(AtomicUsize::new(0));
    let me = &mut Person::at(Place::Here, |_| ());
    let next = me.closes();
    me.sb.state.tokens = Arc::new(LockedTokens(hits.clone()));
    me.opens(next);
    let link = me.cx.update(|_, cx| {
        remote::install(false, cx);
        let addr = EndpointAddr::new(SecretKey::generate().public());
        let link = remote::connect(addr, "ws".into(), cx);
        remote::register_host("Home".into(), link.clone(), cx);
        remote::switch_to_host(link.clone(), cx);
        link
    });
    // Wait for the first dial to fail on the locked key store before advancing the virtual clock.
    common::wait_until(&mut me.cx, |cx| {
        hits.load(Ordering::SeqCst) > 0 && cx.update(|_, cx| link.read(cx).attempt() >= 1)
    });
    me.waits(35);
    me.sees("Retry now");
    let look = me.stands_still();
    assert!(
        look.times(LOCKED) > 0,
        "machine page hid local error{}",
        look.describe()
    );
    assert_eq!(look.times("Home is unreachable"), 0, "{}", look.describe());
    assert_eq!(look.times("awake and online"), 0, "{}", look.describe());

    me.key("secondary-o");
    me.sees("Home");
    let look = me.stands_still();
    assert!(
        look.times(LOCKED) > 0,
        "Places hid local error{}",
        look.describe()
    );
    assert_eq!(look.times("Offline"), 0, "{}", look.describe());

    me.key("escape");
    comes_home(me);
    me.sees("Home");
    let look = me.stands_still();
    assert!(
        look.times(LOCKED) > 0,
        "Machines hid local error{}",
        look.describe()
    );
    assert_eq!(look.times("Does not answer"), 0, "{}", look.describe());
}

#[test]
fn an_own_relay_that_refuses_shows_why_in_settings() {
    let url = "https://relay.example.dev/";
    let refused = "It does not know this computer any more, add it again";
    let relays = detached_remote::Relays {
        public: true,
        owned: vec![detached_remote::OwnedRelay {
            url: url.parse().unwrap(),
            id: SecretKey::generate().public(),
        }],
    };
    for place in [Place::Here, Place::OtherMachine] {
        let me = &mut Person::at(place, |sb| {
            sb.state.set_block(remote::RELAY_BLOCK, &relays).unwrap();
        });
        let serve = |me: &mut Person| {
            me.cx.update(|_, cx| {
                let net = move || NetEndpoint {
                    udp_v4: true,
                    relay_latencies: [(url.to_owned(), Some(18))].into(),
                    relay_errors: [(url.to_owned(), refused.to_owned())].into(),
                    ..NetEndpoint::default()
                };
                kernel::remote::serve_info(
                    move |_| kernel::remote::HostInfo {
                        network: net(),
                        ..kernel::remote::HostInfo::default()
                    },
                    cx,
                );
                kernel::remote::serve_network_check(move |_| Task::ready(Ok(net())), cx);
            });
        };
        match place {
            Place::Here => serve(me),
            _ => {
                me.over_there(serve);
                me.cx.update(|_, cx| {
                    remote::set_network_check(
                        |_| {
                            Task::ready(Ok(NetEndpoint {
                                udp_v4: true,
                                ..NetEndpoint::default()
                            }))
                        },
                        cx,
                    );
                    remote::set_direct_check(|_, _| Task::ready(Ok(String::new())), cx);
                });
            }
        }
        me.key("secondary-,");
        me.press("Connections");
        me.press("Network");
        me.sees(refused);
        me.press("Check now");
        me.sees(&format!("18 ms · {refused}"));
        me.sees_no("18 ms, the fastest");
    }
}

#[test]
fn finished_work_is_not_listed_when_a_machine_goes_offline() {
    let words = "Send letters\nfake: wait go; say Sent";
    let me = &mut begins_to(Place::OtherMachine, words, "{}");
    me.sees("Thinking");
    me.loses_the_line();
    me.sees("Reconnecting to Home");
    me.has_the_line_again();
    me.sees_no("Reconnecting to Home");
    std::fs::write(me.sb.path("claude/go"), "").unwrap();
    me.hears("Sent");
    me.sees_no("Thinking");
    me.stands_still();
    me.loses_the_line();
    me.waits(60);
    me.sees("Home is unreachable");
    assert_eq!(me.stands_still().times("What was running there"), 0);
}

#[test]
fn machines_counts_all_workspaces_and_routes_incompatible_to_updates() {
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        for name in ["Shop", "Bank"] {
            let folder = sb.path(name);
            std::fs::create_dir(&folder).unwrap();
            std::fs::rename(common::pushed(sb, name), folder.join(name)).unwrap();
            let ws = api::save_workspace(&sb.state, name.into(), None).unwrap();
            api::add_folder(&sb.state, Some(ws), folder.display().to_string()).unwrap();
        }
    });
    me.key("secondary-o");
    me.press_line("Bank");
    me.stands_still();
    me.key("secondary-o");
    me.press_line("Shop");
    me.stands_still();
    comes_home(me);
    me.sees("2 repositories");

    me.speaks_another_protocol_there(true, true);
    me.sees("It has another version of Detached. Update both");
    let look = me.stands_still();
    assert_eq!(look.buttons("Try now"), 0, "{}", look.describe());
    assert_eq!(look.buttons("Connect again"), 0, "{}", look.describe());
    me.press("Updates");
    me.sees("Open the log");
}

#[test]
fn machines_waits_for_listing_sums_workspaces_and_skips_archived_missions() {
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        crate::past::past(sb, "api");
        let extra = sb.path("extra");
        std::fs::create_dir(&extra).unwrap();
        let web = extra.join("web");
        std::fs::rename(common::pushed(sb, "web"), &web).unwrap();
        let ws = api::save_workspace(&sb.state, "Extra".into(), None).unwrap();
        api::add_folder(&sb.state, Some(ws.clone()), extra.display().to_string()).unwrap();
        let tree = sb.path("trees/web");
        let at = tree.display().to_string();
        sb.git(&web, &["worktree", "add", "-qb", "topic-web", &at]);
        detached_core::sessions::adopt(&sb.state, &ws, "web work", &[at]).unwrap();
    });
    let host_scope = me
        .cx
        .read(|cx| kernel::workspace::Workspace::get(cx).scope().id().clone());
    comes_home(me);
    me.sees("1 mission, 2 repositories");
    assert_eq!(me.stands_still().times("2 missions"), 0);

    me.key("secondary-o");
    me.press_line("Extra");
    me.sees("web work");
    comes_home(me);
    me.sees("1 mission, 2 repositories");

    me.cx.update(|_, cx| {
        let scopes: Vec<_> = kernel::workspace::Workspace::get(cx)
            .scopes_on(&host_scope)
            .cloned()
            .collect();
        for id in scopes {
            kernel::remote::Remote::forget(&id, cx);
        }
    });
    me.sees("Reading what is on it…");
    let look = me.stands_still();
    assert_eq!(look.times("Nothing on it yet"), 1, "{}", look.describe());
    me.loses_the_line();
    me.has_the_line_again();
    me.sees_no("Reading what is on it…");
    me.sees("1 mission, 2 repositories");
}

#[test]
fn network_settings_holds_access_toggle_while_devices_are_unknown() {
    let me = &mut Person::at(Place::Here, |sb| {
        let broken = r#"{"enabled":"broken"}"#;
        std::fs::create_dir_all(&sb.state.data_dir).unwrap();
        std::fs::write(sb.state.data_dir.join("remote-devices.json"), broken).unwrap();
    });
    me.opens_settings("Connections", "Network");
    me.sees("Could not be read");
    me.cannot("Let other computers in");
    assert_eq!(me.stands_still().times("Off. A new one needs a code"), 0);

    let me = &mut Person::at(Place::Here, |sb| {
        let enabled = r#"{"enabled":true,"revision":1,"paired":{},"revoked":[]}"#;
        std::fs::create_dir_all(&sb.state.data_dir).unwrap();
        std::fs::write(sb.state.data_dir.join("remote-devices.json"), enabled).unwrap();
    });
    me.key("secondary-,");
    me.press("Connections");
    me.stands_still();
    let held = me.has_no_free_thread();
    me.press("Network");
    me.sees("Reading…");
    me.cannot("Let other computers in");
    assert_eq!(me.stands_still().times("Off. A new one needs a code"), 0);
    drop(held);
    me.sees("On. None has connected yet");
    let look = me.stands_still();
    let switch = look.called("Let other computers in")[0];
    assert_eq!(switch.checked(), Some(true));
    assert_ne!(switch.disabled(), Some(true));
}

#[test]
fn a_message_with_a_picture_can_be_put_back_in_the_box_after_the_line_breaks() {
    let words = "Look at this\nfake: say Ready";
    let me = &mut begins_to(Place::OtherMachine, words, "{}");
    me.hears("Ready");
    me.calls_are_lost(true);
    me.types("Check the screenshot");
    me.pastes_a_picture();
    me.sees_no("Reading");
    me.key("enter");
    me.sees("Sending…");
    me.waits(13);
    me.sees("It may not have arrived");
    me.loses_the_line();
    me.cannot("Put back in the box");
    me.calls_are_lost(false);
    me.has_the_line_again();
    me.press("Put back in the box");
    me.sees_no("It may not have arrived");
    me.finds_written("Check the screenshot");
    me.sees("Image 1");

    // When the machine already got it, checking clears the row without duplicating into the box.
    me.news_is_late();
    me.goes_to("Look at this");
    me.answers_are_lost(true);
    me.press("Send");
    me.sees("It may not have arrived");
    me.over_there(|me| {
        me.goes_to("Look at this");
        me.sees("Check the screenshot");
    });
    me.answers_are_lost(false);
    me.press("Put back in the box");
    me.sees_no("It may not have arrived");
    me.sees_no("Sending…");
    assert!(!me.stands_still().holds("Check the screenshot"));
}

#[test]
fn remote_network_check_reports_not_connected_and_keeps_remote_latencies() {
    let url = "https://relay.example.dev/";
    let relays = Relays {
        public: false,
        owned: vec![OwnedRelay {
            url: url.parse().unwrap(),
            id: SecretKey::generate().public(),
        }],
    };
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        sb.state.set_block(remote::RELAY_BLOCK, &relays).unwrap();
    });
    me.over_there(|me| {
        me.cx.update(|_, cx| {
            let net = move || NetEndpoint {
                udp_v4: true,
                relay_latencies: [(url.to_owned(), Some(23))].into(),
                ..NetEndpoint::default()
            };
            kernel::remote::serve_info(
                move |_| kernel::remote::HostInfo {
                    network: net(),
                    ..kernel::remote::HostInfo::default()
                },
                cx,
            );
            kernel::remote::serve_network_check(move |_| Task::ready(Ok(net())), cx);
        });
    });
    me.cx.update(|_, cx| {
        remote::set_network_check(
            move |_| {
                Task::ready(Ok(NetEndpoint {
                    udp_v4: true,
                    relay_latencies: [(url.to_owned(), Some(99))].into(),
                    ..NetEndpoint::default()
                }))
            },
            cx,
        );
        remote::set_direct_check(|_, _| Task::ready(Ok(String::new())), cx);
    });
    me.opens_settings("Connections", "Network");
    me.press("Check now");
    me.sees("23 ms");
    assert_eq!(me.stands_still().times("99 ms"), 0);

    me.loses_the_line();
    me.press("Check now");
    me.sees("Not connected");
    me.sees("Nothing can be measured until it answers");
    let look = me.stands_still();
    assert_eq!(look.times("Good"), 0, "{}", look.describe());
    assert_eq!(look.times("99 ms"), 0, "{}", look.describe());
}

#[test]
fn an_incompatible_older_machine_can_be_updated_and_non_service_shows_its_version() {
    let me = &mut Person::at(Place::OtherMachine, |sb| _ = common::pushed(sb, "api"));
    comes_home(me);
    me.sees(&format!("Detached {}", env!("CARGO_PKG_VERSION")));
    me.sees("Update it on that machine");
    let look = me.stands_still();
    assert_eq!(
        look.times("not running as a host service"),
        0,
        "{}",
        look.describe()
    );
    assert_eq!(look.buttons("Restart"), 0, "{}", look.describe());

    let (key, sign) = keys();
    let server = Server::start(&sign, "9.9.9", b"deb", &sign(b"deb"));
    let (calls, called) = channel();
    let base = server.base.clone();
    me.over_there(|me| {
        me.cx.update(|_, cx| {
            Update::global(cx).update(cx, |update, _| {
                update.install = Some(Install::Deb);
                update.feed.base = base;
                update.feed.key = key;
            });
            serve_host(Installer(calls), cx);
        });
    });
    me.speaks_another_protocol_there(true, true);
    me.sees("Home is older");
    me.sees("Detached 9.9.9 is available");
    me.press("Update");
    me.press("Update and restart");
    me.sees("Fake package manager refused");
    assert_eq!(called.try_recv(), Ok("install"));
}
